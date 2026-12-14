//! `app-drawer`: the edge-categorized app launcher window.
//!
//! * **Edge strip** — a 4px (logical) `WS_EX_TOPMOST | TOOLWINDOW | NOACTIVATE
//!   | LAYERED` (alpha 1/255) window over the middle 80 % of the configured
//!   Left / Right / Top edge of the *outermost* monitor on that side, owned by
//!   the `fluent-shell` pump. OS hover tracking (`TrackMouseEvent(TME_HOVER,
//!   120 ms)`) opens the drawer — zero polling. Hidden while a fullscreen app
//!   is in front.
//! * **Drag-reveal** — an OLE drop target on the strip (`edge_drop`) opens the
//!   drawer *without activation* (`Trigger::Drag`) when Explorer drags files to
//!   the edge; blur-dismiss is held off until the drop lands (then the drawer
//!   is activated) or a 700 ms grace timer after the drag leaves both windows.
//! * **Hotkey** — Alt+Space (fallback Ctrl+Alt+Space) on the shell thread toggles it.
//! * **Open** — one `EnumWindows` snapshot (STA) marks running apps, the
//!   payload is emitted, React reports ready (≤ 250 ms fallback), then the main
//!   UI thread positions the window + `drawer-backdrop`, syncs the WebView2
//!   rasterization scale, sets memory NORMAL, shows and focuses.
//! * **Dismiss** (launch, blur unless pinned open, Esc, a fullscreen app):
//!   `ShowWindowAsync(SW_HIDE)` on both windows + memory LOW.

use crate::win32::taskbar_full::TaskbarEdge;
use crate::drawer_config::{DrawerConfig, DrawerEdge, ResourceKind, ALL_ID, CUSTOM_TOOL_PREFIX, PINNED_ID, SYS_TOOLS_ID};
use crate::state::{self, lock};
use crate::win32::app_catalog::{self, AppKind, CatalogApp};
use crate::win32::icons::{self, IconRequest};
use crate::win32::monitor::{self, MonitorInfo};
use crate::win32::util::{hwnd_from, hwnd_raw, WideString};
use crate::win32::{acrylic, resources, running_windows, shell_ops, webview_util};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, KillTimer, PostMessageW, SetTimer, SW_SHOWNOACTIVATE, WM_TIMER};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::{WM_MOUSEHOVER, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId,
    IsIconic, IsWindow, LoadCursorW, RegisterClassExW, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    ShowWindowAsync, GWLP_USERDATA, GWL_EXSTYLE, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOW, WM_APP, WM_MOUSEMOVE, WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const DRAWER_LABEL: &str = "app-drawer";
pub const EVT_OPEN: &str = "drawer-open";
pub const EVT_CLOSED: &str = "drawer-closed";
pub const EVT_STATE: &str = "drawer-state";
pub const EVT_ICONS: &str = "drawer-icons";
pub const EVT_TOAST: &str = "drawer-toast";
pub const EVT_THUMBS: &str = "drawer-thumbs";
/// `bool`: an external drag is over the drawer card (drop-zone hint).
pub const EVT_DRAG_OVER: &str = "drawer-drag-over";
/// `{ folders, files, apps }` counts of a landed external drop (view auto-switch).
pub const EVT_DROPPED: &str = "drawer-dropped";
/// Shell-thread messages: re-place the strip / re-register the hotkey from config.
pub const WM_APP_STRIP: u32 = WM_APP + 0x61;
pub const WM_APP_HOTKEY: u32 = WM_APP + 0x62;
/// Strip-window message: (re-)arm the one-shot drag grace timer.
const WM_APP_DRAG_GRACE: u32 = WM_APP + 0x63;
const DRAG_GRACE_TIMER: usize = 0x4652;
const DRAG_GRACE_MS: u32 = 700;
/// After the drop lands, give Explorer's `DoDragDrop` a beat to return before activating.
const DROP_ACTIVATE_DELAY: Duration = Duration::from_millis(60);

const STRIP_LOGICAL: f64 = 4.0;
const STRIP_SPAN: f64 = 0.80;
const HOVER_MS: u32 = 120;
/// Equals the strip thickness: strip and drawer touch, no dead gap while dragging.
const EDGE_GAP: f64 = 4.0;
const SIDE_W: f64 = 540.0;
/// v3.2: gap between a taskbar-bar popup and the taskbar.
const TASKBAR_GAP: f64 = 8.0;
const SIDE_MAX_H: f64 = 640.0;
const SIDE_H_FRAC: f64 = 0.74;
const TOP_W: f64 = 680.0;
const TOP_MAX_H: f64 = 520.0;
const TOP_H_FRAC: f64 = 0.65;
const PRESENT_FALLBACK: Duration = Duration::from_millis(250);
/// A blur this soon after showing is the activation handshake, not the user leaving.
const BLUR_GRACE: Duration = Duration::from_millis(250);
/// A tray click / hotkey right after a blur-dismiss is the same gesture: stay closed.
const RETOGGLE_GUARD: Duration = Duration::from_millis(350);
const ICON_BATCH_DELAY: Duration = Duration::from_millis(80);

static APP: OnceLock<AppHandle> = OnceLock::new();
static DRAWER: AtomicIsize = AtomicIsize::new(0);
static BACKDROP: AtomicIsize = AtomicIsize::new(0);
static STRIP: AtomicIsize = AtomicIsize::new(0);
static OPEN: AtomicBool = AtomicBool::new(false);
static PINNED_OPEN: AtomicBool = AtomicBool::new(false);
/// A native dialog owned by the drawer is up: losing focus to it must not dismiss.
static MODAL: AtomicBool = AtomicBool::new(false);
static FULLSCREEN: AtomicBool = AtomicBool::new(false);
static TOKEN: AtomicU64 = AtomicU64::new(0);
static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static SHOWN_AT: Mutex<Option<Instant>> = Mutex::new(None);
static BLURRED_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Category the user is looking at (external drops land there).
static ACTIVE_CATEGORY: Mutex<String> = Mutex::new(String::new());
/// app id → topmost live window (from the last open snapshot).
static RUNNING: Mutex<Option<HashMap<String, isize>>> = Mutex::new(None);
static HOTKEY_LABEL: Mutex<Option<&'static str>> = Mutex::new(None);
static ICON_BATCH: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// v4.1-Polish 5: the first catalog scan already queued the icon warm-up.
static ICONS_WARMED: AtomicBool = AtomicBool::new(false);
/// The drawer was opened by an OLE drag that has not dropped yet: shown without
/// activation, blur-dismiss suppressed, the grace timer may dismiss it.
static DRAG_REVEAL: AtomicBool = AtomicBool::new(false);
/// An accepted `CF_HDROP` drag is over the edge strip.
static DRAG_HOVERING: AtomicBool = AtomicBool::new(false);
/// An external drag is over the drawer window itself (Tauri DragDrop Enter/Over).
static DRAWER_DRAG_OVER: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy)]
struct Session {
    token: u64,
    trigger: Trigger,
    rect: RECT,
    scale: f64,
    presented: bool,
    /// v3.2: opened from the taskbar bar: a refresh keeps the above-taskbar rect.
    from_taskbar: bool,
}

/// What opened the drawer (logs) and which view it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Edge,
    Hotkey,
    Tray,
    Settings,
    /// An Explorer / Desktop OLE drag reached the edge strip (shown without activation).
    Drag,
    /// Already open: re-position (edge changed) and refresh.
    Refresh,
    /// v3.2: the `[❖]` button of the taskbar bar (pops up above the taskbar).
    TaskbarBar,
}

// ───────────────────────────── geometry (pure) ─────────────────────────────

/// Monitor whose `edge` is the outermost of the virtual desktop (the cursor
/// stops there); ties prefer the primary monitor, then the top/left-most one.
pub fn outermost_monitor(monitors: &[MonitorInfo], edge: DrawerEdge) -> Option<MonitorInfo> {
    let key = |m: &MonitorInfo| match edge {
        DrawerEdge::Left => (m.rect.left, !m.primary, m.rect.top),
        DrawerEdge::Right => (-m.rect.right, !m.primary, m.rect.top),
        DrawerEdge::Top => (m.rect.top, !m.primary, m.rect.left),
    };
    monitors.iter().min_by_key(|m| key(m)).copied()
}

/// Physical strip rect: `STRIP_LOGICAL` thick, centred over `STRIP_SPAN` of the edge.
pub fn strip_rect(m: &MonitorInfo, edge: DrawerEdge) -> RECT {
    let r = m.rect;
    let thick = monitor::to_physical(STRIP_LOGICAL, m.scale).max(1);
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    match edge {
        DrawerEdge::Left | DrawerEdge::Right => {
            let span = (f64::from(h) * STRIP_SPAN).round() as i32;
            let top = r.top + (h - span) / 2;
            let left = if edge == DrawerEdge::Left { r.left } else { r.right - thick };
            RECT { left, top, right: left + thick, bottom: top + span }
        }
        DrawerEdge::Top => {
            let span = (f64::from(w) * STRIP_SPAN).round() as i32;
            let left = r.left + (w - span) / 2;
            RECT { left, top: r.top, right: left + span, bottom: r.top + thick }
        }
    }
}

/// Logical deadband kept between the drawer strip and a same-edge player pill.
pub const STRIP_PILL_DEADBAND: f64 = 16.0;

/// [`strip_rect`] carved around a same-edge player pill (`exclude`): the pill's
/// span along the edge is widened by a 16 px (logical) deadband and the strip
/// keeps the longer of the two remaining segments of its 80 % span — zero
/// overlap and ≥ 16 px separation for every offset, monitor and DPI. `None`
/// (player off / on another edge) or no overlap keeps the full span.
pub fn strip_rect_avoiding(m: &MonitorInfo, edge: DrawerEdge, exclude: Option<RECT>) -> RECT {
    let base = strip_rect(m, edge);
    let Some(pill) = exclude else { return base };
    let span = |r: &RECT| match edge {
        DrawerEdge::Left | DrawerEdge::Right => (r.top, r.bottom),
        DrawerEdge::Top => (r.left, r.right),
    };
    let (lo, hi) = span(&base);
    let (pl, ph) = span(&pill);
    let dead = monitor::to_physical(STRIP_PILL_DEADBAND, m.scale);
    let (el, eh) = (pl - dead, ph + dead);
    if eh <= lo || el >= hi {
        return base;
    }
    let before = (lo, el.max(lo));
    let after = (eh.min(hi), hi);
    let (a, b) = if before.1 - before.0 >= after.1 - after.0 { before } else { after };
    match edge {
        DrawerEdge::Left | DrawerEdge::Right => RECT { top: a, bottom: b, ..base },
        DrawerEdge::Top => RECT { left: a, right: b, ..base },
    }
}

/// Physical drawer rect inside the monitor's work area.
/// Left/Right: 540 × min(74 % work height, 640) logical, 4 px off the edge (the
/// strip's thickness), vertically centred. Top: 680 × min(65 %, 520), 4 px below the top, centred.
pub fn drawer_rect(m: &MonitorInfo, edge: DrawerEdge) -> RECT {
    let s = m.scale.max(0.5);
    let work = m.work;
    let (work_w, work_h) = (work.right - work.left, work.bottom - work.top);
    let (work_wl, work_hl) = (monitor::to_logical(work_w, s), monitor::to_logical(work_h, s));
    let gap = monitor::to_physical(EDGE_GAP, s);
    let (w_l, h_l) = match edge {
        DrawerEdge::Left | DrawerEdge::Right => (SIDE_W, (work_hl * SIDE_H_FRAC).min(SIDE_MAX_H)),
        DrawerEdge::Top => (TOP_W, (work_hl * TOP_H_FRAC).min(TOP_MAX_H)),
    };
    let w = monitor::to_physical(w_l.min(work_wl - 2.0 * EDGE_GAP).max(1.0), s);
    let h = monitor::to_physical(h_l.max(1.0), s);
    let (left, top) = match edge {
        DrawerEdge::Left => (work.left + gap, work.top + (work_h - h) / 2),
        DrawerEdge::Right => (work.right - gap - w, work.top + (work_h - h) / 2),
        DrawerEdge::Top => (work.left + (work_w - w) / 2, work.top + gap),
    };
    RECT { left, top, right: left + w, bottom: top + h }
}

/// v3.2 pure: the drawer popped up from the taskbar bar. `SIDE_W` ×
/// min(74 % work height, 640) logical, 8 px off the taskbar side of the work
/// area. Bottom / Top: left-aligned with `anchor`, clamped into the work area;
/// `centered` (v4-Step 2, the full taskbar's centre `[❖]`): centred on the
/// anchor, clamped to `[work.left + gap, work.right − gap − w]`.
/// Polish 1 Left / Right: vertically centred on the anchor, clamped to
/// `[work.top + gap, work.bottom − gap − h]`.
pub fn drawer_rect_for_taskbar(m: &MonitorInfo, anchor: RECT, edge: TaskbarEdge, centered: bool) -> RECT {
    let s = m.scale.max(0.5);
    let work = m.work;
    let (work_w, work_h) = (work.right - work.left, work.bottom - work.top);
    let (work_wl, work_hl) = (monitor::to_logical(work_w, s), monitor::to_logical(work_h, s));
    let w = monitor::to_physical(SIDE_W.min(work_wl - 2.0 * EDGE_GAP).max(1.0), s);
    let h = monitor::to_physical((work_hl * SIDE_H_FRAC).clamp(1.0, SIDE_MAX_H), s);
    let tg = monitor::to_physical(TASKBAR_GAP, s);
    if edge.is_vertical() {
        let gap = monitor::to_physical(EDGE_GAP, s);
        let want = (anchor.top + anchor.bottom) / 2 - h / 2;
        let top = want.min(work.bottom - gap - h).max(work.top + gap);
        let left = if edge == TaskbarEdge::Left { work.left + tg } else { (work.right - tg - w).max(work.left) };
        return RECT { left, top, right: left + w, bottom: top + h };
    }
    let top = if edge == TaskbarEdge::Top {
        (work.top + tg).min((work.bottom - h).max(work.top))
    } else {
        (work.bottom - tg - h).max(work.top)
    };
    let left = if centered {
        let gap = monitor::to_physical(EDGE_GAP, s);
        let want = (anchor.left + anchor.right) / 2 - w / 2;
        want.min(work.right - gap - w).max(work.left + gap)
    } else {
        anchor.left.min(work.right - w).max(work.left)
    };
    RECT { left, top, right: left + w, bottom: top + h }
}

/// Pure: does showing the drawer take the foreground? Not while an OLE drag
/// that opened it is still in flight (stealing focus would cancel Explorer's drag).
pub fn activates_on_show(trigger: Trigger, drag_reveal: bool) -> bool {
    !(trigger == Trigger::Drag && drag_reveal)
}

/// Pure: does a blur (`Focused(false)`) dismiss the drawer?
pub fn blur_dismisses(open: bool, pinned: bool, modal: bool, drag_reveal: bool, in_activation_grace: bool) -> bool {
    open && !pinned && !modal && !drag_reveal && !in_activation_grace
}

/// Inputs of the drag grace check (700 ms after the drag left strip / drawer).
#[derive(Debug, Clone, Copy, Default)]
pub struct GraceCheck {
    pub drag_reveal: bool,
    pub strip_drag: bool,
    pub drawer_drag: bool,
    pub pinned: bool,
    pub cursor_on_strip: bool,
    pub cursor_on_drawer: bool,
}

/// Pure: dismiss the drag-opened drawer when the grace timer fires?
pub fn grace_dismisses(g: GraceCheck) -> bool {
    g.drag_reveal && !g.strip_drag && !g.drawer_drag && !g.pinned && !g.cursor_on_strip && !g.cursor_on_drawer
}

fn contains(r: &RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

// ───────────────────────────── edge strip (shell thread) ─────────────────────────────

unsafe extern "system" fn strip_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            // "Tracking armed" flag lives in GWLP_USERDATA.
            // SAFETY: our own window's user data / tracking request.
            unsafe {
                if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 0 {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_HOVER | TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: HOVER_MS,
                    };
                    if TrackMouseEvent(&mut tme).is_ok() {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEHOVER => {
            // SAFETY: our own window's user data.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            let pending = lock(&SESSION).is_some();
            if !edge_hover_opens(is_open(), pending, shell_ops::is_fullscreen_active()) {
                // Already open / opening, or a fullscreen app: never re-trigger.
                tracing::debug!("edge hover ignored (open={}, pending={pending})", is_open());
            } else {
                let edge = state::get().map(|s| s.config().edge).unwrap_or_default();
                open(Trigger::Edge, outermost_monitor(&monitor::enumerate(), edge));
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            // SAFETY: our own window's user data.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            LRESULT(0)
        }
        WM_APP_DRAG_GRACE => {
            // One-shot (killed when it fires); re-arming replaces the pending one.
            // SAFETY: timer on our own window, on its owning thread.
            unsafe { SetTimer(Some(hwnd), DRAG_GRACE_TIMER, DRAG_GRACE_MS, None) };
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == DRAG_GRACE_TIMER => {
            // SAFETY: our own timer.
            let _ = unsafe { KillTimer(Some(hwnd), DRAG_GRACE_TIMER) };
            on_drag_grace_elapsed(hwnd);
            LRESULT(0)
        }
        // SAFETY: default processing.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Shell thread: creates the (hidden) strip, then places it from config.
pub fn create_strip() {
    let class = WideString::new("FluentOSDrawerEdge");
    // SAFETY: class registration + window creation on the calling (pumping) thread.
    let created = unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(strip_proc),
            hInstance: hinst.into(),
            lpszClassName: class.pcwstr(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class.pcwstr(),
            WideString::new("FluentOS Drawer Edge").pcwstr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    };
    match created {
        Ok(h) => {
            // Alpha 1/255: invisible but still hit-testable.
            // SAFETY: our own layered window.
            let _ = unsafe { SetLayeredWindowAttributes(h, COLORREF(0), 1, LWA_ALPHA) };
            STRIP.store(hwnd_raw(h), Ordering::Release);
            place_strip();
        }
        Err(e) => tracing::error!("drawer edge strip creation failed: {e}; hotkey + tray still open the drawer"),
    }
}

/// Shell thread: position / show / hide the strip from config + fullscreen state.
pub fn place_strip() {
    let h = STRIP.load(Ordering::Acquire);
    if h == 0 {
        return;
    }
    let cfg = state::get().map(|s| s.config()).unwrap_or_default();
    let target = (cfg.edge_trigger_enabled && !FULLSCREEN.load(Ordering::Relaxed))
        .then(|| outermost_monitor(&monitor::enumerate(), cfg.edge))
        .flatten()
        .map(|m| (strip_rect_avoiding(&m, cfg.edge, crate::win32::mini_player::same_edge_exclusion(&m, cfg.edge)), m));
    // SAFETY: our own window, on its owning (shell) thread.
    unsafe {
        match target {
            Some((r, m)) => {
                let _ = SetWindowPos(hwnd_from(h), Some(HWND_TOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                // A same-edge player pill is carved out of the strip (no overlap); keep it on top anyway.
                crate::win32::mini_player::raise_pill();
                let shared = cfg.player.enabled && cfg.player.edge == cfg.edge;
                tracing::info!(
                    "drawer edge strip: {:?} edge, {}x{} px at ({}, {}) on monitor {:?} (scale {:.2}){}",
                    cfg.edge,
                    r.right - r.left,
                    r.bottom - r.top,
                    r.left,
                    r.top,
                    m.rect,
                    m.scale,
                    if shared { format!(", carved around the player pill @ {:.0}% (16 px deadband)", cfg.player.edge_offset_pct) } else { String::new() }
                );
            }
            None => {
                let _ = SetWindowPos(hwnd_from(h), None, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_HIDEWINDOW);
                tracing::info!("drawer edge strip hidden (enabled={}, fullscreen={})", cfg.edge_trigger_enabled, FULLSCREEN.load(Ordering::Relaxed));
            }
        }
    }
}

/// The strip window (shell thread registers its OLE drop target on it).
pub fn strip_hwnd() -> Option<HWND> {
    let h = STRIP.load(Ordering::Acquire);
    (h != 0).then(|| hwnd_from(h))
}

/// Any thread: (re-)arm the 700 ms grace dismiss on the strip's thread.
fn arm_drag_grace() {
    if let Some(h) = strip_hwnd() {
        // SAFETY: posting to our own window.
        let _ = unsafe { PostMessageW(Some(h), WM_APP_DRAG_GRACE, WPARAM(0), LPARAM(0)) };
    }
}

fn on_drag_grace_elapsed(strip: HWND) {
    let mut pt = POINT::default();
    let mut sr = RECT::default();
    // SAFETY: out-params; our own window.
    unsafe {
        let _ = GetCursorPos(&mut pt);
        let _ = GetWindowRect(strip, &mut sr);
    }
    let drawer = lock(&SESSION).map(|s| s.rect);
    let g = GraceCheck {
        drag_reveal: DRAG_REVEAL.load(Ordering::Acquire),
        strip_drag: DRAG_HOVERING.load(Ordering::Acquire),
        drawer_drag: DRAWER_DRAG_OVER.load(Ordering::Acquire),
        pinned: PINNED_OPEN.load(Ordering::Relaxed),
        cursor_on_strip: contains(&sr, pt),
        cursor_on_drawer: drawer.is_some_and(|r| contains(&r, pt)),
    };
    if grace_dismisses(g) {
        dismiss("drag leave");
    } else {
        tracing::debug!("drag grace elapsed, drawer kept: {g:?}");
    }
}

/// Shell thread (strip `IDropTarget::DragEnter`, `CF_HDROP`, no fullscreen app).
pub fn on_edge_drag_enter() {
    DRAG_HOVERING.store(true, Ordering::Release);
    if is_open() || lock(&SESSION).is_some() {
        return; // already up / opening: just keeps the grace timer from dismissing
    }
    DRAG_REVEAL.store(true, Ordering::Release);
    tracing::info!("drawer edge strip: CF_HDROP drag entered -> open drawer");
    let edge = state::get().map(|s| s.config().edge).unwrap_or_default();
    open(Trigger::Drag, outermost_monitor(&monitor::enumerate(), edge));
}

/// Shell thread (strip `DragLeave`).
pub fn on_edge_drag_leave() {
    DRAG_HOVERING.store(false, Ordering::Release);
    if DRAG_REVEAL.load(Ordering::Acquire) {
        arm_drag_grace();
    }
}

/// Shell thread (strip `Drop`): smart routing, then activate the drawer.
pub fn on_edge_drop(paths: Vec<std::path::PathBuf>) {
    DRAG_HOVERING.store(false, Ordering::Release);
    tracing::info!("drawer edge strip: drop of {} item(s)", paths.len());
    if !paths.is_empty() {
        on_drop(paths);
    }
    finish_drag_reveal();
}

/// Drop landed: end the drag-reveal and activate the drawer so Esc / blur work again.
fn finish_drag_reveal() {
    set_drawer_drag_over(false);
    if !DRAG_REVEAL.swap(false, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async {
        tokio::time::sleep(DROP_ACTIVATE_DELAY).await;
        let Some(app) = APP.get() else { return };
        // Not presented yet → present_on_main activates (DRAG_REVEAL is cleared).
        let _ = app.run_on_main_thread(|| {
            if is_open() {
                activate_drawer("drop landed");
            }
        });
    });
}

fn set_drawer_drag_over(over: bool) {
    if DRAWER_DRAG_OVER.swap(over, Ordering::AcqRel) != over {
        if let Some(app) = APP.get() {
            let _ = app.emit_to(DRAWER_LABEL, EVT_DRAG_OVER, over);
        }
    }
}

/// Main thread: Tauri `DragDrop` events of the drawer window.
fn on_drawer_drag(ev: &tauri::DragDropEvent) {
    match ev {
        tauri::DragDropEvent::Enter { .. } | tauri::DragDropEvent::Over { .. } => set_drawer_drag_over(true),
        tauri::DragDropEvent::Leave => {
            set_drawer_drag_over(false);
            if DRAG_REVEAL.load(Ordering::Acquire) {
                arm_drag_grace();
            }
        }
        tauri::DragDropEvent::Drop { paths, .. } => {
            set_drawer_drag_over(false);
            on_drop(paths.clone());
            finish_drag_reveal();
        }
        _ => {}
    }
}

pub fn destroy_strip() {
    let h = STRIP.swap(0, Ordering::AcqRel);
    if h != 0 {
        // SAFETY: created on this (shell) thread.
        let _ = unsafe { DestroyWindow(hwnd_from(h)) };
    }
}

pub fn set_backdrop(h: isize) {
    BACKDROP.store(h, Ordering::Release);
}

pub fn set_hotkey_label(label: Option<&'static str>) {
    *lock(&HOTKEY_LABEL) = label;
}

/// Shell thread: foreground fullscreen state changed.
pub fn set_fullscreen(fullscreen: bool) {
    if FULLSCREEN.swap(fullscreen, Ordering::Relaxed) == fullscreen {
        return;
    }
    tracing::info!("fullscreen app {}: edge strip {}", if fullscreen { "in front" } else { "gone" }, if fullscreen { "parked" } else { "restored" });
    if fullscreen {
        dismiss("fullscreen app");
    }
    place_strip();
}

/// Shell thread: Alt+Space.
pub fn on_hotkey() {
    if shell_ops::is_fullscreen_active() {
        tracing::debug!("drawer hotkey ignored: fullscreen app");
        return;
    }
    toggle(Trigger::Hotkey);
}

// ───────────────────────────── window lifecycle ─────────────────────────────

fn drawer_hwnd() -> Option<HWND> {
    let h = DRAWER.load(Ordering::Acquire);
    (h != 0).then(|| hwnd_from(h))
}

/// Native file picker for a program, modal to the drawer (runs on the launch STA;
/// blur dismissal is held off while it is up). `Ok(None)` = cancelled.
pub async fn pick_program(title: String) -> Result<Option<String>, String> {
    pick_path(title, shell_ops::PickKind::Program).await
}

/// Native folder / file / program picker, modal to the drawer.
pub async fn pick_path(title: String, kind: shell_ops::PickKind) -> Result<Option<String>, String> {
    let shared = state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?;
    if MODAL.swap(true, Ordering::AcqRel) {
        return Err(crate::tr!("已有对话框打开", "A dialog is already open"));
    }
    let owner = DRAWER.load(Ordering::Acquire);
    let (tx, rx) = tokio::sync::oneshot::channel();
    shared.sta.post(Box::new(move || {
        let owner = (owner != 0 && is_open()).then(|| hwnd_from(owner));
        let _ = tx.send(shell_ops::pick_path(owner, &title, kind));
    }));
    let r = rx.await.map_err(|_| crate::tr!("启动线程已退出", "Launch thread exited"));
    MODAL.store(false, Ordering::Release);
    // Focus returns to the drawer after the dialog closes.
    if let (Some(app), true) = (APP.get(), is_open()) {
        if let Some(win) = app.get_webview_window(DRAWER_LABEL) {
            let _ = win.set_focus();
        }
    }
    r?
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// v3.1-Polish 4: an edge hover opens the drawer only from the closed, idle
/// state — never while it is open or an open is in flight, never over a
/// fullscreen app. Re-hovering the edge of an open drawer does nothing.
pub fn edge_hover_opens(open: bool, session_pending: bool, fullscreen: bool) -> bool {
    !open && !session_pending && !fullscreen
}

/// Setup (main thread): tool-window + topmost styles, blur dismissal, external
/// drops, hidden + memory LOW.
pub fn init(app: &AppHandle) -> Result<(), String> {
    let win = app.get_webview_window(DRAWER_LABEL).ok_or("app-drawer window missing")?;
    let hwnd = HWND(win.hwnd().map_err(|e| format!("drawer hwnd: {e}"))?.0);
    // SAFETY: style edits on our own window (never in the taskbar / Alt+Tab).
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let ex = (ex | (WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) as isize) & !(WS_EX_APPWINDOW.0 as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        let _ = ShowWindowAsync(hwnd, SW_HIDE);
    }
    DRAWER.store(hwnd_raw(hwnd), Ordering::Release);
    let _ = APP.set(app.clone());
    win.on_window_event(|ev| match ev {
        tauri::WindowEvent::Focused(false) => on_blur(),
        tauri::WindowEvent::DragDrop(d) => on_drawer_drag(d),
        _ => {}
    });
    webview_util::install_process_failed_handler(&win);
    let scale = monitor::primary().map(|m| m.scale).unwrap_or(1.0);
    webview_util::log_dpi_awareness(DRAWER_LABEL, scale);
    webview_util::sync_webview_scale_for(app, DRAWER_LABEL, scale, "drawer startup");
    webview_util::set_memory_level(app, DRAWER_LABEL, true);
    tracing::info!("app-drawer ready: hidden (SW_HIDE) + memory LOW, drawer-backdrop {}", if BACKDROP.load(Ordering::Acquire) != 0 { "created" } else { "missing" });
    Ok(())
}

fn on_blur() {
    let in_grace = lock(&SHOWN_AT).is_some_and(|t| t.elapsed() < BLUR_GRACE);
    if !blur_dismisses(is_open(), PINNED_OPEN.load(Ordering::Relaxed), MODAL.load(Ordering::Acquire), DRAG_REVEAL.load(Ordering::Acquire), in_grace) {
        tracing::debug!("drawer blur ignored (pinned / dialog / drag-reveal / activation handshake)");
        return;
    }
    *lock(&BLURRED_AT) = Some(Instant::now());
    tracing::debug!("drawer blur: foreground is now {}", crate::win32::util::foreground_desc());
    dismiss("blur");
}

/// Tray left-click / hotkey: open, or close when open.
pub fn toggle(trigger: Trigger) {
    if is_open() {
        dismiss("toggle");
        return;
    }
    if lock(&BLURRED_AT).is_some_and(|t| t.elapsed() < RETOGGLE_GUARD) {
        tracing::debug!("drawer toggle swallowed: it was just closed by the same click");
        return;
    }
    open(trigger, None);
}

/// v4.2-Step 2 (shell thread): the double-tap Left Ctrl shortcut closes an open
/// drawer, else opens it above the taskbar bar's `[❖]` when the bar is shown,
/// or from the configured edge like Alt+Space. Two deliveries of one gesture
/// (the hook + the focused drawer page) within this window toggle once.
pub const SHORTCUT_DEBOUNCE: Duration = Duration::from_millis(150);
static LAST_SHORTCUT_TOGGLE: Mutex<Option<Instant>> = Mutex::new(None);

/// Pure: should a shortcut toggle at `now` run, given the last one?
pub fn shortcut_toggle_allowed(last: Option<Instant>, now: Instant) -> bool {
    last.map_or(true, |t| now.saturating_duration_since(t) >= SHORTCUT_DEBOUNCE)
}

pub fn toggle_from_shortcut(source: &str) {
    let now = Instant::now();
    {
        let mut last = lock(&LAST_SHORTCUT_TOGGLE);
        if !shortcut_toggle_allowed(*last, now) {
            tracing::debug!("{source}: duplicate toggle within {SHORTCUT_DEBOUNCE:?} ignored");
            return;
        }
        *last = Some(now);
    }
    if is_open() {
        tracing::info!("{source}: drawer closed");
        dismiss("shortcut");
        return;
    }
    // A capsule / calendar / QuickLook with focus closes first.
    crate::win32::context_overlay::dismiss("drawer shortcut");
    match crate::win32::taskbar_bar::drawer_anchor_rect() {
        Some(anchor) => {
            let centered = crate::win32::taskbar_bar::drawer_anchor_centered();
            tracing::info!("{source}: drawer opened above the taskbar {}", if centered { "(centred on [❖])" } else { "bar" });
            toggle_taskbar(anchor, centered);
        }
        None => {
            tracing::info!("{source}: drawer opened from the edge");
            toggle(Trigger::Hotkey);
        }
    }
}

/// Settings / tray / Smart Capsule changed the config: refresh an open drawer.
pub fn notify_config_changed() {
    push_state();
}

/// v3.2 `[❖]` click (fluent-shell thread): close when open, else pop up
/// above the taskbar at the button (`anchor_px`, physical). Like the tray, the
/// click that just blurred the drawer closed does not re-open it.
pub fn toggle_from_taskbar(anchor_px: RECT) {
    toggle_taskbar(anchor_px, false);
}

/// v4-Step 2: the full taskbar's centre `[❖]` — the drawer opens centred on it.
pub fn toggle_from_taskbar_centered(anchor_px: RECT) {
    toggle_taskbar(anchor_px, true);
}

fn toggle_taskbar(anchor_px: RECT, centered: bool) {
    if is_open() {
        dismiss("taskbar bar");
        return;
    }
    if lock(&BLURRED_AT).is_some_and(|t| t.elapsed() < RETOGGLE_GUARD) {
        tracing::debug!("drawer taskbar toggle swallowed: it was just closed by the same click");
        return;
    }
    // SAFETY: monitor lookup for a plain rect.
    let mon = monitor::info_for(unsafe { windows::Win32::Graphics::Gdi::MonitorFromRect(&anchor_px, MONITOR_DEFAULTTONEAREST) });
    let Some(mon) = mon.or_else(monitor::primary) else { return };
    let edge = crate::win32::taskbar_bar::taskbar_edge();
    open_at(Trigger::TaskbarBar, mon, Some(drawer_rect_for_taskbar(&mon, anchor_px, edge, centered)));
}

fn cursor_monitor() -> Option<MonitorInfo> {
    let mut pt = POINT::default();
    // SAFETY: out-param; MonitorFromPoint always returns a monitor with NEAREST.
    unsafe {
        let _ = GetCursorPos(&mut pt);
        monitor::info_for(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST))
    }
}

/// Opens (or, when open, refreshes + re-positions) the drawer. Any thread.
pub fn open(trigger: Trigger, monitor: Option<MonitorInfo>) {
    // An edge hover never refreshes / re-presents an already-open drawer.
    if trigger == Trigger::Edge && is_open() {
        return;
    }
    let Some(mon) = monitor.or_else(cursor_monitor).or_else(monitor::primary) else { return };
    open_at(trigger, mon, None);
}

/// `open` with an explicit rect (`Some` = taskbar-bar popup; `None` = the edge rect).
fn open_at(trigger: Trigger, mon: MonitorInfo, at: Option<RECT>) {
    let (Some(app), Some(shared)) = (APP.get(), state::get()) else { return };
    let cfg = shared.config();
    let token = TOKEN.fetch_add(1, Ordering::AcqRel) + 1;
    let was_open = is_open();
    // A refresh of a taskbar popup keeps it above the taskbar (no jump to the edge).
    let kept = if at.is_none() && was_open { lock(&SESSION).filter(|s| s.from_taskbar).map(|s| (s.rect, s.scale)) } else { None };
    let from_taskbar = at.is_some() || kept.is_some();
    let (rect, scale) = match (at, kept) {
        (Some(r), _) => (r, mon.scale),
        (None, Some(k)) => k,
        (None, None) => (drawer_rect(&mon, cfg.edge), mon.scale),
    };
    // Polish 1: a taskbar popup slides in from the taskbar's live edge.
    let enter_from = if from_taskbar { crate::win32::taskbar_bar::taskbar_edge().enter_from() } else { edge_name(cfg.edge) };
    *lock(&SESSION) = Some(Session { token, trigger, rect, scale, presented: false, from_taskbar });
    let app = app.clone();
    let view = (trigger == Trigger::Settings).then_some("settings");
    shared.sta.post(Box::new(move || {
        let started = Instant::now();
        let windows = running_windows::snapshot();
        let mut state = build_state(Some(&windows), view, token);
        // Entrance animation only on closed -> open; a refresh / view switch
        // of an open drawer keeps the panel (and open menus) still.
        state.animate = !was_open;
        state.enter_from = Some(enter_from);
        let running = state.apps.iter().filter(|a| a.running).count();
        if let Err(e) = app.emit_to(DRAWER_LABEL, EVT_OPEN, &state) {
            tracing::warn!("emit {EVT_OPEN} failed: {e}");
        }
        tracing::info!(
            "drawer open ({trigger:?}, {:?} edge): {} apps, {running} running ({} windows) in {:?}",
            state.config.edge,
            state.apps.len(),
            windows.len(),
            started.elapsed()
        );
        if was_open {
            present(token);
        }
    }));
    if !was_open {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(PRESENT_FALLBACK).await;
            if lock(&SESSION).is_some_and(|s| s.token == token && !s.presented) {
                tracing::debug!("drawer: no ready report in {PRESENT_FALLBACK:?}; presenting");
                present(token);
            }
        });
    }
}

/// React rendered the payload for `token`: position, show, focus.
pub fn present(token: u64) {
    let Some(app) = APP.get() else { return };
    let Some(s) = lock(&SESSION).as_mut().filter(|s| s.token == token).map(|s| {
        s.presented = true;
        *s
    }) else {
        return;
    };
    let dispatched = app.run_on_main_thread(move || present_on_main(s));
    if let Err(e) = dispatched {
        tracing::debug!("drawer present dispatch failed: {e}");
    }
}

/// Foreground for our window even when another app holds the foreground lock
/// (edge hover gives us no input rights): attach to the foreground thread's input.
pub fn force_foreground(hwnd: HWND) {
    // SAFETY: plain window-manager calls; the input attachment is undone right away.
    unsafe {
        if SetForegroundWindow(hwnd).as_bool() {
            return;
        }
        let fg = GetForegroundWindow();
        let fg_thread = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let ok = SetForegroundWindow(hwnd).as_bool();
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        if !ok {
            tracing::warn!("drawer could not take the foreground (foreground lock)");
        }
    }
}

/// Main UI thread: position, backdrop, show + focus. Skips a stale token.
fn present_on_main(s: Session) {
    if !lock(&SESSION).is_some_and(|cur| cur.token == s.token) {
        return;
    }
    let (Some(hwnd), Some(app)) = (drawer_hwnd(), APP.get()) else { return };
    let r = s.rect;
    // Twice: a cross-monitor move can trigger WM_DPICHANGED, whose suggested rect would resize us.
    for _ in 0..2 {
        // SAFETY: our own window, on its owning thread.
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
        }
    }
    webview_util::sync_webview_scale_for(app, DRAWER_LABEL, s.scale, "drawer-show");
    acrylic::sync_backdrop(BACKDROP.load(Ordering::Acquire), hwnd_raw(hwnd), acrylic::inset_rect(&r, s.scale));
    if !OPEN.swap(true, Ordering::AcqRel) {
        // v4.1-Polish 5: icons that finished while the drawer was opening go out now.
        flush_icon_batch();
        super::taskbar_bar::set_drawer_open(true);
        webview_util::set_memory_level(app, DRAWER_LABEL, false);
        *lock(&SHOWN_AT) = Some(Instant::now());
        if activates_on_show(s.trigger, DRAG_REVEAL.load(Ordering::Acquire)) {
            // SAFETY: show our own window; activation lets Esc / blur dismiss it.
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            activate_drawer("show");
            tracing::info!("drawer shown at ({}, {}) {}x{} px (scale {:.2})", r.left, r.top, r.right - r.left, r.bottom - r.top, s.scale);
        } else {
            // Explorer's DoDragDrop is live: never take the foreground mid-drag.
            // SAFETY: async show-state change on our own window.
            unsafe {
                let _ = ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE);
            }
            tracing::info!("drawer shown (drag-reveal, no activation) at ({}, {}) {}x{} px (scale {:.2})", r.left, r.top, r.right - r.left, r.bottom - r.top, s.scale);
        }
    }
}

/// Main thread: foreground + WebView focus (Esc / blur dismissal work from here on).
fn activate_drawer(why: &str) {
    let (Some(hwnd), Some(app)) = (drawer_hwnd(), APP.get()) else { return };
    *lock(&SHOWN_AT) = Some(Instant::now());
    force_foreground(hwnd);
    if let Some(win) = app.get_webview_window(DRAWER_LABEL) {
        if let Err(e) = win.set_focus() {
            tracing::debug!("drawer focus failed ({why}): {e}");
        }
    }
}

/// Hides both windows + memory LOW (idempotent, any thread).
pub fn dismiss(reason: &str) {
    let had = lock(&SESSION).take().is_some();
    let was_open = OPEN.swap(false, Ordering::AcqRel);
    DRAG_REVEAL.store(false, Ordering::Release);
    DRAWER_DRAG_OVER.store(false, Ordering::Release);
    if !had && !was_open {
        return;
    }
    super::taskbar_bar::set_drawer_open(false);
    // SAFETY: async show-state changes on our own windows.
    unsafe {
        if let Some(h) = drawer_hwnd() {
            let _ = ShowWindowAsync(h, SW_HIDE);
        }
    }
    acrylic::hide_backdrop(BACKDROP.load(Ordering::Acquire));
    if let Some(app) = APP.get() {
        webview_util::set_memory_level(app, DRAWER_LABEL, true);
        let _ = app.emit_to(DRAWER_LABEL, EVT_CLOSED, ());
    }
    tracing::info!("drawer dismissed ({reason}): SW_HIDE + memory LOW");
}

/// After a launch / switch: Pin-Open keeps the drawer up.
fn dismiss_unless_pinned(reason: &str) {
    if !PINNED_OPEN.load(Ordering::Relaxed) {
        dismiss(reason);
    }
}

pub fn set_pinned_open(pinned: bool) {
    PINNED_OPEN.store(pinned, Ordering::Relaxed);
}

pub fn set_active_category(id: &str) {
    *lock(&ACTIVE_CATEGORY) = id.chars().take(64).collect();
}

// ───────────────────────────── payload ─────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawerApp {
    #[serde(flatten)]
    pub app: CatalogApp,
    /// `http://fluent-asset.localhost/icon/{asset}` once extracted.
    pub icon: Option<String>,
    pub running: bool,
    /// User-defined 系统工具 entry (editable / deletable; built-ins are not).
    pub is_custom_system_tool: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawerState {
    pub token: u64,
    pub apps: Vec<DrawerApp>,
    pub config: DrawerConfig,
    pub acrylic: bool,
    pub hotkey: Option<&'static str>,
    /// The mini player's show / tuck hotkey in use (`Ctrl+Alt+M` / `Ctrl+Alt+K`).
    pub player_toggle_hotkey: Option<&'static str>,
    pub pinned_open: bool,
    /// `"settings"` when opened from the tray's Settings item.
    pub view: Option<&'static str>,
    /// Catalog scan still running (first seconds after start).
    pub scanning: bool,
    /// Resolved UI language (`zh-CN` / `en-US`).
    pub lang: crate::i18n::Lang,
    /// Pinned folders / files (Resource Drawer), in user order.
    pub folders: Vec<resources::ResourceEntry>,
    pub files: Vec<resources::ResourceEntry>,
    /// `true` only for a closed -> open transition (`drawer-open`): the
    /// frontend plays the 180 ms entrance and resets search / menus then.
    pub animate: bool,
    /// v3.2: entrance direction (`Left` / `Right` / `Top` / `Bottom` — `Bottom`
    /// for a taskbar-bar popup); `None` outside `drawer-open` (frontend: the edge).
    pub enter_from: Option<&'static str>,
}

fn edge_name(edge: DrawerEdge) -> &'static str {
    match edge {
        DrawerEdge::Left => "Left",
        DrawerEdge::Right => "Right",
        DrawerEdge::Top => "Top",
    }
}

fn icon_url(asset: &str) -> String {
    format!("http://fluent-asset.localhost/icon/{asset}")
}

/// Catalog ∪ user-added apps (a custom app never shadows a scanned one) ∪
/// built-in + custom system tools.
pub fn all_apps(cfg: &DrawerConfig) -> Vec<CatalogApp> {
    let mut system = crate::win32::system_tools::tools();
    system.extend(crate::win32::system_tools::custom_tools(&cfg.custom_system_tools));
    merge_apps(&app_catalog::snapshot(), cfg, system)
}

/// Pure: scanned apps minus the ones removed from 全部应用 (`hidden_app_ids`),
/// then user-added apps, then system tools.
pub fn merge_apps(catalog: &[CatalogApp], cfg: &DrawerConfig, system: Vec<CatalogApp>) -> Vec<CatalogApp> {
    let hidden: std::collections::HashSet<&str> = cfg.hidden_app_ids.iter().map(String::as_str).collect();
    let mut out: Vec<CatalogApp> = catalog.iter().filter(|a| !hidden.contains(a.id.as_str())).cloned().collect();
    for c in &cfg.custom_apps {
        if !out.iter().any(|a| a.id == c.id) && !hidden.contains(c.id.as_str()) {
            out.push(c.clone());
        }
    }
    out.extend(system);
    out
}

/// Pure: first (topmost) live window per app — AUMID first, then exe path.
pub fn match_running(apps: &[CatalogApp], windows: &[running_windows::RunningWindow]) -> HashMap<String, isize> {
    let mut out = HashMap::new();
    for app in apps {
        // System tools: only plain executables (regedit, taskmgr …) switch to a live window.
        if app.kind == AppKind::System && (app.args.is_some() || !app.exe_path.as_deref().is_some_and(|e| e.to_ascii_lowercase().ends_with(".exe"))) {
            continue;
        }
        let aumid = app.aumid.as_deref().and_then(crate::app_key::canonical_aumid);
        let hit = windows.iter().find(|w| match (&aumid, &w.aumid) {
            (Some(a), Some(wa)) if a == wa => true,
            _ => app.kind != AppKind::Uwp && w.exe.as_deref().is_some_and(|e| app_catalog::exe_matches(app, e)),
        });
        if let Some(w) = hit {
            out.insert(app.id.clone(), w.hwnd);
        }
    }
    out
}

fn build_state(windows: Option<&[running_windows::RunningWindow]>, view: Option<&'static str>, token: u64) -> DrawerState {
    let cfg = state::get().map(|s| s.config()).unwrap_or_default();
    let apps = all_apps(&cfg);
    if let Some(w) = windows {
        *lock(&RUNNING) = Some(match_running(&apps, w));
    }
    let running = lock(&RUNNING).clone().unwrap_or_default();
    let cache = icons::cache();
    let mut requested = 0usize;
    let apps = apps
        .into_iter()
        .map(|app| {
            let icon = cache.asset_for(&app.id).map(|a| icon_url(&a));
            if icon.is_none() {
                icons::request(IconRequest { id: app.id.clone(), identity: app.identity(), pid: None });
                requested += 1;
            }
            DrawerApp { running: running.contains_key(&app.id), icon, is_custom_system_tool: app.id.starts_with(CUSTOM_TOOL_PREFIX), app }
        })
        .collect();
    if requested > 0 {
        tracing::debug!("drawer: {requested} icon(s) queued");
    }
    let emit = |batch: HashMap<String, String>| {
        if let (Some(app), true) = (APP.get(), is_open()) {
            let _ = app.emit_to(DRAWER_LABEL, EVT_THUMBS, batch);
        }
    };
    let folders = resources::resolve(ResourceKind::Folder, &cfg.pinned_folders, emit);
    let files = resources::resolve(ResourceKind::File, &cfg.pinned_files, emit);
    DrawerState {
        token,
        apps,
        lang: crate::i18n::current(),
        folders,
        files,
        config: cfg,
        acrylic: acrylic::acrylic_supported(),
        hotkey: *lock(&HOTKEY_LABEL),
        player_toggle_hotkey: crate::win32::mini_player::toggle_hotkey(),
        pinned_open: PINNED_OPEN.load(Ordering::Relaxed),
        view,
        scanning: app_catalog::snapshot().is_empty(),
        animate: false,
        enter_from: None,
    }
}

/// Current state for `get_drawer_state` (no window re-scan).
pub fn current_state() -> DrawerState {
    build_state(None, None, TOKEN.load(Ordering::Acquire))
}

/// Pushes fresh state to an open drawer (config / catalog / custom apps changed).
fn push_state() {
    if !is_open() {
        return;
    }
    if let Some(app) = APP.get() {
        let _ = app.emit_to(DRAWER_LABEL, EVT_STATE, current_state());
    }
}

/// Config / language changed outside the drawer's own commands.
pub fn refresh() {
    push_state();
}

/// `app_catalog` finished a scan.
pub fn on_catalog_changed() {
    push_state();
    if !ICONS_WARMED.swap(true, Ordering::AcqRel) {
        warm_icons();
    }
}

/// v4.1-Polish 5: after the first catalog scan, queue every drawer app's icon
/// on `fluent-icons` (★ pins and taskbar pins first). Missing icons get
/// extracted before the first open; disk-indexed ones are re-checked against
/// the source's current mtime (a cheap disk hit), so updated apps refresh.
fn warm_icons() {
    let cfg = state::get().map(|s| s.config()).unwrap_or_default();
    let mut apps = all_apps(&cfg);
    let rank = |id: &str| warm_rank(id, &cfg.pinned_app_ids, &cfg.taskbar_pinned_app_ids);
    apps.sort_by_key(|a| rank(&a.id));
    let pinned = apps.iter().filter(|a| rank(&a.id) < 2).count();
    let missing = apps.iter().filter(|a| icons::cache().asset_for(&a.id).is_none()).count();
    for app in &apps {
        icons::request(IconRequest { id: app.id.clone(), identity: app.identity(), pid: None });
    }
    tracing::info!("drawer icons warming: {} app(s) queued ({pinned} pinned first, {missing} not cached yet)", apps.len());
}

/// Warm-up order: ★ pins (0), taskbar pins (1), everything else (2).
pub fn warm_rank(id: &str, pinned: &[String], taskbar_pinned: &[String]) -> u8 {
    if pinned.iter().any(|p| p == id) {
        0
    } else if taskbar_pinned.iter().any(|p| p == id) {
        1
    } else {
        2
    }
}

/// v4.1-Polish 5: an icon finishing while the drawer is open OR mid-open
/// (`open_at` → `drawer_ready` → `present_on_main`) must reach the WebView.
pub fn should_queue_icon_emit(open: bool, session_pending: bool) -> bool {
    open || session_pending
}

fn flush_icon_batch() {
    let batch: HashMap<String, String> = std::mem::take(&mut *lock(&ICON_BATCH)).into_iter().collect();
    if batch.is_empty() {
        return;
    }
    if let Some(app) = APP.get() {
        let _ = app.emit_to(DRAWER_LABEL, EVT_ICONS, batch);
    }
}

/// Icon worker: an icon is ready. Batched (one emit per ~80 ms) while the
/// drawer is open or opening; otherwise the next open's state carries it.
pub fn on_icon_ready(id: &str, asset: &str) {
    if !should_queue_icon_emit(is_open(), lock(&SESSION).is_some()) {
        return;
    }
    let first = {
        let mut b = lock(&ICON_BATCH);
        b.push((id.to_string(), icon_url(asset)));
        b.len() == 1
    };
    if first {
        tauri::async_runtime::spawn(async {
            tokio::time::sleep(ICON_BATCH_DELAY).await;
            flush_icon_batch();
        });
    }
}

pub fn toast(msg: &str) {
    if let Some(app) = APP.get() {
        let _ = app.emit_to(DRAWER_LABEL, EVT_TOAST, msg);
    }
}

// ───────────────────────────── actions ─────────────────────────────

fn find_app(id: &str) -> Result<CatalogApp, String> {
    let cfg = state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?.config();
    all_apps(&cfg).into_iter().find(|a| a.id == id).ok_or_else(|| crate::tr!("该应用已不存在，请点 ↻ 刷新应用列表", "This app no longer exists — press ↻ to refresh the list"))
}

/// Restores (if minimized) and focuses a live window.
fn switch_to(raw: isize) -> bool {
    let h = hwnd_from(raw);
    // SAFETY: plain window-manager calls on a foreign HWND (we are foreground).
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return false;
        }
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        SetForegroundWindow(h).as_bool()
    }
}

/// Launches on the STA: AUMID activation, else `ShellExecuteW` (`runas` when
/// `as_admin`) keeping the link's arguments and working directory.
fn launch_on_sta(app: &CatalogApp, as_admin: bool) -> Result<(), String> {
    match (app.kind, app.aumid.as_deref(), app.exe_path.as_deref()) {
        (AppKind::Uwp | AppKind::Shell, Some(_), _) if as_admin => Err(crate::tr!("商店应用无法以管理员身份运行", "Store apps cannot run as administrator")),
        (AppKind::System, _, Some(t)) if as_admin && crate::win32::system_tools::is_settings_uri(t) => Err(crate::tr!("Windows 设置页面无需以管理员身份运行", "Windows Settings pages don't need administrator rights")),
        (AppKind::Uwp, Some(a), _) => {
            (shell_ops::activate_aumid(a) || shell_ops::shell_open(&format!("shell:AppsFolder\\{a}"), None, None, false)).then_some(()).ok_or_else(|| crate::tr!("无法启动 {}", "Could not start {}", app.name))
        }
        (AppKind::Shell, Some(a), _) => shell_ops::shell_open(&format!("shell:AppsFolder\\{a}"), None, None, false).then_some(()).ok_or_else(|| crate::tr!("无法启动 {}", "Could not start {}", app.name)),
        (_, _, Some(exe)) => {
            let ok = shell_ops::shell_open(exe, app.args.as_deref(), app.working_dir.as_deref(), as_admin);
            ok.then_some(()).ok_or_else(|| if as_admin { crate::tr!("{} 未启动（可能取消了管理员授权）", "{} did not start (administrator prompt cancelled?)", app.name) } else { crate::tr!("无法启动 {}", "Could not start {}", app.name) })
        }
        _ => Err(crate::tr!("{} 没有可启动的程序", "{} has nothing to launch", app.name)),
    }
}

pub async fn launch(id: &str, new_instance: bool, as_admin: bool) -> Result<&'static str, String> {
    let app = find_app(id)?;
    if !new_instance && !as_admin {
        let live = lock(&RUNNING).as_ref().and_then(|m| m.get(id).copied());
        if let Some(h) = live {
            if switch_to(h) {
                tracing::info!("drawer: switched to running {} ({h:#x})", app.name);
                dismiss_unless_pinned("switch");
                return Ok("switched");
            }
        }
    }
    let shared = state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let name = app.name.clone();
    shared.sta.post(Box::new(move || {
        let _ = tx.send(launch_on_sta(&app, as_admin));
    }));
    let r = rx.await.map_err(|_| crate::tr!("启动线程已退出", "Launch thread exited"))?;
    match &r {
        Ok(()) => {
            tracing::info!("drawer: launched {name} (new_instance={new_instance}, as_admin={as_admin})");
            dismiss_unless_pinned("launch");
        }
        Err(e) => tracing::warn!("drawer: launch {name} failed: {e}"),
    }
    r.map(|()| "launched")
}

pub async fn reveal(id: &str) -> Result<(), String> {
    let app = find_app(id)?;
    let target = app.lnk_path.clone().or_else(|| app.exe_path.clone()).ok_or_else(|| crate::tr!("商店应用没有文件位置", "Store apps have no file location"))?;
    if !std::path::Path::new(&target).exists() {
        return Err(crate::tr!("该项目没有文件位置", "This item has no file location"));
    }
    let shared = state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?;
    shared.sta.post(Box::new(move || {
        shell_ops::reveal_in_explorer(&target);
    }));
    dismiss("reveal");
    Ok(())
}

/// Where each dropped path goes.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DropPlan {
    /// 系统工具 view: every dropped file becomes a custom system tool.
    pub tools: Vec<std::path::PathBuf>,
    pub apps: Vec<std::path::PathBuf>,
    pub folders: Vec<std::path::PathBuf>,
    pub files: Vec<std::path::PathBuf>,
}

/// Pure drop routing. While 系统工具 is shown, files (`.exe` / `.lnk` / `.msc`
/// / `.bat` / any file) → custom tools; elsewhere `.lnk` / `.exe` → the active
/// app category, folders → 常用文件夹, other files → 常用文件 (v2-Hotfix 1).
pub fn route_drop(category: &str, items: Vec<(std::path::PathBuf, bool)>) -> DropPlan {
    let mut plan = DropPlan::default();
    for (p, is_dir) in items {
        if category == SYS_TOOLS_ID && !is_dir {
            plan.tools.push(p);
            continue;
        }
        match resources::classify_drop(&p, is_dir) {
            resources::DropClass::App => plan.apps.push(p),
            resources::DropClass::Folder => plan.folders.push(p),
            resources::DropClass::File => plan.files.push(p),
        }
    }
    plan
}

/// External drop, routed by [`route_drop`] (★ 常用 pins dropped apps; 全部应用 only adds them).
fn on_drop(paths: Vec<std::path::PathBuf>) {
    let Some(shared) = state::get() else { return };
    let category = lock(&ACTIVE_CATEGORY).clone();
    let DropPlan { tools, apps: app_paths, folders, files } = route_drop(&category, paths.into_iter().map(|p| {
        let d = p.is_dir();
        (p, d)
    }).collect());
    if !tools.is_empty() {
        match shared.update_config(|cfg| cfg.add_tools_from_paths(&tools)) {
            Ok((added, _)) => {
                tracing::info!("drawer drop: {} item(s) -> 系统工具 ({added} new custom tool(s))", tools.len());
                toast(&crate::tr!("已添加 {} 个系统工具", "Added {} system tool(s)", added));
                if let Some(app) = APP.get() {
                    let _ = app.emit_to(DRAWER_LABEL, EVT_DROPPED, serde_json::json!({ "tools": tools.len(), "folders": 0, "files": 0, "apps": 0 }));
                }
                push_state();
            }
            Err(e) => {
                tracing::warn!("drawer drop (system tools) failed: {e}");
                toast(&e);
            }
        }
    }
    if !folders.is_empty() || !files.is_empty() {
        let r = shared.update_config(|cfg| {
            let mut added = 0usize;
            for (kind, list) in [(ResourceKind::Folder, &folders), (ResourceKind::File, &files)] {
                for p in list.iter() {
                    if cfg.pin_resource(kind, &p.to_string_lossy())?.1 {
                        added += 1;
                    }
                }
            }
            Ok(added)
        });
        match r {
            Ok((added, _)) => {
                tracing::info!("drawer drop: {} folder(s), {} file(s) pinned ({added} new)", folders.len(), files.len());
                if let Some(app) = APP.get() {
                    let counts = serde_json::json!({ "folders": folders.len(), "files": files.len(), "apps": app_paths.len() });
                    let _ = app.emit_to(DRAWER_LABEL, EVT_DROPPED, counts);
                }
                toast(&if folders.is_empty() {
                    crate::tr!("已添加到常用文件", "Pinned to Files")
                } else if files.is_empty() {
                    crate::tr!("已添加到常用文件夹", "Pinned to Folders")
                } else {
                    crate::tr!("已添加到常用文件夹和常用文件", "Pinned to Folders and Files")
                });
                push_state();
            }
            Err(e) => {
                tracing::warn!("drawer drop (resources) failed: {e}");
                toast(&e);
            }
        }
    }
    if app_paths.is_empty() {
        return;
    }
    shared.sta.post(Box::new(move || {
        let apps: Vec<CatalogApp> = app_paths.iter().filter_map(|p| app_catalog::resolve_dropped(p)).collect();
        let skipped = app_paths.len() - apps.len();
        if apps.is_empty() {
            toast(&crate::tr!("无法识别该程序或快捷方式", "Could not resolve that program or shortcut"));
            tracing::info!("drawer drop: {skipped} item(s), nothing launchable");
            return;
        }
        let names: Vec<String> = apps.iter().map(|a| a.name.clone()).collect();
        let r = shared.update_config(|cfg| {
            let ids: Vec<String> = apps.iter().map(|a| a.id.clone()).collect();
            let added = apps.into_iter().filter(|a| cfg.upsert_custom_app(a.clone())).count();
            if !category.is_empty() && category != ALL_ID && (category == PINNED_ID || cfg.categories.iter().any(|c| c.id == category)) {
                cfg.add_apps(&category, &ids, None)?;
            }
            Ok(added)
        });
        match r {
            Ok((added, _)) => {
                tracing::info!("drawer drop: {} app(s) ({added} new) -> category {category:?}; {skipped} skipped", names.len());
                toast(&crate::tr!("已添加 {}", "Added {}", names.join(crate::i18n::pick("、", ", "))));
                push_state();
            }
            Err(e) => tracing::warn!("drawer drop failed: {e}"),
        }
    }));
}

/// Opening a resource behaves like launching an app.
pub fn after_resource_open() {
    dismiss_unless_pinned("open resource");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4_1_polish5_icon_emits_survive_the_opening_drawer() {
        assert!(should_queue_icon_emit(true, false));
        assert!(should_queue_icon_emit(false, true), "mid-open (session pending) must not drop icons");
        assert!(should_queue_icon_emit(true, true));
        assert!(!should_queue_icon_emit(false, false), "closed and idle: the next open's state carries it");
        let (p, t) = (vec!["a".to_string()], vec!["b".to_string(), "a".to_string()]);
        assert_eq!([warm_rank("a", &p, &t), warm_rank("b", &p, &t), warm_rank("c", &p, &t)], [0, 1, 2]);
    }

    #[test]
    fn shortcut_toggle_debounce_drops_only_duplicates() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        assert!(shortcut_toggle_allowed(None, t0), "first gesture");
        assert!(!shortcut_toggle_allowed(Some(t0), t0 + ms(20)), "hook + page delivering one gesture");
        assert!(!shortcut_toggle_allowed(Some(t0), t0 + ms(149)));
        // Normal gestures (≥ 150 ms apart) alternate open → close → open.
        let mut last = None;
        let mut open = false;
        for i in 0..4u64 {
            let now = t0 + ms(400 * i);
            if shortcut_toggle_allowed(last, now) {
                last = Some(now);
                open = !open;
            }
            assert_eq!(open, i % 2 == 0, "gesture {i}");
        }
    }

    fn mon(l: i32, t: i32, r: i32, b: i32, scale: f64, primary: bool) -> MonitorInfo {
        let rect = RECT { left: l, top: t, right: r, bottom: b };
        // 48 logical px taskbar at the bottom.
        let work = RECT { bottom: b - monitor::to_physical(48.0, scale), ..rect };
        MonitorInfo { handle: 0, rect, work, scale, primary }
    }

    fn size(r: &RECT) -> (i32, i32) {
        (r.right - r.left, r.bottom - r.top)
    }

    /// Mutual exclusion proof: for every edge, offset and DPI the carved drawer
    /// strip and the player pill never overlap and stay ≥ 16 logical px apart.
    #[test]
    fn edge_hover_opens_only_a_closed_idle_drawer() {
        assert!(edge_hover_opens(false, false, false));
        assert!(!edge_hover_opens(true, false, false), "already open: no re-trigger");
        assert!(!edge_hover_opens(false, true, false), "open in flight");
        assert!(!edge_hover_opens(false, false, true), "fullscreen app");
        for open in [false, true] {
            for pending in [false, true] {
                for fs in [false, true] {
                    assert_eq!(edge_hover_opens(open, pending, fs), !open && !pending && !fs);
                }
            }
        }
    }

    #[test]
    fn strip_and_pill_are_mutually_exclusive() {
        use crate::win32::mini_player::pill_rect;
        let span = |edge: DrawerEdge, r: &RECT| match edge {
            DrawerEdge::Left | DrawerEdge::Right => (r.top, r.bottom),
            DrawerEdge::Top => (r.left, r.right),
        };
        for scale in [1.0, 1.5] {
            let m = mon(0, 0, (1920.0 * scale) as i32, (1080.0 * scale) as i32, scale, true);
            let dead = monitor::to_physical(STRIP_PILL_DEADBAND, scale);
            for edge in [DrawerEdge::Left, DrawerEdge::Right, DrawerEdge::Top] {
                let base = strip_rect(&m, edge);
                assert_eq!(strip_rect_avoiding(&m, edge, None), base, "no player on this edge: full 80 % span");
                for pct in [0.0, 15.0, 50.0, 85.0, 100.0] {
                    let pill = pill_rect(&m, edge, pct);
                    let strip = strip_rect_avoiding(&m, edge, Some(pill));
                    assert!(!crate::win32::util::rects_intersect(&strip, &pill), "{edge:?} {pct}% @ {scale}: overlap {strip:?} / {pill:?}");
                    let (sl, sh) = span(edge, &strip);
                    let (pl, ph) = span(edge, &pill);
                    let gap = if sh <= pl { pl - sh } else { sl - ph };
                    assert!(gap >= dead, "{edge:?} {pct}% @ {scale}: gap {gap} < {dead}");
                    assert!(sh - sl > 0, "a usable strip remains");
                    // The strip stays inside its original 80 % span and keeps the longer side.
                    let (bl, bh) = span(edge, &base);
                    assert!(sl >= bl && sh <= bh);
                    let other = if sh <= pl { bh - (ph + dead).min(bh) } else { (pl - dead).max(bl) - bl };
                    assert!(sh - sl >= other, "{edge:?} {pct}%: longer segment kept");
                    // Thickness and flush position are unchanged.
                    match edge {
                        DrawerEdge::Left | DrawerEdge::Right => assert_eq!((strip.left, strip.right), (base.left, base.right)),
                        DrawerEdge::Top => assert_eq!((strip.top, strip.bottom), (base.top, base.bottom)),
                    }
                }
            }
        }
        // A pill outside the strip's span leaves it whole.
        let m = mon(0, 0, 1920, 1080, 1.0, true);
        let far = RECT { left: 0, top: 0, right: 6, bottom: 20 };
        assert_eq!(strip_rect_avoiding(&m, DrawerEdge::Left, Some(far)), strip_rect(&m, DrawerEdge::Left));
    }

    #[test]
    fn strip_is_4px_over_the_middle_80_percent_at_100_and_150() {
        let m = mon(0, 0, 1920, 1080, 1.0, true);
        assert_eq!(strip_rect(&m, DrawerEdge::Left), RECT { left: 0, top: 108, right: 4, bottom: 972 });
        assert_eq!(strip_rect(&m, DrawerEdge::Right), RECT { left: 1916, top: 108, right: 1920, bottom: 972 });
        assert_eq!(strip_rect(&m, DrawerEdge::Top), RECT { left: 192, top: 0, right: 1728, bottom: 4 });
        let m = mon(0, 0, 3840, 2160, 1.5, true);
        assert_eq!(strip_rect(&m, DrawerEdge::Left), RECT { left: 0, top: 216, right: 6, bottom: 1944 }, "4 logical = 6 px at 150 %");
        assert_eq!(strip_rect(&m, DrawerEdge::Right), RECT { left: 3834, top: 216, right: 3840, bottom: 1944 });
        assert_eq!(strip_rect(&m, DrawerEdge::Top), RECT { left: 384, top: 0, right: 3456, bottom: 6 });
    }

    #[test]
    fn strip_on_negative_coordinate_monitor() {
        // Secondary 150 % monitor left of and above the primary.
        let left = mon(-2560, -360, 0, 1080, 1.5, false);
        let r = strip_rect(&left, DrawerEdge::Left);
        assert_eq!((r.left, r.right), (-2560, -2554));
        assert_eq!((r.top, r.bottom), (-360 + 144, -360 + 144 + 1152));
        let r = strip_rect(&left, DrawerEdge::Top);
        assert_eq!((r.left, r.right, r.top, r.bottom), (-2560 + 256, -2560 + 256 + 2048, -360, -354));
    }

    /// The strip's inner edge is exactly the drawer's outer edge: no dead gap
    /// to cross while dragging, at any DPI and on negative-coordinate monitors.
    #[test]
    fn strip_touches_the_drawer_with_zero_gap_mixed_dpi() {
        for m in [mon(0, 0, 1920, 1080, 1.0, true), mon(-2560, -360, 0, 1080, 1.5, false), mon(1920, -200, 4480, 1240, 1.25, false), mon(-1280, 0, 0, 1024, 1.75, false)] {
            let (s, d) = (strip_rect(&m, DrawerEdge::Left), drawer_rect(&m, DrawerEdge::Left));
            assert_eq!(s.right, d.left, "Left @ {}", m.scale);
            let (s, d) = (strip_rect(&m, DrawerEdge::Right), drawer_rect(&m, DrawerEdge::Right));
            assert_eq!(s.left, d.right, "Right @ {}", m.scale);
            let (s, d) = (strip_rect(&m, DrawerEdge::Top), drawer_rect(&m, DrawerEdge::Top));
            assert_eq!(s.bottom, d.top, "Top @ {}", m.scale);
            assert!(d.left < s.right && d.right > s.left, "Top drawer overlaps the strip span @ {}", m.scale);
            // Side drawers lie within the strip's span, so the drag slides straight onto them.
            let (s, d) = (strip_rect(&m, DrawerEdge::Left), drawer_rect(&m, DrawerEdge::Left));
            assert!(d.top >= s.top && d.bottom <= s.bottom, "Left drawer within the strip span @ {}", m.scale);
        }
    }

    #[test]
    fn drag_trigger_shows_without_activation_until_the_drop() {
        assert!(!activates_on_show(Trigger::Drag, true), "mid-drag: SW_SHOWNOACTIVATE, no foreground steal");
        assert!(activates_on_show(Trigger::Drag, false), "drop already landed before present: activate");
        for t in [Trigger::Edge, Trigger::Hotkey, Trigger::Tray, Trigger::Settings, Trigger::Refresh] {
            assert!(activates_on_show(t, false) && activates_on_show(t, true), "{t:?} always activates");
        }
    }

    #[test]
    fn blur_is_suppressed_during_drag_reveal() {
        assert!(blur_dismisses(true, false, false, false, false));
        assert!(!blur_dismisses(true, false, false, true, false), "drag-reveal in progress");
        assert!(!blur_dismisses(true, true, false, false, false), "pinned open");
        assert!(!blur_dismisses(true, false, true, false, false), "native dialog");
        assert!(!blur_dismisses(true, false, false, false, true), "activation handshake");
        assert!(!blur_dismisses(false, false, false, false, false), "already closed");
    }

    #[test]
    fn grace_timer_dismisses_only_an_abandoned_drag_reveal() {
        let gone = GraceCheck { drag_reveal: true, ..Default::default() };
        assert!(grace_dismisses(gone));
        assert!(!grace_dismisses(GraceCheck { drag_reveal: false, ..gone }), "dropped / normal open");
        assert!(!grace_dismisses(GraceCheck { strip_drag: true, ..gone }), "drag came back to the strip");
        assert!(!grace_dismisses(GraceCheck { drawer_drag: true, ..gone }), "drag is over the drawer");
        assert!(!grace_dismisses(GraceCheck { pinned: true, ..gone }));
        assert!(!grace_dismisses(GraceCheck { cursor_on_strip: true, ..gone }));
        assert!(!grace_dismisses(GraceCheck { cursor_on_drawer: true, ..gone }));
        let r = RECT { left: -10, top: -10, right: 10, bottom: 10 };
        assert!(contains(&r, POINT { x: -10, y: 9 }) && !contains(&r, POINT { x: 10, y: 0 }));
    }

    #[test]
    fn outermost_monitor_per_edge() {
        let primary = mon(0, 0, 1920, 1080, 1.0, true);
        let left = mon(-2560, -360, 0, 1080, 1.5, false);
        let right = mon(1920, 200, 3840, 1280, 1.0, false);
        let ms = [primary, left, right];
        assert_eq!(outermost_monitor(&ms, DrawerEdge::Left).unwrap().rect.left, -2560);
        assert_eq!(outermost_monitor(&ms, DrawerEdge::Right).unwrap().rect.right, 3840);
        assert_eq!(outermost_monitor(&ms, DrawerEdge::Top).unwrap().rect.top, -360);
        // Tie on the left edge (stacked monitors): the primary wins.
        let below = mon(0, 1080, 1920, 2160, 1.0, false);
        assert!(outermost_monitor(&[below, primary], DrawerEdge::Left).unwrap().primary);
        assert!(outermost_monitor(&[], DrawerEdge::Left).is_none());
    }

    #[test]
    fn drawer_geometry_left_right_top_at_100() {
        let m = mon(0, 0, 1920, 1080, 1.0, true); // work 1920 x 1032
        let l = drawer_rect(&m, DrawerEdge::Left);
        assert_eq!(size(&l), (540, 640), "min(74 % of 1032 = 763, 640)");
        assert_eq!((l.left, l.top), (4, (1032 - 640) / 2));
        let r = drawer_rect(&m, DrawerEdge::Right);
        assert_eq!((r.right, r.top), (1916, l.top));
        let t = drawer_rect(&m, DrawerEdge::Top);
        assert_eq!(size(&t), (680, 520), "min(65 % of 1032 = 670, 520)");
        assert_eq!((t.left, t.top), ((1920 - 680) / 2, 4));
        // Short work area: the percentage wins over the cap.
        let small = mon(0, 0, 1280, 720, 1.0, true); // work 672
        assert_eq!(size(&drawer_rect(&small, DrawerEdge::Left)).1, (672.0f64 * 0.74).round() as i32);
        assert_eq!(size(&drawer_rect(&small, DrawerEdge::Top)).1, (672.0f64 * 0.65).round() as i32);
    }

    #[test]
    fn drawer_geometry_at_150_with_negative_coordinates() {
        let m = mon(-2560, -360, 0, 1080, 1.5, false); // work height 1440 - 72 = 1368 px = 912 logical
        let l = drawer_rect(&m, DrawerEdge::Left);
        assert_eq!(size(&l), (810, 960), "540 x 640 logical at 150 %");
        assert_eq!(l.left, -2560 + 6, "4 logical gap = 6 px");
        assert_eq!(l.top, -360 + (1368 - 960) / 2);
        let r = drawer_rect(&m, DrawerEdge::Right);
        assert_eq!(r.right, -6);
        let t = drawer_rect(&m, DrawerEdge::Top);
        assert_eq!(size(&t), (1020, 780), "680 x 520 logical at 150 %");
        assert_eq!((t.left, t.top), (-2560 + (2560 - 1020) / 2, -360 + 6));
        for rect in [l, r, t] {
            assert!(rect.left >= m.work.left && rect.right <= m.work.right && rect.top >= m.work.top && rect.bottom <= m.work.bottom);
        }
    }

    #[test]
    fn drop_routing_sys_tools_vs_other_views() {
        use std::path::PathBuf;
        let items = || {
            vec![
                (PathBuf::from(r"C:\Tools\procexp.exe"), false),
                (PathBuf::from(r"C:\Users\you\Desktop\Foo.lnk"), false),
                (PathBuf::from(r"C:\Windows\System32\eventvwr.msc"), false),
                (PathBuf::from(r"D:\Docs\report.pdf"), false),
                (PathBuf::from(r"D:\Work"), true),
            ]
        };
        let sys = route_drop(SYS_TOOLS_ID, items());
        assert_eq!(sys.tools.len(), 4, "every file → custom tool while 系统工具 is shown");
        assert_eq!((sys.apps.len(), sys.files.len(), sys.folders.len()), (0, 0, 1), "folders still pin");
        for view in ["dev", ALL_ID, PINNED_ID, "res-folders", "res-files"] {
            let p = route_drop(view, items());
            assert!(p.tools.is_empty(), "{view}: Hotfix 1 routing unchanged");
            assert_eq!((p.apps.len(), p.folders.len()), (2, 1), "{view}: .exe + .lnk → apps");
            assert_eq!(p.files.len(), 2, "{view}: .msc + .pdf → 常用文件");
        }
    }

    #[test]
    fn merge_apps_hides_removed_scanned_apps() {
        let a = app_catalog::win32_app("A", r"C:\A\a.exe", None, None, None, None).unwrap();
        let b = app_catalog::win32_app("B", r"C:\B\b.exe", None, None, None, None).unwrap();
        let mut cfg = DrawerConfig::default();
        let mut custom = app_catalog::win32_app("Mine", r"C:\M\m.exe", None, None, None, None).unwrap();
        custom.added_ms = 42;
        cfg.custom_apps.push(custom.clone());
        cfg.hidden_app_ids.push(b.id.clone());
        let sys = app_catalog::win32_app("Tool", r"C:\T\t.exe", None, None, None, None).unwrap();
        let ids: Vec<String> = merge_apps(&[a.clone(), b.clone()], &cfg, vec![sys.clone()]).into_iter().map(|x| x.id).collect();
        assert_eq!(ids, vec![a.id.clone(), custom.id.clone(), sys.id.clone()]);
        cfg.hidden_app_ids.clear();
        assert_eq!(merge_apps(&[a, b], &cfg, vec![]).len(), 3, "refresh restores");
    }

    #[test]
    fn running_windows_match_by_aumid_then_exe() {
        use running_windows::RunningWindow;
        let code = app_catalog::win32_app("Code", r"C:\Apps\Code\Code.exe", None, None, None, None).unwrap();
        let code_ws = app_catalog::win32_app("Code WS", r"C:\Apps\Code\Code.exe", Some("--profile ws"), None, None, None).unwrap();
        let term = app_catalog::apps_folder_app("Terminal", "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App").unwrap();
        let calc = app_catalog::apps_folder_app("Calculator", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App").unwrap();
        let windows = [
            RunningWindow { hwnd: 0x10, aumid: Some("microsoft.windowsterminal_8wekyb3d8bbwe!app".into()), exe: Some(r"c:\program files\windowsapps\wt.exe".into()) },
            RunningWindow { hwnd: 0x20, aumid: None, exe: Some(r"c:\apps\code\code.exe".into()) },
            RunningWindow { hwnd: 0x30, aumid: None, exe: Some(r"c:\apps\code\code.exe".into()) },
            // ApplicationFrameHost without an AUMID never marks a UWP app by exe.
            RunningWindow { hwnd: 0x40, aumid: None, exe: Some(r"c:\windows\system32\applicationframehost.exe".into()) },
        ];
        let m = match_running(&[code.clone(), code_ws.clone(), term.clone(), calc.clone()], &windows);
        assert_eq!(m.get(&term.id), Some(&0x10));
        assert_eq!(m.get(&code.id), Some(&0x20), "topmost window wins");
        assert_eq!(m.get(&code_ws.id), Some(&0x20), "same exe, other switches: still running");
        assert_eq!(m.get(&calc.id), None);
    }

    #[test]
    fn drawer_rect_above_sits_on_the_taskbar_at_the_anchor() {
        // 1920x1080 @100 %: work bottom 1032; 540 x min(74 % of 1032, 640) = 540 x 640.
        let m = mon(0, 0, 1920, 1080, 1.0, true);
        let a = RECT { left: 12, top: 1037, right: 50, bottom: 1075 };
        let r = drawer_rect_for_taskbar(&m, a, TaskbarEdge::Bottom, false);
        assert_eq!(size(&r), (540, 640));
        assert_eq!((r.left, r.bottom), (12, 1032 - 8));
        // Anchor near the right edge: clamped inside the work area.
        let r = drawer_rect_for_taskbar(&m, RECT { left: 1800, ..a }, TaskbarEdge::Bottom, false);
        assert_eq!((r.left, r.right), (1920 - 540, 1920));
        // 150 % on a monitor at negative coordinates: everything scales.
        let m = mon(-2880, -200, 0, 1960, 1.5, false);
        let r = drawer_rect_for_taskbar(&m, RECT { left: -2900, top: 1900, right: -2840, bottom: 1950 }, TaskbarEdge::Bottom, false);
        assert_eq!(size(&r), (810, 960));
        assert_eq!(r.left, -2880);
        assert_eq!(r.bottom, m.work.bottom - 12);
        assert!(r.top >= m.work.top);
        // A short work area: never above the work area's top.
        let m = mon(0, 0, 1280, 400, 1.0, true);
        let r = drawer_rect_for_taskbar(&m, a, TaskbarEdge::Bottom, false);
        assert!(r.top >= m.work.top && r.bottom == m.work.bottom - 8);
    }

    #[test]
    fn polish1_drawer_rect_for_every_taskbar_edge() {
        let gap = monitor::to_physical(EDGE_GAP, 1.0);
        // Top, 100 %: 3440x1440, taskbar 0..48 → top 48 + 8, centred on [❖].
        let m = MonitorInfo { handle: 0, rect: RECT { left: 0, top: 0, right: 3440, bottom: 1440 }, work: RECT { left: 0, top: 48, right: 3440, bottom: 1440 }, scale: 1.0, primary: true };
        let r = drawer_rect_for_taskbar(&m, RECT { left: 1600, top: 5, right: 1640, bottom: 43 }, TaskbarEdge::Top, true);
        assert_eq!((r.top, (r.left + r.right) / 2, size(&r)), (56, 1620, (540, 640)));
        // Left, 100 %: 8 px right of the taskbar, vertically centred on [❖].
        let m = MonitorInfo { work: RECT { left: 48, top: 0, right: 3440, bottom: 1440 }, ..m };
        let r = drawer_rect_for_taskbar(&m, RECT { left: 4, top: 700, right: 44, bottom: 740 }, TaskbarEdge::Left, true);
        assert_eq!((r.left, (r.top + r.bottom) / 2), (56, 720));
        // …clamped to the work area minus the gap near the top / bottom.
        let r = drawer_rect_for_taskbar(&m, RECT { left: 4, top: 10, right: 44, bottom: 50 }, TaskbarEdge::Left, true);
        assert_eq!(r.top, gap);
        let r = drawer_rect_for_taskbar(&m, RECT { left: 4, top: 1400, right: 44, bottom: 1440 }, TaskbarEdge::Left, false);
        assert_eq!(r.bottom, 1440 - gap);
        // Right, 150 %, negative-coordinate monitor: 12 px left of the taskbar.
        let m = MonitorInfo { handle: 0, rect: RECT { left: -2560, top: -300, right: 0, bottom: 1140 }, work: RECT { left: -2560, top: -300, right: -72, bottom: 1140 }, scale: 1.5, primary: false };
        let r = drawer_rect_for_taskbar(&m, RECT { left: -66, top: 400, right: -6, bottom: 460 }, TaskbarEdge::Right, true);
        assert_eq!((r.right, r.right - r.left, (r.top + r.bottom) / 2), (-72 - 12, 810, 430));
        assert!(r.top >= m.work.top && r.bottom <= m.work.bottom);
        // Bottom keeps the v4-Step 2 placement.
        let m = mon(0, 0, 1920, 1080, 1.0, true);
        let r = drawer_rect_for_taskbar(&m, RECT { left: 12, top: 1037, right: 50, bottom: 1075 }, TaskbarEdge::Bottom, false);
        assert_eq!((r.left, r.bottom), (12, 1032 - 8));
    }

    #[test]
    fn v4_step2_drawer_rect_above_centres_on_the_full_taskbar_button() {
        let gap = monitor::to_physical(EDGE_GAP, 1.0);
        // 3440 wide: [❖] at the monitor's centre → the drawer is centred on it.
        let m = mon(0, 0, 3440, 1440, 1.0, true);
        let a = RECT { left: 1600, top: 1397, right: 1640, bottom: 1435 };
        let r = drawer_rect_for_taskbar(&m, a, TaskbarEdge::Bottom, true);
        assert_eq!((r.left + r.right) / 2, 1620);
        // 1920 / 1280: still centred while it fits.
        let m = mon(0, 0, 1920, 1080, 1.0, true);
        let r = drawer_rect_for_taskbar(&m, RECT { left: 940, top: 1037, right: 980, bottom: 1075 }, TaskbarEdge::Bottom, true);
        assert_eq!((r.left + r.right) / 2, 960);
        // Near an edge: clamped to the work area minus the gap.
        let r = drawer_rect_for_taskbar(&m, RECT { left: 0, top: 1037, right: 40, bottom: 1075 }, TaskbarEdge::Bottom, true);
        assert_eq!(r.left, gap);
        let r = drawer_rect_for_taskbar(&m, RECT { left: 1900, top: 1037, right: 1920, bottom: 1075 }, TaskbarEdge::Bottom, true);
        assert_eq!(r.right, 1920 - gap);
        // 150 %: centred, scaled size.
        let m = mon(0, 0, 3840, 2160, 1.5, true);
        let r = drawer_rect_for_taskbar(&m, RECT { left: 1890, top: 2095, right: 1950, bottom: 2152 }, TaskbarEdge::Bottom, true);
        assert_eq!(((r.left + r.right) / 2, r.right - r.left), (1920, 810));
    }
}
