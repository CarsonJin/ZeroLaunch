//! GDI double-buffered painting for the popup: themed border, tinted input
//! surface, separator, virtualized rows with match highlighting, scrollbar and
//! inline status text.
//!
//! Colour literals never appear here: every colour is read from or derived
//! from [`Theme`] (verified by the docs check in `readme-theme.md`).

use windows::Win32::Foundation::{RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BeginPath, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DeleteDC,
    DeleteObject, EndPath, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, FillRect, FrameRect,
    GRADIENT_FILL_RECT_H, GRADIENT_RECT, GetDC, GetStockObject, GetTextExtentPoint32W,
    GetTextMetricsW, GradientFill, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, NULL_PEN,
    OUT_DEFAULT_PRECIS, PathToRegion, ReleaseDC, RoundRect, SRCCOPY, SelectClipRgn, SelectObject,
    SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT, TRIVERTEX, TextOutW,
};
use windows::core::PCWSTR;
use zr_core::platform::ScreenRect;
use zr_core::search::rank::RankedRow;
use zr_core::theme::{Color, Theme};

use crate::listview::{ListState, PopupFrame, ScrollbarHit, ScrollbarLayout};

/// Border thickness (physical pixels; scales lightly with DPI elsewhere).
pub const BORDER_THICKNESS: i32 = 2;

/// DPI-scaled border thickness used by both rendering and hit testing.
pub fn border_width(dpi: i32) -> i32 {
    let dpi = if dpi <= 0 { 96 } else { dpi };
    (BORDER_THICKNESS * dpi / 96).max(1)
}

/// Converts a theme colour (`0xRRGGBB`) into a GDI `COLORREF`.
pub fn colorref(color: Color) -> windows::Win32::Foundation::COLORREF {
    windows::Win32::Foundation::COLORREF(
        color.r() as u32 | ((color.g() as u32) << 8) | ((color.b() as u32) << 16),
    )
}

/// Sorted, merged, non-overlapping highlight runs `(start_char, len_chars)`.
pub fn highlight_runs(text: &str, highlights: &[usize]) -> Vec<(usize, usize)> {
    let char_count = text.chars().count();
    let mut points: Vec<usize> = highlights
        .iter()
        .copied()
        .filter(|&i| i < char_count)
        .collect();
    points.sort_unstable();
    points.dedup();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for idx in points {
        if let Some(last) = runs.last_mut()
            && last.0 + last.1 == idx
        {
            last.1 += 1;
            continue;
        }
        runs.push((idx, 1));
    }
    runs
}

/// Splits `[0, kept_chars)` into alternating `(start, end, highlighted)`
/// segments for drawing text with highlighted match runs.
pub fn text_segments(kept_chars: usize, runs: &[(usize, usize)]) -> Vec<(usize, usize, bool)> {
    let mut segments = Vec::new();
    let mut cursor = 0usize;
    for &(start, len) in runs {
        if start >= kept_chars || len == 0 {
            continue;
        }
        let end = (start + len).min(kept_chars);
        if start > cursor {
            segments.push((cursor, start, false));
        }
        if end > start {
            segments.push((start, end, true));
        }
        cursor = end;
    }
    if cursor < kept_chars {
        segments.push((cursor, kept_chars, false));
    }
    segments
}

/// Shared horizontal padding (physical pixels) for the input EDIT and result
/// rows. Derived from `row_h` so the typed text and row titles share one left
/// edge even when `ui.row_height` differs from `ui.box_height`; when
/// `row_height == 0` layout falls back to `box_height` (same value). Result
/// rows and the INPUT both call this helper instead of deriving their own
/// padding from different heights.
pub fn horizontal_padding(row_h: i32) -> i32 {
    (row_h / 4).clamp(8, 28)
}

/// Computes the popup frame `(screen_x, screen_y, width, height)` from the
/// work area and a layout box rectangle offset inside it.
pub fn frame_rect(
    work: ScreenRect,
    box_x: i32,
    box_y: i32,
    box_w: i32,
    box_h: i32,
) -> (i32, i32, i32, i32) {
    (
        work.left + box_x,
        work.top + box_y,
        box_w.max(1),
        box_h.max(1),
    )
}

/// HTML-like escaping is not needed, but Windows edit cue banners and menus
/// reject some bare ampersands; labels already carry `(&A)` accelerators.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

struct BackBuffer {
    hdc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    width: i32,
    height: i32,
}

impl BackBuffer {
    fn release(&mut self) {
        if !self.bitmap.0.is_null() {
            unsafe {
                SelectObject(self.hdc, self.old);
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
                let _ = DeleteDC(self.hdc);
            }
        }
        self.bitmap = HBITMAP::default();
        self.hdc = HDC::default();
        self.old = HGDIOBJ::default();
        self.width = 0;
        self.height = 0;
    }

    fn ensure(&mut self, width: i32, height: i32) -> bool {
        if width <= 0 || height <= 0 {
            return false;
        }
        if !self.bitmap.0.is_null() && self.width == width && self.height == height {
            return true;
        }
        // Delete the previous bitmap only after selecting the old one back.
        self.release();
        unsafe {
            let screen = GetDC(None);
            if screen.0.is_null() {
                return false;
            }
            let hdc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let _ = ReleaseDC(None, screen);
            if hdc.0.is_null() || bitmap.0.is_null() {
                if !bitmap.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(bitmap.0));
                }
                if !hdc.0.is_null() {
                    let _ = DeleteDC(hdc);
                }
                return false;
            }
            let old = SelectObject(hdc, HGDIOBJ(bitmap.0));
            self.hdc = hdc;
            self.bitmap = bitmap;
            self.old = old;
            self.width = width;
            self.height = height;
        }
        true
    }
}

struct Fonts {
    ui: HFONT,
    title: HFONT,
    small: HFONT,
    /// M12/G2: path (second line) font, derived from `ui.font_size`.
    /// Band split is strictly name:path = 2:1; a LITERAL 2:1 font pair would
    /// put the path line at 8px at 96 DPI (unreadable), so the path font is
    /// `font_px * 2/3` floored at 11px — declared deviation (PM seq 109).
    path: HFONT,
    /// M13/I3: compact owner-draw menu font, ~3/5 of the UI size (PM asked
    /// "字号≈当前 3/5"); floored at 12px for CJK readability (same reasoning
    /// as the path font — declared in readme-theme).
    menu: HFONT,
}

/// M13/I3: menu font size derived from the (already DPI-scaled) UI font.
/// M14/J3 (user round-9: "字号未减"): the true 3/5 with a floor of 9px —
/// M13's floor 12 swallowed the reduction at common sizes (18 -> 12 = 2/3).
/// M15/K4.2 (user round-10: 托盘字再大一点): 3/5 * 1.1 = 33/50, floor 9 kept
/// (floored cases are not multiplied — declared). Pixel values @ default
/// `font_size = 18`: 96 DPI 18 -> 11, 120 DPI 22 -> 14, 144 DPI 27 -> 17,
/// 192 DPI 36 -> 23 (docs/readme-theme 落纸).
pub fn menu_font_px(font_px: i32) -> i32 {
    (font_px.max(8) * 33 / 50).max(9)
}

/// M14/J8 (user round-9): transparent breathing gap between the input band
/// and the candidate area AND between adjacent rows (≈2px @96 DPI, scales).
/// `ui.row_height` KEEPS its band-pitch semantics (task book: row_height 仍
/// 为带高): painting insets every row band by this gap, hit-testing and the
/// scrollbar track consume the SAME value so surfaces never desync.
pub const ROW_GAP_96DPI: i32 = 2;

pub fn row_gap(dpi: i32) -> i32 {
    zr_core::layout::scale96(ROW_GAP_96DPI, dpi.max(1) as u32).max(1)
}

/// M26/B1+B2: single source for the UI corner radius (logical px @96 DPI),
/// shared by the rounded selection band and the scrollbar thumb capsule.
/// Only `corner_radius` may read it (gated in `m26_appearance_source_gates`).
pub const CORNER_RADIUS_LOGICAL: i32 = 8;

/// M26: DPI-scaled corner radius (never below 1). The one funnel from the
/// constant to pixels — same precedent as `row_gap` for gaps.
pub fn corner_radius(dpi: i32) -> i32 {
    zr_core::layout::scale96(CORNER_RADIUS_LOGICAL, dpi.max(1) as u32)
}

/// Visible band of result row `index`: `(top, height)` inside the pitch grid.
/// `base` is the first possible row top (margin + box height). Row 0 starts
/// one gap BELOW the box (J8 "搜索框与候选区之间"), each strip is `pitch -
/// gap` tall so adjacent pinned backgrounds never merge into one block.
/// Bottom edges stay on the old grid (`base + (index+1)*pitch`) — the window
/// height, scroll anchoring and NCHITTEST bounds are unchanged.
pub fn row_band(base: i32, gap: i32, index: i32, pitch: i32) -> (i32, i32) {
    // `top` matches the hit-test rule (`y < base + gap` is no row); the
    // strip floors at 1px for degenerate `pitch <= gap` inputs.
    let gap = gap.max(0);
    (base + gap + index * pitch, (pitch - gap).max(1))
}

/// The band the NAME line occupies (M14/J2): with a subtitle the M12 2:1
/// split stays untouched; a row WITHOUT subtitle text centres the main line
/// in the FULL strip instead of reserving the empty path band.
pub fn name_line_band(row_top: i32, row_h: i32, has_subtitle: bool) -> (i32, i32) {
    if has_subtitle {
        let bands = two_line_bands(row_top, row_h);
        (bands.name_top, bands.name_height)
    } else {
        // M14/J2: no path line to reserve — the whole strip belongs to the
        // name, so the caller's `band_center_offset` centres it vertically.
        (row_top, row_h.max(1))
    }
}

/// M12/G2: second-line font size derived from the (already DPI-scaled) UI font.
pub fn path_font_px(font_px: i32) -> i32 {
    (font_px.max(8) * 2 / 3).max(11)
}

impl Fonts {
    fn create(font_px: i32) -> Self {
        let face: Vec<u16> = "Segoe UI"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let px = font_px.max(8);
        let small_px = (px - 4).max(10);
        unsafe {
            let make = |height: i32, weight: i32| -> HFONT {
                CreateFontW(
                    -height,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
                    PCWSTR(face.as_ptr()),
                )
            };
            Self {
                ui: make(px, FW_NORMAL.0 as i32),
                title: make(px, FW_SEMIBOLD.0 as i32),
                small: make(small_px, FW_NORMAL.0 as i32),
                path: make(path_font_px(px), FW_NORMAL.0 as i32),
                menu: make(menu_font_px(px), FW_NORMAL.0 as i32),
            }
        }
    }

    fn delete(&mut self) {
        unsafe {
            for font in [self.ui, self.title, self.small, self.path, self.menu] {
                if !font.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
            }
        }
        self.ui = HFONT::default();
        self.title = HFONT::default();
        self.small = HFONT::default();
        self.path = HFONT::default();
        self.menu = HFONT::default();
    }
}

struct Brushes {
    background: HBRUSH,
    input_background: HBRUSH,
    border: HBRUSH,
    active_border: HBRUSH,
    separator: HBRUSH,
    selected_background: HBRUSH,
    pinned_background: HBRUSH,
    scrollbar_track: HBRUSH,
    scrollbar_thumb: HBRUSH,
    /// M8/C1: hover state colour for the thumb (theme-derived optional key).
    scrollbar_hover: HBRUSH,
    /// M13/I2.3: placeholder fill for not-yet-extracted row icons (derived
    /// from the optional `icon_background` key — zero literals).
    icon_placeholder: HBRUSH,
}

impl Brushes {
    fn create(theme: &Theme) -> Self {
        unsafe {
            let make = |color: Color| CreateSolidBrush(colorref(color));
            let track = Theme::blend(theme.background, theme.scrollbar, 0.30);
            Self {
                background: make(theme.background),
                input_background: make(theme.input_background()),
                border: make(theme.border),
                active_border: make(theme.active_border()),
                separator: make(theme.separator()),
                selected_background: make(theme.selected_background),
                pinned_background: make(theme.pinned_background()),
                scrollbar_track: make(track),
                scrollbar_thumb: make(theme.scrollbar),
                scrollbar_hover: make(theme.scrollbar_hover()),
                icon_placeholder: make(theme.icon_background()),
            }
        }
    }

    fn delete(&mut self) {
        unsafe {
            for brush in [
                self.background,
                self.input_background,
                self.border,
                self.active_border,
                self.separator,
                self.selected_background,
                self.pinned_background,
                self.scrollbar_track,
                self.scrollbar_thumb,
                self.scrollbar_hover,
                self.icon_placeholder,
            ] {
                if !brush.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                }
            }
        }
        self.background = HBRUSH::default();
        self.input_background = HBRUSH::default();
        self.border = HBRUSH::default();
        self.active_border = HBRUSH::default();
        self.separator = HBRUSH::default();
        self.selected_background = HBRUSH::default();
        self.pinned_background = HBRUSH::default();
        self.scrollbar_track = HBRUSH::default();
        self.scrollbar_thumb = HBRUSH::default();
        self.scrollbar_hover = HBRUSH::default();
        self.icon_placeholder = HBRUSH::default();
    }
}

/// Reserved leading slot (phase-2 row icons) at the left of a result row.
/// Phase 1 always uses width 0 ([`NoIcons`]), so the text-only layout is
/// unchanged and no icon resource is loaded or allocated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LeadingSlot {
    /// Device-pixel width reserved before the row text.
    pub width: i32,
}

/// Pluggable row-leading provider (the extension point for phase-2 icons).
///
/// The renderer only calls [`IconProvider::leading_slot`] for layout and
/// [`IconProvider::draw_leading`] when the returned slot has a positive width.
/// [`NoIcons`] returns 0 and draws nothing, keeping phase 1 pure text with zero
/// icon cost; a future icon cache can implement this trait without touching
/// the row renderer.
pub trait IconProvider {
    /// Leading slot to reserve for `row` (device pixels).
    fn leading_slot(&self, _row: &RankedRow, _dpi: u32) -> LeadingSlot {
        LeadingSlot::default()
    }

    /// Draws optional content inside the reserved slot (default no-op).
    fn draw_leading(&self, _hdc: HDC, _slot: RECT, _row: &RankedRow, _selected: bool) {}
}

/// Phase-1 provider: no icons, no leading slot, zero overhead.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoIcons;

impl IconProvider for NoIcons {}

/// Static instance usable as `&paint::NO_ICONS` in [`PaintInput`].
pub static NO_ICONS: NoIcons = NoIcons;

/// Horizontal layout of one result row: padding + optional leading slot + text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowLayout {
    /// Clamped leading slot actually reserved (width 0 in phase 1).
    pub leading: LeadingSlot,
    /// Left edge of the text area (after the leading slot).
    pub text_left: i32,
    /// Right edge of the text area (before right padding / scrollbar).
    pub text_right: i32,
}

impl RowLayout {
    /// Computes the row layout for `row_left..=row_right` with horizontal padding
    /// `pad_x` and the provider's requested leading slot. The slot is clamped to
    /// the available text width so a future provider can never push text out.
    pub fn compute(row_left: i32, row_right: i32, pad_x: i32, leading: LeadingSlot) -> Self {
        let base_left = row_left + pad_x;
        let text_right = row_right - pad_x;
        let max_slot = (text_right - base_left).max(0);
        let width = leading.width.max(0).min(max_slot);
        Self {
            leading: LeadingSlot { width },
            text_left: base_left + width,
            text_right,
        }
    }

    /// Leading slot rectangle when the slot has positive width.
    pub fn leading_rect(&self, row_top: i32, row_bottom: i32) -> Option<RECT> {
        if self.leading.width <= 0 {
            return None;
        }
        Some(RECT {
            left: self.text_left - self.leading.width,
            top: row_top,
            right: self.text_left,
            bottom: row_bottom,
        })
    }
}

/// M12/G2: vertical bands of the two-line row (Wox-style): the name band and
/// the path band share the row, split `2:1` after inner padding. Pure math ->
/// unit-testable without GDI. `retired` the M7 two-column geometry
/// (`NAME_COLUMN_RATIO` / `two_column_layout` are deleted).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TwoLineBands {
    pub name_top: i32,
    pub name_height: i32,
    pub path_top: i32,
    pub path_height: i32,
}

/// Computes the two-line bands for a row of height `row_h` at `row_top`.
/// Degenerate rows (height < 2 bands of 1px) still return positive bands so
/// the renderer never receives a zero/negative rect.
pub fn two_line_bands(row_top: i32, row_h: i32) -> TwoLineBands {
    let inner_pad = (row_h / 12).max(1);
    let avail = (row_h - 2 * inner_pad).max(2);
    let name_height = (avail * 2 / 3).max(1);
    let path_height = (avail - name_height).max(1);
    TwoLineBands {
        name_top: row_top + inner_pad,
        name_height,
        path_top: row_top + inner_pad + name_height,
        path_height,
    }
}

/// Inputs for one paint pass.
pub struct PaintInput<'a> {
    pub theme: &'a Theme,
    pub active: bool,
    pub box_h: i32,
    pub row_h: i32,
    pub width: i32,
    pub height: i32,
    pub font_px: i32,
    pub dpi: u32,
    /// M12/G1: inner margin ring (physical px, >= 0). All surfaces are inset
    /// by it; the ring itself is the draggable HTCAPTION band (see window).
    pub margin: i32,
    pub rows: &'a [RankedRow],
    pub list: &'a ListState,
    pub status: Option<&'a str>,
    pub show_scrollbar: bool,
    /// M8/C1: which scrollbar strip part the pointer is over (hover feedback).
    pub scrollbar_hover: Option<ScrollbarHit>,
    /// Phase-2 icon extension point; phase 1 passes `&NO_ICONS`.
    pub icons: &'a dyn IconProvider,
}

/// What one paint pass drew (used by the debug draw log and probes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PaintStats {
    pub rows_drawn: usize,
    pub first_row: usize,
    pub last_row: usize,
    pub scrollbar: bool,
    pub width: i32,
    pub height: i32,
}

/// Cached GDI resources owned by the window (must be freed on destroy).
pub struct PaintResources {
    theme: Option<Theme>,
    dpi: u32,
    font_px: i32,
    fonts: Option<Fonts>,
    brushes: Option<Brushes>,
    back: BackBuffer,
}

impl Default for PaintResources {
    fn default() -> Self {
        Self::new()
    }
}

impl PaintResources {
    pub fn new() -> Self {
        Self {
            theme: None,
            dpi: 0,
            font_px: 0,
            fonts: None,
            brushes: None,
            back: BackBuffer {
                hdc: HDC::default(),
                bitmap: HBITMAP::default(),
                old: HGDIOBJ::default(),
                width: 0,
                height: 0,
            },
        }
    }

    /// Recreates fonts/brushes when the theme, DPI or font size changed.
    /// Returns `true` when fonts were recreated (the caller must re-send
    /// `WM_SETFONT` to the EDIT control after detaching the old font).
    pub fn sync(&mut self, theme: &Theme, dpi: u32, font_px: i32) -> bool {
        let dpi = if dpi == 0 { 96 } else { dpi };
        if self.theme.as_ref() == Some(theme) && self.dpi == dpi && self.font_px == font_px {
            return false;
        }
        let theme_changed = self.theme.as_ref() != Some(theme);
        let font_changed = self.font_px != font_px;
        if theme_changed || font_changed {
            // Fonts are selected by the EDIT control as well; the caller is
            // expected to have detached the old font before syncing.
            self.release_back_buffer();
        }
        if font_changed || self.fonts.is_none() {
            if let Some(mut old) = self.fonts.take() {
                old.delete();
            }
            self.fonts = Some(Fonts::create(font_px));
        }
        if theme_changed || self.brushes.is_none() {
            if let Some(mut old) = self.brushes.take() {
                old.delete();
            }
            self.brushes = Some(Brushes::create(theme));
        }
        self.theme = Some(*theme);
        self.dpi = dpi;
        self.font_px = font_px;
        theme_changed || font_changed
    }

    pub fn input_brush(&self) -> HBRUSH {
        self.brushes
            .as_ref()
            .map(|b| b.input_background)
            .unwrap_or_default()
    }

    pub fn edit_font(&self) -> HFONT {
        self.fonts.as_ref().map(|f| f.ui).unwrap_or_default()
    }

    /// M13/I3: compact font for owner-draw menus (row/edit/tray).
    pub fn menu_font(&self) -> HFONT {
        self.fonts.as_ref().map(|f| f.menu).unwrap_or_default()
    }

    /// M13/I2.3: theme-derived brush for not-yet-ready icon placeholders.
    pub fn icon_placeholder_brush(&self) -> HBRUSH {
        self.brushes
            .as_ref()
            .map(|b| b.icon_placeholder)
            .unwrap_or_default()
    }

    /// Releases the off-screen bitmap (called on hide so the hidden popup
    /// keeps no large GDI surface alive).
    pub fn release_back_buffer(&mut self) {
        self.back.release();
    }

    /// Releases every GDI resource. Deletion order: back buffer first (old
    /// bitmap selected back), then fonts, then brushes.
    pub fn cleanup(&mut self) {
        self.release_back_buffer();
        if let Some(mut fonts) = self.fonts.take() {
            fonts.delete();
        }
        if let Some(mut brushes) = self.brushes.take() {
            brushes.delete();
        }
        self.theme = None;
    }

    /// Measures `text` in pixels with the small (subtitle/status) font using a
    /// temporary screen DC (no cached DC leak).
    pub fn measure_small(&self, text: &str) -> i32 {
        let Some(fonts) = self.fonts.as_ref() else {
            return text.chars().count() as i32 * 8;
        };
        let w = wide(text);
        unsafe {
            let hdc = GetDC(None);
            if hdc.0.is_null() {
                return 0;
            }
            let old = SelectObject(hdc, HGDIOBJ(fonts.small.0));
            let mut size = SIZE::default();
            let ok =
                GetTextExtentPoint32W(hdc, &w[..w.len().saturating_sub(1)], &mut size).as_bool();
            SelectObject(hdc, old);
            let _ = ReleaseDC(None, hdc);
            if ok { size.cx.max(0) } else { 0 }
        }
    }

    /// Full paint pass. Renders into an off-screen bitmap and BitBlts it to
    /// `target`. Returns what was drawn.
    pub fn render(&mut self, target: HDC, input: &PaintInput<'_>) -> PaintStats {
        let mut stats = PaintStats {
            width: input.width,
            height: input.height,
            ..PaintStats::default()
        };
        if input.width <= 0 || input.height <= 0 {
            return stats;
        }
        if !self.back.ensure(input.width, input.height) {
            return stats;
        }
        let (Some(fonts), Some(brushes)) = (self.fonts.as_ref(), self.brushes.as_ref()) else {
            return stats;
        };
        let hdc = self.back.hdc;
        let width = input.width;
        let height = input.height;
        let box_h = input.box_h.min(height);
        let theme = input.theme;
        let dpi = if input.dpi == 0 { 96 } else { input.dpi };
        let border = (BORDER_THICKNESS * dpi as i32 / 96).max(1);
        let pad_x = horizontal_padding(input.row_h);
        // M12/G1: clamp the ring so surfaces never invert in degenerate sizes.
        let m = input
            .margin
            .max(0)
            .min((width / 2).max(0))
            .min((height / 2).max(0));

        unsafe {
            let _ = SetBkMode(hdc, TRANSPARENT);

            // 1. Full background (also paints the margin ring band).
            let full = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            FillRect(hdc, &full, brushes.background);

            // 2. Input/title surface, inset by the margin ring (M12/G1).
            let input_rect = RECT {
                left: m,
                top: m,
                right: (width - m).max(m),
                bottom: (m + box_h).min(height - m).max(m),
            };
            FillRect(hdc, &input_rect, brushes.input_background);

            // 3. Separator between input area and results.
            if height > box_h + 2 * m {
                let sep = RECT {
                    left: m + border,
                    top: m + box_h - border.max(1),
                    right: width - m - border,
                    bottom: m + box_h,
                };
                FillRect(hdc, &sep, brushes.separator);
            }

            // 4. Rows (virtualized: only the visible range is drawn).
            let band_left = m;
            let band_right = width - m;
            // M14/J8: one source of truth for the row band gap — painting,
            // hit-testing (window/listview) and the scrollbar frame share it.
            let row_gap = row_gap(dpi as i32);
            let base = m + box_h;
            let scrollbar_layout = input.list.scrollbar_layout(&PopupFrame {
                width,
                border,
                box_height: box_h,
                height,
                row_height: input.row_h,
                row_gap,
                dpi: dpi as i32,
                margin: m,
                show_scrollbar: input.show_scrollbar,
            });
            let scrollbar_w = scrollbar_layout
                .as_ref()
                .map(|layout| layout.width)
                .unwrap_or(0);
            let row_right = band_right - if scrollbar_w > 0 { scrollbar_w + 2 } else { 0 };
            let range = input.list.visible_range();
            stats.first_row = range.start;
            stats.last_row = range.end;
            for (offset, index) in range.clone().enumerate() {
                let (band_top, band_h) = row_band(base, row_gap, offset as i32, input.row_h);
                if band_top >= height {
                    break;
                }
                let row = &input.rows[index];
                let selected = index == input.list.selected;
                let row_rect = RECT {
                    left: band_left,
                    top: band_top,
                    right: band_right,
                    bottom: (band_top + band_h).min(height),
                };
                if selected {
                    // M26/B1+B3: rounded band + light horizontal fade
                    // (highlight -> background), radius from the one source.
                    fill_selected_band(
                        hdc,
                        &row_rect,
                        brushes.selected_background,
                        theme.selected_background,
                        theme.background,
                        corner_radius(dpi as i32),
                    );
                } else if row.pinned {
                    // M7/T3: pinned rows carry a subtle theme-derived tint.
                    FillRect(hdc, &row_rect, brushes.pinned_background);
                }
                let title_color = if selected {
                    theme.selected_text
                } else {
                    theme.normal_text
                };
                let subtitle_color = if selected {
                    theme.selected_text
                } else {
                    theme.secondary_text
                };
                let highlight_color = if selected {
                    theme.selected_text
                } else {
                    theme.highlight_match
                };
                let layout = RowLayout::compute(
                    band_left,
                    row_right,
                    pad_x,
                    input.icons.leading_slot(row, dpi),
                );
                if let Some(slot) = layout.leading_rect(row_rect.top, row_rect.bottom) {
                    input.icons.draw_leading(hdc, slot, row, selected);
                }
                let text_left = layout.text_left;
                let text_width = (layout.text_right - text_left).max(1);
                // M12/G2 + M14/J8: two-line bands INSIDE the row strip.
                let bands = two_line_bands(band_top, band_h);
                // M14/J2: rows without a subtitle centre the name line in the
                // FULL strip (the `>` prompt row no longer reserves the path
                // band); two-line rows keep the 2:1 split untouched.
                let (name_top, name_h) =
                    name_line_band(band_top, band_h, !row.item.subtitle.is_empty());

                // Per-band centring uses each font's own metrics (measured
                // under the actual selection, like the retired M8/A5 math).
                let saved_font = SelectObject(hdc, HGDIOBJ(fonts.title.0));
                let title_metrics = text_metrics(hdc);
                let _ = SelectObject(hdc, HGDIOBJ(fonts.path.0));
                let path_metrics = text_metrics(hdc);
                let _ = SelectObject(hdc, saved_font);
                let title_y = name_top + band_center_offset(name_h, title_metrics.0);
                let path_y = bands.path_top + band_center_offset(bands.path_height, path_metrics.0);

                let runs = highlight_runs(&row.item.title, &row.highlights);
                let (title_text, kept) =
                    fit_text_kept(hdc, fonts.title, &row.item.title, text_width);
                let segments = text_segments(kept, &runs);
                let chars: Vec<char> = title_text.chars().collect();
                let mut x = text_left;
                let old_font = SelectObject(hdc, HGDIOBJ(fonts.title.0));
                for (start, end, highlighted) in segments {
                    if start >= chars.len() {
                        break;
                    }
                    let end = end.min(chars.len());
                    let part: String = chars[start..end].iter().collect();
                    let part_w = measure(hdc, fonts.title, &part);
                    let color = if highlighted {
                        highlight_color
                    } else {
                        title_color
                    };
                    let _ = SetTextColor(hdc, colorref(color));
                    let w = wide(&part);
                    let _ = TextOutW(hdc, x, title_y, &w[..w.len().saturating_sub(1)]);
                    x += part_w;
                }
                if kept < chars.len() {
                    // Draw the trailing ellipsis left by `fit_text_kept`.
                    let tail: String = chars[kept..].iter().collect();
                    let _ = SetTextColor(hdc, colorref(title_color));
                    let w = wide(&tail);
                    let _ = TextOutW(hdc, x, title_y, &w[..w.len().saturating_sub(1)]);
                }
                if !row.item.subtitle.is_empty() {
                    SelectObject(hdc, HGDIOBJ(fonts.path.0));
                    let _ = SetTextColor(hdc, colorref(subtitle_color));
                    let subtitle_text = fit_text(hdc, fonts.path, &row.item.subtitle, text_width);
                    let w = wide(&subtitle_text);
                    let _ = TextOutW(hdc, text_left, path_y, &w[..w.len().saturating_sub(1)]);
                }
                SelectObject(hdc, old_font);
                stats.rows_drawn += 1;
            }

            // 5. Scrollbar (track + thumb; M8/C1 hover feedback).
            if let Some(layout) = scrollbar_layout {
                let track_rect = RECT {
                    left: layout.left,
                    top: layout.track_top,
                    right: layout.left + layout.width,
                    bottom: layout.track_top + layout.track_height,
                };
                FillRect(hdc, &track_rect, brushes.scrollbar_track);
                let thumb_brush = if matches!(input.scrollbar_hover, Some(ScrollbarHit::Thumb)) {
                    brushes.scrollbar_hover
                } else {
                    brushes.scrollbar_thumb
                };
                // M26/B2: capsule thumb — round heads from the SAME radius source.
                draw_thumb(hdc, thumb_brush, &layout, corner_radius(dpi as i32));
                if input.scrollbar_hover.is_some() {
                    // Track/thumb strip hovered: outline the track with the
                    // theme border colour (visible in light and dark alike).
                    let _ = FrameRect(hdc, &track_rect, brushes.border);
                }
                stats.scrollbar = true;
            }

            // 6. Inline status text (right aligned inside the margin-inset
            //    input band, M12/G1).
            if let Some(status) = input.status
                && !status.is_empty()
            {
                let old = SelectObject(hdc, HGDIOBJ(fonts.small.0));
                let fitted = fit_text(hdc, fonts.small, status, (width - 2 * m - 2 * pad_x).max(0));
                let w = measure(hdc, fonts.small, &fitted);
                let text_h = text_height(hdc, fonts.small);
                let y = m + (box_h - text_h).max(0) / 2;
                let _ = SetTextColor(hdc, colorref(theme.secondary_text));
                let wide_status = wide(&fitted);
                let _ = TextOutW(
                    hdc,
                    (width - m - pad_x - w).max(m + border + pad_x),
                    y,
                    &wide_status[..wide_status.len().saturating_sub(1)],
                );
                SelectObject(hdc, old);
            }

            // 7. Themed border drawn last so it frames every surface.
            let border_brush = if input.active {
                brushes.active_border
            } else {
                brushes.border
            };
            // Top/bottom.
            let top = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: border,
            };
            let bottom = RECT {
                left: 0,
                top: (height - border).max(0),
                right: width,
                bottom: height,
            };
            let left_rect = RECT {
                left: 0,
                top: 0,
                right: border,
                bottom: height,
            };
            let right_rect = RECT {
                left: (width - border).max(0),
                top: 0,
                right: width,
                bottom: height,
            };
            FillRect(hdc, &top, border_brush);
            FillRect(hdc, &bottom, border_brush);
            FillRect(hdc, &left_rect, border_brush);
            FillRect(hdc, &right_rect, border_brush);

            // 8. Present.
            let _ = BitBlt(target, 0, 0, width, height, Some(hdc), 0, 0, SRCCOPY);
        }
        stats
    }
}

impl Drop for PaintResources {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// M26/B2: fills `rect` with `brush` as a rounded capsule — no border pen,
/// right/bottom exclusive exactly like `FillRect` (hit-testing unchanged).
/// The corner axes clamp to the short edge so thin thumbs come out fully
/// round-headed.
unsafe fn round_rect_capsule(hdc: HDC, rect: &RECT, brush: HBRUSH, radius: i32) {
    // SAFETY: caller guarantees a live DC; every selected object is restored.
    unsafe {
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 0 || h <= 0 {
            return;
        }
        let axis = (radius * 2).min(w.min(h)).max(1);
        let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
        let old_brush = SelectObject(hdc, HGDIOBJ(brush.0));
        let _ = RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            axis,
            axis,
        );
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
    }
}

/// M26/B1+B3: paints the SELECTED row band as a rounded rect carrying a
/// horizontal gradient `from -> to` (theme highlight -> theme background —
/// the taskbook "fade to transparent" expressed over the opaque back
/// buffer). All off-screen GDI objects are deleted before returning (one
/// DC + one bitmap + one region per call, transient by construction); a
/// gradient-chain failure falls back to the plain solid FillRect, never to
/// an unpainted row.
unsafe fn fill_selected_band(
    hdc: HDC,
    rect: &RECT,
    brush: HBRUSH,
    from: Color,
    to: Color,
    radius: i32,
) {
    // SAFETY: caller guarantees a live DC; every created GDI object is
    // deleted on ALL return paths below.
    unsafe {
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 0 || h <= 0 {
            return;
        }
        let mem = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        if mem.0.is_null() || bmp.0.is_null() {
            if !bmp.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(bmp.0));
            }
            if !mem.0.is_null() {
                let _ = DeleteDC(mem);
            }
            FillRect(hdc, rect, brush);
            return;
        }
        let old_bmp = SelectObject(mem, HGDIOBJ(bmp.0));
        let axis = (radius * 2).min(w.min(h)).max(1);
        if BeginPath(mem).as_bool() {
            let _ = RoundRect(mem, 0, 0, w, h, axis, axis);
            if EndPath(mem).as_bool() {
                let rgn = PathToRegion(mem);
                if !rgn.0.is_null() {
                    let _ = SelectClipRgn(mem, Some(rgn));
                    let _ = DeleteObject(HGDIOBJ(rgn.0));
                }
            }
        }
        let vertices = [
            TRIVERTEX {
                x: 0,
                y: 0,
                Red: (from.r() as u16) << 8,
                Green: (from.g() as u16) << 8,
                Blue: (from.b() as u16) << 8,
                Alpha: 0xFF00,
            },
            TRIVERTEX {
                x: w,
                y: h,
                Red: (to.r() as u16) << 8,
                Green: (to.g() as u16) << 8,
                Blue: (to.b() as u16) << 8,
                Alpha: 0xFF00,
            },
        ];
        let grad_rect = GRADIENT_RECT {
            UpperLeft: 0,
            LowerRight: 1,
        };
        let ok = GradientFill(
            mem,
            &vertices[..],
            &raw const grad_rect as *const core::ffi::c_void,
            1,
            GRADIENT_FILL_RECT_H,
        )
        .as_bool();
        if ok {
            let _ = BitBlt(hdc, rect.left, rect.top, w, h, Some(mem), 0, 0, SRCCOPY);
        } else {
            FillRect(hdc, rect, brush);
        }
        SelectObject(mem, old_bmp);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem);
    }
}

unsafe fn draw_thumb(hdc: HDC, brush: HBRUSH, layout: &ScrollbarLayout, radius: i32) {
    let thumb = RECT {
        left: layout.left,
        top: layout.thumb_top,
        right: layout.left + layout.width,
        bottom: layout.thumb_top + layout.thumb_height,
    };
    unsafe {
        round_rect_capsule(hdc, &thumb, brush, radius);
    }
}

/// Approximate text height in pixels using the current font selected in `hdc`.
/// (cell height, ascent) of the font currently selected in `hdc`. Falls back
/// to sane defaults if GetTextMetricsW ever fails.
unsafe fn text_metrics(hdc: HDC) -> (i32, i32) {
    let mut tm = TEXTMETRICW::default();
    // SAFETY: `tm` is a valid out pointer for the current DC selection.
    if unsafe { GetTextMetricsW(hdc, &mut tm) }.as_bool() {
        (tm.tmHeight.max(1), tm.tmAscent.max(1))
    } else {
        (16, 13)
    }
}

/// M12/G2: vertical centre offset for one text band: places a glyph box of
/// height `text_h` inside a band of height `band_h` (never negative). The old
/// M8/A5 shared-baseline helper was retired together with the two-column
/// layout — the two-line design gives every band its own centre line.
pub fn band_center_offset(band_h: i32, text_h: i32) -> i32 {
    ((band_h - text_h).max(0)) / 2
}

unsafe fn text_height(hdc: HDC, _font: HFONT) -> i32 {
    let mut size = SIZE::default();
    // A capital M is a good proxy for the line height.
    let sample: [u16; 1] = [b'M' as u16];
    let ok = unsafe { GetTextExtentPoint32W(hdc, &sample, &mut size) }.as_bool();
    if ok { size.cy.max(1) } else { 16 }
}

/// Measures `text` with the font currently selected in `hdc`.
unsafe fn measure(hdc: HDC, _font: HFONT, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let w = wide(text);
    let mut size = SIZE::default();
    let ok = unsafe { GetTextExtentPoint32W(hdc, &w[..w.len() - 1], &mut size) }.as_bool();
    if ok { size.cx.max(0) } else { 0 }
}

/// Fits `text` into `max_width` with a trailing ellipsis when truncated.
/// Returns the display string and how many original characters were kept.
unsafe fn fit_text_kept(hdc: HDC, font: HFONT, text: &str, max_width: i32) -> (String, usize) {
    if max_width <= 0 || text.is_empty() {
        return (String::new(), 0);
    }
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let full_w = measure(hdc, font, text);
        if full_w <= max_width {
            SelectObject(hdc, old);
            let count = text.chars().count();
            return (text.to_string(), count);
        }
        let ellipsis = '…';
        let ellipsis_w = measure(hdc, font, &ellipsis.to_string());
        if ellipsis_w > max_width {
            SelectObject(hdc, old);
            return (String::new(), 0);
        }
        let chars: Vec<char> = text.chars().collect();
        let mut best = 0usize;
        for i in 1..chars.len() {
            let candidate: String = chars[..i]
                .iter()
                .chain(std::iter::once(&ellipsis))
                .collect();
            if measure(hdc, font, &candidate) <= max_width {
                best = i;
            } else {
                break;
            }
        }
        SelectObject(hdc, old);
        let mut out: String = chars[..best].iter().collect();
        out.push(ellipsis);
        (out, best)
    }
}

/// Fits `text` into `max_width` with an ellipsis (see [`fit_text_kept`]).
///
/// # Safety
/// `hdc` must be a valid device context and `font` a valid font selected into
/// it for the duration of the call.
pub unsafe fn fit_text(hdc: HDC, font: HFONT, text: &str, max_width: i32) -> String {
    unsafe { fit_text_kept(hdc, font, text, max_width).0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zr_core::layout::MARGIN_96DPI;

    #[test]
    fn highlight_runs_merge_sorts_and_filters() {
        assert_eq!(
            highlight_runs("zerolaunch", &[5, 0, 1, 2, 3, 4]),
            vec![(0, 6)]
        );
        assert_eq!(highlight_runs("abc", &[9, 1, 1]), vec![(1, 1)]);
        assert_eq!(highlight_runs("", &[0]), Vec::new());
        assert_eq!(highlight_runs("abcd", &[0, 2, 3]), vec![(0, 1), (2, 2)]);
    }

    #[test]
    fn text_segments_cover_kept_prefix_with_highlight_flags() {
        let runs = highlight_runs("abcdef", &[1, 2, 4]);
        assert_eq!(
            text_segments(6, &runs),
            vec![
                (0, 1, false),
                (1, 3, true),
                (3, 4, false),
                (4, 5, true),
                (5, 6, false)
            ]
        );
        // Truncated display keeps only 3 chars: trailing runs are clipped.
        assert_eq!(text_segments(3, &runs), vec![(0, 1, false), (1, 3, true)]);
        assert_eq!(text_segments(0, &runs), Vec::new());
    }

    #[test]
    fn frame_rect_offsets_by_work_area_origin() {
        let work = ScreenRect {
            left: 100,
            top: 40,
            width: 1920,
            height: 1040,
        };
        assert_eq!(frame_rect(work, 480, 260, 960, 52), (580, 300, 960, 52));
        assert_eq!(frame_rect(work, 0, 0, 0, 0), (100, 40, 1, 1));
    }

    #[test]
    fn colorref_swaps_to_bgr_layout() {
        let c = Color::from_rgb(0x12, 0x34, 0x56);
        assert_eq!(colorref(c).0, 0x0056_3412);
    }

    #[test]
    fn horizontal_padding_is_shared_and_clamped() {
        assert_eq!(horizontal_padding(52), 13);
        assert_eq!(horizontal_padding(4), 8, "small heights clamp to 8");
        assert_eq!(horizontal_padding(400), 28, "large heights clamp to 28");
    }

    #[test]
    fn icon_provider_extension_point_keeps_text_layout_zero_cost() {
        use zr_core::model::{ItemSource, ResultItem};

        let row = RankedRow {
            item: ResultItem::hint("title", "subtitle", ItemSource::App),
            highlights: Vec::new(),
            pinned: false,
        };
        // Phase-1 provider: empty slot, text starts at the original padding.
        assert_eq!(NoIcons.leading_slot(&row, 96), LeadingSlot { width: 0 });
        let plain = RowLayout::compute(2, 500, 12, NO_ICONS.leading_slot(&row, 96));
        assert_eq!(plain.leading.width, 0);
        assert_eq!(plain.text_left, 14);
        assert_eq!(plain.text_right, 488);
        assert!(plain.leading_rect(60, 112).is_none());

        // A future provider only needs to implement `leading_slot` to reserve
        // space; the renderer layout adapts without further changes.
        struct TestIcons;
        impl IconProvider for TestIcons {
            fn leading_slot(&self, _row: &RankedRow, _dpi: u32) -> LeadingSlot {
                LeadingSlot { width: 24 }
            }
        }
        let with_icon = RowLayout::compute(2, 500, 12, TestIcons.leading_slot(&row, 96));
        assert_eq!(with_icon.leading.width, 24);
        assert_eq!(with_icon.text_left, 38);
        let rect = with_icon.leading_rect(60, 112).expect("positive slot rect");
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (14, 60, 38, 112)
        );

        // Requested slots are clamped to the available row width.
        let narrow = RowLayout::compute(0, 30, 20, LeadingSlot { width: 100 });
        assert_eq!(narrow.leading.width, 0);
        assert_eq!(narrow.text_left, 20);
    }

    #[test]
    fn m12g2_two_line_bands_split_rows_two_to_one() {
        // 52px row @96dpi: inner pad 4 -> avail 44 -> name 29? (44*2/3=29),
        // path 15; bands cover the row without overlap and stay positive.
        let b = two_line_bands(100, 52);
        assert_eq!(b.name_top, 104);
        assert_eq!(b.name_height, (52 - 8) * 2 / 3);
        assert_eq!(b.path_top, b.name_top + b.name_height);
        assert_eq!(b.name_height, 29);
        assert!(b.path_height >= 1);
        assert!(b.path_top + b.path_height <= 100 + 52);
        // Name band is strictly larger (2:1 intent).
        assert!(b.name_height > b.path_height);
        // Degenerate rows still yield usable positive bands.
        let tiny = two_line_bands(0, 3);
        assert!(tiny.name_height >= 1 && tiny.path_height >= 1);
        assert!(two_line_bands(0, 1).name_height >= 1);
        assert!(two_line_bands(0, 0).path_top >= two_line_bands(0, 0).name_top);
    }

    #[test]
    fn m12g2_band_center_and_path_font_derivation() {
        assert_eq!(band_center_offset(20, 12), 4);
        assert_eq!(band_center_offset(10, 16), 0, "never negative");
        assert_eq!(band_center_offset(0, 0), 0);
        // Path font derives from ui.font_size with a readable floor:
        // 16 -> 11 (clamped), 24 -> 16, 12 -> 11 (clamped), tiny -> floor.
        assert_eq!(path_font_px(16), 11);
        assert_eq!(path_font_px(24), 16);
        assert_eq!(path_font_px(12), 11);
        assert_eq!(path_font_px(0), 11);
        // Always strictly smaller than the name font once readable (no 2:1
        // 8px path line — declared deviation, see Fonts docs).
        assert!(path_font_px(24) < 24);
    }

    #[test]
    fn m13i3_menu_font_px_tracks_three_fifths_with_readable_floor() {
        // M15/K4.2: user round-10 asked for the CURRENT value x 1.1 -> factor
        // 3/5 * 1.1 = 33/50; the readable floor stays 9 (floored cases are
        // not multiplied — declared).
        assert_eq!(menu_font_px(18), 11, "18*33/50=11.88 -> 11");
        assert_eq!(menu_font_px(30), 19, "30*33/50=19.8 above the floor");
        assert_eq!(menu_font_px(0), 9, "absurd input still >= floor");
        assert_eq!(menu_font_px(8), 9, "8*33/50=5 -> floor 9");
        assert_eq!(menu_font_px(22), 14, "125% of 18: 22*33/50=14.52 -> 14");
        assert!(menu_font_px(18) < path_font_px(18) + 8);
        // Monotonic (never shrinks when the UI font grows past the floor).
        assert!(menu_font_px(24) >= menu_font_px(20));
    }

    #[test]
    fn m14j8_row_band_leaves_top_and_inter_row_gaps() {
        // J8: the first strip starts ONE gap below the input band; each strip
        // is `pitch - gap` tall; bottom edges stay on the old pitch grid, so
        // window height / scroll math / NCHITTEST bounds are untouched.
        assert_eq!(row_band(100, 2, 0, 52), (102, 50));
        assert_eq!(row_band(100, 2, 3, 52), (258, 50));
        for i in 0..5 {
            let (top, h) = row_band(100, 2, i, 52);
            assert_eq!(top + h, 100 + (i + 1) * 52, "grid preserved");
            assert_eq!(h, 52 - 2);
        }
        // Row gap scales with DPI, floors at 1.
        assert_eq!(row_gap(96), ROW_GAP_96DPI);
        assert_eq!(row_gap(144), 3);
        assert!(row_gap(1) >= 1);
        // Degenerate pitch still yields a positive band.
        let (t, h) = row_band(0, 2, 0, 2);
        assert_eq!(t, 2);
        assert!(h >= 1);
    }

    #[test]
    fn m14j2_name_line_band_full_row_when_no_subtitle() {
        // J2: the `>` prompt row carries no path line — the main line must
        // centre in the FULL band instead of reserving the empty path band.
        assert_eq!(name_line_band(100, 50, false), (100, 50));
        // Rows WITH a subtitle keep the M12 2:1 split exactly.
        let b = two_line_bands(100, 50);
        assert_eq!(name_line_band(100, 50, true), (b.name_top, b.name_height));
        // Centring math stays shared.
        assert_eq!(band_center_offset(50, 20), 15);
    }

    #[test]
    fn m26_appearance_source_gates() {
        // M26 外观微调轮：圆角半径单源、选中带=圆角+轻渐变唯一通道、
        // 滚动条滑块同源圆头、搜索框背景禁动。沿用仓内 prod 切片针式
        // （`#[cfg(test)]` 以下不参与计数）。
        let src = crate::src_norm(include_str!("paint.rs"));
        let prod = src
            .split(
                "#[cfg(test)]
mod tests",
            )
            .next()
            .expect("module has tests");
        assert!(
            prod.contains("pub const CORNER_RADIUS_LOGICAL: i32 = 8;"),
            "M26 B1/B2: 圆角半径单源常量必须存在=8 逻辑px"
        );
        assert_eq!(
            prod.matches("CORNER_RADIUS_LOGICAL").count(),
            2,
            "M26: 单源=定义 + corner_radius 唯一引用"
        );
        assert_eq!(
            prod.matches("fn corner_radius(").count(),
            1,
            "M26: 半径换算唯一定义"
        );
        assert_eq!(
            prod.matches("fill_selected_band(").count(),
            2,
            "M26 B1+B3: 定义+选中行调用"
        );
        assert_eq!(
            prod.matches("GradientFill(").count(),
            1,
            "M26 B3: 渐变通道仅选中带一处"
        );
        assert_eq!(
            prod.matches("FillRect(hdc, &row_rect, brushes.selected_background)")
                .count(),
            0,
            "M26 B1: 选中行不得再走裸 FillRect"
        );
        assert_eq!(
            prod.matches("round_rect_capsule(").count(),
            2,
            "M26 B2: 滑块胶囊定义+调用"
        );
        assert_eq!(
            prod.matches("FillRect(hdc, &input_rect, brushes.input_background)")
                .count(),
            1,
            "M26 B3: 搜索框背景 FillRect 保持原样（唯一出现即绘制点）"
        );
    }

    #[test]
    fn m26_corner_radius_scales_with_dpi() {
        assert_eq!(corner_radius(96), 8);
        assert_eq!(corner_radius(120), 10);
        assert_eq!(corner_radius(144), 12);
        assert_eq!(corner_radius(150), 12);
        // 4K floor: never zero, band geometry stays visible.
        assert!(corner_radius(48) >= 1);
    }

    #[test]
    fn m24afix_hint_command_empty_fits_96_and_150() {
        // Round-21 A4: the `>` single-line hint must never carry the
        // `fit_text_kept` ellipsis at 96 or 150 DPI. The proof is the REAL
        // metric funnel (title font + row geometry formulas), measured
        // against the strings straight from the locale files — any future
        // copy edit that overflows turns this red.
        //
        // Reference window = smallest supported logical desktop 1280x720
        // (96 档 physical 1280x720; 150 档 physical 2000x1125 = the SAME
        // logical size), default geometry: width_ratio 0.50, box/row 52,
        // ring MARGIN_96DPI, font 18 (config defaults), one hint row => no
        // scrollbar strip, no leading slot (phase-1 icons).
        let zh = zr_core::i18n::I18n::new("zh-CN", "");
        let en = zr_core::i18n::I18n::new("en", "");
        unsafe {
            let hdc = GetDC(None);
            assert!(!hdc.0.is_null(), "null screen DC");
            for dpi in [96u32, 150] {
                let scale = |v: i32| zr_core::layout::scale96(v, dpi);
                let work_w = scale(1280);
                let box_w = (((work_w as f64) * 0.50).round() as i32) & !1;
                let m = scale(MARGIN_96DPI);
                let row_h = scale(52);
                let pad_x = horizontal_padding(row_h);
                let avail = box_w - 2 * m - 2 * pad_x;
                let mut fonts = Fonts::create(scale(18));
                let old = SelectObject(hdc, HGDIOBJ(fonts.title.0));
                for (locale, text) in [
                    ("zh-CN", zh.t("hints.command_empty")),
                    ("en", en.t("hints.command_empty")),
                ] {
                    let w = measure(hdc, fonts.title, &text);
                    assert!(
                        w > 0 && w <= avail - avail / 12,
                        "A4 gate: {locale} hint measures {w}px, needs <= {} px at {dpi} DPI (avail {avail})",
                        avail - avail / 12
                    );
                }
                // Negative control (proves the funnel can actually go red):
                // the OLD over-long en copy exceeded BOTH tiers — that is
                // the user-reported truncation, reproduced numerically.
                let old_en = "Type a command to run; for a multi-line command, paste the text, or press Shift+Enter to break a line";
                assert!(
                    measure(hdc, fonts.title, old_en) > avail,
                    "A4 negative control dead"
                );
                SelectObject(hdc, old);
                fonts.delete();
            }
            ReleaseDC(None, hdc);
        }
    }
}
