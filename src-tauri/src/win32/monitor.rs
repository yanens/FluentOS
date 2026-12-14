//! Multi-monitor topology and mixed-DPI coordinate math (one-shot queries on
//! demand or on topology events — never polled).

use crate::win32::util::hwnd_from;
use windows::core::BOOL;
use windows::Win32::Foundation::{LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorInfo {
    pub handle: isize,
    pub rect: RECT,
    pub work: RECT,
    pub scale: f64,
    pub primary: bool,
}

impl MonitorInfo {
    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        x >= self.rect.left && x < self.rect.right && y >= self.rect.top && y < self.rect.bottom
    }
}

// ───────────────────────────── pure math ─────────────────────────────

/// Physical px → logical (CSS) px for a monitor scale.
pub fn to_logical(px: i32, scale: f64) -> f64 {
    f64::from(px) / scale.max(0.5)
}

/// Logical (CSS) px → physical px, rounding to the nearest device pixel.
pub fn to_physical(logical: f64, scale: f64) -> i32 {
    (logical * scale).round() as i32
}

/// Index of the monitor whose rect contains the given point (falls back to nearest by centre).
pub fn monitor_index_at(monitors: &[MonitorInfo], x: i32, y: i32) -> Option<usize> {
    if let Some(i) = monitors.iter().position(|m| m.contains_point(x, y)) {
        return Some(i);
    }
    monitors
        .iter()
        .enumerate()
        .min_by_key(|(_, m)| {
            let cx = (m.rect.left + m.rect.right) / 2;
            let cy = (m.rect.top + m.rect.bottom) / 2;
            i64::from(cx - x).pow(2) + i64::from(cy - y).pow(2)
        })
        .map(|(i, _)| i)
}

// ───────────────────────────── enumeration ─────────────────────────────

pub fn info_for(hmon: HMONITOR) -> Option<MonitorInfo> {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: valid out-structs; failure handled.
    unsafe {
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return None;
        }
        let (mut dx, mut dy) = (96u32, 96u32);
        let scale = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() { f64::from(dx) / 96.0 } else { 1.0 };
        Some(MonitorInfo {
            handle: hmon.0 as isize,
            rect: mi.rcMonitor,
            work: mi.rcWork,
            scale,
            primary: mi.dwFlags & MONITORINFOF_PRIMARY != 0,
        })
    }
}

/// All monitors (one-shot enumeration on topology events — never polled).
pub fn enumerate() -> Vec<MonitorInfo> {
    unsafe extern "system" fn each(hmon: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam is the &mut Vec passed below, valid during the synchronous call.
        let v = unsafe { &mut *(lparam.0 as *mut Vec<MonitorInfo>) };
        if let Some(m) = info_for(hmon) {
            v.push(m);
        }
        TRUE
    }
    let mut out: Vec<MonitorInfo> = Vec::new();
    // SAFETY: synchronous enumeration with a callback that only touches `out`.
    let ok = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut out as *mut Vec<MonitorInfo> as isize)) };
    if !ok.as_bool() {
        tracing::warn!("EnumDisplayMonitors failed");
    }
    out.sort_by_key(|m| (!m.primary, m.rect.left, m.rect.top));
    out
}

pub fn primary() -> Option<MonitorInfo> {
    enumerate().into_iter().find(|m| m.primary)
}

pub fn monitor_of_window(hwnd: isize) -> Option<MonitorInfo> {
    // SAFETY: MonitorFromWindow tolerates stale handles (returns nearest).
    info_for(unsafe { MonitorFromWindow(hwnd_from(hwnd), MONITOR_DEFAULTTONEAREST) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(l: i32, t: i32, r: i32, b: i32, scale: f64, primary: bool) -> MonitorInfo {
        let rect = RECT { left: l, top: t, right: r, bottom: b };
        MonitorInfo { handle: 0, rect, work: rect, scale, primary }
    }

    #[test]
    fn mixed_dpi_conversion_roundtrips() {
        // 4K @150% next to 1080p @100%.
        assert_eq!(to_physical(128.0, 1.5), 192);
        assert_eq!(to_logical(192, 1.5), 128.0);
        assert_eq!(to_physical(128.0, 1.0), 128);
        assert_eq!(to_logical(3840, 1.5), 2560.0);
        // 125% is not an integer multiple; rounding is to nearest device pixel.
        assert_eq!(to_physical(10.2, 1.25), 13);
        for px in [0, 1, 7, 191, 1439, 2160] {
            for s in [1.0, 1.25, 1.5, 1.75, 2.0] {
                assert_eq!(to_physical(to_logical(px, s), s), px, "px={px} scale={s}");
            }
        }
    }

    #[test]
    fn monitor_lookup_by_point_with_negative_coordinates() {
        let ms = [mon(0, 0, 3840, 2160, 1.5, true), mon(-1920, 0, 0, 1080, 1.0, false)];
        assert_eq!(monitor_index_at(&ms, -5, 1079), Some(1));
        assert_eq!(monitor_index_at(&ms, 0, 0), Some(0));
        // Off-screen point (gap below the shorter monitor) -> nearest centre.
        assert_eq!(monitor_index_at(&ms, -100, 1500), Some(1));
        assert_eq!(monitor_index_at(&[], 0, 0), None);
    }
}
