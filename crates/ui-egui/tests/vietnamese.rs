//! The Vietnamese UI, in its own test binary: the UI language is process-wide, so it can't share one
//! with the English UI tests. `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots (run with
//! `-- --test-threads=1`, see `ui.rs`).

mod locale_fixture;
mod locale_smoke;
mod locale_snapshot;

use egui_kittest::kittest::Queryable;
use locale_smoke::GridTableLabels;
use locale_snapshot::snapshot;

#[test]
fn vietnamese_ui_translates_labels_dates_and_messages() {
    locale_smoke::grid_and_table(
        GridTableLabels {
            language: "vi",
            tagline: "Chỉnh sửa ảnh",
            update: "Cập nhật lên 0.5.0",
            checksum: "Đang kiểm tra mã kiểm…",
            check_time: Some("Đã kiểm tra 3 phút trước · qua ArtCraft API"),
            status: "Đã cập nhật LightCraft lên 0.5.0",
            version: "Phiên bản",
            detail: "Chi tiết PhotoCraft",
            date: "Thg 8, 2026",
        },
        |h| assert_eq!(h.query_all_by_label("Ứng dụng").count(), 1),
    );
    locale_smoke::settings_layout(
        "vi",
        "Tùy chọn",
        "Xong",
        |h| assert_eq!(h.query_all_by_role(egui::accesskit::Role::Dialog).count(), 0, "Settings must stay in-page"),
        |h, screen, done, width, height| {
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
            snapshot(h, &format!("settings-vi-{width}x{height}-bottom"));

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
            snapshot(h, &format!("settings-vi-{width}x{height}-top"));
        },
        "Done must still leave the resized Settings page",
    );
}
