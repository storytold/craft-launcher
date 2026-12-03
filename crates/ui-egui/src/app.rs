//! [`LauncherUi`]: state, event handling and the page layout.

use std::time::Duration;

use artcraft_launcher_core::protocol::{
    Backend, BackendOptions, CANCELLED, Capabilities, Command, Event, INSTALL_CANCELLED, JobPhase, LatestRelease, McpAgents, PAUSED, Source,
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
    fn load_app_icon(&self, _app: &artcraft_launcher_core::CraftApp) -> Result<Option<egui::ColorImage>, String> {
        Ok(None)
    }
    fn change_app_icon(&mut self, _app: &artcraft_launcher_core::CraftApp) -> Result<Option<egui::ColorImage>, String> {
        Ok(None)
    }
    fn reset_app_icon(&mut self, _app: &artcraft_launcher_core::CraftApp) -> Result<(), String> {
        Ok(())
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

#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// Going back to `chosen` can only put `fallback` back if it fails (see
    /// [`Event::GoBackFallback`](artcraft_launcher_core::protocol::Event::GoBackFallback)).
    GoBackFallback {
        app: String,
        installed: String,
        chosen: String,
        fallback: String,
    },
    Settings,
    LauncherUpdate(artcraft_launcher_core::Release),
    Versions(String),
    LaunchFlags {
        app: String,
        flags: String,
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
        }
    }
}

pub struct LauncherUi {
    pub(crate) backend: Box<dyn Backend>,
    pub settings: Settings,
    pub(crate) entries: Vec<AppEntry>,
    pub(crate) nightly: crate::nightly::NightlyState,
    /// AI agents: the gateway switch and the MCP clients.
    pub(crate) mcp_agents: McpAgents,
    /// Whether we've asked for MCP state since the settings dialog last opened (reset when it closes).
    pub(crate) mcp_requested: bool,
    /// The MCP client just added here, which only loads the entry when it starts: Settings offers
    /// to restart it until that is done or the entry is removed.
    pub(crate) mcp_restart_offer: Option<artcraft_launcher_core::protocol::McpClient>,
    pub(crate) caps: Capabilities,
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
    /// The `InstallChosen` last sent for an app, while its job runs, pauses, or waits for retry, so
    /// Resume asks for the same release by name again rather than the track's.
    pub(crate) chosen_installs: std::collections::HashMap<String, Command>,
    /// Apps whose last [`Event::Paused`] with a download showed one without a tag, with or without
    /// empty reports after it. Resume installs these instead of repeating their `chosen_installs`
    /// request; a new request by name clears the mark.
    named_pause_replaced: std::collections::HashSet<String>,
    /// Apps with a request by name sent and not yet answered by its job (progress, an end, a
    /// block, or a paused report with its tag). A paused report for another tag that arrives in
    /// this window was made before the request and does not replace it.
    awaiting_named_job: std::collections::HashSet<String>,
    pub(crate) chosen_retry_allowed: std::collections::HashMap<String, Option<bool>>,
    install_results: std::collections::HashSet<String>,
    download_again: std::collections::HashMap<String, u64>,
    /// The download the card's Discard asked the backend to delete, per app, with the
    /// `chosen_installs` request held at the click. That request is forgotten only when the answer
    /// says the download was deleted and the app still holds it. Resume waits for the answer.
    pub(crate) discarding: std::collections::HashMap<String, (u64, Option<Command>)>,
    /// The launcher's own update, while it downloads and installs.
    pub(crate) launcher_job: Option<artcraft_launcher_core::protocol::JobPhase>,
    /// The new launcher is in place: quit so it can start.
    restart_requested: bool,
    /// Announcements from the signed notices file, listed in the header's bell until dismissed.
    pub(crate) announcements: Vec<artcraft_launcher_core::notices::Notice>,
    /// The bell's panel is open.
    pub(crate) bell_open: bool,
    /// Announcements that were unread when the panel opened: they keep a dot while it is open.
    pub(crate) bell_unread_only: bool,
    pub(crate) notice_pages: std::collections::BTreeMap<String, Page>,
    pub(crate) bell_new: std::collections::BTreeSet<String>,
    /// Alerts from the signed notices file, shown as popups until acknowledged.
    pub(crate) alerts: Vec<artcraft_launcher_core::notices::Notice>,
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
    /// The screenshot is enlarged over the whole window.
    pub(crate) detail_zoom: bool,
    pub(crate) detail_tab: crate::details::DetailTab,
    /// The details pictures the backend has sent (or been asked for), by app and picture key.
    pub(crate) pictures: std::collections::HashMap<(String, String), crate::details::Picture>,
    started: bool,
    applied_theme: Option<theme::ThemeChoice>,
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
    /// The CJK language whose system font is installed, if any.
    /// Set when such a language comes into use, then kept for the session.
    pub(crate) cjk_font: Option<crate::i18n::Lang>,
    sent_options: Option<BackendOptions>,
    /// The apps on screen in their order, as last told to the backend (queued downloads go in it).
    sent_order: Vec<&'static str>,
    /// Unix seconds of the last look at what's installed (startup counts).
    last_detect: i64,
    /// Whether the window had focus last frame, to re-check when the user comes back to it.
    was_focused: bool,
    /// Versions of apps or the launcher already queued for auto-update during this session,
    /// preventing repeated install loops if an update fails or is in progress.
    pub(crate) auto_update_attempted: std::collections::BTreeSet<(String, String)>,
    /// The URL or deep link to open when Discord is clicked.
    pub(crate) discord_url: &'static str,
    pub(crate) page: Page,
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

/// A periodic update check is due `every` seconds after the last one. The saved time is
/// hostile (an edited `app.ron`, a clock that ran fast and was later corrected): a time in
/// the future or a corrupted `i64::MIN` never postpones the check (#774).
fn update_check_due(last: Option<i64>, now: i64, every: i64) -> bool {
    last.is_none_or(|t| t > now || now.saturating_sub(t) >= every)
}

impl LauncherUi {
    /// Builds the UI shell around `backend`: installs the bundled fonts and an available system
    /// CJK face when the effective language needs it, plus image loaders; snapshots capabilities and
    /// platform, and migrates the settings in memory. It does not save the migrated settings or
    /// send `Configure`; [`Self::logic`] sends the configuration and the shell owns persistence.
    /// `fonts_ready` starts false, so the first `ui` pass is a gate that draws nothing and flushes
    /// any action queued before it.
    pub fn new(ctx: &egui::Context, backend: Box<dyn Backend>, settings: Settings) -> Self {
        let lang = effective_lang(&settings.language);
        let cjk_font = lang.needs_cjk_font().then_some(lang);
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("launcher-text-size"), settings.text_scale_pct.unwrap_or(100).clamp(90, 125)));
        theme::install_fonts(ctx, cjk_font);
        egui_extras::install_image_loaders(ctx);
        let caps = backend.capabilities();
        let platform = backend.platform();
        let mut settings = settings;
        settings.migrate();
        let nightly = crate::nightly::NightlyState::new(backend.nightly_context(), platform);
        Self {
            backend,
            settings,
            nightly,
            entries: artcraft_launcher_core::hosted_catalog::apps()
                .iter()
                .filter(|a| platform.is_none_or(|p| a.runs_on(p.os)))
                .map(AppEntry::new)
                .collect(),
            mcp_agents: McpAgents::default(),
            mcp_requested: false,
            mcp_restart_offer: None,
            caps,
            platform,
            checking: false,
            last_source: None,
            rate_limited_until: None,
            launcher_update: None,
            version_lists: std::collections::HashMap::new(),
            version_requests: std::collections::HashSet::new(),
            version_before: None,
            chosen_installs: std::collections::HashMap::new(),
            named_pause_replaced: std::collections::HashSet::new(),
            awaiting_named_job: std::collections::HashSet::new(),
            chosen_retry_allowed: std::collections::HashMap::new(),
            install_results: std::collections::HashSet::new(),
            download_again: std::collections::HashMap::new(),
            discarding: std::collections::HashMap::new(),
            launcher_job: None,
            restart_requested: false,
            announcements: Vec::new(),
            bell_open: false,
            bell_unread_only: true,
            notice_pages: Default::default(),
            bell_new: std::collections::BTreeSet::new(),
            alerts: Vec::new(),
            extensions: Default::default(),
            search: String::new(),
            search_open: false,
            search_focused: false,
            search_index: 0,
            origin_filter: None,
            toasts: Vec::new(),
            dialog: None,
            notes_zoom: 1.0,
            detail: None,
            detail_catalog_navigation: false,
            detail_shown: None,
            detail_shot: 0,
            settings_category: Default::default(),
            detail_zoom: false,
            detail_tab: Default::default(),
            pictures: std::collections::HashMap::new(),
            started: false,
            applied_theme: None,
            reduce_motion: false,
            motion_recheck: 0.0,
            applied_motion: None,
            fonts_ready: false,
            custom_icons_loaded: false,
            cjk_font,
            sent_options: None,
            sent_order: Vec::new(),
            last_detect: 0,
            was_focused: true,
            auto_update_attempted: std::collections::BTreeSet::new(),
            discord_url: artcraft_launcher_core::catalog::DISCORD_URL,
            page: Page::Apps,
            #[cfg(not(target_arch = "wasm32"))]
            fonts: crate::fonts::FontsTab::new(),
            #[cfg(not(target_arch = "wasm32"))]
            framework: crate::framework::Framework::new(),
            pending: Vec::new(),
            frame: None,
            flushed: Vec::new(),
            pending_toasts: Vec::new(),
            pin_dragging: None,
        }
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
        let catalog = Catalog::new(FontEnv { os: Os::None, ..Default::default() }).with_font_service(false);
        let index = craft_font_manager::index::bundled().map_err(|error| error.to_string());
        self.use_font_options(Options::new(Arc::new(catalog), Arc::new(NoStore), index));
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn preview_download_labels(&mut self, labels: &std::collections::BTreeMap<String, String>) {
        for entry in &mut self.entries {
            entry.downloads_label = labels.get(entry.app.id).cloned();
        }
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
                self.settings_category = if route.ends_with("appearance") {
                    Category::Appearance
                } else if route.ends_with("ai-agents") {
                    Category::Agents
                } else {
                    self.open_nightly_consent(egui::Id::unique("preview-nightly"));
                    Category::Advanced
                };
            }
            "/fonts?view=grid" => self.set_page(Page::Fonts),
            "/extensions/discover" | "/extensions/installed" => {
                self.set_page(Page::Extensions);
                self.extensions.installed_only = route.ends_with("installed");
            }
            _ => return Err(format!("Unknown preview route {route}")),
        }
        Ok(())
    }

    /// Moves the UI to another window's context: fonts, image loaders, the theme and the animation
    /// timings belong to a context, and toasts and the next look at the OS's animation setting are
    /// timed on its clock.
    pub fn attach(&mut self, ctx: &egui::Context) {
        self.apply_text_scale(ctx);
        egui_extras::install_image_loaders(ctx);
        self.fonts_ready = false;
        self.custom_icons_loaded = false;
        self.applied_theme = None;
        self.applied_motion = None;
        self.motion_recheck = 0.0;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.framework.zoom = None;
        }
        self.toasts.clear();
        // Actions belong to the old context's frame; messages waiting to be shown do not.
        self.pending.clear();
        self.frame = None;
        self.flushed.clear();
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
        theme::install_fonts(ctx, self.cjk_font);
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
    /// intents and are both kept.
    pub(crate) fn act_command(&mut self, command: Command) {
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
                UiAction::Command(command) => self.backend.send(command.clone()),
                UiAction::NightlyCommand(command) => {
                    if matches!(command, Command::CheckForUpdates { force: true }) {
                        self.auto_update_attempted.retain(|(id, _)| !id.ends_with(":nightly"));
                    }
                    self.nightly.send(command.clone(), self.settings.nightly_enabled);
                }
                UiAction::NightlyConsent(enabled) => {
                    self.settings.nightly_enabled = *enabled;
                    self.nightly.consent_open = false;
                    if *enabled {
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
        self.entries.iter().find(|e| e.app.id == id)
    }

    fn entry_mut(&mut self, id: &str) -> Option<&mut AppEntry> {
        self.entries.iter_mut().find(|e| e.app.id == id)
    }

    /// Sends the backend the settings it needs and, when it changed, the order of the apps on
    /// screen. Runs every frame; only changes are sent.
    pub(crate) fn configure(&mut self) {
        let options = BackendOptions {
            kinds: self.settings.preferred_kinds.clone(),
            prereleases: self.settings.prereleases,
            nightly_enabled: false, // The stable backend never acquires nightly consent.
            versions: self.settings.versions.clone(),
            launcher_version: self.settings.launcher_version.clone(),
            simultaneous_downloads: self.settings.simultaneous_downloads,
            install_locations: self.settings.install_locations.clone(),
        };
        if self.sent_options.as_ref() != Some(&options) {
            self.backend.send(Command::Configure(options.clone()));
            self.sent_options = Some(options);
        }
        // Only the apps on screen: the backend puts any other app after them, in suite order.
        let order = self.visible_ids();
        if order != self.sent_order {
            self.backend.send(Command::DownloadOrder(order.iter().map(|id| id.to_string()).collect()));
            self.sent_order = order;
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
        self.version_before = Some((id.to_string(), self.settings.versions.get(id).cloned().unwrap_or_default()));
        self.dialog = Some(Dialog::Versions(id.to_string()));
        self.request_versions(id);
    }

    /// Asks to install `id`. On a host that supports custom folders and for an app that is not
    /// installed, it opens the folder dialog and sends nothing until that is confirmed; otherwise
    /// it queues `Install` immediately, including for an already installed app (update/reinstall).
    pub(crate) fn install_app(&mut self, id: &str) {
        if !self.custom_install_folders() || self.entry(id).is_some_and(|e| e.installed.is_some()) {
            self.act_command(Command::Install { app: id.to_string() });
            return;
        }
        self.dialog =
            Some(Dialog::Install { app: id.to_string(), folder: self.settings.install_locations.per_app.get(id).cloned().unwrap_or_default() });
    }

    /// Installs the release `tag` the person picked by name ([`Command::InstallChosen`]), and keeps
    /// the request so Resume and Retry repeat it.
    pub(crate) fn install_chosen(&mut self, id: &str, tag: String, fallback: Option<String>) {
        let command = Command::InstallChosen { app: id.to_string(), tag, fallback };
        self.chosen_retry_allowed.remove(id);
        self.named_pause_replaced.remove(id);
        self.awaiting_named_job.insert(id.to_string());
        self.chosen_installs.insert(id.to_string(), command.clone());
        self.act_command(command);
    }

    /// Resumes `id`'s paused download: as the request by name that started it, else as an install.
    pub(crate) fn resume_app(&mut self, id: &str) {
        match self.chosen_installs.get(id).filter(|_| !self.named_pause_replaced.contains(id)).cloned() {
            Some(command) => {
                self.chosen_retry_allowed.remove(id);
                self.awaiting_named_job.insert(id.to_string());
                self.act_command(command);
            }
            None => self.install_app(id),
        }
    }

    /// Retries the install of `tag`: a release chosen by name is installed by name again, and a
    /// version the track keeps goes through the ordinary install, even while a request by name
    /// for another version is held.
    pub(crate) fn retry_chosen(&mut self, id: &str, tag: &str) {
        let fallback = match self.chosen_installs.get(id) {
            Some(Command::InstallChosen { tag: held, fallback, .. }) if held == tag => fallback.clone(),
            _ => return self.install_app(id),
        };
        self.install_chosen(id, tag.to_string(), fallback);
    }

    fn on_blocked_for_release(
        &mut self,
        app: String,
        release: &artcraft_launcher_core::release::Release,
        named: bool,
        retry_allowed: Option<bool>,
        failure: Option<artcraft_launcher_core::protocol::InstallFailure>,
    ) {
        self.install_results.insert(app.clone());
        self.awaiting_named_job.remove(&app);
        // An ordinary install of the same release is not the named attempt.
        let named_attempt = named && matches!(self.chosen_installs.get(&app), Some(Command::InstallChosen { tag, .. }) if *tag == release.tag);
        // The blocker of a named attempt this ordinary one replaced goes with its request.
        let replaced_named_blocker = if named_attempt {
            self.chosen_retry_allowed.insert(app.clone(), retry_allowed);
            false
        } else {
            self.chosen_installs.remove(&app);
            self.chosen_retry_allowed.remove(&app).is_some()
        };
        if let Some(e) = self.entry_mut(&app) {
            if named_attempt
                || matches!(&e.latest, Some(LatestRelease::Found(current))
                    if current.tag == release.tag && current.version == release.version && current.assets == release.assets)
            {
                e.blocked = failure;
            } else if replaced_named_blocker {
                e.blocked = None;
            }
        }
    }

    /// Whether the request by name held for `id` is the one that started the download on display.
    pub(crate) fn held_request_matches_shown_download(&self, id: &str) -> bool {
        matches!(self.chosen_installs.get(id), Some(Command::InstallChosen { .. })) && !self.named_pause_replaced.contains(id)
    }

    /// Discards the paused download the card shows, `download` being its id (0 for one without a
    /// partial file). A request by name for another download than this one stays for its own Retry.
    pub(crate) fn discard_shown_download(&mut self, id: &str, download: u64) {
        let held = self.held_request_matches_shown_download(id).then(|| self.chosen_installs.get(id).cloned()).flatten();
        let command = if download == 0 {
            if held.is_some() {
                self.chosen_installs.remove(id);
            }
            Command::Cancel { app: id.to_string() }
        } else {
            self.discarding.insert(id.to_string(), (download, held));
            Command::Discard { app: id.to_string(), download }
        };
        self.act_command(command);
    }

    pub(crate) fn download_again(&mut self, id: &str, download: u64) {
        if download == 0 {
            self.act_command(Command::Cancel { app: id.to_string() });
            self.install_app(id);
            return;
        }
        self.download_again.insert(id.to_string(), download);
        self.act_command(Command::Discard { app: id.to_string(), download });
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
        // Messages made here (toasts, alerts) are drawn later, so use the language the UI can
        // actually show: English where the system has no CJK face for the preference.
        set_current(effective_lang(&self.settings.language));
        self.configure();
        for error in self.nightly.logic(&self.settings) {
            self.toast(error, true);
        }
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
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(true);
        let came_back = focused && !self.was_focused && now.saturating_sub(self.last_detect) >= RESCAN_ON_FOCUS_AFTER;
        self.was_focused = focused;
        if came_back || now.saturating_sub(self.last_detect) >= RESCAN_EVERY {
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
        // Wake up now and then for scheduled checks, even in the tray.
        ctx.request_repaint_after(Duration::from_secs(60));
    }

    /// Returns whether app state changed.
    pub(crate) fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::CatalogUpdated => {
                for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|a| self.platform.is_none_or(|p| a.runs_on(p.os))) {
                    if let Some(entry) = self.entries.iter_mut().find(|e| e.app.id == app.id) {
                        entry.app = app;
                    } else {
                        self.entries.push(AppEntry::new(app));
                    }
                }
                self.entries.sort_by_key(|entry| artcraft_launcher_core::hosted_catalog::apps().iter().position(|app| app.id == entry.app.id));
                self.backend.send(Command::Detect);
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
            Event::Screenshot { app, key, result } => {
                self.pictures.insert((app, key), crate::details::Picture::from_result(result));
                true
            }
            Event::Detected { app, installed } => {
                let mut copy_changed = false;
                if let Some(e) = self.entry_mut(&app) {
                    // A copy updated, moved, removed or replaced by another kind of copy (a
                    // portable copy where an MSI copy was) outside the launcher makes the last stop
                    // stale. A job's own look comes before its `Blocked`, so this does not clear
                    // the stop of the job that just ended.
                    let same_copy = match (&e.installed, &installed) {
                        (Some(was), Some(now)) => {
                            was.version == now.version
                                && was.location == now.location
                                && was.source == now.source
                                && was.package == now.package
                                && was.installation == now.installation
                        }
                        (None, None) => true,
                        _ => false,
                    };
                    if !same_copy {
                        e.blocked = None;
                        copy_changed = true;
                    }
                    e.installed = installed;
                    e.detected = true;
                }
                if copy_changed && self.chosen_retry_allowed.remove(&app).is_some() {
                    self.chosen_installs.remove(&app);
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
            Event::Paused { app, download, chosen } => {
                // A report with another tag than the held request's, while that newer request waits
                // for its job, was made before the request: the card and the request stay as they
                // are until the job's own reports arrive.
                if download.is_some()
                    && self.awaiting_named_job.contains(&app)
                    && let Some(tag) = &chosen
                    && !matches!(self.chosen_installs.get(&app), Some(Command::InstallChosen { tag: held, .. }) if held == tag)
                {
                    return false;
                }
                // The download on display picks what Resume sends: one without a tag is resumed as
                // an ordinary install, even when no download by name was shown before it. A paused
                // job by name is recorded before the backend reports it, so its own report carries
                // the tag. An empty report (another track with no partial) keeps the mark.
                if download.is_some() {
                    if chosen.is_some() {
                        self.named_pause_replaced.remove(&app);
                    } else {
                        self.named_pause_replaced.insert(app.clone());
                    }
                }
                // A report with the held request's tag answers it.
                if download.is_some()
                    && let Some(tag) = chosen
                {
                    if matches!(self.chosen_installs.get(&app), Some(Command::InstallChosen { tag: held, .. }) if *held == tag) {
                        self.awaiting_named_job.remove(&app);
                    } else {
                        self.chosen_installs.insert(app.clone(), Command::InstallChosen { app: app.clone(), tag, fallback: None });
                    }
                }
                if let Some(e) = self.entry_mut(&app) {
                    e.paused = download;
                    if download.is_none() {
                        e.interrupted = false;
                    }
                }
                false
            }
            Event::ReadyToInstall { app, ready, id } => {
                if let Some(e) = self.entry_mut(&app) {
                    e.ready = ready;
                    e.ready_id = if ready { id } else { 0 };
                }
                false
            }
            // A discard that left the download in place ends the wait without installing and says
            // so; the card shows what is there now, and "Download again" can be clicked again.
            Event::DownloadDiscarded { app, download, deleted } => {
                // A kept download keeps the request by name, with its approved fallback, for Resume.
                if self.discarding.get(&app).is_some_and(|(pending, _)| *pending == download)
                    && let Some((_, held)) = self.discarding.remove(&app)
                {
                    if !deleted {
                        self.toast(tl!("The download couldn't be discarded. Try again."), true);
                    } else if held.is_some() && self.chosen_installs.get(&app) == held.as_ref() {
                        self.chosen_installs.remove(&app);
                    }
                }
                if self.download_again.get(&app) == Some(&download) {
                    self.download_again.remove(&app);
                    if deleted {
                        self.install_app(&app);
                    } else {
                        self.toast(tl!("The download couldn't be discarded. Try again."), true);
                    }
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
            Event::Blocked { app, failure } => {
                self.install_results.insert(app.clone());
                self.awaiting_named_job.remove(&app);
                self.chosen_installs.remove(&app);
                self.chosen_retry_allowed.remove(&app);
                if let Some(e) = self.entry_mut(&app) {
                    e.blocked = failure;
                }
                false
            }
            Event::BlockedForRelease { app, release, named, retry_allowed, failure } => {
                self.on_blocked_for_release(app, &release, named, retry_allowed, failure);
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
        let named_retry = self.chosen_installs.contains_key(&app) && self.chosen_retry_allowed.contains_key(&app);
        if let Some(e) = self.entry_mut(&app)
            && !(matches!(latest, LatestRelease::Failed(_)) && matches!(e.latest, Some(LatestRelease::Found(_))))
        {
            // What stopped the last try belongs to the release it tried: a newer one is a new
            // try, and the same release coming back keeps it. A check that finds no release
            // forgets it too, so a release found later never shows the old stop.
            if let Some(LatestRelease::Found(was)) = &e.latest
                && !matches!(&latest, LatestRelease::Found(now) if now.tag == was.tag && now.version == was.version && now.assets == was.assets)
                && !named_retry
            {
                e.blocked = None;
            }
            e.latest = Some(latest);
            e.origin = Some(from);
        }
    }

    // Routes a job phase to the launcher's own slot or to the app card it belongs to.
    fn on_progress(&mut self, app: String, phase: JobPhase) {
        self.awaiting_named_job.remove(&app);
        if app == artcraft_launcher_core::catalog::LAUNCHER_ID {
            self.launcher_job = Some(phase);
            if matches!(self.dialog, Some(Dialog::LauncherUpdate(_))) {
                self.dialog = None;
            }
        } else if let Some(e) = self.entry_mut(&app) {
            e.job = Some(phase);
            e.interrupted = false;
            // A new install or update has started, so the cause of the last one is cleared. A
            // removal reports only `Waiting` and `Removing`: one that fails keeps the copy and
            // what stopped its last update, and one that works clears it when the copy is
            // detected gone.
            if !matches!(phase, JobPhase::Waiting | JobPhase::Removing) {
                e.blocked = None;
            }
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
        self.awaiting_named_job.remove(&app);
        // A failed or paused named install keeps the selected release for the next attempt. A
        // cancellation that left a partial download on display (its deletion failed) keeps it too;
        // a discard, a new request or an ordinary install replaces it later.
        let canceled = matches!(&result, Err(error) if error == CANCELLED || error == INSTALL_CANCELLED);
        let partial_left = canceled && self.entry(&app).is_some_and(|e| e.paused.is_some());
        if self.install_results.remove(&app) && (result.is_ok() || canceled) && !partial_left {
            self.chosen_installs.remove(&app);
            self.chosen_retry_allowed.remove(&app);
        }
        match result {
            Ok(msg) => self.toast(msg, false),
            // The paused card says it all.
            Err(e) if e == PAUSED => {}
            Err(e) if e == CANCELLED && launcher => self.toast(tl!("Update cancelled"), false),
            // An install's own cancellations end as INSTALL_CANCELLED, so past the
            // download this is a removal called off while it waited for the installer.
            Err(e) if e == CANCELLED && matches!(last, Some(JobPhase::Waiting | JobPhase::Removing)) => {
                self.toast(tl!("Uninstall cancelled"), false);
            }
            Err(e) if e == CANCELLED => self.toast(tl!("Download cancelled"), false),
            Err(e) if e == INSTALL_CANCELLED && kept => {
                self.toast(tl!("Install cancelled. The download is kept for the next try."), false);
            }
            Err(e) if e == INSTALL_CANCELLED => self.toast(tl!("Install cancelled"), false),
            // The Replace dialog, or the question about going back, says it all.
            Err(_) if matches!(&self.dialog, Some(Dialog::Replace { app: a, .. } | Dialog::GoBackFallback { app: a, .. }) if *a == app) => {}
            Err(e) => self.toast(e, true),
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

    /// The user closed the window and it went away in the tray. The first time, a notification
    /// says so, with where to find it and how to quit: a window that vanishes with nothing to show
    /// for it looks hung (#45, #215).
    pub fn hidden_to_tray(&mut self, host: &mut dyn Host) {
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
            .filter(|e| self.in_filter(e, Filter::Updates) && e.job.is_none() && !e.ready)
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
        let (delta, zoom_in, zoom_out, reset) = ctx.input_mut(|i| {
            let delta = i.zoom_delta();
            let reset = keys && i.consume_shortcut(&kb_shortcuts::ZOOM_RESET);
            let zoom_in = keys && (i.consume_shortcut(&kb_shortcuts::ZOOM_IN) || i.consume_shortcut(&kb_shortcuts::ZOOM_IN_SECONDARY));
            let zoom_out = keys && i.consume_shortcut(&kb_shortcuts::ZOOM_OUT);
            (delta, zoom_in, zoom_out, reset)
        });
        let delta = if delta.is_finite() && delta > 0.0 { delta } else { 1.0 };
        let step = match (zoom_in, zoom_out) {
            (true, false) => 0.1,
            (false, true) => -0.1,
            _ => 0.0,
        };
        if notes_open {
            self.notes_zoom = if reset { 1.0 } else { ((self.notes_zoom + step) * delta).clamp(0.5, 3.0) };
        } else if reset {
            self.set_zoom(ctx, 1.0);
        } else if step != 0.0 || delta != 1.0 {
            let mut zoom = self.zoom(ctx);
            if step != 0.0 {
                zoom = ((zoom + step) * 10.0).round() / 10.0;
            }
            self.set_zoom(ctx, (zoom * delta).clamp(0.2, 5.0));
        }
    }

    /// Draws the launcher.
    pub fn ui(&mut self, ui: &mut egui::Ui, host: &mut dyn Host) {
        let ctx = ui.ctx().clone();
        self.begin_ui_frame(&ctx);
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
            theme::install_fonts(&ctx, Some(lang));
            self.cjk_font = Some(lang);
            self.fonts_ready = false;
        }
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
        if self.applied_theme != Some(self.settings.theme) {
            theme::apply(&ctx, self.settings.theme);
            self.applied_theme = Some(self.settings.theme);
        }
        let now = ctx.input(|i| i.time);
        if now >= self.motion_recheck {
            self.reduce_motion = host.reduce_motion();
            self.motion_recheck = now + motion::RECHECK_EVERY;
        }
        if self.applied_motion != Some(self.reduce_motion) {
            motion::apply(&ctx, self.reduce_motion);
            self.applied_motion = Some(self.reduce_motion);
        }
        self.discord_url = host.discord_url();
        let tokens = Tokens::get(&ctx);
        if self.entries.iter().any(|e| e.job.is_some()) || self.checking {
            ctx.request_repaint_after(Duration::from_millis(50));
        }

        // The bars' separator lines are the hairlines under the header and over the footer.
        egui::Panel::top("header")
            .frame(egui::Frame::new().fill(tokens.top_bar))
            .exact_size(crate::views::header_height(&ctx))
            .resizable(false)
            .show(ui, |ui| self.header(ui, host.title_bar()));
        let footer_padding = if self.nightly.active && ui.available_width() < 360.0 { 8 } else { 20 };
        let show_footer = !crate::views::wide_header(&ctx) || self.nightly.active || self.checking;
        let footer = show_footer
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
            let settings_page = crate::views::wide_header(&ctx) && matches!(self.dialog, Some(Dialog::Settings));
            let width = if settings_page { layout.rail.min(1360.0) } else { layout.rail };
            let rail = egui::Rect::from_center_size(room.center(), egui::vec2(width, room.height()));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rail), |ui| {
                if settings_page {
                    ui.add_space(20.0);
                    let dismiss = self.settings_categories(ui, host);
                    if dismiss || (!self.nightly.consent_open && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))) {
                        self.dialog = None;
                    }
                    return;
                }
                // The Pre-Release channel has its own page; Apps and Fonts belong to Stable.
                if self.nightly.active {
                    #[cfg(not(target_arch = "wasm32"))]
                    self.fonts.hidden();
                    egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 24, bottom: 0 }).show(ui, |ui| {
                        ui.add_space(12.0);
                        self.nightly_page(ui);
                    });
                    return;
                }
                let library_page = self.page != Page::Apps && crate::views::wide_header(ui.ctx());
                if !library_page {
                    egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 24, bottom: 0 }).show(ui, |ui| self.toolbar(ui));
                }
                #[cfg(not(target_arch = "wasm32"))]
                if self.page == Page::Fonts {
                    egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 24, bottom: 0 }).show(ui, |ui| {
                        let language = drawable_lang(&self.settings.language, self.cjk_font).code();
                        self.fonts.ui(ui, &self.framework.host, &mut self.settings.fonts, language);
                    });
                    return;
                }
                #[cfg(not(target_arch = "wasm32"))]
                self.fonts.hidden();
                ui.add_space(if library_page { 24.0 } else { 18.0 });
                if self.page == Page::Extensions {
                    self.extensions.show(ui, self.backend.as_ref());
                } else {
                    self.apps_page(ui);
                }
            });
        });
        // Draw the popup over the page but let any modal that opened this frame take precedence.
        self.nightly_check_details_popup(&ctx, footer);
        self.details_drawer(&ctx);
        self.dialogs(&ctx, host);
        self.nightly_consent_modal(&ctx);
        self.flush_actions();
        self.draw_toasts(&ctx);
        if host.title_bar() == TitleBar::Custom {
            crate::widgets::window_edges(&ctx);
        }
    }

    /// The Craft App Suite as cards or a table, below the toolbar.
    fn apps_page(&mut self, ui: &mut egui::Ui) {
        let tokens = Tokens::get(ui.ctx());
        let ids = self.visible_ids();
        // The table is wider than a narrow window: let it scroll sideways too.
        let scroll = match self.settings.view {
            ViewMode::Grid => egui::ScrollArea::vertical(),
            ViewMode::Table => egui::ScrollArea::both(),
        };
        scroll.auto_shrink(false).show(ui, |ui| {
            // Escape must run even when search/filter leaves no rows (grid/table skipped).
            self.clear_pin_drag_on_escape(ui);
            if ids.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    crate::widgets::hud(ui, tl!("No apps match"), tokens.muted);
                });
            } else {
                match self.settings.view {
                    ViewMode::Grid => self.grid(ui, &ids),
                    ViewMode::Table => self.table(ui, &ids),
                }
            }
            ui.add_space(16.0);
            // The drop targets have seen this frame's pointer: a released drag ends here.
            if !ui.input(|i| i.pointer.primary_down()) {
                self.pin_dragging = None;
            }
        });
    }

    /// The page the window shows.
    pub fn page(&self) -> Page {
        self.page
    }

    /// Supply a read-only local catalog and installed inventory for a deterministic preview.
    pub fn preview_extensions(&mut self, catalog: artcraft_launcher_core::extensions::CatalogPage, installed: Vec<String>) {
        self.extensions.fixture(catalog, installed);
    }

    pub fn set_page(&mut self, page: Page) {
        self.page = if cfg!(target_arch = "wasm32") && page == Page::Fonts { Page::Apps } else { page };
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

    /// The Fonts page's panel, once the page has shown.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn fonts_panel(&self) -> Option<&craft_font_manager::FontsPanel> {
        self.fonts.panel()
    }

    /// Test hook for the filtered/sorted catalog ids currently shown.
    pub fn visible_ids_for_test(&self) -> Vec<&'static str> {
        self.visible_ids()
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

    /// The ids to show, filtered and sorted. Pinned apps stay first in the user's pin order;
    /// the active sort (and the grid's installed / not-installed split) applies only to the rest.
    pub(crate) fn visible_ids(&self) -> Vec<&'static str> {
        let needle = if self.search_open { String::new() } else { self.search.trim().to_lowercase() };
        let mut list: Vec<(usize, &AppEntry)> = self
            .entries
            .iter()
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
        // The grid offers its own few orders (`views::grid_sort_now`); the table sorts by its columns.
        let grid = self.settings.view == ViewMode::Grid;
        let (sort, desc) = if grid { crate::views::grid_sort_now(&self.settings) } else { (self.settings.sort, self.settings.sort_descending) };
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
        let (mut pinned, mut rest) = list.into_iter().partition::<Vec<_>, _>(|(_, e)| self.settings.is_pinned(e.app.id));
        // Keep the user's pin order, skipping ids that are not in the filtered set.
        pinned.sort_by_key(|(_, e)| self.settings.pinned.iter().position(|p| p == e.app.id).unwrap_or(usize::MAX));
        rest.sort_by(|(ia, a), (ib, b)| {
            let ord = match sort {
                SortKey::Suite => dir(ia.cmp(ib)),
                SortKey::Name => dir(a.app.name.cmp(b.app.name)),
                SortKey::Status => {
                    dir(crate::model::status_rank(&a.status(platform, manage)).cmp(&crate::model::status_rank(&b.status(platform, manage))))
                }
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
            };
            // Ties keep suite order.
            ord.then(ia.cmp(ib))
        });
        // The grid shows installed apps first among the unpinned set, then the rest under
        // "Not installed" (the sort holds within each group; the sort is stable).
        if grid {
            rest.sort_by_key(|(_, e)| !e.status(platform, manage).is_installed());
        }
        list = pinned;
        list.append(&mut rest);
        list.into_iter().map(|(_, e)| e.app.id).collect()
    }

    /// Opens an app with its launch flags, and counts it for "Frequently used".
    pub(crate) fn launch_app(&mut self, id: &str) {
        self.act(UiAction::Launch(id.to_string()));
    }

    /// Whether the app on screen under `id` is installed on this computer.
    pub(crate) fn is_installed(&self, id: &str) -> bool {
        self.entry(id).is_some_and(|e| e.status(self.platform, self.caps.manage_apps).is_installed())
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
        let status = entry.status(self.platform, self.caps.manage_apps);
        match filter {
            Filter::Hidden => hidden,
            Filter::All => !hidden,
            Filter::Installed => !hidden && status.is_installed(),
            Filter::Updates => !hidden && status == AppStatus::UpdateAvailable,
            Filter::NotInstalled => !hidden && !status.is_installed(),
        }
    }

    /// Draws the toasts and dismisses a clicked one. Drains messages queued since the last drawing
    /// pass, starting each expiry on this pass, keeps at most four (dropping the oldest), removes
    /// expired ones, and asks for another frame while any remain; call it once per visible frame.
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
        ctx.request_repaint_after(Duration::from_millis(250));
        let t = Tokens::get(ctx);
        let anchor = egui::vec2(-20.0, -(crate::views::FOOTER_H + 12.0));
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
                                ui.add(egui::Label::new(egui::RichText::new(crate::i18n::msg(&toast.text)).color(t.ink)).wrap());
                            });
                        });
                    if r.response.interact(egui::Sense::click()).clicked() {
                        dismiss = Some(i);
                    }
                    ui.add_space(6.0);
                }
                if let Some(i) = dismiss {
                    self.toasts.remove(i);
                }
            });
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

    #[test]
    fn design_transfer_transitions_follow_backend_events() {
        use crate::model::TransferState::*;
        use artcraft_launcher_core::protocol::{PAUSED_BY_CONNECTION, PausedDownload};
        let (mut launcher, _, _) = launcher();
        let id = "photocraft";
        let app = || id.to_owned();
        let downloading = || Event::Progress { app: app(), phase: JobPhase::Downloading { done: 25, total: 100 } };
        let paused = || Event::Paused { app: app(), download: Some(PausedDownload { done: 25, total: 100, id: 1 }), chosen: None };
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
        launcher.handle(Event::Paused { app: app(), download: None, chosen: None });
        launcher.handle(end(CANCELLED));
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

    /// One `run_ui` pass at a chosen input time, exactly like the native shell's callback order.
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
    fn a_paused_download_restores_its_named_request_for_resume() {
        use artcraft_launcher_core::protocol::{PausedDownload, VersionTrack};

        let (mut ui, sent, _) = launcher();
        let app = "photocraft";
        let chosen = Command::InstallChosen { app: app.into(), tag: "v0.4.0".into(), fallback: None };
        for track in [None, Some(VersionTrack::Stable), Some(VersionTrack::Nightly), Some(VersionTrack::Pinned("v0.3.0".into()))] {
            ui.chosen_installs.clear();
            ui.settings.versions.remove(app);
            if let Some(track) = track {
                ui.settings.versions.insert(app.into(), track);
            }
            ui.handle(Event::Paused { app: app.into(), download: None, chosen: Some("v0.4.0".into()) });
            assert!(!ui.chosen_installs.contains_key(app));
            ui.handle(Event::Paused { app: app.into(), download: Some(PausedDownload { done: 7, total: 64, id: 1 }), chosen: None });
            assert!(!ui.chosen_installs.contains_key(app));
            ui.handle(Event::Paused { app: app.into(), download: Some(PausedDownload { done: 7, total: 64, id: 1 }), chosen: Some("v0.4.0".into()) });
            assert_eq!(ui.chosen_installs.get(app), Some(&chosen));
            ui.chosen_installs.insert(app.into(), Command::InstallChosen { app: app.into(), tag: "v0.2.0".into(), fallback: Some("v0.3.0".into()) });
            ui.handle(Event::Paused { app: app.into(), download: Some(PausedDownload { done: 7, total: 64, id: 1 }), chosen: Some("v0.4.0".into()) });
            assert_eq!(ui.chosen_installs.get(app), Some(&chosen));
            assert!(sent.borrow().is_empty());
        }
        ui.resume_app(app);
        ui.flush_actions();
        assert_eq!(sent.borrow().as_slice(), &[chosen]);

        let agreed = Command::InstallChosen { app: app.into(), tag: "v0.4.0".into(), fallback: Some("v0.5.0".into()) };
        ui.chosen_installs.insert(app.into(), agreed.clone());
        ui.handle(Event::Paused { app: app.into(), download: Some(PausedDownload { done: 7, total: 64, id: 1 }), chosen: Some("v0.4.0".into()) });
        sent.borrow_mut().clear();
        ui.resume_app(app);
        ui.flush_actions();
        assert_eq!(sent.borrow().as_slice(), &[agreed]);
    }

    #[test]
    fn resume_installs_the_shown_download_when_it_is_no_longer_the_named_one() {
        use artcraft_launcher_core::protocol::PausedDownload;

        let (mut ui, sent, _) = launcher();
        let app = "photocraft";
        let paused = Some(PausedDownload { done: 7, total: 64, id: 1 });
        ui.handle(Event::Paused { app: app.into(), download: paused, chosen: Some("v0.4.0".into()) });
        ui.chosen_retry_allowed.insert(app.into(), Some(true));
        // A track change hides the named partial; the backend now shows an ordinary one.
        ui.handle(Event::Paused { app: app.into(), download: paused, chosen: None });
        // A refresh repeats the report.
        ui.handle(Event::Paused { app: app.into(), download: paused, chosen: None });
        ui.resume_app(app);
        ui.flush_actions();
        assert!(!sent.borrow().iter().any(|command| matches!(command, Command::InstallChosen { .. })), "{:?}", sent.borrow());
    }

    #[test]
    fn a_late_report_for_an_earlier_request_keeps_the_newer_one() {
        use artcraft_launcher_core::protocol::PausedDownload;

        let (mut ui, _, _) = launcher();
        let app = "photocraft";
        ui.install_chosen(app, "v0.3.0".into(), Some("v0.2.0".into()));
        ui.install_chosen(app, "v0.4.0".into(), Some("v0.5.0".into()));
        let newer = ui.chosen_installs.get(app).cloned();
        ui.handle(Event::Paused { app: app.into(), download: Some(PausedDownload { done: 7, total: 64, id: 1 }), chosen: Some("v0.3.0".into()) });
        assert_eq!(ui.chosen_installs.get(app).cloned(), newer, "a late report replaced the newer request");
        assert!(ui.entry(app).is_some_and(|e| e.paused.is_none()), "a late report showed the earlier download");
    }

    #[test]
    fn a_canceled_download_that_stays_keeps_its_request_until_it_is_gone() {
        use artcraft_launcher_core::protocol::PausedDownload;

        let (mut ui, _, _) = launcher();
        let app = "photocraft";
        ui.install_chosen(app, "v0.4.0".into(), Some("v0.5.0".into()));
        let held = ui.chosen_installs.get(app).cloned();
        ui.install_results.insert(app.into());
        // The partial could not be deleted, so it is still shown when the job ends.
        ui.handle(Event::Paused { app: app.into(), download: Some(PausedDownload { done: 7, total: 64, id: 1 }), chosen: Some("v0.4.0".into()) });
        ui.handle(Event::JobFinished { app: app.into(), result: Err(CANCELLED.into()) });
        assert_eq!(ui.chosen_installs.get(app).cloned(), held, "a canceled download still shown lost its request");
        // Another package format with no partial hides the download without deleting it.
        ui.handle(Event::Paused { app: app.into(), download: None, chosen: None });
        assert_eq!(ui.chosen_installs.get(app).cloned(), held, "a hidden download lost its request");
    }

    /// A named install that stops before downloading leaves the ordinary partial on display, with
    /// no tagged report before it. The backend reports the partial before the job's end.
    #[test]
    fn resume_installs_an_ordinary_download_after_a_named_install_failed_early() {
        use artcraft_launcher_core::protocol::PausedDownload;

        let (mut ui, sent, _) = launcher();
        let app = "photocraft";
        // As `install_chosen` leaves it, without a command already sent this frame.
        ui.chosen_installs.insert(app.into(), Command::InstallChosen { app: app.into(), tag: "v0.4.0".into(), fallback: None });
        ui.handle(Event::Paused { app: app.into(), download: Some(PausedDownload { done: 7, total: 64, id: 1 }), chosen: None });
        ui.handle(Event::JobFinished { app: app.into(), result: Err("The release has no package for this system.".into()) });
        sent.borrow_mut().clear();
        ui.resume_app(app);
        ui.flush_actions();
        assert!(!sent.borrow().iter().any(|command| matches!(command, Command::InstallChosen { .. })), "{:?}", sent.borrow());
    }

    /// Discard keeps the request by name, with its approved fallback, until the backend says the
    /// download was deleted.
    #[test]
    fn a_kept_discard_keeps_the_named_request_for_resume() {
        let (mut ui, sent, _) = launcher();
        let app = "photocraft";
        let agreed = Command::InstallChosen { app: app.into(), tag: "v0.4.0".into(), fallback: Some("v0.5.0".into()) };
        ui.chosen_installs.insert(app.into(), agreed.clone());
        ui.discarding.insert(app.into(), (9, Some(agreed.clone())));
        ui.handle(Event::DownloadDiscarded { app: app.into(), download: 9, deleted: false });
        assert_eq!(ui.chosen_installs.get(app), Some(&agreed), "a kept download lost its approved request");
        ui.resume_app(app);
        ui.flush_actions();
        assert_eq!(sent.borrow().as_slice(), std::slice::from_ref(&agreed));

        // A request by name made after the click is not the one the deleted download belonged to.
        let newer = Command::InstallChosen { app: app.into(), tag: "v0.3.0".into(), fallback: None };
        ui.discarding.insert(app.into(), (10, Some(agreed.clone())));
        ui.chosen_installs.insert(app.into(), newer.clone());
        ui.handle(Event::DownloadDiscarded { app: app.into(), download: 10, deleted: true });
        assert_eq!(ui.chosen_installs.get(app), Some(&newer), "an earlier discard cleared a newer request");

        ui.discarding.insert(app.into(), (11, Some(newer)));
        ui.handle(Event::DownloadDiscarded { app: app.into(), download: 11, deleted: true });
        assert!(!ui.chosen_installs.contains_key(app), "a deleted download kept its request");
    }

    #[test]
    fn resume_installs_an_ordinary_download_shown_after_an_empty_report() {
        use artcraft_launcher_core::protocol::PausedDownload;

        let (mut ui, sent, _) = launcher();
        let app = "photocraft";
        let paused = Some(PausedDownload { done: 7, total: 64, id: 1 });
        ui.handle(Event::Paused { app: app.into(), download: paused, chosen: Some("v0.4.0".into()) });
        // A track with no partial, then a track with an ordinary partial.
        ui.handle(Event::Paused { app: app.into(), download: None, chosen: None });
        ui.handle(Event::Paused { app: app.into(), download: paused, chosen: None });
        ui.resume_app(app);
        ui.flush_actions();
        assert!(!sent.borrow().iter().any(|command| matches!(command, Command::InstallChosen { .. })), "{:?}", sent.borrow());
    }

    #[test]
    fn a_named_retry_after_track_changes_keeps_its_version_and_fallback() {
        use artcraft_launcher_core::protocol::{PausedDownload, VersionTrack};

        let (mut ui, sent, ctx) = launcher();
        let app = "photocraft";
        let tag = "v0.4.0";
        let fallback = Some("v0.5.0".into());
        ui.install_chosen(app, tag.into(), fallback.clone());
        ui.flush_actions();
        frame(&mut ui, &ctx, 1.0);
        sent.borrow_mut().clear();
        let paused = Some(PausedDownload { done: 7, total: 64, id: 1 });
        ui.handle(Event::Paused { app: app.into(), download: paused, chosen: Some(tag.into()) });
        ui.chosen_retry_allowed.insert(app.into(), Some(true));
        ui.settings.versions.insert(app.into(), VersionTrack::Nightly);
        ui.handle(Event::Paused { app: app.into(), download: paused, chosen: None });
        ui.settings.versions.insert(app.into(), VersionTrack::Stable);
        ui.handle(Event::Paused { app: app.into(), download: None, chosen: None });

        ui.retry_chosen(app, tag);
        ui.flush_actions();

        assert_eq!(sent.borrow().as_slice(), &[Command::InstallChosen { app: app.into(), tag: tag.into(), fallback }]);
    }

    #[test]
    fn retrying_another_pinned_version_does_not_repeat_the_held_request_by_name() {
        use artcraft_launcher_core::protocol::PausedDownload;

        let (mut ui, sent, ctx) = launcher();
        let app = "photocraft";
        ui.install_chosen(app, "v0.4.0".into(), Some("v0.5.0".into()));
        ui.flush_actions();
        frame(&mut ui, &ctx, 1.0);
        let paused = Some(PausedDownload { done: 7, total: 64, id: 1 });
        ui.handle(Event::Paused { app: app.into(), download: paused, chosen: Some("v0.4.0".into()) });
        sent.borrow_mut().clear();

        ui.retry_chosen(app, "v0.6.0");
        ui.flush_actions();

        assert!(!sent.borrow().iter().any(|command| matches!(command, Command::InstallChosen { .. })), "{:?}", sent.borrow());
    }

    #[test]
    fn an_ordinary_attempt_clears_the_blocker_of_the_named_attempt_it_replaced() {
        use artcraft_launcher_core::protocol::{Blocker, InstallFailure};

        let (mut ui, _, _) = launcher();
        let app = "photocraft";
        let failure = Some(InstallFailure { blocker: Blocker::InstallerFailed, details: "MSI 1603".into() });
        let named = artcraft_launcher_core::release::Release { tag: "v0.4.0".into(), ..Default::default() };
        let ordinary = artcraft_launcher_core::release::Release { tag: "v0.5.0".into(), ..Default::default() };
        ui.install_chosen(app, "v0.4.0".into(), None);
        ui.handle(Event::BlockedForRelease { app: app.into(), release: named, named: true, retry_allowed: Some(true), failure: failure.clone() });
        assert!(ui.entry(app).is_some_and(|entry| entry.blocked.is_some()));

        ui.handle(Event::BlockedForRelease { app: app.into(), release: ordinary, named: false, retry_allowed: None, failure });

        assert!(!ui.chosen_installs.contains_key(app));
        assert!(ui.entry(app).is_some_and(|entry| entry.blocked.is_none()), "the replaced named attempt's blocker is still shown");
    }

    #[test]
    fn a_request_by_name_does_not_match_an_ordinary_download_on_display() {
        use artcraft_launcher_core::protocol::PausedDownload;

        let (mut ui, _, _) = launcher();
        let app = "photocraft";
        let paused = Some(PausedDownload { done: 7, total: 64, id: 1 });
        ui.install_chosen(app, "v0.4.0".into(), None);
        ui.handle(Event::Paused { app: app.into(), download: paused, chosen: Some("v0.4.0".into()) });
        assert!(ui.held_request_matches_shown_download(app));

        ui.handle(Event::Paused { app: app.into(), download: paused, chosen: None });

        assert!(!ui.held_request_matches_shown_download(app));
    }

    #[test]
    fn discarding_an_ordinary_download_keeps_a_request_by_name_for_another_one() {
        use artcraft_launcher_core::protocol::PausedDownload;

        let app = "photocraft";
        // A partial file (a nonzero id) is discarded once the backend confirms it; a download with
        // no file yet (id 0) is canceled at once.
        for download in [3, 0] {
            let (mut ui, _, _) = launcher();
            ui.install_chosen(app, "v0.4.0".into(), None);
            ui.handle(Event::Paused { app: app.into(), download: Some(PausedDownload { done: 7, total: 64, id: download }), chosen: None });
            assert!(!ui.held_request_matches_shown_download(app));

            ui.discard_shown_download(app, download);
            if download != 0 {
                assert_eq!(ui.discarding.get(app), Some(&(download, None)), "the discard is not tied to the download on display");
                ui.handle(Event::DownloadDiscarded { app: app.into(), download, deleted: true });
            }

            assert!(
                matches!(ui.chosen_installs.get(app), Some(Command::InstallChosen { tag, .. }) if tag == "v0.4.0"),
                "discarding ordinary download {download} forgot the request by name for another version"
            );
        }
    }

    #[test]
    fn downloading_again_waits_for_the_selected_discard_confirmation() {
        let (mut ui, sent, _) = launcher();
        let app = "photocraft";
        ui.download_again(app, 73);
        ui.flush_actions();
        assert_eq!(sent.borrow().as_slice(), &[Command::Discard { app: app.into(), download: 73 }]);
        ui.handle(Event::ReadyToInstall { app: app.into(), ready: true, id: 74 });
        ui.handle(Event::DownloadDiscarded { app: "cadcraft".into(), download: 73, deleted: true });
        ui.handle(Event::DownloadDiscarded { app: app.into(), download: 72, deleted: true });
        ui.flush_actions();
        assert_eq!(sent.borrow().len(), 1);
        assert!(ui.dialog.is_none());

        ui.handle(Event::DownloadDiscarded { app: app.into(), download: 73, deleted: true });
        ui.flush_actions();
        assert_eq!(sent.borrow().as_slice(), &[Command::Discard { app: app.into(), download: 73 }, Command::Install { app: app.into() }]);
        ui.handle(Event::DownloadDiscarded { app: app.into(), download: 73, deleted: true });
        ui.flush_actions();
        assert_eq!(installs(&sent), 1);
    }

    #[test]
    fn a_discard_that_deleted_nothing_ends_the_wait_without_installing() {
        let (mut ui, sent, _) = launcher();
        let app = "photocraft";
        ui.download_again(app, 73);
        ui.handle(Event::DownloadDiscarded { app: app.into(), download: 73, deleted: false });
        ui.flush_actions();
        assert_eq!(installs(&sent), 0, "a kept download was installed over");
        assert!(!ui.download_again.contains_key(app), "the click still waits for a confirmation");
        assert_eq!(ui.pending_toasts, [("The download couldn't be discarded. Try again.".to_string(), true)]);

        // A later confirmation of the same number belongs to no click.
        ui.handle(Event::DownloadDiscarded { app: app.into(), download: 73, deleted: true });
        ui.flush_actions();
        assert_eq!(installs(&sent), 0);

        ui.download_again(app, 74);
        ui.handle(Event::DownloadDiscarded { app: app.into(), download: 74, deleted: true });
        ui.flush_actions();
        assert_eq!(installs(&sent), 1);
    }

    #[test]
    fn catalog_event_adds_entries_in_suite_order_and_keeps_current_state() {
        let (mut ui, sent, _) = launcher();
        let id = ui.entries[0].app.id;
        ui.entries[0].detected = true;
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
    /// Moving to a new window preserves a queued toast that has not yet been shown.
    fn attaching_a_window_keeps_messages_still_waiting_to_be_shown() {
        let (mut launcher, _sent, ctx) = launcher();
        launcher.toast("PhotoCraft updated", false);
        launcher.attach(&ctx);
        assert_eq!(launcher.pending_toasts.len(), 1, "a message from logic is not tied to the old window");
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

    /// A release that comes back under the same tag with other files is a new try, so the last
    /// stop is cleared; the same release coming back keeps it.
    #[test]
    fn a_same_tag_release_with_other_assets_clears_the_last_stop() {
        use artcraft_launcher_core::protocol::{Blocker, InstallFailure, Origin};
        let (mut ui, _sent, _ctx) = launcher();
        let asset = |name: &str| artcraft_launcher_core::release::Asset { name: name.into(), ..Default::default() };
        let release = artcraft_launcher_core::release::Release { tag: "v0.5.0".into(), assets: vec![asset("a.msi")], ..Default::default() };
        let found = |release: &artcraft_launcher_core::release::Release| LatestRelease::Found(release.clone());
        ui.handle(Event::Latest { app: "photocraft".into(), latest: found(&release), from: Origin::GitHub });
        let failure = InstallFailure { blocker: Blocker::AppOpen, details: String::new() };
        ui.entry_mut("photocraft").unwrap().blocked = Some(failure.clone());
        ui.handle(Event::Latest { app: "photocraft".into(), latest: found(&release), from: Origin::GitHub });
        assert_eq!(ui.entry("photocraft").unwrap().blocked, Some(failure));
        let rebuilt = artcraft_launcher_core::release::Release { assets: vec![asset("b.msi")], ..release };
        ui.handle(Event::Latest { app: "photocraft".into(), latest: found(&rebuilt), from: Origin::GitHub });
        assert_eq!(ui.entry("photocraft").unwrap().blocked, None);
    }

    #[test]
    /// Official apps with no stable release display as Nightly-only, while community apps keep
    /// "Coming soon".
    fn nightly_only_status_text_distinguishes_official_from_community() {
        set_current(crate::i18n::Lang::EN);
        let official = AppEntry::new(artcraft_launcher_core::CraftApp::by_id("soundcraft").unwrap());
        let community = AppEntry::new(artcraft_launcher_core::CraftApp::by_id("solidcraft").unwrap());
        let no = crate::model::Stopped::No;
        assert_eq!(crate::model::entry_status_text(&official, &AppStatus::NoRelease, no, true), ("Nightly only".into(), crate::model::Tone::Info));
        assert_eq!(crate::model::entry_status_text(&community, &AppStatus::NoRelease, no, true), ("Coming soon".into(), crate::model::Tone::Faint));
    }

    /// An up-to-date app says a reinstall stopped only when the stopped try reinstalled the
    /// installed version.
    #[test]
    fn a_stopped_try_is_called_a_reinstall_only_for_the_installed_version() {
        use crate::model::Stopped;
        set_current(crate::i18n::Lang::EN);
        let entry = AppEntry::new(artcraft_launcher_core::CraftApp::by_id("photocraft").unwrap());
        let text = |stopped| crate::model::entry_status_text(&entry, &AppStatus::UpToDate, stopped, true).0;
        assert_eq!(text(Stopped::Reinstall), "Reinstall stopped");
        assert_eq!(text(Stopped::Other), "Install stopped");
        assert_eq!(crate::model::entry_status_text(&entry, &AppStatus::UpdateAvailable, Stopped::Other, true).0, "Update stopped");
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
}
