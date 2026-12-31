//! Threads and shared state: which pad to play on (from the SDL calls), the
//! capture attach thread, and the stream thread that runs the engine every
//! packet period on a high-resolution waitable timer.

use crate::capture;
use crate::config::{Config, RumbleMode};
use crate::dsp::Source;
use crate::engine::{Engine, Sent, Sink};
use crate::hid::Hid;
use crate::protocol::{self, Report, Status};
use crate::ring::Ring;
use crate::say;
use crate::trackpad::{Trackpads, TriggerVibration};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Threading::{
    AvSetMmThreadCharacteristicsW, CreateWaitableTimerExW, GetCurrentThread, SetThreadPriority, SetWaitableTimer,
    WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, THREAD_PRIORITY_HIGHEST, TIMER_ALL_ACCESS,
};

static CONFIG: OnceLock<(Config, Vec<String>)> = OnceLock::new();

pub fn config() -> &'static Config {
    &CONFIG.get_or_init(|| {
        Config::from_env()
    }).0
}

#[derive(Clone)]
struct Target {
    path: String,
    name: String,
}

static TARGET: Mutex<Option<Target>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static PAD: AtomicUsize = AtomicUsize::new(0);
static TRIGGER_POSITIONS: AtomicU32 = AtomicU32::new(0);
/// 0: not streaming (rumble passes), 1: streaming, rumble not yet cleared, 2: cleared.
static RUMBLE_STATE: AtomicU8 = AtomicU8::new(0);
/// Whether the last rumble passed to SDL for our pad was not a stop.
static SDL_RUMBLING: AtomicBool = AtomicBool::new(false);
static WITHHELD: AtomicU64 = AtomicU64::new(0);
static RUMBLE_CALLS: AtomicU64 = AtomicU64::new(0);
static STOP: AtomicBool = AtomicBool::new(false);
static THREADS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

type TriggerSource = fn([f32; 2]) -> [Option<TriggerVibration>; 2];

pub fn start_with_trigger_vibration(trigger_source: TriggerSource) {
    let c = config();
    for w in &CONFIG.get().unwrap().1 {
        say!("setting: {w}");
    }
    if c.disabled {
        say!("off (SC2H_DISABLE = 1)");
        return;
    }
    let mut threads = lock(&THREADS);
    if !threads.is_empty() {
        return;
    }
    let _ = capture::RING.set(Ring::new(1 << 14));
    STOP.store(false, Ordering::Release);
    say!("settings: {}", c.summary());
    match std::thread::Builder::new().name("sc2h-stream".into()).spawn(move || stream(trigger_source)) {
        Ok(s) => threads.push(s),
        Err(e) => say!("ERROR: stream thread did not start: {e}"),
    }
}

pub fn stop() {
    let threads: Vec<_> = lock(&THREADS).drain(..).collect();
    if threads.is_empty() {
        return;
    }
    STOP.store(true, Ordering::Release);
    for t in threads {
        let _ = t.join();
    }
    capture::ENABLED.store(false, Ordering::Release);
    say!("stopped (SDL_Quit)");
}

pub fn has_target() -> bool { PAD.load(Ordering::Acquire) != 0 }

pub fn trigger_positions(pad: usize, [left, right]: [i16; 2]) {
    if pad != 0 && PAD.load(Ordering::Acquire) == pad {
        let positions = u32::from(left.max(0) as u16) | (u32::from(right.max(0) as u16) << 16);
        TRIGGER_POSITIONS.store(positions, Ordering::Release);
    }
}

pub fn opened(pad: usize, vendor: u16, product: u16, path: Option<String>, name: String) {
    let sc2 = vendor == 0x28de && matches!(product, 0x1304 | 0x1305);
    say!(
        "SDL opened {name:?} {vendor:04x}:{product:04x}{}",
        if sc2 { " (Steam Controller dongle)" } else { "" }
    );
    if !sc2 || config().disabled {
        return;
    }
    let Some(path) = path else {
        say!("  SDL gave no HID path for it; not streaming");
        return;
    };
    let mut t = lock(&TARGET);
    if t.is_some() {
        say!("  another Steam Controller already has the stream; this one gets SDL rumble");
        return;
    }
    say!("  streaming target: {path}");
    *t = Some(Target { path, name });
    TRIGGER_POSITIONS.store(0, Ordering::Release);
    PAD.store(pad, Ordering::Release);
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

pub fn closed(pad: usize) {
    if pad != 0 && PAD.load(Ordering::Acquire) == pad {
        let mut t = lock(&TARGET);
        say!("SDL closed the streaming pad {:?}", t.as_ref().map(|t| t.name.as_str()).unwrap_or(""));
        *t = None;
        PAD.store(0, Ordering::Release);
        TRIGGER_POSITIONS.store(0, Ordering::Release);
        RUMBLE_STATE.store(0, Ordering::Release);
        SDL_RUMBLING.store(false, Ordering::Release);
        MOTOR_LOW.store(0, Ordering::Relaxed);
        MOTOR_HIGH.store(0, Ordering::Relaxed);
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

pub enum Rumble {
    Pass,
    Withhold,
    /// First call after streaming began: clear what SDL may still be holding.
    StopOnce,
}

/// The game's latest motor levels for the streaming pad and when they lapse
/// (GetTickCount64 ms, 0: never), as SDL would hold them.
static MOTOR_GENERATION: AtomicU32 = AtomicU32::new(0);
static MOTOR_LOW: AtomicU32 = AtomicU32::new(0);
static MOTOR_HIGH: AtomicU32 = AtomicU32::new(0);
static MOTOR_UNTIL: AtomicU64 = AtomicU64::new(0);

fn tick_ms() -> u64 {
    // SAFETY: no arguments.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

/// LarpCity's ordinary rumble for the streaming pad. SDL's rumble reports make
/// the SC2 stop its PCM stream, so while the stream can play they are withheld
/// and (with `SC2H_RUMBLE=mix`) the levels are played inside the stream. When
/// it cannot play (device or capture missing), rumble passes to SDL as usual.
pub fn rumble(pad: usize, low: u16, high: u16, ms: u32) -> Rumble {
    rumble_at(pad, low, high, ms, crate::feedback::current())
}
pub fn rumble_at(pad: usize, low: u16, high: u16, ms: u32, generation: u32) -> Rumble {
    let c = config();
    if pad == 0 || PAD.load(Ordering::Acquire) != pad || c.rumble == RumbleMode::Sdl || c.dry_run {
        return Rumble::Pass;
    }
    if c.rumble == RumbleMode::Mix {
        MOTOR_LOW.store(low as u32, Ordering::Relaxed);
        MOTOR_HIGH.store(high as u32, Ordering::Relaxed);
        MOTOR_UNTIL.store(if ms == 0 { 0 } else { tick_ms() + ms as u64 }, Ordering::Relaxed);
        MOTOR_GENERATION.store(generation, Ordering::Release);
        RUMBLE_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    match RUMBLE_STATE.load(Ordering::Acquire) {
        0 => {
            SDL_RUMBLING.store(low != 0 || high != 0, Ordering::Release);
            Rumble::Pass
        }
        1 => {
            RUMBLE_STATE.store(2, Ordering::Release);
            WITHHELD.fetch_add(1, Ordering::Relaxed);
            // Any SDL rumble report makes the pad stop the PCM stream, so SDL is
            // told to stop only when it was left running rumble of ours.
            if SDL_RUMBLING.swap(false, Ordering::AcqRel) {
                Rumble::StopOnce
            } else {
                Rumble::Withhold
            }
        }
        _ => {
            WITHHELD.fetch_add(1, Ordering::Relaxed);
            Rumble::Withhold
        }
    }
}

/// The motor levels now (0..1).
fn motors() -> (f64, f64) {
    if !crate::feedback::accepts(MOTOR_GENERATION.load(Ordering::Acquire), crate::feedback::current()) { return (0.0, 0.0); }
    let until = MOTOR_UNTIL.load(Ordering::Relaxed);
    if until != 0 && tick_ms() >= until {
        return (0.0, 0.0);
    }
    (
        MOTOR_LOW.load(Ordering::Relaxed) as f64 / 65535.0,
        MOTOR_HIGH.load(Ordering::Relaxed) as f64 / 65535.0,
    )
}

struct RingSource(&'static Ring);

impl Source for RingSource {
    fn available(&self) -> usize {
        self.0.available()
    }
    fn pop(&mut self) -> Option<[f32; 2]> {
        self.0.pop()
    }
    fn skip(&mut self, n: usize) -> usize {
        self.0.skip(n)
    }
}

/// `SC2H_DRY_RUN`: accepts everything and confirms starts, sends nothing.
#[derive(Default)]
struct Dry {
    acks: Vec<Status>,
}

impl Sink for Dry {
    fn send(&mut self, r: &Report) -> Sent {
        if r[0] == protocol::CONFIGURE && r[1] == 2 {
            self.acks.push(Status { actuator: 0, flags: protocol::FLAG_ACCEPTED });
            self.acks.push(Status { actuator: 1, flags: protocol::FLAG_ACCEPTED });
        }
        Sent::Ok
    }
}

fn qpc() -> i64 {
    let mut t = 0;
    // SAFETY: room for the count.
    unsafe { QueryPerformanceCounter(&mut t) };
    t
}

fn db(x: f64) -> String {
    if x <= 1e-9 {
        "-inf".into()
    } else {
        format!("{:+.1}", 20.0 * x.log10())
    }
}

fn stream(trigger_source: TriggerSource) {
    let c = config();
    // SAFETY: this thread's own scheduling; a timer handle of our own.
    let timer = unsafe {
        let mut task = 0;
        if AvSetMmThreadCharacteristicsW(windows_sys::core::w!("Pro Audio"), &mut task).is_null() {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        }
        CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS)
    };
    if timer.is_null() {
        say!("ERROR: no high-resolution timer (Windows 10 1803 or newer is needed)");
        return;
    }
    let ring = loop {
        if let Some(r) = capture::RING.get() {
            break r;
        }
        if STOP.load(Ordering::Acquire) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let mut freq = 0;
    // SAFETY: room for the frequency.
    unsafe { QueryPerformanceFrequency(&mut freq) };
    let t0 = qpc();
    let ms = || (qpc() - t0) as f64 * 1000.0 / freq as f64;

    let mut eng = Engine::new(c);
    let mut pads = Trackpads::default();
    let period = eng.period_ms();
    let mut src = RingSource(ring);
    let mut dev: Option<Hid> = None;
    let mut dry = Dry::default();
    let mut seen_gen = 0;
    let mut retry_at = 0.0;
    let mut statuses = Vec::new();
    let mut next = ms();
    let mut late = 0u64;
    let mut last_stats = next;
    let mut prev = eng.counters;
    let mut prev_blocks = 0;
    let mut prev_withheld = 0;
    let mut prev_calls = 0;
    let mut prev_inputs = 0;
    let mut prev_pad_reports = (0, 0);
    let mut reference = None;
    let mut next_reference_probe = 0.0;
    let mut reference_active = false;

    let mut feedback_generation = crate::feedback::current();
    while !STOP.load(Ordering::Acquire) {
        let now = ms();
        let current_feedback = crate::feedback::current();
        if current_feedback != feedback_generation {
            if let Some(d) = dev.as_mut() {
                eng.shutdown(d);
                pads.tick(now, [None; 2], |r| d.send(r) == Sent::Ok);
            }
            eng.reset();
            ring.skip(ring.available());
            feedback_generation = current_feedback;
        }
        if current_feedback & 1 != 0 { ring.skip(ring.available()); }
        let gen = GENERATION.load(Ordering::Acquire);
        let target = lock(&TARGET).clone();
        if gen != seen_gen {
            if let Some(d) = dev.as_mut() {
                pads.tick(now, [None; 2], |r| d.send(r) == Sent::Ok);
                eng.shutdown(d);
            }
            pads.reset();
            dev = None;
            eng.reset();
            seen_gen = gen;
            retry_at = now;
            RUMBLE_STATE.store(0, Ordering::Release);
        }
        if dev.is_none() && !c.dry_run && now >= retry_at {
            if let Some(t) = &target {
                match Hid::open(&t.path) {
                    Ok(d) => {
                        say!("HID open: {}", t.path);
                        dev = Some(d);
                    }
                    Err(e) => {
                        say!("HID not opened (retrying in 2 s): {e}");
                        retry_at = now + 2000.0;
                    }
                }
            }
        }
        let ready = dev.is_some() || (c.dry_run && target.is_some());
        if reference.is_none() && now >= next_reference_probe {
            reference = crate::reference::find();
            if reference.is_some() {
                say!("DualSense PS5 reference connected: shared authored effects and mixer gain");
            }
            next_reference_probe = now + 250.0;
        }
        let want_layers = ready && !c.dry_run && capture::capturing() && current_feedback & 1 == 0;
        if let Some(reference) = reference {
            if want_layers != reference_active {
                reference.set_active(want_layers);
                reference_active = want_layers;
            }
            eng.set_output_gain(reference.gain());
        }
        let (low, high) = if ready { motors() } else { (0.0, 0.0) };
        let (play_low, play_high) = if eng.streaming() { (low, high) } else { (0.0, 0.0) };
        eng.set_rumble(play_low, play_high);
        let trigger_effects = if ready && current_feedback & 1 == 0 {
            let positions = TRIGGER_POSITIONS.load(Ordering::Acquire);
            trigger_source([positions as u16, (positions >> 16) as u16].map(|v| f32::from(v) / 32767.0))
        } else {
            [None; 2]
        };

        statuses.clear();
        if let Some(d) = dev.as_mut() {
            let alive = match d.poll(&mut statuses) {
                Ok(()) => {
                    // A muted controller receives no PCM or new tone reports.
                    let alive = current_feedback & 1 != 0 || eng.tick(now, &mut src, &statuses, d);
                    if alive {
                        pads.tick(now, trigger_effects, |r| d.send(r) == Sent::Ok);
                    }
                    alive
                }
                Err(e) => {
                    say!("pad lost: {e}");
                    false
                }
            };
            if !alive {
                dev = None;
                eng.reset();
                pads.reset();
                retry_at = now + 1000.0;
            }
        } else if c.dry_run && target.is_some() {
            statuses.append(&mut dry.acks);
            if current_feedback & 1 == 0 { eng.tick(now, &mut src, &statuses, &mut dry); }
            pads.tick(now, trigger_effects, |r| dry.send(r) == Sent::Ok);
        } else {
            eng.discard(&mut src);
        }
        if dev.is_none() || !eng.streaming() {
            RUMBLE_STATE.store(0, Ordering::Release);
        } else {
            let _ = RUMBLE_STATE.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire);
        }
        for e in eng.events.drain(..) {
            say!("{e}");
        }

        if now - last_stats >= 5000.0 {
            if prev_pad_reports != (pads.tones, pads.stops) {
                say!("trigger touchpads: {} tone reports, {} stop reports", pads.tones - prev_pad_reports.0, pads.stops - prev_pad_reports.1);
                prev_pad_reports = (pads.tones, pads.stops);
            }
            let secs = (now - last_stats) / 1000.0;
            let k = eng.counters;
            let lv = eng.levels();
            let blocks = ring.blocks.load(Ordering::Relaxed);
            let withheld = WITHHELD.load(Ordering::Relaxed);
            let inputs = dev.as_ref().map_or(prev_inputs, |d| d.inputs.load(Ordering::Relaxed));
            let rms_in = (lv.sum_sq_in / (lv.frames_in.max(1) * 2) as f64).sqrt();
            let rms_out = (lv.sum_sq_out / lv.samples_out.max(1) as f64).sqrt();
            let per_grip = (lv.samples_out / 2).max(1) as f64;
            let (rms_l, rms_r) = ((lv.sum_sq_grip[0] / per_grip).sqrt(), (lv.sum_sq_grip[1] / per_grip).sqrt());
            say!(
                "stats {:.0}s: mixer {:.1} blocks/s (dropped {}, contended {}) | buffer floor {:.1} ms, ratio {:+.0} ppm | sent {:.1}/s ({} silent, {} busy) | {:?} | arms {} retries {} unconfirmed {} pad-stops {} rejected {} | starved {} trimmed {:.1} ms late {} | in peak {} rms {} dBFS -> out peak {} rms {} dBFS (left grip {} right {}) | clipped source {:.2}% output {:.2}% | pad events {} (overrun {} needs-more {} enough {}) inputs {:.0}/s | game rumble {} calls, now low {:.2} high {:.2} -> played {:.2} / {:.2}, kept from SDL {}",
                secs,
                (blocks - prev_blocks) as f64 / secs,
                ring.dropped_blocks.load(Ordering::Relaxed),
                capture::CONTENDED.load(Ordering::Relaxed),
                eng.floor_frames() / 48.0,
                (eng.ratio - 1.0) * 1e6,
                (k.packets - prev.packets) as f64 / secs,
                k.silent_packets - prev.silent_packets,
                k.busy - prev.busy,
                eng.arm,
                k.arms - prev.arms,
                k.retries - prev.retries,
                k.unconfirmed - prev.unconfirmed,
                k.firmware_stops - prev.firmware_stops,
                k.rejected - prev.rejected,
                k.starved - prev.starved,
                (k.trimmed_frames - prev.trimmed_frames) as f64 / 48.0,
                late,
                db(lv.peak_in as f64),
                db(rms_in),
                db(lv.peak_out as f64),
                db(rms_out),
                db(rms_l),
                db(rms_r),
                100.0 * lv.source_clipped as f64 / (lv.frames_in.max(1) * 2) as f64,
                100.0 * lv.output_clipped as f64 / lv.samples_out.max(1) as f64,
                k.statuses - prev.statuses,
                k.overruns - prev.overruns,
                k.needs_more - prev.needs_more,
                k.enough - prev.enough,
                (inputs - prev_inputs) as f64 / secs,
                RUMBLE_CALLS.load(Ordering::Relaxed) - prev_calls,
                low,
                high,
                play_low,
                play_high,
                withheld - prev_withheld,
            );
            prev = k;
            prev_blocks = blocks;
            prev_withheld = withheld;
            prev_calls = RUMBLE_CALLS.load(Ordering::Relaxed);
            prev_inputs = inputs;
            last_stats = now;
        }

        next += period;
        let after = ms();
        if after > next + 2.0 * period {
            late += 1;
            next = after;
        } else if next > after {
            let due = -(((next - after) * 10_000.0) as i64).max(1);
            // SAFETY: our timer; a relative due time in 100 ns units.
            unsafe {
                SetWaitableTimer(timer, &due, 0, None, std::ptr::null(), 0);
                WaitForSingleObject(timer, INFINITE);
            }
        }
    }
    if let Some(reference) = reference { reference.set_active(false); }
    if let Some(d) = dev.as_mut() {
        pads.tick(ms(), [None; 2], |r| d.send(r) == Sent::Ok);
        eng.shutdown(d);
        say!("stream stopped on the pad");
    }
    drop(dev);
    // SAFETY: our timer.
    unsafe { windows_sys::Win32::Foundation::CloseHandle(timer) };
}
