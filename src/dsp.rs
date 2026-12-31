//! 48 kHz stereo in, mu-law packets out:
//!
//! 1. x * source gain, clamped to full scale (LarpCity's own haptics step,
//!    `clamp(x * 10^(dB/20), -1, 1)`, so the level matches its DualSense path);
//! 2. x * gain (where PadForge applies its persona gain);
//! 3. 4th-order Butterworth low-pass at 48 kHz (two RBJ biquads);
//! 4. fractional-rate resampling to the stream rate by linear interpolation.
//!    The low-pass already sits >= 2 octaves below the new Nyquist, and its
//!    24 dB/octave slope plus interpolation's own sinc^2 roll-off keep images
//!    far below the 8-bit mu-law floor. The rate ratio is trimmed by the
//!    buffer servo so the host's and the game's clocks never drift apart;
//! 5. optional low-level boost ([`Boost`]): quiet passages are raised by a
//!    slowly varying gain, loud ones are left alone;
//! 6. plus the game's ordinary rumble, synthesized ([`Rumble`]): the SC2 stops
//!    its PCM stream whenever SDL sends it a rumble report, so rumble is mixed
//!    into the stream instead, as the DualSense plays it on its actuators;
//! 7. clamp, 16-bit, G.711 mu-law.

use crate::protocol::{self, Report, SAMPLES};

pub const SOURCE_RATE: f64 = 48_000.0;

#[derive(Clone, Copy, Debug, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn lowpass(fs: f64, f: f64, q: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * f / fs;
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 - c) / 2.0 / a0,
            b1: (1.0 - c) / a0,
            b2: (1.0 - c) / 2.0 / a0,
            a1: -2.0 * c / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// 4th-order Butterworth: Q = 1/(2 cos(pi/8)) and 1/(2 cos(3 pi/8)).
#[derive(Clone, Copy, Debug)]
pub struct Butterworth4([Biquad; 2]);

impl Butterworth4 {
    pub fn new(fs: f64, f: f64) -> Self {
        Self([Biquad::lowpass(fs, f, 0.541_196_100_146_197), Biquad::lowpass(fs, f, 1.306_562_964_876_377)])
    }

    #[inline]
    pub fn run(&mut self, x: f64) -> f64 {
        let y = self.0[0].run(x);
        self.0[1].run(y)
    }

    pub fn reset(&mut self) {
        self.0.iter_mut().for_each(Biquad::reset);
    }
}

pub trait Source {
    fn available(&self) -> usize;
    fn pop(&mut self) -> Option<[f32; 2]>;
    fn skip(&mut self, n: usize) -> usize;
}

impl Source for std::collections::VecDeque<[f32; 2]> {
    fn available(&self) -> usize {
        self.len()
    }
    fn pop(&mut self) -> Option<[f32; 2]> {
        self.pop_front()
    }
    fn skip(&mut self, n: usize) -> usize {
        let n = n.min(self.len());
        self.drain(..n);
        n
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Levels {
    pub frames_in: u64,
    pub missing: u64,
    pub source_clipped: u64,
    pub output_clipped: u64,
    pub samples_out: u64,
    pub peak_in: f32,
    pub peak_out: f32,
    pub sum_sq_in: f64,
    pub sum_sq_out: f64,
    /// Output sum of squares per grip (left, right).
    pub sum_sq_grip: [f64; 2],
}

impl Levels {
    pub fn take(&mut self) -> Self {
        std::mem::take(self)
    }
}

/// Upward compression for the actuators: below `threshold` the level is
/// raised, by `(threshold - level) * (1 - 1/ratio)` dB, at most `max_db`.
/// The gain follows a stereo-linked envelope (5 ms attack, 200 ms release), so
/// it changes slowly against the waveform: the authored shape of each effect is
/// kept, only its loudness is lifted. Below about -60 dBFS the boost fades out,
/// so silence and the mixer's noise stay silent.
#[derive(Clone, Copy, Debug)]
pub struct Boost {
    threshold_db: f64,
    slope: f64,
    max_db: f64,
    attack: f64,
    release: f64,
    env: f64,
    /// Smoothed gain, linear.
    gain: f64,
    gain_coef: f64,
}

const GATE_DB: f64 = -60.0;
const GATE_FADE_DB: f64 = 12.0;

impl Boost {
    pub fn new(rate: u32, max_db: f32, threshold_db: f32, ratio: f32) -> Option<Self> {
        if max_db <= 0.0 || ratio <= 1.0 {
            return None;
        }
        let k = |ms: f64| (-1.0 / (rate as f64 * ms / 1000.0)).exp();
        Some(Self {
            threshold_db: threshold_db as f64,
            slope: 1.0 - 1.0 / ratio as f64,
            max_db: max_db as f64,
            attack: k(5.0),
            release: k(200.0),
            env: 0.0,
            gain: 1.0,
            gain_coef: k(10.0),
        })
    }

    pub fn reset(&mut self) {
        self.env = 0.0;
        self.gain = 1.0;
    }

    /// The gain for this stereo sample (linear).
    #[inline]
    pub fn gain(&mut self, l: f64, r: f64) -> f64 {
        let a = l.abs().max(r.abs());
        let c = if a > self.env { self.attack } else { self.release };
        self.env = a + (self.env - a) * c;
        let env_db = 20.0 * self.env.max(1e-9).log10();
        let fade = ((env_db - GATE_DB) / GATE_FADE_DB).clamp(0.0, 1.0);
        let boost_db = ((self.threshold_db - env_db) * self.slope).clamp(0.0, self.max_db) * fade;
        let target = 10f64.powf(boost_db / 20.0);
        self.gain = target + (self.gain - target) * self.gain_coef;
        self.gain
    }
}

/// The game's two rumble motors as steady tones on the grips, Xbox style: the
/// large (low-frequency) motor on the left grip, the small one on the right.
/// Levels glide over ~15 ms so changes do not click; the phase runs on, so a
/// level change never jumps the waveform.
#[derive(Clone, Copy, Debug)]
pub struct Rumble {
    inc: [f64; 2],
    phase: [f64; 2],
    amp: [f64; 2],
    target: [f64; 2],
    glide: f64,
    gain: f64,
    spread: f64,
}

impl Rumble {
    /// `spread` 0..1: how much of each motor also plays on the other grip. An
    /// Xbox pad's or DualSense's shell carries either motor into both hands;
    /// the SC2's grips are apart, so at 0 a game that drives only the small
    /// motor (most of LarpCity's driving rumble) is felt in the right hand only.
    pub fn new(rate: u32, low_hz: f32, high_hz: f32, gain: f32, spread: f32) -> Self {
        let tau = 2.0 * std::f64::consts::PI / rate as f64;
        Self {
            inc: [low_hz as f64 * tau, high_hz as f64 * tau],
            phase: [0.0; 2],
            amp: [0.0; 2],
            target: [0.0; 2],
            glide: (-1.0 / (rate as f64 * 0.015)).exp(),
            gain: gain as f64,
            spread: (spread as f64).clamp(0.0, 1.0),
        }
    }

    /// Motor levels, 0..1.
    pub fn set(&mut self, low: f64, high: f64) {
        self.target = [low.clamp(0.0, 1.0), high.clamp(0.0, 1.0)];
    }

    pub fn active(&self) -> bool {
        self.target.iter().chain(&self.amp).any(|&a| a > 1e-4)
    }

    #[inline]
    fn next(&mut self) -> [f64; 2] {
        let mut motor = [0.0; 2];
        for m in 0..2 {
            self.amp[m] = self.target[m] + (self.amp[m] - self.target[m]) * self.glide;
            self.phase[m] = (self.phase[m] + self.inc[m]) % (2.0 * std::f64::consts::PI);
            motor[m] = self.amp[m] * self.gain * self.phase[m].sin();
        }
        // Low (large) motor's grip is the left, high (small) the right.
        [motor[0] + self.spread * motor[1], motor[1] + self.spread * motor[0]]
    }
}

/// How strongly a motor level (0..1) plays. A literal level makes weak rumble
/// (the game asks for ~2 % walking through grass) far too faint to feel, where
/// the DualSense's rumble emulation makes it plainly felt. Any level above a
/// trace starts at `min` and rises as `level^exponent` to full:
/// `min + (1 - min) * level^exponent`. `exponent` 1 and `min` 0 is literal.
pub fn rumble_response(level: f64, exponent: f64, min: f64) -> f64 {
    // Below this it is the remainder of a stopped motor (LarpCity's u16 levels,
    // the Xbox curve's 0.004 floor), not rumble: it must not get the floor.
    if !(level > 0.006) {
        return 0.0;
    }
    let level = level.min(1.0);
    min + (1.0 - min) * level.powf(exponent)
}

/// The PS5 build's split of a single rumble strength `v` (0..1) into
/// (large, small) motor levels, as LarpCity's `ps5_rumble.rs` applies it for a
/// DualSense: weak rumble runs the small motor at 42 % and up.
pub fn ps5_split(v: f64) -> (f64, f64) {
    let v = if v.is_nan() || v < 0.0 { 0.0 } else { v.min(1.0) };
    if v == 0.0 {
        (0.0, 0.0)
    } else if v < 0.1 {
        (0.0, v * 5.833_333_5 + 0.416_666_7)
    } else if v < 0.9 {
        (v * 0.925 + 0.075, 0.0)
    } else {
        (v * 0.925 + 0.075, 1.0)
    }
}

/// With a Steam Controller LarpCity leaves the game on its Xbox curve, which
/// splits a single strength `v` as small = 0.996 v + 0.004 (full from 0.9) and,
/// from 0.5, large = 0.8 v + 0.2. When (large, small) fit that split, `v` is
/// recovered and split as the PS5 does, so the SC2 gets the levels a DualSense
/// gets. Levels that do not fit it (the game's per-motor effects) pass as they
/// are.
pub fn xbox_to_ps5(large: f64, small: f64) -> (f64, f64) {
    const SLACK: f64 = 0.02;
    if large <= 0.0 && small <= 0.0 {
        return (0.0, 0.0);
    }
    let v = if large <= 1e-6 {
        if small > 0.502 + SLACK {
            return (large, small);
        }
        ((small - 0.004) / 0.996).max(0.0)
    } else {
        if large < 0.6 - SLACK {
            return (large, small);
        }
        let v = ((large - 0.2) / 0.8).clamp(0.0, 1.0);
        let expect = if v >= 0.9 { 1.0 } else { 0.996 * v + 0.004 };
        if (small - expect).abs() > SLACK {
            return (large, small);
        }
        v
    };
    // The u16 levels SDL takes leave the Xbox curve's 0.004 floor a little off zero.
    if v < 0.0005 {
        return (0.0, 0.0);
    }
    ps5_split(v)
}

pub struct Renderer {
    pub(crate) haptic_peak: f32,
    source_gain: f64,
    gain: f64,
    step: f64,
    lp: [Butterworth4; 2],
    /// Linear interpolation between `prev` (position 0) and `cur` (1); the
    /// next output is at `frac`.
    prev: [f64; 2],
    cur: [f64; 2],
    frac: f64,
    boost: Option<Boost>,
    rumble: Option<Rumble>,
    pub levels: Levels,
}

impl Renderer {
    pub fn new(rate: u32, source_gain: f32, gain: f32, lowpass_hz: f32) -> Self {
        Self {
            haptic_peak: 0.0,
            source_gain: source_gain as f64,
            gain: gain as f64,
            step: SOURCE_RATE / rate as f64,
            lp: [Butterworth4::new(SOURCE_RATE, lowpass_hz as f64); 2],
            prev: [0.0; 2],
            cur: [0.0; 2],
            frac: 1.0,
            boost: None,
            rumble: None,
            levels: Levels::default(),
        }
    }

    pub fn with_boost(mut self, boost: Option<Boost>) -> Self {
        self.boost = boost;
        self
    }

    pub fn with_rumble(mut self, rumble: Option<Rumble>) -> Self {
        self.rumble = rumble;
        self
    }

    /// The game's motor levels (0..1), when rumble is mixed in.
    pub fn set_output_gain(&mut self, gain: f32) {
        self.gain = f64::from(gain);
    }

    pub fn set_rumble(&mut self, low: f64, high: f64) {
        if let Some(r) = self.rumble.as_mut() {
            r.set(low, high);
        }
    }

    pub fn rumble_active(&self) -> bool {
        self.rumble.as_ref().is_some_and(Rumble::active)
    }

    /// Source frames one packet consumes at this ratio (rounded up), plus the
    /// interpolator's look-ahead.
    pub fn frames_per_packet(&self, ratio: f64) -> usize {
        (self.step * ratio * SAMPLES as f64).ceil() as usize + 1
    }

    pub fn reset(&mut self) {
        self.lp.iter_mut().for_each(Butterworth4::reset);
        if let Some(r) = self.rumble.as_mut() {
            r.amp = [0.0; 2];
            r.target = [0.0; 2];
            r.phase = [0.0; 2];
        }
        self.prev = [0.0; 2];
        self.cur = [0.0; 2];
        self.frac = 1.0;
        if let Some(b) = self.boost.as_mut() {
            b.reset();
        }
    }

    fn pull(&mut self, src: &mut dyn Source) -> [f64; 2] {
        let frame = match src.pop() {
            Some(f) => {
                self.levels.frames_in += 1;
                f
            }
            None => {
                self.levels.missing += 1;
                [0.0; 2]
            }
        };
        let mut out = [0.0; 2];
        for ch in 0..2 {
            let x = frame[ch];
            let a = x.abs();
            if a > self.levels.peak_in {
                self.levels.peak_in = a;
            }
            self.levels.sum_sq_in += (x as f64) * (x as f64);
            let mut y = x as f64 * self.source_gain;
            if y.abs() > 1.0 {
                self.levels.source_clipped += 1;
                y = y.clamp(-1.0, 1.0);
            }
            out[ch] = self.lp[ch].run(y * self.gain);
        }
        out
    }

    /// One packet's worth: 31 samples per grip, consuming about
    /// `31 * 48000 / rate * ratio` source frames (none without a source: then
    /// only the rumble plays). Returns the report and its output peak (0..1).
    pub fn render(&mut self, mut src: Option<&mut dyn Source>, ratio: f64) -> (Report, f32) {
        let mut l = [0u8; SAMPLES];
        let mut r = [0u8; SAMPLES];
        let mut peak = 0f32;
        self.haptic_peak = 0.0;
        let step = self.step * ratio;
        for i in 0..SAMPLES {
            let mut pair = [0.0; 2];
            if let Some(src) = src.as_deref_mut() {
                while self.frac >= 1.0 {
                    self.prev = self.cur;
                    self.cur = self.pull(src);
                    self.frac -= 1.0;
                }
                for ch in 0..2 {
                    pair[ch] = self.prev[ch] + (self.cur[ch] - self.prev[ch]) * self.frac;
                }
                if let Some(b) = self.boost.as_mut() {
                    let g = b.gain(pair[0], pair[1]);
                    pair = [pair[0] * g, pair[1] * g];
                }
            }
            self.haptic_peak = self.haptic_peak.max(pair[0].abs().max(pair[1].abs()) as f32);
            if let Some(r) = self.rumble.as_mut() {
                let m = r.next();
                pair = [pair[0] + m[0], pair[1] + m[1]];
            }
            for ch in 0..2 {
                let mut y = pair[ch];
                if y.abs() > 1.0 {
                    self.levels.output_clipped += 1;
                    y = y.clamp(-1.0, 1.0);
                }
                let yf = y as f32;
                peak = peak.max(yf.abs());
                self.levels.sum_sq_out += y * y;
                self.levels.sum_sq_grip[ch] += y * y;
                let s = (y * 32767.0).round() as i16;
                let byte = protocol::mulaw(s);
                if ch == 0 {
                    l[i] = byte;
                } else {
                    r[i] = byte;
                }
            }
            self.levels.samples_out += 2;
            if src.is_some() {
                self.frac += step;
            }
        }
        self.levels.peak_out = self.levels.peak_out.max(peak);
        (protocol::pcm(&l, &r), peak)
    }
}

pub fn silent_packet() -> Report {
    protocol::pcm(&[protocol::MULAW_SILENCE; SAMPLES], &[protocol::MULAW_SILENCE; SAMPLES])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn tone(f: f64, amp: f32, n: usize) -> VecDeque<[f32; 2]> {
        (0..n)
            .map(|i| {
                let v = amp * (2.0 * std::f64::consts::PI * f * i as f64 / SOURCE_RATE).sin() as f32;
                [v, -v]
            })
            .collect()
    }

    fn decode(report: &Report) -> (Vec<f64>, Vec<f64>) {
        let d = |b: &[u8]| b.iter().map(|&x| protocol::mulaw_decode(x) as f64 / 32767.0).collect();
        (d(&report[2..33]), d(&report[33..64]))
    }

    /// RMS of the output for a tone, after the filter settles.
    fn gain_at(f: f64, rate: u32) -> f64 {
        let mut r = Renderer::new(rate, 1.0, 1.0, 250.0);
        let mut src = tone(f, 0.5, 48_000 * 2);
        let mut out = Vec::new();
        while src.len() > 600 {
            let (p, _) = r.render(Some(&mut src), 1.0);
            out.extend(decode(&p).0);
        }
        let tail = &out[out.len() / 2..];
        let rms = (tail.iter().map(|x| x * x).sum::<f64>() / tail.len() as f64).sqrt();
        rms / (0.5 / 2f64.sqrt())
    }

    #[test]
    fn butterworth_response() {
        // -3 dB at the cutoff, ~flat in the passband, ~-24 dB an octave up.
        let db = |g: f64| 20.0 * g.log10();
        assert!(db(gain_at(60.0, 4000)).abs() < 0.3);
        assert!((db(gain_at(250.0, 4000)) + 3.0).abs() < 0.4);
        assert!((db(gain_at(500.0, 4000)) + 24.0).abs() < 1.5);
    }

    #[test]
    fn stereo_channels_stay_separate_and_signs_survive() {
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0);
        let mut src = tone(100.0, 0.5, 48_000);
        for _ in 0..50 {
            let (p, _) = r.render(Some(&mut src), 1.0);
            let (l, rr) = decode(&p);
            for (a, b) in l.iter().zip(&rr) {
                assert!((a + b).abs() < 0.02, "{a} {b}");
            }
        }
    }

    #[test]
    fn consumption_tracks_ratio() {
        for ratio in [0.99, 1.0, 1.01] {
            let mut r = Renderer::new(4000, 1.0, 1.0, 250.0);
            let mut src: VecDeque<[f32; 2]> = vec![[0.0; 2]; 200_000].into();
            let before = src.len();
            for _ in 0..400 {
                r.render(Some(&mut src), ratio);
            }
            let used = (before - src.len()) as f64;
            let expect = 400.0 * 31.0 * 12.0 * ratio;
            assert!((used - expect).abs() <= 14.0, "{ratio}: {used} vs {expect}");
        }
    }

    #[test]
    fn gain_stages_match_the_reference_chain() {
        // A 0.6 peak tone at +8 dB clamps at the source stage, as LarpCity's does.
        let mut r = Renderer::new(4000, 10f32.powf(8.0 / 20.0), 1.5, 250.0);
        let mut src = tone(80.0, 0.6, 48_000);
        for _ in 0..80 {
            r.render(Some(&mut src), 1.0);
        }
        assert!(r.levels.source_clipped > 0);
        assert!(r.levels.peak_out > 1.2 * 0.95 || r.levels.output_clipped > 0);
        assert_eq!(r.levels.missing, 0);
    }

    #[test]
    fn missing_input_reads_as_silence_and_is_counted() {
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0);
        let mut src: VecDeque<[f32; 2]> = VecDeque::new();
        let (p, peak) = r.render(Some(&mut src), 1.0);
        assert_eq!(p, silent_packet());
        assert_eq!(peak, 0.0);
        assert!(r.levels.missing >= 31 * 12 - 12);
    }

    fn level_db(boost: Option<Boost>, amp: f32) -> f64 {
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0).with_boost(boost);
        let mut src = tone(80.0, amp, 48_000 * 2);
        let mut out = Vec::new();
        while src.len() > 600 {
            out.extend(decode(&r.render(Some(&mut src), 1.0).0).0);
        }
        let tail = &out[out.len() / 2..];
        let peak = tail.iter().fold(0f64, |m, x| m.max(x.abs()));
        20.0 * peak.max(1e-9).log10()
    }

    #[test]
    fn boost_lifts_quiet_leaves_loud_and_keeps_silence() {
        let b = || Boost::new(4000, 10.0, -18.0, 2.5);
        // Loud (-6 dBFS): above the threshold, unchanged.
        assert!((level_db(b(), 0.5) - level_db(None, 0.5)).abs() < 0.3);
        // -30 dBFS: lifted by (12 dB under the threshold) * 0.6 = ~7 dB.
        let lift = level_db(b(), 0.0316) - level_db(None, 0.0316);
        assert!(lift > 5.5 && lift < 8.5, "lift {lift:.1} dB");
        // -45 dBFS: capped at 10 dB.
        let lift = level_db(b(), 0.0056) - level_db(None, 0.0056);
        assert!(lift > 8.0 && lift < 10.5, "lift {lift:.1} dB");
        // Silence stays silent.
        assert_eq!(level_db(b(), 0.0), level_db(None, 0.0));
        // Off when asked.
        assert!(Boost::new(4000, 0.0, -18.0, 2.5).is_none());
    }

    fn grip_rms(r: &mut Renderer, packets: usize) -> (f64, f64) {
        let (mut l, mut rr) = (Vec::new(), Vec::new());
        for _ in 0..packets {
            let (p, _) = r.render(None, 1.0);
            let (a, b) = decode(&p);
            l.extend(a);
            rr.extend(b);
        }
        let rms = |v: &[f64]| (v[v.len() / 2..].iter().map(|x| x * x).sum::<f64>() / (v.len() / 2) as f64).sqrt();
        (rms(&l), rms(&rr))
    }

    #[test]
    fn small_motor_rumble_is_felt_on_both_grips_with_full_spread() {
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0).with_rumble(Some(Rumble::new(4000, 80.0, 160.0, 0.6, 1.0)));
        // Driving: the game runs only the small (high) motor.
        r.set_rumble(0.0, 0.4);
        let (l, rr) = grip_rms(&mut r, 60);
        assert!(l > 0.1 && (l - rr).abs() < 0.01 * rr.max(1e-9) + 0.005, "left {l} right {rr}");
        // Both motors: each grip carries both tones, still the same strength.
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0).with_rumble(Some(Rumble::new(4000, 80.0, 160.0, 0.6, 1.0)));
        r.set_rumble(0.3, 0.3);
        let (l, rr) = grip_rms(&mut r, 60);
        assert!((l - rr).abs() < 0.02, "left {l} right {rr}");
        // Half spread: the other grip gets half.
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0).with_rumble(Some(Rumble::new(4000, 80.0, 160.0, 0.6, 0.5)));
        r.set_rumble(0.0, 0.4);
        let (l, rr) = grip_rms(&mut r, 60);
        assert!((l / rr - 0.5).abs() < 0.02, "left {l} right {rr}");
    }

    #[test]
    fn haptics_stay_on_their_own_grip() {
        // Left-only waveform comes out on the left only, and the other way round.
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0);
        let mut q: VecDeque<[f32; 2]> = tone(100.0, 0.5, 48_000).into_iter().map(|[a, _]| [a, 0.0]).collect();
        for _ in 0..60 {
            r.render(Some(&mut q), 1.0);
        }
        let lv = r.levels.take();
        assert!(lv.sum_sq_grip[0] > 1.0 && lv.sum_sq_grip[1] < 1e-6, "{:?}", lv.sum_sq_grip);
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0);
        let mut q: VecDeque<[f32; 2]> = tone(100.0, 0.5, 48_000).into_iter().map(|[a, _]| [0.0, a]).collect();
        for _ in 0..60 {
            r.render(Some(&mut q), 1.0);
        }
        let lv = r.levels.take();
        assert!(lv.sum_sq_grip[1] > 1.0 && lv.sum_sq_grip[0] < 1e-6, "{:?}", lv.sum_sq_grip);
    }

    #[test]
    fn reset_discards_rumble_history_so_muted_effects_do_not_resume() {
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0)
            .with_rumble(Some(Rumble::new(4000, 80.0, 160.0, 0.6, 1.0)));
        r.set_rumble(1.0, 0.5);
        for _ in 0..10 { r.render(None, 1.0); }
        assert!(r.rumble_active());
        r.reset();
        assert!(!r.rumble_active());
        for _ in 0..10 { assert_eq!(r.render(None, 1.0).0, silent_packet()); }
    }

    #[test]
    fn rumble_plays_alone_on_its_grips_and_mixes_with_haptics() {
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0).with_rumble(Some(Rumble::new(4000, 80.0, 160.0, 0.6, 0.0)));
        assert!(!r.rumble_active());
        assert_eq!(r.render(None, 1.0).0, silent_packet());
        // Large motor at full: the left grip carries an 80 Hz tone at 0.6, the right none.
        r.set_rumble(1.0, 0.0);
        let mut left = Vec::new();
        let mut right = Vec::new();
        for _ in 0..40 {
            let (p, _) = r.render(None, 1.0);
            let (l, rr) = decode(&p);
            left.extend(l);
            right.extend(rr);
        }
        let tail = &left[left.len() / 2..];
        let peak = tail.iter().fold(0f64, |m, x| m.max(x.abs()));
        assert!((peak - 0.6).abs() < 0.03, "{peak}");
        // 80 Hz at 4 kHz: 50 samples a cycle, 2 zero crossings per cycle.
        let crossings = tail.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((crossings as f64 - tail.len() as f64 / 50.0).abs() <= 1.0, "{crossings}");
        assert!(right.iter().all(|x| x.abs() < 0.001));
        // Stopped: it fades out and goes quiet.
        r.set_rumble(0.0, 0.0);
        for _ in 0..20 {
            r.render(None, 1.0);
        }
        assert!(!r.rumble_active());
        // With haptics: both play.
        r.set_rumble(0.0, 0.5);
        let mut src = tone(60.0, 0.2, 48_000);
        let mut both = 0;
        for _ in 0..40 {
            let (p, _) = r.render(Some(&mut src), 1.0);
            let (l, rr) = decode(&p);
            if l.iter().any(|x| x.abs() > 0.05) && rr.iter().any(|x| x.abs() > 0.2) {
                both += 1;
            }
        }
        assert!(both > 30);
    }

    #[test]
    fn xbox_split_levels_become_the_ps5_split() {
        let xbox = |v: f64| {
            let small = if v >= 0.9 { 1.0 } else { 0.996 * v + 0.004 };
            let large = if v >= 0.5 { 0.8 * v + 0.2 } else { 0.0 };
            (large, small)
        };
        for v in [0.02, 0.05, 0.15, 0.3, 0.6, 0.95] {
            let (l, s) = xbox(v);
            let (pl, ps) = xbox_to_ps5(l, s);
            let (el, es) = ps5_split(v);
            assert!((pl - el).abs() < 1e-6 && (ps - es).abs() < 1e-6, "{v}: {pl} {ps} vs {el} {es}");
        }
        // A weak 2 % request: the small motor at about 53 %, as on a DualSense.
        let (_, s) = xbox_to_ps5(0.0, 0.02);
        assert!((s - 0.51).abs() < 0.03, "{s}");
        // Stopped, and the u16 rounding of the Xbox floor: nothing.
        assert_eq!(xbox_to_ps5(0.0, 0.0), (0.0, 0.0));
        assert_eq!(xbox_to_ps5(0.0, 262.0 / 65535.0), (0.0, 0.0));
        // Per-motor levels that are not the single split pass unchanged.
        assert_eq!(xbox_to_ps5(0.3, 0.0), (0.3, 0.0));
        assert_eq!(xbox_to_ps5(0.0, 0.8), (0.0, 0.8));
        assert_eq!(xbox_to_ps5(0.9, 0.2), (0.9, 0.2));
    }

    #[test]
    fn rumble_response_lifts_weak_rumble_and_keeps_full() {
        assert_eq!(rumble_response(0.0, 0.5, 0.15), 0.0);
        assert_eq!(rumble_response(0.001, 0.5, 0.15), 0.0);
        // What a stopped motor leaves (logged as 0.00) is not lifted to the floor.
        assert_eq!(rumble_response(0.004, 0.5, 0.15), 0.0);
        assert_eq!(rumble_response(0.005, 0.5, 0.15), 0.0);
        assert!(rumble_response(0.01, 0.5, 0.15) > 0.2);
        let grass = rumble_response(0.02, 0.5, 0.15);
        assert!((grass - (0.15 + 0.85 * 0.02f64.sqrt())).abs() < 1e-9);
        assert!(grass > 0.25);
        assert!((rumble_response(1.0, 0.5, 0.15) - 1.0).abs() < 1e-12);
        assert!(rumble_response(0.5, 0.5, 0.15) > rumble_response(0.2, 0.5, 0.15));
        assert!((rumble_response(0.3, 1.0, 0.0) - 0.3).abs() < 1e-12);
    }

    #[test]
    fn group_delay_is_small() {
        // An impulse's energy centroid through filter + resampler, in ms.
        let mut r = Renderer::new(4000, 1.0, 1.0, 250.0);
        let mut src: VecDeque<[f32; 2]> = vec![[0.0; 2]; 48_000].into();
        src[0] = [0.9, 0.9];
        let mut out = Vec::new();
        for _ in 0..20 {
            let (p, _) = r.render(Some(&mut src), 1.0);
            out.extend(decode(&p).0);
        }
        let e: f64 = out.iter().map(|x| x * x).sum();
        let c: f64 = out.iter().enumerate().map(|(i, x)| i as f64 * x * x).sum::<f64>() / e;
        let ms = c / 4.0;
        assert!(ms > 0.5 && ms < 3.5, "{ms} ms");
    }
}
