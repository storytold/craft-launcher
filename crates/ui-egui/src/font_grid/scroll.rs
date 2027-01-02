//! The even rows of a Fonts view inside the page shell's scroll area: only the rows in sight are
//! drawn ([`rows`]), and the view holds on the same font while its layout changes. The preview
//! size slider changes the row height and, in the grid, how many cards share a row, and a plain
//! pixel offset would then show different fonts.
//!
//! Invariants: the rows drawn cover the visible part of the list and never leave it. While the
//! layout keeps changing (a slider drag), the held font does not move, so dragging there and back
//! returns to the same place. It is read from the scroll offset again only on a frame whose
//! layout matches the last one, which is when the user has scrolled.

use egui::{Context, Id, Rangef, Rect, Ui, vec2};

/// What decides where an item sits in a scrolled view of even rows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Layout {
    /// Items per row.
    pub columns: usize,
    /// Distance from one row's top to the next row's.
    pub pitch: f32,
}

impl Layout {
    /// The first item of the row at the top of the view, and how far that row is scrolled past
    /// (0 to 1).
    fn top(self, offset: f32) -> (usize, f32) {
        let rows = if self.pitch > 0.0 { (offset / self.pitch).max(0.0) } else { 0.0 };
        (rows.floor() as usize * self.columns, rows.fract())
    }

    /// The offset that puts `item`'s row at the top of the view, scrolled past by `part`.
    fn offset(self, item: usize, part: f32) -> f32 {
        ((item / self.columns.max(1)) as f32 + part) * self.pitch
    }
}

#[derive(Clone, Copy)]
struct Held {
    layout: Layout,
    item: usize,
    part: f32,
}

/// The scroll offset to force this frame: `Some` when the layout differs from the last frame's.
pub(super) fn restore(ctx: &Context, id: Id, now: Layout) -> Option<f32> {
    let held = ctx.data(|data| data.get_temp::<Held>(id))?;
    (held.layout != now).then(|| now.offset(held.item, held.part))
}

/// Records the frame's layout, and the font at the top of the view unless the layout just changed.
pub(super) fn remember(ctx: &Context, id: Id, now: Layout, offset: f32) {
    ctx.data_mut(|data| {
        let (item, part) = match data.get_temp::<Held>(id) {
            Some(held) if held.layout != now => (held.item, held.part),
            _ => now.top(offset),
        };
        data.insert_temp(id, Held { layout: now, item, part });
    });
}

/// The rows of a list that are in sight, and where each one is.
pub(super) struct Rows {
    /// The rows to draw.
    pub range: std::ops::Range<usize>,
    area: Rect,
    pitch: f32,
    height: f32,
}

impl Rows {
    /// Where `row` is drawn.
    pub(super) fn rect(&self, row: usize) -> Rect {
        Rect::from_min_size(self.area.min + vec2(0.0, row as f32 * self.pitch), vec2(self.area.width(), self.height))
    }
}

/// The rows, out of `count`, that a view spanning `view` shows of a list starting at `top` with
/// `pitch` between row tops. A row partly in sight counts.
fn visible(top: f32, view: Rangef, pitch: f32, count: usize) -> std::ops::Range<usize> {
    if pitch <= 0.0 || count == 0 {
        return 0..0;
    }
    let first = (((view.min - top) / pitch).floor().max(0.0) as usize).min(count);
    let last = (((view.max - top) / pitch).ceil().max(0.0) as usize).min(count);
    first..last.max(first)
}

/// Takes the room `count` rows `height` tall need in the page's scroll area and returns the ones
/// in sight. `layout.pitch` is the distance between row tops; `id` names the view, so it holds on
/// the same font when `layout` changes.
pub(super) fn rows(ui: &mut Ui, id: Id, layout: Layout, height: f32, count: usize) -> Rows {
    let gap = (layout.pitch - height).max(0.0);
    let total = (count as f32 * layout.pitch - gap).max(0.0);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), total), egui::Sense::hover());
    let view = ui.clip_rect().y_range();
    // How far the list is scrolled past the top of the view.
    let offset = (view.min - area.top()).max(0.0);
    if let Some(wanted) = restore(ui.ctx(), id, layout) {
        // The shell's scroll area takes this at the end of the frame. Content moves down for a
        // positive value, so a larger offset is a negative move.
        ui.scroll_with_delta_animation(vec2(0.0, offset - wanted), egui::style::ScrollAnimation::none());
    }
    remember(ui.ctx(), id, layout, offset);
    Rows { range: visible(area.top(), view, layout.pitch, count), area, pitch: layout.pitch, height }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rows_drawn_cover_the_view_and_stay_inside_the_list() {
        let (pitch, count) = (50.0, 40);
        for scrolled in [0.0, 10.0, 49.0, 50.0, 725.0, 1900.0, 5000.0] {
            let view = Rangef::new(100.0, 400.0);
            let top = 100.0 - scrolled;
            let range = visible(top, view, pitch, count);
            assert!(range.end <= count, "{scrolled}: {range:?} leaves the list");
            for row in 0..count {
                let (row_top, row_bottom) = (top + row as f32 * pitch, top + (row + 1) as f32 * pitch);
                let in_sight = row_bottom > view.min && row_top < view.max;
                assert!(!in_sight || range.contains(&row), "{scrolled}: row {row} is in sight but not in {range:?}");
            }
            assert!(range.len() <= 8, "{scrolled}: {range:?} draws rows far out of sight");
        }
        assert!(visible(900.0, Rangef::new(100.0, 400.0), pitch, count).is_empty(), "a list below the view draws nothing");
        assert!(visible(0.0, Rangef::new(100.0, 400.0), 0.0, count).is_empty());
    }

    fn frame(ctx: &Context, id: Id, layout: Layout, scrolled: f32) -> f32 {
        let offset = restore(ctx, id, layout).unwrap_or(scrolled);
        remember(ctx, id, layout, offset);
        offset
    }

    #[test]
    fn the_top_font_stays_in_the_top_row_when_the_layout_changes() {
        let (ctx, id) = (Context::default(), Id::unique("held"));
        let three = Layout { columns: 3, pitch: 174.0 };
        let offset = frame(&ctx, id, three, 174.0 * 40.5);
        let (item, _) = three.top(offset);
        for layout in [Layout { columns: 2, pitch: 210.0 }, Layout { columns: 1, pitch: 300.0 }, Layout { columns: 6, pitch: 174.0 }] {
            let (first, _) = layout.top(frame(&ctx, id, layout, offset));
            assert!((first..first + layout.columns).contains(&item), "{layout:?}: item {item} left the top row, which starts at {first}");
        }
    }

    #[test]
    fn a_drag_there_and_back_returns_to_the_same_offset() {
        let (ctx, id) = (Context::default(), Id::unique("held"));
        let start = Layout { columns: 3, pitch: 174.0 };
        let before = frame(&ctx, id, start, 174.0 * 7.25);
        for layout in [Layout { columns: 2, pitch: 190.0 }, Layout { columns: 1, pitch: 274.0 }, Layout { columns: 2, pitch: 190.0 }] {
            frame(&ctx, id, layout, before);
        }
        let after = frame(&ctx, id, start, before);
        assert!((after - before).abs() < 0.5, "the view moved from {before} to {after}");
    }

    #[test]
    fn scrolling_with_no_layout_change_is_left_alone() {
        let (ctx, id) = (Context::default(), Id::unique("held"));
        let layout = Layout { columns: 3, pitch: 174.0 };
        frame(&ctx, id, layout, 0.0);
        assert_eq!(restore(&ctx, id, layout), None);
    }
}
