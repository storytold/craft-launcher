//! The suite theme in the launcher: the theme people pick and edit in ThemeCraft, read from the
//! suite folder (`craft-theme-store`, `selection.json`) and watched, so a theme pushed to all apps
//! restyles the launcher at once.
//!
//! - [`ThemeSource`] (Settings > Appearance > Theme) either follows the suite or pins one of the
//!   launcher's own themes.
//! - The launcher's palettes are theme files (`themes/*.json`): ThemeCraft can import and copy them.
//!   With nothing chosen in the suite, the launcher shows its own ArtCraft theme.
//! - Mode, Density and Text size stay the launcher's settings: Density resolves as the suite Size and
//!   Text size as the suite text size.
//! - The Theme page's builder (`theme_builder`, [`crate::theme_draft`]) previews a draft here before
//!   it is saved.
//! - The Theme page lists the user's library themes, to rename or delete ([`library`]).
//!
//! Invariant: the suite folder is written only through [`SuiteTheme::save`], [`SuiteTheme::rename`]
//! and [`SuiteTheme::delete`], at the user's word (Save, Save as new, Rename,
//! Delete after its confirm): a new library theme, a save over a library theme the user owns, the
//! suite's theme choice, and a library theme removed. A built-in theme is never written.

use std::sync::{Arc, LazyLock};

use craft_theme::{
    AppDefaults, AppId, AppOverrides, ComponentSet, Contrast, Mode, ModeChoice, Size, SuiteChoice, SystemAppearance, TextSize, ThemeDef, ThemeId,
    ThemePair, format, resolve_selection,
};
use craft_theme_store::{FileKind, FileStamp, Problem, SuiteClient};
use serde::{Deserialize, Serialize};

use crate::theme::{Palette, Tokens};

/// The launcher's id in theme files' `apps` blocks.
pub const APP_ID: &str = "artcraft-launcher";

const ARTCRAFT_FILE: &[u8] = include_bytes!("../themes/artcraft-launcher.artcraft.json");
const LEGACY_FILE: &[u8] = include_bytes!("../themes/artcraft-launcher.legacy.json");

/// Where the launcher takes its colours from. Settings > Appearance > Theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeSource {
    /// The launcher's own ArtCraft theme, whatever the suite shows.
    ArtCraft,
    /// The launcher's colours before the design system ([`crate::theme_legacy`]).
    Legacy,
    /// A library theme saved from the Theme page's editor for the launcher only
    /// (`Settings::own_theme`).
    Mine,
    /// The suite theme chosen in ThemeCraft or any Craft app. Default, including for a source a
    /// newer launcher saved, so an unknown one does not cost the other settings.
    #[default]
    #[serde(other)]
    Suite,
}

impl ThemeSource {
    pub const ALL: [Self; 3] = [Self::Suite, Self::ArtCraft, Self::Legacy];

    /// The source the launcher draws and the Theme page marks as chosen: Match suite only while
    /// the launcher `follows_suite` (the ThemeCraft sync flag), else the launcher's own Modern.
    pub fn shown(self, follows_suite: bool) -> Self {
        if self == Self::Suite && !follows_suite { Self::ArtCraft } else { self }
    }

    /// [`Self::shown`] for the setting as it is kept. My theme with no theme chosen (`has_own`)
    /// is Match suite first: there is no theme of the person's own to draw, so the colours, the
    /// layout and the choice marked on the Theme page all follow the one rule.
    pub fn shown_for(self, has_own: bool, follows_suite: bool) -> Self {
        let source = if self == Self::Mine && !has_own { Self::Suite } else { self };
        source.shown(follows_suite)
    }

    /// The name in the Theme picker. ArtCraft shows as Modern and Legacy as Classic, the names of
    /// the card styles they bring; the identifiers stay, as saved settings hold them.
    pub fn label(self) -> &'static str {
        match self {
            Self::Suite => crate::i18n::t("Match suite"),
            Self::ArtCraft => crate::i18n::t("Modern"),
            Self::Legacy => crate::i18n::t("Classic"),
            Self::Mine => crate::i18n::t("My theme"),
        }
    }
}

fn parse(file: &[u8]) -> Option<ThemeDef> {
    format::parse(file).map(|parsed| parsed.theme).map_err(|error| log::error!("a built-in launcher theme does not parse: {error}")).ok()
}

static OWN: LazyLock<[Option<ThemeDef>; 2]> = LazyLock::new(|| [parse(ARTCRAFT_FILE), parse(LEGACY_FILE)]);

/// The launcher's own theme drawn in `palette`'s colours, as ThemeCraft reads it.
pub fn own_theme(palette: Palette) -> Option<&'static ThemeDef> {
    let [artcraft, legacy] = &*OWN;
    match palette {
        Palette::ArtCraft => artcraft.as_ref(),
        Palette::Legacy => legacy.as_ref(),
    }
}

/// The theme file of `palette`, byte for byte, to import into ThemeCraft.
pub fn own_theme_file(palette: Palette) -> &'static [u8] {
    match palette {
        Palette::ArtCraft => ARTCRAFT_FILE,
        Palette::Legacy => LEGACY_FILE,
    }
}

fn own_id(palette: Palette) -> ThemeId {
    own_theme(palette).map_or_else(ThemeId::suite_default, |theme| theme.id.clone())
}

/// Which of the launcher's palettes `id` draws as: its own two themes, and the suite default.
fn own_palette(id: &ThemeId) -> Option<Palette> {
    if *id == own_id(Palette::Legacy) {
        Some(Palette::Legacy)
    } else if *id == own_id(Palette::ArtCraft) || *id == ThemeId::suite_default() {
        Some(Palette::ArtCraft)
    } else {
        None
    }
}

fn app_id() -> Option<AppId> {
    AppId::parse(APP_ID).ok()
}

/// The suite default `craft.artcraft` with the launcher's ArtCraft colours as its launcher block, so
/// the suite default draws the launcher as it always has.
// shortcut: the block is added here, not in craft-libs' artcraft.json; drop this once that file
// carries `apps.artcraft-launcher` (proposed with the type and button keys).
pub(crate) fn with_launcher_block(mut theme: ThemeDef) -> ThemeDef {
    if let (Some(app), Some(own)) = (app_id(), own_theme(Palette::ArtCraft)) {
        theme.apps.entry(app).or_insert_with(|| AppOverrides {
            pins: own.pins.clone(),
            high_contrast: own.high_contrast.clone(),
            shape: own.shape,
            ..AppOverrides::default()
        });
    }
    theme
}

/// Finds a theme by id: the launcher's own, then the suite's (built-ins and the library themes in
/// use). `None` falls back to the launcher's default.
fn find(id: &ThemeId, suite: &dyn Fn(&ThemeId) -> Option<ThemeDef>) -> Option<ThemeDef> {
    for palette in Palette::ALL {
        if *id == own_id(palette) {
            return own_theme(palette).cloned();
        }
    }
    let theme = suite(id)?;
    Some(if *id == ThemeId::suite_default() { with_launcher_block(theme) } else { theme })
}

/// What the launcher draws: both appearances' tokens and the themes they came from.
#[derive(Clone, Debug)]
pub struct Look {
    pub dark: Tokens,
    pub light: Tokens,
    /// The palette that fills the launcher colours the suite has no token for: Legacy when both
    /// modes show the Legacy theme, else ArtCraft. Type and button style are the same in every
    /// theme ([`crate::skin`]).
    pub palette: Palette,
    /// The themes shown in the light and the dark mode, for the craft-ui pages.
    pub themes: [Option<Arc<ThemeDef>>; 2],
    /// The contrast both modes are drawn in, for the craft-ui pages.
    pub contrast: Contrast,
}

impl Look {
    /// The tokens of `dark` or light.
    pub fn tokens(&self, dark: bool) -> Tokens {
        if dark { self.dark } else { self.light }
    }
}

/// The suite Size of the Density setting.
fn size(compact: bool) -> Size {
    if compact { Size::Compact } else { Size::Comfortable }
}

/// The suite text size of the Text size setting (90, 100, 110 or 125 %).
fn text_size(percent: u16) -> TextSize {
    match percent {
        0..=95 => TextSize::Tiny,
        96..=105 => TextSize::Small,
        106..=117 => TextSize::Medium,
        _ => TextSize::Large,
    }
}

/// The launcher's settings a look depends on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub source: ThemeSource,
    /// The library theme [`ThemeSource::Mine`] shows.
    pub own: Option<ThemeId>,
    pub compact: bool,
    pub text_percent: u16,
}

impl Wanted {
    /// What `settings` asks for. `follows_suite`: the ThemeCraft sync flag
    /// (`FeatureFlags::themecraft_sync`). While it is off the launcher follows no other app, so
    /// Match suite, the default, draws as the launcher's own Modern theme. The setting itself is
    /// left as it is, so Match suite is back the day the flag is on.
    pub fn of(settings: &crate::settings::Settings, follows_suite: bool) -> Self {
        let own = settings.own_theme.as_deref().and_then(|id| ThemeId::parse_user(id).ok());
        Self {
            source: settings.theme_source.shown_for(own.is_some(), follows_suite),
            own,
            compact: settings.compact_density,
            text_percent: settings.text_scale_pct.unwrap_or(100),
        }
    }

    /// The library theme the launcher shows on its own, if it does.
    fn own_theme(&self) -> Option<&ThemeId> {
        self.own.as_ref().filter(|_| self.source == ThemeSource::Mine)
    }
}

/// Resolves `wanted` against the suite's choice. A `draft` shows in place of both. `suite` finds the
/// suite's themes. Pure.
pub fn resolve(wanted: &Wanted, chosen: &SuiteChoice, draft: Option<&ThemeDef>, suite: &dyn Fn(&ThemeId) -> Option<ThemeDef>) -> Look {
    let defaults = AppDefaults {
        theme: ThemePair::same(own_id(Palette::ArtCraft)),
        mode: ModeChoice::System,
        size: size(wanted.compact),
        sizes: Default::default(),
        set: ComponentSet::Productivity,
    };
    let mut selection = chosen.with_defaults(&defaults);
    selection.size = size(wanted.compact);
    selection.text_size = text_size(wanted.text_percent);
    match wanted.source {
        ThemeSource::Suite => {}
        ThemeSource::ArtCraft => selection.theme = ThemePair::same(own_id(Palette::ArtCraft)),
        ThemeSource::Legacy => selection.theme = ThemePair::same(own_id(Palette::Legacy)),
        ThemeSource::Mine => {
            if let Some(id) = wanted.own_theme() {
                selection.theme = ThemePair::same(id.clone());
            }
        }
    }
    if let Some(draft) = draft {
        selection.theme = ThemePair::same(draft.id.clone());
    }
    let app = app_id();
    let mut lookup = |id: &ThemeId| match draft {
        Some(draft) if draft.id == *id => Some(draft.clone()),
        _ => find(id, suite),
    };
    let shown = [Mode::Light, Mode::Dark].map(|mode| {
        selection.mode = if mode == Mode::Dark { ModeChoice::Dark } else { ModeChoice::Light };
        resolve_selection(&selection, SystemAppearance::default(), mode, &defaults, app.as_ref(), &mut lookup)
    });
    let skin = match shown.each_ref().map(|s| own_palette(&s.theme)) {
        [Some(Palette::Legacy), Some(Palette::Legacy)] => Palette::Legacy,
        _ => Palette::ArtCraft,
    };
    let themes = shown.each_ref().map(|s| lookup(&s.theme).map(Arc::new));
    let ([light, dark], [light_theme, dark_theme]) = (&shown, &themes);
    let [light, dark] = [(light, light_theme), (dark, dark_theme)].map(|(s, theme)| {
        // A single-variant theme shows its own variant in the other mode too.
        let is_dark = s.resolved.variant_used == Mode::Dark;
        // The launcher's own themes keep their tuned colours where the suite has no token; high
        // contrast moves pinned colours, so it derives them all.
        let tuned = own_palette(&s.theme).filter(|_| s.appearance.contrast == Contrast::Standard).map(|p| Tokens::of(p, is_dark));
        let mut color = s.resolved.tokens.color;
        let mut kept = crate::theme_map::Kept::default();
        if let Some((theme, text_theme)) = theme.as_deref().and_then(|theme| Some((theme, crate::theme_draft::text_theme(theme)?))) {
            let text = craft_theme::resolve(&text_theme, s.appearance, app.as_ref()).tokens.color.text;
            (color.text.normal, color.text.muted, color.text.faint) = (text.normal, text.muted, text.faint);
            // High contrast is asked for to read better, so there every text colour is fitted.
            if s.appearance.contrast == Contrast::Standard {
                kept = crate::theme_draft::kept_text(theme, s.resolved.variant_used);
            }
        }
        let t = crate::theme_map::tokens(&color, is_dark, tuned.as_ref(), skin, crate::theme_shape::Shape::of(&s.resolved.tokens.shape), kept);
        // Of the variant drawn, which in a theme of one mode is not always the mode asked for.
        let look = craft_theme::Appearance { mode: s.resolved.variant_used, ..s.appearance };
        let track = theme.as_deref().map_or(crate::theme_map::RestTrack::Theme, |theme| crate::theme_draft::rest_track(theme, look));
        crate::theme_map::with_rest_track(t, track)
    });
    // The suite has one contrast for both modes.
    let [contrast, _] = shown.each_ref().map(|s| s.appearance.contrast);
    Look { dark, light, palette: skin, themes, contrast }
}

/// Where a theme saved from the editor goes: the launcher's own choice, or the suite's, which every
/// Craft app follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Launcher,
    AllApps,
}

/// A save that finished: the theme's id in the library (a new one when the library gave the
/// copy a free id) and where it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub id: ThemeId,
    pub scope: Scope,
}

/// The suite theme as the launcher follows it: the suite folder's client, the look last resolved
/// from it, and the editor's draft.
pub struct SuiteTheme {
    client: SuiteClient,
    /// What the look was resolved from: the settings, the suite's generation and the draft's
    /// revision.
    resolved: Option<(Wanted, u64, u64)>,
    look: Look,
    /// Goes up by one each time [`Self::look`] changes.
    revision: u64,
    draft: Option<Arc<ThemeDef>>,
    draft_revision: u64,
    /// The library theme the draft is an edit of, with its file's stamp when the edit started: what
    /// a save replaces. `None` for a draft new to the library.
    replaces: Option<(ThemeId, FileStamp)>,
    /// A saved draft stays shown until the library theme it became is loaded, so the look does
    /// not fall back in between.
    held: Option<ThemeId>,
    /// The stamp the library list held for the theme when its save was sent. `None` for a save
    /// that added a theme.
    before_save: Option<FileStamp>,
    saving: Option<library::Saving>,
    /// A Use in all apps save whose theme is in the library and whose theme choice is on its way
    /// to the suite: the save is done when that is answered.
    selecting: Option<Saved>,
    /// The last save's outcome, for the editor's notice.
    notice: Option<Result<Saved, String>>,
    /// A finished save the settings have not taken yet ([`Self::take_saved`]).
    unapplied: Option<Saved>,
    /// A rename or delete on its way to the suite folder, and the last one's outcome.
    library: library::LibraryState,
    /// Whether the library is a folder on this machine. An in-memory one (the web build) loses
    /// its themes when the launcher closes or the page reloads.
    kept: bool,
}

impl SuiteTheme {
    fn with_client(client: SuiteClient, look: Look) -> Self {
        Self {
            client,
            resolved: None,
            look,
            revision: 0,
            draft: None,
            draft_revision: 0,
            replaces: None,
            held: None,
            before_save: None,
            saving: None,
            selecting: None,
            notice: None,
            unapplied: None,
            library: library::LibraryState::default(),
            kept: false,
        }
    }

    /// An in-memory suite, as tests, mocks and the web build use: nothing chosen, so the launcher's
    /// own theme shows until [`Self::open`].
    pub fn memory(wanted: &Wanted) -> Self {
        let look = resolve(wanted, &SuiteChoice::default(), None, &|id| craft_theme::builtins().iter().find(|t| t.id == *id).cloned());
        Self::with_client(SuiteClient::memory(), look)
    }

    /// Follows the suite folder this machine shares with the other Craft apps
    /// (`%LOCALAPPDATA%\ArtCraft\themes` on Windows, or `CRAFT_SUITE_DIR`). `wake` asks for a frame
    /// when another app changes the selection.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        use craft_theme_store::{StoreOptions, SuiteDir};
        let options = StoreOptions::new(concat!("artcraft-launcher ", env!("CARGO_PKG_VERSION")));
        self.client = SuiteClient::new(craft_theme_store::SuiteWatch::open(&SuiteDir::resolve(false), options, wake));
        self.resolved = None;
        self.saving = None;
        self.selecting = None;
        self.kept = true;
    }

    /// Whether a saved theme outlives this run of the launcher: the library is the suite folder.
    /// False in the web build, whose library is in memory: the Theme page then says that saved
    /// themes are not kept, in place of showing a save as lasting.
    pub fn keeps_themes(&self) -> bool {
        self.kept
    }

    /// Counts the in-memory library as the suite folder, so a test can follow a desktop save.
    #[cfg(test)]
    pub(crate) fn keep_themes_for_test(&mut self) {
        self.kept = true;
    }

    /// Takes the suite's news, then resolves again when the suite, `wanted` or the draft changed
    /// since the last call. Returns whether [`Self::look`] changed.
    pub fn refresh(&mut self, wanted: &Wanted) -> bool {
        self.client.sync();
        self.settle_save();
        if self.selecting.is_some() {
            // An in-memory suite has answered the theme choice already; a folder answers later.
            self.client.sync();
        }
        self.settle_selection();
        self.settle_library();
        // While a Use in all apps choice is on its way the draft stays, loaded or not: a refusal
        // needs it to try again with, and the Theme picker stays off until the choice is answered,
        // so that answer cannot land on a theme picked after it was sent.
        if self.selecting.is_none() && self.held.as_ref().is_some_and(|id| self.saved_is_listed(id)) {
            self.held = None;
            self.draft = None;
            self.replaces = None;
            self.draft_revision += 1;
        }
        // The launcher's own library theme keeps the current look until the library has been listed.
        if self.draft.is_none() && wanted.own_theme().is_some() && self.listing_pending() {
            return false;
        }
        // The generation of the snapshot resolved from, not the watch's: the watch may have a newer
        // one already, and its number would mark that one as resolved before it is read.
        let key = (wanted.clone(), self.client.snapshot().generation, self.draft_revision);
        if self.resolved.as_ref() == Some(&key) {
            return false;
        }
        self.resolved = Some(key);
        let client = &self.client;
        // `preview` and not `theme`: the launcher's own choice is in its settings, not in the suite's
        // selection, so the suite loads it only as a library theme it lists.
        // shortcut: such a theme follows a change when the library is listed again (a save from any
        // Craft app), not a file edited by hand; move the choice into the suite's selection
        // (`Scope::App`) to have it watched.
        let look = resolve(wanted, &client.shown(&craft_theme_store::Scope::Suite), self.draft.as_deref(), &|id| client.preview(id));
        // The themes too: the craft-ui pages read suite tokens the launcher has none for.
        let changed = look.dark != self.look.dark
            || look.light != self.look.light
            || look.palette != self.look.palette
            || look.themes != self.look.themes
            || look.contrast != self.look.contrast;
        self.look = look;
        if changed {
            self.revision += 1;
        }
        changed
    }

    /// Whether the library list has moved on to the saved theme `id`. The list may still hold the
    /// file the save replaced (a listing that failed keeps the old one), and letting the draft go
    /// then would show the old colours. Any other file counts, the save's own or a later one from
    /// another app: the library's theme is then the one to show. A theme the save added is listed
    /// once it is there.
    fn saved_is_listed(&self, id: &ThemeId) -> bool {
        match self.before_save {
            // No entry counts too: the list held the theme at the save, so another app has deleted it.
            Some(replaced) => self.stamp(id) != Some(replaced),
            None => self.client.preview(id).is_some(),
        }
    }

    /// True until the library has been listed once or the suite has said it cannot list it. A
    /// folder that cannot be read is an answer too: the look then resolves without the library.
    fn listing_pending(&self) -> bool {
        let unreadable = |problem: &Problem| matches!(problem, Problem::LibraryUnreadable { kind: FileKind::Theme, .. });
        !self.client.snapshot().listed && !self.client.problems().iter().any(unreadable)
    }

    pub fn look(&self) -> &Look {
        &self.look
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Goes up by one with every change in the suite folder: a theme saved, renamed or deleted, or
    /// another choice made in any Craft app.
    pub fn generation(&self) -> u64 {
        self.client.watch().generation()
    }

    /// The look `wanted` would give, without the draft: what a tile of the Theme page shows for a
    /// theme that is not the one chosen. Any theme the suite knows resolves, loaded or not.
    pub fn preview_look(&self, wanted: &Wanted) -> Look {
        let client = &self.client;
        resolve(wanted, &client.shown(&craft_theme_store::Scope::Suite), None, &|id| client.preview(id))
    }

    /// Any theme the suite knows, for a name or a preview.
    pub fn theme(&self, id: &ThemeId) -> Option<ThemeDef> {
        self.client.preview(id)
    }

    /// Whether `id` is a theme in the suite library, which a save may replace.
    pub fn in_library(&self, id: &ThemeId) -> bool {
        self.client.in_library(id)
    }

    /// The editor's draft, shown in place of the chosen theme until it is saved and loaded, or
    /// dropped.
    pub fn draft(&self) -> Option<&ThemeDef> {
        self.draft.as_deref()
    }

    /// A shared handle to the editor's draft, avoiding deep clones on redraws.
    pub(crate) fn draft_arc(&self) -> Option<Arc<ThemeDef>> {
        self.draft.clone()
    }

    /// Goes up by one each time the draft changes.
    pub(crate) fn draft_revision(&self) -> u64 {
        self.draft_revision
    }

    /// Whether the draft has a change no save has taken: a saved draft stays shown until its
    /// theme loads, with nothing left to save.
    pub fn draft_is_unsaved(&self) -> bool {
        self.draft.is_some() && self.held.is_none()
    }

    /// Shows `draft` in place of the chosen theme, or with `None` drops it.
    ///
    /// The first draft of a theme decides what a save does: a theme in the library is replaced, if
    /// its file is still the one the draft started from; any other goes in as a new theme.
    pub fn set_draft(&mut self, draft: Option<ThemeDef>) {
        let same = matches!((self.draft.as_deref(), &draft), (Some(old), Some(new)) if old.id == new.id);
        if !same {
            self.replaces = draft.as_ref().and_then(|draft| self.stamp(&draft.id).map(|stamp| (draft.id.clone(), stamp)));
        }
        self.draft = draft.map(Arc::new);
        self.held = None;
        self.notice = None;
        self.draft_revision += 1;
    }

    /// True from [`Self::save`] until its answer arrives, and for Use in all apps until the suite
    /// has answered the theme choice too.
    pub fn is_saving(&self) -> bool {
        self.saving.is_some() || self.selecting.is_some()
    }

    /// The last save's outcome: where the theme went, or why it was not saved.
    pub fn notice(&self) -> Option<&Result<Saved, String>> {
        self.notice.as_ref()
    }

    /// A finished save, once: the settings then show the theme where `scope` says.
    pub fn take_saved(&mut self) -> Option<Saved> {
        self.unapplied.take()
    }

    /// The watch, to change the suite in tests.
    #[cfg(test)]
    pub(crate) fn watch(&self) -> &craft_theme_store::SuiteWatch {
        self.client.watch()
    }
}

#[path = "theme_suite_library.rs"]
pub mod library;

#[cfg(test)]
#[path = "theme_suite_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "theme_suite_part_tests.rs"]
mod part_tests;
