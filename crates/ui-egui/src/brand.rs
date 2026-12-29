//! The header's ArtCraft logo, in the style chosen in Settings > Appearance.
//!
//! Invariants: the Wordmark style paints the supplied brand files untinted. Every other style is
//! painted from the white part files in `assets/logo-parts/`, which hold the supplied path data
//! unchanged; nothing is redrawn, clipped or measured here. The logo keeps the brand's own colours
//! whatever the theme: the blue of the "A" mark, and the black or the white of the wordmark,
//! whichever stands out on the header. A theme recolours the header behind it, never the logo.
//! The marks are ArtCraft trademarks (`docs/brand/LICENSE-brand.txt`).

use egui::{Color32, Rect, Ui, Vec2, vec2};
use serde::{Deserialize, Serialize};

use crate::theme::Tokens;

/// How the ArtCraft logo is drawn in the header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogoStyle {
    /// The wordmark as supplied: black or white for the "A" and the letters.
    Wordmark,
    /// The whole wordmark in the brand blue.
    AccentWordmark,
    /// The "A" alone, in black or white.
    Mark,
    /// The "A" alone, in the brand blue.
    AccentMark,
    /// The white "A" on a brand blue tile.
    Tile,
    /// The wordmark with the "A" in the brand blue. Default, including unknown future styles.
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

/// The brand's colours, as the supplied files in `docs/brand/` draw them: the "A" mark's blue
/// (`artcraft-mark.svg`), and the black and the white of the wordmark (`artcraft-logo.svg`,
/// `artcraft-logo-white.svg`).
const BRAND_BLUE: Color32 = Color32::from_rgb(0x4e, 0x7b, 0xfb);
const BRAND_BLACK: Color32 = Color32::from_rgb(0x0b, 0x0b, 0x0c);
const BRAND_WHITE: Color32 = Color32::from_rgb(0xf2, 0xf1, 0xee);

/// Whether the white logo stands out more than the black one on `back`.
fn white_on(back: Color32) -> bool {
    let rgba = |c: Color32| craft_theme::Rgba(c.to_srgba_unmultiplied());
    craft_theme::contrast_ratio(rgba(BRAND_WHITE), rgba(back)) >= craft_theme::contrast_ratio(rgba(BRAND_BLACK), rgba(back))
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
    let white = white_on(t.top_bar);
    let mono = if white { BRAND_WHITE } else { BRAND_BLACK };
    let (mark, text) = match style {
        // As supplied, untinted: the wordmark that stands out on the header, or the blue "A" when narrow.
        LogoStyle::Wordmark => {
            let source = if letters { crate::icons::artcraft_logo(white) } else { crate::icons::artcraft_mark() };
            egui::Image::new(source).paint_at(ui, rect);
            return;
        }
        LogoStyle::AccentA => (BRAND_BLUE, mono),
        LogoStyle::AccentWordmark | LogoStyle::AccentMark => (BRAND_BLUE, BRAND_BLUE),
        LogoStyle::Mark => (mono, mono),
        LogoStyle::Tile => (BRAND_WHITE, BRAND_WHITE),
    };
    if letters {
        // Both parts have the wordmark's view box, so one rectangle puts them together again.
        egui::Image::new(logo_part(LogoPart::WordmarkA)).tint(mark).paint_at(ui, rect);
        egui::Image::new(logo_part(LogoPart::WordmarkLetters)).tint(text).paint_at(ui, rect);
        return;
    }
    let mut room = rect;
    if style == LogoStyle::Tile {
        ui.painter().rect_filled(rect, (rect.width() * 0.21).round(), BRAND_BLUE);
        room = Rect::from_center_size(rect.center(), rect.size() * TILE_MARK);
    }
    egui::Image::new(logo_part(LogoPart::A)).tint(mark).paint_at(ui, room);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mono logo is white on a dark header and black on a light one, whatever the theme.
    #[test]
    fn the_mono_logo_stands_out_on_the_header() {
        for palette in crate::theme::Palette::ALL {
            assert!(white_on(crate::theme::Tokens::of(palette, true).top_bar), "{palette:?} dark");
            assert!(!white_on(crate::theme::Tokens::of(palette, false).top_bar), "{palette:?} light");
        }
    }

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
