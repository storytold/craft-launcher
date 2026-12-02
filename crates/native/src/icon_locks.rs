//! The pictures of locked app icons, in `<Paths::data>/icon-locks/<app id>.png`.
//!
//! A lock keeps a snapshot of an app's icon, so a later change or removal of the pack it came
//! from does not change the icon. Every file here is hostile input: another program or the user
//! may have written or replaced it. [`load`] walks the suite's own app ids, never the folder, and
//! serves a file only when it passes the importer's checks.

use std::path::Path;
use std::sync::Arc;

use artcraft_launcher_core::SUITE;
use artcraft_launcher_core::icons::{png_dimensions, png_is_whole, suite_app};

use crate::icon_packs::{MAX_FILE, MAX_SIDE, MIN_SIDE, is_link, read_regular, remove_file_quiet};
use crate::paths::write_atomic;

/// The id of an app of the suite, as the suite spells it; any other string is refused.
fn suite_id(app: &str) -> Result<&'static str, String> {
    suite_app(app).map(|known| known.id).ok_or_else(|| format!("{app}: not an app of the Craft suite"))
}

/// Why `bytes` can't be a snapshot: the checks of an imported picture, and a whole file.
fn check_bytes(bytes: &[u8]) -> Result<(), String> {
    let (width, height) = png_dimensions(bytes).ok_or("not a PNG file")?;
    if width != height {
        return Err(format!("the picture is {width} x {height} px, not square"));
    }
    if !(MIN_SIDE..=MAX_SIDE).contains(&width) {
        return Err(format!("the picture is {width} px; its sides must be {MIN_SIDE} to {MAX_SIDE} px"));
    }
    if !png_is_whole(bytes) {
        return Err("the PNG is cut off".to_string());
    }
    Ok(())
}

/// One snapshot file's bytes, or why it can't be served. A symbolic link is refused: it may
/// point at any file.
fn checked(path: &Path) -> Result<Vec<u8>, String> {
    if is_link(path) {
        return Err("the file is a link".to_string());
    }
    let bytes = read_regular(path, MAX_FILE)?.ok_or("the file is larger than 8 MiB")?;
    check_bytes(&bytes)?;
    Ok(bytes)
}

/// The snapshot of each locked app, `(app id, PNG bytes)`. A missing folder is an empty list; a
/// file that fails a check is skipped and logged.
pub fn load(root: &Path) -> Vec<(String, Arc<[u8]>)> {
    let mut locked = Vec::new();
    for app in SUITE.iter() {
        let path = root.join(format!("{}.png", app.id));
        if !path.exists() {
            continue;
        }
        match checked(&path) {
            Ok(bytes) => locked.push((app.id.to_string(), Arc::<[u8]>::from(bytes))),
            Err(e) => log::warn!("skipped {}: {e}", path.display()),
        }
    }
    locked
}

/// Locks `app`: `Some(png)` stores that picture once it passes the checks of [`load`], `None` locks the app's own icon, which needs no
/// file, so an older picture is deleted.
pub fn lock(root: &Path, app: &str, png: Option<&[u8]>) -> Result<(), String> {
    let path = root.join(format!("{}.png", suite_id(app)?));
    match png {
        Some(bytes) => {
            check_bytes(bytes).map_err(|e| format!("{app}: {e}"))?;
            std::fs::create_dir_all(root).map_err(|e| format!("can't create {}: {e}", root.display()))?;
            write_atomic(&path, bytes)
        }
        None => remove_file_quiet(&path).map_err(|e| format!("can't delete {}: {e}", path.display())),
    }
}

/// Unlocks `app`: deletes its picture. An app with none is fine.
pub fn unlock(root: &Path, app: &str) -> Result<(), String> {
    let path = root.join(format!("{}.png", suite_id(app)?));
    remove_file_quiet(&path).map_err(|e| format!("can't delete {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon_packs::{self, test_png};
    use artcraft_launcher_core::Registry;

    fn names(root: &Path) -> Vec<String> {
        std::fs::read_dir(root).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
    }

    #[test]
    fn a_locked_picture_outlives_its_pack() {
        let (src, packs, locks) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let png = src.path().join("p.png");
        std::fs::write(&png, test_png(256, 256, [200, 30, 90])).unwrap();
        let id = icon_packs::import(packs.path(), None, "Neon", &[("photocraft".to_string(), png)]).unwrap();
        let art = Registry::new(icon_packs::load(packs.path())).artwork("photocraft", &id).unwrap();
        let bytes: Vec<u8> = art.png.as_ref().to_vec();
        lock(locks.path(), "photocraft", Some(&bytes)).unwrap();
        icon_packs::remove(packs.path(), &id).unwrap();
        let loaded = load(locks.path());
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].0, "photocraft");
        assert_eq!(&*loaded[0].1, bytes.as_slice());
    }

    #[test]
    fn unlocking_deletes_the_picture() {
        let locks = tempfile::tempdir().unwrap();
        lock(locks.path(), "photocraft", Some(&test_png(256, 256, [1, 2, 3]))).unwrap();
        assert_eq!(load(locks.path()).len(), 1);
        unlock(locks.path(), "photocraft").unwrap();
        assert!(!locks.path().join("photocraft.png").exists());
        assert!(load(locks.path()).is_empty());
        unlock(locks.path(), "photocraft").unwrap();
    }

    #[test]
    fn locking_the_own_icon_clears_an_old_picture() {
        let locks = tempfile::tempdir().unwrap();
        std::fs::write(locks.path().join("photocraft.png"), test_png(256, 256, [1, 2, 3])).unwrap();
        lock(locks.path(), "photocraft", None).unwrap();
        assert!(!names(locks.path()).contains(&"photocraft.png".to_string()));
    }

    #[test]
    fn a_lock_outside_the_suite_is_refused() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("icon-locks");
        for app in ["../photocraft", "photocraft/../x", "notanapp", ""] {
            let text = lock(&root, app, Some(&test_png(256, 256, [1, 2, 3]))).unwrap_err();
            assert_eq!(text, format!("{app}: not an app of the Craft suite"));
            assert!(lock(&root, app, None).is_err());
            assert!(unlock(&root, app).is_err());
        }
        assert!(!root.exists());
        assert!(names(parent.path()).is_empty());
    }

    #[test]
    fn a_broken_picture_is_skipped() {
        let locks = tempfile::tempdir().unwrap();
        let put = |name: &str, bytes: &[u8]| std::fs::write(locks.path().join(name), bytes).unwrap();
        put("photocraft.png", b"not a png");
        put("vectorcraft.png", &test_png(300, 200, [1, 2, 3]));
        put("lightcraft.png", &test_png(512, 512, [1, 2, 3]));
        put("notes.png", &test_png(256, 256, [1, 2, 3]));
        let loaded = load(locks.path());
        assert_eq!(loaded.iter().map(|(app, _)| app.as_str()).collect::<Vec<_>>(), ["lightcraft"]);
    }

    #[test]
    fn a_cut_off_picture_is_skipped() {
        let locks = tempfile::tempdir().unwrap();
        let mut cut = test_png(256, 256, [1, 2, 3]);
        cut.truncate(cut.len() - 5);
        std::fs::write(locks.path().join("photocraft.png"), &cut).unwrap();
        std::fs::write(locks.path().join("lightcraft.png"), test_png(256, 256, [1, 2, 3])).unwrap();
        let loaded = load(locks.path());
        assert_eq!(loaded.iter().map(|(app, _)| app.as_str()).collect::<Vec<_>>(), ["lightcraft"]);
    }

    /// Not compiled on this Windows machine; the fork CI runs it.
    #[cfg(unix)]
    #[test]
    fn a_linked_picture_is_skipped() {
        let (locks, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let target = outside.path().join("elsewhere.png");
        std::fs::write(&target, test_png(256, 256, [1, 2, 3])).unwrap();
        std::os::unix::fs::symlink(&target, locks.path().join("photocraft.png")).unwrap();
        assert!(load(locks.path()).is_empty());
    }

    #[test]
    fn a_picture_that_fails_the_checks_is_not_stored() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("icon-locks");
        let mut cut = test_png(256, 256, [1, 2, 3]);
        cut.truncate(cut.len() - 5);
        let bad =
            [b"not a png".to_vec(), test_png(300, 200, [1, 2, 3]), test_png(8, 8, [1, 2, 3]), test_png(MAX_SIDE + 1, MAX_SIDE + 1, [1, 2, 3]), cut];
        for bytes in &bad {
            assert!(lock(&root, "photocraft", Some(bytes)).is_err());
            assert!(!root.exists(), "nothing is written");
        }
    }
}
