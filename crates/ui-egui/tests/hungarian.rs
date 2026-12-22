//! The Hungarian UI, in its own test binary: the UI language is process-wide, so it can't share one
//! with the English UI tests. `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots (run with
//! `-- --test-threads=1`, see `ui.rs`).

use std::cell::Cell;
use std::rc::Rc;

use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event, JobPhase, LatestRelease, Origin, Source};
use artcraft_launcher_core::release::{Asset, Release};
use artcraft_launcher_core::status::InstallSource;
use artcraft_launcher_core::{Arch, Installed, Os, Platform, SUITE, version};
use artcraft_launcher_ui_egui::settings::{IconSize, ViewMode};
use artcraft_launcher_ui_egui::{Host, LauncherUi, Settings};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

const NOW: i64 = 1_791_500_000;

struct Fake {
    events: Vec<Event>,
    clock: Rc<Cell<i64>>,
    os: Os,
}

impl Backend for Fake {
    fn send(&mut self, _command: Command) {}
    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: true, reveal_label: "Show in Finder", self_update: true, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<Platform> {
        Some(Platform { os: self.os, arch: Arch::Arm64 })
    }
    fn now(&self) -> i64 {
        self.clock.get()
    }
}

struct DesktopHost;
impl Host for DesktopHost {
    fn has_tray(&self) -> bool {
        true
    }
    fn login_item(&self) -> Option<bool> {
        Some(false)
    }
}

fn release(id: &str, v: &str, at: i64) -> Release {
    let name = format!("{id}-{v}-macos-universal.dmg");
    Release {
        tag: format!("v{v}"),
        version: version::parse(v),
        name: format!("v{v}"),
        published_at: Some(at),
        html_url: format!("https://github.com/storytold/{id}/releases/tag/v{v}"),
        notes: String::new(),
        prerelease: false,
        assets: vec![Asset {
            name: name.clone(),
            size: 150 << 20,
            url: format!("https://github.com/storytold/{id}/releases/download/v{v}/{name}"),
            sha256: None,
        }],
    }
}

fn events() -> Vec<Event> {
    let mut ev = Vec::new();
    for (i, app) in SUITE.iter().enumerate() {
        let latest = LatestRelease::Found(release(app.id, "0.5.0", NOW - 40 * 86_400 - i as i64 * 600));
        ev.push(Event::Latest { app: app.id.into(), latest, from: Origin::ArtCraftApi });
        let installed = matches!(app.id, "photocraft" | "lightcraft").then(|| Installed {
            version: version::parse(if app.id == "photocraft" { "0.4.1" } else { "0.5.0" }),
            source: InstallSource::MacApp,
            location: format!("/Applications/{}.app", app.name),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        });
        ev.push(Event::Detected { app: app.id.into(), installed });
    }
    ev.push(Event::Progress { app: "filmcraft".into(), phase: JobPhase::Verifying });
    ev.push(Event::CheckFinished { at: NOW - 180, source: Source::Feed, rate_limited_until: None });
    // A backend message, translated through its `@msg` template where it's shown.
    ev.push(Event::JobFinished { app: "lightcraft".into(), result: Ok("LightCraft updated to 0.5.0".into()) });
    ev
}

fn harness(view: ViewMode) -> Harness<'static, Option<LauncherUi>> {
    harness_on(view, Os::MacOs)
}

fn harness_on(view: ViewMode, os: Os) -> Harness<'static, Option<LauncherUi>> {
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let mut backend = Some(Fake { events: events(), clock: Rc::new(Cell::new(NOW)), os });
    let settings =
        Settings { view, notify: false, language: "hu".into(), theme: artcraft_launcher_ui_egui::theme::ThemeChoice::Dark, ..Settings::default() };
    Harness::builder()
        .with_context_setup(artcraft_launcher_ui_egui::framework::install_headless)
        .with_size(egui::vec2(1180.0, 900.0))
        .with_theme(egui::Theme::Dark)
        .build_ui_state(
            move |ui, state: &mut Option<LauncherUi>| {
                if state.is_none()
                    && let Some(b) = backend.take()
                {
                    *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), settings.clone()));
                }
                if let Some(l) = state.as_mut() {
                    l.logic(&ui.ctx().clone(), &mut DesktopHost);
                    l.ui(ui, &mut DesktopHost);
                }
            },
            None,
        )
}

fn snapshot(h: &mut Harness<'_, Option<LauncherUi>>, name: &str) {
    let Some(dir) = std::env::var_os("ARTCRAFT_LAUNCHER_SNAPSHOTS") else { return };
    let img = h.render().unwrap();
    img.save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
}

// One test: the UI language is process-wide.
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
    check_the_version_beside_a_maker_name();
}

/// #2013: on a narrow card the version keeps clear of the maker's name, however long both are.
fn check_the_version_beside_a_maker_name() {
    for icon_size in [IconSize::Small, IconSize::Medium, IconSize::Large] {
        let mut h = harness(ViewMode::Grid);
        h.run_steps(2);
        h.state_mut().as_mut().unwrap().settings.icon_size = icon_size;
        for width in (720..=1240).step_by(40) {
            // Tall enough for every card.
            h.set_size(egui::vec2(width as f32, 6000.0));
            h.run_steps(4);
            let of = |text: &str| h.query_all_by_label_contains(text).map(|n| n.rect().shrink(0.5)).collect::<Vec<_>>();
            let (makers, versions) = (of("Készítette: "), of(" · 0."));
            assert!(makers.len() > 20 && versions.len() > 20, "{} names, {} versions", makers.len(), versions.len());
            for maker in makers {
                let over = versions.iter().find(|version| version.intersects(maker));
                assert!(over.is_none(), "{icon_size:?} icons, window {width} wide: {over:?} is over {maker:?}");
            }
        }
    }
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
