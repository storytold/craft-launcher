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

/// Whether `folder` is `other` or a folder inside it. Links and `..` are followed first, in as
/// much of each path as is there: a folder that is not there yet is placed by the folder that
/// will hold it, so one reached through a link is told too.
pub fn within(folder: &Path, other: &Path) -> bool {
    resolved(folder).starts_with(resolved(other))
}

/// `path` with links and `..` followed in as much of it as is there.
fn resolved(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|ancestor| Some(std::fs::canonicalize(ancestor).ok()?.join(path.strip_prefix(ancestor).ok()?)))
        .unwrap_or_else(|| path.to_path_buf())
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
        // Before anything is copied. An entry that cannot be read cannot be checked after the
        // move either.
        let runs_old = crate::install::linux::entry_runs(app, &record.path)
            .map_err(|e| format!("The app's menu entry couldn't be read ({e}), so the app was left where it is."))?;
        // A path the menu entry cannot hold would leave the entry opening the old file, which
        // the move removes. With no entry that runs this copy, there is nothing to leave so.
        let lands = record.path.file_name().map(|name| std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf()).join(name));
        if runs_old && lands.is_some_and(|lands| crate::desktop_entry::exec_quote(&lands).is_none()) {
            return Err("That folder's name can't be written in a menu entry. Choose another folder.".into());
        }
        let mut integrate = |new: &Path, old: &Path| {
            let files = crate::install::linux::integrate(app, new, &[old.to_path_buf()], Some(record));
            // `integrate` only logs a menu folder it cannot write. An entry that still runs the
            // copy it was to replace was not written, and the move is about to remove that copy.
            // An entry that cannot be read may run it too.
            match crate::install::linux::entry_runs(app, old) {
                Ok(false) => Ok(files),
                Ok(true) => Err("The app's menu entry couldn't be changed, so the app was left where it is.".to_string()),
                Err(e) => Err(format!("The app's menu entry couldn't be read ({e}), so the app was left where it is.")),
            }
        };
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

/// Removes `path` when it still has the stamp it was copied with, and says whether it did.
///
/// The file is first renamed to a name of this move's own beside it, so what is checked and
/// removed is the file that was at `path` at that moment: a file another program puts at `path`
/// afterwards is never the one removed. A program that has the file open for writing makes the
/// rename fail. The renamed file is then held open from the check to the removal, shared with
/// readers and with the removal only, so no write falls between the two. A file that changed
/// goes back to `path`, without replacing one that has arrived there since.
#[cfg(windows)]
fn remove_unchanged(path: &Path, at_copy: Option<Stamp>) -> bool {
    remove_unchanged_with(path, at_copy, &mut || ())
}

/// [`remove_unchanged`], with `set_aside` called once the file has its other name: the moment
/// from which a file put at `path` is someone else's.
#[cfg(windows)]
fn remove_unchanged_with(path: &Path, at_copy: Option<Stamp>, set_aside: &mut dyn FnMut()) -> bool {
    use std::os::windows::fs::OpenOptionsExt;

    /// Others may read the file or mark it for removal, but not write it.
    const FILE_SHARE_READ_DELETE: u32 = 0x1 | 0x4;
    /// Opens a link itself instead of the file it points at.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let (Some(at_copy), Some(folder)) = (at_copy, path.parent()) else { return false };
    // A unique name that is free: the empty file made under it is what the rename replaces.
    let Ok(aside) = tempfile::Builder::new().prefix(".moved-").tempfile_in(folder).map(tempfile::NamedTempFile::into_temp_path) else {
        return false;
    };
    if std::fs::rename(path, &aside).is_err() {
        // Dropping `aside` removes the empty file.
        return false;
    }
    set_aside();
    let unchanged = std::fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&aside)
        .ok()
        .filter(|held| held.metadata().ok().and_then(|meta| stamp(&meta)) == Some(at_copy));
    if let Some(_held) = unchanged {
        // shortcut: the file goes by its `.moved-` name while it is held, not through the handle
        // (that call is `unsafe`). Upgrade when a safe removal by handle is available.
        return aside.close().is_ok();
    }
    if put_back(&aside, path) {
        // The file is at `path` again: only the name of this move's own goes.
        let _ = aside.close();
    } else if let Err(kept) = aside.keep() {
        // Its place is taken, so it stays beside it under the other name. Never removed.
        log::warn!("couldn't keep {} ({})", kept.path.display(), kept.error);
    }
    false
}

/// Puts the file at `aside` at `path` too, never over a file that is there: as a second name
/// for the same file, or as a copy where the disk has no second names.
#[cfg(windows)]
fn put_back(aside: &Path, path: &Path) -> bool {
    if std::fs::hard_link(aside, path).is_ok() {
        return true;
    }
    let Ok(mut copy) = std::fs::File::options().write(true).create_new(true).open(path) else { return false };
    std::fs::File::open(aside).and_then(|mut kept| std::io::copy(&mut kept, &mut copy)).is_ok()
}

/// Removes the old copy: the listed files, then the folders they emptied. Returns how many files
/// stayed. A file that arrived after the listing keeps its folder. A file written after it was
/// copied (`copied` holds each file's stamp at its copy) stays too, and so does one a program
/// has open for writing: the old copy can still be started from a shortcut during the move, and
/// what the app saved then exists nowhere else.
#[cfg(windows)]
fn remove_listed(root: &Path, folders: &[PathBuf], files: &[PathBuf], copied: &[Option<Stamp>]) -> usize {
    remove_listed_with(root, folders, files, copied, &mut remove_unchanged)
}

/// [`remove_listed`] with `remove` taking each file away. What stayed is counted in the old
/// folder itself once the cleanup is over: a file that arrived at any point before then is in
/// the old folder all the same, listed or not.
#[cfg(windows)]
fn remove_listed_with(
    root: &Path,
    folders: &[PathBuf],
    files: &[PathBuf],
    copied: &[Option<Stamp>],
    remove: &mut dyn FnMut(&Path, Option<Stamp>) -> bool,
) -> usize {
    for (file, at_copy) in files.iter().zip(copied) {
        let _ = remove(&root.join(file), *at_copy);
    }
    for folder in folders.iter().rev() {
        let _ = std::fs::remove_dir(root.join(folder));
    }
    if std::fs::remove_dir(root).is_ok() { 0 } else { files_under(root) }
}

/// How many files are under `root`. A link is one file, and so is a folder that cannot be read.
#[cfg(windows)]
fn files_under(root: &Path) -> usize {
    let (mut count, mut pending) = (0, vec![root.to_path_buf()]);
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            count += usize::from(std::fs::symlink_metadata(&folder).is_ok());
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(entry.path());
            } else {
                count += 1;
            }
        }
    }
    count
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

/// Whether the installed copy in `record` and `folder` overlap: the copy is inside the folder,
/// or the folder is inside a portable copy's own folder, which a move carries off whole.
pub fn overlaps(record: &Record, folder: &Path) -> bool {
    let carried = record.kind == PackageKind::PortableZip && record.path.parent().is_some_and(|root| within(folder, root));
    carried || within(&record.path, folder)
}

/// Writes the menu entry for the copy at the first path in place of the one at the second.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
type Integrate<'a> = dyn FnMut(&Path, &Path) -> Result<Vec<PathBuf>, String> + 'a;

/// Moves a one-file app (an AppImage) into `new_dir`. `integrate(new, old)` writes the menu
/// entry for the copy at `new` in place of the one at `old` and returns the files it wrote, or
/// an error when the entry may still run the copy at `old`: the move is then undone. The undo
/// asks `integrate(old, new)` first and removes the new copy only when that worked, so the
/// entry never runs a file this move removed.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn move_file(
    record: &Record,
    new_dir: &Path,
    stop: &Stop,
    integrate: &mut Integrate<'_>,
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
    let switched = integrate(&to, old).and_then(|files| {
        let moved = Record { path: to.clone(), files, ..record.clone() };
        commit(&moved).map(|()| moved)
    });
    match switched {
        Ok(moved) => Ok(Moved { record: moved, left_behind: usize::from(std::fs::remove_file(old).is_err()) }),
        Err(error) => {
            // The old copy stays in use: whatever was written for the new one names it again.
            // Only then does the new copy go. An entry that may still run it keeps it.
            if integrate(old, &to).is_ok() {
                let _ = std::fs::remove_file(&to);
                Err(error)
            } else {
                Err(format!(
                    "{error} The app's menu entry couldn't be put back, so the copy at {} was kept: the entry may still open it.",
                    to.display()
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests;
