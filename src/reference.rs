use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

#[derive(Clone, Copy)]
pub(crate) struct Reference {
    set_active: unsafe extern "C" fn(u8),
    gain: unsafe extern "C" fn() -> f32,
}

impl Reference {
    pub(crate) fn set_active(self, active: bool) {
        // SAFETY: LMB keeps its deferred mods loaded for the game session.
        unsafe { (self.set_active)(u8::from(active)) };
    }

    pub(crate) fn gain(self) -> f32 {
        // SAFETY: the versioned export returns the mod's linear mixer gain.
        unsafe { (self.gain)() }
    }
}

pub(crate) fn find() -> Option<Reference> {
    for name in ["dualsense-ps5.dll", "dualsense_ps5.dll"] {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: the module name and symbol names are NUL terminated.
        unsafe {
            let module = GetModuleHandleW(wide.as_ptr());
            if module.is_null() {
                continue;
            }
            let set_active = GetProcAddress(module, c"dualsense_ps5_sc2_active_v1".as_ptr().cast())?;
            let gain = GetProcAddress(module, c"dualsense_ps5_sc2_gain_v1".as_ptr().cast())?;
            return Some(Reference {
                set_active: std::mem::transmute::<_, unsafe extern "C" fn(u8)>(set_active),
                gain: std::mem::transmute::<_, unsafe extern "C" fn() -> f32>(gain),
            });
        }
    }
    None
}
