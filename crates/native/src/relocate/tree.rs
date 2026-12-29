//! Moving a portable app's folder on Windows: the listing of the old folder, the copy into a
//! folder this move creates, and the switch of the record. Invariants are in [`super`]; what
//! happens to the old copy afterwards is in [`super::old_copy`].

use std::path::{Path, PathBuf};

use artcraft_launcher_core::CraftApp;

use super::old_copy::{Stamp, retire, stamp};
use super::{Moved, OldCopy, STOPPED};
use crate::http::Stop;
use crate::manifest::Record;
use crate::paths::Saved;

/// A walk gives up after this many files and folders. An app has a few thousand.
const MAX_ENTRIES: usize = 100_000;

/// `record` with every path under `root` placed under `to` instead.
fn rebased(record: &Record, root: &Path, to: &Path) -> Result<Record, String> {
    let place =
        |path: &Path| path.strip_prefix(root).map(|inside| to.join(inside)).map_err(|_| "The install record points outside its folder.".to_string());
    Ok(Record { path: place(&record.path)?, files: record.files.iter().map(|file| place(file)).collect::<Result<_, _>>()?, ..record.clone() })
}

/// The folders (each before what it holds) and files under `root`, relative to it, and the bytes
/// the files hold. A link anywhere stops the move: its target is not the app's to carry along.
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

/// Flushes the names in a folder to the disk: [`crate::paths::flush_folder`], but for a test.
pub(super) type Flush<'a> = dyn FnMut(&Path) -> std::io::Result<()> + 'a;

/// What a move has written so far, so that exactly that can be taken away again.
#[derive(Default)]
struct Written {
    folders: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

impl Written {
    /// Flushes the names in every folder this move made, and in `parent`, which names the first of
    /// them. The flush of each file does not promise its name. Says whether the disk confirmed all.
    fn folders_last(&self, parent: &Path, flush: &mut Flush<'_>) -> bool {
        // What is inside before the folder that names it.
        self.folders
            .iter()
            .rev()
            .map(PathBuf::as_path)
            .chain(std::iter::once(parent))
            .all(|folder| flush(folder).inspect_err(|e| log::warn!("couldn't flush {} ({e})", folder.display())).is_ok())
    }

    fn undo(&self) {
        for file in &self.files {
            removable(file);
            let _ = std::fs::remove_file(file);
        }
        // Never recursive: a file that is not this move's own keeps its folder.
        for folder in self.folders.iter().rev() {
            removable(folder);
            let _ = std::fs::remove_dir(folder);
        }
    }
}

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
    let mut buf = vec![0u8; 256 * 1024];
    for file in files {
        stop.check().map_err(|_| STOPPED.to_string())?;
        let target = to.join(file);
        let mut input = std::fs::File::open(root.join(file)).map_err(|e| format!("couldn't read {} ({e})", root.join(file).display()))?;
        // Taken before the first byte is read, so a write during the copy shows as a change too.
        let meta = input.metadata().ok();
        copied.push(meta.as_ref().and_then(stamp));
        let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|e| failed(&target, e))?;
        written.files.push(target.clone());
        crate::paths::copy_buffered(&mut input, &mut output, &mut buf).map_err(|e| failed(&target, e))?;
        // The copy keeps the file's dates. Best effort: a disk that cannot hold them still
        // holds the app.
        if let Some(times) = meta.as_ref().and_then(times) {
            let _ = output.set_times(times);
        }
        // On the disk before the record names it and the old copy goes: a power cut after the
        // move must not find the only copy still in memory.
        output.sync_all().map_err(|e| failed(&target, e))?;
        drop(output);
        carry_attributes(&root.join(file), &target);
    }
    // After the files: a folder's attributes change nothing about writing into it, and this way
    // one that fails changes nothing either.
    for folder in folders {
        carry_attributes(&root.join(folder), &to.join(folder));
    }
    carry_attributes(root, to);
    Ok(())
}

/// Takes the read-only mark off what this move wrote and is about to remove. The copy carries
/// that mark over, and not every disk removes a file that has it: one left behind would make the
/// next try find its folder already there.
fn removable(path: &Path) {
    use winsafe::co::FILE_ATTRIBUTE as Attribute;
    let Some(path) = path.to_str() else { return };
    if winsafe::GetFileAttributes(path).is_ok_and(|attributes| attributes.has(Attribute::READONLY)) {
        let _ = winsafe::SetFileAttributes(path, Attribute::NORMAL);
    }
}

/// When the file was made and last written, to give its copy.
fn times(meta: &std::fs::Metadata) -> Option<std::fs::FileTimes> {
    use std::os::windows::fs::FileTimesExt;
    let times = std::fs::FileTimes::new().set_modified(meta.modified().ok()?);
    Some(meta.created().map_or(times, |created| times.set_created(created)))
}

/// Gives the copy `to` the attributes of `from` that a person or the app set: read-only, hidden,
/// system, and left out of the search index. Best effort, like the dates.
fn carry_attributes(from: &Path, to: &Path) {
    use winsafe::co::FILE_ATTRIBUTE as Attribute;
    let (Some(from), Some(to)) = (from.to_str(), to.to_str()) else { return };
    let (Ok(theirs), Ok(before)) = (winsafe::GetFileAttributes(from), winsafe::GetFileAttributes(to)) else { return };
    let mut ours = before;
    for flag in [Attribute::READONLY, Attribute::HIDDEN, Attribute::SYSTEM, Attribute::NOT_CONTENT_INDEXED] {
        if theirs.has(flag) {
            ours |= flag;
        }
    }
    if ours != before {
        let _ = winsafe::SetFileAttributes(to, ours);
    }
}

/// Moves a portable app's folder (program files and whatever the app keeps beside them) into
/// `<new_parent>/<app id>`, the one folder name the launcher accepts as owned.
///
/// `running` says whether the old copy is running, or `None` when the system gave no answer. It
/// is asked once the record has switched and before anything of the old copy is removed: the
/// copy took a while, and the app can have been started from a shortcut meanwhile. Only an old
/// copy that is known not to run, and whose folder then has nothing open or loaded in it
/// ([`super::old_copy::retire`]), is removed; any other stays whole, under its own names. So does
/// one whose new record is not sure to last: after a power cut the old record may name it again.
/// And so does one whose new copy has a folder the disk did not confirm ([`Written::folders_last`]):
/// after a power cut the old copy may be the only whole one.
pub(crate) fn move_portable(
    app: &CraftApp,
    record: &Record,
    new_parent: &Path,
    stop: &Stop,
    running: &mut dyn FnMut() -> Option<bool>,
    commit: &mut super::Commit<'_>,
) -> Result<Moved, String> {
    move_portable_with(app, record, new_parent, stop, running, commit, &mut crate::paths::flush_folder)
}

/// [`move_portable`], with the folder flush given, so a test can make the disk refuse it.
pub(super) fn move_portable_with(
    app: &CraftApp,
    record: &Record,
    new_parent: &Path,
    stop: &Stop,
    running: &mut dyn FnMut() -> Option<bool>,
    commit: &mut super::Commit<'_>,
    flush: &mut Flush<'_>,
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
    // From the switch on no record names the old folder, and it may be left whole with a notice
    // to remove it: no other move may land inside it then. `commit` marks it (`super::keep`) in
    // the write that switches the record.
    let mut copy_lasts = false;
    let switched = copy_tree(root, &to, &folders, &files, stop, &mut written, &mut copied)
        .and_then(program_came)
        // Before the record names the copy. A refusal is no error: some disks flush no folder, and
        // an app can be moved there too, with its old copy kept.
        .map(|()| copy_lasts = written.folders_last(to.parent().unwrap_or(new_parent), flush))
        .and_then(|()| stop.check().map_err(|_| STOPPED.to_string()))
        .and_then(|()| commit(&moved));
    let saved = match switched {
        Ok(saved) => saved,
        Err(error) => {
            written.undo();
            return Err(error);
        }
    };
    let mut old_at = None;
    let old_copy = match running() {
        Some(false) if !copy_lasts => OldCopy::CopyUnsure,
        Some(false) if saved == Saved::MayRevert => OldCopy::RecordUnsure,
        // "Not running" is true of one moment only, so the folder itself is asked next.
        Some(false) => {
            let retired = retire(root, record.path.strip_prefix(root).unwrap_or(&record.path), &folders, &files, &copied);
            old_at = retired.at;
            match retired.left {
                Some(left_behind) => return Ok(Moved { record: moved, left_behind, old_copy: OldCopy::Removed, old_at }),
                None => OldCopy::InUse,
            }
        }
        Some(true) => OldCopy::Running,
        None => OldCopy::Unconfirmed,
    };
    Ok(Moved { record: moved, left_behind: files.len(), old_copy, old_at })
}
