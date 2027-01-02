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
    // Opening Settings doesn't load the (large) Korean font: the picker names it in English.
    assert!(!artcraft_launcher_ui_egui::theme::cjk_font_loaded(Lang::KO));
    // The list is long enough to scroll, so the Korean option may be out of view: click it through
    // accesskit, which reaches widgets that aren't visible.
    h.get_by_label("Korean").click_accesskit();
    h.run_steps(3);
    if !artcraft_launcher_ui_egui::theme::cjk_font_available(Lang::KO) {
        // No font for Korean: choosing it keeps the UI in English, and Settings says why.
        assert_eq!(h.state().as_ref().unwrap().settings.language, "ko");
        h.get_by_label_contains("No font for this language was found");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Updates").click();
        h.run_steps(3);
        h.get_by_label("Check for updates");
        snapshot(&mut h, "settings-ko-no-font");
        return;
    }
    // Choosing it loaded the font: now the picker shows both names.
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
    h.get_by_label("완료").click();
    h.run_steps(3);
    h.get_by_label("이미지 편집");
    h.get_by_label("0.5.0 버전으로 업데이트");
    // The launcher itself stays out of the app grid.
    assert!(h.query_by_label("Launcher").is_none());
    snapshot(&mut h, "grid-ko-dark");
    h.get_by_label("모두 업데이트(2개)").click();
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
    table.get_by_label("버전");
    table.get_by_label("PhotoCraft 상세 정보").click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains("년 10월").count() >= 1);
    table.get_by_label("쓰던 방식 그대로 편집할 수 있는 이미지 편집기입니다.");
    table.get_by_label("GPU 기반 네이티브 캔버스");
    snapshot(&mut table, "table-ko-light");
    let (mut web, _) = harness_language(ViewMode::Grid, egui::Theme::Dark, false, &restored.language);
    web.run_steps(6);
    assert!(web.query_all_by_label("macOS용 다운로드").count() >= 3);
}
