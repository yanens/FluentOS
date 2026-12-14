//! IPC commands of the v3.1 `mini-player`. The WebView only ever sees opaque
//! track ids and `fluent-asset` URLs (`/media/{id}`, `/thumb/{hash}`); file
//! paths stay in Rust (`player_state`, `media_registry`).

use crate::drawer_config::{clamp_offset_pct, DrawerConfig, DrawerEdge, PlayerConfig, PlayerSizePreset};
use crate::media_registry::{self, MediaKind};
use crate::player_state::{self, MediaPlaylist, PlaybackPatch, PlayerState, PlayerTrack, RepeatMode};
use crate::state::{self, lock};
use crate::win32::mini_player::{self, ModeView, WindowMode};
use crate::win32::{acrylic, explorer_ctx, shell_ops};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;
use tauri::Emitter;

type CmdResult<T> = Result<T, String>;

/// Thumbnails rendered per request (current track first); the rest come on later views.
const THUMB_BATCH: usize = 24;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackView {
    pub id: String,
    pub title: String,
    pub media_kind: MediaKind,
    pub ext: String,
    pub duration_sec: Option<f64>,
    /// `http://fluent-asset.localhost/media/{id}` (None while the file is missing).
    pub url: Option<String>,
    pub thumb: Option<String>,
    pub missing: bool,
    /// Parent folder *name* only (Library subtitle / search).
    pub folder: String,
    /// Full local path — only on **Media Library** rows (v3.1-Polish 2: the
    /// folder browser rebuilds the linked folder's subfolder tree from it).
    /// Queue rows never carry it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    pub id: String,
    pub name: String,
    /// The linked folder's own path (root of the folder browser).
    pub path: String,
    /// Library tracks inside it.
    pub count: usize,
}

/// The Media Library half of the view (sent with library / add operations;
/// queue-only replies omit it and the WebView keeps its last copy).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryData {
    pub folders: Vec<FolderView>,
    pub tracks: Vec<TrackView>,
    pub favorite_ids: Vec<String>,
    pub playlists: Vec<MediaPlaylist>,
    /// v3.4: where the library was left (see `PlayerState::set_library_nav`).
    pub last_library_view: String,
    pub last_library_rel: String,
    pub last_library_track_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerView {
    pub config: PlayerConfig,
    pub tracks: Vec<TrackView>,
    pub current_id: Option<String>,
    pub position_sec: f64,
    pub volume: f32,
    pub muted: bool,
    pub playback_rate: f32,
    pub repeat_mode: RepeatMode,
    pub mode: ModeView,
    pub lang: crate::i18n::Lang,
    pub acrylic: bool,
    pub is_playing: bool,
    /// Start this track now (enqueue-and-play, a drop on an idle player).
    pub autoplay_id: Option<String>,
    /// Edge the drawer uses.
    pub drawer_edge: DrawerEdge,
    /// Show / tuck hotkey in use (`Ctrl+Alt+M`, fallback `Ctrl+Alt+K`).
    pub toggle_hotkey: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryData>,
}

fn thumb_url(key: &str) -> String {
    format!("http://fluent-asset.localhost/thumb/{key}")
}

fn stat_key(path: &str) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let modified = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
    Some(crate::asset_cache::thumb_key(path, modified, m.len()))
}

pub fn track_view(t: &PlayerTrack, thumb: Option<String>) -> TrackView {
    let ext = t.source.local_path().and_then(|p| std::path::Path::new(p).extension().map(|e| e.to_string_lossy().to_lowercase())).unwrap_or_default();
    TrackView {
        id: t.id.clone(),
        title: t.title.clone(),
        media_kind: t.media_kind,
        ext,
        duration_sec: t.duration_sec,
        url: (!t.missing).then(|| media_registry::media_url(&t.id)),
        thumb,
        missing: t.missing,
        path: None,
        folder: t.source.local_path().and_then(|p| std::path::Path::new(p).parent()).and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
    }
}

static THUMBS_IN_FLIGHT: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Cached thumbnails as URLs; missing ones (current track first, ≤ 24) are
/// rendered on the context STA and pushed as `player-thumbs` batches.
fn resolve_thumbs(s: &PlayerState) -> HashMap<String, String> {
    let cache = crate::asset_cache::thumb();
    let mut out = HashMap::new();
    let mut todo = Vec::new();
    let mut order: Vec<&PlayerTrack> = s.tracks.iter().filter(|t| !t.missing).collect();
    if let Some(i) = order.iter().position(|t| Some(&t.id) == s.current_id.as_ref()) {
        let cur = order.remove(i);
        order.insert(0, cur);
    }
    // Then the library (queue ids first; each id once).
    let queued: HashSet<&str> = s.tracks.iter().map(|t| t.id.as_str()).collect();
    order.extend(s.library_tracks.iter().filter(|t| !t.missing && !queued.contains(t.id.as_str())));
    for t in order {
        let Some(path) = t.source.local_path() else { continue };
        let Some(key) = t.thumb_key.clone().filter(|k| cache.contains(k)).or_else(|| stat_key(path)) else { continue };
        if cache.contains(&key) {
            out.insert(t.id.clone(), thumb_url(&key));
        } else if todo.len() < THUMB_BATCH {
            todo.push((t.id.clone(), path.to_string(), key));
        }
    }
    let todo: Vec<_> = {
        let mut g = lock(&THUMBS_IN_FLIGHT);
        let set = g.get_or_insert_with(HashSet::new);
        todo.into_iter().filter(|(_, _, key)| set.insert(key.clone())).collect()
    };
    if !todo.is_empty() {
        explorer_ctx::post(move || {
            let mut batch = HashMap::new();
            for (id, path, key) in &todo {
                if let Some(png) = shell_ops::render_thumb(path) {
                    crate::asset_cache::thumb().insert(key, crate::asset_cache::Asset { mime: "image/png", bytes: std::sync::Arc::new(png) });
                    batch.insert(id.clone(), thumb_url(key));
                }
            }
            if let Some(set) = lock(&THUMBS_IN_FLIGHT).as_mut() {
                for (_, _, key) in &todo {
                    set.remove(key);
                }
            }
            tracing::debug!("mini-player: {}/{} thumbnail(s) rendered", batch.len(), todo.len());
            if !batch.is_empty() {
                let keys: HashMap<String, String> = todo.iter().filter(|(id, _, _)| batch.contains_key(id)).map(|(id, _, k)| (id.clone(), k.clone())).collect();
                player_state::update(|s| {
                    for t in s.tracks.iter_mut().chain(s.library_tracks.iter_mut()) {
                        if let Some(k) = keys.get(&t.id) {
                            t.thumb_key = Some(k.clone());
                        }
                    }
                });
                if let Some(app) = state::get().map(|s| s.app.clone()) {
                    let _ = app.emit_to(mini_player::PLAYER_LABEL, mini_player::EVT_THUMBS, &batch);
                }
                // v3.2: the taskbar bar's cover, when the current track's thumbnail just landed.
                for (id, k) in &keys {
                    crate::win32::taskbar_bar::set_thumb_for(id, k);
                }
            }
        });
    }
    out
}

pub fn build_view(s: &PlayerState, autoplay_id: Option<String>) -> PlayerView {
    let cfg = state::get().map(|x| x.config()).unwrap_or_default();
    let thumbs = resolve_thumbs(s);
    PlayerView {
        config: cfg.player.clone(),
        tracks: s.tracks.iter().map(|t| track_view(t, thumbs.get(&t.id).cloned())).collect(),
        current_id: s.current_id.clone(),
        position_sec: s.position_sec,
        volume: s.volume,
        muted: s.muted,
        playback_rate: s.playback_rate,
        repeat_mode: s.repeat_mode,
        mode: mini_player::mode_view(),
        lang: crate::i18n::current(),
        acrylic: acrylic::acrylic_supported(),
        is_playing: mini_player::is_playing(),
        autoplay_id,
        drawer_edge: cfg.edge,
        toggle_hotkey: mini_player::toggle_hotkey(),
        library: None,
    }
}

/// Library half of the view (thumbs come from the same `resolve_thumbs` pass).
fn library_data(s: &PlayerState, thumbs: &HashMap<String, String>) -> LibraryData {
    let folders = s
        .library_folders
        .iter()
        .map(|f| FolderView {
            id: f.id.clone(),
            name: f.name.clone(),
            path: f.path.clone(),
            count: s.library_tracks.iter().filter(|t| t.source.local_path().is_some_and(|p| player_state::path_in_dir(p, &f.path))).count(),
        })
        .collect();
    LibraryData {
        folders,
        // Library rows never play directly (they go through the queue): no media URL.
        tracks: s.library_tracks.iter().map(|t| TrackView { url: None, path: t.source.local_path().map(str::to_string), ..track_view(t, thumbs.get(&t.id).cloned()) }).collect(),
        favorite_ids: s.favorite_ids.clone(),
        playlists: s.playlists.clone(),
        last_library_view: s.last_library_view.clone(),
        last_library_rel: s.last_library_rel.clone(),
        last_library_track_id: s.last_library_track_id.clone(),
    }
}

/// v3.4: the Media Library's section / sub-folder / track, kept across closes
/// and restarts. Writes (debounced) only when the location actually changed.
#[tauri::command]
pub async fn player_save_library_nav(view: String, rel: String, track_id: Option<String>) -> CmdResult<()> {
    let mut probe = player_state::snapshot();
    if probe.set_library_nav(&view, &rel, track_id.as_deref()) {
        player_state::update(|s| s.set_library_nav(&view, &rel, track_id.as_deref()));
        tracing::debug!("media library location -> {view} / {rel:?} ({track_id:?})");
    }
    Ok(())
}

/// Queue + library view.
pub fn build_full_view(s: &PlayerState, autoplay_id: Option<String>) -> PlayerView {
    let mut v = build_view(s, autoplay_id);
    let thumbs: HashMap<String, String> = v.tracks.iter().filter_map(|t| t.thumb.clone().map(|u| (t.id.clone(), u))).collect();
    let mut all = thumbs;
    all.extend(resolve_cached_library_thumbs(s));
    v.library = Some(library_data(s, &all));
    v
}

/// Cached thumbnails of library tracks (rendering is queued by `resolve_thumbs`).
fn resolve_cached_library_thumbs(s: &PlayerState) -> HashMap<String, String> {
    let cache = crate::asset_cache::thumb();
    s.library_tracks.iter().filter_map(|t| t.thumb_key.as_ref().filter(|k| cache.contains(k)).map(|k| (t.id.clone(), thumb_url(k)))).collect()
}

/// Expands + registers + enqueues `paths`. `play`: `Some(true)` starts the
/// first new track, `None` starts it only when nothing is playing.
/// Returns the view (with `autoplay_id`) and how many tracks were added.
pub fn add_paths(paths: Vec<PathBuf>, play: Option<bool>) -> (PlayerView, usize) {
    let files = player_state::expand_paths(&paths, player_state::MAX_DEPTH, player_state::MAX_TRACKS);
    let tracks: Vec<PlayerTrack> = files.iter().filter_map(|p| player_state::track_for(p)).collect();
    let n_found = tracks.len();
    let ((ids, added), s) = player_state::update(|s| {
        // Everything dropped / played also lands in the Media Library.
        s.upsert_library(tracks.clone());
        s.add_tracks(tracks)
    });
    let start = play.unwrap_or(!mini_player::is_playing());
    let autoplay = if start { ids.first().cloned() } else { None };
    if let Some(id) = &autoplay {
        player_state::update(|s| s.apply(&PlaybackPatch { current_id: Some(Some(id.clone())), position_sec: Some(0.0), ..Default::default() }));
    }
    let s = if autoplay.is_some() { player_state::snapshot() } else { s };
    tracing::info!("mini-player: {} path(s) → {n_found} media file(s), {added} new; queue {} track(s){}", paths.len(), s.tracks.len(), if autoplay.is_some() { ", playing the first" } else { "" });
    (build_full_view(&s, autoplay), added)
}

/// Adds paths from outside the WebView (pill drop, Smart Capsule) and pushes
/// the new state to it.
pub fn add_paths_and_notify(paths: Vec<PathBuf>, play: Option<bool>) {
    let (view, _) = add_paths(paths, play);
    if let Some(app) = state::get().map(|s| s.app.clone()) {
        let _ = app.emit_to(mini_player::PLAYER_LABEL, mini_player::EVT_STATE, &view);
    }
}

/// Smart Capsule "Play in Mini Player": enqueue, start the first, reveal.
pub fn enqueue_and_play(paths: Vec<String>) {
    let media: Vec<PathBuf> = paths.into_iter().filter(|p| media_registry::is_media_path(p)).map(PathBuf::from).collect();
    if media.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        add_paths_and_notify(media, Some(true));
        mini_player::peek_from_pill("play in mini player", std::time::Duration::from_millis(2600));
    });
}

// ───────────────────────────── config patch ─────────────────────────────

fn double_u32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<u32>>, D::Error> {
    Option::<u32>::deserialize(d).map(Some)
}

/// Partial player settings (absent = unchanged; `customWidth: null` resets).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerConfigPatch {
    pub enabled: Option<bool>,
    pub edge: Option<DrawerEdge>,
    pub edge_offset_pct: Option<f32>,
    pub size_preset: Option<PlayerSizePreset>,
    #[serde(deserialize_with = "double_u32")]
    pub custom_width: Option<Option<u32>>,
    #[serde(deserialize_with = "double_u32")]
    pub custom_height: Option<Option<u32>>,
    pub hotkeys_enabled: Option<bool>,
    pub resume_position: Option<bool>,
    /// Smart Capsule "Play in Mini Player" switch (v3.1-Polish 2).
    pub show_in_context_menu: Option<bool>,
}

impl PlayerConfigPatch {
    pub fn apply(&self, c: &mut PlayerConfig) {
        if let Some(v) = self.enabled {
            c.enabled = v;
        }
        if let Some(v) = self.edge {
            c.edge = v;
        }
        if let Some(v) = self.edge_offset_pct {
            c.edge_offset_pct = clamp_offset_pct(v);
        }
        if let Some(v) = self.size_preset {
            c.size_preset = v;
            // Picking a preset drops a corner-resized size.
            if self.custom_width.is_none() {
                c.custom_width = None;
            }
            if self.custom_height.is_none() {
                c.custom_height = None;
            }
        }
        if let Some(v) = self.custom_width {
            c.custom_width = v;
        }
        if let Some(v) = self.custom_height {
            c.custom_height = v;
        }
        if let Some(v) = self.hotkeys_enabled {
            c.hotkeys_enabled = v;
        }
        if let Some(v) = self.resume_position {
            c.resume_position = v;
        }
        if let Some(v) = self.show_in_context_menu {
            c.show_in_context_menu = v;
        }
        c.sanitize();
    }
}

fn shared() -> CmdResult<&'static state::Shared> {
    state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))
}

// ───────────────────────────── commands ─────────────────────────────

#[tauri::command]
pub async fn get_player_state() -> CmdResult<PlayerView> {
    Ok(build_full_view(&player_state::snapshot(), None))
}

#[tauri::command]
pub async fn player_ready() -> CmdResult<()> {
    mini_player::on_ready();
    Ok(())
}

#[tauri::command]
pub async fn set_player_content_height(height_logical: u32) -> CmdResult<()> {
    mini_player::set_content_height(height_logical);
    Ok(())
}

#[tauri::command]
pub async fn player_pointer_enter() -> CmdResult<()> {
    mini_player::pointer_enter();
    Ok(())
}

#[tauri::command]
pub async fn player_pointer_leave() -> CmdResult<()> {
    mini_player::pointer_leave();
    Ok(())
}

#[tauri::command]
pub async fn player_set_pinned(pinned: bool) -> CmdResult<ModeView> {
    mini_player::set_pinned(pinned);
    Ok(mini_player::mode_view())
}

#[tauri::command]
pub async fn player_set_window_mode(mode: String) -> CmdResult<ModeView> {
    let m = WindowMode::parse(&mode).ok_or_else(|| format!("unknown mode {mode}"))?;
    mini_player::set_window_mode(m);
    Ok(mini_player::mode_view())
}

#[tauri::command]
pub async fn player_restore_from_expanded() -> CmdResult<ModeView> {
    mini_player::restore_from_expanded();
    Ok(mini_player::mode_view())
}

/// Saves `drawer_config.json`, re-applies placement / hotkeys and notifies
/// both windows. Returns the whole config (the drawer's Settings adopt it).
#[tauri::command]
pub async fn player_update_config(patch: PlayerConfigPatch) -> CmdResult<DrawerConfig> {
    let (_, cfg) = shared()?.update_config(|c| {
        patch.apply(&mut c.player);
        Ok(())
    })?;
    tracing::info!(
        "player config: enabled={} {:?} @ {:.0}% {:?} custom={:?}x{:?} hotkeys={} resume={}",
        cfg.player.enabled,
        cfg.player.edge,
        cfg.player.edge_offset_pct,
        cfg.player.size_preset,
        cfg.player.custom_width,
        cfg.player.custom_height,
        cfg.player.hotkeys_enabled,
        cfg.player.resume_position
    );
    mini_player::on_config_changed(&cfg.player);
    Ok(cfg)
}

/// The cached thumbnail key of track `id` (queue or library), if rendered.
fn cached_thumb_key(s: &PlayerState, id: &str) -> Option<String> {
    let cache = crate::asset_cache::thumb();
    let t = s.tracks.iter().chain(s.library_tracks.iter()).find(|t| t.id == id)?;
    t.thumb_key.clone().filter(|k| cache.contains(k)).or_else(|| t.source.local_path().and_then(stat_key).filter(|k| cache.contains(k)))
}

/// v3.2: what the taskbar bar shows. Called by the player on track change,
/// play / pause / stop / seek / end and ≤ 1×/s while playing.
#[tauri::command]
pub async fn player_sync_taskbar(track_id: Option<String>, title: String, playing: bool, stopped: bool, progress: f32, muted: Option<bool>) -> CmdResult<()> {
    let muted = muted.unwrap_or_else(|| player_state::snapshot().muted);
    let (cur_id, cur_key) = crate::win32::taskbar_bar::current_track();
    let thumb_key = match &track_id {
        Some(id) if cur_id.as_ref() == Some(id) && cur_key.is_some() => cur_key,
        Some(id) => cached_thumb_key(&player_state::snapshot(), id),
        None => None,
    };
    let has_track = track_id.is_some() && !stopped;
    let progress = if progress.is_finite() { progress.clamp(0.0, 1.0) } else { 0.0 };
    crate::win32::taskbar_bar::set_track(crate::win32::taskbar_bar::TrackInfo {
        track_id,
        title: title.chars().take(200).collect(),
        playing: playing && has_track,
        has_track,
        progress,
        thumb_key,
        muted,
    });
    Ok(())
}

/// Startup: the restored current track (paused) before the player WebView reports.
pub fn sync_taskbar_from_state() {
    let s = player_state::snapshot();
    let Some(t) = s.current_id.as_ref().and_then(|id| s.tracks.iter().find(|t| &t.id == id)) else { return };
    let progress = t.duration_sec.filter(|d| *d > 0.0).map(|d| (s.position_sec / d) as f32).unwrap_or(0.0);
    crate::win32::taskbar_bar::set_track(crate::win32::taskbar_bar::TrackInfo {
        track_id: Some(t.id.clone()),
        title: t.title.clone(),
        playing: false,
        has_track: true,
        progress: progress.clamp(0.0, 1.0),
        thumb_key: cached_thumb_key(&s, &t.id),
        muted: s.muted,
    });
}

#[tauri::command]
pub async fn player_save_playback_state(patch: PlaybackPatch) -> CmdResult<()> {
    if let Some(p) = patch.is_playing {
        mini_player::set_playing(p);
    }
    player_state::update(|s| s.apply(&patch));
    Ok(())
}

#[tauri::command]
pub async fn player_add_paths(paths: Vec<String>, play_immediately: bool) -> CmdResult<PlayerView> {
    let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let (view, _) = tauri::async_runtime::spawn_blocking(move || add_paths(paths, Some(play_immediately).filter(|p| *p))).await.map_err(|e| e.to_string())?;
    Ok(view)
}

async fn pick(folder: bool) -> CmdResult<Option<PlayerView>> {
    let title = if folder { crate::tr!("添加文件夹到播放队列", "Add a Folder to the Queue") } else { crate::tr!("添加音频或视频文件", "Add Audio or Video Files") };
    let paths = pick_paths(title, folder).await?;
    if paths.is_empty() {
        return Ok(None);
    }
    let (view, _) = tauri::async_runtime::spawn_blocking(move || add_paths(paths, None)).await.map_err(|e| e.to_string())?;
    Ok(Some(view))
}

/// Native picker owned by the player (auto-tuck paused while it is open).
async fn pick_paths(title: String, folder: bool) -> CmdResult<Vec<PathBuf>> {
    let shared = shared()?;
    let owner = crate::win32::util::hwnd_raw(mini_player_hwnd());
    let (tx, rx) = tokio::sync::oneshot::channel();
    mini_player::set_dialog_open(true);
    shared.sta.post(Box::new(move || {
        let owner = (owner != 0).then(|| crate::win32::util::hwnd_from(owner));
        let _ = tx.send(shell_ops::pick_media(owner, &title, folder));
    }));
    let r = rx.await.map_err(|_| crate::tr!("启动线程已退出", "Launch thread exited"));
    mini_player::set_dialog_open(false);
    Ok(r??.into_iter().map(PathBuf::from).collect())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())
}

/// Scans `dirs` (depth-bounded) into the library; returns how many tracks were new.
fn scan_into_library(dirs: &[PathBuf]) -> usize {
    let files = player_state::expand_paths(dirs, player_state::LIB_DEPTH, player_state::MAX_LIB_TRACKS);
    let tracks: Vec<PlayerTrack> = files.iter().filter_map(|p| player_state::track_for(p)).collect();
    player_state::update(|s| s.upsert_library(tracks)).0
}

fn full_now() -> PlayerView {
    build_full_view(&player_state::snapshot(), None)
}

fn edit_library<R>(f: impl FnOnce(&mut PlayerState) -> R) -> (R, PlayerView) {
    let (r, s) = player_state::update(f);
    (r, build_full_view(&s, None))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryResult {
    pub state: PlayerView,
    pub added: usize,
    pub missing: usize,
}

/// `+ 添加文件夹` in the Media Library: link + scan (`None` = cancelled).
#[tauri::command]
pub async fn player_add_library_folder() -> CmdResult<Option<LibraryResult>> {
    let picked = pick_paths(crate::tr!("添加媒体文件夹", "Add a Media Folder"), true).await?;
    let Some(dir) = picked.into_iter().find(|p| p.is_dir()) else { return Ok(None) };
    let linked = player_state::update(|s| s.add_library_folder(&dir)).0;
    if linked.is_none() {
        return Err(crate::tr!("最多可添加 50 个媒体文件夹", "Up to 50 media folders can be linked"));
    }
    let added = blocking(move || scan_into_library(&[dir])).await?;
    tracing::info!("media library: folder linked, {added} new track(s)");
    let state = full_now();
    let missing = 0;
    Ok(Some(LibraryResult { state, added, missing }))
}

/// `+ 文件` in the Media Library: files go to the library only (the queue is untouched).
#[tauri::command]
pub async fn player_add_library_files() -> CmdResult<Option<LibraryResult>> {
    let picked = pick_paths(crate::tr!("添加音频或视频到媒体库", "Add Audio or Video to the Library"), false).await?;
    if picked.is_empty() {
        return Ok(None);
    }
    let added = blocking(move || {
        let tracks: Vec<PlayerTrack> = picked.iter().filter_map(|p| player_state::track_for(p)).collect();
        player_state::update(|s| s.upsert_library(tracks)).0
    })
    .await?;
    tracing::info!("media library: {added} file(s) added");
    Ok(Some(LibraryResult { state: full_now(), added, missing: 0 }))
}

/// Unlinks a folder; `remove_tracks` also forgets its tracks (files are never touched).
#[tauri::command]
pub async fn player_remove_library_folder(id: String, remove_tracks: bool) -> CmdResult<PlayerView> {
    let (n, view) = edit_library(|s| s.remove_library_folder(&id, remove_tracks));
    tracing::info!("media library: folder unlinked ({} track reference(s) removed; no files touched)", n.unwrap_or(0));
    Ok(view)
}

/// Re-scans every linked folder and re-checks every track on disk.
#[tauri::command]
pub async fn player_rescan_library() -> CmdResult<LibraryResult> {
    let dirs: Vec<PathBuf> = player_state::snapshot().library_folders.iter().map(|f| PathBuf::from(&f.path)).filter(|p| p.is_dir()).collect();
    let (added, missing) = blocking(move || {
        let added = scan_into_library(&dirs);
        let missing = player_state::update(PlayerState::refresh_missing).0;
        (added, missing)
    })
    .await?;
    tracing::info!("media library rescanned: {added} new, {missing} missing");
    Ok(LibraryResult { state: full_now(), added, missing })
}

#[tauri::command]
pub async fn player_remove_library_track(id: String) -> CmdResult<PlayerView> {
    Ok(edit_library(|s| s.remove_library_track(&id)).1)
}

#[tauri::command]
pub async fn player_reveal_track(id: String) -> CmdResult<()> {
    let s = player_state::snapshot();
    let path = s.find_library(&id).or_else(|| s.find(&id)).and_then(|t| t.source.local_path().map(str::to_string)).ok_or_else(|| crate::tr!("找不到该曲目", "Track not found"))?;
    if !std::path::Path::new(&path).exists() {
        return Err(crate::tr!("文件已不存在", "File not found"));
    }
    shell_ops::reveal_in_explorer(&path);
    Ok(())
}

#[tauri::command]
pub async fn player_toggle_favorite(id: String) -> CmdResult<PlayerView> {
    Ok(edit_library(|s| s.toggle_favorite(&id)).1)
}

#[tauri::command]
pub async fn player_create_playlist(name: String) -> CmdResult<PlayerView> {
    let seed = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let (id, view) = edit_library(|s| s.create_playlist(&name, seed));
    id.ok_or_else(|| crate::tr!("无法创建播放列表（名称为空或已达 100 个）", "Can't create the playlist (empty name or 100 reached)"))?;
    Ok(view)
}

#[tauri::command]
pub async fn player_rename_playlist(id: String, name: String) -> CmdResult<PlayerView> {
    Ok(edit_library(|s| s.rename_playlist(&id, &name)).1)
}

#[tauri::command]
pub async fn player_delete_playlist(id: String) -> CmdResult<PlayerView> {
    Ok(edit_library(|s| s.delete_playlist(&id)).1)
}

#[tauri::command]
pub async fn player_add_to_playlist(playlist_id: String, track_ids: Vec<String>) -> CmdResult<PlayerView> {
    Ok(edit_library(|s| s.add_to_playlist(&playlist_id, &track_ids)).1)
}

#[tauri::command]
pub async fn player_remove_from_playlist(playlist_id: String, track_id: String) -> CmdResult<PlayerView> {
    Ok(edit_library(|s| s.remove_from_playlist(&playlist_id, &track_id)).1)
}

/// Registers queue tracks for streaming (`/media/{id}`); a gone file turns missing.
fn register_queue(s: &mut PlayerState) {
    let reg = media_registry::registry();
    for t in &mut s.tracks {
        t.missing = t.source.local_path().and_then(|p| reg.register(p)).is_none();
    }
}

/// Plays a library view (`全部媒体`, a playlist, …): it becomes the queue.
#[tauri::command]
pub async fn player_play_collection(track_ids: Vec<String>, start_id: Option<String>) -> CmdResult<PlayerView> {
    let (start, s) = blocking(move || {
        player_state::update(|s| {
            let start = s.play_collection(&track_ids, start_id.as_deref());
            // v3.4: the started track is the one the library highlights next time.
            if let Some(id) = start_id.as_deref() {
                s.last_library_track_id = Some(id.to_string());
            }
            register_queue(s);
            start.filter(|id| s.find(id).is_some_and(|t| !t.missing))
        })
    })
    .await?;
    tracing::info!("media library: playing a collection of {} track(s)", s.tracks.len());
    Ok(build_full_view(&s, start))
}

/// `+ 队列`: append without interrupting playback.
#[tauri::command]
pub async fn player_enqueue_tracks(track_ids: Vec<String>) -> CmdResult<PlayerView> {
    let (_, s) = blocking(move || {
        player_state::update(|s| {
            let n = s.enqueue(&track_ids);
            register_queue(s);
            n
        })
    })
    .await?;
    Ok(build_full_view(&s, None))
}

fn mini_player_hwnd() -> windows::Win32::Foundation::HWND {
    state::get()
        .and_then(|s| {
            use tauri::Manager;
            s.app.get_webview_window(mini_player::PLAYER_LABEL)
        })
        .and_then(|w| w.hwnd().ok())
        .map(|h| windows::Win32::Foundation::HWND(h.0))
        .unwrap_or_default()
}

/// Native multi-select file picker (localized title); `None` = cancelled.
#[tauri::command]
pub async fn player_pick_media_files() -> CmdResult<Option<PlayerView>> {
    pick(false).await
}

#[tauri::command]
pub async fn player_pick_media_folder() -> CmdResult<Option<PlayerView>> {
    pick(true).await
}

#[tauri::command]
pub async fn player_remove_track(id: String) -> CmdResult<PlayerView> {
    let (_, s) = player_state::update(|s| s.remove(&id));
    Ok(build_view(&s, None))
}

#[tauri::command]
pub async fn player_clear_queue() -> CmdResult<PlayerView> {
    let (_, s) = player_state::update(PlayerState::clear);
    tracing::info!("mini-player: queue cleared (no files touched)");
    Ok(build_view(&s, None))
}

#[tauri::command]
pub async fn player_reorder_tracks(ids: Vec<String>) -> CmdResult<PlayerView> {
    let (_, s) = player_state::update(|s| s.reorder(&ids));
    Ok(build_view(&s, None))
}

#[tauri::command]
pub async fn player_toggle_visibility() -> CmdResult<()> {
    mini_player::toggle_visibility();
    Ok(())
}

/// Header move / border resize in Peeked and Pinned: `phase` = `begin` |
/// `move` | `end`, `kind` = `move` | `n` `s` `e` `w` `ne` `nw` `se` `sw`.
#[tauri::command]
pub async fn player_drag(phase: String, kind: String) -> CmdResult<()> {
    mini_player::drag(&phase, &kind);
    Ok(())
}

/// Media Library page opened / closed (temporarily grows a small card).
#[tauri::command]
pub async fn player_set_library_open(open: bool) -> CmdResult<ModeView> {
    mini_player::set_library_open(open);
    Ok(mini_player::mode_view())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_patch_semantics() {
        let mut c = PlayerConfig { custom_width: Some(500), custom_height: Some(300), ..Default::default() };
        let p: PlayerConfigPatch = serde_json::from_str(r#"{"edge":"Left","edgeOffsetPct":140}"#).unwrap();
        p.apply(&mut c);
        assert_eq!(c.edge, DrawerEdge::Left);
        assert_eq!(c.edge_offset_pct, 100.0, "clamped");
        assert_eq!(c.custom_width, Some(500), "untouched");
        // A preset clears the corner-resized size.
        let p: PlayerConfigPatch = serde_json::from_str(r#"{"sizePreset":"compact"}"#).unwrap();
        p.apply(&mut c);
        assert_eq!(c.size_preset, PlayerSizePreset::Compact);
        assert_eq!((c.custom_width, c.custom_height), (None, None));
        assert_eq!(c.card_width(), 280);
        let p: PlayerConfigPatch = serde_json::from_str(r#"{"customWidth":420,"customHeight":10}"#).unwrap();
        p.apply(&mut c);
        assert_eq!((c.custom_width, c.custom_height), (Some(420), Some(crate::drawer_config::PLAYER_MIN_H)));
        let p: PlayerConfigPatch = serde_json::from_str(r#"{"customWidth":null}"#).unwrap();
        assert_eq!(p.custom_width, Some(None));
        p.apply(&mut c);
        assert_eq!(c.custom_width, None, "null resets");
        assert_eq!(c.custom_height, Some(crate::drawer_config::PLAYER_MIN_H));
        let p: PlayerConfigPatch = serde_json::from_str(r#"{"enabled":false,"hotkeysEnabled":false,"resumePosition":false,"dockWithDrawer":false}"#).unwrap();
        p.apply(&mut c);
        assert!(!c.enabled && !c.hotkeys_enabled && !c.resume_position, "a stale dockWithDrawer key is ignored");
        assert!(c.show_in_context_menu, "untouched by an unrelated patch");
        let p: PlayerConfigPatch = serde_json::from_str(r#"{"showInContextMenu":false}"#).unwrap();
        p.apply(&mut c);
        assert!(!c.show_in_context_menu);
    }

    #[test]
    fn track_views_never_expose_paths() {
        let t = PlayerTrack {
            id: "0123456789abcdef".into(),
            source: player_state::TrackSource::LocalFile { path: r"C:\Users\me\Music\Song.FLAC".into() },
            title: "Song".into(),
            media_kind: MediaKind::Audio,
            duration_sec: Some(61.0),
            thumb_key: None,
            missing: false,
        };
        let v = track_view(&t, None);
        assert_eq!(v.url.as_deref(), Some("http://fluent-asset.localhost/media/0123456789abcdef"));
        assert_eq!(v.ext, "flac");
        let json = serde_json::to_string(&v).unwrap();
        assert!(!json.contains("Users") && !json.contains("\"path\""), "queue rows carry no path: {json}");
        let gone = track_view(&PlayerTrack { missing: true, ..t }, None);
        assert_eq!(gone.url, None);
    }
}
