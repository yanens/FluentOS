//! v4-Step 2: event-driven top-level window tracker for the full taskbar surface.
//!
//! `SetWinEventHook` (out-of-context, skipping our own process) on the
//! `fluent-taskbar` thread → a 35 ms coalescing thread timer → one refresh on the
//! shared STA worker (`EnumWindows` + the Alt+Tab filter + AUMID / exe identity,
//! cached per HWND) → [`merge_taskbar_items`] with the taskbar pins and the app
//! catalog → [`snapshot`]; a change re-places the bar. No polling anywhere.

use crate::app_key::{display_name_from_path, AppIdentity};
use crate::state::{self, lock};
use crate::win32::app_catalog::{self, AppKind, CatalogApp};
use crate::win32::icons::{self, IconRequest};
use crate::win32::running_windows::{identity_of, switchable_pid, top_level_windows};
use crate::win32::util::{hwnd_from, window_title};
use crate::win32::{app_drawer, taskbar_bar};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetDesktopWindow, GetForegroundWindow, IsIconic, KillTimer, SetTimer, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, GA_PARENT, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

/// Event storms (a window opening fires CREATE / SHOW / NAMECHANGE / FOREGROUND)
/// coalesce into one refresh.
pub const COALESCE_MS: u32 = 35;

/// A switchable top-level window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedWindow {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub aumid: Option<String>,
    pub exe: Option<String>,
    pub minimized: bool,
    pub active: bool,
}

/// One slot of the taskbar's app island: a pinned app and / or a running app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskbarAppItem {
    /// Stable key: `app:{catalog id}`, else the window identity's key.
    pub key: String,
    pub catalog_id: Option<String>,
    pub name: String,
    pub pinned: bool,
    /// Sorted by HWND (stable cycling order).
    pub windows: Vec<TrackedWindow>,
    pub active: bool,
    pub identity: AppIdentity,
    pub pid: Option<u32>,
    /// A click with no window can start it (catalog app or a known exe).
    pub launchable: bool,
}

impl TaskbarAppItem {
    /// The icon-cache id: the catalog id, else the item key.
    pub fn icon_id(&self) -> &str {
        self.catalog_id.as_deref().unwrap_or(&self.key)
    }
}

/// How `app` may claim `w` — the drawer's running-dot rule: an exact AUMID,
/// else the exe for non-Store apps (browsers stamp per-profile AUMIDs);
/// system tools only as plain executables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    Aumid,
    Exe,
}

/// v4.1-Polish 3: a shortcut that opens a folder through `explorer.exe <path>`
/// (e.g. Windows Kits → `explorer.exe "D:\Windows Kits\10"`).
pub fn is_explorer_folder_shortcut(app: &CatalogApp) -> bool {
    let explorer = app.exe_path.as_deref().is_some_and(|p| {
        let file = p.rsplit(['\\', '/']).next().unwrap_or(p);
        file.eq_ignore_ascii_case("explorer.exe")
    });
    explorer && app.args.as_deref().is_some_and(|a| !a.trim().is_empty())
}

fn claim(app: &CatalogApp, w: &TrackedWindow) -> Option<Claim> {
    // Folder shortcuts never own the running File Explorer windows (their
    // "New window" would reopen that folder and their name would label Explorer).
    if is_explorer_folder_shortcut(app) {
        return None;
    }
    if app.kind == AppKind::System && (app.args.is_some() || !app.exe_path.as_deref().is_some_and(|e| e.to_ascii_lowercase().ends_with(".exe"))) {
        return None;
    }
    let aumid = app.aumid.as_deref().and_then(crate::app_key::canonical_aumid);
    if aumid.is_some() && aumid == w.aumid {
        return Some(Claim::Aumid);
    }
    (app.kind != AppKind::Uwp && w.exe.as_deref().is_some_and(|e| app_catalog::exe_matches(app, e))).then_some(Claim::Exe)
}

/// Exact AUMID (pinned, then catalog) beats an exe match (pinned, then catalog).
fn owner<'a>(pinned: &[&'a CatalogApp], catalog: &'a [CatalogApp], w: &TrackedWindow) -> Option<&'a CatalogApp> {
    [Claim::Aumid, Claim::Exe]
        .into_iter()
        .find_map(|c| pinned.iter().copied().find(|a| claim(a, w) == Some(c)).or_else(|| catalog.iter().find(|a| claim(a, w) == Some(c))))
}

/// Pure: pinned items first (pin order; ids missing from the catalog are
/// skipped), then running unpinned apps in stable first-seen order (`prev_keys`
/// is the previous result's key order; new apps append in window order).
/// A window goes to the first matching pinned app, else the first matching
/// catalog app, else an ad-hoc item keyed by its canonical AUMID / exe.
pub fn merge_taskbar_items(pinned_ids: &[String], catalog_apps: &[CatalogApp], running_windows: &[TrackedWindow], prev_keys: &[String]) -> Vec<TaskbarAppItem> {
    let by_id: HashMap<&str, &CatalogApp> = catalog_apps.iter().map(|a| (a.id.as_str(), a)).collect();
    let pinned: Vec<&CatalogApp> = {
        let mut seen = HashSet::new();
        pinned_ids.iter().filter(|id| seen.insert(id.as_str())).filter_map(|id| by_id.get(id.as_str()).copied()).collect()
    };
    let mut items: Vec<TaskbarAppItem> = pinned.iter().map(|a| catalog_item(a, true)).collect();
    let mut index: HashMap<String, usize> = items.iter().enumerate().map(|(i, it)| (it.key.clone(), i)).collect();
    let mut running_order: Vec<String> = Vec::new();
    for w in running_windows {
        let app = owner(&pinned, catalog_apps, w);
        let key = match app {
            Some(a) => format!("app:{}", a.id),
            None => AppIdentity::new(w.aumid.as_deref(), w.exe.as_deref()).key().map_or_else(|| format!("hwnd:{:x}", w.hwnd), |k| k.as_str().to_string()),
        };
        let i = match index.get(&key) {
            Some(&i) => i,
            None => {
                let item = match app {
                    Some(a) => catalog_item(a, false),
                    None => adhoc_item(&key, w),
                };
                items.push(item);
                index.insert(key.clone(), items.len() - 1);
                items.len() - 1
            }
        };
        if !items[i].pinned && !running_order.contains(&key) {
            running_order.push(key);
        }
        let it = &mut items[i];
        it.active |= w.active;
        it.pid.get_or_insert(w.pid);
        it.windows.push(w.clone());
    }
    for it in &mut items {
        it.windows.sort_by_key(|w| w.hwnd);
    }
    let n_pinned = pinned.len();
    let mut tail: Vec<TaskbarAppItem> = items.split_off(n_pinned);
    let rank = |k: &str| prev_keys.iter().position(|p| p == k).unwrap_or(usize::MAX);
    let seen_at = |k: &str| running_order.iter().position(|p| p == k).unwrap_or(usize::MAX);
    tail.sort_by_key(|it| (rank(&it.key), seen_at(&it.key)));
    items.extend(tail);
    items
}

fn catalog_item(a: &CatalogApp, pinned: bool) -> TaskbarAppItem {
    TaskbarAppItem {
        key: format!("app:{}", a.id),
        catalog_id: Some(a.id.clone()),
        name: a.name.clone(),
        pinned,
        windows: Vec::new(),
        active: false,
        identity: a.identity(),
        pid: None,
        launchable: true,
    }
}

fn adhoc_item(key: &str, w: &TrackedWindow) -> TaskbarAppItem {
    let name = w.exe.as_deref().map(display_name_from_path).filter(|n| !n.is_empty()).unwrap_or_else(|| w.title.clone());
    TaskbarAppItem {
        key: key.to_string(),
        catalog_id: None,
        name,
        pinned: false,
        windows: Vec::new(),
        active: false,
        identity: AppIdentity::new(w.aumid.as_deref(), w.exe.as_deref()),
        pid: None,
        launchable: w.exe.as_deref().is_some_and(|e| e.ends_with(".exe")) && w.aumid.is_none(),
    }
}

// ───────────────────────────── live state ─────────────────────────────

static ITEMS: Mutex<Option<Arc<Vec<TaskbarAppItem>>>> = Mutex::new(None);
/// HWNDs of the last refresh (DESTROY / NAMECHANGE of untracked windows are ignored).
static KNOWN: Mutex<Option<HashSet<isize>>> = Mutex::new(None);
/// `(pid, aumid, exe)` of a window.
type Identity = (u32, Option<String>, Option<String>);
/// Per-HWND identity: AUMID / exe lookups only for new windows.
static IDENTITY: Mutex<Option<HashMap<isize, Identity>>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);
static AGAIN: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The pending coalescing timer on `fluent-taskbar` (0 = none).
    static TIMER: Cell<usize> = const { Cell::new(0) };
}

/// The current merged items (empty until the first refresh).
pub fn snapshot() -> Arc<Vec<TaskbarAppItem>> {
    lock(&ITEMS).clone().unwrap_or_default()
}

/// `fluent-taskbar`: installs the WinEvent hooks (returned for teardown) and
/// queues the first refresh.
pub fn install_hooks() -> Vec<HWINEVENTHOOK> {
    let ranges = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ];
    let hooks: Vec<HWINEVENTHOOK> = ranges
        .iter()
        // SAFETY: out-of-context hooks delivered through this thread's message pump.
        .map(|&(lo, hi)| unsafe { SetWinEventHook(lo, hi, None, Some(win_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) })
        .filter(|h| !h.0.is_null())
        .collect();
    tracing::info!("window tracker: {}/{} WinEvent hook(s) installed (out-of-context, {COALESCE_MS} ms coalescing)", hooks.len(), ranges.len());
    request_refresh();
    hooks
}

pub fn uninstall_hooks(hooks: Vec<HWINEVENTHOOK>) {
    for h in hooks {
        // SAFETY: our own hooks, on their owning thread.
        let _ = unsafe { UnhookWinEvent(h) };
    }
    TIMER.with(|t| {
        let id = t.replace(0);
        if id != 0 {
            // SAFETY: our own thread timer.
            let _ = unsafe { KillTimer(None, id) };
        }
    });
}

fn is_top_level(h: HWND) -> bool {
    // SAFETY: read-only query.
    unsafe { GetAncestor(h, GA_PARENT) == GetDesktopWindow() }
}

/// Pure pre-filter: whole-window events only (`OBJID_WINDOW`, `CHILDID_SELF`).
pub fn is_window_event(id_object: i32, id_child: i32, hwnd_null: bool) -> bool {
    id_object == 0 && id_child == 0 && !hwnd_null
}

unsafe extern "system" fn win_event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, id_object: i32, id_child: i32, _: u32, _: u32) {
    if !is_window_event(id_object, id_child, hwnd.0.is_null()) {
        return;
    }
    let raw = hwnd.0 as isize;
    let known = || lock(&KNOWN).as_ref().is_some_and(|k| k.contains(&raw));
    let relevant = match event {
        EVENT_OBJECT_DESTROY | EVENT_OBJECT_NAMECHANGE => known(),
        EVENT_SYSTEM_FOREGROUND => true,
        _ => known() || is_top_level(hwnd),
    };
    if relevant {
        schedule();
    }
}

/// `fluent-taskbar`: arms the coalescing timer unless one is pending.
fn schedule() {
    if TIMER.with(|t| t.get()) != 0 {
        return;
    }
    // SAFETY: a thread timer; WM_TIMER is dispatched to `on_timer` by this thread's pump.
    let id = unsafe { SetTimer(None, 0, COALESCE_MS, Some(on_timer)) };
    if id == 0 {
        request_refresh();
    } else {
        TIMER.with(|t| t.set(id));
    }
}

unsafe extern "system" fn on_timer(_: HWND, _: u32, id: usize, _: u32) {
    // SAFETY: our own thread timer.
    let _ = unsafe { KillTimer(None, id) };
    TIMER.with(|t| t.set(0));
    request_refresh();
}

/// Any thread: refresh on the STA worker (one at a time; a request during a
/// refresh runs one more afterwards).
pub fn request_refresh() {
    if BUSY.swap(true, Ordering::AcqRel) {
        AGAIN.store(true, Ordering::Release);
        return;
    }
    let Some(shared) = state::get() else {
        BUSY.store(false, Ordering::Release);
        return;
    };
    shared.sta.post(Box::new(|| {
        refresh();
        BUSY.store(false, Ordering::Release);
        if AGAIN.swap(false, Ordering::AcqRel) {
            request_refresh();
        }
    }));
}

/// STA: the current switchable windows (identity cached per HWND).
fn collect() -> Vec<TrackedWindow> {
    let own = std::process::id();
    // SAFETY: read-only query.
    let fg = unsafe { GetForegroundWindow() }.0 as isize;
    let mut cache = lock(&IDENTITY).take().unwrap_or_default();
    let mut next = HashMap::new();
    let mut out = Vec::new();
    for raw in top_level_windows() {
        let h = hwnd_from(raw);
        let Some(pid) = switchable_pid(h, own) else { continue };
        let (aumid, exe) = match cache.remove(&raw) {
            Some((p, a, e)) if p == pid => (a, e),
            _ => identity_of(h, pid),
        };
        next.insert(raw, (pid, aumid.clone(), exe.clone()));
        // SAFETY: read-only query.
        let minimized = unsafe { IsIconic(h) }.as_bool();
        out.push(TrackedWindow { hwnd: raw, pid, title: window_title(h), aumid, exe, minimized, active: raw == fg });
    }
    *lock(&IDENTITY) = Some(next);
    out
}

fn refresh() {
    let Some(shared) = state::get() else { return };
    let windows = collect();
    *lock(&KNOWN) = Some(windows.iter().map(|w| w.hwnd).collect());
    let cfg = shared.config();
    let apps = app_drawer::all_apps(&cfg);
    let prev = snapshot();
    let prev_keys: Vec<String> = prev.iter().map(|i| i.key.clone()).collect();
    let items = merge_taskbar_items(&cfg.taskbar_pinned_app_ids, &apps, &windows, &prev_keys);
    let cache = icons::cache();
    for it in &items {
        if cache.asset_for(it.icon_id()).is_none() {
            icons::request(IconRequest { id: it.icon_id().to_string(), identity: it.identity.clone(), pid: it.pid });
        }
    }
    if *prev != items {
        let running = items.iter().filter(|i| !i.windows.is_empty()).count();
        tracing::debug!("window tracker: {} item(s) ({} pinned, {running} running, {} window(s))", items.len(), items.iter().filter(|i| i.pinned).count(), windows.len());
        *lock(&ITEMS) = Some(Arc::new(items));
        taskbar_bar::request_place();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, kind: AppKind, exe: Option<&str>, aumid: Option<&str>) -> CatalogApp {
        CatalogApp {
            id: id.into(),
            name: id.to_uppercase(),
            kind,
            exe_path: exe.map(Into::into),
            args: None,
            working_dir: None,
            aumid: aumid.map(Into::into),
            lnk_path: None,
            keywords: Vec::new(),
            icon_source: None,
            added_ms: 0,
        }
    }

    fn win(hwnd: isize, exe: Option<&str>, aumid: Option<&str>, active: bool) -> TrackedWindow {
        TrackedWindow {
            hwnd,
            pid: hwnd as u32,
            title: format!("w{hwnd}"),
            aumid: aumid.map(|a| crate::app_key::canonical_aumid(a).unwrap()),
            exe: exe.map(|e| crate::app_key::canonical_path(e).unwrap()),
            minimized: false,
            active,
        }
    }

    #[test]
    fn v4_1_polish3_explorer_folder_shortcuts_never_claim_explorer() {
        let mut kits = app("kits", AppKind::Win32, Some(r"C:\Windows\explorer.exe"), None);
        kits.args = Some(r#""D:\Windows Kits\10""#.into());
        let plain = app("fe", AppKind::Win32, Some(r"C:\Windows\explorer.exe"), None);
        let by_aumid = app("fe-shell", AppKind::Shell, None, Some("Microsoft.Windows.Explorer"));
        let w = win(1, Some(r"C:\Windows\explorer.exe"), Some("Microsoft.Windows.Explorer"), true);
        assert!(is_explorer_folder_shortcut(&kits));
        assert!(!is_explorer_folder_shortcut(&plain));
        let mut blank = plain.clone();
        blank.args = Some("  ".into());
        assert!(!is_explorer_folder_shortcut(&blank), "blank args = plain Explorer");
        assert_eq!(claim(&kits, &w), None);
        assert_eq!(claim(&plain, &w), Some(Claim::Exe));
        assert_eq!(claim(&by_aumid, &w), Some(Claim::Aumid));
        // Kits listed first in the catalog still loses the window.
        let items = merge_taskbar_items(&[], &[kits.clone(), plain.clone()], std::slice::from_ref(&w), &[]);
        assert_eq!(keys(&items), vec!["app:fe"]);
        let items = merge_taskbar_items(&ids(&["kits"]), &[kits], &[w], &[]);
        assert_eq!(items.len(), 2, "the pinned Kits slot stays empty; Explorer gets its own slot");
        assert!(items[0].windows.is_empty() && items[1].name != "KITS");
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn keys(items: &[TaskbarAppItem]) -> Vec<&str> {
        items.iter().map(|i| i.key.as_str()).collect()
    }

    fn catalog() -> Vec<CatalogApp> {
        vec![
            app("code", AppKind::Win32, Some(r"C:\Apps\Code\Code.exe"), None),
            app("term", AppKind::Uwp, None, Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")),
            app("edge", AppKind::Win32, Some(r"C:\Edge\msedge.exe"), None),
            app("notepad", AppKind::Win32, Some(r"C:\Windows\notepad.exe"), None),
        ]
    }

    #[test]
    fn pinned_first_in_order_and_missing_pins_skipped() {
        let items = merge_taskbar_items(&ids(&["edge", "gone", "code", "edge"]), &catalog(), &[], &[]);
        assert_eq!(keys(&items), ["app:edge", "app:code"]);
        assert!(items.iter().all(|i| i.pinned && i.windows.is_empty() && i.launchable && !i.active));
    }

    #[test]
    fn windows_match_by_aumid_then_exe_and_group() {
        let w = [
            win(0x30, Some(r"c:\apps\code\code.exe"), None, false),
            win(0x10, Some(r"C:\Program Files\WindowsApps\wt.exe"), Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), true),
            win(0x20, Some(r"C:\Apps\Code\Code.exe"), None, false),
        ];
        let items = merge_taskbar_items(&ids(&["code"]), &catalog(), &w, &[]);
        assert_eq!(keys(&items), ["app:code", "app:term"]);
        assert_eq!(items[0].windows.iter().map(|w| w.hwnd).collect::<Vec<_>>(), [0x20, 0x30], "sorted by hwnd");
        assert!(items[0].pinned && !items[0].active);
        assert!(!items[1].pinned && items[1].active && items[1].windows.len() == 1);
        assert_eq!(items[1].pid, Some(0x10));
    }

    #[test]
    fn unmatched_windows_key_by_identity() {
        let w = [
            win(0x40, Some(r"C:\Tools\foo.exe"), None, false),
            win(0x41, Some(r"C:\Tools\foo.exe"), None, false),
            win(0x50, Some(r"C:\Other\bar.exe"), Some("Contoso.Bar"), false),
            win(0x60, None, None, false),
        ];
        let items = merge_taskbar_items(&[], &catalog(), &w, &[]);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].key, r"path:c:\tools\foo.exe");
        assert_eq!((items[0].name.as_str(), items[0].windows.len(), items[0].launchable), ("Foo", 2, true));
        assert!(items[1].key.starts_with("aumid:") && items[1].catalog_id.is_none() && !items[1].launchable);
        assert_eq!(items[1].name, "Bar");
        assert_eq!(items[2].key, "hwnd:60");
        assert_eq!(items[2].name, "w96");
    }

    #[test]
    fn per_profile_aumids_fall_back_to_exe_but_exact_aumids_win() {
        let mut cat = catalog();
        cat.push(app("pwa", AppKind::Win32, Some(r"C:\Edge\msedge.exe"), Some("MSEdge.PWA.Contoso")));
        let w = [
            // A browser profile window: no app has that AUMID → the exe owner (edge).
            win(0x50, Some(r"C:\Edge\msedge.exe"), Some("MSEdge.Profile2"), false),
            // An installed web app: its exact AUMID beats the pinned browser's exe match.
            win(0x51, Some(r"C:\Edge\msedge.exe"), Some("MSEdge.PWA.Contoso"), false),
        ];
        let items = merge_taskbar_items(&ids(&["edge"]), &cat, &w, &[]);
        assert_eq!(keys(&items), ["app:edge", "app:pwa"]);
        assert_eq!(items[0].windows[0].hwnd, 0x50);
        assert_eq!(items[1].windows[0].hwnd, 0x51);
    }

    #[test]
    fn unpinned_order_is_stable_across_refreshes() {
        let a = win(0x10, Some(r"C:\Windows\notepad.exe"), None, false);
        let b = win(0x20, Some(r"C:\Edge\msedge.exe"), None, true);
        let first = merge_taskbar_items(&[], &catalog(), &[a.clone(), b.clone()], &[]);
        assert_eq!(keys(&first), ["app:notepad", "app:edge"]);
        // Z-order flips (edge activated) — the order stays.
        let prev: Vec<String> = first.iter().map(|i| i.key.clone()).collect();
        let second = merge_taskbar_items(&[], &catalog(), &[b.clone(), a.clone()], &prev);
        assert_eq!(keys(&second), ["app:notepad", "app:edge"]);
        // A new app appends; a closed one drops out.
        let c = win(0x30, Some(r"C:\Apps\Code\Code.exe"), None, false);
        let prev: Vec<String> = second.iter().map(|i| i.key.clone()).collect();
        let third = merge_taskbar_items(&[], &catalog(), &[c, b], &prev);
        assert_eq!(keys(&third), ["app:edge", "app:code"]);
    }

    #[test]
    fn a_window_prefers_its_pinned_app() {
        let mut cat = catalog();
        cat.insert(0, app("code-alt", AppKind::Win32, Some(r"C:\Apps\Code\Code.exe"), None));
        let w = [win(0x20, Some(r"C:\Apps\Code\Code.exe"), None, false)];
        let items = merge_taskbar_items(&ids(&["code"]), &cat, &w, &[]);
        assert_eq!(keys(&items), ["app:code"]);
        assert_eq!(items[0].windows.len(), 1);
        let items = merge_taskbar_items(&[], &cat, &w, &[]);
        assert_eq!(keys(&items), ["app:code-alt"], "unpinned: first catalog match");
    }

    #[test]
    fn system_tools_with_args_never_claim_windows() {
        let mut tool = app("sys-x", AppKind::System, Some(r"C:\Windows\System32\rundll32.exe"), None);
        tool.args = Some("shell32.dll,Control_RunDLL".into());
        let w = [win(0x70, Some(r"C:\Windows\System32\rundll32.exe"), None, false)];
        let items = merge_taskbar_items(&ids(&["sys-x"]), &[tool], &w, &[]);
        assert_eq!(items.len(), 2);
        assert!(items[0].windows.is_empty() && items[1].catalog_id.is_none());
    }

    #[test]
    fn event_prefilter_accepts_whole_window_events_only() {
        assert!(is_window_event(0, 0, false));
        assert!(!is_window_event(-4, 0, false), "OBJID_CLIENT");
        assert!(!is_window_event(0, 3, false), "child element");
        assert!(!is_window_event(0, 0, true));
    }
}
