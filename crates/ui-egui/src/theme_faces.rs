//! The bundled faces of each palette, and the font families widgets draw with.
//!
//! ArtCraft draws everything in Figtree. Legacy draws as the launcher did before the design system
//! (to 01/12/2026), like getartcraft.com: Inter for body text, Archivo 620 at 118 % width for
//! display headings and app wordmarks, and Geist Mono for monospace, labels and buttons.
//!
//! Invariant: both palettes fill every family in [`families`], so switching palette never leaves a
//! widget asking for a family that is not installed. One face may lead several families (ArtCraft's
//! Figtree 700 leads `bold`, `display` and `mono-bold`), so ArtCraft still bundles four faces.

use egui::FontFamily;
use egui::epaint::text::VariationCoords;
use egui::{FontData, FontTweak};

use crate::theme::Palette;

const FIGTREE: &[u8] = include_bytes!("../../../assets/fonts/Figtree-Variable.ttf");
const INTER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Variable.ttf");
const ARCHIVO: &[u8] = include_bytes!("../../../assets/fonts/Archivo-Variable.ttf");
const GEIST_MONO: &[u8] = include_bytes!("../../../assets/fonts/GeistMono-Variable.ttf");

/// A family by name, without the `Arc` a [`FontFamily`] holds, so faces can be `const`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fam {
    Proportional,
    Monospace,
    Named(&'static str),
}

impl Fam {
    pub(crate) fn family(self) -> FontFamily {
        match self {
            Self::Proportional => FontFamily::Proportional,
            Self::Monospace => FontFamily::Monospace,
            Self::Named(name) => FontFamily::Name(name.into()),
        }
    }
}

pub(crate) const MEDIUM: Fam = Fam::Named("medium");
pub(crate) const SEMIBOLD: Fam = Fam::Named("semibold");
pub(crate) const BOLD: Fam = Fam::Named("bold");
pub(crate) const DISPLAY: Fam = Fam::Named("display");
pub(crate) const MONO: Fam = Fam::Named("mono");
pub(crate) const MONO_BOLD: Fam = Fam::Named("mono-bold");

/// Every family a face of ours leads (egui's monospace is led by one only in Legacy).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const FAMILIES: [Fam; 7] = [Fam::Proportional, MEDIUM, SEMIBOLD, BOLD, DISPLAY, MONO, MONO_BOLD];

/// One bundled face: its name in the font stack, its file, its variation coordinates and the
/// families it leads.
pub(crate) struct Face {
    pub(crate) name: &'static str,
    bytes: &'static [u8],
    coords: &'static [([u8; 4], f32)],
    pub(crate) families: &'static [Fam],
}

impl Face {
    /// The face at `scale` (the Text size setting).
    pub(crate) fn data(&self, palette: Palette, scale: f32) -> FontData {
        let coords = VariationCoords::new(self.coords.iter().copied());
        // Legacy's faces carry no hinting, so a glyph at a fractional x smears each stem across two
        // pixels: no subpixel binning keeps small text sharp, as it was before the design system.
        let subpixel_binning = (palette == Palette::Legacy).then_some(false);
        FontData::from_static(self.bytes).tweak(FontTweak { coords, scale, subpixel_binning, ..Default::default() })
    }
}

const ARTCRAFT: [Face; 4] = [
    Face { name: "Figtree", bytes: FIGTREE, coords: &[(*b"wght", 400.0)], families: &[Fam::Proportional] },
    Face { name: "Figtree-Medium", bytes: FIGTREE, coords: &[(*b"wght", 500.0)], families: &[MEDIUM] },
    Face { name: "Figtree-SemiBold", bytes: FIGTREE, coords: &[(*b"wght", 600.0)], families: &[SEMIBOLD, MONO] },
    Face { name: "Figtree-Bold", bytes: FIGTREE, coords: &[(*b"wght", 700.0)], families: &[BOLD, DISPLAY, MONO_BOLD] },
];

const LEGACY: [Face; 8] = [
    Face { name: "Inter", bytes: INTER, coords: &[(*b"wght", 400.0), (*b"opsz", 14.0)], families: &[Fam::Proportional] },
    Face { name: "Inter-Medium", bytes: INTER, coords: &[(*b"wght", 500.0), (*b"opsz", 14.0)], families: &[MEDIUM] },
    Face { name: "Inter-SemiBold", bytes: INTER, coords: &[(*b"wght", 600.0), (*b"opsz", 14.0)], families: &[SEMIBOLD] },
    Face { name: "Inter-Bold", bytes: INTER, coords: &[(*b"wght", 700.0), (*b"opsz", 14.0)], families: &[BOLD] },
    Face { name: "Archivo-Display", bytes: ARCHIVO, coords: &[(*b"wght", 620.0), (*b"wdth", 118.0)], families: &[DISPLAY] },
    Face { name: "GeistMono", bytes: GEIST_MONO, coords: &[(*b"wght", 400.0)], families: &[Fam::Monospace] },
    Face { name: "GeistMono-Medium", bytes: GEIST_MONO, coords: &[(*b"wght", 500.0)], families: &[MONO] },
    Face { name: "GeistMono-Bold", bytes: GEIST_MONO, coords: &[(*b"wght", 700.0)], families: &[MONO_BOLD] },
];

/// The bundled faces of `palette`.
pub(crate) fn faces(palette: Palette) -> &'static [Face] {
    match palette {
        Palette::ArtCraft => &ARTCRAFT,
        Palette::Legacy => &LEGACY,
    }
}

/// The weight (`wght`) a family's fallback faces draw at, where it is not regular.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn weight(palette: Palette, family: Fam) -> Option<u16> {
    match (palette, family) {
        (_, SEMIBOLD) | (Palette::ArtCraft, MONO) => Some(600),
        _ => None,
    }
}

/// Body text, in the weight of the palette's prose.
pub fn medium() -> FontFamily {
    MEDIUM.family()
}

/// Figtree or Inter 600.
pub fn semibold() -> FontFamily {
    SEMIBOLD.family()
}

/// Figtree or Inter 700, for emphasis inside body prose.
pub fn bold() -> FontFamily {
    BOLD.family()
}

/// Display headings and app wordmarks: Figtree 700, or Archivo 620 at 118 % width in Legacy.
pub fn display() -> FontFamily {
    DISPLAY.family()
}

/// Labels and badges: Figtree 600, or Geist Mono 500 in Legacy.
pub fn mono() -> FontFamily {
    MONO.family()
}

/// Emphasized labels and Legacy's buttons: Figtree 700, or Geist Mono 700 in Legacy.
pub fn mono_bold() -> FontFamily {
    MONO_BOLD.family()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each palette leads every family with one of its own faces, exactly once.
    #[test]
    fn every_palette_fills_every_family_once() {
        for palette in Palette::ALL {
            for family in FAMILIES {
                let leads = faces(palette).iter().filter(|face| face.families.contains(&family)).count();
                assert_eq!(leads, 1, "{palette:?} leads {family:?} {leads} times");
            }
        }
    }
}
