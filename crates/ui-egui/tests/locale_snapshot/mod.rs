//! Optional screenshot output shared by the locale test binaries.
use artcraft_launcher_ui_egui::LauncherUi;
use egui_kittest::Harness;

pub fn snapshot(h: &mut Harness<'_, Option<LauncherUi>>, name: &str) {
    let Some(dir) = std::env::var_os("ARTCRAFT_LAUNCHER_SNAPSHOTS") else { return };
    let img = h.render().unwrap();
    img.save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
}
