//! One-shot top-level window snapshot (on drawer open — never polled): which
//! catalog apps currently have a real, switchable window.

use crate::app_key::{canonical_aumid, canonical_path};
use crate::win32::util::{class_name, hwnd_raw, open_limited, process_path};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, TRUE};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_OWNER,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

const APP_FRAME_CLASS: &str = "ApplicationFrameWindow";
const CORE_WINDOW_CLASS: &str = "Windows.UI.Core.CoreWindow";

/// A switchable top-level window and its canonical identity parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningWindow {
    pub hwnd: isize,
    pub aumid: Option<String>,
    pub exe: Option<String>,
}

/// Facts for the pure Alt+Tab-style filter.
#[derive(Debug, Clone, Default)]
pub struct WindowFacts {
    pub visible: bool,
    pub cloaked: bool,
    pub tool_window: bool,
    pub app_window: bool,
    pub has_owner: bool,
    pub ghost_frame: bool,
    pub own_process: bool,
}

/// Alt+Tab-style filter: visible, not cloaked (other virtual desktop), not a
/// tool / owned window unless `WS_EX_APPWINDOW`, no empty UWP frames, never ours.
pub fn is_switchable(f: &WindowFacts) -> bool {
    f.visible && !f.cloaked && !f.own_process && !f.ghost_frame && (f.app_window || (!f.tool_window && !f.has_owner))
}

pub(crate) fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: out-param is a valid u32.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

pub(crate) fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    // SAFETY: DWMWA_CLOAKED writes a DWORD.
    let r = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, std::mem::size_of::<u32>() as u32) };
    r.is_ok() && cloaked != 0
}

/// Hosted `CoreWindow` child of an `ApplicationFrameWindow` (distinct PID).
pub(crate) fn core_window_child(frame: HWND) -> Option<HWND> {
    struct Ctx {
        frame_pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(child: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam is the &mut Ctx passed below for this synchronous enumeration.
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        if class_name(child) == CORE_WINDOW_CLASS && pid_of(child) != ctx.frame_pid {
            ctx.found = Some(child);
            return BOOL(0);
        }
        TRUE
    }
    let mut ctx = Ctx { frame_pid: pid_of(frame), found: None };
    // SAFETY: callback only touches ctx during the call.
    unsafe {
        let _ = EnumChildWindows(Some(frame), Some(each), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.found
}

pub(crate) fn window_aumid(hwnd: HWND) -> Option<String> {
    // SAFETY: STA thread; the PROPVARIANT string is freed with CoTaskMemFree.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let pv = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let p = PropVariantToStringAlloc(&pv).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.trim().is_empty())
    }
}

fn describe(hwnd: HWND, own_pid: u32) -> Option<RunningWindow> {
    let pid = switchable_pid(hwnd, own_pid)?;
    let (aumid, exe) = identity_of(hwnd, pid);
    Some(RunningWindow { hwnd: hwnd_raw(hwnd), aumid, exe })
}

/// v4-Step 2: the Alt+Tab filter alone → the owning process id (a UWP
/// frame's hosted app), or `None` when the window is not switchable.
pub(crate) fn switchable_pid(hwnd: HWND, own_pid: u32) -> Option<u32> {
    let class = class_name(hwnd);
    let mut pid = pid_of(hwnd);
    // SAFETY: read-only queries on an arbitrary HWND.
    let facts = unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let core = (class == APP_FRAME_CLASS).then(|| core_window_child(hwnd)).flatten();
        if let Some(c) = core {
            pid = pid_of(c);
        }
        WindowFacts {
            visible: IsWindowVisible(hwnd).as_bool(),
            cloaked: is_cloaked(hwnd),
            tool_window: ex & WS_EX_TOOLWINDOW.0 != 0,
            app_window: ex & WS_EX_APPWINDOW.0 != 0,
            has_owner: GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.0.is_null()),
            ghost_frame: class == APP_FRAME_CLASS && core.is_none() && !IsIconic(hwnd).as_bool(),
            own_process: pid == own_pid,
        }
    };
    is_switchable(&facts).then_some(pid)
}

/// Canonical `(AUMID, exe path)` of a switchable window (call on an STA).
pub(crate) fn identity_of(hwnd: HWND, pid: u32) -> (Option<String>, Option<String>) {
    let exe = open_limited(pid).as_ref().and_then(process_path).as_deref().and_then(canonical_path);
    let aumid = window_aumid(hwnd).as_deref().and_then(canonical_aumid);
    (aumid, exe)
}

/// Every top-level window, in z-order (front first).
pub(crate) fn top_level_windows() -> Vec<isize> {
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam is the &mut Vec<isize> passed below, valid during the synchronous call.
        let v = unsafe { &mut *(lparam.0 as *mut Vec<isize>) };
        v.push(hwnd_raw(hwnd));
        TRUE
    }
    let mut all: Vec<isize> = Vec::new();
    // SAFETY: synchronous enumeration with a callback that only touches `all`.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut Vec<isize> as isize));
    }
    all
}

/// Top-level switchable windows in z-order (most recently active first). Call on an STA.
pub fn snapshot() -> Vec<RunningWindow> {
    let own = std::process::id();
    top_level_windows().into_iter().filter_map(|h| describe(crate::win32::util::hwnd_from(h), own)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_tab_filter() {
        let base = WindowFacts { visible: true, ..Default::default() };
        assert!(is_switchable(&base));
        assert!(!is_switchable(&WindowFacts { visible: false, ..base.clone() }));
        assert!(!is_switchable(&WindowFacts { cloaked: true, ..base.clone() }), "other virtual desktop");
        assert!(!is_switchable(&WindowFacts { tool_window: true, ..base.clone() }));
        assert!(!is_switchable(&WindowFacts { has_owner: true, ..base.clone() }), "dialogs");
        assert!(is_switchable(&WindowFacts { has_owner: true, app_window: true, ..base.clone() }), "WS_EX_APPWINDOW wins");
        assert!(!is_switchable(&WindowFacts { ghost_frame: true, ..base.clone() }));
        assert!(!is_switchable(&WindowFacts { own_process: true, ..base }), "never our own windows");
    }
}
