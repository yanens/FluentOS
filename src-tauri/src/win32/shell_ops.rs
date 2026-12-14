//! Shell operations shared by `app-drawer` and `context-overlay`: thumbnails,
//! Recycle-Bin-only deletes, `ShellExecuteW` / AUMID activation, Explorer
//! reveal and the fullscreen-app check.

use crate::win32::icons;
use crate::win32::raii::{ComApartment, OwnedGdiObject};
use crate::win32::util::{class_name, rect_covers, WideString};
use image::RgbaImage;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::core::HRESULT;
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, FileOpenDialog, IApplicationActivationManager, IFileOpenDialog, IShellItemImageFactory, ShellExecuteExW, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_NODEREFERENCELINKS, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
    FOS_FORCEFILESYSTEM, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SIGDN_FILESYSPATH, SHCreateItemFromParsingName, SHFileOperationW,
    SHFreeNameMappings, SHQueryUserNotificationState, ShellExecuteW, AO_NONE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING,
    FO_DELETE, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHFILEOPSTRUCTW, SHNAMEMAPPINGW, SIIGBF, SIIGBF_BIGGERSIZEOK,
    SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsZoomed, GWL_STYLE, SW_SHOWNORMAL, WS_CAPTION, WS_THICKFRAME,
};

/// Logical edge of a file thumbnail (rendered up to 2× for HiDPI).
const THUMB_PX: i32 = 96;

// ───────────────────────────── thumbnails ─────────────────────────────

/// 96px (≤ 192px) PNG thumbnail via `IShellItemImageFactory`. Must run on an STA.
pub fn render_thumb(path: &str) -> Option<Vec<u8>> {
    let wide = WideString::new(path);
    // SAFETY: STA thread; the returned HBITMAP is ours and released by OwnedGdiObject.
    let img = unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(wide.pcwstr(), None).ok()?;
        let flags = SIIGBF(SIIGBF_RESIZETOFIT.0 | SIIGBF_BIGGERSIZEOK.0);
        let hbmp = factory.GetImage(SIZE { cx: THUMB_PX, cy: THUMB_PX }, flags).ok()?;
        let owned = OwnedGdiObject::new(hbmp)?;
        let (w, h) = icons::bitmap_size(owned.raw())?;
        let mut px = icons::bitmap_bgra(hbmp, w, h)?;
        icons::bgra_to_rgba(&mut px);
        icons::unpremultiply_if_needed(&mut px);
        RgbaImage::from_raw(w, h, px)?
    };
    let max = (THUMB_PX as u32) * 2;
    let img = if img.width() > max || img.height() > max {
        let k = f64::from(max) / f64::from(img.width().max(img.height()));
        image::imageops::thumbnail(&img, (f64::from(img.width()) * k).round().max(1.0) as u32, (f64::from(img.height()) * k).round().max(1.0) as u32)
    } else {
        img
    };
    icons::encode_png(&img)
}

// ───────────────────────────── SHFileOperationW ─────────────────────────────

pub fn has_dot_segments(p: &Path) -> bool {
    p.to_string_lossy().split(['\\', '/']).any(|seg| seg == "." || seg == "..")
}

/// Double-NUL-terminated path list for `SHFILEOPSTRUCTW`.
pub fn multi_sz(paths: &[PathBuf]) -> Vec<u16> {
    let mut v = Vec::new();
    for p in paths {
        v.extend(p.as_os_str().to_string_lossy().encode_utf16());
        v.push(0);
    }
    v.push(0);
    if paths.is_empty() {
        v.push(0);
    }
    v
}

/// Runs `SHFileOperationW` on a short-lived STA thread (it may show progress /
/// conflict UI, so never on the UI thread). Returns renamed-on-collision mappings
/// (`lowercase old → new`).
pub async fn shell_file_op(func: u32, from: Vec<PathBuf>, to: Option<PathBuf>, flags: u32) -> Result<HashMap<String, String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("fluent-fileop".into())
        .spawn(move || {
            let _com = ComApartment::init(COINIT_APARTMENTTHREADED).ok();
            let _ = tx.send(run_file_op(func, &from, to.as_deref(), flags));
        })
        .map_err(|e| format!("file operation thread: {e}"))?;
    rx.await.map_err(|_| "file operation thread died".to_string())?
}

fn run_file_op(func: u32, from: &[PathBuf], to: Option<&Path>, flags: u32) -> Result<HashMap<String, String>, String> {
    let from_buf = multi_sz(from);
    let to_buf = to.map(|t| multi_sz(&[t.to_path_buf()]));
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: func,
        pFrom: PCWSTR(from_buf.as_ptr()),
        pTo: to_buf.as_ref().map(|b| PCWSTR(b.as_ptr())).unwrap_or(PCWSTR::null()),
        fFlags: flags as u16,
        ..Default::default()
    };
    // SAFETY: both buffers are double-NUL terminated and outlive the call.
    let r = unsafe { SHFileOperationW(&mut op) };
    let mut renamed = HashMap::new();
    if !op.hNameMappings.is_null() {
        // SAFETY: with FOF_WANTMAPPINGHANDLE the shell returns
        // { UINT count; SHNAMEMAPPINGW* mappings }, freed by SHFreeNameMappings.
        unsafe {
            #[repr(C)]
            struct HandleToMappings {
                count: u32,
                mappings: *const SHNAMEMAPPINGW,
            }
            let h = &*(op.hNameMappings as *const HandleToMappings);
            for i in 0..h.count as usize {
                let m = &*h.mappings.add(i);
                let old = String::from_utf16_lossy(std::slice::from_raw_parts(m.pszOldPath.0, m.cchOldPath.max(0) as usize));
                let new = String::from_utf16_lossy(std::slice::from_raw_parts(m.pszNewPath.0, m.cchNewPath.max(0) as usize));
                renamed.insert(old.to_lowercase(), new);
            }
            SHFreeNameMappings(Some(windows::Win32::Foundation::HANDLE(op.hNameMappings)));
        }
    }
    if r != 0 {
        return Err(format!("shell file operation failed (code {r:#x})"));
    }
    if op.fAnyOperationsAborted.as_bool() {
        return Err("operation cancelled".into());
    }
    Ok(renamed)
}

/// Validates absolute, existing, non-root paths without `.`/`..` segments.
pub fn validate_delete_targets(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut list = Vec::with_capacity(paths.len());
    for p in paths {
        let pb = PathBuf::from(p);
        if !pb.is_absolute() || has_dot_segments(&pb) || pb.parent().is_none() {
            return Err(format!("refusing to delete {p}"));
        }
        std::fs::symlink_metadata(&pb).map_err(|e| format!("{p}: {e}"))?;
        list.push(pb);
    }
    Ok(list)
}

/// Recycle Bin ONLY: `FO_DELETE | FOF_ALLOWUNDO | FOF_WANTNUKEWARNING` (the shell
/// warns before anything would be permanently destroyed, e.g. on drives without a bin).
pub async fn delete_to_recycle_bin(paths: Vec<String>) -> Result<usize, String> {
    let list = validate_delete_targets(&paths)?;
    let n = list.len();
    let flags = FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_WANTNUKEWARNING.0;
    shell_file_op(FO_DELETE, list, None, flags).await?;
    tracing::info!("{n} item(s) sent to the Recycle Bin");
    Ok(n)
}

// ───────────────────────────── launching (STA) ─────────────────────────────

/// `ShellExecuteW` (`"open"`, or `"runas"` when `as_admin`) with optional
/// arguments and working directory. Call from an STA.
pub fn shell_open(target: &str, args: Option<&str>, dir: Option<&str>, as_admin: bool) -> bool {
    let file = WideString::new(target);
    let verb = WideString::new(if as_admin { "runas" } else { "open" });
    let params = args.filter(|a| !a.trim().is_empty()).map(WideString::new);
    let dir = dir.filter(|d| !d.trim().is_empty()).map(WideString::new);
    // SAFETY: STA thread; strings outlive the call.
    let h = unsafe {
        ShellExecuteW(
            None,
            verb.pcwstr(),
            file.pcwstr(),
            params.as_ref().map(|p| p.pcwstr()).unwrap_or(PCWSTR::null()),
            dir.as_ref().map(|d| d.pcwstr()).unwrap_or(PCWSTR::null()),
            SW_SHOWNORMAL,
        )
    };
    let ok = h.0 as isize > 32;
    if !ok {
        tracing::warn!("ShellExecuteW({target}{}) failed with code {}", if as_admin { ", runas" } else { "" }, h.0 as isize);
    }
    ok
}

/// Native Properties sheet (`ShellExecuteExW` "properties" verb with
/// `SEE_MASK_INVOKEIDLIST`) for a file, folder or drive. Call from an STA
/// that keeps pumping messages (the sheet runs on a shell-owned thread).
pub fn show_properties(path: &str) -> bool {
    let file = WideString::new(path);
    let verb = WideString::new("properties");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC,
        lpVerb: verb.pcwstr(),
        lpFile: file.pcwstr(),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: STA thread; the strings outlive the call.
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("Properties for {path} failed: {e}");
            false
        }
    }
}

/// What a native picker selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    /// `*.exe;*.bat;*.cmd;*.com`.
    Program,
    /// A folder (`FOS_PICKFOLDERS`).
    Folder,
    /// Any file.
    AnyFile,
    /// 系统工具 target: executables / system tools first, all files second.
    SystemTool,
}

/// Native `IFileOpenDialog`, modal to `owner`. `Ok(None)` when cancelled.
/// Must run on an STA.
pub fn pick_path(owner: Option<HWND>, title: &str, kind: PickKind) -> Result<Option<String>, String> {
    let name = WideString::new(&crate::tr!("程序 (*.exe; *.bat; *.cmd; *.com)", "Programs (*.exe; *.bat; *.cmd; *.com)"));
    let spec = WideString::new("*.exe;*.bat;*.cmd;*.com");
    let title = WideString::new(title);
    // SAFETY: COM calls on an STA; strings outlive the dialog.
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).map_err(|e| format!("file dialog: {e}"))?;
        let tool_name = WideString::new(&crate::tr!("可执行文件与系统工具", "Executable & System Tools"));
        let tool_spec = WideString::new("*.exe;*.lnk;*.msc;*.cpl;*.bat;*.cmd;*.ps1");
        let all_name = WideString::new(&crate::tr!("所有文件", "All Files"));
        let all_spec = WideString::new("*.*");
        if kind == PickKind::Program {
            dlg.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: name.pcwstr(), pszSpec: spec.pcwstr() }]).map_err(|e| e.to_string())?;
        }
        if kind == PickKind::SystemTool {
            let specs = [COMDLG_FILTERSPEC { pszName: tool_name.pcwstr(), pszSpec: tool_spec.pcwstr() }, COMDLG_FILTERSPEC { pszName: all_name.pcwstr(), pszSpec: all_spec.pcwstr() }];
            dlg.SetFileTypes(&specs).map_err(|e| e.to_string())?;
            // .lnk: return the shortcut itself (launching it keeps its arguments).
            let opts = dlg.GetOptions().map_err(|e| e.to_string())?;
            dlg.SetOptions(opts | FOS_NODEREFERENCELINKS).map_err(|e| e.to_string())?;
        }
        let opts = dlg.GetOptions().map_err(|e| e.to_string())?;
        let extra = if kind == PickKind::Folder { FOS_PICKFOLDERS | FOS_PATHMUSTEXIST } else { FOS_FILEMUSTEXIST };
        dlg.SetOptions(opts | extra | FOS_FORCEFILESYSTEM).map_err(|e| e.to_string())?;
        let _ = dlg.SetTitle(title.pcwstr());
        match dlg.Show(owner) {
            Ok(()) => {}
            Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
            Err(e) => return Err(format!("file dialog: {e}")),
        }
        let item = dlg.GetResult().map_err(|e| e.to_string())?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(|e| e.to_string())?;
        let out = p.to_string().map_err(|e| e.to_string());
        CoTaskMemFree(Some(p.0 as *const _));
        out.map(Some)
    }
}

/// `mini-player` picker: multi-select audio / video files (filter built from
/// `media_registry`), or one folder. Returns the chosen paths (empty =
/// cancelled). Must run on an STA.
pub fn pick_media(owner: Option<HWND>, title: &str, folder: bool) -> Result<Vec<String>, String> {
    let exts = |list: &[&str]| list.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";");
    let all = format!("{};{}", exts(crate::media_registry::AUDIO_EXTS), exts(crate::media_registry::VIDEO_EXTS));
    let media_name = WideString::new(&crate::tr!("音频和视频", "Audio & Video"));
    let media_spec = WideString::new(&all);
    let audio_name = WideString::new(&crate::tr!("音频", "Audio"));
    let audio_spec = WideString::new(&exts(crate::media_registry::AUDIO_EXTS));
    let video_name = WideString::new(&crate::tr!("视频", "Video"));
    let video_spec = WideString::new(&exts(crate::media_registry::VIDEO_EXTS));
    let title = WideString::new(title);
    // SAFETY: COM calls on an STA; strings outlive the dialog.
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).map_err(|e| format!("file dialog: {e}"))?;
        let opts = dlg.GetOptions().map_err(|e| e.to_string())?;
        if folder {
            dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_PATHMUSTEXIST | FOS_FORCEFILESYSTEM).map_err(|e| e.to_string())?;
        } else {
            let specs = [
                COMDLG_FILTERSPEC { pszName: media_name.pcwstr(), pszSpec: media_spec.pcwstr() },
                COMDLG_FILTERSPEC { pszName: audio_name.pcwstr(), pszSpec: audio_spec.pcwstr() },
                COMDLG_FILTERSPEC { pszName: video_name.pcwstr(), pszSpec: video_spec.pcwstr() },
            ];
            dlg.SetFileTypes(&specs).map_err(|e| e.to_string())?;
            dlg.SetOptions(opts | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM).map_err(|e| e.to_string())?;
        }
        let _ = dlg.SetTitle(title.pcwstr());
        match dlg.Show(owner) {
            Ok(()) => {}
            Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(Vec::new()),
            Err(e) => return Err(format!("file dialog: {e}")),
        }
        let items = dlg.GetResults().map_err(|e| e.to_string())?;
        let n = items.GetCount().map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n {
            let Ok(item) = items.GetItemAt(i) else { continue };
            let Ok(p) = item.GetDisplayName(SIGDN_FILESYSPATH) else { continue };
            if let Ok(s) = p.to_string() {
                out.push(s);
            }
            CoTaskMemFree(Some(p.0 as *const _));
        }
        Ok(out)
    }
}

/// Explorer window with `path` selected. Call from an STA.
pub fn reveal_in_explorer(path: &str) -> bool {
    shell_open("explorer.exe", Some(&format!("/select,\"{path}\"")), None, false)
}

/// `IApplicationActivationManager::ActivateApplication` (must run on an STA).
pub fn activate_aumid(aumid: &str) -> bool {
    let id = WideString::new(aumid);
    // SAFETY: STA-thread COM activation.
    let r = unsafe {
        CoCreateInstance::<_, IApplicationActivationManager>(&ApplicationActivationManager, None, CLSCTX_ALL)
            .and_then(|m| m.ActivateApplication(id.pcwstr(), PCWSTR::null(), AO_NONE))
    };
    match r {
        Ok(pid) => {
            tracing::info!("activated {aumid} (pid {pid})");
            true
        }
        Err(e) => {
            tracing::warn!("ActivateApplication({aumid}) failed: {e}");
            false
        }
    }
}

// ───────────────────────────── fullscreen ─────────────────────────────

/// Shell surfaces that are never "a fullscreen app".
pub const SHELL_CLASSES: [&str; 5] = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "FluentOSShellHost"];

/// Coarse `SHQueryUserNotificationState` result relevant to fullscreen detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellFullscreen {
    /// `QUNS_RUNNING_D3D_FULL_SCREEN` / `QUNS_PRESENTATION_MODE`: unconditional.
    Exclusive,
    /// `QUNS_BUSY`: also reported for some maximized windows; needs evidence.
    Busy,
    Other,
}

/// Facts about the foreground window gathered by [`is_fullscreen_active`].
#[derive(Debug, Clone, Copy, Default)]
pub struct FullscreenFacts {
    pub zoomed: bool,
    pub captioned: bool,
    pub thickframe: bool,
    /// Window rect covers its whole monitor rect.
    pub covers_monitor: bool,
}

/// Pure fullscreen verdict. A maximized (`IsZoomed`) or framed window is never
/// fullscreen: custom-titlebar apps (VS Code, Chrome, Terminal) drop `WS_CAPTION`
/// but keep `WS_THICKFRAME`.
pub fn fullscreen_verdict(shell: ShellFullscreen, f: FullscreenFacts) -> bool {
    if shell == ShellFullscreen::Exclusive {
        return true;
    }
    // QUNS_BUSY alone is not trusted: it needs the same borderless evidence.
    !f.zoomed && !f.captioned && !f.thickframe && f.covers_monitor
}

/// Pure: Win11 shell flyout hosts — Start, Search, Quick Settings / Action
/// Center, Widgets, the emoji / touch keyboard — matched on the basename,
/// case-insensitively. Their transparent `CoreWindow` hosts are borderless and
/// monitor-sized, but they are never fullscreen games.
pub fn is_shell_flyout_exe(name: &str) -> bool {
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name);
    ["StartMenuExperienceHost.exe", "SearchHost.exe", "ShellExperienceHost.exe", "Widgets.exe", "TextInputHost.exe"].iter().any(|e| e.eq_ignore_ascii_case(file))
}

/// Is `hwnd` owned by a shell flyout host process?
pub fn is_shell_flyout_window(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    // SAFETY: read-only query.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid != 0 && crate::win32::util::open_limited(pid).and_then(|h| crate::win32::util::process_path(&h)).is_some_and(|p| is_shell_flyout_exe(&p))
}

/// v4.1-Polish 2: screenshot / snip overlay hosts (full-screen, borderless,
/// foreground while capturing) — never a "fullscreen app", and the calendar
/// flyout stays up under them. `name` = basename or full path.
pub fn is_screenshot_overlay_exe(name: &str) -> bool {
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name);
    [
        "ScreenClippingHost.exe",
        "SnippingTool.exe",
        "ScreenSketch.exe",
        "Snipaste.exe",
        "PixPin.exe",
        "ShareX.exe",
        "Flameshot.exe",
        "Greenshot.exe",
        "FSCapture.exe",
        "PicPick.exe",
    ]
    .iter()
    .any(|e| e.eq_ignore_ascii_case(file))
}

/// Is `hwnd` owned by a screenshot overlay host process?
pub fn is_screenshot_overlay_window(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let mut pid = 0u32;
    // SAFETY: read-only query.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid != 0 && crate::win32::util::open_limited(pid).and_then(|h| crate::win32::util::process_path(&h)).is_some_and(|p| is_screenshot_overlay_exe(&p))
}

/// `SHQueryUserNotificationState` OR a borderless, non-maximized foreground window
/// covering its monitor (games, video players, presentations).
pub fn is_fullscreen_active() -> bool {
    // SAFETY: read-only query.
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() || SHELL_CLASSES.contains(&class_name(fg).as_str()) || is_shell_flyout_window(fg) || is_screenshot_overlay_window(fg) {
        return false;
    }
    // SAFETY: simple shell query.
    let shell = match unsafe { SHQueryUserNotificationState() } {
        Ok(s) if s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE => ShellFullscreen::Exclusive,
        Ok(s) if s == QUNS_BUSY => ShellFullscreen::Busy,
        _ => ShellFullscreen::Other,
    };
    if shell == ShellFullscreen::Exclusive {
        return true;
    }
    let mut rect = RECT::default();
    // SAFETY: read-only queries on the foreground window.
    unsafe {
        if GetWindowRect(fg, &mut rect).is_err() {
            return false;
        }
        let style = GetWindowLongPtrW(fg, GWL_STYLE) as u32;
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            return false;
        }
        fullscreen_verdict(
            shell,
            FullscreenFacts {
                zoomed: IsZoomed(fg).as_bool(),
                captioned: style & WS_CAPTION.0 == WS_CAPTION.0,
                thickframe: style & WS_THICKFRAME.0 != 0,
                covers_monitor: rect_covers(&rect, &mi.rcMonitor),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4_1_polish2_screenshot_overlay_hosts() {
        assert!(is_screenshot_overlay_exe(r"C:\Windows\SystemApps\MicrosoftWindows.Client.Core_cw5n1h2txyewy\ScreenClippingHost.exe"));
        assert!(is_screenshot_overlay_exe(r"C:\Program Files\WindowsApps\Microsoft.ScreenSketch_11.2510.31.0_x64__8wekyb3d8bbwe\SnippingTool\SnippingTool.exe"));
        assert!(is_screenshot_overlay_exe("snipaste.EXE"));
        assert!(is_screenshot_overlay_exe(r"D:\Tools\PixPin\PixPin.exe"));
        assert!(is_screenshot_overlay_exe("C:/Program Files/ShareX/ShareX.exe"));
        assert!(is_screenshot_overlay_exe("ScreenSketch.exe") && is_screenshot_overlay_exe("FSCapture.exe") && is_screenshot_overlay_exe("picpick.exe"));
        for other in [r"C:\Windows\explorer.exe", "chrome.exe", "msedge.exe", r"D:\Games\eldenring.exe", "Snipaste.exe.bak", "Snipaste", "ShellExperienceHost.exe", ""] {
            assert!(!is_screenshot_overlay_exe(other), "{other}");
        }
    }

    #[test]
    fn shell_flyout_hosts_are_never_fullscreen_games() {
        assert!(is_shell_flyout_exe(r"C:\Windows\SystemApps\Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy\StartMenuExperienceHost.exe"));
        assert!(is_shell_flyout_exe("searchhost.EXE"));
        assert!(is_shell_flyout_exe(r"C:\x\ShellExperienceHost.exe"));
        assert!(is_shell_flyout_exe("Widgets.exe"));
        assert!(is_shell_flyout_exe(r"C:\Windows\SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\TextInputHost.exe"));
        assert!(!is_shell_flyout_exe(r"C:\Windows\explorer.exe"));
        assert!(!is_shell_flyout_exe(r"D:\Games\Cyberpunk2077.exe"));
        assert!(!is_shell_flyout_exe("vlc.exe"));
        assert!(!is_shell_flyout_exe("NotWidgets.exe"));
    }

    #[test]
    fn maximized_custom_titlebar_is_not_fullscreen() {
        let f = FullscreenFacts { zoomed: true, captioned: false, thickframe: true, covers_monitor: true };
        assert!(!fullscreen_verdict(ShellFullscreen::Other, f));
        assert!(!fullscreen_verdict(ShellFullscreen::Busy, f), "QUNS_BUSY + maximized is not fullscreen");
        assert!(!fullscreen_verdict(ShellFullscreen::Busy, FullscreenFacts { thickframe: false, ..f }));
    }

    #[test]
    fn borderless_cover_is_fullscreen_and_exclusive_always_wins() {
        let f = FullscreenFacts { zoomed: false, captioned: false, thickframe: false, covers_monitor: true };
        assert!(fullscreen_verdict(ShellFullscreen::Other, f));
        assert!(fullscreen_verdict(ShellFullscreen::Busy, f));
        assert!(!fullscreen_verdict(ShellFullscreen::Other, FullscreenFacts { covers_monitor: false, ..f }));
        assert!(!fullscreen_verdict(ShellFullscreen::Busy, FullscreenFacts { captioned: true, ..f }));
        let maximized = FullscreenFacts { zoomed: true, captioned: true, thickframe: true, covers_monitor: true };
        assert!(fullscreen_verdict(ShellFullscreen::Exclusive, maximized));
    }

    #[test]
    fn multi_sz_is_double_nul_terminated() {
        let v = multi_sz(&[PathBuf::from(r"C:\a"), PathBuf::from(r"C:\b")]);
        assert_eq!(&v[v.len() - 2..], &[0, 0]);
        assert_eq!(v.iter().filter(|&&c| c == 0).count(), 3);
        assert_eq!(multi_sz(&[]), vec![0, 0]);
    }

    #[test]
    fn delete_targets_are_validated() {
        assert!(validate_delete_targets(&[r"relative\x.txt".into()]).is_err());
        assert!(validate_delete_targets(&[r"C:\".into()]).is_err(), "never a drive root");
        assert!(validate_delete_targets(&[r"C:\Users\..\Windows".into()]).is_err());
        assert!(has_dot_segments(Path::new(r"C:\a\.\b")));
        assert!(!has_dot_segments(Path::new(r"C:\a\..b\c")));
        let f = std::env::temp_dir().join(format!("fluentos-del-{}.txt", std::process::id()));
        std::fs::write(&f, b"x").unwrap();
        assert_eq!(validate_delete_targets(&[f.to_string_lossy().into_owned()]).unwrap(), vec![f.clone()]);
        let _ = std::fs::remove_file(&f);
    }
}
