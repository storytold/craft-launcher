//! The shape of type and controls in each palette: what changes beside the colours when Settings >
//! Appearance > Theme picks Legacy.
//!
//! ArtCraft draws sentence-case Figtree buttons on raised control surfaces. Legacy draws as the
//! launcher did before the design system (to 01/12/2026), like getartcraft.com: buttons in 11 px
//! Geist Mono 700, upper case and 0.12 em apart, solid inverted primaries, outlined secondaries that
//! invert on hover, and HUD labels 0.15 em apart.
//!
//! Widgets read a [`Skin`] from their [`Tokens`] (`t.skin()`), so nothing branches on the palette
//! itself. Sizes and gaps still come from the Density setting (`density.rs`); Legacy's old control
//! height, button padding and box margins are the Comfortable values.

use egui::{Color32, FontFamily, Stroke};

use crate::theme::{Palette, Tokens};
use crate::theme_faces::{Fam, MEDIUM, MONO_BOLD, SEMIBOLD};

/// How one palette draws type and controls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skin {
    /// The size of body text (egui's `Body` style).
    pub body_size: f32,
    /// egui's `Button` style, for buttons egui draws itself.
    pub egui_button_size: f32,
    egui_button_family: Fam,
    /// Extra room between the letters of a HUD label (`widgets::hud`).
    pub hud_spacing: f32,
    /// Our buttons' labels: size, extra room between letters, and whether they are upper case.
    pub button_size: f32,
    button_family: Fam,
    pub button_spacing: f32,
    pub button_caps: bool,
    /// Legacy's button looks: inverted primaries, solid danger, outlines that invert on hover.
    pub solid_buttons: bool,
}

/// Uppercase table and metadata labels, in both palettes.
pub const HUD_SIZE: f32 = 11.0;

impl Skin {
    pub const ARTCRAFT: Self = Self {
        body_size: 13.0,
        egui_button_size: 13.0,
        egui_button_family: SEMIBOLD,
        hud_spacing: 0.6,
        button_size: 13.0,
        button_family: SEMIBOLD,
        button_spacing: 0.0,
        button_caps: false,
        solid_buttons: false,
    };

    pub const LEGACY: Self = Self {
        body_size: 14.0,
        egui_button_size: 13.5,
        egui_button_family: MEDIUM,
        hud_spacing: HUD_SIZE * 0.15,
        button_size: HUD_SIZE,
        button_family: MONO_BOLD,
        button_spacing: HUD_SIZE * 0.12,
        button_caps: true,
        solid_buttons: true,
    };

    pub const fn of(palette: Palette) -> Self {
        match palette {
            Palette::ArtCraft => Self::ARTCRAFT,
            Palette::Legacy => Self::LEGACY,
        }
    }

    pub fn get(ctx: &egui::Context) -> Self {
        Self::of(crate::theme::palette(ctx))
    }

    pub fn button_family(&self) -> FontFamily {
        self.button_family.family()
    }

    pub fn egui_button_family(&self) -> FontFamily {
        self.egui_button_family.family()
    }

    /// egui's widget states (non-interactive, inactive, hovered, active, open): fill, edge, text.
    pub(crate) fn widget_states(&self, t: &Tokens) -> [(Color32, Color32, Color32); 5] {
        if self.solid_buttons {
            [
                (t.bg, t.line, t.muted),
                (t.bg, t.line, t.ink),
                (t.sunken, t.line_strong, t.ink_strong),
                (t.sunken, t.line_strong, t.ink_strong),
                (t.sunken, t.line_strong, t.ink_strong),
            ]
        } else {
            [
                (t.bg, t.line, t.muted),
                (t.control, t.line_strong, t.ink),
                (t.hover, t.hover_border, t.ink_strong),
                (t.pressed, t.accent, t.ink_strong),
                (t.selected, t.line_strong, t.ink_strong),
            ]
        }
    }

    /// Legacy's look for a button of `kind`, hovered or pressed (`lit`): fill, edge, text. `None`
    /// in ArtCraft, whose looks `widgets::sized_button` draws.
    pub(crate) fn solid_button(&self, t: &Tokens, kind: crate::widgets::Kind, lit: bool) -> Option<(Color32, Stroke, Color32)> {
        use crate::widgets::Kind;
        if !self.solid_buttons {
            return None;
        }
        // Lit solid buttons fade a fifth of the way to the page, opaque so contrast holds.
        let dim = |c: Color32| if lit { c.lerp_to_gamma(t.bg, 0.2) } else { c };
        Some(match kind {
            Kind::Primary => (dim(t.invert_bg), Stroke::NONE, t.invert_fg),
            // Lit, it turns to the red outline: fading the red fill would lose its text's contrast.
            Kind::Danger if lit => (t.danger_hover, Stroke::new(1.0, t.danger_border), t.bad),
            // Page-coloured text: white does not read on the light red of the dark appearance.
            Kind::Danger => (t.bad, Stroke::NONE, t.bg),
            // White text: lit, it deepens rather than fading towards a light page.
            Kind::Consent => (if lit { t.consent_action.lerp_to_gamma(Color32::BLACK, 0.2) } else { t.consent_action }, Stroke::NONE, Color32::WHITE),
            _ if lit => (t.invert_bg, Stroke::NONE, t.invert_fg),
            _ => (t.bg, Stroke::new(1.0, t.line_strong), t.ink),
        })
    }

    /// The dim over the page behind a modal; `amount` runs from 0 (none) to 1. Legacy dims with
    /// black, ArtCraft with the canvas hue in dark and slate in light.
    pub(crate) fn scrim(&self, t: &Tokens, amount: f32) -> Color32 {
        let amount = amount.clamp(0.0, 1.0);
        if self.solid_buttons {
            let alpha = if t.dark { 170.0 } else { 105.0 } * amount;
            return Color32::from_black_alpha(alpha.round() as u8);
        }
        let (rgb, alpha) = if t.dark { ([7, 8, 11], 0.72) } else { ([18, 22, 31], 0.42) };
        crate::theme::tint(crate::theme::rgb(rgb), alpha * amount)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(c: Color32) -> f32 {
        let channel = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (a, b) = (relative_luminance(a), relative_luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Every Legacy button reads at WCAG AA in both appearances, idle and lit.
    #[test]
    fn legacy_button_labels_read_at_aa_contrast() {
        use crate::widgets::Kind;
        for dark in [true, false] {
            let t = Tokens::of(Palette::Legacy, dark);
            for kind in [Kind::Primary, Kind::Secondary, Kind::Toolbar, Kind::TableAction, Kind::TableUpdate, Kind::Danger, Kind::Consent] {
                for lit in [false, true] {
                    let (fill, _, ink) = Skin::LEGACY.solid_button(&t, kind, lit).unwrap_or_default();
                    let ratio = contrast(ink, fill);
                    assert!(ratio >= 4.5, "{kind:?} (lit: {lit}, dark: {dark}) is {ratio:.2}:1");
                }
            }
        }
    }
}
