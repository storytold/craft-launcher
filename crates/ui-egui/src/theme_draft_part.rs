//! The parts of the window that have a colour of their own in the theme editor, beside the seeds: their
//! names, and the suite tokens each is pinned in. How a pick is made and let go is in `theme_draft` and
//! `theme_draft_release`.
//!
//! Invariant: no token is in two parts, so a pick of one never writes over another's.

use craft_theme::ColorToken;

/// A colour the editor pins as picked, beside the seeds: it has no seed of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The page behind the cards (`surface.background`). Exact colors pins the same colour to Base;
    /// a pick goes before that.
    Background,
    /// The header bar (`surface.chrome`).
    Header,
    /// Buttons, the header's among them (`surface.control`).
    Buttons,
    /// The wells (`surface.sunken`): text fields, the tabs and the side menu's rows at rest, the bar
    /// of a slider and of a switch that is off, note boxes and the table's header. One colour for them all, as the suite has it.
    Fields,
    /// The chosen tab, menu row or switch cell, and the header's button of an open page
    /// (`state.selected`).
    Selected,
    /// Menus, dropdown lists and pop-up panels (`surface.raised`).
    Menus,
    /// Cards and the boxes on a page (`surface.panel`).
    Cards,
    /// The edges of cards, buttons, fields and menus, and the lines between rows (`line.border` and
    /// the three edges beside it). One colour for them all: ThemeCraft has them apart.
    Borders,
    /// Headings, names and the text of controls (`text.normal`). The editor calls it Headings.
    Text,
    /// Descriptions and other secondary text (`text.muted`), which the editor calls Body. The faint
    /// text of small labels (`text.faint`) goes with it, or it would stay the old colour beside it.
    Muted,
}

impl Part {
    // Keep declaration order so `index` addresses the corresponding cached value.
    pub const ALL: [Self; 10] = [
        Self::Background,
        Self::Header,
        Self::Buttons,
        Self::Fields,
        Self::Selected,
        Self::Menus,
        Self::Cards,
        Self::Borders,
        Self::Text,
        Self::Muted,
    ];

    /// The parts text is painted on.
    pub(super) const SURFACES: [Self; 7] = [Self::Background, Self::Header, Self::Buttons, Self::Fields, Self::Selected, Self::Menus, Self::Cards];

    pub fn label(self) -> &'static str {
        match self {
            Self::Background => crate::i18n::t("Background"),
            Self::Header => crate::i18n::t("Header"),
            Self::Buttons => crate::i18n::t("Buttons"),
            Self::Fields => crate::i18n::t("Tabs and fields"),
            Self::Selected => crate::i18n::t("Selected"),
            Self::Menus => crate::i18n::t("Menus"),
            Self::Cards => crate::i18n::t("Cards"),
            Self::Borders => crate::i18n::t("Borders"),
            Self::Text => crate::i18n::t("Headings"),
            Self::Muted => crate::i18n::t("Body"),
        }
    }

    /// The part's position in [`Self::ALL`], for dense fixed-size caches.
    pub(super) const fn index(self) -> usize {
        self as usize
    }

    /// The token this colour is read from, and those pinned with it.
    pub(super) fn tokens(self) -> &'static [ColorToken] {
        match self {
            Self::Background => &[ColorToken::SurfaceBackground],
            Self::Header => &[ColorToken::SurfaceChrome],
            Self::Buttons => &[ColorToken::SurfaceControl],
            Self::Fields => &[ColorToken::SurfaceSunken],
            Self::Selected => &[ColorToken::StateSelected],
            Self::Menus => &[ColorToken::SurfaceRaised],
            Self::Cards => &[ColorToken::SurfacePanel],
            Self::Borders => &[ColorToken::LineBorder, ColorToken::LineControlEdge, ColorToken::LineDivider, ColorToken::LineButtonEdge],
            Self::Text => &[ColorToken::TextNormal],
            Self::Muted => &[ColorToken::TextMuted, ColorToken::TextFaint],
        }
    }
}
