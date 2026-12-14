//! v4.2-Step 2: Spacebar QuickLook — file classification and the preview
//! payload the `context-overlay` WebView renders (`OverlayMode::QuickLook`).
//!
//! Everything here is plain file I/O (no COM, no UI): it runs on the blocking
//! pool / `fluent-ctx`, never on a UI thread. Images and audio / video are
//! never sent through IPC: they are registered in the bounded QuickLook slot of
//! [`crate::media_registry`] and streamed from `/media/{id}` (`protocol.rs`).
//! Text is read up to [`TEXT_MAX_BYTES`] and rejected when it is not UTF-8 or
//! contains NUL bytes (binary blobs fall back to the generic card).

use crate::media_registry;
use crate::win32::archive::{self, SourceFormat};
use serde::Serialize;
use std::cmp::Ordering;
use std::io::{BufReader, Read};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const TEXT_MAX_BYTES: usize = 262_144;
pub const ARCHIVE_MAX_ENTRIES: usize = 200;
pub const FOLDER_MAX_CHILDREN: usize = 60;
pub const MAX_SIBLINGS: usize = 2000;
/// Upper bound of entries counted in a folder / archive (huge trees stay cheap).
const COUNT_CAP: usize = 100_000;
/// Time budget for listing a tar / external archive.
const ARCHIVE_BUDGET: Duration = Duration::from_millis(1500);

pub const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg", "ico", "avif"];
const TEXT_EXTS: &[&str] = &[
    "txt", "text", "md", "markdown", "mdx", "json", "jsonc", "json5", "rs", "js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx", "py", "pyw", "html", "htm", "css", "scss", "sass", "less",
    "sh", "bash", "zsh", "fish", "ps1", "psm1", "bat", "cmd", "yaml", "yml", "toml", "xml", "xaml", "csproj", "props", "svgz", "sql", "c", "h", "cpp", "cc", "cxx", "hpp", "hh", "cs", "java",
    "kt", "kts", "go", "swift", "rb", "php", "lua", "ini", "cfg", "conf", "log", "csv", "tsv", "env", "gitignore", "gitattributes", "editorconfig", "vue", "svelte", "gradle", "lock",
    "properties", "reg", "srt", "vtt", "tex", "r", "dart", "scala", "pl", "proto", "graphql", "gql",
];
const TEXT_NAMES: &[&str] = &["readme", "license", "licence", "makefile", "dockerfile", "changelog", "authors", "copying", "notice", "todo", ".gitignore", ".env"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QuickLookKind {
    Image,
    Text,
    Archive,
    Media,
    Folder,
    #[default]
    Generic,
}

fn ext_lower(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default()
}

/// `.zip / .7z / .rar / .tar / .tar.gz / .tgz / .tar.xz / .xz`.
fn is_archive(path: &Path) -> bool {
    archive::format_of(path).is_some()
}

/// Pure classifier (by name only; text is confirmed when read).
pub fn classify_quicklook(path: &Path, is_dir: bool) -> QuickLookKind {
    if is_dir {
        return QuickLookKind::Folder;
    }
    let ext = ext_lower(path);
    if IMAGE_EXTS.contains(&ext.as_str()) {
        QuickLookKind::Image
    } else if media_registry::is_media_path(path) {
        QuickLookKind::Media
    } else if is_archive(path) {
        QuickLookKind::Archive
    } else if TEXT_EXTS.contains(&ext.as_str()) || TEXT_NAMES.contains(&path.file_stem().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default().as_str()) {
        QuickLookKind::Text
    } else {
        QuickLookKind::Generic
    }
}

/// Pure: the code highlighter's language for an extension / file name.
pub fn lang_hint(path: &Path) -> &'static str {
    match ext_lower(path).as_str() {
        "md" | "markdown" | "mdx" => "markdown",
        "json" | "jsonc" | "json5" | "lock" => "json",
        "rs" => "rust",
        "js" | "mjs" | "cjs" | "jsx" | "vue" | "svelte" => "js",
        "ts" | "mts" | "cts" | "tsx" => "ts",
        "py" | "pyw" => "python",
        "html" | "htm" => "html",
        "css" | "scss" | "sass" | "less" => "css",
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "psm1" | "bat" | "cmd" => "shell",
        "yaml" | "yml" => "yaml",
        "toml" | "ini" | "cfg" | "conf" | "properties" | "env" => "toml",
        "xml" | "xaml" | "csproj" | "props" | "svgz" => "xml",
        "sql" => "sql",
        "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "hh" | "cs" | "java" | "kt" | "kts" | "go" | "swift" | "dart" | "scala" | "proto" => "c",
        _ => "plain",
    }
}

/// Pure: a bounded UTF-8 text preview. `None` = binary (NUL byte or not UTF-8).
/// A multi-byte character cut by the byte limit is dropped, never mangled.
pub fn decode_text(bytes: &[u8], truncated: bool) -> Option<String> {
    if bytes.contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some(s.strip_prefix('\u{feff}').unwrap_or(s).to_owned()),
        // Only an incomplete sequence at the very end of a truncated read is fine.
        Err(e) if truncated && e.error_len().is_none() && bytes.len() - e.valid_up_to() < 4 => Some(String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()),
        Err(_) => None,
    }
}

/// Pure: "file2" < "file10", case-insensitive, then a stable tie-break.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (mt, nt) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let ord = mt.len().cmp(&nt.len()).then_with(|| mt.cmp(nt));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(c), Some(d)) => {
                let ord = c.to_lowercase().cmp(d.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                x.next();
                y.next();
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryView {
    pub name: String,
    pub is_dir: bool,
    /// `None` when the engine lists names only (external archivers).
    pub size: Option<u64>,
}

/// Folders first, then natural order by name.
pub fn sort_entries(v: &mut [EntryView]) {
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| natural_cmp(&a.name, &b.name)));
}

/// A folder's direct children: (first [`FOLDER_MAX_CHILDREN`] sorted, total).
pub fn list_folder(dir: &Path) -> (Vec<EntryView>, usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return (Vec::new(), 0) };
    let mut all: Vec<EntryView> = rd
        .filter_map(Result::ok)
        .take(COUNT_CAP)
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some(EntryView { name: e.file_name().to_string_lossy().into_owned(), is_dir: m.is_dir(), size: (!m.is_dir()).then_some(m.len()) })
        })
        .collect();
    let total = all.len();
    sort_entries(&mut all);
    all.truncate(FOLDER_MAX_CHILDREN);
    (all, total)
}

/// Ordered siblings from disk (the view's order is preferred when Explorer gives it).
pub fn siblings_from_disk(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<(String, bool, String)> = rd
        .filter_map(Result::ok)
        .take(COUNT_CAP)
        .map(|e| {
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            (e.file_name().to_string_lossy().into_owned(), is_dir, e.path().to_string_lossy().into_owned())
        })
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| natural_cmp(&a.0, &b.0)));
    v.into_iter().take(MAX_SIBLINGS).map(|x| x.2).collect()
}

/// Pure: the sibling list capped at [`MAX_SIBLINGS`] while keeping the selected
/// item inside the window; returns (list, index of `selected`).
pub fn window_siblings(mut all: Vec<String>, selected: &str) -> (Vec<String>, usize) {
    let same = |p: &String| p.eq_ignore_ascii_case(selected);
    let Some(mut idx) = all.iter().position(same) else { return (vec![selected.to_owned()], 0) };
    if all.len() > MAX_SIBLINGS {
        let start = idx.saturating_sub(MAX_SIBLINGS / 2).min(all.len() - MAX_SIBLINGS);
        all = all.into_iter().skip(start).take(MAX_SIBLINGS).collect();
        idx -= start;
    }
    (all, idx)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArchiveListing {
    pub entries: Vec<EntryView>,
    pub total_entries: usize,
    pub total_uncompressed: Option<u64>,
    pub subtitle: String,
    pub complete: bool,
}

/// Lists an archive (zip / tar family built in; 7z / rar / xz… through the
/// configured archiver with a time budget). `None` = unreadable.
pub fn list_archive(path: &Path, cfg: &crate::drawer_config::ArchiveConfig) -> Option<ArchiveListing> {
    let format = archive::format_of(path)?;
    let mut names: Vec<(String, bool)> = Vec::new();
    let mut entries: Vec<EntryView> = Vec::new();
    let mut total_size: Option<u64> = Some(0);
    let mut complete = true;
    let mut add = |name: String, is_dir: bool, size: Option<u64>, names: &mut Vec<(String, bool)>| {
        if names.len() >= COUNT_CAP {
            return false;
        }
        total_size = match (total_size, size) {
            (Some(t), Some(s)) => Some(t + s),
            (t, None) if is_dir => t,
            _ => None,
        };
        if entries.len() < ARCHIVE_MAX_ENTRIES {
            let clean = name.trim_end_matches(['/', '\\']).replace('\\', "/");
            entries.push(EntryView { name: clean, is_dir, size: size.filter(|_| !is_dir) });
        }
        names.push((name, is_dir));
        true
    };
    match format {
        SourceFormat::Zip => {
            let mut zip = zip::ZipArchive::new(BufReader::new(std::fs::File::open(path).ok()?)).ok()?;
            for i in 0..zip.len() {
                let Ok(f) = zip.by_index_raw(i) else { continue };
                let is_dir = f.is_dir();
                if !add(f.name().to_owned(), is_dir, Some(f.size()), &mut names) {
                    complete = false;
                    break;
                }
            }
        }
        SourceFormat::Tar | SourceFormat::TarGz => {
            let started = Instant::now();
            let file = BufReader::new(std::fs::File::open(path).ok()?);
            let reader: Box<dyn Read> = if format == SourceFormat::TarGz { Box::new(flate2::read::GzDecoder::new(file)) } else { Box::new(file) };
            let mut ar = tar::Archive::new(reader);
            for e in ar.entries().ok()? {
                if started.elapsed() > ARCHIVE_BUDGET {
                    complete = false;
                    break;
                }
                let Ok(e) = e else { break };
                let name = String::from_utf8_lossy(&e.path_bytes()).into_owned();
                let is_dir = e.header().entry_type().is_dir();
                if !add(name, is_dir, e.header().size().ok(), &mut names) {
                    complete = false;
                    break;
                }
            }
        }
        _ => {
            let a = cfg.resolve();
            let listing = crate::win32::archivers::list(&a, path, ARCHIVE_BUDGET)?;
            for (name, is_dir) in listing {
                if !add(name, is_dir, None, &mut names) {
                    complete = false;
                    break;
                }
            }
        }
    }
    let subtitle = archive::summarize_listing(path, format, &names).subtitle;
    sort_entries(&mut entries);
    Some(ArchiveListing { total_entries: names.len(), entries, total_uncompressed: total_size.filter(|_| complete), subtitle, complete })
}

/// What the QuickLook view renders (camelCase JSON).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickLookPayload {
    pub token: u64,
    pub lang: crate::i18n::Lang,
    pub acrylic: bool,
    pub path: String,
    pub name: String,
    pub parent_dir: String,
    pub ext: String,
    pub size: u64,
    pub modified_ms: u64,
    pub index: usize,
    pub total_siblings: usize,
    pub kind: QuickLookKind,
    pub can_play_in_mini_player: bool,
    /// Cached shell thumbnail key (`/thumb/{key}`), generic files / folders.
    pub icon: Option<String>,
    pub media_url: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub is_video: bool,
    pub text: Option<String>,
    pub truncated: bool,
    pub lang_hint: Option<&'static str>,
    pub line_count: Option<usize>,
    pub entries: Vec<EntryView>,
    pub total_entries: usize,
    pub total_uncompressed: Option<u64>,
    pub subtitle: Option<String>,
    pub children: Vec<EntryView>,
    pub total_children: usize,
}

/// Everything the builder needs besides the path (pure inputs).
#[derive(Debug, Clone)]
pub struct BuildContext {
    pub token: u64,
    pub lang: crate::i18n::Lang,
    pub acrylic: bool,
    pub index: usize,
    pub total_siblings: usize,
    pub player: crate::drawer_config::PlayerConfig,
    pub archive: crate::drawer_config::ArchiveConfig,
}

fn read_head(path: &Path) -> std::io::Result<(Vec<u8>, bool)> {
    let f = std::fs::File::open(path)?;
    let mut buf = Vec::with_capacity(TEXT_MAX_BYTES.min(64 * 1024));
    f.take(TEXT_MAX_BYTES as u64 + 1).read_to_end(&mut buf)?;
    let truncated = buf.len() > TEXT_MAX_BYTES;
    buf.truncate(TEXT_MAX_BYTES);
    Ok((buf, truncated))
}

/// Builds the payload for `path` (file I/O; off the UI threads).
pub fn build(path: &str, ctx: &BuildContext) -> QuickLookPayload {
    let p = PathBuf::from(path);
    let meta = std::fs::metadata(&p).ok();
    let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
    let modified_ms = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut out = QuickLookPayload {
        token: ctx.token,
        lang: ctx.lang,
        acrylic: ctx.acrylic,
        path: path.to_owned(),
        name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_owned()),
        parent_dir: p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
        ext: ext_lower(&p),
        size: meta.as_ref().filter(|m| !m.is_dir()).map(|m| m.file_size()).unwrap_or(0),
        modified_ms,
        index: ctx.index,
        total_siblings: ctx.total_siblings,
        kind: classify_quicklook(&p, is_dir),
        can_play_in_mini_player: false,
        icon: None,
        media_url: None,
        width: None,
        height: None,
        is_video: false,
        text: None,
        truncated: false,
        lang_hint: None,
        line_count: None,
        entries: Vec::new(),
        total_entries: 0,
        total_uncompressed: None,
        subtitle: None,
        children: Vec::new(),
        total_children: 0,
    };
    if meta.is_none() {
        out.kind = QuickLookKind::Generic;
        return out;
    }
    match out.kind {
        QuickLookKind::Image => match media_registry::register_preview(&p, true) {
            Some(id) => {
                out.media_url = Some(media_registry::media_url(&id));
                if let Ok((w, h)) = image::image_dimensions(&p) {
                    out.width = Some(w);
                    out.height = Some(h);
                }
            }
            None => out.kind = QuickLookKind::Generic,
        },
        QuickLookKind::Media => match media_registry::register_preview(&p, false) {
            Some(id) => {
                out.media_url = Some(media_registry::media_url(&id));
                out.is_video = media_registry::media_kind_for_path(&p) == Some(media_registry::MediaKind::Video);
                out.can_play_in_mini_player = crate::win32::explorer_ctx::can_play_in_mini_player(&ctx.player, &[path.to_owned()]);
            }
            None => out.kind = QuickLookKind::Generic,
        },
        QuickLookKind::Text => match read_head(&p).ok().and_then(|(b, t)| decode_text(&b, t).map(|s| (s, t))) {
            Some((text, truncated)) => {
                out.line_count = Some(text.lines().count().max(1));
                out.lang_hint = Some(lang_hint(&p));
                out.truncated = truncated;
                out.text = Some(text);
            }
            None => out.kind = QuickLookKind::Generic,
        },
        QuickLookKind::Archive => match list_archive(&p, &ctx.archive) {
            Some(l) => {
                out.entries = l.entries;
                out.total_entries = l.total_entries;
                out.total_uncompressed = l.total_uncompressed;
                out.subtitle = Some(l.subtitle);
            }
            None => out.subtitle = Some(crate::tr!("无法读取此压缩包的目录", "Could not read this archive's contents")),
        },
        QuickLookKind::Folder => {
            let (children, total) = list_folder(&p);
            out.children = children;
            out.total_children = total;
        }
        QuickLookKind::Generic => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fluentos-ql-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn ctx() -> BuildContext {
        BuildContext { token: 7, lang: crate::i18n::Lang::EnUs, acrylic: false, index: 0, total_siblings: 1, player: Default::default(), archive: Default::default() }
    }

    #[test]
    fn classifies_all_six_kinds() {
        use QuickLookKind::*;
        let c = |p: &str| classify_quicklook(Path::new(p), false);
        for p in ["a.PNG", "b.jpg", "c.jpeg", "d.webp", "e.gif", "f.bmp", "g.svg", "h.ico", "i.avif"] {
            assert_eq!(c(p), Image, "{p}");
        }
        for p in ["notes.md", "main.rs", "app.tsx", "conf.yaml", "data.json", "run.ps1", "x.log", "README", "Makefile", "LICENSE"] {
            assert_eq!(c(p), Text, "{p}");
        }
        for p in ["a.zip", "b.7z", "c.rar", "d.tar", "e.tar.gz", "f.tgz"] {
            assert_eq!(c(p), Archive, "{p}");
        }
        for p in ["song.mp3", "clip.MP4", "v.webm", "a.flac"] {
            assert_eq!(c(p), Media, "{p}");
        }
        for p in ["setup.exe", "doc.docx", "noext", "x.bin"] {
            assert_eq!(c(p), Generic, "{p}");
        }
        assert_eq!(classify_quicklook(Path::new(r"C:\Projects"), true), Folder);
        assert_eq!(classify_quicklook(Path::new(r"C:\x\photo.png"), true), Folder, "a folder named like a file");
        assert_eq!(lang_hint(Path::new("a.md")), "markdown");
        assert_eq!(lang_hint(Path::new("a.rs")), "rust");
        assert_eq!(lang_hint(Path::new("a.tsx")), "ts");
        assert_eq!(lang_hint(Path::new("a.yml")), "yaml");
        assert_eq!(lang_hint(Path::new("README")), "plain");
    }

    #[test]
    fn text_is_bounded_utf8_and_binary_is_rejected() {
        assert_eq!(decode_text(b"hello\nworld", false).as_deref(), Some("hello\nworld"));
        assert_eq!(decode_text("\u{feff}BOM".as_bytes(), false).as_deref(), Some("BOM"));
        assert_eq!(decode_text(b"ab\0cd", false), None, "NUL = binary");
        assert_eq!(decode_text(&[0xff, 0xfe, 0x41], false), None, "not UTF-8");
        // "中" is 3 bytes: cut after 1 byte at the read limit → dropped cleanly.
        let mut cut = b"ok ".to_vec();
        cut.push("中".as_bytes()[0]);
        assert_eq!(decode_text(&cut, true).as_deref(), Some("ok "));
        assert_eq!(decode_text(&cut, false), None, "an untruncated file must be valid");

        let d = tmp("text");
        let big = d.join("big.log");
        let line = "日志 line ✓\n";
        std::fs::write(&big, line.repeat(TEXT_MAX_BYTES / line.len() + 50)).unwrap();
        let p = build(big.to_str().unwrap(), &ctx());
        assert_eq!(p.kind, QuickLookKind::Text);
        assert!(p.truncated);
        assert!(p.text.as_ref().unwrap().len() <= TEXT_MAX_BYTES);
        assert!(p.text.as_ref().unwrap().starts_with("日志 line ✓"));
        assert_eq!(p.lang_hint, Some("plain"));
        let bin = d.join("blob.json");
        std::fs::write(&bin, b"{\"a\":\x00\x01}").unwrap();
        let p = build(bin.to_str().unwrap(), &ctx());
        assert_eq!(p.kind, QuickLookKind::Generic, "binary falls back to the generic card");
        assert!(p.text.is_none());
        let md = d.join("Notes.md");
        std::fs::write(&md, "# Title\n\n- a\n- b\n").unwrap();
        let p = build(md.to_str().unwrap(), &ctx());
        assert_eq!((p.kind, p.lang_hint, p.line_count, p.truncated), (QuickLookKind::Text, Some("markdown"), Some(4), false));
        assert_eq!((p.name.as_str(), p.ext.as_str(), p.size), ("Notes.md", "md", 17));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn folders_list_folders_first_in_natural_order() {
        let d = tmp("folder");
        for f in ["file10.txt", "file2.txt", "B.txt", "a.txt"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        for f in ["zeta", "Alpha", "img 2", "img 10"] {
            std::fs::create_dir(d.join(f)).unwrap();
        }
        let (kids, total) = list_folder(&d);
        assert_eq!(total, 8);
        assert_eq!(kids.iter().map(|k| k.name.as_str()).collect::<Vec<_>>(), ["Alpha", "img 2", "img 10", "zeta", "a.txt", "B.txt", "file2.txt", "file10.txt"]);
        assert!(kids[..4].iter().all(|k| k.is_dir && k.size.is_none()));
        assert_eq!(kids[4].size, Some(1));
        let p = build(d.to_str().unwrap(), &ctx());
        assert_eq!((p.kind, p.total_children, p.children.len()), (QuickLookKind::Folder, 8, 8));
        for i in 0..70 {
            std::fs::write(d.join(format!("n{i}.txt")), b"").unwrap();
        }
        let (kids, total) = list_folder(&d);
        assert_eq!((kids.len(), total), (FOLDER_MAX_CHILDREN, 78));
        let sib = siblings_from_disk(&d);
        assert_eq!(sib.len(), 78);
        assert!(sib[0].ends_with("Alpha"), "folders first");
        assert!(natural_cmp("a2", "a10").is_lt() && natural_cmp("A", "a").is_lt() && natural_cmp("x01", "x1").is_lt() && natural_cmp("b", "a10").is_gt());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sibling_window_keeps_the_selection_inside() {
        let all: Vec<String> = (0..5000).map(|i| format!(r"C:\d\f{i}")).collect();
        let (w, i) = window_siblings(all.clone(), r"c:\D\F4000");
        assert_eq!(w.len(), MAX_SIBLINGS);
        assert_eq!(w[i], r"C:\d\f4000");
        let (w, i) = window_siblings(all.clone(), r"C:\d\f4999");
        assert_eq!((w.len(), w[i].as_str()), (MAX_SIBLINGS, r"C:\d\f4999"));
        let (w, i) = window_siblings(all[..10].to_vec(), r"C:\d\f3");
        assert_eq!((w.len(), i), (10, 3));
        let (w, i) = window_siblings(all[..10].to_vec(), r"C:\elsewhere");
        assert_eq!((w, i), (vec![r"C:\elsewhere".to_string()], 0), "not in the view: preview it alone");
    }

    #[test]
    fn real_zip_lists_entries_sizes_and_totals() {
        use std::io::Write;
        let d = tmp("zip");
        let zp = d.join("bundle.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            z.add_directory("assets/", o).unwrap();
            z.start_file("assets/logo.svg", o).unwrap();
            z.write_all(&[b'x'; 300]).unwrap();
            z.start_file("readme.md", o).unwrap();
            z.write_all(b"hello").unwrap();
            z.finish().unwrap();
        }
        let l = list_archive(&zp, &Default::default()).unwrap();
        assert_eq!(l.total_entries, 3);
        assert_eq!(l.total_uncompressed, Some(305));
        assert_eq!(l.entries[0], EntryView { name: "assets".into(), is_dir: true, size: None });
        assert!(l.entries.contains(&EntryView { name: "readme.md".into(), is_dir: false, size: Some(5) }));
        assert!(!l.subtitle.is_empty());
        let p = build(zp.to_str().unwrap(), &ctx());
        assert_eq!((p.kind, p.total_entries, p.entries.len()), (QuickLookKind::Archive, 3, 3));
        // > 200 entries: listed list capped, total kept.
        let big = d.join("many.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&big).unwrap());
            for i in 0..250 {
                z.start_file(format!("f{i}.txt"), zip::write::SimpleFileOptions::default()).unwrap();
            }
            z.finish().unwrap();
        }
        let l = list_archive(&big, &Default::default()).unwrap();
        assert_eq!((l.entries.len(), l.total_entries), (ARCHIVE_MAX_ENTRIES, 250));
        std::fs::write(d.join("broken.zip"), b"not a zip").unwrap();
        assert!(list_archive(&d.join("broken.zip"), &Default::default()).is_none());
        let p = build(d.join("broken.zip").to_str().unwrap(), &ctx());
        assert_eq!(p.kind, QuickLookKind::Archive);
        assert!(p.subtitle.is_some() && p.entries.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn images_and_media_stream_from_the_bounded_preview_slot() {
        let d = tmp("img");
        let png = d.join("pic.png");
        image::RgbaImage::new(12, 7).save(&png).unwrap();
        let p = build(png.to_str().unwrap(), &ctx());
        assert_eq!((p.kind, p.width, p.height), (QuickLookKind::Image, Some(12), Some(7)));
        let url = p.media_url.unwrap();
        assert!(url.starts_with("http://fluent-asset.localhost/media/"));
        assert!(media_registry::valid_track_id(url.rsplit('/').next().unwrap()));
        let clip = d.join("clip.mp4");
        std::fs::write(&clip, b"....").unwrap();
        let m = build(clip.to_str().unwrap(), &ctx());
        assert_eq!(m.kind, QuickLookKind::Media);
        assert!(m.is_video && m.media_url.is_some());
        let missing = build(d.join("gone.png").to_str().unwrap(), &ctx());
        assert_eq!(missing.kind, QuickLookKind::Generic);
        let _ = std::fs::remove_dir_all(&d);
    }
}
