//! Integration tests for popup geometry (plan §4.6, acceptance 5).

use zr_core::config::Config;
use zr_core::layout::{LayoutParams, PopupLayout, Rect, compute};

fn check(work: (i32, i32), expected: PopupLayout) -> PopupLayout {
    let got = compute(work.0, work.1, &LayoutParams::default());
    assert_eq!(
        got, expected,
        "geometry mismatch for work area {}x{}",
        work.0, work.1
    );
    // Invariants that must hold for every expected value.
    assert_eq!(got.box_rect.width % 2, 0, "box width must be even");
    assert_eq!(got.box_rect.x, (work.0 - got.box_rect.width) / 2);
    assert!(got.box_rect.x >= 0 && got.box_rect.x + got.box_rect.width <= work.0);
    assert!(got.visible_rows >= 1);
    if got.visible_rows > 1 {
        assert!(
            got.visible_rows as i64 * got.row_height as i64 <= got.drop_height as i64,
            "rows must fit in drop area when not clamped to 1"
        );
    }
    got
}

#[test]
fn group_1_1920x1080() {
    check(
        (1920, 1080),
        PopupLayout {
            box_rect: Rect {
                x: 480,
                y: 270,
                width: 960,
                height: 52,
            },
            total_height: 432,
            drop_height: 364,
            row_height: 52,
            visible_rows: 7,
            margin: 8,
        },
    );
}

#[test]
fn group_2_2560x1440() {
    check(
        (2560, 1440),
        PopupLayout {
            box_rect: Rect {
                x: 640,
                y: 360,
                width: 1280,
                height: 52,
            },
            total_height: 576,
            drop_height: 508,
            row_height: 52,
            visible_rows: 9,
            margin: 8,
        },
    );
}

#[test]
fn group_3_3840x2160() {
    check(
        (3840, 2160),
        PopupLayout {
            box_rect: Rect {
                x: 960,
                y: 540,
                width: 1920,
                height: 52,
            },
            total_height: 864,
            drop_height: 796,
            row_height: 52,
            visible_rows: 15,
            margin: 8,
        },
    );
}

#[test]
fn group_4_1080p_at_125_percent_work_area_1536x864() {
    check(
        (1536, 864),
        PopupLayout {
            box_rect: Rect {
                x: 384,
                y: 216,
                width: 768,
                height: 52,
            },
            // 864 * 0.40 = 345.6 -> 346; 864 * 0.25 = 216.
            total_height: 346,
            drop_height: 278,
            row_height: 52,
            visible_rows: 5,
            margin: 8,
        },
    );
}

#[test]
fn group_5_odd_width_1365x768() {
    check(
        (1365, 768),
        PopupLayout {
            box_rect: Rect {
                x: 341,
                y: 192,
                // 1365 * 0.5 = 682.5 -> round = 683 -> even = 682.
                width: 682,
                height: 52,
            },
            // 768 * 0.40 = 307.2 -> 307; 768 * 0.25 = 192.
            total_height: 307,
            drop_height: 239,
            row_height: 52,
            visible_rows: 4,
            margin: 8,
        },
    );
}

#[test]
fn odd_widths_always_produce_even_centered_boxes() {
    let params = LayoutParams::default();
    for w in [1365, 1367, 1921, 2559, 2561, 3839] {
        let layout = compute(w, 1080, &params);
        assert_eq!(layout.box_rect.width % 2, 0, "width {w}");
        assert_eq!(
            layout.box_rect.x,
            (w - layout.box_rect.width) / 2,
            "width {w}"
        );
        assert!(layout.box_rect.x >= 0, "width {w}");
        // Right edge never exceeds the work area (at most 1px asymmetry).
        assert!(
            layout.box_rect.x + layout.box_rect.width <= w,
            "width {w}: box overflows"
        );
    }
}

#[test]
fn row_height_zero_uses_box_height() {
    let params = LayoutParams {
        row_height: 0,
        ..LayoutParams::default()
    };
    let a = compute(1920, 1080, &params);
    assert_eq!(a.row_height, 52);
    assert_eq!(a.drop_height, 364);
    assert_eq!(a.visible_rows, 7);

    // With a custom box height, row_height = 0 follows the box height.
    let params = LayoutParams {
        box_height: 40,
        row_height: 0,
        ..LayoutParams::default()
    };
    let b = compute(1920, 1080, &params);
    assert_eq!(b.box_rect.height, 40);
    assert_eq!(b.row_height, 40);
    assert_eq!(b.drop_height, 432 - 40 - 2 * 8);
    assert_eq!(b.visible_rows, 376 / 40); // 9

    // Negative row_height is clamped to at least 1 and never divides by zero.
    let params = LayoutParams {
        row_height: -5,
        ..LayoutParams::default()
    };
    let c = compute(1920, 1080, &params);
    assert_eq!(c.row_height, 1);
    assert_eq!(c.visible_rows, 364);
}

#[test]
fn custom_row_height_changes_visible_rows() {
    let params = LayoutParams {
        row_height: 40,
        ..LayoutParams::default()
    };
    let layout = compute(1920, 1080, &params);
    assert_eq!(layout.row_height, 40);
    assert_eq!(layout.visible_rows, 9); // 364 / 40 = 9 (after the margin ring)

    let params = LayoutParams {
        row_height: 100,
        ..LayoutParams::default()
    };
    let layout = compute(1920, 1080, &params);
    assert_eq!(layout.visible_rows, 3); // 364 / 100 = 3
}

#[test]
fn custom_ratios_and_box_height() {
    let params = LayoutParams {
        width_ratio: 0.6,
        top_ratio: 0.2,
        total_height_ratio: 0.7,
        box_height: 60,
        row_height: 0,
        margin: 8,
    };
    let layout = compute(1920, 1080, &params);
    assert_eq!(
        layout.box_rect,
        Rect {
            x: 384,
            y: 216,
            width: 1152,
            height: 60,
        }
    );
    assert_eq!(layout.total_height, 756);
    assert_eq!(layout.drop_height, 680);
    assert_eq!(layout.row_height, 60);
    assert_eq!(layout.visible_rows, 11); // 680 / 60 = 11
}

#[test]
fn tiny_or_degenerate_work_area_shows_at_least_one_row() {
    let params = LayoutParams::default();
    let layout = compute(800, 100, &params);
    assert_eq!(layout.total_height, 40);
    assert_eq!(layout.drop_height, 0);
    assert_eq!(layout.visible_rows, 1);
    assert_eq!(layout.box_rect.width, 400);
    assert_eq!(layout.box_rect.x, 200);

    // Drop area smaller than one row clamps to 1 visible row. With the
    // M12/G1 ring the 64px total leaves no room at all (64 - 52 - 16 < 0).
    let layout = compute(800, 160, &params);
    assert_eq!(layout.total_height, 64);
    assert_eq!(layout.drop_height, 0);
    assert_eq!(layout.visible_rows, 1);

    // Zero/negative work area must not panic or produce negative geometry.
    let zero = compute(0, 0, &params);
    assert_eq!(zero.box_rect.width, 0);
    assert_eq!(zero.box_rect.x, 0);
    assert_eq!(zero.total_height, 0);
    assert_eq!(zero.drop_height, 0);
    assert_eq!(zero.visible_rows, 1);
    let negative = compute(-100, -50, &params);
    assert_eq!(negative.box_rect.width, 0);
    assert_eq!(negative.visible_rows, 1);
}

#[test]
fn config_defaults_drive_layout_params() {
    let cfg = Config::default();
    // M24c/C2: row/box DERIVE from the font knob (single source) instead of
    // reading retired config fields; at the default font 18 the anchors are
    // row 52 / box 60 (box gains the one-ring extra).
    let row96 = zr_core::layout::row96_for_font(cfg.ui.font_size);
    let params = LayoutParams {
        width_ratio: cfg.ui.width_ratio,
        top_ratio: cfg.ui.top_ratio,
        total_height_ratio: cfg.ui.total_height_ratio,
        box_height: zr_core::layout::box96_for_row(row96),
        row_height: row96,
        margin: LayoutParams::default().margin,
    };
    assert_eq!(params.row_height, 52);
    assert_eq!(params.box_height, 60);
    let layout = compute(1920, 1080, &params);
    assert_eq!(layout.box_rect.x, 480);
    // 432 total - 60 box - 2*8 margin = 356 -> 6 rows (was 7 at box 52).
    assert_eq!(layout.drop_height, 356);
    assert_eq!(layout.visible_rows, 6);
}
