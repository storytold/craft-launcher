//! Where the launcher keeps its own files.

use std::io::Write;
use std::path::PathBuf;

/// The launcher's folders.
#[derive(Clone, Debug)]
pub struct Paths {
    /// Records of what the launcher installed, and tarball installs.
    pub data: PathBuf,
    /// Saved release answers and in-progress downloads.
    pub cache: PathBuf,
}

const DIR: &str = if cfg!(any(target_os = "macos", target_os = "windows")) { "ArtCraft Launcher" } else { "artcraft-launcher" };

impl Paths {
    pub fn new() -> Result<Self, String> {
        if let Some(root) = portable_root() {
            return Ok(Self::under(&root));
        }
        let data = dirs::data_local_dir().ok_or("no per-user data folder on this system")?.join(DIR);
        let cache = dirs::cache_dir().ok_or("no per-user cache folder on this system")?.join(DIR);
        Ok(Self { data, cache })
    }

    /// [`Self::new`] with aliases in the folders the OS (or the portable zip's folder) owns
    /// resolved, such as `/home -> var/home` on Fedora Atomic desktops (Silverblue, Bazzite).
    /// Nightly storage refuses any alias on its path, so it starts from these physical paths;
    /// the launcher's own folder and everything below it are kept as named, so an alias there is
    /// still refused. Stable storage keeps [`Self::new`], so its records stay byte-for-byte.
    pub fn new_resolved() -> Result<Self, String> {
        let (base, own) = match portable_root() {
            Some(root) => (root.parent().ok_or("the portable folder has no parent")?.to_path_buf(), PathBuf::from("ArtCraftLauncherData")),
            None => {
                let data = dirs::data_local_dir().ok_or("no per-user data folder on this system")?;
                let cache = dirs::cache_dir().ok_or("no per-user cache folder on this system")?;
                return Ok(Self { data: resolve_existing(&data).join(DIR), cache: resolve_existing(&cache).join(DIR) });
            }
        };
        Ok(Self::under(&resolve_existing(&base).join(own)))
    }

    /// For tests: everything under one folder.
    pub fn under(root: &std::path::Path) -> Self {
        Self { data: root.join("data"), cache: root.join("cache") }
    }

    /// A versioned namespace. Stable storage and records remain byte-for-byte compatible.
    pub fn for_channel(mut self, channel: artcraft_launcher_core::nightly::InstallChannel) -> Self {
        if channel == artcraft_launcher_core::nightly::InstallChannel::Nightly {
            self.data = self.data.join("pre-release").join("v1");
            self.cache = self.cache.join("pre-release").join("v1");
        }
        self
    }

    /// Where downloads are kept: the folder the person chose in Settings > Storage, else
    /// [`Self::default_downloads`]. Read each time, so a change applies to the next download
    /// without a restart. The Nightly channel has its own data folder and so never has a choice.
    pub fn downloads(&self) -> PathBuf {
        chosen_downloads(&self.data.join(DOWNLOADS_CHOICE)).unwrap_or_else(|| self.default_downloads())
    }

    pub fn default_downloads(&self) -> PathBuf {
        self.cache.join("downloads")
    }

    /// Keeps downloads in a folder of the launcher's own inside `parent` (`None`: the default
    /// again), and returns that folder. It is always a folder only the launcher uses: the cache
    /// is emptied by "Clear cache" and after 30 days, which must never reach the person's files.
    pub fn choose_downloads(&self, parent: Option<&std::path::Path>) -> Result<PathBuf, String> {
        let choice = self.data.join(DOWNLOADS_CHOICE);
        let Some(parent) = parent else {
            match std::fs::remove_file(&choice) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => return Ok(self.default_downloads()),
            }
        };
        let folder = downloads_under(parent)?;
        std::fs::create_dir_all(&folder).map_err(|e| format!("couldn't create {} ({e})", folder.display()))?;
        let text = folder.to_str().ok_or("the folder's path isn't valid Unicode")?;
        write_atomic(&choice, text.as_bytes())?;
        Ok(folder)
    }

    pub fn release_cache(&self) -> PathBuf {
        self.cache.join("releases.json")
    }

    /// The GitHub API requests of the last hour, kept beside the release cache.
    pub fn github_budget(&self) -> PathBuf {
        self.cache.join("github-budget.json")
    }

    /// Each app repo's lifetime download total and when GitHub was last asked for it.
    pub fn download_counts(&self) -> PathBuf {
        self.cache.join("download-counts.json")
    }

    /// The last answer from ArtCraft's release feed, for an instant first paint and as a fallback.
    pub fn feed_cache(&self) -> PathBuf {
        self.cache.join("feed.json")
    }

    /// How long to hold off calling ArtCraft's API (after failures or HTTP 429), across restarts.
    pub fn feed_throttle(&self) -> PathBuf {
        self.cache.join("feed-throttle.json")
    }

    /// A picture of an app's details page, saved after its first download: under the revision of the
    /// pictures repository it was fetched from, so a new revision never reads an old picture.
    pub fn screenshot(&self, app: &str, key: &str) -> PathBuf {
        self.cache.join("screenshots").join(artcraft_launcher_core::details::SCREENSHOTS_REV).join(app).join(format!("{key}.jpg"))
    }

    /// Where the Extensions thumbnail fetched from `url` is kept. The name is the address's
    /// SHA-256, so nothing a catalog sends becomes part of a path.
    pub fn extension_thumbnail(&self, url: &str) -> PathBuf {
        use sha2::{Digest, Sha256};
        self.cache.join("extension-thumbs").join(format!("{:x}", Sha256::digest(url.as_bytes())))
    }

    /// Nightly-only bounded scheduling/result metadata, never release or descriptor bodies.
    pub(crate) fn nightly_checks(&self) -> PathBuf {
        self.data.join("nightly-checks-v1.json")
    }

    pub fn manifest(&self) -> PathBuf {
        self.data.join("installed.json")
    }

    /// The launcher's own log files (`artcraft-launcher.log` and the previous runs').
    pub fn logs(&self) -> PathBuf {
        self.data.join("logs")
    }

    /// Where tarball installs (FreeBSD, Linux without AppImage) are unpacked: `<data>/apps/<app>`.
    pub fn apps(&self) -> PathBuf {
        self.data.join("apps")
    }

    /// The folder an app unpacked in [`Self::apps`] sees as its home: `<data>/apps/<app>/home`.
    /// A Craft App keeps its settings in the XDG folders (`~/.config`, `~/.local/share`,
    /// `~/.cache`), so pointing `HOME` and those variables here keeps every app's configuration
    /// beside it, inside the folder the launcher owns.
    #[cfg(target_os = "linux")]
    pub fn app_home(&self, id: &str) -> PathBuf {
        self.apps().join(id).join("home")
    }
}

/// The file in the data folder that holds the chosen downloads folder, and that folder's name.
const DOWNLOADS_CHOICE: &str = "downloads-folder.txt";
pub const DOWNLOADS_FOLDER: &str = "ArtCraft Launcher downloads";

/// The downloads folder written in `choice`, when it is still usable: an absolute path to an
/// existing folder with the launcher's own name, and not a link. Anything else (a drive that is
/// unplugged, an edited file) falls back to the default, so a download never fails or lands
/// somewhere odd.
fn chosen_downloads(choice: &std::path::Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(choice).ok()?;
    let folder = PathBuf::from(text.trim());
    (folder.is_absolute() && folder.file_name().is_some_and(|name| name == DOWNLOADS_FOLDER) && folder.is_dir() && !is_link(&folder))
        .then_some(folder)
}

/// The launcher's own downloads folder under `parent`, when the launcher may use it: `parent` is
/// a folder there now, and the launcher's folder in it is not a link to somewhere else. Nothing
/// is created or saved; [`Paths::choose_downloads`] does that.
pub fn downloads_under(parent: &std::path::Path) -> Result<PathBuf, String> {
    if !parent.is_absolute() || !parent.is_dir() {
        return Err(format!("{} isn't a folder", parent.display()));
    }
    let folder = parent.join(DOWNLOADS_FOLDER);
    if is_link(&folder) {
        return Err(format!("{} is a link to another folder. Remove it, or choose another folder.", folder.display()));
    }
    Ok(folder)
}

/// Whether `path` itself is a link (a symbolic link, or a Windows junction). The cache is cleared
/// and aged out by the launcher, which must never happen to the folder a link points at.
fn is_link(path: &std::path::Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| linked(&meta))
}

/// Whether `meta`, read without following, is a link: a symbolic link anywhere, and on Windows
/// any reparse point, which covers a junction too.
pub(crate) fn linked(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Writes `bytes` to `path` via a temporary file and a rename, so a crash never leaves half a file.
/// The file is flushed to the disk before the rename, so a power cut after it returns finds the
/// new file whole, not an empty one: a move removes the old copy of an app only once the record
/// naming the new one is written. The folder is flushed too, so the rename itself lasts;
/// a caller that removes something on the strength of that asks [`write_atomic_saved`].
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    write_atomic_saved(path, bytes).map(drop)
}

/// Whether a file that was replaced is sure to outlast a power cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saved {
    Lasting,
    /// The new file is in place, but the disk failed to flush its folder: after a power cut the
    /// old file may be back. Not an error, since the file has been replaced.
    MayRevert,
}

/// [`write_atomic`], saying whether the replacement is sure to last.
pub fn write_atomic_saved(path: &std::path::Path, bytes: &[u8]) -> Result<Saved, String> {
    let dir = path.parent().ok_or("no parent folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {} ({e})", dir.display()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| format!("couldn't create a temporary file in {} ({e})", dir.display()))?;
    tmp.write_all(bytes).map_err(|e| format!("couldn't write {} ({e})", tmp.path().display()))?;
    tmp.as_file().sync_all().map_err(|e| format!("couldn't write {} ({e})", tmp.path().display()))?;
    tmp.persist(path).map_err(|e| format!("couldn't replace {} ({e})", path.display()))?;
    // The file is already whole; a failed flush costs only the rename's durability.
    #[cfg(any(unix, windows))]
    if let Err(e) = flush_folder(dir) {
        log::warn!("couldn't flush {} ({e})", dir.display());
        return Ok(Saved::MayRevert);
    }
    Ok(Saved::Lasting)
}

/// Flushes the names in `dir` to the disk. A disk that does not flush folders at all (some
/// network and FUSE disks) says so, and that answer is not an error: there is nothing to wait for.
#[cfg(unix)]
pub(crate) fn flush_folder(dir: &std::path::Path) -> std::io::Result<()> {
    use rustix::io::Errno;
    let unsupported = |e: &std::io::Error| {
        e.kind() == std::io::ErrorKind::Unsupported
            || Errno::from_io_error(e).is_some_and(|n| n == Errno::INVAL || n == Errno::NOTSUP || n == Errno::OPNOTSUPP)
    };
    std::fs::File::open(dir).and_then(|folder| folder.sync_all()).or_else(|e| if unsupported(&e) { Ok(()) } else { Err(e) })
}

/// Flushes the names in `dir` to the disk. The rename that replaces a file does not wait for the
/// disk on Windows, and flushing the file before it does not cover its new name. Any error counts:
/// a disk that cannot do this has not said that the name lasts.
///
/// The folder is opened with the right to add a folder to it and no more, which is enough for
/// Windows to flush it. Do not ask for the whole right to write: a person who may add folders to
/// the root of the system disk, but no files, is refused that, and the flush would always fail.
#[cfg(windows)]
pub(crate) fn flush_folder(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_ADD_SUBDIRECTORY: u32 = 0x0004;
    // Without it Windows opens no folder at all.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    std::fs::File::options().access_mode(FILE_ADD_SUBDIRECTORY).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir)?.sync_all()
}

/// `path` with the aliases in its longest existing ancestor resolved and the missing rest
/// appended as named. Anything unresolvable (a relative path, a dangling alias, an unreadable
/// folder) is returned unchanged, so the Nightly checks see and refuse it rather than this
/// guessing.
fn resolve_existing(path: &std::path::Path) -> PathBuf {
    if !path.is_absolute() || path.components().any(|part| matches!(part, std::path::Component::CurDir | std::path::Component::ParentDir)) {
        return path.to_path_buf();
    }
    for ancestor in path.ancestors() {
        match std::fs::canonicalize(ancestor) {
            Ok(resolved) => {
                return match path.strip_prefix(ancestor) {
                    Ok(rest) if rest.as_os_str().is_empty() => resolved,
                    Ok(rest) => resolved.join(rest),
                    Err(_) => path.to_path_buf(),
                };
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && std::fs::symlink_metadata(ancestor).is_err() => {}
            Err(_) => return path.to_path_buf(),
        }
    }
    path.to_path_buf()
}

/// Copies all bytes from `src` to `dst` using the caller's buffer instead of `std::io::copy`'s
/// 8 KiB stack buffer, retrying interrupted reads.
pub(crate) fn copy_buffered(
    src: &mut (impl std::io::Read + ?Sized),
    dst: &mut (impl std::io::Write + ?Sized),
    buf: &mut [u8],
) -> std::io::Result<u64> {
    let mut total = 0u64;
    loop {
        match src.read(buf) {
            Ok(0) => return Ok(total),
            Ok(n) => {
                let Some(chunk) = buf.get(..n) else {
                    return Err(std::io::Error::other("read past the buffer"));
                };
                dst.write_all(chunk)?;
                total = total.saturating_add(n as u64);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Portable mode: a `portable.txt` beside the executable keeps everything in
/// `ArtCraftLauncherData` next to it (the Windows portable zip ships one).
pub fn portable_root() -> Option<PathBuf> {
    static ROOT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        dir.join("portable.txt").is_file().then(|| dir.join("ArtCraftLauncherData"))
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_downloads_folder_is_the_launchers_own_and_falls_back_when_gone() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        let picked = root.path().join("Big disk");
        std::fs::create_dir_all(&picked).unwrap();
        assert_eq!(paths.downloads(), paths.default_downloads());

        let chosen = paths.choose_downloads(Some(&picked)).unwrap();
        assert_eq!(chosen.parent(), Some(picked.as_path()), "never the picked folder itself");
        assert_eq!(paths.downloads(), chosen);
        let nightly = paths.clone().for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        assert_eq!(nightly.downloads(), nightly.default_downloads(), "Nightly keeps its own folder");

        std::fs::remove_dir_all(&chosen).unwrap();
        assert_eq!(paths.downloads(), paths.default_downloads(), "the disk went away");
        assert!(paths.choose_downloads(Some(&root.path().join("missing"))).is_err());
        assert!(paths.choose_downloads(Some(std::path::Path::new("relative"))).is_err());

        paths.choose_downloads(Some(&picked)).unwrap();
        std::fs::write(paths.data.join(DOWNLOADS_CHOICE), picked.to_str().unwrap()).unwrap();
        assert_eq!(paths.downloads(), paths.default_downloads(), "an edited file can't point at the person's own folder");
        assert_eq!(paths.choose_downloads(None).unwrap(), paths.default_downloads());
        assert_eq!(paths.downloads(), paths.default_downloads());
    }

    /// A folder flush that always failed would make every move keep its old copy.
    #[cfg(any(windows, unix))]
    #[test]
    fn a_replaced_file_lasts_on_a_disk_that_flushes_folders() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("installed.json");
        for text in ["first", "second"] {
            assert_eq!(write_atomic_saved(&path, text.as_bytes()), Ok(Saved::Lasting));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
        assert!(flush_folder(&root.path().join("missing")).is_err());
    }

    /// Windows lets a person add folders to the root of the system disk, but no files. An app moved
    /// there would always keep its old copy if the flush asked for the right to write files. An
    /// administrator has both rights, so run as one this passes either way.
    #[cfg(windows)]
    #[test]
    fn a_folder_that_takes_only_new_folders_is_flushed() {
        let root = PathBuf::from(format!("{}\\", std::env::var("SystemDrive").unwrap()));
        flush_folder(&root).unwrap();
    }

    #[cfg(any(windows, unix))]
    #[test]
    fn a_link_is_never_the_downloads_folder() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        let (picked, theirs) = (root.path().join("Big disk"), root.path().join("their files"));
        std::fs::create_dir_all(&picked).unwrap();
        std::fs::create_dir_all(&theirs).unwrap();
        let link = picked.join(DOWNLOADS_FOLDER);
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd.exe").args(["/C", "mklink", "/J"]).arg(&link).arg(&theirs).status().unwrap().success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(&theirs, &link).unwrap();

        assert!(paths.choose_downloads(Some(&picked)).is_err(), "a link is not chosen");
        assert_eq!(paths.downloads(), paths.default_downloads());
        // A choice saved before the link was put there is not used either.
        std::fs::create_dir_all(&paths.data).unwrap();
        std::fs::write(paths.data.join(DOWNLOADS_CHOICE), link.to_str().unwrap()).unwrap();
        assert_eq!(paths.downloads(), paths.default_downloads());
    }

    #[test]
    fn nightly_paths_do_not_alias_stable_records_downloads_or_apps() {
        use artcraft_launcher_core::nightly::InstallChannel;
        let root = tempfile::tempdir().unwrap();
        let stable = Paths::under(root.path());
        let nightly = stable.clone().for_channel(InstallChannel::Nightly);
        assert_ne!(stable.manifest(), nightly.manifest());
        assert_ne!(stable.downloads(), nightly.downloads());
        assert_ne!(stable.apps(), nightly.apps());
        assert!(nightly.data.starts_with(&stable.data));
        assert!(nightly.cache.starts_with(&stable.cache));
        assert_eq!(stable.clone().for_channel(InstallChannel::Stable).manifest(), stable.manifest());
        assert!(!nightly.data.exists(), "choosing a namespace never creates or removes data");
    }

    /// Fedora Atomic desktops link `/home` to `var/home`: an alias above the launcher's own
    /// folder is resolved, so Nightly storage is usable there, while one inside it still is not.
    #[cfg(unix)]
    #[test]
    fn an_os_alias_above_the_launcher_folder_is_resolved_but_one_inside_it_is_kept() {
        use artcraft_launcher_core::nightly::InstallChannel;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("var/home/user/.local/share")).unwrap();
        std::os::unix::fs::symlink("var/home", root.join("home")).unwrap();
        let share = root.join("home/user/.local/share");
        let resolved = resolve_existing(&share.join(DIR));
        assert_eq!(resolved, root.join("var/home/user/.local/share").join(DIR));
        let paths = Paths { data: resolved.clone(), cache: resolved.join("cache") }.for_channel(InstallChannel::Nightly);
        assert!(crate::nightly_profile::validate_paths(&paths).is_ok(), "a resolved OS alias is accepted");
        let raw = Paths { data: share.join(DIR), cache: share.join(DIR).join("cache") }.for_channel(InstallChannel::Nightly);
        assert!(crate::nightly_profile::validate_paths(&raw).is_err(), "an unresolved alias is still refused");

        let real = root.join("elsewhere");
        std::fs::create_dir(&real).unwrap();
        let own = root.join("var/home/user/.local/share").join(DIR);
        std::os::unix::fs::symlink(&real, &own).unwrap();
        let aliased = Paths { data: resolve_existing(&share).join(DIR), cache: resolve_existing(&share).join(DIR).join("c") }
            .for_channel(InstallChannel::Nightly);
        assert!(crate::nightly_profile::validate_paths(&aliased).is_err(), "an alias of the launcher's own folder is refused");
    }

    #[test]
    fn resolving_leaves_missing_relative_and_dangling_paths_alone() {
        assert_eq!(resolve_existing(std::path::Path::new("relative/dir")), PathBuf::from("relative/dir"));
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        assert_eq!(resolve_existing(&root.join("missing/deeper")), root.join("missing/deeper"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("nowhere"), root.join("dangling")).unwrap();
            assert_eq!(resolve_existing(&root.join("dangling/x")), root.join("dangling/x"));
        }
    }

    #[test]
    fn atomic_write_does_not_overwrite_an_unrelated_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("installed.json");
        let unrelated = path.with_extension("tmp");
        std::fs::write(&unrelated, b"another writer's data").unwrap();
        write_atomic(&path, b"new manifest").unwrap();
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"another writer's data");
        assert_eq!(std::fs::read(&path).unwrap(), b"new manifest");
    }

    #[test]
    fn atomic_write_replaces_a_complete_file_and_cleans_up_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("installed.json");
        std::fs::write(&path, b"old manifest").unwrap();
        write_atomic(&path, b"new manifest").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new manifest");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        let blocked = dir.path().join("directory.json");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("keep.txt"), b"keep").unwrap();
        assert!(write_atomic(&blocked, b"replacement").is_err());
        assert_eq!(std::fs::read(blocked.join("keep.txt")).unwrap(), b"keep");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_does_not_follow_a_temporary_file_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("installed.json");
        let victim = dir.path().join("unrelated.txt");
        std::fs::write(&victim, b"keep this file").unwrap();
        std::os::unix::fs::symlink(&victim, path.with_extension("tmp")).unwrap();
        write_atomic(&path, b"new manifest").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep this file");
        assert_eq!(std::fs::read(&path).unwrap(), b"new manifest");
    }
}
