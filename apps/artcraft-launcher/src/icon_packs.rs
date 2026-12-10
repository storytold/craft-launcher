//! Icon packs: folders `icon-packs/<name>/<app id>.png` in the launcher profile. A pack picture
//! is a plain PNG file, square, 128 to 2048 px a side; this module is the only writer.
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use artcraft_launcher_core::{CraftApp, catalog::AppKind, hosted_catalog};
use image::{ImageFormat, ImageReader, Limits};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PACKS: usize = 32;
const MAX_NAME_CHARS: usize = 48;
const SIDES: std::ops::RangeInclusive<u32> = 128..=2048;

/// A pack folder and the apps it has a valid picture for, in catalog order.
pub struct PackInfo {
    pub name: String,
    pub apps: Vec<&'static str>,
}

fn official_ids() -> impl Iterator<Item = &'static str> {
    hosted_catalog::apps().iter().filter(|a| a.kind == AppKind::Official).map(|a| a.id)
}

/// Accepts a name that is a safe folder name on every OS.
pub fn check_name(name: &str) -> Result<(), String> {
    let chars = name.chars().count();
    if chars == 0 || chars > MAX_NAME_CHARS {
        return Err(format!("A pack name has 1 to {MAX_NAME_CHARS} characters"));
    }
    if name.chars().any(|c| c.is_control() || "/\\:*?\"<>|".contains(c)) {
        return Err("A pack name cannot hold / \\ : * ? \" < > | or control characters".into());
    }
    if name.starts_with(['.', ' ']) || name.ends_with(['.', ' ']) {
        return Err("A pack name cannot start or end with a dot or a space".into());
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']));
    if ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT") {
        return Err("This name is reserved by Windows".into());
    }
    Ok(())
}

/// Reads a pack picture and returns its bytes when they are a whole, square PNG of 128 to 2048 px.
pub fn validate_picture(path: &Path) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("The picture is not a regular file".into());
    }
    // shortcut: check-then-open leaves a race; upgrade when std offers a no-follow open.
    let mut bytes = Vec::new();
    File::open(path).map_err(|e| e.to_string())?.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("The picture exceeds 8 MiB".into());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(*SIDES.end());
    limits.max_image_height = Some(*SIDES.end());
    limits.max_alloc = Some(64 * 1024 * 1024);
    let mut reader = ImageReader::with_format(std::io::Cursor::new(&bytes), ImageFormat::Png);
    reader.limits(limits);
    // Decoding to the end proves the file is whole.
    let image = reader.decode().map_err(|e| e.to_string())?;
    if image.width() != image.height() || !SIDES.contains(&image.width()) {
        return Err(format!("The picture must be square, {} to {} px a side", SIDES.start(), SIDES.end()));
    }
    Ok(bytes)
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// The picture of `app` in `pack` when there is a valid one. Official apps only.
pub fn picture(root: &Path, pack: &str, app: &CraftApp) -> Option<PathBuf> {
    check_name(pack).ok()?;
    if app.kind != AppKind::Official {
        return None;
    }
    let path = root.join(pack).join(format!("{}.png", app.id));
    validate_picture(&path).ok().map(|_| path)
}

/// Up to 32 packs, sorted by lowercase name. Folders with a bad name are skipped.
pub fn list(root: &Path) -> Vec<PackInfo> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| is_real_dir(&e.path()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| check_name(n).is_ok())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.truncate(MAX_PACKS);
    names
        .into_iter()
        .map(|name| {
            let apps = hosted_catalog::apps().iter().filter(|a| picture(root, &name, a).is_some()).map(|a| a.id).collect();
            PackInfo { name, apps }
        })
        .collect()
}

/// Creates pack `name` from `pictures` (app id, source path) or changes nothing.
pub fn create(root: &Path, name: &str, pictures: &[(&'static str, PathBuf)]) -> Result<(), String> {
    check_name(name)?;
    if pictures.is_empty() {
        return Err("A pack needs at least one picture".into());
    }
    let wanted = name.to_lowercase();
    let taken = fs::read_dir(root).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().to_lowercase() == wanted);
    if taken {
        return Err("A pack with this name exists".into());
    }
    let official: Vec<&str> = official_ids().collect();
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    // The temporary folder is removed on drop, so any error below leaves nothing in `root`.
    let temp = tempfile::Builder::new().prefix(".new-").tempdir_in(root).map_err(|e| e.to_string())?;
    for (id, source) in pictures {
        if !official.contains(id) {
            return Err(format!("{id} is not an official app"));
        }
        let bytes = validate_picture(source)?;
        fs::write(temp.path().join(format!("{id}.png")), bytes).map_err(|e| e.to_string())?;
    }
    let dir = temp.keep();
    fs::rename(&dir, root.join(name)).map_err(|e| {
        let _ = fs::remove_dir_all(&dir);
        e.to_string()
    })
}

/// For each official app, the file in `folder` named `<id>.png` in any letter case. Not validated.
pub fn scan_folder(folder: &Path) -> Vec<(&'static str, PathBuf)> {
    let files: Vec<(String, PathBuf)> =
        fs::read_dir(folder).into_iter().flatten().flatten().map(|e| (e.file_name().to_string_lossy().to_lowercase(), e.path())).collect();
    official_ids()
        .filter_map(|id| {
            let want = format!("{id}.png");
            files.iter().find(|(n, _)| *n == want).map(|(_, p)| (id, p.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(side_w: u32, side_h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(side_w, side_h).write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, bytes).unwrap();
        p
    }

    fn two_ids() -> (&'static str, &'static str) {
        let mut ids = official_ids();
        (ids.next().unwrap(), ids.next().unwrap())
    }

    #[test]
    fn a_good_pack_is_created_and_listed() {
        let src = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let (a, b) = two_ids();
        let pa = write(src.path(), "a.png", &png(128, 128));
        let pb = write(src.path(), "b.png", &png(256, 256));
        create(root.path(), "Mine", &[(a, pa), (b, pb)]).unwrap();
        let packs = list(root.path());
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].name, "Mine");
        assert!(packs[0].apps.contains(&a) && packs[0].apps.contains(&b));
        let app = CraftApp::by_id(a).unwrap();
        assert!(picture(root.path(), "Mine", app).is_some());
        assert!(picture(root.path(), "../Mine", app).is_none());
    }

    #[test]
    fn one_bad_picture_leaves_no_trace() {
        let src = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let (a, b) = two_ids();
        let good = write(src.path(), "g.png", &png(128, 128));
        let bad = write(src.path(), "b.png", &png(100, 200));
        assert!(create(root.path(), "Mine", &[(a, good), (b, bad)]).is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn rejected_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let whole = png(256, 256);
        let mut cases: Vec<(&str, PathBuf)> = vec![
            ("too big", write(dir.path(), "big.png", &vec![0; 8 * 1024 * 1024 + 1])),
            ("non-square", write(dir.path(), "ns.png", &png(100, 200))),
            ("127", write(dir.path(), "127.png", &png(127, 127))),
            ("2049", write(dir.path(), "2049.png", &png(2049, 2049))),
            ("truncated", write(dir.path(), "cut.png", &whole[..whole.len() / 2])),
        ];
        let folder = dir.path().join("photocraft.png");
        fs::create_dir(&folder).unwrap();
        cases.push(("directory", folder));
        #[cfg(unix)]
        {
            let target = write(dir.path(), "real.png", &whole);
            let link = dir.path().join("link.png");
            std::os::unix::fs::symlink(target, &link).unwrap();
            cases.push(("symlink", link));
        }
        for (what, path) in cases {
            assert!(validate_picture(&path).is_err(), "{what} was accepted");
        }
        assert!(validate_picture(&write(dir.path(), "ok.png", &whole)).is_ok());
    }

    #[test]
    fn rejected_names() {
        let long = "x".repeat(MAX_NAME_CHARS + 1);
        for name in ["", "a/b", "CON", "con.txt", "x.", " x", &long, ".."] {
            assert!(check_name(name).is_err(), "{name:?} was accepted");
        }
        for name in ["Mine", "my pack", "x".repeat(MAX_NAME_CHARS).as_str(), "COM10"] {
            assert!(check_name(name).is_ok(), "{name:?} was refused");
        }
    }

    #[test]
    fn duplicate_name_ignores_case() {
        let src = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        let p = write(src.path(), "a.png", &png(128, 128));
        create(root.path(), "Mine", &[(a, p.clone())]).unwrap();
        assert!(create(root.path(), "mine", &[(a, p)]).is_err());
        assert_eq!(list(root.path()).len(), 1);
    }

    #[test]
    fn list_skips_bad_folders_and_caps() {
        let root = tempfile::tempdir().unwrap();
        for i in 0..MAX_PACKS + 3 {
            fs::create_dir(root.path().join(format!("p{i:02}"))).unwrap();
        }
        fs::create_dir(root.path().join("con")).unwrap();
        fs::create_dir(root.path().join(".new-x")).unwrap();
        write(root.path(), "file", b"x");
        let packs = list(root.path());
        assert_eq!(packs.len(), MAX_PACKS);
        assert!(packs.iter().all(|p| check_name(&p.name).is_ok()));
    }

    #[test]
    fn scan_folder_matches_ids_ignoring_case() {
        let dir = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        write(dir.path(), &format!("{}.PNG", a.to_uppercase()), b"x");
        write(dir.path(), "other.png", b"x");
        let found = scan_folder(dir.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, a);
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_source_path_works() {
        use std::os::unix::ffi::OsStrExt;
        let src = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        let p = src.path().join(std::ffi::OsStr::from_bytes(b"pic\xff.png"));
        fs::write(&p, png(128, 128)).unwrap();
        create(root.path(), "Mine", &[(a, p)]).unwrap();
    }
}
