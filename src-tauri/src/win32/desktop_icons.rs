//! v4-Step 1: one-click hide / show of the native desktop icons.
//!
//! Only the desktop's `SysListView32` is hidden (`SW_HIDE`) — `explorer.exe`,
//! the wallpaper and `SHELLDLL_DefView` (desktop right-click, drag & drop,
//! `IShellWindows`) keep running untouched, and no file or registry value
//! changes. Right-clicking the bare wallpaper then hits `SHELLDLL_DefView` /
//! `WorkerW` / `Progman`, which still open the Smart Capsule with 显示桌面图标.

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, FindWindowExW, FindWindowW, IsWindowVisible, ShowWindowAsync, SW_HIDE, SW_SHOW};

use crate::win32::util::WideString;

fn child(parent: HWND, class: &str) -> Option<HWND> {
    let c = WideString::new(class);
    // SAFETY: class name outlives the call; a null result is an Err.
    unsafe { FindWindowExW(Some(parent), None, c.pcwstr(), PCWSTR::null()) }.ok().filter(|h| !h.0.is_null())
}

fn listview_of(top: HWND) -> Option<HWND> {
    child(top, "SHELLDLL_DefView").and_then(|v| child(v, "SysListView32"))
}

/// The desktop icon list: under `Progman`, or under the `WorkerW` that hosts
/// `SHELLDLL_DefView` (after a wallpaper slideshow / Win+Tab moved it).
pub fn listview() -> Option<HWND> {
    let progman = WideString::new("Progman");
    // SAFETY: plain lookup.
    if let Some(lv) = unsafe { FindWindowW(progman.pcwstr(), PCWSTR::null()) }.ok().filter(|h| !h.0.is_null()).and_then(listview_of) {
        return Some(lv);
    }
    let mut found: Option<HWND> = None;
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        if crate::win32::util::class_name(h) == "WorkerW" {
            if let Some(lv) = listview_of(h) {
                // SAFETY: lp is the `&mut Option<HWND>` passed below, alive for the call.
                unsafe { *(lp.0 as *mut Option<HWND>) = Some(lv) };
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    // SAFETY: synchronous enumeration; `found` outlives it.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize)) };
    found
}

/// Icons currently shown (`true` when the desktop view can't be found).
pub fn is_visible() -> bool {
    // SAFETY: plain query.
    listview().map_or(true, |lv| unsafe { IsWindowVisible(lv) }.as_bool())
}

/// Hides / shows the icons. Returns the new hidden state.
pub fn set_hidden(hidden: bool) -> Result<bool, String> {
    let lv = listview().ok_or_else(|| crate::tr!("暂时找不到桌面视图，请稍后再试", "The desktop view isn't available right now — try again in a moment"))?;
    // SAFETY: async show state change of the shell's own window (never blocks on Explorer).
    let _ = unsafe { ShowWindowAsync(lv, if hidden { SW_HIDE } else { SW_SHOW }) };
    tracing::info!("desktop icons {}", if hidden { "hidden" } else { "shown" });
    Ok(hidden)
}

/// Flips the current visibility. Returns the new hidden state.
pub fn toggle() -> Result<bool, String> {
    set_hidden(is_visible())
}
