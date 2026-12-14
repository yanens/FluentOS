//! Pure Smart Capsule helpers (no Win32): path formatting for Copy Path,
//! "Run as administrator" eligibility, and user-defined custom actions —
//! validation, matching against the clicked target and argument expansion.
//! Everything here is unit-tested; `context_overlay` does the side effects.

use crate::drawer_config::CustomContextAction;
use serde::Serialize;

pub const MAX_CUSTOM_ACTIONS: usize = 32;
const MAX_LABEL: usize = 40;
const MAX_ARGS: usize = 512;
const MAX_EXTENSIONS: usize = 32;
/// Programs a custom action may launch (also the Browse dialog's filter).
pub const LAUNCHABLE_EXTS: [&str; 4] = ["exe", "bat", "cmd", "com"];
/// File types offered "Run as administrator".
pub const ELEVATABLE_EXTS: [&str; 5] = ["exe", "bat", "cmd", "ps1", "msi"];

// ───────────────────────────── Copy Path ─────────────────────────────

/// One path per line (`\r\n`), Windows `\` or Unix-style `/` separators, unquoted.
pub fn format_paths(paths: &[String], unix: bool) -> String {
    paths.iter().map(|p| if unix { p.replace('\\', "/") } else { p.clone() }).collect::<Vec<_>>().join("\r\n")
}

// ───────────────────────────── Run as administrator ─────────────────────────────

pub fn is_elevatable_ext(ext: &str) -> bool {
    ELEVATABLE_EXTS.contains(&ext.to_ascii_lowercase().as_str())
}

/// How to elevate a file: `(program, parameters)` for `ShellExecuteW("runas")`.
/// `.exe` / `.bat` / `.cmd` run directly; `.ps1` goes through PowerShell (its
/// default verb is "edit") and `.msi` through `msiexec /i`.
pub fn elevation_command(path: &str, ext: &str) -> Option<(String, Option<String>)> {
    match ext.to_ascii_lowercase().as_str() {
        "exe" | "bat" | "cmd" => Some((path.to_string(), None)),
        "ps1" => Some(("powershell.exe".into(), Some(format!("-NoExit -NoProfile -File {}", quote_arg(path))))),
        "msi" => Some(("msiexec.exe".into(), Some(format!("/i {}", quote_arg(path))))),
        _ => None,
    }
}

// ───────────────────────────── quoting ─────────────────────────────

/// Quotes one argument for `CommandLineToArgvW` / the MSVC CRT. Windows paths
/// never contain `"`, but any stray quote is dropped; trailing backslashes are
/// doubled so `"C:\"` doesn't escape its own closing quote.
pub fn quote_arg(value: &str) -> String {
    let v: String = value.chars().filter(|c| *c != '"' && !c.is_control()).collect();
    format!("\"{}\"", double_trailing_backslashes(&v))
}

fn double_trailing_backslashes(v: &str) -> String {
    let trimmed = v.trim_end_matches('\\');
    let n = v.len() - trimmed.len();
    format!("{trimmed}{}", "\\".repeat(n * 2))
}

/// Expands `{path}` / `{dir}` in `template`. A placeholder already inside
/// double quotes (`"{path}"`) gets the raw value (trailing backslashes doubled
/// when a quote follows); an unquoted one is quoted. Values can therefore never
/// split into extra arguments, whatever spaces they contain.
pub fn expand_args(template: &str, path: &str, dir: &str) -> String {
    let clean = |v: &str| -> String { v.chars().filter(|c| *c != '"' && !c.is_control()).collect() };
    let (path, dir) = (clean(path), clean(dir));
    let mut out = String::with_capacity(template.len() + path.len() + dir.len());
    let mut in_quotes = false;
    let mut rest = template;
    while !rest.is_empty() {
        let hit = [("{path}", &path), ("{dir}", &dir)].into_iter().find(|(ph, _)| rest.starts_with(ph));
        if let Some((ph, value)) = hit {
            rest = &rest[ph.len()..];
            if in_quotes {
                if rest.starts_with('"') {
                    out.push_str(&double_trailing_backslashes(value));
                } else {
                    out.push_str(value);
                }
            } else {
                out.push_str(&quote_arg(value));
            }
            continue;
        }
        let c = rest.chars().next().unwrap_or_default();
        if c == '"' {
            in_quotes = !in_quotes;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

// ───────────────────────────── custom actions ─────────────────────────────

pub fn normalize_extensions(exts: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in exts {
        let e = e.trim().trim_start_matches('*').trim_start_matches('.').trim().to_ascii_lowercase();
        if !e.is_empty() && e.len() <= 16 && e.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && !out.contains(&e) {
            out.push(e);
        }
    }
    out.truncate(MAX_EXTENSIONS);
    out
}

fn ext_of(path: &str) -> String {
    std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// Shape checks only (existence on disk is checked by the command layer).
pub fn validated(mut a: CustomContextAction) -> Result<CustomContextAction, String> {
    a.label = a.label.trim().chars().filter(|c| !c.is_control()).take(MAX_LABEL).collect();
    if a.label.is_empty() {
        return Err(crate::tr!("请填写动作名称", "Enter an action name"));
    }
    a.exe = a.exe.trim().trim_matches('"').to_string();
    let p = std::path::Path::new(&a.exe);
    if !p.is_absolute() || !LAUNCHABLE_EXTS.contains(&ext_of(&a.exe).as_str()) {
        return Err(crate::tr!("请选择 .exe / .bat / .cmd 程序（完整路径）", "Choose a .exe / .bat / .cmd program (full path)"));
    }
    a.args_template = a.args_template.chars().filter(|c| !c.is_control()).take(MAX_ARGS).collect();
    a.extensions = normalize_extensions(&a.extensions);
    a.id = a.id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(24).collect();
    Ok(a)
}

/// What a right-click hit, as far as custom actions care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionTarget<'a> {
    /// Exactly one file (its lower-case extension).
    File { ext: &'a str },
    /// One folder, or empty space in a folder / on the desktop.
    Folder,
    /// Several items: custom actions are single-target.
    Multi,
}

pub fn action_matches(a: &CustomContextAction, target: ActionTarget) -> bool {
    if !a.enabled || a.exe.is_empty() {
        return false;
    }
    match target {
        ActionTarget::File { ext } => a.extensions.is_empty() || a.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)),
        ActionTarget::Folder => a.for_folders,
        ActionTarget::Multi => false,
    }
}

/// The custom action as the WebView sees it (never the exe path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomActionView {
    pub id: String,
    pub label: String,
    /// Icon URL when the exe's icon is cached.
    pub icon: Option<String>,
}

pub fn matching<'a, 't: 'a>(actions: &'a [CustomContextAction], target: ActionTarget<'t>) -> impl Iterator<Item = &'a CustomContextAction> + 'a {
    actions.iter().filter(move |a| action_matches(a, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(exts: &[&str], for_folders: bool, enabled: bool) -> CustomContextAction {
        CustomContextAction {
            id: "a".into(),
            label: "A".into(),
            exe: r"C:\Tools\a.exe".into(),
            extensions: exts.iter().map(|s| s.to_string()).collect(),
            for_folders,
            enabled,
            ..Default::default()
        }
    }

    #[test]
    fn copy_path_windows_and_unix() {
        let one = [r"C:\a\b".to_string()];
        assert_eq!(format_paths(&one, false), r"C:\a\b");
        assert_eq!(format_paths(&one, true), "C:/a/b");
        let many = [r"C:\Users\u\a.txt".to_string(), r"D:\x y\z".to_string()];
        assert_eq!(format_paths(&many, false), "C:\\Users\\u\\a.txt\r\nD:\\x y\\z");
        assert_eq!(format_paths(&many, true), "C:/Users/u/a.txt\r\nD:/x y/z");
        assert_eq!(format_paths(&[r"\\server\share\f".to_string()], true), "//server/share/f");
        assert_eq!(format_paths(&[], true), "");
    }

    #[test]
    fn run_as_admin_extensions() {
        for e in ["exe", "EXE", "bat", "cmd", "ps1", "msi"] {
            assert!(is_elevatable_ext(e), "{e}");
        }
        for e in ["", "txt", "lnk", "com", "exe.txt"] {
            assert!(!is_elevatable_ext(e), "{e}");
        }
        assert_eq!(elevation_command(r"C:\a\setup.exe", "exe"), Some((r"C:\a\setup.exe".into(), None)));
        assert_eq!(elevation_command(r"C:\a b\x.ps1", "PS1"), Some(("powershell.exe".into(), Some(r#"-NoExit -NoProfile -File "C:\a b\x.ps1""#.into()))));
        assert_eq!(elevation_command(r"C:\i.msi", "msi"), Some(("msiexec.exe".into(), Some(r#"/i "C:\i.msi""#.into()))));
        assert_eq!(elevation_command(r"C:\x.txt", "txt"), None);
    }

    #[test]
    fn matching_rules() {
        let file = |e| ActionTarget::File { ext: e };
        // Empty extensions = every file, but not folders unless for_folders.
        assert!(action_matches(&act(&[], false, true), file("md")));
        assert!(action_matches(&act(&[], false, true), file("")));
        assert!(!action_matches(&act(&[], false, true), ActionTarget::Folder));
        // Extension filter (case-insensitive).
        assert!(action_matches(&act(&["md", "json"], false, true), file("JSON")));
        assert!(!action_matches(&act(&["md", "json"], false, true), file("txt")));
        // for_folders.
        assert!(action_matches(&act(&["md"], true, true), ActionTarget::Folder));
        // Disabled actions and multi-selections never match.
        assert!(!action_matches(&act(&[], true, false), file("md")));
        assert!(!action_matches(&act(&[], true, false), ActionTarget::Folder));
        assert!(!action_matches(&act(&[], true, true), ActionTarget::Multi));
        let list = [act(&["md"], false, true), act(&[], true, true), act(&[], true, false)];
        assert_eq!(matching(&list, file("md")).count(), 2);
        assert_eq!(matching(&list, ActionTarget::Folder).count(), 1);
    }

    #[test]
    fn template_substitution_and_quoting() {
        let (p, d) = (r"C:\My Docs\a b.md", r"C:\My Docs");
        assert_eq!(expand_args(r#""{path}""#, p, d), r#""C:\My Docs\a b.md""#);
        // Unquoted placeholders are quoted for the user.
        assert_eq!(expand_args("--goto {path}", p, d), r#"--goto "C:\My Docs\a b.md""#);
        assert_eq!(expand_args(r#"-w "{dir}" {path}"#, p, d), r#"-w "C:\My Docs" "C:\My Docs\a b.md""#);
        // A drive root's trailing backslash must not escape the closing quote.
        assert_eq!(expand_args(r#""{dir}""#, r"C:\x", r"C:\"), r#""C:\\""#);
        assert_eq!(expand_args("{dir}", r"C:\x", r"C:\"), r#""C:\\""#);
        // Mid-quote placeholder (no quote right after) stays raw.
        assert_eq!(expand_args(r#""{dir}\sub""#, "", r"D:\w"), r#""D:\w\sub""#);
        // Stray quotes / control chars in values are dropped, no argument injection.
        assert_eq!(expand_args("{path}", "a\" --evil \"b", ""), r#""a --evil b""#);
        // Unknown braces and Unicode pass through.
        assert_eq!(expand_args("{x} 打开 {path}", r"C:\文件.md", ""), r#"{x} 打开 "C:\文件.md""#);
        assert_eq!(expand_args("", p, d), "");
    }

    #[test]
    fn validation_and_extension_normalisation() {
        assert_eq!(normalize_extensions(&[".MD".into(), "*.json".into(), " txt ".into(), "md".into(), "".into(), "a b".into()]), vec!["md", "json", "txt"]);
        let ok = validated(CustomContextAction { label: "  Cursor ".into(), exe: r#""C:\c\Cursor.exe""#.into(), ..Default::default() }).unwrap();
        assert_eq!((ok.label.as_str(), ok.exe.as_str()), ("Cursor", r"C:\c\Cursor.exe"));
        assert!(validated(CustomContextAction { label: "x".into(), exe: "Cursor.exe".into(), ..Default::default() }).is_err(), "relative path");
        assert!(validated(CustomContextAction { label: "x".into(), exe: r"C:\a\doc.txt".into(), ..Default::default() }).is_err(), "not a program");
        assert!(validated(CustomContextAction { label: "".into(), exe: r"C:\a\a.exe".into(), ..Default::default() }).is_err());
    }
}
