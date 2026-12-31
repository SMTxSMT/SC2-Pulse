//! The game (1.0.2.1, the one build every launcher here runs): where its code
//! and data are, and what this mod adds. The offsets are the launchers' own
//! (LarpCity, larp-more-better, Vodka, Darner, Tequila; GPL-3.0-or-later).
use crate::patch::{self, bytes, hook, readable, Placed, Site};
use crate::{capture, gyro, host, runtime, say, sdl, triggers};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const OUTPUT_STEP: usize = 0x4e5_9960;
const LOOK_PULL: usize = 0xe4_e3d0;
const SHAKE: usize = 0x112_d920;
const TRACKS: usize = 0x223_4860;
const LOOKUP: usize = 0x83_ca10;
const FIND: usize = 0x83_ca40;
const SUBMIT: usize = 0x112_d9d0;
const SHAKE_MANAGER: usize = 0xab7_78d0;
const APPLY: usize = 0xc1_6250;
const APPLY_SLOT: usize = 0x65f_1cf0;
const GAIN_NAME: usize = 0x5ad_0dd4;
const XBOX_GAIN: [u8; 5] = [0xba, 0x1b, 0x18, 0x13, 0xf6];
const PS5_GAIN: [u8; 5] = [0xba, 0x79, 0xf1, 0x2a, 0xe4];

const MANAGER: usize = 0xa92_4088;
const PAD_HAPTICS_ID: usize = 0xaa3_6944;
const GROUP_COUNT: usize = 0x14;
const GROUPS: usize = 0x18;
const GROUP_SIZE: usize = 0x820;
const GROUP_BUFFERS: usize = 0x670;
const GROUP_CHANNELS: usize = 0x7d0;
const FRAME: usize = 256;

const ENGINE_TIME_MS: usize = 0xabb_ef40;
const UI_FRONTEND_ACTIVE: usize = 0x984_8c01;
const USER_PAUSE: usize = 0xabb_e2e0;
const MENU_PAUSE: usize = 0xabb_e2e1;
const SYS_PAUSE: usize = 0x744_6278;
const LOCAL_PLAYER: usize = 0xab5_6e38;
const UI_HUD_MGR: usize = 0x999_abd8;
const HUD_STD_STATE_VFN: usize = 0x4df_8430;
const HUD_QUICK_SELECT: u32 = 0x2c79_0e9c;
const HUD_PAUSE_MENU: u32 = 0x01c4_6ad2;
const HUD_SHOP_MENU: u32 = 0x4ce0_2008;

const OUTPUT_SITE: Site = Site {
    name: "stereo haptics",
    own: &[0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xa0, 0, 0, 0],
    relative: None,
};
const LOOK_SITE: Site = Site { name: "gyro aim", own: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53], relative: None };
const SHAKE_SITE: Site = Site {
    name: "PS5 rumble levels",
    own: &[0x48, 0x83, 0xec, 0x38, 0xc5, 0xf2, 0x59, 0x05, 0x64, 0xa8, 0x71, 0x05],
    relative: Some(8),
};
const TRACKS_SITE: Site = Site {
    name: "no doubled Xbox rumble",
    own: &[0x48, 0x83, 0xec, 0x38, 0xc5, 0xf2, 0x59, 0x05, 0x24, 0x39, 0x61, 0x04],
    relative: Some(8),
};
const LOOKUP_SITE: Site = Site { name: "PS5 engine haptics", own: &[0xff, 0xc9, 0x83, 0xf9, 0x04], relative: None };

/// Code that no launcher changes, by which the build is known.
const KNOWN: [(usize, &[u8]); 6] = [
    (FIND, &[0x56, 0x48, 0x83, 0xec, 0x20, 0x89, 0xce, 0x31, 0xc9, 0xe8]),
    (SUBMIT, &[0xc5, 0xf9, 0x6e, 0x44, 0x24, 0x28, 0xc4, 0xe2, 0x79, 0x18, 0x0d]),
    (OUTPUT_STEP + 17, &[0x48, 0x85, 0xf6, 0x75, 0x0b, 0x48, 0x81, 0xc4, 0xa0, 0, 0, 0, 0x5b, 0x5f, 0x5e, 0xc3]),
    (LOOK_PULL + 15, &[0x44, 0x24, 0x40, 0xc5, 0xf8, 0x29, 0x7c, 0x24, 0x30]),
    (SHAKE + 12, &[0xc5, 0xfa, 0x10, 0x0d, 0xa4, 0x95, 0xe9, 0x04]),
    (LOOKUP + 7, &[0xb8, 0x17, 0, 0, 0, 0x0f, 0xa3, 0xc8]),
];

static BASE: AtomicUsize = AtomicUsize::new(0);
static OUTPUT_NEXT: AtomicUsize = AtomicUsize::new(0);
static LOOK_NEXT: AtomicUsize = AtomicUsize::new(0);
static SHAKE_NEXT: AtomicUsize = AtomicUsize::new(0);
static TRACKS_NEXT: AtomicUsize = AtomicUsize::new(0);
static LOOKUP_NEXT: AtomicUsize = AtomicUsize::new(0);
static APPLY_NEXT: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn is_title(base: usize) -> bool {
    KNOWN.iter().all(|&(at, code)| {
        // SAFETY: readable, just asked.
        readable(base + at, code.len()) && unsafe { std::slice::from_raw_parts((base + at) as *const u8, code.len()) } == code
    }) && [ENGINE_TIME_MS, APPLY_SLOT, UI_HUD_MGR].iter().all(|&at| readable(base + at, 8))
}

/// The game: this program itself (native renderers) or an image the launcher mapped.
fn find_title() -> Option<usize> {
    let all = host::modules();
    let image = all.iter().copied().find(|&m| host::module_name(m).starts_with("larp-image-") && is_title(m));
    image.or_else(|| all.first().copied().filter(|&m| is_title(m)))
}

/// 0 nothing, 1 asked the launcher for it, 2 written here, 3 the player turned it off.
static EARLY: AtomicUsize = AtomicUsize::new(0);

/// Before the game runs: it reads its haptics gain once, as it starts, and
/// with the PS5's the pad mix is as loud as it was made to be. Tequila's native
/// version puts that in itself, after the mods have loaded, when asked by
/// `LARP_DS_PS5_FEEL`; where the game is mapped already, its launcher is done.
pub fn before_start() {
    let asked = std::env::var("LARP_DS_PS5_FEEL").unwrap_or_default().trim().to_ascii_lowercase();
    if matches!(asked.as_str(), "0" | "off" | "false" | "no") {
        EARLY.store(3, Ordering::Release);
        return;
    }
    let Some(base) = find_title() else { return };
    if host::modules().first() == Some(&base) {
        std::env::set_var("LARP_DS_PS5_FEEL", "1");
        EARLY.store(1, Ordering::Release);
        return;
    }
    // SAFETY: the game's code, which does not run yet; compared first.
    unsafe {
        let at = base + GAIN_NAME;
        if bytes::<5>(at) == XBOX_GAIN {
            let mut code: [u8; 8] = bytes(at);
            code[..5].copy_from_slice(&PS5_GAIN);
            if patch::store_pointer(at, usize::from_le_bytes(code)).is_ok() {
                EARLY.store(2, Ordering::Release);
            }
        }
    }
}

pub fn say_before_start() {
    match EARLY.load(Ordering::Acquire) {
        1 => say!("title: asked the launcher for the PS5 haptics gain"),
        2 => say!("title: PS5 haptics gain set"),
        3 => say!("title: PS5 feel is off in the launcher; left as it is"),
        _ => {}
    }
}

/// Waits until the game runs, when the launcher's hooks are all in, and goes in front of them.
pub fn attach() {
    let began = Instant::now();
    let base = loop {
        if let Some(base) = find_title() {
            break base;
        }
        if began.elapsed() > Duration::from_secs(600) {
            say!("title: NOT attached: the game (1.0.2.1) was not found in this process");
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    BASE.store(base, Ordering::Release);
    say!("title: found at {base:#x}, waiting for it to run");
    // SAFETY: the game's clock, readable by `is_title`.
    while unsafe { std::ptr::read_volatile((base + ENGINE_TIME_MS) as *const u32) } == 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(500));
    let c = runtime::config();
    // SAFETY: the functions of the build that `is_title` knows, with the signatures the launchers use for them.
    unsafe {
        let gain = bytes::<5>(base + GAIN_NAME);
        let ps5 = gain == PS5_GAIN;
        say!("title: haptics gain is the {}", if ps5 { "PS5's" } else { "Xbox's (quieter)" });
        let haptics = put(base, OUTPUT_STEP, &OUTPUT_SITE, output_step as *const () as usize, &OUTPUT_NEXT);
        capture::enabled(haptics);
        if c.gyro {
            put(base, LOOK_PULL, &LOOK_SITE, look as *const () as usize, &LOOK_NEXT);
        }
        if haptics && EARLY.load(Ordering::Acquire) != 3 {
            // Without the authored haptics, the Xbox's rumble stays whole.
            put(base, SHAKE, &SHAKE_SITE, shake as *const () as usize, &SHAKE_NEXT);
            put(base, TRACKS, &TRACKS_SITE, tracks as *const () as usize, &TRACKS_NEXT);
            put(base, LOOKUP, &LOOKUP_SITE, engine_lookup as *const () as usize, &LOOKUP_NEXT);
        }
        if c.triggers {
            let slot = base + APPLY_SLOT;
            let next = std::ptr::read_volatile(slot as *const usize);
            if next != base + APPLY && !patch::executable(next) {
                say!("title: NOT in: trigger vibration (its slot holds {next:#x})");
            } else {
                APPLY_NEXT.store(next, Ordering::Release);
                match patch::store_pointer(slot, apply as *const () as usize) {
                    Ok(()) => say!("title: in: trigger vibration"),
                    Err(why) => say!("title: NOT in: trigger vibration: {why}"),
                }
            }
        }
    }
}

unsafe fn put(base: usize, at: usize, site: &Site, ours: usize, next: &AtomicUsize) -> bool {
    match hook(base + at, site, ours, next) {
        Ok(how) => {
            say!("title: in: {} ({})", site.name, if how == Placed::Chained { "in front of the launcher's hook" } else { "directly" });
            true
        }
        Err(why) => {
            say!("title: NOT in: {}: {why}", site.name);
            false
        }
    }
}

macro_rules! next {
    ($next:ident as $ty:ty) => {
        // SAFETY: stored before the hook that leads here went in, and of this signature.
        unsafe { std::mem::transmute::<usize, $ty>($next.load(Ordering::Acquire)) }
    };
}

/// The game's `PadHaptics` mix group.
unsafe fn pad_haptics_group(base: usize) -> Option<usize> {
    let manager = std::ptr::read_volatile((base + MANAGER) as *const usize);
    if manager == 0 {
        return None;
    }
    let id = std::ptr::read_volatile((base + PAD_HAPTICS_ID) as *const u16);
    let count = std::ptr::read_volatile((manager + GROUP_COUNT) as *const u32);
    let groups = std::ptr::read_volatile((manager + GROUPS) as *const usize);
    (id != 0xffff && u32::from(id) < count && groups != 0).then(|| groups + usize::from(id) * GROUP_SIZE)
}

/// On the game's mixer thread, for each live group, 187.5 times a second.
extern "system" fn output_step(group: usize) -> usize {
    if sdl::sc2_output() {
        let base = BASE.load(Ordering::Relaxed);
        // SAFETY: the game's globals and its live group, as the launchers read them.
        unsafe {
            if pad_haptics_group(base) == Some(group) {
                let channels = std::ptr::read_volatile((group + GROUP_CHANNELS) as *const u32);
                let buffers = (group + GROUP_BUFFERS) as *const *const f32;
                let left = if channels > 0 { std::ptr::read_volatile(buffers) } else { std::ptr::null() };
                let right = if channels >= 2 { std::ptr::read_volatile(buffers.add(1)) } else { left };
                if !left.is_null() && !right.is_null() {
                    capture::push(std::slice::from_raw_parts(left, FRAME), std::slice::from_raw_parts(right, FRAME));
                }
            }
        }
    }
    next!(OUTPUT_NEXT as extern "system" fn(usize) -> usize)(group)
}

fn ps5_level(v: f32) -> i32 {
    if v.is_nan() || v <= 0.0 { 0 } else { v.min(1.0).mul_add(254.0, 1.0) as i32 }
}

extern "system" fn shake(duration: i32, intensity: f32, delay: i32) -> usize {
    if !sdl::sc2_output() {
        return next!(SHAKE_NEXT as extern "system" fn(i32, f32, i32) -> usize)(duration, intensity, delay);
    }
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the game's own function, checked by `is_title`.
    let submit: extern "system" fn(usize, i32, i32, i32, i32, i32) -> usize = unsafe { std::mem::transmute(base + SUBMIT) };
    let level = ps5_level(intensity);
    submit(base + SHAKE_MANAGER, duration, level, duration, level, delay)
}

/// The Xbox's rumble tracks say what the authored haptics say better.
extern "system" fn tracks(duration: i32, intensity: f32) -> usize {
    if sdl::sc2_output() {
        return 0;
    }
    next!(TRACKS_NEXT as extern "system" fn(i32, f32) -> usize)(duration, intensity)
}

/// The PS5's engine haptics for the vehicle classes that have their own there.
extern "system" fn engine_lookup(class: u32) -> usize {
    let key = match class {
        1 => 0xb021_20b1,
        2 => 0x95e6_2057,
        3 => 0x9fee_c5bd,
        5 => 0x8097_c4c8,
        _ => 0,
    };
    if key != 0 && sdl::sc2_output() {
        // SAFETY: the game's own function, checked by `is_title`.
        let find: extern "system" fn(u32) -> usize = unsafe { std::mem::transmute(BASE.load(Ordering::Relaxed) + FIND) };
        let found = find(key);
        if found != 0 {
            return found;
        }
    }
    next!(LOOKUP_NEXT as extern "system" fn(u32) -> usize)(class)
}

unsafe extern "system" fn apply(pad: *mut c_void, list: *const c_void) -> u8 {
    let result = next!(APPLY_NEXT as unsafe extern "system" fn(*mut c_void, *const c_void) -> u8)(pad, list);
    if sdl::sc2_output() {
        triggers::capture(BASE.load(Ordering::Relaxed), list);
    }
    result
}

fn ptr_ok(at: usize) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

unsafe fn get<T: Copy>(at: usize) -> T {
    (at as *const T).read_unaligned()
}

unsafe fn hud_visible(base: usize, entries: usize, count: usize, hash: u32) -> bool {
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = entries + mid * 16;
        match get::<u32>(entry).cmp(&hash) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                let part: usize = get(entry + 8);
                if !ptr_ok(part) {
                    return false;
                }
                let table: usize = get(part);
                if !ptr_ok(table)
                    || get::<usize>(table + 0x28) != base + HUD_STD_STATE_VFN
                    || get::<u8>(part + 0x3a) != 2
                    || get::<u16>(part + 0x38) != 0
                {
                    return false;
                }
                let shown: u32 = get(part + 0x34);
                return shown & 2 != 0 || shown & 1 == 0;
            }
        }
    }
    false
}

/// In play, with no menu, pause or weapon wheel. On the game's thread.
unsafe fn in_play(base: usize) -> bool {
    if [UI_FRONTEND_ACTIVE, USER_PAUSE, MENU_PAUSE, SYS_PAUSE].iter().any(|&at| get::<u8>(base + at) != 0)
        || get::<usize>(base + LOCAL_PLAYER) == 0
    {
        return false;
    }
    let hud: usize = get(base + UI_HUD_MGR);
    if !ptr_ok(hud) {
        return true;
    }
    let (entries, count): (usize, usize) = (get(hud + 0x20), get::<u16>(hud + 0x28).into());
    if !(1..=4096).contains(&count) || !ptr_ok(entries) {
        return true;
    }
    ![HUD_PAUSE_MENU, HUD_SHOP_MENU, HUD_QUICK_SELECT].iter().any(|&h| hud_visible(base, entries, count, h))
}

/// The last turn taken: the camera block, when, the game's clock, the angles.
static LAST: Mutex<Option<(usize, Instant, u32, [f32; 2])>> = Mutex::new(None);

/// The turn for `block`. Further cameras of the same game tick get the first one's.
fn turn(block: usize, ms: u32, take: impl FnOnce() -> [f32; 2]) -> [f32; 2] {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((before, at, then, angles)) = *last {
        let since = at.elapsed();
        if before != block && (since < Duration::from_micros(1500) || (ms != 0 && ms == then && since < Duration::from_millis(50))) {
            return angles;
        }
    }
    let angles = take();
    *last = Some((block, Instant::now(), ms, angles));
    angles
}

/// The game reads the look input of one camera into `block`; the gyro's angles are added to what it found.
extern "system" fn look(block: usize, flags: u32) {
    next!(LOOK_NEXT as extern "system" fn(usize, u32))(block, flags);
    if !gyro::pending() || !ptr_ok(block) {
        return;
    }
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the live block the game just filled, laid out as the launchers' mouse aim has it.
    unsafe {
        if !in_play(base) {
            gyro::take();
            return;
        }
        let f = |at: usize| get::<f32>(block + at);
        // The game itself holds the view still here (cutscenes, scripted cameras).
        if get::<u32>(block + 0x34c) == 0 || (f(0x20) == 0.0 && f(0x24) == 0.0) || (f(0x30) == 0.0 && f(0x34) == 0.0) {
            return;
        }
        let zoom = |z: f32| if z.is_finite() && (0.02..=2.0).contains(&z) { z } else { 1.0 };
        let ms: u32 = get(base + ENGINE_TIME_MS);
        let [yaw, pitch] = turn(block, ms, gyro::take);
        if yaw == 0.0 && pitch == 0.0 {
            return;
        }
        for (at, add) in [(0, yaw * zoom(f(0x30))), (4, pitch * zoom(f(0x34)))] {
            let is = f(at);
            ((block + at) as *mut f32).write_unaligned(if is.is_finite() { is + add } else { add });
        }
        // As a stick's look leaves it: input, now.
        ((block + 0x8c) as *mut f32).write_unaligned(1.0);
        ((block + 0x90) as *mut u32).write_unaligned(ms);
        ((block + 0x94) as *mut u8).write(1);
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            say!("gyro: first turn given to the camera");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rumble_levels_are_the_ps5s() {
        assert_eq!([0.0, -1.0, f32::NAN, 0.02, 0.5, 2.0].map(ps5_level), [0, 0, 0, 6, 128, 255]);
    }

    #[test]
    fn a_second_camera_of_a_tick_shares_the_turn_and_the_next_tick_takes_anew() {
        assert_eq!(turn(0x1000, 5, || [1.0, 2.0]), [1.0, 2.0]);
        assert_eq!(turn(0x2000, 5, || panic!("shared")), [1.0, 2.0]);
        assert_eq!(turn(0x1000, 6, || [3.0, 0.0]), [3.0, 0.0]);
    }
}
