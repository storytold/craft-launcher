//! The type of a Classic card (`card_classic`, `nightly_classic`): the faces the launcher drew its
//! cards with before the design system (v0.20.9). The name is in Archivo, the texts in Inter, and
//! the strip, the badges and the buttons in Geist Mono capitals. Every other part of the
//! launcher, a Modern card included, stays in Figtree (`theme_faces`).
//!
//! A card marks its [`Ui`] with [`mark`], and the shared widgets ask [`is_classic`] for theirs, so
//! a Classic card uses the same buttons, labels and badges as everything else.
//!
//! Invariant: the mark reaches the parts inside the card and nothing that opens from it. A menu or
//! a tooltip is an area of its own, with no parent in the `Ui` stack, so it keeps the house type.

use egui::class::HasClasses as _;
use egui::{FontFamily, Ui, UiBuilder};

use crate::theme_faces::{CLASSIC_BODY, CLASSIC_DISPLAY, CLASSIC_MONO, CLASSIC_MONO_BOLD};

const CLASS: &str = "launcher-classic-card";

/// The size of the name, the tagline, the headline and the small lines on a Classic card.
pub(crate) const NAME: f32 = 22.0;
pub(crate) const TAGLINE: f32 = 13.5;
pub(crate) const TEXT: f32 = 13.0;
pub(crate) const SMALL: f32 = 12.5;

/// A button's label: its size, and the room between its letters (0.12 em).
pub(crate) const BUTTON_SIZE: f32 = 11.0;
pub(crate) const BUTTON_SPACING: f32 = BUTTON_SIZE * 0.12;
/// The room between the letters of a label (0.15 em).
const LABEL_SPACING: f32 = crate::skin::HUD_SIZE * 0.15;

/// `builder` for a `Ui` whose parts are drawn in the Classic card's type while `classic`.
pub(crate) fn mark(mut builder: UiBuilder, classic: bool) -> UiBuilder {
    builder.set_class(CLASS, classic);
    builder
}

pub(crate) fn is_classic(ui: &Ui) -> bool {
    ui.stack().has_class(CLASS)
}

/// The family of a card's texts.
pub(crate) fn body(ui: &Ui) -> FontFamily {
    if is_classic(ui) { CLASSIC_BODY.family() } else { FontFamily::Proportional }
}

/// The family of a label or a badge, and the room between a label's letters.
pub(crate) fn label(ui: &Ui) -> (FontFamily, f32) {
    if is_classic(ui) {
        (CLASSIC_MONO.family(), LABEL_SPACING)
    } else {
        (crate::theme::mono(), crate::theme::Tokens::get(ui.ctx()).skin().hud_spacing)
    }
}

/// The family of a button's label on a Classic card.
pub(crate) fn button() -> FontFamily {
    CLASSIC_MONO_BOLD.family()
}

/// The family of an app's name on a Classic card, and the room between its letters at `size`.
pub(crate) fn name(size: f32) -> (FontFamily, f32) {
    (CLASSIC_DISPLAY.family(), -0.03 * size)
}
