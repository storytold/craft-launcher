//! The boxes and rules every page draws the same way: the flat surface box ([`surface`]), the
//! sunken note box ([`sunken`]) and the 1 px divider ([`rule`], [`rule_at`]). A page chooses only
//! the room inside a box and what goes in it. Cards add their hover edge on top of [`surface`]
//! (`card_parts.rs`), tables their own outline (`table.rs`), and dialogs use `sheet::frame`.
//!
//! Invariants: colours come only from [`Tokens`]; corners are square; a rule is 1 px in the
//! divider colour and takes no pointer input.

use egui::{Frame, Rangef, Rect, Ui};

use crate::theme::Tokens;

/// A flat box on the page: the surface fill inside a hairline. The caller sets the inner margin.
pub(crate) fn surface(t: &Tokens) -> Frame {
    Frame::new().fill(t.surface).stroke(t.hairline())
}

/// A note set into the page: the sunken fill, no outline, 12 px of room inside.
pub(crate) fn sunken(t: &Tokens) -> Frame {
    Frame::new().fill(t.sunken).inner_margin(12)
}

/// A divider across the room that is left, between groups of content. Only the Fonts page uses
/// it so far, and the web build has no Fonts page.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    rule_at(ui, rect.x_range(), rect.bottom());
}

/// A divider painted where the caller places it: 1 px across `x`, its lower edge at `bottom`.
/// Takes no room in the layout.
pub(crate) fn rule_at(ui: &Ui, x: impl Into<Rangef>, bottom: f32) {
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(Rect::from_x_y_ranges(x, bottom - 1.0..=bottom), 0.0, t.table_divider);
}
