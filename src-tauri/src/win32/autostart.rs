//! "开机自启动": the per-user `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! value `FluentOS` → `"<current exe>"`. No elevation, no scheduled task;
//! the registry (not the config file) is the source of truth.

use crate::win32::util::WideString;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SAM_FLAGS,
    REG_SZ,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "FluentOS";

/// The Run value for `exe`: quoted so paths with spaces start correctly.
pub fn run_command(exe: &str) -> String {
    format!("\"{}\"", exe.trim_matches('"'))
}

/// Does a Run value (as stored) start `exe`? Case-insensitive, quotes optional.
pub fn points_to(value: &str, exe: &str) -> bool {
    let v = value.trim();
    let program = match v.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(""),
        None => v.split(' ').next().unwrap_or(""),
    };
    program.eq_ignore_ascii_case(exe.trim_matches('"'))
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: closes a key we opened.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open(access: REG_SAM_FLAGS) -> Result<Key, String> {
    let sub = WideString::new(RUN_KEY);
    let mut h = HKEY::default();
    // SAFETY: plain registry open of the per-user Run key.
    let r = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sub.pcwstr(), None, access, &mut h) };
    if r != ERROR_SUCCESS {
        return Err(format!("open HKCU\\{RUN_KEY}: error {}", r.0));
    }
    Ok(Key(h))
}

fn read_value() -> Result<Option<String>, String> {
    let key = open(KEY_QUERY_VALUE)?;
    let name = WideString::new(VALUE);
    let mut buf = vec![0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: buffer and its byte length are valid for the call.
    let r = unsafe { RegQueryValueExW(key.0, name.pcwstr(), None, None, Some(buf.as_mut_ptr().cast()), Some(&mut bytes)) };
    if r == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if r != ERROR_SUCCESS {
        return Err(format!("read Run\\{VALUE}: error {}", r.0));
    }
    let len = (bytes as usize / 2).min(buf.len());
    Ok(Some(String::from_utf16_lossy(&buf[..len]).trim_end_matches('\0').to_string()))
}

fn current_exe() -> Result<String, String> {
    std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).map_err(|e| format!("current exe: {e}"))
}

/// Enabled = the Run value exists and starts *this* executable.
pub fn is_enabled() -> bool {
    match (read_value(), current_exe()) {
        (Ok(Some(v)), Ok(exe)) => points_to(&v, &exe),
        (Err(e), _) | (_, Err(e)) => {
            tracing::debug!("autostart query: {e}");
            false
        }
        _ => false,
    }
}

/// Creates / removes the Run value; returns the resulting state.
pub fn set_enabled(enabled: bool) -> Result<bool, String> {
    let key = open(KEY_SET_VALUE)?;
    let name = WideString::new(VALUE);
    if enabled {
        let cmd = run_command(&current_exe()?);
        let data: Vec<u8> = cmd.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect();
        // SAFETY: REG_SZ data is NUL-terminated UTF-16.
        let r = unsafe { RegSetValueExW(key.0, name.pcwstr(), None, REG_SZ, Some(&data)) };
        if r != ERROR_SUCCESS {
            return Err(format!("write Run\\{VALUE}: error {}", r.0));
        }
        tracing::info!("autostart enabled: HKCU Run\\{VALUE} = {cmd}");
    } else {
        // SAFETY: deletes our own value (missing is fine).
        let r = unsafe { RegDeleteValueW(key.0, name.pcwstr()) };
        if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
            return Err(format!("delete Run\\{VALUE}: error {}", r.0));
        }
        tracing::info!("autostart disabled (HKCU Run\\{VALUE} removed)");
    }
    Ok(is_enabled())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_value_format_and_match() {
        let exe = r"C:\Program Files\FluentOS\fluentos.exe";
        assert_eq!(run_command(exe), r#""C:\Program Files\FluentOS\fluentos.exe""#);
        assert!(points_to(&run_command(exe), exe));
        assert!(points_to(r#""c:\program files\fluentos\FLUENTOS.EXE" --minimized"#, exe));
        assert!(points_to(r"C:\Tools\fluentos.exe --x", r"C:\Tools\fluentos.exe"));
        assert!(!points_to(r#""C:\Old\fluentos.exe""#, exe));
        assert!(!points_to("", exe));
    }
}
