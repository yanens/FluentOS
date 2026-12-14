//! FluentOS — lean companion (Tauri v2): the edge-categorized `app-drawer`
//! launcher, the `context-overlay` Smart Capsule right-click menu and (v3.1)
//! the edge-docked `mini-player` for local audio / video, managed from a native
//! system tray icon. The Windows taskbar, desktop icons and Explorer are never
//! taken over.

pub mod app_key;
pub mod calendar_store;
pub mod asset_cache;
pub mod batch_rename;
pub mod quicklook;
pub mod context_actions;
pub mod i18n;
pub mod media_registry;
pub mod drawer_commands;
pub mod drawer_config;
pub mod overlay_commands;
pub mod player_commands;
pub mod player_state;
pub mod protocol;
pub mod state;
pub mod win32;

use drawer_config::{config_path, data_dir, DrawerConfig};
use state::Shared;
use std::sync::{Mutex, OnceLock};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use win32::app_drawer::{self, Trigger};
use win32::{app_catalog, icons, mouse_hook, shell_thread, sta::StaWorker};

const TRAY_OPEN: &str = "tray-open";
const TRAY_SETTINGS: &str = "tray-settings";
const TRAY_PAUSE: &str = "tray-pause";
const TRAY_DESKTOP_ICONS: &str = "tray-desktop-icons";
const TRAY_PLAYER: &str = "tray-player";
const TRAY_QUIT: &str = "tray-quit";

/// The tray's "暂停右键菜单" item (kept in sync with Settings).
static TRAY_PAUSE_ITEM: OnceLock<CheckMenuItem<tauri::Wry>> = OnceLock::new();
/// v4-Step 1: "隐藏桌面图标" (kept in sync with Settings and the Smart Capsule).
static TRAY_ICONS_ITEM: OnceLock<CheckMenuItem<tauri::Wry>> = OnceLock::new();

/// Text-bearing tray items, relabelled in place when the language changes.
struct TrayHandles {
    open: MenuItem<tauri::Wry>,
    settings: MenuItem<tauri::Wry>,
    player: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
    tray: tauri::tray::TrayIcon<tauri::Wry>,
}
static TRAY: OnceLock<TrayHandles> = OnceLock::new();

/// Relabels the tray menu + tooltip for `lang` (any thread).
/// The player's toggle hotkey changed (registered / fell back / turned off).
pub fn refresh_tray_player() {
    if let Some(h) = TRAY.get() {
        let _ = h.player.set_text(i18n::tray_player_text(i18n::current(), win32::mini_player::toggle_hotkey()));
    }
}

pub fn apply_tray_language(lang: i18n::Lang) {
    let t = i18n::tray_texts(lang);
    if let Some(h) = TRAY.get() {
        let _ = h.open.set_text(t.open);
        let _ = h.settings.set_text(t.settings);
        let _ = h.player.set_text(i18n::tray_player_text(lang, win32::mini_player::toggle_hotkey()));
        let _ = h.quit.set_text(t.quit);
        let _ = h.tray.set_tooltip(Some(t.tooltip));
    }
    if let Some(p) = TRAY_PAUSE_ITEM.get() {
        let _ = p.set_text(t.pause);
    }
    if let Some(i) = TRAY_ICONS_ITEM.get() {
        let _ = i.set_text(t.desktop_icons);
    }
}

/// Reflects the desktop-icon state in the tray menu (any thread).
pub fn sync_tray_desktop_icons(hidden: bool) {
    if let Some(item) = TRAY_ICONS_ITEM.get() {
        if item.is_checked().ok() != Some(hidden) {
            if let Err(e) = item.set_checked(hidden) {
                tracing::debug!("tray desktop-icons check sync failed: {e}");
            }
        }
    }
}

/// Reflects the right-click master switch in the tray menu (any thread).
pub fn sync_tray_pause(paused: bool) {
    if let Some(item) = TRAY_PAUSE_ITEM.get() {
        if item.is_checked().ok() != Some(paused) {
            if let Err(e) = item.set_checked(paused) {
                tracing::debug!("tray check sync failed: {e}");
            }
        }
    }
}

/// Process entry. Returns the exit code.
pub fn entry() -> i32 {
    // v4-Step 1b / v4.2-Step 2: the short-lived elevated legacy Scancode Map restore helper — before the
    // log (never truncate the running app's fluentos.log) and the
    // single-instance mutex (the app itself is running).
    for arg in std::env::args().skip(1) {
        if arg == win32::scancode_map::CLI_DISABLE {
            return win32::scancode_map::apply_registry_direct(false);
        }
    }
    init_logging("fluentos.log");
    win32::enable_per_monitor_v2();
    if !win32::acquire_single_instance() {
        tracing::info!("FluentOS is already running in this session");
        return 0;
    }
    run_app()
}

fn init_logging(file_name: &str) {
    use tracing_subscriber::fmt::writer::MakeWriterExt;
    use tracing_subscriber::EnvFilter;
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_target(false);
    let result = match std::fs::File::create(dir.join(file_name)) {
        Ok(f) => builder.with_writer(Mutex::new(f).and(std::io::stderr)).try_init(),
        Err(_) => builder.with_writer(std::io::stderr).try_init(),
    };
    if result.is_err() {
        eprintln!("fluentos: logging already initialised");
    }
}

fn run_app() -> i32 {
    let built = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("fluent-asset", |_ctx, req, responder| {
            // Disk reads (icons, media Range slices) on the blocking pool — never a UI thread.
            tauri::async_runtime::spawn_blocking(move || responder.respond(protocol::handle(&req)));
        })
        .invoke_handler(tauri::generate_handler![
            drawer_commands::get_drawer_state,
            drawer_commands::drawer_ready,
            drawer_commands::dismiss_drawer,
            drawer_commands::refresh_app_catalog,
            drawer_commands::launch_drawer_app,
            drawer_commands::reveal_drawer_app,
            drawer_commands::set_drawer_pinned_open,
            drawer_commands::set_drawer_active_category,
            drawer_commands::set_drawer_edge,
            drawer_commands::set_drawer_triggers,
            drawer_commands::set_taskbar_bar_config,
            drawer_commands::set_entry_mode,
            drawer_commands::set_desktop_icons_hidden,
            drawer_commands::set_explorer_double_click_up,
            drawer_commands::get_scancode_map_status,
            drawer_commands::set_scancode_map_enabled,
            drawer_commands::double_ctrl_toggle_drawer,
            drawer_commands::set_quick_look_enabled,
            drawer_commands::set_taskbar_mode,
            drawer_commands::set_taskbar_pinned,
            drawer_commands::reorder_taskbar_pinned,
            drawer_commands::system_power_action,
            drawer_commands::open_windows_settings,
            drawer_commands::get_win_hygiene_state,
            drawer_commands::set_win_hygiene_toggle,
            drawer_commands::reset_win_hygiene,
            drawer_commands::calendar_get_data,
            drawer_commands::calendar_upsert_event,
            drawer_commands::calendar_toggle_event,
            drawer_commands::calendar_delete_event,
            drawer_commands::open_notification_center,
            drawer_commands::open_focus_sessions,
            drawer_commands::set_clock_config,
            drawer_commands::set_calendar_holiday_regions,
            player_commands::player_save_library_nav,
            drawer_commands::set_app_pinned,
            drawer_commands::reorder_category_apps,
            drawer_commands::create_category,
            drawer_commands::update_category,
            drawer_commands::delete_category,
            drawer_commands::reorder_categories,
            drawer_commands::add_apps_to_category,
            drawer_commands::remove_app_from_category,
            drawer_commands::set_all_apps_sort,
            drawer_commands::remove_app_from_all,
            drawer_commands::upsert_custom_system_tool,
            drawer_commands::delete_custom_system_tool,
            drawer_commands::pick_system_tool_file,
            drawer_commands::create_subgroup,
            drawer_commands::update_subgroup,
            drawer_commands::delete_subgroup,
            drawer_commands::reorder_subgroups,
            drawer_commands::move_item_to_subgroup,
            drawer_commands::reorder_subgroup_items,
            drawer_commands::get_auto_start,
            drawer_commands::set_auto_start,
            drawer_commands::pick_program,
            drawer_commands::upsert_custom_action,
            drawer_commands::delete_custom_action,
            drawer_commands::get_archivers,
            drawer_commands::set_archive_config,
            drawer_commands::pick_archiver,
            drawer_commands::set_language,
            drawer_commands::pick_and_pin_folder,
            drawer_commands::pick_and_pin_file,
            drawer_commands::remove_pinned_resource,
            drawer_commands::reorder_pinned_resources,
            drawer_commands::open_pinned_resource,
            drawer_commands::reveal_pinned_resource,
            drawer_commands::open_resource_in_terminal,
            drawer_commands::open_resource_in_vscode,
            drawer_commands::copy_resource_path,
            overlay_commands::context_overlay_ready,
            overlay_commands::dismiss_context_overlay,
            overlay_commands::get_context_payload,
            overlay_commands::execute_context_action,
            overlay_commands::open_with_editor,
            overlay_commands::create_new_folder,
            overlay_commands::create_new_text_file,
            overlay_commands::get_context_settings,
            overlay_commands::set_context_settings,
            overlay_commands::reveal_job_output,
            overlay_commands::batch_rename_execute,
            overlay_commands::batch_rename_undo,
            overlay_commands::overlay_drag,
            overlay_commands::quicklook_step,
            overlay_commands::quicklook_action,
            player_commands::get_player_state,
            player_commands::player_ready,
            player_commands::set_player_content_height,
            player_commands::player_pointer_enter,
            player_commands::player_pointer_leave,
            player_commands::player_set_pinned,
            player_commands::player_set_window_mode,
            player_commands::player_restore_from_expanded,
            player_commands::player_update_config,
            player_commands::player_save_playback_state,
            player_commands::player_sync_taskbar,
            player_commands::player_add_paths,
            player_commands::player_pick_media_files,
            player_commands::player_pick_media_folder,
            player_commands::player_remove_track,
            player_commands::player_clear_queue,
            player_commands::player_reorder_tracks,
            player_commands::player_toggle_visibility,
            player_commands::player_drag,
            player_commands::player_set_library_open,
            player_commands::player_add_library_folder,
            player_commands::player_add_library_files,
            player_commands::player_remove_library_folder,
            player_commands::player_rescan_library,
            player_commands::player_remove_library_track,
            player_commands::player_reveal_track,
            player_commands::player_toggle_favorite,
            player_commands::player_create_playlist,
            player_commands::player_rename_playlist,
            player_commands::player_delete_playlist,
            player_commands::player_add_to_playlist,
            player_commands::player_remove_from_playlist,
            player_commands::player_play_collection,
            player_commands::player_enqueue_tracks,
        ])
        .setup(|app| {
            setup(app.handle()).map_err(|e| {
                tracing::error!("setup failed: {e}");
                Box::<dyn std::error::Error>::from(e)
            })
        })
        .build(tauri::generate_context!());

    match built {
        Ok(app) => {
            app.run(|_handle, event| {
                if let tauri::RunEvent::Exit = event {
                    player_state::flush();
                    if let Some(s) = state::get() {
                        s.shutdown();
                    }
                }
            });
            0
        }
        Err(e) => {
            tracing::error!("Tauri failed to start: {e}");
            1
        }
    }
}

fn setup(app: &tauri::AppHandle) -> Result<(), String> {
    let (mut config, from) = DrawerConfig::load(&config_path());
    let lang = i18n::resolve_language(config.language);
    i18n::set_current(lang);
    tracing::info!("language: setting {:?} -> {:?} (system UI {:?})", config.language, lang, i18n::system_lang());
    // First launch: seed Desktop / Downloads / Documents (existing folders only).
    let defaults: Vec<std::path::PathBuf> = [dirs::desktop_dir(), dirs::download_dir(), dirs::document_dir()].into_iter().flatten().collect();
    if config.seed_default_folders(&defaults) {
        match config.save(&config_path()) {
            Ok(()) => tracing::info!("resource drawer: seeded {} default folder(s)", config.pinned_folders.len()),
            Err(e) => tracing::warn!("could not save seeded folders: {e}"),
        }
    }
    tracing::info!("resource drawer: {} pinned folder(s), {} pinned file(s)", config.pinned_folders.len(), config.pinned_files.len());
    if config.seed_taskbar_pins() {
        match config.save(&config_path()) {
            Ok(()) => tracing::info!("taskbar: seeded {} pinned app(s) from the favourites", config.taskbar_pinned_app_ids.len()),
            Err(e) => tracing::warn!("could not save the seeded taskbar pins: {e}"),
        }
    }
    tracing::info!(
        "drawer config ({from:?}): edge {:?}, {} pinned, {} categories, {} custom app(s); context menu enabled={}",
        config.edge,
        config.pinned_app_ids.len(),
        config.categories.len(),
        config.custom_apps.len(),
        config.context_menu.enabled
    );
    icons::spawn_worker().map_err(|e| format!("icon worker: {e}"))?;
    let sta = StaWorker::spawn("fluent-sta", || Box::new(())).map_err(|e| format!("STA worker: {e}"))?;
    // The context STA and the hook's scope exist before the hook does.
    mouse_hook::set_intercept_explorer(config.context_menu.intercept_explorer);
    mouse_hook::set_double_click_up(config.explorer_double_click_up);
    mouse_hook::set_paused(!config.context_menu.enabled);
    if let Err(e) = win32::explorer_ctx::spawn() {
        tracing::error!("{e}; smart context menu falls back to the native menu");
    }
    let paused = !config.context_menu.enabled;
    // v4-Step 1: only re-hide icons the user chose to hide; never touch them otherwise.
    let icons_hidden = config.hide_desktop_icons;
    if icons_hidden {
        if let Err(e) = win32::desktop_icons::set_hidden(true) {
            tracing::info!("desktop icons not hidden at start-up: {e}");
        }
    }
    let resume = config.player.resume_position;
    tracing::info!(
        "mini-player config: enabled={}, {:?} edge @ {:.0}%, {:?}, custom={:?}x{:?}, hotkeys={}, resume={}",
        config.player.enabled,
        config.player.edge,
        config.player.edge_offset_pct,
        config.player.size_preset,
        config.player.custom_width,
        config.player.custom_height,
        config.player.hotkeys_enabled,
        resume
    );
    player_state::init(resume);
    state::install(Shared { app: app.clone(), sta, config: Mutex::new(config), shell_thread_id: Default::default(), taskbar_thread_id: Default::default() });
    // v3.2: the taskbar bar starts with the restored track (paused) before the player reports.
    player_commands::sync_taskbar_from_state();
    win32::jobs::init(app);
    // Shell thread first: it creates both acrylic backdrops the windows attach to.
    shell_thread::spawn().map_err(|e| format!("shell thread: {e}"))?;
    match win32::context_overlay::init(app) {
        Ok(()) => win32::explorer_ctx::log_installed_editors(),
        Err(e) => tracing::error!("context overlay unavailable: {e}"),
    }
    app_drawer::init(app)?;
    if let Err(e) = win32::mini_player::init(app) {
        tracing::error!("mini-player unavailable: {e}");
    }
    build_tray(app, paused, icons_hidden, lang).map_err(|e| format!("tray icon: {e}"))?;
    app_catalog::spawn_initial_scan();
    // Cheap file / registry checks, logged once (Settings re-detects on demand).
    tauri::async_runtime::spawn_blocking(|| {
        win32::archivers::log_detected();
        let _ = win32::system_tools::tools();
    });
    tracing::info!("FluentOS v4.2.0 ready: tray + app-drawer + context-overlay (Smart Capsule / Calendar / Batch Rename / QuickLook) + mini-player + native 4-edge taskbar & clock + job progress cards; Win keys native");
    Ok(())
}

fn build_tray(app: &tauri::AppHandle, paused: bool, icons_hidden: bool, lang: i18n::Lang) -> tauri::Result<()> {
    let t = i18n::tray_texts(lang);
    let open = MenuItem::with_id(app, TRAY_OPEN, t.open, true, None::<&str>)?;
    let settings = MenuItem::with_id(app, TRAY_SETTINGS, t.settings, true, None::<&str>)?;
    let pause = CheckMenuItem::with_id(app, TRAY_PAUSE, t.pause, true, paused, None::<&str>)?;
    let icons = CheckMenuItem::with_id(app, TRAY_DESKTOP_ICONS, t.desktop_icons, true, icons_hidden, None::<&str>)?;
    let player = MenuItem::with_id(app, TRAY_PLAYER, i18n::tray_player_text(lang, win32::mini_player::toggle_hotkey()), true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, TRAY_QUIT, t.quit, true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &player, &settings, &pause, &icons, &sep, &quit])?;
    let _ = TRAY_PAUSE_ITEM.set(pause.clone());
    let _ = TRAY_ICONS_ITEM.set(icons.clone());
    let mut builder = TrayIconBuilder::with_id("fluentos")
        .tooltip(t.tooltip)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            TRAY_OPEN => app_drawer::open(Trigger::Tray, None),
            TRAY_SETTINGS => app_drawer::open(Trigger::Settings, None),
            TRAY_PLAYER => win32::mini_player::toggle_visibility(),
            TRAY_PAUSE => {
                let pause = !mouse_hook::is_paused();
                let patch = win32::context_overlay::ContextSettingsPatch { enabled: Some(!pause), ..Default::default() };
                match win32::context_overlay::set_settings(patch) {
                    Ok(_) => tracing::info!("tray: right-click menu {}", if pause { "paused" } else { "resumed" }),
                    Err(e) => tracing::warn!("tray pause toggle failed: {e}"),
                }
            }
            TRAY_DESKTOP_ICONS => {
                let hide = win32::desktop_icons::is_visible();
                if let Err(e) = drawer_commands::set_desktop_icons(hide) {
                    tracing::info!("tray: desktop icons toggle failed: {e}");
                    // Undo the menu's own check flip.
                    sync_tray_desktop_icons(!win32::desktop_icons::is_visible());
                }
            }
            TRAY_QUIT => {
                tracing::info!("tray: quit");
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|_tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                app_drawer::toggle(Trigger::Tray);
            }
        });
    match app.default_window_icon() {
        Some(icon) => builder = builder.icon(icon.clone()),
        None => tracing::warn!("no default window icon; tray icon uses the system placeholder"),
    }
    let tray = builder.build(app)?;
    let _ = TRAY.set(TrayHandles { open, settings, player, quit, tray });
    tracing::info!("tray icon created (left-click toggles the drawer; menu: Open / Mini Player / Settings / Pause Right-Click Menu = {paused} / Hide Desktop Icons = {icons_hidden} / Quit)");
    Ok(())
}
