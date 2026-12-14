//! `%LOCALAPPDATA%\FluentOS\player_state.json` — the `mini-player` queue and
//! playback state (v3.1). Kept apart from `drawer_config.json` so frequent
//! seek / volume saves can never risk the drawer's config.
//!
//! Saves are atomic like `drawer_config.rs` (`.tmp` → back up the current valid
//! file to `.bak` → rename) and debounced (one deferred write, never a timer
//! loop). Track sources are abstract ([`TrackSource`]) so v3.2+ online sources
//! plug in without touching the window / UI layers. The player always starts
//! **paused** — nothing ever plays on Windows boot.

use crate::media_registry::{self, MediaKind};
use crate::state::lock;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Queue bound (folders expand to at most this many tracks in total).
pub const MAX_TRACKS: usize = 500;
/// Folder recursion depth for `player_add_paths` (the folder itself is depth 0).
pub const MAX_DEPTH: usize = 3;
/// Directory entries examined per add (bounds a drop of `C:\`).
const MAX_SCANNED: usize = 20_000;
const SAVE_DEBOUNCE: Duration = Duration::from_millis(900);
/// Media Library bounds (v3.1-Polish 1).
pub const MAX_LIB_FOLDERS: usize = 50;
pub const MAX_LIB_TRACKS: usize = 4000;
pub const MAX_PLAYLISTS: usize = 100;
/// Library folder scan depth (v3.1-Polish 2: the folder itself + 5 nested levels,
/// enough for `Music/Artist/Album/Disc/…` and course trees).
pub const LIB_DEPTH: usize = 6;
const MAX_PLAYLIST_NAME: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TrackSource {
    LocalFile { path: String },
}

impl TrackSource {
    pub fn local_path(&self) -> Option<&str> {
        match self {
            Self::LocalFile { path } => Some(path),
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerTrack {
    /// `media_registry` id (16 hex of the canonical path).
    pub id: String,
    pub source: TrackSource,
    pub title: String,
    pub media_kind: MediaKind,
    #[serde(default)]
    pub duration_sec: Option<f64>,
    #[serde(default)]
    pub thumb_key: Option<String>,
    /// The file is gone (kept in the queue, greyed out, never played).
    #[serde(default, skip_serializing_if = "is_false")]
    pub missing: bool,
}

/// A linked local folder of the Media Library (reference only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFolder {
    /// `lib-dir-<8 hex>` of the lower-cased path.
    pub id: String,
    pub path: String,
    pub name: String,
}

/// A user playlist: an ordered list of library track ids (reference only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaPlaylist {
    /// `pl-<8 hex>`.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub track_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    List,
    One,
    Shuffle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerState {
    pub tracks: Vec<PlayerTrack>,
    pub current_id: Option<String>,
    pub position_sec: f64,
    pub volume: f32,
    pub muted: bool,
    pub playback_rate: f32,
    pub repeat_mode: RepeatMode,
    pub pinned: bool,
    /// v3.1-Polish 1 Media Library (all `#[serde(default)]`: a v3.1 file loads unchanged).
    pub library_folders: Vec<LibraryFolder>,
    pub library_tracks: Vec<PlayerTrack>,
    pub favorite_ids: Vec<String>,
    pub playlists: Vec<MediaPlaylist>,
    /// v3.4 Media Library location memory: the section (`all` / `audio` /
    /// `video` / `favorites` / `queue` / a playlist / a linked-folder id) …
    pub last_library_view: String,
    /// … the sub-folder inside a linked folder (`Courses/Rust`, `""` = its root) …
    pub last_library_rel: String,
    /// … and the track last played or picked there (highlighted on reopen).
    pub last_library_track_id: Option<String>,
}

/// Longest stored library view id / sub-folder path (a corrupt file can't bloat the state).
pub const MAX_LIBRARY_NAV_LEN: usize = 1024;

impl PlayerState {
    /// v3.4: remembers the Media Library location; `true` when anything changed.
    pub fn set_library_nav(&mut self, view: &str, rel: &str, track_id: Option<&str>) -> bool {
        let clip = |s: &str| s.chars().take(MAX_LIBRARY_NAV_LEN).collect::<String>();
        let view = if view.trim().is_empty() { "all".to_string() } else { clip(view) };
        let rel = clip(rel.trim_matches(|c| c == '/' || c == '\\'));
        let track = track_id.filter(|t| !t.is_empty()).map(clip);
        let changed = self.last_library_view != view || self.last_library_rel != rel || self.last_library_track_id != track;
        if changed {
            self.last_library_view = view;
            self.last_library_rel = rel;
            self.last_library_track_id = track;
        }
        changed
    }
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            current_id: None,
            position_sec: 0.0,
            volume: 0.7,
            muted: false,
            playback_rate: 1.0,
            repeat_mode: RepeatMode::List,
            pinned: false,
            library_folders: Vec::new(),
            library_tracks: Vec::new(),
            favorite_ids: Vec::new(),
            playlists: Vec::new(),
            last_library_view: "all".into(),
            last_library_rel: String::new(),
            last_library_track_id: None,
        }
    }
}

fn hex8(v: &str) -> String {
    format!("{:08x}", (media_registry::fnv1a64(v.as_bytes()) & 0xFFFF_FFFF) as u32)
}

/// Lower-cased, `\`-separated, no trailing separator (prefix tests).
fn norm_path(p: &str) -> String {
    p.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// `path` is `dir` itself or inside it.
pub fn path_in_dir(path: &str, dir: &str) -> bool {
    let (p, d) = (norm_path(path), norm_path(dir));
    !d.is_empty() && (p == d || p.starts_with(&format!("{d}\\")))
}

pub fn folder_id(path: &str) -> String {
    format!("lib-dir-{}", hex8(&norm_path(path)))
}

/// Partial playback update from the WebView (absent = unchanged).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlaybackPatch {
    /// `Some(None)` (JSON `null`) clears the current track.
    #[serde(deserialize_with = "double_option")]
    pub current_id: Option<Option<String>>,
    pub position_sec: Option<f64>,
    pub volume: Option<f32>,
    pub muted: Option<bool>,
    pub playback_rate: Option<f32>,
    pub repeat_mode: Option<RepeatMode>,
    pub is_playing: Option<bool>,
    /// Learned from `loadedmetadata`: duration of track `duration_for`.
    pub duration_for: Option<String>,
    pub duration_sec: Option<f64>,
}

fn double_option<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

pub const RATES: [f32; 5] = [0.75, 1.0, 1.25, 1.5, 2.0];

fn finite_or(v: f64, d: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        d
    }
}

impl PlayerState {
    pub fn find(&self, id: &str) -> Option<&PlayerTrack> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn current(&self) -> Option<&PlayerTrack> {
        self.current_id.as_deref().and_then(|id| self.find(id))
    }

    /// Clamps volume / rate / position and drops a dangling `current_id`.
    pub fn sanitize(&mut self) {
        self.volume = if self.volume.is_finite() { self.volume.clamp(0.0, 1.0) } else { 0.7 };
        self.playback_rate = if self.playback_rate.is_finite() { self.playback_rate.clamp(0.25, 4.0) } else { 1.0 };
        self.position_sec = finite_or(self.position_sec, 0.0).max(0.0);
        let mut seen = HashSet::new();
        self.tracks.retain(|t| media_registry::valid_track_id(&t.id) && seen.insert(t.id.clone()));
        self.tracks.truncate(MAX_TRACKS);
        if self.current_id.as_deref().is_some_and(|id| self.find(id).is_none()) {
            self.current_id = None;
            self.position_sec = 0.0;
        }
        self.sanitize_library();
    }

    /// Dedupes and bounds the library; favourites / playlists keep known ids only.
    pub fn sanitize_library(&mut self) {
        let mut seen = HashSet::new();
        self.library_folders.retain(|f| !f.path.trim().is_empty() && seen.insert(norm_path(&f.path)));
        self.library_folders.truncate(MAX_LIB_FOLDERS);
        for f in &mut self.library_folders {
            f.id = folder_id(&f.path);
        }
        self.mirror_queue_into_library();
        let mut seen = HashSet::new();
        self.library_tracks.retain(|t| media_registry::valid_track_id(&t.id) && seen.insert(t.id.clone()));
        self.library_tracks.truncate(MAX_LIB_TRACKS);
        let known: HashSet<String> = self.library_tracks.iter().map(|t| t.id.clone()).collect();
        let mut seen = HashSet::new();
        self.favorite_ids.retain(|id| known.contains(id) && seen.insert(id.clone()));
        let mut seen = HashSet::new();
        self.playlists.retain(|p| p.id.starts_with("pl-") && seen.insert(p.id.clone()));
        self.playlists.truncate(MAX_PLAYLISTS);
        for p in &mut self.playlists {
            let mut seen = HashSet::new();
            p.track_ids.retain(|id| known.contains(id) && seen.insert(id.clone()));
            if p.name.trim().is_empty() {
                p.name = "Playlist".into();
            }
        }
    }

    /// Migration / sync: every queue track is also in the library (deduped).
    pub fn mirror_queue_into_library(&mut self) -> usize {
        let queue = self.tracks.clone();
        self.upsert_library(queue)
    }

    pub fn find_library(&self, id: &str) -> Option<&PlayerTrack> {
        self.library_tracks.iter().find(|t| t.id == id)
    }

    /// Adds tracks to the library (deduped by canonical id, bounded). A known
    /// track is refreshed (`missing` cleared). Returns how many were new.
    pub fn upsert_library(&mut self, tracks: Vec<PlayerTrack>) -> usize {
        let mut added = 0;
        for t in tracks {
            if let Some(x) = self.library_tracks.iter_mut().find(|x| x.id == t.id) {
                x.missing = t.missing;
                if x.duration_sec.is_none() {
                    x.duration_sec = t.duration_sec;
                }
                continue;
            }
            if self.library_tracks.len() >= MAX_LIB_TRACKS {
                continue;
            }
            self.library_tracks.push(t);
            added += 1;
        }
        added
    }

    /// Links a folder (deduped by path). Returns its id, `None` when the cap is reached.
    pub fn add_library_folder(&mut self, path: &Path) -> Option<String> {
        let p = path.to_string_lossy().into_owned();
        let id = folder_id(&p);
        if self.library_folders.iter().any(|f| f.id == id) {
            return Some(id);
        }
        if self.library_folders.len() >= MAX_LIB_FOLDERS {
            return None;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| p.clone());
        self.library_folders.push(LibraryFolder { id: id.clone(), path: p, name });
        Some(id)
    }

    /// Forgets library tracks everywhere in the library (favourites, playlists).
    /// The active queue and the files on disk are never touched.
    pub fn forget_library_tracks(&mut self, ids: &HashSet<String>) -> usize {
        let before = self.library_tracks.len();
        self.library_tracks.retain(|t| !ids.contains(&t.id));
        self.favorite_ids.retain(|id| !ids.contains(id));
        for p in &mut self.playlists {
            p.track_ids.retain(|id| !ids.contains(id));
        }
        before - self.library_tracks.len()
    }

    /// Unlinks a folder; `remove_tracks` also forgets the library tracks inside it.
    pub fn remove_library_folder(&mut self, id: &str, remove_tracks: bool) -> Option<usize> {
        let i = self.library_folders.iter().position(|f| f.id == id)?;
        let folder = self.library_folders.remove(i);
        if !remove_tracks {
            return Some(0);
        }
        let inside: HashSet<String> = self.library_tracks.iter().filter(|t| t.source.local_path().is_some_and(|p| path_in_dir(p, &folder.path))).map(|t| t.id.clone()).collect();
        Some(self.forget_library_tracks(&inside))
    }

    pub fn remove_library_track(&mut self, id: &str) -> bool {
        self.forget_library_tracks(&HashSet::from([id.to_string()])) > 0
    }

    /// Returns whether `id` is a favourite now (unknown ids → `false`, unchanged).
    pub fn toggle_favorite(&mut self, id: &str) -> bool {
        if let Some(i) = self.favorite_ids.iter().position(|x| x == id) {
            self.favorite_ids.remove(i);
            return false;
        }
        if self.find_library(id).is_none() {
            return false;
        }
        self.favorite_ids.push(id.to_string());
        true
    }

    fn clean_name(name: &str) -> Option<String> {
        let n: String = name.trim().chars().take(MAX_PLAYLIST_NAME).collect();
        (!n.is_empty()).then_some(n)
    }

    /// New empty playlist; `seed` makes the id unique (e.g. a timestamp).
    pub fn create_playlist(&mut self, name: &str, seed: u128) -> Option<String> {
        let name = Self::clean_name(name)?;
        if self.playlists.len() >= MAX_PLAYLISTS {
            return None;
        }
        let mut n = 0u32;
        let id = loop {
            let id = format!("pl-{}", hex8(&format!("{name}\u{1f}{seed}\u{1f}{n}")));
            if !self.playlists.iter().any(|p| p.id == id) {
                break id;
            }
            n += 1;
        };
        self.playlists.push(MediaPlaylist { id: id.clone(), name, track_ids: Vec::new() });
        Some(id)
    }

    pub fn rename_playlist(&mut self, id: &str, name: &str) -> bool {
        match (Self::clean_name(name), self.playlists.iter_mut().find(|p| p.id == id)) {
            (Some(n), Some(p)) => {
                p.name = n;
                true
            }
            _ => false,
        }
    }

    pub fn delete_playlist(&mut self, id: &str) -> bool {
        let before = self.playlists.len();
        self.playlists.retain(|p| p.id != id);
        before != self.playlists.len()
    }

    /// Appends known library tracks (deduped). Returns how many were added.
    pub fn add_to_playlist(&mut self, playlist_id: &str, ids: &[String]) -> Option<usize> {
        let known: HashSet<&str> = self.library_tracks.iter().map(|t| t.id.as_str()).collect();
        let p = self.playlists.iter_mut().find(|p| p.id == playlist_id)?;
        let mut added = 0;
        for id in ids {
            if known.contains(id.as_str()) && !p.track_ids.contains(id) {
                p.track_ids.push(id.clone());
                added += 1;
            }
        }
        Some(added)
    }

    pub fn remove_from_playlist(&mut self, playlist_id: &str, track_id: &str) -> bool {
        let Some(p) = self.playlists.iter_mut().find(|p| p.id == playlist_id) else { return false };
        let before = p.track_ids.len();
        p.track_ids.retain(|x| x != track_id);
        before != p.track_ids.len()
    }

    /// Library (else queue) tracks for `ids`, in order, deduped.
    fn resolve(&self, ids: &[String]) -> Vec<PlayerTrack> {
        let mut seen = HashSet::new();
        ids.iter().filter(|id| seen.insert(id.as_str())).filter_map(|id| self.find_library(id).or_else(|| self.find(id)).cloned()).collect()
    }

    /// Replaces the active queue with `ids` and selects `start_id` (or the
    /// first playable track) at 0 s. Returns the track to start playing.
    pub fn play_collection(&mut self, ids: &[String], start_id: Option<&str>) -> Option<String> {
        let mut tracks = self.resolve(ids);
        tracks.truncate(MAX_TRACKS);
        if tracks.is_empty() {
            return None;
        }
        let start = start_id.filter(|s| tracks.iter().any(|t| t.id == *s && !t.missing)).map(str::to_string).or_else(|| tracks.iter().find(|t| !t.missing).map(|t| t.id.clone()));
        self.tracks = tracks;
        self.current_id = start.clone().or_else(|| self.tracks.first().map(|t| t.id.clone()));
        self.position_sec = 0.0;
        start
    }

    /// Appends tracks to the queue (deduped) without touching playback. Returns how many were new.
    pub fn enqueue(&mut self, ids: &[String]) -> usize {
        let tracks = self.resolve(ids);
        self.add_tracks(tracks).1
    }

    /// Re-checks every library track on disk. Returns how many are missing.
    pub fn refresh_missing(&mut self) -> usize {
        for t in &mut self.library_tracks {
            t.missing = !t.source.local_path().is_some_and(|p| Path::new(p).is_file());
        }
        self.library_tracks.iter().filter(|t| t.missing).count()
    }

    /// Appends new tracks (deduped by canonical id). Returns the ids of the
    /// given tracks in order (already-queued ones included) and how many were new.
    pub fn add_tracks(&mut self, tracks: Vec<PlayerTrack>) -> (Vec<String>, usize) {
        let mut ids = Vec::new();
        let mut added = 0;
        for t in tracks {
            ids.push(t.id.clone());
            if let Some(existing) = self.tracks.iter_mut().find(|x| x.id == t.id) {
                existing.missing = false;
                continue;
            }
            if self.tracks.len() >= MAX_TRACKS {
                continue;
            }
            self.tracks.push(t);
            added += 1;
        }
        if self.current_id.is_none() {
            self.current_id = self.tracks.iter().find(|t| !t.missing).map(|t| t.id.clone());
            self.position_sec = 0.0;
        }
        (ids, added)
    }

    /// Removes a track; the current one moves to its neighbour (paused at 0).
    pub fn remove(&mut self, id: &str) -> bool {
        let Some(i) = self.tracks.iter().position(|t| t.id == id) else { return false };
        self.tracks.remove(i);
        if self.current_id.as_deref() == Some(id) {
            self.current_id = self.tracks.get(i).or_else(|| self.tracks.last()).map(|t| t.id.clone());
            self.position_sec = 0.0;
        }
        true
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
        self.current_id = None;
        self.position_sec = 0.0;
    }

    /// New order from `ids`; unknown ids are ignored, unlisted tracks keep their relative order at the end.
    pub fn reorder(&mut self, ids: &[String]) {
        let mut out: Vec<PlayerTrack> = Vec::with_capacity(self.tracks.len());
        for id in ids {
            if let Some(i) = self.tracks.iter().position(|t| &t.id == id) {
                out.push(self.tracks.remove(i));
            }
        }
        out.append(&mut self.tracks);
        self.tracks = out;
    }

    pub fn apply(&mut self, p: &PlaybackPatch) {
        if let Some(cur) = &p.current_id {
            match cur {
                Some(id) if self.find(id).is_some() => {
                    if self.current_id.as_deref() != Some(id) {
                        self.position_sec = 0.0;
                    }
                    self.current_id = Some(id.clone());
                }
                Some(_) => {}
                None => {
                    self.current_id = None;
                    self.position_sec = 0.0;
                }
            }
        }
        if let Some(v) = p.position_sec {
            self.position_sec = finite_or(v, 0.0).max(0.0);
        }
        if let Some(v) = p.volume {
            self.volume = if v.is_finite() { v.clamp(0.0, 1.0) } else { self.volume };
        }
        if let Some(v) = p.muted {
            self.muted = v;
        }
        if let Some(v) = p.playback_rate {
            if v.is_finite() {
                self.playback_rate = v.clamp(0.25, 4.0);
            }
        }
        if let Some(v) = p.repeat_mode {
            self.repeat_mode = v;
        }
        if let (Some(id), Some(d)) = (&p.duration_for, p.duration_sec) {
            if d.is_finite() && d > 0.0 {
                for t in self.tracks.iter_mut().chain(self.library_tracks.iter_mut()).filter(|t| &t.id == id) {
                    t.duration_sec = Some(d);
                }
            }
        }
    }

    /// Startup view: re-register every local track (gone → `missing`), always
    /// paused; `resume = false` keeps the queue but rewinds to the start.
    pub fn prepare_for_startup(&mut self, resume: bool) {
        let reg = media_registry::registry();
        for t in &mut self.tracks {
            let entry = t.source.local_path().and_then(|p| reg.register(p));
            match entry {
                Some(e) => {
                    t.missing = false;
                    t.media_kind = e.kind;
                    t.id = e.id;
                }
                None => t.missing = true,
            }
        }
        self.sanitize();
        if !resume {
            self.position_sec = 0.0;
        }
    }
}

/// `Movie.Name.2024.1080p.mp4` → `Movie.Name.2024.1080p` (the WebView tidies further).
pub fn title_from_path(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Builds a queue entry for a supported, existing file (registers it).
pub fn track_for(path: &Path) -> Option<PlayerTrack> {
    let e = media_registry::registry().register(path)?;
    Some(PlayerTrack {
        title: title_from_path(&e.path),
        source: TrackSource::LocalFile { path: e.path.to_string_lossy().into_owned() },
        media_kind: e.kind,
        id: e.id,
        duration_sec: None,
        thumb_key: None,
        missing: false,
    })
}

/// Files and folders → supported media files: folders recurse up to
/// `max_depth` levels (entries sorted by name, case-insensitive), at most
/// `max_tracks` results, order preserved, duplicates (same spelling) dropped.
pub fn expand_paths(paths: &[PathBuf], max_depth: usize, max_tracks: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut scanned = 0usize;
    fn walk(dir: &Path, depth: usize, max_depth: usize, max: usize, scanned: &mut usize, out: &mut Vec<PathBuf>, seen: &mut HashSet<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<(PathBuf, bool)> = rd.flatten().filter_map(|e| e.file_type().ok().map(|ft| (e.path(), ft.is_dir()))).collect();
        entries.sort_by_key(|(p, _)| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default());
        // Files first (an album's tracks before its "Extras" folder).
        entries.sort_by_key(|(_, d)| *d);
        for (p, is_dir) in entries {
            if out.len() >= max || *scanned >= MAX_SCANNED {
                return;
            }
            *scanned += 1;
            if is_dir {
                if depth < max_depth {
                    walk(&p, depth + 1, max_depth, max, scanned, out, seen);
                }
            } else if media_registry::is_media_path(&p) && seen.insert(p.to_string_lossy().to_lowercase()) {
                out.push(p);
            }
        }
    }
    for p in paths {
        if out.len() >= max_tracks {
            break;
        }
        if p.is_dir() {
            walk(p, 1, max_depth, max_tracks, &mut scanned, &mut out, &mut seen);
        } else if media_registry::is_media_path(p) && p.is_file() && seen.insert(p.to_string_lossy().to_lowercase()) {
            out.push(p.clone());
        }
    }
    out
}

// ───────────────────────────── persistence ─────────────────────────────

pub fn state_path() -> PathBuf {
    crate::drawer_config::data_dir().join("player_state.json")
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn parse(path: &Path) -> Result<PlayerState, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str::<PlayerState>(&text).map_err(|e| e.to_string())
}

/// Primary → `.bak` → defaults (never fails). Returns whether a file was recovered from `.bak`.
pub fn load(path: &Path) -> (PlayerState, bool) {
    match parse(path) {
        Ok(s) => return (s, false),
        Err(e) if path.exists() => tracing::warn!("{} unreadable ({e}); trying the backup", path.display()),
        Err(_) => {}
    }
    match parse(&sibling(path, ".bak")) {
        Ok(s) => {
            tracing::warn!("player state recovered from {}", sibling(path, ".bak").display());
            (s, true)
        }
        Err(_) => (PlayerState::default(), false),
    }
}

/// Atomic save: temp file → back up the current *valid* file → rename over it.
pub fn save(state: &PlayerState, path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    let tmp = sibling(path, ".tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    if parse(path).is_ok() {
        std::fs::copy(path, sibling(path, ".bak")).map_err(|e| format!("backup: {e}"))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("replace {}: {e}", path.display()))
}

// ───────────────────────────── process-wide state ─────────────────────────────

static STATE: Mutex<Option<PlayerState>> = Mutex::new(None);
static SAVE_GEN: AtomicU64 = AtomicU64::new(0);

/// Startup: load, re-register, always paused.
pub fn init(resume: bool) -> PlayerState {
    let (mut s, recovered) = load(&state_path());
    s.prepare_for_startup(resume);
    let missing = s.tracks.iter().filter(|t| t.missing).count();
    tracing::info!(
        "player state{}: {} track(s) ({missing} missing), current {:?} at {:.1}s, volume {:.2}, repeat {:?} — starts paused",
        if recovered { " (from .bak)" } else { "" },
        s.tracks.len(),
        s.current().map(|t| t.title.as_str()),
        s.position_sec,
        s.volume,
        s.repeat_mode
    );
    *lock(&STATE) = Some(s.clone());
    s
}

pub fn snapshot() -> PlayerState {
    lock(&STATE).clone().unwrap_or_default()
}

/// Mutates the shared state and schedules a debounced save. Returns `f`'s result.
pub fn update<R>(f: impl FnOnce(&mut PlayerState) -> R) -> (R, PlayerState) {
    let (r, snap) = {
        let mut g = lock(&STATE);
        let s = g.get_or_insert_with(PlayerState::default);
        let r = f(s);
        (r, s.clone())
    };
    schedule_save();
    (r, snap)
}

/// One deferred write of the *latest* state ~0.9 s after the last change
/// (a single sleeping thread per burst; superseded bursts exit without writing).
pub fn schedule_save() {
    let gen = SAVE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(SAVE_DEBOUNCE);
        if SAVE_GEN.load(Ordering::Acquire) != gen {
            return;
        }
        flush();
    });
}

/// Writes the current state now (also on shutdown).
pub fn flush() {
    static SAVING: Mutex<()> = Mutex::new(());
    let _g = lock(&SAVING);
    let Some(s) = lock(&STATE).clone() else { return };
    if let Err(e) = save(&s, &state_path()) {
        tracing::warn!("saving player_state.json failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fluentos-player-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn track(id: &str) -> PlayerTrack {
        PlayerTrack { id: id.into(), source: TrackSource::LocalFile { path: format!(r"C:\m\{id}.mp3") }, title: id.into(), media_kind: MediaKind::Audio, duration_sec: None, thumb_key: None, missing: false }
    }

    #[test]
    fn serde_shape_and_backward_compat() {
        let s: PlayerState = serde_json::from_str("{}").unwrap();
        assert_eq!(s, PlayerState::default());
        assert_eq!(s.volume, 0.7);
        assert_eq!(s.playback_rate, 1.0);
        assert_eq!(s.repeat_mode, RepeatMode::List);
        assert!(!s.pinned);
        let mut full = PlayerState::default();
        full.tracks.push(track("0123456789abcdef"));
        full.repeat_mode = RepeatMode::Shuffle;
        let v = serde_json::to_value(&full).unwrap();
        assert_eq!(v["repeatMode"], "shuffle");
        assert_eq!(v["tracks"][0]["source"]["type"], "local_file");
        assert_eq!(v["tracks"][0]["mediaKind"], "audio");
        assert!(v["tracks"][0].get("missing").is_none(), "missing=false is not written");
        let back: PlayerState = serde_json::from_value(v).unwrap();
        assert_eq!(back, full);
        // Unknown future fields are ignored; a missing track field defaults.
        let s: PlayerState = serde_json::from_str(r#"{"volume":0.3,"future":1,"tracks":[{"id":"0123456789abcdef","source":{"type":"local_file","path":"C:\\a.mp3"},"title":"a","mediaKind":"video"}]}"#).unwrap();
        assert_eq!(s.volume, 0.3);
        assert_eq!(s.tracks[0].media_kind, MediaKind::Video);
        assert_eq!(s.tracks[0].duration_sec, None);
    }

    #[test]
    fn library_nav_defaults_round_trip_and_change_detection() {
        // A pre-v3.4 file: the new fields default.
        let s: PlayerState = serde_json::from_str(r#"{"volume":0.5,"favoriteIds":["a"]}"#).unwrap();
        assert_eq!((s.last_library_view.as_str(), s.last_library_rel.as_str(), s.last_library_track_id.as_deref()), ("all", "", None));
        let mut s = PlayerState::default();
        assert!(s.set_library_nav("lib-dir-music", "/Courses/Rust/", Some("t1")));
        assert_eq!((s.last_library_view.as_str(), s.last_library_rel.as_str(), s.last_library_track_id.as_deref()), ("lib-dir-music", "Courses/Rust", Some("t1")));
        assert!(!s.set_library_nav("lib-dir-music", "Courses/Rust", Some("t1")), "same location: no save");
        assert!(s.set_library_nav("pl-1", "", None));
        assert!(s.set_library_nav("", "", Some("")), "blank → all");
        assert_eq!((s.last_library_view.as_str(), s.last_library_track_id.as_deref()), ("all", None));
        // Save round trip (camelCase keys).
        s.set_library_nav("lib-dir-music", "Courses/Rust", Some("t9"));
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["lastLibraryView"], "lib-dir-music");
        assert_eq!(v["lastLibraryRel"], "Courses/Rust");
        assert_eq!(v["lastLibraryTrackId"], "t9");
        assert_eq!(serde_json::from_value::<PlayerState>(v).unwrap(), s);
        // Over-long ids are clipped.
        s.set_library_nav(&"x".repeat(5000), "", None);
        assert_eq!(s.last_library_view.len(), MAX_LIBRARY_NAV_LEN);
    }

    #[test]
    fn atomic_save_load_and_bak_recovery() {
        let d = tmp_dir("persist");
        let path = d.join("player_state.json");
        assert_eq!(load(&path), (PlayerState::default(), false), "missing file → defaults");
        let mut a = PlayerState { volume: 0.4, ..Default::default() };
        save(&a, &path).unwrap();
        assert!(!sibling(&path, ".bak").exists(), "nothing to back up on first save");
        a.volume = 0.5;
        save(&a, &path).unwrap();
        assert_eq!(parse(&sibling(&path, ".bak")).unwrap().volume, 0.4, "previous valid file kept as .bak");
        assert!(!sibling(&path, ".tmp").exists());
        assert_eq!(load(&path).0.volume, 0.5);
        std::fs::write(&path, b"{ corrupt").unwrap();
        let (r, recovered) = load(&path);
        assert!(recovered);
        assert_eq!(r.volume, 0.4);
        // A save over a corrupt primary never backs up the corruption.
        save(&a, &path).unwrap();
        assert_eq!(parse(&sibling(&path, ".bak")).unwrap().volume, 0.4);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn queue_operations() {
        let mut s = PlayerState::default();
        let (ids, n) = s.add_tracks(vec![track("000000000000000a"), track("000000000000000b"), track("000000000000000a")]);
        assert_eq!(n, 2);
        assert_eq!(ids.len(), 3);
        assert_eq!(s.current_id.as_deref(), Some("000000000000000a"), "first add selects a current track");
        s.add_tracks(vec![track("000000000000000c")]);
        s.reorder(&["000000000000000c".into(), "ffffffffffffffff".into(), "000000000000000a".into()]);
        assert_eq!(s.tracks.iter().map(|t| &t.id[15..]).collect::<String>(), "cab");
        s.position_sec = 30.0;
        assert!(s.remove("000000000000000a"));
        assert_eq!(s.current_id.as_deref(), Some("000000000000000b"), "current moves to the neighbour");
        assert_eq!(s.position_sec, 0.0);
        assert!(!s.remove("000000000000000a"));
        s.apply(&PlaybackPatch { current_id: Some(Some("000000000000000c".into())), volume: Some(3.0), playback_rate: Some(1.5), position_sec: Some(f64::NAN), ..Default::default() });
        assert_eq!(s.current_id.as_deref(), Some("000000000000000c"));
        assert_eq!(s.volume, 1.0);
        assert_eq!(s.playback_rate, 1.5);
        assert_eq!(s.position_sec, 0.0);
        s.apply(&PlaybackPatch { current_id: Some(Some("nope".into())), ..Default::default() });
        assert_eq!(s.current_id.as_deref(), Some("000000000000000c"), "unknown ids are ignored");
        s.apply(&PlaybackPatch { duration_for: Some("000000000000000c".into()), duration_sec: Some(212.5), ..Default::default() });
        assert_eq!(s.find("000000000000000c").unwrap().duration_sec, Some(212.5));
        let patch: PlaybackPatch = serde_json::from_str(r#"{"currentId":null}"#).unwrap();
        assert_eq!(patch.current_id, Some(None));
        s.apply(&patch);
        assert_eq!(s.current_id, None);
        let patch: PlaybackPatch = serde_json::from_str(r#"{"volume":0.2}"#).unwrap();
        assert_eq!(patch.current_id, None, "absent stays unchanged");
        s.clear();
        assert!(s.tracks.is_empty() && s.current_id.is_none());
    }

    #[test]
    fn expansion_registration_and_startup() {
        let d = tmp_dir("expand");
        std::fs::create_dir_all(d.join("Album").join("Disc 2").join("deep").join("deeper")).unwrap();
        for f in ["b.mp3", "a.FLAC", "cover.jpg", "notes.txt", "clip.mp4"] {
            std::fs::write(d.join("Album").join(f), b"x").unwrap();
        }
        std::fs::write(d.join("Album").join("Disc 2").join("c.ogg"), b"x").unwrap();
        std::fs::write(d.join("Album").join("Disc 2").join("deep").join("deeper").join("too-deep.mp3"), b"x").unwrap();
        let loose = d.join("single.m4a");
        std::fs::write(&loose, b"x").unwrap();
        let got = expand_paths(&[d.join("Album"), loose.clone(), d.join("Album").join("b.mp3"), d.join("Album").join("notes.txt")], MAX_DEPTH, MAX_TRACKS);
        let names: Vec<String> = got.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["a.FLAC", "b.mp3", "clip.mp4", "c.ogg", "single.m4a"], "files first, sorted, depth-bounded, deduped, media only");
        assert_eq!(expand_paths(&[d.join("Album")], MAX_DEPTH, 2).len(), 2, "track cap");
        let tracks: Vec<PlayerTrack> = got.iter().filter_map(|p| track_for(p)).collect();
        assert_eq!(tracks.len(), 5);
        assert_eq!(tracks[2].media_kind, MediaKind::Video);
        assert_eq!(tracks[0].title, "a");
        let mut s = PlayerState::default();
        s.add_tracks(tracks);
        s.position_sec = 42.0;
        // A deleted file is kept but marked missing; resume keeps the position.
        std::fs::remove_file(d.join("Album").join("b.mp3")).unwrap();
        let mut resumed = s.clone();
        resumed.prepare_for_startup(true);
        assert_eq!(resumed.tracks.iter().filter(|t| t.missing).count(), 1);
        assert!(resumed.tracks[1].missing);
        assert_eq!(resumed.position_sec, 42.0);
        let mut fresh = s.clone();
        fresh.prepare_for_startup(false);
        assert_eq!(fresh.position_sec, 0.0, "resume off rewinds but keeps the queue");
        assert_eq!(fresh.tracks.len(), 5);
        assert_eq!(title_from_path(Path::new(r"C:\v\Movie.Name.2024.mp4")), "Movie.Name.2024");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn track_at(id: &str, path: &str) -> PlayerTrack {
        PlayerTrack { id: id.into(), source: TrackSource::LocalFile { path: path.into() }, title: id.into(), media_kind: MediaKind::Audio, duration_sec: None, thumb_key: None, missing: false }
    }

    #[test]
    fn legacy_v31_state_migrates_queue_into_the_library() {
        let legacy = r#"{"tracks":[{"id":"000000000000000a","source":{"type":"local_file","path":"C:\\m\\a.mp3"},"title":"a","mediaKind":"audio"},{"id":"000000000000000b","source":{"type":"local_file","path":"C:\\m\\b.mp3"},"title":"b","mediaKind":"audio"}],"currentId":"000000000000000a","volume":0.5}"#;
        let mut s: PlayerState = serde_json::from_str(legacy).unwrap();
        assert!(s.library_tracks.is_empty() && s.playlists.is_empty() && s.favorite_ids.is_empty() && s.library_folders.is_empty());
        s.sanitize();
        assert_eq!(s.library_tracks.len(), 2, "queue mirrored into the library");
        assert_eq!(s.tracks.len(), 2, "queue untouched");
        assert_eq!(s.volume, 0.5);
        s.sanitize();
        assert_eq!(s.library_tracks.len(), 2, "idempotent (deduped)");
        let v = serde_json::to_value(&s).unwrap();
        assert!(v["libraryTracks"].is_array() && v["favoriteIds"].is_array() && v["playlists"].is_array() && v["libraryFolders"].is_array());
    }

    #[test]
    fn favorites_and_playlist_crud_are_reference_only() {
        let d = tmp_dir("lib-crud");
        let f = d.join("keep.mp3");
        std::fs::write(&f, b"x").unwrap();
        let mut s = PlayerState::default();
        s.upsert_library(vec![track_at("000000000000000a", &f.to_string_lossy()), track_at("000000000000000b", r"C:\m\b.mp3")]);
        assert!(s.toggle_favorite("000000000000000a"));
        assert!(!s.toggle_favorite("000000000000000a"), "toggles off");
        assert!(!s.toggle_favorite("ffffffffffffffff"), "unknown ids are ignored");
        assert!(s.favorite_ids.is_empty());
        s.toggle_favorite("000000000000000b");
        let pl = s.create_playlist("  Road trip  ", 1).unwrap();
        assert!(pl.starts_with("pl-") && pl.len() == 11, "{pl}");
        assert_eq!(s.playlists[0].name, "Road trip");
        assert_eq!(s.create_playlist("   ", 2), None, "empty names refused");
        let pl2 = s.create_playlist("Road trip", 1).unwrap();
        assert_ne!(pl, pl2, "ids stay unique");
        assert_eq!(s.add_to_playlist(&pl, &["000000000000000a".into(), "000000000000000b".into(), "000000000000000a".into(), "ffffffffffffffff".into()]), Some(2));
        assert!(s.rename_playlist(&pl, "Drive"));
        assert!(!s.rename_playlist(&pl, " "));
        assert!(s.remove_from_playlist(&pl, "000000000000000a"));
        assert_eq!(s.playlists[0].track_ids, ["000000000000000b"]);
        // Removing a library track drops it from favourites and playlists — never the file.
        assert!(s.remove_library_track("000000000000000b"));
        assert!(s.favorite_ids.is_empty() && s.playlists[0].track_ids.is_empty());
        assert!(s.delete_playlist(&pl2));
        assert!(!s.delete_playlist(&pl2));
        assert!(s.remove_library_track("000000000000000a"));
        assert!(f.exists(), "disk untouched");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn folder_scan_rescan_and_reference_only_removal() {
        let d = tmp_dir("lib-scan");
        let music = d.join("Music");
        std::fs::create_dir_all(music.join("Album")).unwrap();
        for f in ["x.mp3", "Album\\y.flac", "Album\\clip.mp4", "cover.jpg"] {
            std::fs::write(music.join(f), b"x").unwrap();
        }
        let outside = d.join("loose.ogg");
        std::fs::write(&outside, b"x").unwrap();
        let mut s = PlayerState::default();
        let id = s.add_library_folder(&music).unwrap();
        assert!(id.starts_with("lib-dir-"));
        assert_eq!(s.add_library_folder(&music), Some(id.clone()), "deduped");
        assert_eq!(s.library_folders[0].name, "Music");
        let files = expand_paths(std::slice::from_ref(&music), LIB_DEPTH, MAX_LIB_TRACKS);
        let tracks: Vec<PlayerTrack> = files.iter().filter_map(|p| track_for(p)).collect();
        assert_eq!(s.upsert_library(tracks), 3);
        s.upsert_library(vec![track_for(&outside).unwrap()]);
        assert_eq!(s.library_tracks.len(), 4);
        // Rescan: a deleted file turns missing; a new file is picked up.
        std::fs::remove_file(music.join("x.mp3")).unwrap();
        std::fs::write(music.join("new.wav"), b"x").unwrap();
        assert_eq!(s.refresh_missing(), 1);
        let again: Vec<PlayerTrack> = expand_paths(std::slice::from_ref(&music), LIB_DEPTH, MAX_LIB_TRACKS).iter().filter_map(|p| track_for(p)).collect();
        assert_eq!(s.upsert_library(again), 1, "only the new file is added");
        let fav = s.library_tracks.iter().find(|t| t.title == "y").unwrap().id.clone();
        s.toggle_favorite(&fav);
        // Unlink without forgetting tracks, then unlink + forget.
        assert_eq!(s.remove_library_folder(&id, false), Some(0));
        assert_eq!(s.library_tracks.len(), 5);
        s.add_library_folder(&music);
        assert_eq!(s.remove_library_folder(&id, true), Some(4), "only tracks inside the folder");
        assert_eq!(s.library_tracks.len(), 1);
        assert!(s.favorite_ids.is_empty());
        assert!(music.join("Album").join("y.flac").exists() && outside.exists(), "disk untouched");
        assert!(path_in_dir(r"C:\Music\a.mp3", r"c:/music/"));
        assert!(!path_in_dir(r"C:\Music2\a.mp3", r"C:\Music"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn scan_depth_six_keeps_nested_paths() {
        let d = tmp_dir("lib-deep");
        let root = d.join("Courses");
        let deep5 = root.join("Rust").join("Part 1").join("Week 2").join("Day 3").join("Extra");
        let deep6 = deep5.join("TooDeep");
        std::fs::create_dir_all(&deep6).unwrap();
        std::fs::write(root.join("Intro.mp4"), b"x").unwrap();
        std::fs::write(deep5.join("Lesson 10.mp4"), b"x").unwrap();
        std::fs::write(deep6.join("lost.mp3"), b"x").unwrap();
        let mut s = PlayerState::default();
        s.add_library_folder(&root).unwrap();
        let files = expand_paths(std::slice::from_ref(&root), LIB_DEPTH, MAX_LIB_TRACKS);
        assert_eq!(files.len(), 2, "root + 5 nested levels, nothing deeper: {files:?}");
        s.upsert_library(files.iter().filter_map(|p| track_for(p)).collect());
        let lesson = s.library_tracks.iter().find(|t| t.title.starts_with("Lesson")).unwrap();
        assert_eq!(PathBuf::from(lesson.source.local_path().unwrap()), deep5.join("Lesson 10.mp4"), "the real nested path is kept (the UI rebuilds the tree from it)");
        // Persistence round-trip keeps the folder + path format.
        let back: PlayerState = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.library_tracks.len(), 2);
        assert_eq!(back.library_folders[0].path, s.library_folders[0].path);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn play_collection_and_enqueue() {
        let mut s = PlayerState::default();
        s.add_tracks(vec![track("000000000000000f")]);
        s.position_sec = 50.0;
        let mut miss = track("000000000000000b");
        miss.missing = true;
        s.upsert_library(vec![track("000000000000000a"), miss, track("000000000000000c")]);
        let ids: Vec<String> = ["000000000000000b", "000000000000000a", "000000000000000c", "000000000000000a"].iter().map(|x| x.to_string()).collect();
        assert_eq!(s.play_collection(&ids, Some("000000000000000c")).as_deref(), Some("000000000000000c"));
        assert_eq!(s.tracks.len(), 3, "queue replaced, deduped");
        assert_eq!(s.position_sec, 0.0);
        assert_eq!(s.play_collection(&ids, Some("000000000000000b")).as_deref(), Some("000000000000000a"), "a missing start falls back to the first playable");
        assert_eq!(s.play_collection(&[], None), None);
        assert_eq!(s.tracks.len(), 3, "empty collections leave the queue alone");
        s.upsert_library(vec![track("000000000000000d")]);
        assert_eq!(s.enqueue(&["000000000000000d".into(), "000000000000000a".into()]), 1);
        assert_eq!(s.current_id.as_deref(), Some("000000000000000a"), "enqueue never changes the current track");
        assert_eq!(s.tracks.last().unwrap().id, "000000000000000d");
    }
}
