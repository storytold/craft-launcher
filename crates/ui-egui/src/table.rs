//! The look every table shares (the Apps table, the Fonts list, the Extensions list): one frame,
//! one heading row, one divider and one row hover. A page lays out its own columns and cells and
//! takes these parts from here, so the tables read as one; a new shared part of a table goes
//! here, not into one page.
//!
//! Invariants: the frame is the surface inside a 1 px `table_outline`; the heading row is
//! [`HEADER_H`] tall on `table_header`, with the outline colour under it; rows are divided by a
//! 1 px `table_divider` from one frame edge to the other. Colours come only from [`Tokens`].

use egui::{Rangef, Rect, Ui};

use crate::theme::Tokens;

/// The room between the frame and a table's first and last column.
pub(crate) const SIDE: i8 = 19;
/// The height of the heading row.
pub(crate) const HEADER_H: f32 = 33.0;
/// The height of a row that holds one icon and up to two lines of text (the Apps table, the
/// Extensions list).
pub(crate) const ROW_H: f32 = 54.0;

/// The frame around a table, with `side` room left and right of its content ([`SIDE`], or 0 for a
/// table that places its own columns from edge to edge).
pub(crate) fn frame<R>(ui: &mut Ui, side: i8, add_contents: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let t = Tokens::get(ui.ctx());
    egui::Frame::new()
        .fill(t.surface)
        .stroke(egui::Stroke::new(1.0, t.table_outline))
        .inner_margin(egui::Margin::symmetric(side, 0))
        .show(ui, add_contents)
}

/// The heading row's band at `rect` (from one frame edge to the other, [`HEADER_H`] tall): its
/// fill, and the outline colour along its bottom. Paint it before the headings.
pub(crate) fn header_band(ui: &Ui, rect: Rect) {
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(rect, 0.0, t.table_header);
    ui.painter().rect_filled(rect.with_min_y(rect.bottom() - 1.0), 0.0, t.table_outline);
}

/// A column's heading.
pub(crate) fn heading(ui: &mut Ui, label: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    crate::widgets::hud(ui, label, t.table_heading())
}

/// The divider under a row: 1 px across `x`, its lower edge at `bottom`.
pub(crate) fn rule(ui: &Ui, x: impl Into<Rangef>, bottom: f32) {
    crate::boxes::rule_at(ui, x, bottom);
}

/// The fill of the row under the pointer.
// The web build has no Fonts page, the only caller so far.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn row_hover(ui: &Ui, rect: Rect) {
    if ui.rect_contains_pointer(rect) {
        let t = Tokens::get(ui.ctx());
        ui.painter().rect_filled(rect, 0.0, t.table_row_hover);
    }
}
