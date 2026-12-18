//! The bundled faces. Figtree keeps the metrics of headings, controls and body text.
//! In ArtCraft Classic, Archivo draws app wordmarks, and Geist Mono draws the small uppercase labels.
//!
//! Invariant: the faces fill every family in [`FAMILIES`], so no widget asks for a family that is
//! not installed. Switching palettes never swaps out the font stack.

use egui::FontFamily;
use egui::epaint::text::VariationCoords;
use egui::{FontData, FontTweak};

const FIGTREE: &[u8] = include_bytes!("../../../assets/fonts/Figtree-Variable.ttf");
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

/// Every family a face of ours leads. egui's monospace keeps egui's own faces.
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
    pub(crate) fn data(&self, scale: f32) -> FontData {
        let coords = VariationCoords::new(self.coords.iter().copied());
        FontData::from_static(self.bytes).tweak(FontTweak { coords, scale, ..Default::default() })
    }
}

const FACES: [Face; 7] = [
    Face { name: "Figtree", bytes: FIGTREE, coords: &[(*b"wght", 400.0)], families: &[Fam::Proportional] },
    Face { name: "Figtree-Medium", bytes: FIGTREE, coords: &[(*b"wght", 500.0)], families: &[MEDIUM] },
    Face { name: "Figtree-SemiBold", bytes: FIGTREE, coords: &[(*b"wght", 600.0)], families: &[SEMIBOLD] },
    Face { name: "Figtree-Bold", bytes: FIGTREE, coords: &[(*b"wght", 700.0)], families: &[BOLD] },
    Face { name: "Archivo-Display", bytes: ARCHIVO, coords: &[(*b"wght", 620.0), (*b"wdth", 118.0)], families: &[DISPLAY] },
    Face { name: "GeistMono-Medium", bytes: GEIST_MONO, coords: &[(*b"wght", 500.0)], families: &[MONO] },
    Face { name: "GeistMono-Bold", bytes: GEIST_MONO, coords: &[(*b"wght", 700.0)], families: &[MONO_BOLD] },
];

/// The bundled faces.
pub(crate) fn faces() -> &'static [Face] {
    &FACES
}

/// The weight (`wght`) a family's fallback faces draw at, where it is not regular.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn weight(family: Fam) -> Option<u16> {
    match family {
        SEMIBOLD => Some(600),
        MONO => Some(500),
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

/// Archivo for app wordmarks.
pub fn display() -> FontFamily {
    DISPLAY.family()
}

/// Labels and badges in Geist Mono.
pub fn mono() -> FontFamily {
    MONO.family()
}

/// Emphasized labels in Geist Mono.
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
