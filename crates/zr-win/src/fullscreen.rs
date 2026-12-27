//! Foreground fullscreen detection for the "ignore hotkey in fullscreen"
//! feature (`SHQueryUserNotificationState` + foreground-rect fallback).

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, IsZoomed};
use zr_core::platform::ScreenRect;

/// Coarse classification of `SHQueryUserNotificationState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationState {
    /// `QUNS_RUNNING_D3D_FULL_SCREEN` (exclusive D3D/fullscreen app).
    Fullscreen,
    /// `QUNS_BUSY` (fullscreen app / presentation-like busy state).
    Busy,
    /// `QUNS_PRESENTATION_MODE`.
    Presentation,
    /// Everything else (accepts notifications, quiet time, ...).
    Other,
}

impl NotificationState {
    /// Maps the raw `QUERY_USER_NOTIFICATION_STATE` integer value.
    pub fn from_raw(value: i32) -> Self {
        match value {
            v if v == QUNS_RUNNING_D3D_FULL_SCREEN.0 => NotificationState::Fullscreen,
            v if v == QUNS_BUSY.0 => NotificationState::Busy,
            v if v == windows::Win32::UI::Shell::QUNS_PRESENTATION_MODE.0 => {
                NotificationState::Presentation
            }
            _ => NotificationState::Other,
        }
    }

    /// Whether this state should suppress the global hotkey.
    pub fn blocks_hotkey(self) -> bool {
        matches!(
            self,
            NotificationState::Fullscreen | NotificationState::Busy
        )
    }
}

/// Queries the shell notification state; failures map to `Other`.
pub fn query_notification_state() -> NotificationState {
    // SAFETY: parameterless Win32 query; error fallback is `Other`.
    match unsafe { SHQueryUserNotificationState() } {
        Ok(state) => NotificationState::from_raw(state.0),
        Err(_) => NotificationState::Other,
    }
}

/// Pure geometry check: does `rect` cover the entire `monitor` rectangle?
/// Uses full monitor bounds (not the work area) so an ordinary maximized
/// window (which stops above the taskbar) is not treated as fullscreen.
pub fn rect_covers_monitor(rect: ScreenRect, monitor: ScreenRect) -> bool {
    if monitor.width <= 0 || monitor.height <= 0 {
        return false;
    }
    let rect_right = rect.left.saturating_add(rect.width);
    let rect_bottom = rect.top.saturating_add(rect.height);
    let mon_right = monitor.left.saturating_add(monitor.width);
    let mon_bottom = monitor.top.saturating_add(monitor.height);
    rect.left <= monitor.left
        && rect.top <= monitor.top
        && rect_right >= mon_right
        && rect_bottom >= mon_bottom
}

fn screen_rect_from_win32(rect: RECT) -> ScreenRect {
    ScreenRect {
        left: rect.left,
        top: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    }
}

/// Fallback detection: the foreground window is not a normal maximized window
/// and its window rectangle covers its full monitor bounds.
pub fn foreground_covers_monitor() -> bool {
    // SAFETY: all handles are checked; queries have explicit fallbacks.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        // Ordinary maximized windows are not fullscreen applications.
        if IsZoomed(hwnd).as_bool() {
            return false;
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return false;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let Some((bounds, _)) = crate::monitor::monitor_rects(monitor) else {
            return false;
        };
        rect_covers_monitor(screen_rect_from_win32(rect), bounds)
    }
}

/// Pure decision helper shared by runtime and tests.
pub fn should_ignore_hotkey(
    ignore_when_fullscreen: bool,
    state: NotificationState,
    fallback_fullscreen: bool,
) -> bool {
    ignore_when_fullscreen && (state.blocks_hotkey() || fallback_fullscreen)
}

/// Whether a fullscreen application currently owns the foreground.
pub fn is_fullscreen() -> bool {
    let state = query_notification_state();
    if state.blocks_hotkey() {
        true
    } else {
        foreground_covers_monitor()
    }
}

/// Whether the hotkey should be ignored right now, honoring the config flag.
pub fn should_ignore_hotkey_now(ignore_when_fullscreen: bool) -> bool {
    if !ignore_when_fullscreen {
        return false;
    }
    let state = query_notification_state();
    if state.blocks_hotkey() {
        return true;
    }
    foreground_covers_monitor()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, width: i32, height: i32) -> ScreenRect {
        ScreenRect {
            left,
            top,
            width,
            height,
        }
    }

    #[test]
    fn notification_state_maps_known_values() {
        assert_eq!(
            NotificationState::from_raw(QUNS_RUNNING_D3D_FULL_SCREEN.0),
            NotificationState::Fullscreen
        );
        assert_eq!(
            NotificationState::from_raw(QUNS_BUSY.0),
            NotificationState::Busy
        );
        assert_eq!(
            NotificationState::from_raw(windows::Win32::UI::Shell::QUNS_PRESENTATION_MODE.0),
            NotificationState::Presentation
        );
        assert_eq!(
            NotificationState::from_raw(windows::Win32::UI::Shell::QUNS_ACCEPTS_NOTIFICATIONS.0),
            NotificationState::Other
        );
    }

    #[test]
    fn rect_covers_monitor_requires_full_bounds() {
        let monitor = rect(0, 0, 1920, 1080);
        assert!(rect_covers_monitor(rect(0, 0, 1920, 1080), monitor));
        // Maximized window stops above the taskbar.
        assert!(!rect_covers_monitor(rect(0, 0, 1920, 1040), monitor));
        // Slightly oversized borderless window still covers.
        assert!(rect_covers_monitor(rect(-1, -1, 1922, 1082), monitor));
        // Shifted window does not cover.
        assert!(!rect_covers_monitor(rect(1, 0, 1920, 1080), monitor));
        // Degenerate monitor rectangle never counts.
        assert!(!rect_covers_monitor(rect(0, 0, 10, 10), rect(0, 0, 0, 0)));
    }

    #[test]
    fn should_ignore_hotkey_honors_config_and_state() {
        let m = NotificationState::Fullscreen;
        let b = NotificationState::Busy;
        let o = NotificationState::Other;
        assert!(should_ignore_hotkey(true, m, false));
        assert!(should_ignore_hotkey(true, b, false));
        assert!(!should_ignore_hotkey(false, m, false));
        assert!(!should_ignore_hotkey(false, b, true));
        assert!(should_ignore_hotkey(true, o, true));
        assert!(!should_ignore_hotkey(true, o, false));
        // Presentation mode is not in the plan's blocking set.
        assert!(!should_ignore_hotkey(
            true,
            NotificationState::Presentation,
            false
        ));
    }
}
