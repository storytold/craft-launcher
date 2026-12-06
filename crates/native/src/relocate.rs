//! Moving an installed app to another folder (Settings > Storage, Move).
//!
//! Invariants (do not "simplify" these away):
//! - Copy first, switch the launcher's record, then remove the originals. A move that stops at
//!   any point leaves one complete copy that the record names, so the app still opens.
//! - Only a copy the launcher itself owns is moved here: a portable ZIP it unpacked, or an
//!   AppImage it recorded. A package belongs to the system's package manager.
//! - Nothing follows a link. The destination is always a folder (or file) this move creates,
//!   and undoing a move removes only what this move wrote, never a whole tree.
//! - No script interpreter and no elevation: plain file calls as the current user
//!   (craft-launcher#974). A copy installed for all users is refused, not worked around.
//! - A Windows Installer copy for this account ([`Support::PerUser`]) is not moved here: the
//!   backend has Windows Installer remove it and install it again (`install::msi_move`). That
//!   route cannot be copy-first, and says so.

use std::path::{Path, PathBuf};

use artcraft_launcher_core::{CraftApp, PackageKind};

use crate::http::Stop;
use crate::manifest::Record;

/// A walk gives up after this many files and folders. An app has a few thousand.
#[cfg(windows)]
const MAX_ENTRIES: usize = 100_000;

const STOPPED: &str = "The move was stopped. Nothing was changed.";

/// Whether Settings can offer Move for an installed copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// The launcher owns the copy and can move it.
    Movable,
    /// A Windows Installer copy for all users: moving it needs elevation.
    AllUsers,
    /// A Windows Installer copy for this account: moved by installing it again in the new folder.
    PerUser,
    /// The system, a package manager or the person put it there.
    Managed,
}

/// The package formats whose installed copy is the launcher's own files on this system.
fn movable_kind(kind: PackageKind) -> bool {
    match kind {
        PackageKind::PortableZip => cfg!(windows),
        PackageKind::AppImage => cfg!(target_os = "linux"),
        _ => false,
    }
}

/// Whether the copy of `app` at `location` can be moved. `record` is the launcher's own record of
/// the app, if it has one.
pub fn support(app: &CraftApp, location: &str, record: Option<&Record>) -> Support {
    if let Some(record) = record.filter(|record| record.path.display().to_string() == location) {
        return if movable_kind(record.kind) { Support::Movable } else { Support::Managed };
    }
    installer_support(app, location)
}

/// Who a Windows Installer copy is registered for. Anything Windows cannot confirm is `Managed`:
/// the context is never guessed.
#[cfg(windows)]
fn installer_support(app: &CraftApp, location: &str) -> Support {
    use crate::install::MsiScope;
    let Some(install) = crate::detect::windows::msi_installs(app)
        .into_iter()
        .find(|install| install.exe.as_ref().is_some_and(|exe| exe.display().to_string() == location))
    else {
        return Support::Managed;
    };
    let scope = crate::msi_context::update_scope(true, Some(&install.product_code), crate::msi_context::probe, |code| {
        crate::detect::windows::record_scope(app, code)
    });
    match scope {
        Ok(Some(MsiScope::PerMachine)) => Support::AllUsers,
        Ok(Some(MsiScope::PerUser)) => Support::PerUser,
        _ => Support::Managed,
    }
}

#[cfg(not(windows))]
fn installer_support(_app: &CraftApp, _location: &str) -> Support {
    Support::Managed
}

/// `path` as a person reads it: without the `\\?\` prefix a record keeps on Windows.
pub fn shown(path: &Path) -> String {
    #[cfg(windows)]
    let path = dunce::simplified(path);
    path.display().to_string()
}

/// Whether `folder` is `other` or a folder inside it. Where both are there, links and `..` are
/// followed first; a folder that is not there yet is told by its name alone.
pub fn within(folder: &Path, other: &Path) -> bool {
    match (std::fs::canonicalize(folder), std::fs::canonicalize(other)) {
        (Ok(folder), Ok(other)) => folder.starts_with(other),
        _ => folder.starts_with(other),
    }
}

/// What a finished move left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    /// The record of the copy in its new place (already committed).
    pub record: Record,
    /// Files of the old copy that stayed: not removable, or written after they were copied. The
    /// app runs from the new place.
    pub left_behind: usize,
}

/// Moves the launcher's own copy of `app` into `folder`: a portable app into `<folder>/<app id>`,
/// an AppImage into `folder` itself. `commit` saves the new record; when it fails the old copy
/// stays in use and what was copied is removed. `scratch` is a folder of the launcher's own.
pub fn move_install(
    app: &CraftApp,
    location: &str,
    record: Option<&Record>,
    folder: &Path,
    scratch: &Path,
    stop: &Stop,
    commit: &mut dyn FnMut(&Record) -> Result<(), String>,
) -> Result<Moved, String> {
    let record = match (support(app, location, record), record) {
        (Support::Movable, Some(record)) => record,
        (Support::AllUsers, _) => return Err(format!("{} is installed for all users. Moving it needs the launcher's signed helper.", app.name)),
        _ => return Err(format!("{} wasn't installed as the launcher's own files, so it can't be moved from here.", app.name)),
    };
    if crate::process::is_running(&record.path) {
        return Err(format!("{} is running. Quit it, then try again.", app.name));
    }
    #[cfg(windows)]
    {
        // Once the record names the new copy and before the old one is removed, the person's own
        // shortcuts follow the app: no shortcut names a program that is gone.
        let mut changed = 0;
        let mut switch = |moved: &Record| {
            commit(moved)?;
            changed = crate::shortcut_icons::retarget(app, &record.path, &moved.path, scratch);
            Ok(())
        };
        let moved = move_portable(app, record, folder, stop, &mut switch)?;
        log::info!("{}: moved to {}; {changed} shortcut(s) now open it there", app.name, moved.record.path.display());
        Ok(moved)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = scratch;
        // Before anything is copied: a path the menu entry cannot hold would leave the entry
        // opening the old file, which the move removes.
        let lands = record.path.file_name().map(|name| std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf()).join(name));
        if lands.is_some_and(|lands| crate::desktop_entry::exec_quote(&lands).is_none()) {
            return Err("That folder's name can't be written in a menu entry. Choose another folder.".into());
        }
        let mut integrate = |new: &Path, old: &Path| crate::install::linux::integrate(app, new, &[old.to_path_buf()], Some(record));
        move_file(record, folder, stop, &mut integrate, commit)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (record, folder, scratch, stop, commit);
        Err("Moving an app isn't supported on this system.".into())
    }
}

/// `record` with every path under `root` placed under `to` instead.
#[cfg(windows)]
fn rebased(record: &Record, root: &Path, to: &Path) -> Result<Record, String> {
    let place =
        |path: &Path| path.strip_prefix(root).map(|inside| to.join(inside)).map_err(|_| "The install record points outside its folder.".to_string());
    Ok(Record { path: place(&record.path)?, files: record.files.iter().map(|file| place(file)).collect::<Result<_, _>>()?, ..record.clone() })
}

/// The folders (each before what it holds) and files under `root`, relative to it, and the bytes
/// the files hold. A link anywhere stops the move: its target is not the app's to carry along.
#[cfg(windows)]
fn listing(root: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>, u64), String> {
    let (mut folders, mut files, mut bytes) = (Vec::new(), Vec::new(), 0u64);
    let mut pending = vec![PathBuf::new()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(root.join(&folder)).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let relative = folder.join(entry.file_name());
            let meta = std::fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
            if crate::portable::linked(&meta) || !(meta.is_dir() || meta.is_file()) {
                return Err(format!("{} is a link, so the app was left where it is.", entry.path().display()));
            }
            if folders.len() + files.len() >= MAX_ENTRIES {
                return Err("The app's folder holds too many files to move from here.".into());
            }
            if meta.is_dir() {
                folders.push(relative.clone());
                pending.push(relative);
            } else {
                bytes = bytes.saturating_add(meta.len());
                files.push(relative);
            }
        }
    }
    // A folder is listed when its parent is read, so sorting by depth keeps parents first.
    folders.sort_by_key(|folder| folder.components().count());
    Ok((folders, files, bytes))
}

/// What a move has written so far, so that exactly that can be taken away again.
#[cfg(windows)]
#[derive(Default)]
struct Written {
    folders: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

#[cfg(windows)]
impl Written {
    fn undo(&self) {
        for file in &self.files {
            let _ = std::fs::remove_file(file);
        }
        // Never recursive: a file that is not this move's own keeps its folder.
        for folder in self.folders.iter().rev() {
            let _ = std::fs::remove_dir(folder);
        }
    }
}

#[cfg(windows)]
fn copy_tree(
    root: &Path,
    to: &Path,
    folders: &[PathBuf],
    files: &[PathBuf],
    stop: &Stop,
    written: &mut Written,
    copied: &mut Vec<Option<Stamp>>,
) -> Result<(), String> {
    let failed = |what: &Path, e: std::io::Error| format!("couldn't write {} ({e})", what.display());
    // Only `create_dir` succeeding makes a folder this move's own.
    for folder in std::iter::once(to.to_path_buf()).chain(folders.iter().map(|folder| to.join(folder))) {
        std::fs::create_dir(&folder).map_err(|e| failed(&folder, e))?;
        written.folders.push(folder);
    }
    for file in files {
        stop.check().map_err(|_| STOPPED.to_string())?;
        let target = to.join(file);
        let mut input = std::fs::File::open(root.join(file)).map_err(|e| format!("couldn't read {} ({e})", root.join(file).display()))?;
        // Taken before the first byte is read, so a write during the copy shows as a change too.
        copied.push(input.metadata().ok().and_then(|meta| stamp(&meta)));
        let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|e| failed(&target, e))?;
        written.files.push(target.clone());
        std::io::copy(&mut input, &mut output).map_err(|e| failed(&target, e))?;
    }
    Ok(())
}

/// A file's size and when it was last written: what tells a copied file from one written since.
#[cfg(windows)]
type Stamp = (u64, std::time::SystemTime);

#[cfg(windows)]
fn stamp(meta: &std::fs::Metadata) -> Option<Stamp> {
    Some((meta.len(), meta.modified().ok()?))
}

/// Removes `path` when it still has the stamp it was copied with, and says whether it did. The
/// file is held open from the check to the removal, shared with readers and with the removal
/// only: a program that has it open for writing makes the open fail, and none can open it for
/// writing while it is held, so no write falls between the check and the removal.
#[cfg(windows)]
fn remove_unchanged(path: &Path, at_copy: Option<Stamp>) -> bool {
    use std::os::windows::fs::OpenOptionsExt;

    /// Others may read the file or mark it for removal, but not write it.
    const FILE_SHARE_READ_DELETE: u32 = 0x1 | 0x4;
    /// Opens a link itself instead of the file it points at.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let Some(at_copy) = at_copy else { return false };
    let Ok(held) = std::fs::File::options().read(true).share_mode(FILE_SHARE_READ_DELETE).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)
    else {
        return false;
    };
    held.metadata().ok().and_then(|meta| stamp(&meta)) == Some(at_copy) && std::fs::remove_file(path).is_ok()
}

/// Removes the old copy: the listed files, then the folders they emptied. Returns how many files
/// stayed. A file that arrived after the listing keeps its folder. A file written after it was
/// copied (`copied` holds each file's stamp at its copy) stays too, and so does one a program
/// has open for writing: the old copy can still be started from a shortcut during the move, and
/// what the app saved then exists nowhere else.
#[cfg(windows)]
fn remove_listed(root: &Path, folders: &[PathBuf], files: &[PathBuf], copied: &[Option<Stamp>]) -> usize {
    let left = files.iter().zip(copied).filter(|(file, at_copy)| !remove_unchanged(&root.join(file), **at_copy)).count();
    for folder in folders.iter().rev() {
        let _ = std::fs::remove_dir(root.join(folder));
    }
    let _ = std::fs::remove_dir(root);
    left
}

/// Moves a portable app's folder (program files and whatever the app keeps beside them) into
/// `<new_parent>/<app id>`, the one folder name the launcher accepts as owned.
#[cfg(windows)]
pub(crate) fn move_portable(
    app: &CraftApp,
    record: &Record,
    new_parent: &Path,
    stop: &Stop,
    commit: &mut dyn FnMut(&Record) -> Result<(), String>,
) -> Result<Moved, String> {
    use crate::portable::{recorded_files, resolve_missing, same_windows_path, validate_directory};
    let (root, _) = recorded_files(app, record)?;
    validate_directory(new_parent)?;
    if !new_parent.is_dir() {
        return Err(format!("{} isn't a folder.", new_parent.display()));
    }
    let to = resolve_missing(new_parent)?.join(app.id);
    if same_windows_path(&to, root) {
        return Err(format!("{} is already in that folder.", app.name));
    }
    let holds = |outer: &Path, inner: &Path| inner.ancestors().any(|ancestor| same_windows_path(ancestor, outer));
    if holds(root, &to) || holds(&to, root) {
        return Err("Choose a folder outside the app's own folder.".into());
    }
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(format!("{} already exists. Choose another folder, or remove it first.", to.display()));
    }
    let (folders, files, bytes) = listing(root)?;
    if crate::storage::disk_space(new_parent).is_some_and(|(free, _)| free < bytes) {
        return Err("There isn't enough free space on that disk.".into());
    }
    let moved = rebased(record, root, &to)?;
    let (mut written, mut copied) = (Written::default(), Vec::with_capacity(files.len()));
    // The program is looked for in the copy: one that left the old folder after the record was
    // checked was not listed, and the new record must not name a file that is not there.
    let program_came =
        |()| if moved.path.is_file() { Ok(()) } else { Err(format!("{} is missing its program, so it was left where it is.", app.name)) };
    let switched = copy_tree(root, &to, &folders, &files, stop, &mut written, &mut copied)
        .and_then(program_came)
        .and_then(|()| stop.check().map_err(|_| STOPPED.to_string()))
        .and_then(|()| commit(&moved));
    if let Err(error) = switched {
        written.undo();
        return Err(error);
    }
    Ok(Moved { record: moved, left_behind: remove_listed(root, &folders, &files, &copied) })
}

/// Moves a one-file app (an AppImage) into `new_dir`. `integrate(new, old)` writes the menu
/// entry for the copy at `new` in place of the one at `old` and returns the files it wrote.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn move_file(
    record: &Record,
    new_dir: &Path,
    stop: &Stop,
    integrate: &mut dyn FnMut(&Path, &Path) -> Vec<PathBuf>,
    commit: &mut dyn FnMut(&Record) -> Result<(), String>,
) -> Result<Moved, String> {
    let old = &record.path;
    let meta = std::fs::symlink_metadata(old).map_err(|e| format!("couldn't read {} ({e})", old.display()))?;
    let name = old.file_name().ok_or("The install record names no file.")?;
    if record.kind != PackageKind::AppImage || !meta.is_file() {
        return Err(format!("{} isn't an AppImage the launcher installed, so it was left alone.", old.display()));
    }
    if !new_dir.is_absolute() || !new_dir.is_dir() {
        return Err(format!("{} isn't a folder.", new_dir.display()));
    }
    let dir = std::fs::canonicalize(new_dir).map_err(|e| e.to_string())?;
    let to = dir.join(name);
    if old.parent().and_then(|parent| std::fs::canonicalize(parent).ok()).is_some_and(|parent| parent == dir) {
        return Err("The app is already in that folder.".into());
    }
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(format!("{} already exists. Choose another folder, or remove it first.", to.display()));
    }
    if crate::storage::disk_space(&dir).is_some_and(|(free, _)| free < meta.len()) {
        return Err("There isn't enough free space on that disk.".into());
    }
    // Under a temporary name first: a copy cut short must not look like the app.
    let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(|e| format!("couldn't write in {} ({e})", dir.display()))?;
    let mut input = std::fs::File::open(old).map_err(|e| format!("couldn't read {} ({e})", old.display()))?;
    std::io::copy(&mut input, temp.as_file_mut()).map_err(|e| format!("couldn't copy the app ({e})"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The program must be executable; 0o755 is not group or world writable.
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?; // NOSONAR
    }
    stop.check().map_err(|_| STOPPED.to_string())?;
    temp.persist_noclobber(&to).map_err(|e| format!("couldn't put the app in place ({e})"))?;
    let moved = Record { path: to.clone(), files: integrate(&to, old), ..record.clone() };
    if let Err(error) = commit(&moved) {
        let _ = std::fs::remove_file(&to);
        integrate(old, &to);
        return Err(error);
    }
    Ok(Moved { record: moved, left_behind: usize::from(std::fs::remove_file(old).is_err()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: PackageKind, path: PathBuf, files: Vec<PathBuf>) -> Record {
        Record { version: "0.5.0".into(), kind, path, installed_at: 1, files, needs_root: false }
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
        for outside in [root.path().to_path_buf(), beside, downloads.join("..").join("downloads beside")] {
            assert!(!within(&outside, &downloads), "{}", outside.display());
        }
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
            vec![PathBuf::from("menu-entry")]
        };
        let refused = move_file(&before, &to, &Stop::default(), &mut integrate, &mut |_| Err("disk full".into()));
        assert_eq!(refused, Err("disk full".into()));
        assert!(old.exists() && !new.exists(), "the old copy stays in use");
        assert_eq!(*entries.borrow(), [new.clone(), old.clone()], "the menu entry opens the old copy again");

        let moved = move_file(&before, &to, &Stop::default(), &mut integrate, &mut |_| Ok(())).unwrap();
        assert_eq!((moved.record.path.clone(), moved.left_behind), (new.clone(), 0));
        assert_eq!(moved.record.files, [PathBuf::from("menu-entry")]);
        assert_eq!(std::fs::read(&new).unwrap(), b"program");
        assert!(!old.exists());
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 1, "no temporary file is left");

        // Never over a file that is already there, and never to where it is.
        std::fs::write(&old, b"program").unwrap();
        assert!(move_file(&before, &to, &Stop::default(), &mut integrate, &mut |_| Ok(())).is_err());
        assert!(move_file(&before, &from, &Stop::default(), &mut integrate, &mut |_| Ok(())).is_err());
        assert_eq!(std::fs::read(&new).unwrap(), b"program");
    }

    #[cfg(windows)]
    mod portable {
        use super::super::*;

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
            let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut |record| {
                assert!(f.record.path.exists() && record.path.exists(), "both copies are complete when the record switches");
                committed = Some(record.clone());
                Ok(())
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
            let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut |_| {
                std::fs::write(&old_settings, b"personal, and changed since").map_err(|e| e.to_string())
            })
            .unwrap();
            assert_eq!(moved.left_behind, 1);
            assert_eq!(std::fs::read(&old_settings).unwrap(), b"personal, and changed since", "the newer file is still there");
            assert!(!f.record.path.exists(), "the unchanged files are gone");
            assert!(moved.record.path.exists());
        }

        #[test]
        fn a_file_the_old_copy_has_open_for_writing_is_not_removed() {
            let (f, app) = fixture();
            let old_settings = f.paths.apps().join("photocraft").join("data").join("deep").join("settings.json");
            // The old copy has its settings open and has not written yet: the stamp is unchanged.
            let open = std::fs::File::options().write(true).open(&old_settings).unwrap();
            let moved = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut |_| Ok(())).unwrap();
            assert_eq!(moved.left_behind, 1);
            drop(open);
            assert!(old_settings.exists(), "the file a program could still write is there");
            assert!(!f.record.path.exists(), "the other files are gone");
        }

        #[test]
        fn a_move_that_cannot_switch_the_record_leaves_the_app_where_it_was() {
            let (f, app) = fixture();
            let old_root = f.paths.apps().join("photocraft");
            let error = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut |_| Err("manifest disk full".into())).unwrap_err();
            assert_eq!(error, "manifest disk full");
            assert_eq!(std::fs::read(&f.record.path).unwrap(), b"program");
            assert!(old_root.join("data").join("deep").join("settings.json").exists());
            assert!(!f.picked.join("photocraft").exists(), "what was copied is taken away again");

            // Stopped before the switch: the same.
            let stop = Stop::default();
            stop.cancel();
            let mut committed = false;
            let stopped = move_portable(app, &f.record, &f.picked, &stop, &mut |_| {
                committed = true;
                Ok(())
            });
            assert_eq!(stopped, Err(STOPPED.into()));
            assert!(!committed && f.record.path.exists() && !f.picked.join("photocraft").exists());
        }

        #[test]
        fn a_move_never_writes_into_a_folder_that_is_there_or_inside_the_app() {
            let (f, app) = fixture();
            let old_root = f.paths.apps().join("photocraft");
            let mut commit = |_: &Record| -> Result<(), String> { panic!("nothing may be switched") };
            // Their own folder of the same name, with a file in it.
            std::fs::create_dir_all(f.picked.join("photocraft")).unwrap();
            std::fs::write(f.picked.join("photocraft").join("notes.txt"), b"theirs").unwrap();
            assert!(move_portable(app, &f.record, &f.picked, &Stop::default(), &mut commit).unwrap_err().contains("already exists"));
            assert_eq!(std::fs::read(f.picked.join("photocraft").join("notes.txt")).unwrap(), b"theirs");
            // Where it already is, inside itself, and a folder that is not there.
            assert!(move_portable(app, &f.record, &f.paths.apps(), &Stop::default(), &mut commit).unwrap_err().contains("already in that folder"));
            assert!(move_portable(app, &f.record, &old_root.join("data"), &Stop::default(), &mut commit).unwrap_err().contains("outside"));
            assert!(move_portable(app, &f.record, &f.picked.join("missing"), &Stop::default(), &mut commit).is_err());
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
            let error = move_portable(app, &f.record, &f.picked, &Stop::default(), &mut |_| Ok(())).unwrap_err();
            assert!(error.contains("is a link"), "{error}");
            assert!(!f.picked.join("photocraft").exists() && f.record.path.exists());
            assert_eq!(std::fs::read(elsewhere.join("thesis.txt")).unwrap(), b"theirs");
        }
    }
}
