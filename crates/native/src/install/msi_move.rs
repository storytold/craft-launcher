//! Moving a Windows Installer copy that is installed for this account only (Settings > Storage,
//! Move).
//!
//! Windows Installer cannot move an installed product: its folder is fixed when it goes in. So
//! the move is the installed version's own package, removed and then installed again with another
//! `INSTALLFOLDER`, in the same per-user context.
//!
//! Invariants (do not "simplify" these away):
//! - The package is downloaded and checked against its release checksum before anything is
//!   removed. Without it nothing changes.
//! - The download and the wait for the installer queue can take minutes. So what was checked when
//!   the move was prepared is checked again inside the queue turn, right before the removal
//!   ([`Steps::check`], [`still`]): the same registration, for this account, at the same version
//!   and place, the app not running, the new folder still free, the old one still a folder the
//!   package can go back into.
//! - "Moved" is said only once Windows itself lists that version for this account in the new
//!   folder ([`Steps::confirm`], [`arrived`]). An install that ends well but lands elsewhere, or
//!   that Windows does not list, is a failure that says where the app is.
//! - Remove, install and put-back run in ONE turn of the installer queue ([`run`]): once the copy
//!   is removed, nothing waiting in the queue and no cancel can stop the install or the put-back.
//! - An install that fails puts the same package back in the old folder, and "put back" is said
//!   on the same proof as "moved": Windows lists that version for this account in the old folder
//!   ([`Steps::confirm_back`]). The installer ending well is not that proof.
//! - A removal that fails is "nothing was changed" on that same proof only. Windows Installer can
//!   fail part way with its rollback switched off, and then the message says the app needs a look.
//! - This is NOT copy-first, unlike a file move (`crate::relocate`): Windows Installer has no
//!   second copy to keep. If the launcher or the PC stops between the removal and the install,
//!   no app is installed until the person installs it again. The messages never claim otherwise.
//! - The new folder is one this move creates: `<picked>\<App name>` must not exist yet, and must
//!   not be inside the app's own folder ([`destination`]).
//! - Per-user copies only, through `msiexec` called directly as the current user: no elevation
//!   and no script interpreter (craft-launcher#974). A copy for all users is refused before this.
//! - "Per-user" is Windows Installer's own answer (`MsiInstall::confirmed`), asked again before
//!   the removal and at each confirmation. A context read only from the uninstall record's hive,
//!   after Windows Installer gave none or two, refuses the move.

#![cfg_attr(not(windows), allow(dead_code))]

/// The three Windows Installer steps of a move, and the names the messages use.
pub(super) struct Steps<'a> {
    pub app: &'a str,
    /// The folder the app is in now, and the one it moves to, as the person reads them.
    pub from: &'a str,
    pub to: &'a str,
    /// Whether everything the move was prepared on still holds. Its error is a whole sentence.
    pub check: &'a mut dyn FnMut() -> Result<(), String>,
    /// Whether the app is where the move meant to put it. Its error is a whole sentence.
    pub confirm: &'a mut dyn FnMut() -> Result<(), String>,
    pub remove: &'a mut dyn FnMut() -> Result<(), String>,
    pub install_new: &'a mut dyn FnMut() -> Result<(), String>,
    pub put_back: &'a mut dyn FnMut() -> Result<(), String>,
    /// Whether the app is where it was before: asked after a put-back, and after a removal that
    /// failed. Its error is a whole sentence.
    pub confirm_back: &'a mut dyn FnMut() -> Result<(), String>,
}

/// Checks again, removes the installed copy, installs the package in the new folder and confirms
/// it is there, or puts it back in the old folder if that install does not finish, one step
/// after another.
pub(super) fn run(steps: Steps<'_>) -> Result<(), String> {
    let Steps { app, from, to, check, confirm, remove, install_new, put_back, confirm_back } = steps;
    check().map_err(|why| format!("{why} Nothing was changed."))?;
    if let Err(why) = remove() {
        // A removal can fail part way (Windows Installer's rollback can be switched off), so
        // "nothing was changed" is said only when Windows still lists the app as it was.
        return Err(match confirm_back() {
            Ok(()) => format!("{app} couldn't be removed from {from} ({why}), so nothing was changed."),
            Err(_) => format!(
                "{app} couldn't be removed from {from} ({why}), and Windows no longer lists it there as it was. Open {app} to check it, and install it again from the launcher if it does not start."
            ),
        });
    }
    let why = match install_new() {
        // Not put back: the installer finished, so the app is installed. Where is in the error.
        Ok(()) => return confirm(),
        Err(why) => why,
    };
    Err(match put_back().map(|()| confirm_back()) {
        Ok(Ok(())) => format!("{app} couldn't be installed in {to} ({why}). It was put back in {from}."),
        // The installer finished, so the app is installed. Where is in `unconfirmed`.
        Ok(Err(unconfirmed)) => format!("{app} couldn't be installed in {to} ({why}). {unconfirmed}"),
        Err(again) => {
            format!(
                "{app} couldn't be installed in {to} ({why}), and putting it back in {from} failed too ({again}). Install {app} again from the launcher."
            )
        }
    })
}

/// The folder a moved copy goes in: `<picked>\<App name>`, as a custom install folder is laid
/// out. `from` is the folder the app is in now. The folder must be new: an installer writing into
/// a folder that is already there would mix the app with files that are not its own, and removing
/// the app later could take them.
/// Windows only, as Windows Installer is: the path rules it uses (`portable`) are too.
#[cfg(windows)]
pub(crate) fn destination(app_name: &str, from: &std::path::Path, picked: &std::path::Path) -> Result<std::path::PathBuf, String> {
    use crate::portable::{resolve_missing, same_windows_path, validate_directory};
    use std::path::Path;
    validate_directory(picked)?;
    if !picked.is_dir() {
        return Err(format!("{} isn't a folder.", picked.display()));
    }
    let to = resolve_missing(picked)?.join(app_name);
    // Windows Installer does not take the `\\?\` form that resolving a path gives.
    #[cfg(windows)]
    let to = dunce::simplified(&to).to_path_buf();
    if same_windows_path(&to, from) {
        return Err("The app is already in that folder.".into());
    }
    let holds = |outer: &Path, inner: &Path| inner.ancestors().any(|ancestor| same_windows_path(ancestor, outer));
    if holds(from, &to) || holds(&to, from) {
        return Err("Choose a folder outside the app's own folder.".into());
    }
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(format!("{} already exists. Choose another folder, or remove it first.", to.display()));
    }
    // The folder goes on the installer's command line: refuse what cannot be written there.
    super::msi_folder_argument(&to)?;
    Ok(to)
}

#[cfg(windows)]
type Registration = crate::detect::windows::MsiInstall;

/// Before anything is removed: `now`, Windows' record of the product at this moment, is still
/// the copy the move was prepared for (`before`). `None` means the product is not listed.
#[cfg(windows)]
pub(super) fn still(app_name: &str, before: &Registration, now: Option<&Registration>) -> Result<(), String> {
    use crate::portable::same_windows_path;
    let changed = |what: &str| Err(format!("{app_name} {what} while the move was getting ready."));
    let Some(now) = now else { return changed("was removed or updated") };
    // The record's hive alone is not proof of whose copy this is: Windows Installer must say so.
    if !now.confirmed {
        return changed("could no longer be confirmed as installed for your account only");
    }
    if now.scope != super::MsiScope::PerUser {
        return changed("became an install for all users");
    }
    if now.version != before.version {
        return changed("was updated");
    }
    match (&before.exe, &now.exe) {
        (Some(before), Some(now)) if same_windows_path(before, now) => Ok(()),
        _ => changed("was moved"),
    }
}

/// After the install: Windows lists the same version of the product (`now`), for this account,
/// with its program in the new folder `to`. Anything else is an error that says where the app is,
/// or that Windows does not say.
#[cfg(windows)]
pub(super) fn arrived(app_name: &str, before: &Registration, now: Option<&Registration>, to: &std::path::Path) -> Result<(), String> {
    use crate::portable::same_windows_path;
    let place = to.display();
    let Some(now) = now else {
        return Err(format!(
            "The installer finished, but Windows doesn't list {app_name} as installed. It may not be in {place}. Install {app_name} again from the launcher."
        ));
    };
    let folder = now.exe.as_deref().and_then(std::path::Path::parent);
    let Some(folder) = folder else {
        return Err(format!("{app_name} was installed again, but Windows doesn't say where, so it may not be in {place}. Check that it opens."));
    };
    if !folder.ancestors().any(|ancestor| same_windows_path(ancestor, to)) {
        return Err(format!(
            "{app_name} was installed again, but Windows put it in {} and not in {place}. It is installed and works from there.",
            folder.display()
        ));
    }
    if !now.confirmed || now.scope != super::MsiScope::PerUser || now.version != before.version {
        return Err(format!("{app_name} is in {place}, but not as the same version for your account only. Check it in the launcher."));
    }
    Ok(())
}

/// With [`arrived`]: the program Windows lists (`now`) is a file on the disk. The listing alone
/// does not show that, since a removal that stops part way can leave the listing with the files
/// gone.
#[cfg(windows)]
pub(super) fn program_there(app_name: &str, now: Option<&Registration>) -> Result<(), String> {
    match now.and_then(|now| now.exe.as_deref()) {
        Some(exe) if exe.is_file() => Ok(()),
        _ => Err(format!("Windows lists {app_name}, but its program is not on the disk. Install {app_name} again from the launcher.")),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Runs a move whose steps answer `remove`, `new` and `back`, and returns its result with the
    /// steps that ran, in order. The checks before and after pass.
    fn moved(remove: Result<(), &str>, new: Result<(), &str>, back: Result<(), &str>) -> (Result<(), String>, Vec<&'static str>) {
        checked(Ok(()), remove, new, back, Ok(()))
    }

    /// [`moved`], with the answers of the check before the removal and the one after the install.
    fn checked(
        check: Result<(), &str>,
        remove: Result<(), &str>,
        new: Result<(), &str>,
        back: Result<(), &str>,
        confirm: Result<(), &str>,
    ) -> (Result<(), String>, Vec<&'static str>) {
        stepped(check, remove, new, back, confirm, Ok(()))
    }

    /// [`checked`], with the answer of the check after a put-back.
    fn stepped(
        check: Result<(), &str>,
        remove: Result<(), &str>,
        new: Result<(), &str>,
        back: Result<(), &str>,
        confirm: Result<(), &str>,
        confirm_back: Result<(), &str>,
    ) -> (Result<(), String>, Vec<&'static str>) {
        let ran = RefCell::new(Vec::new());
        let result = {
            let step = |name: &'static str, answer: Result<(), &str>| {
                ran.borrow_mut().push(name);
                answer.map_err(str::to_string)
            };
            run(Steps {
                app: "FilmCraft",
                from: r"C:\Old\FilmCraft",
                to: r"D:\Apps\FilmCraft",
                check: &mut || step("check", check),
                confirm: &mut || step("confirm", confirm),
                remove: &mut || step("remove", remove),
                install_new: &mut || step("install", new),
                put_back: &mut || step("put back", back),
                confirm_back: &mut || step("confirm back", confirm_back),
            })
        };
        (result, ran.into_inner())
    }

    #[test]
    fn a_move_removes_then_installs_and_puts_nothing_back() {
        assert_eq!(moved(Ok(()), Ok(()), Err("must not run")), (Ok(()), vec!["check", "remove", "install", "confirm"]));
    }

    #[test]
    fn a_change_since_the_move_was_prepared_stops_it_before_the_removal() {
        let (result, ran) = checked(Err("FilmCraft was updated while the move was getting ready."), Ok(()), Ok(()), Ok(()), Ok(()));
        assert_eq!(ran, ["check"], "nothing is removed on a check that is out of date");
        let error = result.unwrap_err();
        assert!(error.contains("was updated") && error.contains("Nothing was changed"), "{error}");
    }

    #[test]
    fn an_install_that_cannot_be_confirmed_in_the_new_folder_is_not_a_move() {
        let elsewhere = "FilmCraft was installed again, but Windows put it in C:/Default and not in D:/Apps/FilmCraft.";
        let (result, ran) = checked(Ok(()), Ok(()), Ok(()), Err("must not run"), Err(elsewhere));
        assert_eq!(ran, ["check", "remove", "install", "confirm"], "a finished install is not undone");
        assert_eq!(result, Err(elsewhere.to_string()));
    }

    #[test]
    fn a_removal_that_fails_changes_nothing() {
        let (result, ran) = moved(Err("cancelled"), Ok(()), Ok(()));
        assert_eq!(ran, ["check", "remove", "confirm back"], "nothing is installed over a copy that is still there");
        let error = result.unwrap_err();
        assert!(error.contains("cancelled") && error.contains("nothing was changed"), "{error}");
    }

    #[test]
    fn a_removal_that_fails_part_way_is_not_called_unchanged() {
        let gone = "Windows doesn't list FilmCraft.";
        let (result, ran) = stepped(Ok(()), Err("error 1603"), Err("must not run"), Err("must not run"), Err("must not run"), Err(gone));
        assert_eq!(ran, ["check", "remove", "confirm back"], "nothing is installed after a removal that did not finish");
        let error = result.unwrap_err();
        assert!(error.contains("error 1603") && error.contains("no longer lists") && !error.contains("nothing was changed"), "{error}");
    }

    #[test]
    fn an_install_that_fails_puts_the_app_back_in_its_old_folder() {
        let (result, ran) = moved(Ok(()), Err("error 1603"), Ok(()));
        assert_eq!(ran, ["check", "remove", "install", "put back", "confirm back"], "an install that failed is not confirmed");
        let error = result.unwrap_err();
        assert!(error.contains("error 1603") && error.contains(r"put back in C:\Old\FilmCraft"), "{error}");
    }

    #[test]
    fn a_put_back_windows_does_not_list_in_the_old_folder_is_not_called_put_back() {
        let elsewhere = "FilmCraft was installed again, but Windows put it in C:/Default and not in C:/Old/FilmCraft.";
        let (result, ran) = stepped(Ok(()), Ok(()), Err("error 1603"), Ok(()), Err("must not run"), Err(elsewhere));
        assert_eq!(ran, ["check", "remove", "install", "put back", "confirm back"]);
        let error = result.unwrap_err();
        assert!(error.contains("error 1603") && error.contains(elsewhere) && !error.contains("was put back"), "{error}");
    }

    #[test]
    fn a_put_back_that_fails_too_says_the_app_is_gone() {
        let (result, ran) = moved(Ok(()), Err("error 1603"), Err("disk full"));
        assert_eq!(ran, ["check", "remove", "install", "put back"], "an install that failed is not confirmed");
        let error = result.unwrap_err();
        assert!(error.contains("error 1603") && error.contains("disk full") && error.contains("Install FilmCraft again"), "{error}");
        assert!(!error.contains("was put back"), "{error}");
    }

    #[cfg(windows)]
    fn registration(version: &str, scope: crate::install::MsiScope, exe: Option<&str>) -> Registration {
        Registration {
            product_code: "{11111111-2222-3333-4444-555555555555}".into(),
            version: artcraft_launcher_core::version::parse(version),
            exe: exe.map(std::path::PathBuf::from),
            scope,
            confirmed: true,
        }
    }

    /// A registration whose context Windows Installer did not confirm: per-user by its uninstall
    /// record's hive only.
    #[cfg(windows)]
    fn unconfirmed(version: &str, exe: &str) -> Registration {
        Registration { confirmed: false, ..registration(version, crate::install::MsiScope::PerUser, Some(exe)) }
    }

    #[cfg(windows)]
    #[test]
    fn the_removal_goes_ahead_only_on_the_registration_the_move_was_prepared_for() {
        use crate::install::MsiScope::{PerMachine, PerUser};
        let old = r"C:\Old\FilmCraft\filmcraft.exe";
        let before = registration("0.24.0", PerUser, Some(old));
        assert_eq!(still("FilmCraft", &before, Some(&before)), Ok(()));
        assert_eq!(still("FilmCraft", &before, Some(&registration("0.24.0", PerUser, Some(r"c:\old\filmcraft\FilmCraft.exe")))), Ok(()));

        let refused = |now: Option<Registration>| still("FilmCraft", &before, now.as_ref()).unwrap_err();
        assert!(refused(None).contains("removed or updated"));
        assert!(refused(Some(registration("0.25.0", PerUser, Some(old)))).contains("updated"));
        assert!(refused(Some(registration("0.24.0", PerMachine, Some(old)))).contains("all users"));
        assert!(refused(Some(unconfirmed("0.24.0", old))).contains("confirmed"), "the record's hive alone removes nothing");
        assert!(refused(Some(registration("0.24.0", PerUser, Some(r"D:\Else\filmcraft.exe")))).contains("moved"));
        assert!(refused(Some(registration("0.24.0", PerUser, None))).contains("moved"), "a place Windows no longer gives is not the same place");
    }

    #[cfg(windows)]
    #[test]
    fn a_listing_whose_program_is_gone_confirms_nothing() {
        use crate::install::MsiScope::PerUser;
        let folder = tempfile::tempdir().unwrap();
        let exe = folder.path().join("filmcraft.exe");
        let listed = registration("0.24.0", PerUser, exe.to_str());
        assert!(program_there("FilmCraft", Some(&listed)).is_err(), "listed, with no file behind it");
        std::fs::write(&exe, b"program").unwrap();
        assert_eq!(program_there("FilmCraft", Some(&listed)), Ok(()));
        assert!(program_there("FilmCraft", None).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_move_is_confirmed_only_by_the_same_version_listed_in_the_new_folder() {
        use crate::install::MsiScope::{PerMachine, PerUser};
        use std::path::Path;
        let before = registration("0.24.0", PerUser, Some(r"C:\Old\FilmCraft\filmcraft.exe"));
        let to = Path::new(r"D:\Apps\FilmCraft");
        let landed = |now: Option<Registration>| arrived("FilmCraft", &before, now.as_ref(), to);
        assert_eq!(landed(Some(registration("0.24.0", PerUser, Some(r"D:\Apps\FilmCraft\filmcraft.exe")))), Ok(()));
        assert_eq!(
            landed(Some(registration("0.24.0", PerUser, Some(r"d:\apps\filmcraft\bin\filmcraft.exe")))),
            Ok(()),
            "in a folder of its own inside"
        );

        // The installer finished, and still the app is not where the move meant to put it.
        let elsewhere = landed(Some(registration("0.24.0", PerUser, Some(r"C:\Users\ana\AppData\Local\FilmCraft\filmcraft.exe")))).unwrap_err();
        assert!(elsewhere.contains(r"AppData\Local\FilmCraft") && elsewhere.contains("not in"), "{elsewhere}");
        assert!(
            landed(Some(registration("0.24.0", PerUser, Some(r"D:\Apps\FilmCraft-old\filmcraft.exe")))).is_err(),
            "a folder that only starts the same"
        );
        assert!(landed(None).unwrap_err().contains("doesn't list"));
        assert!(landed(Some(registration("0.24.0", PerUser, None))).unwrap_err().contains("doesn't say where"));
        assert!(landed(Some(registration("0.25.0", PerUser, Some(r"D:\Apps\FilmCraft\filmcraft.exe")))).is_err(), "another version");
        assert!(landed(Some(registration("0.24.0", PerMachine, Some(r"D:\Apps\FilmCraft\filmcraft.exe")))).is_err(), "for all users");
        assert!(landed(Some(unconfirmed("0.24.0", r"D:\Apps\FilmCraft\filmcraft.exe"))).is_err(), "per-user by the record's hive only");
    }

    #[cfg(windows)]
    #[test]
    fn the_new_folder_is_a_new_folder_named_after_the_app_outside_the_old_one() {
        use std::path::Path;
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let (old, picked) = (base.join("Old").join("FilmCraft"), base.join("Big disk"));
        std::fs::create_dir_all(old.join("data")).unwrap();
        std::fs::create_dir_all(&picked).unwrap();

        let to = destination("FilmCraft", &old, &picked).unwrap();
        assert!(to.ends_with(Path::new("Big disk").join("FilmCraft")) && !to.exists());
        assert!(!to.to_string_lossy().starts_with(r"\\?\"), "the installer cannot read {}", to.display());

        // Where it already is, inside itself, and a folder that is not there.
        assert!(destination("FilmCraft", &old, &base.join("Old")).unwrap_err().contains("already in that folder"));
        assert!(destination("FilmCraft", &old, &old.join("data")).unwrap_err().contains("outside"));
        assert!(destination("FilmCraft", &old, &picked.join("missing")).is_err());
        assert!(destination("FilmCraft", &old, Path::new("relative")).is_err());

        // Their own folder of the same name is never written into.
        std::fs::create_dir_all(picked.join("FilmCraft")).unwrap();
        std::fs::write(picked.join("FilmCraft").join("notes.txt"), b"theirs").unwrap();
        assert!(destination("FilmCraft", &old, &picked).unwrap_err().contains("already exists"));
    }
}
