//! The Simplified Chinese UI, in its own test binary: the UI language is process-wide, so it can't
//! share one with the English UI tests. Chinese is drawn with the system's Chinese font; where
//! there is none (CI, minimal Linux installs), the UI must stay in English and say why.
//! `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots (run with `-- --test-threads=1`).

mod locale_fixture;
mod locale_snapshot;

use artcraft_launcher_core::protocol::Command;
use artcraft_launcher_ui_egui::Settings;
use artcraft_launcher_ui_egui::settings::ViewMode;
use egui_kittest::kittest::{NodeT, Queryable};
use locale_snapshot::snapshot;

fn harness_language(view: ViewMode, theme: egui::Theme, manage: bool, language: &str) -> (locale_fixture::LocaleHarness, locale_fixture::Sent) {
    let fixture = locale_fixture::Fixture { manage, rich: true, ..Default::default() };
    locale_fixture::harness(view, theme, language, fixture, Vec::new())
}

#[test]
fn simplified_chinese_switches_persists_and_keeps_install_actions() {
    let (mut h, sent) = harness_language(ViewMode::Grid, egui::Theme::Dark, true, "en");
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(3);
    h.get_by_value("English").click();
    h.run_steps(2);
    // Opening Settings doesn't load the (large) Chinese font: the picker names it in English.
    assert!(!artcraft_launcher_ui_egui::theme::cjk_font_loaded(artcraft_launcher_ui_egui::i18n::Lang::ZH_CN));
    // The native-name sort puts Chinese last, below the popup's scroll viewport. Scroll the
    // actual popup with a wheel over its visible first row before the physical pointer click.
    let before_scroll = h.get_by_label("Simplified Chinese").rect();
    let first_row = h.get_by_label("Automatic").rect();
    let popup_bottom = first_row.top() + h.ctx.global_style().spacing.combo_height;
    if std::env::var_os("ARTCRAFT_LAUNCHER_CHINESE_SCROLL_DIAGNOSTICS").is_some() {
        let node = h.get_by_label("Simplified Chinese");
        eprintln!("ScrollIntoView target {:?}: {node:?}", node.accesskit_node().locate());
        node.scroll_to_me();
        h.step();
        eprintln!("after action: rect {:?}, remaining input {:?}", h.get_by_label("Simplified Chinese").rect(), h.ctx.input(|i| i.events.clone()));
        h.step();
        eprintln!("after following pass: rect {:?}", h.get_by_label("Simplified Chinese").rect());
    }
    h.event(egui::Event::PointerMoved(first_row.center()));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -600.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(60);
    let after_scroll = h.get_by_label("Simplified Chinese").rect();
    assert!(after_scroll.center().y < before_scroll.center().y, "the last option must scroll into view: {before_scroll:?} -> {after_scroll:?}");
    assert!(
        (first_row.top()..=popup_bottom).contains(&after_scroll.center().y),
        "the physical click must be inside the popup viewport: {after_scroll:?}, top {}, bottom {popup_bottom}",
        first_row.top()
    );
    assert_eq!(h.state().as_ref().unwrap().settings.language, "en", "scrolling must not select a language");
    h.get_by_label("Simplified Chinese").click();
    h.run_steps(3);
    if !artcraft_launcher_ui_egui::theme::cjk_font_available(artcraft_launcher_ui_egui::i18n::Lang::ZH_CN) {
        // No Chinese font: choosing it keeps the UI in English, and Settings says why.
        assert_eq!(h.state().as_ref().unwrap().settings.language, "zh-CN");
        h.get_by_label_contains("No font for this language was found");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Updates").click();
        h.run_steps(3);
        h.get_by_label("Check for updates");
        snapshot(&mut h, "settings-zh-CN-no-font");
        return;
    }
    // Choosing it loaded the font: now the picker shows both names.
    h.get_by_value("Simplified Chinese (简体中文)");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "更新").click();
    h.run_steps(3);
    h.get_by_label("检查更新");
    snapshot(&mut h, "settings-zh-CN-dark");
    let settings = h.state().as_ref().unwrap().settings.clone();
    assert_eq!(settings.language, "zh-CN");
    let saved = serde_json::to_string(&settings).unwrap();
    let restored: Settings = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored.language, "zh-CN");
    h.get_by_label("完成").click();
    h.run_steps(3);
    h.get_by_label("图像编辑");
    h.get_by_label("更新至 0.5.0");
    // Product names stay in English.
    assert!(h.query_by_label("Launcher").is_none());
    snapshot(&mut h, "grid-zh-CN-dark");
    h.get_by_label("全部更新（2）").click();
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
    table.get_by_label("版本");
    table.get_by_label("PhotoCraft 详情").click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains("年10月").count() >= 1);
    snapshot(&mut table, "table-zh-CN-light");
    let (mut web, _) = harness_language(ViewMode::Grid, egui::Theme::Dark, false, &restored.language);
    web.run_steps(6);
    assert!(web.query_all_by_label("下载 macOS 版").count() >= 3);
}
