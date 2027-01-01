//! The Ukrainian UI, in its own test binary: the UI language is process-wide, so it can't share one
//! with the English UI tests. `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots (run with
//! `-- --test-threads=1`, see `ui.rs`).

mod locale_fixture;
mod locale_snapshot;

use artcraft_launcher_ui_egui::settings::ViewMode;
use egui_kittest::kittest::Queryable;
use locale_snapshot::snapshot;

fn harness(view: ViewMode) -> locale_fixture::LocaleHarness {
    let fixture = locale_fixture::Fixture::default();
    locale_fixture::harness(view, egui::Theme::Dark, "uk", fixture, Vec::new()).0
}

#[test]
fn ukrainian_ui_translates_labels_dates_and_messages() {
    let mut h = harness(ViewMode::Grid);
    h.run_steps(8);
    snapshot(&mut h, "grid-uk-dark");
    // Product names stay in English.
    assert!(h.query_by_label("Launcher").is_none());
    assert!(h.query_all_by_label("ArtCraft").count() >= 1);
    h.get_by_label("Редагування зображень");
    h.get_by_label("Оновити до 0.5.0");
    h.get_by_label_contains("Перевірка контрольної суми…");
    h.get_by_label("Застосунок LightCraft оновлено до 0.5.0");

    let mut table = harness(ViewMode::Table);
    table.run_steps(8);
    snapshot(&mut table, "table-uk-dark");
    table.get_by_label("Версія");
    table.get_by_label("PhotoCraft: подробиці").click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains("серп. 2026").count() >= 1);
}
