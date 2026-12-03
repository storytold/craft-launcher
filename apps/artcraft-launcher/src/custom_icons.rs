//! Local PNG overrides for official app icons, stored in the launcher's own profile.
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use artcraft_launcher_core::{CraftApp, catalog::AppKind};
use image::{DynamicImage, ImageFormat, ImageReader};

fn destination(app: &CraftApp) -> Result<PathBuf, String> {
    if app.kind != AppKind::Official || CraftApp::by_id(app.id) != Some(app) {
        return Err("Only an official app can use a custom icon".into());
    }
    let profile = super::settings_file::path(super::APP_ID).ok_or("Launcher profile is unavailable")?;
    Ok(profile.with_file_name("app-icon-overrides").join(format!("{}.png", app.id)))
}

fn decode(path: &Path) -> Result<DynamicImage, String> {
    // Bound input bytes and decoded allocation separately, including unusually large PNGs.
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut input = Vec::new();
    file.take(4 * 1024 * 1024 + 1).read_to_end(&mut input).map_err(|e| e.to_string())?;
    if input.len() > 4 * 1024 * 1024 {
        return Err("PNG exceeds 4 MiB".into());
    }
    let mut reader = ImageReader::with_format(std::io::Cursor::new(input), ImageFormat::Png);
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
    let Some(source) = rfd::FileDialog::new().add_filter("PNG", &["png"]).pick_file() else {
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
