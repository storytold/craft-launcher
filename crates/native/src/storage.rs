//! The numbers Settings > Storage shows: how much room a folder takes, how much a disk has left,
//! and which folder counts as "the app" for an installed copy.
//!
//! Invariants: nothing here follows a link (a junction inside an app folder must not pull another
//! disk into the count), and a walk stops at [`MAX_ENTRIES`], so a wrong folder cannot stall the
//! launcher. Sizes are what the files hold, not what the disk allocates for them.

use std::path::{Path, PathBuf};

/// A walk gives up after this many files and folders. An app has a few thousand.
const MAX_ENTRIES: usize = 400_000;

/// How this system lays out an installed app, for [`measured_path`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Each app has its own folder, and the recorded location is the program inside it.
    Windows,
    /// The app is a bundle (`Name.app`), and the recorded location is the bundle or inside it.
    MacOs,
    /// The recorded location is one file (an AppImage), or a program a package put among others.
    Other,
}

/// The layout of the system the launcher runs on.
pub const LAYOUT: Layout = if cfg!(windows) {
    Layout::Windows
} else if cfg!(target_os = "macos") {
    Layout::MacOs
} else {
    Layout::Other
};

/// The file or folder whose size stands for the app installed at `location`. `own_apps` is where
/// the launcher unpacks apps itself (`Paths::apps`): a location in there counts its whole folder.
// shortcut: on Linux a package's files outside the program (in /usr/share) are not counted;
// ask the package manager for the installed size if that number is ever wanted.
pub fn measured_path(location: &Path, layout: Layout, own_apps: &Path) -> PathBuf {
    if let Ok(inside) = location.strip_prefix(own_apps)
        && let Some(app) = inside.components().next()
    {
        return own_apps.join(app);
    }
    match layout {
        // A program straight in a drive's root or in a folder of many apps has no folder of its own.
        Layout::Windows => match location.parent() {
            Some(folder) if folder.parent().is_some_and(|above| above.parent().is_some()) => folder.to_path_buf(),
            _ => location.to_path_buf(),
        },
        Layout::MacOs => location.ancestors().find(|path| path.extension().is_some_and(|e| e == "app")).unwrap_or(location).to_path_buf(),
        Layout::Other => location.to_path_buf(),
    }
}

/// The bytes held by the file at `path`, or by every file under the folder at `path`.
pub fn tree_size(path: &Path) -> u64 {
    walk_tree_size(path).0
}

/// Returns a size only if every entry was readable and the traversal stayed within its budget.
pub fn tree_size_checked(path: &Path) -> Option<u64> {
    let (total, complete) = walk_tree_size(path);
    complete.then_some(total)
}

fn walk_tree_size(path: &Path) -> (u64, bool) {
    let mut total = 0;
    let mut complete = true;
    let mut pending = vec![path.to_path_buf()];
    let mut seen = 0usize;
    while let Some(next) = pending.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&next) else {
            complete = false;
            continue;
        };
        seen += 1;
        if seen > MAX_ENTRIES {
            return (total, false);
        }
        if meta.is_file() {
            total += meta.len();
        } else if meta.is_dir() {
            match std::fs::read_dir(&next) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry) => pending.push(entry.path()),
                            Err(_) => complete = false,
                        }
                    }
                }
                Err(_) => complete = false,
            }
        }
    }
    (total, complete)
}

/// The nearest folder at or above `path` that exists: a disk is asked about a folder on it, and
/// an install folder may not have been made yet.
pub fn existing_folder(path: &Path) -> Option<&Path> {
    path.ancestors().find(|folder| folder.is_dir())
}

/// The room left for this account on the disk that holds `path`, and the disk's size, in bytes.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let folder = existing_folder(path)?;
    #[cfg(windows)]
    {
        let (mut free, mut total) = (0u64, 0u64);
        winsafe::GetDiskFreeSpaceEx(folder.to_str(), Some(&mut free), Some(&mut total), None).ok()?;
        Some((free, total))
    }
    #[cfg(unix)]
    {
        let stat = rustix::fs::statvfs(folder).ok()?;
        Some((stat.f_bavail.saturating_mul(stat.f_frsize), stat.f_blocks.saturating_mul(stat.f_frsize)))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = folder;
        None
    }
}

/// Whether `a` and `b` are on one disk, so that removing what is at one makes room at the other.
/// Each is read by the nearest folder that exists.
///
/// A disk is known by where Windows says it is mounted, so a disk mounted as a folder of another
/// (`C:\Mount\Data`) is told from the disk around it. Windows gives no answer for a disk that is
/// not there, or a path too long for the call, and for a network share it names only the share,
/// which can hold folders of several disks. Such a path is on no known disk, so it is never
/// taken to share one: the caller then checks the free space as for two disks.
#[cfg(windows)]
pub fn same_disk(a: &Path, b: &Path) -> bool {
    fn disk(path: &Path) -> Option<String> {
        let real = existing_folder(path).and_then(|folder| dunce::canonicalize(folder).ok()).unwrap_or_else(|| path.to_path_buf());
        // Asked only about a path that names its disk: Windows reads any other from the folder
        // the launcher happens to run in. A drive letter mapped to a share reads as the share here.
        let std::path::Component::Prefix(prefix) = real.components().next()? else { return None };
        if !matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)) {
            return None;
        }
        let mounted = winsafe::GetVolumePathName(real.to_str()?).ok()?;
        Some(mounted.trim_end_matches('\\').to_uppercase())
    }
    matches!((disk(a), disk(b)), (Some(a), Some(b)) if a == b)
}

/// Removes the downloads the launcher is not writing right now: paused and unfinished files, and
/// finished ones kept after an install that failed. Files touched in the last minute stay, as in
/// the launcher's own clean-up, so a running download is never cut.
///
/// An error says how many files could not be removed, or that the folder could not be read, so
/// the caller does not report a cache that is still there as cleared.
pub fn clear_downloads(downloads: &Path) -> Result<(), String> {
    match crate::http::try_clean_downloads(downloads, std::time::Duration::ZERO, std::time::Duration::ZERO) {
        Ok(0) => Ok(()),
        Ok(refused) => Err(format!("{refused} files could not be removed")),
        Err(why) => Err(format!("{} could not be read: {why}", downloads.display())),
    }
}

/// Copies every download in `from` into `to` and returns the names copied. Nothing is removed:
/// the caller switches the launcher to `to` first and removes the originals after
/// ([`remove_moved`]), so a move that stops part way leaves one complete folder in use.
/// Links and folders are skipped.
///
/// A name already in `to` counts as copied only when it holds the same bytes. Anything else of
/// that name is someone else's file: the move is refused before a single file is copied, since
/// carrying on would leave the launcher reading that file as its download while the caller
/// removes the real one.
///
/// A `from` that is not there holds no downloads. One that cannot be listed, or an entry in it
/// that cannot be read, is an error before anything is copied: it is not proof that there is
/// nothing to move, and the caller must not switch folders on it.
pub fn copy_downloads(from: &Path, to: &Path) -> Result<Vec<std::ffi::OsString>, String> {
    let unread = |e: std::io::Error| format!("couldn't read {} ({e})", from.display());
    let mut files = Vec::new();
    match std::fs::read_dir(from) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(unread)?;
                if entry.file_type().map_err(unread)?.is_file() {
                    files.push(entry);
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(unread(e)),
    }
    std::fs::create_dir_all(to).map_err(|e| format!("couldn't create {} ({e})", to.display()))?;
    for entry in &files {
        let target = to.join(entry.file_name());
        if std::fs::symlink_metadata(&target).is_ok()
            && !same_contents(&entry.path(), &target).map_err(|e| format!("couldn't read {} ({e})", target.display()))?
        {
            return Err(format!("{} already holds a different {}", to.display(), entry.file_name().to_string_lossy()));
        }
    }
    let mut copied = Vec::new();
    for entry in files {
        let name = entry.file_name();
        let target = to.join(&name);
        if std::fs::symlink_metadata(&target).is_err() {
            // Under a temporary name first: a copy cut short must not look like a finished download.
            let temp = tempfile::NamedTempFile::new_in(to).map_err(|e| e.to_string())?;
            std::fs::copy(entry.path(), temp.path()).map_err(|e| format!("couldn't copy {} ({e})", entry.path().display()))?;
            temp.persist_noclobber(&target).map_err(|e| e.to_string())?;
        }
        copied.push(name);
    }
    Ok(copied)
}

/// Whether the ordinary file `b` holds the same bytes as the file `a`.
fn same_contents(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::io::BufRead;
    let (meta_a, meta_b) = (std::fs::symlink_metadata(a)?, std::fs::symlink_metadata(b)?);
    if !meta_b.is_file() || meta_a.len() != meta_b.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (std::io::BufReader::new(std::fs::File::open(a)?), std::io::BufReader::new(std::fs::File::open(b)?));
    loop {
        let (left, right) = (a.fill_buf()?, b.fill_buf()?);
        let count = left.len().min(right.len());
        if count == 0 {
            return Ok(left.is_empty() && right.is_empty());
        }
        if left.get(..count) != right.get(..count) {
            return Ok(false);
        }
        a.consume(count);
        b.consume(count);
    }
}

/// Whether `a` and `b` are one folder, however each path is spelled: another letter case, a
/// short name, `..`, or a link or junction on the way. A folder that is not there yet is
/// compared by its parent and its name. Two paths that cannot be resolved are not the same.
// shortcut: paths are resolved, not compared by volume and file id, so two drive letters mapped
// to one network share read as different folders; compare ids if that is ever reported.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    // Windows resolves without the `\\?\` prefix, as the rest of the crate does; `dunce` is a
    // Windows-only dependency, and elsewhere the standard call gives the same answer.
    #[cfg(windows)]
    use dunce::canonicalize;
    #[cfg(not(windows))]
    use std::fs::canonicalize;
    fn real(path: &Path) -> Option<PathBuf> {
        match canonicalize(path) {
            Ok(real) => Some(real),
            Err(_) => Some(canonicalize(path.parent()?).ok()?.join(path.file_name()?)),
        }
    }
    matches!((real(a), real(b)), (Some(a), Some(b)) if a == b)
}

/// Removes from `from` the files [`copy_downloads`] copied. A file that could not be removed
/// stays; the launcher no longer reads that folder.
pub fn remove_moved(from: &Path, names: &[std::ffi::OsString]) {
    for name in names {
        let _ = std::fs::remove_file(from.join(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn folders_on_one_disk_are_told_from_folders_on_two() {
        let root = tempfile::tempdir().unwrap();
        let (app, picked) = (root.path().join("app"), root.path().join("picked"));
        std::fs::create_dir_all(&app).unwrap();
        assert!(same_disk(&app, &picked.join("not there yet")), "a folder that is not there yet is on its parent's disk");
        // A drive letter this machine does not use, in either case, and a network share.
        let used = winsafe::GetLogicalDrives();
        let other = ('A'..='Z').zip(0..).find(|(_, bit)| used & (1 << bit) == 0).unwrap().0;
        assert!(!same_disk(&app, Path::new(&format!(r"{other}:\Apps"))));
        // Windows gives no answer about a disk that is not there: not known to be one disk.
        assert!(!same_disk(Path::new(&format!(r"{other}:\Apps")), Path::new(&format!(r"{}:\Else", other.to_ascii_lowercase()))));
        assert!(!same_disk(&app, Path::new(r"\\server\share\Apps")));
        let share = Path::new(r"\\server\share\Apps");
        assert!(!same_disk(share, share), "one share can hold folders of several disks");
        assert!(!same_disk(Path::new("relative"), Path::new("relative")), "a path with no disk is on none");
    }

    #[test]
    fn a_move_copies_first_and_removes_only_what_it_copied() {
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (root.path().join("from"), root.path().join("to"));
        std::fs::create_dir_all(from.join("folder")).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("a.msi"), b"new").unwrap();
        std::fs::write(from.join("b.msi"), b"left by an earlier move").unwrap();
        std::fs::write(to.join("b.msi"), b"left by an earlier move").unwrap();

        let copied = copy_downloads(&from, &to).unwrap();
        assert!(from.join("a.msi").exists(), "nothing is removed until the switch");
        assert_eq!(std::fs::read(to.join("a.msi")).unwrap(), b"new");
        assert_eq!(copied.len(), 2, "the same file already there counts as copied");
        std::fs::write(from.join("late.msi"), b"arrived during the move").unwrap();
        remove_moved(&from, &copied);
        assert!(!from.join("a.msi").exists() && from.join("late.msi").exists() && from.join("folder").exists());
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 2, "no temporary file is left");
    }

    #[test]
    fn a_different_file_of_the_same_name_stops_the_move_before_anything_is_copied() {
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (root.path().join("from"), root.path().join("to"));
        for folder in [&from, &to] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(from.join("a.msi"), b"ours").unwrap();
        std::fs::write(from.join("b.msi"), b"our installer").unwrap();
        // The same length, so only the bytes tell them apart.
        std::fs::write(to.join("b.msi"), b"not installer").unwrap();

        let refused = copy_downloads(&from, &to).unwrap_err();
        assert!(refused.contains("b.msi"), "{refused}");
        assert!(!to.join("a.msi").exists(), "nothing was copied");
        assert_eq!(std::fs::read(to.join("b.msi")).unwrap(), b"not installer");
        assert_eq!(std::fs::read(from.join("b.msi")).unwrap(), b"our installer", "the caller never gets to remove it");

        // A folder of that name is not our download either.
        std::fs::remove_file(to.join("b.msi")).unwrap();
        std::fs::create_dir(to.join("b.msi")).unwrap();
        assert!(copy_downloads(&from, &to).is_err());
    }

    #[test]
    fn a_source_that_cannot_be_listed_stops_the_move_and_a_missing_one_is_empty() {
        let root = tempfile::tempdir().unwrap();
        let to = root.path().join("to");
        assert_eq!(copy_downloads(&root.path().join("never made"), &to), Ok(Vec::new()));

        // Something is there, and it cannot be listed as a folder.
        let from = root.path().join("from");
        std::fs::write(&from, b"not a folder").unwrap();
        let other = root.path().join("other");
        assert!(copy_downloads(&from, &other).is_err());
        assert!(!other.exists(), "nothing is made for a move that is refused");
    }

    #[test]
    fn one_folder_is_the_same_folder_however_its_path_is_spelled() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Big disk").join("downloads");
        std::fs::create_dir_all(folder.join("inner")).unwrap();
        assert!(same_folder(&folder, &folder.join("inner").join("..")));
        assert!(same_folder(&root.path().join("Big disk").join("new"), &folder.join("..").join("new")), "not there yet: by parent and name");
        assert!(!same_folder(&folder, &folder.join("inner")));
        assert!(!same_folder(&folder, &root.path().join("missing").join("downloads")), "unresolved is not the same");
        #[cfg(windows)]
        assert!(same_folder(&folder, &root.path().join("BIG DISK").join("DOWNLOADS")), "Windows paths ignore case");
        #[cfg(unix)]
        {
            let link = root.path().join("link");
            std::os::unix::fs::symlink(&folder, &link).unwrap();
            assert!(same_folder(&folder, &link));
        }
    }

    #[test]
    fn the_measured_path_is_the_apps_own_folder_never_a_shared_one() {
        let own = Path::new("data").join("apps");
        // A root this platform parses as one, so the test means the same on every runner.
        let root = Path::new(if cfg!(windows) { "C:\\" } else { "/" });
        let windows = root.join("Program Files").join("ArtCraft").join("PhotoCraft");
        assert_eq!(measured_path(&windows.join("photocraft.exe"), Layout::Windows, &own), windows);
        let loose = root.join("Tools").join("photocraft.exe");
        assert_eq!(measured_path(&loose, Layout::Windows, &own), loose, "a folder straight under the root is shared");

        let bundle = Path::new("/Applications").join("PhotoCraft.app");
        assert_eq!(measured_path(&bundle.join("Contents").join("MacOS").join("photocraft"), Layout::MacOs, &own), bundle);
        let packaged = Path::new("/usr").join("bin").join("photocraft");
        assert_eq!(measured_path(&packaged, Layout::Other, &own), packaged, "never all of /usr/bin");
        assert_eq!(measured_path(&own.join("wordcraft").join("bin").join("wordcraft"), Layout::Other, &own), own.join("wordcraft"));
    }

    #[test]
    fn a_tree_is_the_sum_of_its_files_and_a_file_is_itself() {
        let root = tempfile::tempdir().unwrap();
        let deep = root.path().join("a").join("b");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(root.path().join("one"), [0u8; 10]).unwrap();
        std::fs::write(deep.join("two"), [0u8; 32]).unwrap();
        assert_eq!(tree_size(root.path()), 42);
        assert_eq!(tree_size(&deep.join("two")), 32);
        assert_eq!(tree_size(&root.path().join("missing")), 0);
    }

    #[test]
    fn a_disk_is_asked_through_the_nearest_folder_that_exists() {
        let root = tempfile::tempdir().unwrap();
        let not_yet = root.path().join("Apps").join("ArtCraft");
        assert_eq!(existing_folder(&not_yet), Some(root.path()));
        let (free, total) = disk_space(&not_yet).unwrap();
        assert!(total > 0 && free <= total);
    }

    #[test]
    fn clearing_keeps_a_download_that_is_being_written() {
        let root = tempfile::tempdir().unwrap();
        let (old, fresh) = (root.path().join("old.msi"), root.path().join("fresh.msi.10.part"));
        std::fs::write(&old, b"x").unwrap();
        std::fs::write(&fresh, b"x").unwrap();
        let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(earlier).unwrap();
        assert!(clear_downloads(root.path()).is_ok());
        assert!(!old.exists() && fresh.exists());
    }

    /// Clear cache must not say "cleared" about a folder it could not look into.
    #[test]
    fn a_folder_that_cannot_be_read_is_an_error_and_a_missing_one_is_not() {
        let root = tempfile::tempdir().unwrap();
        assert!(clear_downloads(&root.path().join("never-made")).is_ok());
        // A file where the folder should be: reading it as a folder fails on every platform.
        let blocked = root.path().join("downloads");
        std::fs::write(&blocked, b"x").unwrap();
        assert!(clear_downloads(&blocked).is_err());
    }
}
