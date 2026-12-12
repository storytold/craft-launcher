use std::path::Path;

use super::*;

#[test]
fn the_command_line_is_the_single_app_route_with_the_same_parts() {
    let dir = tempfile::tempdir().unwrap();
    let msi = dir.path().join("cad craft.msi");
    std::fs::write(&msi, b"x").unwrap();
    let resolved = crate::install::msi_path(&msi).unwrap();
    let (package, log) = (resolved.display().to_string(), resolved.with_extension("log").display().to_string());
    let folder = Path::new(r"C:\Program Files\ArtCraft\CADCraft");

    let all_users = line(&msi, Some(folder), Some(MsiScope::PerMachine), Ui::Progress).unwrap();
    assert_eq!(all_users, format!("/i \"{package}\" /passive /norestart /l*v \"{log}\" INSTALLFOLDER=\"{}\" ALLUSERS=1", folder.display()));
    // No folder and no scope: only the package and the log.
    assert_eq!(line(&msi, None, None, Ui::Progress).unwrap(), format!("/i \"{package}\" /passive /norestart /l*v \"{log}\""));
    // The same package, as the single-app route builds it.
    let single = crate::install::msi_command(Path::new("msiexec.exe"), &msi).unwrap();
    let args: Vec<String> = single.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(args, ["/i", &package, "/passive", "/norestart", "/l*v", &log]);
}

#[test]
fn a_path_that_could_break_out_of_the_quotes_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let msi = dir.path().join("a.msi");
    std::fs::write(&msi, b"x").unwrap();
    for folder in ["C:\\a\"b", "C:\\a\nb"] {
        assert!(line(&msi, Some(Path::new(folder)), Some(MsiScope::PerMachine), Ui::Background).is_err(), "{folder:?}");
    }
}

/// The checked package stays exactly as checked until its installer runs (CWE-367): the elevated
/// session's prompt names the launcher, not the package's publisher, so a swapped file would go
/// unnoticed.
#[cfg(windows)]
mod holding {
    use super::*;

    fn package(dir: &Path) -> (std::path::PathBuf, String) {
        let msi = dir.join("app.msi");
        std::fs::write(&msi, b"the checked package").unwrap();
        let sha = crate::http::sha256_file(&msi).unwrap();
        (msi, sha)
    }

    #[test]
    fn a_held_package_cannot_be_changed_moved_or_deleted_but_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let (msi, sha) = package(dir.path());
        let held = hold(&msi, &sha.to_uppercase()).unwrap();
        assert!(std::fs::OpenOptions::new().write(true).open(&msi).is_err(), "written while held");
        assert!(std::fs::rename(&msi, dir.path().join("moved.msi")).is_err(), "moved while held");
        assert!(std::fs::remove_file(&msi).is_err(), "deleted while held");
        // msiexec opens the package to read it, sharing only reading.
        {
            use std::os::windows::fs::OpenOptionsExt;
            assert!(std::fs::File::options().read(true).share_mode(0x1).open(&msi).is_ok(), "msiexec could not read it");
        }
        drop(held);
        assert!(std::fs::rename(&msi, dir.path().join("moved.msi")).is_ok());
    }

    #[test]
    fn a_package_that_changed_after_its_check_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (msi, sha) = package(dir.path());
        std::fs::write(&msi, b"something else").unwrap();
        let error = hold(&msi, &sha).err().unwrap();
        assert!(error.contains("changed after it was checked"), "{error}");
    }

    #[test]
    fn a_link_is_not_held_because_it_can_be_pointed_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let (msi, sha) = package(dir.path());
        let link = dir.path().join("link.msi");
        // Creating a link needs Developer Mode or an elevated account.
        if std::os::windows::fs::symlink_file(&msi, &link).is_err() {
            return;
        }
        let error = hold(&link, &sha).err().unwrap();
        assert!(error.contains("is a link"), "{error}");
        assert!(hold(&msi, &sha).is_ok());
    }
}
