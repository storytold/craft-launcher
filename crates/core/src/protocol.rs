//! How the UI talks to a backend: the desktop backend installs apps; the web backend can only
//! look up releases and hand out download links.
//!
//! The UI sends [`Command`]s and drains [`Event`]s once per frame, so backends do their work on
//! threads (desktop) or futures (web) and never block a frame.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::platform::{PackageKind, Platform};
use crate::release::Release;
use crate::status::Installed;

/// Asks the backend to do something. Results arrive later as [`Event`]s.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Look up the latest releases. `force` skips the freshness window (the user pressed Refresh).
    CheckForUpdates {
        force: bool,
    },
    /// Look again at what's installed.
    Detect,
    /// Fetch published versions for the selector without starting an install.
    ListVersions {
        app: String,
    },
    /// Install or update an app to its latest release.
    Install {
        app: String,
    },
    /// A Developer Build `Install`/`Update` for exactly the build the person was shown (`offer` is
    /// the `Latest` release on its card). Refused before anything is reserved or fetched when
    /// the current offer differs in any way (tag, packages, checksums, sizes, addresses). Stable
    /// backends refuse it; `Install` keeps its app-only meaning for every channel.
    InstallOffer {
        app: String,
        offer: Box<Release>,
    },
    /// Install or update every app in `apps` together: their downloads run as for [`Command::Install`],
    /// but where the platform needs a permission prompt (polkit on Linux, elevation on Windows)
    /// the batch shares one prompt instead of one per app. Apps already running a job are left out.
    InstallAll {
        apps: Vec<String>,
    },
    /// `Install`, writing over what [`Event::Occupied`] reported. `path` is the path the user
    /// agreed to overwrite: if the install would now write somewhere else, nothing is replaced and
    /// the user is asked again.
    Replace {
        app: String,
        path: String,
    },
    /// `Install`, for the release `tag` the person picked by name in the version dialog. When it is
    /// older than the installed copy, the install goes back to it the way it goes back to a pinned
    /// version, also when `tag` is the latest release, whose track then goes on following new
    /// releases. Nothing is installed when the release to install is no longer `tag`. `fallback` is
    /// what the person agreed may be put back if going back fails ([`Event::GoBackFallback`]). A
    /// backend that can't go back refuses it.
    InstallChosen {
        app: String,
        tag: String,
        fallback: Option<WayBack>,
    },
    Uninstall {
        app: String,
    },
    /// Move an installed copy the launcher owns into `folder`, keeping the app usable if the
    /// move stops part way. Refused for a copy the system's installer or a package manager owns.
    Move {
        app: String,
        folder: String,
    },
    /// Move an installed Linux app to the package format `to` (an AppImage to a Flatpak, or back),
    /// when [`crate::format_switch::format_switch`] offers it: the latest release's `to` package is
    /// downloaded, checked against its checksum and installed, then looked for, and only then is
    /// the old copy removed the way `Uninstall` removes it. A failed install leaves the old copy
    /// as it was. The app's settings are not moved. Refused where the switch isn't on offer.
    SwitchFormat {
        app: String,
        to: PackageKind,
    },
    /// Start an installed app, passing `args` (the user's launch flags) on its command line.
    Launch {
        app: String,
        args: Vec<String>,
    },
    /// Show the installed app in the file manager.
    Reveal {
        app: String,
    },
    /// End the running processes started from the installed app (its windows and any background
    /// worker such as an MCP server). Without `force` the app is asked to end (SIGTERM, or a window
    /// close request on Windows), and what happens to unsaved work is up to the app. With `force`
    /// every process ends at once. [`Event::QuitFinished`] says how it went.
    Quit {
        app: String,
        force: bool,
    },
    /// Create a desktop shortcut for an installed app (Windows).
    CreateDesktopShortcut {
        app: String,
    },
    /// Pause a running download, keeping what's downloaded so far (`Install` resumes it).
    Pause {
        app: String,
    },
    /// Stop a running download, or throw away a paused one or one kept after a failed install.
    Cancel {
        app: String,
    },
    /// Download the newer ArtCraft Launcher, put it in place and restart into it.
    UpdateLauncher,
    /// Fetch the pictures of an app's details page (`core::details`), one [`Event::Screenshot`]
    /// each, the lead picture first. Pictures already saved on this machine arrive without
    /// touching the network. Asking again while they are on their way does nothing.
    FetchScreenshots {
        app: String,
    },
    /// While download statistics are paused, the desktop backend ignores this command, emits no
    /// events (including cached totals), and skips the automatic pass after update checks.
    /// When enabled, report the lifetime total with one [`Event::DownloadCount`] per app whose total
    /// is known: saved totals at once, then any older than a day asked again from GitHub at the
    /// lowest priority, skipped while the GitHub budget is short. The desktop backend also does
    /// this by itself after each update check. Asking again while one is running does nothing.
    FetchDownloadCounts,
    /// Change how the backend behaves.
    Configure(BackendOptions),
    /// The app ids in the order they are on screen. Downloads run one at a time, and those
    /// waiting go in this order.
    DownloadOrder(Vec<String>),

    /// Ask for the AI agents state (the gateway, the switch, the MCP clients).
    McpState,
    /// Let AI agents use the Craft apps (writes the gateway's app list), or stop them (removes the
    /// list and the client entries the launcher added).
    McpSetAgents {
        enabled: bool,
    },
    /// Add the one gateway entry to an MCP client's configuration, or remove it.
    McpSetClient {
        client: McpClient,
        added: bool,
    },
    /// Choose which installed apps agents can use: every one (`all`), or only `apps` (ids). The
    /// gateway's app list is written again to match.
    McpSetAccess {
        all: bool,
        apps: Vec<String>,
    },
    /// Change the folder agents work in. The gateway's app list is written again to match.
    McpSetWorkspace(McpWorkspaceChange),
    /// Quit an MCP client and start it again, so it loads the entry just added.
    McpRestartClient {
        client: McpClient,
    },
}

/// Parent folders for new installs. Existing installations keep their recorded location.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstallLocations {
    pub root: Option<String>,
    pub per_app: BTreeMap<String, String>,
}

impl InstallLocations {
    pub fn folder(&self, app: &str) -> Option<&str> {
        self.per_app.get(app).map(String::as_str).or(self.root.as_deref())
    }
}

/// Which published build to follow. A pinned version never changes on its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VersionTrack {
    #[default]
    Stable,
    Nightly,
    Pinned(String),
}

/// Settings the backend needs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackendOptions {
    pub install_locations: InstallLocations,
    /// Package formats to install, best first (empty: the platform default).
    pub kinds: Vec<PackageKind>,
    /// Per-app version choices; an absent entry follows stable releases.
    pub versions: BTreeMap<String, VersionTrack>,
    /// The launcher's own version choice.
    pub launcher_version: VersionTrack,
    /// Offer pre-releases (`0.6.0-rc.1`) as updates.
    pub prereleases: bool,
    /// Consent for the separate nightly context; never switches the stable install channel.
    pub nightly_enabled: bool,
    /// Downloads that may run at once (1 to 4; 0 for no limit).
    pub simultaneous_downloads: u8,
}

/// The answer to "what's the latest release of this app?".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LatestRelease {
    Found(Release),
    /// The repo exists but has no published release.
    None,
    /// Couldn't find out (offline, rate-limited, unreadable answer).
    Failed(String),
}

/// Nightly-only scheduling metadata. A previous success is not advanced by an offline,
/// budget-limited or server-limited attempt. This contains no install capability or body cache.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NightlyStatus {
    pub attempted_at: Option<i64>,
    pub verified_at: Option<i64>,
    /// Catalog/discovery retry deadline; may gate the page-wide refresh controls.
    pub retry_at: Option<i64>,
    /// This build’s verification wait, never a gate on catalog refresh or other apps.
    pub verification_retry_at: Option<i64>,
    /// Inclusive lower eligibility bound from the signed catalog's reconciliation, independent of
    /// lookup time: a clock before it (after rollback) is not current.
    pub valid_from: Option<i64>,
    /// Inclusive eligibility bound from the record and signed catalog, independent of lookup time.
    pub valid_until: Option<i64>,
    pub stale: bool,
    pub message: Option<String>,
}

impl NightlyStatus {
    /// Minimum seconds between two manual checks of the same app.
    pub const MANUAL_COALESCE: i64 = 60;

    /// Fallback freshness window; a signed source may impose an earlier eligibility bound.
    pub const FRESH_FOR: i64 = 6 * 60 * 60;

    pub fn current_verified_at(&self, now: i64) -> Option<i64> {
        self.verified_at.filter(|&at| {
            !self.stale
                && now >= at
                && now.saturating_sub(at) < Self::FRESH_FOR
                && self.valid_from.is_none_or(|from| now >= from)
                && self.valid_until.is_none_or(|until| now <= until)
        })
    }
}

/// An operation in the separate Nightly context; Open has no progress phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NightlyOperation {
    Open,
    Install,
    Uninstall,
}

/// What a running job is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobPhase {
    Downloading {
        done: u64,
        total: u64,
    },
    /// The connection dropped; trying again shortly, from where it stopped.
    Reconnecting {
        done: u64,
        total: u64,
    },
    Verifying,
    /// Another app is downloading; this one's download starts when its turn comes.
    Queued,
    /// The system's installer is busy with another app; this one goes next.
    Waiting,
    /// Waiting on the OS installer (MSI) or copying files.
    Installing,
    Removing,
    /// Copying an installed app to another folder.
    Moving,
}

/// A partly downloaded file waiting to be resumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PausedDownload {
    pub done: u64,
    /// 0 when unknown.
    pub total: u64,
}

/// The `JobFinished` error a paused job ends with (not a failure).
pub const PAUSED: &str = "paused";
/// What a job paused by a connection that keeps dropping says instead of plain [`PAUSED`]: the
/// download stopped where it was, and Resume continues it. Still a pause, not a failure
/// ([`is_paused`]), so the UI keeps the request that started the job and sends it again.
pub const PAUSED_BY_CONNECTION: &str = "The download paused because the connection keeps dropping. Press Resume to continue where it stopped.";
/// What a job says instead of [`PAUSED_BY_CONNECTION`] when no part of its download is on disk.
/// There is nothing to resume, so this is a failure and not a pause ([`is_paused`]).
pub const NOTHING_DOWNLOADED: &str =
    "Nothing was downloaded: the server couldn't be reached or didn't send the file. Check your connection, then try again.";
/// The `JobFinished` error a cancelled job ends with (not a failure).
pub const CANCELLED: &str = "cancelled";

/// The `JobFinished` error of an update that stopped because the app is running and
/// [`Command::Quit`] can end it. The UI offers that, and then the same update again.
pub const APP_RUNNING: &str = "app running";
/// The `JobFinished` error of an install whose system prompt (password, Windows Installer) the
/// user dismissed after the download finished (not a failure).
pub const INSTALL_CANCELLED: &str = "install cancelled";

/// Whether a `JobFinished` error means the job paused rather than failed: the download is kept
/// and Resume sends the request that started the job again ([`Command::InstallChosen`] included,
/// with the release and fallback the person agreed to). A pause ends a job as an error, so every
/// pause outcome is recognised here, in one place: never by matching the message where it is shown.
pub fn is_paused(error: &str) -> bool {
    error == PAUSED || error == PAUSED_BY_CONNECTION
}

/// Which service an app's release information came from (the footer names them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Origin {
    /// ArtCraft's release feed (storyteller-web), which polls GitHub for everyone.
    ArtCraftApi,
    /// GitHub directly: the fallback.
    GitHub,
}

impl Origin {
    pub fn label(self) -> &'static str {
        match self {
            Self::ArtCraftApi => "ArtCraft API",
            Self::GitHub => "GitHub",
        }
    }
}

/// Where release information came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// ArtCraft's release feed (storyteller-web), which polls GitHub for everyone.
    Feed,
    /// The GitHub REST API.
    GitHubApi,
    /// github.com release pages (no API quota; used whenever the API gave no answer, whether it
    /// was out of quota or couldn't be reached).
    GitHubPages,
    /// Saved answers from an earlier check.
    Cache,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Feed => "ArtCraft",
            Self::GitHubApi => "GitHub",
            Self::GitHubPages => "GitHub (release pages)",
            Self::Cache => "saved results",
        }
    }
}

/// What going back to an older version puts back if it fails, when the installed version has no
/// release of its own ([`Event::GoBackFallback`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WayBack {
    /// This published pre-release, with the installed copy's numbers.
    Release(String),
    /// Nothing: the installed release isn't published any more, so if going back fails the app
    /// is left uninstalled.
    Nothing,
}

/// Something the backend wants the UI to know.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A signed startup catalog has replaced the bundled app list.
    CatalogUpdated,
    Latest {
        app: String,
        latest: LatestRelease,
        /// The service this answer came from.
        from: Origin,
    },
    /// The published versions of an app (or the launcher), bounded to the latest 100.
    Versions {
        app: String,
        result: Result<Vec<Release>, String>,
    },
    /// How many times every file of every release of `app`'s own repository has been downloaded.
    DownloadCount {
        app: String,
        total: u64,
    },
    /// The latest ArtCraft Launcher release, when it's newer than this one.
    LauncherUpdate(Release),
    /// The new launcher is in place (or will be, once this one exits): quit now so it can start.
    LauncherRestarting,
    /// News and alerts from ArtCraft's release feed (replaces any earlier set).
    Notices {
        announcements: Vec<crate::notices::Notice>,
        alerts: Vec<crate::notices::Notice>,
    },
    Detected {
        app: String,
        installed: Option<Installed>,
    },
    Progress {
        app: String,
        phase: JobPhase,
    },
    /// A download is paused (by the user, by a lost connection, or left over from an earlier
    /// run) and can be resumed; `None` once there's no paused download.
    Paused {
        app: String,
        download: Option<PausedDownload>,
    },
    /// Whether a finished download is waiting because its install step failed; `Install` checks
    /// it again and goes straight to installing.
    ReadyToInstall {
        app: String,
        ready: bool,
    },
    /// Whether installing `app`'s latest release over the installed copy would go ahead: the copy
    /// isn't one the launcher leaves to whatever installed it (a system binary, a repository
    /// package), the release is on the chosen version track, and it has a package that can
    /// replace the copy the way it was installed (an AppImage with an AppImage, an MSI with an
    /// MSI), or the copy is a repository Flatpak that `flatpak update` refreshes. Only sent while
    /// a copy is installed. When the release or the copy changes, it comes in the same batch as,
    /// and before, the `Latest` or `Detected` that says so, so no update is offered, announced or
    /// started automatically before this is known; when only the plan changes (a settings change,
    /// a check or an install ending), it comes on its own.
    Installable {
        app: String,
        installable: bool,
    },
    /// A new install stopped before downloading because `path` already exists and the launcher
    /// didn't put it there. `Command::Replace` installs over it.
    Occupied {
        app: String,
        path: String,
    },
    /// Going back from the installed `installed` (a version with no release of its own) to
    /// `chosen` stopped before changing anything: if it fails, only `fallback` can be put back, a
    /// published pre-release with the installed numbers, or nothing at all (a release since
    /// withdrawn). `Command::InstallChosen` with `fallback` goes ahead once the person agrees.
    GoBackFallback {
        app: String,
        installed: String,
        chosen: String,
        fallback: WayBack,
    },
    /// A job ended: `Ok` carries a short success message, `Err` what went wrong.
    /// Clears the app's in-progress job phase in the UI.
    JobFinished {
        app: String,
        result: Result<String, String>,
    },
    /// A reserved Nightly job ended. Queued before another job for the same app can start.
    NightlyJobFinished {
        app: String,
        operation: NightlyOperation,
        result: Result<String, String>,
    },
    /// The request never acquired a reservation and does not own progress.
    NightlyJobRefused {
        app: String,
        operation: NightlyOperation,
        error: String,
    },
    /// An installed app that [`Command::Quit`] can end started or stopped running. The desktop
    /// backend looks every few seconds.
    Running {
        app: String,
        running: bool,
    },
    /// [`Command::Quit`] ended: `Ok(true)` when the app was running and has ended, `Ok(false)` when
    /// nothing was running, `Err` when something is still running. `forced` is the command's `force`.
    QuitFinished {
        app: String,
        forced: bool,
        result: Result<bool, String>,
    },
    /// A short status toast that is not tied to an install/uninstall job phase
    /// (e.g. creating a desktop shortcut). Does not clear `Progress` state.
    Notice {
        app: String,
        result: Result<String, String>,
    },
    /// A message the person must not miss: it stays on screen until they acknowledge it. Sent
    /// before the `JobFinished` of the job it belongs to, whose `Ok` text is the same message.
    Acknowledge {
        app: String,
        message: String,
    },
    /// Showing the installed Nightly copy failed. This side action does not own a job phase.
    NightlyRevealFailed {
        app: String,
        error: String,
    },
    /// One picture of an app's details page, or why it couldn't be had (offline, not published,
    /// not a JPEG). `key` is the [`crate::details::Shot::key`].
    Screenshot {
        app: String,
        key: String,
        result: Result<Vec<u8>, String>,
    },
    NightlyStatus {
        app: String,
        status: NightlyStatus,
    },
    /// A sweep could not load/store scheduling metadata, or that same condition recovered.
    /// This does not resolve other storage or ownership refusals.
    NightlyScheduling {
        app: String,
        result: Result<(), String>,
    },
    CheckStarted,
    CheckFinished {
        /// Unix seconds.
        at: i64,
        source: Source,
        /// GitHub refused more API calls until this time (Unix seconds).
        rate_limited_until: Option<i64>,
    },

    /// The AI agents state: the gateway, the switch and the MCP clients. Sent when Settings asks,
    /// after detection and after any change.
    Mcp {
        agents: McpAgents,
    },
    /// An AI agents operation failed (e.g. writing a client configuration). Carries a short, user-facing
    /// message; the UI shows it as an error toast so a failed toggle is never silent.
    McpError {
        message: String,
    },
}

/// An MCP client the launcher can add the gateway entry to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum McpClient {
    ClaudeDesktop,
    ClaudeCode,
    Cursor,
    LmStudio,
}

/// One MCP client on this machine: whether it looks installed, and whether our entry is in it.
#[derive(Clone, Debug, PartialEq)]
pub struct McpClientState {
    pub client: McpClient,
    pub name: String,
    pub installed: bool,
    pub added: bool,
    /// The launcher can quit and start it again ([`Command::McpRestartClient`]).
    pub restartable: bool,
}

/// One installed app agents can work with, and whether the person lets them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpAppAccess {
    pub id: String,
    pub name: String,
    pub allowed: bool,
}

/// Which installed apps agents can use: every one (`all`, with those installed later), or only
/// the ones marked `allowed`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpAccess {
    pub all: bool,
    pub apps: Vec<McpAppAccess>,
    /// Whether the choice can be changed here. It is `false` until the gateway checks the list on
    /// each call: a gateway that is already running keeps the apps it started with, so a change
    /// would not take an app away from it.
    pub editable: bool,
}

/// The folder agents work in: the apps open and save files for them only there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpWorkspace {
    /// The folder in use, as text; empty when the system names no Documents folder.
    pub folder: String,
    /// The person chose it (not the default folder).
    pub custom: bool,
    /// Each app works in a folder of its own inside it.
    pub per_app: bool,
    /// Why some apps have no folder now, and so are left out of what agents can use.
    pub problem: Option<String>,
}

/// One change to [`McpWorkspace`]. The other part stays as saved, so two quick changes don't undo
/// each other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpWorkspaceChange {
    /// The folder to use; `None` is the default one.
    Folder(Option<String>),
    PerApp(bool),
}

/// AI agents and the Craft apps: the `craft-ai-mcp` gateway (found beside the launcher?), the
/// switch, and the MCP clients.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct McpAgents {
    /// Whether AI agents are enabled for this build: the `AI-MCP` flag is on in
    /// `ArtCraft/flags.toml` or `CRAFT_FLAGS`. It is off by default.
    pub flag_on: bool,
    pub gateway_found: bool,
    pub enabled: bool,
    /// How many installed apps agents can reach (those with a CLI that the person allows).
    pub apps: usize,
    /// The installed apps with a CLI, and the person's choice among them.
    pub access: McpAccess,
    pub workspace: McpWorkspace,
    pub clients: Vec<McpClientState>,
    /// The gateway clients start, while agents are on: what Copy puts in a configuration.
    pub gateway: Option<String>,
}

/// Optional launcher surfaces gated by `craft-flags` (`ArtCraft/flags.toml` or `CRAFT_FLAGS`).
/// Every flag defaults to `false` on Stable until explicitly enabled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FeatureFlags {
    /// Extensions (`craft.ing`) marketplace tab, Settings item, Search group, and community CTA.
    pub extensions: bool,
    /// Settings -> AI connections category (`AI-CONNECTIONS`).
    pub ai_connections: bool,
    /// ThemeCraft live sync and Theme dropdown in Settings -> Appearance (`THEMECRAFT-SYNC`).
    pub themecraft_sync: bool,
}

/// What a backend can do on this platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Install, update, remove and launch apps (desktop). Without it the UI offers downloads.
    pub manage_apps: bool,
    /// What "show in file manager" is called here (`Show in Finder`).
    pub reveal_label: &'static str,
    /// The launcher can update itself in place and restart (an installed build, not a dev build or
    /// a Flatpak from anywhere but the release bundle), and the newer release has the file this copy
    /// updates from. Without it the UI offers the download instead. A backend may only know this
    /// once it has found a newer launcher, so the UI reads
    /// it again on [`Event::LauncherUpdate`].
    pub self_update: bool,
    /// Offer "Add desktop shortcut" for installed apps (Windows desktop only).
    pub desktop_shortcuts: bool,
}

/// Run a reply worker and wake its receiver after the sender has been dropped, even on unwind.
/// A receiver that polls only on repaint needs to see disconnection on that very frame.
pub fn run_reply_worker<S>(sender: S, wake: impl Fn(), work: impl FnOnce(S)) {
    struct Wake<F: Fn()>(F);
    impl<F: Fn()> Drop for Wake<F> {
        fn drop(&mut self) {
            (self.0)();
        }
    }
    let _wake = Wake(wake);
    work(sender);
}

/// The UI's view of a backend.
pub trait Backend {
    /// Fetch one read-only marketplace page when the user opens Extensions. Implementations that
    /// run asynchronously wake the UI when the reply is sent or the channel closes.
    fn extension_catalog(&self, _offset: u32) -> Result<crate::extensions::CatalogReply, String> {
        Err("Marketplace browsing is unavailable.".to_owned())
    }

    /// The catalog kept by the last [`Backend::save_extension_catalog`], so Extensions can show
    /// listings at once while it asks for fresh ones. Must be quick: one small local read.
    fn saved_extension_catalog(&self) -> Option<crate::extensions::CatalogPage> {
        None
    }

    /// Keeps a whole catalog, read from the first page on, for the next launch. Must not block.
    fn save_extension_catalog(&self, _catalog: &crate::extensions::CatalogPage) {}

    /// Starts fetching craft.ing's featured list, which names the cover of each featured listing
    /// ([`crate::extensions::CatalogPage::apply_featured`]). `None` when this backend has none.
    /// Must not block; wakes the UI when the reply arrives or the channel closes.
    fn extension_featured(&self) -> Option<crate::extensions::FeaturedReply> {
        None
    }

    /// Starts fetching listing thumbnails from `urls` ([`crate::extensions::Listing::thumbnail_url`]);
    /// each is answered once on the reply. `None` when this backend fetches no pictures. Must not
    /// block; wakes the UI as replies arrive and when the channel closes.
    fn extension_thumbnails(&self, _urls: Vec<String>) -> Option<crate::extensions::ThumbnailReply> {
        None
    }

    /// Admitted mutation/Open jobs, including the gap before their first progress event.
    /// Must be a cheap in-memory query; metadata discovery is not an active job.
    fn has_active_jobs(&self) -> bool {
        false
    }

    /// Create an independent context using the same backend implementation.
    fn nightly_context(&self) -> Option<Box<dyn Backend>> {
        None
    }

    /// Whether this stable backend already knows if new Nightly builds can be installed on this
    /// platform, without constructing [`Backend::nightly_context`]. `None` defers to the nightly
    /// context's [`Backend::nightly_available`].
    fn nightly_installs_available(&self) -> Option<bool> {
        None
    }

    /// Cheap local check for whether retained Nightly installs or pending recovery files exist on
    /// disk, so the UI initializes [`Backend::nightly_context`] at startup even when
    /// `nightly_enabled` is false. Must not construct HTTP clients or spawn background workers.
    fn has_nightly_records(&self) -> bool {
        false
    }

    /// Whether this (nightly) context can discover and install new pre-release builds: the
    /// platform's Nightly signing trust is configured. Without it the UI offers neither, while
    /// copies already installed stay manageable. Backends with no signing trust of their own
    /// (test doubles) can install whatever they are asked to.
    fn nightly_available(&self) -> bool {
        true
    }
    fn send(&mut self, command: Command);
    /// Events since the last call, oldest first.
    fn poll(&mut self) -> Vec<Event>;
    /// The package format the running launcher was installed as, which updating itself
    /// downloads. `None` while unknown (the desktop finds out once a newer launcher is out) or
    /// where it doesn't update itself.
    fn launcher_kind(&self) -> Option<PackageKind> {
        None
    }
    fn capabilities(&self) -> Capabilities;
    /// Feature flags for optional launcher surfaces (all off by default on Stable).
    fn feature_flags(&self) -> FeatureFlags {
        FeatureFlags::default()
    }
    /// The machine apps would be installed on (on the web: the visitor's, best guess).
    fn platform(&self) -> Option<Platform>;
    /// A release page where a visitor can choose a download when the browser conceals their CPU.
    fn manual_download_page(&self, _release: &Release) -> Option<String> {
        None
    }
    /// The cached package format and published bytes the next install would download.
    /// Unknown until the backend has planned it; this must never perform installer discovery.
    fn download_size(&self, _app: &str) -> Option<(PackageKind, u64)> {
        None
    }
    /// Unix seconds now.
    fn now(&self) -> i64;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_folders_inherit_the_default_unless_the_app_has_an_override() {
        let mut locations = InstallLocations::default();
        assert_eq!(locations.folder("photocraft"), None);
        locations.root = Some("/Volumes/Craft".into());
        locations.per_app.insert("photocraft".into(), "/Volumes/Photo".into());
        assert_eq!(locations.folder("photocraft"), Some("/Volumes/Photo"));
        assert_eq!(locations.folder("filmcraft"), Some("/Volumes/Craft"));
        locations.per_app.remove("photocraft");
        assert_eq!(locations.folder("photocraft"), Some("/Volumes/Craft"));
    }

    #[test]
    fn old_backend_options_keep_system_install_locations() {
        let options: BackendOptions = serde_json::from_str(r#"{"kinds":[],"prereleases":true}"#).unwrap();
        assert!(options.prereleases);
        assert_eq!(options.install_locations, InstallLocations::default());
    }
}
