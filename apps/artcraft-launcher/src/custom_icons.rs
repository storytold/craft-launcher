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

/// Shortcuts to an app can show its custom icon on this system: Windows `.lnk` files, the menu
/// entry of a Linux AppImage, and on macOS the app bundle itself.
pub const SHORTCUTS_SUPPORTED: bool = shortcut_icons::SUPPORTED || cfg!(target_os = "macos");

/// A short, stable name for `bytes` (FNV-1a). It names the `.ico` after the picture in it, so a
/// new picture is a new file: Windows keeps showing the old icon for a path it has drawn before.
#[cfg(not(target_os = "macos"))]
fn fingerprint(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

/// The `.ico` copies of `app`'s custom icon in `folder`, which only this module writes.
fn ico_files(folder: &Path, app: &CraftApp) -> Vec<PathBuf> {
    let prefix = format!("{}-", app.id);
    let ours = |name: &str| name.starts_with(&prefix) && name.ends_with(".ico");
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).filter(|path| path.file_name().and_then(|n| n.to_str()).is_some_and(ours)).collect()
}

/// The custom icon `png` as an `.ico` beside it, written if it is not there yet.
#[cfg(not(target_os = "macos"))]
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

/// The app bundle that holds `location`: macOS draws a custom icon on the bundle folder.
#[cfg(target_os = "macos")]
fn bundle(location: &Path) -> Option<&Path> {
    location.ancestors().find(|path| path.extension().is_some_and(|e| e == "app"))
}

/// Sets (`Some`) or clears the custom icon macOS draws for the bundle at `location`, through
/// AppKit's own call. It writes an icon file inside the bundle, as Finder's Get Info does, so it
/// works only where this account may write the bundle.
#[cfg(target_os = "macos")]
fn set_bundle_icon(location: &Path, png: Option<&Path>) -> Result<bool, String> {
    use objc2::AllocAnyThread;
    use objc2_app_kit::{NSImage, NSWorkspace, NSWorkspaceIconCreationOptions};
    use objc2_foundation::NSString;
    let Some(bundle) = bundle(location).and_then(Path::to_str) else { return Ok(false) };
    let image = match png {
        Some(png) => {
            let path = png.to_str().ok_or("the icon path isn't valid Unicode")?;
            Some(NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path)).ok_or("macOS couldn't read the icon")?)
        }
        None => None,
    };
    Ok(NSWorkspace::sharedWorkspace().setIcon_forFile_options(image.as_deref(), &NSString::from_str(bundle), NSWorkspaceIconCreationOptions(0)))
}

/// Shows `app`'s custom icon on the person's own shortcuts to it (`on`), or puts them back.
/// `location` is where the app is installed, if it is. With no custom icon, `on` puts them back.
pub fn sync_shortcut(app: &CraftApp, location: Option<&Path>, on: bool) -> Result<ShortcutIcon, String> {
    let png = destination(app)?;
    let folder = png.parent().ok_or("Launcher profile is unavailable")?;
    let backups = folder.join("shortcut-backups");
    let outcome = match location.filter(|_| on && png.is_file()) {
        Some(location) => {
            // shortcut: macOS sets the bundle icon again at each launcher start; keep a record of
            // the picture last set if that write ever shows up as a cost.
            #[cfg(target_os = "macos")]
            let outcome = if set_bundle_icon(location, Some(&png))? { Outcome::Updated } else { Outcome::NoneFound };
            #[cfg(not(target_os = "macos"))]
            let outcome = {
                // Windows reads `.ico`; a Linux menu entry takes the PNG itself.
                let icon = if cfg!(windows) { ico_for(app, &png)? } else { png.clone() };
                let outcome = shortcut_icons::apply(app, location, &icon, &backups)?;
                // Only now are older pictures unused: until `apply` the shortcuts showed them.
                for old in ico_files(folder, app).into_iter().filter(|old| *old != icon) {
                    let _ = std::fs::remove_file(old);
                }
                outcome
            };
            outcome
        }
        None => {
            #[cfg(target_os = "macos")]
            if let Some(location) = location {
                set_bundle_icon(location, None)?;
            }
            shortcut_icons::restore(app, location, &backups)?;
            for old in ico_files(folder, app) {
                let _ = std::fs::remove_file(old);
            }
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
    fn ico_files_are_found_by_app() {
        let folder = tempfile::tempdir().unwrap();
        let (photo, pdf) = (CraftApp::by_id("photocraft").unwrap(), CraftApp::by_id("pdfcraft").unwrap());
        for name in ["photocraft-0011.ico", "photocraft.png", "pdfcraft-0011.ico", "photocraft-notes.txt"] {
            std::fs::write(folder.path().join(name), b"x").unwrap();
        }
        assert_eq!(ico_files(folder.path(), photo), vec![folder.path().join("photocraft-0011.ico")]);
        assert_eq!(ico_files(folder.path(), pdf), vec![folder.path().join("pdfcraft-0011.ico")]);
    }

    #[cfg(not(target_os = "macos"))]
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
}
