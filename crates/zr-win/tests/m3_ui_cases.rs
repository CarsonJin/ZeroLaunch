//! M3 UI-shell integration tests: virtualized result list, keyboard/wheel
//! scrolling, hover takeover rules and match-highlight paint regions.
//! These use the pure shell modules (no windows are created).

use zr_win::listview::{ListState, WHEEL_LINES_PER_NOTCH};
use zr_win::paint::{highlight_runs, text_segments};

#[test]
fn virtualized_list_500_vs_50_draws_only_visible_rows() {
    let mut small = ListState::new();
    small.reset(50, 7);
    let mut large = ListState::new();
    large.reset(500, 7);

    assert_eq!(small.displayed_rows(), 7);
    assert_eq!(large.displayed_rows(), 7);
    assert_eq!(small.visible_range(), 0..7);
    assert_eq!(large.visible_range(), 0..7);
    assert_eq!(
        std::mem::size_of_val(&small),
        std::mem::size_of_val(&large),
        "list state is size-independent of the result count"
    );

    large.set_selected(499);
    assert_eq!(large.visible_range(), 493..500);
    assert_eq!(large.displayed_rows(), 7);
    large.move_wrap(1);
    assert_eq!(large.selected, 0);
    assert_eq!(large.visible_range(), 0..7);
    large.move_wrap(-1);
    assert_eq!(large.selected, 499);
    assert_eq!(large.visible_range(), 493..500);
    // Rows beyond the viewport never appear in the draw window.
    assert!(!large.visible_range().contains(&0));
    assert!(!large.visible_range().contains(&250));
}

#[test]
fn scroll_wheel_and_paging_keep_hover_visible_and_clamped() {
    let mut list = ListState::new();
    list.reset(500, 6);
    list.move_wrap(6);
    assert_eq!(list.selected, 6);
    assert_eq!(list.scroll_top, 1, "selection scrolled into view");
    list.page(1);
    assert_eq!(list.selected, 12);
    assert_eq!(list.scroll_top, 7);
    list.wheel(-2, WHEEL_LINES_PER_NOTCH);
    assert_eq!(list.scroll_top, 13, "wheel scrolls without moving hover");
    assert_eq!(list.selected, 12);
    let range = list.visible_range();
    assert_eq!(range, 13..19);
    assert_eq!(list.hit_test(52 + 52 * 2, 52, 52, 0), Some(15));
    assert_eq!(list.hit_test(52 + 52 * 6, 52, 52, 0), None);
    list.wheel(1000, WHEEL_LINES_PER_NOTCH);
    assert_eq!(list.scroll_top, 0);
    list.wheel(-1000, WHEEL_LINES_PER_NOTCH);
    assert_eq!(list.scroll_top, 494);
    list.page(1);
    assert_eq!(
        list.selected, 18,
        "page clamped then scroll follows selection"
    );
    for _ in 0..100 {
        list.page(1);
    }
    assert_eq!(list.selected, 499);
    assert_eq!(list.visible_range(), 494..500);
    for _ in 0..100 {
        list.page(-1);
    }
    assert_eq!(list.selected, 0);
    assert_eq!(list.scroll_top, 0);
}

#[test]
fn hover_takeover_requires_actual_mouse_movement() {
    let mut list = ListState::new();
    list.reset(30, 6);
    // Mouse enters row 2, then keyboard moves to row 5.
    assert!(ListState::mouse_takeover(None, (300, 200)));
    list.set_selected(2);
    list.move_wrap(3);
    assert_eq!(list.selected, 5);
    // Stationary cursor generates no takeover.
    assert!(!ListState::mouse_takeover(Some((300, 200)), (300, 200)));
    assert_eq!(list.selected, 5);
    // The next real move takes over again.
    assert!(ListState::mouse_takeover(Some((300, 200)), (301, 200)));
    list.set_selected(2);
    assert_eq!(list.selected, 2);
}

#[test]
fn highlight_paint_regions_cover_only_match_indices() {
    let title = "AdvancedCalculator";
    let runs = highlight_runs(title, &[8, 9, 10, 11]);
    assert_eq!(runs, vec![(8, 4)]);
    let segments = text_segments(title.chars().count(), &runs);
    assert_eq!(
        segments,
        vec![(0, 8, false), (8, 12, true), (12, 18, false)]
    );
    let total: usize = segments.iter().map(|(s, e, _)| e - s).sum();
    assert_eq!(total, title.chars().count());
    let highlighted: usize = segments
        .iter()
        .filter(|(_, _, on)| *on)
        .map(|(s, e, _)| e - s)
        .sum();
    assert_eq!(highlighted, 4);

    // Truncation keeps highlight flags inside the kept prefix only.
    let kept = text_segments(10, &runs);
    assert_eq!(kept, vec![(0, 8, false), (8, 10, true)]);
    assert!(kept.iter().all(|(_, e, _)| *e <= 10));
    assert_eq!(text_segments(0, &runs), Vec::new());
}
