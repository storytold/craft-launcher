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
//! - Remove, install and put-back run in ONE turn of the installer queue ([`run`]): once the copy
//!   is removed, nothing waiting in the queue and no cancel can stop the install or the put-back.
//! - An install that fails puts the same package back in the old folder.
//! - This is NOT copy-first, unlike a file move (`crate::relocate`): Windows Installer has no
//!   second copy to keep. If the launcher or the PC stops between the removal and the install,
//!   no app is installed until the person installs it again. The messages never claim otherwise.
//! - The new folder is one this move creates: `<picked>\<App name>` must not exist yet, and must
//!   not be inside the app's own folder ([`destination`]).
//! - Per-user copies only, through `msiexec` called directly as the current user: no elevation
//!   and no script interpreter (craft-launcher#974). A copy for all users is refused before this.

#![cfg_attr(not(windows), allow(dead_code))]

/// The three Windows Installer steps of a move, and the names the messages use.
pub(super) struct Steps<'a> {
    pub app: &'a str,
    /// The folder the app is in now, and the one it moves to, as the person reads them.
    pub from: &'a str,
    pub to: &'a str,
    pub remove: &'a mut dyn FnMut() -> Result<(), String>,
    pub install_new: &'a mut dyn FnMut() -> Result<(), String>,
    pub put_back: &'a mut dyn FnMut() -> Result<(), String>,
}

/// Removes the installed copy, installs the package in the new folder, and puts it back in the old
/// folder if that install does not finish, one step after another.
pub(super) fn run(steps: Steps<'_>) -> Result<(), String> {
    let Steps { app, from, to, remove, install_new, put_back } = steps;
    remove().map_err(|why| format!("{app} couldn't be removed from {from} ({why}), so nothing was changed."))?;
    let why = match install_new() {
        Ok(()) => return Ok(()),
        Err(why) => why,
    };
    Err(match put_back() {
        Ok(()) => format!("{app} couldn't be installed in {to} ({why}). It was put back in {from}."),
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Runs a move whose steps answer `remove`, `new` and `back`, and returns its result with the
    /// steps that ran, in order.
    fn moved(remove: Result<(), &str>, new: Result<(), &str>, back: Result<(), &str>) -> (Result<(), String>, Vec<&'static str>) {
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
                remove: &mut || step("remove", remove),
                install_new: &mut || step("install", new),
                put_back: &mut || step("put back", back),
            })
        };
        (result, ran.into_inner())
    }

    #[test]
    fn a_move_removes_then_installs_and_puts_nothing_back() {
        assert_eq!(moved(Ok(()), Ok(()), Err("must not run")), (Ok(()), vec!["remove", "install"]));
    }

    #[test]
    fn a_removal_that_fails_changes_nothing() {
        let (result, ran) = moved(Err("cancelled"), Ok(()), Ok(()));
        assert_eq!(ran, ["remove"], "nothing is installed over a copy that is still there");
        let error = result.unwrap_err();
        assert!(error.contains("cancelled") && error.contains("nothing was changed"), "{error}");
    }

    #[test]
    fn an_install_that_fails_puts_the_app_back_in_its_old_folder() {
        let (result, ran) = moved(Ok(()), Err("error 1603"), Ok(()));
        assert_eq!(ran, ["remove", "install", "put back"]);
        let error = result.unwrap_err();
        assert!(error.contains("error 1603") && error.contains(r"put back in C:\Old\FilmCraft"), "{error}");
    }

    #[test]
    fn a_put_back_that_fails_too_says_the_app_is_gone() {
        let (result, ran) = moved(Ok(()), Err("error 1603"), Err("disk full"));
        assert_eq!(ran, ["remove", "install", "put back"]);
        let error = result.unwrap_err();
        assert!(error.contains("error 1603") && error.contains("disk full") && error.contains("Install FilmCraft again"), "{error}");
        assert!(!error.contains("was put back"), "{error}");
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
