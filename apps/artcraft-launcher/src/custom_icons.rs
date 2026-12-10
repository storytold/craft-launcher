//! Local PNG overrides for official app icons, stored in the launcher's own profile, and the
//! same picture on the person's own shortcuts to the app when they ask for that.
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use artcraft_launcher_core::{CraftApp, catalog::AppKind};
use artcraft_launcher_native::shortcut_icons::{self, Outcome};
use artcraft_launcher_ui_egui::{IconPrefs, IconSource, ShortcutIcon};
use image::{DynamicImage, ImageFormat, ImageReader};

use super::icon_packs;

/// Where the launcher keeps custom icons: hand-picked overrides, and the icon packs.
pub struct Dirs {
    pub overrides: PathBuf,
    pub packs: PathBuf,
}

pub fn dirs() -> Result<Dirs, String> {
    let profile = super::settings_file::path(super::APP_ID).ok_or("Launcher profile is unavailable")?;
    Ok(Dirs { overrides: profile.with_file_name("app-icon-overrides"), packs: profile.with_file_name("icon-packs") })
}

/// The root folder of the icon packs.
pub fn pack_root() -> Result<PathBuf, String> {
    Ok(dirs()?.packs)
}

fn ensure_official(app: &CraftApp) -> Result<(), String> {
    if app.kind != AppKind::Official || CraftApp::by_id(app.id) != Some(app) {
        return Err("Only an official app can use a custom icon".into());
    }
    Ok(())
}

fn override_path(dirs: &Dirs, app: &CraftApp) -> Result<PathBuf, String> {
    ensure_official(app)?;
    Ok(dirs.overrides.join(format!("{}.png", app.id)))
}

/// The picture formats a custom icon may be picked in, and their file endings for the dialog.
/// The kind is read from the file's first bytes, never from its name.
const FORMATS: [ImageFormat; 4] = [ImageFormat::Png, ImageFormat::Ico, ImageFormat::Jpeg, ImageFormat::Bmp];
const ENDINGS: [&str; 5] = ["png", "ico", "jpg", "jpeg", "bmp"];

/// The bytes of an own picture, at most 4 MiB.
fn read_own(path: &Path) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut input = Vec::new();
    file.take(4 * 1024 * 1024 + 1).read_to_end(&mut input).map_err(|e| e.to_string())?;
    if input.len() > 4 * 1024 * 1024 {
        return Err("The picture exceeds 4 MiB".into());
    }
    Ok(input)
}

fn decode(path: &Path) -> Result<DynamicImage, String> {
    // Bound input bytes and decoded allocation separately, including unusually large pictures.
    decode_bytes(read_own(path)?)
}

fn decode_bytes(input: Vec<u8>) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::new(std::io::Cursor::new(input)).with_guessed_format().map_err(|e| e.to_string())?;
    if !reader.format().is_some_and(|format| FORMATS.contains(&format)) {
        return Err("Pick a PNG, ICO, JPEG or BMP picture".into());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(icon_packs::MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}

fn texture(image: &DynamicImage) -> egui::ColorImage {
    let pixels = image.to_rgba8();
    egui::ColorImage::from_rgba_unmultiplied([pixels.width() as usize, pixels.height() as usize], pixels.as_raw())
}

/// The picture `app` shows and where it comes from: its own override, else the pack it is
/// locked to (a locked app never follows the active pack), else the active pack.
#[cfg(test)]
fn resolve(dirs: &Dirs, app: &CraftApp, prefs: &IconPrefs) -> Option<(PathBuf, IconSource)> {
    resolve_checked(dirs, app, prefs).unwrap().map(|(path, source, _)| (path, source))
}

/// A resolved picture: where it is, where it comes from, and the bytes a pack picture passed its check with.
type Resolved = (PathBuf, IconSource, Option<Vec<u8>>);

/// `resolve`, plus the bytes a pack picture passed its check with. `Err` is a pack picture that
/// could not be read now: the caller keeps what it shows.
fn resolve_checked(dirs: &Dirs, app: &CraftApp, prefs: &IconPrefs) -> Result<Option<Resolved>, String> {
    if let Some(own) = override_path(dirs, app).ok().filter(|path| path.is_file()) {
        return Ok(Some((own, IconSource::Own, None)));
    }
    let Some(pack) = prefs.locked.get(app.id).map_or(prefs.pack, |pinned| pinned.as_deref()) else { return Ok(None) };
    Ok(icon_packs::checked_picture(&dirs.packs, pack, app)?.map(|(path, bytes)| (path, IconSource::Pack(pack.to_string()), Some(bytes))))
}

pub fn load(app: &CraftApp, prefs: &IconPrefs) -> Result<Option<(egui::ColorImage, IconSource)>, String> {
    let Some((path, source, checked)) = resolve_checked(&dirs()?, app, prefs)? else { return Ok(None) };
    let image = match checked {
        None => decode(&path)?,
        Some(bytes) => decode_bytes(bytes)?.thumbnail(256, 256),
    };
    Ok(Some((texture(&image), source)))
}

fn store_override(dirs: &Dirs, app: &CraftApp, image: &DynamicImage) -> Result<(), String> {
    let path = override_path(dirs, app)?;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).map_err(|e| e.to_string())?;
    artcraft_launcher_native::paths::write_atomic(&path, bytes.get_ref())
}

pub fn pick_and_store(app: &CraftApp) -> Result<Option<egui::ColorImage>, String> {
    let dirs = dirs()?;
    ensure_official(app)?;
    let Some(source) = rfd::FileDialog::new().add_filter("PNG, ICO, JPEG, BMP", &ENDINGS).pick_file() else {
        return Ok(None);
    };
    let image = decode(&source)?.thumbnail(256, 256);
    store_override(&dirs, app, &image)?;
    Ok(Some(texture(&image)))
}

pub fn reset(app: &CraftApp) -> Result<(), String> {
    match std::fs::remove_file(override_path(&dirs()?, app)?) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Shortcuts to an app can show its custom icon on this system: Windows `.lnk` files and the
/// menu entry of a Linux AppImage. Not on macOS: the only place for it there is the app bundle
/// itself, and a write into the bundle is not a shortcut of the person's own. It would need a
/// record of the icon the bundle had, so it can be undone, and a check that the bundle's
/// signature still holds.
pub const SHORTCUTS_SUPPORTED: bool = shortcut_icons::SUPPORTED;

/// A short, stable name for `bytes` (FNV-1a). It names the `.ico` after the picture in it, so a
/// new picture is a new file: Windows keeps showing the old icon for a path it has drawn before.
fn fingerprint(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

/// The custom icon `png` as an `.ico` in `out_dir`, written if it is not there yet.
///
/// An `.ico` written here is never removed, not for a new picture and not by Reset. A shortcut
/// the launcher left alone can still name it: one the person renamed is not found again, and one
/// they edited is theirs and keeps its icon. Removing the file would leave that shortcut blank.
///
/// `checked` is the picture's bytes when a size check already read them (a pack picture); the
/// file is then not read again.
// shortcut: each picture chosen leaves one small file in the profile; sweep them once the
// launcher can list every shortcut that names one.
fn ico_for(app: &CraftApp, png: &Path, checked: Option<Vec<u8>>, out_dir: &Path) -> Result<PathBuf, String> {
    let bytes = match checked {
        Some(bytes) => bytes,
        None => read_own(png)?,
    };
    let ico = out_dir.join(format!("{}-{}.ico", app.id, fingerprint(&bytes)));
    if !ico.exists() {
        // An .ico picture is 256 pixels at most, and its reader wants RGBA: a picture that came
        // from a JPEG has no alpha, and would give an .ico that cannot be read back.
        let picture = DynamicImage::ImageRgba8(decode_bytes(bytes)?.thumbnail(256, 256).to_rgba8());
        let mut encoded = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut encoded, ImageFormat::Ico).map_err(|e| e.to_string())?;
        artcraft_launcher_native::paths::write_atomic(&ico, encoded.get_ref())?;
    }
    Ok(ico)
}

/// A pack picture as a PNG in `out_dir`, named after its content and written once (a Linux menu
/// entry needs a file that outlives the pick, and the pack folder is the person's).
// shortcut: each pack picture used leaves one file in the profile, like the `.ico`; sweep them
// once the launcher can list every shortcut that names one.
fn pack_png_for(app: &CraftApp, picture: &Path, checked: Option<Vec<u8>>, out_dir: &Path) -> Result<PathBuf, String> {
    let bytes = match checked {
        Some(bytes) => bytes,
        None => icon_packs::validate_picture(picture)?,
    };
    let copy = out_dir.join(format!("{}-pack-{}.png", app.id, fingerprint(&bytes)));
    if !copy.exists() {
        artcraft_launcher_native::paths::write_atomic(&copy, &bytes)?;
    }
    Ok(copy)
}

/// The icon file a shortcut names for a resolved picture. Windows reads `.ico`; a Linux menu
/// entry takes a PNG.
fn shortcut_icon_file(dirs: &Dirs, app: &CraftApp, picture: &Path, source: &IconSource, checked: Option<Vec<u8>>) -> Result<PathBuf, String> {
    match (cfg!(windows), source) {
        (true, _) => ico_for(app, picture, checked, &dirs.overrides),
        (false, IconSource::Own) => Ok(picture.to_path_buf()),
        (false, IconSource::Pack(_)) => pack_png_for(app, picture, checked, &dirs.overrides),
    }
}

/// The install location and picture to put on the shortcuts, or `None` to put them back. The
/// picture is read only when there is a location and `on`: putting back needs none.
fn shortcut_target<'a>(
    dirs: &Dirs,
    app: &CraftApp,
    location: Option<&'a Path>,
    on: bool,
    prefs: &IconPrefs,
) -> Result<Option<(&'a Path, Resolved)>, String> {
    match location.filter(|_| on) {
        Some(location) => Ok(resolve_checked(dirs, app, prefs)?.map(|resolved| (location, resolved))),
        None => Ok(None),
    }
}

/// Shows `app`'s custom icon on the person's own shortcuts to it (`on`), or puts them back.
/// `location` is where the app is installed, if it is. With no custom icon, `on` puts them back.
pub fn sync_shortcut(app: &CraftApp, location: Option<&Path>, on: bool, prefs: &IconPrefs) -> Result<ShortcutIcon, String> {
    let dirs = dirs()?;
    let backups = dirs.overrides.join("shortcut-backups");
    let outcome = match shortcut_target(&dirs, app, location, on, prefs)? {
        Some((location, (picture, source, checked))) => {
            let icon = shortcut_icon_file(&dirs, app, &picture, &source, checked)?;
            shortcut_icons::apply(app, location, &icon, &backups)?
        }
        None => {
            shortcut_icons::restore(app, &backups)?;
            Outcome::NoneFound
        }
    };
    Ok(match outcome {
        Outcome::Updated => ShortcutIcon::Updated,
        Outcome::Shared => ShortcutIcon::Shared,
        Outcome::NoneFound => ShortcutIcon::NoneFound,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::icon_packs::tests::lock_out;
    use super::*;

    #[test]
    fn a_picture_is_read_by_its_content_in_each_accepted_format() {
        let folder = tempfile::tempdir().unwrap();
        for format in FORMATS {
            // Named wrongly on purpose: the name must not decide.
            let path = folder.path().join("logo.txt");
            // JPEG has no alpha, and an .ico needs it.
            let picture = if format == ImageFormat::Jpeg { DynamicImage::new_rgb8(48, 32) } else { DynamicImage::new_rgba8(48, 32) };
            picture.write_to(&mut File::create(&path).unwrap(), format).unwrap();
            assert_eq!(decode(&path).map(|image| (image.width(), image.height())), Ok((48, 32)), "{format:?}");
        }
        let not_a_picture = folder.path().join("logo.png");
        std::fs::write(&not_a_picture, b"GIF89a, or anything else").unwrap();
        assert!(decode(&not_a_picture).is_err());
    }

    #[test]
    fn a_new_picture_keeps_the_ico_of_the_one_before() {
        let folder = tempfile::tempdir().unwrap();
        let (app, png) = (CraftApp::by_id("photocraft").unwrap(), folder.path().join("photocraft.png"));
        DynamicImage::new_rgba8(32, 32).write_to(&mut File::create(&png).unwrap(), ImageFormat::Png).unwrap();
        let first = ico_for(app, &png, None, folder.path()).unwrap();
        DynamicImage::new_rgba8(48, 48).write_to(&mut File::create(&png).unwrap(), ImageFormat::Png).unwrap();
        let second = ico_for(app, &png, None, folder.path()).unwrap();
        assert_ne!(first, second, "a new picture is a new file");
        assert!(first.is_file() && second.is_file(), "a shortcut left alone may still name the first");
    }

    #[test]
    fn a_checked_picture_is_not_read_again() {
        let folder = tempfile::tempdir().unwrap();
        let mut bytes = std::io::Cursor::new(Vec::new());
        DynamicImage::new_rgba8(32, 32).write_to(&mut bytes, ImageFormat::Png).unwrap();
        let missing = folder.path().join("gone.png");
        let ico = ico_for(CraftApp::by_id("photocraft").unwrap(), &missing, Some(bytes.into_inner()), folder.path()).unwrap();
        assert!(ico.is_file());
    }

    #[test]
    fn a_checked_pack_picture_is_copied_without_a_second_read() {
        let folder = tempfile::tempdir().unwrap();
        let bytes = b"checked bytes".to_vec();
        let missing = folder.path().join("gone.png");
        let copy = pack_png_for(CraftApp::by_id("photocraft").unwrap(), &missing, Some(bytes.clone()), folder.path()).unwrap();
        assert_eq!(std::fs::read(copy).unwrap(), bytes);
    }

    #[test]
    fn an_own_picture_over_4_mib_gives_no_ico() {
        let folder = tempfile::tempdir().unwrap();
        let png = folder.path().join("photocraft.png");
        let mut bytes = std::io::Cursor::new(Vec::new());
        DynamicImage::new_rgba8(32, 32).write_to(&mut bytes, ImageFormat::Png).unwrap();
        // Trailing bytes keep it a decodable PNG, so only the size check can refuse it.
        let mut padded = bytes.into_inner();
        padded.resize(4 * 1024 * 1024 + 1, 0);
        std::fs::write(&png, &padded).unwrap();
        let app = CraftApp::by_id("photocraft").unwrap();
        assert!(ico_for(app, &png, None, folder.path()).unwrap_err().contains("4 MiB"));
        assert!(ico_for(app, &png, Some(padded), folder.path()).is_ok(), "a checked pack picture has its own, larger limit");
    }

    #[test]
    fn a_png_becomes_an_ico_windows_can_read() {
        assert_ne!(fingerprint(b"one"), fingerprint(b"two"));
        let folder = tempfile::tempdir().unwrap();
        let png = folder.path().join("photocraft.png");
        // No alpha, as a picture picked as a JPEG is stored.
        DynamicImage::new_rgb8(300, 120).write_to(&mut File::create(&png).unwrap(), ImageFormat::Png).unwrap();
        let ico = ico_for(CraftApp::by_id("photocraft").unwrap(), &png, None, folder.path()).unwrap();
        let picture = image::open(&ico).unwrap();
        assert!(picture.width() <= 256 && picture.height() <= 256, "an .ico picture is 256 pixels at most");
        assert_eq!(ico_for(CraftApp::by_id("photocraft").unwrap(), &png, None, folder.path()).unwrap(), ico, "the same picture keeps its file");
    }

    fn dirs_in(root: &Path) -> Dirs {
        Dirs { overrides: root.join("app-icon-overrides"), packs: root.join("icon-packs") }
    }

    fn photocraft() -> &'static CraftApp {
        CraftApp::by_id("photocraft").unwrap()
    }

    fn put_pack_picture(dirs: &Dirs, pack: &str, app: &CraftApp) -> PathBuf {
        let path = dirs.packs.join(pack).join(format!("{}.png", app.id));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        DynamicImage::new_rgba8(128, 128).write_to(&mut File::create(&path).unwrap(), ImageFormat::Png).unwrap();
        path
    }

    fn put_override(dirs: &Dirs, app: &CraftApp) -> PathBuf {
        store_override(dirs, app, &DynamicImage::new_rgba8(32, 32)).unwrap();
        override_path(dirs, app).unwrap()
    }

    fn prefs<'a>(pack: Option<&'a str>, locked: &'a BTreeMap<String, Option<String>>) -> IconPrefs<'a> {
        IconPrefs { pack, locked }
    }

    #[test]
    fn override_beats_pack() {
        let root = tempfile::tempdir().unwrap();
        let dirs = dirs_in(root.path());
        put_pack_picture(&dirs, "Blue", photocraft());
        let own = put_override(&dirs, photocraft());
        let locked = BTreeMap::new();
        assert_eq!(resolve(&dirs, photocraft(), &prefs(Some("Blue"), &locked)), Some((own, IconSource::Own)));
    }

    #[test]
    fn pack_used_when_no_override() {
        let root = tempfile::tempdir().unwrap();
        let dirs = dirs_in(root.path());
        let picture = put_pack_picture(&dirs, "Blue", photocraft());
        let locked = BTreeMap::new();
        assert_eq!(resolve(&dirs, photocraft(), &prefs(Some("Blue"), &locked)), Some((picture, IconSource::Pack("Blue".into()))));
        assert_eq!(resolve(&dirs, photocraft(), &prefs(None, &locked)), None);
    }

    #[test]
    fn lock_pins_to_its_pack_and_ignores_the_active_one() {
        let root = tempfile::tempdir().unwrap();
        let dirs = dirs_in(root.path());
        let pinned = put_pack_picture(&dirs, "Old", photocraft());
        put_pack_picture(&dirs, "New", photocraft());
        let locked = BTreeMap::from([(photocraft().id.to_string(), Some("Old".to_string()))]);
        assert_eq!(resolve(&dirs, photocraft(), &prefs(Some("New"), &locked)), Some((pinned, IconSource::Pack("Old".into()))));
    }

    #[test]
    fn lock_pinned_pack_deleted_gives_none() {
        let root = tempfile::tempdir().unwrap();
        let dirs = dirs_in(root.path());
        put_pack_picture(&dirs, "New", photocraft());
        let locked = BTreeMap::from([(photocraft().id.to_string(), Some("Gone".to_string()))]);
        assert_eq!(resolve(&dirs, photocraft(), &prefs(Some("New"), &locked)), None);
    }

    #[test]
    fn lock_without_pin_gives_none_even_with_active_pack() {
        let root = tempfile::tempdir().unwrap();
        let dirs = dirs_in(root.path());
        put_pack_picture(&dirs, "New", photocraft());
        let locked = BTreeMap::from([(photocraft().id.to_string(), None)]);
        assert_eq!(resolve(&dirs, photocraft(), &prefs(Some("New"), &locked)), None);
    }

    #[test]
    fn pack_ico_lands_beside_overrides_not_in_the_pack() {
        let root = tempfile::tempdir().unwrap();
        let dirs = dirs_in(root.path());
        let picture = put_pack_picture(&dirs, "Blue", photocraft());
        let listing = |dir: &Path| {
            let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name()).collect();
            names.sort();
            names
        };
        let before = listing(picture.parent().unwrap());
        let icon = shortcut_icon_file(&dirs, photocraft(), &picture, &IconSource::Pack("Blue".into()), None).unwrap();
        assert_eq!(icon.parent(), Some(dirs.overrides.as_path()));
        assert!(icon.is_file());
        assert_eq!(listing(picture.parent().unwrap()), before, "the pack folder gains no file");
    }

    #[test]
    fn putting_shortcuts_back_reads_no_picture() {
        let root = tempfile::tempdir().unwrap();
        let dirs = dirs_in(root.path());
        let picture = put_pack_picture(&dirs, "Blue", photocraft());
        let locked = BTreeMap::new();
        let prefs = prefs(Some("Blue"), &locked);
        let place = Some(root.path());
        let target = |location, on| shortcut_target(&dirs, photocraft(), location, on, &prefs);
        assert!(matches!(target(place, true), Ok(Some(_))), "a picture goes on when on and installed");
        let held = lock_out(&picture);
        if held.is_some() {
            assert!(target(place, true).is_err(), "the unreadable picture would be read to put it on");
            assert!(matches!(target(place, false), Ok(None)), "switched off: nothing is read");
            assert!(matches!(target(None, true), Ok(None)), "not installed: nothing is read");
        }
    }

    #[test]
    fn store_override_replaces_atomically() {
        let root = tempfile::tempdir().unwrap();
        let dirs = dirs_in(root.path());
        store_override(&dirs, photocraft(), &DynamicImage::new_rgba8(32, 32)).unwrap();
        store_override(&dirs, photocraft(), &DynamicImage::new_rgba8(48, 40)).unwrap();
        let path = override_path(&dirs, photocraft()).unwrap();
        assert_eq!(decode(&path).map(|i| (i.width(), i.height())), Ok((48, 40)));
        assert_eq!(std::fs::read_dir(&dirs.overrides).unwrap().count(), 1, "no temporary file stays");
    }
}
