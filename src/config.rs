//! Settings, read once from environment variables (`SC2H_*`) the launcher sets.
//! A value that does not parse or is out of range keeps its default, and the
//! log says so.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RumbleMode {
    Mix,
    Off,
    Sdl,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub(crate) reference_playback: bool,
    /// `SC2H_TRIGGERS`: trigger vibration on the trackpads.
    pub triggers: bool,
    /// `SC2H_GYRO`: hold LT to aim by turning the controller.
    pub gyro: bool,
    pub gyro_invert_y: bool,
    /// `SC2H_BACKGROUND`: gyro and trigger effects also when the game's window is not in front.
    pub background: bool,
    /// `SC2H_GYRO_X` / `_Y`: camera turn per turn of the controller, %.
    pub gyro_x: f32,
    pub gyro_y: f32,
    /// `SC2H_GYRO_TRIGGER_PERCENT`: how far LT has to be pulled.
    pub gyro_trigger_percent: f32,
    /// `SC2H_DISABLE=1`: a plain SDL3 proxy; nothing captured, nothing sent.
    pub disabled: bool,
    /// `SC2H_DRY_RUN=1`: capture and render, log levels, send nothing to the pad.
    pub dry_run: bool,
    /// `SC2H_RATE`: the stream's sample rate, 2000, 4000 (default) or 8000.
    pub rate: u32,
    /// `SC2H_SOURCE_GAIN_DB`: LarpCity's own haptics gain, applied first and
    /// clamped to full scale as LarpCity does. Default: `LARP_HAPTICS_GAIN_DB`,
    /// else +8 dB.
    pub source_gain_db: f32,
    /// `SC2H_GAIN_PERCENT`: gain after that clamp (PadForge's persona gain
    /// sits here). Default 150.
    pub gain_percent: f32,
    /// `SC2H_LOWPASS_HZ`: 4th-order Butterworth cutoff. Default 250, at most
    /// a quarter of the rate.
    pub lowpass_hz: f32,
    /// `SC2H_RUMBLE`: the game's ordinary rumble. `mix` (default): played as
    /// tones inside the PCM stream. `off`: dropped. `sdl`: sent through SDL as
    /// rumble reports, which make the SC2 stop the PCM stream (seen in play).
    pub rumble: RumbleMode,
    /// `SC2H_RUMBLE_PERCENT`: level of a motor at full speed, % of full scale.
    pub rumble_percent: f32,
    /// `SC2H_RUMBLE_LOW_HZ` / `SC2H_RUMBLE_HIGH_HZ`: the large (left grip) and
    /// small (right grip) motor's tone.
    pub rumble_low_hz: f32,
    pub rumble_high_hz: f32,
    /// `SC2H_RUMBLE_CURVE`: `game` (default) plays the motor levels as LarpCity
    /// sends them. LarpCity already splits rumble with the PS5 curve whenever
    /// `LARP_DS_TRIGGERS=1` (its launch.ps1 sets it), DualSense or not. `ps5`
    /// re-splits Xbox-curve levels as the PS5 does: only for `LARP_DS_TRIGGERS=0`.
    pub rumble_ps5_curve: bool,
    /// `SC2H_RUMBLE_RESPONSE`: exponent of the rumble response (1 literal,
    /// 0.5 default: weak rumble lifted, full unchanged).
    pub rumble_exponent: f32,
    /// `SC2H_RUMBLE_MIN_PERCENT`: where the weakest rumble starts, % of full.
    pub rumble_min_percent: f32,
    /// `SC2H_RUMBLE_SPREAD_PERCENT`: how much of each motor also plays on the
    /// other grip (100 default: both grips, as a one-piece pad feels it).
    pub rumble_spread_percent: f32,
    /// `SC2H_BUFFER_MS`: the safety margin kept at the buffer's low point
    /// (just after each packet); latency is about this plus 10-15 ms.
    pub buffer_ms: f32,
    /// `SC2H_HANGOVER_MS`: how long the stream stays armed after the last
    /// non-silent packet.
    pub hangover_ms: f32,
    /// `SC2H_ARM_THRESHOLD`: output peak (0..1) that counts as content.
    pub arm_threshold: f32,
    /// `SC2H_FLOW=firmware`: react to the pad's "needs more" / "has enough" /
    /// overrun bits. Default off (unverified on hardware); the bits are logged.
    pub firmware_flow: bool,
    /// `SC2H_BOOST_DB`: most a quiet passage is raised (0 turns it off).
    pub boost_db: f32,
    /// `SC2H_BOOST_THRESHOLD_DB`: output level (dBFS) below which it applies.
    pub boost_threshold_db: f32,
    /// `SC2H_BOOST_RATIO`: how strongly (2.5: 10 dB under the threshold comes up 6 dB).
    pub boost_ratio: f32,
    /// `SC2H_LOG`: log file. Default `sc2haptics.log` beside this DLL.
    pub log_path: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            reference_playback: false,
            triggers: true,
            gyro: true,
            gyro_invert_y: false,
            background: false,
            gyro_x: 100.0,
            gyro_y: 100.0,
            gyro_trigger_percent: 20.0,
            disabled: false,
            dry_run: false,
            rate: 4000,
            source_gain_db: 8.0,
            gain_percent: 150.0,
            lowpass_hz: 250.0,
            rumble: RumbleMode::Mix,
            rumble_percent: 60.0,
            rumble_low_hz: 80.0,
            rumble_high_hz: 160.0,
            rumble_ps5_curve: false,
            rumble_exponent: 0.5,
            rumble_min_percent: 15.0,
            rumble_spread_percent: 100.0,
            buffer_ms: 4.0,
            hangover_ms: 10_000.0,
            arm_threshold: 0.003,
            firmware_flow: false,
            boost_db: 0.0,
            boost_threshold_db: -18.0,
            boost_ratio: 2.5,
            log_path: None,
        }
    }
}

fn flag(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" | "" => Some(false),
        _ => None,
    }
}

impl Config {
    pub fn from_env() -> (Self, Vec<String>) {
        let path = crate::host::beside("ini");
        let text = std::fs::read_to_string(path).unwrap_or_default();
        Self::from_lookup(|k| std::env::var(k).ok().or_else(|| ini_value(&text, k)))
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> (Self, Vec<String>) {
        let mut c = Self::default().reference_profile();
        let mut warn = Vec::new();
        let num = |warn: &mut Vec<String>, key: &str, lo: f32, hi: f32, into: &mut f32| {
            if let Some(v) = get(key) {
                match v.trim().parse::<f32>() {
                    Ok(x) if x.is_finite() && (lo..=hi).contains(&x) => *into = x,
                    _ => warn.push(format!("{key}={v:?} ignored (expected {lo}..={hi})")),
                }
            }
        };
        num(&mut warn, "SC2H_SOURCE_GAIN_DB", -24.0, 24.0, &mut c.source_gain_db);
        num(&mut warn, "SC2H_GAIN_PERCENT", 10.0, 400.0, &mut c.gain_percent);
        num(&mut warn, "SC2H_BUFFER_MS", 1.0, 60.0, &mut c.buffer_ms);
        num(&mut warn, "SC2H_HANGOVER_MS", 0.0, 600_000.0, &mut c.hangover_ms);
        num(&mut warn, "SC2H_ARM_THRESHOLD", 0.0, 1.0, &mut c.arm_threshold);
        num(&mut warn, "SC2H_BOOST_DB", 0.0, 24.0, &mut c.boost_db);
        num(&mut warn, "SC2H_BOOST_THRESHOLD_DB", -50.0, 0.0, &mut c.boost_threshold_db);
        num(&mut warn, "SC2H_BOOST_RATIO", 1.0, 10.0, &mut c.boost_ratio);
        let mut rate = c.rate as f32;
        num(&mut warn, "SC2H_RATE", 2000.0, 8000.0, &mut rate);
        c.rate = match rate as u32 {
            r @ (2000 | 4000 | 8000) => r,
            r => {
                warn.push(format!("SC2H_RATE={r} ignored (2000, 4000 or 8000)"));
                4000
            }
        };
        num(&mut warn, "SC2H_LOWPASS_HZ", 40.0, 4000.0, &mut c.lowpass_hz);
        let cap = c.rate as f32 * 0.45;
        if c.lowpass_hz > cap {
            warn.push(format!("SC2H_LOWPASS_HZ capped at {cap} for {} Hz", c.rate));
            c.lowpass_hz = cap;
        }
        let boolean = |warn: &mut Vec<String>, key: &str, into: &mut bool| {
            if let Some(v) = get(key) {
                match flag(&v) {
                    Some(b) => *into = b,
                    None => warn.push(format!("{key}={v:?} ignored (on/off)")),
                }
            }
        };
        boolean(&mut warn, "SC2H_DISABLE", &mut c.disabled);
        boolean(&mut warn, "SC2H_DRY_RUN", &mut c.dry_run);
        boolean(&mut warn, "SC2H_TRIGGERS", &mut c.triggers);
        boolean(&mut warn, "SC2H_GYRO", &mut c.gyro);
        boolean(&mut warn, "SC2H_BACKGROUND", &mut c.background);
        boolean(&mut warn, "SC2H_GYRO_INVERT_Y", &mut c.gyro_invert_y);
        num(&mut warn, "SC2H_GYRO_X", 0.0, 500.0, &mut c.gyro_x);
        num(&mut warn, "SC2H_GYRO_Y", 0.0, 500.0, &mut c.gyro_y);
        num(&mut warn, "SC2H_GYRO_TRIGGER_PERCENT", 1.0, 100.0, &mut c.gyro_trigger_percent);
        num(&mut warn, "SC2H_RUMBLE_PERCENT", 0.0, 100.0, &mut c.rumble_percent);
        num(&mut warn, "SC2H_RUMBLE_LOW_HZ", 20.0, 500.0, &mut c.rumble_low_hz);
        num(&mut warn, "SC2H_RUMBLE_HIGH_HZ", 20.0, 500.0, &mut c.rumble_high_hz);
        let cap = c.rate as f32 / 4.0;
        c.rumble_low_hz = c.rumble_low_hz.min(cap);
        c.rumble_high_hz = c.rumble_high_hz.min(cap);
        num(&mut warn, "SC2H_RUMBLE_RESPONSE", 0.1, 1.0, &mut c.rumble_exponent);
        num(&mut warn, "SC2H_RUMBLE_MIN_PERCENT", 0.0, 100.0, &mut c.rumble_min_percent);
        num(&mut warn, "SC2H_RUMBLE_SPREAD_PERCENT", 0.0, 100.0, &mut c.rumble_spread_percent);
        if let Some(v) = get("SC2H_RUMBLE_CURVE") {
            match v.trim().to_ascii_lowercase().as_str() {
                "ps5" => c.rumble_ps5_curve = true,
                "game" | "xbox" | "" => c.rumble_ps5_curve = false,
                _ => warn.push(format!("SC2H_RUMBLE_CURVE={v:?} ignored (game or ps5)")),
            }
        }
        if let Some(v) = get("SC2H_RUMBLE") {
            match v.trim().to_ascii_lowercase().as_str() {
                "mix" | "" => c.rumble = RumbleMode::Mix,
                "off" | "0" | "no" | "false" => c.rumble = RumbleMode::Off,
                "sdl" | "on" | "1" | "yes" | "true" => c.rumble = RumbleMode::Sdl,
                _ => warn.push(format!("SC2H_RUMBLE={v:?} ignored (mix, off or sdl)")),
            }
        }

        if let Some(v) = get("SC2H_FLOW") {
            match v.trim().to_ascii_lowercase().as_str() {
                "firmware" | "on" | "1" => c.firmware_flow = true,
                "off" | "host" | "0" | "" => c.firmware_flow = false,
                _ => warn.push(format!("SC2H_FLOW={v:?} ignored (off or firmware)")),
            }
        }
        c.log_path = get("SC2H_LOG").filter(|v| !v.trim().is_empty()).map(PathBuf::from);
        (c, warn)
    }

    /// The reference mod's default straight-through stereo mix. Dongle timing
    /// and diagnostics remain configurable separately.
    pub(crate) fn reference_profile(mut self) -> Self {
        self.reference_playback = true;
        self.source_gain_db = 0.0;
        self.gain_percent = 10f32.powf(8.0 / 20.0) * 100.0;
        self.lowpass_hz = 1300.0f32.min(self.rate as f32 * 0.45);
        self.hangover_ms = 250.0;
        self.arm_threshold = 1.0 / 32767.0;
        self.rumble_percent = 50.0;
        self.rumble_low_hz = 60.0;
        self.rumble_high_hz = 160.0;
        self.rumble_ps5_curve = false;
        self.rumble_exponent = 1.0;
        self.rumble_min_percent = 0.0;
        self.rumble_spread_percent = 0.0;
        self.boost_db = 0.0;
        self
    }

    pub fn source_gain(&self) -> f32 {
        10f32.powf(self.source_gain_db / 20.0)
    }

    pub fn gain(&self) -> f32 {
        self.gain_percent / 100.0
    }

    pub fn summary(&self) -> String {
        format!(
            "rate={} Hz, source gain {:+.1} dB (clamped), gain {:.0}%, low-pass {:.0} Hz, {}, margin {:.1} ms, hangover {:.1} s, rumble {}, flow {}{}",
            self.rate,
            self.source_gain_db,
            self.gain_percent,
            self.lowpass_hz,
            if self.boost_db > 0.0 && self.boost_ratio > 1.0 {
                format!("quiet boost up to {:.0} dB below {:.0} dBFS (ratio {:.1})", self.boost_db, self.boost_threshold_db, self.boost_ratio)
            } else {
                "no quiet boost".into()
            },
            self.buffer_ms,
            self.hangover_ms / 1000.0,
            match self.rumble {
                RumbleMode::Mix => format!(
                    "mixed into the stream ({:.0}%, response ^{:.2} from {:.0}%, spread {:.0}%, {:.0}/{:.0} Hz, {} curve)",
                    self.rumble_percent,
                    self.rumble_exponent,
                    self.rumble_min_percent,
                    self.rumble_spread_percent,
                    self.rumble_low_hz,
                    self.rumble_high_hz,
                    if self.rumble_ps5_curve { "re-split as PS5" } else { "as the game sends" }
                ),
                RumbleMode::Off => "dropped".into(),
                RumbleMode::Sdl => "sent through SDL (interrupts the stream)".into(),
            },
            if self.firmware_flow { "firmware" } else { "host clock" },
            if self.dry_run { ", DRY RUN (nothing sent)" } else { "" },
        )
    }
}

fn ini_value(text: &str, key: &str) -> Option<String> {
    text.lines().filter_map(|line| {
        let line = line.split([';', '#']).next()?;
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then(|| value.trim().to_string())
    }).last()
}

#[cfg(test)]
mod native_ini_tests {
    use super::*;
    #[test]
    fn settings_ignore_comments_and_use_last_value() {
        let text = "; settings\nSC2H_GAIN_PERCENT = 150 ; grip gain\nSC2H_GAIN_PERCENT=175\n#SC2H_DISABLE=1\n";
        assert_eq!(ini_value(text, "SC2H_GAIN_PERCENT").as_deref(), Some("175"));
        assert_eq!(ini_value(text, "SC2H_DISABLE"), None);
        let (c, warnings) = Config::from_lookup(|k| ini_value(text, k));
        assert_eq!(c.gain_percent, 175.0);
        assert!(warnings.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg(pairs: &[(&str, &str)]) -> (Config, Vec<String>) {
        let m: HashMap<String, String> =
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Config::from_lookup(|k| m.get(k).cloned())
    }

    #[test]
    fn defaults() {
        let (c, w) = cfg(&[]);
        assert!(w.is_empty());
        assert_eq!(c, Config::default().reference_profile());
        assert_eq!(c.source_gain(), 1.0);
        assert!((c.gain() - 2.511_886).abs() < 1e-4);
        assert_eq!((c.lowpass_hz, c.hangover_ms, c.rumble_percent), (1300.0, 250.0, 50.0));
        assert!(c.gyro && c.triggers && !c.background);
    }

    #[test]
    fn the_players_settings_win() {
        let (c, w) = cfg(&[("SC2H_GAIN_PERCENT", "120"), ("SC2H_LOWPASS_HZ", "400"), ("SC2H_RUMBLE", "off"), ("SC2H_GYRO_X", "150"), ("SC2H_GYRO", "off")]);
        assert!(w.is_empty());
        assert_eq!((c.gain_percent, c.lowpass_hz, c.gyro_x, c.gyro), (120.0, 400.0, 150.0, false));
        assert_eq!(c.rumble, RumbleMode::Off);
    }

    #[test]
    fn bad_values_keep_defaults_and_warn() {
        let (c, w) = cfg(&[("SC2H_RATE", "3000"), ("SC2H_GAIN_PERCENT", "x"), ("SC2H_RUMBLE", "maybe")]);
        assert_eq!(c.rate, 4000);
        assert!((c.gain_percent - 251.188_6).abs() < 0.01);
        assert_eq!(c.rumble, RumbleMode::Mix);
        assert_eq!(w.len(), 3);
    }

    #[test]
    fn lowpass_is_capped_by_rate() {
        let (c, w) = cfg(&[("SC2H_RATE", "2000"), ("SC2H_LOWPASS_HZ", "900")]);
        assert_eq!(c.lowpass_hz, 900.0);
        assert!(w.is_empty());
        let (c, w) = cfg(&[("SC2H_RATE", "2000"), ("SC2H_LOWPASS_HZ", "1000")]);
        assert_eq!(c.lowpass_hz, 900.0);
        assert_eq!(w.len(), 1);
    }
}
