//! Whether an installed Linux app can move to the package format the person prefers.
//!
//! Updates keep the format a copy was installed with, so an app first installed as an AppImage
//! (its release had no Flatpak then) stays one. When the latest release offers the format chosen
//! under Settings > "Install new apps as", the launcher offers to switch: install the other
//! format, check it is there, then remove the old copy (`Command::SwitchFormat`). This module
//! only answers whether such a switch is on offer, and to which format; the UI and the backend
//! both ask it, so the menu never offers what the backend would refuse for these reasons.

use crate::platform::{Os, PackageKind, Platform, pick_asset};
use crate::release::Release;
use crate::status::{InstallSource, Installed};
use crate::{CraftApp, version};

/// The formats a copy can switch between: the two Linux formats the launcher installs and
/// removes itself, for the current user, without a system package manager.
pub const SWITCHABLE: [PackageKind; 2] = [PackageKind::Flatpak, PackageKind::AppImage];

/// A switch the launcher can offer: the copy is `from` now and would be `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatSwitch {
    pub from: PackageKind,
    pub to: PackageKind,
}

/// The format of `installed` when it is one a switch can leave: an AppImage, found as one or
/// recorded by the launcher at a `.AppImage` path, or a Flatpak installed from a downloaded
/// bundle. A Flatpak from a repository is that repository's to update or remove, and a system
/// package or a tarball is not switched.
pub fn switchable_from(installed: &Installed) -> Option<PackageKind> {
    let appimage_path = installed.location.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("AppImage"));
    match installed.source {
        // Found, not recorded: only one in the launcher's own folder (`~/Applications`) is the
        // launcher's to remove. One in `~/AppImages` or `~/.local/bin` is the person's own.
        InstallSource::AppImage if in_applications(&installed.location) => Some(PackageKind::AppImage),
        InstallSource::Launcher if appimage_path => Some(PackageKind::AppImage),
        InstallSource::Flatpak if !installed.externally_managed => Some(PackageKind::Flatpak),
        _ => None,
    }
}

/// Whether `location` is a file directly in a folder named `Applications`: the launcher's own
/// AppImage folder, `~/Applications`, as the backend's ownership check has it.
fn in_applications(location: &str) -> bool {
    let mut parts = location.rsplit('/');
    parts.next();
    parts.next() == Some("Applications")
}

/// The switch to offer for `installed`, when there is one: on Linux, the copy is in a format
/// [`switchable_from`] accepts, the first preferred format is the other switchable one, and
/// `release` has a package of it for `platform` that is not older than the installed copy.
pub fn format_switch(
    app: &CraftApp,
    installed: &Installed,
    release: &Release,
    platform: Platform,
    preferred: &[PackageKind],
) -> Option<FormatSwitch> {
    if platform.os != Os::Linux {
        return None;
    }
    let from = switchable_from(installed)?;
    let to = preferred.first().copied().filter(|to| *to != from && SWITCHABLE.contains(to) && app.installs(*to))?;
    if let (Some(have), Some(offered)) = (installed.version.as_ref(), release.version.as_ref())
        && version::is_newer(have, offered)
    {
        return None;
    }
    let stems: Vec<&str> = app.stems().collect();
    pick_asset(release, &stems, platform, &[to]).map(|_| FormatSwitch { from, to })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::Asset;
    use crate::{Arch, SUITE};

    const LINUX: Platform = Platform { os: Os::Linux, arch: Arch::X64 };

    fn release(version: &str, kinds: &[&str]) -> Release {
        let app = &SUITE[0];
        let assets = kinds
            .iter()
            .map(|ext| Asset { name: format!("{}-{version}-linux-x86_64.{ext}", app.id), url: String::new(), size: 1, sha256: None })
            .collect();
        Release { tag: format!("v{version}"), version: version::parse(version), prerelease: false, assets, ..Default::default() }
    }

    fn copy(source: InstallSource, location: &str, version: &str) -> Installed {
        Installed {
            version: version::parse(version),
            source,
            location: location.into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        }
    }

    #[test]
    fn an_appimage_is_offered_the_preferred_flatpak_once_a_release_has_one() {
        let app = &SUITE[0];
        let appimage = copy(InstallSource::Launcher, "/home/u/Applications/app-0.0.29-linux-x86_64.AppImage", "0.0.29");
        let flatpak = [PackageKind::Flatpak];
        // The release the copy came from had no Flatpak: nothing to switch to.
        assert_eq!(format_switch(app, &appimage, &release("0.0.29", &["AppImage", "deb"]), LINUX, &flatpak), None);
        // A later one has: the switch is offered, from the AppImage to the Flatpak.
        let offered = format_switch(app, &appimage, &release("0.0.30", &["AppImage", "flatpak"]), LINUX, &flatpak);
        assert_eq!(offered, Some(FormatSwitch { from: PackageKind::AppImage, to: PackageKind::Flatpak }));
        // And back again, for a Flatpak installed from a bundle when AppImage is preferred.
        let bundle = copy(InstallSource::Flatpak, "ai.storyteller.app", "0.0.30");
        let back = format_switch(app, &bundle, &release("0.0.30", &["AppImage", "flatpak"]), LINUX, &[PackageKind::AppImage]);
        assert_eq!(back, Some(FormatSwitch { from: PackageKind::Flatpak, to: PackageKind::AppImage }));
    }

    #[test]
    fn no_switch_is_offered_where_the_launcher_could_not_carry_it_out() {
        let app = &SUITE[0];
        let both = release("1.0.0", &["AppImage", "flatpak", "deb", "tar.gz"]);
        let appimage = copy(InstallSource::AppImage, "/home/u/Applications/app.AppImage", "1.0.0");
        // Already in the preferred format, or no preference this switch covers.
        assert_eq!(format_switch(app, &appimage, &both, LINUX, &[PackageKind::AppImage]), None);
        assert_eq!(format_switch(app, &appimage, &both, LINUX, &[PackageKind::Deb]), None);
        assert_eq!(format_switch(app, &appimage, &both, LINUX, &[]), None);
        // A repository's Flatpak, a system package and the launcher's tarball are not switched.
        let repo = Installed { externally_managed: true, ..copy(InstallSource::Flatpak, "ai.storyteller.app", "1.0.0") };
        assert_eq!(format_switch(app, &repo, &both, LINUX, &[PackageKind::AppImage]), None);
        assert_eq!(format_switch(app, &copy(InstallSource::Deb, "/usr/bin/app", "1.0.0"), &both, LINUX, &[PackageKind::Flatpak]), None);
        assert_eq!(
            format_switch(app, &copy(InstallSource::Launcher, "/data/apps/app/bin/app", "1.0.0"), &both, LINUX, &[PackageKind::Flatpak]),
            None
        );
        // An AppImage found elsewhere is the person's own, unless the launcher recorded it there.
        let theirs = copy(InstallSource::AppImage, "/home/u/AppImages/app.AppImage", "1.0.0");
        assert_eq!(format_switch(app, &theirs, &both, LINUX, &[PackageKind::Flatpak]), None);
        let recorded = copy(InstallSource::Launcher, "/data/my-apps/app-1.0.0-linux-x86_64.AppImage", "1.0.0");
        assert!(format_switch(app, &recorded, &both, LINUX, &[PackageKind::Flatpak]).is_some(), "a recorded copy in a chosen folder");
        // A release older than the copy would be a downgrade.
        let newer = copy(InstallSource::AppImage, "/home/u/Applications/app.AppImage", "1.1.0");
        assert_eq!(format_switch(app, &newer, &both, LINUX, &[PackageKind::Flatpak]), None);
        // Only on Linux.
        let windows = Platform { os: Os::Windows, arch: Arch::X64 };
        assert_eq!(format_switch(app, &appimage, &both, windows, &[PackageKind::Flatpak]), None);
    }
}
