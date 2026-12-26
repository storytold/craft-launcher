//! How a button that installs an update is drawn (Update on a card, in the table and on Nightly,
//! and Update all): outlined, as the other buttons are, or solid. It is the theme's
//! (`theme_layout`), and the Theme page's editor changes it (`settings_theme_update`,
//! and the colour in `settings_theme_editor`).
//!
//! It is kept with the theme's layout and not read from the theme's name, so a copy of Classic, the
//! theme that has solid buttons, keeps them (Jeremy, 22/12/2026).
//!
//! Invariants: the label is the theme's own inverted text or black or white, whichever reads, so a
//! picked colour never hides it, at rest, under the pointer or pressed. In each of those states the
//! fill, or an edge around it, has 3:1 against what the button lies on, so it is still seen as one.

use craft_theme::{Rgba, contrast_ratio};
use egui::{Color32, Context};
use serde::{Deserialize, Serialize};

use crate::theme::Tokens;

/// The look of the buttons that install an update.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateLook {
    /// As the other buttons around it.
    #[default]
    Outlined,
    /// Filled with the picked colour, or with none picked the theme's inverted surface: white in
    /// the dark and near black in the light.
    Solid(Option<[u8; 3]>),
}

/// The contrast with black or white under which a fill has no room to step towards it.
const NO_ROOM: f64 = 1.75;

fn contrast(a: Color32, b: Color32) -> f64 {
    contrast_ratio(Rgba::from(a), Rgba::from(b))
}

/// The lowest contrast of `color` with any of `on`.
fn least_contrast(color: Color32, on: &[Color32]) -> f64 {
    on.iter().map(|&on| contrast(color, on)).fold(f64::INFINITY, f64::min)
}

/// The label on `fill`: the theme's inverted text, or black or white where that does not read.
fn label_on(fill: Color32, t: &Tokens) -> Color32 {
    if contrast(t.invert_fg, fill) >= 4.5 {
        t.invert_fg
    } else if contrast(Color32::WHITE, fill) >= contrast(Color32::BLACK, fill) {
        Color32::WHITE
    } else {
        Color32::BLACK
    }
}

/// The edge of a button filled with `fill` that lies on `on`: the fill itself where it stands out,
/// else the theme's strong line, or black, white or the grey between them. `on` is one surface, or
/// one as a card's colour hover can shift it, so one of these always stands out from all of it.
fn edge_on(fill: Color32, t: &Tokens, on: &[Color32]) -> Color32 {
    let edges = [fill, t.line_strong, Color32::WHITE, Color32::BLACK, Color32::from_gray(0x76)];
    edges.into_iter().find(|edge| least_contrast(*edge, on) >= 3.0).unwrap_or(fill)
}

impl UpdateLook {
    pub fn is_solid(self) -> bool {
        self != Self::Outlined
    }

    /// The fill of a solid button in `t`. `None` while the buttons are outlined.
    pub fn fill(self, t: &Tokens) -> Option<Color32> {
        match self {
            Self::Outlined => None,
            Self::Solid(None) => Some(t.invert_bg),
            Self::Solid(Some([r, g, b])) => Some(Color32::from_rgb(r, g, b)),
        }
    }

    /// The fill these buttons have, or would have were they solid: the theme editor's Update colour.
    pub(crate) fn fill_when_solid(self, t: &Tokens) -> Color32 {
        self.fill(t).unwrap_or(t.invert_bg)
    }

    /// Fill, edge and text of a solid button in `t` that lies on `on`. `None` while the buttons are
    /// outlined.
    ///
    /// Under the pointer and pressed the fill steps away from its label, so the label reads better
    /// and not worse. A nearly black or white fill has no step left there, and steps the other way.
    /// The label and the edge are chosen for the fill as drawn, not for the one at rest.
    pub(crate) fn colours(self, t: &Tokens, on: &[Color32], hovered: bool, pressed: bool) -> Option<(Color32, Color32, Color32)> {
        let rest = self.fill(t)?;
        let step = match (pressed, hovered) {
            (true, _) => 0.30,
            (false, true) => 0.15,
            (false, false) => 0.0,
        };
        let lighter_label = contrast(label_on(rest, t), Color32::BLACK) > contrast(rest, Color32::BLACK);
        let (away, back) = if lighter_label { (Color32::BLACK, Color32::WHITE) } else { (Color32::WHITE, Color32::BLACK) };
        let towards = if contrast(rest, away) < NO_ROOM { back } else { away };
        let fill = rest.lerp_to_gamma(towards, step);
        Some((fill, edge_on(fill, t, on), label_on(fill, t)))
    }

    /// The look of this context: outlined until [`set`] says otherwise.
    pub(crate) fn get(ctx: &Context) -> Self {
        ctx.data(|data| data.get_temp(id())).unwrap_or_default()
    }
}

fn id() -> egui::Id {
    egui::Id::unique("launcher-update-look")
}

/// Makes `look` the look of `ctx`. Cheap to call each frame.
pub(crate) fn set(ctx: &Context, look: UpdateLook) {
    if UpdateLook::get(ctx) != look {
        ctx.data_mut(|data| data.insert_temp(id(), look));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_style::washed_surfaces;
    use crate::theme::Palette;
    use crate::widgets::{Kind, update_surfaces};

    /// Whatever colour is picked, in every state the label reads on it and the button stands out by
    /// its fill or its edge from what it lies on, on a card and in a toolbar, and it answers the
    /// pointer. Also with a theme's own inverted text of a mid tone, which reads on white and on
    /// black but not on a step from either, and on a mid grey card.
    #[test]
    fn a_solid_update_button_reads_and_answers_in_any_colour() {
        let steps = [0_u8, 60, 118, 128, 190, 255];
        let picks = steps.into_iter().flat_map(|r| steps.into_iter().flat_map(move |g| steps.into_iter().map(move |b| Some([r, g, b]))));
        let own = Palette::ALL.into_iter().flat_map(|palette| [true, false].map(|dark| Tokens::of(palette, dark))).collect::<Vec<_>>();
        let mid = own.iter().map(|t| Tokens { invert_fg: Color32::from_gray(0x76), surface: Color32::from_gray(0x69), ..*t });
        let themes = own.iter().copied().chain(mid).collect::<Vec<_>>();
        // What an outlined card and the toolbar are filled with, so a pick that matches is covered.
        let matching = own.iter().flat_map(|t| [t.surface, t.bg]).map(|on| Some([on.r(), on.g(), on.b()]));
        for pick in picks.chain(matching).chain([None]) {
            for t in &themes {
                for on in [t.surface, t.bg] {
                    let look = |hovered, pressed| UpdateLook::Solid(pick).colours(t, &[on], hovered, pressed).expect("a solid button");
                    let states = [look(false, false), look(true, false), look(true, true)];
                    for (fill, edge, label) in states {
                        assert!(contrast(fill, label) >= 4.5, "{pick:?}, dark {}: {label:?} on {fill:?}", t.dark);
                        assert!(contrast(fill, on).max(contrast(edge, on)) >= 3.0, "{pick:?}, dark {}: {fill:?}, {edge:?} lost on {on:?}", t.dark);
                    }
                    let [rest, over, down] = states.map(|(fill, ..)| fill);
                    assert!(rest != over && over != down, "{pick:?}: the fill answers the pointer");
                }
            }
        }
    }

    /// The edge holds on what the button lies on in any theme, however far that is from the theme's
    /// other surfaces: a card of any grey, at rest and under its colour hover in any app's colour,
    /// and the page of any grey for the toolbar's. Every pick here is the surface's own colour or
    /// near it, so the fill never stands out by itself.
    #[test]
    fn a_solid_update_buttons_edge_holds_on_its_own_surface_in_any_theme() {
        let own = Palette::ALL.into_iter().flat_map(|palette| [true, false].map(|dark| Tokens::of(palette, dark))).collect::<Vec<_>>();
        for (t, grey) in own.iter().flat_map(|t| (0..=255_u8).map(move |grey| (t, grey))) {
            let on = Color32::from_gray(grey);
            // The rest of the theme is as far from the surface as it can be.
            let far = if grey < 0x76 { Color32::WHITE } else { Color32::BLACK };
            for (kind, t) in [
                (Kind::Update, Tokens { surface: on, bg: far, table_row_hover: far, ..*t }),
                (Kind::TableUpdate, Tokens { surface: on, bg: far, table_row_hover: far, ..*t }),
                (Kind::ToolbarUpdate, Tokens { surface: far, bg: on, table_row_hover: far, ..*t }),
            ] {
                let lies_on = if kind == Kind::ToolbarUpdate { vec![on] } else { [on].into_iter().chain(washed_surfaces(on)).collect() };
                for pick in [grey.saturating_sub(24), grey, grey.saturating_add(24)] {
                    for (hovered, pressed) in [(false, false), (true, false), (true, true)] {
                        let look = UpdateLook::Solid(Some([pick; 3])).colours(&t, &update_surfaces(&t, kind), hovered, pressed);
                        let (_, edge, _) = look.expect("a solid button");
                        for &on in &lies_on {
                            assert!(contrast(edge, on) >= 3.0, "{kind:?}, {pick}, dark {}: {edge:?} lost on {on:?}", t.dark);
                        }
                    }
                }
            }
        }
    }
}
