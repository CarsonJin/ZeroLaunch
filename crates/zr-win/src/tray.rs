//! Notification-area icon + localized context menu (M3; M24a row 2 adds
//! 设置): Show / Settings / Help / About / Exit. Labels come from the
//! active locale.

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_STATE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, HICON, WM_APP};

/// Tray icon id passed in `NOTIFYICONDATAW::uID`.
pub const TRAY_ICON_ID: u32 = 1;

/// Callback message sent to the window procedure for tray icon events.
pub const WM_APP_TRAY: u32 = WM_APP + 1;

/// Menu command id: show the search box.
pub const CMD_SHOW: usize = 1;
/// Menu command id: exit the process.
pub const CMD_EXIT: usize = 2;
/// Menu command id: open the Help dialog.
pub const CMD_HELP: usize = 3;
/// Menu command id: open the About dialog.
pub const CMD_ABOUT: usize = 4;
/// M24a: menu command id: open (or bump) the settings window.
pub const CMD_SETTINGS: usize = 5;

/// Localized labels for the tray context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuLabels {
    pub show: String,
    pub settings: String,
    pub help: String,
    pub about: String,
    pub exit: String,
}

fn copy_fixed_wide(target: &mut [u16], value: &str) {
    target.fill(0);
    let cap = target.len().saturating_sub(1);
    let mut written = 0;
    for (dst, src) in target.iter_mut().take(cap).zip(value.encode_utf16()) {
        *dst = src;
        written += 1;
    }
    target[written] = 0;
}

fn copy_tip(data: &mut NOTIFYICONDATAW, tip: &str) {
    copy_fixed_wide(&mut data.szTip, tip);
}

/// Adds the tray icon. Returns `true` on success.
pub fn add(hwnd: HWND, icon: HICON, tip: &str) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_APP_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    copy_tip(&mut data, tip);
    unsafe { Shell_NotifyIconW(NIM_ADD, &data).as_bool() }
}

/// Updates the tray tooltip in place. Returns `true` on success.
pub fn update_tooltip(hwnd: HWND, tip: &str) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_TIP,
        ..Default::default()
    };
    copy_tip(&mut data, tip);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() }
}

/// Shows a non-modal tray balloon while preserving the current tooltip.
/// Returns `true` on success. The OS ignores this on older configurations;
/// callers keep the tooltip fallback and warning log.
pub fn show_info(hwnd: HWND, tip: &str, title: &str, text: &str) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_INFO | NIF_TIP,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    copy_tip(&mut data, tip);
    copy_fixed_wide(&mut data.szInfoTitle, title);
    copy_fixed_wide(&mut data.szInfo, text);
    // uVersion aliases the notification version field; NOTIFYICONDATAW V3+
    // accepts uTimeout for balloons. The field is a plain union member in the
    // windows crate, so no unsafe access is required here.
    data.Anonymous.uTimeout = 10_000;
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() }
}

/// Removes the tray icon. Returns `true` on success.
pub fn remove(hwnd: HWND) -> bool {
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    unsafe { Shell_NotifyIconW(NIM_DELETE, &data).as_bool() }
}

/// M19 追加令 II ①: `true` when the shell currently HOLDS our tray icon.
/// A `NIM_MODIFY` touching only `NIF_STATE` (nothing visible changes) fails
/// iff the `(hwnd, uID)` pair is not registered — the registration
/// confirmation the round-15 on-machine evidence demanded: a
/// `NIM_MODIFY(NIF_INFO)` balloon issued before the shell has digested the
/// `NIM_ADD` is swallowed SILENTLY while still returning TRUE, so
/// `show_info` alone can never prove a pop. Callers gate balloon sends on
/// this probe (and re-`add` when it reports false).
pub fn is_registered(hwnd: HWND) -> bool {
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_STATE,
        ..Default::default()
    };
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() }
}

// M13/I3: the M12 `program_icons` helper (fresh exe-icon copy per tray entry)
// is retired — the tray menu is pure text now; row/edit menus still fetch
// their icons at the call site in `window.rs`.

/// Shows the localized tray context menu at the current cursor position.
/// M14/J3 (round-9 redo of M13/I3): PURE TEXT on the dedicated
/// [`crate::menu::MENU_TRAY_COMPACT`] style — no icon column, tight padding.
/// M20/P4 (user round-16: "分割线屡修不好，彻底移除"): the tray menu has NO
/// separator entries AT ALL — not the old 1px hairline, not the M15/K4.1
/// background gap band. Grouping is carried by the natural item order
/// (Show / Help · About / Exit). Commands still arrive as `WM_COMMAND`
/// because tracking runs without `TPM_RETURNCMD`.
pub fn show_menu(
    hwnd: HWND,
    labels: &TrayMenuLabels,
    font: windows::Win32::Graphics::Gdi::HFONT,
    dpi: i32,
) {
    let entries = tray_menu_entries(labels);
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    crate::menu::track_menu(
        hwnd,
        pt.x,
        pt.y,
        entries,
        font,
        dpi,
        false,
        true,
        &crate::menu::MENU_TRAY_COMPACT,
    );
}

/// M20/P4: the ONE tray-menu construction, kept pure so the gate can
/// enumerate it — zero separator entries/rows by assertion (owner-draw gap
/// bands included; the row right-click menus are a separate path and stay
/// unchanged).
fn tray_menu_entries(labels: &TrayMenuLabels) -> Vec<crate::menu::MenuEntry> {
    vec![
        crate::menu::MenuEntry::plain(CMD_SHOW, &labels.show, true),
        crate::menu::MenuEntry::plain(CMD_SETTINGS, &labels.settings, true),
        crate::menu::MenuEntry::plain(CMD_HELP, &labels.help, true),
        crate::menu::MenuEntry::plain(CMD_ABOUT, &labels.about, true),
        crate::menu::MenuEntry::plain(CMD_EXIT, &labels.exit, true),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_command_ids_are_distinct() {
        let ids = [CMD_SHOW, CMD_EXIT, CMD_HELP, CMD_ABOUT, CMD_SETTINGS];
        for (i, a) in ids.iter().enumerate() {
            for b in &ids[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn m20p4_tray_menu_has_zero_separator_entries() {
        // M20/P4 gate (user: 分割线屡修不好，彻底移除): enumerating the tray
        // menu construction must yield EXACTLY the fixed rows — zero separator
        // entries, zero SEP_ID items, zero owner-draw gap bands. Grouping is
        // pure item order. M24a added 设置 as row 2 (still no separator). The
        // row right-click menus are a separate path.
        let labels = TrayMenuLabels {
            show: "显示(&S)".to_string(),
            settings: "设置(&E)".to_string(),
            help: "帮助(&H)".to_string(),
            about: "关于(&A)".to_string(),
            exit: "退出(&X)".to_string(),
        };
        let entries = tray_menu_entries(&labels);
        assert_eq!(
            entries.len(),
            5,
            "tray menu is Show/Settings/Help/About/Exit only"
        );
        for entry in &entries {
            assert!(!entry.separator, "tray menu must not carry separators");
            assert_ne!(entry.id, crate::menu::SEP_ID, "no owner-draw band id");
            assert!(entry.enabled, "all five rows stay clickable");
        }
        let ids: Vec<usize> = entries.iter().map(|e| e.id).collect();
        assert_eq!(
            ids,
            vec![CMD_SHOW, CMD_SETTINGS, CMD_HELP, CMD_ABOUT, CMD_EXIT]
        );
        // Construction-source gate: the whole production file has ZERO
        // separator API call sites left (the row/edit menus live elsewhere).
        let src = crate::src_norm(include_str!("tray.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert!(
            !prod.contains("MenuEntry::separator"),
            "tray.rs production must never build a separator"
        );
        assert!(
            !prod.contains("MF_SEPARATOR"),
            "tray.rs production must never use the shell separator style"
        );
    }

    #[test]
    fn tray_callback_message_does_not_collide_with_wm_app_probes() {
        assert_eq!(WM_APP_TRAY, WM_APP + 1);
        assert_ne!(WM_APP_TRAY, crate::single_instance::WM_APP_SHOW);
        assert_ne!(WM_APP_TRAY, crate::single_instance::WM_APP_QUIT);
        assert_ne!(WM_APP_TRAY, crate::window::WM_APP_PROBE_LAYOUT);
    }

    #[test]
    fn is_registered_denies_an_unregistered_window() {
        // Negative control (nothing is registered for a null HWND, so the
        // NIF_STATE-only probe must report FALSE). The TRUE side needs a live
        // tray icon; it is exercised by the gated UI probes in zr-app, which
        // re-check registration before every balloon send.
        assert!(!is_registered(HWND(std::ptr::null_mut())));
    }

    #[test]
    fn copy_tip_truncates_and_always_nul_terminates() {
        let mut short = NOTIFYICONDATAW::default();
        copy_tip(&mut short, "ZeroLaunch");
        assert_eq!(short.szTip[10], 0);
        assert_eq!(
            String::from_utf16_lossy(&short.szTip[..10]),
            "ZeroLaunch".to_string()
        );

        let cap = short.szTip.len();
        let long = "文".repeat(cap + 50);
        copy_tip(&mut short, &long);
        assert_eq!(short.szTip[cap - 1], 0, "buffer must be NUL terminated");
        assert_eq!(
            short.szTip[..cap - 1]
                .iter()
                .filter(|&&u| u == 0x6587)
                .count(),
            cap - 1,
            "truncated to capacity minus NUL"
        );

        let exact = "A".repeat(cap - 1);
        copy_tip(&mut short, &exact);
        assert_eq!(short.szTip[cap - 1], 0);
        assert_eq!(String::from_utf16_lossy(&short.szTip[..cap - 1]), exact);
    }
}
