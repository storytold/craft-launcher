//! [`Command::SwitchFormat`](artcraft_launcher_core::protocol::Command::SwitchFormat): the backend
//! side of moving an installed Linux app to another package format ([`crate::format_switch`]).
//!
//! Every refusal happens before anything is downloaded: the switch must be on offer
//! ([`artcraft_launcher_core::format_switch::format_switch`]), this system must install the new
//! format, the old copy must be one the launcher removes itself, and it must not be running.
//! Then the new package is downloaded, checked and installed like a fresh install of that
//! format, looked for, and only then is the old copy removed the way Uninstall removes it.

use std::path::Path;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use artcraft_launcher_core::format_switch::format_switch;
use artcraft_launcher_core::platform::pick_asset;
use artcraft_launcher_core::protocol::{BackendOptions, Event, InstallLocations, JobPhase, VersionTrack};
use artcraft_launcher_core::{CraftApp, InstallSource, Installed, Os, PackageKind, Platform};

use super::{Shared, commit_record, release_matches_track, update_manifest};
use crate::format_switch::{Names, Steps, Stopped, carry_out, finished_text};
use crate::http::{Http, Stop};
use crate::install::{self, Job};
use crate::manifest::Record;
use crate::paths::Paths;

/// One switch: what the job was given.
pub(super) struct SwitchJob<'a> {
    pub to: PackageKind,
    pub stop: &'a Stop,
    pub http: Option<&'a Http>,
    pub platform: Option<Platform>,
    pub options: &'a BackendOptions,
    pub place: Option<crate::downloads::Place<'static>>,
}

/// Runs the switch of `app` to `job.to` and returns the message to show.
pub(super) fn run(
    app: &CraftApp,
    shared: &Shared,
    paths: &Paths,
    existing: Option<&Installed>,
    record: Option<&Record>,
    job: SwitchJob<'_>,
) -> Result<String, String> {
    let SwitchJob { to, stop, http, platform, options, place } = job;
    let unchanged = |why: &str| format!("{} can't be switched to {}: {why}. Nothing was changed.", app.name, to.label());
    let platform = platform.filter(|p| p.os == Os::Linux).ok_or_else(|| unchanged("switching formats is only for Linux"))?;
    let existing = existing.ok_or_else(|| unchanged("it isn't installed"))?;
    let release = shared.latest.lock().unwrap_or_else(PoisonError::into_inner).get(app.id).cloned();
    let release = release.ok_or_else(|| unchanged("its latest release hasn't been found yet. Check for updates first"))?;
    let track = options.versions.get(app.id).unwrap_or(&VersionTrack::Stable);
    if !release_matches_track(app, &release, track, options.prereleases) {
        return Err(unchanged("the latest release isn't on the versions it follows"));
    }
    let switch = format_switch(app, existing, &release, platform, &[to]).ok_or_else(|| {
        unchanged(&format!("it needs an AppImage or a Flatpak bundle the launcher installed, and a {} in its latest release", to.label()))
    })?;
    let from = switch.from;
    owned_by_launcher(existing, record).map_err(|why| unchanged(&why))?;
    if !install::SystemKinds::now().available.contains(&to) {
        return Err(unchanged(&format!("this system can't install a {} now", to.label())));
    }
    if existing.source.launcher_can_update() && crate::process::is_running(Path::new(&existing.location)) {
        return Err(format!("{} is running. Quit it, then try again.", app.name));
    }
    let stems: Vec<&str> = app.stems().collect();
    let (asset, _) = pick_asset(&release, &stems, platform, &[to]).ok_or_else(|| unchanged("its latest release has no package for this system"))?;
    let asset = asset.clone();
    let locations = switch_locations(to, &options.install_locations);
    if let Some(path) = install::occupied(app, &asset, to, None, None, &locations, paths)? {
        return Err(unchanged(&format!("{} is already there and the launcher didn't put it there", path.display())));
    }
    let http = http.ok_or_else(|| unchanged("secure connections aren't available on this system"))?;
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    let mut phase = |p: JobPhase| {
        // Downloads report thousands of times; the UI needs ~20 a second.
        if matches!(p, JobPhase::Downloading { done, total } if done != total && done != 0) && last_emit.elapsed() < Duration::from_millis(50) {
            return;
        }
        last_emit = Instant::now();
        shared.emit(Event::Progress { app: app.id.to_string(), phase: p });
    };
    let flatpak_id = match from {
        PackageKind::Flatpak => existing.package.clone().unwrap_or_else(|| app.bundle_id()),
        _ => app.bundle_id(),
    };
    let leftover = match from {
        PackageKind::Flatpak => format!("Remove the Flatpak with: flatpak uninstall {flatpak_id}"),
        _ => format!("Uninstall {} once to remove the AppImage; the Flatpak stays.", app.name),
    };
    let mut steps = Switch {
        app,
        shared,
        paths,
        existing,
        record,
        release: &release,
        asset: &asset,
        to,
        job: Job {
            http,
            paths,
            stop,
            phase: &mut phase,
            install_locations: &locations,
            replace: false,
            approved_path: None,
            downgrade: None,
            quiet: &|| false,
            batch: None,
            place,
            put_back: None,
        },
        new_record: None,
        flatpak: None,
    };
    let names = Names { app: app.name, from, to, leftover: &leftover };
    match carry_out(&names, &mut steps) {
        Ok(()) => {}
        Err(Stopped::Kept(text) | Stopped::Both(text)) => return Err(text),
    }
    // The old copy is gone: its record goes with it. A new AppImage's record was saved when it
    // went in, so the launcher owns it whatever happened after.
    let new_record = steps.new_record.take();
    let flatpak = steps.flatpak.take().unwrap_or(flatpak_id);
    if new_record.is_none()
        && let Err(e) = update_manifest(shared, paths, |manifest| {
            manifest.apps.remove(app.id);
            manifest.releases.remove(app.id);
        })
    {
        log::warn!("couldn't save that {}'s AppImage was removed: {e}", app.name);
    }
    let text = finished_text(app.name, to, &flatpak);
    // Where the settings are now is said once: it stays until the person has read it.
    shared.emit(Event::Acknowledge { app: app.id.to_string(), message: text.clone() });
    Ok(text)
}

/// The install folders a switch to `to` uses: the chosen ones for an AppImage, which goes in a
/// folder, and none for a Flatpak, which Flatpak places itself (a custom folder would refuse it).
fn switch_locations(to: PackageKind, chosen: &InstallLocations) -> InstallLocations {
    match to {
        PackageKind::AppImage => chosen.clone(),
        _ => InstallLocations::default(),
    }
}

/// Whether the old copy is the launcher's to remove, asked before anything is downloaded: an
/// AppImage in the launcher's folder or one it recorded installing, or a Flatpak installed from
/// a bundle (a repository's is refused by `format_switch`). Uninstall asks the same again.
fn owned_by_launcher(existing: &Installed, record: Option<&Record>) -> Result<(), String> {
    match existing.source {
        InstallSource::Flatpak => Ok(()),
        #[cfg(target_os = "linux")]
        _ if install::owns_appimage(Path::new(&existing.location), record) => Ok(()),
        _ => {
            let _ = record;
            Err(format!("{} wasn't installed by the launcher", existing.location))
        }
    }
}

/// The steps of one switch ([`Steps`]), with what they found on the way.
struct Switch<'a, 'j> {
    app: &'a CraftApp,
    shared: &'a Shared,
    paths: &'a Paths,
    existing: &'a Installed,
    record: Option<&'a Record>,
    release: &'a artcraft_launcher_core::Release,
    asset: &'a artcraft_launcher_core::Asset,
    to: PackageKind,
    job: Job<'j>,
    /// The new AppImage's record, saved once it is in place.
    new_record: Option<Record>,
    /// The id the new Flatpak was found under.
    flatpak: Option<String>,
}

impl Steps for Switch<'_, '_> {
    fn install(&mut self) -> Result<(), String> {
        // A fresh install of the new format: the old copy is not handed over, so nothing of it
        // is replaced or retired here. Its download is checked against the release's checksum.
        let installed = install::install_at(self.app, self.release, self.asset, self.to, None, None, &mut self.job, None)?;
        if let Some(record) = &installed
            && let Err(error) = commit_record(self.app, self.shared, self.paths, record)
        {
            // Without its record the new AppImage would be nobody's: a retry would take it for
            // the person's own file. It goes again, with the menu entry it was given.
            let new_copy = Installed {
                version: None,
                source: InstallSource::Launcher,
                location: record.path.display().to_string(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            };
            let removed = install::uninstall(self.app, &new_copy, Some(record), self.paths, self.job.stop, &mut *self.job.phase);
            return Err(match removed {
                Ok(()) => format!("the launcher couldn't save its record of the new AppImage ({error}), so it was removed again"),
                Err(left) => format!(
                    "the launcher couldn't save its record of the new AppImage ({error}), and removing it failed too ({left}). Delete {} by hand",
                    record.path.display()
                ),
            });
        }
        self.new_record = installed;
        Ok(())
    }

    fn confirm(&mut self) -> bool {
        match self.to {
            PackageKind::Flatpak => {
                let snapshot = crate::detect::Snapshot::take();
                self.flatpak = snapshot.package(self.app, &[InstallSource::Flatpak]).map(|found| found.name.clone());
                self.flatpak.is_some()
            }
            _ => self.new_record.as_ref().is_some_and(|record| record.path.is_file()),
        }
    }

    fn remove_old(&mut self) -> Result<(), String> {
        (self.job.phase)(JobPhase::Removing);
        install::uninstall(self.app, self.existing, self.record, self.paths, self.job.stop, &mut *self.job.phase)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A custom install folder is for files the launcher places itself. Flatpak places its own,
    /// and the shared install code refuses a folder for it, so with one set every switch to a
    /// Flatpak failed. An AppImage still goes in the chosen folder.
    #[test]
    fn a_custom_install_folder_does_not_stop_a_switch_to_a_flatpak() {
        let app = &artcraft_launcher_core::SUITE[0];
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let folder = dir.path().join("apps").display().to_string();
        let chosen = InstallLocations { root: Some(folder.clone()), ..Default::default() };
        let asset =
            artcraft_launcher_core::Asset { name: format!("{}-1.0.0-linux-x86_64.flatpak", app.id), size: 1, url: String::new(), sha256: None };
        assert!(install::occupied(app, &asset, PackageKind::Flatpak, None, None, &chosen, &paths).is_err(), "the folder alone refuses a Flatpak");
        assert_eq!(
            install::occupied(app, &asset, PackageKind::Flatpak, None, None, &switch_locations(PackageKind::Flatpak, &chosen), &paths),
            Ok(None)
        );
        assert_eq!(switch_locations(PackageKind::AppImage, &chosen).folder(app.id), Some(folder.as_str()));
    }
}
