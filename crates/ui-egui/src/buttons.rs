//! The icon square every page draws the same way: a box as tall as a toolbar control (`bar::h`) in the toolbar's hairline
//! with one 16 px mark in its centre. The toolbar's refresh, view, lock and plain icon controls
//! (`bar.rs`) and the header's joined Bell and Gear (`widgets::nav_icon_joined`) are all this
//! square. A caller supplies only the mark, the tone and whether it is busy, then adds its own
//! accessible name and hover text to the response. Text buttons are `widgets::button` and
//! `bar::text_button`; a new icon control goes through [`square`], not a new painted box.
//!
//! Invariants: the box is `bar::h` on both sides with square corners; colours come only from
//! [`Tokens`]; the house focus ring is drawn on keyboard focus; while busy it shows a spinner and
//! takes no clicks; [`square`] sets no accessible name, so every caller must give the response
//! its `widget_info`.

use egui::{Rect, Response, Sense, Ui, vec2};

use crate::theme::Tokens;

/// The side of the mark in the middle of the square.
const MARK: f32 = 16.0;

/// What the square shows.
pub(crate) enum Mark<'a> {
    /// An icon by the name [`crate::icons::glyph`] knows. An unknown name shows nothing.
    Named(&'a str),
    /// An icon the caller already holds (the header's Bell and Gear).
    Image(egui::ImageSource<'static>),
    /// One of the launcher's painter-drawn symbols.
    Drawn(crate::widgets::Glyph),
}

/// How the square is filled and inked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    /// The raised control fill with a muted mark; the hover fill and strong ink under the pointer.
    Raised,
    /// The sunken fill of the box it is joined to (Sort), otherwise as [`Tone::Raised`].
    Sunken,
    /// The lit state of a toggle: inverted, under the pointer or not.
    Lit,
    /// The control whose page or panel is open: the selected fill, strong ink and accent rule of
    /// a selected header tab.
    Selected,
}

/// Draws one icon square and returns its response, with the pointing hand over it while it can be
/// clicked. While `busy` it shows a spinner instead of `mark` and senses only hover. The caller
/// adds `widget_info` (name, role, state) and the hover text.
pub(crate) fn square(ui: &mut Ui, mark: Mark<'_>, tone: Tone, busy: bool) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(crate::bar::h(ui)), if busy { Sense::hover() } else { Sense::click() });
    let hovered = resp.hovered() && !busy;
    let (fill, ink) = match (tone, hovered) {
        (Tone::Raised, true) => (t.hover_on(t.control), t.ink_strong),
        (Tone::Raised, false) => (t.control, t.muted_on(t.control)),
        (Tone::Sunken, true) => (t.hover_on(t.sunken), t.ink_strong),
        (Tone::Sunken, false) => (t.sunken, t.muted),
        (Tone::Lit, _) => (t.invert_bg, t.invert_fg),
        (Tone::Selected, _) => (t.segment_selected, t.ink_strong),
    };
    let p = ui.painter();
    // Fill first, then the edge, so the hover fill never hides a hairline shared with a neighbour.
    let round = crate::theme_shape::corner(t.shape.control, rect);
    p.rect_filled(rect, round, fill);
    p.rect_stroke(rect, round, t.hairline(), egui::StrokeKind::Inside);
    crate::theme_shape::paint_bevel(p, rect, t.shape.control, &t);
    if tone == Tone::Selected {
        crate::theme_shape::paint_underline(p, rect, round, t.accent);
    }
    let middle = Rect::from_center_size(rect.center(), vec2(MARK, MARK));
    if busy {
        crate::widgets::paint_busy_spinner(ui, middle, ink);
    } else {
        match mark {
            Mark::Named(name) => {
                if let Some(icon) = crate::icons::glyph(name) {
                    egui::Image::new(icon).tint(ink).paint_at(ui, middle);
                }
            }
            Mark::Image(icon) => {
                egui::Image::new(icon).tint(ink).paint_at(ui, middle);
            }
            Mark::Drawn(glyph) => crate::widgets::paint_glyph(p, rect, glyph, ink),
        }
    }
    crate::widgets::paint_focus(ui, &resp, &t);
    if busy { resp } else { resp.on_hover_cursor(egui::CursorIcon::PointingHand) }
}
