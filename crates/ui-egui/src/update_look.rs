//! How a button that installs an update is drawn (Update on a card, in the table and on Nightly,
//! and Update all): outlined, as the other buttons are, or solid. It is the theme's
//! (`theme_layout`), and the Theme page's editor changes it (`settings_theme_update`,
//! and the colour in `settings_theme_editor`).
//!
//! It is kept with the theme's layout and not read from the theme's name, so a copy of Classic, the
//! theme that has solid buttons, keeps them (Jeremy, 22/12/2026).
//!
//! Invariants: the label is the theme's own inverted text or black or white, whichever reads, so a
//! picked colour never hides it, at rest, under the pointer or pressed. A fill close to the page
//! gets an edge, so the button is still seen as one.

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

/// The contrast above which a fill has no room to move away from its label: it is nearly black or
/// white already.
const EXTREME: f64 = 12.0;

fn contrast(a: Color32, b: Color32) -> f64 {
    contrast_ratio(Rgba::from(a), Rgba::from(b))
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

    /// Fill, edge and text of a solid button in `t`. `None` while the buttons are outlined.
    ///
    /// Under the pointer and pressed the fill steps away from its label, so the label reads better
    /// and not worse. A nearly black or white fill has no step left there, and steps towards it.
    pub(crate) fn colours(self, t: &Tokens, hovered: bool, pressed: bool) -> Option<(Color32, Color32, Color32)> {
        let fill = self.fill(t)?;
        let label = if contrast(t.invert_fg, fill) >= 4.5 {
            t.invert_fg
        } else if contrast(Color32::WHITE, fill) >= contrast(Color32::BLACK, fill) {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        let step = match (pressed, hovered) {
            (true, _) => 0.30,
            (false, true) => 0.15,
            (false, false) => 0.0,
        };
        let light_label = contrast(label, Color32::BLACK) > contrast(label, Color32::WHITE);
        let towards = match (contrast(label, fill) > EXTREME, light_label) {
            (true, _) => label,
            (false, true) => Color32::BLACK,
            (false, false) => Color32::WHITE,
        };
        let edge = if contrast(fill, t.surface) < 3.0 { t.line_strong } else { fill.lerp_to_gamma(towards, step) };
        Some((fill.lerp_to_gamma(towards, step), edge, label))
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
    use crate::theme::Palette;

    /// Whatever colour is picked, the label reads on it in every state, the button answers the
    /// pointer, and it stands out from the card by its fill or its edge.
    #[test]
    fn a_solid_update_button_reads_and_answers_in_any_colour() {
        let steps = [0_u8, 60, 118, 128, 190, 255];
        let picks = steps.into_iter().flat_map(|r| steps.into_iter().flat_map(move |g| steps.into_iter().map(move |b| Some([r, g, b]))));
        for pick in picks.chain([None]) {
            for t in Palette::ALL.into_iter().flat_map(|palette| [true, false].map(|dark| Tokens::of(palette, dark))) {
                let look = |hovered, pressed| UpdateLook::Solid(pick).colours(&t, hovered, pressed).expect("a solid button");
                let [rest, over, down] = [look(false, false), look(true, false), look(true, true)];
                for (fill, _, label) in [rest, over, down] {
                    assert!(contrast(fill, label) >= 4.5, "{pick:?}, dark {}: {label:?} on {fill:?}", t.dark);
                }
                assert!(rest.0 != over.0 && over.0 != down.0, "{pick:?}: the fill answers the pointer");
                assert!(rest.0 == rest.1 || rest.1 == t.line_strong);
                assert!(contrast(rest.0, t.surface) >= 3.0 || rest.1 != rest.0, "{pick:?}, dark {}: lost on the card", t.dark);
            }
        }
    }
}
