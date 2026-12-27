//! M24a (+fix): the modeless Settings window — single instance, native
//! window, fully theme-aware controls.
//!
//! Round-21 user reds restructured the control layer (M24a-fix):
//! * EVERY stateful control is `BS_OWNERDRAW` painted through ONE
//!   `WM_DRAWITEM` funnel in the live theme — native checkboxes under
//!   `WM_CTLCOLORBTN` were dead paint (the brush return is interpreted as a
//!   window handle for checkbox-family styles ⇒ round-21 A1 「全死」), and
//!   native combos/edits kept white faces in the dark theme (A3).
//! * The 4 choice rows are owner-draw buttons that open the SAME
//!   owner-draw popup pipeline the menus use (`menu::track_menu`,
//!   return-cmd mode) — dark/light unified, no `CB_*` state to sync.
//! * Layout is a PURE function of the window DPI (A2): logical pixels ×
//!   `scale96`, height derived from the row ledger (never hardcoded).
//!   M24d/T1: the dialog is a FOUR-TAB ledger — one owner-draw segmented
//!   bar row, four single-column pages sharing its top, and the footer
//!   (status + 恢复默认) below the tallest page; switching tabs only
//!   ShowWindow-swaps pages (no close, no resize, values and unsaved edits
//!   survive). In-page titles (热键/Everything/历史) still share their
//!   section's first row (left column = title, right column = control, per
//!   the user's grid expectation), and the outer size runs
//!   through `AdjustWindowRectEx`. Gates assert containment at 96/125/150%.
//! * The window is a PLAIN top-level (A5: created WITHOUT the popup as
//!   owner) — `BringWindowToTop(main)` on a summon no longer drags it along;
//!   `state.main` is only the config/bridge handle, teardown rides
//!   [`close_live`] from the main WM_DESTROY.
//!
//! Config writes still go ONLY through `crate::window::settings_apply /
//! settings_reset` (the host funnels that edit the file IN PLACE via
//! `zr_core::config::set_key_in_text` — comments, unknown keys and layout
//! survive; the template rewrite lives behind 「恢复默认」 + a confirm) and
//! take effect through the hot-reload chain — no save button, never silent.
//! Entrances (tray `CMD_SETTINGS`, search-box menu `EDIT_CMD_SETTINGS`) both
//! call [`open_or_focus`]: a second trigger BUMPS the live window. Language
//! switching relabels this window in place via `refresh_if_open`, hooked at
//! the tail of `refresh_after_config`.
//!
//! Wox red line: only the generic "settings dialog" interaction concept is
//! referenced; no code or resources were ported.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

use windows::Win32::Foundation::{
    COLORREF, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::HGDIOBJ;
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DEFAULT_GUI_FONT, DRAW_TEXT_FORMAT, DT_CENTER, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, DeleteObject, DrawTextW, FillRect, GetDC, GetStockObject, GetTextExtentPoint32W,
    GetTextMetricsW, HBRUSH, HDC, HFONT, InvalidateRect, NULL_BRUSH, Polyline, ReleaseDC,
    SelectObject, SetBkColor, SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_SELECTED};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
// M24c/C4: EnableWindow/IsWindowEnabled/VK_RETURN live in KeyboardAndMouse
// on 0.62; M24d adds the tab-ring keys + focus move.
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetAsyncKeyState, GetKeyState, IsWindowEnabled, SetFocus, VIRTUAL_KEY,
    VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_LWIN, VK_MENU, VK_RETURN, VK_RIGHT, VK_RWIN,
    VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::CallWindowProcW;
use windows::Win32::UI::WindowsAndMessaging::NCCALCSIZE_PARAMS;
use windows::Win32::UI::WindowsAndMessaging::SWP_FRAMECHANGED;
use windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BN_CLICKED, BS_OWNERDRAW, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW,
    CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOHSCROLL, FindWindowExW, GWL_STYLE,
    GWLP_USERDATA, GWLP_WNDPROC, GetClientRect, GetDlgCtrlID, GetDlgItem, GetParent,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, HMENU, HWND_TOP, IDC_ARROW,
    IsWindow, IsWindowVisible, LoadCursorW, MoveWindow, PostMessageW, RegisterClassExW,
    SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_SHOW, SWP_NOMOVE, SWP_NOSIZE, SendMessageW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED, WM_DRAWITEM, WM_ERASEBKGND, WM_GETFONT,
    WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_MEASUREITEM, WM_NCCALCSIZE, WM_NCCREATE, WM_SETFONT,
    WM_SYSCHAR, WM_SYSKEYDOWN, WNDCLASSEXW, WNDPROC, WS_BORDER, WS_CAPTION, WS_CHILD,
    WS_EX_APPWINDOW, WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU, WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR, w};
use zr_core::config::Config;
use zr_core::i18n::I18n;
use zr_core::layout::scale96;
use zr_core::theme::Theme;

/// Window class of the settings dialog (gated probes FindWindowExW this).
pub const SETTINGS_CLASS_NAME: &str = "ZeroLaunchSettings";

/// SS_CENTERIMAGE (winuser.h 0x0200): centers single-line STATIC text
/// vertically inside its window rect — B1 row-centerline partner of the
/// shared-height `compute_layout` boxes. Raw-constant precedent:
/// `docs/dev-notes.md` M24a-fix2 section.
const SS_CENTERIMAGE: u32 = 0x0200;

/// SS_RIGHT (winuser.h 0x0002): right-aligned STATIC (wraps like SS_LEFT,
/// just flush-right) — M24i/S1 the bottom-right anchored status row reads
/// “grow up from the corner”, so the text hugs the same edge as the
/// content column. Raw-constant precedent: SS_CENTERIMAGE above.
const SS_RIGHT: u32 = 0x0002;

/// Gated-test probe: SendMessageTimeoutW returns the owner-draw checkbox
/// states as a bitmask (bit `i` = `CHECK_IDS[i]`; the boxes carry no native
/// BST state any more, so the UI-side flip is only observable here — round-21
/// A1 requires asserting the FLIP, not just the disk write).
pub const WM_APP_PROBE_CHECKS: u32 = WM_APP + 40;

// Control ids (kept stable from M24a so binding/combo gates and the gated
// interaction cases survive the owner-draw restructure). M24d/T1: ids
// 10/11/52/68 (常规/搜索/外观/命令行 group titles) are RETIRED — the tab bar
// carries those captions; the numbers stay reserved, never reused.
const ID_GRP_EVERYTHING: usize = 12;
const ID_GRP_HISTORY: usize = 13;
const ID_COMBO_LANG: usize = 21;
const ID_COMBO_THEME: usize = 23;
const ID_CHK_AUTOSTART: usize = 24;
const ID_CHK_SHOW_START: usize = 25;
const ID_CHK_HIDE_FOCUS: usize = 26;
const ID_CHK_IGNORE_FULL: usize = 27;
const ID_EDIT_EDITOR: usize = 29;
const ID_BTN_BROWSE: usize = 30;
const ID_CHK_PINYIN: usize = 31;
const ID_COMBO_MODE: usize = 33;
const ID_EDIT_SMAX: usize = 35;
const ID_EDIT_DEBOUNCE: usize = 37;
const ID_CHK_EVERY: usize = 38;
const ID_EDIT_EMAX: usize = 40;
const ID_COMBO_LQ: usize = 42;
const ID_STATUS: usize = 50;
const ID_BTN_RESET: usize = 51;

// M24b ids: 热键区 (hotkey) / 命令行 checks + command rows.
// M24c/C1/C2/C3: the slider ids (53/55/57), the percent labels (54/56/58),
// the box/row label+edits (59-61), the font edit (63) and the show_icons
// check (65) are RETIRED — the numbers stay reserved, never reused.
// M24d/T1: 52/68 (外观/命令行 group titles) retired with the two-column
// grid — the tab bar carries those captions (same reserved rule).
const ID_LBL_FONT: usize = 62;
const ID_CHK_SCROLLBAR: usize = 64;
const ID_GRP_HOTKEY: usize = 66;
const ID_EDIT_HOTKEY: usize = 67;
/// M25: the capture-style entry button (right of the binding box).
const ID_BTN_HOTKEY_CAPTURE: usize = 96;
const ID_CHK_SHOW_CONSOLE: usize = 69;
const ID_CHK_ALLOW_MULTI: usize = 70;
const ID_CHK_PAUSE_EXIT: usize = 71;
const ID_LBL_WDIR: usize = 72;
const ID_EDIT_WDIR: usize = 73;
const ID_BTN_BROWSE_DIR: usize = 74;
const ID_LBL_SHELL_EXE: usize = 75;
const ID_EDIT_SHELL_EXE: usize = 76;
const ID_BTN_BROWSE_EXE: usize = 77;
const ID_LBL_SHELL_ARGS: usize = 78;
const ID_EDIT_SHELL_ARGS: usize = 79;
const ID_LBL_PRESET: usize = 80;
const ID_COMBO_PRESET: usize = 81;
const ID_LBL_WIDTH: usize = 83;
const ID_LBL_TOP: usize = 84;
const ID_LBL_TOTAL: usize = 85;
// M24c/C1: the three ratio sliders became FOUR-LEVEL choice buttons, and
// the font number edit joined the same funnel (C2 master knob).
const ID_COMBO_WIDTH: usize = 86;
const ID_COMBO_TOP: usize = 87;
const ID_COMBO_TOTAL: usize = 88;
const ID_COMBO_FONT: usize = 89;

// M24d/T1: the top segmented tab bar (four owner-draw buttons, ONE row,
// captions reuse the group keys — 常规/外观/命令行/搜索). The four duplicate
// group-title STATICs it replaces are RETIRED: ids 10/11/52/68 stay reserved,
// never reused (slider precedent). IDs stay below MENU_CMD_BASE (100) so the
// WM_COMMAND id spaces cannot collide.
const ID_TAB_GENERAL: usize = 90;
const ID_TAB_APPEARANCE: usize = 91;
const ID_TAB_CMD: usize = 92;
const ID_TAB_SEARCH: usize = 93;
const ID_LBL_LANG: usize = 94;
// M24f/P4: the pinyin row gained a field-column LABEL (不再裸勾选) — the box
// itself moves to the field column with an empty caption.
const ID_LBL_PINYIN: usize = 95;
// M24g/Q4: 勾选行统一形态 — EVERY check row carries a label-column STATIC
// naming the meaning, while the box reads the shared short caption
// (settings.enable). The eight new ids take the free slots under
// MENU_CMD_BASE (42 = the last-query combo, 50/51 the footer; 41 completes
// the set). IDs 10/11/52/68/53-61/63/65/82 stay retired, never reused.
const ID_LBL_AUTOSTART: usize = 43;
const ID_LBL_SHOW_START: usize = 44;
const ID_LBL_HIDE_FOCUS: usize = 45;
const ID_LBL_IGNORE_FULL: usize = 46;
const ID_LBL_SCROLLBAR: usize = 47;
const ID_LBL_SHOW_CONSOLE: usize = 48;
const ID_LBL_ALLOW_MULTI: usize = 49;
const ID_LBL_PAUSE_EXIT: usize = 41;
const TAB_IDS: [usize; 4] = [ID_TAB_GENERAL, ID_TAB_APPEARANCE, ID_TAB_CMD, ID_TAB_SEARCH];

/// M24d page membership (pure single source): 0=常规 1=外观 2=命令行
/// 3=搜索; `None` = globally visible (footer + tab bar). Every laid-out id
/// MUST land here — the unit gate pins the coverage.
pub fn control_page(id: usize) -> Option<usize> {
    match id {
        ID_LBL_LANG | ID_COMBO_LANG | 22 | ID_COMBO_THEME | ID_CHK_AUTOSTART
        | ID_CHK_SHOW_START | ID_CHK_HIDE_FOCUS | ID_CHK_IGNORE_FULL | ID_GRP_HOTKEY
        | ID_EDIT_HOTKEY | ID_BTN_HOTKEY_CAPTURE | ID_GRP_HISTORY | ID_COMBO_LQ | 28
        | ID_EDIT_EDITOR | ID_BTN_BROWSE
        // M24g/Q4 row labels (常规四勾选).
        | ID_LBL_AUTOSTART | ID_LBL_SHOW_START | ID_LBL_HIDE_FOCUS | ID_LBL_IGNORE_FULL => {
            Some(0)
        }
        ID_LBL_WIDTH | ID_COMBO_WIDTH | ID_LBL_TOP | ID_COMBO_TOP | ID_LBL_TOTAL
        | ID_COMBO_TOTAL | ID_LBL_FONT | ID_COMBO_FONT | ID_CHK_SCROLLBAR
        // M24g/Q4 row label (外观滚动条).
        | ID_LBL_SCROLLBAR => Some(1),
        ID_CHK_SHOW_CONSOLE | ID_CHK_ALLOW_MULTI | ID_CHK_PAUSE_EXIT | ID_LBL_PRESET
        | ID_COMBO_PRESET | ID_LBL_WDIR | ID_EDIT_WDIR | ID_BTN_BROWSE_DIR | ID_LBL_SHELL_EXE
        | ID_EDIT_SHELL_EXE | ID_BTN_BROWSE_EXE | ID_LBL_SHELL_ARGS | ID_EDIT_SHELL_ARGS
        // M24g/Q4 row labels (命令行三勾选).
        | ID_LBL_SHOW_CONSOLE | ID_LBL_ALLOW_MULTI | ID_LBL_PAUSE_EXIT => Some(2),
        // M24f/P4: the history row MOVED OUT to the general page (no orphans);
        // the pinyin label (95) joined the search page.
        32 | ID_COMBO_MODE | ID_LBL_PINYIN | ID_CHK_PINYIN | 34 | ID_EDIT_SMAX | 36
        | ID_EDIT_DEBOUNCE | ID_GRP_EVERYTHING | ID_CHK_EVERY | 39 | ID_EDIT_EMAX => Some(3),
        _ => None,
    }
}

/// M24d gated probe: the LIVE active tab index (0..=3).
pub const WM_APP_PROBE_TAB: u32 = WM_APP + 43;

// M24c/C1/C2 + M24c-fix/F1 level sets (logical domain; the disk values are
// exactly these). width 100% is legal → `config::RATIO_MAX` moved 0.9 → 1.0.
// F1 ORTHOGONALITY: top tops out at 0.35 so every top×total grid point sums
// to ≤ 0.95 — the cross-sum guard can never fire on a level pick, and the
// retired 0.45 shows as the nearest legal 35 (+ off-level hint, file kept).
const WIDTH_LEVELS: [f64; 4] = [0.25, 0.50, 0.75, 1.00];
const TOP_LEVELS: [f64; 3] = [0.15, 0.25, 0.35];
const TOTAL_LEVELS: [f64; 4] = [0.30, 0.40, 0.50, 0.60];
const FONT_LEVELS: [i32; 4] = [14, 18, 22, 28];
/// Disk strings (two decimals — the factory template's own precision).
const WIDTH_VALUES: [&str; 4] = ["0.25", "0.50", "0.75", "1.00"];
const TOP_VALUES: [&str; 3] = ["0.15", "0.25", "0.35"];
const TOTAL_VALUES: [&str; 4] = ["0.30", "0.40", "0.50", "0.60"];
const FONT_VALUES: [&str; 4] = ["14", "18", "22", "28"];
/// Percent captions need no i18n (digits + %).
const WIDTH_OPTIONS: [&str; 4] = ["25%", "50%", "75%", "100%"];
const TOP_OPTIONS: [&str; 3] = ["15%", "25%", "35%"];
const TOTAL_OPTIONS: [&str; 4] = ["30%", "40%", "50%", "60%"];

/// Nearest level index for a legacy hand-edited value (pure; the face shows
/// it and the status line HINTS that a save snaps to the level — never a
/// silent rewrite while the user only opens the window).
pub fn nearest_level(levels: &[f64], value: f64) -> usize {
    levels
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            ((**a - value).abs())
                .partial_cmp(&(**b - value).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// Font-knob twin of [`nearest_level`] (integer domain).
pub fn nearest_font_level(value: i32) -> usize {
    nearest_level(&FONT_LEVELS.map(|v| v as f64), value as f64)
}

/// M24c-fix/F2: a level pick the LIVE config cannot keep (legacy hand-edited
/// neighbour pushes `top + total` past 1.0) must be ANNOUNCED, never shown as
/// a silently re-seeded face. Pure: Some(effective-percent) when the adopted
/// value differs from the picked one, None when nothing moved.
pub fn clamp_notice(picked: f64, effective: f64) -> Option<i32> {
    ((picked - effective).abs() > 1e-9).then(|| (effective * 100.0).round() as i32)
}

/// M24c/C4: the preset LOCK predicate (pure) — anything but 「自定义」
/// freezes the two shell edits (「preset=cmd/PowerShell ⇒ 只读展示」).
pub fn shell_locked(preset_idx: usize) -> bool {
    preset_idx != 2
}

/// M24d/T2 (pure): per-row OFF-LEVEL flags in DISPLAY ORDER — width,
/// popup position, total height, font size. A row is off-level when the
/// nearest level differs from the LIVE config value (exact float compare:
/// the level strings round-trip, see `m24c_level_sets_…`).
pub fn level_off_flags(cfg: &Config) -> [bool; 4] {
    [
        WIDTH_LEVELS[nearest_level(&WIDTH_LEVELS, cfg.ui.width_ratio)] != cfg.ui.width_ratio,
        TOP_LEVELS[nearest_level(&TOP_LEVELS, cfg.ui.top_ratio)] != cfg.ui.top_ratio,
        TOTAL_LEVELS[nearest_level(&TOTAL_LEVELS, cfg.ui.total_height_ratio)]
            != cfg.ui.total_height_ratio,
        FONT_LEVELS[nearest_font_level(cfg.ui.font_size)] != cfg.ui.font_size,
    ]
}

/// M24d/T2 (pure): the NAMED off-level hint — 「宽度、出现位置 当前值不在
/// 档位上…」. Row names come from the DISPLAY-STRING single source
/// (settings.width_ratio/top_ratio/height_ratio/font_scroll_labels, zh+en);
/// on-level rows are never named. `None` when every row sits on a level.
pub fn level_hint(cfg: &Config, labels: &SettingsUiLabels) -> Option<String> {
    let flags = level_off_flags(cfg);
    let mut names: Vec<&str> = Vec::new();
    for (off, name) in [
        (flags[0], labels.width_ratio.as_str()),
        (flags[1], labels.top_ratio.as_str()),
        (flags[2], labels.height_ratio.as_str()),
        (flags[3], labels.font_scroll_labels.as_str()),
    ] {
        if off {
            names.push(name);
        }
    }
    if names.is_empty() {
        return None;
    }
    Some(
        labels
            .level_note
            .replace("{rows}", &names.join(&labels.level_note_sep)),
    )
}

/// M24b-fix item 1 gated probe: 1 = the status line currently carries an
/// ERROR-class message (theme red), 0 = INFO class (secondary_text dim).
pub const WM_APP_PROBE_STATUS_ERR: u32 = WM_APP + 42;

/// M24c/C1+C2 gated probe (replaces the retired slider probe on the same
/// WM_APP+41 slot): byte k of the reply carries the LIVE level index (0..=3)
/// of the k-th selector — width, top, total, font.
pub const WM_APP_PROBE_LEVELS: u32 = WM_APP + 41;

/// WM_COMMAND notification code for the hotkey edit subclass (0x09.. are
/// outside every real EN_*/BN_* value used by this dialog).
/// The hotkey edit's subclass forwards ENTER as this code (task-book:
/// 「失焦/回车触发」— EN_KILLFOCUS already rides the standard path).
const HOTKEY_ENTER_CODE: usize = 0x0B00;
/// M25: capture-forward codes on the SAME WM_COMMAND channel (subclass →
/// parent): a pressed chord (lparam = VK) and a focus-loss cancel.
const HOTKEY_CHORD_CODE: usize = 0x0C00;
const HOTKEY_LOSTFOCUS_CODE: usize = 0x0C01;

// M24c/C1: the custom slider class (the old "ZeroLaunch…" trackbar) was
// retired with the sliders — class registration, proc, tracking and probe
// all deleted.

// EN_* notification code (the windows crate does not export EN_KILLFOCUS for
// WM_COMMAND hiwords in 0.62; the value is a stable winuser define).
const EN_KILLFOCUS: usize = 0x0200;

// Track-menu ids for the owner-draw choice buttons (BN_CLICKED path).
const MENU_CMD_BASE: usize = 100;

/// Logical design tokens (96dpi base; EVERY one scales through `scale96`).
const L_MARGIN: i32 = 16;
// M24e/L3: the label column is the MEASURED longest string (LayoutMetrics),
// the old fixed 200-logical-px L_LABEL_W token was retired with the grid.
const L_GAP: i32 = 10;
const L_FIELD_W: i32 = 260;
const L_ROW: i32 = 34;
const L_GROUP_GAP: i32 = 14;
const L_CTRL_H: i32 = 26;
const L_BROWSE_W: i32 = 88;
// M24f/P1+P3: the fixed 110-px number-edit token retired — number fields
// EXPAND to the field column like every other row; the fixed 160-px reset
// token retired too — 恢复默认 now rides the nav column at the measured
// tab_w (同列同宽). Both tokens stay documented here, never reused.
// M24d: the two-column grid was replaced by the 4-tab ledger — ONE column
// (label+field) per page, the window height sized to the TALLEST page once
// (禁切 tab 窗体跳动); L_GUTTER was retired with it.
// M24e/L1: vertical tab stack — 2 logical px between segments (无缝观感).
const L_TAB_STEP: i32 = 2;
// M24e/L1+L2: horizontal gap tab-column → label-column AND top-band height
// margin (ONE token, both band gaps).
const L_PAGE_GAP: i32 = 14;

/// All user-visible strings of the settings window (built from the live
/// locale; part of `UiLabels` so a language reload reaches it instantly).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsUiLabels {
    pub title: String,
    pub group_general: String,
    pub group_search: String,
    // M24g/Q4: settings.group_everything retired — the Everything row now
    // reads its MEANING label (everything_enabled) beside the shared 启用 box
    // (key DELETED in both locales, 申报).
    // M24f/P4: settings.group_history retired — the row moved into 常规 and
    // reads settings.last_query; the key is DELETED from both locales (申报).
    pub language: String,
    pub lang_system: String,
    pub lang_zh: String,
    pub lang_en: String,
    pub theme: String,
    pub theme_light: String,
    pub theme_dark: String,
    pub autostart: String,
    pub show_on_startup: String,
    pub hide_on_focus_loss: String,
    pub ignore_hotkey_fullscreen: String,
    pub editor_path: String,
    pub browse: String,
    /// M24g/Q4: the shared short caption of all ten check boxes (启用/Enable)
    /// — the label column carries each row's meaning instead.
    pub enable: String,
    pub pinyin: String,
    pub search_mode: String,
    pub mode_in: String,
    pub mode_regex: String,
    pub search_max: String,
    pub debounce_ms: String,
    pub everything_enabled: String,
    pub everything_max: String,
    pub last_query: String,
    pub lq_select_all: String,
    pub lq_keep: String,
    pub lq_clear: String,
    pub reset: String,
    pub reset_title: String,
    pub reset_confirm: String,
    pub saved: String,
    pub write_failed: String,
    pub invalid_number: String,
    pub pick_editor: String,
    pub filter_apps: String,
    pub filter_all: String,
    pub tray_entry: String,
    pub edit_entry: String,
    // --- M24b: command / hotkey / appearance zones ---
    pub group_cmd: String,
    pub group_hotkey: String,
    pub group_appearance: String,
    pub show_console: String,
    pub allow_multiline: String,
    pub pause_on_exit: String,
    pub working_dir: String,
    pub shell_exe: String,
    pub shell_arguments: String,
    pub shell_preset: String,
    pub preset_cmd: String,
    pub preset_powershell: String,
    pub preset_custom: String,
    pub exe_missing_warn: String,
    pub hotkey_binding: String,
    pub hotkey_invalid: String,
    pub hotkey_conflict: String,
    // M25: capture-style entry — idle + in-capture button captions.
    pub hotkey_capture: String,
    pub hotkey_capturing: String,
    pub width_ratio: String,
    pub top_ratio: String,
    pub height_ratio: String,
    pub font_scroll_labels: String,
    pub scrollbar: String,
    // --- M24c: the font knob levels + the two settings hint lines ---
    pub font_small: String,
    pub font_medium: String,
    pub font_large: String,
    pub font_xl: String,
    pub level_note: String,
    /// M24d/T2: the row-name joiner of the NAMED off-level hint (「、」 for
    /// zh, ", " for en). DERIVED from the resolved language — not a locale
    /// key, so the keyed surface stays at 69 (M24f count).
    pub level_note_sep: String,
    pub retired_note: String,
    /// M24c-fix/F2: 「受屏幕限制已调整为 {pct}」— the visible announcement
    /// whenever the live config cannot keep the picked level (sum guard).
    pub clamp_note: String,
}

impl SettingsUiLabels {
    pub fn from_i18n(i18n: &I18n) -> Self {
        Self {
            title: i18n.t("settings.title"),
            group_general: i18n.t("settings.group_general"),
            group_search: i18n.t("settings.group_search"),
            language: i18n.t("settings.language"),
            lang_system: i18n.t("settings.lang_system"),
            lang_zh: i18n.t("settings.lang_zh"),
            lang_en: i18n.t("settings.lang_en"),
            theme: i18n.t("settings.theme"),
            theme_light: i18n.t("settings.theme_light"),
            theme_dark: i18n.t("settings.theme_dark"),
            autostart: i18n.t("settings.autostart"),
            show_on_startup: i18n.t("settings.show_on_startup"),
            hide_on_focus_loss: i18n.t("settings.hide_on_focus_loss"),
            ignore_hotkey_fullscreen: i18n.t("settings.ignore_hotkey_fullscreen"),
            editor_path: i18n.t("settings.editor_path"),
            browse: i18n.t("settings.browse"),
            enable: i18n.t("settings.enable"),
            pinyin: i18n.t("settings.pinyin"),
            search_mode: i18n.t("settings.search_mode"),
            mode_in: i18n.t("settings.mode_in"),
            mode_regex: i18n.t("settings.mode_regex"),
            search_max: i18n.t("settings.search_max"),
            debounce_ms: i18n.t("settings.debounce_ms"),
            everything_enabled: i18n.t("settings.everything_enabled"),
            everything_max: i18n.t("settings.everything_max"),
            last_query: i18n.t("settings.last_query"),
            lq_select_all: i18n.t("settings.lq_select_all"),
            lq_keep: i18n.t("settings.lq_keep"),
            lq_clear: i18n.t("settings.lq_clear"),
            reset: i18n.t("settings.reset"),
            reset_title: i18n.t("settings.reset_title"),
            reset_confirm: i18n.t("settings.reset_confirm"),
            saved: i18n.t("settings.saved"),
            write_failed: i18n.t("settings.write_failed"),
            invalid_number: i18n.t("settings.invalid_number"),
            pick_editor: i18n.t("settings.pick_editor"),
            filter_apps: i18n.t("settings.filter_apps"),
            filter_all: i18n.t("settings.filter_all"),
            tray_entry: i18n.t("tray.settings"),
            edit_entry: i18n.t("edit.settings"),
            group_cmd: i18n.t("settings.group_cmd"),
            group_hotkey: i18n.t("settings.group_hotkey"),
            group_appearance: i18n.t("settings.group_appearance"),
            show_console: i18n.t("settings.show_console"),
            allow_multiline: i18n.t("settings.allow_multiline"),
            pause_on_exit: i18n.t("settings.pause_on_exit"),
            working_dir: i18n.t("settings.working_dir"),
            shell_exe: i18n.t("settings.shell_exe"),
            shell_arguments: i18n.t("settings.shell_arguments"),
            shell_preset: i18n.t("settings.shell_preset"),
            preset_cmd: i18n.t("settings.preset_cmd"),
            preset_powershell: i18n.t("settings.preset_powershell"),
            preset_custom: i18n.t("settings.preset_custom"),
            exe_missing_warn: i18n.t("settings.exe_missing_warn"),
            hotkey_binding: i18n.t("settings.hotkey_binding"),
            hotkey_invalid: i18n.t("settings.hotkey_invalid"),
            hotkey_conflict: i18n.t("settings.hotkey_conflict"),
            hotkey_capture: i18n.t("settings.hotkey_capture"),
            hotkey_capturing: i18n.t("settings.hotkey_capturing"),
            width_ratio: i18n.t("settings.width_ratio"),
            top_ratio: i18n.t("settings.top_ratio"),
            height_ratio: i18n.t("settings.height_ratio"),
            font_scroll_labels: i18n.t("settings.font_scroll_labels"),
            scrollbar: i18n.t("settings.scrollbar"),
            font_small: i18n.t("settings.font_small"),
            font_medium: i18n.t("settings.font_medium"),
            font_large: i18n.t("settings.font_large"),
            font_xl: i18n.t("settings.font_xl"),
            level_note: i18n.t("settings.level_note"),
            // M24d/T2: derived joiner (NOT an i18n.t lookup — the keyed
            // surface stays 69 (M24f); see m24a_settings_labels_surface_is_fully_keyed).
            level_note_sep: if i18n.language().starts_with("zh") {
                "、".to_string()
            } else {
                ", ".to_string()
            },
            retired_note: i18n.t("settings.retired_note"),
            clamp_note: i18n.t("settings.clamp_note"),
        }
    }
}

/// Snapshot handed from the main window to the settings window on
/// open/refresh (labels + live theme palette + live config).
pub struct SettingsView {
    pub labels: SettingsUiLabels,
    pub theme: Theme,
    pub bg: COLORREF,
    pub fg: COLORREF,
    pub config: Config,
    pub confirm_label: String,
    pub cancel_label: String,
}

/// One placed control (physical pixels, already DPI-scaled).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutItem {
    pub id: usize,
    pub kind: LayoutKind,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutKind {
    Title,
    Label,
    Check,
    Combo,
    Push,
    Edit,
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowLayout {
    /// Outer window size (after `AdjustWindowRectEx`).
    pub width: i32,
    pub height: i32,
    /// Client box the items were laid out against (containment truth).
    pub client_w: i32,
    pub client_h: i32,
    /// M24f/P2: the LEFT nav zone the paint layer pads with the theme panel
    /// colour — right edge sits mid-gutter (the 1px separator rides it), the
    /// column running to the window bottom (M24g/Q1).
    pub nav_right: i32,
    /// M24i/S1: the status GROWTH top (two-line position = nav_bottom; the
    /// row itself is one line pinned at the window bottom margin).
    pub nav_bottom: i32,
    /// M24j/S2: the status GROWTH rect — top edge rides the reset line
    /// (nav_bottom); the row keeps ONE line and grows DOWN to this height,
    /// its grown bottom still landing on the window's bottom padding.
    pub status_h2: i32,
    pub items: Vec<LayoutItem>,
}

/// M24e: TEXT-METRIC inputs of the layout (physical px, already measured at
/// the live DPI — the ONLY widths the ledger may use for content columns;
/// 禁写死). Produced solely by [`measure_layout_metrics`] (site-gated).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutMetrics {
    /// Longest field-label display string + a small safety pad (L3).
    pub label_w: i32,
    /// Longest tab caption + inset (L1 — 四标签统一实测宽).
    pub tab_w: i32,
    /// TWO text lines + breathing room for the wrapped status row (L2).
    pub status_h: i32,
    /// M25: the hotkey-capture button width — measured from BOTH its
    /// captions (idle + in-capture prompt), same 实测链 as label/tab (禁写死).
    pub capture_w: i32,
}

/// M24e metric funnel (the window's ONLY GetTextExtentPoint32W site):
/// measures the label/tab strings and the font line height with the SAME
/// stock GUI font the children carry (WM_SETFONT in `build_controls`), so
/// what is measured is what is drawn. Safety floor s(60)/s(26) keeps a
/// failed measurement visible-wide, never zero.
fn measure_layout_metrics(dpi: u32, labels: &SettingsUiLabels) -> LayoutMetrics {
    unsafe {
        let s = |v: i32| scale96(v, dpi);
        let mut label_w = 0i32;
        let mut tab_w = 0i32;
        let mut cap_w = 0i32;
        let mut line_h = s(16);
        let hdc = GetDC(None);
        let font = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        for text in [
            labels.language.as_str(),
            labels.theme.as_str(),
            labels.editor_path.as_str(),
            labels.group_hotkey.as_str(),
            labels.width_ratio.as_str(),
            labels.top_ratio.as_str(),
            labels.height_ratio.as_str(),
            labels.font_scroll_labels.as_str(),
            labels.shell_preset.as_str(),
            labels.working_dir.as_str(),
            labels.shell_exe.as_str(),
            labels.shell_arguments.as_str(),
            labels.search_mode.as_str(),
            labels.search_max.as_str(),
            labels.debounce_ms.as_str(),
            labels.everything_max.as_str(),
            // M24f/P4: the last-query row MOVED into the general page label
            // column (it is measured now); 历史's group title retired with it.
            labels.last_query.as_str(),
            // M24g/Q4: the TEN check-row meaning labels all ride the label
            // column (同模) — the boxes only carry the short 启用 caption.
            // group_everything retired with its caption cell.
            labels.autostart.as_str(),
            labels.show_on_startup.as_str(),
            labels.hide_on_focus_loss.as_str(),
            labels.ignore_hotkey_fullscreen.as_str(),
            labels.pinyin.as_str(),
            labels.everything_enabled.as_str(),
            labels.scrollbar.as_str(),
            labels.show_console.as_str(),
            labels.allow_multiline.as_str(),
            labels.pause_on_exit.as_str(),
        ] {
            if let Some(w) = text_px(hdc, text) {
                label_w = label_w.max(w);
            }
        }
        for text in [
            labels.group_general.as_str(),
            labels.group_appearance.as_str(),
            labels.group_cmd.as_str(),
            labels.group_search.as_str(),
        ] {
            if let Some(w) = text_px(hdc, text) {
                tab_w = tab_w.max(w);
            }
        }
        // M25: the capture button carries TWO captions over its lifetime
        // (idle + prompt) — the box fits the WIDER of the two, measured.
        for text in [
            labels.hotkey_capture.as_str(),
            labels.hotkey_capturing.as_str(),
        ] {
            if let Some(w) = text_px(hdc, text) {
                cap_w = cap_w.max(w);
            }
        }
        let mut tm = TEXTMETRICW::default();
        if GetTextMetricsW(hdc, &mut tm).as_bool() {
            line_h = tm.tmHeight.max(1);
        }
        SelectObject(hdc, old);
        ReleaseDC(None, hdc);
        LayoutMetrics {
            label_w: label_w.max(s(60)) + s(4),
            tab_w: tab_w.max(s(60)) + s(24),
            status_h: line_h * 2 + s(8),
            capture_w: cap_w.max(s(88)) + s(24),
        }
    }
}

/// One measurement step inside the funnel (None on failure — the floor
/// keeps the layout sane, and no caption is ever silently zero-width).
fn text_px(hdc: HDC, text: &str) -> Option<i32> {
    unsafe {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return Some(0);
        }
        let mut sz = windows::Win32::Foundation::SIZE { cx: 0, cy: 0 };
        if GetTextExtentPoint32W(hdc, &wide, &mut sz).as_bool() && sz.cx > 0 {
            Some(sz.cx)
        } else {
            None
        }
    }
}

/// The PURE layout source (A2): logical px × `scale96(dpi)` PLUS the
/// measured [`LayoutMetrics`] — pure IN ITS INPUTS (create() measures once,
/// the ledger never reaches for a DC). M24e re-cut: the tab bar stands
/// VERTICAL in the left column (L1), the status row is a full-width
/// TWO-LINE wrap at the bottom (L2), and the label column is the measured
/// longest string (L3). M24f re-cut: 恢复默认 stacks in the SAME nav column
/// (P1), every field row EXPANDS to the column width (P3), and the four
/// pages carry the user-pinned row order (P4).
/// Unit-gated at 96/125/150% by `m24a_layout_contains_everything_three_scales`
/// + `m24e_page_rows_never_overlap_three_scales`
///   + `m24f_nav_reset_row_order_expand_and_long_labels`.
pub fn compute_layout(dpi: u32, metrics: &LayoutMetrics) -> WindowLayout {
    let dpi = if dpi == 0 { 96 } else { dpi };
    let s = |v: i32| scale96(v, dpi);
    let margin = s(L_MARGIN);
    let gap = s(L_GAP);
    let field_w = s(L_FIELD_W);
    let row = s(L_ROW);
    let ctrl_h = s(L_CTRL_H);
    let browse_w = s(L_BROWSE_W);
    let label_w = metrics.label_w;
    let tab_w = metrics.tab_w;
    let col_w = label_w + gap + field_w;
    let lbl_x = margin + tab_w + s(L_PAGE_GAP);
    let client_w = lbl_x + col_w + margin;
    let field_x = lbl_x + label_w + gap;
    let mut items: Vec<LayoutItem> = Vec::new();

    let place = |items: &mut Vec<LayoutItem>, y: i32, cells: &[(LayoutKind, usize, i32, i32)]| {
        for (kind, id, x, w) in cells {
            // B1 (round-22): one shared row box for every cell (same top `y`,
            // same height `ctrl_h`) => the title/label centerline IS the
            // control centerline by construction; STATIC text centers through
            // SS_CENTERIMAGE. No per-kind heights, no magic offsets.
            let _ = &kind;
            let h = ctrl_h;
            items.push(LayoutItem {
                id: *id,
                kind: *kind,
                x: *x,
                y,
                w: *w,
                h,
            });
        }
    };

    // ============ LEFT NAV COLUMN (M24e/L1 + M24f/P1) ============
    // Four stacked segments at the window-top column, 2 logical px apart
    // (无缝观感); the ACTIVE one fills with the theme accent in on_drawitem
    // (same single owner-draw source). M24f/P1: 恢复默认 joined the SAME
    // column under tab 4 (同列同宽 = the measured tab_w); the released top
    // band lets every page start right at the window margin.
    {
        for (i, &id) in TAB_IDS.iter().enumerate() {
            place(
                &mut items,
                margin + (i as i32) * (ctrl_h + s(L_TAB_STEP)),
                &[(LayoutKind::Push, id, margin, tab_w)],
            );
        }
        // M24h/R1: 恢复默认 LEFT the tab stack — it sinks to the bottom of
        // the nav column (placed once below, after the footer owns client_h).
    }
    let pages_top = margin;
    // Every page starts at pages_top; `bottoms[p]` records where page p ends.
    let mut bottoms = [pages_top; 4];

    // ---- PAGE 0 常规 / General (M24f/P4 任务书行序): 语言、主题、热键、
    // 上次查询策略（自搜索页迁入，热键下方）、文本编辑器（原编辑器路径改名）;
    // 四个勾选沉底 ----
    let mut y = pages_top;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, ID_LBL_LANG, lbl_x, label_w),
            (LayoutKind::Combo, ID_COMBO_LANG, field_x, field_w),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, 22, lbl_x, label_w),
            (LayoutKind::Combo, ID_COMBO_THEME, field_x, field_w),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Title, ID_GRP_HOTKEY, lbl_x, label_w),
            // M25: 甲案文本框保留，右侧挂捕获钮（宽=实测 capture_w，
            // editor-row 同法收缩 edit，行右缘与字段列齐平）。
            (
                LayoutKind::Edit,
                ID_EDIT_HOTKEY,
                field_x,
                field_w - metrics.capture_w - s(6),
            ),
            (
                LayoutKind::Push,
                ID_BTN_HOTKEY_CAPTURE,
                field_x + field_w - metrics.capture_w,
                metrics.capture_w,
            ),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Title, ID_GRP_HISTORY, lbl_x, label_w),
            (LayoutKind::Combo, ID_COMBO_LQ, field_x, field_w),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, 28, lbl_x, label_w),
            (
                LayoutKind::Edit,
                ID_EDIT_EDITOR,
                field_x,
                field_w - browse_w - s(6),
            ),
            (
                LayoutKind::Push,
                ID_BTN_BROWSE,
                field_x + field_w - browse_w,
                browse_w,
            ),
        ],
    );
    y += row + s(L_GROUP_GAP);
    // M24g/Q4: the four 常规 checks are 同模 rows — label column names the
    // meaning, the box rides the field column with the shared 启用 caption.
    for (chk, lbl) in [
        (ID_CHK_AUTOSTART, ID_LBL_AUTOSTART),
        (ID_CHK_SHOW_START, ID_LBL_SHOW_START),
        (ID_CHK_HIDE_FOCUS, ID_LBL_HIDE_FOCUS),
        (ID_CHK_IGNORE_FULL, ID_LBL_IGNORE_FULL),
    ] {
        place(
            &mut items,
            y,
            &[
                (LayoutKind::Label, lbl, lbl_x, label_w),
                (LayoutKind::Check, chk, field_x, field_w),
            ],
        );
        y += row;
    }
    bottoms[0] = y;

    // ---- PAGE 1 外观 / Appearance: 宽度/出现位置/总高三行档位 + 字号四档
    // + 滚动条（任务书行序；组标题行由 tab 条取代）----
    let mut y = pages_top;
    for (label_id, combo_id) in [
        (ID_LBL_WIDTH, ID_COMBO_WIDTH),
        (ID_LBL_TOP, ID_COMBO_TOP),
        (ID_LBL_TOTAL, ID_COMBO_TOTAL),
        (ID_LBL_FONT, ID_COMBO_FONT),
    ] {
        place(
            &mut items,
            y,
            &[
                (LayoutKind::Label, label_id, lbl_x, label_w),
                (LayoutKind::Combo, combo_id, field_x, field_w),
            ],
        );
        y += row;
    }
    // M24g/Q4: 滚动条 becomes a 同模 row (label + 启用 box).
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, ID_LBL_SCROLLBAR, lbl_x, label_w),
            (LayoutKind::Check, ID_CHK_SCROLLBAR, field_x, field_w),
        ],
    );
    y += row;
    bottoms[1] = y;

    // ---- PAGE 2 命令行 / Command (M24g/Q5 用户拍板行序): preset → 可执行文件
    // → 参数（与档位同组紧邻）→ 工作目录 → 三勾选沉底；M24f 的「预设→目录→
    // 可执行→参数」序作废 ----
    let mut y = pages_top;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, ID_LBL_PRESET, lbl_x, label_w),
            (LayoutKind::Combo, ID_COMBO_PRESET, field_x, field_w),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, ID_LBL_SHELL_EXE, lbl_x, label_w),
            (
                LayoutKind::Edit,
                ID_EDIT_SHELL_EXE,
                field_x,
                field_w - browse_w - s(6),
            ),
            (
                LayoutKind::Push,
                ID_BTN_BROWSE_EXE,
                field_x + field_w - browse_w,
                browse_w,
            ),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, ID_LBL_SHELL_ARGS, lbl_x, label_w),
            (LayoutKind::Edit, ID_EDIT_SHELL_ARGS, field_x, field_w),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, ID_LBL_WDIR, lbl_x, label_w),
            (
                LayoutKind::Edit,
                ID_EDIT_WDIR,
                field_x,
                field_w - browse_w - s(6),
            ),
            (
                LayoutKind::Push,
                ID_BTN_BROWSE_DIR,
                field_x + field_w - browse_w,
                browse_w,
            ),
        ],
    );
    y += row + s(L_GROUP_GAP);
    // M24g/Q4: the three 命令行 checks join the 同模 row shape.
    for (chk, lbl) in [
        (ID_CHK_SHOW_CONSOLE, ID_LBL_SHOW_CONSOLE),
        (ID_CHK_ALLOW_MULTI, ID_LBL_ALLOW_MULTI),
        (ID_CHK_PAUSE_EXIT, ID_LBL_PAUSE_EXIT),
    ] {
        place(
            &mut items,
            y,
            &[
                (LayoutKind::Label, lbl, lbl_x, label_w),
                (LayoutKind::Check, chk, field_x, field_w),
            ],
        );
        y += row;
    }
    bottoms[2] = y;

    // ---- PAGE 3 搜索 / Search (M24f/P4): 拼音（加 label 不再裸勾选）→ 结果
    // 上限 → 去抖 → 匹配方式（原搜索模式，通用项留本页）→ Everything 区
    // （启用 + 上限）; 历史行已迁常规页（无孤儿控件）----
    let mut y = pages_top;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, ID_LBL_PINYIN, lbl_x, label_w),
            // M24g/Q4: the box now reads the shared 启用 caption (the label
            // column keeps naming the row — 不再裸勾选的版式不变).
            (LayoutKind::Check, ID_CHK_PINYIN, field_x, field_w),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, 34, lbl_x, label_w),
            (LayoutKind::Edit, ID_EDIT_SMAX, field_x, field_w),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, 36, lbl_x, label_w),
            (LayoutKind::Edit, ID_EDIT_DEBOUNCE, field_x, field_w),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, 32, lbl_x, label_w),
            (LayoutKind::Combo, ID_COMBO_MODE, field_x, field_w),
        ],
    );
    y += row + s(L_GROUP_GAP);
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Title, ID_GRP_EVERYTHING, lbl_x, label_w),
            (LayoutKind::Check, ID_CHK_EVERY, field_x, field_w),
        ],
    );
    y += row;
    place(
        &mut items,
        y,
        &[
            (LayoutKind::Label, 39, lbl_x, label_w),
            (LayoutKind::Edit, ID_EDIT_EMAX, field_x, field_w),
        ],
    );
    y += row;
    bottoms[3] = y;

    // ---- footer（M24e/L2: 状态行两行高——长提示折行不截断；M24f/P1: 恢复默认
    // 已入左侧导航列；M24g/Q1: 状态带从导航列右侧起——三段分界
    // 「导航面板/内容区/状态栏」，左角格归面板色；M24h/R1+R2: reset 沉
    // 导航列底与状态带同排，内容→状态间距走 L_GAP 单源）----
    let mut y = bottoms.into_iter().max().unwrap_or(pages_top);
    y += s(L_GAP);
    // M24f/P2: the NAV paint zone — right edge mid-gutter between the nav
    // column and the label column (the 1px separator rides it), the panel
    // column running to the WINDOW bottom (M24g/Q1).
    let nav_right = margin + tab_w + s(L_PAGE_GAP) / 2;
    // M24i/S1: the full-width bottom band is CANCELLED — one-line row with a
    // M24j re-cut: the user-pinned anchor is the TOP line (状态文字顶边=
    // Reset 顶边，共用 nav_bottom 单源行)，多行向下生长，两行底边正好保留
    // 既有窗底 padding（不裁切）；窗高公式不变。
    let nav_bottom = y;
    let status_h2 = metrics.status_h.max(ctrl_h);
    let client_h = y + status_h2 + margin;
    let row_y = y;
    items.push(LayoutItem {
        id: ID_STATUS,
        kind: LayoutKind::Status,
        x: nav_right,
        y: row_y,
        w: client_w - nav_right - margin,
        h: ctrl_h,
    });
    // M24h/R1 (M24i keeps the level band): reset rides the SAME bottom row,
    // flush left in the nav column at the measured tab width.
    items.push(LayoutItem {
        id: ID_BTN_RESET,
        kind: LayoutKind::Push,
        x: margin,
        y: row_y,
        w: tab_w,
        h: ctrl_h,
    });

    // Outer size via the real non-client math (frame + caption for exactly
    // the create styles).
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: client_w,
        bottom: client_h,
    };
    let adjusted = unsafe {
        AdjustWindowRectEx(
            &mut rc,
            WINDOW_STYLE(WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0),
            false,
            WS_EX_DLGMODALFRAME,
        )
    };
    let (width, height) = match adjusted {
        Ok(()) => (rc.right - rc.left, rc.bottom - rc.top),
        Err(_) => (client_w + s(6), client_h + s(36)),
    };
    WindowLayout {
        width,
        height,
        client_w,
        client_h,
        nav_right,
        nav_bottom,
        status_h2,
        items,
    }
}

struct SettingsState {
    main: HWND,
    brush: Option<HBRUSH>,
    bg: COLORREF,
    fg: COLORREF,
    theme: Theme,
    status: HWND,
    /// M24b-fix: the current status-line message class. `true` = ERROR
    /// (theme red — 取色进闸门), `false` = info (secondary_text, the C1
    /// dim). Written by the two status helpers, consumed ONLY by
    /// WM_CTLCOLORSTATIC; same row, same layout single-source.
    status_error: std::cell::Cell<bool>,
    dpi: u32,
    /// Check states for the owner-draw boxes (ids in CHECK_IDS).
    checks: [bool; 10],
    /// Selected indexes for the owner-draw choice buttons (ids in COMBO_IDS).
    /// M24c: five historical buttons + the four level selectors (C1/C2).
    combos: [i32; 9],
    /// M24d/T1: the ACTIVE tab (index into TAB_IDS). Tab switching only
    /// ShowWindow-swaps pages — the window never closes, values and unsaved
    /// edits ride the controls themselves (never re-created).
    tab: usize,
    /// M24d: the four tab-button handles (creation order = TAB_IDS).
    tabs: [HWND; 4],
    /// M24d: per-page child handles (index = control_page). Footer/tab bar
    /// children are absent — they stay visible across every page.
    page_children: Vec<Vec<HWND>>,
    /// M24f/P2: the nav paint zone (physical px, straight from the layout
    /// ledger — single geometry source, never re-derived in the paint layer).
    nav: RECT,
    /// M24i/S1: the status anchor row rect (one line, TOP-pinned on the
    /// reset line — M24j) + the TWO-line grown height. `status_fit` moves
    /// the static between the two states — top edge fixed, growth downward.
    status_row: RECT,
    status_h2: i32,
    /// M24k: the language signature (labels.title) the current geometry was
    /// measured for. `apply_view` compares it against the incoming labels and
    /// re-measures/re-layouts on a live zh<->en switch (no re-open exists).
    lang_sig: String,
    /// M25: capture-mode flag (the button carries keys while true) and the
    /// LIVE binding that `settings_hotkey_pause` unregistered — restore is
    /// UNCONDITIONAL on every exit path (cancel/Esc/tab/destroy).
    hotkey_capturing: bool,
    hotkey_paused: Option<String>,
    /// M24f/P2: panel / separator brushes for the nav zone. Same lifecycle
    /// as `brush` (rebuilt when the palette flips, deleted on WM_DESTROY).
    panel_brush: Option<HBRUSH>,
    sep_brush: Option<HBRUSH>,
}

const CHECK_IDS: [usize; 10] = [
    ID_CHK_AUTOSTART,
    ID_CHK_SHOW_START,
    ID_CHK_HIDE_FOCUS,
    ID_CHK_IGNORE_FULL,
    ID_CHK_PINYIN,
    ID_CHK_EVERY,
    // M24b (bit order stable: the gated probe mirrors these positions;
    // M24c/C3 removed show_icons — scrollbar/show_console/allow_multi/
    // pause_exit shifted 7/8/9/10 -> 6/7/8/9).
    ID_CHK_SCROLLBAR,
    ID_CHK_SHOW_CONSOLE,
    ID_CHK_ALLOW_MULTI,
    ID_CHK_PAUSE_EXIT,
];
const COMBO_IDS: [usize; 9] = [
    ID_COMBO_LANG,
    ID_COMBO_THEME,
    ID_COMBO_MODE,
    ID_COMBO_LQ,
    ID_COMBO_PRESET,
    // M24c/C1+C2 level selectors (probe slots 5..8, order = WM_APP_PROBE_LEVELS
    // bytes: width, top, total, font).
    ID_COMBO_WIDTH,
    ID_COMBO_TOP,
    ID_COMBO_TOTAL,
    ID_COMBO_FONT,
];

/// Live settings window handle (0 = closed). The SINGLE-INSTANCE contract:
/// `open_or_focus` bumps it instead of creating a second window.
static LIVE: AtomicIsize = AtomicIsize::new(0);

/// M24b: the LAST failed open attempt's silent-return code (0 = none).
/// 「禁止静默降级」: `create()` has three early-return paths; without this the
/// user only sees "nothing happened". `open_or_focus` failures are logged by
/// the main wnd_proc through [`open_fail_code`].
static OPEN_FAIL: AtomicUsize = AtomicUsize::new(0);
/// `GetLastError()` captured at the code-3 site (window manager error; 0 for
/// the other codes). Round-25 flake hunt: the intermittent
/// `CreateWindowExW(settings)` rejection needs its win32 code on the log.
static OPEN_FAIL_ERR: AtomicUsize = AtomicUsize::new(0);

/// `1` = GetModuleHandleW failed, `2` = settings_view unavailable,
/// `3` = CreateWindowExW failed, `4` = the class failed to resolve (never
/// observed; defensive). `0` means the last attempt succeeded.
pub fn open_fail_code() -> usize {
    OPEN_FAIL.load(Ordering::Relaxed)
}

/// The Win32 error behind a code-3 rejection (`0` otherwise).
pub fn open_fail_win32() -> usize {
    OPEN_FAIL_ERR.load(Ordering::Relaxed)
}

fn live_raw() -> isize {
    LIVE.load(Ordering::Relaxed)
}

fn live_hwnd() -> HWND {
    HWND(live_raw() as *mut c_void)
}

/// `true` while a live settings window exists.
pub fn is_open() -> bool {
    let hwnd = live_hwnd();
    !hwnd.0.is_null() && unsafe { IsWindow(Some(hwnd)).as_bool() }
}

/// Opens the settings window, or bumps the existing one (both entrances go
/// through here — tray `CMD_SETTINGS` and the search-box menu entry).
pub fn open_or_focus(main: HWND) {
    unsafe {
        if is_open() {
            let hwnd = live_hwnd();
            let _ = ShowWindow(hwnd, SW_SHOW);
            // B2/C2: re-assert the band top explicitly — a bare
            // SetForegroundWindow may leave the relative order untouched
            // (the popup sits above after its own summon bump).
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            let _ = SetForegroundWindow(hwnd);
            return;
        }
        create(main);
    }
}

/// Destroys the live window (main-window WM_DESTROY path). Idempotent.
pub fn close_live() {
    if is_open() {
        unsafe {
            let _ = DestroyWindow(live_hwnd());
        }
    }
    LIVE.store(0, Ordering::Relaxed);
}

/// Re-applies labels/theme/config state to the live window (language
/// switching included). No-op while closed.
pub fn refresh_if_open(main: HWND) {
    if !is_open() {
        return;
    }
    let hwnd = live_hwnd();
    let Some(view) = crate::window::settings_view(main) else {
        return;
    };
    unsafe {
        apply_view(hwnd, &view);
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn state_of(hwnd: HWND) -> Option<&'static mut SettingsState> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SettingsState;
    unsafe { ptr.as_mut() }
}

fn check_slot(id: usize) -> Option<usize> {
    CHECK_IDS.iter().position(|&c| c == id)
}

fn combo_slot(id: usize) -> Option<usize> {
    COMBO_IDS.iter().position(|&c| c == id)
}

/// M24c/C1+C2: combo slot of one level selector (probe byte order = the
/// `COMBO_IDS` tail: width=5, top=6, total=7, font=8).
fn level_slot(id: usize) -> Option<usize> {
    match id {
        ID_COMBO_WIDTH => Some(5),
        ID_COMBO_TOP => Some(6),
        ID_COMBO_TOTAL => Some(7),
        ID_COMBO_FONT => Some(8),
        _ => None,
    }
}

unsafe fn create(main: HWND) {
    OPEN_FAIL.store(0, Ordering::Relaxed);
    OPEN_FAIL_ERR.store(0, Ordering::Relaxed);
    let hmodule = match unsafe { GetModuleHandleW(None) } {
        Ok(m) => m,
        Err(_) => {
            OPEN_FAIL.store(1, Ordering::Relaxed);
            return;
        }
    };
    // Round-25 ROOT CAUSE of the historic 「settings window must appear」
    // intermittent reds: the class-name buffer MUST outlive
    // `RegisterClassExW` — a temporary `wide()` Vec inside the struct literal
    // drops at the `let` and the registration reads a dangling PCWSTR
    // (err=1407 ERROR_CANNOT_FIND_WND_CLASS, timing-dependent). Bound locals
    // here; pinned by `m24a_single_instance_state_starts_closed_and_close_is_idempotent`
    // source needles.
    let cls_wide = wide(SETTINGS_CLASS_NAME);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hmodule.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        // Paint is owned (WM_ERASEBKGND) so the theme brush can be the single
        // live GDI object; registering with a null background is deliberate.
        hbrBackground: HBRUSH(std::ptr::null_mut()),
        lpszClassName: PCWSTR(cls_wide.as_ptr()),
        ..Default::default()
    };
    // ERROR_CLASS_ALREADY_EXISTS after the first window: the dialog module
    // follows the same "register every time, ignore the error" pattern.
    unsafe {
        RegisterClassExW(&wc);
    }
    let Some(view) = crate::window::settings_view(main) else {
        OPEN_FAIL.store(2, Ordering::Relaxed);
        return;
    };
    // DPI of the monitor we open on (main popup's monitor; the settings
    // window opens centered on it). Per-monitor resize on move = M24b.
    let dpi = {
        let d = unsafe { GetDpiForWindow(main) };
        if d == 0 { 96 } else { d as u32 }
    };
    let metrics = measure_layout_metrics(dpi, &view.labels);
    let layout = compute_layout(dpi, &metrics);
    let (x, y) = place(main, layout.width, layout.height);
    let mut state = Box::new(SettingsState {
        main,
        brush: None,
        bg: view.bg,
        fg: view.fg,
        theme: view.theme,
        status: HWND(std::ptr::null_mut()),
        status_error: std::cell::Cell::new(false),
        dpi,
        checks: [false; 10],
        combos: [0; 9],
        tab: 0,
        tabs: [HWND(std::ptr::null_mut()); 4],
        page_children: vec![Vec::new(); 4],
        nav: RECT {
            left: 0,
            top: 0,
            right: layout.nav_right,
            bottom: layout.nav_bottom,
        },
        // M24i/S1: the bottom-anchored status row rect + the grown height
        // (both from the layout single source; zero if somehow unplaced).
        status_row: layout
            .items
            .iter()
            .find(|i| i.id == ID_STATUS)
            .map(|i| RECT {
                left: i.x,
                top: i.y,
                right: i.x + i.w,
                bottom: i.y + i.h,
            })
            .unwrap_or_default(),
        status_h2: layout.status_h2,
        lang_sig: view.labels.title.clone(),
        hotkey_capturing: false,
        hotkey_paused: None,
        panel_brush: None,
        sep_brush: None,
    });
    let title = wide(&view.labels.title);
    let state_ptr: *mut SettingsState = &mut *state;
    // A5: NO owner — a plain top-level. force_popup_foreground(main) must not
    // drag this window up with it (owned windows can never sit below their
    // owner). Teardown rides close_live() from the main WM_DESTROY instead.
    let hwnd = match unsafe {
        // C2 (round-23): the fix2 band-parity premise was WRONG — the popup
        // only JOINS the topmost band while MODAL (set_popup_topmost has no
        // call sites outside enter/leave_modal; the window itself is created
        // plain and non-topmost in window.rs). A PERMANENTLY topmost
        // settings window therefore covered every summoned search box. Both
        // windows now ride the NORMAL band and each entrance bumps
        // explicitly: open_or_focus below does SetWindowPos(HWND_TOP), and
        // force_popup_foreground (window.rs C2 gate) does the same on
        // summon — last-entrance-wins, A5 stays intact (still unowned).
        // B3 (user ask): WS_EX_APPWINDOW = taskbar button + exactly one
        // Alt+Tab entry while visible; the window is destroyed on close, so
        // no residue is structurally possible.
        CreateWindowExW(
            WS_EX_DLGMODALFRAME | WS_EX_APPWINDOW,
            PCWSTR(wide(SETTINGS_CLASS_NAME).as_ptr()),
            PCWSTR(title.as_ptr()),
            // NOT WS_VISIBLE: the window enters the live list only after
            // build_controls+apply_view (ShowWindow below) — an enumerated
            // settings window always has its full child set (gated-race fix,
            // round-21 A2 run) and the user never sees a half-built frame.
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            layout.width,
            layout.height,
            None,
            None,
            Some(hmodule.into()),
            Some(state_ptr as *const c_void),
        )
    } {
        Ok(h) => h,
        Err(_) => {
            OPEN_FAIL.store(3, Ordering::Relaxed);
            OPEN_FAIL_ERR.store(unsafe { GetLastError() }.0 as usize, Ordering::Relaxed);
            return;
        }
    };
    // WM_NCCREATE installed the pointer; claim the Box so it is not dropped.
    std::mem::forget(state);
    LIVE.store(hwnd.0 as isize, Ordering::Relaxed);
    // M26/A1: same Win11 rounded-corner request as the search popup; on a
    // DWM refusal the window stays square and ONE line is logged via main.
    if !crate::window::apply_dwm_round_corner(hwnd) {
        crate::window::report_main_warn("dwm corner declined: settings window stays square");
    }
    unsafe {
        build_controls(hwnd, &view, &layout, hmodule.into());
        apply_view(hwnd, &view);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Owner-centred (on the main popup when it is on screen), else screen
/// centred — clamped so a tall 150% layout never opens below the desktop.
fn place(main: HWND, width: i32, height: i32) -> (i32, i32) {
    let mut x;
    let mut y;
    unsafe {
        let screen_w = GetSystemMetrics(SM_CXSCREEN).max(width + 40);
        let screen_h = GetSystemMetrics(SM_CYSCREEN).max(height + 40);
        x = (screen_w - width) / 2;
        y = (screen_h - height) / 2;
        let mut rc = RECT::default();
        if IsWindow(Some(main)).as_bool()
            && GetWindowRect(main, &mut rc).is_ok()
            && rc.right > rc.left
        {
            let mx = rc.left + ((rc.right - rc.left) - width) / 2;
            let my = rc.top + ((rc.bottom - rc.top) - height) / 2;
            if mx > 0 && my > 0 {
                x = mx;
                y = my;
            }
        }
        x = x.clamp(0, (screen_w - width).max(0));
        y = y.clamp(0, (screen_h - height).max(0));
    }
    (x, y)
}

#[allow(clippy::too_many_arguments)]
unsafe fn child(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    id: usize,
    font: HFONT,
    instance: windows::Win32::Foundation::HINSTANCE,
) -> HWND {
    unsafe {
        let wide_text = wide(text);
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR(wide_text.as_ptr()),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            cx,
            cy,
            Some(parent),
            Some(HMENU(id as *mut c_void)),
            Some(instance),
            None,
        ) {
            Ok(h) => h,
            Err(_) => return HWND(std::ptr::null_mut()),
        };
        if !font.0.is_null() {
            let _ = SendMessageW(
                hwnd,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
        }
        hwnd
    }
}

/// Builds one child per layout item. Kind decides the window class:
/// Title/Label/Status = STATIC; Check/Combo/Push = BS_OWNERDRAW BUTTON;
/// Edit = EDIT (darkened through WM_CTLCOLOREDIT + EM_SETBKGNDCOLOR).
unsafe fn build_controls(
    hwnd: HWND,
    view: &SettingsView,
    layout: &WindowLayout,
    instance: windows::Win32::Foundation::HINSTANCE,
) {
    unsafe {
        let labels = &view.labels;
        let font = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);
        for item in &layout.items {
            let text = static_text_for(*item, labels);
            let created = match item.kind {
                LayoutKind::Title | LayoutKind::Label => child(
                    hwnd,
                    w!("STATIC"),
                    &text,
                    // B1: vertical centering inside the shared row box.
                    // SS_CENTERIMAGE = 0x0200 (winuser.h; the windows 0.62
                    // binding sits behind the un-enabled SystemServices
                    // feature — same raw-constant precedent as EM_SETBKGNDCOLOR).
                    WINDOW_STYLE(SS_CENTERIMAGE),
                    item.x,
                    item.y,
                    item.w,
                    item.h,
                    item.id,
                    font,
                    instance,
                ),
                LayoutKind::Status => child(
                    // M24e/L2: the status row is a WRAPPING static two font
                    // lines tall when grown — the long named hint folds
                    // instead of truncating (round-32 red). M24i/S1: it rides
                    // the BOTTOM-RIGHT corner (one line reserved, growing
                    // upward) and reads flush-RIGHT through the single raw
                    // constant SS_RIGHT — no SS_CENTERIMAGE (top-align puts
                    // a one-liner against the anchored bottom).
                    hwnd,
                    w!("STATIC"),
                    &text,
                    WINDOW_STYLE(SS_RIGHT),
                    item.x,
                    item.y,
                    item.w,
                    item.h,
                    item.id,
                    font,
                    instance,
                ),
                LayoutKind::Check | LayoutKind::Combo | LayoutKind::Push => child(
                    hwnd,
                    w!("BUTTON"),
                    &text,
                    WINDOW_STYLE(BS_OWNERDRAW as u32),
                    item.x,
                    item.y,
                    item.w,
                    item.h,
                    item.id,
                    font,
                    instance,
                ),
                LayoutKind::Edit => child(
                    hwnd,
                    w!("EDIT"),
                    &text,
                    // E1 (round-25 追加): ES_AUTOHSCROLL keeps long pasted
                    // paths scrolling instead of truncating. WS_BORDER is NOT
                    // passed at creation — the EDIT class DROPS the bit in
                    // WM_NCCREATE (probed 2026-12-23: client stayed full-
                    // height); it is set post-creation below, where it sticks.
                    WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                    item.x,
                    item.y,
                    item.w,
                    item.h,
                    item.id,
                    font,
                    instance,
                ),
            };
            if created.0.is_null() {
                continue;
            }
            // M24d/T1: register the tab-bar buttons (subclass for the arrow
            // ring) and the page membership; every non-active page child is
            // hidden BEFORE the window first shows (no flash, no re-create).
            if let Some(ti) = TAB_IDS.iter().position(|&t| t == item.id) {
                if let Some(state) = state_of(hwnd) {
                    state.tabs[ti] = created;
                }
                // Prev proc rides the button's OWN GWLP_USERDATA (hotkey
                // precedent — one slot per control, chains stay independent).
                let old =
                    SetWindowLongPtrW(created, GWLP_WNDPROC, tab_btn_proc as *const () as isize);
                SetWindowLongPtrW(created, GWLP_USERDATA, old);
            } else if let Some(page) = control_page(item.id)
                && let Some(state) = state_of(hwnd)
            {
                state.page_children[page].push(created);
                if page != state.tab {
                    let _ = ShowWindow(created, SW_HIDE);
                }
            }
            // M24e/L6: Esc closes the dialog no matter WHICH control owns the
            // keyboard focus. Tab buttons ride tab_btn_proc (esc arm there);
            // every other BUTTON child (check/combo/push — owner-draw, they
            // DO take focus) gets this tiny chain; EDIT children are covered
            // by the edit_center_proc esc arm (hotkey/lock chains pass
            // through it). Prev proc in the button's own GWLP_USERDATA.
            if matches!(
                item.kind,
                LayoutKind::Check | LayoutKind::Combo | LayoutKind::Push
            ) && !TAB_IDS.contains(&item.id)
            {
                let old =
                    SetWindowLongPtrW(created, GWLP_WNDPROC, btn_esc_proc as *const () as isize);
                SetWindowLongPtrW(created, GWLP_USERDATA, old);
            }
            if item.id == ID_BTN_HOTKEY_CAPTURE {
                // M25: the capture subclass sits ABOVE btn_esc — it chains
                // to `btn_esc_proc` BY NAME (its own prev is still the raw
                // BUTTON proc in GWLP_USERDATA, untouched), so the window
                // Esc-close behaviour survives the capture install.
                let _ = SetWindowLongPtrW(
                    created,
                    GWLP_WNDPROC,
                    hotkey_capture_proc as *const () as isize,
                );
            }
            if item.kind == LayoutKind::Edit {
                // E1 (round-25 追加): standard input-box chrome. The EDIT
                // class eats WS_BORDER when it arrives through
                // CreateWindowExW (bit dropped, no NC band — PS probe
                // 2026-12-23); setting it post-creation sticks (client
                // shrinks 40->38 @40px box) and the FRAMECHANGED re-fire
                // below makes the frame real.
                let st = GetWindowLongPtrW(created, GWL_STYLE);
                SetWindowLongPtrW(created, GWL_STYLE, st | (WS_BORDER.0 as isize));
                // Dark edit face (the CTLCOLOREDIT pair below covers text/bg;
                // EM_SETBKGNDCOLOR is what visual-styles edits respect).
                let _ = SendMessageW(
                    created,
                    0x0139, // EM_SETBKGNDCOLOR
                    Some(WPARAM(0)),
                    Some(LPARAM(view.bg.0 as isize)),
                );
                // E1 (round-25 追加): the classic v5 single-line EDIT pins its
                // text to the TOP of a row-box-tall control — the path text
                // visually drifted off the label/button centerline. The
                // control rect MUST stay row-box-tall (B1 equal-height gate),
                // so center the *client band* instead: WM_NCCALCSIZE shrinks
                // the client to the font line height, vertically centered.
                // The original EDIT class proc is kept in ONE process-wide
                // static (every edit shares it) so the hotkey subclass can
                // keep owning GWLP_USERDATA — chain: hotkey → center → orig.
                let old = SetWindowLongPtrW(
                    created,
                    GWLP_WNDPROC,
                    edit_center_proc as *const () as isize,
                );
                EDIT_CLASS_DEFAULT.store(old, Ordering::Relaxed);
                // WM_SETFONT above ran BEFORE the subclass — re-fire the
                // non-client calc so the band centers on the REAL font.
                let _ = SetWindowPos(
                    created,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
                );
                if item.id == ID_EDIT_HOTKEY {
                    // M24b/S2: 「失焦/回车触发」 — EN_KILLFOCUS rides the
                    // standard WM_COMMAND path; ENTER is forwarded by this
                    // tiny subclass (old proc stashed in the window's own
                    // GWLP_USERDATA — one live dialog, one such edit).
                    let old = SetWindowLongPtrW(
                        created,
                        GWLP_WNDPROC,
                        hotkey_edit_proc as *const () as isize,
                    );
                    SetWindowLongPtrW(created, GWLP_USERDATA, old);
                }
                if item.id == ID_EDIT_SHELL_EXE || item.id == ID_EDIT_SHELL_ARGS {
                    // M24c/C4: defensive LOCK subclass — a disabled EDIT
                    // still RECEIVES posted WM_KEYDOWN/WM_CHAR (EnableWindow
                    // only filters real input queues), so the shell preset
                    // lock is enforced IN the proc too. Chain: lock →
                    // center → original; the previous proc lives in this
                    // control's own GWLP_USERDATA (hotkey precedent).
                    let old = SetWindowLongPtrW(
                        created,
                        GWLP_WNDPROC,
                        shell_lock_proc as *const () as isize,
                    );
                    SetWindowLongPtrW(created, GWLP_USERDATA, old);
                }
            }
            if item.id == ID_STATUS
                && let Some(state) = state_of(hwnd)
            {
                state.status = created;
            }
        }
    }
}

/// The display text each control carries AT BUILD TIME (apply_view refreshes
/// the dynamic ones afterwards).
fn static_text_for(item: LayoutItem, labels: &SettingsUiLabels) -> String {
    match item.id {
        // M24d/T1: the tab bar captions reuse the group keys (single source);
        // the 常规/搜索/外观/命令行 group-title rows retired with the tabs.
        ID_TAB_GENERAL => labels.group_general.clone(),
        ID_TAB_APPEARANCE => labels.group_appearance.clone(),
        ID_TAB_CMD => labels.group_cmd.clone(),
        ID_TAB_SEARCH => labels.group_search.clone(),
        ID_LBL_LANG => labels.language.clone(),
        // M24g/Q4: the Everything row cell names the MEANING (the group title
        // caption retired with the key).
        ID_GRP_EVERYTHING => labels.everything_enabled.clone(),
        // M24f/P4: the row moved to 常规 and names the 三态策略 itself — the
        // 历史 group title retired with the migration (key deleted, 申报).
        ID_GRP_HISTORY => labels.last_query.clone(),
        ID_LBL_PINYIN => labels.pinyin.clone(),
        // M24g/Q4: the eight check-row labels (同模 coverage).
        ID_LBL_AUTOSTART => labels.autostart.clone(),
        ID_LBL_SHOW_START => labels.show_on_startup.clone(),
        ID_LBL_HIDE_FOCUS => labels.hide_on_focus_loss.clone(),
        ID_LBL_IGNORE_FULL => labels.ignore_hotkey_fullscreen.clone(),
        ID_LBL_SCROLLBAR => labels.scrollbar.clone(),
        ID_LBL_SHOW_CONSOLE => labels.show_console.clone(),
        ID_LBL_ALLOW_MULTI => labels.allow_multiline.clone(),
        ID_LBL_PAUSE_EXIT => labels.pause_on_exit.clone(),
        22 => labels.theme.clone(),
        28 => labels.editor_path.clone(),
        32 => labels.search_mode.clone(),
        34 => labels.search_max.clone(),
        36 => labels.debounce_ms.clone(),
        39 => labels.everything_max.clone(),
        ID_BTN_BROWSE => labels.browse.clone(),
        // M25: idle caption (the in-capture prompt is set at runtime).
        ID_BTN_HOTKEY_CAPTURE => labels.hotkey_capture.clone(),
        ID_BTN_RESET => labels.reset.clone(),
        // M24g/Q4: ALL ten boxes carry the shared short caption — the label
        // column owns the meaning (pinyin's empty-caption crash guard in
        // draw_text_clip stays as the belt).
        ID_CHK_AUTOSTART | ID_CHK_SHOW_START | ID_CHK_HIDE_FOCUS | ID_CHK_IGNORE_FULL
        | ID_CHK_PINYIN | ID_CHK_EVERY | ID_CHK_SCROLLBAR | ID_CHK_SHOW_CONSOLE
        | ID_CHK_ALLOW_MULTI | ID_CHK_PAUSE_EXIT => labels.enable.clone(),
        // --- M24b zones (M24d: 外观/命令行 titles retired with the tabs;
        // 热键 stays as the in-page row title) ---
        ID_GRP_HOTKEY => labels.group_hotkey.clone(),
        ID_LBL_WIDTH => labels.width_ratio.clone(),
        ID_LBL_TOP => labels.top_ratio.clone(),
        ID_LBL_TOTAL => labels.height_ratio.clone(),
        ID_LBL_FONT => labels.font_scroll_labels.clone(),
        ID_LBL_WDIR => labels.working_dir.clone(),
        ID_LBL_SHELL_EXE => labels.shell_exe.clone(),
        ID_LBL_SHELL_ARGS => labels.shell_arguments.clone(),
        ID_LBL_PRESET => labels.shell_preset.clone(),
        ID_BTN_BROWSE_DIR => labels.browse.clone(),
        ID_BTN_BROWSE_EXE => labels.browse.clone(),
        _ => String::new(),
    }
}

/// M24i/S2: the PURE growth decision for the status row (bottom-anchored,
/// grows UPWARD): an empty row never grows; an explicit line break or a
/// single-line measurement wider than the band does. Both funnels
/// (`status_raw`/`status_err`) consult it — no other writer touches the band.
pub fn status_needs_two_lines(text: &str, text_w: i32, band_w: i32) -> bool {
    !text.is_empty() && (text.contains('\n') || text_w > band_w)
}

/// Choice options behind an owner-draw combo button (pure; menu ids are
/// MENU_CMD_BASE + index).
pub fn combo_options(id: usize, labels: &SettingsUiLabels) -> Vec<&str> {
    match id {
        ID_COMBO_LANG => vec![
            labels.lang_system.as_str(),
            labels.lang_zh.as_str(),
            labels.lang_en.as_str(),
        ],
        ID_COMBO_THEME => vec![labels.theme_light.as_str(), labels.theme_dark.as_str()],
        ID_COMBO_MODE => vec![labels.mode_in.as_str(), labels.mode_regex.as_str()],
        ID_COMBO_LQ => vec![
            labels.lq_select_all.as_str(),
            labels.lq_keep.as_str(),
            labels.lq_clear.as_str(),
        ],
        ID_COMBO_PRESET => vec![
            labels.preset_cmd.as_str(),
            labels.preset_powershell.as_str(),
            labels.preset_custom.as_str(),
        ],
        // M24c/C1: percent captions need no locale; C2 font levels do.
        ID_COMBO_WIDTH => WIDTH_OPTIONS.to_vec(),
        ID_COMBO_TOP => TOP_OPTIONS.to_vec(),
        ID_COMBO_TOTAL => TOTAL_OPTIONS.to_vec(),
        ID_COMBO_FONT => vec![
            labels.font_small.as_str(),
            labels.font_medium.as_str(),
            labels.font_large.as_str(),
            labels.font_xl.as_str(),
        ],
        _ => Vec::new(),
    }
}

/// The live label of a combo choice (button caption + menu tick source).
pub fn combo_label(id: usize, index: usize, labels: &SettingsUiLabels) -> &str {
    let opts = combo_options(id, labels);
    opts.get(index).copied().unwrap_or("")
}

/// Pushes the live view (labels, theme, config values) into the window.
/// Numeric edits are skipped while they hold the caret so typing is never
/// snapped back mid-edit.
/// M24k: the live language-switch layout funnel. `measure_layout_metrics`
/// used to run ONLY in `create()`, so switching zh<->en on an open window
/// relabelled children inside a column sized for the OLD language (the two
/// longest en check labels crowded the Enable field column). This re-measures
/// through the SAME P5 chain (禁局部硬调), recomputes the ledger, resizes the
/// window in place (top-left pinned) and MoveWindows every placed child onto
/// its live handle; nav / status anchors are refreshed from the new ledger,
/// then the current status text is re-fit against the new row band.
unsafe fn relayout_for_language(hwnd: HWND, state: &mut SettingsState, labels: &SettingsUiLabels) {
    unsafe {
        let metrics = measure_layout_metrics(state.dpi, labels);
        let layout = compute_layout(state.dpi, &metrics);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            layout.width,
            layout.height,
            SWP_NOMOVE | SWP_NOZORDER,
        );
        for item in &layout.items {
            let child = find_child(hwnd, item.id);
            if !child.0.is_null() {
                let _ = MoveWindow(child, item.x, item.y, item.w, item.h, true);
            }
        }
        state.nav = RECT {
            left: 0,
            top: 0,
            right: layout.nav_right,
            bottom: layout.nav_bottom,
        };
        if let Some(st) = layout.items.iter().find(|i| i.id == ID_STATUS) {
            state.status_row = RECT {
                left: st.x,
                top: st.y,
                right: st.x + st.w,
                bottom: st.y + st.h,
            };
            state.status_h2 = layout.status_h2;
        }
        if !state.status.0.is_null() {
            let mut buf = [0u16; 2048];
            let len = GetWindowTextW(state.status, &mut buf).max(0) as usize;
            let text = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
            status_fit(state, &text);
        }
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

unsafe fn apply_view(hwnd: HWND, view: &SettingsView) {
    unsafe {
        let title = wide(&view.labels.title);
        let _ = SetWindowTextW(hwnd, PCWSTR(title.as_ptr()));
        if let Some(state) = state_of(hwnd) {
            // M24k: a language change moves the whole layout ledger — run the
            // relayout funnel BEFORE the relabel cascade below.
            if state.lang_sig != view.labels.title {
                state.lang_sig = view.labels.title.clone();
                relayout_for_language(hwnd, state, &view.labels);
            }
            if state.bg.0 != view.bg.0 || state.fg.0 != view.fg.0 {
                if let Some(old) = state.brush.take() {
                    let _ = DeleteObject(old.into());
                }
                // M24f/P2: the nav brushes flip with the palette (亮暗双刷) —
                // colours sourced ONLY through the new optional theme keys.
                for b in [&mut state.panel_brush, &mut state.sep_brush] {
                    if let Some(old) = b.take() {
                        let _ = DeleteObject(old.into());
                    }
                }
                state.brush = Some(CreateSolidBrush(view.bg));
                state.bg = view.bg;
                state.fg = view.fg;
            } else if state.brush.is_none() {
                state.brush = Some(CreateSolidBrush(view.bg));
            }
            if state.panel_brush.is_none() {
                state.panel_brush = Some(CreateSolidBrush(crate::paint::colorref(
                    view.theme.settings_panel(),
                )));
                state.sep_brush = Some(CreateSolidBrush(crate::paint::colorref(
                    view.theme.settings_separator(),
                )));
            }
            state.theme = view.theme;
        }
        let labels = &view.labels;
        // M24d/T1: the tab captions ride the group keys (language switching
        // relabels the bar in place; set_text repaints the owner-draw face).
        set_text(hwnd, ID_TAB_GENERAL, &labels.group_general);
        set_text(hwnd, ID_TAB_APPEARANCE, &labels.group_appearance);
        set_text(hwnd, ID_TAB_CMD, &labels.group_cmd);
        set_text(hwnd, ID_TAB_SEARCH, &labels.group_search);
        set_text(hwnd, ID_LBL_LANG, &labels.language);
        set_text(hwnd, ID_GRP_EVERYTHING, &labels.everything_enabled);
        set_text(hwnd, ID_GRP_HISTORY, &labels.last_query);
        set_text(hwnd, ID_LBL_PINYIN, &labels.pinyin);
        // M24g/Q4: the eight check-row labels ride the SAME reseed funnel.
        set_text(hwnd, ID_LBL_AUTOSTART, &labels.autostart);
        set_text(hwnd, ID_LBL_SHOW_START, &labels.show_on_startup);
        set_text(hwnd, ID_LBL_HIDE_FOCUS, &labels.hide_on_focus_loss);
        set_text(hwnd, ID_LBL_IGNORE_FULL, &labels.ignore_hotkey_fullscreen);
        set_text(hwnd, 22, &labels.theme);
        set_text(hwnd, 28, &labels.editor_path);
        set_text(hwnd, 32, &labels.search_mode);
        set_text(hwnd, 34, &labels.search_max);
        set_text(hwnd, 36, &labels.debounce_ms);
        set_text(hwnd, 39, &labels.everything_max);
        set_text(hwnd, ID_BTN_BROWSE, &labels.browse);
        set_text(hwnd, ID_BTN_RESET, &labels.reset);
        // M24g/Q4: every box reads the shared short caption (the label column
        // owns the meaning; pinyin's old empty caption is history — the
        // draw_text_clip guard stays as the belt).
        for id in CHECK_IDS {
            set_text(hwnd, id, &labels.enable);
        }
        let cfg = &view.config;
        let lang_idx = match cfg.general.language.trim() {
            "zh-CN" => 1,
            "en" => 2,
            _ => 0,
        };
        let theme_idx = if cfg.general.theme == "dark" { 1 } else { 0 };
        let mode_idx = if cfg.search.mode.as_str() == "regex" {
            1
        } else {
            0
        };
        let lq_idx = match cfg.history.last_query.as_str() {
            "keep" => 1,
            "clear" => 2,
            _ => 0,
        };
        // M24b: the preset button DERIVES its face from the two live fields
        // (exact factory pairs only; anything else reads 「自定义」).
        let preset_idx = match (cfg.cmd.executable.as_str(), cfg.cmd.arguments.trim()) {
            ("cmd.exe", "/c") => 0,
            (exe, "-Command")
                if {
                    let stem = exe
                        .rsplit(['\\', '/'])
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let stem = stem.trim_end_matches(".exe");
                    stem == "powershell" || stem == "pwsh"
                } =>
            {
                1
            }
            _ => 2,
        };
        // M24c/C1+C2: the four level selectors seed to the NEAREST level of
        // the live config value (legacy hand edits stay ON DISK until the
        // user actually picks — the status line carries the hint instead of
        // a silent rewrite).
        let width_idx = nearest_level(&WIDTH_LEVELS, cfg.ui.width_ratio);
        let top_idx = nearest_level(&TOP_LEVELS, cfg.ui.top_ratio);
        let total_idx = nearest_level(&TOTAL_LEVELS, cfg.ui.total_height_ratio);
        let font_idx = nearest_font_level(cfg.ui.font_size);
        // M24d/T2: the hint NAMES the off-level rows (display-string single
        // source, joined through level_note_sep); None = everything on-level.
        let hint = level_hint(cfg, labels);
        for (slot, (id, index)) in [
            (ID_COMBO_LANG, lang_idx),
            (ID_COMBO_THEME, theme_idx),
            (ID_COMBO_MODE, mode_idx),
            (ID_COMBO_LQ, lq_idx),
            (ID_COMBO_PRESET, preset_idx),
            (ID_COMBO_WIDTH, width_idx),
            (ID_COMBO_TOP, top_idx),
            (ID_COMBO_TOTAL, total_idx),
            (ID_COMBO_FONT, font_idx),
        ]
        .iter()
        .enumerate()
        {
            set_text(hwnd, *id, combo_label(*id, *index, labels));
            if let Some(state) = state_of(hwnd) {
                state.combos[slot] = *index as i32;
            }
        }
        // M24c/C4: the preset drives the shell-edit lock on every reseed.
        update_shell_lock(hwnd, shell_locked(preset_idx));
        for (slot, (id, on)) in [
            (ID_CHK_AUTOSTART, cfg.general.autostart),
            (ID_CHK_SHOW_START, cfg.general.show_on_startup),
            (ID_CHK_HIDE_FOCUS, cfg.general.hide_on_focus_loss),
            (ID_CHK_IGNORE_FULL, cfg.general.ignore_hotkey_fullscreen),
            (ID_CHK_PINYIN, cfg.search.pinyin),
            (ID_CHK_EVERY, cfg.everything.enabled),
            (ID_CHK_SCROLLBAR, cfg.ui.scrollbar),
            (ID_CHK_SHOW_CONSOLE, cfg.cmd.show_console),
            (ID_CHK_ALLOW_MULTI, cfg.cmd.allow_multiline),
            (ID_CHK_PAUSE_EXIT, cfg.cmd.pause_on_exit),
        ]
        .iter()
        .enumerate()
        {
            if let Some(state) = state_of(hwnd) {
                state.checks[slot] = *on;
            }
            let _ = id;
        }
        set_edit_text(hwnd, ID_EDIT_EDITOR, &cfg.general.editor_path);
        set_edit_text(hwnd, ID_EDIT_SMAX, &cfg.search.max_results.to_string());
        set_edit_text(hwnd, ID_EDIT_DEBOUNCE, &cfg.search.debounce_ms.to_string());
        set_edit_text(hwnd, ID_EDIT_EMAX, &cfg.everything.max_results.to_string());
        set_edit_text(hwnd, ID_EDIT_WDIR, &cfg.cmd.working_dir);
        set_edit_text(hwnd, ID_EDIT_SHELL_EXE, &cfg.cmd.executable);
        set_edit_text(hwnd, ID_EDIT_SHELL_ARGS, &cfg.cmd.arguments);
        set_edit_text(hwnd, ID_EDIT_HOTKEY, &cfg.hotkey.binding);
        // M24c hints (same single status row): off-level values announce the
        // snap-to-level save; retired [ui] keys announce the disk cleanup ask.
        // Neither ever mutates the file by itself. The status helpers read
        // the palette from the LIVE view, so the note rides the same reseed
        // path as the faces. M24c-fix2/G2: the 档位 family is ERROR-class
        // (existing status_error red channel, wording untouched); a purely
        // retired-key ask stays INFO grey (it announces nothing adjusted).
        // M24d/T2: the red hint now NAMES the off-level rows themselves.
        let rows_off = hint.is_some();
        if rows_off || !cfg.ui.retired_keys.is_empty() {
            let mut note = hint.unwrap_or_default();
            if !cfg.ui.retired_keys.is_empty() {
                if !note.is_empty() {
                    note.push(' ');
                }
                note.push_str(&labels.retired_note);
            }
            if let Some(state) = state_of(hwnd) {
                if rows_off {
                    status_err(state, &note);
                } else {
                    status_raw(state, &note);
                }
            }
        }
        // M24b static faces refreshed for language switching (M24d: the
        // 外观/命令行 captions moved up into the TAB bar block).
        set_text(hwnd, ID_GRP_HOTKEY, &labels.group_hotkey);
        // M25: the capture button relabels with every other face — EXCEPT
        // mid-capture, where its caption is the live prompt/preview state
        // (a language flip keeps the capture running on the NEW prompt).
        if let Some(state) = state_of(hwnd) {
            if state.hotkey_capturing {
                set_text(hwnd, ID_BTN_HOTKEY_CAPTURE, &labels.hotkey_capturing);
            } else {
                set_text(hwnd, ID_BTN_HOTKEY_CAPTURE, &labels.hotkey_capture);
            }
        } else {
            set_text(hwnd, ID_BTN_HOTKEY_CAPTURE, &labels.hotkey_capture);
        }
        set_text(hwnd, ID_LBL_WIDTH, &labels.width_ratio);
        set_text(hwnd, ID_LBL_TOP, &labels.top_ratio);
        set_text(hwnd, ID_LBL_TOTAL, &labels.height_ratio);
        set_text(hwnd, ID_LBL_FONT, &labels.font_scroll_labels);
        // M24g/Q4: the remaining four check-row labels (the boxes ride the
        // shared caption loop above).
        set_text(hwnd, ID_LBL_SCROLLBAR, &labels.scrollbar);
        set_text(hwnd, ID_LBL_SHOW_CONSOLE, &labels.show_console);
        set_text(hwnd, ID_LBL_ALLOW_MULTI, &labels.allow_multiline);
        set_text(hwnd, ID_LBL_PAUSE_EXIT, &labels.pause_on_exit);
        set_text(hwnd, ID_LBL_WDIR, &labels.working_dir);
        set_text(hwnd, ID_LBL_SHELL_EXE, &labels.shell_exe);
        set_text(hwnd, ID_LBL_SHELL_ARGS, &labels.shell_arguments);
        set_text(hwnd, ID_LBL_PRESET, &labels.shell_preset);
        set_text(hwnd, ID_BTN_BROWSE_DIR, &labels.browse);
        set_text(hwnd, ID_BTN_BROWSE_EXE, &labels.browse);
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

unsafe fn find_child(hwnd: HWND, id: usize) -> HWND {
    unsafe { GetDlgItem(Some(hwnd), id as i32).unwrap_or(HWND(std::ptr::null_mut())) }
}

unsafe fn set_text(hwnd: HWND, id: usize, text: &str) {
    unsafe {
        let c = find_child(hwnd, id);
        if !c.0.is_null() {
            let t = wide(text);
            let _ = SetWindowTextW(c, PCWSTR(t.as_ptr()));
            let _ = InvalidateRect(Some(c), None, false);
        }
    }
}

/// Skips the write while the user is typing in that exact edit (the refresh
/// fires from the reload path; the field is authoritative for itself).
unsafe fn set_edit_text(hwnd: HWND, id: usize, text: &str) {
    unsafe {
        let c = find_child(hwnd, id);
        if !c.0.is_null() && GetFocus() != c {
            let t = wide(text);
            let _ = SetWindowTextW(c, PCWSTR(t.as_ptr()));
        }
    }
}

unsafe fn edit_text(hwnd: HWND, id: usize) -> String {
    unsafe {
        let c = find_child(hwnd, id);
        if c.0.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 2048];
        let len = GetWindowTextW(c, &mut buf).max(0) as usize;
        let len = len.min(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }
}

/// The ONE apply funnel: config key -> in-place write -> status line.
/// Values stay RAW here — `zr_core::config::set_key_in_text` renders the
/// scalar exactly once (pre-rendering would double-quote strings).
/// On write failure the controls are RE-SEEDED from the live config so the
/// UI never lies about a value that never landed.
unsafe fn apply_kv(hwnd: HWND, state: &SettingsState, section: &str, key: &str, value: &str) {
    unsafe {
        match crate::window::settings_apply(state.main, section, key, value) {
            Ok(()) => {
                status_line(state, None);
                // M24c-fix/F2: when the LIVE config cannot keep this picked
                // level (a legacy hand-edited neighbour breaks the sum
                // guard), the refresh chain has already re-seeded the face —
                // the status line MUST announce the adjustment with the
                // EFFECTIVE percent. Never a silent face jump again.
                if section == "ui"
                    && matches!(key, "top_ratio" | "total_height_ratio")
                    && let (Some(view), Ok(picked)) = (
                        crate::window::settings_view(state.main),
                        value.parse::<f64>(),
                    )
                {
                    let live = if key == "top_ratio" {
                        view.config.ui.top_ratio
                    } else {
                        view.config.ui.total_height_ratio
                    };
                    if let Some(pct) = clamp_notice(picked, live) {
                        // G2: 钳制通告同属档位家族 — 红色既有通道。
                        let msg = view.labels.clamp_note.replace("{pct}", &format!("{pct}%"));
                        status_err(state, &msg);
                    }
                }
            }
            Err(err) => {
                status_line(state, Some(&err));
                if let Some(view) = crate::window::settings_view(state.main) {
                    apply_view(hwnd, &view);
                }
            }
        }
    }
}

/// Invalid number input: status speaks the validation key alone (no
/// write-failed prefix — nothing failed to write), the numeric fields snap
/// back to the live config, NOTHING is written.
unsafe fn reject_number(state: &SettingsState, hwnd: HWND) {
    unsafe {
        let Some(view) = crate::window::settings_view(state.main) else {
            return;
        };
        status_err(state, &view.labels.invalid_number);
        set_edit_text(
            hwnd,
            ID_EDIT_SMAX,
            &view.config.search.max_results.to_string(),
        );
        set_edit_text(
            hwnd,
            ID_EDIT_DEBOUNCE,
            &view.config.search.debounce_ms.to_string(),
        );
        set_edit_text(
            hwnd,
            ID_EDIT_EMAX,
            &view.config.everything.max_results.to_string(),
        );
    }
}

/// M24b/S2: the hotkey commit path — 格式(含 F24 上限) → 试注册 → 成功才
/// 写盘 → 失败回滚旧注册（funnel lives in window.rs; this fn only owns the
/// two bilingual status texts and the snap-back）。
unsafe fn commit_hotkey(hwnd: HWND, state: &SettingsState) {
    unsafe {
        // M25: while the capture button holds the row, typed-text commits are
        // frozen — 禁第二提交路径 (the capture legs drive the SAME funnel below).
        if state.hotkey_capturing {
            return;
        }
        let text = edit_text(hwnd, ID_EDIT_HOTKEY).trim().to_string();
        commit_hotkey_text(hwnd, state, &text);
    }
}

/// M25: the ONE hotkey commit funnel, text-parameterised so the 甲案 edit
/// path (`commit_hotkey`) and the capture button share it verbatim — try
/// register → write in place on success → rollback + red on failure.
/// Returns true when the row reached a committed or legal-no-op state.
unsafe fn commit_hotkey_text(hwnd: HWND, state: &SettingsState, text: &str) -> bool {
    unsafe {
        let Some(view) = crate::window::settings_view(state.main) else {
            return false;
        };
        let labels = &view.labels;
        let text = text.trim().to_string();
        let current = view.config.hotkey.binding.clone();
        if text.is_empty() {
            set_edit_text(hwnd, ID_EDIT_HOTKEY, &current);
            return false;
        }
        if text == current {
            return true; // untouched or re-typed: nothing to write, no lie
        }
        if crate::hotkey::parse_binding(&text).is_err() {
            status_err(state, &labels.hotkey_invalid);
            set_edit_text(hwnd, ID_EDIT_HOTKEY, &current);
            return false;
        }
        match crate::window::settings_try_hotkey(state.main, &text) {
            Ok(()) => {
                status_line(state, None);
                true
            }
            Err(_) => {
                status_err(state, &labels.hotkey_conflict);
                set_edit_text(hwnd, ID_EDIT_HOTKEY, &current);
                false
            }
        }
    }
}

/// M25: enter capture — pause the LIVE chord (the old key must not summon
/// the popup and steal the focus back mid-capture), flip the caption to the
/// measured prompt, and grab focus so real WM_KEYDOWN/WM_SYSKEYDOWN land on
/// this button (事件同路径 — no polling, no timers).
unsafe fn enter_capture(hwnd: HWND, state: &mut SettingsState) {
    unsafe {
        if state.hotkey_capturing {
            return; // re-entry guard (stray clicks/keyups while capturing)
        }
        state.hotkey_paused = crate::window::settings_hotkey_pause(state.main);
        state.hotkey_capturing = true;
        let Some(view) = crate::window::settings_view(state.main) else {
            return;
        };
        set_text(hwnd, ID_BTN_HOTKEY_CAPTURE, &view.labels.hotkey_capturing);
        let btn = find_child(hwnd, ID_BTN_HOTKEY_CAPTURE);
        if !btn.0.is_null() {
            let _ = SetFocus(Some(btn));
        }
    }
}

/// M25: leave capture WITHOUT committing — the paused chord is restored
/// unconditionally, the preview rolls back to the live binding, the caption
/// returns to idle. Idempotent (every exit path funnels here).
unsafe fn cancel_capture(hwnd: HWND, state: &mut SettingsState) {
    unsafe {
        state.hotkey_capturing = false;
        let Some(prev) = state.hotkey_paused.take() else {
            return;
        };
        crate::window::settings_hotkey_restore(state.main, &prev);
        let Some(view) = crate::window::settings_view(state.main) else {
            return;
        };
        set_edit_text(hwnd, ID_EDIT_HOTKEY, &view.config.hotkey.binding);
        set_text(hwnd, ID_BTN_HOTKEY_CAPTURE, &view.labels.hotkey_capture);
    }
}

/// M25: one captured key while in capture mode. Esc cancels; a bare key or
/// an unmappable VK reads RED on the spot (existing 短句通道, the capture
/// stays); a full chord PREVIEWS in the binding box, then rides the single
/// commit funnel. The pause is restored BEFORE the funnel so the funnel
/// always sees a registered baseline (new==old then = legal silent no-op,
/// no churn — the task-book 不重注册 holds inside the funnel). On rejection
/// the capture CONTINUES, re-pausing so the restored old chord cannot
/// steal focus again.
unsafe fn handle_capture_key(hwnd: HWND, state: &mut SettingsState, vk: usize) {
    unsafe {
        if !state.hotkey_capturing {
            return;
        }
        let vk = vk as u32;
        if vk == VK_ESCAPE.0 as u32 {
            cancel_capture(hwnd, state);
            return;
        }
        // REALTIME modifier read inside the message path — the E1 fix#4
        // precedent (GetKeyState is per-thread and stale for a control that
        // never dequeued the modifier; GetAsyncKeyState is the live global
        // state, still non-polling: read once PER EVENT).
        let down = |k: VIRTUAL_KEY| GetAsyncKeyState(k.0 as i32) < 0;
        let Some(view) = crate::window::settings_view(state.main) else {
            return;
        };
        let Some(chord) = format_chord(
            vk,
            down(VK_CONTROL),
            down(VK_MENU),
            down(VK_SHIFT),
            down(VK_LWIN) || down(VK_RWIN),
        ) else {
            status_err(state, &view.labels.hotkey_invalid);
            return; // 当场红拒，停留捕获态可重按
        };
        set_edit_text(hwnd, ID_EDIT_HOTKEY, &chord); // 组键串即时预览
        if let Some(prev) = state.hotkey_paused.take() {
            crate::window::settings_hotkey_restore(state.main, &prev);
        }
        if commit_hotkey_text(hwnd, state, &chord) {
            state.hotkey_capturing = false;
            set_text(hwnd, ID_BTN_HOTKEY_CAPTURE, &view.labels.hotkey_capture);
        } else {
            state.hotkey_paused = crate::window::settings_hotkey_pause(state.main);
        }
    }
}

/// M25: capture-mode subclass of the button. While capturing it consumes
/// WM_KEYDOWN/WM_SYSKEYDOWN (forwarding the VK to the parent on the shared
/// WM_COMMAND channel — the hotkey_edit_proc precedent) and swallows
/// WM_KEYUP so Space/Enter cannot re-trigger BN_CLICKED; everything else
/// chains to `btn_esc_proc` BY NAME (its GWLP_USERDATA prev slot is left
/// untouched, so the window Esc-close behaviour survives when NOT capturing
/// and the raw BUTTON proc still runs underneath when it is).
unsafe extern "system" fn hotkey_capture_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let Ok(parent) = GetParent(hwnd) else {
            return btn_esc_proc(hwnd, msg, wparam, lparam);
        };
        let capturing = state_of(parent).is_some_and(|state| state.hotkey_capturing);
        if capturing {
            if (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN) && wparam.0 != 0 {
                let _ = SendMessageW(
                    parent,
                    WM_COMMAND,
                    Some(WPARAM(ID_BTN_HOTKEY_CAPTURE | (HOTKEY_CHORD_CODE << 16))),
                    Some(LPARAM(wparam.0 as isize)),
                );
                return LRESULT(0);
            }
            if msg == WM_KEYUP {
                return LRESULT(0);
            }
            if msg == WM_KILLFOCUS {
                // 点击他处=离开录入行 — restore via the parent funnel.
                let _ = SendMessageW(
                    parent,
                    WM_COMMAND,
                    Some(WPARAM(
                        ID_BTN_HOTKEY_CAPTURE | (HOTKEY_LOSTFOCUS_CODE << 16),
                    )),
                    Some(LPARAM(0)),
                );
            }
        }
        btn_esc_proc(hwnd, msg, wparam, lparam)
    }
}

/// M24b/S1: the classic file picker (GetOpenFileNameW). The old "folder
/// mode" here passed 0x40 to this API — but 0x40 in OPENFILENAMEW is
/// OFN_ALLOWMULTISELECT, NOT the IFileDialog FOS_PICKFOLDERS value the
/// comment claimed: folder selection NEVER worked (round-26 user report,
/// fix item 3). Folder picking now rides `pick_folder` below.
unsafe fn pick_path(
    hwnd: HWND,
    _state: &SettingsState,
    buffer: &mut [u16; 2048],
    title: &PCWSTR,
    filter: Option<&PCWSTR>,
) -> Option<String> {
    unsafe {
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: hwnd,
            lpstrFilter: filter.copied().unwrap_or_default(),
            lpstrFile: windows::core::PWSTR(buffer.as_mut_ptr()),
            nMaxFile: buffer.len() as u32,
            lpstrTitle: *title,
            Flags: OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_EXPLORER,
            ..Default::default()
        };
        if !GetOpenFileNameW(&mut ofn).as_bool() {
            return None; // cancel: silent by design, nothing written
        }
        let mut chars: Vec<u16> = Vec::with_capacity(256);
        let mut p = ofn.lpstrFile.0;
        for _ in 0..2047 {
            if *p == 0 {
                break;
            }
            chars.push(*p);
            p = p.add(1);
        }
        Some(String::from_utf16_lossy(&chars))
    }
}

/// M24b-fix item 3: REAL folder selection — the SHELL folder dialog
/// (`SHBrowseForFolderW` + BIF_NEWDIALOGSTYLE, shell32 already on the
/// dependency surface). Cancel returns None WITHOUT writing, matching the
/// file-pick contract. (IFileDialog was tried first in this batch and
/// hung inside Show() on this build: the app manifest carries no
/// Common-Controls v6 dependency the modern dialog needs; a manifest edit
/// is out of this batch's file scope — and the task book asked for the
/// shell folder dialog verbatim.)
unsafe fn pick_folder(hwnd: HWND, title: &PCWSTR) -> Option<String> {
    use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_OK};
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        BIF_EDITBOX, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW,
        SHGetPathFromIDListW,
    };
    unsafe {
        // BIF_NEWDIALOGSTYLE runs the dialog on the COM object model; guard
        // the init like app_index's ComGuard (uninit ONLY a fresh S_OK —
        // the settings thread may already carry an outer apartment).
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return None;
        }
        let bi = BROWSEINFOW {
            hwndOwner: hwnd,
            lpszTitle: *title,
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX,
            ..Default::default()
        };
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            if hr == S_OK {
                CoUninitialize();
            }
            return None; // cancel: silent by design, nothing written
        }
        let mut buf = [0u16; 260];
        let ok = SHGetPathFromIDListW(pidl as *const _, &mut buf);
        CoTaskMemFree(Some(pidl as *const core::ffi::c_void));
        if hr == S_OK {
            CoUninitialize();
        }
        if !ok.as_bool() {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

unsafe fn browse_folder(
    hwnd: HWND,
    state: &SettingsState,
    edit_id: usize,
    section: &str,
    key: &str,
) {
    unsafe {
        let Some(view) = crate::window::settings_view(state.main) else {
            return;
        };
        let title = wide(&view.labels.pick_editor); // reuse the pick dialog title slot
        let Some(chosen) = pick_folder(hwnd, &PCWSTR(title.as_ptr())) else {
            return;
        };
        if std::path::Path::new(&chosen).is_dir() {
            set_text(hwnd, edit_id, &chosen);
            apply_kv(hwnd, state, section, key, &chosen);
        }
    }
}

unsafe fn browse_exe(hwnd: HWND, state: &SettingsState) {
    unsafe {
        let Some(view) = crate::window::settings_view(state.main) else {
            return;
        };
        let title = wide(&view.labels.pick_editor);
        let filter_raw = format!(
            "{}\u{0}*.exe;*.cmd;*.bat\u{0}{}\u{0}*\u{0}\u{0}",
            view.labels.filter_apps, view.labels.filter_all
        );
        let filter: Vec<u16> = filter_raw.encode_utf16().collect();
        let mut buffer = [0u16; 2048];
        let Some(chosen) = pick_path(
            hwnd,
            state,
            &mut buffer,
            &PCWSTR(title.as_ptr()),
            Some(&PCWSTR(filter.as_ptr())),
        ) else {
            return;
        };
        if std::path::Path::new(&chosen).is_file() {
            set_text(hwnd, ID_EDIT_SHELL_EXE, &chosen);
            apply_kv(hwnd, state, "cmd", "executable", &chosen);
        }
    }
}

/// M24b/S1: the preset button writes the (executable, arguments) PAIR from
/// the pure `preset_pair` table; 「自定义」 is an honest no-op (the two
/// fields stay for the user).
unsafe fn apply_preset(hwnd: HWND, state: &SettingsState, index: usize) {
    unsafe {
        let Some(view) = crate::window::settings_view(state.main) else {
            return;
        };
        let typed = edit_text(hwnd, ID_EDIT_SHELL_EXE);
        let current = if typed.trim().is_empty() {
            view.config.cmd.executable.clone()
        } else {
            typed.clone()
        };
        let preset = match index {
            0 => zr_core::provider::cmd::ShellPreset::Cmd,
            1 => zr_core::provider::cmd::ShellPreset::PowerShell,
            _ => zr_core::provider::cmd::ShellPreset::Custom,
        };
        let Some((exe, args)) = zr_core::provider::cmd::preset_pair(preset, &current) else {
            // 「自定义」: honest no-op on disk — but the LOCK flips open now
            // (and the reload-driven reseed would be the only other sync).
            status_raw(state, &view.labels.preset_custom);
            update_shell_lock(hwnd, shell_locked(index));
            return;
        };
        apply_kv(hwnd, state, "cmd", "executable", &exe);
        apply_kv(hwnd, state, "cmd", "arguments", &args);
        // M24c/C4: presets are also synced IMMEDIATELY (the write→reload→
        // apply_view chain re-confirms; a failed write lands the same lock
        // from the live config, never a stale face).
        update_shell_lock(hwnd, shell_locked(index));
    }
}

unsafe fn status_line(state: &SettingsState, err: Option<&str>) {
    unsafe {
        if state.status.0.is_null() {
            return;
        }
        // M24b-fix: the saved/write-failed line is INFO class (the error
        // red is reserved for the three rejection surfaces).
        state.status_error.set(false);
        let Some(view) = crate::window::settings_view(state.main) else {
            return;
        };
        let text = match err {
            None => view.labels.saved.clone(),
            Some(detail) => format!("{} {detail}", view.labels.write_failed),
        };
        let t = wide(&text);
        let _ = SetWindowTextW(state.status, PCWSTR(t.as_ptr()));
    }
}

/// Status line that shows the message verbatim (validation hints must not
/// borrow the write-failure prefix). INFO class: clears the error flag
/// (M24b-fix).
/// M24j: the ONLY mover of the status static — the TOP edge stays pinned to
/// the reset line, a long/多行 message grows the band DOWNWARD into the
/// bottom padding (the grown rect still ends at `client_h - margin`, never
/// clipped). The pure funnel `status_needs_two_lines` owns the decision,
/// measured with the SAME stock font the child carries. Both funnels below
/// call it right after the text write, so 红/灰双通道 share one geometry path.
unsafe fn status_fit(state: &SettingsState, text: &str) {
    unsafe {
        if state.status.0.is_null()
            || state.status_h2 <= state.status_row.bottom - state.status_row.top
        {
            return;
        }
        let hdc = GetDC(None);
        let font = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let tw = text_px(hdc, text).unwrap_or(0);
        SelectObject(hdc, old);
        ReleaseDC(None, hdc);
        let two = status_needs_two_lines(text, tw, state.status_row.right - state.status_row.left);
        let h = if two {
            state.status_h2
        } else {
            state.status_row.bottom - state.status_row.top
        };
        let y = state.status_row.top;
        let _ = MoveWindow(
            state.status,
            state.status_row.left,
            y,
            state.status_row.right - state.status_row.left,
            h,
            true,
        );
    }
}

unsafe fn status_raw(state: &SettingsState, text: &str) {
    unsafe {
        if state.status.0.is_null() {
            return;
        }
        state.status_error.set(false);
        let t = wide(text);
        let _ = SetWindowTextW(state.status, PCWSTR(t.as_ptr()));
        status_fit(state, text);
    }
}

/// M24b-fix: ERROR-class status message (the rejection surfaces: shell exe
/// 不存在 / 热键非法+注册失败回滚 / 数字框拒输). Same single row, same
/// SetWindowText path — ONLY the colour class flips: WM_CTLCOLORSTATIC then
/// paints Theme::error_text (per-theme red, 亮暗双刷, 取色进闸门).
unsafe fn status_err(state: &SettingsState, text: &str) {
    unsafe {
        if state.status.0.is_null() {
            return;
        }
        let t = wide(text);
        let _ = SetWindowTextW(state.status, PCWSTR(t.as_ptr()));
        status_fit(state, text);
        // Flag AFTER the text write so even a repeated identical message
        // re-paints under the error class via the explicit invalidate.
        state.status_error.set(true);
        let _ = InvalidateRect(Some(state.status), None, true);
    }
}

/// Pure mapping used by BOTH click handling and the unit gate: control id ->
/// (section, key) in config terms. Keeping it pure pins the whole surface
/// without touching the desktop.
pub fn control_binding(id: usize) -> Option<(&'static str, &'static str)> {
    match id {
        ID_COMBO_LANG => Some(("general", "language")),
        ID_COMBO_THEME => Some(("general", "theme")),
        ID_CHK_AUTOSTART => Some(("general", "autostart")),
        ID_CHK_SHOW_START => Some(("general", "show_on_startup")),
        ID_CHK_HIDE_FOCUS => Some(("general", "hide_on_focus_loss")),
        ID_CHK_IGNORE_FULL => Some(("general", "ignore_hotkey_fullscreen")),
        ID_EDIT_EDITOR => Some(("general", "editor_path")),
        ID_CHK_PINYIN => Some(("search", "pinyin")),
        ID_COMBO_MODE => Some(("search", "mode")),
        ID_EDIT_SMAX => Some(("search", "max_results")),
        ID_EDIT_DEBOUNCE => Some(("search", "debounce_ms")),
        ID_CHK_EVERY => Some(("everything", "enabled")),
        ID_EDIT_EMAX => Some(("everything", "max_results")),
        ID_COMBO_LQ => Some(("history", "last_query")),
        // M24c/C1+C2: the four level selectors commit through this table (the
        // option strings ARE the disk values); checks ride the standard
        // funnels. The hotkey edit and the preset combo are the two SPECIAL
        // funnels and must not bind here.
        ID_COMBO_WIDTH => Some(("ui", "width_ratio")),
        ID_COMBO_TOP => Some(("ui", "top_ratio")),
        ID_COMBO_TOTAL => Some(("ui", "total_height_ratio")),
        ID_COMBO_FONT => Some(("ui", "font_size")),
        ID_CHK_SCROLLBAR => Some(("ui", "scrollbar")),
        ID_CHK_SHOW_CONSOLE => Some(("cmd", "show_console")),
        ID_CHK_ALLOW_MULTI => Some(("cmd", "allow_multiline")),
        ID_CHK_PAUSE_EXIT => Some(("cmd", "pause_on_exit")),
        ID_EDIT_WDIR => Some(("cmd", "working_dir")),
        ID_EDIT_SHELL_EXE => Some(("cmd", "executable")),
        ID_EDIT_SHELL_ARGS => Some(("cmd", "arguments")),
        _ => None,
    }
}

/// Choice index -> config value (language / theme / mode / last_query).
pub fn combo_value(id: usize, index: usize) -> Option<&'static str> {
    match (id, index) {
        (ID_COMBO_LANG, 0) => Some("system"),
        (ID_COMBO_LANG, 1) => Some("zh-CN"),
        (ID_COMBO_LANG, 2) => Some("en"),
        (ID_COMBO_THEME, 0) => Some("light"),
        (ID_COMBO_THEME, 1) => Some("dark"),
        (ID_COMBO_MODE, 0) => Some("in"),
        (ID_COMBO_MODE, 1) => Some("regex"),
        (ID_COMBO_LQ, 0) => Some("select_all"),
        (ID_COMBO_LQ, 1) => Some("keep"),
        (ID_COMBO_LQ, 2) => Some("clear"),
        // M24c: level index -> exact disk string (the write domain IS the
        // level set — no free-form ratio/px value can leave this window).
        (ID_COMBO_WIDTH, i) => WIDTH_VALUES.get(i).copied(),
        (ID_COMBO_TOP, i) => TOP_VALUES.get(i).copied(),
        (ID_COMBO_TOTAL, i) => TOTAL_VALUES.get(i).copied(),
        (ID_COMBO_FONT, i) => FONT_VALUES.get(i).copied(),
        _ => None,
    }
}

/// Numeric edits validate as NON-NEGATIVE integers; empty/oversized values
/// never reach the disk. Pure so the gate can pin the matrix.
pub fn parse_number(text: &str, max: u64) -> Option<u64> {
    let value: u64 = text.trim().parse().ok()?;
    (value <= max).then_some(value)
}

/// max_results floors at 1 (the in-session doubling lives above it);
/// debounce_ms floors at 0.
pub fn parse_results_max(text: &str) -> Option<u64> {
    let value = parse_number(text, 1_000_000)?;
    (value >= 1).then_some(value)
}

// ---------------------------------------------------------------------------
// Owner-draw painting (THE theme surface; no native control face anywhere)
// ---------------------------------------------------------------------------

unsafe fn draw_text_clip(
    hdc: HDC,
    rect: &RECT,
    text: &str,
    color: COLORREF,
    align: DRAW_TEXT_FORMAT,
) {
    unsafe {
        // M24f root cause (tab-3 fastfail, VEH-pinned C0000005 inside
        // user32): windows-rs hands DrawTextW the as_ptr() of an EMPTY
        // slice — a dangling pointer user32 probes regardless of length.
        // An empty caption draws nothing; return before the call.
        if text.is_empty() {
            return;
        }
        let mut t = text.encode_utf16().collect::<Vec<u16>>();
        SetTextColor(hdc, color);
        let _ = SetBkMode(hdc, TRANSPARENT);
        let mut rc = *rect;
        DrawTextW(hdc, &mut t, &mut rc, DT_VCENTER | DT_SINGLELINE | align);
    }
}

unsafe fn on_drawitem(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    unsafe {
        let Some(state) = state_of(hwnd) else {
            return LRESULT(1);
        };
        let di = &*(lparam.0 as *const DRAWITEMSTRUCT);
        let id = di.CtlID as usize;
        let hdc = HDC(di.hDC.0);
        let rc = di.rcItem;
        let s = |v: i32| scale96(v, state.dpi);
        let theme = state.theme;
        let bg = paint_bg(state);
        let fg = paint_fg(state);
        let pressed = di.itemState.0 & ODS_SELECTED.0 != 0;
        // M24c/C4: the locked browse-exe button reads dimmed (the SAME
        // secondary_text source the disabled edits use — never invisible).
        let disabled = di.itemState.0 & ODS_DISABLED.0 != 0;
        let box_id = check_slot(id);
        let combo_id = combo_slot(id);
        // M24d/T1: the ACTIVE tab segment fills with the accent (same live
        // theme single source, 明暗双刷); inactive segments stay framed dim.
        let selected_tab = TAB_IDS
            .iter()
            .position(|&t| t == id)
            .is_some_and(|ti| ti == state.tab);
        // M24f/P2: nav-column members (四 tab + 恢复默认) sit ON the panel
        // face — the clear brush and the idle face both read the optional
        // settings_panel colour (via state.panel_brush), never a literal.
        let in_nav = TAB_IDS.contains(&id) || id == ID_BTN_RESET;
        let face = if pressed || selected_tab {
            crate::paint::colorref(theme.selected_background)
        } else if in_nav {
            crate::paint::colorref(theme.settings_panel())
        } else {
            bg
        };
        let text_color = if pressed || selected_tab {
            crate::paint::colorref(theme.selected_text)
        } else if disabled {
            crate::paint::colorref(theme.secondary_text)
        } else {
            fg
        };
        // Clear the whole item to ITS OWN surface FIRST (owner-draw buttons
        // carry no face of their own): nav members clear to the panel brush.
        let clear = if in_nav {
            state.panel_brush.or(state.brush)
        } else {
            state.brush
        };
        if let Some(brush) = clear {
            FillRect(hdc, &rc, brush);
        }
        let mut text_rect = rc;
        if let Some(slot) = box_id {
            // checkbox: frame + accent fill + text
            let size = s(16);
            let pad = s(2);
            let mid = rc.top + (rc.bottom - rc.top) / 2;
            let box_rect = RECT {
                left: rc.left + pad,
                top: mid - size / 2,
                right: rc.left + pad + size,
                bottom: mid + size / 2,
            };
            let frame = crate::paint::colorref(theme.border);
            rectangle_border(hdc, &box_rect, frame, face);
            if state.checks[slot] {
                let inset = s(4);
                let inner = inset_rect(&box_rect, inset);
                let accent = crate::paint::colorref(theme.selected_background);
                fill_solid(hdc, &inner, accent);
            }
            text_rect.left = box_rect.right + s(8);
        } else if combo_id.is_some() {
            // choice button: frame + current label + right arrow
            let frame = crate::paint::colorref(theme.border);
            rectangle_border(hdc, &inset_rect(&rc, s(1)), frame, face);
            // E2: label keeps the MENU left padding (same constant source as
            // the right-click/tray popups) instead of hugging the frame.
            text_rect.left = rc.left + crate::menu::pad_left(state.dpi);
            text_rect.right = rc.right - s(22);
        } else {
            // push button: framed rect, text centred
            let frame = crate::paint::colorref(theme.border);
            rectangle_border(hdc, &inset_rect(&rc, s(1)), frame, face);
        }
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(HWND(di.hwndItem.0), &mut buf).max(0) as usize;
        let text = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
        if combo_id.is_some() {
            draw_text_clip(hdc, &text_rect, &text, text_color, DT_LEFT);
            // ▼ arrow through an fg pen (RectangleBorder restores the stock
            // pen after itself; the arrow must match the theme, not white).
            let cx = (text_rect.right + rc.right - s(6)) / 2;
            let cy = (rc.top + rc.bottom) / 2;
            let pts = [
                POINT {
                    x: cx - s(4),
                    y: cy - s(2),
                },
                POINT {
                    x: cx,
                    y: cy + s(3),
                },
                POINT {
                    x: cx + s(4),
                    y: cy - s(2),
                },
            ];
            let pen = windows::Win32::Graphics::Gdi::CreatePen(
                windows::Win32::Graphics::Gdi::PS_SOLID,
                1,
                text_color,
            );
            let old = windows::Win32::Graphics::Gdi::SelectObject(
                hdc,
                windows::Win32::Graphics::Gdi::HGDIOBJ(pen.0),
            );
            let _ = Polyline(hdc, &pts);
            let _ = windows::Win32::Graphics::Gdi::SelectObject(
                hdc,
                windows::Win32::Graphics::Gdi::HGDIOBJ(old.0),
            );
            let _ = DeleteObject(pen.into());
        } else {
            let align = if box_id.is_some() { DT_LEFT } else { DT_CENTER };
            draw_text_clip(hdc, &text_rect, &text, text_color, align);
        }
        LRESULT(1)
    }
}

fn inset_rect(rc: &RECT, by: i32) -> RECT {
    RECT {
        left: rc.left + by,
        top: rc.top + by,
        right: rc.right - by,
        bottom: rc.bottom - by,
    }
}

fn paint_bg(state: &SettingsState) -> COLORREF {
    state.bg
}

fn paint_fg(state: &SettingsState) -> COLORREF {
    state.fg
}

/// One-pixel frame + filled face: FillRect for the face, then a 1px pen
/// stroke with the NULL brush (both GDI objects are created and deleted
/// inside this call — the live-handle count never grows past the one
/// window brush).
unsafe fn rectangle_border(hdc: HDC, rc: &RECT, color: COLORREF, face: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(face);
        windows::Win32::Graphics::Gdi::FillRect(hdc, rc, brush);
        let _ = DeleteObject(brush.into());
        let null_brush = HBRUSH(GetStockObject(NULL_BRUSH).0);
        let pen = windows::Win32::Graphics::Gdi::CreatePen(
            windows::Win32::Graphics::Gdi::PS_SOLID,
            1,
            color,
        );
        let old_pen = windows::Win32::Graphics::Gdi::SelectObject(
            hdc,
            windows::Win32::Graphics::Gdi::HGDIOBJ(pen.0),
        );
        let old_brush = windows::Win32::Graphics::Gdi::SelectObject(
            hdc,
            windows::Win32::Graphics::Gdi::HGDIOBJ(null_brush.0),
        );
        let _ = windows::Win32::Graphics::Gdi::Rectangle(hdc, rc.left, rc.top, rc.right, rc.bottom);
        let _ = windows::Win32::Graphics::Gdi::SelectObject(
            hdc,
            windows::Win32::Graphics::Gdi::HGDIOBJ(old_pen.0),
        );
        let _ = windows::Win32::Graphics::Gdi::SelectObject(
            hdc,
            windows::Win32::Graphics::Gdi::HGDIOBJ(old_brush.0),
        );
        let _ = DeleteObject(pen.into());
    }
}

unsafe fn fill_solid(hdc: HDC, rc: &RECT, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        windows::Win32::Graphics::Gdi::FillRect(hdc, rc, brush);
        let _ = DeleteObject(brush.into());
    }
}

/// M24c/C4: the shell-edit LOCK subclass. `EnableWindow(false)` filters the
/// real input queue but a POSTED WM_KEYDOWN/WM_CHAR still reaches the EDIT
/// (gated cases drive it exactly that way) — so when the control is disabled
/// the proc swallows every input message itself. Chain: lock → center
/// → original; the previous proc rides this control's GWLP_USERDATA
/// (hotkey precedent), never the dialog state.
unsafe extern "system" fn shell_lock_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if !IsWindowEnabled(hwnd).as_bool()
            && matches!(msg, WM_KEYDOWN | WM_CHAR | WM_SYSKEYDOWN | WM_SYSCHAR)
        {
            return LRESULT(0);
        }
        let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        let orig: WNDPROC = std::mem::transmute::<isize, WNDPROC>(old);
        CallWindowProcW(orig, hwnd, msg, wparam, lparam)
    }
}

/// M24e/L6: the generic BUTTON child esc chain — focus on ANY check/combo/
/// push and ESC closes the window exactly like the × (WM_CLOSE through the
/// parent; no draft-preservation semantics claimed). Every other message
/// rides the original BUTTON proc (GWLP_USERDATA slot = prev, hotkey
/// precedent). Tab buttons carry their OWN esc arm in `tab_btn_proc`;
/// EDIT children are covered by the `edit_center_proc` esc arm (the
/// hotkey/shell-lock chains forward through it).
unsafe extern "system" fn btn_esc_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_KEYDOWN && wparam.0 as u32 == VK_ESCAPE.0 as u32 {
            if let Ok(parent) = GetParent(hwnd)
                && !parent.0.is_null()
            {
                let _ = PostMessageW(Some(parent), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        if old == 0 {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let orig: WNDPROC = std::mem::transmute::<isize, WNDPROC>(old);
        CallWindowProcW(orig, hwnd, msg, wparam, lparam)
    }
}

/// M24d/T1: swaps the visible page — ShowWindow ONLY. Controls are never
/// destroyed or re-created, so values AND unsaved edit text survive the
/// round trip; the window rect is never touched (the layout sized the frame
/// for all four pages at once — 禁切 tab 窗体跳动). Focus lands on the
/// activated tab button: after a switch the focused control is always
/// visible, so the ring cannot trap the caret on a hidden page (焦点环不困人).
unsafe fn switch_tab(hwnd: HWND, state: &mut SettingsState, target: usize) {
    unsafe {
        if target >= TAB_IDS.len() || target == state.tab {
            return;
        }
        // M25: 切 tab = 取消捕获 (restore the paused chord BEFORE the focus
        // move; cancel_capture is idempotent so the WM_KILLFOCUS that the
        // SetFocus below re-fires into the capture button is a no-op).
        cancel_capture(hwnd, state);
        state.tab = target;
        for (page, kids) in state.page_children.iter().enumerate() {
            let cmd = if page == target { SW_SHOW } else { SW_HIDE };
            for &kid in kids {
                if !kid.0.is_null() {
                    let _ = ShowWindow(kid, cmd);
                }
            }
        }
        let btn = state.tabs[target];
        if !btn.0.is_null() {
            let _ = SetFocus(Some(btn));
        }
        for &btn in &state.tabs {
            if !btn.0.is_null() {
                let _ = InvalidateRect(Some(btn), None, false);
            }
        }
        // Full-frame repaint: the revealed page carries stale undefined bits
        // until painted, and the theme brush is the only valid background.
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

/// M24d/T1: keyboard subclass for the four tab buttons — ←/→ (and ↑/↓) plus
/// Ctrl+Tab move the tab ring, the new button keeps the focus. Everything
/// else (space/enter/BN_CLICKED production included) rides the original
/// BUTTON proc; the prev proc lives in the button's own GWLP_USERDATA
/// (hotkey precedent).
unsafe extern "system" fn tab_btn_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_KEYDOWN {
            let vk = wparam.0 as u32;
            // M24e/L6: ESC on a focused tab button closes the window (× 同径).
            if vk == VK_ESCAPE.0 as u32 {
                if let Ok(parent) = GetParent(hwnd)
                    && !parent.0.is_null()
                {
                    let _ = PostMessageW(Some(parent), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            }
            // M24e/L1: the stack is VERTICAL now — ↑/← = previous, ↓/→ = next
            // (循环同义, ring arithmetic unchanged).
            let step = if vk == VK_RIGHT.0 as u32 || vk == VK_DOWN.0 as u32 {
                Some(1i32)
            } else if vk == VK_LEFT.0 as u32 || vk == VK_UP.0 as u32 {
                Some(-1)
            } else if vk == VK_TAB.0 as u32 && GetKeyState(VK_CONTROL.0 as i32) < 0 {
                Some(1)
            } else {
                None
            };
            if let Some(step) = step
                && let Ok(parent) = GetParent(hwnd)
                && !parent.0.is_null()
                && let Some(state) = state_of(parent)
                && let Some(cur) = state.tabs.iter().position(|&t| t == hwnd)
            {
                let n = TAB_IDS.len() as i32;
                let next = ((cur as i32 + step).rem_euclid(n)) as usize;
                switch_tab(parent, state, next);
                return LRESULT(0);
            }
        }
        let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        if old == 0 {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let orig: WNDPROC = std::mem::transmute::<isize, WNDPROC>(old);
        CallWindowProcW(orig, hwnd, msg, wparam, lparam)
    }
}

/// M24c/C4: one place flips the lock — the two shell edits AND the browse-
/// exe button (extension, declared: a picker would defeat the read-only
/// promise). Disabled edits repaint dimmed through the WM_CTLCOLORSTATIC
/// branch; the owner-draw button dims via ODS_DISABLED in on_drawitem.
unsafe fn update_shell_lock(hwnd: HWND, locked: bool) {
    unsafe {
        for id in [ID_EDIT_SHELL_EXE, ID_EDIT_SHELL_ARGS, ID_BTN_BROWSE_EXE] {
            let c = find_child(hwnd, id);
            if !c.0.is_null() {
                let _ = EnableWindow(c, !locked);
                let _ = InvalidateRect(Some(c), None, true);
            }
        }
    }
}

/// M24c/C4 commit-arm guard: is the child alive and ENABLED (locked edits
/// never reach the disk even if a stray notification is posted)?
fn shell_edit_enabled(hwnd: HWND, id: usize) -> bool {
    unsafe {
        let c = find_child(hwnd, id);
        !c.0.is_null() && IsWindowEnabled(c).as_bool()
    }
}

/// E1 (round-25 追加): the pristine EDIT class proc, captured once at
/// subclass install (every settings edit shares the same original). Kept in
/// a process-wide static so the per-window GWLP_USERDATA slot stays free for
/// the hotkey subclass — the chain is hotkey → center → original.
static EDIT_CLASS_DEFAULT: AtomicIsize = AtomicIsize::new(0);

/// E1: centers the single-line EDIT's *client band* on the font line height
/// via WM_NCCALCSIZE — the control rect keeps the shared row box (B1 gate),
/// the text lands on the label/button centerline. Pure non-client math, no
/// magic offsets: `pad = (client_h - tmHeight) / 2` at real font metrics.
unsafe extern "system" fn edit_center_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        // windows-0.62 WNDPROC = Option<fn> with the null niche: a 0 handle
        // transmutes to None and CallWindowProcW(None, ..) falls back to the
        // default proc — no unwrap, no panic path in a window proc.
        let orig: WNDPROC =
            std::mem::transmute::<isize, WNDPROC>(EDIT_CLASS_DEFAULT.load(Ordering::Relaxed));
        // M24e/L6: ESC in ANY edit (the hotkey/shell-lock chains forward
        // through this proc) closes the window like the ×.
        if msg == WM_KEYDOWN && wparam.0 as u32 == VK_ESCAPE.0 as u32 {
            if let Ok(parent) = GetParent(hwnd)
                && !parent.0.is_null()
            {
                let _ = PostMessageW(Some(parent), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        if msg == WM_NCCALCSIZE && wparam.0 != 0 {
            let res = CallWindowProcW(orig, hwnd, msg, wparam, lparam);
            let params = lparam.0 as *mut NCCALCSIZE_PARAMS;
            let rc = &mut (*params).rgrc[0];
            // M24b-fix item 5: horizontal breathing room — SAME pad constant
            // source as the menu left inset (E2 discipline), so typed and
            // pasted text no longer hugs the frame. The DPI comes from the
            // settings state (the same source that sized the layout): a
            // PMv2 top-level still reports the 96 context while it is being
            // built, so querying the child window here would bake a 96-era
            // pad into a 150% face. Guard keeps the client usable at absurd
            // scales (min 2px of visible band).
            let dpi = match GetParent(hwnd).ok().and_then(|p| state_of(p)) {
                Some(s) => s.dpi,
                None => GetDpiForWindow(hwnd),
            };
            let pad = crate::menu::pad_left(dpi);
            if rc.right - rc.left > 2 * pad + 2 {
                rc.left += pad;
                rc.right -= pad;
            }
            let font = SendMessageW(hwnd, WM_GETFONT, Some(WPARAM(0)), Some(LPARAM(0)));
            if font.0 != 0 {
                let hdc = GetDC(Some(hwnd));
                let oldf = SelectObject(hdc, HGDIOBJ(font.0 as *mut core::ffi::c_void));
                let mut tm = TEXTMETRICW::default();
                if GetTextMetricsW(hdc, &mut tm).as_bool() {
                    let th = tm.tmHeight.max(1);
                    let ch = rc.bottom - rc.top;
                    if ch > th {
                        let pad = (ch - th) / 2;
                        rc.top += pad;
                        rc.bottom = rc.top + th;
                    }
                }
                SelectObject(hdc, oldf);
                let _ = ReleaseDC(Some(hwnd), hdc);
            }
            return res;
        }
        CallWindowProcW(orig, hwnd, msg, wparam, lparam)
    }
}

/// E1 (round-25 追加): pasted path text may smuggle control characters into
/// a single-line EDIT (M24afix3-D truth: native paste does NOT truncate).
/// The path-family commits strip them BEFORE the writer — the writer owns
/// TOML escaping (backslashes/quotes), the sanitizer owns un-typeable chars.
/// U+00A0 is deliberately KEPT: it is not a control char and paths may
/// legitimately contain it.
fn sanitize_path_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

/// M25: the capture-side MIRROR of the ONE parser (`hotkey::parse_binding`).
/// Renders a pressed base key + the live modifier flags into a binding
/// string. Main keys are limited to letters/digits/F1-F24 (the 0x70..=0x87
/// span IS the F24 cap) plus the named keys the parser already accepts —
/// nothing new is inventable here. No modifier = `None` (当场红拒, mirroring
/// the parser's rule at render time). Everything Some() returns must
/// round-trip through `parse_binding` (gate-pinned).
fn format_chord(vk: u32, ctrl: bool, alt: bool, shift: bool, win: bool) -> Option<String> {
    let key = match vk {
        v if (0x41..=0x5A).contains(&v) => ((v as u8) as char).to_string(),
        v if (0x30..=0x39).contains(&v) => ((v as u8) as char).to_string(),
        v if (0x70..=0x87).contains(&v) => format!("F{}", v - 0x70 + 1),
        0x20 => "Space".to_string(),
        0x09 => "Tab".to_string(),
        0x0D => "Enter".to_string(),
        0x08 => "Back".to_string(),
        0x2E => "Del".to_string(),
        0x2D => "Ins".to_string(),
        0x24 => "Home".to_string(),
        0x23 => "End".to_string(),
        0x21 => "PgUp".to_string(),
        0x22 => "PgDn".to_string(),
        0x26 => "Up".to_string(),
        0x28 => "Down".to_string(),
        0x25 => "Left".to_string(),
        0x27 => "Right".to_string(),
        _ => return None,
    };
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if win {
        parts.push("Win");
    }
    if parts.is_empty() {
        return None; // 无修饰键 = invalid before the parser is even reached
    }
    parts.push(&key);
    Some(parts.join("+"))
}

/// M24b/S2: ENTER in the binding box commits through the parent (task-book
/// 「失焦/回车触发」). The original EDIT proc is stashed in the control's
/// own GWLP_USERDATA at subclass time (window.rs transmute precedent).
unsafe extern "system" fn hotkey_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_KEYDOWN && wparam.0 == VK_RETURN.0 as usize {
            if let Some(parent) = GetParent(hwnd).ok().filter(|p| !p.0.is_null()) {
                let _ = SendMessageW(
                    parent,
                    WM_COMMAND,
                    Some(WPARAM(ID_EDIT_HOTKEY | (HOTKEY_ENTER_CODE << 16))),
                    Some(LPARAM(hwnd.0 as isize)),
                );
            }
            return LRESULT(0); // swallow ENTER (no default-button bell)
        }
        let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        let orig: windows::Win32::UI::WindowsAndMessaging::WNDPROC =
            std::mem::transmute::<isize, windows::Win32::UI::WindowsAndMessaging::WNDPROC>(old);
        CallWindowProcW(orig, hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = lparam.0 as *const CREATESTRUCTW;
                if !cs.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DPICHANGED => {
                // M24b-fix item 5 timing gate: a PMv2 top-level is created on
                // the 96 context and only joins the monitor context when it
                // is first shown — the EDIT non-client bands computed during
                // build_controls therefore baked the 96-era pad. Re-fire the
                // NC calc for every EDIT child NOW: edit_center_proc
                // recomputes the horizontal pad and the font band from the
                // live GetDpiForWindow. (The child RECTS themselves are
                // already monitor-scaled: state.dpi came from the shown
                // popup, so no re-layout is needed — just the NC pass.)
                let mut after: Option<HWND> = None;
                loop {
                    let next = match FindWindowExW(Some(hwnd), after, w!("EDIT"), PCWSTR::null()) {
                        Ok(h) if !h.0.is_null() => h,
                        _ => break,
                    };
                    let _ = SetWindowPos(
                        next,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
                    );
                    after = Some(next);
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => {
                if let Some(state) = state_of(hwnd)
                    && let Some(brush) = state.brush
                {
                    let hdc = HDC(wparam.0 as *mut c_void);
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    FillRect(hdc, &rc, brush);
                    // M24f/P2: the nav column pads with the theme panel face
                    // and the nav/content split rides the 1px separator on
                    // the zone's right edge (both colours ONLY from the new
                    // optional theme keys — 零硬编码 RGB).
                    if let Some(panel) = state.panel_brush {
                        let nav = state.nav;
                        // M24g/Q1: the panel column runs to the WINDOW bottom
                        // (the status band starts at nav.right, so its own
                        // corner stays panel-coloured and the band keeps the
                        // window background — 三段清晰分界).
                        let column = RECT {
                            left: nav.left,
                            top: nav.top,
                            right: nav.right,
                            bottom: rc.bottom,
                        };
                        FillRect(hdc, &column, panel);
                        if let Some(sep) = state.sep_brush {
                            let line = RECT {
                                left: nav.right - 1,
                                top: nav.top,
                                right: nav.right,
                                bottom: rc.bottom,
                            };
                            FillRect(hdc, &line, sep);
                            // M24h/R1: the junction hline is RETIRED with its
                            // code — below nav.bottom the column is still the
                            // panel (reset row), so a横分界 reads meaningless.
                        }
                    }
                    return LRESULT(1);
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC => {
                // B1 (round-22): the DC travels in wparam; lparam is the
                // STATIC's HWND (the A1 CTLCOLORBTN pseudo-handle trap does
                // NOT apply to static/edit color replies).
                let hdc = HDC(wparam.0 as *mut c_void);
                let Some(state) = state_of(hwnd) else {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                };
                // C1 (round-23): the footer status line reads ONE STEP
                // dimmer than group titles / field labels — the theme's
                // EXISTING secondary_text key (the very colour the path
                // rows use in paint.rs; no new config or theme field).
                // The child handle arrives in lparam on this message.
                // M24b-fix: ERROR-class messages (status_error flag set by
                // status_err at the three rejection sites) ride the theme
                // red instead — 亮暗双刷, colour sourced ONLY through
                // Theme::error_text; the row layout stays untouched.
                let child = HWND(lparam.0 as *mut c_void);
                let text_fg = if !state.status.0.is_null() && child == state.status {
                    if state.status_error.get() {
                        crate::paint::colorref(state.theme.error_text)
                    } else {
                        crate::paint::colorref(state.theme.secondary_text)
                    }
                } else if matches!(
                    GetDlgCtrlID(child) as usize,
                    ID_EDIT_SHELL_EXE | ID_EDIT_SHELL_ARGS
                ) && !IsWindowEnabled(child).as_bool()
                {
                    // M24c/C4: a DISABLED edit answers WM_CTLCOLORSTATIC (not
                    // CTLCLOREDIT) — dim it through the theme's EXISTING
                    // secondary_text key (the status-row colour source; no
                    // new theme field).
                    crate::paint::colorref(state.theme.secondary_text)
                } else {
                    state.fg
                };
                let _ = SetTextColor(hdc, text_fg);
                let _ = SetBkColor(hdc, state.bg);
                if let Some(brush) = state.brush {
                    return LRESULT(brush.0 as isize);
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                // Dark/light edit face + caret-readable text (A3). NO
                // WM_CTLCOLORBTN arm exists on purpose (round-21 A1 root).
                // B1: same wparam-DC contract as WM_CTLCOLORSTATIC.
                let hdc = HDC(wparam.0 as *mut c_void);
                let Some(state) = state_of(hwnd) else {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                };
                let _ = SetTextColor(hdc, state.fg);
                let _ = SetBkColor(hdc, state.bg);
                if let Some(brush) = state.brush {
                    return LRESULT(brush.0 as isize);
                }
                LRESULT(0)
            }
            // M12/G4 contract, copied for this window (round-21 fix run):
            // menu rows tracked from here have OWNER = settings hwnd and ids
            // >= MENU_CMD_BASE. Without the measure/draw routing the shell
            // measured/garbage-boxed our owner-draw menu rows — the thread
            // died INSIDE TrackPopupMenu (fastfail), the exact crash this
            // gate now pins.
            WM_MEASUREITEM => crate::menu::handle_measureitem(lparam)
                .unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam)),
            WM_DRAWITEM => {
                // Round-21 debug truth: for a menu tracked from THIS window
                // the shell posts CtlID = 0 and puts the menu item id in
                // `itemID` (hwndItem is NOT NULL here). Control rows always
                // carry their child id in CtlID (10..51), so the pair
                // `CtlID == 0 && itemID >= MENU_CMD_BASE` is unambiguous.
                let di = &*(lparam.0 as *const DRAWITEMSTRUCT);
                let menu_row = di.CtlID == 0 && di.itemID as usize >= MENU_CMD_BASE;
                if menu_row
                    && let Some(state) = state_of(hwnd)
                    && let Some(res) =
                        crate::menu::handle_drawitem(lparam, &state.theme, state.dpi as i32)
                {
                    return res;
                }
                on_drawitem(hwnd, lparam)
            }
            WM_APP_PROBE_CHECKS => {
                let Some(state) = state_of(hwnd) else {
                    return LRESULT(-1);
                };
                let mut mask = 0isize;
                for (slot, on) in state.checks.iter().enumerate() {
                    if *on {
                        mask |= 1 << slot;
                    }
                }
                LRESULT(mask)
            }
            WM_APP_PROBE_LEVELS => {
                // M24c gated probe: byte k of the reply carries the live
                // level index (0..=3) of the k-th selector — width, top,
                // total, font (COMBO_IDS slots 5..8).
                let Some(state) = state_of(hwnd) else {
                    return LRESULT(-1);
                };
                let mut packed = 0isize;
                for (k, id) in [ID_COMBO_WIDTH, ID_COMBO_TOP, ID_COMBO_TOTAL, ID_COMBO_FONT]
                    .iter()
                    .enumerate()
                {
                    let slot = level_slot(*id).expect("level combo has a slot");
                    packed |= (state.combos[slot] as isize) << (8 * k);
                }
                LRESULT(packed)
            }
            WM_APP_PROBE_STATUS_ERR => {
                // M24b-fix: the live status-message CLASS (1 = ERROR red).
                let Some(state) = state_of(hwnd) else {
                    return LRESULT(-1);
                };
                LRESULT(state.status_error.get() as isize)
            }
            WM_COMMAND => {
                let id = wparam.0 & 0xFFFF;
                let code = (wparam.0 >> 16) & 0xFFFF;
                let Some(state) = state_of(hwnd) else {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                };
                // M24d/T1: the tab bar (mouse clicks arrive as BN_CLICKED from
                // the owner-draw buttons; the keyboard subclass posts the same
                // shape after moving focus). Page swap ONLY — no close, no
                // re-create, no resize.
                if let Some(ti) = TAB_IDS.iter().position(|&t| t == id) {
                    if code == BN_CLICKED as usize {
                        switch_tab(hwnd, state, ti);
                    }
                    return LRESULT(0);
                }
                if id == ID_BTN_RESET && code == BN_CLICKED as usize {
                    reset_defaults(hwnd, state);
                    return LRESULT(0);
                }
                if id == ID_BTN_BROWSE && code == BN_CLICKED as usize {
                    browse_editor(hwnd, state);
                    return LRESULT(0);
                }
                if id == ID_BTN_BROWSE_DIR && code == BN_CLICKED as usize {
                    browse_folder(hwnd, state, ID_EDIT_WDIR, "cmd", "working_dir");
                    return LRESULT(0);
                }
                // M25: the capture button's three channels — click enters,
                // the subclass forwards chords/focus-loss as custom codes on
                // the SAME WM_COMMAND line (hotkey_edit_proc precedent).
                if id == ID_BTN_HOTKEY_CAPTURE {
                    match code {
                        c if c == BN_CLICKED as usize => enter_capture(hwnd, state),
                        c if c == HOTKEY_CHORD_CODE => {
                            handle_capture_key(hwnd, state, lparam.0 as usize)
                        }
                        c if c == HOTKEY_LOSTFOCUS_CODE => cancel_capture(hwnd, state),
                        _ => {}
                    }
                    return LRESULT(0);
                }
                if id == ID_BTN_BROWSE_EXE && code == BN_CLICKED as usize {
                    browse_exe(hwnd, state);
                    return LRESULT(0);
                }
                // M24c/C1: the slider arm is gone — level selectors commit
                // one exact value per menu pick through the combo funnel.
                // M24b/S2: hotkey commit on LOSE-FOCUS or ENTER (two-state
                // bilingual status text; try-register BEFORE any disk write).
                if id == ID_EDIT_HOTKEY && (code == EN_KILLFOCUS || code == HOTKEY_ENTER_CODE) {
                    commit_hotkey(hwnd, state);
                    return LRESULT(0);
                }
                if let Some(slot) = check_slot(id) {
                    // M24d: a BN_CLICKED arriving for a control on an
                    // INACTIVE page is dropped (the user cannot hit what the
                    // tab bar hides; stray programmatic posts must never
                    // write — the gated hit-case pins this).
                    if code == BN_CLICKED as usize
                        && IsWindowVisible(find_child(hwnd, id)).as_bool()
                    {
                        let (section, key) = control_binding(id).expect("check binds");
                        let now = !state.checks[slot];
                        state.checks[slot] = now;
                        let btn = find_child(hwnd, id);
                        let _ = InvalidateRect(Some(btn), None, false);
                        apply_kv(
                            hwnd,
                            state,
                            section,
                            key,
                            if now { "true" } else { "false" },
                        );
                    }
                    return LRESULT(0);
                }
                if let Some(_slot) = combo_slot(id) {
                    // M24d: same hidden-page drop rule as the checks — an
                    // off-tab choice button must not even open its menu.
                    if code == BN_CLICKED as usize
                        && IsWindowVisible(find_child(hwnd, id)).as_bool()
                    {
                        open_choice_menu(hwnd, id);
                    }
                    return LRESULT(0);
                }
                if let Some((section, key)) = control_binding(id) {
                    if code == EN_KILLFOCUS {
                        match id {
                            ID_EDIT_EDITOR => {
                                let text = edit_text(hwnd, id);
                                // E1: pasted text goes through the control-char
                                // sanitizer (native paste keeps \r\n\t).
                                let text = sanitize_path_text(&text);
                                if !text.is_empty() {
                                    apply_kv(hwnd, state, section, key, &text);
                                }
                            }
                            ID_EDIT_SMAX | ID_EDIT_EMAX => {
                                let text = edit_text(hwnd, id);
                                match parse_results_max(&text) {
                                    Some(value) => {
                                        apply_kv(hwnd, state, section, key, &value.to_string())
                                    }
                                    None => reject_number(state, hwnd),
                                }
                            }
                            ID_EDIT_DEBOUNCE => {
                                let text = edit_text(hwnd, id);
                                match parse_number(&text, 600_000) {
                                    Some(value) => {
                                        apply_kv(hwnd, state, section, key, &value.to_string())
                                    }
                                    None => reject_number(state, hwnd),
                                }
                            }
                            // M24b: command-zone text fields. working_dir
                            // accepts empty (=%USERPROFILE% semantics);
                            // arguments accepts empty (bare pass-through);
                            // executable keeps 「选错不兜底」— a MISSING
                            // absolute path still lands, with the verbatim
                            // warning on the status line (never silent).
                            ID_EDIT_WDIR => {
                                let text = edit_text(hwnd, id);
                                apply_kv(hwnd, state, section, key, &sanitize_path_text(&text));
                            }
                            // M24c/C4: the preset lock is FINAL — a commit
                            // arriving from a locked (disabled) shell edit is
                            // dropped here, nothing reaches the disk.
                            ID_EDIT_SHELL_ARGS if shell_edit_enabled(hwnd, id) => {
                                let text = edit_text(hwnd, id);
                                apply_kv(hwnd, state, section, key, &sanitize_path_text(&text));
                            }
                            ID_EDIT_SHELL_EXE if shell_edit_enabled(hwnd, id) => {
                                let text = edit_text(hwnd, id);
                                let text = sanitize_path_text(&text);
                                if text.is_empty() {
                                    // empty = not runnable: snap back, the
                                    // parse layer would only WARN-rewrite it
                                    // behind the user's eyes.
                                    if let Some(view) = crate::window::settings_view(state.main) {
                                        set_edit_text(
                                            hwnd,
                                            ID_EDIT_SHELL_EXE,
                                            &view.config.cmd.executable,
                                        );
                                        status_err(state, &view.labels.invalid_number);
                                    }
                                } else {
                                    apply_kv(hwnd, state, section, key, &text);
                                    if let Some(view) = crate::window::settings_view(state.main) {
                                        let looks_missing = std::path::Path::new(&text)
                                            .is_absolute()
                                            && !std::path::Path::new(&text).exists();
                                        if looks_missing {
                                            status_err(state, &view.labels.exe_missing_warn);
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_APP_PROBE_TAB => {
                // M24d gated probe: the LIVE active tab index (0..=3).
                let Some(state) = state_of(hwnd) else {
                    return LRESULT(-1);
                };
                LRESULT(state.tab as isize)
            }
            WM_KEYDOWN => {
                // M24d: Ctrl+Tab also works while the FRAME itself owns the
                // focus (a freshly opened window — no child has been clicked
                // yet); key events from a focused child never reach here.
                if wparam.0 as u32 == VK_TAB.0 as u32
                    && GetKeyState(VK_CONTROL.0 as i32) < 0
                    && let Some(state) = state_of(hwnd)
                {
                    let next = (state.tab + 1) % TAB_IDS.len();
                    switch_tab(hwnd, state, next);
                    return LRESULT(0);
                }
                // M24e/L6: ESC with the frame focused = × (DestroyWindow).
                if wparam.0 as u32 == VK_ESCAPE.0 as u32 {
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                if let Some(state) = state_of(hwnd) {
                    // M25: the window dies mid-capture — the paused chord is
                    // restored FIRST (异常路径也恢复: no dead global hotkey
                    // may outlive the settings window).
                    state.hotkey_capturing = false;
                    if let Some(prev) = state.hotkey_paused.take() {
                        crate::window::settings_hotkey_restore(state.main, &prev);
                    }
                    if let Some(brush) = state.brush.take() {
                        let _ = DeleteObject(brush.into());
                    }
                    // M24f/P2: the nav brushes share the window brush lifecycle.
                    for b in [&mut state.panel_brush, &mut state.sep_brush] {
                        if let Some(old) = b.take() {
                            let _ = DeleteObject(old.into());
                        }
                    }
                }
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if !ptr.is_null() {
                    drop(Box::from_raw(ptr));
                    let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
                if live_raw() == hwnd.0 as isize {
                    LIVE.store(0, Ordering::Relaxed);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// The owner-draw "combo" popup: same menu pipeline as the row/tray menus
/// (theme-consistent, DPI-scaled, keyboard-navigable). Returns nothing —
/// the picked row drives apply_kv.
unsafe fn open_choice_menu(hwnd: HWND, id: usize) {
    unsafe {
        let Some(state) = state_of(hwnd) else {
            return;
        };
        let Some(view) = crate::window::settings_view(state.main) else {
            return;
        };
        let opts = combo_options(id, &view.labels);
        if opts.is_empty() {
            return;
        }
        let btn = find_child(hwnd, id);
        if btn.0.is_null() {
            return;
        }
        let mut rc = RECT::default();
        let _ = GetWindowRect(btn, &mut rc);
        let entries: Vec<crate::menu::MenuEntry> = opts
            .iter()
            .enumerate()
            .map(|(i, text)| crate::menu::MenuEntry::plain(MENU_CMD_BASE + i, *text, true))
            .collect();
        let font = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);
        let picked = crate::menu::track_menu(
            hwnd,
            rc.left,
            rc.bottom,
            entries,
            font,
            state.dpi as i32,
            true,
            false,
            &crate::menu::MENU_COMFORT,
        );
        if picked < MENU_CMD_BASE {
            return; // cancelled
        }
        let index = picked - MENU_CMD_BASE;
        // M24b: the shell preset writes a PAIR (or nothing for Custom) —
        // it never rides the single-key funnel.
        if id == ID_COMBO_PRESET {
            if let Some(slot) = combo_slot(id) {
                state.combos[slot] = index as i32;
            }
            apply_preset(hwnd, state, index);
            return;
        }
        let Some((section, key)) = control_binding(id) else {
            return;
        };
        let Some(value) = combo_value(id, index) else {
            return;
        };
        if let Some(slot) = combo_slot(id) {
            state.combos[slot] = index as i32;
        }
        apply_kv(hwnd, state, section, key, value);
    }
}

unsafe fn reset_defaults(hwnd: HWND, state: &SettingsState) {
    unsafe {
        let Some(view) = crate::window::settings_view(state.main) else {
            return;
        };
        let confirmed = crate::dialog::confirm(
            Some(hwnd),
            &view.labels.reset_title,
            &view.labels.reset_confirm,
            &view.confirm_label,
            &view.cancel_label,
        );
        if !confirmed {
            return;
        }
        match crate::window::settings_reset(state.main) {
            Ok(()) => status_line(state, None),
            Err(err) => status_line(state, Some(&err)),
        }
    }
}

unsafe fn browse_editor(hwnd: HWND, state: &SettingsState) {
    unsafe {
        let mut buffer = [0u16; 2048];
        let current = edit_text(hwnd, ID_EDIT_EDITOR);
        let seed: Vec<u16> = current
            .encode_utf16()
            .chain(std::iter::once(0))
            .take(buffer.len() - 1)
            .collect();
        buffer[..seed.len()].copy_from_slice(&seed);
        let Some(browse_view) = crate::window::settings_view(state.main) else {
            return;
        };
        let title_w = wide(&browse_view.labels.pick_editor);
        // Filter pair names are locale texts; the patterns stay technical.
        let filter_raw = format!(
            "{}\u{0}*.exe;*.cmd;*.bat\u{0}{}\u{0}*\u{0}\u{0}",
            browse_view.labels.filter_apps, browse_view.labels.filter_all
        );
        let filter: Vec<u16> = filter_raw.encode_utf16().collect();
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: hwnd,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: windows::core::PWSTR(buffer.as_mut_ptr()),
            nMaxFile: buffer.len() as u32,
            lpstrTitle: PCWSTR(title_w.as_ptr()),
            Flags: OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_EXPLORER,
            ..Default::default()
        };
        let picked: BOOL = GetOpenFileNameW(&mut ofn);
        if !picked.as_bool() {
            return; // user cancel: silent by design, nothing written
        }
        // The returned pointer may be the caller buffer or a dialog-owned one;
        // read up to the first NUL (bounded) either way.
        let mut chars: Vec<u16> = Vec::with_capacity(256);
        let mut p = ofn.lpstrFile.0;
        for _ in 0..2047 {
            if *p == 0 {
                break;
            }
            chars.push(*p);
            p = p.add(1);
        }
        let chosen = String::from_utf16_lossy(&chars);
        if PathBuf::from(&chosen).is_file() {
            set_text(hwnd, ID_EDIT_EDITOR, &chosen);
            apply_kv(hwnd, state, "general", "editor_path", &chosen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m24a_settings_labels_surface_is_fully_keyed() {
        // i18n audit (M24a #5): every settings string must resolve through a
        // locale key in BOTH languages. A missing key falls back to `en`,
        // then to the KEY TEXT - so "value != key" pins existence (and the
        // locale parity test pins zh/en key-set equality on top).
        for lang in ["zh-CN", "en"] {
            let i18n = I18n::new(lang, "en");
            let labels = SettingsUiLabels::from_i18n(&i18n);
            let checks: Vec<(&str, &String)> = vec![
                ("settings.title", &labels.title),
                ("settings.group_general", &labels.group_general),
                ("settings.group_search", &labels.group_search),
                // M24g/Q4: settings.group_everything retired; the shared box
                // caption settings.enable took its slot (surface stays 69).
                ("settings.enable", &labels.enable),
                ("settings.language", &labels.language),
                ("settings.lang_system", &labels.lang_system),
                ("settings.lang_zh", &labels.lang_zh),
                ("settings.lang_en", &labels.lang_en),
                ("settings.theme", &labels.theme),
                ("settings.theme_light", &labels.theme_light),
                ("settings.theme_dark", &labels.theme_dark),
                ("settings.autostart", &labels.autostart),
                ("settings.show_on_startup", &labels.show_on_startup),
                ("settings.hide_on_focus_loss", &labels.hide_on_focus_loss),
                (
                    "settings.ignore_hotkey_fullscreen",
                    &labels.ignore_hotkey_fullscreen,
                ),
                ("settings.editor_path", &labels.editor_path),
                ("settings.browse", &labels.browse),
                ("settings.pinyin", &labels.pinyin),
                ("settings.search_mode", &labels.search_mode),
                ("settings.mode_in", &labels.mode_in),
                ("settings.mode_regex", &labels.mode_regex),
                ("settings.search_max", &labels.search_max),
                ("settings.debounce_ms", &labels.debounce_ms),
                ("settings.everything_enabled", &labels.everything_enabled),
                ("settings.everything_max", &labels.everything_max),
                ("settings.last_query", &labels.last_query),
                ("settings.lq_select_all", &labels.lq_select_all),
                ("settings.lq_keep", &labels.lq_keep),
                ("settings.lq_clear", &labels.lq_clear),
                ("settings.reset", &labels.reset),
                ("settings.reset_title", &labels.reset_title),
                ("settings.reset_confirm", &labels.reset_confirm),
                ("settings.saved", &labels.saved),
                ("settings.write_failed", &labels.write_failed),
                ("settings.invalid_number", &labels.invalid_number),
                ("settings.pick_editor", &labels.pick_editor),
                ("settings.filter_apps", &labels.filter_apps),
                ("settings.filter_all", &labels.filter_all),
                ("tray.settings", &labels.tray_entry),
                ("edit.settings", &labels.edit_entry),
                // --- M24b zones (24 keys; dpi_note retired by M24b-fix) ---
                ("settings.group_cmd", &labels.group_cmd),
                ("settings.group_hotkey", &labels.group_hotkey),
                ("settings.group_appearance", &labels.group_appearance),
                ("settings.show_console", &labels.show_console),
                ("settings.allow_multiline", &labels.allow_multiline),
                ("settings.pause_on_exit", &labels.pause_on_exit),
                ("settings.working_dir", &labels.working_dir),
                ("settings.shell_exe", &labels.shell_exe),
                ("settings.shell_arguments", &labels.shell_arguments),
                ("settings.shell_preset", &labels.shell_preset),
                ("settings.preset_cmd", &labels.preset_cmd),
                ("settings.preset_powershell", &labels.preset_powershell),
                ("settings.preset_custom", &labels.preset_custom),
                ("settings.exe_missing_warn", &labels.exe_missing_warn),
                ("settings.hotkey_binding", &labels.hotkey_binding),
                ("settings.hotkey_invalid", &labels.hotkey_invalid),
                ("settings.hotkey_conflict", &labels.hotkey_conflict),
                ("settings.hotkey_capture", &labels.hotkey_capture),
                ("settings.hotkey_capturing", &labels.hotkey_capturing),
                ("settings.width_ratio", &labels.width_ratio),
                ("settings.top_ratio", &labels.top_ratio),
                ("settings.height_ratio", &labels.height_ratio),
                ("settings.font_scroll_labels", &labels.font_scroll_labels),
                ("settings.scrollbar", &labels.scrollbar),
                // --- M24c: font-knob levels + the two settings hints
                // (box_row_labels/show_icons retired with their controls) ---
                ("settings.font_small", &labels.font_small),
                ("settings.font_medium", &labels.font_medium),
                ("settings.font_large", &labels.font_large),
                ("settings.font_xl", &labels.font_xl),
                ("settings.level_note", &labels.level_note),
                ("settings.retired_note", &labels.retired_note),
                // M24c-fix/F2: the visible clamp announcement.
                ("settings.clamp_note", &labels.clamp_note),
            ];
            assert_eq!(checks.len(), 71, "settings label surface grew");
            for (key, value) in checks {
                assert_ne!(value, &key.to_string(), "{key} unresolved for {lang}");
                assert_eq!(value, &i18n.t(key), "{key} not via i18n for {lang}");
            }
        }
        // Source gate: the label builder must resolve ALL fields through
        // the i18n lookup - a hardcoded literal would change this count.
        // M24c: 65 - 2 (box_row_labels, show_icons) + 6 (four font levels,
        // level_note, retired_note) = 69; M24c-fix +1 (clamp_note) = 70;
        // M24f/P4 -1 (group_history retired with the row migration) = 69;
        // M24g/Q4 -1 +1 (group_everything → enable) = 69; M25 +2
        // (hotkey_capture / hotkey_capturing) = 71.
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert_eq!(
            prod.matches("i18n.t(\"").count(),
            71,
            "from_i18n must hold exactly 71 keyed lookups"
        );
    }

    #[test]
    fn m24afix3_status_line_dimmed_via_secondary_text() {
        // C1 (round-23) headless leg: the INFO-class status colour IS the
        // theme's EXISTING secondary_text key (the paint.rs path-row colour),
        // it differs from the label colour, and it sits CLOSER to the
        // background in BOTH built-in themes (light: 变浅, dark: 压暗) —
        // no new config key. (M24b-fix item 1 added the ERROR-class red as
        // an OPTIONAL theme key only; the 10-key THEME_KEYS contract and
        // this secondary_text route for info messages are unchanged.)
        use zr_core::theme::Color;
        let luma = |c: Color| c.r() as i32 + c.g() as i32 + c.b() as i32;
        let dist = |a: Color, b: Color| (luma(a) - luma(b)).abs();
        for theme in [Theme::light(), Theme::dark()] {
            assert_ne!(
                theme.secondary_text, theme.normal_text,
                "secondary_text must be distinct from normal_text"
            );
            assert!(
                dist(theme.secondary_text, theme.background)
                    < dist(theme.normal_text, theme.background),
                "secondary_text must read WEAKER against the background than normal_text"
            );
        }
        // Source gates: the WM_CTLCOLORSTATIC arm branches on the status
        // child handle (lparam) and routes ONLY theme.secondary_text to it.
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert!(
            prod.contains("child == state.status"),
            "C1 gate: CTLCOLORSTATIC must branch on the status child"
        );
        assert!(
            prod.contains("crate::paint::colorref(state.theme.secondary_text)"),
            "C1 gate: the dim colour must come from the existing secondary_text key"
        );
        // B1 contract survives the edit: BOTH CTLCOLOR arms still read the
        // display DC from wparam.
        assert_eq!(
            prod.matches("let hdc = HDC(wparam.0 as *mut c_void)")
                .count(),
            3,
            "both CTLCOLOR arms + the M24f erase arm read the DC from wparam"
        );
    }

    #[test]
    fn m24bfix_status_red_pad_and_folder_gates() {
        // M24b-fix (round-26 red points) source gates, one per item.
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        // Item 1: the ERROR-class red rides ONLY the theme accessor, in
        // exactly one paint route; the flag has one setter per class and
        // the probe is the single read-back arm.
        assert_eq!(
            prod.matches("crate::paint::colorref(state.theme.error_text)")
                .count(),
            1,
            "取色进闸门: error_text may only be consumed in WM_CTLCOLORSTATIC"
        );
        assert_eq!(
            prod.matches("state.status_error.get()").count(),
            2,
            "flag reads: CTLCOLOR branch + WM_APP_PROBE_STATUS_ERR only"
        );
        assert_eq!(prod.matches("status_error.set(true)").count(), 1);
        assert_eq!(prod.matches("status_error.set(false)").count(), 2);
        assert_eq!(
            prod.matches("status_err(state,").count(),
            8,
            "the red sites are exactly eight: number, hotkey x2, exe empty,
             exe missing + M24c-fix2 G2 (off-level note, clamp note)
             + M25 (capture 当场红拒)"
        );
        assert_eq!(
            prod.matches("WM_APP_PROBE_STATUS_ERR =>").count(),
            1,
            "one gated status probe arm"
        );
        // Item 5: horizontal edit padding shares the menu pad source (E2),
        // and the PMv2 first-show context re-fires the NC band (WM_DPICHANGED
        // arm re-frames every EDIT child).
        assert_eq!(
            prod.matches("crate::menu::pad_left(dpi)").count(),
            1,
            "single-source pad in edit_center_proc (state.dpi, not the 96-era window context)"
        );
        assert!(prod.contains(".and_then(|p| state_of(p))"));
        assert!(prod.contains("None => GetDpiForWindow(hwnd),"));
        assert_eq!(prod.matches("WM_DPICHANGED =>").count(), 1);
        assert!(prod.contains("FindWindowExW(Some(hwnd), after, w!(\"EDIT\"), PCWSTR::null())"));
        // Item 3: folders ride the SHELL folder dialog; the legacy 0x40 flag
        // is dead; the two FILE picks (editor, shell exe) keep
        // GetOpenFileNameW.
        assert_eq!(prod.matches("SHBrowseForFolderW(&bi)").count(), 1);
        assert!(prod.contains("ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX"));
        assert_eq!(prod.matches("SHGetPathFromIDListW(").count(), 1);
        assert!(prod.contains("CoTaskMemFree(Some(pidl"));
        assert!(
            !prod.contains("OFN_PICKFOLDERS"),
            "the legacy 0x40 folder flag must not come back"
        );
        assert_eq!(
            prod.matches("GetOpenFileNameW(").count(),
            2,
            "editor_path + shell exe keep file-picker semantics"
        );
        // Item 4: the dpi_note key/label/control is fully retired (the
        // comment inside this test module is not the product surface).
        assert!(!prod.contains("dpi_note"), "no orphan dpi_note on the face");
        // Item 2: the shortened texts must NOT reintroduce the removed
        // teaching clauses on the product surface.
        assert!(!prod.contains("F24）") && !prod.contains("已按原样保存"));
    }

    #[test]
    fn m24a_control_matrix_binds_every_stateful_control_once() {
        let ids = [
            ID_COMBO_LANG,
            ID_COMBO_THEME,
            ID_CHK_AUTOSTART,
            ID_CHK_SHOW_START,
            ID_CHK_HIDE_FOCUS,
            ID_CHK_IGNORE_FULL,
            ID_EDIT_EDITOR,
            ID_CHK_PINYIN,
            ID_COMBO_MODE,
            ID_EDIT_SMAX,
            ID_EDIT_DEBOUNCE,
            ID_CHK_EVERY,
            ID_EDIT_EMAX,
            ID_COMBO_LQ,
            // M24b checks/edits + M24c/C1+C2 level selectors (the sliders and
            // the box/row/font EDITS left the table with their controls).
            ID_COMBO_WIDTH,
            ID_COMBO_TOP,
            ID_COMBO_TOTAL,
            ID_COMBO_FONT,
            ID_CHK_SCROLLBAR,
            ID_CHK_SHOW_CONSOLE,
            ID_CHK_ALLOW_MULTI,
            ID_CHK_PAUSE_EXIT,
            ID_EDIT_WDIR,
            ID_EDIT_SHELL_EXE,
            ID_EDIT_SHELL_ARGS,
        ];
        assert_eq!(ids.len(), 25);
        let mut pairs = std::collections::BTreeSet::new();
        for id in ids {
            let (section, key) = control_binding(id).expect("control must bind a config key");
            assert!(
                pairs.insert((section, key)),
                "two controls write [{section}] {key}"
            );
        }
        // Non-writing controls must NOT bind (M24b: the hotkey edit rides
        // the TRY-FIRST funnel, the preset combo writes a PAIR — both are
        // deliberately absent from the single-key table).
        for id in [
            ID_STATUS,
            ID_BTN_RESET,
            ID_BTN_BROWSE,
            ID_TAB_GENERAL,
            ID_TAB_APPEARANCE,
            ID_TAB_CMD,
            ID_TAB_SEARCH,
            ID_EDIT_HOTKEY,
            ID_COMBO_PRESET,
            ID_BTN_BROWSE_DIR,
            ID_BTN_BROWSE_EXE,
        ] {
            assert_eq!(control_binding(id), None, "id {id} must not bind");
        }
        // Choice matrices (values must match the config default strings).
        assert_eq!(combo_value(ID_COMBO_LANG, 0), Some("system"));
        assert_eq!(combo_value(ID_COMBO_LANG, 1), Some("zh-CN"));
        assert_eq!(combo_value(ID_COMBO_LANG, 2), Some("en"));
        assert_eq!(combo_value(ID_COMBO_LANG, 3), None);
        assert_eq!(combo_value(ID_COMBO_THEME, 0), Some("light"));
        assert_eq!(combo_value(ID_COMBO_THEME, 1), Some("dark"));
        assert_eq!(combo_value(ID_COMBO_THEME, 2), None);
        assert_eq!(combo_value(ID_COMBO_MODE, 0), Some("in"));
        assert_eq!(combo_value(ID_COMBO_MODE, 1), Some("regex"));
        assert_eq!(combo_value(ID_COMBO_LQ, 0), Some("select_all"));
        assert_eq!(combo_value(ID_COMBO_LQ, 1), Some("keep"));
        assert_eq!(combo_value(ID_COMBO_LQ, 2), Some("clear"));
        assert_eq!(combo_value(ID_COMBO_LQ, 3), None);
        assert_eq!(combo_value(ID_CHK_PINYIN, 0), None);
        // M24c: the level sets are the ENTIRE write domain of the four
        // selectors (disk strings match the config defaults at level 1).
        assert_eq!(combo_value(ID_COMBO_WIDTH, 0), Some("0.25"));
        assert_eq!(combo_value(ID_COMBO_WIDTH, 3), Some("1.00"));
        assert_eq!(combo_value(ID_COMBO_WIDTH, 4), None);
        assert_eq!(combo_value(ID_COMBO_TOP, 0), Some("0.15"));
        assert_eq!(combo_value(ID_COMBO_TOP, 2), Some("0.35"));
        // M24c-fix/F1: the top selector is THREE levels — 0.45 is gone.
        assert_eq!(combo_value(ID_COMBO_TOP, 3), None);
        assert_eq!(TOP_LEVELS.as_slice(), &[0.15, 0.25, 0.35][..]);
        assert_eq!(TOP_VALUES.as_slice(), &["0.15", "0.25", "0.35"][..]);
        assert_eq!(TOP_OPTIONS.as_slice(), &["15%", "25%", "35%"][..]);
        assert_eq!(combo_value(ID_COMBO_TOTAL, 0), Some("0.30"));
        assert_eq!(combo_value(ID_COMBO_TOTAL, 3), Some("0.60"));
        assert_eq!(combo_value(ID_COMBO_FONT, 0), Some("14"));
        assert_eq!(combo_value(ID_COMBO_FONT, 1), Some("18"));
        assert_eq!(combo_value(ID_COMBO_FONT, 2), Some("22"));
        assert_eq!(combo_value(ID_COMBO_FONT, 3), Some("28"));
        assert_eq!(combo_value(ID_COMBO_FONT, 4), None);
        // Owner-draw slot maps cover exactly the same control sets.
        // M24c: checks 11 -> 10 (show_icons), combos 5 -> 9 (four levels),
        // the slider map is gone.
        assert_eq!(CHECK_IDS.len(), 10);
        assert_eq!(COMBO_IDS.len(), 9);
        for id in [ID_COMBO_WIDTH, ID_COMBO_TOP, ID_COMBO_TOTAL, ID_COMBO_FONT] {
            assert!(combo_slot(id).is_some());
            assert_eq!(level_slot(id), combo_slot(id), "probe slot = array slot");
        }
        for id in CHECK_IDS {
            assert!(check_slot(id).is_some());
            assert!(combo_slot(id).is_none());
        }
        for id in COMBO_IDS {
            assert!(combo_slot(id).is_some());
            assert!(check_slot(id).is_none());
            assert_eq!(
                combo_options(id, &SettingsUiLabels::from_i18n(&I18n::new("en", ""))).len(),
                match id {
                    ID_COMBO_THEME | ID_COMBO_MODE => 2,
                    // M24c-fix/F1: top is a THREE-level selector now.
                    ID_COMBO_TOP => 3,
                    ID_COMBO_WIDTH | ID_COMBO_TOTAL | ID_COMBO_FONT => 4,
                    _ => 3,
                }
            );
        }
    }

    /// M24e: fixed stand-in metrics for the headless layout gates (the real
    /// ones come from `measure_layout_metrics` at create(); the ledger must
    /// honour WHATEVER it is handed — that is the metric-single-source deal).
    fn test_metrics(dpi: u32) -> LayoutMetrics {
        let s = |v: i32| scale96(v, dpi);
        LayoutMetrics {
            label_w: s(140),
            tab_w: s(96),
            status_h: s(40),
            capture_w: s(120),
        }
    }

    #[test]
    fn m24a_layout_contains_everything_three_scales() {
        // A2 root gate (fully headless): at 96/125/150% EVERY item — the
        // first row AND the footer (恢复默认 + status) — must sit inside the
        // client box the layout itself declares, margins ≥ 8 logical px,
        // and each group title must share the y of its first control.
        for dpi in [96u32, 125, 150] {
            let metrics = test_metrics(dpi);
            let layout = compute_layout(dpi, &metrics);
            let s = |v: i32| scale96(v, dpi);
            assert!(!layout.items.is_empty());
            let client_w = layout.client_w;
            for item in &layout.items {
                assert!(item.x >= s(8), "dpi {dpi} id {} x {}", item.id, item.x);
                assert!(item.y >= s(8), "dpi {dpi} id {} y {}", item.id, item.y);
                assert!(
                    item.x + item.w <= client_w,
                    "dpi {dpi} id {} overflows width: {} + {} > {}",
                    item.id,
                    item.x,
                    item.w,
                    client_w
                );
                assert!(
                    item.y + item.h <= layout.client_h,
                    "dpi {dpi} id {} overflows height: {} + {} > {}",
                    item.id,
                    item.y,
                    item.h,
                    layout.client_h
                );
            }
            // B1 (round-22): ONE row box height for every kind — the label
            // centerline cannot drift from the control centerline because
            // they are the same rect height at the same y. Row-partner check
            // explicit: every static must have its first same-y control
            // partner with |center diff| <= 1 logical-scaled px.
            let row_box = s(L_CTRL_H);
            for item in &layout.items {
                if item.kind == LayoutKind::Status {
                    continue; // M24e/L2: the wrapped status owns its 2-line band
                }
                assert_eq!(
                    item.h, row_box,
                    "dpi {dpi} id {} shares the row box",
                    item.id
                );
            }
            for st in layout
                .items
                .iter()
                .filter(|i| matches!(i.kind, LayoutKind::Title | LayoutKind::Label))
            {
                let partner = layout
                    .items
                    .iter()
                    .find(|c| {
                        c.y == st.y
                            && !matches!(
                                c.kind,
                                LayoutKind::Title | LayoutKind::Label | LayoutKind::Status
                            )
                    })
                    .expect("every label row has a control partner");
                let diff = ((st.y + st.h / 2) - (partner.y + partner.h / 2)).abs();
                assert!(diff <= 1, "dpi {dpi}: label {} center off by {diff}", st.id);
            }
            // history title shares its row with the last_query button (grid
            // expectation); reset/status geometry pinned in the M24e block.
            let y_of = |id: usize| -> i32 {
                layout
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .unwrap_or_else(|| panic!("id {id} placed"))
                    .y
            };
            assert_eq!(y_of(ID_GRP_EVERYTHING), y_of(ID_CHK_EVERY));
            assert_eq!(y_of(ID_GRP_HISTORY), y_of(ID_COMBO_LQ));
            // M24d/T1: the 语言 row carries its own label (the 常规 group
            // title retired with the tab bar); the width row keeps 宽度 (F3).
            assert_eq!(y_of(ID_LBL_LANG), y_of(ID_COMBO_LANG));
            assert_eq!(y_of(ID_LBL_WIDTH), y_of(ID_COMBO_WIDTH));
            // M24e/L1: the tab stack is a VERTICAL column — shared x, uniform
            // width = the metrics tab_w, consecutive boxes 2 logical px apart.
            let x_of = |id: usize| -> i32 {
                layout
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .unwrap_or_else(|| panic!("id {id} placed"))
                    .x
            };
            let tab_x = x_of(ID_TAB_GENERAL);
            let tab_y = y_of(ID_TAB_GENERAL);
            for (i, id) in TAB_IDS.iter().enumerate() {
                let item = layout
                    .items
                    .iter()
                    .find(|it| it.id == *id)
                    .expect("tab placed");
                assert_eq!(item.x, tab_x, "tab {id} shares the column x");
                assert_eq!(
                    item.y,
                    tab_y + (i as i32) * (row_box + s(L_TAB_STEP)),
                    "tab {id} stacks"
                );
                assert_eq!(
                    item.w, metrics.tab_w,
                    "tab {id} width = measured single source"
                );
            }
            // M24f/P1: 恢复默认 rides the NAV COLUMN under tab 4 (同列同宽);
            // the status row is the BOTTOM full-width TWO-LINE band.
            let reset = layout
                .items
                .iter()
                .find(|i| i.id == ID_BTN_RESET)
                .expect("reset");
            assert_eq!(reset.x, tab_x, "reset shares the nav column x");
            assert_eq!(reset.w, metrics.tab_w, "reset 同列同宽");
            // M24h/R1: reset pins to the nav column BOTTOM (同排状态带，
            // 同列同宽同左缘 above it).
            assert_eq!(
                reset.y, layout.nav_bottom,
                "M24j: reset tops on the shared anchor row"
            );
            let status = layout
                .items
                .iter()
                .find(|i| i.id == ID_STATUS)
                .expect("status");
            // M24g/Q1: the status band starts RIGHT of the nav column (its
            // corner cell belongs to the panel — 三段清晰分界).
            assert_eq!(status.x, layout.nav_right, "status content-side left");
            assert_eq!(
                status.x + status.w,
                client_w - s(L_MARGIN),
                "status spans full width (right)"
            );
            assert_eq!(
                status.h, row_box,
                "M24j: the row reserves ONE line at the anchored top line"
            );
            assert!(metrics.status_h >= 2 * s(12), "status band fits two lines");
            // M24f/P2: the NAV paint zone spans x 0..nav_right (mid-gutter)
            // and stops at the status row (single geometry source).
            assert_eq!(
                layout.nav_right,
                s(L_MARGIN) + metrics.tab_w + s(L_PAGE_GAP) / 2,
                "nav strip ends mid-gutter"
            );
            assert!(
                layout.nav_right > tab_x + metrics.tab_w,
                "separator clears the column"
            );
            // M24j: nav_bottom = the shared ANCHOR row — status top, reset
            // top and nav_bottom are ONE layout line; the band grows DOWN
            // into the bottom padding (never clipped).
            assert_eq!(
                layout.nav_bottom,
                layout.client_h - s(L_MARGIN) - metrics.status_h.max(row_box),
                "anchor row keeps the L_GAP chain"
            );
            assert_eq!(layout.nav_bottom, status.y, "M24j: anchor row = status top");
            assert_eq!(
                reset.y, status.y,
                "M24j: reset shares the anchored top line"
            );
            // M24f/P1: the released top band — pages start AT the window margin.
            let pages_top = tab_y;
            let tab_right = tab_x + metrics.tab_w;
            for item in layout.items.iter().filter(|i| control_page(i.id).is_some()) {
                assert!(
                    item.x >= tab_right,
                    "id {} right of the tab column",
                    item.id
                );
                assert!(item.y >= pages_top, "id {} below the nav top", item.id);
                assert!(
                    item.y + item.h <= y_of(ID_STATUS),
                    "id {} must end above the status band",
                    item.id
                );
            }
            let top0 = y_of(ID_COMBO_LANG);
            assert_eq!(top0, pages_top, "pages start level with tab 1");
            // M24f/P4: the search page's ROW 1 is the pinyin pair now.
            for id in [ID_COMBO_WIDTH, ID_COMBO_PRESET, ID_CHK_PINYIN] {
                assert_eq!(y_of(id), top0, "page {id} starts at the shared top");
            }
            // M24f/P4 → M24g/Q4: EVERY check row is 同模 — label column
            // carries the meaning, the box rides the FIELD column (x = the
            // combo column x) instead of the old label-less indent.
            for chk in CHECK_IDS {
                assert_eq!(
                    x_of(chk),
                    x_of(ID_COMBO_LANG),
                    "check {chk} rides the field column (Q4 同模)"
                );
                assert!(
                    x_of(chk) > tab_right,
                    "check {chk} stays in the content column"
                );
            }
            // M24d/T1 pinned row orders (the user's asks): command page
            // preset ABOVE the working-dir row; appearance width → top →
            // total → font → scrollbar.
            assert!(y_of(ID_COMBO_PRESET) < y_of(ID_EDIT_WDIR));
            assert!(
                y_of(ID_LBL_WIDTH) < y_of(ID_LBL_TOP)
                    && y_of(ID_LBL_TOP) < y_of(ID_LBL_TOTAL)
                    && y_of(ID_LBL_TOTAL) < y_of(ID_LBL_FONT)
                    && y_of(ID_LBL_FONT) < y_of(ID_CHK_SCROLLBAR)
            );
            // ids unique across the ledger
            let mut seen = std::collections::BTreeSet::new();
            for item in &layout.items {
                assert!(seen.insert(item.id), "duplicate id {}", item.id);
            }
            // outer size covers the client (AdjustWindowRect can only add)
            assert!(layout.width >= client_w);
            assert!(layout.height > layout.client_h);
        }
    }

    #[test]
    fn m24a_number_validation_never_forwards_junk() {
        assert_eq!(parse_number("0", 600_000), Some(0));
        assert_eq!(parse_number(" 50 ", 600_000), Some(50));
        assert_eq!(parse_number("-1", 600_000), None);
        assert_eq!(parse_number("1.5", 600_000), None);
        assert_eq!(parse_number("abc", 600_000), None);
        assert_eq!(parse_number("", 600_000), None);
        assert_eq!(parse_number("600001", 600_000), None);
        assert_eq!(parse_number("99999999999999999999999", 600_000), None);
        // max_results floors at 1, debounce floors at 0.
        assert_eq!(parse_results_max("0"), None);
        assert_eq!(parse_results_max("1"), Some(1));
        assert_eq!(parse_results_max("50"), Some(50));
        assert_eq!(parse_results_max("1000001"), None);
        assert_eq!(parse_results_max("-5"), None);
    }

    #[test]
    fn m24a_single_instance_state_starts_closed_and_close_is_idempotent() {
        // Windowless: no live settings window exists in unit context; the
        // SINGLE-INSTANCE contract itself is source-gated (both entrances
        // funnel through open_or_focus) by the window.rs M24a wiring gate.
        assert!(!is_open());
        close_live();
        assert!(!is_open());
        close_live();
        assert_eq!(SETTINGS_CLASS_NAME, "ZeroLaunchSettings");
        // Round-25 1407 root-cause pins: BOTH class registrations must read
        // their name from a BOUND local (a `wide(...)` temporary inside the
        // struct literal dangles at the `let` => intermittent
        // ERROR_CANNOT_FIND_WND_CLASS at CreateWindowExW).
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert!(
            prod.contains("let cls_wide = wide(SETTINGS_CLASS_NAME);")
                && prod.contains("lpszClassName: PCWSTR(cls_wide.as_ptr()),"),
            "settings class name must be a bound local"
        );
        // M24c/C1: the slider class left with its controls — one register
        // site only, and the dangling-name ban stays.
        assert!(
            !prod.contains("SLIDER_CLASS_NAME") && !prod.contains("ZeroLaunchSlider"),
            "no slider-class residue may return"
        );
        assert_eq!(prod.matches("RegisterClassExW(&").count(), 1);
        assert!(
            !prod.contains("lpszClassName: PCWSTR(wide("),
            "no dangling temporary class-name pointer may return"
        );
    }

    #[test]
    fn m24c_level_sets_shell_lock_and_hotkey_gates() {
        // (Retires the slider half of `m24b_slider_purity_and_write_once_gates`;
        // the hotkey half survives here.)
        // C1/C2 pure: nearest-level picks for legacy hand edits (ties go to
        // the EARLIER level — deterministic, no float surprises).
        assert_eq!(nearest_level(&WIDTH_LEVELS, 0.55), 1);
        assert_eq!(nearest_level(&WIDTH_LEVELS, 0.05), 0);
        assert_eq!(nearest_level(&WIDTH_LEVELS, 0.90), 3);
        assert_eq!(
            nearest_level(&TOP_LEVELS, 0.20),
            1,
            "tie 0.15/0.25 -> first"
        );
        assert_eq!(nearest_font_level(20), 1, "tie 18/22 -> first");
        assert_eq!(nearest_font_level(27), 3);
        // Every disk string round-trips inside the parse contract.
        for (levels, values) in [
            (&WIDTH_LEVELS[..], &WIDTH_VALUES[..]),
            (&TOP_LEVELS[..], &TOP_VALUES[..]),
            (&TOTAL_LEVELS[..], &TOTAL_VALUES[..]),
        ] {
            assert_eq!(levels.len(), values.len(), "level/value sets match");
            for (l, v) in levels.iter().zip(values) {
                let parsed: f64 = v.parse().expect("level parses");
                assert_eq!(&parsed, l, "disk string {v} == level");
                assert!(
                    (zr_core::config::RATIO_MIN..=zr_core::config::RATIO_MAX).contains(l),
                    "level {l} survives read_ratio",
                );
            }
        }
        assert_eq!(FONT_VALUES, ["14", "18", "22", "28"]);
        // C4 pure: only 自定义 unlocks.
        assert!(shell_locked(0) && shell_locked(1));
        assert!(!shell_locked(2));
        // Source gates: the slider machinery is GONE (no dead code), the
        // level probe owns its slot, and the lock has its exact sites.
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        for needle in [
            "slider_proc",
            "slider_set(",
            "state.sliders",
            "SLIDER_TRACK",
            "SLIDER_COMMIT",
            "WM_APP_PROBE_SLIDERS",
            "settings_preview(",
            "pct_to_ratio",
            "ratio_to_pct",
        ] {
            assert!(
                !prod.contains(needle),
                "retired slider residue returned: {needle}"
            );
        }
        assert_eq!(prod.matches("WM_APP_PROBE_LEVELS =>").count(), 1);
        assert_eq!(
            prod.matches("update_shell_lock(hwnd, ").count(),
            3,
            "apply_view seed + apply_preset both legs"
        );
        assert_eq!(
            prod.matches("shell_lock_proc as *const () as isize")
                .count(),
            1,
            "the lock subclass rides both shell edits from ONE install site"
        );
        assert_eq!(
            prod.matches("if shell_edit_enabled(hwnd, id) => {").count(),
            2,
            "the two shell commit arms carry the lock guard"
        );
        assert!(prod.contains("!IsWindowEnabled(child).as_bool()"));
        assert_eq!(
            prod.matches("di.itemState.0 & ODS_DISABLED.0 != 0").count(),
            1,
            "the disabled dim route is single-source in on_drawitem"
        );
        // Hotkey edit: ENTER is forwarded verbatim as HOTKEY_ENTER_CODE and
        // the button is swallowed (no bell); the old proc keeps serving all
        // other messages via CallWindowProcW.
        let he = prod
            .find("unsafe extern \"system\" fn hotkey_edit_proc")
            .expect("edit subclass present");
        let he_body = &prod[he..prod[he..]
            .find("\nunsafe extern \"system\" fn wnd_proc")
            .expect("wnd follows")
            + he];
        assert!(he_body.contains("HOTKEY_ENTER_CODE << 16"));
        assert!(he_body.contains("CallWindowProcW"));
        // The commit funnel binds BOTH triggers and never writes the disk
        // before the registration succeeds (window.rs owns that order; the
        // settings side only maps the two bilingual status texts).
        let ch = prod
            .find("unsafe fn commit_hotkey")
            .expect("commit_hotkey present");
        let ch_body = &prod[ch..ch + prod[ch..].find("\nunsafe fn pick_path").expect("next fn")];
        assert_eq!(ch_body.matches("settings_try_hotkey(").count(), 1);
        assert!(ch_body.contains("hotkey_invalid"));
        assert!(ch_body.contains("hotkey_conflict"));
    }

    #[test]
    fn m24cf1_top_total_grid_is_orthogonal_and_render_clamp_free() {
        // F1 acceptance (硬断言): top 15/25/35 × total 30/40/50/60 = 12 pairs.
        // EVERY pair (a) survives the parse layer WITHOUT a single ratio
        // warning — runtime clamping is NOT allowed to paper over the set —
        // and (b) renders with the untouched raw total height (the layout's
        // `min(raw, H-y)` clamp must never bite) at 1920x1080.
        for top in [0.15f64, 0.25, 0.35] {
            for total in [0.30f64, 0.40, 0.50, 0.60] {
                assert!(top + total <= 0.95 + 1e-9, "grid sum {top}+{total}");
                let text = format!("[ui]\ntop_ratio = {top:.2}\ntotal_height_ratio = {total:.2}\n");
                let (cfg, warnings) = zr_core::config::load_from_str(&text);
                assert!(
                    warnings.iter().all(|w| !w.contains("ratio")),
                    "grid ({top},{total}) warned: {warnings:?}"
                );
                assert_eq!(cfg.ui.top_ratio, top);
                assert_eq!(cfg.ui.total_height_ratio, total);
                let p = zr_core::layout::LayoutParams {
                    top_ratio: top,
                    total_height_ratio: total,
                    ..zr_core::layout::LayoutParams::default()
                };
                let lay = zr_core::layout::compute(1920, 1080, &p);
                let raw = (1080.0 * total).round() as i32;
                let y = (1080.0 * top).round() as i32;
                assert_eq!(lay.total_height, raw, "grid clamp bit ({top},{total})");
                assert!(y + lay.total_height <= 1080);
            }
        }
        // F1 legacy compat: the retired 0.45 shows the NEAREST legal level.
        assert_eq!(nearest_level(&TOP_LEVELS, 0.45), 2, "0.45 -> 35%");
        assert_eq!(nearest_level(&TOP_LEVELS, 0.90), 2, "capped at the last");
        assert_eq!(TOP_LEVELS[nearest_level(&TOP_LEVELS, 0.45)], 0.35);
        // F2 pure: the clamp ONLY announces when values actually differ.
        assert_eq!(clamp_notice(0.60, 0.40), Some(40));
        assert_eq!(clamp_notice(0.45, 0.45), None);
        assert_eq!(clamp_notice(0.30, 0.30), None);
        assert_eq!(clamp_notice(0.60, 0.9500000001), Some(95));
        // F2/F3 source gates: the announcement is single-site, i18n-backed
        // (no hardcoded caption), and the width label really is placed.
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert_eq!(prod.matches("replace(\"{pct}\"").count(), 1);
        assert_eq!(prod.matches("i18n.t(\"settings.clamp_note\")").count(), 1);
        assert_eq!(prod.matches("clamp_notice(picked, live)").count(), 1);
        assert_eq!(
            prod.matches("ID_LBL_WIDTH, ID_COMBO_WIDTH").count(),
            1,
            "the width row is placed through the label+combo loop (F3)"
        );
    }

    #[test]
    fn m24e_page_rows_never_overlap_three_scales() {
        // M24e/L4 red-first (无头复现): controls in the same tab PAGE (and the
        // global shell) must be PAIRWISE RECT-DISJOINT at 96/125/150%. The
        // round-32 user red: the 搜索 page debounce row is covered by the
        // Everything row — the group-gap steps after the debounce and emax
        // placements LACK their `y += row`, pulling two rows 14 logical px
        // onto the same band. Cross-page pairs are exempt (pages stack in the
        // SAME band by design and only one is ever visible).
        for dpi in [96u32, 125, 150] {
            let layout = compute_layout(dpi, &test_metrics(dpi));
            let bucket = |id: usize| control_page(id).unwrap_or(usize::MAX);
            type Cell = (usize, usize, (i32, i32, i32, i32));
            let cells: Vec<Cell> = layout
                .items
                .iter()
                .map(|i| (bucket(i.id), i.id, (i.x, i.y, i.x + i.w, i.y + i.h)))
                .collect();
            for a in 0..cells.len() {
                for b in (a + 1)..cells.len() {
                    if cells[a].0 != cells[b].0 {
                        continue;
                    }
                    let ra = cells[a].2;
                    let rb = cells[b].2;
                    let (ix0, iy0) = (ra.0.max(rb.0), ra.1.max(rb.1));
                    let (ix1, iy1) = (ra.2.min(rb.2), ra.3.min(rb.3));
                    assert!(
                        ix0 >= ix1 || iy0 >= iy1,
                        "L4: dpi {dpi} bucket {} ids {} and {} rects overlap: {:?} vs {:?}",
                        cells[a].0,
                        cells[a].1,
                        cells[b].1,
                        ra,
                        rb
                    );
                }
            }
        }
        // M24e metric single-source + esc funnel source gates: the widths the
        // ledger uses come ONLY from the measurement funnel, the ×-equivalent
        // ESC chain installs at exactly the pinned sites.
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert_eq!(prod.matches("GetTextExtentPoint32W(hdc").count(), 1);
        assert_eq!(
            prod.matches("measure_layout_metrics(dpi,").count(),
            1,
            "create() is the ONE literal-dpi metrics site (M24k: the switch funnel rides state.dpi)"
        );
        assert_eq!(
            prod.matches("btn_esc_proc as *const () as isize").count(),
            1,
            "one BUTTON esc install site"
        );
        assert_eq!(
            prod.matches("VK_ESCAPE.0 as u32").count(),
            5,
            "btn/tab/edit-center/frame esc arms + M25 capture cancel arm"
        );
    }

    #[test]
    fn m24f_nav_reset_row_order_expand_and_long_labels() {
        // M24f headless-first gate (P1/P3/P4/P5), written against the PRE-FIX
        // build: 恢复默认 still rides the top band (not the nav column), the
        // search page still owns the history row, number edits are stub-wide
        // and id 95 (ID_LBL_PINYIN) is unplaced — every one of these MUST be
        // red here first, green after the re-cut.
        for dpi in [96u32, 125, 150] {
            let metrics = test_metrics(dpi);
            let layout = compute_layout(dpi, &metrics);
            let s = |v: i32| scale96(v, dpi);
            let item = |id: usize| -> (i32, i32, i32, i32) {
                let it = layout
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .unwrap_or_else(|| panic!("dpi {dpi}: id {id} placed"));
                (it.x, it.y, it.w, it.h)
            };
            let y = |id: usize| item(id).1;
            // ---- P1: 恢复默认 joins the nav column, stacked under tab 4.
            let (tab_x, tab_y, tab_w, tab_h) = item(ID_TAB_GENERAL);
            let (_, tab3_y, _, _) = item(ID_TAB_SEARCH);
            let (rx, ry, rw, _) = item(ID_BTN_RESET);
            assert_eq!(rx, tab_x, "reset shares the nav column x");
            assert_eq!(rw, tab_w, "reset rides the measured tab width (同列同宽)");
            // M24h/R1: reset sinks to the nav column BOTTOM, sharing the
            // status-band row (no longer stacked directly under tab 4).
            assert_eq!(ry, layout.nav_bottom, "M24j: reset tops on the anchor row");
            assert!(
                ry > tab3_y + tab_h + s(L_ROW),
                "clear gap under the tab stack"
            );
            // The released top band: pages start at the window margin, the
            // first content row level with the first tab.
            assert_eq!(y(ID_COMBO_LANG), s(L_MARGIN), "pages start at the top");
            assert_eq!(y(ID_COMBO_LANG), tab_y, "row 1 level with tab 1");
            // ---- P4 row-order tables (taskbook, all four pages).
            assert!(
                y(ID_COMBO_LANG) < y(22)
                    && y(22) < y(ID_GRP_HOTKEY)
                    && y(ID_GRP_HOTKEY) < y(ID_GRP_HISTORY)
                    && y(ID_GRP_HISTORY) < y(28),
                "general: lang < theme < hotkey < last-query < editor"
            );
            assert_eq!(y(ID_GRP_HISTORY), y(ID_COMBO_LQ), "last-query row pair");
            for chk in [
                ID_CHK_AUTOSTART,
                ID_CHK_SHOW_START,
                ID_CHK_HIDE_FOCUS,
                ID_CHK_IGNORE_FULL,
            ] {
                assert!(y(chk) > y(28), "general check {chk} sinks to the bottom");
            }
            // Search: 拼音(95/31) → 上限 → 去抖 → 匹配方式 → Everything 区.
            assert!(
                y(95) < y(34) && y(34) < y(36) && y(36) < y(32),
                "search: pinyin < max < debounce < mode"
            );
            assert_eq!(y(95), y(ID_CHK_PINYIN), "pinyin label shares the check row");
            assert!(
                y(ID_COMBO_MODE) < y(ID_GRP_EVERYTHING),
                "everything zone last"
            );
            assert_eq!(y(ID_GRP_EVERYTHING), y(ID_CHK_EVERY));
            assert!(y(ID_CHK_EVERY) < y(39) && y(39) == y(ID_EDIT_EMAX));
            // Command (M24g/Q5 重排): preset → exe → args → 工作目录 → 三勾选.
            assert!(
                y(ID_COMBO_PRESET) < y(ID_EDIT_SHELL_EXE)
                    && y(ID_EDIT_SHELL_EXE) < y(ID_EDIT_SHELL_ARGS)
                    && y(ID_EDIT_SHELL_ARGS) < y(ID_EDIT_WDIR),
                "command rows run preset → exe → args → wdir (Q5)"
            );
            for chk in [ID_CHK_SHOW_CONSOLE, ID_CHK_ALLOW_MULTI, ID_CHK_PAUSE_EXIT] {
                assert!(
                    y(chk) > y(ID_EDIT_WDIR),
                    "command check {chk} sinks below the shell rows"
                );
            }
            // 孤儿闸: the history row LEFT the search page; 95 joined it.
            assert_eq!(control_page(ID_COMBO_LQ), Some(0), "last-query -> general");
            assert_eq!(control_page(ID_GRP_HISTORY), Some(0));
            assert_eq!(control_page(95), Some(3), "pinyin label on search page");
            // ---- P3: number edits stretch to the field column (expand).
            let field_w = s(L_FIELD_W);
            for id in [ID_EDIT_SMAX, ID_EDIT_DEBOUNCE, ID_EDIT_EMAX] {
                assert_eq!(item(id).2, field_w, "id {id} fills the row width");
            }
            // 右缘齐平: every field-column row ends at the same x.
            let right = |id: usize| {
                let (x, _, w, _) = item(id);
                x + w
            };
            assert_eq!(
                right(ID_COMBO_MODE),
                right(ID_EDIT_SMAX),
                "number rows flush"
            );
            assert_eq!(
                right(ID_COMBO_MODE),
                right(ID_BTN_HOTKEY_CAPTURE),
                "hotkey row flush (through the capture button)"
            );
            assert_eq!(
                right(ID_COMBO_MODE),
                right(ID_EDIT_EDITOR) + s(L_BROWSE_W) + s(6),
                "path rows flush through the browse button"
            );
            // Page membership counts (M24g/Q4 adds the eight row labels,
            // M25 the capture button: 常规20 / 外观10 / 命令行16 / 搜索12).
            let mut counts = [0usize; 4];
            for it in &layout.items {
                if let Some(p) = control_page(it.id) {
                    counts[p] += 1;
                }
            }
            assert_eq!(counts, [20, 10, 16, 12], "M24f+M24g page counts");
        }
        // ---- P5: 超长合成标签 — widths MUST recompute from the measured
        // strings (30-char captions), never clamp to any fixed width.
        let base = SettingsUiLabels::from_i18n(&I18n::new("en", "en"));
        let base_m = measure_layout_metrics(96, &base);
        let mut long = SettingsUiLabels::from_i18n(&I18n::new("en", "en"));
        long.group_general = "X".repeat(30);
        long.group_search = "X".repeat(30);
        // M24g sync: the synthetic caption must OUTMEASURE the longest
        // natural label string now (Q4 put the ten check-row meanings in the
        // column — pause_on_exit reads ~50 chars), hence 60.
        long.editor_path = "X".repeat(60);
        long.last_query = "X".repeat(60); // P4 moved it into the label column
        let long_m = measure_layout_metrics(96, &long);
        assert!(
            long_m.tab_w > base_m.tab_w,
            "P5: tab column width follows the captions"
        );
        assert!(
            long_m.label_w > base_m.label_w,
            "P5: label column width follows the captions"
        );
        let lay = compute_layout(96, &long_m);
        for id in TAB_IDS {
            assert_eq!(
                lay.items.iter().find(|i| i.id == id).unwrap().w,
                long_m.tab_w,
                "tab {id} honours the re-measured column"
            );
        }
        assert_eq!(
            lay.items.iter().find(|i| i.id == ID_BTN_RESET).unwrap().w,
            long_m.tab_w,
            "reset keeps 同列同宽 under long captions"
        );
        // Root-cause gate (the tab-3 live fastfail, VEH-pinned as a first-chance
        // C0000005 INSIDE user32): an EMPTY owner-draw caption must never reach
        // DrawTextW — windows-rs passes the dangling as_ptr() of the empty
        // slice and user32 probes the pointer regardless of length. The
        // caption-less 拼音 box (P4) is only safe while draw_text_clip bails
        // out on the empty string FIRST.
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert!(
            prod.contains("if text.is_empty()"),
            "draw_text_clip must guard empty captions (tab-3 AV root cause)"
        );
    }

    #[test]
    fn m24g_nav_band_status_row_enable_captions_and_cmd_order() {
        // M24g red-first (Q1/Q2/Q3/Q4/Q5), written against the PRE-FIX build:
        // the status row still spans from the window margin, the eight check
        // rows are caption-bearing single cells (ids 41/43-49 unplaced), the
        // command page runs preset → dir → exe → args, and the locales still
        // carry the long 「Restore defaults」 button. Every one of these must
        // read RED here first, green after the re-cut.
        let en = SettingsUiLabels::from_i18n(&I18n::new("en", "en"));
        let zh = SettingsUiLabels::from_i18n(&I18n::new("zh-CN", "en"));
        let i18n_zh = I18n::new("zh-CN", "en");
        let i18n_en = I18n::new("en", "en");
        // ---- Q2/Q3 text locks (bilingual VERBATIM).
        assert_eq!(en.reset, "Reset", "Q2: the nav button is the short word");
        assert_eq!(zh.reset, "恢复默认", "Q2: zh keeps the four-char label");
        assert_eq!(
            zh.reset_confirm, "将恢复默认配置，确定继续吗？",
            "Q3: the confirm row is one short question"
        );
        assert_eq!(
            en.reset_confirm, "Restore default settings? This cannot be undone.",
            "Q3 en lock"
        );
        // ---- Q4: the shared box caption + the meaning-carrying labels.
        assert_eq!(i18n_zh.t("settings.enable"), "启用", "Q4 zh caption");
        assert_eq!(i18n_en.t("settings.enable"), "Enable", "Q4 en caption");
        assert_eq!(zh.pinyin, "可使用拼音搜索", "Q4: pinyin row label");
        assert!(
            !en.everything_enabled.starts_with("Enable"),
            "Q4: en labels never repeat the Enable verb"
        );
        assert!(
            !zh.everything_enabled.starts_with("启用"),
            "Q4: zh label is the meaning, not the verb"
        );
        // Q4 row-name table (label id, box id) — the taskbook coverage list.
        let check_rows: [(usize, usize); 10] = [
            (ID_CHK_AUTOSTART, 43),
            (ID_CHK_SHOW_START, 44),
            (ID_CHK_HIDE_FOCUS, 45),
            (ID_CHK_IGNORE_FULL, 46),
            (ID_CHK_SCROLLBAR, 47),
            (ID_CHK_SHOW_CONSOLE, 48),
            (ID_CHK_ALLOW_MULTI, 49),
            (ID_CHK_PAUSE_EXIT, 41),
            (ID_CHK_PINYIN, ID_LBL_PINYIN),
            (ID_CHK_EVERY, ID_GRP_EVERYTHING),
        ];
        for dpi in [96u32, 125, 150] {
            let metrics = test_metrics(dpi);
            let layout = compute_layout(dpi, &metrics);
            let s = |v: i32| scale96(v, dpi);
            let it = |id: usize| {
                layout
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .unwrap_or_else(|| panic!("dpi {dpi}: id {id} placed"))
            };
            // ---- Q1: three clean zones — the status band starts RIGHT of
            // the nav column (its left corner cell belongs to the panel).
            let status = it(ID_STATUS);
            assert_eq!(
                status.x, layout.nav_right,
                "Q1: the status row rides the content side of the nav band"
            );
            assert_eq!(
                status.x + status.w,
                layout.client_w - s(L_MARGIN),
                "Q1: right edge stays flush"
            );
            // M24j re-knit: the junction rides the ANCHOR row (nav_bottom ==
            // status top == reset top; the band grows DOWN into padding).
            assert_eq!(
                layout.nav_bottom,
                layout.client_h - s(L_MARGIN) - metrics.status_h.max(s(L_CTRL_H)),
                "Q1+M24j: junction = the shared anchor row"
            );
            // ---- Q4: label column names the row, box rides the field
            // column EXPANDED with the shared caption (同模 all ten).
            let field_x = it(ID_COMBO_LANG).x;
            let lbl_x = s(L_MARGIN) + metrics.tab_w + s(L_PAGE_GAP);
            for (chk, lbl) in check_rows {
                let c = it(chk);
                let l = it(lbl);
                assert_eq!(c.y, l.y, "Q4: check {chk} shares label {lbl} row");
                assert_eq!(l.x, lbl_x, "Q4: label {lbl} rides the label column");
                assert_eq!(c.x, field_x, "Q4: check {chk} rides the field column");
                assert_eq!(c.w, s(L_FIELD_W), "Q4: check {chk} expands with the column");
                assert_eq!(
                    static_text_for(*c, &en),
                    i18n_en.t("settings.enable"),
                    "Q4: box {chk} caption = Enable"
                );
                assert!(
                    !static_text_for(*l, &en).is_empty(),
                    "Q4: label {lbl} names the row"
                );
            }
            // ---- Q5: 命令行 order = preset → exe → args → 工作目录 → checks.
            let y = |id: usize| it(id).y;
            assert!(
                y(ID_COMBO_PRESET) < y(ID_EDIT_SHELL_EXE)
                    && y(ID_EDIT_SHELL_EXE) < y(ID_EDIT_SHELL_ARGS)
                    && y(ID_EDIT_SHELL_ARGS) < y(ID_EDIT_WDIR)
                    && y(ID_EDIT_WDIR) < y(ID_CHK_SHOW_CONSOLE),
                "Q5: command page preset → exe → args → wdir → 三勾选"
            );
            // Membership counts grow with the eight labels (19/10/16/12).
            let mut counts = [0usize; 4];
            for item in &layout.items {
                if let Some(p) = control_page(item.id) {
                    counts[p] += 1;
                }
            }
            assert_eq!(counts, [20, 10, 16, 12], "M24g page counts");
        }
        // Q1 source gate: the erase arm reaches the WINDOW bottom and draws
        // the 1px 横分隔线 at the status junction — both through the existing
        // sep brush (同色键同源, 零硬编码 RGB unchanged).
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert!(
            prod.contains("bottom: rc.bottom"),
            "Q1: panel/separator reach the window bottom"
        );
        // M24h/R1 注: the status-junction hline needle was RETIRED with the
        // hline itself (下方已非状态栏) — its 反证 lives in the m24h gate.
    }

    #[test]
    fn m24h_reset_sinks_to_nav_bottom_status_gap_and_en_labels() {
        // M24h red-first (R1/R2/R3/R4), written against the PRE-FIX build:
        // 恢复默认 still stacks directly under tab 4, the horizontal
        // separator needle still lives in the erase arm, the status row
        // only steps s(4) below the pages, and the three en 命令行 check
        // labels are full sentences. All four must read RED here first.
        for dpi in [96u32, 125, 150] {
            let metrics = test_metrics(dpi);
            let layout = compute_layout(dpi, &metrics);
            let s = |v: i32| scale96(v, dpi);
            let it = |id: usize| {
                layout
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .unwrap_or_else(|| panic!("dpi {dpi}: id {id} placed"))
            };
            // ---- R1: 恢复默认 pins to the BOTTOM of the nav column —
            // 同列同宽同左缘 (aligning the top/bottom buttons), and the
            // tab stack keeps a clear gap (>= one row) above it.
            let reset = it(ID_BTN_RESET);
            let tab = it(ID_TAB_GENERAL);
            let tab4 = it(ID_TAB_SEARCH);
            assert_eq!(reset.x, tab.x, "R1: reset keeps the nav column x");
            assert_eq!(reset.w, metrics.tab_w, "R1: reset keeps 同列同宽");
            assert_eq!(
                reset.y, layout.nav_bottom,
                "R1+M24j: reset rides the shared anchor row (bottom pin retired)"
            );
            assert!(
                reset.y >= tab4.y + tab4.h + s(L_ROW),
                "R1: the tab stack keeps a clear row-spaced gap above reset"
            );
            // ---- R2: the status row keeps a VISIBLE gap (single-source
            // L_GAP, no magic 4px step) below the tallest page.
            let status = it(ID_STATUS);
            let page_top_row = layout
                .items
                .iter()
                .filter(|i| control_page(i.id).is_some())
                .map(|i| i.y)
                .max()
                .expect("page items");
            assert_eq!(
                status.y - page_top_row,
                s(L_ROW) + s(L_GAP),
                "R2+M24j: anchor row keeps the last-row step + the L_GAP source"
            );
            assert!(status.x >= layout.nav_right, "R2: band stays right of nav");
        }
        // ---- R4: the horizontal separator retired WITH ITS CODE (no dead
        // needle survives in the erase arm; the panel runs to rc.bottom).
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert!(
            !prod.contains("nav.bottom - 1"),
            "R1: the junction hline must be GONE, not left dormant"
        );
        assert!(
            prod.contains("bottom: rc.bottom"),
            "R1: panel/vertical separator still reach the window bottom"
        );
        // ---- R3: the three en 命令行 check labels become short nouns.
        let en = SettingsUiLabels::from_i18n(&I18n::new("en", "en"));
        assert_eq!(en.show_console, "Console window", "R3 lock");
        assert_eq!(en.allow_multiline, "Multiline scripts", "R3 lock");
        assert_eq!(en.pause_on_exit, "Keep window on error", "R3 lock");
        // ---- R4: the label WIDTH TABLE — every label/title string the
        // ledger draws must pass through the measurement funnel, i.e. no
        // caption may exceed the measured column of ITS OWN language
        // (an unmeasured outlier would read red here; the P5 funnel chain
        // is reused). M24k re-aim: the zh arm used to ride the en column as
        // a global ceiling — once the switch-time relayout funnel re-measures
        // per language, cross-language fit is the funnel's job (m24k test),
        // and this gate keeps its outlier-catching duty per language.
        let metrics = measure_layout_metrics(96, &en);
        let layout = compute_layout(96, &metrics);
        let zh = SettingsUiLabels::from_i18n(&I18n::new("zh-CN", "en"));
        let zh_metrics = measure_layout_metrics(96, &zh);
        unsafe {
            let hdc = GetDC(None);
            let font = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);
            let old = SelectObject(hdc, HGDIOBJ(font.0));
            for (labels, col) in [(&en, metrics.label_w), (&zh, zh_metrics.label_w)] {
                for item in layout
                    .items
                    .iter()
                    .filter(|i| matches!(i.kind, LayoutKind::Label | LayoutKind::Title))
                {
                    let text = static_text_for(*item, labels);
                    let w = text_px(hdc, &text).unwrap_or(0);
                    assert!(
                        w <= col,
                        "R3/R4: label {} ({text:?}) {w}px overflows the measured column {}",
                        item.id,
                        col
                    );
                }
            }
            SelectObject(hdc, old);
            ReleaseDC(None, hdc);
        }
    }

    #[test]
    fn m25b_button_faces_carry_no_ellipsis_and_capture_says_record() {
        // M25b red-first (taskbook 1-3, 用户永久规约): every BUTTON/MENU face
        // is ellipsis-free in BOTH languages (status/hint prose keeps its
        // ellipses — the ban covers faces only), and the capture button
        // re-renders 录制/Record while the in-capture prompt stands unchanged.
        const BTN_KEYS: [&str; 26] = [
            // tray menu faces
            "tray.show",
            "tray.settings",
            "tray.exit",
            "tray.help",
            "tray.about",
            // edit context-menu faces
            "edit.cut",
            "edit.copy",
            "edit.paste",
            "edit.select_all",
            "edit.settings",
            // result-row menu faces
            "row.copy",
            "row.copy_path",
            "row.delete",
            "row.pin",
            "row.unpin",
            "row.show_more",
            "row.show_all",
            "row.reveal",
            "row.edit",
            // dialog faces
            "dialog.confirm",
            "dialog.cancel",
            // settings-window faces
            "settings.browse",
            "settings.hotkey_capture",
            "settings.hotkey_capturing",
            "settings.reset",
            "settings.enable",
        ];
        for lang in ["zh-CN", "en"] {
            for key in BTN_KEYS {
                let value = zr_core::i18n::lookup_raw(lang, key).expect("button key exists");
                assert!(
                    !value.contains('…') && !value.contains("..."),
                    "M25b: button face {lang}/{key} = {value:?} carries an ellipsis"
                );
            }
        }
        // ---- taskbook 1: the three capture captions (VERBATIM locks).
        let zh = SettingsUiLabels::from_i18n(&I18n::new("zh-CN", "en"));
        let en = SettingsUiLabels::from_i18n(&I18n::new("en", "en"));
        assert_eq!(zh.hotkey_capture, "录制", "M25b lock");
        assert_eq!(en.hotkey_capture, "Record", "M25b lock");
        assert_eq!(
            zh.hotkey_capturing, "请按组合键(Esc取消)",
            "M25b: prompt 不动"
        );
        assert_eq!(
            en.hotkey_capturing, "Press combo (Esc)",
            "M25b: prompt 不动"
        );
        // ---- taskbook 2: the ellipsis-bearing browse faces shrink too.
        assert_eq!(zh.browse, "浏览", "M25b lock");
        assert_eq!(en.browse, "Browse", "M25b lock");
        // ---- the ban is face-only: prose may keep ellipses (help body).
        let help = zr_core::i18n::lookup_raw("zh-CN", "help.body").expect("help body");
        assert!(
            help.contains('…'),
            "M25b: prose exemption stands (help.body)"
        );
    }

    #[test]
    fn m25_hotkey_capture_button_chord_gate_and_pause_restore_wiring() {
        // M25 red-first (taskbook 1-4), written against the M24k build: the
        // capture button is NOT laid out yet (the geometry below panics on
        // item 96), the pause/restore bridges and the capture subclass do
        // not exist, and no exit path restores. format_chord is NEW pure
        // surface (no prior build to red against) — table + parser
        // round-trip pin it (申报: 新函数以穷举表代先红).
        // ---- pure chord mirror of the ONE parser: letters/digits/F1-F24
        // (the 0x70..=0x87 span IS the F24 cap) + named keys; no-modifier
        // and unknown VKs render None (当场红拒 in the caller).
        assert_eq!(
            format_chord(0x51, false, true, false, false).as_deref(),
            Some("Alt+Q"),
            "M25 chord"
        );
        assert_eq!(
            format_chord(0x51, false, false, false, false),
            None,
            "M25: 无修饰键当场拒"
        );
        assert_eq!(
            format_chord(0x77, true, false, true, false).as_deref(),
            Some("Ctrl+Shift+F8"),
            "M25 chord"
        );
        assert_eq!(
            format_chord(0x87, true, true, true, true).as_deref(),
            Some("Ctrl+Alt+Shift+Win+F24"),
            "M25: F24 上限"
        );
        assert_eq!(
            format_chord(0x88, false, true, false, false),
            None,
            "M25: F25 拒"
        );
        assert_eq!(
            format_chord(0x37, false, false, true, false).as_deref(),
            Some("Shift+7"),
            "M25: 数字"
        );
        // EVERY accepted render must round-trip through the ONE parser.
        for vk in [
            0x41u32, 0x5A, 0x30, 0x39, 0x70, 0x87, 0x20, 0x09, 0x0D, 0x21, 0x27,
        ] {
            let chord = format_chord(vk, true, false, false, true).expect("round-trip key");
            assert!(
                crate::hotkey::parse_binding(&chord).is_ok(),
                "parser rejects its own render: {chord}"
            );
        }
        // ---- i18n VERBATIM locks (both languages).
        let zh = SettingsUiLabels::from_i18n(&I18n::new("zh-CN", "en"));
        let en = SettingsUiLabels::from_i18n(&I18n::new("en", "en"));
        assert_eq!(zh.hotkey_capture, "录制", "M25b lock (M25: 按下新热键…)");
        assert_eq!(zh.hotkey_capturing, "请按组合键(Esc取消)", "M25 lock");
        assert_eq!(en.hotkey_capture, "Record", "M25b lock (M25: Set hotkey…)");
        assert_eq!(en.hotkey_capturing, "Press combo (Esc)", "M25 lock");
        // ---- geometry: the button shares the hotkey row, its width is the
        // MEASURED capture_w (P5 chain), the row's right edge stays flush
        // with every other field-column row and the edit shrinks around it.
        for dpi in [96u32, 125, 150] {
            let m = test_metrics(dpi);
            let layout = compute_layout(dpi, &m);
            let s = |v: i32| scale96(v, dpi);
            let item = |id: usize| {
                *layout
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .unwrap_or_else(|| panic!("M25: control {id} is not laid out"))
            };
            let edit = item(ID_EDIT_HOTKEY);
            let btn = item(ID_BTN_HOTKEY_CAPTURE);
            let mode = item(ID_COMBO_MODE);
            assert_eq!(
                btn.x + btn.w,
                mode.x + mode.w,
                "M25: capture button flushes the field column"
            );
            assert_eq!(btn.w, m.capture_w, "M25: button width = measured, 禁写死");
            assert_eq!(btn.y, edit.y, "M25: same row");
            assert_eq!(
                edit.x + edit.w + s(6),
                btn.x,
                "M25: the edit shrinks by the button + gap"
            );
            assert_eq!(item(ID_GRP_HOTKEY).y, edit.y, "M25: title rides the row");
        }
        // ---- wiring needles (prod source):
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert_eq!(
            prod.matches("fn hotkey_capture_proc").count(),
            1,
            "M25: ONE capture subclass"
        );
        assert!(
            prod.contains("msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN"),
            "M25: 双路读键"
        );
        assert!(
            prod.contains("btn_esc_proc(hwnd, msg, wparam, lparam)"),
            "M25: the capture chain falls THROUGH btn_esc (Esc-close survives)"
        );
        assert!(
            prod.contains("settings_hotkey_pause(state.main)"),
            "M25: capture pauses the live chord"
        );
        assert!(
            prod.contains("settings_hotkey_restore(state.main"),
            "M25: every exit restores"
        );
        // cancel is wired into tab-switch AND window destroy (异常路径也恢复).
        let st = &prod[prod
            .find("unsafe fn switch_tab")
            .expect("M25: switch_tab exists")..];
        let st = &st[..st.find("\n}\n").unwrap_or(st.len())];
        assert!(
            st.contains("cancel_capture"),
            "M25: tab switch cancels capture (restores)"
        );
        let wd = &prod[prod.find("WM_DESTROY => {").expect("WM_DESTROY")..];
        let wd = &wd[..wd.find("\n            }").unwrap_or(wd.len())];
        assert!(
            wd.contains("settings_hotkey_restore"),
            "M25: destroy restores the paused chord (no dead hotkey survives the window)"
        );
        // 禁第二提交路径: capture commits THROUGH the shared funnel only —
        // settings_try_hotkey keeps its single prod site (commit_hotkey).
        assert_eq!(
            prod.matches("settings_try_hotkey(").count(),
            1,
            "M25: the try-register funnel stays SINGLE-SITE"
        );
    }

    #[test]
    fn m24k_en_check_labels_short_and_language_switch_relayout() {
        // M24k red-first (taskbook 1-3), written against the M24j build:
        // the two 常规 en labels still read the long sentences, and the
        // column funnel is only measured ONCE at create — switching the
        // live window to English relabels text WITHOUT re-measuring, so
        // the longest en rows (192px) overflow the zh-created column
        // (label_w=184) and crowd the Enable boxes. Both facts must read
        // RED here first, green after the re-cut.
        let en = SettingsUiLabels::from_i18n(&I18n::new("en", "en"));
        let zh = SettingsUiLabels::from_i18n(&I18n::new("zh-CN", "en"));
        // ---- taskbook 2: VERBATIM locks for the three shortened rows.
        assert_eq!(en.show_on_startup, "Search box on launch", "M24k lock");
        assert_eq!(en.hide_on_focus_loss, "Auto-hide", "M24k lock");
        assert_eq!(
            en.ignore_hotkey_fullscreen, "No hotkey in fullscreen",
            "M24k lock"
        );
        // zh verbatim untouched.
        assert_eq!(zh.hide_on_focus_loss, "失去焦点时自动隐藏", "M24k: zh 不动");
        assert_eq!(
            zh.ignore_hotkey_fullscreen, "全屏应用时忽略热键",
            "M24k: zh 不动"
        );
        // ---- taskbook 1: the R4 table re-aimed (NON self-referential):
        // every English label must also fit the CHINESE-created column,
        // so a zh→en relabel can never clip or crowd (the old gate used
        // the same language's own metrics — a tautology, 申报).
        let zh_m = measure_layout_metrics(96, &zh);
        unsafe {
            let hdc = GetDC(None);
            let font = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);
            let old = SelectObject(hdc, HGDIOBJ(font.0));
            let layout = compute_layout(96, &zh_m);
            for item in layout
                .items
                .iter()
                .filter(|i| matches!(i.kind, LayoutKind::Label | LayoutKind::Title))
            {
                let w = text_px(hdc, &static_text_for(*item, &en)).unwrap_or(0);
                assert!(
                    w <= zh_m.label_w,
                    "M24k: en label {} ({}) {}px overflows the zh-created column {}px",
                    item.id,
                    static_text_for(*item, &en),
                    w,
                    zh_m.label_w
                );
            }
            // Mirror direction (zh labels inside the en-created column)
            // is deliberately NOT static-asserted: the longest zh row
            // (41 命令失败时保留窗口并显示退出码, 180px) still exceeds the
            // shortened en column (178px) by 2px, and the taskbook forbids
            // inflating en widths for a cross-language fit. With the
            // language-switch funnel wired below, a live en→zh relabel
            // re-measures through the P5 chain instead (relayout_for
            // _language), so no clip survives the switch — the source
            // needles are the load-bearing gate here (申报).
            SelectObject(hdc, old);
            ReleaseDC(None, hdc);
        }
        // ---- taskbook 3: relayout is the P5 funnel, not a local patch:
        // create AND the language-switch relayout both ride the ONE
        // measure_layout_metrics(dpi,…) call shape (source needle).
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert_eq!(
            prod.matches("measure_layout_metrics(state.dpi,").count(),
            1,
            "M24k: apply_view owns the ONE switch-time re-measure site"
        );
        assert!(
            prod.contains("relayout_for_language("),
            "M24k: the relayout funnel must exist (create stays the other consumer)"
        );
    }
    #[test]
    fn m24j_status_row_top_edge_anchor_and_downward_growth() {
        // M24j red-first (taskbook 2/3), written against the M24i build: the
        // row bottom-anchored at client_h - margin - ctrl_h (nav_bottom sat
        // ABOVE it; bands grew UPWARD). The user-pinned re-cut shares ONE
        // layout line with the reset top (顶边平齐), the two-line bottom
        // keeps the existing padding, growth runs DOWNWARD — the old
        // bottom-anchor needles retire WITH their code (none of the layout
        // assertions below reads true on the M24i geometry).
        for dpi in [96u32, 125, 150] {
            let metrics = test_metrics(dpi);
            let layout = compute_layout(dpi, &metrics);
            let s = |v: i32| scale96(v, dpi);
            let it = |id: usize| {
                layout
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .unwrap_or_else(|| panic!("dpi {dpi}: id {id} placed"))
            };
            let status = it(ID_STATUS);
            let reset = it(ID_BTN_RESET);
            let ctrl_h = s(L_CTRL_H);
            let two_h = metrics.status_h.max(ctrl_h);
            // ---- M24j/2: 顶边平齐=共用布局单源行 ----
            assert_eq!(
                status.y, reset.y,
                "M24j: status TOP edge rides the reset top"
            );
            assert_eq!(
                status.h, ctrl_h,
                "M24j: one line reserved at the anchor row"
            );
            // The anchor row IS the two-line top (nav_bottom junction sense
            // restored from M24i's growth-top redefinition).
            assert_eq!(layout.nav_bottom, status.y, "M24j: anchor row = nav_bottom");
            // ---- M24j/2: 两行向下生长，底边距窗底保留既有 padding ----
            assert_eq!(
                status.y + two_h + s(L_MARGIN),
                layout.client_h,
                "M24j: the GROWN bottom keeps the window padding (never clipped)"
            );
            assert!(
                two_h > ctrl_h,
                "M24j: growth headroom exists below the top edge"
            );
            // Content clearance keeps holding: the deepest page row ends far
            // enough above the shared anchor line (压控件即红).
            let deepest = layout
                .items
                .iter()
                .filter(|i| control_page(i.id).is_some())
                .map(|i| i.y + i.h)
                .max()
                .expect("page items");
            assert!(
                status.y - deepest >= s(L_GAP),
                "M24j: anchor keeps the L_GAP chain"
            );
            // 不重叠枚举 (M24i kept, re-aimed): the one-line rect is disjoint
            // from every other item; growth eats only the bottom padding so
            // the grown rect stays clear of the page controls above.
            let sx0 = status.x;
            let sx1 = status.x + status.w;
            let sy0 = status.y;
            let sy1 = status.y + status.h;
            for item in &layout.items {
                if item.id == ID_STATUS {
                    continue;
                }
                let ix0 = item.x;
                let ix1 = item.x + item.w;
                let iy0 = item.y;
                let iy1 = item.y + item.h;
                let disjoint = sx1 <= ix0 || ix1 <= sx0 || sy1 <= iy0 || iy1 <= sy0;
                assert!(
                    disjoint,
                    "M24j: status overlaps id {} ({ix0},{iy0},{ix1},{iy1}) vs ({sx0},{sy0},{sx1},{sy1})",
                    item.id
                );
            }
            assert!(
                status.y + two_h <= layout.client_h - s(L_MARGIN) + 1,
                "M24j: grown bottom inside the padding row"
            );
            assert!(
                status.x >= layout.nav_right,
                "M24j: band stays right of the separator"
            );
        }
        // ---- M24i funnels KEPT (empty/short/over-wide/explicit break) ----
        assert!(!status_needs_two_lines("", 500, 200), "empty never grows");
        assert!(
            !status_needs_two_lines("已保存并生效", 120, 200),
            "one short line stays one"
        );
        assert!(
            status_needs_two_lines("宽宽宽宽", 201, 200),
            "width overflow grows the band DOWN"
        );
        assert!(
            status_needs_two_lines("第一行\n第二行", 10, 200),
            "explicit breaks grow too"
        );
        // ---- M24j/3: the bottom-anchor mover code is RETIRED, not dormant ----
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert!(
            prod.contains("SS_RIGHT"),
            "S1: right alignment via one raw constant"
        );
        assert!(
            !prod.contains("status_row.bottom - h"),
            "M24j: the bottom-anchored mover retired WITH its code"
        );
        assert!(
            prod.contains("status_row.top"),
            "M24j: the mover pins the TOP edge now"
        );
        assert!(
            !prod.contains("status reserves the measured 2-line band"),
            "S2: the full-width band needle must retire WITH its code"
        );
    }
    #[test]
    fn m24d_tab_pages_and_named_hint_rows() {
        // T1 membership (pure): every placed id belongs to EXACTLY one page
        // or the global shell (tab bar + footer); the counts pin the
        // M24g page split grew to 常规20 (M25 capture button) / 外观10 /
        // 命令行16 / 搜索12 (Q4 grew the ten check rows to label+box pairs;
        // the search page was already 同模 for pinyin).
        let layout = compute_layout(96, &test_metrics(96));
        let global = [
            ID_STATUS,
            ID_BTN_RESET,
            ID_TAB_GENERAL,
            ID_TAB_APPEARANCE,
            ID_TAB_CMD,
            ID_TAB_SEARCH,
        ];
        let mut counts = [0usize; 4];
        for item in &layout.items {
            if let Some(p) = control_page(item.id) {
                counts[p] += 1;
            } else {
                assert!(
                    global.contains(&item.id),
                    "id {} is neither a page member nor global",
                    item.id
                );
            }
        }
        assert_eq!(counts, [20, 10, 16, 12], "tab page membership");
        for p in 0..4 {
            let ids: Vec<usize> = layout
                .items
                .iter()
                .filter(|i| control_page(i.id) == Some(p))
                .map(|i| i.id)
                .collect();
            let uniq: std::collections::BTreeSet<usize> = ids.iter().copied().collect();
            assert_eq!(uniq.len(), ids.len(), "page {p} has no duplicate ids");
        }
        // T2 pure: three off rows NAMED in row order (宽度/出现位置/字号);
        // the on-level total row stays out; joins are locale-shaped.
        let (cfg, _warn) = zr_core::config::load_from_str(
            "[ui]\nwidth_ratio = 0.55\ntop_ratio = 0.45\nfont_size = 20\n",
        );
        let en = SettingsUiLabels::from_i18n(&I18n::new("en", "en"));
        let hint = level_hint(&cfg, &en).expect("three off rows");
        assert!(
            hint.contains("Width, Popup position, Font size"),
            "en join: {hint}"
        );
        assert!(!hint.contains("Total height"), "on-level row named: {hint}");
        assert!(hint.contains("off-level"), "template tail kept: {hint}");
        let zh = SettingsUiLabels::from_i18n(&I18n::new("zh-CN", "en"));
        let hint_zh = level_hint(&cfg, &zh).expect("zh hint");
        assert!(
            hint_zh.contains("宽度、出现位置、字号"),
            "zh join: {hint_zh}"
        );
        assert!(hint_zh.contains("档位"), "template tail kept: {hint_zh}");
        // ALL on-level -> no hint at all (never a red line without a cause).
        let (cfg2, _) = zr_core::config::load_from_str(
            "[ui]\nwidth_ratio = 0.50\ntop_ratio = 0.25\ntotal_height_ratio = 0.40\nfont_size = 18\n",
        );
        assert_eq!(level_off_flags(&cfg2), [false, false, false, false]);
        assert_eq!(level_hint(&cfg2, &en), None);
        // Source gates: the tab probe owns its slot; the hidden-page drop
        // guard rides BOTH BN_CLICKED funnels (2 sites); the {rows} template
        // replaces through the ONE pure funnel; one subclass install site.
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert_eq!(prod.matches("WM_APP_PROBE_TAB =>").count(), 1);
        assert_eq!(
            prod.matches("IsWindowVisible(find_child(hwnd, id))")
                .count(),
            2,
            "check + combo BN_CLICKED gates both carry the visibility drop"
        );
        assert_eq!(prod.matches("replace(\"{rows}\"").count(), 1);
        assert_eq!(
            prod.matches("tab_btn_proc as *const () as isize").count(),
            1
        );
        assert_eq!(
            prod.matches("switch_tab(hwnd, ").count(),
            2,
            "WM_COMMAND tab arm + frame Ctrl+Tab arm"
        );
    }

    #[test]
    fn m24b_command_zone_pair_writes_and_presets() {
        // The preset combo is the ONLY control whose pick writes a PAIR; it
        // must route through zr-core's pure table (no local literals that
        // could drift from the parse defaults).
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        assert_eq!(
            prod.matches("zr_core::provider::cmd::preset_pair(").count(),
            1,
            "apply_preset is the single pair funnel"
        );
        assert!(prod.contains("ShellPreset::Custom"));
        // Custom = honest no-op: preset_pair returns None -> status_raw,
        // never apply_kv.
        let ap = prod
            .find("unsafe fn apply_preset")
            .expect("apply_preset present");
        let ap_body = &prod[ap..ap
            + prod[ap..]
                .find("\nunsafe fn status_line")
                .expect("status_line follows")];
        assert_eq!(ap_body.matches("status_raw(").count(), 1);
        assert_eq!(ap_body.matches("apply_kv(").count(), 2, "exe + arguments");
        // WM_COMMAND routes the preset BEFORE the single-key binding table
        // (which deliberately leaves ID_COMBO_PRESET unbound).
        assert_eq!(control_binding(ID_COMBO_PRESET), None);
        assert_eq!(
            combo_options(
                ID_COMBO_PRESET,
                &SettingsUiLabels::from_i18n(&I18n::new("en", ""))
            )
            .len(),
            3
        );
        // Q16「选错不智能兜底」: a missing ABSOLUTE exe still SAVES, paired
        // with the verbatim warning line — never a silent reject. (M24c/C4:
        // the arm now carries the lock guard as its match arm condition.)
        let km = prod
            .find("ID_EDIT_SHELL_EXE if shell_edit_enabled(hwnd, id) => {")
            .expect("exe commit arm present");
        let km_body = &prod[km..km + prod[km..].find("_ => {}").unwrap_or(4000)];
        assert!(km_body.contains("exe_missing_warn"));
        assert!(km_body.contains("apply_kv(hwnd, state, section, key, &text)"));
        // E1: the path-family commits sanitize before writing (no control
        // chars ever reach the config file).
        assert!(km_body.contains("sanitize_path_text(&text)"));
    }

    #[test]
    fn m24be1_sanitize_path_text_is_pure_and_conservative() {
        // Control chars (paste smuggles \r\n\t per M24afix3-D truth) die;
        // backslashes LIVE (the writer owns TOML escaping, not us).
        assert_eq!(sanitize_path_text("  C:\\a\r\n\tb  "), "C:\\ab");
        assert_eq!(
            sanitize_path_text("C:\\Tools\\My App\\editor.exe"),
            "C:\\Tools\\My App\\editor.exe",
            "single backslashes pass through untouched"
        );
        // U+00A0 is NOT a control char — a path may legitimately carry it
        // (only trim may shave it at the ends).
        assert_eq!(sanitize_path_text("a\u{a0}b"), "a\u{a0}b");
        assert_eq!(sanitize_path_text("\r\n\t"), "");
        assert_eq!(sanitize_path_text(""), "");
    }

    #[test]
    fn m24be1_e2_source_gates_standard_edit_and_shared_pad() {
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        // E1 standard-box chrome: WS_BORDER is applied POST-creation (the
        // EDIT class drops it at creation time — probe-documented), plus
        // ES_AUTOHSCROLL on the EDIT arm (long pasted paths scroll).
        assert!(prod.contains("WINDOW_STYLE(ES_AUTOHSCROLL as u32)"));
        assert!(prod.contains("GetWindowLongPtrW(created, GWL_STYLE)"));
        assert!(prod.contains("st | (WS_BORDER.0 as isize)"));
        // E1 centerline: subclass installed on EVERY edit, original class
        // proc kept in ONE process-wide static (GWLP_USERDATA stays free for
        // the hotkey chain), and a FRAMECHANGED re-fire so WM_SETFONT's
        // late font still drives the band math.
        assert!(prod.contains("edit_center_proc as *const () as isize"));
        assert!(prod.contains("EDIT_CLASS_DEFAULT.store(old"));
        assert!(prod.contains("SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED"));
        let ec = prod
            .find("unsafe extern \"system\" fn edit_center_proc")
            .expect("center proc present");
        let ec_body = &prod[ec..ec
            + prod[ec..]
                .find("\n/// E1 (round-25 追加): pasted")
                .expect("next item")];
        // The band math is metric-driven (no magic pixels): font height via
        // WM_GETFONT + GetTextMetricsW, pad = (client - line) / 2.
        assert!(ec_body.contains("WM_NCCALCSIZE"));
        assert!(ec_body.contains("WM_GETFONT"));
        assert!(ec_body.contains("GetTextMetricsW"));
        assert!(!ec_body.contains("s(13)"), "no scattered pixel constants");
        // E1 sanitizer covers the WHOLE path family (editor_path /
        // working_dir / shell exe+args) — M24c/C4 split the args arm for its
        // lock guard, so 4 call sites, same list.
        assert_eq!(prod.matches("sanitize_path_text(&text)").count(), 4);
        // E2 引用点断言: the dropdown/combo left inset resolves through the
        // ONE accessor over the ONE constant — no new scattered pad value.
        let menu_src = crate::src_norm(include_str!("menu.rs"));
        let menu_prod = menu_src
            .split("#[cfg(test)]")
            .next()
            .expect("menu has tests");
        assert!(menu_prod.contains("pub fn pad_left(dpi: u32) -> i32"));
        assert_eq!(
            menu_prod.matches("scale96(PAD_LEFT_96DPI").count(),
            1,
            "PAD_LEFT_96DPI is consumed by pad_left ONLY (single constant source)"
        );
        // The combo choice button takes that pad; settings.rs must not
        // invent its own left-inset constant.
        let cb = prod
            .find("} else if combo_id.is_some() {")
            .expect("combo drawitem branch present");
        let cb_body = &prod[cb..cb + prod[cb..].find("} else {").expect("branch end")];
        assert!(cb_body.contains("text_rect.left = rc.left + crate::menu::pad_left(state.dpi);"));
        assert!(
            !prod.contains("PAD_LEFT_96DPI"),
            "no duplicated pad constant"
        );
    }

    #[test]
    fn m24a_settings_module_touches_no_disk_and_writes_only_via_funnel() {
        // In-place-editing purity (M24a #3): the window module must never
        // write files itself; every change goes through the ONE funnel, and
        // values stay RAW (set_key_in_text renders exactly once).
        let src = crate::src_norm(include_str!("settings.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        for needle in ["std::fs", "File::create", "write_all", "render_scalar("] {
            assert!(
                !prod.contains(needle),
                "settings.rs production must not contain {needle}"
            );
        }
        assert_eq!(
            prod.matches("crate::window::settings_apply(").count(),
            1,
            "exactly one write funnel call site"
        );
        assert_eq!(
            prod.matches("crate::window::settings_reset(").count(),
            1,
            "exactly one template-reset call site"
        );
        // Round-21 A1 root cause: a WM_CTLCOLORBTN match arm must NEVER come
        // back (its brush return is read as a window handle for checkbox
        // family styles = dead paint = 「死钮」). Owner draw replaced it.
        // The needle is arm-shaped so prose may name the message.
        assert!(
            !prod.contains("WM_CTLCOLORBTN =>"),
            "A1 regression guard: no WM_CTLCOLORBTN arm"
        );
        assert!(
            !prod.contains("BS_AUTOCHECKBOX"),
            "A1/A3 guard: checkboxes are owner-drawn, never native faces"
        );
        // Round-21 debug lessons pinned as guards: (a) WM_MEASUREITEM must be
        // IMPORTED — an identifier-only arm silently becomes a catch-all
        // binding pattern that swallows WM_COMMAND/WM_DRAWITEM (the
        // menu-tracking fastfail + dead-probe trail); (b) menu rows arrive
        // with CtlID = 0 and the item id in `itemID`, so the draw funnel must
        // classify on that pair, never on hwndItem == NULL.
        assert!(
            prod.contains("WM_MEASUREITEM,"),
            "WM_MEASUREITEM must be imported (catch-all-pattern trap)"
        );
        assert!(
            prod.contains("di.CtlID == 0 && di.itemID as usize >= MENU_CMD_BASE"),
            "menu-row DRAWITEM classification contract"
        );
        // B1 (round-22): WM_CTLCOLOR* replies take the DC from wparam; the
        // child handle is lparam. Using lparam silently no-ops the color
        // calls = white-on-black label regressions (both arms pinned).
        assert_eq!(
            prod.matches("let hdc = HDC(wparam.0 as *mut c_void)")
                .count(),
            3,
            "both CTLCOLOR arms + the M24f erase arm read the DC from wparam"
        );
        // B3: the settings window must carry a taskbar button while visible.
        assert!(
            prod.contains("WS_EX_DLGMODALFRAME | WS_EX_APPWINDOW"),
            "settings ex-style pair (taskbar) contract"
        );
        // C2 (round-23): NO permanent topmost — the popup only rides the
        // topmost band while MODAL, so a band-resident settings window
        // covered every summoned search box (the round-23 red). The pipe
        // shape keeps comments (which name the band) out of the needle.
        assert!(
            !prod.contains("| WS_EX_TOPMOST"),
            "C2 guard: settings must not be permanently topmost"
        );
    }
}
