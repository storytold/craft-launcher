//! The header's ArtCraft logo, in the style chosen in Settings > Appearance.
//!
//! Invariants: the Wordmark style paints the supplied brand files untinted. Every other style is
//! painted from the white part files in `assets/logo-parts/`, which hold the supplied path data
//! unchanged; nothing is redrawn, clipped or measured here. Colours are theme tokens only, so a
//! ThemeCraft theme recolours every style. The marks are ArtCraft trademarks
//! (`docs/brand/LICENSE-brand.txt`).

use egui::{Rect, Ui, Vec2, vec2};
use serde::{Deserialize, Serialize};

use crate::theme::Tokens;

/// How the ArtCraft logo is drawn in the header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogoStyle {
    /// The wordmark as supplied: one ink for the "A" and the letters.
    Wordmark,
    /// The whole wordmark in the theme's accent.
    AccentWordmark,
    /// The "A" alone, in ink.
    Mark,
    /// The "A" alone, in the theme's accent.
    AccentMark,
    /// The "A" cut out of an accent tile.
    Tile,
    /// The wordmark with the "A" in the theme's accent. Default, including unknown future styles.
    #[default]
    #[serde(other)]
    AccentA,
}

impl LogoStyle {
    pub const ALL: [Self; 6] = [Self::AccentA, Self::Wordmark, Self::AccentWordmark, Self::Mark, Self::AccentMark, Self::Tile];

    pub fn label(self) -> &'static str {
        match self {
            Self::Wordmark => tl!("Wordmark"),
            Self::AccentA => tl!("Wordmark, accent A"),
            Self::AccentWordmark => tl!("Accent wordmark"),
            Self::Mark => tl!("A mark"),
            Self::AccentMark => tl!("Accent A mark"),
            Self::Tile => tl!("A mark on accent"),
        }
    }

    fn has_letters(self) -> bool {
        matches!(self, Self::Wordmark | Self::AccentA | Self::AccentWordmark)
    }
}

/// The wordmark's height in the header, and the side of the square the "A" alone is drawn in.
const WORDMARK_H: f32 = 16.5;
pub(crate) const MARK: f32 = 28.0;
/// The share of the accent tile's side that the "A" picture takes.
const TILE_MARK: f32 = 0.8;

/// The room `style` takes. `compact` is the narrow header, where every style is the "A" alone.
pub(crate) fn size(style: LogoStyle, compact: bool) -> Vec2 {
    if style.has_letters() && !compact { vec2(WORDMARK_H * crate::icons::ARTCRAFT_LOGO_ASPECT, WORDMARK_H) } else { Vec2::splat(MARK) }
}

/// Paints `style` into `rect`, which is [`size`] for the same `style` and `compact`.
pub(crate) fn paint(ui: &Ui, style: LogoStyle, compact: bool, rect: Rect, t: &Tokens) {
    use crate::icons::{LogoPart, logo_part};
    let letters = style.has_letters() && !compact;
    let (mark, text) = match style {
        // As supplied, untinted: the wordmark in the mode's ink, or the blue "A" when narrow.
        LogoStyle::Wordmark => {
            let source = if letters { crate::icons::artcraft_logo(t.dark) } else { crate::icons::artcraft_mark() };
            egui::Image::new(source).paint_at(ui, rect);
            return;
        }
        LogoStyle::AccentA => (t.accent, t.ink),
        LogoStyle::AccentWordmark | LogoStyle::AccentMark => (t.accent, t.accent),
        LogoStyle::Mark => (t.ink, t.ink),
        LogoStyle::Tile => (t.top_bar, t.top_bar),
    };
    if letters {
        // Both parts have the wordmark's view box, so one rectangle puts them together again.
        egui::Image::new(logo_part(LogoPart::WordmarkA)).tint(mark).paint_at(ui, rect);
        egui::Image::new(logo_part(LogoPart::WordmarkLetters)).tint(text).paint_at(ui, rect);
        return;
    }
    let mut room = rect;
    if style == LogoStyle::Tile {
        ui.painter().rect_filled(rect, (rect.width() * 0.21).round(), t.accent);
        room = Rect::from_center_size(rect.center(), rect.size() * TILE_MARK);
    }
    egui::Image::new(logo_part(LogoPart::A)).tint(mark).paint_at(ui, room);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_narrow_header_draws_every_style_as_a_square_no_wider_than_the_wordmark() {
        let wordmark = size(LogoStyle::Wordmark, false);
        for style in LogoStyle::ALL {
            let narrow = size(style, true);
            assert!((narrow.x - narrow.y).abs() < f32::EPSILON && narrow.x < wordmark.x, "{style:?}");
            assert!(size(style, false).x <= wordmark.x, "{style:?}");
        }
    }
}
