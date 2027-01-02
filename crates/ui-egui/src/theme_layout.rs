//! What a theme carries besides its colours and shape: the card layout (Card height, Card gap,
//! Color on hover, Compact cards), the look of the Update buttons, the header's logo style, and the launcher's own Spacing
//! (Jeremy, 18/12/2026: it read as a theme choice, so it is the theme's). Icon size is not here:
//! the Apps toolbar's View button sets it with one click, so it is the person's view, the same
//! for every theme. They are one group
//! ([`ThemeLayout`]): choosing a theme applies that theme's group, and the Theme page's builder
//! changes it as part of its one draft (`theme_builder`).
//!
//! The suite theme format (`craft_theme`) has no keys for these yet, so the launcher keeps them in
//! its own settings, by theme ([`Settings::theme_layouts`]). Nothing here reads or writes a theme
//! file or the suite folder, so ThemeCraft and the other Craft apps see no difference.
// shortcut: kept in the launcher's settings, by picker choice. Once theme files carry these keys
// (proposed for craft-libs), read them from the theme's `apps.artcraft-launcher` block first and
// keep this map for what the person changed. Until then Match suite has one layout, whichever
// suite theme ThemeCraft shows.
//!
//! Invariants:
//! - The live values in `Settings` (`card_shape_pct`, `card_gap_pct`, `card_colour_hover`,
//!   `card_minimal`, `update_look`, `logo`, `spacing_pct`) are the saved group of the theme that is showing. Nothing writes them
//!   as a control is touched: an unsaved change lives in the builder's draft.
//! - A built-in theme (Match suite and the launcher's own) is never given a new entry in the map.
//!   An entry a launcher before the builder saved for one still applies, until Restore defaults
//!   or a Save as new takes it away ([`Settings::restore_theme_layout`],
//!   [`Settings::save_theme_layout`]).
//! - A theme of the person's own has an entry from its first save. Without one (made in
//!   ThemeCraft) it has the design system's layout, with Compact cards on where that was on for
//!   every theme before it joined the group ([`Settings::card_minimal_before_themes`]).
//! - Settings saved before themes carried a layout, or before Compact cards and Spacing joined the group, keep
//!   the values the person chose.

use serde::{Deserialize, Serialize};

use crate::brand::LogoStyle;
use crate::card_style::CardLook;
use crate::settings::Settings;
use crate::theme_suite::ThemeSource;
use crate::update_look::UpdateLook;

/// One theme's card layout and logo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeLayout {
    /// Card style. Absent in entries saved before it joined the group: Modern.
    pub card_look: CardLook,
    pub card_shape_pct: u16,
    pub card_gap_pct: u16,
    pub card_colour_hover: bool,
    /// Compact cards. Absent in entries saved before it joined the group: off.
    pub card_minimal: bool,
    /// The Update buttons. Absent in entries saved before it joined the group: outlined, until
    /// the first sync gives an entry with Classic cards solid ones.
    pub update_look: UpdateLook,
    /// The solid Update buttons of the light mode, where they have a colour of their own there. A
    /// field and not another kind of [`UpdateLook`]: launcher 0.21.1 reads the same settings file,
    /// skips a field it does not know, and would drop every setting over a kind it does not know.
    pub update_light: Option<UpdateLook>,
    pub logo: LogoStyle,
    /// Spacing (`density::SPACING`). Absent in entries saved before it joined the group: 100.
    pub spacing_pct: u16,
}

impl Default for ThemeLayout {
    /// The design system's cards: their own shape, apart, no colour under the pointer.
    fn default() -> Self {
        Self::MODERN
    }
}

impl ThemeLayout {
    pub const MODERN: Self = Self {
        card_look: CardLook::Modern,
        card_shape_pct: 0,
        card_gap_pct: 100,
        card_colour_hover: false,
        card_minimal: false,
        update_look: UpdateLook::Outlined,
        update_light: None,
        logo: LogoStyle::AccentA,
        spacing_pct: 100,
    };
    /// Joined Classic cards at their own height: the grid the launcher had before the design
    /// system, whose cards were one height at every width (`card_parts::card_row_height`). Its
    /// Update buttons are solid, as they were then (Jeremy, 19/12/2026).
    pub const CLASSIC: Self = Self {
        card_look: CardLook::Classic,
        card_shape_pct: 0,
        card_gap_pct: 0,
        card_colour_hover: true,
        update_look: UpdateLook::Solid(None),
        ..Self::MODERN
    };

    /// The layout of a built-in choice of the Theme page. `None` for a theme of the person's own.
    pub fn built_in(source: ThemeSource) -> Option<Self> {
        match source {
            ThemeSource::Suite | ThemeSource::ArtCraft => Some(Self::MODERN),
            ThemeSource::Legacy => Some(Self::CLASSIC),
            ThemeSource::Mine => None,
        }
    }

    /// The saved group of the theme that is showing, as `settings` has it.
    pub fn of(settings: &Settings) -> Self {
        Self {
            card_look: settings.card_look,
            card_shape_pct: settings.card_shape_pct,
            card_gap_pct: settings.card_gap_pct,
            card_colour_hover: settings.card_colour_hover,
            card_minimal: settings.card_minimal,
            update_look: settings.update_look,
            update_light: settings.update_light,
            logo: settings.logo,
            spacing_pct: settings.spacing_pct,
        }
    }

    /// The Update buttons in the dark or the light mode. Both are outlined, or both solid.
    pub fn update_look_in(self, dark: bool) -> UpdateLook {
        self.update_light.filter(|_| !dark && self.update_look.is_solid()).unwrap_or(self.update_look)
    }

    /// Solid Update buttons filled with `color` in the dark or the light mode, and as they were in
    /// the other: outlined ones get the theme's own fill there.
    pub(crate) fn with_update_fill(self, dark: bool, color: [u8; 3]) -> Self {
        let picked = UpdateLook::Solid(Some(color));
        let other = Some(self.update_look_in(!dark)).filter(|look| look.is_solid()).unwrap_or(UpdateLook::Solid(None));
        let (in_dark, in_light) = if dark { (picked, other) } else { (other, picked) };
        Self { update_look: in_dark, update_light: Some(in_light).filter(|look| *look != in_dark), ..self }
    }

    /// Whether the Update colour of the dark or the light mode was picked.
    pub(crate) fn update_fill_is_picked(self, dark: bool) -> bool {
        matches!(self.update_look_in(dark), UpdateLook::Solid(Some(_)))
    }

    /// The picked Update colour of the dark or the light mode let go: the buttons stay solid, in the
    /// theme's own fill. The other mode stays as it is.
    pub(crate) fn without_update_fill(self, dark: bool) -> Self {
        if !self.update_fill_is_picked(dark) {
            return self;
        }
        let (own, other) = (UpdateLook::Solid(None), self.update_look_in(!dark));
        let (in_dark, in_light) = if dark { (own, other) } else { (other, own) };
        Self { update_look: in_dark, update_light: Some(in_light).filter(|look| *look != in_dark), ..self }
    }

    fn apply(self, settings: &mut Settings) {
        settings.card_look = self.card_look;
        settings.card_shape_pct = self.card_shape_pct;
        settings.card_gap_pct = self.card_gap_pct;
        settings.card_colour_hover = self.card_colour_hover;
        settings.card_minimal = self.card_minimal;
        settings.update_look = self.update_look;
        settings.update_light = self.update_light;
        settings.logo = self.logo;
        settings.spacing_pct = self.spacing_pct;
    }
}

/// The name a theme's layout is kept under: the choice on the Theme page, or the library id of
/// the person's own theme.
fn key_of(source: ThemeSource, own: Option<&str>) -> String {
    match (source, own) {
        (ThemeSource::Mine, Some(id)) => id.to_owned(),
        (ThemeSource::ArtCraft, _) => "artcraft".to_owned(),
        (ThemeSource::Legacy, _) => "legacy".to_owned(),
        (ThemeSource::Suite | ThemeSource::Mine, _) => "suite".to_owned(),
    }
}

impl Settings {
    /// The key of the theme that is showing. `follows_suite`: the ThemeCraft sync flag. Without
    /// it Match suite shows and draws as Modern (`ThemeSource::shown`), so it has Modern's
    /// layout too: one name on the Theme page is one layout. Match suite's own entry is left
    /// as it is, for the day the flag is on. My theme with no theme chosen follows the same
    /// rule (`ThemeSource::shown_for`).
    fn layout_key(&self, follows_suite: bool) -> String {
        key_of(self.theme_source.shown_for(self.own_theme.is_some(), follows_suite), self.own_theme.as_deref())
    }

    /// The saved group of the theme `own` (a library id) or the built-in `source`, showing or
    /// not: the one kept for it, else its built-in one, else the design system's.
    pub fn theme_layout_of(&self, source: ThemeSource, own: Option<&str>) -> ThemeLayout {
        let key = key_of(source, own);
        if self.layout_theme.as_deref() == Some(key.as_str()) {
            return ThemeLayout::of(self);
        }
        let built_in = if own.is_some() && source == ThemeSource::Mine { None } else { ThemeLayout::built_in(source) };
        self.theme_layouts.get(&key).copied().or(built_in).unwrap_or_else(|| self.unsaved_layout())
    }

    /// The layout of a theme with none saved here and no built-in one (made in ThemeCraft): the
    /// design system's, with what was one choice for every theme before each theme had its own.
    fn unsaved_layout(&self) -> ThemeLayout {
        ThemeLayout {
            card_minimal: self.card_minimal_before_themes,
            spacing_pct: self.spacing_before_themes.unwrap_or(ThemeLayout::MODERN.spacing_pct),
            ..ThemeLayout::default()
        }
    }

    /// The built-in layout of the theme that is showing. `None` for a theme of the person's own.
    pub fn built_in_theme_layout(&self) -> Option<ThemeLayout> {
        let own = self.theme_source == ThemeSource::Mine && self.own_theme.is_some();
        if own { None } else { ThemeLayout::built_in(self.theme_source).or(Some(ThemeLayout::MODERN)) }
    }

    /// Keeps the card layout and the logo with the theme that is showing. Called once a frame,
    /// before anything reads them.
    ///
    /// When the theme changed since the last call, that theme's group is applied: the one saved
    /// for it, else its built-in one, else the design system's. Nothing is saved here, but for
    /// settings from an older launcher, whose values are kept as their theme's.
    /// `follows_suite`: the ThemeCraft sync flag ([`Self::layout_key`]).
    pub fn sync_theme_layout(&mut self, follows_suite: bool) {
        // The 0.21.1 candidates gave the built-in Classic theme square cards and stored that
        // height in the active fields. The cards have their own height again, as in v0.20.9, so
        // only that untouched built-in value follows it. Never touch a saved override or the layout of a personal theme.
        if self.theme_source == ThemeSource::Legacy
            && self.layout_theme.as_deref() == Some("legacy")
            && !self.theme_layouts.contains_key("legacy")
            && (!self.card_look_by_theme || self.card_look == CardLook::Classic)
            && self.card_shape_pct == crate::card_style::SQUARE
            && self.card_gap_pct == 0
            && self.card_colour_hover
        {
            self.card_shape_pct = ThemeLayout::CLASSIC.card_shape_pct;
        }
        if !self.card_minimal_by_theme {
            // Compact cards was one switch for every theme. On, each theme known keeps it on,
            // and so does a theme of the person's own that has no entry yet.
            if self.card_minimal {
                self.card_minimal_before_themes = true;
                for source in ThemeSource::ALL {
                    let own = ThemeLayout::built_in(source).unwrap_or_default();
                    self.theme_layouts.entry(key_of(source, None)).or_insert(own);
                }
                for layout in self.theme_layouts.values_mut() {
                    layout.card_minimal = true;
                }
            }
            self.card_minimal_by_theme = true;
        }
        if !self.card_look_by_theme {
            // Card style is new. A built-in theme that is showing takes its own (Classic for
            // Legacy), and so does a layout an older launcher saved for one: before this, every
            // theme had the Modern card, so nobody chose it.
            if let Some(own) = self.built_in_theme_layout().filter(|_| self.layout_theme.is_some()) {
                self.card_look = own.card_look;
            }
            for source in ThemeSource::ALL {
                if let (Some(saved), Some(own)) = (self.theme_layouts.get_mut(&key_of(source, None)), ThemeLayout::built_in(source)) {
                    saved.card_look = own.card_look;
                }
            }
            self.card_look_by_theme = true;
        }
        if !self.update_look_by_theme {
            // Solid Update buttons were the built-in Classic theme's alone, and a copy of it lost
            // them. A theme with Classic cards was made from it, so it has them back.
            let of = |look| if look == CardLook::Classic { ThemeLayout::CLASSIC } else { ThemeLayout::MODERN }.update_look;
            if self.layout_theme.is_some() {
                self.update_look = of(self.built_in_theme_layout().map_or(self.card_look, |own| own.card_look));
            }
            for (key, saved) in &mut self.theme_layouts {
                let built_in = ThemeSource::ALL.into_iter().find(|source| key_of(*source, None) == *key).and_then(ThemeLayout::built_in);
                saved.update_look = of(built_in.map_or(saved.card_look, |own| own.card_look));
            }
            self.update_look_by_theme = true;
        }
        if !self.spacing_by_theme {
            // Spacing was one choice for every theme. A choice the person made stays, for each
            // theme known, and for a theme of the person's own that has no entry yet.
            let spacing_pct = self.spacing_pct;
            if spacing_pct != ThemeLayout::MODERN.spacing_pct {
                self.spacing_before_themes = Some(spacing_pct);
                for source in ThemeSource::ALL {
                    let own = ThemeLayout::built_in(source).unwrap_or_default();
                    self.theme_layouts.entry(key_of(source, None)).or_insert(own);
                }
                for layout in self.theme_layouts.values_mut() {
                    layout.spacing_pct = spacing_pct;
                }
            }
            self.spacing_by_theme = true;
        }
        let key = self.layout_key(follows_suite);
        if self.layout_theme.as_deref() == Some(key.as_str()) {
            return;
        }
        // Settings from before themes carried a layout: values the person chose stay, and
        // become this theme's. Untouched values give way to the theme's own. Compact cards and
        // Spacing were not among those values then, so on their own they are not a choice of
        // layout: each theme already has them from the two steps above.
        let before = ThemeLayout::of(self);
        let cards_before = ThemeLayout { card_minimal: false, spacing_pct: ThemeLayout::MODERN.spacing_pct, ..before };
        let chosen_before = self.layout_theme.is_none() && cards_before != ThemeLayout::default();
        // They are the layout of the theme the settings hold, whatever shows in its place:
        // Match suite's stay Match suite's while it shows as Modern.
        let kept = chosen_before.then(|| {
            // Card style and solid Update buttons did not exist then, so they are the theme's own.
            let own = self.built_in_theme_layout().unwrap_or_default();
            (self.card_look, self.update_look) = (own.card_look, own.update_look);
            let kept = self.layout_key(true);
            // With no layout saved for that theme yet, the values were one choice for the whole
            // launcher (0.21.0 had no theme choice), so the theme that shows in its place has
            // them too: a logo chosen then is still in the header. A layout saved for the theme
            // is that theme's alone.
            if kept != key && !self.theme_layouts.contains_key(&kept) {
                let shown = self.theme_source.shown_for(self.own_theme.is_some(), follows_suite);
                let own = ThemeLayout::built_in(shown).unwrap_or_default();
                let layout = ThemeLayout { card_look: own.card_look, update_look: own.update_look, ..ThemeLayout::of(self) };
                self.theme_layouts.entry(key.clone()).or_insert(layout);
            }
            self.theme_layouts.insert(kept.clone(), ThemeLayout::of(self));
            kept
        });
        if kept.as_ref() != Some(&key) {
            let layout = self.theme_layouts.get(&key).copied().or_else(|| self.built_in_theme_layout()).unwrap_or_else(|| self.unsaved_layout());
            layout.apply(self);
        }
        self.layout_theme = Some(key);
    }

    /// Whether the built-in theme that is showing has a layout an older launcher saved for it.
    pub fn theme_layout_is_overridden(&self) -> bool {
        self.built_in_theme_layout().is_some_and(|own| ThemeLayout::of(self) != own)
    }

    /// Puts the built-in theme that is showing back to its own layout, and forgets the one an
    /// older launcher saved for it. A theme of the person's own is left as it is.
    pub fn restore_theme_layout(&mut self, follows_suite: bool) {
        if let Some(own) = self.built_in_theme_layout() {
            self.theme_layouts.remove(&self.layout_key(follows_suite));
            own.apply(self);
        }
    }

    /// Saves `layout` as that of `id`, a library theme of the person's own, and applies it when
    /// that theme is the one showing.
    pub fn save_theme_layout(&mut self, id: &str, layout: ThemeLayout) {
        self.theme_layouts.insert(id.to_owned(), layout);
        if self.theme_source == ThemeSource::Mine && self.own_theme.as_deref() == Some(id) {
            layout.apply(self);
            self.layout_theme = Some(id.to_owned());
        }
    }

    /// The key of the built-in theme that is showing ([`Self::layout_key`]). `None` for a theme
    /// of the person's own.
    pub fn built_in_layout_key(&self, follows_suite: bool) -> Option<String> {
        self.built_in_theme_layout().map(|_| self.layout_key(follows_suite))
    }

    /// Shows library theme `id` of the person's own, saved with `layout`. `from` is the built-in
    /// theme the layout was made from ([`Self::built_in_layout_key`], read when the save was
    /// asked for): the layout an older launcher saved for it goes with the new theme, and the
    /// built-in is its own again.
    ///
    /// `None` leaves every built-in its saved layout: the new theme does not last (the library
    /// is in memory, or another app deleted the theme already), so the layout would be lost
    /// with it, or the layout came from no built-in (a theme of the person's own, or one that
    /// another app deleted under its unsaved changes).
    pub fn show_saved_theme(&mut self, id: &str, layout: ThemeLayout, from: Option<&str>) {
        if let Some(key) = from {
            self.theme_layouts.remove(key);
        }
        self.own_theme = Some(id.to_owned());
        self.theme_source = ThemeSource::Mine;
        self.save_theme_layout(id, layout);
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
        settings.sync_theme_layout(true);
        settings
    }

    fn pick(settings: &mut Settings, source: ThemeSource) {
        settings.theme_source = source;
        settings.sync_theme_layout(true);
    }

    #[test]
    fn choosing_a_theme_applies_its_card_layout_and_logo() {
        let mut s = on(ThemeSource::ArtCraft);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::MODERN);
        pick(&mut s, ThemeSource::Legacy);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::CLASSIC, "joined, colour on hover");
        pick(&mut s, ThemeSource::ArtCraft);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::MODERN);
        assert!(s.theme_layouts.is_empty(), "built-in layouts are not saved");
    }

    #[test]
    fn the_classic_themes_cards_have_their_own_height() {
        assert_eq!(on(ThemeSource::Legacy).card_shape_pct, *crate::card_style::SHAPE.start());
    }

    /// Without the ThemeCraft sync flag Match suite shows as Modern, so it has Modern's layout:
    /// one name on the Theme page is one layout. A layout an older launcher saved for Match
    /// suite is kept, Restore defaults does not take it, and it is back with the flag.
    #[test]
    fn match_suite_has_the_modern_layout_until_the_launcher_follows_the_suite() {
        let old = ThemeLayout { card_gap_pct: 30, ..ThemeLayout::MODERN };
        let mut s = on(ThemeSource::Suite);
        s.theme_layouts.insert("suite".to_owned(), old);
        old.apply(&mut s);
        s.sync_theme_layout(false);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::MODERN, "what choosing Modern shows");
        s.restore_theme_layout(false);
        s.sync_theme_layout(true);
        assert_eq!((s.theme_source, ThemeLayout::of(&s)), (ThemeSource::Suite, old));
        // My theme with no theme chosen shows as Match suite, so it follows the same rule.
        s.theme_source = ThemeSource::Mine;
        s.sync_theme_layout(false);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::MODERN);
    }

    /// Values chosen before themes carried a layout were one choice for the whole launcher, so
    /// they stay in view. Without the ThemeCraft sync flag Match suite shows as Modern, which
    /// takes them, and they are also kept as Match suite's, for the day the flag is on.
    #[test]
    fn values_chosen_before_themes_stay_in_view_and_stay_match_suites() {
        let mut s: Settings = serde_json::from_str(r#"{"card_gap_pct":60}"#).unwrap();
        s.sync_theme_layout(false);
        assert_eq!((s.theme_source, s.card_gap_pct), (ThemeSource::Suite, 60));
        assert_eq!(s.theme_layouts.get("suite").map(|kept| kept.card_gap_pct), Some(60));
        s.sync_theme_layout(true);
        assert_eq!(s.card_gap_pct, 60);
    }

    /// 0.21.0 kept the logo as one Appearance setting and had no theme choice. That logo is
    /// still in the header after the update with the ThemeCraft sync flag off, after the
    /// settings are written and read again, and with the flag on.
    #[test]
    fn a_logo_chosen_in_0_21_0_survives_the_update() {
        let chosen = crate::brand::LogoStyle::Mark;
        let old = serde_json::to_string(&serde_json::json!({ "logo": chosen })).unwrap();
        let mut s: Settings = serde_json::from_str(&old).unwrap();
        assert_ne!(ThemeLayout::MODERN.logo, chosen, "the test needs a logo that is not Modern's own");
        s.sync_theme_layout(false);
        assert_eq!(s.logo, chosen, "with the flag off");
        let mut again: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        again.sync_theme_layout(false);
        assert_eq!(again.logo, chosen, "after a round trip");
        again.sync_theme_layout(true);
        assert_eq!(again.logo, chosen, "with the flag on");
    }

    /// The 0.21.1 candidates stored a square height for the built-in Classic theme. That value
    /// becomes the cards' own again; a height the person saved for the theme stays.
    #[test]
    fn only_the_unsaved_classic_default_gets_its_own_height_back() {
        for saved in [false, true] {
            let mut settings = on(ThemeSource::Legacy);
            settings.card_shape_pct = crate::card_style::SQUARE;
            if saved {
                let layout = ThemeLayout::of(&settings);
                settings.theme_layouts.insert("legacy".into(), layout);
            }
            settings.sync_theme_layout(true);
            assert_eq!(settings.card_shape_pct, if saved { crate::card_style::SQUARE } else { 0 });
        }
    }

    /// A built-in theme is never written: no call saves a layout for it, and a sync saves
    /// nothing whatever the live values are.
    #[test]
    fn nothing_saves_a_layout_for_a_built_in_theme() {
        for source in ThemeSource::ALL {
            let mut s = on(source);
            let own = ThemeLayout::of(&s);
            s.card_gap_pct = 40;
            s.logo = LogoStyle::Tile;
            s.sync_theme_layout(true);
            assert!(s.theme_layouts.is_empty(), "{source:?}: a sync saved a layout");
            assert!(s.theme_layout_is_overridden());
            s.restore_theme_layout(true);
            assert_eq!(ThemeLayout::of(&s), own, "{source:?}");
        }
    }

    /// A layout an older launcher saved for a built-in theme still applies when the theme is
    /// chosen, until Restore defaults forgets it.
    #[test]
    fn a_layout_saved_before_for_a_built_in_stays_until_restored() {
        let old = r#"{"theme_source":"ArtCraft","layout_theme":"artcraft","card_gap_pct":40,
            "theme_layouts":{"artcraft":{"card_shape_pct":0,"card_gap_pct":40,"card_colour_hover":false,"logo":"AccentA"}}}"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        s.sync_theme_layout(true);
        assert_eq!(s.card_gap_pct, 40);
        pick(&mut s, ThemeSource::Legacy);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::CLASSIC);
        pick(&mut s, ThemeSource::ArtCraft);
        assert_eq!(s.card_gap_pct, 40, "the saved layout is not lost");
        assert!(s.theme_layout_is_overridden());
        s.restore_theme_layout(true);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::MODERN);
        pick(&mut s, ThemeSource::Legacy);
        pick(&mut s, ThemeSource::ArtCraft);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::MODERN, "restored, it stays the theme's own");
    }

    #[test]
    fn settings_from_before_keep_the_values_the_person_chose() {
        // Saved by a launcher without per-theme layouts: no `layout_theme`.
        let mut chosen: Settings = serde_json::from_str(r#"{"theme_source":"Legacy","card_gap_pct":60}"#).unwrap();
        chosen.sync_theme_layout(true);
        assert_eq!((chosen.card_gap_pct, chosen.card_look), (60, CardLook::Classic));
        assert!(!chosen.card_colour_hover);
        // And they are now that theme's: another theme and back shows them again.
        pick(&mut chosen, ThemeSource::ArtCraft);
        pick(&mut chosen, ThemeSource::Legacy);
        assert_eq!(chosen.card_gap_pct, 60);
        // Values nobody touched give way to the theme's own.
        let mut untouched: Settings = serde_json::from_str(r#"{"theme_source":"Legacy"}"#).unwrap();
        untouched.sync_theme_layout(true);
        assert_eq!(ThemeLayout::of(&untouched), ThemeLayout::CLASSIC);
    }

    /// Compact cards was one switch for every theme before it joined the group. Settings saved
    /// with it on keep it on for every theme, and entries saved without it load as off.
    #[test]
    fn compact_cards_saved_as_one_switch_stays_on_for_every_theme() {
        let old = r#"{"theme_source":"Legacy","layout_theme":"legacy","card_minimal":true,"card_shape_pct":50,"card_gap_pct":0,
            "card_colour_hover":true,"theme_layouts":{"user.mine":{"card_shape_pct":25,"card_gap_pct":100,"card_colour_hover":false,"logo":"Mark"}}}"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        s.sync_theme_layout(true);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout { card_minimal: true, ..ThemeLayout::CLASSIC });
        pick(&mut s, ThemeSource::ArtCraft);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout { card_minimal: true, ..ThemeLayout::MODERN });
        s.own_theme = Some("user.mine".to_owned());
        pick(&mut s, ThemeSource::Mine);
        assert_eq!((s.card_shape_pct, s.card_minimal, s.logo), (25, true, LogoStyle::Mark));
        // A theme made in ThemeCraft and never chosen here had the switch too.
        s.own_theme = Some("user.from-themecraft".to_owned());
        s.sync_theme_layout(true);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout { card_minimal: true, ..ThemeLayout::MODERN });
        // Off, nothing is saved for any theme, and an entry without the key is off.
        // (Spacing at its default saves nothing either.)
        let off = r#"{"theme_source":"Mine","own_theme":"user.mine","layout_theme":"suite",
            "theme_layouts":{"user.mine":{"card_shape_pct":25,"card_gap_pct":100,"card_colour_hover":false,"logo":"Mark"}}}"#;
        let mut s: Settings = serde_json::from_str(off).unwrap();
        s.sync_theme_layout(true);
        assert_eq!((s.card_shape_pct, s.card_minimal), (25, false));
        assert_eq!(s.theme_layouts.len(), 1);
    }

    /// Card style is new: a Legacy theme kept from an older launcher, showing or saved, takes
    /// the Classic card, and a theme of the person's own keeps the Modern one.
    #[test]
    fn a_legacy_theme_from_before_takes_the_classic_card() {
        let old = r#"{"theme_source":"Legacy","layout_theme":"legacy","card_shape_pct":50,"card_gap_pct":30,"card_colour_hover":true,
            "theme_layouts":{"legacy":{"card_shape_pct":50,"card_gap_pct":30,"card_colour_hover":true,"logo":"AccentA"},
            "user.mine":{"card_shape_pct":25,"card_gap_pct":100,"card_colour_hover":false,"logo":"Mark"}}}"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        s.sync_theme_layout(true);
        assert_eq!((s.card_look, s.card_gap_pct), (CardLook::Classic, 30), "the card is Classic and the gap chosen stays");
        pick(&mut s, ThemeSource::ArtCraft);
        assert_eq!(s.card_look, CardLook::Modern);
        pick(&mut s, ThemeSource::Legacy);
        assert_eq!((s.card_look, s.card_gap_pct), (CardLook::Classic, 30));
        s.own_theme = Some("user.mine".to_owned());
        pick(&mut s, ThemeSource::Mine);
        assert_eq!(s.card_look, CardLook::Modern, "a theme of the person's own was not changed");
    }

    /// A copy of Classic saved while only the built-in theme had solid Update buttons has them
    /// again, once: Outlined chosen after that stays. A theme with Modern cards stays outlined.
    #[test]
    fn a_copy_of_classic_from_before_gets_its_solid_update_buttons_back() {
        let old = r#"{"theme_source":"Mine","own_theme":"user.classic-copy","layout_theme":"user.classic-copy","card_look":"Classic",
            "card_look_by_theme":true,"card_minimal_by_theme":true,"spacing_by_theme":true,
            "theme_layouts":{"user.classic-copy":{"card_look":"Classic"},"user.other":{"card_look":"Modern"}}}"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        s.sync_theme_layout(true);
        assert!(s.update_look.is_solid());
        assert!(!s.theme_layout_of(ThemeSource::Mine, Some("user.other")).update_look.is_solid());
        s.save_theme_layout("user.classic-copy", ThemeLayout { update_look: UpdateLook::Outlined, ..ThemeLayout::of(&s) });
        let mut again: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        again.sync_theme_layout(true);
        assert_eq!(again.update_look, UpdateLook::Outlined);
    }

    /// Spacing was one choice for every theme before it joined the group. A choice the person
    /// made stays on every theme known, and each theme can then have its own. Icon size is not a
    /// theme's: it stays as it is whatever theme is chosen.
    #[test]
    fn spacing_saved_as_one_choice_stays_on_every_theme() {
        use crate::settings::IconSize;
        let old = r#"{"theme_source":"ArtCraft","layout_theme":"artcraft","spacing_pct":140,"icon_size":"Large","card_minimal_by_theme":true}"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        s.sync_theme_layout(true);
        assert_eq!(s.spacing_pct, 140);
        pick(&mut s, ThemeSource::Legacy);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout { spacing_pct: 140, ..ThemeLayout::CLASSIC });
        // A theme of the person's own saved with another spacing keeps it, and the others keep theirs.
        s.show_saved_theme("user.mine", ThemeLayout { spacing_pct: 60, ..ThemeLayout::MODERN }, Some("legacy"));
        s.sync_theme_layout(true);
        assert_eq!(s.spacing_pct, 60);
        assert_eq!(s.theme_layout_of(ThemeSource::ArtCraft, None).spacing_pct, 140, "a theme not showing is read without choosing it");
        pick(&mut s, ThemeSource::ArtCraft);
        assert_eq!((s.spacing_pct, s.icon_size), (140, IconSize::Large), "the icon size followed no theme");
        // An untouched spacing saves nothing.
        let mut plain = on(ThemeSource::ArtCraft);
        plain.sync_theme_layout(true);
        assert!(plain.theme_layouts.is_empty());
        // A theme made in ThemeCraft and never chosen here had the spacing too, showing or not.
        let mine = r#"{"theme_source":"Mine","own_theme":"user.from-themecraft","spacing_pct":140}"#;
        let mut s: Settings = serde_json::from_str(mine).unwrap();
        s.sync_theme_layout(true);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout { spacing_pct: 140, ..ThemeLayout::MODERN });
        assert_eq!(s.theme_layout_of(ThemeSource::Mine, Some("user.another")).spacing_pct, 140);
    }

    /// Spacing alone, from before themes carried a layout, is not a layout the person chose: the
    /// theme keeps its own cards, with that spacing.
    #[test]
    fn spacing_alone_does_not_replace_a_themes_own_layout() {
        let mut s: Settings = serde_json::from_str(r#"{"theme_source":"Legacy","spacing_pct":140}"#).unwrap();
        s.sync_theme_layout(true);
        let own = ThemeLayout { spacing_pct: 140, ..ThemeLayout::CLASSIC };
        assert_eq!(ThemeLayout::of(&s), own);
        pick(&mut s, ThemeSource::ArtCraft);
        pick(&mut s, ThemeSource::Legacy);
        assert_eq!(ThemeLayout::of(&s), own);
        // With a card value the person did choose, both stay.
        let mut s: Settings = serde_json::from_str(r#"{"theme_source":"Legacy","spacing_pct":140,"card_gap_pct":60}"#).unwrap();
        s.sync_theme_layout(true);
        assert_eq!((s.card_gap_pct, s.spacing_pct, s.card_colour_hover), (60, 140, false));
    }

    /// Compact cards alone, from before themes carried a layout, is not a layout the person chose:
    /// the theme keeps its own cards, with Compact cards on.
    #[test]
    fn compact_cards_alone_does_not_replace_a_themes_own_layout() {
        let mut s: Settings = serde_json::from_str(r#"{"theme_source":"Legacy","card_minimal":true}"#).unwrap();
        s.sync_theme_layout(true);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout { card_minimal: true, ..ThemeLayout::CLASSIC });
        pick(&mut s, ThemeSource::ArtCraft);
        pick(&mut s, ThemeSource::Legacy);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout { card_minimal: true, ..ThemeLayout::CLASSIC });
        // With a card value the person did choose, both stay.
        let mut s: Settings = serde_json::from_str(r#"{"theme_source":"Legacy","card_minimal":true,"card_gap_pct":60}"#).unwrap();
        s.sync_theme_layout(true);
        assert_eq!((s.card_gap_pct, s.card_minimal, s.card_colour_hover), (60, true, false));
    }

    /// A theme of the person's own keeps the layout it was saved with, a built-in's old layout
    /// goes with a theme saved from it, and a theme never saved here has the design system's.
    #[test]
    fn a_theme_of_the_persons_own_keeps_the_layout_it_was_saved_with() {
        let mut s = on(ThemeSource::Legacy);
        s.theme_layouts.insert("legacy".to_owned(), ThemeLayout { card_gap_pct: 30, ..ThemeLayout::CLASSIC });
        let saved = ThemeLayout { card_gap_pct: 30, card_minimal: true, logo: LogoStyle::Mark, ..ThemeLayout::CLASSIC };
        // A theme that will not last takes nothing from the built-in it was saved from.
        let mut web = s.clone();
        web.show_saved_theme("user.mine", saved, None);
        pick(&mut web, ThemeSource::Legacy);
        assert_eq!(ThemeLayout::of(&web).card_gap_pct, 30, "the built-in's saved layout went with a theme that does not last");
        s.show_saved_theme("user.mine", saved, Some("legacy"));
        s.sync_theme_layout(true);
        assert_eq!(ThemeLayout::of(&s), saved);
        pick(&mut s, ThemeSource::Legacy);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::CLASSIC, "the built-in is its own again");
        pick(&mut s, ThemeSource::Mine);
        assert_eq!(ThemeLayout::of(&s), saved);
        // Saved and loaded again, it is the same.
        let mut loaded: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        loaded.sync_theme_layout(true);
        assert_eq!(loaded, s);
        // Restore defaults does not touch a theme of the person's own here: the builder drafts it.
        s.restore_theme_layout(true);
        assert_eq!(ThemeLayout::of(&s), saved);
        s.forget_theme_layout("user.mine");
        s.own_theme = Some("user.from-themecraft".to_owned());
        s.sync_theme_layout(true);
        assert_eq!(ThemeLayout::of(&s), ThemeLayout::MODERN, "a theme never saved here has the design system's layout");
        assert!(s.theme_layouts.is_empty());
    }
}
