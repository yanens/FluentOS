//! IPC commands of the `app-drawer` window. Apps are referenced by catalog id
//! only — the WebView never hands executable paths to Rust.

use crate::drawer_config::{AllAppsSort, ArchiveConfig, CustomContextAction, DrawerConfig, DrawerEdge, EntryMode, RemovedFromAll, ResourceKind, SubGroupScope, TaskbarAnchor, TaskbarMode};
use crate::win32::power::{self, PowerAction};
use crate::win32::win_hygiene;
use crate::win32::resources;
use crate::win32::shell_ops::PickKind;
use crate::win32::archivers::{self, ArchiverKind, DetectedArchiver};
use crate::state;
use crate::win32::app_catalog::{self, CatalogStats};
use crate::win32::autostart;
use crate::win32::app_drawer::{self, DrawerState};
use crate::win32::scancode_map::{self, ScancodeMapStatus};

type CmdResult<T> = Result<T, String>;

fn shared() -> CmdResult<&'static state::Shared> {
    state::get().ok_or_else(|| crate::tr!("尚未初始化", "Not initialized yet"))
}

/// Applies a config edit, persists it and returns the new config.
fn edit<R>(f: impl FnOnce(&mut DrawerConfig) -> Result<R, String>) -> CmdResult<DrawerConfig> {
    shared()?.update_config(f).map(|(_, c)| c)
}

#[tauri::command]
pub async fn get_drawer_state() -> CmdResult<DrawerState> {
    Ok(app_drawer::current_state())
}

/// React rendered the `drawer-open` payload `token`: show the window now.
#[tauri::command]
pub async fn drawer_ready(token: u64) -> CmdResult<()> {
    app_drawer::present(token);
    Ok(())
}

#[tauri::command]
pub async fn dismiss_drawer() -> CmdResult<()> {
    app_drawer::dismiss("esc");
    Ok(())
}

/// ↻: re-scan; apps removed from 全部应用 come back (`restored` counts the
/// ones present in the new scan). Removed user-added apps stay deleted.
#[tauri::command]
pub async fn refresh_app_catalog() -> CmdResult<CatalogStats> {
    let shared = shared()?;
    let hidden = if shared.config().hidden_app_ids.is_empty() { Vec::new() } else { shared.update_config(|c| Ok(c.take_hidden_apps()))?.0 };
    let mut stats = app_catalog::refresh().await?;
    let catalog = app_catalog::snapshot();
    stats.restored = restored_count(&hidden, &catalog);
    if !hidden.is_empty() {
        tracing::info!("app catalog refresh: {} hidden app(s) un-hidden, {} back in the scan", hidden.len(), stats.restored);
    }
    Ok(stats)
}

/// Pure: how many previously hidden ids are in the refreshed catalog.
pub fn restored_count(hidden: &[String], catalog: &[app_catalog::CatalogApp]) -> usize {
    hidden.iter().filter(|id| catalog.iter().any(|a| &a.id == *id)).count()
}

/// 全部应用 sort order.
#[tauri::command]
pub async fn set_all_apps_sort(sort: AllAppsSort) -> CmdResult<DrawerState> {
    edit(|c| {
        c.all_apps_sort = sort;
        Ok(())
    })?;
    Ok(app_drawer::current_state())
}

/// 从全部应用中移除: reference only — never deletes a file. A scanned app is
/// hidden until ↻ refresh; a user-added one is removed for good.
#[tauri::command]
pub async fn remove_app_from_all(id: String) -> CmdResult<DrawerState> {
    let in_catalog = app_catalog::snapshot().iter().any(|a| a.id == id);
    let (outcome, _) = shared()?.update_config(|c| c.remove_app_from_all(&id, in_catalog))?;
    tracing::info!("全部应用: {id} removed ({})", if outcome == RemovedFromAll::Hidden { "hidden until refresh" } else { "custom entry deleted" });
    Ok(app_drawer::current_state())
}

/// Click / Enter: switch to its window, else launch. Shift+Enter: new instance.
#[tauri::command]
pub async fn launch_drawer_app(id: String, new_instance: Option<bool>, as_admin: Option<bool>) -> CmdResult<&'static str> {
    app_drawer::launch(&id, new_instance.unwrap_or(false), as_admin.unwrap_or(false)).await
}

#[tauri::command]
pub async fn reveal_drawer_app(id: String) -> CmdResult<()> {
    app_drawer::reveal(&id).await
}

#[tauri::command]
pub async fn set_drawer_pinned_open(pinned: bool) -> CmdResult<bool> {
    app_drawer::set_pinned_open(pinned);
    Ok(pinned)
}

/// The category React is showing (external drops are added there).
#[tauri::command]
pub async fn set_drawer_active_category(id: String) -> CmdResult<()> {
    app_drawer::set_active_category(&id);
    // v3.3: remember it across opens + restarts — written only on change.
    let id: String = id.chars().take(crate::drawer_config::MAX_CATEGORY_ID_LEN).collect();
    if !id.trim().is_empty() && shared()?.config().last_category != id {
        edit(|c| {
            c.last_category = id;
            Ok(())
        })?;
    }
    Ok(())
}

#[tauri::command]
pub async fn set_drawer_edge(edge: DrawerEdge) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| {
        c.edge = edge;
        Ok(())
    })?;
    tracing::info!("drawer edge -> {edge:?}");
    shared()?.post_shell(app_drawer::WM_APP_STRIP);
    if app_drawer::is_open() {
        app_drawer::open(app_drawer::Trigger::Refresh, None);
    }
    Ok(cfg)
}

/// v3.2 taskbar bar settings (Settings switch; the bar's own menu / Alt-drag
/// persist through `taskbar_bar` directly). Returns the whole config.
#[tauri::command]
pub async fn set_taskbar_bar_config(enabled: Option<bool>, anchor: Option<TaskbarAnchor>, offset_px: Option<i32>) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| {
        let t = &mut c.taskbar_bar;
        if let Some(e) = enabled {
            t.enabled = e;
        }
        if let Some(a) = anchor {
            t.anchor = a;
        }
        if let Some(o) = offset_px {
            t.offset_px = o;
        }
        t.sanitize();
        Ok(())
    })?;
    let t = cfg.taskbar_bar;
    tracing::info!("taskbar bar config: enabled={} {:?} +{} px", t.enabled, t.anchor, t.offset_px);
    crate::win32::taskbar_bar::on_config_changed(&cfg);
    Ok(cfg)
}

/// v4-Step 2: Full replacement surface vs. the compact companion bar.
#[tauri::command]
pub async fn set_taskbar_mode(mode: TaskbarMode) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| {
        c.taskbar_bar.mode = mode;
        Ok(())
    })?;
    tracing::info!("taskbar mode -> {mode:?} (Settings)");
    crate::win32::taskbar_bar::on_config_changed(&cfg);
    Ok(cfg)
}

/// v4-Step 2: drawer tile menu "Pin to taskbar / Unpin from taskbar".
#[tauri::command]
pub async fn set_taskbar_pinned(app_id: String, pinned: bool) -> CmdResult<DrawerConfig> {
    if app_id.trim().is_empty() {
        return Err(crate::tr!("缺少应用", "No app given"));
    }
    let cfg = edit(|c| {
        c.set_taskbar_pinned(&app_id, pinned);
        Ok(())
    })?;
    tracing::info!("taskbar pin {app_id}: {pinned} ({} pinned)", cfg.taskbar_pinned_app_ids.len());
    crate::win32::taskbar_bar::on_config_changed(&cfg);
    Ok(cfg)
}

#[tauri::command]
pub async fn reorder_taskbar_pinned(from: usize, to: usize) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| c.reorder_taskbar_pinned(from, to).map(|_| ()))?;
    crate::win32::taskbar_bar::on_config_changed(&cfg);
    Ok(cfg)
}

/// v4-Step 2: the drawer footer's power popover (Restart / Shut down were
/// confirmed twice in the UI). The drawer closes first.
#[tauri::command]
pub async fn system_power_action(action: PowerAction) -> CmdResult<()> {
    app_drawer::dismiss("power");
    tauri::async_runtime::spawn_blocking(move || {
        // Let the drawer hide before the screen locks / the machine sleeps.
        std::thread::sleep(std::time::Duration::from_millis(120));
        power::perform(action)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// v4-Step 2: the drawer footer's Windows Settings button (`ms-settings:`).
#[tauri::command]
pub async fn open_windows_settings() -> CmdResult<()> {
    shared()?.sta.post(Box::new(|| {
        if !crate::win32::shell_ops::shell_open("ms-settings:", None, None, false) {
            tracing::warn!("could not open Windows Settings");
        }
    }));
    app_drawer::dismiss("windows settings");
    Ok(())
}

/// v4.1: the calendar flyout's events + the optional `holidays.json` overrides.
#[tauri::command]
pub async fn calendar_get_data() -> CmdResult<crate::calendar_store::CalendarData> {
    tauri::async_runtime::spawn_blocking(crate::calendar_store::get_data).await.map_err(|e| e.to_string())
}

/// v4.1: add (empty / unknown id) or update an event; returns every event.
#[tauri::command]
pub async fn calendar_upsert_event(event: crate::calendar_store::CalendarEvent) -> CmdResult<Vec<crate::calendar_store::CalendarEvent>> {
    tauri::async_runtime::spawn_blocking(move || crate::calendar_store::upsert_event(event)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn calendar_toggle_event(id: String, done: bool) -> CmdResult<Vec<crate::calendar_store::CalendarEvent>> {
    tauri::async_runtime::spawn_blocking(move || crate::calendar_store::toggle_event(&id, done)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn calendar_delete_event(id: String) -> CmdResult<Vec<crate::calendar_store::CalendarEvent>> {
    tauri::async_runtime::spawn_blocking(move || crate::calendar_store::delete_event(&id)).await.map_err(|e| e.to_string())?
}

/// v4.1: the flyout's footer button — hide it, then the native `Win+N`.
#[tauri::command]
pub async fn open_notification_center() -> CmdResult<()> {
    crate::win32::context_overlay::open_notification_center();
    Ok(())
}

/// v4.1-Polish 4: the flyout's Focus button — hide it, then Windows Clock's
/// Focus sessions.
#[tauri::command]
pub async fn open_focus_sessions() -> CmdResult<()> {
    crate::win32::context_overlay::open_focus_sessions();
    Ok(())
}

/// v4.1: Settings "Custom clock & calendar" / "Show seconds" (either may be omitted).
#[tauri::command]
pub async fn set_clock_config(custom_clock: Option<bool>, show_seconds: Option<bool>) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| {
        if let Some(v) = custom_clock {
            c.taskbar_bar.custom_clock = v;
        }
        if let Some(v) = show_seconds {
            c.taskbar_bar.clock_show_seconds = v;
        }
        Ok(())
    })?;
    tracing::info!("clock config -> custom {} / seconds {} (Settings)", cfg.taskbar_bar.custom_clock, cfg.taskbar_bar.clock_show_seconds);
    crate::win32::taskbar_bar::on_config_changed(&cfg);
    Ok(cfg)
}

/// v4.1-Polish 1: built-in holiday regions (`CN` / `JP`, `[]` = none),
/// from Settings or the calendar header; an open calendar follows.
#[tauri::command]
pub async fn set_calendar_holiday_regions(regions: Vec<String>) -> CmdResult<DrawerConfig> {
    let clean = crate::drawer_config::sanitize_holiday_regions(&regions);
    let cfg = edit(|c| {
        c.calendar_holiday_regions = clean.clone();
        Ok(())
    })?;
    tracing::info!("calendar holiday regions -> {:?}", cfg.calendar_holiday_regions);
    crate::win32::context_overlay::push_calendar_regions(&cfg.calendar_holiday_regions);
    Ok(cfg)
}

/// v4-Step 3: the live state of the four HKCU Windows UI hygiene toggles.
#[tauri::command]
pub async fn get_win_hygiene_state() -> CmdResult<win_hygiene::WinHygieneState> {
    tauri::async_runtime::spawn_blocking(win_hygiene::read_state).await.map_err(|e| e.to_string())
}

/// v4-Step 3: turns one hygiene toggle on / off (HKCU only, never restarts Explorer).
#[tauri::command]
pub async fn set_win_hygiene_toggle(key: win_hygiene::HygieneKey, enabled: bool) -> CmdResult<win_hygiene::WinHygieneState> {
    tauri::async_runtime::spawn_blocking(move || win_hygiene::set_toggle(key, enabled)).await.map_err(|e| e.to_string())?
}

/// v4-Step 3: every hygiene toggle back to the Windows defaults.
#[tauri::command]
pub async fn reset_win_hygiene() -> CmdResult<win_hygiene::WinHygieneState> {
    tauri::async_runtime::spawn_blocking(win_hygiene::reset_all).await.map_err(|e| e.to_string())?
}

/// v3.3: the 3-way entry mode (edge strips / taskbar bar / both), atomically.
#[tauri::command]
pub async fn set_entry_mode(mode: EntryMode) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| {
        mode.apply_to(c);
        Ok(())
    })?;
    tracing::info!("entry mode -> {mode:?} (edge strips {}, taskbar bar {})", cfg.edge_trigger_enabled, cfg.taskbar_bar.enabled);
    let s = shared()?;
    s.post_shell(app_drawer::WM_APP_STRIP);
    s.post_shell(crate::win32::mini_player::WM_APP_PILL);
    crate::win32::taskbar_bar::on_config_changed(&cfg);
    Ok(cfg)
}

#[tauri::command]
pub async fn set_drawer_triggers(edge_trigger_enabled: Option<bool>, hotkey_enabled: Option<bool>, double_tap_ctrl_drawer: Option<bool>) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| {
        if let Some(e) = edge_trigger_enabled {
            c.edge_trigger_enabled = e;
        }
        if let Some(h) = hotkey_enabled {
            c.hotkey_enabled = h;
        }
        if let Some(d) = double_tap_ctrl_drawer {
            c.double_tap_ctrl_drawer = d;
        }
        Ok(())
    })?;
    if let Some(d) = double_tap_ctrl_drawer {
        tracing::info!("double-tap Left Ctrl drawer -> {d}");
        crate::win32::kbd_hook::set_double_ctrl(d);
    }
    let s = shared()?;
    if edge_trigger_enabled.is_some() {
        s.post_shell(app_drawer::WM_APP_STRIP);
        s.post_shell(crate::win32::mini_player::WM_APP_PILL);
    }
    if hotkey_enabled.is_some() {
        s.post_shell(app_drawer::WM_APP_HOTKEY);
    }
    Ok(cfg)
}

/// v4-Step 1: hides / shows the native desktop icons, persists the choice and
/// syncs the tray check + an open drawer (Settings, tray and Smart Capsule).
pub fn set_desktop_icons(hidden: bool) -> CmdResult<DrawerConfig> {
    let now = crate::win32::desktop_icons::set_hidden(hidden)?;
    let cfg = edit(|c| {
        c.hide_desktop_icons = now;
        Ok(())
    })?;
    crate::sync_tray_desktop_icons(now);
    app_drawer::notify_config_changed();
    Ok(cfg)
}

/// v4.2-Step 1: Settings → File Explorer → double-click blank space goes up.
#[tauri::command]
pub async fn set_explorer_double_click_up(enabled: bool) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| {
        c.explorer_double_click_up = enabled;
        Ok(())
    })?;
    crate::win32::mouse_hook::set_double_click_up(enabled);
    tracing::info!("explorer double-click up -> {enabled}");
    app_drawer::notify_config_changed();
    Ok(cfg)
}

#[tauri::command]
pub async fn set_desktop_icons_hidden(hidden: bool) -> CmdResult<DrawerConfig> {
    set_desktop_icons(hidden)
}

/// v4.2-Step 2: the drawer page saw a double-tap Left Ctrl while it had
/// focus (the hook sees it too; `toggle_from_shortcut` debounces 150 ms).
#[tauri::command]
pub async fn double_ctrl_toggle_drawer() -> CmdResult<()> {
    if crate::win32::kbd_hook::is_double_ctrl_enabled() {
        app_drawer::toggle_from_shortcut("double-tap Ctrl (drawer page)");
    }
    Ok(())
}

/// v4.2-Step 2: Settings → File Explorer → Spacebar QuickLook.
#[tauri::command]
pub async fn set_quick_look_enabled(enabled: bool) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| {
        c.quick_look_enabled = enabled;
        Ok(())
    })?;
    crate::win32::kbd_hook::set_quick_look(enabled);
    if !enabled && crate::win32::context_overlay::is_quicklook_open() {
        crate::win32::context_overlay::dismiss("quicklook off");
    }
    tracing::info!("Spacebar QuickLook -> {enabled}");
    app_drawer::notify_config_changed();
    Ok(cfg)
}

/// Legacy `LWin → F24` Scancode Map status (v4.2-Step 2: recovery banner only).
fn scancode_status() -> CmdResult<ScancodeMapStatus> {
    let marker = shared()?.config().scancode_map_changed_boot;
    Ok(scancode_map::resolve_status(scancode_map::read_registry_state(), crate::win32::kbd_hook::has_seen_f24(), marker, scancode_map::current_boot_sec()))
}

#[tauri::command]
pub async fn get_scancode_map_status() -> CmdResult<ScancodeMapStatus> {
    scancode_status()
}

/// v4.2-Step 2 (Route A): restore-only. One UAC prompt (elevated
/// `--scancode-map=disable` helper) removes a legacy `LWin → F24` map, then the
/// boot marker records the pending change until Windows restarts.
#[tauri::command]
pub async fn set_scancode_map_enabled(enabled: bool) -> CmdResult<ScancodeMapStatus> {
    if enabled {
        return Err(crate::tr!("左 Win 键已保持原生，不再提供映射", "The Left Win key stays native; the remap is no longer offered"));
    }
    let before = scancode_status()?;
    tauri::async_runtime::spawn_blocking(move || scancode_map::apply_via_uac(enabled)).await.map_err(|e| e.to_string())??;
    let marker = scancode_map::next_changed_boot(before, scancode_map::current_boot_sec());
    edit(|c| {
        c.scancode_map_changed_boot = marker;
        Ok(())
    })?;
    let now = scancode_status()?;
    tracing::info!("Left-Win Scancode Map -> {enabled}: {before:?} -> {now:?}");
    app_drawer::notify_config_changed();
    Ok(now)
}

#[tauri::command]
pub async fn set_app_pinned(id: String, pinned: bool) -> CmdResult<DrawerConfig> {
    edit(|c| {
        c.set_pinned(&id, pinned);
        Ok(())
    })
}

/// Reorders apps inside ★ 常用 (`"pinned"`) or a user category.
#[tauri::command]
pub async fn reorder_category_apps(category_id: String, from: usize, to: usize) -> CmdResult<DrawerConfig> {
    edit(|c| c.reorder_apps(&category_id, from, to))
}

#[tauri::command]
pub async fn create_category(name: String, icon: String) -> CmdResult<DrawerConfig> {
    edit(|c| c.add_category(&name, &icon))
}

#[tauri::command]
pub async fn update_category(id: String, name: Option<String>, icon: Option<String>) -> CmdResult<DrawerConfig> {
    edit(|c| c.update_category(&id, name.as_deref(), icon.as_deref()))
}

/// Deletes the category only — never touches apps on disk.
#[tauri::command]
pub async fn delete_category(id: String) -> CmdResult<DrawerConfig> {
    edit(|c| c.delete_category(&id))
}

#[tauri::command]
pub async fn reorder_categories(from: usize, to: usize) -> CmdResult<DrawerConfig> {
    edit(|c| {
        c.reorder_categories(from, to);
        Ok(())
    })
}

#[tauri::command]
pub async fn add_apps_to_category(category_id: String, app_ids: Vec<String>, subgroup_id: Option<String>) -> CmdResult<DrawerConfig> {
    edit(|c| c.add_apps(&category_id, &app_ids, subgroup_id.as_deref()))
}

// ───────────────────────────── sub-groups ─────────────────────────────
// `scope` = "folders" | "files" | <category id>. Deleting a sub-group never
// removes apps from the category and never unpins folders / files.

#[tauri::command]
pub async fn create_subgroup(scope: String, name: String) -> CmdResult<DrawerConfig> {
    edit(|c| c.add_subgroup(&SubGroupScope::parse(&scope), &name))
}

#[tauri::command]
pub async fn update_subgroup(scope: String, subgroup_id: String, name: Option<String>, collapsed: Option<bool>) -> CmdResult<DrawerConfig> {
    edit(|c| c.update_subgroup(&SubGroupScope::parse(&scope), &subgroup_id, name.as_deref(), collapsed))
}

#[tauri::command]
pub async fn delete_subgroup(scope: String, subgroup_id: String) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| c.delete_subgroup(&SubGroupScope::parse(&scope), &subgroup_id))?;
    tracing::info!("sub-group {subgroup_id} of {scope} deleted (items kept)");
    Ok(cfg)
}

#[tauri::command]
pub async fn reorder_subgroups(scope: String, from: usize, to: usize) -> CmdResult<DrawerConfig> {
    edit(|c| c.reorder_subgroups(&SubGroupScope::parse(&scope), from, to))
}

#[tauri::command]
pub async fn move_item_to_subgroup(scope: String, item_id: String, subgroup_id: Option<String>) -> CmdResult<DrawerConfig> {
    edit(|c| c.move_item_to_subgroup(&SubGroupScope::parse(&scope), &item_id, subgroup_id.as_deref()))
}

#[tauri::command]
pub async fn reorder_subgroup_items(scope: String, subgroup_id: Option<String>, from: usize, to: usize) -> CmdResult<DrawerConfig> {
    edit(|c| c.reorder_subgroup_items(&SubGroupScope::parse(&scope), subgroup_id.as_deref(), from, to))
}

// ───────────────────────────── 系统工具: custom tools ─────────────────────────────

/// Creates (`id` empty) or edits a custom system tool. `subgroup_id`:
/// `None` = keep, `""` = ungrouped, a group id = move there.
#[tauri::command]
pub async fn upsert_custom_system_tool(id: Option<String>, name: String, target: String, args: Option<String>, keywords: Option<Vec<String>>, subgroup_id: Option<String>) -> CmdResult<DrawerState> {
    let (id, _) = shared()?.update_config(|c| c.upsert_custom_system_tool(id.as_deref(), &name, &target, args.as_deref().unwrap_or(""), &keywords.unwrap_or_default(), subgroup_id.as_deref()))?;
    tracing::info!("系统工具: custom tool {id} saved");
    Ok(app_drawer::current_state())
}

/// Removes a custom tool from the drawer (never touches the disk).
#[tauri::command]
pub async fn delete_custom_system_tool(id: String) -> CmdResult<DrawerState> {
    edit(|c| c.delete_custom_system_tool(&id))?;
    tracing::info!("系统工具: custom tool {id} deleted (reference only)");
    Ok(app_drawer::current_state())
}

/// Native "浏览…" of the Add / Edit System Tool dialog. `None` = cancelled.
#[tauri::command]
pub async fn pick_system_tool_file() -> CmdResult<Option<String>> {
    app_drawer::pick_path(crate::tr!("选择系统工具或文件", "Select Tool or File"), PickKind::SystemTool).await
}

#[tauri::command]
pub async fn remove_app_from_category(category_id: String, app_id: String) -> CmdResult<DrawerConfig> {
    edit(|c| c.remove_app(&category_id, &app_id))
}

// ───────────────────────────── Settings ─────────────────────────────

/// 开机自启动: the HKCU Run value is the source of truth.
#[tauri::command]
pub async fn get_auto_start() -> CmdResult<bool> {
    Ok(autostart::is_enabled())
}

#[tauri::command]
pub async fn set_auto_start(enabled: bool) -> CmdResult<bool> {
    autostart::set_enabled(enabled)
}

/// Native "Browse…" for a custom action's program. `None` = cancelled.
#[tauri::command]
pub async fn pick_program() -> CmdResult<Option<String>> {
    app_drawer::pick_program(crate::tr!("选择要运行的程序", "Choose a program to run")).await
}

/// Adds (empty `id`) or edits a custom right-click action. The program must
/// exist; it only ever runs from the right-click menu, by id.
#[tauri::command]
pub async fn upsert_custom_action(action: CustomContextAction) -> CmdResult<DrawerConfig> {
    let exe = action.exe.trim().trim_matches('"').to_string();
    if !exe.is_empty() && !std::path::Path::new(&exe).is_file() {
        return Err(crate::tr!("找不到程序：{exe}", "Program not found: {exe}"));
    }
    let cfg = edit(|c| c.upsert_custom_action(action).map(|_| ()))?;
    tracing::info!("custom context actions: {}", cfg.context_menu.custom_actions.len());
    Ok(cfg)
}

#[tauri::command]
pub async fn delete_custom_action(id: String) -> CmdResult<DrawerConfig> {
    edit(|c| c.delete_custom_action(&id))
}

// ───────────────────────────── 压缩与解压 ─────────────────────────────

/// 内置引擎 + every archiver found on this PC (re-detected on each call).
#[tauri::command]
pub async fn get_archivers() -> CmdResult<Vec<DetectedArchiver>> {
    Ok(archivers::detect_archivers())
}

/// Default archiver + format. A custom program must exist and be a known CLI;
/// the format is kept as chosen (Compress falls back to .zip when unsupported).
#[tauri::command]
pub async fn set_archive_config(config: ArchiveConfig) -> CmdResult<DrawerConfig> {
    let mut next = config;
    next.custom_exe = match (next.provider, next.custom_exe.as_deref().map(str::trim).filter(|s| !s.is_empty())) {
        (ArchiverKind::Custom, Some(exe)) => Some(archivers::validate_custom(exe)?),
        (ArchiverKind::Custom, None) => return Err(crate::tr!("请先选择压缩软件程序", "Choose the archiver program first")),
        (_, other) => other.map(str::to_string),
    };
    let cfg = edit(|c| {
        c.context_menu.archive = next;
        Ok(())
    })?;
    let a = cfg.context_menu.archive.resolve();
    tracing::info!("archive settings: {:?} → {} ({:?})", cfg.context_menu.archive.provider, a.name, archivers::effective_format(a.cli, cfg.context_menu.archive.format));
    Ok(cfg)
}

/// Native "浏览..." for a custom archiver program. `None` = cancelled.
#[tauri::command]
pub async fn pick_archiver() -> CmdResult<Option<String>> {
    match app_drawer::pick_program(crate::tr!("选择压缩软件（7z.exe / NanaZipC.exe / bz.exe / WinRAR.exe）", "Choose an archiver (7z.exe / NanaZipC.exe / bz.exe / WinRAR.exe)")).await? {
        Some(p) => archivers::validate_custom(&p).map(Some),
        None => Ok(None),
    }
}

// ───────────────────────────── language ─────────────────────────────

/// Persists the language, applies it process-wide (tray, toasts, both
/// WebViews via `drawer-state` / the next capsule payload) and returns the config.
#[tauri::command]
pub async fn set_language(language: crate::i18n::LanguageSetting) -> CmdResult<DrawerConfig> {
    let cfg = edit(|c| {
        c.language = language;
        Ok(())
    })?;
    let lang = crate::i18n::resolve_language(language);
    crate::i18n::set_current(lang);
    crate::apply_tray_language(lang);
    tracing::info!("language: setting {language:?} -> {lang:?}");
    app_drawer::refresh();
    // The mini player re-labels live (no restart).
    if let Some(sh) = crate::state::get() {
        use tauri::Emitter;
        let _ = sh.app.emit_to(crate::win32::mini_player::PLAYER_LABEL, crate::win32::mini_player::EVT_LANG, lang);
    }
    Ok(cfg)
}

// ───────────────────────────── Resource Drawer ─────────────────────────────
// Resources are referenced by id only; unpinning never touches the disk.

fn resource_path(kind: ResourceKind, id: &str) -> CmdResult<String> {
    shared()?
        .config()
        .find_resource(kind, id)
        .map(|r| r.path.clone())
        .ok_or_else(|| crate::tr!("该项目已取消固定", "That item is no longer pinned"))
}

fn existing(path: String) -> CmdResult<String> {
    if std::path::Path::new(&path).exists() {
        Ok(path)
    } else {
        Err(crate::tr!("文件不存在：{path}", "Missing: {path}"))
    }
}

async fn pick_and_pin(kind: ResourceKind, subgroup_id: Option<String>) -> CmdResult<Option<DrawerState>> {
    let (title, pick) = match kind {
        ResourceKind::Folder => (crate::tr!("选择要固定的文件夹", "Choose a folder to pin"), PickKind::Folder),
        ResourceKind::File => (crate::tr!("选择要固定的文件", "Choose a file to pin"), PickKind::AnyFile),
    };
    let Some(path) = app_drawer::pick_path(title, pick).await? else { return Ok(None) };
    let scope = match kind {
        ResourceKind::Folder => SubGroupScope::Folders,
        ResourceKind::File => SubGroupScope::Files,
    };
    // Pin + (optionally) file into the sub-group in one atomic config edit.
    let ((id, added), _) = shared()?.update_config(|c| {
        let r = c.pin_resource(kind, &path)?;
        if let Some(sg) = subgroup_id.as_deref().filter(|s| !s.is_empty()) {
            c.move_item_to_subgroup(&scope, &r.0, Some(sg))?;
        }
        Ok(r)
    })?;
    tracing::info!("resource drawer: pinned {kind:?} {id} (new={added})");
    Ok(Some(app_drawer::current_state()))
}

#[tauri::command]
pub async fn pick_and_pin_folder(subgroup_id: Option<String>) -> CmdResult<Option<DrawerState>> {
    pick_and_pin(ResourceKind::Folder, subgroup_id).await
}

#[tauri::command]
pub async fn pick_and_pin_file(subgroup_id: Option<String>) -> CmdResult<Option<DrawerState>> {
    pick_and_pin(ResourceKind::File, subgroup_id).await
}

#[tauri::command]
pub async fn remove_pinned_resource(kind: ResourceKind, id: String) -> CmdResult<DrawerState> {
    edit(|c| c.remove_resource(kind, &id))?;
    Ok(app_drawer::current_state())
}

#[tauri::command]
pub async fn reorder_pinned_resources(kind: ResourceKind, from: usize, to: usize) -> CmdResult<DrawerState> {
    edit(|c| {
        c.reorder_resources(kind, from, to);
        Ok(())
    })?;
    Ok(app_drawer::current_state())
}

#[tauri::command]
pub async fn open_pinned_resource(kind: ResourceKind, id: String) -> CmdResult<()> {
    let path = existing(resource_path(kind, &id)?)?;
    resources::open(path);
    app_drawer::after_resource_open();
    Ok(())
}

#[tauri::command]
pub async fn reveal_pinned_resource(kind: ResourceKind, id: String) -> CmdResult<()> {
    let path = existing(resource_path(kind, &id)?)?;
    resources::reveal(path);
    app_drawer::after_resource_open();
    Ok(())
}

/// Windows Terminal in a pinned folder (a file opens in its folder).
#[tauri::command]
pub async fn open_resource_in_terminal(kind: ResourceKind, id: String) -> CmdResult<()> {
    let path = existing(resource_path(kind, &id)?)?;
    let p = std::path::Path::new(&path);
    let folder = if p.is_dir() { path.clone() } else { p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or(path.clone()) };
    resources::open_terminal(folder);
    app_drawer::after_resource_open();
    Ok(())
}

#[tauri::command]
pub async fn open_resource_in_vscode(kind: ResourceKind, id: String) -> CmdResult<()> {
    let path = existing(resource_path(kind, &id)?)?;
    let exe = crate::win32::context_overlay::vscode_exe().ok_or_else(|| crate::tr!("未找到 VS Code", "VS Code not found"))?;
    resources::open_vscode(exe.to_string_lossy().into_owned(), path);
    app_drawer::after_resource_open();
    Ok(())
}

/// Copies the Windows (or Unix-style) path; returns the toast text.
#[tauri::command]
pub async fn copy_resource_path(kind: ResourceKind, id: String, unix: bool) -> CmdResult<String> {
    let path = resource_path(kind, &id)?;
    let text = crate::context_actions::format_paths(&[path], unix);
    crate::win32::explorer_ctx::run(move || crate::win32::clipboard::copy_text_to_clipboard(&text)).await??;
    Ok(crate::tr!("已复制路径", "Path copied"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_counts_restored_hidden_apps() {
        let a = app_catalog::win32_app("A", r"C:\A\a.exe", None, None, None, None).unwrap();
        let b = app_catalog::win32_app("B", r"C:\B\b.exe", None, None, None, None).unwrap();
        // `a` is back in the scan; `gone` was uninstalled meanwhile.
        assert_eq!(restored_count(&[a.id.clone(), "gone".into()], &[a, b]), 1);
        assert_eq!(restored_count(&[], &[]), 0);
    }
}
