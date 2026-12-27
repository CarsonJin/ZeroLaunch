//! Primary monitor work area and DPI (`GetMonitorInfoW` / `GetDpiForMonitor`).

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForSystem, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
use zr_core::platform::{MonitorInfo, ScreenRect};

/// Logical baseline DPI (100% scaling).
pub const DEFAULT_DPI: u32 = 96;

/// Converts a Win32 `RECT` (right/bottom exclusive) to a `ScreenRect`.
pub fn rect_to_screen_rect(rect: RECT) -> ScreenRect {
    ScreenRect {
        left: rect.left,
        top: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    }
}

/// Reads both the full monitor bounds (`rcMonitor`) and the work area
/// (`rcWork`) for `monitor`.
pub fn monitor_rects(monitor: HMONITOR) -> Option<(ScreenRect, ScreenRect)> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a valid, correctly sized MONITORINFO.
    let ok = unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool();
    if !ok {
        return None;
    }
    Some((
        rect_to_screen_rect(info.rcMonitor),
        rect_to_screen_rect(info.rcWork),
    ))
}

/// DPI of `monitor`, falling back to the system DPI and then 96.
pub fn monitor_dpi(monitor: HMONITOR) -> u32 {
    let mut x = 0u32;
    let mut y = 0u32;
    // SAFETY: out pointers are valid; any failure falls back below.
    if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) }.is_ok() && x > 0 {
        return x;
    }
    let system = unsafe { GetDpiForSystem() };
    if system > 0 { system } else { DEFAULT_DPI }
}

/// Work area and DPI of the primary monitor.
pub fn primary_monitor_info() -> MonitorInfo {
    // SAFETY: plain Win32 queries; all failures have explicit fallbacks.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if let Some((_, work)) = monitor_rects(monitor) {
            return MonitorInfo {
                work_area: work,
                dpi: monitor_dpi(monitor),
            };
        }
        MonitorInfo {
            work_area: ScreenRect {
                left: 0,
                top: 0,
                width: GetSystemMetrics(SM_CXSCREEN),
                height: GetSystemMetrics(SM_CYSCREEN),
            },
            dpi: {
                let dpi = GetDpiForSystem();
                if dpi > 0 { dpi } else { DEFAULT_DPI }
            },
        }
    }
}

/// Clamps a moving window rectangle wholly inside a work area. When the window
/// is larger than the area, its top-left corner is pinned to the area origin.
pub fn clamp_window_rect_to_work(rect: RECT, work: ScreenRect) -> RECT {
    let width = (rect.right - rect.left).max(1);
    let height = (rect.bottom - rect.top).max(1);
    let work_right = work.left + work.width.max(1);
    let work_bottom = work.top + work.height.max(1);
    let (left, right) = if width >= work.width.max(1) {
        (work.left, work.left + width)
    } else {
        let left = rect.left.min(work_right - width).max(work.left);
        (left, left + width)
    };
    let (top, bottom) = if height >= work.height.max(1) {
        (work.top, work.top + height)
    } else {
        let top = rect.top.min(work_bottom - height).max(work.top);
        (top, top + height)
    };
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

/// Work area of the monitor nearest `hwnd` (used while dragging the popup).
pub fn work_area_for_window(hwnd: windows::Win32::Foundation::HWND) -> ScreenRect {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if let Some((_, work)) = monitor_rects(monitor) {
        return work;
    }
    primary_monitor_info().work_area
}

/// Full primary monitor bounds (`rcMonitor`, including the taskbar area).
pub fn primary_monitor_bounds() -> ScreenRect {
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    monitor_rects(monitor)
        .map(|(full, _)| full)
        .unwrap_or_else(|| primary_monitor_info().work_area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_conversion_uses_exclusive_edges() {
        let rect = RECT {
            left: 10,
            top: 20,
            right: 202,
            bottom: 120,
        };
        assert_eq!(
            rect_to_screen_rect(rect),
            ScreenRect {
                left: 10,
                top: 20,
                width: 192,
                height: 100
            }
        );
    }

    #[test]
    fn clamps_dragged_window_entirely_into_work_area() {
        let work = ScreenRect {
            left: 100,
            top: 50,
            width: 800,
            height: 600,
        };
        let too_far_right = RECT {
            left: 1000,
            top: 100,
            right: 1300,
            bottom: 250,
        };
        assert_eq!(
            clamp_window_rect_to_work(too_far_right, work),
            RECT {
                left: 600,
                top: 100,
                right: 900,
                bottom: 250
            }
        );
        let too_far_left = RECT {
            left: -80,
            top: -40,
            right: 120,
            bottom: 160,
        };
        assert_eq!(
            clamp_window_rect_to_work(too_far_left, work),
            RECT {
                left: 100,
                top: 50,
                right: 300,
                bottom: 250
            }
        );
    }

    #[test]
    fn primary_monitor_reports_positive_dimensions() {
        let info = primary_monitor_info();
        assert!(info.work_area.width > 0);
        assert!(info.work_area.height > 0);
        assert!(info.dpi >= 96 || info.dpi == 0);
    }
}
