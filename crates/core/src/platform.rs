//! Platforms, package formats, and choosing the right release asset.
//!
//! Every Craft App release names its files `<app>-<version>-<os>-<arch>[-portable].<ext>`, for
//! example `photocraft-0.5.0-windows-x64.msi` or `photocraft-0.5.0-linux-aarch64.AppImage`.
//!
//! Labels are English. The UI translates [`PackageKind::label`]; OS and architecture names are
//! shown as they are.

use serde::{Deserialize, Serialize};

use crate::release::{Asset, Release};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Os {
    Windows,
    MacOs,
    Linux,
    FreeBsd,
}

impl Os {
    pub fn label(self) -> &'static str {
        match self {
            Self::Windows => "Windows",
            Self::MacOs => "macOS",
            Self::Linux => "Linux",
            Self::FreeBsd => "FreeBSD",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Arch {
    X64,
    X86,
    Arm64,
    Riscv64,
}

impl Arch {
    pub fn label(self) -> &'static str {
        match self {
            Self::X64 => "x64",
            Self::X86 => "x86",
            Self::Arm64 => "ARM64",
            Self::Riscv64 => "RISC-V",
        }
    }
}

/// A package format a release ships.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PackageKind {
    /// Windows Installer package (per user by default; an existing per-machine copy stays per-machine).
    Msi,
    /// Windows zip with the exe at the top level.
    PortableZip,
    /// macOS disk image with the `.app` bundle.
    Dmg,
    AppImage,
    Deb,
    Rpm,
    /// Arch Linux package (`.pkg.tar.zst`).
    ArchPkg,
    /// FreeBSD native package.
    FreeBsdPkg,
    Flatpak,
    /// Linux or FreeBSD tarball (`bin/<app>`, `share/…`).
    TarGz,
}

impl PackageKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Msi => "Installer (.msi)",
            Self::PortableZip => "Portable (.zip)",
            Self::Dmg => "Disk image (.dmg)",
            Self::AppImage => "AppImage",
            Self::Deb => "Debian package (.deb)",
            Self::Rpm => "RPM package (.rpm)",
            Self::ArchPkg => "Arch package (.pkg.tar.zst)",
            Self::FreeBsdPkg => "FreeBSD package (.pkg)",
            Self::Flatpak => "Flatpak bundle",
            Self::TarGz => "Tarball (.tar.gz)",
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::Msi => ".msi",
            Self::PortableZip => "-portable.zip",
            Self::Dmg => ".dmg",
            Self::AppImage => ".AppImage",
            Self::Deb => ".deb",
            Self::Rpm => ".rpm",
            Self::ArchPkg => ".pkg.tar.zst",
            Self::FreeBsdPkg => ".pkg",
            Self::Flatpak => ".flatpak",
            Self::TarGz => ".tar.gz",
        }
    }
}

/// Where the launcher is running (or, on the web, the visitor's machine).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Platform {
    pub os: Os,
    pub arch: Arch,
}

#[cfg(any(test, all(target_os = "macos", target_arch = "x86_64")))]
const MAX_MACOS_ARCH_PROBES: usize = 3;

#[cfg(any(test, all(target_os = "macos", target_arch = "x86_64")))]
fn macos_x86_host_arch(stdout: &[u8]) -> Option<Arch> {
    match stdout.trim_ascii() {
        b"1" => Some(Arch::Arm64),
        b"0" | b"" => Some(Arch::X64), // sysctl -i leaves an unknown key empty on Intel.
        _ => None,
    }
}

#[cfg(any(test, all(target_os = "macos", target_arch = "x86_64")))]
fn probe_macos_x86_host_arch(
    cached: &std::sync::OnceLock<Arch>,
    failed_probes: &std::sync::atomic::AtomicUsize,
    probe: impl FnOnce() -> Option<Arch>,
) -> Option<Arch> {
    use std::sync::atomic::Ordering;

    if let Some(&arch) = cached.get() {
        return Some(arch);
    }
    if failed_probes.load(Ordering::Relaxed) >= MAX_MACOS_ARCH_PROBES {
        return None;
    }
    if let Some(detected) = probe() {
        Some(*cached.get_or_init(|| detected))
    } else {
        failed_probes.fetch_add(1, Ordering::Relaxed);
        None
    }
}

impl Platform {
    /// The native update platform, including Apple silicon when running through Rosetta, or `None` when the host CPU or platform cannot be identified.
    pub fn current() -> Option<Self> {
        let os = if cfg!(target_os = "windows") {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(target_os = "linux") {
            Os::Linux
        } else if cfg!(target_os = "freebsd") {
            Os::FreeBsd
        } else {
            return None;
        };
        #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
        let arch = if cfg!(target_arch = "x86_64") {
            Arch::X64
        } else if cfg!(target_arch = "x86") {
            Arch::X86
        } else if cfg!(target_arch = "aarch64") {
            Arch::Arm64
        } else if cfg!(target_arch = "riscv64") {
            Arch::Riscv64
        } else {
            return None;
        };
        // A translated Intel process on Apple silicon can install the native ARM build.
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        let arch = {
            static HOST_ARCH: std::sync::OnceLock<Arch> = std::sync::OnceLock::new();
            static FAILED_PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            probe_macos_x86_host_arch(&HOST_ARCH, &FAILED_PROBES, || {
                let output = std::process::Command::new("/usr/sbin/sysctl").args(["-in", "sysctl.proc_translated"]).output().ok()?;
                output.status.success().then(|| macos_x86_host_arch(&output.stdout)).flatten()
            })?
        };
        Some(Self { os, arch })
    }

    pub fn label(self) -> String {
        format!("{} {}", self.os.label(), self.arch.label())
    }

    /// Asset platform tokens to try, best first. Windows on ARM and 64-bit Windows can fall back
    /// to emulated builds; macOS prefers native builds and falls back to universal builds for
    /// older releases. Apple silicon can also fall back to Intel builds, but Intel Macs cannot
    /// run ARM builds.
    fn tokens(self) -> &'static [&'static str] {
        match (self.os, self.arch) {
            (Os::Windows, Arch::X64) => &["windows-x64", "windows-x86"],
            (Os::Windows, Arch::X86) => &["windows-x86"],
            (Os::Windows, Arch::Arm64) => &["windows-arm64", "windows-x64", "windows-x86"],
            (Os::MacOs, Arch::X64) => &["macos-x86_64", "macos-universal"],
            (Os::MacOs, Arch::Arm64) => &["macos-aarch64", "macos-arm64", "macos-universal", "macos-x86_64"],
            (Os::Linux, Arch::X64) => &["linux-x86_64"],
            (Os::Linux, Arch::Arm64) => &["linux-aarch64"],
            (Os::Linux, Arch::Riscv64) => &["linux-riscv64"],
            (Os::FreeBsd, Arch::X64) => &["freebsd-x86_64"],
            (Os::FreeBsd, Arch::Arm64) => &["freebsd-aarch64"],
            (Os::Windows | Os::MacOs | Os::FreeBsd, _) | (Os::Linux, Arch::X86) => &[],
        }
    }

    /// Package formats the launcher installs on this OS, in order of preference.
    pub fn default_kinds(self) -> &'static [PackageKind] {
        match self.os {
            Os::Windows => &[PackageKind::Msi, PackageKind::PortableZip],
            Os::MacOs => &[PackageKind::Dmg],
            Os::Linux => &[PackageKind::AppImage, PackageKind::TarGz],
            Os::FreeBsd => &[PackageKind::FreeBsdPkg, PackageKind::TarGz],
        }
    }

    /// Every format offered as a manual download on this OS (the web build's download menu).
    pub fn download_kinds(self) -> &'static [PackageKind] {
        match self.os {
            Os::Windows => &[PackageKind::Msi, PackageKind::PortableZip],
            Os::MacOs => &[PackageKind::Dmg],
            Os::Linux => &[PackageKind::AppImage, PackageKind::Deb, PackageKind::Rpm, PackageKind::ArchPkg, PackageKind::Flatpak, PackageKind::TarGz],
            Os::FreeBsd => &[PackageKind::FreeBsdPkg, PackageKind::TarGz],
        }
    }
}

/// What an asset name says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetName {
    pub stem: String,
    pub version: String,
    pub token: String,
    pub kind: PackageKind,
}

impl AssetName {
    /// The architecture the asset is built for: the last part of its token (`windows-x86` → x86).
    /// `None` for a token that names none (`macos-universal`).
    pub fn arch(&self) -> Option<Arch> {
        match self.token.rsplit('-').next()? {
            "x64" | "x86_64" => Some(Arch::X64),
            "x86" => Some(Arch::X86),
            "arm64" | "aarch64" => Some(Arch::Arm64),
            "riscv64" => Some(Arch::Riscv64),
            _ => None,
        }
    }
}

struct BorrowedAssetName<'a, 'b> {
    stem: &'b str,
    version: &'a str,
    token: &'a str,
    kind: PackageKind,
}

/// Strips a recognized [`PackageKind`] suffix from `name`, returning `(kind, base)`.
fn strip_package_kind(name: &str) -> Option<(PackageKind, &str)> {
    // Dispatched by final byte; all `PackageKind::suffix` values are mutually suffix-disjoint.
    let candidate = match *name.as_bytes().last()? {
        b'i' => PackageKind::Msi,
        b'p' => PackageKind::PortableZip,
        b'g' => {
            if let Some(base) = name.strip_suffix(PackageKind::Dmg.suffix()) {
                return Some((PackageKind::Dmg, base));
            }
            PackageKind::FreeBsdPkg
        }
        b'e' => PackageKind::AppImage,
        b'b' => PackageKind::Deb,
        b'm' => PackageKind::Rpm,
        b't' => PackageKind::ArchPkg,
        b'k' => PackageKind::Flatpak,
        b'z' => PackageKind::TarGz,
        _ => return None,
    };
    name.strip_suffix(candidate.suffix()).map(|base| (candidate, base))
}

/// Strips `<stem><sep>` (ASCII case-insensitively) from the start of `base`, returning the rest.
fn strip_stem_prefix<'a>(base: &'a str, stem: &str, sep: char) -> Option<&'a str> {
    if base.get(..stem.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(stem)) && base.as_bytes().get(stem.len()) == Some(&(sep as u8)) {
        base.get(stem.len() + 1..)
    } else {
        None
    }
}

fn studio_token(kind: PackageKind, suffix: &str) -> Option<&'static str> {
    let arch_token =
        if suffix == "x86_64" || suffix.starts_with("x86_64_") { "x86_64" } else { suffix.split_once('_').map_or(suffix, |(arch, _)| arch) };
    match (kind, arch_token) {
        (PackageKind::Dmg, "universal") => Some("macos-universal"),
        (PackageKind::Dmg, "x86_64" | "x64") => Some("macos-x86_64"),
        (PackageKind::Dmg, "aarch64" | "arm64") => Some("macos-aarch64"),
        (PackageKind::Msi | PackageKind::PortableZip, "x86_64" | "x64") => Some("windows-x64"),
        (PackageKind::Msi | PackageKind::PortableZip, "x86") => Some("windows-x86"),
        (PackageKind::Msi | PackageKind::PortableZip, "arm64" | "aarch64") => Some("windows-arm64"),
        _ => None,
    }
}

/// Extracts a borrowed `(version, token)` candidate for `base` under one `stem`, without running
/// full version parsing yet.
fn parse_stem_candidate<'a>(base: &'a str, kind: PackageKind, stem: &str) -> Option<(&'a str, &'a str)> {
    if let Some(rest) = strip_stem_prefix(base, stem, '-') {
        // rest = <version>-<os>-<arch>; os and arch never contain '-', versions may.
        let (before_arch, _) = rest.rsplit_once('-')?;
        let (version, _) = before_arch.rsplit_once('-')?;
        if !version.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            return None;
        }
        let token = rest.get(version.len() + 1..)?;
        return Some((version, token));
    }
    if let Some(rest) = strip_stem_prefix(base, stem, '_') {
        // Studio / Tauri format: <version>_<arch>[_<locale>] where <arch> may be `x86_64`.
        let (version, suffix) = rest.split_once('_')?;
        if !version.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            return None;
        }
        let token = studio_token(kind, suffix)?;
        return Some((version, token));
    }
    None
}

fn parse_asset_name_borrowed<'a, 'b>(name: &'a str, stems: &[&'b str]) -> Option<BorrowedAssetName<'a, 'b>> {
    let (kind, base) = strip_package_kind(name)?;
    for &stem in stems {
        if let Some((version, token)) = parse_stem_candidate(base, kind, stem)
            && crate::version::parse(version).is_some()
        {
            return Some(BorrowedAssetName { stem, version, token, kind });
        }
    }
    None
}

/// Reads `<stem>-<version>-<os>-<arch>[-portable].<ext>` or Studio's `<Stem>_<version>_<arch>[_<locale>].<ext>`;
/// `None` for checksums, zsync files, CLI and web bundles, or anything else.
pub fn parse_asset_name(name: &str, stems: &[&str]) -> Option<AssetName> {
    let parsed = parse_asset_name_borrowed(name, stems)?;
    Some(AssetName { stem: parsed.stem.to_string(), version: parsed.version.to_string(), token: parsed.token.to_string(), kind: parsed.kind })
}

/// Returns the index in `allowed_tokens` if `parse_asset_name` would accept `(base, kind)` with a
/// token in `allowed_tokens`, skipping version parsing when the token cannot win.
fn matching_token_index(base: &str, kind: PackageKind, stems: &[&str], allowed_tokens: &[&str]) -> Option<usize> {
    for (i, &stem) in stems.iter().enumerate() {
        let Some((version, token)) = parse_stem_candidate(base, kind, stem) else {
            continue;
        };
        if let Some(token_idx) = allowed_tokens.iter().position(|&t| t == token) {
            if crate::version::parse(version).is_some() {
                return Some(token_idx);
            }
            continue;
        }
        // Only pay for version parsing to check stem shadowing when a later stem could match.
        let later_could_match = stems
            .get(i + 1..)
            .is_some_and(|rest| rest.iter().any(|&later| parse_stem_candidate(base, kind, later).is_some_and(|(_, t)| allowed_tokens.contains(&t))));
        if !later_could_match || crate::version::parse(version).is_some() {
            return None;
        }
    }
    None
}

/// The best asset of `release` for `platform`, trying `kinds` in order and, within a kind, the
/// platform's tokens in order (native before emulated).
pub fn pick_asset<'a>(release: &'a Release, stems: &[&str], platform: Platform, kinds: &[PackageKind]) -> Option<(&'a Asset, PackageKind)> {
    let tokens = platform.tokens();
    if kinds.is_empty() || tokens.is_empty() || stems.is_empty() {
        return None;
    }
    let mut best: Option<(usize, usize, &'a Asset, PackageKind)> = None;
    for asset in &release.assets {
        let Some((kind, base)) = strip_package_kind(&asset.name) else {
            continue;
        };
        let kind_limit = match best {
            None => kinds.len(),
            Some((best_k, 0, _, _)) => best_k,
            Some((best_k, _, _, _)) => best_k + 1,
        };
        let Some(kind_idx) = kinds.get(..kind_limit)?.iter().position(|&k| k == kind) else {
            continue;
        };
        let allowed_tokens = match best {
            Some((best_k, best_t, _, _)) if kind_idx == best_k => tokens.get(..best_t)?,
            _ => tokens,
        };
        if let Some(token_idx) = matching_token_index(base, kind, stems, allowed_tokens) {
            if kind_idx == 0 && token_idx == 0 {
                return Some((asset, kind));
            }
            best = Some((kind_idx, token_idx, asset, kind));
        }
    }
    best.map(|(_, _, asset, kind)| (asset, kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(names: &[&str]) -> Release {
        Release {
            assets: names.iter().map(|n| Asset { name: (*n).into(), size: 1, url: format!("https://x/{n}"), sha256: None }).collect(),
            ..Release::default()
        }
    }

    const PHOTO: &[&str] = &[
        "photocraft-0.5.0-freebsd-x86_64.tar.gz",
        "photocraft-0.5.0-linux-aarch64.AppImage",
        "photocraft-0.5.0-linux-aarch64.AppImage.zsync",
        "photocraft-0.5.0-linux-aarch64.deb",
        "photocraft-0.5.0-linux-riscv64.tar.gz",
        "photocraft-0.5.0-linux-x86_64.AppImage",
        "photocraft-0.5.0-linux-x86_64.tar.gz",
        "photocraft-0.5.0-macos-universal.dmg",
        "photocraft-0.5.0-windows-x64-portable.zip",
        "photocraft-0.5.0-windows-x64.msi",
        "photocraft-0.5.0-windows-x86.msi",
        "photocraft-cli-0.5.0-macos-universal.zip",
        "photocraft-web-0.5.0.zip",
        "SHA256SUMS.txt",
    ];

    #[test]
    fn macos_x86_probe_distinguishes_intel_translation_and_unknown_output() {
        assert_eq!(macos_x86_host_arch(b"1\n"), Some(Arch::Arm64));
        assert_eq!(macos_x86_host_arch(b"0\n"), Some(Arch::X64));
        assert_eq!(macos_x86_host_arch(b""), Some(Arch::X64));
        assert_eq!(macos_x86_host_arch(b"unavailable"), None);
    }

    #[test]
    fn macos_x86_probe_bounds_failed_retries_and_caches_success() {
        use std::sync::OnceLock;
        use std::sync::atomic::AtomicUsize;

        // Stops spawning the probe after MAX_MACOS_ARCH_PROBES consecutive failures.
        let cached = OnceLock::new();
        let failed = AtomicUsize::new(0);
        let mut calls = 0;
        for _ in 0..6 {
            assert_eq!(
                probe_macos_x86_host_arch(&cached, &failed, || {
                    calls += 1;
                    None
                }),
                None
            );
        }
        assert_eq!(calls, MAX_MACOS_ARCH_PROBES);

        // Recovers from transient failures within the budget and caches the answer.
        let cached = OnceLock::new();
        let failed = AtomicUsize::new(0);
        let mut calls = 0;
        assert_eq!(
            probe_macos_x86_host_arch(&cached, &failed, || {
                calls += 1;
                None
            }),
            None
        );
        assert_eq!(
            probe_macos_x86_host_arch(&cached, &failed, || {
                calls += 1;
                Some(Arch::Arm64)
            }),
            Some(Arch::Arm64)
        );
        assert_eq!(
            probe_macos_x86_host_arch(&cached, &failed, || {
                calls += 1;
                Some(Arch::X64)
            }),
            Some(Arch::Arm64)
        );
        assert_eq!(calls, 2);
    }

    #[test]
    fn macos_prefers_native_builds_over_universal_and_keeps_fallback() {
        // PhotoCraft v0.9.0's GitHub metadata ships only a universal DMG; both macOS arches fall back to it.
        let mut r = crate::release::parse_github_release(include_str!("../tests/fixtures/photocraft-release.json"), "storytold/photocraft").unwrap();
        for arch in [Arch::X64, Arch::Arm64] {
            let (asset, kind) = pick_asset(&r, &["photocraft"], Platform { os: Os::MacOs, arch }, &[PackageKind::Dmg]).unwrap();
            assert_eq!(asset.name, "photocraft-0.9.0-macos-universal.dmg");
            assert_eq!(kind, PackageKind::Dmg);
        }

        // Bridge release: native per-arch DMGs outrank universal even when universal is listed first.
        r.assets.extend(release(&["photocraft-0.9.0-macos-aarch64.dmg", "photocraft-0.9.0-macos-x86_64.dmg"]).assets);
        for (arch, expected) in [(Arch::Arm64, "photocraft-0.9.0-macos-aarch64.dmg"), (Arch::X64, "photocraft-0.9.0-macos-x86_64.dmg")] {
            let (asset, kind) = pick_asset(&r, &["photocraft"], Platform { os: Os::MacOs, arch }, &[PackageKind::Dmg]).unwrap();
            assert_eq!(asset.name, expected);
            assert_eq!(kind, PackageKind::Dmg);
        }

        // Per-arch only suite release (post-universal) with the aarch64 spelling, plus CLI zips and checksums.
        let split_suite = release(&[
            "photocraft-0.10.0-macos-aarch64.dmg",
            "photocraft-0.10.0-macos-x86_64.dmg",
            "photocraft-cli-0.10.0-macos-aarch64.zip",
            "photocraft-cli-0.10.0-macos-x86_64.zip",
            "SHA256SUMS.txt",
        ]);
        for (arch, expected) in [(Arch::Arm64, "photocraft-0.10.0-macos-aarch64.dmg"), (Arch::X64, "photocraft-0.10.0-macos-x86_64.dmg")] {
            let (asset, kind) = pick_asset(&split_suite, &["photocraft"], Platform { os: Os::MacOs, arch }, &[PackageKind::Dmg]).unwrap();
            assert_eq!(asset.name, expected);
            assert_eq!(kind, PackageKind::Dmg);
        }

        // Launcher's own per-arch DMGs.
        let launcher_bridge = release(&[
            "artcraft-launcher-0.21.0-macos-universal.dmg",
            "artcraft-launcher-0.21.0-macos-aarch64.dmg",
            "artcraft-launcher-0.21.0-macos-x86_64.dmg",
            "SHA256SUMS.txt",
        ]);
        for (arch, expected) in
            [(Arch::Arm64, "artcraft-launcher-0.21.0-macos-aarch64.dmg"), (Arch::X64, "artcraft-launcher-0.21.0-macos-x86_64.dmg")]
        {
            let (asset, kind) = pick_asset(&launcher_bridge, &["artcraft-launcher"], Platform { os: Os::MacOs, arch }, &[PackageKind::Dmg]).unwrap();
            assert_eq!(asset.name, expected);
            assert_eq!(kind, PackageKind::Dmg);
        }

        // Legacy macos-arm64 token also outranks universal on Apple Silicon while Intel falls back to universal.
        let arm64_bridge = release(&["photocraft-0.9.0-macos-universal.dmg", "photocraft-0.9.0-macos-arm64.dmg"]);
        assert_eq!(
            pick_asset(&arm64_bridge, &["photocraft"], Platform { os: Os::MacOs, arch: Arch::Arm64 }, &[PackageKind::Dmg])
                .map(|(a, _)| a.name.as_str()),
            Some("photocraft-0.9.0-macos-arm64.dmg")
        );
        assert_eq!(
            pick_asset(&arm64_bridge, &["photocraft"], Platform { os: Os::MacOs, arch: Arch::X64 }, &[PackageKind::Dmg])
                .map(|(a, _)| a.name.as_str()),
            Some("photocraft-0.9.0-macos-universal.dmg")
        );

        // Pin Apple Silicon precedence: aarch64 > arm64 > universal > x86_64.
        let arm_spelling = release(&["photocraft-0.9.0-macos-arm64.dmg", "photocraft-0.9.0-macos-aarch64.dmg"]);
        assert_eq!(
            pick_asset(&arm_spelling, &["photocraft"], Platform { os: Os::MacOs, arch: Arch::Arm64 }, &[PackageKind::Dmg])
                .map(|(a, _)| a.name.as_str()),
            Some("photocraft-0.9.0-macos-aarch64.dmg")
        );
        let universal_over_intel = release(&["photocraft-0.9.0-macos-x86_64.dmg", "photocraft-0.9.0-macos-universal.dmg"]);
        assert_eq!(
            pick_asset(&universal_over_intel, &["photocraft"], Platform { os: Os::MacOs, arch: Arch::Arm64 }, &[PackageKind::Dmg])
                .map(|(a, _)| a.name.as_str()),
            Some("photocraft-0.9.0-macos-universal.dmg")
        );
        assert_eq!(
            pick_asset(&universal_over_intel, &["photocraft"], Platform { os: Os::MacOs, arch: Arch::X64 }, &[PackageKind::Dmg])
                .map(|(a, _)| a.name.as_str()),
            Some("photocraft-0.9.0-macos-x86_64.dmg")
        );

        // macOS platform labels distinguish Apple Silicon from Intel.
        assert_eq!(Platform { os: Os::MacOs, arch: Arch::Arm64 }.label(), "macOS ARM64");
        assert_eq!(Platform { os: Os::MacOs, arch: Arch::X64 }.label(), "macOS x64");
    }

    #[test]
    fn artcraft_studio_prefers_per_arch_macos_dmgs_and_refuses_arm_on_intel() {
        let pick = |names: &[&str], arch| {
            let r = release(names);
            pick_asset(&r, &["artcraft"], Platform { os: Os::MacOs, arch }, &[PackageKind::Dmg]).map(|(a, _)| a.name.clone())
        };

        // Bridge release with universal first: native per-arch DMGs win.
        let bridge = &["ArtCraft_0.43.0_universal.dmg", "ArtCraft_0.43.0_aarch64.dmg", "ArtCraft_0.43.0_x64.dmg"];
        assert_eq!(pick(bridge, Arch::Arm64).as_deref(), Some("ArtCraft_0.43.0_aarch64.dmg"));
        assert_eq!(pick(bridge, Arch::X64).as_deref(), Some("ArtCraft_0.43.0_x64.dmg"));

        // Per-arch only Studio release (post-universal).
        let split = &["ArtCraft_0.43.0_aarch64.dmg", "ArtCraft_0.43.0_x64.dmg"];
        assert_eq!(pick(split, Arch::Arm64).as_deref(), Some("ArtCraft_0.43.0_aarch64.dmg"));
        assert_eq!(pick(split, Arch::X64).as_deref(), Some("ArtCraft_0.43.0_x64.dmg"));

        // Intel never selects an aarch64-only Studio DMG.
        assert_eq!(pick(&["ArtCraft_0.43.0_aarch64.dmg"], Arch::X64), None);
        assert_eq!(pick(&["ArtCraft_0.43.0_aarch64.dmg"], Arch::Arm64).as_deref(), Some("ArtCraft_0.43.0_aarch64.dmg"));
    }

    #[test]
    fn texturecraft_selects_published_desktop_assets() {
        let release =
            crate::release::parse_github_release(include_str!("../tests/fixtures/texturecraft-release.json"), "storytold/texturecraft").unwrap();
        for (os, kind, expected) in [
            (Os::Windows, PackageKind::Msi, "texturecraft-0.1.0-windows-x64.msi"),
            (Os::MacOs, PackageKind::Dmg, "texturecraft-0.1.0-macos-universal.dmg"),
            (Os::Linux, PackageKind::Flatpak, "texturecraft-0.1.0-linux-x86_64.flatpak"),
        ] {
            let platform = Platform { os, arch: Arch::X64 };
            let (asset, selected) = pick_asset(&release, &["texturecraft"], platform, &[kind]).unwrap();
            assert_eq!(asset.name, expected);
            assert_eq!(selected, kind);
        }
    }

    /// Tarahi 0.2.27's files, as its release lists them (signatures left out): the launcher's names next to the older
    /// `Tarahi_<version>_…` ones.
    const TARAHI: &[&str] = &[
        "SHA256SUMS.txt",
        "tarahi-0.2.27-linux-aarch64.AppImage",
        "tarahi-0.2.27-linux-aarch64.deb",
        "tarahi-0.2.27-linux-aarch64.pkg.tar.zst",
        "tarahi-0.2.27-linux-aarch64.rpm",
        "tarahi-0.2.27-linux-aarch64.tar.gz",
        "tarahi-0.2.27-linux-x86_64.AppImage",
        "tarahi-0.2.27-linux-x86_64.deb",
        "tarahi-0.2.27-linux-x86_64.pkg.tar.zst",
        "tarahi-0.2.27-linux-x86_64.rpm",
        "tarahi-0.2.27-linux-x86_64.tar.gz",
        "tarahi-0.2.27-macos-universal.dmg",
        "tarahi-0.2.27-web-wasm32.zip",
        "tarahi-0.2.27-windows-x64-portable.zip",
        "tarahi-cli-0.2.27-macos-universal.zip",
        "tarahi-web-0.2.27.zip",
        "Tarahi_0.2.27_aarch64.AppImage",
        "Tarahi_0.2.27_aarch64.AppImage.zsync",
        "tarahi_0.2.27_amd64.deb",
        "Tarahi_0.2.27_amd64.rpm",
        "tarahi_0.2.27_arm64.deb",
        "Tarahi_0.2.27_arm64.rpm",
        "Tarahi_0.2.27_universal.dmg",
        "Tarahi_0.2.27_windows_x64.zip",
        "Tarahi_0.2.27_windows_x64_setup.exe",
        "Tarahi_0.2.27_x86_64.AppImage",
        "Tarahi_0.2.27_x86_64.AppImage.zsync",
    ];

    #[test]
    fn tarahi_selects_its_launcher_named_assets() {
        let r = release(TARAHI);
        for (os, arch, kind, expected) in [
            (Os::Linux, Arch::X64, PackageKind::AppImage, "tarahi-0.2.27-linux-x86_64.AppImage"),
            (Os::Linux, Arch::X64, PackageKind::Deb, "tarahi-0.2.27-linux-x86_64.deb"),
            (Os::Linux, Arch::X64, PackageKind::Rpm, "tarahi-0.2.27-linux-x86_64.rpm"),
            (Os::Linux, Arch::Arm64, PackageKind::AppImage, "tarahi-0.2.27-linux-aarch64.AppImage"),
            (Os::Linux, Arch::Arm64, PackageKind::Deb, "tarahi-0.2.27-linux-aarch64.deb"),
            (Os::Windows, Arch::X64, PackageKind::PortableZip, "tarahi-0.2.27-windows-x64-portable.zip"),
            (Os::MacOs, Arch::Arm64, PackageKind::Dmg, "tarahi-0.2.27-macos-universal.dmg"),
            (Os::MacOs, Arch::X64, PackageKind::Dmg, "tarahi-0.2.27-macos-universal.dmg"),
        ] {
            let (asset, selected) = pick_asset(&r, &["tarahi"], Platform { os, arch }, &[kind]).unwrap();
            assert_eq!(asset.name, expected);
            assert_eq!(selected, kind);
        }
        // No MSI: Windows gets the portable zip whichever kinds are asked for first.
        let (asset, _) =
            pick_asset(&r, &["tarahi"], Platform { os: Os::Windows, arch: Arch::X64 }, &[PackageKind::Msi, PackageKind::PortableZip]).unwrap();
        assert_eq!(asset.name, "tarahi-0.2.27-windows-x64-portable.zip");
    }

    /// ArtCraft Studio's release fixture resolves the right asset across macOS, Windows, and Linux.
    #[test]
    fn artcraft_studio_selects_published_desktop_assets() {
        let release = crate::release::parse_github_release(include_str!("../tests/fixtures/artcraft-release.json"), "storytold/artcraft").unwrap();
        assert_eq!(release.version, Some(crate::version::Version::new(0, 41, 1)));
        for (os, arch, kind, expected) in [
            (Os::Windows, Arch::X64, PackageKind::Msi, "ArtCraft_0.41.1_x64_en-US.msi"),
            (Os::MacOs, Arch::Arm64, PackageKind::Dmg, "ArtCraft_0.41.1_universal.dmg"),
            (Os::MacOs, Arch::X64, PackageKind::Dmg, "ArtCraft_0.41.1_universal.dmg"),
            (Os::Linux, Arch::X64, PackageKind::AppImage, "artcraft-0.41.1-linux-x86_64.AppImage"),
            (Os::Linux, Arch::X64, PackageKind::Flatpak, "artcraft-0.41.1-linux-x86_64.flatpak"),
            (Os::Linux, Arch::X64, PackageKind::TarGz, "artcraft-0.41.1-linux-x86_64.tar.gz"),
            (Os::Linux, Arch::Arm64, PackageKind::TarGz, "artcraft-0.41.1-linux-aarch64.tar.gz"),
        ] {
            let platform = Platform { os, arch };
            let (asset, selected) = pick_asset(&release, &["artcraft"], platform, &[kind]).unwrap();
            assert_eq!(asset.name, expected);
            assert_eq!(selected, kind);
        }
    }

    #[test]
    fn freebsd_prefers_a_native_package_only_for_its_processor() {
        let assets = release(&["photo-1.0.0-freebsd-x86_64.tar.gz", "photo-1.0.0-freebsd-aarch64.tar.gz", "photo-1.0.0-freebsd-aarch64.pkg"]);
        for (arch, expected) in [(Arch::Arm64, PackageKind::FreeBsdPkg), (Arch::X64, PackageKind::TarGz)] {
            let platform = Platform { os: Os::FreeBsd, arch };
            for kinds in [platform.default_kinds(), platform.download_kinds()] {
                assert_eq!(pick_asset(&assets, &["photo"], platform, kinds).map(|(_, kind)| kind), Some(expected));
            }
        }
    }

    #[test]
    fn freebsd_picks_the_tarball_for_the_processor() {
        // SoundCraft v0.10.0's GitHub metadata, trimmed to its FreeBSD tarballs.
        let r = crate::release::parse_github_release(include_str!("../tests/fixtures/soundcraft-release.json"), "storytold/soundcraft").unwrap();
        let pick = |arch| {
            let platform = Platform { os: Os::FreeBsd, arch };
            pick_asset(&r, &["soundcraft"], platform, platform.default_kinds()).map(|(a, k)| (a.name.as_str(), k))
        };
        assert_eq!(pick(Arch::X64), Some(("soundcraft-0.10.0-freebsd-x86_64.tar.gz", PackageKind::TarGz)));
        assert_eq!(pick(Arch::Arm64), Some(("soundcraft-0.10.0-freebsd-aarch64.tar.gz", PackageKind::TarGz)));
        for arch in [Arch::X86, Arch::Riscv64] {
            assert_eq!(pick(arch), None);
        }
        // An x86_64 machine never takes the ARM tarball, nor an ARM machine the x86_64 one.
        let only_arm = release(&["soundcraft-0.10.0-freebsd-aarch64.tar.gz"]);
        assert_eq!(pick_asset(&only_arm, &["soundcraft"], Platform { os: Os::FreeBsd, arch: Arch::X64 }, &[PackageKind::TarGz]), None);
        let only_x64 = release(&["soundcraft-0.10.0-freebsd-x86_64.tar.gz"]);
        assert_eq!(pick_asset(&only_x64, &["soundcraft"], Platform { os: Os::FreeBsd, arch: Arch::Arm64 }, &[PackageKind::TarGz]), None);
    }

    #[test]
    fn macos_split_builds_match_the_processor() {
        let r = release(&["photocraft-0.5.0-macos-arm64.dmg", "photocraft-0.5.0-macos-x86_64.dmg"]);
        let pick = |arch| pick_asset(&r, &["photocraft"], Platform { os: Os::MacOs, arch }, &[PackageKind::Dmg]).map(|(a, _)| a.name.as_str());
        assert_eq!(pick(Arch::X64), Some("photocraft-0.5.0-macos-x86_64.dmg"));
        assert_eq!(pick(Arch::Arm64), Some("photocraft-0.5.0-macos-arm64.dmg"));
    }

    #[test]
    fn intel_macos_never_selects_an_arm_only_build() {
        for token in ["macos-aarch64", "macos-arm64"] {
            let name = format!("photocraft-0.5.0-{token}.dmg");
            let r = release(&[&name]);
            assert_eq!(pick_asset(&r, &["photocraft"], Platform { os: Os::MacOs, arch: Arch::X64 }, &[PackageKind::Dmg]), None);
            assert_eq!(
                pick_asset(&r, &["photocraft"], Platform { os: Os::MacOs, arch: Arch::Arm64 }, &[PackageKind::Dmg]).map(|(a, _)| a.name.as_str()),
                Some(name.as_str())
            );
        }
    }

    #[test]
    fn apple_silicon_keeps_the_intel_fallback() {
        let r = release(&["photocraft-0.5.0-macos-x86_64.dmg"]);
        assert_eq!(
            pick_asset(&r, &["photocraft"], Platform { os: Os::MacOs, arch: Arch::Arm64 }, &[PackageKind::Dmg]).map(|(a, _)| a.name.as_str()),
            Some("photocraft-0.5.0-macos-x86_64.dmg")
        );
        for arch in [Arch::X86, Arch::Riscv64] {
            assert_eq!(pick_asset(&r, &["photocraft"], Platform { os: Os::MacOs, arch }, &[PackageKind::Dmg]), None);
        }
    }

    #[test]
    fn asset_names_carry_their_architecture() {
        let arch = |name: &str| parse_asset_name(name, &["photocraft"]).unwrap().arch();
        assert_eq!(arch("photocraft-0.5.0-windows-x64.msi"), Some(Arch::X64));
        assert_eq!(arch("photocraft-0.5.0-windows-x86.msi"), Some(Arch::X86));
        assert_eq!(arch("photocraft-0.5.0-linux-aarch64.tar.gz"), Some(Arch::Arm64));
        assert_eq!(arch("photocraft-0.5.0-macos-universal.dmg"), None);
    }

    #[test]
    fn reads_asset_names() {
        let n = parse_asset_name("photocraft-0.2.0-rc.1-windows-arm64-portable.zip", &["photocraft"]).unwrap();
        assert_eq!((n.version.as_str(), n.token.as_str(), n.kind), ("0.2.0-rc.1", "windows-arm64", PackageKind::PortableZip));
        let n = parse_asset_name("printcraft-0.2.1-linux-x86_64.tar.gz", &["pdfcraft", "printcraft"]).unwrap();
        assert_eq!((n.stem.as_str(), n.kind), ("printcraft", PackageKind::TarGz));
        for other in
            ["photocraft-cli-0.5.0-macos-universal.zip", "photocraft-web-0.5.0.zip", "SHA256SUMS.txt", "photocraft-0.5.0-linux-x86_64.AppImage.zsync"]
        {
            assert_eq!(parse_asset_name(other, &["photocraft"]), None, "{other}");
        }
        // FigCraft also ships its collaboration server; that tarball is not the app.
        assert_eq!(parse_asset_name("figcraft-server-0.5.1-linux-x86_64.tar.gz", &["figcraft"]), None);
        assert!(parse_asset_name("figcraft-0.5.1-linux-x86_64.tar.gz", &["figcraft"]).is_some());
    }

    /// Studio's underscore-form MSI and DMG names parse cleanly, including `x86_64` and non-ASCII prefixes.
    #[test]
    fn reads_artcraft_studio_asset_names() {
        let dmg = parse_asset_name("ArtCraft_0.41.1_universal.dmg", &["artcraft"]).unwrap();
        assert_eq!((dmg.version.as_str(), dmg.token.as_str(), dmg.kind), ("0.41.1", "macos-universal", PackageKind::Dmg));

        let x86_64_dmg = parse_asset_name("ArtCraft_0.41.1_x86_64.dmg", &["artcraft"]).unwrap();
        assert_eq!((x86_64_dmg.version.as_str(), x86_64_dmg.token.as_str(), x86_64_dmg.kind), ("0.41.1", "macos-x86_64", PackageKind::Dmg));

        let aarch64_dmg = parse_asset_name("ArtCraft_0.43.0_aarch64.dmg", &["artcraft"]).unwrap();
        assert_eq!((aarch64_dmg.version.as_str(), aarch64_dmg.token.as_str(), aarch64_dmg.kind), ("0.43.0", "macos-aarch64", PackageKind::Dmg));

        let x64_dmg = parse_asset_name("ArtCraft_0.43.0_x64.dmg", &["artcraft"]).unwrap();
        assert_eq!((x64_dmg.version.as_str(), x64_dmg.token.as_str(), x64_dmg.kind), ("0.43.0", "macos-x86_64", PackageKind::Dmg));

        let msi = parse_asset_name("ArtCraft_0.41.1_x64_en-US.msi", &["artcraft"]).unwrap();
        assert_eq!((msi.version.as_str(), msi.token.as_str(), msi.kind), ("0.41.1", "windows-x64", PackageKind::Msi));

        let x86_64_msi = parse_asset_name("ArtCraft_0.41.1_x86_64.msi", &["artcraft"]).unwrap();
        assert_eq!((x86_64_msi.version.as_str(), x86_64_msi.token.as_str(), x86_64_msi.kind), ("0.41.1", "windows-x64", PackageKind::Msi));

        assert_eq!(parse_asset_name("artcrafé_0.41.1_x64.msi", &["artcraft"]), None);
    }

    #[test]
    fn picks_the_native_build_first_and_falls_back_to_emulation() {
        let r = release(PHOTO);
        let pick = |os, arch, kinds: &[PackageKind]| pick_asset(&r, &["photocraft"], Platform { os, arch }, kinds).map(|(a, _)| a.name.clone());
        assert_eq!(pick(Os::MacOs, Arch::Arm64, &[PackageKind::Dmg]).as_deref(), Some("photocraft-0.5.0-macos-universal.dmg"));
        assert_eq!(pick(Os::Windows, Arch::X64, &[PackageKind::Msi]).as_deref(), Some("photocraft-0.5.0-windows-x64.msi"));
        // No arm64 MSI in this release: Windows on ARM runs the x64 build.
        assert_eq!(pick(Os::Windows, Arch::Arm64, &[PackageKind::Msi]).as_deref(), Some("photocraft-0.5.0-windows-x64.msi"));
        assert_eq!(pick(Os::Linux, Arch::Arm64, &[PackageKind::AppImage]).as_deref(), Some("photocraft-0.5.0-linux-aarch64.AppImage"));
        assert_eq!(pick(Os::Linux, Arch::Arm64, &[PackageKind::TarGz]), None);
        assert_eq!(pick(Os::Linux, Arch::Riscv64, &[PackageKind::TarGz]).as_deref(), Some("photocraft-0.5.0-linux-riscv64.tar.gz"));
        assert_eq!(pick(Os::FreeBsd, Arch::X64, &[PackageKind::TarGz]).as_deref(), Some("photocraft-0.5.0-freebsd-x86_64.tar.gz"));
        // Preference order across kinds.
        assert_eq!(
            pick(Os::Windows, Arch::X64, &[PackageKind::PortableZip, PackageKind::Msi]).as_deref(),
            Some("photocraft-0.5.0-windows-x64-portable.zip")
        );
        assert_eq!(pick(Os::Windows, Arch::X86, &[PackageKind::PortableZip, PackageKind::Msi]).as_deref(), Some("photocraft-0.5.0-windows-x86.msi"));

        let p_riscv = Platform { os: Os::Linux, arch: Arch::Riscv64 };
        assert_eq!(
            pick_asset(&r, &["photocraft"], p_riscv, p_riscv.default_kinds()).map(|(a, _)| a.name.clone()).as_deref(),
            Some("photocraft-0.5.0-linux-riscv64.tar.gz")
        );
        assert_eq!(
            pick_asset(&r, &["photocraft"], p_riscv, p_riscv.download_kinds()).map(|(a, _)| a.name.clone()).as_deref(),
            Some("photocraft-0.5.0-linux-riscv64.tar.gz")
        );
        let r_riscv_deb =
            release(&["photocraft-0.5.0-linux-riscv64.tar.gz", "photocraft-0.5.0-linux-riscv64.deb", "photocraft-0.5.0-linux-riscv64.rpm"]);
        assert_eq!(
            pick_asset(&r_riscv_deb, &["photocraft"], p_riscv, p_riscv.download_kinds()).map(|(a, _)| a.name.clone()).as_deref(),
            Some("photocraft-0.5.0-linux-riscv64.deb")
        );
    }

    #[test]
    fn strictly_matches_architecture_for_all_linux_package_formats() {
        let multi_arch_release = release(&[
            "photocraft-0.5.0-linux-aarch64.AppImage",
            "photocraft-0.5.0-linux-x86_64.AppImage",
            "photocraft-0.5.0-linux-aarch64.deb",
            "photocraft-0.5.0-linux-x86_64.deb",
            "photocraft-0.5.0-linux-aarch64.rpm",
            "photocraft-0.5.0-linux-x86_64.rpm",
            "photocraft-0.5.0-linux-aarch64.pkg.tar.zst",
            "photocraft-0.5.0-linux-x86_64.pkg.tar.zst",
            "photocraft-0.5.0-linux-aarch64.flatpak",
            "photocraft-0.5.0-linux-x86_64.flatpak",
            "photocraft-0.5.0-linux-aarch64.tar.gz",
            "photocraft-0.5.0-linux-x86_64.tar.gz",
        ]);

        let p_x64 = Platform { os: Os::Linux, arch: Arch::X64 };
        let p_arm64 = Platform { os: Os::Linux, arch: Arch::Arm64 };

        for kind in [PackageKind::AppImage, PackageKind::Deb, PackageKind::Rpm, PackageKind::ArchPkg, PackageKind::Flatpak, PackageKind::TarGz] {
            let pick_x64 = pick_asset(&multi_arch_release, &["photocraft"], p_x64, &[kind]).map(|(a, _)| a.name.clone());
            assert!(pick_x64.as_deref().unwrap().contains("linux-x86_64"), "Expected x86_64 asset for {kind:?}, got {pick_x64:?}");

            let pick_arm64 = pick_asset(&multi_arch_release, &["photocraft"], p_arm64, &[kind]).map(|(a, _)| a.name.clone());
            assert!(pick_arm64.as_deref().unwrap().contains("linux-aarch64"), "Expected aarch64 asset for {kind:?}, got {pick_arm64:?}");
        }

        // On x86_64 Linux, an aarch64-only asset must NEVER match or fall back
        let arm_only_release = release(&[
            "photocraft-0.5.0-linux-aarch64.AppImage",
            "photocraft-0.5.0-linux-aarch64.deb",
            "photocraft-0.5.0-linux-aarch64.rpm",
            "photocraft-0.5.0-linux-aarch64.pkg.tar.zst",
            "photocraft-0.5.0-linux-aarch64.flatpak",
            "photocraft-0.5.0-linux-aarch64.tar.gz",
        ]);
        for kind in [PackageKind::AppImage, PackageKind::Deb, PackageKind::Rpm, PackageKind::ArchPkg, PackageKind::Flatpak, PackageKind::TarGz] {
            assert_eq!(pick_asset(&arm_only_release, &["photocraft"], p_x64, &[kind]), None, "x86_64 must never match an aarch64 asset for {kind:?}");
        }
    }

    #[test]
    fn pick_asset_matches_full_parse_across_platforms_kinds_prereleases_and_ties() {
        let reference_pick = |rel: &Release, stems: &[&str], platform: Platform, kinds: &[PackageKind]| -> Option<(String, PackageKind)> {
            let parsed: Vec<(&Asset, AssetName)> = rel.assets.iter().filter_map(|a| parse_asset_name(&a.name, stems).map(|n| (a, n))).collect();
            for kind in kinds {
                for token in platform.tokens() {
                    if let Some((asset, _)) = parsed.iter().find(|(_, n)| n.kind == *kind && n.token == *token) {
                        return Some((asset.name.clone(), *kind));
                    }
                }
            }
            None
        };

        // Put fallback tokens, unsupported extensions (`.exe`), malformed/non-semver names, and
        // duplicate `(kind, token)` entries ahead of native assets to exercise ranking and ties.
        let mixed = release(&[
            "SHA256SUMS.txt",
            "photocraft-notaver-windows-x64.msi",
            "photocraft-0.2.0-rc.1-windows-x64.exe",
            "photocraft-0.2.0~rc.1-1-windows-x64-portable.zip",
            "photocraft-0.2.0-rc.1-windows-x86.msi",
            "photocraft-0.2.0~rc.1-1-windows-x64.msi",
            "PhotoCraft_0.2.0-rc.1_x64_en-US.msi",
            "photocraft-0.2.0-rc.1-macos-x86_64.dmg",
            "photocraft-0.2.0~rc.1-1-macos-universal.dmg",
            "photocraft-0.2.0-rc.1-macos-aarch64.dmg",
            "photocraft-0.2.0-rc.1-linux-x86_64.AppImage.zsync",
            "photocraft-0.2.0-rc.1-linux-x86_64.tar.gz",
            "photocraft-0.2.0~rc.1-1-linux-x86_64.AppImage",
            "photocraft-0.2.0-rc.1-linux-x86_64.AppImage",
            "photocraft-0.2.0-rc.1-linux-x86_64.deb",
            "photocraft-0.2.0-rc.1-linux-x86_64.rpm",
            "photocraft-0.2.0-rc.1-linux-x86_64.pkg.tar.zst",
            "photocraft-0.2.0-rc.1-linux-x86_64.flatpak",
            "photocraft-0.2.0-rc.1-freebsd-x86_64.tar.gz",
            "photocraft-0.2.0-rc.1-freebsd-x86_64.pkg",
            "photocraft-server-0.2.0-rc.1-linux-x86_64.tar.gz",
        ]);

        // Verify explicit ranking, tilde pre-release handling, `.exe` rejection, and tie-breaking.
        assert_eq!(
            pick_asset(&mixed, &["photocraft"], Platform { os: Os::Windows, arch: Arch::X64 }, &[PackageKind::Msi, PackageKind::PortableZip])
                .map(|(a, k)| (a.name.as_str(), k)),
            Some(("photocraft-0.2.0~rc.1-1-windows-x64.msi", PackageKind::Msi)),
            "first valid windows-x64 MSI wins over later Studio MSI, earlier x86 MSI, portable zip, and .exe"
        );
        assert_eq!(
            pick_asset(&mixed, &["photocraft"], Platform { os: Os::Linux, arch: Arch::X64 }, &[PackageKind::AppImage, PackageKind::TarGz])
                .map(|(a, k)| (a.name.as_str(), k)),
            Some(("photocraft-0.2.0~rc.1-1-linux-x86_64.AppImage", PackageKind::AppImage)),
            "first valid AppImage beats earlier tar.gz and later duplicate AppImage"
        );

        // Exhaustively check equivalence across every OS/Arch pair, default/download kinds, and reversed kinds.
        let all_os = [Os::Windows, Os::MacOs, Os::Linux, Os::FreeBsd];
        let all_arch = [Arch::X64, Arch::X86, Arch::Arm64, Arch::Riscv64];
        for os in all_os {
            for arch in all_arch {
                let platform = Platform { os, arch };
                let mut reversed_download = platform.download_kinds().to_vec();
                reversed_download.reverse();
                for kinds in [platform.default_kinds(), platform.download_kinds(), reversed_download.as_slice(), &[]] {
                    let actual = pick_asset(&mixed, &["photocraft"], platform, kinds).map(|(a, k)| (a.name.clone(), k));
                    let expected = reference_pick(&mixed, &["photocraft"], platform, kinds);
                    assert_eq!(actual, expected, "mismatch for {platform:?} with {kinds:?}");
                }
            }
        }

        // Empty stems never match.
        assert_eq!(pick_asset(&mixed, &[], Platform { os: Os::Linux, arch: Arch::X64 }, &[PackageKind::AppImage]), None);

        // Stem shadowing: when an earlier stem parses an asset with a non-matching token, a later
        // stem must not re-parse that same asset with a different token; when the earlier stem's
        // version is invalid, the later stem still matches.
        let shadowed = release(&["foo-1.0.0-a-b_2.0.0_x64.msi"]);
        let stems = ["foo", "foo-1.0.0-a-b"];
        let win_x64 = Platform { os: Os::Windows, arch: Arch::X64 };
        assert_eq!(reference_pick(&shadowed, &stems, win_x64, &[PackageKind::Msi]), None);
        assert_eq!(pick_asset(&shadowed, &stems, win_x64, &[PackageKind::Msi]), None);

        let not_shadowed = release(&["foo-1.x.0-a-b_2.0.0_x64.msi"]);
        let stems = ["foo", "foo-1.x.0-a-b"];
        assert_eq!(
            pick_asset(&not_shadowed, &stems, win_x64, &[PackageKind::Msi]).map(|(a, k)| (a.name.clone(), k)),
            reference_pick(&not_shadowed, &stems, win_x64, &[PackageKind::Msi])
        );
        assert_eq!(
            pick_asset(&not_shadowed, &stems, win_x64, &[PackageKind::Msi]).map(|(a, _)| a.name.as_str()),
            Some("foo-1.x.0-a-b_2.0.0_x64.msi")
        );
    }
}
