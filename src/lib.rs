//! SC2 Haptics: a drop-in mod (`mods\SC2Haptics.dll`) that plays the game's
//! stereo pad haptics on the Steam Controller (2026) and adds hold-LT gyro aim.
//!
//! It changes no file. In memory it adds itself in front of whatever the
//! launcher already put at a few places in the game (`title`, `patch`), and
//! listens to the launcher's own SDL3 (`sdl`). GPL-3.0-or-later.
#![allow(non_snake_case)]

pub mod config;
pub mod dsp;
pub mod engine;
pub mod protocol;
pub mod ring;
pub mod servo;
mod capture;
mod feedback;
mod gyro;
mod hid;
mod host;
mod log;
mod patch;
mod reference;
mod runtime;
mod sdl;
mod title;
mod trackpad;
mod triggers;

use windows_sys::Win32::Foundation::{CloseHandle, HMODULE};
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows_sys::Win32::System::Threading::CreateThread;

/// The loaders load mods before the game starts. Only what must happen that
/// early is done here; the rest waits on a thread of its own.
///
/// # Safety
/// Called by Windows.
#[no_mangle]
pub unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, _: *mut core::ffi::c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        host::set_module(module);
        let thread = CreateThread(std::ptr::null(), 0, Some(worker), std::ptr::null(), 0, std::ptr::null_mut());
        if !thread.is_null() {
            CloseHandle(thread);
        }
        title::before_start();
    }
    1
}

unsafe extern "system" fn worker(_: *mut core::ffi::c_void) -> u32 {
    let _ = std::panic::catch_unwind(host::run);
    0
}
