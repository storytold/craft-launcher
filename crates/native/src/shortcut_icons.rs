//! A custom app icon on the person's own shortcuts: Windows `.lnk` files on their Desktop and in
//! their Start menu, and on Linux the menu entry the launcher wrote for an AppImage.
//!
//! Why it is built this way (do not "simplify" these away):
//! - No script interpreter and no shell COM call. A `.lnk` is read and changed as bytes by
//!   [`crate::shortcut_lnk`] (antivirus incident, craft-launcher#974).
//! - Current user only. Shortcuts every account shares (`ProgramData`, the Public desktop,
//!   `/usr/share/applications`) are never written: that needs elevation, which is a separate,
//!   gated change. They are only looked at, so the UI can say why nothing changed.
//! - A shortcut is changed only when it is named after the app, its own target fields say it
//!   opens the app's installed program, and it is not a Windows Installer advertised shortcut.
//!   Only its icon is changed: its working folder, arguments, hotkey and the rest stay.
//! - The first change keeps what was there (`backups/<app>/`), with a record of what the
//!   launcher wrote. [`restore`] puts the kept bytes back only while the shortcut still is what
//!   the launcher last wrote: one the person replaced or edited since is theirs, and is left.
//!
//! The decisions are pure functions, tested on every platform; only the two `cfg` blocks write.

use std::path::{Path, PathBuf};

use artcraft_launcher_core::CraftApp;
#[cfg(any(windows, target_os = "linux"))]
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
#[cfg(any(windows, target_os = "linux"))]
const MAX_SHORTCUT: u64 = 1024 * 1024;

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

/// Where what `shortcut` held before the launcher first changed it is kept.
#[cfg(any(windows, target_os = "linux"))]
fn backup_path(backups: &Path, app: &CraftApp, shortcut: &Path) -> PathBuf {
    let digest = Sha256::digest(shortcut.to_string_lossy().as_bytes());
    let name: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    backups.join(app.id).join(name)
}

/// Where the record of what the launcher last wrote to `shortcut` is kept.
#[cfg(any(windows, target_os = "linux"))]
fn written_path(backups: &Path, app: &CraftApp, shortcut: &Path) -> PathBuf {
    backup_path(backups, app, shortcut).with_extension("written")
}

#[cfg(any(windows, target_os = "linux"))]
fn fingerprint(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes of `path` when it is an ordinary file of a shortcut's size.
#[cfg(any(windows, target_os = "linux"))]
fn read_small(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.len() <= MAX_SHORTCUT).then(|| std::fs::read(path).ok()).flatten()
}

/// Replaces `path` with `bytes` in one step, so a shortcut is never left half written.
#[cfg(any(windows, target_os = "linux"))]
fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let parent = path.parent().ok_or("the shortcut has no folder")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(bytes).map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

/// Whether `current` is what the launcher last wrote to `shortcut`, or is writing now (the
/// record holds both while a write is under way). It is not once the person, an installer or an
/// update has replaced or edited the shortcut.
#[cfg(any(windows, target_os = "linux"))]
fn is_last_write(backups: &Path, app: &CraftApp, shortcut: &Path, current: &[u8]) -> bool {
    let record = read_small(&written_path(backups, app, shortcut)).and_then(|bytes| String::from_utf8(bytes).ok());
    record.is_some_and(|record| record.lines().any(|line| line == fingerprint(current)))
}

/// Before the launcher writes `new` to `shortcut`, which holds `old`: keeps `old` to put back,
/// and records `new` as the launcher's write. A backup already kept stands while `old` is the
/// launcher's own last write; otherwise `old` is the person's shortcut now, and replaces it.
/// [`settle_record`] follows the write.
#[cfg(any(windows, target_os = "linux"))]
fn keep_backup(backups: &Path, app: &CraftApp, shortcut: &Path, old: &[u8], new: &[u8]) -> Result<(), String> {
    let backup = backup_path(backups, app, shortcut);
    let folder = backup.parent().ok_or("no backup folder")?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let ours = backup.exists() && is_last_write(backups, app, shortcut, old);
    // Both files are published whole ([`replace`]): a full disk or a stop part way leaves the
    // backup and the record that were there, never an empty or half-written one.
    if !ours {
        replace(&backup, old)?;
    }
    // Recorded before the shortcut is written. A shortcut that is the person's and is not
    // written after all does not match the record, so Reset leaves it alone. One that already
    // holds the launcher's write stays in the record beside the new one: if the write fails, or
    // the launcher stops before it, Reset still knows that shortcut and puts the first bytes back.
    let record = if ours { format!("{}\n{}", fingerprint(old), fingerprint(new)) } else { fingerprint(new) };
    replace(&written_path(backups, app, shortcut), record.as_bytes())
}

/// After `new` is on `shortcut`: the record names only `new`. Left undone (a full disk), the
/// record is the one [`keep_backup`] published: it still names `new`, and the write before it,
/// which the shortcut no longer holds.
#[cfg(any(windows, target_os = "linux"))]
fn settle_record(backups: &Path, app: &CraftApp, shortcut: &Path, new: &[u8]) {
    let _ = replace(&written_path(backups, app, shortcut), fingerprint(new).as_bytes());
}

/// Drops what is kept for `shortcut`, and the app's backup folder once it is empty.
#[cfg(any(windows, target_os = "linux"))]
fn forget_backup(backups: &Path, app: &CraftApp, shortcut: &Path) {
    let _ = std::fs::remove_file(backup_path(backups, app, shortcut));
    let _ = std::fs::remove_file(written_path(backups, app, shortcut));
    let _ = std::fs::remove_dir(backups.join(app.id));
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
        if !crate::shortcut_lnk::rewritable(&old, &exe) {
            continue;
        }
        let Some(new) = crate::shortcut_lnk::with_icon(&old, icon) else { continue };
        if new != old {
            keep_backup(backups, app, &shortcut, &old, &new)?;
            replace(&shortcut, &new)?;
            settle_record(backups, app, &shortcut, &new);
        }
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

/// Puts back each shortcut that still is what the launcher last wrote. A shortcut that cannot be
/// read keeps its backup, and the error says so, so Reset can be tried again.
// shortcut: the backup of a shortcut that was deleted, or that is in a folder that cannot be
// listed, stays in the profile (a few kilobytes); name backups by path if they need a sweep.
#[cfg(windows)]
fn restore_in(own: &[(PathBuf, u8)], app: &CraftApp, backups: &Path) -> Result<(), String> {
    let mut unread = false;
    for shortcut in shortcuts_in(own, app) {
        let Some(original) = read_small(&backup_path(backups, app, &shortcut)) else { continue };
        match read_small(&shortcut) {
            Some(current) if is_last_write(backups, app, &shortcut, &current) => replace(&shortcut, &original)?,
            // Replaced or edited since the launcher wrote it: it is the person's, as it is.
            Some(_) => {}
            None => {
                unread = true;
                continue;
            }
        }
        forget_backup(backups, app, &shortcut);
    }
    if unread { Err("a shortcut couldn't be read, so what it was before is kept for another try".into()) } else { Ok(()) }
}

/// A new `.lnk` that opens `exe` from its own folder, as the launcher's Desktop shortcut is made.
#[cfg(windows)]
fn lnk_bytes(exe: &Path, scratch: &Path) -> Result<Vec<u8>, String> {
    // mslnk panics on a path that is not Unicode.
    if exe.to_str().is_none() {
        return Err("path isn't valid Unicode".into());
    }
    let mut link = mslnk::ShellLink::new(exe).map_err(|e| e.to_string())?;
    link.set_working_dir(exe.parent().and_then(Path::to_str).map(str::to_string));
    std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let folder = tempfile::tempdir_in(scratch).map_err(|e| e.to_string())?;
    let file = folder.path().join("shortcut.lnk");
    link.create_lnk(&file).map_err(|e| e.to_string())?;
    std::fs::read(&file).map_err(|e| e.to_string())
}

/// [`retarget`] in the shortcut folders `own`.
#[cfg(windows)]
fn retarget_in(own: &[(PathBuf, u8)], app: &CraftApp, old: &Path, new: &Path, scratch: &Path) -> usize {
    // Records keep the `\\?\` form of a path; a shortcut holds the plain one.
    let (old, new) = (dunce::simplified(old), dunce::simplified(new));
    let mut changed = 0;
    for shortcut in shortcuts_in(own, app) {
        let ours = read_small(&shortcut).is_some_and(|bytes| crate::shortcut_lnk::launcher_made(&bytes, old));
        if ours && lnk_bytes(new, scratch).and_then(|bytes| replace(&shortcut, &bytes)).is_ok() {
            changed += 1;
        }
    }
    changed
}

/// After `app` moved from the program `old` to `new`: the shortcuts the launcher made that
/// opened `old` open `new`, and the number changed is returned. A new target cannot be set in
/// place, so the shortcut is made again, and only a shortcut in the shape the launcher makes
/// qualifies: one a person or an installer set up has properties that would be lost, and keeps
/// pointing at the old place. A custom icon goes back on at the next sync, with the shortcut as
/// it is then as what Reset gives back. Best effort: a shortcut that cannot be written never
/// fails the move. On Linux the menu entry is written again by the install code, so there is
/// nothing to do here.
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

/// The menu entry the launcher writes for `app`'s AppImage, and the system-wide ones a package
/// or system Flatpak would install.
#[cfg(target_os = "linux")]
fn desktop_files(app: &CraftApp) -> (Option<PathBuf>, [PathBuf; 2]) {
    let name = format!("{}.desktop", app.bundle_id());
    let own = crate::install::linux::host_data_dir().map(|d| d.join("applications").join(&name));
    let shared = [Path::new("/usr/share/applications").join(&name), Path::new("/var/lib/flatpak/exports/share/applications").join(name)];
    (own, shared)
}

#[cfg(target_os = "linux")]
fn same_exec_program(exec: &str, program: &Path) -> bool {
    let exec_path = Path::new(exec);
    if exec_path == program {
        return true;
    }
    matches!((std::fs::canonicalize(exec_path), std::fs::canonicalize(program)), (Ok(a), Ok(b)) if a == b)
}

#[cfg(target_os = "linux")]
fn apply_linux(own: Option<&Path>, shared: &[PathBuf], app: &CraftApp, program: &Path, icon: &Path, backups: &Path) -> Result<Outcome, String> {
    let icon = icon.to_str().filter(|s| !s.chars().any(char::is_control)).ok_or("the icon path can't be written in a menu entry")?;
    let text = own.and_then(read_small).and_then(|bytes| String::from_utf8(bytes).ok());
    match (own, text) {
        // Only an entry the launcher wrote that still points at the currently installed program.
        (Some(own), Some(text))
            if crate::desktop_entry::is_ours(&text)
                && crate::desktop_entry::exec_program(&text).is_some_and(|exec| same_exec_program(&exec, program)) =>
        {
            if desktop_icon(&text) != Some(icon) {
                // What is kept and recorded is the `Icon=` value, not the whole entry: the
                // launcher writes the entry again on every update, with a new `Exec=`.
                keep_backup(backups, app, own, desktop_icon(&text).unwrap_or_default().as_bytes(), icon.as_bytes())?;
                // A move or an update writes this entry too, with a new `Exec=`: text read
                // before that must not go back over it. They hold the same lock for their
                // write, so nothing is written between this check and the rename below.
                let _entry = crate::desktop_entry::writing();
                if read_small(own).and_then(|bytes| String::from_utf8(bytes).ok()).as_deref() != Some(text.as_str()) {
                    return Err("the menu entry changed while the icon was being set. Try again.".into());
                }
                replace(own, with_desktop_icon(&text, Some(icon)).as_bytes())?;
                settle_record(backups, app, own, icon.as_bytes());
            }
            Ok(Outcome::Updated)
        }
        _ if shared.iter().any(|path| path.exists()) => Ok(Outcome::Shared),
        _ => Ok(Outcome::NoneFound),
    }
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
        let (own, shared) = desktop_files(app);
        apply_linux(own.as_deref(), &shared, app, program, icon, backups)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (app, program, icon, backups);
        Ok(Outcome::NoneFound)
    }
}

/// Puts back what [`apply`] changed for `app`, where the shortcut still is what `apply` wrote.
pub fn restore(app: &CraftApp, backups: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        restore_in(&own_folders(), app, backups)
    }
    #[cfg(target_os = "linux")]
    {
        let Some(own) = desktop_files(app).0 else { return Ok(()) };
        if let Some(original) = read_small(&backup_path(backups, app, &own)).and_then(|b| String::from_utf8(b).ok()) {
            match std::fs::symlink_metadata(&own) {
                // The entry is gone: there is nothing to put back.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                // It cannot be looked at now: the backup stays, so Reset can be tried again.
                Err(error) => return Err(format!("the menu entry couldn't be read ({error})")),
                Ok(_) => {
                    // Read and written under the lock an install, update or move writes under.
                    let _entry = crate::desktop_entry::writing();
                    // An entry that cannot be read keeps its backup too.
                    let text = read_small(&own).and_then(|b| String::from_utf8(b).ok()).ok_or("the menu entry couldn't be read")?;
                    // An entry written again since (an update, or the person's own icon) is left as it is.
                    if crate::desktop_entry::is_ours(&text) && is_last_write(backups, app, &own, desktop_icon(&text).unwrap_or_default().as_bytes()) {
                        replace(&own, with_desktop_icon(&text, (!original.is_empty()).then_some(original.as_str())).as_bytes())?;
                    }
                }
            }
        }
        forget_backup(backups, app, &own);
        Ok(())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (app, backups);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
