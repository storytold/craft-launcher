//! [`NativeBackend`]: the desktop implementation of the UI's [`Backend`].

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use artcraft_launcher_core::catalog::{LAUNCHER, LAUNCHER_ID};
use artcraft_launcher_core::feed::{Feed, FeedAnswer};
use artcraft_launcher_core::platform::{Arch, Os, Platform, pick_asset};
use artcraft_launcher_core::protocol::{
    Backend, BackendOptions, CANCELLED, Capabilities, Command, Event, INSTALL_CANCELLED, JobPhase, LatestRelease, NOTHING_DOWNLOADED,
    NightlyOperation, Origin, PAUSED_BY_CONNECTION, PausedDownload, Source, VersionTrack, WayBack, is_paused, run_reply_worker,
};
use artcraft_launcher_core::release::{Asset, Priority, Release, ReleaseQuery};
use artcraft_launcher_core::{CraftApp, Installed, PackageKind, version};

use crate::feed_throttle::{self, FeedThrottle, Outcome};
use crate::http::{self, FeedError, Http, Stop};
use crate::install::{self, Job};
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::process;
use crate::source::{GitHubSource, ReleaseSource};

/// The longest the launcher's own update waits for other installs to end before it gives up
/// (it can be cancelled sooner).
const RESTART_WAIT: Duration = Duration::from_secs(10 * 60);
/// Automatic checks closer together than this reuse the last answers. The UI asks every five
/// minutes; this stops a burst of requests (refresh, focus, timers) from repeating work.
const FRESH_FOR: i64 = 4 * 60;
/// An app following the nightly is asked about at most this often: nightlies come once a night.
const NIGHTLY_TRACK_EVERY: i64 = 3 * 60 * 60;
/// A forced check this soon after the last check reuses its GitHub answers (#713).
const FORCED_REUSE: i64 = 2 * 60;
/// Once every app has loaded, GitHub is asked about an app the feed can't vouch for at most this
/// often (pressing Refresh asks right away).
const GITHUB_FALLBACK_EVERY: i64 = 60 * 60;
/// Until every app has loaded once, GitHub may be asked a little more eagerly.
const EARLY_GITHUB_EVERY: i64 = 5 * 60;
/// Tries at the feed per check (after the very first poll). The pause between tries is the
/// [`FeedThrottle`]'s: seconds during the first load, so a check retries; a minute or more after
/// that, so a check then tries once and the retries come from the next checks.
const FEED_ATTEMPTS: usize = 3;
/// The longest a check waits on the [`FeedThrottle`] before carrying on without the feed.
const MAX_THROTTLE_WAIT: i64 = 10;
/// After everything has loaded, the feed counts as seriously failed (and GitHub takes over)
/// only after this many checks in a row without an answer…
const SERIOUS_FEED_FAILURES: u32 = 3;
/// …and this long without a good answer.
const SERIOUS_FEED_OUTAGE: i64 = 60 * 60;
/// Requests in flight at once during a check.
const WORKERS: usize = 4;

type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct DownloadSize {
    revision: u64,
    plan: Option<(PackageKind, u64)>,
    // Last reported target, independent of the cached plan revision.
    target: Option<(std::path::PathBuf, u64)>,
}

impl DownloadSize {
    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.plan = None;
    }
}

#[derive(Default)]
struct ProcessLifecycle {
    // Held for admission, restart claiming, and detection publication. Keys retain the
    // channel: Stable and Nightly may operate on the same app without colliding.
    jobs: Mutex<HashMap<String, Arc<Stop>>>,
    restarting: AtomicBool,
    // Bounded by admitted catalog app identities. Kept after retirement to reject ABA
    // snapshots even when rollback restores an identical manifest record.
    revisions: Mutex<HashMap<String, u64>>,
}
/// Where installed copies are looked for besides the launcher's own records: the system. Tests
/// look only at the records and a stub, so a copy installed on the machine running them (a
/// Flatpak, a distro package, an AppImage) can't change what they see.
#[derive(Clone)]
enum HostDetection {
    System,
    #[cfg(test)]
    Stub(HostStub),
    #[cfg(test)]
    Counting {
        snapshots: Arc<std::sync::atomic::AtomicUsize>,
        detect: HostStub,
    },
}

/// What a test says is installed on the machine, besides the launcher's records.
#[cfg(test)]
type HostStub = Arc<dyn Fn(&CraftApp) -> Option<Installed> + Send + Sync>;

impl HostDetection {
    fn snapshot(&self) -> crate::detect::Snapshot {
        match self {
            Self::System => crate::detect::Snapshot::take(),
            #[cfg(test)]
            Self::Stub(_) => crate::detect::Snapshot::default(),
            #[cfg(test)]
            Self::Counting { snapshots, .. } => {
                snapshots.fetch_add(1, Ordering::SeqCst);
                crate::detect::Snapshot::default()
            }
        }
    }

    fn detect(&self, app: &CraftApp, manifest: &Manifest, snapshot: &crate::detect::Snapshot) -> Option<Installed> {
        match self {
            Self::System => crate::detect::detect(app, manifest, snapshot),
            #[cfg(test)]
            Self::Stub(host) | Self::Counting { detect: host, .. } => crate::detect::from_manifest(app, manifest)
                .or_else(|| host(app).map(|found| crate::detect::with_recorded_release(found, manifest.releases.get(app.id)))),
        }
    }

    /// What the system itself has registered of `app`, leaving out the launcher's own records: the
    /// copy a Windows Installer package just put in.
    fn registered(&self, app: &CraftApp) -> Option<Installed> {
        match self {
            Self::System => crate::detect::detect(app, &Manifest::default(), &self.snapshot()),
            #[cfg(test)]
            Self::Stub(host) | Self::Counting { detect: host, .. } => host(app),
        }
    }
}

#[derive(Clone, Debug)]
struct StaticBytes(&'static [u8]);

impl PartialEq for StaticBytes {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0) || self.0 == other.0
    }
}

impl Eq for StaticBytes {}

/// Snapshot of the catalog's user-visible data that the UI reacts to on [`Event::CatalogUpdated`].
/// Compared across `hosted_catalog::load_once` calls so we only emit [`Event::CatalogUpdated`]
/// (which asks the UI to re-run `Command::Detect`) when the catalog actually changed.
#[derive(Clone, Debug, Eq)]
struct CatalogSignature {
    apps: &'static [CraftApp],
    details: Vec<Option<&'static artcraft_launcher_core::details::AppDetails>>,
    icons: Vec<Option<StaticBytes>>,
    nightly_icons: Vec<Option<StaticBytes>>,
}

impl PartialEq for CatalogSignature {
    fn eq(&self, other: &Self) -> bool {
        (std::ptr::eq(self.apps, other.apps) || self.apps == other.apps)
            && self.details == other.details
            && self.icons == other.icons
            && self.nightly_icons == other.nightly_icons
    }
}

impl CatalogSignature {
    fn current() -> Self {
        let apps = artcraft_launcher_core::hosted_catalog::apps();
        let details = apps.iter().map(|a| artcraft_launcher_core::details::AppDetails::by_id(a.id)).collect();
        let icons = apps.iter().map(|a| artcraft_launcher_core::catalog::app_icon_png(a.id).map(StaticBytes)).collect();
        let nightly_icons = apps.iter().map(|a| artcraft_launcher_core::catalog::nightly_icon_png(a.id).map(StaticBytes)).collect();
        Self { apps, details, icons, nightly_icons }
    }
}

#[derive(PartialEq, Eq)]
enum Admission {
    Reserved,
    AlreadyActive,
    Restarting,
}

struct Shared {
    /// Immutable: Configure cannot turn the stable backend into a nightly installer.
    channel: artcraft_launcher_core::nightly::InstallChannel,
    host: HostDetection,
    events: Mutex<Vec<Event>>,
    /// Held while an app's latest release or installed copy changes and its [`Event::Installable`]
    /// is worked out and queued, so no answer from older state lands after a newer one. Always
    /// taken first, before any other lock here.
    reporting: Mutex<()>,
    /// Held while a report of what an app's install would download is worked out and sent
    /// ([`report_partial`]), so one worked out from older settings or state can't land after a newer
    /// one. Taken before `reporting`.
    planning: Mutex<()>,
    /// What this system could install, and when that was asked ([`Shared::system_kinds`]).
    system: Mutex<Option<(Instant, install::SystemKinds)>>,
    waker: Waker,
    latest: Mutex<HashMap<String, Release>>,
    nightly_verified: Mutex<HashMap<String, crate::nightly::VerifiedRelease>>,
    nightly_listings: Mutex<HashMap<String, crate::nightly_lookup::Listing>>,
    nightly_state: Mutex<crate::nightly_lookup::State>,
    #[cfg(test)]
    nightly_detection_observer: Mutex<Option<ReviewDetectionHook>>,
    #[cfg(test)]
    nightly_catalog_fixture: Mutex<Option<Feed>>,
    download_sizes: Mutex<HashMap<String, DownloadSize>>,
    /// The format a paused [`Command::SwitchFormat`] was downloading, per app: the kept download
    /// is that format's package, so it is what is reported, resumed and thrown away. Cleared when
    /// the next job for the app ends, or when the download is thrown away.
    paused_switches: Mutex<HashMap<String, PackageKind>>,
    installed: Mutex<HashMap<String, Installed>>,
    jobs: Mutex<HashMap<String, Arc<Stop>>>,
    /// The place of an app's job among the folders that others move or install into
    /// ([`crate::relocate::reserve`]). Held until the job has reported where the app is now: no
    /// record names a Windows Installer copy.
    places: Mutex<HashMap<String, crate::relocate::Reserved>>,
    /// Process lifetime is shared; per-channel installed state and job views are not.
    lifecycle: Arc<ProcessLifecycle>,
    manifest: Mutex<Manifest>,
    options: Mutex<BackendOptions>,
    checking: AtomicBool,
    /// A download-count pass is running ([`crate::download_counts`]).
    counting: AtomicBool,
    /// A detection pass is running; another request waits for the next one.
    detecting: AtomicBool,
    /// A Nightly detection request arrived while a pass was already running.
    detect_pending: AtomicBool,
    last_check: Mutex<Option<i64>>,
    /// When a forced check last asked GitHub (Unix seconds), for [`FORCED_REUSE`].
    last_forced: Mutex<Option<i64>>,
    /// Set while a check the user pressed reuses the last forced check's answers: it still looks
    /// past a feed that is behind GitHub, so it can't swap GitHub's newer answer for the feed's.
    reusing_forced: AtomicBool,
    /// The newer ArtCraft Launcher release, once a check has found one, with the repo that check
    /// read it from (the feed's rename, if any): its download links must be that repo's.
    launcher_release: Mutex<Option<(Release, String)>>,
    /// How this launcher is installed, when it can replace itself. Worked out on the check thread
    /// just before a newer launcher is announced: finding out can ask the host's Flatpak, which
    /// mustn't hold up the first frame.
    self_install: OnceLock<Option<crate::self_update::Install>>,
    /// Whether this copy can update itself ([`crate::self_update::is_self_updating`]: on Windows,
    /// only a signed copy). Worked out with `self_install`.
    self_updating: OnceLock<bool>,
    /// When GitHub was last asked about each app (Unix seconds), to keep the fallback rare.
    github_asked: Mutex<HashMap<String, i64>>,
    /// Apps with an answer (a release or "none yet") from either service.
    answered: Mutex<std::collections::HashSet<String>>,
    /// Every app has had an answer at least once: from then on GitHub is asked sparingly.
    loaded: AtomicBool,
    /// Checks in a row in which the feed didn't answer.
    feed_failures: Mutex<u32>,
    /// When the feed last answered (Unix seconds).
    feed_ok_at: Mutex<Option<i64>>,
    /// How often ArtCraft's API may be called.
    feed_throttle: Mutex<FeedThrottle>,
    /// Last verified `feed.json` parsed from disk, keyed by its SHA-256 so repeated checks
    /// against an unchanged cache skip JSON parsing, Ed25519 verification, and TOML parsing.
    cached_feed: FeedCacheMemo,
    /// Apps whose details pictures are on their way (a second request meanwhile does nothing).
    pictures_busy: Mutex<std::collections::HashSet<&'static str>>,
    /// The catalog last observed/emitted to the UI, so [`Event::CatalogUpdated`] is only sent when
    /// the catalog actually changed.
    catalog: Mutex<CatalogSignature>,
    /// A command made a newer observation of the host while the background scan ran.
    mcp_refreshed: AtomicBool,
    /// AI agents commands not yet run, oldest first.
    mcp_queue: Mutex<VecDeque<Command>>,
}

#[derive(Clone, Copy)]
enum BusyFlag {
    Checking,
    Detecting,
}

struct BusyGuard {
    shared: Arc<Shared>,
    flag: BusyFlag,
    disarmed: bool,
}

impl BusyGuard {
    fn new(shared: Arc<Shared>, flag: BusyFlag) -> Self {
        Self { shared, flag, disarmed: false }
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        if self.disarmed {
            return;
        }
        let flag = match self.flag {
            BusyFlag::Checking => &self.shared.checking,
            BusyFlag::Detecting => &self.shared.detecting,
        };
        flag.store(false, Ordering::SeqCst);
    }
}

struct NightlyCheckLease(Arc<Shared>);
impl Drop for NightlyCheckLease {
    fn drop(&mut self) {
        self.0.nightly_state.lock().unwrap_or_else(PoisonError::into_inner).finish();
        self.0.checking.store(false, Ordering::SeqCst);
    }
}

struct JobGuard {
    shared: Arc<Shared>,
    app_id: String,
    completion: Option<Event>,
}

impl JobGuard {
    fn finish_nightly(mut self, operation: NightlyOperation, result: Result<String, String>) {
        let shared = self.shared.clone();
        self.completion = Some(Event::NightlyJobFinished { app: self.app_id.clone(), operation, result });
        drop(self);
        (shared.waker)();
    }
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        // Before the locks below: a new place is asked for while the running ones are locked, and
        // that reads the jobs.
        let place = self.shared.places.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.app_id);
        drop(place);
        let _reporting = self.shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
        let mut process = self.shared.lifecycle.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut jobs = self.shared.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        // Polling and admission must both see either the active job or its completion.
        // Keep admission excluded until completion precedes any next job's progress.
        let mut events = self.shared.events.lock().unwrap_or_else(PoisonError::into_inner);
        jobs.remove(&self.app_id);
        let key = self.shared.job_key(&self.app_id);
        process.remove(&key);
        // The end counts too: a detection that began inside this job read the app as the job
        // had not left it yet, and a job need not change a record (a Windows Installer move).
        self.shared.advance_revision(&key);
        if let Some(completion) = self.completion.take() {
            events.push(completion);
            #[cfg(test)]
            REVIEW_AFTER_JOB_COMPLETION.with(|hook| {
                if let Some(hook) = hook.borrow_mut().take() {
                    hook();
                }
            });
        }
    }
}

/// How long the installability answer trusts what this system could install ([`Shared::system_kinds`]).
const SYSTEM_KINDS_FOR: Duration = Duration::from_secs(60);

impl Shared {
    fn job_key(&self, app: &str) -> String {
        if self.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly { format!("nightly:{app}") } else { app.to_owned() }
    }
    fn reserve_job(&self, app: &str, stop: Arc<Stop>) -> Admission {
        let _reporting = self.reporting.lock().unwrap_or_else(PoisonError::into_inner);
        let mut process = self.lifecycle.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let key = self.job_key(app);
        if jobs.contains_key(app) || process.contains_key(&key) {
            return Admission::AlreadyActive;
        }
        if self.lifecycle.restarting.load(Ordering::SeqCst) {
            return Admission::Restarting;
        }
        self.advance_revision(&key);
        jobs.insert(app.to_owned(), stop.clone());
        process.insert(key, stop);
        Admission::Reserved
    }

    /// Holds `place` for the running job of `app`, until that job is over ([`JobGuard`]).
    fn hold(&self, app: &CraftApp, place: crate::relocate::Reserved) {
        self.places.lock().unwrap_or_else(PoisonError::into_inner).insert(app.id.to_string(), place);
    }

    fn store_latest(&self, app: &str, release: &Release) {
        let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        if latest.get(app) != Some(release) {
            latest.insert(app.to_string(), release.clone());
            self.invalidate_download_size(app);
        }
    }

    fn store_detected(&self, app: &str, found: Option<&Installed>) {
        let mut installed = self.installed.lock().unwrap_or_else(PoisonError::into_inner);
        if installed.get(app) != found {
            match found {
                Some(i) => installed.insert(app.to_string(), i.clone()),
                None => installed.remove(app),
            };
            self.invalidate_download_size(app);
        }
    }

    fn invalidate_download_size(&self, app: &str) {
        self.download_sizes.lock().unwrap_or_else(PoisonError::into_inner).entry(app.to_string()).or_default().invalidate();
    }

    /// Emits [`Event::CatalogUpdated`] only when `current` differs from the catalog this backend
    /// already observed or reported.
    fn emit_catalog_if_changed(&self, current: CatalogSignature) -> bool {
        let mut last = self.catalog.lock().unwrap_or_else(PoisonError::into_inner);
        if *last == current {
            return false;
        }
        *last = current;
        drop(last);
        self.emit(Event::CatalogUpdated);
        true
    }

    fn download_revision(&self, app: &str) -> u64 {
        self.download_sizes.lock().unwrap_or_else(PoisonError::into_inner).entry(app.to_string()).or_default().revision
    }

    fn report_download(
        &self,
        app: &str,
        revision: u64,
        plan: Option<(PackageKind, u64)>,
        target: Option<(std::path::PathBuf, u64)>,
        download: Option<PausedDownload>,
        ready: bool,
    ) -> bool {
        {
            let mut sizes = self.download_sizes.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(cached) = sizes.get_mut(app).filter(|cached| cached.revision == revision) else {
                return false;
            };
            cached.plan = plan;
            cached.target = target;
            let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
            events.push(Event::Paused { app: app.to_string(), download });
            events.push(Event::ReadyToInstall { app: app.to_string(), ready });
        }
        (self.waker)();
        true
    }

    /// Marks that a job took the app of `key` up, or ended: what was read of it before is old.
    fn advance_revision(&self, key: &str) {
        let mut revisions = self.lifecycle.revisions.lock().unwrap_or_else(PoisonError::into_inner);
        let revision = revisions.entry(key.to_owned()).or_default();
        *revision = revision.wrapping_add(1);
    }

    fn job_revision(&self, app: &str) -> u64 {
        self.lifecycle.revisions.lock().unwrap_or_else(PoisonError::into_inner).get(&self.job_key(app)).copied().unwrap_or_default()
    }

    fn cancel_reported_download(&self, app: &str, target: (std::path::PathBuf, u64), generation: u64) {
        // Serialize with report_partial so it cannot inspect a file before deletion and
        // publish that stale result afterward. Never delete a newly reserved job's file.
        let _planning = self.planning.lock().unwrap_or_else(PoisonError::into_inner);
        let process = self.lifecycle.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        if jobs.contains_key(app) || process.contains_key(&self.job_key(app)) || self.job_revision(app) != generation {
            return;
        }
        http::discard(&target.0, target.1);
        {
            let mut sizes = self.download_sizes.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(cached) = sizes.get_mut(app).filter(|cached| cached.target.as_ref() == Some(&target)) else {
                return;
            };
            cached.target = None;
            let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
            events.push(Event::Paused { app: app.to_string(), download: None });
            events.push(Event::ReadyToInstall { app: app.to_string(), ready: false });
        }
        (self.waker)();
    }

    /// What this system can install, asked again at most once a [`SYSTEM_KINDS_FOR`]: inside the
    /// Flatpak sandbox asking runs a program on the host (up to 3 s), and both installability
    /// answers and download planning ask it for each app on every check, detection or settings
    /// change. An install still asks afresh. Always asked before `reporting` is taken.
    /// [`report_partial`] asks it holding `planning`, which only its own worker threads take.
    fn system_kinds(&self) -> install::SystemKinds {
        if let Some((at, kinds)) = self.system.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
            && at.elapsed() < SYSTEM_KINDS_FOR
        {
            return kinds.clone();
        }
        let kinds = install::SystemKinds::now();
        *self.system.lock().unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), kinds.clone()));
        kinds
    }

    /// What this system could install when last asked, however long ago, for an answer worked out
    /// holding `reporting`: no probe runs there. A copy only enters `installed` through
    /// [`publish_detected`], which asks [`Self::system_kinds`] first, so with a copy installed
    /// there is always a view; without one (never in practice) nothing installs.
    fn last_system_kinds(&self) -> install::SystemKinds {
        self.system
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map_or_else(|| install::SystemKinds { available: Vec::new(), can_pacman: false }, |(_, kinds)| kinds.clone())
    }

    /// Whether some copy of `app` is installed (as last detected).
    fn has_copy(&self, app: &CraftApp) -> bool {
        self.installed.lock().unwrap_or_else(PoisonError::into_inner).contains_key(app.id)
    }

    fn emit(&self, event: Event) {
        self.emit_all([event]);
    }

    /// Queues `events` together: a poll sees all of them or none.
    fn emit_all(&self, events: impl IntoIterator<Item = Event>) {
        self.events.lock().unwrap_or_else(PoisonError::into_inner).extend(events);
        (self.waker)();
    }
}

/// How often a download may report its bytes: enough for the bar and the byte count. A read
/// returns whatever the socket has, so without a limit a fast download reports thousands of
/// times a second, and each report wakes the window and the tray loop (#2140).
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// Decides which job phases are worth an event: every phase but a download's bytes, and those at
/// most once per [`PROGRESS_EVERY`]. A download's first report (from zero or the point it resumes
/// from) and its last (all bytes in) always go through, so the bar starts and ends in the right
/// place.
#[derive(Default)]
struct ProgressGate {
    last: Option<Instant>,
    downloading: bool,
}

impl ProgressGate {
    fn admits(&mut self, phase: &JobPhase, now: Instant) -> bool {
        let JobPhase::Downloading { done, total } = *phase else {
            self.downloading = false;
            return true;
        };
        let first = !std::mem::replace(&mut self.downloading, true);
        let edge = first || done == 0 || (total > 0 && done >= total);
        if !edge && self.last.is_some_and(|last| now.saturating_duration_since(last) < PROGRESS_EVERY) {
            return false;
        }
        self.last = Some(now);
        true
    }
}

/// The phase callback of a job for `app`: each phase becomes an [`Event::Progress`], a
/// download's bytes no more often than [`ProgressGate`] lets through. Every download path (app
/// installs, Developer Builds, the launcher's own update, the Windows Installer move) reports
/// through this.
fn progress_events(shared: &Shared, app: String) -> impl FnMut(JobPhase) + '_ {
    let mut gate = ProgressGate::default();
    move |phase| {
        if gate.admits(&phase, Instant::now()) {
            shared.emit(Event::Progress { app: app.clone(), phase });
        }
    }
}

#[cfg(test)]
mod progress_gate_tests {
    use super::*;

    fn bytes(done: u64, total: u64) -> JobPhase {
        JobPhase::Downloading { done, total }
    }

    #[test]
    fn a_burst_of_reads_reports_the_first_and_last_but_few_between() {
        let mut gate = ProgressGate::default();
        let start = Instant::now();
        let total = 10_000;
        let admitted = (0..=total).step_by(10).filter(|done| gate.admits(&bytes(*done, total), start)).collect::<Vec<_>>();
        assert!(admitted.len() < 10, "a burst within one interval reports far fewer times than it reads: {admitted:?}");
        assert_eq!(admitted.first(), Some(&0));
        assert_eq!(admitted.last(), Some(&total));
    }

    #[test]
    fn a_resume_point_and_a_reconnect_always_report() {
        let mut gate = ProgressGate::default();
        let now = Instant::now();
        assert!(gate.admits(&bytes(400, 1000), now), "the point a download resumes from shows at once");
        assert!(!gate.admits(&bytes(500, 1000), now));
        assert!(gate.admits(&JobPhase::Reconnecting { done: 500, total: 1000 }, now));
        assert!(gate.admits(&bytes(500, 1000), now), "the first bytes after reconnecting show at once");
        assert!(gate.admits(&bytes(600, 1000), now + PROGRESS_EVERY), "a later read reports again");
    }

    #[test]
    fn an_unknown_size_is_still_limited() {
        let mut gate = ProgressGate::default();
        let now = Instant::now();
        assert!(gate.admits(&bytes(0, 0), now));
        assert!(!(1..100).any(|done| gate.admits(&bytes(done, 0), now)));
    }
}

pub struct NativeBackend {
    shared: Arc<Shared>,
    paths: Paths,
    http: Option<Http>,
    source: Option<Arc<dyn ReleaseSource>>,
    platform: Option<Platform>,
    /// The version-choice file the apps read (see [`crate::pins`]); `None` when there is no
    /// per-user data folder.
    pins: Option<std::path::PathBuf>,
    /// Runs a job's worker. Each worker gets its own thread; a test swaps this to see what is in
    /// the download line at the moment each one would start.
    spawn: Spawn,
}

/// Runs a job's worker (see [`NativeBackend::spawn`]).
type Spawn = Arc<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;

/// A rejected namespace is never passed into normal initialization. This context owns no paths,
/// manifest, HTTP client, workers or filesystem handles; it only explains the refusal in the UI.
struct RefusedNightlyBackend {
    reason: String,
    platform: Option<Platform>,
    apps: Vec<String>,
    events: Vec<Event>,
    waker: Waker,
    /// The storage notice is said once; later reports only refresh each app's status.
    noticed: bool,
}
impl RefusedNightlyBackend {
    fn new(reason: String, platform: Option<Platform>, waker: Waker) -> Self {
        let reason = format!(
            "Developer build storage is unavailable: {reason} Existing copies and data were not opened or changed. Fix the folders and restart the launcher to try again."
        );
        let apps = artcraft_launcher_core::hosted_catalog::apps()
            .iter()
            .filter(|app| app.has_separate_nightly_channel() && platform.is_none_or(|p| app.runs_on(p.os)))
            .map(|app| app.id.to_string())
            .collect();
        let mut backend = Self { reason, platform, apps, events: Vec::new(), waker, noticed: false };
        backend.report(None);
        backend
    }
    fn report(&mut self, attempted_at: Option<i64>) {
        let notice = !std::mem::replace(&mut self.noticed, true);
        for app in &self.apps {
            if notice {
                self.events.push(Event::Notice { app: app.clone(), result: Err(self.reason.clone()) });
            }
            self.events.push(Event::Installable { app: app.clone(), installable: false });
            self.events.push(Event::NightlyStatus {
                app: app.clone(),
                status: artcraft_launcher_core::protocol::NightlyStatus {
                    attempted_at,
                    stale: true,
                    message: Some(self.reason.clone()),
                    ..Default::default()
                },
            });
        }
        (self.waker)();
    }
}
impl Backend for RefusedNightlyBackend {
    /// Unusable storage doesn't make a platform without signing trust look available: Settings
    /// shows the same calm "not available yet" as a usable context would.
    fn nightly_available(&self) -> bool {
        self.platform.is_some_and(crate::nightly_profile::new_installs_available)
    }

    fn send(&mut self, command: Command) {
        match command {
            Command::Configure(_) | Command::DownloadOrder(_) => {}
            Command::CheckForUpdates { .. } => {
                let now = crate::now();
                self.report(Some(now));
                for app in &self.apps {
                    self.events.push(Event::Latest { app: app.clone(), latest: LatestRelease::Failed(self.reason.clone()), from: Origin::GitHub });
                }
                // Nothing was asked of any release source; the refusal came from local storage checks.
                self.events.push(Event::CheckFinished { at: now, source: Source::Cache, rate_limited_until: None });
            }
            _ => self.report(None),
        }
        (self.waker)();
    }
    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<Platform> {
        self.platform
    }
    fn now(&self) -> i64 {
        crate::now()
    }
}

impl NativeBackend {
    /// `waker` is called (from any thread) whenever events are waiting; it should repaint the UI.
    pub fn new(waker: impl Fn() + Send + Sync + 'static) -> Self {
        let paths = Paths::new().unwrap_or_else(|e| {
            log::error!("{e}; keeping files in the temporary folder");
            Paths::under(&std::env::temp_dir().join("artcraft-launcher"))
        });
        Self::with_paths(artcraft_launcher_core::nightly::InstallChannel::Stable, waker, paths)
    }

    fn with_paths(channel: artcraft_launcher_core::nightly::InstallChannel, waker: impl Fn() + Send + Sync + 'static, paths: Paths) -> Self {
        Self::with_lifecycle(channel, waker, paths, Arc::new(ProcessLifecycle::default()))
    }
    fn with_lifecycle(
        channel: artcraft_launcher_core::nightly::InstallChannel,
        waker: impl Fn() + Send + Sync + 'static,
        paths: Paths,
        lifecycle: Arc<ProcessLifecycle>,
    ) -> Self {
        let waker: Waker = Arc::new(waker);
        let limit = if channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
            crate::github_budget::DEVELOPER_BUILDS
        } else {
            crate::github_budget::STABLE
        };
        let budget = crate::github_budget::GitHubBudget::load(paths.github_budget(), limit);
        let http = match Http::new().map(|http| http.with_budget(budget)).and_then(|http| {
            if channel == artcraft_launcher_core::nightly::InstallChannel::Nightly { http.with_nightly_test_transport() } else { Ok(http) }
        }) {
            Ok(h) => Some(h),
            Err(e) => {
                log::error!("HTTPS unavailable: {e}");
                None
            }
        };
        let source: Option<Arc<dyn ReleaseSource>> = if channel == artcraft_launcher_core::nightly::InstallChannel::Stable {
            http.clone().map(|h| Arc::new(GitHubSource::new(h, paths.release_cache())) as Arc<dyn ReleaseSource>)
        } else {
            None
        }; // Nightly never reads/writes the ordinary release-body cache.

        let shared = Arc::new(Shared {
            channel,
            host: HostDetection::System,
            #[cfg(test)]
            nightly_detection_observer: Mutex::new(None),
            #[cfg(test)]
            nightly_catalog_fixture: Mutex::new(None),
            events: Mutex::new(Vec::new()),
            reporting: Mutex::new(()),
            system: Mutex::new(None),
            planning: Mutex::new(()),
            waker,
            latest: Mutex::new(HashMap::new()),
            nightly_verified: Mutex::new(HashMap::new()),
            nightly_listings: Mutex::new(HashMap::new()),
            nightly_state: Mutex::new(if channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
                crate::nightly_lookup::State::load(&paths)
            } else {
                crate::nightly_lookup::State::default()
            }),
            download_sizes: Mutex::new(HashMap::new()),
            paused_switches: Mutex::new(HashMap::new()),
            installed: Mutex::new(HashMap::new()),
            jobs: Mutex::new(HashMap::new()),
            places: Mutex::new(HashMap::new()),
            lifecycle,
            manifest: Mutex::new(Manifest::load(&paths.manifest())),
            options: Mutex::new(BackendOptions::default()),
            checking: AtomicBool::new(false),
            counting: AtomicBool::new(false),
            detecting: AtomicBool::new(false),
            detect_pending: AtomicBool::new(false),
            launcher_release: Mutex::new(None),
            self_install: OnceLock::new(),
            self_updating: OnceLock::new(),
            github_asked: Mutex::new(HashMap::new()),
            answered: Mutex::new(std::collections::HashSet::new()),
            loaded: AtomicBool::new(false),
            feed_failures: Mutex::new(0),
            feed_ok_at: Mutex::new(None),
            feed_throttle: Mutex::new(FeedThrottle::load(&paths.feed_throttle(), crate::now())),
            cached_feed: Mutex::new(None),
            pictures_busy: Mutex::new(std::collections::HashSet::new()),
            catalog: Mutex::new(CatalogSignature::current()),
            mcp_refreshed: AtomicBool::new(false),
            mcp_queue: Mutex::new(VecDeque::new()),
            last_check: Mutex::new(None),
            last_forced: Mutex::new(None),
            reusing_forced: AtomicBool::new(false),
        });
        let pins = if channel == artcraft_launcher_core::nightly::InstallChannel::Stable {
            craft_update::pins::Pins::default_path()
        } else {
            None // Never prepare, rewrite or export the stable apps' global version-choice file.
        };
        if let Some(path) = &pins {
            crate::pins::prepare_folder(path);
        }
        let spawn: Spawn = Arc::new(|work| {
            std::thread::spawn(work);
        });
        let backend = Self { shared, paths, http, source, platform: native_platform(), pins, spawn };
        backend.replay_cache();
        if channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
            backend.replay_nightly_status(crate::now);
        }
        backend.detect_all();
        backend
    }

    /// Shows the saved answers from the last run straight away, before any network request: the
    /// release feed's where they're still fresh, GitHub's otherwise.
    fn detect_nightly_records(&self) {
        self.shared.detect_pending.store(true, Ordering::SeqCst);
        if self.shared.detecting.swap(true, Ordering::SeqCst) {
            return;
        }
        let shared = self.shared.clone();
        let mut busy = BusyGuard::new(shared.clone(), BusyFlag::Detecting);
        let paths = self.paths.clone();
        let platform = self.platform;
        std::thread::spawn(move || {
            loop {
                shared.detect_pending.store(false, Ordering::SeqCst);
                let initial = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).clone();
                // Every app with a separate channel recovers its own interrupted transaction; a
                // failure is reported against that app, and an unreadable manifest stays a read error
                // rather than an empty one.
                let adapters: Vec<_> = platform
                    .map(|platform| {
                        artcraft_launcher_core::hosted_catalog::apps()
                            .iter()
                            .chain(std::iter::once(&LAUNCHER))
                            .filter(|app| app.has_separate_nightly_channel() && app.runs_on(platform.os))
                            .filter_map(|app| crate::nightly_profile::for_app(app, platform).ok())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let refreshed = if adapters.is_empty() {
                    Some(Manifest::default())
                } else {
                    let mut refreshed = None;
                    let mut failed = false;
                    for adapter in adapters {
                        match crate::nightly_transaction::refresh(&paths, adapter) {
                            Ok(manifest) => {
                                #[cfg(target_os = "linux")]
                                let manifest = match crate::nightly::reconcile_pending_package_op(&paths, adapter) {
                                    Ok(Some(updated)) => updated,
                                    Ok(None) => manifest,
                                    Err(error) => {
                                        failed = true;
                                        shared.emit(Event::Notice { app: adapter.app().into(), result: Err(error) });
                                        manifest
                                    }
                                };
                                refreshed = Some(manifest);
                            }
                            Err(error) => {
                                failed = true;
                                shared.emit(Event::Notice { app: adapter.app().into(), result: Err(error) });
                            }
                        }
                    }
                    // A manifest read from any app is the shared record; only when none succeeded does
                    // the stored manifest's own read decide between "no copy" and "unreadable".
                    if failed && refreshed.is_none() { crate::nightly_transaction::stored_manifest(&paths).ok() } else { refreshed }
                };
                // An unreadable manifest is not evidence that no copy is owned: keep the last known
                // record and publish nothing until a successful read can say what exists.
                if let Some(refreshed) = refreshed {
                    {
                        let _reporting = shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
                        let mut current = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner);
                        if *current == initial {
                            *current = refreshed;
                        }
                    }
                    let valid = crate::nightly_profile::validate_paths(&paths).is_ok();
                    if valid && let Err(error) = crate::nightly_profile::clean_downloads(&paths) {
                        log::warn!("Nightly download-cache housekeeping was left unchanged: {error}");
                    }
                    let mut system = None;
                    for app in artcraft_launcher_core::hosted_catalog::apps()
                        .iter()
                        .chain(std::iter::once(&LAUNCHER))
                        .filter(|app| app.has_separate_nightly_channel() && platform.is_none_or(|p| app.runs_on(p.os)))
                    {
                        let snapshot = nightly_detection_snapshot(&shared, app);
                        let found = nightly_detection_result(app, &snapshot, &paths, platform);
                        #[cfg(test)]
                        if app.id == "photocraft" {
                            let hook = shared.nightly_detection_observer.lock().unwrap_or_else(PoisonError::into_inner).take();
                            if let Some(hook) = hook {
                                hook(found.as_ref().ok().and_then(Option::as_ref).is_none());
                            }
                        }
                        if !publish_nightly_detection_result(app, &snapshot, found, &shared, platform) {
                            // At most one re-evaluation. Continued churn keeps the worker’s newer result,
                            // rather than publishing an obsolete None or spinning while mutations run.
                            let snapshot = nightly_detection_snapshot(&shared, app);
                            let found = nightly_detection_result(app, &snapshot, &paths, platform);
                            publish_nightly_detection_result(app, &snapshot, found, &shared, platform);
                        }
                        report_partial_with(app, &shared, &paths, platform, &mut system);
                    }
                }
                if shared.detect_pending.load(Ordering::SeqCst) {
                    continue;
                }
                shared.detecting.store(false, Ordering::SeqCst);
                if shared.detect_pending.load(Ordering::SeqCst) && !shared.detecting.swap(true, Ordering::SeqCst) {
                    continue;
                }
                busy.disarm();
                break;
            }
        });
    }

    fn replay_cache(&self) {
        if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
            if let Some(feed) = load_signed_nightly_feed(&self.paths) {
                self.replay_nightly_feed(&feed);
            }
            return; // Never use Stable, beta, release pages or descriptors for background discovery.
        }
        let options = self.options();
        let pre = options.prereleases;
        let feed = load_feed(&self.paths);
        let now = crate::now();
        for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|a| self.platform.is_none_or(|p| a.runs_on(p.os))) {
            let answer = match feed.as_ref().map(|f| if pre { f.answer_prerelease(app, now) } else { f.answer(app, now) }) {
                Some(FeedAnswer::Fresh(Some(r))) => Some((LatestRelease::Found(r), Origin::ArtCraftApi)),
                Some(FeedAnswer::Fresh(None)) => Some((LatestRelease::None, Origin::ArtCraftApi)),
                _ => self.source.as_ref().and_then(|s| s.cached(&release_query(feed.as_ref(), app), pre)).map(|l| (l, Origin::GitHub)),
            };
            if let Some((latest, from)) = answer {
                publish_latest(app, latest, from, &self.shared, self.platform);
            }
        }
        if let Some(n) = crate::notices::load(None, &self.paths, now) {
            self.shared.emit(Event::Notices { announcements: n.announcements, alerts: n.alerts });
        }
    }

    fn replay_nightly_feed(&self, feed: &Feed) {
        for app in self.nightly_apps() {
            let Some(platform) = self.platform else { continue };
            let _reporting = self.shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
            let options = self.shared.options.lock().unwrap_or_else(PoisonError::into_inner);
            let state = self.shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
            let now = crate::now();
            let key = crate::nightly_lookup::key(&app, platform);
            let previous = state.record(&key).tag;
            let latest = if let Some(listing) = crate::nightly_lookup::catalog_listing(feed, &app, previous.as_deref()) {
                self.shared.nightly_listings.lock().unwrap_or_else(PoisonError::into_inner).insert(app.id.into(), listing.clone());
                self.shared.store_latest(app.id, &listing.release);
                LatestRelease::Found(listing.release)
            } else if crate::nightly_lookup::catalog_not_listed(feed, &app, now) {
                self.shared.nightly_listings.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id);
                self.shared.nightly_verified.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id);
                if self.shared.latest.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id).is_some() {
                    self.shared.invalidate_download_size(app.id);
                }
                LatestRelease::None
            } else {
                continue;
            };
            let installable = nightly_installable(
                &app,
                &self.shared,
                Some(platform),
                &options,
                &self.shared.last_system_kinds(),
                options.nightly_enabled && nightly_offer_ready(&app, &self.shared, platform, &state, now),
            );
            self.shared.emit_all([
                Event::Installable { app: app.id.into(), installable },
                Event::Latest { app: app.id.into(), latest, from: Origin::ArtCraftApi },
                Event::NightlyStatus {
                    app: app.id.into(),
                    status: nightly_status_with_state(&app, &self.shared, platform, &state, options.nightly_enabled, now),
                },
            ]);
        }
    }

    /// Works out again, off the UI thread, what each app's install would download, and tells the
    /// UI ([`report_partial`]): inside the Flatpak sandbox that can ask the host (up to 3 s).
    fn replan(&self) {
        let shared = self.shared.clone();
        let paths = self.paths.clone();
        let platform = self.platform;
        std::thread::spawn(move || {
            let mut system = None;
            for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|a| platform.is_none_or(|p| a.runs_on(p.os))) {
                report_partial_with(app, &shared, &paths, platform, &mut system);
            }
        });
    }

    fn options(&self) -> BackendOptions {
        self.shared.options.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Scans for installed Craft Apps and paused downloads on a background thread.
    fn detect_all(&self) {
        if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
            self.detect_nightly_records();
            return;
        }
        if self.shared.detecting.swap(true, Ordering::SeqCst) {
            return;
        }
        let shared = self.shared.clone();
        let busy = BusyGuard::new(shared.clone(), BusyFlag::Detecting);
        let paths = self.paths.clone();
        let platform = self.platform;
        std::thread::spawn(move || {
            let busy = busy;
            // Leftovers from interrupted installs or older versions of the launcher. A paused
            // download stays a month; a finished one kept after a failed install, a week.
            // Not while the folder is being moved or cleared: a file removed here could be one
            // the move is copying. It runs again at the next detection.
            if let Ok(_cache) = crate::cache_gate::enter(&paths) {
                http::clean_downloads(&paths.downloads(), Duration::from_secs(30 * 86_400), Duration::from_secs(7 * 86_400));
            }
            shared.mcp_refreshed.store(false, Ordering::SeqCst);
            // Each app's revision is read before anything else is: the snapshot and the records
            // are then no older than it, so a job that changes an app after this is always seen.
            let apps: Vec<_> = artcraft_launcher_core::hosted_catalog::apps()
                .iter()
                .filter(|a| platform.is_none_or(|p| a.runs_on(p.os)))
                .map(|app| (app, shared.job_revision(app.id)))
                .collect();
            let snapshot = shared.host.snapshot();
            let manifest = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let mut detected = HashMap::with_capacity(apps.len());
            for (app, revision) in apps {
                let found = shared.host.detect(app, &manifest, &snapshot);
                // Asked while the report is held, so no job's report can come between the
                // question and this answer: one that ends later reports after it.
                publish_unless(app, found.clone(), &shared, platform, || overtaken(&shared, app.id, revision, manifest.apps.get(app.id)));
                detected.insert(app.id, (revision, found));
            }
            // Downloads paused (or cut off by quitting) in an earlier run.
            let mut system = None;
            for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|a| platform.is_none_or(|p| a.runs_on(p.os))) {
                report_partial_with(app, &shared, &paths, platform, &mut system);
            }
            // Local MCP state: which installed apps can be exposed + the unified bridge.
            {
                let _mcp = MCP_WORK.lock().unwrap_or_else(PoisonError::into_inner);
                shared.emit(mcp_state_for(&mcp_apps_after_scan(&shared, &manifest, &snapshot, &detected)));
            }
            drop(busy);
        });
    }

    /// Looks up the latest releases: ArtCraft's release feed first (one request for every app),
    /// GitHub for anything the feed can't vouch for (apps it doesn't list, entries more than a
    /// day old, or no answer at all), at most once an hour per app unless `force`.
    fn nightly_apps(&self) -> Vec<CraftApp> {
        let Some(platform) = self.platform else { return Vec::new() };
        artcraft_launcher_core::hosted_catalog::apps()
            .iter()
            .filter(|app| app.has_separate_nightly_channel() && app.runs_on(platform.os))
            .copied()
            .collect()
    }

    /// Re-emits known Nightly offers for apps not already queued in the current sweep (for example
    /// after the UI adds a newly cataloged official app whose earlier `Latest` event arrived before
    /// `Event::CatalogUpdated`, or after a restart whose startup cache replay ran before the
    /// hosted catalog activated). Populates missing entries from the signed disk cache without
    /// replacing fresher in-memory listings or authoritative absences.
    fn replay_nightly_offers(&self, skip_keys: &[String]) {
        let Some(platform) = self.platform else { return };
        let apps: Vec<_> =
            self.nightly_apps().into_iter().filter(|app| !skip_keys.iter().any(|key| key == &crate::nightly_lookup::key(app, platform))).collect();
        if apps.is_empty() {
            return;
        }
        let missing = {
            let latest = self.shared.latest.lock().unwrap_or_else(PoisonError::into_inner);
            apps.iter().any(|app| !latest.contains_key(app.id))
        };
        let feed = missing.then(|| load_signed_nightly_feed(&self.paths)).flatten();
        let _reporting = self.shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
        let options = self.shared.options.lock().unwrap_or_else(PoisonError::into_inner);
        if !options.nightly_enabled {
            return;
        }
        let state = self.shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = crate::now();
        let system = self.shared.last_system_kinds();
        for app in apps {
            let existing = self.shared.latest.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned();
            let release = match existing {
                Some(release) => Some(release),
                None => {
                    let key = crate::nightly_lookup::key(&app, platform);
                    let record = state.record(&key);
                    if record.no_compatible_build() {
                        None
                    } else {
                        feed.as_ref().and_then(|feed| crate::nightly_lookup::catalog_listing(feed, &app, record.tag.as_deref())).map(|listing| {
                            self.shared.nightly_listings.lock().unwrap_or_else(PoisonError::into_inner).insert(app.id.into(), listing.clone());
                            self.shared.store_latest(app.id, &listing.release);
                            listing.release
                        })
                    }
                }
            };
            let Some(release) = release else { continue };
            let installable = nightly_installable(
                &app,
                &self.shared,
                Some(platform),
                &options,
                &system,
                options.nightly_enabled && nightly_offer_ready(&app, &self.shared, platform, &state, now),
            );
            self.shared.emit_all([
                Event::Installable { app: app.id.into(), installable },
                Event::Latest { app: app.id.into(), latest: LatestRelease::Found(release), from: Origin::ArtCraftApi },
            ]);
        }
    }

    fn replay_nightly_status(&self, clock: impl FnOnce() -> i64) {
        let Some(platform) = self.platform else { return };
        let apps = self.nightly_apps();
        let options = self.shared.options.lock().unwrap_or_else(PoisonError::into_inner);
        let state = self.shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
        // A coalesced worker may have published since scheduling sampled its clock.
        // Sample only after observing its state; genuine clock rollback stays stale.
        let now = clock();
        self.shared.emit_all(apps.into_iter().flat_map(|app| {
            let key = crate::nightly_lookup::key(&app, platform);
            let record = state.record(&key);
            let status = nightly_status_with_state(&app, &self.shared, platform, &state, options.nightly_enabled, now);
            let no_build = !status.stale && record.no_compatible_build();
            no_build
                .then(|| {
                    [
                        Event::Installable { app: app.id.into(), installable: false },
                        Event::Latest { app: app.id.into(), latest: LatestRelease::None, from: Origin::ArtCraftApi },
                    ]
                })
                .into_iter()
                .flatten()
                .chain([Event::NightlyStatus { app: app.id.into(), status }])
        }));
    }

    fn check_nightly(&self, manual: bool) {
        self.check_nightly_at(manual, crate::now());
    }

    // Background discovery only lists signed ArtCraft metadata. GitHub is used on install, never as a fallback.
    fn check_nightly_at(&self, manual: bool, now: i64) {
        let Some(platform) = self.platform else { return };
        let apps = self.nightly_apps();
        // A scheduling failure covers the whole sweep, so its notice names the first app in it.
        let sweep_app = apps.first().map_or(LAUNCHER_ID, |app| app.id);
        let keys: Vec<_> = apps.iter().map(|app| crate::nightly_lookup::key(app, platform)).collect();
        // An app with a record in the Nightly manifest is installed here: its own Nightly is the copy
        // its user is running, so it is refreshed hourly and first in every sweep.
        let installed: std::collections::BTreeSet<String> = {
            let manifest = self.shared.manifest.lock().unwrap_or_else(PoisonError::into_inner);
            apps.iter().filter(|app| manifest.apps.contains_key(app.id)).map(|app| crate::nightly_lookup::key(app, platform)).collect()
        };
        let (chosen, generation) = {
            let reporting = self.shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
            let options = self.shared.options.lock().unwrap_or_else(PoisonError::into_inner);
            if !options.nightly_enabled {
                return;
            }
            let mut state = self.shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
            match state.prepare(&self.paths) {
                Ok(true) => {
                    let system = self.shared.last_system_kinds();
                    let now = crate::now();
                    self.shared.emit_all(
                        apps.iter()
                            .map(|app| {
                                let installable = nightly_installable(
                                    app,
                                    &self.shared,
                                    Some(platform),
                                    &options,
                                    &system,
                                    nightly_offer_ready(app, &self.shared, platform, &state, now),
                                );
                                Event::Installable { app: app.id.into(), installable }
                            })
                            .chain([Event::NightlyScheduling { app: sweep_app.into(), result: Ok(()) }]),
                    );
                }
                Ok(false) => {}
                Err(error) => {
                    self.shared.emit(Event::NightlyScheduling {
                        app: sweep_app.into(),
                        result: Err(format!("Nightly scheduling metadata is unavailable: {error}")),
                    });
                    drop(state);
                    drop(options);
                    drop(reporting);
                    #[cfg(test)]
                    review_after_scheduling_failure();
                    self.replay_nightly_status(crate::now);
                    let mut system = None;
                    for app in &apps {
                        report_installable_with(app, &self.shared, self.platform, &mut system);
                    }
                    return;
                }
            }
            // A signed offer or omission that expired since its last check is revalidated before its cadence.
            let expiries: std::collections::BTreeMap<String, i64> = apps
                .iter()
                .filter_map(|app| {
                    let until = nightly_status_with_state(app, &self.shared, platform, &state, true, now).valid_until?;
                    Some((crate::nightly_lookup::key(app, platform), until))
                })
                .collect();
            let chosen = state.begin_at(&keys, &installed, &expiries, now, manual, true);
            if chosen.is_empty() {
                drop(state);
                drop(options);
                drop(reporting);
                self.replay_nightly_offers(&[]);
                self.replay_nightly_status(crate::now);
                return;
            }
            if let Err(error) = state.save_schedule(&self.paths) {
                // No lookup ran. Retry persisting the prior state instead of charging the
                // app an attempt that can suppress the next check.
                for key in &chosen {
                    state.defer(key);
                }
                state.finish();
                self.shared.emit(Event::NightlyScheduling {
                    app: sweep_app.into(),
                    result: Err(format!("Could not persist Nightly scheduling metadata: {error}")),
                });
                drop(state);
                drop(options);
                drop(reporting);
                #[cfg(test)]
                review_after_scheduling_failure();
                self.replay_nightly_status(crate::now);
                let mut system = None;
                for app in &apps {
                    report_installable_with(app, &self.shared, self.platform, &mut system);
                }
                return;
            }
            (chosen, state.generation)
        };
        self.shared.checking.store(true, Ordering::SeqCst);
        self.replay_nightly_offers(&chosen);
        self.replay_nightly_status(crate::now);
        let shared = self.shared.clone();
        let paths = self.paths.clone();
        let http = self.http.clone();
        (self.spawn)(Box::new(move || {
            let lease = NightlyCheckLease(shared.clone());
            shared.emit(Event::CheckStarted);
            let enabled = || {
                shared.options.lock().unwrap_or_else(PoisonError::into_inner).nightly_enabled
                    && shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner).generation == generation
            };
            // One signed catalog fetch (document + detached signature) for the entire roster.
            let (catalog, held, retry) = match http.as_ref() {
                Some(http) if enabled() => nightly_catalog(http, &paths, &shared, generation, &enabled),
                _ => (None, false, None),
            };
            {
                let mut state = shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
                // A request the ArtCraft throttle held was never sent: its cached answer is shown,
                // but it is not this process's catalog revalidation.
                if let Some(until) = retry {
                    state.hold_catalog(until);
                } else if !held && catalog.is_some() {
                    state.clear_catalog_hold();
                }
                if !held && catalog.is_some() {
                    state.catalog_started(generation);
                }
            }
            let mut used_catalog = false;
            let mut deferred = false;
            if http.is_none() && enabled() {
                shared.emit(Event::Notice { app: sweep_app.into(), result: Err("Secure Nightly connections are unavailable.".into()) });
            }
            for key in chosen {
                let Some(app) = apps.iter().find(|app| crate::nightly_lookup::key(app, platform) == key) else { continue };
                if !enabled() {
                    break;
                }
                if http.is_none() {
                    shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner).defer(&key);
                    continue;
                }
                let previous = shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner).record(&key).tag;
                let listing = catalog.as_ref().and_then(|feed| crate::nightly_lookup::catalog_listing(feed, app, previous.as_deref()));
                let outcome = if let Some(listing) = listing {
                    used_catalog = true;
                    crate::nightly_lookup::Outcome::Listed(Box::new(listing))
                } else if let Some(published_at) =
                    catalog.as_ref().and_then(|feed| crate::nightly_lookup::catalog_omission_time(feed, app, crate::now()))
                {
                    used_catalog = true;
                    crate::nightly_lookup::Outcome::NotListed { published_at }
                } else {
                    crate::nightly_lookup::Outcome::Indeterminate(crate::http::NightlyHttpError {
                        over_budget: false,
                        // Only a loaded catalog can tell us an app is absent. A failure must
                        // stay visible even if a different app has a fresh cached omission.
                        why: if catalog.is_some() {
                            "The signed Developer Builds catalog has no current candidate for this app."
                        } else {
                            "The signed Developer Builds catalog is unavailable. Refresh before installing; retained copies can still be opened."
                        }
                        .into(),
                        retry_at: None,
                    })
                };
                match start_nightly_lookup(&shared, &key, generation, now, held, &outcome) {
                    None => break,
                    Some(false) => deferred = true,
                    Some(true) => finish_nightly_result(app, platform, generation, outcome, Origin::ArtCraftApi, &shared, &paths),
                }
            }
            if (http.is_none() || deferred) && enabled() {
                let _reporting = shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
                let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner);
                let mut state = shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
                if options.nightly_enabled && state.generation == generation {
                    match state.save_schedule(&paths) {
                        Ok(recovered) => {
                            if recovered {
                                shared.emit(Event::NightlyScheduling { app: sweep_app.into(), result: Ok(()) });
                            }
                            let system = shared.last_system_kinds();
                            for app in &apps {
                                let now = crate::now();
                                let installable = nightly_installable(
                                    app,
                                    &shared,
                                    Some(platform),
                                    &options,
                                    &system,
                                    nightly_offer_ready(app, &shared, platform, &state, now),
                                );
                                shared.emit_all([
                                    Event::Installable { app: app.id.into(), installable },
                                    Event::NightlyStatus {
                                        app: app.id.into(),
                                        status: nightly_status_with_state(app, &shared, platform, &state, true, now),
                                    },
                                ]);
                            }
                        }
                        Err(error) => shared.emit(Event::NightlyScheduling {
                            app: sweep_app.into(),
                            result: Err(format!("Could not persist deferred Nightly scheduling: {error}")),
                        }),
                    }
                }
            }
            drop(lease);
            // A catalog server backoff or the ArtCraft throttle's hold: both mean "ask again at this
            // time". A build's descriptor wait is not a catalog hold and stays in its status.
            let retry = {
                let state = shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
                let now = crate::now();
                state.backoff(now).into_iter().chain(state.catalog_hold(now)).max()
            };
            shared.emit(Event::CheckFinished {
                at: crate::now(),
                source: if used_catalog { Source::Feed } else { Source::Cache },
                // A server's backoff, or the launcher's own budget: both mean "ask again at this time".
                rate_limited_until: retry,
            });
        }));
    }

    fn check(&self, force: bool) {
        if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
            self.check_nightly(force);
            return;
        }
        let (Some(source), Some(http)) = (self.source.clone(), self.http.clone()) else {
            if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable {
                crate::hosted_catalog::load_once(None, &self.paths);
                self.shared.emit_catalog_if_changed(CatalogSignature::current());
            }
            for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|a| self.platform.is_none_or(|p| a.runs_on(p.os))) {
                self.shared.emit(Event::Latest {
                    app: app.id.to_string(),
                    latest: LatestRelease::Failed("secure connections aren't available".into()),
                    from: Origin::GitHub,
                });
            }
            return;
        };
        let now = crate::now();
        let last = *self.shared.last_check.lock().unwrap_or_else(PoisonError::into_inner);
        if (last.is_some_and(|t| now - t < FRESH_FOR) && !force) || self.shared.checking.swap(true, Ordering::SeqCst) {
            return;
        }
        let pressed = force;
        let force = self.shared.forced_now(force, now);
        self.shared.reusing_forced.store(pressed && !force, Ordering::SeqCst);
        let shared = self.shared.clone();
        let busy = BusyGuard::new(shared.clone(), BusyFlag::Checking);
        let paths = self.paths.clone();
        let platform = self.platform;
        let options = self.options();
        let pre = options.prereleases;
        let mirror = if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable { local_mirror() } else { None };
        std::thread::spawn(move || {
            let busy = busy;
            shared.emit(Event::CheckStarted);
            let prefetched = if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable {
                let payload = crate::hosted_catalog::load_once_with_payload(Some(&http), &paths);
                shared.emit_catalog_if_changed(CatalogSignature::current());
                payload
            } else {
                None
            };
            let (feed, fallback) = if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
                (None, Fallback { trust_feed: false, github_every: EARLY_GITHUB_EVERY })
            } else {
                check_plan(&http, mirror.as_ref(), pre, &paths, &shared, prefetched.as_ref())
            };
            // Notices on their own thread: a slow notices file must never hold up release checks.
            // Stable only: the Pre-Release context has its own storage and never loads notices.
            if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable {
                let (notice_shared, notice_http, notice_paths) = (shared.clone(), http.clone(), paths.clone());
                std::thread::spawn(move || {
                    if let Some(n) = crate::notices::load(Some(&notice_http), &notice_paths, crate::now()) {
                        notice_shared.emit(Event::Notices { announcements: n.announcements, alerts: n.alerts });
                    }
                });
            }
            let now = crate::now();
            let queue = Mutex::new(
                artcraft_launcher_core::hosted_catalog::apps()
                    .iter()
                    .filter(|a| platform.is_none_or(|p| a.runs_on(p.os)))
                    .filter(|a| {
                        shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable
                            || a.kind == artcraft_launcher_core::catalog::AppKind::Official
                    })
                    .chain(std::iter::once(&LAUNCHER))
                    .filter(|app| {
                        shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable
                            || platform.is_some_and(|platform| crate::nightly_profile::for_app(app, platform).is_ok())
                    })
                    .collect::<Vec<&CraftApp>>(),
            );
            let sources = sweep(&queue, &mirror, feed.as_ref(), fallback, &source, &shared, &paths, (platform, &options), force, now, Some(&http));
            source.save();
            {
                let answered = shared.answered.lock().unwrap_or_else(PoisonError::into_inner);
                if artcraft_launcher_core::hosted_catalog::apps()
                    .iter()
                    .filter(|a| platform.is_none_or(|p| a.runs_on(p.os)))
                    .all(|a| answered.contains(a.id))
                {
                    shared.loaded.store(true, Ordering::SeqCst);
                }
            }
            // Nightly adapters are unavailable: do not probe stable/native package machinery.
            if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable {
                let mut system = None;
                for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|a| platform.is_none_or(|p| a.runs_on(p.os))) {
                    report_partial_with(app, &shared, &paths, platform, &mut system);
                }
            }
            let source_used = source_used_of(&sources);
            let at = crate::now();
            *shared.last_check.lock().unwrap_or_else(PoisonError::into_inner) = Some(at);
            let rate_limited_until = limit_notice(source_used, source.rate_limited_until());
            drop(busy);
            shared.emit(Event::CheckFinished { at, source: source_used, rate_limited_until });
            // After the check, so the totals never take budget from the check that came first.
            count_downloads(&shared, &http, &paths, feed.as_ref(), platform);
        });
    }

    /// [`Command::FetchDownloadCounts`]: a pass of its own, for the automation interface.
    fn fetch_download_counts(&self) {
        if !crate::download_counts::ENABLED {
            return;
        }
        let Some(http) = self.http.clone() else { return };
        let (shared, paths, platform) = (self.shared.clone(), self.paths.clone(), self.platform);
        std::thread::spawn(move || count_downloads(&shared, &http, &paths, load_feed(&paths).as_ref(), platform));
    }

    /// Admission precedes job, download and batch reservations; each worker rechecks it.
    fn refuse_unavailable_nightly_job(&self, app_id: &str, work: &Work) -> bool {
        if self.shared.channel != artcraft_launcher_core::nightly::InstallChannel::Nightly {
            return false;
        }
        let admitted = CraftApp::by_id(app_id).ok_or_else(|| "Unknown nightly app.".to_owned()).and_then(|app| {
            let platform = self.platform.ok_or("This nightly platform is not supported.")?;
            crate::nightly_profile::for_app(app, platform)?;
            match work {
                Work::Install(None) => {
                    if !self.options().nightly_enabled {
                        return Err("Developer build installs and updates are off. Retained copies and data are kept.".into());
                    }
                    // prepare_job captures the exact candidate once, before any reservation.
                    Ok(())
                }
                Work::Uninstall | Work::Launch(_) => {
                    if !self.shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.contains_key(app.id)
                        && !self.paths.manifest().is_file()
                    {
                        return Err("No owned nightly copy is recorded.".into());
                    }
                    Ok(())
                }
                Work::Replace(_) | Work::Install(Some(_)) | Work::Chosen(_) => {
                    Err("Nightly cannot replace a Stable/custom path or join a shared installer batch.".into())
                }
                Work::Move(_) => Err("A Developer Build stays in its own folder and can't be moved.".into()),
                Work::Switch(_) => Err("A Developer Build keeps the format it was installed with.".into()),
            }
        });
        if let Err(error) = admitted {
            self.shared.emit(Event::NightlyJobRefused { app: app_id.into(), operation: work.nightly_operation(), error });
            true
        } else {
            false
        }
    }

    /// Starts the job, or returns `false` without starting one: the app is unknown, doesn't run
    /// on this platform, is already running a job, or the launcher is restarting into an update.
    fn start_job(&self, app_id: &str, work: Work) -> bool {
        let Some(spawn) = self.prepare_job(app_id, work) else {
            return false;
        };
        spawn();
        true
    }

    /// Gets a job ready without running it: the checks of [`Self::start_job`], the app's entry in
    /// the running jobs and, for an install, its place in the download line. Returns what starts
    /// its thread, or `None` where `start_job` would return `false`; dropping it instead gives the
    /// entry and the place back. A batch prepares every member before starting any, so no worker
    /// can reach a free download slot ahead of a row above it that hasn't taken its place yet.
    fn prepare_job(&self, app_id: &str, work: Work) -> Option<Box<dyn FnOnce() + Send>> {
        self.prepare_job_expecting(app_id, work, None)
    }

    /// [`Self::prepare_job`] for a Developer Build install bound to the `offer` its card showed
    /// ([`Command::InstallOffer`]): the one exact capture must still be that release, or the job
    /// is refused before any reservation, descriptor or package request.
    fn prepare_job_expecting(&self, app_id: &str, work: Work, offer: Option<&Release>) -> Option<Box<dyn FnOnce() + Send>> {
        // This is also called by bulk installs: a guard only in start_job is bypassable.
        if self.refuse_unavailable_nightly_job(app_id, &work) {
            return None;
        }
        let nightly_candidate =
            if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly && matches!(work, Work::Install(None)) {
                match selected_nightly(CraftApp::by_id(app_id)?, &self.shared, self.platform?) {
                    Ok(selected) if offer.is_some_and(|offer| *offer != selected.release) => {
                        let error = "The Developer Build changed after it was shown. Review the updated build, then install it.".into();
                        self.shared.emit(Event::NightlyJobRefused { app: app_id.into(), operation: work.nightly_operation(), error });
                        return None;
                    }
                    Ok(selected) => Some(selected),
                    Err(error) => {
                        self.shared.emit(Event::NightlyJobRefused { app: app_id.into(), operation: work.nightly_operation(), error });
                        return None;
                    }
                }
            } else {
                None
            };
        let uninstall = matches!(work, Work::Uninstall);
        let launching = matches!(work, Work::Launch(_));
        let moving = matches!(work, Work::Move(_));
        let switching = matches!(work, Work::Switch(_));
        let app = CraftApp::by_id(app_id)?;
        if self.platform.is_some_and(|p| !app.runs_on(p.os)) {
            return None;
        }
        log::info!(
            "{}: starting {} job",
            app.name,
            if uninstall {
                "uninstall"
            } else if launching {
                "open"
            } else if moving {
                "move"
            } else if switching {
                "format switch"
            } else {
                "install/update"
            }
        );
        // Held from here until the job ends: the job downloads into the downloads folder and
        // installs from it, so the folder must not be moved or cleared under it (Settings >
        // Storage, Reset). Refused, not queued, while such a change runs: see `cache_gate`.
        // A move holds it too: moving a Windows Installer copy downloads its package first, and
        // the app's folder and the downloads folder are checked against each other, so neither
        // may change place under that check.
        let cache = if uninstall || launching {
            None
        } else {
            match crate::cache_gate::enter(&self.paths) {
                Ok(cache) => Some(cache),
                Err(error) => {
                    if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
                        self.shared.emit(Event::NightlyJobRefused { app: app.id.into(), operation: work.nightly_operation(), error });
                    } else {
                        self.shared.emit(Event::JobFinished { app: app.id.into(), result: Err(error) });
                    }
                    return None;
                }
            }
        };
        #[cfg(test)]
        tests::note_job_preparation("job reservation");
        let stop = Arc::new(Stop::default());
        match self.shared.reserve_job(app.id, stop.clone()) {
            Admission::AlreadyActive => return None,
            Admission::Restarting => {
                let error = "ArtCraft Launcher is restarting to finish its update. Try again once it's back.".into();
                if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
                    self.shared.emit(Event::NightlyJobRefused { app: app.id.into(), operation: work.nightly_operation(), error });
                } else {
                    self.shared.emit(Event::JobFinished { app: app.id.into(), result: Err(error) });
                }
                return None;
            }
            Admission::Reserved => {}
        }
        let shared = self.shared.clone();
        let job = JobGuard { shared: shared.clone(), app_id: app.id.to_string(), completion: None };
        let paths = self.paths.clone();
        let http = self.http.clone();
        let platform = self.platform;
        let options = self.options();
        let source = self.source.clone();
        // Taken now, before the job's thread runs, so apps started together (Update all) download
        // in screen order whichever job reaches its download first.
        let place = (!uninstall && !launching && !moving).then(|| {
            #[cfg(test)]
            tests::note_job_preparation("download queue");
            install::DOWNLOADS.join(app.id)
        });
        let spawn = self.spawn.clone();
        Some(Box::new(move || {
            spawn(Box::new(move || {
                let job = job;
                let _cache = cache;
                let existing = shared.installed.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned();
                let record = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.get(app.id).cloned();
                let result = if let Work::Launch(args) = &work {
                    run_nightly_launch(app, &shared, &paths, platform, &stop, args)
                } else if uninstall && shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
                    shared.emit(Event::Progress { app: app.id.to_owned(), phase: JobPhase::Removing });
                    run_nightly_remove(app, &shared, &paths, platform, &stop)
                } else if uninstall {
                    shared.emit(Event::Progress { app: app.id.to_string(), phase: JobPhase::Removing });
                    let mut phase = |phase| shared.emit(Event::Progress { app: app.id.to_string(), phase });
                    match &existing {
                        Some(inst) => install::uninstall(app, inst, record.as_ref(), &paths, &stop, &mut phase).map(|()| {
                            let mut m = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner);
                            let released = m.releases.remove(app.id).is_some();
                            if m.apps.remove(app.id).is_some() || released {
                                let _ = m.save(&paths.manifest());
                            }
                            format!("{} was removed", app.name)
                        }),
                        None => Err(format!("{} isn't installed", app.name)),
                    }
                } else if let Work::Move(folder) = &work {
                    shared.emit(Event::Progress { app: app.id.to_string(), phase: JobPhase::Moving });
                    let job = MoveJob { folder, stop: &stop, http: http.as_ref(), platform, options: &options, source: source.as_deref() };
                    run_move(app, &shared, &paths, existing.as_ref(), record.as_ref(), &job)
                } else if let Work::Switch(to) = &work {
                    let job = switch_format::SwitchJob { to: *to, stop: &stop, http: http.as_ref(), platform, options: &options, place };
                    switch_format::run(app, &shared, &paths, existing.as_ref(), record.as_ref(), job)
                } else {
                    let (approved, batch) = match &work {
                        Work::Replace(path) => (Some(path.as_str()), None),
                        Work::Install(batch) => (None, batch.clone()),
                        Work::Uninstall | Work::Launch(_) | Work::Chosen(_) | Work::Move(_) | Work::Switch(_) => (None, None),
                    };
                    let by_name = match &work {
                        Work::Chosen(chosen) => Some(chosen),
                        _ => None,
                    };
                    let r = run_install(
                        app,
                        &shared,
                        &paths,
                        http.as_ref(),
                        platform,
                        &options,
                        existing.as_ref(),
                        record.as_ref(),
                        &stop,
                        approved,
                        source.as_deref(),
                        batch,
                        place,
                        by_name,
                        nightly_candidate,
                    );
                    // Stopped by the connection rather than by the user: say so, and how to go on.
                    // Still a pause (`protocol::is_paused`), so the UI keeps the request by name.
                    match r {
                        Err(e) if is_paused(&e) && stop.check().is_ok() => Err(PAUSED_BY_CONNECTION.into()),
                        other => other,
                    }
                };
                // Look again: the result is whatever is on disk now.
                let manifest = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).clone();
                let found = if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
                    manifest.apps.get(app.id).and_then(|record| crate::nightly::owned_installation(app, record, &paths, platform?).ok())
                } else {
                    shared.host.detect(app, &manifest, &shared.host.snapshot())
                };
                // One installer call can cover several apps, and fail after some of them went in.
                let latest = shared.latest.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned();
                let result = match (result, latest) {
                    (Err(e), Some(release))
                        if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable
                            && !uninstall
                            && !moving
                            && !switching
                            && release.version.as_ref().is_some_and(|v| landed_despite(&e, existing.as_ref(), found.as_ref(), v)) =>
                    {
                        log::warn!("{}: {e}; the new version is installed all the same", app.id);
                        Ok(installed_text(app, existing.is_some(), &release))
                    }
                    (result, _) => result,
                };
                // A paused switch keeps the new format's download: the plan follows it until the
                // next job for the app ends. Opening the app changes no download.
                if !launching {
                    let mut paused = shared.paused_switches.lock().unwrap_or_else(PoisonError::into_inner);
                    match (&work, &result) {
                        (Work::Switch(to), Err(e)) if is_paused(e) => paused.insert(app.id.to_string(), *to),
                        _ => paused.remove(app.id),
                    };
                }
                // The manifest may change the package plan even when detection finds the same copy.
                shared.invalidate_download_size(app.id);
                // Counted before the job's own report: a detection that read the app earlier in
                // this job must not publish after it, and a job need not change a record.
                shared.advance_revision(&shared.job_key(app.id));
                publish_detected(app, found, &shared, platform);
                report_partial(app, &shared, &paths, platform);
                let result = result.map_err(|e| pause_or_failure(e, app, &shared, &paths, platform));
                if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
                    job.finish_nightly(work.nightly_operation(), result);
                } else {
                    drop(job);
                    shared.emit(Event::JobFinished { app: app.id.to_string(), result });
                }
            }));
        }))
    }

    /// Starts one install per app, together (see [`Command::InstallAll`]): where the platform
    /// needs a permission prompt, the batch shares one — each member waits for the others'
    /// downloads before the system installer is asked once. Apps unknown or already running a
    /// job are left out; a batch of one installs the same as a single [`Command::Install`].
    fn install_all(&self, apps: &[String]) {
        if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
            let mut seen = std::collections::HashSet::new();
            let prepared: Vec<_> = apps
                .iter()
                .filter(|id| CraftApp::by_id(id).is_some() && seen.insert(id.as_str()))
                .filter_map(|id| self.prepare_job(id, Work::Install(None)))
                .collect();
            for start in prepared {
                start();
            }
            return; // Never call INSTALLER.gather for a private portable adapter.
        }
        let running = self.shared.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut ids: Vec<&str> = Vec::new();
        for id in apps {
            let Some(app) = CraftApp::by_id(id) else {
                continue;
            };
            if running.contains_key(app.id) || ids.contains(&app.id) {
                continue;
            }
            ids.push(app.id);
        }
        drop(running);
        #[cfg(any(target_os = "linux", windows))]
        let batch = (!ids.is_empty()).then(|| {
            #[cfg(test)]
            tests::note_job_preparation("installer gather");
            install::INSTALLER.gather(ids.len())
        });
        #[cfg(not(any(target_os = "linux", windows)))]
        let batch = None;
        // Every member takes its place in the download line before any worker starts.
        let ready: Vec<_> = ids.iter().filter_map(|id| self.prepare_job(id, Work::Install(batch.clone()))).collect();
        let started = ready.len();
        for spawn in ready {
            spawn();
        }
        // Members that could not start after all (another job raced in for them) are not coming:
        // their places in the batch are given back, so the rest don't wait for them.
        for _ in started..ids.len() {
            if let Some(batch) = &batch {
                batch.leave();
            }
        }
    }

    /// What updating this launcher to the newer release takes, when this copy can replace itself
    /// ([`crate::self_update::is_self_updating`]) and the release has the file the update
    /// downloads. Otherwise the UI offers the download.
    fn launcher_update_job(&self) -> Option<(crate::self_update::Install, Release, String, Platform)> {
        let install = self.shared.self_install.get().cloned().flatten()?;
        let platform = self.platform?;
        if !self.shared.self_updating.get().copied().unwrap_or(false) {
            return None;
        }
        let (release, repo) = self.shared.launcher_release.lock().unwrap_or_else(PoisonError::into_inner).clone()?;
        crate::self_update::installs_from(&install, &release, platform).then_some((install, release, repo, platform))
    }

    /// Downloads the newer launcher, puts it in place and asks the UI to quit so it can start.
    fn update_launcher(&self) {
        let id = LAUNCHER_ID.to_string();
        let refuse = || {
            self.shared.emit(Event::JobFinished {
                app: id.clone(),
                result: Err("this copy of ArtCraft Launcher can't update itself; download the new version instead".into()),
            });
        };
        if self.shared.self_install.get().cloned().flatten().is_none() || self.platform.is_none() {
            return refuse();
        }
        if self.shared.launcher_release.lock().unwrap_or_else(PoisonError::into_inner).is_none() {
            return;
        }
        let Some((install, release, repo, platform)) = self.launcher_update_job() else {
            return refuse();
        };
        let stop = Arc::new(Stop::default());
        if self.shared.reserve_job(&id, stop.clone()) != Admission::Reserved {
            return;
        }
        let job = JobGuard { shared: self.shared.clone(), app_id: id.clone(), completion: None };
        let (shared, paths, http) = (self.shared.clone(), self.paths.clone(), self.http.clone());
        std::thread::spawn(move || {
            let job = job;
            let mut phase = progress_events(&shared, LAUNCHER_ID.to_string());
            let last = || {
                let mut waiting = || shared.emit(Event::Progress { app: LAUNCHER_ID.to_string(), phase: JobPhase::Waiting });
                claim_backend_restart(&shared, &stop, RESTART_WAIT, &mut waiting)
            };
            let result = match http.as_ref() {
                Some(http) => crate::self_update::update(&install, &release, &repo, platform, http, &paths, &stop, &mut phase, &last),
                None => Err("secure connections aren't available on this system".into()),
            };
            finish_launcher_update(&shared, job, result);
        });
    }

    fn nightly_context_with_paths(&self, paths: Result<Paths, String>) -> Option<Box<dyn Backend>> {
        if self.shared.channel != artcraft_launcher_core::nightly::InstallChannel::Stable {
            return None;
        }
        match paths.and_then(|paths| {
            crate::nightly_profile::validate_paths(&paths)?;
            Ok(paths)
        }) {
            Ok(paths) => Some(Box::new(self.nightly_with_paths(paths))),
            Err(reason) => Some(Box::new(RefusedNightlyBackend::new(reason, self.platform, self.shared.waker.clone()))),
        }
    }

    fn nightly_with_paths(&self, paths: Paths) -> Self {
        let waker = self.shared.waker.clone();
        Self::with_lifecycle(artcraft_launcher_core::nightly::InstallChannel::Nightly, move || waker(), paths, self.shared.lifecycle.clone())
    }

    fn installed(&self, app: &str) -> Option<Installed> {
        self.shared.installed.lock().unwrap_or_else(PoisonError::into_inner).get(app).cloned()
    }
}

/// Cheap local probe for retained Nightly installs or interrupted transactions on disk.
/// Returns `false` after a single `symlink_metadata` call when `pre-release/v1` does not exist;
/// returns `true` if any Nightly app is recorded, a manifest is unreadable, or a recovery journal
/// / staging entry is present so the Nightly backend opens to manage or recover it.
fn has_retained_nightly_records(paths: &Paths) -> bool {
    // Use the same boundary as nightly_context_with_paths before reading records.
    // On refusal, let that path surface the reason without opening the store.
    if crate::nightly_profile::validate_paths(paths).is_err() {
        return true;
    }
    match std::fs::symlink_metadata(&paths.data) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
        Ok(meta) if !meta.is_dir() => return true,
        Ok(_) => {}
    }
    match std::fs::symlink_metadata(paths.manifest()) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return true,
        Ok(meta) if !meta.is_file() => return true,
        Ok(_) => {
            let parsed = std::fs::read(paths.manifest()).ok().and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok());
            match parsed {
                None => return true,
                Some(manifest) if !manifest.apps.is_empty() => return true,
                Some(_) => {}
            }
        }
    }
    let Ok(entries) = std::fs::read_dir(&paths.data) else {
        return true;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return true;
        };
        let name = entry.file_name();
        if let Some(name) = name.to_str()
            && name.starts_with(".nightly-")
            && (name.ends_with("-journal-v1.jsonl") || name.ends_with("-pkg-op-v1.json"))
        {
            return true;
        }
    }
    if let Ok(entries) = std::fs::read_dir(paths.apps()) {
        for entry in entries {
            let Ok(entry) = entry else {
                return true;
            };
            let name = entry.file_name();
            if let Some(name) = name.to_str()
                && name.starts_with(".nightly-")
                && name.ends_with("-stage-v1")
            {
                return true;
            }
        }
    }
    false
}

#[derive(Clone, PartialEq, Eq)]
enum Work {
    /// Install or update. Carries the batch this job is part of, if any (see
    /// [`Command::InstallAll`]): where the platform needs a permission prompt, the batch shares one.
    Install(Option<crate::queue::Gather>),
    /// Install over the path the user agreed to overwrite (see [`Command::Replace`]).
    Replace(String),
    Uninstall,
    Launch(Vec<String>),
    /// Install the release the person picked by name (see [`Command::InstallChosen`]).
    Chosen(Chosen),
    /// Move the installed copy into this folder (see [`Command::Move`]).
    Move(String),
    /// Install the app in this format, then remove the old copy (see [`Command::SwitchFormat`]).
    Switch(PackageKind),
}

impl Work {
    fn nightly_operation(&self) -> NightlyOperation {
        match self {
            Self::Launch(_) => NightlyOperation::Open,
            Self::Uninstall => NightlyOperation::Uninstall,
            Self::Install(_) | Self::Replace(_) | Self::Chosen(_) | Self::Move(_) | Self::Switch(_) => NightlyOperation::Install,
        }
    }
}

/// The release the person picked by name in the version dialog, and what they agreed may be put
/// back instead of the installed version if going back fails ([`Event::GoBackFallback`]).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Chosen {
    tag: String,
    fallback: Option<WayBack>,
}

/// Whether `release` may be installed on `track`. The app stays part of the call because the
/// track is its own choice; that a Nightly is never an ordinary release is now shared policy.
fn release_matches_track(_app: &CraftApp, release: &Release, track: &VersionTrack, prereleases: bool) -> bool {
    match track {
        VersionTrack::Stable => {
            artcraft_launcher_core::release::ordinary_release_allowed(release)
                && (prereleases || (!release.prerelease && release.version.as_ref().is_some_and(version::is_stable)))
        }
        VersionTrack::Nightly => artcraft_launcher_core::release::is_nightly(release),
        VersionTrack::Pinned(tag) => &release.tag == tag,
    }
}

/// Whether `chosen` is a version picked by name that is older than the installed copy: the pinned
/// version, or the release `by_name` says the person picked in the version dialog
/// ([`Command::InstallChosen`]), on any track. A release a check found on its own (the latest one)
/// never is, so a feed can't send an app back to an older build.
fn is_chosen_downgrade(track: &VersionTrack, chosen: &Release, existing: Option<&Installed>, by_name: Option<&Chosen>) -> bool {
    let named = by_name.is_some_and(|c| c.tag == chosen.tag) || matches!(track, VersionTrack::Pinned(tag) if chosen.tag == *tag);
    let (Some(chosen_v), Some(installed_v)) = (chosen.version.as_ref(), existing.and_then(|i| i.version.as_ref())) else {
        return false;
    };
    named && version::is_newer(installed_v, chosen_v)
}

/// Why going back can't start yet.
#[derive(Debug, PartialEq, Eq)]
enum NoWayBack {
    /// Nothing changed, and nothing will until something else does.
    Refused(String),
    /// Only this release can be put back
    /// ([`RestorePoint::SameNumbers`](artcraft_launcher_core::rollback::RestorePoint::SameNumbers)),
    /// or, for a Windows Installer copy whose release isn't published any more, nothing: the
    /// person decides.
    Ask(Option<Box<Release>>),
}

/// What a downgrade puts back if it fails.
#[derive(Debug, PartialEq, Eq)]
enum Previous {
    Release(Release),
    /// Nothing, as the person agreed ([`WayBack::Nothing`]).
    Nothing,
}

/// For a version chosen by name that is older than the installed copy: what to put back if the
/// downgrade fails ([`artcraft_launcher_core::rollback::restore_point`]), the installed version's
/// own release or, once the person agreed to it (`by_name`'s `fallback`), a pre-release with its
/// numbers, or for a Windows Installer copy whose release was withdrawn, nothing.
/// `recorded`: the launcher's own record says which release the copy is. `None` for anything
/// else, without asking `list`.
fn downgrade_previous(
    app: &CraftApp,
    track: &VersionTrack,
    chosen: &Release,
    existing: Option<&Installed>,
    recorded: bool,
    by_name: Option<&Chosen>,
    list: impl FnOnce() -> Result<Vec<Release>, String>,
) -> Result<Option<Previous>, NoWayBack> {
    use artcraft_launcher_core::rollback::{RestorePoint, restore_point};
    let Some(installed) = existing.filter(|_| is_chosen_downgrade(track, chosen, existing, by_name)) else {
        return Ok(None);
    };
    let installed_v = installed.version.as_ref().map(ToString::to_string).unwrap_or_default();
    let releases = list().map_err(|e| {
        NoWayBack::Refused(format!("couldn't find {} {installed_v} to put back if going back fails ({e}), so nothing was changed.", app.name))
    })?;
    let agreed = by_name.and_then(|c| c.fallback.as_ref());
    match restore_point(&releases, installed, chosen, recorded) {
        RestorePoint::Exact(previous) => Ok(Some(Previous::Release(previous.clone()))),
        RestorePoint::SameNumbers(fallback) if agreed == Some(&WayBack::Release(fallback.tag.clone())) => {
            Ok(Some(Previous::Release(fallback.clone())))
        }
        RestorePoint::SameNumbers(fallback) => Err(NoWayBack::Ask(Some(Box::new(fallback.clone())))),
        // Going back is most wanted right after a release is withdrawn: the person may go back
        // without a way back, once they agreed to it. Only Windows Installer copies remove the
        // installed copy first; the rest keep the old copy or can't go back at all.
        RestorePoint::None if installed.source == artcraft_launcher_core::InstallSource::Msi && agreed == Some(&WayBack::Nothing) => {
            Ok(Some(Previous::Nothing))
        }
        RestorePoint::None if installed.source == artcraft_launcher_core::InstallSource::Msi => Err(NoWayBack::Ask(None)),
        RestorePoint::None => Err(NoWayBack::Refused(format!(
            "{} {installed_v} isn't published any more, so it couldn't be put back if going back fails. Nothing was changed.",
            app.name
        ))),
    }
}

/// What an install does with a Flatpak its repository updates: `flatpak update`, on Linux, and
/// only on the stable track (it follows the repository's latest build, never a pinned or nightly
/// one). `None` for any other copy, which [`install_plan`] decides; else the copy, or why the
/// update can't run. [`run_install`] and the UI's [`Event::Installable`] both ask this.
fn repository_update<'a>(app: &CraftApp, existing: Option<&'a Installed>, options: &BackendOptions) -> Option<Result<&'a Installed, String>> {
    let inst = existing.filter(|i| i.source == artcraft_launcher_core::InstallSource::Flatpak && i.externally_managed)?;
    Some(if !matches!(options.versions.get(app.id), None | Some(VersionTrack::Stable)) {
        Err(install::managed_elsewhere(app, inst, false).unwrap_or_else(|| "Update this app through its Flatpak repository".into()))
    } else if !cfg!(target_os = "linux") {
        Err(flatpak_unsupported(app))
    } else {
        Ok(inst)
    })
}

/// Why a Flatpak can't be updated on a system without Flatpak.
fn flatpak_unsupported(app: &CraftApp) -> String {
    format!("{} is a Flatpak, which is not supported on this platform", app.name)
}

/// Who asks [`install_plan`].
#[derive(Clone, Copy, Debug)]
enum Asking<'a> {
    /// An install: it asks this system what it can install now, and explains a refusal in full.
    Install,
    /// The installability answer: what this system could install a moment ago
    /// ([`Shared::system_kinds`]), and only whether a refusal would come.
    Answer(&'a install::SystemKinds),
}

/// What an install of `app` would download, worked out from what is installed and chosen
/// before anything is fetched.
struct InstallPlan {
    release: Release,
    platform: Platform,
    asset: Asset,
    kind: PackageKind,
}

/// Charges `key` this sweep's turn as its lookup starts; `None` stops a sweep whose consent changed.
/// A held catalog request was never sent, so it charges nothing, and an app its cached signed
/// catalog says nothing about keeps its previous result (`Some(false)`: nothing to publish).
fn start_nightly_lookup(shared: &Shared, key: &str, generation: u64, now: i64, held: bool, outcome: &crate::nightly_lookup::Outcome) -> Option<bool> {
    let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner);
    let mut state = shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
    if !options.nightly_enabled || state.generation != generation {
        return None;
    }
    if !held {
        state.attempt(key, now);
    } else if matches!(outcome, crate::nightly_lookup::Outcome::Indeterminate(_)) {
        state.defer(key);
        return Some(false);
    }
    Some(true)
}

/// Publish under the same consent lock Configure uses, so OFF (including OFF then ON)
/// invalidates old generations before any promotion. Indeterminate keeps the old selection
/// visibly stale, but cannot refresh its successful timestamp or install capability.
fn finish_nightly_result(
    app: &CraftApp,
    platform: Platform,
    generation: u64,
    outcome: crate::nightly_lookup::Outcome,
    origin: Origin,
    shared: &Shared,
    paths: &Paths,
) {
    if publish_nightly_result(app, platform, (generation, outcome, origin), None, shared, paths) {
        // Reporting may query the filesystem/host. Never do it under publication locks.
        report_partial(app, shared, paths, Some(platform));
    }
}

/// Descriptor failures belong to the exact job selection, not whichever catalog row is current
/// when the response arrives. Reporting, consent and state locks cover this predicate and write.
fn publish_nightly_result(
    app: &CraftApp,
    platform: Platform,
    (generation, mut outcome, origin): (u64, crate::nightly_lookup::Outcome, Origin),
    verification: Option<(&NightlySelection, &Stop)>,
    shared: &Shared,
    paths: &Paths,
) -> bool {
    use crate::nightly_lookup::Outcome;
    let system = shared.system_kinds();
    let _reporting = shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
    let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner);
    let mut state = shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
    if !options.nightly_enabled || state.generation != generation {
        return false;
    }
    if let Some((expected, stop)) = verification
        && (stop.check().is_err()
            || !nightly_selection_with_state(app, shared, platform, &options, &state).is_ok_and(|selected| selected == *expected))
    {
        return false;
    }
    if let Some((expected, _)) = verification
        && let crate::nightly_lookup::Outcome::Indeterminate(error) = outcome
    {
        outcome = crate::nightly_lookup::Outcome::VerificationFailed { tag: expected.release.tag.clone(), error };
    }
    let key = crate::nightly_lookup::key(app, platform);
    let now = crate::now();
    if let Outcome::NotListed { published_at } = &outcome
        && !(0..2 * 60 * 60).contains(&now.saturating_sub(*published_at))
    {
        outcome = Outcome::Indeterminate(crate::http::NightlyHttpError {
            over_budget: false,
            why: "The signed catalog omission expired before publication.".into(),
            retry_at: None,
        });
    }
    #[cfg(test)]
    if let Outcome::Verified(next) = &outcome {
        let previous = state.record(&key).tag.and_then(|tag| version::parse(&tag));
        if previous.as_ref().zip(next.release().version.as_ref()).is_some_and(|(old, next)| version::is_newer(old, next)) {
            outcome = Outcome::Indeterminate(crate::http::NightlyHttpError {
                over_budget: false,
                why: "Nightly discovery would regress the previous verified SemVer selection; it was kept stale.".into(),
                retry_at: None,
            });
        }
    }
    let mut record = match state.persist_outcome(paths, &key, now, &outcome) {
        Ok((record, recovered)) => {
            if recovered {
                shared.emit(Event::NightlyScheduling { app: app.id.into(), result: Ok(()) });
            }
            record
        }
        Err(error) => {
            outcome = Outcome::Indeterminate(crate::http::NightlyHttpError {
                over_budget: false,
                why: format!("Could not persist Nightly result metadata: {error}"),
                retry_at: state.record(&key).retry_at,
            });
            state.record(&key)
        }
    };
    let latest = match outcome {
        Outcome::Listed(listing) => {
            let release = listing.release.clone();
            shared.nightly_listings.lock().unwrap_or_else(PoisonError::into_inner).insert(app.id.into(), *listing);
            shared.nightly_verified.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id);
            shared.store_latest(app.id, &release);
            Some(LatestRelease::Found(release))
        }
        #[cfg(test)]
        Outcome::Verified(verified) => {
            let release = verified.release().clone();
            shared
                .nightly_listings
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(app.id.into(), crate::nightly_lookup::Listing { release: release.clone(), reconciled_at: now });
            shared.nightly_verified.lock().unwrap_or_else(PoisonError::into_inner).insert(app.id.into(), *verified);
            shared.store_latest(app.id, &release);
            Some(LatestRelease::Found(release))
        }
        Outcome::NotListed { .. } => {
            shared.nightly_listings.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id);
            shared.nightly_verified.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id);
            if shared.latest.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id).is_some() {
                shared.invalidate_download_size(app.id);
            }
            Some(LatestRelease::None)
        }
        #[cfg(test)]
        Outcome::NoCompatibleBuild => {
            shared.nightly_listings.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id);
            shared.nightly_verified.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id);
            shared.latest.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id);
            Some(LatestRelease::None)
        }
        // An install's descriptor verification is not catalog discovery: the recorded result (a
        // stale selection, or a time hold the status carries) is published below, and the job
        // reports its own error.
        Outcome::VerificationFailed { .. } => None,
        Outcome::Indeterminate(error) => {
            record.complete = false;
            record.message = Some(error.why.clone());
            verification.is_none().then_some(LatestRelease::Failed(error.why))
        }
    };
    let installable = nightly_installable(
        app,
        shared,
        Some(platform),
        &options,
        &system,
        record.complete && nightly_offer_ready(app, shared, platform, &state, now),
    );
    let mut status = nightly_status_with_state(app, shared, platform, &state, options.nightly_enabled, now);
    status.stale |= !record.complete;
    status.message = record.message;
    shared.emit_all(
        [
            Some(Event::Installable { app: app.id.into(), installable }),
            latest.map(|latest| Event::Latest { app: app.id.into(), latest, from: origin }),
            Some(Event::NightlyStatus { app: app.id.into(), status }),
        ]
        .into_iter()
        .flatten(),
    );
    true
}

/// A verified target, current consent and the owned private program must agree before effects.
/// This reads only the Nightly namespace: it never asks a stable package manager or adoption probe.
struct NightlyInstallPlan {
    verified: crate::nightly::VerifiedRelease,
    artifact: crate::nightly::VerifiedArtifact,
    existing: Option<Installed>,
    previous: Option<crate::manifest::Record>,
}

#[cfg(test)]
fn nightly_install_plan(app: &CraftApp, shared: &Shared, paths: &Paths, platform: Option<Platform>) -> Result<NightlyInstallPlan, String> {
    let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if !options.nightly_enabled {
        return Err("Developer build installs and updates are off. Retained copies and data are kept.".into());
    }
    let platform = platform.ok_or("This nightly target is not supported on this system.")?;
    selected_nightly(app, shared, platform)?;
    let verified = shared
        .nightly_verified
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(app.id)
        .cloned()
        .ok_or("No verified nightly descriptor is available.")?;
    nightly_verified_install_plan(app, shared, paths, platform, verified)
}

fn nightly_verified_install_plan(
    app: &CraftApp,
    shared: &Shared,
    paths: &Paths,
    platform: Platform,
    verified: crate::nightly::VerifiedRelease,
) -> Result<NightlyInstallPlan, String> {
    let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if !options.nightly_enabled {
        return Err("Developer build installs and updates are off.".into());
    }
    let adapter = crate::nightly_profile::for_app(app, platform)?;
    adapter.validate_profile(paths)?;
    if verified.adapter() != adapter {
        return Err("The verified nightly belongs to a different profile adapter.".into());
    }
    let target = verified.release().version.as_ref().ok_or("The verified nightly has no exact version.")?;
    let record = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.get(app.id).cloned();
    let existing = record.as_ref().map(|record| crate::nightly::owned_installation(app, record, paths, platform)).transpose()?;
    let system = shared.system_kinds();
    let artifact = verified
        .select(&options.kinds, existing.as_ref(), record.as_ref(), &system)
        .ok_or("No compatible nightly package format is available for this system.")?
        .clone();
    crate::nightly_profile::validate_download(paths, &artifact.asset)?;
    if let Some(installed) = existing.as_ref() {
        if installed.version.as_ref().is_none_or(|current| !version::is_update(target, current)) {
            return Err("The retained nightly is already at this version or newer; manual downgrades are not available.".into());
        }
    } else if matches!(artifact.kind, PackageKind::TarGz | PackageKind::AppImage | PackageKind::PortableZip) {
        let program = paths.apps().join(app.id);
        match std::fs::symlink_metadata(&program) {
            Ok(_) => return Err("The private program folder already exists without an owned nightly record; it was left unchanged.".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(NightlyInstallPlan { verified, artifact, existing, previous: record })
}

/// Runs only the verified private portable transaction; its commit can never update Stable's
/// manifest. Consent is checked again at the transactional commit, including after queue waits.
fn run_nightly_install(
    app: &CraftApp,
    shared: &Shared,
    platform: Option<Platform>,
    job: &mut install::Job<'_>,
    candidate: NightlySelection,
) -> Result<String, String> {
    let paths = job.paths;
    let adapter = crate::nightly_profile::for_app(app, platform.ok_or("This nightly platform is not supported.")?)?;
    let lease = crate::nightly_transaction::Lease::acquire(paths, adapter)?;
    #[cfg(target_os = "linux")]
    let _ = crate::nightly::reconcile_pending_package_op_with_lease(paths, adapter, &lease)?;
    store_nightly_manifest(shared, lease.manifest()?);
    let platform = platform.ok_or("This nightly platform is not supported.")?;
    let enabled = || job.stop.check().is_ok() && selected_nightly(app, shared, platform).is_ok_and(|current| current == candidate);
    if !enabled() {
        return Err("The selected Developer Build changed or is no longer current. Refresh before installing.".into());
    }
    adapter.validate_profile(paths)?;
    crate::nightly_profile::validate_download(paths, &candidate.asset)?;
    let started = Instant::now();
    let result = crate::nightly_lookup::verify_selected(
        app,
        platform,
        crate::now(),
        candidate.release.clone(),
        &mut |url, max, timeout, now| job.http.nightly_get_as(url, max, timeout, now, Priority::User),
        &|| started.elapsed(),
        &enabled,
    );
    let result = result.and_then(|verified| {
        verified.ok_or_else(|| crate::http::NightlyHttpError {
            why: "The selected build has no verified separate-profile package for this platform. Refresh before installing.".into(),
            retry_at: None,
            over_budget: false,
        })
    });
    let verified = match result {
        Ok(verified) => verified,
        Err(error) => {
            job.stop.check()?;
            let why = error.why.clone();
            if !error.over_budget
                && !publish_nightly_result(
                    app,
                    platform,
                    (candidate.generation, crate::nightly_lookup::Outcome::Indeterminate(error), Origin::ArtCraftApi),
                    Some((&candidate, job.stop)),
                    shared,
                    paths,
                )
            {
                job.stop.check()?;
                return Err("The selected Developer Build changed during verification; its obsolete response was discarded.".into());
            }
            return Err(format!(
                "Could not verify the selected Developer Build: {why}. Refresh before installing; retained copies were left unchanged."
            ));
        }
    };
    if !enabled() {
        return Err("The selected Developer Build changed during verification; nothing was downloaded.".into());
    }
    let NightlyInstallPlan { verified, artifact, existing, previous } = nightly_verified_install_plan(app, shared, paths, platform, verified)?;
    if artifact.asset != candidate.asset || artifact.kind != candidate.kind {
        return Err("The verified package differs from the selected catalog package. Refresh before installing.".into());
    }
    let mut committed = false;
    let mut commit_record = |record: &crate::manifest::Record| {
        crate::nightly::owned_installation(app, record, paths, platform)?;
        let consent = shared.options.lock().unwrap_or_else(PoisonError::into_inner);
        if !consent.nightly_enabled || shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner).generation != candidate.generation {
            return Err("Developer builds were turned off; the pending install was not committed.".into());
        }
        let updated = lease.publish(previous.as_ref(), Some(record))?;
        committed = true;
        drop(consent);
        store_nightly_manifest(shared, updated);
        Ok(())
    };
    // Waiting for a download turn can outlast the selection verified above: the exact catalog
    // build, package and Settings format are compared again before any package request.
    let still_selected = || {
        if selected_nightly(app, shared, platform).is_ok_and(|current| current == candidate) {
            Ok(())
        } else {
            Err("The selected Developer Build changed or is no longer current. Refresh before installing.".to_owned())
        }
    };
    let result = install::install_nightly_at(
        (&verified, &artifact),
        (existing.as_ref(), previous.as_ref()),
        job,
        Some(&mut commit_record),
        &lease,
        &still_selected,
    );
    // Even an error can follow a real atomic manifest replacement. Never report the old
    // in-memory record as authoritative after the transaction has classified that boundary.
    store_nightly_manifest(shared, lease.manifest()?);
    let record = result?;
    if record.is_none() || !committed {
        return Err("The nightly transaction did not commit its private record.".into());
    }
    Ok(installed_text(app, existing.is_some(), verified.release()))
}

/// The checks an install makes before it downloads anything: a copy installed outside the
/// launcher (a system binary, a repository package) isn't replaced; the release must be known and
/// on the chosen version track; and it must have a package that can replace the copy the way it
/// was installed. [`run_install`] and the UI's [`Event::Installable`] both ask this, so the UI
/// never offers an update the install would refuse.
fn install_plan(
    app: &CraftApp,
    latest: Option<Release>,
    platform: Option<Platform>,
    options: &BackendOptions,
    (existing, record): (Option<&Installed>, Option<&crate::manifest::Record>),
    asking: Asking<'_>,
) -> Result<InstallPlan, String> {
    let managed = existing.and_then(|e| match asking {
        Asking::Install => install::managed_elsewhere(app, e, false),
        // No pacman lookup for the wording of a refusal: only yes or no is wanted.
        Asking::Answer(_) => install::is_managed_elsewhere(app, e).then(String::new),
    });
    if let Some(msg) = managed {
        return Err(msg);
    }
    let platform = platform.ok_or("this system isn't supported")?;
    let release = latest.ok_or("the selected release hasn't been found yet. Check for updates first.")?;
    let track = options.versions.get(app.id).unwrap_or(&VersionTrack::Stable);
    if app.has_separate_nightly_channel()
        && (artcraft_launcher_core::release::separate_channel_nightly(&release) || artcraft_launcher_core::release::is_nightly_track(track))
    {
        return Err("Nightly builds use the separate developer channel; the stable copy was left unchanged.".into());
    }
    if !release_matches_track(app, &release, track, options.prereleases) {
        return Err("the selected version isn't available yet. Check for updates before installing.".into());
    }
    let system = match asking {
        Asking::Install => None,
        Asking::Answer(system) => Some(system),
    };
    let (asset, kind) = planned_asset_on(app, &release, platform, options, (existing, record), system).ok_or_else(|| {
        if platform.os == artcraft_launcher_core::Os::Linux
            && options.install_locations.folder(app.id).is_some()
            && existing.is_none()
            && record.is_none()
        {
            "this release has no AppImage for a custom install folder".to_string()
        } else {
            format!("{} {} has no download for {}", app.name, release.version_label(), platform.label())
        }
    })?;
    Ok(InstallPlan { release, platform, asset, kind })
}

/// Plans and runs an install or update of `app` from its latest known release, and returns the
/// message to show. `place` is the job's spot in the download line, used when the download starts.
#[allow(clippy::too_many_arguments)]
fn run_install(
    app: &CraftApp,
    shared: &Shared,
    paths: &Paths,
    http: Option<&Http>,
    platform: Option<Platform>,
    options: &BackendOptions,
    existing: Option<&Installed>,
    record: Option<&crate::manifest::Record>,
    stop: &Stop,
    approved: Option<&str>,
    source: Option<&dyn ReleaseSource>,
    batch: Option<crate::queue::Gather>,
    place: Option<crate::downloads::Place<'static>>,
    by_name: Option<&Chosen>,
    nightly_candidate: Option<NightlySelection>,
) -> Result<String, String> {
    if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
        if approved.is_some() || batch.is_some() || by_name.is_some() {
            return Err("Nightly cannot use Stable replacement or shared installer-batch permission.".into());
        }
        let locations = Default::default();
        let mut phase = progress_events(shared, app.id.to_owned());
        let mut job = install::Job {
            http: http.ok_or("Secure connections are not available.")?,
            paths,
            stop,
            phase: &mut phase,
            install_locations: &locations,
            replace: false,
            approved_path: None,
            downgrade: None,
            batch: None,
            place,
            put_back: None,
        };
        let candidate = nightly_candidate.ok_or("No current catalog candidate was selected. Refresh before installing.")?;
        return run_nightly_install(app, shared, platform, &mut job, candidate);
    }
    // The ways out below that never reach the installer (a missing release, the overwrite
    // question, a paused download) free the rest of the batch at once; from `install_at` on, the
    // same guard does it there.
    let mut batch = install::BatchPlace(batch);
    if let Some(update) = repository_update(app, existing, options) {
        // A repository-managed Flatpak never joins the batch's installer call: leave before its
        // own update (network, maybe a prompt) so the ready members don't wait for it.
        drop(batch);
        let inst = update?;
        // Its repository decides the version: a release picked by name can't be installed here.
        if by_name.is_some() {
            return Err(install::managed_elsewhere(app, inst, false).unwrap_or_else(|| "Update this app through its Flatpak repository".into()));
        }
        #[cfg(target_os = "linux")]
        {
            shared.emit(Event::Progress { app: app.id.to_string(), phase: JobPhase::Installing });
            let mut phase = |p| shared.emit(Event::Progress { app: app.id.to_string(), phase: p });
            let default_id = app.bundle_id();
            let target_id = inst.package.as_deref().unwrap_or(&default_id);
            let scope = crate::packages::flatpak_scope(inst.installation.as_deref());
            let deployed_commit = || {
                crate::process::capture_flatpak(&["info", &scope, "--show-commit", target_id], std::time::Duration::from_secs(15))
                    .filter(|value| !value.trim().is_empty())
            };
            let before = deployed_commit();
            install::linux::update_flatpak_app(app, target_id, inst.installation.as_deref(), inst.origin.as_deref(), stop, &mut phase)?;
            let after = deployed_commit();
            return Ok(match (before, after) {
                (Some(before), Some(after)) if before.trim() == after.trim() => {
                    format!("{} is already up to date", app.name)
                }
                (Some(_), Some(_)) => {
                    format!("{} was updated through its Flatpak repository", app.name)
                }
                _ => format!("Flatpak finished checking {} for updates", app.name),
            });
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = inst;
            return Err(flatpak_unsupported(app));
        }
    }
    // Each copy of the launcher (the Flatpak build, a host build) keeps its own install record. A
    // found AppImage another copy installed, whose marked menu entry runs that very file, is
    // updated as this one's own: replaced, and its entry moved to the new copy.
    #[cfg(target_os = "linux")]
    let found_copy = existing;
    let adopted = install::adopted_appimage(app, existing, record);
    let adopted_copy =
        adopted.as_ref().and(existing).map(|found| Installed { source: artcraft_launcher_core::InstallSource::Launcher, ..found.clone() });
    let (existing, record) = match (adopted.as_ref(), adopted_copy.as_ref()) {
        (Some(record), Some(copy)) => (Some(copy), Some(record)),
        _ => (existing, record),
    };
    let latest = shared.latest.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned();
    let InstallPlan { release, platform, asset, kind } = install_plan(app, latest, platform, options, (existing, record), Asking::Install)?;
    // The person picked a release by name: install that one, or nothing.
    if let Some(chosen) = by_name.filter(|c| c.tag != release.tag) {
        return Err(format!("{} {} isn't the version to install any more, so nothing was changed. Choose the version again.", app.name, chosen.tag));
    }
    let http = http.ok_or("secure connections aren't available on this system")?;
    let track = options.versions.get(app.id).unwrap_or(&VersionTrack::Stable);
    // Going back to a version chosen by name. A macOS bundle, a launcher AppImage or Flatpak keeps the old
    // copy until the new one is in place. Otherwise the installed version's own package is found
    // first, so a downgrade that fails can put it back. Without it nothing changes.
    let keeps_old_copy = install::keeps_old_copy(kind, existing, record);
    let previous = if keeps_old_copy {
        None
    } else {
        // The launcher's own record of which release this registration is (see
        // `detect::with_recorded_release`): such a copy is never taken for a pre-release.
        // `existing` is the copy after detection, so a release candidate the launcher recorded
        // already reads as that candidate; `record_describes` matches the numbers-only version
        // Windows reports and is then false. That is harmless: `restore_point` finds the published
        // candidate itself as the exact release and never needs the same-numbers fallback.
        let recorded = {
            let manifest = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner);
            recorded_copy(&manifest, app, existing)
        };
        let previous = downgrade_previous(app, track, &release, existing, recorded, by_name, || {
            source
                .ok_or_else(|| "secure connections aren't available on this system".to_string())?
                .versions(&release_query(load_feed(paths).as_ref(), app))
        });
        match previous {
            Ok(previous) => previous,
            Err(NoWayBack::Refused(why)) => return Err(why),
            // Asked first, like an overwrite: the UI's question answers it.
            Err(NoWayBack::Ask(fallback)) => {
                // Only asked about a release that has a package to put back.
                if let Some(fallback) = &fallback
                    && planned_asset(app, fallback, platform, options, existing, record).is_none_or(|(_, k)| k != kind)
                {
                    return Err(format!("{} {} has no matching download to put back, so nothing was changed.", app.name, fallback.version_label()));
                }
                let installed = existing.and_then(|i| i.version.as_ref()).map(ToString::to_string).unwrap_or_default();
                shared.emit(Event::GoBackFallback {
                    app: app.id.to_string(),
                    installed: installed.clone(),
                    chosen: release.tag.clone(),
                    fallback: fallback.map_or(WayBack::Nothing, |f| WayBack::Release(f.tag.clone())),
                });
                return Err(format!("{} {installed} isn't published, so going back waits for your answer. Nothing was changed.", app.name));
            }
        }
    };
    let without_way_back = previous == Some(Previous::Nothing);
    let previous = match previous {
        Some(Previous::Release(previous)) => Some(previous),
        Some(Previous::Nothing) | None => None,
    };
    let previous_asset = match &previous {
        Some(p) => Some(
            planned_asset(app, p, platform, options, existing, record)
                .filter(|(_, k)| *k == kind)
                .map(|(a, _)| a)
                .ok_or_else(|| format!("{} {} has no matching download to put back, so nothing was changed.", app.name, p.version_label()))?,
        ),
        None => None,
    };
    let downgrade = if keeps_old_copy {
        is_chosen_downgrade(track, &release, existing, by_name).then_some(install::Downgrade::KeepOldCopy)
    } else if without_way_back {
        Some(install::Downgrade::WithoutWayBack)
    } else {
        previous.as_ref().zip(previous_asset.as_ref()).map(|(previous, asset)| install::Downgrade::Reinstall { previous, asset })
    };
    // An update of a copy that is there puts no app anywhere new, so an app that ended up inside
    // another's folder before still updates. A portable copy's program can be gone since the app was
    // last looked for.
    let gone = record.is_some_and(|record| kind == PackageKind::PortableZip && record.kind == kind && !record.path.is_file());
    if (existing.is_none() || gone)
        && let Some(place) = install_place(app, shared, paths, kind, record, options)?
    {
        shared.hold(app, place);
    }
    let occupied = install::occupied(app, &asset, kind, existing, record, &options.install_locations, paths)?;
    let replace = match replace_consent(occupied.as_deref(), approved) {
        Consent::Free => false,
        Consent::Given => true,
        Consent::Ask(path) => {
            shared.emit(Event::Occupied { app: app.id.to_string(), path: path.display().to_string() });
            return Err(format!("{} already exists", path.display()));
        }
    };
    let approved_path = occupied.as_deref().filter(|_| replace);
    let mut phase = progress_events(shared, app.id.to_string());
    // Before the job takes the place in an "Update all": when this fails, the place is still
    // `batch`'s to give up, and the other updates do not wait for this one.
    let guard = guard_folder(shared, paths, record)?;
    let mut job = Job {
        http,
        paths,
        stop,
        phase: &mut phase,
        install_locations: &options.install_locations,
        replace,
        approved_path,
        downgrade,
        batch: batch.take(),
        place,
        put_back: None,
    };
    let mut commit_record = |record: &crate::manifest::Record| commit_record(app, shared, paths, record);
    let new_record = match install::install_at(app, &release, &asset, kind, existing, record, &mut job, Some(&mut commit_record)) {
        Ok(new_record) => new_record,
        Err(e) => {
            if let Some((record, root)) = record.zip(guard) {
                settle_guard(shared, paths, &record.path, root);
            }
            // A failed Windows Installer downgrade that put `previous` back reports which
            // registration that package is in now; only then is a release recorded for it.
            if let Some(put_back) = job.put_back.take()
                && let Some(previous) = previous.as_ref()
            {
                remember_put_back(app, shared, paths, previous, &put_back);
            }
            return Err(e);
        }
    };
    #[cfg(target_os = "linux")]
    let new_path = new_record.as_ref().map(|r| r.path.clone());
    // Windows Installer keeps only the numbers of the version: remember which release this was.
    let released =
        if new_record.is_none() && kind == PackageKind::Msi { installed_release(&release, shared.host.registered(app).as_ref()) } else { None };
    {
        let mut m = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner);
        // The update is over: the new record, or none, stands for the folder from here.
        let unmarked = guard.is_some_and(|root| crate::relocate::release(&mut m, root));
        let changed = unmarked
            | match new_record {
                Some(r) => {
                    // A copy an earlier update left without its program has one again.
                    if let Some(root) = r.path.parent() {
                        crate::relocate::release(&mut m, root);
                    }
                    m.apps.insert(app.id.to_string(), r);
                    true
                }
                // Installed the platform's own way: any old launcher record is stale.
                None => m.apps.remove(app.id).is_some(),
            };
        let release_changed = match released {
            Some(r) => m.releases.insert(app.id.to_string(), r.clone()).as_ref() != Some(&r),
            None => m.releases.remove(app.id).is_some(),
        };
        if (changed || release_changed)
            && let Err(e) = m.save(&paths.manifest())
        {
            log::warn!("couldn't save the install record: {e}");
        }
    }
    let done = installed_text(app, existing.is_some(), &release);
    // A found AppImage the launcher can't show it wrote stays where it was: say so, and where.
    #[cfg(target_os = "linux")]
    if kind == PackageKind::AppImage
        && let Some(new) = &new_path
    {
        match &adopted {
            // The launcher's own copy: say what of its replacement didn't go through.
            Some(adopted) => {
                if let Some((kept, menu)) = install::linux::adopted_outcome(app, &adopted.path, new) {
                    log::warn!("{}: after the update, older copy kept: {kept:?}, menu entry opens the new copy: {menu:?}", app.name);
                    return Ok(adopted_outcome_text(&done, kept.as_deref(), menu));
                }
            }
            None => {
                if let Some((old, menu)) = install::linux::left_behind(app, found_copy, new) {
                    log::warn!("{}: left the older copy {} in place; the launcher has no record of installing it", app.name, old.display());
                    return Ok(left_behind_text(&done, &old, menu));
                }
            }
        }
    }
    Ok(done)
}

/// The result of an update of an AppImage the launcher took as its own whose replacement didn't
/// fully go through (see [`install::linux::adopted_outcome`]): `kept` is the older copy that
/// couldn't be removed; `menu` whether the menu entry opens the new copy, `None` when unknown.
#[cfg(target_os = "linux")]
fn adopted_outcome_text(done: &str, kept: Option<&std::path::Path>, menu: Option<bool>) -> String {
    let mut text = format!("{done}.");
    if let Some(old) = kept {
        text.push_str(&format!(" The older copy {} couldn't be removed.", old.display()));
    }
    match menu {
        Some(true) => {}
        Some(false) => text.push_str(" The menu entry couldn't be updated to open the new version."),
        None => text.push_str(" The menu entry couldn't be read to check that it opens the new version."),
    }
    text
}

/// The result of an update that left the older AppImage `old` in place (see
/// [`install::linux::left_behind`]); `menu` whether the app's menu entry still opens it,
/// `None` when its entry can't be read.
#[cfg(target_os = "linux")]
fn left_behind_text(done: &str, old: &std::path::Path, menu: Option<bool>) -> String {
    let old = old.display();
    match menu {
        Some(true) => format!("{done}. {old} wasn't installed by this launcher, so it was left in place, and the menu still opens it."),
        Some(false) => format!("{done}. {old} wasn't installed by this launcher, so it was left in place."),
        None => format!(
            "{done}. {old} wasn't installed by this launcher, so it was left in place; its menu entry couldn't be read to check whether it still opens it."
        ),
    }
}

/// Whether a job took `app` up or ended, or its install record changed, since a detection read
/// them (`revision`, `record`). What that detection found is then the copy as it was before: a
/// move switches the record and removes the old copy. The job reports the app itself when it
/// ends, so the older answer is dropped instead of being published after it. The revision counts
/// on every channel, so a move there and back, which leaves an equal record, is seen too.
fn overtaken(shared: &Shared, app: &str, revision: u64, record: Option<&crate::manifest::Record>) -> bool {
    shared.job_revision(app) != revision || shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.get(app) != record
}

/// Saves `record` as the launcher's record of `app`. The copy in memory changes only once the
/// file is written, so a failed save leaves both saying what is on disk.
fn commit_record(app: &CraftApp, shared: &Shared, paths: &Paths, record: &crate::manifest::Record) -> Result<(), String> {
    update_manifest(shared, paths, |manifest| {
        manifest.apps.insert(app.id.to_string(), record.clone());
    })
    .map(drop)
}

/// Saves the launcher's records with `change` made, in one write. The copy in memory changes
/// only once the file is written. Says whether the saved file is sure to outlast a power cut.
fn update_manifest(shared: &Shared, paths: &Paths, change: impl FnOnce(&mut Manifest)) -> Result<crate::paths::Saved, String> {
    let mut manifest = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner);
    let mut updated = manifest.clone();
    change(&mut updated);
    let saved = updated.save_lasting(&paths.manifest())?;
    *manifest = updated;
    Ok(saved)
}

/// Before an update of a portable copy whose program is there: marks the copy's folder, and
/// saves that. An update that takes the program away and cannot put it back leaves a record that
/// names no program, so the record holds nothing ([`crate::relocate::holder`]), yet the folder
/// still has the app's other files and a repair writes the program there again. With the mark no
/// other app is moved inside it, after the launcher starts again too.
///
/// It is saved first, while the copy is whole: an update that cannot save it does not start, so
/// no failure of the save leaves such a folder free. A copy whose program is already gone was
/// removed outside the launcher and is not marked. [`settle_guard`] takes the mark off.
fn guard_folder<'a>(shared: &Shared, paths: &Paths, record: Option<&'a crate::manifest::Record>) -> Result<Option<&'a std::path::Path>, String> {
    let Some(root) = record.filter(|record| record.kind == PackageKind::PortableZip && record.path.is_file()).and_then(|r| r.path.parent()) else {
        return Ok(None);
    };
    update_manifest(shared, paths, |manifest| crate::relocate::keep(manifest, root))
        .map_err(|e| format!("The launcher couldn't save its install record ({e}), so nothing was changed."))?;
    Ok(Some(root))
}

/// After the update [`guard_folder`] marked `root` for failed: when `program` is still there
/// the old copy was put back, its record holds the folder, and the mark goes. A save that fails
/// leaves the mark, which refuses more, not less. With the program gone the mark stays.
fn settle_guard(shared: &Shared, paths: &Paths, program: &std::path::Path, root: &std::path::Path) {
    if program.is_file()
        && let Err(e) = update_manifest(shared, paths, |manifest| {
            crate::relocate::release(manifest, root);
        })
    {
        log::warn!("couldn't save that {} is its app's own again: {e}", root.display());
    }
}

/// What the launcher's records say against `app` going into `folder` ([`crate::relocate::taken`]).
fn held(app: &CraftApp, shared: &Shared, folder: &std::path::Path) -> Option<crate::relocate::Taken> {
    let ask = |busy: &std::collections::HashSet<String>| {
        let manifest = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner);
        crate::relocate::taken(&manifest, app.id, folder, |id, record| record.path.is_file() || busy.contains(id))
    };
    // An update takes the old program away before it writes the new one, so a program that
    // is missing is asked about twice, with the running jobs read in between: an update at
    // work at the first look is either still running at the second, or has put a program
    // back by then. The two locks are never held together.
    ask(&Default::default()).or_else(|| {
        let busy = shared.jobs.lock().unwrap_or_else(PoisonError::into_inner).keys().cloned().collect();
        ask(&busy)
    })
}

/// Why `app` can't go into the folder that is `taken`, for the person.
fn taken_text(app: &CraftApp, taken: &crate::relocate::Taken) -> String {
    let name = |id: &str| CraftApp::by_id(id.strip_prefix("nightly:").unwrap_or(id)).map_or("another app", |other| other.name);
    match taken {
        crate::relocate::Taken::Held(holder) => {
            format!("That folder is inside {}'s own folder, which moves as a whole. Choose another folder.", name(holder))
        }
        crate::relocate::Taken::Holds(inner) => {
            let inner = name(inner);
            format!("{inner} is inside {}'s own folder, which moves as a whole. Move {inner} to another folder first.", app.name)
        }
        crate::relocate::Taken::Coming => {
            "Another app is being installed in that folder, or moved into or out of it, right now. Try again when that has finished.".to_string()
        }
        // Not "remove it first": what that copy saved since its move is in that folder only, and
        // the move's own notice says how to keep it. A copy an update left without its program
        // is repaired in that folder.
        crate::relocate::Taken::Kept => {
            "That folder is inside one that still holds an app's files after a move or an update. Choose another folder.".to_string()
        }
    }
}

/// The place of an install among the running moves ([`crate::relocate::reserve`]), for an `app`
/// with no copy that is there. A new copy must not land in another portable app's own folder. A
/// portable one makes its folder its own, so no other app may be in it: the person can have moved
/// one there while this app's record named a program that is gone, and that record held nothing.
/// Either way the outer app's next move would carry the inner app off.
fn install_place(
    app: &CraftApp,
    shared: &Shared,
    paths: &Paths,
    kind: PackageKind,
    record: Option<&crate::manifest::Record>,
    options: &BackendOptions,
) -> Result<Option<crate::relocate::Reserved>, String> {
    let Some(folder) = install::lands_in(app, kind, record, &options.install_locations, paths)? else { return Ok(None) };
    let own = (kind == PackageKind::PortableZip).then(|| folder.clone());
    // Looked for on this machine now: a Windows Installer copy has no record, and the last look can
    // be older than a copy that came or went since.
    let holds = || {
        let manifest = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let snapshot = shared.host.snapshot();
        let inside = |copy: Installed| crate::relocate::within(std::path::Path::new(&copy.location), &folder);
        let mut others = artcraft_launcher_core::hosted_catalog::apps().iter().filter(|other| other.id != app.id);
        others
            .find(|other| shared.host.detect(other, &manifest, &snapshot).is_some_and(inside))
            .map(|other| crate::relocate::Taken::Holds(other.id.into()))
    };
    let taken = || held(app, shared, &folder).or_else(|| own.as_ref().and_then(|_| holds()));
    crate::relocate::reserve(&folder, own.clone(), None, taken).map(Some).map_err(|taken| taken_text(app, &taken))
}

/// One move: the folder the person picked and the job's stop. The rest is what a Windows
/// Installer copy needs to fetch its own package; nothing else about a move uses the network.
#[cfg_attr(not(windows), allow(dead_code))]
struct MoveJob<'a> {
    folder: &'a str,
    stop: &'a Stop,
    http: Option<&'a Http>,
    platform: Option<Platform>,
    options: &'a BackendOptions,
    source: Option<&'a dyn ReleaseSource>,
}

/// [`Command::Move`]: moves the launcher's own copy of `app` into `folder` (see
/// [`crate::relocate`]). The record switches only once the whole copy is in the new place. A
/// Windows Installer copy for this account is installed again in the new folder instead (see
/// `backend_move_msi.rs`): that one is not copy-first.
fn run_move(
    app: &CraftApp,
    shared: &Shared,
    paths: &Paths,
    existing: Option<&Installed>,
    record: Option<&crate::manifest::Record>,
    job: &MoveJob<'_>,
) -> Result<String, String> {
    let installed = existing.ok_or_else(|| format!("{} isn't installed", app.name))?;
    // The downloads folder is cleared and moved as a whole: an app inside it would go with it.
    if crate::relocate::within(std::path::Path::new(job.folder), &paths.downloads()) {
        return Err("That folder is where the launcher keeps its downloads. Choose another folder.".into());
    }
    // A portable app's folder moves whole: downloads kept inside it would leave the launcher.
    if record.is_some_and(|record| crate::relocate::overlaps(record, &paths.downloads())) {
        return Err("The launcher keeps its downloads with this app. Move the downloads to another folder first.".into());
    }
    // Another portable app's folder moves whole too, and would take this app with it. Held to
    // the end of the job, so a move started meanwhile sees this one's folder before any record
    // names it. The place the app leaves is held with it: the old copy can be out of it for a
    // while, and may then stay there whole or be put back.
    let picked = std::path::Path::new(job.folder);
    let old = record.filter(|record| record.kind == PackageKind::PortableZip).and_then(|record| record.path.parent());
    let own = old.map(|_| picked.join(app.id));
    let leaves = old.unwrap_or(std::path::Path::new(&installed.location));
    let place = crate::relocate::reserve(picked, own, Some(leaves.to_path_buf()), || held(app, shared, picked));
    shared.hold(app, place.map_err(|taken| taken_text(app, &taken))?);
    #[cfg(windows)]
    if crate::relocate::support(app, &installed.location, record) == crate::relocate::Support::PerUser {
        return move_msi::run(app, shared, paths, installed, record, job);
    }
    let MoveJob { folder, stop, .. } = *job;
    // A portable copy's old folder may be left whole, with no record to name it. It is marked in
    // the write that switches the record, so it is held across that switch and after the
    // launcher starts again.
    let mut commit = |moved: &crate::manifest::Record| {
        update_manifest(shared, paths, |manifest| {
            manifest.apps.insert(app.id.to_string(), moved.clone());
            if let Some(old) = old {
                crate::relocate::keep(manifest, old);
            }
        })
    };
    let moved = crate::relocate::move_install(app, &installed.location, record, std::path::Path::new(folder), &paths.cache, stop, &mut commit)?;
    // An old copy that was removed is no longer held, and one that stayed is held where it is.
    if let Some(old) = old
        && let Err(e) = update_manifest(shared, paths, |manifest| crate::relocate::settle_old_copy(manifest, old, &moved))
    {
        log::warn!("couldn't save what became of the old copy in {}: {e}", old.display());
    }
    let place = moved.record.path.parent().map_or_else(|| folder.to_string(), crate::relocate::shown);
    // What the old copy saves from now on, when it quits for one, is in the old folder only.
    let recover = "copy anything it saved since into the new folder before you remove the old one";
    let kept = if let Some(at) = moved.old_at.as_deref().map(crate::relocate::shown) {
        if moved.left_behind == 0 {
            return Ok(format!("{} was moved to {place}. An empty folder of the old copy was left in {at}.", app.name));
        }
        let what = if moved.old_copy == crate::relocate::OldCopy::Removed { "Some files of the old copy were" } else { "The old copy was" };
        format!(
            "{} was moved to {place}. {what} left in {at}, because another folder took the old one's name. Quit the old copy if it is open, then {recover}.",
            app.name
        )
    } else if moved.old_copy == crate::relocate::OldCopy::Running {
        format!(
            "{} was moved to {place}. It was running from the old folder, so the old copy was left there whole. Quit it, then {recover}.",
            app.name
        )
    } else if moved.old_copy == crate::relocate::OldCopy::Unconfirmed {
        format!(
            "{} was moved to {place}. Windows didn't say whether it was still running from the old folder, so the old copy was left there whole. Quit it if it is open, then {recover}.",
            app.name
        )
    } else if moved.old_copy == crate::relocate::OldCopy::InUse {
        format!(
            "{} was moved to {place}. Something in the old folder was in use or could not be checked, so the old copy was left there whole. Quit it if it is open, then {recover}.",
            app.name
        )
    } else if moved.old_copy == crate::relocate::OldCopy::CopyUnsure {
        format!(
            "{} was moved to {place}. The disk didn't confirm that the new copy is saved for good, so the old copy was left in the old folder whole. Check that the app opens from the new folder. Quit the old copy if it is open, then {recover}.",
            app.name
        )
    } else if moved.old_copy == crate::relocate::OldCopy::RecordUnsure {
        format!(
            "{} was moved to {place}. The disk didn't confirm that the launcher's record of the move is saved for good, so the old copy was left in the old folder whole. Quit it if it is open, then {recover}.",
            app.name
        )
    } else if moved.left_behind == 0 {
        return Ok(format!("{} was moved to {place}", app.name));
    } else {
        return Ok(format!("{} was moved to {place}. Some files of the old copy were left in the old folder.", app.name));
    };
    // Nothing says this again later, and a message that goes by itself is easily missed.
    shared.emit(Event::Acknowledge { app: app.id.to_string(), message: kept.clone() });
    Ok(kept)
}

/// What the launcher keeps of the Windows Installer copy it just installed from `release` (see
/// [`InstalledRelease`](crate::manifest::InstalledRelease)): the release, tied to the registration
/// `found` that is there now, when that copy has the release's numbers. `None` when the system
/// shows no such copy, so nothing unverified is ever recorded.
fn installed_release(release: &Release, found: Option<&Installed>) -> Option<crate::manifest::InstalledRelease> {
    let found = found.filter(|f| f.source == artcraft_launcher_core::InstallSource::Msi)?;
    let (seen, full) = (found.version.as_ref()?, release.version.as_ref()?);
    let package = found.package.clone().filter(|code| !code.is_empty())?;
    ((seen.major, seen.minor, seen.patch) == (full.major, full.minor, full.patch) && (seen.pre.is_empty() || seen == full))
        .then(|| crate::manifest::InstalledRelease { tag: release.tag.clone(), version: full.to_string(), package })
}

/// Whether the launcher's record says which release the installed copy `existing` is, read
/// exactly as detection reads it ([`crate::detect::record_describes`], numbers included): only
/// then may the fallback decision conclude anything from it. A record whose numbers don't match
/// the copy describes another release, not this one.
fn recorded_copy(manifest: &Manifest, app: &CraftApp, existing: Option<&Installed>) -> bool {
    crate::detect::record_describes(existing, manifest.releases.get(app.id))
}

/// After a Windows Installer downgrade that failed and put `previous` back: the install reports
/// the registration that package is in now (the one product code, carrying the previous release's
/// numbers, that the put-back is; see [`install::PutBack`]), and that release is recorded for
/// exactly that registration. Nothing is read off the registry here, and a put-back after a
/// removal that stopped partway reports nothing at all — a registration it left behind that
/// happens to have the same numbers never gets the release, and the copy that was there before
/// keeps its own.
fn remember_put_back(app: &CraftApp, shared: &Shared, paths: &Paths, previous: &Release, put_back: &install::PutBack) {
    let Some(version) = previous.version.as_ref() else { return };
    let record =
        crate::manifest::InstalledRelease { tag: previous.tag.clone(), version: version.to_string(), package: put_back.product_code.clone() };
    let mut m = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner);
    if m.releases.get(app.id) == Some(&record) {
        return;
    }
    m.releases.insert(app.id.to_string(), record);
    if let Err(e) = m.save(&paths.manifest()) {
        log::warn!("couldn't save the install record: {e}");
    }
}

/// Whether an install may write over what is at its destination.
#[derive(Debug, PartialEq, Eq)]
enum Consent<'a> {
    /// Nothing the launcher didn't put there is in the way.
    Free,
    /// The user agreed to overwrite exactly this destination.
    Given,
    /// Something is in the way and the user hasn't agreed to overwrite it: ask.
    Ask(&'a std::path::Path),
}

/// The user's agreement to replace a file covers the path they were shown (`approved`), and only
/// that one. The release can change between the question and the answer (a new version, another
/// asset, another folder), and the install then writes somewhere else: it must not take the old
/// "yes" as leave to overwrite a different file (CWE-367).
fn replace_consent<'a>(occupied: Option<&'a std::path::Path>, approved: Option<&str>) -> Consent<'a> {
    match occupied {
        None => Consent::Free,
        Some(path) if approved == Some(path.display().to_string().as_str()) => Consent::Given,
        Some(path) => Consent::Ask(path),
    }
}

/// What a finished install tells the user.
fn installed_text(app: &CraftApp, update: bool, release: &Release) -> String {
    let verb = if update { "updated to" } else { "installed:" };
    format!("{} {verb} {}", app.name, release.version_label())
}

/// Whether an install whose job failed with `error` went in all the same. Only a failed call
/// shared by several apps (Linux packages installed together) can have installed some of them;
/// any other error, a cancellation or a pause stands, whatever is found afterwards.
fn landed_despite(error: &str, before: Option<&Installed>, after: Option<&Installed>, latest: &version::Version) -> bool {
    !is_paused(error) && error != CANCELLED && error != INSTALL_CANCELLED && install::failed_in_shared_call(error) && landed(before, after, latest)
}

/// Whether an install took, whatever its job reported: `latest` is there now and wasn't before.
fn landed(before: Option<&Installed>, after: Option<&Installed>, latest: &version::Version) -> bool {
    let has_latest = |copy: Option<&Installed>| copy.and_then(|i| i.version.as_ref()).is_some_and(|v| !version::is_update(latest, v));
    has_latest(after) && !has_latest(before)
}

fn finish_launcher_update(shared: &Shared, job: JobGuard, result: Result<(), String>) {
    // A failed update still owns the launcher reservation here. Clear its claim before
    // retirement can admit a new updater; success deliberately keeps restart held.
    if result.is_err() {
        shared.lifecycle.restarting.store(false, Ordering::SeqCst);
    }
    drop(job);
    #[cfg(test)]
    nightly_lifecycle_review_tests::after_update_retirement();
    match result {
        Ok(()) => shared.emit(Event::LauncherRestarting),
        Err(e) => {
            shared.emit(Event::JobFinished { app: LAUNCHER_ID.to_string(), result: Err(e) });
        }
    }
}

/// For the launcher's own update, before it replaces itself: waits (saying so through `waiting`)
/// until every other job has ended, then sets `restarting`, which keeps new jobs from starting.
/// The restart that follows would otherwise cut their installs short. The user can cancel the
/// wait (`stop`); after `limit` it gives up and names the apps still busy, since one may be
/// stuck behind a password prompt nobody has answered.
fn claim_backend_restart(shared: &Shared, stop: &Stop, limit: Duration, waiting: &mut dyn FnMut()) -> Result<(), String> {
    claim_restart(&shared.lifecycle.jobs, &shared.lifecycle.restarting, stop, limit, waiting)
}

fn claim_restart(
    jobs: &Mutex<HashMap<String, Arc<Stop>>>,
    restarting: &AtomicBool,
    stop: &Stop,
    limit: Duration,
    waiting: &mut dyn FnMut(),
) -> Result<(), String> {
    let started = Instant::now();
    let mut told = false;
    loop {
        stop.check()?;
        let busy: Vec<&'static str> = {
            let jobs = jobs.lock().unwrap_or_else(PoisonError::into_inner);
            let busy = jobs
                .keys()
                .filter(|id| *id != LAUNCHER_ID)
                .map(|id| CraftApp::by_id(id.strip_prefix("nightly:").unwrap_or(id)).map_or("another app", |a| a.name))
                .collect();
            if jobs.keys().all(|id| id == LAUNCHER_ID) {
                restarting.store(true, Ordering::SeqCst);
                return Ok(());
            }
            busy
        };
        if started.elapsed() >= limit {
            return Err(restart_blocked(busy));
        }
        if !told {
            told = true;
            waiting();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Why the launcher didn't restart: `busy` apps were still installing, and what to do about it.
fn restart_blocked(mut busy: Vec<&str>) -> String {
    busy.sort_unstable();
    busy.dedup();
    let (names, were, them) = match busy.as_slice() {
        [one] => ((*one).to_string(), "was", "it"),
        _ => (busy.join(", "), "were", "them"),
    };
    format!(
        "ArtCraft Launcher didn't restart to update: {names} {were} still installing. Answer or close any password prompt, \
         let {them} finish or cancel {them}, then press Update and restart again."
    )
}

/// The file an install of `app` would download now: same format as the installed copy, else
/// the user's preference, else the best this system supports.
fn planned_asset(
    app: &CraftApp,
    release: &Release,
    platform: Platform,
    options: &BackendOptions,
    existing: Option<&Installed>,
    record: Option<&crate::manifest::Record>,
) -> Option<(Asset, PackageKind)> {
    planned_asset_on(app, release, platform, options, (existing, record), None)
}

/// [`planned_asset`], on what `system` can install when given (else asking this system now).
fn planned_asset_on(
    app: &CraftApp,
    release: &Release,
    platform: Platform,
    options: &BackendOptions,
    (existing, record): (Option<&Installed>, Option<&crate::manifest::Record>),
    system: Option<&install::SystemKinds>,
) -> Option<(Asset, PackageKind)> {
    let stems: Vec<&str> = app.stems().collect();
    let custom_linux = platform.os == artcraft_launcher_core::Os::Linux
        && !process::in_sandbox()
        && existing.is_none()
        && record.is_none()
        && options.install_locations.folder(app.id).is_some();
    let kinds = if existing.is_none() && record.is_some_and(|r| r.kind == PackageKind::PortableZip) {
        vec![PackageKind::PortableZip]
    } else if custom_linux {
        vec![artcraft_launcher_core::PackageKind::AppImage]
    } else {
        match system {
            Some(system) => install::choose_kinds_on(app, existing, record, &options.kinds, system),
            None => install::choose_kinds(app, existing, record, &options.kinds),
        }
    };
    pick_asset(release, &stems, platform, &kinds).map(|(a, k)| (a.clone(), k))
}

#[cfg(test)]
fn report_installable(app: &CraftApp, shared: &Shared, platform: Option<Platform>) {
    let mut system = None;
    report_installable_with(app, shared, platform, &mut system);
}

/// Tells the UI whether installing `app` would go ahead now ([`Event::Installable`]): the same
/// [`install_plan`] an install makes, for the copy that is installed. Nothing is said until its
/// release is known, or while nothing is installed (the UI only uses it for an installed copy).
fn report_installable_with(app: &CraftApp, shared: &Shared, platform: Option<Platform>, system: &mut Option<install::SystemKinds>) {
    let resolved = (shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly || shared.has_copy(app))
        .then(|| &*system.get_or_insert_with(|| shared.system_kinds()));
    let _reporting = shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
    shared.emit_all(installable_event(app, shared, platform, resolved));
}

/// [`report_installable_with`]'s answer from the shared state as it is, with the current settings:
/// whether [`install_plan`] would let an install go ahead. `system` is what this system can
/// install, asked before `reporting` was taken; when a copy appeared since, the view its detection
/// asked for is used, so nothing is probed here. The caller holds `reporting`.
fn installable_event(app: &CraftApp, shared: &Shared, platform: Option<Platform>, system: Option<&install::SystemKinds>) -> Option<Event> {
    if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
        // UI eligibility uses signed catalog listings and the owned-detection cache. Admission and
        // workers validate the filesystem separately, before any reservation or mutation.
        let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let fresh = platform.is_some_and(|platform| {
            nightly_offer_ready(app, shared, platform, &shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner), crate::now())
        });
        let cached;
        let system = match system {
            Some(system) => system,
            None => {
                cached = shared.last_system_kinds();
                &cached
            }
        };
        let installable = nightly_installable(app, shared, platform, &options, system, options.nightly_enabled && fresh);
        return Some(Event::Installable { app: app.id.into(), installable });
    }
    let existing = shared.installed.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned()?;
    let release = shared.latest.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned()?;
    let record = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.get(app.id).cloned();
    let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let installable = match repository_update(app, Some(&existing), &options) {
        // Updated with `flatpak update`: nothing is downloaded, so nothing to ask the system.
        Some(update) => update.is_ok(),
        None => {
            // A copy appeared after the caller looked: what was asked moments ago, not a probe here.
            let cached;
            let system = match system {
                Some(system) => system,
                None => {
                    cached = shared.last_system_kinds();
                    &cached
                }
            };
            install_plan(app, Some(release), platform, &options, (Some(&existing), record.as_ref()), Asking::Answer(system)).is_ok()
        }
    };
    Some(Event::Installable { app: app.id.to_string(), installable })
}

#[cfg(test)]
fn listed_nightly_asset<'a>(app: &CraftApp, release: &'a Release, platform: Platform) -> Result<&'a Asset, String> {
    let adapter = crate::nightly_profile::admit_new(app, platform)?;
    release
        .assets
        .iter()
        .find(|asset| asset.size > 0 && asset.sha256.is_some() && adapter.bind_release_for_kind(adapter.kind(), release, asset).is_ok())
        .ok_or_else(|| "The catalog has no matching separate-profile package for this platform. Refresh before installing.".into())
}

fn listed_nightly_package<'a>(
    app: &CraftApp,
    release: &'a Release,
    platform: Platform,
    options: &BackendOptions,
    existing: Option<&Installed>,
    record: Option<&crate::manifest::Record>,
    system: &install::SystemKinds,
) -> Result<(&'a Asset, PackageKind), String> {
    let adapter = crate::nightly_profile::admit_new(app, platform)?;
    let kinds = [
        PackageKind::Flatpak,
        PackageKind::Deb,
        PackageKind::Rpm,
        PackageKind::ArchPkg,
        PackageKind::AppImage,
        PackageKind::TarGz,
        PackageKind::PortableZip,
    ];
    let available: Vec<_> = kinds
        .into_iter()
        .filter(|kind| {
            release
                .assets
                .iter()
                .any(|asset| asset.size > 0 && asset.sha256.is_some() && adapter.bind_release_for_kind(*kind, release, asset).is_ok())
        })
        .collect();
    let selected = crate::nightly::select_kind(&available, platform.os, &options.kinds, existing, record, system)
        .ok_or("The catalog has no compatible separate-profile package for this system. Refresh before installing.")?;
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.size > 0 && asset.sha256.is_some() && adapter.bind_release_for_kind(selected, release, asset).is_ok())
        .ok_or("The selected catalog package is unavailable. Refresh before installing.")?;
    Ok((asset, selected))
}

fn nightly_status_with_state(
    app: &CraftApp,
    shared: &Shared,
    platform: Platform,
    state: &crate::nightly_lookup::State,
    enabled: bool,
    now: i64,
) -> artcraft_launcher_core::protocol::NightlyStatus {
    let key = crate::nightly_lookup::key(app, platform);
    let record = state.record(&key);
    let listing = shared.nightly_listings.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).map(|listing| {
        (record.tag.as_deref() == Some(listing.release.tag.as_str()) && listing.fresh(now), listing.reconciled_at, listing.valid_until())
    });
    // A recovered listing contradicts an older absence until its persisted result is reconciled.
    let source_fresh = listing.map_or(record.no_compatible_build(), |(fresh, ..)| fresh);
    let mut status = record.status(enabled && state.fresh(&key, now) && source_fresh);
    if let Some((_, from, until)) = listing {
        // Both signed bounds, apart from the check time: a clock before the reconciliation is
        // not current either, as Native admission agrees.
        status.valid_from = Some(from);
        status.valid_until = Some(status.valid_until.map_or(until, |record_until| record_until.min(until)));
    }
    status
}

fn nightly_offer_ready(app: &CraftApp, shared: &Shared, platform: Platform, state: &crate::nightly_lookup::State, now: i64) -> bool {
    let key = crate::nightly_lookup::key(app, platform);
    let record = state.record(&key);
    // A descriptor wait is a time hold, not ineligibility: it is published as the status's
    // `verification_retry_at`, which the UI applies by its own clock, and admission still refuses
    // it. Folding it in here would leave Install hidden after the wait with no event to restore it.
    state.fresh_build(&key, now)
        && shared
            .nightly_listings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(app.id)
            .is_some_and(|listing| listing.fresh(now) && record.tag.as_deref() == Some(listing.release.tag.as_str()))
}

fn nightly_installable(
    app: &CraftApp,
    shared: &Shared,
    platform: Option<Platform>,
    options: &BackendOptions,
    system: &install::SystemKinds,
    enabled: bool,
) -> bool {
    let Some(platform) = platform else { return false };
    let listing = shared.nightly_listings.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned();
    let record = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.get(app.id).cloned();
    let existing = shared.installed.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned();
    enabled
        && listing.as_ref().is_some_and(|listing| {
            listing.fresh(crate::now())
                && listed_nightly_package(app, &listing.release, platform, options, existing.as_ref(), record.as_ref(), system).is_ok()
                && listing.release.version.as_ref().is_some_and(|target| {
                    record.is_none()
                        || existing
                            .as_ref()
                            .and_then(|installed| installed.version.as_ref())
                            .is_some_and(|current| version::is_update(target, current))
                })
        })
}

/// Records `app`'s latest release and tells the UI, with whether an install would go ahead with
/// it, in one batch: the UI never sees the release without its answer.
fn publish_latest(app: &CraftApp, latest: LatestRelease, from: Origin, shared: &Shared, platform: Option<Platform>) {
    let system = (shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable && shared.has_copy(app)).then(|| shared.system_kinds());
    let _reporting = shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
    if let LatestRelease::Found(r) = &latest {
        shared.store_latest(app.id, r);
    } else if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
        shared.nightly_verified.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id);
        shared.latest.lock().unwrap_or_else(PoisonError::into_inner).remove(app.id);
    }
    let installable = installable_event(app, shared, platform, system.as_ref());
    shared.emit_all(installable.into_iter().chain([Event::Latest { app: app.id.to_string(), latest, from }]));
}

/// Records what is installed of `app` (`found`) and tells the UI, with whether an install would
/// go ahead to replace it, in one batch.
fn publish_detected(app: &CraftApp, found: Option<Installed>, shared: &Shared, platform: Option<Platform>) {
    publish_unless(app, found, shared, platform, || false);
}

/// [`publish_detected`], unless `stale` says the answer is out of date. `stale` is asked holding
/// `reporting`, the lock every report of an app takes, so the question and the report are one
/// step: a job that changes the app after the question reports after this.
fn publish_unless(app: &CraftApp, found: Option<Installed>, shared: &Shared, platform: Option<Platform>, stale: impl FnOnce() -> bool) {
    let system = (shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable && found.is_some()).then(|| shared.system_kinds());
    let _reporting = shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
    if stale() {
        return;
    }
    shared.store_detected(app.id, found.as_ref());
    let installable = installable_event(app, shared, platform, system.as_ref());
    shared.emit_all(installable.into_iter().chain([Event::Detected { app: app.id.to_string(), installed: found }]));
}

/// Tells the UI whether `app` has a paused download waiting, or a finished one to install, and
/// whether an install would go ahead at all (the package choices may have changed). Worked out
/// with the settings and state as they are now, one report at a time (`planning`), so a worker
/// that started before a settings change never has the last word.
fn report_partial(app: &CraftApp, shared: &Shared, paths: &Paths, platform: Option<Platform>) {
    let mut system = None;
    report_partial_with(app, shared, paths, platform, &mut system);
}

/// [`report_partial`], reusing `system` across apps in one pass so [`Shared::system_kinds`] is
/// asked at most once for the pass.
fn report_partial_with(app: &CraftApp, shared: &Shared, paths: &Paths, platform: Option<Platform>, system: &mut Option<install::SystemKinds>) {
    let _one_at_a_time = shared.planning.lock().unwrap_or_else(PoisonError::into_inner);
    // A release or detection can change during planning; retry any rejected report.
    loop {
        // Capture the revision before the options: Configure invalidates it while changing options.
        let revision = shared.download_revision(app.id);
        let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner).clone();
        report_installable_with(app, shared, platform, system);
        let planned = planned_download_with(app, shared, paths, platform, &options, system);
        let download = planned.as_ref().and_then(|(dest, _, size)| Some(PausedDownload { done: http::partial_bytes(dest, *size)?, total: *size }));
        let ready = planned.as_ref().is_some_and(|(dest, _, size)| http::finished(dest, *size));
        if shared.report_download(
            app.id,
            revision,
            planned.as_ref().map(|(_, kind, size)| (*kind, *size)),
            planned.as_ref().map(|(path, _, size)| (path.clone(), *size)),
            download,
            ready,
        ) {
            return;
        }
    }
}

/// The error a job for `app` ends with. A pause caused by the connection stays one only when
/// [`report_partial`] had a partial file to report: without one the card has no button to resume
/// with, so the text must not name it (#576).
fn pause_or_failure(error: String, app: &CraftApp, shared: &Shared, paths: &Paths, platform: Option<Platform>) -> String {
    if error != PAUSED_BY_CONNECTION {
        return error;
    }
    let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let resumable =
        planned_download(app, shared, paths, platform, &options).is_some_and(|(dest, _, size)| http::partial_bytes(&dest, size).is_some());
    if resumable { error } else { NOTHING_DOWNLOADED.into() }
}

/// Where the planned download of `app` is kept, its package format and published size.
fn planned_download(
    app: &CraftApp,
    shared: &Shared,
    paths: &Paths,
    platform: Option<Platform>,
    options: &BackendOptions,
) -> Option<(std::path::PathBuf, PackageKind, u64)> {
    let mut system = None;
    planned_download_with(app, shared, paths, platform, options, &mut system)
}

fn planned_download_with(
    app: &CraftApp,
    shared: &Shared,
    paths: &Paths,
    platform: Option<Platform>,
    options: &BackendOptions,
    system: &mut Option<install::SystemKinds>,
) -> Option<(std::path::PathBuf, PackageKind, u64)> {
    if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
        let platform = platform?;
        let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner);
        let state = shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
        let selected = nightly_selection_impl(app, shared, platform, &options, &state, false).ok()?;
        crate::nightly_profile::validate_download(paths, &selected.asset).ok()?;
        return Some((install::download_path(paths, &selected.asset), selected.kind, selected.asset.size));
    }
    let release = shared.latest.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned()?;
    let existing = shared.installed.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned();
    let record = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.get(app.id).cloned();
    let switching = shared.paused_switches.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).copied();
    let (asset, kind) = match switching {
        // The paused switch's own package, not an update in the installed format.
        Some(to) => {
            let stems: Vec<&str> = app.stems().collect();
            pick_asset(&release, &stems, platform?, &[to]).map(|(asset, kind)| (asset.clone(), kind))?
        }
        None => {
            let platform = platform?;
            let system = system.get_or_insert_with(|| shared.system_kinds());
            planned_asset_on(app, &release, platform, options, (existing.as_ref(), record.as_ref()), Some(system))?
        }
    };
    artcraft_launcher_core::release::valid_file_name(&asset.name).then(|| (install::download_path(paths, &asset), kind, asset.size))
}

/// What one check asks: which feed to poll (a local mirror trumps everything), and how much to
/// lean on GitHub.
fn check_plan(
    http: &Http,
    mirror: Option<&String>,
    pre: bool,
    paths: &Paths,
    shared: &Arc<Shared>,
    prefetched: Option<&crate::hosted_catalog::VerifiedCatalogPayload>,
) -> (Option<Feed>, Fallback) {
    // Backend harnesses use a stub release source; do not let current production releases
    // supersede the fixture. The signed catalog paths have their own deterministic tests.
    #[cfg(test)]
    if matches!(&shared.host, HostDetection::Stub(_)) {
        return (None, Fallback { trust_feed: false, github_every: EARLY_GITHUB_EVERY });
    }
    if let Some(base) = mirror {
        // A local mirror answers for everything: GitHub is never asked.
        (local_feed(http, base), Fallback { trust_feed: true, github_every: GITHUB_FALLBACK_EVERY })
    } else {
        remote_plan(pre, feed_and_fallback(http, paths, shared, prefetched))
    }
}

/// The signed catalog describes all channels; legacy JSON only settles stable answers.
/// Keep GitHub prerelease discovery for legacy feeds at the normal fallback pace (#713).
fn remote_plan(pre: bool, (feed, fallback): (Option<Feed>, Fallback)) -> (Option<Feed>, Fallback) {
    if pre && !feed.as_ref().is_some_and(|f| f.channel_aware) { (feed, Fallback { trust_feed: false, ..fallback }) } else { (feed, fallback) }
}

/// Answers the apps from a shared queue over a few workers, and returns which sources answered.
#[allow(clippy::too_many_arguments)]
fn sweep(
    queue: &Mutex<Vec<&'static CraftApp>>,
    mirror: &Option<String>,
    feed: Option<&Feed>,
    fallback: Fallback,
    source: &Arc<dyn ReleaseSource>,
    shared: &Arc<Shared>,
    paths: &Paths,
    (platform, options): (Option<Platform>, &BackendOptions),
    force: bool,
    now: i64,
    http: Option<&Http>,
) -> Vec<Source> {
    let sources = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                loop {
                    let Some(app) = queue.lock().unwrap_or_else(PoisonError::into_inner).pop() else {
                        break;
                    };
                    let track = if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
                        &VersionTrack::Nightly
                    } else if app.id == LAUNCHER_ID {
                        &options.launcher_version
                    } else {
                        options.versions.get(app.id).unwrap_or(&VersionTrack::Stable)
                    };
                    let (latest, from, used) = match mirror {
                        Some(_) => mirror_chosen(app, feed, now, track),
                        None if *track != VersionTrack::Stable => track_answer(app, track, feed, source.as_ref(), shared, force, now),
                        None => latest_for(app, feed, fallback, source.as_ref(), shared, options.prereleases, force, now),
                    };
                    let latest = if shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
                        latest.map(|answer| match (answer, http, platform) {
                            (LatestRelease::Found(release), Some(http), Some(platform)) => match crate::nightly::verify(app, release, http, platform)
                            {
                                Ok(verified) => {
                                    let release = verified.release().clone();
                                    shared.nightly_verified.lock().unwrap_or_else(PoisonError::into_inner).insert(app.id.into(), verified);
                                    LatestRelease::Found(release)
                                }
                                Err(reason) => LatestRelease::Failed(reason),
                            },
                            (LatestRelease::Found(_), _, _) => LatestRelease::Failed("Secure nightly descriptor verification is unavailable.".into()),
                            (other, _, _) => other,
                        })
                    } else {
                        latest
                    };
                    if let Some(used) = used {
                        sources.lock().unwrap_or_else(PoisonError::into_inner).push(used);
                    }
                    check_app(app, latest, from, &feed_repo(feed, app), shared, paths, platform);
                }
            });
        }
    });
    sources.into_inner().unwrap_or_else(PoisonError::into_inner)
}

/// Publishes one app's answer to the shared state, or handles the launcher's own update check
/// first (it doesn't appear in the grid, so it has no card of its own to publish to). `repo` is the
/// repo this check asked about for `app` (the feed's rename, if any).
fn check_app(
    app: &'static CraftApp,
    latest: Option<LatestRelease>,
    from: Origin,
    repo: &str,
    shared: &Arc<Shared>,
    paths: &Paths,
    platform: Option<Platform>,
) {
    if app.id == LAUNCHER_ID && shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable {
        launcher_update(paths, latest, repo, shared);
        return;
    }
    let Some(latest) = latest else { return };
    if !matches!(latest, LatestRelease::Failed(_)) {
        shared.answered.lock().unwrap_or_else(PoisonError::into_inner).insert(app.id.to_string());
    }
    publish_latest(app, latest, from, shared, platform);
}

/// Offers the launcher's own update when its answer is a newer release than the running one,
/// keeping `repo`, the repo it was read from, for the download's link check.
fn launcher_update(paths: &Paths, latest: Option<LatestRelease>, repo: &str, shared: &Arc<Shared>) {
    let Some(LatestRelease::Found(r)) = latest else {
        return;
    };
    let (Some(newest), Some(current)) = (r.version.as_ref(), crate::self_update::current_version()) else {
        return;
    };
    if version::is_newer(newest, &current) && !crate::self_update::just_updated_to(paths, &r) {
        shared.self_install.get_or_init(crate::self_update::current);
        // An inconclusive Rosetta probe leaves eligibility open for the next update check.
        if !cfg!(all(target_os = "macos", target_arch = "x86_64")) || craft_update::Platform::current().is_some() {
            shared.self_updating.get_or_init(crate::self_update::is_self_updating);
        }
        *shared.launcher_release.lock().unwrap_or_else(PoisonError::into_inner) = Some((r.clone(), repo.to_string()));
        shared.emit(Event::LauncherUpdate(r));
    }
}

/// The weakest source that answered this check; it sets the wording of the "checked with" line.
fn source_used_of(sources: &[Source]) -> Source {
    if sources.contains(&Source::Cache) {
        Source::Cache
    } else if sources.contains(&Source::GitHubPages) {
        Source::GitHubPages
    } else if sources.contains(&Source::GitHubApi) {
        Source::GitHubApi
    } else {
        Source::Feed
    }
}

/// How much the feed is trusted in one check, and how freely GitHub may be asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fallback {
    /// Use the feed's answers (fresh entries only). Off when the feed has seriously failed.
    trust_feed: bool,
    /// Ask GitHub about an app at most this often (seconds), unless forced.
    github_every: i64,
}

/// Asks the feed (retrying, except on the very first poll) and decides how much to lean on
/// GitHub this time:
///
/// - The very first poll (nothing has ever loaded, nothing saved): one try, then GitHub at once,
///   so the window fills.
/// - Until every app has loaded once: if the feed doesn't answer after its retries, GitHub is
///   asked fairly freely (every 5 minutes per app).
/// - After that: the feed's last answer stands in while it fails, and GitHub is asked only for
///   apps the feed doesn't list or hasn't refreshed in a day, or once the feed has seriously
///   failed (several checks in a row and an hour without an answer); then hourly per app.
fn feed_and_fallback(
    http: &Http,
    paths: &Paths,
    shared: &Shared,
    prefetched: Option<&crate::hosted_catalog::VerifiedCatalogPayload>,
) -> (Option<Feed>, Fallback) {
    let url = feed_url();
    feed_and_fallback_with(http, paths, &url, shared, prefetched, |url, max, etag| http.get_catalog_feed_bytes_conditional(url, max, etag))
}

fn feed_and_fallback_with(
    http: &Http,
    paths: &Paths,
    url: &str,
    shared: &Shared,
    prefetched: Option<&crate::hosted_catalog::VerifiedCatalogPayload>,
    get: impl Fn(&str, usize, Option<&str>) -> Result<http::CatalogFetch, FeedError>,
) -> (Option<Feed>, Fallback) {
    let loaded = shared.loaded.load(Ordering::SeqCst);
    let (saved, first_time, fetched) = if let Some(payload) = prefetched.filter(|_| url == artcraft_launcher_core::hosted_catalog::CATALOG_URL) {
        let now = crate::now();
        match Feed::parse_catalog_toml(payload.catalog()) {
            Ok(feed) => {
                let cache_entry = SignedFeedCache {
                    catalog: payload.catalog().to_owned(),
                    signature: payload.signature().to_owned(),
                    etag: http::valid_etag(payload.etag()),
                };
                if let Some(digest) = write_feed_cache_if_changed(paths, &cache_entry) {
                    *shared.cached_feed.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some((digest, CachedFeed { feed: feed.clone(), etag: cache_entry.etag, signed: true }));
                }
                {
                    let mut throttle = shared.feed_throttle.lock().unwrap_or_else(PoisonError::into_inner);
                    throttle.sending(now);
                    throttle.finished(Outcome::Answered, now, 0.0);
                }
                (None, false, FeedFetch::Answered(feed))
            }
            Err(why) => {
                log::info!("signed release catalog unavailable: {why}");
                {
                    let mut throttle = shared.feed_throttle.lock().unwrap_or_else(PoisonError::into_inner);
                    throttle.sending(now);
                    throttle.finished(Outcome::Failed { retry_after: None }, now, feed_throttle::jitter());
                }
                let saved = load_cached_feed(paths, Some(shared));
                let first_time = !loaded && saved.is_none();
                (saved, first_time, FeedFetch::Failed)
            }
        }
    } else {
        let saved = load_cached_feed(paths, Some(shared));
        let first_time = !loaded && saved.is_none();
        let attempts = if first_time { 1 } else { FEED_ATTEMPTS };
        let ctx = FeedFetchContext { paths, throttle: &shared.feed_throttle, cached: saved.as_ref(), memo: Some(&shared.cached_feed) };
        let fetched = fetch_feed_with_catalog(http, ctx, url, attempts, get);
        (saved, first_time, fetched)
    };
    let now = crate::now();
    let (fresh, answered, failures) = {
        let mut failures = shared.feed_failures.lock().unwrap_or_else(PoisonError::into_inner);
        match fetched {
            FeedFetch::Answered(feed) => {
                *failures = 0;
                *shared.feed_ok_at.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
                (Some(feed), true, 0)
            }
            FeedFetch::Failed => {
                *failures = failures.saturating_add(1);
                (None, false, *failures)
            }
            // Not asked this time: things stand as the last request left them.
            FeedFetch::Held => (None, *failures == 0 && saved.is_some(), *failures),
        }
    };
    let ok_at = *shared.feed_ok_at.lock().unwrap_or_else(PoisonError::into_inner);
    let fallback = decide_fallback(answered, loaded, first_time, failures, ok_at, now);
    (fresh.or_else(|| saved.map(|c| c.feed)), fallback)
}

/// The policy in [`feed_and_fallback`], on its own so it can be tested.
fn decide_fallback(answered: bool, loaded: bool, first_time: bool, failures: u32, ok_at: Option<i64>, now: i64) -> Fallback {
    let github_every = if loaded { GITHUB_FALLBACK_EVERY } else { EARLY_GITHUB_EVERY };
    let seriously_failed =
        !answered && (first_time || !loaded || (failures >= SERIOUS_FEED_FAILURES && ok_at.is_none_or(|t| now - t >= SERIOUS_FEED_OUTAGE)));
    Fallback { trust_feed: !seriously_failed, github_every }
}

/// The latest release of `app`, which service it came from, and the GitHub route used (for the
/// rate-limit notice): the feed when it's trusted and vouches for the app, else GitHub if it's
/// due, else GitHub's last answer. No release when there's nothing new to say.
#[allow(clippy::too_many_arguments)]
fn latest_for(
    app: &CraftApp,
    feed: Option<&Feed>,
    fallback: Fallback,
    source: &dyn ReleaseSource,
    shared: &Shared,
    pre: bool,
    force: bool,
    now: i64,
) -> (Option<LatestRelease>, Origin, Option<Source>) {
    let repo = feed_repo(feed, app);
    if fallback.trust_feed {
        match feed.map(|f| if pre { f.answer_prerelease(app, now) } else { f.answer(app, now) }) {
            // The feed can lag GitHub by some minutes after a release. A check the user pressed
            // looks past it when GitHub's quota-free redirect names something newer (#91); one
            // reusing the last forced check's answers then takes GitHub's saved answer.
            Some(FeedAnswer::Fresh(found))
                if !((force || shared.reusing_forced.load(Ordering::SeqCst)) && feed_is_behind(source, &repo, found.as_ref())) =>
            {
                return (Some(found.map_or(LatestRelease::None, LatestRelease::Found)), Origin::ArtCraftApi, Some(Source::Feed));
            }
            Some(FeedAnswer::Fresh(_) | FeedAnswer::AskGitHub) | None => {}
        }
    }
    let due = {
        let mut asked = shared.github_asked.lock().unwrap_or_else(PoisonError::into_inner);
        let key = asked_key(app, pre);
        let due = force || asked.get(&key).is_none_or(|t| now - t >= fallback.github_every);
        if due {
            asked.insert(key, now);
        }
        due
    };
    if due {
        let query = ReleaseQuery::for_app(app, repo).with_priority(github_priority(app, &VersionTrack::Stable, shared, force));
        let answer = source.latest(&query, pre);
        // GitHub couldn't answer (its limit, the launcher's budget, the network), or fell back
        // to a saved release older than the feed's: the feed's stable release stands.
        let live = answer.source == Source::GitHubApi && !matches!(answer.latest, LatestRelease::Failed(_));
        if !live && let Some(stable) = feed_if_newer(feed, app, pre, now, Some(&answer.latest)) {
            return (Some(LatestRelease::Found(stable)), Origin::ArtCraftApi, Some(Source::Feed));
        }
        (Some(answer.latest), Origin::GitHub, Some(answer.source))
    } else {
        let cached = source.cached(&ReleaseQuery::for_app(app, repo), pre);
        // A stable release the feed already lists outranks an older one (or a beta or RC) GitHub
        // named last time, without waiting for GitHub's next turn; so does it when nothing is
        // saved from GitHub for this track yet (pre-releases just turned on). A check reusing a
        // forced one's answers keeps whichever of the two is newer.
        match feed_if_newer(feed, app, pre, now, cached.as_ref()) {
            Some(stable) => (Some(LatestRelease::Found(stable)), Origin::ArtCraftApi, Some(Source::Feed)),
            None => (cached, Origin::GitHub, None),
        }
    }
}

/// The feed's fresh selected-channel release for `app`, when it is newer than `github`'s answer, or that
/// answer is missing, empty or failed.
fn feed_if_newer(feed: Option<&Feed>, app: &CraftApp, pre: bool, now: i64, github: Option<&LatestRelease>) -> Option<Release> {
    let Some(FeedAnswer::Fresh(Some(stable))) = feed.map(|f| if pre && f.channel_aware { f.answer_prerelease(app, now) } else { f.answer(app, now) })
    else {
        return None;
    };
    let newer = match github {
        Some(LatestRelease::Found(saved)) => {
            stable.version.as_ref().zip(saved.version.as_ref()).is_some_and(|(stable, saved)| version::is_newer(stable, saved))
        }
        _ => true,
    };
    newer.then_some(stable)
}

impl Shared {
    /// Whether a check asked for with `force` at `now` really skips the per-app throttles. A
    /// forced check pressed again within [`FORCED_REUSE`] of the last forced one still finishes,
    /// but reuses what that one asked GitHub. Only a forced check opens the window: one right after
    /// an automatic check (at launch, say) or a settings change still asks.
    fn forced_now(&self, force: bool, now: i64) -> bool {
        if !force {
            return false;
        }
        let mut last = self.last_forced.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_some_and(|t| (0..FORCED_REUSE).contains(&(now - t))) {
            return false;
        }
        *last = Some(now);
        true
    }
}

/// The release a pinned or nightly `track` follows. A pinned version is saved once (see
/// [`ReleaseSource::chosen`]); the nightly is asked about at most every [`NIGHTLY_TRACK_EVERY`],
/// with the saved version list standing in between (#713).
fn track_answer(
    app: &CraftApp,
    track: &VersionTrack,
    feed: Option<&Feed>,
    source: &dyn ReleaseSource,
    shared: &Shared,
    force: bool,
    now: i64,
) -> (Option<LatestRelease>, Origin, Option<Source>) {
    let query = release_query(feed, app).with_priority(github_priority(app, track, shared, force));
    if *track == VersionTrack::Nightly {
        if !force && let Some(FeedAnswer::Fresh(Some(nightly))) = feed.map(|f| f.answer_nightly(app, now)) {
            return (Some(LatestRelease::Found(nightly)), Origin::ArtCraftApi, Some(Source::Feed));
        }
        // Its own record, apart from the stable track's: asking about one doesn't stand in for
        // the other when the app switches tracks.
        let key = format!("{}@nightly", app.id);
        let mut asked = shared.github_asked.lock().unwrap_or_else(PoisonError::into_inner);
        let due = force || asked.get(&key).is_none_or(|t| now - t >= NIGHTLY_TRACK_EVERY);
        if !due && let Some(saved) = source.saved_choice(&query, track) {
            return (Some(saved), Origin::GitHub, None);
        }
        asked.insert(key, now);
        drop(asked);
        if due {
            // A due or pressed check asks GitHub now, past the saved version list however recent.
            let answer = source.chosen_within(&query, track, 0);
            return (Some(answer.latest), Origin::GitHub, Some(answer.source));
        }
    }
    let answer = source.chosen(&query, track);
    (Some(answer.latest), Origin::GitHub, Some(answer.source))
}

/// Who a GitHub request about `app` is for, when the GitHub budget runs short.
fn github_priority(app: &CraftApp, track: &VersionTrack, shared: &Shared, force: bool) -> Priority {
    // A reused forced check still asks as the user: it can hit GitHub when the feed is behind,
    // and must not be held back as a background request.
    if force || shared.reusing_forced.load(Ordering::SeqCst) {
        Priority::User
    } else if *track == VersionTrack::Nightly {
        Priority::NightlyTrack
    } else if shared.installed.lock().unwrap_or_else(PoisonError::into_inner).contains_key(app.id) {
        Priority::Installed
    } else {
        Priority::NotInstalled
    }
}

/// The key in [`Shared::github_asked`] for `app` with pre-releases on or off: the two settings
/// get different answers from GitHub, so asking under one doesn't stand in for the other.
fn asked_key(app: &CraftApp, pre: bool) -> String {
    if pre { format!("{}+pre", app.id) } else { app.id.to_string() }
}

/// Whether GitHub names a newer stable release of `repo` than the feed's `latest` (`None`: the
/// feed says there is none). `false` whenever the redirect can't be read: the feed then stands.
fn feed_is_behind(source: &dyn ReleaseSource, repo: &str, latest: Option<&Release>) -> bool {
    let Some(newest) = source.newest_tag(repo).and_then(|tag| version::parse(&tag)) else {
        return false;
    };
    match latest.and_then(|r| r.version.as_ref()) {
        Some(feed) => version::is_newer(&newest, feed),
        None => true,
    }
}

/// Until when the footer says GitHub's limit holds details back: only while it does, that is
/// when this check had to settle for the release pages or saved answers. When the feed (or the
/// API itself) answered everything, nothing is missing, however recently GitHub said no.
fn limit_notice(source_used: Source, limited_until: Option<i64>) -> Option<i64> {
    limited_until.filter(|_| matches!(source_used, Source::GitHubPages | Source::Cache))
}

/// The repo to ask GitHub about, following the feed's repo renames.
fn feed_repo(feed: Option<&Feed>, app: &CraftApp) -> String {
    feed.map_or_else(|| app.repo.to_string(), |f| f.repo_for(app))
}

/// What to ask GitHub about `app`: the feed may rename its repo, but the separate-channel policy
/// always follows the app itself.
fn release_query(feed: Option<&Feed>, app: &CraftApp) -> ReleaseQuery {
    ReleaseQuery::for_app(app, feed_repo(feed, app))
}

/// What came of asking the feed during one check.
enum FeedFetch {
    Answered(Feed),
    /// Asked, without a good answer.
    Failed,
    /// Not asked: the [`FeedThrottle`] said to hold off.
    Held,
}

#[derive(Clone)]
struct CachedFeed {
    feed: Feed,
    etag: Option<String>,
    signed: bool,
}

type FeedCacheMemo = Mutex<Option<([u8; 32], CachedFeed)>>;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct SignedFeedCache {
    catalog: String,
    signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
}

enum SignedFeedOutcome {
    Updated(Feed, SignedFeedCache),
    NotModified(Feed),
}

struct FeedFetchContext<'a> {
    paths: &'a Paths,
    throttle: &'a Mutex<FeedThrottle>,
    cached: Option<&'a CachedFeed>,
    memo: Option<&'a FeedCacheMemo>,
}

fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).into()
}

fn read_feed_cache_bytes(paths: &Paths) -> Option<Vec<u8>> {
    crate::hosted_catalog::read_capped(&paths.feed_cache(), crate::hosted_catalog::MAX_SIGNED_CATALOG_CACHE_BYTES)
}

fn write_feed_cache_if_changed(paths: &Paths, saved: &SignedFeedCache) -> Option<[u8; 32]> {
    let bytes = match serde_json::to_vec(saved) {
        Ok(bytes) => bytes,
        Err(e) => {
            log::warn!("couldn't serialize the release catalog: {e}");
            return None;
        }
    };
    let digest = sha256_bytes(&bytes);
    let unchanged = read_feed_cache_bytes(paths).is_some_and(|existing| existing == bytes);
    if !unchanged && let Err(e) = crate::paths::write_atomic(&paths.feed_cache(), &bytes) {
        log::warn!("couldn't save the release catalog: {e}");
        return None;
    }
    Some(digest)
}

/// Fetch and verify a signed feed using the caller's conditional catalog transport.
fn signed_feed_conditional(
    url: &str,
    cached: Option<&CachedFeed>,
    get: impl Fn(&str, usize, Option<&str>) -> Result<http::CatalogFetch, FeedError>,
) -> Result<SignedFeedOutcome, FeedError> {
    // Only the canonical catalog has a stable URL. A staging override can
    // change between runs while sharing the same on-disk cache.
    let canonical = url == artcraft_launcher_core::hosted_catalog::CATALOG_URL;
    let etag = cached.filter(|_| canonical).and_then(|c| c.etag.as_deref());
    match get(url, artcraft_launcher_core::hosted_catalog::MAX_CATALOG_BYTES, etag)? {
        http::CatalogFetch::NotModified => match cached.filter(|_| etag.is_some()) {
            Some(cached) => Ok(SignedFeedOutcome::NotModified(cached.feed.clone())),
            None => Err(FeedError::failed("server returned HTTP 304 without a cached catalog")),
        },
        http::CatalogFetch::NotFound => Err(FeedError::failed("hosted catalog is not published")),
        http::CatalogFetch::Body { bytes: catalog, etag } => {
            let sig_url = format!("{url}.sig");
            let signature = match get(&sig_url, artcraft_launcher_core::hosted_catalog::MAX_SIGNATURE_BYTES, None)? {
                http::CatalogFetch::Body { bytes, .. } => bytes,
                http::CatalogFetch::NotFound => return Err(FeedError::failed("catalog signature is not published")),
                http::CatalogFetch::NotModified => return Err(FeedError::failed("unexpected HTTP 304 for catalog signature")),
            };
            let feed = Feed::parse_signed_catalog(&catalog, &signature).map_err(FeedError::failed)?;
            let saved = SignedFeedCache {
                catalog: String::from_utf8(catalog).map_err(|_| FeedError::failed("catalog is not UTF-8"))?,
                signature: String::from_utf8(signature).map_err(|_| FeedError::failed("signature is not UTF-8"))?,
                etag: if canonical { http::valid_etag(etag.as_deref()) } else { None },
            };
            Ok(SignedFeedOutcome::Updated(feed, saved))
        }
    }
}

#[cfg(test)]
fn signed_feed(url: &str, get: impl Fn(&str, usize) -> Result<Option<Vec<u8>>, FeedError>) -> Result<(Feed, SignedFeedCache), FeedError> {
    match signed_feed_conditional(url, None, |u, max, _| match get(u, max)? {
        Some(bytes) => Ok(http::CatalogFetch::Body { bytes, etag: None }),
        None => Ok(http::CatalogFetch::NotFound),
    })? {
        SignedFeedOutcome::Updated(feed, saved) => Ok((feed, saved)),
        SignedFeedOutcome::NotModified(_) => Err(FeedError::failed("unexpected HTTP 304 without a cached catalog")),
    }
}

/// Asks ArtCraft's signed catalog (or a local-mirror JSON feed) up to `attempts` times, as often
/// as `throttle` allows (waiting at most [`MAX_THROTTLE_WAIT`] for it), saving a good answer.
#[cfg(test)]
fn fetch_feed(http: &Http, paths: &Paths, url: &str, throttle: &Mutex<FeedThrottle>, attempts: usize) -> FeedFetch {
    let ctx = FeedFetchContext { paths, throttle, cached: None, memo: None };
    fetch_feed_with_catalog(http, ctx, url, attempts, |url, max, etag| http.get_catalog_feed_bytes_conditional(url, max, etag))
}

fn fetch_feed_with_catalog(
    http: &Http,
    ctx: FeedFetchContext<'_>,
    url: &str,
    attempts: usize,
    get: impl Fn(&str, usize, Option<&str>) -> Result<http::CatalogFetch, FeedError>,
) -> FeedFetch {
    let mut asked = false;
    let is_signed_catalog = url.ends_with(".toml");
    for attempt in 0..attempts.max(1) {
        let wait = ctx.throttle.lock().unwrap_or_else(PoisonError::into_inner).wait(crate::now());
        if wait > MAX_THROTTLE_WAIT {
            if !asked {
                log::info!("holding off the release catalog for {wait} s");
            }
            break;
        }
        if wait > 0 {
            std::thread::sleep(Duration::from_secs(wait.unsigned_abs()));
        }
        {
            let mut throttle = ctx.throttle.lock().unwrap_or_else(PoisonError::into_inner);
            let now = crate::now();
            if throttle.wait(now) > 0 {
                break;
            }
            throttle.sending(now);
        }
        asked = true;
        let outcome = if is_signed_catalog {
            match signed_feed_conditional(url, ctx.cached, &get) {
                Ok(SignedFeedOutcome::NotModified(feed)) => {
                    ctx.throttle.lock().unwrap_or_else(PoisonError::into_inner).finished(Outcome::Answered, crate::now(), 0.0);
                    return FeedFetch::Answered(feed);
                }
                Ok(SignedFeedOutcome::Updated(feed, saved)) => {
                    if let Some(digest) = write_feed_cache_if_changed(ctx.paths, &saved)
                        && let Some(memo) = ctx.memo
                    {
                        *memo.lock().unwrap_or_else(PoisonError::into_inner) =
                            Some((digest, CachedFeed { feed: feed.clone(), etag: saved.etag, signed: true }));
                    }
                    ctx.throttle.lock().unwrap_or_else(PoisonError::into_inner).finished(Outcome::Answered, crate::now(), 0.0);
                    return FeedFetch::Answered(feed);
                }
                Err(e) if e.throttled => {
                    log::warn!("the signed release catalog asked us to slow down (HTTP 429); holding off");
                    Outcome::Throttled { retry_after: e.retry_after }
                }
                Err(e) => {
                    log::info!("signed release catalog unavailable (try {}): {}", attempt + 1, e.why);
                    Outcome::Failed { retry_after: e.retry_after }
                }
            }
        } else {
            match http.get_feed(url) {
                Ok(body) => match Feed::parse(&body) {
                    Some(feed) => {
                        let bytes = body.as_bytes();
                        if let Err(e) = crate::paths::write_atomic(&ctx.paths.feed_cache(), bytes) {
                            log::warn!("couldn't save the release feed: {e}");
                        } else if let Some(memo) = ctx.memo {
                            *memo.lock().unwrap_or_else(PoisonError::into_inner) =
                                Some((sha256_bytes(bytes), CachedFeed { feed: feed.clone(), etag: None, signed: false }));
                        }
                        ctx.throttle.lock().unwrap_or_else(PoisonError::into_inner).finished(Outcome::Answered, crate::now(), 0.0);
                        return FeedFetch::Answered(feed);
                    }
                    None => {
                        log::warn!("the release feed answered with something unreadable (try {})", attempt + 1);
                        Outcome::Failed { retry_after: None }
                    }
                },
                Err(e) if e.throttled => {
                    log::warn!("the release feed asked us to slow down (HTTP 429); holding off");
                    Outcome::Throttled { retry_after: e.retry_after }
                }
                Err(e) => {
                    log::info!("release feed unavailable (try {}): {}", attempt + 1, e.why);
                    Outcome::Failed { retry_after: e.retry_after }
                }
            }
        };
        ctx.throttle.lock().unwrap_or_else(PoisonError::into_inner).finished(outcome, crate::now(), feed_throttle::jitter());
        if matches!(outcome, Outcome::Throttled { .. }) {
            break;
        }
    }
    if asked { FeedFetch::Failed } else { FeedFetch::Held }
}

/// Nightly uses the pinned signed endpoint only. A failed/bad/stale catalog never proves absence.
/// Cached bytes are reverified; legacy JSON is not a Nightly source. The second value is set when
/// the ArtCraft throttle held the request: nothing was asked; the third is its retry deadline.
fn nightly_catalog(http: &Http, paths: &Paths, shared: &Shared, generation: u64, enabled: &impl Fn() -> bool) -> (Option<Feed>, bool, Option<i64>) {
    // Existing backend fixtures and the opt-in local mirror must stay deterministic.
    if !enabled() || local_mirror().is_some() {
        return (None, false, None);
    }
    #[cfg(test)]
    if !http.has_test_transport() {
        return (shared.nightly_catalog_fixture.lock().unwrap_or_else(PoisonError::into_inner).clone(), false, None);
    }
    nightly_catalog_fetch(http, paths, &shared.feed_throttle, enabled, Some(&shared.cached_feed), |url, max, etag| {
        shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner).catalog_started(generation);
        http.get_catalog_feed_bytes_conditional(url, max, etag)
    })
}

#[cfg(test)]
fn nightly_catalog_with_fetch(
    http: &Http,
    paths: &Paths,
    throttle: &Mutex<FeedThrottle>,
    enabled: &impl Fn() -> bool,
    get: impl Fn(&str, usize) -> Result<Option<Vec<u8>>, FeedError>,
) -> Option<Feed> {
    nightly_catalog_fetch(http, paths, throttle, enabled, None, |url, max, _| match get(url, max)? {
        Some(bytes) => Ok(http::CatalogFetch::Body { bytes, etag: None }),
        None => Ok(http::CatalogFetch::NotFound),
    })
    .0
}

fn nightly_catalog_fetch(
    http: &Http,
    paths: &Paths,
    throttle: &Mutex<FeedThrottle>,
    enabled: &impl Fn() -> bool,
    memo: Option<&FeedCacheMemo>,
    get: impl Fn(&str, usize, Option<&str>) -> Result<http::CatalogFetch, FeedError>,
) -> (Option<Feed>, bool, Option<i64>) {
    if !enabled() || crate::nightly_profile::validate_paths(paths).is_err() || crate::nightly_profile::validate_file(&paths.feed_cache()).is_err() {
        return (None, false, None);
    }
    let cached = load_signed_nightly_feed_cached(paths, memo);
    let ctx = FeedFetchContext { paths, throttle, cached: cached.as_ref(), memo };
    match fetch_feed_with_catalog(http, ctx, artcraft_launcher_core::feed::FEED_URL, 1, |url, max, etag| {
        if !enabled() {
            return Err(FeedError::failed("Developer build discovery was turned off."));
        }
        get(url, max, etag)
    }) {
        FeedFetch::Answered(feed) => (Some(feed), false, None),
        result @ (FeedFetch::Failed | FeedFetch::Held) => {
            let now = crate::now();
            let until = now.saturating_add(throttle.lock().unwrap_or_else(PoisonError::into_inner).wait(now));
            (cached.map(|c| c.feed), matches!(result, FeedFetch::Held), (until > now).then_some(until))
        }
    }
}

fn load_signed_nightly_feed(paths: &Paths) -> Option<Feed> {
    load_signed_nightly_feed_cached(paths, None).map(|c| c.feed)
}

fn load_signed_nightly_feed_cached(paths: &Paths, memo: Option<&FeedCacheMemo>) -> Option<CachedFeed> {
    crate::nightly_profile::validate_paths(paths).ok()?;
    crate::nightly_profile::validate_file(&paths.feed_cache()).ok()?;
    let body = read_feed_cache_bytes(paths)?;
    let digest = sha256_bytes(&body);
    if let Some(memo) = memo
        && let Some((cached_digest, cached)) = memo.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
        && *cached_digest == digest
        && cached.signed
    {
        return Some(cached.clone());
    }
    let saved: SignedFeedCache = serde_json::from_slice(&body).ok()?;
    let feed = Feed::parse_signed_catalog(saved.catalog.as_bytes(), saved.signature.as_bytes()).ok()?;
    let cached = CachedFeed { feed, etag: http::valid_etag(saved.etag.as_deref()), signed: true };
    if let Some(memo) = memo {
        *memo.lock().unwrap_or_else(PoisonError::into_inner) = Some((digest, cached.clone()));
    }
    Some(cached)
}

/// The feed's address. `ARTCRAFT_LAUNCHER_FEED_URL` points at a staging server or a local copy
/// (only `https://`, or plain `http://` on localhost).
fn feed_url() -> String {
    std::env::var("ARTCRAFT_LAUNCHER_FEED_URL")
        .ok()
        .filter(|u| feed_url_override_allowed(u, cfg!(feature = "local-mirror")))
        .unwrap_or_else(|| artcraft_launcher_core::feed::FEED_URL.to_string())
}

fn feed_url_override_allowed(url: &str, local_mirror: bool) -> bool {
    // A loopback feed is a staging affordance, so it needs the same opt-in as the local mirror;
    // release builds must not accept a plaintext feed chosen by the environment.
    local_mirror && (is_loopback(url) || url.starts_with("https://"))
}

use crate::http::is_loopback;

/// `ARTCRAFT_LAUNCHER_DOWNLOAD_BASE`: a mirror on this machine (`cargo xtask local serve`) that
/// serves `release_info.json` and the builds it lists. While it's set, releases come only from
/// there (never GitHub or ArtCraft's API), and its download links are trusted. Loopback only, so
/// nothing but the developer's own builds can be installed this way, and only in builds with the
/// `local-mirror` feature: release builds ignore the variable.
fn local_mirror() -> Option<String> {
    if !cfg!(feature = "local-mirror") {
        return None;
    }
    let base = std::env::var("ARTCRAFT_LAUNCHER_DOWNLOAD_BASE").ok()?;
    let base = base.trim();
    if !is_loopback(base) || base.contains(['?', '#', '\\']) {
        log::warn!(
            "ignoring ARTCRAFT_LAUNCHER_DOWNLOAD_BASE={base}: only http://127.0.0.1:<port>/, http://localhost:<port>/ or http://[::1]:<port>/"
        );
        return None;
    }
    Some(if base.ends_with('/') { base.to_string() } else { format!("{base}/") })
}

/// The local mirror's feed: `ARTCRAFT_LAUNCHER_FEED_URL` if set, else `release_info.json` beside
/// the builds. Asked every check (it's on this machine), and never saved over ArtCraft's.
fn local_feed(http: &Http, base: &str) -> Option<Feed> {
    let url = std::env::var("ARTCRAFT_LAUNCHER_FEED_URL").ok().filter(|u| is_loopback(u)).unwrap_or_else(|| format!("{base}release_info.json"));
    match http.get_feed(&url) {
        Ok(body) => {
            let feed = Feed::parse(&body).map(|f| f.with_mirror(base));
            if feed.is_none() {
                log::warn!("the local mirror's feed at {url} is unreadable");
            }
            feed
        }
        Err(e) => {
            log::warn!("local mirror unavailable: {} (is `cargo xtask local serve` running?)", e.why);
            None
        }
    }
}

/// `app`'s latest release according to the local mirror. An app it doesn't list has no release.
fn mirror_latest(app: &CraftApp, feed: Option<&Feed>, now: i64) -> (Option<LatestRelease>, Origin, Option<Source>) {
    let latest = match feed.map(|f| f.answer(app, now)) {
        Some(FeedAnswer::Fresh(Some(r))) => LatestRelease::Found(r),
        Some(FeedAnswer::Fresh(None) | FeedAnswer::AskGitHub) => LatestRelease::None,
        None => LatestRelease::Failed("the local mirror didn't answer".into()),
    };
    (Some(latest), Origin::ArtCraftApi, Some(Source::Feed))
}

/// A selected track never silently falls back to the mirror's stable release.
fn mirror_chosen(app: &CraftApp, feed: Option<&Feed>, now: i64, track: &VersionTrack) -> (Option<LatestRelease>, Origin, Option<Source>) {
    let (answer, origin, source) = mirror_latest(app, feed, now);
    let chosen = match (track, answer) {
        (VersionTrack::Stable, answer) => answer,
        (VersionTrack::Nightly, Some(LatestRelease::Found(r))) if artcraft_launcher_core::release::is_nightly(&r) => Some(LatestRelease::Found(r)),
        (VersionTrack::Pinned(tag), Some(LatestRelease::Found(r))) if &r.tag == tag => Some(LatestRelease::Found(r)),
        (_, Some(LatestRelease::Failed(why))) => Some(LatestRelease::Failed(why)),
        _ => Some(LatestRelease::None),
    };
    (chosen, origin, source)
}

/// The last saved feed answer, if any. Signed catalog caches are always reverified against the
/// pinned Ed25519 key before parsing.
fn load_feed(paths: &Paths) -> Option<Feed> {
    load_cached_feed(paths, None).map(|c| c.feed)
}

fn load_cached_feed(paths: &Paths, shared: Option<&Shared>) -> Option<CachedFeed> {
    let body = read_feed_cache_bytes(paths)?;
    let digest = sha256_bytes(&body);
    if let Some(shared) = shared
        && let Some((cached_digest, cached)) = shared.cached_feed.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
        && *cached_digest == digest
    {
        return Some(cached.clone());
    }
    let cached = if let Ok(signed) = serde_json::from_slice::<SignedFeedCache>(&body) {
        let feed = Feed::parse_signed_catalog(signed.catalog.as_bytes(), signed.signature.as_bytes()).ok()?;
        CachedFeed { feed, etag: http::valid_etag(signed.etag.as_deref()), signed: true }
    } else {
        let text = std::str::from_utf8(&body).ok()?;
        CachedFeed { feed: Feed::parse(text)?, etag: None, signed: false }
    };
    if let Some(shared) = shared {
        *shared.cached_feed.lock().unwrap_or_else(PoisonError::into_inner) = Some((digest, cached.clone()));
    }
    Some(cached)
}

/// The machine's real architecture: an x64 launcher on Windows on ARM should still pick ARM64
/// builds.
fn native_platform() -> Option<Platform> {
    let mut p = Platform::current()?;
    if p.os == Os::Windows {
        let arch = std::env::var("PROCESSOR_ARCHITEW6432").or_else(|_| std::env::var("PROCESSOR_ARCHITECTURE")).unwrap_or_default();
        if arch.eq_ignore_ascii_case("ARM64") {
            p.arch = Arch::Arm64;
        } else if arch.eq_ignore_ascii_case("AMD64") {
            p.arch = Arch::X64;
        }
    }
    Some(p)
}

/// One download-count pass over the catalog's apps, unless one is running. Stable channel only:
/// the totals belong to each app's own repo, which the stable catalog names (community apps: their
/// pinned repo; renamed repos followed through the feed).
fn count_downloads(shared: &Arc<Shared>, http: &Http, paths: &Paths, feed: Option<&Feed>, platform: Option<Platform>) {
    // Both the automatic pass after refresh and the explicit command end here
    // before consulting cached totals or spending any GitHub requests.
    if !crate::download_counts::ENABLED {
        return;
    }
    // As in `check_plan`: a backend harness on a stub host never asks production GitHub.
    #[cfg(test)]
    if matches!(&shared.host, HostDetection::Stub(_)) {
        return;
    }
    // A local mirror answers for everything and GitHub is never asked (see `check_plan`); that
    // holds for the pass after a check and for the explicit command alike.
    if shared.channel != artcraft_launcher_core::nightly::InstallChannel::Stable || local_mirror().is_some() {
        return;
    }
    let Some(_pass) = crate::download_counts::Pass::start(&shared.counting) else { return };
    let apps: Vec<crate::download_counts::Counted> = artcraft_launcher_core::hosted_catalog::apps()
        .iter()
        .filter(|a| platform.is_none_or(|p| a.runs_on(p.os)))
        .map(|a| crate::download_counts::Counted::of(a, feed_repo(feed, a)))
        .collect();
    crate::download_counts::run(
        &paths.download_counts(),
        &apps,
        crate::now(),
        |url| http.get_api_as(url, None, artcraft_launcher_core::release::Priority::Stats),
        |app, total| shared.emit(Event::DownloadCount { app: app.to_string(), total }),
    );
}

/// Clears an app's "pictures on their way" mark when the thread fetching them ends, panic or not.
struct PicturesBusy {
    shared: Arc<Shared>,
    app: &'static str,
}

impl Drop for PicturesBusy {
    fn drop(&mut self) {
        self.shared.pictures_busy.lock().unwrap_or_else(PoisonError::into_inner).remove(self.app);
    }
}

impl NativeBackend {
    /// Starts fetching the pictures of an app's details page, unless they are already on their way.
    /// An app without a page, or a name that isn't an app, is ignored.
    fn fetch_screenshots(&self, app: &str) {
        let Some(details) = artcraft_launcher_core::details::AppDetails::by_id(app) else {
            return;
        };
        if !self.shared.pictures_busy.lock().unwrap_or_else(PoisonError::into_inner).insert(details.id) {
            return;
        }
        let (shared, http, paths) = (self.shared.clone(), self.http.clone(), self.paths.clone());
        std::thread::spawn(move || {
            let _busy = PicturesBusy { shared: shared.clone(), app: details.id };
            crate::screenshots::fetch_all(http.as_ref(), &paths, details, |key, result| {
                shared.emit(Event::Screenshot { app: details.id.to_string(), key: key.to_string(), result });
            });
        });
    }
}

/// Opens the installed app's location in the file manager. On Linux, Flatpak apps record their
/// bare application ID rather than a path, so their deployment folder is resolved via `flatpak info`.
fn reveal_installed(inst: &Installed) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        reveal_installed_with(inst, crate::packages::flatpak_location, |path| crate::process::open_checked(path.as_os_str()), crate::process::reveal)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let path = std::path::PathBuf::from(&inst.location);
        if path.exists() { crate::process::reveal(&path) } else { Err("it isn't a file on this computer".into()) }
    }
}

#[cfg(target_os = "linux")]
fn reveal_installed_with(
    inst: &Installed,
    flatpak_location: impl FnOnce(&str, Option<&str>) -> Option<std::path::PathBuf>,
    open_folder: impl FnOnce(&std::path::Path) -> Result<(), String>,
    reveal_path: impl FnOnce(&std::path::Path) -> Result<(), String>,
) -> Result<(), String> {
    if inst.source == artcraft_launcher_core::InstallSource::Flatpak {
        let location = flatpak_location(&inst.location, inst.installation.as_deref())
            .ok_or_else(|| "the Flatpak deployment folder is unavailable".to_owned())?;
        return open_folder(&location);
    }
    let path = std::path::PathBuf::from(&inst.location);
    if path.exists() { reveal_path(&path) } else { Err("it isn't a file on this computer".into()) }
}

impl Backend for NativeBackend {
    fn extension_catalog(&self, offset: u32) -> Result<artcraft_launcher_core::extensions::CatalogReply, String> {
        let http = self.http.clone().ok_or("Secure connections are unavailable.")?;
        let waker = self.shared.waker.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("extension-catalog".into())
            .spawn(move || {
                run_reply_worker(tx, waker.as_ref(), |tx| {
                    let _ = tx.send(http.extension_catalog(offset));
                });
            })
            .map_err(|error| error.to_string())?;
        Ok(rx)
    }

    fn extension_featured(&self) -> Option<artcraft_launcher_core::extensions::FeaturedReply> {
        let http = self.http.clone()?;
        let waker = self.shared.waker.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let fetch = move || {
            run_reply_worker(tx, waker.as_ref(), |tx| {
                // The covers are an extra: a list that cannot be had or read sends nothing, and the
                // page shows its listings without them.
                if let Ok(Some(bytes)) = http.extension_featured()
                    && let Some(featured) = artcraft_launcher_core::extensions::Featured::parse(&bytes)
                {
                    let _ = tx.send(featured);
                }
            })
        };
        std::thread::Builder::new().name("extension-featured".into()).spawn(fetch).ok()?;
        Some(rx)
    }

    fn saved_extension_catalog(&self) -> Option<artcraft_launcher_core::extensions::CatalogPage> {
        crate::extension_cache::load(&crate::extension_cache::path(&self.paths))
    }

    fn save_extension_catalog(&self, catalog: &artcraft_launcher_core::extensions::CatalogPage) {
        let Some(bytes) = crate::extension_cache::encode(catalog) else { return };
        let saves = &crate::extension_cache::SAVES;
        // One writer at a time, newest copy last: two threads could finish in either order.
        if saves.submit(crate::extension_cache::path(&self.paths), bytes)
            && std::thread::Builder::new().name("extension-cache".into()).spawn(|| saves.write_all()).is_err()
        {
            // A thread that cannot start only costs the copy; the next whole catalog saves again.
            saves.give_up();
        }
    }

    fn extension_thumbnails(&self, urls: Vec<String>) -> Option<artcraft_launcher_core::extensions::ThumbnailReply> {
        // A few at a time, so one large cover does not hold the small icons back.
        const WORKERS: usize = 4;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut spawn_failed = false;
        crate::screenshots::share_thumbnails(&urls, WORKERS, &tx, |share, tx| {
            let (http, paths, waker) = (self.http.clone(), self.paths.clone(), self.shared.waker.clone());
            let worker = std::thread::Builder::new().name("extension-thumbnails".into()).spawn(move || {
                run_reply_worker(tx, waker.as_ref(), |tx| {
                    // The page that asked may have gone; the pictures are still kept for next time.
                    crate::screenshots::fetch_thumbnails(http.as_ref(), &paths, &share, |url, result| {
                        let _ = tx.send((url.to_owned(), result));
                        (waker)();
                    });
                });
            });
            if worker.is_err() {
                spawn_failed = true;
            }
            worker.map(drop)
        });
        drop(tx);
        if spawn_failed {
            (self.shared.waker)();
        }
        Some(rx)
    }

    fn has_active_jobs(&self) -> bool {
        !self.shared.jobs.lock().unwrap_or_else(PoisonError::into_inner).is_empty()
    }

    fn nightly_available(&self) -> bool {
        self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly
            && self.platform.is_some_and(crate::nightly_profile::new_installs_available)
    }

    fn nightly_installs_available(&self) -> Option<bool> {
        Some(self.platform.is_some_and(crate::nightly_profile::new_installs_available))
    }

    fn has_nightly_records(&self) -> bool {
        if self.shared.channel != artcraft_launcher_core::nightly::InstallChannel::Stable {
            return false;
        }
        let Ok(paths) = Paths::new_resolved().map(|paths| paths.for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly)) else {
            return false;
        };
        has_retained_nightly_records(&paths)
    }

    fn nightly_context(&self) -> Option<Box<dyn Backend>> {
        // An unavailable home or aliased namespace is not an ephemeral Nightly profile and
        // must never silently select the stable context or temporary storage.
        let channel = artcraft_launcher_core::nightly::InstallChannel::Nightly;
        self.nightly_context_with_paths(Paths::new_resolved().map(|paths| paths.for_channel(channel)))
    }

    /// Carries out a command from the UI. Long work (checks, installs, removals) runs on its own
    /// thread.
    fn send(&mut self, command: Command) {
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        if self.platform.is_none() {
            self.platform = native_platform();
        }
        if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
            match &command {
                Command::UpdateLauncher
                | Command::CreateDesktopShortcut { .. }
                | Command::McpState
                | Command::McpSetAgents { .. }
                | Command::McpSetAccess { .. }
                | Command::McpSetWorkspace(_)
                | Command::McpSetClient { .. }
                | Command::McpRestartClient { .. }
                | Command::ListVersions { .. } => return,
                Command::Launch { app, args } => {
                    self.start_job(app, Work::Launch(args.clone()));
                    return;
                }
                Command::Reveal { app } => {
                    let shared = self.shared.clone();
                    let paths = self.paths.clone();
                    let platform = self.platform;
                    let app = app.clone();
                    let record = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.get(&app).cloned();
                    (self.spawn)(Box::new(move || {
                        let result = CraftApp::by_id(&app).ok_or_else(|| "Unknown nightly app.".to_owned()).and_then(|definition| {
                            let record = record.ok_or("No owned nightly copy is recorded.")?;
                            let platform = platform.ok_or("This nightly platform is not supported.")?;
                            crate::nightly::reveal(definition, &record, &paths, platform)
                        });
                        if let Err(error) = result {
                            shared.emit(Event::NightlyRevealFailed { app, error });
                        }
                    }));
                    return;
                }
                _ => {}
            }
        }
        match command {
            Command::CheckForUpdates { force } => self.check(force),
            Command::Detect => self.detect_all(),
            Command::ListVersions { app } => {
                let Some(def) = (if app == LAUNCHER_ID { Some(&LAUNCHER) } else { CraftApp::by_id(&app) }) else {
                    return;
                };
                let source = self.source.clone();
                let shared = self.shared.clone();
                let query = release_query(load_feed(&self.paths).as_ref(), def);
                std::thread::spawn(move || {
                    // Opening Choose version is the user's own look: a list saved more than
                    // CHOOSER_FRESH ago is asked for again, as before the list moved to disk.
                    let result = source
                        .ok_or("secure connections aren't available on this system".to_string())
                        .and_then(|s| s.versions_within(&query, crate::source::CHOOSER_FRESH));
                    shared.emit(Event::Versions { app, result });
                });
            }
            Command::Install { app } => {
                self.start_job(&app, Work::Install(None));
            }
            Command::InstallOffer { app, offer } => {
                if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
                    if let Some(spawn) = self.prepare_job_expecting(&app, Work::Install(None), Some(&offer)) {
                        spawn();
                    }
                } else {
                    self.shared.emit(Event::JobFinished {
                        app,
                        result: Err("This install request is only for Developer Builds; nothing was changed.".into()),
                    });
                }
            }
            Command::InstallAll { apps } => self.install_all(&apps),
            Command::Replace { app, path } => {
                self.start_job(&app, Work::Replace(path));
            }
            Command::InstallChosen { app, tag, fallback } => {
                self.start_job(&app, Work::Chosen(Chosen { tag, fallback }));
            }
            Command::Uninstall { app } => {
                self.start_job(&app, Work::Uninstall);
            }
            Command::Move { app, folder } => {
                self.start_job(&app, Work::Move(folder));
            }
            Command::SwitchFormat { app, to } => {
                self.start_job(&app, Work::Switch(to));
            }
            Command::Pause { app } => {
                if let Some(stop) = self.shared.jobs.lock().unwrap_or_else(PoisonError::into_inner).get(&app) {
                    stop.pause();
                }
            }
            Command::Cancel { app } => {
                // Capture admission and the revision together, before a later job can retire.
                let (running, generation) = {
                    let _publication = self.shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
                    let process = self.shared.lifecycle.jobs.lock().unwrap_or_else(PoisonError::into_inner);
                    let jobs = self.shared.jobs.lock().unwrap_or_else(PoisonError::into_inner);
                    let running = jobs.get(&app).or_else(|| process.get(&self.shared.job_key(&app))).cloned();
                    if let Some(stop) = &running {
                        stop.cancel();
                    }
                    (running, self.shared.job_revision(&app))
                };
                if running.is_some() {
                    return;
                }
                // A paused download, or one kept after a failed install: throw the file away.
                // That is a use of the downloads folder like a job's, so it holds the same gate.
                // While the folder is being moved or cleared it is refused: the file stays, and
                // stays shown, because the move may be carrying it right now (see `cache_gate`).
                let cache = match crate::cache_gate::enter(&self.paths) {
                    Ok(cache) => cache,
                    Err(error) => {
                        self.shared.emit(Event::Notice { app, result: Err(error) });
                        return;
                    }
                };
                match self.shared.channel {
                    artcraft_launcher_core::nightly::InstallChannel::Nightly => {
                        let shared = self.shared.clone();
                        let target =
                            shared.download_sizes.lock().unwrap_or_else(PoisonError::into_inner).get(&app).and_then(|cached| cached.target.clone());
                        if let Some(target) = target {
                            (self.spawn)(Box::new(move || {
                                let _cache = cache;
                                shared.cancel_reported_download(&app, target, generation);
                            }));
                        }
                    }
                    _ => {
                        if let Some(def) = CraftApp::by_id(&app)
                            && let Some((dest, _, size)) = planned_download(def, &self.shared, &self.paths, self.platform, &self.options())
                        {
                            http::discard(&dest, size);
                        }
                        self.shared.paused_switches.lock().unwrap_or_else(PoisonError::into_inner).remove(&app);
                        drop(cache);
                        self.shared.emit(Event::Paused { app: app.clone(), download: None });
                        self.shared.emit(Event::ReadyToInstall { app, ready: false });
                    }
                }
            }
            Command::Launch { app, args } => {
                let Some(def) = CraftApp::by_id(&app) else {
                    return;
                };
                let Some(inst) = self.installed(&app) else {
                    self.shared.emit(Event::Notice { app, result: Err(format!("{} isn't installed", def.name)) });
                    return;
                };
                let shared = self.shared.clone();
                let paths = self.paths.clone();
                std::thread::spawn(move || match install::launch_with_notice(def, &inst, &paths, &args) {
                    Ok(Some(message)) => shared.emit(Event::Notice { app, result: Err(message.into()) }),
                    Ok(None) => {}
                    Err(e) => shared.emit(Event::Notice { app, result: Err(e) }),
                });
            }
            Command::Reveal { app } => {
                if let Some(inst) = self.installed(&app) {
                    let shared = self.shared.clone();
                    (self.spawn)(Box::new(move || {
                        if let Err(e) = reveal_installed(&inst) {
                            shared.emit(Event::Notice { app, result: Err(format!("Couldn't show it: {e}")) });
                        }
                    }));
                }
            }
            Command::CreateDesktopShortcut { app } => {
                let Some(def) = CraftApp::by_id(&app) else {
                    return;
                };
                let Some(inst) = self.installed(&app) else {
                    self.shared.emit(Event::Notice { app, result: Err(format!("{} isn't installed", def.name)) });
                    return;
                };
                let path = std::path::PathBuf::from(&inst.location);
                let name = def.name;
                let app_id = app;
                let shared = self.shared.clone();
                // PowerShell-free .lnk write can still take a moment; don't freeze the UI thread.
                std::thread::spawn(move || {
                    let result = match crate::process::create_desktop_shortcut(name, &path) {
                        Ok(()) => Ok(format!("Desktop shortcut created for {name}")),
                        Err(e) if e.starts_with("A desktop shortcut named ") => Err(e),
                        Err(e) => Err(format!("Couldn't create the desktop shortcut: {e}")),
                    };
                    shared.emit(Event::Notice { app: app_id, result });
                });
            }
            Command::UpdateLauncher => self.update_launcher(),
            Command::FetchScreenshots { app } => self.fetch_screenshots(&app),
            Command::FetchDownloadCounts => self.fetch_download_counts(),
            Command::DownloadOrder(order) => {
                if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable {
                    install::DOWNLOADS.set_order(order);
                }
            }
            Command::Configure(mut options) => {
                if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable {
                    // Old settings must not make an app's own updater move its stable copy to nightly.
                    options.versions.retain(|id, track| {
                        CraftApp::by_id(id).is_none_or(|app| artcraft_launcher_core::release::ordinary_track_allowed(app, track))
                    });
                    if !artcraft_launcher_core::release::ordinary_track_allowed(&LAUNCHER, &options.launcher_version) {
                        options.launcher_version = VersionTrack::Stable;
                    }
                } else {
                    options.prereleases = true;
                    options.launcher_version = VersionTrack::Nightly;
                    options.versions = artcraft_launcher_core::hosted_catalog::apps()
                        .iter()
                        .filter(|a| a.kind == artcraft_launcher_core::catalog::AppKind::Official)
                        .map(|a| (a.id.into(), VersionTrack::Nightly))
                        .collect();
                    options.install_locations = Default::default(); // No stable/custom destination may leak into this context.
                }
                let changed_pre = {
                    let mut o = self.shared.options.lock().unwrap_or_else(PoisonError::into_inner);
                    let changed = o.prereleases != options.prereleases
                        || o.versions != options.versions
                        || o.launcher_version != options.launcher_version
                        || o.nightly_enabled != options.nightly_enabled;
                    if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable {
                        install::DOWNLOADS.set_limit(options.simultaneous_downloads.into());
                    }
                    if self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Nightly && o.nightly_enabled != options.nightly_enabled
                    {
                        self.shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner).invalidate();
                    }
                    *o = options;
                    // An older worker must not overwrite the plan for these settings.
                    for cached in self.shared.download_sizes.lock().unwrap_or_else(PoisonError::into_inner).values_mut() {
                        cached.invalidate();
                    }
                    changed
                };
                // Every Configure, not only on a change: the first one carries the choices saved
                // before the shared file existed, and the file may have been deleted since.
                if let Some(path) = &self.pins {
                    match crate::pins::sync(path, &self.options().versions) {
                        Ok(true) => log::info!("version choices written to {}", path.display()),
                        Ok(false) => {}
                        Err(e) => log::warn!("couldn't write the version choices: {e}"),
                    }
                }
                // Another package format means another file to download.
                self.replan();
                if changed_pre {
                    self.check(self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable);
                }
            }
            cmd @ (Command::McpState
            | Command::McpSetAgents { .. }
            | Command::McpSetAccess { .. }
            | Command::McpSetWorkspace(_)
            | Command::McpSetClient { .. }
            | Command::McpRestartClient { .. }) => {
                // Detection can run package-manager queries for seconds (flatpak on Linux):
                // never on the UI thread that sends commands.
                let shared = self.shared.clone();
                // Queued here, in the order the person made them: the threads can start in any order.
                shared.mcp_queue.lock().unwrap_or_else(PoisonError::into_inner).push_back(cmd);
                std::thread::spawn(move || run_next_mcp(&shared));
            }
        }
    }

    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut *self.shared.events.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn launcher_kind(&self) -> Option<PackageKind> {
        // Looked up (it can run package-manager queries) with a newer launcher release; never here.
        self.shared.self_install.get().and_then(Option::as_ref).map(crate::self_update::kind)
    }

    fn capabilities(&self) -> Capabilities {
        let reveal_label = match self.platform.map(|p| p.os) {
            Some(Os::MacOs) => "Show in Finder",
            Some(Os::Windows) => "Show in Explorer",
            _ => "Show in Files",
        };
        Capabilities {
            manage_apps: true,
            reveal_label,
            self_update: self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable && self.launcher_update_job().is_some(),
            desktop_shortcuts: self.shared.channel == artcraft_launcher_core::nightly::InstallChannel::Stable
                && matches!(self.platform.map(|p| p.os), Some(Os::Windows)),
        }
    }

    fn feature_flags(&self) -> artcraft_launcher_core::protocol::FeatureFlags {
        crate::flags::load()
    }

    fn platform(&self) -> Option<Platform> {
        self.platform
    }

    fn download_size(&self, app: &str) -> Option<(PackageKind, u64)> {
        self.shared.download_sizes.lock().unwrap_or_else(PoisonError::into_inner).get(app).and_then(|cached| cached.plan)
    }

    fn now(&self) -> i64 {
        crate::now()
    }
}

/// Called under MCP_WORK. A job may have changed an app since its UI report, and a command
/// may have discovered changes outside the launcher. Never overwrite either with the old scan.
fn mcp_apps_after_scan(
    shared: &Shared,
    manifest: &Manifest,
    snapshot: &crate::detect::Snapshot,
    detected: &HashMap<&'static str, (u64, Option<Installed>)>,
) -> Vec<crate::agents::AppEntry> {
    if shared.mcp_refreshed.load(Ordering::SeqCst) {
        return detected_apps(shared);
    }
    // One new OS snapshot for all overtaken apps, none on a quiet startup.
    let fresh = std::cell::OnceCell::new();
    crate::agents::installed_apps(|app| {
        let Some((revision, found)) = detected.get(app.id) else {
            return shared.host.detect(app, manifest, snapshot);
        };
        if !overtaken(shared, app.id, *revision, manifest.apps.get(app.id)) {
            return found.clone();
        }
        let current = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).clone();
        shared.host.detect(app, &current, fresh.get_or_init(|| shared.host.snapshot()))
    })
}

/// The AI agents state for apps already turned into agent entries.
fn mcp_state_for(detected: &[crate::agents::AppEntry]) -> Event {
    Event::Mcp { agents: crate::agents::state(detected) }
}

/// Serialises MCP commands and every publication of the MCP state, so a state read before a
/// command can't arrive after that command's own (newer) state.
static MCP_WORK: Mutex<()> = Mutex::new(());

/// The oldest AI agents command that waits. Each queued command has one worker, so every one runs.
fn run_next_mcp(shared: &Shared) {
    let _guard = MCP_WORK.lock().unwrap_or_else(PoisonError::into_inner);
    let next = shared.mcp_queue.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
    if let Some(cmd) = next {
        run_mcp(shared, cmd);
    }
}

/// One AI agents command, under MCP_WORK on a worker thread: detection can run package-manager queries for
/// seconds (flatpak on Linux). Commands run one at a time; the new state is sent when done.
fn run_mcp(shared: &Shared, cmd: Command) {
    let apps = detected_apps(shared);
    shared.mcp_refreshed.store(true, Ordering::SeqCst);
    let result = match cmd {
        Command::McpSetAgents { enabled } => crate::agents::set_enabled(enabled, &apps),
        // Refused here too, so no other sender of the command can change what the page cannot.
        Command::McpSetAccess { .. } if !crate::agents::ACCESS_EDITABLE => Err("App access cannot be changed yet.".to_owned()),
        Command::McpSetAccess { all, apps: chosen } => crate::agents::set_access(all, chosen, &apps),
        Command::McpSetWorkspace(change) => crate::agents::set_workspace(change, &apps),
        Command::McpSetClient { client, added } => crate::agents::set_client(client, added),
        Command::McpRestartClient { client } => crate::agents::restart_client(client),
        _ => Ok(()),
    };
    if let Err(message) = result {
        shared.emit(Event::McpError { message });
    }
    shared.emit(mcp_state_for(&apps));
}

/// The installed apps with their MCP commands, from a fresh detection snapshot.
fn detected_apps(shared: &Shared) -> Vec<crate::agents::AppEntry> {
    let manifest = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let snapshot = shared.host.snapshot();
    crate::agents::installed_apps(|app| shared.host.detect(app, &manifest, &snapshot))
}

/// Moving a per-user Windows Installer copy to another folder.
#[cfg(windows)]
#[path = "backend_move_msi.rs"]
mod move_msi;
#[path = "backend_switch_format.rs"]
mod switch_format;

#[cfg(test)]
#[path = "backend_nightly_phase1_tests.rs"]
mod nightly_phase1_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "backend_nightly_review_tests.rs"]
mod nightly_review_tests;

#[cfg(test)]
#[path = "backend_nightly_lifecycle_review_tests.rs"]
mod nightly_lifecycle_review_tests;

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    use artcraft_launcher_core::InstallSource;

    use artcraft_launcher_core::protocol::LatestRelease;

    use super::*;

    use crate::source::Answer;

    // Per-test-thread, opt-in observation of the real effect sites. It cannot race unrelated
    // tests or alter global queue order/limits. A stable positive oracle checks it is not vacuous.
    std::thread_local! {
        static JOB_PREPARATION_EFFECTS: std::cell::RefCell<Option<Vec<&'static str>>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn note_job_preparation(effect: &'static str) {
        JOB_PREPARATION_EFFECTS.with(|effects| {
            if let Some(effects) = effects.borrow_mut().as_mut() {
                effects.push(effect);
            }
        });
    }

    /// A member of a batch that ends before it ever reaches the installer — its download failed,
    /// or it turned out to need none of the batch's prompts — frees the rest of the batch at
    /// once, rather than holding them back until the batch's wait runs out.
    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn a_batch_member_that_never_reaches_the_installer_frees_the_rest() {
        let gather = install::INSTALLER.gather(1);
        {
            let _place = install::BatchPlace(Some(gather.clone()));
            assert!(!gather.open(), "the place is held while the job is on its way");
        }
        assert!(gather.open(), "dropping the place on the way out opens the gate");
    }

    /// A repository-managed Flatpak in an "Update all" leaves the batch before its own update
    /// runs, so a slow or blocked Flatpak never holds back the system packages waiting to share
    /// the batch's prompt.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_repository_flatpak_leaves_the_batch_before_updating() {
        let gather = install::INSTALLER.gather(1);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut shared = shared();
        shared.waker = Arc::new({
            let (gather, seen) = (gather.clone(), seen.clone());
            move || seen.lock().unwrap().push(gather.open())
        });
        let app = CraftApp::by_id("photocraft").unwrap();
        let installed = Installed {
            version: version::parse("0.5.0"),
            source: InstallSource::Flatpak,
            location: String::new(),
            package: None,
            externally_managed: true,
            origin: None,
            installation: Some("user".into()),
        };
        let dir = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        stop.cancel();
        let options = BackendOptions::default();
        let result = run_install(
            app,
            &shared,
            &Paths::under(dir.path()),
            None,
            None,
            &options,
            Some(&installed),
            None,
            &stop,
            None,
            None,
            Some(gather.clone()),
            None,
            None,
            None,
        );
        assert_eq!(result, Err(artcraft_launcher_core::protocol::CANCELLED.into()));
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty(), "the Flatpak update reports its progress");
        assert!(seen.iter().all(|&open| open), "the batch was already free when the Flatpak update began");
    }

    fn tagged(v: &str) -> Release {
        Release { tag: format!("v{v}"), version: version::parse(v), ..Default::default() }
    }

    /// A Flatpak its repository updates can't install a release picked by name: the repository
    /// decides the version, so the request is refused before `flatpak update` runs.
    #[test]
    fn a_release_picked_by_name_never_runs_the_repository_update() {
        let seen = Arc::new(Mutex::new(0));
        let mut shared = shared();
        shared.waker = Arc::new({
            let seen = seen.clone();
            move || *seen.lock().unwrap() += 1
        });
        let app = CraftApp::by_id("photocraft").unwrap();
        let installed = Installed {
            version: version::parse("0.5.0"),
            source: InstallSource::Flatpak,
            location: String::new(),
            package: None,
            externally_managed: true,
            origin: None,
            installation: Some("user".into()),
        };
        let dir = tempfile::tempdir().unwrap();
        let picked = Chosen { tag: "v0.4.0".into(), fallback: None };
        let (options, stop) = (BackendOptions::default(), Stop::default());
        let paths = Paths::under(dir.path());
        let result =
            run_install(app, &shared, &paths, None, None, &options, Some(&installed), None, &stop, None, None, None, None, Some(&picked), None);
        assert!(result.as_ref().is_err_and(|e| e.as_str() != artcraft_launcher_core::protocol::CANCELLED), "{result:?}");
        assert_eq!(*seen.lock().unwrap(), 0, "nothing started: no progress was reported");
    }

    /// A "Replace" answer covers the path that was shown, never a destination that changed since.
    #[test]
    fn replacing_needs_consent_for_the_exact_path_in_the_way() {
        let shown = std::path::Path::new("/home/a/Applications/photocraft-0.5.0-linux-x86_64.AppImage");
        let moved = std::path::Path::new("/home/a/Applications/photocraft-0.6.0-linux-x86_64.AppImage");
        let approved = shown.display().to_string();
        assert_eq!(replace_consent(None, None), Consent::Free);
        assert_eq!(replace_consent(None, Some(&approved)), Consent::Free, "nothing in the way: nothing to overwrite");
        assert_eq!(replace_consent(Some(shown), None), Consent::Ask(shown));
        assert_eq!(replace_consent(Some(shown), Some(&approved)), Consent::Given);
        assert_eq!(replace_consent(Some(moved), Some(&approved)), Consent::Ask(moved), "a yes for one file must not overwrite another");
    }

    #[test]
    fn a_downgrade_is_only_a_version_chosen_by_name_below_the_installed_one() {
        let installed = Installed {
            version: version::parse("0.14.0"),
            source: InstallSource::MacApp,
            location: String::new(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let pinned = VersionTrack::Pinned("v0.13.0".into());
        assert!(is_chosen_downgrade(&pinned, &tagged("0.13.0"), Some(&installed), None));
        assert!(!is_chosen_downgrade(&VersionTrack::Stable, &tagged("0.13.0"), Some(&installed), None));
        assert!(!is_chosen_downgrade(&VersionTrack::Pinned("v0.15.0".into()), &tagged("0.15.0"), Some(&installed), None));
        assert!(!is_chosen_downgrade(&pinned, &tagged("0.12.0"), Some(&installed), None));
        assert!(!is_chosen_downgrade(&pinned, &tagged("0.13.0"), None, None));
        // The latest release, picked by name in the version dialog, goes back; found by a check, it doesn't.
        let picked = Chosen { tag: "v0.13.0".into(), fallback: None };
        assert!(is_chosen_downgrade(&VersionTrack::Stable, &tagged("0.13.0"), Some(&installed), Some(&picked)));
        assert!(!is_chosen_downgrade(&VersionTrack::Stable, &tagged("0.12.0"), Some(&installed), Some(&picked)));
    }

    #[test]
    fn only_a_version_chosen_by_name_below_the_installed_one_looks_for_a_package_to_put_back() {
        let app = CraftApp::by_id("filmcraft").unwrap();
        let installed = Installed {
            version: version::parse("0.14.0"),
            source: InstallSource::Msi,
            location: String::new(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let pinned = VersionTrack::Pinned("v0.13.0".into());
        let never = || -> Result<Vec<Release>, String> { panic!("no list is needed") };
        // An update, the latest release, nothing installed, or a stale release: no downgrade.
        assert_eq!(downgrade_previous(app, &VersionTrack::Stable, &tagged("0.13.0"), Some(&installed), false, None, never), Ok(None));
        assert_eq!(
            downgrade_previous(app, &VersionTrack::Pinned("v0.15.0".into()), &tagged("0.15.0"), Some(&installed), false, None, never),
            Ok(None)
        );
        assert_eq!(downgrade_previous(app, &pinned, &tagged("0.13.0"), None, false, None, never), Ok(None));
        assert_eq!(downgrade_previous(app, &pinned, &tagged("0.12.0"), Some(&installed), false, None, never), Ok(None));
        // Going back finds the installed version's own release.
        let found =
            downgrade_previous(app, &pinned, &tagged("0.13.0"), Some(&installed), false, None, || Ok(vec![tagged("0.14.0"), tagged("0.13.0")]));
        assert_eq!(put_back_tag(found), Some("v0.14.0".to_string()));
        // Without it, or without the list, the downgrade doesn't start.
        let refused = |result: Result<Option<Previous>, NoWayBack>| match result {
            Err(NoWayBack::Refused(why)) => why,
            other => panic!("not refused: {other:?}"),
        };
        let portable = Installed { source: InstallSource::Launcher, ..installed.clone() };
        let gone = refused(downgrade_previous(app, &pinned, &tagged("0.13.0"), Some(&portable), false, None, || Ok(vec![tagged("0.13.0")])));
        assert!(gone.contains("FilmCraft 0.14.0 isn't published any more") && gone.contains("Nothing was changed"), "{gone}");
        let offline = refused(downgrade_previous(app, &pinned, &tagged("0.13.0"), Some(&installed), false, None, || Err("offline".into())));
        assert!(offline.contains("(offline)") && offline.contains("nothing was changed"), "{offline}");
    }

    /// The release a downgrade puts back if it fails.
    fn put_back_tag(result: Result<Option<Previous>, NoWayBack>) -> Option<String> {
        match result {
            Ok(Some(Previous::Release(release))) => Some(release.tag),
            other => panic!("no release to put back: {other:?}"),
        }
    }

    /// A Windows Installer copy whose release was withdrawn (with no pre-release of its numbers)
    /// asks before going back with nothing to put back, and goes back once the person agreed.
    #[test]
    fn a_withdrawn_installer_copy_goes_back_without_a_way_back_only_once_the_person_agrees() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let withdrawn = msi_copy("0.24.0");
        let published = || Ok(vec![tagged("0.23.1"), tagged("0.23.0")]);
        let picked = |fallback: Option<WayBack>| Chosen { tag: "v0.23.1".into(), fallback };
        let ask = downgrade_previous(app, &VersionTrack::Stable, &tagged("0.23.1"), Some(&withdrawn), true, Some(&picked(None)), published);
        assert_eq!(ask, Err(NoWayBack::Ask(None)));
        let agreed = downgrade_previous(
            app,
            &VersionTrack::Stable,
            &tagged("0.23.1"),
            Some(&withdrawn),
            true,
            Some(&picked(Some(WayBack::Nothing))),
            published,
        );
        assert_eq!(agreed, Ok(Some(Previous::Nothing)));
        // Also for an older release than the latest one.
        let pinned = VersionTrack::Pinned("v0.23.0".into());
        assert_eq!(downgrade_previous(app, &pinned, &tagged("0.23.0"), Some(&withdrawn), false, None, published), Err(NoWayBack::Ask(None)));
        // Agreeing to go without a way back never skips a release that can be put back.
        let rc = || Ok(published().unwrap().into_iter().chain([Release { prerelease: true, ..tagged("0.24.0-rc.1") }]).collect());
        let other =
            downgrade_previous(app, &VersionTrack::Stable, &tagged("0.23.1"), Some(&withdrawn), false, Some(&picked(Some(WayBack::Nothing))), rc);
        assert!(matches!(&other, Err(NoWayBack::Ask(Some(fallback))) if fallback.tag == "v0.24.0-rc.1"), "{other:?}");
    }

    fn msi_copy(v: &str) -> Installed {
        Installed {
            version: version::parse(v),
            source: InstallSource::Msi,
            location: String::new(),
            package: Some("{6B1C1C1E-0E0B-4B6B-9C59-2C1D2E3F4A5B}".into()),
            externally_managed: false,
            origin: None,
            installation: None,
        }
    }

    fn published() -> Vec<Release> {
        let rc = Release { prerelease: true, ..tagged("0.24.0-rc.1") };
        vec![rc, tagged("0.23.1"), tagged("0.23.0")]
    }

    /// The release candidate the launcher installed reads back as itself (see
    /// `detect::with_recorded_release`), so going back from it to the latest release finds the
    /// candidate to put back, whether the latest release was picked in the dialog or pinned.
    #[test]
    fn going_back_from_an_installed_release_candidate_puts_the_candidate_back() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let rc = msi_copy("0.24.0-rc.1");
        let picked = Chosen { tag: "v0.23.1".into(), fallback: None };
        let back = downgrade_previous(app, &VersionTrack::Stable, &tagged("0.23.1"), Some(&rc), false, Some(&picked), || Ok(published()));
        assert_eq!(put_back_tag(back).as_deref(), Some("v0.24.0-rc.1"));
        let pinned = VersionTrack::Pinned("v0.23.0".into());
        let back = downgrade_previous(app, &pinned, &tagged("0.23.0"), Some(&rc), false, None, || Ok(published()));
        assert_eq!(put_back_tag(back).as_deref(), Some("v0.24.0-rc.1"));
        // The candidate itself, chosen again, is the installed version: nothing to go back to.
        let same = VersionTrack::Pinned("v0.24.0-rc.1".into());
        let never = || -> Result<Vec<Release>, String> { panic!("no list is needed") };
        assert_eq!(downgrade_previous(app, &same, &published()[0], Some(&rc), false, None, never), Ok(None));
    }

    /// A copy Windows registered as 0.24.0, with no release of that version and no record of what
    /// was installed: going back to the latest release asks first, then puts back the candidate
    /// with those numbers if it fails. An answer about another release asks again, and going back
    /// to anything but the latest release stays refused.
    #[test]
    fn a_stuck_installer_copy_goes_back_to_the_latest_release_only_once_the_person_agrees() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let stuck = msi_copy("0.24.0");
        let latest = tagged("0.23.1");
        let picked = |fallback: Option<&str>| Chosen { tag: "v0.23.1".into(), fallback: fallback.map(|tag| WayBack::Release(tag.into())) };
        let ask = downgrade_previous(app, &VersionTrack::Stable, &latest, Some(&stuck), false, Some(&picked(None)), || Ok(published()));
        assert!(matches!(&ask, Err(NoWayBack::Ask(Some(fallback))) if fallback.tag == "v0.24.0-rc.1"), "{ask:?}");
        let agreed =
            downgrade_previous(app, &VersionTrack::Stable, &latest, Some(&stuck), false, Some(&picked(Some("v0.24.0-rc.1"))), || Ok(published()));
        assert_eq!(put_back_tag(agreed).as_deref(), Some("v0.24.0-rc.1"));
        // An answer about another release isn't an answer about this one.
        let other = downgrade_previous(app, &VersionTrack::Stable, &latest, Some(&stuck), false, Some(&picked(Some("v0.23.0"))), || Ok(published()));
        assert!(matches!(other, Err(NoWayBack::Ask(Some(_)))), "{other:?}");
        // A copy the launcher recorded as the final 0.24.0 (since withdrawn) is never taken for the
        // candidate: nothing can be put back.
        let recorded = downgrade_previous(app, &VersionTrack::Stable, &latest, Some(&stuck), true, Some(&picked(None)), || Ok(published()));
        assert_eq!(recorded, Err(NoWayBack::Ask(None)));
        // Not the latest release: the candidate is never put back for it.
        let older =
            downgrade_previous(app, &VersionTrack::Pinned("v0.23.0".into()), &tagged("0.23.0"), Some(&stuck), false, None, || Ok(published()));
        assert_eq!(older, Err(NoWayBack::Ask(None)));
    }

    /// What the launcher records after a Windows Installer install: the release it checked, tied to
    /// the registration that install left, and nothing when the system shows no copy with its numbers.
    #[test]
    fn an_installer_install_records_its_release_only_for_the_copy_it_left() {
        let rc = Release { prerelease: true, ..tagged("0.24.0-rc.1") };
        let recorded = installed_release(&rc, Some(&msi_copy("0.24.0"))).unwrap();
        assert_eq!((recorded.tag.as_str(), recorded.version.as_str()), ("v0.24.0-rc.1", "0.24.0-rc.1"));
        assert_eq!(Some(recorded.package), msi_copy("0.24.0").package);
        assert_eq!(installed_release(&rc, Some(&msi_copy("0.23.1"))), None, "another version is there");
        assert_eq!(installed_release(&rc, Some(&Installed { package: None, ..msi_copy("0.24.0") })), None, "no registration to tie it to");
        assert_eq!(installed_release(&rc, Some(&Installed { source: InstallSource::Launcher, ..msi_copy("0.24.0") })), None);
        assert_eq!(installed_release(&rc, None), None);
    }

    /// A put-back is recorded for the registration the installer reports it created, never for a
    /// leftover registration that happens to have the previous version's numbers.
    #[test]
    fn a_put_back_is_recorded_for_the_registration_the_installer_reported() {
        const CREATED: &str = "{6B1C1C1E-0E0B-4B6B-9C59-2C1D2E3F4A5B}";
        const LEFTOVER: &str = "{11111111-2222-3333-4444-555555555555}";
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let mut shared = shared();
        // A different registration with the previous version's numbers is still on the machine.
        shared.host = HostDetection::Stub(Arc::new(|_| Some(Installed { package: Some(LEFTOVER.into()), ..msi_copy("0.24.0") })));
        let app = CraftApp::by_id("photocraft").unwrap();
        let previous = Release { prerelease: true, ..tagged("0.24.0-rc.1") };
        remember_put_back(app, &shared, &paths, &previous, &install::PutBack { product_code: CREATED.into() });
        let recorded = shared.manifest.lock().unwrap().releases.get(app.id).cloned();
        let wanted = crate::manifest::InstalledRelease { tag: "v0.24.0-rc.1".into(), version: "0.24.0-rc.1".into(), package: CREATED.into() };
        assert_eq!(recorded, Some(wanted.clone()), "the reported registration, not the leftover one");
        assert_eq!(Manifest::load(&paths.manifest()).releases.get(app.id), Some(&wanted), "saved for the next detection");
        // Detection then reads that copy as the release the put-back installed.
        let read = crate::detect::with_recorded_release(Installed { package: Some(CREATED.into()), ..msi_copy("0.24.0") }, Some(&wanted));
        assert_eq!(read.version.map(|v| v.to_string()).as_deref(), Some("0.24.0-rc.1"));
    }

    /// The fallback decision asks whether the record describes the copy the way detection reads
    /// it: a record whose numbers don't match the copy decides nothing, so the same-numbered
    /// fallback is offered rather than refused.
    #[test]
    fn only_a_record_of_the_copy_itself_decides_what_going_back_may_put_back() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let stuck = msi_copy("0.24.0");
        let code = stuck.package.clone().unwrap();
        let record = |tag: &str, version: &str| crate::manifest::InstalledRelease { tag: tag.into(), version: version.into(), package: code.clone() };
        let mut manifest = Manifest::default();
        let latest = tagged("0.23.1");
        let picked = Chosen { tag: "v0.23.1".into(), fallback: None };
        let outcome = |manifest: &Manifest| {
            let recorded = recorded_copy(manifest, app, Some(&stuck));
            downgrade_previous(app, &VersionTrack::Stable, &latest, Some(&stuck), recorded, Some(&picked), || Ok(published()))
        };
        // The record says the copy is the final 0.24.0 (since withdrawn): never taken for the candidate.
        manifest.releases.insert(app.id.to_string(), record("v0.24.0", "0.24.0"));
        assert_eq!(outcome(&manifest), Err(NoWayBack::Ask(None)));
        // The record's numbers don't match the copy: it describes another release, so detection
        // keeps what Windows reports and the candidate with the same numbers is put up for a yes.
        manifest.releases.insert(app.id.to_string(), record("v0.23.5", "0.23.5"));
        assert!(matches!(outcome(&manifest), Err(NoWayBack::Ask(Some(_)))), "{:?}", outcome(&manifest));
        // Another registration is another copy, whatever it reports.
        let elsewhere = crate::manifest::InstalledRelease { package: "{00000000-0000-0000-0000-000000000000}".into(), ..record("v0.24.0", "0.24.0") };
        manifest.releases.insert(app.id.to_string(), elsewhere);
        assert!(matches!(outcome(&manifest), Err(NoWayBack::Ask(Some(_)))), "{:?}", outcome(&manifest));
    }

    /// Going back is a conscious choice: a check for a pinned app reports the pinned release, so
    /// a newer one never shows as an update (badge, Update all, notification or automatic install).
    #[test]
    fn a_pinned_app_is_never_offered_a_newer_release() {
        struct Published;
        impl ReleaseSource for Published {
            fn latest(&self, query: &ReleaseQuery, _prereleases: bool) -> crate::source::Answer {
                let found = CraftApp::by_id(APP).is_some_and(|a| a.repo == query.repo);
                let latest = if found { LatestRelease::Found(tagged("0.6.0")) } else { LatestRelease::None };
                crate::source::Answer { latest, source: Source::GitHubApi }
            }
            fn versions(&self, _query: &ReleaseQuery) -> Result<Vec<Release>, String> {
                Ok(vec![tagged("0.6.0"), tagged("0.5.0")])
            }
            fn cached(&self, _query: &ReleaseQuery, _prereleases: bool) -> Option<LatestRelease> {
                None
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
        }
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, Some(Arc::new(Published)));
        backend.http = Some(Http::new().unwrap());
        {
            let mut options = backend.shared.options.lock().unwrap();
            options.prereleases = true; // asks the source directly, never ArtCraft's API
            options.versions.insert(APP.to_string(), VersionTrack::Pinned("v0.5.0".into()));
        }
        backend.send(Command::CheckForUpdates { force: true });
        let mut events = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !events.iter().any(|e| matches!(e, Event::CheckFinished { .. })) {
            assert!(Instant::now() < deadline, "the check never finished");
            std::thread::sleep(Duration::from_millis(10));
            events.extend(backend.poll());
        }
        let answered = events.iter().rev().find_map(|e| match e {
            Event::Latest { app, latest: LatestRelease::Found(r), .. } if app == APP => Some(r.tag.clone()),
            _ => None,
        });
        assert_eq!(answered.as_deref(), Some("v0.5.0"), "the pinned release, not the newer one");
    }

    #[test]
    fn an_install_cannot_use_a_stale_release_from_a_different_track() {
        let mut release = Release { tag: "v0.8.0".into(), version: version::parse("v0.8.0"), ..Default::default() };
        assert!(!release_matches_track(CraftApp::by_id("photocraft").unwrap(), &release, &VersionTrack::Nightly, false));
        assert!(!release_matches_track(CraftApp::by_id("photocraft").unwrap(), &release, &VersionTrack::Pinned("v0.7.0".into()), false));
        assert!(release_matches_track(CraftApp::by_id("photocraft").unwrap(), &release, &VersionTrack::Stable, false));
        release.tag = "v0.9.0-nightly.20261028".into();
        release.version = version::parse(&release.tag);
        release.prerelease = true;
        assert!(release_matches_track(CraftApp::by_id("photocraft").unwrap(), &release, &VersionTrack::Nightly, false));
        assert!(!release_matches_track(CraftApp::by_id("photocraft").unwrap(), &release, &VersionTrack::Stable, false));
    }

    /// A Nightly is never the Stable track's copy: not for an app with its own Nightly
    /// channel, and not for one without it (SolidCraft).
    #[test]
    fn a_nightly_is_never_a_stable_track_release_for_an_app_without_a_separate_channel() {
        let app = CraftApp::by_id("solidcraft").unwrap();
        assert!(!app.has_separate_nightly_channel(), "the community app is the non-roster example");
        let mut nightly = Release { tag: "v0.9.0-nightly.20261028".into(), version: version::parse("v0.9.0-nightly.20261028"), ..Default::default() };
        nightly.prerelease = true;
        for prereleases in [false, true] {
            assert!(!release_matches_track(app, &nightly, &VersionTrack::Stable, prereleases), "prereleases={prereleases}");
            assert!(release_matches_track(app, &nightly, &VersionTrack::Nightly, prereleases), "the explicit Nightly track still asks for it");
        }
        let mut beta = Release { tag: "v0.9.0-beta.1".into(), version: version::parse("v0.9.0-beta.1"), ..Default::default() };
        beta.prerelease = true;
        assert!(!release_matches_track(app, &beta, &VersionTrack::Stable, false), "a plain beta stays behind the Stable track");
        assert!(release_matches_track(app, &beta, &VersionTrack::Stable, true), "with pre-releases on it is an ordinary candidate");
    }

    #[test]
    fn feed_url_overrides_are_loopback_only_outside_local_mirror_builds() {
        assert!(!feed_url_override_allowed("http://127.0.0.1:8787/release_info.json", false));
        assert!(!feed_url_override_allowed("http://localhost:8787/release_info.json", false));
        assert!(feed_url_override_allowed("http://127.0.0.1:8787/release_info.json", true));
        assert!(feed_url_override_allowed("http://localhost:8787/release_info.json", true));
        assert!(!feed_url_override_allowed("https://staging.example/release_info.json", false));
        assert!(feed_url_override_allowed("https://staging.example/release_info.json", true));
        assert!(!feed_url_override_allowed("http://attacker.example/release_info.json", true));
    }

    /// GitHub, counting how often it's asked.
    #[derive(Default)]
    struct CountingGitHub(AtomicUsize);

    impl ReleaseSource for CountingGitHub {
        fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
            self.0.fetch_add(1, Ordering::SeqCst);
            Answer { latest: LatestRelease::None, source: Source::GitHubApi }
        }
        fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
            None
        }
        fn rate_limited_until(&self) -> Option<i64> {
            None
        }
        fn save(&self) {}
    }

    pub(super) fn shared() -> Shared {
        Shared {
            channel: artcraft_launcher_core::nightly::InstallChannel::Stable,
            host: HostDetection::Stub(Arc::new(|_| None)),
            nightly_detection_observer: Mutex::new(None),
            #[cfg(test)]
            nightly_catalog_fixture: Mutex::new(None),
            events: Mutex::new(Vec::new()),
            reporting: Mutex::new(()),
            system: Mutex::new(None),
            planning: Mutex::new(()),
            waker: Arc::new(|| {}),
            latest: Mutex::new(HashMap::new()),
            nightly_verified: Mutex::new(HashMap::new()),
            nightly_listings: Mutex::new(HashMap::new()),
            nightly_state: Mutex::new(crate::nightly_lookup::State::default()),
            download_sizes: Mutex::new(HashMap::new()),
            paused_switches: Mutex::new(HashMap::new()),
            installed: Mutex::new(HashMap::new()),
            jobs: Mutex::new(HashMap::new()),
            places: Mutex::new(HashMap::new()),
            lifecycle: Arc::new(ProcessLifecycle::default()),
            manifest: Mutex::new(Manifest::default()),
            options: Mutex::new(BackendOptions::default()),
            checking: AtomicBool::new(false),
            counting: AtomicBool::new(false),
            detecting: AtomicBool::new(false),
            detect_pending: AtomicBool::new(false),
            last_check: Mutex::new(None),
            last_forced: Mutex::new(None),
            reusing_forced: AtomicBool::new(false),
            launcher_release: Mutex::new(None),
            self_install: OnceLock::new(),
            self_updating: OnceLock::new(),
            github_asked: Mutex::new(HashMap::new()),
            answered: Mutex::new(std::collections::HashSet::new()),
            loaded: AtomicBool::new(false),
            feed_failures: Mutex::new(0),
            feed_ok_at: Mutex::new(None),
            feed_throttle: Mutex::new(FeedThrottle::new()),
            cached_feed: Mutex::new(None),
            pictures_busy: Mutex::new(std::collections::HashSet::new()),
            catalog: Mutex::new(CatalogSignature::current()),
            mcp_refreshed: AtomicBool::new(false),
            mcp_queue: Mutex::new(VecDeque::new()),
        }
    }

    /// A local server answering every request with `status` (and `Retry-After: 120` on a 429),
    /// counting the requests.
    fn serve(status: &'static str) -> (String, Arc<AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/craft_apps/release_info", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                counted.fetch_add(1, Ordering::SeqCst);
                let extra = if status.starts_with("429") { "Retry-After: 120\r\n" } else { "" };
                let _ = write!(stream, "HTTP/1.1 {status}\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        (url, hits)
    }

    #[test]
    fn signed_feed_round_trips_through_offline_cache_and_rejects_tampering() {
        use artcraft_launcher_core::hosted_catalog::{BUILD_CATALOG_SIG, BUILD_CATALOG_TOML, CATALOG_URL, SIGNATURE_URL};
        let (feed, mut saved) = signed_feed(CATALOG_URL, |url, _| match url {
            CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
            SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
            _ => panic!("unexpected URL {url}"),
        })
        .unwrap();
        assert!(!feed.apps.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        crate::paths::write_atomic(&paths.feed_cache(), &serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(load_feed(&paths), Some(feed));
        saved.catalog.push('\n');
        crate::paths::write_atomic(&paths.feed_cache(), &serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(load_feed(&paths).is_none());
        assert!(signed_feed(CATALOG_URL, |_, _| Ok(None)).is_err());
        assert!(signed_feed(CATALOG_URL, |url, _| Ok((url == CATALOG_URL).then(|| BUILD_CATALOG_TOML.to_vec()))).is_err());
    }

    #[test]
    fn nightly_track_prefers_a_fresh_catalog_answer_without_requesting_github() {
        let github = CountingGitHub::default();
        let shared = shared();
        let photo = CraftApp::by_id("photocraft").unwrap();
        let tag = "v0.24.0-nightly.20261009.1.1";
        let mut feed = feed();
        feed.apps.get_mut(photo.id).unwrap().nightly = Some(artcraft_launcher_core::feed::FeedRelease {
            tag: tag.into(),
            prerelease: true,
            assets: vec![(
                "SHA256SUMS.txt".into(),
                1,
                format!("https://github.com/{}/releases/download/{tag}/SHA256SUMS.txt", photo.repo),
                Some("a".repeat(64)),
            )],
            ..Default::default()
        });
        let (latest, origin, used) = track_answer(photo, &VersionTrack::Nightly, Some(&feed), &github, &shared, false, NOW);
        assert!(matches!(latest, Some(LatestRelease::Found(r)) if r.tag == tag));
        assert_eq!(origin, Origin::ArtCraftApi);
        assert_eq!(used, Some(Source::Feed));
        assert_eq!(github.0.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn signed_catalog_429_stops_retries_and_preserves_backoff_after_restart() {
        use artcraft_launcher_core::hosted_catalog::{BUILD_CATALOG_TOML, CATALOG_URL};
        for throttle_signature in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let paths = Paths::under(dir.path());
            let http = Http::new().unwrap();
            let throttle = Mutex::new(FeedThrottle::load(&paths.feed_throttle(), crate::now()));
            let hits = AtomicUsize::new(0);
            let get = |url: &str, _: usize, _: Option<&str>| {
                hits.fetch_add(1, Ordering::SeqCst);
                if throttle_signature && url == CATALOG_URL {
                    return Ok(http::CatalogFetch::Body { bytes: BUILD_CATALOG_TOML.to_vec(), etag: None });
                }
                Err(FeedError { why: "HTTP 429".into(), throttled: true, retry_after: Some(3600) })
            };
            let ctx = FeedFetchContext { paths: &paths, throttle: &throttle, cached: None, memo: None };
            assert!(matches!(fetch_feed_with_catalog(&http, ctx, CATALOG_URL, FEED_ATTEMPTS, get), FeedFetch::Failed));
            let expected = if throttle_signature { 2 } else { 1 };
            assert_eq!(hits.load(Ordering::SeqCst), expected);
            let restarted = Mutex::new(FeedThrottle::load(&paths.feed_throttle(), crate::now()));
            assert!(restarted.lock().unwrap().wait(crate::now()) >= 3599);
            let ctx = FeedFetchContext { paths: &paths, throttle: &restarted, cached: None, memo: None };
            assert!(matches!(fetch_feed_with_catalog(&http, ctx, CATALOG_URL, FEED_ATTEMPTS, get), FeedFetch::Held));
            assert_eq!(hits.load(Ordering::SeqCst), expected);
        }
    }

    #[test]
    fn feed_check_reuses_prefetched_hosted_catalog_without_duplicate_download() {
        use artcraft_launcher_core::hosted_catalog::{BUILD_CATALOG_SIG, BUILD_CATALOG_TOML, CATALOG_URL, SIGNATURE_URL};
        use std::time::SystemTime;

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let shared = shared();
        let catalog_text = std::str::from_utf8(BUILD_CATALOG_TOML).unwrap();
        let sig_text = std::str::from_utf8(BUILD_CATALOG_SIG).unwrap();
        let payload =
            crate::hosted_catalog::VerifiedCatalogPayload::from_verified_for_test(catalog_text, sig_text, Some("\"cat-v1\"".into()), false).unwrap();

        let hits = AtomicUsize::new(0);
        let (feed, fallback) = feed_and_fallback_with(&http, &paths, CATALOG_URL, &shared, Some(&payload), |_, _, _| {
            hits.fetch_add(1, Ordering::SeqCst);
            Err(FeedError::failed("prefetched catalog must not trigger a duplicate download"))
        });
        assert_eq!(hits.load(Ordering::SeqCst), 0, "matching CATALOG_URL reuses prefetched payload");
        let feed = feed.unwrap();
        assert!(!feed.apps.is_empty());
        assert!(fallback.trust_feed);
        assert!(paths.feed_cache().is_file());

        // Reusing an identical payload when feed.json already matches skips rewriting disk.
        let old_mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        std::fs::File::options().write(true).open(paths.feed_cache()).unwrap().set_modified(old_mtime).unwrap();
        let before_mtime = std::fs::metadata(paths.feed_cache()).unwrap().modified().unwrap();
        let (again, _) = feed_and_fallback_with(&http, &paths, CATALOG_URL, &shared, Some(&payload), |_, _, _| {
            hits.fetch_add(1, Ordering::SeqCst);
            Err(FeedError::failed("unexpected fetch"))
        });
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_eq!(again, Some(feed.clone()));
        assert_eq!(std::fs::metadata(paths.feed_cache()).unwrap().modified().unwrap(), before_mtime, "unchanged feed.json must not rewrite disk");

        // When FEED_URL differs from CATALOG_URL, the prefetched payload is not reused.
        let staging_shared = self::shared();
        let staging_hits = AtomicUsize::new(0);
        let staging_url = "https://staging.example/launcher-catalog.toml";
        let (staging_feed, _) = feed_and_fallback_with(&http, &paths, staging_url, &staging_shared, Some(&payload), |url, _, _| {
            staging_hits.fetch_add(1, Ordering::SeqCst);
            if url == staging_url {
                Ok(http::CatalogFetch::Body { bytes: BUILD_CATALOG_TOML.to_vec(), etag: None })
            } else {
                Ok(http::CatalogFetch::Body { bytes: BUILD_CATALOG_SIG.to_vec(), etag: None })
            }
        });
        assert_eq!(staging_hits.load(Ordering::SeqCst), 2);
        assert_eq!(staging_feed, Some(feed.clone()));

        // When load_once did not produce a payload (failed or skipped on subsequent checks),
        // the feed check fetches normally.
        let later_shared = self::shared();
        let later_hits = AtomicUsize::new(0);
        let (later_feed, _) = feed_and_fallback_with(&http, &paths, CATALOG_URL, &later_shared, None, |url, _, _| {
            later_hits.fetch_add(1, Ordering::SeqCst);
            match url {
                CATALOG_URL => Ok(http::CatalogFetch::Body { bytes: BUILD_CATALOG_TOML.to_vec(), etag: None }),
                SIGNATURE_URL => Ok(http::CatalogFetch::Body { bytes: BUILD_CATALOG_SIG.to_vec(), etag: None }),
                other => Err(FeedError::failed(format!("unexpected {other}"))),
            }
        });
        assert_eq!(later_hits.load(Ordering::SeqCst), 2);
        assert_eq!(later_feed, Some(feed));
    }

    #[test]
    fn signed_feed_reuses_verified_cache_on_not_modified_and_reads_legacy_cache_without_etag() {
        use artcraft_launcher_core::hosted_catalog::{BUILD_CATALOG_SIG, BUILD_CATALOG_TOML, CATALOG_URL, SIGNATURE_URL};
        use std::cell::RefCell;
        use std::time::SystemTime;

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let shared = shared();
        let catalog_text = std::str::from_utf8(BUILD_CATALOG_TOML).unwrap();
        let sig_text = std::str::from_utf8(BUILD_CATALOG_SIG).unwrap();

        // Backward compatibility: legacy feed.json without `etag` deserializes and verifies.
        let legacy_json = serde_json::json!({ "catalog": catalog_text, "signature": sig_text });
        crate::paths::write_atomic(&paths.feed_cache(), &serde_json::to_vec(&legacy_json).unwrap()).unwrap();
        let legacy = load_cached_feed(&paths, Some(&shared)).unwrap();
        assert_eq!(legacy.etag, None);

        // First conditional fetch: no ETag yet -> 200 OK + ETag -> persisted to feed.json.
        let seen = RefCell::new(Vec::<(String, Option<String>)>::new());
        let throttle = Mutex::new(FeedThrottle::new());
        let ctx = FeedFetchContext { paths: &paths, throttle: &throttle, cached: Some(&legacy), memo: Some(&shared.cached_feed) };
        let fetched = fetch_feed_with_catalog(&http, ctx, CATALOG_URL, 1, |url, _, etag| {
            seen.borrow_mut().push((url.to_owned(), etag.map(str::to_owned)));
            match url {
                CATALOG_URL => Ok(http::CatalogFetch::Body { bytes: BUILD_CATALOG_TOML.to_vec(), etag: Some("\"feed-v1\"".into()) }),
                SIGNATURE_URL => Ok(http::CatalogFetch::Body { bytes: BUILD_CATALOG_SIG.to_vec(), etag: None }),
                other => Err(FeedError::failed(format!("unexpected {other}"))),
            }
        });
        let FeedFetch::Answered(expected_feed) = fetched else {
            panic!("expected fresh feed");
        };
        assert_eq!(*seen.borrow(), vec![(CATALOG_URL.to_owned(), None), (SIGNATURE_URL.to_owned(), None)]);

        // Rewind mtime so any disk rewrite would be detected.
        let old_mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        std::fs::File::options().write(true).open(paths.feed_cache()).unwrap().set_modified(old_mtime).unwrap();
        let before_mtime = std::fs::metadata(paths.feed_cache()).unwrap().modified().unwrap();

        // Next check: loads memoized verified cache with ETag, sends If-None-Match, handles 304
        // without downloading .sig or rewriting feed.json.
        seen.borrow_mut().clear();
        let cached = load_cached_feed(&paths, Some(&shared)).unwrap();
        assert_eq!(cached.etag.as_deref(), Some("\"feed-v1\""));
        let throttle = Mutex::new(FeedThrottle::new());
        let ctx = FeedFetchContext { paths: &paths, throttle: &throttle, cached: Some(&cached), memo: Some(&shared.cached_feed) };
        let fetched = fetch_feed_with_catalog(&http, ctx, CATALOG_URL, 1, |url, _, etag| {
            seen.borrow_mut().push((url.to_owned(), etag.map(str::to_owned)));
            assert_eq!(url, CATALOG_URL, "304 Not Modified must not request .sig");
            assert_eq!(etag, Some("\"feed-v1\""));
            Ok(http::CatalogFetch::NotModified)
        });
        assert!(matches!(fetched, FeedFetch::Answered(feed) if feed == expected_feed));
        assert_eq!(seen.borrow().len(), 1);
        assert_eq!(std::fs::metadata(paths.feed_cache()).unwrap().modified().unwrap(), before_mtime, "304 must not rewrite feed.json");

        // Tampered feed.json with an intact ETag must fail verification and never revalidate.
        let tampered = SignedFeedCache { catalog: format!("{catalog_text}\n"), signature: sig_text.into(), etag: Some("\"feed-v1\"".into()) };
        crate::paths::write_atomic(&paths.feed_cache(), &serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert!(load_cached_feed(&paths, Some(&shared)).is_none());
    }

    #[test]
    fn a_429_stops_the_retries_and_holds_off_the_api() {
        let (url, hits) = serve("429 Too Many Requests");
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let throttle = Mutex::new(FeedThrottle::load(&paths.feed_throttle(), crate::now()));
        assert!(matches!(fetch_feed(&http, &paths, &url, &throttle, FEED_ATTEMPTS), FeedFetch::Failed));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        // The next checks (and a relaunch) don't call it at all.
        assert!(matches!(fetch_feed(&http, &paths, &url, &throttle, FEED_ATTEMPTS), FeedFetch::Held));
        let relaunched = Mutex::new(FeedThrottle::load(&paths.feed_throttle(), crate::now()));
        assert!(matches!(fetch_feed(&http, &paths, &url, &relaunched, FEED_ATTEMPTS), FeedFetch::Held));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_failing_api_is_retried_quickly_only_during_the_first_load() {
        let (url, hits) = serve("503 Service Unavailable");
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let throttle = Mutex::new(FeedThrottle::new());
        // First load: three tries, a couple of seconds apart.
        assert!(matches!(fetch_feed(&http, &paths, &url, &throttle, FEED_ATTEMPTS), FeedFetch::Failed));
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        // Once the server has answered, never more than one a minute.
        throttle.lock().unwrap().finished(Outcome::Answered, crate::now(), 0.0);
        assert!(matches!(fetch_feed(&http, &paths, &url, &throttle, FEED_ATTEMPTS), FeedFetch::Held));
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    const NOW: i64 = 1_791_500_000;
    /// The steady state: everything has loaded and the feed is answering.
    const LOADED: Fallback = Fallback { trust_feed: true, github_every: GITHUB_FALLBACK_EVERY };

    fn feed() -> Feed {
        Feed::parse(
            r#"{"release_info": {"apps": {
            "photocraft": {"repo": "storytold/photocraft", "latest_release": {"tag": "v0.6.0"}, "app_last_fetched": "2026-10-09T13:00:00Z"}
        }}}"#,
        )
        .unwrap()
    }

    #[test]
    fn the_limit_notice_shows_only_while_details_are_missing() {
        let until = Some(NOW + 31 * 60);
        // GitHub said no earlier, but the feed has since answered every app: nothing to warn about.
        assert_eq!(limit_notice(Source::Feed, until), None);
        assert_eq!(limit_notice(Source::GitHubApi, until), None);
        // Some apps came from the release pages or saved answers: say when the rest returns.
        assert_eq!(limit_notice(Source::GitHubPages, until), until);
        assert_eq!(limit_notice(Source::Cache, until), until);
        assert_eq!(limit_notice(Source::Cache, None), None);
    }

    #[test]
    fn the_first_poll_tries_once_and_falls_back_at_once() {
        // Nothing has ever loaded and the feed didn't answer: GitHub, freely.
        let f = decide_fallback(false, false, true, 1, None, NOW);
        assert_eq!(f, Fallback { trust_feed: false, github_every: EARLY_GITHUB_EVERY });
        // The feed answered: trust it.
        assert!(decide_fallback(true, false, true, 0, Some(NOW), NOW).trust_feed);
    }

    #[test]
    fn before_everything_loads_github_is_asked_more_eagerly() {
        // A saved feed but not everything loaded yet, and the feed isn't answering.
        let f = decide_fallback(false, false, false, 1, None, NOW);
        assert_eq!(f, Fallback { trust_feed: false, github_every: EARLY_GITHUB_EVERY });
    }

    #[test]
    fn after_loading_github_waits_for_a_serious_feed_failure() {
        // A blip or two: keep showing the feed's last answer.
        for failures in 1..SERIOUS_FEED_FAILURES {
            let f = decide_fallback(false, true, false, failures, Some(NOW - 10 * 60), NOW);
            assert_eq!(f, Fallback { trust_feed: true, github_every: GITHUB_FALLBACK_EVERY }, "{failures}");
        }
        // Several checks in a row, but it answered recently: still trusted.
        assert!(decide_fallback(false, true, false, SERIOUS_FEED_FAILURES, Some(NOW - 20 * 60), NOW).trust_feed);
        // Several checks in a row and an hour without an answer: GitHub takes over, hourly.
        let f = decide_fallback(false, true, false, SERIOUS_FEED_FAILURES, Some(NOW - SERIOUS_FEED_OUTAGE), NOW);
        assert_eq!(f, Fallback { trust_feed: false, github_every: GITHUB_FALLBACK_EVERY });
    }

    #[test]
    fn a_local_mirror_answers_for_every_app_on_its_own() {
        let photo = CraftApp::by_id("photocraft").unwrap();
        let word = CraftApp::by_id("wordcraft").unwrap();
        let feed = feed().with_mirror("http://127.0.0.1:8787/");
        // Listed: found, even long after the sync.
        let (latest, _, _) = mirror_latest(photo, Some(&feed), NOW + 30 * 86_400);
        assert!(matches!(latest, Some(LatestRelease::Found(ref r)) if r.tag == "v0.6.0"));
        // Not listed: no release (rather than asking GitHub).
        assert!(matches!(mirror_latest(word, Some(&feed), NOW).0, Some(LatestRelease::None)));
        // Not running: says so.
        assert!(matches!(mirror_latest(photo, None, NOW).0, Some(LatestRelease::Failed(_))));
        assert!(is_loopback("http://localhost:8787/") && is_loopback("http://[::1]:8787/"));
        assert!(!is_loopback("http://192.168.1.2:8787/") && !is_loopback("http://localhost.evil.example/"));
        assert!(!is_loopback("http://127.0.0.1:1@evil.example/") && !is_loopback("http://127.0.0.1:8787@evil.example:80/"));
        assert!(!is_loopback("http://127.0.0.1/") && !is_loopback("http://127.0.0.1:x/") && !is_loopback("https://127.0.0.1:8787/"));
        assert!(is_loopback("http://127.0.0.1:8787") && is_loopback("http://127.0.0.1:8787/release_info.json"));
    }

    #[test]
    fn github_is_only_the_fallback_and_is_asked_rarely() {
        let github = CountingGitHub::default();
        let shared = shared();
        let photo = CraftApp::by_id("photocraft").unwrap();
        let word = CraftApp::by_id("wordcraft").unwrap();
        let feed = feed();

        // The feed vouches for PhotoCraft: GitHub isn't asked.
        let (latest, _, used) = latest_for(photo, Some(&feed), LOADED, &github, &shared, false, false, NOW);
        assert!(matches!(latest, Some(LatestRelease::Found(ref r)) if r.tag == "v0.6.0"));
        assert_eq!(used, Some(Source::Feed));
        assert_eq!(github.0.load(Ordering::SeqCst), 0);

        // The feed doesn't list WordCraft: GitHub is asked once…
        let (_, _, used) = latest_for(word, Some(&feed), LOADED, &github, &shared, false, false, NOW);
        assert_eq!(used, Some(Source::GitHubApi));
        assert_eq!(github.0.load(Ordering::SeqCst), 1);
        // …not again within the hour…
        let (_, _, used) = latest_for(word, Some(&feed), LOADED, &github, &shared, false, false, NOW + 30 * 60);
        assert_eq!(used, None);
        assert_eq!(github.0.load(Ordering::SeqCst), 1);
        // …but Refresh asks right away, and an hour later it's due again.
        latest_for(word, Some(&feed), LOADED, &github, &shared, false, true, NOW + 31 * 60);
        assert_eq!(github.0.load(Ordering::SeqCst), 2);
        latest_for(word, Some(&feed), LOADED, &github, &shared, false, false, NOW + 31 * 60 + GITHUB_FALLBACK_EVERY);
        assert_eq!(github.0.load(Ordering::SeqCst), 3);

        // No feed answer at all (server down): GitHub, still rate-limited per app.
        let (_, _, used) = latest_for(photo, None, LOADED, &github, &shared, false, false, NOW);
        assert_eq!(used, Some(Source::GitHubApi));
        assert_eq!(github.0.load(Ordering::SeqCst), 4);

        // A feed entry more than a day old doesn't count.
        let fresh_shared = super::tests::shared();
        let (_, _, used) = latest_for(photo, Some(&feed), LOADED, &github, &fresh_shared, false, false, NOW + 2 * 86_400);
        assert_eq!(used, Some(Source::GitHubApi));
    }

    /// With pre-releases on, GitHub is asked at the fallback's pace, not on every check (#713),
    /// and between its asks a newer stable release from the feed replaces an older saved RC.
    #[test]
    fn with_pre_releases_github_keeps_to_its_pace_and_the_feed_fills_in_newer_stables() {
        /// GitHub, counting asks, whose last answer for the app is `saved`.
        struct SavedRc(AtomicUsize, Mutex<Option<&'static str>>);
        impl ReleaseSource for SavedRc {
            fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
                self.0.fetch_add(1, Ordering::SeqCst);
                Answer { latest: self.cached(_query, true).unwrap_or(LatestRelease::None), source: Source::GitHubApi }
            }
            fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
                let tag = (*self.1.lock().unwrap())?;
                Some(LatestRelease::Found(Release { tag: tag.into(), version: version::parse(tag), ..Default::default() }))
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
        }
        let photo = CraftApp::by_id("photocraft").unwrap();
        let (feed, shared) = (feed(), shared());
        let pre = Fallback { trust_feed: false, ..LOADED };
        let github = SavedRc(AtomicUsize::new(0), Mutex::new(Some("v0.6.0-rc.1")));
        let tag = |answer: Option<LatestRelease>| match answer {
            Some(LatestRelease::Found(r)) => r.tag,
            other => panic!("{other:?}"),
        };

        let (latest, _, used) = latest_for(photo, Some(&feed), pre, &github, &shared, true, false, NOW);
        assert_eq!((tag(latest), used), ("v0.6.0-rc.1".to_string(), Some(Source::GitHubApi)), "the first check asks GitHub");
        // Within the hour GitHub isn't asked again, and the feed's newer stable v0.6.0 wins.
        let (latest, _, used) = latest_for(photo, Some(&feed), pre, &github, &shared, true, false, NOW + 30 * 60);
        assert_eq!((tag(latest), used), ("v0.6.0".to_string(), Some(Source::Feed)));
        // A saved RC newer than the feed's stable stays.
        *github.1.lock().unwrap() = Some("v0.7.0-rc.1");
        let (latest, _, used) = latest_for(photo, Some(&feed), pre, &github, &shared, true, false, NOW + 40 * 60);
        assert_eq!((tag(latest), used), ("v0.7.0-rc.1".to_string(), None));
        assert_eq!(github.0.load(Ordering::SeqCst), 1, "one GitHub ask in the hour");
        latest_for(photo, Some(&feed), pre, &github, &shared, true, false, NOW + GITHUB_FALLBACK_EVERY);
        assert_eq!(github.0.load(Ordering::SeqCst), 2, "due again after an hour");
        // Nothing saved from GitHub for this track (pre-releases just turned on): the feed's stable.
        *github.1.lock().unwrap() = None;
        let (latest, _, used) = latest_for(photo, Some(&feed), pre, &github, &shared, true, false, NOW + GITHUB_FALLBACK_EVERY + 10 * 60);
        assert_eq!((tag(latest), used), ("v0.6.0".to_string(), Some(Source::Feed)));
    }

    /// GitHub, counting asks, with nothing saved.
    struct CountedAsks(AtomicUsize);
    impl ReleaseSource for CountedAsks {
        fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
            self.0.fetch_add(1, Ordering::SeqCst);
            Answer { latest: LatestRelease::None, source: Source::GitHubApi }
        }
        fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
            None
        }
        fn rate_limited_until(&self) -> Option<i64> {
            None
        }
        fn save(&self) {}
    }

    /// The plan for a check with pre-releases on keeps GitHub to the feed's hourly pace once
    /// everything has loaded: checks every 12 minutes ask about an app once in the hour (#713).
    #[test]
    fn with_pre_releases_the_check_plan_keeps_github_to_the_hourly_pace() {
        let photo = CraftApp::by_id("photocraft").unwrap();
        let (feed, plan) = remote_plan(true, (Some(feed()), LOADED));
        assert!(!plan.trust_feed, "the feed can't settle a beta or RC");
        let (github, shared) = (CountedAsks(AtomicUsize::new(0)), shared());
        for minutes in [0, 12, 24, 36, 48] {
            latest_for(photo, feed.as_ref(), plan, &github, &shared, true, false, NOW + minutes * 60);
        }
        assert_eq!(github.0.load(Ordering::SeqCst), 1, "a check every 12 minutes asks once in the hour");
        latest_for(photo, feed.as_ref(), plan, &github, &shared, true, false, NOW + GITHUB_FALLBACK_EVERY);
        assert_eq!(github.0.load(Ordering::SeqCst), 2, "due again after an hour");
    }

    #[test]
    fn signed_channel_aware_plan_uses_rc_and_keeps_it_on_github_failure() {
        let photo = CraftApp::by_id("photocraft").unwrap();
        let catalog = Feed::parse_catalog_toml(
            r#"generated_at = "2026-10-09T13:00:00Z"
[[apps]]
id = "photocraft"
repo = "storytold/photocraft"
[apps.releases.stable]
tag = "v0.23.1"
[apps.releases.prerelease]
tag = "v0.24.0-rc.1"
prerelease = true
"#,
        )
        .unwrap();
        let (feed, plan) = remote_plan(true, (Some(catalog), LOADED));
        assert!(plan.trust_feed);
        let github = CountingGitHub::default();
        let (latest, _, used) = latest_for(photo, feed.as_ref(), plan, &github, &shared(), true, false, NOW);
        assert!(matches!(latest, Some(LatestRelease::Found(r)) if r.tag == "v0.24.0-rc.1"));
        assert_eq!(used, Some(Source::Feed));
        assert_eq!(github.0.load(Ordering::SeqCst), 0);
        let unavailable = Some(LatestRelease::Failed("offline".into()));
        assert_eq!(feed_if_newer(feed.as_ref(), photo, true, NOW, unavailable.as_ref()).unwrap().tag, "v0.24.0-rc.1");
        assert_eq!(feed_if_newer(feed.as_ref(), photo, false, NOW, unavailable.as_ref()).unwrap().tag, "v0.23.1");
    }

    /// Asking GitHub with pre-releases off doesn't stand in for asking with them on: turning them
    /// on asks again at once, not after the hour.
    #[test]
    fn turning_pre_releases_on_asks_github_again_within_the_hour() {
        let photo = CraftApp::by_id("photocraft").unwrap();
        let (feed, shared) = (feed(), shared());
        let plan = Fallback { trust_feed: false, ..LOADED };
        let github = CountedAsks(AtomicUsize::new(0));
        latest_for(photo, Some(&feed), plan, &github, &shared, false, false, NOW);
        latest_for(photo, Some(&feed), plan, &github, &shared, true, false, NOW + 10 * 60);
        assert_eq!(github.0.load(Ordering::SeqCst), 2, "pre-releases on is its own question");
        latest_for(photo, Some(&feed), plan, &github, &shared, true, false, NOW + 20 * 60);
        latest_for(photo, Some(&feed), plan, &github, &shared, false, false, NOW + 30 * 60);
        assert_eq!(github.0.load(Ordering::SeqCst), 2, "each setting keeps its own hourly pace");
    }

    /// A forced check right after an automatic one (the one at launch) still asks GitHub; only
    /// pressing it again within two minutes of a forced one reuses that one's answers (#713).
    #[test]
    fn only_a_recent_forced_check_makes_a_forced_check_reuse_answers() {
        let shared = shared();
        *shared.last_check.lock().unwrap() = Some(NOW - 30);
        assert!(shared.forced_now(true, NOW), "an automatic check doesn't stand in for a forced one");
        assert!(!shared.forced_now(true, NOW + 60), "pressed again at once: reused");
        assert!(!shared.forced_now(false, NOW + 61));
        assert!(shared.forced_now(true, NOW + FORCED_REUSE), "asks again after the window");
    }

    /// An app following the nightly is asked about at most every three hours, the saved version
    /// list answering in between, unless the user presses check (#713).
    #[test]
    fn the_nightly_track_is_asked_about_every_three_hours() {
        #[derive(Default)]
        struct Lists(AtomicUsize);
        impl ReleaseSource for Lists {
            fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
                Answer { latest: LatestRelease::None, source: Source::GitHubApi }
            }
            fn versions(&self, _query: &ReleaseQuery) -> Result<Vec<Release>, String> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            }
            fn saved_choice(&self, _query: &ReleaseQuery, _track: &VersionTrack) -> Option<LatestRelease> {
                Some(LatestRelease::None)
            }
            fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
                None
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
        }
        let (github, shared) = (Lists::default(), shared());
        let word = CraftApp::by_id("wordcraft").unwrap();
        let asked = |at: i64, force: bool| {
            track_answer(word, &VersionTrack::Nightly, None, &github, &shared, force, at);
            github.0.load(Ordering::SeqCst)
        };
        assert_eq!(asked(NOW, false), 1);
        assert_eq!(asked(NOW + 60 * 60, false), 1, "the saved list answers within the three hours");
        assert_eq!(asked(NOW + NIGHTLY_TRACK_EVERY, false), 2);
        assert_eq!(asked(NOW + NIGHTLY_TRACK_EVERY + 60, true), 3, "a pressed check asks at once");
    }

    /// A pressed check on the Nightly track asks GitHub now, past a version list saved a minute
    /// ago; without it, that list stands in (#713). The budget of 0 refuses any request, so a
    /// failure here means GitHub was asked.
    #[test]
    fn a_pressed_nightly_check_asks_github_past_a_recent_saved_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("releases.json");
        let word = CraftApp::by_id("wordcraft").unwrap();
        let list = vec![Release { tag: "nightly-2026-11-23".into(), prerelease: true, ..Default::default() }];
        let cache = serde_json::json!({ "entries": {}, "versions": { word.repo: [crate::now() - 60, list] } });
        std::fs::write(&path, serde_json::to_vec(&cache).unwrap()).unwrap();
        let http = Http::new().unwrap().with_budget(crate::github_budget::GitHubBudget::in_memory(0)).without_token();
        let source = crate::source::GitHubSource::new(http, path);
        let shared = shared();
        let (latest, _, used) = track_answer(word, &VersionTrack::Nightly, None, &source, &shared, false, NOW);
        assert!(matches!(latest, Some(LatestRelease::Failed(_))), "a first due check asked GitHub: {latest:?}");
        assert_eq!(used, Some(Source::GitHubApi));
        let (latest, _, _) = track_answer(word, &VersionTrack::Nightly, None, &source, &shared, false, NOW + 60);
        assert!(!matches!(latest, Some(LatestRelease::Failed(_))), "the recent list stands in within the three hours: {latest:?}");
        let (latest, _, used) = track_answer(word, &VersionTrack::Nightly, None, &source, &shared, true, NOW + 120);
        assert!(matches!(latest, Some(LatestRelease::Failed(_))), "a pressed check asked GitHub: {latest:?}");
        assert_eq!(used, Some(Source::GitHubApi));
    }

    /// A due Nightly check asks GitHub even if Choose version saved a list a moment ago, so that
    /// list cannot stand in for the next three hours (#713).
    #[test]
    fn a_due_nightly_check_asks_github_past_a_recent_version_list() {
        #[derive(Default)]
        struct Lists(Mutex<Vec<Option<i64>>>);
        impl ReleaseSource for Lists {
            fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
                Answer { latest: LatestRelease::None, source: Source::GitHubApi }
            }
            fn versions(&self, query: &ReleaseQuery) -> Result<Vec<Release>, String> {
                self.versions_within(query, crate::source::VERSIONS_FRESH)
            }
            fn versions_within(&self, _query: &ReleaseQuery, max_age: i64) -> Result<Vec<Release>, String> {
                self.0.lock().unwrap().push(Some(max_age));
                Ok(Vec::new())
            }
            fn saved_choice(&self, _query: &ReleaseQuery, _track: &VersionTrack) -> Option<LatestRelease> {
                Some(LatestRelease::Found(Release { tag: "nightly-old".into(), ..Default::default() }))
            }
            fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
                None
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
        }
        let (github, shared) = (Lists::default(), shared());
        let word = CraftApp::by_id("wordcraft").unwrap();
        track_answer(word, &VersionTrack::Nightly, None, &github, &shared, false, NOW);
        assert_eq!(*github.0.lock().unwrap(), vec![Some(0)], "a due check asks GitHub even if a list was just saved");
        track_answer(word, &VersionTrack::Nightly, None, &github, &shared, false, NOW + 60);
        assert_eq!(github.0.lock().unwrap().len(), 1, "within the three hours the saved choice stands in");
        track_answer(word, &VersionTrack::Nightly, None, &github, &shared, false, NOW + NIGHTLY_TRACK_EVERY);
        assert_eq!(*github.0.lock().unwrap(), vec![Some(0), Some(0)]);
    }

    /// The stable and Nightly tracks keep separate records of when GitHub was asked: asking about
    /// an app's stable release doesn't put off asking about its nightly after a track switch.
    #[test]
    fn the_stable_and_nightly_tracks_keep_their_own_github_pace() {
        #[derive(Default)]
        struct Lists(AtomicUsize);
        impl ReleaseSource for Lists {
            fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
                Answer { latest: LatestRelease::None, source: Source::GitHubApi }
            }
            fn versions(&self, _query: &ReleaseQuery) -> Result<Vec<Release>, String> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            }
            fn saved_choice(&self, _query: &ReleaseQuery, _track: &VersionTrack) -> Option<LatestRelease> {
                Some(LatestRelease::None)
            }
            fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
                None
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
        }
        let (github, shared) = (Lists::default(), shared());
        let word = CraftApp::by_id("wordcraft").unwrap();
        latest_for(word, None, Fallback { trust_feed: false, ..LOADED }, &github, &shared, false, false, NOW);
        track_answer(word, &VersionTrack::Nightly, None, &github, &shared, false, NOW + 60);
        assert_eq!(github.0.load(Ordering::SeqCst), 1, "the nightly is asked about though the stable track just was");
    }

    /// Opening Choose version asks for a list saved more than 15 minutes ago again, though the
    /// background tracks let one stand for an hour (#713).
    #[test]
    fn choose_version_asks_for_a_list_older_than_a_quarter_hour() {
        struct Ages(Mutex<Vec<Option<i64>>>);
        impl ReleaseSource for Ages {
            fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
                Answer { latest: LatestRelease::None, source: Source::GitHubApi }
            }
            fn versions(&self, _query: &ReleaseQuery) -> Result<Vec<Release>, String> {
                self.0.lock().unwrap().push(None);
                Ok(Vec::new())
            }
            fn versions_within(&self, _query: &ReleaseQuery, max_age: i64) -> Result<Vec<Release>, String> {
                self.0.lock().unwrap().push(Some(max_age));
                Ok(Vec::new())
            }
            fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
                None
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
        }
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let ages = Arc::new(Ages(Mutex::new(Vec::new())));
        let mut backend = backend(dir.path(), platform, Some(ages.clone()));
        backend.send(Command::ListVersions { app: "wordcraft".into() });
        let started = Instant::now();
        while !backend.poll().iter().any(|e| matches!(e, Event::Versions { .. })) {
            assert!(started.elapsed() < Duration::from_secs(20), "no version list");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*ages.0.lock().unwrap(), vec![Some(crate::source::CHOOSER_FRESH)]);
    }

    /// A reused forced check still asks as the user, so the budget doesn't hold it back as a
    /// background request for an app that isn't installed.
    #[test]
    fn a_reused_forced_check_keeps_the_users_priority() {
        let shared = shared();
        assert_eq!(github_priority(CraftApp::by_id("photocraft").unwrap(), &VersionTrack::Stable, &shared, false), Priority::NotInstalled);
        shared.reusing_forced.store(true, Ordering::SeqCst);
        assert_eq!(github_priority(CraftApp::by_id("photocraft").unwrap(), &VersionTrack::Stable, &shared, false), Priority::User);
    }

    /// With pre-releases on, GitHub's turn refused (by the budget, say) with nothing saved leaves
    /// the feed's stable release standing, not an error.
    #[test]
    fn a_refused_github_turn_falls_back_to_the_feeds_release() {
        struct Refused;
        impl ReleaseSource for Refused {
            fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
                Answer { latest: LatestRelease::Failed("held back".into()), source: Source::GitHubApi }
            }
            fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
                None
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
        }
        let photo = CraftApp::by_id("photocraft").unwrap();
        let plan = remote_plan(true, (None, LOADED)).1;
        let (latest, _, used) = latest_for(photo, Some(&feed()), plan, &Refused, &shared(), true, false, NOW);
        assert!(matches!(latest, Some(LatestRelease::Found(ref r)) if r.tag == "v0.6.0"), "{latest:?}");
        assert_eq!(used, Some(Source::Feed));
    }

    /// A check reusing a forced one's answers, or a GitHub turn that fell back to a saved
    /// release, keeps the feed's stable release when it is newer than what GitHub had saved.
    #[test]
    fn an_older_saved_github_answer_doesnt_hide_the_feeds_newer_release() {
        /// GitHub answering only from the release it saved, `self.0`.
        struct Saved(&'static str);
        impl Saved {
            fn saved(&self) -> LatestRelease {
                LatestRelease::Found(Release { tag: format!("v{}", self.0), version: version::parse(self.0), ..Release::default() })
            }
        }
        impl ReleaseSource for Saved {
            fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
                Answer { latest: self.saved(), source: Source::Cache }
            }
            fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
                Some(self.saved())
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
            fn newest_tag(&self, _repo: &str) -> Option<String> {
                Some("v0.8.0".into())
            }
        }
        let photo = CraftApp::by_id("photocraft").unwrap();
        let tag = |latest: Option<LatestRelease>| match latest {
            Some(LatestRelease::Found(r)) => r.tag,
            other => format!("{other:?}"),
        };
        // Reusing a forced check: the feed's v0.6.0 is newer than the saved v0.5.0.
        let reusing = shared();
        reusing.github_asked.lock().unwrap().insert(asked_key(photo, false), NOW - 60);
        reusing.reusing_forced.store(true, Ordering::SeqCst);
        assert_eq!(tag(latest_for(photo, Some(&feed()), LOADED, &Saved("0.5.0"), &reusing, false, false, NOW).0), "v0.6.0");
        // A refused turn answered from a saved RC older than the feed's release.
        let plan = remote_plan(true, (None, LOADED)).1;
        let (latest, _, used) = latest_for(photo, Some(&feed()), plan, &Saved("0.6.0-rc.1"), &shared(), true, false, NOW);
        assert_eq!((tag(latest), used), ("v0.6.0".to_string(), Some(Source::Feed)));
        // A saved RC newer than the feed's release stands.
        let (latest, _, _) = latest_for(photo, Some(&feed()), plan, &Saved("0.7.0-rc.1"), &shared(), true, false, NOW);
        assert_eq!(tag(latest), "v0.7.0-rc.1");
    }

    /// A check pressed again within the reuse window keeps the newer release the forced check
    /// found on GitHub, rather than the feed's older one.
    #[test]
    fn a_reused_forced_check_keeps_githubs_newer_answer_over_the_feed() {
        struct Saved;
        impl ReleaseSource for Saved {
            fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
                panic!("a reused check doesn't ask the API again")
            }
            fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
                Some(LatestRelease::Found(Release { tag: "v0.7.0".into(), version: version::parse("0.7.0"), ..Release::default() }))
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
            fn newest_tag(&self, _repo: &str) -> Option<String> {
                Some("v0.7.0".into())
            }
        }
        let photo = CraftApp::by_id("photocraft").unwrap();
        let shared = shared();
        // The forced check a minute ago asked GitHub; this press reuses it.
        shared.github_asked.lock().unwrap().insert(asked_key(photo, false), NOW - 60);
        shared.reusing_forced.store(true, Ordering::SeqCst);
        let (latest, _, _) = latest_for(photo, Some(&feed()), LOADED, &Saved, &shared, false, false, NOW);
        assert!(matches!(latest, Some(LatestRelease::Found(ref r)) if r.tag == "v0.7.0"), "{latest:?}");
    }

    /// A whole check, not only `latest_for`, looks past the signed catalog saved on disk when the
    /// user pressed Refresh and GitHub names something newer (#91).
    #[test]
    fn a_forced_sweep_looks_past_the_saved_signed_catalog() {
        use artcraft_launcher_core::hosted_catalog::{BUILD_CATALOG_SIG, BUILD_CATALOG_TOML};
        struct Ahead(AtomicUsize);
        impl ReleaseSource for Ahead {
            fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
                self.0.fetch_add(1, Ordering::SeqCst);
                let found = Release { tag: "v9999.0.0".into(), version: version::parse("9999.0.0"), ..Release::default() };
                Answer { latest: LatestRelease::Found(found), source: Source::GitHubApi }
            }
            fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
                None
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
            fn newest_tag(&self, _repo: &str) -> Option<String> {
                Some("v9999.0.0".into())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
        let saved = SignedFeedCache { catalog: text(BUILD_CATALOG_TOML), signature: text(BUILD_CATALOG_SIG), etag: None };
        crate::paths::write_atomic(&paths.feed_cache(), &serde_json::to_vec(&saved).unwrap()).unwrap();
        let feed = load_feed(&paths).unwrap();
        let now = feed.last_fetched.unwrap();
        let app = CraftApp::by_id("photocraft").unwrap();
        assert!(matches!(feed.answer(app, now), FeedAnswer::Fresh(Some(_))), "the saved catalog vouches for a release");

        let asked = |force| {
            let github = Arc::new(Ahead(AtomicUsize::new(0)));
            let source: Arc<dyn ReleaseSource> = github.clone();
            let options = BackendOptions::default();
            sweep(&Mutex::new(vec![app]), &None, Some(&feed), LOADED, &source, &Arc::new(shared()), &paths, (None, &options), force, now, None);
            github.0.load(Ordering::SeqCst)
        };
        assert_eq!(asked(false), 0, "an automatic check takes the fresh catalog's answer");
        assert!(asked(true) > 0, "Refresh asks GitHub for the newer release");
    }

    /// Refresh looks past a feed that is behind GitHub (#91).
    #[test]
    fn refresh_asks_github_when_its_redirect_names_a_newer_release_than_the_feed() {
        /// GitHub, whose quota-free redirect names `newest`.
        struct Ahead {
            newest: Option<&'static str>,
            asked: AtomicUsize,
        }
        impl ReleaseSource for Ahead {
            fn latest(&self, _query: &ReleaseQuery, _pre: bool) -> Answer {
                self.asked.fetch_add(1, Ordering::SeqCst);
                let found = Release { tag: "v0.7.0".into(), version: version::parse("0.7.0"), ..Release::default() };
                Answer { latest: LatestRelease::Found(found), source: Source::GitHubApi }
            }
            fn cached(&self, _query: &ReleaseQuery, _pre: bool) -> Option<LatestRelease> {
                None
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
            fn newest_tag(&self, _repo: &str) -> Option<String> {
                self.newest.map(str::to_string)
            }
        }
        let photo = CraftApp::by_id("photocraft").unwrap();
        let feed = feed(); // vouches for PhotoCraft v0.6.0
        let github = |newest| Ahead { newest, asked: AtomicUsize::new(0) };

        // GitHub names the release the feed has: Refresh takes the feed's answer, asking nothing more.
        let same = github(Some("v0.6.0"));
        let (latest, _, used) = latest_for(photo, Some(&feed), LOADED, &same, &shared(), false, true, NOW);
        assert!(matches!(latest, Some(LatestRelease::Found(ref r)) if r.tag == "v0.6.0"));
        assert_eq!((used, same.asked.load(Ordering::SeqCst)), (Some(Source::Feed), 0));

        // GitHub names a newer one: Refresh asks GitHub for it.
        let ahead = github(Some("v0.7.0"));
        let (latest, _, used) = latest_for(photo, Some(&feed), LOADED, &ahead, &shared(), false, true, NOW);
        assert!(matches!(latest, Some(LatestRelease::Found(ref r)) if r.tag == "v0.7.0"), "{latest:?}");
        assert_eq!((used, ahead.asked.load(Ordering::SeqCst)), (Some(Source::GitHubApi), 1));

        // An automatic check never probes: the feed stands, as does a Refresh when the redirect
        // can't be read, or names something older.
        let (_, _, used) = latest_for(photo, Some(&feed), LOADED, &ahead, &shared(), false, false, NOW);
        assert_eq!((used, ahead.asked.load(Ordering::SeqCst)), (Some(Source::Feed), 1));
        for newest in [None, Some("v0.5.9"), Some("not a version")] {
            let github = github(newest);
            let (_, _, used) = latest_for(photo, Some(&feed), LOADED, &github, &shared(), false, true, NOW);
            assert_eq!((used, github.asked.load(Ordering::SeqCst)), (Some(Source::Feed), 0), "{newest:?}");
        }
    }

    const APP: &str = "photocraft";

    #[test]
    fn a_detection_is_dropped_once_the_apps_record_changed_under_it() {
        let root = tempfile::tempdir().unwrap();
        let backend = backend(root.path(), Platform { os: Os::Windows, arch: Arch::X64 }, None);
        let app = CraftApp::by_id(APP).unwrap();
        // What a detection reads before it looks for the app.
        let revision = backend.shared.job_revision(APP);
        let read = backend.shared.manifest.lock().unwrap().apps.get(APP).cloned();
        assert!(!overtaken(&backend.shared, APP, revision, read.as_ref()), "with nothing changed, what it finds is published");
        // A move switches the record while the detection is still looking at the old copy.
        let moved = crate::manifest::Record {
            version: "0.4.0".into(),
            kind: PackageKind::PortableZip,
            path: root.path().join("moved").join("photocraft.exe"),
            installed_at: 1,
            files: vec![],
            needs_root: false,
        };
        commit_record(app, &backend.shared, &backend.paths, &moved).unwrap();
        assert!(overtaken(&backend.shared, APP, revision, read.as_ref()), "the old copy's answer must not follow the move's");
    }

    /// An update that took a portable copy's program away and could not put it back leaves a
    /// record that holds nothing. The folder still has the app's files, so it stays refused,
    /// after the launcher starts again too. The mark is saved before the update starts, and an
    /// update that cannot save it does not start. A copy whose program was already gone was
    /// removed by the person, and holds nothing.
    #[test]
    fn a_folder_an_update_left_without_its_program_still_takes_no_other_app() {
        let root = tempfile::tempdir().unwrap();
        let backend = backend(root.path(), Platform { os: Os::Windows, arch: Arch::X64 }, None);
        let (shared, paths) = (&backend.shared, &backend.paths);
        let own = root.path().join("apps").join("photocraft");
        std::fs::create_dir_all(own.join("data")).unwrap();
        let record = crate::manifest::Record {
            version: "0.4.0".into(),
            kind: PackageKind::PortableZip,
            path: own.join("photocraft.exe"),
            installed_at: 1,
            files: vec![],
            needs_root: false,
        };
        let inside = own.join("data");
        let taken = || {
            let restarted = Manifest::load(&paths.manifest());
            crate::relocate::taken(&restarted, "filmcraft", &inside, |_, record| record.path.is_file())
        };
        assert_eq!(guard_folder(shared, paths, Some(&record)), Ok(None), "the program was gone before the update");
        assert_eq!(taken(), None);

        // The update takes the program away and cannot put it back.
        std::fs::write(&record.path, b"program").unwrap();
        let guard = guard_folder(shared, paths, Some(&record)).unwrap().unwrap();
        std::fs::remove_file(&record.path).unwrap();
        settle_guard(shared, paths, &record.path, guard);
        assert_eq!(taken(), Some(crate::relocate::Taken::Kept));

        // An update that put the old program back leaves the folder to its record.
        std::fs::write(&record.path, b"program").unwrap();
        settle_guard(shared, paths, &record.path, guard);
        assert!(Manifest::load(&paths.manifest()).kept.is_empty() && shared.manifest.lock().unwrap().kept.is_empty());

        // The record cannot be saved: the update is refused while the copy is whole.
        std::fs::remove_file(paths.manifest()).unwrap();
        std::fs::create_dir(paths.manifest()).unwrap();
        assert!(guard_folder(shared, paths, Some(&record)).is_err());
        assert!(record.path.is_file());
    }

    /// #2002: a record whose program is gone holds no folder, so another app can have moved into
    /// it. Installing the first app again would put the other one inside its own folder.
    #[test]
    fn an_app_is_not_installed_again_around_another_one() {
        let root = tempfile::tempdir().unwrap();
        let platform = Platform { os: Os::Windows, arch: Arch::X64 };
        let backend = backend(root.path(), platform, None);
        let (shared, paths) = (&backend.shared, &backend.paths);
        let mut release = stable("0.5.0");
        release.assets.iter_mut().for_each(|asset| asset.sha256 = Some("0".repeat(64)));
        shared.latest.lock().unwrap().insert(APP.into(), release);
        let own = root.path().join("apps").join(APP);
        let record = crate::manifest::Record {
            version: "0.4.0".into(),
            kind: PackageKind::PortableZip,
            path: own.join("photocraft.exe"),
            installed_at: 1,
            files: vec![],
            needs_root: false,
        };
        let film = crate::manifest::Record { path: own.join("FilmCraft").join("filmcraft.exe"), ..record.clone() };
        std::fs::create_dir_all(film.path.parent().unwrap()).unwrap();
        std::fs::write(&film.path, b"program").unwrap();
        {
            let mut manifest = shared.manifest.lock().unwrap();
            manifest.apps.extend([(APP.to_string(), record.clone()), ("filmcraft".to_string(), film.clone())]);
            // As an update that couldn't put the program back leaves it: that keeps other apps
            // out, not the repair.
            crate::relocate::keep(&mut manifest, &own);
        }
        // Found before its program went.
        let found = copy_of("0.4.0", InstallSource::Launcher, record.path.to_str().unwrap());
        // Cancelled beforehand, so an install that is let through stops before it downloads.
        let stop = Stop::default();
        stop.cancel();
        let (app, options, http) = (CraftApp::by_id(APP).unwrap(), BackendOptions::default(), Http::new().unwrap());
        let install = |existing| {
            let (http, platform, record) = (Some(&http), Some(platform), Some(&record));
            run_install(app, shared, paths, http, platform, &options, existing, record, &stop, None, None, None, None, None, None).unwrap_err()
        };
        // An update takes a format this machine installs, so only Windows has the second case.
        let cases = if cfg!(windows) { 2 } else { 1 };
        for existing in [None, Some(&found)].into_iter().take(cases) {
            let refused = install(existing);
            assert!(refused.contains("FilmCraft"), "{refused}");
        }
        std::fs::remove_file(&film.path).unwrap();
        assert_eq!(install(None), artcraft_launcher_core::protocol::CANCELLED, "with the folder to itself the app is installed");
    }

    /// A new copy keeps out of another portable app's own folder, and an install and a move that run
    /// together see each other's folder while no record names it yet.
    #[test]
    fn a_new_copy_and_a_move_keep_out_of_each_others_folder() {
        let root = tempfile::tempdir().unwrap();
        let backend = backend(root.path(), Platform { os: Os::Windows, arch: Arch::X64 }, None);
        let app = CraftApp::by_id(APP).unwrap();
        let film = root.path().join("filmcraft");
        std::fs::create_dir(&film).unwrap();
        let record = crate::manifest::Record {
            version: "0.4.0".into(),
            kind: PackageKind::PortableZip,
            path: film.join("filmcraft.exe"),
            installed_at: 1,
            files: vec![],
            needs_root: false,
        };
        std::fs::write(&record.path, b"program").unwrap();
        backend.shared.manifest.lock().unwrap().apps.insert("filmcraft".into(), record);
        let place = |folder: &std::path::Path, kind| {
            let mut options = BackendOptions::default();
            options.install_locations.per_app.insert(APP.into(), folder.display().to_string());
            install_place(app, &backend.shared, &backend.paths, kind, None, &options)
        };
        for kind in [PackageKind::PortableZip, PackageKind::Msi] {
            let refused = place(&film, kind).unwrap_err();
            assert!(refused.contains("FilmCraft"), "{kind:?}: {refused}");
        }
        // Beside it is free, and the job holds that place to its end.
        let job = JobGuard { shared: backend.shared.clone(), app_id: APP.into(), completion: None };
        backend.shared.hold(app, place(root.path(), PackageKind::PortableZip).unwrap().unwrap());
        let picked = root.path().join(APP);
        assert_eq!(crate::relocate::reserve(&picked, None, None, || None).unwrap_err(), crate::relocate::Taken::Coming);
        drop(job);
        // The other way round: the app that goes in there was first.
        let going_in = crate::relocate::reserve(&picked.join("FilmCraft"), None, None, || None).unwrap();
        assert!(place(root.path(), PackageKind::PortableZip).is_err());
        drop(going_in);
        // An app that is moved out of there is put back if that fails, and until then no record and
        // no registration names it.
        let leaving = JobGuard { shared: backend.shared.clone(), app_id: "filmcraft".into(), completion: None };
        let (elsewhere, stop, options) = (root.path().join("elsewhere"), Stop::default(), BackendOptions::default());
        let job = MoveJob { folder: elsewhere.to_str().unwrap(), stop: &stop, http: None, platform: None, options: &options, source: None };
        let copy = copy_of("0.4.0", InstallSource::Msi, picked.join("FilmCraft").join("filmcraft.exe").to_str().unwrap());
        let film = CraftApp::by_id("filmcraft").unwrap();
        run_move(film, &backend.shared, &backend.paths, Some(&copy), None, &job).unwrap_err();
        assert!(place(root.path(), PackageKind::PortableZip).is_err());
        drop(leaving);
        assert!(place(root.path(), PackageKind::PortableZip).is_ok());
    }

    #[test]
    fn a_detection_is_dropped_once_a_job_took_the_app_up_or_ended_under_it() {
        let root = tempfile::tempdir().unwrap();
        let backend = backend(root.path(), Platform { os: Os::Windows, arch: Arch::X64 }, None);
        let read = backend.shared.manifest.lock().unwrap().apps.get(APP).cloned();
        let before = backend.shared.job_revision(APP);
        assert!(backend.shared.reserve_job(APP, Arc::new(Stop::default())) == Admission::Reserved);
        assert!(overtaken(&backend.shared, APP, before, read.as_ref()), "a job was admitted since");
        // A detection that begins and ends inside one job is published: the job reports after it.
        let during = backend.shared.job_revision(APP);
        assert!(!overtaken(&backend.shared, APP, during, read.as_ref()));
        // The job ends having changed no record, as a Windows Installer move does.
        drop(JobGuard { shared: backend.shared.clone(), app_id: APP.to_string(), completion: None });
        assert!(overtaken(&backend.shared, APP, during, read.as_ref()), "what was read inside the job must not follow the job's report");
    }

    /// A switch to a Flatpak that paused keeps the Flatpak's download, so that file is what is
    /// reported (Resume and discard stay on the card), not an update in the installed format;
    /// throwing it away ends that.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_paused_switch_plans_the_new_formats_download_until_it_is_thrown_away() {
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        let location = dir.path().join("Applications").join(format!("{APP}-0.5.0-linux-x86_64.AppImage"));
        let appimage = Installed {
            version: version::parse("0.5.0"),
            source: artcraft_launcher_core::InstallSource::AppImage,
            location: location.display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        backend.shared.installed.lock().unwrap().insert(APP.into(), appimage);
        let app = CraftApp::by_id(APP).unwrap();
        let plan = |backend: &NativeBackend| {
            planned_download(app, &backend.shared, &backend.paths, backend.platform, &BackendOptions::default()).map(|(_, kind, _)| kind)
        };
        assert_eq!(plan(&backend), Some(PackageKind::AppImage), "an update keeps the AppImage");
        backend.shared.paused_switches.lock().unwrap().insert(APP.into(), PackageKind::Flatpak);
        assert_eq!(plan(&backend), Some(PackageKind::Flatpak));
        backend.send(Command::Cancel { app: APP.into() });
        assert_eq!(plan(&backend), Some(PackageKind::AppImage), "the thrown-away switch no longer steers the plan");
    }

    /// A PhotoCraft release with one file per platform and format, so whichever this machine
    /// installs is there.
    fn release(version: &str) -> Release {
        let suffixes = ["-portable.zip", ".tar.gz", ".msi", ".dmg", ".AppImage", ".deb", ".rpm", ".flatpak"];
        let tokens = [
            "windows-x64",
            "windows-x86",
            "windows-arm64",
            "macos-universal",
            "linux-x86_64",
            "linux-aarch64",
            "linux-riscv64",
            "freebsd-x86_64",
            "freebsd-aarch64",
        ];
        let assets = tokens
            .iter()
            .flat_map(|t| suffixes.iter().map(move |s| format!("{APP}-{version}-{t}{s}")))
            .map(|name| Asset { url: format!("https://example.invalid/{name}"), name, size: 3, sha256: None })
            .collect();
        Release { assets, ..Release::default() }
    }

    #[cfg(windows)]
    #[test]
    fn windows_preference_selects_portable_and_existing_installs_keep_their_format() {
        let app = CraftApp::by_id(APP).unwrap();
        let platform = Platform { os: Os::Windows, arch: Arch::X64 };
        let release = release("0.5.0");
        let portable_options = BackendOptions { kinds: vec![PackageKind::PortableZip], ..Default::default() };
        assert_eq!(planned_asset(app, &release, platform, &portable_options, None, None).unwrap().1, PackageKind::PortableZip);
        let msi = Installed {
            version: None,
            source: artcraft_launcher_core::InstallSource::Msi,
            location: r"C:\Apps\PhotoCraft\photocraft.exe".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        assert_eq!(planned_asset(app, &release, platform, &portable_options, Some(&msi), None).unwrap().1, PackageKind::Msi);
        let launcher = Installed {
            version: None,
            source: artcraft_launcher_core::InstallSource::Launcher,
            location: r"D:\Craft Apps\PhotoCraft\photocraft.exe".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let record = crate::manifest::Record {
            version: "0.4.0".into(),
            kind: PackageKind::PortableZip,
            path: launcher.location.clone().into(),
            installed_at: 1,
            files: vec![],
            needs_root: false,
        };
        let msi_options = BackendOptions { kinds: vec![PackageKind::Msi], ..Default::default() };
        assert_eq!(planned_asset(app, &release, platform, &msi_options, Some(&launcher), Some(&record)).unwrap().1, PackageKind::PortableZip);
        assert_eq!(planned_asset(app, &release, platform, &msi_options, None, Some(&record)).unwrap().1, PackageKind::PortableZip);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_custom_linux_folder_requires_appimage_without_package_fallback() {
        if process::in_sandbox() {
            return;
        }
        let app = CraftApp::by_id(APP).unwrap();
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let options = BackendOptions {
            kinds: vec![PackageKind::Deb],
            install_locations: artcraft_launcher_core::protocol::InstallLocations { root: Some("/custom/apps".into()), ..Default::default() },
            ..Default::default()
        };
        let mut release = release("0.5.0");
        assert_eq!(planned_asset(app, &release, platform, &options, None, None).unwrap().1, PackageKind::AppImage);
        release.assets.retain(|a| !a.name.ends_with(".AppImage"));
        assert!(planned_asset(app, &release, platform, &options, None, None).is_none());
        let existing = Installed {
            version: None,
            source: artcraft_launcher_core::InstallSource::Deb,
            location: "/usr/bin/photocraft".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let system = BackendOptions { kinds: options.kinds.clone(), ..Default::default() };
        assert_eq!(
            planned_asset(app, &release, platform, &options, Some(&existing), None),
            planned_asset(app, &release, platform, &system, Some(&existing), None)
        );
    }

    #[test]
    fn an_install_job_and_a_change_to_the_downloads_folder_never_overlap() {
        let root = tempfile::tempdir().unwrap();
        let backend = backend(root.path(), Platform { os: Os::Windows, arch: Arch::X64 }, None);
        // Not an app `update_all_takes_every_place_before_any_worker_starts` puts in the download
        // line, which every test in this process shares.
        let app = artcraft_launcher_core::SUITE.iter().rev().find(|app| app.runs_on(Os::Windows)).unwrap().id;
        let finished =
            || backend.shared.events.lock().unwrap().iter().filter(|event| matches!(event, Event::JobFinished { result: Err(_), .. })).count();

        // A move, clear or reset holds the folder: no install or update starts under it.
        let change = crate::cache_gate::change(&backend.paths).unwrap();
        assert!(backend.prepare_job(app, Work::Install(None)).is_none());
        assert!(backend.shared.jobs.lock().unwrap().is_empty(), "nothing is reserved for the refused job");
        assert_eq!(finished(), 1, "the person is told why");
        drop(change);

        // A job holds the folder from when it is admitted, before its thread runs, to its end.
        let job = backend.prepare_job(app, Work::Install(None)).expect("the folder is free again");
        assert!(crate::cache_gate::change(&backend.paths).is_err(), "no move or clear under an admitted job");
        drop(job);
        assert!(crate::cache_gate::change(&backend.paths).is_ok());
    }

    #[test]
    fn a_nightly_context_cannot_start_a_stable_install_or_write_version_pins() {
        let root = tempfile::tempdir().unwrap();
        let platform = Platform { os: Os::Windows, arch: artcraft_launcher_core::Arch::X64 };
        let mut backend = backend(root.path(), platform, None);
        Arc::get_mut(&mut backend.shared).unwrap().channel = artcraft_launcher_core::nightly::InstallChannel::Nightly;
        backend.pins = None;
        let stable_record = root.path().join("versions.json");
        std::fs::write(&stable_record, "stable choices stay here").unwrap();
        assert!(!backend.start_job(APP, Work::Install(None)));
        backend.send(Command::Configure(BackendOptions { nightly_enabled: true, ..Default::default() }));
        assert_eq!(std::fs::read_to_string(stable_record).unwrap(), "stable choices stay here");
        assert!(backend.shared.jobs.lock().unwrap().is_empty());
    }

    #[test]
    fn stable_install_plan_rejects_nightly_even_if_old_settings_pinned_it() {
        let app = CraftApp::by_id(APP).unwrap();
        let mut release = stable("0.6.0-nightly.20261120");
        release.prerelease = true;
        let options = BackendOptions {
            versions: std::collections::BTreeMap::from([(APP.into(), VersionTrack::Pinned(release.tag.clone()))]),
            ..Default::default()
        };
        let platform = Platform { os: Os::Windows, arch: artcraft_launcher_core::Arch::X64 };
        let result = install_plan(app, Some(release), Some(platform), &options, (None, None), Asking::Install);
        assert!(result.is_err());
    }

    #[test]
    fn nightly_install_all_refuses_before_shared_effects_with_consent_on_or_off() {
        for enabled in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let stable_record = root.path().join("stable-installed.json");
            let stable_data = root.path().join("stable-user-data");
            std::fs::write(&stable_record, b"stable record stays byte exact").unwrap();
            std::fs::write(&stable_data, b"stable user data stays byte exact").unwrap();
            let mut backend = backend(root.path(), Platform { os: Os::Windows, arch: Arch::X64 }, None);
            Arc::get_mut(&mut backend.shared).unwrap().channel = artcraft_launcher_core::nightly::InstallChannel::Nightly;
            backend.pins = None;
            backend.paths = backend.paths.for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
            backend.shared.options.lock().unwrap().nightly_enabled = enabled;
            backend.spawn = Arc::new(|_| panic!("nightly InstallAll must not spawn, install or detect OS applications"));
            let before = backend.shared.manifest.lock().unwrap().clone();
            JOB_PREPARATION_EFFECTS.with(|effects| *effects.borrow_mut() = Some(Vec::new()));
            backend.send(Command::InstallAll { apps: vec![APP.into()] });
            let effects = JOB_PREPARATION_EFFECTS.with(|effects| effects.borrow_mut().take().unwrap());
            assert!(effects.is_empty(), "consent={enabled}: no gather, job reservation or queue participation: {effects:?}");
            assert!(backend.shared.jobs.lock().unwrap().is_empty());
            assert!(backend.shared.installed.lock().unwrap().is_empty(), "a stable OS copy must not be adopted");
            assert_eq!(*backend.shared.manifest.lock().unwrap(), before);
            let events = backend.poll();
            assert!(events.iter().any(|event| matches!(event,Event::NightlyJobRefused {app,operation:NightlyOperation::Install,..} if app==APP)));
            assert!(
                !events.iter().any(|event| matches!(event, Event::Detected { .. } | Event::Progress { .. })),
                "no worker means no OS Snapshot/detect publication"
            );
            assert_eq!(std::fs::read(stable_record).unwrap(), b"stable record stays byte exact");
            assert_eq!(std::fs::read(stable_data).unwrap(), b"stable user data stays byte exact");
            assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 2, "no new data/cache/manifest directories");
            assert!(!backend.paths.data.exists());
            assert!(!backend.paths.cache.exists());
        }
    }

    #[test]
    fn nightly_common_job_preparation_refuses_before_reservations_for_every_work_kind() {
        for enabled in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut backend = backend(root.path(), Platform { os: Os::Windows, arch: Arch::X64 }, None);
            Arc::get_mut(&mut backend.shared).unwrap().channel = artcraft_launcher_core::nightly::InstallChannel::Nightly;
            backend.pins = None;
            backend.shared.options.lock().unwrap().nightly_enabled = enabled;
            JOB_PREPARATION_EFFECTS.with(|effects| *effects.borrow_mut() = Some(Vec::new()));
            for work in [Work::Install(None), Work::Replace("stable application".into()), Work::Uninstall] {
                assert!(backend.prepare_job(APP, work).is_none());
            }
            let effects = JOB_PREPARATION_EFFECTS.with(|effects| effects.borrow_mut().take().unwrap());
            assert!(effects.is_empty(), "common guard must precede all preparation: {effects:?}");
            assert!(backend.shared.jobs.lock().unwrap().is_empty());
            assert!(backend.shared.installed.lock().unwrap().is_empty());
            assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn stable_bulk_install_still_prepares_and_observer_records_real_effect_sites() {
        let root = tempfile::tempdir().unwrap();
        let mut backend = backend(root.path(), Platform { os: Os::Windows, arch: Arch::X64 }, None);
        type Held = Vec<Box<dyn FnOnce() + Send>>;
        let held: Arc<Mutex<Held>> = Arc::default();
        backend.spawn = Arc::new({
            let held = held.clone();
            move |work| held.lock().unwrap().push(work)
        });
        JOB_PREPARATION_EFFECTS.with(|effects| *effects.borrow_mut() = Some(Vec::new()));
        backend.send(Command::InstallAll { apps: vec![APP.into()] });
        let effects = JOB_PREPARATION_EFFECTS.with(|effects| effects.borrow_mut().take().unwrap());
        #[cfg(any(target_os = "linux", windows))]
        assert_eq!(effects.first(), Some(&"installer gather"));
        assert!(effects.contains(&"job reservation"));
        assert!(effects.contains(&"download queue"));
        assert_eq!(held.lock().unwrap().len(), 1, "the stable batch still prepares its worker; do not execute it");
        assert!(backend.shared.jobs.lock().unwrap().contains_key(APP));
        drop(held.lock().unwrap().drain(..).collect::<Vec<_>>());
        assert!(backend.shared.jobs.lock().unwrap().is_empty());
    }

    /// A backend that knows `release("0.5.0")` and keeps its files under `root`.
    pub(super) fn backend(root: &std::path::Path, platform: Platform, source: Option<Arc<dyn ReleaseSource>>) -> NativeBackend {
        let shared = shared();
        shared.latest.lock().unwrap().insert(APP.to_string(), release("0.5.0"));
        let shared = Arc::new(shared);
        NativeBackend {
            shared,
            paths: Paths::under(root),
            http: None,
            source,
            platform: Some(platform),
            pins: Some(root.join("versions.json")),
            spawn: Arc::new(|work| {
                std::thread::spawn(work);
            }),
        }
    }

    /// What the installability answers in `events` said about [`APP`], and which `Latest` and
    /// `Detected` came with them, in order.
    fn told(events: Vec<Event>) -> Vec<String> {
        events
            .into_iter()
            .filter_map(|e| match e {
                Event::Installable { app, installable } if app == APP => Some(format!("installable {installable}")),
                Event::Latest { app, .. } if app == APP => Some("latest".to_string()),
                Event::Detected { app, .. } if app == APP => Some("detected".to_string()),
                _ => None,
            })
            .collect()
    }

    /// A copy of [`APP`] at `version`, installed the way `source` says.
    fn copy_of(version: &str, source: InstallSource, location: &str) -> Installed {
        Installed {
            version: artcraft_launcher_core::version::parse(version),
            source,
            location: location.into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        }
    }

    /// `release(v)` with its version known, so it is on the stable track.
    fn stable(v: &str) -> Release {
        Release { version: artcraft_launcher_core::version::parse(v), ..release(v) }
    }

    /// Makes the backend's view of what this system can install `available` (as if just asked),
    /// so an answer doesn't depend on the computer the test runs on.
    fn system_installs(backend: &NativeBackend, available: Vec<PackageKind>) {
        *backend.shared.system.lock().unwrap() = Some((Instant::now(), install::SystemKinds { available, can_pacman: false }));
    }

    #[test]
    fn paused_totals_leave_cached_counts_untouched_and_make_no_requests() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let cache = paths.download_counts();
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        let saved = br#"{"repos":{"storytold/photocraft":{"asked_at":1,"total":10}}}"#;
        std::fs::write(&cache, saved).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let http = Http::new().unwrap().without_token().with_test_transport(requests.clone(), |_, _| Ok(None));
        let shared = Arc::new(Shared { host: HostDetection::System, ..shared() });
        count_downloads(&shared, &http, &paths, None, None);
        assert!(requests.lock().unwrap().is_empty());
        assert!(shared.events.lock().unwrap().is_empty());
        assert_eq!(std::fs::read(cache).unwrap(), saved);
    }

    #[test]
    fn reveal_failure_emits_notice_without_clearing_job_state() {
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), Platform { os: Os::Linux, arch: Arch::X64 }, None);
        backend.spawn = Arc::new(|work| work());
        backend.shared.installed.lock().unwrap().insert(APP.into(), copy_of("0.5.0", InstallSource::Launcher, "/nonexistent/photocraft.AppImage"));

        backend.send(Command::Reveal { app: APP.into() });
        let events = backend.poll();
        assert!(
            events.iter().any(|e| matches!(e, Event::Notice { app, result: Err(msg) } if app == APP && msg.starts_with("Couldn't show it:"))),
            "expected Event::Notice error, got {events:?}"
        );
        assert!(
            !events.iter().any(|e| matches!(e, Event::JobFinished { .. })),
            "reveal errors must not emit Event::JobFinished and clear active jobs: {events:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reveal_installed_resolves_flatpak_deployment_folder_with_scope() {
        let mut inst = copy_of("0.5.0", InstallSource::Flatpak, "ai.storyteller.photocraft");
        inst.installation = Some("extra".into());
        let mut looked_up = None;
        let mut opened = None;
        let result = reveal_installed_with(
            &inst,
            |id, installation| {
                looked_up = Some((id.to_owned(), installation.map(str::to_owned)));
                Some(std::path::PathBuf::from("/mnt/games/flatpak/app/ai.storyteller.photocraft/current/active"))
            },
            |path| {
                opened = Some(path.to_path_buf());
                Ok(())
            },
            |_| Err("Flatpak deployment folders open directly instead of calling reveal()".into()),
        );
        assert_eq!(result, Ok(()));
        assert_eq!(looked_up, Some(("ai.storyteller.photocraft".into(), Some("extra".into()))));
        assert_eq!(opened, Some(std::path::PathBuf::from("/mnt/games/flatpak/app/ai.storyteller.photocraft/current/active")));
    }

    /// Each answer tells the UI whether an install would go ahead before it says the release is
    /// out or what is installed, in the same poll, so the UI never offers (or starts) an update it
    /// can't install. A release with nothing for this computer is not installable; one with a
    /// file is. Nothing is said for an app that isn't installed (the UI doesn't use it there), so
    /// nothing is asked of the system for it either, as at startup before detection.
    #[test]
    fn installability_is_told_with_the_release_or_copy_it_depends_on() {
        let app = CraftApp::by_id(APP).unwrap();
        let platform = Platform { os: Os::MacOs, arch: Arch::Arm64 };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        system_installs(&backend, vec![PackageKind::Dmg]);

        publish_latest(app, LatestRelease::Found(stable("0.5.0")), Origin::GitHub, &backend.shared, Some(platform));
        assert_eq!(told(backend.poll()), ["latest"], "nothing installed: no answer");

        publish_detected(app, Some(copy_of("0.4.0", InstallSource::Launcher, "/Applications/PhotoCraft.app")), &backend.shared, Some(platform));
        assert_eq!(told(backend.poll()), ["installable true", "detected"]);

        let mut windows_only = stable("0.6.0");
        windows_only.assets.retain(|a| a.name.contains("windows"));
        check_app(app, Some(LatestRelease::Found(windows_only)), Origin::GitHub, app.repo, &backend.shared, &backend.paths, Some(platform));
        assert_eq!(told(backend.poll()), ["installable false", "latest"]);
        check_app(app, Some(LatestRelease::Found(stable("0.6.0"))), Origin::GitHub, app.repo, &backend.shared, &backend.paths, Some(platform));
        assert_eq!(told(backend.poll()), ["installable true", "latest"]);

        publish_detected(app, None, &backend.shared, Some(platform));
        assert_eq!(told(backend.poll()), ["detected"], "removed: no answer");
    }

    /// The launcher offers to replace itself only when this copy can update itself and the newer
    /// release has a file to install it from. Otherwise the UI offers the download, in the format
    /// this copy was installed as. Update and Restart refuses in the same cases without starting a
    /// download.
    #[test]
    fn self_update_is_offered_only_when_the_copy_and_the_release_allow_it() {
        let platform = Platform { os: Os::Windows, arch: Arch::X64 };
        let release = |name: &str| Release {
            assets: vec![Asset { name: name.into(), size: 1, url: format!("https://example.invalid/{name}"), sha256: None }],
            ..stable("0.9.0")
        };
        let offered = |updating: bool, release: Release| {
            let dir = tempfile::tempdir().unwrap();
            let mut backend = backend(dir.path(), platform, None);
            let install = crate::self_update::Install::Portable(dir.path().join("artcraft-launcher.exe"));
            assert!(backend.shared.self_install.set(Some(install)).is_ok());
            assert!(backend.shared.self_updating.set(updating).is_ok());
            *backend.shared.launcher_release.lock().unwrap() = Some((release, String::new()));
            let offered = backend.capabilities().self_update;
            if !offered {
                backend.update_launcher();
                let events = backend.poll();
                assert!(
                    matches!(&events[..], [Event::JobFinished { app, result: Err(_) }] if app == LAUNCHER_ID),
                    "it refuses without starting a download: {events:?}"
                );
                assert!(backend.shared.jobs.lock().unwrap().is_empty());
            }
            (offered, backend.launcher_kind())
        };
        let portable = release("artcraft-launcher-0.9.0-windows-x64-portable.zip");
        let msi_only = release("artcraft-launcher-0.9.0-windows-x64.msi");
        assert_eq!(offered(true, portable.clone()), (true, Some(PackageKind::PortableZip)));
        assert_eq!(offered(false, portable), (false, Some(PackageKind::PortableZip)), "a copy that can't update itself (unsigned on Windows)");
        assert_eq!(offered(true, msi_only), (false, Some(PackageKind::PortableZip)), "a release without a file for this copy");
    }

    /// A report made when only the plan changed (a settings change, a check or an install ending)
    /// still tells the UI whether an install would go ahead, on its own, with the settings as
    /// they are then.
    #[test]
    fn a_plan_report_answers_installability_with_the_current_settings() {
        let app = CraftApp::by_id(APP).unwrap();
        let platform = Platform { os: Os::MacOs, arch: Arch::Arm64 };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        system_installs(&backend, vec![PackageKind::Dmg]);
        backend.shared.latest.lock().unwrap().insert(APP.to_string(), stable("0.6.0"));
        backend.shared.installed.lock().unwrap().insert(APP.to_string(), copy_of("0.4.0", InstallSource::Launcher, "/Applications/PhotoCraft.app"));
        let installable = |events: Vec<Event>| told(events).into_iter().filter(|t| t.starts_with("installable")).collect::<Vec<_>>();

        report_partial(app, &backend.shared, &backend.paths, Some(platform));
        assert_eq!(installable(backend.poll()), ["installable true"]);
        backend.shared.options.lock().unwrap().versions.insert(APP.to_string(), VersionTrack::Pinned("v0.7.0".into()));
        report_partial(app, &backend.shared, &backend.paths, Some(platform));
        assert_eq!(installable(backend.poll()), ["installable false"], "kept on another version: not what an install would take");
    }

    /// When a copy appears between a publisher looking and taking `reporting`, the answer uses
    /// the view of the system its detection asked for, however old: nothing is probed while
    /// `reporting` is held.
    #[test]
    fn an_answer_under_the_reporting_lock_never_probes_the_system() {
        let app = CraftApp::by_id(APP).unwrap();
        let platform = Platform { os: Os::MacOs, arch: Arch::Arm64 };
        let dir = tempfile::tempdir().unwrap();
        let backend = backend(dir.path(), platform, None);
        let asked = Instant::now().checked_sub(SYSTEM_KINDS_FOR * 2).unwrap_or_else(Instant::now);
        *backend.shared.system.lock().unwrap() = Some((asked, install::SystemKinds { available: vec![PackageKind::Dmg], can_pacman: false }));
        backend.shared.latest.lock().unwrap().insert(APP.to_string(), stable("0.6.0"));
        backend.shared.installed.lock().unwrap().insert(APP.to_string(), copy_of("0.4.0", InstallSource::Launcher, "/Applications/PhotoCraft.app"));

        let answer = {
            let _reporting = backend.shared.reporting.lock().unwrap();
            installable_event(app, &backend.shared, Some(platform), None)
        };
        assert_eq!(answer, Some(Event::Installable { app: APP.to_string(), installable: true }), "from the view it had");
        let kept = backend.shared.system.lock().unwrap().as_ref().map(|(at, _)| *at);
        assert_eq!(kept, Some(asked), "the expired view wasn't asked again under the lock");
    }

    /// Download planning (`planned_download`, `report_partial`, and `Command::Cancel`) uses the
    /// cached `Shared::system_kinds` view rather than re-probing the live host on every app.
    #[test]
    fn download_planning_uses_cached_system_kinds_without_reprobing() {
        let app = CraftApp::by_id(APP).unwrap();
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        backend.shared.latest.lock().unwrap().insert(APP.to_string(), stable("0.6.0"));
        let options = BackendOptions::default();

        for expected in [PackageKind::Rpm, PackageKind::Deb] {
            let asked = Instant::now();
            *backend.shared.system.lock().unwrap() = Some((asked, install::SystemKinds { available: vec![expected], can_pacman: false }));

            let (dest, kind, size) = planned_download(app, &backend.shared, &backend.paths, Some(platform), &options).unwrap();
            assert_eq!(kind, expected, "planned_download should use the cached SystemKinds");

            report_partial(app, &backend.shared, &backend.paths, Some(platform));
            assert_eq!(backend.download_size(APP).map(|(k, _)| k), Some(expected), "report_partial should use the cached SystemKinds");

            std::fs::create_dir_all(backend.paths.downloads()).unwrap();
            std::fs::write(&dest, vec![0u8; size as usize]).unwrap();
            backend.send(Command::Cancel { app: APP.into() });
            assert!(!dest.exists(), "Cancel should discard the download chosen from the cached SystemKinds");

            let kept = backend.shared.system.lock().unwrap().as_ref().map(|(at, _)| *at);
            assert_eq!(kept, Some(asked), "the cached SystemKinds entry should stay untouched");
        }

        // A multi-app pass hoists one SystemKinds snapshot across apps without re-probing even if
        // the shared cache expires between apps.
        let second = artcraft_launcher_core::SUITE.iter().find(|candidate| candidate.id != APP && candidate.runs_on(Os::Linux)).unwrap();
        let stem = second.stems().next().unwrap();
        let second_release = Release {
            version: version::parse("0.6.0"),
            assets: [".rpm", ".deb"]
                .iter()
                .map(|suffix| {
                    let name = format!("{stem}-0.6.0-linux-x86_64{suffix}");
                    Asset { url: format!("https://example.invalid/{name}"), name, size: 3, sha256: None }
                })
                .collect(),
            ..Release::default()
        };
        backend.shared.latest.lock().unwrap().insert(second.id.to_string(), second_release);
        let asked = Instant::now();
        *backend.shared.system.lock().unwrap() = Some((asked, install::SystemKinds { available: vec![PackageKind::Rpm], can_pacman: false }));
        let mut system = None;
        report_partial_with(app, &backend.shared, &backend.paths, Some(platform), &mut system);
        assert_eq!(backend.download_size(APP).map(|(k, _)| k), Some(PackageKind::Rpm));
        assert!(system.is_some());

        let expired = Instant::now().checked_sub(SYSTEM_KINDS_FOR * 2).unwrap_or_else(Instant::now);
        *backend.shared.system.lock().unwrap() = Some((expired, install::SystemKinds { available: vec![PackageKind::Deb], can_pacman: false }));
        report_partial_with(second, &backend.shared, &backend.paths, Some(platform), &mut system);
        assert_eq!(backend.download_size(second.id).map(|(k, _)| k), Some(PackageKind::Rpm));
        let kept = backend.shared.system.lock().unwrap().as_ref().map(|(at, _)| *at);
        assert_eq!(kept, Some(expired), "a pass with hoisted SystemKinds must not re-probe the expired cache");
    }

    /// However polls and publications interleave, a poll never holds a `Latest` or `Detected`
    /// without the answer queued with it, just before it.
    #[test]
    fn a_poll_never_splits_an_answer_from_its_release_or_copy() {
        let app = CraftApp::by_id(APP).unwrap();
        let platform = Platform { os: Os::MacOs, arch: Arch::Arm64 };
        let dir = tempfile::tempdir().unwrap();
        let backend = backend(dir.path(), platform, None);
        system_installs(&backend, vec![PackageKind::Dmg]);
        let installed = copy_of("0.4.0", InstallSource::Launcher, "/Applications/PhotoCraft.app");
        publish_detected(app, Some(installed.clone()), &backend.shared, Some(platform));
        let shared = backend.shared.clone();
        let publisher = std::thread::spawn(move || {
            for i in 0..300 {
                if i % 2 == 0 {
                    publish_latest(app, LatestRelease::Found(stable("0.6.0")), Origin::GitHub, &shared, Some(platform));
                } else {
                    publish_detected(app, Some(installed.clone()), &shared, Some(platform));
                }
            }
        });
        let mut seen = 0;
        while !publisher.is_finished() || !backend.shared.events.lock().unwrap().is_empty() {
            let events = std::mem::take(&mut *backend.shared.events.lock().unwrap());
            for (i, e) in events.iter().enumerate() {
                if matches!(e, Event::Latest { app, .. } | Event::Detected { app, .. } if app == APP) {
                    seen += 1;
                    let before = i.checked_sub(1).and_then(|j| events.get(j));
                    assert!(matches!(before, Some(Event::Installable { app, .. }) if app == APP), "a poll split a pair: {events:?}");
                }
            }
        }
        publisher.join().unwrap();
        assert_eq!(seen, 301, "every publication was seen");
    }

    /// The answer uses the settings as they are when it is worked out, not as a long job found
    /// them when it started: a job that ends after the version track changed answers for the new
    /// track.
    #[test]
    fn installability_follows_the_current_settings() {
        let app = CraftApp::by_id(APP).unwrap();
        let platform = Platform { os: Os::MacOs, arch: Arch::Arm64 };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        system_installs(&backend, vec![PackageKind::Dmg]);
        backend.shared.latest.lock().unwrap().insert(APP.to_string(), stable("0.6.0"));
        let installed = copy_of("0.4.0", InstallSource::Launcher, "/Applications/PhotoCraft.app");

        publish_detected(app, Some(installed.clone()), &backend.shared, Some(platform));
        assert_eq!(told(backend.poll()), ["installable true", "detected"]);

        // Kept on another version now: 0.6.0 isn't what an install would take.
        backend.shared.options.lock().unwrap().versions.insert(APP.to_string(), VersionTrack::Pinned("v0.7.0".into()));
        publish_detected(app, Some(installed), &backend.shared, Some(platform));
        assert_eq!(told(backend.poll()), ["installable false", "detected"]);
    }

    /// A Flatpak its repository updates is updated with `flatpak update` (Linux, stable track), as
    /// an install does, so the answer says yes there and keeps Reinstall, the launcher's route to
    /// that update. Kept on another version it says no, as the install refuses.
    #[test]
    fn a_repository_flatpak_is_installable_where_flatpak_update_runs() {
        let app = CraftApp::by_id(APP).unwrap();
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        // Nothing this system could download: only `flatpak update` can say yes.
        system_installs(&backend, Vec::new());
        backend.shared.latest.lock().unwrap().insert(APP.to_string(), stable("0.5.0"));
        let flatpark = Installed { externally_managed: true, ..copy_of("0.5.0", InstallSource::Flatpak, "ai.storyteller.photocraft") };
        let options = BackendOptions::default();
        assert_eq!(repository_update(app, Some(&flatpark), &options).map(|u| u.is_ok()), Some(cfg!(target_os = "linux")));

        publish_detected(app, Some(flatpark.clone()), &backend.shared, Some(platform));
        assert_eq!(told(backend.poll()), [format!("installable {}", cfg!(target_os = "linux")), "detected".to_string()]);

        backend.shared.options.lock().unwrap().versions.insert(APP.to_string(), VersionTrack::Pinned("v0.4.0".into()));
        publish_detected(app, Some(flatpark), &backend.shared, Some(platform));
        assert_eq!(told(backend.poll()), ["installable false", "detected"], "flatpak update can't follow a pinned version");
    }

    /// A copy installed outside the launcher (FreeBSD's `/usr/local/bin/<app>`, a system binary)
    /// is never replaced, so a newer release with a matching FreeBSD tarball is not installable
    /// for it: the UI is told no, and an install is refused for the same reason. A copy the
    /// launcher installed takes the same tarball.
    #[test]
    fn a_system_binary_is_not_installable_even_with_a_matching_tarball() {
        let app = CraftApp::by_id(APP).unwrap();
        let platform = Platform { os: Os::FreeBsd, arch: Arch::X64 };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        system_installs(&backend, vec![PackageKind::TarGz]);
        let options = BackendOptions::default();
        let system = copy_of("0.4.0", InstallSource::Binary, &format!("/usr/local/bin/{APP}"));
        let release = stable("0.6.0");
        assert!(release.assets.iter().any(|a| a.name.ends_with("-freebsd-x86_64.tar.gz")), "the release has a matching tarball");

        let refused = install_plan(app, Some(release.clone()), Some(platform), &options, (Some(&system), None), Asking::Install).err();
        assert_eq!(refused, install::managed_elsewhere(app, &system, false), "an install refuses it as installed outside the launcher");

        publish_detected(app, Some(system), &backend.shared, Some(platform));
        publish_latest(app, LatestRelease::Found(release), Origin::GitHub, &backend.shared, Some(platform));
        assert_eq!(told(backend.poll()), ["installable false", "detected", "installable false", "latest"]);

        let ours = copy_of("0.4.0", InstallSource::Launcher, &format!("/usr/local/bin/{APP}"));
        publish_detected(app, Some(ours), &backend.shared, Some(platform));
        assert_eq!(told(backend.poll()), ["installable true", "detected"], "the launcher's own copy takes the tarball");
    }

    /// Reports again, and returns what the UI was last told about a kept download.
    fn ready(backend: &mut NativeBackend) -> Option<bool> {
        let app = CraftApp::by_id(APP).unwrap();
        report_partial(app, &backend.shared, &backend.paths, backend.platform);
        last_ready(backend.poll())
    }

    pub(super) fn last_ready(events: Vec<Event>) -> Option<bool> {
        events.into_iter().rev().find_map(|e| match e {
            Event::ReadyToInstall { app, ready } if app == APP => Some(ready),
            _ => None,
        })
    }

    fn wait_until(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !ready() {
            assert!(Instant::now() < deadline, "the worker did not finish unwinding");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn panic_on_wake() -> (Waker, mpsc::Receiver<()>) {
        let (sent, received) = mpsc::channel();
        (
            Arc::new(move || {
                let _ = sent.send(());
                panic!("injected worker panic")
            }),
            received,
        )
    }

    #[test]
    fn a_panicking_detection_worker_releases_its_busy_flag() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        let (waker, woke) = panic_on_wake();
        Arc::get_mut(&mut backend.shared).unwrap().waker = waker;

        backend.detect_all();
        woke.recv_timeout(Duration::from_secs(2)).unwrap();
        wait_until(|| !backend.shared.detecting.load(Ordering::SeqCst));
    }

    #[test]
    fn detect_all_takes_one_snapshot_and_reuses_detection_for_mcp_state() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("photocraft");
        let cli = dir.path().join("photocraft-cli");
        std::fs::write(&bin, b"").unwrap();
        std::fs::write(&cli, b"").unwrap();
        let snapshots = Arc::new(AtomicUsize::new(0));
        let detect_counts: Arc<Mutex<HashMap<&'static str, usize>>> = Arc::default();
        let mut backend = backend(dir.path(), platform, None);
        Arc::get_mut(&mut backend.shared).unwrap().host = HostDetection::Counting {
            snapshots: snapshots.clone(),
            detect: Arc::new({
                let detect_counts = detect_counts.clone();
                let bin_path = bin.display().to_string();
                move |app| {
                    *detect_counts.lock().unwrap().entry(app.id).or_default() += 1;
                    (app.id == "photocraft").then(|| copy_of("0.7.0", InstallSource::Launcher, &bin_path))
                }
            }),
        };

        backend.detect_all();
        wait_until(|| !backend.shared.detecting.load(Ordering::SeqCst));

        assert_eq!(snapshots.load(Ordering::SeqCst), 1, "detect_all must take only one OS snapshot");
        let counts = detect_counts.lock().unwrap();
        for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|a| a.runs_on(platform.os)) {
            assert_eq!(counts.get(app.id).copied(), Some(1), "expected exactly one detection for {}", app.id);
        }
        let events = backend.poll();
        let mcp = events.into_iter().find_map(|event| match event {
            Event::Mcp { agents } => Some(agents),
            _ => None,
        });
        let agents = mcp.expect("detect_all must still emit Event::Mcp");
        assert!(
            agents.access.apps.iter().any(|app| app.id == "photocraft"),
            "Event::Mcp must include the app detected during detect_all: {:?}",
            agents.access.apps
        );
    }

    #[test]
    fn mcp_refresh_sees_an_install_that_finished_after_the_ui_detection() {
        let dir = tempfile::tempdir().unwrap();
        let mut shared = shared();
        let bin = dir.path().join(APP);
        std::fs::write(&bin, b"").unwrap();
        std::fs::write(dir.path().join("photocraft-cli"), b"").unwrap();
        shared.host =
            HostDetection::Stub(Arc::new(move |app| (app.id == APP).then(|| copy_of("0.7.0", InstallSource::Launcher, &bin.display().to_string()))));
        let shared = Arc::new(shared);
        let manifest = shared.manifest.lock().unwrap().clone();
        let snapshot = shared.host.snapshot();
        let detected = HashMap::from([(APP, (shared.job_revision(APP), None))]);
        let apps = || mcp_apps_after_scan(&shared, &manifest, &snapshot, &detected);
        assert!(!apps().iter().any(|entry| entry.id == APP));
        assert!(shared.reserve_job(APP, Arc::new(Stop::default())) == Admission::Reserved);
        drop(JobGuard { shared: shared.clone(), app_id: APP.into(), completion: None });
        assert!(apps().iter().any(|entry| entry.id == APP), "a retained absence must not hide a new installation");
    }

    #[test]
    fn catalog_updated_is_skipped_when_unchanged_and_emitted_when_changed() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        let count_catalog_updated = |events: Vec<Event>| events.into_iter().filter(|e| matches!(e, Event::CatalogUpdated)).count();

        // Unchanged catalog: check() must not emit Event::CatalogUpdated.
        backend.check(false);
        assert_eq!(count_catalog_updated(backend.poll()), 0);

        // Simulate a backend that started with an older roster before a newer catalog activated.
        {
            let mut last = backend.shared.catalog.lock().unwrap();
            let current = CatalogSignature::current();
            assert!(current.apps.len() > 1);
            last.apps = &current.apps[..current.apps.len() - 1];
        }
        backend.check(false);
        assert_eq!(count_catalog_updated(backend.poll()), 1, "changed catalog must emit Event::CatalogUpdated once");

        // A subsequent check with the same catalog must not emit it again.
        backend.check(false);
        assert_eq!(count_catalog_updated(backend.poll()), 0, "subsequent unchanged check must skip Event::CatalogUpdated");

        // Changing non-roster catalog data (e.g., an icon) also emits Event::CatalogUpdated once.
        let mut changed_icon = CatalogSignature::current();
        changed_icon.icons[0] = Some(StaticBytes(b"different-icon-bytes"));
        assert!(backend.shared.emit_catalog_if_changed(changed_icon.clone()));
        assert!(!backend.shared.emit_catalog_if_changed(changed_icon));
        assert_eq!(count_catalog_updated(backend.poll()), 1);
    }

    #[test]
    fn a_panicking_check_worker_releases_its_busy_flag() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, Some(Arc::new(CountingGitHub::default())));
        backend.http = Some(Http::new().unwrap());
        let (waker, woke) = panic_on_wake();
        Arc::get_mut(&mut backend.shared).unwrap().waker = waker;

        backend.check(true);
        woke.recv_timeout(Duration::from_secs(2)).unwrap();
        wait_until(|| !backend.shared.checking.load(Ordering::SeqCst));
    }

    #[test]
    fn a_panicking_job_worker_removes_its_busy_entry() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        let (waker, woke) = panic_on_wake();
        Arc::get_mut(&mut backend.shared).unwrap().waker = waker;

        backend.start_job(APP, Work::Uninstall);
        woke.recv_timeout(Duration::from_secs(2)).unwrap();
        wait_until(|| !backend.shared.jobs.lock().unwrap().contains_key(APP));
    }

    /// "Update all" takes every place in the download line before any worker starts, so a worker
    /// can't reach a free slot ahead of a row above it that hasn't joined yet. The workers are
    /// held, not run, so this checks the order of the steps and doesn't race threads: starting
    /// each job as soon as it is prepared would find only the first app in line.
    #[test]
    fn update_all_takes_every_place_before_any_worker_starts() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        let ids: Vec<&str> = artcraft_launcher_core::SUITE.iter().filter(|app| app.runs_on(platform.os)).map(|app| app.id).take(3).collect();
        assert_eq!(ids.len(), 3);
        type Held = Vec<Box<dyn FnOnce() + Send>>;
        let held: Arc<Mutex<Held>> = Arc::default();
        let in_line_at_each_start: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
        backend.spawn = {
            let (held, seen) = (held.clone(), in_line_at_each_start.clone());
            Arc::new(move |work| {
                seen.lock().unwrap().push(install::DOWNLOADS.waiting_apps());
                held.lock().unwrap().push(work);
            })
        };

        backend.install_all(&ids.iter().map(|id| id.to_string()).collect::<Vec<_>>());

        let seen = in_line_at_each_start.lock().unwrap().clone();
        assert_eq!(seen.len(), 3, "one worker per app");
        for waiting in &seen {
            assert!(ids.iter().all(|id| waiting.iter().any(|w| w == id)), "every app is in line before any worker starts: {waiting:?}");
        }
        assert!(ids.iter().all(|id| backend.shared.jobs.lock().unwrap().contains_key(*id)), "and each one is reserved");
        drop(held.lock().unwrap().drain(..).collect::<Vec<_>>());
        let waiting = install::DOWNLOADS.waiting_apps();
        assert!(!ids.iter().any(|id| waiting.iter().any(|w| w == id)), "dropped, they leave the line: {waiting:?}");
        assert!(!ids.iter().any(|id| backend.shared.jobs.lock().unwrap().contains_key(*id)), "and the jobs are free again");
    }

    /// Wherever the tests run: with or without a PhotoCraft installed on the machine (here a
    /// stubbed host Flatpak, newer than any release the backend knows), JobFinished observers see
    /// the job's final busy state and download plan.
    #[test]
    fn job_finished_follows_busy_cleanup_and_download_plan_publication() {
        let Some(platform) = native_platform() else {
            return;
        };
        let host_flatpak = || Installed {
            version: version::parse("99.0.0"),
            source: InstallSource::Flatpak,
            location: "ai.storyteller.photocraft".into(),
            package: Some("ai.storyteller.photocraft".into()),
            externally_managed: false,
            origin: None,
            installation: Some("system".into()),
        };
        for host_copy in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut backend = backend(dir.path(), platform, None);
            if host_copy {
                Arc::get_mut(&mut backend.shared).unwrap().host =
                    HostDetection::Stub(Arc::new(move |app: &CraftApp| (app.id == APP).then(host_flatpak)));
            }
            let shared: Arc<Mutex<Option<std::sync::Weak<Shared>>>> = Arc::new(Mutex::new(None));
            let shared_for_waker = shared.clone();
            let paths = backend.paths.clone();
            let (sent, received) = mpsc::channel();
            Arc::get_mut(&mut backend.shared).unwrap().waker = Arc::new(move || {
                let Some(shared) = shared_for_waker.lock().unwrap().as_ref().and_then(std::sync::Weak::upgrade) else {
                    return;
                };
                let finished = shared.events.lock().unwrap().iter().any(|event| matches!(event, Event::JobFinished { app, .. } if app == APP));
                if finished {
                    let busy = shared.jobs.lock().unwrap().contains_key(APP);
                    let plan = shared.download_sizes.lock().unwrap().get(APP).and_then(|cached| cached.plan);
                    let options = shared.options.lock().unwrap().clone();
                    let current = planned_download(CraftApp::by_id(APP).unwrap(), &shared, &paths, Some(platform), &options)
                        .map(|(_, kind, size)| (kind, size));
                    let _ = sent.send((busy, plan, current));
                }
            });
            *shared.lock().unwrap() = Some(Arc::downgrade(&backend.shared));

            backend.start_job(APP, Work::Uninstall);
            // Generous for a loaded machine; the job itself takes a few milliseconds.
            let (busy, plan, current) = received.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(!busy, "host copy: {host_copy}");
            assert_eq!(plan, current, "JobFinished observers need the final download plan (host copy: {host_copy})");
            if !host_copy {
                assert!(matches!(plan, Some((_, 3))), "{plan:?}");
            }
            assert_eq!(backend.download_size(APP), plan);
        }
    }

    /// Puts the planned download on disk, as a failed install leaves it.
    fn keep_file(backend: &NativeBackend) -> std::path::PathBuf {
        let app = CraftApp::by_id(APP).unwrap();
        let (dest, _, size) = planned_download(app, &backend.shared, &backend.paths, backend.platform, &BackendOptions::default()).unwrap();
        std::fs::create_dir_all(backend.paths.downloads()).unwrap();
        std::fs::write(&dest, vec![0u8; size as usize]).unwrap();
        dest
    }

    /// A download the connection stopped says Resume exactly when the card can offer it: when part
    /// of the file is on disk. Without a byte it is a failure that names no such button (#576).
    #[test]
    fn a_stopped_download_offers_resume_only_with_part_of_the_file_on_disk() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        let app = CraftApp::by_id(APP).unwrap();
        let (dest, _, size) = planned_download(app, &backend.shared, &backend.paths, backend.platform, &BackendOptions::default()).unwrap();
        let part = http::part_path(&dest, size);
        std::fs::create_dir_all(backend.paths.downloads()).unwrap();
        let mut ends = |error: &str| {
            report_partial(app, &backend.shared, &backend.paths, backend.platform);
            let on_card = backend.poll().into_iter().rev().find_map(|e| match e {
                Event::Paused { app, download } if app == APP => Some(download.is_some()),
                _ => None,
            });
            (on_card, pause_or_failure(error.into(), app, &backend.shared, &backend.paths, backend.platform))
        };

        // The connection was never made, or it dropped before the first byte.
        assert_eq!(ends(PAUSED_BY_CONNECTION), (Some(false), NOTHING_DOWNLOADED.to_string()));
        std::fs::write(&part, []).unwrap();
        assert_eq!(ends(PAUSED_BY_CONNECTION).1, NOTHING_DOWNLOADED);
        assert_eq!(ends(CANCELLED).1, CANCELLED, "only a pause by the connection is reworded");

        std::fs::write(&part, [0u8]).unwrap();
        assert_eq!(ends(PAUSED_BY_CONNECTION), (Some(true), PAUSED_BY_CONNECTION.to_string()));
    }

    /// A report uses the settings as they are when it is worked out, not as the worker that sends
    /// it found them. A worker that started before the preferred format changed (and, before this
    /// was fixed, carried the settings it started with) waits behind a report in progress; by the
    /// time it reports, the kept MSI is no longer the file an install would use, and its report is
    /// the last word. (Windows only: it has two formats to choose between.)
    #[cfg(windows)]
    #[test]
    fn a_kept_download_report_follows_the_current_settings() {
        let platform = Platform { os: Os::Windows, arch: Arch::X64 };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        *backend.shared.options.lock().unwrap() = BackendOptions { kinds: vec![PackageKind::Msi], ..Default::default() };
        let app = CraftApp::by_id(APP).unwrap();
        let options = backend.shared.options.lock().unwrap().clone();
        let (dest, _, size) = planned_download(app, &backend.shared, &backend.paths, backend.platform, &options).unwrap();
        std::fs::create_dir_all(backend.paths.downloads()).unwrap();
        std::fs::write(&dest, vec![0u8; size as usize]).unwrap();
        assert_eq!(ready(&mut backend), Some(true), "the kept MSI is the planned file");

        // A report is in progress; an older worker starts and waits behind it.
        let in_progress = backend.shared.planning.lock().unwrap();
        let (shared, paths) = (backend.shared.clone(), backend.paths.clone());
        let older = std::thread::spawn(move || report_partial(app, &shared, &paths, Some(platform)));
        // The preferred format changes while it waits, then the report in progress finishes.
        backend.shared.options.lock().unwrap().kinds = vec![PackageKind::PortableZip];
        drop(in_progress);
        older.join().unwrap();
        assert_eq!(last_ready(backend.poll()), Some(false), "the older worker's report has the new settings: a portable zip is planned");
    }

    #[test]
    fn download_size_reads_the_cached_plan_and_reports_clear_missing_assets() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        assert_eq!(backend.download_size(APP), None);
        ready(&mut backend);
        let (kind, size) = backend.download_size(APP).unwrap();
        assert_eq!(size, 3);
        assert_eq!(backend.download_size("unknown"), None);

        let mut latest = release("0.6.0");
        for asset in &mut latest.assets {
            asset.size = 0;
        }
        backend.shared.latest.lock().unwrap().insert(APP.to_string(), latest);
        // Reading from a frame neither discovers installers nor replans the download.
        assert_eq!(backend.download_size(APP), Some((kind, 3)));
        ready(&mut backend);
        assert_eq!(backend.download_size(APP), Some((kind, 0)));

        backend.shared.latest.lock().unwrap().insert(APP.to_string(), Release::default());
        ready(&mut backend);
        assert_eq!(backend.download_size(APP), None);
    }

    #[cfg(windows)]
    #[test]
    fn download_size_respects_preferences_and_the_installed_package_format() {
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), Platform { os: Os::Windows, arch: Arch::X64 }, None);
        let mut latest = release("0.5.0");
        for asset in &mut latest.assets {
            asset.size = if asset.name.ends_with(".msi") { 100 } else { 200 };
        }
        backend.shared.latest.lock().unwrap().insert(APP.to_string(), latest);
        // A worker started planning the default MSI before the user chose portable ZIP.
        let old_revision = backend.shared.download_revision(APP);
        let options = BackendOptions { kinds: vec![PackageKind::PortableZip], ..Default::default() };
        backend.send(Command::Configure(options));
        // Configuration now replans off the UI thread; observe the new answer before testing stale reports.
        wait_until(|| backend.download_size(APP) == Some((PackageKind::PortableZip, 200)));
        backend.poll();
        assert!(!backend.shared.report_download(APP, old_revision, Some((PackageKind::Msi, 100)), None, None, false));
        assert!(!backend.poll().iter().any(|event| matches!(event, Event::Paused { app, .. } | Event::ReadyToInstall { app, .. } if app == APP)));
        assert_eq!(backend.download_size(APP), Some((PackageKind::PortableZip, 200)));
        backend.shared.installed.lock().unwrap().insert(
            APP.to_string(),
            Installed {
                version: None,
                source: InstallSource::Msi,
                location: r"C:\Apps\PhotoCraft\photocraft.exe".into(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            },
        );
        report_partial(CraftApp::by_id(APP).unwrap(), &backend.shared, &backend.paths, backend.platform);
        assert_eq!(backend.download_size(APP), Some((PackageKind::Msi, 100)));
    }

    #[test]
    fn a_plan_report_retries_when_a_release_changes_while_it_is_worked_out() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        let shared: Arc<Mutex<Option<std::sync::Weak<Shared>>>> = Arc::new(Mutex::new(None));
        let shared_for_waker = shared.clone();
        let changed = AtomicBool::new(false);
        Arc::get_mut(&mut backend.shared).unwrap().waker = Arc::new(move || {
            // The installability publication is between capturing the revision and the plan.
            if !changed.swap(true, Ordering::SeqCst) {
                let shared = shared_for_waker.lock().unwrap().as_ref().unwrap().upgrade().unwrap();
                let mut latest = release("0.6.0");
                for asset in &mut latest.assets {
                    asset.size = 300;
                }
                shared.store_latest(APP, &latest);
            }
        });
        *shared.lock().unwrap() = Some(Arc::downgrade(&backend.shared));

        report_partial(CraftApp::by_id(APP).unwrap(), &backend.shared, &backend.paths, Some(platform));
        assert_eq!(backend.download_size(APP).map(|(_, size)| size), Some(300));
        let events = backend.poll();
        assert!(events.iter().any(|e| matches!(e, Event::Paused { app, download: None } if app == APP)));
        assert_eq!(last_ready(events), Some(false));
    }

    #[test]
    fn a_new_release_rejects_a_slow_workers_older_download_size() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        ready(&mut backend);
        let old_plan = backend.download_size(APP);
        let old_revision = backend.shared.download_revision(APP);
        let mut latest = release("0.6.0");
        for asset in &mut latest.assets {
            asset.size = 300;
        }
        check_app(
            CraftApp::by_id(APP).unwrap(),
            Some(LatestRelease::Found(latest)),
            Origin::GitHub,
            CraftApp::by_id(APP).unwrap().repo,
            &backend.shared,
            &backend.paths,
            backend.platform,
        );
        assert_eq!(backend.download_size(APP), None);
        ready(&mut backend);
        let fresh = backend.download_size(APP).unwrap();
        assert_eq!(fresh.1, 300);
        backend.poll();
        assert!(!backend.shared.report_download(APP, old_revision, old_plan, None, None, false));
        assert!(backend.poll().is_empty());
        assert_eq!(backend.download_size(APP), Some(fresh));
    }

    #[test]
    fn a_kept_download_is_reported_and_can_be_thrown_away() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        assert_eq!(ready(&mut backend), Some(false));
        let dest = keep_file(&backend);
        assert_eq!(ready(&mut backend), Some(true));

        backend.send(Command::Cancel { app: APP.to_string() });
        assert!(!dest.exists());
        assert_eq!(last_ready(backend.poll()), Some(false));
    }

    #[test]
    fn a_kept_download_is_not_thrown_away_while_the_downloads_folder_is_being_changed() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        let dest = keep_file(&backend);
        assert_eq!(ready(&mut backend), Some(true));

        // A move or clear holds the folder, and may be carrying this very file.
        let moving = crate::cache_gate::change(&backend.paths).unwrap();
        backend.send(Command::Cancel { app: APP.to_string() });
        assert!(dest.exists());
        let events = backend.poll();
        assert!(events.iter().any(|event| matches!(event, Event::Notice { result: Err(_), .. })), "the person is told it is busy");
        assert_eq!(last_ready(events), None, "a download that was kept is not reported as gone");

        drop(moving);
        backend.send(Command::Cancel { app: APP.to_string() });
        assert!(!dest.exists());
        assert!(crate::cache_gate::change(&backend.paths).is_ok(), "Cancel gave the folder back");
    }

    #[test]
    fn nightly_cancel_preserves_reported_target_across_invalidation() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared();
        let target = (dir.path().join("kept"), 3);
        std::fs::write(&target.0, b"old").unwrap();
        let revision = shared.download_revision(APP);
        assert!(shared.report_download(APP, revision, None, Some(target.clone()), None, true));
        shared.invalidate_download_size(APP);
        assert_eq!(shared.download_sizes.lock().unwrap()[APP].target.as_ref(), Some(&target));
        shared.events.lock().unwrap().clear();
        shared.cancel_reported_download(APP, target.clone(), 0);
        assert!(!target.0.exists());
        assert_eq!(last_ready(std::mem::take(&mut *shared.events.lock().unwrap())), Some(false));
    }

    #[test]
    fn nightly_cancel_does_not_clear_a_new_reported_target() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared();
        let old = (dir.path().join("old"), 3);
        let new = (dir.path().join("new"), 3);
        std::fs::write(&old.0, b"old").unwrap();
        std::fs::write(&new.0, b"new").unwrap();
        let revision = shared.download_revision(APP);
        assert!(shared.report_download(APP, revision, None, Some(old.clone()), None, true));
        shared.invalidate_download_size(APP);
        let revision = shared.download_revision(APP);
        assert!(shared.report_download(APP, revision, None, Some(new.clone()), None, true));
        shared.events.lock().unwrap().clear();
        shared.cancel_reported_download(APP, old.clone(), 0);
        assert!(!old.0.exists());
        assert!(new.0.exists());
        assert!(shared.events.lock().unwrap().is_empty());
        assert_eq!(shared.download_sizes.lock().unwrap()[APP].target.as_ref(), Some(&new));
    }

    #[test]
    fn nightly_cancel_does_not_delete_a_later_jobs_kept_download() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = shared();
        state.channel = artcraft_launcher_core::nightly::InstallChannel::Nightly;
        let shared = Arc::new(state);
        let target = (dir.path().join("kept"), 3);
        std::fs::write(&target.0, b"old").unwrap();
        let revision = shared.download_revision(APP);
        assert!(shared.report_download(APP, revision, None, Some(target.clone()), None, true));
        let generation = shared.job_revision(APP);
        assert!(shared.reserve_job(APP, Arc::new(Stop::default())) == Admission::Reserved);
        let guard = JobGuard { shared: shared.clone(), app_id: APP.to_string(), completion: None };
        std::fs::write(&target.0, b"new").unwrap();
        assert!(shared.report_download(APP, revision, None, Some(target.clone()), None, true));
        drop(guard);
        shared.events.lock().unwrap().clear();
        shared.cancel_reported_download(APP, target.clone(), generation);
        assert_eq!(std::fs::read(&target.0).unwrap(), b"new");
        assert!(shared.events.lock().unwrap().is_empty());
    }

    #[test]
    fn changing_the_settings_reports_kept_downloads_again() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        keep_file(&backend);
        assert_eq!(ready(&mut backend), Some(true));
        // The planned file changed under the UI; only a new report can tell it.
        backend.shared.latest.lock().unwrap().insert(APP.to_string(), release("0.6.0"));
        backend.send(Command::Configure(BackendOptions::default()));
        // Worked out off the UI thread: the report follows shortly.
        let mut seen = None;
        wait_until(|| {
            seen = last_ready(backend.poll()).or(seen);
            seen.is_some()
        });
        assert_eq!(seen, Some(false));
    }

    #[test]
    fn an_unchanged_refresh_keeps_the_download_size_while_other_results_wait() {
        struct Unchanged {
            saving: mpsc::Sender<()>,
            finish: Mutex<mpsc::Receiver<()>>,
        }
        impl ReleaseSource for Unchanged {
            fn latest(&self, query: &ReleaseQuery, _prereleases: bool) -> Answer {
                let latest = if CraftApp::by_id(APP).is_some_and(|app| app.repo == query.repo) {
                    LatestRelease::Found(release("0.5.0"))
                } else {
                    LatestRelease::None
                };
                Answer { latest, source: Source::GitHubApi }
            }
            fn cached(&self, _query: &ReleaseQuery, _prereleases: bool) -> Option<LatestRelease> {
                None
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {
                let _ = self.saving.send(());
                // Disconnecting the sender also releases this gate if the test panics.
                let _ = self.finish.lock().unwrap().recv();
            }
        }
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (saving, saved) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        let mut backend = backend(dir.path(), platform, Some(Arc::new(Unchanged { saving, finish: Mutex::new(finished) })));
        backend.http = Some(Http::new().unwrap());
        backend.shared.options.lock().unwrap().prereleases = true;
        ready(&mut backend);
        let before = backend.download_size(APP);
        assert!(before.is_some());
        let (wake, waking) = mpsc::channel();
        Arc::get_mut(&mut backend.shared).unwrap().waker = Arc::new(move || {
            let _ = wake.send(());
        });

        backend.send(Command::CheckForUpdates { force: true });
        saved.recv_timeout(Duration::from_secs(20)).unwrap();
        // Latest was delivered, but the batch's final report_partial loop cannot run yet.
        let during = backend.download_size(APP);
        let pending = backend.poll();
        drop(finish);
        let mut complete = false;
        while !complete {
            waking.recv_timeout(Duration::from_secs(20)).unwrap();
            complete = backend.poll().iter().any(|event| matches!(event, Event::CheckFinished { .. }));
        }
        assert!(pending.iter().any(|event| matches!(event, Event::Latest { app, latest: LatestRelease::Found(_), .. } if app == APP)));
        assert!(!pending.iter().any(|event| matches!(event, Event::CheckFinished { .. })));
        assert_eq!(during, before, "an identical release must keep its known size throughout Refresh");
    }

    #[test]
    fn unchanged_detection_keeps_the_plan_but_a_changed_copy_rejects_old_reports() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        ready(&mut backend);
        let plan = backend.download_size(APP);
        let revision = backend.shared.download_revision(APP);
        publish_detected(CraftApp::by_id(APP).unwrap(), None, &backend.shared, Some(platform));
        assert_eq!(backend.download_size(APP), plan);

        publish_detected(CraftApp::by_id(APP).unwrap(), Some(copy("0.4.0")), &backend.shared, Some(platform));
        assert_eq!(backend.download_size(APP), None);
        assert!(!backend.shared.report_download(APP, revision, plan, None, None, false));
        let revision = backend.shared.download_revision(APP);
        assert!(backend.shared.report_download(APP, revision, plan, None, None, false));
        publish_detected(CraftApp::by_id(APP).unwrap(), Some(copy("0.4.0")), &backend.shared, Some(platform));
        assert_eq!(backend.download_size(APP), plan);

        publish_detected(CraftApp::by_id(APP).unwrap(), Some(copy("0.5.0")), &backend.shared, Some(platform));
        assert_eq!(backend.download_size(APP), None);
        assert!(!backend.shared.report_download(APP, revision, plan, None, None, false));
    }

    #[test]
    fn the_settings_reach_the_file_the_apps_read() {
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, None);
        let mut options = BackendOptions::default();
        options.versions.insert("pdfcraft".into(), VersionTrack::Pinned("v0.13.0".into()));
        backend.send(Command::Configure(options));
        let pins = craft_update::pins::Pins::load(&dir.path().join("versions.json"));
        assert_eq!(pins.track("pdfcraft"), Some(craft_update::pins::VersionTrack::Pinned("v0.13.0".into())));
        backend.send(Command::Configure(BackendOptions::default()));
        let pins = craft_update::pins::Pins::load(&dir.path().join("versions.json"));
        assert_eq!(pins.choice("pdfcraft"), craft_update::pins::Choice::Stable);
    }

    #[test]
    fn a_check_that_finds_a_newer_release_ends_the_retry_offer() {
        struct Newer;
        impl ReleaseSource for Newer {
            fn latest(&self, query: &ReleaseQuery, _prereleases: bool) -> crate::source::Answer {
                let found = CraftApp::by_id(APP).is_some_and(|a| a.repo == query.repo);
                let latest = if found { LatestRelease::Found(release("0.6.0")) } else { LatestRelease::None };
                crate::source::Answer { latest, source: Source::GitHubApi }
            }
            fn cached(&self, _query: &ReleaseQuery, _prereleases: bool) -> Option<LatestRelease> {
                None
            }
            fn rate_limited_until(&self) -> Option<i64> {
                None
            }
            fn save(&self) {}
        }
        let Some(platform) = native_platform() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut backend = backend(dir.path(), platform, Some(Arc::new(Newer)));
        // A check needs a client; with pre-releases on it asks only `Newer`, never ArtCraft's API.
        backend.http = Some(Http::new().unwrap());
        backend.shared.options.lock().unwrap().prereleases = true;
        keep_file(&backend);
        assert_eq!(ready(&mut backend), Some(true));

        backend.send(Command::CheckForUpdates { force: true });
        let mut events = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !events.iter().any(|e| matches!(e, Event::CheckFinished { .. })) {
            assert!(Instant::now() < deadline, "the check never finished");
            std::thread::sleep(Duration::from_millis(10));
            events.extend(backend.poll());
        }
        assert_eq!(last_ready(events), Some(false));
    }

    fn copy(v: &str) -> Installed {
        Installed {
            version: version::parse(v),
            source: InstallSource::Deb,
            location: String::new(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        }
    }

    #[test]
    fn a_failed_job_counts_as_installed_only_when_the_new_version_arrived() {
        let latest = version::parse("0.5.0").unwrap();
        // One app of a shared installer call went in before another failed the call.
        assert!(landed(Some(&copy("0.4.1")), Some(&copy("0.5.0")), &latest));
        assert!(landed(None, Some(&copy("0.5.0")), &latest));
        // Nothing changed, so the error stands.
        assert!(!landed(Some(&copy("0.4.1")), Some(&copy("0.4.1")), &latest));
        assert!(!landed(None, None, &latest));
        // It was current before the job ran: the job did not install it.
        assert!(!landed(Some(&copy("0.5.0")), Some(&copy("0.5.0")), &latest));
        // A copy whose version can't be read proves nothing.
        let unreadable = Installed { version: None, ..copy("0.5.0") };
        assert!(!landed(Some(&copy("0.4.1")), Some(&unreadable), &latest));
    }

    #[test]
    fn only_a_failed_shared_call_can_count_as_installed() {
        let latest = version::parse("0.5.0").unwrap();
        let (before, after) = (Some(copy("0.4.1")), Some(copy("0.5.0")));
        let landed_after = |error: &str| landed_despite(error, before.as_ref(), after.as_ref(), &latest);
        // An app's own failure stands, even if its new version shows up (an MSI or AppImage that
        // reported an error, a cancelled or dismissed prompt, a pause).
        let paused = artcraft_launcher_core::protocol::PAUSED;
        for error in [
            "the Windows Installer stopped with error 1603",
            "couldn't copy the AppImage",
            CANCELLED,
            INSTALL_CANCELLED,
            paused,
            PAUSED_BY_CONNECTION,
        ] {
            assert!(!landed_after(error), "{error}");
        }
        // A call shared with other apps may have installed this one before it failed.
        let shared = "the system installer stopped with error 100 while handling 2 apps together. Try them one at a time.";
        assert_eq!(landed_after(shared), cfg!(target_os = "linux"));
        assert!(!landed_despite(shared, before.as_ref(), before.as_ref(), &latest));
    }

    #[test]
    fn the_launcher_gives_up_waiting_and_names_the_busy_apps() {
        let jobs = Mutex::new(HashMap::new());
        for id in [LAUNCHER_ID, "photocraft"] {
            jobs.lock().unwrap().insert(id.to_string(), Arc::new(Stop::default()));
        }
        let restarting = AtomicBool::new(false);
        let error = claim_restart(&jobs, &restarting, &Stop::default(), Duration::from_millis(300), &mut || {}).unwrap_err();
        assert!(error.contains("PhotoCraft was still installing") && error.contains("cancel it"), "{error}");
        assert!(!restarting.load(Ordering::SeqCst));
        assert!(restart_blocked(vec!["WordCraft", "FilmCraft"]).contains("FilmCraft, WordCraft were still installing"));
    }

    #[test]
    fn the_launcher_restarts_only_once_every_other_job_has_ended() {
        let jobs = Mutex::new(HashMap::new());
        for id in [LAUNCHER_ID, "photocraft", "filmcraft"] {
            jobs.lock().unwrap().insert(id.to_string(), Arc::new(Stop::default()));
        }
        let restarting = AtomicBool::new(false);
        let stop = Stop::default();
        let (waiting, waits) = mpsc::channel();
        std::thread::scope(|scope| {
            let (jobs, restarting, stop) = (&jobs, &restarting, &stop);
            let claim = scope.spawn(move || claim_restart(jobs, restarting, stop, RESTART_WAIT, &mut || waiting.send(()).unwrap()));
            waits.recv().unwrap();
            // One install ends; another is still running or queued.
            jobs.lock().unwrap().remove("photocraft");
            std::thread::sleep(Duration::from_millis(250));
            assert!(!claim.is_finished() && !restarting.load(Ordering::SeqCst));
            jobs.lock().unwrap().remove("filmcraft");
            assert_eq!(claim.join().unwrap(), Ok(()));
        });
        assert!(restarting.load(Ordering::SeqCst));
        assert!(waits.try_recv().is_err(), "it says it is waiting once");

        // With nothing else running there is nothing to wait for.
        let restarting = AtomicBool::new(false);
        assert_eq!(claim_restart(&jobs, &restarting, &stop, RESTART_WAIT, &mut || panic!("it never waits")), Ok(()));
        assert!(restarting.load(Ordering::SeqCst));
    }

    #[test]
    fn a_cancelled_launcher_update_stops_waiting_and_claims_nothing() {
        let jobs =
            Mutex::new(HashMap::from([(LAUNCHER_ID.to_string(), Arc::new(Stop::default())), ("photocraft".to_string(), Arc::new(Stop::default()))]));
        let restarting = AtomicBool::new(false);
        let stop = Stop::default();
        let (waiting, waits) = mpsc::channel();
        std::thread::scope(|scope| {
            let (jobs, restarting, stop) = (&jobs, &restarting, &stop);
            let claim = scope.spawn(move || claim_restart(jobs, restarting, stop, RESTART_WAIT, &mut || waiting.send(()).unwrap()));
            waits.recv().unwrap();
            stop.cancel();
            assert_eq!(claim.join().unwrap(), Err(CANCELLED.to_string()));
        });
        assert!(!restarting.load(Ordering::SeqCst));
    }

    #[test]
    fn a_launcher_release_without_a_file_for_this_copy_is_offered_as_a_download() {
        use crate::self_update::Install;
        // ArtCraft Launcher v0.17.0's macOS file: the disk image only.
        let name = "artcraft-launcher-0.17.0-macos-universal.dmg";
        let release = Release {
            assets: vec![Asset { name: name.into(), size: 1, url: format!("https://example.invalid/{name}"), sha256: None }],
            ..Release::default()
        };
        let mac = Platform { os: Os::MacOs, arch: Arch::Arm64 };
        for (install, updates) in
            [(Install::MacApp("/Applications/ArtCraft Launcher.app".into()), true), (Install::Standalone("/tmp/artcraft-launcher".into()), false)]
        {
            let dir = tempfile::tempdir().unwrap();
            let mut backend = backend(dir.path(), mac, None);
            backend.shared.self_install.set(Some(install.clone())).unwrap();
            backend.shared.self_updating.set(true).unwrap();
            *backend.shared.launcher_release.lock().unwrap() = Some((release.clone(), String::new()));
            assert_eq!(backend.capabilities().self_update, updates, "{install:?}");
            if !updates {
                backend.update_launcher();
                let events = backend.poll();
                assert!(
                    matches!(&events[..], [Event::JobFinished { app, result: Err(_) }] if app == LAUNCHER_ID),
                    "it refuses without starting a download: {events:?}"
                );
                assert!(backend.shared.jobs.lock().unwrap().is_empty());
            }
        }
    }

    /// Extension catalog, featured covers and thumbnail workers wake the UI when they send or
    /// close their reply channels, so the Extensions page does not need to poll at 10 Hz.
    #[test]
    fn extension_workers_wake_the_ui_on_completion() {
        let dir = tempfile::tempdir().unwrap();
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let mut backend = backend(dir.path(), platform, None);
        let (wake_tx, wake_rx) = mpsc::channel();
        Arc::get_mut(&mut backend.shared).unwrap().waker = Arc::new(move || {
            let _ = wake_tx.send(());
        });
        let requests = Arc::new(Mutex::new(Vec::new()));
        let http = Http::new().unwrap().with_test_transport(requests, |url, _| {
            if url.contains("/featured") { Ok(Some(br#"{"items":[]}"#.to_vec())) } else { Ok(Some(br#"{"items":[],"next_offset":null}"#.to_vec())) }
        });
        backend.http = Some(http);

        let catalog = backend.extension_catalog(0).unwrap();
        assert!(catalog.recv_timeout(Duration::from_secs(5)).unwrap().is_ok());
        assert!(wake_rx.recv_timeout(Duration::from_secs(5)).is_ok(), "extension_catalog worker must wake the UI");

        let featured = backend.extension_featured().unwrap();
        assert!(featured.recv_timeout(Duration::from_secs(5)).is_ok());
        assert!(wake_rx.recv_timeout(Duration::from_secs(5)).is_ok(), "extension_featured worker must wake the UI");

        // Offline thumbnail fetch still sends one reply per URL and wakes the UI.
        backend.http = None;
        let thumbs = backend.extension_thumbnails(vec!["https://craft.ing/icon.png".into()]).unwrap();
        let (url, _) = thumbs.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(url, "https://craft.ing/icon.png");
        assert!(wake_rx.recv_timeout(Duration::from_secs(5)).is_ok(), "extension_thumbnails worker must wake the UI");
    }
}

#[cfg(test)]
thread_local! { static REVIEW_BEFORE_MANIFEST_SAVE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None); }
#[cfg(test)]
pub(crate) fn review_before_manifest_save() {
    REVIEW_BEFORE_MANIFEST_SAVE.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
}

fn nightly_worker_record(
    app: &CraftApp,
    shared: &Shared,
    paths: &Paths,
    platform: Option<Platform>,
) -> Result<(crate::nightly_transaction::Lease, crate::manifest::Record, Platform), String> {
    let platform = platform.ok_or("This nightly platform is not supported.")?;
    let adapter = crate::nightly_profile::for_app(app, platform)?;
    let lease = crate::nightly_transaction::Lease::acquire(paths, adapter)?;
    let manifest = lease.manifest()?;
    let record = manifest.apps.get(app.id).cloned();
    store_nightly_manifest(shared, manifest);
    let record = record.ok_or("No owned nightly copy is recorded.")?;
    Ok((lease, record, platform))
}
fn run_nightly_remove(app: &CraftApp, shared: &Shared, paths: &Paths, platform: Option<Platform>, stop: &Stop) -> Result<String, String> {
    let (lease, record, platform) = nightly_worker_record(app, shared, paths, platform)?;
    let result = crate::nightly::remove(app, &record, paths, platform, stop, &lease, &mut || {
        stop.check()?;
        #[cfg(test)]
        REVIEW_BEFORE_NIGHTLY_PUBLISH.with(|hook| hook.borrow_mut().take().map_or(Ok(()), |hook| hook()))?;
        let manifest = lease.publish(Some(&record), None)?;
        store_nightly_manifest(shared, manifest);
        Ok(())
    });
    store_nightly_manifest(shared, lease.manifest()?);
    result?;
    Ok(format!("{} was removed; its nightly profile was kept", app.name))
}
fn run_nightly_launch(
    app: &CraftApp,
    shared: &Shared,
    paths: &Paths,
    platform: Option<Platform>,
    stop: &Stop,
    args: &[String],
) -> Result<String, String> {
    let (_lease, record, platform) = nightly_worker_record(app, shared, paths, platform)?;
    stop.check()?;
    crate::nightly::launch(app, &record, paths, platform, args, stop)?;
    Ok(format!("{} was opened", app.name))
}

fn store_nightly_manifest(shared: &Shared, manifest: Manifest) {
    let _reporting = shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
    *shared.manifest.lock().unwrap_or_else(PoisonError::into_inner) = manifest;
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct NightlySelection {
    release: Release,
    asset: Asset,
    kind: PackageKind,
    generation: u64,
}

fn selected_nightly(app: &CraftApp, shared: &Shared, platform: Platform) -> Result<NightlySelection, String> {
    let options = shared.options.lock().unwrap_or_else(PoisonError::into_inner);
    let state = shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
    nightly_selection_with_state(app, shared, platform, &options, &state)
}

fn nightly_selection_with_state(
    app: &CraftApp,
    shared: &Shared,
    platform: Platform,
    options: &BackendOptions,
    state: &crate::nightly_lookup::State,
) -> Result<NightlySelection, String> {
    nightly_selection_impl(app, shared, platform, options, state, true)
}

fn nightly_selection_impl(
    app: &CraftApp,
    shared: &Shared,
    platform: Platform,
    options: &BackendOptions,
    state: &crate::nightly_lookup::State,
    enforce_retry: bool,
) -> Result<NightlySelection, String> {
    if !options.nightly_enabled {
        return Err("Developer build installs and updates are off. Retained copies and data are kept.".into());
    }
    if !state.fresh_build(&crate::nightly_lookup::key(app, platform), crate::now()) {
        return Err("The Developer Builds catalog selection is stale or unavailable. Refresh before installing.".into());
    }
    let listing = shared
        .nightly_listings
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(app.id)
        .cloned()
        .filter(|listing| listing.fresh(crate::now()))
        .ok_or("No current signed catalog build is available. Refresh before installing.")?;
    if state.record(&crate::nightly_lookup::key(app, platform)).tag.as_deref() != Some(listing.release.tag.as_str()) {
        return Err("The cached Developer Build does not match the last catalog check. Refresh before installing.".into());
    }
    if enforce_retry && state.record(&crate::nightly_lookup::key(app, platform)).verification_retry(&listing.release.tag, crate::now()).is_some() {
        return Err(
            "Verification of this Developer Build is waiting for the server’s retry deadline. Refreshing the catalog does not bypass that wait."
                .into(),
        );
    }
    let existing = shared.installed.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned();
    let record = shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.get(app.id).cloned();
    let (asset, kind) =
        listed_nightly_package(app, &listing.release, platform, options, existing.as_ref(), record.as_ref(), &shared.last_system_kinds())?;
    Ok(NightlySelection { asset: asset.clone(), kind, release: listing.release, generation: state.generation })
}

struct NightlyDetectionSnapshot {
    record: Option<crate::manifest::Record>,
    revision: u64,
    active: bool,
}
fn nightly_detection_snapshot(shared: &Shared, app: &CraftApp) -> NightlyDetectionSnapshot {
    let _reporting = shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
    let process = shared.lifecycle.jobs.lock().unwrap_or_else(PoisonError::into_inner);
    let key = shared.job_key(app.id);
    let revision = shared.lifecycle.revisions.lock().unwrap_or_else(PoisonError::into_inner).get(&key).copied().unwrap_or_default();
    NightlyDetectionSnapshot {
        record: shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.get(app.id).cloned(),
        revision,
        active: process.contains_key(&key),
    }
}
fn nightly_detection_result(
    app: &CraftApp,
    snapshot: &NightlyDetectionSnapshot,
    paths: &Paths,
    platform: Option<Platform>,
) -> Result<Option<Installed>, String> {
    crate::nightly_profile::validate_paths(paths)?;
    snapshot
        .record
        .as_ref()
        .map(|record| crate::nightly::owned_installation(app, record, paths, platform.ok_or("The retained Nightly platform is unavailable.")?))
        .transpose()
}

fn publish_nightly_detection_result(
    app: &CraftApp,
    snapshot: &NightlyDetectionSnapshot,
    found: Result<Option<Installed>, String>,
    shared: &Shared,
    platform: Option<Platform>,
) -> bool {
    let (found, error) = match found {
        Ok(found) => (found, None),
        Err(error) => (None, Some(error)),
    };
    let published = publish_nightly_detection(app, snapshot, found, shared, platform);
    // Do not report a staged-away executable or an obsolete manifest as a broken retained copy.
    if published && let Some(error) = error {
        shared.emit(Event::Notice { app: app.id.into(), result: Err(error) });
    }
    published
}

fn publish_nightly_detection(
    app: &CraftApp,
    snapshot: &NightlyDetectionSnapshot,
    found: Option<Installed>,
    shared: &Shared,
    platform: Option<Platform>,
) -> bool {
    let _reporting = shared.reporting.lock().unwrap_or_else(PoisonError::into_inner);
    let process = shared.lifecycle.jobs.lock().unwrap_or_else(PoisonError::into_inner);
    let key = shared.job_key(app.id);
    let revision = shared.lifecycle.revisions.lock().unwrap_or_else(PoisonError::into_inner).get(&key).copied().unwrap_or_default();
    if snapshot.active
        || process.contains_key(&key)
        || snapshot.revision != revision
        || shared.manifest.lock().unwrap_or_else(PoisonError::into_inner).apps.get(app.id) != snapshot.record.as_ref()
    {
        return false;
    }
    shared.store_detected(app.id, found.as_ref());
    let installable = installable_event(app, shared, platform, None);
    shared.emit_all(installable.into_iter().chain([Event::Detected { app: app.id.to_owned(), installed: found }]));
    true
}

#[cfg(test)]
type ReviewDetectionHook = Box<dyn FnOnce(bool) + Send>;
#[cfg(test)]
type ReviewManifestReplaceHook = Box<dyn FnOnce() -> Result<(), String>>;
#[cfg(test)]
thread_local! {
    static REVIEW_AFTER_SCHEDULING_FAILURE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static REVIEW_AFTER_JOB_COMPLETION: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static REVIEW_AFTER_MANIFEST_REPLACE: std::cell::RefCell<Option<ReviewManifestReplaceHook>> = std::cell::RefCell::new(None);
    static REVIEW_BEFORE_NIGHTLY_PUBLISH: std::cell::RefCell<Option<ReviewManifestReplaceHook>> = std::cell::RefCell::new(None);
    static REVIEW_AFTER_MANIFEST_SCRATCH_CREATED: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static REVIEW_AFTER_STAGE_REMOVED: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
}
#[cfg(test)]
pub(crate) fn review_after_manifest_replace() -> Result<(), String> {
    REVIEW_AFTER_MANIFEST_REPLACE.with(|hook| hook.borrow_mut().take().map_or(Ok(()), |hook| hook()))
}
#[cfg(test)]
pub(crate) fn review_after_stage_removed() {
    REVIEW_AFTER_STAGE_REMOVED.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
}

#[cfg(test)]
pub(crate) fn review_after_manifest_scratch_created() {
    REVIEW_AFTER_MANIFEST_SCRATCH_CREATED.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
}

#[cfg(test)]
#[path = "backend_shared_selection_tests.rs"]
mod shared_selection_tests;

#[cfg(test)]
#[path = "backend_nightly_catalog_demand_tests.rs"]
mod nightly_catalog_demand_tests;

#[cfg(feature = "test-support")]
#[path = "backend_test_support.rs"]
pub mod test_support;

#[cfg(test)]
fn review_after_scheduling_failure() {
    REVIEW_AFTER_SCHEDULING_FAILURE.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
}
