//! Removing the old copy after a portable move on Windows. Invariants (see also [`super`]):
//! - Only a file that still has the size and time it was copied with is removed. One written
//!   since, or open for writing, stays: what the app saved then exists nowhere else.
//! - A file is set aside under a name of this move's own before it is checked, so a file another
//!   program puts at its path afterwards is never the one removed.
//! - Folders are removed only when empty, never as a tree.
//! - Nothing is removed until the whole folder took another name and no file in it is loaded
//!   by a program ([`retire`]). Otherwise the folder keeps its name and every file.

use std::path::{Path, PathBuf};

/// A file's size and when it was last written: what tells a copied file from one written since.
pub(super) type Stamp = (u64, std::time::SystemTime);

pub(super) fn stamp(meta: &std::fs::Metadata) -> Option<Stamp> {
    Some((meta.len(), meta.modified().ok()?))
}

/// Removes `path` when it still has the stamp it was copied with, and says whether it did.
///
/// The file is first renamed to a name of this move's own beside it, so what is checked and
/// removed is the file that was at `path` at that moment: a file another program puts at `path`
/// afterwards is never the one removed. A program that has the file open for writing makes the
/// rename fail. The renamed file is then held open from the check to the removal, shared with
/// readers and with the removal only, so no write falls between the two. A file that changed
/// goes back to `path`, without replacing one that has arrived there since. So does a file that
/// cannot be removed: Windows lets a running program's files be renamed but not removed, and
/// they must keep the names the program knows them by.
pub(super) fn remove_unchanged(path: &Path, at_copy: Option<Stamp>) -> bool {
    remove_unchanged_with(path, at_copy, &mut || (), &mut |aside| std::fs::remove_file(aside))
}

/// [`remove_unchanged`], with `set_aside` called once the file has its other name (the moment
/// from which a file put at `path` is someone else's), and `remove` taking the file away.
pub(super) fn remove_unchanged_with(
    path: &Path,
    at_copy: Option<Stamp>,
    set_aside: &mut dyn FnMut(),
    remove: &mut dyn FnMut(&Path) -> std::io::Result<()>,
) -> bool {
    use std::os::windows::fs::OpenOptionsExt;

    /// Others may read the file or mark it for removal, but not write it.
    const FILE_SHARE_READ_DELETE: u32 = 0x1 | 0x4;
    /// Opens a link itself instead of the file it points at.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let (Some(at_copy), Some(folder)) = (at_copy, path.parent()) else { return false };
    // A unique name that is free: the empty file made under it is what the rename replaces. The
    // name is kept as a plain path from here on, so nothing removes the app's file under it, or
    // changes its attributes, unless this function says so.
    let Ok(aside) =
        tempfile::Builder::new().prefix(".moved-").tempfile_in(folder).map_err(drop).and_then(|empty| empty.into_temp_path().keep().map_err(drop))
    else {
        return false;
    };
    if std::fs::rename(path, &aside).is_err() {
        let _ = std::fs::remove_file(&aside);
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
    if let Some(held) = unchanged {
        // shortcut: the file goes by its `.moved-` name while it is held, not through the handle
        // (that call is `unsafe`). Upgrade when a safe removal by handle is available.
        if remove(&aside).is_ok() {
            return true;
        }
        // Not removable, so it is in use: it goes back under its own name. The hold ends first,
        // since it would refuse the rename.
        drop(held);
    }
    if !put_back(&aside, path) {
        // Its place is taken, so it stays beside it under the other name. Never removed.
        log::warn!("{} stays as {}: a file has arrived at its own name", path.display(), aside.display());
    }
    false
}

/// What [`retire`] left of the old copy.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Retired {
    /// How many of its files stayed, or `None` when it was left whole. With none, its folder can
    /// still be there: an empty folder that arrived in it after the listing is not removed.
    pub(super) left: Option<usize>,
    /// The folder what stayed is in, when it could not get its own name back.
    pub(super) at: Option<PathBuf>,
}

/// Retires the old copy as one unit, or leaves it whole.
///
/// A look at the list of processes cannot say the copy stays stopped: one can start right after
/// it. So the folder itself is asked, in two steps. It first gets a name of this move's own
/// beside it: Windows refuses that while a file or folder inside is open, and from then on no
/// shortcut finds the app at its path. A program that already runs does not hold its file open,
/// so each file is then asked whether it is loaded ([`idle`]). Only when none is are the files
/// removed, the program first: when it cannot go, nothing else has gone. A folder that stays
/// whole, or keeps anything, gets its name back, unless another program made a folder of that name
/// meanwhile: that one is never replaced, and the answer says where the old copy is.
pub(super) fn retire(root: &Path, program: &Path, folders: &[PathBuf], files: &[PathBuf], copied: &[Option<Stamp>]) -> Retired {
    retire_with(root, program, folders, files, copied, &mut || ())
}

/// [`retire`], with `renamed` called once the folder has its other name.
pub(super) fn retire_with(
    root: &Path,
    program: &Path,
    folders: &[PathBuf],
    files: &[PathBuf],
    copied: &[Option<Stamp>],
    renamed: &mut dyn FnMut(),
) -> Retired {
    let Some(aside) = set_aside(root) else { return Retired { left: None, at: None } };
    renamed();
    let back = || {
        if put_back(&aside, root) {
            return None;
        }
        log::warn!("the old copy of {} stays as {}: its own name is taken", root.display(), aside.display());
        Some(aside.clone())
    };
    let at_copy = files.iter().zip(copied).find(|(file, _)| file.as_path() == program).and_then(|(_, at_copy)| *at_copy);
    if !files.iter().all(|file| idle(&aside.join(file))) || !remove_unchanged(&aside.join(program), at_copy) {
        return Retired { left: None, at: back() };
    }
    let left = remove_listed(&aside, folders, files, copied);
    // Asked of the folder itself: it can stay with no file in it.
    let stays = left > 0 || std::fs::symlink_metadata(&aside).is_ok();
    Retired { left: Some(left), at: if stays { back() } else { None } }
}

/// Whether no program has `file` loaded. Windows refuses to open for writing a file that runs as
/// a program or is loaded as a library, whatever name its folder has; nothing is written here.
/// It must be the right to write data that is asked for: Windows grants the right to append
/// alone on a loaded file.
/// A file that gives no answer counts as loaded, and so does a read-only file: Windows refuses it
/// for that mark alone, and asking without the mark would change the old copy, which must stay
/// as it was if it is kept. So an old copy with a read-only file is always kept whole.
pub(super) fn idle(file: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    /// Others may read, write and remove the file meanwhile: this asks, it does not hold.
    const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
    /// Opens a link itself instead of the file it points at.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    std::fs::File::options().write(true).share_mode(SHARE_ALL).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(file).is_ok()
}

/// Gives the folder `root` a free name beside it, and returns that name. `None` when it kept its
/// own: something inside it is open, or the folder around it cannot be written.
fn set_aside(root: &Path) -> Option<PathBuf> {
    let free = tempfile::Builder::new().prefix(".moved-").tempdir_in(root.parent()?).ok()?;
    let aside = free.path().to_path_buf();
    free.close().ok()?;
    put_back(root, &aside).then_some(aside)
}

/// Gives the file or folder at `aside` the name `path`, never over one that is there. It is one
/// rename that does not replace, so `path` never holds half a file and `aside` is gone after it.
fn put_back(aside: &Path, path: &Path) -> bool {
    match (aside.to_str(), path.to_str()) {
        (Some(from), Some(to)) => winsafe::MoveFile(from, to).is_ok(),
        // shortcut: a name that is not Unicode cannot be given to that call, so the file gets a
        // second name instead (also never over a file) and loses the first. A disk with no
        // second names keeps it under the other name. Upgrade if such a name is ever reported.
        _ => std::fs::hard_link(aside, path).is_ok() && std::fs::remove_file(aside).is_ok(),
    }
}

/// Removes the old copy: the listed files, then the folders they emptied. Returns how many files
/// stayed. A file that arrived after the listing keeps its folder. A file written after it was
/// copied (`copied` holds each file's stamp at its copy) stays too, and so does one a program
/// has open for writing: the old copy can still be started from a shortcut during the move, and
/// what the app saved then exists nowhere else.
pub(super) fn remove_listed(root: &Path, folders: &[PathBuf], files: &[PathBuf], copied: &[Option<Stamp>]) -> usize {
    remove_listed_with(root, folders, files, copied, &mut remove_unchanged)
}

/// [`remove_listed`] with `remove` taking each file away. What stayed is counted in the old
/// folder itself once the cleanup is over: a file that arrived at any point before then is in
/// the old folder all the same, listed or not.
pub(super) fn remove_listed_with(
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
pub(super) fn files_under(root: &Path) -> usize {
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
