//! Theme files to and from the person's own folders, for Settings > Appearance > Themes: a file
//! someone shared is read to be added to the suite library, and a library theme's file is written
//! where the person chooses, to share.
//!
//! Invariants: the person picks every path in the system's file dialog. No more of a file is
//! read than a theme can hold, counted on the open file itself and not on a size asked for
//! beforehand; the suite's theme store then parses and checks it, so nothing here trusts what it
//! holds. A file is written beside the one the person named and then put in its place, so a write
//! that fails leaves what was there whole. Nothing else is written.

use std::io::Read;
use std::path::Path;

use artcraft_launcher_ui_egui::theme_suite::library::THEME_FILE_MAX;

/// Asks for a theme file and reads it. `Ok(None)` when the person cancels.
pub fn open() -> Result<Option<Vec<u8>>, String> {
    let Some(path) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() else { return Ok(None) };
    read(&path).map(Some)
}

/// Asks where to save theme `name`'s file and writes `bytes` there. `Ok(false)` when the person
/// cancels.
pub fn save(name: &str, bytes: &[u8]) -> Result<bool, String> {
    let Some(target) = rfd::FileDialog::new().set_file_name(file_name(name)).add_filter("JSON", &["json"]).save_file() else {
        return Ok(false);
    };
    write(&target, bytes).map(|()| true)
}

/// Puts `bytes` at `target` as a whole new file. A file already there is replaced only once the
/// new one is complete, never written into, so a write that fails leaves it as it was.
fn write(target: &Path, bytes: &[u8]) -> Result<(), String> {
    artcraft_launcher_native::paths::write_atomic(target, bytes)
}

/// The file's bytes, refused when it holds more than a theme can.
fn read(path: &Path) -> Result<Vec<u8>, String> {
    read_limited(std::fs::File::open(path).map_err(|e| e.to_string())?)
}

/// Everything `source` holds, refused when that is more than a theme can be. It reads one byte
/// past the limit to tell a full theme from an oversized one, so the limit holds for a file that
/// grows after it is opened and for one that reports no size.
fn read_limited(source: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    source.take(THEME_FILE_MAX as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > THEME_FILE_MAX {
        return Err(artcraft_launcher_ui_egui::i18n::t("That file is too large to be a theme.").to_owned());
    }
    Ok(bytes)
}

/// A file name for theme `name`: its letters, digits, spaces, hyphens and underscores, so a name
/// cannot carry a path or a character a file system refuses.
fn file_name(name: &str) -> String {
    let kept: String = name.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).collect();
    let kept = kept.trim();
    format!("{}.json", if kept.is_empty() { "theme" } else { kept })
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use super::{THEME_FILE_MAX, file_name, read, read_limited, write};

    #[test]
    fn a_theme_name_cannot_put_a_path_in_the_file_name() {
        for name in ["../../evil", "C:\\Windows\\x", "a/b", "..", ""] {
            let file = file_name(name);
            assert!(!file.contains(['/', '\\', ':']) && !file.starts_with('.'), "{name:?} gave {file:?}");
            assert!(file.ends_with(".json") && file.len() > ".json".len(), "{name:?} gave {file:?}");
        }
        assert_eq!(file_name("Moss green 2"), "Moss green 2.json");
    }

    #[test]
    fn a_file_larger_than_a_theme_is_refused_and_a_theme_sized_one_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("small.json");
        std::fs::write(&small, b"{}").unwrap();
        assert_eq!(read(&small).unwrap(), b"{}");
        let full = vec![b' '; THEME_FILE_MAX];
        std::fs::write(&small, &full).unwrap();
        assert_eq!(read(&small).unwrap(), full);
        let large = dir.path().join("large.json");
        std::fs::write(&large, vec![b' '; THEME_FILE_MAX + 1]).unwrap();
        assert!(read(&large).is_err());
    }

    #[test]
    fn the_limit_holds_for_a_source_that_reports_no_size() {
        assert!(read_limited(std::io::repeat(b' ')).is_err());
        let full = std::io::repeat(b' ').take(THEME_FILE_MAX as u64);
        assert_eq!(read_limited(full).unwrap().len(), THEME_FILE_MAX);
    }

    /// A device reports a size of zero and never ends, so only a limit on the read stops it.
    #[cfg(unix)]
    #[test]
    fn a_file_whose_reported_size_is_wrong_is_still_refused() {
        assert!(read(std::path::Path::new("/dev/zero")).is_err());
    }

    /// A second name for the old file shows whether the export wrote into it: written in place,
    /// both names would show the new bytes, and a write that failed part way would lose the old.
    #[test]
    fn an_export_replaces_the_old_file_and_never_writes_into_it() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("Moss.json");
        let kept = dir.path().join("kept.json");
        std::fs::write(&target, b"old theme").unwrap();
        std::fs::hard_link(&target, &kept).unwrap();
        write(&target, b"new theme").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new theme");
        assert_eq!(std::fs::read(&kept).unwrap(), b"old theme");
    }

    #[test]
    fn an_export_that_fails_leaves_what_was_there_and_nothing_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("Moss.json");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("inside.json"), b"old theme").unwrap();
        assert!(write(&target, b"new theme").is_err());
        assert_eq!(std::fs::read(target.join("inside.json")).unwrap(), b"old theme");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
