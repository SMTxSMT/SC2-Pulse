//! The game's DualSense trigger effects. The Steam Controller's triggers have
//! no motor; the vibrations among the effects play on the trackpad beside each.
use crate::trackpad::TriggerVibration;
use crate::{host, sdl};
use std::ffi::c_void;
use std::sync::Mutex;

/// Larger than the game's image is not.
const IMAGE: usize = 0xb07_3000;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Vibration {
    frequency: u8,
    /// Per tenth of the trigger's way, 0-8.
    zones: [u8; 10],
}

/// Left, right: until the game sends another.
static NOW: Mutex<[Vibration; 2]> = Mutex::new([Vibration { frequency: 0, zones: [0; 10] }; 2]);

/// An effect of the game: its kind, and its values. `None`: no trigger effect.
fn decode(kind: i32, v: &[u8; 16]) -> Option<Vibration> {
    match kind {
        5 => {
            let mut zones = [0; 10];
            zones[usize::from(v[0].min(9))..].fill(v[1].min(8));
            Some(Vibration { frequency: v[2], zones })
        }
        9 => {
            let mut zones: [u8; 10] = v[1..11].try_into().unwrap();
            zones.iter_mut().for_each(|z| *z = (*z).min(8));
            Some(Vibration { frequency: v[0], zones })
        }
        // Off, and the resistances, which end a vibration.
        2 | 3 | 4 | 7 | 8 => Some(Vibration::default()),
        _ => None,
    }
}

/// Reads what the game hands to its pad.
///
/// # Safety
/// `list` is the game's list of effects; the game's thread.
pub unsafe fn capture(base: usize, list: *const c_void) {
    if list.is_null() {
        return;
    }
    let objects: *const usize = std::ptr::read_unaligned(list.cast());
    let count: u32 = std::ptr::read_unaligned(list.byte_add(8).cast());
    if objects.is_null() || count == 0 || count > 64 {
        return;
    }
    let inside = |at: usize| (base..base + IMAGE - 16).contains(&at);
    for i in 0..count as usize {
        let object = std::ptr::read_unaligned(objects.add(i));
        if object == 0 {
            continue;
        }
        let table = std::ptr::read_unaligned(object as *const usize);
        if !inside(table) {
            continue;
        }
        let side = match std::ptr::read_unaligned((object + 8) as *const u32) {
            2 => 0,
            3 => 1,
            _ => continue,
        };
        let kind = std::ptr::read_unaligned((table + 8) as *const usize);
        if !inside(kind) {
            continue;
        }
        let kind: unsafe extern "system" fn(usize) -> i32 = std::mem::transmute(kind);
        let kind = kind(object);
        if let Some(effect) = decode(kind, &std::ptr::read_unaligned((object + 0x10) as *const [u8; 16])) {
            NOW.lock().unwrap_or_else(|e| e.into_inner())[side] = effect;
        }
    }
}

fn at(effect: Vibration, position: f32) -> Option<TriggerVibration> {
    let amplitude = effect.zones[((position * 10.0) as usize).min(9)];
    (position > 0.0 && effect.frequency != 0 && amplitude != 0)
        .then_some(TriggerVibration { frequency: effect.frequency, amplitude })
}

/// What the trackpads play with the triggers at `positions` (0-1).
pub fn vibration(positions: [f32; 2]) -> [Option<TriggerVibration>; 2] {
    if positions == [0.0; 2] || !sdl::sc2_output() || !host::focused() {
        return [None; 2];
    }
    let now = *NOW.lock().unwrap_or_else(|e| e.into_inner());
    [at(now[0], positions[0]), at(now[1], positions[1])]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_vibration_in_the_triggers_zone_plays() {
        let mut v = [0u8; 16];
        v[..3].copy_from_slice(&[4, 8, 30]);
        let e = decode(5, &v).unwrap();
        assert_eq!(at(e, 0.35), None);
        assert_eq!(at(e, 0.45), Some(TriggerVibration { frequency: 30, amplitude: 8 }));
        assert_eq!(at(e, 1.0), Some(TriggerVibration { frequency: 30, amplitude: 8 }));
        assert_eq!(at(e, 0.0), None);
        // Per zone.
        let mut v = [0u8; 16];
        v[0] = 40;
        v[8] = 2;
        assert_eq!(at(decode(9, &v).unwrap(), 0.75), Some(TriggerVibration { frequency: 40, amplitude: 2 }));
        // Resistance and release end it; anything else says nothing of triggers.
        assert_eq!(decode(3, &v), Some(Vibration::default()));
        assert_eq!(decode(1, &v), None);
    }
}
