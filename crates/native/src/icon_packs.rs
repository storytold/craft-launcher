//! Icon packs the user imported, kept on disk under [`Paths::icon_packs`](crate::paths::Paths::icon_packs).
//!
//! The folder holds `packs.tsv` (one `imported/<slug>` id and its label per row, tab separated)
//! and one folder per pack with a 512 x 512 `<app>.png` for each app the pack covers. Every input
//! is hostile: a file the user picked, and a registry or folder somebody edited by hand.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use artcraft_launcher_core::icons::{IMPORTED_PREFIX, check_label, png_dimensions, slug_for};
use artcraft_launcher_core::{ImportedPack, SUITE};

const MAX_PACKS: usize = 32;
const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_REGISTRY: u64 = 64 * 1024;
const MIN_SIDE: u32 = 128;
const MAX_SIDE: u32 = 2048;
const MASTER: u32 = 512;
const REGISTRY: &str = "packs.tsv";

/// The slug of a well-formed pack id: `imported/<slug>` with a non-empty slug of `a-z0-9-`.
fn slug_of(id: &str) -> Option<&str> {
    let slug = id.strip_prefix(IMPORTED_PREFIX)?;
    (!slug.is_empty() && slug.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')).then_some(slug)
}

/// Reads at most `cap` bytes of `path`; `None` when the file is longer.
fn read_capped(path: &Path, cap: u64) -> Result<Option<Vec<u8>>, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(cap + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    Ok((bytes.len() as u64 <= cap).then_some(bytes))
}

/// The registry's well-formed rows, `(id, label)`, without duplicates. Bad rows are logged.
fn read_rows(root: &Path) -> Vec<(String, String)> {
    let path = root.join(REGISTRY);
    let text = match read_capped(&path, MAX_REGISTRY) {
        Ok(Some(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
        Ok(None) => {
            log::warn!("{} is longer than {MAX_REGISTRY} bytes; no imported icon packs are loaded", path.display());
            return Vec::new();
        }
        Err(_) => return Vec::new(),
    };
    let mut rows: Vec<(String, String)> = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let row = line.split_once('\t').filter(|(id, label)| slug_of(id).is_some() && check_label(label).is_ok_and(|checked| checked == *label));
        match row {
            Some((id, _)) if rows.iter().any(|(seen, _)| seen == id) => log::warn!("icon pack {id} is listed twice; the first row stays"),
            Some((id, label)) => rows.push((id.to_string(), label.to_string())),
            None => log::warn!("skipped a bad row in {}", path.display()),
        }
    }
    rows
}

fn write_rows(root: &Path, rows: &[(String, String)]) -> Result<(), String> {
    let text: String = rows.iter().map(|(id, label)| format!("{id}\t{label}\n")).collect();
    crate::paths::write_atomic(&root.join(REGISTRY), text.as_bytes())
}

/// Every imported pack on disk. A bad row, file or folder is skipped and logged; this never fails.
pub fn load(root: &Path) -> Vec<ImportedPack> {
    let mut packs = Vec::new();
    for (id, label) in read_rows(root) {
        let Some(slug) = slug_of(&id) else { continue };
        let folder = root.join(slug);
        let mut art = Vec::new();
        for app in SUITE.iter() {
            let path = folder.join(format!("{}.png", app.id));
            if !path.is_file() {
                continue;
            }
            match read_capped(&path, MAX_FILE) {
                Ok(Some(bytes)) if png_dimensions(&bytes) == Some((MASTER, MASTER)) => art.push((app.id.to_string(), Arc::<[u8]>::from(bytes))),
                Ok(_) => log::warn!("skipped {}: not a {MASTER} px PNG", path.display()),
                Err(e) => log::warn!("skipped {}: {e}", path.display()),
            }
        }
        if art.is_empty() {
            log::warn!("skipped icon pack {id}: no readable artwork");
        } else {
            packs.push(ImportedPack { id, label, art });
        }
    }
    packs
}

/// One input file as a 512 x 512 PNG, or why it can't be one.
fn master(app: &str, path: &Path) -> Result<Vec<u8>, String> {
    if !SUITE.iter().any(|known| known.id == app) {
        return Err("not a Craft app".to_string());
    }
    let len = std::fs::metadata(path).map_err(|e| format!("can't read the file ({e})"))?.len();
    if len > MAX_FILE {
        return Err("the file is larger than 8 MiB".to_string());
    }
    let bytes = read_capped(path, MAX_FILE).map_err(|e| format!("can't read the file ({e})"))?.ok_or("the file is larger than 8 MiB")?;
    let (width, height) = png_dimensions(&bytes).ok_or("not a PNG file")?;
    if width != height {
        return Err(format!("the picture is {width} x {height} px, not square"));
    }
    if !(MIN_SIDE..=MAX_SIDE).contains(&width) {
        return Err(format!("the picture is {width} x {height} px; its sides must be {MIN_SIDE} to {MAX_SIDE} px"));
    }
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).map_err(|e| format!("not a readable PNG ({e})"))?;
    let small = image::imageops::resize(&image.to_rgba8(), MASTER, MASTER, image::imageops::FilterType::Lanczos3);
    let mut out = Vec::new();
    small.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).map_err(|e| format!("couldn't encode the icon ({e})"))?;
    Ok(out)
}

/// Stores `files` (`(app id, PNG path)`) in a pack and returns its id: a new pack named `label`
/// when `pack` is `None`, else that existing pack, renamed to `label`. All or nothing: every file
/// is checked before anything is written, and the error names each failed file on its own line.
pub fn import(root: &Path, pack: Option<&str>, label: &str, files: &[(String, PathBuf)]) -> Result<String, String> {
    let label = check_label(label)?;
    if pack.is_none() && files.is_empty() {
        return Err("Pick at least one picture for the new pack.".to_string());
    }
    let mut rows = read_rows(root);
    let id = match pack {
        Some(id) => {
            slug_of(id).filter(|_| rows.iter().any(|(known, _)| known == id)).ok_or("That icon pack doesn't exist.")?;
            id.to_string()
        }
        None => {
            if rows.len() >= MAX_PACKS {
                return Err(format!("There can be at most {MAX_PACKS} imported icon packs."));
            }
            let taken: Vec<&str> = rows.iter().filter_map(|(id, _)| slug_of(id)).collect();
            format!("{IMPORTED_PREFIX}{}", slug_for(&label, &taken))
        }
    };
    let mut masters = Vec::new();
    let mut failures = Vec::new();
    for (app, path) in files {
        match master(app, path) {
            Ok(png) => masters.push((app, png)),
            Err(reason) => failures.push(format!("{app}: {reason}")),
        }
    }
    if !failures.is_empty() {
        return Err(failures.join("\n"));
    }
    let slug = slug_of(&id).ok_or("That icon pack doesn't exist.")?;
    for (app, png) in &masters {
        crate::paths::write_atomic(&root.join(slug).join(format!("{app}.png")), png)?;
    }
    match rows.iter_mut().find(|(known, _)| *known == id) {
        Some(row) => row.1 = label,
        None => rows.push((id.clone(), label)),
    }
    write_rows(root, &rows)?;
    Ok(id)
}

/// Deletes an imported pack: its row and its folder. Only ids under `imported/` that exist.
pub fn remove(root: &Path, pack: &str) -> Result<(), String> {
    let slug = slug_of(pack).ok_or("That is not an imported icon pack.")?;
    let mut rows = read_rows(root);
    let folder = root.join(slug);
    if !rows.iter().any(|(id, _)| id == pack) && !folder.is_dir() {
        return Err("That icon pack doesn't exist.".to_string());
    }
    rows.retain(|(id, _)| id != pack);
    write_rows(root, &rows)?;
    match std::fs::remove_dir_all(&folder) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("couldn't delete {} ({e})", folder.display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 90, 255]));
        let mut out = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn one(dir: &Path, app: &str, side: u32) -> Vec<(String, PathBuf)> {
        vec![(app.to_string(), file(dir, &format!("{app}-{side}.png"), &png(side, side)))]
    }

    fn pack_folders(root: &Path) -> Vec<String> {
        std::fs::read_dir(root)
            .map(|d| d.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn a_square_png_is_imported_as_a_512_master() {
        let (src, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let id = import(root.path(), None, "Neon", &one(src.path(), "photocraft", 1024)).unwrap();
        assert!(id.starts_with("imported/"));
        let packs = load(root.path());
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].label, "Neon");
        assert_eq!(packs[0].id, id);
        assert_eq!(packs[0].art.len(), 1);
        assert_eq!(packs[0].art[0].0, "photocraft");
        assert_eq!(png_dimensions(&packs[0].art[0].1), Some((512, 512)));
    }

    #[test]
    fn every_bad_file_is_named_and_nothing_is_written() {
        let (src, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = root.path().join("packs");
        let files = vec![
            ("photocraft".to_string(), file(src.path(), "a.png", &png(1024, 1024))),
            ("vectorcraft".to_string(), file(src.path(), "b.png", &png(300, 200))),
            ("filmcraft".to_string(), file(src.path(), "c.png", &png(64, 64))),
            ("pdfcraft".to_string(), file(src.path(), "d.png", b"this is not a png")),
            ("lightcraft".to_string(), src.path().join("missing.png")),
            ("notanapp".to_string(), file(src.path(), "e.png", &png(1024, 1024))),
        ];
        let text = import(&root, None, "Neon", &files).unwrap_err();
        for app in ["vectorcraft", "filmcraft", "pdfcraft", "lightcraft", "notanapp"] {
            assert!(text.contains(app), "{app} missing from {text}");
        }
        assert!(!text.contains("photocraft"), "{text}");
        assert!(load(&root).is_empty());
        assert!(pack_folders(&root).is_empty());
        assert!(!root.join(REGISTRY).exists());
    }

    #[test]
    fn a_header_claiming_a_huge_image_is_refused_before_decoding() {
        let (src, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&30000u32.to_be_bytes());
        bytes.extend_from_slice(&30000u32.to_be_bytes());
        let files = vec![("photocraft".to_string(), file(src.path(), "huge.png", &bytes))];
        let text = import(root.path(), None, "Neon", &files).unwrap_err();
        assert!(text.contains("photocraft"), "{text}");
        assert!(load(root.path()).is_empty());
    }

    #[test]
    fn a_file_over_8_mib_is_refused() {
        let (src, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let big = vec![0u8; 8 * 1024 * 1024 + 1];
        let files = vec![("photocraft".to_string(), file(src.path(), "big.png", &big))];
        let text = import(root.path(), None, "Neon", &files).unwrap_err();
        assert!(text.contains("photocraft"), "{text}");
    }

    #[test]
    fn adding_to_a_pack_keeps_its_other_apps_and_can_rename_it() {
        let (src, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let id = import(root.path(), None, "Neon", &one(src.path(), "photocraft", 256)).unwrap();
        let again = import(root.path(), Some(&id), "Neon 2", &one(src.path(), "vectorcraft", 256)).unwrap();
        assert_eq!(again, id);
        let packs = load(root.path());
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].label, "Neon 2");
        let apps: Vec<&str> = packs[0].art.iter().map(|(app, _)| app.as_str()).collect();
        assert!(apps.contains(&"photocraft") && apps.contains(&"vectorcraft"), "{apps:?}");
    }

    #[test]
    fn a_new_pack_needs_a_file_and_a_label() {
        let (src, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        assert!(import(root.path(), None, "Neon", &[]).is_err());
        assert!(import(root.path(), None, "   ", &one(src.path(), "photocraft", 128)).is_err());
        assert!(load(root.path()).is_empty());
    }

    #[test]
    fn the_33rd_pack_is_refused() {
        let (src, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let files = one(src.path(), "photocraft", 128);
        for n in 0..32 {
            import(root.path(), None, &format!("Pack {n}"), &files).unwrap();
        }
        assert!(import(root.path(), None, "One too many", &files).is_err());
        assert_eq!(load(root.path()).len(), 32);
    }

    #[test]
    fn a_hand_edited_registry_loses_only_its_bad_rows() {
        let (src, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let id = import(root.path(), None, "Good", &one(src.path(), "photocraft", 128)).unwrap();
        let folder = root.path().join("texty");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("photocraft.png"), b"just text").unwrap();
        let mut rows = std::fs::read_to_string(root.path().join(REGISTRY)).unwrap();
        for extra in [
            format!("{id}\tGood again"),
            "mono\tMono".to_string(),
            "imported/../x\tEscape".to_string(),
            "imported/missing\tMissing".to_string(),
            "imported/texty\tText".to_string(),
            "imported/\tEmpty".to_string(),
        ] {
            rows.push_str(&format!("{extra}\n"));
        }
        std::fs::write(root.path().join(REGISTRY), rows).unwrap();
        let packs = load(root.path());
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].id, id);
        assert_eq!(packs[0].label, "Good");
    }

    #[test]
    fn remove_deletes_folder_and_row_and_refuses_bundled_ids() {
        let (src, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let id = import(root.path(), None, "Neon", &one(src.path(), "photocraft", 128)).unwrap();
        assert_eq!(pack_folders(root.path()).len(), 1);
        remove(root.path(), &id).unwrap();
        assert!(load(root.path()).is_empty());
        assert!(pack_folders(root.path()).is_empty());
        assert!(remove(root.path(), "initial-icons/dark").is_err());
    }
}
