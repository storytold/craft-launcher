//! The Georgian UI, in its own test binary: the UI language is process-wide, so it can't share one
//! with the English UI tests. Georgian is drawn with the system's Georgian font; where there is
//! none (minimal Linux installs), the UI stays in English and says why.
//! `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots (run with `-- --test-threads=1`).

mod locale_fixture;
mod locale_snapshot;

use artcraft_launcher_core::protocol::Command;
use artcraft_launcher_ui_egui::Settings;
use artcraft_launcher_ui_egui::settings::ViewMode;
use egui_kittest::kittest::Queryable;
use locale_snapshot::snapshot;

fn harness_language(view: ViewMode, theme: egui::Theme, manage: bool, language: &str) -> (locale_fixture::LocaleHarness, locale_fixture::Sent) {
    let fixture = locale_fixture::Fixture { manage, rich: true, ..Default::default() };
    locale_fixture::harness(view, theme, language, fixture, Vec::new())
}

#[test]
fn georgian_switches_persists_and_keeps_install_actions() {
    use artcraft_launcher_ui_egui::i18n::Lang;
    let (mut h, sent) = harness_language(ViewMode::Grid, egui::Theme::Dark, true, "en");
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(3);
    h.get_by_value("English").click();
    h.run_steps(2);
    // Opening Settings doesn't load the Georgian font: the picker names it in English.
    assert!(!artcraft_launcher_ui_egui::theme::cjk_font_loaded(Lang::KA));
    // The list is long enough to scroll, so the option may be out of view: click it through
    // accesskit, which reaches widgets that aren't visible.
    h.get_by_label("Georgian").click_accesskit();
    h.run_steps(3);
    if !artcraft_launcher_ui_egui::theme::cjk_font_available(Lang::KA) {
        // No font for Georgian: choosing it keeps the UI in English, and Settings says why.
        assert_eq!(h.state().as_ref().unwrap().settings.language, "ka");
        h.get_by_label_contains("No font for this language was found");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Updates").click();
        h.run_steps(3);
        h.get_by_label("Check for updates");
        snapshot(&mut h, "settings-ka-no-font");
        return;
    }
    // Choosing it loaded the font: now the picker shows both names.
    h.get_by_value("Georgian (ქართული)");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "განახლებები").click();
    h.run_steps(3);
    h.get_by_label("განახლებების შემოწმება");
    snapshot(&mut h, "settings-ka-dark");
    let settings = h.state().as_ref().unwrap().settings.clone();
    assert_eq!(settings.language, "ka");
    let saved = serde_json::to_string(&settings).unwrap();
    let restored: Settings = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored.language, "ka");
    // The font switch re-lays out the sheet for a frame or two: click Done through accesskit, which
    // doesn't depend on where the button was last drawn.
    h.get_by_label("მზადაა").click_accesskit();
    h.run_steps(3);
    h.get_by_label("გამოსახულებების რედაქტირება");
    h.get_by_label("განახლება ვერსიამდე 0.5.0");
    // Product names stay in English.
    assert!(h.query_by_label("Launcher").is_none());
    snapshot(&mut h, "grid-ka-dark");
    h.get_by_label("ყველას განახლება (2)").click();
    h.run_steps(2);
    // One InstallAll where updates are batched (always on Linux), else one Install per app.
    let installs: Vec<_> = sent
        .borrow()
        .iter()
        .flat_map(|c| match c {
            Command::Install { app } => vec![app.clone()],
            Command::InstallAll { apps } => apps.clone(),
            _ => vec![],
        })
        .collect();
    assert_eq!(installs, ["photocraft", "effectcraft"]);

    let (mut table, _) = harness_language(ViewMode::Table, egui::Theme::Light, true, &restored.language);
    table.run_steps(6);
    table.get_by_label("ვერსია");
    table.get_by_label("PhotoCraft-ის დეტალები").click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains("ოქტ, 2026").count() >= 1);
    snapshot(&mut table, "table-ka-light");
    let (mut web, _) = harness_language(ViewMode::Grid, egui::Theme::Dark, false, &restored.language);
    web.run_steps(6);
    assert!(web.query_all_by_label("ჩამოტვირთვა macOS-ისთვის").count() >= 3);
}
