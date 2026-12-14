//! Platform-independent canonical app identity: the key every catalog entry,
//! running window and icon request is deduplicated by.

use serde::{Deserialize, Serialize};

/// Canonical application key. AUMIDs are preferred (they group UWP/MSIX and
/// packaged Win32 apps correctly); otherwise the normalised executable path
/// plus normalised arguments (two Start Menu shortcuts to the same exe with
/// different switches are different apps).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AppKey(String);

impl AppKey {
    pub fn from_aumid(aumid: &str) -> Option<Self> {
        let a = canonical_aumid(aumid)?;
        Some(Self(format!("aumid:{a}")))
    }

    pub fn from_path(path: &str) -> Option<Self> {
        Self::from_path_args(path, None)
    }

    /// `path:{canonical exe}` or `path:{canonical exe}|{normalised args}`.
    pub fn from_path_args(path: &str, args: Option<&str>) -> Option<Self> {
        let p = canonical_path(path)?;
        Some(match args.map(normalize_args).filter(|a| !a.is_empty()) {
            Some(a) => Self(format!("path:{p}|{a}")),
            None => Self(format!("path:{p}")),
        })
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Short, URL-safe stable id (FNV-1a 64, 16 hex) used for IPC and `fluent-asset://icon/{id}`.
    pub fn id(&self) -> String {
        format!("{:016x}", fnv1a64(self.0.as_bytes()))
    }
}

/// AUMIDs are case-insensitive identifiers; trim and lowercase.
pub fn canonical_aumid(raw: &str) -> Option<String> {
    let a = raw.trim().trim_matches('"').trim();
    if a.is_empty() {
        None
    } else {
        Some(a.to_lowercase())
    }
}

/// Normalises a Win32 path: strips quotes and `\\?\` prefix, unifies separators,
/// collapses duplicate separators and lowercases (NTFS is case-insensitive).
pub fn canonical_path(raw: &str) -> Option<String> {
    let mut p = raw.trim().trim_matches('"').trim().replace('/', "\\");
    if let Some(stripped) = p.strip_prefix(r"\\?\") {
        p = stripped.to_string();
    }
    if p.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(p.len());
    let mut prev_sep = false;
    for (i, c) in p.chars().enumerate() {
        let sep = c == '\\';
        // Keep a leading UNC "\\" intact.
        if sep && prev_sep && i > 1 {
            continue;
        }
        prev_sep = sep;
        out.push(c);
    }
    while out.len() > 3 && out.ends_with('\\') {
        out.pop();
    }
    Some(out.to_lowercase())
}

/// Command-line arguments compared case-insensitively with collapsed whitespace.
pub fn normalize_args(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Identity of an app or a running window (both parts canonicalised).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppIdentity {
    pub aumid: Option<String>,
    pub path: Option<String>,
}

impl AppIdentity {
    pub fn new(aumid: Option<&str>, path: Option<&str>) -> Self {
        Self { aumid: aumid.and_then(canonical_aumid), path: path.and_then(canonical_path) }
    }

    /// Grouping key: AUMID first, then executable path.
    pub fn key(&self) -> Option<AppKey> {
        if let Some(a) = &self.aumid {
            return Some(AppKey(format!("aumid:{a}")));
        }
        self.path.as_ref().map(|p| AppKey(format!("path:{p}")))
    }
}

/// `C:\…\code.exe` → `Code` (fallback display name).
pub fn display_name_from_path(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => stem.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_canonicalisation() {
        assert_eq!(canonical_path(r#""\\?\C:\Program Files//Foo\\App.EXE""#).as_deref(), Some(r"c:\program files\foo\app.exe"));
        assert_eq!(canonical_path(r"C:\Windows\"), Some(r"c:\windows".into()));
        assert_eq!(canonical_path(r"\\server\share\x.exe"), Some(r"\\server\share\x.exe".into()));
        assert_eq!(canonical_path("   "), None);
    }

    #[test]
    fn aumid_preferred_over_path() {
        let id = AppIdentity::new(Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), Some(r"C:\x\wt.exe"));
        assert_eq!(id.key().unwrap().as_str(), "aumid:microsoft.windowsterminal_8wekyb3d8bbwe!app");
        let id2 = AppIdentity::new(None, Some(r"C:\X\WT.exe"));
        assert_eq!(id2.key().unwrap().as_str(), r"path:c:\x\wt.exe");
        assert_eq!(AppKey::from_aumid("A!b").unwrap(), AppKey::from_aumid(" a!B ").unwrap());
        assert_eq!(AppKey::from_aumid("A!b").unwrap().id().len(), 16);
    }

    #[test]
    fn args_distinguish_shortcuts_to_the_same_exe() {
        let a = AppKey::from_path_args(r"C:\Tools\App.exe", Some("  --Profile   Work ")).unwrap();
        let b = AppKey::from_path_args(r"c:\tools\app.exe", Some("--profile work")).unwrap();
        let c = AppKey::from_path_args(r"C:\Tools\App.exe", None).unwrap();
        assert_eq!(a, b);
        assert_ne!(a.id(), c.id());
        assert_eq!(c, AppKey::from_path_args(r"C:\Tools\App.exe", Some("   ")).unwrap());
        assert_eq!(c, AppKey::from_path(r"C:\Tools\App.exe").unwrap());
    }

    #[test]
    fn display_names() {
        assert_eq!(display_name_from_path(r"C:\x\code.exe"), "Code");
        assert_eq!(display_name_from_path("notepad"), "Notepad");
    }
}
