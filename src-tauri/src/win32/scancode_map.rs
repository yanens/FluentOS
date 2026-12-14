//! v4-Step 1b: zero-flash Left Win via the official Windows **Scancode Map**
//! (`HKLM\SYSTEM\CurrentControlSet\Control\Keyboard Layout\Scancode Map`).
//!
//! The keyboard driver maps the physical Left Win (`E0 5B`) to **F24**
//! (`00 76`) before any of Windows sees it, so Start can never open from it
//! (Win11 26300 opens Start from the physical key past `WH_KEYBOARD_LL`);
//! `kbd_hook` turns F24 back into the drawer tap / Win chords.
//!
//! * FluentOS stays `asInvoker`: reading the value needs no rights; writing it
//!   runs this same exe elevated for a moment (`--scancode-map=enable|disable`,
//!   one UAC prompt per explicit Settings click) — [`apply_via_uac`] →
//!   [`apply_registry_direct`].
//! * Other remappings in the value (CapsLock → Ctrl …) are always preserved;
//!   a different Left-Win mapping by another tool is never overwritten.
//! * Windows loads the value at boot: [`resolve_status`] reports
//!   `pendingEnable` / `pendingDisable` until a restart (boot marker in the
//!   config), or `active` as soon as a raw F24 reaches the hook.

use crate::win32::raii::OwnedHandle;
use crate::win32::util::WideString;
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WAIT_OBJECT_0};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_BINARY,
    REG_SAM_FLAGS,
};

pub const REG_PATH: &str = "SYSTEM\\CurrentControlSet\\Control\\Keyboard Layout";
pub const REG_VALUE: &str = "Scancode Map";
/// Physical Left Win (extended `E0 5B`; little-endian bytes `[0x5B, 0xE0]`).
pub const SC_LWIN: u16 = 0xE05B;
/// F24 make code (little-endian bytes `[0x76, 0x00]`).
pub const SC_F24: u16 = 0x0076;
/// CLI switches of the short-lived elevated helper.
pub const CLI_ENABLE: &str = "--scancode-map=enable";
pub const CLI_DISABLE: &str = "--scancode-map=disable";
/// Two boot-epoch readings this close (s) are the same boot.
const SAME_BOOT_TOLERANCE_S: u64 = 120;
const UAC_WAIT_MS: u32 = 15_000;

/// One mapping: the key that sends `from` now sends `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScancodePair {
    pub to: u16,
    pub from: u16,
}

impl ScancodePair {
    pub const LWIN_TO_F24: Self = Self { to: SC_F24, from: SC_LWIN };

    fn to_u32(self) -> u32 {
        (u32::from(self.from) << 16) | u32::from(self.to)
    }

    fn from_u32(v: u32) -> Self {
        Self { to: (v & 0xFFFF) as u16, from: (v >> 16) as u16 }
    }
}

/// `[version 0, flags 0, count, pairs…, 0]` (all little-endian `u32`;
/// `count` = pairs + the terminator).
pub fn parse(bytes: &[u8]) -> Result<Vec<ScancodePair>, String> {
    if bytes.len() < 16 || bytes.len() % 4 != 0 {
        return Err(format!("bad length {}", bytes.len()));
    }
    let dwords: Vec<u32> = bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    if dwords[0] != 0 || dwords[1] != 0 {
        return Err("non-zero version / flags".into());
    }
    if dwords[2] as usize != dwords.len() - 3 {
        return Err(format!("count {} != {}", dwords[2], dwords.len() - 3));
    }
    if dwords[dwords.len() - 1] != 0 {
        return Err("missing null terminator".into());
    }
    Ok(dwords[3..dwords.len() - 1].iter().map(|&d| ScancodePair::from_u32(d)).collect())
}

pub fn encode(pairs: &[ScancodePair]) -> Vec<u8> {
    let mut dwords = vec![0u32, 0, (pairs.len() + 1) as u32];
    dwords.extend(pairs.iter().map(|p| p.to_u32()));
    dwords.push(0);
    dwords.iter().flat_map(|d| d.to_le_bytes()).collect()
}

/// What the registry value says about Left Win.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryMapState {
    Unmapped,
    MappedToF24,
    /// Another tool maps Left Win to something else.
    Conflict,
    Malformed,
}

pub fn inspect(existing: Option<&[u8]>) -> RegistryMapState {
    let Some(bytes) = existing else { return RegistryMapState::Unmapped };
    match parse(bytes) {
        Err(_) => RegistryMapState::Malformed,
        Ok(pairs) => match pairs.iter().find(|p| p.from == SC_LWIN) {
            None => RegistryMapState::Unmapped,
            Some(p) if p.to == SC_F24 => RegistryMapState::MappedToF24,
            Some(_) => RegistryMapState::Conflict,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanError {
    Conflict,
    Malformed,
}

impl PlanError {
    fn exit_code(self) -> i32 {
        match self {
            Self::Conflict => 2,
            Self::Malformed => 3,
        }
    }
}

fn existing_pairs(existing: Option<&[u8]>) -> Result<Vec<ScancodePair>, PlanError> {
    match existing {
        None => Ok(Vec::new()),
        Some(b) => parse(b).map_err(|_| PlanError::Malformed),
    }
}

/// Bytes to write: every existing pair kept (in order) + `LWin → F24`.
pub fn plan_enable(existing: Option<&[u8]>) -> Result<Vec<u8>, PlanError> {
    let mut pairs = existing_pairs(existing)?;
    match pairs.iter().find(|p| p.from == SC_LWIN) {
        Some(p) if p.to == SC_F24 => {}
        Some(_) => return Err(PlanError::Conflict),
        None => pairs.push(ScancodePair::LWIN_TO_F24),
    }
    Ok(encode(&pairs))
}

/// Only `LWin → F24` removed. `Ok(None)`: nothing left — delete the value.
pub fn plan_disable(existing: Option<&[u8]>) -> Result<Option<Vec<u8>>, PlanError> {
    let mut pairs = existing_pairs(existing)?;
    if pairs.iter().any(|p| p.from == SC_LWIN && p.to != SC_F24) {
        return Err(PlanError::Conflict);
    }
    pairs.retain(|p| *p != ScancodePair::LWIN_TO_F24);
    Ok((!pairs.is_empty()).then(|| encode(&pairs)))
}

/// Settings status (`off` / `pendingEnable` / `active` / `pendingDisable` / `conflict`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScancodeMapStatus {
    Off,
    PendingEnable,
    Active,
    PendingDisable,
    Conflict,
}

/// `changed_boot`: the boot (epoch s) in which FluentOS last changed the
/// value; the kernel only reloads it at the next boot.
pub fn resolve_status(reg: RegistryMapState, seen_f24: bool, changed_boot: Option<u64>, current_boot: u64) -> ScancodeMapStatus {
    let same_boot = changed_boot.is_some_and(|b| current_boot.abs_diff(b) <= SAME_BOOT_TOLERANCE_S);
    match reg {
        RegistryMapState::Conflict | RegistryMapState::Malformed => ScancodeMapStatus::Conflict,
        RegistryMapState::MappedToF24 if seen_f24 || !same_boot => ScancodeMapStatus::Active,
        RegistryMapState::MappedToF24 => ScancodeMapStatus::PendingEnable,
        RegistryMapState::Unmapped if same_boot => ScancodeMapStatus::PendingDisable,
        RegistryMapState::Unmapped => ScancodeMapStatus::Off,
    }
}

/// Boot marker after a successful change made from status `before`. Undoing a
/// change that was still pending (no reboot in between) returns to what the
/// kernel already has: no marker, so `off` / `active` straight away.
pub fn next_changed_boot(before: ScancodeMapStatus, current_boot: u64) -> Option<u64> {
    match before {
        ScancodeMapStatus::PendingEnable | ScancodeMapStatus::PendingDisable => None,
        _ => Some(current_boot),
    }
}

/// This boot's start as Unix seconds (stable within a second or two).
pub fn current_boot_sec() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // SAFETY: plain tick-count read (includes sleep / hibernation).
    let up = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } / 1000;
    now.saturating_sub(up)
}

// ───────────────────────────── registry ─────────────────────────────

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
    let sub = WideString::new(REG_PATH);
    let mut h = HKEY::default();
    // SAFETY: plain registry open.
    let r = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, sub.pcwstr(), None, access, &mut h) };
    if r != ERROR_SUCCESS {
        return Err(format!("open HKLM\\{REG_PATH}: error {}", r.0));
    }
    Ok(Key(h))
}

fn read_raw(key: &Key) -> Result<Option<Vec<u8>>, String> {
    let name = WideString::new(REG_VALUE);
    let mut len = 0u32;
    // SAFETY: size query (no buffer).
    let r = unsafe { RegQueryValueExW(key.0, name.pcwstr(), None, None, None, Some(&mut len)) };
    if r == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if r != ERROR_SUCCESS {
        return Err(format!("query {REG_VALUE}: error {}", r.0));
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: buffer and its length are valid for the call.
    let r = unsafe { RegQueryValueExW(key.0, name.pcwstr(), None, None, Some(buf.as_mut_ptr()), Some(&mut len)) };
    if r != ERROR_SUCCESS {
        return Err(format!("read {REG_VALUE}: error {}", r.0));
    }
    buf.truncate(len as usize);
    Ok(Some(buf))
}

/// Read-only (any integrity level).
pub fn read_registry_state() -> RegistryMapState {
    match open(KEY_READ).and_then(|k| read_raw(&k)) {
        Ok(raw) => inspect(raw.as_deref()),
        Err(e) => {
            tracing::debug!("Scancode Map read: {e}");
            RegistryMapState::Unmapped
        }
    }
}

/// The elevated helper (`--scancode-map=enable|disable`) only. Exit code:
/// 0 ok, 1 registry / access error, 2 conflict, 3 malformed value.
pub fn apply_registry_direct(enable: bool) -> i32 {
    let Ok(key) = open(KEY_READ | KEY_SET_VALUE) else { return 1 };
    let Ok(existing) = read_raw(&key) else { return 1 };
    let plan = if enable { plan_enable(existing.as_deref()).map(Some) } else { plan_disable(existing.as_deref()) };
    let name = WideString::new(REG_VALUE);
    match plan {
        Err(e) => e.exit_code(),
        // SAFETY: valid key, name and data for the call.
        Ok(Some(bytes)) => i32::from(unsafe { RegSetValueExW(key.0, name.pcwstr(), None, REG_BINARY, Some(&bytes)) } != ERROR_SUCCESS),
        Ok(None) if existing.is_none() => 0,
        // SAFETY: valid key and name.
        Ok(None) => i32::from(unsafe { RegDeleteValueW(key.0, name.pcwstr()) } != ERROR_SUCCESS),
    }
}

/// Runs the elevated helper (one UAC prompt) and waits up to 15 s. Call from
/// a blocking worker thread.
pub fn apply_via_uac(enable: bool) -> Result<(), String> {
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let failed = |why: String| crate::tr!("无法修改按键映射：{}", "Could not change the key mapping: {}", why);
    let exe = std::env::current_exe().map_err(|e| failed(e.to_string()))?;
    let file = WideString::new(&exe.to_string_lossy());
    let verb = WideString::new("runas");
    let params = WideString::new(if enable { CLI_ENABLE } else { CLI_DISABLE });
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.pcwstr(),
        lpFile: file.pcwstr(),
        lpParameters: params.pcwstr(),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the strings outlive the call.
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            return Err(crate::tr!("已取消管理员授权", "Administrator permission was cancelled"));
        }
        return Err(failed(e.to_string()));
    }
    let process = OwnedHandle::new(info.hProcess).ok_or_else(|| failed("no process handle".into()))?;
    // SAFETY: valid process handle owned by the guard.
    if unsafe { WaitForSingleObject(process.raw(), UAC_WAIT_MS) } != WAIT_OBJECT_0 {
        return Err(failed("timed out".into()));
    }
    let mut code = 1u32;
    // SAFETY: valid process handle; out pointer valid.
    unsafe { GetExitCodeProcess(process.raw(), &mut code) }.map_err(|e| failed(e.to_string()))?;
    tracing::info!("Scancode Map helper ({}) exited with {code}", if enable { "enable" } else { "disable" });
    match code {
        0 => Ok(()),
        2 => Err(crate::tr!(
            "其他工具已将左 Win 键映射为别的按键，FluentOS 不会覆盖它",
            "Another tool already remaps the Left Win key; FluentOS won't overwrite it"
        )),
        3 => Err(crate::tr!("现有的按键映射（Scancode Map）格式无效，未作修改", "The existing key mapping (Scancode Map) is malformed; nothing was changed")),
        c => Err(failed(format!("exit code {c}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPS_TO_LCTRL: ScancodePair = ScancodePair { to: 0x001D, from: 0x003A };

    #[test]
    fn windows_maps_vk_f24_to_scan_code_0x76() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_VSC};
        // SAFETY: pure keyboard-layout query.
        assert_eq!(unsafe { MapVirtualKeyW(crate::win32::kbd_hook::VK_F24, MAPVK_VK_TO_VSC) }, u32::from(SC_F24));
    }

    #[test]
    fn parse_and_encode_round_trip_and_reject_bad_blobs() {
        for pairs in [vec![], vec![ScancodePair::LWIN_TO_F24], vec![CAPS_TO_LCTRL, ScancodePair::LWIN_TO_F24, ScancodePair { to: 0, from: 0x0046 }]] {
            assert_eq!(parse(&encode(&pairs)).unwrap(), pairs);
        }
        // The documented byte layout of LWin → F24.
        assert_eq!(encode(&[ScancodePair::LWIN_TO_F24]), vec![0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0x76, 0x00, 0x5B, 0xE0, 0, 0, 0, 0]);
        let good = encode(&[CAPS_TO_LCTRL]);
        assert!(parse(&good[..12]).is_err(), "truncated");
        assert!(parse(&good[..good.len() - 1]).is_err(), "not a multiple of 4");
        let mut v = good.clone();
        v[0] = 1;
        assert!(parse(&v).is_err(), "version");
        let mut f = good.clone();
        f[4] = 1;
        assert!(parse(&f).is_err(), "flags");
        let mut c = good.clone();
        c[8] = 5;
        assert!(parse(&c).is_err(), "count");
        let mut t = good.clone();
        let n = t.len();
        t[n - 1] = 1;
        assert!(parse(&t).is_err(), "no null terminator");
    }

    #[test]
    fn inspect_classifies_the_value() {
        assert_eq!(inspect(None), RegistryMapState::Unmapped);
        assert_eq!(inspect(Some(&encode(&[CAPS_TO_LCTRL]))), RegistryMapState::Unmapped);
        assert_eq!(inspect(Some(&encode(&[CAPS_TO_LCTRL, ScancodePair::LWIN_TO_F24]))), RegistryMapState::MappedToF24);
        assert_eq!(inspect(Some(&encode(&[ScancodePair { to: 0, from: SC_LWIN }]))), RegistryMapState::Conflict);
        assert_eq!(inspect(Some(&[1, 2, 3])), RegistryMapState::Malformed);
    }

    #[test]
    fn plan_enable_preserves_other_pairs_and_is_idempotent() {
        assert_eq!(parse(&plan_enable(None).unwrap()).unwrap(), vec![ScancodePair::LWIN_TO_F24]);
        let caps = encode(&[CAPS_TO_LCTRL]);
        let once = plan_enable(Some(&caps)).unwrap();
        assert_eq!(parse(&once).unwrap(), vec![CAPS_TO_LCTRL, ScancodePair::LWIN_TO_F24]);
        assert_eq!(plan_enable(Some(&once)).unwrap(), once, "idempotent");
    }

    #[test]
    fn plan_enable_never_overwrites_another_left_win_mapping() {
        let other = encode(&[CAPS_TO_LCTRL, ScancodePair { to: 0x0038, from: SC_LWIN }]);
        assert_eq!(plan_enable(Some(&other)), Err(PlanError::Conflict));
        assert_eq!(plan_disable(Some(&other)), Err(PlanError::Conflict));
        assert_eq!(plan_enable(Some(&[0, 0, 0])), Err(PlanError::Malformed));
        assert_eq!(plan_disable(Some(&[0, 0, 0])), Err(PlanError::Malformed));
    }

    #[test]
    fn plan_disable_removes_only_our_pair() {
        assert_eq!(plan_disable(None), Ok(None));
        assert_eq!(plan_disable(Some(&encode(&[ScancodePair::LWIN_TO_F24]))), Ok(None), "delete the value");
        let both = encode(&[CAPS_TO_LCTRL, ScancodePair::LWIN_TO_F24]);
        assert_eq!(plan_disable(Some(&both)), Ok(Some(encode(&[CAPS_TO_LCTRL]))));
        let caps = encode(&[CAPS_TO_LCTRL]);
        assert_eq!(plan_disable(Some(&caps)), Ok(Some(caps.clone())), "nothing of ours: unchanged");
    }

    #[test]
    fn resolve_status_covers_every_state() {
        use RegistryMapState as R;
        use ScancodeMapStatus as S;
        let boot = 1_765_000_000;
        assert_eq!(resolve_status(R::Unmapped, false, None, boot), S::Off);
        assert_eq!(resolve_status(R::Unmapped, false, Some(boot - 86_400), boot), S::Off, "changed in an earlier boot");
        assert_eq!(resolve_status(R::MappedToF24, false, Some(boot + 1), boot), S::PendingEnable);
        assert_eq!(resolve_status(R::MappedToF24, false, Some(boot - 86_400), boot), S::Active, "active after the reboot");
        assert_eq!(resolve_status(R::MappedToF24, false, None, boot), S::Active);
        assert_eq!(resolve_status(R::MappedToF24, true, Some(boot), boot), S::Active, "F24 already seen");
        assert_eq!(resolve_status(R::Unmapped, true, Some(boot - 60), boot), S::PendingDisable);
        assert_eq!(resolve_status(R::Conflict, true, None, boot), S::Conflict);
        assert_eq!(resolve_status(R::Malformed, false, Some(boot), boot), S::Conflict);
    }

    #[test]
    fn undo_before_reboot_clears_the_marker() {
        use ScancodeMapStatus as S;
        assert_eq!(next_changed_boot(S::Off, 7), Some(7), "enable → pendingEnable");
        assert_eq!(next_changed_boot(S::PendingEnable, 7), None, "undo → off");
        assert_eq!(next_changed_boot(S::Active, 7), Some(7), "restore → pendingDisable");
        assert_eq!(next_changed_boot(S::PendingDisable, 7), None, "re-enable → active");
        assert_eq!(resolve_status(RegistryMapState::Unmapped, false, None, 7), S::Off);
    }

    #[test]
    fn boot_epoch_is_stable() {
        let a = current_boot_sec();
        assert!(a > 1_600_000_000);
        assert!(current_boot_sec().abs_diff(a) <= 2);
    }
}
