//! v4-Step 3 `FluentOSWindowPreview`: the multi-window hover preview above a
//! running app slot of the FullReplace taskbar surface.
//!
//! * A **non-layered** `WS_POPUP` (`WS_EX_TOPMOST | TOOLWINDOW | NOACTIVATE`):
//!   DWM thumbnails don't composite reliably over `UpdateLayeredWindow`
//!   surfaces, so this window is painted classically (Direct2D DC target on the
//!   `BeginPaint` HDC) with DWM rounded corners + immersive dark mode.
//! * Live window content via `DwmRegisterThumbnail`, each handle owned by an
//!   [`OwnedThumbnail`] (always unregistered on drop), letterboxed into its
//!   box; a failed / 0×0 / minimized-placeholder source shows the app icon
//!   + "已最小化 / Minimized" (or the caption) instead of a black box.
//! * 1..=5 windows → thumbnail cards (scaled down on narrow work areas, else
//!   the list); 6+ → a compact list (≤ 10 rows + "+N more").
//! * Pointer handoff is the pure [`step`] state machine: 280 ms hover delay,
//!   0 ms switching between running slots, 260 ms grace to travel into the
//!   popup. Its two one-shot timers exist only while hovering / visible.
//!
//! Lives on `fluent-taskbar` (created hidden at start-up, destroyed at its
//! teardown); no WebView, no polling.

use crate::win32::util::{hwnd_from, hwnd_raw, WideString};
use crate::win32::taskbar_full::TaskbarEdge;
use crate::win32::{app_drawer, icons};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, IsIconic, IsWindow, IsWindowVisible, KillTimer, LoadCursorW, PostMessageW, RegisterClassExW,
    SetTimer, SetWindowPos, ShowWindow, ShowWindowAsync, HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, WM_CLOSE,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Vector2;

// ───────────────────────────── layout (logical px) ─────────────────────────────

pub const CARD_W: f64 = 216.0;
pub const CARD_H: f64 = 162.0;
pub const HEADER_H: f64 = 28.0;
pub const THUMB_W: f64 = 200.0;
pub const THUMB_H: f64 = 125.0;
pub const CARD_PAD: f64 = 8.0;
pub const CARD_GAP: f64 = 8.0;
pub const POPUP_PAD: f64 = 10.0;
pub const CLOSE: f64 = 22.0;
pub const ICON_S: f64 = 16.0;
pub const FALLBACK_ICON: f64 = 40.0;
/// Cards narrower than this switch to the list.
pub const CARD_MIN_W: f64 = 150.0;
pub const MAX_CARDS: usize = 5;
pub const LIST_W: f64 = 268.0;
pub const ROW_H: f64 = 34.0;
pub const LIST_MAX_ROWS: usize = 10;
pub const LIST_PAD: f64 = 6.0;
pub const MORE_H: f64 = 26.0;
/// Gap between the popup and the taskbar top.
pub const ABOVE_GAP: f64 = 8.0;
/// The popup never gets wider than the work area minus this.
pub const SCREEN_MARGIN: f64 = 16.0;

pub const HOVER_DELAY_MS: u32 = 280;
pub const GRACE_MS: u32 = 260;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct R {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl R {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    fn right(&self) -> f64 {
        self.x + self.w
    }
    fn bottom(&self) -> f64 {
        self.y + self.h
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Cards,
    List,
}

/// One window's card (Cards) or row (List), popup-relative logical px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Entry {
    pub card: R,
    pub icon: R,
    pub title: R,
    pub close: R,
    /// The thumbnail box (Cards only).
    pub thumb: Option<R>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreviewLayout {
    pub mode: Mode,
    pub w: f64,
    pub h: f64,
    pub entries: Vec<Entry>,
    /// Windows not listed (List beyond 10 rows).
    pub more: usize,
    pub more_rect: Option<R>,
}

/// Pure: the popup for `n` windows on a work area `work_w_l` wide.
pub fn layout(n: usize, work_w_l: f64) -> PreviewLayout {
    if n == 0 {
        return PreviewLayout { mode: Mode::Cards, w: 0.0, h: 0.0, entries: Vec::new(), more: 0, more_rect: None };
    }
    let limit = (work_w_l - SCREEN_MARGIN).max(0.0);
    if n <= MAX_CARDS {
        let gaps = (n - 1) as f64 * CARD_GAP;
        let natural = 2.0 * POPUP_PAD + n as f64 * CARD_W + gaps;
        let card_w = if natural <= limit { CARD_W } else { (limit - 2.0 * POPUP_PAD - gaps) / n as f64 };
        if card_w >= CARD_MIN_W {
            return cards(n, card_w);
        }
    }
    list(n, limit)
}

fn cards(n: usize, card_w: f64) -> PreviewLayout {
    let thumb_w = card_w - 2.0 * CARD_PAD;
    let thumb_h = thumb_w * THUMB_H / THUMB_W;
    let card_h = HEADER_H + 1.0 + thumb_h + CARD_PAD;
    let entries = (0..n)
        .map(|i| {
            let x = POPUP_PAD + i as f64 * (card_w + CARD_GAP);
            let y = POPUP_PAD;
            let close = R::new(x + card_w - 6.0 - CLOSE, y + (HEADER_H - CLOSE) / 2.0, CLOSE, CLOSE);
            let title_x = x + CARD_PAD + ICON_S + 6.0;
            Entry {
                card: R::new(x, y, card_w, card_h),
                icon: R::new(x + CARD_PAD, y + (HEADER_H - ICON_S) / 2.0, ICON_S, ICON_S),
                title: R::new(title_x, y, (close.x - 4.0 - title_x).max(0.0), HEADER_H),
                close,
                thumb: Some(R::new(x + CARD_PAD, y + HEADER_H + 1.0, thumb_w, thumb_h)),
            }
        })
        .collect();
    let w = 2.0 * POPUP_PAD + n as f64 * card_w + (n - 1) as f64 * CARD_GAP;
    PreviewLayout { mode: Mode::Cards, w, h: 2.0 * POPUP_PAD + card_h, entries, more: 0, more_rect: None }
}

fn list(n: usize, limit: f64) -> PreviewLayout {
    let w = LIST_W.min(limit.max(120.0));
    let rows = n.min(LIST_MAX_ROWS);
    let more = n - rows;
    let entries = (0..rows)
        .map(|i| {
            let card = R::new(LIST_PAD, LIST_PAD + i as f64 * ROW_H, w - 2.0 * LIST_PAD, ROW_H);
            let close = R::new(card.right() - 6.0 - CLOSE, card.y + (ROW_H - CLOSE) / 2.0, CLOSE, CLOSE);
            let title_x = card.x + 10.0 + ICON_S + 8.0;
            Entry {
                card,
                icon: R::new(card.x + 10.0, card.y + (ROW_H - ICON_S) / 2.0, ICON_S, ICON_S),
                title: R::new(title_x, card.y, (close.x - 4.0 - title_x).max(0.0), ROW_H),
                close,
                thumb: None,
            }
        })
        .collect();
    let rows_bottom = LIST_PAD + rows as f64 * ROW_H;
    let more_rect = (more > 0).then(|| R::new(LIST_PAD, rows_bottom, w - 2.0 * LIST_PAD, MORE_H));
    let h = rows_bottom + if more > 0 { MORE_H } else { 0.0 } + LIST_PAD;
    PreviewLayout { mode: Mode::List, w, h, entries, more, more_rect }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewHit {
    Card(usize),
    Close(usize),
}

/// Pure: what's under a popup-relative logical point (padding / footer = `None`).
pub fn hit_test(x_l: f64, y_l: f64, l: &PreviewLayout) -> Option<PreviewHit> {
    l.entries.iter().enumerate().find_map(|(i, e)| {
        if e.close.contains(x_l, y_l) {
            Some(PreviewHit::Close(i))
        } else if e.card.contains(x_l, y_l) {
            Some(PreviewHit::Card(i))
        } else {
            None
        }
    })
}

/// Pure: `src` (w, h) fitted into `bx` keeping its aspect ratio, centred,
/// never enlarged beyond 1:1 (all in the same units, physical px).
pub fn letterbox(bx: R, src_w: f64, src_h: f64) -> Option<R> {
    if src_w <= 0.0 || src_h <= 0.0 || bx.w <= 0.0 || bx.h <= 0.0 {
        return None;
    }
    let s = (bx.w / src_w).min(bx.h / src_h).min(1.0);
    let (w, h) = (src_w * s, src_h * s);
    Some(R::new(bx.x + (bx.w - w) / 2.0, bx.y + (bx.h - h) / 2.0, w, h))
}

/// Pure: the popup's screen origin — centred above the hovered slot, its
/// bottom `ABOVE_GAP` above the taskbar top (or the work area's bottom, if
/// higher), clamped inside the work area.
pub fn position(anchor: RECT, tray: RECT, edge: TaskbarEdge, work: RECT, w_px: i32, h_px: i32, scale: f64) -> (i32, i32) {
    let gap = (ABOVE_GAP * scale).round() as i32;
    let (cx, cy) = ((anchor.left + anchor.right) / 2, (anchor.top + anchor.bottom) / 2);
    // Centred on the slot along the taskbar, clamped into the work area.
    let along_x = (cx - w_px / 2).min(work.right - w_px).max(work.left);
    let along_y = (cy - h_px / 2).min(work.bottom - h_px).max(work.top);
    match edge {
        TaskbarEdge::Bottom => (along_x, (work.bottom.min(tray.top) - gap - h_px).max(work.top)),
        TaskbarEdge::Top => (along_x, (work.top.max(tray.bottom) + gap).min(work.bottom - h_px).max(work.top)),
        TaskbarEdge::Left => ((work.left.max(tray.right) + gap).min(work.right - w_px).max(work.left), along_y),
        TaskbarEdge::Right => ((work.right.min(tray.left) - gap - w_px).max(work.left), along_y),
    }
}

// ───────────────────────────── pointer handoff (pure) ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    /// Hovering a running slot, the 280 ms delay running.
    Pending(String),
    /// Visible for this app, the pointer on its slot or the popup.
    Shown(String),
    /// Visible, the pointer left: the 260 ms grace timer running.
    Grace(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PEvent {
    /// The pointer is over a running app slot (its item key).
    SlotEnter(String),
    /// The pointer left the running slots (other zone / off the bar / pressed).
    SlotLeave,
    PopupEnter,
    PopupLeave,
    HoverTimer,
    GraceTimer,
    /// Drawer / menu / drag / mode switch / fullscreen / click: hide now.
    Dismiss,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    ArmHover,
    KillHover,
    ArmGrace,
    KillGrace,
    Show(String),
    Hide,
}

/// Pure: the handoff state machine.
pub fn step(phase: Phase, ev: PEvent) -> (Phase, Vec<Effect>) {
    use Effect::*;
    use Phase::*;
    match (phase, ev) {
        (_, PEvent::Dismiss) => (Idle, vec![KillHover, KillGrace, Hide]),
        (Idle, PEvent::SlotEnter(k)) => (Pending(k), vec![ArmHover]),
        (Pending(k), PEvent::SlotEnter(k2)) if k == k2 => (Pending(k), vec![]),
        (Pending(_), PEvent::SlotEnter(k2)) => (Pending(k2), vec![ArmHover]),
        (Pending(_), PEvent::SlotLeave) => (Idle, vec![KillHover]),
        (Pending(k), PEvent::HoverTimer) => (Shown(k.clone()), vec![KillHover, Show(k)]),
        (Shown(k), PEvent::SlotEnter(k2)) if k == k2 => (Shown(k), vec![]),
        (Shown(_), PEvent::SlotEnter(k2)) => (Shown(k2.clone()), vec![Show(k2)]),
        (Shown(k), PEvent::SlotLeave | PEvent::PopupLeave) => (Grace(k), vec![ArmGrace]),
        (Grace(k), PEvent::SlotEnter(k2)) if k == k2 => (Shown(k), vec![KillGrace]),
        (Grace(_), PEvent::SlotEnter(k2)) => (Shown(k2.clone()), vec![KillGrace, Show(k2)]),
        (Grace(k), PEvent::PopupEnter) => (Shown(k), vec![KillGrace]),
        (Grace(_), PEvent::GraceTimer) => (Idle, vec![KillGrace, Hide]),
        // Stray timers (already superseded) are just killed.
        (p, PEvent::HoverTimer) => (p, vec![KillHover]),
        (p, PEvent::GraceTimer) => (p, vec![KillGrace]),
        (p, _) => (p, vec![]),
    }
}

// ───────────────────────────── runtime ─────────────────────────────

/// A window shown in the preview.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewWindow {
    pub hwnd: isize,
    pub title: String,
    pub minimized: bool,
}

/// Everything needed to show the preview for one app (from `taskbar_bar`).
#[derive(Debug, Clone)]
pub struct PreviewRequest {
    pub key: String,
    pub name: String,
    pub icon: Option<String>,
    pub windows: Vec<PreviewWindow>,
    /// The hovered slot, screen px.
    pub anchor: RECT,
    /// The native taskbar (screen px) and its edge: the popup opens off it.
    pub tray: RECT,
    pub edge: TaskbarEdge,
    pub work: RECT,
    pub scale: f64,
    pub light: bool,
    pub accent: (u8, u8, u8),
}

/// Resolves an item key to a request (`None` = gone / not visible / no windows).
pub type Resolver = fn(&str) -> Option<PreviewRequest>;

/// Live DWM thumbnail handles (diagnostics: 0 whenever hidden).
static THUMBS_LIVE: AtomicUsize = AtomicUsize::new(0);
/// Armed preview timers (diagnostics: 0 when idle).
static TIMERS_LIVE: AtomicUsize = AtomicUsize::new(0);

/// `(live thumbnails, armed timers)`.
pub fn live_counts() -> (usize, usize) {
    (THUMBS_LIVE.load(Ordering::Acquire), TIMERS_LIVE.load(Ordering::Acquire))
}

/// RAII: a registered DWM thumbnail, always unregistered on drop.
struct OwnedThumbnail(isize);

impl OwnedThumbnail {
    fn register(dest: HWND, src: HWND) -> Option<Self> {
        // SAFETY: both are valid top-level windows; the id is released in Drop.
        let id = unsafe { DwmRegisterThumbnail(dest, src) }.ok()?;
        THUMBS_LIVE.fetch_add(1, Ordering::AcqRel);
        Some(Self(id))
    }
}

impl Drop for OwnedThumbnail {
    fn drop(&mut self) {
        // SAFETY: an id we registered and still own.
        let _ = unsafe { DwmUnregisterThumbnail(self.0) };
        THUMBS_LIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Slot {
    thumb: Option<OwnedThumbnail>,
    /// Draw the icon + label instead (no usable live thumbnail).
    fallback: bool,
}

struct View {
    req: PreviewRequest,
    layout: PreviewLayout,
    slots: Vec<Slot>,
}

const TIMER_HOVER: usize = 1;
const TIMER_GRACE: usize = 2;

thread_local! {
    static POPUP: Cell<isize> = const { Cell::new(0) };
    static PHASE: RefCell<Phase> = const { RefCell::new(Phase::Idle) };
    static RESOLVER: Cell<Option<Resolver>> = const { Cell::new(None) };
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
    static HOVER: Cell<Option<PreviewHit>> = const { Cell::new(None) };
    static DOWN: Cell<Option<PreviewHit>> = const { Cell::new(None) };
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static TIMER_BITS: Cell<u8> = const { Cell::new(0) };
    static RENDERER: RefCell<Option<PreviewRenderer>> = const { RefCell::new(None) };
}

fn popup() -> Option<HWND> {
    let h = POPUP.with(|p| p.get());
    (h != 0).then(|| hwnd_from(h))
}

/// `fluent-taskbar` start-up: registers the class and creates the hidden popup.
pub fn create(resolver: Resolver) {
    RESOLVER.with(|r| r.set(Some(resolver)));
    let class = WideString::new("FluentOSWindowPreview");
    // SAFETY: class registration + window creation on the calling (pumping) thread.
    let h = unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(popup_proc),
            hInstance: hinst.into(),
            lpszClassName: class.pcwstr(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.pcwstr(),
            WideString::new("FluentOS Window Preview").pcwstr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    };
    match h {
        Ok(h) => {
            // SAFETY: DWM attributes on our own window.
            unsafe {
                let pref = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const pref).cast(), std::mem::size_of_val(&pref) as u32);
            }
            POPUP.with(|p| p.set(hwnd_raw(h)));
            tracing::info!("FluentOSWindowPreview created (hidden; non-layered DWM popup, rounded, 0 thumbnails, 0 timers)");
        }
        Err(e) => tracing::warn!("window preview unavailable: {e}"),
    }
}

/// `fluent-taskbar` teardown: hide (drops every thumbnail, kills both timers) + destroy.
pub fn destroy() {
    event(PEvent::Dismiss);
    if let Some(h) = popup() {
        // SAFETY: our own window, on its owning thread.
        let _ = unsafe { DestroyWindow(h) };
    }
    POPUP.with(|p| p.set(0));
    RENDERER.with(|r| r.borrow_mut().take());
    let (thumbs, timers) = live_counts();
    tracing::info!("window preview destroyed ({thumbs} thumbnail(s), {timers} timer(s) left)");
}

/// The pointer is over a running app slot (`key`) — or not (`None`).
pub fn slot_hover(key: Option<String>) {
    event(match key {
        Some(k) => PEvent::SlotEnter(k),
        None => PEvent::SlotLeave,
    });
}

/// Hide now (drawer, menus, drags, clicks, mode switch, fullscreen, foreground change).
pub fn dismiss(reason: &str) {
    let active = PHASE.with(|p| *p.borrow() != Phase::Idle);
    if active {
        event(PEvent::Dismiss);
        tracing::debug!("window preview dismissed ({reason}); {:?} left", live_counts());
    }
}

pub fn is_visible() -> bool {
    // SAFETY: read-only query on our own window.
    popup().is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
}

/// The taskbar's items changed: follow the shown app (closed windows go,
/// new ones appear; the app gone → hide).
pub fn on_items_changed() {
    let Some((key, hwnds)) = VIEW.with(|v| v.borrow().as_ref().map(|v| (v.req.key.clone(), v.req.windows.iter().map(|w| w.hwnd).collect::<Vec<_>>()))) else {
        return;
    };
    let Some(req) = RESOLVER.with(|r| r.get()).and_then(|r| r(&key)) else {
        dismiss("app gone");
        return;
    };
    if req.windows.iter().map(|w| w.hwnd).collect::<Vec<_>>() == hwnds {
        VIEW.with(|v| {
            if let Some(v) = v.borrow_mut().as_mut() {
                v.req.windows = req.windows;
            }
        });
        invalidate();
    } else if !show(&key) {
        dismiss("no windows left");
    }
}

fn event(ev: PEvent) {
    let phase = PHASE.with(|p| std::mem::take(&mut *p.borrow_mut()));
    let (next, effects) = step(phase, ev);
    PHASE.with(|p| *p.borrow_mut() = next);
    for e in effects {
        match e {
            Effect::ArmHover => arm(TIMER_HOVER, HOVER_DELAY_MS),
            Effect::KillHover => kill(TIMER_HOVER),
            Effect::ArmGrace => arm(TIMER_GRACE, GRACE_MS),
            Effect::KillGrace => kill(TIMER_GRACE),
            Effect::Show(k) => {
                if !show(&k) {
                    PHASE.with(|p| *p.borrow_mut() = Phase::Idle);
                    kill(TIMER_GRACE);
                    hide_view();
                }
            }
            Effect::Hide => hide_view(),
        }
    }
}

fn bit(id: usize) -> u8 {
    1 << id
}

fn arm(id: usize, ms: u32) {
    let Some(h) = popup() else { return };
    if TIMER_BITS.with(|b| b.get()) & bit(id) == 0 {
        TIMERS_LIVE.fetch_add(1, Ordering::AcqRel);
    }
    TIMER_BITS.with(|b| b.set(b.get() | bit(id)));
    // SAFETY: (re)arming a one-shot timer on our own window.
    unsafe {
        SetTimer(Some(h), id, ms, None);
    }
}

fn kill(id: usize) {
    if TIMER_BITS.with(|b| b.get()) & bit(id) == 0 {
        return;
    }
    TIMER_BITS.with(|b| b.set(b.get() & !bit(id)));
    TIMERS_LIVE.fetch_sub(1, Ordering::AcqRel);
    if let Some(h) = popup() {
        // SAFETY: our own window's timer.
        let _ = unsafe { KillTimer(Some(h), id) };
    }
}

fn px(v: f64, scale: f64) -> i32 {
    (v * scale).round() as i32
}

fn to_px(r: R, scale: f64) -> R {
    R::new((r.x * scale).round(), (r.y * scale).round(), (r.w * scale).round(), (r.h * scale).round())
}

/// Shows (or switches) the popup for `key`; `false` = nothing to show.
fn show(key: &str) -> bool {
    let Some(h) = popup() else { return false };
    let Some(mut req) = RESOLVER.with(|r| r.get()).and_then(|r| r(key)) else { return false };
    // SAFETY: read-only query.
    req.windows.retain(|w| unsafe { IsWindow(Some(hwnd_from(w.hwnd))) }.as_bool());
    if req.windows.is_empty() {
        return false;
    }
    let scale = req.scale.max(0.5);
    let work_w_l = f64::from(req.work.right - req.work.left) / scale;
    let layout = layout(req.windows.len(), work_w_l);
    // Old thumbnails go first (switching apps re-registers).
    VIEW.with(|v| v.borrow_mut().take());
    let (w_px, h_px) = (px(layout.w, scale), px(layout.h, scale));
    let (x, y) = position(req.anchor, req.tray, req.edge, req.work, w_px, h_px, scale);
    // SAFETY: our own window: theme attribute, then size before the thumbnails are placed.
    unsafe {
        let dark = BOOL::from(!req.light);
        let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), std::mem::size_of::<BOOL>() as u32);
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_NOACTIVATE);
    }
    let slots = register_slots(h, &req, &layout, scale);
    let shown = slots.iter().filter(|s| s.thumb.is_some()).count();
    tracing::info!("window preview shown: {} ({} window(s), {:?}, {shown} live thumbnail(s)) at ({x}, {y}) {w_px}x{h_px}", req.name, req.windows.len(), layout.mode);
    VIEW.with(|v| *v.borrow_mut() = Some(View { req, layout, slots }));
    HOVER.with(|c| c.set(None));
    DOWN.with(|c| c.set(None));
    // SAFETY: our own window.
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    invalidate();
    true
}

fn register_slots(h: HWND, req: &PreviewRequest, layout: &PreviewLayout, scale: f64) -> Vec<Slot> {
    req.windows
        .iter()
        .zip(&layout.entries)
        .map(|(w, e)| {
            let Some(bx) = e.thumb else { return Slot { thumb: None, fallback: false } };
            let src = hwnd_from(w.hwnd);
            match OwnedThumbnail::register(h, src) {
                Some(t) if place_thumb(&t, src, to_px(bx, scale)) => Slot { thumb: Some(t), fallback: false },
                _ => Slot { thumb: None, fallback: true },
            }
        })
        .collect()
}

/// Sizes a thumbnail into its box; `false` = unusable (0×0 / minimized placeholder).
fn place_thumb(t: &OwnedThumbnail, src: HWND, bx: R) -> bool {
    // SAFETY: read-only queries + a property update of our own thumbnail.
    unsafe {
        let Ok(SIZE { cx, cy }) = DwmQueryThumbnailSourceSize(t.0) else { return false };
        if cx <= 0 || cy <= 0 {
            return false;
        }
        let iconic = IsIconic(src).as_bool();
        if iconic && (cx < 64 || cy < 64) {
            return false; // the minimized caption stub, not content
        }
        let mut client = RECT::default();
        let client_only = !iconic && GetClientRect(src, &mut client).is_ok() && client.right > 0 && client.bottom > 0;
        let (sw, sh) = if client_only { (client.right, client.bottom) } else { (cx, cy) };
        let Some(r) = letterbox(bx, f64::from(sw), f64::from(sh)) else { return false };
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT { left: r.x.round() as i32, top: r.y.round() as i32, right: r.right().round() as i32, bottom: r.bottom().round() as i32 },
            rcSource: RECT::default(),
            opacity: 255,
            fVisible: BOOL::from(true),
            fSourceClientAreaOnly: BOOL::from(client_only),
        };
        DwmUpdateThumbnailProperties(t.0, &props).is_ok()
    }
}

fn hide_view() {
    let had = VIEW.with(|v| v.borrow_mut().take()).is_some();
    HOVER.with(|c| c.set(None));
    DOWN.with(|c| c.set(None));
    if let Some(h) = popup() {
        // SAFETY: our own window.
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
    if had {
        let (thumbs, timers) = live_counts();
        tracing::info!("window preview hidden ({thumbs} thumbnail(s), {timers} timer(s) left)");
    }
}

fn invalidate() {
    if let Some(h) = popup() {
        // SAFETY: our own window.
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    }
}

/// Card click: restore if minimized + bring to the front, then hide.
fn activate(i: usize) {
    let Some(hwnd) = VIEW.with(|v| v.borrow().as_ref().and_then(|v| v.req.windows.get(i).map(|w| w.hwnd))) else { return };
    let h = hwnd_from(hwnd);
    // SAFETY: plain window-manager calls on a foreign top-level window.
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
    }
    app_drawer::force_foreground(h);
    dismiss("card click");
}

/// `x` / middle click: `WM_CLOSE` the window, drop its entry, re-layout.
fn close_entry(i: usize) {
    let left = VIEW.with(|v| {
        let mut v = v.borrow_mut();
        let view = v.as_mut()?;
        if i >= view.req.windows.len() {
            return None;
        }
        let w = view.req.windows.remove(i);
        if i < view.slots.len() {
            view.slots.remove(i); // unregisters its thumbnail
        }
        // SAFETY: a polite close request (the app may still ask to save).
        let _ = unsafe { PostMessageW(Some(hwnd_from(w.hwnd)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        tracing::info!("window preview: closed {:#x} ({})", w.hwnd, view.req.name);
        Some(view.req.windows.len())
    });
    match left {
        Some(0) => dismiss("last window closed"),
        Some(_) => relayout(),
        None => {}
    }
}

/// Re-layout the current view in place (thumbnails kept, re-sized).
fn relayout() {
    let Some(h) = popup() else { return };
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        let Some(view) = v.as_mut() else { return };
        let scale = view.req.scale.max(0.5);
        let work_w_l = f64::from(view.req.work.right - view.req.work.left) / scale;
        let layout = layout(view.req.windows.len(), work_w_l);
        if layout.mode != view.layout.mode || view.slots.len() != view.req.windows.len() {
            view.slots = Vec::new();
            view.slots = register_slots(h, &view.req, &layout, scale);
        } else {
            for ((slot, w), e) in view.slots.iter_mut().zip(&view.req.windows).zip(&layout.entries) {
                if let (Some(t), Some(bx)) = (&slot.thumb, e.thumb) {
                    if !place_thumb(t, hwnd_from(w.hwnd), to_px(bx, scale)) {
                        slot.thumb = None;
                        slot.fallback = true;
                    }
                }
            }
        }
        let (w_px, h_px) = (px(layout.w, scale), px(layout.h, scale));
        let (x, y) = position(view.req.anchor, view.req.tray, view.req.edge, view.req.work, w_px, h_px, scale);
        view.layout = layout;
        // SAFETY: our own window.
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_NOACTIVATE);
        }
    });
    HOVER.with(|c| c.set(None));
    invalidate();
}

fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    (i32::from(lp.0 as u16 as i16), i32::from((lp.0 >> 16) as u16 as i16))
}

fn hit_at(lp: LPARAM) -> Option<PreviewHit> {
    let (x, y) = lparam_xy(lp);
    VIEW.with(|v| {
        let v = v.borrow();
        let view = v.as_ref()?;
        let s = view.req.scale.max(0.5);
        hit_test(f64::from(x) / s, f64::from(y) / s, &view.layout)
    })
}

unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            if !TRACKING.with(|t| t.replace(true)) {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                // SAFETY: plain struct.
                let _ = unsafe { TrackMouseEvent(&mut tme) };
                event(PEvent::PopupEnter);
            }
            let hit = hit_at(lparam);
            if HOVER.with(|c| c.replace(hit)) != hit {
                invalidate();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            TRACKING.with(|t| t.set(false));
            HOVER.with(|c| c.set(None));
            DOWN.with(|c| c.set(None));
            invalidate();
            event(PEvent::PopupLeave);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            DOWN.with(|c| c.set(hit_at(lparam)));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let down = DOWN.with(|c| c.take());
            match hit_at(lparam).filter(|h| Some(*h) == down) {
                Some(PreviewHit::Card(i)) => activate(i),
                Some(PreviewHit::Close(i)) => close_entry(i),
                None => {}
            }
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            if let Some(PreviewHit::Card(i) | PreviewHit::Close(i)) = hit_at(lparam) {
                close_entry(i);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_HOVER => event(PEvent::HoverTimer),
                TIMER_GRACE => event(PEvent::GraceTimer),
                id => {
                    // SAFETY: an unknown timer of our own window.
                    let _ = unsafe { KillTimer(Some(hwnd), id) };
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: paired BeginPaint / EndPaint on our own window.
            unsafe {
                let dc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                paint(dc, rc);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        // SAFETY: default processing.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ───────────────────────────── Direct2D ─────────────────────────────

/// Pure: the label of a thumbnail box without live content.
pub fn fallback_label(w: &PreviewWindow, zh: bool) -> String {
    if w.minimized {
        if zh { "已最小化" } else { "Minimized" }.to_string()
    } else {
        w.title.clone()
    }
}

/// Pure: the list footer.
pub fn more_label(n: usize, zh: bool) -> String {
    if zh {
        format!("还有 {n} 个窗口")
    } else {
        format!("+{n} more")
    }
}

struct PreviewRenderer {
    rt: ID2D1DCRenderTarget,
    title: IDWriteTextFormat,
    center: IDWriteTextFormat,
    icons: Vec<(String, u32, ID2D1Bitmap)>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn color(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: f32::from(r) / 255.0, g: f32::from(g) / 255.0, b: f32::from(b) / 255.0, a }
}

fn rrect(r: R, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: d2r(r), radiusX: radius, radiusY: radius }
}

fn d2r(r: R) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x as f32, top: r.y as f32, right: r.right() as f32, bottom: r.bottom() as f32 }
}

fn text_format(dw: &IDWriteFactory, family: &str, size: f32, align: DWRITE_TEXT_ALIGNMENT) -> windows::core::Result<IDWriteTextFormat> {
    // SAFETY: DirectWrite factory calls.
    unsafe {
        let f = dw.CreateTextFormat(WideString::new(family).pcwstr(), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, WideString::new("").pcwstr())?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetTextAlignment(align)?;
        let sign = dw.CreateEllipsisTrimmingSign(&f)?;
        let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
        f.SetTrimming(&trimming, &sign)?;
        Ok(f)
    }
}

impl PreviewRenderer {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: factory / target creation on the owning thread.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 0.0,
                dpiY: 0.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = factory.CreateDCRenderTarget(&props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let family = crate::win32::taskbar_bar::font_family(&dw);
            Ok(Self { rt, title: text_format(&dw, family, 12.0, DWRITE_TEXT_ALIGNMENT_LEADING)?, center: text_format(&dw, family, 12.0, DWRITE_TEXT_ALIGNMENT_CENTER)?, icons: Vec::new() })
        }
    }

    fn icon(&mut self, asset: &str, px: u32) -> Option<ID2D1Bitmap> {
        if let Some((_, _, b)) = self.icons.iter().find(|(a, p, _)| a == asset && *p == px) {
            return Some(b.clone());
        }
        let bytes = icons::cache().bytes(asset)?;
        let img = image::load_from_memory(&bytes).ok()?.resize_exact(px, px, image::imageops::FilterType::Lanczos3).to_rgba8();
        let (w, h) = img.dimensions();
        let mut bgra = img.into_raw();
        for p in bgra.chunks_exact_mut(4) {
            let a = u16::from(p[3]);
            let (r, g, b) = (u16::from(p[0]), u16::from(p[1]), u16::from(p[2]));
            p[0] = ((b * a + 127) / 255) as u8;
            p[1] = ((g * a + 127) / 255) as u8;
            p[2] = ((r * a + 127) / 255) as u8;
        }
        let props = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
        // SAFETY: `bgra` outlives the call; pitch = 4 * width.
        let bmp = unsafe { self.rt.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(bgra.as_ptr().cast()), w * 4, &props) }.ok()?;
        if self.icons.len() >= 16 {
            self.icons.remove(0);
        }
        self.icons.push((asset.to_string(), px, bmp.clone()));
        Some(bmp)
    }

    fn draw(&mut self, dc: windows::Win32::Graphics::Gdi::HDC, rc: RECT, view: &View, hover: Option<PreviewHit>) -> windows::core::Result<()> {
        let scale = view.req.scale.max(0.5);
        let light = view.req.light;
        let zh = crate::i18n::is_zh();
        let icon16 = view.req.icon.as_deref().and_then(|a| self.icon(a, (ICON_S * scale).round() as u32));
        let icon40 = if view.slots.iter().any(|s| s.fallback) { view.req.icon.as_deref().and_then(|a| self.icon(a, (FALLBACK_ICON * scale).round() as u32)) } else { None };
        let rt: ID2D1RenderTarget = windows::core::Interface::cast(&self.rt)?;
        let (fg, fg2) = if light { (color(0x1A, 0x1A, 0x1A, 1.0), color(0x5C, 0x5C, 0x5C, 1.0)) } else { (color(0xFF, 0xFF, 0xFF, 1.0), color(0xC5, 0xC5, 0xC5, 1.0)) };
        let wash = if light { color(0, 0, 0, 0.05) } else { color(0xFF, 0xFF, 0xFF, 0.07) };
        let well = if light { color(0, 0, 0, 0.04) } else { color(0, 0, 0, 0.22) };
        // SAFETY: render-target calls between BeginDraw / EndDraw on the owning thread.
        unsafe {
            self.rt.BindDC(dc, &rc)?;
            rt.SetDpi(96.0 * scale as f32, 96.0 * scale as f32);
            rt.BeginDraw();
            rt.Clear(Some(&if light { color(0xF9, 0xF9, 0xF9, 1.0) } else { color(0x2C, 0x2C, 0x2C, 1.0) }));
            let brush = rt.CreateSolidColorBrush(&fg, None)?;
            for (i, (e, w)) in view.layout.entries.iter().zip(&view.req.windows).enumerate() {
                let hovered = matches!(hover, Some(PreviewHit::Card(j) | PreviewHit::Close(j)) if j == i);
                if hovered {
                    brush.SetColor(&wash);
                    rt.FillRoundedRectangle(&rrect(e.card, 6.0), &brush);
                }
                // Icon (or the app's initial while it loads).
                match &icon16 {
                    Some(b) => rt.DrawBitmap(b, Some(&d2r(e.icon)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
                    None => {
                        brush.SetColor(&color(view.req.accent.0, view.req.accent.1, view.req.accent.2, 1.0));
                        rt.FillRoundedRectangle(&rrect(e.icon, 4.0), &brush);
                    }
                }
                let title = if w.title.trim().is_empty() { view.req.name.clone() } else { w.title.clone() };
                brush.SetColor(&fg);
                let t = wide(&title);
                rt.DrawText(&t, &self.title, &d2r(e.title), &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                // Close button: coral fill on hover.
                let close_hot = hover == Some(PreviewHit::Close(i));
                if close_hot {
                    brush.SetColor(&color(0xC4, 0x2B, 0x1C, 1.0));
                    rt.FillRoundedRectangle(&rrect(e.close, 4.0), &brush);
                }
                brush.SetColor(&if close_hot { color(0xFF, 0xFF, 0xFF, 1.0) } else if hovered { fg } else { fg2 });
                let (cx, cy, d) = (e.close.x + e.close.w / 2.0, e.close.y + e.close.h / 2.0, 4.5);
                let v = |x: f64, y: f64| Vector2 { X: x as f32, Y: y as f32 };
                rt.DrawLine(v(cx - d, cy - d), v(cx + d, cy + d), &brush, 1.2, None);
                rt.DrawLine(v(cx - d, cy + d), v(cx + d, cy - d), &brush, 1.2, None);
                // Thumbnail well (DWM composites the live content on top).
                if let Some(bx) = e.thumb {
                    brush.SetColor(&well);
                    rt.FillRoundedRectangle(&rrect(bx, 4.0), &brush);
                    if view.slots.get(i).is_some_and(|s| s.fallback) {
                        let s = FALLBACK_ICON;
                        let ir = R::new(bx.x + (bx.w - s) / 2.0, bx.y + (bx.h - s) / 2.0 - 10.0, s, s);
                        match &icon40 {
                            Some(b) => rt.DrawBitmap(b, Some(&d2r(ir)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
                            None => {
                                brush.SetColor(&color(view.req.accent.0, view.req.accent.1, view.req.accent.2, 1.0));
                                rt.FillRoundedRectangle(&rrect(ir, 8.0), &brush);
                            }
                        }
                        brush.SetColor(&fg2);
                        let label = wide(&fallback_label(w, zh));
                        let lr = R::new(bx.x + 8.0, ir.bottom() + 4.0, bx.w - 16.0, 20.0);
                        rt.DrawText(&label, &self.center, &d2r(lr), &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                    }
                }
            }
            if let Some(mr) = view.layout.more_rect {
                brush.SetColor(&fg2);
                let t = wide(&more_label(view.layout.more, zh));
                rt.DrawText(&t, &self.center, &d2r(mr), &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            }
            rt.EndDraw(None, None)
        }
    }
}

fn paint(dc: windows::Win32::Graphics::Gdi::HDC, rc: RECT) {
    let hover = HOVER.with(|c| c.get());
    RENDERER.with(|r| {
        let mut r = r.borrow_mut();
        if r.is_none() {
            *r = PreviewRenderer::new().map_err(|e| tracing::warn!("window preview: Direct2D init failed: {e}")).ok();
        }
        let Some(renderer) = r.as_mut() else { return };
        let failed = VIEW.with(|v| match v.borrow().as_ref() {
            Some(view) => renderer.draw(dc, rc, view, hover).map_err(|e| tracing::debug!("window preview paint failed: {e}; renderer re-created on the next paint")).is_err(),
            None => false,
        });
        if failed {
            *r = None;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: f64 = 3440.0;

    #[test]
    fn card_strip_for_one_three_five_windows() {
        for n in [1usize, 3, 5] {
            let l = layout(n, WIDE);
            assert_eq!(l.mode, Mode::Cards);
            assert_eq!(l.entries.len(), n);
            assert_eq!(l.w, 2.0 * POPUP_PAD + n as f64 * CARD_W + (n - 1) as f64 * CARD_GAP);
            assert_eq!(l.h, 2.0 * POPUP_PAD + CARD_H);
            let e = l.entries[n - 1];
            assert_eq!((e.card.w, e.card.h), (CARD_W, CARD_H));
            let t = e.thumb.unwrap();
            assert_eq!((t.w, t.h), (THUMB_W, THUMB_H));
            assert_eq!(t.bottom() + CARD_PAD, e.card.bottom());
            assert_eq!((e.close.w, e.close.h), (CLOSE, CLOSE));
            assert!(e.close.right() <= e.card.right() && e.title.right() < e.close.x && e.icon.right() < e.title.x);
            assert_eq!(e.card.right() + POPUP_PAD, l.w);
        }
    }

    #[test]
    fn narrow_screens_scale_cards_then_fall_back_to_the_list() {
        // 5 cards need 1132 px: a 1024 px work area scales them (16:10 kept).
        let l = layout(5, 1024.0);
        assert_eq!(l.mode, Mode::Cards);
        assert!(l.w <= 1024.0 - SCREEN_MARGIN + 1e-9);
        let t = l.entries[0].thumb.unwrap();
        assert!(t.w < THUMB_W && ((t.w / t.h) - THUMB_W / THUMB_H).abs() < 1e-9);
        // 800 px: cards would be < 150 px → the list.
        let l = layout(5, 800.0);
        assert_eq!(l.mode, Mode::List);
        assert_eq!(l.entries.len(), 5);
        // 1280 px fits 5 full cards.
        assert_eq!(layout(5, 1280.0).entries[0].card.w, CARD_W);
    }

    #[test]
    fn list_fallback_for_six_and_twelve_windows() {
        let l = layout(6, WIDE);
        assert_eq!((l.mode, l.entries.len(), l.more, l.w), (Mode::List, 6, 0, LIST_W));
        assert_eq!(l.h, 2.0 * LIST_PAD + 6.0 * ROW_H);
        assert!(l.entries.iter().all(|e| e.thumb.is_none() && e.card.h == ROW_H));
        let l = layout(12, WIDE);
        assert_eq!((l.entries.len(), l.more), (LIST_MAX_ROWS, 2));
        assert_eq!(l.h, 2.0 * LIST_PAD + 10.0 * ROW_H + MORE_H);
        let m = l.more_rect.unwrap();
        assert_eq!(m.y, l.entries[9].card.bottom());
        assert_eq!(more_label(2, false), "+2 more");
        assert_eq!(more_label(2, true), "还有 2 个窗口");
    }

    #[test]
    fn position_centres_above_the_slot_and_clamps_to_the_work_area() {
        let b = TaskbarEdge::Bottom;
        let tray = RECT { left: 0, top: 1392, right: 3440, bottom: 1440 };
        let work = RECT { left: 0, top: 0, right: 3440, bottom: 1392 };
        // 100 %: slot 1700..1740, popup 236x182.
        let (x, y) = position(RECT { left: 1700, top: 1396, right: 1740, bottom: 1436 }, tray, b, work, 236, 182, 1.0);
        assert_eq!((x, y), (1720 - 118, 1392 - 8 - 182));
        // Near the left edge: clamped.
        assert_eq!(position(RECT { left: 10, top: 1396, right: 50, bottom: 1436 }, tray, b, work, 236, 182, 1.0).0, 0);
        // Near the right edge: clamped.
        assert_eq!(position(RECT { left: 3420, top: 1396, right: 3440, bottom: 1436 }, tray, b, work, 236, 182, 1.0).0, 3440 - 236);
        // 150 %: 12 px gap; the work area bottom wins when it is higher.
        let work15 = RECT { left: 0, top: 0, right: 2560, bottom: 1368 };
        let tray15 = RECT { left: 0, top: 1368, right: 2560, bottom: 1440 };
        let (x, y) = position(RECT { left: 1250, top: 1380, right: 1310, bottom: 1440 }, tray15, b, work15, 354, 273, 1.5);
        assert_eq!((x, y), (1280 - 177, 1368 - 12 - 273));
        // Taller than the work area: pinned to its top.
        let small = RECT { left: 0, top: 0, right: 800, bottom: 700 };
        assert_eq!(position(RECT { left: 100, top: 700, right: 140, bottom: 740 }, RECT { top: 700, bottom: 748, ..small }, b, small, 300, 900, 1.0).1, 0);
    }

    #[test]
    fn polish1_position_opens_off_every_taskbar_edge() {
        // Top, 100 %: 8 px below the taskbar, centred on the slot.
        let tray = RECT { left: 0, top: 0, right: 3440, bottom: 48 };
        let work = RECT { left: 0, top: 48, right: 3440, bottom: 1440 };
        let slot = RECT { left: 1700, top: 4, right: 1740, bottom: 44 };
        assert_eq!(position(slot, tray, TaskbarEdge::Top, work, 236, 182, 1.0), (1720 - 118, 48 + 8));
        // Left, 100 %: 8 px right of the taskbar, centred vertically on the slot.
        let tray = RECT { left: 0, top: 0, right: 48, bottom: 1440 };
        let work = RECT { left: 48, top: 0, right: 3440, bottom: 1440 };
        let slot = RECT { left: 4, top: 700, right: 44, bottom: 740 };
        assert_eq!(position(slot, tray, TaskbarEdge::Left, work, 236, 182, 1.0), (48 + 8, 720 - 91));
        // …clamped into the work area near the top.
        let high = RECT { top: 10, bottom: 50, ..slot };
        assert_eq!(position(high, tray, TaskbarEdge::Left, work, 236, 182, 1.0).1, 0);
        // Right, 150 % on a negative-coordinate monitor: 12 px left of the taskbar.
        let tray = RECT { left: -72, top: -300, right: 0, bottom: 1140 };
        let work = RECT { left: -2560, top: -300, right: -72, bottom: 1140 };
        let slot = RECT { left: -66, top: 1000, right: -6, bottom: 1060 };
        let (x, y) = position(slot, tray, TaskbarEdge::Right, work, 354, 273, 1.5);
        assert_eq!((x, y), (-72 - 12 - 354, 1140 - 273));
        // Top, 150 %: 12 px below.
        let tray = RECT { left: 0, top: 0, right: 2560, bottom: 72 };
        let work = RECT { left: 0, top: 72, right: 2560, bottom: 1440 };
        assert_eq!(position(RECT { left: 0, top: 6, right: 60, bottom: 66 }, tray, TaskbarEdge::Top, work, 354, 273, 1.5), (0, 84));
    }

    #[test]
    fn hit_test_tells_cards_from_close_and_padding() {
        let l = layout(3, WIDE);
        let e1 = l.entries[1];
        assert_eq!(hit_test(e1.card.x + 20.0, e1.card.y + 60.0, &l), Some(PreviewHit::Card(1)));
        assert_eq!(hit_test(e1.close.x + 11.0, e1.close.y + 11.0, &l), Some(PreviewHit::Close(1)));
        assert_eq!(hit_test(2.0, 2.0, &l), None, "outer padding");
        assert_eq!(hit_test(e1.card.right() + CARD_GAP / 2.0, e1.card.y + 40.0, &l), None, "gap between cards");
        let l = layout(12, WIDE);
        let m = l.more_rect.unwrap();
        assert_eq!(hit_test(m.x + 30.0, m.y + 5.0, &l), None, "footer");
        assert_eq!(hit_test(l.entries[4].close.x + 1.0, l.entries[4].close.y + 1.0, &l), Some(PreviewHit::Close(4)));
    }

    #[test]
    fn letterbox_keeps_aspect_and_never_stretches() {
        let bx = R::new(10.0, 40.0, 200.0, 125.0);
        let r = letterbox(bx, 1920.0, 1080.0).unwrap();
        assert!((r.w - 200.0).abs() < 1e-9 && (r.h - 112.5).abs() < 1e-9 && (r.y - (40.0 + 6.25)).abs() < 1e-9);
        let r = letterbox(bx, 800.0, 1200.0).unwrap(); // portrait
        assert!((r.h - 125.0).abs() < 1e-9 && (r.x + r.w / 2.0 - 110.0).abs() < 1e-9);
        let r = letterbox(bx, 100.0, 50.0).unwrap(); // tiny: 1:1, centred
        assert_eq!((r.w, r.h), (100.0, 50.0));
        assert_eq!(letterbox(bx, 0.0, 0.0), None);
        assert_eq!(fallback_label(&PreviewWindow { hwnd: 1, title: "Doc".into(), minimized: true }, true), "已最小化");
        assert_eq!(fallback_label(&PreviewWindow { hwnd: 1, title: "Doc".into(), minimized: false }, false), "Doc");
    }

    fn run(evs: Vec<PEvent>) -> (Phase, Vec<Effect>) {
        let mut p = Phase::Idle;
        let mut all = Vec::new();
        for e in evs {
            let (n, fx) = step(p, e);
            p = n;
            all.extend(fx);
        }
        (p, all)
    }

    #[test]
    fn handoff_hover_delay_switch_grace_and_dismiss() {
        use Effect::*;
        use PEvent::*;
        let k = |s: &str| s.to_string();
        // Hover → 280 ms → shown.
        assert_eq!(run(vec![SlotEnter(k("a")), HoverTimer]), (Phase::Shown(k("a")), vec![ArmHover, KillHover, Show(k("a"))]));
        // Leaving before the delay cancels it.
        assert_eq!(run(vec![SlotEnter(k("a")), SlotLeave]), (Phase::Idle, vec![ArmHover, KillHover]));
        // Moving to another slot while pending restarts the delay.
        assert_eq!(run(vec![SlotEnter(k("a")), SlotEnter(k("b"))]).0, Phase::Pending(k("b")));
        // Shown: another running slot switches immediately (0 ms).
        let (p, fx) = run(vec![SlotEnter(k("a")), HoverTimer, SlotEnter(k("b"))]);
        assert_eq!(p, Phase::Shown(k("b")));
        assert_eq!(fx.last(), Some(&Show(k("b"))));
        // Slot → popup: grace armed, then cancelled on entering the popup.
        let (p, fx) = run(vec![SlotEnter(k("a")), HoverTimer, SlotLeave, PopupEnter]);
        assert_eq!(p, Phase::Shown(k("a")));
        assert_eq!(&fx[3..], &[ArmGrace, KillGrace]);
        // Popup → away: grace expires → hidden.
        let (p, fx) = run(vec![SlotEnter(k("a")), HoverTimer, PopupLeave, GraceTimer]);
        assert_eq!(p, Phase::Idle);
        assert_eq!(fx.last(), Some(&Hide));
        // Back onto a different slot during grace: switch, no hide.
        let (p, fx) = run(vec![SlotEnter(k("a")), HoverTimer, SlotLeave, SlotEnter(k("c"))]);
        assert_eq!(p, Phase::Shown(k("c")));
        assert_eq!(&fx[3..], &[ArmGrace, KillGrace, Show(k("c"))]);
        // Same slot during grace: no re-show.
        assert_eq!(run(vec![SlotEnter(k("a")), HoverTimer, SlotLeave, SlotEnter(k("a"))]).1.last(), Some(&KillGrace));
        // Dismiss from anywhere kills both timers + hides.
        assert_eq!(run(vec![SlotEnter(k("a")), Dismiss]), (Phase::Idle, vec![ArmHover, KillHover, KillGrace, Hide]));
        // Stray timers are only killed.
        assert_eq!(step(Phase::Idle, HoverTimer), (Phase::Idle, vec![KillHover]));
        assert_eq!(step(Phase::Shown(k("a")), GraceTimer), (Phase::Shown(k("a")), vec![KillGrace]));
        assert_eq!(step(Phase::Idle, SlotLeave), (Phase::Idle, vec![]));
    }
}
