//! What a catalogue page shows around its listing, the same on every page (Apps, Nightly, Fonts,
//! Extensions): the removable filter chips under the toolbar, and what stands in for the listing
//! when there is nothing to list ([`empty`]), when it is still loading ([`loading`]) or when it
//! could not be loaded ([`error`]). A page supplies only the text and acts on the click.
//!
//! Invariants: colours come only from [`Tokens`]; a chip's accessible name is its text followed
//! by " ×"; the stand-ins are centred in the page's column, under the same clear space.

use crate::controls::Controls as _;
use egui::{RichText, Ui};

use crate::theme::Tokens;
use crate::widgets;

/// Clear space above a stand-in for the listing.
const STAND_IN_TOP: f32 = 40.0;

/// One active filter as a removable chip: `text` and a "×". Returns whether it was pressed, which
/// removes the filter. The one place a page rounds a corner: 2 px.
pub(crate) fn chip(ui: &mut Ui, text: &str) -> bool {
    ui.scope(|ui| {
        crate::theme::text_on_controls(ui);
        ui.add(crate::controls::Action::new(RichText::new(format!("{text} ×")).size(12.0))).clicked()
    })
    .inner
}

/// The link after the chips that removes every filter. Returns whether it was pressed.
pub(crate) fn clear_all(ui: &mut Ui) -> bool {
    ui.text_link(tl!("Clear all")).clicked()
}

/// What a page shows when nothing matches: `text`, centred and muted.
pub(crate) fn empty(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.add_space(STAND_IN_TOP);
    ui.vertical_centered(|ui| {
        widgets::hud(ui, text, t.muted);
    });
}

/// What a page shows while its listing loads.
pub(crate) fn loading(ui: &mut Ui) {
    ui.add_space(STAND_IN_TOP);
    ui.vertical_centered(|ui| {
        crate::widgets::busy_spinner(ui, None, None);
    });
}

/// What a page shows when its listing could not be loaded: `message` (when there is one) and a
/// Retry button. Returns whether Retry was pressed.
pub(crate) fn error(ui: &mut Ui, message: Option<&str>) -> bool {
    let t = Tokens::get(ui.ctx());
    ui.add_space(STAND_IN_TOP);
    ui.vertical_centered(|ui| {
        if let Some(message) = message {
            ui.caption(RichText::new(message).color(t.muted));
            ui.add_space(8.0);
        }
        widgets::button(ui, tl!("Retry"), widgets::Kind::Secondary, 0.0).clicked()
    })
    .inner
}
