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
//!
//! Invariant: the suite folder is only read here, never written.

use std::sync::{Arc, LazyLock};

use craft_theme::{
    AppDefaults, AppId, AppOverrides, ComponentSet, Contrast, Mode, ModeChoice, Size, SuiteChoice, SystemAppearance, TextSize, ThemeDef, ThemeId,
    ThemePair, format, resolve_selection,
};
use craft_theme_store::SuiteWatch;
use serde::{Deserialize, Serialize};

use crate::theme::{Palette, Tokens};

/// The launcher's id in theme files' `apps` blocks.
pub const APP_ID: &str = "artcraft-launcher";

const ARTCRAFT_FILE: &[u8] = include_bytes!("../themes/artcraft-launcher.artcraft.json");
const LEGACY_FILE: &[u8] = include_bytes!("../themes/artcraft-launcher.legacy.json");
const CLASSIC_FILE: &[u8] = include_bytes!("../themes/artcraft-launcher.classic.json");

/// Where the launcher takes its theme from. Settings > Appearance > Theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeSource {
    /// The launcher's own ArtCraft theme, whatever the suite shows.
    ArtCraft,
    /// The launcher's colours before the design system ([`crate::theme_legacy`]).
    Legacy,
    /// Original lettering and update emphasis on the current layout.
    Classic,
    /// The suite theme chosen in ThemeCraft or any Craft app. Default, including for a source a
    /// newer launcher saved, so an unknown one does not cost the other settings.
    #[default]
    #[serde(other)]
    Suite,
}

impl ThemeSource {
    pub const ALL: [Self; 4] = [Self::Suite, Self::ArtCraft, Self::Legacy, Self::Classic];

    fn pinned(self) -> Option<Palette> {
        match self {
            Self::Suite => None,
            Self::ArtCraft => Some(Palette::ArtCraft),
            Self::Legacy => Some(Palette::Legacy),
            Self::Classic => Some(Palette::Classic),
        }
    }

    pub fn label(self) -> &'static str {
        self.pinned().map_or_else(|| crate::i18n::t("Match suite"), Palette::label)
    }
}

fn parse(file: &[u8]) -> Option<ThemeDef> {
    format::parse(file).map(|parsed| parsed.theme).map_err(|error| log::error!("a built-in launcher theme does not parse: {error}")).ok()
}

static OWN: LazyLock<[Option<ThemeDef>; 3]> = LazyLock::new(|| [parse(ARTCRAFT_FILE), parse(LEGACY_FILE), parse(CLASSIC_FILE)]);

/// The launcher's own theme drawn in `palette`'s colours, as ThemeCraft reads it.
pub fn own_theme(palette: Palette) -> Option<&'static ThemeDef> {
    let [artcraft, legacy, classic] = &*OWN;
    match palette {
        Palette::ArtCraft => artcraft.as_ref(),
        Palette::Legacy => legacy.as_ref(),
        Palette::Classic => classic.as_ref(),
    }
}

/// The theme file of `palette`, byte for byte, to import into ThemeCraft.
pub fn own_theme_file(palette: Palette) -> &'static [u8] {
    match palette {
        Palette::ArtCraft => ARTCRAFT_FILE,
        Palette::Legacy => LEGACY_FILE,
        Palette::Classic => CLASSIC_FILE,
    }
}

fn own_id(palette: Palette) -> ThemeId {
    own_theme(palette).map_or_else(ThemeId::suite_default, |theme| theme.id.clone())
}

/// The launcher's own palettes and the suite default.
fn own_palette(id: &ThemeId) -> Option<Palette> {
    if *id == ThemeId::suite_default() {
        return Some(Palette::ArtCraft);
    }
    Palette::ALL.into_iter().find(|p| own_theme(*p).is_some_and(|theme| theme.id == *id))
}

fn app_id() -> Option<AppId> {
    AppId::parse(APP_ID).ok()
}

/// The suite default `craft.artcraft` with the launcher's ArtCraft colours as its launcher block, so
/// the suite default draws the launcher as it always has.
// shortcut: the block is added here, not in craft-libs' artcraft.json; drop this once that file
// carries `apps.artcraft-launcher` (proposed with the type and button keys).
fn with_launcher_block(mut theme: ThemeDef) -> ThemeDef {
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
    /// The built-in palette shared by both modes. Mixed and custom themes use ArtCraft.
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub source: ThemeSource,
    pub compact: bool,
    pub text_percent: u16,
}

impl Wanted {
    pub fn of(settings: &crate::settings::Settings) -> Self {
        Self { source: settings.theme_source, compact: settings.compact_density, text_percent: settings.text_scale_pct.unwrap_or(100) }
    }
}

/// Resolves `wanted` against the suite's choice. `suite` finds the suite's themes. Pure.
pub fn resolve(wanted: Wanted, chosen: &SuiteChoice, suite: &dyn Fn(&ThemeId) -> Option<ThemeDef>) -> Look {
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
    if let Some(palette) = wanted.source.pinned() {
        selection.theme = ThemePair::same(own_id(palette));
    }
    let app = app_id();
    let mut lookup = |id: &ThemeId| find(id, suite);
    let shown = [Mode::Light, Mode::Dark].map(|mode| {
        selection.mode = if mode == Mode::Dark { ModeChoice::Dark } else { ModeChoice::Light };
        resolve_selection(&selection, SystemAppearance::default(), mode, &defaults, app.as_ref(), &mut lookup)
    });
    let skin = match shown.each_ref().map(|s| own_palette(&s.theme)) {
        [Some(light), Some(dark)] if light == dark => light,
        _ => Palette::ArtCraft,
    };
    let [light, dark] = shown.each_ref().map(|s| {
        // A single-variant theme shows its own variant in the other mode too.
        let is_dark = s.resolved.variant_used == Mode::Dark;
        // The launcher's own themes keep their tuned colours where the suite has no token; high
        // contrast moves pinned colours, so it derives them all.
        let tuned = own_palette(&s.theme).filter(|_| s.appearance.contrast == Contrast::Standard).map(|p| Tokens::of(p, is_dark));
        crate::theme_map::tokens(&s.resolved.tokens.color, is_dark, tuned.as_ref(), skin)
    });
    // The suite has one contrast for both modes.
    let [contrast, _] = shown.each_ref().map(|s| s.appearance.contrast);
    let themes = shown.map(|s| lookup(&s.theme).map(Arc::new));
    Look { dark, light, palette: skin, themes, contrast }
}

/// The suite theme as the launcher follows it: the suite folder's watch and the look last
/// resolved from it.
pub struct SuiteTheme {
    watch: SuiteWatch,
    resolved: Option<(Wanted, u64)>,
    look: Look,
    /// Goes up by one each time [`Self::look`] changes.
    revision: u64,
}

impl SuiteTheme {
    /// An in-memory suite, as tests, mocks and the web build use: nothing chosen, so the launcher's
    /// own theme shows until [`Self::open`].
    pub fn memory(wanted: Wanted) -> Self {
        let watch = SuiteWatch::memory();
        let look = resolve(wanted, &SuiteChoice::default(), &|id| craft_theme::builtins().iter().find(|t| t.id == *id).cloned());
        Self { watch, resolved: None, look, revision: 0 }
    }

    /// Follows the suite folder this machine shares with the other Craft apps
    /// (`%LOCALAPPDATA%\ArtCraft\themes` on Windows, or `CRAFT_SUITE_DIR`). `wake` asks for a frame
    /// when another app changes the selection.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        use craft_theme_store::{StoreOptions, SuiteDir};
        let options = StoreOptions::new(concat!("artcraft-launcher ", env!("CARGO_PKG_VERSION")));
        self.watch = SuiteWatch::open(&SuiteDir::resolve(false), options, wake);
        self.resolved = None;
    }

    /// Resolves again when the suite or `wanted` changed since the last call. Returns whether
    /// [`Self::look`] changed.
    pub fn refresh(&mut self, wanted: Wanted) -> bool {
        let generation = self.watch.generation();
        if self.resolved == Some((wanted, generation)) {
            return false;
        }
        self.resolved = Some((wanted, generation));
        let snapshot = self.watch.snapshot();
        let look = resolve(wanted, &snapshot.accepted.suite, &|id| snapshot.theme(id));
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

    pub fn look(&self) -> &Look {
        &self.look
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The watch, to change the suite in tests.
    #[cfg(test)]
    pub(crate) fn watch(&self) -> &SuiteWatch {
        &self.watch
    }
}

#[cfg(test)]
#[path = "theme_suite_tests.rs"]
pub(crate) mod tests;
