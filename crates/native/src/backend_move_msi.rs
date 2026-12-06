//! [`Command::Move`](artcraft_launcher_core::protocol::Command::Move) for a Windows Installer
//! copy that is installed for this account only.
//!
//! The steps and their invariants are in [`crate::install::msi_move`]. This side prepares them:
//! every refusal and the whole download happen before the installed copy is touched.
//! - The copy must be the per-user registration Windows names for this exact product code. A copy
//!   for all users is refused: its move needs elevation, which waits for the signed helper.
//! - The package is the installed version's own, from its published release, checked against the
//!   release checksum. A version that is not published any more cannot be moved.

use std::path::Path;
use std::time::{Duration, Instant};

use artcraft_launcher_core::protocol::{Event, JobPhase};
use artcraft_launcher_core::release::Release;
use artcraft_launcher_core::{CraftApp, Installed, PackageKind};

use super::{MoveJob, Shared, load_feed, planned_asset, release_query};
use crate::install::{self, Job, MsiScope};
use crate::manifest::Record;
use crate::paths::Paths;

const STOPPED: &str = "The move was stopped. Nothing was changed.";

/// The published release an installed copy is: the one with exactly its version. Never a
/// Developer Build, and never a guess from the numbers alone.
fn release_of<'a>(releases: &'a [Release], installed: &Installed) -> Option<&'a Release> {
    let have = installed.version.as_ref()?;
    releases.iter().find(|release| !artcraft_launcher_core::release::is_nightly(release) && release.version.as_ref() == Some(have))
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
        .find(|install| installed.package.as_deref() == Some(install.product_code.as_str()) && install.scope == MsiScope::PerUser)
        .ok_or_else(|| format!("Windows could not confirm that {} is installed for your account only. Nothing was changed.", app.name))?;
    if crate::process::is_running(exe) {
        return Err(format!("{} is running. Quit it, then try again.", app.name));
    }
    if crate::storage::disk_space(picked).is_some_and(|(free, _)| free < crate::storage::tree_size(from)) {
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
    let release = release_of(&releases, installed).ok_or_else(unpublished)?;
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

    // Windows' own answer, not the folder that was asked for.
    let now = crate::detect::windows::msi_installs(app).into_iter().find(|install| install.product_code == registered.product_code);
    let landed = now.and_then(|install| install.exe).and_then(|exe| exe.parent().map(Path::to_path_buf));
    let shown = |path: &Path| crate::relocate::shown(path);
    Ok(match landed {
        Some(landed) if crate::portable::same_windows_path(&landed, &to) || landed.starts_with(&to) => {
            if from.exists() {
                format!("{} was moved to {}. Files it did not install are still in {}.", app.name, shown(&to), shown(from))
            } else {
                format!("{} was moved to {}", app.name, shown(&to))
            }
        }
        Some(landed) => format!("{} was installed again, but Windows put it in {} and not in {}.", app.name, shown(&landed), shown(&to)),
        None => format!("{} was installed again, but Windows doesn't say where. Check it opens.", app.name),
    })
}

#[cfg(test)]
mod tests {
    use artcraft_launcher_core::{InstallSource, version};

    use super::*;

    fn release(v: &str) -> Release {
        Release { tag: format!("v{v}"), version: version::parse(v), prerelease: v.contains('-'), ..Default::default() }
    }

    #[test]
    fn only_the_release_with_exactly_the_installed_version_is_its_package() {
        let releases = [release("0.25.0"), release("0.24.0-rc.1"), release("0.23.0")];
        let installed = |v: &str| Installed {
            version: version::parse(v),
            source: InstallSource::Msi,
            location: String::new(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        assert_eq!(release_of(&releases, &installed("0.23.0")).map(|r| r.tag.as_str()), Some("v0.23.0"));
        assert_eq!(release_of(&releases, &installed("0.24.0-rc.1")).map(|r| r.tag.as_str()), Some("v0.24.0-rc.1"));
        // Windows keeps only the numbers of a release candidate: nothing proves which one it is.
        assert_eq!(release_of(&releases, &installed("0.24.0")), None);
        assert_eq!(release_of(&releases, &installed("0.22.0")), None);
    }
}
