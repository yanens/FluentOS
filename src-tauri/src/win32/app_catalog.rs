//! Installed-app catalog for the `app-drawer`.
//!
//! Two sources, scanned once at startup (and on `refresh_app_catalog`) on a
//! dedicated short-lived STA thread — never the UI, shell or context threads:
//! * **Start Menu `.lnk`** — recursive over the machine (`%ProgramData%`) and
//!   user (`%APPDATA%`) `Start Menu\Programs` folders, resolved through
//!   `IShellLinkW` + `IPersistFile` (`SLGP_RAWPATH` + env expansion, arguments,
//!   working dir, icon location, link AUMID). Targets must exist and be
//!   `.exe/.bat/.cmd/.msc`; uninstallers / readmes / help links are dropped.
//! * **`FOLDERID_AppsFolder`** — `BHID_EnumItems` over the virtual Apps folder
//!   (`SIGDN_NORMALDISPLAY` + `PKEY_AppUserModel_ID` via `IShellItem2`): every
//!   UWP/MSIX app plus shell entries (Control Panel, Run, …).
//!
//! Ids are FNV-1a over the canonical [`AppKey`] (AUMID, or exe path + args).
//! An AppsFolder entry is dropped when a Start Menu link already covers it
//! (same AUMID, or — for non-packaged entries — the same display name).
//! Icons are requested lazily (`win32::icons`, served as `/icon/{id}-v2-{ver}`).

use crate::app_key::{canonical_aumid, canonical_path, display_name_from_path, AppKey};
use crate::state::lock;
use crate::win32::raii::ComApartment;
use crate::win32::util::{from_wide, WideString};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use windows::core::{Interface, PWSTR};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    IEnumShellItems, IShellItem, IShellItem2, IShellLinkW, SHGetKnownFolderItem, ShellLink, BHID_EnumItems, FOLDERID_AppsFolder, KF_FLAG_DEFAULT,
    SIGDN_NORMALDISPLAY, SLGP_RAWPATH,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppKind {
    /// Start Menu shortcut to a Win32 executable.
    Win32,
    /// Packaged UWP / MSIX app (AUMID with `!`).
    Uwp,
    /// Non-packaged `AppsFolder` entry launched through `shell:AppsFolder\…`.
    Shell,
    /// Added by the user (dropped `.lnk` / `.exe`).
    Custom,
    /// Built-in 系统工具 entry (`system_tools`).
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogApp {
    pub id: String,
    pub name: String,
    pub kind: AppKind,
    #[serde(default)]
    pub exe_path: Option<String>,
    #[serde(default)]
    pub args: Option<String>,
    #[serde(default)]
    pub working_dir: Option<String>,
    #[serde(default)]
    pub aumid: Option<String>,
    #[serde(default)]
    pub lnk_path: Option<String>,
    /// Search aliases (`regedit`, `pwsh`, pinyin initials …).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    /// File whose icon represents the entry when `exe_path` has none (URIs, rundll32).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_source: Option<String>,
    /// Unix ms when the user added it (dropped / custom); 0 for scanned apps.
    /// Drives 全部应用 "最近添加" sorting.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub added_ms: u64,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

/// Current Unix time in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl CatalogApp {
    /// Canonical identity for icons and running-window matching.
    pub fn identity(&self) -> crate::app_key::AppIdentity {
        crate::app_key::AppIdentity::new(self.aumid.as_deref(), self.icon_source.as_deref().or(self.exe_path.as_deref()))
    }
}

static CATALOG: Mutex<Option<Arc<Vec<CatalogApp>>>> = Mutex::new(None);

/// Last completed scan (empty until the first one finishes).
pub fn snapshot() -> Arc<Vec<CatalogApp>> {
    lock(&CATALOG).clone().unwrap_or_default()
}

// ───────────────────────────── pure rules ─────────────────────────────

const LAUNCHABLE_EXTS: [&str; 4] = ["exe", "bat", "cmd", "msc"];
const NOISE_WORDS: [&str; 10] = ["uninstall", "uninstaller", "readme", "help", "documentation", "license", "website", "manual", "update", "updates"];
const NOISE_PHRASES: [&str; 3] = ["release notes", "read me", "user guide"];

/// Start Menu clutter: uninstallers, readmes, help / docs / license / website /
/// manual / update links. Case-insensitive on the link name (whole words, so
/// "Helper" or "Licensed Tool" survive) and on the target's file name (`unins0*.exe`).
pub fn is_noise(name: &str, target: Option<&str>) -> bool {
    let n = name.to_lowercase();
    if NOISE_PHRASES.iter().any(|p| n.contains(p)) {
        return true;
    }
    let words: Vec<&str> = n.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.iter().any(|w| NOISE_WORDS.contains(w) || w.starts_with("uninstall") || w.starts_with("unins0")) {
        return true;
    }
    target
        .and_then(|t| Path::new(t).file_stem().map(|s| s.to_string_lossy().to_lowercase()))
        .is_some_and(|stem| stem.starts_with("unins0") || stem.starts_with("uninstall"))
}

/// `.exe` / `.bat` / `.cmd` / `.msc` (case-insensitive).
pub fn is_launchable_ext(path: &str) -> bool {
    Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| LAUNCHABLE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Start Menu entry → catalog app (id from canonical exe + normalised args).
pub fn win32_app(name: &str, exe: &str, args: Option<&str>, working_dir: Option<&str>, link_aumid: Option<&str>, lnk: Option<&str>) -> Option<CatalogApp> {
    let key = AppKey::from_path_args(exe, args)?;
    Some(CatalogApp {
        id: key.id(),
        name: name.trim().to_string(),
        kind: AppKind::Win32,
        exe_path: Some(exe.to_string()),
        args: args.map(str::trim).filter(|a| !a.is_empty()).map(str::to_string),
        working_dir: working_dir.map(str::trim).filter(|d| !d.is_empty()).map(str::to_string),
        aumid: link_aumid.map(str::trim).filter(|a| !a.is_empty()).map(str::to_string),
        lnk_path: lnk.map(str::to_string),
        keywords: Vec::new(),
        icon_source: None,
        added_ms: 0,
    })
}

/// AppsFolder entry → catalog app (id from the canonical AUMID).
pub fn apps_folder_app(name: &str, aumid: &str) -> Option<CatalogApp> {
    let key = AppKey::from_aumid(aumid)?;
    Some(CatalogApp {
        id: key.id(),
        name: name.trim().to_string(),
        kind: if aumid.contains('!') { AppKind::Uwp } else { AppKind::Shell },
        exe_path: None,
        args: None,
        working_dir: None,
        aumid: Some(aumid.trim().to_string()),
        lnk_path: None,
        keywords: Vec::new(),
        icon_source: None,
        added_ms: 0,
    })
}

/// Merges both sources: Start Menu links first (deduplicated by id — the same
/// target in the machine and user Start Menu), then AppsFolder entries not
/// already covered by a link (same AUMID, or same name for non-packaged
/// entries). Sorted by name, case-insensitive.
pub fn merge_catalog(start_menu: Vec<CatalogApp>, apps_folder: Vec<CatalogApp>) -> Vec<CatalogApp> {
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let mut aumids = HashSet::new();
    let mut out = Vec::with_capacity(start_menu.len() + apps_folder.len());
    for app in start_menu {
        if !ids.insert(app.id.clone()) {
            continue;
        }
        names.insert(app.name.to_lowercase());
        if let Some(a) = app.aumid.as_deref().and_then(canonical_aumid) {
            aumids.insert(a);
        }
        out.push(app);
    }
    for app in apps_folder {
        let aumid = app.aumid.as_deref().and_then(canonical_aumid);
        let covered = aumid.as_ref().is_some_and(|a| aumids.contains(a)) || (app.kind == AppKind::Shell && names.contains(&app.name.to_lowercase()));
        if covered || is_noise(&app.name, None) || !ids.insert(app.id.clone()) {
            continue;
        }
        out.push(app);
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
    out
}

// ───────────────────────────── Start Menu (.lnk) ─────────────────────────────

fn start_menu_roots() -> Vec<PathBuf> {
    let rel = Path::new(r"Microsoft\Windows\Start Menu\Programs");
    let mut roots = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(pd).join(rel));
    }
    if let Some(appdata) = dirs::data_dir() {
        roots.push(appdata.join(rel));
    }
    roots
}

fn collect_links(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => collect_links(&p, out, depth + 1),
            Ok(_) if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) => out.push(p),
            _ => {}
        }
    }
}

fn expand_env(raw: &str) -> String {
    if !raw.contains('%') {
        return raw.to_string();
    }
    let src = WideString::new(raw);
    let mut buf = vec![0u16; 1024];
    // SAFETY: buffer length is passed; result is the required size incl. NUL.
    let n = unsafe { ExpandEnvironmentStringsW(src.pcwstr(), Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() {
        return raw.to_string();
    }
    from_wide(&buf)
}

fn link_aumid(link: &IShellLinkW) -> Option<String> {
    // SAFETY: STA thread; the PROPVARIANT string is freed with CoTaskMemFree.
    unsafe {
        let store: IPropertyStore = link.cast().ok()?;
        let pv = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let p = PropVariantToStringAlloc(&pv).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.trim().is_empty())
    }
}

/// Raw link facts: (target, args, working dir, link AUMID). Must run on an STA.
pub struct LinkInfo {
    pub target: String,
    pub args: Option<String>,
    pub working_dir: Option<String>,
    pub aumid: Option<String>,
}

pub fn resolve_lnk(path: &Path) -> Option<LinkInfo> {
    let wide = WideString::new(&path.to_string_lossy());
    // SAFETY: STA-thread COM; buffers outlive each call.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(wide.pcwstr(), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32).ok()?;
        let target = expand_env(&from_wide(&buf));
        if target.trim().is_empty() {
            return None;
        }
        let mut args = [0u16; 2048];
        let _ = link.GetArguments(&mut args);
        let mut wd = [0u16; 1024];
        let _ = link.GetWorkingDirectory(&mut wd);
        Some(LinkInfo {
            target,
            args: Some(from_wide(&args)).filter(|a| !a.trim().is_empty()),
            working_dir: Some(expand_env(&from_wide(&wd))).filter(|d| !d.trim().is_empty()),
            aumid: link_aumid(&link),
        })
    }
}

fn link_name(lnk: &Path) -> String {
    lnk.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn scan_start_menu() -> Vec<CatalogApp> {
    let mut links = Vec::new();
    for root in start_menu_roots() {
        collect_links(&root, &mut links, 0);
    }
    let total = links.len();
    let mut out = Vec::with_capacity(total);
    let (mut noise, mut dead) = (0usize, 0usize);
    for lnk in links {
        let name = link_name(&lnk);
        if is_noise(&name, None) {
            noise += 1;
            continue;
        }
        let Some(info) = resolve_lnk(&lnk) else {
            dead += 1;
            continue;
        };
        if is_noise(&name, Some(&info.target)) {
            noise += 1;
            continue;
        }
        if !is_launchable_ext(&info.target) || !Path::new(&info.target).is_file() {
            dead += 1;
            continue;
        }
        let lnk_s = lnk.to_string_lossy();
        if let Some(app) = win32_app(&name, &info.target, info.args.as_deref(), info.working_dir.as_deref(), info.aumid.as_deref(), Some(&lnk_s)) {
            out.push(app);
        }
    }
    tracing::info!("app catalog: {total} Start Menu link(s) -> {} app(s) ({noise} noise, {dead} unresolved / not launchable)", out.len());
    out
}

// ───────────────────────────── AppsFolder (UWP + shell) ─────────────────────────────

fn take_pwstr(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: shell-allocated string, freed right after copying.
    unsafe {
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn scan_apps_folder() -> Vec<CatalogApp> {
    let mut out = Vec::new();
    // SAFETY: STA-thread shell enumeration; strings are freed by `take_pwstr`.
    let r: windows::core::Result<()> = unsafe {
        (|| {
            let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
            let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            loop {
                let mut batch: [Option<IShellItem>; 16] = Default::default();
                let mut fetched = 0u32;
                items.Next(&mut batch, Some(&mut fetched))?;
                if fetched == 0 {
                    break;
                }
                for item in batch.iter().take(fetched as usize).flatten() {
                    let Ok(item2) = item.cast::<IShellItem2>() else { continue };
                    let aumid = item2.GetString(&PKEY_AppUserModel_ID).ok().and_then(take_pwstr);
                    let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(take_pwstr);
                    if let (Some(a), Some(n)) = (aumid, name) {
                        if let Some(app) = apps_folder_app(&n, &a) {
                            out.push(app);
                        }
                    }
                }
            }
            Ok(())
        })()
    };
    if let Err(e) = r {
        tracing::warn!("AppsFolder enumeration failed: {e}");
    }
    let uwp = out.iter().filter(|a| a.kind == AppKind::Uwp).count();
    tracing::info!("app catalog: AppsFolder -> {} entries ({uwp} UWP/MSIX)", out.len());
    out
}

// ───────────────────────────── drop target ─────────────────────────────

/// A `.lnk` / `.exe` dropped on the drawer → custom app (no noise filter: the
/// user chose it). Must run on an STA.
pub fn resolve_dropped(path: &Path) -> Option<CatalogApp> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mut app = match ext.as_str() {
        "lnk" => {
            let info = resolve_lnk(path)?;
            if !is_launchable_ext(&info.target) || !Path::new(&info.target).is_file() {
                return None;
            }
            let lnk = path.to_string_lossy();
            win32_app(&link_name(path), &info.target, info.args.as_deref(), info.working_dir.as_deref(), info.aumid.as_deref(), Some(&lnk))?
        }
        "exe" if path.is_file() => {
            let p = path.to_string_lossy();
            win32_app(&display_name_from_path(&p), &p, None, path.parent().map(|d| d.to_string_lossy()).as_deref(), None, None)?
        }
        _ => return None,
    };
    app.kind = AppKind::Custom;
    app.added_ms = now_ms();
    Some(app)
}

// ───────────────────────────── scanning ─────────────────────────────

/// Counts by kind (Settings shows "N 个应用 · Win32 + UWP").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogStats {
    pub total: usize,
    pub win32: usize,
    pub uwp: usize,
    pub shell: usize,
    /// ↻ refresh: apps removed from 全部应用 that are back in the scan.
    pub restored: usize,
}

pub fn stats(apps: &[CatalogApp]) -> CatalogStats {
    let win32 = apps.iter().filter(|a| a.kind == AppKind::Win32).count();
    let uwp = apps.iter().filter(|a| a.kind == AppKind::Uwp).count();
    let shell = apps.iter().filter(|a| a.kind == AppKind::Shell).count();
    CatalogStats { total: apps.len(), win32, uwp, shell, restored: 0 }
}

fn scan_blocking() -> Vec<CatalogApp> {
    let started = std::time::Instant::now();
    let _com = ComApartment::init(COINIT_APARTMENTTHREADED).map_err(|e| tracing::warn!("catalog STA init: {e}")).ok();
    let merged = merge_catalog(scan_start_menu(), scan_apps_folder());
    let st = stats(&merged);
    tracing::info!("app catalog ready: {} apps ({} Win32 + {} UWP/MSIX + {} shell) in {:?}", st.total, st.win32, st.uwp, st.shell, started.elapsed());
    // v4-Step 2: windows seen before the scan finished re-match catalog apps / pins.
    crate::win32::window_tracker::request_refresh();
    merged
}

/// Scans on a dedicated STA thread; resolves with the counts.
pub async fn refresh() -> Result<CatalogStats, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("fluent-catalog".into())
        .spawn(move || {
            let apps = Arc::new(scan_blocking());
            let n = stats(&apps);
            *lock(&CATALOG) = Some(apps);
            let _ = tx.send(n);
        })
        .map_err(|e| format!("catalog thread: {e}"))?;
    let n = rx.await.map_err(|_| "catalog scan failed".to_string())?;
    crate::win32::app_drawer::on_catalog_changed();
    Ok(n)
}

/// Startup scan (fire and forget).
pub fn spawn_initial_scan() {
    tauri::async_runtime::spawn(async {
        if let Err(e) = refresh().await {
            tracing::error!("initial app scan failed: {e}");
        }
    });
}

/// Does `exe` (canonical) belong to this app? Used for running-window matching.
pub fn exe_matches(app: &CatalogApp, canonical_exe: &str) -> bool {
    app.exe_path.as_deref().and_then(canonical_path).is_some_and(|p| p == canonical_exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_filter_drops_uninstallers_and_docs_only() {
        for n in [
            "Uninstall Foo",
            "uninstall",
            "Foo Uninstaller",
            "README",
            "Read Me First",
            "Foo Help",
            "Documentation",
            "License",
            "Release Notes",
            "Foo Website",
            "User Manual",
            "Foo Update",
            "Check for Updates",
            "UninstallFoo",
        ] {
            assert!(is_noise(n, None), "{n} should be noise");
        }
        for n in ["Visual Studio Code", "Helper Tools", "Licensed Tool", "Steam", "Updater Pro", "Notepad++", "7-Zip File Manager"] {
            assert!(!is_noise(n, None), "{n} should be kept");
        }
        assert!(is_noise("Foo", Some(r"C:\Program Files\Foo\unins000.exe")), "Inno Setup uninstaller target");
        assert!(!is_noise("Foo", Some(r"C:\Program Files\Foo\foo.exe")));
    }

    #[test]
    fn launchable_extensions() {
        for p in [r"C:\a\b.exe", r"C:\a\B.EXE", r"C:\a\run.bat", r"C:\a\go.cmd", r"C:\Windows\system32\compmgmt.msc"] {
            assert!(is_launchable_ext(p), "{p}");
        }
        for p in [r"C:\a\readme.txt", r"C:\a\page.url", r"C:\a\doc.pdf", r"C:\a\noext", "https://example.com"] {
            assert!(!is_launchable_ext(p), "{p}");
        }
    }

    fn sm(name: &str, exe: &str, args: Option<&str>, aumid: Option<&str>) -> CatalogApp {
        win32_app(name, exe, args, None, aumid, None).unwrap()
    }

    #[test]
    fn dedup_by_app_key() {
        let start = vec![
            sm("Code", r"C:\Apps\Code\Code.exe", None, None),
            // The same target in the machine and the user Start Menu: one entry.
            sm("Code (user)", r"c:\apps\code\CODE.exe", None, None),
            // Same exe, different switches: two apps.
            sm("Chrome Work", r"C:\Chrome\chrome.exe", Some("--profile-directory=Work"), None),
            sm("Chrome", r"C:\Chrome\chrome.exe", None, Some("Chrome")),
            sm("Control Panel", r"C:\Windows\System32\control.exe", None, None),
        ];
        let folder = vec![
            apps_folder_app("Windows Terminal", "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App").unwrap(),
            apps_folder_app("Google Chrome", "Chrome").unwrap(),         // covered by the link AUMID
            apps_folder_app("control panel", "Microsoft.Windows.ControlPanel").unwrap(), // covered by name
            apps_folder_app("Run", "Microsoft.Windows.Shell.RunDialog").unwrap(),
            apps_folder_app("Uninstall Foo", "Foo.Uninstall").unwrap(),  // noise
            apps_folder_app("Windows Terminal", "microsoft.windowsterminal_8wekyb3d8bbwe!app").unwrap(), // same AUMID twice
        ];
        let merged = merge_catalog(start, folder);
        let names: Vec<&str> = merged.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Chrome", "Chrome Work", "Code", "Control Panel", "Run", "Windows Terminal"]);
        let ids: HashSet<&str> = merged.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids.len(), merged.len(), "ids are unique");
        assert!(merged.iter().all(|a| a.id.len() == 16 && a.id.bytes().all(|b| b.is_ascii_hexdigit())));
        let term = merged.iter().find(|a| a.name == "Windows Terminal").unwrap();
        assert_eq!(term.kind, AppKind::Uwp);
        assert_eq!(term.id, AppKey::from_aumid("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App").unwrap().id());
        assert_eq!(merged.iter().find(|a| a.name == "Run").unwrap().kind, AppKind::Shell);
        let code = merged.iter().find(|a| a.name == "Code").unwrap();
        assert_eq!(code.id, AppKey::from_path(r"C:\Apps\Code\Code.exe").unwrap().id());
        assert!(exe_matches(code, r"c:\apps\code\code.exe"));
    }

    #[test]
    fn catalog_app_json_is_camel_case() {
        let app = sm("Code", r"C:\Apps\Code\Code.exe", Some("--new-window"), None);
        let v = serde_json::to_value(&app).unwrap();
        assert_eq!(v["kind"], "win32");
        assert_eq!(v["exePath"], r"C:\Apps\Code\Code.exe");
        assert_eq!(v["args"], "--new-window");
        let back: CatalogApp = serde_json::from_value(v).unwrap();
        assert_eq!(back, app);
    }
}
