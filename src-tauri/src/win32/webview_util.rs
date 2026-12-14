//! Small WebView2 helpers shared by the `app-drawer` and `context-overlay` windows:
//! rasterization-scale sync, memory target level and DPI-awareness logging.

use crate::win32::util::{hwnd_from, hwnd_raw};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Manager, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2Controller3, ICoreWebView2ProcessFailedEventArgs, ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
};
use webview2_com::ProcessFailedEventHandler;
use windows::core::Interface;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, GetAwarenessFromDpiAwarenessContext, GetThreadDpiAwarenessContext, SetProcessDpiAwarenessContext, DPI_AWARENESS,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

/// True when `SetProcessDpiAwarenessContext` was refused because the embedded
/// `app.manifest` had already fixed the awareness (the expected path).
static DPI_FROM_MANIFEST: AtomicBool = AtomicBool::new(false);

/// Enforces Per-Monitor-V2 DPI awareness (the manifest declares it too; this
/// covers dev builds launched without the embedded manifest).
pub fn enable_per_monitor_v2() {
    // SAFETY: process-wide setting with no pointer arguments.
    if let Err(e) = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } {
        // ERROR_ACCESS_DENIED simply means the manifest already set it.
        DPI_FROM_MANIFEST.store(true, Ordering::Relaxed);
        tracing::debug!("SetProcessDpiAwarenessContext: {e}");
    }
}

/// `DPI_AWARENESS` value -> readable name (`PerMonitorV2` is detected separately).
pub fn dpi_awareness_name(awareness: i32, per_monitor_v2: bool) -> &'static str {
    match (awareness, per_monitor_v2) {
        (2, true) => "PerMonitorV2",
        (2, false) => "PerMonitor (V1)",
        (1, _) => "SystemAware",
        (0, _) => "Unaware",
        _ => "Invalid",
    }
}

/// Logs the effective DPI awareness of the calling (UI) thread for one window.
pub fn log_dpi_awareness(label: &str, monitor_scale: f64) {
    // SAFETY: read-only queries on the calling thread's awareness context.
    let (awareness, v2) = unsafe {
        let ctx = GetThreadDpiAwarenessContext();
        let a: DPI_AWARENESS = GetAwarenessFromDpiAwarenessContext(ctx);
        (a.0, AreDpiAwarenessContextsEqual(ctx, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).as_bool())
    };
    let source = if DPI_FROM_MANIFEST.load(Ordering::Relaxed) { "embedded manifest" } else { "runtime SetProcessDpiAwarenessContext" };
    let name = dpi_awareness_name(awareness, v2);
    if v2 {
        tracing::info!("[{label}] DPI awareness: {name} (via {source}); monitor.scale = {monitor_scale:.2}");
    } else {
        tracing::warn!("[{label}] DPI awareness: {name} (via {source}), expected PerMonitorV2; monitor.scale = {monitor_scale:.2}");
    }
}

/// True when WebView2's rasterization scale needs to be forced to the monitor's.
pub fn rasterization_mismatch(current: f64, monitor_scale: f64) -> bool {
    (current - monitor_scale).abs() > 0.005
}

/// Keeps a WebView2 rasterizing at its monitor's DPI scale. A WebView created
/// while hidden can latch `RasterizationScale = 1.0` and render a bitmap that
/// DWM stretches (blurry on 125–175 %). Enables monitor-scale detection, forces
/// the scale when it differs and pins the controller bounds to the physical
/// client size. Call after the window has been positioned.
pub fn sync_webview_scale_for(app: &AppHandle, label: &'static str, scale: f64, reason: &'static str) {
    let Some(win) = app.get_webview_window(label) else { return };
    let hwnd = win.hwnd().ok().map(|h| hwnd_raw(HWND(h.0))); // isize: HWND is !Send
    let r = win.with_webview(move |pw| {
        let mut client = RECT::default();
        if let Some(h) = hwnd {
            // SAFETY: our own window; RECT out-param.
            let _ = unsafe { GetClientRect(hwnd_from(h), &mut client) };
        }
        // SAFETY: COM calls on the WebView's UI thread (with_webview dispatches there).
        let result = unsafe {
            pw.controller().cast::<ICoreWebView2Controller3>().and_then(|c| {
                let mut before = 0.0f64;
                c.RasterizationScale(&mut before)?;
                let forced = rasterization_mismatch(before, scale);
                if forced {
                    c.SetRasterizationScale(scale)?;
                }
                // Re-enable after an explicit set so later DPI changes still propagate.
                c.SetShouldDetectMonitorScaleChanges(true)?;
                if client.right > 0 && client.bottom > 0 {
                    pw.controller().SetBounds(RECT { left: 0, top: 0, right: client.right, bottom: client.bottom })?;
                }
                let mut after = 0.0f64;
                c.RasterizationScale(&mut after)?;
                Ok((before, after, forced))
            })
        };
        match result {
            Ok((before, after, forced)) => tracing::debug!(
                "[{label}] WebView2 RasterizationScale = {after:.2} (monitor.scale {scale:.2}, {reason}{}); bounds {}x{} px",
                if forced { format!(", forced from {before:.2}") } else { String::new() },
                client.right,
                client.bottom
            ),
            Err(e) => tracing::warn!("[{label}] WebView2 rasterization sync unavailable ({reason}): {e}"),
        }
    });
    if let Err(e) = r {
        tracing::debug!("with_webview (rasterization) failed: {e}");
    }
}

/// `ICoreWebView2_19::put_MemoryUsageTargetLevel`: LOW while hidden, NORMAL while shown.
pub fn set_memory_level(app: &AppHandle, label: &'static str, low: bool) {
    let Some(win) = app.get_webview_window(label) else { return };
    let r = win.with_webview(move |pw| {
        // SAFETY: COM calls on the WebView's UI thread (with_webview dispatches there).
        let result = unsafe {
            pw.controller().CoreWebView2().and_then(|c| c.cast::<ICoreWebView2_19>()).and_then(|c| {
                c.SetMemoryUsageTargetLevel(if low { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL })
            })
        };
        match result {
            Ok(()) => tracing::debug!("[{label}] memory target level {}", if low { "LOW" } else { "NORMAL" }),
            Err(e) => tracing::debug!("[{label}] MemoryUsageTargetLevel unavailable: {e}"),
        }
    });
    if let Err(e) = r {
        tracing::debug!("with_webview failed: {e}");
    }
}

/// Reloads the renderer after a WebView2 child-process failure.
pub fn install_process_failed_handler(win: &WebviewWindow) {
    let label = win.label().to_string();
    let r = win.with_webview(move |pw| {
        let handler = ProcessFailedEventHandler::create(Box::new(
            move |sender: Option<ICoreWebView2>, args: Option<ICoreWebView2ProcessFailedEventArgs>| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                if let Some(a) = args {
                    // SAFETY: out-param on a live args object.
                    let _ = unsafe { a.ProcessFailedKind(&mut kind) };
                }
                tracing::error!("[{label}] WebView2 process failed (kind {})", kind.0);
                if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                    tracing::error!("[{label}] browser process exited; UI unavailable until restart");
                } else if let Some(wv) = sender {
                    // SAFETY: Reload on the live CoreWebView2 that raised the event.
                    if let Err(e) = unsafe { wv.Reload() } {
                        tracing::error!("[{label}] WebView2 reload failed: {e}");
                    }
                }
                Ok(())
            },
        ));
        let mut token: i64 = 0;
        // SAFETY: registering an event handler on the UI thread.
        let res = unsafe { pw.controller().CoreWebView2().and_then(|c| c.add_ProcessFailed(&handler, &mut token)) };
        if let Err(e) = res {
            tracing::warn!("add_ProcessFailed failed: {e}");
        }
    });
    if let Err(e) = r {
        tracing::warn!("with_webview (ProcessFailed) failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpi_awareness_names() {
        assert_eq!(dpi_awareness_name(2, true), "PerMonitorV2");
        assert_eq!(dpi_awareness_name(2, false), "PerMonitor (V1)");
        assert_eq!(dpi_awareness_name(1, false), "SystemAware");
        assert_eq!(dpi_awareness_name(0, false), "Unaware");
        assert_eq!(dpi_awareness_name(-1, false), "Invalid");
    }

    #[test]
    fn rasterization_scale_mismatch_threshold() {
        assert!(rasterization_mismatch(1.0, 1.5));
        assert!(rasterization_mismatch(1.25, 1.75));
        assert!(!rasterization_mismatch(1.5, 1.5));
        assert!(!rasterization_mismatch(1.249_999, 1.25));
    }
}
