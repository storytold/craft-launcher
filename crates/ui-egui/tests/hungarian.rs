//! The Hungarian UI, in its own test binary: the UI language is process-wide, so it can't share one
//! with the English UI tests. `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots (run with
//! `-- --test-threads=1`, see `ui.rs`).

mod locale_fixture;
mod locale_smoke;
mod locale_snapshot;

use egui_kittest::kittest::Queryable;
use locale_smoke::GridTableLabels;
use locale_snapshot::snapshot;

#[test]
fn hungarian_ui_translates_labels_dates_and_messages() {
    locale_smoke::grid_and_table(
        GridTableLabels {
            language: "hu",
            tagline: "Képszerkesztés",
            update: "Frissítés: 0.5.0",
            checksum: "Ellenőrzőösszeg ellenőrzése…",
            check_time: None,
            status: "LightCraft frissítve. Verzió: 0.5.0",
            version: "Verzió",
            detail: "PhotoCraft – részletek",
            date: "2026. aug.",
        },
        |h| assert!(h.query_all_by_label("ArtCraft").count() >= 1),
    );
    locale_smoke::settings_layout(
        "hu",
        "Beállítások",
        "Kész",
        |_| {},
        |h, screen, done, width, height| {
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
            snapshot(h, &format!("settings-hu-{width}x{height}-bottom"));
            h.get_by_label("Nyelv").scroll_to_me();
            h.run_steps(8);
            let language = h.get_by_label("Nyelv").rect();
            assert!(screen.contains_rect(language), "the top of settings must remain reachable");
            snapshot(h, &format!("settings-hu-{width}x{height}-top"));
        },
        "Done must still close the resized settings page",
    );
}
