//! [`Command::Move`](artcraft_launcher_core::protocol::Command::Move) for a Windows Installer
//! copy that is installed for this account only.
//!
//! The steps and their invariants are in [`crate::install::msi_move`]. This side prepares them:
//! every refusal and the whole download happen before the installed copy is touched.
//! - The copy must be the per-user registration Windows names for this exact product code. A copy
//!   for all users is refused: its move needs elevation, which waits for the signed helper.
//! - The package is the installed version's own, from its published release, checked against the
//!   release checksum. A version that is not published any more cannot be moved.
//! - Windows Installer keeps only the numbers of a version, so `0.24.0` and `0.24.0-rc.1` are
//!   registered alike. Where both are published, the numbers do not say which one is installed:
//!   only the launcher's own record of that registration does. Without it the move is refused,
//!   since installing "the same version" again could quietly swap one release for the other.
//! - What is checked here is checked again right before the removal, and the result is confirmed
//!   with Windows before it is reported ([`crate::install::msi_move`]).

use std::path::Path;
use std::time::{Duration, Instant};

use artcraft_launcher_core::protocol::{Event, JobPhase};
use artcraft_launcher_core::release::Release;
use artcraft_launcher_core::{CraftApp, Installed, PackageKind};

use super::{MoveJob, Shared, load_feed, planned_asset, release_query};
use crate::install::{self, Job, MsiScope};
use crate::manifest::{InstalledRelease, Record};
use crate::paths::Paths;

const STOPPED: &str = "The move was stopped. Nothing was changed.";

/// Why no published release can be named as the installed copy's own.
#[derive(Debug, PartialEq, Eq)]
enum NoPackage {
    /// No release with that version is published.
    Unpublished,
    /// A release and a pre-release share the installed numbers, and no record says which it is.
    Ambiguous,
}

/// The published release an installed copy is: the one with exactly its version. Never a
/// Developer Build, and never a guess from the numbers alone.
///
/// `installed` is as detection reads it, so a version with a pre-release label already comes
/// from the launcher's record. A version of numbers only is the stable release for certain when
/// `recorded` describes this very registration, or when no pre-release with those numbers is
/// published; otherwise it could be either, and neither is picked.
fn release_of<'a>(releases: &'a [Release], installed: &Installed, recorded: Option<&InstalledRelease>) -> Result<&'a Release, NoPackage> {
    let have = installed.version.as_ref().ok_or(NoPackage::Unpublished)?;
    let stable = |release: &&Release| !artcraft_launcher_core::release::is_nightly(release);
    let same_numbers = |release: &&Release| {
        release
            .version
            .as_ref()
            .is_some_and(|version| !version.pre.is_empty() && (version.major, version.minor, version.patch) == (have.major, have.minor, have.patch))
    };
    let settled = !have.pre.is_empty() || crate::detect::record_describes(Some(installed), recorded);
    if !settled && releases.iter().filter(stable).any(|release| same_numbers(&release)) {
        return Err(NoPackage::Ambiguous);
    }
    releases.iter().filter(stable).find(|release| release.version.as_ref() == Some(have)).ok_or(NoPackage::Unpublished)
}

/// Whether the version Windows lists now, `listed`, is the one detection read for `installed`.
///
/// Windows keeps only the numbers, and detection puts a pre-release label back from the
/// launcher's record of that registration. The listed version is read the same way before the
/// two are compared, so a recorded release candidate is still itself and other numbers are not.
fn same_version(listed: Option<&artcraft_launcher_core::version::Version>, installed: &Installed, recorded: Option<&InstalledRelease>) -> bool {
    let now = Installed { version: listed.cloned(), ..installed.clone() };
    let read = crate::detect::recorded_full_version(&now, recorded).or(now.version);
    read == installed.version
}

/// Moves the per-user Windows Installer copy `installed` into `<folder>\<App name>`.
pub(super) fn run(
    app: &CraftApp,
    shared: &Shared,
    paths: &Paths,
    installed: &Installed,
    record: Option<&Record>,
    fetch: &MoveJob<'_>,
) -> Result<String, String> {
    let (folder, stop) = (fetch.folder, fetch.stop);
    let exe = Path::new(&installed.location);
    let from = exe.parent().filter(|_| exe.is_absolute()).ok_or_else(|| format!("Windows doesn't say which folder {} is in.", app.name))?;
    let picked = Path::new(folder);
    let to = install::msi_move::destination(app.name, from, picked)?;
    // Listed once: this registration is what the move removes, and no other.
    let registered = crate::detect::windows::msi_installs(app)
        .into_iter()
        .find(|install| {
            installed.package.as_deref() == Some(install.product_code.as_str()) && install.confirmed && install.scope == MsiScope::PerUser
        })
        .ok_or_else(|| format!("Windows could not confirm that {} is installed for your account only. Nothing was changed.", app.name))?;
    // The registration must be the copy the person chose to move: it can have been installed
    // again somewhere else since the launcher last looked, and `from` would then name the wrong
    // folder for everything after this.
    let chosen = registered.exe.as_deref().is_some_and(|listed| crate::portable::same_windows_path(listed, exe));
    let recorded = shared.manifest.lock().unwrap_or_else(std::sync::PoisonError::into_inner).releases.get(app.id).cloned();
    if !chosen || !same_version(registered.version.as_ref(), installed, recorded.as_ref()) {
        return Err(format!("{} changed since the launcher last looked at it. Nothing was changed. Try the move again.", app.name));
    }
    if crate::process::is_running(exe) {
        return Err(format!("{} is running. Quit it, then try again.", app.name));
    }
    // The old copy is removed before the new one goes in, so on one disk it makes its own room.
    if !crate::storage::same_disk(from, picked) && crate::storage::disk_space(picked).is_some_and(|(free, _)| free < crate::storage::tree_size(from))
    {
        return Err("There isn't enough free space on that disk.".into());
    }

    let unavailable = "secure connections aren't available on this system";
    let version = installed.version.as_ref().map(ToString::to_string).unwrap_or_default();
    let releases = fetch
        .source
        .ok_or_else(|| unavailable.to_string())
        .and_then(|source| source.versions(&release_query(load_feed(paths).as_ref(), app)))
        .map_err(|e| format!("couldn't find the installer of {} {version} to move it ({e}), so nothing was changed.", app.name))?;
    let unpublished = || format!("{} {version} isn't published any more, so it can't be installed in another folder. Nothing was changed.", app.name);
    let release = release_of(&releases, installed, recorded.as_ref()).map_err(|why| match why {
        NoPackage::Unpublished => unpublished(),
        NoPackage::Ambiguous => format!(
            "Windows doesn't say whether {} {version} is the release or a pre-release with the same number, and the launcher didn't install it, so it can't tell which to install in another folder. Nothing was changed. Update or reinstall {} from the launcher, then move it.",
            app.name, app.name
        ),
    })?;
    let platform = fetch.platform.ok_or_else(unpublished)?;
    let (asset, _) = planned_asset(app, release, platform, fetch.options, Some(installed), record)
        .filter(|(_, kind)| *kind == PackageKind::Msi)
        .ok_or_else(|| format!("{} {version} has no installer to download, so nothing was changed.", app.name))?;

    let mut last_emit = Instant::now() - Duration::from_secs(1);
    let mut phase = |phase: JobPhase| {
        // Downloads report thousands of times; the UI needs ~20 a second.
        if matches!(phase, JobPhase::Downloading { done, total } if done != total && done != 0) && last_emit.elapsed() < Duration::from_millis(50) {
            return;
        }
        last_emit = Instant::now();
        shared.emit(Event::Progress { app: app.id.to_string(), phase });
    };
    let locations = Default::default();
    let mut job = Job {
        http: fetch.http.ok_or(unavailable)?,
        paths,
        stop,
        phase: &mut phase,
        install_locations: &locations,
        replace: false,
        approved_path: None,
        downgrade: None,
        quiet: &|| false,
        batch: None,
        place: None,
        put_back: None,
    };
    // A pause or cancel here is not an install's: nothing waits to be resumed by name.
    let package = install::fetch_package(app, release, &asset, &mut job).map_err(|e| if stop.check().is_err() { STOPPED.to_string() } else { e })?;
    stop.check().map_err(|_| STOPPED.to_string())?;
    log::info!("{}: moving its per-user copy from {} to {}", app.name, from.display(), to.display());
    install::windows::move_per_user(app, &package, &registered, from, &to, stop, &mut phase)
        .map_err(|e| if e == artcraft_launcher_core::protocol::CANCELLED { STOPPED.to_string() } else { e })?;

    // `move_per_user` has confirmed with Windows that this version is now in `to`.
    let shown = |path: &Path| crate::relocate::shown(path);
    Ok(if from.exists() {
        format!("{} was moved to {}. Files it did not install are still in {}.", app.name, shown(&to), shown(from))
    } else {
        format!("{} was moved to {}", app.name, shown(&to))
    })
}

#[cfg(test)]
mod tests {
    use artcraft_launcher_core::{InstallSource, version};

    use super::*;

    fn release(v: &str) -> Release {
        Release { tag: format!("v{v}"), version: version::parse(v), prerelease: v.contains('-'), ..Default::default() }
    }

    const CODE: &str = "{11111111-2222-3333-4444-555555555555}";

    fn installed(v: &str) -> Installed {
        Installed {
            version: version::parse(v),
            source: InstallSource::Msi,
            location: String::new(),
            package: Some(CODE.into()),
            externally_managed: false,
            origin: None,
            installation: None,
        }
    }

    fn tag(found: Result<&Release, NoPackage>) -> Result<&str, NoPackage> {
        found.map(|release| release.tag.as_str())
    }

    #[test]
    fn only_the_release_with_exactly_the_installed_version_is_its_package() {
        let releases = [release("0.25.0"), release("0.24.0-rc.1"), release("0.23.0")];
        assert_eq!(tag(release_of(&releases, &installed("0.23.0"), None)), Ok("v0.23.0"));
        assert_eq!(tag(release_of(&releases, &installed("0.24.0-rc.1"), None)), Ok("v0.24.0-rc.1"));
        // Windows keeps only the numbers of a release candidate: nothing proves which one it is.
        assert!(release_of(&releases, &installed("0.24.0"), None).is_err());
        assert_eq!(release_of(&releases, &installed("0.22.0"), None), Err(NoPackage::Unpublished));
    }

    #[test]
    fn a_release_and_a_release_candidate_with_the_same_numbers_need_a_record_to_tell_apart() {
        let releases = [release("0.24.0"), release("0.24.0-rc.1"), release("0.23.0")];
        let record = |v: &str, package: &str| InstalledRelease { tag: format!("v{v}"), version: v.into(), package: package.into() };

        // Installed outside the launcher: Windows says 0.24.0 for the release and for the
        // candidate alike, so the stable package is not assumed.
        assert_eq!(release_of(&releases, &installed("0.24.0"), None), Err(NoPackage::Ambiguous));
        // A record of another registration, or of other numbers, settles nothing about this one.
        let other_copy = record("0.24.0", "{99999999-2222-3333-4444-555555555555}");
        assert_eq!(release_of(&releases, &installed("0.24.0"), Some(&other_copy)), Err(NoPackage::Ambiguous));
        assert_eq!(release_of(&releases, &installed("0.24.0"), Some(&record("0.23.0", CODE))), Err(NoPackage::Ambiguous));

        // The launcher installed the release: its record of this registration says so.
        assert_eq!(tag(release_of(&releases, &installed("0.24.0"), Some(&record("0.24.0", CODE)))), Ok("v0.24.0"));
        // The launcher installed the candidate: detection already reads its label from the record.
        let candidate = crate::detect::with_recorded_release(installed("0.24.0"), Some(&record("0.24.0-rc.1", CODE)));
        assert_eq!(tag(release_of(&releases, &candidate, Some(&record("0.24.0-rc.1", CODE)))), Ok("v0.24.0-rc.1"));
        // Numbers no pre-release shares are not in doubt.
        assert_eq!(tag(release_of(&releases, &installed("0.23.0"), None)), Ok("v0.23.0"));
    }

    /// Windows lists a recorded release candidate by its numbers alone, and that is no change.
    #[test]
    fn a_recorded_release_candidate_is_still_itself_and_other_numbers_are_a_change() {
        let record = |v: &str| InstalledRelease { tag: format!("v{v}"), version: v.into(), package: CODE.into() };
        let listed = |v: &str| version::parse(v);
        let candidate = crate::detect::with_recorded_release(installed("0.24.0"), Some(&record("0.24.0-rc.1")));
        assert!(candidate.version.as_ref().is_some_and(|version| !version.pre.is_empty()), "detection reads the label from the record");

        assert!(same_version(listed("0.24.0").as_ref(), &candidate, Some(&record("0.24.0-rc.1"))), "the same numbers under the same record");
        assert!(!same_version(listed("0.25.0").as_ref(), &candidate, Some(&record("0.24.0-rc.1"))), "an update since is a change");
        assert!(!same_version(listed("0.24.0").as_ref(), &candidate, None), "and so is a record that has gone");
        assert!(!same_version(None, &candidate, Some(&record("0.24.0-rc.1"))), "or a version Windows no longer gives");

        assert!(same_version(listed("0.23.0").as_ref(), &installed("0.23.0"), None), "a release needs no record");
        assert!(!same_version(listed("0.24.0").as_ref(), &installed("0.23.0"), None));
    }
}
