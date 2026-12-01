//! The icon pack import window with an imported pack present, in its own test binary: the pack
//! registry is process-wide, so it can't share one with tests that count the packs.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use artcraft_launcher_core::icons::{self, ImportedPack};
use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event};
use artcraft_launcher_core::{Arch, Os, Platform};
use artcraft_launcher_ui_egui::{Host, LauncherUi, Settings};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

struct Fake {
    sent: Rc<RefCell<Vec<Command>>>,
}

impl Backend for Fake {
    fn send(&mut self, command: Command) {
        self.sent.borrow_mut().push(command);
    }
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: true, reveal_label: "Show in Finder", self_update: true, desktop_shortcuts: false, import_icon_packs: true }
    }
    fn platform(&self) -> Option<Platform> {
        Some(Platform { os: Os::MacOs, arch: Arch::Arm64 })
    }
    fn now(&self) -> i64 {
        1_791_500_000
    }
}

struct NoHost;
impl Host for NoHost {}

/// The pack registry and the UI language are process-wide: tests of this binary take turns.
fn serial() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn harness() -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    icons::set_imported(vec![ImportedPack {
        id: "imported/neon".into(),
        label: "Neon".into(),
        art: vec![("photocraft".into(), Arc::from(&[][..]))],
    }]);
    let sent = Rc::new(RefCell::new(Vec::new()));
    let mut backend = Some(Fake { sent: sent.clone() });
    let mut h = egui_kittest::HarnessBuilder::default()
        .with_accessibility_check(true)
        .with_render_cursor(false)
        .with_context_setup(|ctx| {
            artcraft_launcher_ui_egui::framework::install_headless(ctx);
            artcraft_launcher_ui_egui::theme::install_fonts(ctx, None);
            egui_extras::install_image_loaders(ctx);
            artcraft_launcher_ui_egui::theme::apply(ctx, artcraft_launcher_ui_egui::theme::ThemeChoice::Dark);
        })
        .with_size(egui::vec2(1180.0, 1200.0))
        .build_ui_state(
            move |ui, state: &mut Option<LauncherUi>| {
                if let Some(backend) = backend.take() {
                    *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), Settings { notify: false, ..Default::default() }));
                }
                if let Some(launcher) = state {
                    launcher.logic(ui.ctx(), &mut NoHost);
                    launcher.ui(ui, &mut NoHost);
                }
            },
            None,
        );
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(4);
    h.get_by_label("Import icon pack…").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Import icon pack…").click();
    h.run_steps(4);
    (h, sent)
}

#[test]
fn removing_an_imported_pack_asks_first() {
    let _turn = serial();
    let (mut h, sent) = harness();
    // The pack choice lists the imported pack, and picking it loads its name for editing.
    h.get_by_role_and_label(Role::ComboBox, "Icon pack").click();
    h.run_steps(3);
    h.get_by_label("Neon").click();
    h.run_steps(3);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Pack name").value().as_deref(), Some("Neon"));
    h.get_by_label("Remove pack").click();
    h.run_steps(3);
    h.get_by_label("Remove Neon? Apps that use it go back to the default icon.");
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::RemoveIconPack { .. })), "nothing is sent before the answer");
    // Escape answers the question, it does not close the window.
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Pack name");
    assert!(h.query_by_label("Keep pack").is_none());
    h.get_by_label("Remove pack").click();
    h.run_steps(3);
    h.get_by_label("Keep pack").click();
    h.run_steps(3);
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::RemoveIconPack { .. })));
    h.get_by_label("Remove pack").click();
    h.run_steps(3);
    // The question replaces the first button, so one control reads "Remove pack".
    h.get_by_role_and_label(Role::Button, "Remove pack").click();
    h.run_steps(3);
    assert!(sent.borrow().contains(&Command::RemoveIconPack { pack: "imported/neon".into() }), "{:?}", sent.borrow());
}

#[test]
fn saving_changes_to_an_imported_pack_names_the_pack() {
    let _turn = serial();
    let (mut h, sent) = harness();
    h.get_by_role_and_label(Role::ComboBox, "Icon pack").click();
    h.run_steps(3);
    h.get_by_label("Neon").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "VectorCraft file").click();
    h.get_by_role_and_label(Role::TextInput, "VectorCraft file").type_text("\"C:/icons/v.png\"");
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    // Enter confirms the path: a path pasted with its quotes loses them.
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "VectorCraft file").value().as_deref(), Some("C:/icons/v.png"));
    h.get_by_label("Import").click();
    h.run_steps(3);
    assert!(sent.borrow().contains(&Command::ImportIconPack {
        pack: Some("imported/neon".into()),
        label: "Neon".into(),
        files: vec![("vectorcraft".into(), "C:/icons/v.png".into())],
    }));
}

/// The window against a real backend, not a fake that records commands: what the window sends
/// is what the backend must accept.
mod real_backend {
    use super::*;
    use artcraft_launcher_native::backend::test_support::icon_pack_backend;

    fn rig(root: &std::path::Path) -> Harness<'static, Option<LauncherUi>> {
        artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
        icons::set_imported(Vec::new());
        let mut backend = Some(icon_pack_backend(root));
        egui_kittest::HarnessBuilder::default()
            .with_accessibility_check(true)
            .with_render_cursor(false)
            .with_context_setup(|ctx| {
                artcraft_launcher_ui_egui::framework::install_headless(ctx);
                artcraft_launcher_ui_egui::theme::install_fonts(ctx, None);
                egui_extras::install_image_loaders(ctx);
                artcraft_launcher_ui_egui::theme::apply(ctx, artcraft_launcher_ui_egui::theme::ThemeChoice::Dark);
            })
            .with_size(egui::vec2(1180.0, 1200.0))
            .build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    if let Some(backend) = backend.take() {
                        *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), Settings { notify: false, ..Default::default() }));
                    }
                    if let Some(launcher) = state {
                        launcher.logic(ui.ctx(), &mut NoHost);
                        launcher.ui(ui, &mut NoHost);
                    }
                },
                None,
            )
    }

    /// Types `text` into a field, again when the first try does not stick.
    fn type_into(h: &mut Harness<'static, Option<LauncherUi>>, label: &str, text: &str) {
        for _ in 0..5 {
            h.get_by_role_and_label(Role::TextInput, label).scroll_to_me();
            h.run_steps(2);
            h.get_by_role_and_label(Role::TextInput, label).click();
            h.run_steps(2);
            h.get_by_role_and_label(Role::TextInput, label).type_text(text);
            h.run_steps(2);
            if h.get_by_role_and_label(Role::TextInput, label).value().as_deref() == Some(text) {
                return;
            }
        }
    }

    fn has_file(dir: &std::path::Path, name: &str) -> bool {
        std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| e.file_name() == name || (e.path().is_dir() && has_file(&e.path(), name)))
    }

    #[test]
    fn what_the_window_sends_is_what_the_backend_accepts() {
        let _turn = serial();
        let base = std::env::temp_dir().join(format!("artcraft-icon-import-contract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, src) = (base.join("root"), base.join("src"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        let picture = src.join("art.png");
        image::RgbaImage::from_pixel(256, 256, image::Rgba([200, 40, 60, 255])).save(&picture).unwrap();
        let path = picture.to_string_lossy().replace('\\', "/");

        let mut h = rig(&root);
        h.run_steps(6);
        h.get_by_label("Settings").click();
        h.run_steps(4);
        h.get_by_label("Import icon pack…").scroll_to_me();
        h.run_steps(3);
        h.get_by_label("Import icon pack…").click();
        h.run_steps(4);
        type_into(&mut h, "Pack name", "Contract probe");
        type_into(&mut h, "PhotoCraft file", &path);
        h.get_by_label("Import").click();

        let deadline = Instant::now() + Duration::from_secs(10);
        while h.query_by_role_and_label(Role::TextInput, "Pack name").is_some() && Instant::now() < deadline {
            h.run_steps(2);
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(h.query_by_role_and_label(Role::TextInput, "Pack name").is_none(), "the window closes once the backend saved the pack");
        assert!(has_file(&root, "photocraft.png"), "the pack's picture is on disk");
        assert!(icons::packs().iter().any(|p| p.imported && &*p.label == "Contract probe"), "the registry lists the pack");
        // Back on Settings: the App icons picker offers the new pack.
        h.run_steps(3);
        h.get_by_label("Contract probe");
        drop(h);
        let _ = std::fs::remove_dir_all(&base);
    }
}
