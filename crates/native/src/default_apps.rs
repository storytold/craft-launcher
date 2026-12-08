//! "Set as default for its file types" on Linux: makes an installed app the default for the file
//! types its menu entry lists, by writing them under `[Default Applications]` in the user's
//! `mimeapps.list` (freedesktop's MIME Applications Associations spec).
//!
//! Installing an app only offers it for those types. The default stays whatever the distribution
//! or another app chose: Fedora's own `/usr/share/applications/mimeapps.list` sends spreadsheets to
//! LibreOffice Calc, so a newly installed GridCraft never opens a `.csv` on a double-click until
//! the user's own list says so. Only the user's lists outrank the system's.
//!
//! The user's `<desktop>-mimeapps.list` (`kde-`, `gnome-`) comes before their `mimeapps.list`.
//! It isn't edited: a type it still sends to another installed app is reported instead.
//!
//! The text is edited by pure functions, tested on every platform; only Linux touches files.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::{Path, PathBuf};

use artcraft_launcher_core::CraftApp;

/// The section the spec reads defaults from.
const DEFAULTS: &str = "[Default Applications]";
/// The section that hides an app from a type; a default it lists there would be ignored.
const REMOVED: &str = "[Removed Associations]";

/// The `MimeType=` list of a desktop entry's `[Desktop Entry]` group (not its actions'), keeping
/// only well-formed `type/subtype` names, in order and without repeats.
pub fn mime_types(entry: &str) -> Vec<String> {
    let mut in_main = false;
    let mut out: Vec<String> = Vec::new();
    for line in entry.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        let Some(value) = line.strip_prefix("MimeType").map(str::trim_start).and_then(|r| r.strip_prefix('=')) else { continue };
        for t in value.split(';').map(str::trim) {
            if is_mime_type(t) && !out.iter().any(|o| o == t) {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// `type/subtype` made of the characters MIME names use: nothing that could break a
/// `key=value` line (`=`, `;`, `[`, spaces, line breaks).
fn is_mime_type(t: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-' | '_'));
    matches!(t.split_once('/'), Some((a, b)) if ok(a) && ok(b))
}

/// `list` (a `mimeapps.list`, possibly empty) with `desktop_id` as the default for every type in
/// `types`, and dropped from those types' `[Removed Associations]`. Every other line is kept as
/// it was. The apps a type already listed stay after `desktop_id`, in their order, as the
/// fallbacks the spec uses once it is gone. Types already listing it first are left untouched.
pub fn set_defaults(list: &str, desktop_id: &str, types: &[String]) -> String {
    let mut lines: Vec<String> = list.lines().map(str::to_string).collect();
    // Removed Associations: take the app out of each type's list; drop a key left empty.
    if let Some((start, end)) = section(&lines, REMOVED) {
        let mut kept = Vec::with_capacity(end - start);
        for line in lines.drain(start..end) {
            match key_value(&line) {
                Some((key, value)) if types.iter().any(|t| t == key) => {
                    let rest: Vec<&str> = ids(value).filter(|v| *v != desktop_id).collect();
                    if rest.len() == ids(value).count() {
                        kept.push(line);
                    } else if !rest.is_empty() {
                        kept.push(format!("{key}={};", rest.join(";")));
                    }
                }
                _ => kept.push(line),
            }
        }
        for (i, line) in kept.into_iter().enumerate() {
            lines.insert(start + i, line);
        }
    }

    // Default Applications: replace each type's line, add the missing ones at the section's end.
    let (start, end) = match section(&lines, DEFAULTS) {
        Some(range) => range,
        None => {
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(DEFAULTS.to_string());
            (lines.len(), lines.len())
        }
    };
    let mut missing: Vec<&String> = Vec::new();
    for t in types {
        match (start..end).find(|&i| key_value(&lines[i]).is_some_and(|(k, _)| k == t)) {
            Some(i) => {
                let old: Vec<&str> = key_value(&lines[i]).map(|(_, v)| ids(v).collect()).unwrap_or_default();
                if old.first() != Some(&desktop_id) {
                    let mut new = vec![desktop_id];
                    new.extend(old.into_iter().filter(|v| *v != desktop_id));
                    lines[i] = format!("{t}={};", new.join(";"));
                }
            }
            None => missing.push(t),
        }
    }
    // After the section's last entry, before any blank lines that separate it from the next one.
    let mut at = end;
    while at > start && lines[at - 1].trim().is_empty() {
        at -= 1;
    }
    for (i, t) in missing.into_iter().enumerate() {
        lines.insert(at + i, format!("{t}={desktop_id};"));
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// The desktop entries a `key=value` line's value lists.
fn ids(value: &str) -> impl Iterator<Item = &str> {
    value.split(';').map(str::trim).filter(|v| !v.is_empty())
}

/// The lists beside `list` that the spec reads before it: one for each name in
/// `XDG_CURRENT_DESKTOP` (`current`), lowercased, in its order.
fn desktop_lists(list: &Path, current: &str) -> Vec<PathBuf> {
    current
        .split(':')
        .filter(|d| !d.is_empty() && !d.contains(['/', '\\']))
        .map(|d| list.with_file_name(format!("{}-mimeapps.list", d.to_ascii_lowercase())))
        .collect()
}

/// The `types` that one of the `higher` lists (path and text, highest first) sends to another app
/// than `desktop_id`, each with that list. As the spec reads them, the first installed app listed
/// for a type wins, and a list naming none leaves the type to the next one.
fn overridden<'a>(higher: &'a [(PathBuf, String)], desktop_id: &str, types: &[String], installed: impl Fn(&str) -> bool) -> Vec<(String, &'a Path)> {
    let parsed: Vec<(&Path, Vec<String>)> = higher.iter().map(|(p, text)| (p.as_path(), text.lines().map(str::to_string).collect())).collect();
    types
        .iter()
        .filter_map(|t| {
            let (path, winner) = parsed.iter().find_map(|(path, lines)| {
                let (start, end) = section(lines, DEFAULTS)?;
                let (_, value) = lines.get(start..end)?.iter().filter_map(|l| key_value(l)).find(|(k, _)| k == t)?;
                let winner = ids(value).find(|id| *id == desktop_id || installed(id))?;
                Some((*path, winner))
            })?;
            (winner != desktop_id).then(|| (t.clone(), path))
        })
        .collect()
}

/// The body of `header`'s group: the line after the header up to the next group (or the end).
fn section(lines: &[String], header: &str) -> Option<(usize, usize)> {
    let start = lines.iter().position(|l| l.trim() == header)? + 1;
    let end = lines.iter().skip(start).position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |n| start + n);
    Some((start, end))
}

/// A `key=value` line's parts, trimmed; `None` for comments, blanks and group headers.
fn key_value(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') || t.starts_with('[') {
        return None;
    }
    let (k, v) = t.split_once('=')?;
    Some((k.trim(), v.trim()))
}

/// The user's `mimeapps.list`. Inside the launcher's own Flatpak `XDG_CONFIG_HOME` points into
/// the sandbox, where nothing on the desktop reads it, so the host's is used.
pub fn user_list_path() -> Option<PathBuf> {
    let config = if crate::process::in_sandbox() {
        match std::env::var_os("HOST_XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) {
            Some(dir) => Some(dir),
            None => dirs::home_dir().map(|h| h.join(".config")),
        }
    } else {
        dirs::config_dir()
    };
    config.map(|c| c.join("mimeapps.list"))
}

/// Where an installed app's menu entry can be, the user's own folders first: the launcher's
/// AppImage entries, user and system Flatpak exports, then the system's data folders (inside the
/// sandbox those include the host's Flatpak exports, `/run/host/…-share`).
#[cfg(target_os = "linux")]
fn entry_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(data) = crate::install::linux::host_data_dir() {
        dirs.push(data.join("flatpak/exports/share"));
        dirs.push(data);
    }
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    if let Some(list) = std::env::var_os("XDG_DATA_DIRS") {
        dirs.extend(std::env::split_paths(&list).filter(|p| p.is_absolute()));
    }
    dirs.push(PathBuf::from("/usr/local/share"));
    dirs.push(PathBuf::from("/usr/share"));
    let mut seen = Vec::new();
    dirs.retain(|d| {
        let new = !seen.contains(d);
        seen.push(d.clone());
        new
    });
    dirs.into_iter().map(|d| d.join("applications")).collect()
}

/// Inside the launcher's own Flatpak the installed apps' entries are out of sight: Flatpak hides
/// `~/.local/share/flatpak` (an empty folder in the sandbox, whatever `--filesystem=home` says),
/// and `/var/lib/flatpak` and the host's `/usr/share` aren't mounted. They are read on the host
/// through `flatpak-spawn --host`, which the launcher already uses for `flatpak` itself.
#[cfg(target_os = "linux")]
fn host_entry(file: &str) -> Option<(PathBuf, Vec<String>)> {
    host_entry_dirs().into_iter().map(|d| d.join(file)).find_map(|path| {
        let text = crate::process::capture("flatpak-spawn", &["--host", "cat", "--", path.to_str()?], std::time::Duration::from_secs(5))?;
        let types = mime_types(&text);
        (!types.is_empty()).then_some((path, types))
    })
}

/// The host's menu entry folders, as paths on the host.
#[cfg(target_os = "linux")]
fn host_entry_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
        dirs.push(home.join(".local/share/applications"));
    }
    dirs.extend(["/var/lib/flatpak/exports/share/applications", "/usr/local/share/applications", "/usr/share/applications"].map(PathBuf::from));
    dirs
}

/// Whether a copy of the menu entry `file` that can be launched exists, in `dirs` or, from the
/// sandbox, on the host. Which copy comes first doesn't matter here: with a bare `Hidden=true`
/// file over an installed entry, `gio open` and KDE's `kioclient` still launch the app.
#[cfg(target_os = "linux")]
fn entry_installed(dirs: &[PathBuf], sandbox: bool, file: &str) -> bool {
    if file.contains('/') {
        return false;
    }
    dirs.iter().any(|d| std::fs::read(d.join(file)).is_ok_and(|bytes| !is_deletion_marker(&String::from_utf8_lossy(&bytes))))
        || (sandbox
            && host_entry_dirs().into_iter().any(|d| {
                let path = d.join(file);
                path.to_str().is_some_and(|p| {
                    crate::process::capture("flatpak-spawn", &["--host", "cat", "--", p], std::time::Duration::from_secs(5))
                        .is_some_and(|text| !is_deletion_marker(&text))
                })
            }))
}

/// A desktop entry that only deletes: `Hidden=true` and nothing to run.
fn is_deletion_marker(entry: &str) -> bool {
    let lines: Vec<String> = entry.lines().map(str::to_string).collect();
    let Some((start, end)) = section(&lines, "[Desktop Entry]") else { return false };
    let keys: Vec<(&str, &str)> = lines.iter().take(end).skip(start).filter_map(|l| key_value(l)).collect();
    keys.contains(&("Hidden", "true")) && !keys.iter().any(|(k, _)| *k == "Exec")
}

/// The first `<id>.desktop` among `dirs` that lists file types, with them.
fn find_entry(dirs: &[PathBuf], file: &str) -> Option<(PathBuf, Vec<String>)> {
    dirs.iter().map(|d| d.join(file)).find_map(|path| {
        let text = std::fs::read_to_string(&path).ok()?;
        let types = mime_types(&text);
        (!types.is_empty()).then_some((path, types))
    })
}

/// The app's menu entry that lists file types, as `(file name, path, types)`: under its current
/// bundle ID first, then a former one, which an older install is still named after.
fn find_app_entry(app: &CraftApp, lookup: impl Fn(&str) -> Option<(PathBuf, Vec<String>)>) -> Option<(String, PathBuf, Vec<String>)> {
    app.bundle_ids().find_map(|id| {
        let file = format!("{id}.desktop");
        let (path, types) = lookup(&file)?;
        Some((file, path, types))
    })
}

/// Makes `app` the default for the file types its installed menu entry lists. `Ok` says how many.
#[cfg(not(target_os = "linux"))]
pub fn set_default(app: &CraftApp) -> Result<String, String> {
    Err(format!("Setting {} as the default isn't available on this system yet", app.name))
}

/// Makes `app` the default for the file types its installed menu entry lists. `Ok` says how many.
#[cfg(target_os = "linux")]
pub fn set_default(app: &CraftApp) -> Result<String, String> {
    let dirs = entry_dirs();
    let sandbox = crate::process::in_sandbox();
    let found = find_app_entry(app, |file| find_entry(&dirs, file).or_else(|| if sandbox { host_entry(file) } else { None }));
    let Some((desktop_id, entry, types)) = found else {
        return Err(format!("Couldn't set {} as the default: its menu entry ({}.desktop) lists no file types", app.name, app.bundle_id()));
    };
    let list = user_list_path().ok_or_else(|| format!("Couldn't set {} as the default: no home folder", app.name))?;
    write_defaults(&list, &desktop_id, &types).map_err(|e| format!("Couldn't set {} as the default: {e}", app.name))?;
    log::info!("{}: default for {} in {} (from {})", app.id, types.join(";"), list.display(), entry.display());
    let current = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let higher: Vec<(PathBuf, String)> =
        desktop_lists(&list, &current).into_iter().filter_map(|p| std::fs::read_to_string(&p).ok().map(|text| (p, text))).collect();
    let kept = overridden(&higher, &desktop_id, &types, |id| entry_installed(&dirs, sandbox, id));
    if let Some((_, first)) = kept.first() {
        for (t, path) in &kept {
            log::warn!("{}: {} still decides {t}", app.id, path.display());
        }
        let which = match types.len() {
            1 => "its file type".to_string(),
            n => format!("{} of its {n} file types", kept.len()),
        };
        return Err(format!(
            "{} isn't the default yet: {} comes first and still opens {which} in another app. Change that in your desktop's settings",
            app.name,
            first.display()
        ));
    }
    Ok(match types.len() {
        1 => format!("{} now opens its file type by default", app.name),
        n => format!("{} now opens its {n} file types by default", app.name),
    })
}

/// Serializes the launcher's own read-modify-write of `mimeapps.list`, so two requests at once don't drop each other's types.
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Rewrites `list` through a temporary file beside it, so a crash never leaves it half written.
fn write_defaults(list: &Path, desktop_id: &str, types: &[String]) -> Result<(), String> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let old = match std::fs::read_to_string(list) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("couldn't read {} ({e})", list.display())),
    };
    let new = set_defaults(&old, desktop_id, types);
    if new == old {
        return Ok(());
    }
    let dir = list.parent().ok_or_else(|| format!("{} has no folder", list.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {} ({e})", dir.display()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| format!("couldn't write in {} ({e})", dir.display()))?;
    std::io::Write::write_all(&mut tmp, new.as_bytes()).map_err(|e| format!("couldn't write {} ({e})", list.display()))?;
    // Keep the old file's permissions rather than the temporary file's 0600.
    if let Ok(meta) = std::fs::metadata(list) {
        let _ = std::fs::set_permissions(tmp.path(), meta.permissions());
    }
    tmp.persist(list).map_err(|e| format!("couldn't replace {} ({})", list.display(), e.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "ai.storyteller.gridcraft.desktop";

    fn types(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn reads_the_main_groups_file_types_only() {
        let entry = "[Desktop Entry]\nName=GridCraft\nMimeType=text/csv;application/vnd.oasis.opendocument.spreadsheet;text/csv;bad type;x=y/z;\n\
                     [Desktop Action new]\nMimeType=image/png;\n";
        assert_eq!(mime_types(entry), types(&["text/csv", "application/vnd.oasis.opendocument.spreadsheet"]));
        assert!(mime_types("[Desktop Entry]\nName=x\n").is_empty());
        assert_eq!(mime_types("[Desktop Entry]\nMimeType = text/csv\n"), types(&["text/csv"]));
    }

    #[test]
    fn adds_a_defaults_section_to_an_empty_or_missing_list() {
        assert_eq!(set_defaults("", ID, &types(&["text/csv"])), format!("[Default Applications]\ntext/csv={ID};\n"));
        let list = "[Added Associations]\nx-scheme-handler/http=brave.desktop;\n\n";
        assert_eq!(
            set_defaults(list, ID, &types(&["text/csv"])),
            format!("[Added Associations]\nx-scheme-handler/http=brave.desktop;\n\n[Default Applications]\ntext/csv={ID};\n")
        );
    }

    #[test]
    fn replaces_and_appends_inside_the_existing_section_keeping_everything_else() {
        let list = "# mine\n[Added Associations]\ntext/csv=calc.desktop;\n\n[Default Applications]\n\
                    x-scheme-handler/https=brave.desktop;\ntext/csv=calc.desktop;\n\n[Removed Associations]\nimage/png=gimp.desktop;\n";
        let out = set_defaults(list, ID, &types(&["text/csv", "text/tab-separated-values"]));
        assert_eq!(
            out,
            format!(
                "# mine\n[Added Associations]\ntext/csv=calc.desktop;\n\n[Default Applications]\n\
                 x-scheme-handler/https=brave.desktop;\ntext/csv={ID};calc.desktop;\ntext/tab-separated-values={ID};\n\n\
                 [Removed Associations]\nimage/png=gimp.desktop;\n"
            )
        );
        // Running it again changes nothing.
        assert_eq!(set_defaults(&out, ID, &types(&["text/csv", "text/tab-separated-values"])), out);
    }

    #[test]
    fn takes_the_app_out_of_removed_associations_for_those_types_only() {
        let list = format!("[Removed Associations]\ntext/csv={ID};calc.desktop;\ntext/tab-separated-values={ID};\nimage/png={ID};\n");
        let out = set_defaults(&list, ID, &types(&["text/csv", "text/tab-separated-values"]));
        assert_eq!(
            out,
            format!(
                "[Removed Associations]\ntext/csv=calc.desktop;\nimage/png={ID};\n\n\
                 [Default Applications]\ntext/csv={ID};\ntext/tab-separated-values={ID};\n"
            )
        );
    }

    #[test]
    fn keeps_a_types_other_apps_as_fallbacks() {
        let list = format!("[Default Applications]\ntext/csv=calc.desktop;{ID};gedit.desktop\n");
        let out = set_defaults(&list, ID, &types(&["text/csv"]));
        assert_eq!(out, format!("[Default Applications]\ntext/csv={ID};calc.desktop;gedit.desktop;\n"));
        assert_eq!(set_defaults(&out, ID, &types(&["text/csv"])), out);
    }

    #[test]
    fn names_the_desktop_lists_that_come_first() {
        let list = Path::new("/c/mimeapps.list");
        assert_eq!(desktop_lists(list, "ubuntu:GNOME"), [PathBuf::from("/c/ubuntu-mimeapps.list"), PathBuf::from("/c/gnome-mimeapps.list")]);
        assert!(desktop_lists(list, "").is_empty());
        assert!(desktop_lists(list, "../x").is_empty());
    }

    /// Only a list whose winner is another installed app keeps a type from the new default.
    #[test]
    fn reports_the_types_a_higher_list_still_decides() {
        let higher = [
            (PathBuf::from("a"), "[Default Applications]\ntext/csv=gone.desktop;\nimage/png=gone.desktop;\n".to_string()),
            (
                PathBuf::from("b"),
                format!(
                    "[Default Applications]\ntext/csv=calc.desktop;\nimage/gif={ID};calc.desktop;\n[Added Associations]\ntext/plain=calc.desktop;\n"
                ),
            ),
        ];
        let all = types(&["text/csv", "image/png", "image/gif", "text/plain"]);
        let kept = overridden(&higher, ID, &all, |id| id == "calc.desktop");
        assert_eq!(kept, [("text/csv".to_string(), Path::new("b"))]);
    }

    /// A bare `Hidden=true` file left after its app is gone doesn't count as an installed app:
    /// `gio open` and KDE's `kioclient` skip it. One over another copy of the entry doesn't take
    /// that copy away, as both still launch the app.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_lone_deletion_marker_is_not_an_installed_app() {
        let root = tempfile::tempdir().unwrap();
        let (user, system) = (root.path().join("user"), root.path().join("system"));
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        let dirs = [user.clone(), system.clone()];
        std::fs::write(user.join("calc.desktop"), "[Desktop Entry]\nHidden=true\n").unwrap();
        assert!(!entry_installed(&dirs, false, "calc.desktop"));
        std::fs::write(system.join("calc.desktop"), "[Desktop Entry]\nExec=calc %F\n").unwrap();
        assert!(entry_installed(&dirs, false, "calc.desktop"));
        // An entry that can still be launched stays: `gio open` launches it despite `Hidden=true`.
        std::fs::write(system.join("calc.desktop"), "[Desktop Entry]\nExec=calc %F\nHidden=true\n").unwrap();
        assert!(entry_installed(&dirs, false, "calc.desktop"));
    }

    #[test]
    fn finds_the_first_entry_that_lists_file_types() {
        let root = tempfile::tempdir().unwrap();
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        // The launcher's own AppImage entry without MimeType= doesn't hide the Flatpak's.
        std::fs::write(a.join(ID), "[Desktop Entry]\nName=GridCraft\n").unwrap();
        std::fs::write(b.join(ID), "[Desktop Entry]\nMimeType=text/csv;\n").unwrap();
        let (path, found) = find_entry(&[a, b.clone()], ID).unwrap();
        assert_eq!((path, found), (b.join(ID), types(&["text/csv"])));
        assert!(find_entry(&[root.path().join("none")], ID).is_none());
    }

    /// SolidCraft installed under a former bundle ID is still detected, so its entry is found by
    /// that ID and named in the list; the current ID wins when both are there.
    #[test]
    fn finds_an_entry_under_a_former_bundle_id() {
        let app = CraftApp::by_id("solidcraft").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let dirs = [dir.path().to_path_buf()];
        let lookup = |file: &str| find_entry(&dirs, file);
        assert!(find_app_entry(app, lookup).is_none());
        std::fs::write(dir.path().join("ai.storyteller.solvecraft.desktop"), "[Desktop Entry]\nMimeType=model/stl;\n").unwrap();
        let (file, path, found) = find_app_entry(app, lookup).unwrap();
        assert_eq!(
            (file.as_str(), path, found),
            ("ai.storyteller.solvecraft.desktop", dir.path().join("ai.storyteller.solvecraft.desktop"), types(&["model/stl"]))
        );
        std::fs::write(dir.path().join("io.tangencylabs.solidcraft.desktop"), "[Desktop Entry]\nMimeType=model/step;\n").unwrap();
        assert_eq!(find_app_entry(app, lookup).unwrap().0, "io.tangencylabs.solidcraft.desktop");
    }

    /// A second write waits while another one holds the list. That it waits before reading the
    /// list is [`two_writes_at_once_keep_both_types`]'s job.
    #[test]
    fn a_write_waits_for_one_in_progress() {
        let root = tempfile::tempdir().unwrap();
        let list = root.path().join("mimeapps.list");
        let held = WRITE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let writer = {
            let list = list.clone();
            std::thread::spawn(move || write_defaults(&list, ID, &types(&["text/csv"])))
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        let early = list.exists();
        drop(held);
        writer.join().unwrap().unwrap();
        assert!(!early, "the write went ahead while another one held the list");
        assert!(std::fs::read_to_string(&list).unwrap().contains("text/csv="));
    }

    /// Two writes at once for different types both land, so the lock covers the read as well as
    /// the write: with only the write locked, both read the empty list while the test holds the
    /// lock, and the second to write drops the first one's type.
    #[test]
    fn two_writes_at_once_keep_both_types() {
        let root = tempfile::tempdir().unwrap();
        let list = root.path().join("mimeapps.list");
        let held = WRITE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let writers: Vec<_> = ["text/csv", "text/tab-separated-values"]
            .into_iter()
            .map(|t| {
                let list = list.clone();
                std::thread::spawn(move || write_defaults(&list, ID, &types(&[t])))
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(held);
        for w in writers {
            w.join().unwrap().unwrap();
        }
        let text = std::fs::read_to_string(&list).unwrap();
        assert!(text.contains("text/csv=") && text.contains("text/tab-separated-values="), "{text}");
    }

    #[test]
    fn writes_the_list_creating_its_folder_and_keeping_its_mode() {
        let root = tempfile::tempdir().unwrap();
        let list = root.path().join("config/mimeapps.list");
        write_defaults(&list, ID, &types(&["text/csv"])).unwrap();
        assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("[Default Applications]\ntext/csv={ID};\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&list, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        write_defaults(&list, ID, &types(&["text/csv", "text/tab-separated-values"])).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&list).unwrap().permissions().mode() & 0o777, 0o644);
        }
        assert!(std::fs::read_to_string(&list).unwrap().contains("text/tab-separated-values="));
    }
}
