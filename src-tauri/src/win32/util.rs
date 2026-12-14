//! Small Win32 helpers shared by the modules.

use crate::win32::raii::OwnedHandle;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, IsHungAppWindow, SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_NORMAL, WM_GETTEXT,
};

/// NUL-terminated UTF-16 buffer that keeps the `PCWSTR` alive.
pub struct WideString(Vec<u16>);

impl WideString {
    pub fn new(s: &str) -> Self {
        Self(s.encode_utf16().chain(std::iter::once(0)).collect())
    }
    pub fn pcwstr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn hwnd_from(raw: isize) -> HWND {
    HWND(raw as *mut core::ffi::c_void)
}

pub fn hwnd_raw(h: HWND) -> isize {
    h.0 as isize
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: buffer is valid for its whole length.
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

/// Hung-window-immune title read: `SendMessageTimeoutW(WM_GETTEXT, SMTO_ABORTIFHUNG, 100ms)`.
pub fn window_title(hwnd: HWND) -> String {
    // SAFETY: read-only query on an arbitrary HWND.
    if unsafe { IsHungAppWindow(hwnd) }.as_bool() {
        return String::new();
    }
    let mut buf = [0u16; 256];
    let mut copied: usize = 0;
    // SAFETY: WM_GETTEXT is marshalled cross-process by USER; the buffer outlives the call.
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_GETTEXT,
            WPARAM(buf.len()),
            LPARAM(buf.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG | SMTO_NORMAL,
            100,
            Some(&mut copied),
        )
    };
    if ok.0 == 0 {
        return String::new();
    }
    from_wide(&buf[..copied.min(buf.len())])
}

/// UIPI-safe: `PROCESS_QUERY_LIMITED_INFORMATION` succeeds even for elevated targets.
pub fn open_limited(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: handle wrapped immediately.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok().and_then(OwnedHandle::new)
}

/// Full Win32 image path of a process opened with [`open_limited`].
pub fn process_path(process: &OwnedHandle) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buffer + in/out length.
    unsafe { QueryFullProcessImageNameW(process.raw(), PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// `(exe file name, window class)` of `h` (exe falls back to `"pid N"`).
pub fn window_exe_and_class(h: HWND) -> (String, String) {
    let mut pid = 0u32;
    // SAFETY: plain window-manager query.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(h, Some(&mut pid)) };
    let exe = open_limited(pid)
        .and_then(|p| process_path(&p))
        .and_then(|p| p.rsplit(['\\', '/']).next().map(str::to_owned))
        .unwrap_or_else(|| format!("pid {pid}"));
    (exe, class_name(h))
}

/// `"exe-name (WindowClass)"` of the current foreground window, for logs.
pub fn foreground_desc() -> String {
    // SAFETY: plain window-manager query.
    let h = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    if h.0.is_null() {
        return "(none)".into();
    }
    let (exe, class) = window_exe_and_class(h);
    format!("{exe} ({class})")
}

pub fn rect_area_nonzero(r: &RECT) -> bool {
    r.right > r.left && r.bottom > r.top
}

pub fn rects_intersect(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

pub fn rect_covers(outer: &RECT, inner: &RECT) -> bool {
    outer.left <= inner.left && outer.top <= inner.top && outer.right >= inner.right && outer.bottom >= inner.bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_math() {
        let a = RECT { left: 0, top: 0, right: 100, bottom: 100 };
        let b = RECT { left: 99, top: 99, right: 200, bottom: 200 };
        let c = RECT { left: 100, top: 0, right: 200, bottom: 100 };
        assert!(rects_intersect(&a, &b));
        assert!(!rects_intersect(&a, &c), "touching edges do not overlap");
        assert!(rect_covers(&a, &RECT { left: 10, top: 10, right: 90, bottom: 100 }));
        assert!(rect_area_nonzero(&a));
        assert!(!rect_area_nonzero(&RECT::default()));
    }

    #[test]
    fn wide_roundtrip() {
        let w = WideString::new("Shell_TrayWnd");
        assert_eq!(from_wide(&w.0), "Shell_TrayWnd");
    }
}
