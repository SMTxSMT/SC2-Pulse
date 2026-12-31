//! Puts a function of ours in front of one of the game's, after the launcher.
//!
//! At the function's entry there is either the launcher's jump, in one of the
//! shapes the launchers write, or the game's own code. A jump is re-aimed at
//! ours, and ours goes on to where it went. Own code gets a jump, and ours
//! goes on through a copy of the instructions it replaced. Every change of
//! code that may be running is one atomic store within one cache line.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    FlushInstructionCache, GetThreadContext, CONTEXT, CONTEXT_CONTROL_AMD64,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::Memory::{
    VirtualAlloc, VirtualProtect, VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_FREE, MEM_RESERVE,
    PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS,
    PAGE_READWRITE,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread,
    THREAD_GET_CONTEXT, THREAD_SUSPEND_RESUME,
};

fn query(at: usize) -> Option<MEMORY_BASIC_INFORMATION> {
    // SAFETY: room for the answer.
    unsafe {
        let mut m: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        (VirtualQuery(at as *const _, &mut m, size_of::<MEMORY_BASIC_INFORMATION>()) != 0).then_some(m)
    }
}

/// `len` bytes at `at` can be read.
pub fn readable(at: usize, len: usize) -> bool {
    let (mut p, end) = (at, at + len);
    while p < end {
        let Some(m) = query(p) else { return false };
        if m.State != MEM_COMMIT || m.Protect & (PAGE_NOACCESS | PAGE_GUARD) != 0 {
            return false;
        }
        p = m.BaseAddress as usize + m.RegionSize;
    }
    true
}

pub fn executable(at: usize) -> bool {
    query(at).is_some_and(|m| {
        m.State == MEM_COMMIT
            && m.Protect & (PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY) != 0
    })
}

pub unsafe fn bytes<const N: usize>(at: usize) -> [u8; N] {
    std::ptr::read_volatile(at as *const [u8; N])
}

/// Whether `len` bytes at `at` lie in one cache line, so that a store of them is atomic.
fn one_line(at: usize, len: usize) -> bool {
    at / 64 == (at + len - 1) / 64
}

/// Stores a pointer in memory that may be read-only.
pub unsafe fn store_pointer(at: usize, value: usize) -> Result<(), String> {
    if !one_line(at, 8) {
        return Err(format!("the pointer at {at:#x} straddles a cache line"));
    }
    let mut old = 0;
    // (Never without execute: the page may be code that runs now.)
    let writable = if executable(at) { PAGE_EXECUTE_READWRITE } else { PAGE_READWRITE };
    if VirtualProtect(at as *const _, 8, writable, &mut old) == 0 {
        return Err(format!("the page at {at:#x} does not become writable"));
    }
    core::arch::asm!("mov qword ptr [{0}], {1}", in(reg) at, in(reg) value, options(nostack, preserves_flags));
    VirtualProtect(at as *const _, 8, old, &mut old);
    FlushInstructionCache(GetCurrentProcess(), at as *const _, 8);
    Ok(())
}

const PAGE: usize = 0x1000;
/// (page, bytes used)
static ROOM: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// Executable room within a 32-bit jump of `near`.
unsafe fn room(near: usize, len: usize) -> Result<usize, String> {
    let mut pages = ROOM.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((page, used)) = pages.iter_mut().find(|(p, u)| p.abs_diff(near) < 0x7000_0000 && u + len <= PAGE) {
        let at = *page + *used;
        *used += len.next_multiple_of(16);
        return Ok(at);
    }
    const STEP: usize = 0x1_0000;
    let home = near & !(STEP - 1);
    for i in 1..0x7000usize {
        for at in [home.checked_sub(i * STEP), home.checked_add(i * STEP)].into_iter().flatten() {
            if query(at).is_none_or(|m| m.State != MEM_FREE) {
                continue;
            }
            let page = VirtualAlloc(at as *const _, PAGE, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as usize;
            if page != 0 {
                pages.push((page, len.next_multiple_of(16)));
                return Ok(page);
            }
        }
    }
    Err("no memory near the game's code".into())
}

const JUMP: [u8; 6] = [0xff, 0x25, 0, 0, 0, 0];

unsafe fn put(at: usize, code: &[u8]) {
    std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len());
    FlushInstructionCache(GetCurrentProcess(), at as *const _, code.len());
}

fn jump_to(to: usize) -> Vec<u8> {
    [&JUMP[..], &to.to_le_bytes()].concat()
}

/// One of the game's functions.
pub struct Site {
    pub name: &'static str,
    /// Its own first bytes: whole instructions, five or more.
    pub own: &'static [u8],
    /// Offset in `own` of a RIP-relative operand that ends it.
    pub relative: Option<usize>,
}

#[derive(Debug, PartialEq)]
pub enum Placed {
    /// In front of a hook that was there.
    Chained,
    /// Directly on the game's code.
    Direct,
}

/// Where the entry's jump goes, and how to aim it elsewhere.
enum Entry {
    Near,
    Pointer(usize),
    Own,
}

unsafe fn entry(at: usize, own: &[u8]) -> Result<(Entry, usize), String> {
    if (0..own.len()).all(|i| std::ptr::read_volatile((at + i) as *const u8) == own[i]) {
        return Ok((Entry::Own, 0));
    }
    let b: [u8; 14] = bytes(at);
    let (kind, to) = if b[0] == 0xe9 {
        let rel = i32::from_le_bytes(b[1..5].try_into().unwrap());
        (Entry::Near, (at + 5).wrapping_add_signed(rel as isize))
    } else if b[..6] == JUMP {
        (Entry::Pointer(at + 6), usize::from_le_bytes(b[6..14].try_into().unwrap()))
    } else if b[..2] == [0x48, 0xb8] && b[10..12] == [0xff, 0xe0] {
        (Entry::Pointer(at + 2), usize::from_le_bytes(b[2..10].try_into().unwrap()))
    } else {
        return Err(format!("unknown code there: {b:02x?}"));
    };
    if !executable(to) {
        return Err(format!("its jump goes to {to:#x}, which is no code"));
    }
    Ok((kind, to))
}

/// Puts `ours` in front of the function at `at`; `next` is what ours goes on to.
///
/// # Safety
/// `at` is the mapped function `site` describes and `ours` has its signature.
pub unsafe fn hook(at: usize, site: &Site, ours: usize, next: &AtomicUsize) -> Result<Placed, String> {
    let first: [u8; 14] = bytes(at);
    std::thread::sleep(std::time::Duration::from_millis(20));
    if first != bytes::<14>(at) {
        return Err("it is being changed right now".into());
    }
    let (kind, to) = entry(at, site.own)?;
    match kind {
        Entry::Pointer(slot) => {
            next.store(to, Ordering::Release);
            store_pointer(slot, ours)?;
            Ok(Placed::Chained)
        }
        Entry::Near => {
            next.store(to, Ordering::Release);
            store_near(at, ours, &[])?;
            Ok(Placed::Chained)
        }
        Entry::Own => {
            let len = site.own.len();
            let copy = room(at, len + 14)?;
            let mut code = site.own.to_vec();
            if let Some(field) = site.relative {
                let old = i32::from_le_bytes(code[field..field + 4].try_into().unwrap());
                let aimed = (at + field + 4).wrapping_add_signed(old as isize);
                let new = i32::try_from(aimed as i64 - (copy + field + 4) as i64).map_err(|_| "its data is out of reach")?;
                code[field..field + 4].copy_from_slice(&new.to_le_bytes());
            }
            code.extend(jump_to(at + len));
            put(copy, &code);
            next.store(copy, Ordering::Release);
            store_near(at, ours, site.own)?;
            Ok(Placed::Direct)
        }
    }
}

/// `jmp ours` at `at`, by way of a relay near it. `own`: the game's instructions
/// there now, which no thread may be in the middle of; empty for a jump.
unsafe fn store_near(at: usize, ours: usize, own: &[u8]) -> Result<(), String> {
    if !one_line(at, 8) || at % 8 != 0 {
        return Err("its entry is not aligned".into());
    }
    let relay = room(at, 14)?;
    put(relay, &jump_to(ours));
    let rel = i32::try_from(relay as i64 - (at + 5) as i64).map_err(|_| "the relay is out of reach")?;
    let mut code: [u8; 8] = bytes(at);
    code[0] = 0xe9;
    code[1..5].copy_from_slice(&rel.to_le_bytes());
    if own.is_empty() {
        return store_pointer(at, usize::from_le_bytes(code));
    }
    for _ in 0..50 {
        if with_others_stopped(at + 1..at + own.len(), || store_pointer(at, usize::from_le_bytes(code)))? {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Err("a thread was always in the middle of it".into())
}

#[repr(align(16))]
struct Aligned(CONTEXT);

/// Runs `change` with the other threads suspended, unless one of them is in
/// `range`. Nothing is allocated while they are stopped.
unsafe fn with_others_stopped(range: std::ops::Range<usize>, change: impl FnOnce() -> Result<(), String>) -> Result<bool, String> {
    let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
    let (pid, me) = (GetCurrentProcessId(), GetCurrentThreadId());
    let mut threads: Vec<HANDLE> = Vec::with_capacity(1024);
    let mut e: THREADENTRY32 = std::mem::zeroed();
    e.dwSize = size_of::<THREADENTRY32>() as u32;
    let mut more = Thread32First(snapshot, &mut e) != 0;
    while more {
        if e.th32OwnerProcessID == pid && e.th32ThreadID != me && threads.len() < threads.capacity() {
            let t = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT, 0, e.th32ThreadID);
            if !t.is_null() {
                threads.push(t);
            }
        }
        more = Thread32Next(snapshot, &mut e) != 0;
    }
    CloseHandle(snapshot);
    let mut context: Aligned = std::mem::zeroed();
    let (mut stopped, mut inside) = (0, false);
    for &t in &threads {
        if SuspendThread(t) == u32::MAX {
            // (It has ended.)
            stopped += 1;
            continue;
        }
        stopped += 1;
        context.0.ContextFlags = CONTEXT_CONTROL_AMD64;
        if GetThreadContext(t, &mut context.0) != 0 && range.contains(&(context.0.Rip as usize)) {
            inside = true;
            break;
        }
    }
    let done = if inside { None } else { Some(change()) };
    for &t in &threads[..stopped] {
        ResumeThread(t);
    }
    for &t in &threads {
        CloseHandle(t);
    }
    done.transpose().map(|d| d.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    extern "system" fn ours(x: usize) -> usize {
        let next: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(NEXT.load(Ordering::Acquire)) };
        next(x) + 1000
    }
    extern "system" fn launcher(x: usize) -> usize {
        x * 2
    }

    // mov rax, rcx; add rax, [rip+disp]; ret  (the scalar 7 lies at +0x20)
    const OWN: [u8; 10] = [0x48, 0x89, 0xc8, 0x48, 0x03, 0x05, 0x16, 0, 0, 0];
    const SITE: Site = Site { name: "test", own: &OWN, relative: Some(6) };

    unsafe fn function() -> usize {
        let at = VirtualAlloc(std::ptr::null(), PAGE, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as usize;
        put(at, &OWN);
        put(at + 10, &[0xc3]);
        *((at + 0x20) as *mut usize) = 7;
        at
    }

    /// One test: they share `NEXT`.
    #[test]
    fn own_code_and_every_launcher_jump_are_followed() {
        unsafe {
            let call = |at: usize, x| std::mem::transmute::<usize, extern "system" fn(usize) -> usize>(at)(x);
            let at = function();
            assert_eq!(call(at, 1), 8);
            assert_eq!(hook(at, &SITE, ours as *const () as usize, &NEXT), Ok(Placed::Direct));
            assert_eq!(call(at, 1), 1008, "the displaced instructions still find their operand");

            // Tequila's and the others' `detour` / `callhook`: a near jump by a relay.
            let at = function();
            let relay = at + 0x100;
            put(relay, &jump_to(launcher as *const () as usize));
            put(at, &[0xe9]);
            put(at + 1, &((relay - at - 5) as i32).to_le_bytes());
            assert_eq!(call(at, 5), 10);
            assert_eq!(hook(at, &SITE, ours as *const () as usize, &NEXT), Ok(Placed::Chained));
            assert_eq!(call(at, 5), 1010);

            // LMB's and Vodka's mixer hook: `jmp [rip]` with the address behind it.
            let at = function();
            put(at, &jump_to(launcher as *const () as usize));
            assert_eq!(hook(at, &SITE, ours as *const () as usize, &NEXT), Ok(Placed::Chained));
            assert_eq!(call(at, 5), 1010);

            let at = function();
            put(at, &[0x48, 0xb8]);
            put(at + 2, &(launcher as *const () as usize).to_le_bytes());
            put(at + 10, &[0xff, 0xe0]);
            // (The address is not in one cache line for every place; here it is.)
            assert_eq!(hook(at, &SITE, ours as *const () as usize, &NEXT), Ok(Placed::Chained));
            assert_eq!(call(at, 5), 1010);
        }
    }

    #[test]
    fn unknown_code_is_left_alone() {
        unsafe {
            let at = function();
            put(at, &[0x90, 0x90, 0x90]);
            let before: [u8; 14] = bytes(at);
            let next = AtomicUsize::new(0);
            assert!(hook(at, &SITE, ours as *const () as usize, &next).is_err());
            assert_eq!(before, bytes::<14>(at));
        }
    }
}
