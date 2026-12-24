//! The one source-owned nightly profile contract. Descriptor declarations are data, not argv.
//!
//! Callers must first verify the descriptor against its exact published release. Nightly
//! adapters are derived dynamically from the Ed25519-signed catalog ([`CraftApp`]) for official
//! apps on supported Nightly platforms; this does not replace archive/flavor validation or
//! platform qualification.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use artcraft_launcher_core::catalog::AppKind;
use artcraft_launcher_core::nightly::Artifact;
use artcraft_launcher_core::{Arch, CraftApp, Os, PackageKind, Platform, Release};

use crate::paths::Paths;

/// An app's Nightly on one platform, derived from the signed catalog's [`CraftApp`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Adapter {
    app: &'static str,
    name: &'static str,
    repository: &'static str,
    platform: Platform,
}

/// `<Display><Os>V1`: the adapter's whole persisted identity. `nightly_lookup::key` puts this into
/// the Nightly scheduling key it saves on disk, and PhotoCraft's keys have read `PhotoCraftWindowsV1`,
/// `PhotoCraftLinuxV1` and `PhotoCraftMacV1` since before this module existed. Written by hand, not
/// derived: a derived Debug would print the struct's fields instead, so every existing user's saved
/// Nightly scheduling state would be silently dropped by an upgrade.
impl std::fmt::Debug for Adapter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let os = match self.platform.os {
            Os::Windows => "Windows",
            Os::Linux => "Linux",
            Os::MacOs => "Mac",
            Os::FreeBsd => "FreeBSD",
        };
        write!(formatter, "{}{os}V1", self.display())
    }
}

/// PhotoCraft's three adapters by name, for the tests that pin the identities the Launcher
/// persisted before dynamic catalog derivation existed. Test-only: production code reaches every
/// adapter through `for_app`.
#[cfg(test)]
#[allow(non_upper_case_globals)]
impl Adapter {
    pub(crate) const PhotoCraftWindowsV1: Self =
        Self { app: "photocraft", name: "PhotoCraft", repository: "storytold/photocraft", platform: Platform { os: Os::Windows, arch: Arch::X64 } };
    pub(crate) const PhotoCraftLinuxV1: Self =
        Self { app: "photocraft", name: "PhotoCraft", repository: "storytold/photocraft", platform: Platform { os: Os::Linux, arch: Arch::X64 } };
    pub(crate) const PhotoCraftMacV1: Self =
        Self { app: "photocraft", name: "PhotoCraft", repository: "storytold/photocraft", platform: Platform { os: Os::MacOs, arch: Arch::Arm64 } };
    #[cfg(target_os = "linux")]
    pub(crate) const BoxCraftLinuxV1: Self =
        Self { app: "boxcraft", name: "BoxCraft", repository: "storytold/boxcraft", platform: Platform { os: Os::Linux, arch: Arch::X64 } };
    #[cfg(unix)]
    pub(crate) const BoxCraftMacV1: Self =
        Self { app: "boxcraft", name: "BoxCraft", repository: "storytold/boxcraft", platform: Platform { os: Os::MacOs, arch: Arch::Arm64 } };
}

/// Map a Linux nightly descriptor format string to its [`PackageKind`].
pub(crate) fn linux_format_kind(format: &str) -> Option<PackageKind> {
    match format {
        "flatpak" => Some(PackageKind::Flatpak),
        "deb" => Some(PackageKind::Deb),
        "rpm" => Some(PackageKind::Rpm),
        "appimage" => Some(PackageKind::AppImage),
        "arch_pkg" => Some(PackageKind::ArchPkg),
        "tar_gz" => Some(PackageKind::TarGz),
        _ => None,
    }
}

/// Match craft-common-actions/scripts/nightly_feed.py: the version already contains
/// the nightly label for extra Linux packages; only the original tarball has -nightly.
pub(crate) fn linux_format_suffix(kind: PackageKind) -> Option<&'static str> {
    match kind {
        PackageKind::Flatpak => Some("linux-x86_64.flatpak"),
        PackageKind::Deb => Some("linux-x86_64.deb"),
        PackageKind::Rpm => Some("linux-x86_64.rpm"),
        PackageKind::AppImage => Some("linux-x86_64.AppImage"),
        PackageKind::ArchPkg => Some("linux-x86_64.pkg.tar.zst"),
        PackageKind::TarGz => Some("linux-x86_64-nightly.tar.gz"),
        _ => None,
    }
}

/// A known adapter is not a substitute for the caller's verified descriptor or archive checks.
pub(crate) fn adapter_for_artifact(
    app: &CraftApp,
    release: &Release,
    artifact: &Artifact,
    platform: Platform,
) -> Result<(Adapter, PackageKind), String> {
    let version = release.version.as_ref().ok_or("The nightly has no parsed build version.")?;
    let mismatch = || "This app, target or profile has no separate nightly adapter.".to_string();
    let adapter = for_app(app, platform).map_err(|_| mismatch())?;
    if artifact.target.os != adapter.os_str()
        || artifact.target.arch != adapter.arch_str()
        || artifact.isolation.package_identity != adapter.package_id()
        || artifact.isolation.profile_contract != "nightly"
        || artifact.isolation.profile_version != 1
        || artifact.isolation.associations != "none"
    {
        return Err(mismatch());
    }
    let (kind, suffix) = if adapter.platform.os == Os::Linux {
        let kind = linux_format_kind(&artifact.target.format).ok_or_else(mismatch)?;
        let suffix = linux_format_suffix(kind).ok_or_else(mismatch)?;
        (kind, suffix)
    } else {
        if artifact.target.format != adapter.format_str() {
            return Err(mismatch());
        }
        (adapter.kind(), adapter.suffix())
    };
    if artifact.asset.name != format!("{}-{version}-{suffix}", adapter.app) {
        return Err(mismatch());
    }
    Ok((configured_for_new_install(adapter)?, kind))
}

/// A known row is not a substitute for the caller's verified descriptor or archive checks.
#[cfg(test)]
pub(crate) fn adapter(app: &CraftApp, release: &Release, artifact: &Artifact, platform: Platform) -> Result<Adapter, String> {
    adapter_for_artifact(app, release, artifact, platform).map(|(adapter, _)| adapter)
}

/// Admission for new discovery/install, separate from retained-copy management.
pub(crate) fn admit_new(app: &CraftApp, platform: Platform) -> Result<Adapter, String> {
    for_app(app, platform).and_then(configured_for_new_install)
}

fn configured_for_new_install(adapter: Adapter) -> Result<Adapter, String> {
    match adapter.os() {
        Os::MacOs => mac_team(adapter.app()).map(|_| adapter),
        _ => Ok(adapter),
    }
}

/// Whether new Nightly builds can be discovered and installed on `platform` at all: some app
/// has an admitted adapter here and the platform's signing trust is configured. Retained copies
/// are managed either way.
pub(crate) fn new_installs_available(platform: Platform) -> bool {
    crate::nightly_trust::configured_for(platform.os)
        && artcraft_launcher_core::hosted_catalog::apps().iter().any(|app| app.has_separate_nightly_channel() && admit_new(app, platform).is_ok())
}

/// The Developer ID team `app`'s macOS Nightly must be signed by, for admission and every
/// approval: the source-owned Nightly pin, while it still names the team the stable app's Mac
/// install verifies.
pub(crate) fn mac_team(app: &str) -> Result<&'static str, String> {
    let stable = CraftApp::by_id(app).and_then(|app| app.mac_team);
    pinned_mac_team(crate::nightly_trust::MAC_TEAM, stable)
}

/// Ordinary mac_team metadata alone is not Nightly configuration: the source-owned Nightly pin
/// must exist and still name the team the stable app's Mac install verifies.
fn pinned_mac_team(pinned: Option<&'static str>, stable: Option<&str>) -> Result<&'static str, String> {
    let team = pinned.ok_or("Nightly builds on macOS are not configured; existing copies and data were left unchanged.")?;
    if stable != Some(team) {
        return Err("The macOS Nightly signing team differs from the stable app's; existing copies and data were left unchanged.".into());
    }
    Ok(team)
}

/// Retained management is tied to the signed catalog's official app entry, not a
/// descriptor-supplied command.
pub(crate) fn for_app(app: &CraftApp, platform: Platform) -> Result<Adapter, String> {
    for_catalog_app(app, platform, artcraft_launcher_core::hosted_catalog::apps())
}

fn for_catalog_app(app: &CraftApp, platform: Platform, apps: &[CraftApp]) -> Result<Adapter, String> {
    let catalog = apps
        .iter()
        .find(|entry| entry.id == app.id)
        .filter(|entry| app.kind == AppKind::Official && entry.kind == AppKind::Official && app.repo == entry.repo)
        .ok_or_else(|| "No separate nightly profile is known for this app and platform.".to_string())?;
    if !matches!(
        platform,
        Platform { os: Os::Windows, arch: Arch::X64 }
            | Platform { os: Os::Linux, arch: Arch::X64 }
            | Platform { os: Os::MacOs, arch: Arch::Arm64 | Arch::X64 }
    ) {
        return Err("No separate nightly profile is known for this app and platform.".into());
    }
    Ok(Adapter { app: catalog.id, name: catalog.name, repository: catalog.repo, platform })
}

/// Check only metadata under the launcher's ownership boundary, without making folders.
/// Missing components are fine; aliases and non-directories inside that boundary are not.
fn validate_tree(boundary: &Path, folder: &Path) -> Result<(), String> {
    if !boundary.is_absolute()
        || !folder.starts_with(boundary)
        || folder.components().any(|part| matches!(part, Component::CurDir | Component::ParentDir))
    {
        return Err("The nightly folder is outside its private namespace.".into());
    }
    let ancestors: Vec<_> = folder.ancestors().collect();
    for ancestor in ancestors.into_iter().rev() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(meta) => {
                #[cfg(windows)]
                let alias = {
                    use std::os::windows::fs::MetadataExt;
                    meta.file_attributes() & 0x400 != 0
                };
                #[cfg(not(windows))]
                let alias = meta.file_type().is_symlink();
                if alias || !meta.is_dir() {
                    return Err("The nightly folder contains an alias or a non-directory component.".into());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

/// Inspect a pre-existing file without accepting reparse points or shared file identities.
/// Missing files are fine; their private parents are separately validated top-down.
pub(crate) fn validate_file(file: &Path) -> Result<(), String> {
    let meta = match std::fs::symlink_metadata(file) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    #[cfg(windows)]
    let alias = {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let alias = meta.file_type().is_symlink();
    if alias || !meta.is_file() {
        return Err("The nightly file is an alias or not a regular file.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err("The nightly file has a shared hardlink identity.".into());
        }
    }
    #[cfg(windows)]
    {
        use winsafe::{HFILE, co};
        let (handle, _) = HFILE::CreateFile(
            file.to_str().ok_or("The nightly file path cannot be represented without loss.")?,
            co::GENERIC::READ,
            Some(co::FILE_SHARE::READ | co::FILE_SHARE::WRITE | co::FILE_SHARE::DELETE),
            None,
            co::DISPOSITION::OPEN_EXISTING,
            co::FILE_ATTRIBUTE::NORMAL,
            Some(co::FILE_FLAG::OPEN_REPARSE_POINT),
            None,
            None,
        )
        .map_err(|error| error.to_string())?;
        if handle.GetFileInformationByHandle().map_err(|error| error.to_string())?.nNumberOfLinks != 1 {
            return Err("The nightly file has a shared hardlink identity.".into());
        }
    }
    Ok(())
}

/// The existing seven-day finished/thirty-day partial policy, only within the validated
/// private downloads cache. A suspicious entry leaves the cache unchanged, never a profile.
/// This is two streaming O(number of cache entries) passes, with constant auxiliary space.
pub(crate) fn clean_downloads(paths: &Paths) -> Result<(), String> {
    validate_paths(paths)?;
    let entries = match std::fs::read_dir(paths.downloads()) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    for entry in entries {
        validate_file(&entry.map_err(|error| error.to_string())?.path())?;
    }
    crate::http::clean_downloads(&paths.downloads(), std::time::Duration::from_secs(30 * 86_400), std::time::Duration::from_secs(7 * 86_400));
    Ok(())
}

pub(crate) fn validate_download(paths: &Paths, asset: &artcraft_launcher_core::Asset) -> Result<(), String> {
    validate_paths(paths)?;
    if !artcraft_launcher_core::release::valid_file_name(&asset.name) {
        return Err("The nightly download has an unsafe filename.".into());
    }
    let destination = crate::install::download_path(paths, asset);
    validate_file(&destination)?;
    validate_file(&crate::http::part_path(&destination, asset.size))
}

pub(crate) fn validate_paths(paths: &Paths) -> Result<(), String> {
    for namespace in [&paths.data, &paths.cache] {
        let pre = namespace.parent().ok_or("The nightly folder has no private parent.")?;
        if namespace.file_name() != Some(std::ffi::OsStr::new("v1")) || pre.file_name() != Some(std::ffi::OsStr::new("pre-release")) {
            return Err("The nightly folder has no versioned private namespace.".into());
        }
        validate_tree(pre.parent().ok_or("The nightly namespace has no owner.")?, namespace)?;
    }
    for folder in [paths.apps(), paths.data.join("profiles")] {
        validate_tree(&paths.data, &folder)?;
    }
    for folder in [paths.downloads(), paths.cache.join("staging"), paths.cache.join("screenshots")] {
        validate_tree(&paths.cache, &folder)?;
    }
    for file in [paths.manifest(), paths.release_cache(), paths.feed_throttle()] {
        validate_file(&file)?;
    }
    Ok(())
}

impl Adapter {
    pub(crate) fn admit_new(self) -> Result<Self, String> {
        configured_for_new_install(self)
    }

    pub(crate) fn os(self) -> Os {
        self.platform.os
    }

    fn os_str(self) -> &'static str {
        match self.platform.os {
            Os::Windows => "windows",
            Os::Linux => "linux",
            Os::MacOs => "macos",
            Os::FreeBsd => "freebsd",
        }
    }

    pub(crate) fn arch_str(self) -> &'static str {
        match self.platform.arch {
            Arch::X64 => "x86_64",
            Arch::Arm64 => "aarch64",
            Arch::X86 => "x86",
            Arch::Riscv64 => "riscv64",
        }
    }

    fn format_str(self) -> &'static str {
        match self.platform.os {
            Os::Linux => "tar_gz",
            _ => "portable_zip",
        }
    }

    fn suffix(self) -> &'static str {
        match self.platform.os {
            Os::Windows => "windows-x86_64-nightly.zip",
            Os::Linux => "linux-x86_64-nightly.tar.gz",
            Os::MacOs if self.platform.arch == Arch::X64 => "macos-x86_64-nightly.zip",
            _ => "macos-aarch64-nightly.zip",
        }
    }

    pub(crate) fn kind(self) -> PackageKind {
        match self.platform.os {
            Os::Linux => PackageKind::TarGz,
            _ => PackageKind::PortableZip,
        }
    }

    /// What the Launcher opens, relative to the program folder.
    pub(crate) fn executable(self) -> PathBuf {
        match self.platform.os {
            Os::Windows => PathBuf::from(format!("{}.exe", self.app)),
            Os::MacOs => {
                let display = self.display();
                PathBuf::from(format!("{display} Nightly.app/Contents/MacOS/{display}"))
            }
            _ => PathBuf::from(self.app),
        }
    }

    pub(crate) fn cli(self) -> PathBuf {
        let suffix = if self.os() == Os::Windows { "-cli.exe" } else { "-cli" };
        self.executable().with_file_name(format!("{}{suffix}", self.app))
    }

    /// The program a Linux launcher script starts, beside it.
    /// PhotoCraft starts its Linux GUI directly, with no launcher script.
    #[cfg(any(unix, test))]
    pub(crate) fn binary(self) -> Option<PathBuf> {
        (self.platform.os == Os::Linux && self.app != "photocraft").then(|| PathBuf::from(format!("{}-bin", self.app)))
    }

    /// The Nightly badge the payload must carry, when the platform declares one.
    #[cfg(any(unix, test))]
    pub(crate) fn badge(self) -> Option<PathBuf> {
        match self.platform.os {
            Os::Linux => Some(PathBuf::from(format!("{}-nightly.png", self.app))),
            Os::MacOs => Some(PathBuf::from(format!("{} Nightly.app/Contents/Resources/{}-nightly.icns", self.display(), self.app))),
            _ => None,
        }
    }

    /// macOS: the `.app` folder at the payload's root and its Nightly bundle identifier.
    #[cfg(any(unix, test))]
    pub(crate) fn bundle(self) -> Option<(String, String)> {
        (self.platform.os == Os::MacOs).then(|| (format!("{} Nightly.app", self.display()), self.package_id()))
    }

    /// The Nightly display name (`PhotoCraft`, `CraftAnything`, `PdfCraft`), derived from the
    /// signed catalog's `name` without spaces so bundle names, plist keys and scheduling keys
    /// match `craft-common-actions`.
    pub(crate) fn display(self) -> String {
        self.name.replace(' ', "")
    }

    /// The Nightly reverse-DNS package identifier (`ai.storyteller.<app>.nightly`).
    pub(crate) fn package_id(self) -> String {
        craft_nightly::nightly_package_id(self.app)
    }

    /// The Nightly Flatpak application ID. D-Bus / Flatpak forbids hyphens in non-final
    /// segments (so `ai.storyteller.craft-anything.nightly` becomes
    /// `ai.storyteller.craft_anything.nightly`), matching
    /// `craft-common-actions/scripts/nightly_app.py::flatpak_id`.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn flatpak_id(self) -> String {
        craft_nightly::nightly_flatpak_id(self.app)
    }

    /// The producer uses the reverse-DNS nightly identity for Arch, and the short name for DEB/RPM.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn linux_system_package(self, kind: PackageKind) -> String {
        if kind == PackageKind::ArchPkg { self.package_id() } else { format!("{}-nightly", self.app) }
    }

    /// The system binary path (`/usr/bin/<app>-nightly`) for Linux distro nightly packages.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn linux_system_binary(self) -> PathBuf {
        PathBuf::from("/usr/bin").join(format!("{}-nightly", self.app))
    }

    /// The filename of the private AppImage stored under `paths.apps().join(app.id)`.
    pub(crate) fn appimage_name(self) -> String {
        format!("{}-nightly.AppImage", self.app)
    }

    /// The relative executable path inside `paths.apps().join(app.id)` for a private program-folder install.
    pub(crate) fn record_executable(self, kind: PackageKind) -> PathBuf {
        if self.platform.os == Os::Linux && kind == PackageKind::AppImage { PathBuf::from(self.appimage_name()) } else { self.executable() }
    }

    /// Source-owned asset suffix for `kind` on this adapter's platform.
    pub(crate) fn expected_suffix(self, kind: PackageKind) -> Option<&'static str> {
        if self.platform.os == Os::Linux {
            linux_format_suffix(kind)
        } else if kind == self.kind() {
            Some(self.suffix())
        } else {
            None
        }
    }

    /// Whether this adapter admits `kind` on its platform.
    pub(crate) fn supports_kind(self, kind: PackageKind) -> bool {
        self.expected_suffix(kind).is_some()
    }

    /// The adapter already owns the filename, but bind it again at the install boundary. The
    /// stable asset parser intentionally does not recognize these dedicated nightly flavors.
    pub(crate) fn bind_release_for_kind(self, kind: PackageKind, release: &Release, asset: &artcraft_launcher_core::Asset) -> Result<(), String> {
        let version = release.version.as_ref().ok_or("The nightly has no exact version.")?;
        let suffix = self.expected_suffix(kind).ok_or("The nightly package format is unsupported on this platform.")?;
        if version.pre.as_str().split('.').next() != Some("nightly")
            || asset.name != format!("{}-{version}-{suffix}", self.app)
            || artcraft_launcher_core::version::parse(&release.tag).as_ref() != Some(version)
            || asset.url != format!("https://github.com/{}/releases/download/{}/{}", self.repository, release.tag, asset.name)
        {
            return Err("The nightly payload does not match its source-owned target and exact release.".into());
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn bind_release(self, release: &Release, asset: &artcraft_launcher_core::Asset) -> Result<(), String> {
        self.bind_release_for_kind(self.kind(), release, asset)
    }

    pub(crate) fn app(self) -> &'static str {
        self.app
    }

    /// A persistent per-app root, never inside the replaceable program/rollback directory.
    pub(crate) fn profile_root(self, paths: &Paths) -> Result<PathBuf, String> {
        if !paths.data.is_absolute() || paths.data.components().any(|part| matches!(part, Component::CurDir | Component::ParentDir)) {
            return Err("The nightly profile needs an absolute private data folder.".into());
        }
        Ok(paths.data.join("profiles").join(self.app()))
    }

    pub(crate) fn validate_profile(self, paths: &Paths) -> Result<(), String> {
        validate_paths(paths)?;
        #[cfg(unix)]
        crate::nightly_unix::validate_namespaces(self, paths)?;
        // This app's own stable data and installation, never another app's.
        #[cfg(windows)]
        crate::nightly_windows_fence::validate_windows_namespaces(self, paths)?;
        validate_tree(&paths.data, &self.profile_root(paths)?)
    }

    pub(crate) fn validate_record(self, paths: &Paths, record: &crate::manifest::Record) -> Result<(), String> {
        validate_paths(paths)?;
        if !self.supports_kind(record.kind)
            || !artcraft_launcher_core::version::parse(&record.version)
                .is_some_and(|version| version.pre.as_str().split('.').next() == Some("nightly"))
        {
            return Err("The saved copy is not a valid nightly installation.".into());
        }
        #[cfg(target_os = "linux")]
        if self.os() == Os::Linux {
            match record.kind {
                PackageKind::Flatpak => {
                    if record.needs_root || record.path != Path::new(&self.flatpak_id()) || !record.files.is_empty() {
                        return Err("The saved copy is not a valid user-scope nightly Flatpak installation.".into());
                    }
                    return crate::nightly_unix::validate_namespaces(self, paths);
                }
                PackageKind::Deb | PackageKind::Rpm | PackageKind::ArchPkg => {
                    if !record.needs_root || record.path != self.linux_system_binary() || !record.files.is_empty() {
                        return Err("The saved copy is not a valid nightly system package installation.".into());
                    }
                    return crate::nightly_unix::validate_namespaces(self, paths);
                }
                PackageKind::AppImage => {
                    if record.needs_root {
                        return Err("The saved copy is not a private nightly AppImage installation.".into());
                    }
                    let program = paths.apps().join(self.app());
                    validate_tree(&paths.data, &program)?;
                    return crate::nightly_unix::validate_record(self, paths, record);
                }
                PackageKind::TarGz => {}
                _ => return Err("The saved copy is not a valid Linux nightly installation.".into()),
            }
        }
        if record.kind != self.kind() || record.needs_root {
            return Err("The saved copy is not a private nightly portable installation.".into());
        }
        let program = paths.apps().join(self.app());
        validate_tree(&paths.data, &program)?;
        #[cfg(windows)]
        {
            crate::portable::validate_record_at(CraftApp::by_id(self.app()).ok_or("Unknown nightly app.")?, record, &program)?;
            let root = record.path.parent().ok_or("The nightly program has no owned parent.")?;
            let relative = record
                .files
                .iter()
                .map(|file| file.strip_prefix(root).map(Path::to_path_buf).map_err(|error| error.to_string()))
                .collect::<Result<Vec<_>, _>>()?;
            self.validate_layout(&relative, &relative)?;
            for file in &record.files {
                validate_file(file)?;
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            #[cfg(unix)]
            return crate::nightly_unix::validate_record(self, paths, record);
            #[cfg(not(unix))]
            {
                let _ = program;
                Err("This nightly installation is unavailable on this system.".into())
            }
        }
    }

    /// The portable ZIP holds the GUI, optional matching CLI, and notices at its root.
    #[cfg(any(windows, test))]
    pub(crate) fn validate_layout(self, files: &[PathBuf], entries: &[PathBuf]) -> Result<(), String> {
        let executable = self.executable();
        if !files.iter().any(|file| file == &executable) {
            return Err("The nightly ZIP needs its GUI executable at the archive root.".into());
        }
        for entry in entries {
            let text = entry.to_str().ok_or("The nightly ZIP has a non-textual filename.")?;
            let notice =
                ["README.md", "LICENSE", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "ATTRIBUTION.md", "ASSETS.md", "COPYRIGHT", "SECURITY.md"]
                    .contains(&text)
                    || (text.starts_with("OFL-") && text.ends_with(".txt") && text.len() > "OFL-.txt".len());
            let cli = entry == &self.cli() && files.contains(entry);
            if entry.components().count() != 1 || (entry != &executable && !cli && !notice) {
                return Err("The nightly ZIP may contain only its GUI, matching CLI, and notice files at the root.".into());
            }
        }
        Ok(())
    }

    /// Literal options are source-owned. Even option-looking filenames follow the delimiter.
    pub(crate) fn launch_arguments(self, paths: &Paths, files: &[String]) -> Result<Vec<String>, String> {
        let root = self.profile_root(paths)?;
        let user_args: Vec<OsString> = files.iter().map(OsString::from).collect();
        craft_nightly::launch_arguments(&root, &user_args)
            .into_iter()
            .map(|arg| arg.into_string().map_err(|_| "The nightly profile path cannot be passed losslessly to the app.".to_string()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use artcraft_launcher_core::nightly::{Download, Isolation, Target};
    use craft_nightly::{LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG};

    /// New Nightly installs are offered where the platform's signing trust is configured and an app
    /// has an admitted adapter: today Windows, Linux and macOS each on its own OS, since each trust
    /// input is compiled only there.
    #[test]
    fn new_installs_are_available_only_where_signing_trust_is_configured() {
        // The reviewed Windows publisher, Linux signer and macOS team pins are configured, each on its own OS.
        assert_eq!(new_installs_available(Platform { os: Os::Windows, arch: Arch::X64 }), cfg!(windows));
        assert_eq!(new_installs_available(Platform { os: Os::Linux, arch: Arch::X64 }), cfg!(target_os = "linux"));
        assert_eq!(
            new_installs_available(Platform { os: Os::MacOs, arch: Arch::Arm64 }),
            cfg!(target_os = "macos") && mac_team("photocraft").is_ok()
        );
        // Without an admitted adapter (no Arm64 Windows or Linux Nightly yet) nothing is offered,
        // whatever trust the OS has.
        for platform in [Platform { os: Os::Windows, arch: Arch::Arm64 }, Platform { os: Os::Linux, arch: Arch::Arm64 }] {
            assert!(admit_new(CraftApp::by_id("photocraft").unwrap(), platform).is_err(), "{platform:?}");
            assert!(!new_installs_available(platform), "{platform:?}");
        }
    }

    fn fixture() -> (&'static CraftApp, Release, Artifact, Platform) {
        let app = CraftApp::by_id("photocraft").unwrap();
        let release = Release {
            tag: "v1.0.0-nightly.20261120.123456.1.gabcdefabcdef".into(),
            version: artcraft_launcher_core::version::parse("v1.0.0-nightly.20261120.123456.1.gabcdefabcdef"),
            prerelease: true,
            ..Default::default()
        };
        let artifact = Artifact {
            signature: None,
            target: Target { os: "windows".into(), arch: "x86_64".into(), format: "portable_zip".into() },
            asset: Download {
                name: format!("photocraft-{}-windows-x86_64-nightly.zip", release.version.as_ref().unwrap()),
                url: "unused: caller verifies the published asset before table lookup".into(),
                size: 1,
                sha256: "a".repeat(64),
            },
            isolation: Isolation {
                package_identity: "ai.storyteller.photocraft.nightly".into(),
                profile_contract: "nightly".into(),
                profile_version: 1,
                associations: "none".into(),
            },
        };
        (app, release, artifact, Platform { os: Os::Windows, arch: Arch::X64 })
    }

    #[test]
    fn known_nightly_profile_cannot_borrow_a_different_target_package_or_contract() {
        let (app, release, good, platform) = fixture();
        assert_eq!(adapter(app, &release, &good, platform), Ok(Adapter::PhotoCraftWindowsV1));
        let mut changes = Vec::new();
        let mut other = good.clone();
        other.target.os = "linux".into();
        changes.push(other);
        let mut other = good.clone();
        other.target.arch = "aarch64".into();
        changes.push(other);
        let mut other = good.clone();
        other.target.format = "msi".into();
        changes.push(other);
        let mut other = good.clone();
        other.isolation.package_identity = "ai.storyteller.photocraft".into();
        changes.push(other);
        let mut other = good.clone();
        other.isolation.profile_contract = "--new-instance".into();
        changes.push(other);
        let mut other = good.clone();
        other.isolation.profile_version += 1;
        changes.push(other);
        let mut other = good.clone();
        other.isolation.associations = "stable".into();
        changes.push(other);
        let mut other = good.clone();
        other.asset.name = "photocraft-windows-x86_64.zip".into();
        changes.push(other);
        for artifact in changes {
            assert!(adapter(app, &release, &artifact, platform).is_err());
        }
        assert!(adapter(CraftApp::by_id("filmcraft").unwrap(), &release, &good, platform).is_err());
        assert!(adapter(app, &release, &good, Platform { os: Os::Linux, arch: Arch::X64 }).is_err());
    }

    #[test]
    fn staged_unix_rows_cannot_borrow_each_others_payload_or_community_identity() {
        let (app, release, mut artifact, _) = fixture();
        for (platform, os, arch, format, suffix, expected) in [
            (Platform { os: Os::Linux, arch: Arch::X64 }, "linux", "x86_64", "tar_gz", "linux-x86_64-nightly.tar.gz", Adapter::PhotoCraftLinuxV1),
            (
                Platform { os: Os::MacOs, arch: Arch::Arm64 },
                "macos",
                "aarch64",
                "portable_zip",
                "macos-aarch64-nightly.zip",
                Adapter::PhotoCraftMacV1,
            ),
            (
                Platform { os: Os::MacOs, arch: Arch::X64 },
                "macos",
                "x86_64",
                "portable_zip",
                "macos-x86_64-nightly.zip",
                Adapter { platform: Platform { os: Os::MacOs, arch: Arch::X64 }, ..Adapter::PhotoCraftMacV1 },
            ),
        ] {
            artifact.target = Target { os: os.into(), arch: arch.into(), format: format.into() };
            artifact.asset.name = format!("photocraft-{}-{suffix}", release.version.as_ref().unwrap());
            assert_eq!(adapter(app, &release, &artifact, platform), Ok(expected));
            let community = CraftApp { kind: artcraft_launcher_core::catalog::AppKind::Community, ..*app };
            assert!(adapter(&community, &release, &artifact, platform).is_err());
            let asset = artcraft_launcher_core::Asset {
                name: artifact.asset.name.clone(),
                url: format!("https://github.com/{}/releases/download/{}/{}", app.repo, release.tag, artifact.asset.name),
                ..Default::default()
            };
            assert!(expected.bind_release(&release, &asset).is_ok());
            let mut changed = asset.clone();
            changed.name = "photocraft-stable.tar.gz".into();
            assert!(expected.bind_release(&release, &changed).is_err());
            artifact.target.format = "dmg".into();
            assert!(adapter(app, &release, &artifact, platform).is_err());
        }
    }

    #[test]
    fn mac_admission_needs_the_nightly_pin_and_the_stable_signing_team() {
        let stable = CraftApp::by_id("photocraft").unwrap().mac_team;
        assert!(stable.is_some());
        assert!(pinned_mac_team(None, stable).is_err(), "catalog signing metadata alone does not configure the Nightly");
        assert!(pinned_mac_team(Some("OTHERTEAM1"), stable).is_err(), "a pin that drifts from stable's team is refused");
        assert!(pinned_mac_team(stable, None).is_err());
        assert_eq!(pinned_mac_team(stable, stable), Ok(stable.unwrap()));
        assert_eq!(mac_team("photocraft"), Ok(stable.unwrap()), "the shipped pin is the stable PhotoCraft team");
    }

    #[test]
    fn nightly_launch_options_are_typed_and_file_options_cannot_change_the_profile() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        let files = vec!["a file.pcf".into(), PROFILE_ROOT_FLAG.into(), LAUNCH_PROFILE_FLAG.into(), "--".into(), "色.pcf".into()];
        let args = Adapter::PhotoCraftWindowsV1.launch_arguments(&paths, &files).unwrap();
        assert_eq!(LAUNCH_PROFILE_FLAG, "--launch-profile");
        assert_eq!(PROFILE_ROOT_FLAG, "--profile-root");
        assert_eq!(NIGHTLY_V1_CONTRACT, "nightly-v1");
        assert_eq!(
            &args[..5],
            &[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, paths.data.join("profiles").join("photocraft").to_str().unwrap(), "--"]
        );
        assert_eq!(&args[5..], files);
        assert!(!root.path().join("data").exists(), "building an argv performs no filesystem access");
    }

    #[test]
    fn nightly_profile_is_not_beneath_programs_and_has_no_tag_lifetime() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        let profile = Adapter::PhotoCraftWindowsV1.profile_root(&paths).unwrap();
        assert!(!profile.starts_with(paths.apps()));
        assert!(profile.starts_with(&paths.data));
        assert!(Adapter::PhotoCraftWindowsV1.profile_root(&Paths::under(std::path::Path::new("relative"))).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn nightly_state_and_actual_resume_files_cannot_borrow_a_stable_hardlink() {
        let root = tempfile::tempdir().unwrap();
        let stable = Paths::under(&root.path().canonicalize().unwrap());
        let paths = stable.clone().for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        std::fs::create_dir_all(&paths.data).unwrap();
        std::fs::create_dir_all(paths.downloads()).unwrap();
        let sentinel = stable.data.join("stable-sentinel");
        std::fs::write(&sentinel, b"stable bytes").unwrap();
        let modified = std::fs::metadata(&sentinel).unwrap().modified().unwrap();
        std::fs::hard_link(&sentinel, paths.manifest()).unwrap();
        assert!(validate_paths(&paths).is_err());
        std::fs::remove_file(paths.manifest()).unwrap();
        let asset = artcraft_launcher_core::Asset { name: fixture().2.asset.name, size: 123, ..Default::default() };
        let destination = crate::install::download_path(&paths, &asset);
        let partial = crate::http::part_path(&destination, asset.size);
        std::fs::hard_link(&sentinel, &partial).unwrap();
        assert!(validate_download(&paths, &asset).is_err(), "check the exact size-qualified resume file before HTTP can touch it");
        std::fs::remove_file(&partial).unwrap();
        std::fs::hard_link(&sentinel, &destination).unwrap();
        assert!(validate_download(&paths, &asset).is_err());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"stable bytes");
        assert_eq!(std::fs::metadata(&sentinel).unwrap().modified().unwrap(), modified);
    }

    #[cfg(unix)]
    #[test]
    fn nightly_namespace_rejects_an_aliased_parent_before_descending_into_v1() {
        let root = tempfile::tempdir().unwrap();
        let stable = Paths::under(&root.path().canonicalize().unwrap());
        let outside = root.path().join("outside");
        std::fs::create_dir_all(outside.join("v1")).unwrap();
        std::fs::create_dir_all(&stable.data).unwrap();
        std::os::unix::fs::symlink(&outside, stable.data.join("pre-release")).unwrap();
        let paths = stable.for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        assert!(validate_paths(&paths).is_err());
        assert!(!outside.join("v1/installed.json").exists());
    }

    #[test]
    fn nightly_cache_aging_keeps_profiles_and_reuses_the_existing_download_age_policy() {
        use std::time::{Duration, SystemTime};
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        std::fs::create_dir_all(paths.downloads()).unwrap();
        let profile = Adapter::PhotoCraftWindowsV1.profile_root(&paths).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        let sentinel = profile.join("preferences.json");
        std::fs::write(&sentinel, b"user preferences").unwrap();
        let old = paths.downloads().join("old.zip");
        let recent_partial = paths.downloads().join("paused.zip.123.part");
        for file in [&old, &recent_partial] {
            std::fs::write(file, b"download").unwrap();
        }
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(8 * 86_400)))
            .unwrap();
        let aliased = paths.downloads().join("aliased.zip");
        std::fs::hard_link(&sentinel, &aliased).unwrap();
        assert!(clean_downloads(&paths).is_err(), "a shared cache identity refuses housekeeping before any deletion");
        assert!(old.exists(), "validation must finish before aging any other cache entry");
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"user preferences");
        std::fs::remove_file(aliased).unwrap();
        clean_downloads(&paths).unwrap();
        assert!(!old.exists());
        assert!(recent_partial.exists());
        assert_eq!(std::fs::read(sentinel).unwrap(), b"user preferences");
    }

    #[test]
    fn nightly_zip_accepts_the_optional_matching_cli_as_a_root_file() {
        let adapter = Adapter::PhotoCraftWindowsV1;
        let gui = PathBuf::from("photocraft.exe");
        let good = vec![gui.clone(), "LICENSE-MIT".into(), "SECURITY.md".into(), "OFL-Noto.txt".into()];
        assert!(adapter.validate_layout(&good, &good).is_ok());
        let mut with_cli = good.clone();
        with_cli.push("photocraft-cli.exe".into());
        assert!(adapter.validate_layout(&with_cli, &with_cli).is_ok());
        for unwanted in ["portable.txt", "photocraft-cli.exe", "helper.dll", "data/preferences.json", "nested"] {
            let mut entries = good.clone();
            entries.push(unwanted.into());
            assert!(adapter.validate_layout(&good, &entries).is_err(), "{unwanted}");
        }
        assert!(adapter.validate_layout(&[], &good).is_err());
    }

    /// Snapshot of `storytold/craft-common-actions` `nightly-apps.json` at commit `da5ab27`, byte
    /// for byte. Used only to cross-check dynamic catalog derivation in tests; nothing at runtime
    /// reads it.
    const REGISTRY: &str = include_str!("../tests/fixtures/nightly-apps.json");

    // Identity fields from the signed getartcraft.com/launcher-catalog.toml downloaded on
    // 2026-12-23 (SHA-256 4d6628060465c85a2a509456fde7c55e6893974ce2a314651bb7e2eaf18fe19f),
    // limited to the official apps in the registry snapshot's scope. SUITE is generated from
    // the website at build time, and the runtime catalog can also change after the build.
    const REGISTRY_CATALOG: [(&str, &str, &str); 19] = [
        ("anicraft", "AniCraft", "storytold/anicraft"),
        ("cadcraft", "CADCraft", "storytold/cadcraft"),
        ("craft-anything", "Craft Anything", "storytold/craft-anything"),
        ("deckcraft", "DeckCraft", "storytold/deckcraft"),
        ("designcraft", "DesignCraft", "storytold/designcraft"),
        ("effectcraft", "EffectCraft", "storytold/effectcraft"),
        ("figcraft", "FigCraft", "storytold/figcraft"),
        ("filmcraft", "FilmCraft", "storytold/filmcraft"),
        ("gridcraft", "GridCraft", "storytold/gridcraft"),
        ("lightcraft", "LightCraft", "storytold/lightcraft"),
        ("loopcraft", "LoopCraft", "storytold/loopcraft"),
        ("materialcraft", "MaterialCraft", "storytold/materialcraft"),
        ("pdfcraft", "PdfCraft", "storytold/pdfcraft"),
        ("photocraft", "PhotoCraft", "storytold/photocraft"),
        ("soundcraft", "SoundCraft", "storytold/soundcraft"),
        ("stencilcraft", "StencilCraft", "storytold/stencilcraft"),
        ("texturecraft", "TextureCraft", "storytold/texturecraft"),
        ("vectorcraft", "VectorCraft", "storytold/vectorcraft"),
        ("wordcraft", "WordCraft", "storytold/wordcraft"),
    ];

    /// One registry target, flattened to the values a derived `Adapter` checks.
    #[derive(Debug)]
    struct RegistryTarget {
        app: String,
        display: String,
        repository: String,
        os: String,
        arch: String,
        format: String,
        suffix: String,
        package: String,
        profile: String,
        profile_version: u64,
        associations: String,
        entrypoint: String,
        binary: Option<String>,
    }

    fn registry_targets() -> Vec<RegistryTarget> {
        let registry: serde_json::Value = serde_json::from_str(REGISTRY).unwrap();
        assert_eq!(registry["schema"], "craft-nightly-registry/v1");
        let mut targets = Vec::new();
        for (id, app) in registry["apps"].as_object().unwrap() {
            for target in app["targets"].as_array().unwrap() {
                let os = target["target"]["os"].as_str().unwrap().to_string();
                let arch = target["target"]["arch"].as_str().unwrap().to_string();
                let pattern = target["asset_pattern"].as_str().unwrap();
                let prefix = format!("{id}-{{version}}-");
                let suffix = pattern.strip_prefix(prefix.as_str()).expect("an asset pattern names its app and version").to_string();
                let listed = &app["entrypoints"][format!("{os}-{arch}")];
                let entrypoint = listed["entrypoint"].as_str().expect("a registry entrypoint names its entrypoint").to_string();
                let binary = listed["binary"].as_str().expect("a registry entrypoint names its binary");
                let binary = (binary != entrypoint.as_str()).then(|| binary.to_string());
                let isolation = &target["isolation"];
                targets.push(RegistryTarget {
                    app: id.clone(),
                    display: app["display_name"].as_str().unwrap().to_string(),
                    repository: app["repository"].as_str().unwrap().to_string(),
                    os,
                    arch,
                    format: target["target"]["format"].as_str().unwrap().to_string(),
                    suffix,
                    package: isolation["package_identity"].as_str().unwrap().to_string(),
                    profile: isolation["profile_contract"].as_str().unwrap().to_string(),
                    profile_version: isolation["profile_version"].as_u64().unwrap(),
                    associations: isolation["associations"].as_str().unwrap().to_string(),
                    entrypoint,
                    binary,
                });
            }
        }
        targets
    }

    /// Every supported Nightly target in the checked-in registry matches the adapter derived
    /// from the fixed catalog, and community apps are refused.
    #[test]
    fn derived_adapters_match_the_checked_in_registry() {
        let targets = registry_targets();
        let platforms = [
            Platform { os: Os::Windows, arch: Arch::X64 },
            Platform { os: Os::Linux, arch: Arch::X64 },
            Platform { os: Os::MacOs, arch: Arch::Arm64 },
        ];
        let mut catalog = Vec::from(REGISTRY_CATALOG.map(|(id, name, repo)| CraftApp {
            id,
            name,
            repo,
            kind: AppKind::Official,
            ..artcraft_launcher_core::catalog::LAUNCHER
        }));
        catalog.push(CraftApp { id: "test-community", kind: AppKind::Community, ..artcraft_launcher_core::catalog::LAUNCHER });
        let mut derived = Vec::new();
        for app in &catalog {
            for platform in platforms {
                let result = for_catalog_app(app, platform, &catalog);
                if app.kind == AppKind::Official {
                    derived.push(result.unwrap_or_else(|e| panic!("{} {platform:?}: {e}", app.id)));
                } else {
                    assert!(result.is_err(), "community app {} must not get a nightly adapter", app.id);
                }
            }
        }
        assert_eq!(targets.len(), derived.len(), "one derived adapter per registry target");
        let mut matched = vec![false; targets.len()];
        for adapter in derived {
            let expected_badge: Option<PathBuf> = match adapter.os_str() {
                "windows" => None,
                "linux" => Some(PathBuf::from(format!("{}-nightly.png", adapter.app))),
                _ => Some(PathBuf::from(format!("{} Nightly.app/Contents/Resources/{}-nightly.icns", adapter.display(), adapter.app))),
            };
            assert_eq!(adapter.badge(), expected_badge, "{} on {} carries its reviewed badge", adapter.app, adapter.os_str());
            let expected_bundle = (adapter.os_str() == "macos").then(|| (format!("{} Nightly.app", adapter.display()), adapter.package_id()));
            assert_eq!(adapter.bundle(), expected_bundle, "{} on {} keeps to its own macOS bundle", adapter.app, adapter.os_str());
            let found = targets
                .iter()
                .enumerate()
                .filter(|(_, target)| {
                    target.app == adapter.app
                        && target.display == adapter.display()
                        && target.repository == adapter.repository
                        && target.os == adapter.os_str()
                        && target.arch == adapter.arch_str()
                        && target.format == adapter.format_str()
                        && target.suffix == adapter.suffix()
                        && target.package == adapter.package_id()
                        && target.profile == "nightly"
                        && target.profile_version == 1
                        && target.associations == "none"
                        && Path::new(&target.entrypoint) == adapter.executable()
                        && target.binary.as_deref().map(Path::new) == adapter.binary().as_deref()
                })
                .collect::<Vec<_>>();
            assert_eq!(found.len(), 1, "{} on {} {} has exactly one derived adapter", adapter.app, adapter.os_str(), adapter.arch_str());
            matched[found[0].0] = true;
        }
        assert!(matched.iter().all(|matched| *matched), "every registry target is matched by a derived adapter");
    }

    /// The persisted Nightly scheduling key contains `{adapter:?}`: PhotoCraft's three names may
    /// never change, and no two adapters may share one.
    #[test]
    fn adapter_debug_names_stay_the_persisted_lookup_identities() {
        assert_eq!(format!("{:?}", Adapter::PhotoCraftWindowsV1), "PhotoCraftWindowsV1");
        assert_eq!(format!("{:?}", Adapter::PhotoCraftLinuxV1), "PhotoCraftLinuxV1");
        assert_eq!(format!("{:?}", Adapter::PhotoCraftMacV1), "PhotoCraftMacV1");
        let platforms = [
            Platform { os: Os::Windows, arch: Arch::X64 },
            Platform { os: Os::Linux, arch: Arch::X64 },
            Platform { os: Os::MacOs, arch: Arch::Arm64 },
        ];
        let mut names = std::collections::BTreeSet::new();
        let mut total = 0;
        for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|a| a.has_separate_nightly_channel()) {
            for platform in platforms {
                let adapter = for_app(app, platform).unwrap();
                let name = format!("{adapter:?}");
                assert!(name.starts_with(&adapter.display()) && name.ends_with("V1"), "{name}");
                assert!(!name.contains(['{', ':', ' ', ',']), "a derived Debug would print the struct's fields: {name}");
                names.insert(name);
                total += 1;
            }
        }
        assert_eq!(names.len(), total, "every official app and platform has its own lookup identity");
    }

    #[test]
    fn craft_anything_and_pdfcraft_derive_expected_identities_and_flatpak_id() {
        let linux = Platform { os: Os::Linux, arch: Arch::X64 };
        let windows = Platform { os: Os::Windows, arch: Arch::X64 };
        let mac = Platform { os: Os::MacOs, arch: Arch::Arm64 };

        let ca = CraftApp::by_id("craft-anything").unwrap();
        let ca_linux = for_app(ca, linux).unwrap();
        assert_eq!(ca_linux.display(), "CraftAnything");
        assert_eq!(ca_linux.package_id(), "ai.storyteller.craft-anything.nightly");
        assert_eq!(ca_linux.flatpak_id(), "ai.storyteller.craft_anything.nightly");
        assert_eq!(ca_linux.linux_system_package(PackageKind::ArchPkg), "ai.storyteller.craft-anything.nightly");
        assert_eq!(ca_linux.linux_system_package(PackageKind::Deb), "craft-anything-nightly");
        assert_eq!(ca_linux.linux_system_package(PackageKind::Rpm), "craft-anything-nightly");
        assert_eq!(ca_linux.linux_system_binary(), PathBuf::from("/usr/bin/craft-anything-nightly"));
        assert_eq!(ca_linux.executable(), Path::new("craft-anything"));
        assert_eq!(ca_linux.binary(), Some(PathBuf::from("craft-anything-bin")));
        assert_eq!(format!("{ca_linux:?}"), "CraftAnythingLinuxV1");

        let ca_win = for_app(ca, windows).unwrap();
        assert_eq!(ca_win.executable(), Path::new("craft-anything.exe"));
        assert_eq!(format!("{ca_win:?}"), "CraftAnythingWindowsV1");

        let ca_mac = for_app(ca, mac).unwrap();
        assert_eq!(ca_mac.executable(), Path::new("CraftAnything Nightly.app/Contents/MacOS/CraftAnything"));
        assert_eq!(ca_mac.bundle(), Some(("CraftAnything Nightly.app".into(), "ai.storyteller.craft-anything.nightly".into())));
        assert_eq!(format!("{ca_mac:?}"), "CraftAnythingMacV1");

        let pdf = CraftApp::by_id("pdfcraft").unwrap();
        let pdf_linux = for_app(pdf, linux).unwrap();
        assert_eq!(pdf_linux.display(), "PdfCraft");
        assert_eq!(pdf_linux.package_id(), "ai.storyteller.pdfcraft.nightly");
        assert_eq!(pdf_linux.flatpak_id(), "ai.storyteller.pdfcraft.nightly");
        assert_eq!(pdf_linux.executable(), Path::new("pdfcraft"));
        assert_eq!(pdf_linux.binary(), Some(PathBuf::from("pdfcraft-bin")));
        assert_eq!(format!("{pdf_linux:?}"), "PdfCraftLinuxV1");

        let pdf_mac = for_app(pdf, mac).unwrap();
        assert_eq!(pdf_mac.bundle(), Some(("PdfCraft Nightly.app".into(), "ai.storyteller.pdfcraft.nightly".into())));
        assert_eq!(format!("{pdf_mac:?}"), "PdfCraftMacV1");

        // Community apps and unknown IDs are refused.
        assert!(for_app(CraftApp::by_id("solidcraft").unwrap(), linux).is_err());
        assert!(for_app(CraftApp::by_id("mailcraft").unwrap(), linux).is_err());
        let unknown = CraftApp { id: "unknown-app", repo: "storytold/unknown-app", ..*ca };
        assert!(for_app(&unknown, linux).is_err());
        let community = CraftApp { kind: artcraft_launcher_core::catalog::AppKind::Community, ..*ca };
        assert!(for_app(&community, linux).is_err());
    }

    fn cadcraft_fixture() -> (&'static CraftApp, Release, Artifact, Platform) {
        let app = CraftApp::by_id("cadcraft").unwrap();
        let release = Release {
            tag: "v1.0.0-nightly.20261120.123456.1.gabcdefabcdef".into(),
            version: artcraft_launcher_core::version::parse("v1.0.0-nightly.20261120.123456.1.gabcdefabcdef"),
            prerelease: true,
            ..Default::default()
        };
        let artifact = Artifact {
            signature: None,
            target: Target { os: "linux".into(), arch: "x86_64".into(), format: "tar_gz".into() },
            asset: Download {
                name: format!("cadcraft-{}-linux-x86_64-nightly.tar.gz", release.version.as_ref().unwrap()),
                url: "unused: caller verifies the published asset before table lookup".into(),
                size: 1,
                sha256: "a".repeat(64),
            },
            isolation: Isolation {
                package_identity: "ai.storyteller.cadcraft.nightly".into(),
                profile_contract: "nightly".into(),
                profile_version: 1,
                associations: "none".into(),
            },
        };
        (app, release, artifact, Platform { os: Os::Linux, arch: Arch::X64 })
    }

    /// A row admits one app's own payload: no other app's asset name, package identity, profile or
    /// format stands in, and the same payload under another app is refused.
    #[test]
    fn a_generic_app_is_admitted_only_with_its_own_payload_and_profile() {
        let (app, release, good, platform) = cadcraft_fixture();
        let row = adapter(app, &release, &good, platform).unwrap();
        assert_eq!(Some(row), for_app(app, platform).ok());
        assert_eq!(row.app(), "cadcraft");
        assert_eq!(row.display(), "CADCraft");
        assert_eq!(row.os(), Os::Linux);
        assert_eq!(row.kind(), PackageKind::TarGz);
        assert_eq!(row.executable(), Path::new("cadcraft"));
        assert_eq!(row.binary(), Some(PathBuf::from("cadcraft-bin")));
        assert_eq!(row.badge(), Some(PathBuf::from("cadcraft-nightly.png")));
        assert_eq!(row.bundle(), None);
        let version = release.version.as_ref().unwrap();
        let mut changes = Vec::new();
        for name in [
            format!("anicraft-{version}-linux-x86_64-nightly.tar.gz"),
            format!("photocraft-{version}-linux-x86_64-nightly.tar.gz"),
            format!("cadcraft-{version}-linux-x86_64.zip"),
        ] {
            let mut other = good.clone();
            other.asset.name = name;
            changes.push(other);
        }
        let mut other = good.clone();
        other.isolation.package_identity = "ai.storyteller.anicraft.nightly".into();
        changes.push(other);
        let mut other = good.clone();
        other.isolation.profile_contract = "stable".into();
        changes.push(other);
        let mut other = good.clone();
        other.isolation.profile_version = 2;
        changes.push(other);
        let mut other = good.clone();
        other.isolation.associations = "stable".into();
        changes.push(other);
        let mut other = good.clone();
        other.target.format = "AppImage".into();
        changes.push(other);
        let mut other = good.clone();
        other.target.os = "macos".into();
        changes.push(other);
        for artifact in changes {
            assert!(adapter(app, &release, &artifact, platform).is_err(), "{:?}", artifact.asset.name);
        }
        let photocraft = CraftApp::by_id("photocraft").unwrap();
        assert!(adapter(photocraft, &release, &good, platform).is_err(), "PhotoCraft cannot install CADCraft's payload");
        let community = CraftApp { kind: artcraft_launcher_core::catalog::AppKind::Community, ..*app };
        assert!(adapter(&community, &release, &good, platform).is_err(), "a community build is not the official app");
    }

    /// Every row launches with its own profile root, the version-1 selector and a literal file tail.
    #[test]
    fn a_generic_app_launches_with_its_own_profile_root_and_literal_arguments() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        let adapter = for_app(CraftApp::by_id("cadcraft").unwrap(), Platform { os: Os::Linux, arch: Arch::X64 }).unwrap();
        let files = vec!["drawing.dxf".into(), PROFILE_ROOT_FLAG.into(), "--".into()];
        let args = adapter.launch_arguments(&paths, &files).unwrap();
        assert_eq!(
            &args[..5],
            &[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, paths.data.join("profiles").join("cadcraft").to_str().unwrap(), "--"]
        );
        assert_eq!(&args[5..], files.as_slice());
        for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|a| a.has_separate_nightly_channel()) {
            for platform in [
                Platform { os: Os::Windows, arch: Arch::X64 },
                Platform { os: Os::Linux, arch: Arch::X64 },
                Platform { os: Os::MacOs, arch: Arch::Arm64 },
            ] {
                let adapter = for_app(app, platform).unwrap();
                let args = adapter.launch_arguments(&paths, &[]).unwrap();
                assert_eq!(&args[1], NIGHTLY_V1_CONTRACT, "{}", app.id);
                assert_eq!(&args[3], paths.data.join("profiles").join(app.id).to_str().unwrap(), "{}", app.id);
            }
        }
        assert!(!root.path().join("data").exists(), "building an argv performs no filesystem access");
    }

    #[test]
    fn linux_formats_map_to_expected_kinds_suffixes_and_package_identities() {
        let (app, release, mut artifact, platform) = cadcraft_fixture();
        let version = release.version.as_ref().unwrap();
        let row = for_app(app, platform).unwrap();
        assert_eq!(row.package_id(), "ai.storyteller.cadcraft.nightly");
        assert_eq!(row.linux_system_package(PackageKind::Deb), "cadcraft-nightly");
        assert_eq!(row.linux_system_package(PackageKind::Rpm), "cadcraft-nightly");
        assert_eq!(row.linux_system_package(PackageKind::ArchPkg), "ai.storyteller.cadcraft.nightly");
        assert_eq!(row.linux_system_binary(), PathBuf::from("/usr/bin/cadcraft-nightly"));
        for (format, expected_kind, suffix) in [
            ("flatpak", PackageKind::Flatpak, "linux-x86_64.flatpak"),
            ("deb", PackageKind::Deb, "linux-x86_64.deb"),
            ("rpm", PackageKind::Rpm, "linux-x86_64.rpm"),
            ("appimage", PackageKind::AppImage, "linux-x86_64.AppImage"),
            ("arch_pkg", PackageKind::ArchPkg, "linux-x86_64.pkg.tar.zst"),
            ("tar_gz", PackageKind::TarGz, "linux-x86_64-nightly.tar.gz"),
        ] {
            assert_eq!(linux_format_kind(format), Some(expected_kind));
            assert_eq!(linux_format_suffix(expected_kind), Some(suffix));
            artifact.target.format = format.into();
            artifact.asset.name = format!("cadcraft-{version}-{suffix}");
            assert_eq!(adapter_for_artifact(app, &release, &artifact, platform), Ok((row, expected_kind)));
            let asset = artcraft_launcher_core::Asset {
                name: artifact.asset.name.clone(),
                url: format!("https://github.com/{}/releases/download/{}/{}", app.repo, release.tag, artifact.asset.name),
                ..Default::default()
            };
            assert!(row.bind_release_for_kind(expected_kind, &release, &asset).is_ok());
            // Mismatched format/suffix is refused.
            artifact.asset.name = format!("cadcraft-{version}-linux-x86_64-nightly.zip");
            assert!(adapter_for_artifact(app, &release, &artifact, platform).is_err());
        }
        assert_eq!(linux_format_kind("msi"), None);
        assert_eq!(linux_format_suffix(PackageKind::Msi), None);
        assert_eq!(row.appimage_name(), "cadcraft-nightly.AppImage");
        assert_eq!(row.record_executable(PackageKind::AppImage), PathBuf::from("cadcraft-nightly.AppImage"));
        assert_eq!(row.record_executable(PackageKind::TarGz), PathBuf::from("cadcraft"));
        assert!(Adapter::PhotoCraftWindowsV1.supports_kind(PackageKind::PortableZip));
        assert!(!Adapter::PhotoCraftWindowsV1.supports_kind(PackageKind::Flatpak));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_validate_record_handles_flatpak_system_packages_and_rejects_mismatches() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        let row = Adapter::PhotoCraftLinuxV1;
        let version = "1.0.0-nightly.20261120.10.1.gabcdefabcdef";

        // Valid user-scope Flatpak record.
        let flatpak = crate::manifest::Record {
            version: version.into(),
            kind: PackageKind::Flatpak,
            path: PathBuf::from("ai.storyteller.photocraft.nightly"),
            installed_at: 1,
            files: Vec::new(),
            needs_root: false,
        };
        assert!(row.validate_record(&paths, &flatpak).is_ok());
        assert!(row.validate_record(&paths, &crate::manifest::Record { needs_root: true, ..flatpak.clone() }).is_err());
        assert!(
            row.validate_record(&paths, &crate::manifest::Record { path: PathBuf::from("ai.storyteller.photocraft"), ..flatpak.clone() }).is_err()
        );
        assert!(row.validate_record(&paths, &crate::manifest::Record { files: vec![PathBuf::from("/tmp/x")], ..flatpak }).is_err());

        // Hyphenated app IDs use the underscore-sanitized Flatpak application ID.
        let ca = for_app(CraftApp::by_id("craft-anything").unwrap(), Platform { os: Os::Linux, arch: Arch::X64 }).unwrap();
        let ca_flatpak = crate::manifest::Record {
            version: version.into(),
            kind: PackageKind::Flatpak,
            path: PathBuf::from("ai.storyteller.craft_anything.nightly"),
            installed_at: 1,
            files: Vec::new(),
            needs_root: false,
        };
        assert!(ca.validate_record(&paths, &ca_flatpak).is_ok());
        assert!(
            ca.validate_record(&paths, &crate::manifest::Record { path: PathBuf::from("ai.storyteller.craft-anything.nightly"), ..ca_flatpak })
                .is_err()
        );

        // Valid system package records (Deb, Rpm, ArchPkg).
        for kind in [PackageKind::Deb, PackageKind::Rpm, PackageKind::ArchPkg] {
            let sys = crate::manifest::Record {
                version: version.into(),
                kind,
                path: PathBuf::from("/usr/bin/photocraft-nightly"),
                installed_at: 1,
                files: Vec::new(),
                needs_root: true,
            };
            assert!(row.validate_record(&paths, &sys).is_ok(), "{kind:?}");
            assert!(row.validate_record(&paths, &crate::manifest::Record { needs_root: false, ..sys.clone() }).is_err(), "{kind:?}");
            assert!(
                row.validate_record(&paths, &crate::manifest::Record { path: PathBuf::from("/usr/bin/photocraft"), ..sys.clone() }).is_err(),
                "{kind:?}"
            );
            assert!(
                row.validate_record(&paths, &crate::manifest::Record { files: vec![PathBuf::from("/usr/bin/photocraft-nightly")], ..sys }).is_err()
            );
        }

        // AppImage with needs_root: true, unsupported kind, or non-nightly version are refused.
        let bad_appimage = crate::manifest::Record {
            version: version.into(),
            kind: PackageKind::AppImage,
            path: paths.apps().join("photocraft/photocraft-nightly.AppImage"),
            installed_at: 1,
            files: Vec::new(),
            needs_root: true,
        };
        assert!(row.validate_record(&paths, &bad_appimage).is_err());
        let bad_kind = crate::manifest::Record { kind: PackageKind::Msi, ..bad_appimage.clone() };
        assert!(row.validate_record(&paths, &bad_kind).is_err());
        let bad_version = crate::manifest::Record { version: "1.0.0".into(), kind: PackageKind::Flatpak, needs_root: false, ..bad_appimage };
        assert!(row.validate_record(&paths, &bad_version).is_err());
    }
}
