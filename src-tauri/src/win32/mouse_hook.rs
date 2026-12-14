//! The single process-wide `WH_MOUSE_LL` hook (shell thread): scoped
//! right-click → `context-overlay` Smart Capsule.
//!
//! Arms only when `WindowFromPoint` is the desktop surface or File Explorer's
//! file pane (`DirectUIHWND` / `SysListView32` directly inside
//! `SHELLDLL_DefView` of a `CabinetWClass`). **Paired swallow:** an armed press
//! swallows *both* `WM_RBUTTONDOWN` and its `WM_RBUTTONUP`, so Explorer never
//! sees an unpaired down (which left `DirectUIHWND` holding right-button
//! capture → a zombie right-drag). The clicked item is resolved off-hook
//! (`explorer_ctx`, MSAA). The menu opens for a short (`< 6 px`) click;
//! `Shift + Right-Click` / `Shift + Right-Drag`, fullscreen apps, the tray's
//! "Pause Right-Click Menu" and every other app pass both messages through
//! untouched. A left/right press outside the open overlay dismisses it.
//!
//! v4.2-Step 1: left presses inside an Explorer file pane are paired into
//! double-clicks ([`DoubleClickTracker`]) for "double-click blank space → up
//! one level" (`explorer_ergonomics`). They are only observed, never swallowed.
//!
//! Hook discipline (`< 0.2 ms`): atomics, `WindowFromPoint` / `GetAncestor` /
//! `GetParent` / `GetClassNameW` (no cross-process messages, no COM) and a
//! non-blocking `try_send` on a bounded channel. It never blocks; a full channel
//! simply lets the event through.

use crate::win32::raii::{ComApartment, OwnedWindowsHook};
use crate::win32::util::{class_name, hwnd_raw};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU8, Ordering};
use crate::win32::explorer_ergonomics::DoubleClickTracker;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::COINIT_MULTITHREADED;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetDoubleClickTime, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetAncestor, GetParent, GetSystemMetrics, SetWindowsHookExW, WindowFromPoint, GA_ROOT, HC_ACTION, MSLLHOOKSTRUCT, SM_CXDOUBLECLK, SM_CYDOUBLECLK, WH_MOUSE_LL, WM_LBUTTONDOWN,
    WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN,
};

/// A right-button press that moved this far (either axis) is a right-drag.
pub const RDRAG_PX: i32 = 6;
const CHANNEL_CAP: usize = 16;

/// Armed right press: [`RClickTarget`] as u8 (0 = none), position and hit window.
static ARMED: AtomicU8 = AtomicU8::new(0);
/// We swallowed the current `WM_RBUTTONDOWN`: its `WM_RBUTTONUP` is swallowed
/// too, whatever happens in between (never an unpaired message to the target).
static DOWN_SWALLOWED: AtomicBool = AtomicBool::new(false);
static DOWN_X: AtomicI32 = AtomicI32::new(0);
static DOWN_Y: AtomicI32 = AtomicI32::new(0);
static DOWN_HWND: AtomicIsize = AtomicIsize::new(0);
/// A fullscreen app is in front: every right-click passes through.
static SUPPRESSED: AtomicBool = AtomicBool::new(false);
/// Tray "Pause Right-Click Menu" / `context_menu.enabled = false`.
static PAUSED: AtomicBool = AtomicBool::new(false);
static INTERCEPT_EXPLORER: AtomicBool = AtomicBool::new(true);
/// v4.2: `explorerDoubleClickUp` (Settings → File Explorer).
static DOUBLE_CLICK_UP: AtomicBool = AtomicBool::new(true);
/// Hook thread only (`try_lock`, never contended).
static TRACKER: Mutex<DoubleClickTracker> = Mutex::new(DoubleClickTracker::new());
/// Tick until which right-clicks pass through (native-menu fallback). 0 = none.
static BYPASS_UNTIL: AtomicU32 = AtomicU32::new(0);
/// Open `context-overlay` rect (physical px) for outside-click dismissal.
static OVERLAY_OPEN: AtomicBool = AtomicBool::new(false);
static OV_L: AtomicI32 = AtomicI32::new(0);
static OV_T: AtomicI32 = AtomicI32::new(0);
static OV_R: AtomicI32 = AtomicI32::new(0);
static OV_B: AtomicI32 = AtomicI32::new(0);

/// `SyncSender` is `Sync`: the hook sends with `try_send` (never blocks).
static TX: OnceLock<SyncSender<HookEvent>> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RClickTarget {
    Desktop = 1,
    Explorer = 2,
}

impl RClickTarget {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Desktop),
            2 => Some(Self::Explorer),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum HookEvent {
    RightTap { x: i32, y: i32, hwnd: isize, target: RClickTarget },
    OutsidePress,
    /// v4.2: a first left press in an Explorer file pane (probed for blank space).
    ExplorerClick { x: i32, y: i32, hwnd: isize, tick: u32 },
    /// v4.2: the second press of a pair (`first_tick` = its first press).
    ExplorerDoubleClick { x: i32, y: i32, hwnd: isize, first_tick: u32 },
}

// ───────────────────────────── pure predicates ─────────────────────────────

/// Desktop surface classes a right-click may land on.
pub fn is_desktop_class(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW" | "SHELLDLL_DefView" | "SysListView32")
}

/// Which right-clicks FluentOS may take over, by window classes of the hit
/// window, its parent and its root. Everything else (browsers, IDEs, games,
/// Explorer's address bar / search / tabs / navigation tree) → `None`.
pub fn classify_rclick(class: &str, parent_class: &str, root_class: &str, intercept_explorer: bool) -> Option<RClickTarget> {
    if matches!(root_class, "Progman" | "WorkerW") && is_desktop_class(class) {
        return Some(RClickTarget::Desktop);
    }
    let file_pane = matches!(class, "DirectUIHWND" | "SysListView32") && parent_class == "SHELLDLL_DefView";
    (intercept_explorer && root_class == "CabinetWClass" && file_pane).then_some(RClickTarget::Explorer)
}

/// May a right press be intercepted at all? (Shift = native menu, fullscreen =
/// games, fallback bypass, or the menu paused from the tray.)
pub fn rclick_allowed(shift_down: bool, suppressed: bool, bypassed: bool, paused: bool) -> bool {
    !shift_down && !suppressed && !bypassed && !paused
}

/// Swallow this `WM_RBUTTONDOWN`? Exactly when it arms (a Desktop / Explorer
/// target and the gate is open). Its `WM_RBUTTONUP` is then swallowed too.
pub fn should_swallow_rbutton_down(target: Option<RClickTarget>, shift_down: bool, suppressed: bool, bypassed: bool, paused: bool) -> bool {
    target.is_some() && rclick_allowed(shift_down, suppressed, bypassed, paused)
}

/// Swallow this `WM_RBUTTONUP`? Exactly when its `WM_RBUTTONDOWN` was swallowed
/// (paired: a target never sees one half of a click).
pub fn should_swallow_rbutton_up(down_swallowed: bool) -> bool {
    down_swallowed
}

/// Does this release open the Smart Capsule? Only an armed, short (`< RDRAG_PX`) click.
pub fn opens_on_release(armed: bool, down: (i32, i32), up: (i32, i32), shift_down: bool, suppressed: bool) -> bool {
    armed && rclick_allowed(shift_down, suppressed, false, false) && (up.0 - down.0).abs() < RDRAG_PX && (up.1 - down.1).abs() < RDRAG_PX
}

fn disarm() {
    ARMED.store(0, Ordering::Relaxed);
}

/// Wrap-safe "now is before `until`" (`GetTickCount` ms).
pub fn tick_before(now: u32, until: u32) -> bool {
    until != 0 && (until.wrapping_sub(now) as i32) > 0
}

// ───────────────────────────── control surface ─────────────────────────────

/// Shell thread: a fullscreen app came to the foreground / left it.
pub fn set_suppressed(on: bool) {
    SUPPRESSED.store(on, Ordering::Relaxed);
    if on {
        disarm();
    }
}

/// Tray "Pause Right-Click Menu" (also `context_menu.enabled = false`).
pub fn set_paused(on: bool) {
    PAUSED.store(on, Ordering::Relaxed);
    if on {
        disarm();
    }
}

pub fn is_paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
}

pub fn set_intercept_explorer(on: bool) {
    INTERCEPT_EXPLORER.store(on, Ordering::Relaxed);
}

/// v4.2: double-click blank Explorer space → up one level.
pub fn set_double_click_up(on: bool) {
    DOUBLE_CLICK_UP.store(on, Ordering::Relaxed);
}

/// Pure: may this left press take part in a "double-click up" pair?
pub fn double_click_eligible(enabled: bool, target: Option<RClickTarget>, modifiers: bool, suppressed: bool, paused: bool, overlay_open: bool) -> bool {
    enabled && target == Some(RClickTarget::Explorer) && !modifiers && !suppressed && !paused && !overlay_open
}

/// Lets right-clicks through for `ms` (synthetic native-menu click).
pub fn bypass_for(ms: u32) {
    // SAFETY: trivial query.
    let now = unsafe { GetTickCount() };
    BYPASS_UNTIL.store(now.wrapping_add(ms).max(1), Ordering::Relaxed);
    ARMED.store(0, Ordering::Relaxed);
}

/// `context-overlay` shown at `rect` (physical) / hidden (`None`).
pub fn set_overlay_rect(rect: Option<windows::Win32::Foundation::RECT>) {
    if let Some(r) = rect {
        OV_L.store(r.left, Ordering::Relaxed);
        OV_T.store(r.top, Ordering::Relaxed);
        OV_R.store(r.right, Ordering::Relaxed);
        OV_B.store(r.bottom, Ordering::Relaxed);
    }
    OVERLAY_OPEN.store(rect.is_some(), Ordering::Release);
}

// ───────────────────────────── the hook ─────────────────────────────

fn send(ev: HookEvent) -> bool {
    TX.get().is_some_and(|tx| tx.try_send(ev).is_ok())
}

fn inside_overlay(pt: POINT) -> bool {
    OVERLAY_OPEN.load(Ordering::Acquire)
        && pt.x >= OV_L.load(Ordering::Relaxed)
        && pt.x < OV_R.load(Ordering::Relaxed)
        && pt.y >= OV_T.load(Ordering::Relaxed)
        && pt.y < OV_B.load(Ordering::Relaxed)
}

fn check_outside(pt: POINT) {
    if OVERLAY_OPEN.load(Ordering::Acquire) && !inside_overlay(pt) {
        OVERLAY_OPEN.store(false, Ordering::Release);
        send(HookEvent::OutsidePress);
    }
}

fn shift_down() -> bool {
    // SAFETY: trivial async key-state read.
    unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0 }
}

fn modifiers_down() -> bool {
    // SAFETY: plain key-state reads.
    unsafe { [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|k| GetAsyncKeyState(i32::from(k.0)) < 0) }
}

/// v4.2: pair left presses in Explorer's file pane (observe only).
fn on_left_down(m: &MSLLHOOKSTRUCT, overlay_was_open: bool) {
    let Ok(mut tracker) = TRACKER.try_lock() else { return };
    let enabled = DOUBLE_CLICK_UP.load(Ordering::Relaxed);
    if !enabled {
        tracker.reset();
        return;
    }
    let hit = hit_target(m, true);
    if !double_click_eligible(enabled, hit.map(|(_, t)| t), modifiers_down(), SUPPRESSED.load(Ordering::Relaxed), PAUSED.load(Ordering::Relaxed), overlay_was_open) {
        tracker.reset();
        return;
    }
    let Some((hwnd, _)) = hit else { return };
    // SAFETY: plain system-metric reads.
    let (ms, cx, cy) = unsafe { (GetDoubleClickTime(), GetSystemMetrics(SM_CXDOUBLECLK), GetSystemMetrics(SM_CYDOUBLECLK)) };
    let (x, y) = (m.pt.x, m.pt.y);
    match tracker.on_down(hwnd, x, y, m.time, ms, cx, cy) {
        Some(first_tick) => send(HookEvent::ExplorerDoubleClick { x, y, hwnd, first_tick }),
        None => send(HookEvent::ExplorerClick { x, y, hwnd, tick: m.time }),
    };
}

/// Hit-test classification of a right press (no messages sent to the target).
fn rclick_target(m: &MSLLHOOKSTRUCT) -> Option<(isize, RClickTarget)> {
    hit_target(m, INTERCEPT_EXPLORER.load(Ordering::Relaxed))
}

fn hit_target(m: &MSLLHOOKSTRUCT, intercept_explorer: bool) -> Option<(isize, RClickTarget)> {
    // SAFETY: hit-test / class queries — no messages are sent to the target.
    let (hwnd, parent, root) = unsafe {
        let h = WindowFromPoint(m.pt);
        if h.0.is_null() {
            return None;
        }
        (h, GetParent(h).unwrap_or_default(), GetAncestor(h, GA_ROOT))
    };
    let parent_class = if parent.0.is_null() { String::new() } else { class_name(parent) };
    classify_rclick(&class_name(hwnd), &parent_class, &class_name(root), intercept_explorer).map(|t| (hwnd_raw(hwnd), t))
}

/// `true` = swallow (paired with the release).
fn on_right_down(m: &MSLLHOOKSTRUCT) -> bool {
    disarm();
    DOWN_SWALLOWED.store(false, Ordering::Relaxed);
    let bypassed = tick_before(m.time, BYPASS_UNTIL.load(Ordering::Relaxed));
    let (shift, suppressed, paused) = (shift_down(), SUPPRESSED.load(Ordering::Relaxed), PAUSED.load(Ordering::Relaxed));
    if !rclick_allowed(shift, suppressed, bypassed, paused) {
        return false; // both halves pass through natively
    }
    let hit = rclick_target(m);
    if !should_swallow_rbutton_down(hit.map(|(_, t)| t), shift, suppressed, bypassed, paused) {
        return false;
    }
    let Some((hwnd, t)) = hit else { return false };
    DOWN_SWALLOWED.store(true, Ordering::Relaxed);
    DOWN_X.store(m.pt.x, Ordering::Relaxed);
    DOWN_Y.store(m.pt.y, Ordering::Relaxed);
    DOWN_HWND.store(hwnd, Ordering::Relaxed);
    ARMED.store(t as u8, Ordering::Relaxed);
    true
}

/// `true` = swallow.
fn on_right_up(m: &MSLLHOOKSTRUCT) -> bool {
    let swallow = should_swallow_rbutton_up(DOWN_SWALLOWED.swap(false, Ordering::Relaxed));
    if let Some(target) = RClickTarget::from_u8(ARMED.swap(0, Ordering::Relaxed)) {
        let down = (DOWN_X.load(Ordering::Relaxed), DOWN_Y.load(Ordering::Relaxed));
        if opens_on_release(true, down, (m.pt.x, m.pt.y), shift_down(), SUPPRESSED.load(Ordering::Relaxed)) {
            send(HookEvent::RightTap { x: m.pt.x, y: m.pt.y, hwnd: DOWN_HWND.load(Ordering::Relaxed), target });
        }
    }
    // A swallowed press that moved (right-drag) or was disarmed meanwhile
    // simply ends: still swallowed, so the target never sees half a click.
    swallow
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: for WH_MOUSE_LL, lParam points to a valid MSLLHOOKSTRUCT during the call.
        let m = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        // v4.2-Step 2: Ctrl+Click / Ctrl+Wheel is a chord, never a solo Left-Ctrl tap.
        if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL) {
            crate::win32::kbd_hook::notify_pointer_activity();
        }
        match msg {
            WM_LBUTTONDOWN => {
                let overlay_was_open = OVERLAY_OPEN.load(Ordering::Acquire);
                check_outside(m.pt);
                // A left press abandons any pending right-click.
                disarm();
                on_left_down(m, overlay_was_open);
            }
            WM_RBUTTONDOWN => {
                check_outside(m.pt);
                if on_right_down(m) {
                    return LRESULT(1);
                }
            }
            WM_RBUTTONUP if on_right_up(m) => return LRESULT(1),
            _ => {}
        }
    }
    // SAFETY: every other event is passed on untouched.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Installs the hook on the calling (shell) thread and starts the dispatcher.
/// The returned guard unhooks on drop (same thread).
pub fn install() -> Option<OwnedWindowsHook> {
    if TX.get().is_none() {
        let (tx, rx) = sync_channel::<HookEvent>(CHANNEL_CAP);
        let _ = TX.set(tx);
        let spawned = std::thread::Builder::new().name("fluent-mouse".into()).spawn(move || {
            let _com = ComApartment::init(COINIT_MULTITHREADED).ok();
            while let Ok(ev) = rx.recv() {
                match ev {
                    HookEvent::RightTap { x, y, hwnd, target } => crate::win32::context_overlay::on_hook_rclick(x, y, hwnd, target),
                    HookEvent::OutsidePress => crate::win32::context_overlay::on_outside_press(),
                    HookEvent::ExplorerClick { x, y, hwnd, tick } => crate::win32::explorer_ergonomics::on_click(x, y, hwnd, tick),
                    HookEvent::ExplorerDoubleClick { x, y, hwnd, first_tick } => crate::win32::explorer_ergonomics::on_double_click(x, y, hwnd, first_tick),
                }
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("mouse hook dispatcher thread failed: {e}");
            return None;
        }
    }
    // SAFETY: global low-level hook bound to this module; removed by the guard.
    let hook = unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), Some(hinst.into()), 0)
    };
    match hook.ok().and_then(OwnedWindowsHook::new) {
        Some(h) => {
            tracing::info!(
                "WH_MOUSE_LL hook installed: scoped right-click (desktop, Explorer file pane = {}; paired down+up swallow; Shift / fullscreen / paused = {} pass through); Explorer double-click up = {}",
                INTERCEPT_EXPLORER.load(Ordering::Relaxed),
                PAUSED.load(Ordering::Relaxed),
                DOUBLE_CLICK_UP.load(Ordering::Relaxed)
            );
            Some(h)
        }
        None => {
            tracing::warn!("WH_MOUSE_LL hook unavailable; smart right-click disabled");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_wallpaper_stays_a_desktop_target_with_icons_hidden() {
        // SysListView32 is SW_HIDE: the click lands on SHELLDLL_DefView, or on the
        // WorkerW / Progman behind it — all still open the desktop capsule.
        use RClickTarget::Desktop;
        for intercept_explorer in [true, false] {
            assert_eq!(classify_rclick("SHELLDLL_DefView", "Progman", "Progman", intercept_explorer), Some(Desktop));
            assert_eq!(classify_rclick("SHELLDLL_DefView", "WorkerW", "WorkerW", intercept_explorer), Some(Desktop));
            assert_eq!(classify_rclick("Progman", "", "Progman", intercept_explorer), Some(Desktop));
            assert_eq!(classify_rclick("WorkerW", "", "WorkerW", intercept_explorer), Some(Desktop));
        }
        // A hidden-icon desktop never widens the scope to other windows.
        assert_eq!(classify_rclick("SHELLDLL_DefView", "CabinetWClass", "CabinetWClass", false), None);
    }

    #[test]
    fn rclick_scope_desktop_and_explorer_file_pane_only() {
        use RClickTarget::*;
        assert_eq!(classify_rclick("SHELLDLL_DefView", "Progman", "Progman", true), Some(Desktop));
        assert_eq!(classify_rclick("SysListView32", "SHELLDLL_DefView", "Progman", true), Some(Desktop));
        assert_eq!(classify_rclick("WorkerW", "", "WorkerW", false), Some(Desktop), "desktop ignores the Explorer toggle");
        // Explorer: only the item view directly inside SHELLDLL_DefView.
        assert_eq!(classify_rclick("DirectUIHWND", "SHELLDLL_DefView", "CabinetWClass", true), Some(Explorer));
        assert_eq!(classify_rclick("SysListView32", "SHELLDLL_DefView", "CabinetWClass", true), Some(Explorer));
        assert_eq!(classify_rclick("DirectUIHWND", "SHELLDLL_DefView", "CabinetWClass", false), None, "interception disabled");
        for (c, p) in [
            ("SysTreeView32", "NamespaceTreeControl"),          // navigation pane
            ("DirectUIHWND", "DUIViewWndClassName"),            // outer frame (details pane, status bar)
            ("Microsoft.UI.Content.DesktopChildSiteBridge", "CabinetWClass"), // XAML address bar / tabs / search
            ("Edit", "SearchEditBoxWrapperClass"),
            ("ToolbarWindow32", "Breadcrumb Parent"),
            ("SysHeader32", "DirectUIHWND"),                    // details-view column header
        ] {
            assert_eq!(classify_rclick(c, p, "CabinetWClass", true), None, "{c} in {p}");
        }
        // Other apps are never touched.
        assert_eq!(classify_rclick("Chrome_RenderWidgetHostHWND", "Chrome_WidgetWin_1", "Chrome_WidgetWin_1", true), None, "Chrome / VS Code");
        assert_eq!(classify_rclick("DirectUIHWND", "SHELLDLL_DefView", "#32770", true), None, "file dialogs keep their menu");
        assert_eq!(classify_rclick("UnityWndClass", "", "UnityWndClass", true), None);
    }

    #[test]
    fn rclick_gates_shift_fullscreen_pause_and_bypass() {
        assert!(rclick_allowed(false, false, false, false));
        assert!(!rclick_allowed(true, false, false, false), "Shift + Right-Click = native menu");
        assert!(!rclick_allowed(false, true, false, false), "FullscreenSuppressed");
        assert!(!rclick_allowed(false, false, true, false), "native-menu fallback bypass");
        assert!(!rclick_allowed(false, false, false, true), "paused from the tray");
        let d = (100, 100);
        assert!(opens_on_release(true, d, (105, 95), false, false), "5px jitter is still a click");
        assert!(!opens_on_release(true, d, (106, 100), false, false), "6px = right-drag");
        assert!(!opens_on_release(true, d, (100, 94), false, false), "6px up = right-drag");
        assert!(!opens_on_release(true, d, (101, 101), true, false), "Shift held on release");
        assert!(!opens_on_release(true, d, (101, 101), false, true), "fullscreen started meanwhile");
        assert!(!opens_on_release(false, d, d, false, false), "not armed (other app)");
        // Negative virtual-screen coordinates (monitor left of the primary).
        assert!(opens_on_release(true, (-1500, -20), (-1497, -22), false, false));
    }

    /// P4-Hotfix 2: down and up are swallowed as a pair (no zombie right-drag in Explorer).
    #[test]
    fn rbutton_down_and_up_are_swallowed_as_a_pair() {
        use RClickTarget::*;
        for t in [Desktop, Explorer] {
            let down = should_swallow_rbutton_down(Some(t), false, false, false, false);
            assert!(down, "{t:?}: down swallowed");
            assert!(should_swallow_rbutton_up(down), "{t:?}: its up swallowed too");
        }
        // Everything that passes the down through passes the up through as well.
        for (shift, full, bypass, ole, why) in [
            (true, false, false, false, "Shift + Right-Click / Right-Drag = native"),
            (false, true, false, false, "FullscreenSuppressed"),
            (false, false, true, false, "native-menu fallback bypass"),
            (false, false, false, true, "paused from the tray"),
        ] {
            for t in [Desktop, Explorer] {
                let down = should_swallow_rbutton_down(Some(t), shift, full, bypass, ole);
                assert!(!down, "{why}: down passes ({t:?})");
                assert!(!should_swallow_rbutton_up(down), "{why}: up passes ({t:?})");
            }
        }
        // Normal apps (no target): both halves untouched.
        let down = should_swallow_rbutton_down(None, false, false, false, false);
        assert!(!down && !should_swallow_rbutton_up(down));
    }

    #[test]
    fn v4_2_double_click_up_gates() {
        use RClickTarget::*;
        assert!(double_click_eligible(true, Some(Explorer), false, false, false, false));
        assert!(!double_click_eligible(false, Some(Explorer), false, false, false, false), "setting off");
        assert!(!double_click_eligible(true, Some(Desktop), false, false, false, false), "desktop: never navigates");
        assert!(!double_click_eligible(true, None, false, false, false, false), "nav pane / address bar / other apps");
        assert!(!double_click_eligible(true, Some(Explorer), true, false, false, false), "Ctrl / Shift / Alt / Win held");
        assert!(!double_click_eligible(true, Some(Explorer), false, true, false, false), "fullscreen");
        assert!(!double_click_eligible(true, Some(Explorer), false, false, true, false), "paused");
        assert!(!double_click_eligible(true, Some(Explorer), false, false, false, true), "this press closes the overlay");
        // Explorer's file pane classifies even with right-click interception off.
        assert_eq!(classify_rclick("DirectUIHWND", "SHELLDLL_DefView", "CabinetWClass", true), Some(Explorer));
        assert_eq!(classify_rclick("Edit", "DirectUIHWND", "CabinetWClass", true), None, "inline rename box");
    }

    #[test]
    fn suppress_and_pause_disarm() {
        ARMED.store(RClickTarget::Explorer as u8, Ordering::Relaxed);
        set_suppressed(true);
        assert_eq!(RClickTarget::from_u8(ARMED.load(Ordering::Relaxed)), None);
        set_suppressed(false);
        ARMED.store(RClickTarget::Desktop as u8, Ordering::Relaxed);
        set_paused(true);
        assert!(is_paused());
        assert_eq!(RClickTarget::from_u8(ARMED.load(Ordering::Relaxed)), None);
        set_paused(false);
        assert_eq!(RClickTarget::from_u8(3), None, "no global radial target any more");
    }

    #[test]
    fn bypass_window_is_wrap_safe() {
        assert!(tick_before(1_000, 1_500));
        assert!(!tick_before(1_500, 1_500));
        assert!(!tick_before(2_000, 1_500));
        assert!(!tick_before(1_000, 0), "no bypass armed");
        assert!(tick_before(u32::MAX - 10, 200), "GetTickCount wrap");
    }

    #[test]
    fn desktop_surface_classes() {
        for c in ["Progman", "WorkerW", "SHELLDLL_DefView", "SysListView32"] {
            assert!(is_desktop_class(c));
        }
        for c in ["Chrome_WidgetWin_1", "Tauri Window", "Shell_TrayWnd", "FluentOSAcrylicBackdrop", ""] {
            assert!(!is_desktop_class(c), "{c}");
        }
    }
}
