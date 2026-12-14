//! v4.1 `FluentOSClockOverlay`: a precision Direct2D clock drawn exactly over
//! the native taskbar clock (`SystemTray.OmniButton` "Clock …" in the Win11
//! XAML tray; `TrayClockWClass` on older shells). Left click toggles the
//! calendar flyout (the `context-overlay` WebView in `OverlayMode::Calendar`),
//! middle click opens the Notification Center (tagged `Win+N`), right click a
//! small menu.
//!
//! * A layered `WS_CHILD` of `Shell_TrayWnd` on `fluent-taskbar`, `HWND_TOP`
//!   above the XAML bridge — only the clock's own rect is covered: the `^`
//!   chevron, IME, Wi-Fi / volume icons stay native and clickable.
//! * The clock rect comes from a UI Automation lookup on `fluent-clock-uia`
//!   (never on the taskbar thread: its input queue is linked with Explorer's),
//!   re-run only on start-up, `TaskbarCreated`, settings / display / work-area
//!   changes and `TrayNotifyWnd` moves — no polling.
//! * One one-shot `SetTimer` aligned to the next minute (or second) boundary
//!   + 20 ms; killed whenever the overlay is hidden.
//! * Hidden on fullscreen / auto-hidden taskbar / `customClock` off / edge-only
//!   entry / Companion mode / no valid clock rect (then the bar shows a `[📅]`
//!   chip instead).


use crate::win32::taskbar_bar::{self, Theme};
use crate::win32::taskbar_full::TaskbarEdge;
use crate::win32::util::{hwnd_from, hwnd_raw, WideString};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicIsize, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Mutex;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_ClassNamePropertyId};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, FindWindowW, GetParent, GetWindowLongPtrW, GetWindowRect, IsWindow, IsWindowVisible, KillTimer,
    LoadCursorW, RegisterClassExW, SetParent, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, UpdateLayeredWindow, GWL_EXSTYLE, GWL_STYLE, HWND_TOP, IDC_ARROW,
    MA_NOACTIVATE, MENU_ITEM_FLAGS, MF_CHECKED, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, ULW_ALPHA, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOPARENTNOTIFY, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const CLASS: &str = "FluentOSClockOverlay";
const TIMER_TICK: usize = 1;
/// Logical size bounds of a believable clock button.
const H_MIN_W: f64 = 44.0;
const H_MAX_W: f64 = 220.0;
const V_MIN_H: f64 = 32.0;
const V_MAX_H: f64 = 160.0;
/// Coalesce a burst of tray moves into one UIA lookup.
const LOOKUP_SETTLE_MS: u64 = 150;

// ───────────────────────────── pure helpers ─────────────────────────────

/// Pure: the overlay rect for a UIA `clock` rect, or `None` when it is not a
/// believable clock inside the tray (`notify`) — then nothing is covered.
/// Horizontal taskbars: 44..220 logical wide and inside the tray horizontally;
/// vertical: 32..160 logical tall and inside it vertically. The cross axis is
/// clipped to the tray.
pub fn validate_clock_rect(clock: RECT, notify: RECT, edge: TaskbarEdge, scale: f64) -> Option<RECT> {
    let s = scale.max(0.5);
    let (w, h) = (clock.right - clock.left, clock.bottom - clock.top);
    if w <= 0 || h <= 0 {
        return None;
    }
    let (w_l, h_l) = (f64::from(w) / s, f64::from(h) / s);
    let ok = if edge.is_vertical() {
        (V_MIN_H..=V_MAX_H).contains(&h_l) && clock.top >= notify.top && clock.bottom <= notify.bottom && clock.left < notify.right && clock.right > notify.left
    } else {
        (H_MIN_W..=H_MAX_W).contains(&w_l) && clock.left >= notify.left && clock.right <= notify.right && clock.top < notify.bottom && clock.bottom > notify.top
    };
    if !ok {
        return None;
    }
    Some(if edge.is_vertical() {
        RECT { left: clock.left.max(notify.left), right: clock.right.min(notify.right), ..clock }
    } else {
        RECT { top: clock.top.max(notify.top), bottom: clock.bottom.min(notify.bottom), ..clock }
    })
}

/// Pure: ms until the next minute (or second) boundary + 20 ms, from any
/// millisecond clock whose minutes / seconds align with wall time (`now_ms`
/// may be the ms within the current minute, day or epoch).
pub fn next_tick_ms(now_ms: u64, show_seconds: bool) -> u32 {
    let period = if show_seconds { 1_000 } else { 60_000 };
    (period - now_ms % period + 20) as u32
}

/// Pure: the two text lines. Horizontal: `HH:MM(:SS)` over `YYYY/M/D`;
/// vertical (narrow): `HH:MM` over `M/D`.
#[allow(clippy::too_many_arguments)]
pub fn clock_lines(y: u16, mo: u16, d: u16, h: u16, mi: u16, s: u16, vertical: bool, seconds: bool) -> (String, String) {
    if vertical {
        (format!("{h:02}:{mi:02}"), format!("{mo}/{d}"))
    } else if seconds {
        (format!("{h:02}:{mi:02}:{s:02}"), format!("{y}/{mo}/{d}"))
    } else {
        (format!("{h:02}:{mi:02}"), format!("{y}/{mo}/{d}"))
    }
}

/// Pure: does the clock touch the taskbar's desktop-facing edge (where the
/// native 1 px hairline runs, which the overlay then redraws)?
pub fn touches_inner_edge(clock: RECT, tray: RECT, edge: TaskbarEdge) -> bool {
    match edge {
        TaskbarEdge::Bottom => clock.top <= tray.top + 1,
        TaskbarEdge::Top => clock.bottom >= tray.bottom - 1,
        TaskbarEdge::Left => clock.right >= tray.right - 1,
        TaskbarEdge::Right => clock.left <= tray.left + 1,
    }
}

/// Pure: does a UIA name carry a clock time (`8:04 PM`, `20:04`, `下午 8:04`)?
fn has_time(name: &str) -> bool {
    let c: Vec<char> = name.chars().filter(|ch| !matches!(ch, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}')).collect();
    c.windows(3).any(|w| w[0].is_ascii_digit() && matches!(w[1], ':' | '：') && w[2].is_ascii_digit())
}

/// Pure: the clock among the tray's UIA buttons `(class, name, rect)` — a
/// time in its name; `SystemTray.OmniButton` preferred.
pub fn pick_clock(candidates: &[(String, String, RECT)]) -> Option<RECT> {
    let timed = || candidates.iter().filter(|(_, n, r)| has_time(n) && r.right > r.left && r.bottom > r.top);
    timed().find(|(c, _, _)| c == "SystemTray.OmniButton").or_else(|| timed().next()).map(|(_, _, r)| *r)
}

// ───────────────────────────── shared state ─────────────────────────────

/// UIA lookup result: 0 = pending, 1 = found, 2 = not found.
static LOOKUP: AtomicU8 = AtomicU8::new(0);
static FOUND: Mutex<Option<RECT>> = Mutex::new(None);
static WORKER: Mutex<Option<Sender<()>>> = Mutex::new(None);
static CLOCK: AtomicIsize = AtomicIsize::new(0);
/// The bar should show its `[📅]` chip (custom clock wanted, no clock rect).
static CHIP: AtomicU8 = AtomicU8::new(0);

/// Inputs from `taskbar_bar::place` (fluent-taskbar).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockCtx {
    /// Bar visible, FullReplace, `customClock` on (fullscreen / auto-hide / edge-only already folded in).
    pub wanted: bool,
    pub tray: RECT,
    pub notify: Option<RECT>,
    pub scale: f64,
    pub edge: TaskbarEdge,
    pub show_seconds: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    rect: RECT,
    tray: RECT,
    scale: f64,
    edge: TaskbarEdge,
    seconds: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Key {
    lines: (String, String),
    w: i32,
    h: i32,
    scale_milli: i32,
    theme: Theme,
    hover: bool,
    pressed: bool,
    hairline: bool,
    vertical: bool,
    edge: TaskbarEdge,
}

thread_local! {
    static PLACED: Cell<Option<Placed>> = const { Cell::new(None) };
    static HOVER: Cell<bool> = const { Cell::new(false) };
    static PRESSED: Cell<bool> = const { Cell::new(false) };
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static LAST: RefCell<Option<Key>> = const { RefCell::new(None) };
    static RENDERER: RefCell<Option<ClockRenderer>> = const { RefCell::new(None) };
    static LAST_CTX: Cell<Option<ClockCtx>> = const { Cell::new(None) };
}

fn clock_hwnd() -> Option<HWND> {
    let h = CLOCK.load(Ordering::Acquire);
    (h != 0).then(|| hwnd_from(h))
}

/// The bar shows its `[📅]` chip (any thread).
pub fn chip_wanted() -> bool {
    CHIP.load(Ordering::Acquire) != 0
}

/// The overlay is over the native clock right now (fluent-taskbar).
pub fn is_shown() -> bool {
    PLACED.with(|p| p.get()).is_some()
}

/// Screen rect of the visible clock overlay (the calendar's anchor), if any.
pub fn shown_rect() -> Option<RECT> {
    PLACED.with(|p| p.get()).map(|p| p.rect)
}

// ───────────────────────────── UIA worker ─────────────────────────────

/// Any thread: (re-)locate the native clock on `fluent-clock-uia`.
pub fn request_lookup() {
    if let Some(tx) = crate::state::lock(&WORKER).as_ref() {
        let _ = tx.send(());
    }
}

fn spawn_worker() {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    *crate::state::lock(&WORKER) = Some(tx);
    let started = std::thread::Builder::new().name("fluent-clock-uia".into()).spawn(move || worker(rx));
    if let Err(e) = started {
        crate::state::lock(&WORKER).take();
        LOOKUP.store(2, Ordering::Release);
        tracing::info!("clock lookup thread failed to start ({e}); the bar's calendar chip is used instead");
    }
}

fn worker(rx: Receiver<()>) {
    let _com = crate::win32::raii::ComApartment::init(COINIT_MULTITHREADED).map_err(|e| tracing::debug!("clock lookup: CoInitializeEx failed: {e}")).ok();
    // SAFETY: in-proc COM object on this MTA thread.
    let uia: Option<IUIAutomation> = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.map_err(|e| tracing::debug!("clock lookup: CUIAutomation unavailable: {e}")).ok();
    // Blocks until a request (or shutdown drops the sender): no polling.
    while rx.recv().is_ok() {
        std::thread::sleep(std::time::Duration::from_millis(LOOKUP_SETTLE_MS));
        while rx.try_recv().is_ok() {}
        let found = find_clock(uia.as_ref());
        let changed = {
            let mut g = crate::state::lock(&FOUND);
            let changed = *g != found || LOOKUP.load(Ordering::Acquire) == 0;
            *g = found;
            changed
        };
        LOOKUP.store(if found.is_some() { 1 } else { 2 }, Ordering::Release);
        if changed {
            match found {
                Some(r) => tracing::info!("native clock located at ({}, {}) {}x{} px", r.left, r.top, r.right - r.left, r.bottom - r.top),
                None => tracing::info!("native clock not found; the taskbar shows a calendar chip instead"),
            }
            taskbar_bar::request_place();
        }
    }
}

/// `TrayClockWClass` (classic tray), else the XAML tray's clock button via UIA.
fn find_clock(uia: Option<&IUIAutomation>) -> Option<RECT> {
    // SAFETY: read-only window queries + cross-process UIA reads on this worker.
    unsafe {
        let tray = FindWindowW(WideString::new("Shell_TrayWnd").pcwstr(), PCWSTR::null()).ok()?;
        if let Ok(notify) = FindWindowExW(Some(tray), None, WideString::new("TrayNotifyWnd").pcwstr(), PCWSTR::null()) {
            if let Ok(c) = FindWindowExW(Some(notify), None, WideString::new("TrayClockWClass").pcwstr(), PCWSTR::null()) {
                let mut r = RECT::default();
                if IsWindowVisible(c).as_bool() && GetWindowRect(c, &mut r).is_ok() && r.right > r.left {
                    return Some(r);
                }
            }
        }
        let uia = uia?;
        let root = uia.ElementFromHandle(tray).ok()?;
        let by_id = uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from("SystemTrayIcon")).ok()?;
        let by_class = uia.CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from("SystemTray.OmniButton")).ok()?;
        let cond = uia.CreateOrCondition(&by_id, &by_class).ok()?;
        let all = root.FindAll(TreeScope_Descendants, &cond).ok()?;
        let n = all.Length().unwrap_or(0);
        let mut cands = Vec::new();
        for i in 0..n {
            let Ok(e) = all.GetElement(i) else { continue };
            let class = e.CurrentClassName().map(|b| b.to_string()).unwrap_or_default();
            let name = e.CurrentName().map(|b| b.to_string()).unwrap_or_default();
            if let Ok(r) = e.CurrentBoundingRectangle() {
                cands.push((class, name, r));
            }
        }
        pick_clock(&cands)
    }
}

// ───────────────────────────── window (fluent-taskbar) ─────────────────────────────

/// `fluent-taskbar` start-up: register, create + embed the (hidden) overlay,
/// start the lookup worker.
pub fn create() {
    // SAFETY: class registration on the calling thread.
    unsafe {
        if let Ok(hinst) = GetModuleHandleW(None) {
            let name = WideString::new(CLASS);
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(clock_proc),
                hInstance: hinst.into(),
                lpszClassName: name.pcwstr(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
    }
    create_window();
    spawn_worker();
    request_lookup();
}

fn create_window() {
    // SAFETY: window creation + embedding on the owning (pumping) thread.
    unsafe {
        let Ok(h) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
            WideString::new(CLASS).pcwstr(),
            WideString::new("FluentOS Clock").pcwstr(),
            WS_POPUP | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            None,
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        ) else {
            tracing::info!("clock overlay creation failed; the native clock stays");
            return;
        };
        let Ok(tray) = FindWindowW(WideString::new("Shell_TrayWnd").pcwstr(), PCWSTR::null()) else {
            let _ = DestroyWindow(h);
            return;
        };
        let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
        SetWindowLongPtrW(h, GWL_STYLE, ((style & !WS_POPUP.0) | WS_CHILD.0 | WS_CLIPSIBLINGS.0) as isize);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(h, GWL_EXSTYLE, (ex & !WS_EX_TOPMOST.0) as isize);
        let _ = SetParent(h, Some(tray));
        if GetParent(h).ok() != Some(tray) {
            // Never a floating clock: without the taskbar as parent there is none.
            let _ = DestroyWindow(h);
            tracing::info!("clock overlay could not be embedded in Shell_TrayWnd; the native clock stays");
            return;
        }
        let _ = SetWindowPos(h, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        CLOCK.store(hwnd_raw(h), Ordering::Release);
        tracing::info!("FluentOSClockOverlay embedded in Shell_TrayWnd (layered child, hidden until the clock is located)");
    }
}

/// `fluent-taskbar` teardown: hide → un-parent → destroy; stop the worker.
pub fn destroy() {
    destroy_window();
    crate::state::lock(&WORKER).take();
    RENDERER.with(|r| r.borrow_mut().take());
}

fn destroy_window() {
    let raw = CLOCK.swap(0, Ordering::AcqRel);
    if raw != 0 {
        let h = hwnd_from(raw);
        // SAFETY: our own window, on its owning thread.
        unsafe {
            let _ = KillTimer(Some(h), TIMER_TICK);
            if IsWindow(Some(h)).as_bool() {
                let _ = ShowWindow(h, SW_HIDE);
                let _ = SetParent(h, None);
                let _ = DestroyWindow(h);
            }
        }
    }
    PLACED.with(|p| p.set(None));
    LAST.with(|l| *l.borrow_mut() = None);
    HOVER.with(|h| h.set(false));
    PRESSED.with(|p| p.set(false));
    TRACKING.with(|t| t.set(false));
}

/// `TaskbarCreated`: a new `Shell_TrayWnd` — re-embed and re-locate.
pub fn on_taskbar_created() {
    // SAFETY: read-only queries.
    let intact = clock_hwnd().is_some_and(|h| unsafe {
        IsWindow(Some(h)).as_bool() && FindWindowW(WideString::new("Shell_TrayWnd").pcwstr(), PCWSTR::null()).ok().is_some_and(|t| GetParent(h).ok() == Some(t))
    });
    if !intact {
        destroy_window();
        create_window();
    }
    LOOKUP.store(0, Ordering::Release);
    request_lookup();
}

/// Theme / time changed (fluent-taskbar): repaint now, re-arm the tick.
pub fn refresh() {
    if let (Some(h), Some(p)) = (clock_hwnd(), PLACED.with(|p| p.get())) {
        LAST.with(|l| *l.borrow_mut() = None);
        paint(h, &p);
        arm(h, p.seconds);
    }
}

/// `taskbar_bar::place` (fluent-taskbar): show / move / hide the overlay and
/// decide whether the bar needs its `[📅]` chip.
pub fn sync(ctx: ClockCtx) {
    LAST_CTX.with(|c| c.set(Some(ctx)));
    let found = *crate::state::lock(&FOUND);
    let lookup = LOOKUP.load(Ordering::Acquire);
    let rect = if ctx.wanted { found.zip(ctx.notify).and_then(|(c, n)| validate_clock_rect(c, n, ctx.edge, ctx.scale)) } else { None };
    // Chip only once a lookup has finished (no flash at start-up).
    let chip = ctx.wanted && lookup != 0 && (rect.is_none() || clock_hwnd().is_none());
    if CHIP.swap(u8::from(chip), Ordering::AcqRel) != u8::from(chip) {
        tracing::info!("taskbar calendar chip {}", if chip { "shown (no usable native clock rect)" } else { "hidden" });
        taskbar_bar::request_place();
    }
    let Some(h) = clock_hwnd() else { return };
    match rect {
        None => hide(h),
        Some(rect) => {
            let seconds = ctx.show_seconds && !ctx.edge.is_vertical();
            let p = Placed { rect, tray: ctx.tray, scale: ctx.scale, edge: ctx.edge, seconds };
            let prev = PLACED.with(|c| c.replace(Some(p)));
            if prev != Some(p) {
                let (x, y) = taskbar_bar::to_parent_client(rect, ctx.tray);
                paint(h, &p);
                // SAFETY: our own child window, on its owning thread.
                unsafe {
                    let _ = SetWindowPos(h, Some(HWND_TOP), x, y, rect.right - rect.left, rect.bottom - rect.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
                arm(h, seconds);
                if prev.is_none() {
                    tracing::info!(
                        "clock overlay shown over the native clock at ({}, {}) {}x{} px ({:?} taskbar{})",
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        ctx.edge,
                        if seconds { ", seconds" } else { "" }
                    );
                }
            } else {
                // Same place: keep it above the XAML bridge (foreground re-asserts),
                // catch up a time jump (unlock / resume) and re-align the tick.
                // SAFETY: z-order only, our own window.
                unsafe {
                    let _ = SetWindowPos(h, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
                paint(h, &p);
                arm(h, seconds);
            }
        }
    }
}

fn hide(h: HWND) {
    if PLACED.with(|p| p.replace(None)).is_some() {
        // SAFETY: our own window, on its owning thread.
        unsafe {
            let _ = KillTimer(Some(h), TIMER_TICK);
            let _ = ShowWindow(h, SW_HIDE);
        }
        LAST.with(|l| *l.borrow_mut() = None);
        HOVER.with(|v| v.set(false));
        PRESSED.with(|v| v.set(false));
        tracing::info!("clock overlay hidden (native clock visible)");
    }
}

fn now() -> windows::Win32::Foundation::SYSTEMTIME {
    // SAFETY: plain out-value query.
    unsafe { GetLocalTime() }
}

/// One-shot tick at the next boundary (re-armed on every WM_TIMER).
fn arm(h: HWND, seconds: bool) {
    let st = now();
    let ms = u64::from(st.wSecond) * 1000 + u64::from(st.wMilliseconds);
    // SAFETY: a timer on our own window (replaces any pending one with the same id).
    unsafe {
        SetTimer(Some(h), TIMER_TICK, next_tick_ms(ms, seconds), None);
    }
}

fn repaint() {
    if let (Some(h), Some(p)) = (clock_hwnd(), PLACED.with(|p| p.get())) {
        paint(h, &p);
    }
}

// ───────────────────────────── rendering ─────────────────────────────

struct ClockRenderer {
    rt: ID2D1DCRenderTarget,
    _factory: ID2D1Factory,
    time: IDWriteTextFormat,
    date: IDWriteTextFormat,
    time_small: IDWriteTextFormat,
}

fn format(dw: &IDWriteFactory, family: &str, size: f32, weight: DWRITE_FONT_WEIGHT) -> windows::core::Result<IDWriteTextFormat> {
    // SAFETY: DirectWrite factory calls.
    unsafe {
        let f = dw.CreateTextFormat(WideString::new(family).pcwstr(), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, WideString::new("").pcwstr())?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        Ok(f)
    }
}

impl ClockRenderer {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: COM factory creation on the owning thread.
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
            let family = taskbar_bar::font_family(&dw);
            Ok(Self {
                time: format(&dw, family, 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                date: format(&dw, family, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                time_small: format(&dw, family, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                rt,
                _factory: factory,
            })
        }
    }

    fn draw(&self, dc: windows::Win32::Graphics::Gdi::HDC, k: &Key) -> windows::core::Result<()> {
        use taskbar_bar::{color, rrect};
        let scale = f64::from(k.scale_milli) / 1000.0;
        let (w_l, h_l) = (f64::from(k.w) / scale, f64::from(k.h) / scale);
        let light = k.theme.light;
        let rt: ID2D1RenderTarget = windows::core::Interface::cast(&self.rt)?;
        // SAFETY: render-target calls between BeginDraw / EndDraw on the owning thread.
        unsafe {
            self.rt.BindDC(dc, &RECT { left: 0, top: 0, right: k.w, bottom: k.h })?;
            rt.SetDpi(96.0 * scale as f32, 96.0 * scale as f32);
            rt.BeginDraw();
            // Opaque: the native clock underneath never ghosts through.
            rt.Clear(Some(&if light { color(0xF3, 0xF3, 0xF3, 1.0) } else { color(0x20, 0x20, 0x20, 1.0) }));
            if k.hairline {
                let b = rt.CreateSolidColorBrush(&if light { color(0, 0, 0, 0.08) } else { color(255, 255, 255, 0.08) }, None)?;
                let (x, y, w, h) = taskbar_bar::hairline_rect(k.edge, w_l, h_l, 1.0 / scale);
                rt.FillRectangle(&D2D_RECT_F { left: x as f32, top: y as f32, right: (x + w) as f32, bottom: (y + h) as f32 }, &b);
            }
            if k.hover || k.pressed {
                let fill = match (light, k.pressed) {
                    (true, false) => color(0, 0, 0, 0.06),
                    (true, true) => color(0, 0, 0, 0.10),
                    (false, false) => color(255, 255, 255, 0.08),
                    (false, true) => color(255, 255, 255, 0.05),
                };
                let b = rt.CreateSolidColorBrush(&fill, None)?;
                let inset = if k.vertical { 3.0 } else { 2.0 };
                rt.FillRoundedRectangle(&rrect(inset, 3.0, (w_l - 2.0 * inset).max(1.0), (h_l - 6.0).max(1.0), 5.0), &b);
            }
            let text = if light { color(0x1F, 0x29, 0x37, 1.0) } else { color(0xF3, 0xF4, 0xF6, 1.0) };
            let b_text = rt.CreateSolidColorBrush(&text, None)?;
            let line = 16.0f64.min(h_l / 2.0);
            let mid = h_l / 2.0;
            let top = D2D_RECT_F { left: 0.0, top: (mid - line) as f32, right: w_l as f32, bottom: mid as f32 };
            let bottom = D2D_RECT_F { left: 0.0, top: mid as f32, right: w_l as f32, bottom: (mid + line) as f32 };
            let tf = if k.lines.0.len() > 5 && w_l < 64.0 { &self.time_small } else { &self.time };
            let t: Vec<u16> = k.lines.0.encode_utf16().collect();
            let d: Vec<u16> = k.lines.1.encode_utf16().collect();
            rt.DrawText(&t, tf, &top, &b_text, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            rt.DrawText(&d, &self.date, &bottom, &b_text, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            rt.EndDraw(None, None)
        }
    }
}

fn key_for(p: &Placed) -> Key {
    let st = now();
    let vertical = p.edge.is_vertical();
    Key {
        lines: clock_lines(st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, vertical, p.seconds),
        w: p.rect.right - p.rect.left,
        h: p.rect.bottom - p.rect.top,
        scale_milli: (p.scale * 1000.0).round() as i32,
        theme: taskbar_bar::theme(),
        hover: HOVER.with(|h| h.get()),
        pressed: PRESSED.with(|h| h.get()),
        hairline: touches_inner_edge(p.rect, p.tray, p.edge),
        vertical,
        edge: p.edge,
    }
}

fn paint(hwnd: HWND, p: &Placed) {
    let k = key_for(p);
    if LAST.with(|l| l.borrow().as_ref() == Some(&k)) {
        return;
    }
    let (w, h) = (k.w.max(1), k.h.max(1));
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
                        *r = ClockRenderer::new().map_err(|e| tracing::debug!("clock overlay: Direct2D init failed: {e}")).ok();
                    }
                    match r.as_ref().map(|rd| rd.draw(mem, &k)) {
                        Some(Ok(())) => true,
                        Some(Err(e)) => {
                            tracing::debug!("clock overlay draw failed ({e}); recreating the render target");
                            *r = None;
                            false
                        }
                        None => false,
                    }
                });
                if drawn {
                    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                    let size = SIZE { cx: w, cy: h };
                    let src = POINT::default();
                    // Embedded child: pixels + size only (SetWindowPos owns the position).
                    if let Err(e) = UpdateLayeredWindow(hwnd, Some(screen), None, Some(&size), Some(mem), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA) {
                        tracing::debug!("clock overlay UpdateLayeredWindow failed: {e}");
                    } else {
                        LAST.with(|l| *l.borrow_mut() = Some(k));
                    }
                }
                SelectObject(mem, old);
                let _ = DeleteObject(HGDIOBJ(dib.0));
            }
            Err(e) => tracing::debug!("clock overlay CreateDIBSection failed: {e}"),
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
}

// ───────────────────────────── input ─────────────────────────────

const MENU_NOTIFY: usize = 1;
const MENU_SECONDS: usize = 2;
const MENU_DATETIME: usize = 3;
const MENU_NATIVE: usize = 4;

fn menu(h: HWND) {
    if PLACED.with(|p| p.get()).is_none() {
        return;
    }
    let seconds = LAST_CTX.with(|c| c.get()).is_some_and(|c| c.show_seconds);
    let items = [
        (MENU_NOTIFY, crate::tr!("打开通知中心 (Win+N)", "Open Notification Center (Win+N)"), MENU_ITEM_FLAGS(0)),
        (MENU_SECONDS, crate::tr!("显示秒数", "Show seconds"), if seconds { MF_CHECKED } else { MENU_ITEM_FLAGS(0) }),
        (MENU_DATETIME, crate::tr!("调整日期和时间", "Adjust date and time"), MENU_ITEM_FLAGS(0)),
        (0, String::new(), MENU_ITEM_FLAGS(0)),
        (MENU_NATIVE, crate::tr!("恢复原生时钟", "Restore the native clock"), MENU_ITEM_FLAGS(0)),
    ];
    match taskbar_bar::popup_menu(h, &items) {
        MENU_NOTIFY => crate::win32::context_overlay::open_notification_center(),
        MENU_SECONDS => {
            tracing::info!("clock seconds -> {} (clock menu)", !seconds);
            taskbar_bar::persist(move |c| c.taskbar_bar.clock_show_seconds = !seconds);
        }
        MENU_DATETIME => {
            if let Some(s) = crate::state::get() {
                s.sta.post(Box::new(|| {
                    if !crate::win32::shell_ops::shell_open("ms-settings:dateandtime", None, None, false) {
                        tracing::info!("clock: could not open the date & time settings");
                    }
                }));
            }
        }
        MENU_NATIVE => {
            tracing::info!("custom clock -> off (clock menu: restore the native clock)");
            taskbar_bar::persist(|c| c.taskbar_bar.custom_clock = false);
        }
        _ => {}
    }
}

unsafe extern "system" fn clock_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            if !TRACKING.with(|t| t.replace(true)) {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                // SAFETY: leave tracking for our own window.
                let _ = unsafe { TrackMouseEvent(&mut tme) };
            }
            if !HOVER.with(|h| h.replace(true)) {
                repaint();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            TRACKING.with(|t| t.set(false));
            HOVER.with(|h| h.set(false));
            PRESSED.with(|p| p.set(false));
            repaint();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            PRESSED.with(|p| p.set(true));
            repaint();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if PRESSED.with(|p| p.replace(false)) {
                repaint();
                if let Some(p) = PLACED.with(|p| p.get()) {
                    crate::win32::context_overlay::toggle_calendar(p.rect, p.edge);
                }
            }
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            crate::win32::context_overlay::open_notification_center();
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            menu(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_TICK => {
            repaint();
            if let Some(p) = PLACED.with(|p| p.get()) {
                arm(hwnd, p.seconds);
            } else {
                // SAFETY: our own timer.
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_TICK) };
            }
            LRESULT(0)
        }
        // SAFETY: default processing.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(l: i32, t: i32, rr: i32, b: i32) -> RECT {
        RECT { left: l, top: t, right: rr, bottom: b }
    }

    #[test]
    fn validate_clock_rect_horizontal_and_vertical() {
        // Bottom taskbar, 100 %: a 76×44 clock inside the tray.
        let notify = r(3000, 1392, 3440, 1440);
        assert_eq!(validate_clock_rect(r(3320, 1394, 3396, 1438), notify, TaskbarEdge::Bottom, 1.0), Some(r(3320, 1394, 3396, 1438)));
        // Too narrow (an icon), too wide (the whole tray), or outside the tray (^ chevron side).
        assert_eq!(validate_clock_rect(r(3320, 1394, 3352, 1438), notify, TaskbarEdge::Bottom, 1.0), None);
        assert_eq!(validate_clock_rect(r(3000, 1392, 3440, 1440), notify, TaskbarEdge::Bottom, 1.0), None);
        assert_eq!(validate_clock_rect(r(2960, 1394, 3036, 1438), notify, TaskbarEdge::Bottom, 1.0), None);
        // 150 %: 114 px = 76 logical is fine; the cross axis is clipped to the tray.
        let n15 = r(4000, 2088, 5120, 2160);
        assert_eq!(validate_clock_rect(r(4900, 2080, 5014, 2160), n15, TaskbarEdge::Bottom, 1.5), Some(r(4900, 2088, 5014, 2160)));
        assert_eq!(validate_clock_rect(r(4900, 2088, 4950, 2160), n15, TaskbarEdge::Bottom, 1.5), None, "50 px = 33 logical");
        // Right taskbar (the live 26300 layout): 48×36 clock in a 48×232 tray.
        let vn = r(3392, 1208, 3440, 1440);
        assert_eq!(validate_clock_rect(r(3392, 1388, 3440, 1424), vn, TaskbarEdge::Right, 1.0), Some(r(3392, 1388, 3440, 1424)));
        // Vertical: the volume icon (24 tall) or a rect spilling above the tray is rejected.
        assert_eq!(validate_clock_rect(r(3392, 1356, 3440, 1380), vn, TaskbarEdge::Right, 1.0), None);
        assert_eq!(validate_clock_rect(r(3392, 1190, 3440, 1230), vn, TaskbarEdge::Right, 1.0), None);
        // Left taskbar at 150 %: 54 px = 36 logical.
        assert!(validate_clock_rect(r(0, 2000, 72, 2054), r(0, 1700, 72, 2160), TaskbarEdge::Left, 1.5).is_some());
        assert_eq!(validate_clock_rect(r(10, 10, 10, 50), vn, TaskbarEdge::Top, 1.0), None, "empty");
    }

    #[test]
    fn next_tick_lands_just_after_the_boundary() {
        assert_eq!(next_tick_ms(0, false), 60_020);
        assert_eq!(next_tick_ms(59_999, false), 21);
        assert_eq!(next_tick_ms(31_250, false), 28_770);
        assert_eq!(next_tick_ms(31_250, true), 770);
        assert_eq!(next_tick_ms(999, true), 21);
        // Epoch milliseconds work too (minutes align with wall time).
        assert_eq!(next_tick_ms(1_797_076_800_000 + 12_345, false), 60_000 - 12_345 + 20);
    }

    #[test]
    fn clock_text_layouts() {
        assert_eq!(clock_lines(2026, 12, 12, 20, 4, 7, false, false), ("20:04".into(), "2026/12/12".into()));
        assert_eq!(clock_lines(2026, 1, 5, 9, 30, 7, false, true), ("09:30:07".into(), "2026/1/5".into()));
        assert_eq!(clock_lines(2026, 1, 5, 9, 30, 7, true, true), ("09:30".into(), "1/5".into()), "vertical never shows seconds");
    }

    #[test]
    fn hairline_only_where_the_clock_meets_the_inner_edge() {
        let tray = r(3392, 0, 3440, 1440);
        assert!(touches_inner_edge(r(3392, 1388, 3440, 1424), tray, TaskbarEdge::Right));
        assert!(!touches_inner_edge(r(3396, 1388, 3440, 1424), tray, TaskbarEdge::Right));
        let tray = r(0, 1392, 3440, 1440);
        assert!(touches_inner_edge(r(3320, 1392, 3396, 1440), tray, TaskbarEdge::Bottom));
        assert!(!touches_inner_edge(r(3320, 1396, 3396, 1436), tray, TaskbarEdge::Bottom));
        assert!(touches_inner_edge(r(3320, 0, 3396, 48), r(0, 0, 3440, 48), TaskbarEdge::Top));
        assert!(touches_inner_edge(r(0, 1388, 48, 1424), r(0, 0, 48, 1440), TaskbarEdge::Left));
    }

    #[test]
    fn picks_the_clock_from_the_live_tray_buttons() {
        let s = |c: &str, n: &str, rc: RECT| (c.to_string(), n.to_string(), rc);
        // Names as read from Win11 26300 (LRM marks included).
        let live = vec![
            s("SystemTray.NormalButton", "Show Hidden Icons", r(3392, 1208, 3440, 1236)),
            s("SystemTray.NormalButton", "Tray Input Indicator Chinese (Simplified, China)", r(3392, 1296, 3440, 1324)),
            s("SystemTray.AccentButton", "Network 网络 7 Internet access", r(3392, 1328, 3440, 1352)),
            s("SystemTray.OmniButtonRight", "Volume 扬声器 (Xiaomi Desktop Speaker-5242)", r(3392, 1356, 3440, 1380)),
            s("SystemTray.OmniButton", "Clock 8:04 PM \u{200E}12/\u{200E}12/\u{200E}2026", r(3392, 1388, 3440, 1424)),
            s("SystemTray.ShowDesktopButton", "Show Desktop", r(3392, 1428, 3440, 1440)),
        ];
        assert_eq!(pick_clock(&live), Some(r(3392, 1388, 3440, 1424)));
        // zh-CN name; another class still works; nothing timed → None.
        assert_eq!(pick_clock(&[s("Other", "时钟 下午 8：04 2026/12/12", r(1, 2, 80, 40))]), Some(r(1, 2, 80, 40)));
        assert_eq!(pick_clock(&live[..4]), None);
        assert_eq!(pick_clock(&[s("SystemTray.OmniButton", "Clock 8:04", r(5, 5, 5, 9))]), None, "empty rect");
    }
}
