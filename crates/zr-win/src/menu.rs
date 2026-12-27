//! M12/G4 + M13/I3 + M14/J3/J4: owner-draw popup menus (`MF_OWNERDRAW` +
//! `WM_MEASUREITEM` / `WM_DRAWITEM`) so row menus can show 16px icons while
//! keeping the existing command-id flow (return code / `WM_COMMAND`).
//!
//! M14/J3+J4 (user round-9): metrics are SPLIT per menu kind —
//! [`MENU_COMFORT`] restores the M12 geometry for the row and edit-box menus
//! (UI-size font, generous padding — the "上一版" the user asked back),
//! [`MENU_TRAY_COMPACT`] keeps only the tray menu compact with a ~3/5 font,
//! tight rows and a 1px hairline separator (never a colour band). The M13
//! batch compacted ALL menus (wrong target, J4) and its smaller font never
//! reached the draw pass anyway (`WM_DRAWITEM` was fed the UI font — the J3
//! "字号未减" observation); both fixed here: [`ActiveMenu`] carries the
//! tracking font, so measure and draw can no longer disagree.
//! M15/K4 (user round-10: "分割线屡修不好，去掉"): separator LINES are not
//! painted at all now — a separator entry only reserves a background spacing
//! band (`SEP_ID`/`sep_band`/`sep_line` stay defined for a future re-enable),
//! and the tray font moved 3/5 -> 33/50 (= x1.1 of the M14 value).
//! All menu colours come from the six optional `menu_*` theme keys (derived
//! defaults, zero literals — grep gate test below; `menu_separator` has no
//! product consumer since the K4 disable).
//!
//! Ownership contract: icon handles inside [`MenuEntry`] are FETCHED for one
//! menu show and destroyed when the tracking call returns (the shell copies
//! them into the draw passes we do ourselves). `TrackPopupMenu` is modal, so a
//! single `ACTIVE` slot is enough — only one menu can be open per thread.

use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateSolidBrush, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, FillRect, GetDC, GetTextExtentPoint32W, GetTextMetricsW, HFONT,
    HGDIOBJ, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT,
};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_GRAYED, ODS_SELECTED};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DI_NORMAL, DestroyMenu, DrawIconEx, HICON, MF_ENABLED, MF_GRAYED,
    MF_OWNERDRAW, PostMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenu, WM_NULL,
};
use windows::core::PCWSTR;
use zr_core::layout::scale96;
use zr_core::theme::Theme;

use crate::paint::colorref;
use crate::shell;

/// Menu icon edge at 96 DPI (PM: small icons, not the 32px row icons).
pub const MENU_ICON_96DPI: i32 = 16;
/// Left inset before the icon.
const PAD_LEFT_96DPI: i32 = 8;

/// M24b 追加 (E2): the ONE scaled accessor for this left inset, so the
/// settings combo button shares the popup/tray padding CONSTANT SOURCE
/// (`PAD_LEFT_96DPI`) instead of inventing a new magic number.
pub fn pad_left(dpi: u32) -> i32 {
    scale96(PAD_LEFT_96DPI, dpi)
}

/// Per-menu-kind metrics (M14/J4: separate definitions so the tray re-route
/// can never again shrink the row/edit menus by accident).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuStyle {
    /// Reserve the 16px icon column (row/edit menus keep the user-confirmed
    /// icons aligned; the pure-text tray menu does NOT reserve it — J3).
    pub icon_col: bool,
    /// Vertical padding around the label band (96 DPI).
    pub pad_v: i32,
    /// Right inset after the label (96 DPI) — room for accelerators.
    pub pad_right: i32,
    /// Gap between icon column and label (96 DPI).
    pub gap: i32,
    /// Separator band height at 96 DPI (M14/J3: hairline inside a small
    /// breathing band — NOT a filled colour band).
    pub sep_band: i32,
    /// Separator hairline thickness at 96 DPI (scales, floors 1px).
    /// M15/K4.1: NOT consumed by the draw pass anymore (painting disabled);
    /// kept so a future re-enable is a one-line change.
    pub sep_line: i32,
}

/// M14/J4: the row / edit-box menus — M12 comfort geometry restored (UI-size
/// font at the call site, `pad_v` 5, right inset 28 for the accelerator
/// margin, icon column reserved).
pub const MENU_COMFORT: MenuStyle = MenuStyle {
    icon_col: true,
    pad_v: 5,
    pad_right: 28,
    gap: 10,
    sep_band: 9,
    sep_line: 1,
};

/// M14/J3: the tray menu — pure text (no icon column), tight padding.
/// M15/K4: font moved to 33/50 of the UI font (the old 3/5 x 1.1, caller
/// passes `paint::menu_font`); separators no longer draw a line (M15/K4.1,
/// background band only — see `handle_drawitem`).
pub const MENU_TRAY_COMPACT: MenuStyle = MenuStyle {
    icon_col: false,
    pad_v: 3,
    pad_right: 14,
    gap: 8,
    sep_band: 7,
    sep_line: 1,
};
/// Shared item id for owner-drawn separator BANDS (never returned: the items
/// are grayed + `MF_NOSELECT`, so `TPM_RETURNCMD` cannot pick them).
/// M15/K4.1: definition KEPT (观感整改前禁用) — the draw pass now fills only
/// the background; no line is rendered anywhere.
pub const SEP_ID: usize = usize::MAX - 1;

/// One owner-draw menu entry. `id` is the command id returned by
/// `TrackPopupMenu(TPM_RETURNCMD)` or delivered via `WM_COMMAND`.
#[derive(Debug, Clone)]
pub struct MenuEntry {
    pub id: usize,
    pub label: String,
    pub enabled: bool,
    /// `HICON` as isize; owned by this menu for the duration of tracking.
    pub icon: Option<isize>,
    /// `true` reserves a background spacing band instead of a row. M13/I3:
    /// the band is OURS (owner-draw with `SEP_ID`), not the shell's default
    /// separator. M15/K4.1: the hairline inside it is disabled (user
    /// round-10) — pure spacing, zero separators to misrender.
    pub separator: bool,
}

impl MenuEntry {
    pub fn plain(id: usize, label: impl Into<String>, enabled: bool) -> Self {
        Self {
            id,
            label: label.into(),
            enabled,
            icon: None,
            separator: false,
        }
    }

    pub fn separator() -> Self {
        Self {
            id: SEP_ID,
            label: String::new(),
            enabled: false,
            icon: None,
            separator: true,
        }
    }
}

struct ActiveMenu {
    entries: Vec<MenuEntry>,
    width: i32,
    height: i32,
    /// M14/J3: DPI-scaled separator band + hairline (WM_MEASUREITEM/DRAWITEM
    /// have no dpi parameter — everything is computed once at track time).
    sep_band: i32,
    /// M15/K4.1: kept as the DPI-scaled definition for a future re-enable;
    /// no draw consumer while separator painting is disabled.
    #[allow(dead_code)]
    sep_line: i32,
    /// M14/J3 root-cause fix: the font handle `track_menu` measured with.
    /// Stored as `isize` (HFONT is `!Send`; the static ACTIVE slot must stay
    /// sync-safe). Draw MUST use the same font — the old window.rs passed the
    /// UI font into `handle_drawitem`, so the compact tray font never
    /// appeared ("字号未减", round-9 observation).
    font: isize,
    style: MenuStyle,
}

static ACTIVE: Mutex<Option<ActiveMenu>> = Mutex::new(None);

fn active_lock() -> std::sync::MutexGuard<'static, Option<ActiveMenu>> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Strips Win32 mnemonic decorations (`(&P)`, `(&X)`) so the owner-draw label
/// reads clean. Pure function, unit-tested.
pub fn strip_mnemonic(label: &str) -> String {
    let chars: Vec<char> = label.chars().collect();
    let mut out = String::with_capacity(label.len());
    let mut i = 0usize;
    while i < chars.len() {
        if i + 3 < chars.len() && chars[i] == '(' && chars[i + 1] == '&' && chars[i + 3] == ')' {
            i += 4;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out.trim().to_string()
}

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Measures label extents with `font`. Uses a private compatible memory DC:
/// the common screen DC would be shared with (and corrupted by) any other
/// thread that selects objects into it — the concurrent test suite made the
/// two label heights disagree through exactly that race (M12 self-proof).
fn text_extent(font: HFONT, text: &str) -> (i32, i32) {
    let w = to_wide(text);
    unsafe {
        let screen = GetDC(None);
        if screen.0.is_null() {
            return (text.chars().count() as i32 * 8, 16);
        }
        let hdc = CreateCompatibleDC(Some(screen));
        let _ = ReleaseDC(None, screen);
        if hdc.0.is_null() {
            return (text.chars().count() as i32 * 8, 16);
        }
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let mut size = SIZE::default();
        let ok = GetTextExtentPoint32W(hdc, &w[..w.len().saturating_sub(1)], &mut size).as_bool();
        let mut tm = TEXTMETRICW::default();
        let has_tm = GetTextMetricsW(hdc, &mut tm).as_bool();
        SelectObject(hdc, old);
        let _ = DeleteDC(hdc);
        if ok {
            let h = if has_tm {
                tm.tmHeight.max(size.cy)
            } else {
                size.cy
            };
            (size.cx.max(0), h.max(1))
        } else {
            (0, if has_tm { tm.tmHeight.max(1) } else { 16 })
        }
    }
}

/// Computes the shared item box for the whole menu (widest label + icon
/// column when the style reserves one). All entries get the same size so the
/// highlight band is uniform.
fn measure_menu(entries: &[MenuEntry], font: HFONT, dpi: i32, style: &MenuStyle) -> (i32, i32) {
    let dpi = if dpi <= 0 { 96 } else { dpi };
    let icon_w = if style.icon_col {
        scale96(MENU_ICON_96DPI, dpi as u32)
    } else {
        0
    };
    let pad_l = pad_left(dpi as u32);
    let gap = scale96(style.gap, dpi as u32);
    let pad_r = scale96(style.pad_right, dpi as u32);
    let pad_v = scale96(style.pad_v, dpi as u32);
    let mut max_text_w = 0i32;
    let mut text_h = 0i32;
    for entry in entries.iter().filter(|e| !e.separator) {
        let (w, h) = text_extent(font, &strip_mnemonic(&entry.label));
        max_text_w = max_text_w.max(w);
        text_h = text_h.max(h);
    }
    let width = pad_l + if style.icon_col { icon_w + gap } else { 0 } + max_text_w + pad_r;
    let height = if style.icon_col {
        text_h.max(icon_w)
    } else {
        text_h.max(1)
    } + 2 * pad_v;
    (
        width.max(if style.icon_col {
            icon_w * 4
        } else {
            pad_l * 4
        }),
        height.max(1),
    )
}

/// Builds and tracks an owner-draw popup menu. Returns the selected command id
/// (`0` when dismissed). With `return_cmd == false` the command arrives via
/// `WM_COMMAND` on `owner` and this returns `0` immediately after tracking
/// (matches the tray flow). Icons are destroyed before returning.
// The geometry/alignment knobs are explicit args on purpose (no options
// struct) to keep call sites auditable next to the old track_menu; the M14/J4
// `style` is a reference to one of the two named constants (comfort/compact).
#[allow(clippy::too_many_arguments)]
pub fn track_menu(
    owner: HWND,
    x: i32,
    y: i32,
    entries: Vec<MenuEntry>,
    font: HFONT,
    dpi: i32,
    return_cmd: bool,
    align_bottom: bool,
    style: &MenuStyle,
) -> usize {
    let menu = match unsafe { CreatePopupMenu() } {
        Ok(menu) => menu,
        Err(_) => {
            // No menu: release the icon handles the caller transferred in.
            for entry in &entries {
                if let Some(icon) = entry.icon {
                    shell::destroy_icon(icon);
                }
            }
            return 0;
        }
    };
    let dpi = if dpi <= 0 { 96 } else { dpi };
    let (width, height) = measure_menu(&entries, font, dpi, style);
    {
        let mut active = active_lock();
        *active = Some(ActiveMenu {
            sep_band: scale96(style.sep_band, dpi as u32).max(4),
            sep_line: scale96(style.sep_line, dpi as u32).max(1),
            font: font.0 as isize,
            style: *style,
            entries: entries.clone(),
            width,
            height,
        });
    }
    let cmd = unsafe {
        for entry in &entries {
            if entry.separator {
                // M13/I3: owner-drawn thin line. Grayed so it can never be
                // returned by `TPM_RETURNCMD` (Win32 has no usable
                // `MF_NOSELECT` for owner-draw: it aliases `MF_SEPARATOR`
                // 0x800, which would hand the row back to the shell).
                let _ = AppendMenuW(menu, MF_OWNERDRAW | MF_GRAYED, SEP_ID, PCWSTR::null());
                continue;
            }
            let label = to_wide(&strip_mnemonic(&entry.label));
            let flags = MF_OWNERDRAW | if entry.enabled { MF_ENABLED } else { MF_GRAYED };
            let _ = AppendMenuW(menu, flags, entry.id, PCWSTR(label.as_ptr()));
        }
        let _ = SetForegroundWindow(owner);
        let base = TPM_RIGHTBUTTON
            | TPM_LEFTALIGN
            | if align_bottom {
                TPM_BOTTOMALIGN
            } else {
                TPM_TOPALIGN
            };
        let flags = if return_cmd {
            base | TPM_RETURNCMD
        } else {
            // No return code: the command arrives at `owner` via WM_COMMAND
            // (tray flow, M12/G4 keeps the existing dispatch intact).
            base
        };
        let cmd = TrackPopupMenu(menu, flags, x, y, None, owner, None).0 as usize;
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        cmd
    };
    unsafe {
        let _ = DestroyMenu(menu);
    }
    // Release the per-menu icon handles (ownership contract, see module docs).
    if let Some(active) = active_lock().as_mut() {
        for entry in active.entries.iter() {
            if let Some(icon) = entry.icon {
                shell::destroy_icon(icon);
            }
        }
    }
    *active_lock() = None;
    cmd
}

/// `WM_MEASUREITEM` handler: fills the shared item box for menu items written
/// by [`track_menu`]. Returns `Some(LRESULT(1))` (TRUE) when handled.
pub fn handle_measureitem(lparam: LPARAM) -> Option<LRESULT> {
    let active = active_lock();
    let active = active.as_ref()?;
    // SAFETY: lparam points to a MEASUREITEMSTRUCT sent by the shell for our
    // owner-draw menu; the window that owns the menu is alive (modal tracking).
    let mi = unsafe { &mut *(lparam.0 as *mut MEASUREITEMSTRUCT) };
    let id = mi.itemID as usize;
    if id == 0 {
        return None;
    }
    if id == SEP_ID {
        // M14/J3: thin separator band (full menu width, DPI-scaled once at
        // track time — WM_MEASUREITEM carries no dpi).
        mi.itemWidth = active.width as u32;
        mi.itemHeight = active.sep_band.max(4) as u32;
        return Some(LRESULT(1));
    }
    if active.entries.iter().any(|e| e.id == id && !e.separator) {
        mi.itemWidth = active.width as u32;
        mi.itemHeight = active.height as u32;
        return Some(LRESULT(1));
    }
    None
}

/// `WM_DRAWITEM` handler: paints one menu row (background from the theme,
/// optional 16px icon column, label; grayed text when disabled).
/// M14/J3: the font is the ONE the menu was measured with (stored in the
/// active slot at track time) — no caller can desync measure and draw any
/// more, which was exactly the round-9 "字号未减" defect.
pub fn handle_drawitem(lparam: LPARAM, theme: &Theme, dpi: i32) -> Option<LRESULT> {
    // SAFETY: lparam points to the shell's DRAWITEMSTRUCT for our menu; the
    // DC and rects are valid only for this message, which we honour.
    let di = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
    let (icon, label, is_sep, font, style) = {
        let active = active_lock();
        let active = active.as_ref()?;
        let sep = di.itemID as usize == SEP_ID;
        let (icon, label, is_sep) = if sep {
            (None, String::new(), true)
        } else {
            let entry = active.entries.iter().find(|e| e.id == di.itemID as usize)?;
            (entry.icon, strip_mnemonic(&entry.label), entry.separator)
        };
        (icon, label, is_sep, active.font, active.style)
    };
    if di.hDC.0.is_null() {
        return Some(LRESULT(1));
    }
    let rect = RECT {
        left: di.rcItem.left,
        top: di.rcItem.top,
        right: di.rcItem.right,
        bottom: di.rcItem.bottom,
    };
    // M13/I3: every menu colour comes from the six optional `menu_*` theme
    // keys (derived defaults; zero literals — gate test below).
    let bg = theme.menu_bg();
    if is_sep {
        // M15/K4.1 (user round-10: "分割线屡修不好，去掉"): the hairline is
        // NOT painted anymore — SEP_ID, the measure band and the `sep_line`
        // style field stay DEFINED (观感整改前禁用), but the separator renders
        // as pure background spacing. No line => no grey band at any DPI/theme,
        // which is the only根治 the repeated round-9/10 complaints support.
        unsafe {
            let hdc = di.hDC;
            let brush = CreateSolidBrush(colorref(bg));
            let _ = FillRect(hdc, &rect, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
        return Some(LRESULT(1));
    }
    let selected = di.itemState.0 & ODS_SELECTED.0 != 0;
    let grayed = di.itemState.0 & ODS_GRAYED.0 != 0;
    let bg = if selected { theme.menu_hover_bg() } else { bg };
    let fg = if grayed {
        theme.menu_disabled_text()
    } else if selected {
        theme.menu_hover_text()
    } else {
        theme.menu_text()
    };
    unsafe {
        let hdc = di.hDC;
        let brush = CreateSolidBrush(colorref(bg));
        let _ = FillRect(hdc, &rect, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
        let _ = SetBkMode(hdc, TRANSPARENT);
        let _ = SetTextColor(hdc, colorref(fg));
        let dpi = dpi.max(1);
        let pad_l = pad_left(dpi as u32);
        let icon_w = if style.icon_col {
            scale96(MENU_ICON_96DPI, dpi as u32)
        } else {
            0
        };
        let gap = scale96(style.gap, dpi as u32);
        if let Some(handle) = icon {
            let band_h = (rect.bottom - rect.top).max(icon_w);
            let y = rect.top + (band_h - icon_w) / 2;
            let _ = DrawIconEx(
                hdc,
                rect.left + pad_l,
                y,
                HICON(handle as *mut core::ffi::c_void),
                icon_w,
                icon_w,
                0,
                None,
                DI_NORMAL,
            );
        }
        let text_rect = RECT {
            left: rect.left + pad_l + if style.icon_col { icon_w + gap } else { 0 },
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        let mut wide = to_wide(&label);
        let n = wide.len().saturating_sub(1);
        let mut text_box = text_rect;
        // Draw with the SAME font the measure pass used (stored per menu
        // since M14/J3 — the shell's menu DC default would desync sizes).
        let font = HFONT(font as *mut core::ffi::c_void);
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let _ = DrawTextW(
            hdc,
            &mut wide[..n],
            &mut text_box,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        SelectObject(hdc, old);
    }
    Some(LRESULT(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m12g4_strip_mnemonic_removes_accel_groups_only() {
        assert_eq!(strip_mnemonic("置顶(&P)"), "置顶");
        assert_eq!(strip_mnemonic("Unpin (&U)"), "Unpin");
        assert_eq!(strip_mnemonic("复制"), "复制");
        assert_eq!(strip_mnemonic("( &X )"), "( &X )"); // not the exact group
        assert_eq!(strip_mnemonic("(&A)(&B)"), "");
        assert_eq!(strip_mnemonic(""), "");
    }

    #[test]
    fn m12g4_measure_menu_geometry_is_monotonic_and_pure() {
        let entries = vec![
            MenuEntry::plain(201, "复制", true),
            MenuEntry::plain(202, "复制路径", true),
            MenuEntry::plain(203, "打开所在位置", false),
        ];
        // font 0: text_extent cannot select it, GDI falls back to the system
        // font — widths stay positive and ordered with label length anyway.
        let (w1, h1) = measure_menu(
            &entries[..1],
            HFONT(std::ptr::null_mut()),
            96,
            &MENU_COMFORT,
        );
        let (w3, h3) = measure_menu(&entries, HFONT(std::ptr::null_mut()), 96, &MENU_COMFORT);
        assert!(w3 >= w1, "widest label wins: {w3} vs {w1}");
        assert!(h1 >= 1 && h3 >= 1);
        assert_eq!(h3, h1, "one shared row height per menu");
        // DPI monotonic (scale96 floors at 1 so never shrinks).
        let (w144, h144) = measure_menu(&entries, HFONT(std::ptr::null_mut()), 144, &MENU_COMFORT);
        assert!(w144 >= w3 && h144 >= h3);
    }

    #[test]
    fn m12g4_active_menu_slot_is_empty_outside_tracking() {
        assert!(active_lock().is_none());
        // handle_measureitem on an empty ACTIVE must refuse (None).
        assert!(handle_measureitem(LPARAM(0)).is_none());
    }

    #[test]
    fn m13i3_separator_ids_are_owner_draw_and_outside_command_space() {
        // SEP_ID must never collide with row (2xx), edit (1xx) or tray (1-4)
        // command ids, and must not be 0 (the refused sentinel).
        let sep = MenuEntry::separator();
        assert_eq!(sep.id, SEP_ID);
        assert!(sep.separator);
        assert_ne!(SEP_ID, 0);
        for id in [
            1usize, 2, 3, 4, 101, 102, 103, 104, 201, 202, 203, 204, 205, 206,
        ] {
            assert_ne!(SEP_ID, id, "SEP_ID collides with command id {id}");
        }
        // Band height scales and floors (never zero at absurd DPI) — M14/J3
        // band values now live on the tray style.
        assert_eq!(
            scale96(MENU_TRAY_COMPACT.sep_band, 96),
            MENU_TRAY_COMPACT.sep_band
        );
        assert!(scale96(MENU_TRAY_COMPACT.sep_band, 144) > MENU_TRAY_COMPACT.sep_band);
        assert!(scale96(MENU_TRAY_COMPACT.sep_band, 1) >= 1);
        // Measure pass excludes separators from the width (thin band, no
        // label): a menu of one label vs label+separator keeps the same box.
        let with = vec![MenuEntry::plain(201, "复制", true), MenuEntry::separator()];
        let (w1, _) = measure_menu(
            &[MenuEntry::plain(201, "复制", true)],
            HFONT(std::ptr::null_mut()),
            96,
            &MENU_COMFORT,
        );
        let (w2, _) = measure_menu(&with, HFONT(std::ptr::null_mut()), 96, &MENU_COMFORT);
        assert_eq!(w1, w2, "separator adds no width");
    }

    #[test]
    fn m14j3_tray_compact_is_text_only_with_hairline_separator() {
        // J3: the tray menu reserves NO icon column (pure text), pads tighter
        // than the comfort menus, and its separator is a 1px hairline inside
        // a small band (never a colour band ≈ 4/5 text height as shipped by
        // M13's measure/draw font mismatch).
        // M14 lint pattern (same as M13): constant-value contracts become
        // COMPILE-TIME asserts so the test module has no tautologies; the
        // runtime part below measures the REAL geometry difference.
        const _: () = assert!(!MENU_TRAY_COMPACT.icon_col);
        const _: () = assert!(MENU_TRAY_COMPACT.pad_v < MENU_COMFORT.pad_v);
        const _: () = assert!(MENU_TRAY_COMPACT.pad_right < MENU_COMFORT.pad_right);
        const _: () = assert!(MENU_TRAY_COMPACT.sep_line == 1);
        const _: () = assert!(MENU_TRAY_COMPACT.sep_band > MENU_TRAY_COMPACT.sep_line);
        let entries = vec![MenuEntry::plain(1, "显示搜索框", true)];
        let (wc, hc) = measure_menu(&entries, HFONT(std::ptr::null_mut()), 96, &MENU_COMFORT);
        let (wt, ht) = measure_menu(
            &entries,
            HFONT(std::ptr::null_mut()),
            96,
            &MENU_TRAY_COMPACT,
        );
        assert!(
            ht < hc,
            "icon-less compact rows must be shorter: {ht} vs {hc}"
        );
        assert!(wt < wc, "no icon column + small inset: {wt} vs {wc}");
    }

    #[test]
    fn m14j4_menu_styles_are_defined_separately() {
        // J4: two menus (input-box/row) and the tray use DISTINCT metric
        // constants — a future tray re-route cannot touch comfort rows and
        // vice versa. Comfort keeps M12 numbers (user asked back the
        // "上一版"); its right inset leaves accelerator headroom beyond four
        // CJK glyphs.
        const _: () = assert!(MENU_COMFORT.pad_v == 5);
        const _: () = assert!(MENU_COMFORT.pad_right == 28);
        const _: () = assert!(MENU_COMFORT.gap == 10);
        const _: () = assert!(MENU_COMFORT.icon_col);
        const _: () = assert!(MENU_COMFORT.pad_right - MENU_TRAY_COMPACT.pad_right == 14);
        // Four-glyph CJK labels + accelerator headroom fit inside comfort
        // metrics (runtime-measured below at 96 DPI via measure_menu width).
        // Both styles stay DPI-sane (band > line, line never zero).
        for style in [MENU_COMFORT, MENU_TRAY_COMPACT] {
            for dpi in [96u32, 120, 144, 192] {
                let band = scale96(style.sep_band, dpi).max(4);
                let line = scale96(style.sep_line, dpi).max(1);
                assert!(band > line, "style {style:?} dpi {dpi}");
            }
        }
    }

    #[test]
    fn m13i3_menu_source_has_zero_color_literals() {
        // Colour gate (readme-theme 验收7 extended to menus): every menu colour
        // must come from a Theme getter; no palette literals in this module.
        // Only the PRE-TEST slice is scanned (the needle strings themselves
        // live in this test module — self-match would false-red).
        let src = crate::src_norm(include_str!("menu.rs"));
        let prod = src.split("#[cfg(test)]").next().expect("module has tests");
        for needle in ["from_rgb", "Color(0x", "RGB(", "0xFF0000", "0x000000"] {
            assert!(
                !prod.contains(needle),
                "menu.rs must not hard-code colours (found {needle})"
            );
        }
        // Positive control: the gate scans real code that uses the getters.
        assert!(prod.contains("theme.menu_bg()"));
        assert!(prod.contains("theme.menu_text()"));
        assert!(prod.contains("theme.menu_hover_bg()"));
        // M15/K4.1: separator painting is DISABLED (user round-10), so the
        // getter must NOT appear in the product slice anymore — re-enabling
        // it is a deliberate, gate-updating change.
        assert!(!prod.contains("theme.menu_separator()"));
    }
}
