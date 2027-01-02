//! The Hungarian UI, in its own test binary: the UI language is process-wide, so it can't share one
//! with the English UI tests. `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots (run with
//! `-- --test-threads=1`, see `ui.rs`).

mod locale_fixture;
mod locale_snapshot;

use artcraft_launcher_core::Os;
use artcraft_launcher_ui_egui::settings::ViewMode;
use egui_kittest::kittest::Queryable;
use locale_snapshot::snapshot;

fn harness(view: ViewMode) -> locale_fixture::LocaleHarness {
    harness_on(view, Os::MacOs)
}

fn harness_on(view: ViewMode, os: Os) -> locale_fixture::LocaleHarness {
    let fixture = locale_fixture::Fixture { os, desktop: true, ..Default::default() };
    locale_fixture::harness(view, egui::Theme::Dark, "hu", fixture, Vec::new()).0
}

#[test]
fn hungarian_ui_translates_labels_dates_and_messages() {
    let mut h = harness(ViewMode::Grid);
    h.run_steps(8);
    snapshot(&mut h, "grid-hu-dark");
    // Product names stay in English.
    assert!(h.query_by_label("Launcher").is_none());
    assert!(h.query_all_by_label("ArtCraft").count() >= 1);
    h.get_by_label("Képszerkesztés");
    h.get_by_label("Frissítés: 0.5.0");
    h.get_by_label_contains("Ellenőrzőösszeg ellenőrzése…");
    h.get_by_label("LightCraft frissítve. Verzió: 0.5.0");

    let mut table = harness(ViewMode::Table);
    table.run_steps(8);
    snapshot(&mut table, "table-hu-dark");
    table.get_by_label("Verzió");
    table.get_by_label("PhotoCraft – részletek").click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains("2026. aug.").count() >= 1);
    check_settings_layout();
}

/// Checks the categorized Settings page after resizing it while open, including Linux's extra controls.
fn check_settings_layout() {
    let mut h = harness_on(ViewMode::Grid, Os::Linux);
    h.run_steps(8);
    h.get_by_label("Beállítások").click();
    h.run_steps(8);
    for (width, height) in [(1180.0, 900.0), (720.0, 500.0), (480.0, 500.0), (1180.0, 900.0)] {
        h.set_size(egui::vec2(width, height));
        h.run_steps(8);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
        let done = h.get_by_label("Kész").rect();
        assert!(screen.contains_rect(done), "{width}x{height}: Done is clipped: {done:?}");
        // Switch to Appearance and check the mode selector stays inside the screen.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Megjelenés").click();
        h.run_steps(8);
        // The mode is on Appearance's Display page.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Display").click();
        h.run_steps(8);
        h.get_by_label("Rendszerbeállítás szerint").scroll_to_me();
        h.run_steps(8);
        let theme = h.get_by_label("Rendszerbeállítás szerint").rect();
        assert!(screen.contains_rect(theme), "{width}x{height}: appearance control clipped: {theme:?}");
        // Switch back to General and verify the Discord button and Quit stay reachable without overlap.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Általános").click();
        h.run_steps(8);
        h.get_by_label("Kilépés az ArtCraft Launcherből").scroll_to_me();
        h.run_steps(8);
        let quit = h.get_by_label("Kilépés az ArtCraft Launcherből").rect();
        assert!(screen.contains_rect(quit), "{width}x{height}: Quit is clipped: {quit:?}");
        assert!(!done.intersects(quit));
        h.get_by_label("Open Discord").scroll_to_me();
        h.run_steps(8);
        let discord = h.get_by_label("Open Discord").rect();
        assert!(screen.contains_rect(discord), "the Discord button must be reachable by scrolling");
        assert!(!quit.intersects(discord), "{width}x{height}: Quit and Discord overlap: {quit:?}, {discord:?}");
        snapshot(&mut h, &format!("settings-hu-{width}x{height}-bottom"));
        h.get_by_label("Nyelv").scroll_to_me();
        h.run_steps(8);
        let language = h.get_by_label("Nyelv").rect();
        assert!(screen.contains_rect(language), "the top of settings must remain reachable");
        snapshot(&mut h, &format!("settings-hu-{width}x{height}-top"));
    }
    h.get_by_label("Kész").click();
    h.run_steps(4);
    assert!(h.query_by_label("Kész").is_none(), "Done must still close the resized settings page");
}
