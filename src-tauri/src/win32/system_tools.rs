//! Built-in 系统工具 category of the `app-drawer`: curated Windows power-user
//! tools and Settings pages, resolved once at startup so only tools present on
//! this PC appear (e.g. `gpedit.msc` only on Pro / Enterprise, PowerShell 7
//! only when installed). Each entry is a regular [`CatalogApp`]
//! (`kind: system`, id `sys-<key>`) with search aliases, so it can be pinned to
//! ★ 常用, added to any category and run as administrator like any app.

use crate::win32::app_catalog::{AppKind, CatalogApp};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Where a tool lives.
#[derive(Debug, Clone, Copy)]
enum Target {
    /// `%SystemRoot%`-relative file (exe or .msc).
    System(&'static str),
    /// `pwsh.exe`: `Program Files\PowerShell\7` or `PATH`.
    Pwsh,
    /// Windows Terminal app-execution alias `wt.exe`.
    Wt,
    /// `rundll32.exe` + arguments; icon from a `%SystemRoot%`-relative file.
    Rundll(&'static str, &'static str),
    /// `ms-settings:` page; icon from `SystemSettings.exe`.
    Settings(&'static str),
}

struct Spec {
    key: &'static str,
    /// 简体中文 name.
    name: &'static str,
    /// English name.
    en: &'static str,
    aliases: &'static [&'static str],
    target: Target,
}

const SPECS: &[Spec] = &[
    Spec { key: "pwsh", name: "PowerShell 7", en: "PowerShell 7", aliases: &["pwsh", "ps7", "powershell"], target: Target::Pwsh },
    Spec { key: "wt", name: "Windows 终端", en: "Windows Terminal", aliases: &["wt", "terminal", "cmd", "zd"], target: Target::Wt },
    Spec { key: "regedit", name: "注册表编辑器", en: "Registry Editor", aliases: &["regedit", "registry", "zcb"], target: Target::System(r"regedit.exe") },
    Spec { key: "services", name: "服务管理", en: "Services", aliases: &["services", "services.msc", "fw"], target: Target::System(r"System32\services.msc") },
    Spec { key: "gpedit", name: "本地组策略", en: "Group Policy Editor", aliases: &["gpedit", "gpedit.msc", "policy", "zcl"], target: Target::System(r"System32\gpedit.msc") },
    Spec { key: "taskmgr", name: "任务管理器", en: "Task Manager", aliases: &["taskmgr", "rwglq"], target: Target::System(r"System32\Taskmgr.exe") },
    Spec { key: "devmgmt", name: "设备管理器", en: "Device Manager", aliases: &["devmgmt", "devmgmt.msc", "device", "sbglq"], target: Target::System(r"System32\devmgmt.msc") },
    Spec { key: "diskmgmt", name: "磁盘管理", en: "Disk Management", aliases: &["diskmgmt", "diskmgmt.msc", "disk", "cpgl"], target: Target::System(r"System32\diskmgmt.msc") },
    Spec {
        key: "env", name: "环境变量", en: "Environment Variables",
        aliases: &["env", "path", "environment", "hjbl"],
        target: Target::Rundll("sysdm.cpl,EditEnvironmentVariables", r"System32\SystemPropertiesAdvanced.exe"),
    },
    Spec { key: "control", name: "控制面板", en: "Control Panel", aliases: &["control", "kzmb"], target: Target::System(r"System32\control.exe") },
    Spec { key: "settings", name: "Windows 设置", en: "Windows Settings", aliases: &["settings", "ms-settings", "sz"], target: Target::Settings("ms-settings:") },
    Spec { key: "network", name: "网络设置", en: "Network Settings", aliases: &["network", "wifi", "wlan", "wl"], target: Target::Settings("ms-settings:network") },
    Spec { key: "apps", name: "已安装的应用", en: "Installed Apps", aliases: &["apps", "uninstall", "appsfeatures", "yygl"], target: Target::Settings("ms-settings:appsfeatures") },
];

/// Machine facts the resolution depends on (injected for tests).
pub struct Env {
    pub system_root: PathBuf,
    pub program_dirs: Vec<PathBuf>,
    pub path_dirs: Vec<PathBuf>,
    pub local_app_data: Option<PathBuf>,
}

impl Env {
    pub fn current() -> Self {
        let var = |v: &str| std::env::var_os(v).map(PathBuf::from);
        Self {
            system_root: var("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows")),
            program_dirs: ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(|v| var(v)).collect(),
            path_dirs: std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default(),
            local_app_data: dirs::data_local_dir(),
        }
    }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// `(exe or URI, args, icon source)` when the tool exists here.
fn locate(t: Target, env: &Env, exists: &dyn Fn(&Path) -> bool) -> Option<(String, Option<String>, Option<String>)> {
    let first = |c: Vec<PathBuf>| c.into_iter().find(|p| exists(p));
    match t {
        Target::System(rel) => {
            let p = env.system_root.join(rel);
            exists(&p).then(|| (s(&p), None, None))
        }
        Target::Pwsh => {
            let mut c: Vec<PathBuf> = env.program_dirs.iter().map(|d| d.join(r"PowerShell\7\pwsh.exe")).collect();
            c.extend(env.path_dirs.iter().map(|d| d.join("pwsh.exe")));
            first(c).map(|p| (s(&p), None, None))
        }
        Target::Wt => {
            let mut c: Vec<PathBuf> = env.local_app_data.iter().map(|l| l.join(r"Microsoft\WindowsApps\wt.exe")).collect();
            c.extend(env.path_dirs.iter().map(|d| d.join("wt.exe")));
            first(c).map(|p| (s(&p), None, None))
        }
        Target::Rundll(args, icon) => {
            let exe = env.system_root.join(r"System32\rundll32.exe");
            let icon = env.system_root.join(icon);
            exists(&exe).then(|| (s(&exe), Some(args.to_string()), exists(&icon).then(|| s(&icon))))
        }
        Target::Settings(uri) => {
            let icon = env.system_root.join(r"ImmersiveControlPanel\SystemSettings.exe");
            Some((uri.to_string(), None, exists(&icon).then(|| s(&icon))))
        }
    }
}

/// The tools present on this machine, in curated order (pure; `exists` injected).
pub fn resolve_tools(env: &Env, exists: &dyn Fn(&Path) -> bool) -> Vec<CatalogApp> {
    SPECS
        .iter()
        .filter_map(|spec| {
            let (exe, args, icon_source) = locate(spec.target, env, exists)?;
            Some(CatalogApp {
                id: format!("sys-{}", spec.key),
                name: crate::i18n::pick(spec.name, spec.en).to_string(),
                kind: AppKind::System,
                exe_path: Some(exe),
                args,
                working_dir: None,
                aumid: None,
                lnk_path: None,
                // Both languages stay searchable whichever is active.
                keywords: spec.aliases.iter().copied().chain([spec.name, spec.en]).map(str::to_string).collect(),
                icon_source,
                added_ms: 0,
            })
        })
        .collect()
}

/// `ms-settings:` pages cannot be elevated and have no file location.
pub fn is_settings_uri(target: &str) -> bool {
    target.to_ascii_lowercase().starts_with("ms-settings:")
}

/// Resolved once (cheap file checks); names follow the current language.
pub fn tools() -> Vec<CatalogApp> {
    resolved()
        .iter()
        .map(|t| {
            let spec = SPECS.iter().find(|s| t.id == format!("sys-{}", s.key));
            CatalogApp { name: spec.map(|s| crate::i18n::pick(s.name, s.en).to_string()).unwrap_or_else(|| t.name.clone()), ..t.clone() }
        })
        .collect()
}

// ───────────────────────────── custom tools ─────────────────────────────

/// File standing behind a custom tool's `target`, for its icon / working
/// directory / Show in Explorer: the path itself when it exists, else a bare
/// command (`eventvwr.msc`, `cmd`) found in `System32` or on `PATH` (with
/// `.exe` / `.msc` / `.cpl` / `.bat` / `.cmd` tried for extension-less names).
pub fn resolve_target_file(target: &str, env: &Env, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let t = target.trim().trim_matches('"');
    if t.is_empty() {
        return None;
    }
    let p = PathBuf::from(t);
    if p.is_absolute() {
        return exists(&p).then_some(p);
    }
    // URIs (`ms-settings:`, `steam://`) and relative paths have no single file.
    if t.contains([':', '\\', '/']) {
        return None;
    }
    let names: Vec<String> = if Path::new(t).extension().is_some() { vec![t.to_string()] } else { ["exe", "msc", "cpl", "bat", "cmd"].iter().map(|e| format!("{t}.{e}")).collect() };
    let dirs = std::iter::once(env.system_root.join("System32")).chain(std::iter::once(env.system_root.clone())).chain(env.path_dirs.iter().cloned());
    dirs.flat_map(|d| names.iter().map(move |n| d.join(n)).collect::<Vec<_>>()).find(|c| exists(c))
}

/// A [`CustomSystemTool`](crate::drawer_config::CustomSystemTool) as a 系统工具
/// catalog entry (pure; `exists` injected). Aliases: the user's keywords plus
/// the target's file name / stem, so search finds it either way.
pub fn custom_tool_app(t: &crate::drawer_config::CustomSystemTool, env: &Env, exists: &dyn Fn(&Path) -> bool) -> CatalogApp {
    let file = resolve_target_file(&t.target, env, exists);
    let local = Path::new(t.target.trim().trim_matches('"')).is_absolute() && file.is_some();
    let icon_source = if is_settings_uri(&t.target) {
        let p = env.system_root.join(r"ImmersiveControlPanel\SystemSettings.exe");
        exists(&p).then(|| s(&p))
    } else {
        file.as_deref().map(s)
    };
    let base = t.target.trim().trim_matches('"').rsplit(['\\', '/']).next().unwrap_or_default().to_string();
    let stem = Path::new(&base).file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let mut keywords = t.keywords.clone();
    for k in [base, stem] {
        if !k.is_empty() && !keywords.iter().any(|x| x.eq_ignore_ascii_case(&k)) {
            keywords.push(k);
        }
    }
    CatalogApp {
        id: t.id.clone(),
        name: t.name.clone(),
        kind: AppKind::System,
        exe_path: Some(t.target.trim().trim_matches('"').to_string()),
        args: Some(t.args.trim().to_string()).filter(|a| !a.is_empty()),
        working_dir: if local { file.as_deref().and_then(Path::parent).map(s) } else { None },
        aumid: None,
        lnk_path: None,
        keywords,
        icon_source,
        added_ms: 0,
    }
}

/// The user's custom tools for this machine (cheap file checks).
pub fn custom_tools(tools: &[crate::drawer_config::CustomSystemTool]) -> Vec<CatalogApp> {
    if tools.is_empty() {
        return Vec::new();
    }
    let env = Env::current();
    tools.iter().map(|t| custom_tool_app(t, &env, &|p| std::fs::symlink_metadata(p).is_ok())).collect()
}

fn resolved() -> &'static [CatalogApp] {
    static TOOLS: OnceLock<Vec<CatalogApp>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        // Links (app-execution aliases) count as present.
        let found = resolve_tools(&Env::current(), &|p| std::fs::symlink_metadata(p).is_ok());
        let has = |k: &str| found.iter().any(|t| t.id == format!("sys-{k}"));
        tracing::info!(
            "system tools: {}/{} found (pwsh={}, gpedit.msc={}, wt={}): {}",
            found.len(),
            SPECS.len(),
            has("pwsh"),
            has("gpedit"),
            has("wt"),
            found.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")
        );
        found
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Env {
        Env {
            system_root: PathBuf::from(r"C:\Windows"),
            program_dirs: vec![PathBuf::from(r"C:\Program Files")],
            path_dirs: vec![PathBuf::from(r"C:\Tools")],
            local_app_data: Some(PathBuf::from(r"C:\Users\u\AppData\Local")),
        }
    }

    #[test]
    fn resolution_filters_missing_tools() {
        // Windows Home: no gpedit.msc, no PowerShell 7, pwsh not on PATH either.
        let present = [
            r"C:\Windows\regedit.exe",
            r"C:\Windows\System32\services.msc",
            r"C:\Windows\System32\Taskmgr.exe",
            r"C:\Windows\System32\devmgmt.msc",
            r"C:\Windows\System32\diskmgmt.msc",
            r"C:\Windows\System32\rundll32.exe",
            r"C:\Windows\System32\SystemPropertiesAdvanced.exe",
            r"C:\Windows\System32\control.exe",
            r"C:\Windows\ImmersiveControlPanel\SystemSettings.exe",
            r"C:\Users\u\AppData\Local\Microsoft\WindowsApps\wt.exe",
        ];
        let exists = |p: &Path| present.iter().any(|x| Path::new(x) == p);
        let tools = resolve_tools(&env(), &exists);
        let ids: Vec<&str> = tools.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["sys-wt", "sys-regedit", "sys-services", "sys-taskmgr", "sys-devmgmt", "sys-diskmgmt", "sys-env", "sys-control", "sys-settings", "sys-network", "sys-apps"]);
        assert!(tools.iter().all(|t| t.kind == AppKind::System));
        let env_vars = tools.iter().find(|t| t.id == "sys-env").unwrap();
        assert_eq!(env_vars.exe_path.as_deref(), Some(r"C:\Windows\System32\rundll32.exe"));
        assert_eq!(env_vars.args.as_deref(), Some("sysdm.cpl,EditEnvironmentVariables"));
        assert_eq!(env_vars.icon_source.as_deref(), Some(r"C:\Windows\System32\SystemPropertiesAdvanced.exe"));
        let net = tools.iter().find(|t| t.id == "sys-network").unwrap();
        assert_eq!(net.exe_path.as_deref(), Some("ms-settings:network"));
        assert!(is_settings_uri(net.exe_path.as_deref().unwrap()) && !is_settings_uri(r"C:\Windows\regedit.exe"));
        // Pro + PowerShell 7 on PATH only.
        let pro = |p: &Path| exists(p) || p == Path::new(r"C:\Windows\System32\gpedit.msc") || p == Path::new(r"C:\Tools\pwsh.exe");
        let tools = resolve_tools(&env(), &pro);
        assert_eq!(tools[0].id, "sys-pwsh");
        assert_eq!(tools[0].exe_path.as_deref(), Some(r"C:\Tools\pwsh.exe"));
        assert!(tools.iter().any(|t| t.id == "sys-gpedit"));
        assert_eq!(tools.len(), SPECS.len());
    }

    #[test]
    fn aliases_are_searchable_keywords() {
        let tools = resolve_tools(&env(), &|_| true);
        let by_alias = |q: &str| tools.iter().filter(|t| t.keywords.iter().any(|k| k == q)).map(|t| t.name.as_str()).collect::<Vec<_>>();
        assert_eq!(by_alias("regedit"), ["注册表编辑器"]);
        assert_eq!(by_alias("pwsh"), ["PowerShell 7"]);
        assert_eq!(by_alias("gpedit"), ["本地组策略"]);
        assert_eq!(by_alias("env"), ["环境变量"]);
        assert_eq!(by_alias("services"), ["服务管理"]);
        // Ids are unique and stable.
        let mut ids: Vec<&str> = tools.iter().map(|t| t.id.as_str()).collect();
        ids.dedup();
        assert_eq!(ids.len(), SPECS.len());
        let json = serde_json::to_value(&tools[0]).unwrap();
        assert_eq!(json["kind"], "system");
        assert_eq!(json["keywords"][0], "pwsh");
    }

    #[test]
    fn names_follow_language_and_both_stay_searchable() {
        use crate::i18n::{with_lang, Lang};
        let en = with_lang(Lang::EnUs, || resolve_tools(&env(), &|_| true));
        let names: Vec<&str> = en.iter().map(|t| t.name.as_str()).collect();
        for n in ["Registry Editor", "Services", "Group Policy Editor", "Task Manager", "Device Manager", "Disk Management", "Environment Variables", "Control Panel", "Windows Settings", "Network Settings", "Installed Apps", "Windows Terminal", "PowerShell 7"] {
            assert!(names.contains(&n), "{n}");
        }
        let reg = en.iter().find(|t| t.id == "sys-regedit").unwrap();
        assert!(reg.keywords.iter().any(|k| k == "注册表编辑器") && reg.keywords.iter().any(|k| k == "Registry Editor") && reg.keywords.iter().any(|k| k == "regedit"));
        let zh = with_lang(Lang::ZhCn, || resolve_tools(&env(), &|_| true));
        assert_eq!(zh.iter().find(|t| t.id == "sys-wt").unwrap().name, "Windows 终端");
        assert_eq!(zh.iter().find(|t| t.id == "sys-pwsh").unwrap().name, "PowerShell 7");
    }

    #[test]
    fn custom_tools_map_to_system_entries_with_icons_and_aliases() {
        use crate::drawer_config::CustomSystemTool;
        let env = Env { system_root: PathBuf::from(r"C:\Windows"), program_dirs: vec![], path_dirs: vec![PathBuf::from(r"D:\bin")], local_app_data: None };
        let present = [r"C:\Windows\System32\eventvwr.msc", r"D:\bin\rg.exe", r"C:\Tools\procexp64.exe", r"C:\Windows\ImmersiveControlPanel\SystemSettings.exe"];
        let exists = |p: &Path| present.iter().any(|x| Path::new(x) == p);
        let tool = |target: &str, kw: &[&str]| CustomSystemTool { id: "sys-custom-0000abcd".into(), name: "T".into(), target: target.into(), args: " -x ".into(), keywords: kw.iter().map(|s| s.to_string()).collect() };
        // Local file: icon from the file, cwd = its folder, file name + stem searchable.
        let a = custom_tool_app(&tool(r"C:\Tools\procexp64.exe", &["进程"]), &env, &exists);
        assert_eq!((a.kind, a.icon_source.as_deref(), a.working_dir.as_deref(), a.args.as_deref()), (AppKind::System, Some(r"C:\Tools\procexp64.exe"), Some(r"C:\Tools"), Some("-x")));
        assert_eq!(a.keywords, vec!["进程", "procexp64.exe", "procexp64"]);
        // Bare commands resolve through System32 / PATH (extension tried) for the icon only.
        let b = custom_tool_app(&tool("eventvwr.msc", &[]), &env, &exists);
        assert_eq!((b.exe_path.as_deref(), b.icon_source.as_deref(), b.working_dir), (Some("eventvwr.msc"), Some(r"C:\Windows\System32\eventvwr.msc"), None));
        assert_eq!(resolve_target_file("rg", &env, &exists), Some(PathBuf::from(r"D:\bin\rg.exe")));
        // ms-settings: Settings icon; unknown / missing targets fall back (no icon source).
        assert_eq!(custom_tool_app(&tool("ms-settings:network", &[]), &env, &exists).icon_source.as_deref(), Some(r"C:\Windows\ImmersiveControlPanel\SystemSettings.exe"));
        assert_eq!(custom_tool_app(&tool(r"Z:\gone\x.exe", &[]), &env, &exists).icon_source, None);
        assert_eq!(resolve_target_file("steam://open", &env, &exists), None);
    }
}
