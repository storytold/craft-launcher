//! Icon packs the user imported, kept on disk under [`Paths::icon_packs`](crate::paths::Paths::icon_packs).
//!
//! The folder holds `packs.tsv` (one `imported/<slug>` id and its label per row, tab separated)
//! and one folder per pack with a 512 x 512 `<app>.png` for each app the pack covers. Every input
//! is hostile: a file the user picked, and a registry or folder somebody edited by hand.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use artcraft_launcher_core::icons::{IMPORTED_PREFIX, check_label, is_valid_slug, png_dimensions, png_is_whole, slug_for, suite_app};
use artcraft_launcher_core::{CraftApp, ImportedPack, SUITE};

use crate::paths::{read_capped_from, write_atomic};

const MAX_PACKS: usize = 32;
pub(crate) const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_REGISTRY: u64 = 64 * 1024;
pub(crate) const MIN_SIDE: u32 = 128;
pub(crate) const MAX_SIDE: u32 = 2048;
const MASTER: u32 = 512;
const REGISTRY: &str = "packs.tsv";

/// The slug of a well-formed pack id: `imported/<slug>` with a valid slug.
fn slug_of(id: &str) -> Option<&str> {
    id.strip_prefix(IMPORTED_PREFIX).filter(|slug| is_valid_slug(slug))
}

/// Deletes a folder and what is in it; one that is not there is no failure.
fn remove_dir_quiet(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The registry's well-formed rows, `(id, label)`, without duplicates. Bad rows are logged. A
/// missing registry is an empty list; one that can't be read or is too long is an error, so no
/// caller rewrites it from nothing.
fn read_rows(root: &Path) -> Result<Vec<(String, String)>, String> {
    let path = root.join(REGISTRY);
    // Only a registry that is not there is empty; whatever else sits at the path is an error.
    if matches!(std::fs::symlink_metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(Vec::new());
    }
    let text = match read_regular(&path, MAX_REGISTRY) {
        Ok(Some(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
        Ok(None) => return Err(format!("{} is longer than {MAX_REGISTRY} bytes", path.display())),
        Err(e) => return Err(format!("couldn't read {} ({e})", path.display())),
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
    Ok(rows)
}

fn write_rows(root: &Path, rows: &[(String, String)]) -> Result<(), String> {
    let text: String = rows.iter().map(|(id, label)| format!("{id}\t{label}\n")).collect();
    write_atomic(&root.join(REGISTRY), text.as_bytes())
}

/// Every imported pack on disk. A bad row, file or folder is skipped and logged; this never fails.
pub fn load(root: &Path) -> Vec<ImportedPack> {
    let mut packs = Vec::new();
    let rows = read_rows(root).unwrap_or_else(|e| {
        log::warn!("no imported icon packs are loaded: {e}");
        Vec::new()
    });
    for (id, label) in rows {
        if packs.len() >= MAX_PACKS {
            log::warn!("skipped icon pack {id}: at most {MAX_PACKS} are loaded");
            continue;
        }
        let Some(slug) = slug_of(&id) else { continue };
        let folder = root.join(slug);
        if is_link(&folder) {
            log::warn!("skipped icon pack {id}: {FOLDER_IS_A_LINK}");
            continue;
        }
        let mut art = Vec::new();
        for app in SUITE.iter() {
            let path = folder.join(format!("{}.png", app.id));
            if matches!(std::fs::symlink_metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
                continue;
            }
            match read_stored_png(&path) {
                Ok(bytes) if png_dimensions(&bytes) != Some((MASTER, MASTER)) => {
                    log::warn!("skipped {}: not a {MASTER} px PNG", path.display())
                }
                Ok(bytes) => art.push((app.id.to_string(), Arc::<[u8]>::from(bytes))),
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

/// The bytes of a picture the launcher stored, or why it can't be served. Every such file is
/// hostile input: a symbolic link is refused (it may point at any file), and so are a file over
/// 8 MiB, a file that is no PNG and a PNG that is cut off.
pub(crate) fn read_stored_png(path: &Path) -> Result<Vec<u8>, String> {
    if is_link(path) {
        return Err("the file is a link".to_string());
    }
    let bytes = read_regular(path, MAX_FILE)?.ok_or("the file is larger than 8 MiB")?;
    if png_dimensions(&bytes).is_none() {
        return Err("not a PNG file".to_string());
    }
    if !png_is_whole(&bytes) {
        return Err("the PNG is cut off".to_string());
    }
    Ok(bytes)
}

/// The side of the square PNG `bytes`, or why it is no picture an icon can be made of: not a PNG,
/// not square, or a side outside [`MIN_SIDE`] to [`MAX_SIDE`].
pub(crate) fn square_side(bytes: &[u8]) -> Result<u32, String> {
    let (width, height) = png_dimensions(bytes).ok_or("not a PNG file")?;
    if width != height {
        return Err(format!("the picture is {width} x {height} px, not square"));
    }
    if !(MIN_SIDE..=MAX_SIDE).contains(&width) {
        return Err(format!("the picture is {width} x {height} px; its sides must be {MIN_SIDE} to {MAX_SIDE} px"));
    }
    Ok(width)
}

/// The refusal for a pack folder that is a symbolic link: a write would land in its target.
const FOLDER_IS_A_LINK: &str = "the pack folder is a link";

/// Whether `path` is a symbolic link itself (not what it points to).
pub(crate) fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// The name of an app as the user knows it; an id the suite does not list stays as it is.
fn name_of(app: &str) -> &str {
    CraftApp::by_id(app).map_or(app, |known| known.name)
}

/// `image` as a `side` px square. Colour is scaled premultiplied by alpha: with straight alpha
/// the invisible black of a transparent corner bleeds into the edge as a dark fringe.
pub(crate) fn resize_premultiplied(image: &image::RgbaImage, side: u32) -> image::RgbaImage {
    let mut premultiplied = image::Rgba32FImage::new(image.width(), image.height());
    for (from, to) in image.pixels().zip(premultiplied.pixels_mut()) {
        let alpha = f32::from(from[3]) / 255.0;
        *to = image::Rgba([f32::from(from[0]) / 255.0 * alpha, f32::from(from[1]) / 255.0 * alpha, f32::from(from[2]) / 255.0 * alpha, alpha]);
    }
    let small = image::imageops::resize(&premultiplied, side, side, image::imageops::FilterType::Lanczos3);
    let mut out = image::RgbaImage::new(side, side);
    for (from, to) in small.pixels().zip(out.pixels_mut()) {
        let alpha = from[3].clamp(0.0, 1.0);
        let straight = |value: f32| if alpha > 0.0 { ((value / alpha).clamp(0.0, 1.0) * 255.0).round() as u8 } else { 0 };
        *to = image::Rgba([straight(from[0]), straight(from[1]), straight(from[2]), (alpha * 255.0).round() as u8]);
    }
    out
}

/// The refusal for a path that is not a file.
const NOT_A_FILE: &str = "this path is not a file";

/// Opens `path` for reading without ever waiting for a writer: a pipe opened for reading would
/// block until somebody opens its other end, and with it every later pack change.
#[cfg(unix)]
fn open_for_check(path: &Path) -> Result<std::fs::File, String> {
    use rustix::fs::{Mode, OFlags};
    let fd = rustix::fs::open(path, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())
        .map_err(|e| format!("can't read the file ({e})"))?;
    Ok(fd.into())
}

/// Opens `path` for reading; a device path is refused before it is opened.
#[cfg(windows)]
fn open_for_check(path: &Path) -> Result<std::fs::File, String> {
    if is_device_path(path) {
        return Err(NOT_A_FILE.to_string());
    }
    use std::os::windows::fs::OpenOptionsExt;
    // Backup semantics let a folder open too, so it is told "not a file" like any other non-file.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path).map_err(|e| format!("can't read the file ({e})"))
}

#[cfg(not(any(unix, windows)))]
fn open_for_check(path: &Path) -> Result<std::fs::File, String> {
    std::fs::File::open(path).map_err(|e| format!("can't read the file ({e})"))
}

/// Whether a Windows path names a device (`\\.\pipe\x`, `\\.\COM1`, `\\?\GLOBALROOT\...`) or
/// carries a reserved device name such as `CON`, instead of a file. Of the `\\?\` form only a
/// drive path and a `UNC` path name files.
#[cfg(windows)]
fn is_device_path(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('/', "\\");
    if text.starts_with("\\\\.\\") {
        return true;
    }
    if let Some(rest) = text.strip_prefix("\\\\?\\") {
        let drive = rest.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && rest.get(1..).is_some_and(|tail| tail.starts_with(":\\"));
        let unc = rest.get(..4).is_some_and(|head| head.eq_ignore_ascii_case("UNC\\"));
        if !drive && !unc {
            return true;
        }
    }
    let name = text.rsplit('\\').next().unwrap_or_default();
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            let mut chars = n.chars();
            matches!((chars.next(), chars.next()), (Some('1'..='9' | '¹' | '²' | '³'), None))
        })
    };
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT")
}

/// At most `cap` bytes of the file at `path` (`None` when it is longer). The check that it is a
/// file runs on the open handle, so a path swapped for a pipe after a check cannot slip through.
pub(crate) fn read_regular(path: &Path, cap: u64) -> Result<Option<Vec<u8>>, String> {
    let file = open_for_check(path)?;
    match file.metadata() {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(NOT_A_FILE.to_string()),
        Err(e) => return Err(format!("can't read the file ({e})")),
    }
    read_capped_from(file, cap).map_err(|e| format!("can't read the file ({e})"))
}

/// One input file as a 512 x 512 PNG, or why it can't be one.
fn master(app: &str, path: &Path) -> Result<Vec<u8>, String> {
    if suite_app(app).is_none() {
        return Err("not an app of the Craft suite".to_string());
    }
    let bytes = read_regular(path, MAX_FILE)?.ok_or("the file is larger than 8 MiB")?;
    square_side(&bytes)?;
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).map_err(|e| format!("not a readable PNG ({e})"))?;
    let small = resize_premultiplied(&image.to_rgba8(), MASTER);
    let mut out = Vec::new();
    small.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).map_err(|e| format!("couldn't encode the icon ({e})"))?;
    Ok(out)
}

/// What a failed import puts back: a `fresh` pack's folder is deleted, an existing pack's files
/// return as they were.
struct Undo {
    folder: PathBuf,
    fresh: bool,
    before: Vec<(PathBuf, Option<Vec<u8>>)>,
}

impl Undo {
    /// Puts everything back and returns what it could not.
    fn run(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.fresh
            && let Err(e) = remove_dir_quiet(&self.folder)
        {
            problems.push(format!("couldn't delete {} ({e})", self.folder.display()));
        }
        for (path, old) in &self.before {
            let done = match old {
                Some(bytes) => write_atomic(path, bytes),
                None => crate::paths::remove_if_present(path),
            };
            if let Err(e) = done {
                problems.push(format!("couldn't restore {} ({e})", path.display()));
            }
        }
        problems
    }

    /// `why` with what the undo could not put back; the disk changed when it could not.
    fn fail(&self, why: String) -> ImportFailure {
        let problems = self.run();
        if problems.is_empty() {
            ImportFailure { why, disk_changed: false }
        } else {
            ImportFailure { why: format!("{why}\n{}", problems.join("\n")), disk_changed: true }
        }
    }
}

/// Why an import failed, and whether it left the disk different from before: only a restore that
/// itself failed does, so the caller knows to read the packs from disk again.
#[derive(Debug)]
pub struct ImportFailure {
    pub why: String,
    pub disk_changed: bool,
}

impl From<String> for ImportFailure {
    fn from(why: String) -> Self {
        Self { why, disk_changed: false }
    }
}

impl From<&str> for ImportFailure {
    fn from(why: &str) -> Self {
        why.to_string().into()
    }
}

/// Writes the masters into `folder` and returns the way back. A failure undoes itself first.
fn store(folder: &Path, masters: &[(&String, Vec<u8>)], fresh: bool) -> Result<Undo, ImportFailure> {
    let mut backups: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
    if !fresh {
        for (app, _) in masters {
            let path = folder.join(format!("{app}.png"));
            let name = name_of(app);
            let old = match std::fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(format!("{name}: can't read the stored file ({e})").into()),
                Ok(meta) if crate::paths::linked(&meta) => return Err(format!("{name}: the stored file is a link; it was not replaced").into()),
                Ok(_) => match read_regular(&path, MAX_FILE) {
                    Ok(Some(bytes)) => Some(bytes),
                    Ok(None) => return Err(format!("{name}: the stored file is too large to replace safely").into()),
                    Err(e) => return Err(format!("{name}: can't read the stored file ({e})").into()),
                },
            };
            backups.push((path, old));
        }
    }
    // Only a file that was written needs putting back: one whose write failed is as it was.
    let mut undo = Undo { folder: folder.to_path_buf(), fresh, before: Vec::new() };
    let mut backups = backups.into_iter();
    for (app, png) in masters {
        let backup = backups.next();
        if let Err(e) = write_atomic(&folder.join(format!("{app}.png")), png) {
            return Err(undo.fail(e));
        }
        undo.before.extend(backup);
    }
    Ok(undo)
}

/// Stores `files` (`(app id, PNG path)`) in a pack and returns its id: a new pack named `label`
/// when `pack` is `None`, else that existing pack, renamed to `label`. All or nothing: every file
/// is checked before anything is written, and the error names each failed file on its own line.
pub fn import(root: &Path, pack: Option<&str>, label: &str, files: &[(String, PathBuf)]) -> Result<String, ImportFailure> {
    #[cfg(test)]
    if let Some(write) = REGISTRY_WRITER.with(|slot| slot.borrow_mut().take()) {
        return import_with(root, pack, label, files, &*write);
    }
    import_with(root, pack, label, files, &write_rows)
}

/// The registry writer the next [`import`] on this thread uses instead of the real one.
#[cfg(test)]
type TestWriter = Box<dyn Fn(&Path, &[(String, String)]) -> Result<(), String>>;

#[cfg(test)]
thread_local! {
    static REGISTRY_WRITER: std::cell::RefCell<Option<TestWriter>> = const { std::cell::RefCell::new(None) };
}

/// Makes the next [`import`] on this thread write its registry with `write`, so a test can fail
/// that step after the pictures are stored.
#[cfg(test)]
pub(crate) fn use_registry_writer_once(write: TestWriter) {
    REGISTRY_WRITER.with(|slot| *slot.borrow_mut() = Some(write));
}

/// Writes the registry rows; a test swaps it for one that fails.
type WriteRows<'a> = dyn Fn(&Path, &[(String, String)]) -> Result<(), String> + 'a;

/// [`import`] with the registry writer a test can make fail.
fn import_with(root: &Path, pack: Option<&str>, label: &str, files: &[(String, PathBuf)], write: &WriteRows) -> Result<String, ImportFailure> {
    let label = check_label(label).map_err(|e| e.to_string())?;
    if pack.is_none() && files.is_empty() {
        return Err("Pick at least one picture for the new pack.".into());
    }
    if let Some((app, _)) = files.iter().enumerate().find_map(|(i, f)| files[..i].iter().find(|earlier| earlier.0 == f.0)) {
        return Err(format!("{}: two files were given for this app", name_of(app)).into());
    }
    let mut rows = read_rows(root)?;
    let (id, slug) = match pack {
        Some(id) => {
            let slug = slug_of(id).filter(|_| rows.iter().any(|(known, _)| known == id)).ok_or("That icon pack doesn't exist.")?;
            (id.to_string(), slug.to_string())
        }
        None => {
            if rows.len() >= MAX_PACKS {
                return Err(format!("There can be at most {MAX_PACKS} imported icon packs.").into());
            }
            let taken: Vec<&str> = rows.iter().filter_map(|(id, _)| slug_of(id)).collect();
            let slug = slug_for(&label, &taken);
            (format!("{IMPORTED_PREFIX}{slug}"), slug)
        }
    };
    let mut masters = Vec::new();
    let mut failures = Vec::new();
    for (app, path) in files {
        match master(app, path) {
            Ok(png) => masters.push((app, png)),
            Err(reason) => failures.push(format!("{}: {reason}", name_of(app))),
        }
    }
    if !failures.is_empty() {
        return Err(failures.join("\n").into());
    }
    let folder = root.join(slug);
    if is_link(&folder) {
        return Err(FOLDER_IS_A_LINK.into());
    }
    let fresh = pack.is_none();
    // A folder with no row is left over from a failed write or a hand edit; none of it belongs here.
    if fresh && let Err(e) = remove_dir_quiet(&folder) {
        return Err(format!("couldn't clear {} ({e})", folder.display()).into());
    }
    let undo = store(&folder, &masters, fresh)?;
    match rows.iter_mut().find(|(known, _)| *known == id) {
        Some(row) => row.1 = label,
        None => rows.push((id.clone(), label)),
    }
    if let Err(e) = write(root, &rows) {
        return Err(undo.fail(e));
    }
    Ok(id)
}

/// Deletes an imported pack: its row and its folder. Only ids under `imported/` that exist.
pub fn remove(root: &Path, pack: &str) -> Result<(), String> {
    let slug = slug_of(pack).ok_or("That is not an imported icon pack.")?;
    let mut rows = read_rows(root)?;
    let folder = root.join(slug);
    if !rows.iter().any(|(id, _)| id == pack) && !folder.is_dir() {
        return Err("That icon pack doesn't exist.".to_string());
    }
    rows.retain(|(id, _)| id != pack);
    write_rows(root, &rows)?;
    remove_dir_quiet(&folder).map_err(|e| format!("couldn't delete {} ({e})", folder.display()))
}

/// Holds the turn for the process-wide pack registry; see [`registry_turn`].
#[cfg(test)]
pub(crate) struct RegistryTurn {
    _turn: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for RegistryTurn {
    fn drop(&mut self) {
        artcraft_launcher_core::icons::set_imported(Vec::new());
    }
}

/// Every test of this crate that sets or reads the process-wide pack registry takes its turn
/// here first: tests run in parallel in one process, and the registry is shared. The registry
/// starts empty and is emptied again when the turn ends.
#[cfg(test)]
pub(crate) fn registry_turn() -> RegistryTurn {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    artcraft_launcher_core::icons::set_imported(Vec::new());
    RegistryTurn { _turn: guard }
}

/// A solid-colour PNG of `width` x `height` px, for tests.
#[cfg(test)]
pub(crate) fn test_png(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
    let mut out = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PINK: [u8; 3] = [200, 30, 90];

    /// A source folder and an empty pack root.
    fn fixture() -> (tempfile::TempDir, tempfile::TempDir) {
        (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap())
    }

    fn file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn one(dir: &Path, app: &str, side: u32) -> Vec<(String, PathBuf)> {
        vec![(app.to_string(), file(dir, &format!("{app}-{side}.png"), &test_png(side, side, PINK)))]
    }

    fn pack_folders(root: &Path) -> Vec<String> {
        std::fs::read_dir(root)
            .map(|d| d.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn a_square_png_is_imported_as_a_512_master() {
        let (src, root) = fixture();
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
        let (src, root) = fixture();
        let root = root.path().join("packs");
        let files = vec![
            ("photocraft".to_string(), file(src.path(), "a.png", &test_png(1024, 1024, PINK))),
            ("vectorcraft".to_string(), file(src.path(), "b.png", &test_png(300, 200, PINK))),
            ("filmcraft".to_string(), file(src.path(), "c.png", &test_png(64, 64, PINK))),
            ("pdfcraft".to_string(), file(src.path(), "d.png", b"this is not a png")),
            ("lightcraft".to_string(), src.path().join("missing.png")),
            ("notanapp".to_string(), file(src.path(), "e.png", &test_png(1024, 1024, PINK))),
        ];
        let text = import(&root, None, "Neon", &files).unwrap_err().why;
        for app in ["VectorCraft", "FilmCraft", "PdfCraft", "LightCraft", "notanapp"] {
            assert!(text.contains(app), "{app} missing from {text}");
        }
        assert!(!text.contains("PhotoCraft") && !text.contains("photocraft"), "{text}");
        assert!(!text.contains("vectorcraft"), "an app is named, not its id: {text}");
        assert!(load(&root).is_empty());
        assert!(pack_folders(&root).is_empty());
        assert!(!root.join(REGISTRY).exists());
    }

    #[test]
    fn naming_an_app_twice_is_refused_and_writes_nothing() {
        let (src, root) = fixture();
        let mut files = one(src.path(), "photocraft", 128);
        files.push(("photocraft".to_string(), file(src.path(), "other.png", &test_png(256, 256, PINK))));
        let text = import(root.path(), None, "Neon", &files).unwrap_err().why;
        assert!(text.contains("PhotoCraft"), "{text}");
        assert!(load(root.path()).is_empty());
        assert!(pack_folders(root.path()).is_empty());
    }

    #[test]
    fn a_failed_registry_write_puts_an_existing_packs_files_back() {
        let (src, root) = fixture();
        let id = import(root.path(), None, "Neon", &one(src.path(), "photocraft", 256)).unwrap();
        let before = load(root.path());
        let files = vec![
            ("photocraft".to_string(), file(src.path(), "new.png", &test_png(256, 256, [1, 2, 3]))),
            ("vectorcraft".to_string(), file(src.path(), "v.png", &test_png(256, 256, PINK))),
        ];
        let failing = |_: &Path, _: &[(String, String)]| Err("the registry is locked".to_string());
        let text = import_with(root.path(), Some(&id), "Renamed", &files, &failing).unwrap_err().why;
        assert_eq!(text, "the registry is locked");
        let after = load(root.path());
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].label, "Neon");
        assert_eq!(after[0].art.len(), 1, "the file the import added is gone again");
        assert_eq!(after[0].art[0].1, before[0].art[0].1, "the replaced file is back");
    }

    #[test]
    fn a_restore_that_fails_is_part_of_the_error() {
        let (src, root) = fixture();
        let id = import(root.path(), None, "Neon", &one(src.path(), "photocraft", 256)).unwrap();
        let stored = root.path().join("neon").join("photocraft.png");
        let files = one(src.path(), "photocraft", 128);
        // The registry write fails, and by then a folder sits where the old file must return to.
        let failing = |_: &Path, _: &[(String, String)]| {
            std::fs::remove_file(&stored).unwrap();
            std::fs::create_dir(&stored).unwrap();
            Err("the registry is locked".to_string())
        };
        let failure = import_with(root.path(), Some(&id), "Neon", &files, &failing).unwrap_err();
        assert!(failure.why.starts_with("the registry is locked"), "{}", failure.why);
        assert!(failure.disk_changed, "a restore that failed leaves the disk changed");
        let text = &failure.why;
        assert!(text.contains("couldn't restore") && text.contains("photocraft.png"), "{text}");
    }

    #[test]
    fn a_resize_leaves_no_dark_fringe_along_transparent_corners() {
        // A white body with fully transparent black corners, as a rounded app icon is saved.
        let side = 256;
        let mut image = image::RgbaImage::from_pixel(side, side, image::Rgba([255, 255, 255, 255]));
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let (dx, dy) = (x.min(side - 1 - x), y.min(side - 1 - y));
            if dx + dy < 60 {
                *pixel = image::Rgba([0, 0, 0, 0]);
            }
        }
        let small = resize_premultiplied(&image, MASTER);
        let edge: Vec<_> = small.pixels().filter(|p| p[3] > 0).collect();
        assert!(edge.iter().any(|p| p[3] < 255), "the corner has an anti-aliased edge");
        let darkest = edge.iter().map(|p| p[0].min(p[1]).min(p[2])).min().unwrap();
        assert!(darkest >= 250, "a visible pixel has colour {darkest}, a dark fringe");
    }

    #[test]
    fn a_header_claiming_a_huge_image_is_refused_before_decoding() {
        let (src, root) = fixture();
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&30000u32.to_be_bytes());
        bytes.extend_from_slice(&30000u32.to_be_bytes());
        let files = vec![("photocraft".to_string(), file(src.path(), "huge.png", &bytes))];
        let text = import(root.path(), None, "Neon", &files).unwrap_err().why;
        assert!(text.contains("PhotoCraft"), "{text}");
        assert!(load(root.path()).is_empty());
    }

    #[test]
    fn a_path_that_is_not_a_file_is_refused_before_it_is_opened() {
        let (src, root) = fixture();
        let files = vec![("photocraft".to_string(), src.path().to_path_buf())];
        let text = import(root.path(), None, "Neon", &files).unwrap_err().why;
        assert!(text.contains("PhotoCraft"), "{text}");
        assert!(text.contains("not a file"), "{text}");
        assert!(load(root.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_pack_folder_is_not_written_through() {
        let (src, root) = fixture();
        let id = import(root.path(), None, "Neon", &one(src.path(), "photocraft", 256)).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let folder = root.path().join("neon");
        std::fs::rename(&folder, outside.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("moved"), &folder).unwrap();
        let text = import(root.path(), Some(&id), "Neon", &one(src.path(), "vectorcraft", 256)).unwrap_err().why;
        assert!(text.contains("the pack folder is a link"), "{text}");
        assert!(!outside.path().join("moved").join("vectorcraft.png").exists());
        assert!(load(root.path()).is_empty());
    }

    /// A stored picture that is a link may point at any file: the loader skips it. Windows needs
    /// a privilege to make a link, so the test ends early where it can't.
    #[test]
    fn a_linked_picture_in_a_pack_is_skipped() {
        let (src, root) = fixture();
        import(root.path(), None, "Neon", &one(src.path(), "photocraft", 256)).unwrap();
        let picture = root.path().join("neon").join("photocraft.png");
        let outside = tempfile::tempdir().unwrap();
        let moved = outside.path().join("photocraft.png");
        std::fs::rename(&picture, &moved).unwrap();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&moved, &picture);
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&moved, &picture);
        if linked.is_err() {
            return;
        }
        assert!(read_stored_png(&moved).is_ok(), "the picture itself is fine");
        assert!(load(root.path()).is_empty(), "the pack has no picture left to serve");
    }

    #[cfg(windows)]
    #[test]
    fn superscript_digits_name_devices_too() {
        for name in ["COM¹", "com².png", "LPT³", r"C:\x\lpt¹.PNG", "COM1", "lpt9.png"] {
            assert!(is_device_path(Path::new(name)), "{name}");
        }
        for name in ["COM10", "COMA", "COM¹²", "COM0", "LPT", "COM⁴"] {
            assert!(!is_device_path(Path::new(name)), "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_device_path_is_refused_before_it_is_opened() {
        let (_src, root) = fixture();
        for device in
            [r"\\.\pipe\artcraft-test", r"\\.\COM1", "//./pipe/artcraft-test", r"\\?\GLOBALROOT\Device\Null", r"C:\Users\nobody\con.png", "NUL"]
        {
            let files = vec![("photocraft".to_string(), PathBuf::from(device))];
            let text = import(root.path(), None, "Neon", &files).unwrap_err().why;
            assert!(text.contains("PhotoCraft") && text.contains("not a file"), "{device}: {text}");
        }
        assert!(!is_device_path(Path::new(r"C:\Users\me\icon.png")));
        assert!(!is_device_path(Path::new(r"\\?\C:\Users\me\icon.png")));
        assert!(!is_device_path(Path::new(r"\\?\UNC\server\share\icon.png")));
        assert!(!is_device_path(Path::new(r"\\server\share\icon.png")));
    }

    #[cfg(all(unix, not(target_vendor = "apple")))]
    #[test]
    fn a_pipe_is_refused_and_does_not_block_the_import() {
        let (src, root) = fixture();
        let fifo = src.path().join("pipe.png");
        rustix::fs::mknodat(rustix::fs::CWD, fifo.as_path(), rustix::fs::FileType::Fifo, rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR, 0).unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let packs = root.path().to_path_buf();
        std::thread::spawn(move || {
            let _ = sent.send(import(&packs, None, "Neon", &[("photocraft".to_string(), fifo)]));
        });
        let answer = received.recv_timeout(std::time::Duration::from_secs(10)).expect("the import waited for a pipe");
        let text = answer.unwrap_err().why;
        assert!(text.contains("PhotoCraft") && text.contains("not a file"), "{text}");
        assert!(load(root.path()).is_empty());
    }

    #[test]
    fn a_file_over_8_mib_is_refused() {
        let (src, root) = fixture();
        let big = vec![0u8; 8 * 1024 * 1024 + 1];
        let files = vec![("photocraft".to_string(), file(src.path(), "big.png", &big))];
        let text = import(root.path(), None, "Neon", &files).unwrap_err().why;
        assert!(text.contains("PhotoCraft"), "{text}");
    }

    #[test]
    fn adding_to_a_pack_keeps_its_other_apps_and_can_rename_it() {
        let (src, root) = fixture();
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
        let (src, root) = fixture();
        assert!(import(root.path(), None, "Neon", &[]).is_err());
        assert!(import(root.path(), None, "   ", &one(src.path(), "photocraft", 128)).is_err());
        assert!(load(root.path()).is_empty());
    }

    #[test]
    fn the_33rd_pack_is_refused() {
        let (src, root) = fixture();
        let files = one(src.path(), "photocraft", 128);
        for n in 0..32 {
            import(root.path(), None, &format!("Pack {n}"), &files).unwrap();
        }
        assert!(import(root.path(), None, "One too many", &files).is_err());
        assert_eq!(load(root.path()).len(), 32);
    }

    #[test]
    fn a_hand_edited_registry_loads_at_most_32_packs() {
        let (src, root) = fixture();
        let files = one(src.path(), "photocraft", 128);
        for n in 0..32 {
            import(root.path(), None, &format!("Pack {n}"), &files).unwrap();
        }
        let extra = root.path().join("extra");
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::write(extra.join("photocraft.png"), test_png(512, 512, PINK)).unwrap();
        let mut rows = std::fs::read_to_string(root.path().join(REGISTRY)).unwrap();
        rows.push_str("imported/extra\tExtra\n");
        std::fs::write(root.path().join(REGISTRY), rows).unwrap();
        let packs = load(root.path());
        assert_eq!(packs.len(), MAX_PACKS);
        assert!(packs.iter().all(|p| p.id != "imported/extra"), "the rows past the cap are skipped");
    }

    #[test]
    fn a_hand_edited_registry_loses_only_its_bad_rows() {
        let (src, root) = fixture();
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
    fn a_failed_write_to_an_existing_pack_restores_its_files() {
        let (src, root) = fixture();
        let id = import(root.path(), None, "Neon", &one(src.path(), "photocraft", 256)).unwrap();
        let before = load(root.path());
        // A folder where `vectorcraft.png` must go makes the second write fail.
        std::fs::create_dir_all(root.path().join("neon").join("vectorcraft.png")).unwrap();
        let files = vec![
            ("photocraft".to_string(), file(src.path(), "new.png", &test_png(256, 256, [1, 2, 3]))),
            ("vectorcraft".to_string(), file(src.path(), "v.png", &test_png(256, 256, PINK))),
        ];
        assert!(import(root.path(), Some(&id), "Renamed", &files).is_err());
        let after = load(root.path());
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].label, "Neon");
        assert_eq!(after[0].art.len(), 1);
        assert_eq!(after[0].art[0].1, before[0].art[0].1);
    }

    /// A stored file that is not a plain file is refused before anything is written, so nothing
    /// is backed up from it and nothing needs undoing.
    #[test]
    fn a_stored_path_that_is_not_a_file_refuses_the_edit_untouched() {
        let (src, root) = fixture();
        let id = import(root.path(), None, "Neon", &one(src.path(), "photocraft", 256)).unwrap();
        let stored = root.path().join("neon").join("photocraft.png");
        std::fs::remove_file(&stored).unwrap();
        std::fs::create_dir(&stored).unwrap();
        let failure = import(root.path(), Some(&id), "Neon", &one(src.path(), "photocraft", 128)).unwrap_err();
        assert!(failure.why.contains("can't read the stored file"), "{}", failure.why);
        assert!(!failure.disk_changed, "{}", failure.why);
        assert!(stored.is_dir());
    }

    /// An undo handles only the files that were written. A file whose write failed is as it was,
    /// so restoring it would fail again and report a restore that never was needed. A read-only
    /// file refuses its replacement on Windows; a read-only folder refuses every write on Unix
    /// (a superuser writes anyway, so the test ends early there).
    #[test]
    fn a_failed_write_is_not_reported_as_a_failed_restore() {
        let (src, root) = fixture();
        let both = vec![
            ("photocraft".to_string(), file(src.path(), "p.png", &test_png(256, 256, PINK))),
            ("vectorcraft".to_string(), file(src.path(), "v.png", &test_png(256, 256, PINK))),
        ];
        let id = import(root.path(), None, "Neon", &both).unwrap();
        let folder = root.path().join("neon");
        let stored = folder.join("vectorcraft.png");
        let before = std::fs::read(&stored).unwrap();
        let lock = |on: bool| {
            #[cfg(windows)]
            let target = &stored;
            #[cfg(not(windows))]
            let target = &folder;
            let mut permissions = std::fs::metadata(target).unwrap().permissions();
            #[cfg(unix)]
            std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, if on { 0o555 } else { 0o755 });
            #[cfg(not(unix))]
            permissions.set_readonly(on);
            std::fs::set_permissions(target, permissions).unwrap();
        };
        lock(true);
        let edit = vec![
            ("photocraft".to_string(), file(src.path(), "p2.png", &test_png(256, 256, [1, 2, 3]))),
            ("vectorcraft".to_string(), file(src.path(), "v2.png", &test_png(256, 256, [4, 5, 6]))),
        ];
        let result = import(root.path(), Some(&id), "Neon", &edit);
        lock(false);
        let Err(failure) = result else { return };
        assert!(!failure.why.contains("couldn't restore"), "{}", failure.why);
        assert!(!failure.disk_changed, "{}", failure.why);
        assert_eq!(std::fs::read(&stored).unwrap(), before);
    }

    /// A stored picture that is a link is refused: an edit would back up the link target's bytes
    /// and an undo would write them back as a plain file. Windows needs a privilege to make a
    /// link, so the test ends early where it can't.
    #[test]
    fn a_linked_stored_picture_refuses_the_edit() {
        let (src, root) = fixture();
        let id = import(root.path(), None, "Neon", &one(src.path(), "photocraft", 256)).unwrap();
        let stored = root.path().join("neon").join("photocraft.png");
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("master.png");
        std::fs::rename(&stored, &target).unwrap();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&target, &stored);
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&target, &stored);
        if linked.is_err() {
            return;
        }
        let failure = import(root.path(), Some(&id), "Neon", &one(src.path(), "photocraft", 128)).unwrap_err();
        assert!(failure.why.contains("is a link"), "{}", failure.why);
        assert!(is_link(&stored), "the link was not replaced");
    }

    #[test]
    fn a_new_pack_does_not_inherit_a_stale_folder() {
        let (src, root) = fixture();
        let stale = root.path().join("neon");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(stale.join("vectorcraft.png"), test_png(512, 512, PINK)).unwrap();
        import(root.path(), None, "Neon", &one(src.path(), "photocraft", 256)).unwrap();
        let packs = load(root.path());
        assert_eq!(packs.len(), 1);
        let apps: Vec<&str> = packs[0].art.iter().map(|(app, _)| app.as_str()).collect();
        assert_eq!(apps, ["photocraft"]);
    }

    #[test]
    fn a_failed_new_pack_leaves_no_folder() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("neon");
        std::fs::create_dir_all(folder.join("vectorcraft.png")).unwrap();
        let (first, second) = ("photocraft".to_string(), "vectorcraft".to_string());
        let masters = vec![(&first, test_png(512, 512, PINK)), (&second, test_png(512, 512, PINK))];
        assert!(store(&folder, &masters, true).is_err());
        assert!(!folder.exists());
    }

    #[test]
    fn an_unreadable_registry_is_never_rewritten() {
        let (src, root) = fixture();
        let registry = root.path().join(REGISTRY);
        let mut big = b"imported/keep\tKeep\n".to_vec();
        big.resize(MAX_REGISTRY as usize + 1, b'\n');
        std::fs::write(&registry, &big).unwrap();
        assert!(import(root.path(), None, "Neon", &one(src.path(), "photocraft", 128)).is_err());
        assert!(remove(root.path(), "imported/keep").is_err());
        assert!(load(root.path()).is_empty());
        assert_eq!(std::fs::read(&registry).unwrap(), big);
        assert!(pack_folders(root.path()).is_empty());
    }

    #[test]
    fn a_cut_off_master_is_not_offered() {
        let (src, root) = fixture();
        let files = vec![
            ("photocraft".to_string(), file(src.path(), "a.png", &test_png(512, 512, PINK))),
            ("vectorcraft".to_string(), file(src.path(), "b.png", &test_png(512, 512, PINK))),
        ];
        import(root.path(), None, "Neon", &files).unwrap();
        let stored = root.path().join("neon").join("photocraft.png");
        let bytes = std::fs::read(&stored).unwrap();
        std::fs::write(&stored, &bytes[..bytes.len() - 20]).unwrap();
        let packs = load(root.path());
        assert_eq!(packs.len(), 1);
        let apps: Vec<&str> = packs[0].art.iter().map(|(app, _)| app.as_str()).collect();
        assert_eq!(apps, ["vectorcraft"]);
    }

    #[test]
    fn a_registry_that_is_a_folder_is_an_error_not_an_empty_list() {
        let (src, root) = fixture();
        let registry = root.path().join(REGISTRY);
        std::fs::create_dir(&registry).unwrap();
        assert!(read_rows(root.path()).is_err());
        assert!(import(root.path(), None, "Neon", &one(src.path(), "photocraft", 128)).is_err());
        assert!(registry.is_dir());
        assert!(pack_folders(root.path()).iter().all(|name| name == REGISTRY));
    }

    #[cfg(all(unix, not(target_vendor = "apple")))]
    #[test]
    fn a_registry_that_is_a_fifo_does_not_block() {
        let root = tempfile::tempdir().unwrap();
        let fifo = root.path().join(REGISTRY);
        rustix::fs::mknodat(rustix::fs::CWD, fifo.as_path(), rustix::fs::FileType::Fifo, rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR, 0).unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let packs = root.path().to_path_buf();
        std::thread::spawn(move || {
            let _ = sent.send(read_rows(&packs));
        });
        let answer = received.recv_timeout(std::time::Duration::from_secs(10)).expect("the registry read waited for a pipe");
        assert!(answer.is_err());
    }

    #[test]
    fn windows_device_names_are_not_pack_folders() {
        let (src, root) = fixture();
        let id = import(root.path(), None, "Con", &one(src.path(), "photocraft", 128)).unwrap();
        assert_ne!(id, "imported/con");
        let folder = root.path().join("con");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("photocraft.png"), test_png(512, 512, PINK)).unwrap();
        let mut rows = std::fs::read_to_string(root.path().join(REGISTRY)).unwrap();
        rows.push_str("imported/con\tCon\n");
        std::fs::write(root.path().join(REGISTRY), rows).unwrap();
        assert_eq!(load(root.path()).len(), 1);
        assert!(remove(root.path(), "imported/con").is_err());
        assert!(folder.exists());
    }

    #[test]
    fn remove_deletes_folder_and_row_and_refuses_bundled_ids() {
        let (src, root) = fixture();
        let id = import(root.path(), None, "Neon", &one(src.path(), "photocraft", 128)).unwrap();
        assert_eq!(pack_folders(root.path()).len(), 1);
        remove(root.path(), &id).unwrap();
        assert!(load(root.path()).is_empty());
        assert!(pack_folders(root.path()).is_empty());
        assert!(remove(root.path(), "initial-icons/dark").is_err());
    }
}
