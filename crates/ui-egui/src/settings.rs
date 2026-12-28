//! The user's choices, saved between runs by the shell.

use std::collections::BTreeMap;

use artcraft_launcher_core::PackageKind;
use serde::{Deserialize, Serialize};

use crate::i18n::t;
use crate::theme::ThemeChoice;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    #[default]
    Grid,
    Table,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconSize {
    Small,
    #[default]
    Medium,
    Large,
}

/// The catalog View button's single-click cycle (#1803, P1-1): Small, Medium, Large, Table, then
/// Small again. The table keeps the icon size it was given; the next click starts again at Small.
pub fn next_view(view: ViewMode, size: IconSize) -> (ViewMode, IconSize) {
    match (view, size) {
        (ViewMode::Table, _) => (ViewMode::Grid, IconSize::Small),
        (ViewMode::Grid, IconSize::Small) => (ViewMode::Grid, IconSize::Medium),
        (ViewMode::Grid, IconSize::Medium) => (ViewMode::Grid, IconSize::Large),
        (ViewMode::Grid, IconSize::Large) => (ViewMode::Table, IconSize::Large),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Filter {
    #[default]
    All,
    // These three no longer appear in the toolbar but must remain deserializable from old settings.
    Installed,
    Updates,
    NotInstalled,
    /// Apps the user chose to hide from the other lists.
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortKey {
    /// Suite order: classic apps, then new. Settings saved with the removed "Inspired by" sort load as this.
    #[default]
    #[serde(alias = "InspiredBy")]
    Suite,
    Name,
    Description,
    Publisher,
    Status,
    /// Installed version.
    Installed,
    /// Latest released version.
    Latest,
    /// Release date.
    Released,
    /// How often the app has been opened from here, most first.
    Frequent,
    /// Installed apps first (ascending) or the ones not installed first (descending), then by name.
    Installation,
    /// The user's own order, made by dragging cards: `Settings::card_order`. It has no direction.
    Custom,
}

impl SortKey {
    /// The direction a first click sorts in: newest and highest first for dates and versions,
    /// A to Z for text.
    pub fn starts_descending(self) -> bool {
        matches!(self, Self::Installed | Self::Latest | Self::Released | Self::Frequent)
    }
}

/// How often to look for updates in the background.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckEvery {
    Hour,
    FourHours,
    Day,
    Never,
}

impl CheckEvery {
    /// The choices offered. `FourHours` and `Day` are kept so saved settings still load; they now
    /// mean "automatically" too.
    pub const ALL: [Self; 2] = [Self::Hour, Self::Never];

    pub fn label(self) -> String {
        match self {
            Self::Hour | Self::FourHours | Self::Day => t("Automatically").to_string(),
            Self::Never => t("Only when I ask").to_string(),
        }
    }

    /// How often to look. Checks ask ArtCraft's release feed (one cheap request; GitHub only as a
    /// fallback), so automatic checks run every twelve minutes to reduce GitHub API traffic.
    pub fn seconds(self) -> Option<i64> {
        match self {
            Self::Hour | Self::FourHours | Self::Day => Some(12 * 60),
            Self::Never => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub install_locations: artcraft_launcher_core::protocol::InstallLocations,
    pub view: ViewMode,
    pub icon_size: IconSize,
    pub compact_density: bool,
    /// The gaps between buttons, cells and blocks, in percent of the density's own
    /// (`density::SPACING`). The launcher's own, kept with the theme (`theme_layout`): suite
    /// themes carry no spacing yet.
    pub spacing_pct: u16,
    /// How the parts of an Apps card are arranged (`card_style::CardLook`).
    pub card_look: crate::card_style::CardLook,
    /// The shape of the cards of the Apps and Nightly grids (`card_style::SHAPE`): 0 their own
    /// shape, 50 square, 100 their own shape turned on its side.
    pub card_shape_pct: u16,
    /// The gap between those cards, in percent of the grid's own gap (`card_style::GAP`). At 0
    /// the cards share their edges.
    pub card_gap_pct: u16,
    /// A card under the pointer takes its app's colour.
    pub card_colour_hover: bool,
    /// Cards show only the icon, the name and the buttons (`CardStyle::minimal`).
    pub card_minimal: bool,
    /// How the buttons that install an update are drawn (`update_look`).
    pub update_look: crate::update_look::UpdateLook,
    /// The light mode's own, where it has one (`ThemeLayout::update_light`).
    pub update_light: Option<crate::update_look::UpdateLook>,
    /// How the ArtCraft logo is drawn in the header.
    pub logo: crate::brand::LogoStyle,
    pub text_scale_pct: Option<u16>,
    /// Also show a custom app icon on the person's own desktop and menu shortcuts to the app.
    /// Off until asked for: it rewrites files outside the launcher's profile.
    pub update_app_shortcuts: bool,
    pub filter: Filter,
    pub sort: SortKey,
    pub sort_descending: bool,
    pub theme: ThemeChoice,
    /// A Use in all apps choice sent to the suite and not answered yet: the theme's id. Kept so a
    /// launcher that quits before the answer follows the suite at its next start, if the suite
    /// took the choice.
    pub suite_handoff: Option<String>,
    /// Where the colours come from: the suite theme (ThemeCraft), or one of the launcher's own.
    pub theme_source: crate::theme_suite::ThemeSource,
    /// The library theme the launcher shows on its own (`ThemeSource::Mine`): one saved from the
    /// Theme page's editor with Use in launcher. Its id in the suite library.
    pub own_theme: Option<String>,
    /// The card layout and logo of each theme that does not have its theme's built-in ones, by
    /// theme (`theme_layout`). The settings above hold those of the theme that is showing.
    pub theme_layouts: BTreeMap<String, crate::theme_layout::ThemeLayout>,
    /// The theme the card layout and logo above belong to. `None` in settings saved before
    /// themes carried them.
    pub layout_theme: Option<String>,
    /// Compact cards is kept by theme (`theme_layout`). False in settings saved while it was one
    /// switch for every theme, until the first sync has given it to each theme.
    pub card_minimal_by_theme: bool,
    /// Spacing is kept by theme (`theme_layout`). False in settings saved while it was one
    /// choice for every theme, until the first sync has given it to each theme.
    pub spacing_by_theme: bool,
    /// Card style is kept by theme (`theme_layout`). False in settings saved before it existed,
    /// until the first sync has given the built-in themes their own.
    pub card_look_by_theme: bool,
    /// The look of the Update buttons is kept by theme (`theme_layout`). False in settings saved
    /// while only the built-in Classic theme had solid ones, until the first sync.
    pub update_look_by_theme: bool,
    /// The library themes this launcher added from a theme file (Themes > Installed), by id. The
    /// suite library does not record where a theme came from, so one added in another Craft app
    /// is not here.
    pub installed_themes: std::collections::BTreeSet<String>,
    /// Compact cards was on, as one switch for every theme, when it became each theme's own. A
    /// theme of the person's own with no layout saved here (made in ThemeCraft) starts with it on.
    // shortcut: kept for good, since the settings cannot list the library to give each theme an
    // entry. Drop it once theme files carry the card keys (`theme_layout`'s own shortcut).
    pub card_minimal_before_themes: bool,
    /// The Spacing chosen, as one choice for every theme, when it became each theme's own. A
    /// theme of the person's own with no layout saved here (made in ThemeCraft) starts with it.
    pub spacing_before_themes: Option<u16>,
    /// Interface language: `auto` (follow the system) or a language code from the registry
    /// (`en`, `ru`, `zh-CN`, `de`, `fr`, `pt-BR`, `pl`).
    pub language: String,
    /// Closing the window keeps the launcher in the tray (menu bar) instead of quitting.
    pub close_to_tray: bool,
    /// macOS: showing the window brings it to the current desktop (Space) instead of switching to
    /// the desktop it was on.
    pub show_on_current_desktop: bool,
    /// macOS: hide the Dock icon while the launcher is running without a visible window.
    pub hide_from_dock_when_hidden: bool,
    pub check_every: CheckEvery,
    /// Automatically download and install updates when found.
    #[serde(default)]
    pub auto_update: bool,
    /// Windows: update all apps together behind one permission prompt; off, each app's update
    /// asks on its own. Linux always batches (see `updates_batched`) and ignores this.
    #[serde(default)]
    pub batch_updates: bool,
    /// Show a system notification when an installed app has an update.
    pub notify: bool,
    pub prereleases: bool,
    /// Explicit one-time consent for independent nightly copies. Disabling never removes data.
    pub nightly_enabled: bool,
    /// Version track per app. Missing entries follow stable releases.
    pub versions: BTreeMap<String, artcraft_launcher_core::protocol::VersionTrack>,
    pub launcher_version: artcraft_launcher_core::protocol::VersionTrack,
    /// Downloads that may run at once (1 to 4; 0 for no limit).
    pub simultaneous_downloads: u8,
    /// Linux: the package format to prefer for new installs (empty: the system's own).
    pub preferred_kinds: Vec<PackageKind>,
    /// Whether the format was chosen explicitly, rather than inferred from the launcher's host.
    /// Older settings did not record this distinction.
    #[serde(default)]
    pub preferred_kinds_explicit: Option<bool>,
    /// Announcements and alerts from the release feed the user dismissed (by notice id).
    pub dismissed_notices: std::collections::BTreeSet<String>,
    /// Announcements the user has seen in the bell (by notice id); the rest count as unread.
    pub read_notices: std::collections::BTreeSet<String>,
    /// Updates already announced, so each version is announced once: app id → version.
    pub notified: BTreeMap<String, String>,
    /// Unix seconds of the last finished check.
    pub last_check: Option<i64>,
    /// Hide community apps from the catalog without changing their installation or update settings.
    pub hide_community_apps: bool,
    /// The Extensions page's featured stage is put away (Hide in its heading row).
    pub hide_featured_extensions: bool,
    /// Catalog ids of apps hidden from the main lists (`photocraft`, …).
    pub hidden: std::collections::BTreeSet<String>,
    /// Catalog ids of installed apps whose updates the user chose to ignore. Stable copies only:
    /// Developer Builds don't read it.
    pub ignored_updates: std::collections::BTreeSet<String>,
    /// The one-time notice that closing the window keeps the launcher in the tray has been shown.
    pub tray_hint_shown: bool,
    /// How many times each app was opened from the launcher (catalog id → count), for "Frequently used".
    pub launches: BTreeMap<String, u32>,
    /// Catalog ids pinned to the top of the grid/table, in the order the user chose.
    pub pinned: Vec<String>,
    /// Catalog ids in the order the user dragged the cards into, for [`SortKey::Custom`]. The Apps
    /// and Nightly pages share it. An id not listed goes after the listed ones.
    pub card_order: Vec<String>,
    /// The card order may change: drag marks show, and cards and pinned apps move. Off unless
    /// the user unlocks it, so nothing moves by accident (Jeremy, 05/12: locked is the default).
    pub card_order_unlocked: bool,
    /// The Apps page lists the apps not installed in a section of their own at the bottom, as
    /// pinned apps have theirs at the top (Settings > Appearance). Off: one list, installed or not.
    pub group_not_installed: bool,
    /// Extra command-line flags each app is opened with (catalog id → the text as typed, split
    /// by [`args::split`](artcraft_launcher_core::args::split) at launch).
    pub launch_flags: BTreeMap<String, String>,
    /// The Fonts page's sample text and size.
    pub fonts: FontSettings,
}

/// What the Fonts page keeps between runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontSettings {
    pub favourites: std::collections::BTreeSet<String>,
    /// The sample text; empty for the preset.
    pub sample: String,
    /// `sentence`, `alphabet` or `numerals`.
    pub preset: String,
    pub size: u16,
    /// The note that font downloads are off was closed.
    pub hide_download_note: bool,
}

impl Default for FontSettings {
    fn default() -> Self {
        FontSettings { favourites: Default::default(), sample: String::new(), preset: "sentence".into(), size: 28, hide_download_note: false }
    }
}

impl Settings {
    /// Machine-readable code for "follow the system language".
    pub const LANGUAGE_AUTO: &str = "auto";

    pub(crate) fn preferred_kinds_is_explicit(&self, inferred: &[PackageKind]) -> bool {
        self.preferred_kinds_explicit.unwrap_or(self.preferred_kinds != inferred)
    }

    /// Nightly has its own Flatpak-first automatic policy, independently of the stable host default.
    pub(crate) fn nightly_preferred_kinds(&self) -> Vec<PackageKind> {
        if self.preferred_kinds_is_explicit(&default_preferred_kinds()) { self.preferred_kinds.clone() } else { Vec::new() }
    }

    /// Forgets read and dismissed notice ids the feed no longer sends, so neither set grows
    /// forever. A feed with no notices at all forgets nothing: an empty answer (a glitch, or
    /// nothing to say today) must not bring every old notice back as unread.
    pub fn forget_notices_not_in(&mut self, current: &std::collections::BTreeSet<&str>) {
        if current.is_empty() {
            return;
        }
        self.read_notices.retain(|id| current.contains(id.as_str()));
        self.dismissed_notices.retain(|id| current.contains(id.as_str()));
    }

    /// Whether "Update all" and auto-update install together behind one permission prompt.
    /// Always on Linux, where the batch is one `pkexec` call; elsewhere the opt-in setting,
    /// since Windows' shared UAC session still owes its behavioural-antivirus check (#1235).
    pub fn updates_batched(&self) -> bool {
        cfg!(target_os = "linux") || self.batch_updates
    }

    /// Reconcile removed controls and ordinary tracks now owned by a separate channel.
    /// This changes no consent, installed copies, profiles, data, or legacy app/Launcher choices.
    pub fn migrate(&mut self) {
        if !matches!(self.filter, Filter::All | Filter::Hidden) {
            self.filter = Filter::All;
        }
        self.versions.retain(|id, track| {
            artcraft_launcher_core::CraftApp::by_id(id).is_none_or(|app| artcraft_launcher_core::release::ordinary_track_allowed(app, track))
        });
        if !artcraft_launcher_core::release::ordinary_track_allowed(&artcraft_launcher_core::catalog::LAUNCHER, &self.launcher_version) {
            self.launcher_version = artcraft_launcher_core::protocol::VersionTrack::Stable;
        }
    }

    /// The card order is locked: no drag marks, and cards and pinned apps do not move.
    pub fn order_locked(&self) -> bool {
        !self.card_order_unlocked
    }

    /// Whether `id` is in the pinned list.
    pub fn is_pinned(&self, id: &str) -> bool {
        self.pinned.iter().any(|p| p == id)
    }

    /// Pin `id` at the end of the pinned list (no-op if already pinned).
    pub fn pin_app(&mut self, id: &str) {
        if id.is_empty() || self.is_pinned(id) {
            return;
        }
        self.pinned.push(id.to_string());
    }

    /// Remove `id` from the pinned list.
    pub fn unpin_app(&mut self, id: &str) {
        self.pinned.retain(|p| p != id);
    }

    /// Whether updates are ignored for `id`.
    pub fn updates_ignored(&self, id: &str) -> bool {
        self.ignored_updates.contains(id)
    }

    /// Ignore updates for `id`, or follow them again.
    pub fn toggle_ignore_updates(&mut self, id: &str) {
        if id.is_empty() {
            return;
        }
        if !self.ignored_updates.remove(id) {
            self.ignored_updates.insert(id.to_string());
        }
    }

    /// The index of the next pinned id above (`delta = -1`) or below (`delta = 1`) `id` that passes
    /// `available`. Skips stale catalog ids left in `pinned` so Move up/down still change the
    /// visible order.
    pub fn pinned_neighbor(&self, id: &str, delta: isize, available: impl Fn(&str) -> bool) -> Option<usize> {
        let mut j = self.pinned.iter().position(|p| p == id)?;
        loop {
            j = j.checked_add_signed(delta)?;
            if available(self.pinned.get(j)?) {
                return Some(j);
            }
        }
    }

    /// Move `from_id` to insertion slot `to_index` (`0..=len`, before remove). Used by drag-and-drop.
    pub fn reorder_pinned_to(&mut self, from_id: &str, mut to_index: usize) {
        let Some(from) = self.pinned.iter().position(|p| p == from_id) else {
            return;
        };
        to_index = to_index.min(self.pinned.len());
        // Already in this slot (including the no-op "insert immediately after self").
        if to_index == from || to_index == from + 1 {
            return;
        }
        let item = self.pinned.remove(from);
        if from < to_index {
            to_index -= 1;
        }
        self.pinned.insert(to_index, item);
    }

    /// Display name for a language `code`: a language's name in itself, from the registry
    /// ([`LANGUAGES`](crate::i18n::LANGUAGES)). A language needing a CJK font is named in English,
    /// with its own name added only while `installed` — the CJK face in the current font stack — is
    /// that language (no other face draws it); "Automatic" for `auto` and unknown codes, like
    /// [`Lang::from_pref`](crate::i18n::Lang::from_pref).
    pub fn language_label(code: &str, installed: Option<crate::i18n::Lang>) -> String {
        match crate::i18n::Lang::from_code(code) {
            Some(lang) if lang.needs_cjk_font() && installed == Some(lang) => {
                format!("{} ({})", lang.english_name(), lang.name())
            }
            Some(lang) if lang.needs_cjk_font() => lang.english_name().to_string(),
            Some(lang) => lang.name().to_string(),
            None => t("Automatic").to_string(),
        }
    }
}

/// Whether this process is running inside a Flatpak container sandbox.
///
/// Checks only `/.flatpak-info`, never `$FLATPAK_ID`, because Flatpak IDEs/terminals leak
/// `$FLATPAK_ID` into host child processes.
pub fn is_flatpak_sandbox() -> bool {
    #[cfg(target_os = "linux")]
    {
        static FLATPAK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *FLATPAK.get_or_init(|| std::path::Path::new("/.flatpak-info").exists())
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// Whether this process was launched from an AppImage.
pub fn is_appimage() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("APPIMAGE").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// Default package kinds preferred on Linux based on how the launcher itself was installed.
pub fn default_preferred_kinds() -> Vec<PackageKind> {
    if is_flatpak_sandbox() {
        vec![PackageKind::Flatpak]
    } else if is_appimage() {
        vec![PackageKind::AppImage]
    } else {
        Vec::new()
    }
}

impl Default for Settings {
    /// The settings a new install starts with.
    fn default() -> Self {
        Self {
            install_locations: Default::default(),
            view: ViewMode::Grid,
            icon_size: IconSize::Medium,
            compact_density: false,
            spacing_pct: 100,
            card_shape_pct: 0,
            card_gap_pct: 100,
            card_colour_hover: false,
            card_minimal: false,
            card_look: crate::card_style::CardLook::Modern,
            update_look: crate::update_look::UpdateLook::Outlined,
            update_light: None,
            logo: crate::brand::LogoStyle::AccentA,
            text_scale_pct: None,
            update_app_shortcuts: false,
            filter: Filter::All,
            sort: SortKey::Suite,
            sort_descending: false,
            theme: ThemeChoice::System,
            suite_handoff: None,
            theme_source: crate::theme_suite::ThemeSource::Suite,
            own_theme: None,
            theme_layouts: BTreeMap::new(),
            layout_theme: None,
            card_minimal_by_theme: false,
            spacing_by_theme: false,
            card_look_by_theme: false,
            update_look_by_theme: false,
            installed_themes: std::collections::BTreeSet::new(),
            card_minimal_before_themes: false,
            spacing_before_themes: None,
            language: "auto".to_string(),
            close_to_tray: false,
            show_on_current_desktop: true,
            hide_from_dock_when_hidden: false,
            check_every: CheckEvery::Hour,
            auto_update: false,
            batch_updates: false,
            notify: true,
            prereleases: false,
            nightly_enabled: false,
            versions: BTreeMap::new(),
            launcher_version: Default::default(),
            simultaneous_downloads: 1,
            preferred_kinds: default_preferred_kinds(),
            preferred_kinds_explicit: Some(false),
            dismissed_notices: std::collections::BTreeSet::new(),
            read_notices: std::collections::BTreeSet::new(),
            notified: BTreeMap::new(),
            last_check: None,
            hide_community_apps: false,
            hide_featured_extensions: false,
            hidden: std::collections::BTreeSet::new(),
            ignored_updates: std::collections::BTreeSet::new(),
            tray_hint_shown: false,
            launches: BTreeMap::new(),
            pinned: Vec::new(),
            card_order: Vec::new(),
            card_order_unlocked: false,
            group_not_installed: false,
            launch_flags: BTreeMap::new(),
            fonts: FontSettings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_inferred_and_explicit_linux_preferences_are_distinguished() {
        let mut s = Settings { preferred_kinds: vec![PackageKind::AppImage], preferred_kinds_explicit: None, ..Default::default() };
        assert!(!s.preferred_kinds_is_explicit(&[PackageKind::AppImage]));
        assert!(s.preferred_kinds_is_explicit(&[PackageKind::Flatpak]));
        s.preferred_kinds_explicit = Some(true);
        assert!(s.preferred_kinds_is_explicit(&[PackageKind::AppImage]));
        let loaded: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(loaded.nightly_preferred_kinds(), vec![PackageKind::AppImage]);
    }

    #[test]
    fn notices_the_feed_dropped_are_forgotten_but_an_empty_feed_forgets_nothing() {
        let ids = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<std::collections::BTreeSet<_>>();
        let mut s = Settings { read_notices: ids(&["a", "old"]), dismissed_notices: ids(&["b", "gone"]), ..Settings::default() };
        s.forget_notices_not_in(&std::collections::BTreeSet::new());
        assert_eq!(s.read_notices.len(), 2);
        assert_eq!(s.dismissed_notices.len(), 2);
        s.forget_notices_not_in(&["a", "b", "new"].into_iter().collect());
        assert_eq!(s.read_notices, ids(&["a"]));
        assert_eq!(s.dismissed_notices, ids(&["b"]));
    }

    #[test]
    fn linux_batches_updates_even_with_the_setting_off() {
        let s = Settings { batch_updates: false, ..Settings::default() };
        assert_eq!(s.updates_batched(), cfg!(target_os = "linux"));
        assert!(Settings { batch_updates: true, ..Settings::default() }.updates_batched());
    }

    #[test]
    fn pin_appends_once_and_unpin_removes() {
        let mut s = Settings::default();
        s.pin_app("photocraft");
        s.pin_app("photocraft");
        s.pin_app("filmcraft");
        assert_eq!(s.pinned, vec!["photocraft", "filmcraft"]);
        s.unpin_app("photocraft");
        assert_eq!(s.pinned, vec!["filmcraft"]);
        s.unpin_app("missing");
        assert_eq!(s.pinned, vec!["filmcraft"]);
    }

    #[test]
    fn reorder_pinned_to_uses_insertion_slot() {
        let mut s = Settings { pinned: vec!["a".into(), "b".into(), "c".into()], ..Settings::default() };
        // Insert c before a (slot 0).
        s.reorder_pinned_to("c", 0);
        assert_eq!(s.pinned, vec!["c", "a", "b"]);
        // Insert c after b (slot 3).
        s.reorder_pinned_to("c", 3);
        assert_eq!(s.pinned, vec!["a", "b", "c"]);
        // Insert a before c (slot 2) → [b, a, c].
        s.reorder_pinned_to("a", 2);
        assert_eq!(s.pinned, vec!["b", "a", "c"]);
        // Insert a after itself (slot 2) is a no-op, and so is an unknown id; a slot past the end
        // means the end.
        s.reorder_pinned_to("a", 2);
        s.reorder_pinned_to("missing", 0);
        assert_eq!(s.pinned, vec!["b", "a", "c"]);
        s.reorder_pinned_to("b", 99);
        assert_eq!(s.pinned, vec!["a", "c", "b"]);
    }

    #[test]
    fn old_settings_json_loads_with_empty_pinned() {
        let s: Settings = serde_json::from_str(r#"{"view":"Grid"}"#).expect("legacy settings");
        assert!(s.pinned.is_empty());
        assert!(s.ignored_updates.is_empty());
    }

    #[test]
    fn toggle_ignore_updates_adds_removes_and_ignores_empty_id() {
        let mut s = Settings::default();
        s.toggle_ignore_updates("");
        assert!(s.ignored_updates.is_empty());
        s.toggle_ignore_updates("photocraft");
        assert!(s.updates_ignored("photocraft"));
        let roundtrip: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(roundtrip.updates_ignored("photocraft"));
        s.toggle_ignore_updates("photocraft");
        assert!(!s.updates_ignored("photocraft"));
    }

    #[test]
    fn pinned_neighbor_steps_within_bounds() {
        let s = Settings { pinned: vec!["a".into(), "b".into(), "c".into()], ..Settings::default() };
        let any = |_: &str| true;
        assert_eq!(s.pinned_neighbor("b", -1, any), Some(0));
        assert_eq!(s.pinned_neighbor("b", 1, any), Some(2));
        assert_eq!(s.pinned_neighbor("a", -1, any), None);
        assert_eq!(s.pinned_neighbor("c", 1, any), None);
        assert_eq!(s.pinned_neighbor("missing", 1, any), None);
    }

    #[test]
    fn pinned_neighbor_skips_unavailable_ids() {
        let s = Settings { pinned: vec!["a".into(), "gone".into(), "b".into()], ..Settings::default() };
        let live = |id: &str| id != "gone";
        assert_eq!(s.pinned_neighbor("a", 1, live), Some(2));
        assert_eq!(s.pinned_neighbor("b", -1, live), Some(0));
    }
    #[test]
    fn shared_selection_saved_tracks_migrate_only_separate_channel_apps() {
        use artcraft_launcher_core::protocol::VersionTrack;
        for photo in [VersionTrack::Nightly, VersionTrack::Pinned("v1.0.0-dev.nightly.1".into())] {
            for legacy in [VersionTrack::Nightly, VersionTrack::Pinned("v1.0.0-dev.nightly.1".into())] {
                let mut original = Settings { nightly_enabled: false, prereleases: true, launcher_version: legacy.clone(), ..Default::default() };
                original.versions.insert("photocraft".into(), photo.clone());
                original.versions.insert("solidcraft".into(), legacy.clone());
                original.versions.insert("filmcraft".into(), legacy.clone());
                original.versions.insert("pdfcraft".into(), VersionTrack::Pinned("v0.7.0".into()));
                original.launch_flags.insert("photocraft".into(), "--user-owned-flags".into());
                let saved = serde_json::to_vec(&original).unwrap();
                let mut loaded: Settings = serde_json::from_slice(&saved).unwrap();
                loaded.migrate();
                let mut expected = original.clone();
                // Every app with its own Nightly channel migrates now, not just PhotoCraft.
                expected.versions.remove("photocraft");
                expected.versions.remove("filmcraft");
                assert_eq!(
                    loaded, expected,
                    "invalid ordinary Nightly tracks of roster apps migrate; consent, Launcher, community apps, stable pins and unrelated settings survive"
                );
                let once = loaded.clone();
                loaded.migrate();
                assert_eq!(loaded, once);
            }
        }
    }
}
