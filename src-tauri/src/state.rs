//! Process-wide state. Rust owns the truth (catalog, config, running windows);
//! the WebViews only render it, so a reloaded renderer simply re-reads it.

use crate::drawer_config::{config_path, DrawerConfig};
use crate::win32::sta::StaWorker;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use tauri::AppHandle;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

/// Poison-tolerant lock: a panicked holder must never take FluentOS down with it.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct Shared {
    pub app: AppHandle,
    /// Launch / activation STA (`ShellExecuteW`, `IApplicationActivationManager`,
    /// running-window snapshot, dropped-link resolution).
    pub sta: StaWorker,
    pub config: Mutex<DrawerConfig>,
    /// `fluent-shell` thread id (edge strip, hotkey, backdrops, mouse hook).
    pub shell_thread_id: AtomicU32,
    /// v3.2-Hotfix 3: `fluent-taskbar` (the bar embedded in `Shell_TrayWnd`).
    pub taskbar_thread_id: AtomicU32,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

pub fn install(shared: Shared) -> &'static Shared {
    if SHARED.set(shared).is_err() {
        tracing::error!("Shared state installed twice; keeping the first instance");
    }
    SHARED.get().expect("SHARED was just initialised")
}

pub fn get() -> Option<&'static Shared> {
    SHARED.get()
}

impl Shared {
    pub fn config(&self) -> DrawerConfig {
        lock(&self.config).clone()
    }

    /// Applies `f` to the config, persists it (atomic write off the caller's
    /// thread) and returns `f`'s result with the new config.
    pub fn update_config<R>(&self, f: impl FnOnce(&mut DrawerConfig) -> Result<R, String>) -> Result<(R, DrawerConfig), String> {
        let (r, cfg) = {
            let mut c = lock(&self.config);
            let r = f(&mut c)?;
            (r, c.clone())
        };
        std::thread::spawn(|| {
            // Serialised, and always the *latest* config: two rapid edits never
            // interleave on the temp file nor land out of order.
            static SAVING: Mutex<()> = Mutex::new(());
            let _g = lock(&SAVING);
            let Some(latest) = get().map(Shared::config) else { return };
            if let Err(e) = latest.save(&config_path()) {
                tracing::warn!("saving drawer_config.json failed: {e}");
            }
        });
        Ok((r, cfg))
    }

    /// Posts a thread message to `fluent-shell` (no-op before it started).
    pub fn post_shell(&self, msg: u32) {
        let tid = self.shell_thread_id.load(Ordering::Acquire);
        if tid != 0 {
            // SAFETY: posting to our own message-loop thread.
            if let Err(e) = unsafe { PostThreadMessageW(tid, msg, WPARAM(0), LPARAM(0)) } {
                tracing::debug!("PostThreadMessageW(shell, {msg:#x}) failed: {e}");
            }
        }
    }

    /// Clean shutdown: stop the shell thread (hook, strip, hotkey, backdrops) and the STA.
    pub fn shutdown(&self) {
        // First out of Explorer's taskbar: hide, un-parent, destroy, join (≤ 1 s).
        crate::win32::taskbar_bar::shutdown();
        self.post_shell(WM_QUIT);
        self.sta.quit();
        tracing::info!("FluentOS shut down cleanly");
    }
}
