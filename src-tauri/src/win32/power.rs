//! v4-Step 2: the drawer footer's power actions (Lock / Sleep / Restart / Shut down).
//!
//! The UI asks for a second confirmation before Restart / Shut down. Tests and
//! previews never reach [`perform`] — only the pure argument mapping is tested.

use crate::win32::archivers::CREATE_NO_WINDOW;
use serde::Deserialize;
use std::os::windows::process::CommandExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerAction {
    Lock,
    Sleep,
    Restart,
    Shutdown,
}

/// Pure: `shutdown.exe` arguments for Restart / Shut down (`None` = not a shutdown).
pub fn shutdown_args(a: PowerAction) -> Option<[&'static str; 3]> {
    match a {
        PowerAction::Restart => Some(["/r", "/t", "0"]),
        PowerAction::Shutdown => Some(["/s", "/t", "0"]),
        PowerAction::Lock | PowerAction::Sleep => None,
    }
}

fn shutdown_exe() -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot").map_or_else(|| std::path::PathBuf::from(r"C:\Windows"), std::path::PathBuf::from);
    root.join("System32").join("shutdown.exe")
}

/// Performs the action. Blocking-safe (call off the UI threads).
pub fn perform(a: PowerAction) -> Result<(), String> {
    tracing::info!("power action: {a:?}");
    match a {
        // SAFETY: plain system calls without pointers.
        PowerAction::Lock => unsafe { windows::Win32::System::Shutdown::LockWorkStation() }.map_err(|e| crate::tr!("无法锁定：{}", "Could not lock: {}", e)),
        PowerAction::Sleep => {
            // SAFETY: plain system call without pointers.
            let ok: bool = unsafe { windows::Win32::System::Power::SetSuspendState(false, false, false) };
            ok.then_some(()).ok_or_else(|| crate::tr!("无法进入睡眠", "Could not sleep"))
        }
        PowerAction::Restart | PowerAction::Shutdown => {
            let args = shutdown_args(a).unwrap_or_default();
            std::process::Command::new(shutdown_exe())
                .args(args)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map(|_| ())
                .map_err(|e| crate::tr!("无法执行关机命令：{}", "Could not run shutdown: {}", e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_actions_parse_and_map_to_shutdown_args_only_for_restart_and_shutdown() {
        let parse = |s: &str| serde_json::from_str::<PowerAction>(&format!("\"{s}\"")).unwrap();
        assert_eq!(parse("lock"), PowerAction::Lock);
        assert_eq!(parse("sleep"), PowerAction::Sleep);
        assert_eq!(parse("restart"), PowerAction::Restart);
        assert_eq!(parse("shutdown"), PowerAction::Shutdown);
        assert!(serde_json::from_str::<PowerAction>("\"hibernate\"").is_err());
        assert_eq!(shutdown_args(PowerAction::Restart), Some(["/r", "/t", "0"]));
        assert_eq!(shutdown_args(PowerAction::Shutdown), Some(["/s", "/t", "0"]));
        assert_eq!(shutdown_args(PowerAction::Lock), None);
        assert_eq!(shutdown_args(PowerAction::Sleep), None);
        assert!(shutdown_exe().ends_with(r"System32\shutdown.exe"));
    }
}
