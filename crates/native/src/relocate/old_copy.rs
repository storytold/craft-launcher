//! Removing the old copy after a portable move on Windows. Invariants (see also [`super`]):
//! - Only a file that still has the size and time it was copied with is removed. One written
//!   since, or open for writing, stays: what the app saved then exists nowhere else.
//! - A file is set aside under a name of this move's own before it is checked, so a file another
//!   program puts at its path afterwards is never the one removed.
//! - Folders are removed only when empty, never as a tree.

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
/// goes back to `path`, without replacing one that has arrived there since.
pub(super) fn remove_unchanged(path: &Path, at_copy: Option<Stamp>) -> bool {
    remove_unchanged_with(path, at_copy, &mut || ())
}

/// [`remove_unchanged`], with `set_aside` called once the file has its other name: the moment
/// from which a file put at `path` is someone else's.
pub(super) fn remove_unchanged_with(path: &Path, at_copy: Option<Stamp>, set_aside: &mut dyn FnMut()) -> bool {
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
pub(super) fn put_back(aside: &Path, path: &Path) -> bool {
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
