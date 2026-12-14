//! `fluent-shell`: the dedicated Win32 message-loop thread hosting
//! * a hidden top-level `FluentOSShellHost` window: shell-hook foreground
//!   notifications (fullscreen check — event driven, never polled), the global
//!   Alt+Space hotkey, topology changes (`WM_DISPLAYCHANGE`, `WM_DPICHANGED`,
//!   work-area `WM_SETTINGCHANGE`) and session unlock;
//! * the 4px `app-drawer` edge strip (+ its OLE `IDropTarget` for drag-reveal;
//!   the thread is an OLE STA), the `mini-player` edge pill (+ drop target),
//!   the six fixed player hotkeys and all three acrylic backdrops;
//! * the `WH_MOUSE_LL` right-click hook (low-level hooks need a pump).
//!
//! * starts `fluent-taskbar`, the thread of the v3.2 `FluentOSTaskbarBar`
//!   (a layered child of `Shell_TrayWnd`; see `taskbar_bar`).
//!
//! The native taskbar itself is never touched (hidden, resized or injected).

use crate::state;
use crate::win32::util::WideString;
use crate::win32::{acrylic, app_drawer, context_overlay, edge_drop, job_progress, kbd_hook, mini_player, mouse_hook, shell_ops, taskbar_bar};
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_DOWN, VK_LEFT, VK_RIGHT, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow, DestroyWindow, DispatchMessageW, GetMessageW, RegisterClassExW, RegisterShellHookWindow,
    RegisterWindowMessageW, TranslateMessage, MSG, SPI_SETWORKAREA, WM_DISPLAYCHANGE, WM_HOTKEY, WM_SETTINGCHANGE, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_POPUP,
};

const HOTKEY_PRIMARY: i32 = 0xF1;
const HOTKEY_FALLBACK: i32 = 0xF2;
pub const HOTKEY_PLAYER_PLAY_PAUSE: i32 = 0xF3;
pub const HOTKEY_PLAYER_PREV: i32 = 0xF4;
pub const HOTKEY_PLAYER_NEXT: i32 = 0xF5;
pub const HOTKEY_PLAYER_VOL_UP: i32 = 0xF6;
pub const HOTKEY_PLAYER_VOL_DOWN: i32 = 0xF7;
pub const HOTKEY_PLAYER_TOGGLE: i32 = 0xF8;
/// `(id, virtual key, label, action)` — all `Ctrl + Alt`. The show / tuck
/// toggle is registered separately ([`TOGGLE_COMBOS`]: M, falling back to K).
const PLAYER_HOTKEYS: [(i32, u32, &str, &str); 6] = [
    (HOTKEY_PLAYER_PLAY_PAUSE, 0x50, "Ctrl+Alt+P", "play_pause"),
    (HOTKEY_PLAYER_PREV, VK_LEFT.0 as u32, "Ctrl+Alt+Left", "prev"),
    (HOTKEY_PLAYER_NEXT, VK_RIGHT.0 as u32, "Ctrl+Alt+Right", "next"),
    (HOTKEY_PLAYER_VOL_UP, VK_UP.0 as u32, "Ctrl+Alt+Up", "vol_up"),
    (HOTKEY_PLAYER_VOL_DOWN, VK_DOWN.0 as u32, "Ctrl+Alt+Down", "vol_down"),
    (HOTKEY_PLAYER_TOGGLE, 0x4D, "Ctrl+Alt+M", "toggle"),
];
/// Show / tuck toggle: `Ctrl+Alt+M`, else `Ctrl+Alt+K` (like Alt+Space → Ctrl+Alt+Space).
pub const TOGGLE_COMBOS: [(u32, &str); 2] = [(0x4D, "Ctrl+Alt+M"), (0x4B, "Ctrl+Alt+K")];

/// Pure fallback choice: the first combo `try_register` accepts.
pub fn pick_toggle_combo(mut try_register: impl FnMut(u32) -> bool) -> Option<&'static str> {
    TOGGLE_COMBOS.iter().find(|(vk, _)| try_register(*vk)).map(|(_, label)| *label)
}
const HSHELL_WINDOWACTIVATED: usize = 4;
const HSHELL_RUDEAPPACTIVATED: usize = 0x8004;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_UNLOCK: usize = 0x8;
const WM_DPICHANGED: u32 = 0x02E0;

static MSG_SHELLHOOK: AtomicU32 = AtomicU32::new(0);

/// Foreground changed: one fullscreen check (never polled). Our own
/// fullscreen `mini-player` still parks the drawer strip and the capsule but is
/// never an "external game" for the player itself.
fn on_foreground_changed() {
    let fs = shell_ops::is_fullscreen_active();
    kbd_hook::set_fullscreen(fs);
    context_overlay::set_fullscreen(fs);
    app_drawer::set_fullscreen(fs);
    mini_player::set_external_fullscreen(mini_player::external_fullscreen(fs, mini_player::is_self_fullscreen()));
    taskbar_bar::on_foreground(fs);
}

/// Topology / work-area / unlock: re-place the strip and the pill, re-fit the card.
fn on_topology_changed() {
    app_drawer::place_strip();
    mini_player::on_topology_changed();
    taskbar_bar::request_place();
}

/// The player action of a hotkey id.
pub fn player_hotkey_action(id: i32) -> Option<&'static str> {
    PLAYER_HOTKEYS.iter().find(|h| h.0 == id).map(|h| h.3)
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg != 0 && msg == MSG_SHELLHOOK.load(Ordering::Relaxed) {
        if matches!(wparam.0, HSHELL_WINDOWACTIVATED | HSHELL_RUDEAPPACTIVATED) {
            on_foreground_changed();
        }
        return LRESULT(0);
    }
    match msg {
        WM_HOTKEY => {
            match player_hotkey_action(wparam.0 as i32) {
                Some(action) => mini_player::on_hotkey(action),
                None => app_drawer::on_hotkey(),
            }
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE => {
            // Lock / unlock: forget any half-seen Ctrl tap / Space press.
            kbd_hook::reset_state();
            if wparam.0 == WTS_SESSION_UNLOCK {
                tracing::info!("session unlocked; re-placing the edge strip + player pill");
                on_topology_changed();
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            on_topology_changed();
            LRESULT(0)
        }
        WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => {
            on_topology_changed();
            LRESULT(0)
        }
        // SAFETY: default processing.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Registers Alt+Space (fallback Ctrl+Alt+Space) when enabled; returns the label.
fn apply_hotkey(host: HWND, enabled: bool) -> Option<&'static str> {
    // SAFETY: hotkeys bound to our own window on its thread.
    unsafe {
        let _ = UnregisterHotKey(Some(host), HOTKEY_PRIMARY);
        let _ = UnregisterHotKey(Some(host), HOTKEY_FALLBACK);
        if !enabled {
            tracing::info!("drawer hotkey disabled");
            return None;
        }
        let space = u32::from(VK_SPACE.0);
        if RegisterHotKey(Some(host), HOTKEY_PRIMARY, MOD_ALT | MOD_NOREPEAT, space).is_ok() {
            tracing::info!("drawer hotkey: Alt+Space");
            Some("Alt+Space")
        } else if RegisterHotKey(Some(host), HOTKEY_FALLBACK, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, space).is_ok() {
            tracing::info!("drawer hotkey: Ctrl+Alt+Space (Alt+Space is taken)");
            Some("Ctrl+Alt+Space")
        } else {
            tracing::warn!("no drawer hotkey could be registered (Alt+Space and Ctrl+Alt+Space are taken); edge + tray still work");
            None
        }
    }
}

/// (Un)registers the player hotkeys: five fixed combos (one WARN per combo
/// another app holds) plus the show / tuck toggle with its `Ctrl+Alt+K`
/// fallback (INFO on fallback, WARN only when both are taken). Publishes the
/// active toggle label to the tray and Settings.
fn apply_player_hotkeys(host: HWND, enabled: bool) {
    let label = register_player_hotkeys(host, enabled);
    mini_player::set_toggle_hotkey(label);
    crate::refresh_tray_player();
}

fn register_player_hotkeys(host: HWND, enabled: bool) -> Option<&'static str> {
    // SAFETY: hotkeys bound to our own window on its thread.
    unsafe {
        for (id, ..) in PLAYER_HOTKEYS {
            let _ = UnregisterHotKey(Some(host), id);
        }
    }
    if !enabled {
        tracing::info!("player hotkeys off");
        return None;
    }
    let mods: HOT_KEY_MODIFIERS = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
    let mut ok = Vec::new();
    for (id, vk, label, _) in PLAYER_HOTKEYS.iter().filter(|h| h.0 != HOTKEY_PLAYER_TOGGLE) {
        // SAFETY: as above.
        if unsafe { RegisterHotKey(Some(host), *id, mods, *vk) }.is_ok() {
            ok.push(*label);
        } else {
            tracing::warn!("player hotkey {label} is taken by another app; use the player's buttons or media keys instead");
        }
    }
    // SAFETY: as above (same id; a failed attempt registers nothing).
    let toggle = pick_toggle_combo(|vk| unsafe { RegisterHotKey(Some(host), HOTKEY_PLAYER_TOGGLE, mods, vk) }.is_ok());
    match toggle {
        Some(l) if l == TOGGLE_COMBOS[0].1 => {}
        Some(l) => tracing::info!("player toggle: {} is taken by another app; using {l}", TOGGLE_COMBOS[0].1),
        None => tracing::warn!("player toggle: {} and {} are both taken; use the tray item or the edge pill", TOGGLE_COMBOS[0].1, TOGGLE_COMBOS[1].1),
    }
    if let Some(l) = toggle {
        ok.push(l);
    }
    tracing::info!("player hotkeys registered: {} of {} ({})", ok.len(), PLAYER_HOTKEYS.len(), ok.join(", "));
    toggle
}

fn player_hotkeys_wanted(cfg: &crate::drawer_config::DrawerConfig) -> bool {
    cfg.player.enabled && cfg.player.hotkeys_enabled
}

fn create_host() -> Option<HWND> {
    let class = WideString::new("FluentOSShellHost");
    // SAFETY: window creation on this thread; destroyed before the thread exits.
    unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| tracing::error!("GetModuleHandleW: {e}")).ok()?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_proc),
            hInstance: hinst.into(),
            lpszClassName: class.pcwstr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // Top-level (not HWND_MESSAGE) so it receives broadcasts; never shown.
        CreateWindowExW(WS_EX_TOOLWINDOW, class.pcwstr(), WideString::new("FluentOS Shell Host").pcwstr(), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst.into()), None)
            .map_err(|e| tracing::error!("shell host window: {e}"))
            .ok()
    }
}

/// Spawns the thread; returns once its message queue and windows exist.
pub fn spawn() -> std::io::Result<()> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    std::thread::Builder::new().name("fluent-shell".into()).spawn(move || run(ready_tx))?;
    let _ = ready_rx.recv();
    Ok(())
}

fn run(ready: std::sync::mpsc::Sender<()>) {
    let Some(shared) = state::get() else {
        tracing::error!("shell thread started before shared state");
        let _ = ready.send(());
        return;
    };
    // SAFETY: registered-message id is a process-global constant.
    unsafe { MSG_SHELLHOOK.store(RegisterWindowMessageW(WideString::new("SHELLHOOK").pcwstr()), Ordering::Relaxed) };
    // OLE STA for the strip's drop target; uninitialized last, after every window is gone.
    let ole = match edge_drop::OwnedOleInit::init() {
        Ok(g) => {
            tracing::info!("fluent-shell: OleInitialize OK");
            Some(g)
        }
        Err(e) => {
            tracing::error!("fluent-shell: OleInitialize failed: {e}; edge drag-reveal unavailable");
            None
        }
    };
    let Some(host) = create_host() else {
        let _ = ready.send(());
        return;
    };
    // SAFETY: registrations on our own window, undone below.
    let (shell_hook, wts) = unsafe {
        let hook = RegisterShellHookWindow(host).as_bool();
        if !hook {
            tracing::warn!("RegisterShellHookWindow failed (fullscreen detection limited to on-demand checks)");
        }
        (hook, WTSRegisterSessionNotification(host, NOTIFY_FOR_THIS_SESSION).is_ok())
    };
    let cfg = shared.config();
    app_drawer::set_hotkey_label(apply_hotkey(host, cfg.hotkey_enabled));
    apply_player_hotkeys(host, player_hotkeys_wanted(&cfg));
    let overlay_backdrop = acrylic::create_backdrop_window("overlay-backdrop");
    let drawer_backdrop = acrylic::create_backdrop_window("drawer-backdrop");
    let player_backdrop = acrylic::create_backdrop_window("player-backdrop");
    context_overlay::set_backdrop(overlay_backdrop.unwrap_or(0));
    app_drawer::set_backdrop(drawer_backdrop.unwrap_or(0));
    mini_player::set_backdrop(player_backdrop.unwrap_or(0));
    app_drawer::create_strip();
    let strip_drop = ole.as_ref().and(app_drawer::strip_hwnd()).and_then(edge_drop::register_strip);
    // The pill is created after the strip: topmost above it on a shared edge.
    mini_player::create_pill();
    let pill_drop = ole.as_ref().and(mini_player::pill_hwnd()).and_then(edge_drop::register_player_pill);
    // v3.2: the taskbar companion bar, embedded in Shell_TrayWnd on its own
    // `fluent-taskbar` thread (Explorer's input queue never touches this one).
    taskbar_bar::spawn(cfg.taskbar_bar);
    // v3.4: native Compress / Extract progress cards (hidden until a job runs).
    job_progress::create();
    let mouse = mouse_hook::install();
    // v4.2-Step 2: double-tap Left Ctrl / Spacebar QuickLook (hook only while one is on).
    kbd_hook::set_double_ctrl(cfg.double_tap_ctrl_drawer);
    kbd_hook::set_quick_look(cfg.quick_look_enabled);
    kbd_hook::attach_to_current_thread();
    // SAFETY: trivial query.
    shared.shell_thread_id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
    on_foreground_changed();
    let _ = ready.send(());

    let mut msg = MSG::default();
    loop {
        // SAFETY: standard pump; 0 = WM_QUIT, -1 = error.
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 <= 0 {
            break;
        }
        if msg.hwnd.0.is_null() {
            match msg.message {
                app_drawer::WM_APP_STRIP => {
                    app_drawer::place_strip();
                    continue;
                }
                app_drawer::WM_APP_HOTKEY => {
                    app_drawer::set_hotkey_label(apply_hotkey(host, shared.config().hotkey_enabled));
                    continue;
                }
                mini_player::WM_APP_PILL => {
                    mini_player::place_pill();
                    continue;
                }
                kbd_hook::WM_APP_KBD_HOOK => {
                    kbd_hook::sync();
                    continue;
                }
                kbd_hook::WM_APP_DOUBLE_CTRL => {
                    app_drawer::toggle_from_shortcut("double-tap Ctrl");
                    continue;
                }
                kbd_hook::WM_APP_QUICKLOOK_TOGGLE => {
                    context_overlay::quicklook_toggle(msg.lParam.0, msg.wParam.0 as isize);
                    continue;
                }
                job_progress::WM_APP_JOB_PROGRESS => {
                    job_progress::refresh();
                    continue;
                }
                mini_player::WM_APP_PLAYER_HOTKEYS => {
                    apply_player_hotkeys(host, player_hotkeys_wanted(&shared.config()));
                    continue;
                }
                _ => {}
            }
        }
        // SAFETY: dispatching a retrieved message.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    kbd_hook::uninstall();
    drop(mouse);
    // RevokeDragDrop strictly before DestroyWindow(strip / pill).
    drop(strip_drop);
    drop(pill_drop);
    app_drawer::destroy_strip();
    mini_player::destroy_pill();
    job_progress::destroy();
    context_overlay::set_backdrop(0);
    app_drawer::set_backdrop(0);
    mini_player::set_backdrop(0);
    acrylic::destroy_backdrop_window(overlay_backdrop.unwrap_or(0));
    acrylic::destroy_backdrop_window(drawer_backdrop.unwrap_or(0));
    acrylic::destroy_backdrop_window(player_backdrop.unwrap_or(0));
    // SAFETY: tear down what we registered/created on this thread.
    unsafe {
        let _ = UnregisterHotKey(Some(host), HOTKEY_PRIMARY);
        let _ = UnregisterHotKey(Some(host), HOTKEY_FALLBACK);
        for (id, ..) in PLAYER_HOTKEYS {
            let _ = UnregisterHotKey(Some(host), id);
        }
        if shell_hook {
            let _ = DeregisterShellHookWindow(host);
        }
        if wts {
            let _ = WTSUnRegisterSessionNotification(host);
        }
        let _ = DestroyWindow(host);
    }
    drop(ole);
    tracing::info!("shell thread stopped");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_hotkey_ids_map_to_actions() {
        assert_eq!(player_hotkey_action(HOTKEY_PLAYER_PLAY_PAUSE), Some("play_pause"));
        assert_eq!(player_hotkey_action(HOTKEY_PLAYER_PREV), Some("prev"));
        assert_eq!(player_hotkey_action(HOTKEY_PLAYER_NEXT), Some("next"));
        assert_eq!(player_hotkey_action(HOTKEY_PLAYER_VOL_UP), Some("vol_up"));
        assert_eq!(player_hotkey_action(HOTKEY_PLAYER_VOL_DOWN), Some("vol_down"));
        assert_eq!(player_hotkey_action(HOTKEY_PLAYER_TOGGLE), Some("toggle"));
        assert_eq!(player_hotkey_action(HOTKEY_PRIMARY), None, "Alt+Space stays the drawer's");
        assert_eq!(player_hotkey_action(HOTKEY_FALLBACK), None);
        let mut ids: Vec<i32> = PLAYER_HOTKEYS.iter().map(|h| h.0).collect();
        ids.dedup();
        assert_eq!(ids.len(), 6);
        assert_eq!(PLAYER_HOTKEYS[0].1, u32::from(b'P'));
        assert_eq!(PLAYER_HOTKEYS[5].1, u32::from(b'M'));
    }

    #[test]
    fn toggle_hotkey_falls_back_to_ctrl_alt_k() {
        assert_eq!(pick_toggle_combo(|_| true), Some("Ctrl+Alt+M"), "M free → M");
        let mut tried = Vec::new();
        assert_eq!(
            pick_toggle_combo(|vk| {
                tried.push(vk);
                vk == u32::from(b'K')
            }),
            Some("Ctrl+Alt+K"),
            "M taken → K"
        );
        assert_eq!(tried, [u32::from(b'M'), u32::from(b'K')], "M is always tried first");
        assert_eq!(pick_toggle_combo(|_| false), None, "both taken");
        let mut n = 0;
        assert_eq!(
            pick_toggle_combo(|_| {
                n += 1;
                true
            }),
            Some("Ctrl+Alt+M")
        );
        assert_eq!(n, 1, "K is never registered when M succeeds");
    }
}
