//! What the UI knows about each app.

use artcraft_launcher_core::platform::{Platform, pick_asset};
use artcraft_launcher_core::protocol::{Blocker, InstallFailure, JobPhase, LatestRelease, PausedDownload};
use artcraft_launcher_core::release::Release;
use artcraft_launcher_core::status::{self, AppStatus, Latest};
use artcraft_launcher_core::{CraftApp, Installed};

use crate::i18n::{fmt, t};

/// Stable UI states shared by the catalog and the details sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferState {
    Available,
    Downloading,
    Paused,
    Interrupted,
    Installing,
    Ready,
}

#[derive(Clone, Debug)]
pub struct AppEntry {
    pub app: &'static CraftApp,
    pub(crate) downloads_label: Option<String>,
    pub latest: Option<LatestRelease>,
    pub installed: Option<Installed>,
    /// Detection has answered at least once.
    pub detected: bool,
    pub job: Option<JobPhase>,
    /// The service `latest` came from.
    pub origin: Option<artcraft_launcher_core::protocol::Origin>,
    /// A download waiting to be resumed.
    pub paused: Option<PausedDownload>,
    pub interrupted: bool,
    /// A finished download waiting for another try at installing it.
    pub ready: bool,
    pub ready_id: u64,
    /// The backend's word on whether an install of the latest release over the installed copy
    /// would go ahead ([`Event::Installable`](artcraft_launcher_core::protocol::Event::Installable));
    /// `None` where it gives none (the web build), and then [`Self::has_download`] decides. Only
    /// read while a copy is installed.
    pub installable: Option<bool>,
    /// What stopped the last install or update, shown until the next try or until the installed
    /// copy changes ([`Event::Blocked`](artcraft_launcher_core::protocol::Event::Blocked)).
    pub blocked: Option<InstallFailure>,
}

impl AppEntry {
    pub fn transfer_state(&self) -> TransferState {
        match self.job {
            Some(JobPhase::Installing | JobPhase::Verifying | JobPhase::Waiting | JobPhase::Removing) => TransferState::Installing,
            Some(_) => TransferState::Downloading,
            None if self.interrupted => TransferState::Interrupted,
            None if self.paused.is_some() => TransferState::Paused,
            None if self.installed.is_some() => TransferState::Ready,
            None => TransferState::Available,
        }
    }

    pub fn transfer_progress(&self) -> Option<f32> {
        let (done, total) = match self.job {
            Some(JobPhase::Downloading { done, total } | JobPhase::Reconnecting { done, total }) => (done, total),
            _ => self.paused.map(|p| (p.done, p.total))?,
        };
        (total > 0).then(|| (done as f32 / total as f32).clamp(0.0, 1.0))
    }

    pub fn new(app: &'static CraftApp) -> Self {
        Self {
            app,
            downloads_label: None,
            latest: None,
            installed: None,
            detected: false,
            job: None,
            origin: None,
            paused: None,
            interrupted: false,
            ready: false,
            ready_id: 0,
            installable: None,
            blocked: None,
        }
    }

    pub fn release(&self) -> Option<&Release> {
        match &self.latest {
            Some(LatestRelease::Found(r)) => Some(r),
            _ => None,
        }
    }

    /// Whether the latest release has something for `platform`.
    pub fn has_download(&self, platform: Option<Platform>) -> bool {
        let (Some(r), Some(p)) = (self.release(), platform) else { return false };
        let stems: Vec<&str> = self.app.stems().collect();
        let kinds: Vec<_> = p.download_kinds().iter().copied().filter(|k| self.app.installs(*k)).collect();
        pick_asset(r, &stems, p, &kinds).is_some()
    }

    /// Whether an install of the latest release would go ahead here. Only the backend knows which
    /// package can replace an installed copy (an AppImage with an AppImage) and which copies are
    /// left to whatever installed them, so for an installed copy its answer decides
    /// ([`Self::installable`]); otherwise, whether the release has a download `platform` takes.
    pub fn installs_here(&self, platform: Option<Platform>) -> bool {
        match (&self.installed, self.installable) {
            (Some(_), Some(installable)) => installable,
            _ => self.has_download(platform),
        }
    }

    /// The newer release an installed copy can't be updated to from here, so it isn't offered as
    /// an update. `None` unless a newer release is out, an install wouldn't go ahead, and the copy
    /// isn't one its repository updates (whose own latest the release feed doesn't know).
    pub fn newer_out_of_reach(&self, platform: Option<Platform>) -> Option<String> {
        let installed = self.installed.as_ref().filter(|i| !i.externally_managed)?;
        let newer =
            self.release()?.version.as_ref().zip(installed.version.as_ref()).is_some_and(|(l, i)| artcraft_launcher_core::version::is_update(l, i));
        (newer && !self.installs_here(platform)).then(|| self.latest_label()).flatten()
    }

    pub fn status(&self, platform: Option<Platform>, manage_apps: bool) -> AppStatus {
        if manage_apps && !self.detected {
            return AppStatus::Checking;
        }
        let latest = match &self.latest {
            None => Latest::Pending,
            Some(LatestRelease::Failed(_)) => Latest::Failed,
            Some(LatestRelease::None) => Latest::NoRelease,
            Some(LatestRelease::Found(r)) => Latest::Found { version: r.version.as_ref(), has_asset: self.installs_here(platform) },
        };
        status::status(self.installed.as_ref(), latest)
    }

    /// Whether this app has a separate Nightly channel, is not installed on Stable, and the
    /// release check confirmed there is no stable release available.
    ///
    /// Returns `false` before detection or release checking finishes, when offline or failed,
    /// when a stable copy is already installed, or for community apps without a separate Nightly
    /// channel.
    pub fn is_nightly_only(&self, platform: Option<Platform>, manage_apps: bool) -> bool {
        self.app.has_separate_nightly_channel() && self.status(platform, manage_apps) == AppStatus::NoRelease
    }

    pub fn installed_without_stable_release(&self) -> bool {
        self.installed.is_some() && self.app.has_separate_nightly_channel() && matches!(self.latest, Some(LatestRelease::None))
    }

    pub fn installed_label(&self) -> Option<String> {
        self.installed.as_ref().map(|i| i.version.as_ref().map(ToString::to_string).unwrap_or_else(|| t("Installed").to_string()))
    }

    pub fn latest_label(&self) -> Option<String> {
        self.release().map(Release::version_label)
    }

    pub fn failure(&self) -> Option<&str> {
        match &self.latest {
            Some(LatestRelease::Failed(why)) => Some(why),
            _ => None,
        }
    }
}

/// The colour role of a status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Warn,
    Info,
    Neutral,
    Faint,
}

pub fn status_text(status: &AppStatus, manage_apps: bool) -> (String, Tone) {
    match status {
        AppStatus::Checking => (t("Checking…").to_string(), Tone::Faint),
        AppStatus::Available if manage_apps => (t("Available to install").to_string(), Tone::Info),
        AppStatus::Available => (t("Available").to_string(), Tone::Info),
        AppStatus::UpToDate => (t("Installed · up to date").to_string(), Tone::Good),
        AppStatus::UpdateAvailable => (t("Update available").to_string(), Tone::Warn),
        AppStatus::Installed => (t("Installed").to_string(), Tone::Neutral),
        AppStatus::Unavailable => (t("Not available here").to_string(), Tone::Faint),
        AppStatus::NoRelease => (t("Coming soon").to_string(), Tone::Faint),
    }
}

/// Whether a cause the card names stopped the last try, and whether that try reinstalled the
/// installed version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    No,
    /// The last try installed the version that is installed now.
    Reinstall,
    /// The last try installed something else, or what it installed is unknown.
    Other,
}

/// [`status_text`], but saying so when a download is paused or reconnecting, or, when `stopped`
/// is set, that a cause the card names stopped the last try (a reinstall, for an app that is up
/// to date and whose last try was a retry of the installed version).
pub fn entry_status_text(e: &AppEntry, status: &AppStatus, stopped: Stopped, manage_apps: bool) -> (String, Tone) {
    let reinstall = stopped == Stopped::Reinstall;
    let stopped = stopped != Stopped::No;
    match (e.job, e.paused) {
        (Some(JobPhase::Reconnecting { .. }), _) => (t("Reconnecting…").to_string(), Tone::Warn),
        (Some(JobPhase::Downloading { .. }), _) if status.is_installed() => (t("Updating…").to_string(), Tone::Info),
        (Some(JobPhase::Downloading { .. }), _) => (t("Downloading…").to_string(), Tone::Info),
        (None, Some(_)) if status.is_installed() => (t("Update paused").to_string(), Tone::Warn),
        (None, Some(_)) => (t("Download paused").to_string(), Tone::Warn),
        (None, None) if reinstall && *status == AppStatus::UpToDate => (t("Reinstall stopped").to_string(), Tone::Warn),
        (None, None) if stopped && *status == AppStatus::UpToDate => (t("Install stopped").to_string(), Tone::Warn),
        (None, None) if stopped && status.is_installed() => (t("Update stopped").to_string(), Tone::Warn),
        (None, None) if stopped => (t("Install stopped").to_string(), Tone::Warn),
        _ if *status == AppStatus::NoRelease && e.app.has_separate_nightly_channel() => (t("Nightly only").to_string(), Tone::Info),
        _ => status_text(status, manage_apps),
    }
}

/// The button that tries a stopped install or update again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TryAgain {
    /// The main button's Retry.
    Retry,
    /// A paused download's Resume, which shows in place of the main button.
    Resume,
}

/// What stopped `name`'s last install or update, and what to do before trying again with `again`.
pub fn blocker_text(blocker: Blocker, name: &str, again: TryAgain) -> String {
    let text = match (blocker, again) {
        (Blocker::AppOpen, TryAgain::Retry) => t("{name} or its command-line tool is open. Close it, then press Retry."),
        (Blocker::AppOpen, TryAgain::Resume) => t("{name} or its command-line tool is open. Close it, then press Resume."),
        (Blocker::MaybeAppOpen, TryAgain::Retry) => {
            t("A program with the same name as {name} is running. If it is this copy, close it, then press Retry.")
        }
        (Blocker::MaybeAppOpen, TryAgain::Resume) => {
            t("A program with the same name as {name} is running. If it is this copy, close it, then press Resume.")
        }
        (Blocker::InstallerBusy, TryAgain::Retry) => t("Another installation is in progress. Wait for it to finish, then press Retry."),
        (Blocker::InstallerBusy, TryAgain::Resume) => t("Another installation is in progress. Wait for it to finish, then press Resume."),
        (Blocker::FileInUse, TryAgain::Retry) => t("Another program is using a file of {name}. Close that program, then press Retry."),
        (Blocker::FileInUse, TryAgain::Resume) => t("Another program is using a file of {name}. Close that program, then press Resume."),
        (Blocker::AccessDenied, TryAgain::Retry) => t("Windows denied access to a file of {name}. Check the folder's permissions, then press Retry."),
        (Blocker::AccessDenied, TryAgain::Resume) => {
            t("Windows denied access to a file of {name}. Check the folder's permissions, then press Resume.")
        }
        (Blocker::InstallerFailed, _) => t("The Windows Installer couldn't finish. The details below give its error code."),
        (Blocker::InstallerCondition, _) => t("The installer of {name} stopped at one of its own checks and changed nothing. See the details below."),
        (Blocker::CachedPackageMissing, _) => {
            t("The saved installer of the installed {name} version is missing. Repair that version with msiexec /fv, then try again.")
        }
    };
    fmt(text, &[("name", name)])
}

/// The card's line with the raw details of what stopped an install (error code, file, log, and
/// for a downgrade the error that says what is installed now).
pub fn blocker_details(failure: &InstallFailure) -> String {
    fmt(t("Details: {details}"), &[("details", &failure.details)])
}

/// Sort rank for "by status": things needing attention first.
pub fn status_rank(status: &AppStatus) -> u8 {
    match status {
        AppStatus::UpdateAvailable => 0,
        AppStatus::Installed => 1,
        AppStatus::UpToDate => 2,
        AppStatus::Available => 3,
        AppStatus::Checking => 4,
        AppStatus::Unavailable => 5,
        AppStatus::NoRelease => 6,
    }
}
