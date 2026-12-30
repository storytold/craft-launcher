//! Back to top, shared by every page whose toolbar scrolls away with its content (Apps and
//! Nightly), so the two pages behave the same (Jeremy, 05/12).
//!
//! A page calls [`scroll`] on its scroll area before showing it, and [`button`] after it once its
//! toolbar is out of sight, both with the same `key`. The press is carried over one frame because
//! a scroll area takes a new offset only when it is built.

use egui::{Rect, Ui, vec2};

/// Side of the square button, and its gap above the page's bottom edge.
const SIZE: f32 = 36.0;
const GAP: f32 = 16.0;

/// `area`, sent back to its top if [`button`] was pressed last frame.
pub(crate) fn scroll(ctx: &egui::Context, key: &'static str, area: egui::ScrollArea) -> egui::ScrollArea {
    if ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::unique(("back-to-top", key)))).is_some() { area.vertical_scroll_offset(0.0) } else { area }
}

/// The Back to top icon, drawn over the page with its bottom right `GAP` above `corner` (the
/// bottom right of the content column). Draw it after the scroll area, so it lies above the
/// content for the pointer.
pub(crate) fn button(ui: &mut Ui, key: &'static str, corner: egui::Pos2) {
    let slot = Rect::from_min_size(corner - vec2(SIZE, SIZE + GAP), vec2(SIZE, SIZE));
    let pressed = ui.scope_builder(egui::UiBuilder::new().max_rect(slot), |ui| crate::bar::icon_button(ui, "arrow-up", tl!("Back to top"))).inner;
    if pressed.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(("back-to-top", key)), true));
        ui.ctx().request_repaint();
    }
}
