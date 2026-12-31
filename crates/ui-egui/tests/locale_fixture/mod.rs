//! Shared fixture for the separate, process-wide locale UI test binaries.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event, JobPhase, LatestRelease, Origin, PausedDownload, Source};
use artcraft_launcher_core::release::{Asset, Release};
use artcraft_launcher_core::status::InstallSource;
use artcraft_launcher_core::{Arch, Installed, Os, PackageKind, Platform, SUITE, version};
use artcraft_launcher_ui_egui::settings::ViewMode;
use artcraft_launcher_ui_egui::{Host, LauncherUi, Settings};
use egui_kittest::Harness;

const NOW: i64 = 1_791_500_000;

pub type LocaleHarness = Harness<'static, Option<LauncherUi>>;
pub type Sent = Rc<RefCell<Vec<Command>>>;

/// The different existing test fixtures: a small catalog verifying translated status messages,
/// or the richer mixed catalog for switching languages and verifying install actions.
#[derive(Clone, Copy)]
pub struct Fixture {
    pub os: Os,
    pub manage: bool,
    pub desktop: bool,
    pub rich: bool,
    pub sized_download: bool,
}

impl Default for Fixture {
    fn default() -> Self {
        Self { os: Os::MacOs, manage: true, desktop: false, rich: false, sized_download: false }
    }
}

impl Fixture {
    fn windows(self) -> bool {
        self.os == Os::Windows
    }
}

struct Fake {
    events: Vec<Event>,
    sent: Sent,
    fixture: Fixture,
    clock: Rc<Cell<i64>>,
}

impl Backend for Fake {
    fn send(&mut self, command: Command) {
        if self.fixture.rich {
            self.sent.borrow_mut().push(command);
        }
    }
    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            manage_apps: self.fixture.manage,
            reveal_label: if self.fixture.windows() { "Show in Explorer" } else { "Show in Finder" },
            self_update: self.fixture.manage,
            desktop_shortcuts: false,
        }
    }
    fn platform(&self) -> Option<Platform> {
        Some(Platform { os: self.fixture.os, arch: if self.fixture.windows() { Arch::X64 } else { Arch::Arm64 } })
    }
    fn now(&self) -> i64 {
        self.clock.get()
    }
    fn download_size(&self, _app: &str) -> Option<(PackageKind, u64)> {
        self.fixture.sized_download.then_some((PackageKind::Dmg, 150 << 20))
    }
}

struct FixtureHost(bool);
impl Host for FixtureHost {
    fn has_tray(&self) -> bool {
        self.0
    }
    fn login_item(&self) -> Option<bool> {
        self.0.then_some(false)
    }
}

fn release(id: &str, v: &str, at: i64, fixture: Fixture) -> Release {
    let suffix = if fixture.windows() { "windows-x64.msi" } else { "macos-universal.dmg" };
    let name = format!("{id}-{v}-{suffix}");
    Release {
        tag: format!("v{v}"),
        version: version::parse(v),
        name: format!("v{v}"),
        published_at: Some(at),
        html_url: format!("https://github.com/storytold/{id}/releases/tag/v{v}"),
        notes: if fixture.rich { "## What's Changed\n* Faster things by @a in https://github.com/storytold/x/pull/1".into() } else { String::new() },
        prerelease: false,
        assets: vec![Asset {
            name: name.clone(),
            size: 150 << 20,
            url: format!("https://github.com/storytold/{id}/releases/download/v{v}/{name}"),
            sha256: None,
        }],
    }
}

fn installed(id: &str, name: &str, v: &str, fixture: Fixture) -> Installed {
    let (source, location) = if fixture.windows() {
        (InstallSource::Msi, format!("C:\\Program Files\\{name}\\{id}.exe"))
    } else {
        (InstallSource::MacApp, format!("/Applications/{name}.app"))
    };
    Installed { version: version::parse(v), source, location, package: None, externally_managed: false, origin: None, installation: None }
}

fn small_catalog(fixture: Fixture) -> Vec<Event> {
    let mut ev = Vec::new();
    for (i, app) in SUITE.iter().enumerate() {
        let latest = LatestRelease::Found(release(app.id, "0.5.0", NOW - 40 * 86_400 - i as i64 * 600, fixture));
        ev.push(Event::Latest { app: app.id.into(), latest, from: Origin::ArtCraftApi });
        let found = matches!(app.id, "photocraft" | "lightcraft")
            .then(|| installed(app.id, app.name, if app.id == "photocraft" { "0.4.1" } else { "0.5.0" }, fixture));
        ev.push(Event::Detected { app: app.id.into(), installed: found });
    }
    ev.push(Event::Progress { app: "filmcraft".into(), phase: JobPhase::Verifying });
    ev.push(Event::CheckFinished { at: NOW - 180, source: Source::Feed, rate_limited_until: None });
    ev.push(Event::JobFinished { app: "lightcraft".into(), result: Ok("LightCraft updated to 0.5.0".into()) });
    ev
}

fn mixed_catalog(fixture: Fixture) -> Vec<Event> {
    let mut ev = Vec::new();
    let versions = [
        ("photocraft", "0.5.0"),
        ("vectorcraft", "0.7.0"),
        ("filmcraft", "0.4.0"),
        ("lightcraft", "0.4.0"),
        ("pdfcraft", "0.4.0"),
        ("effectcraft", "0.6.0"),
        ("designcraft", "0.4.0"),
        ("wordcraft", "0.3.0"),
        ("deckcraft", "0.3.0"),
        ("gridcraft", "0.3.0"),
        ("cadcraft", "0.3.0"),
    ];
    for (i, (id, v)) in versions.iter().enumerate() {
        ev.push(Event::Latest {
            app: (*id).into(),
            latest: LatestRelease::Found(release(id, v, NOW - 86_400 - i as i64 * 600, fixture)),
            from: Origin::ArtCraftApi,
        });
    }
    ev.push(Event::Latest { app: "soundcraft".into(), latest: LatestRelease::None, from: Origin::ArtCraftApi });
    let versions = [("photocraft", "0.4.1"), ("lightcraft", "0.4.0"), ("wordcraft", "0.3.0"), ("effectcraft", "0.5.0")];
    for app in &SUITE {
        let inst = versions.iter().find(|(id, _)| *id == app.id).map(|(_, v)| installed(app.id, app.name, v, fixture));
        ev.push(Event::Detected { app: app.id.into(), installed: inst });
    }
    ev.push(Event::Progress { app: "filmcraft".into(), phase: JobPhase::Downloading { done: 48 << 20, total: 131 << 20 } });
    ev.push(Event::Paused { app: "deckcraft".into(), download: Some(PausedDownload { done: 30 << 20, total: 120 << 20 }) });
    ev.push(Event::Progress { app: "gridcraft".into(), phase: JobPhase::Reconnecting { done: 10 << 20, total: 90 << 20 } });
    ev.push(Event::CheckFinished { at: NOW - 180, source: Source::GitHubApi, rate_limited_until: None });
    ev
}

pub fn harness(view: ViewMode, theme: egui::Theme, language: &str, fixture: Fixture, extra: Vec<Event>) -> (LocaleHarness, Sent) {
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let sent = Rc::new(RefCell::new(Vec::new()));
    let mut events = if fixture.rich { mixed_catalog(fixture) } else { small_catalog(fixture) };
    events.extend(extra);
    let mut backend = Some(Fake { events, sent: sent.clone(), fixture, clock: Rc::new(Cell::new(NOW)) });
    let choice = if theme == egui::Theme::Dark {
        artcraft_launcher_ui_egui::theme::ThemeChoice::Dark
    } else {
        artcraft_launcher_ui_egui::theme::ThemeChoice::Light
    };
    let settings = Settings { view, notify: false, language: language.into(), theme: choice, ..Settings::default() };
    let harness = Harness::builder()
        .with_context_setup(artcraft_launcher_ui_egui::framework::install_headless)
        .with_size(egui::vec2(1180.0, 900.0))
        .with_theme(theme)
        .build_ui_state(
            move |ui, state: &mut Option<LauncherUi>| {
                if state.is_none()
                    && let Some(b) = backend.take()
                {
                    *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), settings.clone()));
                }
                if let Some(l) = state.as_mut() {
                    l.logic(&ui.ctx().clone(), &mut FixtureHost(fixture.desktop));
                    l.ui(ui, &mut FixtureHost(fixture.desktop));
                }
            },
            None,
        );
    (harness, sent)
}
