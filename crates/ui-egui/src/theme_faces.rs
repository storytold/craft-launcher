//! The bundled faces, and the font families widgets draw with. The launcher draws in Figtree, in
//! every theme: a theme changes only colours ([`crate::skin`] says why). The one exception is the
//! Classic card, which has the faces it had in v0.20.9 (`card_type`).
//!
//! Invariant: the faces fill every family in [`FAMILIES`], so no widget asks for a family that is
//! not installed. One face may lead several families (Figtree 700 leads `bold`, `display` and
//! `mono-bold`), so four Figtree faces fill seven families.

use egui::FontFamily;
use egui::epaint::text::VariationCoords;
use egui::{FontData, FontTweak};

const FIGTREE: &[u8] = include_bytes!("../../../assets/fonts/Figtree-Variable.ttf");
const INTER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Variable.ttf");
const ARCHIVO: &[u8] = include_bytes!("../../../assets/fonts/Archivo-Variable.ttf");
const GEIST_MONO: &[u8] = include_bytes!("../../../assets/fonts/GeistMono-Variable.ttf");

/// A family by name, without the `Arc` a [`FontFamily`] holds, so faces can be `const`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fam {
    Proportional,
    Named(&'static str),
}

impl Fam {
    pub(crate) fn family(self) -> FontFamily {
        match self {
            Self::Proportional => FontFamily::Proportional,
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
/// The Classic card's families (`card_type`): Inter 400, Archivo 620 at 118 % width, and Geist
/// Mono 500 and 700.
pub(crate) const CLASSIC_BODY: Fam = Fam::Named("classic-body");
pub(crate) const CLASSIC_DISPLAY: Fam = Fam::Named("classic-display");
pub(crate) const CLASSIC_MONO: Fam = Fam::Named("classic-mono");
pub(crate) const CLASSIC_MONO_BOLD: Fam = Fam::Named("classic-mono-bold");

/// Every family a face of ours leads. egui's monospace keeps egui's own faces.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const FAMILIES: [Fam; 11] =
    [Fam::Proportional, MEDIUM, SEMIBOLD, BOLD, DISPLAY, MONO, MONO_BOLD, CLASSIC_BODY, CLASSIC_DISPLAY, CLASSIC_MONO, CLASSIC_MONO_BOLD];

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
    pub(crate) fn data(&self, scale: f32) -> FontData {
        let coords = VariationCoords::new(self.coords.iter().copied());
        FontData::from_static(self.bytes).tweak(FontTweak { coords, scale, ..Default::default() })
    }
}

// Inter is already bundled for Classic cards and covers the Vietnamese catalog's Latin
// characters that Figtree and egui's Ubuntu face lack. Reuse this same face behind
// the ordinary fallbacks, rather than adding another font file.
const INTER_FACE: Face = Face { name: "Inter", bytes: INTER, coords: &[(*b"wght", 400.0), (*b"opsz", 14.0)], families: &[CLASSIC_BODY] };

/// A bundled Latin fallback for every family that does not already use Inter.
pub(crate) fn latin_fallback() -> &'static Face {
    &INTER_FACE
}

const FACES: [Face; 8] = [
    Face { name: "Figtree", bytes: FIGTREE, coords: &[(*b"wght", 400.0)], families: &[Fam::Proportional] },
    Face { name: "Figtree-Medium", bytes: FIGTREE, coords: &[(*b"wght", 500.0)], families: &[MEDIUM] },
    Face { name: "Figtree-SemiBold", bytes: FIGTREE, coords: &[(*b"wght", 600.0)], families: &[SEMIBOLD, MONO] },
    Face { name: "Figtree-Bold", bytes: FIGTREE, coords: &[(*b"wght", 700.0)], families: &[BOLD, DISPLAY, MONO_BOLD] },
    INTER_FACE,
    Face { name: "Archivo-Display", bytes: ARCHIVO, coords: &[(*b"wght", 620.0), (*b"wdth", 118.0)], families: &[CLASSIC_DISPLAY] },
    Face { name: "GeistMono-Medium", bytes: GEIST_MONO, coords: &[(*b"wght", 500.0)], families: &[CLASSIC_MONO] },
    Face { name: "GeistMono-Bold", bytes: GEIST_MONO, coords: &[(*b"wght", 700.0)], families: &[CLASSIC_MONO_BOLD] },
];

/// The bundled faces.
pub(crate) fn faces() -> &'static [Face] {
    &FACES
}

/// The weight (`wght`) a family's fallback faces draw at, where it is not regular.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn weight(family: Fam) -> Option<u16> {
    match family {
        SEMIBOLD | MONO => Some(600),
        _ => None,
    }
}

/// Figtree 500.
pub fn medium() -> FontFamily {
    MEDIUM.family()
}

/// Figtree 600.
pub fn semibold() -> FontFamily {
    SEMIBOLD.family()
}

/// Figtree 700, for emphasis inside body prose.
pub fn bold() -> FontFamily {
    BOLD.family()
}

/// Display headings and app wordmarks: Figtree 700.
pub fn display() -> FontFamily {
    DISPLAY.family()
}

/// Labels and badges: Figtree 600.
pub fn mono() -> FontFamily {
    MONO.family()
}

/// Emphasized labels: Figtree 700.
pub fn mono_bold() -> FontFamily {
    MONO_BOLD.family()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The faces lead every family exactly once.
    #[test]
    fn the_faces_fill_every_family_once() {
        for family in FAMILIES {
            let leads = faces().iter().filter(|face| face.families.contains(&family)).count();
            assert_eq!(leads, 1, "{family:?} is led {leads} times");
        }
    }
}
