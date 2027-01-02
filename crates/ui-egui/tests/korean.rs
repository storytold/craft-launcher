//! The Korean UI, in its own test binary: the UI language is process-wide, so it can't share one
//! with the English UI tests. Korean is drawn with the system's Korean font; where there is
//! none (CI, minimal Linux installs), the UI stays in English and says why.
//! `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots (run with `-- --test-threads=1`).

mod locale_fixture;
mod locale_snapshot;
mod locale_switch;

use artcraft_launcher_core::protocol::Command;
use artcraft_launcher_ui_egui::Settings;
use artcraft_launcher_ui_egui::settings::ViewMode;
use egui_kittest::kittest::Queryable;
use locale_snapshot::snapshot;
use locale_switch::harness_language;

#[test]
fn korean_switches_persists_and_keeps_install_actions() {
    use artcraft_launcher_ui_egui::i18n::Lang;
    let (mut h, sent) = harness_language(ViewMode::Grid, egui::Theme::Dark, true, "en");
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(3);
    h.get_by_value("English").click();
    h.run_steps(2);
    h.get_by_label("Korean").click_accesskit();
    h.run_steps(3);
    if !artcraft_launcher_ui_egui::theme::cjk_font_available(Lang::KO) {
        assert_eq!(h.state().as_ref().unwrap().settings.language, "ko");
        h.get_by_label_contains("No font for this language was found");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Updates").click();
        h.run_steps(3);
        h.get_by_label("Check for updates");
        return;
    }
    h.get_by_value("Korean (한국어)");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "업데이트").click();
    h.run_steps(3);
    h.get_by_label("업데이트 확인");
    snapshot(&mut h, "settings-ko-dark");
    let settings = h.state().as_ref().unwrap().settings.clone();
    assert_eq!(settings.language, "ko");
    let saved = serde_json::to_string(&settings).unwrap();
    let restored: Settings = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored.language, "ko");
    h.get_by_label("완료").click_accesskit();
    h.run_steps(3);
    h.get_by_label("이미지 편집");
    h.get_by_label("0.5.0 업데이트");
    snapshot(&mut h, "grid-ko-dark");
    h.get_by_label("모두 업데이트(2)").click();
    h.run_steps(2);
    let installs: Vec<_> = sent
        .borrow()
        .iter()
        .flat_map(|c| match c {
            Command::Install { app } => std::slice::from_ref(app),
            Command::InstallAll { apps } => apps.as_slice(),
            _ => &[],
        })
        .cloned()
        .collect();
    assert_eq!(installs, ["photocraft", "effectcraft"]);
    let (mut table, _) = harness_language(ViewMode::Table, egui::Theme::Light, true, &restored.language);
    table.run_steps(6);
    table.get_by_label("버전");
    table.get_by_label("PhotoCraft 상세 정보").click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains("2026년 10월").count() >= 1);
    snapshot(&mut table, "table-ko-light");
    let (mut web, _) = harness_language(ViewMode::Grid, egui::Theme::Dark, false, &restored.language);
    web.run_steps(6);
    assert!(web.query_all_by_label("macOS용 다운로드").count() >= 3);
}
