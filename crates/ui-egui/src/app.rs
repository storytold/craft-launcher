//! [`LauncherUi`]: state, event handling and the page layout.

use std::time::Duration;

use artcraft_launcher_core::protocol::{
    Backend, BackendOptions, CANCELLED, Capabilities, Command, Event, FeatureFlags, INSTALL_CANCELLED, JobPhase, LatestRelease, McpAgents, PAUSED,
    Source, WayBack, is_paused,
};
use artcraft_launcher_core::release::Release;
use artcraft_launcher_core::status::AppStatus;
use artcraft_launcher_core::{Arch, PackageKind, Platform};

use crate::i18n::set_current;
use crate::model::AppEntry;
use crate::motion;
use crate::settings::{Filter, Settings, SortKey, ViewMode};
use crate::theme::{self, Tokens};

/// Who draws the window's title bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TitleBar {
    /// Nothing to draw: the OS draws one, or there's no window (the web build).
    #[default]
    Native,
    /// The window has no OS title bar: the header is the title bar (drag it to move the window,
    /// double-click to maximize), with minimize, maximize and close at its right end, and the
    /// window's edges resize it.
    Custom,
    /// macOS: the header runs under a transparent title bar, with the traffic lights at its left.
    MacOs,
}

/// What only the shell can do. Every method has a do-nothing default (the web build).
pub trait Host {
    /// Who draws the title bar.
    fn title_bar(&self) -> TitleBar {
        TitleBar::Native
    }
    /// Shows a system notification.
    fn notify(&mut self, _title: &str, _body: &str) {}
    /// A tray (menu bar) icon exists, so closing the window can keep the launcher running.
    fn has_tray(&self) -> bool {
        false
    }
    /// The OS has desktops (macOS Spaces) the window can be shown on, so the "show on the current
    /// desktop" setting applies.
    fn has_desktops(&self) -> bool {
        false
    }
    /// `Some(enabled)` where starting at login is supported.
    fn login_item(&self) -> Option<bool> {
        None
    }
    fn set_login_item(&mut self, _on: bool) -> Result<(), String> {
        Err("not supported here".into())
    }
    /// The OS asks for fewer animations (Windows' "Animation effects" switched off, macOS'
    /// "Reduce motion"). Asked about once a second while the window draws, so it must be quick.
    fn reduce_motion(&self) -> bool {
        false
    }
    /// The active window uses a CPU graphics adapter; avoid display-rate animation.
    fn software_rendering(&self) -> bool {
        false
    }
    fn load_app_icon(&self, _app: &artcraft_launcher_core::CraftApp) -> Result<Option<egui::ColorImage>, String> {
        Ok(None)
    }
    fn change_app_icon(&mut self, _app: &artcraft_launcher_core::CraftApp) -> Result<Option<egui::ColorImage>, String> {
        Ok(None)
    }
    fn reset_app_icon(&mut self, _app: &artcraft_launcher_core::CraftApp) -> Result<(), String> {
        Ok(())
    }
    /// The person's own shortcuts to an app can show its custom icon here, so the "Update app
    /// shortcuts" switch applies.
    fn app_shortcuts_supported(&self) -> bool {
        false
    }
    /// Shows `app`'s custom icon on the person's own shortcuts to it (`on`), or puts those
    /// shortcuts back as they were. `location` is where the app is installed, if it is.
    fn sync_app_shortcut(
        &mut self,
        _app: &artcraft_launcher_core::CraftApp,
        _location: Option<&str>,
        _on: bool,
    ) -> Result<crate::ShortcutIcon, String> {
        Ok(crate::ShortcutIcon::NoneFound)
    }
    fn pick_folder(&mut self, _initial: Option<&str>) -> Option<String> {
        None
    }
    /// The folder a new install of this format goes inside when the person hasn't chosen one, so
    /// the install-folder field can show that folder instead of only saying "System default".
    /// `arch` is the package's architecture when the release names one. `None` when this host
    /// has no single answer (the web build; formats the system manages).
    fn default_install_folder(&mut self, _kind: PackageKind, _arch: Option<Arch>) -> Option<String> {
        None
    }
    /// The URL to open when Discord is clicked. Defaults to the web link.
    fn discord_url(&self) -> &'static str {
        artcraft_launcher_core::catalog::DISCORD_URL
    }
    /// Where the launcher runs from and keeps its files, for Settings › General. `None` where
    /// there is nothing to show (the web build). Asked while Settings draws, so it must be quick.
    fn runtime(&self) -> Option<crate::Runtime> {
        None
    }
    /// Shows one of the launcher's own folders in the file manager.
    fn open_runtime_folder(&mut self, _folder: crate::RuntimeFolder) -> Result<(), String> {
        Err("not supported here".into())
    }
    /// Asks where to save a copy of the settings file and writes it there, for Settings ›
    /// Advanced. `Ok(false)` when the person cancels.
    fn export_settings(&mut self) -> Result<bool, String> {
        Err("not supported here".into())
    }
    /// Whether the shell can read and write theme files the person picks, for Settings >
    /// Appearance > Themes (Add theme from file, Export). False on the web.
    fn theme_files_supported(&self) -> bool {
        false
    }
    /// Asks for a theme file and returns its bytes. `Ok(None)` when the person cancels. The suite's
    /// theme store checks the bytes; the shell only refuses a file too large to be a theme.
    fn open_theme_file(&mut self) -> Result<Option<Vec<u8>>, String> {
        Err("not supported here".into())
    }
    /// Asks where to save theme `name`'s file and writes `bytes` there. `Ok(false)` when the
    /// person cancels.
    fn save_theme_file(&mut self, _name: &str, _bytes: &[u8]) -> Result<bool, String> {
        Err("not supported here".into())
    }
    /// The saved AI connections, for Settings > AI connections. `None` where the shell cannot read
    /// them (the web build). Asked while Settings draws, so it must be quick.
    fn ai_connections(&mut self) -> Option<artcraft_launcher_core::ai_connections::AiConnections> {
        None
    }
    /// What Settings > Storage shows, for the installed `apps` and the folder
    /// new apps go in. `None` where the shell cannot measure (the web build).
    fn storage(&mut self, _apps: &[crate::StorageApp], _apps_folder: Option<&str>) -> Option<crate::Storage> {
        None
    }
    /// Removes the downloads the launcher is not using.
    fn clear_download_cache(&mut self) -> Result<(), String> {
        Err("not supported here".into())
    }
    /// Starts moving the downloads into a folder of the launcher's own inside `parent`, or back
    /// to the default folder for `None`. The result arrives in [`Self::storage`].
    fn move_download_cache(&mut self, _parent: Option<&str>) -> Result<(), String> {
        Err("not supported here".into())
    }
    /// Shows the downloads cache or the install folder (`apps_folder`) in the file manager.
    fn open_storage_folder(&mut self, _folder: crate::StorageFolder, _apps_folder: Option<&str>) -> Result<(), String> {
        Err("not supported here".into())
    }
    /// Quit the launcher for real (not just hide to the tray).
    fn quit(&mut self) {}
}

/// The launcher's pages, switched by the toggle at the start of the toolbar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    /// The Craft App Suite.
    #[default]
    Apps,
    /// Craft Font Manager (desktop only).
    Fonts,
    Extensions,
}

/// What a pass drew in the window's main area. Settings and the Pre-Release channel draw there
/// in place of the page, so a timing of the pass must not be named after the page under them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    /// No content: the pass that waits for a font, or a launcher that has not drawn yet.
    Nothing,
    Settings,
    Nightly,
    Page(Page),
}

impl std::fmt::Display for Drawn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Page(page) => write!(f, "{page:?}"),
            other => write!(f, "{other:?}"),
        }
    }
}

pub(crate) struct Toast {
    pub text: String,
    pub error: bool,
    pub until: f64,
}

/// One user action collected while a UI pass draws, sent once when the pass finishes.
///
/// egui 0.37 may run `App::ui` (and therefore `LauncherUi::ui`) several times for one visible
/// frame after `request_discard`. Keeping the side effect out of the widget handler and comparing
/// it with what this frame already sent makes the same click idempotent across those passes, while
/// a new click in the next frame is still delivered.
///
/// The payload is not a widget identity: two different controls in one pass may legitimately ask
/// for the same command (for example the update button on a card and the launcher-update banner).
/// The queue is drained in draw order and equal actions are counted, so a repeated pass can only
/// repeat the actions it already produced, never collapse two distinct intents into one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum UiAction {
    Command(Command),
    NightlyCommand(Command),
    NightlyConsent(bool),
    /// [`Command::Launch`] with the app's launch flags, plus one launch-count increment.
    Launch(String),
    /// Re-run the manual update check, clearing the auto-update back-off.
    CheckNow,
    /// A message a UI interaction asked to show.
    Toast {
        text: String,
        error: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Dialog {
    Notes(String),
    ConfirmUninstall(String),
    UnlockVersion {
        app: String,
        tag: String,
    },
    Install {
        app: String,
        folder: String,
    },
    Replace {
        app: String,
        path: String,
    },
    /// Going back to `chosen` can only put `fallback` back if it fails, or nothing (see
    /// [`Event::GoBackFallback`](artcraft_launcher_core::protocol::Event::GoBackFallback)).
    GoBackFallback {
        app: String,
        installed: String,
        chosen: String,
        fallback: WayBack,
    },
    Settings,
    LauncherUpdate(artcraft_launcher_core::Release),
    Versions(String),
    LaunchFlags {
        app: String,
        flags: String,
    },
    /// The stop button was clicked: ask before quitting the app.
    ConfirmQuit(String),
    /// `install` stopped because the app is running: offer to quit it and go on.
    AppRunning {
        app: String,
        install: Command,
    },
    /// The app was asked to quit and is still running: offer to end it anyway, then go on with
    /// `install`.
    NotResponding {
        app: String,
        install: Option<Command>,
    },
    /// Asks before installing the app in format `to` and removing the old copy.
    SwitchFormat {
        app: String,
        to: artcraft_launcher_core::PackageKind,
    },
}

impl Dialog {
    /// What sets this dialog apart from the others, for egui's memory: each one keeps its own
    /// size there, so a small prompt never opens at the height of the last dialog shown (#88).
    pub(crate) fn key(&self) -> (&'static str, &str) {
        match self {
            Dialog::Notes(id) => ("notes", id),
            Dialog::ConfirmUninstall(id) => ("uninstall", id),
            Dialog::UnlockVersion { app, .. } => ("unlock-version", app),
            Dialog::Install { app, .. } => ("install", app),
            Dialog::Replace { app, .. } => ("replace", app),
            Dialog::GoBackFallback { app, .. } => ("go-back-fallback", app),
            Dialog::Settings => ("settings", ""),
            Dialog::LauncherUpdate(r) => ("launcher-update", &r.tag),
            Dialog::Versions(id) => ("versions", id),
            Dialog::LaunchFlags { app, .. } => ("launch-flags", app),
            Dialog::ConfirmQuit(id) => ("quit", id),
            Dialog::AppRunning { app, .. } => ("app-running", app),
            Dialog::NotResponding { app, .. } => ("not-responding", app),
            Dialog::SwitchFormat { app, .. } => ("switch-format", app),
        }
    }
}

pub struct LauncherUi {
    pub(crate) backend: Box<dyn Backend>,
    pub settings: Settings,
    pub(crate) entries: Vec<std::sync::Arc<AppEntry>>,
    pub(crate) nightly: crate::nightly::NightlyState,
    /// AI agents: the gateway switch and the MCP clients.
    pub(crate) mcp_agents: McpAgents,
    /// Whether we've asked for MCP state since the settings dialog last opened (reset when it closes).
    pub(crate) mcp_requested: bool,
    /// The MCP client just added here, which only loads the entry when it starts: Settings offers
    /// to restart it until that is done or the entry is removed.
    pub(crate) mcp_restart_offer: Option<artcraft_launcher_core::protocol::McpClient>,
    /// The App access modal of Settings > AI agents, while it is open.
    pub(crate) agent_access: Option<crate::settings_agents_access::AccessDraft>,
    pub(crate) caps: Capabilities,
    pub(crate) flags: FeatureFlags,
    pub(crate) platform: Option<Platform>,
    pub(crate) checking: bool,
    pub(crate) last_source: Option<Source>,
    pub(crate) rate_limited_until: Option<i64>,
    pub(crate) launcher_update: Option<Release>,
    pub(crate) version_lists: std::collections::HashMap<String, Result<Vec<Release>, String>>,
    pub(crate) version_requests: std::collections::HashSet<String>,
    /// While the Choose version dialog is open: its app and the choice it had before, put back
    /// unless the dialog's Install keeps the new one.
    pub(crate) version_before: Option<(String, artcraft_launcher_core::protocol::VersionTrack)>,
    /// The app and version only being looked at in the details card (version_preview.rs). Never
    /// part of `settings`.
    pub(crate) version_preview: Option<(String, artcraft_launcher_core::protocol::VersionTrack)>,
    /// The `InstallChosen` last sent for an app, while its job runs or its download is paused, so
    /// Resume asks for the same release by name again rather than the track's.
    pub(crate) chosen_installs: std::collections::HashMap<String, Command>,
    /// The launcher's own update, while it downloads and installs.
    pub(crate) launcher_job: Option<artcraft_launcher_core::protocol::JobPhase>,
    /// The new launcher is in place: quit so it can start.
    restart_requested: bool,
    /// Announcements from the signed notices file, listed in the header's bell until dismissed.
    pub(crate) announcements: Vec<artcraft_launcher_core::notices::Notice>,
    /// The bell's panel is open.
    pub(crate) bell_open: bool,
    /// A popup (dropdown, menu, or the bell panel) was open when this frame began, so Escape in
    /// this frame belongs to that popup rather than closing Settings or App Details beneath it.
    pub(crate) popup_open_before: bool,
    /// Announcements that were unread when the panel opened: they keep a dot while it is open.
    pub(crate) bell_unread_only: bool,
    pub(crate) notice_pages: std::collections::BTreeMap<String, Page>,
    pub(crate) bell_new: std::collections::BTreeSet<String>,
    /// Alerts from the signed notices file, shown as popups until acknowledged.
    pub(crate) alerts: Vec<artcraft_launcher_core::notices::Notice>,
    /// Messages from jobs (app id, text) that stay as popups until acknowledged, oldest first.
    pub(crate) to_acknowledge: Vec<(String, String)>,
    pub(crate) extensions: crate::extensions::Extensions,
    pub(crate) search: String,
    pub(crate) search_open: bool,
    pub(crate) search_focused: bool,
    pub(crate) search_index: usize,
    pub(crate) origin_filter: Option<artcraft_launcher_core::catalog::AppKind>,
    pub(crate) toasts: Vec<Toast>,
    pub(crate) dialog: Option<Dialog>,
    /// Release-note text scale for this session, independent of the main UI zoom.
    pub(crate) notes_zoom: f32,
    /// By app: the install that goes on once its Quit has ended it.
    pub(crate) install_after_quit: std::collections::HashMap<String, Command>,
    /// Apps asked to quit whose [`Event::QuitFinished`] hasn't come yet.
    pub(crate) quitting: std::collections::HashSet<String>,
    /// Questions about running apps, shown one at a time when no other dialog is open.
    pub(crate) quit_prompts: std::collections::VecDeque<Dialog>,
    /// The app whose details drawer is open (or closing: see `detail_shown`).
    pub(crate) detail: Option<String>,
    /// The drawer was opened from search on an app the page's filters leave out, so its
    /// Previous and Next steps go through every searchable app until it closes.
    pub(crate) detail_catalog_navigation: bool,
    /// The app the drawer is drawn for: it outlives `detail` while the drawer slides out.
    pub(crate) detail_shown: Option<String>,
    /// Which screenshot the drawer shows.
    pub(crate) detail_shot: usize,
    pub(crate) settings_category: crate::settings_dialog::Category,
    /// The open page of a Settings category that has pages (`settings_nav`).
    pub(crate) settings_page: crate::settings_nav::SubPage,
    /// The screenshot is enlarged over the whole window.
    pub(crate) detail_zoom: bool,
    /// The gallery tile that enlarged the screenshot: focus goes back to it when the picture closes.
    pub(crate) detail_zoom_from: Option<egui::Id>,
    /// Focus moves into the enlarged screenshot on the frame it opens.
    pub(crate) detail_zoom_focus: bool,
    pub(crate) detail_tab: crate::details::DetailTab,
    /// The details pictures retained for the active/most-recently-viewed app.
    pub(crate) pictures: crate::details::AppPictures,
    started: bool,
    /// The mode Customize shows and edits, while it is open: the Mode setting stays as it is, and
    /// is shown again once the person leaves the page.
    pub(crate) customize_mode: Option<theme::ThemeChoice>,
    /// The Mode and the suite look's revision last applied.
    applied_theme: Option<(theme::ThemeChoice, u64)>,
    /// The suite theme the colours follow (ThemeCraft's choice), or the launcher's own.
    pub(crate) suite: crate::theme_suite::SuiteTheme,
    /// The Theme page's builder: its unsaved card layout and logo, and what it is asking.
    pub(crate) theme_build: crate::theme_builder::ThemeBuild,
    /// The OS asks for fewer animations: what the host last said, and the context's time to ask
    /// it again at.
    pub(crate) reduce_motion: bool,
    motion_recheck: f64,
    /// What the context's styles were last set for.
    applied_motion: Option<bool>,
    /// Fonts registered with `set_fonts` only exist from the next frame on; drawing with the named
    /// weights before then would abort.
    fonts_ready: bool,
    custom_icons_loaded: bool,
    /// What happened to each app's shortcuts the last time its custom icon was put on them.
    /// An app that is missing here is still to do (see `sync_app_shortcuts`).
    pub(crate) shortcut_icons: std::collections::HashMap<&'static str, crate::ShortcutIcon>,
    /// Apps whose Reset could not put every shortcut back. Until Reset works or a new icon is
    /// chosen, their entry in `shortcut_icons` stays, so nothing puts the icon back.
    pub(crate) shortcut_resets_unfinished: std::collections::HashSet<&'static str>,
    /// The CJK language whose system font is installed, if any.
    /// Set when such a language comes into use, then kept for the session.
    pub(crate) cjk_font: Option<crate::i18n::Lang>,
    sent_options: Option<BackendOptions>,
    /// The apps on screen in their order, as last told to the backend (queued downloads go in it).
    sent_order: Vec<&'static str>,
    /// Incremented whenever `entries` or any entry inside it is mutated, so `visible_ids_cache`
    /// invalidates without cloning or hashing entries every frame.
    entries_rev: u64,
    /// Last computed `visible_ids()` and the inputs it depended on, reused across `configure()`,
    /// `apps_page()`, and `neighbour_apps()`.
    visible_ids_cache: Option<VisibleIdsCache>,
    /// Unix seconds of the last look at what's installed (startup counts).
    last_detect: i64,
    /// Whether the window had focus last frame, to re-check when the user comes back to it.
    was_focused: bool,
    /// Whether the window is currently hidden in or closed to the tray, pausing periodic rescans
    /// and the Fonts catalog watcher until it is shown again.
    hidden_in_tray: bool,
    /// Versions of apps or the launcher already queued for auto-update during this session,
    /// preventing repeated install loops if an update fails or is in progress.
    pub(crate) auto_update_attempted: std::collections::BTreeSet<(String, String)>,
    /// The URL or deep link to open when Discord is clicked.
    pub(crate) discord_url: &'static str,
    pub(crate) page: Page,
    /// What the last pass drew ([`Self::drawn`]).
    drawn: Drawn,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fonts: crate::fonts::FontsTab,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) framework: crate::framework::Framework,
    /// UI actions drawn in this pass, not sent yet.
    pending: Vec<UiAction>,
    /// The `egui::Context::cumulative_frame_nr` those actions belong to.
    frame: Option<u64>,
    /// UI actions this visible frame has already sent, so a discarded pass cannot repeat them.
    flushed: Vec<UiAction>,
    /// Toasts created from logic (which may run with an old input time) or the UI. Their expiry is
    /// fixed when the next `ui` pass actually shows them.
    pending_toasts: Vec<(String, bool)>,
    /// While the user drags a pin handle: dragged catalog id and the pinned order at drag start
    /// (so Escape can restore it after live mid-drag reorders).
    pub(crate) pin_dragging: Option<(String, Vec<String>)>,
    /// While the user drags a card that is not pinned (`card_order`).
    pub(crate) order_dragging: Option<crate::card_order::Drag>,
    /// Where the pointer took hold of the dragged card, from the centre of its drag mark.
    pub(crate) order_grab: egui::Vec2,
    /// When a card last changed place (input time), so the cards slide for a moment after it.
    pub(crate) order_moved_at: f64,
    /// The cards the page on screen shows, in order: what a card may trade places with.
    pub(crate) cards_on_screen: Vec<&'static str>,
}

/// Cached inputs and result of [`LauncherUi::visible_ids`], compared in place without allocation
/// so steady-state frames do not re-filter and re-sort the app catalog multiple times per frame.
struct VisibleIdsCache {
    entries_rev: u64,
    entries_len: usize,
    search: String,
    search_open: bool,
    filter: Filter,
    hide_community_apps: bool,
    origin_filter: Option<artcraft_launcher_core::catalog::AppKind>,
    view: ViewMode,
    sort: SortKey,
    sort_descending: bool,
    group_not_installed: bool,
    pinned: Vec<String>,
    hidden: std::collections::BTreeSet<String>,
    card_order: Vec<String>,
    launches: std::collections::BTreeMap<String, u32>,
    lang: crate::i18n::Lang,
    manage_apps: bool,
    platform: Option<Platform>,
    extensions: bool,
    ids: Vec<&'static str>,
}

impl VisibleIdsCache {
    fn capture(ui: &LauncherUi, ids: Vec<&'static str>) -> Self {
        let (sort, sort_descending) = crate::views::effective_sort(&ui.settings);
        Self {
            entries_rev: ui.entries_rev,
            entries_len: ui.entries.len(),
            search: ui.search.clone(),
            search_open: ui.search_open,
            filter: ui.settings.filter,
            hide_community_apps: ui.settings.hide_community_apps,
            origin_filter: ui.origin_filter,
            view: ui.settings.view,
            sort,
            sort_descending,
            group_not_installed: ui.settings.group_not_installed,
            pinned: ui.settings.pinned.clone(),
            hidden: ui.settings.hidden.clone(),
            card_order: ui.settings.card_order.clone(),
            launches: ui.settings.launches.clone(),
            lang: crate::i18n::current(),
            manage_apps: ui.caps.manage_apps,
            platform: ui.platform,
            extensions: ui.flags.extensions,
            ids,
        }
    }

    fn matches(&self, ui: &LauncherUi) -> bool {
        let (sort, sort_descending) = crate::views::effective_sort(&ui.settings);
        self.entries_rev == ui.entries_rev
            && self.entries_len == ui.entries.len()
            && self.search == ui.search
            && self.search_open == ui.search_open
            && self.filter == ui.settings.filter
            && self.hide_community_apps == ui.settings.hide_community_apps
            && self.origin_filter == ui.origin_filter
            && self.view == ui.settings.view
            && self.sort == sort
            && self.sort_descending == sort_descending
            && self.group_not_installed == ui.settings.group_not_installed
            && self.manage_apps == ui.caps.manage_apps
            && self.platform == ui.platform
            && self.extensions == ui.flags.extensions
            && self.pinned == ui.settings.pinned
            && self.hidden == ui.settings.hidden
            && (sort != SortKey::Custom || self.card_order == ui.settings.card_order)
            && (sort != SortKey::Frequent || self.launches == ui.settings.launches)
            && (sort != SortKey::Description || self.lang == crate::i18n::current())
    }
}

/// The language to draw in: the preference, or English where it needs a CJK font the system
/// doesn't have (Settings says so), rather than boxes for every character. The only place the
/// CJK font gets loaded: when such a language is selected, or Auto resolves to it.
pub(crate) fn effective_lang(pref: &str) -> crate::i18n::Lang {
    let lang = crate::i18n::Lang::from_pref(pref);
    if lang.needs_cjk_font() && !theme::cjk_font_available(lang) { crate::i18n::Lang::EN } else { lang }
}

/// The language this frame may draw: a CJK preference only once its own face is installed in the
/// context, never merely because the system has one. Callers draw with the result, so a language
/// whose font becomes active only next pass cannot ask this pass for a missing glyph.
pub(crate) fn drawable_lang(pref: &str, installed: Option<crate::i18n::Lang>) -> crate::i18n::Lang {
    let lang = crate::i18n::Lang::from_pref(pref);
    if lang.needs_cjk_font() && installed != Some(lang) { crate::i18n::Lang::EN } else { lang }
}

/// How often to look again at what's installed, to notice apps installed or removed outside
/// the launcher. A detection pass lists packages and reads a few files: cheap, but not free.
const RESCAN_EVERY: i64 = 5 * 60;
/// Coming back to the window re-checks, but not more often than this.
const RESCAN_ON_FOCUS_AFTER: i64 = 30;
/// Fallback interval (seconds) when a scheduled check is already due or pending, or while Nightly's
/// own scheduler is active.
const SCHEDULED_WAKE_FALLBACK: i64 = 60;

/// A periodic update check is due `every` seconds after the last one. The saved time is
/// hostile (an edited `app.ron`, a clock that ran fast and was later corrected): a time in
/// the future or a corrupted `i64::MIN` never postpones the check (#774).
fn update_check_due(last: Option<i64>, now: i64, every: i64) -> bool {
    last.is_none_or(|t| t > now || now.saturating_sub(t) >= every)
}

/// Where a catalogue page is drawn: the whole panel under the header (`room`), the centred
/// column its content keeps to (`rail`), and whether the header already holds the search field.
#[derive(Clone, Copy)]
pub(crate) struct PagePlace {
    pub(crate) room: egui::Rect,
    pub(crate) rail: egui::Rect,
    pub(crate) header_has_search: bool,
}

impl LauncherUi {
    /// Builds the UI state around `backend` without installing fonts or image loaders on a
    /// context yet. Use this before a window exists (the desktop shell's startup and tray-only
    /// path), then call [`Self::attach`] once a window's context is ready.
    pub fn new_detached(backend: Box<dyn Backend>, mut settings: Settings) -> Self {
        let flags = backend.feature_flags();
        let suite = crate::theme_suite::SuiteTheme::memory(&crate::theme_suite::Wanted::of(&settings, flags.themecraft_sync));
        let caps = backend.capabilities();
        let platform = backend.platform();
        settings.migrate();
        let nightly = if settings.nightly_enabled || backend.has_nightly_records() {
            crate::nightly::NightlyState::new(backend.nightly_context(), platform)
        } else {
            crate::nightly::NightlyState::deferred(backend.nightly_installs_available().unwrap_or(true), platform)
        };
        Self {
            backend,
            settings,
            nightly,
            entries: artcraft_launcher_core::hosted_catalog::apps()
                .iter()
                .filter(|a| platform.is_none_or(|p| a.runs_on(p.os)))
                .map(|app| std::sync::Arc::new(AppEntry::new(app)))
                .collect(),
            mcp_agents: McpAgents::default(),
            mcp_requested: false,
            mcp_restart_offer: None,
            agent_access: None,
            caps,
            flags,
            platform,
            checking: false,
            last_source: None,
            rate_limited_until: None,
            launcher_update: None,
            version_lists: std::collections::HashMap::new(),
            version_requests: std::collections::HashSet::new(),
            version_before: None,
            version_preview: None,
            chosen_installs: std::collections::HashMap::new(),
            launcher_job: None,
            restart_requested: false,
            announcements: Vec::new(),
            bell_open: false,
            popup_open_before: false,
            bell_unread_only: true,
            notice_pages: Default::default(),
            bell_new: std::collections::BTreeSet::new(),
            alerts: Vec::new(),
            to_acknowledge: Vec::new(),
            extensions: Default::default(),
            search: String::new(),
            search_open: false,
            search_focused: false,
            search_index: 0,
            origin_filter: None,
            toasts: Vec::new(),
            dialog: None,
            notes_zoom: 1.0,
            install_after_quit: Default::default(),
            quitting: Default::default(),
            quit_prompts: Default::default(),
            detail: None,
            detail_catalog_navigation: false,
            detail_shown: None,
            detail_shot: 0,
            settings_category: Default::default(),
            settings_page: Default::default(),
            detail_zoom: false,
            detail_zoom_from: None,
            detail_zoom_focus: false,
            detail_tab: Default::default(),
            pictures: crate::details::AppPictures::default(),
            started: false,
            customize_mode: None,
            applied_theme: None,
            suite,
            theme_build: crate::theme_builder::ThemeBuild::default(),
            reduce_motion: false,
            motion_recheck: 0.0,
            applied_motion: None,
            fonts_ready: false,
            custom_icons_loaded: false,
            shortcut_icons: std::collections::HashMap::new(),
            shortcut_resets_unfinished: std::collections::HashSet::new(),
            cjk_font: None,
            sent_options: None,
            sent_order: Vec::new(),
            entries_rev: 0,
            visible_ids_cache: None,
            last_detect: 0,
            was_focused: true,
            hidden_in_tray: false,
            auto_update_attempted: std::collections::BTreeSet::new(),
            discord_url: artcraft_launcher_core::catalog::DISCORD_URL,
            page: Page::Apps,
            drawn: Drawn::Nothing,
            #[cfg(not(target_arch = "wasm32"))]
            fonts: crate::fonts::FontsTab::new(),
            #[cfg(not(target_arch = "wasm32"))]
            framework: crate::framework::Framework::new(),
            pending: Vec::new(),
            frame: None,
            flushed: Vec::new(),
            pending_toasts: Vec::new(),
            pin_dragging: None,
            order_dragging: None,
            order_grab: egui::Vec2::ZERO,
            order_moved_at: f64::NEG_INFINITY,
            cards_on_screen: Vec::new(),
        }
    }

    /// Builds the UI shell around `backend`: installs the bundled fonts, an available system
    /// CJK face when the effective language needs it, and (on desktop) a loader for the system font
    /// of any other script that text needs, plus image loaders; snapshots capabilities and
    /// platform, and migrates the settings in memory. It does not save the migrated settings or
    /// send `Configure`; [`Self::logic`] sends the configuration and the shell owns persistence.
    /// `fonts_ready` starts false, so the first `ui` pass is a gate that draws nothing and flushes
    /// any action queued before it.
    pub fn new(ctx: &egui::Context, backend: Box<dyn Backend>, settings: Settings) -> Self {
        let mut ui = Self::new_detached(backend, settings);
        ui.attach(ctx);
        ui
    }

    /// Known in-launcher destinations attached to notices in the isolated preview.
    pub fn preview_notice_pages(&mut self, pages: std::collections::BTreeMap<String, Page>) {
        self.notice_pages = pages;
    }
    /// Limit a preview session to its fixture's app IDs and use a font catalogue without a system installer.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn use_preview_catalog(&mut self, ids: &[String]) {
        use craft_font_manager::{Catalog, FontEnv, Options, craft_font_catalog::Os, store::NoStore};
        use std::sync::Arc;
        self.entries.retain(|e| ids.iter().any(|id| id == e.app.id));
        self.entries.sort_by_key(|e| ids.iter().position(|id| id == e.app.id));
        self.entries_rev = self.entries_rev.wrapping_add(1);
        let catalog = Catalog::new(FontEnv { os: Os::None, ..Default::default() }).with_font_service(false);
        let index = craft_font_manager::index::bundled().map_err(|error| error.to_string());
        self.use_font_options(Options::new(Arc::new(catalog), Arc::new(NoStore), index));
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn preview_download_labels(&mut self, labels: &std::collections::BTreeMap<String, String>) {
        for entry in &mut self.entries {
            std::sync::Arc::make_mut(entry).downloads_label = labels.get(entry.app.id).cloned();
        }
        self.entries_rev = self.entries_rev.wrapping_add(1);
    }

    /// Select a documented visual-regression route in an isolated preview launcher.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn preview_route(&mut self, ctx: &egui::Context, route: &str) -> Result<(), String> {
        use crate::settings_dialog::Category;
        use crate::theme::ThemeChoice;
        match route {
            "/apps?theme=dark&view=medium" | "/apps?theme=light&view=medium" | "/apps?theme=dark&view=list" | "/apps?theme=light&view=list" => {
                self.settings.theme = if route.contains("theme=light") { ThemeChoice::Light } else { ThemeChoice::Dark };
                self.settings.view = if route.ends_with("view=list") { ViewMode::Table } else { ViewMode::Grid };
            }
            "/apps?origin=community" => self.origin_filter = Some(artcraft_launcher_core::catalog::AppKind::Community),
            "/apps?search=txtur" => {
                self.search = "txtur".into();
                self.search_open = true;
            }
            "/apps?popover=announcements" => {
                self.bell_new = self.announcements.iter().filter(|n| !self.settings.read_notices.contains(&n.id)).map(|n| n.id.clone()).collect();
                self.bell_open = true;
            }
            "/apps?menu=photocraft" => {
                ctx.data_mut(|d| d.insert_temp(egui::Id::unique("preview-menu"), "PhotoCraft".to_owned()));
            }
            "/apps/photocraft/overview" | "/apps/photocraft/downloading" => {
                self.detail_catalog_navigation = false;
                self.detail = Some("photocraft".into());
                if route.ends_with("/downloading")
                    && let Some(entry) = self.entry_mut("photocraft")
                {
                    entry.job = Some(artcraft_launcher_core::protocol::JobPhase::Downloading { done: 127_926_272, total: 327_155_712 });
                }
            }
            "/settings/appearance" | "/settings/ai-agents" | "/settings/advanced?modal=nightly-opt-in" => {
                self.dialog = Some(Dialog::Settings);
                let category = if route.ends_with("appearance") {
                    Category::Appearance
                } else if route.ends_with("ai-agents") {
                    Category::Agents
                } else {
                    self.open_nightly_consent(egui::Id::unique("preview-nightly"));
                    Category::Advanced
                };
                self.open_settings_category(category);
            }
            "/fonts?view=grid" | "/fonts?view=list" => {
                self.set_page(Page::Fonts);
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.fonts.grid.list = route.ends_with("view=list");
                }
            }
            "/extensions/discover" | "/extensions/installed" => {
                self.flags.extensions = true;
                self.set_page(Page::Extensions);
                self.extensions.tab = if route.ends_with("installed") { crate::extensions::Tab::Installed } else { crate::extensions::Tab::Discover };
            }
            _ => return Err(format!("Unknown preview route {route}")),
        }
        Ok(())
    }

    /// Follows the suite theme this machine shares with the other Craft apps (ThemeCraft's "Use in
    /// All Apps"), in place of the in-memory suite the launcher starts with. `wake` asks for a frame
    /// when the suite changes.
    ///
    /// A Use in all apps choice the last run quit before hearing the answer to is settled here,
    /// from the selection the folder was opened with: the launcher follows the suite when the suite
    /// shows that theme. It is settled once, before the first frame, so it cannot land on a theme
    /// picked later. A selection that could not be read answers nothing, and the choice is dropped:
    /// Match suite in the Theme picker makes it again.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_suite(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.suite.open(wake);
        let unanswered = self.settings.suite_handoff.take().and_then(|id| craft_theme::ThemeId::parse_user(&id).ok());
        if unanswered.is_some_and(|id| self.suite.took(&id) == Some(true)) {
            self.settings.theme_source = crate::theme_suite::ThemeSource::Suite;
        }
    }

    /// Moves the UI to another window's context: fonts, image loaders, the theme and the animation
    /// timings belong to a context, and toasts and the next look at the OS's animation setting are
    /// timed on its clock.
    pub fn attach(&mut self, ctx: &egui::Context) {
        let lang = effective_lang(&self.settings.language);
        self.cjk_font = lang.needs_cjk_font().then_some(lang);
        theme::set_palette(ctx, self.suite.look().palette);
        self.apply_text_scale(ctx);
        egui_extras::install_image_loaders(ctx);
        if self.settings.nightly_enabled || self.nightly.active {
            self.ensure_nightly_backend();
        }
        self.fonts_ready = false;
        self.custom_icons_loaded = false;
        self.applied_theme = None;
        self.applied_motion = None;
        self.motion_recheck = 0.0;
        self.hidden_in_tray = false;
        self.extensions.attach();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.framework.zoom = None;
            self.fonts.attach();
        }
        self.toasts.clear();
        // Actions belong to the old context's frame; messages waiting to be shown do not.
        self.pending.clear();
        self.frame = None;
        self.flushed.clear();
    }

    /// Initializes the separate Nightly backend on first demand (when Developer Builds are enabled,
    /// retained Nightly records exist, or a backend without a cheap availability query is asked).
    pub(crate) fn ensure_nightly_backend(&mut self) {
        if !self.nightly.is_initialized() {
            let context = self.backend.nightly_context();
            self.nightly.attach_backend(context);
        }
    }

    /// Input on its way to egui (the shell's `raw_input_hook`): with fewer animations asked for,
    /// a mouse wheel scrolls at once instead of gliding. The desktop's craft-ui runtime also gets the
    /// coming frame's root values.
    pub fn raw_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.reduce_motion {
            motion::unsmooth_wheel(ctx, raw);
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.framework.before_input(ctx, self.reduce_motion, drawable_lang(&self.settings.language, self.cjk_font).code());
    }

    /// The interface zoom.
    pub(crate) fn apply_text_scale(&mut self, ctx: &egui::Context) {
        let percent = self.settings.text_scale_pct.unwrap_or(100).clamp(90, 125);
        ctx.data_mut(|data| data.insert_temp(egui::Id::unique("launcher-text-size"), percent));
        self.install_fonts(ctx, self.cjk_font);
    }

    /// Installs the font stack and lets the Fonts page register its preview faces again, as a new
    /// stack replaces every family it added.
    fn install_fonts(&mut self, ctx: &egui::Context, cjk: Option<crate::i18n::Lang>) {
        theme::install_fonts(ctx, cjk);
        #[cfg(not(target_arch = "wasm32"))]
        self.fonts.fonts_replaced();
    }

    pub(crate) fn zoom(&self, ctx: &egui::Context) -> f32 {
        #[cfg(not(target_arch = "wasm32"))]
        let zoom = self.framework.zoom.unwrap_or_else(|| ctx.zoom_factor());
        #[cfg(target_arch = "wasm32")]
        let zoom = ctx.zoom_factor();
        zoom
    }

    /// Sets the interface zoom: on the desktop the runtime writes it to the context as the next frame starts.
    pub fn set_zoom(&mut self, ctx: &egui::Context, zoom: f32) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.framework.zoom = Some(zoom);
            ctx.request_repaint();
        }
        #[cfg(target_arch = "wasm32")]
        ctx.set_zoom_factor(zoom);
    }

    /// Installed apps with an update waiting (the tray shows the count). Hidden apps are left out,
    /// so the badge matches the Updates list.
    pub fn update_count(&self) -> usize {
        self.entries.iter().filter(|e| self.in_filter(e, Filter::Updates)).count()
    }

    /// Something is downloading or installing, the launcher's own update included: quitting now
    /// would cut it short.
    pub fn busy(&self) -> bool {
        self.backend.has_active_jobs() || self.nightly.busy() || self.launcher_job.is_some() || self.entries.iter().any(|e| e.job.is_some())
    }

    /// Looks for updates now (the tray's "Check for Updates").
    pub fn check_now(&mut self) {
        self.auto_update_attempted.clear();
        self.backend.send(Command::CheckForUpdates { force: true });
        self.backend.send(Command::Detect);
        self.last_detect = self.backend.now();
    }

    pub(crate) fn send(&mut self, command: Command) {
        self.backend.send(command);
    }

    /// The toolbar's check button. The side effects run once, when the pass flushes.
    pub(crate) fn check_now_from_ui(&mut self) {
        self.act(UiAction::CheckNow);
    }

    /// Queues one user action. Distinct controls may queue equal payloads in the same pass; the
    /// per-frame duplicate check happens in [`Self::flush_actions`] when the draw order is known.
    pub(crate) fn act(&mut self, action: UiAction) {
        self.pending.push(action);
    }

    /// Queues a backend command at this pass's action boundary. [`Self::flush_actions`] delivers it
    /// once per visible frame; equal commands queued by distinct controls in one pass are separate
    /// intents and are both kept. Discarding a download or uninstalling also drops an install that
    /// waits for the app to quit.
    pub(crate) fn act_command(&mut self, command: Command) {
        if let Command::Cancel { app } | Command::Uninstall { app } = &command {
            self.install_after_quit.remove(app);
        }
        self.act(UiAction::Command(command));
    }

    /// Starts a visible frame: only a completed `run_ui` advances the frame number, so all discarded
    /// passes of one frame share a `flushed` list.
    fn begin_ui_frame(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        if self.frame != Some(frame) {
            self.frame = Some(frame);
            self.flushed.clear();
        }
    }

    /// Sends the actions collected by this pass, exactly once per visible frame.
    ///
    /// Actions are compared by their `rank` among equal actions in this pass: the first Install in
    /// a pass is the first Install that frame, the second is the second. A re-run pass produces the
    /// same ranks in the same draw order, so anything at or below the number already sent is a
    /// repeat; a genuinely new second intent of the same kind still gets its own rank and is sent.
    fn flush_actions(&mut self) {
        let pending = std::mem::take(&mut self.pending);
        for (index, action) in pending.iter().enumerate() {
            let rank = pending[..index].iter().filter(|earlier| *earlier == action).count();
            let already_sent = self.flushed.iter().filter(|sent| *sent == action).count();
            if rank < already_sent {
                // This action belongs to an earlier pass of the same visible frame.
                continue;
            }
            match action {
                UiAction::Command(command) => {
                    // An install the person asked for keeps the version they were looking at.
                    if let Command::Install { app } | Command::InstallChosen { app, .. } | Command::Replace { app, .. } = command {
                        self.commit_version_preview(app);
                    }
                    self.backend.send(command.clone());
                }
                UiAction::NightlyCommand(command) => {
                    if self.settings.nightly_enabled || self.nightly.active {
                        self.ensure_nightly_backend();
                    }
                    if matches!(command, Command::CheckForUpdates { force: true }) {
                        self.auto_update_attempted.retain(|(id, _)| !id.ends_with(":nightly"));
                    }
                    // Opening the Nightly copy is opening the app: "Frequently used" counts it.
                    if let Command::Launch { app, .. } = command {
                        let opened = self.settings.launches.entry(app.clone()).or_insert(0);
                        *opened = opened.saturating_add(1);
                    }
                    self.nightly.send(command.clone(), self.settings.nightly_enabled);
                }
                UiAction::NightlyConsent(enabled) => {
                    self.settings.nightly_enabled = *enabled;
                    self.nightly.consent_open = false;
                    if *enabled {
                        self.ensure_nightly_backend();
                        self.nightly.active = true;
                    }
                    self.nightly.configure(&self.settings);
                }
                UiAction::Launch(id) => {
                    let flags = self.settings.launch_flags.get(id).map_or("", String::as_str);
                    // The dialog only saves flags that split, but the settings file can be edited by hand.
                    let Ok(args) = artcraft_launcher_core::args::split(flags) else {
                        let name = self.entry(id).map_or(id.as_str(), |e| e.app.name).to_string();
                        let text = crate::i18n::fmt(tl!("{name} wasn't opened: a quote in its launch options isn't closed."), &[("name", &name)]);
                        self.queue_toast(text, true);
                        self.flushed.push(action.clone());
                        continue;
                    };
                    let opened = self.settings.launches.entry(id.clone()).or_insert(0);
                    *opened = opened.saturating_add(1);
                    self.backend.send(Command::Launch { app: id.clone(), args });
                }
                UiAction::CheckNow => {
                    self.auto_update_attempted.clear();
                    self.backend.send(Command::CheckForUpdates { force: true });
                    self.backend.send(Command::Detect);
                    self.last_detect = self.backend.now();
                }
                UiAction::Toast { text, error } => self.queue_toast(text.clone(), *error),
            }
            self.flushed.push(action.clone());
        }
    }

    /// Queues a message for the next pass that can actually draw. Its age is deliberately not
    /// part of the queue: a job that finished while the window was hidden is still news when the
    /// window first opens, so the countdown starts on display (see [`Self::draw_toasts`]).
    fn queue_toast(&mut self, text: String, error: bool) {
        self.pending_toasts.push((text, error));
        if self.pending_toasts.len() > 4 {
            self.pending_toasts.remove(0);
        }
    }

    /// Queues a programmatic message made outside the UI action boundary (logic, tray work). It is
    /// shown by the next pass that can draw, and its expiry starts then; a UI interaction must use
    /// [`Self::toast_from_ui`] so a discarded pass cannot queue it twice.
    pub(crate) fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.queue_toast(text.into(), error);
    }

    /// A toast caused by a UI interaction: guarded by the same per-frame action boundary as
    /// installs and launches, so a discarded pass cannot show it twice.
    pub(crate) fn toast_from_ui(&mut self, text: impl Into<String>, error: bool) {
        self.act(UiAction::Toast { text: text.into(), error });
    }

    pub(crate) fn entry(&self, id: &str) -> Option<&AppEntry> {
        self.entries.iter().find(|e| e.app.id == id).map(std::sync::Arc::as_ref)
    }

    /// Cheap O(1) handle to an entry for drawing passes that also mutate `self` (details, menus,
    /// actions), avoiding deep-cloning release notes and asset lists on every card every frame.
    pub(crate) fn entry_arc(&self, id: &str) -> Option<std::sync::Arc<AppEntry>> {
        self.entries.iter().find(|e| e.app.id == id).cloned()
    }

    fn entry_mut(&mut self, id: &str) -> Option<&mut AppEntry> {
        let entry = self.entries.iter_mut().find(|e| e.app.id == id).map(std::sync::Arc::make_mut);
        if entry.is_some() {
            self.entries_rev = self.entries_rev.wrapping_add(1);
        }
        entry
    }

    /// Sends the backend the settings it needs and, when it changed, the order of the apps on
    /// screen. Runs every frame; only changes are sent.
    pub(crate) fn configure(&mut self) {
        let options = BackendOptions {
            kinds: self.settings.preferred_kinds.clone(),
            prereleases: self.settings.prereleases,
            nightly_enabled: false, // The stable backend never acquires nightly consent.
            versions: self.backend_versions(),
            launcher_version: self.settings.launcher_version.clone(),
            simultaneous_downloads: self.settings.simultaneous_downloads,
            install_locations: self.settings.install_locations.clone(),
        };
        if self.sent_options.as_ref() != Some(&options) {
            self.backend.send(Command::Configure(options.clone()));
            self.sent_options = Some(options);
        }
        // Only the apps on screen: the backend puts any other app after them, in suite order.
        self.refresh_visible_ids();
        if let Some(cache) = &self.visible_ids_cache
            && cache.ids != self.sent_order
        {
            let order = cache.ids.iter().map(|id| (*id).to_string()).collect();
            self.sent_order.clone_from(&cache.ids);
            self.backend.send(Command::DownloadOrder(order));
        }
    }

    pub(crate) fn custom_install_folders(&self) -> bool {
        self.caps.manage_apps
            && self.platform.is_some_and(|p| {
                matches!(p.os, artcraft_launcher_core::Os::Windows | artcraft_launcher_core::Os::MacOs | artcraft_launcher_core::Os::Linux)
            })
            && !crate::settings::is_flatpak_sandbox()
    }

    pub(crate) fn request_versions(&mut self, id: &str) {
        if !self.version_lists.contains_key(id) && self.version_requests.insert(id.to_string()) {
            self.act_command(Command::ListVersions { app: id.to_string() });
        }
    }

    pub(crate) fn open_versions(&mut self, id: &str) {
        self.version_lists.remove(id);
        self.version_requests.remove(id);
        // The dialog edits the saved choice, so a look from the details card ends first.
        self.version_preview = None;
        self.version_before = Some((id.to_string(), self.settings.versions.get(id).cloned().unwrap_or_default()));
        self.dialog = Some(Dialog::Versions(id.to_string()));
        self.request_versions(id);
    }

    /// Asks to install `id`. On a host that supports custom folders and for an app that is not
    /// installed, it opens the folder dialog and sends nothing until that is confirmed; otherwise
    /// it queues `Install` immediately, including for an already installed app (update/reinstall).
    pub(crate) fn install_app(&mut self, id: &str) {
        self.keep_version_choice(id);
        if !self.custom_install_folders() || self.entry(id).is_some_and(|e| e.installed.is_some()) {
            self.act_command(Command::Install { app: id.to_string() });
            return;
        }
        self.dialog =
            Some(Dialog::Install { app: id.to_string(), folder: self.settings.install_locations.per_app.get(id).cloned().unwrap_or_default() });
    }

    /// Installs the release `tag` the person picked by name ([`Command::InstallChosen`]), and keeps
    /// the request so Resume repeats it.
    pub(crate) fn install_chosen(&mut self, id: &str, tag: String, fallback: Option<WayBack>) {
        self.keep_version_choice(id);
        let command = Command::InstallChosen { app: id.to_string(), tag, fallback };
        self.chosen_installs.insert(id.to_string(), command.clone());
        self.act_command(command);
    }

    /// Resumes `id`'s paused download: as the request by name that started it, else as an install.
    pub(crate) fn resume_app(&mut self, id: &str) {
        match self.chosen_installs.get(id).cloned() {
            Some(command) => self.act_command(command),
            None => self.install_app(id),
        }
    }

    /// Non-drawing work: runs every frame and also while the window is hidden in the tray.
    pub fn logic(&mut self, ctx: &egui::Context, host: &mut dyn Host) {
        if !self.custom_icons_loaded {
            self.custom_icons_loaded = true;
            let mut failures = Vec::new();
            for entry in &self.entries {
                if entry.app.kind == artcraft_launcher_core::catalog::AppKind::Official {
                    match host.load_app_icon(entry.app) {
                        Ok(Some(image)) => crate::icons::set_custom(ctx, entry.app.id, Some(image)),
                        Err(message) => failures.push(format!("{}: {message}", entry.app.name)),
                        Ok(None) => {}
                    }
                }
            }
            if !failures.is_empty() {
                self.toast(failures.join("\n"), true);
            }
        }
        self.sync_app_shortcuts(ctx, host);
        // Messages made here (toasts, alerts) are drawn later, so use the language the UI can
        // actually show: English where the system has no CJK face for the preference.
        set_current(effective_lang(&self.settings.language));
        self.configure();
        if self.settings.nightly_enabled || self.nightly.active {
            self.ensure_nightly_backend();
        }
        if self.nightly.is_initialized() {
            for error in self.nightly.logic(&self.settings) {
                self.toast(error, true);
            }
        }
        // The suite's answer to a save, a delete or a Use in all apps choice reaches the settings
        // here, so it does with no window too: a window closed to the tray before the answer
        // would otherwise leave the settings on the theme from before.
        self.suite.refresh(&self.wanted_theme());
        self.apply_saved_theme();
        // A kept version's card notes a newer release; that needs the app's published list.
        self.request_pinned_lists();
        if !self.started {
            self.started = true;
            self.backend.send(Command::CheckForUpdates { force: false });
        }
        let now = self.backend.now();
        if self.last_detect == 0 {
            // The backend looks once at startup by itself.
            self.last_detect = now;
        }
        let focused = !self.hidden_in_tray && ctx.input(|i| i.viewport().focused).unwrap_or(true);
        let came_back = focused && !self.was_focused && now.saturating_sub(self.last_detect) >= RESCAN_ON_FOCUS_AFTER;
        self.was_focused = focused;
        let periodic_rescan = !self.hidden_in_tray && now.saturating_sub(self.last_detect) >= RESCAN_EVERY;
        if self.caps.manage_apps && (came_back || periodic_rescan) {
            self.last_detect = now;
            self.backend.send(Command::Detect);
        }
        if let Some(every) = self.settings.check_every.seconds()
            && !self.checking
            && update_check_due(self.settings.last_check, now, every)
        {
            self.backend.send(Command::CheckForUpdates { force: false });
        }
        let mut changed = false;
        for event in self.backend.poll() {
            changed |= self.handle(event);
        }
        if changed {
            self.announce_updates(host);
        }
        if changed && self.settings.auto_update {
            self.trigger_auto_updates();
        } else {
            // Nightly eligibility also changes when a verification hold expires,
            // without any new backend event. Stable updates remain event-driven.
            self.trigger_nightly_auto_updates();
        }
        if self.restart_requested {
            // The helper is waiting for this process to exit before it starts the new launcher.
            self.restart_requested = false;
            host.quit();
        }
        // Wake up only when a scheduled rescan, update check, or Nightly discovery check is active.
        if let Some(wait) = self.next_scheduled_wake(now) {
            ctx.request_repaint_after(wait);
        }
    }

    /// How long until [`Self::logic`] has scheduled work to do (periodic installed-app rescan,
    /// scheduled update check, or Nightly discovery). `None` when nothing is scheduled, so the
    /// window or tray loop can sleep until input or a backend event wakes it.
    fn next_scheduled_wake(&self, now: i64) -> Option<Duration> {
        let mut wait: Option<i64> = None;
        let mut consider = |secs: i64| {
            wait = Some(wait.map_or(secs, |cur| cur.min(secs)));
        };
        if self.caps.manage_apps && !self.hidden_in_tray {
            let remaining = if self.last_detect > now || now.saturating_sub(self.last_detect) >= RESCAN_EVERY {
                SCHEDULED_WAKE_FALLBACK
            } else {
                RESCAN_EVERY - now.saturating_sub(self.last_detect)
            };
            consider(remaining);
        }
        if let Some(every) = self.settings.check_every.seconds() {
            let remaining = match self.settings.last_check {
                Some(last) if !update_check_due(Some(last), now, every) => every - now.saturating_sub(last),
                _ => SCHEDULED_WAKE_FALLBACK,
            };
            consider(remaining);
        }
        if self.nightly.has_scheduled_checks(&self.settings) {
            consider(SCHEDULED_WAKE_FALLBACK);
        }
        wait.map(|secs| Duration::from_secs(secs.max(1).unsigned_abs()))
    }

    /// Returns whether app state changed.
    fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::CatalogUpdated => {
                for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|a| self.platform.is_none_or(|p| a.runs_on(p.os))) {
                    if let Some(entry) = self.entries.iter_mut().find(|e| e.app.id == app.id) {
                        std::sync::Arc::make_mut(entry).app = app;
                    } else {
                        self.entries.push(std::sync::Arc::new(AppEntry::new(app)));
                    }
                }
                self.entries.sort_by_key(|entry| artcraft_launcher_core::hosted_catalog::apps().iter().position(|app| app.id == entry.app.id));
                self.entries_rev = self.entries_rev.wrapping_add(1);
                self.backend.send(Command::Detect);
                if !self.nightly.is_initialized() {
                    self.nightly.set_available(self.backend.nightly_installs_available().unwrap_or(true));
                }
                self.nightly.sync_catalog(self.platform, &self.settings);
                true
            }
            Event::Latest { app, latest, from } => {
                self.on_latest(app, latest, from);
                true
            }
            Event::Versions { app, result } => {
                self.version_requests.remove(&app);
                self.version_lists.insert(app, result);
                false
            }
            Event::DownloadCount { app, total } => {
                if let Some(e) = self.entry_mut(&app) {
                    e.downloads = Some(total);
                }
                true
            }
            Event::Screenshot { app, key, result } => {
                self.pictures.receive(&app, key, result);
                true
            }
            Event::Detected { app, installed } => {
                let place = |copy: &Option<artcraft_launcher_core::Installed>| copy.as_ref().map(|copy| copy.location.clone());
                let mut moved = false;
                if let Some(e) = self.entry_mut(&app) {
                    moved = e.detected && place(&e.installed) != place(&installed);
                    e.installed = installed;
                    e.detected = true;
                }
                // The app is somewhere else (a move, or another copy): its shortcuts may have been
                // made again without the custom icon, so `sync_app_shortcuts` looks at it again.
                // Not while a Reset is unfinished: the icon must not go back on the shortcuts it
                // did restore.
                if moved && !self.shortcut_resets_unfinished.contains(app.as_str()) {
                    self.shortcut_icons.remove(app.as_str());
                }
                true
            }
            Event::Progress { app, phase } => {
                self.on_progress(app, phase);
                false
            }
            Event::LauncherRestarting => {
                self.restart_requested = true;
                false
            }
            Event::Notices { announcements, alerts } => {
                let current = announcements.iter().chain(&alerts).map(|n| n.id.as_str()).collect();
                self.settings.forget_notices_not_in(&current);
                self.announcements = announcements;
                self.alerts = alerts;
                false
            }
            Event::Paused { app, download } => {
                if let Some(e) = self.entry_mut(&app) {
                    e.paused = download;
                    if download.is_none() {
                        e.interrupted = false;
                    }
                }
                false
            }
            Event::ReadyToInstall { app, ready } => {
                if let Some(e) = self.entry_mut(&app) {
                    e.ready = ready;
                }
                false
            }
            // Can turn an update on or off, so updates are announced (or started) again.
            Event::Installable { app, installable } => {
                if let Some(e) = self.entry_mut(&app) {
                    e.installable = Some(installable);
                }
                true
            }
            Event::Occupied { app, path } => {
                self.dialog = Some(Dialog::Replace { app, path });
                false
            }
            Event::GoBackFallback { app, installed, chosen, fallback } => {
                self.dialog = Some(Dialog::GoBackFallback { app, installed, chosen, fallback });
                false
            }
            Event::JobFinished { app, result } => {
                self.on_job_finished(app, result);
                true
            }
            Event::Notice { result, .. } => {
                self.on_notice(result);
                true
            }
            Event::Running { app, running } => {
                if let Some(e) = self.entry_mut(&app) {
                    e.running = running;
                }
                true
            }
            Event::QuitFinished { app, forced, result } => {
                self.on_quit_finished(app, forced, result);
                true
            }
            Event::Acknowledge { app, message } => {
                self.to_acknowledge.push((app, message));
                true
            }
            // Nightly never changes Stable scheduling or presentation.
            Event::NightlyStatus { .. }
            | Event::NightlyRevealFailed { .. }
            | Event::NightlyJobFinished { .. }
            | Event::NightlyJobRefused { .. }
            | Event::NightlyScheduling { .. } => false,
            Event::LauncherUpdate(r) => self.on_launcher_update(r),
            Event::CheckStarted => {
                self.checking = true;
                false
            }
            Event::CheckFinished { at, source, rate_limited_until } => {
                self.checking = false;
                self.settings.last_check = Some(at);
                self.last_source = Some(source);
                self.rate_limited_until = rate_limited_until;
                true
            }
            Event::Mcp { agents } => {
                self.mcp_agents = agents;
                false
            }
            Event::McpError { message } => {
                // A failed MCP write (e.g. a full disk or an unreadable config) is surfaced so the
                // user knows their toggle did not take effect.
                self.toast(message, true);
                false
            }
        }
    }

    // A failed check keeps the release we already know about (and where it came from).
    fn on_latest(&mut self, app: String, latest: LatestRelease, from: artcraft_launcher_core::protocol::Origin) {
        if let Some(e) = self.entry_mut(&app)
            && !(matches!(latest, LatestRelease::Failed(_)) && matches!(e.latest, Some(LatestRelease::Found(_))))
        {
            e.latest = Some(latest);
            e.origin = Some(from);
        }
    }

    // Routes a job phase to the launcher's own slot or to the app card it belongs to.
    fn on_progress(&mut self, app: String, phase: JobPhase) {
        if app == artcraft_launcher_core::catalog::LAUNCHER_ID {
            self.launcher_job = Some(phase);
            if matches!(self.dialog, Some(Dialog::LauncherUpdate(_))) {
                self.dialog = None;
            }
        } else if let Some(e) = self.entry_mut(&app) {
            e.job = Some(phase);
            e.interrupted = false;
        }
    }

    /// Summarizes a job's end as a toast; cancellations have their own messages.
    fn on_job_finished(&mut self, app: String, result: Result<String, String>) {
        let launcher = app == artcraft_launcher_core::catalog::LAUNCHER_ID;
        // What the job was doing when it ended says what a cancellation called off.
        let last = if launcher { self.launcher_job.take() } else { self.entry(&app).and_then(|e| e.job) };
        if let Some(e) = self.entry_mut(&app) {
            e.job = None;
            e.interrupted = matches!(&result, Err(reason) if reason == artcraft_launcher_core::protocol::PAUSED_BY_CONNECTION);
        }
        let kept = self.entry(&app).is_some_and(|e| e.ready);
        // A paused job is resumed by the same request, so the request is kept: every pause
        // outcome, the connection-caused one included (is_paused), not just the plain PAUSED.
        let chosen = if matches!(&result, Err(e) if is_paused(e)) { None } else { self.chosen_installs.remove(&app) };
        match result {
            // The popup that waits to be acknowledged says it already.
            Ok(msg) if self.to_acknowledge.iter().any(|(_, waiting)| *waiting == msg) => {}
            Ok(msg) => self.toast(msg, false),
            // The paused card says it all.
            Err(e) if e == PAUSED => {}
            Err(e) if e == artcraft_launcher_core::protocol::APP_RUNNING => {
                let install = chosen.unwrap_or_else(|| Command::Install { app: app.clone() });
                self.ask_about_running(Dialog::AppRunning { app, install });
            }
            Err(e) if e == CANCELLED && launcher => self.toast(tl!("Update canceled"), false),
            // An install's own cancellations end as INSTALL_CANCELLED, so past the
            // download this is a removal called off while it waited for the installer.
            Err(e) if e == CANCELLED && matches!(last, Some(JobPhase::Waiting | JobPhase::Removing)) => {
                self.toast(tl!("Uninstall canceled"), false);
            }
            Err(e) if e == CANCELLED => self.toast(tl!("Download canceled"), false),
            Err(e) if e == INSTALL_CANCELLED && kept => {
                self.toast(tl!("Install canceled. The download is kept for the next try."), false);
            }
            Err(e) if e == INSTALL_CANCELLED => self.toast(tl!("Install canceled"), false),
            // The Replace dialog, or the question about going back, says it all.
            Err(_) if matches!(&self.dialog, Some(Dialog::Replace { app: a, .. } | Dialog::GoBackFallback { app: a, .. }) if *a == app) => {}
            Err(e) => self.toast(e, true),
        }
    }

    /// Queues a question about a running app. Each app has one at most: a blocked install replaces an
    /// earlier question, and an app that didn't quit doesn't interrupt the offer to quit and update.
    fn ask_about_running(&mut self, question: Dialog) {
        let (Dialog::AppRunning { app, .. } | Dialog::NotResponding { app, .. }) = &question else { return };
        let same_app = |d: &Dialog| matches!(d, Dialog::AppRunning { app: a, .. } | Dialog::NotResponding { app: a, .. } if a == app);
        let offered = |d: &Dialog| same_app(d) && matches!(d, Dialog::AppRunning { .. });
        if matches!(question, Dialog::NotResponding { .. }) && self.dialog.iter().chain(&self.quit_prompts).any(offered) {
            return;
        }
        self.quit_prompts.retain(|d| !same_app(d));
        if self.dialog.as_ref().is_some_and(same_app) {
            self.dialog = Some(question);
        } else {
            self.quit_prompts.push_back(question);
        }
    }

    /// Says how a Quit went, or goes on with the install that waited for it.
    fn on_quit_finished(&mut self, app: String, forced: bool, result: Result<bool, String>) {
        self.quitting.remove(&app);
        let install = self.install_after_quit.remove(&app);
        let Some(entry) = self.entry(&app) else { return };
        let (name, installed) = (entry.app.name, entry.installed.is_some());
        match (result, install) {
            (Err(_), install) if !forced && installed => self.ask_about_running(Dialog::NotResponding { app, install }),
            (Err(e), _) => self.toast(crate::i18n::fmt(tl!("Couldn't quit {name}: {error}"), &[("name", name), ("error", &e)]), true),
            // Removed meanwhile: a first install may ask for its folder.
            (Ok(_), Some(Command::Install { .. })) if !installed => self.install_app(&app),
            // Sent here, not queued for the next drawn frame: the window may be hidden in the tray.
            (Ok(_), Some(install)) => {
                self.keep_version_choice(&app);
                if matches!(install, Command::InstallChosen { .. }) {
                    // Its version was saved when it was asked for. The backend refuses it while
                    // another one is looked at, so that look must not become the choice.
                    self.chosen_installs.insert(app, install.clone());
                } else {
                    // As for any install sent: the backend has the release looked at, if there is one.
                    self.commit_version_preview(&app);
                }
                self.backend.send(install);
            }
            (Ok(true), None) => self.toast(crate::i18n::fmt(tl!("{name} has quit"), &[("name", name)]), false),
            (Ok(false), None) => self.toast(crate::i18n::fmt(tl!("{name} isn't running"), &[("name", name)]), false),
        }
    }

    /// Toast for a side action that never owned the app's job phase (desktop shortcut, etc.).
    fn on_notice(&mut self, result: Result<String, String>) {
        match result {
            Ok(msg) => self.toast(msg, false),
            Err(e) => self.toast(e, true),
        }
    }

    /// Offers the launcher's own update once per new version, unless automatic updates install it.
    fn on_launcher_update(&mut self, r: Release) -> bool {
        // Whether the launcher can replace itself is only known once an update is found.
        self.caps = self.backend.capabilities();
        let fresh = self.launcher_update.as_ref().is_none_or(|cur| cur.version != r.version);
        self.launcher_update = Some(r.clone());
        let automatic = self.settings.auto_update && self.caps.self_update;
        if fresh && !automatic && self.dialog.is_none() && self.launcher_job.is_none() {
            self.dialog = Some(Dialog::LauncherUpdate(r));
        }
        fresh
    }

    /// One notification per new version of an installed app.
    fn announce_updates(&mut self, host: &mut dyn Host) {
        let mut fresh = Vec::new();
        for e in &self.entries {
            if !self.in_filter(e, Filter::Updates) {
                continue;
            }
            let Some(v) = e.latest_label() else { continue };
            if self.settings.notified.get(e.app.id) != Some(&v) {
                fresh.push((e.app.id, e.app.name, v));
            }
        }
        if fresh.is_empty() {
            return;
        }
        if self.settings.notify {
            let (title, body) = match fresh.as_slice() {
                [(_, name, v)] => {
                    let body: String = tl!("Open ArtCraft Launcher to update.").to_string();
                    (crate::i18n::fmt(tl!("{name} {v} is available"), &[("name", name), ("v", v)]), body)
                }
                many => {
                    let body: String = many.iter().map(|(_, n, v)| format!("{n} {v}")).collect::<Vec<_>>().join(", ");
                    (crate::i18n::fmt(tl!("{count} updates are available"), &[("count", &many.len().to_string())]), body)
                }
            };
            host.notify(&title, &body);
        }
        for (id, _, version) in fresh {
            self.settings.notified.insert(id.to_string(), version);
        }
    }

    /// Records whether the window is hidden in the tray. While hidden, the Fonts catalog watcher
    /// stops and periodic installed-app rescans pause until the window is shown again.
    pub fn set_hidden_in_tray(&mut self, hidden: bool) {
        self.hidden_in_tray = hidden;
        if hidden {
            #[cfg(not(target_arch = "wasm32"))]
            self.fonts.hidden();
        }
    }

    /// The user closed the window and it went away in the tray. Stops background UI watchers, and
    /// the first time shows a notification with where to find the launcher and how to quit: a
    /// window that vanishes with nothing to show for it looks hung (#45, #215).
    pub fn hidden_to_tray(&mut self, host: &mut dyn Host) {
        self.set_hidden_in_tray(true);
        if self.settings.tray_hint_shown {
            return;
        }
        self.settings.tray_hint_shown = true;
        host.notify(
            tl!("ArtCraft Launcher is still running"),
            tl!("It's in the tray: open it or quit it from the tray icon, or turn this off in the settings."),
        );
    }

    /// When auto-updates are enabled, automatically downloads and installs pending updates.
    pub(crate) fn trigger_auto_updates(&mut self) {
        if !self.caps.manage_apps || !self.settings.auto_update {
            return;
        }
        let to_update: Vec<(String, String)> = self
            .entries
            .iter()
            // A version only being looked at is not an update to install unasked.
            .filter(|e| self.in_filter(e, Filter::Updates) && e.job.is_none() && !e.ready && !self.previewing(e.app.id))
            .filter_map(|e| {
                let v = e.latest_label()?;
                if self.auto_update_attempted.contains(&(e.app.id.to_string(), v.clone())) { None } else { Some((e.app.id.to_string(), v)) }
            })
            .collect();
        if self.settings.updates_batched() && !to_update.is_empty() {
            log::info!("auto-update: queuing {} updates together behind one prompt", to_update.len());
            for (id, version) in &to_update {
                self.auto_update_attempted.insert((id.clone(), version.clone()));
            }
            self.send(Command::InstallAll { apps: to_update.into_iter().map(|(id, _)| id).collect() });
        } else {
            for (id, version) in to_update {
                log::info!("auto-update: queuing update for {id} to {version}");
                self.auto_update_attempted.insert((id.clone(), version));
                self.send(Command::Install { app: id });
            }
        }
        if self.caps.self_update
            && let Some(r) = &self.launcher_update
            && self.launcher_job.is_none()
        {
            let id = artcraft_launcher_core::catalog::LAUNCHER_ID.to_string();
            let v = r.version_label();
            if !self.auto_update_attempted.contains(&(id.clone(), v.clone())) {
                log::info!("auto-update: queuing launcher self-update to {v}");
                self.auto_update_attempted.insert((id, v));
                self.send(Command::UpdateLauncher);
            }
        }
        self.trigger_nightly_auto_updates();
    }

    /// When auto-updates are enabled, automatically downloads and installs pending updates for
    /// already-installed developer builds.
    fn trigger_nightly_auto_updates(&mut self) {
        if !self.caps.manage_apps || !self.settings.auto_update {
            return;
        }
        let candidates = self.nightly.auto_update_candidates(&self.settings);
        for (id, offer) in candidates {
            let key = (format!("{id}:nightly"), offer.tag.clone());
            if !self.auto_update_attempted.insert(key) {
                continue;
            }
            log::info!("auto-update: queuing nightly update for {id} to {}", offer.tag);
            self.nightly.send(Command::InstallOffer { app: id, offer: Box::new(offer) }, self.settings.nightly_enabled);
        }
    }

    fn zoom_input(&mut self, ctx: &egui::Context) {
        use egui::gui_zoom::kb_shortcuts;
        let notes_open = matches!(self.dialog, Some(Dialog::Notes(_)));
        // The interface's zoom keys are egui's own in the browser; the desktop's runtime turns those off.
        let keys = notes_open || cfg!(not(target_arch = "wasm32"));
        // Keys only: Ctrl (Cmd) with the wheel does not zoom (Jeremy, 03/12). egui turns that
        // wheel into `zoom_delta`, which is left unread, so it neither zooms nor scrolls.
        let (zoom_in, zoom_out, reset) = ctx.input_mut(|i| {
            let reset = keys && i.consume_shortcut(&kb_shortcuts::ZOOM_RESET);
            let zoom_in = keys && (i.consume_shortcut(&kb_shortcuts::ZOOM_IN) || i.consume_shortcut(&kb_shortcuts::ZOOM_IN_SECONDARY));
            let zoom_out = keys && i.consume_shortcut(&kb_shortcuts::ZOOM_OUT);
            (zoom_in, zoom_out, reset)
        });
        let step = match (zoom_in, zoom_out) {
            (true, false) => 0.1,
            (false, true) => -0.1,
            _ => 0.0,
        };
        if notes_open {
            self.notes_zoom = if reset { 1.0 } else { (self.notes_zoom + step).clamp(0.5, 3.0) };
        } else if reset {
            self.set_zoom(ctx, 1.0);
        } else if step != 0.0 {
            let zoom = ((self.zoom(ctx) + step) * 10.0).round() / 10.0;
            self.set_zoom(ctx, zoom.clamp(0.2, 5.0));
        }
    }

    /// Draws the launcher.
    pub fn ui(&mut self, ui: &mut egui::Ui, host: &mut dyn Host) {
        self.hidden_in_tray = false;
        let ctx = ui.ctx().clone();
        self.begin_ui_frame(&ctx);
        // Until a branch below draws content, this pass drew none (the font gate returns early).
        self.drawn = Drawn::Nothing;
        // The Fonts page's own sheet and prompt read their Escape from the runtime.
        #[cfg(not(target_arch = "wasm32"))]
        if self.page != Page::Fonts || self.nightly.active || self.dialog.is_some() {
            crate::framework::return_window_escape(&ctx);
        }
        if host.title_bar() == TitleBar::MacOs && ctx.input_mut(|i| i.consume_key(egui::Modifiers::MAC_CMD, egui::Key::M)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        // `effective_lang` only picks a CJK language once the system's font has loaded; install
        // that face now, and draw nothing until the context has switched to it.
        let lang = effective_lang(&self.settings.language);
        if lang.needs_cjk_font() && self.cjk_font != Some(lang) {
            self.install_fonts(&ctx, Some(lang));
            self.cjk_font = Some(lang);
            self.fonts_ready = false;
        }
        // A change in the suite (ThemeCraft) or in the Theme setting resolves the colours again.
        let wanted = self.wanted_theme();
        self.suite.refresh(&wanted);
        self.apply_saved_theme();
        // A finished save or delete changed the theme the settings ask for: this frame draws it,
        // not the one before, which would stay on screen until the next input.
        let now = self.wanted_theme();
        if now != wanted {
            self.suite.refresh(&now);
        }
        self.save_exported_theme(host);
        // Leaving Appearance with theme changes unsaved is asked about (`theme_builder`).
        let held = self.theme_leave_guard();
        if !self.fonts_ready {
            self.fonts_ready = true;
            ctx.request_repaint();
            // A click cannot have produced an action on this pass (nothing was drawn), but a queued
            // action from an earlier pass must never be lost to the early return.
            self.flush_actions();
            return;
        }
        // Set the current language only after the font gate: a face installed by `set_fonts`
        // becomes active next pass, so drawing with it in the pass that installed it would panic.
        set_current(drawable_lang(&self.settings.language, self.cjk_font));
        self.zoom_input(&ctx);
        if !self.on_customize() {
            self.customize_mode = None;
        }
        let look = (self.mode_shown(), self.suite.revision());
        if self.applied_theme != Some(look) {
            theme::apply_look(&ctx, look.0, self.suite.look());
            #[cfg(not(target_arch = "wasm32"))]
            self.framework.set_look(self.suite.look());
            self.applied_theme = Some(look);
        }
        // Before the spacing, the card style and the header read them: a theme just chosen
        // brings its own.
        self.settings.sync_theme_layout(self.flags.themecraft_sync);
        // The Customize page's draft shows in the whole window until it is saved or dropped.
        let shown = self.theme_layout_shown();
        crate::density::apply(ui, self.settings.compact_density, shown.spacing_pct);
        crate::card_style::set(ui.ctx(), crate::card_style::CardStyle::of_layout(&shown));
        crate::update_look::set(ui.ctx(), shown.update_look_in(Tokens::get(ui.ctx()).dark));
        motion::set_software(&ctx, host.software_rendering());
        let now = ctx.input(|i| i.time);
        if now >= self.motion_recheck {
            self.reduce_motion = host.reduce_motion() || host.software_rendering();
            self.motion_recheck = now + motion::RECHECK_EVERY;
        }
        if self.applied_motion != Some(self.reduce_motion) {
            motion::apply(&ctx, self.reduce_motion);
            self.applied_motion = Some(self.reduce_motion);
        }
        self.discord_url = host.discord_url();
        let tokens = Tokens::get(&ctx);

        self.popup_open_before = self.bell_open || egui::Popup::is_any_open(&ctx);

        // The bars' separator lines are the hairlines under the header and over the footer.
        let header_has_search = egui::Panel::top("header")
            .frame(egui::Frame::new().fill(tokens.top_bar))
            .exact_size(crate::views::header_height(&ctx))
            .resizable(false)
            .show(ui, |ui| self.header(ui, host.title_bar()))
            .inner;
        let footer_padding = if self.nightly.active && ui.available_width() < 360.0 { 8 } else { 20 };
        // The footer (links, and check status while checking) stays at every width. 7a086ee hid it
        // on the wide layout outside Nightly and checks, so it only flashed up during a refresh;
        // Jeremy wants it kept (03/12), a departure from the v1.0 "no bottom bar on Ready" mockups.
        let footer = (!matches!(self.dialog, Some(Dialog::Settings)))
            .then(|| {
                egui::Panel::bottom("footer")
                    .frame(egui::Frame::new().fill(tokens.bg).inner_margin(egui::Margin::symmetric(footer_padding, 0)))
                    .exact_size(crate::views::FOOTER_H)
                    .resizable(false)
                    .show(ui, |ui| self.footer(ui))
                    .inner
            })
            .flatten();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(tokens.bg)).show(ui, |ui| {
            let room = ui.available_rect_before_wrap();
            let layout = crate::catalog_layout::CatalogLayout::new(room.width(), self.settings.icon_size);
            let settings_page = matches!(self.dialog, Some(Dialog::Settings));
            // The header has drawn, so its clicks are in. A click in the content below changes
            // `page` for the next pass only, so each branch notes what it draws before it draws.
            self.drawn = if settings_page {
                Drawn::Settings
            } else if self.nightly.active {
                Drawn::Nightly
            } else {
                Drawn::Page(self.page)
            };
            let width = if settings_page { crate::settings_shell::rail(layout.rail) } else { layout.rail };
            let rail = egui::Rect::from_center_size(room.center(), egui::vec2(width, room.height()));
            if !settings_page && !self.nightly.active && (self.page == Page::Apps || (self.page == Page::Extensions && !self.flags.extensions)) {
                self.set_page(Page::Apps);
                self.drawn = Drawn::Page(self.page);
                #[cfg(not(target_arch = "wasm32"))]
                self.fonts.hidden();
                self.apps_page(ui, room, rail, header_has_search);
                return;
            }
            // The Pre-Release channel has its own page; Apps and Fonts belong to Stable.
            if !settings_page && self.nightly.active {
                #[cfg(not(target_arch = "wasm32"))]
                self.fonts.hidden();
                self.nightly_shell(ui, room, rail, header_has_search);
                return;
            }
            // Extensions shares the Apps page's shell: one scroll area, toolbar place and Back to top.
            if !settings_page && self.page == Page::Extensions && self.flags.extensions {
                #[cfg(not(target_arch = "wasm32"))]
                self.fonts.hidden();
                self.extensions_shell(ui, room, rail, header_has_search);
                return;
            }
            // So does Fonts (`fonts.rs`).
            #[cfg(not(target_arch = "wasm32"))]
            if !settings_page && self.page == Page::Fonts {
                self.fonts_shell(ui, PagePlace { room, rail, header_has_search });
                return;
            }
            ui.scope_builder(egui::UiBuilder::new().max_rect(rail), |ui| {
                if settings_page {
                    ui.add_space(20.0);
                    let dismiss = self.settings_categories(ui, host);
                    if dismiss
                        || (!self.nightly.consent_open
                            && !self.popup_open_before
                            // A job's message is drawn over Settings; Escape leaves both.
                            && self.to_acknowledge.is_empty()
                            && !egui::Popup::is_any_open(&ctx)
                            // Escape leaves the eyedropper first.
                            && !crate::color_dropper::active(&ctx)
                            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)))
                    {
                        self.dialog = None;
                    }
                    return;
                }
                if !header_has_search {
                    egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 16, bottom: 0 }).show(ui, |ui| {
                        self.apps_search(ui, ui.available_width());
                    });
                }
                // A search result opened above can change the page before its branch draws.
                self.drawn = Drawn::Page(self.page);
                let library_page = self.page != Page::Apps;
                if !library_page {
                    let top = if header_has_search { 24 } else { 12 };
                    egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top, bottom: 0 }).show(ui, |ui| self.toolbar(ui));
                }
                #[cfg(not(target_arch = "wasm32"))]
                self.fonts.hidden();
                ui.add_space(if library_page { if header_has_search { 24.0 } else { 12.0 } } else { 18.0 });
            });
        });
        // Draw the popup over the page but let any modal that opened this frame take precedence.
        self.nightly_check_details_popup(&ctx, footer);
        if matches!(self.dialog, Some(Dialog::Settings)) {
            self.detail_zoom = false;
        } else {
            self.details_drawer(&ctx);
        }
        self.hold_theme_leave(held);
        self.dialogs(&ctx, host);
        self.nightly_consent_modal(&ctx);
        self.flush_actions();
        self.draw_toasts(&ctx);
        if host.title_bar() == TitleBar::Custom {
            crate::widgets::window_edges(&ctx);
        }
    }

    /// The Craft App Suite as cards or a table, below the toolbar.
    fn apps_page(&mut self, ui: &mut egui::Ui, room: egui::Rect, rail: egui::Rect, header_has_search: bool) {
        let ids = self.cached_visible_ids().to_vec();
        self.cards_on_screen.clone_from(&ids);
        // The table is wider than a narrow window: let it scroll sideways too.
        let scroll = match self.settings.view {
            ViewMode::Grid => egui::ScrollArea::vertical(),
            ViewMode::Table => egui::ScrollArea::both(),
        };
        let place = PagePlace { room, rail, header_has_search };
        self.scrolling_page(ui, place, scroll, "apps-page", Self::toolbar, |this, ui| this.apps_page_body(ui, &ids));
    }

    /// The Nightly channel's page, in the same shell as the Apps page.
    fn nightly_shell(&mut self, ui: &mut egui::Ui, room: egui::Rect, rail: egui::Rect, header_has_search: bool) {
        let place = PagePlace { room, rail, header_has_search };
        let toolbar: fn(&mut Self, &mut egui::Ui) = |this, ui| this.nightly_toolbar(ui);
        self.scrolling_page(ui, place, egui::ScrollArea::vertical(), "pre-release-apps", toolbar, |this, ui| this.nightly_page_body(ui));
    }

    /// The Extensions page, in the same shell as the Apps page.
    fn extensions_shell(&mut self, ui: &mut egui::Ui, room: egui::Rect, rail: egui::Rect, header_has_search: bool) {
        let place = PagePlace { room, rail, header_has_search };
        let toolbar: fn(&mut Self, &mut egui::Ui) = |this, ui| this.extensions_toolbar(ui);
        self.scrolling_page(ui, place, egui::ScrollArea::vertical(), "extensions-page", toolbar, |this, ui| this.extensions_body(ui));
    }

    pub(crate) fn extensions_toolbar(&mut self, ui: &mut egui::Ui) {
        // Hiding the featured stage is a saved setting: the page holds it only while it draws.
        self.extensions.featured_hidden = self.settings.hide_featured_extensions;
        self.extensions.toolbar(ui);
        self.settings.hide_featured_extensions = self.extensions.featured_hidden;
    }

    pub(crate) fn extensions_body(&mut self, ui: &mut egui::Ui) {
        self.extensions.body(ui, self.backend.as_ref());
    }

    /// The shell every catalogue page shares (Apps, Nightly, Fonts and Extensions), so the pages behave the same
    /// (Jeremy, 05/12): one place owns scrolling, the search, the toolbar's place and Back to top.
    /// A new page-level behaviour goes here, not into one page.
    ///
    /// The scroll area spans the whole panel (`room`), so its bar runs down the window's right
    /// edge from just under the header (Jeremy, 03/12), while the content keeps to the centred
    /// `rail`. The search (when the header has no room for it) and the toolbar are the first
    /// things in that area and scroll away with the content: pinned over it they cut each row off
    /// mid-card. Once the toolbar has scrolled out of sight, a Back to top icon appears at the
    /// bottom right of the rail to bring it back. `key` names the scroll area.
    pub(crate) fn scrolling_page(
        &mut self,
        ui: &mut egui::Ui,
        place: PagePlace,
        scroll: egui::ScrollArea,
        key: &'static str,
        toolbar: fn(&mut Self, &mut egui::Ui),
        body: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        let PagePlace { room, rail, header_has_search } = place;
        let scroll = crate::back_to_top::scroll(ui.ctx(), key, scroll);
        let toolbar_gone = ui
            .scope_builder(egui::UiBuilder::new().max_rect(room), |ui| {
                scroll.id_salt(key).auto_shrink(false).show(ui, |ui| {
                    // The page's last space is `sheet::end_space`, which needs the page's start.
                    crate::sheet::page_start(ui);
                    let view_top = ui.clip_rect().top();
                    let column = |left: f32, top: f32| egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(rail.width(), f32::INFINITY));
                    // The search and the toolbar keep the rail's place in the window: they scroll
                    // up with the content, but a table too wide for the window scrolls sideways
                    // under them, so its controls stay in reach.
                    let toolbar_bottom = ui
                        .scope_builder(egui::UiBuilder::new().max_rect(column(rail.left(), ui.cursor().top())), |ui| {
                            if !header_has_search {
                                egui::Frame::new()
                                    .inner_margin(egui::Margin { left: 0, right: 0, top: 16, bottom: 0 })
                                    .show(ui, |ui| self.apps_search(ui, ui.available_width()));
                            }
                            let margin = egui::Margin { left: 0, right: 0, top: if header_has_search { 24 } else { 12 }, bottom: 0 };
                            let band = egui::Frame::new().inner_margin(margin).show(ui, |ui| toolbar(self, ui));
                            ui.add_space(18.0);
                            band.response.rect.bottom()
                        })
                        .inner;
                    // The content's rail is placed relative to the scroll content, not the window:
                    // its x origin moves with horizontal scrolling (the narrow table can overflow).
                    let left = ui.max_rect().left() + rail.left() - room.left();
                    ui.scope_builder(egui::UiBuilder::new().max_rect(column(left, ui.cursor().top())), |ui| {
                        // Both pages' card drags start, cancel and end here (`card_order`).
                        self.order_drag_escape(ui);
                        body(self, ui);
                        self.order_drag_release(ui);
                    });
                    // The toolbar has scrolled out of sight above the visible part of the page.
                    toolbar_bottom <= view_top
                })
            })
            .inner
            .inner;
        if toolbar_gone {
            crate::back_to_top::button(ui, key, egui::pos2(rail.right(), room.bottom()));
        }
    }

    /// The cards or the table, and what ends a pin drag, inside the page's scroll area.
    fn apps_page_body(&mut self, ui: &mut egui::Ui, ids: &[&'static str]) {
        // Escape must run even when search/filter leaves no rows (grid/table skipped).
        self.clear_pin_drag_on_escape(ui);
        if ids.is_empty() {
            crate::page_parts::empty(ui, tl!("No apps match"));
        } else {
            match self.settings.view {
                ViewMode::Grid => self.grid(ui, ids),
                ViewMode::Table => self.table(ui, ids),
            }
        }
        crate::sheet::end_space(ui, 16.0);
        // The drop targets have seen this frame's pointer: a released drag ends here.
        if !ui.input(|i| i.pointer.primary_down()) {
            self.pin_dragging = None;
        }
    }

    /// The page the window shows.
    pub fn page(&self) -> Page {
        self.page
    }

    /// What the last pass drew. It differs from [`Self::page`] while Settings or the Pre-Release
    /// channel is in front, and for the one pass in which a click in the page's own content
    /// opened another page, so a timing of that pass names what did the work.
    pub fn drawn(&self) -> Drawn {
        self.drawn
    }

    /// Supply a read-only local catalog and installed inventory for a deterministic preview.
    pub fn preview_extensions(&mut self, catalog: artcraft_launcher_core::extensions::CatalogPage, installed: Vec<String>) {
        self.extensions.fixture(catalog, installed);
    }

    pub fn set_page(&mut self, page: Page) {
        self.page = if (cfg!(target_arch = "wasm32") && page == Page::Fonts) || (page == Page::Extensions && !self.flags.extensions) {
            Page::Apps
        } else {
            page
        };
    }

    /// The theme the settings ask for, as the flags let it show (`Wanted::of`).
    pub(crate) fn wanted_theme(&self) -> crate::theme_suite::Wanted {
        crate::theme_suite::Wanted::of(&self.settings, self.flags.themecraft_sync)
    }

    /// Override evaluated launcher feature flags (used by preview routes and UI tests).
    pub fn set_feature_flags(&mut self, flags: FeatureFlags) {
        self.flags = flags;
        if self.page == Page::Extensions && !self.flags.extensions {
            self.page = Page::Apps;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn preview_font_library(&mut self, families: Vec<crate::font_grid::LibraryFamily>) {
        self.settings.fonts.favourites = families.iter().filter(|f| f.favourite).map(|f| f.family.clone()).collect();
        self.fonts.grid.fixture(families);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn preview_font_faces(&mut self, specimens: impl IntoIterator<Item = (&'static str, &'static [u8])>) {
        self.fonts.grid.specimens = specimens.into_iter().map(|(family, bytes)| (family.to_string(), bytes)).collect();
    }

    /// Builds the Fonts page from `options` instead of the user's fonts and font store (tests).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn use_font_options(&mut self, options: craft_font_manager::Options) {
        self.fonts = crate::fonts::FontsTab::with_options(options);
    }

    /// Reads the font indexes and scans the installed fonts in the background, so the Fonts page
    /// has both when it opens. The desktop shell calls this every frame with the seconds since
    /// launch; it does nothing in the first moments after launch and once the page has them.
    /// Before warm-up starts it returns how long until the first warm-up frame; once started, the
    /// background workers wake `ctx` directly when they finish.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn warm_up_fonts(&mut self, ctx: &egui::Context, now: f64) -> Option<std::time::Duration> {
        self.fonts.warm_up(ctx, now).map(std::time::Duration::from_secs_f64)
    }

    /// Whether the Fonts page is still reading the font indexes or scanning the installed fonts
    /// in the background (tests wait for it).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn loading_fonts(&self) -> bool {
        self.fonts.grid.loading()
    }

    /// Whether Settings is downloading the font sources' indexes again (tests wait for it).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn fetching_font_sources(&self) -> bool {
        self.fonts.fetching_sources()
    }

    /// Test hook for the filtered/sorted catalog ids currently shown.
    pub fn visible_ids_for_test(&self) -> Vec<&'static str> {
        self.visible_ids()
    }

    /// Test hook: whether the app under `id` counts as installed on this computer.
    pub fn is_installed_for_test(&self, id: &str) -> bool {
        self.is_installed(id)
    }

    /// Whether search and the details drawer's catalog-wide navigation may offer `entry`: it runs
    /// here, it is not a Nightly-only app outside the Hidden list, and it is not a community app
    /// while community apps are hidden. The page's status and publisher filters do not apply.
    pub(crate) fn searchable(&self, entry: &AppEntry) -> bool {
        (self.in_filter(entry, Filter::All) || (self.settings.filter == Filter::Hidden && self.in_filter(entry, Filter::Hidden)))
            && !(self.settings.hide_community_apps && entry.app.kind == artcraft_launcher_core::catalog::AppKind::Community)
            && self.platform.is_none_or(|p| entry.app.runs_on(p.os))
    }

    /// The apps the search popup offers for `query` (trimmed and lowercased), best match first.
    /// The popup searches every `searchable` app, not only the ones the page's filters show.
    pub(crate) fn search_app_matches(&self, query: &str) -> Vec<&'static str> {
        let mut matches: Vec<_> = self
            .entries
            .iter()
            .filter(|e| self.searchable(e))
            .filter_map(|entry| {
                let id = entry.app.id;
                artcraft_launcher_core::details::AppDetails::by_id(id)?;
                let rank = crate::views::search_rank(entry.app.name, query)?;
                Some((std::cmp::Reverse(rank * 10 + u8::from(entry.installed.is_some())), entry.app.name, id))
            })
            .collect();
        matches.sort_unstable();
        matches.into_iter().map(|(_, _, id)| id).collect()
    }

    /// Test hook: start a pin drag as if the grip had just been grabbed (stores a restore snapshot).
    pub fn begin_pin_drag_for_test(&mut self, id: &str) {
        self.pin_dragging = Some((id.to_string(), self.settings.pinned.clone()));
    }

    /// Test hook: whether a pin reorder drag is in progress.
    pub fn pin_dragging_for_test(&self) -> bool {
        self.pin_dragging.is_some()
    }

    /// Test hook: set the toolbar search string without driving the text field.
    pub fn set_search_for_test(&mut self, needle: &str) {
        self.search = needle.to_string();
    }

    /// Ensures `visible_ids_cache` is up to date for the current entries, filter, search, and sort.
    fn refresh_visible_ids(&mut self) {
        if self.visible_ids_cache.as_ref().is_some_and(|cache| cache.matches(self)) {
            return;
        }
        let ids = self.visible_ids();
        self.visible_ids_cache = Some(VisibleIdsCache::capture(self, ids));
    }

    /// Cached [`Self::visible_ids`], reused across `configure()`, `apps_page()`, and details
    /// navigation while none of its inputs changed.
    pub(crate) fn cached_visible_ids(&mut self) -> &[&'static str] {
        self.refresh_visible_ids();
        self.visible_ids_cache.as_ref().map_or(&[], |cache| cache.ids.as_slice())
    }

    /// The ids to show, filtered and sorted. Pinned apps stay first in the user's pin order;
    /// the active sort applies only to the rest, installed or not, in one list (Jeremy, 03/12),
    /// unless "Group apps not installed" puts the apps not installed after the installed ones.
    pub(crate) fn visible_ids(&self) -> Vec<&'static str> {
        // A query scoped to another section this build offers (`fonts: …`) does not filter the
        // app cards.
        let needle = match crate::search_scope::split(&self.search, &crate::search_scope::available(self.flags.extensions)) {
            _ if self.search_open => String::new(),
            (None | Some(crate::search_scope::Scope::Apps), query) => query.to_lowercase(),
            _ => String::new(),
        };
        let list: Vec<(usize, &AppEntry)> = self
            .entries
            .iter()
            .map(std::sync::Arc::as_ref)
            .enumerate()
            .filter(|(_, e)| {
                self.in_filter(e, self.settings.filter)
                    && !(self.settings.hide_community_apps && e.app.kind == artcraft_launcher_core::catalog::AppKind::Community)
                    && (self.settings.hide_community_apps || self.origin_filter.is_none_or(|kind| kind == e.app.kind))
                    && self.platform.is_none_or(|p| e.app.runs_on(p.os))
                    && (needle.is_empty()
                        || crate::views::search_rank(e.app.name, &needle).is_some()
                        || e.app.tagline.to_lowercase().contains(&needle))
            })
            .collect();
        let platform = self.platform;
        let manage = self.caps.manage_apps;
        // Use the same effective order as the toolbar caption.
        let (sort, desc) = crate::views::effective_sort(&self.settings);
        let dir = |o: std::cmp::Ordering| if desc { o.reverse() } else { o };
        // Empty cells (not installed, no release) go last whichever way the column sorts.
        let opt = |a: Option<std::cmp::Ordering>, a_some: bool, b_some: bool| match (a_some, b_some) {
            (true, true) => dir(a.unwrap_or(std::cmp::Ordering::Equal)),
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            (false, false) => std::cmp::Ordering::Equal,
        };
        let installed = |e: &AppEntry| e.installed.as_ref().and_then(|i| i.version.clone());
        let latest = |e: &AppEntry| e.release().and_then(|r| r.version.clone());
        let (mut pinned, rest) = list.into_iter().partition::<Vec<_>, _>(|(_, e)| self.settings.is_pinned(e.app.id));
        // Keep the user's pin order, skipping ids that are not in the filtered set.
        pinned.sort_by_key(|(_, e)| self.settings.pinned.iter().position(|p| p == e.app.id).unwrap_or(usize::MAX));
        // Working out an app's full status picks a download from every asset of its latest
        // release, so only do it when sorting by status (#2139); installed checks need no asset
        // scan.
        let needs_rank = sort == SortKey::Status;
        let needs_installed = sort == SortKey::Installation || self.settings.group_not_installed;
        let mut rest: Vec<(usize, &AppEntry, u8, bool)> = rest
            .into_iter()
            .map(|(i, e)| {
                let rank = if needs_rank { crate::model::status_rank(&e.status(platform, manage)) } else { 0 };
                let installed = if needs_installed { e.is_installed_here(manage) } else { false };
                (i, e, rank, installed)
            })
            .collect();
        rest.sort_by(|&(ia, a, rank_a, installed_a), &(ib, b, rank_b, installed_b)| {
            let ord = match sort {
                SortKey::Suite => dir(ia.cmp(&ib)),
                SortKey::Name => dir(a.app.name.cmp(b.app.name)),
                SortKey::Description => {
                    let description = |e: &AppEntry| crate::i18n::tr_ctx(crate::i18n::current(), e.app.id, e.app.tagline);
                    dir(description(a).cmp(description(b)))
                }
                SortKey::Publisher => dir(a.app.publisher.cmp(b.app.publisher)),
                SortKey::Status => dir(rank_a.cmp(&rank_b)),
                SortKey::Installed => {
                    let (x, y) = (installed(a), installed(b));
                    opt(x.as_ref().zip(y.as_ref()).map(|(x, y)| x.cmp_precedence(y)), x.is_some(), y.is_some())
                }
                SortKey::Latest => {
                    let (x, y) = (latest(a), latest(b));
                    opt(x.as_ref().zip(y.as_ref()).map(|(x, y)| x.cmp_precedence(y)), x.is_some(), y.is_some())
                }
                SortKey::Frequent => {
                    let opened = |e: &AppEntry| self.settings.launches.get(e.app.id).copied().unwrap_or(0);
                    dir(opened(a).cmp(&opened(b)))
                }
                SortKey::Released => {
                    let at = |e: &AppEntry| e.release().and_then(|r| r.published_at);
                    let (x, y) = (at(a), at(b));
                    opt(x.zip(y).map(|(x, y)| x.cmp(&y)), x.is_some(), y.is_some())
                }
                SortKey::Installation => dir((!installed_a).cmp(&!installed_b)).then(a.app.name.cmp(b.app.name)),
                // The user's own order has no direction; cards it does not hold yet go last.
                SortKey::Custom => {
                    let rank = |e: &AppEntry| crate::card_order::rank(&self.settings.card_order, e.app.id);
                    rank(a).cmp(&rank(b))
                }
            };
            // Ties keep suite order.
            ord.then(ia.cmp(&ib))
        });
        if self.settings.group_not_installed {
            // A stable partition, so each section keeps the sort in force.
            let (installed, mut missing): (Vec<_>, Vec<_>) = rest.into_iter().partition(|&(_, _, _, installed)| installed);
            rest = installed;
            rest.append(&mut missing);
        }
        pinned.into_iter().map(|(_, e)| e.app.id).chain(rest.into_iter().map(|(_, e, _, _)| e.app.id)).collect()
    }

    /// Splits `ids` (as [`Self::visible_ids`] orders them) into the Apps page's sections: pinned,
    /// then the rest, then, with "Group apps not installed" on, the apps not installed.
    pub(crate) fn catalog_sections<'a>(&self, ids: &'a [&'static str]) -> [&'a [&'static str]; 3] {
        let pinned_n = ids.iter().take_while(|id| self.settings.is_pinned(id)).count();
        let (pinned, rest) = ids.split_at(pinned_n);
        let installed_n = if self.settings.group_not_installed { rest.iter().take_while(|id| self.is_installed(id)).count() } else { rest.len() };
        let (installed, missing) = rest.split_at(installed_n);
        [pinned, installed, missing]
    }

    /// Opens an app with its launch flags, and counts it for "Frequently used".
    pub(crate) fn launch_app(&mut self, id: &str) {
        self.act(UiAction::Launch(id.to_string()));
    }

    /// Whether the app on screen under `id` is installed on this computer.
    pub(crate) fn is_installed(&self, id: &str) -> bool {
        self.entry(id).is_some_and(|e| e.is_installed_here(self.caps.manage_apps))
    }

    /// "ArtCraft API", "GitHub" or "ArtCraft API and GitHub": the services behind the releases on
    /// screen right now. `None` until something has loaded.
    pub(crate) fn sources_label(&self) -> Option<String> {
        use artcraft_launcher_core::protocol::Origin;
        let mut api = false;
        let mut github = false;
        for e in &self.entries {
            if matches!(e.latest, Some(LatestRelease::Found(_) | LatestRelease::None)) {
                match e.origin {
                    Some(Origin::ArtCraftApi) => api = true,
                    Some(Origin::GitHub) => github = true,
                    None => {}
                }
            }
        }
        match (api, github) {
            (true, true) => Some(crate::i18n::fmt(tl!("{a} and {b}"), &[("a", Origin::ArtCraftApi.label()), ("b", Origin::GitHub.label())])),
            (true, false) => Some(Origin::ArtCraftApi.label().to_string()),
            (false, true) => Some(Origin::GitHub.label().to_string()),
            (false, false) => None,
        }
    }

    /// Whether `entry` has no stable release (and is not installed on Stable), so it is
    /// Nightly-only and belongs in Developer Builds rather than the Stable tab.
    pub(crate) fn is_nightly_only(&self, entry: &AppEntry) -> bool {
        entry.is_nightly_only(self.platform, self.caps.manage_apps)
    }

    /// Whether `entry` belongs in `filter`. Hidden apps stay out of every list except Hidden,
    /// and Nightly-only apps stay out of the Stable lists even when Developer Builds are enabled.
    pub(crate) fn in_filter(&self, entry: &AppEntry, filter: Filter) -> bool {
        let hidden = self.settings.hidden.contains(entry.app.id);
        if !hidden && self.is_nightly_only(entry) {
            return false;
        }
        match filter {
            Filter::Hidden => hidden,
            Filter::All => !hidden,
            Filter::Installed => !hidden && entry.is_installed_here(self.caps.manage_apps),
            Filter::Updates => {
                !hidden && entry.installed.is_some() && entry.status(self.platform, self.caps.manage_apps) == AppStatus::UpdateAvailable
            }
            Filter::NotInstalled => !hidden && !entry.is_installed_here(self.caps.manage_apps),
        }
    }

    /// Draws the toasts and dismisses a clicked one. Drains messages queued since the last drawing
    /// pass, starting each expiry on this pass, keeps at most four (dropping the oldest), removes
    /// expired ones, and schedules a redraw for the earliest expiry while any remain; call it once
    /// per visible frame.
    fn draw_toasts(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        // Logic may have queued these while no UI ran, with an old input time. They start their
        // countdown only now, on the first pass that can actually show them.
        for (text, error) in std::mem::take(&mut self.pending_toasts) {
            self.toasts.push(Toast { text, error, until: now + if error { 8.0 } else { 4.5 } });
            if self.toasts.len() > 4 {
                self.toasts.remove(0);
            }
        }
        self.toasts.retain(|t| t.until > now);
        if self.toasts.is_empty() {
            return;
        }
        let t = Tokens::get(ctx);
        let anchor = egui::vec2(-20.0, -(crate::views::FOOTER_H + 12.0));
        let mut dismissed = false;
        egui::Area::new(egui::Id::unique("toasts"))
            .role(egui::Role::Alert)
            .anchor(egui::Align2::RIGHT_BOTTOM, anchor)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                let mut dismiss = None;
                for (i, toast) in self.toasts.iter().enumerate() {
                    let accent = if toast.error { t.bad } else { t.good };
                    let r = egui::Frame::new()
                        .fill(t.bg)
                        .stroke(egui::Stroke::new(1.0, t.line_strong))
                        .shadow(theme::shadow(&t))
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                                ui.painter().rect_filled(rect, egui::CornerRadius::ZERO, accent);
                                ui.add(crate::controls::Caption::new(egui::RichText::new(crate::i18n::msg(&toast.text)).color(t.ink)).wrap());
                            });
                        });
                    if r.response.interact(egui::Sense::click()).clicked() {
                        dismiss = Some(i);
                    }
                    ui.add_space(6.0);
                }
                if let Some(i) = dismiss {
                    self.toasts.remove(i);
                    dismissed = true;
                }
            });
        if dismissed {
            ctx.request_repaint();
        } else if let Some(wait) = self.toasts.iter().map(|t| (t.until - now).max(0.0)).reduce(f64::min)
            && let Ok(delay) = Duration::try_from_secs_f64(wait)
        {
            ctx.request_repaint_after(delay);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use egui_kittest::Harness;

    use super::*;

    struct NoHost;
    impl Host for NoHost {}

    /// A backend that records commands and has no jobs, pictures or events.
    struct Recorder {
        sent: Rc<RefCell<Vec<Command>>>,
    }

    impl Backend for Recorder {
        /// Records the command so the test can assert what crossed the UI boundary.
        fn send(&mut self, command: Command) {
            self.sent.borrow_mut().push(command);
        }
        /// Always empty: the recorder has no events, jobs or pictures.
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        /// No install management, a neutral reveal label and no self-update, so UI paths needing them
        /// stay off.
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        /// Reports no platform, so the UI offers no OS-specific package format.
        fn platform(&self) -> Option<Platform> {
            None
        }
        /// A fixed zero clock; tests that need time drive their own backend.
        fn now(&self) -> i64 {
            0
        }
    }

    /// A UI and the context its fonts, theme and image loaders were installed into.
    fn launcher() -> (LauncherUi, Rc<RefCell<Vec<Command>>>, egui::Context) {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let backend = Recorder { sent: sent.clone() };
        // A fixed language keeps `effective_lang` away from the machine's locale.
        let settings = Settings { language: "en".into(), notify: false, ..Settings::default() };
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        (LauncherUi::new(&ctx, Box::new(backend), settings), sent, ctx)
    }

    struct SoftwareHost;
    impl Host for SoftwareHost {
        fn software_rendering(&self) -> bool {
            true
        }
    }

    fn repaint_delay_while_checking(host: &mut dyn Host) -> (Duration, f32) {
        let (mut launcher, _, ctx) = launcher();
        // App icon decodes can request an immediate repaint on any pass. Keep that background
        // work out of this context so the viewport delay reflects the UI's redraw pacing.
        ctx.loaders().image.lock().retain(|loader| loader.id() != egui_extras::loaders::image_loader::ImageCrateLoader::ID);
        launcher.checking = true;
        let mut delay = Duration::MAX;
        for time in [0.0, 0.1, 0.2, 0.3, 0.4, 0.5] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 900.0))),
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| launcher.ui(ui, host));
            output.textures_delta.clear();
            delay = output.viewport_output.get(&egui::ViewportId::ROOT).map_or(delay, |v| v.repaint_delay);
        }
        (delay, ctx.global_style().animation_time)
    }

    #[test]
    fn software_drawing_redraws_less_often_and_without_animations() {
        let (gpu_delay, gpu_animation) = repaint_delay_while_checking(&mut NoHost);
        let (software_delay, software_animation) = repaint_delay_while_checking(&mut SoftwareHost);
        assert!(gpu_delay < software_delay && software_delay < Duration::MAX, "software {software_delay:?}, GPU {gpu_delay:?}");
        assert!(gpu_animation > 0.0);
        assert_eq!(software_animation, 0.0);
    }

    /// A download with a known percentage advances only when the backend delivers new bytes (and
    /// wakes the window), so the UI must not schedule a 20 Hz polling timer while it waits.
    #[test]
    fn determinate_download_does_not_poll_for_repaints() {
        let (mut launcher, _, ctx) = launcher();
        ctx.loaders().image.lock().retain(|loader| loader.id() != egui_extras::loaders::image_loader::ImageCrateLoader::ID);
        std::sync::Arc::make_mut(&mut launcher.entries[0]).job = Some(JobPhase::Downloading { done: 50, total: 100 });
        let mut delay = Duration::MAX;
        for time in [0.0, 0.1, 0.2, 0.3, 0.4, 0.5] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 900.0))),
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| launcher.ui(ui, &mut NoHost));
            output.textures_delta.clear();
            delay = output.viewport_output.get(&egui::ViewportId::ROOT).map_or(delay, |v| v.repaint_delay);
        }
        assert!(delay > Duration::from_secs(1), "determinate download polled for repaints: {delay:?}");
    }

    #[test]
    fn a_layout_edit_while_saving_stays_unsaved() {
        use crate::theme_layout::ThemeLayout;
        use crate::theme_suite::own_theme;

        let (mut ui, _, _) = launcher();
        let wanted = ui.wanted_theme();
        ui.suite.refresh(&wanted);
        let original = ui.theme_layout_shown();
        let submitted = ThemeLayout { card_minimal: !original.card_minimal, ..original };
        ui.draft_theme_layout(submitted);
        let theme = own_theme(crate::theme::Palette::ArtCraft).unwrap();
        ui.save_theme(theme, true).unwrap();
        ui.draft_theme_layout(original);
        ui.suite.refresh(&wanted);
        ui.apply_saved_theme();

        assert_eq!(ThemeLayout::of(&ui.settings), submitted);
        assert_eq!(ui.theme_layout_shown(), original);
        assert!(ui.theme_has_unsaved_changes());
        ui.discard_theme_changes();
        assert_eq!(ui.theme_layout_shown(), submitted);
    }

    #[test]
    fn an_app_found_in_another_place_has_its_shortcut_icon_looked_at_again() {
        let id = "photocraft";
        let (mut launcher, _, _) = launcher();
        let found = |location: &str| Event::Detected {
            app: id.to_owned(),
            installed: Some(artcraft_launcher_core::Installed {
                version: None,
                source: artcraft_launcher_core::InstallSource::Launcher,
                location: location.into(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            }),
        };
        launcher.handle(found("/apps/old/photocraft"));
        launcher.shortcut_icons.insert(id, crate::ShortcutIcon::Updated);
        launcher.handle(found("/apps/old/photocraft"));
        assert!(launcher.shortcut_icons.contains_key(id), "the same place again changes nothing");
        launcher.handle(found("/apps/new/photocraft"));
        assert!(!launcher.shortcut_icons.contains_key(id), "after a move the row no longer says its shortcuts are updated");
        // An icon that could not be put on is tried again in the new place.
        launcher.shortcut_icons.insert(id, crate::ShortcutIcon::Failed);
        launcher.handle(found("/apps/old/photocraft"));
        assert!(!launcher.shortcut_icons.contains_key(id));
        // A Reset that failed part way is remembered over a move, so the icon is not put back.
        launcher.shortcut_icons.insert(id, crate::ShortcutIcon::Failed);
        launcher.shortcut_resets_unfinished.insert(id);
        launcher.handle(found("/apps/new/photocraft"));
        assert!(launcher.shortcut_icons.contains_key(id));
    }

    #[test]
    fn design_transfer_transitions_follow_backend_events() {
        use crate::model::TransferState::*;
        use artcraft_launcher_core::protocol::{NOTHING_DOWNLOADED, PAUSED_BY_CONNECTION, PausedDownload};
        let (mut launcher, _, _) = launcher();
        let id = "photocraft";
        let app = || id.to_owned();
        let downloading = || Event::Progress { app: app(), phase: JobPhase::Downloading { done: 25, total: 100 } };
        let paused = || Event::Paused { app: app(), download: Some(PausedDownload { done: 25, total: 100 }) };
        let end = |reason: &str| Event::JobFinished { app: app(), result: Err(reason.into()) };
        let state = |ui: &LauncherUi| ui.entry(id).unwrap().transfer_state();
        assert_eq!(state(&launcher), Available);
        launcher.handle(downloading());
        assert_eq!(state(&launcher), Downloading);
        launcher.handle(paused());
        launcher.handle(end(PAUSED));
        assert_eq!(state(&launcher), Paused);
        launcher.handle(downloading());
        assert_eq!(state(&launcher), Downloading);
        launcher.handle(paused());
        launcher.handle(end(PAUSED_BY_CONNECTION));
        assert_eq!(state(&launcher), Interrupted);
        launcher.handle(downloading());
        assert_eq!(state(&launcher), Downloading);
        launcher.handle(Event::Paused { app: app(), download: None });
        launcher.handle(end(CANCELLED));
        assert_eq!(state(&launcher), Available);
        // Nothing arrived: the card offers the install again, not a download to resume (#576).
        launcher.handle(downloading());
        launcher.handle(Event::Paused { app: app(), download: None });
        launcher.handle(end(NOTHING_DOWNLOADED));
        assert_eq!(state(&launcher), Available);
        launcher.handle(downloading());
        launcher.handle(Event::Progress { app: app(), phase: JobPhase::Installing });
        assert_eq!(state(&launcher), Installing);
        launcher.handle(Event::Detected {
            app: app(),
            installed: Some(artcraft_launcher_core::Installed {
                version: None,
                source: artcraft_launcher_core::InstallSource::Msi,
                location: String::new(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            }),
        });
        launcher.handle(Event::JobFinished { app: app(), result: Ok(String::new()) });
        assert_eq!(state(&launcher), Ready);
        assert_eq!(launcher.entry(id).unwrap().transfer_progress(), None);
    }

    /// A running app in the launcher, with an install that stopped because of it.
    fn blocked(launcher: &mut LauncherUi, id: &str) {
        launcher.handle(Event::Detected {
            app: id.to_owned(),
            installed: Some(artcraft_launcher_core::Installed {
                version: None,
                source: artcraft_launcher_core::InstallSource::Launcher,
                location: format!("/apps/{id}"),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            }),
        });
        launcher.handle(Event::JobFinished { app: id.to_owned(), result: Err(artcraft_launcher_core::protocol::APP_RUNNING.into()) });
    }

    fn quit_finished(id: &str, forced: bool, ended: bool) -> Event {
        Event::QuitFinished { app: id.to_owned(), forced, result: if ended { Ok(true) } else { Err("it is still running".into()) } }
    }

    #[test]
    fn an_app_that_stays_open_is_only_forced_and_updated_when_asked() {
        let id = "photocraft";
        let (mut launcher, sent, ctx) = launcher();
        // The first frame only loads the fonts.
        frame(&mut launcher, &ctx, 0.0);
        blocked(&mut launcher, id);
        frame(&mut launcher, &ctx, 1.0);
        let Some(Dialog::AppRunning { install, .. }) = launcher.dialog.take() else { panic!("offers to quit the app") };

        // It stays open while Settings is on screen: the question waits for Settings to close.
        launcher.install_after_quit.insert(id.to_owned(), install.clone());
        launcher.dialog = Some(Dialog::Settings);
        launcher.handle(quit_finished(id, false, false));
        frame(&mut launcher, &ctx, 2.0);
        assert!(matches!(launcher.dialog, Some(Dialog::Settings)));
        launcher.dialog = None;
        frame(&mut launcher, &ctx, 3.0);
        assert!(matches!(&launcher.dialog, Some(Dialog::NotResponding { install: Some(waiting), .. }) if *waiting == install));

        // Dismissed there, the update is dropped: a later plain Quit doesn't start it.
        launcher.dialog = None;
        launcher.handle(quit_finished(id, false, true));
        frame(&mut launcher, &ctx, 4.0);
        assert_eq!(installs(&sent), 0);
    }

    #[test]
    fn discarding_or_uninstalling_drops_the_install_that_waits_for_quit() {
        let app = || "photocraft".to_owned();
        for (command, expected) in [(None, 1), (Some(Command::Cancel { app: app() }), 0), (Some(Command::Uninstall { app: app() }), 0)] {
            let (mut launcher, sent, ctx) = launcher();
            blocked(&mut launcher, &app());
            launcher.install_after_quit.insert(app(), Command::Install { app: app() });
            let case = format!("{command:?}");
            if let Some(command) = command {
                launcher.act_command(command);
            }
            launcher.handle(quit_finished(&app(), false, true));
            frame(&mut launcher, &ctx, 1.0);
            assert_eq!(installs(&sent), expected, "{case}");
        }
    }

    /// Accepting the offer asks the app again, so "Quit anyway" never follows while that is under way.
    #[test]
    fn each_app_has_one_question_at_most() {
        let id = "photocraft";
        let (mut launcher, _, ctx) = launcher();
        // The first frame only loads the fonts.
        frame(&mut launcher, &ctx, 0.0);
        blocked(&mut launcher, id);
        frame(&mut launcher, &ctx, 1.0);
        blocked(&mut launcher, id);
        blocked(&mut launcher, "lightcraft");
        launcher.handle(quit_finished(id, false, false));
        assert!(matches!(&launcher.dialog, Some(Dialog::AppRunning { app, .. }) if app == id));
        assert!(matches!(launcher.quit_prompts.make_contiguous(), [Dialog::AppRunning { app, .. }] if app == "lightcraft"));
    }

    /// The quit can be refused just before the launcher hears that the app is gone.
    #[test]
    fn a_quit_question_closes_when_the_app_is_gone() {
        let id = "photocraft";
        let (mut launcher, _, ctx) = launcher();
        // The first frame only loads the fonts.
        frame(&mut launcher, &ctx, 0.0);
        blocked(&mut launcher, id);
        let Some(Dialog::AppRunning { install, .. }) = launcher.quit_prompts.pop_front() else { panic!("offers to quit the app") };
        launcher.install_after_quit.insert(id.to_owned(), install);
        launcher.handle(quit_finished(id, false, false));
        frame(&mut launcher, &ctx, 1.0);
        assert!(matches!(launcher.dialog, Some(Dialog::NotResponding { .. })));
        launcher.handle(Event::Detected { app: id.to_owned(), installed: None });
        frame(&mut launcher, &ctx, 2.0);
        assert!(launcher.dialog.is_none());
    }

    /// Two apps wait at once, and each goes on with what was asked for it: here an update, and a
    /// version picked by name.
    #[test]
    fn each_app_goes_on_with_its_own_install_after_quit() {
        let (mut launcher, sent, ctx) = launcher();
        launcher.install_chosen("lightcraft", "v0.1.0".into(), None);
        for id in ["photocraft", "lightcraft"] {
            blocked(&mut launcher, id);
        }
        frame(&mut launcher, &ctx, 1.0);
        sent.borrow_mut().clear();
        let prompts = launcher.dialog.take().into_iter().chain(std::mem::take(&mut launcher.quit_prompts));
        for prompt in prompts {
            let Dialog::AppRunning { app, install } = prompt else { panic!("offers to quit the app") };
            launcher.install_after_quit.insert(app, install);
        }
        // Another version is looked at while each app quits. The update installs that one, so it
        // becomes the choice; the version picked by name stays the choice.
        let looked_at = artcraft_launcher_core::protocol::VersionTrack::Pinned("v0.2.0".into());
        for id in ["photocraft", "lightcraft"] {
            launcher.version_preview = Some((id.into(), looked_at.clone()));
            launcher.handle(quit_finished(id, false, true));
        }
        assert_eq!(launcher.settings.versions.get("photocraft"), Some(&looked_at));
        assert_eq!(launcher.settings.versions.get("lightcraft"), None);
        // No frame is drawn: the window may be hidden in the tray by now.
        assert!(sent.borrow().iter().any(|c| matches!(c, Command::Install { app } if app == "photocraft")));
        assert!(sent.borrow().iter().any(|c| matches!(c, Command::InstallChosen { app, tag, .. } if app == "lightcraft" && tag == "v0.1.0")));
    }

    /// Uninstall and Move are refused for a running app too; neither may lead to an update.
    #[test]
    fn a_refused_uninstall_does_not_offer_an_update() {
        let (mut launcher, _, ctx) = launcher();
        // The first frame only loads the fonts.
        frame(&mut launcher, &ctx, 0.0);
        launcher.handle(Event::JobFinished { app: "photocraft".into(), result: Err("PhotoCraft is running. Quit it, then try again.".into()) });
        frame(&mut launcher, &ctx, 1.0);
        assert!(launcher.dialog.is_none());
    }

    /// One `run_ui` pass at a chosen input time, exactly like the native shell's callback order.
    /// The suite's answer to Use in all apps reaches the settings with no window drawn, so a
    /// window closed to the tray before the answer does not leave the theme from before.
    #[test]
    fn a_use_in_all_apps_answer_is_taken_with_no_window() {
        use crate::theme_suite::{Scope, ThemeSource};
        let (mut launcher, _, ctx) = launcher();
        launcher.settings.theme_source = ThemeSource::Legacy;
        let Some(own) = crate::theme_suite::own_theme(crate::theme::Palette::ArtCraft) else { panic!("the ArtCraft theme does not parse") };
        launcher.suite.set_draft(crate::theme_draft::copy_named(own, "Moss"));
        assert_eq!(launcher.suite.save(Scope::AllApps), Ok(()));
        launcher.logic(&ctx, &mut NoHost);
        assert_eq!(launcher.settings.theme_source, ThemeSource::Suite);
        assert_eq!(launcher.settings.suite_handoff, None, "nothing is left for the next start");
    }

    fn frame(launcher: &mut LauncherUi, ctx: &egui::Context, time: f64) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 900.0))),
            time: Some(time),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| launcher.ui(ui, &mut NoHost));
        // This logic-only harness has no renderer to receive texture uploads.
        output.textures_delta.clear();
    }

    /// Counts the `Install` commands in `sent`, ignoring every other command.
    fn installs(sent: &RefCell<Vec<Command>>) -> usize {
        sent.borrow().iter().filter(|command| matches!(command, Command::Install { .. })).count()
    }

    #[test]
    fn catalog_event_adds_entries_in_suite_order_and_keeps_current_state() {
        let (mut ui, sent, _) = launcher();
        let id = ui.entries[0].app.id;
        std::sync::Arc::make_mut(&mut ui.entries[0]).detected = true;
        ui.entries.pop();
        ui.entries.reverse();
        assert!(ui.handle(Event::CatalogUpdated));
        assert_eq!(
            ui.entries.iter().map(|e| e.app.id).collect::<Vec<_>>(),
            artcraft_launcher_core::hosted_catalog::apps().iter().map(|a| a.id).collect::<Vec<_>>()
        );
        assert!(ui.entry(id).unwrap().detected);
        assert_eq!(sent.borrow().as_slice(), &[Command::Detect]);
    }

    #[test]
    fn catalog_event_syncs_nightly_entries_and_requests_refresh_after_in_flight_check() {
        struct NightlySpy {
            sent: Rc<RefCell<Vec<Command>>>,
            events: Rc<RefCell<Vec<Event>>>,
            clock: Rc<RefCell<i64>>,
        }
        impl Backend for NightlySpy {
            fn send(&mut self, command: Command) {
                self.sent.borrow_mut().push(command);
            }
            fn poll(&mut self) -> Vec<Event> {
                std::mem::take(&mut *self.events.borrow_mut())
            }
            fn capabilities(&self) -> Capabilities {
                Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
            }
            fn platform(&self) -> Option<Platform> {
                Some(Platform { os: artcraft_launcher_core::Os::Linux, arch: artcraft_launcher_core::Arch::X64 })
            }
            fn now(&self) -> i64 {
                *self.clock.borrow()
            }
        }
        struct HostSpy {
            stable_sent: Rc<RefCell<Vec<Command>>>,
            nightly_sent: Rc<RefCell<Vec<Command>>>,
            nightly_events: Rc<RefCell<Vec<Event>>>,
            nightly_clock: Rc<RefCell<i64>>,
        }
        impl Backend for HostSpy {
            fn send(&mut self, command: Command) {
                self.stable_sent.borrow_mut().push(command);
            }
            fn poll(&mut self) -> Vec<Event> {
                Vec::new()
            }
            fn capabilities(&self) -> Capabilities {
                Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
            }
            fn platform(&self) -> Option<Platform> {
                Some(Platform { os: artcraft_launcher_core::Os::Linux, arch: artcraft_launcher_core::Arch::X64 })
            }
            fn nightly_context(&self) -> Option<Box<dyn Backend>> {
                Some(Box::new(NightlySpy { sent: self.nightly_sent.clone(), events: self.nightly_events.clone(), clock: self.nightly_clock.clone() }))
            }
            fn now(&self) -> i64 {
                *self.nightly_clock.borrow()
            }
        }

        let stable_sent = Rc::new(RefCell::new(Vec::new()));
        let nightly_sent = Rc::new(RefCell::new(Vec::new()));
        let nightly_events = Rc::new(RefCell::new(Vec::new()));
        let nightly_clock = Rc::new(RefCell::new(1_000_000));
        let ctx = egui::Context::default();
        let mut ui = LauncherUi::new(
            &ctx,
            Box::new(HostSpy {
                stable_sent,
                nightly_sent: nightly_sent.clone(),
                nightly_events: nightly_events.clone(),
                nightly_clock: nightly_clock.clone(),
            }),
            Settings { nightly_enabled: true, ..Settings::default() },
        );
        let expected: Vec<&str> = artcraft_launcher_core::hosted_catalog::apps()
            .iter()
            .filter(|a| a.has_separate_nightly_channel() && a.runs_on(artcraft_launcher_core::Os::Linux))
            .map(|a| a.id)
            .collect();
        let kept_id = ui.nightly.entries[0].app.id;
        std::sync::Arc::make_mut(&mut ui.nightly.entries[0]).detected = true;

        // First: catalog updates while a Nightly sweep is already in-flight.
        nightly_events.borrow_mut().push(Event::CheckStarted);
        let _ = ui.nightly.logic(&ui.settings);
        nightly_sent.borrow_mut().clear();

        ui.nightly.entries.pop();
        ui.nightly.entries.reverse();
        assert!(ui.handle(Event::CatalogUpdated));
        assert_eq!(ui.nightly.entries.iter().map(|e| e.app.id).collect::<Vec<_>>(), expected);
        assert!(ui.nightly.entries.iter().find(|e| e.app.id == kept_id).unwrap().detected);
        assert!(nightly_sent.borrow().contains(&Command::Detect));
        assert!(
            !nightly_sent.borrow().iter().any(|c| matches!(c, Command::CheckForUpdates { .. })),
            "must wait until the in-flight Nightly sweep completes before asking again: {:?}",
            nightly_sent.borrow()
        );

        // Once the in-flight sweep ends, Nightly immediately triggers a follow-up check/replay.
        nightly_sent.borrow_mut().clear();
        nightly_events.borrow_mut().push(Event::CheckFinished {
            at: 1_000_000,
            source: artcraft_launcher_core::protocol::Source::Feed,
            rate_limited_until: None,
        });
        let _ = ui.nightly.logic(&ui.settings);
        assert!(
            nightly_sent.borrow().contains(&Command::CheckForUpdates { force: false }),
            "expected follow-up Nightly check after CheckFinished: {:?}",
            nightly_sent.borrow()
        );

        // Second: catalog updates while Nightly appears idle -> Detect and CheckForUpdates fire at once.
        nightly_sent.borrow_mut().clear();
        let added_id = ui.nightly.entries.pop().unwrap().app.id;
        assert!(ui.handle(Event::CatalogUpdated));
        assert_eq!(ui.nightly.entries.iter().map(|e| e.app.id).collect::<Vec<_>>(), expected);
        assert!(nightly_sent.borrow().contains(&Command::Detect));
        assert!(nightly_sent.borrow().contains(&Command::CheckForUpdates { force: false }));

        // Third: a replayed cached Latest(Found) without a check status must NOT cancel the
        // bounded follow-up after an earlier pre-catalog sweep ends; and if that sweep ends with a
        // catalog-budget hold, the hold deadline is preserved across the catalog follow-up so the
        // scheduled post-hold sweep still runs once the deadline passes.
        let hold_until = 1_000_300;
        nightly_sent.borrow_mut().clear();
        nightly_events.borrow_mut().extend([
            Event::Latest {
                app: added_id.into(),
                latest: LatestRelease::Found(artcraft_launcher_core::Release {
                    tag: "v0.1.0-nightly.1".into(),
                    name: "v0.1.0-nightly.1".into(),
                    version: artcraft_launcher_core::version::parse("0.1.0-nightly.1"),
                    notes: String::new(),
                    published_at: None,
                    prerelease: true,
                    assets: Vec::new(),
                    html_url: String::new(),
                }),
                from: artcraft_launcher_core::protocol::Origin::ArtCraftApi,
            },
            Event::NightlyStatus {
                app: kept_id.into(),
                status: artcraft_launcher_core::protocol::NightlyStatus { attempted_at: Some(1_000_000), ..Default::default() },
            },
            Event::CheckStarted,
            Event::CheckFinished { at: 1_000_000, source: artcraft_launcher_core::protocol::Source::Feed, rate_limited_until: Some(hold_until) },
        ]);
        let _ = ui.nightly.logic(&ui.settings);
        assert!(
            nightly_sent.borrow().contains(&Command::CheckForUpdates { force: false }),
            "expected one follow-up Nightly check even after cached Latest replay: {:?}",
            nightly_sent.borrow()
        );
        // Native honored the hold without emitting CheckStarted/CheckFinished; advancing past the
        // hold deadline must still trigger the scheduled post-hold sweep, and a subsequent
        // CheckFinished must not loop.
        nightly_sent.borrow_mut().clear();
        *nightly_clock.borrow_mut() = hold_until;
        let _ = ui.nightly.logic(&ui.settings);
        assert!(
            nightly_sent.borrow().contains(&Command::CheckForUpdates { force: false }),
            "expected preserved hold deadline to fire once elapsed: {:?}",
            nightly_sent.borrow()
        );
        nightly_sent.borrow_mut().clear();
        nightly_events.borrow_mut().extend([
            Event::CheckStarted,
            Event::CheckFinished { at: hold_until, source: artcraft_launcher_core::protocol::Source::Feed, rate_limited_until: None },
        ]);
        let _ = ui.nightly.logic(&ui.settings);
        assert!(
            !nightly_sent.borrow().iter().any(|c| matches!(c, Command::CheckForUpdates { .. })),
            "follow-up check must be bounded to one retry: {:?}",
            nightly_sent.borrow()
        );
    }

    /// The last screen order sent to the backend for its download queue.
    fn last_order(sent: &RefCell<Vec<Command>>) -> Option<Vec<String>> {
        sent.borrow().iter().rev().find_map(|command| match command {
            Command::DownloadOrder(order) => Some(order.clone()),
            _ => None,
        })
    }

    #[test]
    /// Hidden apps are left out of the download order, so the backend puts them after the apps on
    /// screen, in suite order.
    fn the_download_order_leaves_out_hidden_apps() {
        let (mut launcher, sent, _ctx) = launcher();
        launcher.settings.hidden.extend(["wordcraft".to_string(), "filmcraft".to_string()]);
        launcher.configure();
        let order = last_order(&sent).expect("an order is sent");
        assert_eq!(order, launcher.visible_ids());
        assert_eq!(order.len(), launcher.entries.len() - 2);
        assert!(!order.iter().any(|id| id == "wordcraft" || id == "filmcraft"), "{order:?}");
    }

    #[test]
    /// Apps a search hides are left out of the download order, and come back once it is cleared.
    fn the_download_order_follows_the_search() {
        let (mut launcher, sent, _ctx) = launcher();
        launcher.search = "photocraft".into();
        launcher.configure();
        assert_eq!(last_order(&sent).expect("an order is sent"), ["photocraft"]);
        launcher.search.clear();
        launcher.configure();
        assert_eq!(last_order(&sent).expect("an order is sent"), launcher.visible_ids());
        assert_eq!(launcher.visible_ids().len(), launcher.entries.len());
    }

    #[test]
    /// Cached visible ids stay equal to fresh `visible_ids()` across search, sort, pin, hide, and
    /// entry-mutation changes while reusing the cached slice when inputs are unchanged.
    fn cached_visible_ids_tracks_filter_sort_and_entry_changes() {
        let (mut launcher, _sent, _ctx) = launcher();
        assert_eq!(launcher.cached_visible_ids().to_vec(), launcher.visible_ids());

        // Pinning and sorting invalidate the cache immediately.
        launcher.settings.pin_app("wordcraft");
        assert_eq!(launcher.cached_visible_ids().to_vec(), launcher.visible_ids());
        assert_eq!(launcher.cached_visible_ids().first().copied(), Some("wordcraft"));

        launcher.settings.sort = SortKey::Name;
        launcher.settings.sort_descending = true;
        assert_eq!(launcher.cached_visible_ids().to_vec(), launcher.visible_ids());

        // Search and hiding invalidate the cache.
        launcher.search = "photo".into();
        assert_eq!(launcher.cached_visible_ids().to_vec(), launcher.visible_ids());
        launcher.search.clear();
        launcher.settings.hidden.insert("photocraft".into());
        assert_eq!(launcher.cached_visible_ids().to_vec(), launcher.visible_ids());
        assert!(!launcher.cached_visible_ids().contains(&"photocraft"));

        // Entry mutations via backend events invalidate the cache (`entries_rev`).
        launcher.settings.hidden.clear();
        launcher.settings.filter = Filter::Installed;
        assert!(launcher.cached_visible_ids().is_empty());
        launcher.handle(Event::Detected {
            app: "photocraft".into(),
            installed: Some(artcraft_launcher_core::Installed {
                version: artcraft_launcher_core::version::parse("1.0.0"),
                source: artcraft_launcher_core::InstallSource::Launcher,
                location: "/apps/photocraft".into(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            }),
        });
        assert_eq!(launcher.cached_visible_ids().to_vec(), launcher.visible_ids());
        assert_eq!(launcher.cached_visible_ids(), &["photocraft"]);
    }

    #[test]
    /// The number of downloads allowed at once reaches the backend, and settings saved before it
    /// existed allow one.
    fn simultaneous_downloads_reach_the_backend() {
        let old: Settings = serde_json::from_str(r#"{"prereleases":true}"#).unwrap();
        assert_eq!(old.simultaneous_downloads, 1);
        let (mut launcher, sent, _ctx) = launcher();
        launcher.settings.simultaneous_downloads = 3;
        launcher.configure();
        let configured = sent.borrow().iter().rev().find_map(|command| match command {
            Command::Configure(options) => Some(options.simultaneous_downloads),
            _ => None,
        });
        assert_eq!(configured, Some(3));
        launcher.settings.simultaneous_downloads = 0;
        launcher.configure();
        let configured = sent.borrow().iter().rev().find_map(|command| match command {
            Command::Configure(options) => Some(options.simultaneous_downloads),
            _ => None,
        });
        assert_eq!(configured, Some(0), "no limit is sent as 0");
    }

    /// A CJK preference is drawable only while that language's own face is installed: having the
    /// system font cached, or another script's face installed, is not enough.
    #[test]
    fn a_cjk_language_is_drawn_only_with_its_own_installed_face() {
        use crate::i18n::Lang;
        assert_eq!(drawable_lang("zh-CN", None), Lang::EN);
        assert_eq!(drawable_lang("zh-CN", Some(Lang::ZH_CN)), Lang::ZH_CN);
        assert_eq!(drawable_lang("zh-CN", Some(Lang::JA)), Lang::EN);
        assert_eq!(drawable_lang("ja", Some(Lang::ZH_CN)), Lang::EN);
        assert_eq!(drawable_lang("ja", Some(Lang::JA)), Lang::JA);
        assert_eq!(drawable_lang("fr", Some(Lang::ZH_CN)), Lang::FR);
    }

    #[test]
    /// Two controls queueing the same command in one pass are two gestures and must both reach the
    /// backend.
    fn two_distinct_intents_with_the_same_command_are_both_delivered() {
        let (mut launcher, sent, _ctx) = launcher();
        launcher.frame = Some(1);
        // Two different controls in one pass can ask for the same command (the card's Update and
        // the banner's Update, say). Their payload is equal, but they are not one gesture.
        launcher.act_command(Command::Install { app: "photocraft".into() });
        launcher.act_command(Command::Install { app: "photocraft".into() });
        launcher.flush_actions();
        assert_eq!(installs(&sent), 2, "both intents must reach the backend: {:?}", sent.borrow());
    }

    #[test]
    /// A later pass within one visible frame may add genuinely different actions without losing the
    /// earlier one.
    fn distinct_actions_in_a_later_pass_are_both_delivered() {
        let (mut launcher, sent, _ctx) = launcher();
        launcher.frame = Some(1);
        launcher.act_command(Command::Install { app: "photocraft".into() });
        launcher.flush_actions();
        // A second pass that finds two genuinely different actions must not lose either.
        launcher.act_command(Command::Install { app: "filmcraft".into() });
        launcher.act_command(Command::Cancel { app: "lightcraft".into() });
        launcher.flush_actions();
        assert_eq!(
            *sent.borrow(),
            [
                Command::Install { app: "photocraft".into() },
                Command::Install { app: "filmcraft".into() },
                Command::Cancel { app: "lightcraft".into() },
            ]
        );
    }

    #[test]
    /// A discarded second pass over the same gesture sends nothing, while the next visible frame
    /// accepts it again.
    fn a_repeated_pass_sends_nothing_but_a_new_frame_sends_again() {
        let (mut launcher, sent, _ctx) = launcher();
        launcher.frame = Some(1);
        launcher.act_command(Command::Install { app: "photocraft".into() });
        launcher.flush_actions();
        // The discarded second pass redraws the same clicked widget.
        launcher.act_command(Command::Install { app: "photocraft".into() });
        launcher.flush_actions();
        assert_eq!(installs(&sent), 1, "a second pass over the same gesture must not repeat it: {:?}", sent.borrow());
        // The next visible frame is a new gesture.
        launcher.frame = Some(2);
        launcher.flushed.clear();
        launcher.act_command(Command::Install { app: "photocraft".into() });
        launcher.flush_actions();
        assert_eq!(installs(&sent), 2, "the next frame must accept the action again: {:?}", sent.borrow());
    }

    #[test]
    /// A launch increments the persisted counter and sends one `Launch` per visible frame, not per
    /// pass.
    fn a_launch_count_is_incremented_once_per_visible_frame() {
        let (mut launcher, sent, _ctx) = launcher();
        launcher.frame = Some(1);
        launcher.act(UiAction::Launch("photocraft".into()));
        launcher.flush_actions();
        launcher.act(UiAction::Launch("photocraft".into()));
        launcher.flush_actions();
        assert_eq!(launcher.settings.launches.get("photocraft"), Some(&1));
        let launches = sent.borrow().iter().filter(|command| matches!(command, Command::Launch { .. })).count();
        assert_eq!(launches, 1, "one gesture, one launch command: {:?}", sent.borrow());
    }

    #[test]
    /// Opening the Nightly copy counts as opening the app, so "Frequently used" follows it.
    fn a_nightly_launch_counts_as_an_opening() {
        let (mut launcher, _sent, _ctx) = launcher();
        launcher.frame = Some(1);
        launcher.act(UiAction::NightlyCommand(Command::Launch { app: "photocraft".into(), args: Vec::new() }));
        launcher.act(UiAction::NightlyCommand(Command::Reveal { app: "photocraft".into() }));
        launcher.flush_actions();
        assert_eq!(launcher.settings.launches.get("photocraft"), Some(&1), "only the launch counts");
    }

    #[test]
    /// The font-gate pass flushes an action queued before it exactly once, and the following pass
    /// does not repeat it.
    fn a_pending_action_survives_the_fonts_ready_early_return_exactly_once() {
        let (mut launcher, sent, ctx) = launcher();
        // `new` installed the fonts but the first pass cannot draw with them yet.
        assert!(!launcher.fonts_ready);
        launcher.act_command(Command::Install { app: "photocraft".into() });
        frame(&mut launcher, &ctx, 0.0);
        assert_eq!(installs(&sent), 1, "the early return must flush what was already pending: {:?}", sent.borrow());
        frame(&mut launcher, &ctx, 0.25);
        assert_eq!(installs(&sent), 1, "the following pass must not repeat it: {:?}", sent.borrow());
    }

    #[test]
    /// The font-gate pass draws no content, so a timing of it is not named after a page.
    fn the_font_gate_pass_draws_nothing() {
        let (mut launcher, _sent, ctx) = launcher();
        frame(&mut launcher, &ctx, 0.0);
        assert_eq!(launcher.drawn(), Drawn::Nothing, "the gate returns before any content");
        frame(&mut launcher, &ctx, 0.25);
        assert_ne!(launcher.drawn(), Drawn::Nothing, "the pass after it draws a page");
    }

    #[test]
    /// A toast raised through the UI is queued once even when the same visible frame is drawn twice.
    fn a_ui_toast_is_shown_once_across_passes() {
        let (mut launcher, _sent, _ctx) = launcher();
        launcher.frame = Some(1);
        launcher.toast_from_ui("Finished", false);
        launcher.flush_actions();
        launcher.toast_from_ui("Finished", false);
        launcher.flush_actions();
        assert_eq!(launcher.pending_toasts.len(), 1, "a repeated pass must not queue the toast twice");
    }

    #[test]
    /// A toast made while no UI ran starts its expiry on the first pass that draws it, not at the
    /// older logic time.
    fn a_hidden_result_gets_its_expiry_from_the_pass_that_shows_it() {
        let (mut launcher, _sent, ctx) = launcher();
        // The fonts gate pass draws nothing and shows no toast.
        frame(&mut launcher, &ctx, 0.0);
        // A job finished while the window was hidden, when `logic`'s input time was old (0).
        launcher.toast("PhotoCraft updated", false);
        frame(&mut launcher, &ctx, 1000.0);
        let toast = launcher.toasts.first().expect("the first drawing pass shows the pending toast");
        assert_eq!(toast.until, 1004.5, "expiry must be relative to the drawing pass, not the old logic time");
        // Past the stale (0 + 4.5) deadline this would already be gone; it is still fresh at 1000.
        frame(&mut launcher, &ctx, 1004.6);
        assert!(launcher.toasts.is_empty(), "the toast goes at its real expiry");
    }

    #[test]
    /// An active toast wakes the window when it expires instead of polling every quarter-second.
    fn active_toast_schedules_redraw_at_expiry_not_polling() {
        let (mut launcher, _sent, ctx) = launcher();
        ctx.loaders().image.lock().retain(|loader| loader.id() != egui_extras::loaders::image_loader::ImageCrateLoader::ID);
        launcher.started = true;
        let run = |launcher: &mut LauncherUi, time: f64| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 900.0))),
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| launcher.ui(ui, &mut NoHost));
            output.textures_delta.clear();
            output.viewport_output.get(&egui::ViewportId::ROOT).map_or(Duration::MAX, |v| v.repaint_delay)
        };
        for time in [0.0, 0.1, 0.2, 0.3, 0.4] {
            run(&mut launcher, time);
        }
        launcher.toast("PhotoCraft updated", false);
        let mut delay = Duration::MAX;
        for time in [1.0, 1.1, 1.2, 1.3, 1.4, 1.5] {
            delay = run(&mut launcher, time);
        }
        assert!(delay > Duration::from_secs(1), "active toast should wait until expiry, not poll every {delay:?}");
        assert!(delay < Duration::from_secs(5), "active toast must still wake to expire: {delay:?}");
        run(&mut launcher, 6.0);
        assert!(launcher.toasts.is_empty(), "the toast should disappear once its expiry passes");
    }

    #[test]
    /// Moving to a new window preserves a queued toast that has not yet been shown.
    fn attaching_a_window_keeps_messages_still_waiting_to_be_shown() {
        let (mut launcher, _sent, ctx) = launcher();
        launcher.toast("PhotoCraft updated", false);
        launcher.attach(&ctx);
        assert_eq!(launcher.pending_toasts.len(), 1, "a message from logic is not tied to the old window");
    }

    #[test]
    /// Moving to a new window (reopening from tray on Wayland) drops per-context font previews,
    /// watches, clocks, and extension thumbnail textures so the new context reloads them cleanly.
    fn attaching_a_window_resets_fonts_and_extensions_context_state() {
        let (mut launcher, _sent, ctx1) = launcher();
        launcher.flags.extensions = true;
        launcher.extensions.seed_context_state_for_test(&ctx1);
        #[cfg(not(target_arch = "wasm32"))]
        launcher.fonts.seed_context_state_for_test(&ctx1);

        let ctx2 = egui::Context::default();
        launcher.attach(&ctx2);

        assert!(!launcher.extensions.has_context_state_for_test(), "extension textures and stage timer must reset for the new context");
        #[cfg(not(target_arch = "wasm32"))]
        assert!(!launcher.fonts.has_context_state_for_test(), "font previews, watch, and clock must reset for the new context");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    /// A Theme changes only colours: it keeps the font stack, so the Fonts page's preview faces
    /// stay registered instead of loading again.
    fn a_theme_change_keeps_the_font_previews() {
        let (mut launcher, _sent, ctx) = launcher();
        // The first pass stops at the font gate, before it applies a theme.
        frame(&mut launcher, &ctx, 0.0);
        frame(&mut launcher, &ctx, 0.1);
        let first = launcher.applied_theme;
        assert!(first.is_some(), "the first theme was never applied");
        launcher.fonts.seed_context_state_for_test(&ctx);
        assert!(launcher.fonts.has_preview_registrations_for_test());
        launcher.settings.theme_source = crate::theme_suite::ThemeSource::Legacy;
        frame(&mut launcher, &ctx, 0.2);
        assert!(launcher.applied_theme != first, "the Theme change was never applied");
        assert!(launcher.fonts.has_preview_registrations_for_test(), "a Theme change dropped the font previews");
    }

    /// A UI driven through the real toolbar → Settings → language picker path, with the test-only
    /// font seam, so the selected frame and the single font-gate pass can be inspected exactly.
    fn cjk_picker_harness() -> Harness<'static, Option<LauncherUi>> {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut backend = Some(Recorder { sent });
        let settings = Settings { language: "en".into(), notify: false, ..Settings::default() };
        Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1180.0, 900.0))
            .with_theme(egui::Theme::Dark)
            .allow_missing_glyphs()
            .build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    if state.is_none()
                        && let Some(backend) = backend.take()
                    {
                        *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), settings.clone()));
                    }
                    if let Some(launcher) = state.as_mut() {
                        launcher.logic(&ui.ctx().clone(), &mut NoHost);
                        // The strict policy covers drawing passes only: translation is what asks the
                        // fonts for glyphs. Logic may set the current language ahead of the gate, but
                        // it draws nothing.
                        let _strict = crate::i18n::StrictCjkDrawing::on(launcher.cjk_font);
                        launcher.ui(ui, &mut NoHost);
                    }
                },
                None,
            )
    }

    /// Opens Settings and its language combo through visible labels, leaving the picker open for a
    /// selection.
    fn open_language_picker(h: &mut Harness<'static, Option<LauncherUi>>) {
        use egui_kittest::kittest::Queryable;
        h.get_by_label("Settings").click();
        h.run_steps(3);
        h.get_by_value("English").click();
        h.run_steps(2);
    }

    /// Clicks Simplified Chinese and checks the very frame that records it: the frame must still
    /// draw English and must not have installed a CJK face yet.
    fn select_chinese_in_its_settings_frame(h: &mut Harness<'static, Option<LauncherUi>>) {
        use crate::i18n::Lang;
        use egui_kittest::kittest::Queryable;
        h.get_by_label("Simplified Chinese").click_accesskit();
        for _ in 0..4 {
            h.step();
            let launcher = h.state().as_ref().expect("harness state");
            if launcher.settings.language == "zh-CN" {
                assert_eq!(crate::i18n::current(), Lang::EN, "the selection frame must still draw English");
                assert_eq!(launcher.cjk_font, None, "the selection frame must not install a face yet");
                assert!(!crate::i18n::drew_cjk(), "the selection frame must not draw CJK text");
                return;
            }
        }
        panic!("the picker click must select Simplified Chinese");
    }

    /// Selecting Simplified Chinese must keep the selection frame itself in English: its face is
    /// installed at the next pass's font gate, and drawing the chosen language before then asks
    /// the bundled (CJK-free) fonts for Chinese glyphs. The old `effective_lang` selector sets the
    /// current language to Chinese inside this frame and fails the strict policy.
    #[test]
    fn selecting_chinese_keeps_the_selection_frame_english_until_the_font_gate() {
        use crate::i18n::Lang;
        use egui_kittest::kittest::Queryable;

        // Available: the system "has" a Chinese face. The seam's face is the real bundled Inter,
        // which has no CJK glyphs, so the gate can install a face without faking coverage.
        {
            let _fonts = crate::theme::CjkFontOverride::available(Lang::ZH_CN);
            let mut h = cjk_picker_harness();
            h.run_steps(8);
            open_language_picker(&mut h);
            select_chinese_in_its_settings_frame(&mut h);
            let marker = crate::theme::cjk_font(Lang::ZH_CN).expect("the seam answers with the bundled face");
            let inter: &[u8] = include_bytes!("../../../assets/fonts/Inter-Variable.ttf");
            assert_eq!(marker.bytes(), inter, "the available marker must be the real Inter face, not a CJK face");

            // The gate pass installs the face and draws nothing; the runtime discards it and runs the frame's
            // second pass with the face in place, so the frame on screen is Chinese.
            h.step();
            {
                let launcher = h.state().as_ref().expect("harness state");
                assert_eq!(launcher.cjk_font, Some(Lang::ZH_CN), "the gate must install the face");
            }
            assert_eq!(crate::i18n::current(), Lang::ZH_CN, "the frame that installs the face draws with it");
        }

        // Unavailable: no face at all, so every frame stays English and the gate installs nothing.
        {
            let _fonts = crate::theme::CjkFontOverride::unavailable(Lang::ZH_CN);
            let mut h = cjk_picker_harness();
            h.run_steps(8);
            open_language_picker(&mut h);
            select_chinese_in_its_settings_frame(&mut h);
            h.run_steps(3);
            {
                let launcher = h.state().as_ref().expect("harness state");
                assert_eq!(crate::i18n::current(), Lang::EN, "without a face, frames stay English");
                assert_eq!(launcher.cjk_font, None, "without a face, the gate installs nothing");
            }
            h.get_by_label_contains("No font for this language was found");
        }
    }

    /// The strict policy the regression relies on really rejects CJK text without its face.
    #[test]
    #[should_panic(expected = "strict CJK drawing policy")]
    fn strict_drawing_policy_rejects_cjk_text_without_its_installed_face() {
        use crate::i18n::Lang;
        let _guard = crate::i18n::StrictCjkDrawing::on(None);
        let _ = crate::i18n::tr(Lang::ZH_CN, "Settings");
    }

    const NOW: i64 = 1_791_500_000;
    const EVERY: i64 = 24 * 60 * 60;

    #[test]
    fn a_check_is_due_after_its_interval() {
        assert!(update_check_due(None, NOW, EVERY));
        assert!(!update_check_due(Some(NOW - EVERY + 1), NOW, EVERY));
        assert!(update_check_due(Some(NOW - EVERY), NOW, EVERY));
    }

    #[test]
    fn a_saved_time_in_the_future_or_at_i64_min_never_postpones_a_check() {
        // A clock that ran fast and was later corrected, or an edited `app.ron` (#774): the
        // launcher would sit in the tray for weeks; `i64::MIN` panicked the subtraction.
        assert!(update_check_due(Some(NOW + 60), NOW, EVERY));
        assert!(update_check_due(Some(i64::MAX), NOW, EVERY));
        assert!(update_check_due(Some(i64::MIN), NOW, EVERY));
    }
    #[test]
    fn shared_selection_declined_consent_never_activates_a_new_destination() {
        let (mut refused, _, _) = launcher();
        refused.pending.push(UiAction::NightlyConsent(false));
        refused.flush_actions();
        assert!(!refused.settings.nightly_enabled && !refused.nightly.active);
        let (mut accepted, _, _) = launcher();
        accepted.pending.push(UiAction::NightlyConsent(true));
        accepted.flush_actions();
        assert!(accepted.settings.nightly_enabled && accepted.nightly.active);
        let (mut retained, _, _) = launcher();
        retained.nightly.active = true;
        retained.pending.push(UiAction::NightlyConsent(false));
        retained.flush_actions();
        assert!(!retained.settings.nightly_enabled && retained.nightly.active, "OFF must not force an already open management destination away");
    }

    #[test]
    /// An official app with no stable release stays hidden from the Stable list and download order
    /// both while Developer Builds are off and after Developer Builds are enabled.
    fn nightly_only_app_is_hidden_from_stable_even_when_developer_builds_are_enabled() {
        let (mut ui, sent, _ctx) = launcher();
        ui.handle(Event::Latest {
            app: "soundcraft".into(),
            latest: LatestRelease::None,
            from: artcraft_launcher_core::protocol::Origin::ArtCraftApi,
        });
        assert!(!ui.settings.nightly_enabled);
        assert!(!ui.visible_ids().contains(&"soundcraft"), "nightly-only app should be hidden while Developer Builds are off");
        ui.configure();
        let order = last_order(&sent).expect("an order is sent");
        assert!(!order.iter().any(|id| id == "soundcraft"), "nightly-only app should be left out of download order: {order:?}");

        ui.settings.nightly_enabled = true;
        assert!(!ui.visible_ids().contains(&"soundcraft"), "nightly-only app should stay hidden from Stable when Developer Builds are enabled");
        ui.configure();
        let order = last_order(&sent).expect("an order is sent");
        assert!(!order.iter().any(|id| id == "soundcraft"), "nightly-only app should stay out of Stable download order: {order:?}");
    }

    #[test]
    /// Apps stay visible while unchecked, when offline/errored, when already installed on Stable,
    /// or when they are community apps without a separate Nightly channel.
    fn nightly_only_app_stays_visible_when_unchecked_offline_installed_or_community() {
        let (mut ui, _sent, _ctx) = launcher();
        assert!(!ui.settings.nightly_enabled);

        // Unchecked (latest == None) stays visible.
        assert!(ui.visible_ids().contains(&"soundcraft"));

        // Offline / failed check stays visible.
        ui.handle(Event::Latest {
            app: "soundcraft".into(),
            latest: LatestRelease::Failed("offline".into()),
            from: artcraft_launcher_core::protocol::Origin::GitHub,
        });
        assert!(ui.visible_ids().contains(&"soundcraft"));

        // Confirmed no stable release, but already installed on Stable -> stays visible.
        ui.handle(Event::Detected {
            app: "soundcraft".into(),
            installed: Some(artcraft_launcher_core::Installed {
                version: artcraft_launcher_core::version::parse("0.1.0"),
                source: artcraft_launcher_core::InstallSource::Launcher,
                location: String::new(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            }),
        });
        ui.handle(Event::Latest {
            app: "soundcraft".into(),
            latest: LatestRelease::None,
            from: artcraft_launcher_core::protocol::Origin::ArtCraftApi,
        });
        assert!(ui.visible_ids().contains(&"soundcraft"));

        let local = ui.entry("soundcraft").expect("installed app");
        assert_eq!(crate::card_parts::strip_version(local, &AppStatus::Installed, None), vec![("No stable release".into(), false)]);
        assert_eq!(local.installed_label().as_deref(), Some("0.1.0"));

        // Community app without a separate Nightly channel stays visible as "Coming soon".
        ui.handle(Event::Latest {
            app: "solidcraft".into(),
            latest: LatestRelease::None,
            from: artcraft_launcher_core::protocol::Origin::ArtCraftApi,
        });
        assert!(ui.visible_ids().contains(&"solidcraft"));
    }

    #[test]
    /// Official apps with no stable release display as Nightly-only, while community apps keep
    /// "Coming soon".
    fn nightly_only_status_text_distinguishes_official_from_community() {
        set_current(crate::i18n::Lang::EN);
        let official = AppEntry::new(artcraft_launcher_core::CraftApp::by_id("soundcraft").unwrap());
        let community = AppEntry::new(artcraft_launcher_core::CraftApp::by_id("solidcraft").unwrap());
        assert_eq!(crate::model::entry_status_text(&official, &AppStatus::NoRelease, true), ("Nightly only".into(), crate::model::Tone::Info));
        assert_eq!(crate::model::entry_status_text(&community, &AppStatus::NoRelease, true), ("Coming soon".into(), crate::model::Tone::Faint));
    }

    #[test]
    /// The header search works on the Settings page, and opening a result leaves Settings.
    fn search_from_settings_opens_the_result() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut backend = Some(Recorder { sent });
        let settings = Settings { language: "en".into(), notify: false, ..Settings::default() };
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1180.0, 900.0))
            .allow_missing_glyphs()
            .build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    if state.is_none()
                        && let Some(backend) = backend.take()
                    {
                        *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), settings.clone()));
                    }
                    if let Some(launcher) = state.as_mut() {
                        launcher.logic(&ui.ctx().clone(), &mut NoHost);
                        launcher.ui(ui, &mut NoHost);
                    }
                },
                None,
            );
        h.run_steps(2);
        {
            let launcher = h.state_mut().as_mut().expect("harness state");
            #[cfg(not(target_arch = "wasm32"))]
            launcher.preview_font_library(Vec::new());
            launcher.dialog = Some(Dialog::Settings);
        }
        h.run_steps(2);
        use egui_kittest::kittest::Queryable;
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").focus();
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("craft");
        h.run_steps(2);
        assert!(h.state().as_ref().expect("harness state").search_open, "typing in Settings opens the results");
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        let launcher = h.state().as_ref().expect("harness state");
        assert!(launcher.dialog.is_none(), "a result leaves Settings");
        assert!(launcher.detail.is_some(), "Enter opens the selected app");
    }

    #[test]
    /// An arrow key moves the keyboard focus to the selected search hit once. Tab then moves the
    /// focus on to the next control and the hit does not take it back on the following frames.
    fn tab_moves_focus_off_the_selected_search_hit() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut backend = Some(Recorder { sent });
        let settings = Settings { language: "en".into(), notify: false, ..Settings::default() };
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1180.0, 900.0))
            .allow_missing_glyphs()
            .build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    if state.is_none()
                        && let Some(backend) = backend.take()
                    {
                        *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), settings.clone()));
                    }
                    if let Some(launcher) = state.as_mut() {
                        launcher.logic(&ui.ctx().clone(), &mut NoHost);
                        launcher.ui(ui, &mut NoHost);
                    }
                },
                None,
            );
        h.run_steps(2);
        {
            let launcher = h.state_mut().as_mut().expect("harness state");
            #[cfg(not(target_arch = "wasm32"))]
            launcher.preview_font_library(Vec::new());
            launcher.search = "craft".into();
            launcher.search_open = true;
        }
        h.run_steps(2);
        use egui_kittest::kittest::{By, NodeT, Queryable};
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").focus();
        h.run_steps(2);
        for _ in 0..2 {
            h.key_press(egui::Key::ArrowDown);
            h.run_steps(2);
        }
        assert_eq!(h.state().as_ref().expect("harness state").search_index, 1);
        let focused = h.get(By::new().predicate(|n| n.is_focused()));
        assert_eq!(
            focused.accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::True),
            "the arrow keys focus the selected hit, not the one after it"
        );
        let hit = h.ctx.memory(|m| m.focused()).expect("the arrow key focuses the selected hit");
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        assert_ne!(h.ctx.memory(|m| m.focused()), Some(hit), "Tab must move the focus off the selected hit");
        let tabbed = h.get(By::new().predicate(|n| n.is_focused()));
        assert!(tabbed.accesskit_node().toggled().is_some(), "Tab moves on to the next hit");
        let tabbed = tabbed.accesskit_node().label();
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(2);
        let focused = h.get(By::new().predicate(|n| n.is_focused()));
        assert_eq!(focused.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "focus and selection move together");
        assert_ne!(focused.accesskit_node().label(), tabbed, "an arrow key after Tab moves on from the hit Tab reached");
        h.key_press(egui::Key::ArrowUp);
        h.run_steps(2);
        let third_hit = h.ctx.memory(|m| m.focused()).expect("the third hit has focus");
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        });
        h.step();
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(2);
        assert_eq!(h.ctx.memory(|m| m.focused()), Some(third_hit), "Down continues from the hit Shift+Tab focuses in the same frame");
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(2);
        let last_hit = h.ctx.memory(|m| m.focused()).expect("the fourth hit has focus");
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        assert_ne!(h.ctx.memory(|m| m.focused()), Some(last_hit), "Tab leaves the last search hit");
        assert!(h.state().as_ref().expect("harness state").search_open);
        // Down from a control outside the search is egui's own directional move, not a search step.
        let outside = h.ctx.memory(|m| m.focused());
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(2);
        let focused = h.ctx.memory(|m| m.focused());
        assert_ne!(focused, outside, "the search must leave Down to egui outside the search");
        assert_ne!(focused, Some(last_hit), "Down outside the search must not refocus the selected hit");
        assert_eq!(h.state().as_ref().expect("harness state").search_index, 3, "Down outside the search must not change its selection");
    }

    #[test]
    /// Up and Enter in one frame on a focused search hit open the hit Up selected.
    fn up_and_enter_in_one_frame_open_the_hit_up_selected() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut backend = Some(Recorder { sent });
        let settings = Settings { language: "en".into(), notify: false, ..Settings::default() };
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1180.0, 900.0))
            .allow_missing_glyphs()
            .build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    if state.is_none()
                        && let Some(backend) = backend.take()
                    {
                        *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), settings.clone()));
                    }
                    if let Some(launcher) = state.as_mut() {
                        launcher.logic(&ui.ctx().clone(), &mut NoHost);
                        launcher.ui(ui, &mut NoHost);
                    }
                },
                None,
            );
        h.run_steps(2);
        use egui_kittest::kittest::Queryable;
        let open_search = |h: &mut Harness<'_, Option<LauncherUi>>, downs: usize| {
            {
                let launcher = h.state_mut().as_mut().expect("harness state");
                launcher.detail = None;
                launcher.search = "craft".into();
                launcher.search_open = true;
            }
            h.run_steps(2);
            h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").focus();
            h.run_steps(2);
            for _ in 0..downs {
                h.key_press(egui::Key::ArrowDown);
                h.run_steps(2);
            }
        };
        open_search(&mut h, 1);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        let first = h.state().as_ref().expect("harness state").detail.clone();
        assert!(first.is_some(), "Enter on the first hit opens it");
        open_search(&mut h, 2);
        assert_eq!(h.state().as_ref().expect("harness state").search_index, 1);
        for key in [egui::Key::ArrowUp, egui::Key::Enter] {
            h.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
        }
        h.step();
        h.run_steps(2);
        assert_eq!(h.state().as_ref().expect("harness state").detail, first, "Enter opens the hit Up selected in the same frame");
        open_search(&mut h, 2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        let second = h.state().as_ref().expect("harness state").detail.clone();
        assert!(second.is_some() && second != first, "Enter on the second hit opens it");
        open_search(&mut h, 2);
        for key in [egui::Key::Enter, egui::Key::ArrowUp] {
            h.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
        }
        h.step();
        h.run_steps(2);
        assert_eq!(
            h.state().as_ref().expect("harness state").detail,
            second,
            "an Up after Enter in the same frame does not change the hit Enter opens"
        );
        let press_in_one_frame = |h: &mut Harness<'_, Option<LauncherUi>>, keys: &[(egui::Key, egui::Modifiers)]| {
            for &(key, modifiers) in keys {
                h.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
            }
            h.step();
            h.run_steps(2);
            h.state().as_ref().expect("harness state").detail.clone()
        };
        let plain = egui::Modifiers::NONE;
        // The arrow keys move the selection with Shift held, so Enter opens the hit Shift+Up selected.
        open_search(&mut h, 2);
        let opened = press_in_one_frame(&mut h, &[(egui::Key::ArrowUp, egui::Modifiers::SHIFT), (egui::Key::Enter, plain)]);
        assert_eq!(opened, first, "Enter opens the hit Shift+Up selected in the same frame");
        // The arrow keys apply in the order they were pressed.
        open_search(&mut h, 1);
        let opened = press_in_one_frame(&mut h, &[(egui::Key::ArrowUp, plain), (egui::Key::ArrowDown, plain), (egui::Key::Enter, plain)]);
        assert_eq!(opened, second, "Up, Down and Enter on the first hit open the second");
        open_search(&mut h, 3);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        let third = h.state().as_ref().expect("harness state").detail.clone();
        assert!(third.is_some() && third != second && third != first, "Enter on the third hit opens it");
        // Each press counts.
        open_search(&mut h, 1);
        let opened = press_in_one_frame(&mut h, &[(egui::Key::ArrowDown, plain), (egui::Key::ArrowDown, plain), (egui::Key::Enter, plain)]);
        assert_eq!(opened, third, "two Downs and Enter on the first hit open the third");
        open_search(&mut h, 1);
        press_in_one_frame(&mut h, &[(egui::Key::ArrowDown, plain), (egui::Key::ArrowDown, plain)]);
        assert_eq!(h.state().as_ref().expect("harness state").search_index, 2, "two Downs in one frame move the selection twice");
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(h.state().as_ref().expect("harness state").detail, third, "Enter in the next frame opens the third hit");
    }

    /// A backend with controllable clock and `manage_apps` capability for testing tray scheduling.
    struct ClockBackend {
        sent: Rc<RefCell<Vec<Command>>>,
        clock: Rc<std::cell::Cell<i64>>,
        manage_apps: bool,
    }

    impl Backend for ClockBackend {
        fn send(&mut self, command: Command) {
            self.sent.borrow_mut().push(command);
        }
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: self.manage_apps, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<Platform> {
            None
        }
        fn now(&self) -> i64 {
            self.clock.get()
        }
    }

    type ClockHarness = (LauncherUi, Rc<RefCell<Vec<Command>>>, Rc<std::cell::Cell<i64>>, egui::Context);

    fn clock_launcher(manage_apps: bool, check_every: crate::settings::CheckEvery) -> ClockHarness {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let clock = Rc::new(std::cell::Cell::new(NOW));
        let backend = ClockBackend { sent: sent.clone(), clock: clock.clone(), manage_apps };
        let settings = Settings { language: "en".into(), notify: false, check_every, ..Settings::default() };
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        (LauncherUi::new(&ctx, Box::new(backend), settings), sent, clock, ctx)
    }

    #[test]
    /// Hiding to the tray stops the Fonts catalog watcher (even on subsequent hides after the
    /// one-time tray hint) and pauses periodic installed-app rescans until the window is shown.
    fn hiding_to_tray_stops_fonts_watcher_and_pauses_periodic_rescans_until_shown() {
        let (mut launcher, sent, clock, ctx) = clock_launcher(true, crate::settings::CheckEvery::Never);
        let detects = || sent.borrow().iter().filter(|c| **c == Command::Detect).count();

        launcher.logic(&ctx, &mut NoHost);
        assert_eq!(detects(), 0, "startup relies on the backend's own initial detection");

        #[cfg(not(target_arch = "wasm32"))]
        {
            launcher.fonts.seed_context_state_for_test(&ctx);
            assert!(launcher.fonts.watching_catalog_for_test());
        }
        launcher.hidden_to_tray(&mut NoHost);
        #[cfg(not(target_arch = "wasm32"))]
        assert!(!launcher.fonts.watching_catalog_for_test(), "first hide stops the Fonts catalog watcher");

        // Subsequent hides after the one-time tray notice must still stop the Fonts watcher.
        assert!(launcher.settings.tray_hint_shown);
        #[cfg(not(target_arch = "wasm32"))]
        {
            launcher.fonts.seed_context_state_for_test(&ctx);
            assert!(launcher.fonts.watching_catalog_for_test());
        }
        launcher.hidden_to_tray(&mut NoHost);
        #[cfg(not(target_arch = "wasm32"))]
        assert!(!launcher.fonts.watching_catalog_for_test(), "later hides must also stop the Fonts catalog watcher");

        // While hidden in the tray, periodic RESCAN_EVERY does not fire even after many minutes.
        clock.set(NOW + RESCAN_EVERY * 3);
        launcher.logic(&ctx, &mut NoHost);
        assert_eq!(detects(), 0, "periodic installed-app rescan must pause while hidden in the tray");

        // Showing the window restores normal focus-return and periodic rescan behavior.
        frame(&mut launcher, &ctx, 0.0);
        launcher.logic(&ctx, &mut NoHost);
        assert_eq!(detects(), 1, "returning to the window triggers a focus rescan");

        clock.set(NOW + RESCAN_EVERY * 4);
        launcher.logic(&ctx, &mut NoHost);
        assert_eq!(detects(), 2, "periodic rescan resumes while the window is visible");
    }

    #[test]
    /// `logic` schedules no periodic wakeup when no rescan or update check is active (hidden with
    /// manual checks, or non-managing hosts like web with manual checks), and spaces scheduled
    /// checks to their remaining interval rather than waking every minute.
    fn logic_only_schedules_periodic_wakeups_when_background_work_is_configured() {
        let next_delay = |launcher: &mut LauncherUi, ctx: &egui::Context| {
            let input = egui::RawInput::default();
            let mut output = ctx.run_ui(input, |ui| launcher.logic(ui.ctx(), &mut NoHost));
            output.textures_delta.clear();
            output.viewport_output.get(&egui::ViewportId::ROOT).map_or(Duration::MAX, |v| v.repaint_delay)
        };

        // Desktop hidden in tray with manual checks: no periodic wakeups at all.
        let (mut desktop, _, clock, ctx) = clock_launcher(true, crate::settings::CheckEvery::Never);
        // Settle font installation and the immediate follow-up passes before
        // measuring steady-state scheduling on each fresh context.
        for _ in 0..4 {
            let _ = next_delay(&mut desktop, &ctx);
        }
        desktop.set_hidden_in_tray(true);
        assert_eq!(next_delay(&mut desktop, &ctx), Duration::MAX, "hidden desktop with manual checks needs no periodic wake");

        // Showing the desktop window again restores periodic rescan wakes (longer than 60 s).
        desktop.set_hidden_in_tray(false);
        let visible_wait = next_delay(&mut desktop, &ctx);
        assert!(visible_wait > Duration::from_secs(60) && visible_wait < Duration::MAX, "visible desktop waits for RESCAN_EVERY: {visible_wait:?}");

        // Hidden desktop with automatic checks and a fresh check waits for the check interval.
        desktop.set_hidden_in_tray(true);
        desktop.settings.check_every = crate::settings::CheckEvery::Hour;
        desktop.settings.last_check = Some(clock.get());
        let check_wait = next_delay(&mut desktop, &ctx);
        assert!(check_wait > Duration::from_secs(60) && check_wait < Duration::MAX, "hidden automatic check waits for its interval: {check_wait:?}");

        // Web-like host (`manage_apps == false`) with manual checks needs no periodic wakeups.
        let (mut web, _, _, web_ctx) = clock_launcher(false, crate::settings::CheckEvery::Never);
        for _ in 0..4 {
            let _ = next_delay(&mut web, &web_ctx);
        }
        assert_eq!(next_delay(&mut web, &web_ctx), Duration::MAX, "web host with manual checks needs no periodic wake");
    }

    #[test]
    /// Nightly backend creation is skipped at startup when Developer Builds are off and no
    /// retained Nightly records exist, and initialized once when enabled or when records exist.
    fn nightly_backend_is_deferred_until_enabled_or_retained_records_exist() {
        use std::cell::Cell;

        struct NightlySpy {
            sent: Rc<RefCell<Vec<Command>>>,
        }
        impl Backend for NightlySpy {
            fn send(&mut self, command: Command) {
                self.sent.borrow_mut().push(command);
            }
            fn poll(&mut self) -> Vec<Event> {
                Vec::new()
            }
            fn capabilities(&self) -> Capabilities {
                Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
            }
            fn platform(&self) -> Option<Platform> {
                None
            }
            fn now(&self) -> i64 {
                1_000
            }
        }

        struct CountingStable {
            created: Rc<Cell<usize>>,
            nightly_sent: Rc<RefCell<Vec<Command>>>,
            retained: bool,
        }
        impl Backend for CountingStable {
            fn nightly_installs_available(&self) -> Option<bool> {
                Some(true)
            }
            fn has_nightly_records(&self) -> bool {
                self.retained
            }
            fn nightly_context(&self) -> Option<Box<dyn Backend>> {
                self.created.set(self.created.get() + 1);
                Some(Box::new(NightlySpy { sent: Rc::clone(&self.nightly_sent) }))
            }
            fn send(&mut self, _command: Command) {}
            fn poll(&mut self) -> Vec<Event> {
                Vec::new()
            }
            fn capabilities(&self) -> Capabilities {
                Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
            }
            fn platform(&self) -> Option<Platform> {
                None
            }
            fn now(&self) -> i64 {
                1_000
            }
        }

        let settings = || Settings { language: "en".into(), notify: false, ..Settings::default() };

        // Disabled with no retained records: Nightly context is never built at startup or during idle logic.
        let created = Rc::new(Cell::new(0));
        let nightly_sent = Rc::new(RefCell::new(Vec::new()));
        let ctx = egui::Context::default();
        let mut ui = LauncherUi::new(
            &ctx,
            Box::new(CountingStable { created: Rc::clone(&created), nightly_sent: Rc::clone(&nightly_sent), retained: false }),
            settings(),
        );
        ui.logic(&ctx, &mut NoHost);
        assert_eq!(created.get(), 0, "Nightly backend must not be constructed when nightly_enabled is false");

        // Enabling Developer Builds constructs the Nightly context once and configures it with nightly_enabled = true.
        ui.pending.push(UiAction::NightlyConsent(true));
        ui.flush_actions();
        ui.logic(&ctx, &mut NoHost);
        ui.logic(&ctx, &mut NoHost);
        assert_eq!(created.get(), 1, "Nightly backend must initialize exactly once when enabled");
        assert!(
            nightly_sent.borrow().iter().any(|c| matches!(c, Command::Configure(opts) if opts.nightly_enabled)),
            "enabled Nightly backend must receive Configure(nightly_enabled: true): {:?}",
            nightly_sent.borrow()
        );

        // Disabled with retained Nightly records on disk: initialized at startup so retained copies stay manageable.
        let retained_created = Rc::new(Cell::new(0));
        let retained_sent = Rc::new(RefCell::new(Vec::new()));
        let _retained = LauncherUi::new(
            &ctx,
            Box::new(CountingStable { created: Rc::clone(&retained_created), nightly_sent: retained_sent, retained: true }),
            settings(),
        );
        assert_eq!(retained_created.get(), 1, "retained Nightly records must initialize the Nightly backend");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    /// `new_detached` installs no fonts on a throwaway context; `attach` installs the font stack
    /// once for the restored settings (including a saved CJK language).
    fn detached_ui_defers_font_install_until_attach() {
        let _cjk = crate::theme::CjkFontOverride::available(crate::i18n::Lang::JA);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut ui = LauncherUi::new_detached(Box::new(Recorder { sent }), Settings::default());
        let windowless = egui::Context::default();
        assert_eq!(crate::theme_fonts::fonts_installed_on(&windowless), None);
        assert_eq!(ui.cjk_font, None);

        // Simulate saved settings restored before the first window attaches.
        ui.settings.language = "ja".into();
        let window_ctx = egui::Context::default();
        ui.attach(&window_ctx);
        assert!(crate::theme_fonts::fonts_installed_on(&window_ctx).is_some(), "attach must install fonts on the window context");
        assert_eq!(ui.cjk_font, Some(crate::i18n::Lang::JA), "attach must pick up the restored CJK language once");
    }
}
