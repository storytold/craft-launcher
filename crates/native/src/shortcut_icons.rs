//! A custom app icon on the person's own shortcuts: Windows `.lnk` files on their Desktop and in
//! their Start menu, and on Linux the menu entry the launcher wrote for an AppImage.
//!
//! Why it is built this way (do not "simplify" these away):
//! - No script interpreter and no shell COM call. A `.lnk` is written whole by the pure-Rust
//!   `mslnk` writer, as the Desktop shortcut already is (antivirus incident, craft-launcher#974).
//! - Current user only. Shortcuts every account shares (`ProgramData`, the Public desktop,
//!   `/usr/share/applications`) are never written: that needs elevation, which is a separate,
//!   gated change. They are only looked at, so the UI can say why nothing changed.
//! - A shortcut is rewritten only when it is named after the app, opens the app's installed
//!   program, takes no arguments and is not a Windows Installer advertised shortcut. `mslnk`
//!   cannot edit a field in place, so anything else would lose data.
//! - The first rewrite keeps what was there (`backups/<app>/`), and [`restore`] puts it back.
//!
//! The decisions are pure functions, tested on every platform; only the two `cfg` blocks write.

use std::path::{Path, PathBuf};

use artcraft_launcher_core::CraftApp;
use sha2::{Digest, Sha256};

/// Whether this platform has shortcuts this module can change.
pub const SUPPORTED: bool = cfg!(any(windows, target_os = "linux"));

/// What [`apply`] did for one app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// At least one of the person's own shortcuts now shows the icon.
    Updated,
    /// The app's only shortcuts are shared by every account, so none was changed.
    Shared,
    /// The app has no shortcut this module may change.
    NoneFound,
}

/// A shortcut larger than this is not one the launcher or an installer wrote.
const MAX_SHORTCUT: u64 = 1024 * 1024;
/// MS-SHLINK header: its size field, and where the link flags are.
const LNK_HEADER: usize = 0x4C;
const LNK_FLAGS_AT: usize = 0x14;
const HAS_ARGUMENTS: u32 = 0x20;
const HAS_DARWIN_ID: u32 = 0x1000;

/// Whether `haystack` holds `needle` as ASCII or as UTF-16LE text, ignoring ASCII case. A path
/// stored only in a non-UTF-8 ANSI code page is not found, which leaves that shortcut alone.
pub fn mentions(haystack: &[u8], needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let lower = haystack.to_ascii_lowercase();
    let narrow = needle.as_bytes().to_ascii_lowercase();
    let wide: Vec<u8> = needle.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>().to_ascii_lowercase();
    let holds = |n: &[u8]| lower.windows(n.len()).any(|w| w == n);
    holds(&narrow) || holds(&wide)
}

/// Whether the `.lnk` in `bytes` opens `exe`: it names the program file and its folder.
pub fn points_at(bytes: &[u8], exe: &Path) -> bool {
    // A shortcut stores a Windows path, so the split is on a Windows separator on every host:
    // `Path` on Linux reads a whole `C:\...` path as one name with no folder.
    let split = exe.to_str().and_then(|text| text.rsplit_once(['\\', '/']));
    matches!(split, Some((folder, name)) if mentions(bytes, name) && mentions(bytes, folder))
}

/// Whether the `.lnk` in `bytes` can be written again without losing anything: a shell link that
/// opens `exe`, with no arguments and not advertised by the Windows Installer.
pub fn rewritable(bytes: &[u8], exe: &Path) -> bool {
    let field = |at: usize| bytes.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
    let (Some(size), Some(flags)) = (field(0), field(LNK_FLAGS_AT)) else { return false };
    size as usize == LNK_HEADER && bytes.len() >= LNK_HEADER && flags & (HAS_ARGUMENTS | HAS_DARWIN_ID) == 0 && points_at(bytes, exe)
}

/// The value of `Icon=` in the `[Desktop Entry]` group of a menu entry.
pub fn desktop_icon(text: &str) -> Option<&str> {
    let mut in_group = false;
    for line in text.lines() {
        if line.starts_with('[') {
            in_group = line.trim() == "[Desktop Entry]";
        } else if in_group && let Some(value) = line.strip_prefix("Icon=") {
            return Some(value);
        }
    }
    None
}

/// `text` with the `[Desktop Entry]` group's `Icon=` set to `icon`, or taken out for `None`.
/// Other lines and groups are kept as they are.
pub fn with_desktop_icon(text: &str, icon: Option<&str>) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let (mut in_group, mut pending) = (false, icon);
    for line in text.lines() {
        if line.starts_with('[') {
            if in_group && let Some(icon) = pending.take() {
                out.push_str(&format!("Icon={icon}\n"));
            }
            in_group = line.trim() == "[Desktop Entry]";
        } else if in_group && line.starts_with("Icon=") {
            if let Some(icon) = pending.take() {
                out.push_str(&format!("Icon={icon}\n"));
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if in_group && let Some(icon) = pending {
        out.push_str(&format!("Icon={icon}\n"));
    }
    out
}

/// Every file called `name` (ASCII case ignored) in `dir` and up to `depth` folders below it.
/// Links are not followed and not returned.
pub fn find_named(dir: &Path, name: &str, depth: u8, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_file() && entry.file_name().to_str().is_some_and(|n| n.eq_ignore_ascii_case(name)) {
            out.push(entry.path());
        } else if kind.is_dir() && depth > 0 {
            find_named(&entry.path(), name, depth - 1, out);
        }
    }
}

/// Where what `shortcut` held before its first rewrite is kept.
fn backup_path(backups: &Path, app: &CraftApp, shortcut: &Path) -> PathBuf {
    let digest = Sha256::digest(shortcut.to_string_lossy().as_bytes());
    let name: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    backups.join(app.id).join(name)
}

/// The bytes of `path` when it is an ordinary file of a shortcut's size.
fn read_small(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.len() <= MAX_SHORTCUT).then(|| std::fs::read(path).ok()).flatten()
}

/// Replaces `path` with `bytes` in one step, so a shortcut is never left half written.
fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let parent = path.parent().ok_or("the shortcut has no folder")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(bytes).map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

/// Keeps `old` as the backup of `shortcut`, unless one is already kept (then `old` is our own
/// earlier rewrite, not the original).
fn keep_backup(backups: &Path, app: &CraftApp, shortcut: &Path, old: &[u8]) -> Result<(), String> {
    let backup = backup_path(backups, app, shortcut);
    if backup.exists() {
        return Ok(());
    }
    let folder = backup.parent().ok_or("no backup folder")?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    std::fs::write(&backup, old).map_err(|e| e.to_string())
}

fn forget_backups(backups: &Path, app: &CraftApp) {
    let _ = std::fs::remove_dir_all(backups.join(app.id));
}

/// A new `.lnk` that opens `exe` from its own folder, showing `icon` or, for `None`, the
/// program's own icon.
#[cfg(windows)]
fn lnk_bytes(exe: &Path, icon: Option<&str>, scratch: &Path) -> Result<Vec<u8>, String> {
    // mslnk panics on a path that is not Unicode.
    if exe.to_str().is_none() {
        return Err("path isn't valid Unicode".into());
    }
    let mut link = mslnk::ShellLink::new(exe).map_err(|e| e.to_string())?;
    link.set_working_dir(exe.parent().and_then(Path::to_str).map(str::to_string));
    link.set_icon_location(icon.map(str::to_string));
    std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let folder = tempfile::tempdir_in(scratch).map_err(|e| e.to_string())?;
    let file = folder.path().join("shortcut.lnk");
    link.create_lnk(&file).map_err(|e| e.to_string())?;
    std::fs::read(&file).map_err(|e| e.to_string())
}

/// The person's own shortcut folders, each with how deep to look: the Desktop itself, and the
/// Start menu with its folders.
#[cfg(windows)]
fn own_folders() -> Vec<(PathBuf, u8)> {
    let start = dirs::data_dir().map(|d| d.join("Microsoft").join("Windows").join("Start Menu").join("Programs"));
    dirs::desktop_dir().map(|d| (d, 0)).into_iter().chain(start.map(|d| (d, 3))).collect()
}

/// The folders every account shares. Read only, never written.
#[cfg(windows)]
fn shared_folders() -> Vec<(PathBuf, u8)> {
    let start = std::env::var_os("ProgramData").map(|d| PathBuf::from(d).join("Microsoft").join("Windows").join("Start Menu").join("Programs"));
    let desktop = std::env::var_os("PUBLIC").map(|d| PathBuf::from(d).join("Desktop"));
    desktop.map(|d| (d, 0)).into_iter().chain(start.map(|d| (d, 3))).collect()
}

#[cfg(windows)]
fn shortcuts_in(folders: &[(PathBuf, u8)], app: &CraftApp) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for (folder, depth) in folders {
        find_named(folder, &format!("{}.lnk", app.name), *depth, &mut found);
    }
    found
}

#[cfg(windows)]
fn apply_in(own: &[(PathBuf, u8)], shared: &[(PathBuf, u8)], app: &CraftApp, exe: &Path, icon: &Path, backups: &Path) -> Result<Outcome, String> {
    let exe = dunce::canonicalize(exe).map_err(|e| e.to_string())?;
    let icon = icon.to_str().ok_or("the icon path isn't valid Unicode")?;
    let mut updated = false;
    for shortcut in shortcuts_in(own, app) {
        let Some(old) = read_small(&shortcut) else { continue };
        if !rewritable(&old, &exe) {
            continue;
        }
        keep_backup(backups, app, &shortcut, &old)?;
        replace(&shortcut, &lnk_bytes(&exe, Some(icon), backups)?)?;
        updated = true;
    }
    Ok(if updated {
        Outcome::Updated
    } else if shortcuts_in(shared, app).is_empty() {
        Outcome::NoneFound
    } else {
        Outcome::Shared
    })
}

#[cfg(windows)]
fn restore_in(own: &[(PathBuf, u8)], app: &CraftApp, exe: Option<&Path>, backups: &Path) -> Result<(), String> {
    let exe = exe.and_then(|exe| dunce::canonicalize(exe).ok());
    for shortcut in shortcuts_in(own, app) {
        let Some(original) = read_small(&backup_path(backups, app, &shortcut)) else { continue };
        match &exe {
            // The app moved since the backup (an update to another folder): the old bytes would
            // open the old place, so write a plain shortcut to where the app is now.
            Some(exe) if !points_at(&original, exe) => replace(&shortcut, &lnk_bytes(exe, None, backups)?)?,
            _ => replace(&shortcut, &original)?,
        }
    }
    forget_backups(backups, app);
    Ok(())
}

/// [`retarget`] in the shortcut folders `own`.
#[cfg(windows)]
fn retarget_in(own: &[(PathBuf, u8)], app: &CraftApp, old: &Path, new: &Path, scratch: &Path) -> usize {
    // Records keep the `\\?\` form of a path; a shortcut holds the plain one.
    let (old, new) = (dunce::simplified(old), dunce::simplified(new));
    let mut changed = 0;
    for shortcut in shortcuts_in(own, app) {
        let opens_old = read_small(&shortcut).is_some_and(|bytes| rewritable(&bytes, old));
        if opens_old && lnk_bytes(new, None, scratch).and_then(|bytes| replace(&shortcut, &bytes)).is_ok() {
            changed += 1;
        }
    }
    changed
}

/// After `app` moved from the program `old` to `new`: the person's own shortcuts that opened
/// `old` open `new`, and the number changed is returned. The same rule as [`apply`] decides
/// which shortcuts are the launcher's to write; any other keeps pointing at the old place. A
/// custom icon on the shortcut goes back on at the next sync. Best effort: a shortcut that
/// cannot be written never fails the move. On Linux the menu entry is written again by the
/// install code, so there is nothing to do here.
pub fn retarget(app: &CraftApp, old: &Path, new: &Path, scratch: &Path) -> usize {
    #[cfg(windows)]
    {
        retarget_in(&own_folders(), app, old, new, scratch)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, old, new, scratch);
        0
    }
}

/// The menu entry the launcher writes for `app`'s AppImage, and the system-wide one a package
/// would install.
#[cfg(target_os = "linux")]
fn desktop_files(app: &CraftApp) -> (Option<PathBuf>, PathBuf) {
    let name = format!("{}.desktop", app.bundle_id());
    (dirs::data_dir().map(|d| d.join("applications").join(&name)), Path::new("/usr/share/applications").join(name))
}

/// Shows `icon` on the person's own shortcuts for `app`, installed at `program`. `icon` is an
/// `.ico` file on Windows and a PNG elsewhere; `backups` is a folder in the launcher's profile.
pub fn apply(app: &CraftApp, program: &Path, icon: &Path, backups: &Path) -> Result<Outcome, String> {
    #[cfg(windows)]
    {
        apply_in(&own_folders(), &shared_folders(), app, program, icon, backups)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = program;
        let (own, shared) = desktop_files(app);
        let icon = icon.to_str().filter(|s| !s.chars().any(char::is_control)).ok_or("the icon path can't be written in a menu entry")?;
        let text = own.as_deref().and_then(read_small).and_then(|bytes| String::from_utf8(bytes).ok());
        match (own, text) {
            // Only an entry the launcher wrote: an app's own or a package's entry is not ours to edit.
            (Some(own), Some(text)) if crate::desktop_entry::is_ours(&text) => {
                if desktop_icon(&text) != Some(icon) {
                    keep_backup(backups, app, &own, desktop_icon(&text).unwrap_or_default().as_bytes())?;
                    replace(&own, with_desktop_icon(&text, Some(icon)).as_bytes())?;
                }
                Ok(Outcome::Updated)
            }
            _ if shared.exists() => Ok(Outcome::Shared),
            _ => Ok(Outcome::NoneFound),
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (app, program, icon, backups);
        Ok(Outcome::NoneFound)
    }
}

/// Puts back what [`apply`] replaced for `app`. `program` is where the app is installed now, if
/// it still is.
pub fn restore(app: &CraftApp, program: Option<&Path>, backups: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        restore_in(&own_folders(), app, program, backups)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = program;
        if let (Some(own), _) = desktop_files(app)
            && let Some(original) = read_small(&backup_path(backups, app, &own)).and_then(|b| String::from_utf8(b).ok())
            && let Some(text) = read_small(&own).and_then(|b| String::from_utf8(b).ok())
            && crate::desktop_entry::is_ours(&text)
        {
            // The backup holds the entry's first `Icon=` value (empty for none), not the whole
            // file: the launcher writes the entry again on every update, with a new `Exec=`.
            replace(&own, with_desktop_icon(&text, (!original.is_empty()).then_some(original.as_str())).as_bytes())?;
        }
        forget_backups(backups, app);
        Ok(())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (app, program, backups);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell link header with `flags`, followed by `body`.
    fn lnk(flags: u32, body: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; LNK_HEADER];
        bytes[..4].copy_from_slice(&(LNK_HEADER as u32).to_le_bytes());
        bytes[LNK_FLAGS_AT..LNK_FLAGS_AT + 4].copy_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(body);
        bytes
    }

    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn only_a_plain_shortcut_to_the_app_is_rewritten() {
        let exe = Path::new(r"C:\Program Files\ArtCraft\PhotoCraft\photocraft.exe");
        let narrow = lnk(0, br"C:\PROGRAM FILES\ArtCraft\PhotoCraft\PhotoCraft.exe");
        assert!(rewritable(&narrow, exe), "ANSI path, other case");
        let mut split = wide(r"C:\Program Files\ArtCraft\PhotoCraft");
        split.extend_from_slice(b"\0\0photocraft.exe");
        assert!(rewritable(&lnk(0, &split), exe), "folder as UTF-16, name apart");

        assert!(!rewritable(&lnk(HAS_ARGUMENTS, &narrow[LNK_HEADER..]), exe), "arguments would be lost");
        assert!(!rewritable(&lnk(HAS_DARWIN_ID, &narrow[LNK_HEADER..]), exe), "advertised by the installer");
        assert!(!rewritable(&lnk(0, br"C:\Program Files\Other\photocraft.exe"), exe), "another program of the same name");
        assert!(!rewritable(&narrow[LNK_HEADER..], exe), "not a shell link");
        assert!(!rewritable(&[], exe));
    }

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

    #[cfg(windows)]
    mod windows {
        use super::super::*;

        struct Fixture {
            _root: tempfile::TempDir,
            desktop: PathBuf,
            shared: PathBuf,
            backups: PathBuf,
            exe: PathBuf,
            icon: PathBuf,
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
            let (own, shared) = ([(f.desktop.clone(), 0)], [(f.shared.clone(), 0)]);
            let shortcut = f.desktop.join("PhotoCraft.lnk");
            crate::process::create_desktop_shortcut_in(&f.desktop, app.name, &f.exe).unwrap();
            let original = std::fs::read(&shortcut).unwrap();

            assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::Updated));
            let custom = std::fs::read(&shortcut).unwrap();
            assert!(mentions(&custom, f.icon.to_str().unwrap()) && !mentions(&original, f.icon.to_str().unwrap()));
            assert!(rewritable(&custom, &dunce::canonicalize(&f.exe).unwrap()), "still opens the app");

            // A second icon must not replace the kept original with our own rewrite.
            let second = f.icon.with_file_name("second.ico");
            assert_eq!(apply_in(&own, &shared, app, &f.exe, &second, &f.backups), Ok(Outcome::Updated));
            assert!(mentions(&std::fs::read(&shortcut).unwrap(), "second.ico"));

            restore_in(&own, app, Some(&f.exe), &f.backups).unwrap();
            assert_eq!(std::fs::read(&shortcut).unwrap(), original);
            assert!(!f.backups.join(app.id).exists());
        }

        #[test]
        fn a_moved_apps_own_shortcut_follows_it_and_others_stay() {
            let (f, app) = fixture();
            let own = [(f.desktop.clone(), 0)];
            let moved = f.exe.parent().unwrap().with_file_name("moved").join("photocraft.exe");
            std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
            std::fs::write(&moved, b"MZ").unwrap();
            let shortcut = f.desktop.join("PhotoCraft.lnk");
            crate::process::create_desktop_shortcut_in(&f.desktop, app.name, &f.exe).unwrap();
            // The record's spelling of the two places, as the move passes them.
            let (old, new) = (std::fs::canonicalize(&f.exe).unwrap(), std::fs::canonicalize(&moved).unwrap());

            assert_eq!(retarget_in(&own, app, &old, &new, &f.backups), 1);
            let bytes = std::fs::read(&shortcut).unwrap();
            assert!(rewritable(&bytes, dunce::simplified(&new)) && !points_at(&bytes, dunce::simplified(&old)));
            assert_eq!(retarget_in(&own, app, &old, &new, &f.backups), 0, "a shortcut that opens something else is not ours to write");
            assert_eq!(std::fs::read(&shortcut).unwrap(), bytes);
        }

        #[test]
        fn shared_and_foreign_shortcuts_are_left_alone() {
            let (f, app) = fixture();
            let (own, shared) = ([(f.desktop.clone(), 0)], [(f.shared.clone(), 0)]);
            assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::NoneFound));

            crate::process::create_desktop_shortcut_in(&f.shared, app.name, &f.exe).unwrap();
            let shared_before = std::fs::read(f.shared.join("PhotoCraft.lnk")).unwrap();
            // Named after the app, but it opens something else.
            let other = f.exe.with_file_name("other.exe");
            std::fs::write(&other, b"MZ").unwrap();
            crate::process::create_desktop_shortcut_in(&f.desktop, app.name, &other).unwrap();
            let foreign_before = std::fs::read(f.desktop.join("PhotoCraft.lnk")).unwrap();

            assert_eq!(apply_in(&own, &shared, app, &f.exe, &f.icon, &f.backups), Ok(Outcome::Shared));
            assert_eq!(std::fs::read(f.shared.join("PhotoCraft.lnk")).unwrap(), shared_before);
            assert_eq!(std::fs::read(f.desktop.join("PhotoCraft.lnk")).unwrap(), foreign_before);
        }
    }
}
