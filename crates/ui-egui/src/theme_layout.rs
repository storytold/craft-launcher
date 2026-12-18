//! What a theme carries besides its colours and shape: the card layout (Settings > Appearance >
//! Layout: Card height, Card gap, Color on hover) and the header's logo style. They are one
//! group: choosing a theme in the Theme picker applies that theme's group, and changing any of
//! the four changes them for the theme that is showing.
//!
//! The suite theme format (`craft_theme`) has no keys for these yet, so the launcher keeps them in
//! its own settings, by theme ([`Settings::theme_layouts`]). Nothing here reads or writes a theme
//! file or the suite folder, so ThemeCraft and the other Craft apps see no difference.
// shortcut: kept in the launcher's settings, by picker choice. Once theme files carry these keys
// (proposed for craft-libs), read them from the theme's `apps.artcraft-launcher` block first and
// keep this map for what the person changed. Until then Match suite has one layout, whichever
// suite theme ThemeCraft shows.
//!
//! Invariants: the live values stay in `Settings` (`card_shape_pct`, `card_gap_pct`,
//! `card_colour_hover`, `logo`), so everything that draws reads them as before; the map holds only
//! what differs from a theme's built-in layout, so a changed built-in reaches everyone who did not
//! change it; settings saved before themes carried a layout keep the values they have.

use serde::{Deserialize, Serialize};

use crate::brand::LogoStyle;
use crate::settings::Settings;
use crate::theme_suite::ThemeSource;

/// One theme's card layout and logo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeLayout {
    pub card_shape_pct: u16,
    pub card_gap_pct: u16,
    pub card_colour_hover: bool,
    pub logo: LogoStyle,
}

impl Default for ThemeLayout {
    /// The design system's cards: their own shape, apart, no colour under the pointer.
    fn default() -> Self {
        Self::MODERN
    }
}

impl ThemeLayout {
    pub const MODERN: Self = Self { card_shape_pct: 0, card_gap_pct: 100, card_colour_hover: false, logo: LogoStyle::AccentA };
    /// The card grid the launcher had before the design system: square cards that share their
    /// edges and light up in the app's colour (Jeremy, 18/12/2026).
    pub const CLASSIC: Self = Self { card_shape_pct: crate::card_style::SQUARE, card_gap_pct: 0, card_colour_hover: true, logo: LogoStyle::AccentA };

    /// The layout a built-in choice of the Theme picker starts with. `None` for a theme of the
    /// person's own, which starts with the layout that was showing when it was first chosen.
    pub fn built_in(source: ThemeSource) -> Option<Self> {
        match source {
            ThemeSource::Suite | ThemeSource::ArtCraft => Some(Self::MODERN),
            ThemeSource::Legacy => Some(Self::CLASSIC),
            ThemeSource::Mine => None,
        }
    }

    /// The group as `settings` has it now.
    pub fn of(settings: &Settings) -> Self {
        Self {
            card_shape_pct: settings.card_shape_pct,
            card_gap_pct: settings.card_gap_pct,
            card_colour_hover: settings.card_colour_hover,
            logo: settings.logo,
        }
    }

    fn apply(self, settings: &mut Settings) {
        settings.card_shape_pct = self.card_shape_pct;
        settings.card_gap_pct = self.card_gap_pct;
        settings.card_colour_hover = self.card_colour_hover;
        settings.logo = self.logo;
    }

    fn same_cards(self, other: Self) -> bool {
        Self { logo: other.logo, ..self } == other
    }
}

/// The name a theme's layout is kept under: the picker's choice, or the library id of the
/// person's own theme.
fn key(settings: &Settings) -> String {
    match (settings.theme_source, settings.own_theme.as_deref()) {
        (ThemeSource::Mine, Some(id)) => id.to_owned(),
        (ThemeSource::ArtCraft, _) => "artcraft".to_owned(),
        (ThemeSource::Legacy, _) => "legacy".to_owned(),
        (ThemeSource::Suite | ThemeSource::Mine, _) => "suite".to_owned(),
    }
}

impl Settings {
    /// Keeps the card layout and the logo with the theme that is showing. Called once a frame,
    /// before anything reads them.
    ///
    /// When the theme changed since the last call, that theme's group is applied: the one saved
    /// for it, else its built-in one, else (a theme of the person's own, first chosen) the group
    /// that is showing. Then the group that is showing is saved for the theme.
    pub fn sync_theme_layout(&mut self) {
        let key = key(self);
        let built_in = ThemeLayout::built_in(self.theme_source);
        if self.layout_theme.as_deref() != Some(key.as_str()) {
            // Settings from before themes carried a layout: values the person chose stay, and
            // become this theme's. Untouched values give way to the theme's own.
            let chosen_before = self.layout_theme.is_none() && ThemeLayout::of(self) != ThemeLayout::default();
            if !chosen_before && let Some(layout) = self.theme_layouts.get(&key).copied().or(built_in) {
                layout.apply(self);
            }
            self.layout_theme = Some(key.clone());
        }
        let showing = ThemeLayout::of(self);
        if built_in == Some(showing) {
            self.theme_layouts.remove(&key);
        } else if self.theme_layouts.get(&key) != Some(&showing) {
            self.theme_layouts.insert(key, showing);
        }
    }

    /// The card layout the theme that is showing starts with.
    fn theme_card_defaults(&self) -> ThemeLayout {
        ThemeLayout::built_in(self.theme_source).unwrap_or_default()
    }

    /// Whether Card height, Card gap and Color on hover are the theme's own.
    pub fn card_layout_is_default(&self) -> bool {
        ThemeLayout::of(self).same_cards(self.theme_card_defaults())
    }

    /// Puts Card height, Card gap and Color on hover back to the theme's own. The logo stays.
    pub fn restore_card_layout(&mut self) {
        ThemeLayout { logo: self.logo, ..self.theme_card_defaults() }.apply(self);
    }

    /// Forgets the layout kept for a library theme that was deleted.
    pub(crate) fn forget_theme_layout(&mut self, id: &str) {
        self.theme_layouts.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(source: ThemeSource) -> Settings {
        let mut settings = Settings { theme_source: source, ..Settings::default() };
        settings.sync_theme_layout();
        settings
    }

    fn pick(settings: &mut Settings, source: ThemeSource) {
        settings.theme_source = source;
        settings.sync_theme_layout();
    }

    #[test]
    fn choosing_a_theme_applies_its_card_layout_and_logo() {
        let mut s = on(ThemeSource::ArtCraft);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::MODERN);
        pick(&mut s, ThemeSource::Legacy);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::CLASSIC, "square, joined, colour on hover");
        pick(&mut s, ThemeSource::ArtCraft);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::MODERN);
        assert!(s.theme_layouts.is_empty(), "built-in layouts are not saved");
    }

    #[test]
    fn a_change_stays_with_the_theme_it_was_made_on() {
        let mut s = on(ThemeSource::ArtCraft);
        s.card_gap_pct = 40;
        s.logo = LogoStyle::Tile;
        s.sync_theme_layout();
        pick(&mut s, ThemeSource::Legacy);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::CLASSIC, "the other theme has its own");
        s.card_shape_pct = 100;
        s.sync_theme_layout();
        pick(&mut s, ThemeSource::ArtCraft);
        assert_eq!((s.card_gap_pct, s.logo), (40, LogoStyle::Tile));
        pick(&mut s, ThemeSource::Legacy);
        assert_eq!(s.card_shape_pct, 100);
        // Saved and loaded again, each theme still has its own.
        let mut loaded: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        loaded.sync_theme_layout();
        assert_eq!(loaded, s);
        pick(&mut loaded, ThemeSource::ArtCraft);
        assert_eq!(loaded.card_gap_pct, 40);
    }

    #[test]
    fn restore_puts_the_cards_back_to_the_themes_own_and_keeps_the_logo() {
        let mut s = on(ThemeSource::Legacy);
        assert!(s.card_layout_is_default());
        s.card_gap_pct = 150;
        s.card_colour_hover = false;
        s.logo = LogoStyle::Mark;
        s.sync_theme_layout();
        assert!(!s.card_layout_is_default());
        s.restore_card_layout();
        s.sync_theme_layout();
        assert!(s.card_layout_is_default());
        assert_eq!(ThemeLayout::of(&s), ThemeLayout { logo: LogoStyle::Mark, ..ThemeLayout::CLASSIC });
    }

    #[test]
    fn settings_from_before_keep_the_values_the_person_chose() {
        // Saved by a launcher without per-theme layouts: no `layout_theme`.
        let mut chosen: Settings = serde_json::from_str(r#"{"theme_source":"Legacy","card_gap_pct":60}"#).unwrap();
        chosen.sync_theme_layout();
        assert_eq!(chosen.card_gap_pct, 60);
        assert!(!chosen.card_colour_hover);
        // And they are now that theme's: another theme and back shows them again.
        pick(&mut chosen, ThemeSource::ArtCraft);
        pick(&mut chosen, ThemeSource::Legacy);
        assert_eq!(chosen.card_gap_pct, 60);
        // Values nobody touched give way to the theme's own.
        let mut untouched: Settings = serde_json::from_str(r#"{"theme_source":"Legacy"}"#).unwrap();
        untouched.sync_theme_layout();
        assert_eq!(ThemeLayout::of(&untouched), ThemeLayout::CLASSIC);
    }

    #[test]
    fn a_theme_of_the_persons_own_starts_with_the_layout_showing_and_keeps_it() {
        let mut s = on(ThemeSource::Legacy);
        s.own_theme = Some("user.mine".to_owned());
        pick(&mut s, ThemeSource::Mine);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::CLASSIC, "saved from Classic, it keeps Classic's cards");
        pick(&mut s, ThemeSource::ArtCraft);
        pick(&mut s, ThemeSource::Mine);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::CLASSIC);
        s.forget_theme_layout("user.mine");
        assert!(s.theme_layouts.is_empty());
    }
}
