//! v4.2-Step 1: File Explorer ergonomics with zero injection into `explorer.exe`
//! (Polish 1: the side-by-side dual pane was removed).
//!
//! * **Double-click blank space → up one level.** `mouse_hook` pairs left
//!   presses inside an Explorer file pane with [`DoubleClickTracker`] (same
//!   window, `GetDoubleClickTime()`, `SM_CX/CYDOUBLECLK`, no modifiers) and
//!   never swallows them. Every first press is probed on `fluent-ctx` (MSAA
//!   role under the cursor): a single press never navigates, so that probe is
//!   race-free. The pair navigates up only when the first press *and* the
//!   point now are blank background (`LIST` / `CLIENT` / `PANE`, never a list
//!   item, text, button, scrollbar or header) and no inline rename / menu is
//!   active: `IShellBrowser::BrowseObject(NULL, SBSP_PARENT | SBSP_SAMEBROWSER)`,
//!   with a tagged `Alt+Up` as the fallback.

use crate::win32::util::{class_name, hwnd_from, hwnd_raw};
use std::sync::Mutex;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{ROLE_SYSTEM_CLIENT, ROLE_SYSTEM_LIST, ROLE_SYSTEM_PANE};
use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GA_ROOT};

// ───────────────────────────── double-click up ─────────────────────────────

/// Pure pairing of left presses into a double-click (hook thread).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DoubleClickTracker {
    /// The previous press: (window, x, y, tick).
    last: Option<(isize, i32, i32, u32)>,
}

impl DoubleClickTracker {
    pub const fn new() -> Self {
        Self { last: None }
    }

    pub fn reset(&mut self) {
        self.last = None;
    }

    /// A left press. `Some(first_tick)` = it completes a double-click (the
    /// tracker then resets, so a triple-click never fires twice).
    #[allow(clippy::too_many_arguments)]
    pub fn on_down(&mut self, hwnd: isize, x: i32, y: i32, tick: u32, dbl_ms: u32, cx: i32, cy: i32) -> Option<u32> {
        if let Some((h, lx, ly, lt)) = self.last {
            if h == hwnd && tick.wrapping_sub(lt) <= dbl_ms && (x - lx).abs() <= cx / 2 && (y - ly).abs() <= cy / 2 {
                self.last = None;
                return Some(lt);
            }
        }
        self.last = Some((hwnd, x, y, tick));
        None
    }
}

/// Is this MSAA role the file pane's blank background?
pub fn is_blank_role(role: u32) -> bool {
    matches!(role, ROLE_SYSTEM_LIST | ROLE_SYSTEM_CLIENT | ROLE_SYSTEM_PANE)
}

/// The last probed first press: (window, tick, blank).
static PROBE: Mutex<Option<(isize, u32, bool)>> = Mutex::new(None);

/// Pure: may the pair navigate? (first press probed blank, same window / tick).
pub fn probe_allows(probe: Option<(isize, u32, bool)>, hwnd: isize, first_tick: u32) -> bool {
    probe.is_some_and(|(h, t, blank)| h == hwnd && t == first_tick && blank)
}

/// `fluent-mouse`: a first left press in an Explorer file pane.
pub fn on_click(x: i32, y: i32, hwnd: isize, tick: u32) {
    crate::win32::explorer_ctx::post(move || {
        let blank = crate::win32::explorer_ctx::hit_role((x, y)).is_some_and(is_blank_role);
        *crate::state::lock(&PROBE) = Some((hwnd, tick, blank));
    });
}

/// Inline rename / menu / move-size active on the window's thread?
fn is_busy(root: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE};
    let mut gi = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: read-only thread queries with a sized out-struct.
    unsafe {
        let tid = GetWindowThreadProcessId(root, None);
        if tid == 0 || GetGUIThreadInfo(tid, &mut gi).is_err() {
            return true;
        }
    }
    let modal = (gi.flags.0 & (GUI_INMENUMODE.0 | GUI_POPUPMENUMODE.0 | GUI_INMOVESIZE.0)) != 0;
    modal || !gi.hwndCaret.0.is_null() || (!gi.hwndFocus.0.is_null() && class_name(gi.hwndFocus) == "Edit")
}

fn send_alt_up() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};
    let inputs = crate::win32::kbd_hook::alt_up_inputs();
    // SAFETY: a fully initialised, tagged input array.
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
}

/// `fluent-mouse`: the second press of a pair (queued after the first's probe).
pub fn on_double_click(x: i32, y: i32, hwnd: isize, first_tick: u32) {
    crate::win32::explorer_ctx::post(move || {
        let probe = crate::state::lock(&PROBE).take();
        if !probe_allows(probe, hwnd, first_tick) {
            tracing::debug!("explorer double-click: first press was not on blank space");
            return;
        }
        let role = crate::win32::explorer_ctx::hit_role((x, y));
        if !role.is_some_and(is_blank_role) {
            tracing::debug!("explorer double-click: not blank now (role {role:?})");
            return;
        }
        // SAFETY: plain ancestor query.
        let root = unsafe { GetAncestor(hwnd_from(hwnd), GA_ROOT) };
        if is_busy(root) {
            tracing::debug!("explorer double-click: rename / menu active, ignored");
            return;
        }
        match crate::win32::explorer_ctx::browse_parent(hwnd_raw(root), hwnd) {
            Ok(()) => tracing::info!("explorer: double-click on blank space → up one level"),
            Err(e) => {
                // SAFETY: read-only query.
                let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } == root;
                if front {
                    tracing::info!("explorer: {e}; sent tagged Alt+Up");
                    send_alt_up();
                } else {
                    tracing::info!("explorer: {e}; window not in front, no Alt+Up");
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Accessibility::{ROLE_SYSTEM_COLUMNHEADER, ROLE_SYSTEM_LISTITEM, ROLE_SYSTEM_PUSHBUTTON, ROLE_SYSTEM_SCROLLBAR, ROLE_SYSTEM_STATICTEXT, ROLE_SYSTEM_TEXT};

    const MS: u32 = 500;
    const CX: i32 = 4;
    const CY: i32 = 4;

    #[test]
    fn double_click_pairs_same_window_time_and_distance() {
        let mut t = DoubleClickTracker::new();
        assert_eq!(t.on_down(7, 100, 100, 1_000, MS, CX, CY), None, "first press");
        assert_eq!(t.on_down(7, 102, 98, 1_400, MS, CX, CY), Some(1_000), "within 500 ms and ±2 px");
        assert_eq!(t.on_down(7, 102, 98, 1_450, MS, CX, CY), None, "a third press starts over (no double fire)");
        let mut t = DoubleClickTracker::new();
        t.on_down(7, 100, 100, 1_000, MS, CX, CY);
        assert_eq!(t.on_down(7, 100, 100, 1_501, MS, CX, CY), None, "too slow");
        assert_eq!(t.on_down(7, 103, 100, 1_700, MS, CX, CY), None, "3 px > cx/2");
        assert_eq!(t.on_down(8, 103, 100, 1_800, MS, CX, CY), None, "another window");
        assert_eq!(t.on_down(8, 103, 102, 1_900, MS, CX, CY), Some(1_800));
        let mut t = DoubleClickTracker::new();
        t.on_down(1, -1500, -20, u32::MAX - 100, MS, CX, CY);
        assert_eq!(t.on_down(1, -1499, -21, 150, MS, CX, CY), Some(u32::MAX - 100), "GetTickCount wrap, negative coords");
        t.on_down(1, 0, 0, 10, MS, CX, CY);
        t.reset();
        assert_eq!(t.on_down(1, 0, 0, 20, MS, CX, CY), None, "reset forgets the first press");
    }

    #[test]
    fn only_blank_background_roles_go_up() {
        for r in [ROLE_SYSTEM_LIST, ROLE_SYSTEM_CLIENT, ROLE_SYSTEM_PANE] {
            assert!(is_blank_role(r), "{r}");
        }
        for r in [ROLE_SYSTEM_LISTITEM, ROLE_SYSTEM_TEXT, ROLE_SYSTEM_STATICTEXT, ROLE_SYSTEM_PUSHBUTTON, ROLE_SYSTEM_SCROLLBAR, ROLE_SYSTEM_COLUMNHEADER] {
            assert!(!is_blank_role(r), "{r}");
        }
        assert!(probe_allows(Some((5, 100, true)), 5, 100));
        assert!(!probe_allows(Some((5, 100, false)), 5, 100), "first press was on an item");
        assert!(!probe_allows(Some((5, 99, true)), 5, 100), "stale probe");
        assert!(!probe_allows(Some((6, 100, true)), 5, 100), "other window");
        assert!(!probe_allows(None, 5, 100), "no probe yet");
    }
}
