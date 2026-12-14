//! Smart archive engine: inspect (single-root vs loose), zip-slip-proof
//! Smart Extract, and Compress. Built-in (pure Rust: `zip` + `tar` + `flate2`):
//! zip / tar / tar.gz / tgz. With an external archiver configured (`archivers`:
//! 7-Zip, NanaZip, Bandizip, WinRAR) also .7z / .rar / .xz / .tar.xz, and
//! Compress writes .7z / .zip / .tar.gz / .rar as configured.
//!
//! Smart Extract never nests and never overwrites: entries are unpacked into a
//! private staging folder next to the archive, then either the single root
//! folder (`pack.zip` → `pack/…`) or the whole staging folder (loose files →
//! `pack/`) is renamed into place with a `_1`, `_2` collision suffix.
//!
//! Zip-slip guard (strict, whole archive refused): `..`, a leading `/` or `\`,
//! drive / stream prefixes (`C:`), UNC paths, dot/space-only names, reserved
//! device names and control characters are rejected; every created directory
//! is canonicalised and must stay inside the canonical staging root; symlink
//! and hard-link entries are never materialised. External archivers: the
//! listing is validated *before* extracting, and the staged result is walked
//! afterwards (any link / reparse point refuses the whole archive).

use crate::drawer_config::ArchiveConfig;
use crate::win32::archivers::{self, ArchiveFormat, Archiver};
use crate::win32::jobs::{unique_path, CancelState, Progress};
use serde::Serialize;
use std::cell::Cell;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Inspection budget for streamed (tar / tar.gz) archives.
#[cfg(not(test))]
const INSPECT_BUDGET: Duration = Duration::from_millis(12);
/// Tests run in parallel on a loaded machine: a scheduler stall must not turn a
/// two-entry tar into `Unknown` (was a rare flake).
#[cfg(test)]
const INSPECT_BUDGET: Duration = Duration::from_secs(2);
/// Budget for an external archiver's listing (process start included).
const EXTERNAL_LIST_BUDGET: Duration = Duration::from_millis(400);
const JUNK: &[&str] = &["__MACOSX", ".DS_Store", "Thumbs.db", "desktop.ini"];
const COPY_CHUNK: usize = 256 * 1024;

/// Format of an archive being inspected / extracted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceFormat {
    Zip,
    Tar,
    TarGz,
    SevenZ,
    Rar,
    TarXz,
    Xz,
}

impl SourceFormat {
    /// Readable by the pure-Rust engine.
    pub fn builtin(self) -> bool {
        matches!(self, Self::Zip | Self::Tar | Self::TarGz)
    }
}

pub fn format_of(path: &Path) -> Option<SourceFormat> {
    let n = path.file_name()?.to_string_lossy().into_owned();
    Some(match archivers::archive_ext(&n)? {
        "zip" => SourceFormat::Zip,
        "tar.gz" | "tgz" => SourceFormat::TarGz,
        "tar" => SourceFormat::Tar,
        "7z" => SourceFormat::SevenZ,
        "rar" => SourceFormat::Rar,
        "tar.xz" | "txz" => SourceFormat::TarXz,
        "xz" => SourceFormat::Xz,
        _ => return None,
    })
}

/// Archive name without its archive extension(s): `pack.tar.gz` → `pack`.
pub fn archive_stem(path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let cut = archivers::archive_ext(&name).map(|e| e.len() + 1).unwrap_or(0);
    let stem = name[..name.len() - cut].trim_end_matches(['.', ' ']).to_string();
    if stem.is_empty() {
        "archive".into()
    } else {
        stem
    }
}

/// Which engine reads `format` with `archiver`: tar family always built-in
/// (one pass, exact layout), zip via the external tool when one is set.
fn uses_external(format: SourceFormat, a: &Archiver) -> Result<bool, String> {
    match (format, a.cli) {
        (SourceFormat::Tar | SourceFormat::TarGz, _) => Ok(false),
        (SourceFormat::Zip, cli) => Ok(cli.is_some()),
        (_, Some(_)) => Ok(true),
        (_, None) => Err(crate::tr!("内置引擎仅支持 .zip、.tar、.tar.gz、.tgz，请在设置中选择 7-Zip 等压缩软件", "The built-in engine supports only .zip, .tar, .tar.gz and .tgz — choose 7-Zip or another archiver in Settings")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RootLayout {
    /// Everything lives under one folder: extract it directly.
    SingleRootFolder { name: String },
    /// Several top-level items: extract into a new `<stem>/` folder.
    LooseRoot { count: usize, files_only: bool },
    /// Streamed archive too large to inspect within the budget.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveSummary {
    pub format: SourceFormat,
    pub layout: RootLayout,
    pub entries: usize,
    /// First unsafe entry: Smart Extract will refuse this archive.
    pub unsafe_entry: Option<String>,
    pub subtitle: String,
}

// ───────────────────────────── zip-slip guard (pure) ─────────────────────────────

fn is_reserved_device(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit())
}

/// Validates an archive entry name and returns its safe relative path
/// (`Ok(None)` for the root / empty names). Any traversal attempt is an error.
pub fn sanitize_entry(raw: &str) -> Result<Option<PathBuf>, String> {
    let s = raw.replace('\\', "/");
    if s.starts_with('/') {
        return Err(crate::tr!("压缩包含绝对路径：{raw}", "Archive contains an absolute path: {raw}"));
    }
    if s.contains(':') {
        return Err(crate::tr!("压缩包含盘符或数据流路径：{raw}", "Archive contains a drive or stream path: {raw}"));
    }
    let mut out = PathBuf::new();
    for c in s.split('/') {
        match c {
            "" | "." => continue,
            ".." => return Err(crate::tr!("压缩包含路径穿越（..）：{raw}", "Archive contains path traversal (..): {raw}")),
            _ => {}
        }
        // Win32 trims trailing dots/spaces: `... ` would alias the parent.
        if c.trim_end_matches(['.', ' ']).is_empty() {
            return Err(crate::tr!("压缩包含无效名称：{raw}", "Archive contains an invalid name: {raw}"));
        }
        if c.chars().any(|ch| ch.is_control() || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*')) {
            return Err(crate::tr!("压缩包含非法字符：{raw}", "Archive contains illegal characters: {raw}"));
        }
        if is_reserved_device(c) {
            return Err(crate::tr!("压缩包含系统保留名称：{raw}", "Archive contains a reserved device name: {raw}"));
        }
        out.push(c);
    }
    Ok((!out.as_os_str().is_empty()).then_some(out))
}

fn is_junk(rel: &Path) -> bool {
    rel.components().next().is_some_and(|c| JUNK.iter().any(|j| c.as_os_str().eq_ignore_ascii_case(j)))
}

/// Single-root vs loose from sanitized `(relative path, is_dir)` entries (pure).
pub fn analyze_layout(entries: &[(PathBuf, bool)]) -> RootLayout {
    let mut tops: Vec<(String, bool)> = Vec::new();
    for (rel, is_dir) in entries.iter().filter(|(r, _)| !is_junk(r)) {
        let mut comps = rel.components();
        let Some(first) = comps.next() else { continue };
        let name = first.as_os_str().to_string_lossy().into_owned();
        let dir = *is_dir || comps.next().is_some();
        match tops.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&name)) {
            Some(t) => t.1 |= dir,
            None => tops.push((name, dir)),
        }
    }
    match tops.as_slice() {
        [(name, true)] => RootLayout::SingleRootFolder { name: name.clone() },
        _ => RootLayout::LooseRoot { count: tops.len(), files_only: tops.iter().all(|(_, d)| !d) },
    }
}

pub fn subtitle(layout: &RootLayout, stem: &str, unsafe_entry: Option<&str>) -> String {
    if unsafe_entry.is_some() {
        return crate::tr!("已阻止 · 压缩包含不安全路径", "Blocked · unsafe paths in archive");
    }
    match layout {
        RootLayout::SingleRootFolder { .. } => crate::tr!("1 个文件夹 · 直接解压", "1 folder · extract as is"),
        RootLayout::LooseRoot { count, files_only: true } => crate::tr!("{count} 个文件 · 解压到 {stem}/", "{count} files · extract to {stem}/"),
        RootLayout::LooseRoot { count, .. } => crate::tr!("{count} 项 · 解压到 {stem}/", "{count} items · extract to {stem}/"),
        RootLayout::Unknown => crate::tr!("不嵌套 · 不覆盖已有文件", "No nesting · never overwrites"),
    }
}

/// Collects sanitized entries; remembers the first unsafe one.
#[derive(Default)]
struct Listing {
    entries: Vec<(PathBuf, bool)>,
    unsafe_entry: Option<String>,
}

impl Listing {
    fn push(&mut self, raw: &str, is_dir: bool) {
        match sanitize_entry(raw) {
            Ok(Some(rel)) => self.entries.push((rel, is_dir)),
            Ok(None) => {}
            Err(_) => {
                self.unsafe_entry.get_or_insert_with(|| raw.to_string());
            }
        }
    }

    fn summary(self, path: &Path, format: SourceFormat, complete: bool) -> ArchiveSummary {
        let layout = if complete { analyze_layout(&self.entries) } else { RootLayout::Unknown };
        let subtitle = subtitle(&layout, &archive_stem(path), self.unsafe_entry.as_deref());
        ArchiveSummary { format, layout, entries: self.entries.len(), unsafe_entry: self.unsafe_entry, subtitle }
    }
}

/// Root layout + zip-slip verdict from an external listing (pure).
pub fn summarize_listing(path: &Path, format: SourceFormat, listing: &[(String, bool)]) -> ArchiveSummary {
    let mut l = Listing::default();
    for (raw, dir) in listing {
        l.push(raw, *dir);
    }
    l.summary(path, format, true)
}

// ───────────────────────────── inspect ─────────────────────────────

/// Built-in inspection: reads only names (zip central directory; tar headers
/// within a 12 ms budget).
pub fn inspect_archive(path: &Path) -> Result<ArchiveSummary, String> {
    let format = format_of(path).filter(|f| f.builtin()).ok_or_else(|| crate::tr!("内置引擎仅支持 .zip、.tar、.tar.gz、.tgz", "The built-in engine supports only .zip, .tar, .tar.gz and .tgz"))?;
    let mut l = Listing::default();
    let mut complete = true;
    match format {
        SourceFormat::Zip => {
            let zip = zip::ZipArchive::new(BufReader::new(File::open(path).map_err(|e| e.to_string())?)).map_err(|e| crate::tr!("不是有效的 zip 文件：{e}", "Not a valid zip file: {e}"))?;
            for name in zip.file_names() {
                l.push(name, name.ends_with('/') || name.ends_with('\\'));
            }
        }
        _ => {
            let started = Instant::now();
            let file = BufReader::new(File::open(path).map_err(|e| e.to_string())?);
            let reader: Box<dyn Read> = if format == SourceFormat::TarGz { Box::new(flate2::read::GzDecoder::new(file)) } else { Box::new(file) };
            let mut ar = tar::Archive::new(reader);
            for entry in ar.entries().map_err(|e| e.to_string())? {
                if started.elapsed() > INSPECT_BUDGET {
                    complete = false;
                    break;
                }
                let e = entry.map_err(|e| crate::tr!("tar 文件已损坏：{e}", "The tar file is damaged: {e}"))?;
                let raw = String::from_utf8_lossy(&e.path_bytes()).into_owned();
                l.push(&raw, e.header().entry_type().is_dir());
            }
        }
    }
    Ok(l.summary(path, format, complete))
}

/// Inspection with the configured archiver: built-in for the tar family (and
/// zip without an external tool), else the archiver's listing (7-Zip / NanaZip
/// `l -slt -ba`, WinRAR `Rar.exe lb`); layout unknown when it cannot list.
pub fn inspect_with(path: &Path, a: &Archiver) -> Result<ArchiveSummary, String> {
    let format = format_of(path).ok_or_else(|| crate::tr!("不是受支持的压缩包", "Not a supported archive"))?;
    if !uses_external(format, a)? {
        return inspect_archive(path);
    }
    let started = Instant::now();
    let summary = match archivers::list(a, path, EXTERNAL_LIST_BUDGET) {
        Some(listing) => summarize_listing(path, format, &listing),
        None => Listing::default().summary(path, format, false),
    };
    tracing::debug!("{} listing of {} in {:?}: {:?}", a.name, path.display(), started.elapsed(), summary.layout);
    Ok(summary)
}

pub fn inspect_archive_with_config(path: &Path, cfg: &ArchiveConfig) -> Result<ArchiveSummary, String> {
    inspect_with(path, &cfg.resolve())
}

// ───────────────────────────── extract ─────────────────────────────

/// Removes the staging folder (our own partial output) unless it was moved away.
struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) {
        if self.0.exists() {
            if let Err(e) = fs::remove_dir_all(&self.0) {
                tracing::warn!("cannot remove staging folder {}: {e}", self.0.display());
            }
        }
    }
}

fn io_err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Creates `dir` and proves its canonical path stays under `root` (canonical).
fn ensure_dir_inside(dir: &Path, root: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let canon = fs::canonicalize(dir).map_err(io_err)?;
    if !canon.starts_with(root) {
        return Err(crate::tr!("已阻止：{} 超出目标文件夹", "Blocked: {} escapes the target folder", dir.display()));
    }
    Ok(())
}

struct Sink<'a> {
    staging: &'a Path,
    root: PathBuf,
    last_dir: Option<PathBuf>,
    entries: Vec<(PathBuf, bool)>,
}

impl Sink<'_> {
    fn dest(&self, rel: &Path) -> Result<PathBuf, String> {
        let dest = self.staging.join(rel);
        if !dest.starts_with(self.staging) {
            return Err(crate::tr!("已阻止：{} 超出目标文件夹", "Blocked: {} escapes the target folder", rel.display()));
        }
        Ok(dest)
    }

    fn dir(&mut self, rel: PathBuf) -> Result<(), String> {
        let dest = self.dest(&rel)?;
        ensure_dir_inside(&dest, &self.root)?;
        self.entries.push((rel, true));
        Ok(())
    }

    fn file(&mut self, rel: PathBuf, data: &mut dyn Read) -> Result<(), String> {
        let dest = self.dest(&rel)?;
        let parent = dest.parent().ok_or("bad entry")?.to_path_buf();
        if self.last_dir.as_ref() != Some(&parent) {
            ensure_dir_inside(&parent, &self.root)?;
            self.last_dir = Some(parent);
        }
        let mut out = BufWriter::new(File::create(&dest).map_err(|e| format!("{}: {e}", rel.display()))?);
        io::copy(data, &mut out).map_err(|e| format!("{}: {e}", rel.display()))?;
        out.flush().map_err(io_err)?;
        self.entries.push((rel, false));
        Ok(())
    }
}

/// Fails the copy as soon as the job is cancelled (checked per read chunk,
/// so even one huge entry stops promptly).
struct CancelRead<'a, R> {
    inner: R,
    cancel: &'a CancelState,
}
impl<R: Read> Read for CancelRead<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::other(crate::win32::jobs::cancelled_message()));
        }
        self.inner.read(buf)
    }
}

/// Counts compressed bytes read (tar progress).
struct Counting<R> {
    inner: R,
    n: Rc<Cell<u64>>,
}
impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let k = self.inner.read(buf)?;
        self.n.set(self.n.get() + k as u64);
        Ok(k)
    }
}

fn pct(done: u64, total: u64) -> u8 {
    (done.min(total) * 100).checked_div(total).unwrap_or(0) as u8
}

fn extract_zip(path: &Path, sink: &mut Sink, progress: Progress, cancel: &CancelState) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(path).map_err(io_err)?)).map_err(|e| crate::tr!("不是有效的 zip 文件：{e}", "Not a valid zip file: {e}"))?;
    // Refuse the whole archive before writing anything.
    for name in zip.file_names() {
        sanitize_entry(name)?;
    }
    let n = zip.len();
    for i in 0..n {
        cancel.check()?;
        let mut f = zip.by_index(i).map_err(|e| crate::tr!("zip 条目 #{i} 已损坏：{e}", "Zip entry #{i} is damaged: {e}"))?;
        let raw = f.name().to_string();
        let Some(rel) = sanitize_entry(&raw)? else { continue };
        if f.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            tracing::warn!("smart extract: skipped symlink entry {raw}");
            continue;
        }
        if f.is_dir() {
            sink.dir(rel)?;
        } else {
            sink.file(rel, &mut CancelRead { inner: &mut f, cancel })?;
        }
        progress(pct(i as u64 + 1, n as u64));
    }
    Ok(())
}

fn extract_tar(path: &Path, gz: bool, sink: &mut Sink, progress: Progress, cancel: &CancelState) -> Result<(), String> {
    let file = File::open(path).map_err(io_err)?;
    let total = file.metadata().map_err(io_err)?.len();
    let read = Rc::new(Cell::new(0u64));
    let counted = Counting { inner: BufReader::new(file), n: read.clone() };
    let reader: Box<dyn Read> = if gz { Box::new(flate2::read::GzDecoder::new(counted)) } else { Box::new(counted) };
    let mut ar = tar::Archive::new(reader);
    for entry in ar.entries().map_err(io_err)? {
        cancel.check()?;
        let mut e = entry.map_err(|e| crate::tr!("tar 文件已损坏：{e}", "The tar file is damaged: {e}"))?;
        let raw = String::from_utf8_lossy(&e.path_bytes()).into_owned();
        let Some(rel) = sanitize_entry(&raw)? else { continue };
        use tar::EntryType as T;
        match e.header().entry_type() {
            T::Directory => sink.dir(rel)?,
            T::Regular | T::Continuous => sink.file(rel, &mut CancelRead { inner: &mut e, cancel })?,
            T::Symlink | T::Link => tracing::warn!("smart extract: skipped link entry {raw}"),
            other => tracing::debug!("smart extract: skipped tar entry {raw} ({other:?})"),
        }
        progress(pct(read.get(), total));
    }
    Ok(())
}

/// A fresh staging folder next to the archive (removed on drop unless moved).
fn new_staging(parent: &Path, stem: &str) -> Result<(Staging, PathBuf), String> {
    let staging_path = unique_path(parent, &format!(".{stem}.fluent-extract"), None, |p| p.exists());
    fs::create_dir(&staging_path).map_err(|e| crate::tr!("无法创建 {}：{e}", "Could not create {}: {e}", staging_path.display()))?;
    let root = fs::canonicalize(&staging_path).map_err(io_err)?;
    Ok((Staging(staging_path), root))
}

/// Moves the single root folder (or the whole staging folder as `<stem>/`)
/// into `parent` with a `_1` collision suffix. Returns the created folder.
fn finish_from_staging(staging: &Staging, parent: &Path, stem: &str, entries: &[(PathBuf, bool)]) -> Result<PathBuf, String> {
    match analyze_layout(entries) {
        RootLayout::SingleRootFolder { name } => {
            let dest = unique_path(parent, &name, None, |p| p.exists());
            fs::rename(staging.0.join(&name), &dest).map_err(|e| crate::tr!("无法移动 {name}：{e}", "Could not move {name}: {e}"))?;
            Ok(dest)
        }
        _ => {
            let dest = unique_path(parent, stem, None, |p| p.exists());
            fs::rename(&staging.0, &dest).map_err(|e| crate::tr!("无法创建 {stem}：{e}", "Could not create {stem}: {e}"))?;
            Ok(dest)
        }
    }
}

/// Built-in anti-nesting, non-destructive extraction next to the archive.
/// Returns the created folder.
pub fn smart_extract(path: &Path, progress: Progress, cancel: &CancelState) -> Result<PathBuf, String> {
    let format = format_of(path).filter(|f| f.builtin()).ok_or_else(|| crate::tr!("内置引擎仅支持 .zip、.tar、.tar.gz、.tgz", "The built-in engine supports only .zip, .tar, .tar.gz and .tgz"))?;
    let parent = path.parent().ok_or_else(|| crate::tr!("压缩包没有所在文件夹", "The archive has no parent folder"))?;
    let stem = archive_stem(path);
    let (staging, root) = new_staging(parent, &stem)?;
    let mut sink = Sink { staging: &staging.0, root, last_dir: None, entries: Vec::new() };
    match format {
        SourceFormat::Zip => extract_zip(path, &mut sink, progress, cancel)?,
        SourceFormat::TarGz => extract_tar(path, true, &mut sink, progress, cancel)?,
        _ => extract_tar(path, false, &mut sink, progress, cancel)?,
    }
    cancel.check()?;
    let out = finish_from_staging(&staging, parent, &stem, &sink.entries)?;
    tracing::info!("smart extract: {} → {} ({} entries)", path.display(), out.display(), sink.entries.len());
    Ok(out)
}

/// Walks a staged tree: every item must be a plain file or folder (no link /
/// reparse point) and stay under `root`. Returns the top-level entries.
pub fn verify_staged(dir: &Path, root: &Path) -> Result<Vec<(PathBuf, bool)>, String> {
    fn walk(dir: &Path, root: &Path, depth: usize) -> Result<(), String> {
        if depth > 64 {
            return Err(crate::tr!("压缩包目录层级过深", "The archive is nested too deeply"));
        }
        for e in fs::read_dir(dir).map_err(io_err)? {
            let e = e.map_err(io_err)?;
            let md = fs::symlink_metadata(e.path()).map_err(io_err)?;
            if md.file_type().is_symlink() || md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(crate::tr!("已阻止：压缩包含链接 {}", "Blocked: the archive contains a link {}", e.file_name().to_string_lossy()));
            }
            if md.is_dir() {
                if !fs::canonicalize(e.path()).map_err(io_err)?.starts_with(root) {
                    return Err(crate::tr!("已阻止：解压结果超出目标文件夹", "Blocked: extracted files escape the target folder"));
                }
                walk(&e.path(), root, depth + 1)?;
            }
        }
        Ok(())
    }
    walk(dir, root, 0)?;
    let mut top = Vec::new();
    for e in fs::read_dir(dir).map_err(io_err)? {
        let e = e.map_err(io_err)?;
        let is_dir = e.file_type().map_err(io_err)?.is_dir();
        top.push((PathBuf::from(e.file_name()), is_dir));
    }
    Ok(top)
}

/// Smart Extract through an external archiver: validate the listing first
/// (zip-slip), extract into staging (`CREATE_NO_WINDOW`), verify the staged
/// tree, unwrap a `.tar.xz` inner tar with the built-in engine, then move.
fn smart_extract_external(path: &Path, format: SourceFormat, a: &Archiver, progress: Progress, cancel: &CancelState) -> Result<PathBuf, String> {
    let (exe, cli) = (a.exe.as_deref().ok_or_else(|| crate::tr!("压缩软件不可用", "Archiver unavailable"))?, a.cli.ok_or_else(|| crate::tr!("压缩软件不可用", "Archiver unavailable"))?);
    if let Some(listing) = archivers::list(a, path, Duration::from_secs(20)) {
        for (raw, _) in &listing {
            sanitize_entry(raw)?;
        }
    }
    let parent = path.parent().ok_or_else(|| crate::tr!("压缩包没有所在文件夹", "The archive has no parent folder"))?;
    let stem = archive_stem(path);
    let (staging, root) = new_staging(parent, &stem)?;
    cancel.check()?;
    archivers::run(exe, &archivers::extract_args(cli, path, &staging.0), Some(parent), progress, cancel)?;
    let mut entries = verify_staged(&staging.0, &root)?;
    if format == SourceFormat::TarXz {
        if let [(inner, false)] = entries.as_slice() {
            if inner.extension().is_some_and(|e| e.eq_ignore_ascii_case("tar")) {
                let tar_path = staging.0.join(inner);
                let (inner_staging, inner_root) = new_staging(parent, &stem)?;
                let mut sink = Sink { staging: &inner_staging.0, root: inner_root, last_dir: None, entries: Vec::new() };
                extract_tar(&tar_path, false, &mut sink, &mut |_| {}, cancel)?;
                cancel.check()?;
                let out = finish_from_staging(&inner_staging, parent, &stem, &sink.entries)?;
                tracing::info!("smart extract ({}): {} → {}", a.name, path.display(), out.display());
                return Ok(out);
            }
        }
    }
    if entries.is_empty() {
        return Err(crate::tr!("压缩包是空的", "The archive is empty"));
    }
    entries.sort();
    let out = finish_from_staging(&staging, parent, &stem, &entries)?;
    tracing::info!("smart extract ({}): {} → {} ({} top-level item(s))", a.name, path.display(), out.display(), entries.len());
    Ok(out)
}

/// Smart Extract with the given archiver (built-in for the tar family).
pub fn smart_extract_with(path: &Path, a: &Archiver, progress: Progress, cancel: &CancelState) -> Result<PathBuf, String> {
    let format = format_of(path).ok_or_else(|| crate::tr!("不是受支持的压缩包", "Not a supported archive"))?;
    if uses_external(format, a)? {
        smart_extract_external(path, format, a, progress, cancel)
    } else {
        smart_extract(path, progress, cancel)
    }
}

pub fn smart_extract_with_config(path: &Path, cfg: &ArchiveConfig, progress: Progress, cancel: &CancelState) -> Result<PathBuf, String> {
    smart_extract_with(path, &cfg.resolve(), progress, cancel)
}

// ───────────────────────────── compress ─────────────────────────────

/// Name of the zip for a selection: `<first_name>.zip`, or `<parent_name>.zip` for several items.
pub fn zip_base_name(paths: &[PathBuf]) -> String {
    let first = &paths[0];
    let name = if paths.len() == 1 {
        let is_dir = first.is_dir();
        if is_dir { first.file_name() } else { first.file_stem() }.map(|n| n.to_string_lossy().into_owned())
    } else {
        first.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned())
    };
    name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Archive".into())
}

struct Item {
    abs: PathBuf,
    rel: String,
    is_dir: bool,
    size: u64,
    modified: Option<zip::DateTime>,
}

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Days since 1970-01-01 → (y, m, d) (Howard Hinnant's civil_from_days).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn zip_time(md: &fs::Metadata) -> Option<zip::DateTime> {
    let secs = md.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    zip::DateTime::from_date_and_time(u16::try_from(y).ok()?, m as u8, d as u8, (t / 3600) as u8, ((t / 60) % 60) as u8, (t % 60) as u8).ok()
}

fn collect(abs: &Path, rel: String, out: &mut Vec<Item>) -> Result<(), String> {
    let md = fs::symlink_metadata(abs).map_err(|e| format!("{}: {e}", abs.display()))?;
    if md.file_type().is_symlink() || md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        tracing::debug!("compress: skipped link {}", abs.display());
        return Ok(());
    }
    let modified = zip_time(&md);
    if md.is_dir() {
        out.push(Item { abs: abs.to_path_buf(), rel: format!("{rel}/"), is_dir: true, size: 0, modified });
        let mut children: Vec<_> = fs::read_dir(abs).map_err(|e| format!("{}: {e}", abs.display()))?.filter_map(Result::ok).collect();
        children.sort_by_key(|c| c.file_name());
        for c in children {
            collect(&c.path(), format!("{rel}/{}", c.file_name().to_string_lossy()), out)?;
        }
    } else {
        out.push(Item { abs: abs.to_path_buf(), rel, is_dir: false, size: md.len(), modified });
    }
    Ok(())
}

/// Removes our own partial output file unless disarmed.
struct Partial(Option<PathBuf>);
impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

/// Compresses `paths` (same folder) into a new zip next to them. Returns it.
pub fn compress_to_zip(paths: &[PathBuf], progress: Progress, cancel: &CancelState) -> Result<PathBuf, String> {
    use zip::write::SimpleFileOptions;
    let (parent, items) = gather(paths)?;
    let total: u64 = items.iter().map(|i| i.size).sum();
    let out = unique_path(&parent, &zip_base_name(paths), Some("zip"), |p| p.exists());
    let file = File::create_new(&out).map_err(|e| crate::tr!("无法创建 {}：{e}", "Could not create {}: {e}", out.display()))?;
    let mut partial = Partial(Some(out.clone()));
    let mut zip = zip::ZipWriter::new(BufWriter::new(file));
    let base = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut buf = vec![0u8; COPY_CHUNK];
    let mut done = 0u64;
    for it in &items {
        cancel.check()?;
        let mut opts = base.large_file(it.size >= 0xFFFF_FFFF);
        if let Some(t) = it.modified {
            opts = opts.last_modified_time(t);
        }
        if it.is_dir {
            zip.add_directory(it.rel.as_str(), opts).map_err(io_err)?;
            continue;
        }
        zip.start_file(it.rel.as_str(), opts).map_err(io_err)?;
        let mut src = File::open(&it.abs).map_err(|e| format!("{}: {e}", it.abs.display()))?;
        loop {
            cancel.check()?;
            let k = src.read(&mut buf).map_err(|e| format!("{}: {e}", it.abs.display()))?;
            if k == 0 {
                break;
            }
            zip.write_all(&buf[..k]).map_err(io_err)?;
            done += k as u64;
            progress(pct(done, total));
        }
    }
    cancel.check()?;
    zip.finish().map_err(io_err)?.flush().map_err(io_err)?;
    partial.0 = None;
    tracing::info!("compress: {} item(s) → {} ({total} bytes in)", paths.len(), out.display());
    Ok(out)
}

/// Items of a selection (same folder), links skipped.
fn gather(paths: &[PathBuf]) -> Result<(PathBuf, Vec<Item>), String> {
    if paths.is_empty() {
        return Err(crate::tr!("没有可压缩的内容", "Nothing to compress"));
    }
    let parent = paths[0].parent().ok_or_else(|| crate::tr!("选中项没有所在文件夹", "The selection has no parent folder"))?.to_path_buf();
    let mut items = Vec::new();
    for p in paths {
        let name = p.file_name().ok_or_else(|| crate::tr!("无法压缩 {}", "Cannot compress {}", p.display()))?.to_string_lossy().into_owned();
        collect(p, name, &mut items)?;
    }
    Ok((parent, items))
}

/// Built-in `.tar.gz` (links skipped, modification times kept).
pub fn compress_to_tar_gz(paths: &[PathBuf], progress: Progress, cancel: &CancelState) -> Result<PathBuf, String> {
    let (parent, items) = gather(paths)?;
    let total: u64 = items.iter().map(|i| i.size).sum();
    let out = unique_path(&parent, &zip_base_name(paths), Some("tar.gz"), |p| p.exists());
    let file = File::create_new(&out).map_err(|e| crate::tr!("无法创建 {}：{e}", "Could not create {}: {e}", out.display()))?;
    let mut partial = Partial(Some(out.clone()));
    let enc = flate2::write::GzEncoder::new(BufWriter::new(file), flate2::Compression::default());
    let mut tar = tar::Builder::new(enc);
    tar.follow_symlinks(false);
    let mut done = 0u64;
    for it in &items {
        cancel.check()?;
        let rel = it.rel.trim_end_matches('/');
        if it.is_dir {
            tar.append_dir(rel, &it.abs).map_err(|e| format!("{rel}：{e}"))?;
            continue;
        }
        let f = File::open(&it.abs).map_err(|e| format!("{}：{e}", it.abs.display()))?;
        let mut header = tar::Header::new_gnu();
        header.set_metadata(&f.metadata().map_err(|e| format!("{rel}：{e}"))?);
        // Same header as `append_file`, but the data stream stops on cancel.
        tar.append_data(&mut header, rel, CancelRead { inner: f, cancel }).map_err(|e| format!("{rel}：{e}"))?;
        done += it.size;
        progress(pct(done, total));
    }
    cancel.check()?;
    tar.into_inner().map_err(io_err)?.finish().map_err(io_err)?.flush().map_err(io_err)?;
    partial.0 = None;
    tracing::info!("compress (tar.gz): {} item(s) → {} ({total} bytes in)", paths.len(), out.display());
    Ok(out)
}

/// Compress with the configured archiver and format (unsupported formats fall
/// back to `.zip`; `.tar.gz` always uses the built-in engine). External tools
/// run with `CREATE_NO_WINDOW` in the selection's folder; a failed run leaves
/// no partial output behind.
pub fn compress_with(paths: &[PathBuf], a: &Archiver, wanted: ArchiveFormat, progress: Progress, cancel: &CancelState) -> Result<PathBuf, String> {
    let format = archivers::effective_format(a.cli, wanted);
    match (format, a.cli, a.exe.as_deref()) {
        (ArchiveFormat::TarGz, _, _) => compress_to_tar_gz(paths, progress, cancel),
        (_, None, _) | (_, _, None) => compress_to_zip(paths, progress, cancel),
        (_, Some(cli), Some(exe)) => {
            if paths.is_empty() {
                return Err(crate::tr!("没有可压缩的内容", "Nothing to compress"));
            }
            let parent = paths[0].parent().ok_or_else(|| crate::tr!("选中项没有所在文件夹", "The selection has no parent folder"))?;
            let inputs: Vec<OsString> = paths.iter().filter_map(|p| p.file_name().map(|n| n.to_owned())).collect();
            let out = unique_path(parent, &zip_base_name(paths), Some(format.ext()), |p| p.exists());
            let mut partial = Partial(Some(out.clone()));
            archivers::run(exe, &archivers::compress_args(cli, format, &out, &inputs), Some(parent), progress, cancel)?;
            if !out.is_file() {
                return Err(crate::tr!("{} 没有生成 {}", "{} did not produce {}", a.name, display(&out)));
            }
            partial.0 = None;
            tracing::info!("compress ({}): {} item(s) → {}", a.name, paths.len(), out.display());
            Ok(out)
        }
    }
}

pub fn compress_with_config(paths: &[PathBuf], cfg: &ArchiveConfig, progress: Progress, cancel: &CancelState) -> Result<PathBuf, String> {
    compress_with(paths, &cfg.resolve(), cfg.format, progress, cancel)
}

fn display(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn tmp() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("fluentos-archive-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn write(p: &Path, s: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
    fn noop() -> impl FnMut(u8) {
        |_| {}
    }

    #[test]
    fn zip_slip_names_are_rejected() {
        for bad in ["../evil.txt", "/etc/passwd", r"C:\Windows\foo", "a/../../b", r"\\server\share\x", r"..\x", "ok/.../x", "CON", "dir/nul.txt", "a/b\u{1}c", "x:stream"] {
            assert!(sanitize_entry(bad).is_err(), "{bad} must be rejected");
        }
        assert_eq!(sanitize_entry("./a/b.txt").unwrap(), Some(PathBuf::from(r"a\b.txt")));
        assert_eq!(sanitize_entry(r"dir\sub/").unwrap(), Some(PathBuf::from(r"dir\sub")));
        assert_eq!(sanitize_entry("./").unwrap(), None);
        assert_eq!(sanitize_entry("console.log").unwrap(), Some(PathBuf::from("console.log")));
    }

    #[test]
    fn layout_single_root_vs_loose() {
        let e = |v: &[(&str, bool)]| v.iter().map(|(p, d)| (PathBuf::from(p), *d)).collect::<Vec<_>>();
        assert_eq!(analyze_layout(&e(&[("proj", true), ("proj/a.txt", false), ("__MACOSX/proj/._a", false)])), RootLayout::SingleRootFolder { name: "proj".into() });
        // Implicit directory (no explicit dir entry).
        assert_eq!(analyze_layout(&e(&[("proj/a.txt", false), ("proj/b/c", false)])), RootLayout::SingleRootFolder { name: "proj".into() });
        assert_eq!(analyze_layout(&e(&[("a.txt", false), ("b.txt", false)])), RootLayout::LooseRoot { count: 2, files_only: true });
        assert_eq!(analyze_layout(&e(&[("a.txt", false)])), RootLayout::LooseRoot { count: 1, files_only: true });
        assert_eq!(analyze_layout(&e(&[("src/x", false), ("README.md", false)])), RootLayout::LooseRoot { count: 2, files_only: false });
        assert_eq!(subtitle(&RootLayout::SingleRootFolder { name: "x".into() }, "x", None), "1 个文件夹 · 直接解压");
        assert_eq!(subtitle(&RootLayout::LooseRoot { count: 18, files_only: true }, "design-system", None), "18 个文件 · 解压到 design-system/");
        assert_eq!(subtitle(&RootLayout::LooseRoot { count: 3, files_only: false }, "p", None), "3 项 · 解压到 p/");
        crate::i18n::with_lang(crate::i18n::Lang::EnUs, || {
            assert_eq!(subtitle(&RootLayout::SingleRootFolder { name: "x".into() }, "x", None), "1 folder · extract as is");
            assert_eq!(subtitle(&RootLayout::LooseRoot { count: 18, files_only: true }, "design-system", None), "18 files · extract to design-system/");
            assert_eq!(subtitle(&RootLayout::Unknown, "p", Some("../x")), "Blocked · unsafe paths in archive");
            assert_eq!(crate::win32::jobs::JobKind::Extract.title(true), "Smart extract finished");
            assert_eq!(crate::i18n::new_text_name(), "New Text Document");
        });
        assert_eq!(archive_stem(Path::new(r"C:\a\pack.tar.gz")), "pack");
        assert_eq!(archive_stem(Path::new(r"C:\a\My.Pack.ZIP")), "My.Pack");
    }

    /// `proj/` with 8 files of 256 KiB (several copy chunks each).
    fn big_project(d: &Path) {
        let body = "x".repeat(256 * 1024);
        for i in 0..8 {
            write(&d.join(format!(r"proj\f{i}.bin")), &body);
        }
    }
    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn cancelled_compress_leaves_no_partial_archive() {
        let d = tmp();
        big_project(&d);
        // Pre-cancelled: refused before anything lasting is written.
        let pre = CancelState::new();
        pre.cancel();
        assert_eq!(compress_to_zip(&[d.join("proj")], &mut noop(), &pre), Err(crate::win32::jobs::cancelled_message()));
        assert!(compress_to_tar_gz(&[d.join("proj")], &mut noop(), &pre).is_err());
        assert_eq!(names(&d), ["proj"], "no .zip / .tar.gz left");
        // Cancelled mid-way (from the progress callback, like the dialog's 取消).
        for tgz in [false, true] {
            let c = CancelState::new();
            let mut calls = 0;
            let mut cancel_at_20 = |p: u8| {
                calls += 1;
                if p >= 20 {
                    c.cancel();
                }
            };
            let r = if tgz { compress_to_tar_gz(&[d.join("proj")], &mut cancel_at_20, &c) } else { compress_to_zip(&[d.join("proj")], &mut cancel_at_20, &c) };
            assert!(r.is_err() && c.is_cancelled(), "tgz={tgz}: {r:?}");
            assert!(calls >= 2, "progress ran before the cancel");
            assert_eq!(names(&d), ["proj"], "tgz={tgz}: partial archive removed");
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn cancelled_extract_leaves_no_staging_folder() {
        let d = tmp();
        big_project(&d);
        let zip = compress_to_zip(&[d.join("proj")], &mut noop(), &CancelState::new()).unwrap();
        let tgz = compress_to_tar_gz(&[d.join("proj")], &mut noop(), &CancelState::new()).unwrap();
        fs::remove_dir_all(d.join("proj")).unwrap();
        for archive in [&zip, &tgz] {
            let pre = CancelState::new();
            pre.cancel();
            assert!(smart_extract(archive, &mut noop(), &pre).is_err());
            let c = CancelState::new();
            let r = smart_extract(archive, &mut |p| {
                if p >= 10 {
                    c.cancel();
                }
            }, &c);
            assert!(r.is_err() && c.is_cancelled(), "{r:?}");
            assert_eq!(names(&d), ["proj.tar.gz", "proj.zip"], "no staging folder or half-extracted output");
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn single_folder_round_trip_never_overwrites() {
        let d = tmp();
        write(&d.join(r"proj\a.txt"), "alpha");
        write(&d.join(r"proj\sub\b.txt"), "beta");
        let zip = compress_to_zip(&[d.join("proj")], &mut noop(), &CancelState::new()).unwrap();
        assert_eq!(zip, d.join("proj.zip"));
        let s = inspect_archive(&zip).unwrap();
        assert_eq!(s.layout, RootLayout::SingleRootFolder { name: "proj".into() });
        assert_eq!(s.subtitle, "1 个文件夹 · 直接解压");
        // `proj` exists → `proj_1`, no `proj/proj` nesting.
        let out = smart_extract(&zip, &mut noop(), &CancelState::new()).unwrap();
        assert_eq!(out, d.join("proj_1"));
        assert_eq!(fs::read_to_string(out.join(r"sub\b.txt")).unwrap(), "beta");
        assert_eq!(fs::read_to_string(d.join(r"proj\a.txt")).unwrap(), "alpha", "source untouched");
        // Second compress gets a suffix too.
        assert_eq!(compress_to_zip(&[d.join("proj")], &mut noop(), &CancelState::new()).unwrap(), d.join("proj_1.zip"));
        // No staging folder left behind.
        assert!(!fs::read_dir(&d).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("fluent-extract")));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn loose_round_trip_creates_a_folder() {
        let d = tmp();
        let src = d.join("design-system");
        write(&src.join("a.css"), "a");
        write(&src.join("b.css"), "b");
        let zip = compress_to_zip(&[src.join("a.css"), src.join("b.css")], &mut noop(), &CancelState::new()).unwrap();
        assert_eq!(zip, src.join("design-system.zip"), "multi-select → <parent>.zip");
        let s = inspect_archive(&zip).unwrap();
        assert_eq!(s.layout, RootLayout::LooseRoot { count: 2, files_only: true });
        let out = smart_extract(&zip, &mut noop(), &CancelState::new()).unwrap();
        assert_eq!(out, src.join("design-system"));
        assert_eq!(fs::read_to_string(out.join("b.css")).unwrap(), "b");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn tar_gz_round_trip() {
        let d = tmp();
        let tgz = d.join("bundle.tgz");
        {
            let enc = flate2::write::GzEncoder::new(File::create(&tgz).unwrap(), flate2::Compression::fast());
            let mut b = tar::Builder::new(enc);
            for (name, body) in [("bundle/x.txt", "x"), ("bundle/y/z.txt", "z")] {
                let mut h = tar::Header::new_gnu();
                h.set_size(body.len() as u64);
                h.set_mode(0o644);
                h.set_cksum();
                b.append_data(&mut h, name, body.as_bytes()).unwrap();
            }
            b.into_inner().unwrap().finish().unwrap();
        }
        assert_eq!(inspect_archive(&tgz).unwrap().layout, RootLayout::SingleRootFolder { name: "bundle".into() });
        let out = smart_extract(&tgz, &mut noop(), &CancelState::new()).unwrap();
        assert_eq!(out, d.join("bundle"));
        assert_eq!(fs::read_to_string(out.join(r"y\z.txt")).unwrap(), "z");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn malicious_zip_is_refused_without_side_effects() {
        let d = tmp();
        let inner = d.join("inner");
        fs::create_dir_all(&inner).unwrap();
        let zip_path = inner.join("evil.zip");
        {
            let mut z = zip::ZipWriter::new(File::create(&zip_path).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("good.txt", o).unwrap();
            z.write_all(b"ok").unwrap();
            z.start_file("../evil.txt", o).unwrap();
            z.write_all(b"pwned").unwrap();
            z.finish().unwrap();
        }
        let s = inspect_archive(&zip_path).unwrap();
        assert_eq!(s.unsafe_entry.as_deref(), Some("../evil.txt"));
        assert!(s.subtitle.starts_with("已阻止"));
        let err = smart_extract(&zip_path, &mut noop(), &CancelState::new()).unwrap_err();
        assert!(err.contains("路径穿越"), "{err}");
        assert!(!d.join("evil.txt").exists());
        let left: Vec<_> = fs::read_dir(&inner).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("evil.zip")], "no staging or partial output");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn external_listing_layout_and_zip_slip() {
        let p = Path::new(r"C:\D\pack.7z");
        let single = archivers::parse_7z_slt("Path = proj\nFolder = +\n\nPath = proj\\a.txt\nFolder = -\n\nPath = proj\\sub\\b.txt\nFolder = -\n");
        let s = summarize_listing(p, SourceFormat::SevenZ, &single);
        assert_eq!(s.layout, RootLayout::SingleRootFolder { name: "proj".into() });
        assert_eq!(s.subtitle, "1 个文件夹 · 直接解压");
        assert!(s.unsafe_entry.is_none());
        let loose = archivers::parse_7z_slt("Path = a.txt\nFolder = -\n\nPath = b.txt\nFolder = -\n\nPath = __MACOSX\\._a\nFolder = -\n");
        let s = summarize_listing(p, SourceFormat::SevenZ, &loose);
        assert_eq!(s.layout, RootLayout::LooseRoot { count: 2, files_only: true });
        assert_eq!(s.subtitle, "2 个文件 · 解压到 pack/");
        for evil in [r"..\evil.dll", r"C:\Windows\x", r"\\srv\share\x", "ok/../../x", "CON"] {
            let l = archivers::parse_7z_slt(&format!("Path = good.txt\n\nPath = {evil}\n"));
            let s = summarize_listing(p, SourceFormat::SevenZ, &l);
            assert_eq!(s.unsafe_entry.as_deref(), Some(evil), "{evil} must be blocked");
            assert!(s.subtitle.starts_with("已阻止"));
        }
        assert_eq!(format_of(Path::new("a.TAR.XZ")), Some(SourceFormat::TarXz));
        assert_eq!(format_of(Path::new("a.rar")), Some(SourceFormat::Rar));
        assert_eq!(archive_stem(Path::new(r"C:\a\pack.tar.xz")), "pack");
        assert_eq!(archive_stem(Path::new(r"C:\a\My.Set.7z")), "My.Set");
        // Built-in engine refuses .7z / .rar with a pointer to Settings.
        assert!(uses_external(SourceFormat::SevenZ, &Archiver::builtin()).unwrap_err().contains("7-Zip"));
        assert_eq!(uses_external(SourceFormat::TarGz, &Archiver::builtin()), Ok(false));
    }

    #[test]
    fn staged_tree_verification() {
        let d = tmp();
        let st = d.join("stage");
        write(&st.join(r"proj\a.txt"), "a");
        let root = fs::canonicalize(&st).unwrap();
        assert_eq!(verify_staged(&st, &root).unwrap(), vec![(PathBuf::from("proj"), true)]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn builtin_tar_gz_compress_round_trip_and_collisions() {
        let d = tmp();
        write(&d.join(r"proj\a.txt"), "alpha");
        write(&d.join(r"proj\sub\b.txt"), "beta");
        let b = Archiver::builtin();
        // .7z is not available built-in → .zip; .tar.gz stays.
        let z = compress_with(&[d.join("proj")], &b, ArchiveFormat::SevenZ, &mut noop(), &CancelState::new()).unwrap();
        assert_eq!(z, d.join("proj.zip"));
        let t = compress_with(&[d.join("proj")], &b, ArchiveFormat::TarGz, &mut noop(), &CancelState::new()).unwrap();
        assert_eq!(t, d.join("proj.tar.gz"));
        assert_eq!(compress_to_tar_gz(&[d.join("proj")], &mut noop(), &CancelState::new()).unwrap(), d.join("proj_1.tar.gz"), "never overwrites");
        assert_eq!(inspect_with(&t, &b).unwrap().layout, RootLayout::SingleRootFolder { name: "proj".into() });
        let out = smart_extract_with(&t, &b, &mut noop(), &CancelState::new()).unwrap();
        assert_eq!(out, d.join("proj_1"));
        assert_eq!(fs::read_to_string(out.join(r"sub\b.txt")).unwrap(), "beta");
        fs::remove_dir_all(&d).unwrap();
    }

    /// Manual: round trip through a real 7-Zip (`cargo test seven_zip_live -- --ignored`).
    #[test]
    #[ignore]
    fn seven_zip_live() {
        let a = archivers::resolve(archivers::ArchiverKind::SevenZip, None);
        assert_eq!(a.kind, archivers::ArchiverKind::SevenZip, "7-Zip not installed");
        let d = tmp();
        write(&d.join(r"proj\a.txt"), "alpha");
        let z = compress_with(&[d.join("proj")], &a, ArchiveFormat::SevenZ, &mut noop(), &CancelState::new()).unwrap();
        assert_eq!(z, d.join("proj.7z"));
        let s = inspect_with(&z, &a).unwrap();
        assert_eq!(s.layout, RootLayout::SingleRootFolder { name: "proj".into() });
        let out = smart_extract_with(&z, &a, &mut noop(), &CancelState::new()).unwrap();
        assert_eq!(out, d.join("proj_1"));
        assert_eq!(fs::read_to_string(out.join("a.txt")).unwrap(), "alpha");
        fs::remove_dir_all(&d).unwrap();
    }

    /// Manual: a real 7-Zip run is terminated on cancel and leaves no
    /// `.7z` behind (`cargo test seven_zip_live_cancel -- --ignored`).
    #[test]
    #[ignore]
    fn seven_zip_live_cancel() {
        let a = archivers::resolve(archivers::ArchiverKind::SevenZip, None);
        assert_eq!(a.kind, archivers::ArchiverKind::SevenZip, "7-Zip not installed");
        let d = tmp();
        // 64 MiB of incompressible bytes: LZMA2 needs seconds for it.
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let data: Vec<u8> = (0..64 * 1024 * 1024 / 8)
            .flat_map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x.to_le_bytes()
            })
            .collect();
        fs::create_dir_all(d.join("proj")).unwrap();
        fs::write(d.join("proj").join("noise.bin"), &data).unwrap();
        let c = CancelState::new();
        let mut cancelled_at = None;
        let r = compress_with(&[d.join("proj")], &a, ArchiveFormat::SevenZ, &mut |_| {
            if cancelled_at.is_none() {
                cancelled_at = Some(std::time::Instant::now());
                c.cancel();
            }
        }, &c);
        let after = cancelled_at.expect("7-Zip reported progress").elapsed();
        assert_eq!(r, Err(crate::win32::jobs::cancelled_message()));
        assert!(after < Duration::from_millis(1500), "returned {after:?} after cancel");
        assert_eq!(names(&d), ["proj"], "no partial .7z");
        eprintln!("7-Zip terminated; run returned {after:?} after cancel");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_790), (2026, 12, 3));
    }
}
