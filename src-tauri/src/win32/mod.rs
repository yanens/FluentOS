//! Win32 integration layer. Everything that touches raw Windows APIs lives here.

pub mod acrylic;
pub mod app_catalog;
pub mod app_drawer;
pub mod archive;
pub mod archivers;
pub mod autostart;
pub mod clipboard;
pub mod clock_overlay;
pub mod desktop_icons;
pub mod edge_drop;
pub mod context_overlay;
pub mod explorer_ctx;
pub mod explorer_ergonomics;
pub mod icons;
pub mod image_tools;
pub mod job_progress;
pub mod jobs;
pub mod kbd_hook;
pub mod mini_player;
pub mod monitor;
pub mod mouse_hook;
pub mod new_file;
pub mod notify;
pub mod power;
pub mod raii;
pub mod resources;
pub mod running_windows;
pub mod scancode_map;
pub mod shell_ops;
pub mod shell_thread;
pub mod taskbar_bar;
pub mod taskbar_full;
pub mod system_tools;
pub mod sta;
pub mod util;
pub mod webview_util;
pub mod win_hygiene;
pub mod window_preview;
pub mod window_tracker;

pub use webview_util::enable_per_monitor_v2;

use util::WideString;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;

/// One FluentOS per session. The mutex handle intentionally lives for the whole
/// process (the OS releases it on exit).
pub fn acquire_single_instance() -> bool {
    let name = WideString::new("Local\\FluentOS.v2.Singleton");
    // SAFETY: named mutex creation; we only inspect the last error.
    match unsafe { CreateMutexW(None, true, name.pcwstr()) } {
        Ok(handle) => {
            // SAFETY: GetLastError right after CreateMutexW.
            let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            if already {
                drop(raii::OwnedHandle::new(handle));
                false
            } else {
                // Deliberately not wrapped in OwnedHandle: the mutex must live for the
                // whole process and is released by the OS at exit.
                true
            }
        }
        Err(e) => {
            tracing::warn!("CreateMutexW failed ({e}); continuing without single-instance guard");
            true
        }
    }
}
