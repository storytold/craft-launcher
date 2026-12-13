//! Tests for the shortcut icon rules. What a link opens and what a new icon keeps are tested
//! in `shortcut_lnk`; here it is which shortcuts are changed, and what Reset puts back.
use super::*;

#[test]
fn desktop_icon_is_set_replaced_and_removed_in_its_group_only() {
    let entry = "[Desktop Entry]\nName=PhotoCraft\nIcon=ai.storyteller.photocraft\nExec=p\n[Desktop Action new]\nIcon=other\n";
    let custom = with_desktop_icon(entry, Some("/home/ana/.config/icon.png"));
    assert_eq!(desktop_icon(&custom), Some("/home/ana/.config/icon.png"));
    assert!(custom.ends_with("[Desktop Action new]\nIcon=other\n"), "{custom}");
    assert_eq!(with_desktop_icon(&custom, Some("ai.storyteller.photocraft")), entry, "restoring gives the first text back");

    let bare = "[Desktop Entry]\nName=WordCraft\nExec=w\n";
    let added = with_desktop_icon(bare, Some("/i.png"));
    assert_eq!(desktop_icon(&added), Some("/i.png"));
    assert_eq!(with_desktop_icon(&added, None), bare);
    let grouped = with_desktop_icon("[Desktop Entry]\nExec=w\n[Other]\nA=b\n", Some("/i.png"));
    assert_eq!(grouped, "[Desktop Entry]\nExec=w\nIcon=/i.png\n[Other]\nA=b\n");
}

#[test]
fn finds_named_files_to_the_given_depth() {
    let root = tempfile::tempdir().unwrap();
    let deep = root.path().join("ArtCraft").join("More");
    std::fs::create_dir_all(&deep).unwrap();
    for file in [root.path().join("photocraft.LNK"), root.path().join("ArtCraft").join("PhotoCraft.lnk"), deep.join("PhotoCraft.lnk")] {
        std::fs::write(file, b"x").unwrap();
    }
    std::fs::create_dir(root.path().join("Other.lnk")).unwrap();
    let count = |depth| {
        let mut found = Vec::new();
        find_named(root.path(), "PhotoCraft.lnk", depth, &mut found);
        found.len()
    };
    assert_eq!((count(0), count(1), count(2)), (1, 2, 3));
}

/// The backup rules, which Windows and Linux share.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn the_first_bytes_are_kept_until_the_shortcut_is_someone_elses_again() {
    let root = tempfile::tempdir().unwrap();
    let (backups, shortcut) = (root.path().join("backups"), root.path().join("PhotoCraft.lnk"));
    let app = CraftApp::by_id("photocraft").unwrap();
    let kept = || std::fs::read(backup_path(&backups, app, &shortcut)).unwrap();

    keep_backup(&backups, app, &shortcut, b"first", b"ours 1").unwrap();
    assert!(is_last_write(&backups, app, &shortcut, b"ours 1") && !is_last_write(&backups, app, &shortcut, b"first"));
    // A second icon over our own write: the kept bytes are still the first ones.
    keep_backup(&backups, app, &shortcut, b"ours 1", b"ours 2").unwrap();
    assert_eq!(kept(), b"first");
    // Until the shortcut is written, it may hold either: both are the launcher's.
    assert!(is_last_write(&backups, app, &shortcut, b"ours 2") && is_last_write(&backups, app, &shortcut, b"ours 1"));
    settle_record(&backups, app, &shortcut, b"ours 2");
    assert!(is_last_write(&backups, app, &shortcut, b"ours 2") && !is_last_write(&backups, app, &shortcut, b"ours 1"));
    // The person replaced the shortcut, then a new icon goes on: theirs is what is kept now.
    keep_backup(&backups, app, &shortcut, b"theirs", b"ours 3").unwrap();
    assert_eq!(kept(), b"theirs");
    assert!(!is_last_write(&backups, app, &shortcut, b"theirs") && !is_last_write(&backups, app, &shortcut, b"ours 2"));
    // Each was published whole, under its own name: no part-written file is left beside them.
    assert_eq!(std::fs::read_dir(backups.join(app.id)).unwrap().count(), 2);

    forget_backup(&backups, app, &shortcut);
    assert!(!backups.join(app.id).exists() && !is_last_write(&backups, app, &shortcut, b"ours 3"));
}

#[cfg(windows)]
mod windows {
    use super::super::*;
    use crate::shortcut_lnk::testing::{Parts, build, kept};
    use crate::shortcut_lnk::{icon, rewritable};

    type Folders = [(PathBuf, u8); 1];

    struct Fixture {
        _root: tempfile::TempDir,
        desktop: PathBuf,
        shared: PathBuf,
        backups: PathBuf,
        exe: PathBuf,
        icon: PathBuf,
    }

    impl Fixture {
        fn shortcut(&self) -> PathBuf {
            self.desktop.join("PhotoCraft.lnk")
        }
        /// The person's own folders, then the shared ones.
        fn folders(&self) -> (Folders, Folders) {
            ([(self.desktop.clone(), 0)], [(self.shared.clone(), 0)])
        }
        /// A shortcut to the app as a person set it up: its own working folder, arguments, a
        /// hotkey and a minimized window.
        fn customized(&self, arguments: &str) -> Vec<u8> {
            let exe = dunce::canonicalize(&self.exe).unwrap();
            let strings = [Some("My editor"), None, Some(r"D:\Work"), Some(arguments), None];
            build(&Parts { target: exe.to_str(), wide_target: true, strings, show: 7, hotkey: 0x0641, ..Parts::default() })
        }
    }

    fn fixture() -> (Fixture, &'static CraftApp) {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name);
        let fixture = Fixture {
            desktop: at("Desktop"),
            shared: at("Shared"),
            backups: at("backups"),
            exe: at("app").join("photocraft.exe"),
            icon: at("mine.ico"),
            _root: root,
        };
        for folder in [&fixture.desktop, &fixture.shared, &fixture.exe.parent().unwrap().to_path_buf()] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(&fixture.exe, b"MZ").unwrap();
        (fixture, CraftApp::by_id("photocraft").unwrap())
    }

    #[test]
    fn a_custom_icon_goes_on_and_reset_gives_the_first_bytes_back() {
        let (f, app) = fixture();
        let (own, shared) = f.folders();
        crate::process::create_desktop_shortcut_in(&f.desktop, app.name, &f.exe).unwrap();
        let original = std::fs::read(f.shortcut()).unwrap();

        assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::Updated));
        let custom = std::fs::read(f.shortcut()).unwrap();
        assert_eq!((icon(&custom).as_deref(), icon(&original)), (f.icon.to_str(), None));
        assert!(rewritable(&custom, &dunce::canonicalize(&f.exe).unwrap()), "still opens the app");

        // A second icon must not replace the kept original with our own rewrite.
        let second = f.icon.with_file_name("second.ico");
        assert_eq!(apply_in(&own, &shared, app, &f.exe, &second, &f.backups), Ok(Outcome::Updated));
        assert_eq!(icon(&std::fs::read(f.shortcut()).unwrap()).as_deref(), second.to_str());

        restore_in(&own, app, &f.backups).unwrap();
        assert_eq!(std::fs::read(f.shortcut()).unwrap(), original);
        assert!(!f.backups.join(app.id).exists());
    }

    #[test]
    fn a_second_icon_that_is_not_written_leaves_reset_able_to_put_the_first_bytes_back() {
        let (f, app) = fixture();
        let (own, shared) = f.folders();
        crate::process::create_desktop_shortcut_in(&f.desktop, app.name, &f.exe).unwrap();
        let original = std::fs::read(f.shortcut()).unwrap();
        assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::Updated));
        let first = std::fs::read(f.shortcut()).unwrap();

        // The second change gets as far as its record, and the shortcut is never written.
        let second = crate::shortcut_lnk::with_icon(&first, "second.ico").unwrap();
        keep_backup(&f.backups, app, &f.shortcut(), &first, &second).unwrap();
        assert_eq!(std::fs::read(f.shortcut()).unwrap(), first);

        // A retry must not take the launcher's own first write for the person's shortcut.
        keep_backup(&f.backups, app, &f.shortcut(), &first, &second).unwrap();
        restore_in(&own, app, &f.backups).unwrap();
        assert_eq!(std::fs::read(f.shortcut()).unwrap(), original);
    }

    #[test]
    fn a_shortcut_the_person_set_up_keeps_its_properties_under_a_custom_icon() {
        let (f, app) = fixture();
        let (own, shared) = f.folders();
        let original = f.customized("--safe-mode");
        std::fs::write(f.shortcut(), &original).unwrap();

        assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::Updated));
        let custom = std::fs::read(f.shortcut()).unwrap();
        assert_eq!(icon(&custom).as_deref(), f.icon.to_str());
        assert_eq!(kept(&custom), kept(&original), "working folder, arguments, hotkey and window mode");

        restore_in(&own, app, &f.backups).unwrap();
        assert_eq!(std::fs::read(f.shortcut()).unwrap(), original);
    }

    #[test]
    fn a_shortcut_replaced_since_the_icon_went_on_is_not_overwritten_by_reset() {
        let (f, app) = fixture();
        let (own, shared) = f.folders();
        crate::process::create_desktop_shortcut_in(&f.desktop, app.name, &f.exe).unwrap();
        assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::Updated));

        // The person makes their own shortcut of the same name.
        let theirs = f.customized("--project a");
        std::fs::write(f.shortcut(), &theirs).unwrap();
        restore_in(&own, app, &f.backups).unwrap();
        assert_eq!(std::fs::read(f.shortcut()).unwrap(), theirs, "Reset must not put the old shortcut over theirs");
        assert!(!f.backups.join(app.id).exists(), "the old backup is not kept to do it later either");

        // With the icon on theirs, then edited again under the icon: Reset gives back the
        // shortcut as it was before the last time the icon went on, not the first one.
        assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::Updated));
        let edited = f.customized("--project b");
        std::fs::write(f.shortcut(), &edited).unwrap();
        assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::Updated));
        restore_in(&own, app, &f.backups).unwrap();
        assert_eq!(std::fs::read(f.shortcut()).unwrap(), edited);
    }

    #[test]
    fn a_moved_apps_launcher_made_shortcut_follows_it_and_others_stay() {
        let (f, app) = fixture();
        let (own, _) = f.folders();
        let moved = f.exe.parent().unwrap().with_file_name("moved").join("photocraft.exe");
        std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
        std::fs::write(&moved, b"MZ").unwrap();
        crate::process::create_desktop_shortcut_in(&f.desktop, app.name, &f.exe).unwrap();
        // The record's spelling of the two places, as the move passes them.
        let (old, new) = (std::fs::canonicalize(&f.exe).unwrap(), std::fs::canonicalize(&moved).unwrap());

        assert_eq!(retarget_in(&own, app, &old, &new, &f.backups), 1);
        let bytes = std::fs::read(f.shortcut()).unwrap();
        assert!(rewritable(&bytes, dunce::simplified(&new)) && !rewritable(&bytes, dunce::simplified(&old)));
        assert_eq!(retarget_in(&own, app, &old, &new, &f.backups), 0, "a shortcut that opens something else is not ours to write");
        assert_eq!(std::fs::read(f.shortcut()).unwrap(), bytes);

        // A folder with a letter outside ASCII: the writer stores that name another way, and the
        // shortcut it makes must still be known as the launcher's at the next move.
        let far = moved.parent().unwrap().with_file_name("Zoë").join("photocraft.exe");
        std::fs::create_dir_all(far.parent().unwrap()).unwrap();
        std::fs::write(&far, b"MZ").unwrap();
        let far = std::fs::canonicalize(&far).unwrap();
        assert_eq!(retarget_in(&own, app, &new, &far, &f.backups), 1);
        assert!(rewritable(&std::fs::read(f.shortcut()).unwrap(), dunce::simplified(&far)));
        assert_eq!(retarget_in(&own, app, &far, &new, &f.backups), 1, "a shortcut into that folder follows the app out of it again");
        assert_eq!(std::fs::read(f.shortcut()).unwrap(), bytes);

        // A shortcut the person set up would lose its properties if it were made again.
        let theirs = f.customized("--safe-mode");
        std::fs::write(f.shortcut(), &theirs).unwrap();
        assert_eq!(retarget_in(&own, app, &std::fs::canonicalize(&f.exe).unwrap(), &new, &f.backups), 0);
        assert_eq!(std::fs::read(f.shortcut()).unwrap(), theirs);
    }

    #[test]
    fn shared_and_foreign_shortcuts_are_left_alone() {
        let (f, app) = fixture();
        let (own, shared) = f.folders();
        assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::NoneFound));

        crate::process::create_desktop_shortcut_in(&f.shared, app.name, &f.exe).unwrap();
        let shared_before = std::fs::read(f.shared.join("PhotoCraft.lnk")).unwrap();
        // Named after the app, but it opens something else.
        let other = f.exe.with_file_name("other.exe");
        std::fs::write(&other, b"MZ").unwrap();
        crate::process::create_desktop_shortcut_in(&f.desktop, app.name, &other).unwrap();
        let foreign_before = std::fs::read(f.shortcut()).unwrap();

        assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::Shared));
        assert_eq!(std::fs::read(f.shared.join("PhotoCraft.lnk")).unwrap(), shared_before);
        assert_eq!(std::fs::read(f.shortcut()).unwrap(), foreign_before);
    }
}

#[cfg(target_os = "linux")]
mod linux_tests {
    use super::*;

    #[test]
    fn apply_linux_ignores_stale_appimage_entries_and_reports_shared_flatpak_exports() {
        let root = tempfile::tempdir().unwrap();
        let app = CraftApp::by_id("photocraft").unwrap();
        let old_appimage = root.path().join("photocraft-old.AppImage");
        let current_appimage = root.path().join("photocraft-new.AppImage");
        std::fs::write(&old_appimage, b"").unwrap();
        std::fs::write(&current_appimage, b"").unwrap();

        let own = root.path().join("applications/ai.storyteller.photocraft.desktop");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        let entry = crate::desktop_entry::render(app, &old_appimage, true).unwrap();
        std::fs::write(&own, &entry).unwrap();

        let icon = root.path().join("photocraft-abc.png");
        let backups = root.path().join("backups");

        // Installed app is a Flatpak (bare ID) or a different binary: stale AppImage entry is not edited.
        assert_eq!(apply_linux(Some(&own), &[], app, Path::new("ai.storyteller.photocraft"), &icon, &backups), Ok(Outcome::NoneFound));
        assert_eq!(std::fs::read_to_string(&own).unwrap(), entry);

        // When a system Flatpak export exists, report Shared rather than NoneFound.
        let shared_flatpak = root.path().join("flatpak-shared/ai.storyteller.photocraft.desktop");
        std::fs::create_dir_all(shared_flatpak.parent().unwrap()).unwrap();
        std::fs::write(&shared_flatpak, "[Desktop Entry]\nName=PhotoCraft\n").unwrap();
        assert_eq!(
            apply_linux(Some(&own), std::slice::from_ref(&shared_flatpak), app, Path::new("ai.storyteller.photocraft"), &icon, &backups),
            Ok(Outcome::Shared)
        );

        // Matching AppImage entry updates its Icon= cleanly.
        assert_eq!(apply_linux(Some(&own), &[], app, &old_appimage, &icon, &backups), Ok(Outcome::Updated));
        let updated = std::fs::read_to_string(&own).unwrap();
        assert_eq!(desktop_icon(&updated), Some(icon.to_str().unwrap()));
    }
}
