//! The launcher's own SDL3. Its exports each jump through a pointer in a table
//! (SDL's "dynamic API"); four of those pointers are replaced. Everything here
//! that touches a pad runs in the launcher's SDL thread, inside its own calls.
use crate::gyro::Motion;
use crate::{host, patch, runtime, say, triggers};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

pub type Gamepad = *mut c_void;

macro_rules! api {
    ($($field:ident: $name:literal => $ty:ty,)*) => {
        pub struct Sdl { $(pub $field: $ty,)* }
        unsafe fn bind(m: windows_sys::Win32::Foundation::HMODULE) -> Result<Sdl, String> {
            Ok(Sdl { $($field: std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(
                GetProcAddress(m, concat!($name, "\0").as_ptr()).ok_or(concat!("SDL3.dll has no ", $name))?),)* })
        }
    };
}

api! {
    version: "SDL_GetVersion" => unsafe extern "C" fn() -> c_int,
    free: "SDL_free" => unsafe extern "C" fn(*mut c_void),
    gamepads: "SDL_GetGamepads" => unsafe extern "C" fn(*mut c_int) -> *mut u32,
    from_id: "SDL_GetGamepadFromID" => unsafe extern "C" fn(u32) -> Gamepad,
    vendor: "SDL_GetGamepadVendor" => unsafe extern "C" fn(Gamepad) -> u16,
    product: "SDL_GetGamepadProduct" => unsafe extern "C" fn(Gamepad) -> u16,
    path: "SDL_GetGamepadPath" => unsafe extern "C" fn(Gamepad) -> *const c_char,
    name: "SDL_GetGamepadName" => unsafe extern "C" fn(Gamepad) -> *const c_char,
    button: "SDL_GetGamepadButton" => unsafe extern "C" fn(Gamepad, c_int) -> bool,
    axis: "SDL_GetGamepadAxis" => unsafe extern "C" fn(Gamepad, c_int) -> i16,
    set_sensor: "SDL_SetGamepadSensorEnabled" => unsafe extern "C" fn(Gamepad, c_int, bool) -> bool,
    sensor_data: "SDL_GetGamepadSensorData" => unsafe extern "C" fn(Gamepad, c_int, *mut f32, c_int) -> bool,
}

static SDL: OnceLock<Sdl> = OnceLock::new();
static UPDATE: AtomicUsize = AtomicUsize::new(0);
static CLOSE: AtomicUsize = AtomicUsize::new(0);
static RUMBLE: AtomicUsize = AtomicUsize::new(0);
static QUIT: AtomicUsize = AtomicUsize::new(0);

/// The Steam Controller was used last, not another pad.
static IN_USE: AtomicBool = AtomicBool::new(true);

/// The haptics are the Steam Controller's now.
pub fn sc2_output() -> bool {
    IN_USE.load(Ordering::Relaxed) && crate::capture::capturing()
}

/// The table's pointer an export jumps through: `[rex.w] jmp [rip + n]`.
unsafe fn slot(export: usize) -> Option<usize> {
    let b: [u8; 7] = patch::bytes(export);
    let (at, skip) = match b {
        [0x48, 0xff, 0x25, ..] => (3, 7),
        [0xff, 0x25, ..] => (2, 6),
        _ => return None,
    };
    let rel = i32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let slot = (export + skip).wrapping_add_signed(rel as isize);
    (slot % 8 == 0 && patch::readable(slot, 8)).then_some(slot)
}

/// `Ok(false)`: SDL is not loaded yet.
pub fn attach() -> Result<bool, String> {
    // SAFETY: a terminated name; SDL3's exports with SDL 3's signatures.
    unsafe {
        let m = GetModuleHandleW(windows_sys::core::w!("SDL3.dll"));
        if m.is_null() {
            return Ok(false);
        }
        let sdl = bind(m)?;
        // The first call through the table fills it in; a hook from before would be lost.
        let v = (sdl.version)();
        let hooks: [(&str, *const u8, usize, &AtomicUsize); 4] = [
            ("SDL_CloseGamepad", c"SDL_CloseGamepad".as_ptr().cast(), close as *const () as usize, &CLOSE),
            ("SDL_RumbleGamepad", c"SDL_RumbleGamepad".as_ptr().cast(), rumble as *const () as usize, &RUMBLE),
            ("SDL_Quit", c"SDL_Quit".as_ptr().cast(), quit as *const () as usize, &QUIT),
            // (Last: it starts the rest.)
            ("SDL_UpdateGamepads", c"SDL_UpdateGamepads".as_ptr().cast(), update as *const () as usize, &UPDATE),
        ];
        let mut slots = [0; 4];
        for (to, (name, symbol, ..)) in slots.iter_mut().zip(&hooks) {
            let export = GetProcAddress(m, *symbol).ok_or(format!("SDL3.dll has no {name}"))?;
            *to = slot(export as usize).ok_or(format!("{name} is not what an official SDL3.dll has"))?;
        }
        let _ = SDL.set(sdl);
        runtime::start_with_trigger_vibration(triggers::vibration);
        for (at, (_, _, ours, next)) in slots.into_iter().zip(hooks) {
            next.store(std::ptr::read_volatile(at as *const usize), Ordering::Release);
            patch::store_pointer(at, ours)?;
        }
        say!("sdl: attached to SDL {}.{}.{}", v / 1_000_000, v / 1000 % 1000, v % 1000);
    }
    Ok(true)
}

struct Pads {
    looked: Option<Instant>,
    ids: Vec<u32>,
    sc2: Option<(Gamepad, Option<Motion>)>,
    focus: (Option<Instant>, bool),
}
// SAFETY: the pointers are only used in SDL's thread; the lock is for the compiler.
unsafe impl Send for Pads {}
static PADS: Mutex<Pads> = Mutex::new(Pads { looked: None, ids: Vec::new(), sc2: None, focus: (None, false) });

fn pads() -> std::sync::MutexGuard<'static, Pads> {
    PADS.lock().unwrap_or_else(|e| e.into_inner())
}

macro_rules! next {
    ($next:ident as $ty:ty) => {
        std::mem::transmute::<usize, $ty>($next.load(Ordering::Acquire))
    };
}

unsafe fn text(s: *const c_char) -> Option<String> {
    (!s.is_null()).then(|| CStr::from_ptr(s).to_string_lossy().into_owned())
}

unsafe fn pressed(sdl: &Sdl, pad: Gamepad) -> bool {
    // (Not the paddles and what lies behind them: a resting hand touches those.)
    (0..15).any(|b| (sdl.button)(pad, b)) || (0..6).any(|a| (sdl.axis)(pad, a).unsigned_abs() > 12000)
}

unsafe extern "C" fn update() {
    next!(UPDATE as unsafe extern "C" fn())();
    let Some(sdl) = SDL.get() else { return };
    let mut p = pads();
    if p.looked.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
        p.looked = Some(Instant::now());
        look_for_pads(sdl, &mut p);
    }
    if p.focus.0.is_none_or(|t| t.elapsed() > Duration::from_millis(50)) {
        p.focus = (Some(Instant::now()), host::focused());
    }
    let Pads { ids, sc2: Some((pad, motion)), focus, .. } = &mut *p else { return };
    let (lt, rt) = ((sdl.axis)(*pad, 4), (sdl.axis)(*pad, 5));
    runtime::trigger_positions(*pad as usize, [lt, rt]);
    let mine = pressed(sdl, *pad);
    if mine {
        in_use(true);
    } else if ids.iter().map(|&id| (sdl.from_id)(id)).any(|other| !other.is_null() && other != *pad && pressed(sdl, other)) {
        in_use(false);
    }
    if let Some(motion) = motion {
        let c = runtime::config();
        let aiming = f32::from(lt) >= c.gyro_trigger_percent / 100.0 * 32767.0;
        motion.read(sdl, *pad, aiming && focus.1 && IN_USE.load(Ordering::Relaxed));
    }
}

fn in_use(on: bool) {
    if IN_USE.swap(on, Ordering::Relaxed) != on {
        say!("{}", if on { "the Steam Controller is in use again" } else { "another controller is in use: haptics and gyro pause" });
    }
}

/// The pads the launcher has open. Finds the Steam Controller also when it was opened before this mod was there.
unsafe fn look_for_pads(sdl: &Sdl, p: &mut Pads) {
    let mut n = 0;
    let list = (sdl.gamepads)(&mut n);
    p.ids.clear();
    if list.is_null() {
        return;
    }
    p.ids.extend_from_slice(std::slice::from_raw_parts(list, n.max(0) as usize));
    (sdl.free)(list.cast());
    if p.sc2.is_some() {
        return;
    }
    for &id in &p.ids {
        let pad = (sdl.from_id)(id);
        if pad.is_null() {
            continue;
        }
        let (vendor, product) = ((sdl.vendor)(pad), (sdl.product)(pad));
        if vendor == 0x28de && matches!(product, 0x1304 | 0x1305) {
            runtime::opened(pad as usize, vendor, product, text((sdl.path)(pad)), text((sdl.name)(pad)).unwrap_or_default());
            p.sc2 = Some((pad, Motion::open(sdl, pad)));
            IN_USE.store(true, Ordering::Relaxed);
            return;
        }
    }
}

unsafe extern "C" fn close(pad: Gamepad) {
    {
        let mut p = pads();
        if p.sc2.as_ref().is_some_and(|(sc2, _)| *sc2 == pad) {
            p.sc2 = None;
            crate::gyro::take();
            runtime::closed(pad as usize);
        }
    }
    next!(CLOSE as unsafe extern "C" fn(Gamepad))(pad)
}

unsafe extern "C" fn rumble(pad: Gamepad, low: u16, high: u16, ms: u32) -> bool {
    let real = next!(RUMBLE as unsafe extern "C" fn(Gamepad, u16, u16, u32) -> bool);
    match runtime::rumble(pad as usize, low, high, ms) {
        runtime::Rumble::Pass => real(pad, low, high, ms),
        runtime::Rumble::StopOnce => real(pad, 0, 0, 0),
        runtime::Rumble::Withhold => true,
    }
}

unsafe extern "C" fn quit() {
    pads().sc2 = None;
    runtime::stop();
    next!(QUIT as unsafe extern "C" fn())()
}
