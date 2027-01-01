//! The Vietnamese UI, in its own test binary: the UI language is process-wide, so it can't share one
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
    locale_fixture::harness(view, egui::Theme::Dark, "vi", fixture, Vec::new()).0
}

// One test: the UI language is process-wide.
#[test]
fn vietnamese_ui_translates_labels_dates_and_messages() {
    let mut h = harness(ViewMode::Grid);
    h.run_steps(8);
    snapshot(&mut h, "grid-vi-dark");
    // Product names stay in English.
    assert!(h.query_by_label("Launcher").is_none());
    assert_eq!(h.query_all_by_label("Ứng dụng").count(), 1);
    h.get_by_label("Chỉnh sửa ảnh");
    h.get_by_label("Cập nhật lên 0.5.0");
    h.get_by_label_contains("Đang kiểm tra mã kiểm…");
    h.get_by_label_contains("Đã kiểm tra 3 phút trước · qua ArtCraft API");
    h.get_by_label("Đã cập nhật LightCraft lên 0.5.0");

    let mut table = harness(ViewMode::Table);
    table.run_steps(8);
    snapshot(&mut table, "table-vi-dark");
    table.get_by_label("Phiên bản");
    table.get_by_label("Chi tiết PhotoCraft").click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains("Thg 8, 2026").count() >= 1);
    check_settings_layout();
}

/// Checks the in-page Settings route after resizing it while open, including Linux's extra controls.
fn check_settings_layout() {
    let mut h = harness_on(ViewMode::Grid, Os::Linux);
    h.run_steps(8);
    h.get_by_label("Tùy chọn").click();
    h.run_steps(8);
    for (width, height) in [(1180.0, 900.0), (720.0, 500.0), (480.0, 500.0), (1180.0, 900.0)] {
        h.set_size(egui::vec2(width, height));
        h.run_steps(8);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
        assert_eq!(h.query_all_by_role(egui::accesskit::Role::Dialog).count(), 0, "Settings must stay in-page");
        let done = h.get_by_label("Xong").rect();
        assert!(screen.contains_rect(done), "{width}x{height}: Done is clipped: {done:?}");
        let title = h.get_all_by_label("Tùy chọn").last().unwrap().rect();
        assert!(screen.contains_rect(title), "{width}x{height}: title is clipped: {title:?}");

        // General now has the language and community controls; the old row of social links
        // is no longer part of Settings. Check the current Discord action remains reachable.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Chung").scroll_to_me();
        h.run_steps(8);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Chung").click();
        h.run_steps(8);
        h.get_by_label("Mở Discord").scroll_to_me();
        h.run_steps(8);
        let discord = h.get_by_label("Mở Discord").rect();
        assert!(screen.contains_rect(discord), "community action must be reachable by scrolling");
        assert!(discord.top() >= done.bottom(), "community action must be below the fixed header");
        h.get_by_label("Thoát ArtCraft Launcher").scroll_to_me();
        h.run_steps(8);
        let quit = h.get_by_label("Thoát ArtCraft Launcher").rect();
        assert!(screen.contains_rect(quit), "{width}x{height}: Quit is clipped: {quit:?}");
        assert!(!done.intersects(quit));
        snapshot(&mut h, &format!("settings-vi-{width}x{height}-bottom"));

        h.get_by_label("Ngôn ngữ").scroll_to_me();
        h.run_steps(8);
        let language = h.get_by_label("Ngôn ngữ").rect();
        assert!(screen.contains_rect(language), "the top of settings must remain reachable");

        // Mode moved to Appearance > Display. Display is not in this partial Vietnamese
        // catalog yet, so the actual visible label falls back to English.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Giao diện").scroll_to_me();
        h.run_steps(8);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Giao diện").click();
        h.run_steps(8);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Display").scroll_to_me();
        h.run_steps(8);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Display").click();
        h.run_steps(8);
        h.get_by_label("Theo hệ thống").scroll_to_me();
        h.run_steps(8);
        let theme = h.get_by_label("Theo hệ thống").rect();
        assert!(screen.contains_rect(theme), "appearance controls must remain reachable");
        assert!(theme.top() >= done.bottom(), "appearance controls must be below the fixed header");
        snapshot(&mut h, &format!("settings-vi-{width}x{height}-top"));
    }
    h.get_by_label("Xong").click();
    h.run_steps(4);
    assert!(h.query_by_label("Xong").is_none(), "Done must still leave the resized Settings page");
}
