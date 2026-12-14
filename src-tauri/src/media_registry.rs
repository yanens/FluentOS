//! Local media for the v3.1 `mini-player`: the single source of supported
//! audio / video extensions (reused by `explorer_ctx`, `shell_ops`,
//! `mini_player`) and the opaque [`MediaRegistry`].
//!
//! The WebView never sees a file path: each track is registered under a
//! 16-hex FNV-1a id of its canonical, lower-cased path and streamed from
//! `http://fluent-asset.localhost/media/{id}` (`protocol.rs`, HTTP 206 Range).
//! Only ids that were registered here resolve, so traversal is impossible by
//! construction.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Audio the WebView2 (Chromium) media stack decodes natively.
pub const AUDIO_EXTS: &[&str] = &["mp3", "flac", "wav", "m4a", "aac", "ogg", "opus"];
/// Video the WebView2 media stack decodes natively (H.264 / VP8/9 / AV1 in these containers).
pub const VIDEO_EXTS: &[&str] = &["mp4", "webm", "mov", "m4v"];
/// Upper bound of registered media (a queue holds ≤ 500 tracks; headroom for re-adds).
pub const MAX_REGISTERED: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Audio,
    Video,
}

fn ext_of(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
}

/// `Audio` / `Video` for a supported extension (case-insensitive), else `None`.
pub fn media_kind_for_ext(ext: &str) -> Option<MediaKind> {
    let e = ext.trim_start_matches('.').to_ascii_lowercase();
    if AUDIO_EXTS.contains(&e.as_str()) {
        Some(MediaKind::Audio)
    } else if VIDEO_EXTS.contains(&e.as_str()) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

pub fn media_kind_for_path(path: impl AsRef<Path>) -> Option<MediaKind> {
    ext_of(path.as_ref()).and_then(|e| media_kind_for_ext(&e))
}

pub fn is_media_path(path: impl AsRef<Path>) -> bool {
    media_kind_for_path(path).is_some()
}

/// MIME type served for a media extension (`application/octet-stream` otherwise).
pub fn mime_for_ext(ext: &str) -> &'static str {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" => "audio/ogg",
        "opus" => "audio/ogg",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        // v4.2-Step 2: QuickLook images (streamed, never Base64 over IPC).
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        _ => "application/octet-stream",
    }
}

/// FNV-1a 64-bit.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Opaque track id: 16 lowercase hex of FNV-1a over the canonical lower-cased path.
pub fn track_id_for(canonical: &Path) -> String {
    format!("{:016x}", fnv1a64(canonical.to_string_lossy().to_lowercase().as_bytes()))
}

/// `\\?\C:\x` → `C:\x`, `\\?\UNC\srv\share` → `\\srv\share` (what users and the shell expect).
pub fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    p
}

/// Existing file → canonical display path (symlinks / `..` / case resolved by the FS).
pub fn canonical_file(path: impl AsRef<Path>) -> Option<PathBuf> {
    let c = std::fs::canonicalize(path.as_ref()).ok()?;
    c.is_file().then(|| strip_verbatim(c))
}

/// Strict 16-hex key (the only shape `/media/{key}` accepts).
pub fn valid_track_id(key: &str) -> bool {
    key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn media_url(id: &str) -> String {
    format!("http://fluent-asset.localhost/media/{id}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaEntry {
    pub id: String,
    pub path: PathBuf,
    pub kind: MediaKind,
    pub mime: &'static str,
}

/// Thread-safe `track_id → (canonical path, kind, MIME)`.
#[derive(Default)]
pub struct MediaRegistry {
    inner: Mutex<HashMap<String, MediaEntry>>,
}

impl MediaRegistry {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, MediaEntry>> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Registers an existing, supported media file; the same file (any
    /// spelling / case) always yields the same id.
    pub fn register(&self, path: impl AsRef<Path>) -> Option<MediaEntry> {
        let canonical = canonical_file(path)?;
        self.register_canonical(canonical)
    }

    /// Registers an already canonical path (no filesystem access; used by tests too).
    pub fn register_canonical(&self, canonical: PathBuf) -> Option<MediaEntry> {
        let kind = media_kind_for_path(&canonical)?;
        let ext = ext_of(&canonical).unwrap_or_default();
        let id = track_id_for(&canonical);
        let entry = MediaEntry { id: id.clone(), path: canonical, kind, mime: mime_for_ext(&ext) };
        let mut m = self.map();
        if !m.contains_key(&id) && m.len() >= MAX_REGISTERED {
            // Bounded: drop an arbitrary stale entry (re-registered on next use).
            if let Some(k) = m.keys().next().cloned() {
                m.remove(&k);
            }
        }
        m.insert(id, entry.clone());
        Some(entry)
    }

    pub fn lookup(&self, id: &str) -> Option<MediaEntry> {
        if !valid_track_id(id) {
            return None;
        }
        self.map().get(&id.to_ascii_lowercase()).cloned()
    }

    pub fn unregister(&self, id: &str) {
        self.map().remove(id);
    }

    pub fn len(&self) -> usize {
        self.map().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub fn registry() -> &'static MediaRegistry {
    static R: OnceLock<MediaRegistry> = OnceLock::new();
    R.get_or_init(MediaRegistry::default)
}

/// v4.2-Step 2: QuickLook's own preview slot — the last few previewed images /
/// clips, so arrow-stepping through a folder never grows the player registry.
pub const PREVIEW_SLOTS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewEntry {
    pub id: String,
    pub path: PathBuf,
    pub mime: &'static str,
    /// Images are served whole (an `<img>` never sends Range requests).
    pub image: bool,
}

/// Bounded most-recent-last list (a type of its own so tests use a private one).
#[derive(Default)]
pub struct PreviewSlots {
    inner: Mutex<std::collections::VecDeque<PreviewEntry>>,
}

impl PreviewSlots {
    fn q(&self) -> std::sync::MutexGuard<'_, std::collections::VecDeque<PreviewEntry>> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Registers an existing file of a known type; returns its id.
    pub fn register(&self, path: impl AsRef<Path>, image: bool) -> Option<String> {
        let canonical = canonical_file(path)?;
        let mime = mime_for_ext(&ext_of(&canonical).unwrap_or_default());
        if mime == "application/octet-stream" {
            return None;
        }
        let id = track_id_for(&canonical);
        let mut q = self.q();
        q.retain(|e| e.id != id);
        while q.len() >= PREVIEW_SLOTS {
            q.pop_front();
        }
        q.push_back(PreviewEntry { id: id.clone(), path: canonical, mime, image });
        Some(id)
    }

    pub fn lookup(&self, id: &str) -> Option<PreviewEntry> {
        if !valid_track_id(id) {
            return None;
        }
        let id = id.to_ascii_lowercase();
        self.q().iter().find(|e| e.id == id).cloned()
    }

    pub fn clear(&self) {
        self.q().clear();
    }

    pub fn len(&self) -> usize {
        self.q().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn previews() -> &'static PreviewSlots {
    static P: OnceLock<PreviewSlots> = OnceLock::new();
    P.get_or_init(PreviewSlots::default)
}

/// Registers a file for `/media/{id}` in QuickLook's bounded preview slot.
pub fn register_preview(path: impl AsRef<Path>, image: bool) -> Option<String> {
    previews().register(path, image)
}

pub fn lookup_preview(id: &str) -> Option<PreviewEntry> {
    previews().lookup(id)
}

/// QuickLook closed: forget every preview (nothing stays streamable).
pub fn clear_previews() {
    previews().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_and_mime() {
        for e in ["mp3", "FLAC", ".wav", "m4a", "aac", "ogg", "opus"] {
            assert_eq!(media_kind_for_ext(e), Some(MediaKind::Audio), "{e}");
        }
        for e in ["mp4", "WebM", "mov", "m4v"] {
            assert_eq!(media_kind_for_ext(e), Some(MediaKind::Video), "{e}");
        }
        for e in ["mkv", "avi", "txt", "", "png", "mp3.exe"] {
            assert_eq!(media_kind_for_ext(e), None, "{e}");
        }
        assert_eq!(media_kind_for_path(r"C:\Music\Song.MP3"), Some(MediaKind::Audio));
        assert_eq!(media_kind_for_path(r"C:\Videos\clip.mov"), Some(MediaKind::Video));
        assert_eq!(media_kind_for_path(r"C:\Videos\noext"), None);
        assert_eq!(mime_for_ext("mp3"), "audio/mpeg");
        assert_eq!(mime_for_ext("M4A"), "audio/mp4");
        assert_eq!(mime_for_ext("opus"), "audio/ogg");
        assert_eq!(mime_for_ext("mov"), "video/quicktime");
        assert_eq!(mime_for_ext("m4v"), "video/mp4");
        assert_eq!(mime_for_ext("webm"), "video/webm");
        assert_eq!(mime_for_ext("exe"), "application/octet-stream");
    }

    #[test]
    fn ids_are_opaque_stable_and_case_insensitive() {
        let a = track_id_for(Path::new(r"C:\Music\Song.mp3"));
        assert!(valid_track_id(&a));
        assert_eq!(a, track_id_for(Path::new(r"c:\music\SONG.MP3")));
        assert_ne!(a, track_id_for(Path::new(r"C:\Music\Song2.mp3")));
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c, "reference FNV-1a vector");
        for bad in ["", "0123", "../../etc/passwd", "0123456789abcdeg", "0123456789abcdef0", r"..\0123456789ab"] {
            assert!(!valid_track_id(bad), "{bad}");
        }
        assert_eq!(strip_verbatim(PathBuf::from(r"\\?\C:\x\y.mp3")), PathBuf::from(r"C:\x\y.mp3"));
        assert_eq!(strip_verbatim(PathBuf::from(r"\\?\UNC\srv\share\a.mp3")), PathBuf::from(r"\\srv\share\a.mp3"));
    }

    #[test]
    fn preview_slot_is_bounded_and_image_mime_types_are_known() {
        for (e, m) in [("png", "image/png"), ("JPG", "image/jpeg"), ("jpeg", "image/jpeg"), ("webp", "image/webp"), ("gif", "image/gif"), ("bmp", "image/bmp"), ("svg", "image/svg+xml"), ("ico", "image/x-icon"), ("avif", "image/avif")] {
            assert_eq!(mime_for_ext(e), m, "{e}");
        }
        assert_eq!(media_kind_for_ext("png"), None, "images never enter the player registry");
        let dir = std::env::temp_dir().join(format!("fluentos-media-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let slots = PreviewSlots::default();
        let ids: Vec<String> = (0..PREVIEW_SLOTS + 3)
            .map(|i| {
                let f = dir.join(format!("p{i}.png"));
                std::fs::write(&f, b"png").unwrap();
                slots.register(&f, true).unwrap()
            })
            .collect();
        assert_eq!(slots.len(), PREVIEW_SLOTS);
        assert!(slots.lookup(&ids[0]).is_none(), "oldest dropped");
        let last = slots.lookup(ids.last().unwrap()).unwrap();
        assert!(last.image && last.mime == "image/png");
        // Re-registering the same file never duplicates it.
        slots.register(dir.join(format!("p{}.png", PREVIEW_SLOTS + 2)), true).unwrap();
        assert_eq!(slots.len(), PREVIEW_SLOTS);
        std::fs::write(dir.join("x.exe"), b"MZ").unwrap();
        assert!(slots.register(dir.join("x.exe"), false).is_none(), "unknown type");
        assert!(slots.lookup("../../etc").is_none());
        slots.clear();
        assert!(slots.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn registry_dedupes_canonical_paths_and_rejects_unknown_keys() {
        let dir = std::env::temp_dir().join(format!("fluentos-media-reg-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let f = dir.join("Track One.MP3");
        std::fs::write(&f, b"ID3").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        let r = MediaRegistry::default();
        let a = r.register(&f).unwrap();
        // Same file through `..` and a different case → same id, one entry.
        let b = r.register(dir.join("sub").join("..").join("track one.mp3")).unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(r.len(), 1);
        assert_eq!(a.kind, MediaKind::Audio);
        assert_eq!(a.mime, "audio/mpeg");
        assert!(!a.path.to_string_lossy().starts_with(r"\\?\"), "display path, not verbatim");
        assert_eq!(r.lookup(&a.id).unwrap().path, a.path);
        assert_eq!(r.lookup(&a.id.to_uppercase()).map(|e| e.id), Some(a.id.clone()));
        assert!(r.register(dir.join("notes.txt")).is_none(), "unsupported type");
        assert!(r.register(dir.join("missing.mp3")).is_none(), "missing file");
        assert!(r.register(&dir).is_none(), "directory");
        assert!(r.lookup("ffffffffffffffff").is_none());
        assert!(r.lookup("../../secret").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
