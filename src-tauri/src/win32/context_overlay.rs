//! `context-overlay`: the on-demand, topmost Smart Capsule menu with one
//! native Win11 acrylic `overlay-backdrop`.
//!
//! Flow: a scoped right-click from `mouse_hook` is resolved on the `fluent-ctx`
//! STA into a [`ContextPayload`], which is emitted to the hidden overlay. React
//! renders and reports its height (`context_overlay_ready`); only then is the
//! window clamped inside the cursor's monitor work area (mixed DPI, negative
//! coordinates), shown, focused and backed by the acrylic HWND — no flicker,
//! no clipping. A 300 ms fallback presents with an estimated height.
//!
//! Dismissal (`SW_HIDE` for both windows + WebView2 memory target LOW): blur,
//! `Esc`, outside click (hook), any executed action, a fullscreen app.
//! Actions always operate on the *stored* payload (the WebView never sends
//! paths back); deletes go to the Recycle Bin only. File jobs (Smart Extract,
//! Compress, image convert / resize) run on the blocking pool (`jobs`).

use crate::context_actions::{self, ActionTarget, CustomActionView};
use crate::drawer_config::{ContextMenuConfig, ResourceKind};
use crate::win32::archive::{self, ArchiveSummary};
use crate::win32::archivers::{self, Archiver};
use crate::win32::clipboard;
use crate::win32::image_tools::{self, OutFormat, ResizeMode};
use crate::win32::icons::{self, IconRequest};
use crate::win32::{jobs, new_file};
use crate::win32::{acrylic, shell_ops, webview_util};
use crate::win32::explorer_ctx::{self, ContextTarget, EditorInfo, FileKind};
use crate::win32::monitor::{self, MonitorInfo};
use crate::win32::mouse_hook::{self, RClickTarget};
use crate::win32::taskbar_full::TaskbarEdge;
use crate::win32::util::{hwnd_from, hwnd_raw, WideString};
use serde::{Deserialize, Serialize};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MonitorFromRect, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT,
    VK_F2,
};
use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_UPDATEDIR, SHCNF_PATHW};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetWindowLongPtrW, SetCursorPos, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, GA_ROOT, GWL_EXSTYLE,
    HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOW, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST,
};

pub const OVERLAY_LABEL: &str = "context-overlay";
pub const EVT_OPEN: &str = "context-overlay-open";
pub const EVT_CLOSED: &str = "context-overlay-closed";
pub const EVT_THUMB: &str = "context-overlay-thumb";
pub const CAPSULE_WIDTH: f64 = 304.0;
/// v4.1: the calendar flyout (same WebView, `OverlayMode::Calendar`).
pub const EVT_CALENDAR_OPEN: &str = "calendar-flyout-open";
pub const CALENDAR_WIDTH: f64 = 356.0;
/// v4.2-Step 1: the batch-rename dialog (same WebView, centered on the monitor).
pub const EVT_RENAME_OPEN: &str = "batch-rename-open";
/// v4.2-Step 2: Spacebar QuickLook (opened / stepped in place).
pub const EVT_QUICKLOOK_OPEN: &str = "quicklook-open";
pub const EVT_QUICKLOOK_UPDATE: &str = "quicklook-update";
pub const RENAME_WIDTH: f64 = 520.0;
const RENAME_EST_HEIGHT: f64 = 560.0;
const CAL_EST_HEIGHT: f64 = 560.0;
/// Logical gap between the taskbar side of the work area and the flyout.
const CAL_GAP: f64 = 8.0;
/// The click that just closed the calendar (blur / outside press) does not re-open it.
const CAL_RETOGGLE_GUARD: Duration = Duration::from_millis(250);
static CAL_CLOSED_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
const EST_HEIGHT: f64 = 420.0;
const MIN_HEIGHT: f64 = 80.0;
const MAX_HEIGHT: f64 = 720.0;
/// Logical gap between the cursor hotspot and the menu corner.
const CURSOR_GAP: f64 = 2.0;
const PRESENT_FALLBACK: Duration = Duration::from_millis(300);
static APP: OnceLock<AppHandle> = OnceLock::new();
static OVERLAY: AtomicIsize = AtomicIsize::new(0);
static BACKDROP: AtomicIsize = AtomicIsize::new(0);
static TOKEN: AtomicU64 = AtomicU64::new(0);
static OPEN: AtomicBool = AtomicBool::new(false);
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// v4.1: what the overlay WebView currently hosts (mutually exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayMode {
    /// The right-click Smart Capsule (v4.0 behaviour, unchanged).
    Capsule,
    /// The taskbar clock's calendar flyout.
    Calendar,
    /// v4.2-Step 1: batch rename of the capsule's selection.
    BatchRename,
    /// v4.2-Step 2: Spacebar QuickLook preview of the Explorer / desktop selection.
    QuickLook,
}

impl OverlayMode {
    /// Dialogs the user can drag by their header.
    pub fn draggable(self) -> bool {
        matches!(self, OverlayMode::BatchRename | OverlayMode::QuickLook)
    }
}

/// v4.2-Step 2: the open QuickLook's folder walk (paths stay Rust-side; the
/// WebView only says "step ±1").
#[derive(Debug, Clone)]
struct QuickLookState {
    siblings: std::sync::Arc<Vec<String>>,
    index: usize,
    payload: crate::quicklook::QuickLookPayload,
}

#[derive(Debug, Clone)]
struct Session {
    token: u64,
    mode: OverlayMode,
    /// Physical cursor position the menu is anchored to.
    anchor: (i32, i32),
    /// Calendar: the clicked clock / chip (screen px) and the taskbar edge.
    cal: Option<(RECT, TaskbarEdge)>,
    /// Clicked window (Explorer / desktop) for Rename (F2) and the native fallback.
    hit: isize,
    /// Capsule only.
    payload: Option<ContextPayload>,
    /// BatchRename only: the selection (Rust-side; the WebView sends rules, never paths).
    rename: Option<std::sync::Arc<Vec<crate::batch_rename::RenameItem>>>,
    /// BatchRename: where the user dragged the dialog (physical top-left);
    /// height changes keep it instead of re-centering. Reset on every open.
    drag_pos: Option<(i32, i32)>,
    /// QuickLook only.
    ql: Option<QuickLookState>,
    presented: bool,
}

/// v4.2-Step 1: what the batch-rename dialog opens with.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenamePayload {
    pub token: u64,
    pub lang: crate::i18n::Lang,
    pub acrylic: bool,
    pub items: Vec<crate::batch_rename::RenameItem>,
    /// `parentDir` → lower-cased names already in it (preview collision check).
    pub siblings: std::collections::BTreeMap<String, Vec<String>>,
}

/// v4.1: what the calendar flyout opens with.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarPayload {
    pub token: u64,
    pub lang: crate::i18n::Lang,
    pub acrylic: bool,
    pub enter_from: &'static str,
    pub events: Vec<crate::calendar_store::CalendarEvent>,
    pub holiday_overrides: std::collections::BTreeMap<String, crate::calendar_store::HolidayOverride>,
    /// v4.1-Polish 1: `drawer_config.calendarHolidayRegions`.
    pub holiday_regions: Vec<String>,
}

/// v4.1-Polish 1: the regions changed while the calendar may be open.
pub const EVT_CALENDAR_REGIONS: &str = "calendar-regions";

// ───────────────────────────── payload ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMeta {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub ext: String,
    pub size: u64,
    pub modified_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPayload {
    pub token: u64,
    pub target: ContextTarget,
    pub kind: FileKind,
    pub count: usize,
    pub primary: Option<FileMeta>,
    /// `asset_cache::thumb()` key (`/thumb/{hash}`) when already rendered.
    pub thumb: Option<String>,
    pub has_clipboard_files: bool,
    pub text_copyable: bool,
    pub image_copyable: bool,
    pub editors: Vec<EditorInfo>,
    pub vscode: bool,
    /// The native Win11 menu is one click away.
    pub native_menu: bool,
    /// Native acrylic backdrop available (else the UI uses a denser tint).
    pub acrylic: bool,
    /// Single archive: root layout + Smart Extract subtitle (< 15 ms inspect).
    pub archive: Option<ArchiveSummary>,
    /// Single `.exe` / `.bat` / `.cmd` / `.ps1` / `.msi`: offer Run as administrator.
    pub elevatable: bool,
    /// Built-in section switches from Settings.
    pub menu: MenuSwitches,
    /// Configured archiver (labels: `压缩为 .7z` · `使用 7-Zip`).
    pub archiver: ArchiverView,
    /// User custom actions matching this target (ids + labels only).
    pub custom_actions: Vec<CustomActionView>,
    /// Resolved UI language (`zh-CN` / `en-US`).
    pub lang: crate::i18n::Lang,
    /// Single file / folder already in the Resource Drawer (`已固定`).
    pub pinned: bool,
    /// v3.1: the selection holds local audio / video and the mini player is enabled.
    pub can_play_in_mini_player: bool,
    /// v4-Step 1 (desktop empty space): the native icons are shown → 隐藏桌面图标.
    pub desktop_icons_visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuSwitches {
    pub show_image_editors: bool,
    pub show_image_tools: bool,
    pub show_archive_tools: bool,
    pub show_dev_tools: bool,
}

impl From<&ContextMenuConfig> for MenuSwitches {
    fn from(c: &ContextMenuConfig) -> Self {
        Self {
            show_image_editors: c.show_image_editors,
            show_image_tools: c.show_image_tools,
            show_archive_tools: c.show_archive_tools,
            show_dev_tools: c.show_dev_tools,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiverView {
    /// Engine that writes the archive (`内置引擎` for .tar.gz / no external tool).
    pub compress_by: String,
    /// Compress output extension (`7z`, `zip`, `tar.gz`, `rar`).
    pub compress_ext: &'static str,
    /// Smart Extract engine name.
    pub extract_by: String,
    /// Extensions Smart Extract accepts.
    pub extract_exts: Vec<&'static str>,
}

impl ArchiverView {
    pub fn new(a: &Archiver, wanted: archivers::ArchiveFormat) -> Self {
        let fmt = archivers::effective_format(a.cli, wanted);
        let builtin = archivers::ArchiverKind::Builtin.display().to_string();
        Self {
            compress_by: if a.cli.is_none() || fmt == archivers::ArchiveFormat::TarGz { builtin } else { a.name.clone() },
            compress_ext: fmt.ext(),
            extract_by: a.name.clone(),
            extract_exts: archivers::extract_exts(a.cli).to_vec(),
        }
    }
}

fn action_target<'a>(target: &ContextTarget, primary: Option<&'a FileMeta>) -> ActionTarget<'a> {
    match (target.paths().len(), primary) {
        (0, _) => ActionTarget::Folder,
        (1, Some(m)) if m.is_dir => ActionTarget::Folder,
        (1, Some(m)) => ActionTarget::File { ext: &m.ext },
        _ => ActionTarget::Multi,
    }
}

/// Icon id of a custom action's program (shared with the drawer's icon cache).
fn program_icon_id(exe: &str) -> Option<String> {
    crate::app_key::AppKey::from_path(exe).map(|k| k.id())
}

/// Matching custom actions as the WebView sees them; queues missing icons
/// (they show from the next right-click on).
fn custom_action_views(cfg: &ContextMenuConfig, target: ActionTarget) -> Vec<CustomActionView> {
    let cache = icons::cache();
    context_actions::matching(&cfg.custom_actions, target)
        .map(|a| {
            let icon_id = program_icon_id(&a.exe);
            let icon = icon_id.as_deref().and_then(|id| cache.asset_for(id)).map(|asset| format!("http://fluent-asset.localhost/icon/{asset}"));
            if let (None, Some(id)) = (&icon, icon_id) {
                icons::request(IconRequest { id, identity: crate::app_key::AppIdentity::new(None, Some(&a.exe)), pid: None });
            }
            CustomActionView { id: a.id.clone(), label: a.label.clone(), icon }
        })
        .collect()
}

fn file_meta(path: &str) -> Option<FileMeta> {
    let p = Path::new(path);
    let md = std::fs::metadata(p).ok()?;
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string());
    let modified_ms = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
    Some(FileMeta {
        ext: if md.is_dir() { String::new() } else { explorer_ctx::ext_lower(&name) },
        is_dir: md.is_dir(),
        size: if md.is_dir() { 0 } else { md.file_size() },
        modified_ms,
        name,
        path: path.to_string(),
    })
}

/// Single small UTF-8 text file → copyable as text.
fn text_copyable(meta: &FileMeta) -> bool {
    if meta.is_dir || meta.size == 0 || meta.size > clipboard::MAX_TEXT_BYTES {
        return false;
    }
    std::fs::read(&meta.path).is_ok_and(|b| clipboard::text_content(&b).is_some())
}

/// Builds the payload (context STA: editor discovery uses COM).
fn build_payload(token: u64, target: ContextTarget) -> ContextPayload {
    let paths = target.paths();
    let primary = paths.first().and_then(|p| file_meta(p));
    let entries: Vec<(String, bool)> = match (paths.len(), &primary) {
        (0, _) => Vec::new(),
        (1, Some(m)) => vec![(m.name.clone(), m.is_dir)],
        (n, _) => vec![(String::new(), false); n.min(2)],
    };
    let kind = explorer_ctx::classify(&entries);
    let full = crate::state::get().map(|s| s.config()).unwrap_or_default();
    let pinned = match (paths.len(), &primary) {
        (1, Some(m)) => full.is_pinned_path(if m.is_dir { ResourceKind::Folder } else { ResourceKind::File }, &m.path),
        _ => false,
    };
    let can_play_in_mini_player = explorer_ctx::can_play_in_mini_player(&full.player, paths);
    let cfg = full.context_menu;
    let menu = MenuSwitches::from(&cfg);
    let single_file = primary.as_ref().filter(|m| paths.len() == 1 && !m.is_dir);
    let editors = match single_file {
        Some(m) if kind == FileKind::Image && menu.show_image_editors => explorer_ctx::discover_image_editors(&m.ext),
        _ => Vec::new(),
    };
    let custom_actions = custom_action_views(&cfg, action_target(&target, primary.as_ref()));
    let archiver = cfg.archive.resolve();
    let archive = single_file.filter(|_| kind == FileKind::Archive && menu.show_archive_tools).and_then(|m| {
        let t = std::time::Instant::now();
        let r = archive::inspect_with(Path::new(&m.path), &archiver);
        tracing::debug!("archive inspect {} in {:?}: {:?}", m.name, t.elapsed(), r.as_ref().map(|s| &s.layout));
        r.ok()
    });
    let thumb = single_file
        .map(|m| crate::asset_cache::thumb_key(&m.path, m.modified_ms, m.size))
        .filter(|k| crate::asset_cache::thumb().contains(k));
    ContextPayload {
        token,
        kind,
        count: paths.len(),
        thumb,
        has_clipboard_files: clipboard::has_clipboard_files(),
        text_copyable: single_file.is_some_and(|m| matches!(kind, FileKind::Text | FileKind::Other) && text_copyable(m)),
        image_copyable: single_file.is_some_and(|m| explorer_ctx::DECODABLE_IMAGE_EXTS.contains(&m.ext.as_str())),
        editors,
        vscode: vscode_exe().is_some(),
        native_menu: true,
        acrylic: BACKDROP.load(Ordering::Acquire) != 0 && acrylic::acrylic_supported(),
        archive,
        elevatable: single_file.is_some_and(|m| context_actions::is_elevatable_ext(&m.ext)),
        menu,
        archiver: ArchiverView::new(&archiver, cfg.archive.format),
        custom_actions,
        lang: crate::i18n::current(),
        pinned,
        can_play_in_mini_player,
        desktop_icons_visible: !matches!(target, ContextTarget::DesktopEmpty { .. }) || crate::win32::desktop_icons::is_visible(),
        primary,
        target,
    }
}

// ───────────────────────────── geometry (pure) ─────────────────────────────

/// Physical window rect for a `width_l × height_l` (logical) menu opened at
/// `cursor`, inside the monitor work area `work` at `scale`: below-right of the
/// cursor, flipped left/up when it would cross the right/bottom edge, and
/// finally clamped so it never leaves the monitor (negative virtual-screen
/// coordinates included).
pub fn overlay_rect(cursor: (i32, i32), work: RECT, scale: f64, width_l: f64, height_l: f64) -> RECT {
    let scale = scale.max(0.5);
    let w = monitor::to_physical(width_l, scale).min((work.right - work.left).max(1));
    let h = monitor::to_physical(height_l, scale).min((work.bottom - work.top).max(1));
    let gap = monitor::to_physical(CURSOR_GAP, scale);
    let mut x = cursor.0 + gap;
    if x + w > work.right {
        x = cursor.0 - gap - w;
    }
    let mut y = cursor.1 + gap;
    if y + h > work.bottom {
        y = cursor.1 - gap - h;
    }
    let x = x.clamp(work.left, work.right - w);
    let y = y.clamp(work.top, work.bottom - h);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// v4.1 pure: the calendar flyout's physical rect (`w_l × h_l` logical) off a
/// taskbar `edge`, `CAL_GAP` from the work area's taskbar side, clamped inside it.
/// Bottom / Top: right-aligned to the anchor; Left / Right: bottom-aligned to it.
pub fn calendar_rect_for_taskbar(m: &MonitorInfo, anchor: RECT, edge: TaskbarEdge, w_l: f64, h_l: f64) -> RECT {
    let s = m.scale.max(0.5);
    let wk = m.work;
    let gap = monitor::to_physical(CAL_GAP, s);
    let w = monitor::to_physical(w_l, s).min((wk.right - wk.left - 2 * gap).max(1));
    let h = monitor::to_physical(h_l, s).min((wk.bottom - wk.top - 2 * gap).max(1));
    let clamp_x = |x: i32| x.min(wk.right - gap - w).max(wk.left + gap);
    let clamp_y = |y: i32| y.min(wk.bottom - gap - h).max(wk.top + gap);
    let (left, top) = match edge {
        TaskbarEdge::Bottom => (clamp_x(anchor.right - w), wk.bottom - gap - h),
        TaskbarEdge::Top => (clamp_x(anchor.right - w), wk.top + gap),
        TaskbarEdge::Left => (wk.left + gap, clamp_y(anchor.bottom - h)),
        TaskbarEdge::Right => (wk.right - gap - w, clamp_y(anchor.bottom - h)),
    };
    RECT { left, top, right: left + w, bottom: top + h }
}

/// Shell thread: the acrylic `overlay-backdrop` created / destroyed (0).
pub fn set_backdrop(h: isize) {
    BACKDROP.store(h, Ordering::Release);
}

// ───────────────────────────── window lifecycle ─────────────────────────────

fn overlay_hwnd() -> Option<HWND> {
    let h = OVERLAY.load(Ordering::Acquire);
    (h != 0).then(|| hwnd_from(h))
}

fn set_memory_level(low: bool) {
    if let Some(app) = APP.get() {
        webview_util::set_memory_level(app, OVERLAY_LABEL, low);
    }
}

/// Setup: tool-window + topmost styles, blur dismissal, hidden + memory LOW.
pub fn init(app: &AppHandle) -> Result<(), String> {
    let win = app.get_webview_window(OVERLAY_LABEL).ok_or("context-overlay window missing")?;
    let hwnd = HWND(win.hwnd().map_err(|e| format!("overlay hwnd: {e}"))?.0);
    // SAFETY: style edits on our own window (never shown in the taskbar / Alt+Tab).
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let ex = (ex | (WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) as isize) & !(WS_EX_APPWINDOW.0 as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        let _ = ShowWindowAsync(hwnd, SW_HIDE);
    }
    OVERLAY.store(hwnd_raw(hwnd), Ordering::Release);
    let _ = APP.set(app.clone());
    win.on_window_event(|ev| {
        if let tauri::WindowEvent::Focused(false) = ev {
            on_blur();
        }
    });
    webview_util::install_process_failed_handler(&win);
    let scale = monitor::primary().map(|m| m.scale).unwrap_or(1.0);
    webview_util::log_dpi_awareness(OVERLAY_LABEL, scale);
    webview_util::sync_webview_scale_for(app, OVERLAY_LABEL, scale, "overlay startup");
    set_memory_level(true);
    tracing::info!(
        "context-overlay ready: hidden (SW_HIDE) + memory LOW, {CAPSULE_WIDTH}px Smart Capsule, overlay-backdrop {}",
        if BACKDROP.load(Ordering::Acquire) != 0 { "created" } else { "missing" }
    );
    Ok(())
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// v4.1-Polish 2: the calendar stays up while a screenshot overlay (Win+Shift+S,
/// Snipaste, PixPin …) has the foreground; everything else closes on blur.
pub fn should_dismiss_on_blur(mode: OverlayMode, fg_is_screenshot: bool) -> bool {
    !(mode == OverlayMode::Calendar && fg_is_screenshot)
}

/// Is the calendar flyout open?
pub fn is_calendar_open() -> bool {
    is_open() && mode() == Some(OverlayMode::Calendar)
}

fn foreground_is_screenshot() -> bool {
    // SAFETY: read-only query.
    shell_ops::is_screenshot_overlay_window(unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() })
}

/// After a blur the snip host may take the foreground a moment later.
const SCREENSHOT_BLUR_GRACE: Duration = Duration::from_millis(90);

fn on_blur() {
    let session = crate::state::lock(&SESSION).as_ref().map(|s| (s.mode, s.token));
    let Some((OverlayMode::Calendar, token)) = session else {
        dismiss("blur");
        return;
    };
    if !should_dismiss_on_blur(OverlayMode::Calendar, foreground_is_screenshot()) {
        tracing::info!("calendar kept open: a screenshot overlay took the foreground");
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(SCREENSHOT_BLUR_GRACE);
        let same = crate::state::lock(&SESSION).as_ref().is_some_and(|s| s.token == token);
        // SAFETY: read-only query.
        let refocused = overlay_hwnd().is_some_and(|h| unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } == h);
        if !same || refocused {
            return;
        }
        if should_dismiss_on_blur(OverlayMode::Calendar, foreground_is_screenshot()) {
            dismiss("blur");
        } else {
            tracing::info!("calendar kept open: a screenshot overlay took the foreground");
        }
    });
}

/// The mouse hook saw a press outside the overlay. Dragging a snip rectangle
/// across the screen never closes the calendar.
pub fn on_outside_press() {
    if is_calendar_open() && foreground_is_screenshot() {
        tracing::debug!("outside press ignored: screenshot overlay in front of the calendar");
        return;
    }
    dismiss("outside click");
}

/// Hides both windows (idempotent, any thread).
pub fn dismiss(reason: &str) {
    let prev = crate::state::lock(&SESSION).take();
    let had_session = prev.is_some();
    let was_open = OPEN.swap(false, Ordering::AcqRel);
    if !had_session && !was_open {
        return;
    }
    if prev.is_some_and(|s| s.mode == OverlayMode::Calendar) && reason != "calendar toggle" {
        *crate::state::lock(&CAL_CLOSED_AT) = Some(std::time::Instant::now());
    }
    mouse_hook::set_overlay_rect(None);
    *crate::state::lock(&DRAG) = None;
    let was_quicklook = QL_MODE.swap(false, Ordering::AcqRel);
    if was_quicklook {
        crate::media_registry::clear_previews();
    }
    // SAFETY: async show-state changes on our own windows.
    unsafe {
        if let Some(h) = overlay_hwnd() {
            let _ = ShowWindowAsync(h, SW_HIDE);
        }
    }
    acrylic::hide_backdrop(BACKDROP.load(Ordering::Acquire));
    set_memory_level(true);
    if let Some(app) = APP.get() {
        let _ = app.emit_to(OVERLAY_LABEL, EVT_CLOSED, ());
    }
    tracing::debug!("context-overlay dismissed ({reason})");
}

/// Resolves on the context STA, emits the payload and schedules presentation.
fn open(target: ContextTarget, anchor: (i32, i32), hit: isize) {
    let Some(app) = APP.get() else { return };
    let token = TOKEN.fetch_add(1, Ordering::AcqRel) + 1;
    let payload = build_payload(token, target);
    let thumb_job = payload.primary.as_ref().filter(|m| !m.is_dir && payload.thumb.is_none() && payload.count == 1).cloned();
    // Re-opening while open: hide the old menu's frame first (no stale rect).
    if OPEN.swap(false, Ordering::AcqRel) {
        mouse_hook::set_overlay_rect(None);
    }
    *crate::state::lock(&SESSION) = Some(Session { token, mode: OverlayMode::Capsule, anchor, cal: None, hit, payload: Some(payload.clone()), rename: None, drag_pos: None, ql: None, presented: false }); QL_MODE.store(false, Ordering::Release);
    set_memory_level(false);
    if let Err(e) = app.emit_to(OVERLAY_LABEL, EVT_OPEN, &payload) {
        tracing::warn!("emit {EVT_OPEN} failed: {e}");
    }
    tracing::info!("context-overlay: {:?} x{} ({:?})", payload.kind, payload.count, payload.target.source());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(PRESENT_FALLBACK).await;
        let pending = crate::state::lock(&SESSION).as_ref().is_some_and(|s| s.token == token && !s.presented);
        if pending {
            tracing::debug!("context-overlay: no size report in {PRESENT_FALLBACK:?}; presenting with estimate");
            present(token, None);
        }
    });
    if let Some(m) = thumb_job {
        explorer_ctx::post(move || {
            let key = crate::asset_cache::thumb_key(&m.path, m.modified_ms, m.size);
            if let Some(png) = shell_ops::render_thumb(&m.path) {
                crate::asset_cache::thumb().insert(&key, crate::asset_cache::Asset { mime: "image/png", bytes: std::sync::Arc::new(png) });
                if let Some(app) = APP.get() {
                    let _ = app.emit_to(OVERLAY_LABEL, EVT_THUMB, serde_json::json!({ "token": token, "thumb": key }));
                }
            }
        });
    }
}

/// React measured the capsule (`height` logical px): position, show, focus.
/// Also called again while open when the content height changes.
pub fn present(token: u64, height: Option<f64>) {
    let Some(hwnd) = overlay_hwnd() else { return };
    let (anchor, first, cal, mode, drag_pos) = {
        let g = crate::state::lock(&SESSION);
        let Some(s) = g.as_ref().filter(|s| s.token == token) else { return };
        (s.anchor, !s.presented, s.cal, s.mode, s.drag_pos)
    };
    if mouse_hook_suppressed() {
        dismiss("fullscreen");
        return;
    }
    let (mon, rect) = match cal {
        Some((clock, edge)) => {
            // SAFETY: monitor lookup for a plain rect (always returns one with NEAREST).
            let hmon = unsafe { MonitorFromRect(&clock, MONITOR_DEFAULTTONEAREST) };
            let Some(mon) = monitor::info_for(hmon) else { return };
            let h = height.unwrap_or(CAL_EST_HEIGHT).clamp(MIN_HEIGHT, MAX_HEIGHT);
            (mon, calendar_rect_for_taskbar(&mon, clock, edge, CALENDAR_WIDTH, h))
        }
        None => {
            // A dragged dialog stays on the monitor it was dragged to.
            let at = drag_pos.filter(|_| mode.draggable()).unwrap_or(anchor);
            // SAFETY: monitor lookup for a point (always returns one with NEAREST).
            let hmon = unsafe { MonitorFromPoint(POINT { x: at.0, y: at.1 }, MONITOR_DEFAULTTONEAREST) };
            let Some(mon) = monitor::info_for(hmon) else { return };
            if mode == OverlayMode::QuickLook {
                // Fixed, responsive size: the page's height report never resizes it.
                (mon, apply_drag(quicklook_rect(&mon), mon.work, drag_pos))
            } else if mode == OverlayMode::BatchRename {
                let h = height.unwrap_or(RENAME_EST_HEIGHT).clamp(MIN_HEIGHT, MAX_HEIGHT);
                (mon, rename_rect(mon.work, mon.scale, h, drag_pos))
            } else {
                let h = height.unwrap_or(EST_HEIGHT).clamp(MIN_HEIGHT, MAX_HEIGHT);
                (mon, overlay_rect(anchor, mon.work, mon.scale, CAPSULE_WIDTH, h))
            }
        }
    };
    if let Some(s) = crate::state::lock(&SESSION).as_mut().filter(|s| s.token == token) {
        s.presented = true;
    }
    // All window work runs on the main UI thread (which owns the overlay): Tokio
    // workers and `fluent-ctx` never block on a cross-thread SendMessage.
    let Some(app) = APP.get() else { return };
    let raw = hwnd_raw(hwnd);
    let scale = mon.scale;
    // Calendar / batch rename: full keyboard + IME focus.
    let take_focus = mode != OverlayMode::Capsule;
    let dispatched = app.run_on_main_thread(move || present_on_main(token, raw, rect, scale, first, take_focus));
    if let Err(e) = dispatched {
        tracing::debug!("overlay present dispatch failed: {e}");
    }
}

/// Main UI thread: position, backdrop, show + focus. Skips a stale token
/// (dismissed or re-opened between dispatch and now).
fn present_on_main(token: u64, raw: isize, rect: RECT, scale: f64, first: bool, take_focus: bool) {
    let current = crate::state::lock(&SESSION).as_ref().is_some_and(|s| s.token == token);
    if !current {
        return;
    }
    let hwnd = hwnd_from(raw);
    // Synchronous twice (same thread, no cross-thread wait): a cross-monitor move
    // can trigger WM_DPICHANGED, whose suggested rect would otherwise resize the window.
    for _ in 0..2 {
        // SAFETY: our own window, on its owning thread.
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOACTIVATE);
        }
    }
    if let Some(app) = APP.get() {
        webview_util::sync_webview_scale_for(app, OVERLAY_LABEL, scale, "overlay-show");
    }
    acrylic::sync_backdrop(BACKDROP.load(Ordering::Acquire), raw, acrylic::inset_rect(&rect, scale));
    mouse_hook::set_overlay_rect(Some(rect));
    if first {
        // SAFETY: show our own window (activation lets Esc / blur dismiss it).
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_SHOW);
        }
        OPEN.store(true, Ordering::Release);
        if take_focus {
            // v4.1: full keyboard + IME focus for typing events (a taskbar click
            // left Explorer in front, so take the foreground explicitly).
            crate::win32::app_drawer::force_foreground(hwnd);
        }
        if let Some(win) = APP.get().and_then(|a| a.get_webview_window(OVERLAY_LABEL)) {
            if let Err(e) = win.set_focus() {
                tracing::debug!("overlay focus failed: {e}");
            }
        }
        tracing::debug!("context-overlay shown at {rect:?} (scale {scale:.2}{})", if take_focus { ", focused" } else { "" });
    }
}

fn mouse_hook_suppressed() -> bool {
    SUPPRESSED.load(Ordering::Relaxed)
}

static SUPPRESSED: AtomicBool = AtomicBool::new(false);

/// Shell thread: a fullscreen app came to the front (hides the overlay, disarms the hook).
pub fn set_fullscreen(fullscreen: bool) {
    let prev = SUPPRESSED.swap(fullscreen, Ordering::Relaxed);
    mouse_hook::set_suppressed(fullscreen);
    if fullscreen && !prev {
        dismiss("fullscreen app");
    }
}

/// Logs an action's outcome (the overlay is already hidden by then).
pub fn report(result: &Result<Option<String>, String>) {
    match result {
        Ok(Some(m)) => tracing::info!("context action: {m}"),
        Err(e) => tracing::warn!("context action failed: {e}"),
        Ok(None) => {}
    }
}

pub fn current_payload() -> Option<ContextPayload> {
    crate::state::lock(&SESSION).as_ref().and_then(|s| s.payload.clone())
}

pub fn mode() -> Option<OverlayMode> {
    crate::state::lock(&SESSION).as_ref().map(|s| s.mode)
}

// ───────────────────────────── v4.1 calendar ─────────────────────────────

/// The clock / `[📅]` chip / menu (any thread): close an open calendar, else
/// open it off `anchor_px` (screen px) on the taskbar `edge`.
pub fn toggle_calendar(anchor_px: RECT, edge: TaskbarEdge) {
    if is_open() && mode() == Some(OverlayMode::Calendar) {
        dismiss("calendar toggle");
        return;
    }
    if crate::state::lock(&CAL_CLOSED_AT).take().is_some_and(|t| t.elapsed() < CAL_RETOGGLE_GUARD) {
        tracing::debug!("calendar toggle swallowed: it was just closed by the same click");
        return;
    }
    let Some(app) = APP.get().cloned() else { return };
    if mouse_hook_suppressed() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let data = match tauri::async_runtime::spawn_blocking(crate::calendar_store::get_data).await {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!("calendar data load failed: {e}");
                return;
            }
        };
        let token = TOKEN.fetch_add(1, Ordering::AcqRel) + 1;
        // A capsule (or an older calendar) open: replace it without a stale frame.
        if OPEN.swap(false, Ordering::AcqRel) {
            mouse_hook::set_overlay_rect(None);
        }
        let center = ((anchor_px.left + anchor_px.right) / 2, (anchor_px.top + anchor_px.bottom) / 2);
        *crate::state::lock(&SESSION) = Some(Session { token, mode: OverlayMode::Calendar, anchor: center, cal: Some((anchor_px, edge)), hit: 0, payload: None, rename: None, drag_pos: None, ql: None, presented: false }); QL_MODE.store(false, Ordering::Release);
        set_memory_level(false);
        let n = data.events.len();
        let payload = CalendarPayload {
            token,
            lang: crate::i18n::current(),
            acrylic: BACKDROP.load(Ordering::Acquire) != 0 && acrylic::acrylic_supported(),
            enter_from: edge.enter_from(),
            events: data.events,
            holiday_overrides: data.holiday_overrides,
            holiday_regions: crate::state::get().map(|s| s.config().calendar_holiday_regions).unwrap_or_else(crate::drawer_config::default_holiday_regions),
        };
        if let Err(e) = app.emit_to(OVERLAY_LABEL, EVT_CALENDAR_OPEN, &payload) {
            tracing::warn!("emit {EVT_CALENDAR_OPEN} failed: {e}");
        }
        tracing::info!("calendar flyout: opening off the {edge:?} taskbar ({n} event(s), {} holiday override(s))", payload.holiday_overrides.len());
        tokio::time::sleep(PRESENT_FALLBACK).await;
        let pending = crate::state::lock(&SESSION).as_ref().is_some_and(|s| s.token == token && !s.presented);
        if pending {
            tracing::debug!("calendar flyout: no size report in {PRESENT_FALLBACK:?}; presenting with estimate");
            present(token, None);
        }
    });
}

/// v4.1-Polish 1: Settings / the header switcher changed the regions; an open
/// calendar re-renders (the event is ignored when it is closed).
pub fn push_calendar_regions(regions: &[String]) {
    if !(is_open() && mode() == Some(OverlayMode::Calendar)) {
        return;
    }
    if let Some(app) = APP.get() {
        if let Err(e) = app.emit_to(OVERLAY_LABEL, EVT_CALENDAR_REGIONS, regions) {
            tracing::warn!("emit {EVT_CALENDAR_REGIONS} failed: {e}");
        }
    }
}

/// The flyout's footer button / the clock's middle-click (any thread): hide
/// the overlay, then one tagged `Win+N` (passes `kbd_hook` and the Scancode Map).
pub fn open_notification_center() {
    dismiss("notifications");
    tauri::async_runtime::spawn(async {
        tokio::time::sleep(Duration::from_millis(35)).await;
        send_inputs(&crate::win32::kbd_hook::win_n_inputs());
        tracing::info!("notification center requested (tagged Win+N)");
    });
}

/// v4.1-Polish 4: launch targets for the flyout's Focus button, in order.
/// The Clock package (`Microsoft.WindowsAlarms` 11.2610, Windows 26300)
/// registers only the `ms-clock` protocol (no dedicated focus URI), and
/// `ms-clock:` opens Clock on its Focus sessions page.
pub const FOCUS_TARGETS: [&str; 3] = ["ms-clock:", r"shell:AppsFolder\Microsoft.WindowsAlarms_8wekyb3d8bbwe!App", "ms-settings:focus"];

/// v4.1-Polish 4: the flyout's Focus button — hide the calendar, then open
/// Windows Clock's Focus sessions (falling back to the app, then Settings).
pub fn open_focus_sessions() {
    dismiss("focus");
    let Some(s) = crate::state::get() else { return };
    s.sta.post(Box::new(|| match FOCUS_TARGETS.iter().find(|t| shell_ops::shell_open(t, None, None, false)) {
        Some(t) => tracing::info!("focus sessions opened via {t}"),
        None => tracing::warn!("focus sessions: no launch target worked"),
    }));
}

// ───────────────────────────── triggers ─────────────────────────────

/// `fluent-mouse` thread: a swallowed right-click on the desktop / Explorer.
pub fn on_hook_rclick(x: i32, y: i32, hwnd: isize, target: RClickTarget) {
    if APP.get().is_none() {
        native_menu_at((x, y), 0);
        return;
    }
    explorer_ctx::post(move || resolve_and_open(x, y, hwnd, target));
}

/// Context STA: resolve the click target, then open (or fall back to the native menu).
fn resolve_and_open(x: i32, y: i32, hwnd: isize, target: RClickTarget) {
    let resolved = match target {
        RClickTarget::Desktop => explorer_ctx::resolve_desktop_context(&desktop_dir(), hwnd, (x, y)),
        RClickTarget::Explorer => {
            // SAFETY: plain ancestor query.
            let root = hwnd_raw(unsafe { GetAncestor(hwnd_from(hwnd), GA_ROOT) });
            explorer_ctx::resolve_explorer_context(root, hwnd, (x, y))
        }
    };
    match resolved {
        Ok(t) => open(t, (x, y), hwnd),
        Err(e) => {
            tracing::info!("context-overlay: {e}; showing the native menu instead");
            native_menu_at((x, y), hwnd);
        }
    }
}

fn desktop_dir() -> PathBuf {
    dirs::desktop_dir().unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Desktop"))
}

// ───────────────────────────── settings ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSettings {
    pub enabled: bool,
    pub intercept_explorer_rclick: bool,
    pub show_image_editors: bool,
    pub show_image_tools: bool,
    pub show_archive_tools: bool,
    pub show_dev_tools: bool,
    pub reveal_job_output: bool,
}

/// Partial update from Settings / the tray (absent = unchanged).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ContextSettingsPatch {
    pub enabled: Option<bool>,
    pub intercept_explorer_rclick: Option<bool>,
    pub show_image_editors: Option<bool>,
    pub show_image_tools: Option<bool>,
    pub show_archive_tools: Option<bool>,
    pub show_dev_tools: Option<bool>,
    pub reveal_job_output: Option<bool>,
}

impl ContextSettingsPatch {
    pub fn apply(&self, c: &mut ContextMenuConfig) {
        let set = |dst: &mut bool, v: Option<bool>| {
            if let Some(v) = v {
                *dst = v;
            }
        };
        set(&mut c.enabled, self.enabled);
        set(&mut c.intercept_explorer, self.intercept_explorer_rclick);
        set(&mut c.show_image_editors, self.show_image_editors);
        set(&mut c.show_image_tools, self.show_image_tools);
        set(&mut c.show_archive_tools, self.show_archive_tools);
        set(&mut c.show_dev_tools, self.show_dev_tools);
        set(&mut c.reveal_job_output, self.reveal_job_output);
    }
}

impl From<&ContextMenuConfig> for ContextSettings {
    fn from(c: &ContextMenuConfig) -> Self {
        Self {
            enabled: c.enabled,
            intercept_explorer_rclick: c.intercept_explorer,
            show_image_editors: c.show_image_editors,
            show_image_tools: c.show_image_tools,
            show_archive_tools: c.show_archive_tools,
            show_dev_tools: c.show_dev_tools,
            reveal_job_output: c.reveal_job_output,
        }
    }
}

pub fn settings() -> Result<ContextSettings, String> {
    Ok(ContextSettings::from(&crate::state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?.config().context_menu))
}

/// Persists the context-menu switches, applies them to the hook immediately
/// and keeps the tray's "Pause Right-Click Menu" check mark in sync.
pub fn set_settings(patch: ContextSettingsPatch) -> Result<ContextSettings, String> {
    let s = crate::state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?;
    let (_, cfg) = s.update_config(|c| {
        patch.apply(&mut c.context_menu);
        Ok(())
    })?;
    let out = ContextSettings::from(&cfg.context_menu);
    mouse_hook::set_paused(!out.enabled);
    mouse_hook::set_intercept_explorer(out.intercept_explorer_rclick);
    crate::sync_tray_pause(!out.enabled);
    if !out.enabled {
        dismiss("right-click menu paused");
    }
    tracing::info!("context menu settings: {out:?}");
    Ok(out)
}

// ───────────────────────────── shell helpers ─────────────────────────────

/// `ShellExecuteW("open")` with an optional working directory (context STA).
fn shell_exec(file: &str, params: Option<&str>, dir: Option<&str>) -> bool {
    shell_ops::shell_open(file, params, dir, false)
}

fn post_exec(file: String, params: Option<String>, dir: Option<String>) {
    explorer_ctx::post(move || {
        shell_exec(&file, params.as_deref(), dir.as_deref());
    });
}

/// VS Code's `Code.exe` (per-user / machine install, or derived from `code.cmd` on PATH).
pub fn vscode_exe() -> Option<PathBuf> {
    static EXE: OnceLock<Option<PathBuf>> = OnceLock::new();
    EXE.get_or_init(|| {
        let mut candidates = Vec::new();
        if let Some(local) = dirs::data_local_dir() {
            candidates.push(local.join(r"Programs\Microsoft VS Code\Code.exe"));
        }
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Ok(pf) = std::env::var(var) {
                candidates.push(PathBuf::from(pf).join(r"Microsoft VS Code\Code.exe"));
            }
        }
        if let Ok(path) = std::env::var("PATH") {
            candidates.extend(vscode_from_path(&path));
        }
        candidates.into_iter().find(|p| p.is_file())
    })
    .clone()
}

/// `…\Microsoft VS Code\bin` on PATH → `…\Microsoft VS Code\Code.exe` (pure).
pub fn vscode_from_path(path_var: &str) -> Vec<PathBuf> {
    path_var
        .split(';')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .filter(|d| d.trim_end_matches('\\').to_ascii_lowercase().ends_with(r"microsoft vs code\bin"))
        .filter_map(|d| Path::new(d.trim_end_matches('\\')).parent().map(|p| p.join("Code.exe")))
        .collect()
}

/// First free `base`, `base (2)`, … name in `dir` (non-destructive create).
pub fn unique_child(dir: &Path, stem: &str, ext: Option<&str>, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let name = |n: u32| {
        let s = if n == 1 { stem.to_string() } else { format!("{stem} ({n})") };
        match ext {
            Some(e) => format!("{s}.{e}"),
            None => s,
        }
    };
    (1..10_000).map(|n| dir.join(name(n))).find(|p| !exists(p)).unwrap_or_else(|| dir.join(name(10_000)))
}

pub fn create_new_folder(dir: &str) -> Result<String, String> {
    let d = Path::new(dir);
    for _ in 0..8 {
        let p = unique_child(d, crate::i18n::new_folder_name(), None, |p| p.exists());
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p.to_string_lossy().into_owned()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(crate::tr!("无法新建文件夹：{e}", "Could not create the folder: {e}")),
        }
    }
    Err(crate::tr!("找不到可用的文件夹名称", "No free folder name found"))
}

fn send_inputs(inputs: &[INPUT]) {
    // SAFETY: well-formed INPUT array.
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        tracing::warn!("SendInput sent {sent}/{} events (UIPI?)", inputs.len());
    }
}

fn mouse(flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flags, ..Default::default() } } }
}

fn key(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY, up: bool) -> INPUT {
    let flags = if up { KEYEVENTF_KEYUP } else { Default::default() };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } } }
}

/// "Open Native Win11 Menu": a synthetic right-click at the saved point with
/// the hook bypassed for 500 ms, so Explorer shows its own (legacy-extension) menu.
fn native_menu_at(pt: (i32, i32), hit: isize) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(70));
        if hit != 0 {
            // SAFETY: activation of the clicked top-level window (we are foreground).
            unsafe {
                let _ = SetForegroundWindow(GetAncestor(hwnd_from(hit), GA_ROOT));
            }
        }
        mouse_hook::bypass_for(500);
        // SAFETY: cursor move + synthetic right click.
        unsafe {
            let _ = SetCursorPos(pt.0, pt.1);
        }
        send_inputs(&[mouse(MOUSEEVENTF_RIGHTDOWN), mouse(MOUSEEVENTF_RIGHTUP)]);
    });
}

/// Explorer / desktop rename: re-activate the window and press F2 on its selection.
fn rename_in_shell(hit: isize) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        // SAFETY: activation of the clicked top-level window (we are foreground).
        unsafe {
            let _ = SetForegroundWindow(GetAncestor(hwnd_from(hit), GA_ROOT));
        }
        std::thread::sleep(Duration::from_millis(60));
        send_inputs(&[key(VK_F2, false), key(VK_F2, true)]);
    });
}

/// v3.4: tell the shell about the exact new item (then its folder) so the
/// open view lists it at once — `SHCNF_FLUSHNOWAIT`: never blocks on Explorer.
fn announce_created(path: &str, dir: &str, folder: bool) {
    use windows::Win32::UI::Shell::{SHCNE_CREATE, SHCNE_MKDIR, SHCNF_FLUSHNOWAIT};
    let (p, d) = (WideString::new(path), WideString::new(dir));
    // SAFETY: the path strings outlive the calls (copied by the shell).
    unsafe {
        SHChangeNotify(if folder { SHCNE_MKDIR } else { SHCNE_CREATE }, SHCNF_PATHW | SHCNF_FLUSHNOWAIT, Some(p.pcwstr().0 as *const _), None);
        SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW | SHCNF_FLUSHNOWAIT, Some(d.pcwstr().0 as *const _), None);
    }
}

/// v3.4: select the new folder / file in the clicked view and start inline
/// rename — on `fluent-ctx` (never blocks `execute` or a WebView thread).
fn rename_new_item(hit: isize, source: explorer_ctx::ContextSource, path: String) {
    explorer_ctx::post(move || match explorer_ctx::select_and_rename_new_item(hit, source.clone(), &path) {
        explorer_ctx::NewItemRename::Editing(n) => tracing::info!("new item: inline rename entered on attempt {n} ({source:?})"),
        explorer_ctx::NewItemRename::SelectedNeedsF2(view) => {
            tracing::info!("new item selected; SVSI_EDIT unavailable, sending F2 ({source:?})");
            std::thread::sleep(Duration::from_millis(40));
            rename_in_shell(view);
        }
        explorer_ctx::NewItemRename::NotFound => tracing::info!("new item: not listed by the view within ~650 ms; no inline rename ({source:?})"),
    });
}

fn refresh_dir(dir: &str) {
    let w = WideString::new(dir);
    // SAFETY: path string outlives the synchronous notification.
    unsafe { SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, Some(w.pcwstr().0 as *const _), None) };
}

// ───────────────────────────── actions ─────────────────────────────

/// Takes the live session for `token` and dismisses the overlay.
fn take(token: u64) -> Result<Session, String> {
    let s = crate::state::lock(&SESSION).as_ref().filter(|s| s.token == token).cloned().ok_or_else(|| crate::tr!("菜单已关闭", "The menu was closed"))?;
    dismiss("action");
    Ok(s)
}

/// v4.2-Step 1: the capsule's "Batch Rename (N)" row turns the open overlay
/// into the rename dialog (same WebView, new token; the selection stays in Rust).
async fn open_batch_rename(token: u64) -> Result<Option<String>, String> {
    let (anchor, paths) = {
        let g = crate::state::lock(&SESSION);
        let s = g.as_ref().filter(|s| s.token == token && s.mode == OverlayMode::Capsule).ok_or_else(|| crate::tr!("菜单已关闭", "The menu was closed"))?;
        (s.anchor, s.payload.as_ref().map(|p| p.target.paths().to_vec()).unwrap_or_default())
    };
    if paths.len() < 2 {
        return Err(crate::tr!("请至少选择 2 个项目", "Select at least 2 items"));
    }
    if paths.len() > crate::batch_rename::MAX_ITEMS {
        return Err(crate::tr!("一次最多重命名 {} 项", "Rename at most {} items at a time", crate::batch_rename::MAX_ITEMS));
    }
    let (items, siblings) = tauri::async_runtime::spawn_blocking(move || {
        let items: Vec<_> = paths.iter().filter_map(|p| crate::batch_rename::RenameItem::from_path(p)).collect();
        let siblings = crate::batch_rename::siblings_of(&items);
        (items, siblings)
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(app) = APP.get().cloned() else { return Ok(None) };
    let new_token = TOKEN.fetch_add(1, Ordering::AcqRel) + 1;
    if OPEN.swap(false, Ordering::AcqRel) {
        mouse_hook::set_overlay_rect(None);
    }
    let n = items.len();
    *crate::state::lock(&SESSION) = Some(Session {
        token: new_token,
        mode: OverlayMode::BatchRename,
        anchor,
        cal: None,
        hit: 0,
        payload: None,
        rename: Some(std::sync::Arc::new(items.clone())),
        drag_pos: None,
        ql: None,
        presented: false,
    });
    QL_MODE.store(false, Ordering::Release);
    set_memory_level(false);
    let payload = RenamePayload { token: new_token, lang: crate::i18n::current(), acrylic: BACKDROP.load(Ordering::Acquire) != 0 && acrylic::acrylic_supported(), items, siblings };
    if let Err(e) = app.emit_to(OVERLAY_LABEL, EVT_RENAME_OPEN, &payload) {
        tracing::warn!("emit {EVT_RENAME_OPEN} failed: {e}");
    }
    tracing::info!("batch rename: dialog opening for {n} item(s)");
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(PRESENT_FALLBACK).await;
        let pending = crate::state::lock(&SESSION).as_ref().is_some_and(|s| s.token == new_token && !s.presented);
        if pending {
            present(new_token, None);
        }
    });
    Ok(None)
}

/// v4.2-Step 1: the open batch-rename session's selection.
pub fn rename_items(token: u64) -> Result<std::sync::Arc<Vec<crate::batch_rename::RenameItem>>, String> {
    crate::state::lock(&SESSION)
        .as_ref()
        .filter(|s| s.token == token && s.mode == OverlayMode::BatchRename)
        .and_then(|s| s.rename.clone())
        .ok_or_else(|| crate::tr!("重命名窗口已关闭", "The rename dialog was closed"))
}

/// Polish 1: what stays reachable of a dragged dialog — the header strip
/// vertically and this much of its width horizontally (physical px).
pub const DRAG_KEEP_HEADER: i32 = 48;
pub const DRAG_KEEP_WIDTH: i32 = 120;

/// Pure (Polish 1): a dragged dialog's top-left, clamped so its header strip
/// stays inside `bounds` (any monitor, negative coordinates included).
pub fn clamp_drag_origin(x: i32, y: i32, w: i32, h: i32, bounds: RECT) -> (i32, i32) {
    let keep_w = DRAG_KEEP_WIDTH.min(w.max(1));
    let keep_h = DRAG_KEEP_HEADER.min(h.max(1));
    let min_x = bounds.left - (w - keep_w);
    let max_x = (bounds.right - keep_w).max(min_x);
    let max_y = (bounds.bottom - keep_h).max(bounds.top);
    (x.clamp(min_x, max_x), y.clamp(bounds.top, max_y))
}

/// Pure (Polish 1): the batch-rename rect for a content height — centered,
/// or at the user's dragged origin (moved up only when the new height would
/// cross the work area's bottom).
pub fn rename_rect(work: RECT, scale: f64, h_l: f64, drag_pos: Option<(i32, i32)>) -> RECT {
    apply_drag(centered_rect(work, scale, RENAME_WIDTH, h_l), work, drag_pos)
}

/// Pure: `c` (the centered rect) moved to the dragged origin, nudged up only
/// when it would cross the work area's bottom.
pub fn apply_drag(c: RECT, work: RECT, drag_pos: Option<(i32, i32)>) -> RECT {
    let Some((x, y)) = drag_pos else { return c };
    let (w, h) = (c.right - c.left, c.bottom - c.top);
    let y = if y + h > work.bottom { (work.bottom - h).max(work.top) } else { y };
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

#[derive(Debug, Clone, Copy)]
struct DragState {
    token: u64,
    cursor: POINT,
    rect: RECT,
}

/// Polish 1: the header drag in progress (BatchRename only).
static DRAG: Mutex<Option<DragState>> = Mutex::new(None);

fn cursor_pos() -> Option<POINT> {
    let mut p = POINT::default();
    // SAFETY: plain out-param query (physical px: the process is per-monitor-v2 aware).
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) }.ok().map(|_| p)
}

/// Polish 1: the batch-rename header drag (`start` / `move` / `end`). Moves
/// the overlay, its acrylic backdrop and the hook's outside-click rect together
/// and remembers the position for later height changes. The cursor is read
/// here, so out-of-order `move`s simply land on the latest position.
pub fn drag(phase: &str) {
    let token = {
        let g = crate::state::lock(&SESSION);
        match g.as_ref() {
            Some(s) if is_open() && s.mode.draggable() => s.token,
            _ => {
                *crate::state::lock(&DRAG) = None;
                return;
            }
        }
    };
    let Some(hwnd) = overlay_hwnd() else { return };
    match phase {
        "start" => {
            let mut rect = RECT::default();
            // SAFETY: our own window's rect.
            let ok = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rect) }.is_ok();
            *crate::state::lock(&DRAG) = cursor_pos().filter(|_| ok).map(|cursor| DragState { token, cursor, rect });
        }
        "move" => {
            let Some(d) = *crate::state::lock(&DRAG) else { return };
            let Some(cur) = cursor_pos() else { return };
            if d.token != token {
                return;
            }
            // SAFETY: monitor lookup for a point (always returns one with NEAREST).
            let hmon = unsafe { MonitorFromPoint(cur, MONITOR_DEFAULTTONEAREST) };
            let Some(mon) = monitor::info_for(hmon) else { return };
            let (w, h) = (d.rect.right - d.rect.left, d.rect.bottom - d.rect.top);
            let (nx, ny) = clamp_drag_origin(d.rect.left + (cur.x - d.cursor.x), d.rect.top + (cur.y - d.cursor.y), w, h, mon.work);
            let rect = RECT { left: nx, top: ny, right: nx + w, bottom: ny + h };
            if let Some(s) = crate::state::lock(&SESSION).as_mut().filter(|s| s.token == token) {
                s.drag_pos = Some((nx, ny));
            }
            mouse_hook::set_overlay_rect(Some(rect));
            let Some(app) = APP.get() else { return };
            let raw = hwnd_raw(hwnd);
            let scale = mon.scale;
            let _ = app.run_on_main_thread(move || {
                let current = crate::state::lock(&SESSION).as_ref().is_some_and(|s| s.token == token);
                if !current {
                    return;
                }
                // SAFETY: our own window, moved on its owning thread.
                unsafe {
                    let _ = SetWindowPos(hwnd_from(raw), Some(HWND_TOPMOST), nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                }
                acrylic::sync_backdrop(BACKDROP.load(Ordering::Acquire), raw, acrylic::inset_rect(&rect, scale));
            });
        }
        _ => *crate::state::lock(&DRAG) = None,
    }
}

/// Pure: a `w_l` × `h_l` (logical) rect centered in `work`, clamped to it.
pub fn centered_rect(work: RECT, scale: f64, w_l: f64, h_l: f64) -> RECT {
    let scale = scale.max(0.5);
    let w = monitor::to_physical(w_l, scale).min((work.right - work.left).max(1));
    let h = monitor::to_physical(h_l, scale).min((work.bottom - work.top).max(1));
    let left = work.left + (work.right - work.left - w) / 2;
    let top = work.top + (work.bottom - work.top - h) / 2;
    RECT { left, top, right: left + w, bottom: top + h }
}

/// Executes a capsule action on the stored payload. `Ok(Some(msg))` = info toast text.
pub async fn execute(token: u64, action: &str, arg: Option<String>) -> Result<Option<String>, String> {
    if action == "batchRename" {
        return open_batch_rename(token).await;
    }
    let s = take(token)?;
    let payload = s.payload.clone().ok_or_else(|| crate::tr!("菜单已关闭", "The menu was closed"))?;
    let t = payload.target.clone();
    let paths = t.paths().to_vec();
    let dir = t.dir().to_string();
    let source = t.source();
    let first = paths.first().cloned();
    let need_first = || first.clone().ok_or_else(|| crate::tr!("未选中任何项目", "Nothing is selected"));
    tracing::info!("context action {action} ({} item(s), {:?})", paths.len(), source);
    match action {
        "open" => {
            for p in paths {
                post_exec(p, None, None);
            }
        }
        "copy" | "cut" => {
            let cut = action == "cut";
            explorer_ctx::run(move || clipboard::copy_files_to_clipboard(&paths, cut)).await??;
        }
        "paste" => {
            let (files, cut) = explorer_ctx::run(clipboard::read_clipboard_files).await??;
            let n = clipboard::paste_files(&dir, files, cut).await?;
            if cut && n > 0 {
                explorer_ctx::post(clipboard::clear);
            }
        }
        "delete" => {
            // Recycle Bin only (FOF_ALLOWUNDO | FOF_WANTNUKEWARNING).
            shell_ops::delete_to_recycle_bin(paths).await?;
        }
        "rename" => {
            need_first()?;
            if s.hit == 0 {
                return Err(crate::tr!("此处无法重命名", "Cannot rename here"));
            }
            rename_in_shell(s.hit);
        }
        "pinResource" => {
            let p = need_first()?;
            if paths.len() != 1 {
                return Err(crate::tr!("只能固定单个文件或文件夹", "Pin one file or folder at a time"));
            }
            let kind = if Path::new(&p).is_dir() { ResourceKind::Folder } else { ResourceKind::File };
            let shared = crate::state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?;
            let ((_, added), _) = shared.update_config(|c| c.pin_resource(kind, &p))?;
            crate::win32::app_drawer::refresh();
            let title = match (kind, added) {
                (_, false) => crate::tr!("已固定", "Already pinned"),
                (ResourceKind::Folder, true) => crate::tr!("已添加到常用文件夹", "Pinned to Folders"),
                (ResourceKind::File, true) => crate::tr!("已添加到常用文件", "Pinned to Files"),
            };
            crate::win32::notify::info(title.clone(), display_name(Path::new(&p)));
            return Ok(Some(title));
        }
        "playInMiniPlayer" => {
            let media = explorer_ctx::media_paths(&paths);
            if media.is_empty() {
                return Err(crate::tr!("所选项目中没有可播放的音频或视频", "The selection has no playable audio or video"));
            }
            let n = media.len();
            crate::player_commands::enqueue_and_play(media);
            return Ok(Some(crate::tr!("已在迷你播放器中播放 {n} 个文件", "Playing {n} file(s) in the Mini Player")));
        }
        "copyPath" => {
            // Row = Windows separators; pills "win" / "unix". One path per line.
            let unix = arg.as_deref() == Some("unix");
            let list = if paths.is_empty() { vec![dir] } else { paths };
            let text = context_actions::format_paths(&list, unix);
            let n = list.len();
            explorer_ctx::run(move || clipboard::copy_text_to_clipboard(&text)).await??;
            return Ok(Some(if unix { crate::tr!("已复制 {n} 个 Unix 路径", "Copied {n} Unix path(s)") } else { crate::tr!("已复制 {n} 个 Windows 路径", "Copied {n} Windows path(s)") }));
        }
        "properties" => {
            let target = first.unwrap_or(dir);
            explorer_ctx::post(move || {
                shell_ops::show_properties(&target);
            });
        }
        "runAsAdmin" => {
            let p = need_first()?;
            let ext = explorer_ctx::ext_lower(&p);
            let (program, params) = context_actions::elevation_command(&p, &ext).ok_or_else(|| crate::tr!("只有 .exe、.bat、.cmd、.ps1、.msi 可以以管理员身份运行", "Only .exe, .bat, .cmd, .ps1 and .msi can run as administrator"))?;
            explorer_ctx::post(move || {
                // UAC declined → ShellExecuteW fails (logged), nothing else to do.
                shell_ops::shell_open(&program, params.as_deref(), Some(&dir), true);
            });
        }
        "custom" => {
            // Only an action offered in *this* menu, looked up in the live config:
            // the WebView sends an id, never a program or a path.
            let id = arg.ok_or_else(|| crate::tr!("未选择动作", "No action chosen"))?;
            if !payload.custom_actions.iter().any(|a| a.id == id) {
                return Err(crate::tr!("此处没有这个自定义动作", "That custom action is not available here"));
            }
            let cfg = crate::state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?.config();
            let action = cfg.context_menu.custom_actions.into_iter().find(|a| a.id == id && a.enabled).ok_or_else(|| crate::tr!("该自定义动作已删除或停用", "That custom action was deleted or disabled"))?;
            if !Path::new(&action.exe).is_file() {
                return Err(crate::tr!("未找到程序：{}", "Program not found: {}", action.exe));
            }
            let path = first.unwrap_or_else(|| dir.clone());
            let args = context_actions::expand_args(&action.args_template, &path, &dir);
            tracing::info!("custom action '{}': {} {args}", action.label, action.exe);
            post_exec(action.exe, Some(args), Some(dir));
        }
        "copyText" => {
            let p = need_first()?;
            let bytes = std::fs::read(&p).map_err(|e| format!("{p}: {e}"))?;
            if bytes.len() as u64 > clipboard::MAX_TEXT_BYTES {
                return Err(crate::tr!("文件超过 256 KB", "The file is larger than 256 KB"));
            }
            let text = clipboard::text_content(&bytes).ok_or_else(|| crate::tr!("不是 UTF-8 文本文件", "Not a UTF-8 text file"))?.to_string();
            explorer_ctx::run(move || clipboard::copy_text_to_clipboard(&text)).await??;
        }
        "copyImage" => {
            let p = need_first()?;
            explorer_ctx::run(move || clipboard::copy_image_to_clipboard(&p)).await??;
        }
        "editor" => {
            let p = need_first()?;
            let id = arg.ok_or_else(|| crate::tr!("未选择编辑器", "No editor chosen"))?;
            explorer_ctx::run(move || explorer_ctx::open_with_editor(&p, &id)).await??;
        }
        "openWith" => {
            let p = need_first()?;
            post_exec("rundll32.exe".into(), Some(format!("shell32.dll,OpenAs_RunDLL {p}")), None);
        }
        "terminal" => {
            let folder = match (&payload.kind, first) {
                (FileKind::Folder, Some(f)) => f,
                _ => dir,
            };
            explorer_ctx::post(move || {
                if !shell_exec("wt.exe", Some(&format!("-d \"{folder}\"")), Some(&folder)) {
                    shell_exec("powershell.exe", Some("-NoExit"), Some(&folder));
                }
            });
        }
        "vscode" => {
            let exe = vscode_exe().ok_or_else(|| crate::tr!("未找到 VS Code", "VS Code not found"))?;
            let target = first.unwrap_or(dir);
            post_exec(exe.to_string_lossy().into_owned(), Some(format!("\"{target}\"")), None);
        }
        "newFolder" => {
            let p = create_new_folder(&dir)?;
            announce_created(&p, &dir, true);
            rename_new_item(s.hit, source, p.clone());
            return Ok(Some(crate::tr!("已创建 {}", "Created {}", Path::new(&p).file_name().map(|n| n.to_string_lossy()).unwrap_or_default())));
        }
        // v3.4: TXT / MD / Word / Excel / PowerPoint ("newNote" = the pre-v3.4 TXT action).
        // No app is launched: Explorer's inline rename keeps the focus.
        "newFile" | "newNote" => {
            let kind = match (action, arg.as_deref()) {
                ("newNote", _) | (_, None) => new_file::NewFileKind::Txt,
                (_, Some(a)) => new_file::NewFileKind::parse(a).ok_or_else(|| crate::tr!("不支持的文件类型：{a}", "Unsupported file type: {a}"))?,
            };
            let p = new_file::create_new_file(Path::new(&dir), kind)?.to_string_lossy().into_owned();
            tracing::info!("new {} file: {p}", kind.ext());
            announce_created(&p, &dir, false);
            rename_new_item(s.hit, source, p.clone());
            return Ok(Some(crate::tr!("已创建 {}", "Created {}", Path::new(&p).file_name().map(|n| n.to_string_lossy()).unwrap_or_default())));
        }
        "refresh" => refresh_dir(&dir),
        "toggleDesktopIcons" => {
            let hidden = crate::drawer_commands::set_desktop_icons(crate::win32::desktop_icons::is_visible())?.hide_desktop_icons;
            return Ok(Some(if hidden { crate::tr!("已隐藏桌面图标", "Desktop icons hidden") } else { crate::tr!("已显示桌面图标", "Desktop icons shown") }));
        }
        "displaySettings" => post_exec("ms-settings:display".into(), None, None),
        "personalization" => post_exec("ms-settings:personalization".into(), None, None),
        "nativeMenu" => native_menu_at(s.anchor, s.hit),
        "smartExtract" => {
            let p = PathBuf::from(need_first()?);
            let cfg = crate::state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?.config().context_menu.archive;
            if archive::format_of(&p).is_none() {
                return Err(crate::tr!("不是受支持的压缩包", "Not a supported archive"));
            }
            let label = crate::tr!("智能解压 {}", "Smart extract {}", display_name(&p));
            jobs::spawn_anchored(jobs::JobKind::Extract, label, Some(s.anchor), move |pr, c| archive::smart_extract_with_config(&p, &cfg, pr, c));
        }
        "compress" => {
            if paths.is_empty() {
                return Err(crate::tr!("未选中任何项目", "Nothing is selected"));
            }
            let cfg = crate::state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?.config().context_menu.archive;
            let list: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
            let label = if list.len() == 1 { crate::tr!("压缩 {}", "Compress {}", display_name(&list[0])) } else { crate::tr!("压缩 {} 个项目", "Compress {} items", list.len()) };
            jobs::spawn_anchored(jobs::JobKind::Compress, label, Some(s.anchor), move |pr, c| archive::compress_with_config(&list, &cfg, pr, c));
        }
        "convert" => {
            let p = PathBuf::from(need_first()?);
            let fmt = match arg.as_deref() {
                Some("png") => OutFormat::Png,
                Some("jpeg" | "jpg") => OutFormat::Jpeg,
                Some("webp") => OutFormat::Webp,
                other => return Err(crate::tr!("未知的图片格式 {other:?}", "Unknown image format {other:?}")),
            };
            let label = crate::tr!("{} 转为 {}", "{} to {}", display_name(&p), fmt.label());
            jobs::spawn_anchored(jobs::JobKind::Convert, label, Some(s.anchor), move |pr, c| image_tools::convert_image(&p, fmt, pr, c));
        }
        "resize" => {
            let p = PathBuf::from(need_first()?);
            let (mode, what) = match arg.as_deref() {
                Some("half") => (ResizeMode::Half, "50%"),
                Some("1080") => (ResizeMode::Hd1080, "1080p"),
                other => return Err(crate::tr!("未知的缩放方式 {other:?}", "Unknown resize mode {other:?}")),
            };
            let label = crate::tr!("{} 缩放到 {what}", "{} resized to {what}", display_name(&p));
            jobs::spawn_anchored(jobs::JobKind::Resize, label, Some(s.anchor), move |pr, c| image_tools::resize_image(&p, mode, pr, c));
        }
        other => return Err(crate::tr!("未知操作 {other}", "Unknown action {other}")),
    }
    Ok(None)
}

/// 在资源管理器中显示 a finished job's output (drawer toast / notification).
pub fn reveal_job_output(id: u64) -> Result<(), String> {
    let p = jobs::output_of(id).ok_or_else(|| crate::tr!("该结果已不可用", "That result is no longer available"))?;
    if !p.exists() {
        return Err(crate::tr!("{} 已不存在", "{} no longer exists", p.display()));
    }
    post_exec("explorer.exe".into(), Some(format!("/select,\"{}\"", p.display())), None);
    Ok(())
}

// ───────────────────────────── v4.2-Step 2: QuickLook ─────────────────────────────

/// The current session is a QuickLook (read lock-free by the keyboard hook).
static QL_MODE: AtomicBool = AtomicBool::new(false);

/// Is the QuickLook preview on screen? (Lock-free: the keyboard hook asks.)
pub fn is_quicklook_open() -> bool {
    OPEN.load(Ordering::Acquire) && QL_MODE.load(Ordering::Acquire)
}

pub const QL_MIN_W: f64 = 560.0;
pub const QL_MAX_W: f64 = 860.0;
pub const QL_MIN_H: f64 = 420.0;
pub const QL_MAX_H: f64 = 620.0;

/// Pure: QuickLook's responsive frame — 62 % × 72 % of the work area (logical),
/// clamped to 560–860 × 420–620, centered (and clamped) in the work area.
pub fn quicklook_rect(m: &MonitorInfo) -> RECT {
    let w_l = f64::from(m.work.right - m.work.left) / m.scale;
    let h_l = f64::from(m.work.bottom - m.work.top) / m.scale;
    centered_rect(m.work, m.scale, (w_l * 0.62).clamp(QL_MIN_W, QL_MAX_W), (h_l * 0.72).clamp(QL_MIN_H, QL_MAX_H))
}

/// Shell thread (`WM_APP_QUICKLOOK_TOGGLE`): Space in an Explorer / desktop
/// item view opens QuickLook; Space while it is open (`fg == 0`) closes it.
pub fn quicklook_toggle(fg: isize, focus: isize) {
    if fg == 0 || is_quicklook_open() {
        close_quicklook("space", true);
        return;
    }
    explorer_ctx::post(move || open_quicklook(fg, focus));
}

fn ql_context(token: u64, index: usize, total: usize) -> crate::quicklook::BuildContext {
    let cfg = crate::state::get().map(|s| s.config()).unwrap_or_default();
    crate::quicklook::BuildContext {
        token,
        lang: crate::i18n::current(),
        acrylic: BACKDROP.load(Ordering::Acquire) != 0 && acrylic::acrylic_supported(),
        index,
        total_siblings: total,
        player: cfg.player,
        archive: cfg.context_menu.archive,
    }
}

/// Physical point QuickLook centers on: the Explorer window's center, else the cursor.
fn ql_anchor(fg: isize) -> (i32, i32) {
    let h = hwnd_from(fg);
    if crate::win32::util::class_name(h) == "CabinetWClass" {
        let mut r = RECT::default();
        // SAFETY: read-only query of another process's top-level window.
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(h, &mut r) }.is_ok() {
            return ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        }
    }
    cursor_pos().map(|p| (p.x, p.y)).unwrap_or((0, 0))
}

/// `fluent-ctx` STA: resolve the selection (COM), build off-thread, then open.
fn open_quicklook(fg: isize, focus: isize) {
    let sel = match explorer_ctx::resolve_quicklook_selection(fg, focus) {
        Ok(Some(sel)) => sel,
        Ok(None) => {
            tracing::debug!("QuickLook: nothing selected");
            return;
        }
        Err(e) => {
            tracing::debug!("QuickLook: selection unavailable: {e}");
            return;
        }
    };
    let (siblings, index) = crate::quicklook::window_siblings(sel.siblings, &sel.selected);
    let anchor = ql_anchor(fg);
    let token = TOKEN.fetch_add(1, Ordering::AcqRel) + 1;
    let total = siblings.len();
    let path = siblings[index].clone();
    tauri::async_runtime::spawn(async move {
        let ctx = ql_context(token, index, total);
        let started = std::time::Instant::now();
        let Ok(payload) = tauri::async_runtime::spawn_blocking(move || crate::quicklook::build(&path, &ctx)).await else { return };
        let Some(app) = APP.get() else { return };
        if mouse_hook_suppressed() {
            return;
        }
        if OPEN.swap(false, Ordering::AcqRel) {
            mouse_hook::set_overlay_rect(None);
        }
        *crate::state::lock(&SESSION) = Some(Session {
            token,
            mode: OverlayMode::QuickLook,
            anchor,
            cal: None,
            hit: fg,
            payload: None,
            rename: None,
            drag_pos: None,
            ql: Some(QuickLookState { siblings: std::sync::Arc::new(siblings), index, payload: payload.clone() }),
            presented: false,
        });
        QL_MODE.store(true, Ordering::Release);
        set_memory_level(false);
        if let Err(e) = app.emit_to(OVERLAY_LABEL, EVT_QUICKLOOK_OPEN, &payload) {
            tracing::warn!("emit {EVT_QUICKLOOK_OPEN} failed: {e}");
        }
        tracing::info!("QuickLook: {:?} {} ({}/{total}) built in {:?}", payload.kind, payload.ext, index + 1, started.elapsed());
        ql_icon_job(&payload);
        tokio::time::sleep(PRESENT_FALLBACK).await;
        let pending = crate::state::lock(&SESSION).as_ref().is_some_and(|s| s.token == token && !s.presented);
        if pending {
            present(token, None);
        }
    });
}

/// Generic files / folders: the shell thumbnail (cached), then an in-place update.
fn ql_icon_job(p: &crate::quicklook::QuickLookPayload) {
    use crate::quicklook::QuickLookKind;
    if !matches!(p.kind, QuickLookKind::Generic | QuickLookKind::Folder) || p.icon.is_some() {
        return;
    }
    let (token, index, path, modified, size) = (p.token, p.index, p.path.clone(), p.modified_ms, p.size);
    explorer_ctx::post(move || {
        let key = crate::asset_cache::thumb_key(&path, modified, size);
        if crate::asset_cache::thumb().get(&key).is_none() {
            let Some(png) = shell_ops::render_thumb(&path) else { return };
            crate::asset_cache::thumb().insert(&key, crate::asset_cache::Asset { mime: "image/png", bytes: std::sync::Arc::new(png) });
        }
        let updated = {
            let mut g = crate::state::lock(&SESSION);
            let Some(ql) = g.as_mut().filter(|s| s.token == token).and_then(|s| s.ql.as_mut()).filter(|q| q.index == index) else { return };
            ql.payload.icon = Some(key);
            ql.payload.clone()
        };
        if let Some(app) = APP.get() {
            let _ = app.emit_to(OVERLAY_LABEL, EVT_QUICKLOOK_UPDATE, &updated);
        }
    });
}

/// Closes QuickLook; `restore` hands the keyboard back to the Explorer window
/// it was opened from (Space / Esc / ×), so Space → arrows → Space keeps flowing.
pub fn close_quicklook(reason: &str, restore: bool) {
    let fg = crate::state::lock(&SESSION).as_ref().filter(|s| s.mode == OverlayMode::QuickLook).map(|s| s.hit);
    let Some(fg) = fg else { return };
    dismiss(reason);
    if restore && fg != 0 {
        // SAFETY: we own the foreground (our overlay had it), so this is allowed.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd_from(fg));
        }
    }
}

/// Pure: the sibling index after a ±step (clamped; `None` = no move).
pub fn step_index(index: usize, total: usize, delta: i32) -> Option<usize> {
    if total == 0 {
        return None;
    }
    let next = (index as i64 + i64::from(delta)).clamp(0, total as i64 - 1) as usize;
    (next != index).then_some(next)
}

/// `quicklook_step`: previous / next item of the same view, rebuilt off-thread
/// and swapped in place (`EVT_QUICKLOOK_UPDATE`, the window never moves).
pub async fn quicklook_step(delta: i32) -> Result<(), String> {
    let (token, path, index, total) = {
        let mut g = crate::state::lock(&SESSION);
        let Some(s) = g.as_mut().filter(|s| s.mode == OverlayMode::QuickLook) else { return Ok(()) };
        let token = s.token;
        let Some(ql) = s.ql.as_mut() else { return Ok(()) };
        let Some(next) = step_index(ql.index, ql.siblings.len(), delta) else { return Ok(()) };
        ql.index = next;
        (token, ql.siblings[next].clone(), next, ql.siblings.len())
    };
    let ctx = ql_context(token, index, total);
    let payload = tauri::async_runtime::spawn_blocking(move || crate::quicklook::build(&path, &ctx)).await.map_err(|e| e.to_string())?;
    {
        let mut g = crate::state::lock(&SESSION);
        let Some(ql) = g.as_mut().filter(|s| s.token == token).and_then(|s| s.ql.as_mut()).filter(|q| q.index == index) else { return Ok(()) };
        ql.payload = payload.clone();
    }
    if let Some(app) = APP.get() {
        app.emit_to(OVERLAY_LABEL, EVT_QUICKLOOK_UPDATE, &payload).map_err(|e| e.to_string())?;
    }
    ql_icon_job(&payload);
    Ok(())
}

/// `quicklook_action`: header buttons / Enter.
pub async fn quicklook_action(action: &str) -> Result<Option<String>, String> {
    use crate::quicklook::QuickLookKind;
    let (p, anchor) = crate::state::lock(&SESSION)
        .as_ref()
        .filter(|s| s.mode == OverlayMode::QuickLook)
        .and_then(|s| s.ql.as_ref().map(|q| (q.payload.clone(), s.anchor)))
        .ok_or_else(|| crate::tr!("预览已关闭", "The preview is closed"))?;
    match action {
        "close" => close_quicklook("close", true),
        "open" => {
            close_quicklook("open", false);
            post_exec(p.path.clone(), None, Some(p.parent_dir.clone()).filter(|d| !d.is_empty()));
        }
        "reveal" => {
            close_quicklook("reveal", false);
            post_exec("explorer.exe".into(), Some(format!("/select,\"{}\"", p.path)), None);
        }
        "extract" => {
            let path = PathBuf::from(&p.path);
            if p.kind != QuickLookKind::Archive || archive::format_of(&path).is_none() {
                return Err(crate::tr!("不是受支持的压缩包", "Not a supported archive"));
            }
            let cfg = crate::state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))?.config().context_menu.archive;
            close_quicklook("extract", false);
            let label = crate::tr!("智能解压 {}", "Smart extract {}", display_name(&path));
            jobs::spawn_anchored(jobs::JobKind::Extract, label, Some(anchor), move |pr, c| archive::smart_extract_with_config(&path, &cfg, pr, c));
        }
        "playInMiniPlayer" => {
            if p.kind != QuickLookKind::Media || !p.can_play_in_mini_player {
                return Err(crate::tr!("此文件无法在迷你播放器中播放", "This file cannot play in the Mini Player"));
            }
            close_quicklook("mini player", false);
            crate::player_commands::enqueue_and_play(vec![p.path.clone()]);
            return Ok(Some(crate::tr!("已在迷你播放器中播放", "Playing in the Mini Player")));
        }
        "copyText" => {
            let text = p.text.clone().ok_or_else(|| crate::tr!("没有可复制的文本", "There is no text to copy"))?;
            explorer_ctx::run(move || clipboard::copy_text_to_clipboard(&text)).await??;
            return Ok(Some(crate::tr!("已复制文本", "Text copied")));
        }
        other => return Err(crate::tr!("未知操作 {other}", "Unknown action {other}")),
    }
    Ok(None)
}

fn display_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon_at(l: i32, t: i32, w: i32, h: i32, scale: f64) -> MonitorInfo {
        let r = RECT { left: l, top: t, right: l + w, bottom: t + h };
        MonitorInfo { handle: 0, rect: r, work: RECT { bottom: r.bottom - (48.0 * scale) as i32, ..r }, scale, primary: l == 0 && t == 0 }
    }

    #[test]
    fn v4_2_step2_quicklook_rect_is_responsive_centered_and_clamped() {
        let size = |r: RECT| (r.right - r.left, r.bottom - r.top);
        // 1920×1080 @100 %: 62 % = 1190 → 860, 72 % of 1032 = 743 → 620.
        let m = mon_at(0, 0, 1920, 1080, 1.0);
        let r = quicklook_rect(&m);
        assert_eq!(size(r), (860, 620));
        assert_eq!((r.left + r.right) / 2, 960);
        assert_eq!((r.top + r.bottom) / 2, 1032 / 2);
        // 1280×720 @100 %: 794 × 484 (inside the clamps).
        let r = quicklook_rect(&mon_at(0, 0, 1280, 720, 1.0));
        assert_eq!(size(r), (794, 484));
        // 2880×1620 @150 %: logical 1920×1032 → 860×620 logical = 1290×930 physical.
        let r = quicklook_rect(&mon_at(0, 0, 2880, 1620, 1.5));
        assert_eq!(size(r), (1290, 930));
        // Tiny 1024×600 @150 % (683×368 logical): minimum 560×420 → clamped to the work area.
        let m = mon_at(-1024, 0, 1024, 600, 1.5);
        let r = quicklook_rect(&m);
        assert!(r.left >= m.work.left && r.right <= m.work.right && r.top >= m.work.top && r.bottom <= m.work.bottom, "{r:?}");
        assert_eq!(size(r).0, 840, "560 logical at 150 %");
        // Negative-coordinate monitor keeps the frame on it; drag is preserved.
        let m = mon_at(-2560, -200, 2560, 1440, 1.0);
        let r = quicklook_rect(&m);
        assert!(r.left > -2560 && r.right < 0);
        let d = apply_drag(r, m.work, Some((-2400, 900)));
        assert_eq!((d.left, size(d)), (-2400, size(r)));
        assert_eq!(d.bottom, m.work.bottom, "nudged up to stay inside");
        assert!(OverlayMode::QuickLook.draggable() && OverlayMode::BatchRename.draggable() && !OverlayMode::Capsule.draggable() && !OverlayMode::Calendar.draggable());
    }

    #[test]
    fn v4_2_step2_quicklook_steps_are_clamped() {
        assert_eq!(step_index(0, 5, 1), Some(1));
        assert_eq!(step_index(4, 5, 1), None, "last item");
        assert_eq!(step_index(0, 5, -1), None, "first item");
        assert_eq!(step_index(3, 5, -1), Some(2));
        assert_eq!(step_index(0, 1, 1), None);
        assert_eq!(step_index(0, 0, 1), None);
        assert_eq!(step_index(2, 5, 9), Some(4));
    }

    #[test]
    fn polish1_clamp_drag_origin_keeps_the_header_reachable() {
        let primary = RECT { left: 0, top: 0, right: 1920, bottom: 1032 };
        let (w, h) = (520, 560);
        assert_eq!(clamp_drag_origin(300, 200, w, h, primary), (300, 200), "inside: untouched");
        assert_eq!(clamp_drag_origin(300, -50, w, h, primary), (300, 0), "header never above the work area");
        assert_eq!(clamp_drag_origin(300, 2000, w, h, primary), (300, 1032 - DRAG_KEEP_HEADER), "bottom: the header strip stays visible");
        assert_eq!(clamp_drag_origin(5000, 200, w, h, primary), (1920 - DRAG_KEEP_WIDTH, 200), "right edge");
        assert_eq!(clamp_drag_origin(-5000, 200, w, h, primary), (-(w - DRAG_KEEP_WIDTH), 200), "left edge");
        // Secondary monitor left of / above the primary (negative coordinates).
        let left = RECT { left: -2560, top: -200, right: 0, bottom: 1240 };
        assert_eq!(clamp_drag_origin(-1500, 100, w, h, left), (-1500, 100));
        assert_eq!(clamp_drag_origin(-9000, -900, w, h, left), (-2560 - (w - DRAG_KEEP_WIDTH), -200));
        assert_eq!(clamp_drag_origin(-10, 1300, w, h, left), (-DRAG_KEEP_WIDTH, 1240 - DRAG_KEEP_HEADER));
        // A dialog taller / wider than the work area still clamps without panicking.
        let tiny = RECT { left: 0, top: 0, right: 100, bottom: 40 };
        assert_eq!(clamp_drag_origin(50, 50, w, h, tiny), (-20, 0));
    }

    #[test]
    fn polish1_dragged_position_survives_height_changes() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1032 };
        assert_eq!(rename_rect(work, 1.0, 560.0, None), centered_rect(work, 1.0, RENAME_WIDTH, 560.0), "not dragged: centered");
        let r = rename_rect(work, 1.0, 560.0, Some((100, 80)));
        assert_eq!(r, RECT { left: 100, top: 80, right: 620, bottom: 640 });
        // Numbering on: taller, same origin (no snap back to the center).
        let r = rename_rect(work, 1.0, 640.0, Some((100, 80)));
        assert_eq!((r.left, r.top, r.bottom - r.top), (100, 80, 640));
        // Grown past the work area's bottom: moved up just enough, x kept.
        let r = rename_rect(work, 1.0, 640.0, Some((-300, 600)));
        assert_eq!(r, RECT { left: -300, top: 1032 - 640, right: 220, bottom: 1032 });
        // 150% on a negative-coordinate monitor.
        let left = RECT { left: -2880, top: 0, right: 0, bottom: 1560 };
        let r = rename_rect(left, 1.5, 560.0, Some((-2000, 300)));
        assert_eq!(r, RECT { left: -2000, top: 300, right: -2000 + 780, bottom: 300 + 840 });
    }

    #[test]
    fn v4_2_rename_dialog_is_centered_and_clamped() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1032 };
        let r = centered_rect(work, 1.0, RENAME_WIDTH, 560.0);
        assert_eq!((r.right - r.left, r.bottom - r.top), (520, 560));
        assert_eq!((r.left, r.top), (700, 236));
        let r = centered_rect(RECT { left: -2880, top: 72, right: 0, bottom: 1620 }, 1.5, RENAME_WIDTH, 560.0);
        assert_eq!((r.right - r.left, r.bottom - r.top), (780, 840));
        assert_eq!(r.left, -2880 + (2880 - 780) / 2);
        let tiny = centered_rect(RECT { left: 0, top: 0, right: 400, bottom: 300 }, 1.0, RENAME_WIDTH, 560.0);
        assert_eq!(tiny, RECT { left: 0, top: 0, right: 400, bottom: 300 }, "clamped to the work area");
    }

    #[test]
    fn v4_1_polish4_focus_targets_prefer_the_clock() {
        assert_eq!(FOCUS_TARGETS[0], "ms-clock:");
        assert!(FOCUS_TARGETS[1].starts_with(r"shell:AppsFolder\Microsoft.WindowsAlarms_8wekyb3d8bbwe!"));
        assert_eq!(FOCUS_TARGETS[2], "ms-settings:focus");
    }

    #[test]
    fn v4_1_polish2_blur_keeps_calendar_under_screenshots() {
        assert!(!should_dismiss_on_blur(OverlayMode::Calendar, true));
        assert!(should_dismiss_on_blur(OverlayMode::Calendar, false));
        assert!(should_dismiss_on_blur(OverlayMode::Capsule, true));
        assert!(should_dismiss_on_blur(OverlayMode::Capsule, false));
    }

    fn r(l: i32, t: i32, rr: i32, b: i32) -> RECT {
        RECT { left: l, top: t, right: rr, bottom: b }
    }

    fn mon(rect: RECT, work: RECT, scale: f64) -> MonitorInfo {
        MonitorInfo { handle: 0, rect, work, scale, primary: true }
    }

    #[test]
    fn v4_1_calendar_rect_on_every_taskbar_edge() {
        // Bottom, 100 %: right-aligned to the clock, 8 px above the taskbar.
        let m = mon(r(0, 0, 3440, 1440), r(0, 0, 3440, 1392), 1.0);
        let clock = r(3300, 1396, 3392, 1436);
        assert_eq!(calendar_rect_for_taskbar(&m, clock, TaskbarEdge::Bottom, 356.0, 560.0), r(3036, 824, 3392, 1384));
        // …clamped 8 px inside the right edge of the work area.
        assert_eq!(calendar_rect_for_taskbar(&m, r(3420, 1396, 3440, 1436), TaskbarEdge::Bottom, 356.0, 560.0).right, 3432);
        // Top, 100 %: 8 px below the taskbar.
        let m = mon(r(0, 0, 3440, 1440), r(0, 48, 3440, 1440), 1.0);
        assert_eq!(calendar_rect_for_taskbar(&m, r(3300, 4, 3392, 44), TaskbarEdge::Top, 356.0, 560.0), r(3036, 56, 3392, 616));
        // Right, 100 % (the live layout: clock 3392,1388 48x36): bottom-aligned to the clock.
        let m = mon(r(0, 0, 3440, 1440), r(0, 0, 3392, 1440), 1.0);
        assert_eq!(calendar_rect_for_taskbar(&m, r(3392, 1388, 3440, 1424), TaskbarEdge::Right, 356.0, 560.0), r(3028, 864, 3384, 1424));
        // …clamped above the bottom of the work area.
        assert_eq!(calendar_rect_for_taskbar(&m, r(3392, 1420, 3440, 1440), TaskbarEdge::Right, 356.0, 560.0).bottom, 1432);
        // Left, 150 %, negative coordinates: 12 px gap, scaled size, clamped to the top.
        let m = mon(r(-2560, -300, 0, 1140), r(-2488, -300, 0, 1140), 1.5);
        let c = calendar_rect_for_taskbar(&m, r(-2560, -280, -2488, -226), TaskbarEdge::Left, 356.0, 560.0);
        assert_eq!(c, r(-2476, -288, -2476 + 534, -288 + 840));
        // Bottom, 150 %: a taller-than-work flyout is capped to the work area minus gaps.
        let m = mon(r(0, 0, 2560, 900), r(0, 0, 2560, 828), 1.5);
        let c = calendar_rect_for_taskbar(&m, r(2400, 834, 2500, 894), TaskbarEdge::Bottom, 356.0, 700.0);
        assert_eq!((c.top, c.bottom, c.right), (12, 816, 2500));
    }

    #[test]
    fn opens_below_right_of_the_cursor() {
        let work = r(0, 0, 1920, 1032);
        let m = overlay_rect((400, 300), work, 1.0, 304.0, 420.0);
        assert_eq!((m.left, m.top, m.right, m.bottom), (402, 302, 706, 722));
    }

    #[test]
    fn flips_at_the_right_and_bottom_edges() {
        let work = r(0, 0, 1920, 1032);
        let m = overlay_rect((1800, 900), work, 1.0, 304.0, 420.0);
        assert_eq!((m.left, m.top), (1800 - 2 - 304, 900 - 2 - 420));
        assert!(m.right <= work.right && m.bottom <= work.bottom);
    }

    #[test]
    fn never_clips_near_corners_or_on_tiny_monitors() {
        // Cursor in the top-left corner of a short monitor: flipping up would
        // leave the screen, so the menu is clamped to the work area.
        let work = r(0, 0, 1280, 500);
        let m = overlay_rect((10, 300), work, 1.0, 304.0, 420.0);
        assert!(m.top >= 0 && m.bottom <= 500 && m.left >= 0 && m.right <= 1280);
        // Taller than the monitor: height shrinks to fit.
        let m = overlay_rect((10, 10), r(0, 0, 800, 300), 1.0, 304.0, 420.0);
        assert_eq!((m.top, m.bottom), (0, 300));
    }

    #[test]
    fn negative_coordinate_monitor_at_150_percent() {
        // Secondary 4K-ish monitor left of and above the primary.
        let work = r(-2560, -360, 0, 1080);
        let m = overlay_rect((-10, 1000), work, 1.5, 304.0, 420.0);
        assert_eq!(m.right - m.left, 456, "304 logical * 1.5");
        assert_eq!(m.bottom - m.top, 630, "420 logical * 1.5");
        assert_eq!(m.right, -10 - 3, "flipped left of the cursor (gap 2 * 1.5 = 3)");
        assert_eq!(m.bottom, 1000 - 3, "flipped above the cursor");
        assert!(m.left >= work.left && m.top >= work.top);
        // Top-left corner of the negative monitor: stays inside.
        let m = overlay_rect((-2560, -360), work, 1.5, 304.0, 420.0);
        assert_eq!((m.left, m.top), (-2557, -357));
    }

    #[test]
    fn mixed_dpi_uses_the_target_monitor_scale() {
        let work = r(1920, 0, 3840, 1080);
        let at100 = overlay_rect((2000, 100), work, 1.0, 304.0, 400.0);
        let at175 = overlay_rect((2000, 100), work, 1.75, 304.0, 400.0);
        assert_eq!(at100.right - at100.left, 304);
        assert_eq!(at175.right - at175.left, 532);
        assert_eq!(at175.left, 2000 + 4, "gap 2 * 1.75 rounds to 4");
    }

    #[test]
    fn helpers() {
        let taken = [PathBuf::from(r"C:\D\新建文件夹"), PathBuf::from(r"C:\D\新建文件夹 (2)")];
        assert_eq!(unique_child(Path::new(r"C:\D"), "新建文件夹", None, |p| taken.contains(&p.to_path_buf())), PathBuf::from(r"C:\D\新建文件夹 (3)"));
        assert_eq!(unique_child(Path::new(r"C:\D"), "新建文本文档", Some("txt"), |_| false), PathBuf::from(r"C:\D\新建文本文档.txt"));
        let found = vscode_from_path(r"C:\Windows;C:\Users\u\AppData\Local\Programs\Microsoft VS Code\bin\;;D:\x");
        assert_eq!(found, vec![PathBuf::from(r"C:\Users\u\AppData\Local\Programs\Microsoft VS Code\Code.exe")]);
    }
}
