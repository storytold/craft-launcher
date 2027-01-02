//! The French UI, in its own test binary: the UI language is process-wide, so it can't share one
//! with the English UI tests. `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots (run with
//! `-- --test-threads=1`, see `ui.rs`).

mod locale_fixture;
mod locale_snapshot;

use artcraft_launcher_ui_egui::settings::ViewMode;
use egui_kittest::kittest::Queryable;
use locale_snapshot::snapshot;

fn harness(view: ViewMode) -> locale_fixture::LocaleHarness {
    let fixture = locale_fixture::Fixture::default();
    locale_fixture::harness(view, egui::Theme::Dark, "fr", fixture, Vec::new()).0
}

#[test]
fn french_ui_translates_labels_dates_and_messages() {
    let mut h = harness(ViewMode::Grid);
    h.run_steps(8);
    snapshot(&mut h, "grid-fr-dark");
    // Product names stay in English.
    assert!(h.query_by_label("Launcher").is_none());
    assert!(h.query_all_by_label("ArtCraft").count() >= 1);
    h.get_by_label("Retouche d'images");
    h.get_by_label("Mettre à jour vers 0.5.0");
    h.get_by_label_contains("Vérification de la somme de contrôle…");
    h.get_by_label("LightCraft mis à jour vers 0.5.0");

    let mut table = harness(ViewMode::Table);
    table.run_steps(8);
    snapshot(&mut table, "table-fr-dark");
    table.get_by_label("Version");
    table.get_by_label("Détails de PhotoCraft").click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains("août 2026").count() >= 1);

    // The wide toolbar's update button is named by the caption it shows, then the count.
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(4);
    h.get_by_label("Tout mettre à jour (1)");
}
