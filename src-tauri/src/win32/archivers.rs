//! External archivers (7-Zip, NanaZip, Bandizip, WinRAR) behind the Smart
//! Capsule's Compress and Smart Extract, plus the built-in Rust engine.
//!
//! * Detection: registry (`SOFTWARE\7-Zip`, `SOFTWARE\WinRAR`, `SOFTWARE\Bandizip`
//!   in HKLM / HKCU), the usual install folders, `PATH` and app-execution aliases
//!   (NanaZip is MSIX: `%LOCALAPPDATA%\Microsoft\WindowsApps\NanaZipC.exe`).
//! * Every CLI runs with `CREATE_NO_WINDOW` (no console flash) on the job
//!   worker; listing runs with a short budget and is killed when it overruns.
//! * The argument builders and listing parsers are pure and unit-tested; the
//!   zip-slip validator is the one in `archive` (`sanitize_entry`).

use crate::win32::jobs::CancelState;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

/// `CREATE_NO_WINDOW`: console programs get no window at all.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArchiverKind {
    #[default]
    Builtin,
    SevenZip,
    NanaZip,
    Bandizip,
    WinRar,
    Custom,
}

impl ArchiverKind {
    pub fn display(self) -> &'static str {
        match self {
            Self::Builtin => crate::i18n::pick("内置引擎", "Built-in engine"),
            Self::SevenZip => "7-Zip",
            Self::NanaZip => "NanaZip",
            Self::Bandizip => "Bandizip",
            Self::WinRar => "WinRAR",
            Self::Custom => crate::i18n::pick("自定义", "Custom"),
        }
    }
}

/// Output format of Compress.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveFormat {
    #[default]
    Zip,
    SevenZ,
    TarGz,
    Rar,
}

impl ArchiveFormat {
    pub fn ext(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZ => "7z",
            Self::TarGz => "tar.gz",
            Self::Rar => "rar",
        }
    }
}

/// Command-line dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cli {
    /// `7z.exe` / `7za.exe` / `7zz.exe` / `NanaZipC.exe`.
    SevenZip,
    /// Bandizip `bz.exe`.
    Bandizip,
    /// `WinRAR.exe` (GUI binary with a full command line, `-ibck` = background).
    WinRar,
}

/// Formats Compress can write with `cli` (`None` = built-in engine).
pub fn formats_for(cli: Option<Cli>) -> &'static [ArchiveFormat] {
    match cli {
        None => &[ArchiveFormat::Zip, ArchiveFormat::TarGz],
        Some(Cli::SevenZip | Cli::Bandizip) => &[ArchiveFormat::Zip, ArchiveFormat::SevenZ, ArchiveFormat::TarGz],
        Some(Cli::WinRar) => &[ArchiveFormat::Zip, ArchiveFormat::Rar],
    }
}

/// The configured format, or `.zip` when the archiver cannot write it.
pub fn effective_format(cli: Option<Cli>, wanted: ArchiveFormat) -> ArchiveFormat {
    if formats_for(cli).contains(&wanted) {
        wanted
    } else {
        ArchiveFormat::Zip
    }
}

/// Archive extensions Smart Extract accepts with `cli` (`None` = built-in).
pub fn extract_exts(cli: Option<Cli>) -> &'static [&'static str] {
    match cli {
        None => &["zip", "tar", "tar.gz", "tgz"],
        Some(_) => &["zip", "7z", "rar", "tar", "tar.gz", "tgz", "tar.xz", "txz", "xz"],
    }
}

/// Lower-case archive extension of a file name (`pack.tar.gz` → `tar.gz`).
pub fn archive_ext(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    ["tar.gz", "tar.xz", "tgz", "txz", "tar", "zip", "7z", "rar", "xz"].into_iter().find(|e| n.ends_with(&format!(".{e}")))
}

/// Dialect from the program's file name (custom paths included).
pub fn cli_of_exe(exe: &Path) -> Option<Cli> {
    let name = exe.file_name()?.to_string_lossy().to_ascii_lowercase();
    match name.as_str() {
        "7z.exe" | "7za.exe" | "7zz.exe" | "7zg.exe" | "nanazipc.exe" | "nanazipg.exe" => Some(Cli::SevenZip),
        "bz.exe" | "bandizip.exe" => Some(Cli::Bandizip),
        "winrar.exe" | "rar.exe" => Some(Cli::WinRar),
        _ => None,
    }
}

fn os(s: impl Into<OsString>) -> OsString {
    s.into()
}

/// Compress arguments (`out` must not exist; `inputs` are names relative to the
/// working directory, i.e. the selection's folder).
pub fn compress_args(cli: Cli, format: ArchiveFormat, out: &Path, inputs: &[OsString]) -> Vec<OsString> {
    let mut a: Vec<OsString> = match cli {
        Cli::SevenZip => {
            let t = if format == ArchiveFormat::SevenZ { "-t7z" } else { "-tzip" };
            vec![os("a"), os(t), os("-y"), os("-bso0"), os("-bsp1"), os("-sccUTF-8"), os("--")]
        }
        Cli::Bandizip => {
            let fmt = if format == ArchiveFormat::SevenZ { "-fmt:7z" } else { "-fmt:zip" };
            vec![os("c"), os("-y"), os(fmt)]
        }
        Cli::WinRar => {
            let mut v = vec![os("a"), os("-ep1"), os("-ibck"), os("-y")];
            if format == ArchiveFormat::Zip {
                v.push(os("-afzip"));
            }
            v.push(os("--"));
            v
        }
    };
    a.push(out.as_os_str().to_owned());
    a.extend(inputs.iter().cloned());
    a
}

/// Extract-everything arguments into an (empty) staging folder.
pub fn extract_args(cli: Cli, archive: &Path, dest: &Path) -> Vec<OsString> {
    match cli {
        Cli::SevenZip => {
            let mut o = os("-o");
            o.push(dest.as_os_str());
            vec![os("x"), os("-y"), os("-bso0"), os("-bsp1"), os("-sccUTF-8"), o, os("--"), archive.as_os_str().to_owned()]
        }
        Cli::Bandizip => {
            let mut o = os("-o:");
            o.push(dest.as_os_str());
            vec![os("x"), os("-y"), o, archive.as_os_str().to_owned()]
        }
        Cli::WinRar => {
            // Trailing separator: WinRAR treats the last argument as the destination folder.
            let mut d = dest.as_os_str().to_owned();
            d.push("\\");
            vec![os("x"), os("-ibck"), os("-y"), os("-o-"), os("--"), archive.as_os_str().to_owned(), d]
        }
    }
}

/// Entries of `7z l -slt -ba` output: `(path, is_dir)` per `Path = …` block.
pub fn parse_7z_slt(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut cur: Option<(String, bool)> = None;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(p) = line.strip_prefix("Path = ") {
            if let Some(e) = cur.take() {
                out.push(e);
            }
            cur = Some((p.to_string(), false));
        } else if let Some(e) = cur.as_mut() {
            if line == "Folder = +" || line.strip_prefix("Attributes = ").is_some_and(|a| a.starts_with('D')) {
                e.1 = true;
            }
        }
    }
    out.extend(cur);
    out
}

/// One path per line (`Rar.exe lb`): directories are implicit.
pub fn parse_bare_list(text: &str) -> Vec<(String, bool)> {
    text.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.trim().is_empty()).map(|l| (l.to_string(), false)).collect()
}

// ───────────────────────────── detection ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedArchiver {
    pub kind: ArchiverKind,
    pub name: String,
    pub exe: String,
    pub formats: Vec<ArchiveFormat>,
}

/// A resolved archiver ready to run (`cli == None` = built-in engine).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archiver {
    pub kind: ArchiverKind,
    pub name: String,
    pub exe: Option<PathBuf>,
    pub cli: Option<Cli>,
    /// `Rar.exe` next to `WinRAR.exe` (console listing for `.rar`).
    pub rar_cli: Option<PathBuf>,
}

impl Archiver {
    pub fn builtin() -> Self {
        Self { kind: ArchiverKind::Builtin, name: ArchiverKind::Builtin.display().into(), exe: None, cli: None, rar_cli: None }
    }

    fn from_exe(kind: ArchiverKind, exe: PathBuf) -> Option<Self> {
        let cli = cli_of_exe(&exe)?;
        // WinRAR: prefer the full-featured WinRAR.exe for extract / compress.
        let (exe, rar_cli) = if cli == Cli::WinRar {
            let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
            let gui = dir.join("WinRAR.exe");
            let con = dir.join("Rar.exe");
            (if exists(&gui) { gui } else { exe }, exists(&con).then_some(con))
        } else {
            (exe, None)
        };
        let name = if kind == ArchiverKind::Custom {
            crate::tr!("自定义（{}）", "Custom ({})", exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        } else {
            kind.display().into()
        };
        Some(Self { kind, name, exe: Some(exe), cli: Some(cli), rar_cli })
    }
}

/// Exists without following links (app-execution aliases are reparse points).
fn exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

fn reg_string(root: windows::Win32::System::Registry::HKEY, subkey: &str, value: &str) -> Option<String> {
    use crate::win32::util::WideString;
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    let sk = WideString::new(subkey);
    let v = WideString::new(value);
    let mut buf = vec![0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: buffer size passed in bytes; RRF_RT_REG_SZ guarantees a terminated string.
    let r = unsafe { RegGetValueW(root, sk.pcwstr(), v.pcwstr(), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut bytes)) };
    if r.is_err() {
        return None;
    }
    let s = crate::win32::util::from_wide(&buf);
    (!s.trim().is_empty()).then_some(s)
}

fn reg_paths(subkey: &str, values: &[&str]) -> Vec<String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let mut out = Vec::new();
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for v in values {
            out.extend(reg_string(root, subkey, v));
        }
    }
    out
}

fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default()
}

fn program_dirs() -> Vec<PathBuf> {
    ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect()
}

fn candidates(kind: ArchiverKind) -> Vec<PathBuf> {
    let mut c: Vec<PathBuf> = Vec::new();
    let pf = program_dirs();
    let local = dirs::data_local_dir();
    match kind {
        ArchiverKind::SevenZip => {
            c.extend(reg_paths(r"SOFTWARE\7-Zip", &["Path64", "Path"]).into_iter().map(|d| PathBuf::from(d).join("7z.exe")));
            c.extend(pf.iter().map(|p| p.join(r"7-Zip\7z.exe")));
            c.extend(path_dirs().into_iter().map(|d| d.join("7z.exe")));
        }
        ArchiverKind::NanaZip => {
            c.extend(local.iter().map(|l| l.join(r"Microsoft\WindowsApps\NanaZipC.exe")));
            c.extend(path_dirs().into_iter().map(|d| d.join("NanaZipC.exe")));
        }
        ArchiverKind::Bandizip => {
            c.extend(reg_paths(r"SOFTWARE\Bandizip", &["ProgramFolder", "InstallPath"]).into_iter().map(|d| PathBuf::from(d).join("bz.exe")));
            c.extend(pf.iter().map(|p| p.join(r"Bandizip\bz.exe")));
            c.extend(local.iter().map(|l| l.join(r"Bandizip\bz.exe")));
            c.extend(path_dirs().into_iter().map(|d| d.join("bz.exe")));
        }
        ArchiverKind::WinRar => {
            c.extend(reg_paths(r"SOFTWARE\WinRAR", &["exe64", "exe32"]).into_iter().map(PathBuf::from));
            c.extend(pf.iter().map(|p| p.join(r"WinRAR\WinRAR.exe")));
            c.extend(path_dirs().into_iter().flat_map(|d| [d.join("WinRAR.exe"), d.join("Rar.exe")]));
        }
        ArchiverKind::Builtin | ArchiverKind::Custom => {}
    }
    c
}

static DETECTED: Mutex<Option<Vec<Archiver>>> = Mutex::new(None);

fn detect_installed() -> Vec<Archiver> {
    [ArchiverKind::SevenZip, ArchiverKind::NanaZip, ArchiverKind::Bandizip, ArchiverKind::WinRar]
        .into_iter()
        .filter_map(|k| candidates(k).into_iter().find(|p| exists(p)).and_then(|p| Archiver::from_exe(k, p)))
        .collect()
}

fn view(a: &Archiver) -> DetectedArchiver {
    DetectedArchiver {
        kind: a.kind,
        name: a.name.clone(),
        exe: a.exe.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        formats: formats_for(a.cli).to_vec(),
    }
}

/// Re-scans this PC: built-in engine first, then every archiver found.
pub fn detect_archivers() -> Vec<DetectedArchiver> {
    let found = detect_installed();
    let mut out = vec![view(&Archiver::builtin())];
    out.extend(found.iter().map(view));
    *crate::state::lock(&DETECTED) = Some(found);
    out
}

fn detected() -> Vec<Archiver> {
    let mut g = crate::state::lock(&DETECTED);
    g.get_or_insert_with(detect_installed).clone()
}

/// Startup log line: which archivers this PC has.
pub fn log_detected() {
    let list = detect_archivers();
    let names: Vec<String> = list.iter().skip(1).map(|a| format!("{} ({})", a.name, a.exe)).collect();
    tracing::info!("archivers detected: {}", if names.is_empty() { "none (built-in engine only)".into() } else { names.join(", ") });
}

/// Settings → runnable archiver. A provider that is no longer installed falls
/// back to the built-in engine.
pub fn resolve(kind: ArchiverKind, custom_exe: Option<&str>) -> Archiver {
    let found = match kind {
        ArchiverKind::Builtin => return Archiver::builtin(),
        ArchiverKind::Custom => custom_exe.map(|p| PathBuf::from(p.trim().trim_matches('"'))).filter(|p| p.is_file()).and_then(|p| Archiver::from_exe(ArchiverKind::Custom, p)),
        k => detected().into_iter().find(|a| a.kind == k),
    };
    found.unwrap_or_else(|| {
        tracing::warn!("archiver {kind:?} is not available; using the built-in engine");
        Archiver::builtin()
    })
}

/// Validates a user-picked archiver program (Settings → 自定义路径).
pub fn validate_custom(exe: &str) -> Result<String, String> {
    let p = PathBuf::from(exe.trim().trim_matches('"'));
    if !p.is_file() {
        return Err(crate::tr!("找不到程序：{}", "Program not found: {}", p.display()));
    }
    if cli_of_exe(&p).is_none() {
        return Err(crate::tr!("无法识别的压缩程序（支持 7z.exe、NanaZipC.exe、bz.exe、WinRAR.exe、Rar.exe）", "Unrecognized archiver (supported: 7z.exe, NanaZipC.exe, bz.exe, WinRAR.exe, Rar.exe)"));
    }
    Ok(p.to_string_lossy().into_owned())
}

// ───────────────────────────── running ─────────────────────────────

fn command(exe: &Path, args: &[OsString], cwd: Option<&Path>) -> Command {
    let mut c = Command::new(exe);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(CREATE_NO_WINDOW);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    c
}

fn decode(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap_or_else(|_| String::from_utf8_lossy(bytes).into_owned())
}

/// Lists an archive within `budget` (the child is killed when it overruns).
/// `None` = no listing (unsupported dialect, failure or timeout).
pub fn list(a: &Archiver, archive: &Path, budget: Duration) -> Option<Vec<(String, bool)>> {
    let (exe, args, slt): (&Path, Vec<OsString>, bool) = match a.cli? {
        Cli::SevenZip => (a.exe.as_deref()?, vec![os("l"), os("-slt"), os("-ba"), os("-sccUTF-8"), os("--"), archive.as_os_str().to_owned()], true),
        Cli::WinRar if archive_ext(&archive.to_string_lossy()) == Some("rar") => (a.rar_cli.as_deref()?, vec![os("lb"), os("--"), archive.as_os_str().to_owned()], false),
        _ => return None,
    };
    let mut child = command(exe, &args, None).stderr(Stdio::null()).spawn().map_err(|e| tracing::debug!("archive list spawn: {e}")).ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let out = match rx.recv_timeout(budget) {
        Ok(b) => b,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            tracing::debug!("archive listing exceeded {budget:?}; layout unknown");
            return None;
        }
    };
    let ok = child.wait().is_ok_and(|s| s.success());
    if !ok {
        return None;
    }
    let text = decode(&out);
    Some(if slt { parse_7z_slt(&text) } else { parse_bare_list(&text) })
}

/// Runs an extract / compress command to completion, reporting `NN%` progress
/// read from stdout (7-Zip `-bsp1`). Errors carry the tail of stderr.
///
/// v3.4-Polish 1: the child's PID is registered with `cancel`, so
/// `jobs::cancel` terminates it and the blocked stdout read returns at once;
/// a cancelled run returns `Err(已取消)` and the caller's guards clean up.
pub fn run(exe: &Path, args: &[OsString], cwd: Option<&Path>, progress: &mut dyn FnMut(u8), cancel: &CancelState) -> Result<(), String> {
    cancel.check()?;
    let mut child = command(exe, args, cwd).spawn().map_err(|e| crate::tr!("无法启动 {}：{e}", "Could not start {}: {e}", exe.display()))?;
    let _tracked = cancel.track_child(child.id());
    let mut stderr = child.stderr.take().ok_or("stderr")?;
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        buf
    });
    if let Some(mut stdout) = child.stdout.take() {
        let mut chunk = [0u8; 512];
        let mut digits = String::new();
        loop {
            let n = stdout.read(&mut chunk).unwrap_or(0);
            if n == 0 {
                break;
            }
            for &b in &chunk[..n] {
                match b {
                    b'0'..=b'9' => digits.push(b as char),
                    b'%' => {
                        if let Ok(p) = digits.parse::<u8>() {
                            progress(p.min(100));
                        }
                        digits.clear();
                    }
                    _ => digits.clear(),
                }
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let err = decode(&err_reader.join().unwrap_or_default());
    cancel.check()?;
    if status.success() {
        return Ok(());
    }
    let tail: String = err.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("").chars().take(160).collect();
    Err(match (status.code(), tail.is_empty()) {
        (Some(c), true) => crate::tr!("压缩程序返回错误代码 {c}", "The archiver exited with code {c}"),
        (_, false) => crate::tr!("压缩程序报错：{tail}", "Archiver error: {tail}"),
        _ => crate::tr!("压缩程序异常退出", "The archiver exited abnormally"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[OsString]) -> Vec<String> {
        v.iter().map(|x| x.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn format_compatibility() {
        assert_eq!(effective_format(None, ArchiveFormat::SevenZ), ArchiveFormat::Zip, "built-in cannot write .7z");
        assert_eq!(effective_format(None, ArchiveFormat::TarGz), ArchiveFormat::TarGz);
        assert_eq!(effective_format(Some(Cli::SevenZip), ArchiveFormat::SevenZ), ArchiveFormat::SevenZ);
        assert_eq!(effective_format(Some(Cli::Bandizip), ArchiveFormat::TarGz), ArchiveFormat::TarGz);
        assert_eq!(effective_format(Some(Cli::WinRar), ArchiveFormat::SevenZ), ArchiveFormat::Zip);
        assert_eq!(effective_format(Some(Cli::WinRar), ArchiveFormat::Rar), ArchiveFormat::Rar);
        assert_eq!(effective_format(Some(Cli::SevenZip), ArchiveFormat::Rar), ArchiveFormat::Zip);
        assert!(extract_exts(None).contains(&"tgz") && !extract_exts(None).contains(&"7z"));
        assert!(extract_exts(Some(Cli::Bandizip)).contains(&"rar"));
        assert_eq!(archive_ext("A.TAR.GZ"), Some("tar.gz"));
        assert_eq!(archive_ext("x.tar.xz"), Some("tar.xz"));
        assert_eq!(archive_ext("p.7z"), Some("7z"));
        assert_eq!(archive_ext("notes.txt"), None);
        assert_eq!(cli_of_exe(Path::new(r"C:\Program Files\7-Zip\7z.exe")), Some(Cli::SevenZip));
        assert_eq!(cli_of_exe(Path::new(r"C:\x\NanaZipC.exe")), Some(Cli::SevenZip));
        assert_eq!(cli_of_exe(Path::new(r"C:\x\bz.exe")), Some(Cli::Bandizip));
        assert_eq!(cli_of_exe(Path::new(r"C:\x\Rar.exe")), Some(Cli::WinRar));
        assert_eq!(cli_of_exe(Path::new(r"C:\x\notepad.exe")), None);
    }

    #[test]
    fn cli_arguments() {
        let out = Path::new(r"C:\D\proj.7z");
        let inputs = [os("proj"), os("-weird name")];
        assert_eq!(s(&compress_args(Cli::SevenZip, ArchiveFormat::SevenZ, out, &inputs)), ["a", "-t7z", "-y", "-bso0", "-bsp1", "-sccUTF-8", "--", r"C:\D\proj.7z", "proj", "-weird name"]);
        assert_eq!(s(&compress_args(Cli::SevenZip, ArchiveFormat::Zip, Path::new("o.zip"), &inputs[..1]))[1], "-tzip");
        assert_eq!(s(&compress_args(Cli::Bandizip, ArchiveFormat::SevenZ, out, &inputs[..1])), ["c", "-y", "-fmt:7z", r"C:\D\proj.7z", "proj"]);
        assert_eq!(s(&compress_args(Cli::WinRar, ArchiveFormat::Zip, Path::new("o.zip"), &inputs[..1])), ["a", "-ep1", "-ibck", "-y", "-afzip", "--", "o.zip", "proj"]);
        assert_eq!(s(&compress_args(Cli::WinRar, ArchiveFormat::Rar, Path::new("o.rar"), &inputs[..1])), ["a", "-ep1", "-ibck", "-y", "--", "o.rar", "proj"]);
        let (a, d) = (Path::new(r"C:\D\p.7z"), Path::new(r"C:\D\.p.fluent-extract"));
        assert_eq!(s(&extract_args(Cli::SevenZip, a, d)), ["x", "-y", "-bso0", "-bsp1", "-sccUTF-8", r"-oC:\D\.p.fluent-extract", "--", r"C:\D\p.7z"]);
        assert_eq!(s(&extract_args(Cli::Bandizip, a, d)), ["x", "-y", r"-o:C:\D\.p.fluent-extract", r"C:\D\p.7z"]);
        assert_eq!(s(&extract_args(Cli::WinRar, a, d)), ["x", "-ibck", "-y", "-o-", "--", r"C:\D\p.7z", r"C:\D\.p.fluent-extract\"]);
    }

    #[test]
    fn parses_7z_technical_listing() {
        let text = "Path = proj\r\nFolder = +\r\nSize = 0\r\n\r\nPath = proj\\a.txt\r\nFolder = -\r\nSize = 5\r\n\r\nPath = proj\\sub\r\nAttributes = D....\r\n\r\nPath = proj\\sub\\b.txt\r\nSize = 4\r\n";
        assert_eq!(
            parse_7z_slt(text),
            vec![("proj".into(), true), (r"proj\a.txt".into(), false), (r"proj\sub".into(), true), (r"proj\sub\b.txt".into(), false)]
        );
        assert!(parse_7z_slt("").is_empty());
        assert_eq!(parse_bare_list("a.txt\r\n\r\nsub\\b.txt\n"), vec![("a.txt".into(), false), (r"sub\b.txt".into(), false)]);
    }
}
