//! v4.2-Step 2 (Route A): the Windows keys are **100% native**. FluentOS no
//! longer intercepts `VK_LWIN` / `VK_RWIN` / `Win+*` (the old Left-Win / F24
//! drawer trigger is gone). The `WH_KEYBOARD_LL` hook on `fluent-shell`
//! now does only two observe-first jobs:
//!
//! * **Double-tap Left Ctrl → Resource Drawer** ([`DoubleCtrlState`]). Pure
//!   observation: `VK_LCONTROL` is *never* swallowed, so `Ctrl+C / V / Z / S`
//!   stay native. A tap is "solo" when it is held ≤ [`MAX_TAP_HOLD_MS`] and no
//!   other key / mouse button / wheel happened while it was down; two solo taps
//!   within [`MAX_DOUBLE_GAP_MS`] post [`WM_APP_DOUBLE_CTRL`].
//! * **Space → QuickLook** ([`SpaceGuard`]). Only an unmodified raw `VK_SPACE`
//!   down while File Explorer's / the desktop's item view has focus
//!   ([`is_quicklook_focus_safe`]: never an edit, rename, address or search
//!   box, never the navigation tree, never another app) is swallowed and posts
//!   [`WM_APP_QUICKLOOK_TOGGLE`]. Type-ahead ("my file") within
//!   [`TYPEAHEAD_MS`] of a character key keeps its space. Its matching
//!   repeats / key-up are swallowed too, so nothing half-arrives anywhere.
//!
//! The hook is installed only while one of the two switches is on. Our own
//! tagged input ([`FLUENT_INJECT_TAG`]) always passes untouched. A physical
//! `F24` is still *observed* (never swallowed) so Settings can show the legacy
//! `LWin → F24` Scancode Map recovery banner.

use crate::win32::raii::OwnedWindowsHook;
use crate::win32::util::{class_name, hwnd_raw};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VIRTUAL_KEY};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetGUIThreadInfo, GetParent, GetWindowThreadProcessId, PostThreadMessageW, SetWindowsHookExW, GUITHREADINFO, GUI_CARETBLINKING, GUI_INMENUMODE,
    GUI_INMOVESIZE, GUI_POPUPMENUMODE, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_SYSKEYDOWN,
};

pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;
pub const VK_LCONTROL: u32 = 0xA2;
pub const VK_SPACE: u32 = 0x20;
/// What a legacy `LWin → F24` Scancode Map turns the physical Left Win into.
pub const VK_F24: u32 = 0x87;
/// Scan code of the Left Win key (an extended key).
pub const SC_LWIN: u16 = 0x5B;
/// `dwExtraInfo` of our own injected input (`"FLUE"`).
pub const FLUENT_INJECT_TAG: usize = 0x464C_5545;
/// A Ctrl press held longer than this is not a tap.
pub const MAX_TAP_HOLD_MS: u32 = 350;
/// Second solo tap must be released within this of the first one's release.
pub const MAX_DOUBLE_GAP_MS: u32 = 420;
/// A space within this of a character key is Explorer type-ahead ("my file").
pub const TYPEAHEAD_MS: u32 = 1000;

/// Shell thread: (un)install the hook to match the two switches.
pub const WM_APP_KBD_HOOK: u32 = WM_APP + 0xA1;
/// Shell thread: Left Ctrl was double-tapped — toggle the drawer.
pub const WM_APP_DOUBLE_CTRL: u32 = WM_APP + 0xA2;
/// Shell thread: Space for QuickLook (`wParam` focus HWND, `lParam` foreground
/// HWND; both 0 = dismiss the open QuickLook).
pub const WM_APP_QUICKLOOK_TOGGLE: u32 = WM_APP + 0xA5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookAction {
    PassThrough,
    /// Observed a double tap: the key still passes (never swallowed).
    PassThroughAndToggleDrawer,
    /// Drop the event (`LRESULT(1)`): the tail of a swallowed QuickLook Space.
    Swallow,
    /// Drop this Space and toggle QuickLook.
    SwallowAndToggleQuickLook,
}

impl HookAction {
    pub fn swallows(self) -> bool {
        matches!(self, HookAction::Swallow | HookAction::SwallowAndToggleQuickLook)
    }
}

/// Pure double-tap Left Ctrl detector (see the module docs). Never swallows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DoubleCtrlState {
    /// `KBDLLHOOKSTRUCT.time` of the (first, non-repeat) Left Ctrl down.
    pub down_at: Option<u32>,
    /// Another key / pointer event happened while Left Ctrl was down.
    pub dirty: bool,
    /// Release time of the last solo tap (the first half of a double tap).
    pub last_solo_up_at: Option<u32>,
}

impl DoubleCtrlState {
    pub const fn idle() -> Self {
        Self { down_at: None, dirty: false, last_solo_up_at: None }
    }

    pub fn on_key(&mut self, vk: u32, is_down: bool, extra_info: usize, time_ms: u32, enabled: bool, fullscreen: bool) -> HookAction {
        use HookAction::*;
        if extra_info == FLUENT_INJECT_TAG {
            return PassThrough;
        }
        if vk != VK_LCONTROL {
            if is_down {
                // Ctrl+C / Ctrl+Shift… (dirty), or typing between two taps.
                if self.down_at.is_some() {
                    self.dirty = true;
                }
                self.last_solo_up_at = None;
            }
            return PassThrough;
        }
        if is_down {
            // Hardware auto-repeat keeps the initial down time.
            if self.down_at.is_none() {
                self.down_at = Some(time_ms);
                self.dirty = false;
            }
            return PassThrough;
        }
        let Some(down) = self.down_at.take() else { return PassThrough };
        let solo = !std::mem::take(&mut self.dirty) && time_ms.wrapping_sub(down) <= MAX_TAP_HOLD_MS;
        if !solo || !enabled || fullscreen {
            self.last_solo_up_at = None;
            return PassThrough;
        }
        match self.last_solo_up_at {
            Some(prev) if time_ms.wrapping_sub(prev) <= MAX_DOUBLE_GAP_MS => {
                *self = Self::idle();
                PassThroughAndToggleDrawer
            }
            _ => {
                self.last_solo_up_at = Some(time_ms);
                PassThrough
            }
        }
    }

    /// A mouse button / wheel: `Ctrl+Click` is a chord, and a click between
    /// two taps breaks the pair.
    pub fn on_pointer_activity(&mut self) {
        if self.down_at.is_some() {
            self.dirty = true;
        }
        self.last_solo_up_at = None;
    }
}

/// Pure QuickLook Space guard (see the module docs).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SpaceGuard {
    /// Space is physically down (repeats are downs while this is set).
    pub down: bool,
    /// This press was swallowed: its repeats and key-up are swallowed too.
    pub swallowed: bool,
    /// Last character key (type-ahead) down.
    pub last_char_at: Option<u32>,
}

/// Keys that type into Explorer's type-ahead search (letters, digits, numpad, OEM).
pub fn is_char_vk(vk: u32) -> bool {
    matches!(vk, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
}

/// Pure: is the focused control File Explorer's / the desktop's item view?
/// Allow-list only: everything else (edit / rename / address / search boxes,
/// XAML input sites, combo boxes, the navigation tree, other apps) is unsafe.
pub fn is_quicklook_focus_safe(fg_class: &str, focus_class: &str, focus_parent_class: &str) -> bool {
    if !matches!(fg_class, "CabinetWClass" | "Progman" | "WorkerW") {
        return false;
    }
    match focus_class {
        "SHELLDLL_DefView" => true,
        "DirectUIHWND" | "SysListView32" => focus_parent_class == "SHELLDLL_DefView",
        _ => false,
    }
}

impl SpaceGuard {
    pub const fn idle() -> Self {
        Self { down: false, swallowed: false, last_char_at: None }
    }

    /// `focus_safe` runs only for a fresh, eligible press (Win32 queries).
    #[allow(clippy::too_many_arguments)]
    pub fn on_space(&mut self, is_down: bool, time_ms: u32, enabled: bool, fullscreen: bool, modifiers: bool, quicklook_open: bool, focus_safe: impl FnOnce() -> bool) -> HookAction {
        use HookAction::*;
        if !is_down {
            self.down = false;
            return if std::mem::take(&mut self.swallowed) { Swallow } else { PassThrough };
        }
        if self.down {
            return if self.swallowed { Swallow } else { PassThrough };
        }
        self.down = true;
        if !enabled || fullscreen || modifiers {
            return PassThrough;
        }
        if quicklook_open {
            self.swallowed = true;
            return SwallowAndToggleQuickLook;
        }
        if self.last_char_at.is_some_and(|t| time_ms.wrapping_sub(t) <= TYPEAHEAD_MS) {
            self.last_char_at = Some(time_ms);
            return PassThrough;
        }
        if focus_safe() {
            self.swallowed = true;
            return SwallowAndToggleQuickLook;
        }
        PassThrough
    }

    pub fn on_other_key(&mut self, vk: u32, is_down: bool, time_ms: u32) {
        if is_down && is_char_vk(vk) {
            self.last_char_at = Some(time_ms);
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct KbdState {
    ctrl: DoubleCtrlState,
    space: SpaceGuard,
}

static STATE: Mutex<KbdState> = Mutex::new(KbdState { ctrl: DoubleCtrlState::idle(), space: SpaceGuard::idle() });
/// A physical F24 reached the hook since start-up: a legacy Scancode Map is live.
static SEEN_F24: AtomicBool = AtomicBool::new(false);
static DOUBLE_CTRL: AtomicBool = AtomicBool::new(false);
static QUICK_LOOK: AtomicBool = AtomicBool::new(false);
static FULLSCREEN: AtomicBool = AtomicBool::new(false);

/// Has the physical Left Win arrived as F24 (legacy map active) since start-up?
pub fn has_seen_f24() -> bool {
    SEEN_F24.load(Ordering::Relaxed)
}

thread_local! {
    /// The installed hook (`fluent-shell` only).
    static HOOK: RefCell<Option<OwnedWindowsHook>> = const { RefCell::new(None) };
}

/// Thread id that owns the hook (`fluent-shell`; 0 = not attached).
static KBD_THREAD: AtomicU32 = AtomicU32::new(0);

/// Any thread: Settings → double-tap Left Ctrl.
pub fn set_double_ctrl(on: bool) {
    if DOUBLE_CTRL.swap(on, Ordering::AcqRel) != on {
        post_kbd(WM_APP_KBD_HOOK, 0, 0);
    }
}

/// Any thread: Settings → Spacebar QuickLook.
pub fn set_quick_look(on: bool) {
    if QUICK_LOOK.swap(on, Ordering::AcqRel) != on {
        post_kbd(WM_APP_KBD_HOOK, 0, 0);
    }
}

pub fn is_double_ctrl_enabled() -> bool {
    DOUBLE_CTRL.load(Ordering::Acquire)
}

/// The hook is wanted while either switch is on.
pub fn hook_wanted(double_ctrl: bool, quick_look: bool) -> bool {
    double_ctrl || quick_look
}

/// `shell_thread::on_foreground_changed`.
pub fn set_fullscreen(on: bool) {
    FULLSCREEN.store(on, Ordering::Relaxed);
}

/// Session lock / unlock, hook (un)install: forget any half-seen press.
pub fn reset_state() {
    *crate::state::lock(&STATE) = KbdState::default();
}

/// `mouse_hook`: a click / wheel — `Ctrl+Click` never counts as a solo tap.
pub fn notify_pointer_activity() {
    crate::state::lock(&STATE).ctrl.on_pointer_activity();
}

fn post_kbd(msg: u32, w: usize, l: isize) {
    let tid = KBD_THREAD.load(Ordering::Acquire);
    if tid != 0 {
        // SAFETY: posting to our own message-loop thread.
        if let Err(e) = unsafe { PostThreadMessageW(tid, msg, WPARAM(w), LPARAM(l)) } {
            tracing::debug!("PostThreadMessageW(kbd hook thread, {msg:#x}) failed: {e}");
        }
    }
}

/// Shell thread start-up: the hook lives on `fluent-shell` (next to the mouse
/// hook), which then handles [`WM_APP_KBD_HOOK`] by calling [`sync`].
pub fn attach_to_current_thread() {
    // SAFETY: plain thread-id query.
    KBD_THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
    sync();
}

/// Hook thread: start-up and [`WM_APP_KBD_HOOK`].
pub fn sync() {
    let (ctrl, ql) = (DOUBLE_CTRL.load(Ordering::Acquire), QUICK_LOOK.load(Ordering::Acquire));
    let want = hook_wanted(ctrl, ql);
    HOOK.with(|h| {
        let mut h = h.borrow_mut();
        match (want, h.is_some()) {
            (true, false) => {
                reset_state();
                *h = install(ctrl, ql);
            }
            (false, true) => {
                *h = None;
                reset_state();
                tracing::info!("WH_KEYBOARD_LL hook removed (double-tap Ctrl and QuickLook both off)");
            }
            (true, true) => tracing::info!("keyboard hook: double-tap Left Ctrl = {ctrl}, Spacebar QuickLook = {ql}"),
            (false, false) => {}
        }
    });
}

/// Shell thread teardown.
pub fn uninstall() {
    KBD_THREAD.store(0, Ordering::Release);
    HOOK.with(|h| h.borrow_mut().take());
    reset_state();
}

fn install(ctrl: bool, ql: bool) -> Option<OwnedWindowsHook> {
    // SAFETY: global low-level hook bound to this module; removed by the guard.
    let hook = unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_proc), Some(hinst.into()), 0)
    };
    match hook.ok().and_then(OwnedWindowsHook::new) {
        Some(h) => {
            tracing::info!("WH_KEYBOARD_LL hook installed: double-tap Left Ctrl = {ctrl} (observe only), Spacebar QuickLook = {ql} (Explorer / desktop item view only); Win keys native");
            Some(h)
        }
        None => {
            tracing::warn!("WH_KEYBOARD_LL hook unavailable; double-tap Ctrl / QuickLook off");
            None
        }
    }
}

fn key_input(vk: u32, scan: u16, up: bool, extended: bool) -> INPUT {
    let mut flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk as u16), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: FLUENT_INJECT_TAG },
        },
    }
}

/// v4.1: one atomic tagged `Win+N` (Notification Center): `LWin↓ N↓ N↑ LWin↑`.
/// The tag makes this hook pass every event straight through, so it works
/// even with the `LWin → F24` Scancode Map active.
pub fn win_n_inputs() -> [INPUT; 4] {
    [lwin_down_input(), key_input(0x4E, 0x31, false, false), key_input(0x4E, 0x31, true, false), lwin_up_input()]
}

/// v4.2: tagged `Alt+Up` (Explorer "up one level" fallback): `Alt↓ Up↓ Up↑ Alt↑`.
pub fn alt_up_inputs() -> [INPUT; 4] {
    [key_input(0x12, 0x38, false, false), key_input(0x26, 0x48, false, true), key_input(0x26, 0x48, true, true), key_input(0x12, 0x38, true, false)]
}

/// Tagged, extended `VK_LWIN` key-down.
pub fn lwin_down_input() -> INPUT {
    key_input(VK_LWIN, SC_LWIN, false, true)
}

/// Tagged, extended `VK_LWIN` key-up (releases a chord started from F24).
pub fn lwin_up_input() -> INPUT {
    key_input(VK_LWIN, SC_LWIN, true, true)
}


fn key_down(vk: i32) -> bool {
    // SAFETY: plain key-state query.
    (unsafe { GetAsyncKeyState(vk) }) < 0
}

/// Shift / Ctrl / Alt / Win held (the state *before* this event).
fn modifiers_down() -> bool {
    [0x10, 0x11, 0x12, VK_LWIN as i32, VK_RWIN as i32].into_iter().any(key_down)
}

/// Win32 only (< 0.1 ms, no COM): the foreground + focused window when the
/// focus is a File Explorer / desktop item view and no menu / caret is active.
fn quicklook_focus() -> Option<(isize, isize)> {
    // SAFETY: read-only window queries (cross-process GetGUIThreadInfo is allowed).
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let tid = GetWindowThreadProcessId(fg, None);
        let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        GetGUIThreadInfo(tid, &mut gti).ok()?;
        if gti.flags.0 & (GUI_INMENUMODE.0 | GUI_POPUPMENUMODE.0 | GUI_INMOVESIZE.0 | GUI_CARETBLINKING.0) != 0 || gti.hwndFocus.0.is_null() {
            return None;
        }
        let parent = GetParent(gti.hwndFocus).unwrap_or_default();
        let safe = is_quicklook_focus_safe(&class_name(fg), &class_name(gti.hwndFocus), &if parent.0.is_null() { String::new() } else { class_name(parent) });
        safe.then(|| (hwnd_raw(fg), hwnd_raw(gti.hwndFocus)))
    }
}

unsafe extern "system" fn kbd_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: for WH_KEYBOARD_LL, lParam points to a valid KBDLLHOOKSTRUCT during the call.
        let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let injected = (k.flags.0 & LLKHF_INJECTED.0) != 0;
        if k.vkCode == VK_F24 && !injected && !SEEN_F24.swap(true, Ordering::Relaxed) {
            tracing::info!("Left Win arrives as F24: a legacy Scancode Map is still active (Settings offers to restore it)");
        }
        let fullscreen = FULLSCREEN.load(Ordering::Relaxed);
        let mut st = crate::state::lock(&STATE);
        let ctrl = st.ctrl.on_key(k.vkCode, down, k.dwExtraInfo, k.time, DOUBLE_CTRL.load(Ordering::Relaxed), fullscreen);
        let mut found = None;
        let action = if k.vkCode == VK_SPACE && k.dwExtraInfo != FLUENT_INJECT_TAG {
            let ql = QUICK_LOOK.load(Ordering::Relaxed);
            let open = crate::win32::context_overlay::is_quicklook_open();
            st.space.on_space(down, k.time, ql, fullscreen, ql && down && modifiers_down(), open, || {
                found = quicklook_focus();
                found.is_some()
            })
        } else {
            st.space.on_other_key(k.vkCode, down, k.time);
            ctrl
        };
        drop(st);
        match action {
            HookAction::PassThrough => {}
            HookAction::PassThroughAndToggleDrawer => {
                tracing::debug!("kbd hook: Left Ctrl double tap");
                post_kbd(WM_APP_DOUBLE_CTRL, 0, 0);
            }
            HookAction::Swallow => return LRESULT(1),
            HookAction::SwallowAndToggleQuickLook => {
                let (fg, focus) = found.unwrap_or((0, 0));
                post_kbd(WM_APP_QUICKLOOK_TOGGLE, focus as usize, fg);
                return LRESULT(1);
            }
        }
    }
    // SAFETY: plain pass-through.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use HookAction::*;

    const C: u32 = 0x43;
    const V: u32 = 0x56;

    fn ctrl(s: &mut DoubleCtrlState, down: bool, t: u32) -> HookAction {
        s.on_key(VK_LCONTROL, down, 0, t, true, false)
    }
    fn tap(s: &mut DoubleCtrlState, t: u32, hold: u32) -> HookAction {
        assert_eq!(ctrl(s, true, t), PassThrough);
        ctrl(s, false, t + hold)
    }

    #[test]
    fn double_solo_tap_within_the_gap_toggles_and_never_swallows() {
        let mut s = DoubleCtrlState::idle();
        assert_eq!(tap(&mut s, 0, 80), PassThrough, "first tap");
        assert_eq!(s.last_solo_up_at, Some(80));
        assert_eq!(tap(&mut s, 300, 60), PassThroughAndToggleDrawer, "second tap 280 ms later");
        assert!(!PassThroughAndToggleDrawer.swallows() && !PassThrough.swallows());
        assert_eq!(s, DoubleCtrlState::idle(), "reset after a trigger");
        // A third tap starts a new pair instead of toggling again.
        assert_eq!(tap(&mut s, 450, 50), PassThrough);
        assert_eq!(tap(&mut s, 600, 50), PassThroughAndToggleDrawer);
        // Exactly at the gap limit still counts.
        let mut s = DoubleCtrlState::idle();
        tap(&mut s, 0, 50);
        assert_eq!(tap(&mut s, 50 + MAX_DOUBLE_GAP_MS - 40, 40), PassThroughAndToggleDrawer);
    }

    #[test]
    fn slow_or_long_taps_do_not_trigger() {
        let mut s = DoubleCtrlState::idle();
        tap(&mut s, 0, 80);
        assert_eq!(tap(&mut s, 500, 80), PassThrough, "second release 500 ms after the first (> 420)");
        assert_eq!(tap(&mut s, 700, 80), PassThroughAndToggleDrawer, "…but it became the first of a new pair");
        let mut s = DoubleCtrlState::idle();
        assert_eq!(tap(&mut s, 0, MAX_TAP_HOLD_MS + 1), PassThrough, "long hold");
        assert_eq!(s.last_solo_up_at, None);
        assert_eq!(tap(&mut s, 400, 60), PassThrough, "the long hold never counts as the first tap");
        tap(&mut s, 0, 50);
        assert_eq!(tap(&mut s, 200, 400), PassThrough, "second press held too long");
    }

    #[test]
    fn ctrl_chords_and_ctrl_click_are_dirty() {
        // Ctrl+C then a quick tap: no trigger.
        let mut s = DoubleCtrlState::idle();
        ctrl(&mut s, true, 0);
        assert_eq!(s.on_key(C, true, 0, 30, true, false), PassThrough);
        assert_eq!(s.on_key(C, false, 0, 60, true, false), PassThrough);
        assert_eq!(ctrl(&mut s, false, 90), PassThrough);
        assert_eq!(s.last_solo_up_at, None, "Ctrl+C is not a solo tap");
        assert_eq!(tap(&mut s, 200, 50), PassThrough);
        // Tap, Ctrl+V, tap: the chord breaks the pair.
        let mut s = DoubleCtrlState::idle();
        tap(&mut s, 0, 50);
        ctrl(&mut s, true, 100);
        s.on_key(V, true, 0, 120, true, false);
        assert_eq!(ctrl(&mut s, false, 150), PassThrough);
        // Ctrl+Click.
        let mut s = DoubleCtrlState::idle();
        tap(&mut s, 0, 50);
        ctrl(&mut s, true, 100);
        s.on_pointer_activity();
        assert_eq!(ctrl(&mut s, false, 150), PassThrough, "Ctrl+Click");
        // Typing or clicking between two taps breaks the pair too.
        let mut s = DoubleCtrlState::idle();
        tap(&mut s, 0, 50);
        s.on_key(0x41, true, 0, 80, true, false);
        assert_eq!(tap(&mut s, 150, 50), PassThrough, "a key between the taps");
        let mut s = DoubleCtrlState::idle();
        tap(&mut s, 0, 50);
        s.on_pointer_activity();
        assert_eq!(tap(&mut s, 150, 50), PassThrough, "a click between the taps");
        // Right Ctrl while Left Ctrl is held is another key.
        let mut s = DoubleCtrlState::idle();
        tap(&mut s, 0, 50);
        ctrl(&mut s, true, 100);
        s.on_key(0xA3, true, 0, 110, true, false);
        assert_eq!(ctrl(&mut s, false, 140), PassThrough);
    }

    #[test]
    fn auto_repeat_keeps_the_first_down_and_tags_are_ignored() {
        let mut s = DoubleCtrlState::idle();
        ctrl(&mut s, true, 0);
        for t in [200, 230, 260, 290, 320, 350, 380] {
            assert_eq!(ctrl(&mut s, true, t), PassThrough, "repeat");
        }
        assert_eq!(s.down_at, Some(0));
        assert_eq!(ctrl(&mut s, false, 400), PassThrough, "held 400 ms through repeats: not a tap");
        // Our own tagged input never changes the state.
        let mut s = DoubleCtrlState::idle();
        tap(&mut s, 0, 50);
        let before = s;
        for (vk, down) in [(VK_LCONTROL, true), (C, true), (C, false), (VK_LCONTROL, false)] {
            assert_eq!(s.on_key(vk, down, FLUENT_INJECT_TAG, 100, true, false), PassThrough);
        }
        assert_eq!(s, before);
        assert_eq!(tap(&mut s, 200, 50), PassThroughAndToggleDrawer);
        // An up without a down (hook installed mid-press) is ignored.
        let mut s = DoubleCtrlState::idle();
        assert_eq!(ctrl(&mut s, false, 10), PassThrough);
        assert_eq!(s, DoubleCtrlState::idle());
        // Tick-count wrap-around.
        let mut s = DoubleCtrlState::idle();
        tap(&mut s, u32::MAX - 100, 50);
        assert_eq!(tap(&mut s, 100, 50), PassThroughAndToggleDrawer);
    }

    #[test]
    fn disabled_or_fullscreen_never_triggers() {
        for (enabled, fullscreen) in [(false, false), (true, true)] {
            let mut s = DoubleCtrlState::idle();
            for t in [0, 150] {
                assert_eq!(s.on_key(VK_LCONTROL, true, 0, t, enabled, fullscreen), PassThrough);
                assert_eq!(s.on_key(VK_LCONTROL, false, 0, t + 50, enabled, fullscreen), PassThrough);
            }
            assert_eq!(s.last_solo_up_at, None);
        }
    }

    #[test]
    fn left_ctrl_and_win_keys_always_pass_through() {
        let mut s = DoubleCtrlState::idle();
        for t in 0..40u32 {
            for vk in [VK_LCONTROL, VK_LWIN, VK_RWIN, VK_F24] {
                for down in [true, false] {
                    assert!(!s.on_key(vk, down, 0, t * 60, true, false).swallows());
                }
            }
        }
    }

    // ---- Spacebar QuickLook ----

    fn space(g: &mut SpaceGuard, down: bool, t: u32, open: bool, safe: bool) -> HookAction {
        g.on_space(down, t, true, false, false, open, || safe)
    }

    #[test]
    fn space_in_a_safe_item_view_is_swallowed_with_its_repeats_and_up() {
        let mut g = SpaceGuard::idle();
        assert_eq!(space(&mut g, true, 0, false, true), SwallowAndToggleQuickLook);
        assert_eq!(space(&mut g, true, 500, false, true), Swallow, "auto-repeat");
        assert_eq!(space(&mut g, false, 600, false, true), Swallow, "matching key-up");
        assert_eq!(g, SpaceGuard { down: false, swallowed: false, last_char_at: None });
        // Open QuickLook: Space closes it (focus is then our own overlay).
        assert_eq!(space(&mut g, true, 900, true, false), SwallowAndToggleQuickLook);
        assert_eq!(space(&mut g, false, 950, true, false), Swallow);
    }

    #[test]
    fn space_passes_in_unsafe_focus_with_modifiers_repeat_or_type_ahead() {
        let mut g = SpaceGuard::idle();
        assert_eq!(space(&mut g, true, 0, false, false), PassThrough, "edit / other app");
        assert_eq!(space(&mut g, true, 40, false, true), PassThrough, "a repeat of a passed press stays passed");
        assert_eq!(space(&mut g, false, 80, false, true), PassThrough);
        // Modifiers, disabled, fullscreen: the focus is never even queried.
        for (enabled, fullscreen, mods) in [(true, false, true), (false, false, false), (true, true, false)] {
            let mut g = SpaceGuard::idle();
            assert_eq!(g.on_space(true, 0, enabled, fullscreen, mods, true, || panic!("not queried")), PassThrough);
            assert_eq!(g.on_space(false, 30, enabled, fullscreen, mods, true, || panic!("not queried")), PassThrough);
        }
        // Explorer type-ahead: "my file".
        let mut g = SpaceGuard::idle();
        g.on_other_key(0x4D, true, 0);
        g.on_other_key(0x59, true, 120);
        assert_eq!(g.on_space(true, 250, true, false, false, false, || panic!("type-ahead")), PassThrough);
        g.on_space(false, 300, true, false, false, false, || true);
        assert_eq!(space(&mut g, true, 1200, false, true), PassThrough, "within 1 s of the last typed space");
        space(&mut g, false, 1250, false, true);
        assert_eq!(space(&mut g, true, 2400, false, true), SwallowAndToggleQuickLook, "type-ahead over");
        // Navigation keys are not type-ahead.
        let mut g = SpaceGuard::idle();
        g.on_other_key(0x28, true, 0);
        g.on_other_key(VK_LCONTROL, true, 0);
        assert_eq!(space(&mut g, true, 100, false, true), SwallowAndToggleQuickLook);
    }

    #[test]
    fn quicklook_focus_allow_list() {
        let dv = "SHELLDLL_DefView";
        assert!(is_quicklook_focus_safe("CabinetWClass", "DirectUIHWND", dv), "Explorer file list");
        assert!(is_quicklook_focus_safe("Progman", "SysListView32", dv), "desktop icons");
        assert!(is_quicklook_focus_safe("WorkerW", "SysListView32", dv), "desktop icons (WorkerW)");
        assert!(is_quicklook_focus_safe("CabinetWClass", dv, "DUIViewWndClassName"), "the view itself");
        for (fg, focus, parent) in [
            ("CabinetWClass", "Edit", "DirectUIHWND"),
            ("CabinetWClass", "RichEdit20W", dv),
            ("CabinetWClass", "RICHEDIT50W", dv),
            ("CabinetWClass", "Windows.UI.Input.InputSite.WindowClass", "Windows.UI.Composition.DesktopWindowContentBridge"),
            ("CabinetWClass", "ComboBox", "ComboBoxEx32"),
            ("CabinetWClass", "SearchEditBoxWrapperClass", "DirectUIHWND"),
            ("CabinetWClass", "SysTreeView32", "NamespaceTreeControl"),
            ("CabinetWClass", "DirectUIHWND", "CtrlNotifySink"),
            ("Progman", "Edit", "SysListView32"),
            ("Chrome_WidgetWin_1", "Chrome_RenderWidgetHostHWND", "Chrome_WidgetWin_1"),
            ("Chrome_WidgetWin_1", "DirectUIHWND", dv),
            ("CASCADIA_HOSTING_WINDOW_CLASS", "Windows.UI.Input.InputSite.WindowClass", ""),
            ("#32770", "DirectUIHWND", dv),
        ] {
            assert!(!is_quicklook_focus_safe(fg, focus, parent), "{fg} / {focus} / {parent}");
        }
        assert!(is_char_vk(0x41) && is_char_vk(0x35) && is_char_vk(0xBE) && !is_char_vk(VK_SPACE) && !is_char_vk(0x28) && !is_char_vk(VK_LCONTROL));
        assert!(hook_wanted(true, false) && hook_wanted(false, true) && !hook_wanted(false, false));
    }

    #[test]
    fn v4_1_win_n_is_one_tagged_chord() {
        let seq = win_n_inputs();
        // SAFETY: reading the keyboard arm of INPUTs we just built.
        let ki = |i: &INPUT| unsafe { (i.Anonymous.ki.wVk.0, i.Anonymous.ki.wScan, i.Anonymous.ki.dwFlags.0, i.Anonymous.ki.dwExtraInfo) };
        let (up, ext, tag) = (KEYEVENTF_KEYUP.0, KEYEVENTF_EXTENDEDKEY.0, FLUENT_INJECT_TAG);
        assert_eq!(seq.iter().map(ki).collect::<Vec<_>>(), vec![(0x5B, 0x5B, ext, tag), (0x4E, 0x31, 0, tag), (0x4E, 0x31, up, tag), (0x5B, 0x5B, up | ext, tag)]);
    }
}
