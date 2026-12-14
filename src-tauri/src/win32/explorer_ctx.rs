//! Context resolution for the Smart Capsule menu, on a dedicated `fluent-ctx`
//! STA (so `IShellWindows` / `SHAssocEnumHandlers` round-trips to Explorer can
//! never stall the TSF/IME apartment on `fluent-sta`).
//!
//! * [`resolve_explorer_context`]: `IShellWindows` → the tab whose
//!   `SHELLDLL_DefView` was clicked → `IServiceProvider(SID_STopLevelBrowser)` →
//!   `IShellBrowser::QueryActiveShellView` → `IFolderView2`: current folder
//!   (`IPersistFolder2::GetCurFolder` + `SHGetPathFromIDListW`, PIDL freed by
//!   RAII) and selected items (`Items(SVGIO_SELECTION)` → `SIGDN_FILESYSPATH`).
//!   **P4-Hotfix 2:** the hook swallows the whole right-click, so Explorer never
//!   selects the item under the cursor itself. The clicked item is read with
//!   MSAA (`AccessibleObjectFromPoint` → `ROLE_SYSTEM_LISTITEM` name → a real
//!   entry of the folder, hidden extensions included) and merged with the
//!   selection by [`merge_click`]; Explorer's selection is then synced through
//!   `IShellView::SelectItem` (no synthetic clicks).
//! * [`resolve_desktop_context`]: the same chain for the desktop view
//!   (`FindWindowSW(SWC_DESKTOP)`) — clicked / selected native icons, else empty desktop.
//! * [`discover_image_editors`]: `SHAssocEnumHandlers(ext, ASSOC_FILTER_RECOMMENDED)`
//!   → ranked, de-duplicated `IAssocHandler`s (cached on this thread, 5 min TTL),
//!   icons through the `icons.rs` 256 px pipeline. [`open_with_editor`] invokes
//!   the handler with the file's `IDataObject`, which launches Win32 *and*
//!   packaged apps (Paint, Photos, Snipping Tool) the way Explorer does.

use crate::app_key::{fnv1a64, AppIdentity};
use crate::win32::sta::StaWorker;
use crate::win32::util::{hwnd_raw, WideString};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Accessibility::{
    AccessibleObjectFromPoint, IAccessible, ROLE_SYSTEM_CLIENT, ROLE_SYSTEM_LIST, ROLE_SYSTEM_LISTITEM, ROLE_SYSTEM_PANE, ROLE_SYSTEM_WINDOW,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IDataObject, IDispatch, IServiceProvider, CLSCTX_ALL};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IAssocHandler, IFolderView2, IPersistFolder2, IShellBrowser, IShellItem, IShellItemArray, IShellView, IShellWindows, IWebBrowserApp,
    ILFindLastID, SHAssocEnumHandlers, SHCreateItemFromParsingName, SHGetNameFromIDList, SHParseDisplayName, ShellWindows,
    ASSOC_FILTER_RECOMMENDED, BHID_DataObject, SID_STopLevelBrowser, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY, SVGIO_ALLVIEW, SVGIO_SELECTION,
    SVSI_DESELECTOTHERS, SVSI_FOCUSED, SVSI_SELECT, SWC_DESKTOP, SWFO_NEEDDISPATCH,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE};

const EDITOR_TTL: Duration = Duration::from_secs(300);
/// Display-name scan cap when the clicked name is not a literal file name.
const MAX_SCAN: i32 = 4000;
pub const MAX_EDITORS: usize = 6;

// ───────────────────────────── model ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ContextSource {
    Desktop,
    Explorer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ContextTarget {
    #[serde(rename_all = "camelCase")]
    Files { paths: Vec<String>, parent_dir: String, source: ContextSource },
    #[serde(rename_all = "camelCase")]
    EmptyDir { dir: String, source: ContextSource },
    #[serde(rename_all = "camelCase")]
    DesktopEmpty { dir: String },
}

impl ContextTarget {
    pub fn paths(&self) -> &[String] {
        match self {
            ContextTarget::Files { paths, .. } => paths,
            _ => &[],
        }
    }

    /// Folder an action like Paste / New Folder / Terminal applies to.
    pub fn dir(&self) -> &str {
        match self {
            ContextTarget::Files { parent_dir, .. } => parent_dir,
            ContextTarget::EmptyDir { dir, .. } | ContextTarget::DesktopEmpty { dir } => dir,
        }
    }

    pub fn source(&self) -> ContextSource {
        match self {
            ContextTarget::Files { source, .. } | ContextTarget::EmptyDir { source, .. } => source.clone(),
            ContextTarget::DesktopEmpty { .. } => ContextSource::Desktop,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    Image,
    Archive,
    Folder,
    Text,
    Other,
    Multi,
    Empty,
}

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "jfif", "webp", "bmp", "gif", "tif", "tiff", "heic", "heif", "avif", "ico"];
/// Formats the `image` crate decodes for "Copy Image".
pub const DECODABLE_IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "jfif", "webp", "bmp", "gif"];
const ARCHIVE_EXTS: &[&str] = &["zip", "7z", "rar", "tar", "tgz", "gz", "bz2", "xz", "zst", "cab"];
const TEXT_EXTS: &[&str] = &[
    "txt", "md", "markdown", "json", "jsonc", "yaml", "yml", "toml", "xml", "csv", "tsv", "log", "ini", "cfg", "conf", "env", "rs", "js",
    "jsx", "mjs", "cjs", "ts", "tsx", "py", "c", "h", "cpp", "hpp", "cc", "cs", "java", "kt", "go", "rb", "php", "lua", "html", "htm", "css",
    "scss", "less", "sh", "ps1", "psm1", "bat", "cmd", "sql", "vue", "svelte", "swift", "dart", "gitignore", "editorconfig", "srt",
];

pub fn ext_lower(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() || name.starts_with('.') => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Kind of a single (non-folder) file by extension.
pub fn kind_of_file(name: &str) -> FileKind {
    let ext = ext_lower(name);
    let ext = ext.as_str();
    if IMAGE_EXTS.contains(&ext) {
        FileKind::Image
    } else if ARCHIVE_EXTS.contains(&ext) {
        FileKind::Archive
    } else if TEXT_EXTS.contains(&ext) {
        FileKind::Text
    } else {
        FileKind::Other
    }
}

/// Supported local audio / video (the single list lives in `media_registry`).
pub fn is_media_file_name(name: &str) -> bool {
    crate::media_registry::media_kind_for_ext(&ext_lower(name)).is_some()
}

/// The media files of a selection (order kept).
pub fn media_paths(paths: &[String]) -> Vec<String> {
    paths.iter().filter(|p| is_media_file_name(p)).cloned().collect()
}

/// Smart Capsule: offer "Play in Mini Player" (player enabled + its context-menu
/// switch on + ≥ 1 media file selected).
pub fn can_play_in_mini_player(player: &crate::drawer_config::PlayerConfig, paths: &[String]) -> bool {
    player.enabled && player.show_in_context_menu && paths.iter().any(|p| is_media_file_name(p))
}

/// The Smart Capsule's context kind for a selection of `(name, is_dir)` entries.
pub fn classify(entries: &[(String, bool)]) -> FileKind {
    match entries {
        [] => FileKind::Empty,
        [(_, true)] => FileKind::Folder,
        [(name, false)] => kind_of_file(name),
        _ => FileKind::Multi,
    }
}

// ───────────────────────────── STA worker ─────────────────────────────

static CTX: OnceLock<StaWorker> = OnceLock::new();

/// Keeps the clipboard-owner window alive inside the apartment.
struct ClipOwner(isize);

impl Drop for ClipOwner {
    fn drop(&mut self) {
        crate::win32::clipboard::set_owner(0);
        // SAFETY: created on this thread below.
        let _ = unsafe { DestroyWindow(crate::win32::util::hwnd_from(self.0)) };
    }
}

fn create_clip_owner() -> Option<ClipOwner> {
    // SAFETY: message-only window of the built-in "Static" class on this thread.
    let h = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            WideString::new("Static").pcwstr(),
            WideString::new("FluentOS Clipboard Owner").pcwstr(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .map_err(|e| tracing::warn!("clipboard owner window: {e}"))
    .ok()?;
    crate::win32::clipboard::set_owner(hwnd_raw(h));
    Some(ClipOwner(hwnd_raw(h)))
}

/// Spawns `fluent-ctx` (idempotent).
pub fn spawn() -> Result<(), String> {
    if CTX.get().is_some() {
        return Ok(());
    }
    let w = StaWorker::spawn("fluent-ctx", || Box::new(create_clip_owner()))
        .map_err(|e| format!("context STA: {e}"))?;
    let _ = CTX.set(w);
    Ok(())
}

pub fn post(job: impl FnOnce() + Send + 'static) {
    match CTX.get() {
        Some(w) => w.post(Box::new(job)),
        None => tracing::warn!("context STA not running; job dropped"),
    }
}

/// Runs `f` on the context STA and awaits its result.
pub async fn run<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if CTX.get().is_none() {
        return Err("context STA not running".into());
    }
    post(move || {
        let _ = tx.send(f());
    });
    rx.await.map_err(|_| "context STA dropped the job".to_string())
}

// ───────────────────────────── COM helpers ─────────────────────────────

/// `CoTaskMemAlloc`ed string → `String` (freed).
fn take_co_str(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: NUL-terminated string from the shell; freed exactly once here.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Absolute PIDL freed with `CoTaskMemFree`.
struct OwnedPidl(*mut ITEMIDLIST);

impl Drop for OwnedPidl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: allocated by the shell with CoTaskMemAlloc.
            unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
        }
    }
}

fn item_fs_path(item: &IShellItem) -> Option<String> {
    // SAFETY: STA COM call; the string is freed by take_co_str.
    let p = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
    Some(take_co_str(p)).filter(|s| !s.is_empty())
}

fn folder_path(view: &IFolderView2) -> Option<String> {
    // SAFETY: STA COM calls; PIDL owned by OwnedPidl.
    unsafe {
        let pf: IPersistFolder2 = view.GetFolder().ok()?;
        let pidl = OwnedPidl(pf.GetCurFolder().ok()?);
        // SIGDN_FILESYSPATH fails for virtual folders (This PC, Home…) and handles long paths.
        let p = SHGetNameFromIDList(pidl.0, SIGDN_FILESYSPATH).ok()?;
        Some(take_co_str(p)).filter(|s| !s.is_empty())
    }
}

fn selected_paths(view: &IFolderView2) -> Vec<String> {
    // SAFETY: STA COM calls.
    unsafe {
        if view.ItemCount(SVGIO_SELECTION).unwrap_or(0) <= 0 {
            return Vec::new();
        }
        let Ok(items) = view.Items::<IShellItemArray>(SVGIO_SELECTION) else { return Vec::new() };
        let n = items.GetCount().unwrap_or(0);
        (0..n).filter_map(|i| items.GetItemAt(i).ok()).filter_map(|it| item_fs_path(&it)).collect()
    }
}

fn view_of(disp: &IDispatch) -> Option<(IFolderView2, isize)> {
    browser_view_of(disp).map(|(_, v, h)| (v, h))
}

fn browser_view_of(disp: &IDispatch) -> Option<(IShellBrowser, IFolderView2, isize)> {
    // SAFETY: STA COM calls on objects from IShellWindows.
    unsafe {
        let sp: IServiceProvider = disp.cast().ok()?;
        let browser: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser).ok()?;
        let view = browser.QueryActiveShellView().ok()?;
        let view_hwnd = view.GetWindow().map(hwnd_raw).unwrap_or(0);
        Some((browser, view.cast::<IFolderView2>().ok()?, view_hwnd))
    }
}

fn shell_windows() -> Result<IShellWindows, String> {
    // SAFETY: STA COM activation (Explorer's out-of-process server).
    unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL) }.map_err(|e| format!("IShellWindows: {e}"))
}

/// The `SHELLDLL_DefView` ancestor (or self) of the clicked window.
fn defview_of(hit: isize) -> isize {
    use windows::Win32::UI::WindowsAndMessaging::GetParent;
    let mut cur = crate::win32::util::hwnd_from(hit);
    for _ in 0..6 {
        if crate::win32::util::class_name(cur) == "SHELLDLL_DefView" {
            return hwnd_raw(cur);
        }
        // SAFETY: plain parent walk.
        match unsafe { GetParent(cur) } {
            Ok(p) if !p.0.is_null() => cur = p,
            _ => break,
        }
    }
    0
}

/// What lies under the cursor of a (swallowed) right-click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClickHit {
    /// A list item that resolved to this file-system path.
    Item(String),
    /// Empty folder / desktop space.
    Empty,
    /// A list item without a file-system path (This PC, Recycle Bin, …).
    Virtual,
    /// Could not tell (MSAA failed, a header, an unmatched name): use the selection.
    Unknown,
}

fn same_path(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.to_lowercase() == b.to_lowercase()
}

/// Pure (P4-Hotfix 2): the target of a right-click Explorer never saw.
/// * clicked item already in the selection → the whole multi-selection;
/// * clicked item outside the selection → just that item;
/// * empty space → the folder itself;
/// * a virtual item → `Err` (the caller shows the native menu);
/// * unknown → the current selection (the pre-hotfix behaviour).
pub fn merge_click(dir: String, selected: Vec<String>, hit: ClickHit, source: ContextSource) -> Result<ContextTarget, String> {
    Ok(match hit {
        ClickHit::Item(p) if selected.iter().any(|s| same_path(s, &p)) => ContextTarget::Files { paths: selected, parent_dir: dir, source },
        ClickHit::Item(p) => ContextTarget::Files { paths: vec![p], parent_dir: dir, source },
        ClickHit::Empty => ContextTarget::EmptyDir { dir, source },
        ClickHit::Virtual => return Err("the clicked item is not a file-system entry".into()),
        ClickHit::Unknown if selected.is_empty() => ContextTarget::EmptyDir { dir, source },
        ClickHit::Unknown => ContextTarget::Files { paths: selected, parent_dir: dir, source },
    })
}

/// How Explorer's own selection must change so it matches [`merge_click`]
/// (F2 rename and the native-menu fallback act on it): `Some(Some(path))` =
/// select only `path`, `Some(None)` = deselect all, `None` = leave it.
pub fn selection_sync(selected: &[String], hit: &ClickHit) -> Option<Option<String>> {
    match hit {
        ClickHit::Item(p) if !selected.iter().any(|s| same_path(s, p)) => Some(Some(p.clone())),
        ClickHit::Empty if !selected.is_empty() => Some(None),
        _ => None,
    }
}

/// MSAA hit: the name of the list item under `pt`, empty space, or unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MsaaHit {
    Item(String),
    Empty,
    Unknown,
}

fn msaa_hit(pt: POINT) -> MsaaHit {
    let mut acc: Option<IAccessible> = None;
    let mut child = VARIANT::default();
    // SAFETY: out-params owned here; COM is initialised on this STA (cross-process MSAA).
    unsafe {
        if AccessibleObjectFromPoint(pt, &mut acc, &mut child).is_err() {
            return MsaaHit::Unknown;
        }
        let Some(mut acc) = acc else { return MsaaHit::Unknown };
        // Details view: the hit may be a cell; walk up (a few levels) to the list item.
        for _ in 0..4 {
            let role = acc.get_accRole(&child).ok().and_then(|r| i32::try_from(&r).ok()).map(|r| r as u32);
            match role {
                Some(ROLE_SYSTEM_LISTITEM) => {
                    let name = acc.get_accName(&child).map(|b| b.to_string()).unwrap_or_default();
                    return if name.trim().is_empty() { MsaaHit::Unknown } else { MsaaHit::Item(name) };
                }
                Some(ROLE_SYSTEM_LIST | ROLE_SYSTEM_CLIENT | ROLE_SYSTEM_WINDOW | ROLE_SYSTEM_PANE) => return MsaaHit::Empty,
                _ => {}
            }
            let is_self = i32::try_from(&child).is_ok_and(|v| v == 0);
            if !is_self {
                // A simple child: its parent is `acc` itself.
                child = VARIANT::from(0i32);
                continue;
            }
            let Some(parent) = acc.accParent().ok().and_then(|d| d.cast::<IAccessible>().ok()) else { return MsaaHit::Unknown };
            acc = parent;
        }
        MsaaHit::Unknown
    }
}

/// The view's entry for a list-item `name`: a literal `dir\name`, else a
/// `SIGDN_NORMALDISPLAY` match (hidden extensions, localized names, the public
/// desktop), preferring a match that is already selected.
fn resolve_item(view: &IFolderView2, dir: &str, name: &str, selected: &[String]) -> ClickHit {
    if !name.contains(['\\', '/', ':']) {
        let direct = Path::new(dir).join(name);
        if direct.exists() {
            return ClickHit::Item(direct.to_string_lossy().into_owned());
        }
    }
    let mut first: Option<ClickHit> = None;
    // SAFETY: STA COM calls; strings freed by take_co_str.
    unsafe {
        let n = view.ItemCount(SVGIO_ALLVIEW).unwrap_or(0).min(MAX_SCAN);
        for i in 0..n {
            let Ok(item) = view.GetItem::<IShellItem>(i) else { continue };
            let Ok(d) = item.GetDisplayName(SIGDN_NORMALDISPLAY) else { continue };
            if take_co_str(d) != name {
                continue;
            }
            let hit = item_fs_path(&item).map(ClickHit::Item).unwrap_or(ClickHit::Virtual);
            if matches!(&hit, ClickHit::Item(p) if selected.iter().any(|s| same_path(s, p))) {
                return hit;
            }
            first.get_or_insert(hit);
        }
    }
    first.unwrap_or(ClickHit::Unknown)
}

fn click_hit(view: &IFolderView2, dir: &str, pt: POINT, selected: &[String]) -> ClickHit {
    match msaa_hit(pt) {
        MsaaHit::Item(name) => resolve_item(view, dir, &name, selected),
        MsaaHit::Empty => ClickHit::Empty,
        MsaaHit::Unknown => ClickHit::Unknown,
    }
}

/// Mirrors the target in Explorer's own selection (`IShellView::SelectItem`, best effort).
fn apply_selection(view: &IFolderView2, sync: Option<Option<String>>) {
    let Some(sync) = sync else { return };
    let Ok(sv) = view.cast::<IShellView>() else { return };
    // SAFETY: STA COM calls; the PIDL is owned by OwnedPidl and outlives SelectItem.
    let r = unsafe {
        match &sync {
            Some(path) => {
                let w = WideString::new(path);
                let mut pidl = std::ptr::null_mut();
                SHParseDisplayName(w.pcwstr(), None, &mut pidl, 0, None).and_then(|()| {
                    let owned = OwnedPidl(pidl);
                    sv.SelectItem(ILFindLastID(owned.0), (SVSI_SELECT.0 | SVSI_DESELECTOTHERS.0 | SVSI_FOCUSED.0) as u32)
                })
            }
            None => sv.SelectItem(std::ptr::null(), SVSI_DESELECTOTHERS.0 as u32),
        }
    };
    if let Err(e) = r {
        tracing::debug!("selection sync ({sync:?}) failed: {e}");
    }
}

/// Folder + selection + clicked item → target (and Explorer's selection synced).
fn target_at(view: &IFolderView2, source: ContextSource, pt: Option<POINT>) -> Result<ContextTarget, String> {
    let dir = folder_path(view).ok_or("not a file-system folder")?;
    let selected = selected_paths(view);
    let hit = pt.map_or(ClickHit::Unknown, |pt| click_hit(view, &dir, pt, &selected));
    tracing::debug!("right-click hit {hit:?} ({} selected)", selected.len());
    apply_selection(view, selection_sync(&selected, &hit));
    merge_click(dir, selected, hit, source)
}

/// Explorer window `cabinet` (top-level `CabinetWClass`), clicked at `hit` / `pt` (physical).
/// Errors for non-filesystem views (This PC, Home, Gallery…) or virtual items →
/// caller falls back to the native menu.
pub fn resolve_explorer_context(cabinet: isize, hit: isize, pt: (i32, i32)) -> Result<ContextTarget, String> {
    let started = Instant::now();
    let pt = Some(POINT { x: pt.0, y: pt.1 });
    let view = explorer_view(cabinet, hit)?;
    let t = target_at(&view, ContextSource::Explorer, pt)?;
    tracing::debug!("explorer context resolved in {:?}", started.elapsed());
    Ok(t)
}

/// The view of Explorer window `cabinet` whose `SHELLDLL_DefView` contains
/// `hit` (else its visible tab: Win11 tabs share one top-level window).
fn explorer_view(cabinet: isize, hit: isize) -> Result<IFolderView2, String> {
    explorer_browser_view(cabinet, hit).map(|(_, v)| v)
}

/// v4.2: the browser + view of the tab whose `SHELLDLL_DefView` contains `hit`.
fn explorer_browser_view(cabinet: isize, hit: isize) -> Result<(IShellBrowser, IFolderView2), String> {
    let defview = defview_of(hit);
    let windows = shell_windows()?;
    // SAFETY: STA COM calls.
    let count = unsafe { windows.Count() }.map_err(|e| format!("IShellWindows::Count: {e}"))?;
    let mut fallback: Option<(IShellBrowser, IFolderView2)> = None;
    for i in 0..count {
        // SAFETY: as above.
        let Ok(disp) = (unsafe { windows.Item(&VARIANT::from(i)) }) else { continue };
        // SAFETY: as above.
        let top = disp.cast::<IWebBrowserApp>().ok().and_then(|b| unsafe { b.HWND() }.ok()).map(|h| h.0).unwrap_or(0);
        if top != cabinet {
            continue;
        }
        let Some((browser, view, view_hwnd)) = browser_view_of(&disp) else { continue };
        if defview != 0 && view_hwnd == defview {
            return Ok((browser, view));
        }
        // SAFETY: plain visibility query.
        if fallback.is_none() && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(crate::win32::util::hwnd_from(view_hwnd)) }.as_bool() {
            fallback = Some((browser, view));
        }
    }
    fallback.ok_or_else(|| "Explorer window not found in IShellWindows".into())
}

/// v4.2: navigate the clicked Explorer tab up one level in place
/// (`IShellBrowser::BrowseObject(NULL, SBSP_PARENT | SBSP_SAMEBROWSER)`).
pub fn browse_parent(cabinet: isize, hit: isize) -> Result<(), String> {
    use windows::Win32::UI::Shell::{SBSP_PARENT, SBSP_SAMEBROWSER};
    let (browser, _) = explorer_browser_view(cabinet, hit)?;
    // SAFETY: STA COM call; a null PIDL is what SBSP_PARENT expects.
    unsafe { browser.BrowseObject(std::ptr::null(), SBSP_PARENT | SBSP_SAMEBROWSER) }.map_err(|e| format!("BrowseObject(SBSP_PARENT): {e}"))
}

/// v4.2: the MSAA role exactly under `pt` (no walk to parents); `None` = MSAA failed.
pub fn hit_role(pt: (i32, i32)) -> Option<u32> {
    let mut acc: Option<IAccessible> = None;
    let mut child = VARIANT::default();
    // SAFETY: out-params owned here; COM is initialised on this STA (cross-process MSAA).
    unsafe {
        AccessibleObjectFromPoint(POINT { x: pt.0, y: pt.1 }, &mut acc, &mut child).ok()?;
        let acc = acc?;
        acc.get_accRole(&child).ok().and_then(|r| i32::try_from(&r).ok()).map(|r| r as u32)
    }
}

/// v4.2-Step 2: what QuickLook previews and can step through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickLookSelection {
    /// The focused selected item, else the first selected one.
    pub selected: String,
    /// Every file-system item of the view in its display order.
    pub siblings: Vec<String>,
}

/// Upper bound of view items read for QuickLook's sibling walk.
const QL_SCAN: i32 = 20_000;

/// v4.2-Step 2 (`fluent-ctx` STA): the selection of the Explorer tab whose view
/// holds `focus` (else its visible tab), or of the desktop. `Ok(None)` = nothing
/// selected (or only virtual items).
pub fn resolve_quicklook_selection(fg: isize, focus: isize) -> Result<Option<QuickLookSelection>, String> {
    let view = if crate::win32::util::class_name(crate::win32::util::hwnd_from(fg)) == "CabinetWClass" {
        explorer_view(fg, focus)?
    } else {
        desktop_view().ok_or("desktop view unavailable")?
    };
    let selected = selected_paths(&view);
    if selected.is_empty() {
        return Ok(None);
    }
    // SAFETY: STA COM calls; strings freed by take_co_str.
    let (focused, siblings) = unsafe {
        let focused = view.GetFocusedItem().ok().and_then(|i| view.GetItem::<IShellItem>(i).ok()).and_then(|it| item_fs_path(&it));
        let n = view.ItemCount(SVGIO_ALLVIEW).unwrap_or(0).min(QL_SCAN);
        let siblings: Vec<String> = (0..n).filter_map(|i| view.GetItem::<IShellItem>(i).ok()).filter_map(|it| item_fs_path(&it)).collect();
        (focused, siblings)
    };
    let primary = focused.filter(|f| selected.iter().any(|s| same_path(s, f))).unwrap_or_else(|| selected[0].clone());
    let siblings = if siblings.iter().any(|s| same_path(s, &primary)) {
        siblings
    } else {
        Path::new(&primary).parent().map(crate::quicklook::siblings_from_disk).unwrap_or_default()
    };
    Ok(Some(QuickLookSelection { selected: primary, siblings }))
}

/// The desktop's icon view (`FindWindowSW(SWC_DESKTOP)`).
fn desktop_view() -> Option<IFolderView2> {
    let windows = shell_windows().ok()?;
    let loc = VARIANT::from(0i32); // CSIDL_DESKTOP
    let mut hwnd = 0i32;
    // SAFETY: STA COM call with valid VARIANT pointers.
    let disp = unsafe { windows.FindWindowSW(&loc, &VARIANT::default(), SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH) }.ok()?;
    view_of(&disp).map(|(v, _)| v)
}

/// How [`select_and_rename_new_item`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewItemRename {
    /// Inline rename entered (`SVSI_EDIT`) on this attempt.
    Editing(u32),
    /// Selected, but `SVSI_EDIT` failed: press F2 on this window.
    SelectedNeedsF2(isize),
    /// The view never listed the item (or no view): nothing selected.
    NotFound,
}

pub const NEW_ITEM_ATTEMPTS: u32 = 10;
pub const NEW_ITEM_POLL: Duration = Duration::from_millis(65);

/// v3.4 (`fluent-ctx` STA): selects the just-created `created_path` in the
/// clicked Explorer view / the desktop and enters inline rename. Polls up to
/// [`NEW_ITEM_ATTEMPTS`] × [`NEW_ITEM_POLL`] for Explorer to list the item,
/// stopping at the first attempt that selects it (~650 ms at most).
pub fn select_and_rename_new_item(hit: isize, source: ContextSource, created_path: &str) -> NewItemRename {
    use windows::Win32::UI::Shell::{SVSI_EDIT, SVSI_ENSUREVISIBLE};
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, SetForegroundWindow, GA_ROOT};
    let view = match source {
        ContextSource::Desktop => desktop_view(),
        ContextSource::Explorer => {
            // SAFETY: plain ancestor walk.
            let cabinet = hwnd_raw(unsafe { GetAncestor(crate::win32::util::hwnd_from(hit), GA_ROOT) });
            explorer_view(cabinet, hit).map_err(|e| tracing::debug!("new item rename: {e}")).ok()
        }
    };
    let Some(view) = view else { return NewItemRename::NotFound };
    let Ok(sv) = view.cast::<IShellView>() else { return NewItemRename::NotFound };
    let w = WideString::new(created_path);
    let mut pidl = std::ptr::null_mut();
    // SAFETY: STA COM call; the PIDL is owned by OwnedPidl below.
    if let Err(e) = unsafe { SHParseDisplayName(w.pcwstr(), None, &mut pidl, 0, None) } {
        tracing::debug!("new item rename: SHParseDisplayName failed: {e}");
        return NewItemRename::NotFound;
    }
    let owned = OwnedPidl(pidl);
    // SAFETY: points into `owned`, which outlives every use below.
    let child = unsafe { ILFindLastID(owned.0) };
    let select = (SVSI_SELECT.0 | SVSI_DESELECTOTHERS.0 | SVSI_FOCUSED.0 | SVSI_ENSUREVISIBLE.0) as u32;
    // SAFETY: STA COM call on our own view proxy.
    let view_hwnd = unsafe { sv.GetWindow() }.map(hwnd_raw).unwrap_or(hit);
    for attempt in 1..=NEW_ITEM_ATTEMPTS {
        // SAFETY: STA COM call; `child` is valid (see above).
        let selected = unsafe { sv.SelectItem(child, select) }.is_ok() && selected_paths(&view).iter().any(|p| same_path(p, created_path));
        if selected {
            // SAFETY: activation of the view's top-level window (we just had the foreground) + rename.
            let edit = unsafe {
                let _ = SetForegroundWindow(GetAncestor(crate::win32::util::hwnd_from(view_hwnd), GA_ROOT));
                sv.SelectItem(child, select | SVSI_EDIT.0 as u32)
            };
            return match edit {
                Ok(()) => NewItemRename::Editing(attempt),
                Err(e) => {
                    tracing::debug!("SVSI_EDIT failed ({e}); falling back to F2");
                    NewItemRename::SelectedNeedsF2(view_hwnd)
                }
            };
        }
        if attempt < NEW_ITEM_ATTEMPTS {
            std::thread::sleep(NEW_ITEM_POLL);
        }
    }
    NewItemRename::NotFound
}

/// Desktop right-click at `pt` on `hit`: the clicked / selected native icons
/// (when the icon list view is visible) or the empty desktop.
pub fn resolve_desktop_context(desktop_dir: &Path, hit: isize, pt: (i32, i32)) -> Result<ContextTarget, String> {
    let dir = desktop_dir.to_string_lossy().into_owned();
    let empty = || Ok(ContextTarget::DesktopEmpty { dir: dir.clone() });
    // v4-Step 1: icons hidden → always the bare wallpaper (a selection made
    // before hiding must not turn it into a file menu).
    if !crate::win32::desktop_icons::is_visible() {
        return empty();
    }
    let Some(view) = desktop_view() else { return empty() };
    let h = crate::win32::util::hwnd_from(hit);
    // SAFETY: plain visibility query.
    let icons_visible = crate::win32::util::class_name(h) == "SysListView32" && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(h) }.as_bool();
    let selected = selected_paths(&view);
    let click = if icons_visible { click_hit(&view, &dir, POINT { x: pt.0, y: pt.1 }, &selected) } else { ClickHit::Unknown };
    tracing::debug!("desktop right-click hit {click:?} ({} selected)", selected.len());
    apply_selection(&view, selection_sync(&selected, &click));
    match merge_click(dir.clone(), selected, click, ContextSource::Desktop)? {
        ContextTarget::EmptyDir { .. } => empty(),
        t => Ok(t),
    }
}

// ───────────────────────────── installed image editors ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorCandidate {
    pub id: String,
    pub ui_name: String,
    /// `IAssocHandler::GetName` (exe path or AUMID).
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorInfo {
    pub id: String,
    pub name: String,
    /// `http://fluent-asset.localhost/icon/…` once extracted.
    pub icon: Option<String>,
}

const BROWSERS: &[&str] = &["edge", "chrome", "firefox", "brave", "opera", "vivaldi", "internet explorer", "arc"];
/// Dedicated editors first, in this order; then viewers/capture tools.
const EDITOR_RANK: &[&str] = &[
    "photoshop", "affinity", "gimp", "krita", "paint.net", "clip studio", "lightroom", "illustrator", "inkscape", "pixelmator", "photopea",
    "corel", "paintshop", "xnview", "irfanview", "paint", "photos", "snipping tool", "photo viewer",
];

/// Code / text editors that register for images but are not image editors.
const NON_IMAGE_EDITORS: &[&str] = &["visual studio", "notepad", "sublime", "vim", "word", "wordpad"];

pub fn is_browser(ui_name: &str) -> bool {
    let n = ui_name.to_lowercase();
    BROWSERS.iter().any(|b| n.contains(b))
}

/// Lower is better: dedicated editors < known viewers < unknown apps < browsers.
pub fn editor_rank(ui_name: &str) -> usize {
    let n = ui_name.to_lowercase();
    if is_browser(&n) {
        return 1000;
    }
    if NON_IMAGE_EDITORS.iter().any(|k| n.contains(k)) {
        return 900;
    }
    EDITOR_RANK.iter().position(|k| n.contains(k)).unwrap_or(500)
}

/// De-duplicates (by id and by display name), ranks, drops browsers when 3+
/// real image apps exist and keeps the top [`MAX_EDITORS`].
pub fn rank_editors(cands: Vec<EditorCandidate>) -> Vec<EditorCandidate> {
    let mut seen_ids = std::collections::HashSet::new();
    let mut seen_names = std::collections::HashSet::new();
    let mut out: Vec<EditorCandidate> = cands
        .into_iter()
        .filter(|c| !c.ui_name.trim().is_empty())
        .filter(|c| seen_ids.insert(c.id.clone()) && seen_names.insert(c.ui_name.trim().to_lowercase()))
        .collect();
    out.sort_by_key(|c| editor_rank(&c.ui_name)); // stable: keeps the shell's order within a tier
    if out.iter().filter(|c| !is_browser(&c.ui_name)).count() >= 3 {
        out.retain(|c| !is_browser(&c.ui_name));
    }
    out.truncate(MAX_EDITORS);
    out
}

/// Icon identity for a handler: AUMID (`Pkg_hash!App`) or an executable path.
pub fn editor_identity(name: &str, icon_location: &str) -> Option<AppIdentity> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".exe") && Path::new(name).is_absolute() {
        return Some(AppIdentity::new(None, Some(name)));
    }
    if name.contains('!') && !name.contains('\\') {
        return Some(AppIdentity::new(Some(name), None));
    }
    let icon = icon_location.trim_start_matches('@').split(',').next().unwrap_or("").trim_matches('"');
    (icon.to_ascii_lowercase().ends_with(".exe") && Path::new(icon).is_absolute()).then(|| AppIdentity::new(None, Some(icon)))
}

struct Handler {
    cand: EditorCandidate,
    identity: Option<AppIdentity>,
    com: IAssocHandler,
}

thread_local! {
    /// Lives on `fluent-ctx` only (COM objects are apartment-bound).
    static EDITORS: RefCell<HashMap<String, (Instant, Vec<Handler>)>> = RefCell::new(HashMap::new());
}

fn enumerate_handlers(ext: &str) -> Vec<Handler> {
    let wide = WideString::new(&format!(".{ext}"));
    // SAFETY: STA COM enumeration; strings freed by take_co_str.
    let Ok(en) = (unsafe { SHAssocEnumHandlers(wide.pcwstr(), ASSOC_FILTER_RECOMMENDED) }) else { return Vec::new() };
    let mut all = Vec::new();
    for _ in 0..64 {
        let mut slot: [Option<IAssocHandler>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: one-element out array.
        if unsafe { en.Next(&mut slot, Some(&mut fetched)) }.is_err() || fetched == 0 {
            break;
        }
        let Some(h) = slot[0].take() else { break };
        // SAFETY: STA COM calls on the handler.
        let (name, ui_name, icon) = unsafe {
            let name = h.GetName().map(take_co_str).unwrap_or_default();
            let ui = h.GetUIName().map(take_co_str).unwrap_or_default();
            let mut loc = PWSTR::null();
            let mut idx = 0i32;
            let icon = if h.GetIconLocation(&mut loc, &mut idx).is_ok() { take_co_str(loc) } else { String::new() };
            (name, ui, icon)
        };
        let identity = editor_identity(&name, &icon);
        let id = identity.as_ref().and_then(|i| i.key()).map(|k| k.id()).unwrap_or_else(|| format!("{:016x}", fnv1a64(name.to_lowercase().as_bytes())));
        all.push(Handler { cand: EditorCandidate { id, ui_name, name }, identity, com: h });
    }
    let ranked = rank_editors(all.iter().map(|h| h.cand.clone()).collect());
    let mut by_id: HashMap<String, Handler> = all.into_iter().map(|h| (h.cand.id.clone(), h)).collect();
    ranked.iter().filter_map(|c| by_id.remove(&c.id)).collect()
}

fn info(h: &Handler) -> EditorInfo {
    let icon = crate::win32::icons::cache().asset_for(&h.cand.id).map(|a| format!("http://fluent-asset.localhost/icon/{a}"));
    EditorInfo { id: h.cand.id.clone(), name: h.cand.ui_name.clone(), icon }
}

fn with_editors<R>(ext: &str, f: impl FnOnce(&[Handler]) -> R) -> R {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    EDITORS.with(|cell| {
        let mut map = cell.borrow_mut();
        let fresh = map.get(&ext).is_some_and(|(at, _)| at.elapsed() < EDITOR_TTL);
        if !fresh {
            let handlers = enumerate_handlers(&ext);
            for h in &handlers {
                if let Some(identity) = h.identity.clone() {
                    crate::win32::icons::request(crate::win32::icons::IconRequest { id: h.cand.id.clone(), identity, pid: None });
                }
            }
            map.insert(ext.clone(), (Instant::now(), handlers));
        }
        f(map.get(&ext).map(|(_, v)| v.as_slice()).unwrap_or(&[]))
    })
}

/// Ranked installed editors for `ext` (context STA only).
pub fn discover_image_editors(ext: &str) -> Vec<EditorInfo> {
    with_editors(ext, |hs| hs.iter().map(info).collect())
}

/// Opens `path` with the handler `editor_id` (context STA only).
pub fn open_with_editor(path: &str, editor_id: &str) -> Result<(), String> {
    let ext = ext_lower(path);
    with_editors(&ext, |hs| {
        let h = hs.iter().find(|h| h.cand.id == editor_id).ok_or("that editor is no longer registered")?;
        let wide = WideString::new(path);
        // SAFETY: STA COM calls; the data object describes exactly this file.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(wide.pcwstr(), None).map_err(|e| format!("{path}: {e}"))?;
            let data: IDataObject = item.BindToHandler(None, &BHID_DataObject).map_err(|e| format!("data object: {e}"))?;
            h.com.Invoke(&data).map_err(|e| format!("{} failed to start: {e}", h.cand.ui_name))?;
        }
        tracing::info!("opened {} in {}", Path::new(path).file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), h.cand.ui_name);
        Ok(())
    })
}

/// Startup probe: logs the editors found for `.png` / `.jpg` and warms their icons.
pub fn log_installed_editors() {
    post(|| {
        let started = Instant::now();
        let names = |v: Vec<EditorInfo>| v.into_iter().map(|e| e.name).collect::<Vec<_>>();
        let png = names(discover_image_editors("png"));
        let jpg = names(discover_image_editors("jpg"));
        let mut uniq: Vec<String> = Vec::new();
        for n in png.iter().chain(jpg.iter()) {
            if !uniq.contains(n) {
                uniq.push(n.clone());
            }
        }
        tracing::info!(
            "installed image editors: {} found in {} ms (.png: {}; .jpg: {})",
            uniq.len(),
            started.elapsed().as_millis(),
            png.join(", "),
            jpg.join(", ")
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(n: &str, d: bool) -> (String, bool) {
        (n.to_string(), d)
    }

    #[test]
    fn file_kind_classifier() {
        assert_eq!(classify(&[]), FileKind::Empty);
        assert_eq!(classify(&[e("Projects", true)]), FileKind::Folder);
        assert_eq!(classify(&[e("Shot.PNG", false)]), FileKind::Image);
        assert_eq!(classify(&[e("photo.jpeg", false)]), FileKind::Image);
        assert_eq!(classify(&[e("pack.zip", false)]), FileKind::Archive);
        assert_eq!(classify(&[e("src.tar.gz", false)]), FileKind::Archive);
        assert_eq!(classify(&[e("notes.md", false)]), FileKind::Text);
        assert_eq!(classify(&[e(".gitignore", false)]), FileKind::Text);
        assert_eq!(classify(&[e("setup.exe", false)]), FileKind::Other);
        assert_eq!(classify(&[e("README", false)]), FileKind::Other);
        assert_eq!(classify(&[e("a.png", false), e("b.png", false)]), FileKind::Multi);
        assert_eq!(classify(&[e("dir", true), e("b.txt", false)]), FileKind::Multi);
        // A folder named like an image is still a folder.
        assert_eq!(classify(&[e("holiday.png", true)]), FileKind::Folder);
    }

    fn c(id: &str, ui: &str) -> EditorCandidate {
        EditorCandidate { id: id.into(), ui_name: ui.into(), name: format!("{ui}.exe") }
    }

    #[test]
    fn editors_are_ranked_deduplicated_and_capped() {
        let ranked = rank_editors(vec![
            c("1", "Microsoft Edge"),
            c("2", "Photos"),
            c("3", "Paint"),
            c("4", "Adobe Photoshop 2025"),
            c("5", "Snipping Tool"),
            c("6", "GIMP 2.10"),
            c("7", "paint"), // duplicate display name (case-insensitive)
            c("3", "Paint (other entry)"), // duplicate id
            c("8", "Google Chrome"),
            c("9", ""),     // nameless handler
            c("10", "Krita"),
            c("11", "Some Viewer"),
            c("12", "Visual Studio Code"),
        ]);
        let names: Vec<&str> = ranked.iter().map(|c| c.ui_name.as_str()).collect();
        assert_eq!(names, vec!["Adobe Photoshop 2025", "GIMP 2.10", "Krita", "Paint", "Photos", "Snipping Tool"]);
        assert!(ranked.len() <= MAX_EDITORS);
    }

    #[test]
    fn browsers_survive_only_when_few_real_apps_exist() {
        let ranked = rank_editors(vec![c("1", "Microsoft Edge"), c("2", "Paint")]);
        assert_eq!(ranked.iter().map(|c| c.ui_name.as_str()).collect::<Vec<_>>(), vec!["Paint", "Microsoft Edge"]);
        let ranked = rank_editors(vec![c("1", "Microsoft Edge"), c("2", "Paint"), c("3", "Photos"), c("4", "Snipping Tool")]);
        assert!(ranked.iter().all(|c| !is_browser(&c.ui_name)));
    }

    #[test]
    fn editor_identities() {
        let id = editor_identity(r"C:\Program Files\GIMP 2\bin\gimp-2.10.exe", "").unwrap();
        assert!(id.path.is_some() && id.aumid.is_none());
        let id = editor_identity("Microsoft.Paint_8wekyb3d8bbwe!App", "@{Microsoft.Paint_11.2410.28.0_x64__8wekyb3d8bbwe?ms-resource://x}").unwrap();
        assert_eq!(id.aumid.as_deref(), Some("microsoft.paint_8wekyb3d8bbwe!app"));
        let id = editor_identity("Paint.NET.1", r#""C:\Program Files\paint.net\paintdotnet.exe",0"#).unwrap();
        assert_eq!(id.path.as_deref(), Some(r"c:\program files\paint.net\paintdotnet.exe"));
        assert!(editor_identity("SomeProgId", "").is_none());
    }

    #[test]
    fn clicked_item_merges_with_the_selection() {
        let dir = r"C:\w".to_string();
        let sel = vec![r"C:\w\a.png".to_string(), r"C:\w\b.png".to_string()];
        let src = ContextSource::Explorer;
        // Clicked item already in the multi-selection → keep all of it (case-insensitive).
        let t = merge_click(dir.clone(), sel.clone(), ClickHit::Item(r"c:\W\B.PNG".into()), src.clone()).unwrap();
        assert_eq!(t.paths(), sel.as_slice());
        assert_eq!(selection_sync(&sel, &ClickHit::Item(r"C:\w\b.png".into())), None, "Explorer's selection stays");
        // Clicked item outside the selection → only that item.
        let t = merge_click(dir.clone(), sel.clone(), ClickHit::Item(r"C:\w\c.txt".into()), src.clone()).unwrap();
        assert_eq!(t, ContextTarget::Files { paths: vec![r"C:\w\c.txt".into()], parent_dir: dir.clone(), source: src.clone() });
        assert_eq!(selection_sync(&sel, &ClickHit::Item(r"C:\w\c.txt".into())), Some(Some(r"C:\w\c.txt".into())));
        let t = merge_click(dir.clone(), vec![], ClickHit::Item(r"C:\w\c.txt".into()), src.clone()).unwrap();
        assert_eq!(t.paths(), [r"C:\w\c.txt".to_string()]);
        // Empty space → the folder, even with a selection (which is cleared).
        assert_eq!(merge_click(dir.clone(), sel.clone(), ClickHit::Empty, src.clone()).unwrap(), ContextTarget::EmptyDir { dir: dir.clone(), source: src.clone() });
        assert_eq!(selection_sync(&sel, &ClickHit::Empty), Some(None));
        assert_eq!(selection_sync(&[], &ClickHit::Empty), None);
        // Virtual items (This PC, Recycle Bin) → native menu.
        assert!(merge_click(dir.clone(), sel.clone(), ClickHit::Virtual, src.clone()).is_err());
        // Unknown → the selection, else the folder.
        assert_eq!(merge_click(dir.clone(), sel.clone(), ClickHit::Unknown, src.clone()).unwrap().paths(), sel.as_slice());
        assert!(matches!(merge_click(dir, vec![], ClickHit::Unknown, src).unwrap(), ContextTarget::EmptyDir { .. }));
    }

    #[test]
    fn targets_expose_dir_and_paths() {
        let t = ContextTarget::Files { paths: vec![r"C:\a\b.png".into()], parent_dir: r"C:\a".into(), source: ContextSource::Explorer };
        assert_eq!(t.dir(), r"C:\a");
        assert_eq!(t.paths().len(), 1);
        let json = serde_json::to_value(&t).unwrap();
        assert_eq!(json["type"], "files");
        assert_eq!(json["parentDir"], r"C:\a");
        assert_eq!(json["source"]["type"], "explorer");
        let s = serde_json::to_value(ContextTarget::EmptyDir { dir: "D".into(), source: ContextSource::Desktop }).unwrap();
        assert_eq!(s["source"]["type"], "desktop");
        assert!(ContextTarget::DesktopEmpty { dir: "x".into() }.paths().is_empty());
    }

    #[test]
    fn play_in_mini_player_detection() {
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        use crate::drawer_config::PlayerConfig;
        let on = PlayerConfig::default();
        let disabled = PlayerConfig { enabled: false, ..Default::default() };
        let hidden = PlayerConfig { show_in_context_menu: false, ..Default::default() };
        assert!(!can_play_in_mini_player(&hidden, &v(&[r"C:\Music\Song.mp3"])), "context-menu switch off");
        assert!(!can_play_in_mini_player(&PlayerConfig { enabled: false, show_in_context_menu: false, ..Default::default() }, &v(&[r"C:\Music\Song.mp3"])));
        assert!(can_play_in_mini_player(&on, &v(&[r"C:\Music\Song.mp3"])), "audio");
        assert!(can_play_in_mini_player(&on, &v(&[r"C:\Videos\Lecture 01.MP4"])), "video");
        assert!(can_play_in_mini_player(&on, &v(&[r"C:\a\notes.txt", r"C:\a\b.flac", r"C:\a\c.png"])), "mixed multi-select");
        assert!(!can_play_in_mini_player(&on, &v(&[r"C:\a\notes.txt", r"C:\a\c.png", r"C:\a\d.mkv"])), "no supported media");
        assert!(!can_play_in_mini_player(&on, &[]), "empty area");
        assert!(!can_play_in_mini_player(&disabled, &v(&[r"C:\Music\Song.mp3"])), "player disabled");
        assert_eq!(media_paths(&v(&[r"C:\a\x.txt", r"C:\a\y.opus", r"C:\a\z.webm"])), v(&[r"C:\a\y.opus", r"C:\a\z.webm"]));
        assert!(!is_media_file_name(r"C:\a\Song.mp3.lnk"), "a shortcut is not media");
        assert_eq!(kind_of_file("Song.mp3"), FileKind::Other, "media keeps the generic file kind");
    }
}
