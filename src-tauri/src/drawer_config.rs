//! `%LOCALAPPDATA%\FluentOS\drawer_config.json` — the drawer's persisted state
//! (edge, triggers, pinned apps, categories, user-added apps) plus the
//! context-menu settings schema used by v2-Step 2.
//!
//! Saves are atomic: write `drawer_config.json.tmp`, copy the current file to
//! `drawer_config.json.bak`, then rename the temp file over the original. A
//! corrupt or missing config falls back to the `.bak`, then to defaults.

use crate::i18n::LanguageSetting;
use crate::win32::app_catalog::CatalogApp;
use crate::win32::archivers::{self, ArchiveFormat, Archiver, ArchiverKind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Virtual category id for "★ 常用" (backed by `pinned_app_ids`).
pub const PINNED_ID: &str = "pinned";
/// Virtual category id for "全部应用".
pub const ALL_ID: &str = "all";
/// Virtual category id (and sub-group scope) of the built-in 系统工具 view.
pub const SYS_TOOLS_ID: &str = "sys-tools";
/// Id prefix of user-defined system tools (built-ins are `sys-<key>`).
pub const CUSTOM_TOOL_PREFIX: &str = "sys-custom-";
pub const MAX_CUSTOM_TOOLS: usize = 200;
pub const MAX_CATEGORY_NAME: usize = 24;

/// `%LOCALAPPDATA%\FluentOS` (logs, icon cache, config).
pub fn data_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("FluentOS")
}

pub fn config_path() -> PathBuf {
    data_dir().join("drawer_config.json")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DrawerEdge {
    #[default]
    Left,
    Right,
    Top,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppCategory {
    pub id: String,
    pub name: String,
    /// Lucide icon name (`code`, `gamepad-2`, …).
    pub icon: String,
    /// Ungrouped apps of the category (shown above its sub-groups).
    #[serde(default)]
    pub app_ids: Vec<String>,
    /// Collapsible sub-groups; an app id lives in at most one place per category.
    #[serde(default)]
    pub subgroups: Vec<SubGroup>,
}

/// A collapsible sub-group inside an app category, 常用文件夹 or 常用文件.
/// Items are referenced by id only; deleting a sub-group never removes them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub item_ids: Vec<String>,
}

/// Where a sub-group lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubGroupScope {
    Category(String),
    Folders,
    Files,
    /// 系统工具 (built-in + custom tools).
    SystemTools,
}

impl SubGroupScope {
    /// `"folders"` / `"files"` / `"sys-tools"` / anything else = a user category id.
    pub fn parse(s: &str) -> Self {
        match s {
            "folders" | "res-folders" => Self::Folders,
            "files" | "res-files" => Self::Files,
            SYS_TOOLS_ID => Self::SystemTools,
            id => Self::Category(id.to_string()),
        }
    }
}

/// 全部应用 sort order (persisted).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllAppsSort {
    /// A → Z.
    #[default]
    NameAsc,
    /// Z → A.
    NameDesc,
    /// Most recently added custom / dropped apps first.
    RecentAdded,
    /// Running apps first.
    RunningFirst,
}

/// A user-defined 系统工具 entry. `target` is a file path (`.exe` / `.lnk` /
/// `.msc` / `.bat` / any file) or a shell command / URI (`eventvwr.msc`,
/// `ms-settings:network`). Reference only: deleting it never touches the disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomSystemTool {
    pub id: String,
    pub name: String,
    pub target: String,
    #[serde(default)]
    pub args: String,
    /// User search aliases.
    #[serde(default)]
    pub keywords: Vec<String>,
}

/// What `remove_app_from_all` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RemovedFromAll {
    /// A user-added app: gone from `custom_apps` for good.
    Custom,
    /// A scanned Start Menu / UWP app: hidden until ↻ refresh.
    Hidden,
}

pub const MAX_SUBGROUPS: usize = 50;

/// User-defined Smart Capsule action: runs `exe` with `args_template`
/// (`{path}` / `{dir}` substituted and quoted by `context_actions::expand_args`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomContextAction {
    pub id: String,
    pub label: String,
    pub exe: String,
    pub args_template: String,
    /// Lower-case extensions without dots; empty = every file.
    pub extensions: Vec<String>,
    /// Also offered for a folder or a folder's / the desktop's empty space.
    pub for_folders: bool,
    pub enabled: bool,
}

impl Default for CustomContextAction {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            exe: String::new(),
            args_template: "\"{path}\"".into(),
            extensions: Vec::new(),
            for_folders: false,
            enabled: true,
        }
    }
}

/// 压缩与解压: default archiver (also the Smart Extract engine) and format.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ArchiveConfig {
    pub provider: ArchiverKind,
    /// Program for `Custom` (7z.exe / NanaZipC.exe / bz.exe / WinRAR.exe / Rar.exe).
    pub custom_exe: Option<String>,
    pub format: ArchiveFormat,
}

impl ArchiveConfig {
    /// The archiver to run now (falls back to the built-in engine).
    pub fn resolve(&self) -> Archiver {
        archivers::resolve(self.provider, self.custom_exe.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ContextMenuConfig {
    /// Master switch (tray "Pause Right-Click Menu" is its inverse).
    pub enabled: bool,
    pub intercept_explorer: bool,
    pub show_image_editors: bool,
    /// Convert / Resize / Copy Image.
    pub show_image_tools: bool,
    /// Smart Extract / Compress to ZIP.
    pub show_archive_tools: bool,
    /// Open in Terminal / VS Code.
    pub show_dev_tools: bool,
    /// Reveal a finished job's output in Explorer automatically.
    pub reveal_job_output: bool,
    pub custom_actions: Vec<CustomContextAction>,
    pub archive: ArchiveConfig,
}

impl Default for ContextMenuConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            intercept_explorer: true,
            show_image_editors: true,
            show_image_tools: true,
            show_archive_tools: true,
            show_dev_tools: true,
            reveal_job_output: false,
            custom_actions: Vec::new(),
            archive: ArchiveConfig::default(),
        }
    }
}

/// A folder / file pinned in the Resource Drawer (a reference only: removing
/// it never touches the item on disk).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedResource {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResourceKind {
    Folder,
    File,
}

pub const MAX_PINNED_RESOURCES: usize = 200;

/// Same item? (case-insensitive, separators and trailing `\` normalised)
pub fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// `mini-player` card width preset (`S / M / L`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerSizePreset {
    Compact,
    #[default]
    Standard,
    Wide,
}

impl PlayerSizePreset {
    /// Card width in logical px.
    pub fn width(self) -> u32 {
        match self {
            Self::Compact => 280,
            Self::Standard => 340,
            Self::Wide => 440,
        }
    }
}

/// Custom-size bounds (logical px). Interactive resizes clamp to the monitor
/// work area; these maxima are only a sanity cap for hand-edited configs.
pub const PLAYER_MIN_W: u32 = 240;
pub const PLAYER_MAX_W: u32 = 3840;
pub const PLAYER_MIN_H: u32 = 128;
pub const PLAYER_MAX_H: u32 = 2160;

/// v3.1 `mini-player` settings (`drawer_config.json` → `player`). Queue and
/// playback position live in `player_state.json` instead, so frequent saves
/// never touch this file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerConfig {
    pub enabled: bool,
    /// Docking edge (default Right: opposite the drawer's default Left).
    pub edge: DrawerEdge,
    /// Position along the edge, `0.0..=100.0` (50 = centred).
    pub edge_offset_pct: f32,
    pub size_preset: PlayerSizePreset,
    pub custom_width: Option<u32>,
    pub custom_height: Option<u32>,
    pub hotkeys_enabled: bool,
    /// Restore the queue + position on startup (always paused).
    pub resume_position: bool,
    /// v3.1-Polish 2: a free-floating window (dragged off the edge) instead of
    /// the magnetic edge-docked card.
    pub floating: bool,
    /// Physical screen top-left while floating (clamped onto a live monitor).
    pub float_x: Option<i32>,
    pub float_y: Option<i32>,
    /// Floating window stays above other windows (the pin button while floating).
    pub float_always_on_top: bool,
    /// Smart Capsule offers "Play in Mini Player" for media files.
    pub show_in_context_menu: bool,
}

// `edge_offset_pct` is clamped and NaN-free after `sanitize`, so equality is total.
impl Eq for PlayerConfig {}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            edge: DrawerEdge::Right,
            edge_offset_pct: 50.0,
            size_preset: PlayerSizePreset::Standard,
            custom_width: None,
            custom_height: None,
            hotkeys_enabled: true,
            resume_position: true,
            floating: false,
            float_x: None,
            float_y: None,
            float_always_on_top: true,
            show_in_context_menu: true,
        }
    }
}

/// Clamps an edge offset into `0..=100` (NaN → centred).
pub fn clamp_offset_pct(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 100.0)
    } else {
        50.0
    }
}

impl PlayerConfig {
    pub fn sanitize(&mut self) {
        self.edge_offset_pct = clamp_offset_pct(self.edge_offset_pct);
        self.custom_width = self.custom_width.map(|w| w.clamp(PLAYER_MIN_W, PLAYER_MAX_W));
        self.custom_height = self.custom_height.map(|h| h.clamp(PLAYER_MIN_H, PLAYER_MAX_H));
    }

    /// Card width (logical): the corner-resized width, else the preset.
    pub fn card_width(&self) -> u32 {
        self.custom_width.unwrap_or_else(|| self.size_preset.width())
    }
}

/// v3.2: where `FluentOSTaskbarBar` sits on the native taskbar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarAnchor {
    /// From the taskbar's left end (the free space of a centred Win11 taskbar).
    #[default]
    Left,
    /// Right before the system tray (`TrayNotifyWnd`).
    Right,
}

pub const TASKBAR_BAR_MAX_OFFSET: i32 = 2400;
/// v4-Step 2: the most a user may widen the gap before the native tray.
pub const TASKBAR_TRAY_MARGIN_MAX: i32 = 160;
/// v4-Step 2: how many drawer favourites seed the taskbar's pinned apps.
pub const TASKBAR_PIN_SEED: usize = 6;

/// v4-Step 2: what `FluentOSTaskbarBar` draws on the native taskbar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarMode {
    /// The v3.2 compact bar ([❖] + [♫] / player pill) beside the native buttons.
    Companion,
    /// A full surface from the taskbar's left edge to just before the native
    /// tray: player island (left) + drawer / running & pinned apps (centre).
    #[default]
    FullReplace,
}

/// v3.2 taskbar companion bar (`drawer_config.json` → `taskbarBar`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskbarBarConfig {
    pub enabled: bool,
    pub anchor: TaskbarAnchor,
    /// Logical px from the anchor (`0..=2400`).
    pub offset_px: i32,
    /// v4-Step 2 (absent in older configs → `FullReplace`).
    #[serde(default)]
    pub mode: TaskbarMode,
    /// v4-Step 2: extra logical px kept free left of the native tray (`0..=160`).
    #[serde(default)]
    pub tray_margin_px: i32,
    /// v4.1: `FluentOSClockOverlay` over the native clock + the calendar flyout
    /// (absent in v4.0 configs → on).
    #[serde(default = "default_true")]
    pub custom_clock: bool,
    /// v4.1: the clock overlay shows seconds (1 s timer instead of 1 min).
    #[serde(default)]
    pub clock_show_seconds: bool,
}

impl Default for TaskbarBarConfig {
    fn default() -> Self {
        Self { enabled: true, anchor: TaskbarAnchor::Left, offset_px: 12, mode: TaskbarMode::FullReplace, tray_margin_px: 0, custom_clock: true, clock_show_seconds: false }
    }
}

impl TaskbarBarConfig {
    pub fn sanitize(&mut self) {
        self.offset_px = self.offset_px.clamp(0, TASKBAR_BAR_MAX_OFFSET);
        self.tray_margin_px = self.tray_margin_px.clamp(0, TASKBAR_TRAY_MARGIN_MAX);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DrawerConfig {
    pub version: u32,
    pub edge: DrawerEdge,
    pub edge_trigger_enabled: bool,
    /// Alt+Space (fallback Ctrl+Alt+Space when Alt+Space is taken).
    pub hotkey_enabled: bool,
    pub pinned_app_ids: Vec<String>,
    pub categories: Vec<AppCategory>,
    pub custom_apps: Vec<CatalogApp>,
    pub context_menu: ContextMenuConfig,
    /// `auto` (Windows display language) / `zh-CN` / `en-US`.
    pub language: LanguageSetting,
    pub pinned_folders: Vec<PinnedResource>,
    pub pinned_files: Vec<PinnedResource>,
    /// Default folders (Desktop / Downloads / Documents) were offered once.
    pub resources_seeded: bool,
    /// Sub-groups of 常用文件夹 / 常用文件 (ids not listed here are ungrouped).
    pub folder_groups: Vec<SubGroup>,
    pub file_groups: Vec<SubGroup>,
    /// 全部应用 order.
    pub all_apps_sort: AllAppsSort,
    /// Scanned apps the user removed from 全部应用 (restored by ↻ refresh).
    pub hidden_app_ids: Vec<String>,
    /// User-defined 系统工具 entries.
    pub custom_system_tools: Vec<CustomSystemTool>,
    /// Sub-groups of 系统工具 (built-in `sys-*` and custom `sys-custom-*` ids).
    pub system_tool_groups: Vec<SubGroup>,
    /// v3.1 `mini-player`.
    pub player: PlayerConfig,
    /// v3.2 taskbar launcher + playback bar (absent in older configs → defaults).
    #[serde(default)]
    pub taskbar_bar: TaskbarBarConfig,
    /// v3.3: the drawer's last top-level category (re-opened next time;
    /// `pinned` = ★ 常用 / Favorites on first run).
    #[serde(default = "default_last_category")]
    pub last_category: String,
    /// Legacy (v4-Step 1 Left-Win drawer). v4.2-Step 2 Route A leaves the Win
    /// keys native and ignores it; kept so older files round-trip unchanged.
    #[serde(default = "default_true")]
    pub win_key_drawer: bool,
    /// v4-Step 1: keep the native desktop icons hidden (re-applied at start-up).
    #[serde(default)]
    pub hide_desktop_icons: bool,
    /// v4-Step 1b: boot (Unix s) in which FluentOS last changed the Left Win
    /// Scancode Map — the change is pending until Windows restarts. v4.2-Step 2:
    /// only the legacy restore (`set_scancode_map_enabled(false)`) writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scancode_map_changed_boot: Option<u64>,
    /// v4-Step 2: apps pinned to the full taskbar surface, in order.
    #[serde(default)]
    pub taskbar_pinned_app_ids: Vec<String>,
    /// v4-Step 2: the taskbar pins were seeded from the favourites once.
    #[serde(default)]
    pub taskbar_pinned_seeded: bool,
    /// v4.1-Polish 1: built-in holiday regions shown in the calendar
    /// (canonical order, `[]` = none). Absent in v4.1 files → `["CN"]`.
    #[serde(default = "default_holiday_regions")]
    pub calendar_holiday_regions: Vec<String>,
    /// v4.2-Step 1: double-click blank space in File Explorer → up one level
    /// (absent in v4.1 files → on).
    #[serde(default = "default_true")]
    pub explorer_double_click_up: bool,
    /// v4.2-Step 2: double-tap Left Ctrl toggles the drawer (observe only).
    #[serde(default = "default_true")]
    pub double_tap_ctrl_drawer: bool,
    /// v4.2-Step 2: Space in File Explorer / on the desktop opens QuickLook.
    #[serde(default = "default_true")]
    pub quick_look_enabled: bool,
}

/// v4.1-Polish 1: built-in calendar holiday regions, in canonical order.
pub const SUPPORTED_HOLIDAY_REGIONS: [&str; 2] = ["CN", "JP"];

pub fn default_holiday_regions() -> Vec<String> {
    vec!["CN".to_string()]
}

/// Uppercases, drops unknown codes and duplicates, returns canonical order.
pub fn sanitize_holiday_regions<S: AsRef<str>>(regions: &[S]) -> Vec<String> {
    let wanted: Vec<String> = regions.iter().map(|r| r.as_ref().trim().to_ascii_uppercase()).collect();
    SUPPORTED_HOLIDAY_REGIONS.iter().filter(|c| wanted.iter().any(|w| w == *c)).map(|c| c.to_string()).collect()
}

/// v3.3 entry mode (one Settings control): screen-edge strips, the taskbar
/// bar, or both. Stored as the two flags it maps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryMode {
    Edge,
    Taskbar,
    Both,
}

impl EntryMode {
    /// `(false, false)` → `Edge`: never every entry off.
    pub fn from_flags(edge_trigger_enabled: bool, taskbar_enabled: bool) -> Self {
        match (edge_trigger_enabled, taskbar_enabled) {
            (true, true) => Self::Both,
            (false, true) => Self::Taskbar,
            _ => Self::Edge,
        }
    }

    pub fn apply_to(self, cfg: &mut DrawerConfig) {
        cfg.edge_trigger_enabled = self != Self::Taskbar;
        cfg.taskbar_bar.enabled = self != Self::Edge;
    }
}

fn default_true() -> bool {
    true
}

pub fn default_last_category() -> String {
    PINNED_ID.to_string()
}

pub const MAX_CATEGORY_ID_LEN: usize = 64;

fn starter(id: &str, name: &str, icon: &str) -> AppCategory {
    AppCategory { id: id.into(), name: name.into(), icon: icon.into(), app_ids: Vec::new(), subgroups: Vec::new() }
}

impl Default for DrawerConfig {
    fn default() -> Self {
        Self {
            version: 1,
            edge: DrawerEdge::Left,
            edge_trigger_enabled: true,
            hotkey_enabled: true,
            pinned_app_ids: Vec::new(),
            categories: vec![
                starter("dev", "开发", "code"),
                starter("games", "游戏", "gamepad-2"),
                starter("media", "设计影音", "palette"),
                starter("social", "社交办公", "message-circle"),
                starter("tools", "工具", "wrench"),
            ],
            custom_apps: Vec::new(),
            context_menu: ContextMenuConfig::default(),
            language: LanguageSetting::Auto,
            pinned_folders: Vec::new(),
            pinned_files: Vec::new(),
            resources_seeded: false,
            folder_groups: Vec::new(),
            file_groups: Vec::new(),
            all_apps_sort: AllAppsSort::NameAsc,
            hidden_app_ids: Vec::new(),
            custom_system_tools: Vec::new(),
            system_tool_groups: Vec::new(),
            player: PlayerConfig::default(),
            taskbar_bar: TaskbarBarConfig::default(),
            last_category: default_last_category(),
            win_key_drawer: true,
            hide_desktop_icons: false,
            scancode_map_changed_boot: None,
            taskbar_pinned_app_ids: Vec::new(),
            taskbar_pinned_seeded: false,
            calendar_holiday_regions: default_holiday_regions(),
            explorer_double_click_up: true,
            double_tap_ctrl_drawer: true,
            quick_look_enabled: true,
        }
    }
}

fn bak_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".bak");
    PathBuf::from(s)
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".tmp");
    PathBuf::from(s)
}

fn parse(path: &Path) -> Result<DrawerConfig, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str::<DrawerConfig>(&text).map_err(|e| e.to_string())
}

/// Which file a config was loaded from (for the startup log).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadedFrom {
    Primary,
    Backup,
    Defaults,
}

impl DrawerConfig {
    /// Primary → `.bak` → defaults. Never fails; a broken primary is left on
    /// disk until the next successful save replaces it.
    pub fn load(path: &Path) -> (Self, LoadedFrom) {
        match parse(path) {
            Ok(c) => return (c.sanitized(), LoadedFrom::Primary),
            Err(e) if path.exists() => tracing::warn!("{} unreadable ({e}); trying the backup", path.display()),
            Err(_) => {}
        }
        match parse(&bak_path(path)) {
            Ok(c) => {
                tracing::warn!("drawer config recovered from {}", bak_path(path).display());
                (c.sanitized(), LoadedFrom::Backup)
            }
            Err(_) => (Self::default(), LoadedFrom::Defaults),
        }
    }

    /// Atomic save: temp file → back up the current file → rename over it.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = tmp_path(path);
        std::fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        if parse(path).is_ok() {
            // Only a *valid* current file becomes the backup (never back up corruption).
            std::fs::copy(path, bak_path(path)).map_err(|e| format!("backup: {e}"))?;
        }
        std::fs::rename(&tmp, path).map_err(|e| format!("replace {}: {e}", path.display()))
    }

    /// Repairs invariants after loading: unique category ids, no duplicate app ids.
    fn sanitized(mut self) -> Self {
        dedup(&mut self.pinned_app_ids);
        let mut seen = std::collections::HashSet::new();
        self.categories.retain(|c| !c.id.is_empty() && c.id != PINNED_ID && c.id != ALL_ID && seen.insert(c.id.clone()));
        for c in &mut self.categories {
            dedup(&mut c.app_ids);
            // Grouped membership wins; an id lives in one place per category.
            let grouped = sanitize_groups(&mut c.subgroups, None);
            c.app_ids.retain(|a| !grouped.contains(a));
        }
        let mut seen = std::collections::HashSet::new();
        self.custom_apps.retain(|a| seen.insert(a.id.clone()));
        let mut seen = std::collections::HashSet::new();
        self.context_menu.custom_actions.retain(|a| !a.id.is_empty() && seen.insert(a.id.clone()));
        for list in [&mut self.pinned_folders, &mut self.pinned_files] {
            let mut ids = std::collections::HashSet::new();
            let mut kept: Vec<PinnedResource> = Vec::new();
            for r in list.drain(..) {
                if !r.id.is_empty() && !r.path.trim().is_empty() && ids.insert(r.id.clone()) && !kept.iter().any(|k| same_path(&k.path, &r.path)) {
                    kept.push(r);
                }
            }
            *list = kept;
        }
        self.prune_resource_groups();
        dedup(&mut self.hidden_app_ids);
        self.hidden_app_ids.retain(|id| !id.is_empty() && !is_system_tool_id(id));
        let mut seen = std::collections::HashSet::new();
        self.custom_system_tools.retain(|t| t.id.starts_with(CUSTOM_TOOL_PREFIX) && !t.target.trim().is_empty() && seen.insert(t.id.clone()));
        self.prune_tool_groups();
        self.player.sanitize();
        self.taskbar_bar.sanitize();
        self.taskbar_pinned_app_ids.retain(|id| !id.is_empty());
        dedup(&mut self.taskbar_pinned_app_ids);
        self.calendar_holiday_regions = sanitize_holiday_regions(&self.calendar_holiday_regions);
        if self.last_category.trim().is_empty() || self.last_category.len() > MAX_CATEGORY_ID_LEN {
            self.last_category = default_last_category();
        }
        self
    }

    /// 系统工具 sub-groups list built-in ids and existing custom tools only.
    fn prune_tool_groups(&mut self) {
        let custom: std::collections::HashSet<&str> = self.custom_system_tools.iter().map(|t| t.id.as_str()).collect();
        for g in &mut self.system_tool_groups {
            g.item_ids.retain(|x| is_builtin_tool_id(x) || custom.contains(x.as_str()));
        }
        sanitize_groups(&mut self.system_tool_groups, None);
    }

    /// Drops sub-group references to unpinned resources (and duplicates).
    fn prune_resource_groups(&mut self) {
        let folders: std::collections::HashSet<String> = self.pinned_folders.iter().map(|r| r.id.clone()).collect();
        let files: std::collections::HashSet<String> = self.pinned_files.iter().map(|r| r.id.clone()).collect();
        sanitize_groups(&mut self.folder_groups, Some(&folders));
        sanitize_groups(&mut self.file_groups, Some(&files));
    }

    // ───────────────────────── pinned ─────────────────────────

    pub fn set_pinned(&mut self, app_id: &str, pinned: bool) {
        let at = self.pinned_app_ids.iter().position(|a| a == app_id);
        match (pinned, at) {
            (true, None) => self.pinned_app_ids.push(app_id.to_string()),
            (false, Some(i)) => {
                self.pinned_app_ids.remove(i);
            }
            _ => {}
        }
    }

    /// v4-Step 2: first start with the full taskbar — the first favourites
    /// become its pinned apps (once). Returns whether anything changed.
    pub fn seed_taskbar_pins(&mut self) -> bool {
        if self.taskbar_pinned_seeded {
            return false;
        }
        self.taskbar_pinned_app_ids = self.pinned_app_ids.iter().filter(|id| !id.is_empty()).take(TASKBAR_PIN_SEED).cloned().collect();
        dedup(&mut self.taskbar_pinned_app_ids);
        self.taskbar_pinned_seeded = true;
        true
    }

    /// v4-Step 2: pins / unpins an app on the taskbar surface (appended last).
    pub fn set_taskbar_pinned(&mut self, app_id: &str, pinned: bool) -> bool {
        let at = self.taskbar_pinned_app_ids.iter().position(|a| a == app_id);
        match (pinned, at) {
            (true, None) if !app_id.is_empty() => {
                self.taskbar_pinned_app_ids.push(app_id.to_string());
                true
            }
            (false, Some(i)) => {
                self.taskbar_pinned_app_ids.remove(i);
                true
            }
            _ => false,
        }
    }

    /// v4-Step 2: drag-reorder of the taskbar pins.
    pub fn reorder_taskbar_pinned(&mut self, from: usize, to: usize) -> Result<bool, String> {
        if from >= self.taskbar_pinned_app_ids.len() {
            return Err(crate::tr!("该应用未固定到任务栏", "That app isn't pinned to the taskbar"));
        }
        Ok(reorder(&mut self.taskbar_pinned_app_ids, from, to))
    }

    // ───────────────────────── categories ─────────────────────────

    fn next_category_id(&self) -> String {
        (1..).map(|n| format!("cat-{n}")).find(|id| !self.categories.iter().any(|c| &c.id == id)).unwrap_or_default()
    }

    pub fn category_mut(&mut self, id: &str) -> Result<&mut AppCategory, String> {
        self.categories.iter_mut().find(|c| c.id == id).ok_or_else(|| format!("unknown category {id}"))
    }

    /// Creates a category and returns its id.
    pub fn add_category(&mut self, name: &str, icon: &str) -> Result<String, String> {
        let name = clean_name(name)?;
        let id = self.next_category_id();
        self.categories.push(AppCategory { id: id.clone(), name, icon: clean_icon(icon), app_ids: Vec::new(), subgroups: Vec::new() });
        Ok(id)
    }

    pub fn update_category(&mut self, id: &str, name: Option<&str>, icon: Option<&str>) -> Result<(), String> {
        let name = name.map(clean_name).transpose()?;
        let c = self.category_mut(id)?;
        if let Some(n) = name {
            c.name = n;
        }
        if let Some(i) = icon {
            c.icon = clean_icon(i);
        }
        Ok(())
    }

    /// Removes the category only — apps on disk and other categories are untouched.
    pub fn delete_category(&mut self, id: &str) -> Result<(), String> {
        let before = self.categories.len();
        self.categories.retain(|c| c.id != id);
        if self.categories.len() == before {
            return Err(format!("unknown category {id}"));
        }
        Ok(())
    }

    pub fn reorder_categories(&mut self, from: usize, to: usize) -> bool {
        reorder(&mut self.categories, from, to)
    }

    /// Adds apps (skipping ones already in the category); `PINNED_ID` pins
    /// them. With `subgroup_id` they land in that sub-group — apps already in
    /// the category move there. Returns how many apps changed place.
    pub fn add_apps(&mut self, category_id: &str, app_ids: &[String], subgroup_id: Option<&str>) -> Result<usize, String> {
        if let Some(sg) = subgroup_id.filter(|s| !s.is_empty()) {
            let cat = self.category_mut(category_id)?;
            if !cat.subgroups.iter().any(|g| g.id == sg) {
                return Err(unknown_group());
            }
            let mut moved = 0;
            for a in app_ids {
                if cat.subgroups.iter().any(|g| g.id == sg && g.item_ids.contains(a)) {
                    continue;
                }
                cat.app_ids.retain(|x| x != a);
                for g in &mut cat.subgroups {
                    g.item_ids.retain(|x| x != a);
                }
                if let Some(g) = cat.subgroups.iter_mut().find(|g| g.id == sg) {
                    g.item_ids.push(a.clone());
                }
                moved += 1;
            }
            return Ok(moved);
        }
        if category_id == PINNED_ID {
            let list = &mut self.pinned_app_ids;
            let before = list.len();
            for a in app_ids {
                if !list.contains(a) {
                    list.push(a.clone());
                }
            }
            return Ok(list.len() - before);
        }
        let cat = self.category_mut(category_id)?;
        let before = cat.app_ids.len();
        for a in app_ids {
            if !cat.contains_app(a) {
                cat.app_ids.push(a.clone());
            }
        }
        Ok(cat.app_ids.len() - before)
    }

    /// Removes the app from the category (ungrouped and every sub-group).
    pub fn remove_app(&mut self, category_id: &str, app_id: &str) -> Result<(), String> {
        self.list_mut(category_id)?.retain(|a| a != app_id);
        if category_id != PINNED_ID {
            for g in &mut self.category_mut(category_id)?.subgroups {
                g.item_ids.retain(|a| a != app_id);
            }
        }
        Ok(())
    }

    pub fn reorder_apps(&mut self, category_id: &str, from: usize, to: usize) -> Result<bool, String> {
        Ok(reorder(self.list_mut(category_id)?, from, to))
    }

    fn list_mut(&mut self, category_id: &str) -> Result<&mut Vec<String>, String> {
        if category_id == PINNED_ID {
            return Ok(&mut self.pinned_app_ids);
        }
        Ok(&mut self.category_mut(category_id)?.app_ids)
    }

    /// Adds (or refreshes) a user-added app; returns `true` when it is new.
    /// Adds (empty id → `ca-N`) or replaces a validated custom action; returns its id.
    pub fn upsert_custom_action(&mut self, action: CustomContextAction) -> Result<String, String> {
        let mut a = crate::context_actions::validated(action)?;
        let list = &mut self.context_menu.custom_actions;
        if a.id.is_empty() {
            let n = (1..).find(|n| !list.iter().any(|x| x.id == format!("ca-{n}"))).unwrap_or(1);
            a.id = format!("ca-{n}");
        }
        let id = a.id.clone();
        match list.iter().position(|x| x.id == a.id) {
            Some(i) => list[i] = a,
            None if list.len() >= crate::context_actions::MAX_CUSTOM_ACTIONS => return Err("too many custom actions".into()),
            None => list.push(a),
        }
        Ok(id)
    }

    pub fn delete_custom_action(&mut self, id: &str) -> Result<(), String> {
        let list = &mut self.context_menu.custom_actions;
        let before = list.len();
        list.retain(|a| a.id != id);
        if list.len() == before {
            return Err("that action no longer exists".into());
        }
        Ok(())
    }

    // ───────────────────────── resources ─────────────────────────

    pub fn resources(&self, kind: ResourceKind) -> &Vec<PinnedResource> {
        match kind {
            ResourceKind::Folder => &self.pinned_folders,
            ResourceKind::File => &self.pinned_files,
        }
    }

    fn resources_mut(&mut self, kind: ResourceKind) -> &mut Vec<PinnedResource> {
        match kind {
            ResourceKind::Folder => &mut self.pinned_folders,
            ResourceKind::File => &mut self.pinned_files,
        }
    }

    pub fn find_resource(&self, kind: ResourceKind, id: &str) -> Option<&PinnedResource> {
        self.resources(kind).iter().find(|r| r.id == id)
    }

    pub fn is_pinned_path(&self, kind: ResourceKind, path: &str) -> bool {
        self.resources(kind).iter().any(|r| same_path(&r.path, path))
    }

    /// Pins `path` (deduplicated by path). Returns `(id, newly_added)`.
    pub fn pin_resource(&mut self, kind: ResourceKind, path: &str) -> Result<(String, bool), String> {
        let path = path.trim().trim_matches('"').to_string();
        if path.is_empty() {
            return Err(crate::tr!("路径为空", "The path is empty"));
        }
        if let Some(r) = self.resources(kind).iter().find(|r| same_path(&r.path, &path)) {
            return Ok((r.id.clone(), false));
        }
        if self.resources(kind).len() >= MAX_PINNED_RESOURCES {
            return Err(crate::tr!("最多固定 {MAX_PINNED_RESOURCES} 项", "You can pin up to {MAX_PINNED_RESOURCES} items"));
        }
        let prefix = match kind {
            ResourceKind::Folder => "dir",
            ResourceKind::File => "file",
        };
        let list = self.resources_mut(kind);
        let id = (1..).map(|n| format!("{prefix}-{n}")).find(|c| !list.iter().any(|r| &r.id == c)).unwrap_or_default();
        list.push(PinnedResource { id: id.clone(), path, label: None });
        Ok((id, true))
    }

    /// Removes the reference only (the folder / file on disk is never touched).
    pub fn remove_resource(&mut self, kind: ResourceKind, id: &str) -> Result<(), String> {
        let list = self.resources_mut(kind);
        let before = list.len();
        list.retain(|r| r.id != id);
        if list.len() == before {
            return Err(crate::tr!("该项目已不在列表中", "That item is no longer pinned"));
        }
        for g in self.groups_of_kind_mut(kind) {
            g.item_ids.retain(|x| x != id);
        }
        Ok(())
    }

    pub fn reorder_resources(&mut self, kind: ResourceKind, from: usize, to: usize) -> bool {
        reorder(self.resources_mut(kind), from, to)
    }

    /// First launch: offers the given default folders (existing ones only), once.
    pub fn seed_default_folders(&mut self, defaults: &[std::path::PathBuf]) -> bool {
        if self.resources_seeded {
            return false;
        }
        self.resources_seeded = true;
        for d in defaults.iter().filter(|d| d.is_dir()) {
            let _ = self.pin_resource(ResourceKind::Folder, &d.to_string_lossy());
        }
        true
    }

    // ───────────────────────── sub-groups ─────────────────────────
    // Shared by app categories, 常用文件夹 and 常用文件. Items are referenced by
    // id; deleting a sub-group only releases its items to the ungrouped area.

    fn groups_of_kind(&self, kind: ResourceKind) -> &Vec<SubGroup> {
        match kind {
            ResourceKind::Folder => &self.folder_groups,
            ResourceKind::File => &self.file_groups,
        }
    }

    fn groups_of_kind_mut(&mut self, kind: ResourceKind) -> &mut Vec<SubGroup> {
        match kind {
            ResourceKind::Folder => &mut self.folder_groups,
            ResourceKind::File => &mut self.file_groups,
        }
    }

    pub fn subgroups(&self, scope: &SubGroupScope) -> Result<&Vec<SubGroup>, String> {
        match scope {
            SubGroupScope::Category(id) => self.categories.iter().find(|c| &c.id == id).map(|c| &c.subgroups).ok_or_else(|| format!("unknown category {id}")),
            SubGroupScope::Folders => Ok(&self.folder_groups),
            SubGroupScope::Files => Ok(&self.file_groups),
            SubGroupScope::SystemTools => Ok(&self.system_tool_groups),
        }
    }

    fn subgroups_mut(&mut self, scope: &SubGroupScope) -> Result<&mut Vec<SubGroup>, String> {
        match scope {
            SubGroupScope::Category(id) => Ok(&mut self.category_mut(id)?.subgroups),
            SubGroupScope::Folders => Ok(&mut self.folder_groups),
            SubGroupScope::Files => Ok(&mut self.file_groups),
            SubGroupScope::SystemTools => Ok(&mut self.system_tool_groups),
        }
    }

    /// Creates an (expanded, empty) sub-group at the end; returns its id.
    pub fn add_subgroup(&mut self, scope: &SubGroupScope, name: &str) -> Result<String, String> {
        let name = clean_group_name(name)?;
        let groups = self.subgroups_mut(scope)?;
        if groups.len() >= MAX_SUBGROUPS {
            return Err(crate::tr!("最多 {MAX_SUBGROUPS} 个子分组", "Up to {MAX_SUBGROUPS} groups"));
        }
        let id = (1..).map(|n| format!("sg-{n}")).find(|c| !groups.iter().any(|g| &g.id == c)).unwrap_or_default();
        groups.push(SubGroup { id: id.clone(), name, collapsed: false, item_ids: Vec::new() });
        Ok(id)
    }

    pub fn update_subgroup(&mut self, scope: &SubGroupScope, subgroup_id: &str, name: Option<&str>, collapsed: Option<bool>) -> Result<(), String> {
        let name = name.map(clean_group_name).transpose()?;
        let g = self.subgroups_mut(scope)?.iter_mut().find(|g| g.id == subgroup_id).ok_or_else(unknown_group)?;
        if let Some(n) = name {
            g.name = n;
        }
        if let Some(c) = collapsed {
            g.collapsed = c;
        }
        Ok(())
    }

    /// Removes the sub-group only: its apps go back to the category's
    /// ungrouped list; folders / files simply stay pinned (ungrouped).
    pub fn delete_subgroup(&mut self, scope: &SubGroupScope, subgroup_id: &str) -> Result<(), String> {
        let groups = self.subgroups_mut(scope)?;
        let at = groups.iter().position(|g| g.id == subgroup_id).ok_or_else(unknown_group)?;
        let removed = groups.remove(at);
        if let SubGroupScope::Category(id) = scope {
            let cat = self.category_mut(id)?;
            for a in removed.item_ids {
                if !cat.app_ids.contains(&a) {
                    cat.app_ids.push(a);
                }
            }
        }
        Ok(())
    }

    pub fn reorder_subgroups(&mut self, scope: &SubGroupScope, from: usize, to: usize) -> Result<bool, String> {
        Ok(reorder(self.subgroups_mut(scope)?, from, to))
    }

    fn scope_has_item(&self, scope: &SubGroupScope, item_id: &str) -> Result<bool, String> {
        Ok(match scope {
            SubGroupScope::Category(id) => self.categories.iter().find(|c| &c.id == id).ok_or_else(|| format!("unknown category {id}"))?.contains_app(item_id),
            SubGroupScope::Folders => self.find_resource(ResourceKind::Folder, item_id).is_some(),
            SubGroupScope::Files => self.find_resource(ResourceKind::File, item_id).is_some(),
            SubGroupScope::SystemTools => is_builtin_tool_id(item_id) || self.custom_system_tools.iter().any(|t| t.id == item_id),
        })
    }

    /// Moves an item of the scope into `target` (`None` = ungrouped). The item
    /// ends up in exactly one place.
    pub fn move_item_to_subgroup(&mut self, scope: &SubGroupScope, item_id: &str, target: Option<&str>) -> Result<(), String> {
        if !self.scope_has_item(scope, item_id)? {
            return Err(crate::tr!("该项目不在此分类中", "That item isn't in this category"));
        }
        let target = target.filter(|t| !t.is_empty());
        if let Some(t) = target {
            if !self.subgroups(scope)?.iter().any(|g| g.id == t) {
                return Err(unknown_group());
            }
        }
        for g in self.subgroups_mut(scope)?.iter_mut() {
            g.item_ids.retain(|x| x != item_id);
        }
        if let Some(t) = target {
            if let Some(g) = self.subgroups_mut(scope)?.iter_mut().find(|g| g.id == t) {
                g.item_ids.push(item_id.to_string());
            }
        }
        if let SubGroupScope::Category(id) = scope {
            let cat = self.category_mut(id)?;
            match target {
                Some(_) => cat.app_ids.retain(|x| x != item_id),
                None if !cat.app_ids.iter().any(|x| x == item_id) => cat.app_ids.push(item_id.to_string()),
                None => {}
            }
        }
        Ok(())
    }

    /// Reorders inside a sub-group, or (`None`) inside the ungrouped area.
    pub fn reorder_subgroup_items(&mut self, scope: &SubGroupScope, subgroup_id: Option<&str>, from: usize, to: usize) -> Result<bool, String> {
        if let Some(sg) = subgroup_id.filter(|s| !s.is_empty()) {
            let g = self.subgroups_mut(scope)?.iter_mut().find(|g| g.id == sg).ok_or_else(unknown_group)?;
            return Ok(reorder(&mut g.item_ids, from, to));
        }
        let kind = match scope {
            SubGroupScope::Category(id) => return Ok(reorder(&mut self.category_mut(id)?.app_ids, from, to)),
            SubGroupScope::Folders => ResourceKind::Folder,
            SubGroupScope::Files => ResourceKind::File,
            // Ungrouped tools keep the curated order (built-ins, then custom tools).
            SubGroupScope::SystemTools => return Ok(false),
        };
        // Ungrouped resources keep their slots in the pinned list.
        let grouped: std::collections::HashSet<String> = self.groups_of_kind(kind).iter().flat_map(|g| g.item_ids.iter().cloned()).collect();
        let list = self.resources_mut(kind);
        let slots: Vec<usize> = list.iter().enumerate().filter(|(_, r)| !grouped.contains(&r.id)).map(|(i, _)| i).collect();
        let mut items: Vec<PinnedResource> = slots.iter().map(|&i| list[i].clone()).collect();
        if !reorder(&mut items, from, to) {
            return Ok(false);
        }
        for (slot, item) in slots.into_iter().zip(items) {
            list[slot] = item;
        }
        Ok(true)
    }

    // ───────────────────────── 全部应用: remove / restore ─────────────────────────

    /// Drops `app_id` from ★ 常用, every category (ungrouped + sub-groups) and
    /// every 系统工具 sub-group.
    pub fn prune_app_everywhere(&mut self, app_id: &str) {
        self.pinned_app_ids.retain(|x| x != app_id);
        for c in &mut self.categories {
            c.app_ids.retain(|x| x != app_id);
            for g in &mut c.subgroups {
                g.item_ids.retain(|x| x != app_id);
            }
        }
        for g in &mut self.system_tool_groups {
            g.item_ids.retain(|x| x != app_id);
        }
    }

    /// 从全部应用中移除 — reference only, never touches the disk. A user-added
    /// app leaves `custom_apps` for good; a scanned one (`in_catalog`) is hidden
    /// until ↻ refresh. Both are pruned from pins / categories / sub-groups.
    /// System tools belong to 系统工具 and are rejected.
    pub fn remove_app_from_all(&mut self, app_id: &str, in_catalog: bool) -> Result<RemovedFromAll, String> {
        if is_system_tool_id(app_id) {
            return Err(crate::tr!("系统工具请在「系统工具」中管理", "System tools are managed in System Tools"));
        }
        let custom = self.custom_apps.iter().position(|a| a.id == app_id);
        if custom.is_none() && !in_catalog {
            return Err(crate::tr!("该应用已不存在，请点 ↻ 刷新应用列表", "This app no longer exists — press ↻ to refresh the list"));
        }
        if let Some(i) = custom {
            self.custom_apps.remove(i);
        }
        // A custom entry with the id of a scanned app would otherwise resurface it.
        let outcome = if in_catalog {
            if !self.hidden_app_ids.iter().any(|x| x == app_id) {
                self.hidden_app_ids.push(app_id.to_string());
            }
            RemovedFromAll::Hidden
        } else {
            RemovedFromAll::Custom
        };
        self.prune_app_everywhere(app_id);
        Ok(outcome)
    }

    /// ↻ refresh: un-hides every removed scanned app; returns the ids that were hidden.
    pub fn take_hidden_apps(&mut self) -> Vec<String> {
        std::mem::take(&mut self.hidden_app_ids)
    }

    // ───────────────────────── 系统工具: custom tools ─────────────────────────

    fn new_tool_id(&self) -> String {
        let seed = crate::win32::app_catalog::now_ms() ^ (self.custom_system_tools.len() as u64).rotate_left(40);
        (0u64..)
            .map(|n| format!("{CUSTOM_TOOL_PREFIX}{:08x}", (seed.wrapping_add(n.wrapping_mul(0x9E37_79B9))) as u32))
            .find(|c| !self.custom_system_tools.iter().any(|t| &t.id == c))
            .unwrap_or_default()
    }

    /// Creates (`id` empty / unknown-free `None`) or edits a custom system tool;
    /// `subgroup`: `None` = leave as is, `Some("")` = ungrouped, `Some(gid)` = into that group.
    pub fn upsert_custom_system_tool(&mut self, id: Option<&str>, name: &str, target: &str, args: &str, keywords: &[String], subgroup: Option<&str>) -> Result<String, String> {
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(64).collect();
        let target = target.trim().trim_matches('"').trim().to_string();
        if name.is_empty() {
            return Err(crate::tr!("请输入工具名称", "Enter a tool name"));
        }
        if target.is_empty() {
            return Err(crate::tr!("请输入目标路径或命令", "Enter a target path or command"));
        }
        if let Some(g) = subgroup.filter(|g| !g.is_empty()) {
            if !self.system_tool_groups.iter().any(|x| x.id == g) {
                return Err(unknown_group());
            }
        }
        let keywords = clean_keywords(keywords);
        let args = args.trim().to_string();
        let id = match id.map(str::trim).filter(|i| !i.is_empty()) {
            Some(id) => {
                let t = self.custom_system_tools.iter_mut().find(|t| t.id == id).ok_or_else(|| crate::tr!("该工具已不存在", "That tool no longer exists"))?;
                t.name = name;
                t.target = target;
                t.args = args;
                t.keywords = keywords;
                id.to_string()
            }
            None => {
                if self.custom_system_tools.len() >= MAX_CUSTOM_TOOLS {
                    return Err(crate::tr!("最多 {MAX_CUSTOM_TOOLS} 个自定义工具", "Up to {MAX_CUSTOM_TOOLS} custom tools"));
                }
                let id = self.new_tool_id();
                self.custom_system_tools.push(CustomSystemTool { id: id.clone(), name, target, args, keywords });
                id
            }
        };
        if let Some(g) = subgroup {
            self.move_item_to_subgroup(&SubGroupScope::SystemTools, &id, Some(g))?;
        }
        Ok(id)
    }

    /// Removes a custom tool (and its pins / sub-group slots); built-ins are rejected.
    pub fn delete_custom_system_tool(&mut self, id: &str) -> Result<(), String> {
        let before = self.custom_system_tools.len();
        self.custom_system_tools.retain(|t| t.id != id);
        if self.custom_system_tools.len() == before {
            return Err(crate::tr!("只能删除自定义工具", "Only custom tools can be deleted"));
        }
        self.prune_app_everywhere(id);
        Ok(())
    }

    /// Files dropped while 系统工具 is shown → custom tools (file stem as name,
    /// full path as target; deduped by path). Returns how many were new.
    pub fn add_tools_from_paths(&mut self, paths: &[PathBuf]) -> Result<usize, String> {
        let mut added = 0;
        for p in paths {
            let target = p.to_string_lossy().to_string();
            if self.custom_system_tools.iter().any(|t| same_path(&t.target, &target)) {
                continue;
            }
            let name = p.file_stem().map(|s| s.to_string_lossy().to_string()).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| target.clone());
            self.upsert_custom_system_tool(None, &name, &target, "", &[], None)?;
            added += 1;
        }
        Ok(added)
    }

    /// Adds / replaces a user app (dropping a removed app brings it back).
    pub fn upsert_custom_app(&mut self, app: CatalogApp) -> bool {
        self.hidden_app_ids.retain(|h| h != &app.id);
        match self.custom_apps.iter_mut().find(|a| a.id == app.id) {
            Some(existing) => {
                *existing = app;
                false
            }
            None => {
                self.custom_apps.push(app);
                true
            }
        }
    }
}

impl AppCategory {
    /// In the category at all (ungrouped or in any sub-group)?
    pub fn contains_app(&self, app_id: &str) -> bool {
        self.app_ids.iter().any(|a| a == app_id) || self.subgroups.iter().any(|g| g.item_ids.iter().any(|a| a == app_id))
    }
}

/// Built-in (`sys-<key>`) or custom (`sys-custom-…`) system tool id.
pub fn is_system_tool_id(id: &str) -> bool {
    id.starts_with("sys-")
}

fn is_builtin_tool_id(id: &str) -> bool {
    is_system_tool_id(id) && !id.starts_with(CUSTOM_TOOL_PREFIX) && id.len() > 4
}

/// Trimmed, non-empty, deduplicated (case-insensitive) aliases; `，` also splits.
pub fn clean_keywords(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in raw.iter().flat_map(|k| k.split([',', '，'])) {
        let k: String = k.trim().chars().filter(|c| !c.is_control()).take(32).collect();
        if !k.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(&k)) && out.len() < 20 {
            out.push(k);
        }
    }
    out
}

fn unknown_group() -> String {
    crate::tr!("该子分组已不存在", "That group no longer exists")
}

fn clean_group_name(name: &str) -> Result<String, String> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(MAX_CATEGORY_NAME).collect();
    if n.is_empty() {
        Err(crate::tr!("请输入子分组名称", "Enter a group name"))
    } else {
        Ok(n)
    }
}

/// Unique non-empty group ids; each item in one group only; with `allowed`,
/// ids outside it (unpinned resources) are dropped. Returns every grouped id.
fn sanitize_groups(groups: &mut Vec<SubGroup>, allowed: Option<&std::collections::HashSet<String>>) -> std::collections::HashSet<String> {
    let mut ids = std::collections::HashSet::new();
    groups.retain(|g| !g.id.is_empty() && ids.insert(g.id.clone()));
    let mut seen = std::collections::HashSet::new();
    for g in groups.iter_mut() {
        g.item_ids.retain(|x| allowed.map(|a| a.contains(x)).unwrap_or(true) && seen.insert(x.clone()));
    }
    seen
}

fn clean_name(name: &str) -> Result<String, String> {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(MAX_CATEGORY_NAME).collect();
    if n.is_empty() {
        Err("category name is empty".into())
    } else {
        Ok(n)
    }
}

fn clean_icon(icon: &str) -> String {
    let i: String = icon.trim().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(32).collect();
    if i.is_empty() {
        "folder".into()
    } else {
        i
    }
}

fn dedup(v: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    v.retain(|x| seen.insert(x.clone()));
}

/// Moves `from` to `to` (clamped); `false` when nothing changed.
pub fn reorder<T>(list: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from >= list.len() || list.is_empty() {
        return false;
    }
    let to = to.min(list.len() - 1);
    if from == to {
        return false;
    }
    let item = list.remove(from);
    list.insert(to, item);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fluentos-cfg-{name}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("drawer_config.json")
    }

    fn cleanup(path: &Path) {
        if let Some(d) = path.parent() {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn defaults() {
        let c = DrawerConfig::default();
        assert_eq!(c.edge, DrawerEdge::Left);
        assert!(c.edge_trigger_enabled && c.hotkey_enabled);
        assert!(c.pinned_app_ids.is_empty() && c.custom_apps.is_empty());
        let names: Vec<&str> = c.categories.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["开发", "游戏", "设计影音", "社交办公", "工具"]);
        let icons: Vec<&str> = c.categories.iter().map(|c| c.icon.as_str()).collect();
        assert_eq!(icons, ["code", "gamepad-2", "palette", "message-circle", "wrench"]);
        assert!(!c.categories.iter().any(|c| c.name.contains("Launch")), "no Launch Group");
        assert!(c.context_menu.enabled && c.context_menu.intercept_explorer && c.context_menu.custom_actions.is_empty());
        // A partial file keeps the defaults for missing fields.
        let partial: DrawerConfig = serde_json::from_str(r#"{"edge":"Top"}"#).unwrap();
        assert_eq!(partial.edge, DrawerEdge::Top);
        assert_eq!(partial.categories.len(), 5);
        let json = serde_json::to_value(&c).unwrap();
        assert!(json.get("edgeTriggerEnabled").is_some() && json.get("pinnedAppIds").is_some());
        assert_eq!(json["contextMenu"]["interceptExplorer"], true);
    }

    #[test]
    fn atomic_round_trip() {
        let path = temp("roundtrip");
        let mut c = DrawerConfig { edge: DrawerEdge::Right, ..Default::default() };
        c.set_pinned("0123456789abcdef", true);
        c.save(&path).unwrap();
        assert!(!tmp_path(&path).exists(), "temp file renamed away");
        assert!(!bak_path(&path).exists(), "first save has nothing to back up");
        let (loaded, from) = DrawerConfig::load(&path);
        assert_eq!((loaded.clone(), from), (c.clone(), LoadedFrom::Primary));
        c.edge = DrawerEdge::Top;
        c.save(&path).unwrap();
        assert_eq!(DrawerConfig::load(&path).0.edge, DrawerEdge::Top);
        assert_eq!(parse(&bak_path(&path)).unwrap().edge, DrawerEdge::Right, "previous good file kept as .bak");
        cleanup(&path);
    }

    fn cursor_action() -> CustomContextAction {
        CustomContextAction {
            label: "用 Cursor 打开".into(),
            exe: r"C:\Users\u\AppData\Local\Programs\cursor\Cursor.exe".into(),
            extensions: vec!["md".into(), "json".into()],
            for_folders: true,
            ..Default::default()
        }
    }

    #[test]
    fn context_menu_round_trip_with_custom_actions() {
        let path = temp("ctxmenu");
        let mut c = DrawerConfig::default();
        c.context_menu.show_image_tools = false;
        c.context_menu.reveal_job_output = true;
        let id = c.upsert_custom_action(cursor_action()).unwrap();
        assert_eq!(id, "ca-1");
        c.save(&path).unwrap();
        let (loaded, from) = DrawerConfig::load(&path);
        assert_eq!(from, LoadedFrom::Primary);
        assert_eq!(loaded.context_menu, c.context_menu);
        let a = &loaded.context_menu.custom_actions[0];
        assert_eq!((a.args_template.as_str(), a.enabled, a.for_folders), (r#""{path}""#, true, true));
        // JSON uses camelCase field names.
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(json.contains(r#""argsTemplate""#) && json.contains(r#""forFolders""#) && json.contains(r#""showImageTools": false"#));
        cleanup(&path);
    }

    #[test]
    fn language_and_resources_round_trip() {
        let path = temp("resources");
        let d = std::env::temp_dir().join(format!("fluentos-res-{}", std::process::id()));
        let (a, b) = (d.join("Desktop"), d.join("Downloads"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let mut c = DrawerConfig::default();
        assert_eq!(c.language, LanguageSetting::Auto);
        // Seeding: existing folders only, exactly once.
        assert!(c.seed_default_folders(&[a.clone(), d.join("Missing"), b.clone()]));
        assert_eq!(c.pinned_folders.len(), 2);
        assert!(!c.seed_default_folders(&[d.join("Other")]), "never re-seeded");
        // Dedup by path (case / separators / trailing slash).
        let dup = format!("{}/", a.to_string_lossy().to_uppercase().replace('\\', "/"));
        let (id, new) = c.pin_resource(ResourceKind::Folder, &dup).unwrap();
        assert_eq!((id.as_str(), new), ("dir-1", false));
        let (fid, new) = c.pin_resource(ResourceKind::File, r"C:\Docs\report.pdf").unwrap();
        assert_eq!((fid.as_str(), new), ("file-1", true));
        c.pin_resource(ResourceKind::File, r"C:\Docs\shot.png").unwrap();
        assert!(c.reorder_resources(ResourceKind::File, 1, 0));
        assert_eq!(c.pinned_files[0].path, r"C:\Docs\shot.png");
        c.language = LanguageSetting::EnUs;
        c.save(&path).unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(json.contains(r#""language": "en-US""#) && json.contains(r#""pinnedFolders""#) && json.contains(r#""pinnedFiles""#), "{json}");
        let (loaded, _) = DrawerConfig::load(&path);
        assert_eq!(loaded, c);
        // Reference-only removal: the real folder survives.
        c.remove_resource(ResourceKind::Folder, "dir-1").unwrap();
        assert!(a.is_dir(), "removing a pin never deletes the folder");
        assert!(c.remove_resource(ResourceKind::Folder, "dir-1").is_err());
        assert!(!c.is_pinned_path(ResourceKind::Folder, &a.to_string_lossy()));
        // Old configs (no language / resources) load with defaults and get seeded later.
        let old: DrawerConfig = serde_json::from_str(r#"{"version":1,"edge":"Left"}"#).unwrap();
        assert_eq!((old.language, old.pinned_folders.len(), old.resources_seeded), (LanguageSetting::Auto, 0, false));
        // Sanitize drops duplicate ids and paths.
        let dupes: DrawerConfig = serde_json::from_str(r#"{"pinnedFiles":[{"id":"file-1","path":"C:\\a.txt"},{"id":"file-1","path":"C:\\b.txt"},{"id":"file-2","path":"c:/A.TXT"}]}"#).unwrap();
        assert_eq!(dupes.sanitized().pinned_files.len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
        cleanup(&path);
    }

    #[test]
    fn archive_config_round_trip() {
        let path = temp("archive");
        let mut c = DrawerConfig::default();
        assert_eq!(c.context_menu.archive.provider, ArchiverKind::Builtin);
        assert_eq!(c.context_menu.archive.format, ArchiveFormat::Zip);
        c.context_menu.archive = ArchiveConfig { provider: ArchiverKind::SevenZip, custom_exe: None, format: ArchiveFormat::SevenZ };
        c.save(&path).unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(json.contains(r#""provider": "sevenZip""#) && json.contains(r#""format": "sevenZ""#), "{json}");
        let (loaded, _) = DrawerConfig::load(&path);
        assert_eq!(loaded.context_menu.archive, c.context_menu.archive);
        // A config without the `archive` block (v2-Step 2) loads with defaults.
        let old: ContextMenuConfig = serde_json::from_str(r#"{"enabled":true,"customActions":[]}"#).unwrap();
        assert_eq!(old.archive, ArchiveConfig::default());
        let custom: ArchiveConfig = serde_json::from_str(r#"{"provider":"custom","customExe":"D:\\Tools\\7z.exe","format":"tarGz"}"#).unwrap();
        assert_eq!((custom.provider, custom.format, custom.custom_exe.as_deref()), (ArchiverKind::Custom, ArchiveFormat::TarGz, Some(r"D:\Tools\7z.exe")));
        // Built-in always resolves.
        assert_eq!(ArchiveConfig::default().resolve().kind, ArchiverKind::Builtin);
        cleanup(&path);
    }

    #[test]
    fn old_context_menu_schema_still_loads() {
        // v2-Step 1 files: enabledGroups + {command, args, appliesTo} actions.
        let json = r#"{"contextMenu":{"enabled":false,"enabledGroups":["image"],"customActions":[{"id":"x","label":"L","command":"c.exe","args":"","appliesTo":["*"]}]}}"#;
        let c: DrawerConfig = serde_json::from_str(json).unwrap();
        assert!(!c.context_menu.enabled);
        assert!(c.context_menu.show_image_editors && c.context_menu.show_dev_tools, "new switches default on");
        assert_eq!(c.context_menu.custom_actions[0].exe, "", "unknown legacy fields ignored");
    }

    #[test]
    fn custom_action_crud() {
        let mut c = DrawerConfig::default();
        let a = c.upsert_custom_action(cursor_action()).unwrap();
        let b = c.upsert_custom_action(CustomContextAction { label: "Notepad++".into(), ..cursor_action() }).unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("ca-1", "ca-2"));
        // Edit keeps the id; extensions are normalised.
        let edited = CustomContextAction { id: a.clone(), extensions: vec![".TXT".into(), " *.Md ".into(), "txt".into()], enabled: false, ..cursor_action() };
        c.upsert_custom_action(edited).unwrap();
        let first = &c.context_menu.custom_actions[0];
        assert_eq!((first.extensions.clone(), first.enabled), (vec!["txt".to_string(), "md".to_string()], false));
        assert!(c.upsert_custom_action(CustomContextAction { label: "  ".into(), ..cursor_action() }).is_err());
        c.delete_custom_action(&a).unwrap();
        assert!(c.delete_custom_action(&a).is_err());
        assert_eq!(c.context_menu.custom_actions.len(), 1);
        assert_eq!(c.upsert_custom_action(cursor_action()).unwrap(), "ca-1", "freed id reused");
    }

    #[test]
    fn corrupt_primary_recovers_from_bak() {
        let path = temp("corrupt");
        let good = DrawerConfig { edge: DrawerEdge::Top, ..Default::default() };
        good.save(&path).unwrap();
        good.save(&path).unwrap(); // second save creates the .bak
        std::fs::write(&path, b"{ not json").unwrap();
        let (c, from) = DrawerConfig::load(&path);
        assert_eq!(from, LoadedFrom::Backup);
        assert_eq!(c.edge, DrawerEdge::Top);
        // Saving over a corrupt primary must not overwrite the good backup with garbage.
        DrawerConfig::default().save(&path).unwrap();
        assert_eq!(parse(&bak_path(&path)).unwrap().edge, DrawerEdge::Top);
        // Both broken -> defaults.
        std::fs::write(&path, b"x").unwrap();
        std::fs::write(bak_path(&path), b"y").unwrap();
        assert_eq!(DrawerConfig::load(&path), (DrawerConfig::default(), LoadedFrom::Defaults));
        cleanup(&path);
    }

    #[test]
    fn category_crud() {
        let mut c = DrawerConfig::default();
        let id = c.add_category("  AI 工具  ", "sparkles").unwrap();
        assert_eq!(id, "cat-1");
        assert!(c.add_category("   ", "x").is_err());
        assert_eq!(c.add_category("Second", "bad icon!!").unwrap(), "cat-2");
        assert_eq!(c.categories.last().unwrap().icon, "badicon");
        c.update_category(&id, Some("AI"), Some("bot")).unwrap();
        let cat = c.categories.iter().find(|x| x.id == id).unwrap();
        assert_eq!((cat.name.as_str(), cat.icon.as_str()), ("AI", "bot"));
        assert_eq!(c.add_apps(&id, &["a".into(), "b".into(), "a".into()], None).unwrap(), 2);
        assert_eq!(c.add_apps(&id, &["b".into(), "c".into()], None).unwrap(), 1);
        assert!(c.reorder_apps(&id, 2, 0).unwrap());
        assert_eq!(c.categories.iter().find(|x| x.id == id).unwrap().app_ids, ["c", "a", "b"]);
        c.remove_app(&id, "a").unwrap();
        assert_eq!(c.categories.iter().find(|x| x.id == id).unwrap().app_ids, ["c", "b"]);
        // Pinned is a virtual category.
        c.add_apps(PINNED_ID, &["x".into(), "y".into()], None).unwrap();
        assert!(c.reorder_apps(PINNED_ID, 0, 9).unwrap());
        assert_eq!(c.pinned_app_ids, ["y", "x"]);
        c.set_pinned("y", false);
        c.set_pinned("x", true);
        assert_eq!(c.pinned_app_ids, ["x"]);
        // Reorder + delete (apps listed elsewhere are untouched).
        let first = c.categories[0].id.clone();
        assert!(c.reorder_categories(0, 99));
        assert_eq!(c.categories.last().unwrap().id, first);
        c.add_apps("dev", &["b".into()], None).unwrap();
        c.delete_category(&id).unwrap();
        assert!(c.delete_category(&id).is_err());
        assert_eq!(c.categories.iter().find(|x| x.id == "dev").unwrap().app_ids, ["b"]);
        assert!(c.update_category("nope", Some("x"), None).is_err());
        // Ids are reused only once free; sanitize removes duplicates / reserved ids.
        assert_eq!(c.add_category("Again", "box").unwrap(), "cat-1");
        c.categories.push(AppCategory { id: PINNED_ID.into(), name: "bad".into(), icon: "x".into(), app_ids: vec![], subgroups: vec![] });
        c.categories.push(c.categories[0].clone());
        let n = c.categories.len();
        assert_eq!(c.sanitized().categories.len(), n - 2);
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn subgroup_crud_in_app_category() {
        let mut c = DrawerConfig::default();
        let dev = SubGroupScope::parse("dev");
        c.add_apps("dev", &ids(&["vsc", "wt", "git"]), None).unwrap();
        let a = c.add_subgroup(&dev, "  编辑器 ").unwrap();
        let b = c.add_subgroup(&dev, "Shells").unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("sg-1", "sg-2"));
        assert!(c.add_subgroup(&dev, "   ").is_err());
        assert!(c.add_subgroup(&SubGroupScope::parse("nope"), "x").is_err());
        // Move: an app lives in exactly one place.
        c.move_item_to_subgroup(&dev, "vsc", Some(&a)).unwrap();
        c.move_item_to_subgroup(&dev, "vsc", Some(&b)).unwrap();
        c.move_item_to_subgroup(&dev, "wt", Some(&b)).unwrap();
        let cat = c.categories.iter().find(|x| x.id == "dev").unwrap();
        assert_eq!(cat.app_ids, ["git"]);
        assert!(cat.subgroups[0].item_ids.is_empty());
        assert_eq!(cat.subgroups[1].item_ids, ["vsc", "wt"]);
        assert!(c.move_item_to_subgroup(&dev, "stranger", Some(&a)).is_err(), "only items of the category move");
        assert!(c.move_item_to_subgroup(&dev, "git", Some("sg-9")).is_err());
        // Adding into a sub-group moves existing members and skips duplicates.
        assert_eq!(c.add_apps("dev", &ids(&["git", "new", "vsc"]), Some(&a)).unwrap(), 3);
        assert_eq!(c.add_apps("dev", &ids(&["new"]), None).unwrap(), 0, "already in the category");
        let cat = c.categories.iter().find(|x| x.id == "dev").unwrap();
        assert!(cat.app_ids.is_empty());
        assert_eq!((cat.subgroups[0].item_ids.clone(), cat.subgroups[1].item_ids.clone()), (ids(&["git", "new", "vsc"]), ids(&["wt"])));
        // Rename / collapse / reorder.
        c.update_subgroup(&dev, &a, Some("Editors"), Some(true)).unwrap();
        assert!(c.update_subgroup(&dev, &a, Some(" "), None).is_err());
        assert!(c.reorder_subgroups(&dev, 0, 1).unwrap());
        assert!(c.reorder_subgroup_items(&dev, Some(&a), 2, 0).unwrap());
        let cat = c.categories.iter().find(|x| x.id == "dev").unwrap();
        assert_eq!((cat.subgroups[1].name.as_str(), cat.subgroups[1].collapsed), ("Editors", true));
        assert_eq!(cat.subgroups[1].item_ids, ["vsc", "git", "new"]);
        // Back to ungrouped; remove_app clears every place.
        c.move_item_to_subgroup(&dev, "new", None).unwrap();
        c.remove_app("dev", "wt").unwrap();
        let cat = c.categories.iter().find(|x| x.id == "dev").unwrap();
        assert_eq!(cat.app_ids, ["new"]);
        assert!(!cat.contains_app("wt"));
        // Safe delete: apps return to the ungrouped list, none lost.
        c.delete_subgroup(&dev, &a).unwrap();
        assert!(c.delete_subgroup(&dev, &a).is_err());
        let cat = c.categories.iter().find(|x| x.id == "dev").unwrap();
        assert_eq!(cat.app_ids, ["new", "vsc", "git"]);
        assert_eq!(cat.subgroups.len(), 1);
        assert_eq!(c.add_subgroup(&dev, "Again").unwrap(), "sg-1", "freed id reused");
    }

    #[test]
    fn subgroups_for_folders_and_files() {
        let mut c = DrawerConfig::default();
        let (d1, _) = c.pin_resource(ResourceKind::Folder, r"C:\A").unwrap();
        let (d2, _) = c.pin_resource(ResourceKind::Folder, r"C:\B").unwrap();
        let (d3, _) = c.pin_resource(ResourceKind::Folder, r"C:\C").unwrap();
        let (f1, _) = c.pin_resource(ResourceKind::File, r"C:\x.txt").unwrap();
        let folders = SubGroupScope::parse("folders");
        let files = SubGroupScope::parse("files");
        let w = c.add_subgroup(&folders, "Work").unwrap();
        let docs = c.add_subgroup(&files, "Docs").unwrap();
        c.move_item_to_subgroup(&folders, &d2, Some(&w)).unwrap();
        c.move_item_to_subgroup(&files, &f1, Some(&docs)).unwrap();
        assert!(c.move_item_to_subgroup(&folders, &f1, Some(&w)).is_err(), "a file is not in the folder scope");
        c.move_item_to_subgroup(&folders, &d2, Some(&w)).unwrap();
        assert_eq!(c.folder_groups[0].item_ids, std::slice::from_ref(&d2), "no duplicate on a repeated move");
        // Ungrouped reorder keeps grouped slots: [A, (B), C] → [C, (B), A].
        assert!(c.reorder_subgroup_items(&folders, None, 1, 0).unwrap());
        let order: Vec<&str> = c.pinned_folders.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(order, [d3.as_str(), d2.as_str(), d1.as_str()]);
        // Deleting a sub-group never unpins.
        c.delete_subgroup(&folders, &w).unwrap();
        assert_eq!(c.pinned_folders.len(), 3);
        assert!(c.folder_groups.is_empty());
        // Unpinning drops the id from its group (and sanitize prunes stale ids).
        c.remove_resource(ResourceKind::File, &f1).unwrap();
        assert!(c.file_groups[0].item_ids.is_empty());
        c.file_groups[0].item_ids = ids(&["file-404", "file-404"]);
        c.folder_groups.push(SubGroup { id: "sg-1".into(), name: "A".into(), collapsed: true, item_ids: ids(&[&d1, "dir-404"]) });
        c.folder_groups.push(SubGroup { id: "sg-2".into(), name: "B".into(), collapsed: false, item_ids: ids(&[&d1, &d3]) });
        c.folder_groups.push(SubGroup { id: "sg-1".into(), name: "dup id".into(), collapsed: false, item_ids: vec![] });
        let s = c.sanitized();
        assert!(s.file_groups[0].item_ids.is_empty());
        assert_eq!(s.folder_groups.len(), 2);
        assert_eq!((s.folder_groups[0].item_ids.clone(), s.folder_groups[1].item_ids.clone()), (vec![d1.clone()], vec![d3.clone()]));
    }

    #[test]
    fn subgroups_backward_compatible_and_sanitized() {
        // v2-Polish 2 file: no subgroups / folderGroups / fileGroups.
        let old = r#"{"categories":[{"id":"dev","name":"开发","icon":"code","appIds":["a","b"]}],"pinnedFolders":[{"id":"dir-1","path":"C:\\A"}]}"#;
        let c: DrawerConfig = serde_json::from_str(old).unwrap();
        let c = c.sanitized();
        assert_eq!(c.categories[0].app_ids, ["a", "b"]);
        assert!(c.categories[0].subgroups.is_empty() && c.folder_groups.is_empty() && c.file_groups.is_empty());
        assert_eq!(c.pinned_folders.len(), 1);
        // An app listed both ungrouped and grouped keeps the grouped place only.
        let dup = r#"{"categories":[{"id":"dev","name":"开发","icon":"code","appIds":["a","b"],"subgroups":[{"id":"sg-1","name":"X","itemIds":["b","c","c"]},{"id":"sg-2","name":"Y","itemIds":["c"]}]}]}"#;
        let c: DrawerConfig = serde_json::from_str(dup).unwrap();
        let cat = &c.sanitized().categories[0];
        assert_eq!(cat.app_ids, ["a"]);
        assert_eq!((cat.subgroups[0].item_ids.clone(), cat.subgroups[1].item_ids.clone(), cat.subgroups[0].collapsed), (ids(&["b", "c"]), vec![], false));
        // camelCase on disk.
        let path = temp("subgroups");
        let mut c = DrawerConfig::default();
        c.add_subgroup(&SubGroupScope::Folders, "Work").unwrap();
        c.save(&path).unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(json.contains(r#""folderGroups""#) && json.contains(r#""fileGroups""#) && json.contains(r#""itemIds""#) && json.contains(r#""subgroups""#), "{json}");
        assert_eq!(DrawerConfig::load(&path).0, c);
        cleanup(&path);
    }

    fn scanned(id: &str, name: &str) -> CatalogApp {
        CatalogApp { id: id.into(), name: name.into(), kind: crate::win32::app_catalog::AppKind::Win32, exe_path: None, args: None, working_dir: None, aumid: None, lnk_path: None, keywords: Vec::new(), icon_source: None, added_ms: 0 }
    }

    #[test]
    fn all_apps_sort_serde_and_backward_compatible_defaults() {
        for (v, json) in [(AllAppsSort::NameAsc, "\"name_asc\""), (AllAppsSort::NameDesc, "\"name_desc\""), (AllAppsSort::RecentAdded, "\"recent_added\""), (AllAppsSort::RunningFirst, "\"running_first\"")] {
            assert_eq!(serde_json::to_string(&v).unwrap(), json);
            assert_eq!(serde_json::from_str::<AllAppsSort>(json).unwrap(), v);
        }
        // A pre-Polish-4 file: every new field defaults, nothing else is lost.
        let old = r#"{"edge":"Right","pinnedAppIds":["a"],"categories":[{"id":"dev","name":"开发","icon":"code","appIds":["a"],"subgroups":[{"id":"sg-1","name":"Ed","itemIds":["b"]}]}],"pinnedFolders":[{"id":"dir-1","path":"C:\\x"}],"folderGroups":[{"id":"sg-1","name":"W","itemIds":["dir-1"]}]}"#;
        let c: DrawerConfig = serde_json::from_str(old).unwrap();
        let c = c.sanitized();
        assert_eq!((c.all_apps_sort, c.hidden_app_ids.len(), c.custom_system_tools.len(), c.system_tool_groups.len()), (AllAppsSort::NameAsc, 0, 0, 0));
        assert_eq!((c.edge, c.categories[0].subgroups[0].item_ids.clone(), c.folder_groups[0].item_ids.clone()), (DrawerEdge::Right, vec!["b".to_string()], vec!["dir-1".to_string()]));
        // Round trip with the new fields.
        let mut c = c;
        c.all_apps_sort = AllAppsSort::RunningFirst;
        c.hidden_app_ids.push("h1".into());
        c.upsert_custom_system_tool(None, "Event Viewer", "eventvwr.msc", "", &["ev".into()], None).unwrap();
        let back: DrawerConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
        assert!(serde_json::to_string(&c).unwrap().contains("\"allAppsSort\":\"running_first\""));
    }

    #[test]
    fn remove_from_all_custom_vs_scanned_never_touches_disk() {
        let file = temp("remove-all").with_file_name("Tool.exe");
        std::fs::write(&file, b"MZ").unwrap();
        let mut c = DrawerConfig::default();
        let mut custom = scanned("c1", "Tool");
        custom.exe_path = Some(file.to_string_lossy().to_string());
        c.upsert_custom_app(custom);
        for id in ["c1", "s1"] {
            c.set_pinned(id, true);
            c.add_apps("dev", &[id.to_string()], None).unwrap();
        }
        let sg = c.add_subgroup(&SubGroupScope::Category("games".into()), "G").unwrap();
        c.add_apps("games", &["s1".into()], Some(&sg)).unwrap();
        // User-added: gone for good, pruned everywhere.
        assert_eq!(c.remove_app_from_all("c1", false).unwrap(), RemovedFromAll::Custom);
        assert!(c.custom_apps.is_empty() && c.hidden_app_ids.is_empty());
        assert!(!c.pinned_app_ids.contains(&"c1".into()) && !c.categories[0].contains_app("c1"));
        assert!(file.exists(), "reference only: the .exe stays on disk");
        // Scanned: hidden (deduped) + pruned from pins, categories and sub-groups.
        assert_eq!(c.remove_app_from_all("s1", true).unwrap(), RemovedFromAll::Hidden);
        assert_eq!(c.remove_app_from_all("s1", true).unwrap(), RemovedFromAll::Hidden);
        assert_eq!(c.hidden_app_ids, vec!["s1".to_string()]);
        assert!(c.pinned_app_ids.is_empty() && !c.categories[0].contains_app("s1") && !c.categories[1].contains_app("s1"));
        // System tools and unknown ids are rejected.
        assert!(c.remove_app_from_all("sys-regedit", true).is_err());
        assert!(c.remove_app_from_all("nope", false).is_err());
        // ↻ refresh un-hides; removed custom apps stay deleted.
        assert_eq!(c.take_hidden_apps(), vec!["s1".to_string()]);
        assert!(c.hidden_app_ids.is_empty() && c.custom_apps.is_empty());
        // Re-dropping a hidden app brings it back.
        c.hidden_app_ids.push("s2".into());
        c.upsert_custom_app(scanned("s2", "Again"));
        assert!(c.hidden_app_ids.is_empty());
        cleanup(&file);
    }

    #[test]
    fn custom_system_tool_upsert_delete_and_groups() {
        let mut c = DrawerConfig::default();
        let scope = SubGroupScope::parse(SYS_TOOLS_ID);
        assert_eq!(scope, SubGroupScope::SystemTools);
        let g = c.add_subgroup(&scope, "Admin").unwrap();
        // Create into a group; ids never collide with built-in `sys-<key>`.
        let id = c.upsert_custom_system_tool(None, "  Event Viewer ", "\"eventvwr.msc\"", " /s ", &["ev, 事件，events".into(), "EV".into()], Some(&g)).unwrap();
        assert!(id.starts_with(CUSTOM_TOOL_PREFIX) && id.len() == CUSTOM_TOOL_PREFIX.len() + 8);
        let t = &c.custom_system_tools[0];
        assert_eq!((t.name.as_str(), t.target.as_str(), t.args.as_str()), ("Event Viewer", "eventvwr.msc", "/s"));
        assert_eq!(t.keywords, vec!["ev", "事件", "events"]);
        assert_eq!(c.system_tool_groups[0].item_ids, vec![id.clone()]);
        let id2 = c.upsert_custom_system_tool(None, "Net", "ms-settings:network", "", &[], None).unwrap();
        assert_ne!(id, id2);
        // Update in place; Some("") = ungrouped; None = keep.
        c.upsert_custom_system_tool(Some(&id), "EV", "C:\\Windows\\System32\\eventvwr.msc", "", &[], None).unwrap();
        assert_eq!((c.custom_system_tools[0].name.as_str(), c.system_tool_groups[0].item_ids.len()), ("EV", 1));
        c.upsert_custom_system_tool(Some(&id), "EV", "eventvwr.msc", "", &[], Some("")).unwrap();
        assert!(c.system_tool_groups[0].item_ids.is_empty());
        assert!(c.upsert_custom_system_tool(None, " ", "x", "", &[], None).is_err(), "name required");
        assert!(c.upsert_custom_system_tool(None, "x", "  ", "", &[], None).is_err(), "target required");
        assert!(c.upsert_custom_system_tool(None, "x", "y", "", &[], Some("sg-404")).is_err());
        assert!(c.upsert_custom_system_tool(Some("sys-custom-404"), "x", "y", "", &[], None).is_err());
        // Built-ins and custom tools move between groups; delete releases, never deletes tools.
        c.move_item_to_subgroup(&scope, "sys-regedit", Some(&g)).unwrap();
        c.move_item_to_subgroup(&scope, &id, Some(&g)).unwrap();
        assert!(c.move_item_to_subgroup(&scope, "1234abcd", Some(&g)).is_err(), "not a system tool");
        assert!(c.reorder_subgroup_items(&scope, Some(&g), 0, 1).unwrap());
        assert_eq!(c.system_tool_groups[0].item_ids, vec![id.clone(), "sys-regedit".to_string()]);
        c.update_subgroup(&scope, &g, Some("运维"), Some(true)).unwrap();
        assert!(c.system_tool_groups[0].collapsed);
        c.set_pinned(&id, true);
        c.delete_subgroup(&scope, &g).unwrap();
        assert!(c.system_tool_groups.is_empty() && c.custom_system_tools.len() == 2, "group gone, tools kept");
        // Delete a custom tool: pins + groups pruned; built-ins can't be deleted.
        let g2 = c.add_subgroup(&scope, "X").unwrap();
        c.move_item_to_subgroup(&scope, &id, Some(&g2)).unwrap();
        c.delete_custom_system_tool(&id).unwrap();
        assert!(c.pinned_app_ids.is_empty() && c.system_tool_groups[0].item_ids.is_empty());
        assert!(c.delete_custom_system_tool("sys-regedit").is_err());
        // Sanitize drops group refs to deleted custom tools.
        c.system_tool_groups[0].item_ids = vec!["sys-custom-dead".into(), "sys-wt".into(), id2.clone()];
        let c = c.sanitized();
        assert_eq!(c.system_tool_groups[0].item_ids, vec!["sys-wt".to_string(), id2]);
    }

    #[test]
    fn dropped_files_become_custom_tools_deduped_by_path() {
        let mut c = DrawerConfig::default();
        let paths = [PathBuf::from(r"C:\Tools\Sysinternals\procexp64.exe"), PathBuf::from(r"D:\scripts\clean.ps1"), PathBuf::from(r"c:\tools\sysinternals\PROCEXP64.EXE")];
        assert_eq!(c.add_tools_from_paths(&paths).unwrap(), 2);
        let names: Vec<&str> = c.custom_system_tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["procexp64", "clean"]);
        assert_eq!(c.add_tools_from_paths(&paths[..1]).unwrap(), 0);
    }

    #[test]
    fn reorder_moves_and_clamps() {
        let mut v = vec![1, 2, 3, 4];
        assert!(reorder(&mut v, 0, 2));
        assert_eq!(v, [2, 3, 1, 4]);
        assert!(reorder(&mut v, 0, 99), "clamped to the end");
        assert_eq!(v, [3, 1, 4, 2]);
        assert!(!reorder(&mut v, 3, 99), "already last");
        assert!(!reorder(&mut v, 9, 0));
        assert!(!reorder(&mut v, 1, 1));
        assert!(!reorder(&mut Vec::<i32>::new(), 0, 0));
    }

    #[test]
    fn player_config_is_backward_compatible_and_sanitized() {
        // A v2-era config (no `player`) keeps every existing field and gets the defaults.
        let old = r#"{"version":1,"edge":"Top","pinnedAppIds":["a"],"customSystemTools":[{"id":"sys-custom-0000abcd","name":"T","target":"C:\\tools\\t.exe"}],"categories":[{"id":"dev","name":"开发","icon":"code","appIds":["x"]}]}"#;
        let c: DrawerConfig = serde_json::from_str(old).unwrap();
        let c = c.sanitized();
        assert_eq!(c.edge, DrawerEdge::Top);
        assert_eq!(c.pinned_app_ids, vec!["a".to_string()]);
        assert_eq!(c.custom_system_tools.len(), 1);
        assert_eq!(c.categories[0].app_ids, vec!["x".to_string()]);
        assert_eq!(c.player, PlayerConfig::default());
        assert!(c.player.enabled && c.player.hotkeys_enabled && c.player.resume_position);
        assert_eq!(c.player.edge, DrawerEdge::Right, "opposite the drawer's default Left");
        assert_eq!(c.player.edge_offset_pct, 50.0);
        assert_eq!(c.player.size_preset, PlayerSizePreset::Standard);
        // Partial player object + out-of-range values are repaired.
        let partial = r#"{"player":{"edge":"Top","edgeOffsetPct":180.5,"sizePreset":"wide","customWidth":5,"customHeight":99999}}"#;
        let c = serde_json::from_str::<DrawerConfig>(partial).unwrap().sanitized();
        assert_eq!(c.player.edge, DrawerEdge::Top);
        assert_eq!(c.player.edge_offset_pct, 100.0);
        assert_eq!(c.player.size_preset, PlayerSizePreset::Wide);
        assert_eq!(c.player.custom_width, Some(PLAYER_MIN_W));
        assert_eq!(c.player.custom_height, Some(PLAYER_MAX_H));
        assert!(c.player.enabled, "missing fields default");
        // Wire format: camelCase fields, snake_case preset.
        let json = serde_json::to_value(PlayerConfig { size_preset: PlayerSizePreset::Compact, ..Default::default() }).unwrap();
        assert_eq!(json["sizePreset"], "compact");
        assert_eq!(json["edgeOffsetPct"], 50.0);
        assert!(json.get("dockWithDrawer").is_none(), "v3.1-Polish 1 retired docking");
        // A v3.1 config that still carries the retired key loads cleanly.
        let legacy = r#"{"player":{"dockWithDrawer":false,"edge":"Left","customHeight":96}}"#;
        let c = serde_json::from_str::<DrawerConfig>(legacy).unwrap().sanitized();
        assert_eq!(c.player.edge, DrawerEdge::Left);
        assert_eq!(c.player.custom_height, Some(PLAYER_MIN_H), "old 96 px minimum is lifted to 128");
        assert_eq!(json["customWidth"], serde_json::Value::Null);
        assert_eq!(PlayerSizePreset::Compact.width(), 280);
        assert_eq!(PlayerSizePreset::Standard.width(), 340);
        // v3.1-Polish 2: floating + context-menu switch default sensibly on old configs.
        let c = serde_json::from_str::<DrawerConfig>(legacy).unwrap().sanitized();
        assert!(!c.player.floating, "existing users stay magnetically docked");
        assert_eq!((c.player.float_x, c.player.float_y), (None, None));
        assert!(c.player.float_always_on_top && c.player.show_in_context_menu);
        let fl = r#"{"player":{"floating":true,"floatX":-1200,"floatY":340,"floatAlwaysOnTop":false,"showInContextMenu":false}}"#;
        let c = serde_json::from_str::<DrawerConfig>(fl).unwrap().sanitized();
        assert!(c.player.floating && !c.player.float_always_on_top && !c.player.show_in_context_menu);
        assert_eq!((c.player.float_x, c.player.float_y), (Some(-1200), Some(340)));
        assert_eq!(json["floating"], false);
        assert_eq!(json["showInContextMenu"], true);
        assert_eq!(json["floatAlwaysOnTop"], true);
        assert_eq!(PlayerSizePreset::Wide.width(), 440);
        assert_eq!(clamp_offset_pct(f32::NAN), 50.0);
        assert_eq!(clamp_offset_pct(-3.0), 0.0);
        // Round-trip through an atomic save keeps the player block.
        let path = temp("player-cfg");
        let mut c = DrawerConfig::default();
        c.player.edge_offset_pct = 25.0;
        c.player.custom_width = Some(400);
        c.save(&path).unwrap();
        let (back, from) = DrawerConfig::load(&path);
        assert_eq!(from, LoadedFrom::Primary);
        assert_eq!(back.player, c.player);
        cleanup(&path);
    }

    #[test]
    fn taskbar_bar_config_is_backward_compatible() {
        // An older config without `taskbarBar` loads the v3.2 defaults.
        let old: DrawerConfig = serde_json::from_str(r#"{"version":1,"edge":"Left","player":{"enabled":true}}"#).unwrap();
        assert_eq!(old.taskbar_bar, TaskbarBarConfig { enabled: true, anchor: TaskbarAnchor::Left, offset_px: 12, ..TaskbarBarConfig::default() });
        // Partial object: missing fields default; anchor is snake_case.
        let part: DrawerConfig = serde_json::from_str(r#"{"taskbarBar":{"anchor":"right"}}"#).unwrap();
        assert_eq!(part.taskbar_bar, TaskbarBarConfig { enabled: true, anchor: TaskbarAnchor::Right, offset_px: 12, ..TaskbarBarConfig::default() });
        // Out-of-range offsets clamp on load.
        let wild: DrawerConfig = serde_json::from_str(r#"{"taskbarBar":{"enabled":false,"offsetPx":99999}}"#).unwrap();
        let wild = wild.sanitized();
        assert_eq!((wild.taskbar_bar.enabled, wild.taskbar_bar.offset_px), (false, TASKBAR_BAR_MAX_OFFSET));
        let neg: DrawerConfig = serde_json::from_str(r#"{"taskbarBar":{"offsetPx":-40}}"#).unwrap();
        assert_eq!(neg.sanitized().taskbar_bar.offset_px, 0);
        // Round trip keeps camelCase keys.
        let json = serde_json::to_string(&DrawerConfig::default()).unwrap();
        assert!(json.contains(r#""taskbarBar":{"enabled":true,"anchor":"left","offsetPx":12,"mode":"full_replace","trayMarginPx":0,"customClock":true,"clockShowSeconds":false}"#), "{json}");
    }

    #[test]
    fn last_category_defaults_to_favorites_and_loads_old_configs() {
        assert_eq!(DrawerConfig::default().last_category, "pinned");
        let old: DrawerConfig = serde_json::from_str(r#"{"version":1,"edge":"Left"}"#).unwrap();
        assert_eq!(old.last_category, "pinned");
        let kept: DrawerConfig = serde_json::from_str(r#"{"lastCategory":"games"}"#).unwrap();
        assert_eq!(kept.sanitized().last_category, "games");
        let blank: DrawerConfig = serde_json::from_str(r#"{"lastCategory":"  "}"#).unwrap();
        assert_eq!(blank.sanitized().last_category, "pinned");
        assert!(serde_json::to_string(&DrawerConfig::default()).unwrap().contains(r#""lastCategory":"pinned""#));
    }

    #[test]
    fn v4_2_explorer_double_click_up_defaults_on_and_loads_v4_1_configs() {
        assert!(DrawerConfig::default().explorer_double_click_up);
        // A v4.1 file (holiday regions, no v4.2 fields) deserializes cleanly.
        let v41: DrawerConfig = serde_json::from_str(r#"{"version":1,"edge":"Left","winKeyDrawer":true,"hideDesktopIcons":true,"calendarHolidayRegions":["CN","JP"],"taskbarPinnedAppIds":["a"]}"#).unwrap();
        assert!(v41.explorer_double_click_up, "absent = on");
        assert!(v41.hide_desktop_icons && v41.calendar_holiday_regions == ["CN", "JP"]);
        let off: DrawerConfig = serde_json::from_str(r#"{"explorerDoubleClickUp":false}"#).unwrap();
        assert!(!off.explorer_double_click_up);
        let json = serde_json::to_string(&off).unwrap();
        assert!(json.contains(r#""explorerDoubleClickUp":false"#));
        assert_eq!(serde_json::from_str::<DrawerConfig>(&json).unwrap(), off);
    }

    #[test]
    fn v4_2_step2_triggers_default_on_and_load_legacy_configs() {
        let d = DrawerConfig::default();
        assert!(d.double_tap_ctrl_drawer && d.quick_look_enabled);
        // A v4.2-Step 1 file with the legacy Left-Win fields.
        let old: DrawerConfig = serde_json::from_str(r#"{"version":1,"winKeyDrawer":false,"scancodeMapChangedBoot":1765000000,"explorerDoubleClickUp":false}"#).unwrap();
        assert!(old.double_tap_ctrl_drawer && old.quick_look_enabled, "absent = on");
        assert!(!old.win_key_drawer && old.scancode_map_changed_boot == Some(1_765_000_000) && !old.explorer_double_click_up, "legacy fields kept");
        let set: DrawerConfig = serde_json::from_str(r#"{"doubleTapCtrlDrawer":false,"quickLookEnabled":false}"#).unwrap();
        assert!(!set.double_tap_ctrl_drawer && !set.quick_look_enabled);
        let json = serde_json::to_string(&set).unwrap();
        assert!(json.contains(r#""doubleTapCtrlDrawer":false"#) && json.contains(r#""quickLookEnabled":false"#));
        assert_eq!(serde_json::from_str::<DrawerConfig>(&json).unwrap(), set);
    }

    #[test]
    fn v4_step1_switches_default_and_load_old_configs() {
        let d = DrawerConfig::default();
        assert!(d.win_key_drawer && !d.hide_desktop_icons);
        // A v3.4 file: Left Win on, icons untouched.
        let old: DrawerConfig = serde_json::from_str(r#"{"version":1,"edge":"Left","lastCategory":"games"}"#).unwrap();
        assert!(old.win_key_drawer, "winKeyDrawer defaults to true");
        assert!(!old.hide_desktop_icons, "hideDesktopIcons defaults to false");
        let set: DrawerConfig = serde_json::from_str(r#"{"winKeyDrawer":false,"hideDesktopIcons":true}"#).unwrap();
        assert!(!set.win_key_drawer && set.hide_desktop_icons);
        let json = serde_json::to_string(&set).unwrap();
        assert!(json.contains(r#""winKeyDrawer":false"#) && json.contains(r#""hideDesktopIcons":true"#));
        assert_eq!(serde_json::from_str::<DrawerConfig>(&json).unwrap(), set);
    }

    #[test]
    fn v4_1_clock_fields_load_v4_0_configs() {
        // A v4.0 config has neither field: custom clock on, seconds off.
        let old: DrawerConfig = serde_json::from_str(r#"{"taskbarBar":{"enabled":true,"anchor":"left","offsetPx":4,"mode":"companion","trayMarginPx":0}}"#).unwrap();
        assert!(old.taskbar_bar.custom_clock && !old.taskbar_bar.clock_show_seconds);
        assert_eq!(old.taskbar_bar.mode, TaskbarMode::Companion, "the rest is kept");
        let c: DrawerConfig = serde_json::from_str(r#"{"taskbarBar":{"customClock":false,"clockShowSeconds":true}}"#).unwrap();
        assert!(!c.taskbar_bar.custom_clock && c.taskbar_bar.clock_show_seconds);
        let back: DrawerConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.taskbar_bar, c.taskbar_bar);
    }

    #[test]
    fn v4_1_polish1_holiday_regions_default_and_sanitize() {
        // A v4.1 file has no field: China only.
        let old: DrawerConfig = serde_json::from_str(r#"{"taskbarBar":{"customClock":true}}"#).unwrap();
        assert_eq!(old.calendar_holiday_regions, vec!["CN"]);
        assert_eq!(DrawerConfig::default().calendar_holiday_regions, vec!["CN"]);
        assert_eq!(sanitize_holiday_regions::<&str>(&[]), Vec::<String>::new(), "[] = none, kept");
        assert_eq!(sanitize_holiday_regions(&["cn"]), vec!["CN"]);
        assert_eq!(sanitize_holiday_regions(&["JP"]), vec!["JP"]);
        assert_eq!(sanitize_holiday_regions(&["jp", " Cn ", "JP", "US", "xx"]), vec!["CN", "JP"], "dedup, case-insensitive, canonical order");
        assert_eq!(sanitize_holiday_regions(&["US"]), Vec::<String>::new());
        let c: DrawerConfig = serde_json::from_str(r#"{"calendarHolidayRegions":["jp","de","JP"]}"#).unwrap();
        let c = c.sanitized();
        assert_eq!(c.calendar_holiday_regions, vec!["JP"]);
        let empty: DrawerConfig = serde_json::from_str(r#"{"calendarHolidayRegions":[]}"#).unwrap();
        assert!(empty.sanitized().calendar_holiday_regions.is_empty(), "an explicit [] survives a reload");
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains(r#""calendarHolidayRegions":["JP"]"#));
    }

    #[test]
    fn v4_step2_taskbar_mode_and_margin_load_old_configs() {
        // Pre-v4-Step 2 file: FullReplace, no margin.
        let old: DrawerConfig = serde_json::from_str(r#"{"taskbarBar":{"enabled":true,"anchor":"left","offsetPx":12}}"#).unwrap();
        assert_eq!((old.taskbar_bar.mode, old.taskbar_bar.tray_margin_px), (TaskbarMode::FullReplace, 0));
        let c: DrawerConfig = serde_json::from_str(r#"{"taskbarBar":{"mode":"companion","trayMarginPx":999}}"#).unwrap();
        let c = c.sanitized();
        assert_eq!((c.taskbar_bar.mode, c.taskbar_bar.tray_margin_px), (TaskbarMode::Companion, TASKBAR_TRAY_MARGIN_MAX));
        let neg: DrawerConfig = serde_json::from_str(r#"{"taskbarBar":{"trayMarginPx":-3}}"#).unwrap();
        assert_eq!(neg.sanitized().taskbar_bar.tray_margin_px, 0);
        assert!(serde_json::from_str::<DrawerConfig>(r#"{"taskbarBar":{"mode":"bogus"}}"#).is_err());
    }

    #[test]
    fn v4_step2_taskbar_pins_seed_once_from_favorites() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let old: DrawerConfig = serde_json::from_str(r#"{"pinnedAppIds":["a","b","c","d","e","f","g","h"]}"#).unwrap();
        let mut c = old.sanitized();
        assert!(!c.taskbar_pinned_seeded && c.taskbar_pinned_app_ids.is_empty(), "load alone never seeds");
        assert!(c.seed_taskbar_pins());
        assert!(c.taskbar_pinned_seeded);
        assert_eq!(c.taskbar_pinned_app_ids, ids(&["a", "b", "c", "d", "e", "f"]));
        // Seeded once: emptying the taskbar pins sticks across loads.
        c.taskbar_pinned_app_ids.clear();
        let again: DrawerConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        let mut again = again.sanitized();
        assert!(!again.seed_taskbar_pins());
        assert!(again.taskbar_pinned_app_ids.is_empty());
        // Fewer favourites than the seed size; duplicates / blanks dropped.
        let mut few: DrawerConfig = serde_json::from_str(r#"{"pinnedAppIds":["x"]}"#).unwrap();
        assert!(few.seed_taskbar_pins());
        assert_eq!(few.taskbar_pinned_app_ids, ids(&["x"]));
        let dup: DrawerConfig = serde_json::from_str(r#"{"taskbarPinnedSeeded":true,"taskbarPinnedAppIds":["a","","a","b"]}"#).unwrap();
        assert_eq!(dup.sanitized().taskbar_pinned_app_ids, ids(&["a", "b"]));
    }

    #[test]
    fn v4_step2_set_and_reorder_taskbar_pins() {
        let mut c = DrawerConfig { taskbar_pinned_seeded: true, ..DrawerConfig::default() };
        assert!(c.set_taskbar_pinned("a", true));
        assert!(c.set_taskbar_pinned("b", true));
        assert!(c.set_taskbar_pinned("c", true));
        assert!(!c.set_taskbar_pinned("a", true), "already pinned");
        assert!(!c.set_taskbar_pinned("", true));
        assert_eq!(c.taskbar_pinned_app_ids, vec!["a", "b", "c"]);
        assert_eq!(c.reorder_taskbar_pinned(0, 2), Ok(true));
        assert_eq!(c.taskbar_pinned_app_ids, vec!["b", "c", "a"]);
        assert_eq!(c.reorder_taskbar_pinned(1, 99), Ok(true));
        assert_eq!(c.taskbar_pinned_app_ids, vec!["b", "a", "c"]);
        assert_eq!(c.reorder_taskbar_pinned(1, 1), Ok(false));
        assert!(c.reorder_taskbar_pinned(5, 0).is_err());
        assert!(c.set_taskbar_pinned("a", false));
        assert!(!c.set_taskbar_pinned("a", false));
        assert_eq!(c.taskbar_pinned_app_ids, vec!["b", "c"]);
    }

    #[test]
    fn v4_step1b_scancode_marker_is_optional_and_round_trips() {
        let old: DrawerConfig = serde_json::from_str(r#"{"version":1,"winKeyDrawer":true,"hideDesktopIcons":true}"#).unwrap();
        assert_eq!(old.scancode_map_changed_boot, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("scancodeMapChangedBoot"), "absent when None");
        let set = DrawerConfig { scancode_map_changed_boot: Some(1_765_000_000), ..DrawerConfig::default() };
        let json = serde_json::to_string(&set).unwrap();
        assert!(json.contains(r#""scancodeMapChangedBoot":1765000000"#));
        assert_eq!(serde_json::from_str::<DrawerConfig>(&json).unwrap(), set);
    }

    #[test]
    fn entry_mode_maps_both_flags_and_never_locks_out() {
        assert_eq!(EntryMode::from_flags(true, false), EntryMode::Edge);
        assert_eq!(EntryMode::from_flags(false, true), EntryMode::Taskbar);
        assert_eq!(EntryMode::from_flags(true, true), EntryMode::Both);
        assert_eq!(EntryMode::from_flags(false, false), EntryMode::Edge, "safety fallback");
        for m in [EntryMode::Edge, EntryMode::Taskbar, EntryMode::Both] {
            let mut c = DrawerConfig::default();
            m.apply_to(&mut c);
            assert_eq!(EntryMode::from_flags(c.edge_trigger_enabled, c.taskbar_bar.enabled), m);
            assert!(c.edge_trigger_enabled || c.taskbar_bar.enabled);
        }
        assert_eq!(serde_json::from_str::<EntryMode>(r#""taskbar""#).unwrap(), EntryMode::Taskbar);
    }
}
