//! Finding Craft Apps that are already installed, however they got there.
//!
//! - macOS: `<App>.app` in `/Applications` or `~/Applications`, read from its `Info.plist`.
//! - Windows: the Windows Installer's uninstall entries (`Learning Machines LLC`), and portable
//!   copies the launcher unpacked.
//! - Linux: AppImages in `~/Applications` (where the launcher and AppImageLauncher put them),
//!   `~/AppImages` (Gear Lever) and `~/.local/bin`, Debian/RPM packages, Flatpaks, and tarball
//!   installs.
//! - FreeBSD: tarball installs and `/usr/local/bin/<app>`.

use std::path::{Path, PathBuf};

use artcraft_launcher_core::protocol::InstallLocations;
use artcraft_launcher_core::{CraftApp, InstallSource, Installed, version};

use crate::manifest::Manifest;

/// One look at the system, shared by every app's detection (package lists, AppImage folders,
/// Flatpak remotes, and Windows Uninstall entries are read once).
#[derive(Default)]
pub struct Snapshot {
    #[cfg(target_os = "linux")]
    packages: Vec<crate::packages::Package>,
    /// The install folders chosen in the settings; AppImages moved or installed there are found too.
    #[cfg(target_os = "linux")]
    chosen: InstallLocations,
    /// Pre-scanned `.appimage` files across [`linux::appimage_dirs`] in folder order (sorted by
    /// path within each folder). `None` on [`Snapshot::default`], which falls back to reading disk.
    #[cfg(target_os = "linux")]
    appimage_files: Option<Vec<(PathBuf, String)>>,
    /// Cached `flatpak remotes` output keyed by installation scope argument (`--user`, `--system`,
    /// `--installation=<name>`), populated once in [`Snapshot::take`] for installed Craft Flatpaks.
    #[cfg(target_os = "linux")]
    flatpak_remotes: std::collections::HashMap<String, Option<String>>,
    /// Pre-read Windows Installer uninstall entries matching Craft apps across HKLM64, HKLM32,
    /// and HKCU. `None` on [`Snapshot::default`], which falls back to reading the registry.
    #[cfg(windows)]
    uninstall_entries: Option<Vec<UninstallEntry>>,
}

impl Snapshot {
    /// The package of `app` this snapshot found under the first manager in `order` that has one.
    pub(crate) fn package(&self, app: &CraftApp, order: &[InstallSource]) -> Option<&crate::packages::Package> {
        #[cfg(target_os = "linux")]
        {
            crate::packages::find(app, &self.packages, order)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (app, order);
            None
        }
    }

    pub fn take() -> Self {
        #[cfg(target_os = "linux")]
        {
            let packages = linux::packages();
            let flatpak_remotes = linux::flatpak_remotes_for(&packages);
            let appimage_files = Some(linux::scan_appimage_dirs(&linux::appimage_dirs()));
            Self { packages, chosen: InstallLocations::default(), appimage_files, flatpak_remotes }
        }
        #[cfg(windows)]
        {
            Self { uninstall_entries: Some(windows::read_uninstall_entries(None)) }
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            Self::default()
        }
    }

    /// Also look in the install folders chosen in the settings.
    pub fn with_install_locations(self, locations: &InstallLocations) -> Self {
        #[cfg(target_os = "linux")]
        {
            Self { chosen: locations.clone(), ..self }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = locations;
            self
        }
    }

    /// The chosen folders `app` can be in: its own, then the shared one. Another app's folder is not one of them.
    #[cfg(target_os = "linux")]
    fn chosen_dirs(&self, app: &CraftApp) -> Vec<PathBuf> {
        let folders = self.chosen.per_app.get(app.id).into_iter().chain(&self.chosen.root);
        folders
            .filter_map(|folder| {
                if folder == "~" {
                    dirs::home_dir()
                } else if let Some(relative) = folder.strip_prefix("~/") {
                    dirs::home_dir().map(|home| home.join(relative))
                } else {
                    Some(PathBuf::from(folder))
                }
            })
            .collect()
    }
}

/// What's installed of `app`, best source first.
pub fn detect(app: &CraftApp, manifest: &Manifest, snapshot: &Snapshot) -> Option<Installed> {
    let _ = snapshot;
    #[cfg(target_os = "freebsd")]
    if let Some(found) = freebsd::release_package(app) {
        return Some(found);
    }
    if let Some(found) = from_manifest(app, manifest) {
        return Some(found);
    }
    #[cfg(target_os = "macos")]
    return macos::detect(app);
    #[cfg(windows)]
    return windows::detect_with_snapshot(app, snapshot).map(|found| with_recorded_release(found, manifest.releases.get(app.id)));
    #[cfg(target_os = "linux")]
    return linux::detect(app, snapshot);
    #[cfg(target_os = "freebsd")]
    return freebsd::detect(app);
    #[allow(unreachable_code)]
    None
}

pub(crate) fn from_manifest(app: &CraftApp, manifest: &Manifest) -> Option<Installed> {
    let rec = manifest.apps.get(app.id)?;
    if !rec.path.exists() {
        return None;
    }
    // On macOS the bundle itself is the truth (the app may have updated itself).
    #[cfg(target_os = "macos")]
    if rec.kind == artcraft_launcher_core::PackageKind::Dmg {
        return macos::read_bundle(app, &rec.path);
    }
    Some(Installed {
        version: version::parse(&rec.version),
        source: InstallSource::Launcher,
        location: rec.path.display().to_string(),
        package: None,
        externally_managed: false,
        origin: None,
        installation: None,
    })
}

/// `found` with the full version of the release the launcher installed it from, where Windows
/// Installer dropped that version's pre-release label (`0.24.0-rc.1` registered as `0.24.0`). Only
/// for the exact registration that install recorded (same product code) and the same numbers:
/// any other copy keeps the version it reports, and a pre-release is never guessed from the
/// numbers alone. Other platforms record the full version themselves (macOS `<App>Version`,
/// Debian and RPM `~rc.1`, the launcher's own record of what it unpacked).
#[cfg(any(windows, test))]
pub(crate) fn with_recorded_release(mut found: Installed, recorded: Option<&crate::manifest::InstalledRelease>) -> Installed {
    if let Some(full) = recorded_full_version(&found, recorded) {
        found.version = Some(full);
    }
    found
}

/// The full version `recorded` gives `found`, when the record describes that very copy: the same
/// registration (product code) and the same major, minor and patch numbers as the version Windows
/// reports. Only the pre-release label is what Windows Installer drops, never the numbers, so a
/// record with other numbers is not read at all.
pub(crate) fn recorded_full_version(found: &Installed, recorded: Option<&crate::manifest::InstalledRelease>) -> Option<version::Version> {
    let recorded = recorded?;
    let same_copy = found.source == InstallSource::Msi && found.package.as_deref().is_some_and(|code| code.eq_ignore_ascii_case(&recorded.package));
    let full = version::parse(&recorded.version)?;
    let seen = found.version.as_ref()?;
    (same_copy && seen.pre.is_empty() && (seen.major, seen.minor, seen.patch) == (full.major, full.minor, full.patch)).then_some(full)
}

/// Whether the launcher's record `recorded` describes the copy `found` the same way detection
/// reads it ([`recorded_full_version`]). The fallback decision asks this, so it reads the record
/// only where detection does: a record whose numbers don't match the copy is no record of it, and
/// nothing may be concluded from it.
pub(crate) fn record_describes(found: Option<&Installed>, recorded: Option<&crate::manifest::InstalledRelease>) -> bool {
    found.is_some_and(|found| recorded_full_version(found, recorded).is_some())
}

/// Whether a file name is an AppImage of the app with asset stems `stems`, and the version its
/// name gives. Matches only the names a release AppImage ends up with: the release's own
/// (`photocraft-0.6.0-linux-x86_64.AppImage`) and the bare app name Gear Lever renames it to
/// (`photocraft.appimage`, version unknown). The extension's case doesn't matter.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn appimage_version(name: &str, stems: &[&str]) -> Option<Option<String>> {
    let split = name.len().checked_sub(".appimage".len())?;
    let (base, ext) = (name.get(..split)?, name.get(split..)?);
    if !ext.eq_ignore_ascii_case(".appimage") {
        return None;
    }
    if stems.iter().any(|s| base.eq_ignore_ascii_case(s)) {
        return Some(None);
    }
    let parsed = artcraft_launcher_core::platform::parse_asset_name(&format!("{base}.AppImage"), stems)?;
    (parsed.kind == artcraft_launcher_core::PackageKind::AppImage && parsed.token.starts_with("linux-")).then_some(Some(parsed.version))
}

/// Who our Windows Installer packages name as their publisher. A community app's names its own
/// ([`CraftApp::msi_publisher`]).
#[cfg_attr(not(windows), allow(dead_code))]
const PUBLISHER: &str = "Learning Machines LLC";

/// Whether an uninstall entry's `DisplayName` and `Publisher` are `app`'s, under any name its
/// installers have registered.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_installer_entry(app: &CraftApp, display_name: &str, publisher: &str) -> bool {
    publisher == app.msi_publisher.unwrap_or(PUBLISHER) && app.names().any(|n| n == display_name)
}

/// Where a Windows install of `app` may keep its exe, in the order to try: the entry's
/// `InstallLocation`, then `<App>` under each install root (the `ArtCraft` suite folder first, then the
/// root itself, for Program Files and the per-user Programs folder) for each name the app has had,
/// and in each folder `<stem>.exe` for each stem, current first. Doesn't touch the disk.
#[cfg_attr(not(windows), allow(dead_code))]
fn exe_candidates(app: &CraftApp, location: Option<&Path>, program_files: &[PathBuf]) -> Vec<PathBuf> {
    let in_program_files = program_files.iter().flat_map(|root| app.names().map(move |n| root.join(n)));
    let dirs = location.map(Path::to_path_buf).into_iter().chain(in_program_files);
    dirs.flat_map(|d| app.stems().map(move |s| d.join(format!("{s}.exe")))).collect()
}

/// The folder under `ArtCraft` that the MSI installs to when it is not the display name: the launcher
/// installs to `ArtCraft\Launcher`, the apps to `ArtCraft\<App>`.
#[cfg_attr(not(windows), allow(dead_code))]
fn suite_folders(app: &CraftApp, roots: &[PathBuf]) -> Vec<PathBuf> {
    if app.id != artcraft_launcher_core::catalog::LAUNCHER_ID {
        return Vec::new();
    }
    roots.iter().map(|root| root.join("ArtCraft").join("Launcher")).collect()
}

/// The registry keys an MSI records its install folder in (value `InstallDir`). The launcher's package
/// keeps its own key, under the publisher name.
#[cfg_attr(not(windows), allow(dead_code))]
fn install_dir_keys(app: &CraftApp) -> Vec<String> {
    let mut keys = vec![format!(r"SOFTWARE\{}", app.name)];
    if app.id == artcraft_launcher_core::catalog::LAUNCHER_ID {
        keys.push(format!(r"SOFTWARE\{PUBLISHER}\{}", app.name));
    }
    keys
}

/// Version from `<app> --version` output. Binaries print the machine id (`photocraft 0.7.0`),
/// the display name (`SoundCraft 0.5.0`), or a former id (`printcraft 0.2.1` for PdfCraft).
#[cfg_attr(not(any(target_os = "linux", target_os = "freebsd")), allow(dead_code))]
fn parse_cli_version(line: &str, app: &CraftApp) -> Option<version::Version> {
    let line = line.trim();
    for prefix in app.stems().chain(std::iter::once(app.name)) {
        if let Some(rest) = strip_cli_prefix(line, prefix)
            && let Some(tok) = rest.split_whitespace().next()
            && let Some(v) = version::parse(tok)
        {
            return Some(v);
        }
    }
    version::parse_package(line)
}

fn strip_cli_prefix<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let (head, rest) = line.split_at_checked(prefix.len())?;
    if !head.eq_ignore_ascii_case(prefix) {
        return None;
    }
    match rest.chars().next() {
        None => Some(rest),
        Some(c) if c.is_ascii_whitespace() => Some(rest),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
pub mod macos {
    use std::path::{Path, PathBuf};

    use super::{CraftApp, InstallSource, Installed, version};

    /// Where a `.app` might be: the system and the user's Applications folders.
    pub fn candidates(app: &CraftApp) -> Vec<PathBuf> {
        let home = dirs::home_dir();
        let mut out = Vec::new();
        for name in app.mac_bundle_names() {
            let bundle = format!("{name}.app");
            out.push(Path::new("/Applications").join(&bundle));
            if let Some(home) = &home {
                out.push(home.join("Applications").join(&bundle));
            }
        }
        out
    }

    /// Finds an installed `.app` bundle for `app` in the standard Applications folders.
    pub fn detect(app: &CraftApp) -> Option<Installed> {
        candidates(app).iter().find_map(|p| read_bundle(app, p))
    }

    /// Reads a bundle's `Info.plist`; `None` unless it's really this app.
    pub fn read_bundle(app: &CraftApp, path: &Path) -> Option<Installed> {
        let plist = plist::Value::from_file(path.join("Contents/Info.plist")).ok()?;
        let dict = plist.as_dictionary()?;
        // Its current bundle id or an older one (SolidCraft was ai.storyteller.solidcraft).
        let id = dict.get("CFBundleIdentifier")?.as_string()?;
        if !app.bundle_ids().any(|b| b == id) {
            return None;
        }
        // `<App>Version` carries the full version including a pre-release suffix;
        // CFBundleShortVersionString only has the numbers.
        let full_keys: Vec<String> = app.mac_bundle_names().map(|n| format!("{n}Version")).collect();
        let text = full_keys
            .iter()
            .map(String::as_str)
            .chain(["CFBundleShortVersionString", "CFBundleVersion"])
            .find_map(|k| dict.get(k).and_then(plist::Value::as_string));
        Some(Installed {
            version: text.and_then(version::parse),
            source: InstallSource::MacApp,
            location: path.display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        })
    }
}

/// Newest version first; an entry with no version comes after every entry with one.
#[cfg(any(windows, test))]
fn newest_first(a: Option<&version::Version>, b: Option<&version::Version>) -> std::cmp::Ordering {
    match (b, a) {
        (Some(x), Some(y)) => version::compare(x, y),
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// Which Windows Uninstall registry root an entry came from, in scan priority order.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UninstallRoot {
    Hklm64,
    Hklm32,
    Hkcu,
}

#[cfg(any(windows, test))]
impl UninstallRoot {
    fn scope(self) -> crate::install::MsiScope {
        match self {
            Self::Hkcu => crate::install::MsiScope::PerUser,
            Self::Hklm64 | Self::Hklm32 => crate::install::MsiScope::PerMachine,
        }
    }
}

/// One Windows Installer uninstall row read from the registry, shared across every app in a
/// [`Snapshot`].
#[cfg(any(windows, test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UninstallEntry {
    pub(crate) root: UninstallRoot,
    pub(crate) product_code: String,
    pub(crate) display_name: String,
    pub(crate) publisher: String,
    pub(crate) version: Option<version::Version>,
    pub(crate) install_location: Option<PathBuf>,
}

/// The context every uninstall record of `product_code` for `app` places it in, from a pre-read
/// uninstall list (not deduplicated, so a copy registered in both machine and user hives returns
/// `None`).
#[cfg(any(windows, test))]
pub(crate) fn record_scope_from_entries(app: &CraftApp, product_code: &str, entries: &[UninstallEntry]) -> Option<crate::install::MsiScope> {
    let scopes = entries
        .iter()
        .filter(|e| e.product_code.eq_ignore_ascii_case(product_code) && is_installer_entry(app, &e.display_name, &e.publisher))
        .map(|e| e.root.scope());
    crate::msi_context::single_scope(scopes)
}

/// Distinct uninstall rows belonging to `app`, preserving root order and keeping the first record
/// seen for each product code.
#[cfg(any(windows, test))]
pub(crate) fn matching_uninstall_entries<'a>(app: &CraftApp, entries: &'a [UninstallEntry]) -> Vec<&'a UninstallEntry> {
    let mut out: Vec<&'a UninstallEntry> = Vec::new();
    for entry in entries {
        if !is_installer_entry(app, &entry.display_name, &entry.publisher) || out.iter().any(|m| m.product_code == entry.product_code) {
            continue;
        }
        out.push(entry);
    }
    out
}

/// Precomputed publisher → display-name lookup table for a single Windows Uninstall registry
/// pass across either one app or the entire catalog (plus the launcher).
#[cfg(any(windows, test))]
pub(crate) struct UninstallFilters {
    by_publisher: std::collections::HashMap<&'static str, std::collections::HashSet<&'static str>>,
}

#[cfg(any(windows, test))]
impl UninstallFilters {
    pub(crate) fn new(only_app: Option<&CraftApp>) -> Self {
        let mut by_publisher: std::collections::HashMap<&'static str, std::collections::HashSet<&'static str>> = std::collections::HashMap::new();
        let mut add = |app: &CraftApp| {
            let publisher = app.msi_publisher.unwrap_or(PUBLISHER);
            let names = by_publisher.entry(publisher).or_default();
            names.extend(app.names());
        };
        if let Some(app) = only_app {
            add(app);
        } else {
            for app in artcraft_launcher_core::hosted_catalog::apps().iter().chain(std::iter::once(&artcraft_launcher_core::catalog::LAUNCHER)) {
                add(app);
            }
        }
        Self { by_publisher }
    }

    pub(crate) fn matches_publisher(&self, publisher: &str) -> bool {
        self.by_publisher.contains_key(publisher)
    }

    pub(crate) fn matches(&self, publisher: &str, display_name: &str) -> bool {
        self.by_publisher.get(publisher).is_some_and(|names| names.contains(display_name))
    }
}

#[cfg(windows)]
pub mod windows {
    use std::path::PathBuf;

    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    use winreg::{HKEY, RegKey};

    use super::{
        CraftApp, InstallSource, Installed, Snapshot, UninstallEntry, UninstallFilters, UninstallRoot, exe_candidates, install_dir_keys,
        is_installer_entry, suite_folders, version,
    };

    const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

    /// Reads the ProductVersion string from a program's VERSIONINFO, in the first language that
    /// has one, without running the program or any other process.
    pub fn executable_version(path: &std::path::Path) -> Option<artcraft_launcher_core::version::Version> {
        let path = dunce::canonicalize(path).ok()?;
        let info = winsafe::HVERSIONINFO::GetFileVersionInfo(path.to_str()?).ok()?;
        let listed = info.langs_and_cps().map(<[_]>::to_vec).unwrap_or_default();
        let product = string_tables(&listed).into_iter().find_map(|table| info.str_val(table, "ProductVersion").ok())?;
        version::parse(product.trim())
    }

    /// The string tables to look in: the languages the file lists, then U.S. English in UTF-16,
    /// Windows-1252 and no code page, as .NET's `FileVersionInfo` also tries when a file lists none
    /// or its listed one has no strings.
    pub(crate) fn string_tables(listed: &[(winsafe::LANGID, winsafe::co::CP)]) -> Vec<(winsafe::LANGID, winsafe::co::CP)> {
        use winsafe::{LANGID, co};
        let us = LANGID::new(co::LANG::ENGLISH, co::SUBLANG::ENGLISH_US);
        listed.iter().copied().chain([(us, co::CP::UTF16), (us, co::CP::WINDOWS_1252), (us, co::CP::ACP)]).collect()
    }

    /// An MSI install found in the registry.
    pub struct MsiInstall {
        pub product_code: String,
        pub version: Option<artcraft_launcher_core::version::Version>,
        pub exe: Option<PathBuf>,
        /// Who the copy is installed for, as Windows Installer registers it. Only when that gives
        /// no single answer is it the context of the uninstall record that named the copy.
        pub scope: crate::install::MsiScope,
        /// Whether `scope` is the strict answer an update keeps (`msi_context::update_scope`), and
        /// `exe` was therefore looked up in that context. False when Windows Installer ran and gave
        /// no context or two: `scope` is then only the record's hive, enough to list and open the
        /// copy, and never proof of who owns it. Anything that removes or moves a copy asks for this.
        pub confirmed: bool,
    }

    /// Where the uninstall records of an MSI are kept: the machine's (both registry views) and the account's own.
    const UNINSTALL_ROOTS: [(UninstallRoot, HKEY, u32); 3] = [
        (UninstallRoot::Hklm64, HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
        (UninstallRoot::Hklm32, HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        (UninstallRoot::Hkcu, HKEY_CURRENT_USER, 0),
    ];

    fn root_hive_flags(root: UninstallRoot) -> (HKEY, u32) {
        match root {
            UninstallRoot::Hklm64 => (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
            UninstallRoot::Hklm32 => (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
            UninstallRoot::Hkcu => (HKEY_CURRENT_USER, 0),
        }
    }

    fn record_context(hive: HKEY) -> crate::install::MsiScope {
        if hive == HKEY_CURRENT_USER { crate::install::MsiScope::PerUser } else { crate::install::MsiScope::PerMachine }
    }

    /// Who the copy behind one uninstall record is installed for, and the registry root its folder
    /// and program are looked up in. The strict answer (`confirmed`, from Windows Installer's own
    /// registration) decides: a copy installed for one account can leave its uninstall record with
    /// the machine's, and its folder is then recorded under the account. Only without that answer
    /// does the record's own hive decide, with the view it was read in.
    ///
    /// `location` is the record's `InstallLocation`. It is kept only when the record's own root
    /// stands: a record left in the other context can name a folder from an earlier install there,
    /// and the copy's place is then what its own context recorded (`InstallDir`, `App Paths`).
    pub(super) fn registered_root(
        confirmed: Option<crate::install::MsiScope>,
        hive: HKEY,
        flags: u32,
        location: Option<PathBuf>,
    ) -> (crate::install::MsiScope, HKEY, u32, Option<PathBuf>) {
        use crate::install::MsiScope;
        let recorded = record_context(hive);
        match confirmed {
            Some(MsiScope::PerUser) if recorded != MsiScope::PerUser => (MsiScope::PerUser, HKEY_CURRENT_USER, 0, None),
            Some(MsiScope::PerMachine) if recorded != MsiScope::PerMachine => (MsiScope::PerMachine, HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY, None),
            _ => (recorded, hive, flags, location),
        }
    }

    /// The context every uninstall record of `product_code` places it in, when Windows Installer cannot be
    /// asked. All records are read, not the deduplicated list, so a copy registered both per-user and
    /// per-machine gives no answer and the update stops.
    pub fn record_scope(app: &CraftApp, product_code: &str) -> Option<crate::install::MsiScope> {
        let scopes = UNINSTALL_ROOTS.into_iter().filter_map(|(uninstall_root, hive, flags)| {
            let root = RegKey::predef(hive).open_subkey_with_flags(UNINSTALL, KEY_READ | flags).ok()?;
            let key = root.open_subkey_with_flags(product_code, KEY_READ | flags).ok()?;
            let name: String = key.get_value("DisplayName").unwrap_or_default();
            let publisher: String = key.get_value("Publisher").unwrap_or_default();
            is_installer_entry(app, &name, &publisher).then(|| uninstall_root.scope())
        });
        crate::msi_context::single_scope(scopes)
    }

    /// How an exe path is stored in `Installed::location`. One function builds it for `detect` and for
    /// the comparison below, so the two can never disagree on spelling.
    fn location_text(exe: &std::path::Path) -> String {
        exe.display().to_string()
    }

    /// Whether `location` is the exe the record `product_code` resolves in its own scope. False for
    /// a path that only the launch fallback (`exe_in_any_scope`) found, so an update never takes its
    /// folder from another scope.
    pub fn location_is_in_record_scope(app: &CraftApp, product_code: &str, location: &str) -> bool {
        msi_installs(app).into_iter().find(|m| m.product_code == product_code).and_then(|m| m.exe).is_some_and(|exe| location_text(&exe) == location)
    }

    fn read_uninstall_entry(
        uninstall_root: UninstallRoot,
        root: &RegKey,
        flags: u32,
        code: String,
        filters: &UninstallFilters,
    ) -> Option<UninstallEntry> {
        // App-authored uninstall rows are not MSI product identities.
        if !crate::msi_context::valid_product_code(&code) {
            return None;
        }
        let key = root.open_subkey_with_flags(&code, KEY_READ | flags).ok()?;
        let publisher: String = key.get_value("Publisher").unwrap_or_default();
        if !filters.matches_publisher(&publisher) {
            return None;
        }
        let display_name: String = key.get_value("DisplayName").unwrap_or_default();
        if !filters.matches(&publisher, &display_name) {
            return None;
        }
        let version = key.get_value::<String, _>("DisplayVersion").ok().and_then(|v| version::parse(&v));
        let location: String = key.get_value("InstallLocation").unwrap_or_default();
        let install_location = (!location.is_empty()).then(|| PathBuf::from(location));
        Some(UninstallEntry { root: uninstall_root, product_code: code, display_name, publisher, version, install_location })
    }

    /// Reads matching Windows Installer uninstall rows across all three Uninstall roots in one
    /// pass (not deduplicated, so `record_scope_from_entries` sees every registration).
    pub(crate) fn read_uninstall_entries(only_app: Option<&CraftApp>) -> Vec<UninstallEntry> {
        let filters = UninstallFilters::new(only_app);
        let mut entries = Vec::new();
        for (uninstall_root, hive, flags) in UNINSTALL_ROOTS {
            let Ok(root) = RegKey::predef(hive).open_subkey_with_flags(UNINSTALL, KEY_READ | flags) else { continue };
            for code in root.enum_keys().flatten() {
                if let Some(entry) = read_uninstall_entry(uninstall_root, &root, flags, code, &filters) {
                    entries.push(entry);
                }
            }
        }
        entries
    }

    /// Resolves every Windows Installer entry for `app` from a pre-read uninstall table, newest first.
    fn msi_installs_from_entries(app: &CraftApp, entries: &[UninstallEntry]) -> Vec<MsiInstall> {
        let mut out = Vec::new();
        for entry in super::matching_uninstall_entries(app, entries) {
            let (hive, flags) = root_hive_flags(entry.root);
            // The same strict check an update uses: an answer that is missing or doubled confirms nothing.
            let confirmed = crate::msi_context::update_scope(true, Some(&entry.product_code), crate::msi_context::probe, |code| {
                super::record_scope_from_entries(app, code, entries)
            })
            .ok()
            .flatten();
            let (scope, hive, flags, location) = registered_root(confirmed, hive, flags, entry.install_location.clone());
            let exe = exe_path(app, location.or_else(|| install_dir(app, hive, flags)), hive, flags);
            out.push(MsiInstall {
                product_code: entry.product_code.clone(),
                version: entry.version.clone(),
                exe,
                scope,
                confirmed: confirmed.is_some(),
            });
        }
        out.sort_by(|a, b| super::newest_first(a.version.as_ref(), b.version.as_ref()));
        out
    }

    /// Every Windows Installer entry for `app`, newest first, reusing `snapshot`'s pre-read
    /// uninstall rows when populated and falling back to a live registry scan otherwise.
    pub fn msi_installs_with_snapshot(app: &CraftApp, snapshot: &Snapshot) -> Vec<MsiInstall> {
        if let Some(entries) = snapshot.uninstall_entries.as_deref() { msi_installs_from_entries(app, entries) } else { msi_installs(app) }
    }

    /// Every Windows Installer entry for `app`, newest first.
    pub fn msi_installs(app: &CraftApp) -> Vec<MsiInstall> {
        let entries = read_uninstall_entries(Some(app));
        msi_installs_from_entries(app, &entries)
    }

    /// Every all-users copy of `app` and its folder. The folder comes from the machine's registry
    /// alone. A row in the account's own registry can only add a copy, which stops the app's shared
    /// install and never moves it. Unlike [`msi_installs`], no folder is guessed from the disk or from environment variables, which the
    /// person's own programs can set: the elevated installer helper installs into what this returns.
    pub(crate) fn all_users_copies(app: &CraftApp) -> Vec<crate::install::elevated::batch::Copy> {
        let entries = read_uninstall_entries(Some(app));
        let mut out = Vec::new();
        for entry in super::matching_uninstall_entries(app, &entries) {
            let confirmed = crate::msi_context::probe(&entry.product_code).ok();
            let (hive, flags) = root_hive_flags(entry.root);
            let (scope, hive, flags, location) = registered_root(confirmed, hive, flags, entry.install_location.clone());
            if scope != crate::install::MsiScope::PerMachine {
                continue;
            }
            let folder = location.or_else(|| install_dir(app, hive, flags)).or_else(|| app_paths_dir(app, hive, flags));
            // Rebuilt from its parts: the packages record it with a trailing backslash.
            let folder = folder.filter(|f| f.is_absolute()).map(|f| f.components().collect());
            out.push(crate::install::elevated::batch::Copy { product_code: entry.product_code.clone(), confirmed: confirmed.is_some(), folder });
        }
        out
    }

    /// The folder of the program `App Paths` names for `app` in one registry root.
    fn app_paths_dir(app: &CraftApp, hive: HKEY, flags: u32) -> Option<PathBuf> {
        app.stems().find_map(|stem| {
            let path = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{stem}.exe");
            let exe: String = RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ | flags).ok()?.get_value("").ok()?;
            PathBuf::from(exe.trim_matches('"')).parent().map(std::path::Path::to_path_buf)
        })
    }

    /// The folder the app's MSI remembers for its next upgrade, read from the registry root of the
    /// copy's own context (`registered_root`). A per-machine copy therefore reads HKLM, and a
    /// per-user copy (dual-scope packages) reads HKCU, so one scope never resolves to the other's folder.
    fn install_dir(app: &CraftApp, hive: HKEY, flags: u32) -> Option<PathBuf> {
        install_dir_keys(app).into_iter().find_map(|path| {
            let key = RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ | flags).ok()?;
            let dir = key.get_value::<String, _>("InstallDir").ok()?;
            (!dir.is_empty()).then(|| PathBuf::from(dir))
        })
    }

    /// The app's exe for one uninstall record, found only in the scope of the copy it names
    /// (`registered_root`): the recorded folder first, then `App Paths` in that scope's hive and
    /// registry view, then the usual folders for that scope (`ArtCraft` suite folder first, then the bare root, for older installs). A
    /// per-machine entry therefore never stands in for a per-user record, or the other way round.
    fn exe_path(app: &CraftApp, location: Option<PathBuf>, hive: HKEY, flags: u32) -> Option<PathBuf> {
        if let Some(found) = exe_candidates(app, location.as_deref(), &[]).into_iter().find(|p| p.exists()) {
            return Some(found);
        }
        for stem in app.stems() {
            let app_paths = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{stem}.exe");
            if let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(&app_paths, KEY_READ | flags)
                && let Ok(path) = key.get_value::<String, _>("")
            {
                let p = PathBuf::from(path.trim_matches('"'));
                if p.exists() {
                    return Some(p);
                }
            }
        }
        let roots: Vec<PathBuf> = if hive == HKEY_CURRENT_USER {
            // Per-user installs (dual-scope packages) live in the user's own Programs folder.
            std::env::var_os("LOCALAPPDATA").map(|local| PathBuf::from(local).join("Programs")).into_iter().collect()
        } else {
            let mut roots: Vec<PathBuf> = Vec::new();
            for var in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
                if let Some(pf) = std::env::var_os(var).map(PathBuf::from)
                    && !roots.contains(&pf)
                {
                    roots.push(pf);
                }
            }
            roots
        };
        exe_in_roots(app, roots)
    }

    /// Where the exe may be under the given install roots, best first: the launcher's own folder, then
    /// the `ArtCraft` suite folder of each root, then the bare roots (older installs). Not checked on
    /// disk.
    fn candidates_in_roots(app: &CraftApp, roots: &[PathBuf]) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = suite_folders(app, roots).iter().flat_map(|dir| exe_candidates(app, Some(dir), &[])).collect();
        let mut dirs: Vec<PathBuf> = roots.iter().map(|root| root.join("ArtCraft")).collect();
        dirs.extend(roots.iter().cloned());
        out.extend(exe_candidates(app, None, &dirs));
        out
    }

    /// The first exe under the given install roots.
    pub(super) fn exe_in_roots(app: &CraftApp, roots: Vec<PathBuf>) -> Option<PathBuf> {
        candidates_in_roots(app, &roots).into_iter().find(|p| p.exists())
    }

    /// Every exe under the given install roots, in the order `exe_in_roots` prefers them.
    pub(super) fn exe_all_in_roots(app: &CraftApp, roots: Vec<PathBuf>) -> Vec<PathBuf> {
        candidates_in_roots(app, &roots).into_iter().filter(|p| p.exists()).collect()
    }

    /// The app's exe directly in `folder`, under any name it has shipped as.
    pub(super) fn exe_in_folder(app: &CraftApp, folder: &std::path::Path) -> Option<PathBuf> {
        exe_candidates(app, Some(folder), &[]).into_iter().find(|p| p.exists())
    }

    /// Last resort for opening an app whose uninstall record names no folder and whose exe is not in
    /// the record's own scope. The package records its folder (`InstallDir`) in the hive of the account
    /// that installed it, which need not be the hive of its uninstall record: a per-user install can
    /// leave a per-machine record. So the folder any hive or view recorded is tried first (this finds
    /// a custom folder), then the usual folders of every scope. This only decides which exe "Open"
    /// runs and where "Show in folder" goes. An update never takes its folder from here
    /// (`location_is_in_record_scope`), and the record's scope is unchanged. Every candidate is
    /// collected and the one whose own version is the record's is chosen, so a leftover older copy in
    /// another scope is not opened under the newer record's version (`pick_candidate`).
    fn exe_in_any_scope(app: &CraftApp, version: Option<&version::Version>) -> Option<PathBuf> {
        let mut found: Vec<PathBuf> =
            UNINSTALL_ROOTS.into_iter().filter_map(|(_, hive, flags)| exe_in_folder(app, &install_dir(app, hive, flags)?)).collect();
        let mut roots: Vec<PathBuf> = std::env::var_os("LOCALAPPDATA").map(|local| PathBuf::from(local).join("Programs")).into_iter().collect();
        for var in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(pf) = std::env::var_os(var).map(PathBuf::from)
                && !roots.contains(&pf)
            {
                roots.push(pf);
            }
        }
        found.extend(exe_all_in_roots(app, roots));
        pick_candidate(found, version, executable_version)
    }

    /// The first candidate whose version is `wanted`; with no match (or no version to match, or exes
    /// without version info) the first candidate, in the order they were found.
    pub(super) fn pick_candidate(
        candidates: Vec<PathBuf>,
        wanted: Option<&version::Version>,
        version_of: impl Fn(&std::path::Path) -> Option<version::Version>,
    ) -> Option<PathBuf> {
        let matching = wanted.and_then(|want| candidates.iter().find(|c| version_of(c).as_ref() == Some(want)));
        matching.or_else(|| candidates.first()).cloned()
    }

    pub fn detect(app: &CraftApp) -> Option<Installed> {
        detect_from_installs(app, msi_installs(app))
    }

    pub(crate) fn detect_with_snapshot(app: &CraftApp, snapshot: &Snapshot) -> Option<Installed> {
        detect_from_installs(app, msi_installs_with_snapshot(app, snapshot))
    }

    fn detect_from_installs(app: &CraftApp, installs: Vec<MsiInstall>) -> Option<Installed> {
        let m = installs.into_iter().next()?;
        let location = m.exe.or_else(|| exe_in_any_scope(app, m.version.as_ref())).map_or_else(|| app.name.to_string(), |p| location_text(&p));
        Some(Installed {
            version: m.version,
            source: InstallSource::Msi,
            location,
            package: Some(m.product_code),
            externally_managed: false,
            origin: None,
            installation: None,
        })
    }
}

#[cfg(target_os = "linux")]
pub mod linux {
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::{CraftApp, InstallSource, Installed, Snapshot, appimage_version, parse_cli_version, version};
    use crate::packages::{self, Package};
    use crate::process::capture;

    /// Every package name any Craft App in `apps` may be installed under across Linux package
    /// managers (dpkg, rpm, pacman, Flatpak), precomputed once per snapshot.
    pub(crate) fn our_package_names(apps: &[CraftApp]) -> HashSet<String> {
        const MANAGERS: [InstallSource; 4] = [InstallSource::Deb, InstallSource::Rpm, InstallSource::Pacman, InstallSource::Flatpak];
        let mut names = HashSet::new();
        for app in apps {
            for manager in MANAGERS {
                names.extend(packages::candidate_names(app, manager));
            }
        }
        names
    }

    /// Every Flatpak bundle id any Craft App in `apps` may be installed under, precomputed once
    /// per snapshot.
    pub(crate) fn our_flatpak_ids(apps: &[CraftApp]) -> HashSet<String> {
        apps.iter().flat_map(CraftApp::bundle_ids).collect()
    }

    /// Installed Craft App packages from every package manager on this system (dpkg, rpm,
    /// pacman, Flatpak). Read once per detection pass.
    pub fn packages() -> Vec<Package> {
        let catalog = artcraft_launcher_core::hosted_catalog::apps();
        let known_packages = our_package_names(catalog);
        let known_flatpaks = our_flatpak_ids(catalog);
        let t = Duration::from_secs(10);
        let mut out = Vec::new();
        let mut add = |manager, user, list: Vec<(String, String)>| {
            out.extend(list.into_iter().filter(|(n, _)| known_packages.contains(n.as_str())).map(|(name, version)| Package {
                manager,
                name,
                version,
                user,
                origin: None,
                installation: None,
            }));
        };
        if let Some(list) = capture("dpkg-query", &["-W", "-f", "${Package}|${db:Status-Status}|${Version}\n"], t) {
            add(InstallSource::Deb, false, packages::parse_dpkg(&list));
        }
        if let Some(list) = capture("rpm", &["-qa", "--qf", "%{NAME}|%{VERSION}\n"], t) {
            add(InstallSource::Rpm, false, packages::parse_rpm(&list));
        }
        // Only run `pacman` where its database exists: elsewhere `pacman` on PATH may be an unrelated program
        // (the Pac-Man game in /usr/games on Debian-family systems).
        if has_pacman_db()
            && let Some(list) = capture("pacman", &["-Q"], t)
        {
            add(InstallSource::Pacman, false, packages::parse_pacman(&list));
        }
        let arch = format!("--arch={}", std::env::consts::ARCH);
        // User installs are marked so `packages::find` reads the user copy the launcher updates, not a
        // stale system one (#881). The unscoped list after it still covers every system installation,
        // named ones included (`--system` is only the default one).
        let mut user_ids = Vec::new();
        for scope in [&["--user"][..], &[]] {
            let list_args = [&["list", "--app"][..], scope, &[&arch, "--columns=application,version,origin,installation"]].concat();
            if let Some(list) = crate::process::capture_flatpak(&list_args, t) {
                let mut flatpaks = packages::parse_flatpak_list_with_origin(&list);
                // The unscoped list repeats the user installs: the user pass already has them.
                flatpaks.retain(|(id, _, _, _)| !user_ids.contains(id));
                if !scope.is_empty() {
                    user_ids.extend(flatpaks.iter().map(|(id, _, _, _)| id.clone()));
                }
                // Bundles built from a release tarball often list no version: ask Flatpak directly.
                for (id, version, _, installation) in flatpaks.iter_mut().filter(|(id, v, _, _)| v.is_empty() && known_flatpaks.contains(id.as_str()))
                {
                    let scope_arg = packages::flatpak_scope(if scope.is_empty() { installation.as_deref() } else { Some("user") });
                    let info_args = ["info", &scope_arg, &arch, id];
                    if let Some(v) = crate::process::capture_flatpak(&info_args, t).as_deref().and_then(packages::parse_flatpak_info) {
                        *version = v;
                    }
                }
                let is_user = !scope.is_empty();
                out.extend(flatpaks.into_iter().filter(|(n, _, _, _)| known_packages.contains(n.as_str())).map(
                    |(name, version, origin, installation)| {
                        let user_install = is_user || installation.as_deref() == Some("user");
                        let resolved_installation = installation.or_else(|| if user_install { Some("user".into()) } else { Some("system".into()) });
                        Package { manager: InstallSource::Flatpak, name, version, user: user_install, origin, installation: resolved_installation }
                    },
                ));
            }
        }
        out
    }

    /// Reads `flatpak remotes` once per distinct installation scope needed by any non-FlatPark
    /// Flatpak entry in `packages`.
    pub(crate) fn flatpak_remotes_for(packages: &[Package]) -> HashMap<String, Option<String>> {
        flatpak_remotes_with(packages, |scope| {
            crate::process::capture_flatpak(&["remotes", scope, "--show-disabled", "--columns=name,url"], Duration::from_secs(10))
        })
    }

    pub(crate) fn flatpak_remotes_with(packages: &[Package], mut fetch: impl FnMut(&str) -> Option<String>) -> HashMap<String, Option<String>> {
        let mut remotes = HashMap::new();
        for p in packages {
            if p.manager != InstallSource::Flatpak {
                continue;
            }
            if !p.origin.as_deref().is_some_and(|origin| !packages::is_flatpark_origin(origin)) {
                continue;
            }
            let scope = packages::flatpak_scope(p.installation.as_deref());
            remotes.entry(scope).or_insert_with_key(|scope| fetch(scope));
        }
        remotes
    }

    /// The local package database of Arch's pacman.
    pub(crate) const PACMAN_DB: &str = "/var/lib/pacman/local";

    /// True when `db` is a directory, i.e. this system really uses pacman.
    pub(crate) fn pacman_db_present(db: &Path) -> bool {
        db.is_dir()
    }

    /// True when the system's default pacman database directory exists.
    pub(crate) fn has_pacman_db() -> bool {
        pacman_db_present(Path::new(PACMAN_DB))
    }

    /// Where a package put the app's binary: on `PATH`, else `/usr/bin/<id>`.
    fn binary_on_path(id: &str) -> String {
        crate::process::which(id).unwrap_or_else(|| PathBuf::from("/usr/bin").join(id)).display().to_string()
    }

    /// `~/Applications`, where the launcher puts AppImages (the AppImageLauncher convention).
    pub fn appimage_dir() -> Option<PathBuf> {
        dirs::home_dir().map(|h| h.join("Applications"))
    }

    /// Every folder searched for AppImages, the launcher's own first: `~/Applications`,
    /// `~/AppImages` (Gear Lever's default) and `~/.local/bin`.
    pub fn appimage_dirs() -> Vec<PathBuf> {
        let Some(home) = dirs::home_dir() else { return Vec::new() };
        vec![home.join("Applications"), home.join("AppImages"), home.join(".local").join("bin")]
    }

    /// Whether `path` is directly in one of the usual AppImage folders, also when it is named through a link to one.
    pub(crate) fn in_appimage_dirs(path: &Path) -> bool {
        path.parent().is_some_and(|dir| in_dirs(dir, &appimage_dirs()))
    }

    /// Whether `dir` is one of `dirs`, by its path or by the folder it leads to.
    pub(crate) fn in_dirs(dir: &Path, dirs: &[PathBuf]) -> bool {
        let real = std::fs::canonicalize(dir).ok();
        dirs.iter().any(|one| one == dir || real.is_some() && std::fs::canonicalize(one).ok() == real)
    }

    /// Lists every `.appimage` file across `dirs`, preserving folder order and sorting by path
    /// within each folder. Read once per [`Snapshot::take`] and reused by every app's detection.
    pub(crate) fn scan_appimage_dirs(dirs: &[PathBuf]) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(dir) else { continue };
            let mut found: Vec<(PathBuf, String)> = entries
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    let suffix_start = name.len().checked_sub(".appimage".len())?;
                    if !name.get(suffix_start..)?.eq_ignore_ascii_case(".appimage") {
                        return None;
                    }
                    let path = e.path();
                    path.is_file().then_some((path, name))
                })
                .collect();
            found.sort_by(|a, b| a.0.cmp(&b.0));
            out.extend(found);
        }
        out
    }

    /// AppImages of `app` among pre-scanned `files` (already in folder order, sorted by path
    /// within each folder), newest first (unknown versions last; earlier folders win ties).
    pub(crate) fn appimages_from_files(app: &CraftApp, files: &[(PathBuf, String)]) -> Vec<(PathBuf, Option<version::Version>)> {
        let stems: Vec<&str> = app.stems().collect();
        let mut out: Vec<(PathBuf, Option<version::Version>)> = files
            .iter()
            .filter_map(|(path, name)| {
                let version = appimage_version(name, &stems)?;
                Some((path.clone(), version.as_deref().and_then(version::parse)))
            })
            .collect();
        // Stable sort: equal versions keep the folder order above.
        out.sort_by(|a, b| match (&b.1, &a.1) {
            (Some(x), Some(y)) => version::compare(x, y),
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (None, None) => std::cmp::Ordering::Equal,
        });
        out
    }

    /// AppImages of `app` in `dirs`, newest first (unknown versions last; earlier folders win
    /// ties).
    pub fn appimages_in(app: &CraftApp, dirs: &[PathBuf]) -> Vec<(PathBuf, Option<version::Version>)> {
        appimages_from_files(app, &scan_appimage_dirs(dirs))
    }

    /// AppImages of `app` in the folders chosen for installs (first, as the launcher installs
    /// there) and in the usual ones, newest first. `scanned` is the usual folders' listing where
    /// it has been read already.
    pub fn appimages(app: &CraftApp, custom_dirs: &[PathBuf], scanned: Option<&[(PathBuf, String)]>) -> Vec<(PathBuf, Option<version::Version>)> {
        let mut files = scan_appimage_dirs(custom_dirs);
        match scanned {
            Some(usual) => files.extend_from_slice(usual),
            None => files.extend(scan_appimage_dirs(&appimage_dirs())),
        }
        appimages_from_files(app, &files)
    }

    fn flatpak_externally_managed(p: &Package, snapshot: &Snapshot) -> bool {
        p.origin.as_deref().is_none_or(|origin| {
            if packages::is_flatpark_origin(origin) {
                return true;
            }
            let scope = packages::flatpak_scope(p.installation.as_deref());
            match snapshot.flatpak_remotes.get(&scope) {
                Some(cached) => cached.as_deref().is_none_or(|remotes| packages::remote_manages_flatpak(origin, remotes)),
                None => crate::process::capture_flatpak(&["remotes", &scope, "--show-disabled", "--columns=name,url"], Duration::from_secs(10))
                    .is_none_or(|remotes| packages::remote_manages_flatpak(origin, &remotes)),
            }
        })
    }

    /// How the app is installed, in this order: an AppImage the launcher put down, a package
    /// (deb, rpm, pacman or Flatpak), a package the launcher knows no name for but which owns the
    /// app's binary ([`owned_install`]), else a binary found on disk.
    pub fn detect(app: &CraftApp, snapshot: &Snapshot) -> Option<Installed> {
        let found = appimages(app, &snapshot.chosen_dirs(app), snapshot.appimage_files.as_deref());
        if let Some((path, version)) = found.into_iter().find(|(path, _)| path.is_file()) {
            return Some(appimage_install(app, path, version, |bin, app| {
                // A chosen folder can hold files the launcher didn't record: only a usual folder's copy is run.
                if !in_appimage_dirs(bin) {
                    return None;
                }
                let (program, args) = appimage_probe_command(bin, crate::process::in_sandbox())?;
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let out = crate::process::capture(&program, &args, Duration::from_secs(5))?;
                parse_cli_version(out.trim(), app)
            }));
        }
        let order = [InstallSource::Deb, InstallSource::Rpm, InstallSource::Pacman, InstallSource::Flatpak];
        if let Some(p) = packages::find(app, &snapshot.packages, &order) {
            // A Flatpak runs under the id it was found under, which may be an older one.
            let location = if p.manager == InstallSource::Flatpak { p.name.clone() } else { binary_on_path(app.id) };
            let externally_managed = p.manager == InstallSource::Flatpak && flatpak_externally_managed(p, snapshot);
            return Some(Installed {
                version: packages::version_of(p),
                source: p.manager,
                location,
                package: Some(p.name.clone()),
                externally_managed,
                origin: p.origin.clone(),
                installation: p.installation.clone(),
            });
        }
        let bin = find_binary(app.id)?;
        // Before any binary is run to learn a version, the package database is asked whether a
        // package owns it (see [`owned_install`]).
        if let Some(installed) = owned_install(&bin) {
            return Some(installed);
        }
        Some(detect_system_install(app, bin))
    }

    /// Bare AppImage names (for example Gear Lever's rename) carry no version (#471).
    /// Probe only the selected unknown-version app; release filenames need no execution. No
    /// package database owns an AppImage, so unlike [`owned_install`] (#1298) there is nothing
    /// to ask instead: this is the same last resort as [`detect_system_install`].
    pub(crate) fn appimage_install(
        app: &CraftApp,
        path: PathBuf,
        version: Option<version::Version>,
        probe: impl FnOnce(&Path, &CraftApp) -> Option<version::Version>,
    ) -> Installed {
        let version = version.or_else(|| probe(&path, app));
        Installed {
            version,
            source: InstallSource::AppImage,
            location: path.display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        }
    }

    /// A host AppImage must be queried on the host when the launcher runs inside Flatpak,
    /// just as launching it is. Paths remain individual arguments, never shell commands.
    pub(crate) fn appimage_probe_command(bin: &Path, sandbox: bool) -> Option<(String, Vec<String>)> {
        let path = bin.to_str()?.to_string();
        Some(if sandbox { ("flatpak-spawn".into(), vec!["--host".into(), path, "--version".into()]) } else { (path, vec!["--version".into()]) })
    }

    /// A package the launcher knows no name for may still own the app's binary: a release may
    /// name its deb `art-craft` while the app's own names are `artcraft` and its bundle id. When
    /// that happens the binary is never run to learn a version — `--version` starts apps that
    /// don't support the flag (#1298) — so the package database is asked which package owns the
    /// file, and the install is reported under that manager with the package's own version.
    fn owned_install(bin: &Path) -> Option<Installed> {
        let owned = [owned_by_dpkg(bin), owned_by_rpm(bin), has_pacman_db().then(|| owned_by_pacman(bin)).flatten()].into_iter().flatten().next()?;
        Some(Installed {
            version: packages::version_of(&owned),
            source: owned.manager,
            location: bin.display().to_string(),
            package: Some(owned.name),
            externally_managed: false,
            origin: None,
            installation: None,
        })
    }

    /// The dpkg package owning `bin`: `dpkg-query -S` names it, and one `-W` reads its version.
    fn owned_by_dpkg(bin: &Path) -> Option<Package> {
        let bin = bin.to_str()?;
        let t = Duration::from_secs(5);
        let name = packages::parse_dpkg_search(&capture("dpkg-query", &["-S", bin], t)?, bin)?;
        let version = capture("dpkg-query", &["-W", "-f", "${Version}\n", &name], t).filter(|v| !v.trim().is_empty())?;
        Some(Package { manager: InstallSource::Deb, name, version, user: false, origin: None, installation: None })
    }

    /// The rpm package owning `bin`: `rpm -qf` names it and its version in one query.
    fn owned_by_rpm(bin: &Path) -> Option<Package> {
        let bin = bin.to_str()?;
        let (name, version) = packages::parse_rpm_owner(&capture("rpm", &["-qf", bin, "--qf", "%{NAME}|%{VERSION}\n"], Duration::from_secs(5))?)?;
        Some(Package { manager: InstallSource::Rpm, name, version, user: false, origin: None, installation: None })
    }

    /// The pacman package owning `bin`: `pacman -Qo` names it and its version in one line.
    fn owned_by_pacman(bin: &Path) -> Option<Package> {
        let bin = bin.to_str()?;
        let (name, version) = packages::parse_pacman_owner(&crate::process::capture_c_locale("pacman", &["-Qo", bin], Duration::from_secs(5))?)?;
        Some(Package { manager: InstallSource::Pacman, name, version, user: false, origin: None, installation: None })
    }

    /// When the package managers don't report the app (a query timed out or was locked, an
    /// unlisted package name, or a sandbox that can't see them) but its binary is there. It is
    /// reported as a system binary: the launcher can open it but leaves updating and removing it
    /// to whatever installed it, since it can't tell which package manager that was.
    fn detect_system_install(app: &CraftApp, bin: PathBuf) -> Installed {
        Installed {
            version: binary_version(&bin, app),
            source: InstallSource::Binary,
            location: bin.display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        }
    }

    /// The app's binary on `PATH`, else in `/usr/bin`, `/usr/local/bin` or `~/.local/bin`.
    fn find_binary(id: &str) -> Option<PathBuf> {
        let on_path = crate::process::which(id);
        let usual = ["/usr/bin", "/usr/local/bin"].into_iter().map(PathBuf::from).chain(dirs::home_dir().map(|h| h.join(".local/bin")));
        on_path.or_else(|| usual.map(|d| d.join(id)).find(|p| p.is_file()))
    }

    /// The version `bin --version` prints, or `None` when it can't be started, doesn't finish
    /// within 5 seconds (it is then killed), exits with an error, or prints no version.
    pub(crate) fn binary_version(bin: &Path, app: &CraftApp) -> Option<version::Version> {
        let out = crate::process::capture(bin.to_str()?, &["--version"], Duration::from_secs(5))?;
        parse_cli_version(out.trim(), app)
    }
}

#[cfg(target_os = "freebsd")]
pub mod freebsd {
    use std::path::Path;
    use std::time::Duration;

    use super::{CraftApp, InstallSource, Installed, parse_cli_version, version};

    /// The registered release origin identifies a package even when repair must restore its executable.
    pub(crate) fn release_package(app: &CraftApp) -> Option<Installed> {
        let meta = crate::process::capture(crate::install::freebsd::PKG, &["query", "%o %v", app.id], Duration::from_secs(5))?;
        let (origin, release) = meta.trim().split_once(' ')?;
        if origin != format!("local/{}", app.id) {
            return None;
        }
        Some(Installed {
            version: version::parse(release),
            source: InstallSource::FreeBsdPkg,
            location: Path::new("/usr/local/bin").join(app.id).display().to_string(),
            package: Some(app.id.to_string()),
            externally_managed: false,
            origin: Some(origin.to_string()),
            installation: None,
        })
    }

    pub fn detect(app: &CraftApp) -> Option<Installed> {
        let bin = Path::new("/usr/local/bin").join(app.id);
        if !bin.exists() {
            return None;
        }
        Some(Installed {
            version: binary_version(&bin, app),
            source: InstallSource::Binary,
            location: bin.display().to_string(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        })
    }

    /// `<app> --version` prints `<app> 0.5.0 (sha, date)`.
    fn binary_version(bin: &Path, app: &CraftApp) -> Option<version::Version> {
        let out = crate::process::capture(bin.to_str()?, &["--version"], Duration::from_secs(5))?;
        parse_cli_version(out.trim(), app)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;

    #[test]
    fn a_link_to_a_folder_is_that_folder() {
        let root = tempfile::tempdir().unwrap();
        let (usual, other, link) = (root.path().join("AppImages"), root.path().join("Other"), root.path().join("link"));
        std::fs::create_dir(&usual).unwrap();
        std::fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&usual, &link).unwrap();
        let dirs = [root.path().join("missing"), usual.clone()];
        assert!(linux::in_dirs(&usual, &dirs) && linux::in_dirs(&link, &dirs));
        assert!(!linux::in_dirs(&other, &dirs) && !linux::in_dirs(&root.path().join("gone"), &dirs));
    }

    #[test]
    fn renamed_appimage_reports_its_cli_version_and_offers_the_update() {
        use artcraft_launcher_core::status::{AppStatus, Latest, status};
        let app = CraftApp::by_id("photocraft").unwrap();
        let installed = linux::appimage_install(app, PathBuf::from("/tmp/My Apps/photocraft.appimage"), None, |_, app| {
            parse_cli_version("photocraft 0.7.0 (792616159, 2026-10-11)", app)
        });
        let latest = version::parse("0.9.0").unwrap();
        assert_eq!(installed.version.as_ref().unwrap().to_string(), "0.7.0");
        assert_eq!(status(Some(&installed), Latest::Found { version: Some(&latest), has_asset: true }), AppStatus::UpdateAvailable);
    }

    #[test]
    fn known_appimage_versions_skip_the_probe_and_failed_probes_stay_unknown() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let known = linux::appimage_install(app, PathBuf::from("photocraft-0.7.0-linux-x86_64.AppImage"), version::parse("0.7.0"), |_, _| {
            panic!("release filename already gives the version")
        });
        assert_eq!(known.version.unwrap().to_string(), "0.7.0");
        let unknown = linux::appimage_install(app, PathBuf::from("photocraft.appimage"), None, |_, _| None);
        assert!(unknown.version.is_none());
        assert_eq!(unknown.source, InstallSource::AppImage);
    }

    #[test]
    fn appimage_version_probe_uses_host_arguments_in_flatpak() {
        let path = Path::new("/home/user/My Apps/photo;craft.appimage");
        assert_eq!(linux::appimage_probe_command(path, false), Some((path.display().to_string(), vec!["--version".into()])));
        assert_eq!(
            linux::appimage_probe_command(path, true),
            Some(("flatpak-spawn".into(), vec!["--host".into(), path.display().to_string(), "--version".into()]))
        );
    }

    #[test]
    fn precomputed_linux_package_lookup_matches_candidate_names_identically() {
        let apps = artcraft_launcher_core::hosted_catalog::apps();
        let managers = [InstallSource::Deb, InstallSource::Rpm, InstallSource::Pacman, InstallSource::Flatpak];
        let ours = |name: &str| apps.iter().any(|a| managers.iter().any(|m| crate::packages::candidate_names(a, *m).iter().any(|n| n == name)));
        let known = linux::our_package_names(apps);
        let flatpaks = linux::our_flatpak_ids(apps);

        for app in apps {
            for manager in managers {
                for candidate in crate::packages::candidate_names(app, manager) {
                    assert!(known.contains(&candidate), "missing {candidate} for {} ({manager:?})", app.id);
                    assert_eq!(known.contains(&candidate), ours(&candidate));
                }
            }
            for id in app.bundle_ids() {
                assert!(flatpaks.contains(&id), "missing flatpak bundle id {id} for {}", app.id);
            }
        }
        assert!(known.contains("photocraft"));
        assert!(known.contains("photocraft-bin"));
        assert!(known.contains("photocraft-git"));
        assert!(known.contains("ai.storyteller.photocraft"));
        assert!(known.contains("io.tangencylabs.solidcraft"));
        assert!(known.contains("ai.storyteller.solidcraft"));
        assert!(known.contains("ai.storyteller.solvecraft"));
        for unrelated in ["unrelated-package", "photocraft-dev", "PhotoCraft", "ai.storyteller.unknown", ""] {
            assert_eq!(known.contains(unrelated), ours(unrelated), "mismatch for {unrelated:?}");
            assert!(!known.contains(unrelated));
        }
        assert!(!flatpaks.contains("photocraft"));
        assert!(flatpaks.contains("ai.storyteller.solvecraft"));
    }

    #[test]
    fn flatpak_remotes_cache_fetches_once_per_scope_and_skips_unneeded_entries() {
        use crate::packages::Package;
        let flatpak = |name: &str, origin: Option<&str>, installation: Option<&str>| Package {
            manager: InstallSource::Flatpak,
            name: name.into(),
            version: "0.7.0".into(),
            user: installation == Some("user"),
            origin: origin.map(Into::into),
            installation: installation.map(Into::into),
        };
        let packages = vec![
            Package {
                manager: InstallSource::Deb,
                name: "photocraft".into(),
                version: "0.7.0".into(),
                user: false,
                origin: Some("debian".into()),
                installation: None,
            },
            flatpak("ai.storyteller.photocraft", Some("photocraft-origin"), Some("user")),
            flatpak("ai.storyteller.deckcraft", Some("deckcraft-origin"), Some("user")),
            flatpak("ai.storyteller.vectorcraft", Some("artcraft-oci"), Some("user")),
            flatpak("ai.storyteller.cadcraft", Some("flathub"), Some("system")),
            flatpak("ai.storyteller.wordcraft", Some("flatpark"), Some("extra")),
            flatpak("ai.storyteller.gridcraft", None, Some("other")),
            flatpak("ai.storyteller.filmcraft", Some("custom-origin"), Some("failing")),
            flatpak("ai.storyteller.soundcraft", Some("custom-origin"), Some("failing")),
        ];
        let mut calls: Vec<String> = Vec::new();
        let cached = linux::flatpak_remotes_with(&packages, |scope| {
            calls.push(scope.to_string());
            match scope {
                "--user" => Some("photocraft-origin\t\ndeckcraft-origin\t\nartcraft-oci\toci+https://getartcraft.com\n".into()),
                "--system" => Some("flathub\thttps://dl.flathub.org/repo/\n".into()),
                _ => None,
            }
        });
        assert_eq!(calls, ["--user", "--system", "--installation=failing"]);

        // `linux::detect` reads the cached remotes without invoking `flatpak`.
        let snapshot = Snapshot { packages, appimage_files: Some(Vec::new()), flatpak_remotes: cached, ..Snapshot::default() };
        let bundle_deck = linux::detect(CraftApp::by_id("deckcraft").unwrap(), &snapshot).unwrap();
        assert_eq!(bundle_deck.source, InstallSource::Flatpak);
        assert!(!bundle_deck.externally_managed, "bundle origin with empty URL is launcher-managed");
        let photo = linux::detect(CraftApp::by_id("vectorcraft").unwrap(), &snapshot).unwrap();
        assert_eq!(photo.source, InstallSource::Flatpak);
        assert!(photo.externally_managed, "non-bundle artcraft-oci remote manages updates");
        let flathub_cad = linux::detect(CraftApp::by_id("cadcraft").unwrap(), &snapshot).unwrap();
        assert!(flathub_cad.externally_managed, "flathub manages updates");
        let failed_scope = linux::detect(CraftApp::by_id("filmcraft").unwrap(), &snapshot).unwrap();
        assert!(failed_scope.externally_managed, "cached failed remote lookup stays conservatively external");
    }

    #[test]
    fn snapshot_appimage_scan_reuses_cached_directory_listing() {
        let root = tempfile::tempdir().unwrap();
        let (apps, gear) = (root.path().join("Applications"), root.path().join("AppImages"));
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(&gear).unwrap();
        let photo_path = apps.join("photocraft-0.8.0-linux-x86_64.AppImage");
        let word_path = gear.join("wordcraft-0.4.0-linux-x86_64.AppImage");
        std::fs::write(&photo_path, b"").unwrap();
        std::fs::write(&word_path, b"").unwrap();
        std::fs::write(apps.join("not-an-appimage.txt"), b"").unwrap();
        std::fs::write(apps.join("ééé.txt"), b"").unwrap();

        let scanned = linux::scan_appimage_dirs(&[apps.clone(), gear.clone()]);
        assert_eq!(scanned.len(), 2);
        let snapshot = Snapshot { appimage_files: Some(scanned), ..Snapshot::default() };
        // A newer file is invisible until the next scan. Revalidate the saved paths
        // so a vanished AppImage cannot mask a package-managed installation.
        std::fs::write(apps.join("photocraft-0.9.0-linux-x86_64.AppImage"), b"").unwrap();
        let found = linux::detect(CraftApp::by_id("photocraft").unwrap(), &snapshot).unwrap();
        assert_eq!(found.source, InstallSource::AppImage);
        assert_eq!(found.location, photo_path.display().to_string());
        assert_eq!(found.version.unwrap().to_string(), "0.8.0");
        std::fs::remove_file(&photo_path).unwrap();
        let mut snapshot = snapshot;
        snapshot.packages.push(crate::packages::Package {
            manager: InstallSource::Deb,
            name: "photocraft".into(),
            version: "0.7.0".into(),
            user: false,
            origin: Some("debian".into()),
            installation: None,
        });
        let app = CraftApp::by_id("photocraft").unwrap();
        assert_eq!(linux::appimages_from_files(app, snapshot.appimage_files.as_ref().unwrap())[0].0, photo_path);
        assert_eq!(linux::detect(app, &snapshot).unwrap().source, InstallSource::Deb);
    }

    #[test]
    fn pacman_is_only_queried_where_its_database_exists() {
        let root = tempfile::tempdir().unwrap();
        assert!(!linux::pacman_db_present(&root.path().join("local")));
        std::fs::create_dir(root.path().join("local")).unwrap();
        assert!(linux::pacman_db_present(&root.path().join("local")));
    }

    /// `linux::binary_version` on a script the test just wrote. Another test thread that forks
    /// while the script is still open for writing holds that descriptor until it execs, and running
    /// the script in that window fails with ETXTBSY ("Text file busy"), so a miss is retried.
    fn binary_version_of_new_script(bin: &Path, app: &CraftApp) -> Option<version::Version> {
        for _ in 0..20 {
            if let Some(v) = linux::binary_version(bin, app) {
                return Some(v);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        None
    }

    #[test]
    fn reads_binary_version_from_cli() {
        let photo = CraftApp::by_id("photocraft").unwrap();
        let temp_dir = tempfile::tempdir().unwrap();
        let bin = temp_dir.path().join("photocraft");
        std::fs::write(&bin, "#!/bin/sh\necho 'photocraft 0.6.0 (0c72d9542, 2026-10-10)'\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ver = binary_version_of_new_script(&bin, photo);
        assert_eq!(ver.unwrap().to_string(), "0.6.0");
    }

    #[test]
    fn reads_binary_version_when_the_cli_uses_the_display_name_or_a_former_id() {
        let temp_dir = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        let write = |name: &str, script: &str| {
            let bin = temp_dir.path().join(name);
            std::fs::write(&bin, script).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            bin
        };
        let sound = write("soundcraft", "#!/bin/sh\necho 'SoundCraft 0.5.0'\n");
        assert_eq!(binary_version_of_new_script(&sound, CraftApp::by_id("soundcraft").unwrap()).unwrap().to_string(), "0.5.0");
        let pdf = write("pdfcraft", "#!/bin/sh\necho 'printcraft 0.2.1'\n");
        assert_eq!(binary_version_of_new_script(&pdf, CraftApp::by_id("pdfcraft").unwrap()).unwrap().to_string(), "0.2.1");
    }
}

#[cfg(test)]
mod tests {
    use artcraft_launcher_core::SUITE;

    use super::*;

    /// A release candidate the launcher installed through Windows Installer, which registered it
    /// as `0.24.0`, reads as the candidate again; any other copy keeps what Windows reports.
    #[test]
    fn an_installer_copy_of_a_pre_release_reads_as_the_release_the_launcher_installed() {
        const CODE: &str = "{6B1C1C1E-0E0B-4B6B-9C59-2C1D2E3F4A5B}";
        let msi = |v: &str, code: &str| Installed {
            version: version::parse(v),
            source: InstallSource::Msi,
            location: String::new(),
            package: Some(code.into()),
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let recorded = crate::manifest::InstalledRelease { tag: "v0.24.0-rc.1".into(), version: "0.24.0-rc.1".into(), package: CODE.into() };
        let read = |found: Installed| with_recorded_release(found, Some(&recorded)).version.map(|v| v.to_string());
        assert_eq!(read(msi("0.24.0", CODE)).as_deref(), Some("0.24.0-rc.1"));
        assert_eq!(read(msi("0.24.0", &CODE.to_lowercase())).as_deref(), Some("0.24.0-rc.1"), "Windows doesn't keep a product code's case");
        // Another registration (the final 0.24.0 installed some other way), other numbers, or no record.
        assert_eq!(read(msi("0.24.0", "{00000000-0000-0000-0000-000000000000}")).as_deref(), Some("0.24.0"));
        assert_eq!(read(msi("0.24.1", CODE)).as_deref(), Some("0.24.1"));
        assert_eq!(with_recorded_release(msi("0.24.0", CODE), None).version.map(|v| v.to_string()).as_deref(), Some("0.24.0"));
        // Only a Windows Installer copy loses the label.
        let mac = Installed { source: InstallSource::MacApp, ..msi("0.24.0", CODE) };
        assert_eq!(read(mac).as_deref(), Some("0.24.0"));
    }

    /// The fallback decision reads a recorded release only where detection reads it: the same
    /// registration and the same numbers. A record whose numbers don't match the copy describes
    /// another release, so nothing may be concluded from it.
    #[test]
    fn a_recorded_release_describes_only_the_copy_it_matches() {
        const CODE: &str = "{6B1C1C1E-0E0B-4B6B-9C59-2C1D2E3F4A5B}";
        let msi = |v: &str| Installed {
            version: version::parse(v),
            source: InstallSource::Msi,
            location: String::new(),
            package: Some(CODE.into()),
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let recorded = crate::manifest::InstalledRelease { tag: "v0.24.0-rc.1".into(), version: "0.24.0-rc.1".into(), package: CODE.into() };
        assert!(record_describes(Some(&msi("0.24.0")), Some(&recorded)));
        // The numbers don't match: the copy is not the release the record names.
        assert!(!record_describes(Some(&msi("0.23.1")), Some(&recorded)));
        assert!(!record_describes(Some(&msi("0.24.1")), Some(&recorded)));
        // Another registration with those numbers is a different copy.
        let elsewhere = Installed { package: Some("{00000000-0000-0000-0000-000000000000}".into()), ..msi("0.24.0") };
        assert!(!record_describes(Some(&elsewhere), Some(&recorded)));
        // A copy Windows already reports as the pre-release is left as it is.
        assert!(!record_describes(Some(&msi("0.24.0-rc.1")), Some(&recorded)));
        assert!(!record_describes(Some(&Installed { source: InstallSource::MacApp, ..msi("0.24.0") }), Some(&recorded)));
        assert!(!record_describes(None, Some(&recorded)));
        assert!(!record_describes(Some(&msi("0.24.0")), None));
    }

    #[test]
    fn msi_entries_sort_newest_first_and_unversioned_last() {
        use std::cmp::Ordering::{Equal, Greater, Less};
        let (old, new) = (version::parse("0.4.0"), version::parse("0.5.0"));
        // Each arm by hand: the sort below never asks about None against Some in that order.
        assert_eq!(newest_first(new.as_ref(), old.as_ref()), Less);
        assert_eq!(newest_first(old.as_ref(), new.as_ref()), Greater);
        assert_eq!(newest_first(new.as_ref(), None), Less);
        assert_eq!(newest_first(None, new.as_ref()), Greater);
        assert_eq!(newest_first(None, None), Equal);
        let mut versions = vec![None, old.clone(), new.clone(), None];
        versions.sort_by(|a, b| newest_first(a.as_ref(), b.as_ref()));
        assert_eq!(versions, vec![new, old, None, None]);
    }

    /// A file without VERSIONINFO, or one that isn't there, has no version.
    #[cfg(windows)]
    #[test]
    fn a_file_without_version_info_has_no_version() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("photocraft.exe");
        std::fs::write(&text, "not a program").unwrap();
        assert_eq!(windows::executable_version(&text), None);
        assert_eq!(windows::executable_version(&dir.path().join("missing.exe")), None);
    }

    /// Without a listed language, the version is still looked for in the string tables .NET's
    /// `FileVersionInfo` falls back to (040904B0, 040904E4, 04090000), after any listed one.
    #[cfg(windows)]
    #[test]
    fn the_version_is_looked_for_in_the_usual_string_tables_too() {
        use winsafe::{LANGID, co};
        let key = |(lang, cp): (LANGID, co::CP)| format!("{:04x}{:04x}", u16::from(lang), u16::from(cp));
        let keys = |listed: &[(LANGID, co::CP)]| windows::string_tables(listed).into_iter().map(key).collect::<Vec<_>>();
        assert_eq!(keys(&[]), ["040904b0", "040904e4", "04090000"]);
        let german = (LANGID::new(co::LANG::GERMAN, co::SUBLANG::GERMAN), co::CP::UTF16);
        assert_eq!(keys(&[german]), ["040704b0", "040904b0", "040904e4", "04090000"]);
    }

    /// A program whose VERSIONINFO has a ProductVersion in the U.S. English UTF-16 table but no
    /// `\VarFileInfo\Translation` entry still has a version.
    #[cfg(windows)]
    #[test]
    fn a_version_without_a_translation_entry_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("photocraft.exe");
        std::fs::write(&exe, resource_only_program("1.2.3")).unwrap();
        assert_eq!(windows::executable_version(&exe), version::parse("1.2.3"));
    }

    /// A VERSIONINFO block node: length, value length, type, the key, then the value and the
    /// children, each aligned to 4 bytes.
    #[cfg(windows)]
    fn version_node(key: &str, value: &[u8], value_length: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
        let align = |bytes: &mut Vec<u8>| bytes.resize(bytes.len().next_multiple_of(4), 0);
        let mut node = vec![0, 0];
        node.extend(value_length.to_le_bytes());
        node.extend(u16::from(text).to_le_bytes());
        node.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        align(&mut node);
        node.extend(value);
        for child in children {
            align(&mut node);
            node.extend(child);
        }
        let length = u16::try_from(node.len()).unwrap();
        node[..2].copy_from_slice(&length.to_le_bytes());
        node
    }

    /// A 64-bit program file holding only a version resource (`ProductVersion` = `product`, in
    /// the 040904B0 string table) and no `\VarFileInfo\Translation` entry.
    #[cfg(windows)]
    fn resource_only_program(product: &str) -> Vec<u8> {
        let put = |bytes: &mut Vec<u8>, at: usize, value: &[u8]| bytes[at..at + value.len()].copy_from_slice(value);
        let text: Vec<u8> = product.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        let string = version_node("ProductVersion", &text, u16::try_from(product.len() + 1).unwrap(), true, &[]);
        let table = version_node("040904b0", &[], 0, true, &[string]);
        let strings = version_node("StringFileInfo", &[], 0, true, &[table]);
        let mut fixed = vec![0u8; 52];
        put(&mut fixed, 0, &0xFEEF_04BDu32.to_le_bytes());
        put(&mut fixed, 4, &0x0001_0000u32.to_le_bytes());
        let info = version_node("VS_VERSION_INFO", &fixed, 52, false, &[strings]);

        // The resource section: type 16 (RT_VERSION) > id 1 > language 0x0409 > the data.
        const RVA: u32 = 0x1000;
        let mut rsrc = vec![0u8; 0x58];
        for (dir, id, next) in [(0x00, 16u32, 0x8000_0018u32), (0x18, 1, 0x8000_0030), (0x30, 0x0409, 0x48)] {
            put(&mut rsrc, dir + 14, &1u16.to_le_bytes());
            put(&mut rsrc, dir + 16, &id.to_le_bytes());
            put(&mut rsrc, dir + 20, &next.to_le_bytes());
        }
        put(&mut rsrc, 0x48, &(RVA + 0x58).to_le_bytes());
        put(&mut rsrc, 0x4C, &u32::try_from(info.len()).unwrap().to_le_bytes());
        rsrc.extend(&info);
        let raw = u32::try_from(rsrc.len().next_multiple_of(0x200)).unwrap();
        let rsrc_len = u32::try_from(rsrc.len()).unwrap();

        let mut file = vec![0u8; 0x200];
        put(&mut file, 0, b"MZ");
        put(&mut file, 0x3C, &0x40u32.to_le_bytes());
        put(&mut file, 0x40, b"PE\0\0");
        // COFF header: x64, one section, a 240-byte optional header, an executable DLL image.
        put(&mut file, 0x44, &0x8664u16.to_le_bytes());
        put(&mut file, 0x46, &1u16.to_le_bytes());
        put(&mut file, 0x54, &240u16.to_le_bytes());
        put(&mut file, 0x56, &0x2022u16.to_le_bytes());
        // PE32+ optional header.
        let opt = 0x58;
        put(&mut file, opt, &0x20Bu16.to_le_bytes());
        put(&mut file, opt + 8, &raw.to_le_bytes());
        put(&mut file, opt + 24, &0x1_4000_0000u64.to_le_bytes());
        put(&mut file, opt + 32, &0x1000u32.to_le_bytes());
        put(&mut file, opt + 36, &0x200u32.to_le_bytes());
        put(&mut file, opt + 40, &6u16.to_le_bytes());
        put(&mut file, opt + 48, &6u16.to_le_bytes());
        put(&mut file, opt + 56, &(RVA + rsrc_len.next_multiple_of(0x1000)).to_le_bytes());
        put(&mut file, opt + 60, &0x200u32.to_le_bytes());
        put(&mut file, opt + 68, &2u16.to_le_bytes());
        put(&mut file, opt + 72, &0x10_0000u64.to_le_bytes());
        put(&mut file, opt + 80, &0x1000u64.to_le_bytes());
        put(&mut file, opt + 88, &0x10_0000u64.to_le_bytes());
        put(&mut file, opt + 96, &0x1000u64.to_le_bytes());
        put(&mut file, opt + 108, &16u32.to_le_bytes());
        put(&mut file, opt + 112 + 2 * 8, &RVA.to_le_bytes());
        put(&mut file, opt + 112 + 2 * 8 + 4, &rsrc_len.to_le_bytes());
        // The .rsrc section header.
        let section = opt + 240;
        put(&mut file, section, b".rsrc\0\0\0");
        put(&mut file, section + 8, &rsrc_len.to_le_bytes());
        put(&mut file, section + 12, &RVA.to_le_bytes());
        put(&mut file, section + 16, &raw.to_le_bytes());
        put(&mut file, section + 20, &0x200u32.to_le_bytes());
        put(&mut file, section + 36, &0x4000_0040u32.to_le_bytes());
        rsrc.resize(usize::try_from(raw).unwrap(), 0);
        file.extend(rsrc);
        file
    }

    #[test]
    fn recognises_appimage_names_conservatively() {
        let pdf = ["pdfcraft", "printcraft"];
        let v = |n: &str| appimage_version(n, &pdf);
        assert_eq!(v("pdfcraft-0.3.0-linux-x86_64.AppImage"), Some(Some("0.3.0".into())));
        assert_eq!(v("printcraft-0.2.1-linux-aarch64.appimage"), Some(Some("0.2.1".into())));
        assert_eq!(v("pdfcraft-0.3.0-rc.1-linux-x86_64.AppImage"), Some(Some("0.3.0-rc.1".into())));
        // Gear Lever's rename, and a plain rename by hand.
        assert_eq!(v("pdfcraft.appimage"), Some(None));
        assert_eq!(v("PdfCraft.AppImage"), Some(None));
        for other in [
            "pdfcraft-0.3.0-linux-x86_64.AppImage.zsync",
            "pdfcraft-0.3.0-linux-x86_64.deb",
            "pdfcraft-0.3.0-windows-x64.AppImage",
            "pdfcraft-cli-0.3.0-linux-x86_64.AppImage",
            "photocraft-0.6.0-linux-x86_64.AppImage",
            "mypdfcraft.AppImage",
            "pdfcraft-latest.AppImage",
            ".appimage",
            "x",
        ] {
            assert_eq!(v(other), None, "{other}");
        }
    }

    #[test]
    fn parse_cli_version_accepts_id_display_name_and_former_id() {
        let photo = CraftApp::by_id("photocraft").unwrap();
        let sound = CraftApp::by_id("soundcraft").unwrap();
        let pdf = CraftApp::by_id("pdfcraft").unwrap();
        assert_eq!(parse_cli_version("photocraft 0.7.0 (dev build)", photo).unwrap().to_string(), "0.7.0");
        assert_eq!(parse_cli_version("SoundCraft 0.5.0", sound).unwrap().to_string(), "0.5.0");
        assert_eq!(parse_cli_version("printcraft 0.2.1", pdf).unwrap().to_string(), "0.2.1");
        assert_eq!(parse_cli_version("PdfCraft 0.6.0", pdf).unwrap().to_string(), "0.6.0");
        assert!(strip_cli_prefix("photocraft-cli 1.0.0", "photocraft").is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_appimages_in_every_folder_newest_first() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let root = tempfile::tempdir().unwrap();
        let (apps, gear, bin) = (root.path().join("Applications"), root.path().join("AppImages"), root.path().join("bin"));
        for d in [&apps, &gear, &bin] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(apps.join("photocraft-0.5.0-linux-x86_64.AppImage"), b"").unwrap();
        std::fs::write(apps.join("wordcraft-0.3.0-linux-x86_64.AppImage"), b"").unwrap();
        std::fs::write(gear.join("photocraft.appimage"), b"").unwrap();
        std::fs::write(bin.join("photocraft-0.6.0-linux-x86_64.AppImage"), b"").unwrap();
        std::fs::create_dir(bin.join("photocraft.AppImage")).unwrap();
        let found = linux::appimages_in(app, &[apps.clone(), gear.clone(), bin.clone(), root.path().join("missing")]);
        let names: Vec<_> = found.iter().map(|(p, v)| (p.clone(), v.as_ref().map(ToString::to_string))).collect();
        assert_eq!(
            names,
            [
                (bin.join("photocraft-0.6.0-linux-x86_64.AppImage"), Some("0.6.0".to_string())),
                (apps.join("photocraft-0.5.0-linux-x86_64.AppImage"), Some("0.5.0".to_string())),
                (gear.join("photocraft.appimage"), None),
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_an_appimage_in_a_chosen_install_folder() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let root = tempfile::tempdir().unwrap();
        let moved = root.path().join("Craft Apps");
        std::fs::create_dir_all(&moved).unwrap();
        let file = moved.join("photocraft-99.0.0-linux-x86_64.AppImage");
        std::fs::write(&file, b"").unwrap();
        let manifest = Manifest::default();
        let locations = InstallLocations { root: Some(moved.display().to_string()), ..Default::default() };
        // No AppImage of this computer's usual folders.
        let bare = || Snapshot { appimage_files: Some(Vec::new()), ..Default::default() };
        let found = detect(app, &manifest, &bare().with_install_locations(&locations)).unwrap();
        assert_eq!(found.source, InstallSource::AppImage);
        assert_eq!(found.location, file.display().to_string());
        let own = InstallLocations { per_app: [("photocraft".to_string(), moved.display().to_string())].into(), ..Default::default() };
        assert_eq!(detect(app, &manifest, &bare().with_install_locations(&own)).unwrap().location, file.display().to_string());
        // Another app's own folder is not searched for this one.
        let other = InstallLocations { per_app: [("pdfcraft".to_string(), moved.display().to_string())].into(), ..Default::default() };
        let found = detect(app, &manifest, &bare().with_install_locations(&other));
        assert!(found.is_none_or(|found| found.location != file.display().to_string()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_unrecorded_appimage_in_a_chosen_folder_is_not_run() {
        use std::os::unix::fs::PermissionsExt;

        let app = CraftApp::by_id("photocraft").unwrap();
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join("ran");
        let file = root.path().join("photocraft.appimage");
        std::fs::write(&file, format!("#!/bin/sh\ntouch '{}'\necho 'photocraft 99.0.0'\n", marker.display())).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let locations = InstallLocations { root: Some(root.path().display().to_string()), ..Default::default() };
        let snapshot = Snapshot { appimage_files: Some(Vec::new()), ..Default::default() }.with_install_locations(&locations);
        let found = detect(app, &Manifest::default(), &snapshot).unwrap();
        assert_eq!((found.location, found.version), (file.display().to_string(), None));
        assert!(!marker.exists());
    }

    const LEARNING_MACHINES: &str = "Learning Machines LLC";

    fn roots() -> Vec<PathBuf> {
        vec![PathBuf::from(r"C:\Program Files"), PathBuf::from(r"C:\Program Files (x86)")]
    }

    #[test]
    fn pdfcraft_matches_its_former_printcraft_installer_name() {
        let pdf = CraftApp::by_id("pdfcraft").unwrap();
        assert!(is_installer_entry(pdf, "PrintCraft", LEARNING_MACHINES), "a PrintCraft entry from {LEARNING_MACHINES} should be PdfCraft's");
    }

    #[test]
    fn pdfcraft_still_matches_its_own_installer_name() {
        let pdf = CraftApp::by_id("pdfcraft").unwrap();
        assert!(is_installer_entry(pdf, "PdfCraft", LEARNING_MACHINES));
    }

    #[test]
    fn printcraft_entries_match_nothing_else() {
        let pdf = CraftApp::by_id("pdfcraft").unwrap();
        assert!(!is_installer_entry(pdf, "PrintCraft", "Some Other Publisher"));
        assert!(!is_installer_entry(pdf, "PhotoCraft", LEARNING_MACHINES));
        for a in SUITE.iter().filter(|a| a.id != "pdfcraft") {
            assert!(!is_installer_entry(a, "PrintCraft", LEARNING_MACHINES), "PrintCraft matched {}", a.name);
        }
    }

    #[test]
    fn solidcraft_matches_its_own_installer_publisher_only() {
        let sc = CraftApp::by_id("solidcraft").unwrap();
        assert!(is_installer_entry(sc, "SolidCraft", "SolidCraft contributors"));
        assert!(!is_installer_entry(sc, "SolidCraft", LEARNING_MACHINES));
        assert!(!is_installer_entry(CraftApp::by_id("cadcraft").unwrap(), "CADCraft", "SolidCraft contributors"));
    }

    #[test]
    fn pdfcraft_exe_is_sought_under_every_name_it_has_shipped_as() {
        let pdf = CraftApp::by_id("pdfcraft").unwrap();
        let location = PathBuf::from(r"D:\Apps\PrintCraft");
        let roots = roots();
        let mut want = vec![location.join("pdfcraft.exe"), location.join("printcraft.exe")];
        for root in &roots {
            for dir in ["PdfCraft", "PrintCraft"] {
                want.push(root.join(dir).join("pdfcraft.exe"));
                want.push(root.join(dir).join("printcraft.exe"));
            }
        }
        assert_eq!(exe_candidates(pdf, Some(&location), &roots), want);
    }

    #[test]
    fn apps_without_former_names_match_and_find_their_exe_as_before() {
        let roots = roots();
        let location = PathBuf::from(r"D:\Apps\Somewhere");
        for a in SUITE.iter().filter(|a| a.former_ids.is_empty() && a.former_names.is_empty()) {
            let publisher = a.msi_publisher.unwrap_or(LEARNING_MACHINES);
            assert!(is_installer_entry(a, a.name, publisher), "{}", a.name);
            assert!(!is_installer_entry(a, a.name, "Some Other Publisher"), "{}", a.name);
            assert!(!is_installer_entry(a, &a.name.to_lowercase(), publisher), "{}", a.name);
            let exe = format!("{}.exe", a.id);
            let in_program_files: Vec<PathBuf> = roots.iter().map(|r| r.join(a.name).join(&exe)).collect();
            assert_eq!(exe_candidates(a, None, &roots), in_program_files);
            let with_location: Vec<PathBuf> = std::iter::once(location.join(&exe)).chain(in_program_files).collect();
            assert_eq!(exe_candidates(a, Some(&location), &roots), with_location);
        }
    }

    /// A copy installed for one account whose uninstall record Windows left with the machine's
    /// reads as per-user and is looked up under the account, so its program is found and it can be
    /// moved. Where Windows Installer agrees with the record, or gives no answer, the record's own
    /// hive and view stand.
    #[cfg(windows)]
    #[test]
    fn windows_installers_registration_places_a_copy_before_its_uninstall_record_does() {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY, KEY_WOW64_64KEY};

        use crate::install::MsiScope::{PerMachine, PerUser};
        let root = |confirmed, hive, flags| {
            let (scope, hive, flags, _) = windows::registered_root(confirmed, hive, flags, None);
            (scope, hive, flags)
        };
        assert_eq!(root(Some(PerUser), HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY), (PerUser, HKEY_CURRENT_USER, 0));
        assert_eq!(root(Some(PerMachine), HKEY_CURRENT_USER, 0), (PerMachine, HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY));
        assert_eq!(root(Some(PerMachine), HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY), (PerMachine, HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY));
        assert_eq!(root(None, HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY), (PerMachine, HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY));
        assert_eq!(root(None, HKEY_CURRENT_USER, 0), (PerUser, HKEY_CURRENT_USER, 0));
    }

    /// A record left with the machine's can still name the folder of an earlier all-users install.
    /// When Windows Installer places the copy with the account, that folder is not the copy's: it
    /// is dropped, so the place comes from what the account's own context recorded. A record in
    /// the copy's own context keeps its folder.
    #[cfg(windows)]
    #[test]
    fn a_stale_folder_in_a_record_of_the_other_context_is_not_the_copys_place() {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY};

        use crate::install::MsiScope::{PerMachine, PerUser};
        let stale = || Some(PathBuf::from(r"C:\Program Files\ArtCraft\GridCraft"));
        let kept = |confirmed, hive, flags| windows::registered_root(confirmed, hive, flags, stale()).3;
        assert_eq!(kept(Some(PerUser), HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY), None);
        assert_eq!(kept(Some(PerMachine), HKEY_CURRENT_USER, 0), None);
        assert_eq!(kept(Some(PerMachine), HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY), stale());
        assert_eq!(kept(Some(PerUser), HKEY_CURRENT_USER, 0), stale());
        assert_eq!(kept(None, HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY), stale(), "with no answer the record is all there is");
    }

    /// An app unpacked into the suite folder of a root is found from that root alone, so "Open" works
    /// for a record whose folder is not the one its scope would name.
    #[cfg(windows)]
    #[test]
    fn an_exe_in_the_suite_folder_of_any_root_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let deck = CraftApp::by_id("deckcraft").unwrap();
        let folder = dir.path().join("ArtCraft").join("DeckCraft");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("deckcraft.exe"), "x").unwrap();
        assert_eq!(windows::exe_in_roots(deck, vec![dir.path().to_path_buf()]), Some(folder.join("deckcraft.exe")));
        assert_eq!(windows::exe_in_roots(deck, vec![dir.path().join("elsewhere")]), None);
    }

    /// A folder the package recorded is searched as it is, whatever it is called, so an app installed
    /// to a folder of the user's choosing is found.
    #[cfg(windows)]
    #[test]
    fn an_exe_in_a_custom_recorded_folder_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let deck = CraftApp::by_id("deckcraft").unwrap();
        let custom = dir.path().join("My Slides");
        std::fs::create_dir_all(&custom).unwrap();
        assert_eq!(windows::exe_in_folder(deck, &custom), None);
        std::fs::write(custom.join("deckcraft.exe"), "x").unwrap();
        assert_eq!(windows::exe_in_folder(deck, &custom), Some(custom.join("deckcraft.exe")));
    }

    /// With two copies in different scopes, the one that is the record's version is chosen, wherever it
    /// was found; with no match, the first found.
    #[cfg(windows)]
    #[test]
    fn the_copy_with_the_records_version_is_the_one_opened() {
        let v = |s: &str| version::parse(s);
        let old = PathBuf::from(r"D:\Old\deckcraft.exe");
        let new = PathBuf::from(r"C:\Users\a\AppData\Local\Programs\ArtCraft\DeckCraft\deckcraft.exe");
        let version_of = |p: &std::path::Path| if p == old { v("0.11.1") } else { v("0.12.0") };
        let both = vec![old.clone(), new.clone()];
        assert_eq!(windows::pick_candidate(both.clone(), v("0.12.0").as_ref(), version_of), Some(new.clone()));
        assert_eq!(windows::pick_candidate(both.clone(), v("0.11.1").as_ref(), version_of), Some(old.clone()));
        assert_eq!(windows::pick_candidate(both.clone(), v("0.99.0").as_ref(), version_of), Some(old.clone()));
        assert_eq!(windows::pick_candidate(both, None, version_of), Some(old.clone()));
        assert_eq!(windows::pick_candidate(Vec::new(), v("0.12.0").as_ref(), version_of), None);
    }

    /// Every exe under the given roots, in the order `exe_in_roots` prefers them, so a version match
    /// can see a copy that an earlier root's older copy would otherwise hide.
    #[cfg(windows)]
    #[test]
    fn every_root_is_searched_for_a_version_match() {
        let dir = tempfile::tempdir().unwrap();
        let deck = CraftApp::by_id("deckcraft").unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        let exes: Vec<PathBuf> = [&a, &b].iter().map(|r| r.join("ArtCraft").join("DeckCraft").join("deckcraft.exe")).collect();
        for exe in &exes {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, "x").unwrap();
        }
        assert_eq!(windows::exe_all_in_roots(deck, vec![a.clone(), b.clone()]), exes);
        assert_eq!(windows::exe_in_roots(deck, vec![a, b]), exes.first().cloned());
        assert!(windows::exe_all_in_roots(deck, vec![dir.path().join("none")]).is_empty());
    }

    #[test]
    fn the_launcher_msi_installs_to_artcraft_launcher_and_the_apps_do_not() {
        let roots = roots();
        let want: Vec<PathBuf> = roots.iter().map(|root| root.join("ArtCraft").join("Launcher")).collect();
        assert_eq!(suite_folders(&artcraft_launcher_core::catalog::LAUNCHER, &roots), want);
        let photo = CraftApp::by_id("photocraft").unwrap();
        assert!(suite_folders(photo, &roots).is_empty());
    }

    #[test]
    fn the_launcher_records_its_folder_under_the_publisher_key() {
        assert_eq!(
            install_dir_keys(&artcraft_launcher_core::catalog::LAUNCHER),
            [r"SOFTWARE\ArtCraft Launcher".to_string(), format!(r"SOFTWARE\{LEARNING_MACHINES}\ArtCraft Launcher")]
        );
        let photo = CraftApp::by_id("photocraft").unwrap();
        assert_eq!(install_dir_keys(photo), [r"SOFTWARE\PhotoCraft".to_string()]);
    }

    #[test]
    fn windows_uninstall_snapshot_matches_deduplicates_and_checks_record_scope() {
        use crate::install::MsiScope::{PerMachine, PerUser};
        let pdf = CraftApp::by_id("pdfcraft").unwrap();
        let photo = CraftApp::by_id("photocraft").unwrap();
        let entries = vec![
            UninstallEntry {
                root: UninstallRoot::Hklm64,
                product_code: "{AAAA}".into(),
                display_name: "PrintCraft".into(),
                publisher: LEARNING_MACHINES.into(),
                version: version::parse("0.2.1"),
                install_location: None,
            },
            UninstallEntry {
                root: UninstallRoot::Hkcu,
                product_code: "{AAAA}".into(),
                display_name: "PrintCraft".into(),
                publisher: LEARNING_MACHINES.into(),
                version: version::parse("0.2.1"),
                install_location: None,
            },
            UninstallEntry {
                root: UninstallRoot::Hkcu,
                product_code: "{BBBB}".into(),
                display_name: "PdfCraft".into(),
                publisher: LEARNING_MACHINES.into(),
                version: version::parse("0.9.0"),
                install_location: None,
            },
            UninstallEntry {
                root: UninstallRoot::Hklm32,
                product_code: "{CCCC}".into(),
                display_name: "PhotoCraft".into(),
                publisher: "Other Publisher".into(),
                version: version::parse("1.0.0"),
                install_location: None,
            },
        ];

        let pdf_rows = matching_uninstall_entries(pdf, &entries);
        assert_eq!(pdf_rows.len(), 2);
        assert_eq!(pdf_rows[0].product_code, "{AAAA}");
        assert_eq!(pdf_rows[0].root, UninstallRoot::Hklm64);
        assert_eq!(pdf_rows[1].product_code, "{BBBB}");
        assert!(matching_uninstall_entries(photo, &entries).is_empty());

        // `{AAAA}` is registered in both HKLM64 and HKCU, so record_scope refuses to pick one.
        assert_eq!(record_scope_from_entries(pdf, "{aaaa}", &entries), None);
        assert_eq!(record_scope_from_entries(pdf, "{BBBB}", &entries), Some(PerUser));
        assert_eq!(record_scope_from_entries(pdf, "{AAAA}", &entries[..1]), Some(PerMachine));

        // UninstallFilters matches catalog apps (including former names & custom publishers) and the launcher.
        let all_filters = UninstallFilters::new(None);
        assert!(all_filters.matches_publisher(LEARNING_MACHINES));
        assert!(all_filters.matches(LEARNING_MACHINES, "PrintCraft"));
        assert!(all_filters.matches(LEARNING_MACHINES, "PdfCraft"));
        assert!(all_filters.matches(LEARNING_MACHINES, "ArtCraft Launcher"));
        assert!(all_filters.matches("SolidCraft contributors", "SolidCraft"));
        assert!(!all_filters.matches_publisher("Other Publisher"));
        assert!(!all_filters.matches(LEARNING_MACHINES, "Unrelated App"));

        let pdf_only = UninstallFilters::new(Some(pdf));
        assert!(pdf_only.matches(LEARNING_MACHINES, "PrintCraft"));
        assert!(pdf_only.matches(LEARNING_MACHINES, "PdfCraft"));
        assert!(!pdf_only.matches(LEARNING_MACHINES, "PhotoCraft"));
    }
}
