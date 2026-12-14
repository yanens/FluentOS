//! v3.2 `FluentOSTaskbarBar`: a small native companion bar that sits *on* the
//! Win11 taskbar (a topmost, never-activating layered popup over its free
//! space — the taskbar itself is never hidden, resized, injected or re-parented).
//!
//! * Idle / stopped (82 × h logical): `[❖]` opens the drawer above the taskbar,
//!   `[♫]` shows / tucks the `mini-player`.
//! * A track loaded (312 × h): `[❖]` + a player pill — cover, title, Prev /
//!   Play-Pause / Next / Mute and a 2 px progress line.
//! * Wheel over the player: volume. Alt + drag: move along the taskbar
//!   (saved as `taskbarBar.offsetPx`). Right click: anchor / Settings / hide.
//!
//! Rendered with Direct2D (software DC render target) + DirectWrite into a
//! premultiplied DIB presented with `UpdateLayeredWindow` — repainted only when
//! what it shows changes (state, hover, theme, size); no timers, no polling.
//! Everything window-related runs on `fluent-shell`; other threads only update
//! [`Shared`] and post [`WM_APP_TASKBAR_BAR`].

use crate::drawer_config::{DrawerConfig, EntryMode, TaskbarAnchor, TaskbarBarConfig, TASKBAR_BAR_MAX_OFFSET};
use crate::state::{self, lock};
use crate::win32::monitor::{self, MonitorInfo};
use crate::win32::util::{hwnd_from, hwnd_raw, WideString};
use crate::win32::{app_drawer, mini_player, shell_ops, util};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::Mutex;
use tauri::Emitter;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Brush, ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, MonitorFromWindow, ReleaseDC, ScreenToClient, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HGDIOBJ, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_MENU};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, GetParent, GetWindowLongPtrW, IsWindow, PeekMessageW, PostThreadMessageW, SetParent, SetWindowLongPtrW, TranslateMessage,
    GWL_EXSTYLE, GWL_STYLE, HWND_TOP, MSG, PM_NOREMOVE, SWP_FRAMECHANGED, WM_NCDESTROY, WM_QUIT, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_NOPARENTNOTIFY,
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, FindWindowExW, FindWindowW, GetCursorPos,
    GetWindowRect, KillTimer, LoadCursorW, PostMessageW, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
    TrackPopupMenuEx, UpdateLayeredWindow, EVENT_SYSTEM_FOREGROUND, HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE, MF_CHECKED, MF_SEPARATOR, MF_STRING, SPI_SETWORKAREA,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_TOPALIGN, TPM_VCENTERALIGN, TRACK_POPUP_MENU_FLAGS, TPM_RIGHTBUTTON, ULW_ALPHA, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DWMCOLORIZATIONCOLORCHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::{Matrix3x2, Vector2};
use crate::drawer_config::TaskbarMode;
use crate::win32::taskbar_full::{self, CenterGeom, TaskbarEdge, DRAWER_W, ISLAND_X};
use crate::win32::window_tracker::{self, TaskbarAppItem, TrackedWindow};
use crate::win32::{clock_overlay, icons, running_windows, window_preview};
use windows::Win32::UI::WindowsAndMessaging::{PBT_APMRESUMEAUTOMATIC, WM_POWERBROADCAST, WM_TIMECHANGE};
use std::sync::Arc;
use windows::Win32::Graphics::Direct2D::D2D1_BITMAP_INTERPOLATION_MODE_LINEAR as BITMAP_LINEAR;
use windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, GA_ROOTOWNER, ShowWindowAsync, EVENT_OBJECT_LOCATIONCHANGE, MENU_ITEM_FLAGS, MF_GRAYED, SW_MINIMIZE, SW_RESTORE,
    WM_CLOSE, WM_MBUTTONUP,
};

/// Posted (thread message) to `fluent-shell`: re-place + repaint if changed.
pub const WM_APP_TASKBAR_BAR: u32 = WM_APP + 0x81;
/// `drawer` event: the bar changed its own config (Alt-drag / right-click menu).
pub const EVT_CONFIG: &str = "taskbar-bar-config-changed";

// ───────────────────────────── layout (logical px) ─────────────────────────────

pub const BTN_W: f64 = 38.0;
pub const IDLE_W: f64 = 82.0;
/// `[❖]` 38 + 6 gap + the 268 px player pill (v3.3: + Mute).
pub const ACTIVE_W: f64 = 312.0;
pub const PLAYER_X: f64 = 44.0;
const COVER_X: f64 = 52.0;
const COVER: f64 = 24.0;
const TITLE_X0: f64 = 82.0;
const TITLE_X1: f64 = 198.0;
const PREV_X: f64 = 200.0;
const PLAY_X: f64 = 228.0;
const NEXT_X: f64 = 256.0;
const MUTE_X: f64 = 284.0;
const CTRL: f64 = 26.0;
const MAX_H: f64 = 38.0;
const MIN_H: f64 = 24.0;
/// Minimum distance from the taskbar's left end.
const EDGE_PAD: f64 = 4.0;

/// What a point of the bar does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitZone {
    Drawer,
    PlayerIcon,
    PlayerBody,
    Prev,
    PlayPause,
    Next,
    Mute,
    /// v4-Step 2: the n-th app slot of the full surface's centre island.
    App(u16),
    /// v4-Step 3: the `+N` overflow pill.
    Overflow,
    /// v4.1: the trailing `[📅]` chip (custom clock on, native clock not found).
    Calendar,
}

impl HitZone {
    pub(crate) fn is_player(self) -> bool {
        !matches!(self, HitZone::Drawer | HitZone::App(_) | HitZone::Overflow | HitZone::Calendar)
    }
}

/// Bar height for a taskbar `tray_h_l` logical px tall: 38, leaving ≥ 4 px
/// above and below, never under 24.
pub fn bar_height(tray_h_l: f64) -> f64 {
    MAX_H.min(tray_h_l - 8.0).max(MIN_H)
}

pub fn bar_width(expanded: bool) -> f64 {
    if expanded {
        ACTIVE_W
    } else {
        IDLE_W
    }
}

/// Pure hit test in logical bar coordinates.
pub fn hit_test(x_l: f64, y_l: f64, expanded: bool, h_l: f64) -> Option<HitZone> {
    if !(0.0..h_l).contains(&y_l) || x_l < 0.0 {
        return None;
    }
    if x_l < BTN_W {
        return Some(HitZone::Drawer);
    }
    if !expanded {
        return (PLAYER_X..PLAYER_X + BTN_W).contains(&x_l).then_some(HitZone::PlayerIcon);
    }
    let zone = |x0: f64| (x0..x0 + CTRL).contains(&x_l);
    Some(match x_l {
        x if x >= ACTIVE_W => return None,
        x if x < PLAYER_X => return None,
        _ if zone(PREV_X) => HitZone::Prev,
        _ if zone(PLAY_X) => HitZone::PlayPause,
        _ if zone(NEXT_X) => HitZone::Next,
        _ if zone(MUTE_X) => HitZone::Mute,
        x if x < TITLE_X0 => HitZone::PlayerIcon,
        _ => HitZone::PlayerBody,
    })
}

/// The right end the bar may use: the system tray's left edge (when it lies
/// inside the taskbar), else the taskbar's right end.
pub fn right_bound(tray: &RECT, notify: Option<RECT>) -> i32 {
    notify.map(|n| n.left).filter(|&l| l > tray.left && l <= tray.right).unwrap_or(tray.right)
}

/// Pure: the bar's physical rect on the taskbar `tray`.
/// Left: `offset` from the taskbar's left end; Right: `offset` before the
/// system tray. Clamped to `[tray.left + pad, right_bound - w]`, centred vertically.
pub fn bar_rect(tray: RECT, notify: Option<RECT>, anchor: TaskbarAnchor, offset_l: f64, bar_w_l: f64, bar_h_l: f64, scale: f64) -> RECT {
    let s = scale.max(0.5);
    let (w, h) = (monitor::to_physical(bar_w_l, s), monitor::to_physical(bar_h_l, s));
    let off = monitor::to_physical(offset_l.max(0.0), s);
    let rb = right_bound(&tray, notify);
    let want = match anchor {
        TaskbarAnchor::Left => tray.left + off,
        TaskbarAnchor::Right => rb - w - off,
    };
    let lo = tray.left + monitor::to_physical(EDGE_PAD, s);
    let left = want.min(rb - w).max(lo);
    let top = tray.top + ((tray.bottom - tray.top) - h) / 2;
    RECT { left, top, right: left + w, bottom: top + h }
}

/// Pure: the offset (logical) a bar dragged to physical `left` stores.
pub fn offset_for_left(left: i32, tray: &RECT, notify: Option<RECT>, anchor: TaskbarAnchor, bar_w_px: i32, scale: f64) -> i32 {
    let px = match anchor {
        TaskbarAnchor::Left => left - tray.left,
        TaskbarAnchor::Right => right_bound(tray, notify) - bar_w_px - left,
    };
    (monitor::to_logical(px, scale).round() as i32).clamp(0, TASKBAR_BAR_MAX_OFFSET)
}

/// Pure: an auto-hidden taskbar (slid off-screen, or collapsed to a sliver) —
/// Polish 1: on any of the 4 edges (a normal Left / Right / Top taskbar is not hidden).
pub fn taskbar_auto_hidden(tray: &RECT, mon: &RECT) -> bool {
    tray.right - tray.left <= 2
        || tray.bottom - tray.top <= 2
        || tray.right <= mon.left + 2
        || tray.left >= mon.right - 2
        || tray.bottom <= mon.top + 2
        || tray.top >= mon.bottom - 2
}

/// Polish 1 pure: the context menus open away from the taskbar's edge.
pub fn menu_align(edge: TaskbarEdge) -> TRACK_POPUP_MENU_FLAGS {
    match edge {
        TaskbarEdge::Bottom => TPM_BOTTOMALIGN,
        TaskbarEdge::Top => TPM_TOPALIGN,
        TaskbarEdge::Left => TPM_LEFTALIGN | TPM_VCENTERALIGN,
        TaskbarEdge::Right => TPM_RIGHTALIGN | TPM_VCENTERALIGN,
    }
}

/// Polish 1 pure: the 1 px hairline on the desktop-facing side, `(x, y, w, h)` logical.
pub fn hairline_rect(edge: TaskbarEdge, w_l: f64, h_l: f64, t: f64) -> (f64, f64, f64, f64) {
    match edge {
        TaskbarEdge::Bottom => (0.0, 0.0, w_l, t),
        TaskbarEdge::Top => (0.0, h_l - t, w_l, t),
        TaskbarEdge::Left => (w_l - t, 0.0, t, h_l),
        TaskbarEdge::Right => (0.0, 0.0, t, h_l),
    }
}

/// Polish 1: main-axis (along the taskbar) / cross-axis mapping of the full surface.
#[derive(Debug, Clone, Copy)]
struct Axes {
    vertical: bool,
    /// The islands' cross-axis start and extent.
    c0: f64,
    cl: f64,
    /// Cross position of the 3 px indicators (the screen's outer edge).
    outer: f64,
}

impl Axes {
    fn for_surface(edge: TaskbarEdge, w_l: f64, h_l: f64) -> Self {
        if edge.is_vertical() {
            let (ix, iw) = taskbar_full::v_cross(w_l);
            Self { vertical: true, c0: ix, cl: iw, outer: if edge == TaskbarEdge::Left { 1.0 } else { w_l - 4.0 } }
        } else {
            let (iy, ih) = taskbar_full::island_y(h_l);
            Self { vertical: false, c0: iy, cl: ih, outer: if edge == TaskbarEdge::Top { iy } else { iy + ih - 3.0 } }
        }
    }
    fn pt(&self, main: f64, cross: f64) -> (f64, f64) {
        if self.vertical {
            (cross, main)
        } else {
            (main, cross)
        }
    }
    fn rr(&self, m0: f64, ml: f64, c0: f64, cl: f64, r: f32) -> D2D1_ROUNDED_RECT {
        if self.vertical {
            rrect(c0, m0, cl, ml, r)
        } else {
            rrect(m0, c0, ml, cl, r)
        }
    }
}

/// Pure: is the bar shown? Only off, a real fullscreen app or an auto-hidden
/// taskbar hide it. Win11 shell flyouts (Start, Search, …) live in a higher
/// z-band and are transparent over the taskbar: the bar stays, like native icons.
pub fn bar_visible(enabled: bool, ext_fullscreen: bool, tray: Option<&RECT>, mon: &RECT) -> bool {
    enabled && !ext_fullscreen && tray.is_some_and(|t| !taskbar_auto_hidden(t, mon))
}

// ───────────────────────────── shared state (any thread) ─────────────────────────────

/// What the player bar shows (`player_sync_taskbar`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackInfo {
    pub track_id: Option<String>,
    pub title: String,
    pub playing: bool,
    /// A track is loaded and not stopped: the bar expands.
    pub has_track: bool,
    /// `0.0..=1.0`.
    pub progress: f32,
    pub thumb_key: Option<String>,
    /// v3.3: the player is muted (coral speaker on the bar).
    pub muted: bool,
}

static TRACK: Mutex<Option<TrackInfo>> = Mutex::new(None);
static CFG: Mutex<Option<TaskbarBarConfig>> = Mutex::new(None);
static DRAWER_OPEN: AtomicBool = AtomicBool::new(false);
static PLAYER_OPEN: AtomicBool = AtomicBool::new(false);
static EXT_FULLSCREEN: AtomicBool = AtomicBool::new(false);
static BAR: AtomicIsize = AtomicIsize::new(0);
/// v4-Step 1: screen rect of the `[❖]` drawer button while the bar is shown
/// (read by the Left-Win toggle on `fluent-shell`).
static DRAWER_ANCHOR: std::sync::Mutex<Option<RECT>> = std::sync::Mutex::new(None);

/// Polish 1: the native taskbar's edge, as last placed (`TaskbarEdge::to_u8`).
static EDGE: AtomicU8 = AtomicU8::new(0);

/// Polish 1: the edge the native taskbar sits on (drawer / mini-player / menus follow it).
pub fn taskbar_edge() -> TaskbarEdge {
    TaskbarEdge::from_u8(EDGE.load(Ordering::Acquire))
}

/// The `[❖]` button's physical screen rect, `None` while the bar is hidden / off.
pub fn drawer_anchor_rect() -> Option<RECT> {
    *crate::state::lock(&DRAWER_ANCHOR)
}

fn drawer_button_rect(l: &Layout) -> RECT {
    if l.full {
        let g = full_geom(l);
        return island_rect(l, g.drawer_x, DRAWER_W);
    }
    let r = l.rect;
    let b = monitor::to_physical(BTN_W, l.scale);
    if l.edge.is_vertical() {
        return RECT { bottom: r.top + b, ..r };
    }
    RECT { right: r.left + b, ..r }
}

/// Polish 1: a span `[m0, m0 + len)` of the full surface's main axis, across
/// the islands, as a physical screen rect.
fn island_rect(l: &Layout, m0: f64, len: f64) -> RECT {
    let r = l.rect;
    let p = |v: f64| monitor::to_physical(v, l.scale);
    let ax = Axes::for_surface(l.edge, l.w_l, l.h_l);
    if ax.vertical {
        RECT { left: r.left + p(ax.c0), top: r.top + p(m0), right: r.left + p(ax.c0 + ax.cl), bottom: r.top + p(m0 + len) }
    } else {
        RECT { left: r.left + p(m0), top: r.top + p(ax.c0), right: r.left + p(m0 + len), bottom: r.top + p(ax.c0 + ax.cl) }
    }
}

/// The player section's screen rect (the mini-player card pops up next to it).
fn player_anchor_rect(l: &Layout) -> RECT {
    let r = l.rect;
    let p = |v: f64| monitor::to_physical(v, l.scale);
    match (l.full, l.edge.is_vertical()) {
        (true, true) => island_rect(l, ISLAND_X, taskbar_full::v_capsule_h(l.expanded)),
        (true, false) => island_rect(l, ISLAND_X, taskbar_full::left_island_right(l.expanded) - ISLAND_X),
        (false, true) => RECT { top: r.top + p(BTN_W + taskbar_full::V_COMPANION_GAP), ..r },
        (false, false) => RECT { left: r.left + p(PLAYER_X), ..r },
    }
}

/// v4-Step 2: the centre island for the items currently shown (v4.1: never
/// under the trailing `[📅]` chip).
fn full_geom(l: &Layout) -> CenterGeom {
    let n = SHOWN_ITEMS.with(|s| s.borrow().len());
    let chip = if chip_on(l) { CAL_CHIP } else { 0.0 };
    if l.edge.is_vertical() {
        return taskbar_full::center_geom(l.h_l - chip, l.center_l, taskbar_full::top_island_bottom(l.expanded), n);
    }
    taskbar_full::center_geom(l.w_l - chip, l.center_l, taskbar_full::left_island_right(l.expanded), n)
}

/// v4.1: main-axis length of the trailing `[📅]` chip (logical px).
pub const CAL_CHIP: f64 = 40.0;

fn chip_on(l: &Layout) -> bool {
    l.full && clock_overlay::chip_wanted()
}

/// Pure: the chip's `(start, length)` on the main axis of a surface `len` long.
pub fn chip_span(len: f64) -> (f64, f64) {
    (len - CAL_CHIP + 2.0, CAL_CHIP - 6.0)
}

/// v4.1: the `[📅]` chip's screen rect.
fn chip_rect(l: &Layout) -> RECT {
    let len = if l.edge.is_vertical() { l.h_l } else { l.w_l };
    let (m0, ml) = chip_span(len);
    island_rect(l, m0, ml)
}

/// v4.1: open / close the calendar from the bar (chip or menu): anchored to
/// the clock overlay, else the chip, else the cursor.
fn toggle_calendar_from_bar() {
    let anchor = clock_overlay::shown_rect().or_else(|| LAYOUT.with(|l| l.get()).filter(chip_on).map(|l| chip_rect(&l))).unwrap_or_else(|| {
        let mut pt = POINT::default();
        // SAFETY: out-param.
        let _ = unsafe { GetCursorPos(&mut pt) };
        RECT { left: pt.x, top: pt.y, right: pt.x + 1, bottom: pt.y + 1 }
    });
    crate::win32::context_overlay::toggle_calendar(anchor, taskbar_edge());
}

/// v4-Step 2: the Left-Win / `[❖]` drawer opens centred on the button (full surface).
pub fn drawer_anchor_centered() -> bool {
    config().mode == TaskbarMode::FullReplace
}
/// Hidden top-level window of `fluent-taskbar`: gets the broadcasts a child
/// never sees (`TaskbarCreated`, theme, display) and owns the context menu.
static HOST: AtomicIsize = AtomicIsize::new(0);
/// The `Shell_TrayWnd` the bar is embedded in (0 = top-level popup fallback).
static PARENT: AtomicIsize = AtomicIsize::new(0);
static MSG_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// Signalled when `fluent-taskbar` finished its teardown.
static DONE: Mutex<Option<std::sync::mpsc::Receiver<()>>> = Mutex::new(None);

/// `WM_APP_TASKBAR_BAR` wParam: re-place / foreground re-assert.
const CMD_PLACE: usize = 0;
const CMD_FOREGROUND: usize = 1;
const CMD_ICONS: usize = 2;

fn post_cmd(cmd: usize) {
    let tid = state::get().map_or(0, |s| s.taskbar_thread_id.load(Ordering::Acquire));
    if tid != 0 {
        // SAFETY: posting to our own message-loop thread.
        if let Err(e) = unsafe { PostThreadMessageW(tid, WM_APP_TASKBAR_BAR, WPARAM(cmd), LPARAM(0)) } {
            tracing::debug!("PostThreadMessageW(fluent-taskbar) failed: {e}");
        }
    }
}

fn post() {
    post_cmd(CMD_PLACE);
}

/// Any thread: re-place the bar (topology / work area / unlock).
pub fn request_place() {
    post();
}

fn config() -> TaskbarBarConfig {
    lock(&CFG).unwrap_or_default()
}

pub fn set_drawer_open(open: bool) {
    if DRAWER_OPEN.swap(open, Ordering::AcqRel) != open {
        post();
    }
}

pub fn set_player_open(open: bool) {
    if PLAYER_OPEN.swap(open, Ordering::AcqRel) != open {
        post();
    }
}

/// The current track id + its thumbnail key (so a sync skips re-resolving it).
pub fn current_track() -> (Option<String>, Option<String>) {
    lock(&TRACK).as_ref().map(|t| (t.track_id.clone(), t.thumb_key.clone())).unwrap_or_default()
}

pub fn set_track(info: TrackInfo) {
    let mut g = lock(&TRACK);
    if g.as_ref() != Some(&info) {
        *g = Some(info);
        drop(g);
        post();
    }
}

/// A thumbnail landed in the cache: adopt it if it is the current track's.
pub fn set_thumb_for(track_id: &str, key: &str) {
    let mut g = lock(&TRACK);
    if let Some(t) = g.as_mut().filter(|t| t.track_id.as_deref() == Some(track_id) && t.thumb_key.as_deref() != Some(key)) {
        t.thumb_key = Some(key.to_string());
        drop(g);
        post();
    }
}

/// Config changed (Settings or the bar itself): cache, tell Settings (the bar
/// config + the edge-entry flag: together they are the v3.3 entry mode), re-place.
pub fn on_config_changed(cfg: &DrawerConfig) {
    *lock(&CFG) = Some(cfg.taskbar_bar);
    if let Some(s) = state::get() {
        let payload = serde_json::json!({ "taskbarBar": cfg.taskbar_bar, "edgeTriggerEnabled": cfg.edge_trigger_enabled });
        let _ = s.app.emit_to(app_drawer::DRAWER_LABEL, EVT_CONFIG, payload);
    }
    // Taskbar pins / mode may have changed: re-merge the app island.
    window_tracker::request_refresh();
    post();
}

/// Any thread (`fluent-icons`): an icon landed — repaint once the burst settles.
pub fn on_icon_ready() {
    post_cmd(CMD_ICONS);
}

/// Foreground changed (shell hook / WinEvent; any thread): yield to real
/// fullscreen apps, else keep the bar at `HWND_TOP` inside `Shell_TrayWnd` —
/// now and once more 80 ms later (one-shot timer, killed on fire).
pub fn on_foreground(ext_fullscreen: bool) {
    EXT_FULLSCREEN.store(ext_fullscreen, Ordering::Release);
    post_cmd(CMD_FOREGROUND);
}

const TIMER_REASSERT: usize = 1;
const REASSERT_DELAY_MS: u32 = 80;
/// v4-Step 2: icons arriving in a burst repaint once.
const TIMER_ICONS: usize = 2;
const ICONS_DELAY_MS: u32 = 60;

/// `fluent-taskbar`: a `WM_APP_TASKBAR_BAR` thread message.
fn handle_cmd(cmd: usize) {
    if cmd == CMD_FOREGROUND {
        window_preview::dismiss("foreground changed");
        REASSERT.with(|c| c.set(true));
        place();
        if let Some(h) = bar_hwnd() {
            // SAFETY: one-shot timer on our own window (killed on its first WM_TIMER).
            unsafe {
                SetTimer(Some(h), TIMER_REASSERT, REASSERT_DELAY_MS, None);
            }
        }
    } else if cmd == CMD_ICONS {
        if let Some(h) = bar_hwnd() {
            if !ICON_TIMER.with(|t| t.replace(true)) {
                // SAFETY: one-shot timer on our own window (killed on its first WM_TIMER).
                unsafe {
                    SetTimer(Some(h), TIMER_ICONS, ICONS_DELAY_MS, None);
                }
            }
        }
    } else {
        place();
    }
}

/// Pure: a screen rect's top-left in `Shell_TrayWnd` client coordinates (the
/// taskbar window has no frame, so its client origin is its window origin).
pub fn to_parent_client(screen_rect: RECT, tray_rect: RECT) -> (i32, i32) {
    (screen_rect.left - tray_rect.left, screen_rect.top - tray_rect.top)
}

// ───────────────────────────── shell-thread state ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    rect: RECT,
    scale: f64,
    w_l: f64,
    h_l: f64,
    tray: RECT,
    notify: Option<RECT>,
    expanded: bool,
    /// v4-Step 2: the full surface (`TaskbarMode::FullReplace`).
    full: bool,
    /// The monitor's centre along the main axis (x, or y on Left / Right),
    /// logical, in surface coordinates (full only).
    center_l: f64,
    /// Polish 1: the native taskbar's edge.
    edge: TaskbarEdge,
}

/// v4-Step 2: a press / drag on a pinned app slot (client px, along the main axis).
#[derive(Debug, Clone, Copy)]
struct AppDrag {
    from: usize,
    start_x: i32,
    x: i32,
    active: bool,
}

/// One app slot as painted.
#[derive(Debug, Clone, PartialEq)]
struct SlotScene {
    initial: String,
    icon: Option<String>,
    windows: u8,
    active: bool,
}

/// An Alt-drag of the Companion bar along the main axis (screen px; `left`
/// is the bar's top on a Left / Right taskbar).
#[derive(Debug, Clone, Copy)]
struct Drag {
    start_x: i32,
    start_left: i32,
    left: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Theme {
    pub light: bool,
    pub accent: (u8, u8, u8),
}

/// Everything a paint depends on: an unchanged key skips the paint.
#[derive(Debug, Clone, PartialEq)]
struct Scene {
    w_px: i32,
    h_px: i32,
    scale_milli: i32,
    expanded: bool,
    hover: Option<HitZone>,
    pressed: Option<HitZone>,
    drawer_open: bool,
    player_open: bool,
    title: String,
    playing: bool,
    muted: bool,
    progress_milli: u16,
    cover_key: Option<String>,
    theme: Theme,
    full: bool,
    edge: TaskbarEdge,
    slots: Vec<SlotScene>,
    geom: Option<CenterGeom>,
    /// `(from, ghost centre x, insertion index)` of an app drag.
    drag: Option<(u16, f64, u16)>,
    /// v4.1: draw the trailing `[📅]` chip.
    chip: bool,
}

thread_local! {
    static SHOWN_ITEMS: RefCell<Arc<Vec<TaskbarAppItem>>> = RefCell::new(Arc::new(Vec::new()));
    static APP_DRAG: Cell<Option<AppDrag>> = const { Cell::new(None) };
    static ICON_TIMER: Cell<bool> = const { Cell::new(false) };
    static TRAY_HOOK: Cell<isize> = const { Cell::new(0) };
    static RENDERER: RefCell<Option<Renderer>> = const { RefCell::new(None) };
    static LAYOUT: Cell<Option<Layout>> = const { Cell::new(None) };
    static SHOWN: Cell<bool> = const { Cell::new(false) };
    static HOVER: Cell<Option<HitZone>> = const { Cell::new(None) };
    static DOWN: Cell<Option<HitZone>> = const { Cell::new(None) };
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
    static THEME: Cell<Option<Theme>> = const { Cell::new(None) };
    static LAST: RefCell<Option<Scene>> = const { RefCell::new(None) };
    static REASSERT: Cell<bool> = const { Cell::new(true) };
    static PLACING: Cell<bool> = const { Cell::new(false) };
    static FG_HOOK: Cell<isize> = const { Cell::new(0) };
}

fn bar_hwnd() -> Option<HWND> {
    let h = BAR.load(Ordering::Acquire);
    (h != 0).then(|| hwnd_from(h))
}

pub(crate) fn theme() -> Theme {
    THEME.with(|t| match t.get() {
        Some(th) => th,
        None => {
            let th = load_theme();
            t.set(Some(th));
            th
        }
    })
}

pub(crate) fn load_theme() -> Theme {
    Theme { light: system_uses_light_theme(), accent: accent_rgb() }
}

/// The taskbar's own theme: `SystemUsesLightTheme` (not the apps' setting).
fn system_uses_light_theme() -> bool {
    let sk = WideString::new(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let v = WideString::new("SystemUsesLightTheme");
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: DWORD out-param with its size.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, sk.pcwstr(), v.pcwstr(), RRF_RT_REG_DWORD, None, Some((&mut data as *mut u32).cast()), Some(&mut size)) };
    r.is_ok() && data != 0
}

/// `DwmGetColorizationColor` (0xAARRGGBB); `None` → the theme default.
fn accent_rgb() -> (u8, u8, u8) {
    let (mut c, mut opaque) = (0u32, windows::core::BOOL(0));
    // SAFETY: out-params.
    if unsafe { DwmGetColorizationColor(&mut c, &mut opaque) }.is_ok() && c & 0x00FF_FFFF != 0 {
        ((c >> 16) as u8, (c >> 8) as u8, c as u8)
    } else {
        (0, 0, 0)
    }
}

/// Accent for the theme: the system's, else #60A5FA (dark) / #0067C0 (light).
pub(crate) fn accent_for(t: Theme) -> (u8, u8, u8) {
    if t.accent != (0, 0, 0) {
        t.accent
    } else if t.light {
        (0x00, 0x67, 0xC0)
    } else {
        (0x60, 0xA5, 0xFA)
    }
}

// ───────────────────────────── window ─────────────────────────────

/// Starts `fluent-taskbar` (once, from `fluent-shell` start-up). The bar is a
/// cross-process child of Explorer's `Shell_TrayWnd`, which links this
/// thread's input queue with the taskbar's: it gets a thread of its own so
/// the shell thread's hook, OLE drop targets and backdrops stay isolated.
pub fn spawn(cfg: TaskbarBarConfig) {
    *lock(&CFG) = Some(cfg);
    let (tx, rx) = std::sync::mpsc::channel();
    *lock(&DONE) = Some(rx);
    let started = std::thread::Builder::new().name("fluent-taskbar".into()).spawn(move || {
        run();
        let _ = tx.send(());
    });
    if let Err(e) = started {
        lock(&DONE).take();
        tracing::error!("fluent-taskbar thread failed to start: {e}; tray + edge strips still work");
    }
}

/// `Shared::shutdown`: `WM_QUIT` → hide, un-parent, destroy, then wait ≤ 1 s
/// (a hung Explorer never blocks our exit).
pub fn shutdown() {
    let tid = state::get().map_or(0, |s| s.taskbar_thread_id.swap(0, Ordering::AcqRel));
    if tid != 0 {
        // SAFETY: posting to our own message-loop thread.
        let _ = unsafe { PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
    if let Some(rx) = lock(&DONE).take() {
        if rx.recv_timeout(std::time::Duration::from_secs(1)).is_err() {
            tracing::debug!("fluent-taskbar did not finish its teardown within 1 s");
        }
    }
}

fn register_class(name: &WideString, proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) {
    // SAFETY: class registration on the calling thread.
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: hinst.into(),
            lpszClassName: name.pcwstr(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

/// The `fluent-taskbar` thread: host window, bar, WinEvent hook, pump, teardown.
fn run() {
    let Some(shared) = state::get() else { return };
    // SAFETY: registered-message id + forcing this thread's message queue
    // into existence before its id is published.
    unsafe {
        MSG_TASKBAR_CREATED.store(RegisterWindowMessageW(WideString::new("TaskbarCreated").pcwstr()), Ordering::Relaxed);
        let mut m = MSG::default();
        let _ = PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE);
        shared.taskbar_thread_id.store(GetCurrentThreadId(), Ordering::Release);
    }
    let (bar_class, host_class) = (WideString::new("FluentOSTaskbarBar"), WideString::new("FluentOSTaskbarHost"));
    register_class(&bar_class, bar_proc);
    register_class(&host_class, host_proc);
    // SAFETY: a hidden, never-shown top-level window on this thread.
    let host = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            host_class.pcwstr(),
            WideString::new("FluentOS Taskbar Host").pcwstr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        )
    };
    if let Ok(h) = host {
        HOST.store(hwnd_raw(h), Ordering::Release);
    }
    let d2d = RENDERER.with(|r| {
        let mut r = r.borrow_mut();
        if r.is_none() {
            *r = Renderer::new().map_err(|e| tracing::warn!("taskbar bar: Direct2D init failed: {e}")).ok();
        }
        r.is_some()
    });
    let cfg = config();
    match create_bar() {
        Some(_) => tracing::info!(
            "FluentOSTaskbarBar created on fluent-taskbar ({}, Direct2D {}, enabled={}, {:?} +{} px)",
            if PARENT.load(Ordering::Acquire) != 0 { "child of Shell_TrayWnd" } else { "top-level fallback" },
            if d2d { "initialized" } else { "unavailable" },
            cfg.enabled,
            cfg.anchor,
            cfg.offset_px
        ),
        None => tracing::error!("taskbar bar creation failed; tray + edge strips still work"),
    }
    // SAFETY: out-of-context hook, delivered through this thread's pump.
    let hook = unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(fg_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) };
    let tracker_hooks = window_tracker::install_hooks();
    window_preview::create(preview_request);
    clock_overlay::create();
    install_tray_hook();
    place();

    let mut msg = MSG::default();
    loop {
        // SAFETY: standard pump; 0 = WM_QUIT, -1 = error.
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 <= 0 {
            break;
        }
        if msg.hwnd.0.is_null() && msg.message == WM_APP_TASKBAR_BAR {
            handle_cmd(msg.wParam.0);
            continue;
        }
        // SAFETY: dispatching a retrieved message.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Teardown: nothing of ours may stay inside Explorer's taskbar.
    // SAFETY: our own hook and windows, on their owning thread.
    unsafe {
        if !hook.0.is_null() {
            let _ = UnhookWinEvent(hook);
        }
        window_tracker::uninstall_hooks(tracker_hooks);
        window_preview::destroy();
        clock_overlay::destroy();
        uninstall_tray_hook();
        if let Some(h) = bar_hwnd() {
            detach_and_destroy(h);
        }
        let host = HOST.swap(0, Ordering::AcqRel);
        if host != 0 {
            let _ = DestroyWindow(hwnd_from(host));
        }
    }
    RENDERER.with(|r| r.borrow_mut().take());
    tracing::info!("fluent-taskbar stopped: taskbar bar hidden, detached from Shell_TrayWnd and destroyed");
}

/// Creates the (hidden) bar and embeds it in `Shell_TrayWnd`.
fn create_bar() -> Option<HWND> {
    // SAFETY: window creation on the calling (pumping) thread.
    let h = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
            WideString::new("FluentOSTaskbarBar").pcwstr(),
            WideString::new("FluentOS Taskbar Bar").pcwstr(),
            WS_POPUP | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            None,
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        )
    }
    .ok()?;
    BAR.store(hwnd_raw(h), Ordering::Release);
    attach(h);
    Some(h)
}

fn find_tray() -> Option<HWND> {
    // SAFETY: read-only lookup.
    unsafe { FindWindowW(WideString::new("Shell_TrayWnd").pcwstr(), PCWSTR::null()) }.ok()
}

/// `WS_POPUP` → `WS_CHILD | WS_CLIPSIBLINGS` (no `WS_EX_TOPMOST`), then
/// `SetParent(Shell_TrayWnd)`. Explorer's own windows and styles are never touched.
/// On failure: a `WS_POPUP | WS_EX_TOPMOST` bar over the taskbar (v3.2 behaviour).
fn attach(h: HWND) {
    let Some(tray) = find_tray() else {
        set_popup_style(h);
        return;
    };
    // SAFETY: style edits + re-parenting of our own window, on its owning thread.
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
        SetWindowLongPtrW(h, GWL_STYLE, ((style & !WS_POPUP.0) | WS_CHILD.0 | WS_CLIPSIBLINGS.0) as isize);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(h, GWL_EXSTYLE, (ex & !WS_EX_TOPMOST.0) as isize);
        let res = SetParent(h, Some(tray));
        if GetParent(h).ok() == Some(tray) {
            PARENT.store(hwnd_raw(tray), Ordering::Release);
            let _ = SetWindowPos(h, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            tracing::info!("taskbar bar embedded in Shell_TrayWnd (layered child, HWND_TOP)");
        } else {
            let e = res.err().map_or_else(|| "parent unchanged".to_string(), |e| e.to_string());
            set_popup_style(h);
            tracing::warn!("SetParent(Shell_TrayWnd) failed ({e}); falling back to a topmost popup over the taskbar");
        }
    }
}

fn set_popup_style(h: HWND) {
    PARENT.store(0, Ordering::Release);
    // SAFETY: style edits on our own top-level window.
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
        SetWindowLongPtrW(h, GWL_STYLE, ((style & !WS_CHILD.0) | WS_POPUP.0) as isize);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(h, GWL_EXSTYLE, (ex | WS_EX_TOPMOST.0) as isize);
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }
}

/// Hide → un-parent → destroy (teardown / re-attach after an Explorer restart).
fn detach_and_destroy(h: HWND) {
    // SAFETY: our own window, on its owning thread.
    unsafe {
        let _ = KillTimer(Some(h), TIMER_REASSERT);
        if IsWindow(Some(h)).as_bool() {
            let _ = ShowWindow(h, SW_HIDE);
            if PARENT.load(Ordering::Acquire) != 0 {
                let _ = SetParent(h, None);
            }
            let _ = DestroyWindow(h);
        }
    }
    BAR.store(0, Ordering::Release);
    PARENT.store(0, Ordering::Release);
    reset_ui_state();
}

fn reset_ui_state() {
    *crate::state::lock(&DRAWER_ANCHOR) = None;
    LAYOUT.with(|l| l.set(None));
    SHOWN.with(|s| s.set(false));
    HOVER.with(|h| h.set(None));
    DOWN.with(|d| d.set(None));
    TRACKING.with(|t| t.set(false));
    DRAG.with(|d| d.set(None));
    APP_DRAG.with(|d| d.set(None));
    ICON_TIMER.with(|t| t.set(false));
    LAST.with(|l| *l.borrow_mut() = None);
}

/// `TaskbarCreated` (Explorer restarted): re-create + re-attach unless the bar
/// is still a live child of the new `Shell_TrayWnd`.
fn on_taskbar_created() {
    let tray = find_tray();
    // SAFETY: read-only window queries.
    let intact = bar_hwnd().is_some_and(|h| unsafe { IsWindow(Some(h)).as_bool() && tray.is_some() && GetParent(h).ok() == tray });
    if !intact {
        if let Some(h) = bar_hwnd() {
            detach_and_destroy(h);
        }
        reset_ui_state();
        let _ = create_bar();
        tracing::info!("taskbar re-created (Explorer restarted): bar re-attached ({})", if PARENT.load(Ordering::Acquire) != 0 { "child of the new Shell_TrayWnd" } else { "top-level fallback" });
    }
    install_tray_hook();
    clock_overlay::on_taskbar_created();
    REASSERT.with(|r| r.set(true));
    window_preview::dismiss("explorer restarted");
    place();
    window_tracker::request_refresh();
    // v4-Step 3: a new Explorer brings the desktop icons back — re-hide them
    // once Progman / SysListView32 exist again.
    if state::get().is_some_and(|s| s.config().hide_desktop_icons) {
        let _ = std::thread::Builder::new().name("fluent-icons-reapply".into()).spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(DESKTOP_ICONS_REAPPLY_MS));
            match crate::win32::desktop_icons::set_hidden(true) {
                Ok(_) => tracing::info!("desktop icons re-hidden after the Explorer restart"),
                Err(e) => tracing::info!("desktop icons could not be re-hidden after the Explorer restart: {e}"),
            }
        });
    }
}

/// Delay before re-hiding the desktop icons in a restarted Explorer.
const DESKTOP_ICONS_REAPPLY_MS: u64 = 400;

/// v4-Step 2: `TrayNotifyWnd` of the current Explorer (its moves re-place the surface).
static NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);

/// `fluent-taskbar`: `EVENT_OBJECT_LOCATIONCHANGE` from Explorer, filtered to
/// `TrayNotifyWnd` — the tray growing / shrinking moves the surface's right
/// edge so the native tray and its `^` chevron are never covered (no polling).
fn install_tray_hook() {
    uninstall_tray_hook();
    let Some(tray) = find_tray() else { return };
    // SAFETY: read-only lookups + an out-of-context hook on this pumping thread.
    unsafe {
        let notify = FindWindowExW(Some(tray), None, WideString::new("TrayNotifyWnd").pcwstr(), PCWSTR::null()).ok();
        NOTIFY_HWND.store(notify.map_or(0, hwnd_raw), Ordering::Release);
        let mut pid = 0u32;
        GetWindowThreadProcessId(tray, Some(&mut pid));
        if pid == 0 || notify.is_none() {
            return;
        }
        let h = SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, None, Some(tray_event), pid, 0, WINEVENT_OUTOFCONTEXT);
        TRAY_HOOK.with(|t| t.set(h.0 as isize));
    }
}

fn uninstall_tray_hook() {
    let h = TRAY_HOOK.with(|t| t.replace(0));
    if h != 0 {
        // SAFETY: our own hook, on its owning thread.
        let _ = unsafe { UnhookWinEvent(HWINEVENTHOOK(h as *mut _)) };
    }
}

unsafe extern "system" fn tray_event(_: HWINEVENTHOOK, _: u32, hwnd: HWND, id_object: i32, id_child: i32, _: u32, _: u32) {
    if id_object == 0 && id_child == 0 && hwnd_raw(hwnd) == NOTIFY_HWND.load(Ordering::Acquire) && config().mode == TaskbarMode::FullReplace {
        // v4.1: the tray moved / resized — the clock may have too.
        if config().custom_clock {
            clock_overlay::request_lookup();
        }
        place();
    }
}

/// `EVENT_SYSTEM_FOREGROUND` (Start / Search / tray clicks don't always reach the shell hook).
unsafe extern "system" fn fg_event(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    note_foreground(hwnd);
    on_foreground(shell_ops::is_fullscreen_active());
}

/// The taskbar of the primary monitor, its system tray and its monitor.
fn taskbar_geometry() -> Option<(RECT, Option<RECT>, MonitorInfo)> {
    // SAFETY: read-only window queries.
    unsafe {
        let tray_wnd = FindWindowW(WideString::new("Shell_TrayWnd").pcwstr(), PCWSTR::null()).ok()?;
        let mut tray = RECT::default();
        GetWindowRect(tray_wnd, &mut tray).ok()?;
        let notify = FindWindowExW(Some(tray_wnd), None, WideString::new("TrayNotifyWnd").pcwstr(), PCWSTR::null()).ok().and_then(|n| {
            let mut r = RECT::default();
            GetWindowRect(n, &mut r).ok().map(|_| r).filter(util::rect_area_nonzero)
        });
        let mon = monitor::info_for(MonitorFromWindow(tray_wnd, MONITOR_DEFAULTTONEAREST))?;
        Some((tray, notify, mon))
    }
}

fn expanded() -> bool {
    lock(&TRACK).as_ref().is_some_and(|t| t.has_track)
}

/// Re-computes visibility + geometry; moves / hides / repaints only on change.
pub fn place() {
    let Some(hwnd) = bar_hwnd() else { return };
    if PLACING.with(|p| p.replace(true)) {
        return; // a synchronous WM_DPICHANGED from our own move
    }
    let cfg = config();
    let ext_fs = EXT_FULLSCREEN.load(Ordering::Acquire);
    if cfg.mode == TaskbarMode::FullReplace && !APP_DRAG.with(|d| d.get()).is_some_and(|d| d.active) {
        SHOWN_ITEMS.with(|s| *s.borrow_mut() = window_tracker::snapshot());
    }
    let planned = taskbar_geometry().map(|(tray, notify, mon)| {
        let s = mon.scale.max(0.5);
        let exp = expanded();
        // Polish 1: Bottom / Top / Left / Right — the layout follows the native taskbar.
        let edge = taskbar_full::detect_taskbar_edge(&tray, &mon.rect);
        if EDGE.swap(edge.to_u8(), Ordering::AcqRel) != edge.to_u8() {
            tracing::info!("taskbar edge: {edge:?}");
        }
        if cfg.mode == TaskbarMode::FullReplace {
            // v4-Step 2: the taskbar up to the native tray (+ chevron), kept free.
            let rect = taskbar_full::surface_rect_edge(&tray, notify, f64::from(cfg.tray_margin_px), s, edge);
            let (w_l, h_l) = (monitor::to_logical(rect.right - rect.left, s), monitor::to_logical(rect.bottom - rect.top, s));
            let center_l = if edge.is_vertical() {
                monitor::to_logical((mon.rect.top + mon.rect.bottom) / 2 - rect.top, s)
            } else {
                monitor::to_logical((mon.rect.left + mon.rect.right) / 2 - rect.left, s)
            };
            return (tray, mon, Layout { rect, scale: s, w_l, h_l, tray, notify, expanded: exp, full: true, center_l, edge });
        }
        if edge.is_vertical() {
            let (_, w_l) = taskbar_full::v_cross(monitor::to_logical(tray.right - tray.left, s));
            let h_l = taskbar_full::companion_v_len(exp);
            let mut rect = taskbar_full::companion_v_rect(tray, notify, cfg.anchor, f64::from(cfg.offset_px), h_l, w_l, s);
            if let Some(d) = DRAG.with(|d| d.get()) {
                let h = rect.bottom - rect.top;
                rect.top = d.left;
                rect.bottom = d.left + h;
            }
            return (tray, mon, Layout { rect, scale: s, w_l, h_l, tray, notify, expanded: exp, full: false, center_l: 0.0, edge });
        }
        let (w_l, h_l) = (bar_width(exp), bar_height(monitor::to_logical(tray.bottom - tray.top, s)));
        let mut rect = bar_rect(tray, notify, cfg.anchor, f64::from(cfg.offset_px), w_l, h_l, s);
        if let Some(d) = DRAG.with(|d| d.get()) {
            let w = rect.right - rect.left;
            rect.left = d.left;
            rect.right = d.left + w;
        }
        (tray, mon, Layout { rect, scale: s, w_l, h_l, tray, notify, expanded: exp, full: false, center_l: 0.0, edge })
    });
    let visible = planned.as_ref().is_some_and(|(tray, mon, _)| bar_visible(cfg.enabled, ext_fs, Some(tray), &mon.rect));
    // v4.1: the clock overlay follows the bar (FullReplace + customClock only).
    let clock_ctx = planned.as_ref().map_or(
        clock_overlay::ClockCtx { wanted: false, tray: RECT::default(), notify: None, scale: 1.0, edge: TaskbarEdge::Bottom, show_seconds: false },
        |(tray, _, l)| clock_overlay::ClockCtx {
            wanted: visible && cfg.mode == TaskbarMode::FullReplace && cfg.custom_clock,
            tray: *tray,
            notify: l.notify,
            scale: l.scale,
            edge: l.edge,
            show_seconds: cfg.clock_show_seconds,
        },
    );
    match planned.filter(|_| visible).map(|(_, _, l)| l) {
        None => {
            if SHOWN.with(|s| s.replace(false)) {
                // SAFETY: our own window on its owning thread.
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                end_drag(false);
                tracing::debug!("taskbar bar hidden");
            }
            *crate::state::lock(&DRAWER_ANCHOR) = None;
            LAYOUT.with(|l| l.set(None));
        }
        Some(layout) => {
            let (rect, s, exp) = (layout.rect, layout.scale, layout.expanded);
            *crate::state::lock(&DRAWER_ANCHOR) = Some(drawer_button_rect(&layout));
            let moved = LAYOUT.with(|l| l.replace(Some(layout))) != Some(layout);
            paint(hwnd, moved);
            let was_shown = SHOWN.with(|s| s.replace(true));
            let reassert = REASSERT.with(|r| r.replace(false));
            let embedded = PARENT.load(Ordering::Acquire) != 0;
            if embedded && (moved || !was_shown || reassert) {
                // Child of Shell_TrayWnd: parent-client position, HWND_TOP above
                // its XAML `DesktopWindowContentBridge`.
                let (x, y) = to_parent_client(rect, layout.tray);
                // SAFETY: our own window, on its owning thread.
                unsafe {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOP), x, y, rect.right - rect.left, rect.bottom - rect.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
            } else if !embedded && (!was_shown || reassert) {
                // SAFETY: our own window; topmost band above the (topmost) taskbar.
                unsafe {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
            }
            if !was_shown {
                tracing::info!(
                    "taskbar bar shown at ({}, {}) {}x{} px (scale {:.2}, {}, {}, {})",
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    s,
                    if layout.full { "full surface, tray kept free" } else { "compact" },
                    if exp { "playback" } else { "idle" },
                    if embedded { "in Shell_TrayWnd" } else { "topmost popup" }
                );
                tracing::info!("taskbar bar edge: {:?}", layout.edge);
            }
        }
    }
    PLACING.with(|p| p.set(false));
    clock_overlay::sync(clock_ctx);
    // v4-Step 3: the hover preview follows the items; anything that hides the
    // surface or opens the drawer / Companion mode closes it.
    let full_shown = SHOWN.with(|s| s.get()) && LAYOUT.with(|l| l.get()).is_some_and(|l| l.full);
    if !full_shown || DRAWER_OPEN.load(Ordering::Acquire) || ext_fs {
        window_preview::dismiss(if DRAWER_OPEN.load(Ordering::Acquire) { "drawer open" } else { "surface hidden / compact" });
    } else {
        window_preview::on_items_changed();
    }
}

/// v4-Step 3: `window_preview`'s resolver — the hover request for a visible
/// running slot (`None` = gone, overflowed, idle or not the full surface).
fn preview_request(key: &str) -> Option<window_preview::PreviewRequest> {
    let l = LAYOUT.with(|l| l.get()).filter(|l| l.full)?;
    let g = full_geom(&l);
    let items = SHOWN_ITEMS.with(|s| s.borrow().clone());
    let (i, it) = items.iter().enumerate().find(|(_, it)| it.key == key)?;
    if i >= g.visible || it.windows.is_empty() {
        return None;
    }
    let (_, _, mon) = taskbar_geometry()?;
    let anchor = island_rect(&l, g.slot_x(i), g.slot_w);
    let t = theme();
    Some(window_preview::PreviewRequest {
        key: it.key.clone(),
        name: it.name.clone(),
        icon: icons::cache().asset_for(it.icon_id()),
        windows: it.windows.iter().map(|w| window_preview::PreviewWindow { hwnd: w.hwnd, title: w.title.clone(), minimized: w.minimized }).collect(),
        anchor,
        tray: l.tray,
        edge: l.edge,
        work: mon.work,
        scale: l.scale,
        light: t.light,
        accent: accent_for(t),
    })
}

/// v4-Step 3: feeds the preview's handoff with the slot under the pointer.
fn preview_hover(z: Option<HitZone>) {
    let pressed = DOWN.with(|d| d.get()).is_some() || APP_DRAG.with(|d| d.get()).is_some_and(|d| d.active) || DRAG.with(|d| d.get()).is_some();
    let key = match z {
        Some(HitZone::App(i)) if is_full() && !pressed => shown_item(usize::from(i)).filter(|it| !it.windows.is_empty()).map(|it| it.key),
        _ => None,
    };
    window_preview::slot_hover(key);
}

fn scene(l: &Layout) -> Scene {
    let t = lock(&TRACK).clone().unwrap_or_default();
    let app_drag = APP_DRAG.with(|d| d.get()).filter(|d| d.active);
    let pressed = DOWN.with(|d| d.get()).filter(|_| DRAG.with(|d| d.get()).is_none() && app_drag.is_none());
    let (slots, geom, drag) = if l.full {
        let items = SHOWN_ITEMS.with(|s| s.borrow().clone());
        let cache = icons::cache();
        let slots = items
            .iter()
            .map(|it| SlotScene { initial: monogram(&it.name), icon: cache.asset_for(it.icon_id()), windows: it.windows.len().min(255) as u8, active: it.active })
            .collect();
        let g = full_geom(l);
        let n_pinned = items.iter().take_while(|i| i.pinned).count();
        let drag = app_drag.map(|d| {
            let x = f64::from(d.x) / l.scale;
            (d.from as u16, x, taskbar_full::drop_index(x, &g, n_pinned) as u16)
        });
        (slots, Some(g), drag)
    } else {
        (Vec::new(), None, None)
    };
    let cover_key = t.thumb_key.filter(|k| crate::asset_cache::thumb().contains(k));
    Scene {
        w_px: l.rect.right - l.rect.left,
        h_px: l.rect.bottom - l.rect.top,
        scale_milli: (l.scale * 1000.0).round() as i32,
        expanded: l.expanded,
        hover: HOVER.with(|h| h.get()),
        pressed,
        drawer_open: DRAWER_OPEN.load(Ordering::Acquire),
        player_open: PLAYER_OPEN.load(Ordering::Acquire),
        title: if l.expanded { t.title } else { String::new() },
        playing: t.playing,
        muted: t.muted,
        progress_milli: if l.expanded { (t.progress.clamp(0.0, 1.0) * 1000.0).round() as u16 } else { 0 },
        cover_key: if l.expanded { cover_key } else { None },
        theme: theme(),
        full: l.full,
        edge: l.edge,
        slots,
        geom,
        drag,
        chip: chip_on(l),
    }
}

/// The monogram shown while an app's icon loads: its first letter / ideograph.
fn monogram(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

/// Paints when the scene changed (or `moved`: `UpdateLayeredWindow` also positions).
fn paint(hwnd: HWND, moved: bool) {
    let Some(l) = LAYOUT.with(|l| l.get()) else { return };
    let sc = scene(&l);
    if !moved && LAST.with(|p| p.borrow().as_ref() == Some(&sc)) {
        return;
    }
    let (w, h) = (sc.w_px.max(1), sc.h_px.max(1));
    // SAFETY: GDI objects created, selected and released in this scope.
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        match CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(dib) => {
                let old = SelectObject(mem, HGDIOBJ(dib.0));
                let drawn = RENDERER.with(|r| {
                    let mut r = r.borrow_mut();
                    if r.is_none() {
                        *r = Renderer::new().ok();
                    }
                    let res = r.as_mut().map(|rd| rd.draw(mem, w, h, &sc, l.w_l, l.h_l));
                    match res {
                        Some(Ok(())) => true,
                        Some(Err(e)) => {
                            tracing::debug!("taskbar bar draw failed ({e}); recreating the render target");
                            *r = None;
                            false
                        }
                        None => false,
                    }
                });
                if drawn {
                    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                    let dst = POINT { x: l.rect.left, y: l.rect.top };
                    // Embedded child: pixels + size only; SetWindowPos owns the
                    // parent-client position (no screen-vs-client mismatch).
                    let pdst = (PARENT.load(Ordering::Acquire) == 0).then_some(&dst as *const POINT);
                    let size = SIZE { cx: w, cy: h };
                    let src = POINT::default();
                    if let Err(e) = UpdateLayeredWindow(hwnd, Some(screen), pdst, Some(&size), Some(mem), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA) {
                        tracing::debug!("taskbar bar UpdateLayeredWindow failed: {e}");
                    } else {
                        LAST.with(|p| *p.borrow_mut() = Some(sc));
                    }
                }
                SelectObject(mem, old);
                let _ = DeleteObject(HGDIOBJ(dib.0));
            }
            Err(e) => tracing::debug!("taskbar bar CreateDIBSection failed: {e}"),
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
}

fn repaint() {
    if let Some(h) = bar_hwnd() {
        paint(h, false);
    }
}

fn zone_at(x_px: i32, y_px: i32) -> Option<HitZone> {
    let l = LAYOUT.with(|l| l.get())?;
    let (x, y) = (f64::from(x_px) / l.scale, f64::from(y_px) / l.scale);
    if chip_on(&l) {
        let (m, len) = if l.edge.is_vertical() { (y, l.h_l) } else { (x, l.w_l) };
        if m >= len - CAL_CHIP {
            return Some(HitZone::Calendar);
        }
    }
    match (l.full, l.edge.is_vertical()) {
        (true, true) => taskbar_full::full_hit_test_v(x, y, l.w_l, l.expanded, &full_geom(&l)),
        (true, false) => taskbar_full::full_hit_test(x, y, l.h_l, l.expanded, &full_geom(&l)),
        (false, true) => taskbar_full::companion_v_hit(x, y, l.w_l, l.expanded),
        (false, false) => hit_test(x, y, l.expanded, l.h_l),
    }
}

/// Polish 1: a client point's main-axis coordinate (y on a Left / Right taskbar).
fn main_coord(x: i32, y: i32) -> i32 {
    if LAYOUT.with(|l| l.get()).is_some_and(|l| l.edge.is_vertical()) {
        y
    } else {
        x
    }
}

fn is_full() -> bool {
    LAYOUT.with(|l| l.get()).is_some_and(|l| l.full)
}

fn shown_item(i: usize) -> Option<TaskbarAppItem> {
    SHOWN_ITEMS.with(|s| s.borrow().get(i).cloned())
}

fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    (i32::from(lp.0 as u16 as i16), i32::from((lp.0 >> 16) as u16 as i16))
}

fn set_hover(z: Option<HitZone>) {
    if HOVER.with(|h| h.replace(z)) != z {
        repaint();
    }
}

fn act(zone: HitZone) {
    match zone {
        HitZone::Drawer => {
            window_preview::dismiss("drawer");
            let Some(l) = LAYOUT.with(|l| l.get()) else { return };
            if l.full {
                app_drawer::toggle_from_taskbar_centered(drawer_button_rect(&l));
            } else {
                app_drawer::toggle_from_taskbar(drawer_button_rect(&l));
            }
        }
        HitZone::PlayerIcon | HitZone::PlayerBody => {
            // v3.3: the card pops up right above the bar's player section.
            let Some(l) = LAYOUT.with(|l| l.get()) else { return };
            mini_player::toggle_from_taskbar(player_anchor_rect(&l));
        }
        HitZone::App(i) => app_click(usize::from(i)),
        HitZone::Overflow => {
            if let Some(h) = bar_hwnd() {
                overflow_menu(h);
            }
        }
        HitZone::Calendar => {
            window_preview::dismiss("calendar");
            toggle_calendar_from_bar();
        }
        HitZone::Prev => mini_player::on_hotkey("prev"),
        HitZone::PlayPause => mini_player::on_hotkey("play_pause"),
        HitZone::Next => mini_player::on_hotkey("next"),
        HitZone::Mute => mini_player::on_hotkey("mute"),
    }
}

// ───────────────────────────── v4-Step 2: app slots ─────────────────────────────

// ── v4-Step 3 Polish 1: the real pre-click foreground ──
//
// The bar is a child of `Shell_TrayWnd`: pressing it makes the taskbar the
// foreground window before WM_LBUTTONUP, so `GetForegroundWindow()` at click
// time is useless. The last foreground window that is not the taskbar (or one
// of ours) is tracked instead and snapshotted on WM_LBUTTONDOWN.

/// The last foreground window that isn't the taskbar / ours (0 = none known).
static LAST_APP_FG: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    /// The effective foreground snapshotted when an app slot was pressed.
    static PRESS_FG: Cell<isize> = const { Cell::new(0) };
}

/// Pure: window classes that are the taskbar itself or FluentOS's own shell windows.
pub fn is_taskbar_shell_class(class: &str) -> bool {
    matches!(class, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "FluentOSTaskbarBar" | "FluentOSTaskbarHost" | "FluentOSWindowPreview")
}

/// Pure: the foreground to act on — the live one unless it is the taskbar /
/// ours (or none), then the last app foreground.
pub fn resolve_effective_fg(live_fg: isize, live_is_taskbar: bool, last_app_fg: isize) -> isize {
    if live_fg != 0 && !live_is_taskbar {
        live_fg
    } else {
        last_app_fg
    }
}

/// Our process's windows and the taskbar classes never count as "the app in front".
fn is_taskbar_or_own(h: HWND) -> bool {
    if h.0.is_null() {
        return true;
    }
    let mut pid = 0u32;
    // SAFETY: read-only query.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid == std::process::id() || is_taskbar_shell_class(&util::class_name(h))
}

/// Records a foreground change (WinEvent hook / our own activation).
fn note_foreground(h: HWND) {
    if !is_taskbar_or_own(h) {
        LAST_APP_FG.store(hwnd_raw(h), Ordering::Release);
    }
}

/// The foreground the user saw before touching the bar.
fn effective_fg() -> isize {
    // SAFETY: read-only query.
    let live = unsafe { GetForegroundWindow() };
    resolve_effective_fg(hwnd_raw(live), is_taskbar_or_own(live), LAST_APP_FG.load(Ordering::Acquire))
}

fn root_owner(h: isize) -> isize {
    if h == 0 {
        return 0;
    }
    // SAFETY: read-only query.
    hwnd_raw(unsafe { GetAncestor(hwnd_from(h), GA_ROOTOWNER) })
}

/// What a click on an app slot does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppClickAction {
    Launch,
    Minimize(isize),
    Activate(isize),
}

/// Pure: `hwnd` is the effective foreground (or the owner of a dialog in front).
pub fn matches_fg(hwnd: isize, effective_fg: isize, effective_fg_root_owner: isize) -> bool {
    hwnd != 0 && (hwnd == effective_fg || (effective_fg_root_owner != 0 && hwnd == effective_fg_root_owner))
}

/// Pure: idle → launch; one window → minimize when it is in front, else
/// restore + focus; several → the next after the one in front, else the topmost.
pub fn decide_app_click(windows: &[TrackedWindow], effective_fg: isize, effective_fg_root_owner: isize, topmost_hwnd: isize) -> AppClickAction {
    match windows {
        [] => AppClickAction::Launch,
        [w] => {
            if !w.minimized && (matches_fg(w.hwnd, effective_fg, effective_fg_root_owner) || (effective_fg == 0 && w.active)) {
                AppClickAction::Minimize(w.hwnd)
            } else {
                AppClickAction::Activate(w.hwnd)
            }
        }
        ws => match ws.iter().position(|w| !w.minimized && matches_fg(w.hwnd, effective_fg, effective_fg_root_owner)) {
            Some(p) => AppClickAction::Activate(ws[(p + 1) % ws.len()].hwnd),
            None => AppClickAction::Activate(topmost_hwnd),
        },
    }
}

/// Click on an app slot, using the foreground snapshotted on the press.
fn app_click(i: usize) {
    let fg = PRESS_FG.with(|c| c.replace(0));
    app_click_with(i, if fg != 0 { fg } else { effective_fg() });
}

fn app_click_with(i: usize, fg: isize) {
    let Some(it) = shown_item(i) else { return };
    // Live minimized state: the tracker snapshot may lag a fast double click.
    let windows: Vec<TrackedWindow> = it
        .windows
        .iter()
        .map(|w| {
            // SAFETY: read-only query.
            TrackedWindow { minimized: unsafe { IsIconic(hwnd_from(w.hwnd)) }.as_bool(), ..w.clone() }
        })
        .collect();
    let topmost = if windows.len() > 1 { topmost_of(&windows) } else { 0 };
    match decide_app_click(&windows, fg, root_owner(fg), topmost) {
        AppClickAction::Launch => launch_item(&it, false),
        AppClickAction::Minimize(h) => {
            // SAFETY: plain window-manager call on a foreign top-level window.
            let _ = unsafe { ShowWindowAsync(hwnd_from(h), SW_MINIMIZE) };
            let last = LAST_APP_FG.load(Ordering::Acquire);
            if last == h || root_owner(last) == h {
                LAST_APP_FG.store(0, Ordering::Release); // a quick next click restores
            }
            tracing::debug!("taskbar: minimized {} ({h:#x})", it.name);
        }
        AppClickAction::Activate(h) => activate_window(hwnd_from(h)),
    }
}

/// The group's window highest in the z-order (the one used last).
fn topmost_of(ws: &[TrackedWindow]) -> isize {
    running_windows::top_level_windows().into_iter().find(|h| ws.iter().any(|w| w.hwnd == *h)).unwrap_or(ws[0].hwnd)
}

/// Restore (if minimized) + foreground. The click on our bar gave this
/// process the last input event, so the foreground lock normally lets us.
fn activate_window(h: HWND) {
    // SAFETY: plain window-manager calls on a foreign top-level window.
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
    }
    app_drawer::force_foreground(h);
    // A rapid second click must see it in front before the WinEvent arrives.
    LAST_APP_FG.store(hwnd_raw(h), Ordering::Release);
}

/// Launches a slot's app off this thread (catalog app via the drawer's
/// launcher on the STA; an unknown exe via `ShellExecute` on the STA).
/// v4.1-Polish 3: the File Explorer slot (its AUMID or `explorer.exe`).
pub(crate) fn is_file_explorer_item(it: &TaskbarAppItem) -> bool {
    let aumid = it.identity.aumid.as_deref().is_some_and(|a| a.eq_ignore_ascii_case("Microsoft.Windows.Explorer"));
    let exe = it.identity.path.as_deref().is_some_and(|p| {
        let file = p.rsplit(['\\', '/']).next().unwrap_or(p);
        file.eq_ignore_ascii_case("explorer.exe")
    });
    aumid || exe
}

/// v4.1-Polish 3: File Explorer (click with no window, middle-click, "New
/// window") always opens a fresh window at This PC — except a pinned folder
/// shortcut (`explorer.exe <folder>`), which opens its own folder.
fn opens_this_pc(it: &TaskbarAppItem) -> bool {
    if !is_file_explorer_item(it) {
        return false;
    }
    let folder_shortcut = it.catalog_id.as_deref().is_some_and(|id| crate::win32::app_catalog::snapshot().iter().any(|a| a.id == id && window_tracker::is_explorer_folder_shortcut(a)));
    !folder_shortcut
}

fn launch_item(it: &TaskbarAppItem, new_instance: bool) {
    if opens_this_pc(it) {
        let Some(s) = state::get() else { return };
        s.sta.post(Box::new(|| {
            if shell_ops::shell_open("explorer.exe", Some("shell:MyComputerFolder"), None, false) {
                tracing::info!("taskbar: File Explorer opened at This PC");
            } else {
                tracing::warn!("taskbar: could not open File Explorer");
            }
        }));
        return;
    }
    if let Some(id) = it.catalog_id.clone() {
        tauri::async_runtime::spawn(async move {
            let _ = app_drawer::launch(&id, new_instance, false).await;
        });
    } else if let Some(exe) = it.identity.path.clone().filter(|_| it.launchable) {
        let Some(s) = state::get() else { return };
        s.sta.post(Box::new(move || {
            if shell_ops::shell_open(&exe, None, None, false) {
                tracing::info!("taskbar: started {exe}");
            } else {
                tracing::warn!("taskbar: could not start {exe}");
            }
        }));
    }
}

/// Pressing a pinned slot arms a drag; it starts after 6 logical px.
fn app_drag_move(hwnd: HWND, x: i32) -> bool {
    let (Some(mut d), Some(l)) = (APP_DRAG.with(|c| c.get()), LAYOUT.with(|l| l.get())) else { return false };
    d.x = x;
    if !d.active {
        if f64::from((x - d.start_x).abs()) < taskbar_full::DRAG_THRESHOLD * l.scale {
            APP_DRAG.with(|c| c.set(Some(d)));
            return false;
        }
        d.active = true;
        window_preview::dismiss("drag");
        // SAFETY: capture on our own window.
        unsafe {
            SetCapture(hwnd);
        }
    }
    APP_DRAG.with(|c| c.set(Some(d)));
    repaint();
    true
}

/// Drop: move the dragged pin before the slot under the cursor.
fn commit_app_drag(d: AppDrag) {
    let Some(l) = LAYOUT.with(|l| l.get()) else { return };
    let items = SHOWN_ITEMS.with(|s| s.borrow().clone());
    let n_pinned = items.iter().take_while(|i| i.pinned).count();
    let ins = taskbar_full::drop_index(f64::from(d.x) / l.scale, &full_geom(&l), n_pinned);
    if taskbar_full::reorder_target(d.from, ins) == d.from {
        return;
    }
    let Some(from_id) = items.get(d.from).and_then(|i| i.catalog_id.clone()) else { return };
    let before = items.get(ins).filter(|i| i.pinned).and_then(|i| i.catalog_id.clone());
    tracing::info!("taskbar: pinned app moved ({} -> slot {ins})", d.from);
    persist(move |c| taskbar_full::move_before(&mut c.taskbar_pinned_app_ids, &from_id, before.as_deref()));
}

fn cancel_app_drag() {
    if APP_DRAG.with(|c| c.take()).is_some_and(|d| d.active) {
        // SAFETY: release our own capture.
        unsafe {
            let _ = ReleaseCapture();
        }
        repaint();
    }
}

/// A native popup menu at the cursor; `0` = dismissed. Items: `(id, text,
/// flags)`, id 0 = separator. The hidden host owns it (a child can't be foreground).
pub(crate) fn popup_menu(bar: HWND, items: &[(usize, String, MENU_ITEM_FLAGS)]) -> usize {
    window_preview::dismiss("menu");
    let hwnd = {
        let h = HOST.load(Ordering::Acquire);
        if h != 0 {
            hwnd_from(h)
        } else {
            bar
        }
    };
    // SAFETY: a popup menu owned and destroyed here; KB135788 foreground dance.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        for (id, text, flags) in items {
            if *id == 0 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            } else {
                let w = WideString::new(text);
                let _ = AppendMenuW(menu, MF_STRING | *flags, *id, w.pcwstr());
            }
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON | menu_align(taskbar_edge())).0, pt.x, pt.y, hwnd, None).0 as usize;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd
    }
}

const OVERFLOW_BASE: usize = 300;

/// Pure: the pill's text (`+3`, … `+99`).
pub fn overflow_badge(n: usize) -> String {
    format!("+{}", n.min(99))
}

/// Pure: the `+N` menu label of an overflowed app (`●` + window count when running).
pub fn overflow_label(name: &str, windows: usize) -> String {
    match windows {
        0 => name.to_string(),
        1 => format!("● {name}"),
        n => format!("● {name} ({n})"),
    }
}

/// v4-Step 3: left-click on `+N` — every overflowed app; a pick runs the
/// same launch / focus / cycle action as its slot would.
fn overflow_menu(bar: HWND) {
    let Some(l) = LAYOUT.with(|l| l.get()) else { return };
    let g = full_geom(&l);
    if g.overflow == 0 {
        return;
    }
    let items = SHOWN_ITEMS.with(|s| s.borrow().clone());
    let entries: Vec<(usize, String, MENU_ITEM_FLAGS)> = items
        .iter()
        .enumerate()
        .skip(g.visible)
        .map(|(i, it)| (OVERFLOW_BASE + i, overflow_label(&it.name, it.windows.len()), if it.active { MF_CHECKED } else { MENU_ITEM_FLAGS(0) }))
        .collect();
    // Before the menu makes the hidden host the foreground.
    let fg = effective_fg();
    let cmd = popup_menu(bar, &entries);
    if cmd >= OVERFLOW_BASE {
        app_click_with(cmd - OVERFLOW_BASE, fg);
    }
}

const APP_TITLE: usize = 100;
const APP_NEW: usize = 101;
const APP_PIN: usize = 102;
const APP_CLOSE: usize = 103;

/// Right-click on an app slot.
fn app_menu(bar: HWND, i: usize) {
    let Some(it) = shown_item(i) else { return };
    let n = it.windows.len();
    let mut items = vec![(APP_TITLE, it.name.clone(), MF_GRAYED), (0, String::new(), MENU_ITEM_FLAGS(0))];
    if it.launchable {
        items.push((APP_NEW, crate::tr!("新建窗口", "New window"), MENU_ITEM_FLAGS(0)));
    }
    if it.catalog_id.is_some() {
        let label = if it.pinned { crate::tr!("从任务栏取消固定", "Unpin from taskbar") } else { crate::tr!("固定到任务栏", "Pin to taskbar") };
        items.push((APP_PIN, label, MENU_ITEM_FLAGS(0)));
    }
    if n > 0 {
        items.push((0, String::new(), MENU_ITEM_FLAGS(0)));
        let label = if n == 1 { crate::tr!("关闭窗口", "Close window") } else { crate::tr!("关闭所有窗口 ({})", "Close all windows ({})", n) };
        items.push((APP_CLOSE, label, MENU_ITEM_FLAGS(0)));
    }
    match popup_menu(bar, &items) {
        APP_NEW => launch_item(&it, true),
        APP_PIN => {
            let (Some(id), pinned) = (it.catalog_id.clone(), it.pinned) else { return };
            tracing::info!("taskbar: {} {}", if pinned { "unpinned" } else { "pinned" }, it.name);
            persist(move |c| {
                c.set_taskbar_pinned(&id, !pinned);
            });
            app_drawer::notify_config_changed();
        }
        APP_CLOSE => {
            for w in &it.windows {
                // SAFETY: a polite close request to a foreign top-level window.
                let _ = unsafe { PostMessageW(Some(hwnd_from(w.hwnd)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            tracing::info!("taskbar: asked {} window(s) of {} to close", n, it.name);
        }
        _ => {}
    }
}

const SURF_ICONS: usize = 201;
const SURF_TASKMGR: usize = 202;
const SURF_SETTINGS: usize = 203;
const SURF_COMPACT: usize = 204;
const SURF_CALENDAR: usize = 205;

/// Right-click on the bare full surface (or its islands).
fn surface_menu(bar: HWND) {
    let hidden = state::get().is_some_and(|s| s.config().hide_desktop_icons);
    let items = [
        (SURF_CALENDAR, crate::tr!("日历", "Calendar"), MENU_ITEM_FLAGS(0)),
        (0, String::new(), MENU_ITEM_FLAGS(0)),
        (SURF_ICONS, crate::tr!("隐藏桌面图标", "Hide desktop icons"), if hidden { MF_CHECKED } else { MENU_ITEM_FLAGS(0) }),
        (SURF_TASKMGR, crate::tr!("任务管理器", "Task Manager"), MENU_ITEM_FLAGS(0)),
        (SURF_SETTINGS, crate::tr!("打开 FluentOS 设置", "Open FluentOS Settings"), MENU_ITEM_FLAGS(0)),
        (0, String::new(), MENU_ITEM_FLAGS(0)),
        (SURF_COMPACT, crate::tr!("切换为紧凑任务栏", "Switch to Compact Bar"), MENU_ITEM_FLAGS(0)),
    ];
    match popup_menu(bar, &items) {
        SURF_ICONS => {
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(e) = crate::drawer_commands::set_desktop_icons(!hidden) {
                    tracing::warn!("taskbar: desktop icons toggle failed: {e}");
                }
            });
        }
        SURF_TASKMGR => {
            if let Some(s) = state::get() {
                s.sta.post(Box::new(|| {
                    if !shell_ops::shell_open("taskmgr.exe", None, None, false) {
                        tracing::warn!("taskbar: could not start Task Manager");
                    }
                }));
            }
        }
        SURF_SETTINGS => app_drawer::open(app_drawer::Trigger::Settings, None),
        SURF_COMPACT => set_mode(TaskbarMode::Companion),
        SURF_CALENDAR => toggle_calendar_from_bar(),
        _ => {}
    }
}

fn set_mode(mode: TaskbarMode) {
    window_preview::dismiss("mode switch");
    tracing::info!("taskbar mode -> {mode:?} (from the bar's menu)");
    persist(move |c| c.taskbar_bar.mode = mode);
}

fn begin_drag(hwnd: HWND) {
    let Some(l) = LAYOUT.with(|l| l.get()) else { return };
    let mut pt = POINT::default();
    // SAFETY: cursor query + capture on our own window.
    unsafe {
        let _ = GetCursorPos(&mut pt);
        SetCapture(hwnd);
    }
    let (start, pos) = if l.edge.is_vertical() { (pt.y, l.rect.top) } else { (pt.x, l.rect.left) };
    DRAG.with(|d| d.set(Some(Drag { start_x: start, start_left: pos, left: pos })));
}

fn drag_to(hwnd: HWND) {
    let (Some(mut d), Some(mut l)) = (DRAG.with(|d| d.get()), LAYOUT.with(|l| l.get())) else { return };
    let mut pt = POINT::default();
    // SAFETY: cursor query.
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let pad = monitor::to_physical(EDGE_PAD, l.scale);
    let left = if l.edge.is_vertical() {
        let h = l.rect.bottom - l.rect.top;
        (d.start_left + pt.y - d.start_x).min(taskbar_full::bottom_bound(&l.tray, l.notify) - h).max(l.tray.top + pad)
    } else {
        let w = l.rect.right - l.rect.left;
        (d.start_left + pt.x - d.start_x).min(right_bound(&l.tray, l.notify) - w).max(l.tray.left + pad)
    };
    if left == d.left {
        return;
    }
    d.left = left;
    DRAG.with(|c| c.set(Some(d)));
    l.rect = if l.edge.is_vertical() {
        RECT { top: left, bottom: left + (l.rect.bottom - l.rect.top), ..l.rect }
    } else {
        RECT { left, right: left + (l.rect.right - l.rect.left), ..l.rect }
    };
    LAYOUT.with(|c| c.set(Some(l)));
    // Screen coordinates throughout; an embedded bar moves in parent-client ones.
    let (x, y) = if PARENT.load(Ordering::Acquire) != 0 { to_parent_client(l.rect, l.tray) } else { (l.rect.left, l.rect.top) };
    // SAFETY: move our own window.
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Ends an Alt-drag; `commit` saves the new offset.
fn end_drag(commit: bool) {
    let Some(d) = DRAG.with(|c| c.take()) else { return };
    // SAFETY: release our own capture (WM_CAPTURECHANGED re-enters with DRAG already cleared).
    unsafe {
        let _ = ReleaseCapture();
    }
    let Some(l) = LAYOUT.with(|l| l.get()) else { return };
    if !commit || d.left == d.start_left {
        place();
        return;
    }
    let cfg = config();
    let off = if l.edge.is_vertical() {
        taskbar_full::offset_for_top(d.left, &l.tray, l.notify, cfg.anchor, l.rect.bottom - l.rect.top, l.scale)
    } else {
        offset_for_left(d.left, &l.tray, l.notify, cfg.anchor, l.rect.right - l.rect.left, l.scale)
    };
    tracing::info!("taskbar bar moved: {:?} +{off} px", cfg.anchor);
    persist(move |c| c.taskbar_bar.offset_px = off);
}

/// Saves a setting made on the bar itself (menu / drag) and syncs Settings.
pub(crate) fn persist(f: impl FnOnce(&mut DrawerConfig)) {
    let Some(shared) = state::get() else { return };
    match shared.update_config(|c| {
        f(c);
        c.taskbar_bar.sanitize();
        Ok(())
    }) {
        Ok((_, cfg)) => on_config_changed(&cfg),
        Err(e) => tracing::warn!("taskbar bar config save failed: {e}"),
    }
}

const MENU_LEFT: usize = 1;
const MENU_RIGHT: usize = 2;
const MENU_SETTINGS: usize = 3;
const MENU_HIDE: usize = 4;
const MENU_FULL: usize = 5;
const MENU_CALENDAR: usize = 6;

fn context_menu(bar: HWND) {
    // The hidden top-level host owns the menu (a child can't be the foreground window).
    let hwnd = { let h = HOST.load(Ordering::Acquire); if h != 0 { hwnd_from(h) } else { bar } };
    let cfg = config();
    let items = [
        (MENU_CALENDAR, crate::tr!("日历", "Calendar"), false),
        (0, String::new(), false),
        (MENU_LEFT, crate::tr!("靠左对齐", "Align Left"), cfg.anchor == TaskbarAnchor::Left),
        (MENU_RIGHT, crate::tr!("托盘左侧", "Before System Tray"), cfg.anchor == TaskbarAnchor::Right),
        (0, String::new(), false),
        (MENU_SETTINGS, crate::tr!("打开设置", "Settings"), false),
        (MENU_FULL, crate::tr!("切换为完整任务栏", "Switch to Full Taskbar"), false),
        (MENU_HIDE, crate::tr!("隐藏任务栏入口", "Hide Taskbar Bar"), false),
    ];
    // SAFETY: a popup menu owned and destroyed here; KB135788 foreground dance.
    let cmd = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        for (id, text, checked) in &items {
            if *id == 0 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            } else {
                let w = WideString::new(text);
                let _ = AppendMenuW(menu, if *checked { MF_STRING | MF_CHECKED } else { MF_STRING }, *id, w.pcwstr());
            }
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON | menu_align(taskbar_edge())).0, pt.x, pt.y, hwnd, None).0 as usize;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd
    };
    match cmd {
        MENU_LEFT | MENU_RIGHT => {
            let anchor = if cmd == MENU_LEFT { TaskbarAnchor::Left } else { TaskbarAnchor::Right };
            if anchor != cfg.anchor {
                tracing::info!("taskbar bar anchor -> {anchor:?}");
                persist(move |c| {
                    c.taskbar_bar.anchor = anchor;
                    c.taskbar_bar.offset_px = TaskbarBarConfig::default().offset_px;
                });
            }
        }
        MENU_SETTINGS => app_drawer::open(app_drawer::Trigger::Settings, None),
        MENU_FULL => set_mode(TaskbarMode::FullReplace),
        MENU_CALENDAR => toggle_calendar_from_bar(),
        MENU_HIDE => {
            // v3.3: switch to `Edge` entry mode — never every entry point off.
            tracing::info!("taskbar bar hidden from its menu: entry mode -> Edge (Settings turns it back on)");
            persist(|c| EntryMode::Edge.apply_to(c));
            if let Some(s) = state::get() {
                s.post_shell(app_drawer::WM_APP_STRIP);
                s.post_shell(mini_player::WM_APP_PILL);
            }
        }
        _ => {}
    }
}

/// The hidden host: broadcasts reach top-level windows only.
unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg != 0 && msg == MSG_TASKBAR_CREATED.load(Ordering::Relaxed) {
        on_taskbar_created();
        return LRESULT(0);
    }
    match msg {
        WM_SETTINGCHANGE => {
            if wparam.0 == SPI_SETWORKAREA.0 as usize {
                clock_overlay::request_lookup();
                place();
            } else if lparam.0 != 0 {
                // SAFETY: WM_SETTINGCHANGE's lParam is a NUL-terminated string when non-null.
                let area = unsafe { PCWSTR(lparam.0 as *const u16).to_string() }.unwrap_or_default();
                if area == "ImmersiveColorSet" {
                    THEME.with(|t| t.set(Some(load_theme())));
                    repaint();
                    clock_overlay::refresh();
                } else if area == "TraySettings" || area == "intl" || area == "Policy" {
                    // Tray layout / regional format: the clock button may have moved or resized.
                    clock_overlay::request_lookup();
                }
            }
            LRESULT(0)
        }
        WM_DWMCOLORIZATIONCOLORCHANGED => {
            THEME.with(|t| t.set(Some(load_theme())));
            repaint();
            clock_overlay::refresh();
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            clock_overlay::request_lookup();
            place();
            LRESULT(0)
        }
        // v4.1: the clock jumps (time set by the user / resume from sleep).
        WM_TIMECHANGE => {
            clock_overlay::refresh();
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            if wparam.0 == PBT_APMRESUMEAUTOMATIC as usize {
                clock_overlay::refresh();
            }
            LRESULT(1)
        }
        // SAFETY: default processing.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn bar_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            if DRAG.with(|d| d.get()).is_some() {
                drag_to(hwnd);
                return LRESULT(0);
            }
            let (mx, my) = lparam_xy(lparam);
            if app_drag_move(hwnd, main_coord(mx, my)) {
                return LRESULT(0);
            }
            if !TRACKING.with(|t| t.replace(true)) {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                // SAFETY: plain struct.
                let _ = unsafe { TrackMouseEvent(&mut tme) };
            }
            let (x, y) = lparam_xy(lparam);
            let z = zone_at(x, y);
            set_hover(z);
            preview_hover(z);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            TRACKING.with(|t| t.set(false));
            if !APP_DRAG.with(|d| d.get()).is_some_and(|d| d.active) {
                APP_DRAG.with(|d| d.set(None));
                DOWN.with(|d| d.set(None));
            }
            set_hover(None);
            window_preview::slot_hover(None);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            // Snapshot the app in front before the taskbar's activation counts.
            PRESS_FG.with(|c| c.set(effective_fg()));
            window_preview::dismiss("click");
            // SAFETY: key state query.
            if !is_full() && unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0 {
                begin_drag(hwnd);
            } else {
                let (x, y) = lparam_xy(lparam);
                let z = zone_at(x, y);
                DOWN.with(|d| d.set(z));
                if let Some(HitZone::App(i)) = z {
                    if shown_item(usize::from(i)).is_some_and(|it| it.pinned && it.catalog_id.is_some()) {
                        let m = main_coord(x, y);
                        APP_DRAG.with(|d| d.set(Some(AppDrag { from: usize::from(i), start_x: m, x: m, active: false })));
                    }
                }
                repaint();
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if DRAG.with(|d| d.get()).is_some() {
                end_drag(true);
                return LRESULT(0);
            }
            if let Some(d) = APP_DRAG.with(|c| c.take()) {
                if d.active {
                    // SAFETY: release our own capture (WM_CAPTURECHANGED sees APP_DRAG cleared).
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    DOWN.with(|c| c.set(None));
                    commit_app_drag(d);
                    repaint();
                    return LRESULT(0);
                }
            }
            let (x, y) = lparam_xy(lparam);
            let down = DOWN.with(|d| d.take());
            let up = zone_at(x, y);
            repaint();
            if let Some(z) = up.filter(|&z| Some(z) == down) {
                act(z);
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if lparam.0 != hwnd.0 as isize {
                end_drag(true);
                if APP_DRAG.with(|c| c.take()).is_some() {
                    DOWN.with(|c| c.set(None));
                    repaint();
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            end_drag(false);
            cancel_app_drag();
            if is_full() {
                let (x, y) = lparam_xy(lparam);
                match zone_at(x, y) {
                    Some(HitZone::App(i)) => app_menu(hwnd, usize::from(i)),
                    _ => surface_menu(hwnd),
                }
            } else {
                context_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            // v4-Step 2: middle-click on an app slot → a new instance.
            let (x, y) = lparam_xy(lparam);
            if let Some(HitZone::App(i)) = zone_at(x, y) {
                if let Some(it) = shown_item(usize::from(i)).filter(|it| it.launchable) {
                    launch_item(&it, true);
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_ICONS => {
            // SAFETY: our own window's timer.
            let _ = unsafe { KillTimer(Some(hwnd), TIMER_ICONS) };
            ICON_TIMER.with(|t| t.set(false));
            place();
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let (sx, sy) = lparam_xy(lparam);
            let mut pt = POINT { x: sx, y: sy };
            // SAFETY: coordinate conversion for our own window.
            let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
            if zone_at(pt.x, pt.y).is_some_and(HitZone::is_player) {
                let delta = (wparam.0 >> 16) as u16 as i16;
                mini_player::on_hotkey(if delta > 0 { "vol_up" } else { "vol_down" });
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_REASSERT => {
            // One shot: back to HWND_TOP after Explorer's post-Win-key reshuffle.
            // SAFETY: our own window's timer.
            let _ = unsafe { KillTimer(Some(hwnd), TIMER_REASSERT) };
            REASSERT.with(|r| r.set(true));
            place();
            LRESULT(0)
        }
        WM_DPICHANGED_MSG => {
            place();
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // Destroyed under us (Explorer's taskbar went away): TaskbarCreated re-creates it.
            if BAR.load(Ordering::Acquire) == hwnd_raw(hwnd) {
                BAR.store(0, Ordering::Release);
                PARENT.store(0, Ordering::Release);
            }
            // SAFETY: default processing.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // SAFETY: default processing.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

const WM_DPICHANGED_MSG: u32 = 0x02E0;

// ───────────────────────────── Direct2D renderer ─────────────────────────────

struct Renderer {
    factory: ID2D1Factory,
    rt: ID2D1DCRenderTarget,
    format: IDWriteTextFormat,
    /// v4-Step 2: centred monogram text (icons still loading).
    mono: IDWriteTextFormat,
    /// `(thumb key, px, bitmap)` of the decoded cover.
    cover: Option<(String, u32, ID2D1Bitmap)>,
    /// v4-Step 2: `(icon asset, px, bitmap)`, most recent last, ≤ [`ICON_BITMAPS`].
    icons: Vec<(String, u32, ID2D1Bitmap)>,
}

/// Decoded app-icon bitmaps kept by the renderer.
const ICON_BITMAPS: usize = 64;

pub(crate) fn color(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: f32::from(r) / 255.0, g: f32::from(g) / 255.0, b: f32::from(b) / 255.0, a }
}

pub(crate) fn rrect(x: f64, y: f64, w: f64, h: f64, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x as f32, top: y as f32, right: (x + w) as f32, bottom: (y + h) as f32 }, radiusX: radius, radiusY: radius }
}

pub(crate) fn v2(x: f64, y: f64) -> Vector2 {
    Vector2 { X: x as f32, Y: y as f32 }
}

/// The font family: Segoe UI Variable Text (Win11), else Microsoft YaHei UI.
pub(crate) fn font_family(dw: &IDWriteFactory) -> &'static str {
    const PRIMARY: &str = "Segoe UI Variable Text";
    let mut coll: Option<IDWriteFontCollection> = None;
    // SAFETY: out-params.
    let found = unsafe {
        dw.GetSystemFontCollection(&mut coll, false).is_ok()
            && coll.is_some_and(|c| {
                let (mut idx, mut exists) = (0u32, windows::core::BOOL(0));
                c.FindFamilyName(WideString::new(PRIMARY).pcwstr(), &mut idx, &mut exists).is_ok() && exists.as_bool()
            })
    };
    if found {
        PRIMARY
    } else {
        "Microsoft YaHei UI"
    }
}

impl Renderer {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: COM factory creation + configuration on the owning (shell) thread.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 0.0,
                dpiY: 0.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = factory.CreateDCRenderTarget(&props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let family = font_family(&dw);
            let format = dw.CreateTextFormat(
                WideString::new(family).pcwstr(),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                WideString::new("").pcwstr(),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let sign = dw.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            format.SetTrimming(&trimming, &sign)?;
            let mono = dw.CreateTextFormat(
                WideString::new(family).pcwstr(),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                WideString::new("").pcwstr(),
            )?;
            mono.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            mono.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            mono.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            tracing::debug!("taskbar bar: Direct2D (software DC target) + DirectWrite ({family}) ready");
            Ok(Self { factory, rt, format, mono, cover: None, icons: Vec::new() })
        }
    }

    /// The decoded cover for `key` at `px` (premultiplied BGRA), cached.
    fn cover(&mut self, key: &str, px: u32) -> Option<ID2D1Bitmap> {
        if let Some((k, p, b)) = &self.cover {
            if k == key && *p == px {
                return Some(b.clone());
            }
        }
        let asset = crate::asset_cache::thumb().get(key)?;
        let img = image::load_from_memory(&asset.bytes).ok()?;
        let bmp = self.bitmap(img.resize_to_fill(px, px, image::imageops::FilterType::Triangle).to_rgba8())?;
        self.cover = Some((key.to_string(), px, bmp.clone()));
        Some(bmp)
    }

    /// v4-Step 2: an app icon (`icons` cache asset) at `px`, LRU-cached.
    fn icon(&mut self, asset: &str, px: u32) -> Option<ID2D1Bitmap> {
        if let Some(i) = self.icons.iter().position(|(a, p, _)| a == asset && *p == px) {
            let hit = self.icons.remove(i);
            let bmp = hit.2.clone();
            self.icons.push(hit);
            return Some(bmp);
        }
        let bytes = icons::cache().bytes(asset)?;
        let img = image::load_from_memory(&bytes).ok()?;
        let bmp = self.bitmap(img.resize_exact(px, px, image::imageops::FilterType::Lanczos3).to_rgba8())?;
        if self.icons.len() >= ICON_BITMAPS {
            self.icons.remove(0);
        }
        self.icons.push((asset.to_string(), px, bmp.clone()));
        Some(bmp)
    }

    /// Straight RGBA → a premultiplied BGRA bitmap on the render target.
    fn bitmap(&self, rgba: image::RgbaImage) -> Option<ID2D1Bitmap> {
        let (w, h) = rgba.dimensions();
        let mut bgra = rgba.into_raw();
        for p in bgra.chunks_exact_mut(4) {
            let a = u16::from(p[3]);
            let (r, g, b) = (u16::from(p[0]), u16::from(p[1]), u16::from(p[2]));
            p[0] = ((b * a + 127) / 255) as u8;
            p[1] = ((g * a + 127) / 255) as u8;
            p[2] = ((r * a + 127) / 255) as u8;
        }
        let props = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
        // SAFETY: `bgra` outlives the call; pitch = 4 * width.
        unsafe { self.rt.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(bgra.as_ptr().cast()), w * 4, &props) }.ok()
    }

    fn fill_poly(&self, rt: &ID2D1RenderTarget, pts: &[Vector2], brush: &ID2D1Brush) -> windows::core::Result<()> {
        // SAFETY: path geometry built and filled on the owning thread.
        unsafe {
            let geo = self.factory.CreatePathGeometry()?;
            let sink = geo.Open()?;
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&pts[1..]);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            rt.FillGeometry(&geo, brush, None::<&ID2D1Brush>);
        }
        Ok(())
    }

    fn draw(&mut self, dc: windows::Win32::Graphics::Gdi::HDC, w: i32, h: i32, sc: &Scene, w_l: f64, h_l: f64) -> windows::core::Result<()> {
        let scale = f64::from(sc.scale_milli) / 1000.0;
        let light = sc.theme.light;
        let (ar, ag, ab) = accent_for(sc.theme);
        let cover_px = (COVER * scale).round().max(1.0) as u32;
        let cover = if sc.expanded { sc.cover_key.as_deref().and_then(|k| self.cover(k, cover_px)) } else { None };
        let rt: ID2D1RenderTarget = windows::core::Interface::cast(&self.rt)?;
        // SAFETY: render-target calls between BeginDraw / EndDraw on the owning thread.
        unsafe {
            self.rt.BindDC(dc, &RECT { left: 0, top: 0, right: w, bottom: h })?;
            rt.SetDpi(96.0 * scale as f32, 96.0 * scale as f32);
            rt.BeginDraw();
            rt.Clear(Some(&color(0, 0, 0, 0.0)));
            let identity = Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 };
            if sc.edge.is_vertical() {
                // Polish 1: Left / Right taskbars stack everything vertically.
                let res = self.draw_vertical(&rt, sc, w_l, h_l, cover.as_ref(), cover_px);
                let end = rt.EndDraw(None, None);
                return res.and(end);
            }
            // v4-Step 2: backdrop + centre island, then the Companion player body
            // translated onto the left island (same zones, same look).
            let h_l = if sc.full {
                self.draw_full(&rt, sc, w_l, h_l)?;
                let (iy, ih) = taskbar_full::island_y(h_l);
                rt.SetTransform(&Matrix3x2 { M31: (ISLAND_X - PLAYER_X) as f32, M32: iy as f32, ..identity });
                ih
            } else {
                h_l
            };
            let text = if light { color(0x1F, 0x29, 0x37, 1.0) } else { color(0xF3, 0xF4, 0xF6, 1.0) };
            let muted = if light { color(0x1F, 0x29, 0x37, 0.55) } else { color(0xF3, 0xF4, 0xF6, 0.55) };
            let hover = if light { color(0, 0, 0, 0.06) } else { color(255, 255, 255, 0.09) };
            let press = if light { color(0, 0, 0, 0.10) } else { color(255, 255, 255, 0.05) };
            let pill = if light { color(255, 255, 255, 0.58) } else { color(255, 255, 255, 0.075) };
            let hair = if light { color(0, 0, 0, 0.09) } else { color(255, 255, 255, 0.10) };
            let accent = color(ar, ag, ab, 1.0);
            let b_text = rt.CreateSolidColorBrush(&text, None)?;
            let b_muted = rt.CreateSolidColorBrush(&muted, None)?;
            let b_hover = rt.CreateSolidColorBrush(&hover, None)?;
            let b_press = rt.CreateSolidColorBrush(&press, None)?;
            let b_pill = rt.CreateSolidColorBrush(&pill, None)?;
            let b_hair = rt.CreateSolidColorBrush(&hair, None)?;
            let b_accent = rt.CreateSolidColorBrush(&accent, None)?;
            // Near-invisible plate: a layered window's alpha-0 pixels are click-through.
            let b_plate = rt.CreateSolidColorBrush(&color(0, 0, 0, 0.012), None)?;
            let none = None::<&ID2D1StrokeStyle>;
            if !sc.full {
                rt.FillRoundedRectangle(&rrect(0.0, 0.0, w_l, h_l, 6.0), &b_plate);
            }
            let state_fill = |z: HitZone| -> Option<&windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush> {
                if sc.pressed == Some(z) && sc.hover == Some(z) {
                    Some(&b_press)
                } else if sc.hover == Some(z) {
                    Some(&b_hover)
                } else {
                    None
                }
            };
            let cy = h_l / 2.0;
            // Indicators sit on the screen's outer edge (the top on a Top taskbar).
            let ind_y = if sc.edge == TaskbarEdge::Top { 0.0 } else { h_l - 3.0 };
            // [❖] grid button (the full surface draws its own in the centre island).
            if !sc.full {
                if let Some(b) = state_fill(HitZone::Drawer) {
                    rt.FillRoundedRectangle(&rrect(0.0, 0.0, BTN_W, h_l, 5.0), b);
                }
                let (gx, gy, cell, gap) = (BTN_W / 2.0 - 6.5, cy - 6.5, 5.5, 2.0);
                for (i, j) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                    rt.FillRoundedRectangle(&rrect(gx + i * (cell + gap), gy + j * (cell + gap), cell, cell, 1.6), &b_text);
                }
                if sc.drawer_open {
                    rt.FillRoundedRectangle(&rrect(BTN_W / 2.0 - 8.0, ind_y, 16.0, 3.0, 1.5), &b_accent);
                }
            }
            if !sc.expanded {
                // [♫] player button.
                if let Some(b) = state_fill(HitZone::PlayerIcon) {
                    rt.FillRoundedRectangle(&rrect(PLAYER_X, 0.0, BTN_W, h_l, 5.0), b);
                }
                self.note(&rt, PLAYER_X + BTN_W / 2.0, cy, &b_text)?;
                if sc.player_open {
                    rt.FillRoundedRectangle(&rrect(PLAYER_X + BTN_W / 2.0 - 8.0, ind_y, 16.0, 3.0, 1.5), &b_accent);
                }
            } else {
                let pw = ACTIVE_W - PLAYER_X;
                rt.FillRoundedRectangle(&rrect(PLAYER_X, 0.0, pw, h_l, 6.0), &b_pill);
                rt.DrawRoundedRectangle(&rrect(PLAYER_X + 0.5, 0.5, pw - 1.0, h_l - 1.0, 5.5), &b_hair, 1.0, none);
                if matches!(sc.hover, Some(HitZone::PlayerIcon | HitZone::PlayerBody)) {
                    rt.FillRoundedRectangle(&rrect(PLAYER_X, 0.0, TITLE_X1 - PLAYER_X, h_l, 6.0), &b_hover);
                }
                // Cover (or emblem), clipped to a radius-5 rounded rect.
                let (cx0, cy0) = (COVER_X, cy - COVER / 2.0);
                match &cover {
                    Some(bmp) => {
                        let bb = rt.CreateBitmapBrush(
                            bmp,
                            Some(&D2D1_BITMAP_BRUSH_PROPERTIES { extendModeX: D2D1_EXTEND_MODE_CLAMP, extendModeY: D2D1_EXTEND_MODE_CLAMP, interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR }),
                            None,
                        )?;
                        let k = (COVER / f64::from(cover_px)) as f32;
                        bb.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: cx0 as f32, M32: cy0 as f32 });
                        rt.FillRoundedRectangle(&rrect(cx0, cy0, COVER, COVER, 5.0), &bb);
                    }
                    None => {
                        let em = rt.CreateSolidColorBrush(&color(ar, ag, ab, if light { 0.16 } else { 0.24 }), None)?;
                        rt.FillRoundedRectangle(&rrect(cx0, cy0, COVER, COVER, 5.0), &em);
                        self.note(&rt, cx0 + COVER / 2.0, cy, &b_accent)?;
                    }
                }
                if sc.player_open {
                    rt.FillRoundedRectangle(&rrect(cx0 + COVER / 2.0 - 8.0, ind_y, 16.0, 3.0, 1.5), &b_accent);
                }
                // Title (character ellipsis).
                let title: Vec<u16> = if sc.title.trim().is_empty() { "—".encode_utf16().collect() } else { sc.title.encode_utf16().collect() };
                let tr = D2D_RECT_F { left: (TITLE_X0 + 2.0) as f32, top: 0.0, right: (TITLE_X1 - 2.0) as f32, bottom: (h_l - 2.0) as f32 };
                rt.DrawText(&title, &self.format, &tr, &b_text, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                // Prev / Play-Pause / Next.
                let ctrl = CTRL.min(h_l);
                for (z, x0) in [(HitZone::Prev, PREV_X), (HitZone::PlayPause, PLAY_X), (HitZone::Next, NEXT_X)] {
                    if let Some(b) = state_fill(z) {
                        rt.FillRoundedRectangle(&rrect(x0, cy - ctrl / 2.0, CTRL, ctrl, 5.0), b);
                    }
                    let mx = x0 + CTRL / 2.0;
                    match z {
                        HitZone::Prev => {
                            rt.FillRoundedRectangle(&rrect(mx - 5.0, cy - 5.0, 1.8, 10.0, 0.9), &b_text);
                            self.fill_poly(&rt, &[v2(mx + 4.5, cy - 5.0), v2(mx + 4.5, cy + 5.0), v2(mx - 2.6, cy)], &b_text.cast()?)?;
                        }
                        HitZone::Next => {
                            rt.FillRoundedRectangle(&rrect(mx + 3.2, cy - 5.0, 1.8, 10.0, 0.9), &b_text);
                            self.fill_poly(&rt, &[v2(mx - 4.5, cy - 5.0), v2(mx - 4.5, cy + 5.0), v2(mx + 2.6, cy)], &b_text.cast()?)?;
                        }
                        _ if sc.playing => {
                            rt.FillRoundedRectangle(&rrect(mx - 4.2, cy - 5.5, 3.0, 11.0, 1.0), &b_text);
                            rt.FillRoundedRectangle(&rrect(mx + 1.2, cy - 5.5, 3.0, 11.0, 1.0), &b_text);
                        }
                        _ => self.fill_poly(&rt, &[v2(mx - 3.5, cy - 6.0), v2(mx - 3.5, cy + 6.0), v2(mx + 6.0, cy)], &b_text.cast()?)?,
                    }
                }
                // v3.3 Mute: speaker + waves, or speaker + a coral ×.
                if let Some(b) = state_fill(HitZone::Mute) {
                    rt.FillRoundedRectangle(&rrect(MUTE_X, cy - ctrl / 2.0, CTRL, ctrl, 5.0), b);
                }
                let mx = MUTE_X + CTRL / 2.0 - 2.5;
                rt.FillRoundedRectangle(&rrect(mx - 5.0, cy - 2.6, 3.4, 5.2, 0.8), &b_text);
                self.fill_poly(&rt, &[v2(mx - 2.2, cy - 2.6), v2(mx + 2.4, cy - 6.0), v2(mx + 2.4, cy + 6.0), v2(mx - 2.2, cy + 2.6)], &b_text.cast()?)?;
                if sc.muted {
                    let coral = if light { color(0xDC, 0x26, 0x26, 1.0) } else { color(0xF8, 0x71, 0x71, 1.0) };
                    let b_coral = rt.CreateSolidColorBrush(&coral, None)?;
                    let (x0, x1) = (mx + 4.6, mx + 9.8);
                    rt.DrawLine(v2(x0, cy - 2.6), v2(x1, cy + 2.6), &b_coral, 1.7, none);
                    rt.DrawLine(v2(x0, cy + 2.6), v2(x1, cy - 2.6), &b_coral, 1.7, none);
                } else {
                    for radius in [4.4, 7.6] {
                        let pts: Vec<_> = (0..=8).map(|i| {
                            let a = (-50.0 + 12.5 * f64::from(i)).to_radians();
                            v2(mx + 1.6 + radius * a.cos(), cy + radius * a.sin())
                        }).collect();
                        for w in pts.windows(2) {
                            rt.DrawLine(w[0], w[1], &b_text, 1.4, none);
                        }
                    }
                }
                // 2 px progress line, inset 8 px (from the title to the pill's end).
                let (x0, x1, y) = (TITLE_X0, ACTIVE_W - 8.0, h_l - 3.5);
                rt.FillRoundedRectangle(&rrect(x0, y, x1 - x0, 2.0, 1.0), &b_hair);
                let p = f64::from(sc.progress_milli) / 1000.0;
                if p > 0.0 {
                    let fill = if sc.playing { &b_accent } else { &b_muted };
                    rt.FillRoundedRectangle(&rrect(x0, y, ((x1 - x0) * p).max(2.0), 2.0, 1.0), fill);
                }
            }
            rt.SetTransform(&identity);
            rt.EndDraw(None, None)
        }
    }

    /// v4-Step 2: the full surface's backdrop, `[❖]`, divider and app slots —
    /// Polish 1: laid out along the main axis (x on Bottom / Top, y on Left / Right).
    fn draw_full(&mut self, rt: &ID2D1RenderTarget, sc: &Scene, w_l: f64, h_l: f64) -> windows::core::Result<()> {
        let Some(g) = sc.geom else { return Ok(()) };
        let scale = f64::from(sc.scale_milli) / 1000.0;
        let light = sc.theme.light;
        let (ar, ag, ab) = accent_for(sc.theme);
        let ax = Axes::for_surface(sc.edge, w_l, h_l);
        let (c0, cl) = (ax.c0, ax.cl);
        let cc = c0 + cl / 2.0;
        let icon = taskbar_full::ICON;
        let icon_px = (icon * scale).round().max(1.0) as u32;
        let bitmaps: Vec<Option<ID2D1Bitmap>> = sc.slots.iter().take(g.visible).map(|s| s.icon.as_deref().and_then(|a| self.icon(a, icon_px))).collect();
        // SAFETY: drawing on the owning thread inside BeginDraw / EndDraw.
        unsafe {
            // v4-Step 3: fully opaque — zero ghosting of the native buttons underneath.
            let bg = if light { color(0xF3, 0xF3, 0xF3, 1.0) } else { color(0x20, 0x20, 0x20, 1.0) };
            let top_line = if light { color(0, 0, 0, 0.08) } else { color(255, 255, 255, 0.08) };
            let text = if light { color(0x1F, 0x29, 0x37, 1.0) } else { color(0xF3, 0xF4, 0xF6, 1.0) };
            let muted = if light { color(0x1F, 0x29, 0x37, 0.45) } else { color(0xF3, 0xF4, 0xF6, 0.50) };
            let hover = if light { color(0, 0, 0, 0.06) } else { color(255, 255, 255, 0.08) };
            let press = if light { color(0, 0, 0, 0.10) } else { color(255, 255, 255, 0.05) };
            let pill = if light { color(255, 255, 255, 0.70) } else { color(255, 255, 255, 0.07) };
            let hair = if light { color(0, 0, 0, 0.09) } else { color(255, 255, 255, 0.10) };
            let divider = if light { color(0, 0, 0, 0.16) } else { color(255, 255, 255, 0.16) };
            let b_bg = rt.CreateSolidColorBrush(&bg, None)?;
            let b_top = rt.CreateSolidColorBrush(&top_line, None)?;
            let b_text = rt.CreateSolidColorBrush(&text, None)?;
            let b_muted = rt.CreateSolidColorBrush(&muted, None)?;
            let b_hover = rt.CreateSolidColorBrush(&hover, None)?;
            let b_press = rt.CreateSolidColorBrush(&press, None)?;
            let b_pill = rt.CreateSolidColorBrush(&pill, None)?;
            let b_hair = rt.CreateSolidColorBrush(&hair, None)?;
            let b_div = rt.CreateSolidColorBrush(&divider, None)?;
            let b_accent = rt.CreateSolidColorBrush(&color(ar, ag, ab, 1.0), None)?;
            let b_mono = rt.CreateSolidColorBrush(&color(ar, ag, ab, if light { 0.18 } else { 0.26 }), None)?;
            let none = None::<&ID2D1StrokeStyle>;
            rt.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: w_l as f32, bottom: h_l as f32 }, &b_bg);
            // 1 px hairline on the desktop-facing edge.
            let (hx, hy, hw, hh) = hairline_rect(sc.edge, w_l, h_l, 1.0 / scale);
            rt.FillRectangle(&D2D_RECT_F { left: hx as f32, top: hy as f32, right: (hx + hw) as f32, bottom: (hy + hh) as f32 }, &b_top);
            let state_fill = |z: HitZone| {
                if sc.pressed == Some(z) && sc.hover == Some(z) {
                    Some(&b_press)
                } else if sc.hover == Some(z) {
                    Some(&b_hover)
                } else {
                    None
                }
            };
            // [❖] — the Start-menu-grade drawer.
            let dx = g.drawer_x;
            if let Some(b) = state_fill(HitZone::Drawer) {
                rt.FillRoundedRectangle(&ax.rr(dx, DRAWER_W, c0, cl, 5.0), b);
            }
            let (gcx, gcy) = ax.pt(dx + DRAWER_W / 2.0, cc);
            let (gx, gy, cell, gap) = (gcx - 7.0, gcy - 7.0, 6.0, 2.0);
            for (i, j) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                rt.FillRoundedRectangle(&rrect(gx + i * (cell + gap), gy + j * (cell + gap), cell, cell, 1.6), &b_accent);
            }
            if sc.drawer_open {
                rt.FillRoundedRectangle(&ax.rr(dx + DRAWER_W / 2.0 - 8.0, 16.0, ax.outer, 3.0, 1.5), &b_accent);
            }
            if let Some(x) = g.divider_x {
                let h = taskbar_full::DIVIDER_H.min(cl - 8.0);
                rt.FillRoundedRectangle(&ax.rr(x, 1.0, cc - h / 2.0, h, 0.0), &b_div);
            }
            let draw_icon = |bmp: Option<&ID2D1Bitmap>, initial: &str, x: f64, y: f64, opacity: f32| -> windows::core::Result<()> {
                match bmp {
                    Some(b) => rt.DrawBitmap(b, Some(&D2D_RECT_F { left: x as f32, top: y as f32, right: (x + icon) as f32, bottom: (y + icon) as f32 }), opacity, BITMAP_LINEAR, None),
                    None => {
                        rt.FillRoundedRectangle(&rrect(x, y, icon, icon, 6.0), &b_mono);
                        let t: Vec<u16> = initial.encode_utf16().collect();
                        let r = D2D_RECT_F { left: x as f32, top: y as f32, right: (x + icon) as f32, bottom: (y + icon) as f32 };
                        rt.DrawText(&t, &self.mono, &r, &b_text, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                    }
                }
                Ok(())
            };
            // Icon's top-left for a slot centred at main `m` (a hair above centre on horizontal bars).
            let icon_at = |m: f64, pressed: bool| {
                let (x, y) = ax.pt(m, cc);
                let lift = if ax.vertical { 0.0 } else { 1.0 };
                (x - icon / 2.0, y - icon / 2.0 - lift + if pressed { 1.0 } else { 0.0 })
            };
            let w = g.slot_w;
            for (i, slot) in sc.slots.iter().take(g.visible).enumerate() {
                let sx = g.slot_x(i);
                if sc.drag.is_some_and(|d| usize::from(d.0) == i) {
                    // The dragged slot's place: an empty outline.
                    let r = ax.rr(sx, w, c0, cl, 5.5);
                    let inset = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: r.rect.left + 0.5, top: r.rect.top + 0.5, right: r.rect.right - 0.5, bottom: r.rect.bottom - 0.5 }, ..r };
                    rt.DrawRoundedRectangle(&inset, &b_hair, 1.0, none);
                    continue;
                }
                let z = HitZone::App(i as u16);
                if slot.active {
                    let r = ax.rr(sx, w, c0, cl, 5.0);
                    rt.FillRoundedRectangle(&r, &b_pill);
                    let inset = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: r.rect.left + 0.5, top: r.rect.top + 0.5, right: r.rect.right - 0.5, bottom: r.rect.bottom - 0.5 }, radiusX: 4.5, radiusY: 4.5 };
                    rt.DrawRoundedRectangle(&inset, &b_hair, 1.0, none);
                }
                if let Some(b) = state_fill(z) {
                    rt.FillRoundedRectangle(&ax.rr(sx, w, c0, cl, 5.0), b);
                }
                if slot.windows >= 2 {
                    // Stacked cue: a second edge behind the slot.
                    rt.FillRoundedRectangle(&ax.rr(sx + w - 3.0, 1.5, c0 + 9.0, cl - 18.0, 0.75), &b_hair);
                }
                let pressed = sc.pressed == Some(z) && sc.hover == Some(z);
                let (ix, iy0) = icon_at(sx + w / 2.0, pressed);
                draw_icon(bitmaps[i].as_ref(), &slot.initial, ix, iy0, 1.0)?;
                // Indicators on the outer edge: 16 active, 6 one window, 10 several.
                let mid = sx + w / 2.0;
                let len = if slot.active {
                    16.0
                } else if slot.windows == 1 {
                    6.0
                } else if slot.windows >= 2 {
                    10.0
                } else {
                    0.0
                };
                if len > 0.0 {
                    rt.FillRoundedRectangle(&ax.rr(mid - len / 2.0, len, ax.outer, 3.0, 1.5), if slot.active { &b_accent } else { &b_muted });
                }
            }
            // v4-Step 3: the +N overflow pill.
            if let Some(ox) = g.overflow_x {
                let ow = taskbar_full::OVERFLOW_W;
                let thick = cl - 14.0;
                let radius = (ow.min(thick) / 2.0) as f32;
                rt.FillRoundedRectangle(&ax.rr(ox, ow, c0 + 7.0, thick, radius), &b_pill);
                rt.DrawRoundedRectangle(&ax.rr(ox + 0.5, ow - 1.0, c0 + 7.5, thick - 1.0, radius - 0.5), &b_hair, 1.0, none);
                if let Some(b) = state_fill(HitZone::Overflow) {
                    rt.FillRoundedRectangle(&ax.rr(ox, ow, c0 + 7.0, thick, radius), b);
                }
                let t: Vec<u16> = overflow_badge(g.overflow).encode_utf16().collect();
                rt.DrawText(&t, &self.mono, &ax.rr(ox, ow, c0, cl, 0.0).rect, &b_text, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                if sc.slots.iter().skip(g.visible).any(|s| s.active) {
                    rt.FillRoundedRectangle(&ax.rr(ox + ow / 2.0 - 6.0, 12.0, ax.outer, 3.0, 1.5), &b_accent);
                }
            }
            if let Some((from, gm, ins)) = sc.drag {
                let m = taskbar_full::insertion_x(&g, usize::from(ins));
                rt.FillRoundedRectangle(&ax.rr(m - 1.0, 2.0, c0 + 6.0, cl - 12.0, 1.0), &b_accent);
                if let Some(slot) = sc.slots.get(usize::from(from)) {
                    let m0 = gm - w / 2.0;
                    rt.FillRoundedRectangle(&ax.rr(m0, w, c0, cl, 5.0), &b_pill);
                    let bmp = bitmaps.get(usize::from(from)).and_then(Option::as_ref);
                    let (ix, iy0) = icon_at(gm, false);
                    draw_icon(bmp, &slot.initial, ix, iy0, 0.75)?;
                }
            }
            if sc.chip {
                // v4.1: the `[📅]` calendar chip at the trailing end.
                let (m0, ml) = chip_span(if ax.vertical { h_l } else { w_l });
                if let Some(b) = state_fill(HitZone::Calendar) {
                    rt.FillRoundedRectangle(&ax.rr(m0, ml, c0, cl, 5.0), b);
                }
                let (cx, cy) = ax.pt(m0 + ml / 2.0, cc);
                rt.DrawRoundedRectangle(&rrect(cx - 7.0, cy - 6.0, 14.0, 13.0, 2.5), &b_text, 1.2, none);
                rt.FillRectangle(&D2D_RECT_F { left: (cx - 7.0) as f32, top: (cy - 6.0) as f32, right: (cx + 7.0) as f32, bottom: (cy - 2.5) as f32 }, &b_text);
                for (i, j) in [(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                    rt.FillRectangle(&D2D_RECT_F { left: (cx - 4.5 + i * 3.5) as f32, top: (cy - 0.5 + j * 3.0) as f32, right: (cx - 3.0 + i * 3.5) as f32, bottom: (cy + 1.0 + j * 3.0) as f32 }, &b_text);
                }
            }
        }
        Ok(())
    }

    /// Polish 1: a Left / Right taskbar — the full surface (centre island +
    /// the top player capsule) or the vertical Companion bar (`[❖]` + capsule).
    fn draw_vertical(&mut self, rt: &ID2D1RenderTarget, sc: &Scene, w_l: f64, h_l: f64, cover: Option<&ID2D1Bitmap>, cover_px: u32) -> windows::core::Result<()> {
        if sc.full {
            self.draw_full(rt, sc, w_l, h_l)?;
            let ax = Axes::for_surface(sc.edge, w_l, h_l);
            return self.draw_v_capsule(rt, sc, ax.c0, ax.cl, ISLAND_X, ax.outer, cover, cover_px);
        }
        let light = sc.theme.light;
        let (ar, ag, ab) = accent_for(sc.theme);
        let outer = if sc.edge == TaskbarEdge::Left { 0.0 } else { w_l - 3.0 };
        // SAFETY: drawing on the owning thread inside BeginDraw / EndDraw.
        unsafe {
            let text = if light { color(0x1F, 0x29, 0x37, 1.0) } else { color(0xF3, 0xF4, 0xF6, 1.0) };
            let b_text = rt.CreateSolidColorBrush(&text, None)?;
            let b_accent = rt.CreateSolidColorBrush(&color(ar, ag, ab, 1.0), None)?;
            let b_plate = rt.CreateSolidColorBrush(&color(0, 0, 0, 0.012), None)?;
            let b_hover = rt.CreateSolidColorBrush(&if light { color(0, 0, 0, 0.06) } else { color(255, 255, 255, 0.09) }, None)?;
            let b_press = rt.CreateSolidColorBrush(&if light { color(0, 0, 0, 0.10) } else { color(255, 255, 255, 0.05) }, None)?;
            rt.FillRoundedRectangle(&rrect(0.0, 0.0, w_l, h_l, 6.0), &b_plate);
            let z = HitZone::Drawer;
            if sc.hover == Some(z) {
                rt.FillRoundedRectangle(&rrect(0.0, 0.0, w_l, BTN_W, 5.0), if sc.pressed == Some(z) { &b_press } else { &b_hover });
            }
            let (cx, cy) = (w_l / 2.0, BTN_W / 2.0);
            let (gx, gy, cell, gap) = (cx - 6.5, cy - 6.5, 5.5, 2.0);
            for (i, j) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                rt.FillRoundedRectangle(&rrect(gx + i * (cell + gap), gy + j * (cell + gap), cell, cell, 1.6), &b_text);
            }
            if sc.drawer_open {
                rt.FillRoundedRectangle(&rrect(outer, cy - 8.0, 3.0, 16.0, 1.5), &b_accent);
            }
        }
        self.draw_v_capsule(rt, sc, 0.0, w_l, BTN_W + taskbar_full::V_COMPANION_GAP, outer, cover, cover_px)
    }

    /// Polish 1: the vertical player capsule at `(ix, y0)`, `iw` wide: `[♫]`
    /// idle, else cover · 2 px progress · Play-Pause / Next / Mute stacked.
    #[allow(clippy::too_many_arguments)]
    fn draw_v_capsule(&mut self, rt: &ID2D1RenderTarget, sc: &Scene, ix: f64, iw: f64, y0: f64, outer: f64, cover: Option<&ID2D1Bitmap>, cover_px: u32) -> windows::core::Result<()> {
        use taskbar_full::{V_COVER, V_COVER_Y, V_CTRL, V_MUTE_Y, V_NEXT_Y, V_PILL_H, V_PLAY_Y, V_PROGRESS_Y};
        let light = sc.theme.light;
        let (ar, ag, ab) = accent_for(sc.theme);
        let cx = ix + iw / 2.0;
        // SAFETY: drawing on the owning thread inside BeginDraw / EndDraw.
        unsafe {
            let text = if light { color(0x1F, 0x29, 0x37, 1.0) } else { color(0xF3, 0xF4, 0xF6, 1.0) };
            let muted = if light { color(0x1F, 0x29, 0x37, 0.55) } else { color(0xF3, 0xF4, 0xF6, 0.55) };
            let b_text = rt.CreateSolidColorBrush(&text, None)?;
            let b_muted = rt.CreateSolidColorBrush(&muted, None)?;
            let b_hover = rt.CreateSolidColorBrush(&if light { color(0, 0, 0, 0.06) } else { color(255, 255, 255, 0.09) }, None)?;
            let b_press = rt.CreateSolidColorBrush(&if light { color(0, 0, 0, 0.10) } else { color(255, 255, 255, 0.05) }, None)?;
            let b_pill = rt.CreateSolidColorBrush(&if light { color(255, 255, 255, 0.58) } else { color(255, 255, 255, 0.075) }, None)?;
            let b_hair = rt.CreateSolidColorBrush(&if light { color(0, 0, 0, 0.09) } else { color(255, 255, 255, 0.10) }, None)?;
            let b_accent = rt.CreateSolidColorBrush(&color(ar, ag, ab, 1.0), None)?;
            let none = None::<&ID2D1StrokeStyle>;
            let state_fill = |z: HitZone| {
                if sc.pressed == Some(z) && sc.hover == Some(z) {
                    Some(&b_press)
                } else if sc.hover == Some(z) {
                    Some(&b_hover)
                } else {
                    None
                }
            };
            if !sc.expanded {
                if let Some(b) = state_fill(HitZone::PlayerIcon) {
                    rt.FillRoundedRectangle(&rrect(ix, y0, iw, BTN_W, 5.0), b);
                }
                self.note(rt, cx, y0 + BTN_W / 2.0, &b_text)?;
                if sc.player_open {
                    rt.FillRoundedRectangle(&rrect(outer, y0 + BTN_W / 2.0 - 8.0, 3.0, 16.0, 1.5), &b_accent);
                }
                return Ok(());
            }
            rt.FillRoundedRectangle(&rrect(ix, y0, iw, V_PILL_H, 6.0), &b_pill);
            rt.DrawRoundedRectangle(&rrect(ix + 0.5, y0 + 0.5, iw - 1.0, V_PILL_H - 1.0, 5.5), &b_hair, 1.0, none);
            if matches!(sc.hover, Some(HitZone::PlayerIcon)) {
                rt.FillRoundedRectangle(&rrect(ix + 2.0, y0 + 3.0, iw - 4.0, V_COVER + 6.0, 5.0), &b_hover);
            }
            let (cx0, cy0) = (cx - V_COVER / 2.0, y0 + V_COVER_Y);
            match cover {
                Some(bmp) => {
                    let bb = rt.CreateBitmapBrush(
                        bmp,
                        Some(&D2D1_BITMAP_BRUSH_PROPERTIES { extendModeX: D2D1_EXTEND_MODE_CLAMP, extendModeY: D2D1_EXTEND_MODE_CLAMP, interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR }),
                        None,
                    )?;
                    let k = (V_COVER / f64::from(cover_px.max(1))) as f32;
                    bb.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: cx0 as f32, M32: cy0 as f32 });
                    rt.FillRoundedRectangle(&rrect(cx0, cy0, V_COVER, V_COVER, 5.0), &bb);
                }
                None => {
                    let em = rt.CreateSolidColorBrush(&color(ar, ag, ab, if light { 0.16 } else { 0.24 }), None)?;
                    rt.FillRoundedRectangle(&rrect(cx0, cy0, V_COVER, V_COVER, 5.0), &em);
                    self.note(rt, cx, cy0 + V_COVER / 2.0, &b_accent)?;
                }
            }
            if sc.player_open {
                rt.FillRoundedRectangle(&rrect(outer, cy0 + V_COVER / 2.0 - 8.0, 3.0, 16.0, 1.5), &b_accent);
            }
            // 2 px progress under the cover.
            let (px0, pw, py) = (ix + 5.0, iw - 10.0, y0 + V_PROGRESS_Y);
            rt.FillRoundedRectangle(&rrect(px0, py, pw, 2.0, 1.0), &b_hair);
            let p = f64::from(sc.progress_milli) / 1000.0;
            if p > 0.0 {
                rt.FillRoundedRectangle(&rrect(px0, py, (pw * p).max(2.0), 2.0, 1.0), if sc.playing { &b_accent } else { &b_muted });
            }
            for (z, oy) in [(HitZone::PlayPause, V_PLAY_Y), (HitZone::Next, V_NEXT_Y), (HitZone::Mute, V_MUTE_Y)] {
                let top = y0 + oy;
                if let Some(b) = state_fill(z) {
                    rt.FillRoundedRectangle(&rrect(cx - V_CTRL / 2.0, top, V_CTRL, V_CTRL, 5.0), b);
                }
                let (mx, cy) = (cx, top + V_CTRL / 2.0);
                match z {
                    HitZone::Next => {
                        rt.FillRoundedRectangle(&rrect(mx + 3.2, cy - 5.0, 1.8, 10.0, 0.9), &b_text);
                        self.fill_poly(rt, &[v2(mx - 4.5, cy - 5.0), v2(mx - 4.5, cy + 5.0), v2(mx + 2.6, cy)], &b_text.cast()?)?;
                    }
                    HitZone::PlayPause if sc.playing => {
                        rt.FillRoundedRectangle(&rrect(mx - 4.2, cy - 5.5, 3.0, 11.0, 1.0), &b_text);
                        rt.FillRoundedRectangle(&rrect(mx + 1.2, cy - 5.5, 3.0, 11.0, 1.0), &b_text);
                    }
                    HitZone::PlayPause => self.fill_poly(rt, &[v2(mx - 3.5, cy - 6.0), v2(mx - 3.5, cy + 6.0), v2(mx + 6.0, cy)], &b_text.cast()?)?,
                    _ => {
                        let mx = mx - 2.5;
                        rt.FillRoundedRectangle(&rrect(mx - 5.0, cy - 2.6, 3.4, 5.2, 0.8), &b_text);
                        self.fill_poly(rt, &[v2(mx - 2.2, cy - 2.6), v2(mx + 2.4, cy - 6.0), v2(mx + 2.4, cy + 6.0), v2(mx - 2.2, cy + 2.6)], &b_text.cast()?)?;
                        if sc.muted {
                            let coral = if light { color(0xDC, 0x26, 0x26, 1.0) } else { color(0xF8, 0x71, 0x71, 1.0) };
                            let b_coral = rt.CreateSolidColorBrush(&coral, None)?;
                            let (x0, x1) = (mx + 4.6, mx + 9.8);
                            rt.DrawLine(v2(x0, cy - 2.6), v2(x1, cy + 2.6), &b_coral, 1.7, none);
                            rt.DrawLine(v2(x0, cy + 2.6), v2(x1, cy - 2.6), &b_coral, 1.7, none);
                        } else {
                            for radius in [4.4, 7.6] {
                                let pts: Vec<_> = (0..=8)
                                    .map(|i| {
                                        let a = (-50.0 + 12.5 * f64::from(i)).to_radians();
                                        v2(mx + 1.6 + radius * a.cos(), cy + radius * a.sin())
                                    })
                                    .collect();
                                for w in pts.windows(2) {
                                    rt.DrawLine(w[0], w[1], &b_text, 1.4, none);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// ♫: two note heads, stems and a beam.
    fn note(&self, rt: &ID2D1RenderTarget, cx: f64, cy: f64, brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush) -> windows::core::Result<()> {
        // SAFETY: drawing on the owning thread inside BeginDraw / EndDraw.
        unsafe {
            for hx in [cx - 4.2, cx + 3.8] {
                let hy = if hx < cx { cy + 4.0 } else { cy + 2.8 };
                rt.FillEllipse(&D2D1_ELLIPSE { point: v2(hx, hy), radiusX: 2.7, radiusY: 2.2 }, brush);
                rt.FillRectangle(&D2D_RECT_F { left: (hx + 1.4) as f32, top: (hy - 8.6) as f32, right: (hx + 2.7) as f32, bottom: hy as f32 }, brush);
            }
            let (l, r) = (cx - 2.8, cx + 6.5);
            self.fill_poly(rt, &[v2(l, cy - 4.6), v2(r, cy - 5.8), v2(r, cy - 3.4), v2(l, cy - 2.2)], &brush.cast()?)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tw(hwnd: isize, minimized: bool, active: bool) -> TrackedWindow {
        TrackedWindow { hwnd, pid: 1, title: String::new(), aumid: None, exe: None, minimized, active }
    }

    #[test]
    fn polish1_effective_fg_skips_the_taskbar() {
        assert_eq!(resolve_effective_fg(0x10, true, 0x99), 0x99, "Shell_TrayWnd in front → last app");
        assert_eq!(resolve_effective_fg(0x10, false, 0x99), 0x10, "a normal app wins");
        assert_eq!(resolve_effective_fg(0, false, 0x99), 0x99);
        assert_eq!(resolve_effective_fg(0, true, 0), 0);
    }

    #[test]
    fn polish1_single_window_restore_minimize_cycle() {
        use AppClickAction::*;
        assert_eq!(decide_app_click(&[], 0x10, 0, 0), Launch);
        assert_eq!(decide_app_click(&[tw(0x10, true, false)], 0x10, 0, 0), Activate(0x10), "minimized → restore");
        assert_eq!(decide_app_click(&[tw(0x10, false, true)], 0x10, 0, 0), Minimize(0x10), "in front → minimize");
        assert_eq!(decide_app_click(&[tw(0x10, false, false)], 0x20, 0, 0), Activate(0x10), "background → focus");
        assert_eq!(decide_app_click(&[tw(0x10, false, false)], 0x55, 0x10, 0), Minimize(0x10), "its dialog in front → minimize");
        assert_eq!(decide_app_click(&[tw(0x10, false, true)], 0, 0, 0), Minimize(0x10), "unknown fg: tracker's active flag");
        assert_eq!(decide_app_click(&[tw(0x10, false, false)], 0, 0, 0), Activate(0x10));
    }

    #[test]
    fn polish1_multi_window_cycle_uses_the_pre_click_foreground() {
        use AppClickAction::*;
        let ws = [tw(0x10, false, true), tw(0x20, false, false), tw(0x30, true, false)];
        assert_eq!(decide_app_click(&ws, 0x10, 0, 0x20), Activate(0x20));
        assert_eq!(decide_app_click(&ws, 0x20, 0, 0x10), Activate(0x30));
        let two = [tw(0x10, false, false), tw(0x20, false, true)];
        assert_eq!(decide_app_click(&two, 0x20, 0, 0x10), Activate(0x10), "wraps around");
        assert_eq!(decide_app_click(&two, 0x77, 0, 0x20), Activate(0x20), "background → topmost");
        assert!(matches_fg(0x10, 0x55, 0x10) && !matches_fg(0, 0, 0));
    }

    #[test]
    fn polish1_auto_hidden_only_when_collapsed_or_off_screen_on_any_edge() {
        let r = |l, t, rr, b| RECT { left: l, top: t, right: rr, bottom: b };
        let mon = r(0, 0, 3440, 1440);
        // The four normal docks are visible.
        for t in [r(0, 1392, 3440, 1440), r(0, 0, 3440, 48), r(0, 0, 48, 1440), r(3392, 0, 3440, 1440)] {
            assert!(!taskbar_auto_hidden(&t, &mon), "{t:?}");
            assert!(bar_visible(true, false, Some(&t), &mon));
        }
        // 150 % on a negative-coordinate monitor, Left and Right.
        let m2 = r(-2560, -300, 0, 1140);
        assert!(!taskbar_auto_hidden(&r(-2560, -300, -2488, 1140), &m2));
        assert!(!taskbar_auto_hidden(&r(-72, -300, 0, 1140), &m2));
        // Auto-hidden: slid off each edge, or a 2 px sliver.
        for t in [r(0, 1438, 3440, 1486), r(0, -46, 3440, 2), r(-46, 0, 2, 1440), r(3438, 0, 3486, 1440), r(0, 1438, 3440, 1440), r(0, 0, 2, 1440), r(3438, 0, 3440, 1440)] {
            assert!(taskbar_auto_hidden(&t, &mon), "{t:?}");
        }
    }

    #[test]
    fn polish1_menus_and_hairline_follow_the_edge() {
        assert_eq!(menu_align(TaskbarEdge::Bottom), TPM_BOTTOMALIGN);
        assert_eq!(menu_align(TaskbarEdge::Top), TPM_TOPALIGN);
        assert_eq!(menu_align(TaskbarEdge::Left), TPM_LEFTALIGN | TPM_VCENTERALIGN);
        assert_eq!(menu_align(TaskbarEdge::Right), TPM_RIGHTALIGN | TPM_VCENTERALIGN);
        assert_eq!(hairline_rect(TaskbarEdge::Bottom, 100.0, 48.0, 1.0), (0.0, 0.0, 100.0, 1.0));
        assert_eq!(hairline_rect(TaskbarEdge::Top, 100.0, 48.0, 1.0), (0.0, 47.0, 100.0, 1.0));
        assert_eq!(hairline_rect(TaskbarEdge::Left, 48.0, 900.0, 1.0), (47.0, 0.0, 1.0, 900.0));
        assert_eq!(hairline_rect(TaskbarEdge::Right, 48.0, 900.0, 1.0 / 1.5), (0.0, 0.0, 1.0 / 1.5, 900.0));
        // The islands' cross column and the indicators' outer edge.
        let a = Axes::for_surface(TaskbarEdge::Left, 48.0, 900.0);
        assert_eq!((a.vertical, a.c0, a.cl, a.outer), (true, 4.0, 40.0, 1.0));
        let a = Axes::for_surface(TaskbarEdge::Right, 48.0, 900.0);
        assert_eq!(a.outer, 44.0);
        assert_eq!(a.pt(10.0, 20.0), (20.0, 10.0));
        let a = Axes::for_surface(TaskbarEdge::Bottom, 3114.0, 48.0);
        let (iy, ih) = taskbar_full::island_y(48.0);
        assert_eq!((a.vertical, a.c0, a.outer), (false, iy, iy + ih - 3.0));
        assert_eq!(Axes::for_surface(TaskbarEdge::Top, 3114.0, 48.0).outer, iy);
    }

    #[test]
    fn v4_1_polish3_file_explorer_items() {
        let item = |aumid: Option<&str>, path: Option<&str>| TaskbarAppItem {
            key: "k".into(),
            catalog_id: None,
            name: "x".into(),
            pinned: false,
            windows: Vec::new(),
            active: false,
            identity: crate::app_key::AppIdentity::new(aumid, path),
            pid: None,
            launchable: true,
        };
        assert!(is_file_explorer_item(&item(Some("Microsoft.Windows.Explorer"), None)));
        assert!(is_file_explorer_item(&item(Some("microsoft.windows.explorer"), None)));
        assert!(is_file_explorer_item(&item(None, Some(r"C:\Windows\explorer.exe"))));
        assert!(is_file_explorer_item(&item(None, Some(r"c:\windows\EXPLORER.EXE"))));
        for (a, p) in [
            (Some("Chrome"), Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe")),
            (Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), None),
            (None, Some(r"C:\Tools\notexplorer.exe")),
            (None, Some(r"C:\Windows\System32\notepad.exe")),
            (None, None),
        ] {
            assert!(!is_file_explorer_item(&item(a, p)), "{a:?} {p:?}");
        }
    }

    #[test]
    fn v4_1_calendar_chip_sits_at_the_trailing_end() {
        // Horizontal 1200 px surface / vertical 1204 px: 34 px chip, 4 px before the end.
        assert_eq!(chip_span(1200.0), (1162.0, 34.0));
        let (m0, ml) = chip_span(1204.0);
        assert!((m0 + ml - (1204.0 - 4.0)).abs() < 1e-9 && m0 >= 1204.0 - CAL_CHIP);
        assert!(!HitZone::Calendar.is_player());
    }

    #[test]
    fn polish1_taskbar_shell_classes() {
        for c in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "FluentOSTaskbarBar", "FluentOSTaskbarHost", "FluentOSWindowPreview"] {
            assert!(is_taskbar_shell_class(c), "{c}");
        }
        for c in ["Chrome_WidgetWin_1", "CASCADIA_HOSTING_WINDOW_CLASS", "CabinetWClass", "Progman", ""] {
            assert!(!is_taskbar_shell_class(c), "{c}");
        }
    }

    #[test]
    fn v4_step3_overflow_pill_and_menu_labels() {
        assert_eq!(overflow_badge(3), "+3");
        assert_eq!(overflow_badge(240), "+99");
        assert_eq!(overflow_label("Notepad", 0), "Notepad");
        assert_eq!(overflow_label("Notepad", 1), "● Notepad");
        assert_eq!(overflow_label("Edge", 4), "● Edge (4)");
        assert!(!HitZone::Overflow.is_player());
    }

    fn tray(l: i32, t: i32, r: i32, b: i32) -> RECT {
        RECT { left: l, top: t, right: r, bottom: b }
    }

    fn wh(r: &RECT) -> (i32, i32) {
        (r.right - r.left, r.bottom - r.top)
    }

    #[test]
    fn to_parent_client_maps_screen_to_taskbar_client() {
        // Primary 3440x1440 @100 %: 48 px taskbar at y=1392.
        let tray_r = tray(0, 1392, 3440, 1440);
        assert_eq!(to_parent_client(tray(4, 1397, 290, 1435), tray_r), (4, 5));
        // A left secondary monitor at negative coordinates.
        let tray_r = tray(-2560, 1392, 0, 1440);
        assert_eq!(to_parent_client(tray(-2548, 1397, -2466, 1435), tray_r), (12, 5));
        // 150 %: 72 px taskbar; the bar rect from bar_rect lands inside it.
        let tray_r = tray(0, 2088, 3840, 2160);
        let r = bar_rect(tray_r, None, TaskbarAnchor::Left, 12.0, ACTIVE_W, 38.0, 1.5);
        assert_eq!(to_parent_client(r, tray_r), (18, 7));
    }

    #[test]
    fn bar_height_fits_the_taskbar() {
        assert_eq!(bar_height(48.0), 38.0);
        assert_eq!(bar_height(40.0), 32.0);
        assert_eq!(bar_height(24.0), 24.0);
        assert_eq!(bar_height(72.0), 38.0);
    }

    #[test]
    fn bar_rect_left_and_right_at_100_and_150_percent() {
        // 1920x1080 @100 %: 48 px taskbar, tray (notify) from x=1700.
        let t = tray(0, 1032, 1920, 1080);
        let n = Some(tray(1700, 1032, 1920, 1080));
        let r = bar_rect(t, n, TaskbarAnchor::Left, 12.0, IDLE_W, 38.0, 1.0);
        assert_eq!((r.left, r.top), (12, 1037));
        assert_eq!(wh(&r), (82, 38));
        let r = bar_rect(t, n, TaskbarAnchor::Right, 12.0, ACTIVE_W, 38.0, 1.0);
        assert_eq!((r.right, wh(&r).0), (1700 - 12, 312));
        // 150 %: 72 px taskbar, everything scales.
        let t = tray(0, 2088, 3840, 2160);
        let r = bar_rect(t, None, TaskbarAnchor::Left, 12.0, ACTIVE_W, 38.0, 1.5);
        assert_eq!((r.left, wh(&r)), (18, (468, 57)));
        assert_eq!(r.top, 2088 + (72 - 57) / 2);
        let r = bar_rect(t, None, TaskbarAnchor::Right, 0.0, IDLE_W, 38.0, 1.5);
        assert_eq!(r.right, 3840);
    }

    #[test]
    fn bar_rect_handles_negative_coordinates_and_clamps() {
        // A left secondary monitor at negative x.
        let t = tray(-2560, 1392, 0, 1440);
        let r = bar_rect(t, None, TaskbarAnchor::Left, 12.0, IDLE_W, 38.0, 1.0);
        assert_eq!(r.left, -2548);
        // A huge offset never leaves the taskbar / crosses the tray.
        let n = Some(tray(-300, 1392, 0, 1440));
        let r = bar_rect(t, n, TaskbarAnchor::Left, 2400.0, ACTIVE_W, 38.0, 1.0);
        assert_eq!(r.right, -300);
        let r = bar_rect(t, n, TaskbarAnchor::Right, 2400.0, ACTIVE_W, 38.0, 1.0);
        assert_eq!(r.left, -2560 + 4);
        // Offset 0 on the left still keeps the 4 px pad.
        assert_eq!(bar_rect(t, None, TaskbarAnchor::Left, 0.0, IDLE_W, 38.0, 1.0).left, -2556);
        // A tray rect outside the taskbar is ignored.
        assert_eq!(right_bound(&t, Some(tray(10, 0, 20, 10))), 0);
    }

    #[test]
    fn dragged_offset_round_trips() {
        let t = tray(0, 2088, 3840, 2160);
        let n = Some(tray(3300, 2088, 3840, 2160));
        for anchor in [TaskbarAnchor::Left, TaskbarAnchor::Right] {
            let r = bar_rect(t, n, anchor, 120.0, ACTIVE_W, 38.0, 1.5);
            assert_eq!(offset_for_left(r.left, &t, n, anchor, r.right - r.left, 1.5), 120, "{anchor:?}");
        }
        assert_eq!(offset_for_left(-50, &t, n, TaskbarAnchor::Left, 100, 1.0), 0);
    }

    #[test]
    fn hit_test_idle_vs_expanded() {
        let h = 38.0;
        assert_eq!(hit_test(10.0, 19.0, false, h), Some(HitZone::Drawer));
        assert_eq!(hit_test(40.0, 19.0, false, h), None); // the gap
        assert_eq!(hit_test(60.0, 19.0, false, h), Some(HitZone::PlayerIcon));
        assert_eq!(hit_test(120.0, 19.0, false, h), None);
        assert_eq!(hit_test(10.0, 38.0, false, h), None);
        assert_eq!(hit_test(-1.0, 5.0, false, h), None);
        assert_eq!(hit_test(10.0, 19.0, true, h), Some(HitZone::Drawer));
        assert_eq!(hit_test(60.0, 19.0, true, h), Some(HitZone::PlayerIcon));
        assert_eq!(hit_test(150.0, 19.0, true, h), Some(HitZone::PlayerBody));
        assert_eq!(hit_test(213.0, 19.0, true, h), Some(HitZone::Prev));
        assert_eq!(hit_test(241.0, 19.0, true, h), Some(HitZone::PlayPause));
        assert_eq!(hit_test(269.0, 19.0, true, h), Some(HitZone::Next));
        assert_eq!(hit_test(297.0, 19.0, true, h), Some(HitZone::Mute));
        assert_eq!(hit_test(284.0, 19.0, true, h), Some(HitZone::Mute));
        assert_eq!(hit_test(227.0, 19.0, true, h), Some(HitZone::PlayerBody), "2 px gap between controls");
        assert_eq!(hit_test(311.0, 19.0, true, h), Some(HitZone::PlayerBody));
        assert_eq!(hit_test(312.0, 19.0, true, h), None);
        assert!(HitZone::Mute.is_player());
        assert!(!HitZone::Drawer.is_player() && HitZone::Next.is_player());
    }

    #[test]
    fn visibility_yields_only_to_fullscreen_disable_and_auto_hide() {
        let mon = tray(0, 0, 1920, 1080);
        let t = tray(0, 1032, 1920, 1080);
        // Not fullscreen, taskbar visible: shown (Start / Search open or not).
        assert!(bar_visible(true, false, Some(&t), &mon));
        assert!(!bar_visible(false, false, Some(&t), &mon));
        assert!(!bar_visible(true, true, Some(&t), &mon));
        assert!(!bar_visible(true, false, None, &mon));
        // Auto-hidden: slid below the monitor, or a 2 px sliver.
        assert!(!bar_visible(true, false, Some(&tray(0, 1078, 1920, 1126)), &mon));
        assert!(!bar_visible(true, false, Some(&tray(0, 1078, 1920, 1080)), &mon));
    }
}
