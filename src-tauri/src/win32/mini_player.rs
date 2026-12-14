//! `mini-player` (v3.1): the edge-docked local audio / video player window.
//!
//! * **Edge pill** — `FluentOSPlayerEdge`, a 6 × 68 px (logical) per-pixel-alpha
//!   layered tool window (`TOPMOST | TOOLWINDOW | NOACTIVATE | LAYERED`) on the
//!   `fluent-shell` pump at `edge_offset_pct` of the configured edge. Painted in
//!   GDI (muted glass while paused, accent glow while playing — repainted only
//!   when the playing state changes). OS hover tracking (100 ms) peeks, a click
//!   opens + focuses, and an OLE drop target (`edge_drop`) takes media drags.
//!   Shown only while the player is `Tucked`, enabled and no external
//!   fullscreen app is in front.
//! * **Modes** — `Tucked` (hidden; background audio keeps playing, memory LOW
//!   only while paused), `Peeked` (420 ms leave-grace back to Tucked), `Pinned`
//!   (stays; header drag moves it along the edge, corner drag resizes),
//!   `Maximized` (work area) / `Fullscreen` (monitor rect, no backdrop) restoring
//!   the exact prior mode.
//! * **Free resize** (v3.1-Polish 1) — in Peeked *and* Pinned the header moves
//!   the card along its edge and every free border / corner resizes it, up to
//!   the monitor work area; the leave-grace never tucks mid-drag.
//! * **Free-floating ↔ magnetic snap** (v3.1-Polish 2) — pulling the header
//!   more than 36 px off the edge detaches the card into a normal floating
//!   window (`floating`, `float_x/y`; never auto-tucks, no pill, the drawer
//!   strip gets its full span back, 8-direction resize, pin = always on top);
//!   dragging it within 24 px of an outer Left / Right / Top edge snaps it
//!   back ([`resolve_move_drag`]).
//! * **Independent of the drawer** — the old open-drawer docking is retired.
//!   On a shared edge the drawer strip is carved around the pill instead
//!   ([`same_edge_exclusion`] → `app_drawer::strip_rect_avoiding`).
//!
//! Geometry and the mode machine are pure and unit-tested; all window work for
//! the WebView runs on the main UI thread, the pill on `fluent-shell`.

use crate::win32::taskbar_full::TaskbarEdge;
use crate::drawer_config::{clamp_offset_pct, DrawerEdge, PlayerConfig, PLAYER_MAX_H, PLAYER_MAX_W, PLAYER_MIN_H, PLAYER_MIN_W};
use crate::state::{self, lock};
use crate::win32::app_drawer::{self, outermost_monitor};
use crate::win32::monitor::{self, MonitorInfo};
use crate::win32::util::{hwnd_from, hwnd_raw, WideString};
use crate::win32::{acrylic, shell_ops, webview_util};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{WM_MOUSEHOVER, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, IsIconic, IsWindowVisible, LoadCursorW, RegisterClassExW,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, ShowWindowAsync, UpdateLayeredWindow, GWLP_USERDATA, GWL_EXSTYLE, GWL_STYLE, HWND_NOTOPMOST, HWND_TOPMOST, IDC_HAND,
    MA_NOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWMINNOACTIVE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_POPUP,
};

pub const PLAYER_LABEL: &str = "mini-player";
/// `"play_pause" | "prev" | "next" | "vol_up" | "vol_down" | "pause"`.
pub const EVT_HOTKEY: &str = "player-hotkey-action";
/// Full [`crate::player_commands::PlayerView`] (queue changed / enqueue-and-play).
pub const EVT_STATE: &str = "player-state-updated";
/// `PlayerConfig` (to both `mini-player` and `app-drawer`).
pub const EVT_CONFIG: &str = "player-config-changed";
/// [`ModeView`].
pub const EVT_MODE: &str = "player-mode-changed";
/// `{ trackId: thumbUrl }` batches.
pub const EVT_THUMBS: &str = "player-thumbs";
/// Resolved UI language (`"zh-CN"` / `"en-US"`) after Settings → Language.
pub const EVT_LANG: &str = "drawer-lang-changed";
/// Shell-thread messages: re-place / repaint the pill; re-register the hotkeys.
pub const WM_APP_PILL: u32 = WM_APP + 0x71;
pub const WM_APP_PLAYER_HOTKEYS: u32 = WM_APP + 0x72;

const PILL_THICK: f64 = 6.0;
const PILL_LEN: f64 = 68.0;
/// Gap between the card and the screen edge (logical px).
pub const EDGE_GAP: f64 = 8.0;
/// Comfortable minimum card for the Media Library page (logical px).
pub const LIBRARY_MIN_W: u32 = 520;
pub const LIBRARY_MIN_H: u32 = 440;
const HOVER_MS: u32 = 100;
pub const LEAVE_GRACE: Duration = Duration::from_millis(420);
/// A reveal the pointer never reached (capsule "Play in Mini Player", drag) lingers longer.
const REVEAL_GRACE: Duration = Duration::from_millis(2600);
/// Default content height before the WebView reports one.
const DEFAULT_CONTENT_H: f64 = 148.0;

// ───────────────────────────── mode machine (pure) ─────────────────────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    #[default]
    Tucked,
    Peeked,
    Pinned,
    Maximized,
    Fullscreen,
}

impl WindowMode {
    pub fn is_expanded(self) -> bool {
        matches!(self, Self::Maximized | Self::Fullscreen)
    }

    pub fn is_card(self) -> bool {
        matches!(self, Self::Peeked | Self::Pinned)
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "tucked" => Self::Tucked,
            "peeked" => Self::Peeked,
            "pinned" => Self::Pinned,
            "maximized" => Self::Maximized,
            "fullscreen" => Self::Fullscreen,
            _ => return None,
        })
    }
}

/// Current mode + where `Maximized` / `Fullscreen` return to + what the
/// show/tuck toggle brings back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeMachine {
    pub mode: WindowMode,
    /// Mode before expanding (`None` unless expanded).
    pub restore: Option<WindowMode>,
    /// `Peeked` or `Pinned`: what `Ctrl+Alt+M` / the tray re-open as.
    pub tuck_return: WindowMode,
}

impl Default for ModeMachine {
    fn default() -> Self {
        Self { mode: WindowMode::Tucked, restore: None, tuck_return: WindowMode::Peeked }
    }
}

impl ModeMachine {
    /// Goes to `target`. Expanding remembers the prior (non-expanded) mode;
    /// tucking remembers whether the card was pinned.
    pub fn set(&mut self, target: WindowMode) {
        match target {
            WindowMode::Maximized | WindowMode::Fullscreen => {
                if !self.mode.is_expanded() {
                    self.restore = Some(self.mode);
                }
            }
            WindowMode::Tucked => {
                let from = if self.mode.is_expanded() { self.restore.unwrap_or(WindowMode::Peeked) } else { self.mode };
                if from.is_card() {
                    self.tuck_return = from;
                }
                self.restore = None;
            }
            WindowMode::Peeked | WindowMode::Pinned => self.restore = None,
        }
        self.mode = target;
    }

    /// Leaves Maximized / Fullscreen for the exact prior mode.
    pub fn restore_from_expanded(&mut self) -> WindowMode {
        if self.mode.is_expanded() {
            self.mode = self.restore.take().unwrap_or(WindowMode::Peeked);
        }
        self.mode
    }

    /// Show/tuck toggle (hotkey, tray): tucked → the last card mode; else tuck.
    pub fn toggle(&mut self) -> WindowMode {
        if self.mode == WindowMode::Tucked {
            let back = self.tuck_return;
            self.set(back);
        } else {
            self.set(WindowMode::Tucked);
        }
        self.mode
    }

    /// Windows minimized the floating window (taskbar button / Win+D): tucked,
    /// and every way back (taskbar, Alt+Tab, tray, hotkey) returns the window.
    pub fn minimized_natively(&mut self) {
        self.set(WindowMode::Tucked);
        self.tuck_return = WindowMode::Pinned;
    }

    /// Windows restored it (taskbar / Alt+Tab): visible again as the window.
    pub fn restored_natively(&mut self) {
        if self.mode == WindowMode::Tucked {
            self.set(WindowMode::Pinned);
        }
    }

    /// The user's "keep it pinned" intent (persisted as `player_state.pinned`).
    pub fn wants_pinned(&self) -> bool {
        match self.mode {
            WindowMode::Pinned => true,
            WindowMode::Maximized | WindowMode::Fullscreen => self.restore == Some(WindowMode::Pinned),
            WindowMode::Tucked => self.tuck_return == WindowMode::Pinned,
            WindowMode::Peeked => false,
        }
    }
}

// ───────────────────────────── policy (pure) ─────────────────────────────

/// An external fullscreen app hides the player — but never our own fullscreen video.
pub fn external_fullscreen(fullscreen_active: bool, self_fullscreen: bool) -> bool {
    fullscreen_active && !self_fullscreen
}

/// The edge pill shows only for an enabled, docked, tucked player with no
/// external fullscreen app (a floating window has no edge pill), and only
/// while screen-edge entries are on (v3.3 `Taskbar only` keeps edges clean).
pub fn pill_visible(enabled: bool, floating: bool, mode: WindowMode, ext_fullscreen: bool, edge_entry: bool) -> bool {
    edge_entry && enabled && !floating && mode == WindowMode::Tucked && !ext_fullscreen
}

/// v3.3: screen-edge entries (drawer strip + player pill) on? (`edge_trigger_enabled`)
fn edge_entry_enabled() -> bool {
    state::get().map_or(true, |s| s.config().edge_trigger_enabled)
}

/// v3.1-Polish 4: hovering the edge pill peeks the card only from `Tucked`
/// (docked, enabled, no fullscreen app) — exactly when the pill is shown.
/// An open card (Peeked / Pinned / Maximized / Fullscreen / floating) is
/// never re-peeked, re-applied or re-armed by an edge hover.
pub fn pill_hover_peeks(enabled: bool, floating: bool, mode: WindowMode, ext_fullscreen: bool, edge_entry: bool) -> bool {
    pill_visible(enabled, floating, mode, ext_fullscreen, edge_entry)
}

/// The WebView is visible in this mode (and not suppressed).
pub fn window_visible(enabled: bool, mode: WindowMode, ext_fullscreen: bool) -> bool {
    enabled && mode != WindowMode::Tucked && !ext_fullscreen
}

/// `MemoryUsageTargetLevel::LOW` only when hidden **and** paused: background
/// audio must never stutter.
pub fn memory_low(visible: bool, playing: bool) -> bool {
    !visible && !playing
}

/// The acrylic backdrop sits under the card / maximized window; fullscreen video gets pure black.
pub fn backdrop_visible(mode: WindowMode) -> bool {
    matches!(mode, WindowMode::Peeked | WindowMode::Pinned | WindowMode::Maximized)
}

/// The leave-grace timer tucks a peeked card the pointer left — never a
/// floating window, never during a native dialog or while a header move /
/// border resize is in progress.
pub fn grace_tucks(mode: WindowMode, floating: bool, pointer_inside: bool, dialog_open: bool, dragging: bool) -> bool {
    !floating && mode == WindowMode::Peeked && !pointer_inside && !dialog_open && !dragging
}

/// v3.1-Polish 3: a floating window is a real app window — taskbar button,
/// Alt+Tab, native minimize — unless the player is off or an external
/// fullscreen app parked it. Docked cards stay tool windows (edge pill only).
pub fn wants_taskbar(enabled: bool, floating: bool, ext_fullscreen: bool) -> bool {
    enabled && floating && !ext_fullscreen
}

/// How a visible player leaves the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HideAction {
    /// Floating: `SW_MINIMIZE` to its taskbar button (never vanishes).
    MinimizeToTaskbar,
    /// Docked (back to the edge pill), disabled or external fullscreen: `SW_HIDE`.
    HideWindow,
}

pub fn tuck_action(enabled: bool, floating: bool, ext_fullscreen: bool) -> HideAction {
    if wants_taskbar(enabled, floating, ext_fullscreen) {
        HideAction::MinimizeToTaskbar
    } else {
        HideAction::HideWindow
    }
}

/// v3.1-Hotfix 1: how `player-backdrop` follows the player into its z-band.
/// It is never given `HWND_TOPMOST` itself: that would lift it *above* the
/// player (a grey slab over the card). Inserting it right after the player
/// carries it into the topmost band on its own; only a demotion needs an
/// explicit `HWND_NOTOPMOST` first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackdropBand {
    /// Player is topmost: just insert the backdrop right below it.
    FollowPlayer,
    /// Player left the topmost band: `HWND_NOTOPMOST` the backdrop first, then insert below.
    DemoteThenFollow,
}

pub fn backdrop_band(topmost: bool) -> BackdropBand {
    if topmost {
        BackdropBand::FollowPlayer
    } else {
        BackdropBand::DemoteThenFollow
    }
}

/// v3.1-Hotfix 2: mode after a drag changed floating ↔ docked. Detaching
/// (now floating) → `Pinned`: floating windows never auto-tuck. Snapping
/// onto an edge (now docked) → `Peeked`: magnetic auto-hide, tucking to the
/// edge pill `LEAVE_GRACE` after the pointer leaves (📌 still pins it).
pub fn mode_after_placement_change(now_floating: bool) -> WindowMode {
    if now_floating {
        WindowMode::Pinned
    } else {
        WindowMode::Peeked
    }
}

/// Player hotkeys only need (un)registering when the wanted state changes
/// (`enabled && hotkeys_enabled`), not on every drag / resize / config save.
/// `last` is `None` until the first config change after startup.
pub fn hotkeys_need_reapply(last: Option<bool>, want: bool) -> bool {
    last != Some(want)
}

/// Z-band of the player window: a floating window follows its "always on
/// top" switch; docked cards and expanded views are always topmost.
pub fn wants_topmost(cfg: &PlayerConfig, mode: WindowMode) -> bool {
    !cfg.floating || cfg.float_always_on_top || mode.is_expanded()
}

// ───────────────────────────── geometry (pure) ─────────────────────────────

fn along(edge: DrawerEdge, r: &RECT) -> (i32, i32) {
    match edge {
        DrawerEdge::Left | DrawerEdge::Right => (r.top, r.bottom),
        DrawerEdge::Top => (r.left, r.right),
    }
}

/// Start coordinate of a `len`-long span centred at `pct` of `[lo, hi)`, clamped inside it.
fn place_along(lo: i32, hi: i32, len: i32, pct: f32) -> i32 {
    let span = (hi - lo).max(1);
    let centre = f64::from(lo) + f64::from(span) * f64::from(clamp_offset_pct(pct)) / 100.0;
    let start = (centre - f64::from(len) / 2.0).round() as i32;
    start.clamp(lo, (hi - len).max(lo))
}

/// Inverse of [`place_along`]: the offset (%) whose centre is `centre`.
pub fn pct_for_centre(lo: i32, hi: i32, centre: i32) -> f32 {
    let span = (hi - lo).max(1);
    clamp_offset_pct(((f64::from(centre - lo) / f64::from(span)) * 100.0) as f32)
}

/// Physical edge-pill rect: 6 × 68 logical, flush with the monitor edge, centred at `pct` of the work area.
pub fn pill_rect(m: &MonitorInfo, edge: DrawerEdge, pct: f32) -> RECT {
    let thick = monitor::to_physical(PILL_THICK, m.scale).max(2);
    let len = monitor::to_physical(PILL_LEN, m.scale).max(8);
    let (lo, hi) = along(edge, &m.work);
    let start = place_along(lo, hi, len, pct);
    match edge {
        DrawerEdge::Left => RECT { left: m.rect.left, top: start, right: m.rect.left + thick, bottom: start + len },
        DrawerEdge::Right => RECT { left: m.rect.right - thick, top: start, right: m.rect.right, bottom: start + len },
        DrawerEdge::Top => RECT { left: start, top: m.rect.top, right: start + len, bottom: m.rect.top + thick },
    }
}

/// v3.1-Polish 5: the peeked card's hover zone, extended flush to its docked
/// screen edge so the `EDGE_GAP` strip between card and edge (where the pill
/// lives) counts as "on the card". Without it, a cursor resting on the edge
/// tucked the card, the pill appeared under it and re-peeked: a 520 ms loop.
pub fn card_hover_zone(card: RECT, edge: DrawerEdge, mon: &MonitorInfo) -> RECT {
    let mut r = card;
    match edge {
        DrawerEdge::Left => r.left = mon.rect.left.min(card.left),
        DrawerEdge::Right => r.right = mon.rect.right.max(card.right),
        DrawerEdge::Top => r.top = mon.rect.top.min(card.top),
    }
    r
}

fn pt_in(r: &RECT, pt: POINT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

/// The cursor keeps a peeked docked card open: on the card, in its edge gap,
/// or on the (hidden) pill's spot.
pub fn cursor_keeps_peeked(pt: POINT, card: RECT, edge: DrawerEdge, pct: f32, mon: &MonitorInfo) -> bool {
    pt_in(&card_hover_zone(card, edge, mon), pt) || pt_in(&pill_rect(mon, edge, pct), pt)
}

/// Physical `w_l × h_l` (logical) size, never larger than the work area minus the gaps.
fn card_size(m: &MonitorInfo, w_l: f64, h_l: f64) -> (i32, i32) {
    let gap = monitor::to_physical(EDGE_GAP, m.scale);
    let w = monitor::to_physical(w_l.max(1.0), m.scale).min((m.work.right - m.work.left - 2 * gap).max(1));
    let h = monitor::to_physical(h_l.max(1.0), m.scale).min((m.work.bottom - m.work.top - 2 * gap).max(1));
    (w, h)
}

/// v3.3 pure: the docked card opened from the taskbar bar — `EDGE_GAP` off
/// the work area's taskbar side, aligned with `anchor` (the bar's player
/// section), clamped inside `m.work`. Bottom: above, left-aligned, taller
/// content grows upward; Top: below, grows downward. Polish 1 Left / Right:
/// right of / left of the taskbar, vertically centred on the anchor.
pub fn card_rect_for_taskbar(m: &MonitorInfo, anchor: RECT, edge: TaskbarEdge, w_l: f64, h_l: f64) -> RECT {
    let (w, h) = card_size(m, w_l, h_l);
    let gap = monitor::to_physical(EDGE_GAP, m.scale);
    let wk = m.work;
    let (left, top) = match edge {
        TaskbarEdge::Bottom | TaskbarEdge::Top => {
            let left = anchor.left.clamp(wk.left + gap, (wk.right - gap - w).max(wk.left + gap));
            let top = if edge == TaskbarEdge::Top { (wk.top + gap).min((wk.bottom - gap - h).max(wk.top + gap)) } else { (wk.bottom - gap - h).max(wk.top + gap) };
            (left, top)
        }
        TaskbarEdge::Left | TaskbarEdge::Right => {
            let left = if edge == TaskbarEdge::Left { wk.left + gap } else { (wk.right - gap - w).max(wk.left + gap) };
            let want = (anchor.top + anchor.bottom) / 2 - h / 2;
            (left, want.min(wk.bottom - gap - h).max(wk.top + gap))
        }
    };
    RECT { left, top, right: left + w, bottom: top + h }
}

fn clamp_into(r: RECT, work: &RECT) -> RECT {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let x = r.left.clamp(work.left, (work.right - w).max(work.left));
    let y = r.top.clamp(work.top, (work.bottom - h).max(work.top));
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// Card at the screen edge: 8 px off the work-area edge, centred at `pct` along it.
pub fn card_rect(m: &MonitorInfo, edge: DrawerEdge, pct: f32, w_l: f64, h_l: f64) -> RECT {
    let (w, h) = card_size(m, w_l, h_l);
    let gap = monitor::to_physical(EDGE_GAP, m.scale);
    let wk = m.work;
    let r = match edge {
        DrawerEdge::Left => {
            let y = place_along(wk.top + gap, wk.bottom - gap, h, pct);
            RECT { left: wk.left + gap, top: y, right: wk.left + gap + w, bottom: y + h }
        }
        DrawerEdge::Right => {
            let y = place_along(wk.top + gap, wk.bottom - gap, h, pct);
            RECT { left: wk.right - gap - w, top: y, right: wk.right - gap, bottom: y + h }
        }
        DrawerEdge::Top => {
            let x = place_along(wk.left + gap, wk.right - gap, w, pct);
            RECT { left: x, top: wk.top + gap, right: x + w, bottom: wk.top + gap + h }
        }
    };
    clamp_into(r, &wk)
}

/// `Maximized` = work area (taskbar visible), `Fullscreen` = whole monitor.
pub fn expanded_rect(m: &MonitorInfo, fullscreen: bool) -> RECT {
    if fullscreen {
        m.rect
    } else {
        m.work
    }
}

/// Offset (%) whose card centre follows the dragged header: `start_centre + delta` along the edge.
pub fn dragged_pct(m: &MonitorInfo, edge: DrawerEdge, start_card: RECT, start_cursor: POINT, cursor: POINT) -> f32 {
    let gap = monitor::to_physical(EDGE_GAP, m.scale);
    let (lo, hi) = along(edge, &m.work);
    let (a, b) = along(edge, &start_card);
    let delta = match edge {
        DrawerEdge::Left | DrawerEdge::Right => cursor.y - start_cursor.y,
        DrawerEdge::Top => cursor.x - start_cursor.x,
    };
    pct_for_centre(lo + gap, hi - gap, (a + b) / 2 + delta)
}

/// A resize handle: any combination of one vertical and one horizontal border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResizeDir {
    pub n: bool,
    pub s: bool,
    pub e: bool,
    pub w: bool,
}

impl ResizeDir {
    /// `"n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw"`.
    pub fn parse(v: &str) -> Option<Self> {
        if v.is_empty() || v.len() > 2 || !v.chars().all(|c| "nsew".contains(c)) {
            return None;
        }
        let d = Self { n: v.contains('n'), s: v.contains('s'), e: v.contains('e'), w: v.contains('w') };
        ((d.n as u8 + d.s as u8) <= 1 && (d.e as u8 + d.w as u8) <= 1).then_some(d)
    }
}

/// Drag kind from the WebView: `"move"` (header) or a [`ResizeDir`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragKind {
    Move,
    Resize(ResizeDir),
}

impl DragKind {
    pub fn parse(v: &str) -> Option<Self> {
        if v == "move" {
            Some(Self::Move)
        } else {
            ResizeDir::parse(v).map(Self::Resize)
        }
    }
}

/// Largest card that fits the work area with the edge gap on both sides (logical px).
pub fn max_card_logical(m: &MonitorInfo) -> (u32, u32) {
    let s = m.scale.max(0.5);
    let gap = monitor::to_physical(EDGE_GAP, s);
    let w = monitor::to_logical(m.work.right - m.work.left - 2 * gap, s).floor().max(f64::from(PLAYER_MIN_W)) as u32;
    let h = monitor::to_logical(m.work.bottom - m.work.top - 2 * gap, s).floor().max(f64::from(PLAYER_MIN_H)) as u32;
    (w.min(PLAYER_MAX_W), h.min(PLAYER_MAX_H))
}

/// Free border / corner resize of a card docked on `edge`, from `start`
/// (physical) by the cursor delta `(dx, dy)` (physical). The border flush with
/// the screen edge never moves (its handle is not offered); dragging `n` / `w`
/// grows towards the top / left with the opposite border anchored. Returns the
/// new logical `(w, h)` and the `edge_offset_pct` that keeps it in place,
/// clamped to `240 × 128` … the monitor work area.
pub fn resize_card(m: &MonitorInfo, edge: DrawerEdge, dir: ResizeDir, start: RECT, dx: i32, dy: i32) -> (u32, u32, f32) {
    let s = m.scale.max(0.5);
    let gap = monitor::to_physical(EDGE_GAP, s);
    let (wk_l, wk_t, wk_r, wk_b) = (m.work.left + gap, m.work.top + gap, m.work.right - gap, m.work.bottom - gap);
    let min_w = monitor::to_physical(f64::from(PLAYER_MIN_W), s);
    let min_h = monitor::to_physical(f64::from(PLAYER_MIN_H), s);
    let mut r = start;
    // Horizontal borders: the edge-flush one is fixed (Left edge: w, Right edge: e).
    let move_w = dir.w && edge != DrawerEdge::Left;
    let move_e = dir.e && edge != DrawerEdge::Right;
    if move_w {
        r.left = (start.left + dx).clamp(wk_l, start.right - min_w);
    }
    if move_e {
        r.right = (start.right + dx).clamp(start.left + min_w, wk_r);
    }
    // Vertical borders: on the Top edge the top border is flush.
    let move_n = dir.n && edge != DrawerEdge::Top;
    if move_n {
        r.top = (start.top + dy).clamp(wk_t, start.bottom - min_h);
    }
    if dir.s {
        r.bottom = (start.bottom + dy).clamp(start.top + min_h, wk_b);
    }
    let (w_px, h_px) = (r.right - r.left, r.bottom - r.top);
    let (max_w, max_h) = max_card_logical(m);
    let w = (monitor::to_logical(w_px, s).round() as u32).clamp(PLAYER_MIN_W, max_w.max(PLAYER_MIN_W));
    let h = (monitor::to_logical(h_px, s).round() as u32).clamp(PLAYER_MIN_H, max_h.max(PLAYER_MIN_H));
    let (a, b) = along(edge, &r);
    let (lo, hi) = match edge {
        DrawerEdge::Left | DrawerEdge::Right => (wk_t, wk_b),
        DrawerEdge::Top => (wk_l, wk_r),
    };
    (w, h, pct_for_start(lo, hi, b - a, a))
}

/// Inverse of [`place_along`] for a span starting at `start`: the offset whose
/// placement puts it exactly there (the clamped ends map to 0 / 100 %).
pub fn pct_for_start(lo: i32, hi: i32, len: i32, start: i32) -> f32 {
    let free = (hi - lo - len).max(0);
    if free == 0 {
        return 50.0;
    }
    // place_along centres at lo + span·pct; solve centre = start + len/2.
    pct_for_centre(lo, hi, start + len / 2)
}

// ─────────────── free-floating ↔ magnetic edge-snap (pure, v3.1-Polish 2) ───────────────

/// A floating card dragged within this distance (logical px) of a snap edge docks to it.
pub const SNAP_IN_LOGICAL: f64 = 24.0;
/// A docked / snapped card must be pulled this far (logical px) off its edge to
/// float again (the 24 ↔ 36 px band is hysteresis: no jitter at the threshold).
pub const DETACH_OUT_LOGICAL: f64 = 36.0;

/// Where a header drag puts the card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoveTarget {
    /// Magnetically docked on `edge` at `pct` (card rect with the 8 px gap).
    Docked { edge: DrawerEdge, pct: f32, rect: RECT },
    /// Free-floating with its top-left at `(x, y)` (physical).
    Floating { rect: RECT, x: i32, y: i32 },
}

impl MoveTarget {
    pub fn rect(&self) -> RECT {
        match *self {
            Self::Docked { rect, .. } | Self::Floating { rect, .. } => rect,
        }
    }

    pub fn snap_edge(&self) -> Option<DrawerEdge> {
        match *self {
            Self::Docked { edge, .. } => Some(edge),
            Self::Floating { .. } => None,
        }
    }
}

/// The monitor under `pt`, else the nearest one, else the primary.
pub fn monitor_at(monitors: &[MonitorInfo], pt: POINT) -> Option<MonitorInfo> {
    if let Some(m) = monitors.iter().find(|m| m.contains_point(pt.x, pt.y)) {
        return Some(*m);
    }
    let dist = |m: &MonitorInfo| -> i64 {
        let dx = i64::from((m.rect.left - pt.x).max(pt.x - (m.rect.right - 1)).max(0));
        let dy = i64::from((m.rect.top - pt.y).max(pt.y - (m.rect.bottom - 1)).max(0));
        dx * dx + dy * dy
    };
    monitors.iter().min_by_key(|m| dist(m)).copied().or_else(|| monitors.iter().find(|m| m.primary).copied())
}

/// Edges of `m` a card may snap to: those where `m` is the outermost monitor
/// (an internal multi-monitor seam never snaps, and the docked card is placed
/// on exactly that monitor — see `target`).
pub fn snap_edges(monitors: &[MonitorInfo], m: &MonitorInfo) -> Vec<DrawerEdge> {
    [DrawerEdge::Left, DrawerEdge::Right, DrawerEdge::Top].into_iter().filter(|&e| outermost_monitor(monitors, e).is_some_and(|o| o.rect == m.rect)).collect()
}

/// 2D header drag with magnetic snap + hysteresis. `start_rect` / cursors are
/// physical; `(w_l, h_l)` is the card's logical size. The candidate follows
/// the cursor delta on the monitor under the cursor and is clamped into its
/// work area (always reachable). Within [`SNAP_IN_LOGICAL`] of a snap edge
/// (or [`DETACH_OUT_LOGICAL`] of the edge it is already snapped to) it docks
/// there at the matching `edge_offset_pct`; otherwise it floats.
pub fn resolve_move_drag(
    monitors: &[MonitorInfo],
    start_rect: RECT,
    start_cursor: POINT,
    cursor: POINT,
    was_snapped_edge: Option<DrawerEdge>,
    w_l: f64,
    h_l: f64,
) -> Option<MoveTarget> {
    let m = monitor_at(monitors, cursor)?;
    let (w, h) = card_size(&m, w_l, h_l);
    let (left, top) = (start_rect.left + cursor.x - start_cursor.x, start_rect.top + cursor.y - start_cursor.y);
    let cand = RECT { left, top, right: left + w, bottom: top + h };
    let s = m.scale.max(0.5);
    let wk = m.work;
    let dist = |e: DrawerEdge| -> f64 {
        let px = match e {
            DrawerEdge::Left => cand.left - wk.left,
            DrawerEdge::Right => wk.right - cand.right,
            DrawerEdge::Top => cand.top - wk.top,
        };
        monitor::to_logical(px, s)
    };
    let within = |e: DrawerEdge| dist(e) <= if was_snapped_edge == Some(e) { DETACH_OUT_LOGICAL } else { SNAP_IN_LOGICAL };
    let edges = snap_edges(monitors, &m);
    // Stay on the current edge while inside its (wider) band; else the closest edge in range.
    let edge = was_snapped_edge
        .filter(|e| edges.contains(e) && within(*e))
        .or_else(|| edges.iter().copied().filter(|&e| within(e)).min_by(|a, b| dist(*a).total_cmp(&dist(*b))));
    let clamped = clamp_into(cand, &wk);
    Some(match edge {
        Some(edge) => {
            let gap = monitor::to_physical(EDGE_GAP, s);
            let pct = match edge {
                DrawerEdge::Left | DrawerEdge::Right => pct_for_start(wk.top + gap, wk.bottom - gap, h, clamped.top),
                DrawerEdge::Top => pct_for_start(wk.left + gap, wk.right - gap, w, clamped.left),
            };
            MoveTarget::Docked { edge, pct, rect: card_rect(&m, edge, pct, w_l, h_l) }
        }
        None => MoveTarget::Floating { rect: clamped, x: clamped.left, y: clamped.top },
    })
}

/// Floating placement: `(x, y)` (physical top-left) on the monitor it falls
/// on (else the nearest live one — an unplugged monitor never strands the
/// window), clamped into that work area; no saved position → centred on the
/// primary. Returns the rect and that monitor's scale.
pub fn floating_rect(monitors: &[MonitorInfo], x: Option<i32>, y: Option<i32>, w_l: f64, h_l: f64) -> Option<(RECT, f64)> {
    let primary = monitors.iter().find(|m| m.primary).or(monitors.first()).copied()?;
    let (m, at) = match (x, y) {
        (Some(x), Some(y)) => (monitor_at(monitors, POINT { x: x + 16, y: y + 16 })?, Some((x, y))),
        _ => (primary, None),
    };
    let w = monitor::to_physical(w_l.max(1.0), m.scale).min((m.work.right - m.work.left).max(1));
    let h = monitor::to_physical(h_l.max(1.0), m.scale).min((m.work.bottom - m.work.top).max(1));
    let (x, y) = at.unwrap_or(((m.work.left + m.work.right - w) / 2, (m.work.top + m.work.bottom - h) / 2));
    Some((clamp_into(RECT { left: x, top: y, right: x + w, bottom: y + h }, &m.work), m.scale))
}

/// Free 8-direction resize of a floating window: `w` / `n` borders move the
/// top-left (the opposite border stays put), everything clamped to
/// `240 × 128` … the monitor work area. Returns the physical rect.
pub fn resize_floating(m: &MonitorInfo, dir: ResizeDir, start: RECT, dx: i32, dy: i32) -> RECT {
    let s = m.scale.max(0.5);
    let wk = m.work;
    let min_w = monitor::to_physical(f64::from(PLAYER_MIN_W), s);
    let min_h = monitor::to_physical(f64::from(PLAYER_MIN_H), s);
    let mut r = start;
    if dir.w {
        r.left = (start.left + dx).clamp(wk.left.min(start.right - min_w), start.right - min_w);
    }
    if dir.e {
        r.right = (start.right + dx).clamp(start.left + min_w, wk.right.max(start.left + min_w));
    }
    if dir.n {
        r.top = (start.top + dy).clamp(wk.top.min(start.bottom - min_h), start.bottom - min_h);
    }
    if dir.s {
        r.bottom = (start.bottom + dy).clamp(start.top + min_h, wk.bottom.max(start.top + min_h));
    }
    r
}

/// Logical size of a physical rect, clamped to the player bounds.
pub fn logical_size(r: &RECT, scale: f64) -> (u32, u32) {
    let s = scale.max(0.5);
    let w = (monitor::to_logical(r.right - r.left, s).round() as u32).clamp(PLAYER_MIN_W, PLAYER_MAX_W);
    let h = (monitor::to_logical(r.bottom - r.top, s).round() as u32).clamp(PLAYER_MIN_H, PLAYER_MAX_H);
    (w, h)
}

// ───────────────────────────── pill pixels (pure) ─────────────────────────────

/// Premultiplied BGRA pixels of an anti-aliased stadium (rounded pill) of
/// `w × h` in colour `(r, g, b)` at `alpha` (0–255), with a 1 px lighter rim.
pub fn pill_pixels(w: u32, h: u32, rgb: (u8, u8, u8), alpha: u8) -> Vec<u32> {
    let (wf, hf) = (f64::from(w), f64::from(h));
    let rad = wf.min(hf) / 2.0;
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            // Distance outside the stadium (negative inside).
            let cx = px.clamp(rad, wf - rad);
            let cy = py.clamp(rad, hf - rad);
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - rad;
            let cover = (0.5 - d).clamp(0.0, 1.0);
            let rim = if d > -1.2 { 1.0 } else { 0.0 };
            let a = (f64::from(alpha) * cover).round();
            let lift = |c: u8| -> f64 { f64::from(c) + (255.0 - f64::from(c)) * 0.25 * rim };
            let pm = |c: f64| -> u32 { (c * a / 255.0).round().clamp(0.0, 255.0) as u32 };
            let (r, g, b) = (pm(lift(rgb.0)), pm(lift(rgb.1)), pm(lift(rgb.2)));
            out.push(((a as u32) << 24) | (r << 16) | (g << 8) | b);
        }
    }
    out
}

// ───────────────────────────── runtime state ─────────────────────────────

#[derive(Debug, Clone, Copy)]
struct DragOp {
    kind: DragKind,
    start_cursor: POINT,
    start_card: RECT,
    mon: MonitorInfo,
    /// The card was floating when the drag began.
    floating: bool,
    /// Logical card size at drag start (header moves keep it).
    size_l: (f64, f64),
}

#[derive(Debug, Clone, Copy)]
struct Ctl {
    mm: ModeMachine,
    content_h: f64,
    /// Media Library open on a card smaller than 520 × 440: the temporary
    /// (logical) size it was grown to (dropped on close or once the user resizes).
    library: Option<(u32, u32)>,
    library_open: bool,
    ext_fullscreen: bool,
    pointer_inside: bool,
    dialog: bool,
    /// Live overrides during a header / corner drag (saved on release).
    live_pct: Option<f32>,
    live_size: Option<(u32, u32)>,
    /// Live physical placement during a header move / floating resize.
    live_rect: Option<(RECT, f64)>,
    /// Latest header-move result (docked on an edge, or floating).
    live_move: Option<MoveTarget>,
    drag: Option<DragOp>,
    /// Rect of the last placement (drag start, expanded restore).
    last_rect: Option<RECT>,
    /// v3.3: opened from the taskbar bar — the docked card sits above the
    /// taskbar next to this (physical screen) player-section rect until tucked,
    /// re-opened from the edge pill or dragged.
    taskbar_anchor: Option<RECT>,
}

impl Default for Ctl {
    fn default() -> Self {
        Self {
            mm: ModeMachine::default(),
            content_h: DEFAULT_CONTENT_H,
            library: None,
            library_open: false,
            ext_fullscreen: false,
            pointer_inside: false,
            dialog: false,
            live_pct: None,
            live_size: None,
            live_rect: None,
            live_move: None,
            drag: None,
            last_rect: None,
            taskbar_anchor: None,
        }
    }
}

static APP: OnceLock<AppHandle> = OnceLock::new();
static PLAYER: AtomicIsize = AtomicIsize::new(0);
static BACKDROP: AtomicIsize = AtomicIsize::new(0);
static PILL: AtomicIsize = AtomicIsize::new(0);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static PLAYING: AtomicBool = AtomicBool::new(false);
static MEM_LOW: AtomicBool = AtomicBool::new(true);
/// The floating window sits minimized on the taskbar (VISIBLE is false then).
static MINIMIZED: AtomicBool = AtomicBool::new(false);
/// Taskbar presence currently applied to the window (`wants_taskbar`).
static TASKBAR: AtomicBool = AtomicBool::new(false);
/// A taskbar style swap (hide → restyle → re-show) is in flight: window
/// events from it are not native minimize / restore.
static SYNCING_TASKBAR: AtomicBool = AtomicBool::new(false);
/// Last hotkey state posted to the shell thread: 0 unknown, 1 off, 2 on.
static HOTKEYS_POSTED: AtomicU8 = AtomicU8::new(0);
/// A minimized floating window that SW_HIDE parked (external fullscreen / disabled).
static PARKED_MIN: AtomicBool = AtomicBool::new(false);
static GRACE_GEN: AtomicU64 = AtomicU64::new(0);
/// v3.3: when a taskbar-anchored card was last tucked by blur — a click on
/// `[♫]` that caused that blur must not re-open it at once.
static ANCHOR_BLURRED_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
const RETOGGLE_GUARD: Duration = Duration::from_millis(350);
static CTL: Mutex<Option<Ctl>> = Mutex::new(None);
/// Monitors snapshot for the current header drag (enumerated once at `begin`).
static DRAG_MONS: Mutex<Vec<MonitorInfo>> = Mutex::new(Vec::new());

fn with_ctl<R>(f: impl FnOnce(&mut Ctl) -> R) -> R {
    let mut g = lock(&CTL);
    f(g.get_or_insert_with(Ctl::default))
}

fn ctl() -> Ctl {
    with_ctl(|c| *c)
}

fn player_cfg() -> PlayerConfig {
    state::get().map(|s| s.config().player).unwrap_or_default()
}

pub fn mode() -> WindowMode {
    ctl().mm.mode
}

pub fn is_playing() -> bool {
    PLAYING.load(Ordering::Acquire)
}

fn player_hwnd() -> Option<HWND> {
    let h = PLAYER.load(Ordering::Acquire);
    (h != 0).then(|| hwnd_from(h))
}

/// Our own window is in front, fullscreen (the shell hook must not treat it as an external game).
pub fn is_self_fullscreen() -> bool {
    if mode() != WindowMode::Fullscreen || !VISIBLE.load(Ordering::Acquire) {
        return false;
    }
    let Some(h) = player_hwnd() else { return false };
    // SAFETY: read-only query.
    let fg = unsafe { GetForegroundWindow() };
    fg == h
}

/// The mode as the WebView sees it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeView {
    pub mode: WindowMode,
    /// The card is pinned (or will return pinned).
    pub pinned: bool,
    pub visible: bool,
    /// The Media Library page is open (the card may be temporarily enlarged).
    pub library: bool,
    /// Free-floating window (live during a drag that detached / snapped).
    pub floating: bool,
    /// Floating window stays on top (the pin button while floating).
    pub always_on_top: bool,
    /// During a header drag: the edge the card is magnetically snapped to.
    pub snap_edge: Option<DrawerEdge>,
}

pub fn mode_view() -> ModeView {
    let c = ctl();
    let cfg = player_cfg();
    ModeView {
        mode: c.mm.mode,
        pinned: c.mm.wants_pinned(),
        visible: VISIBLE.load(Ordering::Acquire),
        library: c.library_open,
        floating: c.live_move.map(|t| t.snap_edge().is_none()).unwrap_or(cfg.floating),
        always_on_top: cfg.float_always_on_top,
        snap_edge: c.live_move.and_then(|t| t.snap_edge()),
    }
}

/// Monitor the card lives on: the window's own while floating, else the docking edge's outermost.
fn card_monitor(cfg: &PlayerConfig) -> Option<MonitorInfo> {
    if cfg.floating {
        if let Some(m) = player_hwnd().and_then(|h| monitor::monitor_of_window(hwnd_raw(h))) {
            return Some(m);
        }
    }
    outermost_monitor(&monitor::enumerate(), cfg.edge).or_else(monitor::primary)
}

/// Logical card size right now: a live drag size, else the library's temporary
/// size, else the custom / preset width × custom / reported content height.
fn card_logical(c: &Ctl, cfg: &PlayerConfig) -> (f64, f64) {
    if let Some((w, h)) = c.live_size {
        return (f64::from(w), f64::from(h));
    }
    if let Some((w, h)) = c.library {
        return (f64::from(w), f64::from(h));
    }
    (f64::from(cfg.card_width()), cfg.custom_height.map(f64::from).unwrap_or(c.content_h))
}

/// Size the Media Library page needs from a card of `(w, h)`: `None` when it
/// is already comfortable, else at least 520 × 440 (clamped to `max`).
pub fn library_size(w: f64, h: f64, max: (u32, u32)) -> Option<(u32, u32)> {
    if w >= f64::from(LIBRARY_MIN_W) && h >= f64::from(LIBRARY_MIN_H) {
        return None;
    }
    let lw = (w.round() as u32).max(LIBRARY_MIN_W).min(max.0.max(PLAYER_MIN_W));
    let lh = (h.round() as u32).max(LIBRARY_MIN_H).min(max.1.max(PLAYER_MIN_H));
    Some((lw, lh))
}

/// `app_drawer::place_strip` on a shared edge: the pill's rect (the drawer
/// strip is carved around it with a 16 px deadband); `None` when the player is
/// disabled, floating or on another edge (the strip keeps its full 80 % span).
pub fn same_edge_exclusion(m: &MonitorInfo, drawer_edge: DrawerEdge) -> Option<RECT> {
    let cfg = player_cfg();
    exclusion_for(&cfg, m, drawer_edge, edge_entry_enabled())
}

/// Pure core of [`same_edge_exclusion`] (no pill → no carve-out).
pub fn exclusion_for(cfg: &PlayerConfig, m: &MonitorInfo, drawer_edge: DrawerEdge, edge_entry: bool) -> Option<RECT> {
    (edge_entry && cfg.enabled && !cfg.floating && cfg.edge == drawer_edge).then(|| pill_rect(m, drawer_edge, cfg.edge_offset_pct))
}

static TOGGLE_HOTKEY: Mutex<Option<&'static str>> = Mutex::new(None);

/// The show / tuck hotkey actually registered (`Ctrl+Alt+M`, fallback `Ctrl+Alt+K`).
pub fn set_toggle_hotkey(label: Option<&'static str>) {
    *lock(&TOGGLE_HOTKEY) = label;
}

pub fn toggle_hotkey() -> Option<&'static str> {
    *lock(&TOGGLE_HOTKEY)
}

// ───────────────────────────── placement ─────────────────────────────

/// Where the card goes right now (`None` = hidden).
fn target(c: &Ctl, cfg: &PlayerConfig) -> Option<(RECT, f64)> {
    if !window_visible(cfg.enabled, c.mm.mode, c.ext_fullscreen) {
        return None;
    }
    if c.mm.mode.is_expanded() {
        let mon = player_hwnd().and_then(|h| monitor::monitor_of_window(hwnd_raw(h))).or_else(|| outermost_monitor(&monitor::enumerate(), cfg.edge))?;
        return Some((expanded_rect(&mon, c.mm.mode == WindowMode::Fullscreen), mon.scale));
    }
    if let Some(live) = c.live_rect {
        return Some(live);
    }
    let (w, h) = card_logical(c, cfg);
    if cfg.floating {
        return floating_rect(&monitor::enumerate(), cfg.float_x, cfg.float_y, w, h);
    }
    if let Some(anchor) = c.taskbar_anchor {
        let mid = POINT { x: (anchor.left + anchor.right) / 2, y: (anchor.top + anchor.bottom) / 2 };
        if let Some(mon) = monitor_at(&monitor::enumerate(), mid).or_else(monitor::primary) {
            let edge = crate::win32::taskbar_bar::taskbar_edge();
            return Some((card_rect_for_taskbar(&mon, anchor, edge, w, h), mon.scale));
        }
    }
    let mon = outermost_monitor(&monitor::enumerate(), cfg.edge).or_else(monitor::primary)?;
    let pct = c.live_pct.unwrap_or(cfg.edge_offset_pct);
    Some((card_rect(&mon, cfg.edge, pct, w, h), mon.scale))
}

/// Re-computes and applies the window placement (any thread). `activate`
/// takes the foreground (hotkey / tray / click); hover reveals never do.
fn apply(reason: &'static str, activate: bool) {
    let c = ctl();
    let cfg = player_cfg();
    let plan = target(&c, &cfg);
    if let Some((r, _)) = plan {
        with_ctl(|x| x.last_rect = Some(r));
    }
    let backdrop = backdrop_visible(c.mm.mode);
    let topmost = wants_topmost(&cfg, c.mm.mode);
    let taskbar = wants_taskbar(cfg.enabled, cfg.floating, c.ext_fullscreen);
    let hide = tuck_action(cfg.enabled, cfg.floating, c.ext_fullscreen);
    if let Some(app) = APP.get() {
        let r = app.run_on_main_thread(move || apply_on_main(Placement { plan, backdrop, topmost, taskbar, hide }, activate, reason));
        if let Err(e) = r {
            tracing::debug!("player apply dispatch failed: {e}");
        }
        let _ = app.emit_to(PLAYER_LABEL, EVT_MODE, mode_view_with(plan.is_some()));
    }
    post_pill();
    persist_pinned();
}

fn mode_view_with(visible: bool) -> ModeView {
    ModeView { visible, ..mode_view() }
}

fn persist_pinned() {
    let pinned = ctl().mm.wants_pinned();
    if crate::player_state::snapshot().pinned != pinned {
        crate::player_state::update(|s| s.pinned = pinned);
    }
}

fn apply_memory(app: &AppHandle) {
    let low = memory_low(VISIBLE.load(Ordering::Acquire), is_playing());
    if MEM_LOW.swap(low, Ordering::AcqRel) != low {
        webview_util::set_memory_level(app, PLAYER_LABEL, low);
    }
}

/// Everything `apply_on_main` needs (computed off the main thread).
#[derive(Debug, Clone, Copy)]
struct Placement {
    plan: Option<(RECT, f64)>,
    backdrop: bool,
    topmost: bool,
    taskbar: bool,
    hide: HideAction,
}

/// Main UI thread: taskbar button + Alt+Tab while floating; a plain tool
/// window (no taskbar button) while docked / disabled.
///
/// v3.1-Hotfix 1: the shell only honours an `WS_EX_APPWINDOW` ↔
/// `WS_EX_TOOLWINDOW` swap on a *hidden* window, and restyling a visible
/// transparent WebView2 window (plus `SWP_FRAMECHANGED`) froze its
/// composition surface grey. So: hide first (window + backdrop), swap the
/// extended style only — `WS_MINIMIZEBOX` is set once in `init`, `GWL_STYLE`
/// and `SWP_FRAMECHANGED` are never touched here — and return `true` so
/// `apply_on_main` re-shows it (VISIBLE is false then).
fn sync_taskbar_on_main(app: &AppHandle, hwnd: HWND, want: bool, bd: isize) -> bool {
    if TASKBAR.swap(want, Ordering::AcqRel) == want {
        return false;
    }
    SYNCING_TASKBAR.store(true, Ordering::Release);
    // SAFETY: read-only query on our own window (minimized windows count as visible).
    let was_vis = unsafe { IsWindowVisible(hwnd) }.as_bool();
    if was_vis {
        acrylic::hide_backdrop(bd);
        // SAFETY: synchronous show-state change on our own window, on its owning thread.
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        VISIBLE.store(false, Ordering::Release);
    }
    // SAFETY: extended-style edit on our own (now hidden) window, on its owning thread.
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let (app_w, tool_w) = (WS_EX_APPWINDOW.0 as isize, WS_EX_TOOLWINDOW.0 as isize);
        let ex = if want { (ex | app_w) & !tool_w } else { (ex | tool_w) & !app_w };
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
    }
    if let Some(win) = app.get_webview_window(PLAYER_LABEL) {
        let _ = win.set_skip_taskbar(!want);
    }
    tracing::info!(
        "mini-player taskbar presence: {}{}",
        if want { "on (floating window: taskbar button, Alt+Tab, native minimize)" } else { "off (tool window)" },
        if was_vis { " (hidden for the style swap, re-shown by placement)" } else { "" }
    );
    was_vis
}

/// Main UI thread: position, backdrop, show / hide / minimize, memory level.
fn apply_on_main(p: Placement, activate: bool, reason: &'static str) {
    let (Some(hwnd), Some(app)) = (player_hwnd(), APP.get()) else { return };
    let Placement { plan, backdrop, topmost, taskbar, hide } = p;
    let bd = BACKDROP.load(Ordering::Acquire);
    // Restyle while hidden (see `sync_taskbar_on_main`); placement re-shows it.
    let restyled = sync_taskbar_on_main(app, hwnd, taskbar, bd);
    // Leaving floating while minimized: bring it back out of the taskbar first.
    if !taskbar && MINIMIZED.load(Ordering::Acquire) && plan.is_some() {
        MINIMIZED.store(false, Ordering::Release);
        // SAFETY: show-state change on our own window, on its owning thread.
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }
    match plan {
        None => {
            let was_visible = VISIBLE.swap(false, Ordering::AcqRel) || restyled;
            let was_min = MINIMIZED.load(Ordering::Acquire);
            let playing = if is_playing() { ", still playing (memory NORMAL)" } else { "" };
            match hide {
                HideAction::MinimizeToTaskbar if was_visible && !was_min => {
                    MINIMIZED.store(true, Ordering::Release);
                    // SAFETY: async show-state change on our own window.
                    unsafe {
                        let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
                    }
                    acrylic::hide_backdrop(bd);
                    tracing::info!("mini-player minimized to the taskbar ({reason}){playing}");
                }
                HideAction::MinimizeToTaskbar if !was_visible && !was_min && PARKED_MIN.swap(false, Ordering::AcqRel) => {
                    // Was minimized before an external fullscreen app / disable parked it:
                    // back onto the taskbar, still minimized (never silently lost).
                    MINIMIZED.store(true, Ordering::Release);
                    // SAFETY: async show-state change on our own window.
                    unsafe {
                        let _ = ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE);
                    }
                    tracing::info!("mini-player back on the taskbar, minimized ({reason})");
                }
                HideAction::MinimizeToTaskbar => {}
                HideAction::HideWindow if was_visible || was_min => {
                    PARKED_MIN.store(was_min, Ordering::Release);
                    MINIMIZED.store(false, Ordering::Release);
                    // SAFETY: async show-state change on our own window.
                    unsafe {
                        let _ = ShowWindowAsync(hwnd, SW_HIDE);
                    }
                    acrylic::hide_backdrop(bd);
                    tracing::info!("mini-player tucked ({reason}): SW_HIDE{playing}");
                }
                HideAction::HideWindow => {}
            }
        }
        Some((r, scale)) => {
            // Restoring a minimized floating window (toggle / tray / pin of state).
            // SAFETY: read-only query + show-state change on our own window.
            if MINIMIZED.swap(false, Ordering::AcqRel) || unsafe { IsIconic(hwnd) }.as_bool() {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                VISIBLE.store(false, Ordering::Release);
                tracing::info!("mini-player restored from the taskbar ({reason})");
            }
            // Floating + "always on top" off: the normal z-band (HWND_NOTOPMOST clears WS_EX_TOPMOST).
            let band = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
            // Demote the backdrop out of the topmost band *before* the player moves,
            // so it can never sit above the player. It is never given HWND_TOPMOST:
            // `sync_backdrop` (insert-after the player) carries it into the band.
            // Async like `sync_backdrop`: both run in order on the backdrop's thread.
            if backdrop && bd != 0 && backdrop_band(topmost) == BackdropBand::DemoteThenFollow {
                // SAFETY: z-band change on our own backdrop window.
                unsafe {
                    let _ = SetWindowPos(hwnd_from(bd), Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS);
                }
            }
            // Twice: a cross-monitor move can trigger WM_DPICHANGED, whose suggested rect would resize us.
            for _ in 0..2 {
                // SAFETY: our own window, on its owning thread.
                unsafe {
                    let _ = SetWindowPos(hwnd, Some(band), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
                }
            }
            webview_util::sync_webview_scale_for(app, PLAYER_LABEL, scale, "player-place");
            // Show the player in its band first (synchronously: we are on its
            // owning thread), *then* slot the backdrop right behind it.
            let was = VISIBLE.swap(true, Ordering::AcqRel);
            if activate {
                // SAFETY: show our own window; activation gives it keyboard focus.
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                app_drawer::force_foreground(hwnd);
                if let Some(win) = app.get_webview_window(PLAYER_LABEL) {
                    let _ = win.set_focus();
                }
            } else if !was {
                // SAFETY: synchronous show-state change on our own window (no activation).
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
            if backdrop {
                acrylic::sync_backdrop(bd, hwnd_raw(hwnd), acrylic::inset_rect(&r, scale));
            } else {
                acrylic::hide_backdrop(bd);
            }
            if !was {
                tracing::info!("mini-player shown ({reason}, {:?}) at ({}, {}) {}x{} px (scale {scale:.2})", mode(), r.left, r.top, r.right - r.left, r.bottom - r.top);
            }
        }
    }
    SYNCING_TASKBAR.store(false, Ordering::Release);
    apply_memory(app);
    sync_taskbar_bar();
}

/// v3.2: the taskbar bar's `[♫]` accent dash mirrors "player on screen".
fn sync_taskbar_bar() {
    super::taskbar_bar::set_player_open(VISIBLE.load(Ordering::Acquire) && !MINIMIZED.load(Ordering::Acquire));
}

fn set_mode(target: WindowMode, reason: &'static str, activate: bool) {
    let changed = with_ctl(|c| {
        let before = c.mm;
        c.mm.set(target);
        if target == WindowMode::Tucked {
            c.taskbar_anchor = None;
        }
        if target != WindowMode::Peeked {
            GRACE_GEN.fetch_add(1, Ordering::AcqRel);
        }
        before != c.mm
    });
    if changed {
        tracing::info!("mini-player mode -> {target:?} ({reason})");
    }
    apply(reason, activate);
}

/// Arms the one-shot leave-grace (superseded by any newer arm / pointer entry).
fn arm_grace(after: Duration) {
    let gen = GRACE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(after).await;
        if GRACE_GEN.load(Ordering::Acquire) != gen {
            return;
        }
        let c = ctl();
        if grace_tucks(c.mm.mode, player_cfg().floating, c.pointer_inside, c.dialog, c.drag.is_some()) {
            if cursor_in_docked_zone() {
                // Resting on the edge gap / pill spot beside the card: tucking would put
                // the pill under the cursor and re-peek. Check again after another grace
                // (runs only while Peeked with the pointer outside the WebView).
                arm_grace(LEAVE_GRACE);
            } else {
                set_mode(WindowMode::Tucked, "leave grace", false);
            }
        }
    });
}

/// Runtime: the cursor is on the docked card's extended hover zone or pill spot.
fn cursor_in_docked_zone() -> bool {
    let cfg = player_cfg();
    if cfg.floating {
        return false;
    }
    let c = ctl();
    let Some(card) = c.last_rect else { return false };
    let mut pt = POINT::default();
    // SAFETY: plain cursor query.
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return false;
    }
    if let Some(anchor) = c.taskbar_anchor {
        // Above the taskbar: no screen-edge zone — the card or the bar's player section.
        return pt_in(&card, pt) || pt_in(&anchor, pt);
    }
    let Some(mon) = outermost_monitor(&monitor::enumerate(), cfg.edge).or_else(monitor::primary) else { return false };
    cursor_keeps_peeked(pt, card, cfg.edge, cfg.edge_offset_pct, &mon)
}

// ───────────────────────────── public API ─────────────────────────────

/// Setup (main thread): tool-window + topmost styles, hidden + memory LOW.
pub fn init(app: &AppHandle) -> Result<(), String> {
    let win = app.get_webview_window(PLAYER_LABEL).ok_or("mini-player window missing")?;
    let hwnd = HWND(win.hwnd().map_err(|e| format!("player hwnd: {e}"))?.0);
    // SAFETY: style edits on our own window (never in the taskbar / Alt+Tab).
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let ex = (ex | (WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) as isize) & !(WS_EX_APPWINDOW.0 as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        // Static minimize box (no chrome on a frameless window): lets a floating
        // window minimize to its taskbar button; never toggled at runtime.
        let st = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, st | WS_MINIMIZEBOX.0 as isize);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        let _ = ShowWindowAsync(hwnd, SW_HIDE);
    }
    PLAYER.store(hwnd_raw(hwnd), Ordering::Release);
    let _ = APP.set(app.clone());
    {
        let cfg = player_cfg();
        sync_taskbar_on_main(app, hwnd, wants_taskbar(cfg.enabled, cfg.floating, false), BACKDROP.load(Ordering::Acquire));
        SYNCING_TASKBAR.store(false, Ordering::Release);
    }
    win.on_window_event(|ev| match ev {
        tauri::WindowEvent::Focused(false) => on_blur(),
        tauri::WindowEvent::Focused(true) | tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Moved(_) => on_native_show_state(),
        _ => {}
    });
    webview_util::install_process_failed_handler(&win);
    let scale = monitor::primary().map(|m| m.scale).unwrap_or(1.0);
    webview_util::log_dpi_awareness(PLAYER_LABEL, scale);
    webview_util::sync_webview_scale_for(app, PLAYER_LABEL, scale, "player startup");
    webview_util::set_memory_level(app, PLAYER_LABEL, true);
    MEM_LOW.store(true, Ordering::Release);
    let cfg = player_cfg();
    // The shell thread registers the startup hotkeys from this same config.
    HOTKEYS_POSTED.store(if cfg.enabled && cfg.hotkeys_enabled { 2 } else { 1 }, Ordering::Release);
    let pinned = crate::player_state::snapshot().pinned;
    with_ctl(|c| {
        // A floating window always comes back as a (non-tucking) window.
        if pinned || cfg.floating {
            c.mm.tuck_return = WindowMode::Pinned;
        }
    });
    tracing::info!(
        "mini-player ready: hidden (SW_HIDE) + memory LOW, player-backdrop {}, enabled={}, {}, {:?}{}",
        if BACKDROP.load(Ordering::Acquire) != 0 { "created" } else { "missing" },
        cfg.enabled,
        if cfg.floating {
            format!("floating at ({}, {}) on top={}", cfg.float_x.unwrap_or_default(), cfg.float_y.unwrap_or_default(), cfg.float_always_on_top)
        } else {
            format!("docked {:?} edge @ {:.0}%", cfg.edge, cfg.edge_offset_pct)
        },
        cfg.size_preset,
        if pinned { " (pinned card restores once the UI is ready)" } else { "" }
    );
    Ok(())
}

/// Main thread (window events): Windows minimized / restored the floating
/// window itself — its taskbar button, Win+D, Alt+Tab. Mirrors that into the
/// mode machine without fighting it (no SW_* calls here).
fn on_native_show_state() {
    if SYNCING_TASKBAR.load(Ordering::Acquire) {
        return; // our own hide → restyle → show, not the user minimizing
    }
    let Some(hwnd) = player_hwnd() else { return };
    // SAFETY: read-only query on our own window.
    let iconic = unsafe { IsIconic(hwnd) }.as_bool();
    let was_min = MINIMIZED.load(Ordering::Acquire);
    if iconic == was_min || !TASKBAR.load(Ordering::Acquire) {
        return;
    }
    if iconic {
        MINIMIZED.store(true, Ordering::Release);
        VISIBLE.store(false, Ordering::Release);
        acrylic::hide_backdrop(BACKDROP.load(Ordering::Acquire));
        with_ctl(|c| c.mm.minimized_natively());
        sync_taskbar_bar();
        tracing::info!("mini-player minimized natively (taskbar / Win+D){}", if is_playing() { ", still playing (memory NORMAL)" } else { "" });
        if let Some(app) = APP.get() {
            apply_memory(app);
            let _ = app.emit_to(PLAYER_LABEL, EVT_MODE, mode_view());
        }
    } else {
        MINIMIZED.store(false, Ordering::Release);
        with_ctl(|c| c.mm.restored_natively());
        tracing::info!("mini-player restored natively (taskbar / Alt+Tab)");
        // Re-place: backdrop right behind it in the right z-band, memory NORMAL.
        apply("native restore", false);
    }
}

/// The WebView mounted: a card that was pinned at exit comes back (paused).
pub fn on_ready() {
    static ONCE: AtomicBool = AtomicBool::new(false);
    if ONCE.swap(true, Ordering::AcqRel) {
        return;
    }
    let cfg = player_cfg();
    if cfg.enabled && crate::player_state::snapshot().pinned && mode() == WindowMode::Tucked {
        set_mode(WindowMode::Pinned, "restore pinned", false);
    }
}

fn on_blur() {
    let c = ctl();
    // A peeked card that had focus (hotkey / click) tucks once focus leaves it,
    // unless the pointer is still on it or a native dialog took the focus.
    if c.mm.mode == WindowMode::Peeked && !player_cfg().floating && !c.pointer_inside && !c.dialog && c.drag.is_none() && !cursor_in_docked_zone() {
        if c.taskbar_anchor.is_some() {
            *lock(&ANCHOR_BLURRED_AT) = Some(std::time::Instant::now());
        }
        set_mode(WindowMode::Tucked, "blur", false);
    }
}

pub fn set_backdrop(h: isize) {
    BACKDROP.store(h, Ordering::Release);
}

/// WebView reported its natural content height (logical px).
pub fn set_content_height(h: u32) {
    let h = f64::from(h.clamp(PLAYER_MIN_H, PLAYER_MAX_H));
    let changed = with_ctl(|c| {
        let ch = (c.content_h - h).abs() > 0.5;
        c.content_h = h;
        ch
    });
    if changed && VISIBLE.load(Ordering::Acquire) && !mode().is_expanded() {
        apply("content height", false);
    }
}

pub fn pointer_enter() {
    with_ctl(|c| c.pointer_inside = true);
    GRACE_GEN.fetch_add(1, Ordering::AcqRel);
}

pub fn pointer_leave() {
    let m = with_ctl(|c| {
        c.pointer_inside = false;
        c.mm.mode
    });
    if m == WindowMode::Peeked {
        arm_grace(LEAVE_GRACE);
    }
}

/// `true` while a native picker owned by the player is open (no auto-tuck).
pub fn set_dialog_open(open: bool) {
    with_ctl(|c| c.dialog = open);
    if !open && mode() == WindowMode::Peeked && !ctl().pointer_inside {
        arm_grace(LEAVE_GRACE);
    }
}

/// Pin button: docked → Pinned vs Peeked (auto-hide); floating → "always on top".
pub fn set_pinned(pinned: bool) {
    if player_cfg().floating {
        let Some(shared) = state::get() else { return };
        match shared.update_config(|c| {
            c.player.float_always_on_top = pinned;
            Ok(())
        }) {
            Ok((_, cfg)) => {
                tracing::info!("floating mini-player: always on top = {pinned}");
                on_config_changed(&cfg.player);
            }
            Err(e) => tracing::warn!("saving always-on-top failed: {e}"),
        }
        return;
    }
    let m = mode();
    if pinned {
        set_mode(WindowMode::Pinned, "pin", false);
    } else if m == WindowMode::Pinned {
        set_mode(WindowMode::Peeked, "unpin", false);
        if !ctl().pointer_inside {
            arm_grace(LEAVE_GRACE);
        }
    }
}

/// `"tucked" | "peeked" | "pinned" | "maximized" | "fullscreen"`.
pub fn set_window_mode(m: WindowMode) {
    let activate = m.is_expanded();
    set_mode(m, "ui", activate);
}

pub fn restore_from_expanded() {
    let changed = with_ctl(|c| {
        let before = c.mm.mode;
        c.mm.restore_from_expanded();
        before != c.mm.mode
    });
    if changed {
        tracing::info!("mini-player restored -> {:?}", mode());
        apply("restore", false);
    }
}

/// Tray / `Ctrl+Alt+M` / command: tucked ↔ last card mode (activated when shown).
pub fn toggle_visibility() {
    let cfg = player_cfg();
    if !cfg.enabled {
        tracing::info!("mini-player is disabled; opening Settings");
        app_drawer::open(app_drawer::Trigger::Settings, None);
        return;
    }
    let m = with_ctl(|c| {
        if cfg.floating {
            c.mm.tuck_return = WindowMode::Pinned;
        }
        c.mm.toggle()
    });
    tracing::info!("mini-player toggled -> {m:?}{}", if cfg.floating { " (floating window)" } else { "" });
    GRACE_GEN.fetch_add(1, Ordering::AcqRel);
    apply("toggle", m != WindowMode::Tucked);
}

/// v3.3: `[♫]` / the player pill on the taskbar bar (any thread). Docked:
/// toggles the card directly above the taskbar, aligned with `anchor_px`
/// (the bar's player section, physical screen px). Floating: `toggle_visibility`.
pub fn toggle_from_taskbar(anchor_px: RECT) {
    let cfg = player_cfg();
    if !cfg.enabled || cfg.floating {
        toggle_visibility();
        return;
    }
    if mode() != WindowMode::Tucked {
        set_mode(WindowMode::Tucked, "taskbar bar", false);
        return;
    }
    if lock(&ANCHOR_BLURRED_AT).take().is_some_and(|t| t.elapsed() < RETOGGLE_GUARD) {
        tracing::debug!("mini-player: taskbar click right after a blur-tuck; staying tucked");
        return;
    }
    let back = with_ctl(|c| {
        c.taskbar_anchor = Some(anchor_px);
        c.mm.tuck_return
    });
    GRACE_GEN.fetch_add(1, Ordering::AcqRel);
    tracing::info!("mini-player opened from the taskbar bar -> {back:?} (above the taskbar)");
    set_mode(back, "taskbar bar", true);
}

/// Hover / drag reveal from the edge pill (never activates).
pub fn peek_from_pill(reason: &'static str, grace: Duration) {
    let (cfg, c) = (player_cfg(), ctl());
    if !pill_hover_peeks(cfg.enabled, cfg.floating, c.mm.mode, c.ext_fullscreen, edge_entry_enabled()) {
        return; // already open (or parked): no set_mode, no apply, no grace re-arm
    }
    with_ctl(|c| c.taskbar_anchor = None);
    set_mode(WindowMode::Peeked, reason, false);
    if mode() == WindowMode::Peeked && !ctl().pointer_inside {
        arm_grace(grace);
    }
}

/// Click on the pill: show and focus.
pub fn open_from_pill() {
    with_ctl(|c| c.taskbar_anchor = None);
    if mode() == WindowMode::Tucked {
        let back = ctl().mm.tuck_return;
        set_mode(back, "pill click", true);
    } else {
        apply("pill click", true);
    }
}

/// The playing indicator (pill glow, memory level). Event-driven from the WebView.
pub fn set_playing(playing: bool) {
    if PLAYING.swap(playing, Ordering::AcqRel) == playing {
        return;
    }
    tracing::debug!("mini-player {}", if playing { "playing" } else { "paused" });
    post_pill();
    if let Some(app) = APP.get() {
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || apply_memory(&app2));
    }
}

/// Shell thread: an external fullscreen app came / went (ours is exempt — see `is_self_fullscreen`).
pub fn set_external_fullscreen(ext: bool) {
    let changed = with_ctl(|c| std::mem::replace(&mut c.ext_fullscreen, ext) != ext);
    if !changed {
        return;
    }
    tracing::info!("mini-player: external fullscreen app {}{}", if ext { "in front (card + pill parked" } else { "gone (restored" }, if is_playing() { ", audio keeps playing)" } else { ")" });
    if ext && mode() == WindowMode::Peeked {
        with_ctl(|c| c.mm.set(WindowMode::Tucked));
    }
    apply("fullscreen app", false);
}

/// Config changed (Settings / the player's own controls).
pub fn on_config_changed(cfg: &PlayerConfig) {
    if let Some(app) = APP.get() {
        let _ = app.emit_to(PLAYER_LABEL, EVT_CONFIG, cfg);
        let _ = app.emit_to(app_drawer::DRAWER_LABEL, EVT_CONFIG, cfg);
    }
    if let Some(s) = state::get() {
        let want = cfg.enabled && cfg.hotkeys_enabled;
        let last = match HOTKEYS_POSTED.swap(if want { 2 } else { 1 }, Ordering::AcqRel) {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        };
        if hotkeys_need_reapply(last, want) {
            s.post_shell(WM_APP_PLAYER_HOTKEYS);
        }
        // Edge / offset / enabled may have moved the pill: re-carve the drawer strip too.
        s.post_shell(app_drawer::WM_APP_STRIP);
    }
    if !cfg.enabled {
        if let Some(app) = APP.get() {
            let _ = app.emit_to(PLAYER_LABEL, EVT_HOTKEY, "pause");
        }
        with_ctl(|c| c.mm.set(WindowMode::Tucked));
    }
    apply("config", false);
}

/// Global hotkey (shell thread).
pub fn on_hotkey(action: &'static str) {
    if !player_cfg().enabled {
        return;
    }
    if action == "toggle" {
        toggle_visibility();
        return;
    }
    tracing::debug!("player hotkey: {action}");
    if let Some(app) = APP.get() {
        let _ = app.emit_to(PLAYER_LABEL, EVT_HOTKEY, action);
    }
}

/// Media Library opened / closed. Opening on a card smaller than 520 × 440
/// grows it temporarily; closing restores the card — unless the user resized
/// while the library was open (that size was saved and stays).
pub fn set_library_open(open: bool) {
    let cfg = player_cfg();
    let max = card_monitor(&cfg).map(|m| max_card_logical(&m)).unwrap_or((PLAYER_MAX_W, PLAYER_MAX_H));
    let changed = with_ctl(|c| {
        let before = (c.library_open, c.library);
        c.library_open = open;
        c.library = if open {
            let (w, h) = (f64::from(cfg.card_width()), cfg.custom_height.map(f64::from).unwrap_or(c.content_h));
            library_size(w, h, max)
        } else {
            None
        };
        before != (c.library_open, c.library)
    });
    if changed {
        tracing::info!("mini-player: media library {}{}", if open { "opened" } else { "closed" }, ctl().library.map(|(w, h)| format!(" (card grown to {w}x{h})")).unwrap_or_default());
        if mode().is_card() {
            apply("library", false);
        } else if let Some(app) = APP.get() {
            let _ = app.emit_to(PLAYER_LABEL, EVT_MODE, mode_view());
        }
    }
}

/// Header drag (`"move"`) / border or corner resize (`"n"` … `"sw"`) in Peeked,
/// Pinned **and** floating, driven by the WebView's pointer events; the cursor
/// is read natively (physical px).
///
/// * **Move** (v3.1-Polish 2): free 2D movement with magnetic edge-snap —
///   [`resolve_move_drag`] docks within 24 px of a snap edge and only lets go
///   past 36 px (hysteresis), so a docked card can slide along its edge or be
///   pulled off into a floating window, and a floating window snaps back.
///   `snapEdge` on [`ModeView`] drives the WebView's edge glow.
/// * **Resize**: docked cards keep the edge-flush border fixed; floating
///   windows resize from all 8 borders / corners ([`resize_floating`]).
///
/// The leave-grace is paused while a drag is active; on `end` the result is
/// saved to `drawer_config.json` and the pill + drawer strip are re-placed.
pub fn drag(phase: &str, kind: &str) {
    let mut pt = POINT::default();
    // SAFETY: out-param.
    let _ = unsafe { GetCursorPos(&mut pt) };
    let cfg = player_cfg();
    match phase {
        "begin" => {
            let Some(kind) = DragKind::parse(kind) else { return };
            let c = ctl();
            if !c.mm.mode.is_card() || !VISIBLE.load(Ordering::Acquire) {
                return;
            }
            let Some(rect) = c.last_rect else { return };
            let mons = monitor::enumerate();
            let mon = if cfg.floating {
                monitor_at(&mons, POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 })
            } else {
                outermost_monitor(&mons, cfg.edge)
            };
            let Some(mon) = mon else { return };
            let size_l = (monitor::to_logical(rect.right - rect.left, mon.scale), monitor::to_logical(rect.bottom - rect.top, mon.scale));
            let op = DragOp { kind, start_cursor: pt, start_card: rect, mon, floating: cfg.floating, size_l };
            *lock(&DRAG_MONS) = mons;
            with_ctl(|c| c.drag = Some(op));
            GRACE_GEN.fetch_add(1, Ordering::AcqRel);
        }
        "move" => {
            let Some(op) = ctl().drag else { return };
            match op.kind {
                DragKind::Move => {
                    let mons = lock(&DRAG_MONS).clone();
                    let was = match ctl().live_move {
                        Some(t) => t.snap_edge(),
                        None => (!op.floating).then_some(cfg.edge),
                    };
                    let Some(t) = resolve_move_drag(&mons, op.start_card, op.start_cursor, pt, was, op.size_l.0, op.size_l.1) else { return };
                    let scale = monitor_at(&mons, pt).map(|m| m.scale).unwrap_or(op.mon.scale);
                    let before = ctl().live_move.map(|x| x.snap_edge());
                    with_ctl(|c| {
                        c.live_move = Some(t);
                        c.live_rect = Some((t.rect(), scale));
                    });
                    if before != Some(t.snap_edge()) {
                        match t.snap_edge() {
                            Some(e) => tracing::debug!("mini-player drag: magnetic snap -> {e:?}"),
                            None => tracing::debug!("mini-player drag: floating"),
                        }
                    }
                }
                DragKind::Resize(dir) if op.floating => {
                    let r = resize_floating(&op.mon, dir, op.start_card, pt.x - op.start_cursor.x, pt.y - op.start_cursor.y);
                    with_ctl(|c| {
                        c.live_size = Some(logical_size(&r, op.mon.scale));
                        c.live_rect = Some((r, op.mon.scale));
                    });
                }
                DragKind::Resize(dir) => {
                    let (w, h, pct) = resize_card(&op.mon, cfg.edge, dir, op.start_card, pt.x - op.start_cursor.x, pt.y - op.start_cursor.y);
                    with_ctl(|c| {
                        c.live_size = Some((w, h));
                        c.live_pct = Some(pct);
                    });
                }
            }
            apply("drag", false);
        }
        _ => {
            let (op, pct, size, rect, moved) = with_ctl(|c| {
                let r = (c.drag.take(), c.live_pct.take(), c.live_size.take(), c.live_rect.take(), c.live_move.take());
                if r.2.is_some() {
                    // A manual resize while the library is open is the user's size now.
                    c.library = None;
                }
                r
            });
            lock(&DRAG_MONS).clear();
            let Some(op) = op else { return };
            // A move / resize puts the card back under the user's own placement.
            with_ctl(|c| c.taskbar_anchor = None);
            let Some(shared) = state::get() else { return };
            let saved = shared.update_config(|c| {
                let p = &mut c.player;
                match moved {
                    Some(MoveTarget::Docked { edge, pct, .. }) => {
                        p.floating = false;
                        p.edge = edge;
                        p.edge_offset_pct = clamp_offset_pct(pct);
                    }
                    Some(MoveTarget::Floating { x, y, .. }) => {
                        p.floating = true;
                        p.float_x = Some(x);
                        p.float_y = Some(y);
                    }
                    None => {}
                }
                if op.floating && moved.is_none() {
                    if let Some((r, _)) = rect {
                        p.float_x = Some(r.left);
                        p.float_y = Some(r.top);
                    }
                }
                if !op.floating {
                    if let Some(v) = pct {
                        p.edge_offset_pct = clamp_offset_pct(v);
                    }
                }
                if let Some((w, h)) = size {
                    p.custom_width = Some(w);
                    p.custom_height = Some(h);
                }
                p.sanitize();
                Ok(())
            });
            let Ok((_, cfg)) = saved.inspect_err(|e| tracing::warn!("saving player position failed: {e}")) else { return };
            let p = &cfg.player;
            if p.floating != op.floating {
                tracing::info!(
                    "mini-player {}",
                    if p.floating { format!("detached -> floating at ({}, {})", p.float_x.unwrap_or_default(), p.float_y.unwrap_or_default()) } else { format!("snapped -> docked {:?} edge @ {:.1}%", p.edge, p.edge_offset_pct) }
                );
                // Floating windows stay open (Pinned); a window that just snapped
                // becomes a magnetic auto-hide card (Peeked) — 📌 still pins it.
                let next = mode_after_placement_change(p.floating);
                with_ctl(|c| {
                    c.mm.set(next);
                    c.mm.tuck_return = next;
                });
                if !p.floating {
                    // The cursor usually still sits on the freshly snapped card: keep it
                    // "inside" so the taskbar hide → show swap can't fake a pointer-leave.
                    // Already outside → the grace below tucks it cleanly.
                    let on_card = target(&ctl(), p).is_some_and(|(r, _)| {
                        let mut pt = POINT::default();
                        // SAFETY: plain cursor query.
                        unsafe { GetCursorPos(&mut pt) }.is_ok() && pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
                    });
                    with_ctl(|c| c.pointer_inside = on_card);
                }
            } else if p.floating {
                tracing::info!("floating mini-player at ({}, {}) {:?}x{:?}", p.float_x.unwrap_or_default(), p.float_y.unwrap_or_default(), p.custom_width, p.custom_height);
            } else {
                tracing::info!("mini-player moved/resized: {:?} {:.1}% {:?}x{:?}", p.edge, p.edge_offset_pct, p.custom_width, p.custom_height);
            }
            on_config_changed(p);
            let c = ctl();
            if !p.floating && c.mm.mode == WindowMode::Peeked && !c.pointer_inside {
                arm_grace(LEAVE_GRACE);
            }
        }
    }
}

// ───────────────────────────── edge pill (shell thread) ─────────────────────────────

fn post_pill() {
    if let Some(s) = state::get() {
        s.post_shell(WM_APP_PILL);
    }
}

unsafe extern "system" fn pill_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            // SAFETY: our own window's user data / tracking request.
            unsafe {
                if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 0 {
                    let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_HOVER | TME_LEAVE, hwndTrack: hwnd, dwHoverTime: HOVER_MS };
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
            let (cfg, c) = (player_cfg(), ctl());
            if shell_ops::is_fullscreen_active() {
                tracing::debug!("player pill hover ignored: fullscreen app");
            } else if pill_hover_peeks(cfg.enabled, cfg.floating, c.mm.mode, c.ext_fullscreen, edge_entry_enabled()) {
                peek_from_pill("pill hover", LEAVE_GRACE);
            } else {
                tracing::debug!("player pill hover ignored: card already open ({:?})", c.mm.mode);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            // SAFETY: our own window's user data.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            open_from_pill();
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // SAFETY: default processing.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Shell thread: creates the (hidden) pill, then places it from config.
pub fn create_pill() {
    let class = WideString::new("FluentOSPlayerEdge");
    // SAFETY: class registration + window creation on the calling (pumping) thread.
    let created = unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(pill_proc),
            hInstance: hinst.into(),
            lpszClassName: class.pcwstr(),
            hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class.pcwstr(),
            WideString::new("FluentOS Player Edge").pcwstr(),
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
            PILL.store(hwnd_raw(h), Ordering::Release);
            tracing::info!("FluentOSPlayerEdge created");
            place_pill();
        }
        Err(e) => tracing::error!("player edge pill creation failed: {e}; tray + hotkey still open the player"),
    }
}

pub fn pill_hwnd() -> Option<HWND> {
    let h = PILL.load(Ordering::Acquire);
    (h != 0).then(|| hwnd_from(h))
}

pub fn destroy_pill() {
    let h = PILL.swap(0, Ordering::AcqRel);
    if h != 0 {
        // SAFETY: created on this (shell) thread.
        let _ = unsafe { DestroyWindow(hwnd_from(h)) };
    }
}

/// Win11 accent (`DwmGetColorizationColor`), else Fluent blue.
fn accent_rgb() -> (u8, u8, u8) {
    let (mut c, mut opaque) = (0u32, windows::core::BOOL(0));
    // SAFETY: out-params.
    if unsafe { DwmGetColorizationColor(&mut c, &mut opaque) }.is_ok() && c != 0 {
        return (((c >> 16) & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, (c & 0xFF) as u8);
    }
    (0x4C, 0xC2, 0xFF)
}

/// Paints `px` (premultiplied BGRA) into the layered pill at `r` (shell thread).
fn paint_pill(hwnd: HWND, r: RECT, px: &[u32]) {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 || px.len() != (w * h) as usize {
        return;
    }
    // SAFETY: a temporary DIB on a memory DC, released before returning.
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        match CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(dib) if !bits.is_null() => {
                std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, px.len());
                let old = SelectObject(mem, HGDIOBJ(dib.0));
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                let dst = POINT { x: r.left, y: r.top };
                let size = SIZE { cx: w, cy: h };
                let src = POINT::default();
                if let Err(e) = UpdateLayeredWindow(hwnd, Some(screen), Some(&dst), Some(&size), Some(mem), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA) {
                    tracing::debug!("pill UpdateLayeredWindow failed: {e}");
                }
                SelectObject(mem, old);
                let _ = DeleteObject(HGDIOBJ(dib.0));
            }
            Ok(dib) => {
                let _ = DeleteObject(HGDIOBJ(dib.0));
            }
            Err(e) => tracing::debug!("pill CreateDIBSection failed: {e}"),
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
}

/// Shell thread: position / paint / show or hide the pill from config + mode.
pub fn place_pill() {
    let Some(h) = pill_hwnd() else { return };
    let cfg = player_cfg();
    let c = ctl();
    let show = pill_visible(cfg.enabled, cfg.floating, c.mm.mode, c.ext_fullscreen, edge_entry_enabled());
    static PILL_SHOWN: AtomicBool = AtomicBool::new(false);
    if show && !PILL_SHOWN.load(Ordering::Acquire) {
        // Hidden -> shown: drop stale TrackMouseEvent state so no spurious hover fires.
        // SAFETY: our own window's user data, on its owning (shell) thread.
        unsafe { SetWindowLongPtrW(h, GWLP_USERDATA, 0) };
    }
    PILL_SHOWN.store(show, Ordering::Release);
    let target = show.then(|| outermost_monitor(&monitor::enumerate(), cfg.edge)).flatten().map(|m| (pill_rect(&m, cfg.edge, cfg.edge_offset_pct), m));
    match target {
        Some((r, m)) => {
            let playing = is_playing();
            let (w, hh) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
            let px = if playing { pill_pixels(w, hh, accent_rgb(), 235) } else { pill_pixels(w, hh, (196, 199, 208), 150) };
            paint_pill(h, r, &px);
            // SAFETY: our own window, on its owning (shell) thread. Topmost *after* the
            // drawer strip: on a shared edge the pill wins the hover over its span.
            unsafe {
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            }
            tracing::debug!("player pill: {:?} edge @ {:.0}%, {}x{} px at ({}, {}) scale {:.2}, {}", cfg.edge, cfg.edge_offset_pct, w, hh, r.left, r.top, m.scale, if playing { "playing" } else { "paused" });
        }
        None => {
            // SAFETY: our own window, on its owning (shell) thread.
            unsafe {
                let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_HIDEWINDOW);
            }
        }
    }
}

/// Shell thread: display / DPI / work-area change or session unlock.
pub fn on_topology_changed() {
    place_pill();
    if VISIBLE.load(Ordering::Acquire) {
        apply("topology", false);
    }
}

/// Shell thread: keep the pill above a re-placed drawer strip.
pub fn raise_pill() {
    if let Some(h) = pill_hwnd() {
        let c = ctl();
        let cfg = player_cfg();
        if pill_visible(cfg.enabled, cfg.floating, c.mm.mode, c.ext_fullscreen, edge_entry_enabled()) {
            // SAFETY: z-order change on our own window, on its owning thread.
            unsafe {
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            }
        }
    }
}

/// Pill `IDropTarget::DragEnter` (media drag): reveal without activation.
pub fn on_pill_drag_enter() {
    tracing::info!("player pill: CF_HDROP drag entered -> peek");
    peek_from_pill("pill drag", REVEAL_GRACE);
}

pub fn on_pill_drag_leave() {
    if mode() == WindowMode::Peeked && !ctl().pointer_inside {
        arm_grace(REVEAL_GRACE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(l: i32, t: i32, r: i32, b: i32, work_bottom_cut: i32, scale: f64) -> MonitorInfo {
        let rect = RECT { left: l, top: t, right: r, bottom: b };
        MonitorInfo { handle: 0, rect, work: RECT { bottom: b - work_bottom_cut, ..rect }, scale, primary: true }
    }
    fn wh(r: &RECT) -> (i32, i32) {
        (r.right - r.left, r.bottom - r.top)
    }
    fn inside(r: &RECT, w: &RECT) -> bool {
        r.left >= w.left && r.top >= w.top && r.right <= w.right && r.bottom <= w.bottom
    }

    #[test]
    fn polish1_card_rect_for_every_taskbar_edge() {
        let rect = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        // Top, 100 %: 8 px below the taskbar; a Playlist expansion grows downward, clamped.
        let m = MonitorInfo { handle: 0, rect, work: RECT { top: 48, ..rect }, scale: 1.0, primary: true };
        let a = RECT { left: 48, top: 5, right: 316, bottom: 43 };
        assert_eq!(card_rect_for_taskbar(&m, a, TaskbarEdge::Top, 360.0, 200.0), RECT { left: 48, top: 56, right: 408, bottom: 256 });
        let r = card_rect_for_taskbar(&m, a, TaskbarEdge::Top, 360.0, 5000.0);
        assert_eq!((r.top, r.bottom), (56, 1072));
        // Left, 100 %: 8 px right of the taskbar, centred on the player section.
        let m = MonitorInfo { work: RECT { left: 48, ..rect }, ..m };
        let a = RECT { left: 4, top: 10, right: 44, bottom: 138 };
        let r = card_rect_for_taskbar(&m, a, TaskbarEdge::Left, 360.0, 200.0);
        assert_eq!((r.left, r.top), (56, 8), "clamped 8 px under the work-area top");
        let r = card_rect_for_taskbar(&m, RECT { top: 500, bottom: 628, ..a }, TaskbarEdge::Left, 360.0, 420.0);
        assert_eq!((r.left, (r.top + r.bottom) / 2), (56, 564));
        // Right, 150 %, negative coordinates: 12 px left of the taskbar, inside the work area.
        let rect = RECT { left: -2560, top: -300, right: 0, bottom: 1140 };
        let m = MonitorInfo { handle: 0, rect, work: RECT { right: -72, ..rect }, scale: 1.5, primary: false };
        let r = card_rect_for_taskbar(&m, RECT { left: -66, top: 1000, right: -6, bottom: 1140 }, TaskbarEdge::Right, 360.0, 200.0);
        assert_eq!((r.right, wh(&r)), (-84, (540, 300)));
        assert!(inside(&r, &m.work) && r.bottom == 1140 - 12);
    }

    #[test]
    fn card_rect_above_taskbar_sits_8px_above_and_clamps() {
        // 1920x1080 @100 %, 48 px taskbar: work bottom 1032.
        let m = mon(0, 0, 1920, 1080, 48, 1.0);
        let anchor = RECT { left: 48, top: 1037, right: 316, bottom: 1075 };
        let r = card_rect_for_taskbar(&m, anchor, TaskbarEdge::Bottom, 360.0, 200.0);
        assert_eq!((r.left, r.right, r.bottom, r.top), (48, 408, 1024, 824));
        // Near the left edge: kept 8 px inside the work area.
        let r = card_rect_for_taskbar(&m, RECT { left: 2, ..anchor }, TaskbarEdge::Bottom, 360.0, 200.0);
        assert_eq!(r.left, 8);
        // Near the right edge: clamped so the card ends 8 px from it.
        let r = card_rect_for_taskbar(&m, RECT { left: 1800, ..anchor }, TaskbarEdge::Bottom, 360.0, 200.0);
        assert_eq!(r.right, 1912);
        // Taller than the work area: top stops 8 px below it, card shrinks.
        let r = card_rect_for_taskbar(&m, anchor, TaskbarEdge::Bottom, 360.0, 5000.0);
        assert_eq!((r.top, r.bottom), (8, 1024));
        // 150 %: 12 px physical gap, sizes scaled.
        let m = mon(0, 0, 2880, 1620, 72, 1.5);
        let r = card_rect_for_taskbar(&m, RECT { left: 66, top: 1560, right: 474, bottom: 1617 }, TaskbarEdge::Bottom, 360.0, 200.0);
        assert_eq!((r.left, r.right - r.left, r.bottom, r.bottom - r.top), (66, 540, 1536, 300));
        // A left monitor at negative coordinates.
        let m = mon(-1920, 0, 0, 1080, 48, 1.0);
        let r = card_rect_for_taskbar(&m, RECT { left: -1900, top: 1037, right: -1600, bottom: 1075 }, TaskbarEdge::Bottom, 360.0, 200.0);
        assert_eq!((r.left, r.bottom), (-1900, 1024));
        assert!(r.right <= -8);
    }

    #[test]
    fn mode_machine_restores_the_exact_prior_mode() {
        let mut m = ModeMachine::default();
        assert_eq!(m.mode, WindowMode::Tucked);
        m.set(WindowMode::Pinned);
        m.set(WindowMode::Maximized);
        assert_eq!(m.restore, Some(WindowMode::Pinned));
        m.set(WindowMode::Fullscreen); // max → full keeps the original restore target
        assert_eq!(m.restore, Some(WindowMode::Pinned));
        assert!(m.wants_pinned());
        assert_eq!(m.restore_from_expanded(), WindowMode::Pinned);
        assert_eq!(m.restore, None);
        m.set(WindowMode::Peeked);
        m.set(WindowMode::Fullscreen);
        assert_eq!(m.restore_from_expanded(), WindowMode::Peeked);
        assert_eq!(m.restore_from_expanded(), WindowMode::Peeked, "no-op when not expanded");
        // Tucked → expanded (hotkey edge case) → back to Tucked.
        let mut t = ModeMachine::default();
        t.set(WindowMode::Fullscreen);
        assert_eq!(t.restore_from_expanded(), WindowMode::Tucked);
    }

    #[test]
    fn toggle_remembers_pinned_and_tucks_from_anywhere() {
        let mut m = ModeMachine::default();
        assert_eq!(m.toggle(), WindowMode::Peeked, "tucked → peeked by default");
        assert_eq!(m.toggle(), WindowMode::Tucked);
        m.set(WindowMode::Pinned);
        assert_eq!(m.toggle(), WindowMode::Tucked);
        assert!(m.wants_pinned(), "a tucked pinned card stays pinned");
        assert_eq!(m.toggle(), WindowMode::Pinned);
        m.set(WindowMode::Maximized);
        assert_eq!(m.toggle(), WindowMode::Tucked, "expanded → tucked");
        assert_eq!(m.restore, None);
        assert_eq!(m.tuck_return, WindowMode::Pinned, "remembers the pre-expand card mode");
        m.set(WindowMode::Peeked);
        m.set(WindowMode::Tucked);
        assert_eq!(m.tuck_return, WindowMode::Peeked);
        assert!(!m.wants_pinned());
        for (s, w) in [("tucked", WindowMode::Tucked), ("peeked", WindowMode::Peeked), ("pinned", WindowMode::Pinned), ("maximized", WindowMode::Maximized), ("fullscreen", WindowMode::Fullscreen)] {
            assert_eq!(WindowMode::parse(s), Some(w));
            assert_eq!(serde_json::to_value(w).unwrap(), s);
        }
        assert_eq!(WindowMode::parse("bogus"), None);
    }

    #[test]
    fn policies() {
        // Self-fullscreen exemption: our own fullscreen video never counts as an external game.
        assert!(external_fullscreen(true, false));
        assert!(!external_fullscreen(true, true));
        assert!(!external_fullscreen(false, false));
        assert!(pill_visible(true, false, WindowMode::Tucked, false, true));
        for m in [WindowMode::Peeked, WindowMode::Pinned, WindowMode::Maximized, WindowMode::Fullscreen] {
            assert!(!pill_visible(true, false, m, false, true), "{m:?}");
            assert!(window_visible(true, m, false));
            assert!(!window_visible(true, m, true), "external fullscreen parks {m:?}");
        }
        assert!(!pill_visible(false, false, WindowMode::Tucked, false, true), "disabled");
        // v3.3 Taskbar-only entry mode: no edge pill (and no strip carve-out).
        assert!(!pill_visible(true, false, WindowMode::Tucked, false, false), "edge entries off");
        assert!(!pill_hover_peeks(true, false, WindowMode::Tucked, false, false));
        assert!(!pill_visible(true, false, WindowMode::Tucked, true, true), "external fullscreen");
        assert!(!window_visible(false, WindowMode::Pinned, false));
        // Background audio never drops to LOW memory.
        assert!(memory_low(false, false));
        assert!(!memory_low(false, true));
        assert!(!memory_low(true, false));
        assert!(!backdrop_visible(WindowMode::Fullscreen));
        assert!(backdrop_visible(WindowMode::Maximized) && backdrop_visible(WindowMode::Pinned) && backdrop_visible(WindowMode::Peeked));
        assert!(grace_tucks(WindowMode::Peeked, false, false, false, false));
        assert!(!grace_tucks(WindowMode::Peeked, false, true, false, false), "pointer back inside");
        assert!(!grace_tucks(WindowMode::Peeked, false, false, true, false), "file dialog open");
        assert!(!grace_tucks(WindowMode::Peeked, false, false, false, true), "never mid move / resize");
        assert!(!grace_tucks(WindowMode::Pinned, false, false, false, false), "pinned never auto-tucks");
    }

    #[test]
    fn pill_placement_at_100_and_150_percent() {
        let m = mon(0, 0, 1920, 1080, 48, 1.0);
        let r = pill_rect(&m, DrawerEdge::Right, 50.0);
        assert_eq!(wh(&r), (6, 68));
        assert_eq!(r.right, 1920, "flush with the screen edge");
        assert_eq!((r.top + r.bottom) / 2, 516, "centred in the work area (1032 / 2)");
        let l = pill_rect(&m, DrawerEdge::Left, 0.0);
        assert_eq!((l.left, l.top), (0, 0), "0 % clamps to the top");
        let b = pill_rect(&m, DrawerEdge::Left, 100.0);
        assert_eq!(b.bottom, 1032, "100 % clamps to the work-area bottom");
        let t = pill_rect(&m, DrawerEdge::Top, 25.0);
        assert_eq!(wh(&t), (68, 6));
        assert_eq!((t.left + t.right) / 2, 480);
        assert_eq!(t.top, 0);
        let hi = mon(0, 0, 3840, 2160, 72, 1.5);
        let r = pill_rect(&hi, DrawerEdge::Right, 50.0);
        assert_eq!(wh(&r), (9, 102));
        assert_eq!(r.right, 3840);
    }

    #[test]
    fn card_at_edge_with_gap_clamped_and_negative_coordinates() {
        let m = mon(0, 0, 1920, 1080, 48, 1.0);
        let r = card_rect(&m, DrawerEdge::Right, 50.0, 340.0, 148.0);
        assert_eq!(wh(&r), (340, 148));
        assert_eq!(r.right, 1920 - 8, "8 px edge gap");
        assert_eq!((r.top + r.bottom) / 2, 516);
        let r = card_rect(&m, DrawerEdge::Left, 0.0, 280.0, 400.0);
        assert_eq!((r.left, r.top), (8, 8));
        let r = card_rect(&m, DrawerEdge::Left, 100.0, 280.0, 400.0);
        assert_eq!(r.bottom, 1032 - 8);
        let r = card_rect(&m, DrawerEdge::Top, 50.0, 440.0, 300.0);
        assert_eq!((r.top, (r.left + r.right) / 2), (8, 960));
        // Left monitor at negative coordinates, 150 %.
        let neg = mon(-2560, -200, 0, 1240, 60, 1.5);
        let r = card_rect(&neg, DrawerEdge::Left, 50.0, 340.0, 148.0);
        assert_eq!(wh(&r), (510, 222));
        assert_eq!(r.left, -2560 + 12, "8 logical px gap at 150 %");
        assert!(inside(&r, &neg.work));
        // Oversized card never leaves the work area.
        let tiny = mon(0, 0, 800, 600, 40, 1.0);
        let r = card_rect(&tiny, DrawerEdge::Right, 100.0, 960.0, 900.0);
        assert!(inside(&r, &tiny.work), "{r:?}");
    }

    #[test]
    fn expanded_rects_drag_and_resize_math() {
        let m = mon(-1920, 0, 0, 1080, 48, 1.0);
        assert_eq!(expanded_rect(&m, false), m.work, "maximized keeps the taskbar visible");
        assert_eq!(expanded_rect(&m, true), m.rect, "fullscreen covers it");
        // Dragging the header 100 px down on a right-edge card.
        let start = card_rect(&m, DrawerEdge::Right, 50.0, 340.0, 148.0);
        let p0 = POINT { x: start.left + 20, y: start.top + 10 };
        let pct = dragged_pct(&m, DrawerEdge::Right, start, p0, POINT { x: p0.x + 300, y: p0.y + 100 });
        let moved = card_rect(&m, DrawerEdge::Right, pct, 340.0, 148.0);
        assert!((moved.top - (start.top + 100)).abs() <= 1, "{} vs {}", moved.top, start.top + 100);
        // Far past the end clamps to 100 %.
        assert_eq!(dragged_pct(&m, DrawerEdge::Right, start, p0, POINT { x: p0.x, y: 99_999 }), 100.0);
        assert_eq!(pct_for_centre(0, 1000, 250), 25.0);
    }

    fn dir(v: &str) -> ResizeDir {
        ResizeDir::parse(v).unwrap()
    }

    /// Re-places the card from a resize result, like `target()` does.
    fn replaced(m: &MonitorInfo, edge: DrawerEdge, (w, h, pct): (u32, u32, f32)) -> RECT {
        card_rect(m, edge, pct, f64::from(w), f64::from(h))
    }

    #[test]
    fn drag_kinds_parse() {
        assert_eq!(DragKind::parse("move"), Some(DragKind::Move));
        for v in ["n", "s", "e", "w", "ne", "nw", "se", "sw"] {
            assert!(matches!(DragKind::parse(v), Some(DragKind::Resize(_))), "{v}");
        }
        for v in ["", "ns", "ew", "nse", "x", "moved", "N"] {
            assert_eq!(DragKind::parse(v), None, "{v:?}");
        }
        assert_eq!(dir("sw"), ResizeDir { n: false, s: true, e: false, w: true });
    }

    #[test]
    fn eight_direction_resize_on_every_edge() {
        let m = mon(0, 0, 1920, 1080, 48, 1.0);
        for edge in [DrawerEdge::Left, DrawerEdge::Right, DrawerEdge::Top] {
            let start = card_rect(&m, edge, 50.0, 340.0, 220.0);
            for d in ["n", "s", "e", "w", "ne", "nw", "se", "sw"] {
                let r = replaced(&m, edge, resize_card(&m, edge, dir(d), start, 0, 0));
                assert!((r.left - start.left).abs() <= 1 && (r.top - start.top).abs() <= 1 && wh(&r) == wh(&start), "{edge:?} {d}: zero delta is a no-op ({r:?} vs {start:?})");
            }
        }
        // Right edge: west border grows leftwards (start_w - dx), the flush east border is fixed.
        let start = card_rect(&m, DrawerEdge::Right, 50.0, 340.0, 220.0);
        let got = resize_card(&m, DrawerEdge::Right, dir("w"), start, -60, 0);
        assert_eq!((got.0, got.1), (400, 220));
        let got = resize_card(&m, DrawerEdge::Right, dir("e"), start, 80, 0);
        assert_eq!((got.0, got.1), (340, 220), "flush border never moves");
        // Left edge: east border grows rightwards (start_w + dx).
        let start = card_rect(&m, DrawerEdge::Left, 50.0, 340.0, 220.0);
        let got = resize_card(&m, DrawerEdge::Left, dir("e"), start, 60, 0);
        assert_eq!((got.0, got.1), (400, 220));
        let got = resize_card(&m, DrawerEdge::Left, dir("se"), start, 60, 40);
        assert_eq!((got.0, got.1), (400, 260));
        // Top edge: both east and west borders resize; the flush north border is fixed.
        let start = card_rect(&m, DrawerEdge::Top, 50.0, 440.0, 260.0);
        let e = replaced(&m, DrawerEdge::Top, resize_card(&m, DrawerEdge::Top, dir("e"), start, 100, 0));
        assert_eq!(wh(&e), (540, 260));
        assert!((e.left - start.left).abs() <= 1, "east resize keeps the west border: {e:?}");
        let w = replaced(&m, DrawerEdge::Top, resize_card(&m, DrawerEdge::Top, dir("w"), start, -100, 0));
        assert_eq!(wh(&w), (540, 260));
        assert!((w.right - start.right).abs() <= 1, "west resize keeps the east border: {w:?}");
        let n = resize_card(&m, DrawerEdge::Top, dir("n"), start, 0, 120);
        assert_eq!((n.0, n.1), (440, 260), "Top edge: the flush north border is fixed");
        let sw = replaced(&m, DrawerEdge::Top, resize_card(&m, DrawerEdge::Top, dir("sw"), start, -40, 50));
        assert_eq!(wh(&sw), (480, 310));
    }

    #[test]
    fn north_resize_keeps_the_bottom_anchored_at_100_and_150_percent() {
        for (m, scale) in [(mon(0, 0, 1920, 1080, 48, 1.0), 1.0), (mon(-2880, 0, 0, 1620, 72, 1.5), 1.5)] {
            for edge in [DrawerEdge::Left, DrawerEdge::Right] {
                for pct in [30.0, 50.0, 85.0] {
                    let start = card_rect(&m, edge, pct, 340.0, 220.0);
                    let grow = monitor::to_physical(60.0, scale);
                    let r = replaced(&m, edge, resize_card(&m, edge, dir("n"), start, 0, -grow));
                    assert!((r.bottom - start.bottom).abs() <= 2, "{edge:?} {pct}% @ {scale}: bottom {} vs {}", r.bottom, start.bottom);
                    assert!((r.top - (start.top - grow)).abs() <= 2, "{edge:?} {pct}%: top grew upwards");
                    let r = replaced(&m, edge, resize_card(&m, edge, dir("s"), start, 0, grow));
                    assert!((r.top - start.top).abs() <= 2, "{edge:?} {pct}%: south resize keeps the top");
                }
            }
        }
    }

    #[test]
    fn resize_clamps_to_min_and_the_work_area() {
        let m = mon(0, 0, 1920, 1080, 48, 1.0);
        let start = card_rect(&m, DrawerEdge::Right, 50.0, 340.0, 220.0);
        let tiny = resize_card(&m, DrawerEdge::Right, dir("sw"), start, 9999, -9999);
        assert_eq!((tiny.0, tiny.1), (PLAYER_MIN_W, PLAYER_MIN_H));
        let huge = resize_card(&m, DrawerEdge::Right, dir("nw"), start, -99_999, -99_999);
        let huge = resize_card(&m, DrawerEdge::Right, dir("sw"), replaced(&m, DrawerEdge::Right, huge), -99_999, 99_999);
        assert_eq!((huge.0, huge.1), max_card_logical(&m), "dynamic work-area max, not 960 × 900");
        assert_eq!(max_card_logical(&m), (1904, 1016));
        let r = replaced(&m, DrawerEdge::Right, huge);
        assert!(inside(&r, &m.work));
        // Near the top a north resize stops at the work area (gap kept).
        let top = card_rect(&m, DrawerEdge::Left, 0.0, 340.0, 220.0);
        let r = replaced(&m, DrawerEdge::Left, resize_card(&m, DrawerEdge::Left, dir("n"), top, 0, -200));
        assert_eq!((r.top, r.bottom), (8, top.bottom));
        // 150 %: logical max from the physical work area.
        let hi = mon(0, 0, 3840, 2160, 72, 1.5);
        assert_eq!(max_card_logical(&hi), (2544, 1376));
        let start = card_rect(&hi, DrawerEdge::Left, 50.0, 340.0, 220.0);
        let got = resize_card(&hi, DrawerEdge::Left, dir("e"), start, 90, 0);
        assert_eq!((got.0, got.1), (400, 220), "physical → logical at 150 %");
    }

    #[test]
    fn library_size_grows_small_cards_only() {
        assert_eq!(library_size(340.0, 148.0, (1904, 1016)), Some((520, 440)));
        assert_eq!(library_size(600.0, 200.0, (1904, 1016)), Some((600, 440)), "keeps a wider width");
        assert_eq!(library_size(520.0, 440.0, (1904, 1016)), None, "already comfortable");
        assert_eq!(library_size(800.0, 900.0, (1904, 1016)), None);
        assert_eq!(library_size(280.0, 148.0, (500, 400)), Some((500, 400)), "clamped to a small work area");
    }

    #[test]
    fn exclusion_only_on_a_shared_edge_when_enabled() {
        let m = mon(0, 0, 1920, 1080, 48, 1.0);
        let mut cfg = PlayerConfig { edge: DrawerEdge::Left, edge_offset_pct: 30.0, ..Default::default() };
        assert_eq!(exclusion_for(&cfg, &m, DrawerEdge::Left, true), Some(pill_rect(&m, DrawerEdge::Left, 30.0)));
        assert_eq!(exclusion_for(&cfg, &m, DrawerEdge::Left, false), None, "v3.3 Taskbar only: no pill, no carve-out");
        assert_eq!(exclusion_for(&cfg, &m, DrawerEdge::Right, true), None, "different edges");
        cfg.enabled = false;
        assert_eq!(exclusion_for(&cfg, &m, DrawerEdge::Left, true), None, "player disabled");
        cfg.enabled = true;
        cfg.floating = true;
        assert_eq!(exclusion_for(&cfg, &m, DrawerEdge::Left, true), None, "floating: the drawer regains its full 80 % strip");
    }

    // ── v3.1-Polish 2: free-floating ↔ magnetic edge-snap ──

    fn at(x: i32, y: i32, w: i32, h: i32) -> RECT {
        RECT { left: x, top: y, right: x + w, bottom: y + h }
    }
    fn side(l: i32, r: i32, primary: bool, scale: f64) -> MonitorInfo {
        let rect = RECT { left: l, top: 0, right: r, bottom: 1080 };
        MonitorInfo { handle: l as isize, rect, work: RECT { bottom: 1032, ..rect }, scale, primary }
    }
    /// Drag a floating 340 × 148 card whose top-left starts at (600, 300) so it lands at `(x, y)`.
    fn drag_to(mons: &[MonitorInfo], x: i32, y: i32, was: Option<DrawerEdge>) -> MoveTarget {
        let start = at(600, 300, 340, 148);
        let c0 = POINT { x: 700, y: 320 };
        resolve_move_drag(mons, start, c0, POINT { x: c0.x + x - 600, y: c0.y + y - 300 }, was, 340.0, 148.0).unwrap()
    }

    #[test]
    fn floating_moves_freely_and_snaps_within_24px() {
        let mons = [mon(0, 0, 1920, 1080, 48, 1.0)];
        assert_eq!(drag_to(&mons, 700, 350, None), MoveTarget::Floating { rect: at(700, 350, 340, 148), x: 700, y: 350 }, "free 2D move");
        // 30 px off the left edge: still floating; 20 px: snapped.
        assert!(matches!(drag_to(&mons, 30, 350, None), MoveTarget::Floating { x: 30, .. }));
        let MoveTarget::Docked { edge, pct, rect } = drag_to(&mons, 20, 350, None) else { panic!("no snap") };
        assert_eq!(edge, DrawerEdge::Left);
        assert_eq!(rect.left, 8, "docked with the 8 px edge gap");
        assert!((rect.top - 350).abs() <= 1, "keeps its height along the edge: {}", rect.top);
        assert_eq!(card_rect(&mons[0], DrawerEdge::Left, pct, 340.0, 148.0), rect, "the saved pct reproduces the rect");
        // Right edge: 1920 - right ≤ 24.
        assert_eq!(drag_to(&mons, 1920 - 340 - 10, 350, None).snap_edge(), Some(DrawerEdge::Right));
        // Top edge.
        let top = drag_to(&mons, 900, 12, None);
        assert_eq!(top.snap_edge(), Some(DrawerEdge::Top));
        assert_eq!(top.rect().top, 8);
        // Past the edge (negative distance) still snaps; the bottom never does.
        assert_eq!(drag_to(&mons, -200, 350, None).snap_edge(), Some(DrawerEdge::Left));
        assert!(matches!(drag_to(&mons, 700, 1032 - 148, None), MoveTarget::Floating { .. }));
        // Clamped into the work area (always reachable).
        let MoveTarget::Floating { rect, .. } = drag_to(&mons, 900, 5000, None) else { panic!() };
        assert_eq!(rect.bottom, 1032);
    }

    #[test]
    fn snapped_cards_detach_only_past_36px() {
        let mons = [mon(0, 0, 1920, 1080, 48, 1.0)];
        let left = Some(DrawerEdge::Left);
        assert_eq!(drag_to(&mons, 30, 350, left).snap_edge(), left, "24–36 px: stays snapped (hysteresis)");
        assert_eq!(drag_to(&mons, 36, 350, left).snap_edge(), left);
        assert_eq!(drag_to(&mons, 37, 350, left).snap_edge(), None, "past 36 px: floating");
        assert_eq!(drag_to(&mons, 30, 350, None).snap_edge(), None, "the same spot from floating does not snap");
        // A docked Right card slides along its edge, then is pulled off.
        let m = mons[0];
        let start = card_rect(&m, DrawerEdge::Right, 50.0, 340.0, 148.0);
        let c0 = POINT { x: start.left + 50, y: start.top + 10 };
        let slide = resolve_move_drag(&mons, start, c0, POINT { x: c0.x - 20, y: c0.y + 200 }, Some(DrawerEdge::Right), 340.0, 148.0).unwrap();
        let MoveTarget::Docked { edge: DrawerEdge::Right, pct, rect } = slide else { panic!("{slide:?}") };
        assert!(pct > 50.0 && rect.right == 1920 - 8, "slid down, still flush: {pct} {rect:?}");
        let pulled = resolve_move_drag(&mons, start, c0, POINT { x: c0.x - 40, y: c0.y }, Some(DrawerEdge::Right), 340.0, 148.0).unwrap();
        assert!(matches!(pulled, MoveTarget::Floating { .. }), "8 + 40 = 48 px off the edge");
    }

    #[test]
    fn snap_respects_dpi_and_multi_monitor_seams() {
        // 150 %: 30 px physical = 20 logical → snaps; 45 px = 30 logical → floats.
        let hi = [mon(0, 0, 2880, 1620, 72, 1.5)];
        let start = at(600, 300, 510, 222);
        let c0 = POINT { x: 700, y: 320 };
        let go = |x: i32| resolve_move_drag(&hi, start, c0, POINT { x: c0.x + x - 600, y: c0.y }, None, 340.0, 148.0).unwrap();
        assert_eq!(go(30).snap_edge(), Some(DrawerEdge::Left));
        assert_eq!(go(45).snap_edge(), None);
        // Two side-by-side monitors: the shared seam never snaps; the outer edges do.
        let mons = [side(0, 1920, true, 1.0), side(1920, 3840, false, 1.0)];
        assert_eq!(snap_edges(&mons, &mons[0]), vec![DrawerEdge::Left, DrawerEdge::Top]);
        assert_eq!(snap_edges(&mons, &mons[1]), vec![DrawerEdge::Right]);
        let near_seam = drag_to(&mons, 1920 - 340 - 5, 350, None);
        assert!(matches!(near_seam, MoveTarget::Floating { .. }), "A's right edge is an internal seam");
        let outer_right = drag_to(&mons, 3840 - 340 - 5, 350, None);
        assert_eq!(outer_right.snap_edge(), Some(DrawerEdge::Right));
        assert_eq!(outer_right.rect().right, 3840 - 8);
        // Across the seam the card is clamped into the monitor under the cursor.
        let MoveTarget::Floating { rect, .. } = drag_to(&mons, 1900, 350, None) else { panic!() };
        assert!(inside(&rect, &mons[1].work) && rect.left == 1920, "cursor on B (x 2000): {rect:?}");
        assert_eq!(monitor_at(&mons, POINT { x: 9000, y: 500 }).unwrap().rect, mons[1].rect, "off-screen → nearest");
    }

    #[test]
    fn floating_resize_moves_the_top_left_and_anchors_the_opposite_border() {
        let m = mon(0, 0, 1920, 1080, 48, 1.0);
        let start = at(600, 300, 340, 148);
        let r = resize_floating(&m, ResizeDir::parse("w").unwrap(), start, -100, 0);
        assert_eq!((r.left, r.right, r.top, r.bottom), (500, 940, 300, 448), "w: float_x shifts, right fixed");
        let r = resize_floating(&m, ResizeDir::parse("n").unwrap(), start, 0, -50);
        assert_eq!((r.top, r.bottom, r.left), (250, 448, 600), "n: float_y shifts, bottom fixed");
        let r = resize_floating(&m, ResizeDir::parse("nw").unwrap(), start, -60, -40);
        assert_eq!((r.left, r.top, r.right, r.bottom), (540, 260, 940, 448));
        let r = resize_floating(&m, ResizeDir::parse("se").unwrap(), start, 80, 90);
        assert_eq!((r.left, r.top, r.right, r.bottom), (600, 300, 1020, 538));
        for d in ["n", "s", "e", "w", "ne", "nw", "se", "sw"] {
            let r = resize_floating(&m, ResizeDir::parse(d).unwrap(), start, 7, 7);
            assert!(inside(&r, &m.work), "{d}");
        }
        // Min size: the moving border stops, the anchored one never moves.
        let r = resize_floating(&m, ResizeDir::parse("w").unwrap(), start, 1000, 0);
        assert_eq!((r.left, r.right), (940 - 240, 940));
        let r = resize_floating(&m, ResizeDir::parse("n").unwrap(), start, 0, 1000);
        assert_eq!((r.top, r.bottom), (448 - 128, 448));
        // Work-area clamp.
        let r = resize_floating(&m, ResizeDir::parse("nw").unwrap(), start, -10_000, -10_000);
        assert_eq!((r.left, r.top), (0, 0));
        let r = resize_floating(&m, ResizeDir::parse("se").unwrap(), start, 10_000, 10_000);
        assert_eq!((r.right, r.bottom), (1920, 1032));
        assert_eq!(logical_size(&at(0, 0, 510, 222), 1.5), (340, 148));
    }

    #[test]
    fn backdrop_is_never_promoted_above_the_player() {
        // Topmost player: the backdrop only follows (insert-after), never HWND_TOPMOST.
        assert_eq!(backdrop_band(true), BackdropBand::FollowPlayer);
        // Normal-band player: demote the backdrop first, then follow.
        assert_eq!(backdrop_band(false), BackdropBand::DemoteThenFollow);
        // Every floating / docked combination maps onto one of those two.
        for floating in [false, true] {
            for on_top in [false, true] {
                let cfg = PlayerConfig { floating, float_always_on_top: on_top, ..PlayerConfig::default() };
                for mode in [WindowMode::Peeked, WindowMode::Pinned, WindowMode::Maximized] {
                    let top = wants_topmost(&cfg, mode);
                    assert_eq!(backdrop_band(top) == BackdropBand::DemoteThenFollow, !top);
                }
            }
        }
    }

    #[test]
    fn snapping_to_an_edge_auto_hides_and_detaching_stays_open() {
        // Floating -> docked: magnetic auto-hide, not pinned.
        let next = mode_after_placement_change(false);
        assert_eq!(next, WindowMode::Peeked);
        let mut mm = ModeMachine::default();
        mm.set(WindowMode::Pinned);
        mm.set(next);
        mm.tuck_return = next;
        assert!(!mm.wants_pinned());
        assert!(grace_tucks(mm.mode, false, false, false, false), "pointer gone -> tucks after the grace");
        assert!(!grace_tucks(mm.mode, false, true, false, false), "pointer still on the card -> stays");
        // Docked -> floating: an open window that never auto-tucks.
        let next = mode_after_placement_change(true);
        assert_eq!(next, WindowMode::Pinned);
        assert!(!grace_tucks(next, true, false, false, false));
    }

    #[test]
    fn edge_gap_keeps_a_peeked_card_open_no_flicker_loop() {
        for scale in [1.0, 1.5] {
            let m = mon(0, 0, 2560, 1440, 48, scale);
            let gap = monitor::to_physical(EDGE_GAP, scale);
            for edge in [DrawerEdge::Left, DrawerEdge::Right, DrawerEdge::Top] {
                let pct = 50.0;
                let card = card_rect(&m, edge, pct, 340.0, 150.0);
                let zone = card_hover_zone(card, edge, &m);
                let mid = POINT { x: (card.left + card.right) / 2, y: (card.top + card.bottom) / 2 };
                // In the gap between card and screen edge, and on the screen edge pixel itself.
                let (in_gap, on_edge, inward) = match edge {
                    DrawerEdge::Left => (POINT { x: card.left - gap / 2, y: mid.y }, POINT { x: 0, y: mid.y }, POINT { x: card.right + 5, y: mid.y }),
                    DrawerEdge::Right => (POINT { x: card.right + gap / 2, y: mid.y }, POINT { x: 2559, y: mid.y }, POINT { x: card.left - 5, y: mid.y }),
                    DrawerEdge::Top => (POINT { x: mid.x, y: card.top - gap / 2 }, POINT { x: mid.x, y: 0 }, POINT { x: mid.x, y: card.bottom + 5 }),
                };
                assert!(pt_in(&zone, mid), "{edge:?} @ {scale}: on the card");
                assert!(cursor_keeps_peeked(in_gap, card, edge, pct, &m), "{edge:?} @ {scale}: edge gap");
                assert!(cursor_keeps_peeked(on_edge, card, edge, pct, &m), "{edge:?} @ {scale}: edge pixel");
                // The pill spot itself (where the pill would appear under the cursor).
                let pr = pill_rect(&m, edge, pct);
                let on_pill = POINT { x: (pr.left + pr.right) / 2, y: (pr.top + pr.bottom) / 2 };
                assert!(cursor_keeps_peeked(on_pill, card, edge, pct, &m), "{edge:?} @ {scale}: pill");
                // Moved away inward: tucks cleanly.
                assert!(!cursor_keeps_peeked(inward, card, edge, pct, &m), "{edge:?} @ {scale}: inward");
                // Zone only grows towards the docked edge.
                match edge {
                    DrawerEdge::Left => assert_eq!((zone.left, zone.right, zone.top, zone.bottom), (0, card.right, card.top, card.bottom)),
                    DrawerEdge::Right => assert_eq!((zone.left, zone.right, zone.top, zone.bottom), (card.left, 2560, card.top, card.bottom)),
                    DrawerEdge::Top => assert_eq!((zone.left, zone.right, zone.top, zone.bottom), (card.left, card.right, 0, card.bottom)),
                }
            }
        }
    }

    #[test]
    fn pill_hover_peeks_only_a_tucked_docked_card() {
        assert!(pill_hover_peeks(true, false, WindowMode::Tucked, false, true));
        for m in [WindowMode::Peeked, WindowMode::Pinned, WindowMode::Maximized, WindowMode::Fullscreen] {
            assert!(!pill_hover_peeks(true, false, m, false, true), "{m:?} is already open");
        }
        assert!(!pill_hover_peeks(true, true, WindowMode::Tucked, false, true), "floating");
        assert!(!pill_hover_peeks(false, false, WindowMode::Tucked, false, true), "disabled");
        assert!(!pill_hover_peeks(true, false, WindowMode::Tucked, true, true), "external fullscreen");
        // Exactly when the pill itself is on screen: an open card has no pill to hover.
        for m in [WindowMode::Tucked, WindowMode::Peeked, WindowMode::Pinned, WindowMode::Maximized, WindowMode::Fullscreen] {
            for (en, fl, fs) in [(true, false, false), (true, true, false), (false, false, false), (true, false, true)] {
                assert_eq!(pill_hover_peeks(en, fl, m, fs, true), pill_visible(en, fl, m, fs, true));
            }
        }
    }

    #[test]
    fn hotkeys_reapply_only_when_the_wanted_state_changes() {
        // First config change after startup with an unknown state: apply once.
        assert!(hotkeys_need_reapply(None, true));
        assert!(hotkeys_need_reapply(None, false));
        // Drag end / move / resize / size preset: same wanted state, no churn.
        assert!(!hotkeys_need_reapply(Some(true), true));
        assert!(!hotkeys_need_reapply(Some(false), false));
        // enabled or hotkeys_enabled toggled.
        assert!(hotkeys_need_reapply(Some(true), false));
        assert!(hotkeys_need_reapply(Some(false), true));
    }

    #[test]
    fn floating_window_lives_on_the_taskbar_and_minimizes_there() {
        for enabled in [false, true] {
            for floating in [false, true] {
                for ext in [false, true] {
                    let want = enabled && floating && !ext;
                    assert_eq!(wants_taskbar(enabled, floating, ext), want, "{enabled} {floating} {ext}");
                    let act = tuck_action(enabled, floating, ext);
                    assert_eq!(act == HideAction::MinimizeToTaskbar, want, "{enabled} {floating} {ext}");
                }
            }
        }
        assert_eq!(tuck_action(true, false, false), HideAction::HideWindow, "docked: back to the edge pill");
        assert_eq!(tuck_action(false, true, false), HideAction::HideWindow, "disabled");
        assert_eq!(tuck_action(true, true, true), HideAction::HideWindow, "external fullscreen parks it");
        // Native minimize → restore keeps the window semantics + position.
        let m = mon(0, 0, 1920, 1080, 48, 1.0);
        let before = floating_rect(&[m], Some(700), Some(320), 340.0, 148.0).unwrap();
        let mut mm = ModeMachine::default();
        mm.set(WindowMode::Pinned);
        mm.minimized_natively();
        assert_eq!((mm.mode, mm.tuck_return), (WindowMode::Tucked, WindowMode::Pinned));
        assert!(mm.wants_pinned(), "restarts as a window, not an auto-tucking card");
        mm.restored_natively();
        assert_eq!(mm.mode, WindowMode::Pinned);
        mm.restored_natively();
        assert_eq!(mm.mode, WindowMode::Pinned, "idempotent");
        // Minimized from a peeked docked→floating card, restored by the hotkey toggle.
        let mut mm = ModeMachine::default();
        mm.set(WindowMode::Peeked);
        mm.minimized_natively();
        assert_eq!(mm.toggle(), WindowMode::Pinned);
        assert_eq!(floating_rect(&[m], Some(700), Some(320), 340.0, 148.0).unwrap(), before, "same spot after the round trip");
        // Minimized ≠ paused: audio keeps NORMAL memory while playing.
        assert!(!memory_low(false, true));
        assert!(memory_low(false, false));
    }

    #[test]
    fn floating_policy_and_exact_restore() {
        let m = mon(0, 0, 1920, 1080, 48, 1.0);
        assert!(!grace_tucks(WindowMode::Peeked, true, false, false, false), "floating never auto-tucks");
        assert!(!pill_visible(true, true, WindowMode::Tucked, false, true), "no edge pill while floating");
        let cfg = PlayerConfig { floating: true, float_always_on_top: false, ..Default::default() };
        assert!(!wants_topmost(&cfg, WindowMode::Pinned), "normal z-band");
        assert!(wants_topmost(&cfg, WindowMode::Fullscreen), "fullscreen video stays on top");
        assert!(wants_topmost(&PlayerConfig { floating: true, ..Default::default() }, WindowMode::Pinned));
        assert!(wants_topmost(&PlayerConfig::default(), WindowMode::Peeked), "docked cards are topmost");
        // Maximize / fullscreen → restore lands back at the exact floating spot.
        let mut mm = ModeMachine::default();
        mm.set(WindowMode::Pinned);
        mm.set(WindowMode::Maximized);
        mm.set(WindowMode::Fullscreen);
        assert_eq!(mm.restore_from_expanded(), WindowMode::Pinned);
        let (r, s) = floating_rect(&[m], Some(612), Some(287), 340.0, 148.0).unwrap();
        assert_eq!((r, s), (at(612, 287, 340, 148), 1.0));
        // Hide / show keeps it too (toggle returns to the window).
        mm.tuck_return = WindowMode::Pinned;
        assert_eq!(mm.toggle(), WindowMode::Tucked);
        assert_eq!(mm.toggle(), WindowMode::Pinned);
        // An unplugged monitor never strands the window; no position → centred on the primary.
        let mons = [side(0, 1920, true, 1.0)];
        let (r, _) = floating_rect(&mons, Some(2500), Some(400), 340.0, 148.0).unwrap();
        assert!(inside(&r, &mons[0].work) && r.right == 1920, "{r:?}");
        let (r, _) = floating_rect(&mons, None, None, 340.0, 148.0).unwrap();
        assert_eq!(r, at((1920 - 340) / 2, (1032 - 148) / 2, 340, 148));
        let (r, s) = floating_rect(&[mon(0, 0, 2880, 1620, 72, 1.5)], Some(100), Some(100), 340.0, 148.0).unwrap();
        assert_eq!((wh(&r), s), ((510, 222), 1.5), "logical size scaled per monitor");
    }

    #[test]
    fn pill_pixels_are_premultiplied_rounded_and_opaque_in_the_middle() {
        let px = pill_pixels(6, 68, (200, 100, 50), 200);
        assert_eq!(px.len(), 6 * 68);
        let at = |x: usize, y: usize| px[y * 6 + x];
        let alpha = |p: u32| p >> 24;
        assert_eq!(alpha(at(0, 0)), 0, "rounded corner is transparent");
        assert_eq!(alpha(at(2, 34)), 200, "solid body");
        for p in &px {
            let a = p >> 24;
            for shift in [0, 8, 16] {
                assert!((p >> shift) & 0xFF <= a, "premultiplied: channel ≤ alpha");
            }
        }
    }
}
