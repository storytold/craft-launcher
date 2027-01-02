//! What the UI knows about each app.

use artcraft_launcher_core::platform::{Platform, pick_asset};
use artcraft_launcher_core::protocol::{JobPhase, LatestRelease, PausedDownload};
use artcraft_launcher_core::release::Release;
use artcraft_launcher_core::status::{self, AppStatus, Latest};
use artcraft_launcher_core::{CraftApp, Installed};

use crate::i18n::t;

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
    /// Lifetime downloads of every release of the app's own repo, once the backend has sent it.
    pub(crate) downloads: Option<u64>,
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
    /// The backend's word on whether an install of the latest release over the installed copy
    /// would go ahead ([`Event::Installable`](artcraft_launcher_core::protocol::Event::Installable));
    /// `None` where it gives none (the web build), and then [`Self::has_download`] decides. Only
    /// read while a copy is installed.
    pub installable: Option<bool>,
    /// See [`Event::Running`](artcraft_launcher_core::protocol::Event::Running) and [`Self::can_quit`].
    pub running: bool,
}

impl AppEntry {
    /// Whether to offer Quit: the installed copy is running.
    pub fn can_quit(&self) -> bool {
        self.installed.is_some() && self.running
    }

    pub fn transfer_state(&self) -> TransferState {
        match self.job {
            Some(JobPhase::Installing | JobPhase::Verifying | JobPhase::Waiting | JobPhase::Removing | JobPhase::Moving) => TransferState::Installing,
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
            downloads: None,
            latest: None,
            installed: None,
            detected: false,
            job: None,
            origin: None,
            paused: None,
            interrupted: false,
            ready: false,
            installable: None,
            running: false,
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

    /// Whether this app counts as installed on this computer without checking release assets.
    pub fn is_installed_here(&self, manage_apps: bool) -> bool {
        (!manage_apps || self.detected) && self.installed.is_some()
    }

    pub fn status(&self, platform: Option<Platform>, manage_apps: bool) -> AppStatus {
        if manage_apps && !self.detected {
            return AppStatus::Checking;
        }
        let latest = match &self.latest {
            None => Latest::Pending,
            Some(LatestRelease::Failed(_)) => Latest::Failed,
            Some(LatestRelease::None) => Latest::NoRelease,
            Some(LatestRelease::Found(r)) => {
                // `status::status` only reads `has_asset` when the app is not installed, or when
                // a newer release is available for a launcher-managed copy.
                let needs_asset = match &self.installed {
                    None => true,
                    Some(inst) if inst.externally_managed => false,
                    Some(inst) => {
                        r.version.as_ref().zip(inst.version.as_ref()).is_some_and(|(l, i)| artcraft_launcher_core::version::is_update(l, i))
                    }
                };
                Latest::Found { version: r.version.as_ref(), has_asset: needs_asset && self.installs_here(platform) }
            }
        };
        status::status(self.installed.as_ref(), latest)
    }

    /// Whether this app has a separate Nightly channel, is not installed on Stable, and the
    /// release check confirmed there is no stable release available.
    ///
    /// Returns `false` before detection or release checking finishes, when offline or failed,
    /// when a stable copy is already installed, or for community apps without a separate Nightly
    /// channel.
    pub fn is_nightly_only(&self, _platform: Option<Platform>, manage_apps: bool) -> bool {
        self.app.has_separate_nightly_channel()
            && (!manage_apps || self.detected)
            && self.installed.is_none()
            && matches!(self.latest, Some(LatestRelease::None))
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

/// [`status_text`], but saying so when a download is paused or reconnecting.
pub fn entry_status_text(e: &AppEntry, status: &AppStatus, manage_apps: bool) -> (String, Tone) {
    match (e.job, e.paused) {
        (Some(JobPhase::Reconnecting { .. }), _) => (t("Reconnecting…").to_string(), Tone::Warn),
        (Some(JobPhase::Downloading { .. }), _) if status.is_installed() => (t("Updating…").to_string(), Tone::Info),
        (Some(JobPhase::Downloading { .. }), _) => (t("Downloading…").to_string(), Tone::Info),
        (None, Some(_)) if status.is_installed() => (t("Update paused").to_string(), Tone::Warn),
        (None, Some(_)) => (t("Download paused").to_string(), Tone::Warn),
        _ if *status == AppStatus::NoRelease && e.app.has_separate_nightly_channel() => (t("Nightly only").to_string(), Tone::Info),
        _ => status_text(status, manage_apps),
    }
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

#[cfg(test)]
mod tests {
    use artcraft_launcher_core::{Arch, InstallSource, Os, version};

    use super::*;

    #[test]
    fn installed_and_nightly_only_shortcuts_match_full_status() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let platform = Some(Platform { os: Os::Windows, arch: Arch::X64 });
        let installed_copy = Installed {
            version: version::parse("0.5.0"),
            source: InstallSource::Msi,
            location: String::new(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let found = Release { tag: "v0.5.0".into(), version: version::parse("0.5.0"), ..Default::default() };
        let latest_cases = [None, Some(LatestRelease::None), Some(LatestRelease::Failed("offline".into())), Some(LatestRelease::Found(found))];
        for manage_apps in [false, true] {
            for detected in [false, true] {
                for installed in [None, Some(installed_copy.clone())] {
                    for latest in &latest_cases {
                        let mut entry = AppEntry::new(app);
                        entry.detected = detected;
                        entry.installed = installed.clone();
                        entry.latest = latest.clone();
                        let status = entry.status(platform, manage_apps);
                        assert_eq!(entry.is_installed_here(manage_apps), status.is_installed());
                        assert_eq!(
                            entry.is_nightly_only(platform, manage_apps),
                            app.has_separate_nightly_channel() && status == AppStatus::NoRelease
                        );
                    }
                }
            }
        }
    }
}
