//! Verified nightly discovery and the sole source-owned per-target admission token.
//! A raw release or descriptor cannot construct this token or redirect the stable installer.

use artcraft_launcher_core::{Asset, CraftApp, InstallSource, Installed, Os, PackageKind, Platform, Release};

use crate::http::Http;
use crate::manifest::Record;
use crate::nightly_profile::{self, Adapter};
use crate::paths::Paths;
#[cfg(windows)]
use std::path::Path;

#[derive(Clone, Debug)]
pub(crate) struct VerifiedArtifact {
    pub(crate) asset: Asset,
    pub(crate) kind: PackageKind,
    pub(crate) signature: Option<artcraft_launcher_core::nightly::Download>,
}

#[derive(Clone, Debug)]
pub(crate) struct VerifiedRelease {
    release: Release,
    adapter: Adapter,
    artifacts: Vec<VerifiedArtifact>,
}

impl VerifiedRelease {
    pub(crate) fn release(&self) -> &Release {
        &self.release
    }
    pub(crate) fn adapter(&self) -> Adapter {
        self.adapter
    }
    /// Pick the verified artifact to install or update.
    ///
    /// If already installed, keeps its installed format so updates never silently switch formats.
    /// Otherwise on Linux honors `preferred` from Settings when non-empty, else uses the
    /// Flatpak-first default order `[Flatpak, Deb, Rpm, ArchPkg, AppImage, TarGz]` filtered by
    /// available system kinds with `TarGz` always available as fallback.
    pub(crate) fn select(
        &self,
        preferred: &[PackageKind],
        existing: Option<&Installed>,
        record: Option<&Record>,
        system: &crate::install::SystemKinds,
    ) -> Option<&VerifiedArtifact> {
        let available: Vec<_> = self.artifacts.iter().map(|artifact| artifact.kind).collect();
        let kind = select_kind(&available, self.adapter.os(), preferred, existing, record, system)?;
        self.artifacts.iter().find(|artifact| artifact.kind == kind)
    }
}

/// One format policy for catalog eligibility and verified installs. This returns a kind only;
/// it cannot create descriptor, signature or installation authority.
pub(crate) fn select_kind(
    available: &[PackageKind],
    os: Os,
    preferred: &[PackageKind],
    existing: Option<&Installed>,
    record: Option<&Record>,
    system: &crate::install::SystemKinds,
) -> Option<PackageKind> {
    if os != Os::Linux {
        return available.first().copied();
    }
    if existing.is_some() || record.is_some() {
        let installed_kind = record.map(|r| r.kind).or_else(|| {
            existing.and_then(|e| match e.source {
                InstallSource::Flatpak => Some(PackageKind::Flatpak),
                InstallSource::Deb => Some(PackageKind::Deb),
                InstallSource::Rpm => Some(PackageKind::Rpm),
                InstallSource::Pacman => Some(PackageKind::ArchPkg),
                InstallSource::AppImage => Some(PackageKind::AppImage),
                _ => None,
            })
        })?;
        if installed_kind == PackageKind::ArchPkg && !system.can_pacman {
            return None;
        }
        return available.contains(&installed_kind).then_some(installed_kind);
    }
    let can_use = |kind: PackageKind| -> bool {
        if kind == PackageKind::ArchPkg { system.can_pacman } else { kind == PackageKind::TarGz || system.available.contains(&kind) }
    };
    if !preferred.is_empty()
        && let Some(found) =
            preferred.iter().copied().filter(|kind| can_use(*kind)).find_map(|kind| available.iter().copied().find(|available| *available == kind))
    {
        return Some(found);
    }
    const LINUX_DEFAULT_ORDER: [PackageKind; 6] =
        [PackageKind::Flatpak, PackageKind::Deb, PackageKind::Rpm, PackageKind::ArchPkg, PackageKind::AppImage, PackageKind::TarGz];
    LINUX_DEFAULT_ORDER.into_iter().filter(|kind| can_use(*kind)).find_map(|kind| available.iter().copied().find(|available| *available == kind))
}

fn collect_artifacts(
    app: &CraftApp,
    release: &Release,
    descriptor: &artcraft_launcher_core::nightly::Descriptor,
    platform: Platform,
) -> Result<Option<(Adapter, Vec<VerifiedArtifact>)>, String> {
    let mut matched_adapter = None;
    let mut artifacts = Vec::new();
    for artifact in &descriptor.artifacts {
        let Ok((adapter, kind)) = nightly_profile::adapter_for_artifact(app, release, artifact, platform) else {
            continue;
        };
        if let Some(prev) = matched_adapter
            && prev != adapter
        {
            return Err("The nightly descriptor mixes incompatible profile adapters for one platform.".into());
        }
        matched_adapter = Some(adapter);
        let asset = release
            .assets
            .iter()
            .find(|asset| asset.name == artifact.asset.name)
            .ok_or("The verified nightly payload is missing from the selected release.")?
            .clone();
        artifacts.push(VerifiedArtifact { asset, kind, signature: artifact.signature.clone() });
    }
    Ok(matched_adapter.map(|adapter| (adapter, artifacts)))
}

/// Only this function can create an installable release. Both independently published
/// checksums, the exact logical GitHub release and the typed profile row must agree.
pub(crate) fn verify(app: &CraftApp, mut release: Release, http: &Http, platform: Platform) -> Result<VerifiedRelease, String> {
    use artcraft_launcher_core::nightly::{MANIFEST_NAME, MAX_MANIFEST_BYTES};
    nightly_profile::admit_new(app, platform)?;
    if let Some(sums) = release.sums_asset() {
        let expected = format!("https://github.com/{}/releases/download/{}/{}", app.repo, release.tag, sums.name);
        if sums.url != expected || !artcraft_launcher_core::release::valid_file_name(&sums.name) {
            return Err("The nightly checksums are outside the selected catalog release.".into());
        }
        let text = http.get_text(&sums.url)?.ok_or("The nightly checksums are not published.")?;
        release.apply_sums(&artcraft_launcher_core::release::parse_sha256sums(&text));
    }
    let descriptor = release
        .assets
        .iter()
        .find(|asset| asset.name == MANIFEST_NAME)
        .ok_or("This nightly has no verified isolation descriptor; the stable copy was left alone.")?;
    if descriptor.size == 0 || descriptor.size > MAX_MANIFEST_BYTES as u64 || descriptor.sha256.is_none() {
        return Err("This nightly has no bounded, checksum-verifiable isolation descriptor.".into());
    }
    let expected = format!("https://github.com/{}/releases/download/{}/NIGHTLY.json", app.repo, release.tag);
    if descriptor.url != expected
        || !artcraft_launcher_core::release::download_url_under(&descriptor.url, &artcraft_launcher_core::release::download_prefix(app.repo))
    {
        return Err("The nightly descriptor is outside the selected catalog release.".into());
    }
    let body = http.get_bytes(&descriptor.url, MAX_MANIFEST_BYTES)?.ok_or("The nightly descriptor is not published.")?;
    let descriptor = artcraft_launcher_core::nightly::parse(&body, app, &release)?;
    let (adapter, artifacts) = collect_artifacts(app, &release, &descriptor, platform)?
        .ok_or("No verified separate-profile installation adapter is available for this nightly target.")?;
    Ok(VerifiedRelease { release, adapter, artifacts })
}

/// Both discovery and the legacy verifier use the current descriptor validator. A valid
/// descriptor without a source-owned matching row is unsupported, not an invalid descriptor.
pub(crate) fn verified_descriptor(app: &CraftApp, release: Release, body: &[u8], platform: Platform) -> Result<Option<VerifiedRelease>, String> {
    let descriptor = artcraft_launcher_core::nightly::parse(body, app, &release)?;
    let Some((adapter, artifacts)) = collect_artifacts(app, &release, &descriptor, platform)? else {
        return Ok(None);
    };
    Ok(Some(VerifiedRelease { release, adapter, artifacts }))
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
pub(crate) enum PendingPackageOp {
    Install { previous: Option<Record>, next: Record },
    Remove { record: Record },
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HostPackagePresence {
    Present,
    Absent,
    ProbeFailed(String),
}

#[cfg(target_os = "linux")]
fn pending_package_op_path(paths: &Paths, adapter: Adapter) -> std::path::PathBuf {
    paths.data.join(format!(".nightly-{}-pkg-op-v1.json", adapter.app()))
}

#[cfg(target_os = "linux")]
pub(crate) fn save_pending_package_op(paths: &Paths, adapter: Adapter, op: &PendingPackageOp) -> Result<(), String> {
    nightly_profile::validate_paths(paths)?;
    let path = pending_package_op_path(paths, adapter);
    nightly_profile::validate_file(&path)?;
    let bytes = serde_json::to_vec(op).map_err(|e| e.to_string())?;
    crate::paths::write_atomic(&path, &bytes)
}

#[cfg(target_os = "linux")]
pub(crate) fn load_pending_package_op(paths: &Paths, adapter: Adapter) -> Result<Option<PendingPackageOp>, String> {
    nightly_profile::validate_paths(paths)?;
    let path = pending_package_op_path(paths, adapter);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
        Ok(_) => {}
    }
    nightly_profile::validate_file(&path)?;
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map(Some).map_err(|e| format!("Unreadable pending nightly package operation: {e}"))
}

#[cfg(target_os = "linux")]
pub(crate) fn clear_pending_package_op(paths: &Paths, adapter: Adapter) {
    let path = pending_package_op_path(paths, adapter);
    let _ = std::fs::remove_file(path);
}

#[cfg(target_os = "linux")]
fn package_version_matches(kind: PackageKind, installed: &str, expected: &str) -> bool {
    use artcraft_launcher_core::version;
    let Some(expected) = version::parse(expected) else { return false };
    match kind {
        // The shared Arch producer joins the hyphen introducing a SemVer prerelease.
        PackageKind::ArchPkg => installed.trim().rsplit_once('-').is_some_and(|(upstream, _)| upstream == expected.to_string().replace('-', "")),
        PackageKind::Deb | PackageKind::Rpm => version::parse_package(installed).as_ref() == Some(&expected),
        PackageKind::Flatpak => version::parse(installed).as_ref() == Some(&expected),
        _ => false,
    }
}

#[cfg(target_os = "linux")]
fn classify_package_version(kind: PackageKind, installed: &str, expected: &str) -> HostPackagePresence {
    if package_version_matches(kind, installed, expected) {
        HostPackagePresence::Present
    } else {
        HostPackagePresence::ProbeFailed(format!(
            "The installed Nightly package version ({installed}) does not match {expected}; the pending operation was preserved."
        ))
    }
}

#[cfg(target_os = "linux")]
fn classify_flatpak_inventory(list: &str, id: &str, record: &Record) -> HostPackagePresence {
    for line in list.lines() {
        let mut columns = line.split_whitespace();
        if columns.next() == Some(id) {
            return columns.next().map_or_else(
                || HostPackagePresence::ProbeFailed("The installed Nightly Flatpak has no reported version.".into()),
                |version| classify_package_version(record.kind, version, &record.version),
            );
        }
    }
    HostPackagePresence::Absent
}

#[cfg(target_os = "linux")]
fn classify_dpkg_inventory(list: &str, id: &str, record: &Record) -> HostPackagePresence {
    for line in list.lines() {
        let mut fields = line.split('|');
        let name = fields.next().unwrap_or_default().split(':').next().unwrap_or_default();
        if name != id {
            continue;
        }
        return match (fields.next(), fields.next()) {
            (Some("installed"), Some(version)) => classify_package_version(record.kind, version, &record.version),
            (Some("not-installed" | "config-files"), _) => HostPackagePresence::Absent,
            (status, _) => HostPackagePresence::ProbeFailed(format!("The Nightly Debian package is in an incomplete state: {status:?}.")),
        };
    }
    HostPackagePresence::Absent
}

#[cfg(target_os = "linux")]
pub(crate) fn probe_host_package(adapter: Adapter, record: &Record) -> HostPackagePresence {
    use std::time::Duration;
    let timeout = Duration::from_secs(10);
    if record.kind == PackageKind::Flatpak {
        return match crate::process::capture_flatpak(&["list", "--user", "--app", "--arch=x86_64", "--columns=application,version"], timeout) {
            Some(list) => classify_flatpak_inventory(&list, &adapter.flatpak_id(), record),
            None => HostPackagePresence::ProbeFailed("Could not read the user-scope Flatpak inventory.".into()),
        };
    }
    if record.kind == PackageKind::Deb {
        return match crate::process::run("dpkg-query", &["-W", "-f", "${Package}|${db:Status-Status}|${Version}\n"], timeout) {
            Ok(list) => classify_dpkg_inventory(&list, &adapter.linux_system_package(record.kind), record),
            Err(error) => HostPackagePresence::ProbeFailed(error),
        };
    }
    // Ask package inventories, not the existence of a wrapper under /usr/bin.
    // Only a successful inventory can establish absence; a failed probe is indeterminate.
    let packages = match record.kind {
        PackageKind::Rpm => {
            crate::process::run("rpm", &["-qa", "--qf", "%{NAME}|%{VERSION}\n"], timeout).map(|list| crate::packages::parse_rpm(&list))
        }
        PackageKind::ArchPkg if crate::detect::linux::has_pacman_db() => {
            crate::process::run("pacman", &["-Q"], timeout).map(|list| crate::packages::parse_pacman(&list))
        }
        _ => return HostPackagePresence::ProbeFailed("Not a verifiable host package nightly installation.".into()),
    };
    match packages {
        Ok(packages) => {
            let name = adapter.linux_system_package(record.kind);
            match packages.iter().find(|(package, _)| package == &name) {
                Some((_, version)) => classify_package_version(record.kind, version, &record.version),
                None => HostPackagePresence::Absent,
            }
        }
        Err(error) => HostPackagePresence::ProbeFailed(error),
    }
}

#[cfg(target_os = "linux")]
fn reconcile_pending_op_with(
    paths: &Paths,
    adapter: Adapter,
    lease: &crate::nightly_transaction::Lease,
    probe: &mut dyn FnMut(&Record) -> HostPackagePresence,
) -> Result<Option<crate::manifest::Manifest>, String> {
    let Some(pending) = load_pending_package_op(paths, adapter)? else {
        return Ok(None);
    };
    let current_manifest = lease.manifest()?;
    let current = current_manifest.apps.get(adapter.app()).cloned();
    match pending {
        PendingPackageOp::Install { previous, next } => match probe(&next) {
            HostPackagePresence::Present => {
                adapter.validate_record(paths, &next)?;
                let updated = if current.as_ref() == Some(&next) {
                    current_manifest
                } else if current == previous {
                    lease.publish(previous.as_ref(), Some(&next))?
                } else {
                    return Err("The Nightly record changed during pending package recovery; the operation was preserved.".into());
                };
                clear_pending_package_op(paths, adapter);
                Ok(Some(updated))
            }
            HostPackagePresence::Absent => {
                clear_pending_package_op(paths, adapter);
                Ok(None)
            }
            HostPackagePresence::ProbeFailed(error) => {
                if let Some(previous) = previous.as_ref()
                    && current.as_ref() == Some(previous)
                    && probe(previous) == HostPackagePresence::Present
                {
                    // The prior version was positively verified; no new deployment happened.
                    clear_pending_package_op(paths, adapter);
                    return Ok(None);
                }
                Err(error)
            }
        },
        PendingPackageOp::Remove { record } => match probe(&record) {
            HostPackagePresence::Absent => {
                let updated = if current.as_ref() == Some(&record) { lease.publish(Some(&record), None)? } else { current_manifest };
                clear_pending_package_op(paths, adapter);
                Ok(Some(updated))
            }
            HostPackagePresence::Present => {
                clear_pending_package_op(paths, adapter);
                Ok(None)
            }
            HostPackagePresence::ProbeFailed(error) => Err(error),
        },
    }
}

/// Reconcile any interrupted Linux host-package install or removal for `adapter` using an
/// already-held lease.
#[cfg(target_os = "linux")]
pub(crate) fn reconcile_pending_package_op_with_lease(
    paths: &Paths,
    adapter: Adapter,
    lease: &crate::nightly_transaction::Lease,
) -> Result<Option<crate::manifest::Manifest>, String> {
    if !pending_package_op_path(paths, adapter).exists() {
        return Ok(None);
    }
    reconcile_pending_op_with(paths, adapter, lease, &mut |record| probe_host_package(adapter, record))
}

/// Reconcile any interrupted Linux host-package install or removal for `adapter` during startup
/// or detection. Fast-paths without acquiring a lease when no pending op file exists.
#[cfg(target_os = "linux")]
pub(crate) fn reconcile_pending_package_op(paths: &Paths, adapter: Adapter) -> Result<Option<crate::manifest::Manifest>, String> {
    if !pending_package_op_path(paths, adapter).exists() {
        return Ok(None);
    }
    let lease = crate::nightly_transaction::Lease::acquire(paths, adapter)?;
    reconcile_pending_op_with(paths, adapter, &lease, &mut |record| probe_host_package(adapter, record))
}

#[cfg(target_os = "linux")]
fn parse_flatpak_location(output: &str) -> Option<std::path::PathBuf> {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = std::path::PathBuf::from(trimmed);
    path.is_absolute().then_some(path)
}

/// Reveal an owned Nightly installation in the system file manager.
///
/// For user-scope Flatpak installations, resolves the deployment directory via
/// `flatpak info --user --show-location` instead of passing a bare app ID to `reveal`.
pub(crate) fn reveal(app: &CraftApp, record: &Record, paths: &Paths, platform: Platform) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if platform.os == Os::Linux && record.kind == PackageKind::Flatpak {
        let adapter = nightly_profile::for_app(app, platform)?;
        adapter.validate_record(paths, record)?;
        require_owned_host_package(probe_host_package(adapter, record))?;
        let id = adapter.flatpak_id();
        let output = crate::process::capture_flatpak(&["info", "--user", "--show-location", &id], std::time::Duration::from_secs(5))
            .ok_or("Could not determine the nightly Flatpak deployment folder.")?;
        let location = parse_flatpak_location(&output).ok_or("The nightly Flatpak deployment folder is unavailable.")?;
        return crate::process::open(location.as_os_str());
    }
    owned_installation(app, record, paths, platform)?;
    crate::process::reveal(&record.path)
}

#[cfg(target_os = "linux")]
fn installed_from_flatpak(adapter: Adapter, record: &Record) -> Installed {
    let id = adapter.flatpak_id();
    Installed {
        version: artcraft_launcher_core::version::parse(&record.version),
        source: InstallSource::Flatpak,
        location: id.clone(),
        package: Some(id),
        externally_managed: false,
        origin: None,
        installation: Some("user".into()),
    }
}

#[cfg(target_os = "linux")]
fn installed_from_linux_system(adapter: Adapter, record: &Record) -> Result<Installed, String> {
    let source = match record.kind {
        PackageKind::Deb => InstallSource::Deb,
        PackageKind::Rpm => InstallSource::Rpm,
        _ => InstallSource::Pacman,
    };
    let location = record.path.to_str().ok_or("The nightly program path cannot be represented without loss.")?.to_owned();
    Ok(Installed {
        version: artcraft_launcher_core::version::parse(&record.version),
        source,
        location,
        package: Some(adapter.linux_system_package(record.kind)),
        externally_managed: false,
        origin: None,
        installation: None,
    })
}

#[cfg(target_os = "linux")]
fn flatpak_run_args(adapter: Adapter, paths: &Paths, profile: &std::path::Path, files: &[String]) -> Result<Vec<String>, String> {
    let mut args = vec!["run".into(), "--user".into()];
    if let Some(profile_str) = profile.to_str()
        && !profile_str.contains(':')
    {
        args.push(format!("--filesystem={profile_str}"));
    }
    args.push(adapter.flatpak_id());
    args.extend(adapter.launch_arguments(paths, files)?);
    Ok(args)
}

#[cfg(target_os = "linux")]
fn require_owned_host_package(presence: HostPackagePresence) -> Result<(), String> {
    match presence {
        HostPackagePresence::Present => Ok(()),
        HostPackagePresence::Absent => Err("The recorded Nightly package is no longer installed.".into()),
        HostPackagePresence::ProbeFailed(error) => Err(error),
    }
}

/// Retained copies come only from the private manifest and known profile row. Host packages
/// must also match the exact recorded package identity and immutable version.
pub(crate) fn owned_installation(app: &CraftApp, record: &Record, paths: &Paths, platform: Platform) -> Result<Installed, String> {
    let adapter = nightly_profile::for_app(app, platform)?;
    adapter.validate_record(paths, record)?;
    #[cfg(target_os = "linux")]
    if adapter.os() == Os::Linux {
        match record.kind {
            PackageKind::Flatpak | PackageKind::Deb | PackageKind::Rpm | PackageKind::ArchPkg => {
                require_owned_host_package(probe_host_package(adapter, record))?;
                if record.kind == PackageKind::Flatpak {
                    return Ok(installed_from_flatpak(adapter, record));
                }
                if !record.path.is_file() {
                    return Err("The recorded nightly executable is missing.".into());
                }
                return installed_from_linux_system(adapter, record);
            }
            PackageKind::AppImage | PackageKind::TarGz => {}
            _ => return Err("This nightly package format is unsupported on Linux.".into()),
        }
    }
    if !record.path.is_file() {
        return Err("The recorded nightly executable is missing.".into());
    }
    #[cfg(windows)]
    if crate::detect::windows::executable_version(&record.path) != artcraft_launcher_core::version::parse(&record.version) {
        return Err("The retained program no longer matches its recorded nightly version; it was not opened.".into());
    }
    let location = record.path.to_str().ok_or("The nightly program path cannot be represented without loss.")?.to_owned();
    Ok(Installed {
        version: artcraft_launcher_core::version::parse(&record.version),
        source: InstallSource::Launcher,
        location,
        package: None,
        externally_managed: false,
        origin: None,
        installation: None,
    })
}

/// OFF preserves this operation: only an owned program and the fixed source-owned profile
/// selector are used. Caller filenames follow the literal option delimiter.
pub(crate) fn launch(
    app: &CraftApp,
    record: &Record,
    paths: &Paths,
    platform: Platform,
    files: &[String],
    stop: &crate::http::Stop,
) -> Result<(), String> {
    owned_installation(app, record, paths, platform)?;
    let adapter = nightly_profile::for_app(app, platform)?;
    adapter.validate_profile(paths)?;
    #[cfg(target_os = "linux")]
    if adapter.os() == Os::Linux {
        match record.kind {
            PackageKind::Flatpak => {
                stop.check()?;
                let profile = adapter.profile_root(paths)?;
                let _profile = crate::nightly_fs::Dir::ensure(&profile)?;
                adapter.validate_profile(paths)?;
                let mut cmd = crate::process::flatpak_command();
                cmd.args(flatpak_run_args(adapter, paths, &profile, files)?);
                return crate::process::spawn_observed(cmd);
            }
            PackageKind::Deb | PackageKind::Rpm | PackageKind::ArchPkg => {
                stop.check()?;
                let profile = adapter.profile_root(paths)?;
                let _profile = crate::nightly_fs::Dir::ensure(&profile)?;
                adapter.validate_profile(paths)?;
                return crate::process::launch_binary(&record.path, &adapter.launch_arguments(paths, files)?);
            }
            PackageKind::AppImage | PackageKind::TarGz => {}
            _ => return Err("This nightly package format is unsupported on Linux.".into()),
        }
    }
    let _program = crate::nightly_fs::Dir::open(&paths.apps().join(app.id))?;
    #[cfg(unix)]
    crate::nightly_unix::approve(adapter, paths, record)?;
    #[cfg(windows)]
    let _authenticated = {
        let root = crate::nightly_transaction::record_root(record, &paths.apps().join(app.id), &adapter.executable())?.to_path_buf();
        let files = record
            .files
            .iter()
            .map(|file| file.strip_prefix(&root).map(Path::to_path_buf).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        // Kept alive through CreateProcess: deny writes, replacement and deletion after approval.
        let held = crate::nightly_signing::authenticate_windows(adapter, &root, &files)?;
        // The handle now denies writes, replacement and deletion, so this version is the version of
        // the bytes that will start: a file swapped in before the hold fails here, before the
        // profile is created or any process starts. A version that cannot be read is a mismatch.
        if crate::detect::windows::executable_version(&record.path) != artcraft_launcher_core::version::parse(&record.version) {
            return Err("The Nightly program no longer matches its recorded version after its signature was checked; it was not started.".into());
        }
        held
    };
    stop.check()?;
    let profile = adapter.profile_root(paths)?;
    let _profile = crate::nightly_fs::Dir::ensure(&profile)?;
    adapter.validate_profile(paths)?;
    crate::process::launch_binary(&record.path, &adapter.launch_arguments(paths, files)?)
}

#[cfg(target_os = "linux")]
fn remove_linux_package_with(
    paths: &Paths,
    adapter: Adapter,
    record: &Record,
    probe: &mut dyn FnMut(&Record) -> HostPackagePresence,
    uninstall: &mut dyn FnMut() -> Result<(), String>,
    commit: &mut dyn FnMut() -> Result<(), String>,
) -> Result<(), String> {
    adapter.validate_record(paths, record)?;
    let pending_remove = matches!(load_pending_package_op(paths, adapter)?, Some(PendingPackageOp::Remove { record: pending }) if pending == *record);
    match probe(record) {
        HostPackagePresence::ProbeFailed(error) => return Err(error),
        HostPackagePresence::Absent => {
            if !pending_remove {
                return Err("The recorded nightly package is no longer installed.".into());
            }
            commit()?;
            clear_pending_package_op(paths, adapter);
            return Ok(());
        }
        HostPackagePresence::Present => {}
    }
    save_pending_package_op(paths, adapter, &PendingPackageOp::Remove { record: record.clone() })?;
    uninstall()?;
    commit()?;
    clear_pending_package_op(paths, adapter);
    Ok(())
}

/// Removal is program-only. Persistent profiles live outside this directory and are never
/// included in the recorded portable files; there is no stable/OS uninstall fallback.
pub(crate) fn remove(
    app: &CraftApp,
    record: &Record,
    paths: &Paths,
    platform: Platform,
    stop: &crate::http::Stop,
    lease: &crate::nightly_transaction::Lease,
    commit: &mut dyn FnMut() -> Result<(), String>,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if platform.os == Os::Linux && matches!(record.kind, PackageKind::Flatpak | PackageKind::Deb | PackageKind::Rpm | PackageKind::ArchPkg) {
        let adapter = nightly_profile::for_app(app, platform)?;
        stop.check()?;
        return remove_linux_package_with(
            paths,
            adapter,
            record,
            &mut |rec| probe_host_package(adapter, rec),
            &mut || match record.kind {
                PackageKind::Flatpak => {
                    let id = adapter.flatpak_id();
                    let output = crate::process::flatpak_command()
                        .args(["uninstall", "--user", "-y", "--noninteractive", &id])
                        .output()
                        .map_err(|e| format!("couldn't start Flatpak ({e})"))?;
                    if !output.status.success() {
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        let err = stderr.trim();
                        return Err(if err.is_empty() { format!("couldn't uninstall {id}") } else { format!("couldn't uninstall {id}: {err}") });
                    }
                    Ok(())
                }
                _ => {
                    if crate::process::is_running(&record.path) {
                        return Err(format!("{} is running. Quit it, then try again.", app.name));
                    }
                    let installed = installed_from_linux_system(adapter, record)?;
                    crate::install::linux::remove_package(app, &installed, stop, &mut |_| {})
                }
            },
            commit,
        );
    }
    owned_installation(app, record, paths, platform)?;
    stop.check()?;
    let adapter = nightly_profile::for_app(app, platform)?;
    if recorded_program_running(record, adapter, &mut crate::process::is_running_from) {
        return Err(format!("{} is running. Quit it, then try again.", app.name));
    }
    crate::nightly_transaction::remove(lease, record, commit, &mut |_| Ok(()))
}

/// Whether the recorded program, or on Windows its CLI beside it, is running. Windows lets the
/// transaction move a running program into its backup folder but refuses to delete it there, so
/// a running CLI (an MCP session, say) has to be caught before anything is moved.
fn recorded_program_running(record: &Record, adapter: Adapter, running: &mut dyn FnMut(&std::path::Path) -> bool) -> bool {
    if running(&record.path) {
        return true;
    }
    adapter.os() == Os::Windows && adapter.cli().file_name().is_some_and(|name| running(&record.path.with_file_name(name)))
}

#[cfg(test)]
mod tests {
    use artcraft_launcher_core::CraftApp;
    use artcraft_launcher_core::protocol::VersionTrack;
    use artcraft_launcher_core::release::ordinary_track_allowed;

    #[test]
    fn old_nightly_and_pinned_nightly_settings_cannot_redirect_separately_channelled_stable_updaters() {
        let photo = CraftApp::by_id("photocraft").unwrap();
        let legacy = CraftApp::by_id("solidcraft").unwrap();
        for track in [VersionTrack::Nightly, VersionTrack::Pinned("v1.0.0-nightly.20261120.1.1.gabcdefabcdef".into())] {
            assert!(!ordinary_track_allowed(photo, &track));
            assert!(ordinary_track_allowed(legacy, &track), "apps without a separate channel keep main's Nightly choices");
        }
        for track in [VersionTrack::Stable, VersionTrack::Pinned("v1.0.0-beta.1".into())] {
            assert!(ordinary_track_allowed(photo, &track));
        }
    }

    #[test]
    fn linux_verified_release_select_prefers_flatpak_honors_settings_and_preserves_installed_format() {
        use super::*;
        use crate::install::SystemKinds;
        use artcraft_launcher_core::Arch;
        let app = CraftApp::by_id("photocraft").unwrap();
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let adapter = nightly_profile::for_app(app, platform).unwrap();
        let make =
            |kind: PackageKind, name: &str| VerifiedArtifact { asset: Asset { name: name.into(), ..Default::default() }, kind, signature: None };
        let verified = VerifiedRelease {
            release: Release::default(),
            adapter,
            artifacts: vec![
                make(PackageKind::TarGz, "photocraft.tar.gz"),
                make(PackageKind::AppImage, "photocraft.AppImage"),
                make(PackageKind::Deb, "photocraft.deb"),
                make(PackageKind::Flatpak, "photocraft.flatpak"),
            ],
        };
        let all_system = SystemKinds { available: vec![PackageKind::Deb, PackageKind::Flatpak, PackageKind::AppImage], can_pacman: false };
        // Default (empty Settings preference) is Flatpak-first even when Deb is listed first in SystemKinds.
        assert_eq!(verified.select(&[], None, None, &all_system).map(|a| a.kind), Some(PackageKind::Flatpak));
        // Settings override picks Deb when user explicitly requests it and system supports it.
        assert_eq!(verified.select(&[PackageKind::Deb], None, None, &all_system).map(|a| a.kind), Some(PackageKind::Deb));
        // Settings override falls back to Flatpak-first default when requested format isn't in the release.
        assert_eq!(verified.select(&[PackageKind::Rpm], None, None, &all_system).map(|a| a.kind), Some(PackageKind::Flatpak));
        // When no system formats are available, TarGz is always available as fallback.
        let empty_system = SystemKinds { available: vec![], can_pacman: false };
        assert_eq!(verified.select(&[], None, None, &empty_system).map(|a| a.kind), Some(PackageKind::TarGz));
        // Existing installation always keeps its installed format, ignoring Settings preference.
        let deb_record = Record {
            version: "1.0.0-nightly.20261120.1.1.gabcdefabcdef".into(),
            kind: PackageKind::Deb,
            path: std::path::PathBuf::from("/usr/bin/photocraft-nightly"),
            installed_at: 0,
            files: vec![],
            needs_root: true,
        };
        assert_eq!(verified.select(&[PackageKind::Flatpak], None, Some(&deb_record), &all_system).map(|a| a.kind), Some(PackageKind::Deb));
        // Existing Installed without a Record falls back to InstallSource mapping.
        for (source, expected) in [
            (InstallSource::Flatpak, Some(PackageKind::Flatpak)),
            (InstallSource::Deb, Some(PackageKind::Deb)),
            (InstallSource::AppImage, Some(PackageKind::AppImage)),
            (InstallSource::Rpm, None),
            (InstallSource::Pacman, None),
            (InstallSource::Binary, None),
        ] {
            let inst = Installed {
                version: None,
                source,
                location: "/tmp/x".into(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            };
            assert_eq!(verified.select(&[], Some(&inst), None, &all_system).map(|a| a.kind), expected, "{source:?}");
        }
        // ArchPkg is usable when can_pacman is true even if available doesn't list it.
        let arch_verified = VerifiedRelease {
            release: Release::default(),
            adapter,
            artifacts: vec![make(PackageKind::ArchPkg, "photocraft.pkg.tar.zst"), make(PackageKind::TarGz, "photocraft.tar.gz")],
        };
        let arch_record = Record { kind: PackageKind::ArchPkg, ..deb_record.clone() };
        assert!(arch_verified.select(&[], None, Some(&arch_record), &empty_system).is_none());
        let pacman_system = SystemKinds { available: vec![], can_pacman: true };
        assert_eq!(arch_verified.select(&[], None, None, &pacman_system).map(|a| a.kind), Some(PackageKind::ArchPkg));
        // Non-Linux adapters return their single verified artifact directly.
        let win_adapter = nightly_profile::for_app(app, Platform { os: Os::Windows, arch: Arch::X64 }).unwrap();
        let win_verified =
            VerifiedRelease { release: Release::default(), adapter: win_adapter, artifacts: vec![make(PackageKind::PortableZip, "photocraft.zip")] };
        assert_eq!(win_verified.select(&[], None, None, &empty_system).map(|a| a.kind), Some(PackageKind::PortableZip));
    }

    #[test]
    fn removal_checks_the_recorded_windows_cli_but_not_other_platforms_cli() {
        use super::*;
        use artcraft_launcher_core::Arch;
        let app = CraftApp::by_id("photocraft").unwrap();
        let record = Record {
            version: "1.0.0-nightly.20261120.1.1.gabcdefabcdef".into(),
            kind: PackageKind::PortableZip,
            path: std::path::PathBuf::from("apps").join("photocraft").join("photocraft.exe"),
            installed_at: 0,
            files: vec![],
            needs_root: false,
        };
        let windows = nightly_profile::for_app(app, Platform { os: Os::Windows, arch: Arch::X64 }).unwrap();
        let cli = record.path.with_file_name("photocraft-cli.exe");
        let mut checked = Vec::new();
        assert!(recorded_program_running(&record, windows, &mut |path| {
            checked.push(path.to_path_buf());
            path == cli
        }));
        assert_eq!(checked, [record.path.clone(), cli]);
        assert!(!recorded_program_running(&record, windows, &mut |_| false));
        assert!(recorded_program_running(&record, windows, &mut |path| path == record.path));
        let macos = nightly_profile::for_app(app, Platform { os: Os::MacOs, arch: Arch::Arm64 }).unwrap();
        let mut count = 0;
        assert!(!recorded_program_running(&record, macos, &mut |_| {
            count += 1;
            false
        }));
        assert_eq!(count, 1);
    }

    #[test]
    fn verified_descriptor_collects_all_admitted_linux_formats() {
        use super::*;
        use artcraft_launcher_core::Arch;
        use serde_json::json;
        use sha2::{Digest, Sha256};

        let app = CraftApp::by_id("photocraft").unwrap();
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let tag = "v1.0.0-nightly.20261120.123456.1.gabcdefabcdef";
        let ver = artcraft_launcher_core::version::parse(tag).unwrap();
        let prefix = format!("https://github.com/{}/releases/download/{tag}/", app.repo);
        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let mut artifacts_json = Vec::new();
        let mut assets = Vec::new();
        for (format, suffix, sig_ext) in [
            ("flatpak", "linux-x86_64.flatpak", "asc"),
            ("deb", "linux-x86_64.deb", "asc"),
            ("rpm", "linux-x86_64.rpm", "asc"),
            ("arch_pkg", "linux-x86_64.pkg.tar.zst", "sig"),
            ("appimage", "linux-x86_64.AppImage", "asc"),
            ("tar_gz", "linux-x86_64-nightly.tar.gz", "asc"),
        ] {
            let name = format!("photocraft-{ver}-{suffix}");
            let sig_name = format!("{name}.{sig_ext}");
            let url = format!("{prefix}{name}");
            let sig_url = format!("{prefix}{sig_name}");
            artifacts_json.push(json!({
                "target": {"os": "linux", "arch": "x86_64", "format": format},
                "asset": {"name": name, "url": url, "size": 128, "sha256": sha_a},
                "signature": {"name": sig_name, "url": sig_url, "size": 64, "sha256": sha_b},
                "isolation": {"package_identity": "ai.storyteller.photocraft.nightly", "profile_contract": "nightly", "profile_version": 1, "associations": "none"}
            }));
            assets.push(Asset { name, url, size: 128, sha256: Some(sha_a.clone()) });
            assets.push(Asset { name: sig_name, url: sig_url, size: 64, sha256: Some(sha_b.clone()) });
        }
        let body = serde_json::to_vec(&json!({
            "schema": "craft-nightly/v2",
            "channel": "nightly",
            "app": "photocraft",
            "repository": app.repo,
            "tag": tag,
            "source_commit": "abcdefabcdefabcdefabcdefabcdefabcdefabcd",
            "published_at": 1795190400_i64,
            "artifacts": artifacts_json,
        }))
        .unwrap();
        assets.push(Asset {
            name: "NIGHTLY.json".into(),
            url: format!("{prefix}NIGHTLY.json"),
            size: body.len() as u64,
            sha256: Some(format!("{:x}", Sha256::digest(&body))),
        });
        let release = Release { tag: tag.into(), version: Some(ver), prerelease: true, published_at: Some(1795190400), assets, ..Default::default() };
        let verified = verified_descriptor(app, release, &body, platform).unwrap().unwrap();
        assert_eq!(verified.artifacts.len(), 6);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_nightly_helpers_and_appimage_ownership_and_removal_work() {
        use super::*;
        use artcraft_launcher_core::Arch;
        let app = CraftApp::by_id("photocraft").unwrap();
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let adapter = nightly_profile::for_app(app, platform).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let paths = Paths::under(&root).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        let version = "1.0.0-nightly.20261120.10.1.gabcdefabcdef";

        // Flatpak installed record & launch args.
        let fp_rec = Record {
            version: version.into(),
            kind: PackageKind::Flatpak,
            path: std::path::PathBuf::from("ai.storyteller.photocraft.nightly"),
            installed_at: 1,
            files: Vec::new(),
            needs_root: false,
        };
        let fp_inst = installed_from_flatpak(adapter, &fp_rec);
        assert_eq!(fp_inst.source, InstallSource::Flatpak);
        assert_eq!(fp_inst.package.as_deref(), Some("ai.storyteller.photocraft.nightly"));
        assert_eq!(fp_inst.installation.as_deref(), Some("user"));
        let profile = adapter.profile_root(&paths).unwrap();
        let fp_args = flatpak_run_args(adapter, &paths, &profile, &["doc.pcf".into()]).unwrap();
        assert_eq!(&fp_args[..2], &["run", "--user"]);
        assert!(fp_args[2].starts_with("--filesystem="));
        assert_eq!(fp_args[3], "ai.storyteller.photocraft.nightly");
        assert_eq!(fp_args.last().map(String::as_str), Some("doc.pcf"));

        // System package installed records (Deb, Rpm, ArchPkg).
        for (kind, expected_source) in
            [(PackageKind::Deb, InstallSource::Deb), (PackageKind::Rpm, InstallSource::Rpm), (PackageKind::ArchPkg, InstallSource::Pacman)]
        {
            let sys_rec = Record {
                version: version.into(),
                kind,
                path: std::path::PathBuf::from("/usr/bin/photocraft-nightly"),
                installed_at: 1,
                files: Vec::new(),
                needs_root: true,
            };
            let inst = installed_from_linux_system(adapter, &sys_rec).unwrap();
            assert_eq!(inst.source, expected_source);
            assert_eq!(
                inst.package.as_deref(),
                Some(if kind == PackageKind::ArchPkg { "ai.storyteller.photocraft.nightly" } else { "photocraft-nightly" })
            );
            assert_eq!(inst.location, "/usr/bin/photocraft-nightly");
        }

        // Private AppImage install -> owned_installation -> remove.
        let mut elf = vec![0u8; 64];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16..20].copy_from_slice(&[2, 0, 62, 0]);
        let src = root.join("photocraft.AppImage");
        std::fs::write(&src, &elf).unwrap();
        let sha = crate::http::sha256_file(&src).unwrap();
        let lease = crate::nightly_transaction::Lease::acquire(&paths, adapter).unwrap();
        let rec = crate::nightly_unix::install_appimage(
            crate::nightly_unix::Package { adapter, file: &src, version, previous: None, paths: &paths, archive_sha256: sha, lease: Some(&lease) },
            &mut |r| lease.publish(None, Some(r)).map(|_| ()),
        )
        .unwrap();
        let owned = owned_installation(app, &rec, &paths, platform).unwrap();
        assert_eq!(owned.source, InstallSource::Launcher);
        assert_eq!(owned.location, rec.path.to_str().unwrap());
        let mut committed = false;
        remove(app, &rec, &paths, platform, &crate::http::Stop::default(), &lease, &mut || {
            lease.publish(Some(&rec), None)?;
            committed = true;
            Ok(())
        })
        .unwrap();
        assert!(committed);
        assert!(!rec.path.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn craft_anything_flatpak_run_args_uses_sanitized_flatpak_id() {
        use super::*;
        use artcraft_launcher_core::Arch;
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let ca = nightly_profile::for_app(CraftApp::by_id("craft-anything").unwrap(), platform).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let paths = Paths::under(&root).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        let version = "1.0.0-nightly.20261120.10.1.gabcdefabcdef";
        let ca_rec = Record {
            version: version.into(),
            kind: PackageKind::Flatpak,
            path: std::path::PathBuf::from(ca.flatpak_id()),
            installed_at: 1,
            files: Vec::new(),
            needs_root: false,
        };
        let ca_inst = installed_from_flatpak(ca, &ca_rec);
        assert_eq!(ca_inst.location, "ai.storyteller.craft_anything.nightly");
        assert_eq!(ca_inst.package.as_deref(), Some("ai.storyteller.craft_anything.nightly"));
        let ca_profile = ca.profile_root(&paths).unwrap();
        let ca_args = flatpak_run_args(ca, &paths, &ca_profile, &[]).unwrap();
        assert!(ca_args.iter().any(|arg| arg == "ai.storyteller.craft_anything.nightly"));
        assert_eq!(
            classify_flatpak_inventory(&format!("ai.storyteller.craft_anything.nightly\t{version}"), &ca.flatpak_id(), &ca_rec),
            HostPackagePresence::Present
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_pending_package_op_reconciles_interrupted_installs_and_upgrades() {
        use super::*;
        use artcraft_launcher_core::Arch;
        let app = CraftApp::by_id("photocraft").unwrap();
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let adapter = nightly_profile::for_app(app, platform).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let paths = Paths::under(&root).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        let version = "1.0.0-nightly.20261120.10.1.gabcdefabcdef";
        let fp_rec = Record {
            version: version.into(),
            kind: PackageKind::Flatpak,
            path: std::path::PathBuf::from("ai.storyteller.photocraft.nightly"),
            installed_at: 1,
            files: Vec::new(),
            needs_root: false,
        };

        let id = adapter.flatpak_id();
        assert_eq!(classify_flatpak_inventory("", &id, &fp_rec), HostPackagePresence::Absent);
        assert_eq!(classify_flatpak_inventory(&format!("{id}\t{version}"), &id, &fp_rec), HostPackagePresence::Present);
        assert!(matches!(classify_flatpak_inventory(&id, &id, &fp_rec), HostPackagePresence::ProbeFailed(_)));

        let deb_rec = Record { kind: PackageKind::Deb, ..fp_rec.clone() };
        assert_eq!(classify_dpkg_inventory("", "photocraft-nightly", &deb_rec), HostPackagePresence::Absent);
        assert_eq!(classify_dpkg_inventory("photocraft-nightly|config-files|1.0.0", "photocraft-nightly", &deb_rec), HostPackagePresence::Absent);
        assert!(matches!(
            classify_dpkg_inventory("photocraft-nightly|half-configured|1.0.0", "photocraft-nightly", &deb_rec),
            HostPackagePresence::ProbeFailed(_)
        ));
        assert_eq!(
            classify_dpkg_inventory(&format!("photocraft-nightly:amd64|installed|{version}"), "photocraft-nightly", &deb_rec),
            HostPackagePresence::Present
        );

        // Parse flatpak --show-location output.
        assert_eq!(
            parse_flatpak_location("/home/u/.local/share/flatpak/app/ai.storyteller.photocraft.nightly/x86_64/master/abc\n"),
            Some(std::path::PathBuf::from("/home/u/.local/share/flatpak/app/ai.storyteller.photocraft.nightly/x86_64/master/abc"))
        );
        assert_eq!(parse_flatpak_location("relative/path"), None);
        assert_eq!(parse_flatpak_location("   "), None);

        // Interrupted Install: host is Present -> reconciliation publishes record & clears pending op.
        let lease = crate::nightly_transaction::Lease::acquire(&paths, adapter).unwrap();
        save_pending_package_op(&paths, adapter, &PendingPackageOp::Install { previous: None, next: fp_rec.clone() }).unwrap();
        // ProbeFailed preserves pending op without touching manifest.
        assert!(reconcile_pending_op_with(&paths, adapter, &lease, &mut |_| HostPackagePresence::ProbeFailed("bus down".into())).is_err());
        assert!(load_pending_package_op(&paths, adapter).unwrap().is_some());
        // Present publishes record to manifest.
        let updated = reconcile_pending_op_with(&paths, adapter, &lease, &mut |_| HostPackagePresence::Present).unwrap().unwrap();
        assert_eq!(updated.apps.get("photocraft"), Some(&fp_rec));
        assert!(load_pending_package_op(&paths, adapter).unwrap().is_none());

        // A failed or interrupted upgrade must never publish the new version merely
        // because the previous host package is still present.
        let next = Record { version: "1.0.0-nightly.20261120.11.1.gabcdefabcdef".into(), ..fp_rec.clone() };
        save_pending_package_op(&paths, adapter, &PendingPackageOp::Install { previous: Some(fp_rec.clone()), next: next.clone() }).unwrap();
        let outcome =
            reconcile_pending_op_with(&paths, adapter, &lease, &mut |record| classify_package_version(record.kind, &fp_rec.version, &record.version))
                .unwrap();
        assert!(outcome.is_none());
        assert_eq!(lease.manifest().unwrap().apps.get("photocraft"), Some(&fp_rec));
        assert!(load_pending_package_op(&paths, adapter).unwrap().is_none());

        assert!(require_owned_host_package(HostPackagePresence::Present).is_ok());
        assert!(require_owned_host_package(HostPackagePresence::Absent).is_err());
        assert!(require_owned_host_package(classify_package_version(PackageKind::Flatpak, &fp_rec.version, &next.version)).is_err());

        // Package-manager version spellings still identify the complete immutable build.
        for (kind, installed) in [
            (PackageKind::Flatpak, version.to_string()),
            (PackageKind::Deb, format!("{}-1", version.replace('-', "~"))),
            (PackageKind::Rpm, version.replace('-', "~")),
            (PackageKind::ArchPkg, format!("{}-1", version.replace('-', ""))),
        ] {
            assert!(package_version_matches(kind, &installed, version), "{kind:?}");
            assert!(!package_version_matches(kind, &installed, &next.version), "{kind:?}");
            assert!(!package_version_matches(kind, "1.0.0", version), "{kind:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_pending_package_op_retries_removals_and_preserves_profile() {
        use super::*;
        use artcraft_launcher_core::Arch;
        let app = CraftApp::by_id("photocraft").unwrap();
        let platform = Platform { os: Os::Linux, arch: Arch::X64 };
        let adapter = nightly_profile::for_app(app, platform).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let paths = Paths::under(&root).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        let fp_rec = Record {
            version: "1.0.0-nightly.20261120.10.1.gabcdefabcdef".into(),
            kind: PackageKind::Flatpak,
            path: std::path::PathBuf::from("ai.storyteller.photocraft.nightly"),
            installed_at: 1,
            files: Vec::new(),
            needs_root: false,
        };
        let profile = adapter.profile_root(&paths).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        let sentinel = profile.join("prefs.json");
        std::fs::write(&sentinel, b"keep nightly profile").unwrap();
        let lease = crate::nightly_transaction::Lease::acquire(&paths, adapter).unwrap();
        lease.publish(None, Some(&fp_rec)).unwrap();

        // Interrupted Remove: uninstall succeeds, commit fails -> pending op stays.
        let mut uninstall_calls = 0;
        let err = remove_linux_package_with(
            &paths,
            adapter,
            &fp_rec,
            &mut |_| HostPackagePresence::Present,
            &mut || {
                uninstall_calls += 1;
                Ok(())
            },
            &mut || Err("manifest write failed".into()),
        )
        .unwrap_err();
        assert_eq!(err, "manifest write failed");
        assert_eq!(uninstall_calls, 1);
        assert!(matches!(load_pending_package_op(&paths, adapter).unwrap(), Some(PendingPackageOp::Remove { .. })));

        // Retry with ProbeFailed must NOT clear the record.
        assert!(
            remove_linux_package_with(
                &paths,
                adapter,
                &fp_rec,
                &mut |_| HostPackagePresence::ProbeFailed("flatpak unavailable".into()),
                &mut || {
                    uninstall_calls += 1;
                    Ok(())
                },
                &mut || Ok(()),
            )
            .is_err()
        );
        assert_eq!(uninstall_calls, 1);

        // Retry with confirmed Absent clears the record via commit() WITHOUT repeating uninstall!
        let mut committed = false;
        remove_linux_package_with(
            &paths,
            adapter,
            &fp_rec,
            &mut |_| HostPackagePresence::Absent,
            &mut || {
                uninstall_calls += 1;
                Ok(())
            },
            &mut || {
                lease.publish(Some(&fp_rec), None)?;
                committed = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(committed);
        assert_eq!(uninstall_calls, 1, "must not re-run uninstall when absence is confirmed");
        assert!(load_pending_package_op(&paths, adapter).unwrap().is_none());
        assert!(!lease.manifest().unwrap().apps.contains_key("photocraft"));
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"keep nightly profile");

        // Startup reconciliation of PendingPackageOp::Remove with confirmed Absent clears manifest too.
        lease.publish(None, Some(&fp_rec)).unwrap();
        save_pending_package_op(&paths, adapter, &PendingPackageOp::Remove { record: fp_rec.clone() }).unwrap();
        let cleaned = reconcile_pending_op_with(&paths, adapter, &lease, &mut |_| HostPackagePresence::Absent).unwrap().unwrap();
        assert!(!cleaned.apps.contains_key("photocraft"));
        assert!(load_pending_package_op(&paths, adapter).unwrap().is_none());
    }
}
