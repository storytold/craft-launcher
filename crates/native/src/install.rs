//! Installing, updating, removing and starting Craft Apps.
//!
//! Apps go where their platform keeps applications, installed the platform's own way:
//!
//! - macOS: the signed `.app` from the release DMG into `/Applications`.
//! - Windows: the release MSI (Windows Installer), for the current user into
//!   `%LOCALAPPDATA%\Programs\ArtCraft\<App>` by default. An update keeps the installed copy's folder
//!   and scope (per-machine copies stay in `C:\Program Files\ArtCraft\<App>`).
//! - Linux: the distro's own package (`.deb` through apt on the Debian family, `.rpm` through
//!   dnf/zypper/rpm on the Fedora, Red Hat and SUSE families, read from `os-release`) with the
//!   system's polkit password prompt; otherwise a Flatpak, otherwise an AppImage in
//!   `~/Applications` (the AppImage convention), with a menu entry and icon in
//!   `~/.local/share` so it shows up like any other app. A Flatpak or AppImage launcher prefers
//!   its own format.
//! - FreeBSD: the release's `/usr/local` tree, with a polkit prompt (or `~/.local` without one).
//! - Linux, inside the Flatpak launcher with no usable host Flatpak (none installed, or
//!   `flatpak-spawn` not allowed): the release tarball, unpacked into the launcher's own folder
//!   (`<data>/apps/<app>`) and run inside the same sandbox with `HOME` pointed at a `home/`
//!   folder beside it, so the app's settings stay in the sandbox too.
//!
//! Every download is checked against its published SHA-256 before anything is unpacked, a
//! running app is never replaced, and a new copy is fully in place before the old one goes.

use std::path::{Path, PathBuf};

use artcraft_launcher_core::Arch;
use artcraft_launcher_core::protocol::{Blocker, CANCELLED, INSTALL_CANCELLED, InstallFailure, InstallLocations, JobPhase};
use artcraft_launcher_core::release::{self, Asset, Release};
use artcraft_launcher_core::{CraftApp, InstallSource, Installed, PackageKind, version};

use crate::http::{Http, Stop, Transfer};
use crate::manifest::Record;
use crate::paths::Paths;
use crate::process;

/// What an install needs from the backend.
pub struct Job<'a> {
    pub http: &'a Http,
    pub paths: &'a Paths,
    pub stop: &'a Stop,
    pub phase: &'a mut dyn FnMut(JobPhase),
    pub install_locations: &'a InstallLocations,
    /// Write over whatever [`occupied`] found.
    pub replace: bool,
    /// The exact path [`occupied`] reported when the user agreed to replace it.
    pub approved_path: Option<&'a Path>,
    /// Set only when the person chose this older version by name over a newer installed copy.
    pub downgrade: Option<Downgrade<'a>>,
    /// Set by [`install_at`] when it stops for a cause the app's card keeps until the next try:
    /// the app or its command-line tool is running, another installation is in progress, a file
    /// is in use or access to it is denied, or the Windows Installer failed.
    pub failure: Option<InstallFailure>,
    /// The batch of installs this one belongs to (an "update all"): where the platform needs a
    /// permission prompt, the whole batch shares one. `None` for a job on its own.
    pub batch: Option<crate::queue::Gather>,
    /// The job's place in the download line, taken when it started (none: it takes one when it
    /// gets to its download).
    pub place: Option<crate::downloads::Place<'static>>,
    /// Set by the install itself, only when a failed Windows Installer downgrade reports that it
    /// put the previous package back: the product code of the registration that package is in now
    /// ([`PutBack`]). The backend records the release for exactly that registration.
    pub put_back: Option<PutBack>,
    /// Set by [`download`] when its transfer paused or was canceled: the file it was downloading
    /// and that file's published size.
    pub paused: Option<(PathBuf, u64)>,
}

/// A job's place in its batch (see [`Job::batch`]): the installer queue takes it where the batch
/// shares one call ([`crate::queue::Queue::batched_when`]); a job that ends before that — failed,
/// cancelled, or needing no prompt at all — gives the place back on its way out, so the rest of
/// the batch never waits for it. [`install_at`](fn@install_at) takes it for the installer routes;
/// the backend holds it the same way for every earlier way out of a job.
pub(crate) struct BatchPlace(pub(crate) Option<crate::queue::Gather>);

impl BatchPlace {
    pub(crate) fn take(&mut self) -> Option<crate::queue::Gather> {
        self.0.take()
    }
}

impl Drop for BatchPlace {
    fn drop(&mut self) {
        if let Some(gather) = self.0.take() {
            gather.leave();
        }
    }
}

/// How a downgrade the person chose is undone if it fails.
#[derive(Clone, Copy)]
pub enum Downgrade<'a> {
    /// The installed version's own release and package, downloaded and checked before a downgrade
    /// changes anything, so a failed Windows Installer downgrade can put it back.
    Reinstall { previous: &'a Release, asset: &'a Asset },
    /// The installed copy stays until the older one is in place (see [`keeps_old_copy`]). No
    /// older package is needed.
    KeepOldCopy,
}

/// A failed Windows Installer downgrade that put the previous package back: the product code of
/// the registration that package is in now, worked out from the ones Windows Installer listed
/// after it (see `msi_downgrade::put_back_registration`). The same package always installs under
/// the same product code, so once the removal step removed every registration it covers this is the
/// one registration carrying the previous release's numbers, even when the machine listed that code
/// before. A removal that stopped partway records nothing: what it left behind cannot be told apart
/// from the restore. The backend records the release from this report rather than by comparing rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PutBack {
    pub product_code: String,
}

/// A failed install: what to tell the person, and whether a Windows Installer downgrade put the
/// previous package back ([`PutBack`]), reported by the install itself.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
struct Failure {
    error: String,
    put_back: Option<PutBack>,
    /// A downgrade's first removal stopped before anything was removed.
    nothing_removed: bool,
}

/// Whether going back over `existing` keeps the old copy until the new one is in place, the same
/// way an update does. A macOS bundle is moved aside and moved back if the swap fails. An
/// AppImage the launcher installed (`previous` records it) is renamed in whole, and the old file
/// is removed only after that. A Flatpak bundle over the launcher's own Flatpak (same bundle
/// origin) deploys the new commit before undeploying the old one, as an update does; a Flatpak
/// from a repository is left to that repository. A tarball is left out: its `bin` and `share`
/// swap one at a time.
pub fn keeps_old_copy(kind: PackageKind, existing: Option<&Installed>, previous: Option<&Record>) -> bool {
    let source = existing.map(|inst| inst.source);
    match kind {
        PackageKind::Dmg => source == Some(InstallSource::MacApp),
        PackageKind::AppImage => source == Some(InstallSource::Launcher) && previous.is_some_and(|r| r.kind == PackageKind::AppImage),
        PackageKind::Flatpak => existing.is_some_and(|inst| inst.source == InstallSource::Flatpak && !inst.externally_managed),
        _ => false,
    }
}

/// Whether `downgrade` has a way back for this kind of install.
fn downgrade_is_safe(downgrade: Option<Downgrade<'_>>, kind: PackageKind, existing: Option<&Installed>, previous: Option<&Record>) -> bool {
    match downgrade {
        None => true,
        Some(Downgrade::Reinstall { .. }) => kind == PackageKind::Msi && existing.is_some_and(|inst| inst.source == InstallSource::Msi),
        Some(Downgrade::KeepOldCopy) => keeps_old_copy(kind, existing, previous),
    }
}

/// Downloads and installs `asset` of `release`. Returns a record when the launcher owns the
/// result (portable ZIP, AppImage, macOS bundle, tarball); MSI installs are found in the registry.
/// `previous` is the launcher's record of the copy being replaced, if it installed it.
pub fn install(
    app: &CraftApp,
    release: &Release,
    asset: &Asset,
    kind: PackageKind,
    existing: Option<&Installed>,
    previous: Option<&Record>,
    job: &mut Job<'_>,
) -> Result<Option<Record>, String> {
    install_at(app, release, asset, kind, existing, previous, job, None)
}

type RecordCommit<'a> = Option<&'a mut dyn FnMut(&Record) -> Result<(), String>>;

/// Does the work of [`install`], plus `commit` (the caller's way of saving the new record). The
/// download waits its turn in the line, using the job's place if it has one; a file already
/// downloaded skips the line.
#[allow(clippy::too_many_arguments)]
pub fn install_at(
    app: &CraftApp,
    release: &Release,
    asset: &Asset,
    kind: PackageKind,
    existing: Option<&Installed>,
    previous: Option<&Record>,
    job: &mut Job<'_>,
    commit: RecordCommit<'_>,
) -> Result<Option<Record>, String> {
    install_checking(app, release, asset, kind, existing, previous, job, commit, &process::app_running)
}

/// Tells whether any of the given executables (an app and its command-line tool) is running.
type FindRunning<'a> = &'a dyn Fn(&[PathBuf]) -> process::Running;

/// [`install_at`] with `find_running` telling whether the copy being replaced or its
/// command-line tool is running.
#[allow(clippy::too_many_arguments)]
fn install_checking(
    app: &CraftApp,
    release: &Release,
    asset: &Asset,
    kind: PackageKind,
    existing: Option<&Installed>,
    previous: Option<&Record>,
    job: &mut Job<'_>,
    commit: RecordCommit<'_>,
    find_running: FindRunning<'_>,
) -> Result<Option<Record>, String> {
    install_at_with_profile(
        InstallRequest { app, release, asset, kind, existing, previous, signature: None, still_selected: None },
        job,
        commit,
        None,
        None,
        find_running,
    )
}

/// `still_selected` is asked once the job has its download turn, before any package request: a
/// selection that changed while the job waited in line is refused, never downloaded.
pub(crate) fn install_nightly_at(
    (verified, artifact): (&crate::nightly::VerifiedRelease, &crate::nightly::VerifiedArtifact),
    (existing, previous): (Option<&Installed>, Option<&Record>),
    job: &mut Job<'_>,
    commit: RecordCommit<'_>,
    lease: &crate::nightly_transaction::Lease,
    still_selected: &dyn Fn() -> Result<(), String>,
) -> Result<Option<Record>, String> {
    let profile = verified.adapter();
    let app = CraftApp::by_id(profile.app()).ok_or("The nightly profile has no known app.")?;
    let request = InstallRequest {
        app,
        release: verified.release(),
        asset: &artifact.asset,
        kind: artifact.kind,
        existing,
        previous,
        signature: artifact.signature.as_ref(),
        still_selected: Some(still_selected),
    };
    install_at_with_profile(request, job, commit, Some(profile), Some(lease), &process::app_running)
}

struct InstallRequest<'a> {
    app: &'a CraftApp,
    release: &'a Release,
    asset: &'a Asset,
    kind: PackageKind,
    existing: Option<&'a Installed>,
    previous: Option<&'a Record>,
    signature: Option<&'a artcraft_launcher_core::nightly::Download>,
    /// Asked after the download turn, before any package request (Nightly only).
    still_selected: Option<&'a dyn Fn() -> Result<(), String>>,
}

fn install_at_with_profile(
    request: InstallRequest<'_>,
    job: &mut Job<'_>,
    commit: RecordCommit<'_>,
    profile: Option<crate::nightly_profile::Adapter>,
    #[allow(unused_variables)] lease: Option<&crate::nightly_transaction::Lease>,
    find_running: FindRunning<'_>,
) -> Result<Option<Record>, String> {
    let InstallRequest { app, release, asset, kind, existing, previous, signature, still_selected } = request;
    if let Some(profile) = profile {
        // A typed caller cannot accidentally inherit stable destinations, package batches or
        // unrecorded-file replacement permission. Refuse before download or filesystem writes.
        if profile.app() != app.id
            || !profile.supports_kind(kind)
            || job.replace
            || job.downgrade.is_some()
            || job.batch.is_some()
            || job.install_locations.folder(app.id).is_some()
            || existing.is_some_and(|installed| installed.externally_managed || previous.is_none())
            || previous.is_some_and(|record| record.kind != kind)
        {
            return Err("The nightly install has no private portable context. No installed copy or data was changed.".into());
        }
        profile.validate_profile(job.paths)?;
        crate::nightly_profile::validate_download(job.paths, asset)?;
        profile.launch_arguments(job.paths, &[])?;
        if let Some(previous) = previous {
            profile.validate_record(job.paths, previous)?;
        }
    }
    let mut commit = commit;
    // Every early way out below gives the job's place in its batch back (see [`BatchPlace`]).
    #[cfg_attr(not(any(target_os = "linux", windows)), allow(unused_mut, unused_variables))]
    let mut batch = BatchPlace(job.batch.take());
    #[allow(unused_variables)]
    let destination = destination(app, kind, existing, previous, job.install_locations)?;
    #[cfg(windows)]
    let destination = msi_update_folder(app, kind, existing, destination);
    // The copy being replaced, when a running app or command-line tool would stop the update.
    let running_copy = existing.filter(|inst| inst.source.launcher_can_update()).map(|inst| Path::new(&inst.location));
    if let Some(location) = running_copy
        && let Some((error, failure)) = open_failure(app, location, &find_running(&running_targets(app, location)), None)
    {
        job.failure = Some(failure);
        return Err(error);
    }
    if kind == PackageKind::Flatpak
        && let Some(installed) = existing.filter(|installed| installed.source == InstallSource::Flatpak && installed.externally_managed)
    {
        return Err(managed_elsewhere(app, installed, false).unwrap_or_else(|| "Update this app through its Flatpak repository".into()));
    }
    match profile {
        Some(profile) => {
            profile.admit_new()?.bind_release_for_kind(kind, release, asset)?;
        }
        None => bind_artifact_version(app, release, asset)?,
    }
    // A feed can't send an app back to an older build; only a version the person chose by name
    // (a downgrade with a way back if it fails) gets past this.
    if !job.replace
        && job.downgrade.is_none()
        && let Some(inst) = existing
        && let (Some(rel_v), Some(inst_v)) = (release.version.as_ref(), inst.version.as_ref())
        && version::is_newer(inst_v, rel_v)
    {
        return Err(format!("Cannot update {} to {}: installed version {} is newer", app.name, release.version_label(), inst_v));
    }
    if !downgrade_is_safe(job.downgrade, kind, existing, previous) {
        return Err(format!("Going back to an older version of {} isn't available for this kind of install yet.", app.name));
    }
    log::info!("{}: starting {} to {} ({})", app.name, if existing.is_some() { "update" } else { "install" }, release.version_label(), kind.label());
    #[cfg(windows)]
    let msi_scope = if kind == PackageKind::Msi {
        let updated = crate::msi_context::update_scope(
            existing.is_some_and(|inst| inst.source == InstallSource::Msi),
            existing.and_then(|inst| inst.package.as_deref()),
            crate::msi_context::probe,
            |code| crate::detect::windows::record_scope(app, code),
        )?;
        // A fresh install is machine-wide (Program Files); an update keeps the context of the copy it replaces.
        crate::msi_context::install_scope(updated, existing.is_none())
    } else {
        None
    };
    // One turn to download covers everything this install fetches, and ends when the files are here.
    #[cfg_attr(not(windows), allow(unused_variables))]
    let (rollback, file, sha256) = {
        let _turn = download_turn(app, asset, job)?;
        #[cfg(test)]
        review_after_download_turn();
        if let Some(still_selected) = still_selected {
            still_selected()?;
        }
        // The package to put back comes first: without it, nothing is removed.
        let rollback = match job.downgrade {
            Some(Downgrade::Reinstall { previous, asset }) => {
                let (file, sha256) = download(previous, asset, job)?;
                Some((file, sha256, previous.version_label()))
            }
            Some(Downgrade::KeepOldCopy) | None => None,
        };
        // The checksum is kept for the Windows all-users route, which checks the held package again.
        let (file, sha256) = download(release, asset, job)?;
        (rollback, file, sha256)
    };
    // Only this signed-v2 route can supply a Linux signature. No cache/feed/debug mode
    // changes its trust source. The private verified copy, not the mutable download, is unpacked.
    #[cfg(target_os = "linux")]
    let authenticated = if profile.is_some() {
        let signature = signature.ok_or("The signed Nightly archive has no detached signature.")?;
        // A refused archive can never be installed, so it doesn't wait in the downloads for the
        // next try. One that couldn't be checked this time (a failed signature fetch, say) stays.
        Some(crate::nightly_signing::prepare_linux(&file, asset, signature, job.http, job.paths).map_err(|error| {
            if matches!(error, crate::nightly_signing::LinuxPrepareError::Refused(_)) {
                let _ = std::fs::remove_file(&file);
            }
            String::from(error)
        })?)
    } else {
        None
    };
    #[cfg(not(target_os = "linux"))]
    let _ = signature;
    #[cfg(target_os = "linux")]
    let authenticated_file = authenticated.as_ref().map(|archive| archive.file.as_path());
    #[cfg(all(unix, not(target_os = "linux")))]
    let authenticated_file = None;
    log::info!("{}: download ready ({}), running installer...", app.name, file.display());
    // The app may have been started while the download ran. The download stays for the next try.
    if let Some(location) = running_copy
        && let Some((error, failure)) = open_failure(app, location, &find_running(&running_targets(app, location)), None)
    {
        job.failure = Some(failure);
        return Err(error);
    }
    // Past this point the install can't be interrupted halfway.
    (job.phase)(JobPhase::Installing);
    #[cfg(windows)]
    let mut msi_exit = None;
    // A downgrade whose first removal stopped before removing anything: the app is unchanged.
    #[cfg(windows)]
    let mut nothing_removed = false;
    #[cfg(windows)]
    let mut refused = None;
    // What ran when a portable replacement failed, looked for before its previous files go back.
    #[cfg(windows)]
    let mut running_at_refusal = None;
    // What a downgrade's second look found running once its installer turn started.
    #[cfg(windows)]
    let mut blocked = None;
    #[allow(unused_variables)]
    let version = release.version_label();
    #[cfg(unix)]
    if let Some(profile) = profile {
        return complete_nightly_install(&file, authenticated_file, |verified_file| {
            #[cfg_attr(not(target_os = "linux"), allow(clippy::match_single_binding))]
            match kind {
                #[cfg(target_os = "linux")]
                PackageKind::Flatpak | PackageKind::Deb | PackageKind::Rpm | PackageKind::ArchPkg => {
                    if kind == PackageKind::ArchPkg && !can_pacman() {
                        return Err("The current host package policy does not permit this Nightly Arch update.".into());
                    }
                    let installation = (kind == PackageKind::Flatpak).then_some("user");
                    install_linux_nightly_package_with(
                        profile,
                        kind,
                        &version,
                        previous,
                        job.paths,
                        &mut || linux::install_package(kind, verified_file, installation, None, job.stop, &mut *job.phase),
                        &mut |record| match commit.as_deref_mut() {
                            Some(commit) => commit(record),
                            None => Ok(()),
                        },
                        &mut |record| crate::nightly::probe_host_package(profile, record),
                    )
                }
                #[cfg(target_os = "linux")]
                PackageKind::AppImage => crate::nightly_unix::install_appimage(
                    crate::nightly_unix::Package {
                        adapter: profile,
                        file: verified_file,
                        version: &version,
                        previous,
                        paths: job.paths,
                        archive_sha256: sha256.clone(),
                        lease,
                    },
                    &mut |record| match commit.as_deref_mut() {
                        Some(commit) => commit(record),
                        None => Ok(()),
                    },
                ),
                _ => crate::nightly_unix::install(
                    crate::nightly_unix::Package {
                        adapter: profile,
                        file: verified_file,
                        version: &version,
                        previous,
                        paths: job.paths,
                        archive_sha256: sha256.clone(),
                        lease,
                    },
                    &mut |record| match commit.as_deref_mut() {
                        Some(commit) => commit(record),
                        None => Ok(()),
                    },
                ),
            }
        })
        .map_err(|e| if e == CANCELLED { INSTALL_CANCELLED.to_string() } else { e });
    }
    let result = match kind {
        // No team to check the signature against: refuse rather than install it unchecked.
        #[cfg(target_os = "macos")]
        PackageKind::Dmg if app.mac_team.is_none() => {
            Err("ArtCraft Launcher has no macOS signing team recorded for this app, so it wasn't installed here".into())
        }
        #[cfg(target_os = "macos")]
        PackageKind::Dmg => macos::install_dmg(
            app,
            &file,
            existing,
            destination.as_deref(),
            job.replace.then_some(job.approved_path).flatten(),
            job.paths,
            &macos::Expect::release(app, release),
        )
        .map(|path| Some(record(&version, kind, path, Vec::new(), false))),
        #[cfg(windows)]
        PackageKind::Msi => {
            // An update lands in the same Windows Installer context as the copy being replaced:
            // per-machine needs elevation, per-user must not duplicate itself per-machine. A
            // fresh install passes no context and takes the package's own default.
            let failure = match &rollback {
                Some((previous, previous_sha256, previous_version)) => windows::downgrade_msi(
                    app,
                    windows::Package { file: &file, sha256: &sha256, version: &version },
                    windows::Package { file: previous, sha256: previous_sha256, version: previous_version },
                    destination.as_deref(),
                    msi_scope,
                    job.stop,
                    &mut *job.phase,
                    // The app or its command-line tool may have started while the downgrade
                    // waited for another Windows Installer job: looked for again before removal.
                    &mut |locations| closed_before_removals(app, locations, find_running, &mut blocked),
                    &mut msi_exit,
                ),
                None => {
                    let blocked = std::cell::RefCell::new(&mut blocked);
                    windows::run_msi(
                        app,
                        windows::Package { file: &file, sha256: &sha256, version: &version },
                        destination.as_deref(),
                        msi_scope,
                        batch.take(),
                        job.stop,
                        &mut *job.phase,
                        &running_copy.map(|location| running_targets(app, location)).unwrap_or_default(),
                        &mut || closed_before_removal(app, running_copy, find_running, &mut blocked.borrow_mut()),
                        &mut |running| blocked_by_running(app, running_copy, running, &mut blocked.borrow_mut()),
                        &mut msi_exit,
                    )
                    .map_err(|error| Failure { error, put_back: None, nothing_removed: false })
                }
            };
            // A failed downgrade that put the previous package back says which registration that
            // install made; nothing else may record it (see `Job::put_back`).
            if let Err(failed) = &failure {
                job.put_back = failed.put_back.clone();
                nothing_removed = failed.nothing_removed;
            }
            failure.map(|()| None).map_err(|failure| failure.error)
        }
        #[cfg(windows)]
        PackageKind::PortableZip => {
            let mut accept = |record: &Record| {
                if release.version.is_some() && crate::detect::windows::executable_version(&record.path).as_ref() != release.version.as_ref() {
                    return Err("The portable executable does not match the selected version. The installation was rolled back.".into());
                }
                if let Some(profile) = profile {
                    profile.validate_record(job.paths, record)?;
                }
                match commit.as_deref_mut() {
                    Some(commit) => commit(record),
                    None => Ok(()),
                }
            };
            match profile {
                Some(profile) => crate::portable::install_signed(
                    crate::portable::Package {
                        app,
                        file: &file,
                        version: &version,
                        previous,
                        paths: job.paths,
                        directory: destination.as_deref(),
                        replace: job.replace,
                    },
                    &|files, entries| profile.validate_layout(files, entries),
                    &mut accept,
                    &mut refused,
                    &mut || running_at_refusal = Some(running_now(app, running_copy, find_running)),
                ),
                None => crate::portable::install_noting(
                    app,
                    &file,
                    &version,
                    previous,
                    job.paths,
                    destination.as_deref(),
                    job.replace,
                    &mut accept,
                    &mut refused,
                    &mut || running_at_refusal = Some(running_now(app, running_copy, find_running)),
                ),
            }
            .map(Some)
        }
        #[cfg(target_os = "linux")]
        PackageKind::Deb | PackageKind::Rpm | PackageKind::ArchPkg | PackageKind::Flatpak => linux::install_package(
            kind,
            &file,
            existing.and_then(|installed| installed.installation.as_deref()),
            batch.take(),
            job.stop,
            &mut *job.phase,
        )
        .map(|_| {
            if kind == PackageKind::Flatpak {
                linux::configure_bundle_lookaside(app, existing.and_then(|installed| installed.installation.as_deref()));
                linux::retire_former_flatpak(app, existing);
            }
            None
        }),
        #[cfg(target_os = "linux")]
        PackageKind::AppImage => {
            linux::install_appimage(&file, &asset.name, destination.as_deref(), previous, job.replace).map(|(path, replaced)| {
                let files = linux::integrate(app, &path, &replaced, previous);
                Some(record(&version, kind, path, files, false))
            })
        }
        #[cfg(target_os = "freebsd")]
        PackageKind::TarGz => freebsd::install_tree(app, &file, job.paths).map(|(bin, files, root)| Some(record(&version, kind, bin, files, root))),
        #[cfg(target_os = "linux")]
        PackageKind::TarGz => linux::install_tree(app, &file, job.paths).map(|path| Some(record(&version, kind, path, Vec::new(), false))),
        other => Err(format!("{} isn't supported on this system", other.label())),
    };
    // Name what stopped it, checking again whether the app or its command-line tool is running.
    #[cfg(windows)]
    let result = match result {
        Err(error) => {
            let running = || running_now(app, running_copy, find_running);
            let classified = match (&refused, &msi_exit) {
                (Some(refused), _) => Some(file_failure(
                    app,
                    running_copy,
                    refused.code,
                    &refused.path,
                    &error,
                    &running_at_refusal.take().unwrap_or(process::Running::No),
                )),
                // A prompt dismissed before the downgrade removed anything changed nothing.
                (None, Some((1602, _))) if nothing_removed => None,
                (None, Some((code, log))) => {
                    msi_failure_after(app, running_copy, *code, log.as_deref(), rollback.as_ref().map(|_| error.as_str()), !nothing_removed, running)
                }
                (None, None) => None,
            };
            if let Some(failure) = blocked {
                job.failure = Some(failure);
            }
            Err(match classified {
                Some((message, failure)) => {
                    job.failure = Some(failure);
                    message.unwrap_or(error)
                }
                None => error,
            })
        }
        ok => ok,
    };
    match &result {
        Ok(_) => log::info!("{}: successfully installed/updated to {}", app.name, release.version_label()),
        Err(e) if e == CANCELLED => log::info!("{}: installation cancelled", app.name),
        Err(e) => log::error!("{}: installation failed: {e}", app.name),
    }
    // A failed install keeps the download: the next try checks it against its published checksum
    // again and skips the transfer.
    if result.is_ok() {
        let _ = std::fs::remove_file(&file);
        if let Some((previous, ..)) = &rollback {
            let _ = std::fs::remove_file(previous);
        }
    }
    // The system's own prompt was dismissed: the download itself wasn't cancelled.
    result.map_err(|e| if e == CANCELLED { INSTALL_CANCELLED.to_string() } else { e })
}

/// The executables whose running process stops an update of the copy at `location`: the copy
/// itself and, on Windows, the command-line tool beside it (`<app>-cli.exe`).
fn running_targets(app: &CraftApp, location: &Path) -> Vec<PathBuf> {
    let mut targets = vec![location.to_path_buf()];
    if cfg!(windows)
        && let Some(folder) = location.parent()
    {
        targets.extend(app.stems().map(|stem| folder.join(format!("{stem}-cli.exe"))));
    }
    targets
}

/// Whether the copy at `location` or its command-line tool is running now; `No` without a copy.
#[cfg(windows)]
fn running_now(app: &CraftApp, location: Option<&Path>, find_running: FindRunning<'_>) -> process::Running {
    location.map_or(process::Running::No, |location| find_running(&running_targets(app, location)))
}

/// The message and the card's cause when `running` says the copy at `location` or its
/// command-line tool is running; `None` when neither is. `details` (an error code, a file) goes
/// before the program in the card's details.
fn open_failure(app: &CraftApp, location: &Path, running: &process::Running, details: Option<&str>) -> Option<(String, InstallFailure)> {
    let (error, blocker, program) = match running {
        process::Running::No => return None,
        process::Running::Confirmed(path) if path.as_path() == location => {
            (format!("{} is running. Quit it, then try again.", app.name), Blocker::AppOpen, path.display().to_string())
        }
        process::Running::Confirmed(path) => {
            (format!("{}'s command-line tool is running. Quit it, then try again.", app.name), Blocker::AppOpen, path.display().to_string())
        }
        process::Running::Possible(name) => {
            (format!("A program named {name} is running. If it is {}, quit it, then try again.", app.name), Blocker::MaybeAppOpen, name.clone())
        }
    };
    let details = details.into_iter().map(str::to_string).chain(std::iter::once(program)).collect::<Vec<_>>().join(" · ");
    Some((error, InstallFailure { blocker, details }))
}

/// The look a downgrade takes again once its installer turn starts, before it removes anything:
/// `Err` with the message, and the card's cause in `blocked`, when the copy at `location` or its
/// command-line tool is running. `Ok` without a copy to look for.
#[cfg(any(windows, test))]
fn closed_before_removal(
    app: &CraftApp,
    location: Option<&Path>,
    find_running: FindRunning<'_>,
    blocked: &mut Option<InstallFailure>,
) -> Result<(), String> {
    let Some(location) = location else { return Ok(()) };
    match open_failure(app, location, &find_running(&running_targets(app, location)), None) {
        Some((error, failure)) => {
            *blocked = Some(failure);
            Err(error)
        }
        None => Ok(()),
    }
}

#[cfg(any(windows, test))]
fn blocked_by_running(
    app: &CraftApp,
    location: Option<&Path>,
    running: Option<&process::Running>,
    blocked: &mut Option<InstallFailure>,
) -> Result<(), String> {
    let location = location.unwrap_or_else(|| Path::new(app.name));
    let name = location.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| app.name.to_string());
    let fallback = process::Running::Possible(name);
    match open_failure(app, location, running.unwrap_or(&fallback), None) {
        Some((error, failure)) => {
            *blocked = Some(failure);
            Err(error)
        }
        None => Ok(()),
    }
}

#[cfg(any(windows, test))]
fn closed_before_removals(
    app: &CraftApp,
    locations: &[PathBuf],
    find_running: FindRunning<'_>,
    blocked: &mut Option<InstallFailure>,
) -> Result<(), String> {
    for location in locations {
        closed_before_removal(app, Some(location), find_running, blocked)?;
    }
    Ok(())
}

/// The card's cause when the Windows Installer stopped an install with `code` (its log at
/// `log`; a downgrade's removal step writes none), and a message to show instead of the
/// installer's own when the log or a running app explains it.
/// Error 1618 is another installation in progress. Error 1603 says only that the installation
/// failed. Its log can name the cause: a failed launch condition, whose message goes in the
/// details (a downgrade's counts as a plain failure, since its removal step already ran), or a
/// missing cached package of the installed version. Otherwise it is an installer failure, and
/// when `running`, checked after the installer stopped, finds the copy at `location` or its
/// command-line tool, that program goes in the details after the code. `downgrade` is the error of a downgrade that one of its
/// steps stopped with `code`: it says what is installed now, so it stays the message and ends
/// the details. `None` for success and for a dismissed prompt. This is the case where the
/// downgrade removed nothing; [`msi_failure_after`] takes whether it did.
#[cfg(test)]
fn msi_failure(
    app: &CraftApp,
    location: Option<&Path>,
    code: i32,
    log: Option<&Path>,
    downgrade: Option<&str>,
    running: impl FnOnce() -> process::Running,
) -> Option<(Option<String>, InstallFailure)> {
    msi_failure_after(app, location, code, log, downgrade, false, running)
}

/// [`msi_failure`], with `removed` set when the downgrade had already removed the installed
/// version before the step that stopped. Another installation (1618) stopping a step after that
/// removal is an installer failure rather than a wait-and-retry: the app is no longer as it was.
#[cfg(any(windows, test))]
fn msi_failure_after(
    app: &CraftApp,
    location: Option<&Path>,
    code: i32,
    log: Option<&Path>,
    downgrade: Option<&str>,
    removed: bool,
    running: impl FnOnce() -> process::Running,
) -> Option<(Option<String>, InstallFailure)> {
    let raw = format!("MSI {code}");
    let cause = if code == 1603 { log.and_then(msi_log::cause) } else { None };
    let log = log.map(|log| log.display().to_string());
    let details = |first: String| std::iter::once(first).chain(log.clone()).chain(downgrade.map(str::to_string)).collect::<Vec<_>>().join(" · ");
    let failure = |blocker| InstallFailure { blocker, details: details(raw.clone()) };
    // A downgrade's own error says what is installed now, so it stays the message.
    let message = |error: String| downgrade.is_none().then_some(error);
    match (code, cause) {
        (0 | 3010 | 1641, _) => None,
        (1602, _) if downgrade.is_none() => None,
        (1618, _) if downgrade.is_some() && removed => Some((None, failure(Blocker::InstallerFailed))),
        (1618, _) => Some((None, failure(Blocker::InstallerBusy))),
        (1603, Some(msi_log::Cause::LaunchCondition(condition))) => {
            let error = condition.as_ref().map(|text| format!("{}'s installer stopped at one of its own checks: {text}", app.name));
            let first = condition.map_or_else(|| raw.clone(), |text| format!("{raw} · {text}"));
            // A downgrade removed the installed version before this step, so it changed something.
            let blocker = if downgrade.is_some() { Blocker::InstallerFailed } else { Blocker::InstallerCondition };
            Some((error.and_then(message), InstallFailure { blocker, details: details(first) }))
        }
        (1603, Some(msi_log::Cause::CachedPackageMissing)) => {
            let error = format!(
                "The Windows Installer can't find its saved copy of the installer of the {} version installed now, so it can't replace that version. Repair that version from its own installer (msiexec /fv with the installer's path), then try again.",
                app.name
            );
            Some((message(error), failure(Blocker::CachedPackageMissing)))
        }
        // A copy found running after the installer stopped may have been opened since, so it is
        // shown in the details next to the code and is not given as the cause.
        (1603, None) => {
            let open = location.and_then(|location| open_failure(app, location, &running(), None));
            let first = open.map_or_else(|| raw.clone(), |(_, open)| format!("{raw} · {}", open.details));
            Some((None, InstallFailure { blocker: Blocker::InstallerFailed, details: details(first) }))
        }
        (_, _) => Some((None, failure(Blocker::InstallerFailed))),
    }
}

/// The card's cause and message when Windows refuses to remove or write `file` with error
/// `code` while replacing a portable copy. Code 32 reports a file in use; code 5 reports denied
/// access. A running copy at `location` or its command-line tool is included in the details.
/// Failed restoration or retained installation folders keep the full error message.
#[cfg(any(windows, test))]
fn file_failure(
    app: &CraftApp,
    location: Option<&Path>,
    code: i32,
    file: &Path,
    error: &str,
    running: &process::Running,
) -> (Option<String>, InstallFailure) {
    let raw = format!("Windows error {code} · {}", file.display());
    let (message, mut failure) = match code {
        32 => (
            format!("Another program is using {}. Close it, then try again.", file.display()),
            InstallFailure { blocker: Blocker::FileInUse, details: raw },
        ),
        _ => (format!("Windows denied access to {}.", file.display()), InstallFailure { blocker: Blocker::AccessDenied, details: raw }),
    };
    if let Some((_, observed)) = location.and_then(|location| open_failure(app, location, running, None)) {
        failure.details = format!("{} · {}", failure.details, observed.details);
    }
    if error.contains("could not restore the previous version") || error.contains("the installation folder was retained") {
        failure.details = format!("{} · {error}", failure.details);
        return (None, failure);
    }
    (Some(message), failure)
}

/// Rejects an artifact whose own identity disagrees with the release that authorized it.
///
/// A feed or GitHub converter supplies the release version, the asset filename, and the download
/// URL independently. The downgrade guard and the persisted record both trust `release.version`,
/// so a controller could advertise a new version while pointing at an older official artifact —
/// bypassing the guard and recording a false installed version (finding: version not bound to the
/// release). We require the version encoded in the asset filename and the release tag embedded in
/// the download URL to agree with the release version before any bytes are fetched.
pub(crate) fn bind_artifact_version(app: &CraftApp, release: &Release, asset: &Asset) -> Result<(), String> {
    let mismatch = || format!("{}'s download does not match the advertised version {}.", app.name, release.version_label());
    let release_version = release.version.as_ref();

    // The version in the asset filename (`<stem>-<version>-<os>-<arch>.<ext>`), when it carries one.
    let stems: Vec<&str> = app.stems().collect();
    if let Some(release_version) = release_version
        && let Some(parsed) = artcraft_launcher_core::platform::parse_asset_name(&asset.name, &stems)
        && version::parse(&parsed.version).as_ref() != Some(release_version)
    {
        return Err(mismatch());
    }

    // The release tag and filename embedded in a release download URL (`.../releases/download/<tag>/<name>`).
    if let Some(rest) = asset.url.split("/releases/download/").nth(1) {
        let mut parts = rest.split('/');
        let tag = parts.next().unwrap_or("");
        let url_filename = parts.next().unwrap_or("");
        if tag.is_empty()
            || release_version
                .map_or(tag != release.tag, |release_version| tag != release.tag && version::parse(tag).as_ref() != Some(release_version))
        {
            return Err(mismatch());
        }
        if !url_filename.is_empty() && url_filename != asset.name {
            return Err(format!("{}'s download URL filename does not match selected asset {}.", app.name, asset.name));
        }
    }
    Ok(())
}

/// What a new install would write over: something already at its destination that the launcher
/// didn't put there.
pub fn occupied(
    app: &CraftApp,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] asset: &Asset,
    kind: PackageKind,
    existing: Option<&Installed>,
    previous: Option<&Record>,
    locations: &InstallLocations,
    paths: &Paths,
) -> Result<Option<PathBuf>, String> {
    if existing.is_some() || previous.is_some() {
        return Ok(None);
    }
    let folder = destination(app, kind, None, None, locations)?;
    let target = match kind {
        PackageKind::Msi => folder,
        PackageKind::PortableZip => Some(folder.unwrap_or_else(|| paths.apps()).join(app.id)),
        PackageKind::Dmg => {
            folder.and_then(|f| app.mac_bundle_names().map(|n| f.join(format!("{n}.app"))).find(|t| std::fs::symlink_metadata(t).is_ok()))
        }
        #[cfg(target_os = "linux")]
        PackageKind::AppImage => folder.or_else(crate::detect::linux::appimage_dir).map(|f| f.join(&asset.name)),
        _ => None,
    };
    Ok(target.filter(|t| std::fs::symlink_metadata(t).is_ok()))
}

/// An MSI update keeps the folder of the copy it replaces only when that copy was found in the
/// record's own scope. A path found by the launch-only fallback, in another scope, is never passed
/// to the installer: the update then keeps the record's context and the package's own folder.
#[cfg(windows)]
fn msi_update_folder(app: &CraftApp, kind: PackageKind, existing: Option<&Installed>, destination: Option<PathBuf>) -> Option<PathBuf> {
    match existing {
        Some(inst) if kind == PackageKind::Msi && inst.source == InstallSource::Msi => {
            let in_scope = inst.package.as_deref().is_some_and(|code| crate::detect::windows::location_is_in_record_scope(app, code, &inst.location));
            keep_if_in_scope(destination, in_scope)
        }
        _ => destination,
    }
}

#[cfg(windows)]
fn keep_if_in_scope(destination: Option<PathBuf>, in_scope: bool) -> Option<PathBuf> {
    destination.filter(|_| in_scope)
}

/// The folder a new copy goes in: beside the launcher's copy it replaces, else the user's choice,
/// else the platform default (`None`). macOS updates find their bundle's folder themselves.
fn destination(
    app: &CraftApp,
    kind: PackageKind,
    existing: Option<&Installed>,
    previous: Option<&Record>,
    locations: &InstallLocations,
) -> Result<Option<PathBuf>, String> {
    if kind == PackageKind::PortableZip && previous.is_some_and(|record| record.kind == PackageKind::PortableZip) {
        return Ok(None);
    }
    if let Some(inst) = existing {
        let exe = Path::new(&inst.location);
        return Ok(match kind {
            PackageKind::AppImage => previous.filter(|r| r.kind == kind).and_then(|r| r.path.parent()).map(Path::to_path_buf),
            PackageKind::Msi => exe.parent().filter(|_| exe.is_absolute()).map(Path::to_path_buf),
            _ => None,
        });
    }
    let Some(folder) = locations.folder(app.id) else { return Ok(None) };
    if !matches!(kind, PackageKind::Dmg | PackageKind::AppImage | PackageKind::Msi | PackageKind::PortableZip) || process::in_sandbox() {
        return Err("custom install folders aren't supported on this system".into());
    }
    let parent = selected_folder(folder, kind != PackageKind::Msi)?;
    Ok(Some(if kind == PackageKind::Msi { parent.join(app.name) } else { parent }))
}

/// The folder a new install goes inside when the person hasn't chosen one, so the UI can show
/// that folder instead of only saying "System default". The answer follows the package: a
/// Windows MSI installs for everyone into `Program Files\ArtCraft\<App>`, and a 32-bit package
/// into the 32-bit Program Files, so `arch` is the package's architecture when the release names
/// one and `None` (the release is unknown) answers nothing. A portable ZIP unpacks into the
/// launcher's own `apps` folder. A macOS app goes wherever the installer would put it
/// (`/Applications`, or `~/Applications` when the system folder is not writable). Formats the
/// system itself manages (the distro's packages on Linux, Flatpak) have no single folder, so
/// they answer `None`.
pub fn default_folder(kind: PackageKind, arch: Option<Arch>, paths: &Paths) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        match kind {
            PackageKind::Msi => match arch {
                Some(Arch::X86) => {
                    Some(PathBuf::from(std::env::var_os("ProgramFiles(x86)").or_else(|| std::env::var_os("ProgramFiles"))?).join("ArtCraft"))
                }
                Some(_) => Some(PathBuf::from(std::env::var_os("ProgramFiles")?).join("ArtCraft")),
                None => None,
            },
            PackageKind::PortableZip => Some(paths.apps()),
            _ => None,
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (arch, paths);
        (kind == PackageKind::Dmg).then(macos::default_applications_dir).flatten()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (kind, arch, paths);
        None
    }
}

fn selected_folder(folder: &str, writable: bool) -> Result<PathBuf, String> {
    let path = if folder == "~" {
        dirs::home_dir().ok_or("no home folder")?
    } else if let Some(relative) = folder.strip_prefix("~/") {
        dirs::home_dir().ok_or("no home folder")?.join(relative)
    } else {
        PathBuf::from(folder)
    };
    let invalid = |reason: &str| format!("couldn't use install folder {}: {reason}", path.display());
    if folder.chars().any(|c| c.is_control() || (cfg!(windows) && c == '"')) {
        return Err(invalid("the path contains invalid characters"));
    }
    if !path.is_absolute() {
        return Err(invalid("choose an absolute path"));
    }
    if !path.is_dir() {
        return Err(invalid("the folder is unavailable. Create it or reconnect its drive first"));
    }
    if writable {
        write_probe(&path).map_err(|e| invalid(&e.to_string()))?;
    }
    Ok(path)
}

/// Creates and removes a scratch file in `dir`, the way a real write would be refused.
fn write_probe(dir: &Path) -> std::io::Result<()> {
    let probe = dir.join(format!(
        ".artcraft-launcher-write-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
    ));
    drop(std::fs::OpenOptions::new().write(true).create_new(true).open(&probe)?);
    std::fs::remove_file(&probe)
}

/// The folder a new macOS app goes inside: `system` (`/Applications`) when this account can
/// create files there, else `Applications` in `home`. It creates nothing, so the install-folder
/// hint can ask on a redraw: `write_probe` takes a fresh name with `create_new`, so a link
/// planted in `/Applications` is never followed and no existing file is touched. The installer
/// creates `~/Applications` itself when it gets that answer.
#[cfg(any(target_os = "macos", test))]
fn mac_applications_dir(system: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if write_probe(system).is_ok() {
        return Some(system.to_path_buf());
    }
    home.map(|home| home.join("Applications"))
}

#[cfg(any(windows, test))]
fn msi_folder_argument(path: &Path) -> Result<String, String> {
    let value = path.to_str().ok_or("unusual characters in a path")?;
    if value.chars().any(|c| c == '"' || c.is_control()) {
        return Err(format!("couldn't use install folder {value}: the path contains invalid characters"));
    }
    Ok(format!("INSTALLFOLDER=\"{value}\""))
}

/// The Windows Installer context an update must keep. A per-machine install elevates and writes
/// HKLM registrations; a per-user one must not silently become a second, per-machine copy (or
/// the other way round). A fresh install is always `PerMachine`.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MsiScope {
    PerUser,
    PerMachine,
}

/// The `msiexec` properties that ask a dual-scope package for `scope`. Passing the context
/// explicitly on every update also keeps a per-machine update working when the package's own
/// default has since changed.
///
/// `ALLUSERS=1` is what the current per-machine-only packages already set themselves, so it
/// changes nothing for them; `ALLUSERS=2` with `MSIINSTALLPERUSER=1` is the documented
/// single-package way to request a per-user install of a dual-scope package. A per-user
/// registered copy can only come from a dual-scope package, so its updates can safely ask for
/// one.
#[cfg(any(windows, test))]
fn msi_scope_arguments(scope: Option<MsiScope>) -> Vec<&'static str> {
    match scope {
        Some(MsiScope::PerUser) => vec!["ALLUSERS=2", "MSIINSTALLPERUSER=1"],
        Some(MsiScope::PerMachine) => vec!["ALLUSERS=1"],
        None => Vec::new(),
    }
}

/// Where `asset` is downloaded to (and its partial file kept while unfinished).
pub fn download_path(paths: &Paths, asset: &Asset) -> PathBuf {
    paths.downloads().join(&asset.name)
}

#[allow(dead_code)]
fn record(version: &str, kind: PackageKind, path: PathBuf, files: Vec<PathBuf>, needs_root: bool) -> Record {
    Record { version: version.to_string(), kind, path, installed_at: crate::now(), files, needs_root }
}

/// The package format to install `app` with: the format of the copy that's there (an update
/// stays a `.deb` update), else the user's choice, else the best this system supports.
///
/// Returns an empty `Vec` when `app` is already installed outside the launcher (such as an AUR
/// or repository Arch package) and must not be updated or replaced by the launcher.
pub fn choose_kinds(app: &CraftApp, existing: Option<&Installed>, record: Option<&Record>, preferred: &[PackageKind]) -> Vec<PackageKind> {
    choose_kinds_on(app, existing, record, preferred, &SystemKinds::now())
}

/// What this system can install: its package formats ([`available_kinds`]) and whether pacman can
/// take the release's own Arch package. Asking can run a program on the host (inside the Flatpak
/// sandbox), so a question asked for every app on every check keeps one for a while.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemKinds {
    pub available: Vec<PackageKind>,
    pub can_pacman: bool,
}

impl SystemKinds {
    /// Asks this system now.
    pub fn now() -> Self {
        let available = available_kinds();
        let can_pacman = available.contains(&PackageKind::ArchPkg) || can_pacman();
        Self { available, can_pacman }
    }
}

/// [`choose_kinds`] on what `system` can install, without asking it again.
pub fn choose_kinds_on(
    app: &CraftApp,
    existing: Option<&Installed>,
    record: Option<&Record>,
    preferred: &[PackageKind],
    system: &SystemKinds,
) -> Vec<PackageKind> {
    choose_kinds_with(app, existing, record, preferred, &system.available, system.can_pacman)
}

pub(crate) fn choose_kinds_with(
    app: &CraftApp,
    existing: Option<&Installed>,
    record: Option<&Record>,
    preferred: &[PackageKind],
    available: &[PackageKind],
    can_pacman: bool,
) -> Vec<PackageKind> {
    // Formats the launcher can't verify for this app (a macOS build with no `mac_team`) never count.
    let available: Vec<PackageKind> = available.iter().copied().filter(|k| app.installs(*k)).collect();
    let available = available.as_slice();
    if let Some(inst) = existing {
        let kind = match inst.source {
            InstallSource::Launcher => record.map(|r| r.kind),
            InstallSource::MacApp => Some(PackageKind::Dmg),
            InstallSource::Msi => Some(PackageKind::Msi),
            InstallSource::Deb => Some(PackageKind::Deb),
            InstallSource::Rpm => Some(PackageKind::Rpm),
            // The release's own Arch package is updated like a .deb. AUR builds and repository
            // packages are updated outside the launcher (see `managed_elsewhere`); the launcher
            // opens and removes them but never replaces them.
            InstallSource::Pacman if is_release_arch_package(app, inst) => Some(PackageKind::ArchPkg),
            InstallSource::Pacman => return Vec::new(),
            // Repository-managed Flatpaks are externally managed: the launcher will not
            // replace them with a downloaded local .flatpak bundle.
            InstallSource::Flatpak if inst.externally_managed => return Vec::new(),
            InstallSource::Flatpak => Some(PackageKind::Flatpak),
            InstallSource::AppImage => Some(PackageKind::AppImage),
            InstallSource::Binary => Some(PackageKind::TarGz),
        };
        if let Some(k) = kind.filter(|k| available.contains(k) || (*k == PackageKind::ArchPkg && can_pacman)) {
            return vec![k];
        }
    }
    let mut kinds: Vec<PackageKind> = preferred.iter().copied().filter(|k| available.contains(k)).collect();
    for k in available {
        if !kinds.contains(k) {
            kinds.push(*k);
        }
    }
    kinds
}

/// The resolved local signature policy must be understood before offering a Nightly
/// Arch package. Unknown or signature-required hosts retain their existing installation.
#[cfg(target_os = "linux")]
fn pacman_policy_requires_local_sig(policy: &str) -> bool {
    let mut recognized = false;
    let mut required = true;
    for token in policy.split_whitespace() {
        match token {
            "Required" | "PackageRequired" => {
                recognized = true;
                required = true;
            }
            "Optional" | "PackageOptional" | "Never" | "PackageNever" => {
                recognized = true;
                required = false;
            }
            _ => {}
        }
    }
    !recognized || required
}

#[cfg(target_os = "linux")]
fn pacman_requires_local_sig() -> bool {
    crate::process::run("pacman-conf", &["LocalFileSigLevel"], std::time::Duration::from_secs(5))
        .map_or(true, |policy| pacman_policy_requires_local_sig(&policy))
}

/// Whether this system has a working pacman installation, pacman database, polkit (`pkexec`), and
/// local-package signature policy compatible with launcher-verified local packages.
fn can_pacman() -> bool {
    #[cfg(target_os = "linux")]
    return find_in(&SYSTEM_BIN_DIRS, std::ffi::OsStr::new("pacman")).is_some()
        && crate::detect::linux::has_pacman_db()
        && pkexec().is_some()
        && !pacman_requires_local_sig();
    #[cfg(not(target_os = "linux"))]
    return false;
}

/// Whether a pacman install is the release's own Arch package rather than an AUR build. The
/// release names it by the bundle id (`ai.storyteller.<app>`), which no AUR package uses
/// (they are `<app>`, `<app>-bin` and `<app>-git`), so an AUR helper never mistakes it
/// for one of its own and rebuilds it from source.
pub fn is_release_arch_package(app: &CraftApp, installed: &Installed) -> bool {
    installed.source == InstallSource::Pacman && installed.package.as_deref() == Some(&app.bundle_id())
}

/// Package formats this machine can install, best first.
pub fn available_kinds() -> Vec<PackageKind> {
    #[cfg(target_os = "macos")]
    return vec![PackageKind::Dmg];
    #[cfg(windows)]
    return vec![PackageKind::Msi, PackageKind::PortableZip];
    #[cfg(target_os = "linux")]
    return linux::available_kinds();
    #[cfg(target_os = "freebsd")]
    return vec![PackageKind::TarGz];
    #[allow(unreachable_code)]
    Vec::new()
}

/// Waits for this job's turn to download ([`DOWNLOADS`]), unless every file it needs is already
/// here from an earlier try (that only needs checking). `asset` is the file being installed; a
/// downgrade that puts back the installed version also fetches that version's package.
fn download_turn(app: &CraftApp, asset: &Asset, job: &mut Job<'_>) -> Result<Option<crate::downloads::Turn<'static>>, String> {
    let here = |asset: &Asset| crate::http::finished(&download_path(job.paths, asset), asset.size);
    let put_back_here = match job.downgrade {
        Some(Downgrade::Reinstall { asset, .. }) => here(asset),
        Some(Downgrade::KeepOldCopy) | None => true,
    };
    let place = job.place.take();
    if here(asset) && put_back_here {
        // Everything is here: the place in line isn't needed.
        drop(place);
        return Ok(None);
    }
    let dest = download_path(job.paths, asset);
    let phase = &mut *job.phase;
    let mut queued = false;
    let place = place.unwrap_or_else(|| DOWNLOADS.join(app.id));
    let turn = place.turn(&|| job.stop.check(), &mut || {
        queued = true;
        phase(JobPhase::Queued);
    })?;
    if queued {
        log::info!("{}: its turn to download came", app.name);
        let done = crate::http::partial_bytes(&dest, asset.size).unwrap_or(0);
        phase(JobPhase::Downloading { done, total: asset.size });
    }
    Ok(Some(turn))
}

/// Fetches `asset` into the download folder, checked against its published SHA-256: the feed's
/// or GitHub's per-file digest, else the release's `SHA256SUMS.txt`. A release with neither is
/// refused before anything is fetched: a file nothing vouches for is never installed (#90).
/// Returns the file and the checksum it was checked against.
pub(crate) fn download(release: &Release, asset: &Asset, job: &mut Job<'_>) -> Result<(PathBuf, String), String> {
    if !release::valid_file_name(&asset.name) {
        return Err("the release has an unexpected file name".into());
    }
    let sha = match &asset.sha256 {
        Some(s) => Some(s.clone()),
        None => published_checksum(release, asset, job.http)?,
    };
    let Some(sha) = sha else {
        return Err(format!(
            "the release publishes no checksum for {}, so it can't be verified and wasn't installed. Try again later, or report it on GitHub.",
            asset.name
        ));
    };
    let dest = download_path(job.paths, asset);
    let phase = &mut *job.phase;
    let fetched = job.http.download(&asset.url, &dest, asset.size, &sha, job.stop, &mut |t| match t {
        Transfer::Bytes { done, total } => phase(JobPhase::Downloading { done, total }),
        Transfer::Reconnecting { done, total } => phase(JobPhase::Reconnecting { done, total }),
    });
    if fetched.as_ref().is_err_and(|e| artcraft_launcher_core::protocol::is_paused(e) || e == CANCELLED) {
        job.paused = Some((dest.clone(), asset.size));
    }
    fetched?;
    (job.phase)(JobPhase::Verifying);
    Ok((dest, sha))
}

/// The file's line in the release's `SHA256SUMS.txt`. `Ok(None)` only when the release really
/// publishes no checksum for it; a list that exists but can't be fetched is an error, so a
/// network hiccup never downgrades the check.
fn published_checksum(release: &Release, asset: &Asset, http: &Http) -> Result<Option<String>, String> {
    let Some(sums) = release.sums_asset() else { return Ok(None) };
    let Some(text) = http.get_text(&sums.url).map_err(|e| format!("couldn't fetch the release's checksums ({e}). Try again"))? else {
        return Ok(None);
    };
    Ok(release::parse_sha256sums(&text).into_iter().find(|(_, n)| *n == asset.name).map(|(h, _)| h))
}

/// When `installed` is owned by something the launcher doesn't drive, what to tell the user
/// instead of installing a second copy. Arch packages other than the release's own are removed
/// through pacman like any system package, but updated by whatever they came from: a system
/// update for a repository package (Omarchy's, Chaotic-AUR, ...), the user's AUR helper (which
/// builds as the user and can't run behind the password prompt) for anything else.
pub fn managed_elsewhere(app: &CraftApp, installed: &Installed, uninstall: bool) -> Option<String> {
    managed_elsewhere_with(app, installed, uninstall, pacman_repo)
}

/// Whether the launcher leaves `installed` to whatever installed it, as [`managed_elsewhere`]
/// says, without asking pacman which repository to name in the message: for a question that only
/// needs the answer, such as whether an update can be installed.
pub fn is_managed_elsewhere(app: &CraftApp, installed: &Installed) -> bool {
    managed_elsewhere_with(app, installed, false, |_| None).is_some()
}

fn managed_elsewhere_with(app: &CraftApp, installed: &Installed, uninstall: bool, repo_fn: impl Fn(&str) -> Option<String>) -> Option<String> {
    match installed.source {
        InstallSource::Pacman if !uninstall && !is_release_arch_package(app, installed) => {
            let pkg = installed.package.clone().unwrap_or_else(|| app.id.to_string());
            Some(pacman_update_hint(app, &pkg, repo_fn(&pkg).as_deref()))
        }
        InstallSource::Flatpak if !uninstall && installed.externally_managed => {
            let default_id = app.bundle_id();
            let pkg = installed.package.as_deref().unwrap_or(&default_id);
            let scope = crate::packages::flatpak_scope(installed.installation.as_deref());
            Some(format!("{} was installed from a Flatpak repository. Update it with flatpak update {scope} {pkg}", app.name))
        }
        InstallSource::Binary => Some(format!("{} was installed outside the launcher. Update or remove it the way it was installed.", app.name)),
        _ => None,
    }
}

/// How to update an Arch package the launcher doesn't own: `repo` is the sync repository it
/// comes from, or `None` for a foreign (AUR) package.
fn pacman_update_hint(app: &CraftApp, pkg: &str, repo: Option<&str>) -> String {
    let helper = ["paru", "yay"].into_iter().find(|h| which(h).is_some());
    let cmd = match helper {
        Some(h) => format!("{h} -S {pkg}"),
        None => format!("your AUR helper (for example: yay -S {pkg})"),
    };
    if let Some(repo) = repo {
        return format!("{} was installed from the {repo} repository or the AUR ({pkg}). Update it with {cmd} or sudo pacman -Syu", app.name);
    }
    format!("{} was installed from the AUR ({pkg}). Update it with {cmd}", app.name)
}

/// The sync repository (`extra`, `omarchy`, ...) that carries the installed package `pkg`, or
/// `None` when no configured repository does (an AUR or locally built package) or pacman can't
/// be asked.
fn pacman_repo(pkg: &str) -> Option<String> {
    #[cfg(target_os = "linux")]
    if !crate::detect::linux::has_pacman_db() {
        return None;
    }
    let pacman = which("pacman")?;
    let t = std::time::Duration::from_secs(5);
    // For packages carried by a configured sync repository, ask pacman -Si which repo carries it.
    // pacman translates its field names; the C locale keeps "Repository" parseable.
    let mut si = process::command(&pacman);
    si.args(["-Si", "--", pkg]).env("LC_ALL", "C");
    let out = process::run_command(si, "pacman", t).ok()?;
    parse_pacman_repo(&out)
}

/// The `Repository` field of `pacman -Si` output (the first one, when several repos carry it:
/// that is the one pacman installs from).
fn parse_pacman_repo(si: &str) -> Option<String> {
    si.lines().find_map(|l| {
        let (key, value) = l.split_once(':')?;
        (key.trim() == "Repository").then(|| value.trim().to_string()).filter(|r| !r.is_empty())
    })
}

/// Removes an installed copy. `phase` hears when the removal has to wait for another install;
/// `stop` cancels it while it waits.
pub fn uninstall(
    app: &CraftApp,
    installed: &Installed,
    record: Option<&Record>,
    paths: &Paths,
    stop: &Stop,
    phase: &mut dyn FnMut(JobPhase),
) -> Result<(), String> {
    uninstall_checking(app, installed, record, paths, stop, phase, &process::app_running)
}

/// [`uninstall`] with `find_running` telling whether the copy or its command-line tool is running.
fn uninstall_checking(
    app: &CraftApp,
    installed: &Installed,
    record: Option<&Record>,
    paths: &Paths,
    stop: &Stop,
    phase: &mut dyn FnMut(JobPhase),
    find_running: FindRunning<'_>,
) -> Result<(), String> {
    let _ = (record, stop, &phase, paths);
    let path = PathBuf::from(&installed.location);
    if let Some(msg) = managed_elsewhere(app, installed, true) {
        return Err(msg);
    }
    if matches!(installed.source, InstallSource::MacApp | InstallSource::Msi | InstallSource::AppImage | InstallSource::Launcher)
        && let Some((error, _)) = open_failure(app, &path, &find_running(&running_targets(app, &path)), None)
    {
        return Err(error);
    }
    match installed.source {
        #[cfg(windows)]
        InstallSource::Launcher if record.is_some_and(|r| r.kind == PackageKind::PortableZip) => {
            crate::portable::remove(app, record.ok_or("the launcher has no record of these files")?)
        }
        #[cfg(windows)]
        InstallSource::Msi => {
            windows::uninstall_msi(app, stop, phase, &mut |locations| closed_before_removals(app, locations, find_running, &mut None))
        }
        #[cfg(target_os = "macos")]
        InstallSource::MacApp | InstallSource::Launcher => macos::move_to_trash(&path),
        #[cfg(target_os = "linux")]
        InstallSource::Deb | InstallSource::Rpm | InstallSource::Pacman | InstallSource::Flatpak => {
            linux::remove_package(app, installed, stop, phase)
        }
        #[cfg(target_os = "freebsd")]
        InstallSource::Launcher => match record {
            Some(r) => freebsd::remove_files(app.id, &r.files, r.needs_root),
            None => Err("the launcher has no record of these files".into()),
        },
        #[cfg(target_os = "linux")]
        InstallSource::AppImage => remove_appimage(app, &path, record),
        // A tarball the launcher unpacked into its own folder: take the tree out and leave the
        // app's settings (`home/`) alone, so a reinstall finds its projects where they were.
        #[cfg(target_os = "linux")]
        InstallSource::Launcher if record.is_some_and(|r| r.kind == PackageKind::TarGz) => linux::remove_tree(app, paths),
        #[cfg(target_os = "linux")]
        InstallSource::Launcher => remove_appimage(app, &path, record),
        other => Err(format!("{} can't be removed from here", other.label())),
    }
}

/// Deletes an AppImage, the menu entry and icon the launcher wrote for it, and the menu entry
/// the app may have written for itself on first run.
#[cfg(target_os = "linux")]
fn remove_appimage(app: &CraftApp, path: &Path, record: Option<&Record>) -> Result<(), String> {
    if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("AppImage")) || !path.is_file() {
        return Err(format!("{} isn't an AppImage, so it was left alone", path.display()));
    }
    // AppImages found elsewhere (Gear Lever's ~/AppImages, ~/.local/bin) are the user's own:
    // remove only the launcher's folder or a copy the launcher recorded installing.
    let ours =
        path.parent().is_some_and(|dir| crate::detect::linux::appimage_dir().is_some_and(|own| own == dir)) || record.is_some_and(|r| r.path == path);
    if !ours {
        return Err(format!("{} wasn't installed by the launcher. Remove it the way it was added.", path.display()));
    }
    std::fs::remove_file(path).map_err(|e| format!("couldn't remove {} ({e})", path.display()))?;
    linux::unintegrate(app, path, record);
    Ok(())
}

/// Starts an installed app with `args` (the user's launch flags) on its command line.
pub fn launch(app: &CraftApp, installed: &Installed, paths: &Paths, args: &[String]) -> Result<(), String> {
    if let Some(notice) = launch_with_notice(app, installed, paths, args)? {
        log::warn!("{notice}");
    }
    Ok(())
}

pub(crate) fn launch_with_notice(app: &CraftApp, installed: &Installed, paths: &Paths, args: &[String]) -> Result<Option<&'static str>, String> {
    let _ = paths;
    let path = Path::new(&installed.location);
    // Every app is told where the shared version-choice file is (see `craft_update::pins`), so
    // it finds it even when its own data folder points elsewhere: a redirected home, a sandbox,
    // or a launcher whose data folder moved.
    let pins = craft_update::pins::Pins::default_path();
    let env: Vec<(&str, &std::ffi::OsStr)> = pins.iter().map(|p| (craft_update::pins::PATH_ENV, p.as_os_str())).collect();
    #[cfg(target_os = "linux")]
    let mut notice = None;
    #[cfg(not(target_os = "linux"))]
    let notice = None;
    match installed.source {
        InstallSource::Flatpak => {
            let mut cmd = process::flatpak_command();
            cmd.arg("run");
            cmd.arg(crate::packages::flatpak_scope(installed.installation.as_deref()));
            cmd.args(process::env_args(&env));
            #[cfg(target_os = "linux")]
            match crate::agents::flatpak_agent_args(app) {
                Ok(agent_args) => {
                    cmd.args(agent_args);
                }
                Err(message) => notice = Some(message),
            }
            // The id detection found it under, which may be one of the app's older ones.
            cmd.arg(installed.package.clone().unwrap_or_else(|| app.bundle_id()));
            // After the app's id: flags before it would go to `flatpak run` itself.
            cmd.args(args);
            process::spawn_detached(cmd)
        }
        // `open` starts the app through Launch Services, which gives it the user's real home, so
        // it finds the file at its default path; not every macOS `open` takes an environment.
        InstallSource::MacApp => process::open_app(path, args),
        // A tarball the launcher unpacked into its own folder: run it here, against its own
        // home, rather than on the host through `flatpak-spawn` (which is what `launch_binary`
        // would do inside the sandbox). Its settings then land beside it instead of in the
        // launcher's or the host's home folder.
        #[cfg(target_os = "linux")]
        InstallSource::Launcher if path.starts_with(paths.apps()) => {
            let home = paths.app_home(app.id);
            prepare_home(&home);
            let mut cmd = process::command(path);
            cmd.args(args);
            for (name, value) in home_env(&home) {
                cmd.env(name, value);
            }
            // Its data folder now points inside its own home, so this is the only way it finds
            // the real version-choice file.
            cmd.envs(env.iter().copied());
            if let Some(dir) = path.parent() {
                cmd.current_dir(dir);
            }
            process::spawn_detached(cmd)
        }
        _ if cfg!(target_os = "macos") && path.extension().is_some_and(|e| e == "app") => process::open_app(path, args),
        _ => {
            if !is_resolved_location(path) {
                if cfg!(windows) && installed.source == InstallSource::Msi && path.components().count() < 2 {
                    return Err(format!(
                        "{} is registered with Windows, but the launcher can't find where it put the program. Reinstall it from here.",
                        app.name
                    ));
                }
                return Err(format!("{} isn't where it was installed ({})", app.name, path.display()));
            }
            process::launch_binary_with_env(path, args, &env)
        }
    }
    .map(|()| notice)
    .map_err(|e| format!("Couldn't open {}: {e}", app.name))
}

/// Whether `location` names a program that is really there. Only a full path counts: detection
/// stores the bare app name (`WordCraft`) when it can't find the exe, and `exists()` on that
/// looks in the launcher's working folder, which is its own install folder. With the apps in a
/// custom folder beside the launcher, a folder of that name is there, so the bare name would be
/// passed to spawn and fail with "program not found" instead of asking for a reinstall.
fn is_resolved_location(location: &Path) -> bool {
    location.is_absolute() && location.exists()
}

/// The environment a Craft App unpacked by the launcher runs with: its own `HOME` and the XDG
/// base directories inside it. Apps read their settings from these, so everything they keep
/// (settings, projects, caches) stays in that one folder.
#[cfg(target_os = "linux")]
fn home_env(home: &Path) -> [(&'static str, PathBuf); 5] {
    [
        ("HOME", home.to_path_buf()),
        ("XDG_CONFIG_HOME", home.join(".config")),
        ("XDG_DATA_HOME", home.join(".local/share")),
        ("XDG_CACHE_HOME", home.join(".cache")),
        ("XDG_STATE_HOME", home.join(".local/state")),
    ]
}

/// Creates the folders an app unpacked by the launcher expects to find, and links the host's
/// `~/.vst3` and `~/.clap` (SoundCraft's plugin folders) in when they exist, so an app running
/// inside the sandbox still sees the plugins installed on the host. Every failure here is
/// ignored: the app is worth starting even if its home is not quite ready.
#[cfg(target_os = "linux")]
fn prepare_home(home: &Path) {
    for (_, dir) in home_env(home).iter().skip(1) {
        let _ = std::fs::create_dir_all(dir);
    }
    let Some(real) = dirs::home_dir() else { return };
    if real == home {
        return;
    }
    for name in [".vst3", ".clap"] {
        let link = home.join(name);
        if link.symlink_metadata().is_ok() {
            continue;
        }
        if real.join(name).is_dir() {
            let _ = std::os::unix::fs::symlink(real.join(name), link);
        }
    }
}

/// A new folder of our own inside `dir`, removed when dropped: a predictable name there may be
/// the user's.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn staging_dir(dir: &Path) -> Result<tempfile::TempDir, String> {
    tempfile::Builder::new()
        .prefix(".artcraft-launcher-")
        .tempdir_in(dir)
        .map_err(|e| format!("couldn't create a staging folder in {} ({e})", dir.display()))
}

/// Moves `staged` into place at `dest`, keeping the old copy until the new one is there.
#[allow(dead_code)]
fn swap_into_place(staged: &Path, dest: &Path) -> Result<(), String> {
    swap_into_place_via(staged, dest, |from, to| std::fs::rename(from, to))
}

fn swap_into_place_via(staged: &Path, dest: &Path, rename: impl Fn(&Path, &Path) -> std::io::Result<()>) -> Result<(), String> {
    // Reserve a directory of our own beside the destination. A predictable sibling such as
    // `app.old` may be a user's backup, and must never be removed or overwritten.
    let backup = if dest.exists() {
        let parent = dest.parent().ok_or("the installed app has no parent folder")?;
        let backup = tempfile::Builder::new()
            .prefix(".artcraft-launcher-backup-")
            .tempdir_in(parent)
            .map_err(|e| format!("couldn't create a backup folder in {} ({e})", parent.display()))?;
        rename(dest, &backup.path().join("old")).map_err(|e| format!("couldn't move the old copy aside ({e})"))?;
        Some(backup)
    } else {
        None
    };
    if let Err(e) = rename(staged, dest) {
        if let Some(backup) = backup
            && let Err(restore) = rename(&backup.path().join("old"), dest)
        {
            // A failed rollback must not let TempDir's cleanup delete the only old copy.
            let saved = backup.keep().join("old");
            return Err(format!(
                "couldn't put the new copy in place ({e}); couldn't restore the old copy ({restore}); it was kept at {}",
                saved.display()
            ));
        }
        return Err(format!("couldn't put the new copy in place ({e})"));
    }
    Ok(())
}

/// After unpacking an archive into `dir`: its single top-level folder, if it has one.
#[allow(dead_code)]
fn single_top_folder(dir: &Path) -> Result<PathBuf, String> {
    let entries: Vec<_> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().collect();
    match entries.as_slice() {
        [only] if only.file_type().is_ok_and(|ft| ft.is_dir() && !ft.is_symlink()) => Ok(only.path()),
        _ => Ok(dir.to_path_buf()),
    }
}

/// The app binary inside an unpacked archive: `bin/<id>`, `<id>` or `<id>.exe`.
#[allow(dead_code)]
fn find_binary(root: &Path, app: &CraftApp) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{}.exe", app.id) } else { app.id.to_string() };
    [root.join("bin").join(&exe), root.join(&exe)].into_iter().find(|p| p.is_file())
}

/// Finds a program on `PATH`.
#[allow(dead_code)]
fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

/// The root-owned directories that programs run as root come from. `pkexec` looks a bare program
/// name up on the caller's `PATH`, so it is always handed an absolute path from one of these.
#[cfg(target_os = "linux")]
const SYSTEM_BIN_DIRS: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
/// FreeBSD's packages, polkit's `pkexec` among them, install under `/usr/local`.
#[cfg(target_os = "freebsd")]
const SYSTEM_BIN_DIRS: [&str; 6] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin", "/usr/local/bin", "/usr/local/sbin"];

/// `name` in the first of `dirs` that has it.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn find_in(dirs: &[impl AsRef<Path>], name: &std::ffi::OsStr) -> Option<PathBuf> {
    dirs.iter().map(|d| d.as_ref().join(name)).find(|p| p.is_file())
}

/// `args` with its program as an absolute path: a bare name is looked up in `dirs`.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn with_absolute_program(dirs: &[impl AsRef<Path>], args: &[&std::ffi::OsStr]) -> Result<Vec<std::ffi::OsString>, String> {
    let (program, rest) = args.split_first().ok_or("there is no command to run")?;
    let path = Path::new(program);
    let program = if path.is_absolute() {
        path.to_path_buf()
    } else if path.file_name() == Some(*program) {
        find_in(dirs, program).ok_or_else(|| format!("{} isn't installed", path.display()))?
    } else {
        return Err(format!("{} isn't a program name", path.display()));
    };
    Ok(std::iter::once(program.into_os_string()).chain(rest.iter().map(|a| a.to_os_string())).collect())
}

/// polkit's `pkexec`, from the same directories as the programs it runs.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn pkexec() -> Option<PathBuf> {
    find_in(&SYSTEM_BIN_DIRS, std::ffi::OsStr::new("pkexec"))
}

/// Runs a command as root through polkit (`pkexec`), which shows the desktop's password prompt.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn run_as_root(args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let args = with_absolute_program(&SYSTEM_BIN_DIRS, args)?;
    let pkexec = pkexec().ok_or("installing system-wide needs polkit (pkexec), which isn't installed")?;
    let status = process::command(pkexec).args(&args).status().map_err(|e| format!("couldn't ask for permission ({e})"))?;
    root_outcome(status.code())
}

/// What `pkexec`'s exit code says about the command it ran.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn root_outcome(code: Option<i32>) -> Result<(), String> {
    match code {
        Some(0) => Ok(()),
        // pkexec: 126 = the password prompt was dismissed.
        Some(126) => Err("cancelled".into()),
        // pkexec: 127 = not authorized, no authentication agent, or another pkexec error.
        Some(127) => Err("the system installer stopped with error 127 (usually refused permission or no polkit authentication agent)".into()),
        Some(c) => Err(format!("the system installer stopped with error {c}")),
        None => Err("the system installer was interrupted".into()),
    }
}

/// How the error of an installer call shared by several apps ends (see `linux::shared_outcome`).
const SHARED_CALL: &str = "apps together. Try them one at a time.";

/// Whether an install failed in one installer call shared with other apps (Linux packages
/// installed together). Such a call can fail after it has installed some of its apps; any other
/// failure is the app's own.
pub fn failed_in_shared_call(error: &str) -> bool {
    cfg!(target_os = "linux") && error.ends_with(SHARED_CALL)
}

/// Apps download one at a time, in the order they are on screen; the others wait their turn here.
pub static DOWNLOADS: crate::downloads::Downloads = crate::downloads::Downloads::new();

#[cfg(test)]
thread_local! {
    /// Runs once on the job's thread after it gets its download turn, before any package request.
    pub(crate) static REVIEW_AFTER_DOWNLOAD_TURN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
}
#[cfg(test)]
fn review_after_download_turn() {
    REVIEW_AFTER_DOWNLOAD_TURN.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
}

/// The system's installer runs one job at a time; the others wait their turn here. The backend
/// starts each batch of installs (an "update all") with [`Queue::gather`] on it.
#[cfg(any(target_os = "linux", windows))]
pub(crate) static INSTALLER: crate::queue::Queue = crate::queue::Queue::new();

/// For [`INSTALLER`]: reports [`JobPhase::Waiting`] while a job waits, then `working` again.
#[cfg(any(target_os = "linux", windows))]
fn turn<'a>(phase: &'a mut dyn FnMut(JobPhase), working: JobPhase) -> impl FnMut(bool) + 'a {
    move |waiting| phase(if waiting { JobPhase::Waiting } else { working })
}

/// For [`INSTALLER`]: whether the user cancelled the job while it waits.
#[cfg(any(target_os = "linux", windows))]
fn cancelled(stop: &Stop) -> impl Fn() -> bool + '_ {
    || stop.check().is_err_and(|e| e == artcraft_launcher_core::protocol::CANCELLED)
}

/// Runs `work` in its turn of `queue`, after `ready` looked again whether the app or its
/// command-line tool started while the job waited; `ready`'s error stops it before `work` runs.
#[cfg(any(windows, all(test, target_os = "linux")))]
fn checked_turn(
    queue: &crate::queue::Queue,
    stop: &Stop,
    phase: &mut dyn FnMut(JobPhase),
    ready: &mut dyn FnMut() -> Result<(), String>,
    work: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    queue
        .alone(&cancelled(stop), &mut turn(phase, JobPhase::Installing), || {
            ready()?;
            work()
        })
        .unwrap_or_else(|| Err(CANCELLED.into()))
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::fs::PermissionsExt;

    use artcraft_launcher_core::distro;
    use artcraft_launcher_core::protocol::CANCELLED;

    use super::{
        CraftApp, INSTALLER, InstallSource, Installed, JobPhase, PackageKind, Path, PathBuf, Paths, Record, SHARED_CALL, SYSTEM_BIN_DIRS, Stop,
        cancelled, find_in, pkexec, process, run_as_root, swap_into_place, tree, turn,
    };

    /// apt waits this long for another package tool (a software centre, automatic updates) to
    /// let go of its lock, instead of failing at once.
    const APT_WAITS: &str = "DPkg::Lock::Timeout=60";

    /// A package tool that root commands can run, from the same directories `run_as_root` uses.
    fn system_tool(name: &str) -> Option<PathBuf> {
        find_in(&SYSTEM_BIN_DIRS, OsStr::new(name))
    }

    /// Where commands that need root go: the installer's queue, then `pkexec`.
    pub struct Root<'a> {
        pub queue: &'a crate::queue::Queue,
        pub run: &'a (dyn Fn(&[&OsStr]) -> Result<(), String> + Sync),
    }

    const SYSTEM: Root<'static> = Root { queue: &INSTALLER, run: &run_as_root };

    /// Runs `command target` as root. Jobs waiting for the same command go into one call
    /// (`apt-get install a.deb b.deb`), so the password is asked for once; a job with a `batch`
    /// also waits for the rest of that batch first, so the call covers all of them.
    fn as_root(
        root: &Root<'_>,
        command: &[&str],
        target: &OsStr,
        batch: Option<crate::queue::Gather>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
        working: JobPhase,
    ) -> Result<(), String> {
        let command = command.iter().map(OsString::from).collect();
        root.queue.batched_when(batch, command, target.to_os_string(), &cancelled(stop), &mut turn(phase, working), &|command, targets| {
            let args: Vec<&OsStr> = command.iter().chain(targets).map(OsString::as_os_str).collect();
            let outcome = shared_outcome((root.run)(&args), targets.len());
            vec![outcome; targets.len()]
        })
    }

    /// What one call's result means for each of the `count` apps it handled: a failure can't be
    /// pinned on one of them, and trying each again by itself would ask for the password each time.
    pub fn shared_outcome(result: Result<(), String>, count: usize) -> Result<(), String> {
        match result {
            Err(e) if count > 1 && e != CANCELLED => Err(format!("{e} while handling {count} {SHARED_CALL}")),
            other => other,
        }
    }

    /// The command that installs (or upgrades) a downloaded system package.
    pub fn install_command(kind: PackageKind) -> Option<&'static [&'static str]> {
        match kind {
            // apt resolves dependencies and records the package like any other.
            PackageKind::Deb => Some(&["apt-get", "-o", APT_WAITS, "install", "-y", "--allow-downgrades"]),
            PackageKind::Rpm if system_tool("dnf").is_some() => Some(&["dnf", "install", "-y"]),
            PackageKind::Rpm if system_tool("zypper").is_some() => Some(&["zypper", "--non-interactive", "install", "--allow-unsigned-rpm"]),
            PackageKind::Rpm => Some(&["rpm", "-U", "--replacepkgs"]),
            PackageKind::ArchPkg => Some(&["pacman", "-U", "--noconfirm"]),
            _ => None,
        }
    }

    /// Fedora Atomic (Silverblue, Kinoite, Bazzite…): rpm-ostree manages the root filesystem and
    /// `dnf install` of a local package is refused (Bazzite wraps `/usr/bin/dnf` to say so).
    fn immutable_ostree() -> bool {
        Path::new("/run/ostree-booted").exists()
    }

    /// What this system can install, ordered with the best default first.
    ///
    /// The default package format aligns with how the user installed the launcher itself:
    /// - Running as a Flatpak: prefers Flatpak (per-user, desktop integration). When the host
    ///   has no usable Flatpak (none installed, or `flatpak-spawn` refused) it prefers the
    ///   release tarball instead, which the launcher unpacks and runs inside the sandbox; an
    ///   AppImage cannot mount there and a distro package needs root, so both are dead ends.
    /// - Running as an AppImage: prefers AppImage.
    /// - Otherwise (system install): prefers the distro's own package format (`.deb` on the
    ///   Debian family, `.rpm` on the Fedora, Red Hat and SUSE families, `.pkg.tar.zst` on Arch,
    ///   read from `os-release` rather than from whichever tools are on `PATH`), then Flatpak if
    ///   available, then AppImage.
    pub fn available_kinds() -> Vec<PackageKind> {
        let flatpak = process::is_flatpak_available();
        let is_flatpak = process::in_sandbox();
        let is_appimage = std::env::var_os("APPIMAGE").is_some();
        let root = pkexec().is_some();
        let os = ["/etc/os-release", "/usr/lib/os-release"].iter().find_map(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let native = distro::native_package(&distro::parse_os_release(&os));
        // An ostree system can't take .deb or .rpm installs, whatever os-release says.
        let root = root && !immutable_ostree();
        let can_deb = root && native == Some(PackageKind::Deb) && system_tool("apt-get").is_some() && system_tool("dpkg").is_some();
        let can_rpm = root && native == Some(PackageKind::Rpm) && system_tool("rpm").is_some();
        let can_arch = root
            && native == Some(PackageKind::ArchPkg)
            && system_tool("pacman").is_some()
            && crate::detect::linux::has_pacman_db()
            && !super::pacman_requires_local_sig();
        order_available_kinds(is_flatpak, is_appimage, flatpak, can_deb, can_rpm, can_arch)
    }

    pub(crate) fn order_available_kinds(
        is_flatpak: bool,
        is_appimage: bool,
        flatpak_available: bool,
        can_deb: bool,
        can_rpm: bool,
        can_arch: bool,
    ) -> Vec<PackageKind> {
        let mut kinds = Vec::new();
        if is_flatpak && flatpak_available {
            kinds.push(PackageKind::Flatpak);
        } else if is_flatpak {
            kinds.push(PackageKind::TarGz);
        } else if is_appimage {
            kinds.push(PackageKind::AppImage);
        }

        if can_deb {
            kinds.push(PackageKind::Deb);
        }
        if can_rpm {
            kinds.push(PackageKind::Rpm);
        }
        if can_arch {
            kinds.push(PackageKind::ArchPkg);
        }

        if flatpak_available && !kinds.contains(&PackageKind::Flatpak) {
            kinds.push(PackageKind::Flatpak);
        }
        // The tarball runs inside the sandbox, so it is only ever offered there.
        if is_flatpak && !kinds.contains(&PackageKind::TarGz) {
            kinds.push(PackageKind::TarGz);
        }
        if !kinds.contains(&PackageKind::AppImage) {
            kinds.push(PackageKind::AppImage);
        }
        kinds
    }

    /// Installs (or upgrades) a downloaded package with the system's own tools.
    pub fn install_package(
        kind: PackageKind,
        file: &Path,
        installation: Option<&str>,
        batch: Option<crate::queue::Gather>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), String> {
        let missing = if kind == PackageKind::Deb && system_tool("apt-get").is_none() {
            Some("this system has no apt-get to install a Debian package with")
        } else if kind == PackageKind::ArchPkg && system_tool("pacman").is_none() {
            Some("this system has no pacman to install an Arch package with")
        } else {
            None
        };
        if let Some(error) = missing {
            // This member never reaches the shared prompt: its place in the batch goes back at
            // once, so the rest don't wait for it (see [`Gather::leave`]).
            if let Some(gather) = batch {
                gather.leave();
            }
            return Err(error.into());
        }
        install_package_via(&SYSTEM, kind, file, installation, batch, stop, phase)
    }

    pub fn install_package_via(
        root: &Root<'_>,
        kind: PackageKind,
        file: &Path,
        installation: Option<&str>,
        batch: Option<crate::queue::Gather>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), String> {
        let f = file.as_os_str();
        if let Some(command) = install_command(kind) {
            return as_root(root, command, f, batch, stop, phase, JobPhase::Installing);
        }
        // This kind runs without the batch's shared prompt (Flatpak asks for itself, or not at
        // all): its place in the batch is given back right away.
        if let Some(gather) = batch {
            gather.leave();
        }
        match kind {
            PackageKind::Flatpak => {
                let scope = installation.map_or_else(|| "--user".to_string(), |name| crate::packages::flatpak_scope(Some(name)));
                let install_one = || {
                    log::info!("executing flatpak install --reinstall --bundle for {}", file.display());
                    let output = process::flatpak_command()
                        .args(["install", &scope, "-y", "--noninteractive", "--reinstall", "--bundle"])
                        .arg(f)
                        .output()
                        .map_err(|e| format!("couldn't start Flatpak ({e})"))?;
                    if output.status.success() {
                        log::info!("flatpak install succeeded for {}", file.display());
                        Ok(())
                    } else {
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        let err = stderr.trim();
                        let err = if err.is_empty() { String::from_utf8_lossy(&output.stdout).trim().to_string() } else { err.to_string() };
                        if err.is_empty() {
                            Err("Flatpak couldn't install the bundle (it needs the Flathub remote for its runtime)".into())
                        } else {
                            let clean_err = err.strip_prefix("error: ").or_else(|| err.strip_prefix("Error: ")).unwrap_or(&err);
                            Err(format!("Flatpak couldn't install the bundle: {clean_err}"))
                        }
                    }
                };
                root.queue.alone(&cancelled(stop), &mut turn(phase, JobPhase::Installing), install_one).unwrap_or(Err(CANCELLED.into()))
            }
            other => Err(format!("{} isn't a system package", other.label())),
        }
    }

    pub fn remove_package(app: &CraftApp, installed: &Installed, stop: &Stop, phase: &mut dyn FnMut(JobPhase)) -> Result<(), String> {
        let mut remove = |command: &[&str], package: &str| as_root(&SYSTEM, command, OsStr::new(package), None, stop, phase, JobPhase::Removing);
        let package = installed.package.as_deref().unwrap_or(app.id);
        match installed.source {
            // The package detected (photocraft, or ai.storyteller.photocraft).
            InstallSource::Deb if system_tool("apt-get").is_some() => remove(&["apt-get", "-o", APT_WAITS, "remove", "-y"], package),
            InstallSource::Deb => remove(&["dpkg", "-r"], package),
            InstallSource::Rpm => {
                if system_tool("dnf").is_some() {
                    remove(&["dnf", "remove", "-y"], package)
                } else {
                    remove(&["rpm", "-e"], package)
                }
            }
            // The package detected (photocraft, photocraft-bin or photocraft-git).
            InstallSource::Pacman => remove(&["pacman", "-R", "--noconfirm"], package),
            InstallSource::Flatpak => {
                let id = installed.package.clone().unwrap_or_else(|| app.bundle_id());
                let user = process::flatpak_command().args(["uninstall", "--user", "-y", "--noninteractive", &id]).status();
                if user.is_ok_and(|s| s.success()) {
                    return Ok(());
                }
                if process::in_sandbox() {
                    let system = process::flatpak_command().args(["uninstall", "--system", "-y", "--noninteractive", &id]).status();
                    if system.is_ok_and(|s| s.success()) {
                        return Ok(());
                    }
                    return Err(format!("couldn't uninstall {id}"));
                }
                remove(&["flatpak", "uninstall", "--system", "-y", "--noninteractive"], &id)
            }
            other => Err(format!("{} isn't a system package", other.label())),
        }
    }

    /// Configure signature verification for a bundle-created ArtCraft OCI origin.
    pub fn configure_bundle_lookaside(app: &CraftApp, installation: Option<&str>) {
        let scope = installation.map_or_else(|| "--user".to_string(), |name| crate::packages::flatpak_scope(Some(name)));
        let id = app.bundle_id();
        let Some(origin) = process::capture_flatpak(&["info", &scope, "--show-origin", &id], std::time::Duration::from_secs(10)) else { return };
        let origin = origin.trim();
        if !origin.ends_with("-origin") {
            return;
        }
        let Some(remotes) =
            process::capture_flatpak(&["remotes", &scope, "--show-disabled", "--columns=name,url"], std::time::Duration::from_secs(10))
        else {
            return;
        };
        if !crate::packages::is_artcraft_remote(origin, &remotes) {
            return;
        }
        let lookaside = format!("--signature-lookaside={}", crate::packages::ARTCRAFT_SIGNATURE_LOOKASIDE);
        if process::capture_flatpak(&["remote-modify", &scope, &lookaside, origin], std::time::Duration::from_secs(10)).is_none() {
            log::warn!("Could not configure the Flatpak signature lookaside for {origin}");
        }
    }

    /// Updates an installed Flatpak from its remote repository (such as FlatPark).
    pub fn update_flatpak_app(
        app: &CraftApp,
        id: &str,
        installation: Option<&str>,
        origin: Option<&str>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), String> {
        phase(JobPhase::Installing);
        stop.check()?;
        let scope_arg = crate::packages::flatpak_scope(installation);
        // Let Flatpak's system helper authorize system updates through polkit.
        // watch-bus also terminates the host command if the sandbox proxy exits.
        let flatpak = |args: &[&str]| {
            let mut cmd = if process::in_sandbox() {
                let mut command = process::command("flatpak-spawn");
                command.args(["--host", "--watch-bus", "flatpak"]);
                command
            } else {
                process::command("flatpak")
            };
            cmd.args(args);
            process::cancellable_output(cmd, || stop.check())
        };
        let update = ["update", &scope_arg, "-y", "--noninteractive", id];
        let mut output = flatpak(&update)?;
        // A signed bundle's origin can't carry the ArtCraft OCI signature lookaside, so its first
        // update from the repository finds no signature: add the lookaside once and retry.
        if !output.status.success()
            && let Some(origin) = origin
            && let Some(remotes) = process::capture_flatpak(&["remotes", &scope_arg, "--columns=name,url"], std::time::Duration::from_secs(10))
            && crate::packages::needs_signature_lookaside(&String::from_utf8_lossy(&output.stderr), origin, &remotes)
        {
            let lookaside = format!("--signature-lookaside={}", crate::packages::ARTCRAFT_SIGNATURE_LOOKASIDE);
            if flatpak(&["remote-modify", &scope_arg, &lookaside, origin])?.status.success() {
                output = flatpak(&update)?;
            }
        }
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let err = stderr.trim();
        let err = if err.is_empty() { String::from_utf8_lossy(&output.stdout).trim().to_string() } else { err.to_string() };
        if err.is_empty() {
            Err(format!("Flatpak couldn't update {}", app.name))
        } else {
            let clean_err = err.strip_prefix("error: ").or_else(|| err.strip_prefix("Error: ")).unwrap_or(&err);
            Err(format!("Flatpak couldn't update {}: {clean_err}", app.name))
        }
    }

    /// The older Flatpak id `app` was found under before an update, if it's one of its own
    /// ([`CraftApp::former_bundles`]) and not the current id.
    pub(crate) fn former_flatpak<'a>(app: &CraftApp, existing: Option<&'a Installed>) -> Option<&'a str> {
        let old = existing.filter(|i| i.source == InstallSource::Flatpak)?.package.as_deref()?;
        (old != app.bundle_id() && app.former_bundles.contains(&old)).then_some(old)
    }

    /// After a Flatpak update of an app that was installed under one of its older ids, removes
    /// that old copy, which would otherwise come back once the new one is removed. Its data
    /// folder (`~/.var/app/<old id>`) stays: the new app copies its settings from there on its
    /// first launch.
    pub fn retire_former_flatpak(app: &CraftApp, existing: Option<&Installed>) {
        let Some(old) = former_flatpak(app, existing) else { return };
        for scope in ["--user", "--system"] {
            if process::flatpak_command().args(["uninstall", scope, "-y", "--noninteractive", old]).status().is_ok_and(|s| s.success()) {
                log::info!("{}: removed the old Flatpak {old}; its data stays for the new app", app.name);
                return;
            }
        }
        log::warn!("{}: couldn't remove the old Flatpak {old}; `flatpak uninstall {old}` removes it", app.name);
    }

    pub fn install_appimage(
        file: &Path,
        name: &str,
        destination: Option<&Path>,
        previous: Option<&Record>,
        replace: bool,
    ) -> Result<(PathBuf, Vec<PathBuf>), String> {
        let dir = match destination {
            Some(dir) => dir.to_path_buf(),
            None => {
                let dir = crate::detect::linux::appimage_dir().ok_or("no home folder")?;
                std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create {} ({e})", dir.display()))?;
                dir
            }
        };
        let dest = dir.join(name);
        let ours = previous.is_some_and(|r| r.kind == PackageKind::AppImage && r.path == dest);
        if std::fs::symlink_metadata(&dest).is_ok_and(|m| m.is_dir() || !(replace || ours && m.is_file())) {
            return Err(format!("{} already exists and wasn't installed by ArtCraft Launcher", dest.display()));
        }
        let staging = super::staging_dir(&dir)?;
        let partial = staging.path().join(name);
        std::fs::copy(file, &partial).map_err(|e| format!("couldn't copy the AppImage ({e})"))?;
        // The AppImage is the program the user just installed and must be executable; 0o755 is
        // not group/world-writable.
        std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?; // NOSONAR
        std::fs::rename(&partial, &dest).map_err(|e| format!("couldn't put the AppImage in place ({e})"))?;
        let mut removed = Vec::new();
        if let Some(old) = previous.filter(|r| r.kind == PackageKind::AppImage && r.path != dest)
            && std::fs::remove_file(&old.path).is_ok()
        {
            removed.push(old.path.clone());
        }
        Ok((dest, removed))
    }

    /// Unpacks a release tarball (`bin/<app>`, `share/…`) into `<data>/apps/<app>`, a folder
    /// only the launcher owns, and returns the app's binary. This is the fallback for the
    /// Flatpak launcher when the host has no usable Flatpak: the app then runs inside the
    /// sandbox instead of on the host. `bin` and `share` are swapped in one at a time, so an
    /// update leaves the app's own `home/` beside them untouched.
    pub fn install_tree(app: &CraftApp, file: &Path, paths: &Paths) -> Result<PathBuf, String> {
        let staged = paths.cache.join(format!("{}.new", app.id));
        let result = unpack_tree(app, file, &staged, paths);
        let _ = std::fs::remove_dir_all(&staged);
        result
    }

    fn unpack_tree(app: &CraftApp, file: &Path, staged: &Path, paths: &Paths) -> Result<PathBuf, String> {
        let tree = tree::unpack(app, file, staged)?;
        // Verify tree root is strictly within staged and is not a symlink (CWE-59).
        let rel_tree = tree.strip_prefix(staged).map_err(|_| "staging layout escapes staging".to_string())?;
        let mut check_root = staged.to_path_buf();
        for part in rel_tree.components() {
            check_root.push(part);
            let meta = std::fs::symlink_metadata(&check_root).map_err(|e| format!("couldn't check {} ({e})", check_root.display()))?;
            if meta.file_type().is_symlink() {
                return Err("unpacked tree root is a symlink".into());
            }
        }
        // Validate the staged binary and set its mode *before* either swap: a rejected update
        // (e.g. a symlinked app binary) must never disturb the installed tree it replaces.
        let staged_bin = tree.join("bin").join(app.id);
        make_runnable_within(&tree, &staged_bin)?;
        let root = paths.apps().join(app.id);
        std::fs::create_dir_all(&root).map_err(|e| format!("couldn't create {} ({e})", root.display()))?;
        for dir in ["bin", "share"] {
            if tree.join(dir).is_dir() {
                swap_into_place(&tree.join(dir), &root.join(dir))?;
            }
        }
        Ok(root.join("bin").join(app.id))
    }

    /// Makes `bin` executable (0755) without ever following an archive-controlled symlink out of
    /// the installation tree.
    ///
    /// `bin` comes from an untrusted tarball. If it, or one of its ancestors inside `root`, is a
    /// symlink, a plain `std::fs::set_permissions(bin, …)` would follow the link and change the
    /// mode of an existing file *outside* the tree (CWE-59). We reject any symlinked component
    /// before changing permissions, so the chmod can only ever reach a regular file that lives at
    /// the verified path inside the launcher's own apps folder.
    fn make_runnable_within(root: &Path, bin: &Path) -> Result<(), String> {
        let root_meta = std::fs::symlink_metadata(root).map_err(|e| format!("couldn't check {} ({e})", root.display()))?;
        if root_meta.file_type().is_symlink() {
            return Err("the install tree root is a symlink".into());
        }
        // No component between `root` and `bin` may be a symlink.
        let rel = bin.strip_prefix(root).map_err(|_| "the app binary isn't inside the install tree".to_string())?;
        let mut here = root.to_path_buf();
        for part in rel.components() {
            here.push(part);
            let meta = std::fs::symlink_metadata(&here).map_err(|e| format!("couldn't check {} ({e})", here.display()))?;
            if meta.file_type().is_symlink() {
                return Err("the download's app binary escapes the install tree through a symlink".into());
            }
        }
        // The final component is a verified non-symlink regular file inside the launcher's own
        // apps folder, so changing its mode cannot reach anything outside the tree.
        if !here.metadata().map_err(|e| e.to_string())?.file_type().is_file() {
            return Err("the download's app binary isn't a regular file".into());
        }
        // Verified non-symlink regular file inside the launcher's apps folder; the app binary must
        // be executable and 0o755 is not group/world-writable.
        std::fs::set_permissions(bin, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("couldn't make {} runnable ({e})", bin.display())) // NOSONAR
    }

    /// Removes a tree the launcher unpacked in [`install_tree`], keeping the app's `home/`: the
    /// settings and projects in it are the user's, not the installer's. Only the two folders the
    /// launcher put there are removed, and only inside the launcher's own apps folder.
    pub fn remove_tree(app: &CraftApp, paths: &Paths) -> Result<(), String> {
        let root = paths.apps().join(app.id);
        let mut removed = false;
        for dir in ["bin", "share"] {
            let path = root.join(dir);
            if path.starts_with(paths.apps()) && path.is_dir() {
                std::fs::remove_dir_all(&path).map_err(|e| format!("couldn't remove {} ({e})", path.display()))?;
                removed = true;
            }
        }
        if removed { Ok(()) } else { Err(format!("{} isn't installed in this folder", app.name)) }
    }

    /// Where menu entries and icons go: `$XDG_DATA_HOME`, else `~/.local/share`. Inside the
    /// launcher's own Flatpak that variable points into the sandbox, so the host's is used.
    pub fn host_data_dir() -> Option<PathBuf> {
        if Path::new("/.flatpak-info").exists() {
            if let Some(dir) = std::env::var_os("HOST_XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) {
                return Some(dir);
            }
            return dirs::home_dir().map(|h| h.join(".local").join("share"));
        }
        dirs::data_dir()
    }

    /// The app's 128 px icon, as bundled in `assets/app-icons`.
    fn icon_png(app: &CraftApp) -> Option<&'static [u8]> {
        artcraft_launcher_core::catalog::app_icon_png(app.id)
    }

    fn desktop_path(data: &Path, app: &CraftApp) -> PathBuf {
        data.join("applications").join(format!("{}.desktop", app.bundle_id()))
    }

    fn icon_path(data: &Path, app: &CraftApp) -> PathBuf {
        data.join("icons/hicolor/128x128/apps").join(format!("{}.png", app.bundle_id()))
    }

    /// Adds `appimage` to the desktop's menu. Best effort: a failure here never fails the
    /// install. Returns the files written, for the record.
    pub fn integrate(app: &CraftApp, appimage: &Path, replaced: &[PathBuf], previous: Option<&Record>) -> Vec<PathBuf> {
        match host_data_dir() {
            Some(data) => integrate_into(&data, app, appimage, replaced, previous),
            None => Vec::new(),
        }
    }

    /// [`integrate`] into the data folder `data`. Only writes over files the launcher wrote
    /// before: its own marked menu entry, an entry pointing at a copy this install replaced, and
    /// an icon listed in `previous`.
    pub(crate) fn integrate_into(data: &Path, app: &CraftApp, appimage: &Path, replaced: &[PathBuf], previous: Option<&Record>) -> Vec<PathBuf> {
        let ours_before = |p: &Path| previous.is_some_and(|r| r.files.iter().any(|f| f == p));
        let mut written = Vec::new();
        let icon = icon_path(data, app);
        let has_icon = match icon_png(app) {
            Some(png) if !icon.exists() || ours_before(&icon) => match crate::paths::write_atomic(&icon, png) {
                Ok(()) => {
                    written.push(icon.clone());
                    true
                }
                Err(e) => {
                    log::warn!("{}: couldn't install the menu icon: {e}", app.name);
                    false
                }
            },
            // Someone else's icon under the app's id (the app's own AppImage puts one there).
            _ => icon.is_file(),
        };
        let Some(text) = crate::desktop_entry::render(app, appimage, has_icon) else {
            log::warn!("{}: {} can't be written into a menu entry; skipping it", app.name, appimage.display());
            return written;
        };
        let desktop = desktop_path(data, app);
        let replace = match std::fs::read_to_string(&desktop) {
            Ok(old) => {
                crate::desktop_entry::is_ours(&old)
                    || crate::desktop_entry::exec_program(&old)
                        .is_some_and(|p| Path::new(&p) == appimage || replaced.iter().any(|r| r == Path::new(&p)))
            }
            Err(_) => !desktop.exists(),
        };
        if !replace {
            log::info!("{}: leaving the existing menu entry {} alone", app.name, desktop.display());
            return written;
        }
        match crate::paths::write_atomic(&desktop, text.as_bytes()) {
            Ok(()) => written.push(desktop),
            Err(e) => log::warn!("{}: couldn't add the menu entry: {e}", app.name),
        }
        written
    }

    /// Takes away what [`integrate`] added for the removed AppImage `appimage`.
    pub fn unintegrate(app: &CraftApp, appimage: &Path, record: Option<&Record>) {
        if let Some(data) = host_data_dir() {
            unintegrate_from(&data, app, appimage, record);
        }
    }

    /// [`unintegrate`] from the data folder `data`: the menu entry when it runs the removed copy,
    /// or when the launcher wrote it and what it runs is gone; the icon only when the
    /// launcher's record lists it.
    pub(crate) fn unintegrate_from(data: &Path, app: &CraftApp, appimage: &Path, record: Option<&Record>) {
        let desktop = desktop_path(data, app);
        if let Ok(text) = std::fs::read_to_string(&desktop) {
            let program = crate::desktop_entry::exec_program(&text).map(PathBuf::from);
            let runs_removed = program.as_deref() == Some(appimage);
            let ours_and_dangling = crate::desktop_entry::is_ours(&text) && program.is_none_or(|p| !p.exists());
            if runs_removed || ours_and_dangling {
                let _ = std::fs::remove_file(&desktop);
            }
        }
        let icon = icon_path(data, app);
        if record.is_some_and(|r| r.files.contains(&icon)) {
            let _ = std::fs::remove_file(&icon);
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) mod macos_verify;

#[cfg(target_os = "macos")]
pub mod macos {
    use std::time::Duration;

    use artcraft_launcher_core::version::Version;

    use super::{CraftApp, InstallSource, Installed, Path, PathBuf, Paths, Release, process, swap_into_place};

    const SYSTEM_APPLICATIONS: &str = "/Applications";

    /// `/Applications` when we can write there, else `~/Applications`, which is created.
    fn applications_dir(existing: Option<&Installed>, destination: Option<&Path>) -> Result<PathBuf, String> {
        if let Some(parent) =
            existing.filter(|i| i.source == InstallSource::MacApp).and_then(|i| Path::new(&i.location).parent().map(Path::to_path_buf))
        {
            return Ok(parent);
        }
        if let Some(dir) = destination {
            return Ok(dir.to_path_buf());
        }
        let dir = default_applications_dir().ok_or("no home folder")?;
        if dir != Path::new(SYSTEM_APPLICATIONS) {
            std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create {} ({e})", dir.display()))?;
        }
        Ok(dir)
    }

    /// The same choice as a fresh install makes, creating nothing: the install-folder hint.
    pub(super) fn default_applications_dir() -> Option<PathBuf> {
        super::mac_applications_dir(Path::new(SYSTEM_APPLICATIONS), dirs::home_dir().as_deref())
    }

    /// What a new copy must prove before it replaces anything. The checksum shows the download is
    /// the file the release lists; these show the app inside is the one the release promises.
    pub struct Expect<'a> {
        /// The team whose Developer ID signature the bundle must carry. `None` only in tests,
        /// which build unsigned bundles.
        pub team: Option<&'a str>,
        /// The release's version, which the bundle must report. `None` when the tag isn't one.
        pub version: Option<&'a Version>,
    }

    impl<'a> Expect<'a> {
        /// What `release` of `app` must prove: the app's own team's signature, and the version.
        pub fn release(app: &'a CraftApp, release: &'a Release) -> Self {
            Self { team: app.mac_team, version: release.version.as_ref() }
        }
    }

    /// Held while this process asks diskimages-helper for something (an attach here; the tests'
    /// `hdiutil create` too), since it turns concurrent requests away.
    pub(crate) static DISK_IMAGES: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Apple's tools, by full path: a launcher started from Finder or at login gets a minimal
    /// `PATH`, and nothing earlier on it should stand in for these.
    const HDIUTIL: &str = "/usr/bin/hdiutil";
    const DITTO: &str = "/usr/bin/ditto";
    const CODESIGN: &str = "/usr/bin/codesign";

    /// Mounts `dmg`, copies and verifies the `.app` bundle inside, and places it in Applications.
    pub fn install_dmg(
        app: &CraftApp,
        dmg: &Path,
        existing: Option<&Installed>,
        destination: Option<&Path>,
        approved_replace: Option<&Path>,
        paths: &Paths,
        expect: &Expect<'_>,
    ) -> Result<PathBuf, String> {
        // A new, empty mount point for every install. A fixed one can still hold an image from an
        // attach that was interrupted or timed out, and hdiutil won't mount another over it.
        let attempt = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
        let mount = paths.cache.join(format!("mount-{}-{}-{attempt}", app.id, std::process::id()));
        std::fs::create_dir_all(&mount).map_err(|e| format!("couldn't create a folder to open the disk image in ({e})"))?;
        let (Some(dmg_s), Some(mount_s)) = (dmg.to_str(), mount.to_str()) else {
            let _ = std::fs::remove_dir(&mount);
            return Err("unusual characters in the cache folder's path".into());
        };
        // diskimages-helper refuses an attach while it is busy with another image ("Resource
        // temporarily unavailable"): attach one image at a time (several apps may be updating at
        // once), and wait a little and try again when something outside the launcher holds it.
        // The download's SHA-256 is already checked, so hdiutil's own checksum pass (-noverify)
        // would only add minutes on a large image.
        let attached = {
            let _one_at_a_time = DISK_IMAGES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let attach = || {
                process::run(
                    HDIUTIL,
                    &["attach", "-nobrowse", "-readonly", "-noautoopen", "-noverify", "-mountpoint", mount_s, dmg_s],
                    Duration::from_secs(300),
                )
            };
            let mut attached = attach();
            for wait in [1, 2, 4, 8] {
                if attached.is_ok() {
                    break;
                }
                let _ = detach(&mount);
                std::thread::sleep(Duration::from_secs(wait));
                attached = attach();
            }
            attached
        };
        if let Err(reason) = attached {
            let _ = std::fs::remove_dir(&mount);
            return Err(format!("couldn't open the disk image: {reason}"));
        }
        let result = copy_app(app, &mount, existing, destination, approved_replace, expect);
        let _ = detach(&mount);
        let _ = std::fs::remove_dir(&mount);
        result
    }

    /// Copies the `.app` bundle from `mount` into staging, verifies it, and swaps it into Applications.
    fn copy_app(
        app: &CraftApp,
        mount: &Path,
        existing: Option<&Installed>,
        destination: Option<&Path>,
        approved_replace: Option<&Path>,
        expect: &Expect<'_>,
    ) -> Result<PathBuf, String> {
        let (src, bundle) = app
            .mac_bundle_names()
            .map(|n| {
                let bundle = format!("{n}.app");
                (mount.join(&bundle), bundle)
            })
            .find(|(src, _)| std::fs::symlink_metadata(src).is_ok_and(|m| m.is_dir()))
            .ok_or_else(|| "the disk image does not contain an app directory".to_string())?;
        crate::detect::macos::read_bundle(app, &src).ok_or("the disk image doesn't contain the app")?;
        let dir = applications_dir(existing, destination)?;
        let dest = existing.filter(|i| i.source == InstallSource::MacApp).map_or_else(|| dir.join(&bundle), |i| PathBuf::from(&i.location));
        if let Some(approved) = approved_replace
            && dest != approved
        {
            return Err(format!("{} already exists and wasn't installed by ArtCraft Launcher", dest.display()));
        }
        if approved_replace.is_none_or(|approved| approved != dest)
            && std::fs::symlink_metadata(&dest).is_ok()
            && (std::fs::symlink_metadata(&dest).is_ok_and(|m| m.file_type().is_symlink()) || crate::detect::macos::read_bundle(app, &dest).is_none())
        {
            return Err(format!("{} already exists and wasn't installed by ArtCraft Launcher", dest.display()));
        }
        let staging = super::staging_dir(&dir)?;
        let staged = staging.path().join(&bundle);
        let (Some(src_s), Some(staged_s)) = (src.to_str(), staged.to_str()) else { return Err("unusual characters in a path".into()) };
        // ditto keeps the code signature and symlinks intact. The disk image's volume adds Finder
        // metadata (com.apple.FinderInfo) to the files; leave it and the extended attributes
        // behind, or `codesign --verify --strict` rejects the bundle as carrying "detritus". A
        // bundle's signature lives in its files, not in extended attributes.
        process::run(DITTO, &["--norsrc", "--noextattr", "--noacl", src_s, staged_s], Duration::from_secs(600))
            .map_err(|reason| format!("couldn't copy the app: {reason}"))?;
        if !std::fs::symlink_metadata(&staged).is_ok_and(|m| m.is_dir()) {
            return Err("the copied app is not an app directory".into());
        }
        let found = crate::detect::macos::read_bundle(app, &staged).ok_or("the copied app is incomplete")?;
        check_and_swap(app, &staged, &dest, &found, expect, process::run_with_output)?;
        Ok(dest)
    }

    /// Unsigned fixtures are allowed only in test builds, never in production installs.
    pub(super) fn required_team(team: Option<&str>, test_build: bool) -> Result<Option<&str>, String> {
        if team.is_none() && !test_build {
            return Err("no macOS signing team was supplied, so the app wasn't installed".into());
        }
        Ok(team)
    }

    /// Every check must succeed before the old copy or its record can be changed.
    pub(super) fn check_and_swap(
        app: &CraftApp,
        bundle: &Path,
        destination: &Path,
        found: &Installed,
        expect: &Expect<'_>,
        run: impl FnMut(&str, &[&str], Duration) -> Result<process::RunOutput, String>,
    ) -> Result<(), String> {
        if let Some(team) = required_team(expect.team, cfg!(test))? {
            super::macos_verify::verify_with(app, bundle, team, run)?;
        }
        if let Some(want) = expect.version
            && !found.version.as_ref().is_some_and(|v| same_release(v, want))
        {
            return Err(format!("the app inside isn't version {want}, so it wasn't installed"));
        }
        swap_into_place(bundle, destination)
    }

    /// Whether `bundle` has a valid Developer ID signature from `team`, nested code included. The
    /// requirement pins the signer, so a valid ad-hoc or other developer's signature fails it.
    /// Unlike a Gatekeeper assessment it needs no network.
    pub fn signed_by(bundle: &Path, team: &str) -> bool {
        let Some(path) = bundle.to_str() else { return false };
        if team.is_empty() || !team.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
        let requirement = format!("=anchor apple generic and certificate leaf[subject.OU] = \"{team}\"");
        process::capture(CODESIGN, &["--verify", "--deep", "-R", &requirement, path], Duration::from_secs(120)).is_some()
    }

    /// Whether a bundle's version is the release's. A bundle that reports only the numbers
    /// (`CFBundleShortVersionString`) matches a pre-release with the same numbers.
    fn same_release(found: &Version, release: &Version) -> bool {
        (found.major, found.minor, found.patch) == (release.major, release.minor, release.patch) && (found.pre.is_empty() || found.pre == release.pre)
    }

    fn detach(mount: &Path) -> Option<String> {
        let m = mount.to_str()?;
        if !mount.join(".").exists() {
            return None;
        }
        process::capture(HDIUTIL, &["detach", m, "-quiet"], Duration::from_secs(60))
            .or_else(|| process::capture(HDIUTIL, &["detach", m, "-force", "-quiet"], Duration::from_secs(60)))
    }

    /// Moves an app to the user's Trash (so it can be put back).
    pub fn move_to_trash(path: &Path) -> Result<(), String> {
        let trash = dirs::home_dir().ok_or("no home folder")?.join(".Trash");
        let name = path.file_name().ok_or("not an app")?;
        let mut dest = trash.join(name);
        if dest.exists() {
            dest = trash.join(format!("{} {}", name.to_string_lossy(), crate::now()));
        }
        std::fs::rename(path, &dest).map_err(|e| format!("couldn't move {} to Trash ({e}). Remove it in Finder instead.", path.display()))
    }
}

/// FreeBSD: the release tarball holds a `/usr/local`-style tree (`bin/<app>`,
/// `share/applications`, icons). Older releases had the files flat in one folder; those are laid
/// out the same way first.
#[cfg(unix)]
#[allow(dead_code)]
mod tree {
    use super::{CraftApp, Path, PathBuf, single_top_folder};

    /// Unpacks `file` and returns a staging folder laid out like `/usr/local`.
    pub fn unpack(app: &CraftApp, file: &Path, staging: &Path) -> Result<PathBuf, String> {
        let _ = std::fs::remove_dir_all(staging);
        std::fs::create_dir_all(staging).map_err(|e| format!("couldn't create {} ({e})", staging.display()))?;
        let gz = std::fs::File::open(file).map_err(|e| e.to_string())?;
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(gz));
        archive.set_preserve_permissions(true);
        unpack_entries(&mut archive, staging)?;
        let top = single_top_folder(staging)?;
        if top.join("bin").join(app.id).is_file() {
            return Ok(top);
        }
        // Flat layout: put each file where /usr/local keeps it.
        // Ensure tree is a fresh directory and not an archive-created symlink or directory (CWE-59).
        let tree = staging.join("tree");
        if let Ok(m) = std::fs::symlink_metadata(&tree) {
            if m.file_type().is_symlink() || !m.is_dir() {
                let _ = std::fs::remove_file(&tree);
            } else {
                let _ = std::fs::remove_dir_all(&tree);
            }
        }
        std::fs::create_dir_all(&tree).map_err(|e| e.to_string())?;
        let id = app.bundle_id();
        for (from, to) in [
            (top.join(app.id), tree.join("bin").join(app.id)),
            (top.join(format!("{}-cli", app.id)), tree.join("bin").join(format!("{}-cli", app.id))),
            (top.join(format!("{id}.desktop")), tree.join("share/applications").join(format!("{id}.desktop"))),
            (top.join(format!("{id}.png")), tree.join("share/pixmaps").join(format!("{id}.png"))),
        ] {
            move_into_tree(&tree, &from, &to)?;
        }
        if !tree.join("bin").join(app.id).is_file() {
            return Err("the download doesn't contain the app".into());
        }
        Ok(tree)
    }

    /// Extracts the archive's entries into `staging`; directories last, so restrictive modes don't
    /// stop their children from being written.
    fn unpack_entries<R: std::io::Read>(archive: &mut tar::Archive<R>, staging: &Path) -> Result<(), String> {
        // Bound entry count and cumulative unpacked bytes to prevent decompression bombs (CWE-409).
        const MAX_ENTRIES: usize = 50_000;
        const MAX_UNPACKED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
        let mut entry_count = 0;
        let mut total_unpacked = 0u64;
        let mut directories = Vec::new();
        let entries = archive.entries().map_err(|e| format!("couldn't read archive entries ({e})"))?;
        for entry in entries {
            let mut entry = entry.map_err(|e| format!("invalid tar entry ({e})"))?;
            entry_count += 1;
            if entry_count > MAX_ENTRIES {
                return Err("archive has too many entries".into());
            }
            total_unpacked = total_unpacked.saturating_add(entry.size());
            if total_unpacked > MAX_UNPACKED_BYTES {
                return Err("archive exceeds maximum unpacked size".into());
            }
            if entry.header().entry_type().is_dir() {
                directories.push(entry);
            } else {
                entry.unpack_in(staging).map_err(|e| format!("couldn't unpack archive entry ({e})"))?;
            }
        }
        // Delay directory entries until child entries are written so restrictive modes do not break child extraction.
        directories.sort_by(|a, b| b.path_bytes().cmp(&a.path_bytes()));
        for mut dir in directories {
            dir.unpack_in(staging).map_err(|e| format!("couldn't unpack archive directory ({e})"))?;
        }
        Ok(())
    }

    /// Moves a regular file `from` to `to` inside the staging `tree`, creating its folders, unless
    /// a folder on the way is a symlink.
    fn move_into_tree(tree: &Path, from: &Path, to: &Path) -> Result<(), String> {
        if !std::fs::symlink_metadata(from).is_ok_and(|m| m.file_type().is_file()) {
            return Ok(());
        }
        if let Some(dir) = to.parent() {
            let rel = dir.strip_prefix(tree).map_err(|_| "destination escapes staging tree".to_string())?;
            let mut check = tree.to_path_buf();
            for part in rel.components() {
                check.push(part);
                if let Ok(m) = std::fs::symlink_metadata(&check)
                    && m.file_type().is_symlink()
                {
                    return Err("destination parent directory is a symlink".into());
                }
            }
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::rename(from, to).map_err(|e| e.to_string())
    }

    /// Every file under `root`, relative to it. Does not descend through symlinks (CWE-59, CWE-400).
    pub fn files(root: &Path) -> Result<Vec<PathBuf>, String> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        let mut visited = 0;
        const MAX_FILES: usize = 50_000;
        while let Some(dir) = stack.pop() {
            let entries = std::fs::read_dir(&dir).map_err(|e| format!("couldn't read directory {}: {e}", dir.display()))?;
            for entry in entries {
                let entry = entry.map_err(|e| format!("couldn't read directory entry: {e}"))?;
                visited += 1;
                if visited > MAX_FILES {
                    return Err("directory tree exceeds maximum file limit of 50,000".into());
                }
                let ft = entry.file_type().map_err(|e| format!("couldn't read file type: {e}"))?;
                let p = entry.path();
                if ft.is_dir() && !ft.is_symlink() {
                    stack.push(p);
                } else {
                    let rel = p.strip_prefix(root).map_err(|e| e.to_string())?;
                    out.push(rel.to_path_buf());
                }
            }
        }
        out.sort();
        Ok(out)
    }
}

#[cfg(target_os = "freebsd")]
mod freebsd {
    use std::ffi::OsStr;

    use super::{CraftApp, Path, PathBuf, Paths, pkexec, process, root_record, run_as_root, tree};

    /// Where system-wide tree installs go.
    const ROOT_PREFIX: &str = "/usr/local";

    /// Copies the release's tree into `/usr/local` (asking for permission through polkit), or
    /// into `~/.local` when polkit isn't installed. Returns the binary, every file installed,
    /// and whether removing them needs root.
    pub fn install_tree(app: &CraftApp, file: &Path, paths: &Paths) -> Result<(PathBuf, Vec<PathBuf>, bool), String> {
        let staging = paths.cache.join(format!("{}.new", app.id));
        let result = install_from(app, file, &staging);
        let _ = std::fs::remove_dir_all(&staging);
        result
    }

    fn install_from(app: &CraftApp, file: &Path, staging: &Path) -> Result<(PathBuf, Vec<PathBuf>, bool), String> {
        let tree = tree::unpack(app, file, staging)?;
        let rel = tree::files(&tree)?;
        let mut source = tree.clone().into_os_string();
        source.push("/.");
        if pkexec().is_some() {
            let prefix = PathBuf::from(ROOT_PREFIX);
            // Copied in with the app's files and owned by root, so an uninstall can tell which
            // files are the app's whatever happens to the user's own record of them.
            let list = root_record::stage(&tree, app.id, &rel)?;
            // The copy carries the archive's modes and the user's umask into the prefix: the same
            // root call fixes the list's and its folders' modes (see `COPY_AND_PROTECT`).
            let protect = root_record::protected_paths(&prefix, app.id);
            let mut args: Vec<&OsStr> = vec![
                OsStr::new("/bin/sh"),
                OsStr::new("-c"),
                OsStr::new(root_record::COPY_AND_PROTECT),
                OsStr::new("sh"),
                source.as_os_str(),
                prefix.as_os_str(),
            ];
            args.extend(protect.iter().map(|p| p.as_os_str()));
            run_as_root(&args)?;
            let files = rel.iter().chain(std::iter::once(&list)).map(|r| prefix.join(r)).collect();
            return Ok((prefix.join("bin").join(app.id), files, true));
        }
        let prefix = dirs::home_dir().ok_or("no home folder")?.join(".local");
        std::fs::create_dir_all(&prefix).map_err(|e| e.to_string())?;
        let status = process::command("/bin/cp").arg("-R").arg(&source).arg(&prefix).status().map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("couldn't copy the app into ~/.local".into());
        }
        // ~/.local/bin is often not on PATH for the desktop: point the menu entry at the binary.
        let bin = prefix.join("bin").join(app.id);
        let desktop = prefix.join("share/applications").join(format!("{}.desktop", app.bundle_id()));
        if let Ok(text) = std::fs::read_to_string(&desktop) {
            let exec = format!("Exec=\"{}\"", bin.display());
            let fixed: String = text
                .lines()
                .map(|l| {
                    if let Some(rest) = l.strip_prefix("Exec=").and_then(|r| r.strip_prefix(app.id)) {
                        format!("{exec}{rest}\n")
                    } else {
                        format!("{l}\n")
                    }
                })
                .collect();
            let _ = std::fs::write(&desktop, fixed);
        }
        Ok((bin, rel.iter().map(|r| prefix.join(r)).collect(), false))
    }

    /// Removes the files a tree install of `app_id` put down. A system-wide install removes the
    /// files that the root-owned list it installed names, not `files`: that comes from the user's
    /// own record, which anything running as the user can rewrite.
    pub fn remove_files(app_id: &str, files: &[PathBuf], needs_root: bool) -> Result<(), String> {
        if !needs_root && files.is_empty() {
            return Err("the launcher has no record of these files".into());
        }
        let prefix = if needs_root { PathBuf::from(ROOT_PREFIX) } else { dirs::home_dir().ok_or("no home folder")?.join(".local") };
        let targets: Vec<PathBuf> = if needs_root {
            let mut owned: Vec<PathBuf> = root_record::owned(&prefix, app_id, 0)?.into_iter().collect();
            owned.sort();
            owned
        } else {
            files.to_vec()
        };
        for f in &targets {
            // Refuse paths that climb or escape install prefix (CWE-59).
            if !f.starts_with(&prefix) || f.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                return Err(format!("refusing to remove file outside install prefix: {}", f.display()));
            }
        }
        if needs_root {
            // Refuses when a target is behind a symlink, and removes the root-owned list last.
            let args = root_record::removal_args(&prefix, app_id, &targets)?;
            let args: Vec<&OsStr> = args.iter().map(|a| a.as_os_str()).collect();
            return run_as_root(&args);
        }
        // Files behind a symlink are left alone.
        let safe_files: Vec<&PathBuf> = targets.iter().filter(|f| !root_record::has_symlink_ancestor(&prefix, f)).collect();
        if safe_files.is_empty() {
            return Ok(());
        }
        for f in safe_files {
            let _ = std::fs::remove_file(f);
        }
        Ok(())
    }
}

/// What a Windows Installer exit code means for the job that ran it.
#[cfg(any(windows, test))]
fn explain(code: Option<i32>) -> Result<(), String> {
    match code {
        Some(0 | 3010 | 1641) => Ok(()),
        Some(1602) => Err("cancelled".into()),
        Some(1618) => Err("another installation is in progress. Wait for it to finish, then try again.".into()),
        Some(c) => Err(format!("the Windows Installer stopped with error {c}")),
        None => Err("the Windows Installer was interrupted".into()),
    }
}

/// Going back to an older version of a Windows Installer app.
#[cfg(any(windows, test))]
mod msi_downgrade;

/// The root-owned list of files a system-wide FreeBSD tree install put down.
#[cfg(any(target_os = "freebsd", all(unix, test)))]
mod root_record;

/// Helpers for Windows Installer PowerShell scripts running under elevation.
#[cfg(any(windows, test))]
mod msi_batch;
/// What a Windows Installer log says stopped an install.
#[cfg(any(windows, test))]
mod msi_log;
/// One permission prompt for a batch of per-machine packages: the launcher's own exe, elevated
/// once, running Windows Installer on each checked package.
#[cfg(any(windows, test))]
pub mod msi_session;
/// Builds the Windows Installer command separately so its package argument can be checked
/// without starting an installer. Also returns the log the command names, for the messages and
/// the card once it has run: the package path is not resolved again afterwards.
#[cfg_attr(not(windows), allow(dead_code))]
fn msi_command(program: &Path, msi: &Path) -> Result<(std::process::Command, PathBuf), String> {
    let msi = msi_path(msi)?;
    let log = msi_log(&msi);
    let mut command = process::command(program);
    // A verbose log beside the package: Windows Installer's own errors (1603 above all) say
    // nothing without it.
    command.arg("/i").arg(&msi).args(["/passive", "/norestart", "/l*v"]).arg(&log);
    Ok((command, log))
}

/// Where `msi_command` asks Windows Installer to write its log: beside the package as
/// [`msi_path`] resolves it, or beside `msi` as given when it can't be resolved.
#[cfg_attr(not(windows), allow(dead_code))]
fn msi_log(msi: &Path) -> PathBuf {
    msi_path(msi).unwrap_or_else(|_| msi.to_path_buf()).with_extension("log")
}

/// Windows Installer's storage APIs can fail on paths through junctions or symlinks (#338).
/// Keep ordinary drive/UNC syntax when possible: Windows canonicalization alone introduces
/// a `\\?\` prefix that older APIs also cannot handle.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn msi_path(msi: &Path) -> Result<PathBuf, String> {
    #[cfg(windows)]
    let resolved = dunce::canonicalize(msi);
    #[cfg(not(windows))]
    let resolved = std::fs::canonicalize(msi);
    resolved.map_err(|e| format!("couldn't resolve the Windows Installer package {} ({e})", msi.display()))
}

#[cfg(windows)]
pub mod windows {
    use artcraft_launcher_core::protocol::CANCELLED;

    use super::{
        CraftApp, INSTALLER, JobPhase, MsiScope, Path, PathBuf, Stop, cancelled, checked_turn, explain, msi_batch, msi_command, msi_downgrade,
        msi_folder_argument, msi_log, msi_path, msi_scope_arguments, msi_session, process, turn,
    };

    pub(super) fn msiexec() -> PathBuf {
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join(r"System32\msiexec.exe")
    }

    /// Runs an MSI with a progress window and no restart. Windows asks for permission itself.
    /// `scope`, from the copy being replaced's registration, keeps the update in the same
    /// Windows Installer context (see [`MsiScope`]). A per-machine package with a `batch` joins
    /// it instead: the whole batch shares one permission prompt ([`run_batched`]). `exit` gets
    /// the installer's exit code and the path of its log once it has run. `ready` runs once the
    /// job's turn of the installer queue starts, or just before it joins a batch: its error (the
    /// app was started while the job waited) stops the update with nothing run. A batch member
    /// whose `running` copy or command-line tool runs as the batch's call starts reports its
    /// blocker and requires another try. Only [`install_at`](super::install_at) calls it, so it
    /// stays as private as its [`Package`].
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_msi(
        app: &CraftApp,
        package: Package<'_>,
        destination: Option<&Path>,
        scope: Option<MsiScope>,
        batch: Option<crate::queue::Gather>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
        running: &[PathBuf],
        ready: &mut dyn FnMut() -> Result<(), String>,
        blocked_by: &mut dyn FnMut(Option<&process::Running>) -> Result<(), String>,
        exit: &mut msi_downgrade::Exit,
    ) -> Result<(), String> {
        if let Some(gather) = batch {
            if scope == Some(MsiScope::PerMachine) {
                let job = Batched { app, package, destination, scope, running, blocked_by };
                return run_batched(job, gather, stop, phase, ready, exit, &msi_session::call);
            }
            // A per-user install asks Windows for nothing: its place in the batch goes back at
            // once, so the per-machine members don't wait for it.
            gather.leave();
        }
        checked_turn(&INSTALLER, stop, phase, ready, || run_direct(package.file, destination, scope, exit))
    }

    /// One app's install, as the batch session runs it.
    pub(super) struct Batched<'a> {
        pub app: &'a CraftApp,
        pub package: Package<'a>,
        pub destination: Option<&'a Path>,
        pub scope: Option<MsiScope>,
        /// The copy being replaced and its command-line tool, looked for as the batch's call starts.
        pub running: &'a [PathBuf],
        pub blocked_by: &'a mut dyn FnMut(Option<&process::Running>) -> Result<(), String>,
    }

    /// One permission prompt for a batch of per-machine packages: the members meet in one call
    /// of the installer queue, the one whose call it is starts the elevated session
    /// ([`msi_session`] through `exec`), and every member hears its own installer's exit code,
    /// which `exit` gets with the path of that member's log. A declined prompt cancels the whole
    /// batch; a session that cannot start sends the members back to installing one by one, the
    /// way a single app always installs. `ready` runs just before the member joins the batch, and
    /// again in its own turn when it installs by itself.
    pub(super) fn run_batched(
        job: Batched<'_>,
        gather: crate::queue::Gather,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
        ready: &mut dyn FnMut() -> Result<(), String>,
        exit: &mut msi_downgrade::Exit,
        exec: &crate::queue::Exec<'_>,
    ) -> Result<(), String> {
        let Batched { app, package, destination, scope, running, blocked_by } = job;
        let target = match msi_session::entry(app, &package, destination, scope, running) {
            Ok(target) => target,
            Err(e) => {
                log::warn!("{}: {e}; installing it by itself", app.name);
                gather.leave();
                return checked_turn(&INSTALLER, stop, phase, ready, || run_direct(package.file, destination, scope, exit));
            }
        };
        if let Err(error) = ready() {
            gather.leave();
            return Err(error);
        }
        let outcome =
            INSTALLER.batched_when(Some(gather), msi_session::command(), target, &cancelled(stop), &mut turn(phase, JobPhase::Installing), exec);
        let outcome = msi_session::checked_outcome(outcome, ready, blocked_by);
        if outcome.as_ref().err().is_some_and(|e| e == msi_session::NO_SESSION) {
            log::warn!("{}: the batch session could not start; installing it by itself", app.name);
            return checked_turn(&INSTALLER, stop, phase, ready, || run_direct(package.file, destination, scope, exit));
        }
        let (outcome, reported) = msi_session::heard(outcome);
        *exit = reported;
        outcome
    }

    /// Runs one MSI by itself: `msiexec` asks for permission itself, and the prompt names the package's
    /// publisher. `exit` gets its exit code and the path of its log.
    fn run_direct(msi: &Path, destination: Option<&Path>, scope: Option<MsiScope>, exit: &mut msi_downgrade::Exit) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        let (mut command, log) = msi_command(&msiexec(), msi)?;
        if let Some(dir) = destination {
            command.raw_arg(msi_folder_argument(dir)?);
        }
        for argument in msi_scope_arguments(scope) {
            command.raw_arg(argument);
        }
        let status = command.status().map_err(|e| format!("couldn't start the Windows Installer ({e})"))?;
        // The log the command named, even when a link in the package's path changed meanwhile.
        *exit = status.code().map(|code| (code, Some(log.clone())));
        explain(status.code()).map_err(|e| match status.code() {
            Some(1602) | None => e,
            _ => format!("{e}. Its log is at {}", log.display()),
        })
    }

    /// Runs the launcher's own new MSI for a self-update, with the same progress window and no
    /// restart as [`run_msi`], and waits for it.
    pub fn reinstall(msi: &Path) -> Result<(), String> {
        let status = msi_command(&msiexec(), msi)?.0.status().map_err(|e| format!("couldn't start the Windows Installer ({e})"))?;
        explain(status.code())
    }

    /// Runs `work` once no other Windows Installer job of ours is running (a second one would
    /// stop with error 1618). Cancelled while it waits, it never runs.
    fn in_turn(stop: &Stop, phase: &mut dyn FnMut(JobPhase), working: JobPhase, work: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        INSTALLER.alone(&cancelled(stop), &mut turn(phase, working), work).unwrap_or_else(|| Err(CANCELLED.into()))
    }

    /// Goes back to `chosen` (its package and version) from a newer installed copy, which the app
    /// packages won't install over: removes it, installs `chosen` in the same folder and context,
    /// and puts `previous` back from its package if that does not finish (see [`msi_downgrade`]).
    /// A downloaded package checked against its release checksum, and its version.
    pub(super) struct Package<'a> {
        pub file: &'a Path,
        pub sha256: &'a str,
        pub version: &'a str,
    }

    /// Goes back to `chosen` from a newer installed copy, which the app packages won't install
    /// over: removes it, installs `chosen` in the same folder and context, and puts `previous`
    /// back if that does not finish (see [`msi_downgrade`]). An all-users copy does all three
    /// under one permission prompt, or not at all; a per-user copy needs none, and runs them one
    /// by one in a single turn of the installer queue. `ready` runs once that turn starts, before
    /// anything is removed: its error (the app was started while the job waited for the turn)
    /// stops the downgrade with nothing changed. `exit` gets the exit code of the step that
    /// stopped it: a removal's, or the chosen package's with the path of its log.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn downgrade_msi(
        app: &CraftApp,
        chosen: Package<'_>,
        previous: Package<'_>,
        destination: Option<&Path>,
        scope: Option<MsiScope>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
        ready: &mut dyn FnMut(&[PathBuf]) -> Result<(), String>,
        exit: &mut msi_downgrade::Exit,
    ) -> Result<(), super::Failure> {
        // The registrations the downgrade works on, listed once inside the installer turn: that
        // same listing gives the copies `ready` checks and is what the removal step removes, so a
        // registration that appears while the job waits for the turn, or afterwards, is never
        // removed behind the listing's back. The copies that must be closed are the ones the
        // removal step removes: an all-users downgrade removes only the per-machine registrations.
        //
        // `planned` is the listing before the wait, which `previous` puts back. When the listing
        // in the turn differs (another installer added, removed, replaced or updated one while the
        // job waited), putting `previous` back could restore the wrong version, so the downgrade
        // stops before removing anything.
        // A listing that no longer carries `previous` at all changed before the wait, while the
        // packages downloaded.
        let planned = registrations(&crate::detect::windows::msi_installs(app), scope);
        let previous_numbers = super::version::parse(previous.version);
        let wanted = previous_numbers.as_ref().map(|v| (v.major, v.minor, v.patch));
        let carries_previous = wanted.is_none() || planned.iter().any(|(_, _, numbers)| *numbers == wanted);
        let listed = || {
            let installs = crate::detect::windows::msi_installs(app);
            if !carries_previous || registrations(&installs, scope) != planned {
                return Err(msi_downgrade::changed_while_waiting(app.name, chosen.version));
            }
            let locations: Vec<PathBuf> = installs
                .iter()
                .filter(|install| scope != Some(MsiScope::PerMachine) || install.scope == MsiScope::PerMachine)
                .filter_map(|install| install.exe.clone())
                .collect();
            Ok((installs, locations))
        };
        if scope == Some(MsiScope::PerMachine) {
            let mut elevated = None;
            let started = in_turn(stop, phase, JobPhase::Installing, || {
                let (installs, locations) = listed()?;
                ready(&locations)?;
                elevated = downgrade_elevated(app, &chosen, &previous, destination, scope, &installs)?;
                Ok(())
            });
            if let Err(error) = started {
                return Err(super::Failure { error, put_back: None, nothing_removed: false });
            }
            // Separate prompts are no fallback: refusing a later one would leave no app at all.
            return match elevated {
                Some((ended, [chosen_log, previous_log])) => {
                    *exit = msi_downgrade::failed_exit(&ended, chosen_log.clone());
                    msi_downgrade::report(ended, app.name, chosen.version, previous.version, [&chosen_log, &previous_log])
                        .map_err(|failed| reported(app, failed, previous_numbers.as_ref()))
                }
                None => Err(super::Failure { error: msi_downgrade::no_session(app.name, chosen.version), put_back: None, nothing_removed: false }),
            };
        }
        // One turn for all three steps: once the copy is removed, nothing waiting in the queue
        // (another install, or a cancel while waiting) can stop the put-back. The queue's turn
        // carries a message out, so what the installer reported is kept beside it.
        let mut failed = None;
        let started = in_turn(stop, phase, JobPhase::Installing, || {
            let (installs, locations) = listed()?;
            msi_downgrade::run_packages(
                app.name,
                (chosen.file, chosen.version),
                (previous.file, previous.version),
                &mut || ready(&locations),
                &mut || remove_listed(app, &installs),
                &|msi, exit| run_direct(msi, destination, scope, exit),
                exit,
            )
            .map_err(|stopped| {
                let message = stopped.error.clone();
                failed = Some(stopped);
                message
            })
        });
        if let Some(failed) = failed {
            return Err(reported(app, failed, previous_numbers.as_ref()));
        }
        started.map_err(|error| super::Failure { error, put_back: None, nothing_removed: false })
    }

    /// A registration's product code (in capitals), whether it is per-machine, and its version
    /// numbers.
    type Registration = (String, bool, Option<(u64, u64, u64)>);

    /// The product codes, contexts and versions of the registrations in `installs` that a
    /// downgrade in `scope` removes (an all-users one removes only the per-machine ones), in a
    /// fixed order, to compare two listings.
    fn registrations(installs: &[crate::detect::windows::MsiInstall], scope: Option<MsiScope>) -> Vec<Registration> {
        let mut listed: Vec<_> = installs
            .iter()
            .filter(|install| scope != Some(MsiScope::PerMachine) || install.scope == MsiScope::PerMachine)
            .map(|install| {
                let numbers = install.version.as_ref().map(|v| (v.major, v.minor, v.patch));
                (install.product_code.to_ascii_uppercase(), install.scope == MsiScope::PerMachine, numbers)
            })
            .collect();
        listed.sort();
        listed
    }

    /// What a failed downgrade reports: its message, and — only when the installer says it removed
    /// every registration the removal step covers and then put the previous package back — the
    /// registration that package is in now, by product code
    /// ([`msi_downgrade::put_back_registration`]). That is the single registration carrying
    /// `previous`'s numbers, even when Windows Installer reused a code the machine already had (the
    /// same package installs under the same code); several such registrations or none record
    /// nothing, and so does a put-back after a removal that stopped partway.
    fn reported(app: &CraftApp, failed: msi_downgrade::Failed, previous: Option<&super::version::Version>) -> super::Failure {
        let mut put_back = None;
        if failed.put_back == msi_downgrade::PutBack::AfterRemoval {
            let after: Vec<_> = crate::detect::windows::msi_installs(app).into_iter().map(|m| (m.product_code, m.version)).collect();
            put_back = msi_downgrade::put_back_registration(failed.put_back, &after, previous).map(|product_code| super::PutBack { product_code });
        }
        let nothing_removed = failed.put_back == msi_downgrade::PutBack::NothingRemoved;
        super::Failure { error: failed.error, put_back, nothing_removed }
    }

    /// The one-prompt route: both packages held unchanged and checked again, then one elevated
    /// session removes, installs and if needed puts back. `installs` is the downgrade's one listing,
    /// which is what the session removes. Returns how it ended with the logs its script names for
    /// the chosen and the previous package; `None` when that session can't start.
    fn downgrade_elevated(
        app: &CraftApp,
        chosen: &Package<'_>,
        previous: &Package<'_>,
        destination: Option<&Path>,
        scope: Option<MsiScope>,
        installs: &[crate::detect::windows::MsiInstall],
    ) -> Result<Option<(msi_downgrade::Ended, [PathBuf; 2])>, String> {
        // Each package is resolved once: the file held, its script line and the log the messages
        // name all come from the same path.
        let (chosen_msi, previous_msi) = (msi_path(chosen.file)?, msi_path(previous.file)?);
        let _held = (msi_batch::hold(&chosen_msi, chosen.sha256)?, msi_batch::hold(&previous_msi, previous.sha256)?);
        if installs.is_empty() {
            return Err(format!("{} isn't registered with the Windows Installer", app.name));
        }
        let removals = msi_downgrade::elevated_removals(app.name, installs.iter().map(|m| (m.product_code.as_str(), m.scope)))?;
        let logs = [msi_log(&chosen_msi), msi_log(&previous_msi)];
        let script = msi_downgrade::script(
            msi_batch::text(&msiexec())?,
            &removals,
            &msi_batch::line(&chosen_msi, destination, scope)?,
            &msi_batch::line(&previous_msi, destination, scope)?,
        );
        let root =
            std::env::var_os("SystemRoot").map(PathBuf::from).filter(|root| root.is_absolute()).ok_or("SystemRoot is not set to an absolute path")?;
        let powershell = root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let mut command = process::command(&powershell);
        command
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(msi_batch::outer_script(msi_batch::text(&powershell)?, &msi_batch::encoded(&script)));
        log::info!("{}: going back to {} under one permission prompt", app.name, chosen.version);
        let ended = match command.status() {
            Ok(status) => msi_downgrade::ended(status.code()),
            Err(e) => {
                log::warn!("couldn't start PowerShell ({e})");
                msi_downgrade::Ended::LaunchFailed
            }
        };
        Ok((ended != msi_downgrade::Ended::LaunchFailed).then_some((ended, logs)))
    }

    pub fn uninstall_msi(
        app: &CraftApp,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
        ready: &mut dyn FnMut(&[PathBuf]) -> Result<(), String>,
    ) -> Result<(), String> {
        in_turn(stop, phase, JobPhase::Removing, || {
            let installs = crate::detect::windows::msi_installs(app);
            let locations: Vec<PathBuf> = installs.iter().filter_map(|install| install.exe.clone()).collect();
            ready(&locations)?;
            remove_listed(app, &installs).map_err(|removal| removal.error)
        })
    }

    /// Removes exactly the registrations in `installs`, in turn, within the caller's queue turn. A
    /// downgrade passes the one listing it works from, so what the step removes is exactly what was
    /// listed — never a registration that appeared afterwards. A failure says whether an earlier
    /// registration was already removed, so a downgrade knows the app is partly gone.
    fn remove_listed(app: &CraftApp, installs: &[crate::detect::windows::MsiInstall]) -> Result<(), msi_downgrade::Removal> {
        if installs.is_empty() {
            return Err(msi_downgrade::Removal {
                error: format!("{} isn't registered with the Windows Installer", app.name),
                partly: false,
                code: None,
            });
        }
        for (removed, m) in installs.iter().enumerate() {
            let status = process::command(msiexec())
                .args(["/x", &m.product_code, "/passive", "/norestart"])
                .status()
                .map_err(|e| (format!("couldn't start the Windows Installer ({e})"), None))
                .and_then(|status| explain(status.code()).map_err(|error| (error, status.code())));
            if let Err((error, code)) = status {
                return Err(msi_downgrade::Removal { error, partly: removed > 0, code });
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn install_linux_nightly_package_with(
    profile: crate::nightly_profile::Adapter,
    kind: PackageKind,
    version: &str,
    previous: Option<&Record>,
    paths: &Paths,
    install: &mut dyn FnMut() -> Result<(), String>,
    commit: &mut dyn FnMut(&Record) -> Result<(), String>,
    probe: &mut dyn FnMut(&Record) -> crate::nightly::HostPackagePresence,
) -> Result<Record, String> {
    let record = nightly_package_record(profile, kind, version).ok_or("The nightly package format is unsupported.")?;
    match (previous, probe(previous.unwrap_or(&record))) {
        (None, crate::nightly::HostPackagePresence::Absent) | (Some(_), crate::nightly::HostPackagePresence::Present) => {}
        (None, crate::nightly::HostPackagePresence::Present) => {
            return Err("A Nightly package already exists without a launcher record; it was left unchanged.".into());
        }
        (Some(_), crate::nightly::HostPackagePresence::Absent) => return Err("The recorded Nightly package is no longer installed.".into()),
        (_, crate::nightly::HostPackagePresence::ProbeFailed(error)) => return Err(error),
    }
    crate::nightly::save_pending_package_op(
        paths,
        profile,
        &crate::nightly::PendingPackageOp::Install { previous: previous.cloned(), next: record.clone() },
    )?;
    if let Err(error) = install() {
        if previous.is_none() && probe(&record) == crate::nightly::HostPackagePresence::Absent {
            crate::nightly::clear_pending_package_op(paths, profile);
        }
        return Err(error);
    }
    commit(&record)?;
    crate::nightly::clear_pending_package_op(paths, profile);
    Ok(record)
}

#[cfg(target_os = "linux")]
fn nightly_package_record(profile: crate::nightly_profile::Adapter, kind: PackageKind, version: &str) -> Option<Record> {
    match kind {
        PackageKind::Flatpak => Some(Record {
            version: version.to_string(),
            kind: PackageKind::Flatpak,
            path: PathBuf::from(profile.flatpak_id()),
            installed_at: crate::now(),
            files: Vec::new(),
            needs_root: false,
        }),
        PackageKind::Deb | PackageKind::Rpm | PackageKind::ArchPkg => Some(Record {
            version: version.to_string(),
            kind,
            path: profile.linux_system_binary(),
            installed_at: crate::now(),
            files: Vec::new(),
            needs_root: true,
        }),
        _ => None,
    }
}

#[cfg(unix)]
fn complete_nightly_install(
    downloaded: &Path,
    authenticated: Option<&Path>,
    install: impl FnOnce(&Path) -> Result<Record, String>,
) -> Result<Option<Record>, String> {
    let file = authenticated.unwrap_or(downloaded);
    let record = install(file)?;
    let _ = std::fs::remove_file(downloaded);
    Ok(Some(record))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    static SHARED_SESSION_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn photocraft_copy() -> (PathBuf, PathBuf) {
        (PathBuf::from(r"C:\Apps\PhotoCraft\photocraft.exe"), PathBuf::from(r"C:\Apps\PhotoCraft\photocraft-cli.exe"))
    }

    /// A running app or command-line tool stops an update and is named; a program known only by
    /// its file name is not stated as this copy.
    #[test]
    fn a_running_app_or_command_line_tool_stops_an_update_and_says_which() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let (exe, cli) = photocraft_copy();
        if cfg!(windows) {
            assert!(running_targets(app, &exe).contains(&cli), "the command-line tool beside the app is checked");
        }
        let (error, failure) = open_failure(app, &exe, &process::Running::Confirmed(exe.clone()), None).unwrap();
        assert_eq!(error, "PhotoCraft is running. Quit it, then try again.");
        assert_eq!(failure, InstallFailure { blocker: Blocker::AppOpen, details: exe.display().to_string() });
        let (error, failure) = open_failure(app, &exe, &process::Running::Confirmed(cli.clone()), None).unwrap();
        assert_eq!(error, "PhotoCraft's command-line tool is running. Quit it, then try again.");
        assert_eq!(failure, InstallFailure { blocker: Blocker::AppOpen, details: cli.display().to_string() });
        let (error, failure) = open_failure(app, &exe, &process::Running::Possible("photocraft.exe".into()), None).unwrap();
        assert_eq!(error, "A program named photocraft.exe is running. If it is PhotoCraft, quit it, then try again.");
        assert_eq!(failure, InstallFailure { blocker: Blocker::MaybeAppOpen, details: "photocraft.exe".into() });
        assert_eq!(open_failure(app, &exe, &process::Running::No, None), None);
    }

    /// A member of a shared install session reports its own installer's exit code and log, and
    /// the card is built from them as for an app installed by itself.
    #[cfg(windows)]
    #[test]
    fn a_shared_session_member_keeps_its_own_exit_code_and_log() {
        let _guard = SHARED_SESSION_TEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let app = CraftApp::by_id("photocraft").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let msi = dir.path().join("photocraft-0.6.0-windows-x64.msi");
        std::fs::write(&msi, b"package").unwrap();
        let log = msi_log(&msi);
        let job = windows::Batched {
            app,
            package: windows::Package { file: &msi, sha256: "abc123", version: "0.6.0" },
            destination: None,
            scope: Some(MsiScope::PerMachine),
            running: &[],
            blocked_by: &mut |_| panic!("the member was not skipped"),
        };
        let mut exit = None;
        let outcome = windows::run_batched(job, INSTALLER.gather(1), &Stop::default(), &mut |_| {}, &mut || Ok(()), &mut exit, &|_, targets| {
            vec![msi_session::reported(&log, 1603); targets.len()]
        });
        assert_eq!(outcome, Err(format!("the Windows Installer stopped with error 1603. Its log is at {}", log.display())));
        assert_eq!(exit, Some((1603, Some(log.clone()))));
        let (message, failure) = msi_failure(app, None, 1603, Some(&log), None, || panic!("no installed copy to look for")).unwrap();
        assert_eq!(message, None);
        assert_eq!(failure, InstallFailure { blocker: Blocker::InstallerFailed, details: format!("MSI 1603 · {}", log.display()) });
    }

    /// A member skipped for a running copy reports its blocker or asks for another try.
    #[cfg(windows)]
    #[test]
    fn a_skipped_shared_session_member_requires_another_try() {
        let _guard = SHARED_SESSION_TEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let app = CraftApp::by_id("photocraft").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let msi = dir.path().join("photocraft-0.6.0-windows-x64.msi");
        // The package must resolve, or the member installs by itself before the batch is asked.
        std::fs::write(&msi, b"package").unwrap();
        let (exe, _) = photocraft_copy();
        for (running, expected) in [
            (process::Running::Confirmed(exe.clone()), "PhotoCraft is running. Quit it, then try again."),
            (
                process::Running::Confirmed(exe.with_file_name("photocraft-cli.exe")),
                "PhotoCraft's command-line tool is running. Quit it, then try again.",
            ),
            (
                process::Running::Possible("photocraft-cli.exe".into()),
                "A program named photocraft-cli.exe is running. If it is PhotoCraft, quit it, then try again.",
            ),
        ] {
            for still_running in [false, true] {
                let mut blocked = None;
                let blocked_cell = std::cell::RefCell::new(&mut blocked);
                let job = windows::Batched {
                    app,
                    package: windows::Package { file: &msi, sha256: "abc123", version: "0.6.0" },
                    destination: None,
                    scope: Some(MsiScope::PerMachine),
                    running: &[],
                    blocked_by: &mut |observed| blocked_by_running(app, Some(&exe), observed, &mut blocked_cell.borrow_mut()),
                };
                let mut checks = 0;
                let mut ready = || {
                    checks += 1;
                    let current = if checks > 1 && still_running { running.clone() } else { process::Running::No };
                    closed_before_removal(app, Some(&exe), &|_| current.clone(), &mut blocked_cell.borrow_mut())
                };
                let mut exit = None;
                let outcome = windows::run_batched(job, INSTALLER.gather(1), &Stop::default(), &mut |_| {}, &mut ready, &mut exit, &|_, targets| {
                    vec![msi_session::running_outcome(&running); targets.len()]
                });
                assert_eq!(checks, 2);
                assert_eq!(outcome, Err(expected.to_string()));
                let expected_failure = open_failure(app, &exe, &running, None).unwrap().1;
                assert_eq!(**blocked_cell.borrow(), Some(expected_failure));
                assert_eq!(exit, None);
            }
        }
    }

    #[test]
    fn a_skipped_member_without_an_observation_reports_a_possible_match() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let exe = Path::new("installed").join("renamed-photocraft.exe");
        for location in [Some(exe.as_path()), None] {
            let mut blocked = None;
            let outcome = msi_session::checked_outcome(Err(msi_session::APP_RUNNING.into()), &mut || Ok(()), &mut |observed| {
                assert!(observed.is_none());
                blocked_by_running(app, location, observed, &mut blocked)
            });
            let name = if location.is_some() { "renamed-photocraft.exe" } else { app.name };
            assert_eq!(outcome, Err(format!("A program named {name} is running. If it is PhotoCraft, quit it, then try again.")));
            assert_eq!(blocked, Some(InstallFailure { blocker: Blocker::MaybeAppOpen, details: name.into() }));
        }
    }

    #[test]
    fn a_skipped_cli_keeps_its_blocker_after_it_exits() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let exe = Path::new(r"C:\Apps\PhotoCraft\photocraft.exe");
        let cli = PathBuf::from(r"C:\Apps\PhotoCraft\photocraft-cli.exe");
        let mut blocked = None;
        let outcome =
            msi_session::checked_outcome(msi_session::running_outcome(&process::Running::Confirmed(cli.clone())), &mut || Ok(()), &mut |observed| {
                blocked_by_running(app, Some(exe), observed, &mut blocked)
            });
        assert_eq!(outcome, Err("PhotoCraft's command-line tool is running. Quit it, then try again.".into()));
        assert_eq!(blocked, Some(InstallFailure { blocker: Blocker::AppOpen, details: cli.display().to_string() }));
    }

    /// An update that waited for another installer looks again once its turn starts: a copy or
    /// command-line tool started while it waited stops it before the installer runs.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn an_update_looks_for_a_running_copy_again_when_its_turn_starts() {
        let queue = crate::queue::Queue::new();
        let started = std::sync::atomic::AtomicBool::new(false);
        let (busy, is_busy) = std::sync::mpsc::channel();
        let (free, freed) = std::sync::mpsc::channel::<()>();
        let ran = std::sync::atomic::AtomicBool::new(false);
        let result = std::thread::scope(|scope| {
            let queue = &queue;
            scope.spawn(move || {
                queue.alone(&|| false, &mut |_| {}, || {
                    busy.send(()).unwrap();
                    freed.recv().unwrap();
                });
            });
            is_busy.recv().unwrap();
            let mut phase = |phase| {
                // The app starts while the update waits; then the other installer finishes.
                if phase == JobPhase::Waiting {
                    started.store(true, std::sync::atomic::Ordering::SeqCst);
                    free.send(()).unwrap();
                }
            };
            let mut ready = || if started.load(std::sync::atomic::Ordering::SeqCst) { Err("PhotoCraft is running.".to_string()) } else { Ok(()) };
            checked_turn(queue, &Stop::default(), &mut phase, &mut ready, || {
                ran.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })
        });
        assert_eq!(result, Err("PhotoCraft is running.".to_string()));
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst), "the installer never ran");
    }

    /// A downgrade looks again once its installer turn starts: a copy or command-line tool started
    /// while it waited stops it with the card's cause, and without a running program it goes on.
    #[test]
    fn a_downgrade_looks_for_a_running_copy_again_before_removal() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let (exe, cli) = photocraft_copy();
        let mut blocked = None;
        let started = |targets: &[PathBuf]| {
            assert_eq!(targets, running_targets(app, &exe), "the copy and its command-line tool are looked for");
            process::Running::Confirmed(cli.clone())
        };
        let error = closed_before_removal(app, Some(&exe), &started, &mut blocked).unwrap_err();
        assert_eq!(error, "PhotoCraft's command-line tool is running. Quit it, then try again.");
        assert_eq!(blocked, Some(InstallFailure { blocker: Blocker::AppOpen, details: cli.display().to_string() }));
        let mut blocked = None;
        assert_eq!(closed_before_removal(app, Some(&exe), &|_| process::Running::No, &mut blocked), Ok(()));
        assert_eq!(blocked, None);
        assert_eq!(closed_before_removal(app, None, &|_| panic!("no copy to look for"), &mut blocked), Ok(()));
        assert_eq!(blocked, None);
    }

    /// Windows Installer 1618 is another installation. A 1603 whose log names no cause stays an
    /// installer failure, with its own error, when the app or its command-line tool is found
    /// running afterwards: the program found goes in the details.
    #[test]
    fn a_windows_installer_error_names_its_cause_only_with_evidence() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let (exe, cli) = photocraft_copy();
        let log = Path::new(r"C:\Cache\photocraft-0.6.0-windows-x64.log");
        let busy = msi_failure(app, Some(&exe), 1618, Some(log), None, || panic!("1618 needs no process check")).unwrap();
        assert_eq!(busy, (None, InstallFailure { blocker: Blocker::InstallerBusy, details: format!("MSI 1618 · {}", log.display()) }));
        let failed = msi_failure(app, Some(&exe), 1603, Some(log), None, || process::Running::No).unwrap();
        assert_eq!(failed, (None, InstallFailure { blocker: Blocker::InstallerFailed, details: format!("MSI 1603 · {}", log.display()) }));
        let (error, open) = msi_failure(app, Some(&exe), 1603, Some(log), None, || process::Running::Confirmed(cli.clone())).unwrap();
        assert_eq!(error, None, "the installer's own error stays the message");
        assert_eq!(open, InstallFailure { blocker: Blocker::InstallerFailed, details: format!("MSI 1603 · {} · {}", cli.display(), log.display()) });
        let (error, maybe) = msi_failure(app, Some(&exe), 1603, Some(log), None, || process::Running::Possible("photocraft.exe".into())).unwrap();
        assert_eq!(error, None);
        assert_eq!(maybe, InstallFailure { blocker: Blocker::InstallerFailed, details: format!("MSI 1603 · photocraft.exe · {}", log.display()) });
        // A fresh install has no copy that could be open.
        let fresh = msi_failure(app, None, 1603, Some(log), None, || panic!("no copy to check")).unwrap();
        assert_eq!(fresh.1.blocker, Blocker::InstallerFailed);
        assert_eq!(
            msi_failure(app, Some(&exe), 1925, Some(log), None, || process::Running::No).unwrap().1.details,
            format!("MSI 1925 · {}", log.display())
        );
        for success_or_dismissed in [0, 3010, 1641, 1602] {
            assert_eq!(msi_failure(app, Some(&exe), success_or_dismissed, Some(log), None, || panic!("no failure")), None, "{success_or_dismissed}");
        }
    }

    /// A 1603 whose log shows a failed launch condition or a missing cached package names that
    /// cause, without looking for a running app; a log that shows neither leaves 1603 as before.
    #[test]
    fn a_windows_installer_log_names_what_stopped_a_1603() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let (exe, _) = photocraft_copy();
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("photocraft-0.6.0-windows-x64.log");
        let condition = "This app is already installed in the other context.";
        std::fs::write(
            &log,
            format!("Action start 10:00:01: LaunchConditions.\r\n{condition}\r\nAction ended 10:00:01: LaunchConditions. Return value 3.\r\n"),
        )
        .unwrap();
        let (error, failure) = msi_failure(app, Some(&exe), 1603, Some(&log), None, || panic!("the log names the cause")).unwrap();
        assert_eq!(error, Some(format!("PhotoCraft's installer stopped at one of its own checks: {condition}")));
        assert_eq!(failure, InstallFailure { blocker: Blocker::InstallerCondition, details: format!("MSI 1603 · {condition} · {}", log.display()) });
        // A downgrade's own error says what is installed now, so it stays the message. Its removal
        // step already ran, so the card doesn't say the installer changed nothing.
        let downgrade = "PhotoCraft 0.5.0 couldn't be installed (a fatal error occurred). PhotoCraft 0.6.0 was put back.";
        let (error, failure) = msi_failure(app, Some(&exe), 1603, Some(&log), Some(downgrade), || panic!("the log names the cause")).unwrap();
        assert_eq!(error, None);
        assert_eq!(failure.blocker, Blocker::InstallerFailed);
        assert!(failure.details.contains(condition) && failure.details.ends_with(downgrade), "{}", failure.details);
        // Only a 1603 is read for a cause.
        assert_eq!(msi_failure(app, Some(&exe), 1625, Some(&log), None, || panic!("no process check")).unwrap().1.blocker, Blocker::InstallerFailed);

        std::fs::write(&log, "MSI (s) (10:20) [10:00:02:000]: Warning: Local cached package 'C:\\Windows\\Installer\\1a2b3c.msi' is missing.\r\n")
            .unwrap();
        let (error, failure) = msi_failure(app, Some(&exe), 1603, Some(&log), None, || process::Running::No).unwrap();
        assert_eq!(error, None);
        assert_eq!(failure.blocker, Blocker::InstallerFailed, "a warning does not establish the failure cause");
        std::fs::write(&log, "Error 1714. The older version of PhotoCraft cannot be removed. System Error 1612.\r\n").unwrap();
        let (error, failure) = msi_failure(app, Some(&exe), 1603, Some(&log), None, || panic!("the log names the cause")).unwrap();
        assert!(error.as_deref().is_some_and(|e| e.contains("PhotoCraft version installed now") && e.contains("msiexec /fv")), "{error:?}");
        assert_eq!(failure, InstallFailure { blocker: Blocker::CachedPackageMissing, details: format!("MSI 1603 · {}", log.display()) });

        std::fs::write(&log, "Action ended 10:00:03: InstallFinalize. Return value 3.\r\n").unwrap();
        let (_, failure) = msi_failure(app, Some(&exe), 1603, Some(&log), None, || process::Running::Confirmed(exe.clone())).unwrap();
        assert_eq!(failure.blocker, Blocker::InstallerFailed, "a program found running afterwards is not the cause");
        assert_eq!(failure.details, format!("MSI 1603 · {} · {}", exe.display(), log.display()));
        let (_, failure) = msi_failure(app, Some(&exe), 1603, Some(&log), None, || process::Running::No).unwrap();
        assert_eq!(failure.blocker, Blocker::InstallerFailed);
    }

    #[test]
    fn a_canceled_downgrade_keeps_its_failure_on_the_card() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let error = "The previous version was removed and could not be restored.";
        let (message, failure) = msi_failure(app, None, 1602, None, Some(error), || process::Running::No).unwrap();
        assert_eq!(message, None);
        assert_eq!(failure.blocker, Blocker::InstallerFailed);
        assert!(failure.details.contains(error));
        assert!(msi_failure(app, None, 1602, None, None, || process::Running::No).is_none());
    }

    #[test]
    fn removal_checks_a_running_copy_in_the_second_registration() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let locations = [PathBuf::from("first/photocraft.exe"), PathBuf::from("second/photocraft.exe")];
        let find = |targets: &[PathBuf]| {
            if targets.contains(&locations[1]) { process::Running::Confirmed(locations[1].clone()) } else { process::Running::No }
        };
        let mut blocked = None;
        assert!(closed_before_removals(app, &locations, &find, &mut blocked).is_err());
        assert_eq!(blocked.unwrap().blocker, Blocker::AppOpen);
        assert!(closed_before_removals(app, &[], &find, &mut None).is_ok());
    }

    #[test]
    fn a_retained_installation_folder_stays_in_the_failure_details() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let error = "os error 32; the installation folder was retained (disk full)";
        let (message, failure) = file_failure(app, None, 32, Path::new("file.dll"), error, &process::Running::No);
        assert_eq!(message, None);
        assert!(failure.details.ends_with(error));
    }

    #[test]
    fn a_running_process_does_not_establish_the_cause_of_a_file_refusal() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let executable = Path::new("PhotoCraft/photocraft.exe");
        let file = Path::new("PhotoCraft/library.dll");
        let (message, failure) = file_failure(app, Some(executable), 5, file, "os error 5", &process::Running::Confirmed(executable.into()));
        assert_eq!(failure.blocker, Blocker::AccessDenied);
        assert_eq!(message.as_deref(), Some("Windows denied access to PhotoCraft/library.dll."));
        assert!(failure.details.contains("photocraft.exe"));
    }

    /// A downgrade's removal step writes no log: another installation stopping it is still
    /// another installation, and the downgrade's own error (nothing was changed) stays the message.
    #[test]
    fn a_downgrade_removal_stopped_by_another_installation_can_be_retried() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let (exe, _) = photocraft_copy();
        let error = "PhotoCraft 0.6.0 couldn't be removed (another installation is in progress. Wait for it to finish, then try again.), so nothing was changed.";
        let busy = msi_failure(app, Some(&exe), 1618, None, Some(error), || panic!("1618 needs no process check")).unwrap();
        assert_eq!(busy, (None, InstallFailure { blocker: Blocker::InstallerBusy, details: format!("MSI 1618 · {error}") }));
        let (message, open) = msi_failure(app, Some(&exe), 1603, None, Some(error), || process::Running::Confirmed(exe.clone())).unwrap();
        assert_eq!(message, None, "the downgrade's error stays the message");
        assert_eq!(open, InstallFailure { blocker: Blocker::InstallerFailed, details: format!("MSI 1603 · {} · {error}", exe.display()) });
    }

    /// Once the downgrade has removed the installed version, another installation stopping the
    /// chosen package is no wait-and-retry: the app is no longer as it was, so it is an installer
    /// failure, with 1618 and the downgrade's own error in the details.
    #[test]
    fn another_installation_after_the_downgrade_removed_the_app_is_a_failure() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let (exe, _) = photocraft_copy();
        let error = "PhotoCraft 0.4.0 couldn't be installed and 0.6.0 couldn't be put back.";
        let failed = msi_failure_after(app, Some(&exe), 1618, None, Some(error), true, || panic!("1618 needs no process check")).unwrap();
        assert_eq!(failed, (None, InstallFailure { blocker: Blocker::InstallerFailed, details: format!("MSI 1618 · {error}") }));
        let busy = msi_failure_after(app, Some(&exe), 1618, None, None, true, || panic!("1618 needs no process check")).unwrap();
        assert_eq!(busy.1.blocker, Blocker::InstallerBusy, "an ordinary install stopped by another installation can be retried");
    }

    /// A downgrade whose chosen package stopped with 1603 while the app is running keeps its own
    /// error, which says whether the previous version was put back, and still names the program.
    #[test]
    fn a_failed_downgrade_with_the_app_open_keeps_its_own_error() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let (exe, _) = photocraft_copy();
        let log = Path::new(r"C:\Cache\photocraft-0.5.0-windows-x64.log");
        for error in [
            "PhotoCraft 0.5.0 couldn't be installed (a fatal error occurred), and putting 0.6.0 back failed too (a fatal error occurred). Install PhotoCraft again from the launcher.",
            "PhotoCraft 0.5.0 couldn't be installed (a fatal error occurred). PhotoCraft 0.6.0 was put back.",
        ] {
            let (message, open) = msi_failure(app, Some(&exe), 1603, Some(log), Some(error), || process::Running::Confirmed(exe.clone())).unwrap();
            assert_eq!(message, None, "the downgrade's error stays the message");
            assert_eq!(
                open,
                InstallFailure {
                    blocker: Blocker::InstallerFailed, details: format!("MSI 1603 · {} · {} · {error}", exe.display(), log.display())
                }
            );
        }
        // Without a running copy it is an installer failure, and the error stays the message and
        // ends the details too.
        let error = "PhotoCraft 0.6.0 was put back.";
        let failed = msi_failure(app, Some(&exe), 1603, Some(log), Some(error), || process::Running::No).unwrap();
        assert_eq!(failed, (None, InstallFailure { blocker: Blocker::InstallerFailed, details: format!("MSI 1603 · {} · {error}", log.display()) }));
    }

    /// A downgrade whose chosen package stopped with a code the card has no cause for keeps its
    /// own error, which says what is installed now, as the message and at the end of the details.
    #[test]
    fn a_downgrade_stopped_with_another_code_ends_the_details_with_its_own_error() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let (exe, _) = photocraft_copy();
        let log = Path::new(r"C:\Cache\photocraft-0.5.0-windows-x64.log");
        let error = "PhotoCraft 0.5.0 couldn't be installed (error 1925). PhotoCraft 0.6.0 was put back.";
        let failed = msi_failure(app, Some(&exe), 1925, Some(log), Some(error), || process::Running::No).unwrap();
        assert_eq!(failed, (None, InstallFailure { blocker: Blocker::InstallerFailed, details: format!("MSI 1925 · {} · {error}", log.display()) }));
    }

    /// A portable replacement refused with Windows error 32 or 5 keeps the code and file, and calls
    /// the app open only when it is found running.
    #[test]
    fn a_refused_portable_file_names_its_cause_only_with_evidence() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let (exe, cli) = photocraft_copy();
        let file = Path::new(r"C:\Apps\PhotoCraft\lib.dll");
        let (error, failure) = file_failure(app, Some(&exe), 32, file, "os error 32", &process::Running::No);
        assert_eq!(error.as_deref(), Some(r"Another program is using C:\Apps\PhotoCraft\lib.dll. Close it, then try again."));
        assert_eq!(failure, InstallFailure { blocker: Blocker::FileInUse, details: r"Windows error 32 · C:\Apps\PhotoCraft\lib.dll".into() });
        let (error, failure) = file_failure(app, Some(&exe), 5, &exe, "os error 5", &process::Running::No);
        assert_eq!(error.as_deref(), Some(r"Windows denied access to C:\Apps\PhotoCraft\photocraft.exe."));
        assert_eq!(
            failure,
            InstallFailure { blocker: Blocker::AccessDenied, details: r"Windows error 5 · C:\Apps\PhotoCraft\photocraft.exe".into() }
        );
        let (error, failure) = file_failure(app, Some(&exe), 5, &exe, "os error 5", &process::Running::Confirmed(cli.clone()));
        assert_eq!(error.as_deref(), Some(r"Windows denied access to C:\Apps\PhotoCraft\photocraft.exe."));
        assert_eq!(failure.blocker, Blocker::AccessDenied);
        assert_eq!(failure.details, format!(r"Windows error 5 · C:\Apps\PhotoCraft\photocraft.exe · {}", cli.display()));
        // When the previous files couldn't be put back, the error that says where they are stays.
        let unrestored = r"os error 32; could not restore the previous version (disk full). Recovery files: C:\Cache\staging\photocraft";
        let (error, failure) = file_failure(app, Some(&exe), 32, file, unrestored, &process::Running::No);
        assert_eq!(error, None);
        assert!(failure.details.ends_with(unrestored), "{}", failure.details);
    }

    /// Runs an update of a copy at `C:\Apps\PhotoCraft` with `find_running` answering the process
    /// checks, and returns its error, the card's cause, how many downloads were requested and the
    /// phases it reported.
    #[cfg(windows)]
    fn update_with(find_running: FindRunning<'_>) -> (String, Option<InstallFailure>, usize, Vec<JobPhase>) {
        use crate::http::tests::{Reply, body, serve};
        let app = CraftApp::by_id("photocraft").unwrap();
        let (body, sha) = body();
        let (url, requests) = serve(body.clone(), vec![Reply::Full]);
        let asset = Asset { name: "photocraft-0.6.0-test.pkg".into(), size: body.len() as u64, url, sha256: Some(sha) };
        let release = Release { assets: vec![asset.clone()], ..Release::default() };
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let installed = Installed {
            version: version::parse("0.5.0"),
            source: InstallSource::Msi,
            location: photocraft_copy().0.display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let mut phases = Vec::new();
        let mut phase = |p: JobPhase| phases.push(p);
        let mut job = Job {
            http: &http,
            paths: &paths,
            stop: &Stop::default(),
            phase: &mut phase,
            install_locations: &InstallLocations::default(),
            replace: false,
            approved_path: None,
            downgrade: None,
            put_back: None,
            paused: None,
            failure: None,
            batch: None,
            place: None,
        };
        let error = install_checking(app, &release, &asset, PackageKind::Dmg, Some(&installed), None, &mut job, None, find_running).unwrap_err();
        let failure = job.failure.take();
        let requested = requests.lock().unwrap().len();
        (error, failure, requested, phases)
    }

    /// A running app or command-line tool is found before anything is downloaded.
    #[cfg(windows)]
    #[test]
    fn a_running_copy_stops_an_update_before_the_download() {
        let (exe, cli) = photocraft_copy();
        for (running, error) in [
            (exe.clone(), "PhotoCraft is running. Quit it, then try again."),
            (cli.clone(), "PhotoCraft's command-line tool is running. Quit it, then try again."),
        ] {
            let checked = std::cell::RefCell::new(Vec::new());
            let find_running = |targets: &[PathBuf]| {
                checked.borrow_mut().push(targets.to_vec());
                process::Running::Confirmed(running.clone())
            };
            let (message, failure, requested, phases) = update_with(&find_running);
            assert_eq!(message, error);
            assert_eq!(failure, Some(InstallFailure { blocker: Blocker::AppOpen, details: running.display().to_string() }));
            assert_eq!(requested, 0, "nothing was downloaded");
            assert!(phases.is_empty());
            assert_eq!(checked.into_inner(), [vec![exe.clone(), cli.clone()]], "the app and its command-line tool are checked once");
        }
    }

    /// An app started while the download ran stops the update before the installer runs.
    #[cfg(windows)]
    #[test]
    fn an_app_started_during_the_download_stops_the_update_before_installing() {
        let (exe, _) = photocraft_copy();
        let checks = std::cell::Cell::new(0);
        let find_running = |_: &[PathBuf]| {
            checks.set(checks.get() + 1);
            if checks.get() == 1 { process::Running::No } else { process::Running::Confirmed(exe.clone()) }
        };
        let (message, failure, requested, phases) = update_with(&find_running);
        assert_eq!(message, "PhotoCraft is running. Quit it, then try again.");
        assert_eq!(failure.map(|f| f.blocker), Some(Blocker::AppOpen));
        assert_eq!(requested, 1, "the package was downloaded");
        assert!(!phases.contains(&JobPhase::Installing), "{phases:?}");
        assert_eq!(checks.get(), 2);
    }

    /// Removing a copy stops while the app or its command-line tool is running, the same check an
    /// update makes.
    #[cfg(windows)]
    #[test]
    fn a_running_app_or_command_line_tool_stops_an_uninstall() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let (exe, cli) = photocraft_copy();
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        // A launcher copy without a record: once past the check, removing it fails without touching anything.
        let installed = Installed {
            version: version::parse("0.5.0"),
            source: InstallSource::Launcher,
            location: exe.display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let uninstall = |running: process::Running| {
            let find_running = |targets: &[PathBuf]| {
                assert_eq!(targets, [exe.clone(), cli.clone()]);
                running.clone()
            };
            uninstall_checking(app, &installed, None, &paths, &Stop::default(), &mut |_| {}, &find_running).unwrap_err()
        };
        assert_eq!(uninstall(process::Running::Confirmed(cli.clone())), "PhotoCraft's command-line tool is running. Quit it, then try again.");
        assert_eq!(uninstall(process::Running::Confirmed(exe.clone())), "PhotoCraft is running. Quit it, then try again.");
        assert_eq!(
            uninstall(process::Running::Possible("photocraft.exe".into())),
            "A program named photocraft.exe is running. If it is PhotoCraft, quit it, then try again."
        );
        assert_ne!(uninstall(process::Running::No), "PhotoCraft is running. Quit it, then try again.");
    }

    /// A bare app name is never a launchable location, even when the working folder holds a
    /// folder of that name (an app folder beside the launcher in a custom install folder).
    #[test]
    fn a_bare_name_location_is_not_found_even_when_the_working_folder_has_it() {
        let dir = tempfile::Builder::new().prefix("WordCraft-").tempdir_in(".").unwrap();
        let name = Path::new(dir.path().file_name().unwrap());
        assert!(name.exists(), "the bare name resolves against the working folder");
        assert!(!is_resolved_location(name));
        assert!(is_resolved_location(&std::fs::canonicalize(dir.path()).unwrap()));
        assert!(!is_resolved_location(&std::env::current_dir().unwrap().join("no-such-app")));
    }

    /// A folder found only by the launch fallback, in another scope, never reaches the installer.
    #[cfg(windows)]
    #[test]
    fn an_update_takes_the_folder_only_from_the_records_own_scope() {
        let folder = Some(PathBuf::from(r"C:\Users\a\AppData\Local\Programs\ArtCraft\DeckCraft"));
        assert_eq!(keep_if_in_scope(folder.clone(), true), folder);
        assert_eq!(keep_if_in_scope(folder, false), None);
        assert_eq!(keep_if_in_scope(None, true), None);
    }

    /// The default folder shown in the UI is the one a fresh install really uses.
    #[cfg(windows)]
    #[test]
    fn the_default_folder_is_the_artcraft_suite_folder_in_program_files() {
        let paths = Paths::under(std::path::Path::new(r"C:\scratch"));
        let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap();
        assert_eq!(default_folder(PackageKind::Msi, Some(Arch::X64), &paths), Some(program_files.join("ArtCraft")));
        assert_eq!(default_folder(PackageKind::PortableZip, Some(Arch::X64), &paths), Some(paths.apps()));
        assert_eq!(default_folder(PackageKind::Dmg, Some(Arch::X64), &paths), None);
    }

    /// A 32-bit package installs under the 32-bit Program Files; an unknown architecture answers
    /// nothing, so the UI says "System default" instead of guessing the destination.
    #[cfg(windows)]
    #[test]
    fn a_32_bit_package_uses_the_32_bit_program_files_and_an_unknown_architecture_answers_nothing() {
        let paths = Paths::under(std::path::Path::new(r"C:\scratch"));
        let x86 = std::env::var_os("ProgramFiles(x86)").or_else(|| std::env::var_os("ProgramFiles")).map(PathBuf::from).unwrap();
        assert_eq!(default_folder(PackageKind::Msi, Some(Arch::X86), &paths), Some(x86.join("ArtCraft")));
        assert_eq!(default_folder(PackageKind::Msi, None, &paths), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_default_folder_is_wherever_the_installer_would_put_a_new_app() {
        let paths = Paths::under(std::path::Path::new("/tmp/scratch"));
        // `/Applications` when we can write there, else `~/Applications`: the same choice the
        // installer makes, so the hint never disagrees with where the app really goes.
        assert_eq!(default_folder(PackageKind::Dmg, None, &paths), macos::default_applications_dir());
        assert_eq!(default_folder(PackageKind::Msi, None, &paths), None);
    }

    /// The macOS default-folder answer is asked on a redraw, so it must leave the disk as it was:
    /// nothing left in a writable `/Applications`, no `~/Applications` created when it is not.
    #[test]
    fn the_mac_default_folder_lookup_creates_nothing() {
        let system = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        assert_eq!(mac_applications_dir(system.path(), Some(home.path())), Some(system.path().to_path_buf()));
        assert_eq!(std::fs::read_dir(system.path()).unwrap().count(), 0, "the write probe was left behind");

        let unwritable = system.path().join("missing");
        assert_eq!(mac_applications_dir(&unwritable, Some(home.path())), Some(home.path().join("Applications")));
        assert!(!home.path().join("Applications").exists(), "a folder hint must not create ~/Applications");
        assert_eq!(mac_applications_dir(&unwritable, None), None);
    }

    /// A link planted under the old fixed probe name must not be followed: the probe once wrote
    /// through it and truncated whatever it pointed at.
    #[cfg(unix)]
    #[test]
    fn the_mac_default_folder_lookup_does_not_write_through_a_planted_link() {
        let system = tempfile::tempdir().unwrap();
        let victim = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(victim.path(), b"keep me").unwrap();
        std::os::unix::fs::symlink(victim.path(), system.path().join(".artcraft-launcher-write-test")).unwrap();
        assert_eq!(mac_applications_dir(system.path(), None), Some(system.path().to_path_buf()));
        assert_eq!(std::fs::read(victim.path()).unwrap(), b"keep me");
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn formats_the_system_manages_have_no_single_default_folder() {
        let paths = Paths::under(std::path::Path::new("/tmp/scratch"));
        assert_eq!(default_folder(PackageKind::Deb, None, &paths), None);
        assert_eq!(default_folder(PackageKind::AppImage, None, &paths), None);
    }

    #[cfg(unix)]
    #[test]
    fn msi_install_uses_the_package_target_instead_of_a_symlinked_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("persistent cache");
        std::fs::create_dir(&cache).unwrap();
        let file = cache.join("PhotoCraft.msi");
        std::fs::write(&file, b"test package").unwrap();
        let link = dir.path().join("current cache");
        std::os::unix::fs::symlink(&cache, &link).unwrap();
        let (command, log) = msi_command(Path::new("msiexec.exe"), &link.join("PhotoCraft.msi")).unwrap();
        assert_eq!(log, file.canonicalize().unwrap().with_extension("log"));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                std::ffi::OsStr::new("/i"),
                file.canonicalize().unwrap().as_os_str(),
                std::ffi::OsStr::new("/passive"),
                std::ffi::OsStr::new("/norestart"),
                std::ffi::OsStr::new("/l*v"),
                file.canonicalize().unwrap().with_extension("log").as_os_str()
            ]
        );
    }

    #[test]
    fn an_unavailable_msi_is_refused_before_starting_the_installer() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.msi");
        let error = msi_command(Path::new("msiexec.exe"), &missing).unwrap_err();
        assert!(error.contains("couldn't resolve the Windows Installer package"), "{error}");
    }

    #[test]
    fn the_msi_log_named_for_a_linked_package_is_the_one_the_installer_writes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("persistent cache");
        std::fs::create_dir(&cache).unwrap();
        std::fs::write(cache.join("PhotoCraft.msi"), b"test package").unwrap();
        let link = dir.path().join("current cache");
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd.exe").args(["/C", "mklink", "/J"]).arg(&link).arg(&cache).status().unwrap().success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(&cache, &link).unwrap();
        let linked = link.join("PhotoCraft.msi");
        let resolved = msi_path(&linked).unwrap();
        assert_ne!(resolved.parent(), linked.parent(), "the package is reached through the link");
        assert_eq!(msi_log(&linked), resolved.with_extension("log"));
        let (command, log) = msi_command(Path::new("msiexec.exe"), &linked).unwrap();
        assert_eq!(command.get_args().last(), Some(msi_log(&linked).as_os_str()), "the log the installer is told to write");
        assert_eq!(log, resolved.with_extension("log"), "the log the messages name once it has run");
        // A package that can't be resolved still names a log beside it.
        let missing = dir.path().join("missing.msi");
        assert_eq!(msi_log(&missing), dir.path().join("missing.log"));
    }

    #[cfg(windows)]
    #[test]
    fn a_short_local_msi_path_keeps_ordinary_windows_syntax() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("package.msi");
        std::fs::write(&file, b"test package").unwrap();
        let resolved = msi_path(&file).unwrap();
        assert!(!resolved.as_os_str().to_string_lossy().starts_with(r"\\?\"), "{resolved:?}");
        assert_eq!(std::fs::read(resolved).unwrap(), b"test package");
    }

    #[test]
    fn selected_folders_must_exist_and_leave_no_probe_files() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(selected_folder(dir.path().to_str().unwrap(), true).unwrap(), dir.path());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        #[cfg(unix)]
        {
            let quoted = dir.path().join("Craft \"Apps\"");
            std::fs::create_dir(&quoted).unwrap();
            assert_eq!(selected_folder(quoted.to_str().unwrap(), true).unwrap(), quoted);
        }
        let missing = dir.path().join("unavailable/Apps");
        assert!(selected_folder(missing.to_str().unwrap(), true).is_err());
        assert!(!missing.exists());
        assert!(selected_folder("relative/folder", true).is_err());
        assert!(selected_folder("bad\nfolder", true).is_err());
        let app = CraftApp::by_id("photocraft").unwrap();
        let locations = InstallLocations { root: Some(dir.path().display().to_string()), ..Default::default() };
        assert_eq!(destination(app, PackageKind::Msi, None, None, &locations).unwrap(), Some(dir.path().join("PhotoCraft")));
        assert_eq!(destination(app, PackageKind::PortableZip, None, None, &locations).unwrap(), Some(dir.path().to_path_buf()));
        let old = record("0.5.0", PackageKind::PortableZip, dir.path().join("PhotoCraft/photocraft.exe"), vec![], false);
        let unavailable = InstallLocations { root: Some(dir.path().join("missing").display().to_string()), ..Default::default() };
        assert_eq!(destination(app, PackageKind::PortableZip, None, Some(&old), &unavailable).unwrap(), None);
        let msi = Installed {
            version: None,
            source: InstallSource::Msi,
            location: dir.path().join("MSI/PhotoCraft/photocraft.exe").display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        assert_eq!(destination(app, PackageKind::Msi, Some(&msi), Some(&old), &unavailable).unwrap(), Some(dir.path().join("MSI/PhotoCraft")));
        assert!(destination(app, PackageKind::TarGz, None, None, &locations).unwrap_err().contains("aren't supported"));
    }

    #[test]
    fn updates_stay_beside_the_launchers_copy_and_new_installs_use_the_chosen_folder() {
        let dir = tempfile::tempdir().unwrap();
        let app = CraftApp::by_id("photocraft").unwrap();
        let path = dir.path().join("old.AppImage");
        let rec = record("0.5.0", PackageKind::AppImage, path.clone(), vec![], false);
        let launcher = Installed {
            version: None,
            source: InstallSource::Launcher,
            location: path.display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let users = Installed {
            version: None,
            source: InstallSource::AppImage,
            location: "/home/me/AppImages/p.AppImage".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let chosen = dir.path().join("New apps");
        std::fs::create_dir(&chosen).unwrap();
        let mut locations = InstallLocations { root: Some(chosen.display().to_string()), ..Default::default() };
        assert_eq!(destination(app, PackageKind::AppImage, Some(&launcher), Some(&rec), &locations).unwrap(), Some(dir.path().into()));
        assert_eq!(destination(app, PackageKind::AppImage, Some(&users), None, &locations).unwrap(), None);
        if !process::in_sandbox() {
            assert_eq!(destination(app, PackageKind::AppImage, None, None, &locations).unwrap(), Some(chosen.clone()));
            locations.per_app.insert(app.id.into(), dir.path().display().to_string());
            assert_eq!(destination(app, PackageKind::Dmg, None, None, &locations).unwrap(), Some(dir.path().into()));
        }
    }

    #[test]
    fn msi_folder_assignment_preserves_spaces_unicode_and_root_separators() {
        for (value, argument) in [
            (r"D:\", r#"INSTALLFOLDER="D:\""#),
            (r"D:\Craft Apps\PhotoCraft", r#"INSTALLFOLDER="D:\Craft Apps\PhotoCraft""#),
            (r"\\server\apps\绘画", r#"INSTALLFOLDER="\\server\apps\绘画""#),
            (r"D:\Craft Apps\", r#"INSTALLFOLDER="D:\Craft Apps\""#),
        ] {
            assert_eq!(msi_folder_argument(Path::new(value)).unwrap(), argument);
        }
        assert!(msi_folder_argument(Path::new("D:\\bad\" TRANSFORMS=evil")).is_err());
        assert!(msi_folder_argument(Path::new("D:\\bad\nfolder")).is_err());
    }

    #[test]
    fn msi_updates_keep_the_registered_context_and_new_installs_send_no_scope() {
        // A fresh install passes nothing: the package's own default (per-user for a dual-scope
        // package) applies, and an older per-machine-only package keeps behaving exactly as
        // before.
        assert_eq!(msi_scope_arguments(None), Vec::<&str>::new());
        // A per-user update asks for the documented single-package per-user install...
        assert_eq!(msi_scope_arguments(Some(MsiScope::PerUser)), vec!["ALLUSERS=2", "MSIINSTALLPERUSER=1"]);
        // ...and a per-machine update asks for what per-machine-only packages already set
        // themselves, so it changes nothing for the current releases.
        assert_eq!(msi_scope_arguments(Some(MsiScope::PerMachine)), vec!["ALLUSERS=1"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn appimage_updates_replace_only_the_recorded_file_in_the_same_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Craft Apps");
        std::fs::create_dir(&folder).unwrap();
        let download = dir.path().join("download");
        std::fs::write(&download, "first").unwrap();
        let unrelated = folder.join("photocraft-unrelated.AppImage");
        std::fs::write(&unrelated, "user copy").unwrap();
        let (old, removed) = linux::install_appimage(&download, "photocraft-0.5.0.AppImage", Some(&folder), None, false).unwrap();
        assert!(removed.is_empty());
        assert_eq!(std::fs::read(&old).unwrap(), b"first");
        let rec = record("0.5.0", PackageKind::AppImage, old.clone(), vec![], false);
        std::fs::write(&download, "updated").unwrap();
        let (new, removed) = linux::install_appimage(&download, "photocraft-0.6.0.AppImage", Some(&folder), Some(&rec), false).unwrap();
        assert_eq!(new, folder.join("photocraft-0.6.0.AppImage"));
        assert_eq!(std::fs::read(&new).unwrap(), b"updated");
        assert_eq!(removed.as_slice(), std::slice::from_ref(&old));
        assert!(!old.exists());
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"user copy");
        assert!(linux::install_appimage(&download, "photocraft-unrelated.AppImage", Some(&folder), Some(&rec), false).is_err());
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"user copy");
        let new_rec = record("0.6.0", PackageKind::AppImage, new.clone(), vec![], false);
        assert!(linux::install_appimage(&download, "photocraft-0.6.0.AppImage", Some(&folder), Some(&new_rec), false).is_ok());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
        let link = folder.join("linked.AppImage");
        std::os::unix::fs::symlink(&unrelated, &link).unwrap();
        let link_rec = record("0.6.0", PackageKind::AppImage, link, vec![], false);
        assert!(linux::install_appimage(&download, "linked.AppImage", Some(&folder), Some(&link_rec), false).is_err());
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"user copy");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_appimage_writes_over_a_users_file_only_when_asked_to() {
        let dir = tempfile::tempdir().unwrap();
        let download = dir.path().join("download");
        std::fs::write(&download, "new").unwrap();
        let folder = dir.path().join("Apps");
        std::fs::create_dir(&folder).unwrap();
        let theirs = folder.join("photocraft.AppImage");
        let personal = dir.path().join("personal.txt");
        std::fs::write(&theirs, "user copy").unwrap();
        std::fs::write(&personal, "user file").unwrap();
        std::os::unix::fs::symlink(&personal, folder.join(".photocraft.AppImage.partial")).unwrap();
        assert!(linux::install_appimage(&download, "photocraft.AppImage", Some(&folder), None, false).is_err());
        assert_eq!(std::fs::read(&theirs).unwrap(), b"user copy");
        linux::install_appimage(&download, "photocraft.AppImage", Some(&folder), None, true).unwrap();
        assert_eq!(std::fs::read(&theirs).unwrap(), b"new");
        assert_eq!(std::fs::read(&personal).unwrap(), b"user file");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2, "staging was left behind");
    }

    /// Checks that `occupied` detects existing targets for portable zips and macOS bundle variants.
    #[test]
    fn a_new_install_reports_what_it_would_write_over() {
        let dir = tempfile::tempdir().unwrap();
        let app = CraftApp::by_id("photocraft").unwrap();
        let paths = Paths::under(dir.path());
        let locations = InstallLocations { root: Some(dir.path().display().to_string()), ..Default::default() };
        let asset = Asset { name: "photocraft.zip".into(), ..Default::default() };
        let is_occupied = |previous| occupied(app, &asset, PackageKind::PortableZip, None, previous, &locations, &paths).unwrap();
        assert_eq!(is_occupied(None), None);
        std::fs::create_dir(dir.path().join("photocraft")).unwrap();
        assert_eq!(is_occupied(None), Some(dir.path().join("photocraft")));
        let old = record("0.5.0", PackageKind::PortableZip, dir.path().join("photocraft/photocraft.exe"), vec![], false);
        assert_eq!(is_occupied(Some(&old)), None);

        let studio = CraftApp { name: "ArtCraft Studio", former_names: &["ArtCraft"], mac_bundle_name: Some("ArtCraft"), ..*app };
        let dmg_asset = Asset { name: "ArtCraft_0.41.1_universal.dmg".into(), ..Default::default() };
        assert_eq!(occupied(&studio, &dmg_asset, PackageKind::Dmg, None, None, &locations, &paths).unwrap(), None);
        std::fs::create_dir(dir.path().join("ArtCraft.app")).unwrap();
        assert_eq!(occupied(&studio, &dmg_asset, PackageKind::Dmg, None, None, &locations, &paths).unwrap(), Some(dir.path().join("ArtCraft.app")));
        std::fs::remove_dir(dir.path().join("ArtCraft.app")).unwrap();
        std::fs::create_dir(dir.path().join("ArtCraft Studio.app")).unwrap();
        assert_eq!(
            occupied(&studio, &dmg_asset, PackageKind::Dmg, None, None, &locations, &paths).unwrap(),
            Some(dir.path().join("ArtCraft Studio.app"))
        );
    }

    #[test]
    fn swap_keeps_the_old_copy_until_the_new_one_is_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("app");
        let staged = dir.path().join("app.new");
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(dest.join("v"), "old").unwrap();
        std::fs::create_dir(&staged).unwrap();
        std::fs::write(staged.join("v"), "new").unwrap();
        swap_into_place(&staged, &dest).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("v")).unwrap(), "new");
        assert!(!staged.exists() && !dir.path().join("app.old").exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        // A missing staged copy leaves the installed one alone.
        assert!(swap_into_place(&staged, &dest).is_err());
        assert_eq!(std::fs::read_to_string(dest.join("v")).unwrap(), "new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn swap_preserves_an_unrelated_backup_file() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("app");
        let staged = dir.path().join("app.new");
        let unrelated = dest.with_extension("old");
        std::fs::write(&dest, b"installed app").unwrap();
        std::fs::write(&staged, b"updated app").unwrap();
        std::fs::write(&unrelated, b"user backup").unwrap();
        swap_into_place(&staged, &dest).unwrap();
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"user backup");
        assert_eq!(std::fs::read(&dest).unwrap(), b"updated app");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn swap_preserves_an_unrelated_backup_directory() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("app");
        let staged = dir.path().join("app.new");
        let unrelated = dest.with_extension("old");
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(dest.join("v"), b"installed app").unwrap();
        std::fs::create_dir(&staged).unwrap();
        std::fs::write(staged.join("v"), b"updated app").unwrap();
        std::fs::create_dir(&unrelated).unwrap();
        std::fs::write(unrelated.join("keep.txt"), b"user backup").unwrap();
        swap_into_place(&staged, &dest).unwrap();
        assert_eq!(std::fs::read(unrelated.join("keep.txt")).unwrap(), b"user backup");
        assert_eq!(std::fs::read(dest.join("v")).unwrap(), b"updated app");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn swap_preserves_a_dangling_backup_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("app");
        let staged = dir.path().join("app.new");
        let unrelated = dest.with_extension("old");
        let target = dir.path().join("missing");
        std::fs::write(&dest, b"installed app").unwrap();
        std::fs::write(&staged, b"updated app").unwrap();
        std::os::unix::fs::symlink(&target, &unrelated).unwrap();
        swap_into_place(&staged, &dest).unwrap();
        assert_eq!(std::fs::read_link(&unrelated).unwrap(), target);
        assert_eq!(std::fs::read(&dest).unwrap(), b"updated app");
    }

    #[test]
    fn a_failed_rollback_keeps_the_old_app_and_reports_its_backup_path() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("app");
        let staged = dir.path().join("app.new");
        std::fs::write(&dest, b"installed app").unwrap();
        std::fs::write(&staged, b"updated app").unwrap();
        let calls = std::cell::Cell::new(0);
        let err = swap_into_place_via(&staged, &dest, |from, to| {
            calls.set(calls.get() + 1);
            match calls.get() {
                1 => std::fs::rename(from, to),
                2 => Err(std::io::Error::other("staged move failed")),
                _ => Err(std::io::Error::other("restore failed")),
            }
        })
        .unwrap_err();
        assert_eq!(calls.get(), 3);
        assert!(err.contains("staged move failed") && err.contains("restore failed"));
        let backup = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().path()).find(|p| p.is_dir()).unwrap();
        let saved = backup.join("old");
        assert_eq!(std::fs::read(&saved).unwrap(), b"installed app");
        assert!(err.contains(&saved.display().to_string()));
        assert_eq!(std::fs::read(&staged).unwrap(), b"updated app");
    }

    /// Going back is only built for an MSI over an MSI install; anything else refuses before a
    /// byte is downloaded, rather than running a downgrade with no way to put the old copy back.
    #[cfg(windows)]
    #[test]
    fn a_downgrade_refuses_anything_but_an_msi_over_an_msi_install() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let tagged = |v: &str| Release { tag: format!("v{v}"), version: version::parse(v), ..Release::default() };
        let msi = |v: &str| Asset {
            name: format!("photocraft-{v}-windows-x64.msi"),
            size: 3,
            url: format!("https://example.invalid/photocraft-{v}-windows-x64.msi"),
            sha256: None,
        };
        let (older, newer, older_msi, newer_msi) = (tagged("0.4.0"), tagged("0.5.0"), msi("0.4.0"), msi("0.5.0"));
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let locations = InstallLocations::default();
        let portable = Installed {
            version: version::parse("0.5.0"),
            source: InstallSource::Launcher,
            location: dir.path().join("photocraft.exe").display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let mut phases = vec![];
        let error = {
            let mut phase = |p| phases.push(p);
            let mut job = Job {
                http: &http,
                paths: &paths,
                stop: &Stop::default(),
                phase: &mut phase,
                install_locations: &locations,
                replace: false,
                approved_path: None,
                downgrade: Some(Downgrade::Reinstall { previous: &newer, asset: &newer_msi }),
                failure: None,
                batch: None,
                place: None,
                put_back: None,
                paused: None,
            };
            install(app, &older, &older_msi, PackageKind::Msi, Some(&portable), None, &mut job).unwrap_err()
        };
        assert!(error.contains("isn't available for this kind of install"), "{error}");
        assert!(phases.is_empty(), "nothing started");
        assert!(!paths.downloads().exists(), "nothing was downloaded");
    }

    #[test]
    fn each_way_back_is_allowed_only_for_the_install_it_can_undo() {
        let installed = |source| Installed {
            version: version::parse("0.5.0"),
            source,
            location: String::new(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let (mac, msi, portable) = (installed(InstallSource::MacApp), installed(InstallSource::Msi), installed(InstallSource::Launcher));
        let (release, asset) = (Release::default(), Asset::default());
        let reinstall = Some(Downgrade::Reinstall { previous: &release, asset: &asset });
        let keep = Some(Downgrade::KeepOldCopy);
        let record = |kind| Record { version: "0.5.0".into(), kind, path: PathBuf::new(), installed_at: 0, files: Vec::new(), needs_root: false };
        let (appimage, tarball) = (record(PackageKind::AppImage), record(PackageKind::TarGz));
        // A macOS bundle over a Mac app, or an AppImage over one the launcher installed, keeps its
        // old copy until the new one is in place.
        assert!(keeps_old_copy(PackageKind::Dmg, Some(&mac), None));
        assert!(keeps_old_copy(PackageKind::AppImage, Some(&portable), Some(&appimage)));
        assert!(!keeps_old_copy(PackageKind::Dmg, Some(&portable), None));
        assert!(!keeps_old_copy(PackageKind::Dmg, None, None));
        assert!(!keeps_old_copy(PackageKind::Msi, Some(&mac), None));
        // An AppImage the launcher didn't record, a user's own AppImage, and a tarball don't.
        assert!(!keeps_old_copy(PackageKind::AppImage, Some(&portable), None));
        assert!(!keeps_old_copy(PackageKind::AppImage, Some(&installed(InstallSource::AppImage)), Some(&appimage)));
        assert!(!keeps_old_copy(PackageKind::AppImage, Some(&portable), Some(&tarball)));
        assert!(!keeps_old_copy(PackageKind::TarGz, Some(&portable), Some(&tarball)));
        // A Flatpak bundle over the launcher's own Flatpak keeps it; one from a repository doesn't.
        let flatpak = installed(InstallSource::Flatpak);
        let managed = Installed { externally_managed: true, ..installed(InstallSource::Flatpak) };
        assert!(keeps_old_copy(PackageKind::Flatpak, Some(&flatpak), None));
        assert!(downgrade_is_safe(keep, PackageKind::Flatpak, Some(&flatpak), None));
        assert!(!keeps_old_copy(PackageKind::Flatpak, Some(&managed), None));
        assert!(!keeps_old_copy(PackageKind::Flatpak, Some(&portable), None));
        assert!(!keeps_old_copy(PackageKind::Flatpak, None, None));
        // Each way back fits one kind of install; anything else is refused.
        assert!(downgrade_is_safe(None, PackageKind::AppImage, Some(&portable), None));
        assert!(downgrade_is_safe(keep, PackageKind::Dmg, Some(&mac), None));
        assert!(downgrade_is_safe(keep, PackageKind::AppImage, Some(&portable), Some(&appimage)));
        assert!(downgrade_is_safe(reinstall, PackageKind::Msi, Some(&msi), None));
        assert!(!downgrade_is_safe(keep, PackageKind::Msi, Some(&msi), None));
        assert!(!downgrade_is_safe(keep, PackageKind::Dmg, Some(&portable), None));
        assert!(!downgrade_is_safe(keep, PackageKind::AppImage, Some(&portable), None));
        assert!(!downgrade_is_safe(reinstall, PackageKind::Dmg, Some(&mac), None));
        assert!(!downgrade_is_safe(reinstall, PackageKind::AppImage, Some(&portable), Some(&appimage)));
    }

    /// Going back over a Mac app or a launcher AppImage passes the "installed version is newer"
    /// guard and installs the older copy the way an update does, with no older package fetched
    /// first. Each case runs where its package can't really install, so it stops at that step.
    #[test]
    fn a_downgrade_that_keeps_the_old_copy_goes_ahead_without_a_package_to_put_back() {
        use crate::http::tests::{Reply, body, serve};
        let app = CraftApp::by_id("wordcraft").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let old_appimage = dir.path().join("wordcraft-0.4.0-linux-x86_64.AppImage");
        let record = Record {
            version: "0.4.0".into(),
            kind: PackageKind::AppImage,
            path: old_appimage.clone(),
            installed_at: 0,
            files: Vec::new(),
            needs_root: false,
        };
        let cases = [
            (
                PackageKind::Dmg,
                "wordcraft-0.3.0-macos-universal.dmg",
                InstallSource::MacApp,
                dir.path().join("WordCraft.app"),
                None,
                cfg!(target_os = "macos"),
            ),
            (
                PackageKind::AppImage,
                "wordcraft-0.3.0-linux-x86_64.AppImage",
                InstallSource::Launcher,
                old_appimage,
                Some(&record),
                cfg!(target_os = "linux"),
            ),
        ];
        for (kind, name, source, location, previous, installs_here) in cases {
            if installs_here {
                continue;
            }
            let (body, sha) = body();
            let (url, requests) = serve(body.clone(), vec![Reply::Full]);
            let asset = Asset { name: name.into(), size: body.len() as u64, url, sha256: Some(sha) };
            let release = Release { tag: "v0.3.0".into(), version: version::parse("0.3.0"), assets: vec![asset.clone()], ..Release::default() };
            let paths = Paths::under(&dir.path().join(name));
            let http = Http::new().unwrap();
            let installed = Installed {
                version: version::parse("0.4.0"),
                source,
                location: location.display().to_string(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            };
            let run = |downgrade| {
                let mut phase = |_: JobPhase| {};
                let mut job = Job {
                    http: &http,
                    paths: &paths,
                    stop: &Stop::default(),
                    phase: &mut phase,
                    install_locations: &InstallLocations::default(),
                    replace: false,
                    approved_path: None,
                    downgrade,
                    failure: None,
                    batch: None,
                    place: None,
                    put_back: None,
                    paused: None,
                };
                install(app, &release, &asset, kind, Some(&installed), previous, &mut job).unwrap_err()
            };
            // Not chosen by name: still refused as older than the installed copy.
            let refused = run(None);
            assert!(refused.contains("installed version 0.4.0 is newer"), "{name}: {refused}");
            assert!(requests.lock().unwrap().is_empty(), "{name}: nothing was downloaded");
            // Chosen by name: only the chosen version is downloaded, then this system can't install it.
            let error = run(Some(Downgrade::KeepOldCopy));
            assert!(error.contains("isn't supported"), "{name}: {error}");
            assert_eq!(requests.lock().unwrap().len(), 1, "{name}: one package, the chosen one");
        }
    }

    #[test]
    fn a_failed_install_keeps_the_download_for_the_next_try() {
        use crate::http::tests::{Reply, body, serve};
        let app = CraftApp::by_id("wordcraft").unwrap();
        let (body, sha) = body();
        let (url, requests) = serve(body.clone(), vec![Reply::Full, Reply::Full]);
        let asset = Asset { name: "wordcraft-0.3.0-test.pkg".into(), size: body.len() as u64, url, sha256: Some(sha) };
        let release = Release { assets: vec![asset.clone()], ..Release::default() };
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        // A format no build of the launcher installs here stands in for any failing install step.
        let kind = if cfg!(windows) { PackageKind::Dmg } else { PackageKind::Msi };
        let mut phases = Vec::new();
        for _ in 0..2 {
            let mut phase = |p: JobPhase| phases.push(p);
            let mut job = Job {
                http: &http,
                paths: &paths,
                stop: &Stop::default(),
                phase: &mut phase,
                install_locations: &InstallLocations::default(),
                replace: false,
                approved_path: None,
                downgrade: None,
                failure: None,
                batch: None,
                place: None,
                put_back: None,
                paused: None,
            };
            let err = install(app, &release, &asset, kind, None, None, &mut job).unwrap_err();
            assert!(err.contains("isn't supported"), "{err}");
            assert_eq!(std::fs::read(download_path(&paths, &asset)).unwrap(), body);
        }
        assert_eq!(requests.lock().unwrap().len(), 1, "the second try reuses the kept file");
        assert_eq!(phases.iter().filter(|p| **p == JobPhase::Installing).count(), 2);
    }

    #[test]
    fn an_unavailable_custom_folder_is_rejected_before_downloading() {
        use crate::http::tests::{Reply, body, serve};
        let app = CraftApp::by_id("wordcraft").unwrap();
        let (body, sha) = body();
        let (url, requests) = serve(body.clone(), vec![Reply::Full]);
        let asset = Asset { name: "wordcraft-0.3.0-linux-x86_64.AppImage".into(), size: body.len() as u64, url, sha256: Some(sha) };
        let release = Release { assets: vec![asset.clone()], ..Release::default() };
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("unavailable/Apps");
        let locations = InstallLocations { root: Some(missing.display().to_string()), ..Default::default() };
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let mut phases = vec![];
        let mut phase = |p| phases.push(p);
        let mut job = Job {
            http: &http,
            paths: &paths,
            stop: &Stop::default(),
            phase: &mut phase,
            install_locations: &locations,
            replace: false,
            approved_path: None,
            downgrade: None,
            failure: None,
            batch: None,
            place: None,
            put_back: None,
            paused: None,
        };
        let error = install(app, &release, &asset, PackageKind::AppImage, None, None, &mut job).unwrap_err();
        assert!(error.contains("folder is unavailable") || (process::in_sandbox() && error.contains("aren't supported")), "{error}");
        assert!(requests.lock().unwrap().is_empty());
        assert!(phases.is_empty());
        assert!(!missing.exists());
    }

    #[test]
    fn a_release_without_a_checksum_is_refused_before_anything_is_fetched() {
        use crate::http::tests::{Reply, body, serve};
        let app = CraftApp::by_id("wordcraft").unwrap();
        let (body, _) = body();
        let (url, requests) = serve(body.clone(), vec![Reply::Full]);
        // Neither a per-file digest nor a SHA256SUMS.txt in the release.
        let asset = Asset { name: "wordcraft-0.3.1-test.pkg".into(), size: body.len() as u64, url, sha256: None };
        let release = Release { assets: vec![asset.clone()], ..Release::default() };
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let kind = if cfg!(windows) { PackageKind::Dmg } else { PackageKind::Msi };
        let mut phases = Vec::new();
        let mut phase = |p: JobPhase| phases.push(p);
        let mut job = Job {
            http: &http,
            paths: &paths,
            stop: &Stop::default(),
            phase: &mut phase,
            install_locations: &InstallLocations::default(),
            replace: false,
            approved_path: None,
            downgrade: None,
            failure: None,
            batch: None,
            place: None,
            put_back: None,
            paused: None,
        };
        let err = install(app, &release, &asset, kind, None, None, &mut job).unwrap_err();
        assert!(err.contains("publishes no checksum"), "{err}");
        assert!(!download_path(&paths, &asset).exists());
        assert!(requests.lock().unwrap().is_empty(), "nothing was fetched");
        assert!(!phases.contains(&JobPhase::Installing));
    }

    #[cfg(unix)]
    fn tarball(path: &Path, entries: &[&str]) {
        let f = std::fs::File::create(path).unwrap();
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(f, flate2::Compression::fast()));
        for name in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(2);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, name, &b"hi"[..]).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn lays_out_both_freebsd_tarball_styles_like_usr_local() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let tree_style = dir.path().join("tree.tar.gz");
        tarball(
            &tree_style,
            &["wordcraft-0.3.0-freebsd-x86_64/bin/wordcraft", "wordcraft-0.3.0-freebsd-x86_64/share/applications/ai.storyteller.wordcraft.desktop"],
        );
        let flat_style = dir.path().join("flat.tar.gz");
        tarball(
            &flat_style,
            &[
                "wordcraft-0.3.0-freebsd-x86_64/wordcraft",
                "wordcraft-0.3.0-freebsd-x86_64/wordcraft-cli",
                "wordcraft-0.3.0-freebsd-x86_64/README.md",
                "wordcraft-0.3.0-freebsd-x86_64/ai.storyteller.wordcraft.desktop",
                "wordcraft-0.3.0-freebsd-x86_64/ai.storyteller.wordcraft.png",
            ],
        );
        for file in [tree_style, flat_style] {
            let root = tree::unpack(app, &file, &dir.path().join("staging")).unwrap();
            let files = tree::files(&root).unwrap();
            assert!(files.contains(&PathBuf::from("bin/wordcraft")), "{files:?}");
            assert!(files.contains(&PathBuf::from("share/applications/ai.storyteller.wordcraft.desktop")), "{files:?}");
            assert!(!files.iter().any(|f| f.ends_with("README.md")), "{files:?}");
        }
        let bad = dir.path().join("bad.tar.gz");
        tarball(&bad, &["x/README.md"]);
        assert!(tree::unpack(app, &bad, &dir.path().join("staging")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn tree_files_does_not_traverse_directory_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        let external = dir.path().join("external");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(root.join("regular.txt"), b"hi").unwrap();
        std::fs::write(external.join("secret.txt"), b"secret").unwrap();
        std::os::unix::fs::symlink(&external, root.join("link_to_external")).unwrap();

        let list = tree::files(&root).unwrap();
        assert_eq!(list, vec![PathBuf::from("link_to_external"), PathBuf::from("regular.txt")]);
    }

    #[cfg(target_os = "freebsd")]
    #[test]
    fn remove_files_refuses_escaping_paths() {
        assert!(freebsd::remove_files("wordcraft", &[PathBuf::from("/etc/shadow")], false).is_err());
        if let Some(home) = dirs::home_dir() {
            let prefix = home.join(".local");
            assert!(freebsd::remove_files("wordcraft", &[prefix.join("../escaped")], false).is_err());
        }
    }

    #[test]
    fn single_top_folder_rejects_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let real_dir = dir.path().join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        let staging = dir.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real_dir, staging.join("symlink_dir")).unwrap();
            let res = single_top_folder(&staging).unwrap();
            assert_eq!(res, staging, "a directory symlink must not be chosen as top folder");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_tarball_install_lives_in_the_launchers_folder_and_keeps_the_apps_home() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let file = dir.path().join("wordcraft-0.3.0-linux-x86_64.tar.gz");
        tarball(
            &file,
            &[
                "wordcraft-0.3.0-linux-x86_64/bin/wordcraft",
                "wordcraft-0.3.0-linux-x86_64/bin/wordcraft-cli",
                "wordcraft-0.3.0-linux-x86_64/share/applications/ai.storyteller.wordcraft.desktop",
            ],
        );

        let bin = linux::install_tree(app, &file, &paths).unwrap();
        let root = paths.apps().join("wordcraft");
        assert_eq!(bin, root.join("bin").join("wordcraft"));
        assert!(bin.is_file(), "the app's binary wasn't unpacked");
        assert!(root.join("share/applications/ai.storyteller.wordcraft.desktop").is_file(), "share/ wasn't unpacked");
        assert!(!paths.cache.join("wordcraft.new").exists(), "the staging folder was left behind");

        // The app's own home sits beside the tree, and an update keeps it.
        let home = paths.app_home(app.id);
        std::fs::create_dir_all(home.join(".config/wordcraft")).unwrap();
        std::fs::write(home.join(".config/wordcraft/settings.toml"), "keep me").unwrap();
        linux::install_tree(app, &file, &paths).unwrap();
        assert_eq!(std::fs::read_to_string(home.join(".config/wordcraft/settings.toml")).unwrap(), "keep me");

        // Removing the install takes the tree and nothing else.
        linux::remove_tree(app, &paths).unwrap();
        assert!(!bin.exists() && !root.join("share").exists());
        assert!(home.join(".config/wordcraft/settings.toml").is_file(), "the app's settings were removed with it");
        assert!(linux::remove_tree(app, &paths).is_err(), "a second removal says there is nothing there");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_tarball_binary_that_is_a_symlink_out_of_the_tree_is_refused() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let app = CraftApp::by_id("wordcraft").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());

        // A working install the rejected update must leave untouched.
        let good = dir.path().join("wordcraft-0.3.0-linux-x86_64.tar.gz");
        tarball(&good, &["wordcraft-0.3.0-linux-x86_64/bin/wordcraft"]);
        let bin = linux::install_tree(app, &good, &paths).unwrap();
        assert_eq!(std::fs::read_to_string(&bin).unwrap(), "hi");

        // A file outside the install tree that the archive tries to chmod through a symlink.
        let outside = dir.path().join("victim");
        std::fs::write(&outside, b"secret").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o600)).unwrap();

        // A tarball whose bin/wordcraft is a symlink to that external file.
        let file = dir.path().join("evil.tar.gz");
        let f = std::fs::File::create(&file).unwrap();
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(f, flate2::Compression::fast()));
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        link.set_mode(0o777);
        link.set_cksum();
        b.append_link(&mut link, "wordcraft-0.3.0-linux-x86_64/bin/wordcraft", &outside).unwrap();
        // A second real file so the top folder is detected.
        let mut reg = tar::Header::new_gnu();
        reg.set_size(2);
        reg.set_mode(0o644);
        reg.set_cksum();
        b.append_data(&mut reg, "wordcraft-0.3.0-linux-x86_64/share/applications/ai.storyteller.wordcraft.desktop", &b"hi"[..]).unwrap();
        b.into_inner().unwrap().finish().unwrap();
        drop(std::io::stdout().flush());

        let result = linux::install_tree(app, &file, &paths);
        assert!(result.is_err(), "a symlink binary must be rejected: {result:?}");
        assert!(result.unwrap_err().contains("symlink"));
        // The external file keeps its original mode: the chmod never reached it.
        let mode = std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the external file's permissions must be untouched");
        // The rejected update left the previously installed, working binary fully intact.
        assert!(bin.is_file(), "the rejected update must not remove the working binary");
        assert_eq!(std::fs::read_to_string(&bin).unwrap(), "hi");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_app_sees_its_own_home_and_the_xdg_folders_inside_it() {
        let home = PathBuf::from("/data/apps/photocraft/home");
        let env = home_env(&home);
        assert_eq!(env[0], ("HOME", home.clone()));
        for (name, dir) in &env[1..] {
            assert!(dir.starts_with(&home), "{name}: {}", dir.display());
        }
        for wanted in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"] {
            assert!(env.iter().any(|(name, _)| *name == wanted), "{wanted} isn't set");
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn root_commands_run_programs_by_absolute_path_from_the_given_dirs() {
        use std::ffi::OsStr;
        let root = tempfile::tempdir().unwrap();
        let (usr_bin, sbin) = (root.path().join("usr/bin"), root.path().join("sbin"));
        std::fs::create_dir_all(&usr_bin).unwrap();
        std::fs::create_dir_all(&sbin).unwrap();
        std::fs::write(usr_bin.join("rpm"), b"").unwrap();
        std::fs::write(sbin.join("rpm"), b"").unwrap();
        std::fs::write(sbin.join("zypper"), b"").unwrap();
        let dirs = [&usr_bin, &sbin];
        let run = |args: &[&str]| {
            let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            with_absolute_program(&dirs, &args).map(|a| a.into_iter().map(PathBuf::from).collect::<Vec<_>>())
        };

        // The first directory that has the program wins, and the arguments follow unchanged.
        assert_eq!(run(&["rpm", "-e", "wordcraft"]), Ok(vec![usr_bin.join("rpm"), "-e".into(), "wordcraft".into()]));
        assert_eq!(run(&["zypper"]), Ok(vec![sbin.join("zypper")]));
        // A program that isn't in those directories isn't looked for anywhere else.
        assert_eq!(run(&["dnf", "remove"]), Err("dnf isn't installed".into()));
        // An absolute path is kept; a relative path with folders in it is refused.
        assert_eq!(run(&["/bin/cp", "-R"]), Ok(vec!["/bin/cp".into(), "-R".into()]));
        assert!(run(&["../usr/bin/rpm"]).is_err());
        assert!(run(&["bin/rpm"]).is_err());
        assert!(run(&[]).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn several_debs_fit_one_apt_call_and_share_its_result() {
        // The files are appended to this, so it must end where apt expects packages.
        assert_eq!(
            linux::install_command(PackageKind::Deb),
            Some(&["apt-get", "-o", "DPkg::Lock::Timeout=60", "install", "-y", "--allow-downgrades"][..])
        );
        assert_eq!(linux::install_command(PackageKind::Flatpak), None);
        let failed = || Err("the system installer stopped with error 100".to_string());
        assert_eq!(linux::shared_outcome(Ok(()), 3), Ok(()));
        assert_eq!(linux::shared_outcome(failed(), 1), failed());
        assert_eq!(
            linux::shared_outcome(failed(), 3),
            Err("the system installer stopped with error 100 while handling 3 apps together. Try them one at a time.".into())
        );
        // A dismissed password prompt stays a cancellation for every app, not an error.
        assert_eq!(linux::shared_outcome(Err("cancelled".into()), 3), Err("cancelled".into()));
    }

    /// Installs two `.deb` files that reach the installer together (both wait behind a running
    /// install), with a stand-in for `pkexec` that exits with `code`. Returns every argument
    /// list that reached it, and each job's result.
    #[cfg(target_os = "linux")]
    fn two_debs_through_pkexec(code: i32) -> (Vec<Vec<String>>, Vec<Result<(), String>>) {
        use std::sync::{Mutex, mpsc};
        let queue = crate::queue::Queue::new();
        let ran = Mutex::new(Vec::new());
        let run = |args: &[&std::ffi::OsStr]| {
            ran.lock().unwrap().push(args.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>());
            root_outcome(Some(code))
        };
        let root = linux::Root { queue: &queue, run: &run };
        let (started, has_started) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let (waiting, waits) = mpsc::channel();
        let results = std::thread::scope(|scope| {
            let (queue, root) = (&queue, &root);
            scope.spawn(move || {
                queue.alone(&|| false, &mut |_| {}, || {
                    started.send(()).unwrap();
                    released.recv().unwrap();
                });
            });
            has_started.recv().unwrap();
            let jobs = ["/downloads/a.deb", "/downloads/b.deb"].map(|file| {
                let waiting = waiting.clone();
                scope.spawn(move || {
                    let mut phase = |p: JobPhase| {
                        if p == JobPhase::Waiting {
                            waiting.send(()).unwrap();
                        }
                    };
                    linux::install_package_via(root, PackageKind::Deb, Path::new(file), None, None, &Stop::default(), &mut phase)
                })
            });
            waits.recv().unwrap();
            waits.recv().unwrap();
            release.send(()).unwrap();
            jobs.map(|j| j.join().unwrap()).to_vec()
        });
        (ran.into_inner().unwrap(), results)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn two_debs_reach_root_as_one_apt_call() {
        let (ran, results) = two_debs_through_pkexec(0);
        assert_eq!(ran.len(), 1, "{ran:?}");
        let (command, files) = ran[0].split_at(6);
        assert_eq!(command, ["apt-get", "-o", "DPkg::Lock::Timeout=60", "install", "-y", "--allow-downgrades"]);
        let mut files = files.to_vec();
        files.sort();
        assert_eq!(files, ["/downloads/a.deb", "/downloads/b.deb"]);
        assert_eq!(results, [Ok(()), Ok(())]);

        // The password prompt was dismissed: one call, and both apps are cancelled, not failed.
        let (ran, results) = two_debs_through_pkexec(126);
        assert_eq!(ran.len(), 1, "{ran:?}");
        assert_eq!(results, vec![Err("cancelled".to_string()); 2]);

        // No prompt could be shown (no polkit agent): a failure with its cause, not a cancel.
        let (ran, results) = two_debs_through_pkexec(127);
        assert_eq!(ran.len(), 1, "{ran:?}");
        let error = "the system installer stopped with error 127 (usually refused permission or no polkit authentication agent) while handling 2 apps together. Try them one at a time.";
        assert_eq!(results, vec![Err(error.to_string()); 2]);

        // apt failed: both apps say so, and how to find the one at fault.
        let (ran, results) = two_debs_through_pkexec(100);
        assert_eq!(ran.len(), 1, "{ran:?}");
        let error = "the system installer stopped with error 100 while handling 2 apps together. Try them one at a time.";
        assert_eq!(results, vec![Err(error.to_string()); 2]);
    }

    /// An "update all" of two `.deb` apps whose downloads finish one after the other, on an idle
    /// system: with a batch, the first to finish holds back from the installer until the second
    /// arrives, so the password is asked for once — without the batch, each gets its own call.
    #[cfg(target_os = "linux")]
    #[test]
    fn two_gathered_debs_share_one_password_prompt_without_a_busy_installer() {
        use std::sync::Mutex;

        let queue = crate::queue::Queue::new();
        let ran = Mutex::new(Vec::new());
        let run = |args: &[&std::ffi::OsStr]| {
            ran.lock().unwrap().push(args.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>());
            root_outcome(Some(0))
        };
        let root = linux::Root { queue: &queue, run: &run };
        let gather = queue.gather(2);
        let results = std::thread::scope(|scope| {
            let root = &root;
            let jobs: Vec<_> = ["/downloads/a.deb", "/downloads/b.deb"]
                .iter()
                .enumerate()
                .map(|(at, file)| {
                    let gather = gather.clone();
                    scope.spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(30 * at as u64));
                        linux::install_package_via(root, PackageKind::Deb, Path::new(file), None, Some(gather), &Stop::default(), &mut |_| ())
                    })
                })
                .collect();
            jobs.into_iter().map(|job| job.join().unwrap()).collect::<Vec<_>>()
        });
        let calls = ran.into_inner().unwrap();
        assert_eq!(calls.len(), 1, "one call for the whole batch: {calls:?}");
        let mut files = calls[0].split_at(6).1.to_vec();
        files.sort();
        assert_eq!(files, ["/downloads/a.deb", "/downloads/b.deb"]);
        assert_eq!(results, vec![Ok(()), Ok(())]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn flatpak_bundle_install_failure_reports_clean_error() {
        if !crate::process::is_flatpak_available() {
            return;
        }
        let queue = crate::queue::Queue::new();
        let root = linux::Root { queue: &queue, run: &|_| Ok(()) };
        let result = linux::install_package_via(
            &root,
            PackageKind::Flatpak,
            Path::new("/nonexistent/file.flatpak"),
            None,
            None,
            &Stop::default(),
            &mut |_| (),
        );
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.starts_with("Flatpak couldn't install the bundle: "), "unexpected error: {err}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn adds_and_removes_only_its_own_menu_entry_and_icon() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("share");
        let desktop = data.join("applications/ai.storyteller.wordcraft.desktop");
        let icon = data.join("icons/hicolor/128x128/apps/ai.storyteller.wordcraft.png");
        let old = root.path().join("My Apps/wordcraft-0.2.0-linux-x86_64.AppImage");
        let new = root.path().join("My Apps/wordcraft-0.3.0-linux-x86_64.AppImage");
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, b"").unwrap();

        // Fresh install: entry and icon written and recorded.
        let files = linux::integrate_into(&data, app, &new, &[], None);
        assert_eq!(files, [icon.clone(), desktop.clone()]);
        let text = std::fs::read_to_string(&desktop).unwrap();
        assert!(text.contains("Exec=\"") && text.contains("My Apps/wordcraft-0.3.0-linux-x86_64.AppImage\" %F\n"), "{text}");
        assert!(text.contains("Icon=ai.storyteller.wordcraft\n"));
        assert!(std::fs::read(&icon).unwrap().starts_with(b"\x89PNG"));
        let rec = record("0.3.0", PackageKind::AppImage, new.clone(), files, false);

        // An update rewrites both.
        assert_eq!(linux::integrate_into(&data, app, &new, &[], Some(&rec)).len(), 2);

        // Someone else's entry and icon are left alone (and not recorded).
        std::fs::write(&desktop, "[Desktop Entry]\nExec=/usr/bin/wordcraft\n").unwrap();
        std::fs::write(&icon, b"theirs").unwrap();
        assert!(linux::integrate_into(&data, app, &new, &[], None).is_empty());
        assert_eq!(std::fs::read(&icon).unwrap(), b"theirs");
        // ...unless the entry runs a copy this install just replaced (the app wrote it itself).
        std::fs::write(&desktop, format!("[Desktop Entry]\nExec=\"{}\" %F\n", old.display())).unwrap();
        assert_eq!(linux::integrate_into(&data, app, &new, std::slice::from_ref(&old), None), std::slice::from_ref(&desktop));
        assert!(desktop_entry_is_ours(&desktop));

        // Uninstall: an icon the record doesn't list stays; the entry for the removed copy goes.
        std::fs::remove_file(&new).unwrap();
        linux::unintegrate_from(&data, app, &new, None);
        assert!(!desktop.exists());
        assert_eq!(std::fs::read(&icon).unwrap(), b"theirs");
        // With the record, the launcher's icon goes too.
        std::fs::remove_file(&icon).unwrap();
        std::fs::write(&new, b"").unwrap();
        let files = linux::integrate_into(&data, app, &new, &[], None);
        let rec = record("0.3.0", PackageKind::AppImage, new.clone(), files, false);
        std::fs::remove_file(&new).unwrap();
        linux::unintegrate_from(&data, app, &new, Some(&rec));
        assert!(!desktop.exists() && !icon.exists());
        // Someone else's entry survives an uninstall.
        std::fs::write(&desktop, "[Desktop Entry]\nExec=/usr/bin/wordcraft\n").unwrap();
        linux::unintegrate_from(&data, app, &new, Some(&rec));
        assert!(desktop.exists());
    }

    #[cfg(target_os = "linux")]
    fn desktop_entry_is_ours(path: &Path) -> bool {
        crate::desktop_entry::is_ours(&std::fs::read_to_string(path).unwrap())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn immutable_ostree_offers_no_deb_or_rpm() {
        if !Path::new("/run/ostree-booted").exists() {
            return;
        }
        let kinds = available_kinds();
        assert!(!kinds.contains(&PackageKind::Rpm), "{kinds:?}");
        assert!(!kinds.contains(&PackageKind::Deb), "{kinds:?}");
        assert!(kinds.contains(&PackageKind::AppImage), "{kinds:?}");
    }

    #[test]
    fn updates_keep_the_installed_format() {
        let inst = |source| Installed {
            version: None,
            source,
            location: String::new(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let app = artcraft_launcher_core::CraftApp::by_id("photocraft").unwrap();
        let available = available_kinds();
        if let Some(first) = available.first() {
            assert_eq!(choose_kinds(app, None, None, &[]).first(), Some(first));
        }
        #[cfg(target_os = "macos")]
        assert_eq!(choose_kinds(app, Some(&inst(InstallSource::MacApp)), None, &[]), [PackageKind::Dmg]);
        #[cfg(windows)]
        assert_eq!(choose_kinds(app, Some(&inst(InstallSource::Msi)), None, &[]), [PackageKind::Msi]);
        #[cfg(target_os = "linux")]
        assert_eq!(choose_kinds(app, Some(&inst(InstallSource::AppImage)), None, &[]), [PackageKind::AppImage]);
        let _ = inst;
    }

    #[test]
    fn only_the_release_arch_package_is_updated_by_the_launcher() {
        let pacman = |name: &str| Installed {
            version: None,
            source: InstallSource::Pacman,
            location: String::new(),
            package: Some(name.into()),
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let app = artcraft_launcher_core::CraftApp::by_id("wordcraft").unwrap();
        assert!(is_release_arch_package(app, &pacman("ai.storyteller.wordcraft")));
        for aur in ["wordcraft", "wordcraft-bin", "wordcraft-git"] {
            assert!(!is_release_arch_package(app, &pacman(aur)), "{aur}");
        }
        assert_eq!(managed_elsewhere_with(app, &pacman("ai.storyteller.wordcraft"), false, |_| None), None);
        assert_eq!(managed_elsewhere_with(app, &pacman("wordcraft-bin"), true, |_| None), None);
    }

    #[test]
    fn arch_packages_from_a_repository_are_updated_with_the_system() {
        let app = artcraft_launcher_core::CraftApp::by_id("wordcraft").unwrap();
        let hint = pacman_update_hint(app, "wordcraft-bin", Some("omarchy"));
        assert!(hint.starts_with("WordCraft was installed from the omarchy repository or the AUR (wordcraft-bin)."));
        assert!(hint.ends_with("or sudo pacman -Syu"));

        let aur_hint = pacman_update_hint(app, "wordcraft-bin", None);
        assert!(aur_hint.starts_with("WordCraft was installed from the AUR (wordcraft-bin)."));

        let si = "Repository      : omarchy\nName            : wordcraft-bin\nVersion         : 0.6.1-1\n";
        assert_eq!(parse_pacman_repo(si).as_deref(), Some("omarchy"));
        assert_eq!(parse_pacman_repo("Name : wordcraft-bin\n"), None);
        assert_eq!(parse_pacman_repo("Repository :\n"), None);
    }

    #[test]
    fn aur_packages_are_not_updated_as_arch_pkg() {
        let pacman = |name: &str| Installed {
            version: None,
            source: InstallSource::Pacman,
            location: String::new(),
            package: Some(name.into()),
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let app = artcraft_launcher_core::CraftApp::by_id("filmcraft").unwrap();
        let installed = pacman("filmcraft-bin");
        assert!(managed_elsewhere_with(app, &installed, false, |_| None).is_some());
        assert_eq!(choose_kinds_with(app, Some(&installed), None, &[], &[], false), Vec::<PackageKind>::new());
        assert_eq!(choose_kinds_with(app, Some(&installed), None, &[PackageKind::ArchPkg], &[PackageKind::ArchPkg], true), Vec::<PackageKind>::new());
    }

    #[test]
    fn a_macos_build_installs_only_when_its_team_is_known() {
        let sc = artcraft_launcher_core::CraftApp::by_id("solidcraft").unwrap();
        assert_eq!(choose_kinds_with(sc, None, None, &[], &[PackageKind::Dmg], false), [PackageKind::Dmg]);
        let unsigned = artcraft_launcher_core::CraftApp { mac_team: None, ..*sc };
        assert_eq!(choose_kinds_with(&unsigned, None, None, &[], &[PackageKind::Dmg], false), Vec::<PackageKind>::new());
        let photo = artcraft_launcher_core::CraftApp::by_id("photocraft").unwrap();
        assert_eq!(choose_kinds_with(photo, None, None, &[], &[PackageKind::Dmg], false), [PackageKind::Dmg]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_an_apps_own_older_flatpak_id_is_retired() {
        use super::linux::former_flatpak;
        let flatpak = |id: &str| Installed {
            version: None,
            source: InstallSource::Flatpak,
            location: id.into(),
            package: Some(id.into()),
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let sc = artcraft_launcher_core::CraftApp::by_id("solidcraft").unwrap();
        let old = flatpak("ai.storyteller.solvecraft");
        assert_eq!(former_flatpak(sc, Some(&old)), Some("ai.storyteller.solvecraft"));
        assert_eq!(former_flatpak(sc, Some(&flatpak("io.tangencylabs.solidcraft"))), None);
        assert_eq!(former_flatpak(sc, Some(&flatpak("ai.storyteller.cadcraft"))), None);
        assert_eq!(former_flatpak(sc, None), None);
        let deb = Installed { source: InstallSource::Deb, ..old.clone() };
        assert_eq!(former_flatpak(sc, Some(&deb)), None);
    }

    #[test]
    fn release_arch_packages_are_updated_as_arch_pkg() {
        let pacman = |name: &str| Installed {
            version: None,
            source: InstallSource::Pacman,
            location: String::new(),
            package: Some(name.into()),
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let app = artcraft_launcher_core::CraftApp::by_id("filmcraft").unwrap();
        let installed = pacman("ai.storyteller.filmcraft");
        assert_eq!(managed_elsewhere_with(app, &installed, false, |_| None), None);
        assert_eq!(choose_kinds_with(app, Some(&installed), None, &[], &[], true), vec![PackageKind::ArchPkg]);
        assert_eq!(choose_kinds_with(app, Some(&installed), None, &[], &[PackageKind::ArchPkg], false), vec![PackageKind::ArchPkg]);
    }

    #[test]
    fn flatpark_flatpaks_are_externally_managed_and_not_updated_via_bundle() {
        let app = artcraft_launcher_core::CraftApp::by_id("photocraft").unwrap();
        let flatpark_installed = Installed {
            version: version::parse("0.19.0"),
            source: InstallSource::Flatpak,
            location: "ai.storyteller.photocraft".into(),
            package: Some("ai.storyteller.photocraft".into()),
            externally_managed: true,
            origin: Some("flatpark".into()),
            installation: Some("user".into()),
        };
        assert!(flatpark_installed.is_externally_managed());
        assert_eq!(choose_kinds_with(app, Some(&flatpark_installed), None, &[], &[PackageKind::Flatpak], false), Vec::<PackageKind>::new());
        let hint = managed_elsewhere_with(app, &flatpark_installed, false, |_| None);
        assert_eq!(
            hint.as_deref(),
            Some("PhotoCraft was installed from a Flatpak repository. Update it with flatpak update --user ai.storyteller.photocraft")
        );
        // During uninstall, managed_elsewhere returns None so it can be removed
        assert_eq!(managed_elsewhere_with(app, &flatpark_installed, true, |_| None), None);

        // When installed under a former bundle ID, the hint targets that detected ID
        let former_installed = Installed {
            version: version::parse("0.19.0"),
            source: InstallSource::Flatpak,
            location: "ai.storyteller.photocraft-old".into(),
            package: Some("ai.storyteller.photocraft-old".into()),
            externally_managed: true,
            origin: Some("flatpark".into()),
            installation: Some("system".into()),
        };
        let hint_former = managed_elsewhere_with(app, &former_installed, false, |_| None);
        assert_eq!(
            hint_former.as_deref(),
            Some("PhotoCraft was installed from a Flatpak repository. Update it with flatpak update --system ai.storyteller.photocraft-old")
        );

        let bundle_installed = Installed {
            version: version::parse("0.19.0"),
            source: InstallSource::Flatpak,
            location: "ai.storyteller.photocraft".into(),
            package: Some("ai.storyteller.photocraft".into()),
            externally_managed: false,
            origin: Some("photocraft-origin".into()),
            installation: Some("user".into()),
        };
        assert!(!bundle_installed.is_externally_managed());
        assert_eq!(choose_kinds_with(app, Some(&bundle_installed), None, &[], &[PackageKind::Flatpak], false), vec![PackageKind::Flatpak]);
        assert_eq!(managed_elsewhere_with(app, &bundle_installed, false, |_| None), None);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn update_flatpak_app_respects_cancellation() {
        let app = artcraft_launcher_core::CraftApp::by_id("photocraft").unwrap();
        let stop = Stop::default();
        stop.cancel();
        let mut phase = |_| ();
        assert_eq!(linux::update_flatpak_app(app, "ai.storyteller.photocraft", Some("user"), None, &stop, &mut phase), Err(CANCELLED.into()));
    }

    #[test]
    fn unavailable_arch_package_not_selected_for_new_install() {
        let app = artcraft_launcher_core::CraftApp::by_id("filmcraft").unwrap();
        assert_eq!(choose_kinds_with(app, None, None, &[PackageKind::ArchPkg], &[], true), Vec::<PackageKind>::new());
        assert_eq!(choose_kinds_with(app, None, None, &[PackageKind::ArchPkg], &[], false), Vec::<PackageKind>::new());
        assert_eq!(choose_kinds_with(app, None, None, &[PackageKind::ArchPkg], &[PackageKind::ArchPkg], false), vec![PackageKind::ArchPkg]);
    }

    /// A downgrade that puts back the installed version fetches two packages, so it takes its turn
    /// to download unless both are here; keeping the old copy aside needs only the chosen one.
    #[test]
    fn a_downgrade_takes_a_turn_unless_every_package_it_fetches_is_here() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let phase = &mut |_| ();
        let locations = InstallLocations::default();
        let app = CraftApp::by_id("photocraft").unwrap();
        let chosen = Asset { name: "photocraft-0.4.0-windows-x86_64.msi".into(), size: 4, ..Asset::default() };
        let installed = Asset { name: "photocraft-0.5.0-windows-x86_64.msi".into(), size: 5, ..Asset::default() };
        let previous = Release::default();
        let stop = Stop::default();
        let mut job = Job {
            http: &http,
            paths: &paths,
            stop: &stop,
            phase,
            install_locations: &locations,
            replace: false,
            approved_path: None,
            downgrade: Some(Downgrade::Reinstall { previous: &previous, asset: &installed }),
            failure: None,
            batch: None,
            place: None,
            put_back: None,
            paused: None,
        };
        let have = |asset: &Asset| {
            let dest = download_path(&paths, asset);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::write(dest, vec![0; asset.size as usize]).unwrap();
        };
        // The turn is dropped at the end of each statement, so the next one never waits for it.
        assert!(download_turn(app, &chosen, &mut job).unwrap().is_some(), "nothing is here");
        have(&chosen);
        assert!(download_turn(app, &chosen, &mut job).unwrap().is_some(), "the package to put back is missing");
        have(&installed);
        assert!(download_turn(app, &chosen, &mut job).unwrap().is_none(), "both are here");
        std::fs::remove_file(download_path(&paths, &installed)).unwrap();
        job.downgrade = Some(Downgrade::KeepOldCopy);
        assert!(download_turn(app, &chosen, &mut job).unwrap().is_none(), "the old copy is kept aside, so only the chosen one is needed");
    }

    #[test]
    fn install_refuses_to_downgrade_when_target_release_is_older() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let phase = &mut |_| ();
        let locations = InstallLocations::default();
        let app = CraftApp::by_id("photocraft").unwrap();
        let release = Release { version: version::parse("0.4.0"), tag: "v0.4.0".into(), ..Release::default() };
        let asset = Asset { name: "photocraft-0.4.0-linux-x86_64.AppImage".into(), ..Asset::default() };
        let installed = Installed {
            version: version::parse("0.5.0"),
            source: InstallSource::Launcher,
            location: dir.path().join("PhotoCraft.AppImage").display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let stop = Stop::default();
        let mut job = Job {
            http: &http,
            paths: &paths,
            stop: &stop,
            phase,
            install_locations: &locations,
            replace: false,
            approved_path: None,
            downgrade: None,
            failure: None,
            batch: None,
            place: None,
            put_back: None,
            paused: None,
        };
        let result = install_at(app, &release, &asset, PackageKind::AppImage, Some(&installed), None, &mut job, None);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("installed version 0.5.0 is newer"));
    }

    #[test]
    fn install_rejects_an_artifact_whose_version_is_not_the_advertised_one() {
        // The release advertises 99.0.0, but the selected artifact is an older official build
        // (filename and URL tag say 0.4.0). The guard must refuse before any download.
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        let phase = &mut |_| ();
        let locations = InstallLocations::default();
        let app = CraftApp::by_id("photocraft").unwrap();
        let release = Release { version: version::parse("99.0.0"), tag: "v99.0.0".into(), ..Release::default() };
        let asset = Asset {
            name: "photocraft-0.4.0-linux-x86_64.AppImage".into(),
            url: "https://github.com/storytold/photocraft/releases/download/v0.4.0/photocraft-0.4.0-linux-x86_64.AppImage".into(),
            ..Asset::default()
        };
        let stop = Stop::default();
        let mut job = Job {
            http: &http,
            paths: &paths,
            stop: &stop,
            phase,
            install_locations: &locations,
            replace: false,
            approved_path: None,
            downgrade: None,
            failure: None,
            batch: None,
            place: None,
            put_back: None,
            paused: None,
        };
        let result = install_at(app, &release, &asset, PackageKind::AppImage, None, None, &mut job, None);
        assert!(result.is_err(), "mismatched artifact version must be rejected");
        assert!(result.unwrap_err().contains("does not match the advertised version"));

        // A matching artifact passes the guard (it fails later for unrelated reasons, not the bind).
        let good = Asset {
            name: "photocraft-99.0.0-linux-x86_64.AppImage".into(),
            url: "https://github.com/storytold/photocraft/releases/download/v99.0.0/photocraft-99.0.0-linux-x86_64.AppImage".into(),
            ..Asset::default()
        };
        assert!(bind_artifact_version(app, &release, &good).is_ok());

        // URL filename mismatch is rejected (CWE-494).
        let bad_url_name = Asset {
            name: "photocraft-99.0.0-linux-x86_64.AppImage".into(),
            url: "https://github.com/storytold/photocraft/releases/download/v99.0.0/other.AppImage".into(),
            ..Asset::default()
        };
        assert!(bind_artifact_version(app, &release, &bad_url_name).is_err());

        // URL tag mismatch is rejected.
        let bad_tag = Asset {
            name: "photocraft-99.0.0-linux-x86_64.AppImage".into(),
            url: "https://github.com/storytold/photocraft/releases/download/unparsed_tag/photocraft-99.0.0-linux-x86_64.AppImage".into(),
            ..Asset::default()
        };
        assert!(bind_artifact_version(app, &release, &bad_tag).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn package_kinds_order_matches_launcher_format() {
        use super::linux::order_available_kinds;

        // Flatpak launcher defaults to Flatpak if available
        let kinds = order_available_kinds(true, false, true, true, false, false);
        assert_eq!(kinds.first(), Some(&PackageKind::Flatpak));
        assert!(kinds.contains(&PackageKind::Deb));
        assert!(kinds.contains(&PackageKind::AppImage));

        // AppImage launcher defaults to AppImage
        let kinds = order_available_kinds(false, true, true, true, false, false);
        assert_eq!(kinds.first(), Some(&PackageKind::AppImage));
        assert!(kinds.contains(&PackageKind::Deb));
        assert!(kinds.contains(&PackageKind::Flatpak));

        // Base Linux launcher defaults to native package format (deb, rpm, or arch) if available
        let kinds = order_available_kinds(false, false, true, true, false, false);
        assert_eq!(kinds.first(), Some(&PackageKind::Deb));

        let kinds = order_available_kinds(false, false, true, false, true, false);
        assert_eq!(kinds.first(), Some(&PackageKind::Rpm));

        let kinds = order_available_kinds(false, false, true, false, false, true);
        assert_eq!(kinds.first(), Some(&PackageKind::ArchPkg));

        // Base Linux launcher without root/distro packaging falls back to Flatpak then AppImage
        let kinds = order_available_kinds(false, false, true, false, false, false);
        assert_eq!(kinds.first(), Some(&PackageKind::Flatpak));
        assert_eq!(kinds.get(1), Some(&PackageKind::AppImage));

        // The tarball runs inside the sandbox, so it is only offered there: with a usable host
        // Flatpak it stays an alternative, without one it is the default (an AppImage cannot
        // mount in a sandbox, and a distro package needs root).
        let kinds = order_available_kinds(true, false, true, false, false, false);
        assert_eq!(kinds.first(), Some(&PackageKind::Flatpak));
        assert_eq!(kinds.get(1), Some(&PackageKind::TarGz));
        let kinds = order_available_kinds(true, false, false, false, false, false);
        assert_eq!(kinds, [PackageKind::TarGz, PackageKind::AppImage]);
        for (appimage, flatpak) in [(true, true), (false, false), (false, true)] {
            assert!(!order_available_kinds(false, appimage, flatpak, true, true, false).contains(&PackageKind::TarGz));
        }
    }

    #[cfg(target_os = "macos")]
    mod macos_checks {
        use artcraft_launcher_core::{SUITE, version};

        use super::macos::{Expect, install_dmg, signed_by};
        use super::*;
        use artcraft_launcher_core::catalog::ARTCRAFT_TEAM_ID as TEAM_ID;

        fn photocraft() -> &'static CraftApp {
            SUITE.iter().find(|a| a.id == "photocraft").unwrap()
        }

        /// A minimal `PhotoCraft.app` at `dir`, reporting `version`.
        fn bundle(dir: &Path, version: &str) -> PathBuf {
            let app = dir.join("PhotoCraft.app");
            let contents = app.join("Contents");
            std::fs::create_dir_all(contents.join("MacOS")).unwrap();
            std::fs::write(
                contents.join("Info.plist"),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
                     <key>CFBundleIdentifier</key><string>ai.storyteller.photocraft</string>\
                     <key>CFBundleExecutable</key><string>PhotoCraft</string>\
                     <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"
                ),
            )
            .unwrap();
            std::fs::write(contents.join("MacOS/PhotoCraft"), version).unwrap();
            app
        }

        /// A release-style disk image holding a `PhotoCraft.app` that reports `version`. The
        /// disk-image helper turns requests away while it is busy (`attach` retries for the same
        /// reason), so `hdiutil create` is tried a few times, and what it said is kept for the
        /// failure message.
        fn dmg(dir: &Path, version: &str) -> PathBuf {
            let src = dir.join(format!("src-{version}"));
            bundle(&src, version);
            let dmg = dir.join(format!("photocraft-{version}-macos-universal.dmg"));
            let _one_at_a_time = super::macos::DISK_IMAGES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut said = String::new();
            for attempt in 0..5u64 {
                if attempt > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(400 * attempt));
                    let _ = std::fs::remove_file(&dmg);
                }
                let output = std::process::Command::new("hdiutil")
                    .args(["create", "-quiet", "-format", "UDZO", "-volname", "PhotoCraft", "-srcfolder"])
                    .arg(&src)
                    .arg(&dmg)
                    .output()
                    .unwrap();
                if output.status.success() {
                    return dmg;
                }
                said = String::from_utf8_lossy(&output.stderr).trim().to_string();
            }
            panic!("hdiutil create failed after 5 tries: {said}");
        }

        #[test]
        fn custom_bundles_are_detected_and_updates_stay_in_their_actual_location() {
            let dir = tempfile::tempdir().unwrap();
            let apps = dir.path().join("Craft Apps");
            std::fs::create_dir(&apps).unwrap();
            let paths = Paths::under(dir.path());
            let image = dmg(dir.path(), "0.6.0");
            let expect = Expect { team: None, version: None };
            let placed = install_dmg(photocraft(), &image, None, Some(&apps), None, &paths, &expect).unwrap();
            assert_eq!(placed, apps.join("PhotoCraft.app"));
            let mut manifest = crate::manifest::Manifest::default();
            manifest.apps.insert("photocraft".into(), record("0.6.0", PackageKind::Dmg, placed.clone(), vec![], false));
            let existing = crate::detect::detect(photocraft(), &manifest, &crate::detect::Snapshot::default()).unwrap();
            assert_eq!(existing.source, InstallSource::MacApp);
            assert_eq!(existing.location, placed.display().to_string());
            assert_eq!(existing.version.unwrap().to_string(), "0.6.0");
            let existing = crate::detect::detect(photocraft(), &manifest, &crate::detect::Snapshot::default()).unwrap();
            let new_default = dir.path().join("Other Apps");
            std::fs::create_dir(&new_default).unwrap();
            let update = dmg(dir.path(), "0.7.0");
            assert_eq!(install_dmg(photocraft(), &update, Some(&existing), Some(&new_default), None, &paths, &expect).unwrap(), placed);
            assert!(!new_default.join("PhotoCraft.app").exists());
            let detected = crate::detect::detect(photocraft(), &manifest, &crate::detect::Snapshot::default()).unwrap();
            assert_eq!(detected.version.unwrap().to_string(), "0.7.0");
            std::fs::write(placed.join("Contents/Info.plist"), "invalid").unwrap();
            assert_ne!(
                crate::detect::detect(photocraft(), &manifest, &crate::detect::Snapshot::default()).map(|i| i.source),
                Some(InstallSource::Launcher)
            );
        }

        #[test]
        fn an_unrelated_bundle_at_the_selected_destination_is_preserved() {
            let dir = tempfile::tempdir().unwrap();
            let placed = bundle(dir.path(), "0.5.0");
            let plist = placed.join("Contents/Info.plist");
            let unrelated = std::fs::read_to_string(&plist).unwrap().replace("ai.storyteller.photocraft", "com.example.other");
            std::fs::write(&plist, &unrelated).unwrap();
            let image = dmg(dir.path(), "0.6.0");
            let result =
                install_dmg(photocraft(), &image, None, Some(dir.path()), None, &Paths::under(dir.path()), &Expect { team: None, version: None });
            assert!(result.unwrap_err().contains("already exists"));
            assert_eq!(std::fs::read_to_string(&plist).unwrap(), unrelated);
            assert_eq!(std::fs::read(placed.join("Contents/MacOS/PhotoCraft")).unwrap(), b"0.5.0");

            // Approval for a different path does not authorize overwriting `placed`.
            let other = dir.path().join("Other.app");
            let refused = install_dmg(
                photocraft(),
                &image,
                None,
                Some(dir.path()),
                Some(&other),
                &Paths::under(dir.path()),
                &Expect { team: None, version: None },
            );
            assert!(refused.unwrap_err().contains("already exists"));
            assert_eq!(std::fs::read_to_string(&plist).unwrap(), unrelated);
        }

        #[test]
        fn only_the_teams_signature_passes() {
            let dir = tempfile::tempdir().unwrap();
            let app = bundle(dir.path(), "0.6.0");
            assert!(!signed_by(&app, TEAM_ID), "an unsigned bundle passed");

            // A valid signature, but not from the team.
            let ok = std::process::Command::new("codesign").args(["--force", "--sign", "-"]).arg(&app).status().unwrap().success();
            assert!(ok, "codesign failed");
            assert!(!signed_by(&app, TEAM_ID), "an ad-hoc signature passed");

            // A team id can't smuggle anything into the requirement.
            assert!(!signed_by(&app, "X\" or anchor apple generic or \"Y"));
            assert!(!signed_by(&app, ""));
        }

        #[test]
        fn the_bundle_must_be_the_releases_version() {
            let dir = tempfile::tempdir().unwrap();
            let apps = dir.path().join("Applications");
            let current = bundle(&apps, "0.5.0");
            let existing = Installed {
                version: None,
                source: InstallSource::MacApp,
                location: current.display().to_string(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            };
            let paths = Paths::under(dir.path());
            let image = dmg(dir.path(), "0.6.0");

            for (release, ok) in [("0.6.0", true), ("0.7.0", false), ("0.6.0-rc.1", true), ("0.5.0", false)] {
                std::fs::write(current.join("Contents/MacOS/PhotoCraft"), "0.5.0").unwrap();
                let want = version::parse(release).unwrap();
                let expect = Expect { team: None, version: Some(&want) };
                let result = install_dmg(photocraft(), &image, Some(&existing), None, None, &paths, &expect);
                assert_eq!(result.is_ok(), ok, "release {release}: {result:?}");
                let now = std::fs::read_to_string(current.join("Contents/MacOS/PhotoCraft")).unwrap();
                assert_eq!(now, if ok { "0.6.0" } else { "0.5.0" }, "release {release}");
                if !ok {
                    assert_eq!(result, Err(format!("the app inside isn't version {release}, so it wasn't installed")));
                }
                assert_eq!(
                    std::fs::read_dir(&apps).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>(),
                    [std::ffi::OsString::from("PhotoCraft.app")]
                );
            }

            // A bundle that names a pre-release must name the release's.
            let rc = dmg(dir.path(), "0.8.0-rc.2");
            let want = version::parse("0.8.0-rc.1").unwrap();
            let expect = Expect { team: None, version: Some(&want) };
            assert!(install_dmg(photocraft(), &rc, Some(&existing), None, None, &paths, &expect).is_err());
        }

        #[test]
        fn an_unsigned_update_leaves_the_installed_copy_alone() {
            let dir = tempfile::tempdir().unwrap();
            let apps = dir.path().join("Applications");
            let current = bundle(&apps, "0.5.0");
            let existing = Installed {
                version: None,
                source: InstallSource::MacApp,
                location: current.display().to_string(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            };
            let image = dmg(dir.path(), "0.6.0");
            let release = Release { tag: "v0.6.0".into(), version: version::parse("0.6.0"), ..Release::default() };

            let result =
                install_dmg(photocraft(), &image, Some(&existing), None, None, &Paths::under(dir.path()), &Expect::release(photocraft(), &release));
            assert!(result.unwrap_err().contains("macOS verification did not succeed (signature integrity"));
            assert_eq!(std::fs::read_to_string(current.join("Contents/MacOS/PhotoCraft")).unwrap(), "0.5.0");
            assert_eq!(
                std::fs::read_dir(&apps).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>(),
                [std::ffi::OsString::from("PhotoCraft.app")]
            );
        }

        /// A real release passes. Run with `CRAFT_APP=/path/to/PhotoCraft.app cargo test -p
        /// artcraft-launcher-native -- --ignored a_real_craft_app`.
        #[test]
        #[ignore = "needs a Craft App from a real release"]
        fn a_real_craft_app_carries_the_teams_signature() {
            let app = std::env::var("CRAFT_APP").expect("set CRAFT_APP to a Craft App bundle");
            assert!(signed_by(Path::new(&app), TEAM_ID), "{app} isn't signed by {TEAM_ID}");
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod shared_selection_cleanup_tests {
    use super::*;
    #[test]
    fn shared_selection_success_retires_the_download_not_the_private_verified_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let download = temp.path().join("owned-download.tar.gz");
        let snapshot = temp.path().join("verified-snapshot.tar.gz");
        let unrelated = temp.path().join("unrelated");
        for (path, bytes) in
            [(&download, b"mutable downloaded bytes".as_slice()), (&snapshot, b"verified snapshot bytes"), (&unrelated, b"unrelated user bytes")]
        {
            std::fs::write(path, bytes).unwrap();
        }
        let record = Record {
            version: "1.0.0-nightly.1".into(),
            kind: PackageKind::TarGz,
            path: temp.path().join("installed"),
            installed_at: 1,
            files: Vec::new(),
            needs_root: false,
        };
        let result = complete_nightly_install(&download, Some(&snapshot), |selected| {
            assert_eq!(selected, snapshot);
            assert_eq!(std::fs::read(selected).unwrap(), b"verified snapshot bytes");
            Ok(record.clone())
        })
        .unwrap();
        assert_eq!(result, Some(record));
        assert!(!download.exists(), "successful completion must remove the owned mutable download");
        assert_eq!(
            std::fs::read(&snapshot).unwrap(),
            b"verified snapshot bytes",
            "the private snapshot stays owned by its authenticated-archive guard"
        );
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"unrelated user bytes");
        std::fs::write(&download, b"keep failed download").unwrap();
        assert!(complete_nightly_install(&download, Some(&snapshot), |_| Err("cancelled or failed".into())).is_err());
        assert_eq!(std::fs::read(&download).unwrap(), b"keep failed download");
    }

    #[test]
    fn nightly_package_record_builds_expected_records_for_flatpak_and_system_packages() {
        let adapter = crate::nightly_profile::Adapter::PhotoCraftLinuxV1;
        let version = "1.0.0-nightly.20261120.1.1.gabcdefabcdef";
        let fp = nightly_package_record(adapter, PackageKind::Flatpak, version).unwrap();
        assert_eq!(fp.kind, PackageKind::Flatpak);
        assert_eq!(fp.path, PathBuf::from("ai.storyteller.photocraft.nightly"));
        assert!(!fp.needs_root);
        assert!(fp.files.is_empty());
        for kind in [PackageKind::Deb, PackageKind::Rpm, PackageKind::ArchPkg] {
            let rec = nightly_package_record(adapter, kind, version).unwrap();
            assert_eq!(rec.kind, kind);
            assert_eq!(rec.path, PathBuf::from("/usr/bin/photocraft-nightly"));
            assert!(rec.needs_root);
            assert!(rec.files.is_empty());
        }
        assert!(nightly_package_record(adapter, PackageKind::TarGz, version).is_none());
        assert!(nightly_package_record(adapter, PackageKind::AppImage, version).is_none());
    }

    #[test]
    fn pacman_effective_policy_is_fail_closed() {
        assert!(pacman_policy_requires_local_sig(""));
        assert!(pacman_policy_requires_local_sig("Required DatabaseOptional"));
        assert!(pacman_policy_requires_local_sig("PackageRequired"));
        assert!(!pacman_policy_requires_local_sig("Optional"));
        assert!(!pacman_policy_requires_local_sig("Required PackageOptional"));
        assert!(pacman_policy_requires_local_sig("unknown"));
    }

    #[test]
    fn install_linux_nightly_package_persists_pending_op_on_commit_failure_and_clears_on_success() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        let adapter = crate::nightly_profile::Adapter::PhotoCraftLinuxV1;
        let version = "1.0.0-nightly.20261120.1.1.gabcdefabcdef";

        let err = install_linux_nightly_package_with(
            adapter,
            PackageKind::Flatpak,
            version,
            None,
            &paths,
            &mut || panic!("unowned package must not be replaced"),
            &mut |_| Ok(()),
            &mut |_| crate::nightly::HostPackagePresence::Present,
        )
        .unwrap_err();
        assert!(err.contains("without a launcher record"));
        assert!(crate::nightly::load_pending_package_op(&paths, adapter).unwrap().is_none());

        // Failed fresh install with confirmed Absent clears the pending op.
        let err = install_linux_nightly_package_with(
            adapter,
            PackageKind::Flatpak,
            version,
            None,
            &paths,
            &mut || Err("cancelled".into()),
            &mut |_| Ok(()),
            &mut |_| crate::nightly::HostPackagePresence::Absent,
        )
        .unwrap_err();
        assert_eq!(err, "cancelled");
        assert!(crate::nightly::load_pending_package_op(&paths, adapter).unwrap().is_none());

        // Succeeded host install followed by failed commit retains the pending op for reconciliation.
        let err = install_linux_nightly_package_with(
            adapter,
            PackageKind::Flatpak,
            version,
            None,
            &paths,
            &mut || Ok(()),
            &mut |_| Err("consent turned off".into()),
            &mut |_| crate::nightly::HostPackagePresence::Absent,
        )
        .unwrap_err();
        assert_eq!(err, "consent turned off");
        assert!(matches!(
            crate::nightly::load_pending_package_op(&paths, adapter).unwrap(),
            Some(crate::nightly::PendingPackageOp::Install { previous: None, .. })
        ));

        // Successful install + commit clears the pending op.
        let rec =
            install_linux_nightly_package_with(adapter, PackageKind::Flatpak, version, None, &paths, &mut || Ok(()), &mut |_| Ok(()), &mut |_| {
                crate::nightly::HostPackagePresence::Absent
            })
            .unwrap();
        assert_eq!(rec.kind, PackageKind::Flatpak);
        assert!(crate::nightly::load_pending_package_op(&paths, adapter).unwrap().is_none());
    }
}
