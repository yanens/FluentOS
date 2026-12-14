//! `FluentOSJobProgress`: live Compress / Extract / image-job dialogs, drawn
//! natively (no WebView) — Direct2D on a software DC render target +
//! DirectWrite + `UpdateLayeredWindow`, the `taskbar_bar` pattern.
//!
//! * One topmost, non-activating layered popup on `fluent-shell`, created
//!   hidden at start-up; `SW_HIDE` and no timers while nothing is shown (the
//!   renderer is only built for the first job).
//! * v3.4-Polish 1, 7-Zip style: each job is a 380 × 132 (logical) dialog —
//!   title bar (drag to move, `×`), elapsed time + percentage, a 7 px bar and
//!   right-aligned buttons: 后台 / 取消 while running, 在资源管理器中显示 / 关闭
//!   when done, 关闭 after a failure or cancel. It opens right under the
//!   clicked item ([`dialog_stack_rect`]; flipped above near the bottom),
//!   else at the work area's bottom-right ([`card_stack_rect`]).
//! * Timers only while something is shown: 33 ms for the indeterminate pulse,
//!   else 1 s for the elapsed time; one-shot auto-dismiss (Done 3.5 s,
//!   Cancelled 2.5 s, Error 5 s), frozen while the pointer is on the dialog.
//! * Job threads only touch [`on_job_event`] (state + `PostThreadMessage`).

use crate::state::{self, lock};
use crate::win32::jobs::{self, JobEvent, JobKind, JobStatus};
use crate::win32::monitor::{self, MonitorInfo};
use crate::win32::taskbar_bar::{accent_for, color, font_family, load_theme, rrect, v2, Theme};
use crate::win32::util::{hwnd_from, hwnd_raw, WideString};
use crate::win32::{explorer_ctx, shell_ops};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_PIXEL_FORMAT, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Brush, ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, KillTimer, LoadCursorW, RegisterClassExW, SetCursor, SetTimer, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DWMCOLORIZATIONCOLORCHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_APP_JOB_PROGRESS: u32 = WM_APP + 0x91;

// ───────────────────────────── layout (logical px) ─────────────────────────────

pub const CARD_W: f64 = 380.0;
pub const CARD_H: f64 = 132.0;
const RADIUS: f32 = 12.0;
pub const CARD_GAP: f64 = 10.0;
/// Inset from the work area's edges.
pub const MARGIN: f64 = 16.0;
/// Gap between the clicked item's point and the dialog.
pub const ANCHOR_GAP: f64 = 20.0;
pub const MAX_CARDS: usize = 4;
const PAD: f64 = 16.0;
/// Draggable title bar height.
const TITLE_H: f64 = 36.0;
const TITLE_X: f64 = 44.0;
/// `×` (24 × 24) at the title bar's right.
const DISMISS_X: f64 = CARD_W - 8.0 - 24.0;
const DISMISS_Y: f64 = 6.0;
const DISMISS: f64 = 24.0;
const STATUS_Y: f64 = 40.0;
const STATUS_H: f64 = 22.0;
const TRACK_Y: f64 = 66.0;
const TRACK_H: f64 = 7.0;
const TRACK_W: f64 = CARD_W - 2.0 * PAD;
const BTN_Y: f64 = 88.0;
const BTN_H: f64 = 28.0;
const BTN_GAP: f64 = 8.0;

const DONE_LINGER: Duration = Duration::from_millis(3500);
const CANCELLED_LINGER: Duration = Duration::from_millis(2500);
const ERROR_LINGER: Duration = Duration::from_millis(5000);
const ANIM_MS: u32 = 33;
const TICK_MS: u32 = 1000;
const PULSE_PERIOD: f64 = 1.2;
const TIMER_ANIM: usize = 1;
const TIMER_DISMISS: usize = 2;
const TIMER_TICK: usize = 3;

fn finished(s: JobStatus) -> bool {
    s != JobStatus::Running
}

/// Window size (physical) for `count` stacked dialogs, never larger than `work`.
fn stack_size(work: RECT, count: usize, scale: f64) -> (i32, i32) {
    let n = count.clamp(1, MAX_CARDS) as f64;
    let w = monitor::to_physical(CARD_W, scale).min((work.right - work.left).max(1));
    let h = monitor::to_physical(n * CARD_H + (n - 1.0) * CARD_GAP, scale).min((work.bottom - work.top).max(1));
    (w, h)
}

/// `v` clamped into `[lo, hi]`; `fallback` when the range is empty (a work
/// area too small for the margins).
fn clamp_or(v: i32, lo: i32, hi: i32, fallback: i32) -> i32 {
    if hi < lo {
        fallback
    } else {
        v.clamp(lo, hi)
    }
}

/// Pure: `count` (1..=4) stacked dialogs at the work area's bottom-right,
/// `MARGIN` inside it, growing upward.
pub fn card_stack_rect(work: RECT, count: usize, scale: f64) -> RECT {
    let (w, h) = stack_size(work, count, scale);
    let m = monitor::to_physical(MARGIN, scale);
    let right = (work.right - m).max(work.left + w);
    let bottom = (work.bottom - m).max(work.top + h);
    RECT { left: right - w, top: bottom - h, right, bottom }
}

/// Pure: the dialog stack under the clicked item — centred on `anchor.x`,
/// `ANCHOR_GAP` below `anchor.y`, flipped above when it would cross the work
/// area's bottom margin; always clamped inside the work area's margins.
/// `None` → [`card_stack_rect`].
pub fn dialog_stack_rect(anchor: Option<POINT>, work: RECT, count: usize, scale: f64) -> RECT {
    let Some(pt) = anchor else { return card_stack_rect(work, count, scale) };
    let (w, h) = stack_size(work, count, scale);
    let m = monitor::to_physical(MARGIN, scale);
    let g = monitor::to_physical(ANCHOR_GAP, scale);
    let left = clamp_or(pt.x - w / 2, work.left + m, work.right - m - w, work.left);
    let mut top = pt.y + g;
    if top + h > work.bottom - m {
        top = pt.y - g - h;
    }
    let top = clamp_or(top, work.top + m, work.bottom - m - h, work.top);
    RECT { left, top, right: left + w, bottom: top + h }
}

/// Pure: a dragged window origin kept fully inside `work`.
pub fn clamp_origin(x: i32, y: i32, w: i32, h: i32, work: RECT) -> (i32, i32) {
    (clamp_or(x, work.left, work.right - w, work.left), clamp_or(y, work.top, work.bottom - h, work.top))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardPart {
    /// The 36 px title bar: drag to move.
    TitleBar,
    /// `×`: cancels a running job, dismisses a finished one.
    Dismiss,
    /// 后台 (running) / 关闭 (finished).
    SecondaryBtn,
    /// 取消 (running) / 在资源管理器中显示 (done).
    PrimaryBtn,
    Body,
}

/// Pure: the buttons of a dialog in `status` as `(part, x, width)`, right-aligned.
pub fn buttons(status: JobStatus) -> Vec<(CardPart, f64, f64)> {
    let right = CARD_W - PAD;
    match status {
        JobStatus::Running => vec![(CardPart::SecondaryBtn, right - 72.0 - BTN_GAP - 72.0, 72.0), (CardPart::PrimaryBtn, right - 72.0, 72.0)],
        JobStatus::Done => vec![(CardPart::PrimaryBtn, right - 64.0 - BTN_GAP - 136.0, 136.0), (CardPart::SecondaryBtn, right - 64.0, 64.0)],
        JobStatus::Error | JobStatus::Cancelled => vec![(CardPart::SecondaryBtn, right - 64.0, 64.0)],
    }
}

/// Pure hit test in logical window coordinates over the shown dialogs
/// (`statuses`, top to bottom): `(dialog index, part)`.
pub fn hit_test(x_l: f64, y_l: f64, statuses: &[JobStatus]) -> Option<(usize, CardPart)> {
    if !(0.0..CARD_W).contains(&x_l) || y_l < 0.0 {
        return None;
    }
    let pitch = CARD_H + CARD_GAP;
    let i = (y_l / pitch).floor() as usize;
    let y = y_l - i as f64 * pitch;
    if i >= MAX_CARDS || y >= CARD_H {
        return None;
    }
    let status = *statuses.get(i)?;
    if (DISMISS_X..DISMISS_X + DISMISS).contains(&x_l) && (DISMISS_Y..DISMISS_Y + DISMISS).contains(&y) {
        return Some((i, CardPart::Dismiss));
    }
    if y < TITLE_H {
        return Some((i, CardPart::TitleBar));
    }
    if (BTN_Y..BTN_Y + BTN_H).contains(&y) {
        if let Some((part, ..)) = buttons(status).into_iter().find(|(_, bx, bw)| (*bx..bx + bw).contains(&x_l)) {
            return Some((i, part));
        }
    }
    Some((i, CardPart::Body))
}

/// What the progress row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarState {
    /// Running with a known percentage.
    Determinate(u8),
    /// Running at 0 %: the animated pulse.
    Indeterminate,
    /// Done / Error / Cancelled: a static, status-coloured bar.
    Finished,
}

pub fn bar_state(status: JobStatus, pct: u8) -> BarState {
    match status {
        JobStatus::Running if pct == 0 => BarState::Indeterminate,
        JobStatus::Running => BarState::Determinate(pct.min(100)),
        _ => BarState::Finished,
    }
}

/// `00:07`, `12:34`, `1:02:03`.
pub fn fmt_elapsed(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

// ───────────────────────────── dialogs (any thread) ─────────────────────────────

#[derive(Debug, Clone)]
struct Card {
    id: u64,
    kind: JobKind,
    label: String,
    status: JobStatus,
    pct: u8,
    output: Option<PathBuf>,
    error: Option<String>,
    /// Physical screen point of the clicked item (dialog placement).
    anchor: Option<(i32, i32)>,
    started: Instant,
    ended: Option<Instant>,
    /// 后台: hidden while running; shown again when it ends.
    backgrounded: bool,
    /// Remaining show time of a finished dialog (frozen while hovered).
    linger: Duration,
    deadline: Option<Instant>,
}

static CARDS: Mutex<Vec<Card>> = Mutex::new(Vec::new());
static WND: AtomicIsize = AtomicIsize::new(0);

/// The dialog window exists (`jobs` then skips the duplicate "done" toast).
pub fn is_active() -> bool {
    WND.load(Ordering::Acquire) != 0
}

/// Any thread (`jobs::spawn_anchored`): a job started, progressed or ended.
pub fn on_job_event(kind: JobKind, anchor: Option<(i32, i32)>, ev: &JobEvent) {
    if !is_active() {
        return;
    }
    {
        let mut cards = lock(&CARDS);
        let pos = cards.iter().position(|c| c.id == ev.id);
        let card = match pos {
            Some(i) => &mut cards[i],
            None => {
                cards.push(Card {
                    id: ev.id,
                    kind,
                    label: ev.label.clone(),
                    status: ev.status,
                    pct: 0,
                    output: None,
                    error: None,
                    anchor,
                    started: Instant::now(),
                    ended: None,
                    backgrounded: false,
                    linger: Duration::ZERO,
                    deadline: None,
                });
                cards.last_mut().expect("just pushed")
            }
        };
        card.status = ev.status;
        card.pct = if ev.status == JobStatus::Done { 100 } else { ev.progress_pct.min(100).max(card.pct) };
        card.output = ev.output_path.as_ref().map(PathBuf::from);
        card.error = ev.error.clone();
        card.linger = match ev.status {
            JobStatus::Running => Duration::ZERO,
            JobStatus::Done => DONE_LINGER,
            JobStatus::Cancelled => CANCELLED_LINGER,
            JobStatus::Error => ERROR_LINGER,
        };
        if finished(ev.status) {
            card.ended.get_or_insert_with(Instant::now);
            // A backgrounded job pops back up with its result.
            card.backgrounded = false;
        }
        card.deadline = None;
        // Never more than MAX_CARDS: the oldest finished go first.
        while cards.len() > MAX_CARDS {
            match cards.iter().position(|c| finished(c.status)) {
                Some(i) => cards.remove(i),
                None => break,
            };
        }
    }
    if let Some(s) = state::get() {
        s.post_shell(WM_APP_JOB_PROGRESS);
    }
}

// ───────────────────────────── window (fluent-shell) ─────────────────────────────

/// Monitor of the current placement, with the anchor it was chosen for.
type PlacedMonitor = (Option<(i32, i32)>, MonitorInfo);

thread_local! {
    static RENDERER: RefCell<Option<Renderer>> = const { RefCell::new(None) };
    /// Monitor of the current placement, keyed by the anchor it was chosen for.
    static MON: Cell<Option<PlacedMonitor>> = const { Cell::new(None) };
    /// Window rect on screen (`None` = hidden).
    static RECT_NOW: Cell<Option<RECT>> = const { Cell::new(None) };
    static HOVER: Cell<Option<(usize, CardPart)>> = const { Cell::new(None) };
    static PRESSED: Cell<Option<(usize, CardPart)>> = const { Cell::new(None) };
    /// Title-bar drag: cursor offset from the window origin.
    static DRAG: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    /// Origin the user dragged the dialog to (until every dialog is gone).
    static PINNED: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static PAUSED: Cell<bool> = const { Cell::new(false) };
    static ANIM: Cell<bool> = const { Cell::new(false) };
    static TICK: Cell<bool> = const { Cell::new(false) };
    static THEME: Cell<Option<Theme>> = const { Cell::new(None) };
    static EPOCH: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn wnd() -> Option<HWND> {
    let h = WND.load(Ordering::Acquire);
    (h != 0).then(|| hwnd_from(h))
}

fn theme() -> Theme {
    THEME.with(|t| {
        if t.get().is_none() {
            t.set(Some(load_theme()));
        }
        t.get().expect("set above")
    })
}

/// `fluent-shell` start-up: the hidden window (no renderer, no timers yet).
pub fn create() {
    let class = WideString::new("FluentOSJobProgress");
    // SAFETY: class registration + window creation on the shell thread.
    let h = unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: class.pcwstr(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class.pcwstr(),
            WideString::new("FluentOS Job Progress").pcwstr(),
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
    match h {
        Ok(h) => {
            WND.store(hwnd_raw(h), Ordering::Release);
            tracing::info!("FluentOSJobProgress created (hidden; Direct2D dialogs on the first job)");
        }
        Err(e) => tracing::warn!("job progress window failed ({e}); jobs fall back to toasts"),
    }
}

fn kill_timers(h: HWND) {
    // SAFETY: our own window's timers, on the owning thread.
    unsafe {
        let _ = KillTimer(Some(h), TIMER_ANIM);
        let _ = KillTimer(Some(h), TIMER_TICK);
        let _ = KillTimer(Some(h), TIMER_DISMISS);
    }
    ANIM.with(|a| a.set(false));
    TICK.with(|t| t.set(false));
}

/// `fluent-shell` teardown.
pub fn destroy() {
    let h = WND.swap(0, Ordering::AcqRel);
    if h != 0 {
        kill_timers(hwnd_from(h));
        // SAFETY: our own window, on the owning thread.
        unsafe {
            let _ = DestroyWindow(hwnd_from(h));
        }
    }
    RENDERER.with(|r| r.borrow_mut().take());
    lock(&CARDS).clear();
}

/// The dialogs on screen (oldest on top), expired ones dropped.
fn visible_cards() -> Vec<Card> {
    let now = Instant::now();
    let paused = PAUSED.with(|p| p.get());
    let mut cards = lock(&CARDS);
    cards.retain(|c| c.deadline.map_or(true, |d| d > now));
    if !paused {
        for c in cards.iter_mut().filter(|c| finished(c.status) && c.deadline.is_none()) {
            c.deadline = Some(now + c.linger);
        }
    }
    let shown: Vec<Card> = cards.iter().filter(|c| !c.backgrounded).cloned().collect();
    let skip = shown.len().saturating_sub(MAX_CARDS);
    shown[skip..].to_vec()
}

fn shown_cards() -> Vec<Card> {
    let cards = lock(&CARDS);
    let shown: Vec<Card> = cards.iter().filter(|c| !c.backgrounded).cloned().collect();
    let skip = shown.len().saturating_sub(MAX_CARDS);
    shown[skip..].to_vec()
}

fn place_monitor(anchor: Option<(i32, i32)>) -> Option<MonitorInfo> {
    if let Some((key, mon)) = MON.with(|m| m.get()) {
        if key == anchor {
            return Some(mon);
        }
    }
    let pt = anchor.unwrap_or_else(|| {
        let mut p = POINT::default();
        // SAFETY: plain query.
        let _ = unsafe { GetCursorPos(&mut p) };
        (p.x, p.y)
    });
    let mons = monitor::enumerate();
    let found = monitor::monitor_index_at(&mons, pt.0, pt.1).map(|i| mons[i]).or_else(monitor::primary)?;
    MON.with(|m| m.set(Some((anchor, found))));
    Some(found)
}

/// Where the shown dialogs go: the dragged position, else under the anchor.
fn placement(cards: &[Card]) -> Option<(RECT, f64)> {
    let anchor = cards.iter().find_map(|c| c.anchor);
    let mon = place_monitor(anchor)?;
    let rect = match PINNED.with(|p| p.get()) {
        Some((x, y)) => {
            let r = dialog_stack_rect(None, mon.work, cards.len(), mon.scale);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let (x, y) = clamp_origin(x, y, w, h, mon.work);
            RECT { left: x, top: y, right: x + w, bottom: y + h }
        }
        None => dialog_stack_rect(anchor.map(|(x, y)| POINT { x, y }), mon.work, cards.len(), mon.scale),
    };
    Some((rect, mon.scale))
}

/// Shell thread (`WM_APP_JOB_PROGRESS`, timers, input): show / place / paint / hide.
pub fn refresh() {
    let Some(h) = wnd() else { return };
    let cards = visible_cards();
    if cards.is_empty() {
        if RECT_NOW.with(|r| r.take()).is_some() {
            // SAFETY: our own window.
            let _ = unsafe { ShowWindow(h, SW_HIDE) };
            tracing::debug!("job progress hidden");
        }
        kill_timers(h);
        MON.with(|m| m.set(None));
        HOVER.with(|x| x.set(None));
        PRESSED.with(|x| x.set(None));
        DRAG.with(|d| d.set(None));
        PAUSED.with(|p| p.set(false));
        // Nothing left at all (not just backgrounded): forget the dragged spot.
        if lock(&CARDS).is_empty() {
            PINNED.with(|p| p.set(None));
        }
        return;
    }
    let Some((rect, scale)) = placement(&cards) else { return };
    paint(h, rect, scale, &cards);
    let was = RECT_NOW.with(|r| r.replace(Some(rect)));
    // SAFETY: our own window and timers, on the owning (shell) thread.
    unsafe {
        if was.is_none() {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            tracing::debug!("job progress shown at ({}, {}) {}x{}", rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top);
        }
        // 33 ms only while a pulse is shown; else 1 s for the elapsed clock.
        let anim = cards.iter().any(|c| bar_state(c.status, c.pct) == BarState::Indeterminate);
        let tick = !anim && cards.iter().any(|c| c.status == JobStatus::Running);
        if anim != ANIM.with(|a| a.replace(anim)) {
            if anim {
                EPOCH.with(|e| e.set(Some(Instant::now())));
                SetTimer(Some(h), TIMER_ANIM, ANIM_MS, None);
            } else {
                let _ = KillTimer(Some(h), TIMER_ANIM);
            }
        }
        if tick != TICK.with(|t| t.replace(tick)) {
            if tick {
                SetTimer(Some(h), TIMER_TICK, TICK_MS, None);
            } else {
                let _ = KillTimer(Some(h), TIMER_TICK);
            }
        }
        // One one-shot dismiss timer for the earliest deadline.
        match cards.iter().filter_map(|c| c.deadline).min() {
            Some(d) => {
                let ms = d.saturating_duration_since(Instant::now()).as_millis().clamp(10, 60_000) as u32;
                SetTimer(Some(h), TIMER_DISMISS, ms, None);
            }
            None => {
                let _ = KillTimer(Some(h), TIMER_DISMISS);
            }
        }
    }
}

/// Pointer on the dialogs: freeze the finished dialogs' countdowns (resume on leave).
fn set_paused(paused: bool) {
    if PAUSED.with(|p| p.replace(paused)) == paused {
        return;
    }
    if paused {
        let now = Instant::now();
        for c in lock(&CARDS).iter_mut() {
            if let Some(d) = c.deadline.take() {
                c.linger = d.saturating_duration_since(now).max(Duration::from_millis(600));
            }
        }
    }
    refresh();
}

fn dismiss(id: u64) {
    lock(&CARDS).retain(|c| c.id != id);
    HOVER.with(|x| x.set(None));
    refresh();
}

fn background(id: u64) {
    if let Some(c) = lock(&CARDS).iter_mut().find(|c| c.id == id && c.status == JobStatus::Running) {
        c.backgrounded = true;
        tracing::info!("job #{id} continues in the background");
    }
    HOVER.with(|x| x.set(None));
    refresh();
}

fn cancel(id: u64) {
    if !jobs::cancel(id) {
        tracing::debug!("job #{id}: cancel after it ended");
    }
}

fn reveal(id: u64, out: &std::path::Path) {
    let out = out.to_string_lossy().into_owned();
    tracing::info!("job dialog: reveal {out}");
    explorer_ctx::post(move || {
        shell_ops::reveal_in_explorer(&out);
    });
    dismiss(id);
}

/// A click that went down and up on the same control.
fn activate(card: &Card, part: CardPart) {
    match (part, card.status) {
        (CardPart::Dismiss | CardPart::PrimaryBtn, JobStatus::Running) => cancel(card.id),
        (CardPart::SecondaryBtn, JobStatus::Running) => background(card.id),
        (CardPart::PrimaryBtn, JobStatus::Done) => match &card.output {
            Some(out) => reveal(card.id, out),
            None => dismiss(card.id),
        },
        (CardPart::Dismiss | CardPart::SecondaryBtn, _) => dismiss(card.id),
        _ => {}
    }
}

fn zone(lp: LPARAM) -> Option<(usize, CardPart)> {
    let scale = MON.with(|m| m.get()).map_or(1.0, |(_, m)| m.scale);
    let (x, y) = (i32::from(lp.0 as u16 as i16), i32::from((lp.0 >> 16) as u16 as i16));
    let statuses: Vec<JobStatus> = shown_cards().iter().map(|c| c.status).collect();
    hit_test(f64::from(x) / scale, f64::from(y) / scale, &statuses)
}

fn cursor() -> (i32, i32) {
    let mut p = POINT::default();
    // SAFETY: plain query.
    let _ = unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

/// Title-bar drag step: move the window (no repaint), kept inside the work area.
fn drag_to(hwnd: HWND, offset: (i32, i32)) {
    let (Some(rect), Some((_, mon))) = (RECT_NOW.with(|r| r.get()), MON.with(|m| m.get())) else { return };
    let (cx, cy) = cursor();
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    let (x, y) = clamp_origin(cx - offset.0, cy - offset.1, w, h, mon.work);
    if (x, y) == (rect.left, rect.top) {
        return;
    }
    PINNED.with(|p| p.set(Some((x, y))));
    RECT_NOW.with(|r| r.set(Some(RECT { left: x, top: y, right: x + w, bottom: y + h })));
    // SAFETY: our own window, moved on its own thread.
    let _ = unsafe { SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            if let Some(off) = DRAG.with(|d| d.get()) {
                drag_to(hwnd, off);
                return LRESULT(0);
            }
            if !TRACKING.with(|t| t.replace(true)) {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                // SAFETY: valid struct for our own window.
                let _ = unsafe { TrackMouseEvent(&mut tme) };
            }
            let z = zone(lparam);
            let changed = HOVER.with(|x| x.replace(z)) != z;
            if !PAUSED.with(|p| p.get()) {
                set_paused(true);
            } else if changed {
                repaint();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            TRACKING.with(|t| t.set(false));
            HOVER.with(|x| x.set(None));
            if DRAG.with(|d| d.get()).is_none() {
                set_paused(false);
            }
            LRESULT(0)
        }
        WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
            let hand = HOVER.with(|x| x.get()).is_some_and(|(_, part)| matches!(part, CardPart::Dismiss | CardPart::PrimaryBtn | CardPart::SecondaryBtn));
            // SAFETY: system cursor handles.
            unsafe {
                SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok());
            }
            LRESULT(1)
        }
        WM_LBUTTONDOWN => {
            match zone(lparam) {
                Some((_, CardPart::TitleBar)) => {
                    if let Some(rect) = RECT_NOW.with(|r| r.get()) {
                        let (cx, cy) = cursor();
                        DRAG.with(|d| d.set(Some((cx - rect.left, cy - rect.top))));
                        // SAFETY: capture for our own window while the button is down.
                        unsafe { SetCapture(hwnd) };
                    }
                }
                Some(z @ (_, CardPart::Dismiss | CardPart::PrimaryBtn | CardPart::SecondaryBtn)) => {
                    PRESSED.with(|p| p.set(Some(z)));
                    // SAFETY: as above.
                    unsafe { SetCapture(hwnd) };
                    repaint();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let pressed = PRESSED.with(|p| p.take());
            let dragged = DRAG.with(|d| d.take()).is_some();
            // SAFETY: releasing our own capture (WM_CAPTURECHANGED follows).
            let _ = unsafe { ReleaseCapture() };
            if dragged {
                return LRESULT(0);
            }
            match (pressed, zone(lparam)) {
                (Some(p), Some(z)) if p == z => {
                    if let Some(card) = shown_cards().get(p.0).cloned() {
                        activate(&card, p.1);
                    }
                }
                (Some(_), _) => repaint(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            DRAG.with(|d| d.set(None));
            if PRESSED.with(|p| p.take()).is_some() {
                repaint();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_ANIM | TIMER_TICK => repaint(),
                TIMER_DISMISS => {
                    // SAFETY: our own timer.
                    let _ = unsafe { KillTimer(Some(hwnd), TIMER_DISMISS) };
                    refresh();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            if lparam.0 != 0 {
                // SAFETY: WM_SETTINGCHANGE's lParam is a NUL-terminated string when non-null.
                let area = unsafe { PCWSTR(lparam.0 as *const u16).to_string() }.unwrap_or_default();
                if area == "ImmersiveColorSet" {
                    THEME.with(|t| t.set(Some(load_theme())));
                    repaint();
                }
            }
            LRESULT(0)
        }
        WM_DWMCOLORIZATIONCOLORCHANGED => {
            THEME.with(|t| t.set(Some(load_theme())));
            repaint();
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            MON.with(|m| m.set(None));
            refresh();
            LRESULT(0)
        }
        // SAFETY: default processing.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Redraw in place (pulse, clock, hover / press states).
fn repaint() {
    let (Some(h), Some(rect), Some((_, mon))) = (wnd(), RECT_NOW.with(|r| r.get()), MON.with(|m| m.get())) else { return };
    let cards = shown_cards();
    if !cards.is_empty() {
        let (w, hh) = stack_size(mon.work, cards.len(), mon.scale);
        let rect = if (rect.right - rect.left, rect.bottom - rect.top) == (w, hh) { rect } else { RECT { right: rect.left + w, bottom: rect.top + hh, ..rect } };
        paint(h, rect, mon.scale, &cards);
    }
}

fn paint(hwnd: HWND, rect: RECT, scale: f64, cards: &[Card]) {
    let (w, h) = ((rect.right - rect.left).max(1), (rect.bottom - rect.top).max(1));
    let phase = EPOCH.with(|e| e.get()).map_or(0.0, |t| (t.elapsed().as_secs_f64() / PULSE_PERIOD).fract());
    let view = View { scale, theme: theme(), hover: HOVER.with(|x| x.get()), pressed: PRESSED.with(|x| x.get()), phase };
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
                        *r = Renderer::new().map_err(|e| tracing::warn!("job progress: Direct2D init failed: {e}")).ok();
                    }
                    match r.as_ref().map(|rd| rd.draw(mem, w, h, &view, cards)) {
                        Some(Ok(())) => true,
                        Some(Err(e)) => {
                            tracing::debug!("job progress draw failed ({e}); recreating the render target");
                            *r = None;
                            false
                        }
                        None => false,
                    }
                });
                if drawn {
                    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                    let dst = POINT { x: rect.left, y: rect.top };
                    let size = SIZE { cx: w, cy: h };
                    let src = POINT::default();
                    if let Err(e) = UpdateLayeredWindow(hwnd, Some(screen), Some(&dst), Some(&size), Some(mem), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA) {
                        tracing::debug!("job progress UpdateLayeredWindow failed: {e}");
                    }
                }
                SelectObject(mem, old);
                let _ = DeleteObject(HGDIOBJ(dib.0));
            }
            Err(e) => tracing::debug!("job progress CreateDIBSection failed: {e}"),
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
}

// ───────────────────────────── renderer ─────────────────────────────

struct View {
    scale: f64,
    theme: Theme,
    hover: Option<(usize, CardPart)>,
    pressed: Option<(usize, CardPart)>,
    /// Indeterminate pulse phase, `0.0..1.0`.
    phase: f64,
}

struct Renderer {
    rt: ID2D1DCRenderTarget,
    title: IDWriteTextFormat,
    status: IDWriteTextFormat,
    pct: IDWriteTextFormat,
    button: IDWriteTextFormat,
    factory: ID2D1Factory,
}

fn text_format(dw: &IDWriteFactory, family: &str, weight: DWRITE_FONT_WEIGHT, size: f32, align: DWRITE_TEXT_ALIGNMENT) -> windows::core::Result<IDWriteTextFormat> {
    // SAFETY: DirectWrite factory calls on the owning thread.
    unsafe {
        let f = dw.CreateTextFormat(WideString::new(family).pcwstr(), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, WideString::new("").pcwstr())?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetTextAlignment(align)?;
        let sign = dw.CreateEllipsisTrimmingSign(&f)?;
        f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 }, &sign)?;
        Ok(f)
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn trect(l: f64, t: f64, r: f64, b: f64) -> D2D_RECT_F {
    D2D_RECT_F { left: l as f32, top: t as f32, right: r as f32, bottom: b as f32 }
}

/// Status line under the title.
fn status_text(c: &Card) -> String {
    match c.status {
        JobStatus::Running => crate::tr!("已用时 {}", "Elapsed {}", fmt_elapsed(c.started.elapsed().as_secs())),
        JobStatus::Done => crate::tr!("已完成 · 用时 {}", "Completed · {}", fmt_elapsed(c.ended.unwrap_or_else(Instant::now).duration_since(c.started).as_secs())),
        JobStatus::Cancelled => crate::tr!("已取消", "Cancelled"),
        JobStatus::Error => c.error.clone().unwrap_or_else(|| crate::tr!("失败", "Failed")),
    }
}

fn button_label(status: JobStatus, part: CardPart) -> String {
    match (status, part) {
        (JobStatus::Running, CardPart::SecondaryBtn) => crate::tr!("后台", "Background"),
        (JobStatus::Running, _) => crate::tr!("取消", "Cancel"),
        (JobStatus::Done, CardPart::PrimaryBtn) => crate::tr!("在资源管理器中显示", "Show in Explorer"),
        _ => crate::tr!("关闭", "Close"),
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
            let title = text_format(&dw, family, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let status = text_format(&dw, family, DWRITE_FONT_WEIGHT_REGULAR, 12.0, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let pct = text_format(&dw, family, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            let button = text_format(&dw, family, DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.0, DWRITE_TEXT_ALIGNMENT_CENTER)?;
            tracing::info!("job progress: Direct2D (software DC target) + DirectWrite ({family}) ready");
            Ok(Self { rt, title, status, pct, button, factory })
        }
    }

    fn draw(&self, dc: HDC, w: i32, h: i32, v: &View, cards: &[Card]) -> windows::core::Result<()> {
        let light = v.theme.light;
        let (ar, ag, ab) = accent_for(v.theme);
        let rt: ID2D1RenderTarget = windows::core::Interface::cast(&self.rt)?;
        let none = None::<&ID2D1StrokeStyle>;
        let text_opts = D2D1_DRAW_TEXT_OPTIONS_CLIP;
        let natural = DWRITE_MEASURING_MODE_NATURAL;
        // SAFETY: render-target calls between BeginDraw / EndDraw on the owning thread.
        unsafe {
            self.rt.BindDC(dc, &RECT { left: 0, top: 0, right: w, bottom: h })?;
            rt.SetDpi(96.0 * v.scale as f32, 96.0 * v.scale as f32);
            rt.BeginDraw();
            rt.Clear(Some(&color(0, 0, 0, 0.0)));
            let brush = |r: u8, g: u8, b: u8, a: f32| rt.CreateSolidColorBrush(&color(r, g, b, a), None);
            let (fg, bg_card) = if light { ((0x1A, 0x1A, 0x1A), (0xF9, 0xF9, 0xF9)) } else { ((0xF3, 0xF3, 0xF3), (0x2B, 0x2B, 0x2B)) };
            let ink = |a: f32| brush(fg.0, fg.1, fg.2, a);
            let b_card = brush(bg_card.0, bg_card.1, bg_card.2, if light { 0.985 } else { 0.975 })?;
            let b_shadow = brush(0, 0, 0, if light { 0.16 } else { 0.55 })?;
            let b_rim = if light { brush(255, 255, 255, 0.85)? } else { brush(255, 255, 255, 0.09)? };
            let (b_text, b_dim, b_track) = (ink(1.0)?, ink(0.66)?, ink(if light { 0.10 } else { 0.13 })?);
            let b_accent = brush(ar, ag, ab, 1.0)?;
            let (ok, err) = if light { ((0x05, 0x96, 0x69), (0xD1, 0x34, 0x38)) } else { ((0x34, 0xD3, 0x99), (0xFF, 0x7A, 0x6E)) };
            let b_ok = brush(ok.0, ok.1, ok.2, 1.0)?;
            let b_err = brush(err.0, err.1, err.2, 1.0)?;
            let b_muted = ink(0.38)?;
            // Text on the accent fill: dark on light accents.
            let lum = 0.2126 * f64::from(ar) + 0.7152 * f64::from(ag) + 0.0722 * f64::from(ab);
            let b_on_accent = if lum > 150.0 { brush(0, 0, 0, 0.9)? } else { brush(255, 255, 255, 1.0)? };
            for (i, c) in cards.iter().enumerate() {
                let y0 = i as f64 * (CARD_H + CARD_GAP);
                let state_of = |part: CardPart| (v.hover == Some((i, part)), v.pressed == Some((i, part)));
                // Surface: card + outer shadow rim + inner highlight rim.
                let outer = rrect(0.5, y0 + 0.5, CARD_W - 1.0, CARD_H - 1.0, RADIUS);
                rt.FillRoundedRectangle(&outer, &b_card);
                rt.DrawRoundedRectangle(&outer, &b_shadow, 1.0, none);
                rt.DrawRoundedRectangle(&rrect(1.5, y0 + 1.5, CARD_W - 3.0, CARD_H - 3.0, RADIUS - 1.0), &b_rim, 1.0, none);
                // Row 1: icon + title + ×.
                self.icon(&rt, c.kind, PAD - 2.0, y0 + 7.0, &b_accent)?;
                rt.DrawText(&wide(&c.label), &self.title, &trect(TITLE_X, y0 + 6.0, DISMISS_X - 6.0, y0 + 30.0), &b_text, text_opts, natural);
                let (hov, prs) = state_of(CardPart::Dismiss);
                if hov || prs {
                    let b = ink(if prs { 0.14 } else { 0.08 })?;
                    rt.FillRoundedRectangle(&rrect(DISMISS_X, y0 + DISMISS_Y, DISMISS, DISMISS, 6.0), &b);
                }
                let (cx, cy) = (DISMISS_X + DISMISS / 2.0, y0 + DISMISS_Y + DISMISS / 2.0);
                rt.DrawLine(v2(cx - 4.5, cy - 4.5), v2(cx + 4.5, cy + 4.5), &b_dim, 1.4, none);
                rt.DrawLine(v2(cx - 4.5, cy + 4.5), v2(cx + 4.5, cy - 4.5), &b_dim, 1.4, none);
                // Row 2: elapsed / status + percentage.
                let status_brush: &ID2D1SolidColorBrush = match c.status {
                    JobStatus::Done => &b_ok,
                    JobStatus::Error => &b_err,
                    _ => &b_dim,
                };
                rt.DrawText(&wide(&status_text(c)), &self.status, &trect(PAD, y0 + STATUS_Y, CARD_W - PAD - 64.0, y0 + STATUS_Y + STATUS_H), status_brush, text_opts, natural);
                let pct_text = match c.status {
                    JobStatus::Running if c.pct > 0 => format!("{}%", c.pct),
                    JobStatus::Done => "100%".to_string(),
                    _ => String::new(),
                };
                if !pct_text.is_empty() {
                    rt.DrawText(&wide(&pct_text), &self.pct, &trect(CARD_W - PAD - 60.0, y0 + STATUS_Y, CARD_W - PAD, y0 + STATUS_Y + STATUS_H), &b_text, text_opts, natural);
                }
                // Row 3: 7 px bar.
                let track = rrect(PAD, y0 + TRACK_Y, TRACK_W, TRACK_H, 3.5);
                rt.FillRoundedRectangle(&track, &b_track);
                match bar_state(c.status, c.pct) {
                    BarState::Determinate(p) => {
                        let fill = (TRACK_W * f64::from(p) / 100.0).max(TRACK_H);
                        rt.FillRoundedRectangle(&rrect(PAD, y0 + TRACK_Y, fill, TRACK_H, 3.5), &b_accent);
                    }
                    BarState::Indeterminate => {
                        let seg = TRACK_W * 0.3;
                        let x = PAD - seg + (TRACK_W + seg) * v.phase;
                        rt.PushAxisAlignedClip(&trect(PAD, y0 + TRACK_Y, PAD + TRACK_W, y0 + TRACK_Y + TRACK_H), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        rt.FillRoundedRectangle(&rrect(x, y0 + TRACK_Y, seg, TRACK_H, 3.5), &b_accent);
                        rt.PopAxisAlignedClip();
                    }
                    BarState::Finished => {
                        let (p, b): (u8, &ID2D1SolidColorBrush) = match c.status {
                            JobStatus::Done => (100, &b_ok),
                            JobStatus::Error => (100, &b_err),
                            _ => (c.pct, &b_muted),
                        };
                        if p > 0 {
                            let fill = (TRACK_W * f64::from(p) / 100.0).max(TRACK_H);
                            rt.FillRoundedRectangle(&rrect(PAD, y0 + TRACK_Y, fill, TRACK_H, 3.5), b);
                        }
                    }
                }
                // Row 4: buttons.
                for (part, bx, bw) in buttons(c.status) {
                    let (hov, prs) = state_of(part);
                    let r = rrect(bx, y0 + BTN_Y, bw, BTN_H, 5.0);
                    let label = wide(&button_label(c.status, part));
                    let text_rect = trect(bx + 4.0, y0 + BTN_Y, bx + bw - 4.0, y0 + BTN_Y + BTN_H);
                    match (c.status, part) {
                        // Primary accent: 在资源管理器中显示.
                        (JobStatus::Done, CardPart::PrimaryBtn) => {
                            let fill = brush(ar, ag, ab, if prs { 0.78 } else if hov { 0.9 } else { 1.0 })?;
                            rt.FillRoundedRectangle(&r, &fill);
                            rt.DrawText(&label, &self.button, &text_rect, &b_on_accent, text_opts, natural);
                        }
                        // Danger: 取消.
                        (JobStatus::Running, CardPart::PrimaryBtn) => {
                            let fill = brush(err.0, err.1, err.2, if prs { 0.32 } else if hov { 0.24 } else { 0.15 })?;
                            rt.FillRoundedRectangle(&r, &fill);
                            rt.DrawRoundedRectangle(&r, &brush(err.0, err.1, err.2, 0.35)?, 1.0, none);
                            rt.DrawText(&label, &self.button, &text_rect, &b_err, text_opts, natural);
                        }
                        // Secondary: 后台 / 关闭.
                        _ => {
                            let fill = ink(if prs { 0.03 } else if hov { 0.11 } else { 0.065 })?;
                            rt.FillRoundedRectangle(&r, &fill);
                            rt.DrawRoundedRectangle(&r, &ink(if light { 0.12 } else { 0.10 })?, 1.0, none);
                            rt.DrawText(&label, &self.button, &text_rect, &b_text, text_opts, natural);
                        }
                    }
                }
            }
            rt.EndDraw(None, None)
        }
    }

    /// 20 × 22 vector icon: a zipped box (archives) or a picture (image jobs).
    fn icon(&self, rt: &ID2D1RenderTarget, kind: JobKind, x: f64, y: f64, b: &ID2D1SolidColorBrush) -> windows::core::Result<()> {
        let none = None::<&ID2D1StrokeStyle>;
        // SAFETY: drawing on the owning thread inside BeginDraw / EndDraw.
        unsafe {
            match kind {
                JobKind::Extract | JobKind::Compress => {
                    rt.DrawRoundedRectangle(&rrect(x + 1.0, y + 2.0, 18.0, 19.0, 3.0), b, 1.5, none);
                    for k in 0..4 {
                        let yy = y + 4.0 + f64::from(k) * 3.0;
                        let dx = if k % 2 == 0 { -1.6 } else { 1.6 };
                        rt.DrawLine(v2(x + 10.0, yy), v2(x + 10.0 + dx, yy), b, 1.4, none);
                    }
                    rt.DrawRoundedRectangle(&rrect(x + 7.8, y + 15.0, 4.4, 3.6, 1.0), b, 1.3, none);
                }
                JobKind::Convert | JobKind::Resize => {
                    rt.DrawRoundedRectangle(&rrect(x + 1.0, y + 3.0, 18.0, 16.0, 3.0), b, 1.5, none);
                    rt.FillEllipse(&D2D1_ELLIPSE { point: v2(x + 6.5, y + 8.0), radiusX: 1.8, radiusY: 1.8 }, b);
                    let geo = self.factory.CreatePathGeometry()?;
                    let sink = geo.Open()?;
                    sink.BeginFigure(v2(x + 3.0, y + 17.0), D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLines(&[v2(x + 8.5, y + 11.0), v2(x + 12.0, y + 14.0), v2(x + 14.5, y + 11.5), v2(x + 17.0, y + 17.0)]);
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    sink.Close()?;
                    rt.FillGeometry(&geo, b, None::<&ID2D1Brush>);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(l: i32, t: i32, rr: i32, b: i32) -> RECT {
        RECT { left: l, top: t, right: rr, bottom: b }
    }
    fn pt(x: i32, y: i32) -> Option<POINT> {
        Some(POINT { x, y })
    }
    const WORK: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1032 };

    #[test]
    fn corner_stack_without_anchor() {
        let one = card_stack_rect(WORK, 1, 1.0);
        assert_eq!((one.left, one.top, one.right, one.bottom), (1920 - 16 - 380, 1032 - 16 - 132, 1904, 1016));
        for n in 1..=4 {
            let s = card_stack_rect(WORK, n, 1.0);
            assert_eq!((s.right, s.bottom), (1904, 1016), "anchored corner for {n}");
            assert_eq!(s.bottom - s.top, 132 * n as i32 + 10 * (n as i32 - 1));
        }
        assert_eq!(card_stack_rect(WORK, 9, 1.0), card_stack_rect(WORK, 4, 1.0));
        assert_eq!(card_stack_rect(WORK, 0, 1.0), one);
        assert_eq!(dialog_stack_rect(None, WORK, 2, 1.0), card_stack_rect(WORK, 2, 1.0), "no anchor → bottom-right");
    }

    #[test]
    fn anchored_below_the_clicked_item_centred() {
        let d = dialog_stack_rect(pt(960, 300), WORK, 1, 1.0);
        assert_eq!((d.left, d.top, d.right, d.bottom), (960 - 190, 320, 960 + 190, 320 + 132));
        // Two dialogs grow downward from the same top.
        let d2 = dialog_stack_rect(pt(960, 300), WORK, 2, 1.0);
        assert_eq!((d2.top, d2.bottom - d2.top), (320, 274));
    }

    #[test]
    fn flips_above_near_the_bottom() {
        let d = dialog_stack_rect(pt(960, 1000), WORK, 1, 1.0);
        assert_eq!(d.top, 1000 - 20 - 132, "flipped above the item");
        assert_eq!(d.bottom, 1000 - 20);
        // Exactly fitting stays below: 864 + 20 + 132 = 1016 = bottom margin.
        assert_eq!(dialog_stack_rect(pt(960, 864), WORK, 1, 1.0).top, 884);
        assert_eq!(dialog_stack_rect(pt(960, 865), WORK, 1, 1.0).top, 865 - 20 - 132);
        // Fits neither way (tall stack near the top-bottom): clamped inside the margins.
        let tall = dialog_stack_rect(pt(960, 400), WORK, 4, 1.0);
        assert!(tall.top >= 16 && tall.bottom <= 1016, "{tall:?}");
    }

    #[test]
    fn clamps_horizontally_at_screen_edges() {
        assert_eq!(dialog_stack_rect(pt(10, 300), WORK, 1, 1.0).left, 16);
        let right = dialog_stack_rect(pt(1915, 300), WORK, 1, 1.0);
        assert_eq!((right.left, right.right), (1920 - 16 - 380, 1904));
        // Near the top edge with the flip impossible: still inside.
        let top = dialog_stack_rect(pt(960, 2), r(0, 0, 1920, 200), 1, 1.0);
        assert!(top.top >= 16 && top.bottom <= 184, "{top:?}");
    }

    #[test]
    fn scales_and_handles_negative_monitors() {
        // 150 %: 570 × 198, gap 30, margin 24.
        let work = r(0, 0, 2880, 1548);
        let d = dialog_stack_rect(pt(1440, 300), work, 1, 1.5);
        assert_eq!((d.left, d.top, d.right - d.left, d.bottom - d.top), (1440 - 285, 330, 570, 198));
        let edge = dialog_stack_rect(pt(2870, 1500), work, 1, 1.5);
        assert_eq!((edge.right, edge.top), (2880 - 24, 1500 - 30 - 198));
        // A left monitor at negative coordinates.
        let left = r(-1920, 0, 0, 1032);
        let d = dialog_stack_rect(pt(-5, 500), left, 1, 1.0);
        assert_eq!((d.left, d.right, d.top), (-16 - 380, -16, 520));
        let d = dialog_stack_rect(pt(-1915, 500), left, 1, 1.0);
        assert_eq!(d.left, -1920 + 16);
        // A monitor above the primary.
        let above = r(0, -1080, 1920, -40);
        let d = dialog_stack_rect(pt(960, -100), above, 1, 1.0);
        assert_eq!(d.top, -100 - 20 - 132);
        // Tiny work area: never outside it.
        let tiny = r(100, 100, 300, 160);
        let s = dialog_stack_rect(pt(200, 120), tiny, 4, 1.0);
        assert!(s.left >= 100 && s.top >= 100 && s.right <= 300 && s.bottom <= 160, "{s:?}");
    }

    #[test]
    fn dragged_origin_stays_inside_the_work_area() {
        assert_eq!(clamp_origin(-50, -50, 380, 132, WORK), (0, 0));
        assert_eq!(clamp_origin(5000, 5000, 380, 132, WORK), (1540, 900));
        assert_eq!(clamp_origin(300, 200, 380, 132, WORK), (300, 200));
    }

    #[test]
    fn hit_test_parts_across_stacked_dialogs() {
        use CardPart::*;
        use JobStatus::*;
        let running = [Running];
        assert_eq!(hit_test(100.0, 18.0, &running), Some((0, TitleBar)));
        assert_eq!(hit_test(DISMISS_X + 12.0, 18.0, &running), Some((0, Dismiss)));
        assert_eq!(hit_test(100.0, 50.0, &running), Some((0, Body)));
        assert_eq!(hit_test(100.0, 100.0, &running), Some((0, Body)), "left of the buttons");
        // Running: [后台 212..284] [取消 292..364].
        assert_eq!(hit_test(250.0, 100.0, &running), Some((0, SecondaryBtn)));
        assert_eq!(hit_test(330.0, 100.0, &running), Some((0, PrimaryBtn)));
        assert_eq!(hit_test(288.0, 100.0, &running), Some((0, Body)), "8 px gap between buttons");
        assert_eq!(hit_test(330.0, 86.0, &running), Some((0, Body)), "above the button row");
        // Done: [在资源管理器中显示 156..292] [关闭 300..364].
        let stack = [Running, Done, Cancelled, Error];
        let y1 = CARD_H + CARD_GAP;
        assert_eq!(hit_test(200.0, y1 + 100.0, &stack), Some((1, PrimaryBtn)));
        assert_eq!(hit_test(330.0, y1 + 100.0, &stack), Some((1, SecondaryBtn)));
        // Cancelled / Error: only 关闭.
        assert_eq!(hit_test(330.0, 2.0 * y1 + 100.0, &stack), Some((2, SecondaryBtn)));
        assert_eq!(hit_test(200.0, 2.0 * y1 + 100.0, &stack), Some((2, Body)));
        assert_eq!(hit_test(DISMISS_X + 2.0, 3.0 * y1 + 10.0, &stack), Some((3, Dismiss)));
        assert_eq!(hit_test(100.0, 3.0 * y1 + 20.0, &stack), Some((3, TitleBar)));
        // Gaps and outside.
        assert_eq!(hit_test(100.0, CARD_H + 4.0, &stack), None, "10 px gap");
        assert_eq!(hit_test(100.0, y1 + 10.0, &running), None, "only one dialog shown");
        assert_eq!(hit_test(-1.0, 10.0, &running), None);
        assert_eq!(hit_test(CARD_W, 10.0, &running), None);
        assert_eq!(hit_test(10.0, 4.0 * y1 + 5.0, &[Running; 6]), None, "at most 4 dialogs");
    }

    #[test]
    fn buttons_follow_the_status() {
        let parts = |s| buttons(s).into_iter().map(|(p, ..)| p).collect::<Vec<_>>();
        assert_eq!(parts(JobStatus::Running), [CardPart::SecondaryBtn, CardPart::PrimaryBtn]);
        assert_eq!(parts(JobStatus::Done), [CardPart::PrimaryBtn, CardPart::SecondaryBtn]);
        assert_eq!(parts(JobStatus::Cancelled), [CardPart::SecondaryBtn]);
        assert_eq!(parts(JobStatus::Error), [CardPart::SecondaryBtn]);
        for s in [JobStatus::Running, JobStatus::Done, JobStatus::Error] {
            let b = buttons(s);
            let (_, x, w) = b.last().copied().unwrap();
            assert_eq!(x + w, CARD_W - PAD, "right-aligned");
            assert!(b.first().unwrap().1 >= PAD);
        }
    }

    /// Manual: renders sample dialogs to PNG (`FLUENTOS_DIALOG_PNG=<dir>
    /// cargo test render_dialog_preview -- --ignored`), light and dark.
    #[test]
    #[ignore]
    fn render_dialog_preview() {
        use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, CreateDIBSection, DeleteDC, SelectObject};
        let dir = std::env::var("FLUENTOS_DIALOG_PNG").expect("FLUENTOS_DIALOG_PNG");
        let card = |id, kind, label: &str, status, pct, error: Option<&str>| Card {
            id,
            kind,
            label: label.into(),
            status,
            pct,
            output: Some(PathBuf::from(r"C:\out")),
            error: error.map(str::to_string),
            anchor: None,
            started: Instant::now() - Duration::from_secs(4),
            ended: (status != JobStatus::Running).then(Instant::now),
            backgrounded: false,
            linger: Duration::ZERO,
            deadline: None,
        };
        let sets = [
            vec![
                card(1, JobKind::Compress, "压缩 项目资料.7z", JobStatus::Running, 48, None),
                card(2, JobKind::Extract, "智能解压 archive.zip", JobStatus::Running, 0, None),
                card(3, JobKind::Compress, "压缩 3 个项目", JobStatus::Done, 100, None),
                card(4, JobKind::Convert, "logo.png 转为 WebP", JobStatus::Cancelled, 30, None),
            ],
            vec![card(5, JobKind::Extract, "智能解压 broken.zip", JobStatus::Error, 12, Some("不是有效的 zip 文件：invalid Zip archive"))],
        ];
        let renderer = Renderer::new().unwrap();
        for light in [false, true] {
            for (k, cards) in sets.iter().enumerate() {
                let scale = 1.5;
                let (w, h) = stack_size(RECT { left: 0, top: 0, right: 4000, bottom: 4000 }, cards.len(), scale);
                let view = View { scale, theme: Theme { light, accent: (0x00, 0x78, 0xD4) }, hover: Some((0, CardPart::PrimaryBtn)), pressed: None, phase: 0.45 };
                // SAFETY: a private memory DC + DIB, freed below.
                unsafe {
                    let mem = CreateCompatibleDC(None);
                    let bmi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
                        ..Default::default()
                    };
                    let mut bits = std::ptr::null_mut();
                    let dib = CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
                    let old = SelectObject(mem, HGDIOBJ(dib.0));
                    renderer.draw(mem, w, h, &view, cards).unwrap();
                    let px = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
                    // Premultiplied BGRA over a neutral desktop colour → RGB.
                    let bg: [f32; 3] = if light { [0.80, 0.84, 0.90] } else { [0.10, 0.12, 0.16] };
                    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
                    for p in px.chunks_exact(4) {
                        let a = f32::from(p[3]) / 255.0;
                        for (c, b) in [(p[2], bg[0]), (p[1], bg[1]), (p[0], bg[2])] {
                            rgb.push(((f32::from(c) / 255.0 + b * (1.0 - a)) * 255.0).round().min(255.0) as u8);
                        }
                    }
                    let path = std::path::Path::new(&dir).join(format!("dialog_{}_{k}.png", if light { "light" } else { "dark" }));
                    image::save_buffer(&path, &rgb, w as u32, h as u32, image::ColorType::Rgb8).unwrap();
                    SelectObject(mem, old);
                    let _ = DeleteObject(HGDIOBJ(dib.0));
                    let _ = DeleteDC(mem);
                }
            }
        }
    }

    #[test]
    fn bar_state_and_elapsed() {
        assert_eq!(bar_state(JobStatus::Running, 0), BarState::Indeterminate);
        assert_eq!(bar_state(JobStatus::Running, 48), BarState::Determinate(48));
        assert_eq!(bar_state(JobStatus::Running, 250), BarState::Determinate(100));
        assert_eq!(bar_state(JobStatus::Done, 100), BarState::Finished);
        assert_eq!(bar_state(JobStatus::Cancelled, 30), BarState::Finished);
        assert_eq!(bar_state(JobStatus::Error, 0), BarState::Finished);
        assert_eq!(fmt_elapsed(0), "00:00");
        assert_eq!(fmt_elapsed(4), "00:04");
        assert_eq!(fmt_elapsed(754), "12:34");
        assert_eq!(fmt_elapsed(3723), "1:02:03");
    }
}
