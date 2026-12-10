//! Icon packs: folders `icon-packs/<name>/<app id>.png` in the launcher profile. A pack picture
//! is a plain PNG file, square, 128 to 2048 px a side; this module is the only writer.
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use artcraft_launcher_core::{CraftApp, catalog::AppKind, hosted_catalog};
use artcraft_launcher_ui_egui::IconPackInfo;
use image::{ImageFormat, ImageReader, Limits};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PACKS: usize = 32;
const MAX_NAME_CHARS: usize = 48;
/// The decoded size a picture may take, for the check here and for every later decode.
pub const MAX_DECODE_ALLOC: u64 = 64 * 1024 * 1024;
const SIDES: std::ops::RangeInclusive<u32> = 128..=2048;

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
    let numbered = |p: &str| {
        let mut rest = stem.strip_prefix(p).unwrap_or("").chars();
        matches!((rest.next(), rest.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
    };
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT") {
        return Err("This name is reserved by Windows".into());
    }
    Ok(())
}

/// Why a picture was refused: `Unreadable` is a failed read of a file that may be fine, so a
/// caller that already shows the picture keeps it; `Invalid` is the picture's own fault.
enum Refusal {
    Unreadable(String),
    Invalid(String),
}

impl Refusal {
    fn io(error: &std::io::Error) -> Self {
        // A file that is not there is a fact about the pack; any other failure may pass.
        if error.kind() == std::io::ErrorKind::NotFound { Self::Invalid(error.to_string()) } else { Self::Unreadable(error.to_string()) }
    }

    fn message(self) -> String {
        match self {
            Self::Unreadable(message) | Self::Invalid(message) => message,
        }
    }
}

fn check_picture(path: &Path) -> Result<Vec<u8>, Refusal> {
    let meta = fs::symlink_metadata(path).map_err(|e| Refusal::io(&e))?;
    if !meta.is_file() {
        return Err(Refusal::Invalid("The picture is not a regular file".into()));
    }
    // shortcut: check-then-open leaves a race; upgrade when std offers a no-follow open.
    let mut bytes = Vec::new();
    File::open(path).map_err(|e| Refusal::io(&e))?.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| Refusal::io(&e))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Refusal::Invalid("The picture exceeds 8 MiB".into()));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(*SIDES.end());
    limits.max_image_height = Some(*SIDES.end());
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    let mut reader = ImageReader::with_format(std::io::Cursor::new(&bytes), ImageFormat::Png);
    reader.limits(limits);
    // Decoding to the end proves the file is whole.
    let image = reader.decode().map_err(|e| Refusal::Invalid(e.to_string()))?;
    if image.width() != image.height() || !SIDES.contains(&image.width()) {
        return Err(Refusal::Invalid(format!("The picture must be square, {} to {} px a side", SIDES.start(), SIDES.end())));
    }
    Ok(bytes)
}

/// Reads a pack picture and returns its bytes when they are a whole, square PNG of 128 to 2048 px.
pub fn validate_picture(path: &Path) -> Result<Vec<u8>, String> {
    check_picture(path).map_err(Refusal::message)
}

/// A link or a Windows reparse point (a junction is one, and `is_dir` is true for it).
fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_link(&m))
}

/// The picture of `app` in `pack` when there is a valid one. Official apps only.
pub fn picture(root: &Path, pack: &str, app: &CraftApp) -> Option<PathBuf> {
    checked_picture(root, pack, app).ok().flatten().map(|(path, _)| path)
}

/// Like `picture`, with the bytes that passed the check, so a caller reads the file once. `Ok(None)`
/// is a picture that is not there or is not valid; `Err` is a file that could not be read now.
pub fn checked_picture(root: &Path, pack: &str, app: &CraftApp) -> Result<Option<(PathBuf, Vec<u8>)>, String> {
    if check_name(pack).is_err() || app.kind != AppKind::Official || !is_real_dir(root) || !is_real_dir(&root.join(pack)) {
        return Ok(None);
    }
    let path = root.join(pack).join(format!("{}.png", app.id));
    if fs::symlink_metadata(&path).is_ok_and(|m| is_link(&m)) {
        return Ok(None);
    }
    match check_picture(&path) {
        Ok(bytes) => Ok(Some((path, bytes))),
        Err(Refusal::Invalid(_)) => Ok(None),
        Err(Refusal::Unreadable(error)) => Err(format!("The picture of {} in pack {pack} could not be read: {error}", app.name)),
    }
}

/// Names of the pack folders, sorted by lowercase name. Folders with a bad name are skipped.
fn pack_names(root: &Path) -> Vec<String> {
    if !is_real_dir(root) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| is_real_dir(&e.path()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| check_name(n).is_ok())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Up to 32 packs, sorted by lowercase name.
/// A pack folder and the apps it has a valid picture for, in catalog order.
pub fn list(root: &Path) -> Vec<IconPackInfo> {
    let mut names = pack_names(root);
    if names.len() > MAX_PACKS {
        log::warn!("{} icon pack folders found; only the first {MAX_PACKS} are shown", names.len());
    }
    names.truncate(MAX_PACKS);
    names
        .into_iter()
        .map(|name| {
            let apps = hosted_catalog::apps().iter().filter(|a| picture(root, &name, a).is_some()).map(|a| a.id).collect();
            IconPackInfo { name, apps }
        })
        .collect()
}

/// Creates pack `name` from `pictures` (app id, source path) or changes nothing.
pub fn create(root: &Path, name: &str, pictures: &[(&'static str, PathBuf)]) -> Result<(), String> {
    check_name(name)?;
    if pictures.is_empty() {
        return Err("A pack needs at least one picture".into());
    }
    if name_taken(root, name, None) {
        return Err("A pack with this name exists".into());
    }
    if pack_names(root).len() >= MAX_PACKS {
        return Err(format!("There can be at most {MAX_PACKS} packs"));
    }
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    if !is_real_dir(root) {
        return Err("The icon packs folder is a link".into());
    }
    // The temporary folder is removed on drop, so any error below leaves nothing in `root`.
    let temp = tempfile::Builder::new().prefix(".new-").tempdir_in(root).map_err(|e| e.to_string())?;
    for (id, source) in pictures {
        check_official(id)?;
        if pictures.iter().filter(|(other, _)| other == id).count() > 1 {
            return Err(format!("{id} has more than one picture"));
        }
        let bytes = validate_picture(source).map_err(|e| format!("{id}: {e}"))?;
        fs::write(temp.path().join(format!("{id}.png")), bytes).map_err(|e| format!("{id}: {e}"))?;
    }
    let dir = temp.keep();
    fs::rename(&dir, root.join(name)).map_err(|e| {
        let _ = fs::remove_dir_all(&dir);
        e.to_string()
    })
}

/// The folder of an existing pack. Refuses a bad name and a link.
fn pack_dir(root: &Path, pack: &str) -> Result<PathBuf, String> {
    check_name(pack)?;
    let dir = root.join(pack);
    if !is_real_dir(root) || !is_real_dir(&dir) {
        return Err("This pack does not exist".into());
    }
    Ok(dir)
}

fn check_official(app_id: &str) -> Result<(), String> {
    if official_ids().any(|id| id == app_id) { Ok(()) } else { Err(format!("{app_id} is not an official app")) }
}

/// Whether an entry of `root` has `name` in any letter case, not counting the entry named exactly `except`.
fn name_taken(root: &Path, name: &str, except: Option<&str>) -> bool {
    let wanted = name.to_lowercase();
    fs::read_dir(root).into_iter().flatten().flatten().any(|e| {
        let entry = e.file_name().to_string_lossy().into_owned();
        entry.to_lowercase() == wanted && except != Some(entry.as_str())
    })
}

/// Renames a pack. Only the letter case of its own name may match an existing name.
pub fn rename(root: &Path, from: &str, to: &str) -> Result<(), String> {
    check_name(to)?;
    let dir = pack_dir(root, from)?;
    if name_taken(root, to, Some(from)) {
        return Err("A pack with this name exists".into());
    }
    fs::rename(dir, root.join(to)).map_err(|e| e.to_string())
}

/// Replaces or adds the picture of `app_id` in `pack`. A bad `source` changes nothing.
pub fn set_picture(root: &Path, pack: &str, app_id: &str, source: &Path) -> Result<(), String> {
    check_official(app_id)?;
    let dir = pack_dir(root, pack)?;
    let bytes = validate_picture(source).map_err(|e| format!("{app_id}: {e}"))?;
    artcraft_launcher_native::paths::write_atomic(&dir.join(format!("{app_id}.png")), &bytes)
}

/// Removes the picture of `app_id` from `pack`. A picture that is not there is fine.
pub fn remove_picture(root: &Path, pack: &str, app_id: &str) -> Result<(), String> {
    check_official(app_id)?;
    let dir = pack_dir(root, pack)?;
    match fs::remove_file(dir.join(format!("{app_id}.png"))) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Whether pack `pack` is there. `Ok(false)` only when the folder is confirmed missing; a lookup
/// that fails is an error, which is no answer.
pub fn exists(root: &Path, pack: &str) -> Result<bool, String> {
    if check_name(pack).is_err() {
        return Ok(false);
    }
    match fs::symlink_metadata(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
        Ok(m) if !m.is_dir() || is_link(&m) => return Err("The icon packs folder is not a folder".into()),
        Ok(_) => {}
    }
    match fs::symlink_metadata(root.join(pack)) {
        Ok(m) => Ok(m.is_dir() && !is_link(&m)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

/// Deletes a pack folder. A pack that is not there is fine; a link is refused.
pub fn delete(root: &Path, pack: &str) -> Result<(), String> {
    check_name(pack)?;
    match fs::symlink_metadata(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        _ if !is_real_dir(root) => return Err("The icon packs folder is not a folder".into()),
        _ => {}
    }
    let dir = root.join(pack);
    match fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
        Ok(m) if m.is_dir() && !is_link(&m) => fs::remove_dir_all(&dir).map_err(|e| e.to_string()),
        Ok(_) => Err("This pack is not a folder".into()),
    }
}

/// For each official app, the file in `folder` named `<id>.png` in any letter case. Not validated.
pub fn scan_folder(folder: &Path) -> Vec<(&'static str, PathBuf)> {
    // Regular files only, so a directory or link named like a picture cannot shadow the real one.
    let files: Vec<(String, PathBuf)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|e| (e.file_name().to_string_lossy().to_lowercase(), e.path()))
        .collect();
    official_ids()
        .filter_map(|id| {
            let want = format!("{id}.png");
            files.iter().find(|(n, _)| *n == want).map(|(_, p)| (id, p.clone()))
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Makes `path` fail to open for reading, as a file another program holds does. `Some` while it
    /// does; `None` where this system cannot (a Unix superuser reads any file).
    pub(crate) fn lock_out(path: &Path) -> Option<impl Sized + use<>> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new().read(true).share_mode(0).open(path).ok()
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0)).ok()?;
            File::open(path).err().map(|_| ())
        }
    }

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
        assert!(create(root.path(), "Mine", &[(a, good), (b, bad)]).unwrap_err().starts_with(&format!("{b}: ")));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn rejected_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let whole = png(256, 256);
        // A whole PNG with trailing bytes: only the size check can refuse it.
        let mut padded = png(128, 128);
        padded.resize(MAX_BYTES as usize + 1, 0);
        let big = write(dir.path(), "big.png", &padded);
        assert!(validate_picture(&big).unwrap_err().contains("8 MiB"));
        let wide = write(dir.path(), "ns.png", &png(128, 256));
        assert!(validate_picture(&wide).unwrap_err().contains("square"));
        let mut cases: Vec<(&str, PathBuf)> = vec![
            ("too big", big),
            ("non-square", wide),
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
        for name in ["", "a/b", "CON", "con.txt", "x.", " x", &long, "..", "COM0", "lpt0", "COM¹", "LPT².txt", "com³", "CONIN$", "conout$.log"] {
            assert!(check_name(name).is_err(), "{name:?} was accepted");
        }
        for name in ["Mine", "my pack", "x".repeat(MAX_NAME_CHARS).as_str(), "COM10", "CONIN", "COM¹²"] {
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

    #[test]
    fn scan_folder_offers_only_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = two_ids();
        // A directory with a picture's name is no picture. (Both spellings of one name cannot
        // exist side by side on every file system, so the real file has another name.)
        fs::create_dir(dir.path().join(format!("{a}.png"))).unwrap();
        write(dir.path(), &format!("{b}.png"), b"x");
        let found = scan_folder(dir.path());
        assert_eq!(found.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [b]);
    }

    /// A case-sensitive file system can hold `Mix` and `MIX`; renaming `Mix` to `mix` must not
    /// leave two names that compare equal. Skipped where `MIX` cannot be made beside `Mix`.
    #[test]
    fn a_case_only_rename_is_refused_while_another_folder_matches() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("Mix")).unwrap();
        let _ = fs::create_dir(root.path().join("MIX"));
        if fs::read_dir(root.path()).unwrap().count() != 2 {
            return;
        }
        assert!(rename(root.path(), "Mix", "mix").is_err());
        assert!(root.path().join("Mix").exists() && root.path().join("MIX").exists());
        fs::remove_dir(root.path().join("MIX")).unwrap();
        rename(root.path(), "Mix", "mix").unwrap();
    }

    fn pack_with(root: &Path, name: &str, ids: &[&'static str]) {
        let src = tempfile::tempdir().unwrap();
        let pics: Vec<_> = ids.iter().map(|id| (*id, write(src.path(), &format!("{id}.png"), &png(128, 128)))).collect();
        create(root, name, &pics).unwrap();
    }

    #[test]
    fn rename_keeps_pictures() {
        let root = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        pack_with(root.path(), "Mine", &[a]);
        rename(root.path(), "Mine", "Other").unwrap();
        let packs = list(root.path());
        assert_eq!((packs.len(), packs[0].name.as_str(), packs[0].apps.clone()), (1, "Other", vec![a]));
        rename(root.path(), "Other", "OTHER").unwrap();
        assert_eq!(list(root.path())[0].name, "OTHER");
    }

    #[test]
    fn a_case_only_rename_works_and_a_clash_with_another_pack_does_not() {
        let root = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        pack_with(root.path(), "Mine", &[a]);
        pack_with(root.path(), "Other", &[a]);
        rename(root.path(), "Mine", "mINE").unwrap();
        assert!(rename(root.path(), "mINE", "OTHER").is_err());
        let names: Vec<_> = list(root.path()).into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["mINE", "Other"]);
        pack_with(root.path(), "Élan", &[a]);
        rename(root.path(), "Élan", "élan").unwrap();
        assert!(list(root.path()).iter().any(|p| p.name == "élan"));
    }

    #[test]
    fn rename_refuses_taken_or_invalid_name() {
        let root = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        pack_with(root.path(), "One", &[a]);
        pack_with(root.path(), "Two", &[a]);
        assert!(rename(root.path(), "One", "tWO").is_err());
        assert!(rename(root.path(), "One", "a/b").is_err());
        assert!(rename(root.path(), "Nope", "Three").is_err());
        let names: Vec<_> = list(root.path()).into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["One", "Two"]);
    }

    #[test]
    fn replace_picture_is_atomic() {
        let src = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let (a, b) = two_ids();
        pack_with(root.path(), "Mine", &[a]);
        let file = root.path().join("Mine").join(format!("{a}.png"));
        let before = fs::read(&file).unwrap();
        let bad = write(src.path(), "bad.png", &png(100, 200));
        assert!(set_picture(root.path(), "Mine", a, &bad).unwrap_err().starts_with(&format!("{a}: ")));
        assert_eq!(fs::read(&file).unwrap(), before);
        let good = write(src.path(), "good.png", &png(256, 256));
        set_picture(root.path(), "Mine", a, &good).unwrap();
        assert_ne!(fs::read(&file).unwrap(), before);
        set_picture(root.path(), "Mine", b, &good).unwrap();
        assert_eq!(list(root.path())[0].apps.len(), 2);
        assert_eq!(fs::read_dir(root.path().join("Mine")).unwrap().count(), 2);
        assert!(set_picture(root.path(), "Missing", a, &good).is_err());
        assert!(set_picture(root.path(), "Mine", "../x", &good).is_err());
    }

    #[test]
    fn remove_last_picture_keeps_pack() {
        let root = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        pack_with(root.path(), "Mine", &[a]);
        remove_picture(root.path(), "Mine", a).unwrap();
        remove_picture(root.path(), "Mine", a).unwrap();
        let packs = list(root.path());
        assert_eq!(packs.len(), 1);
        assert!(packs[0].apps.is_empty());
    }

    #[test]
    fn exists_looks_the_pack_up_without_the_list_and_its_cap() {
        let root = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        // 33 folders sort before "zz": the list shows 32, and "zz" is not among them.
        for i in 0..MAX_PACKS + 1 {
            fs::create_dir(root.path().join(format!("p{i:02}"))).unwrap();
        }
        pack_with(root.path(), "zz", &[a]);
        assert!(list(root.path()).iter().all(|pack| pack.name != "zz"));
        assert_eq!(exists(root.path(), "zz"), Ok(true));
        assert_eq!(exists(root.path(), "Gone"), Ok(false));
        assert_eq!(exists(root.path(), "../zz"), Ok(false));
        assert_eq!(exists(&root.path().join("no-such-folder"), "zz"), Ok(false), "no packs folder: confirmed missing");
        write(root.path(), "file", b"x");
        assert_eq!(exists(root.path(), "file"), Ok(false), "a file is no pack");
        assert!(exists(&root.path().join("file"), "zz").is_err(), "a packs folder that is a file answers nothing");
    }

    #[test]
    fn delete_removes_folder_and_is_quiet_when_missing() {
        let root = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        pack_with(root.path(), "Mine", &[a]);
        delete(root.path(), "Mine").unwrap();
        delete(root.path(), "Mine").unwrap();
        assert!(list(root.path()).is_empty());
        assert!(delete(root.path(), "../x").is_err());
        write(root.path(), "file", b"x");
        assert!(delete(root.path(), "file").is_err());
        assert!(delete(&root.path().join("no-such-folder"), "Mine").is_ok(), "a missing packs folder has nothing to delete");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_pack_is_not_followed() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        write(outside.path(), &format!("{a}.png"), &png(128, 128));
        std::os::unix::fs::symlink(outside.path(), root.path().join("Link")).unwrap();
        assert!(picture(root.path(), "Link", CraftApp::by_id(a).unwrap()).is_none());
        assert!(delete(root.path(), "Link").is_err());
        assert!(outside.path().join(format!("{a}.png")).exists());
    }

    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        let out = std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(link).arg(target).output().unwrap();
        assert!(out.status.success(), "mklink failed: {}", String::from_utf8_lossy(&out.stdout));
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_not_followed() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        let app = CraftApp::by_id(a).unwrap();
        write(outside.path(), &format!("{a}.png"), &png(128, 128));
        junction(&root.path().join("Link"), outside.path());
        assert!(picture(root.path(), "Link", app).is_none());
        assert!(list(root.path()).is_empty());
        assert!(delete(root.path(), "Link").is_err());
        assert!(rename(root.path(), "Link", "Other").is_err());
        assert!(outside.path().join(format!("{a}.png")).exists());
        // The icon packs folder itself is a junction.
        let holder = tempfile::tempdir().unwrap();
        let real = holder.path().join("real");
        pack_with(&real, "Mine", &[a]);
        let linked = holder.path().join("packs");
        junction(&linked, &real);
        assert!(picture(&linked, "Mine", app).is_none());
        assert!(list(&linked).is_empty());
        let src = write(holder.path(), "s.png", &png(128, 128));
        assert!(create(&linked, "New", &[(a, src.clone())]).is_err());
        assert!(set_picture(&linked, "Mine", a, &src).is_err());
        assert!(delete(&linked, "Mine").is_err());
        assert!(real.join("Mine").exists());
        assert!(!real.join("New").exists());
    }

    #[test]
    fn create_refuses_a_33rd_pack_and_a_repeated_id() {
        let src = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let (a, _) = two_ids();
        let p = write(src.path(), "a.png", &png(128, 128));
        assert!(create(root.path(), "Twice", &[(a, p.clone()), (a, p.clone())]).is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
        for i in 0..MAX_PACKS {
            fs::create_dir(root.path().join(format!("p{i:02}"))).unwrap();
        }
        assert!(create(root.path(), "Extra", &[(a, p)]).is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), MAX_PACKS);
    }

    #[test]
    fn list_does_not_count_a_corrupt_picture() {
        let root = tempfile::tempdir().unwrap();
        let (a, b) = two_ids();
        pack_with(root.path(), "Mine", &[a]);
        write(&root.path().join("Mine"), &format!("{b}.png"), b"not a png");
        assert_eq!(list(root.path())[0].apps, [a]);
    }

    #[test]
    fn a_failed_read_is_told_apart_from_a_missing_or_bad_picture() {
        let root = tempfile::tempdir().unwrap();
        let (a, b) = two_ids();
        let (app, other) = (CraftApp::by_id(a).unwrap(), CraftApp::by_id(b).unwrap());
        pack_with(root.path(), "Mine", &[a]);
        assert!(checked_picture(root.path(), "Mine", app).unwrap().is_some());
        assert!(checked_picture(root.path(), "Mine", other).unwrap().is_none(), "a missing picture is none");
        write(&root.path().join("Mine"), &format!("{b}.png"), b"not a png");
        assert!(checked_picture(root.path(), "Mine", other).unwrap().is_none(), "a bad picture is none");
        let held = lock_out(&root.path().join("Mine").join(format!("{a}.png")));
        if held.is_some() {
            let error = checked_picture(root.path(), "Mine", app).unwrap_err();
            assert!(error.contains("could not be read") && error.contains("Mine"), "{error}");
            assert!(picture(root.path(), "Mine", app).is_none(), "the list does not count it");
        }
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
