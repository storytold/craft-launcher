//! Theme files to and from the person's own folders, for Settings > Appearance > Themes: a file
//! someone shared is read to be added to the suite library, and a library theme's file is written
//! where the person chooses, to share.
//!
//! Invariants: the person picks every path in the system's file dialog. A file is read whole only
//! when it is no larger than a theme can be; the suite's theme store then parses and checks it,
//! so nothing here trusts what it holds. Nothing is written but the one file the person named.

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
    artcraft_launcher_native::paths::write_atomic(&target, bytes).map(|()| true)
}

/// Read one extra byte to distinguish a full theme from an oversized one, even if the file grows.
fn read(path: &Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(THEME_FILE_MAX as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > THEME_FILE_MAX {
        return Err("that file is too large to be a theme".into());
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
    use super::{THEME_FILE_MAX, file_name, read};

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
}
