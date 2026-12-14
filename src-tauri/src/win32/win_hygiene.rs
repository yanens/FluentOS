//! v4-Step 3: reversible Windows UI hygiene — HKCU-only DWORD toggles.
//! v4.2-Step 1: nine toggles — the four shell ones plus five File Explorer
//! ones (This PC, compact view, extensions, hidden files, Gallery), each a set
//! of [`ValueSpec`]s with explicit on / off values.
//!
//! No UAC, no HKLM, no DLL injection, no file removal and Explorer is never
//! restarted: values are written under the current user's keys and a
//! `WM_SETTINGCHANGE("TraySettings" / "ShellState")` broadcast (≤ 200 ms per
//! window, `SMTO_ABORTIFHUNG`) plus `SHChangeNotify(SHCNE_ASSOCCHANGED)` lets
//! the shell pick them up. A missing value means the Windows default (toggle
//! off). [`reset_all`] writes the defaults back over values that exist
//! (missing values already are the default and stay missing).
//!
//! Tests never touch the real keys: the value plans are pure, and the
//! read / write / reset round-trip runs under `HKCU\Software\FluentOS_UnitTest_Hygiene`
//! (deleted by an RAII guard).

use crate::win32::util::WideString;
use serde::{Deserialize, Serialize};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_SUCCESS, LPARAM, WPARAM};
use windows::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, RRF_RT_REG_DWORD};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};

pub const SEARCH: &str = r"Software\Microsoft\Windows\CurrentVersion\Search";
pub const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
/// The Gallery namespace entry (HKCU override of the HKCR CLSID).
pub const GALLERY: &str = r"Software\Classes\CLSID\{e88865ea-0e1c-4e20-9aa6-edcd0212c87c}";

/// One HKCU DWORD a toggle owns: `on` when enabled, `off` = the Windows default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValueSpec {
    pub subkey: &'static str,
    pub name: &'static str,
    pub on: u32,
    pub off: u32,
}

const fn spec(subkey: &'static str, name: &'static str, on: u32, off: u32) -> ValueSpec {
    ValueSpec { subkey, name, on, off }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HygieneKey {
    HideTaskbarSearch,
    HideTaskViewWidgets,
    CleanStartRecommended,
    DisableStartBing,
    /// v4.2: File Explorer opens to This PC instead of Home.
    LaunchToThisPc,
    CompactView,
    ShowFileExt,
    ShowHiddenFiles,
    HideGallery,
}

pub const ALL: [HygieneKey; 9] = [
    HygieneKey::HideTaskbarSearch,
    HygieneKey::HideTaskViewWidgets,
    HygieneKey::CleanStartRecommended,
    HygieneKey::DisableStartBing,
    HygieneKey::LaunchToThisPc,
    HygieneKey::CompactView,
    HygieneKey::ShowFileExt,
    HygieneKey::ShowHiddenFiles,
    HygieneKey::HideGallery,
];

impl HygieneKey {
    /// The HKCU values this toggle owns.
    pub fn values(self) -> &'static [ValueSpec] {
        const SEARCH_BOX: [ValueSpec; 1] = [spec(SEARCH, "SearchboxTaskbarMode", 0, 1)];
        const TASK_VIEW: [ValueSpec; 2] = [spec(ADVANCED, "ShowTaskViewButton", 0, 1), spec(ADVANCED, "TaskbarDa", 0, 1)];
        const START_REC: [ValueSpec; 2] = [spec(ADVANCED, "Start_TrackDocs", 0, 1), spec(ADVANCED, "Start_IrisRecommendations", 0, 1)];
        const BING: [ValueSpec; 1] = [spec(SEARCH, "BingSearchEnabled", 0, 1)];
        const LAUNCH_TO: [ValueSpec; 1] = [spec(ADVANCED, "LaunchTo", 1, 2)];
        const COMPACT: [ValueSpec; 1] = [spec(ADVANCED, "UseCompactMode", 1, 0)];
        const FILE_EXT: [ValueSpec; 1] = [spec(ADVANCED, "HideFileExt", 0, 1)];
        const HIDDEN: [ValueSpec; 1] = [spec(ADVANCED, "Hidden", 1, 2)];
        const GALLERY_PIN: [ValueSpec; 1] = [spec(GALLERY, "System.IsPinnedToNameSpaceTree", 0, 1)];
        match self {
            HygieneKey::HideTaskbarSearch => &SEARCH_BOX,
            HygieneKey::HideTaskViewWidgets => &TASK_VIEW,
            HygieneKey::CleanStartRecommended => &START_REC,
            HygieneKey::DisableStartBing => &BING,
            HygieneKey::LaunchToThisPc => &LAUNCH_TO,
            HygieneKey::CompactView => &COMPACT,
            HygieneKey::ShowFileExt => &FILE_EXT,
            HygieneKey::ShowHiddenFiles => &HIDDEN,
            HygieneKey::HideGallery => &GALLERY_PIN,
        }
    }
}

/// One DWORD to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Write {
    pub subkey: &'static str,
    pub name: &'static str,
    pub value: u32,
}

/// Pure: what `set_toggle(key, enabled)` writes.
pub fn plan(key: HygieneKey, enabled: bool) -> Vec<Write> {
    key.values().iter().map(|v| Write { subkey: v.subkey, name: v.name, value: if enabled { v.on } else { v.off } }).collect()
}

/// Pure: what `reset_all` writes (every value back to the Windows default).
pub fn reset_plan() -> Vec<Write> {
    ALL.iter().flat_map(|&k| plan(k, false)).collect()
}

/// Pure: a toggle is on iff all its values exist and equal their `on` value
/// (missing = default = off).
pub fn is_enabled(specs: &[ValueSpec], values: &[Option<u32>]) -> bool {
    !specs.is_empty() && specs.len() == values.len() && specs.iter().zip(values).all(|(s, v)| *v == Some(s.on))
}

/// Pure: the reset writes that are needed — values that exist and differ
/// from the default (`read` = the current value).
pub fn reset_writes(read: impl Fn(&str, &str) -> Option<u32>) -> Vec<Write> {
    reset_plan().into_iter().filter(|w| read(w.subkey, w.name).is_some_and(|v| v != w.value)).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WinHygieneState {
    pub hide_taskbar_search: bool,
    pub hide_task_view_widgets: bool,
    pub clean_start_recommended: bool,
    pub disable_start_bing: bool,
    pub launch_to_this_pc: bool,
    pub compact_view: bool,
    pub show_file_ext: bool,
    pub show_hidden_files: bool,
    pub hide_gallery: bool,
    /// Out of [`ALL`]`.len()` (9).
    pub enabled_count: u8,
}

impl WinHygieneState {
    fn from_fn(mut on: impl FnMut(HygieneKey) -> bool) -> Self {
        let mut s = Self {
            hide_taskbar_search: on(HygieneKey::HideTaskbarSearch),
            hide_task_view_widgets: on(HygieneKey::HideTaskViewWidgets),
            clean_start_recommended: on(HygieneKey::CleanStartRecommended),
            disable_start_bing: on(HygieneKey::DisableStartBing),
            launch_to_this_pc: on(HygieneKey::LaunchToThisPc),
            compact_view: on(HygieneKey::CompactView),
            show_file_ext: on(HygieneKey::ShowFileExt),
            show_hidden_files: on(HygieneKey::ShowHiddenFiles),
            hide_gallery: on(HygieneKey::HideGallery),
            enabled_count: 0,
        };
        s.enabled_count = [
            s.hide_taskbar_search,
            s.hide_task_view_widgets,
            s.clean_start_recommended,
            s.disable_start_bing,
            s.launch_to_this_pc,
            s.compact_view,
            s.show_file_ext,
            s.show_hidden_files,
            s.hide_gallery,
        ]
        .iter()
        .filter(|b| **b)
        .count() as u8;
        s
    }
}

/// Where values live: the real HKCU keys (`prefix` empty) or a test subtree.
struct Store {
    prefix: String,
}

impl Store {
    const fn real() -> Self {
        Self { prefix: String::new() }
    }

    fn path(&self, subkey: &str) -> WideString {
        WideString::new(&format!("{}{subkey}", self.prefix))
    }

    fn read(&self, subkey: &str, name: &str) -> Option<u32> {
        let (mut v, mut size) = (0u32, 4u32);
        // SAFETY: out-params sized for one DWORD.
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, self.path(subkey).pcwstr(), WideString::new(name).pcwstr(), RRF_RT_REG_DWORD, None, Some((&raw mut v).cast()), Some(&mut size)) };
        (r == ERROR_SUCCESS).then_some(v)
    }

    fn write(&self, w: &Write) -> Result<(), String> {
        let mut key = HKEY::default();
        // SAFETY: open-or-create under HKCU, then a DWORD write and close.
        unsafe {
            let r = RegCreateKeyExW(HKEY_CURRENT_USER, self.path(w.subkey).pcwstr(), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None);
            if r != ERROR_SUCCESS {
                return Err(format!("{}\\{}: {}", w.subkey, w.name, r.to_hresult().message()));
            }
            let r = RegSetValueExW(key, WideString::new(w.name).pcwstr(), None, REG_DWORD, Some(&w.value.to_le_bytes()));
            let _ = RegCloseKey(key);
            if r != ERROR_SUCCESS {
                return Err(format!("{}\\{}: {}", w.subkey, w.name, r.to_hresult().message()));
            }
        }
        Ok(())
    }

    fn state(&self) -> WinHygieneState {
        WinHygieneState::from_fn(|k| is_enabled(k.values(), &k.values().iter().map(|v| self.read(v.subkey, v.name)).collect::<Vec<_>>()))
    }

    /// Writes every value (continuing past failures); the first error, if any.
    fn apply(&self, writes: &[Write]) -> Result<(), String> {
        let mut first = None;
        for w in writes {
            if let Err(e) = self.write(w) {
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }
}

/// Lets Explorer / Start re-read their settings (never restarts Explorer).
fn broadcast() {
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
    for area in ["TraySettings", "ShellState"] {
        let area = WideString::new(area);
        // SAFETY: a broadcast with a NUL-terminated string that outlives the call.
        unsafe {
            let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(area.pcwstr().0 as isize), SMTO_ABORTIFHUNG, 200, None);
        }
    }
    // SAFETY: a parameterless shell notification (open views refresh extensions / hidden items).
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// The live state of the nine toggles (blocking registry reads; cheap).
pub fn read_state() -> WinHygieneState {
    Store::real().state()
}

/// Turns one toggle on / off (HKCU only) + broadcasts; the state read back.
pub fn set_toggle(key: HygieneKey, enabled: bool) -> Result<WinHygieneState, String> {
    let store = Store::real();
    let res = store.apply(&plan(key, enabled));
    broadcast();
    match res {
        Ok(()) => {
            tracing::info!("windows hygiene: {key:?} = {enabled} (HKCU)");
            Ok(store.state())
        }
        Err(e) => {
            tracing::info!("windows hygiene: {key:?} = {enabled} partly refused by Windows: {e}");
            Err(e)
        }
    }
}

/// Every toggle back to the Windows defaults + broadcast.
pub fn reset_all() -> Result<WinHygieneState, String> {
    let store = Store::real();
    let res = store.apply(&reset_writes(|s, n| store.read(s, n)));
    broadcast();
    tracing::info!("windows hygiene: reset to Windows defaults ({})", if res.is_ok() { "ok" } else { "partly refused" });
    res.map(|()| store.state())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::RegDeleteTreeW;

    const TEST_ROOT: &str = r"Software\FluentOS_UnitTest_Hygiene";

    /// RAII: the isolated test subtree, deleted on drop (even on panic).
    struct TestTree(Store);

    impl TestTree {
        fn new() -> Self {
            Self(Store { prefix: format!("{TEST_ROOT}\\") })
        }
    }

    impl Drop for TestTree {
        fn drop(&mut self) {
            // SAFETY: deletes only our own test subtree.
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, WideString::new(TEST_ROOT).pcwstr()) };
        }
    }

    fn test_tree_exists() -> bool {
        Store::real().read(TEST_ROOT, "__none__").is_some() || {
            let mut key = HKEY::default();
            // SAFETY: read-only open attempt; closed when it succeeds.
            unsafe {
                use windows::Win32::System::Registry::{RegOpenKeyExW, KEY_READ};
                let ok = RegOpenKeyExW(HKEY_CURRENT_USER, WideString::new(TEST_ROOT).pcwstr(), None, KEY_READ, &mut key) == ERROR_SUCCESS;
                if ok {
                    let _ = RegCloseKey(key);
                }
                ok
            }
        }
    }

    #[test]
    fn value_plans_for_all_nine_toggles_and_reset() {
        assert_eq!(plan(HygieneKey::HideTaskbarSearch, true), vec![Write { subkey: SEARCH, name: "SearchboxTaskbarMode", value: 0 }]);
        assert_eq!(plan(HygieneKey::HideTaskbarSearch, false)[0].value, 1);
        let tv = plan(HygieneKey::HideTaskViewWidgets, true);
        assert_eq!(tv.iter().map(|w| (w.subkey, w.name, w.value)).collect::<Vec<_>>(), vec![(ADVANCED, "ShowTaskViewButton", 0), (ADVANCED, "TaskbarDa", 0)]);
        let sr = plan(HygieneKey::CleanStartRecommended, true);
        assert_eq!(sr.iter().map(|w| w.name).collect::<Vec<_>>(), vec!["Start_TrackDocs", "Start_IrisRecommendations"]);
        assert!(sr.iter().all(|w| w.subkey == ADVANCED && w.value == 0));
        assert_eq!(plan(HygieneKey::DisableStartBing, true), vec![Write { subkey: SEARCH, name: "BingSearchEnabled", value: 0 }]);
        // v4.2 File Explorer toggles: (value, on, off).
        for (k, name, on, off) in [
            (HygieneKey::LaunchToThisPc, "LaunchTo", 1, 2),
            (HygieneKey::CompactView, "UseCompactMode", 1, 0),
            (HygieneKey::ShowFileExt, "HideFileExt", 0, 1),
            (HygieneKey::ShowHiddenFiles, "Hidden", 1, 2),
        ] {
            assert_eq!(plan(k, true), vec![Write { subkey: ADVANCED, name, value: on }], "{k:?} on");
            assert_eq!(plan(k, false), vec![Write { subkey: ADVANCED, name, value: off }], "{k:?} off");
        }
        assert_eq!(plan(HygieneKey::HideGallery, true), vec![Write { subkey: GALLERY, name: "System.IsPinnedToNameSpaceTree", value: 0 }]);
        assert_eq!(plan(HygieneKey::HideGallery, false)[0].value, 1);
        let r = reset_plan();
        assert_eq!(r.len(), 11);
        assert_eq!(r.iter().filter(|w| w.subkey == ADVANCED).count(), 8);
        for k in ALL {
            assert!(k.values().iter().all(|v| v.on != v.off), "{k:?}");
            assert_eq!(plan(k, false), k.values().iter().map(|v| Write { subkey: v.subkey, name: v.name, value: v.off }).collect::<Vec<_>>());
        }
        // Only HKCU-relative current-user paths; never HKLM / Scancode Map / Policies.
        assert!(r.iter().all(|w| w.subkey.starts_with(r"Software\Microsoft\Windows\CurrentVersion\") || w.subkey == GALLERY));
        assert!(r.iter().all(|w| !w.subkey.contains("Keyboard Layout") && !w.subkey.contains("Policies")));
    }

    #[test]
    fn missing_values_mean_the_windows_default() {
        let one = HygieneKey::HideTaskbarSearch.values();
        let two = HygieneKey::HideTaskViewWidgets.values();
        assert!(!is_enabled(one, &[None]));
        assert!(!is_enabled(two, &[Some(0), None]), "half-applied = off");
        assert!(!is_enabled(one, &[Some(1)]));
        assert!(!is_enabled(one, &[Some(2)]), "search box mode 2 = shown");
        assert!(is_enabled(two, &[Some(0), Some(0)]));
        assert!(!is_enabled(&[], &[]));
        let launch = HygieneKey::LaunchToThisPc.values();
        assert!(is_enabled(launch, &[Some(1)]));
        assert!(!is_enabled(launch, &[Some(2)]), "Home");
        assert!(!is_enabled(launch, &[Some(3)]), "another start page = off");
        assert!(!is_enabled(HygieneKey::ShowHiddenFiles.values(), &[None]), "missing Hidden = hidden files not shown");
        assert!(is_enabled(HygieneKey::ShowFileExt.values(), &[Some(0)]));
        assert_eq!(serde_json::to_string(&HygieneKey::HideTaskViewWidgets).unwrap(), "\"hideTaskViewWidgets\"");
        assert_eq!(serde_json::to_string(&HygieneKey::LaunchToThisPc).unwrap(), "\"launchToThisPc\"");
        let k: HygieneKey = serde_json::from_str("\"hideGallery\"").unwrap();
        assert_eq!(k, HygieneKey::HideGallery);
        let s = serde_json::to_value(WinHygieneState::default()).unwrap();
        for f in ["launchToThisPc", "compactView", "showFileExt", "showHiddenFiles", "hideGallery", "enabledCount"] {
            assert!(s.get(f).is_some(), "{f}");
        }
    }

    #[test]
    fn reset_rewrites_only_values_that_exist_and_differ() {
        let read = |s: &str, n: &str| match (s, n) {
            (ADVANCED, "HideFileExt") => Some(0),
            (ADVANCED, "LaunchTo") => Some(2),
            (SEARCH, "SearchboxTaskbarMode") => Some(0),
            _ => None,
        };
        let w = reset_writes(read);
        assert_eq!(w, vec![Write { subkey: SEARCH, name: "SearchboxTaskbarMode", value: 1 }, Write { subkey: ADVANCED, name: "HideFileExt", value: 1 }]);
        assert!(reset_writes(|_, _| None).is_empty(), "nothing set = nothing written (no stray Gallery key)");
    }

    #[test]
    fn isolated_subkey_round_trip_leaves_nothing_behind() {
        {
            let t = TestTree::new();
            assert_eq!(t.0.state(), WinHygieneState::default(), "empty tree = all defaults");
            t.0.apply(&plan(HygieneKey::HideTaskbarSearch, true)).unwrap();
            t.0.apply(&plan(HygieneKey::CleanStartRecommended, true)).unwrap();
            let s = t.0.state();
            assert!(s.hide_taskbar_search && s.clean_start_recommended && !s.hide_task_view_widgets && !s.disable_start_bing);
            assert_eq!(s.enabled_count, 2);
            assert_eq!(t.0.read(ADVANCED, "Start_IrisRecommendations"), Some(0));
            t.0.apply(&plan(HygieneKey::HideTaskbarSearch, false)).unwrap();
            assert_eq!(t.0.read(SEARCH, "SearchboxTaskbarMode"), Some(1));
            assert_eq!(t.0.state().enabled_count, 1);
            // v4.2: the five Explorer toggles, Gallery CLSID included.
            for k in [HygieneKey::LaunchToThisPc, HygieneKey::CompactView, HygieneKey::ShowFileExt, HygieneKey::ShowHiddenFiles, HygieneKey::HideGallery] {
                t.0.apply(&plan(k, true)).unwrap();
            }
            let s = t.0.state();
            assert!(s.launch_to_this_pc && s.compact_view && s.show_file_ext && s.show_hidden_files && s.hide_gallery);
            assert_eq!(s.enabled_count, 6);
            assert_eq!(t.0.read(ADVANCED, "LaunchTo"), Some(1));
            assert_eq!(t.0.read(ADVANCED, "Hidden"), Some(1));
            assert_eq!(t.0.read(GALLERY, "System.IsPinnedToNameSpaceTree"), Some(0));
            t.0.apply(&plan(HygieneKey::ShowHiddenFiles, false)).unwrap();
            assert_eq!(t.0.read(ADVANCED, "Hidden"), Some(2));
            assert_eq!(t.0.state().enabled_count, 5);
            t.0.apply(&reset_writes(|s, n| t.0.read(s, n))).unwrap();
            assert_eq!(t.0.state().enabled_count, 0);
            assert!(reset_plan().iter().all(|w| t.0.read(w.subkey, w.name).is_none_or(|v| v == w.value)));
            assert_eq!(t.0.read(SEARCH, "BingSearchEnabled"), None, "never-set values stay missing");
        }
        assert!(!test_tree_exists(), "the RAII guard removed the test subtree");
    }
}
