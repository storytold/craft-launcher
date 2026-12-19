#[cfg(windows)]
mod auto;
#[cfg(windows)]
mod registration;
#[cfg(windows)]
mod shellnew;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
#[derive(Default, Serialize, Deserialize)]
struct Settings {
    paths: Vec<PathBuf>,
}
#[derive(Default)]
struct App {
    settings: Settings,
    input: String,
    status: String,
    extensions: String,
}
fn validate(path: &std::path::Path) -> Result<(), String> {
    if !path.is_absolute()
        || !path.is_file()
        || !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        return Err("Select an existing absolute .exe path".into());
    }
    Ok(())
}
impl eframe::App for App {
    fn update(&mut self, ctx: &eframe::egui::Context, _: &mut eframe::Frame) {
        eframe::egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("ArtCraft Windows Integrator");
            ui.label("Per-user Open With registration. Modern Explorer menu is not installed.");
            ui.label("Portable editor executable (absolute path)");
            ui.text_edit_singleline(&mut self.input);
            if ui.button("Add executable").clicked() {
                let path = PathBuf::from(self.input.trim());
                match validate(&path) {
                    Ok(()) => {
                        if !self.settings.paths.contains(&path) {
                            self.settings.paths.push(path);
                        }
                        self.status = "Executable added for this session".into();
                    }
                    Err(e) => self.status = e,
                }
            }
            ui.separator();
            ui.label("Extensions confirmed by you for this editor (comma separated)");
            ui.text_edit_singleline(&mut self.extensions);
            ui.label("Plan: create HKCU ProgID and OpenWithProgids entries. Windows defaults remain user-selected.");
            #[cfg(windows)]
            if ui.button("Register first editor in Open With").clicked() {
                let extensions: Vec<String> = self.extensions.split(',').map(|e| e.trim().to_ascii_lowercase()).collect();
                self.status = match self.settings.paths.first() {
                    Some(path) => match registration::register(path, &extensions) { Ok(()) => "Registered. Open Windows settings to select a default.".into(), Err(e) => e.to_string() },
                    None => "Add an executable first".into(),
                };
            }
            #[cfg(windows)]
            if ui.button("Remove integrator Open With registration").clicked() {
                self.status = match registration::remove() { Ok(()) => "Registration removed".into(), Err(e) => e.to_string() };
            }
            for path in &self.settings.paths {
                ui.horizontal(|ui| {
                    ui.label(path.display().to_string());
                    ui.label(if path.is_file() {
                        "Available"
                    } else {
                        "Missing"
                    });
                    if ui.button("Launch").clicked() {
                        self.status = match validate(path).and_then(|()| {
                            std::process::Command::new(path)
                                .spawn()
                                .map(|_| ())
                                .map_err(|e| e.to_string())
                        }) {
                            Ok(()) => "Started".into(),
                            Err(e) => e,
                        };
                    }
                });
            }
            if ui.button("Windows default apps settings").clicked() {
                self.status = match std::process::Command::new("explorer.exe")
                    .arg("ms-settings:defaultapps")
                    .spawn()
                {
                    Ok(_) => "Settings requested".into(),
                    Err(e) => e.to_string(),
                };
            }
            ui.separator();
            ui.heading("New document menu");
            ui.label("Built-in empty documents: DOCX, XLSX (one sheet), PPTX (zero slides)");
            #[cfg(windows)]
            for ext in ["docx", "xlsx", "pptx"] {
                if ui.button(format!("Add {} to Windows New menu", ext.to_uppercase())).clicked() {
                    self.status = match shellnew::install_builtin(ext) {
                        Ok(()) => format!("{ext} ShellNew template registered"),
                        Err(e) => e.to_string(),
                    };
                }
            }            #[cfg(windows)]
            if ui.button("Remove own New menu templates").clicked() {
                self.status = match shellnew::remove() { Ok(()) => "Own templates removed".into(), Err(e) => e.to_string() };
            }
            ui.label(&self.status);
        });
    }
}
fn main() -> eframe::Result {
    #[cfg(windows)]
    if let Some(action) = std::env::args().nth(1) {
        let result = match action.as_str() {
            "--install" => auto::install(),
            "--uninstall" => auto::uninstall(),
            _ => Err(std::io::Error::other("Unknown installer action")),
        };
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    eframe::run_native(
        "ArtCraft Windows Integrator",
        eframe::NativeOptions::default(),
        Box::new(|_| Ok(Box::<App>::default())),
    )
}
#[cfg(test)]
mod tests {
    #[test]
    fn rejects_relative_and_missing_paths() {
        assert!(super::validate(std::path::Path::new("editor.exe")).is_err());
        assert!(super::validate(std::path::Path::new("C:/missing-editor.exe")).is_err());
    }
}
