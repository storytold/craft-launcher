//! Installing, updating, removing and starting Craft Apps.
//!
//! Apps go where their platform keeps applications, installed the platform's own way:
//!
//! - macOS: the signed `.app` from the release DMG into `/Applications`.
//! - Windows: the release MSI (Windows Installer), for the current user into
//!   `%LOCALAPPDATA%\Programs\ArtCraft\<App>` by default. An update keeps the installed copy's folder
//!   and scope (per-machine copies stay in `C:\Program Files\ArtCraft\<App>`).
//! - Linux: PackageKit (`pkcon`) when the distro carries the app, otherwise `.deb` through apt on
//!   the Debian family, `.rpm` through dnf/zypper/rpm on the Fedora, Red Hat and SUSE families with the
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
use artcraft_launcher_core::protocol::{CANCELLED, INSTALL_CANCELLED, InstallLocations, JobPhase};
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
    /// A Windows Installer copy whose release isn't published any more: nothing can be put back
    /// if the downgrade fails, and the person agreed to go back anyway.
    WithoutWayBack,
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

/// The record of a found AppImage that another copy of the launcher installed, for a launcher with
/// no record of its own (`record`): each launcher copy, such as the Flatpak build and a host build,
/// keeps its own. Only with the evidence [`linux::adopt`] asks for is the copy updated as the
/// launcher's own, replaced and its menu entry moved; any other found copy is left as it is.
#[cfg(target_os = "linux")]
pub fn adopted_appimage(app: &CraftApp, existing: Option<&Installed>, record: Option<&Record>) -> Option<Record> {
    if record.is_some() {
        return None;
    }
    linux::adopt(app, existing)
}

/// No other platform finds a copy another launcher installed without its record.
#[cfg(not(target_os = "linux"))]
pub fn adopted_appimage(_app: &CraftApp, _existing: Option<&Installed>, _record: Option<&Record>) -> Option<Record> {
    None
}

/// Whether `downgrade` has a way back for this kind of install.
fn downgrade_is_safe(downgrade: Option<Downgrade<'_>>, kind: PackageKind, existing: Option<&Installed>, previous: Option<&Record>) -> bool {
    match downgrade {
        None => true,
        Some(Downgrade::Reinstall { .. } | Downgrade::WithoutWayBack) => {
            kind == PackageKind::Msi && existing.is_some_and(|inst| inst.source == InstallSource::Msi)
        }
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
    install_stable(app, (release, asset, kind), (existing, previous), job, commit, Some(&mut false))
}

/// An exact release choice cannot be satisfied by the distro's version.
pub(crate) fn install_stable(
    app: &CraftApp,
    (release, asset, kind): (&Release, &Asset, PackageKind),
    (existing, previous): (Option<&Installed>, Option<&Record>),
    job: &mut Job<'_>,
    commit: RecordCommit<'_>,
    distro: Option<&mut bool>,
) -> Result<Option<Record>, String> {
    install_at_with_profile(
        InstallRequest { app, release, asset, kind, existing, previous, signature: None, still_selected: None },
        job,
        commit,
        None,
        None,
        distro,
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
    install_at_with_profile(request, job, commit, Some(profile), Some(lease), None)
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
    distro: Option<&mut bool>,
) -> Result<Option<Record>, String> {
    #[cfg(not(target_os = "linux"))]
    let _ = distro;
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
    if let Some(inst) = existing
        && inst.source.launcher_can_update()
        && process::is_running(Path::new(&inst.location))
    {
        return Err(format!("{} is running. Quit it, then try again.", app.name));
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
    #[cfg(target_os = "linux")]
    if matches!(kind, PackageKind::Deb | PackageKind::Rpm) {
        if let Some(distro) = distro
            && linux::install_via_pkcon(app, existing, job, &mut batch).map_err(|e| if e == CANCELLED { INSTALL_CANCELLED.to_string() } else { e })?
        {
            *distro = true;
            return Ok(None);
        }
        if pkexec().is_none() {
            return Err("installing system-wide needs polkit (pkexec), which isn't installed".into());
        }
    }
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
            Some(Downgrade::KeepOldCopy | Downgrade::WithoutWayBack) | None => None,
        };
        // The checksum is kept for the installs that check the package again with more rights.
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
    // Past this point the install can't be interrupted halfway.
    (job.phase)(JobPhase::Installing);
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
                        &mut || {
                            linux::install_package(
                                kind,
                                &Checked::new(verified_file, &sha256)?,
                                installation,
                                previous.is_some_and(|p| p.version == version),
                                None,
                                job.stop,
                                &mut *job.phase,
                            )
                        },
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
            let installed = existing.and_then(|inst| inst.version.as_ref()).map(ToString::to_string).unwrap_or_default();
            let failure = match (&rollback, job.downgrade) {
                (Some((previous, previous_sha256, previous_version)), _) => windows::downgrade_msi(
                    app,
                    windows::Package { file: &file, sha256: &sha256, version: &version },
                    windows::Restore::Package(windows::Package { file: previous, sha256: previous_sha256, version: previous_version }),
                    destination.as_deref(),
                    msi_scope,
                    job.stop,
                    &mut *job.phase,
                ),
                (None, Some(Downgrade::WithoutWayBack)) => windows::downgrade_msi(
                    app,
                    windows::Package { file: &file, sha256: &sha256, version: &version },
                    windows::Restore::Nothing { installed: &installed },
                    destination.as_deref(),
                    msi_scope,
                    job.stop,
                    &mut *job.phase,
                ),
                (None, _) => windows::run_msi(
                    app,
                    windows::Package { file: &file, sha256: &sha256, version: &version },
                    destination.as_deref(),
                    msi_scope,
                    batch.take(),
                    job.stop,
                    &mut *job.phase,
                )
                .map_err(|error| Failure { error, put_back: None }),
            };
            // A failed downgrade that put the previous package back says which registration that
            // install made; nothing else may record it (see `Job::put_back`).
            if let Err(failed) = &failure {
                job.put_back = failed.put_back.clone();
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
                ),
                None => crate::portable::install(app, &file, &version, previous, job.paths, destination.as_deref(), job.replace, &mut accept),
            }
            .map(Some)
        }
        #[cfg(target_os = "linux")]
        PackageKind::Deb | PackageKind::Rpm | PackageKind::ArchPkg | PackageKind::Flatpak => Checked::new(&file, &sha256)
            .and_then(|download| {
                linux::install_package(
                    kind,
                    &download,
                    existing.and_then(|installed| installed.installation.as_deref()),
                    existing.is_some_and(|installed| installed.version.is_some() && installed.version == release.version),
                    batch.take(),
                    job.stop,
                    &mut *job.phase,
                )
            })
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
        PackageKind::FreeBsdPkg => freebsd::install_package(app, &file, &sha256, &version, previous).map(|()| None),
        #[cfg(target_os = "freebsd")]
        PackageKind::TarGz => Checked::new(&file, &sha256)
            .and_then(|download| freebsd::install_tree(app, &download, job.paths))
            .map(|(bin, files, root)| Some(record(&version, kind, bin, files, root))),
        #[cfg(target_os = "linux")]
        PackageKind::TarGz => linux::install_tree(app, &file, job.paths).map(|path| Some(record(&version, kind, path, Vec::new(), false))),
        other => Err(format!("{} isn't supported on this system", other.label())),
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
        Self::from_available(available_kinds())
    }

    // Only download routes are independent of the app and version track.
    pub(crate) fn for_download() -> Self {
        #[cfg(target_os = "linux")]
        return Self::from_available(linux::available_kinds_with(|| false));
        #[cfg(not(target_os = "linux"))]
        Self::now()
    }

    fn from_available(available: Vec<PackageKind>) -> Self {
        let can_pacman = available.contains(&PackageKind::ArchPkg) || can_pacman();
        Self { available, can_pacman }
    }

    pub(crate) fn for_install(app: &CraftApp, existing: Option<&Installed>, packagekit: bool) -> Self {
        #[cfg(target_os = "linux")]
        return Self::from_available(linux::available_kinds_with(|| packagekit && linux::can_resolve(app, existing)));
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (app, existing, packagekit);
            Self::now()
        }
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
    // Never overlay pkg-owned files with an unmanaged tarball on update.
    if existing.is_some_and(|i| i.source == InstallSource::FreeBsdPkg) {
        return available.iter().copied().filter(|k| *k == PackageKind::FreeBsdPkg).collect();
    }
    if available.contains(&PackageKind::FreeBsdPkg) {
        return available.to_vec();
    }
    if let Some(inst) = existing {
        let kind = match inst.source {
            InstallSource::Launcher => record.map(|r| r.kind),
            InstallSource::MacApp => Some(PackageKind::Dmg),
            InstallSource::Msi => Some(PackageKind::Msi),
            InstallSource::FreeBsdPkg => Some(PackageKind::FreeBsdPkg),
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
    return if pkexec().is_some() && Path::new(freebsd::PKG).is_file() {
        vec![PackageKind::FreeBsdPkg, PackageKind::TarGz]
    } else {
        vec![PackageKind::TarGz]
    };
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
        Some(Downgrade::KeepOldCopy | Downgrade::WithoutWayBack) | None => true,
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

/// A downloaded file and the SHA-256 it was checked against.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[derive(Clone, Debug)]
pub struct Checked {
    /// Where the download is.
    pub file: PathBuf,
    /// The published SHA-256, as 64 hexadecimal digits.
    pub sha256: String,
    /// The file's size in bytes after the check: the most that a root step copies of it.
    pub size: u64,
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl Checked {
    /// `file`, which was checked against `sha256`.
    fn new(file: &Path, sha256: &str) -> Result<Self, String> {
        let size = std::fs::metadata(file).map_err(|e| format!("couldn't read {} ({e})", file.display()))?.len();
        Ok(Self { file: file.to_path_buf(), sha256: sha256.to_string(), size })
    }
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
    job.http.download(&asset.url, &dest, asset.size, &sha, job.stop, &mut |t| match t {
        Transfer::Bytes { done, total } => phase(JobPhase::Downloading { done, total }),
        Transfer::Reconnecting { done, total } => phase(JobPhase::Reconnecting { done, total }),
    })?;
    (job.phase)(JobPhase::Verifying);
    Ok((dest, sha))
}

/// Fetches `asset` of `release` for a job that is not an install (moving a Windows Installer
/// copy): the same binding of file to release, the same turn in the download line and the same
/// checksum check as an install. Returns the checked file.
#[cfg(windows)]
pub(crate) fn fetch_package(app: &CraftApp, release: &Release, asset: &Asset, job: &mut Job<'_>) -> Result<PathBuf, String> {
    bind_artifact_version(app, release, asset)?;
    let _turn = download_turn(app, asset, job)?;
    download(release, asset, job).map(|(file, _)| file)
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
    let _ = (record, stop, &phase, paths);
    let path = PathBuf::from(&installed.location);
    if let Some(msg) = managed_elsewhere(app, installed, true) {
        return Err(msg);
    }
    if matches!(
        installed.source,
        InstallSource::MacApp | InstallSource::Msi | InstallSource::AppImage | InstallSource::Launcher | InstallSource::FreeBsdPkg
    ) && process::is_running(&path)
    {
        return Err(format!("{} is running. Quit it, then try again.", app.name));
    }
    match installed.source {
        #[cfg(windows)]
        InstallSource::Launcher if record.is_some_and(|r| r.kind == PackageKind::PortableZip) => {
            crate::portable::remove(app, record.ok_or("the launcher has no record of these files")?)
        }
        #[cfg(windows)]
        InstallSource::Msi => windows::uninstall_msi(app, stop, phase),
        #[cfg(target_os = "macos")]
        InstallSource::MacApp | InstallSource::Launcher => macos::move_to_trash(&path),
        #[cfg(target_os = "linux")]
        InstallSource::Deb | InstallSource::Rpm | InstallSource::Pacman | InstallSource::Flatpak => {
            linux::remove_package(app, installed, None, stop, phase)
        }
        #[cfg(target_os = "freebsd")]
        InstallSource::FreeBsdPkg => freebsd::remove_package(app),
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

/// Whether the AppImage at `path` is the launcher's to remove. AppImages found elsewhere (Gear
/// Lever's ~/AppImages, ~/.local/bin) are the user's own: only the launcher's folder or a copy the
/// launcher recorded installing is.
#[cfg(target_os = "linux")]
pub(crate) fn owns_appimage(path: &Path, record: Option<&Record>) -> bool {
    path.parent().is_some_and(|dir| crate::detect::linux::appimage_dir().is_some_and(|own| own == dir)) || record.is_some_and(|r| r.path == path)
}

/// Deletes an AppImage, the menu entry and icon the launcher wrote for it, and the menu entry
/// the app may have written for itself on first run.
#[cfg(target_os = "linux")]
fn remove_appimage(app: &CraftApp, path: &Path, record: Option<&Record>) -> Result<(), String> {
    if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("AppImage")) || !path.is_file() {
        return Err(format!("{} isn't an AppImage, so it was left alone", path.display()));
    }
    if !owns_appimage(path, record) {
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
                    cmd.args(crate::agents::flatpak_workspace_arg(app));
                }
                Err(message) => notice = Some(message),
            }
            // The id detection found it under, which may be one of the app's older ones.
            cmd.arg(installed.package.clone().unwrap_or_else(|| app.bundle_id()));
            // After the app's id: flags before it would go to `flatpak run` itself.
            cmd.args(args);
            process::spawn_app(cmd, None)
        }
        // `open` starts the app through Launch Services, which gives it the user's real home, so
        // it finds the file at its default path. Only SYSTEM_VERSION_COMPAT is handed over, as
        // `open --env` (#2319); the version-choice environment is not.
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
            process::spawn_app(cmd, Some(process::LibraryProbe::Local(path)))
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
    run_as_root_with_input(args, std::process::Stdio::inherit())
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn run_as_root_with_input(args: &[&std::ffi::OsStr], input: std::process::Stdio) -> Result<(), String> {
    let args = with_absolute_program(&SYSTEM_BIN_DIRS, args)?;
    let pkexec = pkexec().ok_or("installing system-wide needs polkit (pkexec), which isn't installed")?;
    let status = process::command(pkexec).args(&args).stdin(input).status().map_err(|e| format!("couldn't ask for permission ({e})"))?;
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
        Some(root_step::CHANGED) => Err("a download changed after it was checked, so nothing was installed".into()),
        Some(root_step::NOT_COPIED) => Err("a download couldn't be copied into /var/tmp to install it, so nothing was installed".into()),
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

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use artcraft_launcher_core::distro;
    use artcraft_launcher_core::protocol::CANCELLED;

    use super::{
        Checked, CraftApp, INSTALLER, InstallSource, Installed, JobPhase, PackageKind, Path, PathBuf, Paths, Record, SHARED_CALL, SYSTEM_BIN_DIRS,
        Stop, cancelled, find_in, pkexec, process, root_step, run_as_root, swap_into_place, tree, turn, with_absolute_program,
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
        /// The folders the package tools come from.
        pub dirs: &'a [&'a str],
    }

    const SYSTEM: Root<'static> = Root { queue: &INSTALLER, run: &run_as_root, dirs: &SYSTEM_BIN_DIRS };

    /// PackageKit authenticates its transactions through polkit itself, so there is no
    /// `pkexec` to prepend and nothing here but the queue that keeps one installer call at a
    /// time.
    const PKCON: Root<'static> = Root { queue: &INSTALLER, run: &run_pkcon, dirs: &SYSTEM_BIN_DIRS };
    // Like CANCELLED, this queue result must reach every batched caller verbatim.
    const PKCON_UNAVAILABLE: &str = "PackageKit is unavailable";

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

    /// Runs `command` as root on checked copies of `targets` that only root can change (see
    /// [`root_step`]).
    fn run_on_copies(root: &Root<'_>, command: &[&OsStr], targets: &[OsString]) -> Result<(), String> {
        let args = root_step::with_checked_copies(&with_absolute_program(root.dirs, command)?, targets);
        let args: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
        (root.run)(&args)
    }

    /// Runs `command copy` as root, where `copy` is a checked copy of `download`. Jobs waiting for
    /// the same command go into one call (`apt-get install a.deb b.deb`), so the password is asked
    /// for once; a job with a `batch` also waits for the rest of that batch first, so the call
    /// covers all of them.
    fn install_as_root(
        root: &Root<'_>,
        command: &[&str],
        download: &Checked,
        batch: Option<crate::queue::Gather>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), String> {
        let command = command.iter().map(OsString::from).collect();
        let target = root_step::target(download);
        root.queue.batched_when(batch, command, target, &cancelled(stop), &mut turn(phase, JobPhase::Installing), &|command, targets| {
            let command: Vec<&OsStr> = command.iter().map(OsString::as_os_str).collect();
            let outcome = shared_outcome(run_on_copies(root, &command, targets), targets.len());
            vec![outcome; targets.len()]
        })
    }

    /// [`install_as_root`] in its own queue turn (not batched with other waiting jobs).
    /// Used for `dnf reinstall`: DNF 4 exits 0 when one RPM in a multi-package reinstall succeeds
    /// and another has no match, which would report false success for the skipped package.
    pub(super) fn install_as_root_alone(
        root: &Root<'_>,
        command: &[&str],
        download: &Checked,
        batch: Option<crate::queue::Gather>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), String> {
        if let Some(gather) = batch {
            gather.leave();
        }
        let command: Vec<&OsStr> = command.iter().map(OsStr::new).collect();
        let install = || run_on_copies(root, &command, &[root_step::target(download)]);
        root.queue.alone(&cancelled(stop), &mut turn(phase, JobPhase::Installing), install).unwrap_or_else(|| Err(CANCELLED.into()))
    }

    /// Parses one `rpm --queryformat "%{NAME}\t%{EPOCH}\t%{VERSION}\t%{RELEASE}\t%{ARCH}\n"` line
    /// into `(name, full_line)`.
    pub(super) fn parse_rpm_identity(output: &str) -> Option<(&str, &str)> {
        let line = output.lines().map(str::trim).find(|l| !l.is_empty())?;
        let mut parts = line.split('\t');
        let name = parts.next().filter(|s| !s.is_empty())?;
        if parts.count() != 4 {
            return None;
        }
        Some((name, line))
    }

    /// Whether the downloaded RPM's full `(name, epoch, version, release, arch)` matches one of
    /// the installed RPM database lines for that package.
    pub(super) fn rpm_identity_matches(file_output: &str, installed_output: &str) -> bool {
        let Some((_, expected)) = parse_rpm_identity(file_output) else { return false };
        installed_output.lines().any(|line| line.trim() == expected)
    }

    /// Whether the downloaded `.rpm` has the exact same `(name, epoch, version, release, arch)` as
    /// an installed RPM. DNF 4's `reinstall` rejects an RPM whose release or architecture differs
    /// (e.g. `1.0.0-2` over `1.0.0-1`), whereas `dnf install` upgrades it cleanly.
    fn rpm_file_matches_installed(file: &Path) -> Result<bool, String> {
        const FMT: &str = "%{NAME}\t%{EPOCH}\t%{VERSION}\t%{RELEASE}\t%{ARCH}\n";
        let mut query = process::command("rpm");
        query.env("LC_ALL", "C").args(["-qp", "--nosignature", "--queryformat", FMT, "--"]).arg(file);
        let file_out = process::run_command(query, "rpm", std::time::Duration::from_secs(5))?;
        let (name, _) = parse_rpm_identity(&file_out).ok_or("RPM returned an invalid downloaded package identity")?;
        let mut query = process::command("rpm");
        query.env("LC_ALL", "C").args(["-q", "--queryformat", FMT, "--", name]);
        let installed = process::run_command_with_output(query, "rpm", std::time::Duration::from_secs(5))?;
        rpm_query_matches(&file_out, name, installed)
    }

    fn rpm_query_matches(file_out: &str, name: &str, installed: process::RunOutput) -> Result<bool, String> {
        if installed.success && installed.stdout.lines().any(|line| !line.trim().is_empty()) {
            if installed.stdout.lines().filter(|line| !line.trim().is_empty()).all(|line| parse_rpm_identity(line).is_some()) {
                return Ok(rpm_identity_matches(file_out, &installed.stdout));
            }
        } else if installed.code == Some(1) {
            let missing = format!("package {name} is not installed");
            let stdout = installed.stdout.trim();
            let stderr = installed.stderr.trim();
            if (stdout == missing && stderr.is_empty()) || (stderr == missing && stdout.is_empty()) {
                return Ok(false);
            }
        }
        Err(format!("couldn't inspect installed RPM {name} ({})", installed.status))
    }

    #[cfg(test)]
    #[test]
    fn rpm_query_failure_is_not_treated_as_an_absent_package() {
        let identity = "photocraft\t0\t1.0.0\t1\tx86_64";
        assert_eq!(rpm_query_matches(identity, "photocraft", process::RunOutput::success(identity)), Ok(true));
        assert_eq!(rpm_query_matches(identity, "photocraft", process::RunOutput::success(identity.replace("1.0.0", "0.9.0"))), Ok(false));
        assert_eq!(rpm_query_matches(identity, "photocraft", process::RunOutput::exit(1, "package photocraft is not installed", "")), Ok(false));
        assert!(
            rpm_query_matches(identity, "photocraft", process::RunOutput::exit(1, "package photocraft is not installed", "cannot read rpmdb"))
                .is_err()
        );
        assert!(rpm_query_matches(identity, "photocraft", process::RunOutput::success("")).is_err());
    }

    /// What one call's result means for each of the `count` apps it handled: a failure can't be
    /// pinned on one of them, and trying each again by itself would ask for the password each time.
    pub fn shared_outcome(result: Result<(), String>, count: usize) -> Result<(), String> {
        match result {
            Err(e) if count > 1 && e != CANCELLED && e != PKCON_UNAVAILABLE => Err(format!("{e} while handling {count} {SHARED_CALL}")),
            other => other,
        }
    }

    /// The command that installs, upgrades, or reinstalls a downloaded system package.
    pub fn install_command(kind: PackageKind, reinstall: bool) -> Option<&'static [&'static str]> {
        install_command_with(kind, reinstall, |tool| system_tool(tool).is_some())
    }

    pub(super) fn install_command_with(kind: PackageKind, reinstall: bool, has_tool: impl Fn(&str) -> bool) -> Option<&'static [&'static str]> {
        match kind {
            // apt resolves dependencies and records the package like any other; `--reinstall`
            // installs when absent, upgrades/downgrades when versions differ, and restores files
            // when reinstalling the same version.
            PackageKind::Deb => Some(&["apt-get", "-o", APT_WAITS, "install", "-y", "--allow-downgrades", "--reinstall"]),
            PackageKind::Rpm if has_tool("dnf") => Some(if reinstall { &["dnf", "reinstall", "-y"] } else { &["dnf", "install", "-y"] }),
            PackageKind::Rpm if has_tool("zypper") => Some(&["zypper", "--non-interactive", "install", "--allow-unsigned-rpm", "--force"]),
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
        available_kinds_with(|| true)
    }

    pub(super) fn available_kinds_with(packagekit: impl FnOnce() -> bool) -> Vec<PackageKind> {
        let flatpak = process::is_flatpak_available();
        let is_flatpak = process::in_sandbox();
        let is_appimage = std::env::var_os("APPIMAGE").is_some();
        // The downloaded fallback still needs pkexec.
        let root = pkexec().is_some();
        let os = ["/etc/os-release", "/usr/lib/os-release"].iter().find_map(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let native = distro::native_package(&distro::parse_os_release(&os));
        // An ostree system can't take .deb or .rpm installs, whatever os-release says.
        let mutable = !immutable_ostree();
        let root = root && mutable;
        let system = matches!(native, Some(PackageKind::Deb | PackageKind::Rpm)) && can_install_system(mutable, root, pkcon_available(), packagekit);
        let can_deb = system && native == Some(PackageKind::Deb) && system_tool("apt-get").is_some() && system_tool("dpkg").is_some();
        let can_rpm = system && native == Some(PackageKind::Rpm) && system_tool("rpm").is_some();
        let can_arch = root
            && native == Some(PackageKind::ArchPkg)
            && system_tool("pacman").is_some()
            && crate::detect::linux::has_pacman_db()
            && !super::pacman_requires_local_sig();
        order_available_kinds(is_flatpak, is_appimage, flatpak, can_deb, can_rpm, can_arch)
    }

    pub(super) fn can_install_system(mutable: bool, root: bool, pkcon: bool, packagekit: impl FnOnce() -> bool) -> bool {
        mutable && (root || (pkcon && packagekit()))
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

    /// Installs (or upgrades/reinstalls) a downloaded package with the system's own tools. A .deb,
    /// .rpm or Arch package is copied and checked again as root (see [`root_step`]).
    pub fn install_package(
        kind: PackageKind,
        download: &Checked,
        installation: Option<&str>,
        reinstall: bool,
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
        install_package_mode_via(&SYSTEM, PackageInstall { kind, download, installation, reinstall }, batch, stop, phase)
    }

    struct PackageInstall<'a> {
        kind: PackageKind,
        download: &'a Checked,
        installation: Option<&'a str>,
        reinstall: bool,
    }

    #[cfg(test)]
    pub fn install_package_via(
        root: &Root<'_>,
        kind: PackageKind,
        download: &Checked,
        installation: Option<&str>,
        batch: Option<crate::queue::Gather>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), String> {
        install_package_mode_via(root, PackageInstall { kind, download, installation, reinstall: false }, batch, stop, phase)
    }

    fn install_package_mode_via(
        root: &Root<'_>,
        req: PackageInstall<'_>,
        batch: Option<crate::queue::Gather>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), String> {
        let PackageInstall { kind, download, installation, reinstall } = req;
        let file = &download.file;
        let effective_reinstall = if kind == PackageKind::Rpm && reinstall && system_tool("dnf").is_some() {
            match rpm_file_matches_installed(file) {
                Ok(matches) => matches,
                Err(error) => {
                    if let Some(gather) = batch {
                        gather.leave();
                    }
                    return Err(format!("Couldn't check the RPM for reinstall: {error}"));
                }
            }
        } else {
            reinstall
        };
        if let Some(command) = install_command(kind, effective_reinstall) {
            if command.starts_with(&["dnf", "reinstall"]) {
                return install_as_root_alone(root, command, download, batch, stop, phase);
            }
            return install_as_root(root, command, download, batch, stop, phase);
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
                        .arg(file)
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

    /// What PackageKit does about this install.
    pub(crate) enum PkconPlan {
        /// The distro offers the installed package.
        Upgrade(String),
        /// The distro carries the app: install its package.
        Install(String),
        /// PackageKit has nothing to do with this app: download the release's file instead.
        Download,
    }

    /// Choose from the raw `pkcon resolve` output, keeping package state for updates.
    pub(crate) fn pkcon_plan(pkcon: bool, existing: Option<&Installed>, output: Option<String>, app: &CraftApp) -> PkconPlan {
        let Some(out) = output.filter(|_| pkcon) else {
            return PkconPlan::Download;
        };
        match existing {
            // A local file install also appears in resolve, even without a repository.
            Some(inst) if matches!(inst.source, InstallSource::Deb | InstallSource::Rpm) => {
                catalog_package(app, inst).filter(|name| available(&out, name)).map(PkconPlan::Upgrade).unwrap_or(PkconPlan::Download)
            }
            // Anything else already installed (an AppImage, a Flatpak) is updated in place by
            // the flow below: a distro package next to it would be a second copy, and detection
            // keeps reporting the old one first.
            Some(_) => PkconPlan::Download,
            None => resolved_name(&out, &pkcon_names(app)).map(|name| PkconPlan::Install(name.into())).unwrap_or(PkconPlan::Download),
        }
    }

    /// Whether PackageKit's console client is there. It talks to the daemon over D-Bus, which
    /// does the polkit authentication of whatever it's asked.
    fn pkcon_available() -> bool {
        system_tool("pkcon").is_some()
    }

    pub(super) fn can_resolve(app: &CraftApp, existing: Option<&Installed>) -> bool {
        if existing.is_some_and(|inst| !matches!(inst.source, InstallSource::Deb | InstallSource::Rpm)) {
            return false;
        }
        !matches!(pkcon_plan(true, existing, resolve(app), app), PkconPlan::Download)
    }

    /// Installs or upgrades `app` through PackageKit. `Ok(false)`: no PackageKit here, or it
    /// neither carries the app nor holds a package of it, so the caller downloads the release's
    /// own file and installs that instead.
    pub(super) fn install_via_pkcon(
        app: &CraftApp,
        existing: Option<&Installed>,
        job: &mut super::Job<'_>,
        batch: &mut super::BatchPlace,
    ) -> Result<bool, String> {
        let stop = job.stop;
        if !pkcon_available() {
            return Ok(false);
        }
        if cancelled(stop)() {
            return Err(CANCELLED.into());
        }
        // A copy the package managers report (Deb/Rpm) still needs the lookup: when the
        // distro carries no package for the app — a file install on a repo-less distro, or a
        // dropped package — `pkcon update` can only no-op, so the download flow below has to
        // deliver the release instead of a false success. Other installed copies update in
        // place below and never need PackageKit: resolving for them only burns D-Bus latency.
        let system = matches!(existing, Some(inst) if matches!(inst.source, InstallSource::Deb | InstallSource::Rpm));
        let resolved = if existing.is_none() || system { resolve(app) } else { None };
        if cancelled(stop)() {
            return Err(CANCELLED.into());
        }
        let (command, name) = match pkcon_plan(true, existing, resolved, app) {
            PkconPlan::Upgrade(name) => (vec!["-y", "update"], name),
            PkconPlan::Install(name) => (vec!["-y", "install"], name),
            PkconPlan::Download => return Ok(false),
        };
        log::info!("{}: PackageKit {} {}", app.name, command.join(" "), name);
        // Other batch members may need the download slot before the shared prompt.
        drop(job.place.take());
        (job.phase)(JobPhase::Installing);
        let result = as_root(&PKCON, &command, OsStr::new(&name), batch.take(), stop, job.phase, JobPhase::Installing);
        pkcon_installed(result, || pkexec().is_some(), cancelled(stop))
    }

    pub(super) fn pkcon_installed(
        result: Result<(), String>,
        download: impl FnOnce() -> bool,
        cancelled: impl FnOnce() -> bool,
    ) -> Result<bool, String> {
        match result {
            Err(e) if e == PKCON_UNAVAILABLE && cancelled() => Err(CANCELLED.into()),
            Err(e) if e == PKCON_UNAVAILABLE && download() => Ok(false),
            other => other.map(|()| true),
        }
    }

    /// Keep the state column in English so updates can distinguish repository rows.
    fn resolve(app: &CraftApp) -> Option<String> {
        let names = pkcon_names(app);
        if names.is_empty() {
            return None;
        }
        let pkcon = system_tool("pkcon")?;
        let mut cmd = process::command(&pkcon);
        cmd.env("LC_ALL", "C").arg("resolve").args(&names);
        // A miss and a dead daemon look the same to the caller (both fall back to the
        // download); the reason only goes to the log so an operator can tell a distro
        // without the app from a PackageKit that never answered.
        match process::run_command(cmd, pkcon.to_str()?, Duration::from_secs(30)) {
            Ok(out) => Some(out),
            Err(e) => {
                log::debug!("{}: pkcon resolve missed ({e})", app.name);
                None
            }
        }
    }

    /// The names a distro package of `app` may carry. The Debian and RPM families use the same
    /// set, and PackageKit resolves either.
    fn pkcon_names(app: &CraftApp) -> Vec<String> {
        CraftApp::by_id(app.id).map(|app| crate::packages::candidate_names(app, InstallSource::Deb)).unwrap_or_default()
    }

    fn catalog_package(app: &CraftApp, installed: &Installed) -> Option<String> {
        let package = installed.package.as_deref().unwrap_or(app.id);
        pkcon_names(app).into_iter().find(|name| name == package)
    }

    fn available(out: &str, name: &str) -> bool {
        out.lines().any(|line| {
            let mut words = line.split_whitespace();
            words.next().is_some_and(|state| state.eq_ignore_ascii_case("available")) && words.next().is_some_and(|word| is_package_name(word, name))
        })
    }

    /// The first of `names` `pkcon resolve` printed a package for. Its lines carry a state word,
    /// then the package as `name-version.arch`, then where it's from;
    /// only the first two columns can name a package, so a summary mentioning one of the names
    /// never passes for it.
    pub(crate) fn resolved_name<'a>(out: &str, names: &'a [String]) -> Option<&'a str> {
        names.iter().find(|name| out.lines().any(|line| line.split_whitespace().take(2).any(|word| is_package_name(word, name)))).map(String::as_str)
    }

    /// Whether `word` is a package printed as `name-version.arch` (or bare, for a client that
    /// puts the version in its own column). A `-suffix` only counts when a version follows it:
    /// `photocraft-data-1.0` is a sibling package, not this app, and matching it would install
    /// the wrong thing (or fail loudly) instead of falling back to the download.
    fn is_package_name(word: &str, name: &str) -> bool {
        !name.is_empty()
            && word.strip_prefix(name).is_some_and(|rest| {
                rest.is_empty()
                    || rest.starts_with('.')
                    || rest.strip_prefix('-').is_some_and(|v| v.chars().next().is_some_and(|c| c.is_ascii_digit()))
            })
    }

    /// Runs `pkcon` with the arguments of one installer call, which `as_root` may have shared
    /// with other apps so the password is asked for once. PackageKit authenticates the
    /// transaction itself, so nothing wraps this in `pkexec`.
    fn run_pkcon(args: &[&OsStr]) -> Result<(), String> {
        pkcon_queue_result(try_pkcon(args))
    }

    pub(super) fn pkcon_queue_result(result: Result<bool, String>) -> Result<(), String> {
        if result? { Ok(()) } else { Err(PKCON_UNAVAILABLE.into()) }
    }

    /// Only `Ok(false)` permits a native removal. Once spawned, even a wait error is ambiguous.
    fn try_pkcon(args: &[&OsStr]) -> Result<bool, String> {
        use std::process::Stdio;

        let Some(pkcon) = system_tool("pkcon") else { return Ok(false) };
        let child = process::command(pkcon).env("LC_ALL", "C").args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        finish_pkcon(args, child)
    }

    pub(super) fn finish_pkcon(args: &[&OsStr], child: std::io::Result<std::process::Child>) -> Result<bool, String> {
        let child = match child {
            Ok(child) => child,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(format!("couldn't start PackageKit ({e})")),
        };
        let output = child.wait_with_output().map_err(|e| format!("couldn't wait for PackageKit ({e})"))?;
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        pkcon_completed(args, output.status.code(), &text)
    }

    // pkcon(1): setup can also fail on proxy settings. Require the entire startup diagnostic.
    fn daemon_unavailable(out: &str) -> bool {
        let Some(reason) = out.trim().strip_prefix("Failed to contact PackageKit: ") else { return false };
        if matches!(reason, "Could not connect: No such file or directory" | "Could not connect: Connection refused") {
            return true;
        }
        let activation = reason.strip_prefix("Error calling StartServiceByName for org.freedesktop.PackageKit: ");
        let reason = activation.unwrap_or(reason);
        let unit = reason.strip_prefix("GDBus.Error:org.freedesktop.systemd1.UnitMasked: ").unwrap_or(reason);
        if matches!(unit, "Unit packagekit.service is masked" | "Unit packagekit.service is masked.") {
            return true;
        }
        if activation == Some("GDBus.Error:org.freedesktop.DBus.Error.Spawn.ExecFailed: Cannot launch daemon, file not found or permissions invalid")
        {
            return true;
        }
        let reason = reason.strip_prefix("GDBus.Error:org.freedesktop.DBus.Error.ServiceUnknown: ").unwrap_or(reason);
        reason == "The name org.freedesktop.PackageKit was not provided by any .service files"
    }

    pub(super) fn pkcon_completed(args: &[&OsStr], code: Option<i32>, out: &str) -> Result<bool, String> {
        if matches!(code, Some(1 | 6)) && daemon_unavailable(out) {
            return Ok(false);
        }
        pkcon_outcome(code, out)?;
        let [_, action, targets @ ..] = args else { return Err("Missing PackageKit command".into()) };
        if code == Some(5) && *action == "remove" {
            return Err("PackageKit did not remove the package".into());
        }
        // pkcon_outcome validated the entire frame. An empty update has no per-package rows.
        if code == Some(5) && *action == "update" && out.trim_end().ends_with(NO_UPDATES) {
            return Ok(true);
        }
        // A shared exit status cannot vouch for a target absent from the result rows.
        if targets.len() > 1 {
            let results = out.lines().skip_while(|line| line.trim() != "Results:").skip(1);
            for target in targets {
                let name = target.to_string_lossy();
                let found = results.clone().any(|line| {
                    let mut fields = line.split_whitespace();
                    let Some(state) = fields.next() else { return false };
                    let done = match action.to_str() {
                        Some("remove") => state.eq_ignore_ascii_case("removed"),
                        Some("update") => state.eq_ignore_ascii_case("updated") || state.eq_ignore_ascii_case("installed"),
                        _ => state.eq_ignore_ascii_case("installed"),
                    };
                    let Some(word) = fields.next() else { return false };
                    done && word.strip_prefix(name.as_ref()).is_some_and(|suffix| {
                        suffix.is_empty() || suffix.strip_prefix('-').is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()))
                    })
                });
                if !found {
                    return Err(format!("PackageKit did not confirm {name}"));
                }
            }
        }
        Ok(true)
    }

    /// Exit 5 also covers unavailable repositories. Accept only explicit C-locale no-ops.
    pub(crate) fn pkcon_outcome(code: Option<i32>, out: &str) -> Result<(), String> {
        // A dismissed password prompt is a cancellation, like pkexec's 126 and 127.
        if out.contains("not-authorized") {
            return Err(CANCELLED.into());
        }
        // Resolving can skip a target and still exit zero for the remaining packages.
        if let Some(line) = out
            .lines()
            .find(|line| line.contains("Package not found:") || line.contains("The transaction failed:") || line.contains("Command failed:"))
            && code == Some(0)
        {
            return Err(format!("PackageKit: {}", pkcon_reason(line)));
        }
        match code {
            Some(0) => Ok(()),
            Some(5) if pkcon_noop(out) => Ok(()),
            Some(c) => {
                let reason = pkcon_reason(out);
                if reason.is_empty() {
                    Err(format!("PackageKit stopped with error {c}"))
                } else {
                    Err(format!("PackageKit stopped with error {c}: {reason}"))
                }
            }
            None => Err("the system installer was interrupted".into()),
        }
    }

    const NO_UPDATES: &str = "There are no packages to update.";

    fn pkcon_noop(out: &str) -> bool {
        let mut lines = out.lines().map(str::trim).filter(|line| !line.is_empty()).peekable();
        while let Some(status) = lines.peek().and_then(|line| line.strip_prefix("Status:")) {
            if !matches!(
                status.trim(),
                "Waiting"
                    | "Waiting in queue"
                    | "Waiting for authentication"
                    | "Waiting for package manager lock"
                    | "Starting"
                    | "Setup"
                    | "Running"
                    | "Loading cache"
                    | "Querying"
                    | "Getting updates"
                    | "Resolving dependencies"
                    | "Testing changes"
                    | "Downloading packages"
                    | "Installing packages"
                    | "Updating packages"
                    | "Finished"
            ) {
                return false;
            }
            lines.next();
        }
        lines.next_if_eq(&"Results:");
        matches!(lines.next(), Some(NO_UPDATES | "The package is already installed.")) && lines.next().is_none()
    }

    /// `pkcon`'s last line, which is where its failures put the reason. A long one would take
    /// the message over.
    fn pkcon_reason(out: &str) -> String {
        out.lines().map(str::trim).rev().find(|line| !line.is_empty()).unwrap_or_default().chars().take(120).collect()
    }

    pub(super) fn removal_package(app: &CraftApp, installed: &Installed, nightly: Option<crate::nightly_profile::Adapter>) -> Option<String> {
        let Some(adapter) = nightly else {
            return catalog_package(app, installed);
        };
        let kind = match installed.source {
            InstallSource::Deb => PackageKind::Deb,
            InstallSource::Rpm => PackageKind::Rpm,
            _ => return None,
        };
        let package = adapter.linux_system_package(kind);
        (adapter.app() == app.id && installed.package.as_ref() == Some(&package)).then_some(package)
    }

    pub(crate) fn remove_package(
        app: &CraftApp,
        installed: &Installed,
        nightly: Option<crate::nightly_profile::Adapter>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), String> {
        if matches!(installed.source, InstallSource::Deb | InstallSource::Rpm) {
            let package = removal_package(app, installed, nightly).ok_or("The installed package does not match the app catalog.")?;
            // Batch by native command so a fallback never mixes Debian and RPM targets.
            let command: &[&str] = match installed.source {
                InstallSource::Deb if system_tool("apt-get").is_some() => &["apt-get", "-o", APT_WAITS, "remove", "-y"],
                InstallSource::Deb => &["dpkg", "-r"],
                _ if system_tool("dnf").is_some() => &["dnf", "remove", "-y"],
                _ => &["rpm", "-e"],
            };
            let run = |args: &[&OsStr]| {
                let mut pkcon = vec![OsStr::new("-y"), OsStr::new("remove")];
                pkcon.extend_from_slice(&args[command.len()..]);
                if try_pkcon(&pkcon)? { Ok(()) } else { run_as_root(args) }
            };
            let root = Root { queue: &INSTALLER, run: &run, dirs: &SYSTEM_BIN_DIRS };
            return as_root(&root, command, OsStr::new(&package), None, stop, phase, JobPhase::Removing);
        }
        let mut remove = |command: &[&str], package: &str| as_root(&SYSTEM, command, OsStr::new(package), None, stop, phase, JobPhase::Removing);
        let package = installed.package.as_deref().unwrap_or(app.id);
        match installed.source {
            // The package detected (photocraft, photocraft-bin or photocraft-git).
            InstallSource::Pacman => remove(&["pacman", "-R", "--noconfirm"], package),
            InstallSource::Flatpak => {
                let id = installed.package.clone().unwrap_or_else(|| app.bundle_id());
                // A named installation is neither --user nor --system: remove it from there.
                if let Some(name) = installed.installation.as_deref().filter(|name| !matches!(*name, "user" | "system")) {
                    let scope = crate::packages::flatpak_scope(Some(name));
                    let named = process::flatpak_command().args(["uninstall", &scope, "-y", "--noninteractive", &id]).status();
                    return if named.is_ok_and(|s| s.success()) {
                        Ok(())
                    } else {
                        Err(format!("couldn't uninstall {id} from the {name} installation"))
                    };
                }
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
        let apps = paths.apps();
        std::fs::create_dir_all(&apps).map_err(|e| format!("couldn't create {} ({e})", apps.display()))?;
        let prefix = format!(".{}.new-", app.id);
        cleanup_stale_staging_dirs(&apps, &prefix);
        // Stage beside the target tree on the same filesystem so `swap_into_place` never fails
        // with EXDEV when XDG_CACHE_HOME and XDG_DATA_HOME are on different mounts.
        let staged = tempfile::Builder::new()
            .prefix(&prefix)
            .tempdir_in(&apps)
            .map_err(|e| format!("couldn't create staging folder in {} ({e})", apps.display()))?;
        let result = unpack_tree(app, file, staged.path(), paths);
        let staged_path = staged.keep();
        if let Err(e) = remove_staging_dir(&staged_path) {
            log::warn!("couldn't remove staging folder {} ({e})", staged_path.display());
        }
        result
    }

    fn cleanup_stale_staging_dirs(apps: &Path, prefix: &str) {
        let Ok(entries) = std::fs::read_dir(apps) else { return };
        for entry in entries.flatten() {
            if !entry.file_name().to_string_lossy().starts_with(prefix) {
                continue;
            }
            let path = entry.path();
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir()) {
                let _ = remove_staging_dir(&path);
            }
        }
    }

    /// Removes a staging directory, restoring owner `rwx` permissions on non-symlink
    /// subdirectories if an archive left restrictive modes (such as `000`) that block deletion.
    fn remove_staging_dir(dir: &Path) -> std::io::Result<()> {
        if std::fs::remove_dir_all(dir).is_ok() {
            return Ok(());
        }
        make_dirs_removable(dir);
        std::fs::remove_dir_all(dir)
    }

    fn make_dirs_removable(dir: &Path) {
        let Ok(meta) = std::fs::symlink_metadata(dir) else { return };
        if !meta.file_type().is_dir() {
            return;
        }
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                make_dirs_removable(&entry.path());
            }
        }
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
    pub(super) fn make_runnable_within(root: &Path, bin: &Path) -> Result<(), String> {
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

    /// [`super::adopted_appimage`] for the found copy `existing`, in the launcher's AppImage folder
    /// and the host's menu.
    pub fn adopt(app: &CraftApp, existing: Option<&Installed>) -> Option<Record> {
        let found = existing.filter(|installed| installed.source == InstallSource::AppImage)?;
        adopt_in(&host_data_dir()?, &crate::detect::linux::appimage_dir()?, app, Path::new(&found.location))
    }

    /// The record of `found` when the launcher can show it wrote it: a regular file (not a link)
    /// directly in `folder`, named as one of `app`'s release AppImages, which the app's menu entry
    /// in `data` runs, and that entry carries the launcher's marker. The entry is listed in the
    /// record. Without all of that, `None`.
    pub(crate) fn adopt_in(data: &Path, folder: &Path, app: &CraftApp, found: &Path) -> Option<Record> {
        if found.parent() != Some(folder) || !std::fs::symlink_metadata(found).is_ok_and(|m| m.file_type().is_file()) {
            return None;
        }
        let stems: Vec<&str> = app.stems().collect();
        let version = crate::detect::appimage_version(found.file_name()?.to_str()?, &stems)??;
        let desktop = desktop_path(data, app);
        let _entry = crate::desktop_entry::writing();
        if !std::fs::symlink_metadata(&desktop).is_ok_and(|m| m.file_type().is_file()) {
            return None;
        }
        let text = std::fs::read_to_string(&desktop).ok()?;
        let runs = PathBuf::from(crate::desktop_entry::exec_program(&text)?);
        // The entry names this very file, though maybe through a linked folder such as Fedora
        // Atomic's `/home -> /var/home`; a link to the file itself is not it.
        let names_found = runs.file_name() == found.file_name()
            && match (runs.parent(), found.parent()) {
                (Some(a), Some(b)) => a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b),
                _ => false,
            };
        (crate::desktop_entry::is_ours(&text) && runs.is_absolute() && names_found)
            .then(|| super::record(&version, PackageKind::AppImage, found.to_path_buf(), vec![desktop], false))
    }

    /// After an update that installed `new` beside the found AppImage `existing` the launcher had
    /// no record of: that older copy, when it is still there, and whether the app's menu entry
    /// still opens it, so the result can say so instead of reading as a plain success.
    /// `None` for the menu when its entry can't be read, so what it opens isn't known.
    pub fn left_behind(app: &CraftApp, existing: Option<&Installed>, new: &Path) -> Option<(PathBuf, Option<bool>)> {
        let old = PathBuf::from(&existing.filter(|installed| installed.source == InstallSource::AppImage)?.location);
        if same_program_path(&old, new) || std::fs::symlink_metadata(&old).is_err() {
            return None;
        }
        let menu = entry_runs(app, &old).ok();
        Some((old, menu))
    }

    /// After an update of the adopted copy `old` (see [`adopt`]) to `new`, what didn't go as it
    /// should, so the result can say so: `old` when it couldn't be removed, and whether the
    /// menu entry opens `new` (`None` when it can't be read). `None` when both went right.
    pub fn adopted_outcome(app: &CraftApp, old: &Path, new: &Path) -> Option<(Option<PathBuf>, Option<bool>)> {
        adopted_outcome_in(&host_data_dir()?, app, old, new)
    }

    /// [`adopted_outcome`] with the menu in the data folder `data`.
    pub(crate) fn adopted_outcome_in(data: &Path, app: &CraftApp, old: &Path, new: &Path) -> Option<(Option<PathBuf>, Option<bool>)> {
        let kept = (!same_program_path(old, new) && std::fs::symlink_metadata(old).is_ok()).then(|| old.to_path_buf());
        let menu = entry_runs_in(data, app, new).ok();
        (kept.is_some() || menu != Some(true)).then_some((kept, menu))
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
        let _entry = crate::desktop_entry::writing();
        let replace = match std::fs::read_to_string(&desktop) {
            Ok(old) => {
                crate::desktop_entry::is_ours(&old)
                    || crate::desktop_entry::exec_program(&old)
                        .is_some_and(|p| same_program_path(Path::new(&p), appimage) || replaced.iter().any(|r| same_program_path(r, Path::new(&p))))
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

    /// Whether `a` and `b` name the same AppImage file, resolving OS-owned symlinked ancestors
    /// such as Fedora Atomic's `/home -> /var/home` even after the file itself has been removed.
    pub(super) fn same_program_path(a: &Path, b: &Path) -> bool {
        if a == b {
            return true;
        }
        // A relative `Exec=` (e.g. `Exec=wordcraft.AppImage`) resolves via `PATH`, not this
        // process's working directory; only canonicalize absolute paths.
        if !a.is_absolute() || !b.is_absolute() {
            return false;
        }
        if let (Ok(ca), Ok(cb)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            return ca == cb;
        }
        match (a.parent(), a.file_name(), b.parent(), b.file_name()) {
            (Some(pa), Some(fa), Some(pb), Some(fb)) if fa == fb => {
                matches!((std::fs::canonicalize(pa), std::fs::canonicalize(pb)), (Ok(ca), Ok(cb)) if ca == cb)
            }
            _ => false,
        }
    }

    /// Whether the app's menu entry runs `program`. After [`integrate`], an entry that still
    /// runs the copy it was to replace was not written. No entry, or one that runs something
    /// else, is `Ok(false)`; an entry that is there and cannot be read is an error, because
    /// what it runs is not known.
    pub fn entry_runs(app: &CraftApp, program: &Path) -> std::io::Result<bool> {
        host_data_dir().map_or(Ok(false), |data| entry_runs_in(&data, app, program))
    }

    /// [`entry_runs`] in the data folder `data`.
    pub(crate) fn entry_runs_in(data: &Path, app: &CraftApp, program: &Path) -> std::io::Result<bool> {
        let _entry = crate::desktop_entry::writing();
        match std::fs::read_to_string(desktop_path(data, app)) {
            Ok(text) => Ok(crate::desktop_entry::exec_program(&text).is_some_and(|runs| same_program_path(Path::new(&runs), program))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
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
        let entry = crate::desktop_entry::writing();
        if let Ok(text) = std::fs::read_to_string(&desktop) {
            let program = crate::desktop_entry::exec_program(&text).map(PathBuf::from);
            let runs_removed = program.as_deref().is_some_and(|p| same_program_path(p, appimage));
            let ours_and_dangling = crate::desktop_entry::is_ours(&text) && program.is_none_or(|p| !p.exists());
            if runs_removed || ours_and_dangling {
                let _ = std::fs::remove_file(&desktop);
            }
        }
        drop(entry);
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
        use objc2_foundation::{NSFileManager, NSURL};
        let url = NSURL::from_directory_path(path).ok_or_else(|| format!("invalid app path: {}", path.display()))?;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|error| format!("couldn't move {} to Trash ({error}). Remove it in Finder instead.", path.display()))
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
        let gz = std::io::BufReader::with_capacity(64 * 1024, std::fs::File::open(file).map_err(|e| e.to_string())?);
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(gz));
        // Keep the default mode sanitising: an archive must not install setuid/setgid/sticky
        // files, and the mask drops group- and world-write bits from every mode it sets
        // (audit: launcher #3).
        archive.set_preserve_permissions(false);
        archive.set_mask(0o022);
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
            let kind = entry.header().entry_type();
            if kind.is_dir() {
                directories.push(entry);
            } else if kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse() {
                // The tar crate writes contiguous and GNU sparse entries as regular files.
                entry.unpack_in(staging).map_err(|e| format!("couldn't unpack archive entry ({e})"))?;
            } else if kind.is_pax_global_extensions() {
                // Archive-wide metadata; `git archive` writes only a `comment` (the commit). Other
                // keys such as `size` or `path` would apply to later entries in POSIX pax, which
                // the tar crate ignores, so refuse them rather than extract something else.
                if entry.size() > 64 * 1024 {
                    return Err("archive has an oversized global pax header".into());
                }
                // Read the raw records: the iterator stops at the first blank record, which
                // would hide the keys after it.
                let mut data = Vec::new();
                std::io::Read::read_to_end(&mut entry, &mut data).map_err(|e| format!("invalid pax header ({e})"))?;
                if data.starts_with(b"\n") || data.windows(2).any(|w| w == b"\n\n") {
                    return Err("archive has a malformed global pax header".into());
                }
                for extension in tar::PaxExtensions::new(&data) {
                    let extension = extension.map_err(|e| format!("invalid pax header ({e})"))?;
                    if extension.key().ok() != Some("comment") {
                        return Err("archive has a global pax header that sets more than a comment".into());
                    }
                }
            } else {
                // Symlinks and hardlinks could redirect a later write outside the staging folder,
                // and device/FIFO entries have no place in an app package (audit: launcher #3).
                return Err(format!("archive contains a symlink, hardlink or special file (entry type {kind:?})"));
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
pub(crate) mod freebsd {
    use std::ffi::{OsStr, OsString};

    use super::{Checked, CraftApp, Path, PathBuf, Paths, pkexec, process, root_record, root_step, run_as_root, tree};

    pub(crate) const PKG: &str = "/usr/local/sbin/pkg";

    // pkg can execute install scripts as root. Read the download as the desktop user and
    // verify the copy in a root-owned temporary directory before handing it to pkg.
    const INSTALL_PACKAGE: &str = r#"set -eu
dir=$(/usr/bin/mktemp -d /var/tmp/artcraft-pkg.XXXXXXXX)
trap '/bin/rm -rf "$dir"' EXIT
file="$dir/app.pkg"
/bin/cat > "$file"
[ "$(/sbin/sha256 -q "$file")" = "$1" ] || { echo 'Package checksum mismatch' >&2; exit 1; }
pkg="$4"
identity="$2 local/$2 $3"
[ "$("$pkg" query -F "$file" '%n %o %v')" = "$identity" ] || { echo 'Unexpected package identity' >&2; exit 1; }
"$pkg" install -fy "$file"
[ "$("$pkg" query '%n %o %v' "$2")" = "$identity" ]
shift 4
if [ "$#" -gt 0 ]; then
    "$pkg" query -a '%Fp' > "$dir/owned"
    for old do
        if /usr/bin/grep -Fqx -e "$old" "$dir/owned"; then continue; else status=$?; fi
        [ "$status" -eq 1 ] || exit "$status"
        [ -e "$old" ] || [ -L "$old" ] || continue
        parent=${old%/*}
        [ "$(/bin/realpath "$parent")" = "$parent" ] || exit 1
        /bin/rm -f -- "$old"
    done
fi
"#;

    pub fn install_package(app: &CraftApp, file: &Path, sha256: &str, version: &str, previous: Option<&super::Record>) -> Result<(), String> {
        let input = std::fs::File::open(file).map_err(|e| e.to_string())?;
        let old_tree = previous.filter(|r| r.kind == super::PackageKind::TarGz);
        let prefix = Path::new(ROOT_PREFIX);
        let old_paths = if old_tree.is_some_and(|r| r.needs_root) {
            root_record::migration_paths(prefix, app.id, 0, || crate::detect::freebsd::release_package(app).is_some())?
        } else {
            Vec::new()
        };
        let mut args = ["/bin/sh", "-c", INSTALL_PACKAGE, "sh", sha256, app.id, version, PKG].map(OsStr::new).to_vec();
        args.extend(old_paths.iter().map(|p| p.as_os_str()));
        super::run_as_root_with_input(&args, input.into())?;
        if let Some(old) = old_tree.filter(|r| !r.needs_root) {
            remove_files(app.id, &old.files, false)?;
        }
        Ok(())
    }

    pub fn remove_package(app: &CraftApp) -> Result<(), String> {
        run_as_root(&[PKG, "delete", "-y", app.id].map(OsStr::new))
    }

    /// Where system-wide tree installs go.
    const ROOT_PREFIX: &str = "/usr/local";

    /// Copies the release's tree into `/usr/local` (asking for permission through polkit), or
    /// into `~/.local` when polkit isn't installed. Returns the binary, every file installed,
    /// and whether removing them needs root.
    pub fn install_tree(app: &CraftApp, download: &Checked, paths: &Paths) -> Result<(PathBuf, Vec<PathBuf>, bool), String> {
        let staging = paths.cache.join(format!("{}.new", app.id));
        let result = install_from(app, download, &staging);
        let _ = std::fs::remove_dir_all(&staging);
        result
    }

    fn install_from(app: &CraftApp, download: &Checked, staging: &Path) -> Result<(PathBuf, Vec<PathBuf>, bool), String> {
        let tree = tree::unpack(app, &download.file, staging)?;
        let rel = tree::files(&tree)?;
        if pkexec().is_some() {
            let prefix = PathBuf::from(ROOT_PREFIX);
            // Refuses names an uninstall couldn't track before the password prompt opens.
            let list = root_record::stage(&tree, app.id, &rel)?;
            // Root unpacks its own copy of the download and writes the list again: this process's
            // user can write to `staging`.
            let args = root_step::unpack_into(app, &prefix, download);
            run_as_root(&args.iter().map(OsString::as_os_str).collect::<Vec<_>>())?;
            let files = rel.iter().chain(std::iter::once(&list)).map(|r| prefix.join(r)).collect();
            return Ok((prefix.join("bin").join(app.id), files, true));
        }
        let mut source = tree.into_os_string();
        source.push("/.");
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
#[cfg(windows)]
fn explain(code: Option<i32>) -> Result<(), String> {
    match code {
        Some(0 | 3010 | 1641) => Ok(()),
        Some(1602) => Err("cancelled".into()),
        Some(1618) => Err("another installation is in progress. Wait for it to finish, then try again.".into()),
        Some(1925 | 1303) => Err("Windows didn't allow the install (administrator permission is needed)".into()),
        Some(c) => Err(format!("the Windows Installer stopped with error {c}")),
        None => Err("the Windows Installer was interrupted".into()),
    }
}

/// Going back to an older version of a Windows Installer app.
#[cfg(any(windows, test))]
mod msi_downgrade;

/// All-users Windows Installer work run by the launcher's installer helper, under one prompt.
#[cfg(any(windows, test))]
pub mod elevated;

/// Which packages the elevated helper may install: signed through the pinned root, and the app it replaces.
#[cfg(any(windows, test))]
pub mod identity;

/// A downloaded package held unchanged from its last check until `msiexec` is done with it.
#[cfg(any(windows, test))]
mod held;

/// Package revocation: online before the prompt, cache-only in the elevated helper.
#[cfg(any(windows, test))]
pub mod revocation;

/// Which program the launcher may elevate as its helper: our helper, of this build.
#[cfg(any(windows, test))]
mod helper_build;

/// `path` as text that can sit inside quotes on a Windows command line.
#[cfg(any(windows, test))]
fn windows_text(path: &Path) -> Result<&str, String> {
    let text = path.to_str().ok_or("unusual characters in a path")?;
    if text.chars().any(|c| c == '"' || c.is_control()) {
        return Err(format!("couldn't use {text}: the path contains invalid characters"));
    }
    Ok(text)
}
/// Moving a per-user Windows Installer copy to another folder.
#[cfg(any(windows, test))]
pub(crate) mod msi_move;

/// The root-owned list of files a system-wide FreeBSD tree install put down.
#[cfg(any(target_os = "freebsd", all(unix, test)))]
mod root_record;

/// The commands a system-wide install runs as root, on checked copies of the downloads.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod root_step;

/// Builds the Windows Installer command separately so its package argument can be checked
/// without starting an installer.
#[cfg_attr(not(windows), allow(dead_code))]
fn msi_command(program: &Path, msi: &Path) -> Result<std::process::Command, String> {
    msi_command_logging(program, msi, "/l*v")
}

/// The log switch of a run that follows a failed run of the same package: `+` adds to the log, so
/// the failure an error message points to is still in it afterwards.
#[cfg_attr(not(windows), allow(dead_code))]
const LOG_AFTER_A_FAILURE: &str = "/l*v+";

/// [`msi_command`] with the log switch given: a new log, or one added to.
#[cfg_attr(not(windows), allow(dead_code))]
fn msi_command_logging(program: &Path, msi: &Path, log: &str) -> Result<std::process::Command, String> {
    let msi = msi_path(msi)?;
    // Not `process::command`: `msiexec` shows its own window, and nothing here hides one.
    let mut command = std::process::Command::new(program);
    // A verbose log beside the package: Windows Installer's own errors (1603 above all) say
    // nothing without it.
    command.arg("/i").arg(&msi).args(["/passive", "/norestart", log]).arg(msi_log(&msi));
    Ok(command)
}

/// Where `msi_command` asks Windows Installer to write its log.
#[cfg_attr(not(windows), allow(dead_code))]
fn msi_log(msi: &Path) -> PathBuf {
    msi.with_extension("log")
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
        CraftApp, INSTALLER, JobPhase, MsiScope, Path, PathBuf, Stop, cancelled, elevated, explain, held, msi_command, msi_downgrade,
        msi_folder_argument, msi_log, msi_move, msi_path, msi_scope_arguments, process, turn,
    };

    /// `msiexec` in the system folder, asked of Windows. Never from `SystemRoot`: the elevated
    /// helper runs this, and an elevated program's environment takes the person's own variables,
    /// which any program of theirs can set.
    pub(super) fn msiexec() -> PathBuf {
        winsafe::GetSystemDirectory().map_or_else(|_| PathBuf::from(r"C:\Windows\System32"), PathBuf::from).join("msiexec.exe")
    }

    /// Runs an MSI with a progress window and no restart. Windows asks for permission itself.
    /// `scope`, from the copy being replaced's registration, keeps the update in the same
    /// Windows Installer context (see [`MsiScope`]). A per-machine package with a `batch` joins
    /// it instead: the whole batch shares one permission prompt ([`run_batched`]). Only
    /// [`install_at`](super::install_at) calls it, so it stays as private as its [`Package`].
    pub(super) fn run_msi(
        app: &CraftApp,
        package: Package<'_>,
        destination: Option<&Path>,
        scope: Option<MsiScope>,
        batch: Option<crate::queue::Gather>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), String> {
        if let Some(gather) = batch {
            if scope == Some(MsiScope::PerMachine) {
                return run_batched(Batched { app, package, destination, scope }, gather, stop, phase);
            }
            // A per-user install asks Windows for nothing: its place in the batch goes back at
            // once, so the per-machine members don't wait for it.
            gather.leave();
        }
        in_turn(stop, phase, JobPhase::Installing, || checked_install(app, &package, destination, scope))
    }

    fn checked_install(app: &CraftApp, package: &Package<'_>, destination: Option<&Path>, scope: Option<MsiScope>) -> Result<(), String> {
        let resolved = msi_path(package.file)?;
        let _held = held::hold(&resolved, package.sha256)?;
        held::check_publisher(app, &resolved, scope == Some(MsiScope::PerMachine))?;
        run_direct(&resolved, destination, scope)
    }

    /// One app's install in an "update all".
    struct Batched<'a> {
        app: &'a CraftApp,
        package: Package<'a>,
        destination: Option<&'a Path>,
        scope: Option<MsiScope>,
    }

    /// One permission prompt for a batch of per-machine packages: the members meet in one call of
    /// the installer queue, which runs them all in the installer helper ([`elevated::batch`]), and
    /// every member hears its own outcome. A declined prompt cancels the whole batch. What the
    /// batch can't take installs by itself, the way a single app always installs.
    fn run_batched(job: Batched<'_>, gather: crate::queue::Gather, stop: &Stop, phase: &mut dyn FnMut(JobPhase)) -> Result<(), String> {
        use elevated::batch;

        let Batched { app, package, destination, scope } = job;
        let target = if batch::joins(app, destination) {
            msi_path(package.file).and_then(|file| {
                let package = elevated::Package { file, sha256: package.sha256.to_string(), version: package.version.to_string() };
                batch::target(&batch::Member { app: app.id.to_string(), package })
            })
        } else {
            Err("it can't share the batch's prompt".into())
        };
        let outcome = match target {
            Ok(target) => {
                INSTALLER.batched_when(Some(gather), batch::command(), target, &cancelled(stop), &mut turn(phase, JobPhase::Installing), &batch::call)
            }
            Err(e) => {
                log::info!("{}: {e}", app.name);
                gather.leave();
                Err(batch::ALONE.into())
            }
        };
        if outcome.as_ref().err().is_some_and(|e| e == batch::ALONE) {
            log::info!("{}: installing it by itself", app.name);
            return in_turn(stop, phase, JobPhase::Installing, || checked_install(app, &package, destination, scope));
        }
        outcome
    }

    /// Runs one MSI by itself: `msiexec` asks for permission itself, and the prompt names the package's
    /// publisher.
    pub(super) fn run_direct(msi: &Path, destination: Option<&Path>, scope: Option<MsiScope>) -> Result<(), String> {
        run_logging(msi, destination, scope, "/l*v")
    }

    /// [`run_direct`] with the log switch given (`msi_command_logging`).
    fn run_logging(msi: &Path, destination: Option<&Path>, scope: Option<MsiScope>, log: &str) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        let mut command = super::msi_command_logging(&msiexec(), msi, log)?;
        if let Some(dir) = destination {
            command.raw_arg(msi_folder_argument(dir)?);
        }
        for argument in msi_scope_arguments(scope) {
            command.raw_arg(argument);
        }
        let status = command.status().map_err(|e| format!("couldn't start the Windows Installer ({e})"))?;
        explain(status.code()).map_err(|e| match status.code() {
            Some(1602) | None => e,
            _ => format!("{e}. Its log is at {}", msi_log(msi).display()),
        })
    }

    /// Runs the launcher's own new MSI for a self-update, with the same progress window and no
    /// restart as [`run_msi`], and waits for it.
    pub fn reinstall(msi: &Path) -> Result<(), String> {
        let status = msi_command(&msiexec(), msi)?.status().map_err(|e| format!("couldn't start the Windows Installer ({e})"))?;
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

    /// What a downgrade puts back if the chosen version doesn't go in.
    pub(super) enum Restore<'a> {
        /// The installed version's package (or the pre-release the person agreed to).
        Package(Package<'a>),
        /// Nothing: the `installed` version isn't published any more, and the person agreed to go
        /// back without a way back.
        Nothing { installed: &'a str },
    }

    impl Restore<'_> {
        /// The version the messages name as the one installed before.
        fn version(&self) -> &str {
            match self {
                Self::Package(package) => package.version,
                Self::Nothing { installed } => installed,
            }
        }

        fn package(&self) -> Option<&Package<'_>> {
            match self {
                Self::Package(package) => Some(package),
                Self::Nothing { .. } => None,
            }
        }
    }

    /// Goes back to `chosen` from a newer installed copy, which the app packages won't install
    /// over: removes it, installs `chosen` in the same folder and context, and puts `previous`
    /// back if that does not finish and there is a package for it (see [`msi_downgrade`]). An
    /// all-users copy does all three under one permission prompt, or not at all; a per-user copy
    /// needs none, and runs them one by one in a single turn of the installer queue.
    pub(super) fn downgrade_msi(
        app: &CraftApp,
        chosen: Package<'_>,
        previous: Restore<'_>,
        destination: Option<&Path>,
        scope: Option<MsiScope>,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), super::Failure> {
        // Resolved once, before anything is checked or held, as in [`run_msi`].
        let resolve = |path: &Path| msi_path(path).map_err(|error| super::Failure { error, put_back: None });
        let chosen_file = resolve(chosen.file)?;
        let previous_file = previous.package().map(|previous| resolve(previous.file)).transpose()?;
        let chosen = Package { file: &chosen_file, ..chosen };
        let previous_package = previous.package().zip(previous_file.as_deref()).map(|(previous, file)| Package {
            file,
            sha256: previous.sha256,
            version: previous.version,
        });
        let previous_numbers = super::version::parse(previous.version());
        let selected_scope = scope.unwrap_or(MsiScope::PerUser);
        let installs = removable(crate::detect::windows::msi_installs(app), Some(selected_scope));
        let outcome = INSTALLER.alone(&cancelled(stop), &mut turn(phase, JobPhase::Installing), || -> Result<(), msi_downgrade::Failed> {
            if selected_scope == MsiScope::PerMachine {
                // Asked before the prompt, so nobody gives permission for a downgrade that can't start.
                if installs.is_empty() {
                    return Err(format!("{} isn't registered with the Windows Installer", app.name).into());
                }
                if let Some(refused) = elevated::refusal(app) {
                    return Err(refused.into());
                }
                // The helper refuses this too; asking first spares a prompt for nothing.
                if destination.is_none() {
                    return Err(elevated::no_folder(app.name).into());
                }
                // The helper checks these again itself; this only spares a prompt for packages it would refuse.
                held::check_publisher(app, chosen.file, true)?;
                if let Some(previous) = &previous_package {
                    held::check_publisher(app, previous.file, true)?;
                }
                let package =
                    |p: &Package<'_>| elevated::Package { file: p.file.to_path_buf(), sha256: p.sha256.to_string(), version: p.version.to_string() };
                let job = elevated::Job {
                    app: app.id.to_string(),
                    chosen: package(&chosen),
                    previous: match &previous_package {
                        Some(previous) => elevated::Previous::Package(package(previous)),
                        None => elevated::Previous::Withdrawn { version: previous.version().to_string() },
                    },
                    folder: destination.map(Path::to_path_buf),
                };
                // One prompt for all three steps: separate prompts are no route, since refusing a
                // later one would leave no app at all.
                return elevated::run(&job, app.name);
            }
            // One turn for all three steps: once the copy is removed, nothing waiting in the queue
            let _held = (
                held::hold(chosen.file, chosen.sha256)?,
                previous_package.as_ref().map(|previous| held::hold(previous.file, previous.sha256)).transpose()?,
            );
            let mut reinstall = previous_package.as_ref().map(|previous| move || run_direct(previous.file, destination, scope));
            msi_downgrade::run(msi_downgrade::Steps {
                app: app.name,
                chosen: chosen.version,
                previous: previous.version(),
                remove: &mut || remove_listed(app, &installs),
                install_chosen: &mut || run_direct(chosen.file, destination, scope),
                reinstall_previous: reinstall.as_mut().map(|r| r as &mut dyn FnMut() -> Result<(), String>),
            })
        });
        outcome
            .unwrap_or_else(|| Err(CANCELLED.to_string().into()))
            .map_err(|failed| reported(app, failed, previous_numbers.as_ref(), selected_scope))
    }

    /// What a failed downgrade reports: its message, and — only when the installer says it removed
    /// every registration the removal step covers and then put the previous package back — the
    /// registration that package is in now, by product code
    /// ([`msi_downgrade::put_back_registration`]). That is the single registration carrying
    /// `previous`'s numbers, even when Windows Installer reused a code the machine already had (the
    /// same package installs under the same code); several such registrations or none record
    /// nothing, and so does a put-back after a removal that stopped partway.
    fn reported(app: &CraftApp, failed: msi_downgrade::Failed, previous: Option<&super::version::Version>, scope: MsiScope) -> super::Failure {
        let mut put_back = None;
        if failed.put_back == msi_downgrade::PutBack::AfterRemoval {
            let after: Vec<_> =
                crate::detect::windows::msi_installs(app).into_iter().filter(|m| m.scope == scope).map(|m| (m.product_code, m.version)).collect();
            put_back = msi_downgrade::put_back_registration(failed.put_back, &after, previous).map(|product_code| super::PutBack { product_code });
        }
        super::Failure { error: failed.error, put_back }
    }

    /// Moves the per-user copy `install` of `app` from the folder `from` into the new folder `to`:
    /// removes it, installs `msi` (its own version's checked package) there, and puts it back in
    /// `from` if that does not finish (see [`msi_move`]). All three run in one turn of the
    /// installer queue, as the current user: `msiexec` directly, never elevated.
    ///
    /// The download and the wait for the queue may have taken minutes, so the turn starts by
    /// checking again what the move was prepared on, and ends by asking Windows where the app is.
    pub(crate) fn move_per_user(
        app: &CraftApp,
        msi: &Path,
        install: &crate::detect::windows::MsiInstall,
        from: &Path,
        to: &Path,
        stop: &Stop,
        phase: &mut dyn FnMut(JobPhase),
    ) -> Result<(), String> {
        // Removing an all-users registration from here would raise Windows' permission prompt
        // for each step, the trap `msi_downgrade` describes. That move waits for the signed helper.
        if !install.confirmed {
            return Err(format!("Windows could not confirm that {} is installed for your account only. Nothing was changed.", app.name));
        }
        if install.scope != MsiScope::PerUser {
            return Err(format!("{} is installed for all users. Moving it needs the launcher's signed helper.", app.name));
        }
        let shown = |path: &Path| path.display().to_string();
        // Windows' record of this one product right now, whatever context it is in.
        let listed =
            || crate::detect::windows::msi_installs(app).into_iter().find(|now| now.product_code.eq_ignore_ascii_case(&install.product_code));
        let mut check = || {
            msi_move::still(app.name, install, listed().as_ref())?;
            if install.exe.as_deref().is_some_and(process::is_running) {
                return Err(format!("{} is running. Quit it, then try again.", app.name));
            }
            if !msi.is_file() {
                return Err(format!("The installer of {} is no longer in the downloads folder.", app.name));
            }
            if std::fs::symlink_metadata(to).is_ok() || !to.parent().is_some_and(Path::is_dir) {
                return Err(format!("{} can no longer be used as the new folder.", to.display()));
            }
            // Where the package goes back to if the install fails: it must still be a folder the
            // installer can be given.
            msi_folder_argument(from).map(drop).map_err(|why| format!("{why}."))
        };
        // Proof that the app is in `place`: Windows lists it there, and its program is on the disk.
        let in_place = |place: &Path| {
            let now = listed();
            msi_move::arrived(app.name, install, now.as_ref(), place)?;
            msi_move::program_there(app.name, now.as_ref())
        };
        in_turn(stop, phase, JobPhase::Moving, || {
            msi_move::run(msi_move::Steps {
                app: app.name,
                from: &shown(from),
                to: &shown(to),
                check: &mut check,
                confirm: &mut || in_place(to),
                remove: &mut || remove_listed(app, std::slice::from_ref(install)).map_err(|removal| removal.error),
                install_new: &mut || run_direct(msi, Some(to), Some(MsiScope::PerUser)),
                // The same package as the failed install, so the same log file: added to, or
                // the log the failure message names would hold only the put-back.
                put_back: &mut || run_logging(msi, Some(from), Some(MsiScope::PerUser), super::LOG_AFTER_A_FAILURE),
                confirm_back: &mut || in_place(from),
            })
        })
    }

    pub fn uninstall_msi(app: &CraftApp, stop: &Stop, phase: &mut dyn FnMut(JobPhase)) -> Result<(), String> {
        in_turn(stop, phase, JobPhase::Removing, || remove_listed(app, &crate::detect::windows::msi_installs(app)).map_err(|removal| removal.error))
    }

    /// The registrations to remove: all of them, or only those in the `only` context. The elevated
    /// helper passes the machine's: a per-user uninstall record lives in HKCU, which any program of
    /// the person's can write, so its product code could name any product on the machine.
    pub(super) fn removable(installs: Vec<crate::detect::windows::MsiInstall>, only: Option<MsiScope>) -> Vec<crate::detect::windows::MsiInstall> {
        installs.into_iter().filter(|m| only.is_none_or(|scope| m.scope == scope)).collect()
    }

    /// Removes exactly the registrations in `installs`, in turn, within the caller's queue turn. A
    /// downgrade passes the one listing it works from, so what the step removes is exactly what was
    /// listed — never a registration that appeared afterwards. A failure says whether an earlier
    /// registration was already removed, so a downgrade knows the app is partly gone.
    pub(super) fn remove_listed(app: &CraftApp, installs: &[crate::detect::windows::MsiInstall]) -> Result<(), msi_downgrade::Removal> {
        if installs.is_empty() {
            return Err(msi_downgrade::Removal { error: format!("{} isn't registered with the Windows Installer", app.name), partly: false });
        }
        for (removed, m) in installs.iter().enumerate() {
            // `msiexec` shows its own window; nothing here hides one.
            let status = std::process::Command::new(msiexec())
                .args(["/x", &m.product_code, "/passive", "/norestart"])
                .status()
                .map_err(|e| format!("couldn't start the Windows Installer ({e})"))
                .and_then(|status| explain(status.code()));
            if let Err(error) = status {
                return Err(msi_downgrade::Removal { error, partly: removed > 0 });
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

    /// The elevated helper removes only the machine's registrations: a per-user record (HKCU) can
    /// carry any product code, and must never reach an elevated `msiexec /x`.
    #[cfg(windows)]
    #[test]
    fn the_elevated_removal_never_takes_a_per_user_record() {
        let install =
            |code: &str, scope| crate::detect::windows::MsiInstall { product_code: code.into(), version: None, exe: None, scope, confirmed: true };
        let all = || vec![install("{machine}", MsiScope::PerMachine), install("{planted}", MsiScope::PerUser)];
        let codes = |list: Vec<crate::detect::windows::MsiInstall>| list.into_iter().map(|m| m.product_code).collect::<Vec<_>>();
        assert_eq!(codes(windows::removable(all(), Some(MsiScope::PerMachine))), ["{machine}"]);
        assert_eq!(codes(windows::removable(all(), Some(MsiScope::PerUser))), ["{planted}"]);
        assert_eq!(codes(windows::removable(all(), None)), ["{machine}", "{planted}"]);
    }

    /// The elevated helper's `msiexec` is the real one in the system folder Windows names.
    #[cfg(windows)]
    #[test]
    fn msiexec_is_the_one_in_the_system_folder() {
        let system = PathBuf::from(winsafe::GetSystemDirectory().unwrap());
        assert_eq!(windows::msiexec(), system.join("msiexec.exe"));
        assert!(windows::msiexec().is_file());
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
        let command = msi_command(Path::new("msiexec.exe"), &link.join("PhotoCraft.msi")).unwrap();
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
                batch: None,
                place: None,
                put_back: None,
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
                    batch: None,
                    place: None,
                    put_back: None,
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
                batch: None,
                place: None,
                put_back: None,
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
            batch: None,
            place: None,
            put_back: None,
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
            batch: None,
            place: None,
            put_back: None,
        };
        let err = install(app, &release, &asset, kind, None, None, &mut job).unwrap_err();
        assert!(err.contains("publishes no checksum"), "{err}");
        assert!(!download_path(&paths, &asset).exists());
        assert!(requests.lock().unwrap().is_empty(), "nothing was fetched");
        assert!(!phases.contains(&JobPhase::Installing));
    }

    /// Writes a `.tar.gz` to `path` with a small executable file for each of `entries`.
    #[cfg(unix)]
    pub(super) fn tarball(path: &Path, entries: &[&str]) {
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
    fn tree_unpack_rejects_link_entries() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("link.tar.gz");
        {
            let enc = flate2::write::GzEncoder::new(std::fs::File::create(&file).unwrap(), flate2::Compression::default());
            let mut b = tar::Builder::new(enc);
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            h.set_mode(0o777);
            h.set_link_name("/etc/passwd").unwrap();
            h.set_cksum();
            b.append_data(&mut h, "wordcraft-0.3.0-freebsd-x86_64/bin/wordcraft", &[][..]).unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        assert!(tree::unpack(app, &file, &dir.path().join("staging")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn tree_unpack_skips_a_global_pax_header() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pax.tar.gz");
        {
            let enc = flate2::write::GzEncoder::new(std::fs::File::create(&file).unwrap(), flate2::Compression::default());
            let mut b = tar::Builder::new(enc);
            let record = b"19 comment=abcdefg\n";
            let mut h = tar::Header::new_ustar();
            h.set_entry_type(tar::EntryType::XGlobalHeader);
            h.set_size(record.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, "pax_global_header", &record[..]).unwrap();
            let mut h = tar::Header::new_gnu();
            h.set_size(2);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, "wordcraft-0.3.0-freebsd-x86_64/bin/wordcraft", &b"hi"[..]).unwrap();
            // A contiguous entry is a regular file; its group/world write bits are masked off.
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Continuous);
            h.set_size(2);
            h.set_mode(0o777);
            h.set_cksum();
            b.append_data(&mut h, "wordcraft-0.3.0-freebsd-x86_64/share/extra", &b"hi"[..]).unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        let root = tree::unpack(app, &file, &dir.path().join("staging")).unwrap();
        assert!(root.join("bin/wordcraft").is_file());
        let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(root.join("share/extra")).unwrap().permissions());
        assert_eq!(mode & 0o022, 0, "group/world write bits survived: {mode:o}");
    }

    #[cfg(unix)]
    #[test]
    fn tree_unpack_refuses_a_global_pax_header_that_sets_size() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pax.tar.gz");
        // The second form hides the key behind a blank record, which the pax iterator stops at.
        for record in [&b"9 size=4\n"[..], &b"\n9 size=4\n"[..]] {
            let enc = flate2::write::GzEncoder::new(std::fs::File::create(&file).unwrap(), flate2::Compression::default());
            let mut b = tar::Builder::new(enc);
            let mut h = tar::Header::new_ustar();
            h.set_entry_type(tar::EntryType::XGlobalHeader);
            h.set_size(record.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, "pax_global_header", record).unwrap();
            let mut h = tar::Header::new_gnu();
            h.set_size(2);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, "wordcraft-0.3.0-freebsd-x86_64/bin/wordcraft", &b"hi"[..]).unwrap();
            b.into_inner().unwrap().finish().unwrap();
            assert!(tree::unpack(app, &file, &dir.path().join("staging")).is_err());
        }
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
        assert!(
            !std::fs::read_dir(paths.apps()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".wordcraft.new-")),
            "the staging folder was left behind"
        );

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
    fn linux_tarball_install_stages_inside_apps_dir_rather_than_cache() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = Paths::under(dir.path());
        // Block `paths.cache` with a regular file: staging in cache would fail, proving staging
        // happens on the destination filesystem under `paths.apps()`.
        let blocked_cache = dir.path().join("blocked-cache");
        std::fs::write(&blocked_cache, b"not a directory").unwrap();
        paths.cache = blocked_cache;

        let app = CraftApp::by_id("wordcraft").unwrap();
        let file = dir.path().join("wordcraft-0.3.0-linux-x86_64.tar.gz");
        tarball(&file, &["wordcraft-0.3.0-linux-x86_64/bin/wordcraft"]);

        let bin = linux::install_tree(app, &file, &paths).unwrap();
        assert!(bin.is_file());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_tarball_install_cleans_up_restrictive_and_stale_staging_dirs() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let app = CraftApp::by_id("wordcraft").unwrap();

        // Simulate a crashed prior install leaving behind a restrictive staging folder.
        let stale = paths.apps().join(".wordcraft.new-crashed");
        let stale_locked = stale.join("locked");
        std::fs::create_dir_all(&stale_locked).unwrap();
        std::fs::write(stale_locked.join("leftover"), b"x").unwrap();
        std::fs::set_permissions(&stale_locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        // Build a tarball with an unused mode-000 directory alongside bin/wordcraft.
        let file = dir.path().join("wordcraft-0.3.0-linux-x86_64.tar.gz");
        let gz = flate2::write::GzEncoder::new(std::fs::File::create(&file).unwrap(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        let mut bin_hdr = tar::Header::new_gnu();
        bin_hdr.set_size(4);
        bin_hdr.set_mode(0o755);
        bin_hdr.set_cksum();
        tar.append_data(&mut bin_hdr, "wordcraft-0.3.0-linux-x86_64/bin/wordcraft", &b"bin\n"[..]).unwrap();
        let mut file_hdr = tar::Header::new_gnu();
        file_hdr.set_size(2);
        file_hdr.set_mode(0o644);
        file_hdr.set_cksum();
        tar.append_data(&mut file_hdr, "wordcraft-0.3.0-linux-x86_64/unused/item", &b"ok"[..]).unwrap();
        let mut dir_hdr = tar::Header::new_gnu();
        dir_hdr.set_entry_type(tar::EntryType::Directory);
        dir_hdr.set_size(0);
        dir_hdr.set_mode(0o000);
        dir_hdr.set_cksum();
        tar.append_data(&mut dir_hdr, "wordcraft-0.3.0-linux-x86_64/unused", std::io::empty()).unwrap();
        tar.into_inner().unwrap().finish().unwrap();

        let bin = linux::install_tree(app, &file, &paths).unwrap();
        assert!(bin.is_file());
        assert!(
            !std::fs::read_dir(paths.apps()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".wordcraft.new-")),
            "no staging folders should remain after install"
        );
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

        // The unpacker refuses link entries first, so check the install-time guard directly on a
        // staged tree whose binary folder is a symlink and whose binary is one.
        let staged = dir.path().join("staged");
        std::fs::create_dir_all(staged.join("bin")).unwrap();
        std::os::unix::fs::symlink(&outside, staged.join("bin/wordcraft")).unwrap();
        let err = linux::make_runnable_within(&staged, &staged.join("bin/wordcraft")).unwrap_err();
        assert!(err.contains("escapes the install tree"), "{err}");
        std::fs::remove_file(staged.join("bin/wordcraft")).unwrap();
        std::fs::remove_dir(staged.join("bin")).unwrap();
        std::os::unix::fs::symlink(dir.path(), staged.join("bin")).unwrap();
        let err = linux::make_runnable_within(&staged, &staged.join("bin/victim")).unwrap_err();
        assert!(err.contains("escapes the install tree"), "{err}");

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
            linux::install_command(PackageKind::Deb, false),
            Some(&["apt-get", "-o", "DPkg::Lock::Timeout=60", "install", "-y", "--allow-downgrades", "--reinstall"][..])
        );
        assert_eq!(linux::install_command(PackageKind::Flatpak, false), None);
        assert_eq!(linux::install_command_with(PackageKind::Rpm, false, |t| t == "dnf"), Some(&["dnf", "install", "-y"][..]));
        assert_eq!(linux::install_command_with(PackageKind::Rpm, true, |t| t == "dnf"), Some(&["dnf", "reinstall", "-y"][..]));
        assert_eq!(
            linux::install_command_with(PackageKind::Rpm, true, |t| t == "zypper"),
            Some(&["zypper", "--non-interactive", "install", "--allow-unsigned-rpm", "--force"][..])
        );
        assert_eq!(linux::install_command_with(PackageKind::Rpm, true, |_| false), Some(&["rpm", "-U", "--replacepkgs"][..]));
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

    /// A folder with a stand-in for each package tool, which writes the contents of the last file
    /// it is given to `installed` beside it.
    #[cfg(target_os = "linux")]
    fn package_tools() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for tool in ["apt-get", "dnf", "zypper", "rpm", "pacman"] {
            let path = dir.path().join(tool);
            std::fs::write(&path, "#!/bin/sh\nfor file do :; done\ncat \"$file\" > \"${0%/*}/installed\"\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    }

    /// `file` as a download that passed its checksum, without reading it.
    #[cfg(target_os = "linux")]
    fn checked_as(file: &str) -> Checked {
        Checked { file: file.into(), sha256: "0".repeat(64), size: 1 }
    }

    /// A package tool's command line, and the downloads it is for.
    #[cfg(target_os = "linux")]
    type StepCommand = (Vec<String>, Vec<String>);

    /// The package tool's command line in a root step's arguments (the tool by name), and the
    /// downloads the step copies for it, sorted.
    #[cfg(target_os = "linux")]
    fn step_command(args: &[&std::ffi::OsStr]) -> StepCommand {
        let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[..2], ["/bin/sh", "-c"]);
        let (targets, command) = args[5..].split_at(args[4].parse().unwrap());
        let mut command = command.to_vec();
        command[0] = Path::new(&command[0]).file_name().unwrap().to_string_lossy().into_owned();
        let mut files: Vec<String> = targets.iter().map(|t| t.splitn(3, ' ').nth(2).unwrap().to_string()).collect();
        files.sort();
        (command, files)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_package_changed_while_the_password_prompt_is_open_is_not_installed() {
        let tools = package_tools();
        let (dirs, installed) = ([tools.path().to_str().unwrap()], tools.path().join("installed"));
        let queue = crate::queue::Queue::new();
        let file = tools.path().join("app.pkg");
        for kind in [PackageKind::Deb, PackageKind::Rpm, PackageKind::ArchPkg] {
            for prompt in [None, Some("changed")] {
                std::fs::write(&file, "checked").unwrap();
                let download = Checked::new(&file, &crate::http::sha256_file(&file).unwrap()).unwrap();
                let run = |args: &[&std::ffi::OsStr]| {
                    if let Some(text) = prompt {
                        std::fs::write(&file, text).unwrap();
                    }
                    root_outcome(std::process::Command::new(args[0]).args(&args[1..]).status().unwrap().code())
                };
                let root = linux::Root { queue: &queue, run: &run, dirs: &dirs };
                let _ = std::fs::remove_file(&installed);
                let result = linux::install_package_via(&root, kind, &download, None, None, &Stop::default(), &mut |_| ());
                if prompt.is_some() {
                    assert_eq!(result, root_outcome(Some(root_step::CHANGED)), "{kind:?}");
                    assert!(!installed.exists(), "{kind:?}");
                } else {
                    assert_eq!(result, Ok(()), "{kind:?}");
                    assert_eq!(std::fs::read_to_string(&installed).unwrap(), "checked", "{kind:?}");
                }
            }
        }
        // `dnf reinstall` runs outside the shared call, through the same check.
        std::fs::write(&file, "changed").unwrap();
        let _ = std::fs::remove_file(&installed);
        let changed = checked_as(file.to_str().unwrap());
        let run = |args: &[&std::ffi::OsStr]| root_outcome(std::process::Command::new(args[0]).args(&args[1..]).status().unwrap().code());
        let root = linux::Root { queue: &queue, run: &run, dirs: &dirs };
        let result = linux::install_as_root_alone(&root, &["dnf", "reinstall", "-y"], &changed, None, &Stop::default(), &mut |_| ());
        assert_eq!(result, root_outcome(Some(root_step::CHANGED)));
        assert!(!installed.exists());
    }

    /// Installs two `.deb` files that reach the installer together (both wait behind a running
    /// install), with a stand-in for `pkexec` that exits with `code`. Returns every package tool's
    /// command line that reached it with its downloads, and each job's result.
    #[cfg(target_os = "linux")]
    fn two_debs_through_pkexec(code: i32) -> (Vec<StepCommand>, Vec<Result<(), String>>) {
        use std::sync::{Mutex, mpsc};
        let tools = package_tools();
        let queue = crate::queue::Queue::new();
        let ran = Mutex::new(Vec::new());
        let run = |args: &[&std::ffi::OsStr]| {
            ran.lock().unwrap().push(step_command(args));
            root_outcome(Some(code))
        };
        let root = linux::Root { queue: &queue, run: &run, dirs: &[tools.path().to_str().unwrap()] };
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
                    linux::install_package_via(root, PackageKind::Deb, &checked_as(file), None, None, &Stop::default(), &mut phase)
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
        let (command, files) = &ran[0];
        assert_eq!(*command, ["apt-get", "-o", "DPkg::Lock::Timeout=60", "install", "-y", "--allow-downgrades", "--reinstall"]);
        assert_eq!(*files, ["/downloads/a.deb", "/downloads/b.deb"]);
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

        let tools = package_tools();
        let queue = crate::queue::Queue::new();
        let ran = Mutex::new(Vec::new());
        let run = |args: &[&std::ffi::OsStr]| {
            ran.lock().unwrap().push(step_command(args));
            root_outcome(Some(0))
        };
        let root = linux::Root { queue: &queue, run: &run, dirs: &[tools.path().to_str().unwrap()] };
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
                        linux::install_package_via(root, PackageKind::Deb, &checked_as(file), None, Some(gather), &Stop::default(), &mut |_| ())
                    })
                })
                .collect();
            jobs.into_iter().map(|job| job.join().unwrap()).collect::<Vec<_>>()
        });
        let calls = ran.into_inner().unwrap();
        assert_eq!(calls.len(), 1, "one call for the whole batch: {calls:?}");
        let (command, files) = &calls[0];
        assert_eq!(*command, ["apt-get", "-o", "DPkg::Lock::Timeout=60", "install", "-y", "--allow-downgrades", "--reinstall"]);
        assert_eq!(*files, ["/downloads/a.deb", "/downloads/b.deb"]);
        assert_eq!(results, vec![Ok(()), Ok(())]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rpm_identity_requires_exact_epoch_version_release_and_arch_for_reinstall() {
        let installed = "photocraft\t(none)\t1.0.0\t1.fc43\tx86_64\n";
        assert!(linux::rpm_identity_matches("photocraft\t(none)\t1.0.0\t1.fc43\tx86_64\n", installed));
        // A newer RPM release (`1.0.0-2` over `1.0.0-1`) must not select `dnf reinstall`.
        assert!(!linux::rpm_identity_matches("photocraft\t(none)\t1.0.0\t2.fc43\tx86_64\n", installed));
        assert!(!linux::rpm_identity_matches("photocraft\t(none)\t1.0.0\t1.fc43\taarch64\n", installed));
        assert!(!linux::rpm_identity_matches("photocraft\t1\t1.0.0\t1.fc43\tx86_64\n", installed));
        // Multilib installed list still matches when any installed entry matches.
        let multilib = "photocraft\t(none)\t1.0.0\t1.fc43\ti686\nphotocraft\t(none)\t1.0.0\t1.fc43\tx86_64\n";
        assert!(linux::rpm_identity_matches("photocraft\t(none)\t1.0.0\t1.fc43\tx86_64\n", multilib));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dnf_reinstall_jobs_run_separately_with_independent_outcomes() {
        use std::sync::{Barrier, Mutex};

        let tools = package_tools();
        let queue = crate::queue::Queue::new();
        let ran = Mutex::new(Vec::new());
        let run = |args: &[&std::ffi::OsStr]| {
            let (command, files) = step_command(args);
            let fail = files.iter().any(|f| f == "/downloads/b.rpm");
            ran.lock().unwrap().push((command, files));
            if fail { Err("reinstall failed".into()) } else { Ok(()) }
        };
        let root = linux::Root { queue: &queue, run: &run, dirs: &[tools.path().to_str().unwrap()] };
        let entered = Barrier::new(2);
        let release = Barrier::new(2);
        let (waiting, arrivals) = std::sync::mpsc::channel();
        let results = std::thread::scope(|scope| {
            // Hold the queue busy so both reinstall jobs queue up behind it.
            let holder = scope.spawn(|| {
                queue.alone(&|| false, &mut |_| (), || {
                    entered.wait();
                    release.wait();
                });
            });
            entered.wait();
            let a = scope.spawn(|| {
                linux::install_as_root_alone(
                    &root,
                    &["dnf", "reinstall", "-y"],
                    &checked_as("/downloads/a.rpm"),
                    None,
                    &Stop::default(),
                    &mut |phase| {
                        if matches!(phase, JobPhase::Waiting) {
                            let _ = waiting.send(());
                        }
                    },
                )
            });
            let b = scope.spawn(|| {
                linux::install_as_root_alone(
                    &root,
                    &["dnf", "reinstall", "-y"],
                    &checked_as("/downloads/b.rpm"),
                    None,
                    &Stop::default(),
                    &mut |phase| {
                        if matches!(phase, JobPhase::Waiting) {
                            let _ = waiting.send(());
                        }
                    },
                )
            });
            let both_waited = (0..2).all(|_| arrivals.recv_timeout(std::time::Duration::from_secs(5)).is_ok());
            release.wait();
            holder.join().unwrap();
            assert!(both_waited, "both jobs must observe the occupied queue before it is released");
            (a.join().unwrap(), b.join().unwrap())
        });
        let calls = ran.into_inner().unwrap();
        assert_eq!(calls.len(), 2, "each dnf reinstall must run on its own: {calls:?}");
        assert!(calls.iter().all(|(command, files)| *command == ["dnf", "reinstall", "-y"] && files.len() == 1));
        assert_eq!(results, (Ok(()), Err("reinstall failed".into())));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn flatpak_bundle_install_failure_reports_clean_error() {
        if !crate::process::is_flatpak_available() {
            return;
        }
        let queue = crate::queue::Queue::new();
        let root = linux::Root { queue: &queue, run: &|_| Ok(()), dirs: &SYSTEM_BIN_DIRS };
        let result = linux::install_package_via(
            &root,
            PackageKind::Flatpak,
            &checked_as("/nonexistent/file.flatpak"),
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
    #[test]
    fn a_found_appimage_whose_marked_menu_entry_runs_it_is_updated_as_the_launchers_own() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("share");
        let folder = root.path().join("Applications");
        std::fs::create_dir_all(&folder).unwrap();
        let old = folder.join("wordcraft-0.2.0-linux-x86_64.AppImage");
        std::fs::write(&old, b"old").unwrap();
        // Another copy of the launcher installed it, and its record isn't this launcher's.
        linux::integrate_into(&data, app, &old, &[], None);

        let adopted = linux::adopt_in(&data, &folder, app, &old).expect("the launcher's own entry runs it");
        let download = root.path().join("download.AppImage");
        std::fs::write(&download, b"new").unwrap();
        let (new, replaced) =
            linux::install_appimage(&download, "wordcraft-0.3.0-linux-x86_64.AppImage", Some(&folder), Some(&adopted), false).unwrap();
        linux::integrate_into(&data, app, &new, &replaced, Some(&adopted));

        assert!(new.is_file());
        assert!(!old.exists(), "the replaced copy goes once the new one is in place");
        assert!(matches!(linux::entry_runs_in(&data, app, &new), Ok(true)), "the menu opens the new copy");
        assert_eq!(linux::adopted_outcome_in(&data, app, &old, &new), None, "nothing to report");

        // What didn't go through is told, not taken for success: a menu entry that still opens the
        // removed copy, an old copy that is still there, an entry that can't be read.
        linux::integrate_into(&data, app, &old, &[], None);
        assert_eq!(linux::adopted_outcome_in(&data, app, &old, &new), Some((None, Some(false))));
        std::fs::write(&old, b"old").unwrap();
        assert_eq!(linux::adopted_outcome_in(&data, app, &old, &new), Some((Some(old.clone()), Some(false))));
        std::fs::write(data.join("applications/ai.storyteller.wordcraft.desktop"), b"\xff\xfe").unwrap();
        assert_eq!(linux::adopted_outcome_in(&data, app, &old, &new), Some((Some(old.clone()), None)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_found_appimage_the_launcher_cannot_show_it_wrote_is_not_its_own() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("share");
        let desktop = data.join("applications/ai.storyteller.wordcraft.desktop");
        std::fs::create_dir_all(desktop.parent().unwrap()).unwrap();
        let folder = root.path().join("Applications");
        let elsewhere = root.path().join("AppImages");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let entry = |runs: &Path, marked: bool| {
            let marker = if marked { crate::desktop_entry::MARKER } else { "" };
            std::fs::write(&desktop, format!("[Desktop Entry]\nExec=\"{}\" %F\n{marker}\n", runs.display())).unwrap();
        };
        let found = folder.join("wordcraft-0.2.0-linux-x86_64.AppImage");
        std::fs::write(&found, b"old").unwrap();

        // The entry the app's own AppImage writes for itself carries no marker.
        entry(&found, false);
        assert!(linux::adopt_in(&data, &folder, app, &found).is_none());
        // A marked entry that runs another file.
        entry(&folder.join("wordcraft-0.1.0-linux-x86_64.AppImage"), true);
        assert!(linux::adopt_in(&data, &folder, app, &found).is_none());
        entry(&found, true);
        assert!(linux::adopt_in(&data, &folder, app, &found).is_some(), "the launcher's own copy");
        // Outside the launcher's AppImage folder.
        let away = elsewhere.join("wordcraft-0.2.0-linux-x86_64.AppImage");
        std::fs::write(&away, b"old").unwrap();
        entry(&away, true);
        assert!(linux::adopt_in(&data, &folder, app, &away).is_none());
        // A link, even to a file the entry would run.
        let link = folder.join("wordcraft-0.2.1-linux-x86_64.AppImage");
        std::os::unix::fs::symlink(&away, &link).unwrap();
        entry(&link, true);
        assert!(linux::adopt_in(&data, &folder, app, &link).is_none());
        // A name the launcher never gives a release AppImage.
        let renamed = folder.join("wordcraft.AppImage");
        std::fs::write(&renamed, b"old").unwrap();
        entry(&renamed, true);
        assert!(linux::adopt_in(&data, &folder, app, &renamed).is_none());
        // A menu entry that is a link is not read.
        entry(&found, true);
        let real = root.path().join("real.desktop");
        std::fs::rename(&desktop, &real).unwrap();
        std::os::unix::fs::symlink(&real, &desktop).unwrap();
        assert!(linux::adopt_in(&data, &folder, app, &found).is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_menu_entry_that_cannot_be_read_is_told_from_one_that_runs_something_else() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("share");
        let desktop = data.join("applications/ai.storyteller.wordcraft.desktop");
        let program = root.path().join("wordcraft-0.3.0-linux-x86_64.AppImage");
        std::fs::write(&program, b"").unwrap();

        assert!(matches!(linux::entry_runs_in(&data, app, &program), Ok(false)), "no entry runs nothing");
        linux::integrate_into(&data, app, &program, &[], None);
        assert!(matches!(linux::entry_runs_in(&data, app, &program), Ok(true)));
        assert!(matches!(linux::entry_runs_in(&data, app, &root.path().join("another.AppImage")), Ok(false)));
        // What an entry that is not text runs is not known: that is not "runs something else".
        std::fs::write(&desktop, b"\xff\xfe\xfd").unwrap();
        assert!(linux::entry_runs_in(&data, app, &program).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn menu_entry_matching_handles_symlinked_home_like_fedora_atomic() {
        let app = CraftApp::by_id("wordcraft").unwrap();
        let root = tempfile::tempdir().unwrap();
        let real_home = root.path().join("var/home/user");
        let real_apps = real_home.join("Applications");
        std::fs::create_dir_all(&real_apps).unwrap();
        let sym_home = root.path().join("home_link");
        std::os::unix::fs::symlink(&real_home, &sym_home).unwrap();

        let old_via_real = real_apps.join("wordcraft-0.3.0-linux-x86_64.AppImage");
        let old_via_sym = sym_home.join("Applications/wordcraft-0.3.0-linux-x86_64.AppImage");
        let new_via_sym = sym_home.join("Applications/wordcraft-0.4.0-linux-x86_64.AppImage");
        std::fs::write(&old_via_real, b"").unwrap();
        std::fs::write(&new_via_sym, b"").unwrap();

        let data = root.path().join("share");
        let desktop = data.join("applications/ai.storyteller.wordcraft.desktop");
        std::fs::create_dir_all(desktop.parent().unwrap()).unwrap();
        // Unmarked desktop entry written by AppRun using canonical `/var/home/...` path.
        let app_run_entry = format!("[Desktop Entry]\nType=Application\nName=WordCraft\nExec=\"{}\" %F\n", old_via_real.display());
        std::fs::write(&desktop, &app_run_entry).unwrap();

        // `entry_runs_in` recognizes the symlinked path as the same AppImage.
        assert!(matches!(linux::entry_runs_in(&data, app, &old_via_sym), Ok(true)));

        // Updating replaces the unmarked entry when `replaced` carries the symlinked path.
        linux::integrate_into(&data, app, &new_via_sym, std::slice::from_ref(&old_via_sym), None);
        assert!(desktop_entry_is_ours(&desktop), "update must replace AppRun's canonical-path entry");
        assert!(matches!(linux::entry_runs_in(&data, app, &new_via_sym), Ok(true)));

        // Uninstalling removes the entry even if the AppImage file was already deleted and the
        // entry held the canonical path while uninstall receives the symlinked path.
        std::fs::write(&desktop, &app_run_entry).unwrap();
        std::fs::remove_file(&old_via_real).unwrap();
        linux::unintegrate_from(&data, app, &old_via_sym, None);
        assert!(!desktop.exists(), "uninstall must remove unmarked entry whose canonical Exec matches removed symlinked AppImage");

        // Relative paths (e.g. bare `Exec=wordcraft.AppImage` resolved via PATH) must not match
        // an absolute path through the current working directory.
        let cwd_file = std::env::current_dir().unwrap().join("Cargo.toml");
        if cwd_file.is_file() {
            assert!(!linux::same_program_path(Path::new("Cargo.toml"), &cwd_file));
            assert!(!linux::same_program_path(&cwd_file, Path::new("./Cargo.toml")));
        }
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
    fn freebsd_tarball_updates_prefer_pkg_and_pkg_updates_never_overlay_a_tarball() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let old = record("1.0.0", PackageKind::TarGz, "/usr/local/bin/photocraft".into(), vec![], true);
        let mut installed = Installed {
            version: None,
            source: InstallSource::Launcher,
            location: old.path.display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let both = [PackageKind::FreeBsdPkg, PackageKind::TarGz];
        assert_eq!(choose_kinds_with(app, Some(&installed), Some(&old), &[PackageKind::TarGz], &both, false), both);
        installed.source = InstallSource::FreeBsdPkg;
        assert_eq!(choose_kinds_with(app, Some(&installed), None, &[], &both, false), [PackageKind::FreeBsdPkg]);
        assert!(choose_kinds_with(app, Some(&installed), None, &[], &[PackageKind::TarGz], false).is_empty());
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
            batch: None,
            place: None,
            put_back: None,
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
            batch: None,
            place: None,
            put_back: None,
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
            batch: None,
            place: None,
            put_back: None,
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

    #[cfg(target_os = "linux")]
    mod pkcon {
        use std::ffi::OsStr;

        use artcraft_launcher_core::InstallSource;

        use super::linux::{PkconPlan, can_install_system, pkcon_completed, pkcon_outcome, pkcon_plan, removal_package, resolved_name};
        use super::*;

        fn installed(source: InstallSource, package: Option<&str>) -> Installed {
            Installed {
                version: None,
                source,
                location: String::new(),
                package: package.map(str::to_string),
                externally_managed: false,
                origin: None,
                installation: None,
            }
        }

        #[test]
        fn without_pkexec_only_a_usable_packagekit_plan_offers_system_packages() {
            assert!(can_install_system(true, false, true, || true));
            assert!(!can_install_system(true, false, true, || false));
            assert!(!can_install_system(true, false, false, || true));
            assert!(!can_install_system(false, true, true, || true));
            assert!(can_install_system(true, true, true, || panic!("a download is possible without probing PackageKit")));
        }

        #[test]
        fn nightly_removal_requires_the_matching_adapter_and_never_enables_a_stable_upgrade() {
            let app = CraftApp::by_id("photocraft").unwrap();
            let adapter = crate::nightly_profile::Adapter::PhotoCraftLinuxV1;
            for source in [InstallSource::Deb, InstallSource::Rpm] {
                let nightly = installed(source, Some("photocraft-nightly"));
                assert_eq!(removal_package(app, &nightly, Some(adapter)).as_deref(), Some("photocraft-nightly"));
                assert_eq!(removal_package(app, &nightly, None), None);
                assert_eq!(removal_package(CraftApp::by_id("filmcraft").unwrap(), &nightly, Some(adapter)), None);
                assert!(matches!(pkcon_plan(true, Some(&nightly), Some("Available photocraft-2.amd64".into()), app), PkconPlan::Download));
                assert!(matches!(pkcon_plan(true, Some(&nightly), Some("Available photocraft-nightly-2.amd64".into()), app), PkconPlan::Download));
                for other in ["photocraft", "other-nightly", "--help"] {
                    assert_eq!(removal_package(app, &installed(source, Some(other)), Some(adapter)), None);
                }
            }
        }

        #[test]
        fn resolve_reads_the_package_name_out_of_pkcons_output() {
            let photo = CraftApp::by_id("photocraft").unwrap();
            let names = crate::packages::candidate_names(photo, InstallSource::Deb);
            for hit in [
                // pkcon 1.2 with its output piped: state word, then name-version.arch, then origin.
                "Results:\ninstalled    photocraft-0.6.0-1.x86_64 (fedora)\n",
                // On a terminal it keeps name-version.arch in its own column, the summary after it.
                "Results:\ninstalled\tphotocraft-0.6.0-1.x86_64 (fedora)\tPhotoCraft\n",
                // Newer clients: a state symbol, then the name, then the version.
                "Results:\ni photocraft 0.6.0-1.x86_64 [fedora]\n",
            ] {
                assert_eq!(resolved_name(hit, &names), Some("photocraft"), "{hit}");
            }
            // The bundle id is a candidate of its own, and a translated state word is never one.
            let bundle = "Results:\navailable   ai.storyteller.photocraft-0.6.0-1.noarch (updates)\n";
            assert_eq!(resolved_name(bundle, &names), Some("ai.storyteller.photocraft"));
            // A miss: the header, and nothing that names a package.
            for miss in ["", "Results:\n", "Querying\nFinished\n"] {
                assert_eq!(resolved_name(miss, &names), None, "{miss}");
            }
            // A sibling package shares the stem but is not the app: only a version may
            // follow the dash.
            assert_eq!(resolved_name("Results:\navailable   photocraft-data-1.0.x86_64 (repo)\n", &names), None);
            assert_eq!(resolved_name("Results:\navailable   otherpkg-1.0 (repo) Pdf tools, once photocraft\n", &["photocraft".to_string()]), None);
            // A summary that names another candidate of the same app is not a package line.
            let pdf = vec!["pdfcraft".to_string(), "ai.storyteller.pdfcraft".to_string()];
            let summary = "Results:\navailable   ai.storyteller.pdfcraft 0.3.0-1 (updates) Pdf tools, once printcraft\n";
            assert_eq!(resolved_name(summary, &pdf), Some("ai.storyteller.pdfcraft"));
            // Both candidates there: the first one, so the install names a single package.
            let both = "Results:\navailable   ai.storyteller.photocraft-1 (updates)\ninstalled   photocraft-0.6.0 (fedora)\n";
            assert_eq!(resolved_name(both, &names), Some("photocraft"));
        }

        #[test]
        fn updates_need_an_available_row_for_the_installed_package() {
            let app = CraftApp::by_id("photocraft").unwrap();
            // Synthetic rows in the console format documented in PackageKit/PackageKit#734.
            for source in [InstallSource::Deb, InstallSource::Rpm] {
                let copy = installed(source, Some("photocraft"));
                let plan = |out: &str| pkcon_plan(true, Some(&copy), Some(out.into()), app);
                for miss in [
                    "Installed   \tphotocraft-1.0-1.amd64 (auto:local)",
                    "installed photocraft-1.x86_64 (installed:updates)",
                    "i photocraft 1.x86_64 [local]",
                    "Available ai.storyteller.photocraft-2.noarch (repo)",
                    "Available photocraft-data-2.noarch (repo) photocraft",
                ] {
                    assert!(matches!(plan(miss), PkconPlan::Download), "{miss}");
                }
                let mixed = "Installed photocraft-1.amd64 (local)\nAvailable   \tphotocraft-2.amd64 (repo)";
                assert!(matches!(plan(mixed), PkconPlan::Upgrade(name) if name == "photocraft"));
            }
        }

        #[test]
        fn packagekit_takes_the_distros_package_and_otherwise_steps_aside() {
            let app = CraftApp::by_id("photocraft").unwrap();
            let plan = |pkcon, installed: Option<&Installed>, resolved: Option<String>| match pkcon_plan(pkcon, installed, resolved, app) {
                PkconPlan::Upgrade(name) => format!("upgrade {name}"),
                PkconPlan::Install(name) => format!("install {name}"),
                PkconPlan::Download => "download".to_string(),
            };
            // Without PackageKit nothing changes, distro package or not.
            let deb = installed(InstallSource::Deb, Some("photocraft"));
            assert_eq!(plan(false, Some(&deb), Some("Available photocraft-2.amd64".into())), "download");
            // A package installed from a file may have no repository candidate.
            let rpm = installed(InstallSource::Rpm, Some("photocraft"));
            let unnamed = installed(InstallSource::Deb, None);
            assert_eq!(plan(true, Some(&deb), None), "download");
            assert_eq!(plan(true, Some(&rpm), None), "download");
            assert_eq!(plan(true, Some(&unnamed), Some("available photocraft-2.amd64 (repo)".into())), "upgrade photocraft");
            // Nothing installed and the distro carries the app: its package, not the download.
            assert_eq!(plan(true, None, Some("photocraft".into())), "install photocraft");
            let unrelated = installed(InstallSource::Rpm, Some("otherpkg"));
            assert_eq!(plan(true, Some(&unrelated), Some("Available otherpkg-2.amd64\nAvailable photocraft-2.amd64".into())), "download");
            assert_eq!(plan(true, None, Some("otherpkg".into())), "download");
            // A distro carrying the app neither installed nor available: the old flow.
            assert_eq!(plan(true, None, None), "download");
            // An AppImage or Flatpak is updated in place, never doubled by a distro
            // package beside it (detection keeps reporting the old copy first).
            let appimage = installed(InstallSource::AppImage, None);
            assert_eq!(plan(true, Some(&appimage), Some("photocraft".into())), "download");
            let flatpak = installed(InstallSource::Flatpak, None);
            assert_eq!(plan(true, Some(&flatpak), Some("photocraft".into())), "download");
        }

        #[test]
        fn a_shared_result_must_account_for_each_target() {
            // Synthetic rows in the console format shown in QubesOS/qubes-issues#10954.
            for (action, state) in [("install", "Installed"), ("update", "Updated"), ("remove", "Removed")] {
                let args = ["-y", action, "photocraft", "filmcraft"].map(OsStr::new);
                let partial = format!("Package:\tfilmcraft-1.amd64\nResults:\n{state} photocraft-1.amd64 (repo)\n");
                for extra in
                    ["", "Available filmcraft-1.amd64", "Installed filmcraft-data-1.amd64 (repo) filmcraft", "Installed filmcraft.tools-1.amd64"]
                {
                    assert!(pkcon_completed(&args, Some(0), &format!("{partial}{extra}")).is_err());
                }
                let full = format!("{partial}{state} filmcraft-1.amd64 (repo)\n");
                assert_eq!(pkcon_completed(&args, Some(0), &full), Ok(true));
                assert!(pkcon_completed(&args, Some(0), &format!("Package not found: filmcraft\n{full}")).is_err());
            }
        }

        #[test]
        fn only_a_clean_update_noop_can_omit_batch_results() {
            let args = ["-y", "update", "photocraft", "filmcraft"].map(OsStr::new);
            let noop = "Status: Finished\nResults:\nThere are no packages to update.\n";
            assert_eq!(pkcon_completed(&args, Some(5), noop), Ok(true));
            assert!(pkcon_completed(&args, Some(0), noop).is_err());
            assert!(pkcon_completed(&args, Some(5), "The package is already installed.").is_err());
            for action in ["install", "remove"] {
                let other = ["-y", action, "photocraft", "filmcraft"].map(OsStr::new);
                assert!(pkcon_completed(&other, Some(5), noop).is_err());
            }
            for extra in ["Package not found: filmcraft", "The transaction failed: repo-not-available", "Command failed: offline", "not-authorized"] {
                assert!(pkcon_completed(&args, Some(5), &format!("{extra}\n{noop}")).is_err());
                assert!(pkcon_completed(&args, Some(5), &format!("{noop}{extra}")).is_err());
            }
        }

        #[test]
        fn only_a_failed_startup_can_retry_an_install_or_update_as_a_download() {
            let masked = "Failed to contact PackageKit: Unit packagekit.service is masked.";
            for action in ["install", "update"] {
                let args = ["-y", action, "photocraft", "filmcraft"].map(OsStr::new);
                let result = |code, text: &str, pkexec, stopped| {
                    let queued = linux::pkcon_queue_result(pkcon_completed(&args, code, text));
                    linux::pkcon_installed(linux::shared_outcome(queued, 2), || pkexec, || stopped)
                };
                assert_eq!(result(Some(6), masked, true, false), Ok(false));
                assert!(result(Some(6), masked, false, false).is_err());
                assert_eq!(result(Some(6), masked, true, true), Err(CANCELLED.into()));
                assert_eq!(result(Some(1), "not-authorized", true, false), Err(CANCELLED.into()));
                assert!(result(Some(6), &format!("Status: Installing\n{masked}"), true, false).is_err());
                assert!(result(Some(0), "Results:\nInstalled photocraft-2.amd64", true, false).is_err());
                assert!(result(None, masked, true, false).is_err());
            }
        }

        #[test]
        fn daemon_activation_must_have_definitively_failed_before_removal() {
            let args = ["-y", "remove", "photocraft"].map(OsStr::new);
            // PackageKit activation diagnostics: gTile/gTile#283, RainCat1998/Bli-PiKVM#10 and meefik/linuxdeploy#247.
            let startup = "Failed to contact PackageKit: Error calling StartServiceByName for org.freedesktop.PackageKit: ";
            for reason in [
                "Unit packagekit.service is masked",
                "Unit packagekit.service is masked.",
                "GDBus.Error:org.freedesktop.systemd1.UnitMasked: Unit packagekit.service is masked.",
                "GDBus.Error:org.freedesktop.DBus.Error.Spawn.ExecFailed: Cannot launch daemon, file not found or permissions invalid",
            ] {
                let out = format!("{startup}{reason}");
                assert_eq!(pkcon_completed(&args, Some(6), &out), Ok(false));
                assert!(pkcon_completed(&args, Some(7), &out).is_err());
                assert!(pkcon_completed(&args, Some(6), &out.replace("org.freedesktop.PackageKit", "org.example.Other")).is_err());
                for extra in ["Status: Running", "The transaction failed: no-network", "not-authorized"] {
                    assert!(pkcon_completed(&args, Some(6), &format!("{extra}\n{out}")).is_err());
                    assert!(pkcon_completed(&args, Some(6), &format!("{out}\n{extra}")).is_err());
                }
            }
            for reason in ["Unit other.service is masked.", "Failed to activate service 'org.freedesktop.PackageKit': timed out", "Access denied"] {
                assert!(pkcon_completed(&args, Some(6), &format!("{startup}{reason}")).is_err());
            }
        }

        #[test]
        fn only_an_isolated_startup_failure_allows_native_removal() {
            let args = ["-y", "remove", "photocraft"].map(OsStr::new);
            let spawn_error = |kind: std::io::ErrorKind| linux::finish_pkcon(&args, Err(kind.into()));
            assert_eq!(spawn_error(std::io::ErrorKind::NotFound), Ok(false));
            assert!(spawn_error(std::io::ErrorKind::PermissionDenied).is_err());
            // Contact diagnostic reported in blue-systems/plamo-initial-dev_DEPRECATED#160.
            let unavailable = "Failed to contact PackageKit: Could not connect: No such file or directory";
            let finish = |code, text: &str| pkcon_completed(&args, code, text);
            assert_eq!(finish(Some(6), unavailable), Ok(false));
            let missing = "Failed to contact PackageKit: Error calling StartServiceByName for org.freedesktop.PackageKit: \
                           GDBus.Error:org.freedesktop.DBus.Error.ServiceUnknown: The name org.freedesktop.PackageKit was not provided by any .service files";
            assert_eq!(finish(Some(6), missing), Ok(false));
            assert!(finish(Some(6), &missing.replace("PackageKit was", "OtherService was")).is_err());
            assert_eq!(finish(Some(0), "Results:\nRemoved photocraft-1.amd64\n"), Ok(true));
            for code in [None, Some(5), Some(7), Some(126), Some(127)] {
                assert!(finish(code, unavailable).is_err());
            }
            for failure in [
                "Failed to contact PackageKit: Access denied",
                "Could not connect: No such file or directory",
                "Failed to set proxy",
                "The transaction failed: no-network",
                "Status: Waiting for authentication",
                "Results:",
            ] {
                assert!(finish(Some(6), failure).is_err());
                assert!(finish(Some(6), &format!("{failure}\n{unavailable}")).is_err());
                assert!(finish(Some(6), &format!("{unavailable}\n{failure}")).is_err());
            }
            assert_eq!(finish(Some(6), &format!("{unavailable}\nnot-authorized")), Err("cancelled".into()));
            assert!(finish(Some(5), "The package is already installed.").is_err());
            let app = CraftApp::by_id("photocraft").unwrap();
            for source in [InstallSource::Deb, InstallSource::Rpm] {
                for name in ["--help", "otherpkg", "photocraft-nightly"] {
                    assert_eq!(removal_package(app, &installed(source, Some(name)), None), None);
                }
            }
        }

        #[test]
        fn a_missing_target_fails_the_whole_pkcon_call_even_on_exit_zero() {
            // Synthetic piped output based on PackageKit/PackageKit#663.
            let success = "Status: Finished\nResults:\nInstalled photocraft-1.amd64 (repo)\n";
            for output in [format!("Package not found: filmcraft\n{success}"), format!("{success}Package not found: filmcraft\n")] {
                let result = linux::shared_outcome(pkcon_outcome(Some(0), &output), 2);
                let error = result.unwrap_err();
                assert!(error.contains("filmcraft") && failed_in_shared_call(&error));
            }
        }

        #[test]
        fn pkcon_exit_five_requires_one_unambiguous_result() {
            let framed = "Status:   Waiting in queue\nStatus:   Running\nStatus:   Finished\nResults:\nThere are no packages to update.\n";
            assert_eq!(pkcon_outcome(Some(5), framed), Ok(()));
            assert_eq!(pkcon_outcome(Some(5), "Results:\nThe package is already installed.\n"), Ok(()));
            for ambiguous in [
                format!("Status: Error\n{framed}"),
                format!("The transaction failed: repo-not-available\n{framed}"),
                format!("{framed}The transaction failed: no-network\n"),
                format!("{framed}The package is already installed.\n"),
                "Results:\nResults:\nThere are no packages to update.".into(),
            ] {
                assert!(pkcon_outcome(Some(5), &ambiguous).is_err(), "{ambiguous}");
            }
        }

        #[test]
        fn pkcons_exit_status_and_output_say_what_happened() {
            assert_eq!(pkcon_outcome(Some(0), "Results:\ninstalled   photocraft-1 (fedora)\n"), Ok(()));
            assert_eq!(pkcon_outcome(Some(5), "There are no packages to update.\n"), Ok(()));
            assert_eq!(pkcon_outcome(Some(5), "The package is already installed.\n"), Ok(()));
            for failure in ["", "The transaction failed: repo-not-available, offline", "repo-not-available\nThere are no packages to update."] {
                assert!(pkcon_outcome(Some(5), failure).is_err(), "{failure}");
            }
            // A dismissed password prompt is a cancellation, like pkexec's 126 and 127.
            let dismissed = "The transaction failed: not-authorized, Authorization failed: install packages\n";
            assert_eq!(pkcon_outcome(Some(7), dismissed), Err("cancelled".into()));
            // A failed transaction says so, with pkcon's reason in its own words.
            let failed = "Results:\nThe transaction failed: no-network, Cannot resolve host\n";
            assert_eq!(
                pkcon_outcome(Some(7), failed),
                Err("PackageKit stopped with error 7: The transaction failed: no-network, Cannot resolve host".into())
            );
            // Killed before it finished.
            assert_eq!(pkcon_outcome(None, ""), Err("the system installer was interrupted".into()));
            // Only the last line is the reason, and it never takes the message over.
            let long = format!("{}\n{}\n", "x".repeat(200), "y".repeat(200));
            let err = pkcon_outcome(Some(7), &long).unwrap_err();
            assert_eq!(err.matches('y').count(), 120, "{err}");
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
