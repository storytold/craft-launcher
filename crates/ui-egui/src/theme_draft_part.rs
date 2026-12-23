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
    /// Cards and the boxes on a page (`surface.panel`).
    Cards,
    /// Headings, names and the text of controls (`text.normal`). The editor calls it Headings.
    Text,
    /// Descriptions and other secondary text (`text.muted`), which the editor calls Body. The faint
    /// text of small labels (`text.faint`) goes with it, or it would stay the old colour beside it.
    Muted,
}

impl Part {
    pub const ALL: [Self; 6] = [Self::Background, Self::Header, Self::Buttons, Self::Cards, Self::Text, Self::Muted];

    pub fn label(self) -> &'static str {
        match self {
            Self::Background => crate::i18n::t("Background"),
            Self::Header => crate::i18n::t("Header"),
            Self::Buttons => crate::i18n::t("Buttons"),
            Self::Cards => crate::i18n::t("Cards"),
            Self::Text => crate::i18n::t("Headings"),
            Self::Muted => crate::i18n::t("Body"),
        }
    }

    /// The token this colour is read from, and those pinned with it.
    pub(super) fn tokens(self) -> &'static [ColorToken] {
        match self {
            Self::Background => &[ColorToken::SurfaceBackground],
            Self::Header => &[ColorToken::SurfaceChrome],
            Self::Buttons => &[ColorToken::SurfaceControl],
            Self::Cards => &[ColorToken::SurfacePanel],
            Self::Text => &[ColorToken::TextNormal],
            Self::Muted => &[ColorToken::TextMuted, ColorToken::TextFaint],
        }
    }
}
