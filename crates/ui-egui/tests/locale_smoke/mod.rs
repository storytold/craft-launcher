//! Shared behavior checks for the process-wide locale smoke binaries.
use artcraft_launcher_core::Os;
use artcraft_launcher_ui_egui::settings::ViewMode;
use egui_kittest::kittest::Queryable;

use super::locale_fixture::{self, Fixture, LocaleHarness};
use super::locale_snapshot::snapshot;

fn harness(language: &str, view: ViewMode, os: Os) -> LocaleHarness {
    let fixture = Fixture { os, desktop: true, ..Default::default() };
    locale_fixture::harness(view, egui::Theme::Dark, language, fixture, Vec::new()).0
}

pub struct GridTableLabels<'a> {
    pub language: &'a str,
    pub tagline: &'a str,
    pub update: &'a str,
    pub checksum: &'a str,
    pub check_time: Option<&'a str>,
    pub status: &'a str,
    pub version: &'a str,
    pub detail: &'a str,
    pub date: &'a str,
}

pub fn grid_and_table(labels: GridTableLabels<'_>, product_check: impl FnOnce(&LocaleHarness)) {
    let mut grid = harness(labels.language, ViewMode::Grid, Os::MacOs);
    grid.run_steps(8);
    snapshot(&mut grid, &format!("grid-{}-dark", labels.language));
    // Product names stay in English.
    assert!(grid.query_by_label("Launcher").is_none());
    product_check(&grid);
    grid.get_by_label(labels.tagline);
    grid.get_by_label(labels.update);
    grid.get_by_label_contains(labels.checksum);
    if let Some(check_time) = labels.check_time {
        grid.get_by_label_contains(check_time);
    }
    grid.get_by_label(labels.status);

    let mut table = harness(labels.language, ViewMode::Table, Os::MacOs);
    table.run_steps(8);
    snapshot(&mut table, &format!("table-{}-dark", labels.language));
    table.get_by_label(labels.version);
    table.get_by_label(labels.detail).click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains(labels.date).count() >= 1);
}

/// Resize the in-page Settings route and let each locale check its own control sequence.
pub fn settings_layout(
    language: &str,
    settings: &str,
    done_label: &str,
    before_done: impl Fn(&LocaleHarness),
    mut controls: impl FnMut(&mut LocaleHarness, egui::Rect, egui::Rect, f32, f32),
    close_message: &str,
) {
    let mut h = harness(language, ViewMode::Grid, Os::Linux);
    h.run_steps(8);
    h.get_by_label(settings).click();
    h.run_steps(8);
    for (width, height) in [(1180.0, 900.0), (720.0, 500.0), (480.0, 500.0), (1180.0, 900.0)] {
        h.set_size(egui::vec2(width, height));
        h.run_steps(8);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
        before_done(&h);
        let done = h.get_by_label(done_label).rect();
        assert!(screen.contains_rect(done), "{width}x{height}: Done is clipped: {done:?}");
        controls(&mut h, screen, done, width, height);
    }
    h.get_by_label(done_label).click();
    h.run_steps(4);
    assert!(h.query_by_label(done_label).is_none(), "{close_message}");
}
