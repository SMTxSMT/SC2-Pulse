//! Loads the built mod beside a real, not running, game image and the real
//! SDL3, with hooks in the shapes the launchers use.
//! `harness <SC2Haptics.dll> <larp-image-*.dll> <SDL3.dll> real|dry|virtual|xbox`
use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, DONT_RESOLVE_DLL_REFERENCES};
use windows_sys::Win32::System::Memory::*;

static OUTPUTS: AtomicUsize = AtomicUsize::new(0);
static OUTPUT_REST: AtomicUsize = AtomicUsize::new(0);
static LOOKS: AtomicUsize = AtomicUsize::new(0);
static SHAKES: AtomicUsize = AtomicUsize::new(0);
static SUBMITS: AtomicUsize = AtomicUsize::new(0);
static LEVEL: AtomicUsize = AtomicUsize::new(0);
static APPLIES: AtomicUsize = AtomicUsize::new(0);

extern "system" fn output(group: usize) -> usize {
    OUTPUTS.fetch_add(1, SeqCst);
    let rest: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(OUTPUT_REST.load(SeqCst)) };
    rest(group)
}
extern "system" fn look(block: usize, flags: u32) {
    assert_eq!(flags, 0x55);
    unsafe { *(block as *mut [f32; 2]) = [0.0; 2] };
    LOOKS.fetch_add(1, SeqCst);
}
extern "system" fn shake(d: i32, i: f32, w: i32) -> usize {
    assert_eq!((d, i, w), (100, 0.5, 7));
    SHAKES.fetch_add(1, SeqCst);
    1
}
extern "system" fn submit(_m: usize, d: i32, a: i32, d2: i32, b: i32, w: i32) -> usize {
    assert_eq!((d, d2, w, a), (100, 100, 7, b));
    LEVEL.store(a as usize, SeqCst);
    SUBMITS.fetch_add(1, SeqCst);
    2
}
extern "system" fn apply(_: usize, _: usize) -> u8 {
    APPLIES.fetch_add(1, SeqCst);
    9
}

unsafe fn load(path: &str, flags: u32) -> usize {
    let w: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let m = LoadLibraryExW(w.as_ptr(), std::ptr::null_mut(), flags) as usize;
    assert!(m != 0, "{path}: {}", std::io::Error::last_os_error());
    m
}
unsafe fn write(at: usize, b: &[u8]) {
    let mut old = 0;
    assert!(VirtualProtect(at as _, b.len(), PAGE_EXECUTE_READWRITE, &mut old) != 0);
    std::ptr::copy_nonoverlapping(b.as_ptr(), at as *mut u8, b.len());
}
unsafe fn data<T>(at: usize, v: T) {
    let mut old = 0;
    assert!(VirtualProtect(at as _, size_of::<T>(), PAGE_READWRITE, &mut old) != 0);
    (at as *mut T).write_unaligned(v);
}
fn absolute(to: usize) -> Vec<u8> {
    [&[0xff, 0x25, 0, 0, 0, 0][..], &to.to_le_bytes()].concat()
}
unsafe fn near(home: usize) -> usize {
    (1..0x7000usize)
        .map(|i| VirtualAlloc(((home & !0xffff) - i * 0x10000) as _, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as usize)
        .find(|&p| p != 0)
        .unwrap()
}
/// As `larp_loader::detour`: a near jump to a relay, the rest filled.
unsafe fn detour(at: usize, len: usize, to: usize) -> usize {
    let own = std::slice::from_raw_parts(at as *const u8, len).to_vec();
    let page = near(at);
    write(page, &absolute(to));
    write(page + 16, &[&own[..], &absolute(at + len)].concat());
    let mut code = vec![0xcc; len];
    code[0] = 0xe9;
    code[1..5].copy_from_slice(&((page as i64 - at as i64 - 5) as i32).to_le_bytes());
    write(at, &code);
    page + 16
}

#[repr(C)]
struct Virtual {
    version: u32, kind: u16, pad: u16, vendor: u16, product: u16, axes: u16, buttons: u16, balls: u16, hats: u16,
    touchpads: u16, sensors: u16, pad2: [u16; 2], button_mask: u32, axis_mask: u32, name: *const c_char,
    touch: *const c_void, sensor: *const [u32; 2], rest: [*const c_void; 9],
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mode = a[4].as_str();
    // "real": the controller itself. "dry": a virtual one, everything but the sending.
    let early = mode == "real" || mode == "dry";
    unsafe {
        let base = load(&a[2], DONT_RESOLVE_DLL_REFERENCES);
        let hooks = |base: usize| {
            let rest = if early {
                detour(base + 0x4e5_9960, 17, output as *const () as usize)
            } else {
                // As LMB and Vodka: `jmp [rip]` in the entry itself.
                let at = base + 0x4e5_9960;
                let page = near(at);
                let own = std::slice::from_raw_parts(at as *const u8, 17).to_vec();
                write(page, &[&own[..], &absolute(at + 17)].concat());
                write(at, &absolute(output as *const () as usize));
                page
            };
            OUTPUT_REST.store(rest, SeqCst);
            detour(base + 0xe4_e3d0, 8, look as *const () as usize);
            if early {
                detour(base + 0x112_d920, 12, shake as *const () as usize);
            }
            data(base + 0x65f_1cf0, apply as *const () as usize);
        };
        if early { hooks(base) }
        let module = load(&a[1], 0);
        println!("gain bytes: {:02x?}", std::slice::from_raw_parts((base + 0x5ad_0dd4) as *const u8, 5));
        if !early { hooks(base) }

        // The game's state: in play, one mix group.
        let mut group = vec![0u8; 0x820];
        let g = group.as_mut_ptr() as usize;
        let (mut l, mut r) = ([0f32; 256], [0f32; 256]);
        *((g + 0x670) as *mut [*mut f32; 2]) = [l.as_mut_ptr(), r.as_mut_ptr()];
        *((g + 0x7d0) as *mut u32) = 2;
        let mut manager = vec![0u8; 0x40];
        let m = manager.as_mut_ptr() as usize;
        *((m + 0x14) as *mut u32) = 1;
        *((m + 0x18) as *mut usize) = g;
        data(base + 0xa92_4088, m);
        data(base + 0xaa3_6944, 0u16);
        data(base + 0xab5_6e38, 0x10_0000usize);

        let sdl = load(&a[3], 0);
        macro_rules! f { ($n:literal, $t:ty) => { std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(GetProcAddress(sdl as _, concat!($n, "\0").as_ptr()).expect($n)) } }
        let hint = f!("SDL_SetHint", unsafe extern "C" fn(*const u8, *const u8) -> bool);
        hint(c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS".as_ptr().cast(), c"1".as_ptr().cast());
        if mode != "real" {
            for h in [c"SDL_JOYSTICK_HIDAPI", c"SDL_JOYSTICK_RAWINPUT", c"SDL_JOYSTICK_DIRECTINPUT", c"SDL_JOYSTICK_WGI", c"SDL_XINPUT_ENABLED"] {
                hint(h.as_ptr().cast(), c"0".as_ptr().cast());
            }
        }
        assert!(f!("SDL_Init", unsafe extern "C" fn(u32) -> bool)(0x2000), "SDL_Init");
        let joystick = if mode != "real" {
            let sensors = [[1u32, 250f32.to_bits()], [2, 250f32.to_bits()]];
            let d = Virtual {
                version: size_of::<Virtual>() as u32, kind: 1, pad: 0, vendor: if mode == "xbox" { 0x45e } else { 0x28de }, product: if mode == "xbox" { 0x2ea } else { 0x1304 },
                axes: 6, buttons: 15, balls: 0, hats: 0, touchpads: 0, sensors: 2, pad2: [0; 2], button_mask: 0x7fff, axis_mask: 0x3f,
                name: c"Virtual pad".as_ptr(), touch: std::ptr::null(), sensor: sensors.as_ptr(), rest: [std::ptr::null(); 9],
            };
            let id = f!("SDL_AttachVirtualJoystick", unsafe extern "C" fn(*const Virtual) -> u32)(&d);
            assert!(id != 0, "virtual pad");
            f!("SDL_OpenJoystick", unsafe extern "C" fn(u32) -> *mut c_void)(id)
        } else { std::ptr::null_mut() };
        if mode == "dry" {
            // A virtual pad has no path; the mod wants one before it takes a pad.
            unsafe extern "C" fn path(_: *mut c_void) -> *const c_char { c"virtual".as_ptr() }
            let export = GetProcAddress(sdl as _, c"SDL_GetGamepadPath".as_ptr().cast()).unwrap() as usize;
            f!("SDL_GetVersion", unsafe extern "C" fn() -> c_int)();
            data((export + 7).wrapping_add_signed(*((export + 3) as *const i32) as isize), path as *const () as usize);
        }
        // Opened by the "launcher", before the mod has necessarily seen SDL.
        let update = f!("SDL_UpdateGamepads", unsafe extern "C" fn());
        let mut pads = Vec::new();
        for _ in 0..40 {
            update();
            std::thread::sleep(Duration::from_millis(25));
        }
        let mut n: c_int = 0;
        let list = f!("SDL_GetGamepads", unsafe extern "C" fn(*mut c_int) -> *mut u32)(&mut n);
        for i in 0..n as usize {
            pads.push(f!("SDL_OpenGamepad", unsafe extern "C" fn(u32) -> *mut c_void)(*list.add(i)));
        }
        println!("pads opened: {n}");

        // The game runs.
        data(base + 0xabb_ef40, 1000u32);
        std::thread::sleep(Duration::from_millis(1500));
        // (Its own function would need the running game.)
        write(base + 0x112_d9d0, &absolute(submit as *const () as usize));
        let call_output: extern "system" fn(usize) -> usize = std::mem::transmute(base + 0x4e5_9960);
        let call_look: extern "system" fn(usize, u32) = std::mem::transmute(base + 0xe4_e3d0);
        let call_shake: extern "system" fn(i32, f32, i32) -> usize = std::mem::transmute(base + 0x112_d920);
        let set_axis = f!("SDL_SetJoystickVirtualAxis", unsafe extern "C" fn(*mut c_void, c_int, i16) -> bool);
        let sensor = f!("SDL_SendJoystickVirtualSensorData", unsafe extern "C" fn(*mut c_void, c_int, u64, *const f32, c_int) -> bool);
        let mut block = vec![0u32; 0x200];
        let b = block.as_mut_ptr() as usize;
        *((b + 0x34c) as *mut u32) = 1;
        for at in [0x20, 0x24, 0x30, 0x34] { *((b + at) as *mut f32) = 1.0 }
        let (mut turned, mut unpulled, mut paused) = ([0f32; 2], [0f32; 2], [0f32; 2]);
        let begin = Instant::now();
        let seconds = 4.5;
        let mut frames = 0u32;
        while begin.elapsed().as_secs_f32() < seconds {
            let t = begin.elapsed().as_secs_f32();
            let phase = (t / 1.5) as u32;
            if !joystick.is_null() {
                for i in 0..4 { set_axis(joystick, i, 0); }
                set_axis(joystick, 4, if phase == 0 { -32768 } else { 32767 });
                set_axis(joystick, 5, -32768);
                sensor(joystick, 1, 0, [0f32, 9.8, 0.0].as_ptr(), 3);
                sensor(joystick, 2, 0, [-0.25f32, 0.5, 0.0].as_ptr(), 3);
            }
            data(base + 0xabb_e2e0, u8::from(phase == 2));
            update();
            for i in 0..256 {
                let s = 0.12 * ((frames * 256 + i as u32) as f32 * 60.0 / 48000.0 * std::f32::consts::TAU).sin();
                (*l.as_mut_ptr().add(i), *r.as_mut_ptr().add(i)) = match phase { 0 => (s, 0.0), 1 => (0.0, s), _ => (0.0, 0.0) };
            }
            call_output(g);
            data(base + 0xabb_ef40, 1000 + frames);
            call_look(b, 0x55);
            let got = *(b as *const [f32; 2]);
            let into = match phase { 0 => &mut unpulled, 1 => &mut turned, _ => &mut paused };
            into[0] += got[0];
            into[1] += got[1];
            frames += 1;
            let next = Duration::from_secs_f64(f64::from(frames) * 256.0 / 48000.0);
            if let Some(d) = next.checked_sub(begin.elapsed()) { std::thread::sleep(d) }
        }
        let answer = if early { call_shake(100, 0.5, 7) } else { 0 };
        let mut list = [0usize; 2];
        let call_apply: extern "system" fn(usize, usize) -> u8 = std::mem::transmute(*((base + 0x65f_1cf0) as *const usize));
        let applied = call_apply(0, list.as_mut_ptr() as usize);
        println!("frames {frames}: launcher's hooks ran: output {} look {} shake {} apply {} (returned {applied})", OUTPUTS.load(SeqCst), LOOKS.load(SeqCst), SHAKES.load(SeqCst), APPLIES.load(SeqCst));
        println!("shake returned {answer}, submitted {} at level {}", SUBMITS.load(SeqCst), LEVEL.load(SeqCst));
        println!("turn (yaw, pitch): LT released {unpulled:.3?}, LT held 1.5 s {turned:.3?}, held but paused {paused:.3?}; stamp {}", *((b + 0x94) as *const u8));
        let ran = OUTPUTS.load(SeqCst) == frames as usize && LOOKS.load(SeqCst) == frames as usize && applied == 9;
        for p in pads { f!("SDL_CloseGamepad", unsafe extern "C" fn(*mut c_void))(p) }
        std::thread::sleep(Duration::from_millis(300));
        f!("SDL_Quit", unsafe extern "C" fn())();
        println!("launcher hooks {}; module {module:#x}", if ran { "OK" } else { "BROKEN" });
    }
}
