//! Local PNG overrides for official app icons, stored in the launcher's own profile, and the
//! same picture on the person's own shortcuts to the app when they ask for that.
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use artcraft_launcher_core::{CraftApp, catalog::AppKind};
use artcraft_launcher_native::shortcut_icons::{self, Outcome};
use artcraft_launcher_ui_egui::ShortcutIcon;
use image::{DynamicImage, ImageFormat, ImageReader};

fn destination(app: &CraftApp) -> Result<PathBuf, String> {
    if app.kind != AppKind::Official || CraftApp::by_id(app.id) != Some(app) {
        return Err("Only an official app can use a custom icon".into());
    }
    let profile = super::settings_file::path(super::APP_ID).ok_or("Launcher profile is unavailable")?;
    Ok(profile.with_file_name("app-icon-overrides").join(format!("{}.png", app.id)))
}

/// The picture formats a custom icon may be picked in, and their file endings for the dialog.
/// The kind is read from the file's first bytes, never from its name.
const FORMATS: [ImageFormat; 4] = [ImageFormat::Png, ImageFormat::Ico, ImageFormat::Jpeg, ImageFormat::Bmp];
const ENDINGS: [&str; 5] = ["png", "ico", "jpg", "jpeg", "bmp"];

fn decode(path: &Path) -> Result<DynamicImage, String> {
    // Bound input bytes and decoded allocation separately, including unusually large pictures.
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut input = Vec::new();
    file.take(4 * 1024 * 1024 + 1).read_to_end(&mut input).map_err(|e| e.to_string())?;
    if input.len() > 4 * 1024 * 1024 {
        return Err("The picture exceeds 4 MiB".into());
    }
    let mut reader = ImageReader::new(std::io::Cursor::new(input)).with_guessed_format().map_err(|e| e.to_string())?;
    if !reader.format().is_some_and(|format| FORMATS.contains(&format)) {
        return Err("Pick a PNG, ICO, JPEG or BMP picture".into());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}

fn texture(image: &DynamicImage) -> egui::ColorImage {
    let pixels = image.to_rgba8();
    egui::ColorImage::from_rgba_unmultiplied([pixels.width() as usize, pixels.height() as usize], pixels.as_raw())
}

pub fn load(app: &CraftApp) -> Result<Option<egui::ColorImage>, String> {
    let path = destination(app)?;
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(None);
    }
    Ok(Some(texture(&decode(&path)?)))
}

pub fn change(app: &CraftApp) -> Result<Option<egui::ColorImage>, String> {
    let path = destination(app)?;
    let Some(source) = rfd::FileDialog::new().add_filter("PNG, ICO, JPEG, BMP", &ENDINGS).pick_file() else {
        return Ok(None);
    };
    let image = decode(&source)?.thumbnail(256, 256);
    let parent = path.parent().ok_or("Launcher profile is unavailable")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    image.write_to(temporary.as_file_mut(), ImageFormat::Png).map_err(|e| e.to_string())?;
    temporary.persist(&path).map_err(|e| e.to_string())?;
    Ok(Some(texture(&image)))
}

pub fn reset(app: &CraftApp) -> Result<(), String> {
    match std::fs::remove_file(destination(app)?) {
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

/// The custom icon `png` as an `.ico` beside it, written if it is not there yet.
///
/// An `.ico` written here is never removed, not for a new picture and not by Reset. A shortcut
/// the launcher left alone can still name it: one the person renamed is not found again, and one
/// they edited is theirs and keeps its icon. Removing the file would leave that shortcut blank.
// shortcut: each picture chosen leaves one small file in the profile; sweep them once the
// launcher can list every shortcut that names one.
fn ico_for(app: &CraftApp, png: &Path) -> Result<PathBuf, String> {
    let bytes = std::fs::read(png).map_err(|e| e.to_string())?;
    let ico = png.with_file_name(format!("{}-{}.ico", app.id, fingerprint(&bytes)));
    if !ico.exists() {
        let parent = ico.parent().ok_or("Launcher profile is unavailable")?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        // An .ico picture is 256 pixels at most, and its reader wants RGBA: a picture that came
        // from a JPEG has no alpha, and would give an .ico that cannot be read back.
        let picture = DynamicImage::ImageRgba8(decode(png)?.thumbnail(256, 256).to_rgba8());
        picture.write_to(temporary.as_file_mut(), ImageFormat::Ico).map_err(|e| e.to_string())?;
        temporary.persist(&ico).map_err(|e| e.to_string())?;
    }
    Ok(ico)
}

/// A fingerprinted copy of `png` beside it for Linux `.desktop` entries, written if absent.
///
/// Mirrors [`ico_for`] so replacing one custom icon with another produces a new `Icon=` path
/// (forcing desktop shells to reload the icon instead of showing a cached image) and Reset never
/// blanks a shortcut the launcher intentionally left alone.
fn png_for(app: &CraftApp, png: &Path) -> Result<PathBuf, String> {
    let bytes = std::fs::read(png).map_err(|e| e.to_string())?;
    let copy = png.with_file_name(format!("{}-{}.png", app.id, fingerprint(&bytes)));
    if !copy.exists() {
        let parent = copy.parent().ok_or("Launcher profile is unavailable")?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        std::io::Write::write_all(temporary.as_file_mut(), &bytes).map_err(|e| e.to_string())?;
        temporary.persist(&copy).map_err(|e| e.to_string())?;
    }
    Ok(copy)
}

/// Shows `app`'s custom icon on the person's own shortcuts to it (`on`), or puts them back.
/// `location` is where the app is installed, if it is. With no custom icon, `on` puts them back.
pub fn sync_shortcut(app: &CraftApp, location: Option<&Path>, on: bool) -> Result<ShortcutIcon, String> {
    let png = destination(app)?;
    let folder = png.parent().ok_or("Launcher profile is unavailable")?;
    let backups = folder.join("shortcut-backups");
    let outcome = match location.filter(|_| on && png.is_file()) {
        Some(location) => {
            // Windows reads `.ico`; a Linux menu entry takes a fingerprinted PNG copy.
            let icon = if cfg!(windows) { ico_for(app, &png)? } else { png_for(app, &png)? };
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
        let first = ico_for(app, &png).unwrap();
        DynamicImage::new_rgba8(48, 48).write_to(&mut File::create(&png).unwrap(), ImageFormat::Png).unwrap();
        let second = ico_for(app, &png).unwrap();
        assert_ne!(first, second, "a new picture is a new file");
        assert!(first.is_file() && second.is_file(), "a shortcut left alone may still name the first");
    }

    #[test]
    fn a_png_becomes_an_ico_windows_can_read() {
        assert_ne!(fingerprint(b"one"), fingerprint(b"two"));
        let folder = tempfile::tempdir().unwrap();
        let png = folder.path().join("photocraft.png");
        // No alpha, as a picture picked as a JPEG is stored.
        DynamicImage::new_rgb8(300, 120).write_to(&mut File::create(&png).unwrap(), ImageFormat::Png).unwrap();
        let ico = ico_for(CraftApp::by_id("photocraft").unwrap(), &png).unwrap();
        let picture = image::open(&ico).unwrap();
        assert!(picture.width() <= 256 && picture.height() <= 256, "an .ico picture is 256 pixels at most");
        assert_eq!(ico_for(CraftApp::by_id("photocraft").unwrap(), &png).unwrap(), ico, "the same picture keeps its file");
    }

    #[test]
    fn a_new_picture_keeps_the_png_of_the_one_before() {
        let folder = tempfile::tempdir().unwrap();
        let (app, png) = (CraftApp::by_id("photocraft").unwrap(), folder.path().join("photocraft.png"));
        DynamicImage::new_rgba8(32, 32).write_to(&mut File::create(&png).unwrap(), ImageFormat::Png).unwrap();
        let first = png_for(app, &png).unwrap();
        DynamicImage::new_rgba8(48, 48).write_to(&mut File::create(&png).unwrap(), ImageFormat::Png).unwrap();
        let second = png_for(app, &png).unwrap();
        assert_ne!(first, second, "a new picture must produce a new file path for Linux .desktop Icon=");
        assert!(first.is_file() && second.is_file(), "a shortcut left alone may still name the first");
    }
}
