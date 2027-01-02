//! [`Command::SwitchFormat`](artcraft_launcher_core::protocol::Command::SwitchFormat): moving an
//! installed Linux app from an AppImage to a Flatpak, or back, as one job.
//!
//! The order is what keeps the app usable: the new format is downloaded, checked against its
//! published checksum and installed first, then looked for, and only once it is there is the old
//! copy removed, through the same removal Uninstall uses (so only what the launcher owns goes,
//! with the menu entry it wrote). A new install that fails, or that can't be found afterwards,
//! leaves the old copy as it was. Settings are not moved: a Flatpak keeps its own under
//! `~/.var/app/<id>`, and the text says so instead of claiming they came along.

use artcraft_launcher_core::PackageKind;
use artcraft_launcher_core::protocol::{CANCELLED, INSTALL_CANCELLED, is_paused};

/// The three steps of a switch, in the order [`carry_out`] takes them.
pub(crate) trait Steps {
    /// Downloads, checks and installs the new format.
    fn install(&mut self) -> Result<(), String>;
    /// Whether the new format is there now.
    fn confirm(&mut self) -> bool;
    /// Removes the old copy, the way Uninstall does.
    fn remove_old(&mut self) -> Result<(), String>;
}

/// What [`carry_out`] says about the app.
pub(crate) struct Names<'a> {
    pub app: &'a str,
    pub from: PackageKind,
    pub to: PackageKind,
    /// How to remove the old copy by hand when the switch couldn't.
    pub leftover: &'a str,
}

/// Where a step stopped the switch.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// Nothing was changed: the new install failed or wasn't found, and the old copy was not
    /// touched. The text says so.
    Kept(String),
    /// The new copy is installed, but the old one couldn't be removed: both are there.
    Both(String),
}

/// Takes the steps of a switch, stopping at the first that fails: the old copy is removed only
/// after the new one installed and was found. A pause or a dismissed password prompt ends the
/// job with the plain marker the UI reads (`protocol::is_paused`, `CANCELLED`), as an install does.
pub(crate) fn carry_out(names: &Names<'_>, steps: &mut dyn Steps) -> Result<(), Stopped> {
    let Names { app, from, to, leftover } = names;
    let (from, to) = (from.label(), to.label());
    if let Err(error) = steps.install() {
        if is_paused(&error) || error == CANCELLED || error == INSTALL_CANCELLED {
            return Err(Stopped::Kept(error));
        }
        return Err(Stopped::Kept(format!("Couldn't install the {to} of {app}: {error}. The {from} is still installed and was not changed.")));
    }
    if !steps.confirm() {
        return Err(Stopped::Kept(format!("The {to} of {app} wasn't found after it was installed, so the {from} was kept.")));
    }
    steps.remove_old().map_err(|error| {
        Stopped::Both(format!(
            "{app} is now installed as a {to}, but the old {from} couldn't be removed ({error}), so both are installed. {leftover}"
        ))
    })
}

/// What a finished switch tells the person: the new format, and where the app's settings live
/// from now on. A Flatpak keeps them under `~/.var/app/<flatpak>`; nothing was carried over.
pub(crate) fn finished_text(app: &str, to: PackageKind, flatpak: &str) -> String {
    match to {
        PackageKind::Flatpak => format!(
            "{app} is now installed as a Flatpak, and the AppImage was removed. As a Flatpak it keeps its settings in ~/.var/app/{flatpak}, so settings the AppImage saved in your home folder weren't carried over; they are still there."
        ),
        _ => format!(
            "{app} is now installed as an AppImage, and the Flatpak was removed. Settings the Flatpak saved stay in ~/.var/app/{flatpak} and weren't carried over; the AppImage keeps its settings in your home folder."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A switch whose steps answer as told, recording which ran.
    #[derive(Default)]
    struct Fake {
        install: Option<String>,
        found: bool,
        remove: Option<String>,
        ran: Vec<&'static str>,
    }

    impl Steps for Fake {
        fn install(&mut self) -> Result<(), String> {
            self.ran.push("install");
            self.install.clone().map_or(Ok(()), Err)
        }
        fn confirm(&mut self) -> bool {
            self.ran.push("confirm");
            self.found
        }
        fn remove_old(&mut self) -> Result<(), String> {
            self.ran.push("remove");
            self.remove.clone().map_or(Ok(()), Err)
        }
    }

    const NAMES: Names<'static> =
        Names { app: "NoteCraft", from: PackageKind::AppImage, to: PackageKind::Flatpak, leftover: "Uninstall removes it." };

    #[test]
    fn the_old_copy_is_removed_only_after_the_new_one_is_installed_and_found() {
        let mut ok = Fake { found: true, ..Fake::default() };
        assert_eq!(carry_out(&NAMES, &mut ok), Ok(()));
        assert_eq!(ok.ran, ["install", "confirm", "remove"]);

        let mut failed = Fake { install: Some("the checksum didn't match".into()), found: true, ..Fake::default() };
        let Err(Stopped::Kept(text)) = carry_out(&NAMES, &mut failed) else { panic!("a failed install keeps the old copy") };
        assert_eq!(failed.ran, ["install"], "nothing is removed after a failed install");
        assert!(text.contains("the checksum didn't match") && text.contains("AppImage is still installed"), "{text}");

        let mut missing = Fake::default();
        assert!(matches!(carry_out(&NAMES, &mut missing), Err(Stopped::Kept(_))));
        assert_eq!(missing.ran, ["install", "confirm"], "nothing is removed when the new copy isn't found");
    }

    #[test]
    fn a_pause_or_a_dismissed_prompt_keeps_its_marker() {
        for marker in [artcraft_launcher_core::protocol::PAUSED, CANCELLED, INSTALL_CANCELLED] {
            let mut fake = Fake { install: Some(marker.into()), ..Fake::default() };
            assert_eq!(carry_out(&NAMES, &mut fake), Err(Stopped::Kept(marker.into())));
        }
    }

    #[test]
    fn a_failed_removal_says_both_copies_are_there_and_how_to_remove_the_old_one() {
        let mut fake = Fake { found: true, remove: Some("it is running".into()), ..Fake::default() };
        let Err(Stopped::Both(text)) = carry_out(&NAMES, &mut fake) else { panic!("the new copy is in place") };
        assert!(text.contains("it is running") && text.contains(NAMES.leftover), "{text}");
    }
}
