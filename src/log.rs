//! A plain text log beside the DLL (never written from the game's mixer thread).

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct Log {
    file: Option<File>,
    start: Instant,
}

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();

pub fn open(path: &Path) {
    let file = File::create(path).ok();
    let _ = LOG.set(Mutex::new(Log { file, start: Instant::now() }));
}

pub fn line(msg: &str) {
    let Some(log) = LOG.get() else { return };
    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
    let t = log.start.elapsed().as_secs_f64();
    if let Some(f) = log.file.as_mut() {
        let _ = writeln!(f, "{t:>9.3} {msg}");
        let _ = f.flush();
    }
}

#[macro_export]
macro_rules! say {
    ($($t:tt)*) => { $crate::log::line(&format!($($t)*)) };
}
