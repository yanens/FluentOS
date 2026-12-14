//! Native Win11 desktop-acrylic backdrops (`drawer-backdrop`, `overlay-backdrop`).
//!
//! CSS `backdrop-filter` inside a transparent WebView2 cannot blur the desktop,
//! so each WebView window gets a tiny zero-WebView2 `WS_POPUP` sitting directly
//! *below* it in z-order, carrying `DWMSBT_TRANSIENTWINDOW` + `DWMWCP_ROUND` +
//! immersive dark mode, inset by [`CORNER_INSET`] so DWM's corner radius hides
//! under the CSS radius.
//!
//! Quirk: DWM renders a system backdrop as its flat "inactive" fallback while
//! the window is not active, and these windows are never activated. Answering
//! `WM_NCACTIVATE` with `wParam = 1` keeps the live acrylic material.

use crate::win32::monitor;
use crate::win32::util::{hwnd_from, hwnd_raw, WideString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, SetWindowPos, ShowWindowAsync, HTTRANSPARENT, MA_NOACTIVATE, SWP_ASYNCWINDOWPOS,
    SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_SHOWWINDOW, SW_HIDE, WM_MOUSEACTIVATE, WM_NCACTIVATE, WM_NCHITTEST, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// Inset (logical px) so the 8px DWM corner radius hides under the CSS radius.
pub const CORNER_INSET: f64 = 2.0;
const CLASS_NAME: &str = "FluentOSAcrylicBackdrop";

static ACRYLIC: AtomicBool = AtomicBool::new(false);

/// Whether the live acrylic system backdrop is available (Win11 22H2+). The UI
/// uses a more opaque tint when it is not.
pub fn acrylic_supported() -> bool {
    ACRYLIC.load(Ordering::Relaxed)
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // Always render as "active" so DWM keeps the acrylic material (see module docs).
        // SAFETY: default processing with a forced wParam.
        WM_NCACTIVATE => unsafe { DefWindowProcW(hwnd, msg, WPARAM(1), lparam) },
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // SAFETY: default processing.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn apply_dwm(hwnd: HWND) -> bool {
    // SAFETY: attribute writes on our own window with correctly sized values.
    unsafe {
        let margins = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const i32 as *const _, 4);
        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);
        let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW;
        match DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop as *const _ as *const _, 4) {
            Ok(()) => true,
            Err(e) => {
                // Pre-22H2 builds: no system backdrop. Fall back to the CSS tint only.
                tracing::info!("DWMWA_SYSTEMBACKDROP_TYPE unavailable ({e}); using tinted fallback");
                false
            }
        }
    }
}

/// Creates one hidden, click-through, topmost acrylic popup. Must run on a
/// thread with a message pump (the shell thread), which also destroys it.
pub fn create_backdrop_window(title: &str) -> Option<isize> {
    static REGISTER: Once = Once::new();
    let class = WideString::new(CLASS_NAME);
    // SAFETY: class registration + window creation on the calling (pumping) thread.
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        REGISTER.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc),
                hInstance: hinst.into(),
                lpszClassName: class.pcwstr(),
                // GDI black = alpha 0 inside the extended frame -> the backdrop shows through.
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                ..Default::default()
            };
            RegisterClassExW(&wc);
        });
        match CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST,
            class.pcwstr(),
            WideString::new(title).pcwstr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        ) {
            Ok(h) => {
                if apply_dwm(h) {
                    ACRYLIC.store(true, Ordering::Relaxed);
                }
                tracing::info!("{title} created (hidden, acrylic={})", acrylic_supported());
                Some(hwnd_raw(h))
            }
            Err(e) => {
                tracing::warn!("{title} creation failed: {e}");
                None
            }
        }
    }
}

/// Shell-thread teardown.
pub fn destroy_backdrop_window(h: isize) {
    if h != 0 {
        // SAFETY: called on the creating (shell) thread.
        let _ = unsafe { DestroyWindow(hwnd_from(h)) };
    }
}

/// Backdrop rect for a WebView rect: inset so DWM's corner stays inside the CSS radius.
pub fn inset_rect(rect: &RECT, scale: f64) -> RECT {
    let inset = monitor::to_physical(CORNER_INSET, scale);
    RECT { left: rect.left + inset, top: rect.top + inset, right: rect.right - inset, bottom: rect.bottom - inset }
}

/// Shows `backdrop` at `rect`, z-ordered directly beneath `above` (its WebView
/// window). `SWP_ASYNCWINDOWPOS`: the caller never blocks on the shell thread.
pub fn sync_backdrop(backdrop: isize, above: isize, rect: RECT) {
    if backdrop == 0 {
        return;
    }
    // SAFETY: our own windows; inserted right after (below) the WebView window.
    unsafe {
        let _ = SetWindowPos(
            hwnd_from(backdrop),
            Some(hwnd_from(above)),
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS | SWP_SHOWWINDOW,
        );
    }
}

pub fn hide_backdrop(backdrop: isize) {
    if backdrop != 0 {
        // SAFETY: async show-state change on our own window (no cross-thread SendMessage).
        let _ = unsafe { ShowWindowAsync(hwnd_from(backdrop), SW_HIDE) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_is_inset_and_scaled() {
        let b = inset_rect(&RECT { left: 100, top: 100, right: 404, bottom: 520 }, 1.5);
        assert_eq!((b.left, b.top, b.right, b.bottom), (103, 103, 401, 517));
        let b = inset_rect(&RECT { left: -1000, top: -200, right: -400, bottom: 400 }, 1.0);
        assert_eq!((b.left, b.top, b.right, b.bottom), (-998, -198, -402, 398));
    }
}
