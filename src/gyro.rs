//! Hold-LT gyro aim. The pad's motion is read on the launcher's SDL thread;
//! the camera (`title::look`) takes angles, not stick speeds.
use crate::sdl::{Gamepad, Sdl};
use crate::{runtime, say};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const ACCEL: i32 = 1;
const GYRO: i32 = 2;

struct Pending {
    angles: [f32; 2],
    taken: Option<Instant>,
}
static PENDING: Mutex<Pending> = Mutex::new(Pending { angles: [0.0; 2], taken: None });

fn lock() -> std::sync::MutexGuard<'static, Pending> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn pending() -> bool {
    let mut p = lock();
    p.taken = Some(Instant::now());
    p.angles != [0.0; 2]
}

pub fn take() -> [f32; 2] {
    std::mem::take(&mut lock().angles)
}

/// Adds a turn, unless no camera has asked for one lately: it would jump when one does.
fn add(delta: [f32; 2]) {
    let mut p = lock();
    if p.taken.is_none_or(|t| t.elapsed() > Duration::from_millis(150)) {
        p.angles = [0.0; 2];
        return;
    }
    for (sum, step) in p.angles.iter_mut().zip(delta) {
        *sum = (*sum + step).clamp(-0.25, 0.25);
    }
}

pub struct Motion {
    accel: bool,
    up: [f32; 2],
    smooth: [f32; 2],
    last: Instant,
    aiming: bool,
}

impl Motion {
    pub fn open(sdl: &Sdl, pad: Gamepad) -> Option<Self> {
        if !runtime::config().gyro {
            return None;
        }
        // SAFETY: an open pad, on SDL's thread.
        let (gyro, accel) = unsafe { ((sdl.set_sensor)(pad, GYRO, true), (sdl.set_sensor)(pad, ACCEL, true)) };
        say!("gyro: {}", if gyro { "on, hold LT to aim" } else { "this controller gave SDL no gyro" });
        gyro.then(|| Self { accel, up: [1.0, 0.0], smooth: [0.0; 2], last: Instant::now(), aiming: false })
    }

    pub fn read(&mut self, sdl: &Sdl, pad: Gamepad, allowed: bool) {
        let c = runtime::config();
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32();
        self.last = now;
        let read = |sensor| {
            let mut v = [0.0f32; 3];
            // SAFETY: room for three values of an open pad, on SDL's thread.
            let ok = unsafe { (sdl.sensor_data)(pad, sensor, v.as_mut_ptr(), 3) };
            (ok && v.iter().all(|n| n.is_finite())).then_some(v)
        };
        let sample = if allowed && dt <= 0.05 { read(GYRO) } else { None };
        let Some([x, y, z]) = sample else {
            if self.aiming {
                take();
            }
            self.aiming = false;
            self.smooth = [0.0; 2];
            return;
        };
        // Turning stays level as the controller tips towards the player.
        if self.accel {
            if let Some([_, ay, az]) = read(ACCEL) {
                let len = ay.hypot(az);
                if (4.0..=14.0).contains(&len) {
                    let blend = if self.aiming { 1.0 - (-dt / 0.08).exp() } else { 1.0 };
                    for (axis, value) in self.up.iter_mut().zip([ay, az]) {
                        *axis += blend * (value / len - *axis);
                    }
                }
            }
        }
        self.aiming = true;
        let gain = [c.gyro_x / 100.0, c.gyro_y / 100.0 * if c.gyro_invert_y { -1.0 } else { 1.0 }];
        let delta = integrate(&mut self.smooth, [y * self.up[0] + z * self.up[1], x], dt, gain);
        if delta != [0.0; 2] {
            add(delta);
        }
    }
}

/// SDL's radians per second to a turn: 10 ms smoothing, nothing below
/// 0.5 degrees a second (drift), the whole of it from 3 on.
fn integrate(smooth: &mut [f32; 2], rates: [f32; 2], dt: f32, gain: [f32; 2]) -> [f32; 2] {
    let alpha = 1.0 - (-dt / 0.010).exp();
    let mut turn = [0.0; 2];
    for i in 0..2 {
        smooth[i] += alpha * (rates[i] - smooth[i]);
        let scale = ((smooth[i].abs().to_degrees() - 0.5) / 2.5).clamp(0.0, 1.0);
        turn[i] = smooth[i] * scale * dt * gain[i];
    }
    turn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_controller_at_rest_does_not_drift() {
        assert_eq!(integrate(&mut [0.0; 2], [0.006, -0.006], 0.02, [1.0; 2]), [0.0; 2]);
    }

    #[test]
    fn the_turn_does_not_depend_on_the_polling_rate() {
        for hz in [125, 250, 1000] {
            let mut rate = [1.0, -0.5];
            let mut total = [0.0; 2];
            for _ in 0..hz {
                let step = integrate(&mut rate, [1.0, -0.5], 1.0 / hz as f32, [1.5, 1.0]);
                total[0] += step[0];
                total[1] += step[1];
            }
            assert!((total[0] - 1.5f32).abs() < 0.001 && (total[1] + 0.5f32).abs() < 0.001);
        }
    }

    #[test]
    fn motion_no_camera_asked_for_is_dropped() {
        lock().taken = None;
        add([0.1, 0.1]);
        assert_eq!(take(), [0.0; 2]);
        assert!(!pending());
        add([0.1, -0.1]);
        add([0.3, 0.0]);
        assert!(pending());
        assert_eq!(take(), [0.25, -0.1]);
    }
}
