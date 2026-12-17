use super::*;
use crate::paths::Saved;

fn record(kind: PackageKind, path: PathBuf, files: Vec<PathBuf>) -> Record {
    Record { version: "0.5.0".into(), kind, path, installed_at: 1, files, needs_root: false }
}

#[test]
fn a_kept_folder_stays_marked_while_its_disk_is_away() {
    let root = tempfile::tempdir().unwrap();
    let away = root.path().join("unplugged disk").join("photocraft");
    let removed = root.path().join("photocraft");
    let mut manifest = Manifest { kept: vec![away.clone(), removed.clone()], ..Manifest::default() };
    keep(&mut manifest, &root.path().join("filmcraft"));
    assert!(manifest.kept.contains(&away), "a folder whose disk is away is not known to be gone");
    assert!(!manifest.kept.contains(&removed), "one removed from a disk that is there is dropped");
}

#[test]
fn a_folder_inside_the_downloads_folder_is_told_from_one_beside_it() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    std::fs::create_dir_all(downloads.join("deep")).unwrap();
    for inside in [downloads.clone(), downloads.join("deep"), downloads.join("not there yet")] {
        assert!(within(&inside, &downloads), "{}", inside.display());
    }
    let beside = root.path().join("downloads beside");
    std::fs::create_dir(&beside).unwrap();
    for outside in [root.path().to_path_buf(), beside.clone(), downloads.join("..").join("downloads beside")] {
        assert!(!within(&outside, &downloads), "{}", outside.display());
    }

    // A folder that is not there yet, reached through a link to the downloads folder.
    let link = root.path().join("link");
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd.exe").args(["/C", "mklink", "/J"]).arg(&link).arg(&downloads).status().unwrap().success());
    #[cfg(unix)]
    std::os::unix::fs::symlink(&downloads, &link).unwrap();
    assert!(within(&link.join("not there yet"), &downloads));
    assert!(!within(&link.join("not there yet"), &beside));

    // An app inside the folder overlaps it. Only a portable copy's own folder is carried
    // along by a move, so only that one overlaps a folder inside it.
    let portable = record(PackageKind::PortableZip, downloads.join("photocraft").join("photocraft.exe"), vec![]);
    let one_file = record(PackageKind::AppImage, downloads.join("photocraft").join("photocraft.AppImage"), vec![]);
    assert!(overlaps(&portable, &downloads) && overlaps(&one_file, &downloads));
    assert!(overlaps(&portable, &downloads.join("photocraft").join("kept")));
    assert!(!overlaps(&one_file, &downloads.join("photocraft").join("kept")));
    assert!(!overlaps(&portable, &beside) && !overlaps(&one_file, &beside));
}

#[test]
fn a_folder_inside_another_portable_apps_own_folder_names_that_app() {
    let root = tempfile::tempdir().unwrap();
    let apps = root.path().join("apps");
    std::fs::create_dir_all(apps.join("filmcraft").join("data")).unwrap();
    let mut records = std::collections::BTreeMap::new();
    records.insert("filmcraft".to_string(), record(PackageKind::PortableZip, apps.join("filmcraft").join("filmcraft.exe"), vec![]));
    std::fs::write(apps.join("filmcraft").join("filmcraft.exe"), b"program").unwrap();
    records.insert("wordcraft".to_string(), record(PackageKind::AppImage, apps.join("wordcraft").join("wordcraft.AppImage"), vec![]));

    let there = |_: &str, record: &Record| record.path.is_file();
    for inside in [apps.join("filmcraft"), apps.join("filmcraft").join("data"), apps.join("filmcraft").join("not there yet")] {
        assert_eq!(holder(&records, "photocraft", &inside, there), Some("filmcraft"), "{}", inside.display());
    }
    // The folder that holds the apps side by side is where apps go.
    assert_eq!(holder(&records, "photocraft", &apps, there), None);
    // Its own folder is answered by the move itself, and a one-file app carries no folder off.
    assert_eq!(holder(&records, "filmcraft", &apps.join("filmcraft").join("data"), there), None);
    assert_eq!(holder(&records, "photocraft", &apps.join("wordcraft"), there), None);

    // Removed outside the launcher, with its record still there: the folder is free again.
    std::fs::remove_file(apps.join("filmcraft").join("filmcraft.exe")).unwrap();
    assert_eq!(holder(&records, "photocraft", &apps.join("filmcraft"), there), None);
    // Gone for a moment in the middle of an update: the folder is still that app's own.
    let updating = |id: &str, record: &Record| record.path.is_file() || id == "filmcraft";
    assert_eq!(holder(&records, "photocraft", &apps.join("filmcraft"), updating), Some("filmcraft"));
}

#[test]
fn a_folder_a_running_move_is_making_an_apps_own_is_taken_in_either_order() {
    let root = tempfile::tempdir().unwrap();
    let picked = root.path().join("Big disk");
    std::fs::create_dir_all(&picked).unwrap();
    let nobody = || None;

    // FilmCraft's move is running: its folder is not in any record yet.
    let film = reserve(&picked, Some(picked.join("filmcraft")), None, nobody).unwrap();
    assert_eq!(reserve(&picked.join("filmcraft"), Some(picked.join("filmcraft").join("photocraft")), None, nobody).unwrap_err(), Taken::Coming);
    assert_eq!(
        reserve(&picked.join("filmcraft").join("data"), None, None, nobody).unwrap_err(),
        Taken::Coming,
        "an app with no folder of its own too"
    );
    // Beside it is free, and both moves can run.
    let photo = reserve(&picked, Some(picked.join("photocraft")), None, nobody).unwrap();
    drop(photo);

    // The other order: the move started first would land inside the one started second.
    let outer = root.path().join("outer");
    let inner = reserve(&outer.join("wordcraft").join("deep"), Some(outer.join("wordcraft").join("deep").join("filmcraft")), None, nobody);
    drop(film);
    let inner = inner.unwrap();
    assert_eq!(reserve(&outer, Some(outer.join("wordcraft")), None, nobody).unwrap_err(), Taken::Coming);
    drop(inner);

    // Over, and so free again. A record that holds the folder is asked under the same lock.
    assert!(reserve(&picked.join("filmcraft"), None, None, nobody).is_ok());
    assert_eq!(reserve(&picked, None, None, || Some(Taken::Held("filmcraft".into()))).unwrap_err(), Taken::Held("filmcraft".into()));
}

#[test]
fn only_the_launchers_own_copy_at_the_recorded_place_is_movable() {
    let app = CraftApp::by_id("photocraft").unwrap();
    let at = Path::new("apps").join("photocraft").join("photocraft.exe");
    let own = if cfg!(windows) { PackageKind::PortableZip } else { PackageKind::AppImage };
    let location = at.display().to_string();
    if cfg!(any(windows, target_os = "linux")) {
        assert_eq!(support(app, &location, Some(&record(own, at.clone(), vec![]))), Support::Movable);
    }
    assert_eq!(support(app, &location, Some(&record(PackageKind::TarGz, at.clone(), vec![]))), Support::Managed);
    // A record of another copy says nothing about this one, and no installer knows this path.
    assert_eq!(support(app, &location, Some(&record(own, Path::new("elsewhere").join("photocraft.exe"), vec![]))), Support::Managed);
    assert_eq!(support(app, &location, None), Support::Managed);
}

#[test]
fn an_appimage_moves_with_its_menu_entry_and_a_failed_switch_puts_both_back() {
    let root = tempfile::tempdir().unwrap();
    let (from, to) = (root.path().join("from"), root.path().join("to"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    let old = from.join("photocraft-0.5.0-linux-x86_64.AppImage");
    std::fs::write(&old, b"program").unwrap();
    let before = record(PackageKind::AppImage, old.clone(), vec![]);
    let new = std::fs::canonicalize(&to).unwrap().join(old.file_name().unwrap());

    let entries = std::cell::RefCell::new(Vec::new());
    let mut integrate = |new: &Path, _old: &Path| {
        entries.borrow_mut().push(new.to_path_buf());
        Ok(vec![PathBuf::from("menu-entry")])
    };
    let refused = move_file(&before, &to, &Stop::default(), &mut integrate, &mut |_| Err("disk full".into()));
    assert_eq!(refused, Err("disk full".into()));
    assert!(old.exists() && !new.exists(), "the old copy stays in use");
    assert_eq!(*entries.borrow(), [new.clone(), old.clone()], "the menu entry opens the old copy again");

    // A menu entry that still runs the old copy: nothing is switched and the old copy stays.
    let mut unwritten = |for_copy: &Path, _: &Path| if for_copy == old { Ok(vec![]) } else { Err("menu entry".to_string()) };
    let kept = move_file(&before, &to, &Stop::default(), &mut unwritten, &mut |_| panic!("nothing may be switched"));
    assert_eq!(kept, Err("menu entry".into()));
    assert!(old.exists() && !new.exists());

    // The switch fails and so does putting the menu entry back: the entry may still run the
    // new copy, so that copy is kept and the error names it.
    let calls = std::cell::Cell::new(0);
    let mut one_way = |_: &Path, _: &Path| {
        calls.set(calls.get() + 1);
        if calls.get() == 1 { Ok(vec![PathBuf::from("menu-entry")]) } else { Err("menu entry".to_string()) }
    };
    let both = move_file(&before, &to, &Stop::default(), &mut one_way, &mut |_| Err("disk full".into())).unwrap_err();
    assert!(old.exists() && new.exists(), "neither copy is removed");
    assert!(both.starts_with("disk full") && both.contains(&new.display().to_string()), "{both}");
    std::fs::remove_file(&new).unwrap();

    let moved = move_file(&before, &to, &Stop::default(), &mut integrate, &mut |_| Ok(Saved::Lasting)).unwrap();
    assert_eq!((moved.record.path.clone(), moved.left_behind), (new.clone(), 0));
    assert_eq!(moved.record.files, [PathBuf::from("menu-entry")]);
    assert_eq!(std::fs::read(&new).unwrap(), b"program");
    assert!(!old.exists());
    assert_eq!(std::fs::read_dir(&to).unwrap().count(), 1, "no temporary file is left");

    // The record was replaced but may not outlast a power cut: the copy the old record names stays.
    std::fs::remove_file(&new).unwrap();
    std::fs::write(&old, b"program").unwrap();
    let unsure = move_file(&before, &to, &Stop::default(), &mut integrate, &mut |_| Ok(Saved::MayRevert)).unwrap();
    assert_eq!((unsure.record.path, unsure.left_behind), (new.clone(), 1));
    assert!(old.exists() && new.exists());

    // Never over a file that is already there, and never to where it is.
    std::fs::write(&old, b"program").unwrap();
    assert!(move_file(&before, &to, &Stop::default(), &mut integrate, &mut |_| Ok(Saved::Lasting)).is_err());
    assert!(move_file(&before, &from, &Stop::default(), &mut integrate, &mut |_| Ok(Saved::Lasting)).is_err());
    assert_eq!(std::fs::read(&new).unwrap(), b"program");
}

#[cfg(windows)]
mod portable {
    use super::super::old_copy::*;
    use super::super::tree::move_portable_with;
    use super::super::*;
    use crate::paths::Saved;

    struct Fixture {
        _root: tempfile::TempDir,
        paths: crate::paths::Paths,
        record: Record,
        picked: PathBuf,
    }

    /// PhotoCraft unpacked by the launcher, with a settings file the app wrote beside it.
    fn fixture() -> (Fixture, &'static CraftApp) {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let app = CraftApp::by_id("photocraft").unwrap();
        let paths = crate::paths::Paths::under(&base);
        let zip = crate::portable::tests::archive(&base, "app.zip", &[("photocraft.exe", b"program"), ("lib/runtime.dll", b"library")]);
        let record = crate::portable::install(app, &zip, "0.5.0", None, &paths, None, false, &mut |_| Ok(())).unwrap();
        std::fs::create_dir_all(paths.apps().join("photocraft").join("data").join("deep")).unwrap();
        std::fs::write(paths.apps().join("photocraft").join("data").join("deep").join("settings.json"), b"personal").unwrap();
        let picked = base.join("Big disk");
        std::fs::create_dir_all(&picked).unwrap();
        (Fixture { _root: root, paths, record, picked }, app)
    }

    #[test]
    fn a_portable_app_moves_whole_and_can_be_updated_and_removed_there() {
        let (f, app) = fixture();
        let old_root = f.paths.apps().join("photocraft");
        let mut committed = None;
        let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut || Some(false), &mut |record| {
            assert!(f.record.path.exists() && record.path.exists(), "both copies are complete when the record switches");
            committed = Some(record.clone());
            Ok(Saved::Lasting)
        })
        .unwrap();
        let new_root = f.picked.join("photocraft");
        assert_eq!(committed.as_ref(), Some(&moved.record));
        assert_eq!(moved.left_behind, 0);
        assert!(moved.record.path.starts_with(&new_root) && moved.record.files.iter().all(|file| file.starts_with(&new_root)));
        assert_eq!(std::fs::read(&moved.record.path).unwrap(), b"program");
        assert_eq!(std::fs::read(new_root.join("lib").join("runtime.dll")).unwrap(), b"library");
        assert_eq!(std::fs::read(new_root.join("data").join("deep").join("settings.json")).unwrap(), b"personal", "the app's own files come too");
        assert!(!old_root.exists(), "nothing of the old copy stays");

        // The launcher still owns the copy where it is now.
        let next = crate::portable::tests::archive(f.picked.parent().unwrap(), "next.zip", &[("photocraft.exe", b"newer")]);
        let updated = crate::portable::install(app, &next, "0.6.0", Some(&moved.record), &f.paths, None, false, &mut |_| Ok(())).unwrap();
        assert_eq!(updated.path, moved.record.path);
        crate::portable::remove(app, &updated).unwrap();
        assert!(!updated.path.exists());
    }

    #[test]
    fn a_file_the_old_copy_wrote_during_the_move_is_not_removed() {
        let (f, app) = fixture();
        let old_settings = f.paths.apps().join("photocraft").join("data").join("deep").join("settings.json");
        // The old copy, started from a shortcut, saves between the copy and the removal.
        let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut || Some(false), &mut |_| {
            std::fs::write(&old_settings, b"personal, and changed since").map(|()| Saved::Lasting).map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(moved.left_behind, 1);
        assert_eq!(std::fs::read(&old_settings).unwrap(), b"personal, and changed since", "the newer file is still there");
        assert_eq!(std::fs::read_dir(old_settings.parent().unwrap()).unwrap().count(), 1, "under its own name only");
        assert!(!f.record.path.exists(), "the unchanged files are gone");
        assert!(moved.record.path.exists());
    }

    #[test]
    fn a_file_that_arrives_where_a_removed_one_was_counts_as_left_behind() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("settings.json");
        std::fs::write(&file, b"copied").unwrap();
        let at_copy = stamp(&std::fs::metadata(&file).unwrap());
        // The old copy saves the file anew right after the move set the old one aside, and
        // writes one the move never listed.
        let mut then_saved = |path: &Path, at_copy: Option<Stamp>| {
            let removed = remove_unchanged(path, at_copy);
            std::fs::write(path, b"saved since").unwrap();
            std::fs::write(path.with_file_name("recent.json"), b"new").unwrap();
            removed
        };
        let left = remove_listed_with(root.path(), &[], &[PathBuf::from("settings.json")], &[at_copy], &mut then_saved);
        assert_eq!(left, 2, "the person is told files stayed");
        assert_eq!(std::fs::read(&file).unwrap(), b"saved since");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 2, "the file set aside is gone");
    }

    #[test]
    fn a_file_put_at_the_path_while_the_old_one_is_set_aside_is_never_removed() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("settings.json");
        let mut arrives = || std::fs::write(&file, b"saved meanwhile").unwrap();

        // The old file is as it was copied: it goes, and the one that arrived stays.
        std::fs::write(&file, b"copied").unwrap();
        let at_copy = stamp(&std::fs::metadata(&file).unwrap());
        assert!(remove_unchanged_with(&file, at_copy, &mut arrives, &mut |aside| std::fs::remove_file(aside)));
        assert_eq!(std::fs::read(&file).unwrap(), b"saved meanwhile");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);

        // The old file changed since its copy: it is kept beside the one that arrived.
        std::fs::write(&file, b"copied, then changed").unwrap();
        assert!(!remove_unchanged_with(&file, at_copy, &mut arrives, &mut |aside| std::fs::remove_file(aside)));
        assert_eq!(std::fs::read(&file).unwrap(), b"saved meanwhile");
        let kept: Vec<_> = std::fs::read_dir(root.path()).unwrap().flatten().map(|entry| entry.path()).filter(|path| *path != file).collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read(&kept[0]).unwrap(), b"copied, then changed");
    }

    #[test]
    fn a_file_that_cannot_be_removed_keeps_its_own_name() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("runtime.dll");
        std::fs::write(&file, b"library").unwrap();
        let at_copy = stamp(&std::fs::metadata(&file).unwrap());
        // A running program's file: Windows renames it, and refuses to remove it.
        let mut in_use = |_: &Path| Err(std::io::ErrorKind::PermissionDenied.into());
        assert!(!remove_unchanged_with(&file, at_copy, &mut || (), &mut in_use));
        assert_eq!(std::fs::read(&file).unwrap(), b"library");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1, "under its own name only");
    }

    #[test]
    fn an_old_copy_that_is_running_after_the_switch_stays_whole() {
        let (f, app) = fixture();
        let old_root = f.paths.apps().join("photocraft");
        let (switched, asked_after_the_switch) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
        let mut running = || {
            asked_after_the_switch.set(switched.get());
            Some(true)
        };
        // The switch saves the old folder with the new record, in one write, as the backend's does.
        let saved = f.picked.join("installed.json");
        let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut running, &mut |record| {
            switched.set(true);
            let mut manifest = Manifest::default();
            manifest.apps.insert(app.id.to_string(), record.clone());
            keep(&mut manifest, &old_root);
            manifest.save_lasting(&saved)
        })
        .unwrap();
        assert!(asked_after_the_switch.get(), "the running copy is looked for once the record names the new one");
        assert!(moved.old_copy == OldCopy::Running && moved.left_behind > 0, "the person is told the old copy stayed");
        assert_eq!(std::fs::read(&moved.record.path).unwrap(), b"program");
        // Every file of the old copy is where the running program expects it.
        assert_eq!(std::fs::read(&f.record.path).unwrap(), b"program");
        assert_eq!(std::fs::read(old_root.join("lib").join("runtime.dll")).unwrap(), b"library");
        assert_eq!(std::fs::read(old_root.join("data").join("deep").join("settings.json")).unwrap(), b"personal");
        assert_eq!(std::fs::read_dir(&old_root).unwrap().count(), std::fs::read_dir(f.picked.join("photocraft")).unwrap().count());
        // The person is told to remove the old folder, so no other app may be moved into it.
        // That holds once the launcher has started again: it reads what the switch saved.
        // Once the folder is gone, a folder of that name is free again.
        let restarted = Manifest::load(&saved);
        let live = |_: &str, record: &Record| record.path.is_file();
        let inside = old_root.join("data");
        let refused = reserve(&inside, Some(inside.join("filmcraft")), None, || taken(&restarted, "filmcraft", &inside, live));
        assert_eq!(refused.unwrap_err(), Taken::Kept);
        assert!(reserve(&f.picked, None, None, || taken(&restarted, "filmcraft", &f.picked, live)).is_ok(), "a folder beside it is free");
        std::fs::remove_dir_all(&old_root).unwrap();
        assert!(reserve(&inside, None, None, || taken(&restarted, "filmcraft", &inside, live)).is_ok());
    }

    #[test]
    fn an_old_copy_the_system_gives_no_answer_about_stays_whole_too() {
        let (f, app) = fixture();
        // The list of processes did not come: that is not "it has quit".
        let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut || None, &mut |_| Ok(Saved::Lasting)).unwrap();
        assert!(moved.old_copy == OldCopy::Unconfirmed && moved.left_behind > 0);
        assert_eq!(std::fs::read(&f.record.path).unwrap(), b"program");
        assert_eq!(std::fs::read(&moved.record.path).unwrap(), b"program");
    }

    #[test]
    fn a_move_that_cannot_switch_takes_a_read_only_copy_away_again() {
        let (f, app) = fixture();
        let old_library = f.paths.apps().join("photocraft").join("lib").join("runtime.dll");
        let mut read_only = std::fs::metadata(&old_library).unwrap().permissions();
        read_only.set_readonly(true);
        std::fs::set_permissions(&old_library, read_only).unwrap();
        let refused = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut || Some(false), &mut |_| Err("manifest disk full".into()));
        assert_eq!(refused, Err("manifest disk full".into()));
        assert!(!f.picked.join("photocraft").exists(), "the next try finds no folder in its way");
        assert!(std::fs::metadata(&old_library).unwrap().permissions().readonly(), "the old copy is as it was");
    }

    #[test]
    fn the_copy_keeps_each_files_date_and_read_only_mark() {
        let (f, app) = fixture();
        let old_library = f.paths.apps().join("photocraft").join("lib").join("runtime.dll");
        let long_ago = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options().write(true).open(&old_library).unwrap().set_modified(long_ago).unwrap();
        let mut read_only = std::fs::metadata(&old_library).unwrap().permissions();
        read_only.set_readonly(true);
        std::fs::set_permissions(&old_library, read_only).unwrap();

        let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut || Some(false), &mut |_| Ok(Saved::Lasting)).unwrap();
        let new_library = f.picked.join("photocraft").join("lib").join("runtime.dll");
        let meta = std::fs::metadata(&new_library).unwrap();
        assert_eq!(meta.modified().unwrap(), long_ago, "the date the file was last written, not the date of the move");
        assert!(meta.permissions().readonly());
        assert!(!std::fs::metadata(&moved.record.path).unwrap().permissions().readonly(), "a mark the old file did not have is not added");

        // Whether a read-only file is loaded can't be asked without taking its mark off, so the
        // old copy is kept whole, and the file in it exactly as it was.
        let old_root = f.paths.apps().join("photocraft");
        assert!(moved.old_copy == OldCopy::InUse && moved.left_behind > 0, "the person is told the old copy stayed");
        let kept = std::fs::metadata(&old_library).unwrap();
        assert!(kept.permissions().readonly(), "the kept file still has its read-only mark");
        assert_eq!(kept.modified().unwrap(), long_ago, "and was not written");
        assert_eq!(std::fs::read(old_root.join("photocraft.exe")).unwrap(), b"program");

        // So the test's own folder can be cleared.
        std::fs::remove_file(&new_library).unwrap();
        std::fs::remove_file(&old_library).unwrap();
    }

    /// The old copy's files, each read whole, with the names inside its top folder.
    fn whole(old_root: &Path) -> (Vec<Vec<u8>>, usize) {
        let files = ["photocraft.exe", "lib/runtime.dll", "data/deep/settings.json"];
        (files.iter().map(|file| std::fs::read(old_root.join(file)).unwrap_or_default()).collect(), std::fs::read_dir(old_root).unwrap().count())
    }

    #[test]
    fn an_old_copy_with_a_file_open_once_it_was_seen_not_running_stays_whole() {
        use std::os::windows::fs::OpenOptionsExt;
        let (f, app) = fixture();
        let old_root = f.paths.apps().join("photocraft");
        let before = whole(&old_root);
        // The old copy starts right after the list of processes was read. It holds one file, and
        // lets every other program read, write and remove it: only the folder can tell.
        let mut held = None;
        let mut not_running_yet = || {
            held = std::fs::File::options().read(true).share_mode(7).open(old_root.join("lib").join("runtime.dll")).ok();
            Some(false)
        };
        let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut not_running_yet, &mut |_| Ok(Saved::Lasting)).unwrap();
        assert!(held.is_some());
        assert!(moved.old_copy == OldCopy::InUse && moved.left_behind > 0, "the person is told the old copy stayed");
        assert_eq!(whole(&old_root), before, "no file of the started copy is gone or renamed");
        assert_eq!(std::fs::read(&moved.record.path).unwrap(), b"program");
    }

    /// A real program, so Windows loads it the way it loads the app. It only waits.
    fn start_waiting(at: &Path) -> std::process::Child {
        let quiet = std::process::Stdio::null;
        std::fs::copy(PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("ping.exe"), at).unwrap();
        std::process::Command::new(at).args(["-n", "60", "127.0.0.1"]).stdout(quiet()).stderr(quiet()).spawn().unwrap()
    }

    #[test]
    fn an_old_copy_started_once_it_was_seen_not_running_stays_whole() {
        let (f, app) = fixture();
        let old_root = f.paths.apps().join("photocraft");
        // Started from a shortcut right after the list of processes was read.
        let (mut started, mut before) = (None, None);
        let mut not_running_yet = || {
            started = Some(start_waiting(&f.record.path));
            before = Some(whole(&old_root));
            Some(false)
        };
        let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut not_running_yet, &mut |_| Ok(Saved::Lasting));
        let after = whole(&old_root);
        let mut started = started.unwrap();
        started.kill().unwrap();
        started.wait().unwrap();
        assert!(moved.unwrap().old_copy == OldCopy::InUse, "the person is told the old copy stayed");
        assert!(Some(after) == before, "no file of the running copy is gone or renamed");
    }

    #[test]
    fn a_file_a_program_runs_from_is_not_idle_until_the_program_quits() {
        // A helper beside the app's program: the list of processes is never asked about it, it
        // holds no file open, and Windows lets its folder be renamed. Only the file can tell.
        let root = tempfile::tempdir().unwrap();
        let helper = root.path().join("runtime.dll");
        let mut started = start_waiting(&helper);
        let while_running = idle(&helper);
        started.kill().unwrap();
        started.wait().unwrap();
        assert!(!while_running, "a loaded file must keep the old copy whole");
        assert!(idle(&helper), "and one that no program has loaded must not");
    }

    #[test]
    fn a_program_that_cannot_be_removed_keeps_the_rest_of_its_old_copy() {
        let (f, app) = fixture();
        let old_root = f.paths.apps().join("photocraft");
        let before = whole(&old_root);
        // The program changed after its copy, so it is not the file that was moved: it stays,
        // and an old copy that still has its program keeps everything the program needs.
        let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut || Some(false), &mut |_| {
            std::fs::write(&f.record.path, b"program, patched").map(|()| Saved::Lasting).map_err(|e| e.to_string())
        })
        .unwrap();
        assert!(moved.old_copy == OldCopy::InUse);
        assert_eq!(std::fs::read(&f.record.path).unwrap(), b"program, patched");
        assert_eq!(whole(&old_root).1, before.1);
        assert_eq!(whole(&old_root).0[1..], before.0[1..], "its library and its settings are there");
    }

    #[test]
    fn an_old_copy_whose_name_was_taken_is_reported_and_held_where_it_is() {
        let (f, app) = fixture();
        let old_root = f.paths.apps().join("photocraft");
        let before = whole(&old_root);
        let files: Vec<PathBuf> = ["photocraft.exe", "lib/runtime.dll", "data/deep/settings.json"].map(PathBuf::from).to_vec();
        // Another program makes a folder of the old name while the copy is set aside. The
        // program is not the one copied, so the copy stays whole.
        let mut taken_meanwhile = || std::fs::create_dir(&old_root).unwrap();
        let retired = retire_with(&old_root, Path::new("photocraft.exe"), &[], &files, &[None, None, None], &mut taken_meanwhile);
        assert_eq!(retired.left, None);
        let at = retired.at.expect("the person is told where the old copy is");
        assert_eq!(whole(&at), before);
        assert_eq!(std::fs::read_dir(&old_root).unwrap().count(), 0, "the other program's folder is as it made it");

        // No other app is moved into the copy where it is, and the other folder is free.
        let moved = Moved { record: f.record.clone(), left_behind: files.len(), old_copy: OldCopy::InUse, old_at: Some(at.clone()) };
        let mut manifest = Manifest::default();
        keep(&mut manifest, &old_root);
        settle_old_copy(&mut manifest, &old_root, &moved);
        let held = |folder: &Path| taken(&manifest, app.id, folder, |_, _| false);
        assert_eq!((held(&at), held(&old_root)), (Some(Taken::Kept), None));
    }

    #[test]
    fn an_old_copy_is_held_from_before_it_is_set_aside_until_it_is_settled() {
        let (f, app) = fixture();
        let old_root = f.paths.apps().join("photocraft");
        let inside = old_root.join("data");
        let mut manifest = Manifest::default();
        let ask =
            |manifest: &Manifest| reserve(&inside, Some(inside.join("filmcraft")), None, || taken(manifest, "filmcraft", &inside, |_, _| false));
        let place = reserve(&f.picked, Some(f.picked.join(app.id)), Some(old_root.clone()), || None).unwrap();
        keep(&mut manifest, &old_root);
        // While the copy is set aside its folder is not there, and another job marks its own.
        let aside = old_root.with_file_name("aside");
        std::fs::rename(&old_root, &aside).unwrap();
        keep(&mut manifest, &f.picked);
        assert!(manifest.kept.contains(&old_root), "set aside is not removed");
        assert_eq!(ask(&manifest).unwrap_err(), Taken::Coming, "nothing is at the old path, and it is refused all the same");
        std::fs::rename(&aside, &old_root).unwrap();
        // Back, and not settled: the running move holds it, whatever the list says.
        assert_eq!(ask(&Manifest::default()).unwrap_err(), Taken::Coming);
        let moved = |old_copy| Moved { record: f.record.clone(), left_behind: 0, old_copy, old_at: None };
        settle_old_copy(&mut manifest, &old_root, &moved(OldCopy::InUse));
        drop(place);
        assert_eq!(ask(&manifest).unwrap_err(), Taken::Kept);
        settle_old_copy(&mut manifest, &old_root, &moved(OldCopy::Removed));
        assert!(ask(&manifest).is_ok());
    }

    #[test]
    fn an_old_copy_stays_whole_when_its_new_record_may_not_last() {
        let (f, app) = fixture();
        let old_root = f.paths.apps().join("photocraft");
        let before = whole(&old_root);
        let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut || Some(false), &mut |_| Ok(Saved::MayRevert)).unwrap();
        assert_eq!(moved.old_copy, OldCopy::RecordUnsure);
        assert_eq!(whole(&old_root), before, "after a power cut the old record may name it again");
        assert!(moved.record.path.is_file());
    }

    #[test]
    fn an_old_copy_stays_whole_when_the_disk_does_not_confirm_the_new_ones_folders() {
        // Each folder in turn: the one that names the new copy, the new copy's own, and one deep in it.
        for refused in ["", "photocraft", "photocraft/data/deep"] {
            let (f, app) = fixture();
            let old_root = f.paths.apps().join("photocraft");
            let before = whole(&old_root);
            let refused = std::fs::canonicalize(&f.picked).unwrap().join(refused);
            let (asked, switched) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
            let mut flush = |folder: &Path| {
                assert!(!switched.get(), "the folders are flushed before the record names them");
                if std::fs::canonicalize(folder)? == std::fs::canonicalize(&refused)? {
                    asked.set(true);
                    return Err(std::io::Error::other("the disk refused"));
                }
                crate::paths::flush_folder(folder)
            };
            let mut commit = |_: &Record| {
                switched.set(true);
                Ok(Saved::Lasting)
            };
            let moved = move_portable_with(app, &f.record, &f.picked, &Stop::default(), &mut || Some(false), &mut commit, &mut flush).unwrap();
            assert!(asked.get(), "{} was never flushed", refused.display());
            assert_eq!(moved.old_copy, OldCopy::CopyUnsure);
            assert_eq!(whole(&old_root), before, "after a power cut this may be the only whole copy");
            assert_eq!(std::fs::read(&moved.record.path).unwrap(), b"program");
        }
    }

    #[test]
    fn an_empty_folder_that_stays_gets_the_old_name_back() {
        let root = tempfile::tempdir().unwrap();
        let old_root = root.path().join("photocraft");
        std::fs::create_dir(&old_root).unwrap();
        let program = old_root.join("photocraft.exe");
        std::fs::write(&program, b"program").unwrap();
        let copied = [stamp(&std::fs::metadata(&program).unwrap())];
        let files = [PathBuf::from("photocraft.exe")];
        // The app made a folder after the listing.
        let mut arrives = || {
            let aside = std::fs::read_dir(root.path()).unwrap().next().unwrap().unwrap().path();
            std::fs::create_dir(aside.join("cache")).unwrap();
        };
        let retired = retire_with(&old_root, &files[0], &[], &files, &copied, &mut arrives);
        assert_eq!(retired, Retired { left: Some(0), at: None });
        assert!(old_root.join("cache").is_dir());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1, "nothing is left under a name of the move's own");
    }

    #[test]
    fn a_move_that_cannot_switch_the_record_leaves_the_app_where_it_was() {
        let (f, app) = fixture();
        let old_root = f.paths.apps().join("photocraft");
        let error =
            move_portable(app, &f.record, &f.picked, &Stop::default(), &mut || Some(false), &mut |_| Err("manifest disk full".into())).unwrap_err();
        assert_eq!(error, "manifest disk full");
        assert_eq!(std::fs::read(&f.record.path).unwrap(), b"program");
        assert!(old_root.join("data").join("deep").join("settings.json").exists());
        assert!(!f.picked.join("photocraft").exists(), "what was copied is taken away again");

        // Stopped before the switch: the same.
        let stop = Stop::default();
        stop.cancel();
        let mut committed = false;
        let stopped = move_portable(app, &f.record, &f.picked, &stop, &mut || Some(false), &mut |_| {
            committed = true;
            Ok(Saved::Lasting)
        });
        assert_eq!(stopped, Err(STOPPED.into()));
        assert!(!committed && f.record.path.exists() && !f.picked.join("photocraft").exists());
    }

    #[test]
    fn a_move_never_writes_into_a_folder_that_is_there_or_inside_the_app() {
        let (f, app) = fixture();
        let old_root = f.paths.apps().join("photocraft");
        let mut commit = |_: &Record| -> Result<Saved, String> { panic!("nothing may be switched") };
        // Their own folder of the same name, with a file in it.
        std::fs::create_dir_all(f.picked.join("photocraft")).unwrap();
        std::fs::write(f.picked.join("photocraft").join("notes.txt"), b"theirs").unwrap();
        assert!(move_portable(app, &f.record, &f.picked, &Stop::default(), &mut || Some(false), &mut commit).unwrap_err().contains("already exists"));
        assert_eq!(std::fs::read(f.picked.join("photocraft").join("notes.txt")).unwrap(), b"theirs");
        // Where it already is, inside itself, and a folder that is not there.
        assert!(
            move_portable(app, &f.record, &f.paths.apps(), &Stop::default(), &mut || Some(false), &mut commit)
                .unwrap_err()
                .contains("already in that folder")
        );
        assert!(
            move_portable(app, &f.record, &old_root.join("data"), &Stop::default(), &mut || Some(false), &mut commit)
                .unwrap_err()
                .contains("outside")
        );
        assert!(move_portable(app, &f.record, &f.picked.join("missing"), &Stop::default(), &mut || Some(false), &mut commit).is_err());
        assert_eq!(std::fs::read(&f.record.path).unwrap(), b"program");
    }

    #[test]
    fn a_link_inside_the_app_stops_the_move_before_anything_is_copied() {
        let (f, app) = fixture();
        let elsewhere = f.picked.join("their documents");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("thesis.txt"), b"theirs").unwrap();
        let link = f.paths.apps().join("photocraft").join("data").join("documents");
        let made = std::process::Command::new("cmd.exe").args(["/C", "mklink", "/J"]).arg(&link).arg(&elsewhere).status().unwrap();
        assert!(made.success());
        let error = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut || Some(false), &mut |_| Ok(Saved::Lasting)).unwrap_err();
        assert!(error.contains("is a link"), "{error}");
        assert!(!f.picked.join("photocraft").exists() && f.record.path.exists());
        assert_eq!(std::fs::read(elsewhere.join("thesis.txt")).unwrap(), b"theirs");
    }
}
