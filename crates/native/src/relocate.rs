//! Moving an installed app to another folder (Settings > Storage, Move).
//!
//! Invariants (do not "simplify" these away):
//! - Copy first, switch the launcher's record, then remove the originals. A move that stops at
//!   any point leaves one complete copy that the record names, so the app still opens.
//! - The new copy is flushed to the disk before the record names it: its files, the folders a
//!   portable move made for them, and the folder that names the new one. The record can be on
//!   another disk, so its own flush says nothing about these. When the disk does not confirm the
//!   folders, the move still counts and the old copy stays whole.
//! - An old copy that is running once the record has switched stays whole: its files are never
//!   removed or renamed under it. The old folder is retired as one unit: it takes another name
//!   first, so nothing starts it from then on, and its files are removed only when none of them
//!   is open or loaded by a program. A copy that starts during the cleanup finds either its whole
//!   folder or none.
//! - A folder inside another portable app's own folder is refused: that app's next move would
//!   carry this one off. That holds for a folder a running move is still making too, and for the
//!   folder it is moving the app out of, until it has settled what stays there ([`reserve`]).
//!   A folder inside an old copy that a move left whole is refused as well: the person is told
//!   to remove that copy. That list is saved with the records ([`keep`]), in the same write
//!   that switches the record, so it holds after the launcher starts again.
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
use crate::manifest::{Manifest, Record};

#[cfg(windows)]
mod old_copy;
#[cfg(windows)]
mod tree;
#[cfg(windows)]
pub(crate) use tree::move_portable;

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
    // The strict answer the listing itself was read with, so the context and the program's
    // place are one reading.
    match (install.confirmed, install.scope) {
        (false, _) => Support::Managed,
        (true, MsiScope::PerMachine) => Support::AllUsers,
        (true, MsiScope::PerUser) => Support::PerUser,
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
    /// What became of the old copy.
    pub old_copy: OldCopy,
    /// Where what is left of the old copy is, when that is not its own folder: another program
    /// made a folder of that name while the copy was set aside.
    pub old_at: Option<PathBuf>,
}

/// Saves the record of the copy in its new place, and says whether that is sure to last: the old
/// copy is removed on the strength of it.
pub type Commit<'a> = dyn FnMut(&Record) -> Result<crate::paths::Saved, String> + 'a;

/// What a finished move did with the old copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OldCopy {
    /// Removed, but for the files counted in [`Moved::left_behind`].
    Removed,
    /// It was running once the record had switched, so none of it was removed.
    Running,
    /// The system did not say whether it was running, so none of it was removed.
    Unconfirmed,
    /// A file in its folder was open or loaded by a program after the record had switched, or
    /// its program was not the one copied, so none of it was removed.
    InUse,
    /// The disk did not confirm the folders of the new copy, so a power cut may take files out of
    /// it, and none of the old copy was removed.
    CopyUnsure,
    /// The new record is in place but not sure to outlast a power cut, after which the old record
    /// may name this copy again, so none of it was removed.
    RecordUnsure,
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
    commit: &mut Commit<'_>,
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
            let saved = commit(moved)?;
            changed = crate::shortcut_icons::retarget(app, &record.path, &moved.path, scratch);
            Ok(saved)
        };
        let mut running = || crate::process::is_running_checked(&record.path);
        let moved = move_portable(app, record, folder, stop, &mut running, &mut switch)?;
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

/// Whether the installed copy in `record` and `folder` overlap: the copy is inside the folder,
/// or the folder is inside a portable copy's own folder, which a move carries off whole.
pub fn overlaps(record: &Record, folder: &Path) -> bool {
    carries(record, folder) || within(&record.path, folder)
}

/// Whether `folder` is the own folder of the portable copy in `record`, or inside it: a move of
/// that copy carries the whole folder off.
fn carries(record: &Record, folder: &Path) -> bool {
    record.kind == PackageKind::PortableZip && record.path.parent().is_some_and(|root| within(folder, root))
}

/// The installed app, other than `moving`, whose own folder `folder` is inside. An app put there
/// would be carried off, and then removed from where its record says it is, the next time that
/// other app is moved. `records` are the launcher's records by app id.
///
/// `live` says whether a record still stands for an installed copy. One whose program is gone,
/// with nothing at work on the app, holds nothing: the app was removed outside the launcher, no
/// move can carry that folder off, and the person may use it again. The program is also gone
/// for a moment in the middle of an update, and that folder is still the app's own.
pub fn holder<'a>(
    records: impl IntoIterator<Item = (&'a String, &'a Record)>,
    moving: &str,
    folder: &Path,
    live: impl Fn(&str, &Record) -> bool,
) -> Option<&'a str> {
    records.into_iter().find(|(id, record)| id.as_str() != moving && carries(record, folder) && live(id, record)).map(|(id, _)| id.as_str())
}

/// Where the moves and installs running now put their apps: the folder a portable one makes the
/// app's own (`true`), or the folder any other app goes into. A record names such a folder only
/// once its job commits, so until then [`holder`] cannot see it.
static COMING: std::sync::Mutex<Vec<(PathBuf, bool)>> = std::sync::Mutex::new(Vec::new());

fn coming() -> std::sync::MutexGuard<'static, Vec<(PathBuf, bool)>> {
    COMING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The folders that portable moves running now take their apps out of. Such a folder has another
/// name for a while as the old copy is retired, so neither the disk nor the saved list can speak
/// for it until the move is over.
///
/// Its own lock, and always the last one taken: [`reserve`] takes it under [`COMING`], and
/// [`keep`] under the lock of the records, which [`reserve`] asks under [`COMING`] too.
static LEAVING: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

fn leaving() -> std::sync::MutexGuard<'static, Vec<PathBuf>> {
    LEAVING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Marks `old` in `manifest` as a folder that holds an app's files with no record to stand for
/// it: the old copy a move may leave whole, where the person is told to remove it and an app put
/// inside would go with it, or the folder of a copy an update left without its program.
/// [`holder`] cannot see such a folder.
///
/// A move calls this on the manifest it is about to save with the switched record, so the folder
/// is held by the record or by this list at every moment, on the disk too. A folder the person
/// has removed since is dropped here; one on a disk that is not there now stays marked, and so
/// does one a running move has set aside.
pub fn keep(manifest: &mut Manifest, old: &Path) {
    let leaving = leaving();
    manifest.kept.retain(|folder| folder != old && (leaving.contains(folder) || !removed(folder)));
    manifest.kept.push(old.to_path_buf());
}

/// Whether `folder` is known to be gone: it is not there, while the folder that held it is. One
/// whose disk is unplugged, or that cannot be looked at, is not known to be gone.
fn removed(folder: &Path) -> bool {
    std::fs::symlink_metadata(folder).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) && folder.parent().is_some_and(Path::is_dir)
}

/// Whether `folder` and a folder [`keep`] marked that is still there overlap: one is inside the
/// other. The person was told to remove such a folder, and what is in it would go with it.
pub fn overlaps_kept(manifest: &Manifest, folder: &Path) -> bool {
    manifest.kept.iter().any(|old| old.is_dir() && (within(folder, old) || within(old, folder)))
}

/// Once a move that [`keep`] marked `old` for is over: the mark goes when the old copy was
/// removed, and otherwise stands for the folder the copy is in. Files that could not be removed
/// are no app, so their folder is free. Called while the move still has its place ([`reserve`]),
/// so no other move gets into the folder before this is saved.
pub fn settle_old_copy(manifest: &mut Manifest, old: &Path, moved: &Moved) {
    release(manifest, old);
    if moved.old_copy != OldCopy::Removed {
        keep(manifest, moved.old_at.as_deref().unwrap_or(old));
    }
}

/// Takes back [`keep`]: the move removed the old copy. Says whether the list changed.
pub fn release(manifest: &mut Manifest, old: &Path) -> bool {
    let before = manifest.kept.len();
    manifest.kept.retain(|folder| folder != old);
    manifest.kept.len() != before
}

/// Why a move into `folder` is refused by what `manifest` holds, for the app with id `moving`:
/// another app's own folder ([`holder`], with its `live`), or a folder [`keep`] marked that is
/// still there. One the person has removed holds nothing, and the mark on the folder of the app's
/// own record keeps other apps out, not the app's repair.
pub fn taken(manifest: &Manifest, moving: &str, folder: &Path, live: impl Fn(&str, &Record) -> bool) -> Option<Taken> {
    let own = manifest.apps.get(moving).and_then(|record| record.path.parent());
    let kept = |old: &PathBuf| Some(old.as_path()) != own && old.is_dir() && within(folder, old);
    holder(&manifest.apps, moving, folder, live)
        .map(|id| Taken::Held(id.to_string()))
        .or_else(|| manifest.kept.iter().any(kept).then_some(Taken::Kept))
}

/// Why [`reserve`] refused a folder.
#[derive(Debug, PartialEq, Eq)]
pub enum Taken {
    /// It is inside the own folder of the installed app with this id.
    Held(String),
    /// It would be an app's own, and the installed app with this id is inside it.
    Holds(String),
    /// Another move that is running makes a folder there an app's own, goes inside this one's, or
    /// takes its app out of it.
    Coming,
    /// It is inside a folder [`keep`] marked: an old copy that a move left whole and told the
    /// person to remove, or a copy an update left without its program.
    Kept,
}

/// A place among the running moves, given up when the move is over.
#[derive(Debug)]
pub struct Reserved {
    into: (PathBuf, bool),
    source: Option<PathBuf>,
}

impl Drop for Reserved {
    fn drop(&mut self) {
        fn forget<T: PartialEq>(places: &mut Vec<T>, place: &T) {
            if let Some(at) = places.iter().position(|theirs| theirs == place) {
                places.swap_remove(at);
            }
        }
        // Both under the one lock, as they were added.
        let mut coming = coming();
        forget(&mut coming, &self.into);
        if let Some(source) = &self.source {
            forget(&mut leaving(), source);
        }
    }
}

/// Checks that a move into `folder` lands in no other app's own folder, and holds its place
/// until the returned value is dropped, which must be after the move has committed and what became
/// of its old copy is saved ([`settle_old_copy`]). An install that puts a program in a folder it
/// was not in holds its place in the same way. No record names a Windows Installer copy, so its
/// place is held until the copy was found.
///
/// `held` asks the records ([`taken`]) and `own` is the folder this move will make its app's own
/// (a portable app's `<folder>/<app id>`; `None` for an app that carries no folder). `source` is
/// where the app is moved out of, its folder for a portable app and its program for another: it is
/// refused to other moves the whole time, also while the old copy is set aside, or removed by
/// Windows Installer, and so is not at that path. A move that fails puts it back. The records
/// and the running moves are read, and this move is added, under one lock: of two moves started
/// together one sees the other here, and one that has just committed is seen in the records,
/// since it leaves here only after that. So the rule holds whichever move starts first.
pub fn reserve(folder: &Path, own: Option<PathBuf>, source: Option<PathBuf>, held: impl FnOnce() -> Option<Taken>) -> Result<Reserved, Taken> {
    let mut coming = coming();
    if let Some(taken) = held() {
        return Err(taken);
    }
    if coming.iter().any(|(theirs, carried)| (*carried && within(folder, theirs)) || own.as_deref().is_some_and(|own| within(theirs, own))) {
        return Err(Taken::Coming);
    }
    let mut leaving = leaving();
    if leaving.iter().any(|theirs| within(folder, theirs) || own.as_deref().is_some_and(|own| within(theirs, own))) {
        return Err(Taken::Coming);
    }
    let carried = own.is_some();
    let into = (own.unwrap_or_else(|| folder.to_path_buf()), carried);
    coming.push(into.clone());
    leaving.extend(source.clone());
    Ok(Reserved { into, source })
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
    commit: &mut Commit<'_>,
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
    let mut buf = vec![0u8; 256 * 1024];
    crate::paths::copy_buffered(&mut input, temp.as_file_mut(), &mut buf).map_err(|e| format!("couldn't copy the app ({e})"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The program must be executable; 0o755 is not group or world writable.
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?; // NOSONAR
    }
    // On the disk, with its mode, before the record names it and the old file goes.
    temp.as_file().sync_all().map_err(|e| format!("couldn't copy the app ({e})"))?;
    stop.check().map_err(|_| STOPPED.to_string())?;
    temp.persist_noclobber(&to).map_err(|e| format!("couldn't put the app in place ({e})"))?;
    // The file's name is in the folder, and a flush of the file does not cover that. Without it
    // the name may not outlast a power cut, and by then the old file is gone.
    #[cfg(unix)]
    {
        if let Err(e) = crate::paths::flush_folder(&dir) {
            // A new file that cannot be taken away again is in the way of the next try, so the
            // person is told where it is.
            return Err(match std::fs::remove_file(&to) {
                Ok(()) => format!("couldn't put the app in place ({e})"),
                Err(left) => {
                    format!("couldn't put the app in place ({e}). {} was left there ({left}). Remove it before you try again.", to.display())
                }
            });
        }
    }
    let switched = integrate(&to, old).and_then(|files| {
        let moved = Record { path: to.clone(), files, ..record.clone() };
        commit(&moved).map(|saved| (moved, saved))
    });
    match switched {
        Ok((moved, saved)) => {
            // After a power cut the old record may be back, so the copy it names must be there.
            let removed = saved == crate::paths::Saved::Lasting && std::fs::remove_file(old).is_ok();
            Ok(Moved { record: moved, left_behind: usize::from(!removed), old_copy: OldCopy::Removed, old_at: None })
        }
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
