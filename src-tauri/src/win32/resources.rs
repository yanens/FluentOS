//! Resource Drawer: pinned folders / files (references only — unpinning never
//! touches the disk). Resolves the persisted [`PinnedResource`]s into view
//! models for `DrawerState`, renders 96 px shell thumbnails for files on the
//! context STA into the `/thumb/{hash}` RAM LRU and batches them to the drawer
//! as `drawer-thumbs` (`{ id: url }`), and runs the per-resource actions.

use crate::drawer_config::{PinnedResource, ResourceKind};
use crate::state::lock;
use crate::win32::{explorer_ctx, shell_ops};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

/// One pinned folder / file as the drawer renders it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResourceEntry {
    pub id: String,
    pub path: String,
    pub name: String,
    pub parent_name: String,
    pub is_dir: bool,
    /// Lowercase extension without the dot (files only).
    pub ext: String,
    pub size: u64,
    pub modified_ms: u64,
    pub exists: bool,
    /// `http://fluent-asset.localhost/thumb/{hash}` once rendered.
    pub thumb: Option<String>,
}

/// Shape of a path for the drop router.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropClass {
    App,
    Folder,
    File,
}

/// `.lnk` / `.exe` → app category; folder → 常用文件夹; anything else → 常用文件.
pub fn classify_drop(path: &Path, is_dir: bool) -> DropClass {
    if is_dir {
        return DropClass::Folder;
    }
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("lnk" | "exe") => DropClass::App,
        _ => DropClass::File,
    }
}

fn thumb_url(key: &str) -> String {
    format!("http://fluent-asset.localhost/thumb/{key}")
}

/// Pure view model (metadata injected for tests).
pub fn entry_from(r: &PinnedResource, kind: ResourceKind, meta: Option<(bool, u64, u64)>) -> ResourceEntry {
    let p = Path::new(&r.path);
    let file_name = p.file_name().map(|n| n.to_string_lossy().into_owned());
    // Drive roots have no file name: show `C:\`.
    let name = r.label.clone().filter(|l| !l.trim().is_empty()).or(file_name).unwrap_or_else(|| r.path.clone());
    let parent_name = p.parent().and_then(|q| q.file_name().map(|n| n.to_string_lossy().into_owned()).or_else(|| Some(q.to_string_lossy().into_owned()))).unwrap_or_default();
    let (exists, is_dir, size, modified_ms) = match meta {
        Some((dir, size, m)) => (true, dir, size, m),
        None => (false, kind == ResourceKind::Folder, 0, 0),
    };
    let ext = if is_dir { String::new() } else { p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() };
    ResourceEntry { id: r.id.clone(), path: r.path.clone(), name, parent_name, is_dir, ext, size, modified_ms, exists, thumb: None }
}

fn stat(path: &str) -> Option<(bool, u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let modified = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
    Some((m.is_dir(), if m.is_dir() { 0 } else { m.len() }, modified))
}

/// Ids whose thumbnail is being rendered (never queued twice).
static IN_FLIGHT: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Resolves pins (cheap `stat`s) and queues missing file thumbnails; `emit`
/// receives `{ id: url }` batches from the context STA.
pub fn resolve(kind: ResourceKind, pins: &[PinnedResource], emit: impl Fn(HashMap<String, String>) + Send + 'static) -> Vec<ResourceEntry> {
    let cache = crate::asset_cache::thumb();
    let mut todo = Vec::new();
    let entries: Vec<ResourceEntry> = pins
        .iter()
        .map(|r| {
            let mut e = entry_from(r, kind, stat(&r.path));
            if e.exists && !e.is_dir {
                let key = crate::asset_cache::thumb_key(&e.path, e.modified_ms, e.size);
                if cache.contains(&key) {
                    e.thumb = Some(thumb_url(&key));
                } else {
                    todo.push((e.id.clone(), e.path.clone(), key));
                }
            }
            e
        })
        .collect();
    let todo: Vec<_> = {
        let mut g = lock(&IN_FLIGHT);
        let set = g.get_or_insert_with(HashSet::new);
        todo.into_iter().filter(|(id, _, key)| set.insert(format!("{id}|{key}"))).collect()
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
            if let Some(set) = lock(&IN_FLIGHT).as_mut() {
                for (id, _, key) in &todo {
                    set.remove(&format!("{id}|{key}"));
                }
            }
            tracing::debug!("resource drawer: {}/{} thumbnail(s) rendered", batch.len(), todo.len());
            if !batch.is_empty() {
                emit(batch);
            }
        });
    }
    entries
}

/// Opens a folder in Explorer / a file with its default app (context STA).
pub fn open(path: String) {
    explorer_ctx::post(move || {
        if !shell_ops::shell_open(&path, None, None, false) {
            tracing::warn!("resource drawer: could not open {path}");
        }
    });
}

pub fn reveal(path: String) {
    explorer_ctx::post(move || {
        shell_ops::reveal_in_explorer(&path);
    });
}

/// Windows Terminal in `folder` (fallback: PowerShell).
pub fn open_terminal(folder: String) {
    explorer_ctx::post(move || {
        if !shell_ops::shell_open("wt.exe", Some(&format!("-d \"{folder}\"")), Some(&folder), false) {
            shell_ops::shell_open("powershell.exe", Some("-NoExit"), Some(&folder), false);
        }
    });
}

pub fn open_vscode(exe: String, target: String) {
    explorer_ctx::post(move || {
        shell_ops::shell_open(&exe, Some(&format!("\"{target}\"")), None, false);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_classification() {
        assert_eq!(classify_drop(Path::new(r"C:\x\Code.lnk"), false), DropClass::App);
        assert_eq!(classify_drop(Path::new(r"C:\x\tool.EXE"), false), DropClass::App);
        assert_eq!(classify_drop(Path::new(r"C:\x\Projects"), true), DropClass::Folder);
        assert_eq!(classify_drop(Path::new(r"C:\x\folder.exe"), true), DropClass::Folder, "directories win over names");
        assert_eq!(classify_drop(Path::new(r"C:\x\report.pdf"), false), DropClass::File);
        assert_eq!(classify_drop(Path::new(r"C:\x\shot.png"), false), DropClass::File);
        assert_eq!(classify_drop(Path::new(r"C:\x\README"), false), DropClass::File);
    }

    #[test]
    fn view_model() {
        let r = PinnedResource { id: "file-1".into(), path: r"C:\Docs\Plan.PDF".into(), label: None };
        let e = entry_from(&r, ResourceKind::File, Some((false, 2048, 7)));
        assert_eq!((e.name.as_str(), e.parent_name.as_str(), e.ext.as_str(), e.size, e.exists, e.is_dir), ("Plan.PDF", "Docs", "pdf", 2048, true, false));
        let gone = entry_from(&r, ResourceKind::File, None);
        assert!(!gone.exists && gone.thumb.is_none());
        let root = PinnedResource { id: "dir-1".into(), path: r"D:\".into(), label: None };
        let e = entry_from(&root, ResourceKind::Folder, None);
        assert_eq!(e.name, r"D:\");
        assert!(e.is_dir && e.ext.is_empty());
        let labelled = PinnedResource { id: "dir-2".into(), path: r"C:\Users\u\Desktop".into(), label: Some("桌面".into()) };
        assert_eq!(entry_from(&labelled, ResourceKind::Folder, Some((true, 0, 0))).name, "桌面");
    }
}
