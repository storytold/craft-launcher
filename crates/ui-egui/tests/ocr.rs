//! The OCR page against the real pack folder code and real downloads (craft-launcher#1821).
//! It needs the network, so it only runs when asked:
//! `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` saves screenshots there, and the packs install into
//! `CRAFT_OCR_MODELS`, which must name a missing or empty folder (the test refuses to run
//! otherwise, so it never touches packs other Craft apps read).
#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use artcraft_launcher_core::ocr::{Folder, FolderPack, InstallReply, Pack};
use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event};
use artcraft_launcher_core::{Os, Platform};
use artcraft_launcher_native::http::{Http, Stop};
use artcraft_launcher_native::ocr_models;
use artcraft_launcher_ui_egui::{Host, LauncherUi, Page, Settings};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// Only the OCR calls are real: they read and write `dir`, and download with the launcher's client.
struct OcrBackend {
    dir: PathBuf,
}

impl Backend for OcrBackend {
    fn ocr_folder(&self) -> Result<Folder, String> {
        let packs = ocr_models::list(&self.dir)?
            .into_iter()
            .map(|f| FolderPack {
                folder: f.folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                manifest: f.manifest,
                problem: f.problem,
                size: f.size,
            })
            .collect();
        Ok(Folder { dir: self.dir.display().to_string(), packs })
    }
    fn ocr_install(&self, name: &str) -> Result<InstallReply, String> {
        let pack = *Pack::by_name(name).ok_or("not on the list")?;
        let http = Http::new()?;
        let dir = self.dir.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let stop = Stop::default();
            let _ = tx.send(ocr_models::install(&dir, &pack, |f, dest| http.download(f.url, dest, f.size, f.sha256, &stop, &mut |_| {})));
        });
        Ok(rx)
    }
    fn ocr_remove(&self, name: &str) -> Result<u64, String> {
        ocr_models::remove(&self.dir, name)
    }
    fn send(&mut self, _: Command) {}
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: true, reveal_label: "Show in File Explorer", self_update: false, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<Platform> {
        Some(Platform { os: Os::Windows, arch: artcraft_launcher_core::Arch::X64 })
    }
    fn now(&self) -> i64 {
        1_760_000_000
    }
}

struct NoHost;
impl Host for NoHost {}

fn launcher(dir: &Path, theme: artcraft_launcher_ui_egui::theme::ThemeChoice) -> Harness<'static, Option<LauncherUi>> {
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let settings = Settings { notify: false, language: "en".into(), theme, ..Settings::default() };
    let dir = dir.to_path_buf();
    Harness::builder()
        .with_context_setup(artcraft_launcher_ui_egui::framework::install_headless)
        .with_size(egui::vec2(1120.0, 1020.0))
        .allow_missing_glyphs()
        .build_ui_state(
            move |ui, state: &mut Option<LauncherUi>| {
                if state.is_none() {
                    let mut launcher = LauncherUi::new(ui.ctx(), Box::new(OcrBackend { dir: dir.clone() }), settings.clone());
                    launcher.set_page(Page::Ocr);
                    *state = Some(launcher);
                }
                if let Some(l) = state.as_mut() {
                    l.logic(&ui.ctx().clone(), &mut NoHost);
                    l.ui(ui, &mut NoHost);
                }
            },
            None,
        )
}

fn snapshot(h: &mut Harness<'_, Option<LauncherUi>>, dir: &Path, name: &str) {
    h.run_steps(12);
    let image = h.render().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    image.save(dir.join(format!("{name}.png"))).unwrap();
}

/// Runs frames until `label` shows, for at most `limit`.
fn wait_for(h: &mut Harness<'_, Option<LauncherUi>>, label: &str, limit: Duration) {
    let start = Instant::now();
    while h.query_by_label_contains(label).is_none() {
        assert!(start.elapsed() < limit, "{label:?} never showed");
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn screenshots() {
    let Some(shots) = std::env::var_os("ARTCRAFT_LAUNCHER_SNAPSHOTS").map(PathBuf::from) else { return };
    let packs = std::env::var_os(artcraft_launcher_core::ocr::FOLDER_ENV).map(PathBuf::from).filter(|p| p.is_absolute());
    let Some(packs) = packs else { panic!("set CRAFT_OCR_MODELS to a missing or empty folder") };
    let empty = std::fs::read_dir(&packs).map_or_else(|e| e.kind() == std::io::ErrorKind::NotFound, |mut entries| entries.next().is_none());
    assert!(empty, "CRAFT_OCR_MODELS ({}) must be missing or empty, so no pack another app uses is touched", packs.display());
    let ocrs = Pack::by_name("ocrs-latin").unwrap();
    let french = Pack::by_name("tesseract-fra").unwrap();
    let mut h = launcher(&packs, artcraft_launcher_ui_egui::theme::ThemeChoice::Light);
    h.run_steps(6);
    snapshot(&mut h, &shots, "ocr-1-nothing-installed");

    h.get_by_label(&format!("Install {}", ocrs.label)).click();
    h.get_by_label(&format!("Install {}", french.label)).click();
    h.run_steps(4);
    snapshot(&mut h, &shots, "ocr-2-installing");
    wait_for(&mut h, &format!("Installed {}.", ocrs.label), Duration::from_secs(300));
    wait_for(&mut h, &format!("Remove {}", french.label), Duration::from_secs(300));
    snapshot(&mut h, &shots, "ocr-3-installed");

    h.get_by_label(&format!("Remove {}", french.label)).click();
    h.run_steps(4);
    snapshot(&mut h, &shots, "ocr-4-confirm-remove");
    h.get_by_label(&format!("Remove for every app {}", french.label)).click();
    wait_for(&mut h, &format!("Install {}", french.label), Duration::from_secs(10));
    snapshot(&mut h, &shots, "ocr-5-removed");

    let mut dark = launcher(&packs, artcraft_launcher_ui_egui::theme::ThemeChoice::Dark);
    dark.run_steps(6);
    snapshot(&mut dark, &shots, "ocr-6-dark");
    // The built-in engine's pack stays installed for PdfCraft to find.
    let found = ocr_models::list(&packs).unwrap();
    assert!(found.iter().any(|f| f.manifest.as_ref().is_ok_and(|m| ocrs.state(Some(m)) == artcraft_launcher_core::ocr::PackState::Installed)));
}
