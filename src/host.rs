//! This DLL's place in the process: its folder, whether to run at all, and the start order.
use crate::{say, sdl, title};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
};
use windows_sys::Win32::System::ProcessStatus::EnumProcessModules;
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, GetCurrentProcessId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
};

static MODULE: AtomicUsize = AtomicUsize::new(0);

pub fn set_module(module: HMODULE) {
    MODULE.store(module as usize, Ordering::Release);
}

fn path_of(module: HMODULE) -> PathBuf {
    let mut buf = vec![0u16; 32768];
    // SAFETY: room for the path.
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    PathBuf::from(OsString::from_wide(&buf[..n]))
}

/// `SC2Haptics.<ext>` beside this DLL, whatever the DLL itself is called.
pub fn beside(ext: &str) -> PathBuf {
    let own = MODULE.load(Ordering::Acquire);
    let own = path_of(own as HMODULE);
    own.with_file_name(format!("SC2Haptics.{ext}"))
}

pub fn modules() -> Vec<usize> {
    let mut found = vec![std::ptr::null_mut(); 2048];
    let mut bytes = 0;
    // SAFETY: room for as many handles as is said.
    let ok = unsafe {
        EnumProcessModules(GetCurrentProcess(), found.as_mut_ptr(), (found.len() * size_of::<HMODULE>()) as u32, &mut bytes)
    };
    if ok == 0 {
        return Vec::new();
    }
    found.truncate((bytes as usize / size_of::<HMODULE>()).min(found.len()));
    found.into_iter().map(|m| m as usize).collect()
}

pub fn module_name(module: usize) -> String {
    path_of(module as HMODULE).file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

fn holds(file: &Path, what: &[u8]) -> bool {
    std::fs::read(file).is_ok_and(|b| b.windows(what.len()).any(|w| w[0] == what[0] && w == what))
}

/// A launcher build with this same haptics code compiled in: two streams on
/// one controller would fight, so the mod leaves it alone.
fn built_in() -> Option<String> {
    let own = MODULE.load(Ordering::Acquire);
    let folder = path_of(std::ptr::null_mut()).parent()?.to_owned();
    modules().into_iter().filter(|&m| m != own).map(|m| path_of(m as HMODULE)).find_map(|file| {
        let near = file.parent().is_some_and(|p| p == folder);
        let name = file.file_name()?.to_string_lossy().into_owned();
        // (Written so that this DLL does not hold the text itself.)
        let mark: Vec<u8> = b"TD3I`HBJO`QFSDFOU".iter().map(|b| b - 1).collect();
        (near && holds(&file, &mark)).then_some(name)
    })
}

/// The game's window has the keyboard: also when a launcher shows it inside its own.
pub fn focused() -> bool {
    if crate::runtime::config().background {
        return true;
    }
    // SAFETY: plain queries; a sized struct.
    unsafe {
        let own = GetCurrentProcessId();
        let mut pid = 0;
        let front = GetForegroundWindow();
        let thread = GetWindowThreadProcessId(front, &mut pid);
        if pid == own {
            return true;
        }
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = size_of::<GUITHREADINFO>() as u32;
        if thread == 0 || GetGUIThreadInfo(thread, &mut info) == 0 || info.hwndFocus.is_null() {
            return false;
        }
        GetWindowThreadProcessId(info.hwndFocus, &mut pid);
        pid == own
    }
}

pub fn run() {
    let mut pinned = std::ptr::null_mut();
    // SAFETY: an address inside this module. Pinned: the game may call into it until it ends.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            run as *const () as *const u16,
            &mut pinned,
        )
    };
    let name: Vec<u16> = format!("Local\\SC2HapticsMod-{}", std::process::id()).encode_utf16().chain([0]).collect();
    // SAFETY: a terminated name; the handle is kept for the life of the process.
    let twice = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()).is_null() || GetLastError() == ERROR_ALREADY_EXISTS };
    if twice {
        return;
    }
    let c = crate::runtime::config();
    crate::log::open(&c.log_path.clone().unwrap_or_else(|| beside("log")));
    say!("SC2 Haptics mod {} in {}", env!("CARGO_PKG_VERSION"), module_name(0));
    if c.disabled {
        say!("off (SC2H_DISABLE = 1)");
        return;
    }
    if let Some(file) = built_in() {
        say!("standing down: {file} already has Steam Controller haptics built in");
        return;
    }
    title::say_before_start();
    std::thread::spawn(|| title::attach());
    // SDL starts with the game's input; hooked as soon as it is there.
    let mut said = false;
    loop {
        match sdl::attach() {
            Ok(true) => break,
            Ok(false) => {
                if !said {
                    say!("sdl: waiting for the launcher to load SDL3.dll");
                    said = true;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(why) => {
                say!("sdl: NOT attached, so the mod does nothing: {why}");
                return;
            }
        }
    }
}
