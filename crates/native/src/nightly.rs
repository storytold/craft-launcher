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
        if self.adapter.os() != Os::Linux {
            return self.artifacts.first();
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
            return self.artifacts.iter().find(|artifact| artifact.kind == installed_kind);
        }
        let can_use = |kind: PackageKind| -> bool {
            kind == PackageKind::TarGz || system.available.contains(&kind) || (kind == PackageKind::ArchPkg && system.can_pacman)
        };
        if !preferred.is_empty()
            && let Some(found) =
                preferred.iter().copied().filter(|kind| can_use(*kind)).find_map(|kind| self.artifacts.iter().find(|artifact| artifact.kind == kind))
        {
            return Some(found);
        }
        const LINUX_DEFAULT_ORDER: [PackageKind; 6] =
            [PackageKind::Flatpak, PackageKind::Deb, PackageKind::Rpm, PackageKind::ArchPkg, PackageKind::AppImage, PackageKind::TarGz];
        LINUX_DEFAULT_ORDER.into_iter().filter(|kind| can_use(*kind)).find_map(|kind| self.artifacts.iter().find(|artifact| artifact.kind == kind))
    }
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

/// Retained copies come only from the private manifest and the known profile row. This never
/// asks the host package manager, searches PATH or adopts an OS-detected stable installation.
pub(crate) fn owned_installation(app: &CraftApp, record: &Record, paths: &Paths, platform: Platform) -> Result<Installed, String> {
    let adapter = nightly_profile::for_app(app, platform)?;
    adapter.validate_record(paths, record)?;
    #[cfg(target_os = "linux")]
    if adapter.os() == Os::Linux {
        match record.kind {
            PackageKind::Flatpak => {
                let id = adapter.package_id();
                let ok = crate::process::flatpak_command()
                    .args(["info", "--user", id])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                if !ok {
                    return Err("The recorded nightly Flatpak is no longer installed.".into());
                }
                return Ok(Installed {
                    version: artcraft_launcher_core::version::parse(&record.version),
                    source: InstallSource::Flatpak,
                    location: id.to_owned(),
                    package: Some(id.to_owned()),
                    externally_managed: false,
                    origin: None,
                    installation: Some("user".into()),
                });
            }
            PackageKind::Deb | PackageKind::Rpm | PackageKind::ArchPkg => {
                if !record.path.is_file() {
                    return Err("The recorded nightly executable is missing.".into());
                }
                let source = match record.kind {
                    PackageKind::Deb => InstallSource::Deb,
                    PackageKind::Rpm => InstallSource::Rpm,
                    _ => InstallSource::Pacman,
                };
                let location = record.path.to_str().ok_or("The nightly program path cannot be represented without loss.")?.to_owned();
                return Ok(Installed {
                    version: artcraft_launcher_core::version::parse(&record.version),
                    source,
                    location,
                    package: Some(adapter.linux_system_package()),
                    externally_managed: false,
                    origin: None,
                    installation: None,
                });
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
                cmd.args(["run", "--user"]);
                if let Some(profile_str) = profile.to_str()
                    && !profile_str.contains(':')
                {
                    cmd.arg(format!("--filesystem={profile_str}"));
                }
                cmd.arg(adapter.package_id());
                cmd.args(adapter.launch_arguments(paths, files)?);
                return crate::process::spawn_detached(cmd);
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
        let root = crate::nightly_transaction::record_root(record, &paths.apps().join(app.id), adapter.executable())?.to_path_buf();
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
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    let installed = owned_installation(app, record, paths, platform)?;
    stop.check()?;
    #[cfg(target_os = "linux")]
    if platform.os == Os::Linux {
        match record.kind {
            PackageKind::Flatpak => {
                let adapter = nightly_profile::for_app(app, platform)?;
                let id = adapter.package_id();
                let output = crate::process::flatpak_command()
                    .args(["uninstall", "--user", "-y", "--noninteractive", id])
                    .output()
                    .map_err(|e| format!("couldn't start Flatpak ({e})"))?;
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let err = stderr.trim();
                    return Err(if err.is_empty() { format!("couldn't uninstall {id}") } else { format!("couldn't uninstall {id}: {err}") });
                }
                return commit();
            }
            PackageKind::Deb | PackageKind::Rpm | PackageKind::ArchPkg => {
                if crate::process::is_running(&record.path) {
                    return Err(format!("{} is running. Quit it, then try again.", app.name));
                }
                crate::install::linux::remove_package(app, &installed, stop, &mut |_| {})?;
                return commit();
            }
            PackageKind::AppImage | PackageKind::TarGz => {}
            _ => return Err("This nightly package format is unsupported on Linux.".into()),
        }
    }
    if crate::process::is_running(&record.path) {
        return Err(format!("{} is running. Quit it, then try again.", app.name));
    }
    crate::nightly_transaction::remove(lease, record, commit, &mut |_| Ok(()))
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
    }
}
