//! Shared type and control measurements. ArtCraft Classic changes the painted lettering
//! where it fits. All themes keep the Figtree layout, density and text scale.

// shortcut: the suite format has no keys for type or button style yet. Read them from the
// resolved theme once storytold/craft-libs#9114 adds them.

use egui::{Color32, FontFamily};

use crate::theme::Tokens;
use crate::theme_faces::{Fam, SEMIBOLD};

/// How the launcher draws type and controls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skin {
    /// The size of body text (egui's `Body` style).
    pub body_size: f32,
    /// egui's `Button` style, for buttons egui draws itself.
    pub egui_button_size: f32,
    egui_button_family: Fam,
    /// Extra room between the letters of a HUD label (`widgets::hud`).
    pub hud_spacing: f32,
    /// The size used to measure controls and draw labels that need the proportional face.
    pub button_size: f32,
    button_family: Fam,
}

/// Uppercase table and metadata labels.
pub const HUD_SIZE: f32 = 11.0;

/// Letter spacing of the original ArtCraft action labels, in points.
pub(crate) const BUTTON_SPACING: f32 = HUD_SIZE * 0.12;

impl Tokens {
    pub(crate) fn hud_family(&self) -> FontFamily {
        if self.is_classic() { crate::theme::mono() } else { crate::theme::semibold() }
    }

    pub(crate) fn tag_family(&self) -> FontFamily {
        if self.is_classic() { crate::theme::mono_bold() } else { crate::theme::bold() }
    }
}

impl Skin {
    pub const LAUNCHER: Self =
        Self { body_size: 13.0, egui_button_size: 13.0, egui_button_family: SEMIBOLD, hud_spacing: 0.6, button_size: 13.0, button_family: SEMIBOLD };

    pub fn button_family(&self) -> FontFamily {
        self.button_family.family()
    }

    pub fn egui_button_family(&self) -> FontFamily {
        self.egui_button_family.family()
    }

    /// egui's widget states (non-interactive, inactive, hovered, active, open): fill, edge, text.
    pub(crate) fn widget_states(&self, t: &Tokens) -> [(Color32, Color32, Color32); 5] {
        [
            (t.bg, t.line, t.muted),
            (t.control, t.line_strong, t.ink),
            (t.hover, t.hover_border, t.ink_strong),
            (t.pressed, t.accent, t.ink_strong),
            (t.selected, t.line_strong, t.ink_strong),
        ]
    }

    /// The dim over the page behind a modal; `amount` runs from 0 (none) to 1: the canvas hue in
    /// dark, slate in light.
    pub(crate) fn scrim(&self, t: &Tokens, amount: f32) -> Color32 {
        let amount = amount.clamp(0.0, 1.0);
        let (rgb, alpha) = if t.dark { ([7, 8, 11], 0.72) } else { ([18, 22, 31], 0.42) };
        crate::theme::tint(crate::theme::rgb(rgb), alpha * amount)
    }
}
