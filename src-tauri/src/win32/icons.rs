//! 3-tier 256×256 icon pipeline with an in-memory LRU and a disk cache keyed by
//! `(app_key, source mtime)`. Icons are served to the WebView through the
//! `fluent-asset://icon/{id}-{ver}` protocol — never as Base64 over IPC.
//!
//! * Tier 1 — UWP/MSIX: `AppxManifest.xml` → highest-res unplated logo PNG.
//!   Both `Square44x44Logo` and `Square150x150Logo` are resolved; the one with the
//!   higher native content resolution wins (≥128 px unplated art preferred).
//! * Tier 2 — Win32: `IShellItemImageFactory::GetImage(256, ICONONLY)`, then
//!   `SHGetFileInfoW(SYSICONINDEX)` + `SHGetImageList(SHIL_JUMBO)`.
//! * Tier 3 — `PrivateExtractIconsW`.
//!
//! Every Win32 result is checked against the exe's *native* icon size (largest
//! `RT_GROUP_ICON` entry) and its visible content box: the shell silently
//! GDI-upscales 32/48 px art to 256 px and parks small art in the top-left of the
//! jumbo canvas. Art with < 96 px of real detail is re-extracted at its native
//! size and composited onto the adaptive squircle backplate instead of being
//! stretched. Cache assets are `{id}-v2-{mtime}`; v1 PNGs are pruned at startup.

use crate::app_key::AppIdentity;
use crate::drawer_config::data_dir;
use crate::win32::raii::{ComApartment, OwnedGdiObject, OwnedHdc, OwnedIcon, OwnedModule};
use crate::win32::util::{from_wide, WideString};
use crate::win32::util::open_limited;
use image::{imageops, ImageFormat, Rgba, RgbaImage};
use quick_xml::events::Event;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HMODULE, SIZE};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::{
    EnumResourceNamesW, FindResourceW, LoadLibraryExW, LoadResource, LockResource, SizeofResource, LOAD_LIBRARY_AS_DATAFILE,
    LOAD_LIBRARY_AS_IMAGE_RESOURCE,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::Storage::Packaging::Appx::{GetPackageFullName, GetPackagePathByFullName, GetPackagesByPackageFamily};
use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHGetImageList, SHFILEINFOW, SHGFI_SYSICONINDEX, SHIL_JUMBO,
    SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO, RT_GROUP_ICON};

pub const ICON_PX: u32 = 256;
/// Disk-cache generation; bump when the extraction pipeline changes output.
const CACHE_GEN: &str = "v2";
/// Below this much real detail (px) art goes onto the squircle instead of being stretched.
const LOW_RES_PX: u32 = 96;
const LRU_CAPACITY: usize = 96;

#[derive(Debug, Clone)]
pub struct IconRequest {
    pub id: String,
    pub identity: AppIdentity,
    pub pid: Option<u32>,
}

// ───────────────────────────── cache ─────────────────────────────

#[derive(Default)]
struct Inner {
    /// id -> current asset key ("{id}-{ver}")
    assets: HashMap<String, String>,
    mem: HashMap<String, Arc<Vec<u8>>>,
    lru: VecDeque<String>,
    pending: HashSet<String>,
}

pub struct IconCache {
    inner: Mutex<Inner>,
    dir: PathBuf,
}

static CACHE: OnceLock<IconCache> = OnceLock::new();
static REQUESTS: OnceLock<Mutex<Sender<IconRequest>>> = OnceLock::new();

pub fn cache() -> &'static IconCache {
    CACHE.get_or_init(|| IconCache { inner: Mutex::new(Inner::default()), dir: data_dir().join("cache").join("icons") })
}

impl IconCache {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn asset_for(&self, id: &str) -> Option<String> {
        self.inner().assets.get(id).cloned()
    }

    fn disk_path(&self, asset: &str) -> PathBuf {
        self.dir.join(format!("{asset}.png"))
    }

    /// Bytes for `asset` from memory, falling back to disk (`< 2 ms` hit path).
    pub fn bytes(&self, asset: &str) -> Option<Arc<Vec<u8>>> {
        if let Some(b) = self.inner().mem.get(asset).cloned() {
            return Some(b);
        }
        let bytes = Arc::new(std::fs::read(self.disk_path(asset)).ok()?);
        self.remember(asset, bytes.clone());
        Some(bytes)
    }

    fn remember(&self, asset: &str, bytes: Arc<Vec<u8>>) {
        let mut g = self.inner();
        if g.mem.insert(asset.to_string(), bytes).is_none() {
            g.lru.push_back(asset.to_string());
        }
        while g.lru.len() > LRU_CAPACITY {
            if let Some(old) = g.lru.pop_front() {
                g.mem.remove(&old);
            }
        }
    }

    fn publish(&self, id: &str, asset: String, bytes: Arc<Vec<u8>>) {
        self.remember(&asset, bytes);
        let mut g = self.inner();
        g.pending.remove(id);
        g.assets.insert(id.to_string(), asset);
    }

    /// Test hook: places `bytes` in the memory cache under `asset`.
    #[cfg(test)]
    pub fn seed_for_test(&self, asset: &str, bytes: Vec<u8>) {
        self.remember(asset, Arc::new(bytes));
    }

    /// v4.1-Polish 5: indexes the disk cache into `assets` from file names
    /// only (no PNG is read). Keeps the newest version per id and deletes the
    /// older duplicates. Ids already published are kept.
    fn index_from_disk(&self) -> usize {
        let started = std::time::Instant::now();
        let scan = scan_cache_dir(&self.dir, CACHE_GEN);
        for p in &scan.duplicates {
            let _ = std::fs::remove_file(p);
        }
        let n = scan.assets.len();
        {
            let mut g = self.inner();
            for (id, asset) in scan.assets {
                g.assets.entry(id).or_insert(asset);
            }
        }
        tracing::info!("icon cache: indexed {n} cached icon(s) from disk in {:?} ({} older duplicate(s) removed)", started.elapsed(), scan.duplicates.len());
        n
    }

    fn begin(&self, id: &str) -> bool {
        self.inner().pending.insert(id.to_string())
    }

    fn fail(&self, id: &str) {
        // Keep it in `pending` so we do not retry in a hot loop; a restart retries.
        tracing::debug!("icon extraction failed for {id}");
    }
}

/// Queues an extraction (deduplicated). Safe to call while holding the dock lock.
pub fn request(req: IconRequest) {
    if !cache().begin(&req.id) {
        return;
    }
    if let Some(tx) = REQUESTS.get() {
        let ok = tx.lock().map(|tx| tx.send(req).is_ok()).unwrap_or(false);
        if !ok {
            tracing::warn!("icon worker unavailable");
        }
    }
}

/// Dedicated STA extraction thread (Shell image lists are apartment-bound).
pub fn spawn_worker() -> std::io::Result<()> {
    let (tx, rx) = channel::<IconRequest>();
    if REQUESTS.set(Mutex::new(tx)).is_err() {
        tracing::error!("icon worker started twice");
    }
    std::thread::Builder::new().name("fluent-icons".into()).spawn(move || {
        let _com = ComApartment::init(COINIT_APARTMENTTHREADED).map_err(|e| tracing::error!("icon STA init: {e}")).ok();
        if let Err(e) = std::fs::create_dir_all(&cache().dir) {
            tracing::warn!("icon cache dir: {e}");
        }
        prune_stale_generations(&cache().dir);
        cache().index_from_disk();
        while let Ok(req) = rx.recv() {
            let started = std::time::Instant::now();
            match load_or_extract(&req) {
                Some((asset, bytes)) => {
                    cache().publish(&req.id, asset.clone(), Arc::new(bytes));
                    tracing::debug!("icon {} ready in {:?}", req.id, started.elapsed());
                    crate::win32::app_drawer::on_icon_ready(&req.id, &asset);
                    crate::win32::taskbar_bar::on_icon_ready();
                }
                None => cache().fail(&req.id),
            }
        }
    })?;
    Ok(())
}

/// Deletes cached PNGs from older pipeline generations (blurry v1 art).
fn prune_stale_generations(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let marker = format!("-{CACHE_GEN}-");
    let removed = entries
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| is_stale_cache_file(n, &marker)))
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count();
    if removed > 0 {
        tracing::info!("icon cache: pruned {removed} stale file(s) (pre-{CACHE_GEN} PNGs / legacy stream hosts)");
    }
}

pub fn is_stale_cache_file(name: &str, marker: &str) -> bool {
    (name.ends_with(".png") && !name.contains(marker)) || is_legacy_stream_host(name)
}

/// Pre-Polish-5 builds wrote taskbar ids such as `aumid:Microsoft…!App-v2-0.png`
/// verbatim: NTFS stored them as alternate data streams of an empty `aumid`
/// (or `path`) file. Deleting that file removes its streams.
pub fn is_legacy_stream_host(name: &str) -> bool {
    name == "aumid" || name == "path"
}

/// v4.1-Polish 5: the id part of an icon's disk / protocol key. Catalog and
/// system-tool ids are used as-is; taskbar-only ids (`path:c:\…`, `aumid:…`)
/// are not valid file names, so they map to a stable `tb-{16 hex}` hash. The
/// in-memory `assets` map stays keyed by the original id.
pub fn disk_id(id: &str) -> std::borrow::Cow<'_, str> {
    if crate::protocol::valid_asset_id(id) {
        std::borrow::Cow::Borrowed(id)
    } else {
        std::borrow::Cow::Owned(format!("tb-{:016x}", crate::app_key::fnv1a64(id.as_bytes())))
    }
}

/// v4.1-Polish 5: `{id}-{gen}-{ver}.png` → `(id, asset stem)`, parsed from the
/// right so hyphenated ids (`sys-pwsh`, `sys-custom-1`) work. Only names the
/// `fluent-asset` protocol would serve pass.
pub fn parse_cache_filename(name: &str, gen: &str) -> Option<(String, String)> {
    let stem = name.strip_suffix(".png")?;
    let (id, ver) = stem.rsplit_once(&format!("-{gen}-"))?;
    let hex = !ver.is_empty() && ver.len() <= 16 && ver.bytes().all(|b| b.is_ascii_hexdigit());
    (!id.is_empty() && hex && crate::protocol::valid_asset(stem)).then(|| (id.to_string(), stem.to_string()))
}

/// Result of [`scan_cache_dir`].
#[derive(Debug, Default)]
pub struct DiskIndex {
    /// id → newest asset stem.
    pub assets: HashMap<String, String>,
    /// Older versions of an indexed id.
    pub duplicates: Vec<PathBuf>,
}

/// Scans `dir` by file name: per id the most recently written file wins (it
/// is what the pipeline produced last, even when the source kind changed and
/// `ver` went from an exe mtime back to `0`); the hex `ver` breaks ties.
/// No file is opened.
pub fn scan_cache_dir(dir: &Path, gen: &str) -> DiskIndex {
    let mut out = DiskIndex::default();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    // id -> (mtime, ver, asset, path)
    let mut best: HashMap<String, (std::time::SystemTime, u64, String, PathBuf)> = HashMap::new();
    for e in entries.flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
        let Some((id, asset)) = parse_cache_filename(&name, gen) else { continue };
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let path = e.path();
        let ver = asset.rsplit('-').next().and_then(|v| u64::from_str_radix(v, 16).ok()).unwrap_or(0);
        let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        match best.get(&id) {
            Some((m, v, ..)) if (*m, *v) >= (mtime, ver) => out.duplicates.push(path),
            _ => {
                if let Some((.., old)) = best.insert(id, (mtime, ver, asset, path)) {
                    out.duplicates.push(old);
                }
            }
        }
    }
    out.assets = best.into_iter().map(|(id, (_, _, asset, _))| (id, asset)).collect();
    out
}

// ───────────────────────────── source resolution ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    Package { dir: PathBuf, app_id: Option<String> },
    Exe(PathBuf),
    /// Non-packaged `AppsFolder` entry (Control Panel, Run, …): the shell renders it.
    AppsFolder(String),
}

fn package_full_name_for_pid(pid: u32) -> Option<String> {
    let process = open_limited(pid)?;
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: in/out length + buffer; APPMODEL_ERROR_NO_PACKAGE for unpackaged processes.
    let r = unsafe { GetPackageFullName(process.raw(), &mut len, Some(PWSTR(buf.as_mut_ptr()))) };
    (r.0 == 0).then(|| from_wide(&buf))
}

fn package_full_name_for_family(family: &str) -> Option<String> {
    let fam = WideString::new(family);
    let mut count = 0u32;
    let mut buflen = 0u32;
    // SAFETY: first call sizes the buffers (ERROR_INSUFFICIENT_BUFFER expected).
    unsafe {
        let _ = GetPackagesByPackageFamily(fam.pcwstr(), &mut count, None, &mut buflen, None);
    }
    if count == 0 || buflen == 0 {
        return None;
    }
    let mut names = vec![PWSTR::null(); count as usize];
    let mut buf = vec![0u16; buflen as usize];
    // SAFETY: buffers sized by the first call.
    let r = unsafe {
        GetPackagesByPackageFamily(fam.pcwstr(), &mut count, Some(names.as_mut_ptr()), &mut buflen, Some(PWSTR(buf.as_mut_ptr())))
    };
    if r.0 != 0 {
        return None;
    }
    // SAFETY: names point into `buf`, which is alive here.
    names.first().and_then(|p| unsafe { p.to_string().ok() })
}

fn package_path(full_name: &str) -> Option<PathBuf> {
    let name = WideString::new(full_name);
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buffer + in/out length.
    let r = unsafe { GetPackagePathByFullName(name.pcwstr(), &mut len, Some(PWSTR(buf.as_mut_ptr()))) };
    (r.0 == 0).then(|| PathBuf::from(from_wide(&buf)))
}

fn resolve_source(req: &IconRequest) -> Option<Source> {
    let app_id = req.identity.aumid.as_deref().and_then(|a| a.split_once('!')).map(|(_, id)| id.to_string());
    let full_name = req
        .pid
        .and_then(package_full_name_for_pid)
        .or_else(|| req.identity.aumid.as_deref().and_then(|a| a.split_once('!')).and_then(|(fam, _)| package_full_name_for_family(fam)));
    if let Some(dir) = full_name.as_deref().and_then(package_path) {
        if dir.join("AppxManifest.xml").exists() {
            return Some(Source::Package { dir, app_id });
        }
    }
    req.identity
        .path
        .as_ref()
        .map(|p| Source::Exe(PathBuf::from(p)))
        .filter(|s| matches!(s, Source::Exe(p) if p.exists()))
        .or_else(|| req.identity.aumid.clone().map(Source::AppsFolder))
}

fn mtime_version(path: &Path) -> String {
    let secs = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs:x}")
}

fn load_or_extract(req: &IconRequest) -> Option<(String, Vec<u8>)> {
    let source = resolve_source(req);
    let ver = match &source {
        Some(Source::Package { dir, .. }) => mtime_version(&dir.join("AppxManifest.xml")),
        Some(Source::Exe(p)) => mtime_version(p),
        Some(Source::AppsFolder(_)) | None => "0".into(),
    };
    let asset = format!("{}-{CACHE_GEN}-{ver}", disk_id(&req.id));
    if let Ok(bytes) = std::fs::read(cache().disk_path(&asset)) {
        return Some((asset, bytes));
    }
    let started = std::time::Instant::now();
    let extracted = match &source {
        Some(Source::Package { dir, app_id }) => tier1_package(dir, app_id.as_deref()),
        Some(Source::Exe(p)) => tier2_or_3_exe(p),
        Some(Source::AppsFolder(aumid)) => {
            tier2_shell_image(Path::new(&format!("shell:AppsFolder\\{aumid}"))).map(|img| (img, "AppsFolder IShellItemImageFactory".to_string()))
        }
        None => None,
    };
    // v4.1-Polish 5: nothing extracted → no disk write (the drawer shows its
    // monogram and a later start retries) instead of caching a blank squircle.
    let Some((img, how)) = extracted else {
        tracing::info!("icon {CACHE_GEN}: no icon for {} ({}) — monogram until the next start", req.id, if source.is_some() { "extraction failed" } else { "no source" });
        return None;
    };
    tracing::info!("icon {CACHE_GEN} extracted: {} via {how} in {:?}", req.id, started.elapsed());
    let bytes = encode_png(&img)?;
    if let Err(e) = std::fs::write(cache().disk_path(&asset), &bytes) {
        tracing::debug!("icon disk cache write failed: {e}");
    }
    Some((asset, bytes))
}

pub(crate) fn encode_png(img: &RgbaImage) -> Option<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

// ───────────────────────────── Tier 1: AppxManifest ─────────────────────────────

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ManifestLogos {
    pub square44: Option<String>,
    pub square150: Option<String>,
}

/// Extracts `VisualElements` logos for the `<Application Id=…>` matching `app_id`
/// (case-insensitive), or the first application.
pub fn parse_manifest_logos(xml: &str, app_id: Option<&str>) -> Option<ManifestLogos> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut current_app: Option<String> = None;
    let mut found: Vec<(Option<String>, ManifestLogos)> = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let name = e.local_name();
                let local = name.as_ref();
                if local == "Application" {
                    current_app = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.local_name().as_ref() == "Id")
                        .map(|a| a.value.to_string());
                } else if local == "VisualElements" {
                    let mut logos = ManifestLogos::default();
                    for a in e.attributes().flatten() {
                        let v = a.value.to_string();
                        match a.key.local_name().as_ref() {
                            "Square44x44Logo" => logos.square44 = Some(v),
                            "Square150x150Logo" => logos.square150 = Some(v),
                            _ => {}
                        }
                    }
                    found.push((current_app.clone(), logos));
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                tracing::debug!("AppxManifest parse error: {e}");
                break;
            }
            _ => {}
        }
    }
    let want = app_id.map(str::to_ascii_lowercase);
    found
        .iter()
        .find(|(id, _)| want.is_some() && id.as_deref().map(str::to_ascii_lowercase) == want)
        .or_else(|| found.first())
        .map(|(_, l)| l.clone())
}

/// Scores MRT resource variants (`Logo.targetsize-256_altform-unplated.png`,
/// `Logo.scale-200.png`…) and returns the best file name. `base_px` is the
/// logo's nominal size (44 or 150) used to convert `scale-N` to pixels.
pub fn pick_best_logo(files: &[String], stem: &str, base_px: u32) -> Option<String> {
    let stem_l = stem.to_ascii_lowercase();
    files
        .iter()
        .filter_map(|f| {
            let fl = f.to_ascii_lowercase();
            let rest = fl.strip_prefix(&stem_l)?.strip_suffix(".png")?;
            let quals = rest.strip_prefix('.').unwrap_or(rest);
            if !rest.is_empty() && !rest.starts_with('.') {
                return None; // different stem sharing a prefix
            }
            let mut px = base_px;
            let mut unplated = false;
            for q in quals.split('_').filter(|q| !q.is_empty()) {
                if q.starts_with("contrast-") || q.contains("lightunplated") {
                    return None;
                }
                if let Some(n) = q.strip_prefix("targetsize-").and_then(|n| n.parse::<u32>().ok()) {
                    px = n;
                } else if let Some(n) = q.strip_prefix("scale-").and_then(|n| n.parse::<u32>().ok()) {
                    px = base_px * n / 100;
                } else if q == "altform-unplated" {
                    unplated = true;
                }
            }
            // Prefer sizes up to 256 (larger is fine but wasteful), then unplated art.
            let size_score = if px <= ICON_PX { px * 4 } else { ICON_PX * 4 - (px - ICON_PX) / 4 };
            Some((size_score + if unplated { 200 } else { 0 }, f.clone()))
        })
        .max_by_key(|(s, _)| *s)
        .map(|(_, f)| f)
}

fn resolve_logo_file(pkg_dir: &Path, logo_rel: &str, base_px: u32) -> Option<PathBuf> {
    let rel = PathBuf::from(logo_rel.replace('/', "\\"));
    let full = pkg_dir.join(&rel);
    let dir = full.parent()?.to_path_buf();
    let stem = full.file_stem()?.to_str()?.to_string();
    let files: Vec<String> =
        std::fs::read_dir(&dir).ok()?.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).collect();
    pick_best_logo(&files, &stem, base_px).map(|f| dir.join(f)).or_else(|| full.exists().then_some(full))
}

/// Ranking of a resolved Tier-1 logo: ≥128 px unplated art first, then raw
/// content resolution (so a 44px plate never beats a 300px Square150 asset).
pub fn logo_rank(content_px: u32, unplated: bool) -> (bool, u32) {
    (unplated && content_px >= 128, content_px)
}

/// Index of the best `(content_px, unplated)` candidate; ties keep the earlier one.
pub fn pick_tier1_logo(candidates: &[(u32, bool)]) -> Option<usize> {
    let mut best: Option<(usize, (bool, u32))> = None;
    for (i, &(px, unplated)) in candidates.iter().enumerate() {
        let rank = logo_rank(px, unplated);
        if best.map_or(true, |(_, b)| rank > b) {
            best = Some((i, rank));
        }
    }
    best.map(|(i, _)| i)
}

fn tier1_package(dir: &Path, app_id: Option<&str>) -> Option<(RgbaImage, String)> {
    let xml = std::fs::read_to_string(dir.join("AppxManifest.xml")).ok()?;
    let logos = parse_manifest_logos(&xml, app_id)?;
    let loaded: Vec<(RgbaImage, bool, String)> = [(logos.square44.as_deref(), 44), (logos.square150.as_deref(), 150)]
        .into_iter()
        .filter_map(|(logo, base)| {
            let file = resolve_logo_file(dir, logo?, base)?;
            let img = image::open(&file).ok()?.to_rgba8();
            let content = trim_to_content(&img)?;
            let name = file.file_name()?.to_string_lossy().into_owned();
            Some((content, name.to_ascii_lowercase().contains("altform-unplated"), name))
        })
        .collect();
    let ranks: Vec<(u32, bool)> = loaded.iter().map(|(img, unplated, _)| (img.width().max(img.height()), *unplated)).collect();
    let (content, _, name) = loaded.into_iter().nth(pick_tier1_logo(&ranks)?)?;
    let px = content.width().max(content.height());
    if px < LOW_RES_PX {
        return Some((composite_on_squircle(&content), format!("appx {name} ({px}px, squircle)")));
    }
    Some((fit_square(&content, ICON_PX, 0.92), format!("appx {name} ({px}px)")))
}

// ───────────────────────────── Tier 2 / 3: Win32 ─────────────────────────────

/// Largest entry (px) of an `RT_GROUP_ICON` blob (`GRPICONDIR`); width 0 means 256.
pub fn largest_group_icon_px(data: &[u8]) -> Option<u32> {
    let count = usize::from(u16::from_le_bytes([*data.get(4)?, *data.get(5)?]));
    (0..count).filter_map(|i| data.get(6 + i * 14)).map(|&w| if w == 0 { 256 } else { u32::from(w) }).max()
}

unsafe extern "system" fn first_icon_group(module: HMODULE, ty: PCWSTR, name: PCWSTR, lparam: isize) -> BOOL {
    // SAFETY: `lparam` is the `&mut u32` passed by `exe_native_icon_px`, alive for the
    // whole enumeration; resource memory stays mapped while the module is loaded.
    unsafe {
        let out = &mut *(lparam as *mut u32);
        let res = FindResourceW(Some(module), name, ty);
        if !res.0.is_null() {
            if let Ok(h) = LoadResource(Some(module), res) {
                let ptr = LockResource(h) as *const u8;
                let len = SizeofResource(Some(module), res) as usize;
                if !ptr.is_null() && len > 0 {
                    *out = largest_group_icon_px(std::slice::from_raw_parts(ptr, len)).unwrap_or(0);
                }
            }
        }
    }
    false.into() // the first group is the one Explorer shows
}

/// Native resolution of the exe's primary icon, from its resources (no rendering).
fn exe_native_icon_px(path: &Path) -> Option<u32> {
    let wide = WideString::new(path.to_str()?);
    // SAFETY: resource-only mapping (no code runs); freed by OwnedModule.
    let module = OwnedModule::new(unsafe {
        LoadLibraryExW(wide.pcwstr(), None, LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE).ok()?
    })?;
    let mut out = 0u32;
    // SAFETY: callback only touches `out` (passed by pointer) during the call.
    unsafe {
        let _ = EnumResourceNamesW(Some(module.raw()), RT_GROUP_ICON, Some(first_icon_group), &mut out as *mut u32 as isize);
    }
    (out > 0).then_some(out)
}

/// Preferred Win32 source: the shell's own 256 px icon rendering.
fn tier2_shell_image(path: &Path) -> Option<RgbaImage> {
    let wide = WideString::new(path.to_str()?);
    // SAFETY: STA thread; the returned HBITMAP is ours and released by OwnedGdiObject.
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(wide.pcwstr(), None).ok()?;
        let flags = SIIGBF(SIIGBF_ICONONLY.0 | SIIGBF_BIGGERSIZEOK.0);
        let hbmp = factory.GetImage(SIZE { cx: ICON_PX as i32, cy: ICON_PX as i32 }, flags).ok()?;
        let owned = OwnedGdiObject::new(hbmp)?;
        let (w, h) = bitmap_size(owned.raw())?;
        let mut px = bitmap_bgra(hbmp, w, h)?;
        bgra_to_rgba(&mut px);
        unpremultiply_if_needed(&mut px);
        RgbaImage::from_raw(w, h, px)
    }
}

fn tier2_jumbo(path: &Path) -> Option<RgbaImage> {
    let wide = WideString::new(path.to_str()?);
    let mut sfi = SHFILEINFOW::default();
    // SAFETY: STA thread; SHFILEINFOW is a plain out-struct.
    let ok = unsafe {
        SHGetFileInfoW(wide.pcwstr(), FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut sfi), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX)
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: system image list is process-global and owned by the shell; icon is owned by us.
    unsafe {
        let list: IImageList = SHGetImageList(SHIL_JUMBO as i32).ok()?;
        let icon = OwnedIcon::new(list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0).ok()?)?;
        hicon_to_rgba(icon.raw())
    }
}

/// `PrivateExtractIconsW` at exactly `px` (asking for the native size avoids GDI upscaling).
fn tier3_private_extract(path: &Path, px: u32) -> Option<RgbaImage> {
    let mut name = [0u16; 260];
    for (i, c) in path.to_str()?.encode_utf16().take(259).enumerate() {
        name[i] = c;
    }
    let mut icons = [HICON::default(); 1];
    // SAFETY: fixed 260-char buffer, one output slot.
    let n = unsafe { PrivateExtractIconsW(&name, 0, px as i32, px as i32, Some(&mut icons), None, 0) };
    if n == 0 || n == u32::MAX {
        return None;
    }
    let icon = OwnedIcon::new(icons[0])?;
    hicon_to_rgba(icon.raw())
}

/// Quality verdict for one extracted 256-px candidate.
#[derive(Debug)]
pub enum Assessed {
    /// Real high-res art, already fitted to `ICON_PX`.
    Crisp(RgbaImage),
    /// Trimmed low-res content (upscaled, padded or top-left anchored).
    LowRes(RgbaImage),
}

/// Small art the shell drew unscaled into the top-left of the jumbo canvas.
pub fn is_top_left_anchored(img: &RgbaImage) -> bool {
    content_bbox(img).is_some_and(|(x0, y0, w, h)| x0 < 24 && y0 < 24 && w.max(h) < 210)
}

/// Classifies `img`: effective detail = min(native resource size, visible content box).
pub fn assess(img: &RgbaImage, native_px: Option<u32>) -> Option<Assessed> {
    let (x, y, w, h) = content_bbox(img)?;
    let content_px = w.max(h);
    let trimmed = is_top_left_anchored(img) || is_padded(img);
    let content = if trimmed { imageops::crop_imm(img, x, y, w, h).to_image() } else { img.clone() };
    let effective = native_px.map_or(content_px, |n| n.min(content_px));
    Some(if effective < LOW_RES_PX {
        Assessed::LowRes(if trimmed { content } else { imageops::crop_imm(img, x, y, w, h).to_image() })
    } else if trimmed {
        Assessed::Crisp(fit_square(&content, ICON_PX, 0.9))
    } else {
        Assessed::Crisp(fit_square(&content, ICON_PX, 1.0)) // keep the designer's own padding
    })
}

type Extractor = dyn Fn(&Path) -> Option<RgbaImage>;

fn tier2_or_3_exe(path: &Path) -> Option<(RgbaImage, String)> {
    let native = exe_native_icon_px(path);
    let sources: [(&str, &Extractor); 3] = [
        ("IShellItemImageFactory", &tier2_shell_image),
        ("SHIL_JUMBO", &tier2_jumbo),
        ("PrivateExtractIconsW", &|p| tier3_private_extract(p, ICON_PX)),
    ];
    let native_s = native.map_or_else(|| "?".to_string(), |n| n.to_string());
    let mut low_res: Option<RgbaImage> = None;
    for (name, extract) in sources {
        match extract(path).and_then(|img| assess(&img, native)) {
            Some(Assessed::Crisp(img)) => return Some((img, format!("{name} (native {native_s}px)"))),
            Some(Assessed::LowRes(content)) => {
                low_res.get_or_insert(content);
            }
            None => {}
        }
    }
    // Only low-res artwork exists: take it at its native size (no GDI stretch) and
    // present it on an adaptive tinted squircle.
    let content = native
        .filter(|&n| n < LOW_RES_PX)
        .and_then(|n| tier3_private_extract(path, n))
        .and_then(|img| trim_to_content(&img))
        .or(low_res)?;
    let px = content.width().max(content.height());
    Some((composite_on_squircle(&content), format!("squircle ({px}px art, native {native_s}px)")))
}

pub(crate) fn bitmap_size(bmp: HGDIOBJ) -> Option<(u32, u32)> {
    let mut bm = BITMAP::default();
    // SAFETY: BITMAP out-struct sized correctly.
    if unsafe { GetObjectW(bmp, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as *mut _)) } == 0 {
        return None;
    }
    Some((bm.bmWidth.max(1) as u32, bm.bmHeight.unsigned_abs().max(1)))
}

/// Top-down 32-bit BGRA pixels of `bmp`.
pub(crate) fn bitmap_bgra(bmp: HBITMAP, w: u32, h: u32) -> Option<Vec<u8>> {
    // SAFETY: screen DC released by OwnedHdc.
    let hdc = OwnedHdc::Window { hwnd: None, hdc: unsafe { GetDC(None) } };
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0u8; (w * h * 4) as usize];
    // SAFETY: buffer holds w*h 32-bit pixels.
    let lines = unsafe { GetDIBits(hdc.raw(), bmp, 0, h, Some(buf.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS) };
    (lines > 0).then_some(buf)
}

pub(crate) fn bgra_to_rgba(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
}

/// `GetImage` may hand back premultiplied alpha. If every pixel satisfies
/// `rgb <= a` and some are translucent, convert to straight alpha.
pub fn unpremultiply_if_needed(px: &mut [u8]) {
    let premultiplied = px.chunks_exact(4).all(|p| p[0].max(p[1]).max(p[2]) <= p[3]);
    let translucent = px.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 255);
    if !(premultiplied && translucent) {
        return;
    }
    for p in px.chunks_exact_mut(4).filter(|p| p[3] > 0 && p[3] < 255) {
        let a = u32::from(p[3]);
        for c in &mut p[..3] {
            *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
        }
    }
}

/// Converts an `HICON` into straight-alpha RGBA via `GetIconInfo` + `GetDIBits`.
fn hicon_to_rgba(icon: HICON) -> Option<RgbaImage> {
    let mut info = ICONINFO::default();
    // SAFETY: GetIconInfo creates two bitmaps that we own and delete via OwnedGdiObject.
    unsafe { GetIconInfo(icon, &mut info) }.ok()?;
    let color = OwnedGdiObject::new(info.hbmColor);
    let mask = OwnedGdiObject::new(info.hbmMask);
    let color = color?; // monochrome icons are not supported
    let (w, h) = bitmap_size(color.raw())?;
    let mut px = bitmap_bgra(HBITMAP(color.raw().0), w, h)?;
    let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
    if !has_alpha {
        // Legacy icon: derive alpha from the AND mask (black = opaque).
        let m = mask.as_ref().and_then(|m| bitmap_bgra(HBITMAP(m.raw().0), w, h));
        for (i, p) in px.chunks_exact_mut(4).enumerate() {
            let opaque = m.as_ref().map(|m| m[i * 4] == 0).unwrap_or(true);
            p[3] = if opaque { 255 } else { 0 };
        }
    }
    bgra_to_rgba(&mut px);
    RgbaImage::from_raw(w, h, px)
}

// ───────────────────────────── image helpers (pure) ─────────────────────────────

fn content_bbox(img: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > 16 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    (x0 != u32::MAX).then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1)) // lazy: no underflow when empty
}

/// True when visible content occupies < 50% of the canvas edge (upscaled 32/48 px art).
pub fn is_padded(img: &RgbaImage) -> bool {
    match content_bbox(img) {
        Some((_, _, w, h)) => w.max(h) * 2 < img.width().max(img.height()),
        None => true,
    }
}

fn trim_to_content(img: &RgbaImage) -> Option<RgbaImage> {
    let (x, y, w, h) = content_bbox(img)?;
    Some(imageops::crop_imm(img, x, y, w, h).to_image())
}

/// Scales `img` to fit `fill` × `size` and centers it on a transparent square canvas.
fn fit_square(img: &RgbaImage, size: u32, fill: f32) -> RgbaImage {
    let target = ((size as f32) * fill).round().max(1.0) as u32;
    let (w, h) = (img.width().max(1), img.height().max(1));
    let scale = target as f32 / w.max(h) as f32;
    let (nw, nh) = (((w as f32) * scale).round().max(1.0) as u32, ((h as f32) * scale).round().max(1.0) as u32);
    let resized = if (nw, nh) == (w, h) { img.clone() } else { imageops::resize(img, nw, nh, imageops::FilterType::Lanczos3) };
    let mut canvas = RgbaImage::new(size, size);
    imageops::overlay(&mut canvas, &resized, i64::from((size - nw) / 2), i64::from((size - nh) / 2));
    canvas
}

fn average_color(img: &RgbaImage) -> Rgba<u8> {
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for p in img.pixels().filter(|p| p[3] > 128) {
        r += u64::from(p[0]);
        g += u64::from(p[1]);
        b += u64::from(p[2]);
        n += 1;
    }
    if n == 0 {
        return Rgba([110, 130, 170, 255]);
    }
    Rgba([(r / n) as u8, (g / n) as u8, (b / n) as u8, 255])
}

/// Superellipse (n = 5) squircle with a soft vertical gradient tinted from `tint`.
pub fn squircle_backplate(tint: Rgba<u8>) -> RgbaImage {
    let s = ICON_PX as f32;
    let mix = |c: u8, t: f32, w: f32| -> u8 { (f32::from(c) * (1.0 - w) + t * w).round().clamp(0.0, 255.0) as u8 };
    RgbaImage::from_fn(ICON_PX, ICON_PX, |x, y| {
        let nx = ((x as f32 + 0.5) - s / 2.0) / (s * 0.47);
        let ny = ((y as f32 + 0.5) - s / 2.0) / (s * 0.47);
        let f = nx.abs().powi(5) + ny.abs().powi(5);
        let alpha = ((1.0 - f) * 28.0).clamp(0.0, 1.0);
        let shade = y as f32 / s; // lighter top, deeper bottom
        Rgba([
            mix(tint[0], 255.0 * (1.0 - shade), 0.45),
            mix(tint[1], 255.0 * (1.0 - shade), 0.45),
            mix(tint[2], 255.0 * (1.0 - shade), 0.45),
            (alpha * 255.0) as u8,
        ])
    })
}

/// Places low-res `content` at 58% on an adaptive tinted squircle.
pub fn composite_on_squircle(content: &RgbaImage) -> RgbaImage {
    let mut plate = squircle_backplate(average_color(content));
    let glyph = fit_square(content, ICON_PX, 0.58);
    imageops::overlay(&mut plate, &glyph, 0, 0);
    plate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4_1_polish5_parse_cache_filename() {
        let p = |n: &str| parse_cache_filename(n, "v2");
        assert_eq!(p("0123456789abcdef-v2-6b03a2f1.png"), Some(("0123456789abcdef".into(), "0123456789abcdef-v2-6b03a2f1".into())));
        assert_eq!(p("sys-pwsh-v2-674a1234.png"), Some(("sys-pwsh".into(), "sys-pwsh-v2-674a1234".into())));
        assert_eq!(p("sys-custom-1-v2-0.png"), Some(("sys-custom-1".into(), "sys-custom-1-v2-0".into())));
        for bad in [
            "0123456789abcdef-v1-6b03a2f1.png", // stale generation
            "0123456789abcdef-v2-6b03a2f1",     // no .png
            "0123456789abcdef-v2-xyz.png",
            "0123456789abcdef-v2-.png",
            "-v2-0.png",
            "a.b-v2-0.png",
            "aumid",
            "0123456789abcdef-1a2b.png", // legacy, not this generation
        ] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }

    #[test]
    fn v4_1_polish5_disk_index_warms_the_cache_without_reading_pngs() {
        let dir = std::env::temp_dir().join(format!("fluentos-icons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t0 = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let write_at = |n: &str, b: &[u8], age_s: u64| {
            std::fs::write(dir.join(n), b).unwrap();
            let f = std::fs::File::options().write(true).open(dir.join(n)).unwrap();
            f.set_modified(t0 + std::time::Duration::from_secs(3600 - age_s)).unwrap();
        };
        let write = |n: &str, b: &[u8]| write_at(n, b, 0);
        write_at("aaaaaaaaaaaaaaaa-v2-ff.png", b"old big ver", 300);
        write_at("aaaaaaaaaaaaaaaa-v2-a.png", b"mid", 200);
        write_at("aaaaaaaaaaaaaaaa-v2-0.png", b"newest", 10); // source switched to AppsFolder (ver 0)
        write_at("eeeeeeeeeeeeeeee-v2-1.png", b"tie low", 50);
        write_at("eeeeeeeeeeeeeeee-v2-2.png", b"tie high", 50);
        write("sys-pwsh-v2-674a1234.png", b"pwsh");
        write("sys-custom-1-v2-0.png", b"custom");
        write("cccccccccccccccc-v1-1.png", b"stale gen");
        write("notes.txt", b"x");
        std::fs::create_dir_all(dir.join("dddddddddddddddd-v2-1.png")).unwrap(); // a directory, not an icon

        let cache = IconCache { inner: Mutex::new(Inner::default()), dir: dir.clone() };
        cache.inner().assets.insert("sys-custom-1".into(), "sys-custom-1-v2-99".into()); // already published wins
        assert_eq!(cache.index_from_disk(), 4);
        assert_eq!(cache.asset_for("aaaaaaaaaaaaaaaa").as_deref(), Some("aaaaaaaaaaaaaaaa-v2-0"), "most recently written wins");
        assert_eq!(cache.asset_for("eeeeeeeeeeeeeeee").as_deref(), Some("eeeeeeeeeeeeeeee-v2-2"), "same mtime: larger ver");
        assert_eq!(cache.asset_for("sys-pwsh").as_deref(), Some("sys-pwsh-v2-674a1234"));
        assert_eq!(cache.asset_for("sys-custom-1").as_deref(), Some("sys-custom-1-v2-99"));
        assert_eq!(cache.asset_for("cccccccccccccccc"), None);
        assert!(cache.inner().mem.is_empty(), "indexing reads no PNG bytes into RAM");
        assert!(!dir.join("aaaaaaaaaaaaaaaa-v2-ff.png").exists() && !dir.join("aaaaaaaaaaaaaaaa-v2-a.png").exists(), "older duplicates pruned");
        assert!(dir.join("aaaaaaaaaaaaaaaa-v2-0.png").exists() && !dir.join("eeeeeeeeeeeeeeee-v2-1.png").exists());
        assert!(dir.join("cccccccccccccccc-v1-1.png").exists() && dir.join("notes.txt").exists(), "unrelated files untouched");
        assert_eq!(cache.bytes("aaaaaaaaaaaaaaaa-v2-0").as_deref().map(Vec::as_slice), Some(&b"newest"[..]), "served lazily from disk");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v4_1_polish5_taskbar_ids_get_safe_disk_names() {
        assert_eq!(disk_id("0123456789abcdef"), "0123456789abcdef");
        assert_eq!(disk_id("sys-pwsh"), "sys-pwsh");
        let p = disk_id(r"path:c:\program files\android\android studio\bin\studio64.exe").into_owned();
        let a = disk_id("aumid:Microsoft.WindowsTerminal_8wekyb3d8bbwe!App").into_owned();
        for d in [&p, &a] {
            assert!(d.starts_with("tb-") && d.len() == 19, "{d}");
            assert!(crate::protocol::valid_asset(&format!("{d}-v2-6b03a2f1")), "{d}");
            assert_eq!(parse_cache_filename(&format!("{d}-v2-0.png"), "v2").map(|(id, _)| id), Some(d.clone()));
        }
        assert_ne!(p, a);
        assert_eq!(p, disk_id(r"path:c:\program files\android\android studio\bin\studio64.exe"), "stable across calls / runs");
        assert!(is_stale_cache_file("aumid", "-v2-") && is_stale_cache_file("path", "-v2-"));
        assert!(!is_stale_cache_file("aumid.txt", "-v2-") && !is_stale_cache_file("tb-0000000000000000-v2-0.png", "-v2-"));
    }

    /// Live check against the real disk cache (`cargo test -- --ignored live_disk_index`):
    /// every current-generation PNG is either indexed or an older duplicate.
    #[test]
    #[ignore]
    fn live_disk_index_covers_every_cached_png() {
        let dir = data_dir().join("cache").join("icons");
        let pngs: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).filter(|n| n.ends_with(".png")).collect();
        let parsed: HashSet<String> = pngs.iter().filter_map(|n| parse_cache_filename(n, CACHE_GEN)).map(|(id, _)| id).collect();
        let scan = scan_cache_dir(&dir, CACHE_GEN);
        let unparsed: Vec<&String> = pngs.iter().filter(|n| parse_cache_filename(n, CACHE_GEN).is_none()).collect();
        println!("{} png(s), {} distinct id(s), {} indexed, {} duplicate(s), unparsed: {unparsed:?}", pngs.len(), parsed.len(), scan.assets.len(), scan.duplicates.len());
        assert_eq!(scan.assets.len(), parsed.len());
    }

    const MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10">
  <Applications>
    <Application Id="Helper" Executable="helper.exe">
      <uap:VisualElements DisplayName="Helper" Square150x150Logo="Assets\Helper150.png" Square44x44Logo="Assets\Helper44.png" />
    </Application>
    <Application Id="App" Executable="WindowsTerminal.exe">
      <uap:VisualElements DisplayName="Terminal" Square150x150Logo="Images\Square150x150Logo.png" Square44x44Logo="Images\Square44x44Logo.png">
        <uap:DefaultTile />
      </uap:VisualElements>
    </Application>
  </Applications>
</Package>"#;

    #[test]
    fn manifest_selects_matching_application() {
        let l = parse_manifest_logos(MANIFEST, Some("app")).unwrap();
        assert_eq!(l.square44.as_deref(), Some(r"Images\Square44x44Logo.png"));
        let first = parse_manifest_logos(MANIFEST, None).unwrap();
        assert_eq!(first.square150.as_deref(), Some(r"Assets\Helper150.png"));
        assert_eq!(parse_manifest_logos(MANIFEST, Some("missing")).unwrap(), first);
    }

    #[test]
    fn best_logo_prefers_256_unplated() {
        let files: Vec<String> = [
            "Square44x44Logo.scale-200.png",
            "Square44x44Logo.targetsize-48.png",
            "Square44x44Logo.targetsize-256.png",
            "Square44x44Logo.targetsize-256_altform-unplated.png",
            "Square44x44Logo.targetsize-256_altform-lightunplated.png",
            "Square44x44Logo.targetsize-256_contrast-black.png",
            "Square44x44LogoOther.png",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(pick_best_logo(&files, "Square44x44Logo", 44).as_deref(), Some("Square44x44Logo.targetsize-256_altform-unplated.png"));
        let scale_only = vec!["Logo.scale-100.png".to_string(), "Logo.scale-400.png".to_string()];
        assert_eq!(pick_best_logo(&scale_only, "Logo", 44).as_deref(), Some("Logo.scale-400.png"));
        assert_eq!(pick_best_logo(&["Other.png".to_string()], "Logo", 44), None);
    }

    fn canvas_with(x0: u32, y0: u32, size: u32) -> RgbaImage {
        let mut img = RgbaImage::new(256, 256);
        for y in y0..y0 + size {
            for x in x0..x0 + size {
                img.put_pixel(x, y, Rgba([30, 120, 220, 255]));
            }
        }
        img
    }

    #[test]
    fn top_left_anchored_jumbo_art_is_detected_and_trimmed() {
        // SHIL_JUMBO with only 128px art: drawn at (0,0) of the 256 canvas.
        let anchored = canvas_with(0, 0, 128);
        assert!(is_top_left_anchored(&anchored));
        assert!(!is_padded(&anchored), "128/256 slips past the 50% padding check");
        match assess(&anchored, None).unwrap() {
            Assessed::Crisp(img) => {
                assert_eq!(img.dimensions(), (256, 256));
                let (x, y, w, h) = content_bbox(&img).unwrap();
                assert!((x as i32 - (256 - w as i32) / 2).abs() <= 1 && (y as i32 - (256 - h as i32) / 2).abs() <= 1, "re-centered");
                assert!(w >= 225, "scaled up to ~90%: {w}");
            }
            other => panic!("expected Crisp, got {other:?}"),
        }
        // 48px art top-left: low-res -> squircle path, trimmed to the 48px content.
        match assess(&canvas_with(0, 0, 48), None).unwrap() {
            Assessed::LowRes(c) => assert_eq!(c.dimensions(), (48, 48)),
            other => panic!("expected LowRes, got {other:?}"),
        }
        // Full-bleed 240px art centered: neither anchored nor padded.
        let full = canvas_with(8, 8, 240);
        assert!(!is_top_left_anchored(&full));
        assert!(matches!(assess(&full, Some(256)), Some(Assessed::Crisp(_))));
    }

    #[test]
    fn upscaled_art_is_caught_by_native_resource_size() {
        // GDI-upscaled 32px icon fills the canvas, but the exe only ships 32px art.
        let upscaled = canvas_with(0, 0, 256);
        assert!(matches!(assess(&upscaled, Some(32)), Some(Assessed::LowRes(_))));
        assert!(matches!(assess(&upscaled, Some(256)), Some(Assessed::Crisp(_))));
        assert!(assess(&RgbaImage::new(256, 256), Some(256)).is_none(), "empty canvas");
    }

    #[test]
    fn group_icon_directory_largest_entry() {
        // GRPICONDIR: reserved, type=1, count=3; entries 14 bytes each (width first).
        let mut dir = vec![0, 0, 1, 0, 3, 0];
        for w in [16u8, 48, 0] {
            let mut e = [0u8; 14];
            e[0] = w;
            dir.extend_from_slice(&e);
        }
        assert_eq!(largest_group_icon_px(&dir), Some(256));
        assert_eq!(largest_group_icon_px(&dir[..6 + 14 * 2]), Some(48), "truncated blob reads what exists");
        assert_eq!(largest_group_icon_px(&[0, 0]), None);
    }

    #[test]
    fn tier1_prefers_higher_native_resolution() {
        // Square44 targetsize-256 unplated (240px content) beats a plated Square150 at scale-200 (300px).
        assert_eq!(pick_tier1_logo(&[(240, true), (300, false)]), Some(0));
        // Only a tiny 44px Square44 plate: the 300px Square150 wins.
        assert_eq!(pick_tier1_logo(&[(44, false), (300, false)]), Some(1));
        assert_eq!(pick_tier1_logo(&[(88, true), (150, false)]), Some(1), "unplated bonus needs >=128px");
        assert_eq!(pick_tier1_logo(&[(200, false), (200, false)]), Some(0), "ties keep Square44");
        assert_eq!(pick_tier1_logo(&[]), None);
    }

    #[test]
    fn premultiplied_alpha_is_restored_and_stale_cache_detected() {
        let mut px = vec![64, 32, 0, 128, 255, 255, 255, 255];
        unpremultiply_if_needed(&mut px);
        assert_eq!(&px[..4], &[128, 64, 0, 128]);
        let mut straight = vec![255, 255, 255, 40];
        unpremultiply_if_needed(&mut straight);
        assert_eq!(straight, vec![255, 255, 255, 40], "straight alpha untouched");
        assert!(is_stale_cache_file("exe-abc-5f1e.png", "-v2-"));
        assert!(!is_stale_cache_file("exe-abc-v2-5f1e.png", "-v2-"));
        assert!(!is_stale_cache_file("notes.txt", "-v2-"));
    }

    #[test]
    fn padding_detection_and_squircle() {
        let mut small = RgbaImage::new(256, 256);
        for y in 112..144 {
            for x in 112..144 {
                small.put_pixel(x, y, Rgba([200, 40, 40, 255]));
            }
        }
        assert!(is_padded(&small));
        let full = RgbaImage::from_pixel(256, 256, Rgba([1, 2, 3, 255]));
        assert!(!is_padded(&full));

        let out = composite_on_squircle(&trim_to_content(&small).unwrap());
        assert_eq!(out.dimensions(), (256, 256));
        assert_eq!(out.get_pixel(0, 0)[3], 0, "corners are transparent");
        assert_eq!(out.get_pixel(128, 128)[3], 255, "center is opaque");
        assert!(encode_png(&out).is_some_and(|b| b.starts_with(&[0x89, b'P', b'N', b'G'])));
    }
}
