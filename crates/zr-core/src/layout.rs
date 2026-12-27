//! Popup geometry computed from the primary screen work area
//! (plan §4.6). All inputs/outputs are integers; ratios come from config.

/// Geometry parameters mirrored from `config.ui` (plan §4.5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutParams {
    /// Search box width as a fraction of the work-area width.
    pub width_ratio: f64,
    /// Distance from the top of the work area as a fraction of its height.
    pub top_ratio: f64,
    /// Combined box + dropdown height as a fraction of the work-area height.
    pub total_height_ratio: f64,
    /// Search box height (physical pixels for the current DPI).
    pub box_height: i32,
    /// Row height; `0` means "same as the search box height".
    pub row_height: i32,
    /// M12/G1: inner margin ring (physical px). The ring is pure frame: every
    /// surface (EDIT, rows, separator, status) is inset by it, while the ring
    /// itself becomes the draggable HTCAPTION band. Scaled with DPI exactly
    /// like the other sizes (G6).
    pub margin: i32,
}

impl Default for LayoutParams {
    fn default() -> Self {
        Self {
            width_ratio: 0.50,
            top_ratio: 0.25,
            total_height_ratio: 0.40,
            box_height: 52,
            row_height: 52,
            margin: MARGIN_96DPI,
        }
    }
}

/// Logical margin-ring size at 96 DPI (M12/G1; PM-suggested 6–10 band).
pub const MARGIN_96DPI: i32 = 8;

// ---- M24c/C2: the font_size MASTER KNOB (single-source derivation) ----
// The settings window exposes four font levels (14/18/22/28 at 96 DPI,
// default 18). EVERY other vertical metric DERIVES from it through these
// formulas — no scattered literals anywhere:
//   row96 = font96 × 26 / 9          (default 18 -> 52 = the M22 anchor)
//   box96 = row96 + MARGIN_96DPI     (search band carries one ring extra)
//   icon slot (uncapped) = row96 × 5 / 8
//         (default 52 -> 32; icons.rs caps it at its own ICON_SIZE_96DPI —
//          the LARGEICON edge stays owned by the icon module, no second 32)
// Floor row keeps the knob usable for absurd hand-edited fonts (the caret
// band fallback in paint.rs additionally guarantees box >= caret metrics).

/// Result-row pitch at 96 DPI derived from the font knob.
pub fn row96_for_font(font96: i32) -> i32 {
    (font96 * 26 / 9).max(24)
}

/// Search-box band height at 96 DPI derived from the row pitch.
pub fn box96_for_row(row96: i32) -> i32 {
    row96 + MARGIN_96DPI
}

/// UNCAPPED leading icon-slot edge at 96 DPI (the consumer clamps it to the
/// system LARGEICON edge — `icons::ICON_SIZE_96DPI`).
pub fn icon_slot96_for_row(row96: i32) -> i32 {
    (row96 * 5 / 8).max(12)
}

/// Scale a 96-DPI logical pixel value to `dpi` (≥1). Single source of truth
/// for every DPI-derived size (rows, margin, icons, scrollbar) — M12/G6.
pub fn scale96(value: i32, dpi: u32) -> i32 {
    let dpi = if dpi == 0 { 96 } else { dpi };
    ((value as i64 * dpi as i64) / 96).max(1) as i32
}

/// A rectangle in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The full popup layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupLayout {
    /// Search box rectangle (width is always even).
    pub box_rect: Rect,
    /// Combined box + dropdown height (`round(H * total_height_ratio)`).
    pub total_height: i32,
    /// Height available for the dropdown (`max(0, total_height - box_height)`).
    pub drop_height: i32,
    /// Effective row height (never zero).
    pub row_height: i32,
    /// Number of visible dropdown rows (at least 1).
    pub visible_rows: i32,
    /// M12/G1: effective inner margin ring (physical px, ≥0).
    pub margin: i32,
}

/// Computes the popup layout from the primary screen work area `W × H`:
///
/// ```text
/// box_w   = even(round(W * width_ratio))
/// x       = (W - box_w) / 2
/// y       = round(H * top_ratio)
/// total_h = min(round(H * total_height_ratio), max(0, H - y))
/// drop_h  = max(0, total_h - box_height - 2 * margin)   (M12/G1 ring)
/// row_h   = row_height == 0 ? box_height : row_height
/// visible_rows = max(1, drop_h / row_h)
/// ```
///
/// The even-width step rounds down to the nearest even integer (`& !1`),
/// matching the M0 spike implementation.
pub fn compute(work_w: i32, work_h: i32, params: &LayoutParams) -> PopupLayout {
    let w = work_w.max(0);
    let h = work_h.max(0);
    let box_w = (((w as f64) * params.width_ratio).round() as i32) & !1;
    let x = (w - box_w) / 2;
    let y = ((h as f64) * params.top_ratio).round() as i32;
    let raw_total_h = ((h as f64) * params.total_height_ratio).round() as i32;
    let total_h = raw_total_h.min((h - y).max(0)).max(0);
    let box_h = params.box_height.max(1);
    let margin = params.margin.max(0);
    let drop_h = (total_h - box_h - 2 * margin).max(0);
    let row_h = if params.row_height == 0 {
        box_h
    } else {
        params.row_height.max(1)
    };
    let visible_rows = (drop_h / row_h).max(1);
    PopupLayout {
        box_rect: Rect {
            x,
            y,
            width: box_w,
            height: box_h,
        },
        total_height: total_h,
        drop_height: drop_h,
        row_height: row_h,
        visible_rows,
        margin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m24c_font_knob_is_the_single_source() {
        // The four level set (C2) with the DEFAULT kept at 18: rows/boxes/
        // slots all derive, and 18 reproduces the historical anchors.
        assert_eq!(
            row96_for_font(18),
            52,
            "M22 52px anchor survives at default"
        );
        assert_eq!(box96_for_row(row96_for_font(18)), 60);
        assert_eq!(
            icon_slot96_for_row(row96_for_font(18)),
            32,
            "default slot unchanged"
        );
        assert_eq!(row96_for_font(14), 40);
        assert_eq!(row96_for_font(22), 63);
        assert_eq!(row96_for_font(28), 80);
        // Monotone across the whole ladder (and the caps live downstream:
        // icons.rs owns the LARGEICON clamp, paint.rs owns the caret floor).
        let mut prev = (0, 0, 0);
        for font in [14, 18, 22, 28] {
            let triple = (
                row96_for_font(font),
                box96_for_row(row96_for_font(font)),
                icon_slot96_for_row(row96_for_font(font)),
            );
            assert!(triple.0 > prev.0 && triple.1 > prev.1 && triple.2 >= prev.2);
            prev = triple;
        }
        // Absurd inputs stay usable (floors), no zero/negative geometry.
        assert!(row96_for_font(0) >= 24);
        assert!(icon_slot96_for_row(0) >= 12);
    }

    #[test]
    fn default_params_match_config_defaults() {
        let p = LayoutParams::default();
        assert_eq!(p.width_ratio, 0.50);
        assert_eq!(p.top_ratio, 0.25);
        assert_eq!(p.total_height_ratio, 0.40);
        assert_eq!(p.box_height, 52);
        assert_eq!(p.row_height, 52);
        assert_eq!(p.margin, MARGIN_96DPI);
    }

    #[test]
    fn row_height_zero_means_same_as_box() {
        let p = LayoutParams {
            row_height: 0,
            ..LayoutParams::default()
        };
        let layout = compute(1920, 1080, &p);
        assert_eq!(layout.row_height, 52);
        // 432 total - 52 box - 2*8 margin = 364 -> 7 rows (M12/G1 unchanged).
        assert_eq!(layout.drop_height, 364);
        assert_eq!(layout.visible_rows, 7);
    }

    #[test]
    fn tiny_work_area_still_shows_one_row() {
        let layout = compute(800, 100, &LayoutParams::default());
        assert_eq!(layout.total_height, 40);
        assert_eq!(layout.drop_height, 0);
        assert_eq!(layout.visible_rows, 1);
    }

    #[test]
    fn total_height_is_clamped_to_remaining_screen_height() {
        let p = LayoutParams {
            top_ratio: 0.6,
            total_height_ratio: 0.7,
            box_height: 52,
            ..LayoutParams::default()
        };
        let layout = compute(1920, 1080, &p);
        assert_eq!(layout.box_rect.y, 648);
        assert_eq!(layout.total_height, 1080 - 648);
        assert_eq!(layout.drop_height, 1080 - 648 - 52 - 2 * MARGIN_96DPI);
    }

    #[test]
    fn m12g1_margin_shrinks_drop_area() {
        let base = compute(1920, 1080, &LayoutParams::default());
        let wide = compute(
            1920,
            1080,
            &LayoutParams {
                margin: 30,
                ..LayoutParams::default()
            },
        );
        assert_eq!(base.margin, 8);
        assert_eq!(wide.margin, 30);
        assert_eq!(base.drop_height - wide.drop_height, 2 * (30 - 8));
        assert_eq!(wide.visible_rows, (432 - 52 - 60) / 52);
        // Negative margins clamp to zero (never grow the drop area).
        let clamped = compute(
            1920,
            1080,
            &LayoutParams {
                margin: -4,
                ..LayoutParams::default()
            },
        );
        assert_eq!(clamped.margin, 0);
        assert_eq!(clamped.drop_height, 432 - 52);
    }

    #[test]
    fn m12g6_dpi_matrix_scales_every_size() {
        // scale96: every logical size must track dpi monotonically and stay
        // ≥1 (matrix per PM: 100/125/150/175% × three widths).
        for (dpi, expect) in [(96u32, 8), (120, 10), (144, 12), (168, 14)] {
            assert_eq!(scale96(MARGIN_96DPI, dpi), expect, "margin @{dpi}");
            assert_eq!(scale96(52, dpi), 52 * dpi as i32 / 96, "box @{dpi}");
        }
        assert_eq!(scale96(8, 0), 8, "zero dpi falls back to 96");
        assert_eq!(scale96(1, 1), 1, "never scales to zero");
        let widths = [1366i32, 1920, 2560];
        let heights = [768i32, 1080, 1440];
        for dpi in [96u32, 120, 144, 168] {
            let prev_rows = widths
                .iter()
                .zip(heights.iter())
                .map(|(w, h)| {
                    let p = LayoutParams {
                        box_height: scale96(52, dpi),
                        row_height: scale96(52, dpi),
                        margin: scale96(MARGIN_96DPI, dpi),
                        ..LayoutParams::default()
                    };
                    let layout = compute(*w, *h, &p);
                    // Invariants: ring accounted for on BOTH sides and the
                    // drop band never negative.
                    assert_eq!(layout.margin, p.margin);
                    assert!(
                        layout.total_height >= layout.box_rect.height + 2 * layout.margin
                            || layout.drop_height == 0
                    );
                    assert!(layout.visible_rows >= 1);
                    assert_eq!(
                        layout.drop_height,
                        (layout.total_height - layout.box_rect.height - 2 * layout.margin).max(0)
                    );
                    layout.visible_rows
                })
                .collect::<Vec<_>>();
            // Larger screens show at least as many rows at equal dpi.
            assert!(prev_rows[1] >= prev_rows[0]);
            assert!(prev_rows[2] >= prev_rows[1]);
        }
    }
}
