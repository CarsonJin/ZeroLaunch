//! Pure result-list state: virtualization window, selection, wrapping
//! keyboard navigation, wheel scrolling, scrollbar metrics and hit testing.
//!
//! No Win32 calls live here so the behaviour is unit-tested directly; the
//! window layer feeds mouse/keyboard events into [`ListState`] and the paint
//! layer draws only `visible_range()`.

/// Pixels of scrolling per wheel notch (three rows unless there are fewer).
pub const WHEEL_LINES_PER_NOTCH: i32 = 3;
/// Horizontal gap between a drawn scrollbar and the window border.
pub const SCROLLBAR_COLUMN_GAP: i32 = 2;

/// Scrollbar geometry in pixels relative to the list viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollbarMetrics {
    pub track_y: i32,
    pub track_h: i32,
    pub thumb_y: i32,
    pub thumb_h: i32,
}

/// Complete scrollbar hit-test geometry, including the horizontal column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollbarLayout {
    pub left: i32,
    pub width: i32,
    pub track_top: i32,
    pub track_height: i32,
    pub thumb_top: i32,
    pub thumb_height: i32,
    pub max_scroll: usize,
}

/// Which interactive part of the scrollbar a point hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarHit {
    Thumb,
    TrackAbove,
    TrackBelow,
}

/// Popup frame geometry feeding [`ListState::scrollbar_layout`]; shared by
/// the painter and the mouse hit-testers so both use one source of truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupFrame {
    pub width: i32,
    pub border: i32,
    pub box_height: i32,
    pub height: i32,
    pub row_height: i32,
    /// M14/J8: transparent row band gap (pixels) — the scrollbar track
    /// starts BELOW it so the strip aligns with the first visible band.
    pub row_gap: i32,
    pub dpi: i32,
    /// M12/G1: inner margin ring; the scrollbar track/thumb column sits inside
    /// it. `0` reproduces the pre-M12 geometry exactly.
    pub margin: i32,
    pub show_scrollbar: bool,
}

/// Mutable list view state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListState {
    pub row_count: usize,
    pub visible_rows: usize,
    pub selected: usize,
    pub scroll_top: usize,
}

impl ListState {
    pub fn new() -> Self {
        Self {
            row_count: 0,
            visible_rows: 1,
            selected: 0,
            scroll_top: 0,
        }
    }

    /// Resets to a fresh result set (selection goes to the first row).
    pub fn reset(&mut self, row_count: usize, visible_rows: usize) {
        self.row_count = row_count;
        self.visible_rows = visible_rows.max(1);
        self.selected = 0;
        self.scroll_top = 0;
        self.ensure_visible();
    }

    /// Updates metrics after the row count / viewport changes while trying to
    /// keep the current selection visible (used after async file results and
    /// row deletion).
    pub fn set_metrics(&mut self, row_count: usize, visible_rows: usize) {
        self.row_count = row_count;
        self.visible_rows = visible_rows.max(1);
        if row_count == 0 {
            self.selected = 0;
            self.scroll_top = 0;
            return;
        }
        if self.selected >= row_count {
            self.selected = row_count - 1;
        }
        self.clamp_scroll();
        self.ensure_visible();
    }

    pub fn max_scroll(&self) -> usize {
        self.row_count.saturating_sub(self.visible_rows)
    }

    fn clamp_scroll(&mut self) {
        self.scroll_top = self.scroll_top.min(self.max_scroll());
    }

    /// Scrolls so the selected row lies inside the visible window.
    pub fn ensure_visible(&mut self) {
        if self.row_count == 0 {
            self.scroll_top = 0;
            return;
        }
        let visible = self.visible_rows.max(1);
        if self.selected < self.scroll_top {
            self.scroll_top = self.selected;
        } else if self.selected >= self.scroll_top + visible {
            self.scroll_top = self.selected + 1 - visible;
        }
        self.clamp_scroll();
    }

    pub fn set_selected(&mut self, index: usize) {
        if index < self.row_count {
            self.selected = index;
            self.ensure_visible();
        }
    }

    /// Moves the selection by `delta` rows, wrapping at both ends (Up/Down
    /// cycling and Tab).
    pub fn move_wrap(&mut self, delta: i32) {
        if self.row_count == 0 {
            return;
        }
        let n = self.row_count as i32;
        let next = ((self.selected as i32 + delta) % n + n) % n;
        self.selected = next as usize;
        self.ensure_visible();
    }

    /// Moves the selection by one page (`dir` = -1 up, +1 down), clamped.
    pub fn page(&mut self, dir: i32) {
        if self.row_count == 0 {
            return;
        }
        let step = self.visible_rows.max(1) as i32 * dir;
        let max = self.row_count as i32 - 1;
        let next = (self.selected as i32 + step).clamp(0, max);
        self.selected = next as usize;
        self.ensure_visible();
    }

    /// Scrolls by wheel notches (`steps` > 0 scrolls up). The selection is
    /// kept; keyboard navigation later re-reveals it.
    pub fn wheel(&mut self, steps: i32, lines_per_notch: i32) {
        if self.row_count == 0 {
            return;
        }
        let lines = steps.saturating_mul(lines_per_notch.max(1));
        let next = self.scroll_top as i64 - lines as i64;
        self.scroll_top = next.clamp(0, self.max_scroll() as i64) as usize;
    }

    /// Number of rows that would currently be drawn.
    /// M8/A4: scroll offset keeping an anchor row in the same on-screen slot
    /// after a rebuild. `anchor_new_index` is the anchor row's index in the
    /// NEW list (identity lookup done by the caller) and `anchor_offset` the
    /// rows it sat below the viewport top BEFORE the rebuild. When the anchor
    /// vanished, `fallback_scroll` is used (clamped). Pure function so the
    /// state machine is unit-testable without a window.
    pub fn anchored_scroll_top(
        anchor_new_index: Option<usize>,
        anchor_offset: usize,
        fallback_scroll: usize,
        row_count: usize,
        visible_rows: usize,
    ) -> usize {
        let visible = visible_rows.max(1);
        let max_scroll = row_count.saturating_sub(visible);
        let target = match anchor_new_index {
            Some(index) => index.saturating_sub(anchor_offset),
            None => fallback_scroll,
        };
        target.min(max_scroll)
    }

    pub fn displayed_rows(&self) -> usize {
        self.visible_range().len()
    }

    /// Half-open range of rows intersecting the viewport.
    pub fn visible_range(&self) -> std::ops::Range<usize> {
        let start = self.scroll_top.min(self.row_count);
        let end = start
            .saturating_add(self.visible_rows.max(1))
            .min(self.row_count);
        start..end
    }

    /// Maps a client y coordinate inside the dropdown to a row index.
    /// M14/J8: rows begin `gap` below `box_height` (the search-box split);
    /// the inter-row gap belongs to the row ABOVE it (pitch unchanged), and
    /// points inside the input band or the top split return `None`.
    pub fn hit_test(&self, y: i32, box_height: i32, row_height: i32, gap: i32) -> Option<usize> {
        let gap = gap.max(0);
        if row_height <= 0 || y < box_height + gap {
            return None;
        }
        let offset = ((y - box_height - gap) / row_height).max(0) as usize;
        if offset >= self.visible_rows.max(1) {
            return None;
        }
        let index = self.scroll_top + offset;
        (index < self.row_count).then_some(index)
    }

    /// Width of the custom scrollbar column at the current DPI. M7/T1: the
    /// user round-2 feedback asked for a clearly grabbable bar — roughly a
    /// fifth of the row height, clamped to 10..22 logical px (was 6..14).
    /// Painting, hit-testing and drag mapping all consume this one function.
    pub fn scrollbar_width(
        row_height: i32,
        dpi: i32,
        show_scrollbar: bool,
        max_scroll: usize,
    ) -> i32 {
        if !show_scrollbar || max_scroll == 0 {
            return 0;
        }
        let dpi = if dpi <= 0 { 96 } else { dpi };
        ((row_height / 5).clamp(10, 22) * dpi / 96).max(4)
    }

    /// Complete hit-test geometry for the scrollbar shown by `render`.
    pub fn scrollbar_layout(&self, frame: &PopupFrame) -> Option<ScrollbarLayout> {
        let bar_width = Self::scrollbar_width(
            frame.row_height,
            frame.dpi,
            frame.show_scrollbar,
            self.max_scroll(),
        );
        let m = frame.margin.max(0);
        // M14/J8: the track starts below the search-box/row split gap (the
        // old literal `+ 2` IS the 96-DPI row gap).
        let track_top = m + frame.box_height + frame.row_gap.max(0);
        let track_bottom = (frame.height - m - frame.border - 2).max(track_top);
        let track_height = track_bottom - track_top;
        if bar_width <= 0 || track_height <= 0 || self.row_count == 0 {
            return None;
        }
        let dpi = if frame.dpi <= 0 { 96 } else { frame.dpi };
        let min_thumb = ((frame.row_height / 2).max(8) * dpi / 96).max(6);
        let metrics = self.scrollbar_metrics(track_top, track_height, min_thumb)?;
        Some(ScrollbarLayout {
            left: frame.width - m - frame.border - bar_width - SCROLLBAR_COLUMN_GAP,
            width: bar_width,
            track_top,
            track_height,
            thumb_top: metrics.thumb_y,
            thumb_height: metrics.thumb_h,
            max_scroll: self.max_scroll(),
        })
    }

    /// Hit-tests the scrollbar before any row action. Points outside return
    /// `None`; no arrows are drawn, so only thumb and track are interactive.
    pub fn hit_test_scrollbar(layout: &ScrollbarLayout, x: i32, y: i32) -> Option<ScrollbarHit> {
        if x < layout.left
            || x >= layout.left + layout.width
            || y < layout.track_top
            || y >= layout.track_top + layout.track_height
        {
            return None;
        }
        if y >= layout.thumb_top && y < layout.thumb_top + layout.thumb_height {
            Some(ScrollbarHit::Thumb)
        } else if y < layout.thumb_top {
            Some(ScrollbarHit::TrackAbove)
        } else {
            Some(ScrollbarHit::TrackBelow)
        }
    }

    /// Maps a captured drag point to a scroll offset. `offset` is the original
    /// `mouse_y - thumb_top`, allowing the thumb to remain under the cursor.
    pub fn scroll_top_for_drag(layout: &ScrollbarLayout, y: i32, offset: i32) -> Option<usize> {
        if layout.max_scroll == 0 {
            return None;
        }
        let track_end = layout.track_top + layout.track_height - layout.thumb_height;
        let desired = (y - offset).clamp(layout.track_top, track_end);
        let travel = (track_end - layout.track_top).max(1) as f64;
        let ratio = (desired - layout.track_top) as f64 / travel;
        Some((ratio * layout.max_scroll as f64).round() as usize)
    }

    /// Scrollbar thumb geometry when scrolling is possible.
    pub fn scrollbar_metrics(
        &self,
        track_y: i32,
        track_h: i32,
        min_thumb: i32,
    ) -> Option<ScrollbarMetrics> {
        let max_scroll = self.max_scroll();
        if max_scroll == 0 || track_h <= 0 || self.row_count == 0 {
            return None;
        }
        let ratio = self.visible_rows as f64 / self.row_count as f64;
        let thumb_h = ((track_h as f64 * ratio).round() as i32)
            .max(min_thumb)
            .min(track_h);
        let travel = (track_h - thumb_h).max(0);
        let thumb_y =
            track_y + (travel as f64 * self.scroll_top as f64 / max_scroll as f64).round() as i32;
        Some(ScrollbarMetrics {
            track_y,
            track_h,
            thumb_y,
            thumb_h,
        })
    }

    /// Hover takeover rule: the mouse only changes the selection when its
    /// coordinates actually changed since the last mouse event, so a
    /// stationary cursor never fights keyboard navigation.
    pub fn mouse_takeover(last: Option<(i32, i32)>, current: (i32, i32)) -> bool {
        last != Some(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m8a4_anchored_scroll_top_keeps_the_anchor_slot() {
        // Anchor found at new index 127, it was 8 rows below the top before:
        // viewport top must move to 119 so the anchor paints in the same slot.
        assert_eq!(
            ListState::anchored_scroll_top(Some(127), 8, 42, 200, 10),
            119
        );
        // Anchor near the very top: saturating, never negative.
        assert_eq!(ListState::anchored_scroll_top(Some(3), 8, 42, 200, 10), 0);
        // Anchor gone -> fallback, clamped to the new max scroll.
        assert_eq!(ListState::anchored_scroll_top(None, 0, 42, 200, 10), 42);
        assert_eq!(ListState::anchored_scroll_top(None, 0, 500, 100, 10), 90);
        // Row count below one viewport: scroll must pin at 0.
        assert_eq!(ListState::anchored_scroll_top(Some(4), 2, 0, 6, 10), 0);
        let mut list = ListState::new();
        list.row_count = 200;
        list.visible_rows = 10;
        list.scroll_top = ListState::anchored_scroll_top(Some(127), 8, 42, 200, 10);
        assert_eq!(list.scroll_top, 119);
        assert_eq!(list.max_scroll(), 190);
    }

    #[test]
    fn wrap_navigation_cycles_both_directions() {
        let mut list = ListState::new();
        list.reset(5, 3);
        list.move_wrap(-1);
        assert_eq!(list.selected, 4);
        assert_eq!(list.scroll_top, 2);
        list.move_wrap(1);
        assert_eq!(list.selected, 0);
        assert_eq!(list.scroll_top, 0);
        list.move_wrap(1);
        assert_eq!(list.selected, 1);
    }

    #[test]
    fn virtualization_only_exposes_visible_range() {
        let mut list = ListState::new();
        list.reset(500, 7);
        assert_eq!(list.displayed_rows(), 7);
        assert_eq!(list.visible_range(), 0..7);
        list.move_wrap(10);
        assert_eq!(list.visible_range(), 4..11);
        list.set_selected(499);
        assert_eq!(list.visible_range(), 493..500);
        assert_eq!(list.displayed_rows(), 7);
    }

    #[test]
    fn page_moves_clamped_by_viewport() {
        let mut list = ListState::new();
        list.reset(20, 5);
        list.page(1);
        assert_eq!(list.selected, 5);
        assert_eq!(list.scroll_top, 1);
        for _ in 0..10 {
            list.page(1);
        }
        assert_eq!(list.selected, 19);
        assert_eq!(list.visible_range(), 15..20);
        for _ in 0..10 {
            list.page(-1);
        }
        assert_eq!(list.selected, 0);
        assert_eq!(list.scroll_top, 0);
    }

    #[test]
    fn wheel_scrolls_and_clamps_without_moving_selection() {
        let mut list = ListState::new();
        list.reset(30, 5);
        list.set_selected(2);
        list.wheel(-2, WHEEL_LINES_PER_NOTCH);
        assert_eq!(list.scroll_top, 6);
        assert_eq!(list.selected, 2);
        list.wheel(100, WHEEL_LINES_PER_NOTCH);
        assert_eq!(list.scroll_top, 0);
        list.wheel(-100, WHEEL_LINES_PER_NOTCH);
        assert_eq!(list.scroll_top, list.max_scroll());
        assert_eq!(list.scroll_top, 25);
    }

    #[test]
    fn hit_test_maps_rows_and_ignores_search_box_and_empty_space() {
        let mut list = ListState::new();
        list.reset(10, 5);
        assert_eq!(list.hit_test(51, 52, 52, 0), None);
        assert_eq!(list.hit_test(52, 52, 52, 0), Some(0));
        assert_eq!(list.hit_test(52 + 51, 52, 52, 0), Some(0));
        assert_eq!(list.hit_test(52 + 52, 52, 52, 0), Some(1));
        assert_eq!(list.hit_test(52 + 52 * 4, 52, 52, 0), Some(4));
        assert_eq!(list.hit_test(52 + 52 * 5, 52, 52, 0), None);
        list.wheel(-1, 2);
        assert_eq!(list.scroll_top, 2);
        assert_eq!(list.hit_test(52, 52, 52, 0), Some(2));
    }

    #[test]
    fn hit_test_returns_none_past_last_row() {
        let mut list = ListState::new();
        list.reset(2, 5);
        assert_eq!(list.hit_test(52, 52, 52, 0), Some(0));
        assert_eq!(list.hit_test(52 * 2, 52, 52, 0), Some(1));
        assert_eq!(list.hit_test(52 * 3, 52, 52, 0), None);
    }

    #[test]
    fn set_metrics_clamps_selection_after_rows_shrink() {
        let mut list = ListState::new();
        list.reset(10, 4);
        list.set_selected(9);
        assert_eq!(list.visible_range(), 6..10);
        list.set_metrics(3, 4);
        assert_eq!(list.selected, 2);
        assert_eq!(list.scroll_top, 0);
        assert_eq!(list.visible_range(), 0..3);
        list.set_metrics(0, 4);
        assert_eq!(list.selected, 0);
        assert_eq!(list.visible_range(), 0..0);
    }

    #[test]
    fn scrollbar_width_uses_widened_m7_t1_band() {
        // M7/T1: (row_h / 5).clamp(10, 22) * dpi / 96.
        assert_eq!(ListState::scrollbar_width(50, 96, true, 10), 10);
        assert_eq!(ListState::scrollbar_width(10, 96, true, 10), 10);
        assert_eq!(ListState::scrollbar_width(120, 96, true, 10), 22);
        assert_eq!(ListState::scrollbar_width(100, 96, true, 10), 20);
        assert_eq!(ListState::scrollbar_width(50, 144, true, 10), 15);
        assert_eq!(ListState::scrollbar_width(50, 96, false, 10), 0);
        assert_eq!(ListState::scrollbar_width(50, 96, true, 0), 0);
    }

    #[test]
    fn scrollbar_metrics_track_scroll_position() {
        let mut list = ListState::new();
        list.reset(100, 10);
        let top = list.scrollbar_metrics(0, 200, 16).expect("scrollable");
        assert_eq!(top.thumb_y, 0);
        assert_eq!(top.thumb_h, 20);
        list.set_selected(99);
        let bottom = list.scrollbar_metrics(0, 200, 16).expect("scrollable");
        assert_eq!(bottom.thumb_y, 180);
        assert_eq!(bottom.thumb_h, 20);
        list.reset(5, 10);
        assert!(list.scrollbar_metrics(0, 200, 16).is_none());
    }

    #[test]
    fn scrollbar_layout_hit_tests_thumb_and_track_before_rows() {
        let frame = PopupFrame {
            width: 500,
            border: 2,
            box_height: 52,
            height: 362,
            row_height: 52,
            row_gap: 2,
            dpi: 96,
            margin: 0,
            show_scrollbar: true,
        };
        let mut list = ListState::new();
        list.reset(100, 10);
        let layout = list.scrollbar_layout(&frame).expect("scrollbar layout");
        // M7/T1 widened band: 52/5 clamps to 10 (was 6), so left =
        // 500 - 2 - 10 - 2 = 486; the probe x=493 still lands mid-thumb.
        assert_eq!(layout.width, 10);
        assert_eq!(layout.left, 486);
        assert_eq!(layout.track_top, 54);
        assert_eq!(layout.track_height, 304);
        assert_eq!(
            ListState::hit_test_scrollbar(&layout, 493, 54),
            Some(ScrollbarHit::Thumb)
        );
        list.set_selected(50);
        let mid = list.scrollbar_layout(&frame).expect("scrollable mid");
        assert_eq!(
            ListState::hit_test_scrollbar(&mid, 493, mid.thumb_top - 5),
            Some(ScrollbarHit::TrackAbove)
        );
        assert_eq!(
            ListState::hit_test_scrollbar(&mid, 493, mid.thumb_top + mid.thumb_height + 5),
            Some(ScrollbarHit::TrackBelow)
        );
        assert_eq!(
            ListState::hit_test_scrollbar(&mid, 480, mid.thumb_top),
            None
        );
    }

    #[test]
    fn scrollbar_drag_maps_to_scroll_offset() {
        let frame = PopupFrame {
            width: 500,
            border: 2,
            box_height: 52,
            height: 362,
            row_height: 52,
            row_gap: 2,
            dpi: 96,
            margin: 0,
            show_scrollbar: true,
        };
        let mut list = ListState::new();
        list.reset(100, 10);
        let layout = list.scrollbar_layout(&frame).expect("layout");
        let top = ListState::scroll_top_for_drag(&layout, layout.thumb_top + 4, 4);
        assert_eq!(top, Some(0));
        let bottom =
            ListState::scroll_top_for_drag(&layout, layout.track_top + layout.track_height - 1, 4);
        assert_eq!(bottom, Some(90));
        let dragged = ListState::scroll_top_for_drag(&layout, layout.thumb_top + 8, 4);
        assert_eq!(dragged, Some(1), "thumb moves by its mapped ratio");
        let outside = ListState::scroll_top_for_drag(&layout, -1000, 0);
        assert_eq!(outside, Some(0), "captured drags clamp to the track");
    }

    #[test]
    fn m12g1_margin_insets_the_scrollbar_frame() {
        let base = PopupFrame {
            width: 500,
            border: 2,
            box_height: 52,
            height: 362,
            row_height: 52,
            row_gap: 2,
            dpi: 96,
            margin: 0,
            show_scrollbar: true,
        };
        let mut list = ListState::new();
        list.reset(100, 10);
        let plain = list.scrollbar_layout(&base).expect("margin 0 layout");
        let ringed = list
            .scrollbar_layout(&PopupFrame { margin: 8, ..base })
            .expect("margin 8 layout");
        // Track starts 8px lower and ends 8px higher (drop area shrink).
        assert_eq!(ringed.track_top, plain.track_top + 8);
        assert_eq!(
            ringed.track_height + 16,
            plain.track_height,
            "both ring sides subtracted"
        );
        // The bar column moves 8px left, staying inside the ring.
        assert_eq!(ringed.left, plain.left - 8);
        assert_eq!(ringed.width, plain.width);
        // hit_test treats the ring as non-row space via the combined offset
        // (window passes margin + box_height as box_height).
        assert_eq!(list.hit_test(8 + 52 - 1, 8 + 52, 52, 0), None);
        assert_eq!(list.hit_test(8 + 52, 8 + 52, 52, 0), Some(0));
    }

    #[test]
    fn m14j8_hit_test_respects_the_row_band_gap() {
        // M14/J8: rows begin `gap` below the input band; the inter-row gap
        // belongs to the row ABOVE (pitch semantics unchanged); the top split
        // belongs to NO row; `gap = 0` reproduces the old mapping exactly.
        let mut list = ListState::new();
        list.reset(10, 5);
        assert_eq!(list.hit_test(53, 52, 52, 2), None, "inside the top split");
        assert_eq!(list.hit_test(54, 52, 52, 2), Some(0), "first band at +gap");
        assert_eq!(list.hit_test(54 + 49, 52, 52, 2), Some(0));
        assert_eq!(
            list.hit_test(52 + 52, 52, 52, 2),
            Some(0),
            "inter-row gap belongs to the row above"
        );
        assert_eq!(list.hit_test(52 + 54, 52, 52, 2), Some(1));
        assert_eq!(
            list.hit_test(54, 52, 52, 0),
            Some(0),
            "gap 0 = old geometry"
        );
        // The scrollbar track begins below the split (window feeds one gap).
        let frame = PopupFrame {
            width: 500,
            border: 2,
            box_height: 52,
            height: 362,
            row_height: 52,
            row_gap: 4,
            dpi: 96,
            margin: 0,
            show_scrollbar: true,
        };
        let layout = list.scrollbar_layout(&frame).expect("layout");
        assert_eq!(layout.track_top, 56, "box + row_gap");
    }

    #[test]
    fn mouse_takeover_requires_coordinate_change() {
        assert!(ListState::mouse_takeover(None, (10, 20)));
        assert!(!ListState::mouse_takeover(Some((10, 20)), (10, 20)));
        assert!(ListState::mouse_takeover(Some((10, 20)), (11, 20)));
    }
}
