//! Same even=enabled, odd=muted generation as VODKA's feedback controls.
use std::sync::atomic::{AtomicU32, Ordering};
static GENERATION: AtomicU32 = AtomicU32::new(0);
pub fn current() -> u32 { GENERATION.load(Ordering::Acquire) }
#[cfg(test)]
pub fn set_generation(value: u32) { GENERATION.store(value, Ordering::Release); }
pub fn accepts(request: u32, now: u32) -> bool { now & 1 == 0 && request == now }
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mute_and_resume_invalidate_held_effects_even_between_worker_ticks() {
        assert!(accepts(0, 0));
        assert!(!accepts(0, 1));
        assert!(!accepts(0, 2));
        assert!(!accepts(1, 2));
        assert!(accepts(2, 2));
        assert!(!accepts(3, 3));
    }
}
