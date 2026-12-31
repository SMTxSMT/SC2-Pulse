//! Direct mixer input: no executable scanning, patching or proxy DLL.
use crate::ring::Ring;
use std::sync::{OnceLock, atomic::{AtomicBool, AtomicU64, Ordering}};
pub static RING: OnceLock<Ring> = OnceLock::new();
pub static ENABLED: AtomicBool = AtomicBool::new(false);
pub static CALLS: AtomicU64 = AtomicU64::new(0);
pub static CONTENDED: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
pub fn enabled(on: bool) { ENABLED.store(on, Ordering::Release); }
pub fn capturing() -> bool {
    ENABLED.load(Ordering::Acquire) && crate::runtime::has_target()
}
pub fn push(left: &[f32], right: &[f32]) {
    if crate::feedback::current() & 1 != 0 || !ENABLED.load(Ordering::Acquire) || !crate::runtime::has_target() { return; }
    CALLS.fetch_add(1, Ordering::Relaxed);
    if BUSY.swap(true, Ordering::Acquire) {
        CONTENDED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if let Some(ring) = RING.get() { ring.push_block(left, right); }
    BUSY.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_feed_requires_ready_capture_and_a_supported_pad() {
        let _ = RING.set(Ring::new(1 << 14));
        let ring = RING.get().unwrap();
        enabled(true);
        push(&[0.25; 256], &[-0.5; 256]);
        assert_eq!(ring.available(), 0);
        crate::runtime::opened(123, 0x28de, 0x1304, Some("test-only".into()), "Steam Controller".into());
        push(&[0.25; 256], &[-0.5; 256]);
        assert_eq!(ring.available(), 256);
        assert_eq!(ring.pop(), Some([0.25, -0.5]));
        ring.skip(ring.available());
        enabled(false);
        push(&[0.25; 256], &[-0.5; 256]);
        assert_eq!(ring.available(), 0);
        crate::runtime::closed(123);
        assert!(!crate::runtime::has_target());
    }
}
