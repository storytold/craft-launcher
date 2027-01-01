//! Drives the launcher UI against a fake backend: what's shown for each status, and which
//! commands the buttons send. `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots; run that
//! with `-- --test-threads=1`, as rendering on several threads at once can crash Vulkan loaders
//! older than 1.4.350 (KhronosGroup/Vulkan-Loader#1863).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::protocol::{
    Backend, CANCELLED, Capabilities, Command, Event, INSTALL_CANCELLED, JobPhase, LatestRelease, Origin, PausedDownload, Source, WayBack,
};
use artcraft_launcher_core::release::{Asset, Release};
use artcraft_launcher_core::status::InstallSource;
use artcraft_launcher_core::{Arch, Installed, Os, Platform, SUITE, version};
use artcraft_launcher_ui_egui::settings::ViewMode;
use artcraft_launcher_ui_egui::{Host, LauncherUi, Settings};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

const NOW: i64 = 1_791_500_000;

/// How the fake backend answers a request for an app's details pictures, whenever it is polled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pictures {
    /// Every picture arrives.
    #[default]
    Online,
    /// Every picture fails, as with no connection.
    Offline,
    /// Nothing is answered yet: the requests wait until the mode changes.
    Silent,
    /// The second picture of each page fails (not published), the others arrive.
    SecondFails,
}

/// A small JPEG, made here so that no picture is kept in the repository for the tests.
fn test_jpeg() -> Vec<u8> {
    static JPEG: OnceLock<Vec<u8>> = OnceLock::new();
    JPEG.get_or_init(|| {
        let (w, h) = (320u32, 200u32);
        let rgb: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| [(x * 255 / w) as u8, (y * 255 / h) as u8, 160])).collect();
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80).encode(&rgb, w, h, image::ExtendedColorType::Rgb8).unwrap();
        out
    })
    .clone()
}

struct Fake {
    events: Vec<Event>,
    sent: Rc<RefCell<Vec<Command>>>,
    manage: bool,
    pictures: Rc<Cell<Pictures>>,
    /// Apps whose pictures were asked for and not answered yet.
    asked: Vec<String>,
    downloads: std::collections::BTreeMap<String, (artcraft_launcher_core::PackageKind, u64)>,
    clock: Rc<Cell<i64>>,
}

impl Backend for Fake {
    fn send(&mut self, command: Command) {
        if let Command::FetchScreenshots { app } = &command {
            self.asked.push(app.clone());
        }
        self.sent.borrow_mut().push(command);
    }
    fn poll(&mut self) -> Vec<Event> {
        for event in &self.events {
            if let Event::Latest { app, latest: LatestRelease::Found(release), .. } = event
                && let Some(def) = artcraft_launcher_core::CraftApp::by_id(app)
            {
                let platform = self.platform().unwrap();
                let stems: Vec<_> = def.stems().collect();
                if let Some((asset, kind)) = artcraft_launcher_core::platform::pick_asset(release, &stems, platform, platform.default_kinds()) {
                    self.downloads.insert(app.clone(), (kind, asset.size));
                }
            }
        }
        let mut out = std::mem::take(&mut self.events);
        if self.pictures.get() != Pictures::Silent {
            for app in std::mem::take(&mut self.asked) {
                let Some(page) = AppDetails::by_id(&app) else { continue };
                for (i, shot) in page.shots.iter().enumerate() {
                    let result = match self.pictures.get() {
                        Pictures::Offline => Err("couldn't reach raw.githubusercontent.com (no connection)".to_string()),
                        Pictures::SecondFails if i == 1 => Err("this picture isn't published".to_string()),
                        _ => Ok(test_jpeg()),
                    };
                    out.push(Event::Screenshot { app: app.clone(), key: shot.key.to_string(), result });
                }
            }
        }
        out
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: self.manage, reveal_label: "Show in Finder", self_update: self.manage, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<Platform> {
        Some(Platform { os: Os::MacOs, arch: Arch::Arm64 })
    }
    fn now(&self) -> i64 {
        self.clock.get()
    }
    fn download_size(&self, app: &str) -> Option<(artcraft_launcher_core::PackageKind, u64)> {
        self.downloads.get(app).copied()
    }
    fn extension_catalog(&self, _offset: u32) -> Result<artcraft_launcher_core::extensions::CatalogReply, String> {
        CATALOG_REPLY.take().ok_or_else(|| "offline".to_owned())
    }
}

struct PlatformFake {
    inner: Fake,
    platform: Platform,
}
impl Backend for PlatformFake {
    fn send(&mut self, command: Command) {
        self.inner.send(command);
    }
    fn poll(&mut self) -> Vec<Event> {
        self.inner.poll()
    }
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }
    fn platform(&self) -> Option<Platform> {
        Some(self.platform)
    }
    fn now(&self) -> i64 {
        self.inner.now()
    }
}

struct NoHost;
impl Host for NoHost {}

/// A harness that has the launcher's fonts, theme and image loaders before its first pass, and
/// never paints a synthetic cursor into saved images.
fn test_harness_builder<State>(theme: egui::Theme) -> egui_kittest::HarnessBuilder<State> {
    let choice = if theme == egui::Theme::Dark {
        artcraft_launcher_ui_egui::theme::ThemeChoice::Dark
    } else {
        artcraft_launcher_ui_egui::theme::ThemeChoice::Light
    };
    egui_kittest::HarnessBuilder::default()
        // 0.37 defaults: strict accessible names and a panic on a missing glyph. Neither is
        // relaxed here; fixed controls are painter-drawn and dynamic notes/feed text uses the
        // attributed monochrome emoji fonts.
        .with_accessibility_check(true)
        .with_render_cursor(false)
        .with_context_setup(move |ctx| {
            artcraft_launcher_ui_egui::framework::install_headless(ctx);
            artcraft_launcher_ui_egui::theme::install_fonts(ctx, None);
            egui_extras::install_image_loaders(ctx);
            artcraft_launcher_ui_egui::theme::apply(ctx, choice);
        })
}

fn release(id: &str, v: &str, at: i64) -> Release {
    let name = format!("{id}-{v}-macos-universal.dmg");
    Release {
        tag: format!("v{v}"),
        version: version::parse(v),
        name: format!("v{v}"),
        published_at: Some(at),
        html_url: format!("https://github.com/storytold/{id}/releases/tag/v{v}"),
        notes: "## What's Changed\n* Faster things by @a in https://github.com/storytold/x/pull/1".into(),
        prerelease: false,
        assets: vec![Asset {
            name: name.clone(),
            size: 150 << 20,
            url: format!("https://github.com/storytold/{id}/releases/download/v{v}/{name}"),
            sha256: None,
        }],
    }
}

/// A realistic mix: updates, up-to-date apps, a download in progress, one app with no release.
fn events() -> Vec<Event> {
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
            latest: LatestRelease::Found(release(id, v, NOW - 86_400 - i as i64 * 600)),
            from: Origin::ArtCraftApi,
        });
    }
    ev.push(Event::Latest { app: "soundcraft".into(), latest: LatestRelease::None, from: Origin::ArtCraftApi });
    ev.push(Event::Latest { app: "solidcraft".into(), latest: LatestRelease::None, from: Origin::ArtCraftApi });
    let installed = [("photocraft", "0.4.1"), ("lightcraft", "0.4.0"), ("wordcraft", "0.3.0"), ("effectcraft", "0.5.0")];
    for app in &SUITE {
        let inst = installed.iter().find(|(id, _)| *id == app.id).map(|(_, v)| Installed {
            version: version::parse(v),
            source: InstallSource::MacApp,
            location: format!("/Applications/{}.app", app.name),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        });
        ev.push(Event::Detected { app: app.id.into(), installed: inst });
    }
    ev.push(Event::Progress { app: "filmcraft".into(), phase: JobPhase::Downloading { done: 48 << 20, total: 131 << 20 } });
    ev.push(Event::Paused { app: "deckcraft".into(), download: Some(PausedDownload { done: 30 << 20, total: 120 << 20 }) });
    ev.push(Event::Progress { app: "gridcraft".into(), phase: JobPhase::Reconnecting { done: 10 << 20, total: 90 << 20 } });
    ev.push(Event::ReadyToInstall { app: "cadcraft".into(), ready: true });
    ev.push(Event::CheckFinished { at: NOW - 180, source: Source::GitHubApi, rate_limited_until: None });
    ev
}

fn harness(view: ViewMode, theme: egui::Theme, manage: bool) -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    harness_at(view, theme, manage, 1.0)
}

fn harness_at(view: ViewMode, theme: egui::Theme, manage: bool, scale: f32) -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    harness_with(events(), view, theme, manage, scale)
}

fn harness_with(
    events: Vec<Event>,
    view: ViewMode,
    theme: egui::Theme,
    manage: bool,
    scale: f32,
) -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    harness_full(events, view, theme, manage, scale, artcraft_launcher_ui_egui::TitleBar::Native, Rc::default(), None, None)
}

/// Like `harness_with`, with the details pictures answered as `pictures` says (changeable during the test).
fn harness_pictures(
    events: Vec<Event>,
    view: ViewMode,
    theme: egui::Theme,
    manage: bool,
    scale: f32,
    pictures: Rc<Cell<Pictures>>,
) -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    harness_full(events, view, theme, manage, scale, artcraft_launcher_ui_egui::TitleBar::Native, pictures, None, None)
}

fn harness_with_title_bar(
    events: Vec<Event>,
    view: ViewMode,
    theme: egui::Theme,
    manage: bool,
    scale: f32,
    bar: artcraft_launcher_ui_egui::TitleBar,
) -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    harness_full(events, view, theme, manage, scale, bar, Rc::default(), None, None)
}

fn harness_with_discord(discord_url: Option<&'static str>) -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    harness_full(
        events(),
        ViewMode::Grid,
        egui::Theme::Dark,
        true,
        1.0,
        artcraft_launcher_ui_egui::TitleBar::Native,
        Rc::default(),
        None,
        discord_url,
    )
}

thread_local! {
    /// How often this test's host was asked to clear the downloads cache. Each test has its own
    /// thread, so its own count.
    static CACHE_CLEARS: Cell<u32> = const { Cell::new(0) };
    /// What this test's backend answers the next extension catalogue request with. Without one
    /// the request is refused, as it is offline.
    static CATALOG_REPLY: RefCell<Option<artcraft_launcher_core::extensions::CatalogReply>> = const { RefCell::new(None) };
}

#[allow(clippy::too_many_arguments)] // Test fixture inputs vary independently across existing cases.
/// Builds a harness with the full fixture matrix (events, view, theme, manage mode, scale, title
/// bar, pictures, platform and Discord URL), forces English labels, and returns the recorded
/// commands.
fn harness_full(
    events: Vec<Event>,
    view: ViewMode,
    theme: egui::Theme,
    manage: bool,
    scale: f32,
    bar: artcraft_launcher_ui_egui::TitleBar,
    pictures: Rc<Cell<Pictures>>,
    platform: Option<Platform>,
    discord_url: Option<&'static str>,
) -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    struct HeaderHost(artcraft_launcher_ui_egui::TitleBar, Option<&'static str>);
    impl Host for HeaderHost {
        fn title_bar(&self) -> artcraft_launcher_ui_egui::TitleBar {
            self.0
        }
        fn discord_url(&self) -> &'static str {
            self.1.unwrap_or(artcraft_launcher_core::catalog::DISCORD_URL)
        }
        fn clear_download_cache(&mut self) -> Result<(), String> {
            CACHE_CLEARS.with(|clears| clears.set(clears.get() + 1));
            Ok(())
        }
    }
    // Integration tests compile without cfg!(test), so system_lang() picks up the
    // developer's locale. Force English so labels match the assertions.
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let sent = Rc::new(RefCell::new(Vec::new()));
    let sent2 = sent.clone();
    let fake = Fake { events, sent: sent2, manage, pictures, asked: Vec::new(), downloads: Default::default(), clock: Rc::new(Cell::new(NOW)) };
    let mut backend: Option<Box<dyn Backend>> = Some(match platform {
        Some(platform) => Box::new(PlatformFake { inner: fake, platform }),
        None => Box::new(fake),
    });
    let settings = Settings { view, notify: false, ..Settings::default() };
    // No `.wgpu()`: it gives every test its own GPU device, and those segfault on parallel test threads (see above).
    // The default renderer creates one only when a test renders.
    let harness = test_harness_builder(theme).with_size(egui::vec2(1180.0, 1200.0)).with_pixels_per_point(scale).with_theme(theme).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                let mut s = settings.clone();
                s.theme = if theme == egui::Theme::Dark {
                    artcraft_launcher_ui_egui::theme::ThemeChoice::Dark
                } else {
                    artcraft_launcher_ui_egui::theme::ThemeChoice::Light
                };
                *state = Some(LauncherUi::new(ui.ctx(), b, s));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut HeaderHost(bar, discord_url));
                l.ui(ui, &mut HeaderHost(bar, discord_url));
            }
        },
        None,
    );
    (harness, sent)
}

/// Save a PNG under `ARTCRAFT_LAUNCHER_SNAPSHOTS` when that is set. `name` is a test-owned file
/// stem (the test names and sizes make each one unique), never a path: a separator is rejected so
/// no caller can write outside the evidence directory.
/// The card order is locked by default, which hides every drag mark and Move row. Tests of
/// reordering unlock it first, as the toolbar's lock does.
fn unlock_card_order(h: &mut Harness<'_, Option<LauncherUi>>) {
    h.state_mut().as_mut().unwrap().settings.card_order_unlocked = true;
}

fn snapshot(h: &mut Harness<'_, Option<LauncherUi>>, name: &str) {
    let Some(dir) = std::env::var_os("ARTCRAFT_LAUNCHER_SNAPSHOTS") else { return };
    assert!(
        !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != "..",
        "snapshot name must be one pathless file stem, got {name:?}"
    );
    let img = h.render().unwrap();
    img.save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
}

/// A managing macOS fixture with a fresh PhotoCraft release and a scripted folder picker, for
/// the install-folder flow.
fn folder_harness(picked: Rc<RefCell<Option<String>>>) -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    struct Picker(Rc<RefCell<Option<String>>>);
    impl Host for Picker {
        fn pick_folder(&mut self, _initial: Option<&str>) -> Option<String> {
            self.0.borrow_mut().take()
        }
    }
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let sent = Rc::new(RefCell::new(Vec::new()));
    let mut backend = Some(Fake {
        events: vec![
            Event::Latest { app: "photocraft".into(), latest: LatestRelease::Found(release("photocraft", "0.6.0", NOW)), from: Origin::GitHub },
            Event::Detected { app: "photocraft".into(), installed: None },
        ],
        sent: sent.clone(),
        manage: true,
        pictures: Rc::default(),
        asked: vec![],
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    });
    let mut host = Picker(picked);
    let harness = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 900.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if let Some(backend) = backend.take() {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), Settings { notify: false, ..Default::default() }));
            }
            if let Some(launcher) = state {
                launcher.logic(ui.ctx(), &mut host);
                launcher.ui(ui, &mut host);
            }
        },
        None,
    );
    (harness, sent)
}

fn install_commands(sent: &RefCell<Vec<Command>>) -> Vec<Command> {
    sent.borrow().iter().filter(|c| !matches!(c, Command::CheckForUpdates { .. })).cloned().collect()
}

/// Opens the in-page Settings view and selects `category` in its navigation rail.
fn open_settings_category(h: &mut Harness<'_, Option<LauncherUi>>, category: &str) {
    h.get_by_label("Settings").click();
    h.run_steps(4);
    if category != "General" {
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, category)
            .find(|node| node.rect().top() > 62.0)
            .unwrap_or_else(|| panic!("settings category {category} not found"))
            .click();
        h.run_steps(4);
    }
}

/// Opens Settings on `category`, then on its page `page` in the side menu (`settings_nav`).
fn open_settings_page(h: &mut Harness<'_, Option<LauncherUi>>, category: &str, page: &str) {
    open_settings_category(h, category);
    settings_menu_tile(h, page).unwrap_or_else(|| panic!("settings page {page} not found")).click();
    h.run_steps(4);
}

/// A button of the Settings side menu, below the header.
fn settings_menu_tile<'a>(h: &'a Harness<'_, Option<LauncherUi>>, label: &'a str) -> Option<egui_kittest::Node<'a>> {
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, label).find(|node| node.rect().top() > 62.0)
}

#[test]
fn app_and_launcher_offer_version_choices_without_starting_an_install() {
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(3);
    h.get_by_label("Choose version").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Version");
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::ListVersions { app } if app == "photocraft")));
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::Install { .. })));
    h.get_by_label("Close").click();
    h.run_steps(3);
    open_settings_category(&mut h, "Updates");
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Launcher version").click();
    h.run_steps(3);
    h.get_by_label("Latest release");
    h.get_by_label("Nightly (none published yet)");
    assert!(h.query_by_label("Launcher versions").is_none(), "version selection belongs in Settings, not another dialog");
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::ListVersions { app } if app == artcraft_launcher_core::catalog::LAUNCHER_ID)));
}

#[test]
fn version_choices_have_room_and_nightly_scrolls_with_the_versions() {
    let releases: Vec<_> = (1..=25)
        .rev()
        .map(|v| {
            let mut r = release("artcraft-launcher", &format!("0.{v}.0"), NOW);
            r.assets[0].sha256 = Some("0".repeat(64));
            r
        })
        .collect();
    let mut ev = events();
    ev.push(Event::Versions { app: artcraft_launcher_core::catalog::LAUNCHER_ID.into(), result: Ok(releases) });
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.set_size(egui::vec2(1180.0, 1100.0));
    h.run_steps(6);
    open_settings_category(&mut h, "Updates");
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Launcher version").click();
    h.run_steps(5);
    let nightly_before = h.get_by_label("Nightly (none published yet)").rect();
    // The newest release carries the label; there is no separate "Latest release" row.
    let first = h.get_by_label("v0.25.0 (latest release)").rect();
    assert!(h.query_by_label("Latest release").is_none(), "the latest version is labelled in place");
    assert!(nightly_before.height() >= 40.0, "dropdown rows need a comfortable target: {nightly_before:?}");
    // Rows touch, so a selected row's highlight fills its whole slot and the spacing stays even.
    assert!((first.top() - nightly_before.bottom()).abs() < 1.0, "rows sit at an even pitch: {nightly_before:?} {first:?}");
    h.event(egui::Event::PointerMoved(first.center()));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -250.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(30);
    let nightly_after = h.get_by_label("Nightly (none published yet)").rect();
    assert!(nightly_after.top() < nightly_before.top() - 80.0, "Nightly must scroll with release rows: {nightly_before:?} -> {nightly_after:?}");
}

/// A backend that answers ListVersions, unlike the shared Fake: the dialog clears the cached
/// list when it opens, so the choice only appears once the reply arrives.
struct VersionsFake {
    events: Rc<RefCell<Vec<Event>>>,
    sent: Rc<RefCell<Vec<Command>>>,
    answer: Vec<Release>,
    platform: Platform,
    launcher_kind: Option<artcraft_launcher_core::PackageKind>,
}

impl Backend for VersionsFake {
    fn send(&mut self, command: Command) {
        if let Command::ListVersions { app } = &command {
            self.events.borrow_mut().push(Event::Versions { app: app.clone(), result: Ok(self.answer.clone()) });
        }
        self.sent.borrow_mut().push(command);
    }
    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut *self.events.borrow_mut())
    }
    fn launcher_kind(&self) -> Option<artcraft_launcher_core::PackageKind> {
        self.launcher_kind
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: true, reveal_label: "Show in Finder", self_update: true, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<Platform> {
        Some(self.platform)
    }
    fn now(&self) -> i64 {
        NOW
    }
}

/// A PhotoCraft release with a published checksum, so the selector offers it.
fn signed_photocraft(v: &str) -> Release {
    let mut r = release("photocraft", v, NOW);
    r.assets[0].sha256 = Some("0".repeat(64));
    r
}

type VersionsHarness = (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>, Rc<RefCell<Vec<Event>>>);

/// The machine a [`VersionsFake`] harness stands for.
struct Machine {
    platform: Platform,
    theme: egui::Theme,
    preferred: Vec<artcraft_launcher_core::PackageKind>,
    /// Events after the suite's (such as how PhotoCraft is installed).
    more: Vec<Event>,
    /// What the backend says the running launcher was installed as.
    launcher_kind: Option<artcraft_launcher_core::PackageKind>,
}

impl Default for Machine {
    fn default() -> Self {
        Machine {
            platform: Platform { os: Os::MacOs, arch: Arch::Arm64 },
            theme: egui::Theme::Dark,
            preferred: Settings::default().preferred_kinds,
            more: vec![],
            launcher_kind: None,
        }
    }
}

/// The suite on `machine` with `latest` as PhotoCraft's checked release (if any) and `answer` as
/// every version list.
fn versions_harness(machine: Machine, latest: Option<Release>, answer: Vec<Release>) -> VersionsHarness {
    struct DummyHost;
    impl Host for DummyHost {}
    let Machine { platform, theme, preferred, more, launcher_kind } = machine;
    let mut ev = events();
    ev.extend(more);
    if let Some(latest) = latest {
        ev.push(Event::Latest { app: "photocraft".into(), latest: LatestRelease::Found(latest), from: Origin::GitHub });
    }
    let sent = Rc::new(RefCell::new(Vec::new()));
    let queue = Rc::new(RefCell::new(ev));
    let mut backend = Some(VersionsFake { events: queue.clone(), sent: sent.clone(), answer, platform, launcher_kind });
    let mut h = test_harness_builder(theme).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if let Some(backend) = backend.take() {
                let settings = Settings { notify: false, preferred_kinds: preferred.clone(), ..Default::default() };
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), settings));
            }
            if let Some(launcher) = state {
                launcher.logic(ui.ctx(), &mut DummyHost);
                launcher.ui(ui, &mut DummyHost);
            }
        },
        None,
    );
    h.run_steps(6);
    (h, sent, queue)
}

/// The suite (PhotoCraft 0.4.1 installed) with `latest` as PhotoCraft's checked release and
/// `answer` as its published versions, opened on PhotoCraft's expanded version menu.
fn version_menu(latest: Release, answer: Vec<Release>) -> VersionsHarness {
    version_menu_on(Machine::default(), latest, answer)
}

/// [`version_menu`] on `machine`.
fn version_menu_on(machine: Machine, latest: Release, answer: Vec<Release>) -> VersionsHarness {
    let (mut h, sent, queue) = versions_harness(machine, Some(latest), answer);
    // Not installed, PhotoCraft's card is further down.
    h.get_by_label("More actions for PhotoCraft").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(3);
    h.get_by_label("Choose version").click();
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Version").click();
    h.run_steps(4);
    (h, sent, queue)
}

/// The launcher's own version list in Settings on `machine`, expanded, with `answer` published.
fn launcher_menu_on(machine: Machine, answer: Vec<Release>) -> VersionsHarness {
    let (mut h, sent, queue) = versions_harness(machine, None, answer);
    open_settings_category(&mut h, "Updates");
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Launcher version").click();
    h.run_steps(5);
    (h, sent, queue)
}

/// The suite with `latest` and `answer` as in [`versions_harness`], opened on PhotoCraft's details
/// card with its compact version list expanded.
fn details_version_list(latest: Option<Release>, answer: Vec<Release>) -> VersionsHarness {
    let (mut h, sent, queue) = versions_harness(Machine::default(), latest, answer);
    // The compact list is on the wide details page.
    h.set_size(egui::vec2(1600.0, 1000.0));
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(30);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Choose version").scroll_to_me();
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Choose version").click();
    h.run_steps(4);
    (h, sent, queue)
}

/// What the last `Configure` said PhotoCraft follows: `Some(None)` is the latest release.
fn configured_photocraft(sent: &Rc<RefCell<Vec<Command>>>) -> Option<Option<artcraft_launcher_core::protocol::VersionTrack>> {
    sent.borrow().iter().rev().find_map(|c| match c {
        Command::Configure(o) => Some(o.versions.get("photocraft").cloned()),
        _ => None,
    })
}

#[test]
fn the_details_version_list_installs_from_the_row_under_the_pointer() {
    let (mut h, sent, _) = details_version_list(Some(signed_photocraft("0.5.0")), vec![signed_photocraft("0.5.0"), signed_photocraft("0.4.0")]);
    assert!(h.query_all_by_role(egui::accesskit::Role::ListBox).next().is_some(), "the open list reads as a list box");
    assert!(h.query_all_by_role_and_label(egui::accesskit::Role::Button, "0.5.0 (latest release)").next().is_some());
    assert!(h.query_by_label("Install version 0.4.0").is_none(), "Install shows only on the row in use");
    sent.borrow_mut().clear();
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "0.4.0").next().unwrap().hover();
    h.run_steps(4);
    h.get_by_label("Install version 0.4.0").click();
    h.run_steps(4);
    let asked = sent.borrow().iter().any(|c| matches!(c, Command::InstallChosen { app, tag, .. } if app == "photocraft" && tag.contains("0.4.0")));
    assert!(asked, "Install on a row asks for that release by name: {:?}", sent.borrow());
    assert!(matches!(configured_photocraft(&sent), Some(Some(_))), "and keeps that version chosen");
}

#[test]
fn a_version_only_looked_at_in_the_details_card_comes_back_when_the_card_closes() {
    let (mut h, sent, _) = details_version_list(Some(signed_photocraft("0.5.0")), vec![signed_photocraft("0.5.0"), signed_photocraft("0.4.0")]);
    sent.borrow_mut().clear();
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "0.4.0").next().unwrap().click();
    h.run_steps(4);
    assert!(matches!(configured_photocraft(&sent), Some(Some(_))), "the row chooses its version");
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::Install { .. } | Command::InstallChosen { .. })), "choosing does not install");
    h.get_by_label("Close (Esc)").click();
    h.run_steps(30);
    assert_eq!(configured_photocraft(&sent), Some(None), "closing the card puts the latest release back");
}

/// PhotoCraft's details card on a machine that keeps 0.4.1 (installed) with automatic updates
/// on, its version list open, and 0.5.0 published as the latest release.
fn details_version_list_keeping_0_4_1() -> (VersionsHarness, artcraft_launcher_core::protocol::VersionTrack) {
    let kept = signed_photocraft("0.4.1");
    let pin = artcraft_launcher_core::protocol::VersionTrack::Pinned(kept.tag.clone());
    let (mut h, sent, queue) = versions_harness(Machine::default(), Some(kept.clone()), vec![signed_photocraft("0.5.0"), kept]);
    let settings = &mut h.state_mut().as_mut().unwrap().settings;
    settings.auto_update = true;
    settings.versions.insert("photocraft".into(), pin.clone());
    h.set_size(egui::vec2(1600.0, 1000.0));
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(30);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Choose version").click();
    h.run_steps(4);
    ((h, sent, queue), pin)
}

/// Whether anything sent installs PhotoCraft. Other apps may update on their own meanwhile.
fn asks_to_install_photocraft(sent: &Rc<RefCell<Vec<Command>>>) -> bool {
    sent.borrow().iter().any(|c| match c {
        Command::Install { app } | Command::InstallChosen { app, .. } => app == "photocraft",
        Command::InstallAll { apps } => apps.iter().any(|app| app == "photocraft"),
        _ => false,
    })
}

/// A version looked at in the card is not the update policy: with automatic updates on, the check
/// it starts installs nothing, and the saved choice (what a quit would write) stays as it was.
#[test]
fn a_version_only_looked_at_is_not_installed_by_automatic_updates_or_saved() {
    let ((mut h, sent, queue), pin) = details_version_list_keeping_0_4_1();
    sent.borrow_mut().clear();
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "0.5.0 (latest release)").next().unwrap().click();
    h.run_steps(4);
    assert_eq!(configured_photocraft(&sent), Some(None), "the backend checks the release looked at");
    // The backend answers that check: the release on screen is now a newer one than the installed copy.
    queue.borrow_mut().push(Event::Latest {
        app: "photocraft".into(),
        latest: LatestRelease::Found(signed_photocraft("0.5.0")),
        from: Origin::GitHub,
    });
    h.run_steps(6);
    assert!(!asks_to_install_photocraft(&sent), "a look is not an update to install unasked: {:?}", sent.borrow());
    assert_eq!(h.state().as_ref().unwrap().settings.versions.get("photocraft"), Some(&pin), "the saved choice is untouched");
    h.get_by_label("Close (Esc)").click();
    h.run_steps(30);
    assert_eq!(configured_photocraft(&sent), Some(Some(pin.clone())), "closing the card checks the kept version again");
    assert_eq!(h.state().as_ref().unwrap().settings.versions.get("photocraft"), Some(&pin));
    // Opened again, the card starts from the saved choice, not from the look.
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(30);
    assert_eq!(configured_photocraft(&sent), Some(Some(pin)), "reopening does not bring the look back");
    assert!(!asks_to_install_photocraft(&sent));
}

/// Install on the version looked at is what makes it the choice.
#[test]
fn installing_the_version_looked_at_keeps_it_as_the_choice() {
    let ((mut h, sent, _), pin) = details_version_list_keeping_0_4_1();
    sent.borrow_mut().clear();
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "0.5.0 (latest release)").next().unwrap().hover();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.versions.get("photocraft"), Some(&pin), "pointing at a row chooses nothing");
    h.get_by_label("Install version 0.5.0").click();
    h.run_steps(4);
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::InstallChosen { app, tag, .. } if app == "photocraft" && tag.contains("0.5.0"))));
    assert_eq!(h.state().as_ref().unwrap().settings.versions.get("photocraft"), None, "the latest release is now the saved choice");
    h.get_by_label("Close (Esc)").click();
    h.run_steps(30);
    assert_eq!(configured_photocraft(&sent), Some(None), "closing the card keeps an installed choice");
}

#[test]
fn the_details_version_list_says_when_no_release_is_published() {
    let (h, _, _) = details_version_list(None, vec![]);
    h.get_by_label("No release published yet");
    assert!(h.query_all_by_role_and_label(egui::accesskit::Role::Button, "Latest release").next().is_some(), "the latest choice stays");
}

#[test]
fn closing_the_dialog_without_installing_drops_the_chosen_version() {
    // As on a real machine: the checked release is still the newest when the older one is picked.
    let (mut h, sent, _) = version_menu(signed_photocraft("0.5.0"), vec![signed_photocraft("0.5.0"), signed_photocraft("0.4.0")]);
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "v0.4.0").next().unwrap().click();
    h.run_steps(4);
    assert!(h.query_all_by_label("Install version v0.4.0").count() > 0, "the dialog offers the chosen version");
    sent.borrow_mut().clear();
    h.get_by_label("Close").click();
    h.run_steps(4);
    assert!(h.query_by_label("Version").is_none(), "Close closes the dialog");
    assert!(h.query_by_label("Install version v0.4.0").is_none(), "the card goes back to its own action");
    let configured = sent.borrow().iter().rev().find_map(|c| match c {
        Command::Configure(o) => Some(o.versions.get("photocraft").cloned()),
        _ => None,
    });
    assert_eq!(configured, Some(None), "the choice from before (latest release) is restored");
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::CheckForUpdates { force: true })), "the restored choice is checked again");
}

#[test]
fn choosing_an_app_version_turns_its_main_action_into_install() {
    // A newer release takes the "latest release" label, so v0.4.0 is a plain pin.
    let pin = signed_photocraft("0.4.0");
    let (mut h, sent, queue) = version_menu(pin.clone(), vec![signed_photocraft("0.5.0"), pin]);
    assert!(h.query_all_by_role_and_label(egui::accesskit::Role::Button, "v0.5.0 (latest release)").next().is_some());
    sent.borrow_mut().clear();
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "v0.4.0").next().unwrap().click();
    h.run_steps(4);
    assert!(
        sent.borrow().iter().any(|c| matches!(c, Command::CheckForUpdates { force: true })),
        "selection must refresh the release used by Install"
    );
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::Install { .. })), "selection itself must not install");
    h.run_steps(4);
    assert!(h.query_by_label("Version").is_some(), "choosing a version keeps the dialog open");
    // The dialog's own Install sits on its Close button's row; the card shows the same label.
    let row = h.get_by_label("Close").rect().center().y;
    h.get_all_by_label("Install version v0.4.0")
        .find(|n| (n.rect().center().y - row).abs() < 4.0)
        .expect("the dialog offers Install for the chosen version")
        .click();
    h.run_steps(4);
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::Install { app } if app == "photocraft")));
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::Launch { app, .. } if app == "photocraft")));
    assert!(h.query_by_label("Version").is_none(), "installing closes the dialog");
    assert!(h.query_by_label("Install version v0.4.0").is_some(), "installing from the dialog keeps the chosen version");
    // Once the pinned version is the installed copy, the card opens it again.
    let opens = h.query_all_by_label("Open").count();
    queue.borrow_mut().push(Event::Detected {
        app: "photocraft".into(),
        installed: Some(Installed {
            version: version::parse("0.4.0"),
            source: InstallSource::MacApp,
            location: "/Applications/PhotoCraft.app".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        }),
    });
    h.run_steps(4);
    assert!(h.query_by_label("Install version v0.4.0").is_none(), "an installed pin is not offered again");
    assert_eq!(h.query_all_by_label("Open").count(), opens + 1, "PhotoCraft shows Open");
}

/// The date and size painted beside the version row named `label`, and their colour. `None` when
/// the row paints nothing beside its name.
fn painted_facts(h: &Harness<'static, Option<LauncherUi>>, label: &str) -> Option<(String, egui::Color32)> {
    fn texts(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, String, egui::Color32)>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, out)),
            egui::Shape::Text(t) => out.push((t.pos, t.galley.text().to_string(), t.override_text_color.unwrap_or(t.fallback_color))),
            _ => {}
        }
    }
    let row = h.query_all_by_role_and_label(egui::accesskit::Role::Button, label).next()?.rect();
    let mut found = Vec::new();
    h.output().shapes.iter().for_each(|clipped| texts(&clipped.shape, &mut found));
    // Shapes come in paint order: what the row paints beside its name comes right after the name,
    // which keeps out the text under the open menu.
    let name = found.iter().rposition(|(pos, text, _)| row.contains(*pos) && text == label).expect("the row paints its name");
    found.into_iter().skip(name + 1).find(|(pos, _, _)| row.contains(*pos)).map(|(_, text, color)| (text, color))
}

/// The accessible description of the version row named `label` (its date and size).
fn row_facts(h: &Harness<'static, Option<LauncherUi>>, label: &str) -> Option<String> {
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, label).next()?.accesskit_node().description()
}

/// WCAG contrast ratio of two opaque colours.
fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
    let lum = |c: egui::Color32| {
        let ch = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.039_28 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[test]
fn version_rows_show_the_release_date_and_download_size() {
    // A release that publishes neither a date nor its size keeps a plain row.
    let mut undated = signed_photocraft("0.4.0");
    undated.published_at = None;
    undated.assets[0].size = 0;
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        let answer = vec![signed_photocraft("0.5.0"), undated.clone(), signed_photocraft("0.3.0")];
        let (mut h, _, _) = version_menu_on(Machine { theme, ..Machine::default() }, signed_photocraft("0.5.0"), answer);
        // The row's name stays the version; its date and the size of this Mac's download ride beside
        // it, drawn and as its description. The day itself depends on the zone the test runs in.
        let facts = row_facts(&h, "v0.5.0 (latest release)").unwrap_or_default();
        assert!(facts.starts_with("Oct ") && facts.ends_with(", 2026 · 150 MB"), "{theme:?}: {facts:?}");
        let (painted, on_accent) = painted_facts(&h, "v0.5.0 (latest release)").expect("the selected row paints its date and size");
        assert_eq!(painted, facts);
        // The selected row sits on the accent, where the muted grey can't be read: its date and
        // size take the row's own text colour there.
        let style = h.ctx.global_style();
        let (accent, muted) = (style.visuals.selection.bg_fill, artcraft_launcher_ui_egui::theme::Tokens::get(&h.ctx).muted);
        assert_eq!(on_accent, style.visuals.selection.stroke.color, "{theme:?}: the selected row's text colour");
        assert!(contrast(on_accent, accent) > contrast(muted, accent) + 1.0, "{theme:?}: {on_accent:?} on {accent:?}");
        // Other rows keep the muted colour.
        let (_, plain) = painted_facts(&h, "v0.3.0").expect("an older row paints its date and size");
        assert_eq!(plain, muted, "{theme:?}");
        assert_eq!(row_facts(&h, "v0.4.0"), None, "nothing to add beside a bare tag");
        assert_eq!(painted_facts(&h, "v0.4.0"), None);
        h.check_accessibility();
        if theme == egui::Theme::Dark {
            snapshot(&mut h, "version-list-dates-and-sizes");
        }
    }
}

/// A release named `stem`-`v` with one signed asset per `(name tail, MB)`.
fn release_with(stem: &str, v: &str, assets: &[(&str, u64)]) -> Release {
    let mut r = release(stem, v, NOW);
    r.assets = assets
        .iter()
        .map(|(tail, mb)| {
            let name = format!("{stem}-{v}-{tail}");
            Asset { url: format!("https://x/{name}"), name, size: mb << 20, sha256: Some("0".repeat(64)) }
        })
        .collect();
    r
}

/// A PhotoCraft release for Windows with an MSI of 120 MB and a portable ZIP of 90 MB.
fn windows_photocraft(v: &str) -> Release {
    release_with("photocraft", v, &[("windows-x64.msi", 120), ("windows-x64-portable.zip", 90)])
}

fn photocraft_installed(source: InstallSource) -> Event {
    let installed = Installed {
        version: version::parse("0.4.1"),
        source,
        location: "C:/Users/me/PhotoCraft".into(),
        package: None,
        externally_managed: false,
        origin: None,
        installation: None,
    };
    Event::Detected { app: "photocraft".into(), installed: Some(installed) }
}

fn photocraft_not_installed() -> Event {
    Event::Detected { app: "photocraft".into(), installed: None }
}

/// The size is that of the package the backend would install: the installed copy's format first,
/// then the preferred one, so a portable copy shows the ZIP even where the MSI is preferred.
#[test]
fn a_version_row_sizes_the_package_this_install_would_use() {
    use artcraft_launcher_core::PackageKind::{Msi, PortableZip};
    let windows = Platform { os: Os::Windows, arch: Arch::X64 };
    let cases = [
        (Some(InstallSource::Launcher), vec![Msi], "90 MB", "the launcher's portable copy updates from the ZIP"),
        (Some(InstallSource::Msi), vec![PortableZip], "120 MB", "an MSI install updates from the MSI"),
        (None, vec![PortableZip], "90 MB", "a fresh install takes the preferred ZIP"),
        (None, vec![], "120 MB", "a fresh install takes the MSI by default"),
    ];
    for (source, preferred, size, why) in cases {
        let more = vec![source.map_or_else(photocraft_not_installed, photocraft_installed)];
        let machine = Machine { platform: windows, preferred, more, ..Machine::default() };
        let (h, _, _) = version_menu_on(machine, windows_photocraft("0.5.0"), vec![windows_photocraft("0.5.0")]);
        let facts = row_facts(&h, "v0.5.0 (latest release)").unwrap_or_default();
        assert!(facts.ends_with(&format!(" · {size}")), "{why}: {facts:?}");
        assert_eq!(painted_facts(&h, "v0.5.0 (latest release)").map(|(text, _)| text), Some(facts), "{why}");
    }
}

/// On Linux a fresh install's format, and a package's, depend on the package managers the backend
/// finds, which the UI can't see: the row gives the date and no size rather than a guess. An
/// AppImage, which the backend always installs, updates as one, so its size is certain.
#[test]
fn a_linux_version_row_sizes_only_a_certain_package() {
    let linux = Platform { os: Os::Linux, arch: Arch::X64 };
    let r = release_with("photocraft", "0.5.0", &[("linux-x86_64.AppImage", 150), ("linux-x86_64.deb", 100)]);
    let cases = [
        (photocraft_not_installed(), None, "a fresh install depends on the package managers"),
        (photocraft_installed(InstallSource::Deb), None, "a package depends on the package managers"),
        (photocraft_installed(InstallSource::AppImage), Some("150 MB"), "an AppImage updates as an AppImage"),
    ];
    for (detected, size, why) in cases {
        let machine = Machine { platform: linux, more: vec![detected], ..Machine::default() };
        let (h, _, _) = version_menu_on(machine, r.clone(), vec![r.clone()]);
        let facts = row_facts(&h, "v0.5.0 (latest release)").unwrap_or_default();
        let tail = size.map_or_else(|| ", 2026".to_string(), |size| format!(", 2026 · {size}"));
        assert!(facts.starts_with("Oct ") && facts.ends_with(&tail), "{why}: {facts:?}");
    }
}

/// An AppImage install is offered the preferred Flatpak once the latest release has one (#2147).
/// Switching asks first, says where the settings are afterwards, then sends one `SwitchFormat`.
#[test]
fn an_appimage_is_offered_a_switch_to_the_preferred_flatpak() {
    use artcraft_launcher_core::PackageKind;
    let linux = Platform { os: Os::Linux, arch: Arch::X64 };
    let appimage = || {
        let installed = Installed {
            version: version::parse("0.4.1"),
            source: InstallSource::AppImage,
            location: "/home/u/Applications/photocraft-0.4.1-linux-x86_64.AppImage".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        Event::Detected { app: "photocraft".into(), installed: Some(installed) }
    };
    let open_menu = |latest: Release| {
        let machine = Machine { platform: linux, preferred: vec![PackageKind::Flatpak], more: vec![appimage()], ..Machine::default() };
        let (mut h, sent, _) = versions_harness(machine, Some(latest), vec![]);
        h.get_by_label("More actions for PhotoCraft").scroll_to_me();
        h.run_steps(3);
        h.get_by_label("More actions for PhotoCraft").click();
        h.run_steps(3);
        (h, sent)
    };
    let switched = |sent: &Rc<RefCell<Vec<Command>>>| {
        sent.borrow().iter().filter(|c| matches!(c, Command::SwitchFormat { app, to: PackageKind::Flatpak } if app == "photocraft")).count()
    };

    // The release has no Flatpak: there is nothing to switch to.
    let (h, _) = open_menu(release_with("photocraft", "0.5.0", &[("linux-x86_64.AppImage", 150)]));
    assert!(h.query_by_label("Switch to Flatpak…").is_none());

    let (mut h, sent) = open_menu(release_with("photocraft", "0.5.0", &[("linux-x86_64.AppImage", 150), ("linux-x86_64.flatpak", 120)]));
    h.get_by_label("Switch to Flatpak…").click();
    h.run_steps(4);
    assert_eq!(switched(&sent), 0, "the menu item only asks");
    h.get_by_label_contains("~/.var/app/ai.storyteller.photocraft");
    h.get_by_label("Switch to Flatpak").click();
    h.run_steps(4);
    assert_eq!(switched(&sent), 1);
    assert!(h.query_by_label("Switch to Flatpak").is_none(), "the question closes");
}

/// FreeBSD installs only the tarball, so its size is certain.
#[test]
fn a_freebsd_version_row_sizes_the_tarball() {
    let freebsd = Platform { os: Os::FreeBsd, arch: Arch::X64 };
    let r = release_with("photocraft", "0.5.0", &[("freebsd-x86_64.tar.gz", 140)]);
    let machine = Machine { platform: freebsd, more: vec![photocraft_not_installed()], ..Machine::default() };
    let (h, _, _) = version_menu_on(machine, r.clone(), vec![r]);
    let facts = row_facts(&h, "v0.5.0 (latest release)").unwrap_or_default();
    assert!(facts.ends_with(", 2026 · 140 MB"), "{facts:?}");
}

/// Drag through a label using its accessible bounds, then check the actual clipboard command.
fn assert_caption_copies(h: &mut Harness<'_, Option<LauncherUi>>, text: &str) {
    let rect = h.get_all_by_value(text).find(|n| n.accesskit_node().role() == egui::accesskit::Role::Label).unwrap().rect();
    let start = rect.left_center() + egui::vec2(0.5, 0.0);
    let end = rect.right_center() - egui::vec2(0.5, 0.0);
    h.hover_at(start);
    h.run_steps(2);
    h.drag_at(start);
    h.run_steps(2);
    h.hover_at(end);
    h.run_steps(2);
    h.drop_at(end);
    h.run_steps(2);
    h.event(egui::Event::Copy);
    h.step();
    let commands = &h.output().platform_output.commands;
    assert!(commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(s) if s == text)), "copying {text:?} produced {commands:?}");
}

#[test]
fn copy_caption_in_launcher_settings() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1180.0, 820.0));
    h.run_steps(6);
    open_settings_category(&mut h, "General");
    assert_caption_copies(&mut h, concat!("Version ", env!("CARGO_PKG_VERSION")));
}

#[test]
fn copy_caption_in_launcher_version_menu() {
    let message = "Could not load releases (error 503)";
    let mut ev = events();
    ev.push(Event::Versions { app: artcraft_launcher_core::catalog::LAUNCHER_ID.into(), result: Err(message.into()) });
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.set_size(egui::vec2(1180.0, 920.0));
    h.run_steps(6);
    open_settings_category(&mut h, "Updates");
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Launcher version").click();
    h.run_steps(5);
    assert_caption_copies(&mut h, message);
}

/// The launcher's own list in Settings sizes the launcher's download for this machine.
#[test]
fn the_launcher_version_list_sizes_the_launchers_download() {
    let mut r = release("artcraft-launcher", "0.9.0", NOW);
    r.assets[0].sha256 = Some("0".repeat(64));
    let mut ev = events();
    ev.push(Event::Versions { app: artcraft_launcher_core::catalog::LAUNCHER_ID.into(), result: Ok(vec![r]) });
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    open_settings_category(&mut h, "Updates");
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Launcher version").click();
    h.run_steps(5);
    let facts = row_facts(&h, "v0.9.0 (latest release)").unwrap_or_default();
    assert!(facts.starts_with("Oct ") && facts.ends_with(", 2026 · 150 MB"), "{facts:?}");
    assert_eq!(painted_facts(&h, "v0.9.0 (latest release)").map(|(text, _)| text), Some(facts));
}

/// The launcher updates itself from the format it was installed as; until the backend knows it,
/// the manual download stands in, but not on Linux, where any format could be running.
#[test]
fn the_launcher_version_list_sizes_what_its_self_update_downloads() {
    use artcraft_launcher_core::PackageKind::{AppImage, PortableZip};
    let windows = Platform { os: Os::Windows, arch: Arch::X64 };
    let linux = Platform { os: Os::Linux, arch: Arch::X64 };
    let on_windows = release_with("artcraft-launcher", "0.9.0", &[("windows-x64.msi", 120), ("windows-x64-portable.zip", 90)]);
    let on_linux = release_with("artcraft-launcher", "0.9.0", &[("linux-x86_64.AppImage", 150), ("linux-x86_64.deb", 100)]);
    let cases = [
        (windows, Some(PortableZip), &on_windows, Some("90 MB"), "a portable launcher updates from the ZIP"),
        (windows, None, &on_windows, Some("120 MB"), "not known yet: the manual download, the MSI"),
        (linux, Some(AppImage), &on_linux, Some("150 MB"), "an AppImage launcher updates from the AppImage"),
        (linux, None, &on_linux, None, "not known on Linux: no guess"),
    ];
    for (platform, launcher_kind, r, size, why) in cases {
        let (h, _, _) = launcher_menu_on(Machine { platform, launcher_kind, ..Machine::default() }, vec![r.clone()]);
        let facts = row_facts(&h, "v0.9.0 (latest release)").unwrap_or_default();
        let tail = size.map_or_else(|| ", 2026".to_string(), |size| format!(", 2026 · {size}"));
        assert!(facts.starts_with("Oct ") && facts.ends_with(&tail), "{why}: {facts:?}");
    }
}

#[test]
/// The version dialog's Install follows the same answer as the card's "Install version X": for a
/// copy the backend can't replace with the chosen version (installed outside the launcher, say),
/// it is greyed out, says why on hover, and clicking it sends no install.
fn the_version_dialog_wont_install_a_version_the_install_would_refuse() {
    let pin = signed_photocraft("0.4.0");
    let (mut h, sent, queue) = version_menu(pin.clone(), vec![signed_photocraft("0.5.0"), pin]);
    queue.borrow_mut().push(Event::Installable { app: "photocraft".into(), installable: false });
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "v0.4.0").next().unwrap().click();
    h.run_steps(8);
    sent.borrow_mut().clear();
    let row = h.get_by_label("Close").rect().center().y;
    let install = h
        .get_all_by_label("Install version v0.4.0")
        .find(|n| (n.rect().center().y - row).abs() < 4.0)
        .expect("the dialog shows Install for the chosen version");
    assert!(install.accesskit_node().is_disabled(), "the install would be refused");
    install.hover();
    h.run_steps(4);
    assert!(h.query_all_by_label_contains("can't install version v0.4.0 over this copy").next().is_some(), "it says why");
    h.get_all_by_label("Install version v0.4.0").find(|n| (n.rect().center().y - row).abs() < 4.0).unwrap().click();
    h.run_steps(4);
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::Install { .. })), "{:?}", sent.borrow());
}

/// Windows, with PhotoCraft as Windows Installer registered it: `v` holds only what the registry has.
fn windows_with_msi_photocraft(v: &str) -> Machine {
    let installed = Installed {
        version: version::parse(v),
        source: InstallSource::Msi,
        location: r"C:\Program Files\ArtCraft\PhotoCraft\photocraft.exe".into(),
        package: Some("{6B1C1C1E-0E0B-4B6B-9C59-2C1D2E3F4A5B}".into()),
        externally_managed: false,
        origin: None,
        installation: None,
    };
    Machine {
        platform: Platform { os: Os::Windows, arch: Arch::X64 },
        more: vec![Event::Detected { app: "photocraft".into(), installed: Some(installed) }],
        ..Default::default()
    }
}

/// PhotoCraft's published releases in #1617: a release candidate and the latest release.
fn rc_and_latest() -> (Release, Release) {
    let mut rc = windows_photocraft("0.24.0-rc.1");
    rc.prerelease = true;
    (rc, windows_photocraft("0.23.1"))
}

/// The installs `sent` asked for.
fn installs(sent: &RefCell<Vec<Command>>) -> Vec<Command> {
    sent.borrow()
        .iter()
        .filter(|c| matches!(c, Command::Install { .. } | Command::InstallChosen { .. } | Command::InstallAll { .. }))
        .cloned()
        .collect()
}

/// The dialog's own button labelled `label`, on its Close button's row (the card can show the same label).
fn dialog_button<'h>(h: &'h Harness<'static, Option<LauncherUi>>, label: &'h str) -> egui_kittest::Node<'h> {
    let row = h.get_by_label("Close").rect().center().y;
    h.get_all_by_label(label).find(|n| (n.rect().center().y - row).abs() < 4.0).expect("the dialog shows the button")
}

#[test]
/// Going back from a copy whose release was withdrawn, with nothing published to put back
/// (#1738): Install is offered, the backend asks first, and the question says that a failure
/// leaves the app uninstalled. Going ahead sends the same release with that answer.
fn a_withdrawn_copy_goes_back_once_the_person_agrees_to_no_way_back() {
    let latest = windows_photocraft("0.23.1");
    let (mut h, sent, queue) = version_menu_on(windows_with_msi_photocraft("0.24.0"), latest.clone(), vec![latest]);
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "v0.23.1 (latest release)").next().expect("the latest release is offered").click();
    h.run_steps(4);
    let install = dialog_button(&h, "Install version v0.23.1");
    assert!(!install.accesskit_node().is_disabled(), "going back asks instead of being refused");
    sent.borrow_mut().clear();
    install.click();
    h.run_steps(4);
    assert_eq!(installs(&sent), [Command::InstallChosen { app: "photocraft".into(), tag: "v0.23.1".into(), fallback: None }]);
    queue.borrow_mut().extend([
        Event::GoBackFallback { app: "photocraft".into(), installed: "0.24.0".into(), chosen: "v0.23.1".into(), fallback: WayBack::Nothing },
        Event::JobFinished {
            app: "photocraft".into(),
            result: Err("PhotoCraft 0.24.0 isn't published, so going back waits for your answer.".into()),
        },
    ]);
    h.run_steps(6);
    h.get_by_label_contains("if going back to 0.23.1 fails, the launcher can't put it back");
    sent.borrow_mut().clear();
    h.get_by_label("Go back").click();
    h.run_steps(4);
    let agreed = Command::InstallChosen { app: "photocraft".into(), tag: "v0.23.1".into(), fallback: Some(WayBack::Nothing) };
    assert_eq!(installs(&sent), [agreed], "{:?}", sent.borrow());
}

#[test]
/// Going back from an installed release candidate to the latest release, picked in the version
/// dialog, asks the backend to go back by name and keeps following the latest release, so the
/// next release is offered as an update again (#1617).
fn going_back_to_the_latest_release_keeps_following_releases() {
    let (rc, latest) = rc_and_latest();
    let (mut h, sent, queue) = version_menu_on(windows_with_msi_photocraft("0.24.0-rc.1"), latest.clone(), vec![rc, latest]);
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "v0.23.1 (latest release)").next().expect("the latest release is offered").click();
    h.run_steps(4);
    sent.borrow_mut().clear();
    dialog_button(&h, "Install version v0.23.1").click();
    h.run_steps(4);
    let picked = Command::InstallChosen { app: "photocraft".into(), tag: "v0.23.1".into(), fallback: None };
    assert_eq!(installs(&sent), [picked], "{:?}", sent.borrow());
    assert_eq!(h.state().as_ref().unwrap().settings.versions.get("photocraft"), None, "still following the latest release");
    // Rolled back, and a newer release comes out: it is an update again.
    let mut back = windows_with_msi_photocraft("0.23.1").more;
    back.push(Event::Latest { app: "photocraft".into(), latest: LatestRelease::Found(windows_photocraft("0.23.2")), from: Origin::GitHub });
    queue.borrow_mut().extend(back);
    h.run_steps(6);
    h.get_by_label_contains("Update to 0.23.2");
}

#[test]
/// A copy Windows registered as 0.24.0, with no record of which release it was, can go back to the
/// latest release once the person agrees that a failure puts the 0.24.0 release candidate back.
fn a_stuck_copy_goes_back_to_the_latest_release_after_a_warning() {
    let (rc, latest) = rc_and_latest();
    let (mut h, sent, queue) = version_menu_on(windows_with_msi_photocraft("0.24.0"), latest.clone(), vec![rc, latest]);
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "v0.23.1 (latest release)").next().expect("the latest release is offered").click();
    h.run_steps(4);
    dialog_button(&h, "Install version v0.23.1").click();
    h.run_steps(4);
    queue.borrow_mut().extend([
        Event::GoBackFallback {
            app: "photocraft".into(),
            installed: "0.24.0".into(),
            chosen: "v0.23.1".into(),
            fallback: WayBack::Release("v0.24.0-rc.1".into()),
        },
        Event::JobFinished {
            app: "photocraft".into(),
            result: Err("PhotoCraft 0.24.0 isn't published, so going back waits for your answer.".into()),
        },
    ]);
    h.run_steps(6);
    h.get_by_label_contains("if going back to 0.23.1 fails, the launcher reinstalls 0.24.0-rc.1 instead");
    assert!(h.query_by_label_contains("waits for your answer").is_none(), "the question says it all, without an error toast");
    sent.borrow_mut().clear();
    h.get_by_label("Go back").click();
    h.run_steps(4);
    let agreed = Command::InstallChosen { app: "photocraft".into(), tag: "v0.23.1".into(), fallback: Some(WayBack::Release("v0.24.0-rc.1".into())) };
    assert_eq!(installs(&sent), std::slice::from_ref(&agreed), "{:?}", sent.borrow());
    // The connection drops mid-download: Resume asks for the same release by name, with the same answer.
    queue.borrow_mut().extend([
        Event::Paused { app: "photocraft".into(), download: Some(PausedDownload { done: 10 << 20, total: 120 << 20 }) },
        Event::JobFinished { app: "photocraft".into(), result: Err(artcraft_launcher_core::protocol::PAUSED.into()) },
    ]);
    h.run_steps(6);
    sent.borrow_mut().clear();
    let resumes = h.query_all_by_label_contains("Resume").count();
    for n in 0..resumes {
        let node = h.query_all_by_label_contains("Resume").nth(n).expect("still there");
        node.scroll_to_me();
        h.run_steps(2);
        h.query_all_by_label_contains("Resume").nth(n).expect("still there").click();
        h.run_steps(3);
    }
    assert!(installs(&sent).contains(&agreed), "{:?}", sent.borrow());
    assert!(!installs(&sent).contains(&Command::Install { app: "photocraft".into() }), "{:?}", sent.borrow());
}

#[test]
/// A download paused because the connection keeps dropping ends the job as a pause, not a
/// failure: the agreed request by name survives, and Resume sends it again with the same release
/// and the same fallback rather than a plain install (#1621).
fn a_connection_caused_pause_keeps_the_agreed_version() {
    let (rc, latest) = rc_and_latest();
    let (mut h, sent, queue) = version_menu_on(windows_with_msi_photocraft("0.24.0"), latest.clone(), vec![rc, latest]);
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "v0.23.1 (latest release)").next().expect("the latest release is offered").click();
    h.run_steps(4);
    dialog_button(&h, "Install version v0.23.1").click();
    h.run_steps(4);
    queue.borrow_mut().extend([
        Event::GoBackFallback {
            app: "photocraft".into(),
            installed: "0.24.0".into(),
            chosen: "v0.23.1".into(),
            fallback: WayBack::Release("v0.24.0-rc.1".into()),
        },
        Event::JobFinished {
            app: "photocraft".into(),
            result: Err("PhotoCraft 0.24.0 isn't published, so going back waits for your answer.".into()),
        },
    ]);
    h.run_steps(6);
    sent.borrow_mut().clear();
    h.get_by_label("Go back").click();
    h.run_steps(4);
    let agreed = Command::InstallChosen { app: "photocraft".into(), tag: "v0.23.1".into(), fallback: Some(WayBack::Release("v0.24.0-rc.1".into())) };
    assert_eq!(installs(&sent), std::slice::from_ref(&agreed), "{:?}", sent.borrow());
    // The connection keeps dropping: the download pauses, and the job ends as a pause that says so.
    queue.borrow_mut().extend([
        Event::Paused { app: "photocraft".into(), download: Some(PausedDownload { done: 10 << 20, total: 120 << 20 }) },
        Event::JobFinished { app: "photocraft".into(), result: Err(artcraft_launcher_core::protocol::PAUSED_BY_CONNECTION.into()) },
    ]);
    h.run_steps(6);
    h.get_by_label_contains("the connection keeps dropping");
    sent.borrow_mut().clear();
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Retry").scroll_to_me();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Retry").click();
    h.run_steps(3);
    assert!(installs(&sent).contains(&agreed), "{:?}", sent.borrow());
    assert!(!installs(&sent).contains(&Command::Install { app: "photocraft".into() }), "{:?}", sent.borrow());
}

#[test]
/// The version dialog installs the latest release its list names, the row the person picked, and
/// waits while the check still has an older release on screen.
fn the_dialog_waits_for_the_latest_release_it_names() {
    let (rc, latest) = rc_and_latest();
    let older = windows_photocraft("0.23.0");
    let (mut h, sent, queue) = version_menu_on(windows_with_msi_photocraft("0.24.0-rc.1"), older.clone(), vec![rc, latest.clone(), older]);
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "v0.23.1 (latest release)").next().expect("the latest release is offered").click();
    h.run_steps(4);
    assert!(dialog_button(&h, "Install version v0.23.1").accesskit_node().is_disabled(), "v0.23.0 is still the checked release");
    assert!(h.query_by_label("Install version v0.23.0").is_none(), "the older checked release is never offered");
    queue.borrow_mut().push(Event::Latest { app: "photocraft".into(), latest: LatestRelease::Found(latest), from: Origin::GitHub });
    h.run_steps(4);
    sent.borrow_mut().clear();
    dialog_button(&h, "Install version v0.23.1").click();
    h.run_steps(4);
    assert_eq!(installs(&sent), [Command::InstallChosen { app: "photocraft".into(), tag: "v0.23.1".into(), fallback: None }]);
}

#[test]
/// A Debian package can't go back to an older version (nothing could put it back), so the chosen
/// older version is greyed out with the reason, beside Open.
fn a_system_package_cant_go_back_and_says_why() {
    let mut ev = events();
    ev.push(Event::Detected {
        app: "photocraft".into(),
        installed: Some(Installed {
            version: version::parse("0.4.1"),
            source: InstallSource::Deb,
            location: "/usr/bin/photocraft".into(),
            package: Some("photocraft".into()),
            externally_managed: false,
            origin: None,
            installation: None,
        }),
    });
    ev.push(Event::Latest { app: "photocraft".into(), latest: LatestRelease::Found(release("photocraft", "0.4.0", NOW)), from: Origin::GitHub });
    let (mut h, sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.state_mut()
        .as_mut()
        .expect("the harness built the launcher")
        .settings
        .versions
        .insert("photocraft".into(), artcraft_launcher_core::protocol::VersionTrack::Pinned("v0.4.0".into()));
    h.run_steps(8);
    let install = h.get_by_label("Install version v0.4.0");
    assert!(install.accesskit_node().is_disabled(), "a system package can't go back");
    install.hover();
    h.run_steps(4);
    h.get_by_label_contains("isn't available for this kind of install yet");
    sent.borrow_mut().clear();
    h.get_by_label("Install version v0.4.0").click();
    h.run_steps(2);
    assert!(installs(&sent).is_empty(), "{:?}", sent.borrow());
}

#[test]
/// A custom-folder install opens a confirmation dialog with no command until Install; the
/// chosen root and per-app folder are persisted, Configure precedes Install, and Cancel keeps
/// no override.
fn a_fresh_install_confirms_the_folder_and_configures_before_installing() {
    let picked = Rc::new(RefCell::new(None));
    let (mut h, sent) = folder_harness(picked.clone());
    h.run_steps(8);
    open_settings_category(&mut h, "Storage");
    h.get_all_by_label("Change").next().expect("the install folder's Change button").scroll_to_me();
    h.run_steps(4);
    *picked.borrow_mut() = Some("/Volumes/Craft Apps".into());
    h.get_all_by_label("Change").next().expect("the install folder's Change button").click();
    h.run_steps(3);
    assert_eq!(h.state().as_ref().unwrap().settings.install_locations.root.as_deref(), Some("/Volumes/Craft Apps"));
    h.get_by_label("Done").click();
    h.run_steps(3);
    sent.borrow_mut().clear();
    h.get_by_label("Install").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Install").click();
    h.run_steps(4);
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::Install { .. })));
    h.get_by_label("Apps are placed inside this folder.");
    h.check_accessibility();
    snapshot(&mut h, "install-folder-confirmation");
    *picked.borrow_mut() = Some("/Volumes/Photo".into());
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    assert!(h.state().as_ref().unwrap().settings.install_locations.per_app.is_empty());
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(h.state().as_ref().unwrap().settings.install_locations.per_app.is_empty());
    h.get_by_label("Install").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Install").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Install folder").click();
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Install folder").type_text("/Volumes/Typed Photo");
    h.run_steps(3);
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    assert_eq!(h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Install folder").value().as_deref(), Some("/Volumes/Typed Photo"));
    sent.borrow_mut().clear();
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Install").last().unwrap().click();
    h.run_steps(2);
    let commands = install_commands(&sent);
    assert!(matches!(commands.first(), Some(Command::Configure(options))
        if options.install_locations.root.as_deref() == Some("/Volumes/Craft Apps")
        && options.install_locations.folder("photocraft") == Some("/Volumes/Typed Photo")));
    assert_eq!(commands.get(1), Some(&Command::Install { app: "photocraft".into() }));
}

#[test]
fn use_default_removes_an_app_override_and_settings_can_reset_the_root() {
    let picked = Rc::new(RefCell::new(Some("/Volumes/Photo".into())));
    let (mut h, sent) = folder_harness(picked);
    h.run_steps(8);
    h.state_mut().as_mut().unwrap().settings.install_locations.root = Some("/Volumes/Craft Apps".into());
    h.state_mut().as_mut().unwrap().settings.install_locations.per_app.insert("photocraft".into(), "/Volumes/Old Photo".into());
    h.run_steps(2);
    h.get_by_label("Install").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Install").click();
    h.run_steps(3);
    h.get_by_label("Use default").click();
    h.run_steps(2);
    sent.borrow_mut().clear();
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Install").last().unwrap().click();
    h.run_steps(2);
    assert!(h.state().as_ref().unwrap().settings.install_locations.per_app.is_empty());
    assert!(
        matches!(install_commands(&sent).first(), Some(Command::Configure(options)) if options.install_locations.folder("photocraft") == Some("/Volumes/Craft Apps"))
    );
    open_settings_category(&mut h, "Storage");
    h.get_by_label("Use default").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Use default").click();
    h.run_steps(2);
    assert_eq!(h.state().as_ref().unwrap().settings.install_locations.root, None);
}

/// The folder field and Browse are one joined control: Browse starts after the field, not over
/// its end, and so reaches the row's right edge, where "Use default" under it also ends.
#[test]
fn browse_joins_the_folder_field_without_covering_it() {
    let (mut h, _sent) = folder_harness(Rc::new(RefCell::new(None)));
    h.run_steps(8);
    h.get_by_label("Install").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Install").click();
    h.run_steps(3);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Install folder").rect();
    let browse = h.get_by_label("Browse…").rect();
    let reset = h.get_by_label("Use default").rect();
    assert!(browse.left() > field.right(), "Browse {browse:?} starts inside the field {field:?}");
    assert!((browse.right() - reset.right()).abs() < 2.0, "Browse {browse:?} and Use default {reset:?} end apart");
}

/// Where the dialog is too narrow for the field and Browse side by side, Browse goes under the
/// field, and neither runs past the other's right edge. The explanation under them wraps.
#[test]
fn browse_goes_under_the_folder_field_when_the_dialog_is_narrow() {
    let (mut h, _sent) = folder_harness(Rc::new(RefCell::new(None)));
    h.run_steps(8);
    h.get_by_label("Install").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Install").click();
    h.run_steps(3);
    h.set_size(egui::vec2(240.0, 700.0));
    h.run_steps(4);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Install folder").rect();
    // The narrow window's toolbar has a Browse of its own; the dialog's is drawn after it.
    let browse = h.get_all_by_label("Browse…").last().unwrap().rect();
    assert!(browse.top() >= field.bottom(), "Browse {browse:?} is not under the field {field:?}");
    assert!(browse.right() <= field.right() + 13.0, "Browse {browse:?} runs past the field {field:?}");
    // The explanation wraps in what "Use default" leaves, so the two do not share any space.
    let note = h.get_by_label("Apps are placed inside this folder.").rect();
    let reset = h.get_by_label("Use default").rect();
    assert!(note.right() <= reset.left(), "the explanation {note:?} runs under Use default {reset:?}");
}

/// The field's painted box is wider than its text: a click on the box's edge still focuses it.
#[test]
fn a_click_on_the_folder_fields_edge_focuses_it() {
    let (mut h, _sent) = folder_harness(Rc::new(RefCell::new(None)));
    h.run_steps(8);
    h.get_by_label("Install").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Install").click();
    h.run_steps(3);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Install folder").rect();
    let edge = egui::pos2(field.left() - 6.0, field.center().y);
    h.event(egui::Event::PointerMoved(edge));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: edge, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    assert!(h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Install folder").accesskit_node().is_focused());
}

/// The install-folder fields' default comes from the host, so a person sees the real folder a
/// fresh install uses (here `/Applications`) instead of only "System default", and a saved root
/// override replaces it. The default is the same value the empty field's hint shows.
#[test]
fn the_install_folder_fields_default_to_the_hosts_answer() {
    struct DefaultHost {
        picked: Rc<RefCell<Option<String>>>,
        initial: Rc<RefCell<Option<Option<String>>>>,
    }
    impl Host for DefaultHost {
        fn pick_folder(&mut self, initial: Option<&str>) -> Option<String> {
            *self.initial.borrow_mut() = Some(initial.map(str::to_string));
            self.picked.borrow_mut().take()
        }
        fn default_install_folder(&mut self, _kind: artcraft_launcher_core::PackageKind, _arch: Option<Arch>) -> Option<String> {
            Some("/Applications".into())
        }
    }
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let sent = Rc::new(RefCell::new(Vec::new()));
    let mut backend = Some(Fake {
        downloads: Default::default(),
        events: vec![
            Event::Latest { app: "photocraft".into(), latest: LatestRelease::Found(release("photocraft", "0.6.0", NOW)), from: Origin::GitHub },
            Event::Detected { app: "photocraft".into(), installed: None },
        ],
        sent: sent.clone(),
        manage: true,
        pictures: Rc::default(),
        asked: vec![],
        clock: Rc::new(Cell::new(NOW)),
    });
    let picked = Rc::new(RefCell::new(None));
    let initial = Rc::new(RefCell::new(None));
    let mut host = DefaultHost { picked: picked.clone(), initial: initial.clone() };
    let harness = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 900.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if let Some(backend) = backend.take() {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), Settings { notify: false, ..Default::default() }));
            }
            if let Some(launcher) = state {
                launcher.logic(ui.ctx(), &mut host);
                launcher.ui(ui, &mut host);
            }
        },
        None,
    );
    let mut h = harness;
    h.run_steps(8);
    // Settings' install folder starts at the host's default.
    open_settings_category(&mut h, "Storage");
    h.get_all_by_label("Change").next().expect("the install folder's Change button").scroll_to_me();
    h.run_steps(4);
    h.get_all_by_label("Change").next().expect("the install folder's Change button").click();
    h.run_steps(3);
    assert_eq!(initial.borrow().as_ref(), Some(&Some("/Applications".into())));
    h.get_by_label("Done").click();
    h.run_steps(3);
    // So does the per-app install dialog's folder, and a saved root override replaces it.
    h.get_by_label("Install").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Install").click();
    h.run_steps(3);
    h.get_by_label("Browse…").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    assert_eq!(initial.borrow().as_ref(), Some(&Some("/Applications".into())));
    h.state_mut().as_mut().unwrap().settings.install_locations.root = Some("/Volumes/Craft Apps".into());
    h.run_steps(3);
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    assert_eq!(initial.borrow().as_ref(), Some(&Some("/Volumes/Craft Apps".into())));
    h.check_accessibility();
}

/// A host whose default folder names the package it was asked about (`Msi X86`), and answers
/// nothing when the architecture is unknown, as the desktop host does for an MSI.
/// What Browse was last opened at: `None` until it is clicked.
type BrowsedFrom = Rc<RefCell<Option<Option<String>>>>;

struct PackageHost {
    initial: BrowsedFrom,
}
impl Host for PackageHost {
    fn pick_folder(&mut self, initial: Option<&str>) -> Option<String> {
        *self.initial.borrow_mut() = Some(initial.map(str::to_string));
        None
    }
    fn default_install_folder(&mut self, kind: artcraft_launcher_core::PackageKind, arch: Option<Arch>) -> Option<String> {
        Some(format!("{kind:?} {:?}", arch?))
    }
}

/// A Windows launcher whose apps publish only the named assets, with `preferred` formats saved.
/// Returns the harness and what Browse was last opened at.
fn windows_package_harness(
    apps: &[(&str, &[&str])],
    preferred: Vec<artcraft_launcher_core::PackageKind>,
) -> (Harness<'static, Option<LauncherUi>>, BrowsedFrom) {
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let mut events = Vec::new();
    for (id, assets) in apps {
        let mut latest = release(id, "0.6.0", NOW);
        latest.assets = assets.iter().map(|name| Asset { name: (*name).into(), size: 1, url: format!("https://x/{name}"), sha256: None }).collect();
        events.push(Event::Latest { app: (*id).into(), latest: LatestRelease::Found(latest), from: Origin::GitHub });
        events.push(Event::Detected { app: (*id).into(), installed: None });
    }
    let fake = Fake {
        downloads: Default::default(),
        events,
        sent: Rc::default(),
        manage: true,
        pictures: Rc::default(),
        asked: vec![],
        clock: Rc::new(Cell::new(NOW)),
    };
    let mut backend: Option<Box<dyn Backend>> = Some(Box::new(PlatformFake { inner: fake, platform: Platform { os: Os::Windows, arch: Arch::X64 } }));
    let initial = Rc::new(RefCell::new(None));
    let mut host = PackageHost { initial: initial.clone() };
    let harness = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 900.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if let Some(backend) = backend.take() {
                let settings = Settings { notify: false, preferred_kinds: preferred.clone(), ..Default::default() };
                *state = Some(LauncherUi::new(ui.ctx(), backend, settings));
            }
            if let Some(launcher) = state {
                launcher.logic(ui.ctx(), &mut host);
                launcher.ui(ui, &mut host);
            }
        },
        None,
    );
    (harness, initial)
}

/// The install dialog's default follows the package the backend will really install: Portable
/// ZIP is preferred, but this release ships only a 32-bit MSI, so the app goes into the 32-bit
/// Program Files and not the launcher's `apps` folder.
#[test]
fn the_install_folder_default_follows_the_package_the_backend_falls_back_to() {
    let (mut h, initial) =
        windows_package_harness(&[("photocraft", &["photocraft-0.6.0-windows-x86.msi"])], vec![artcraft_launcher_core::PackageKind::PortableZip]);
    h.run_steps(8);
    h.get_by_label("Install").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Install").click();
    h.run_steps(3);
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    assert_eq!(initial.borrow().as_ref(), Some(&Some("Msi X86".into())));
}

/// Settings covers every app, so it shows a folder only when every app's package shares one: a
/// 32-bit-only app beside a 64-bit one leaves it at "System default".
#[test]
fn settings_shows_a_default_folder_only_when_every_app_shares_it() {
    let open_settings_browse = |apps: &[(&str, &[&str])]| {
        let (mut h, initial) = windows_package_harness(apps, vec![]);
        h.run_steps(8);
        open_settings_category(&mut h, "Storage");
        h.get_all_by_label("Change").next().expect("the install folder's Change button").scroll_to_me();
        h.run_steps(4);
        h.get_all_by_label("Change").next().expect("the install folder's Change button").click();
        h.run_steps(3);
        initial.take()
    };
    let x64 = ["photocraft-0.6.0-windows-x64.msi", "photocraft-0.6.0-windows-x86.msi"];
    let shared = open_settings_browse(&[("photocraft", &x64), ("vectorcraft", &["vectorcraft-0.6.0-windows-x64.msi"])]);
    assert_eq!(shared, Some(Some("Msi X64".into())));
    let mixed = open_settings_browse(&[("photocraft", &x64), ("vectorcraft", &["vectorcraft-0.6.0-windows-x86.msi"])]);
    assert_eq!(mixed, Some(None));
}

#[cfg(windows)]
#[test]
fn windows_package_choice_can_select_portable_and_configures_the_backend() {
    let (mut h, sent) = harness_full(
        events(),
        ViewMode::Grid,
        egui::Theme::Light,
        true,
        1.0,
        artcraft_launcher_ui_egui::TitleBar::Native,
        Rc::default(),
        Some(Platform { os: Os::Windows, arch: Arch::X64 }),
        None,
    );
    h.run_steps(8);
    open_settings_category(&mut h, "Storage");
    h.get_by_value("Installer (.msi)").click();
    h.run_steps(2);
    h.get_by_label("Portable (.zip)").click();
    h.run_steps(3);
    assert_eq!(h.state().as_ref().unwrap().settings.preferred_kinds, [artcraft_launcher_core::PackageKind::PortableZip]);
    assert!(
        sent.borrow()
            .iter()
            .any(|command| matches!(command, Command::Configure(options) if options.kinds == [artcraft_launcher_core::PackageKind::PortableZip]))
    );
}

/// The narrow 1000 x 700 native window that first showed it: a ComboBox grows to the width its
/// layout offers, so an unconstrained one started at the label's last glyph and painted over
/// "Install new apps as". The test reads the real widget rects, not a snapshot.
#[test]
fn a_narrow_settings_row_keeps_its_control_clear_of_its_label() {
    let (mut h, _sent) = harness_full(
        events(),
        ViewMode::Grid,
        egui::Theme::Light,
        true,
        1.0,
        artcraft_launcher_ui_egui::TitleBar::Native,
        Rc::default(),
        Some(Platform { os: Os::Windows, arch: Arch::X64 }),
        None,
    );
    h.set_size(egui::vec2(1000.0, 700.0));
    h.run_steps(6);
    open_settings_category(&mut h, "Storage");
    h.get_by_role_and_label(egui::accesskit::Role::Label, "Install new apps as").scroll_to_me();
    h.run_steps(3);
    let label = h.get_by_role_and_label(egui::accesskit::Role::Label, "Install new apps as").rect();
    // Several combo boxes are on the settings page; the format chooser is the one with this label.
    let combo = h
        .query_all_by_role(egui::accesskit::Role::ComboBox)
        .find(|node| node.accesskit_node().label().as_deref() == Some("Install new apps as"))
        .expect("the install-format chooser is on screen")
        .rect();
    assert!(!label.intersects(combo), "the label {label:?} overlaps its combo box {combo:?}");
    // On one row the name and its help line are centred on the control, so the control's height
    // spans the name; stacked, the control is under them.
    let one_row = combo.top() <= label.center().y && combo.bottom() >= label.center().y;
    assert!(
        one_row && combo.left() >= label.right() + 4.0 || combo.top() >= label.bottom() + 4.0,
        "the label {label:?} and its combo box {combo:?} must keep a clear gap, on one row or stacked"
    );
}

/// Drives the real launcher lifecycle (`logic` then `ui`) in one `Context::run_ui` pass, optionally
/// asking egui for a discarded second pass over the same input.
fn drive_launcher(launcher: &mut LauncherUi, ctx: &egui::Context, events: Vec<egui::Event>, time: f64, two_passes: bool) {
    let mut first = two_passes;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 1200.0))),
        time: Some(time),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |root| {
        if first {
            first = false;
            root.ctx().request_discard("test: force a second pass");
        }
        launcher.logic(&root.ctx().clone(), &mut NoHost);
        launcher.ui(root, &mut NoHost);
    });
    // Headless: no renderer consumes texture deltas (pin icons, fonts). Clear before drop.
    out.textures_delta.clear();
}

/// Drives one pointer gesture as move, press and release over separate frames, optionally
/// asking for a discarded second pass on release.
fn click_steps(launcher: &mut LauncherUi, ctx: &egui::Context, at: egui::Pos2, time: f64, two_passes_on_release: bool) {
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    drive_launcher(launcher, ctx, vec![egui::Event::PointerMoved(at)], time, false);
    drive_launcher(launcher, ctx, vec![button(true)], time + 0.1, false);
    drive_launcher(launcher, ctx, vec![button(false)], time + 0.2, two_passes_on_release);
}

/// Counts the `Install` commands among the recorded backend commands.
fn install_count(sent: &RefCell<Vec<Command>>) -> usize {
    sent.borrow().iter().filter(|c| matches!(c, Command::Install { .. })).count()
}

/// The AccessKit target of a visible widget, as an assistive technology would address it.
fn accesskit_target(h: &Harness<'_, Option<LauncherUi>>, label: &str) -> (egui::accesskit::NodeId, egui::accesskit::TreeId) {
    h.get_by_label(label).accesskit_node().locate()
}

/// The semantic click a screen reader emits for `target`, addressed exactly as the tree did.
fn accesskit_click(target: (egui::accesskit::NodeId, egui::accesskit::TreeId)) -> egui::Event {
    egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        target_node: target.0,
        target_tree: target.1,
        action: egui::accesskit::Action::Click,
        data: None,
    })
}

/// Runs one visible frame with a semantic (AccessKit) click delivered on every egui pass, or over
/// one pass only when `two_passes` is false. This is the actual UI path: delivering the same click
/// on a discarded pass lets a button's own `clicked()` handler queue its action twice, so a call
/// site that bypasses `act_command`/`act` is caught instead of being hidden by egui's
/// first-pass-only pointer events.
///
/// An AccessKit request belongs to the `RawInput` of a pass, exactly as kittest queues it;
/// inserting it with `Context::input_mut` after `begin_pass` is too late in 0.37. `run_ui` also
/// spends the raw events on its first pass and re-runs the second pass without them, so the passes
/// are driven explicitly. They share one `cumulative_frame_nr` (the action boundary's visible-frame
/// identity): `run_ui` advances that counter once per visible frame, while `begin_pass`/`end_pass`
/// do not. The empty priming frame starts a fresh frame without drawing anything.
fn drive_accesskit_click(
    launcher: &mut LauncherUi,
    ctx: &egui::Context,
    target: (egui::accesskit::NodeId, egui::accesskit::TreeId),
    time: f64,
    two_passes: bool,
) {
    let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 1200.0));
    let mut priming = ctx.run_ui(egui::RawInput { screen_rect: Some(screen_rect), time: Some(time), ..Default::default() }, |_| {});
    priming.textures_delta.clear();
    let passes = if two_passes { 2 } else { 1 };
    for pass in 0..passes {
        ctx.begin_pass(egui::RawInput {
            screen_rect: Some(screen_rect),
            time: Some(time),
            events: vec![accesskit_click(target)],
            ..Default::default()
        });
        ctx.root_ui(|root| {
            if two_passes && pass == 0 {
                root.ctx().request_discard("test: repeat the semantic click in this frame");
            }
            // Match Harness::build_ui_state's scope and frame: auto widget IDs include both.
            // Drawing directly in root_ui addresses different nodes than the captured tree.
            root.scope_builder(egui::UiBuilder::new(), |ui| {
                egui::Frame::central_panel(ui.style()).outer_margin(8.0).inner_margin(0.0).show(ui, |ui| {
                    launcher.logic(&ui.ctx().clone(), &mut NoHost);
                    launcher.ui(ui, &mut NoHost);
                });
            });
        });
        let mut out = ctx.end_pass();
        out.textures_delta.clear();
    }
}

/// The end-to-end shape of one pointer gesture per frame. A discarded second pass has no pointer
/// events (egui clears them after the first pass), so this alone cannot catch a call site that
/// bypasses the action boundary. The AccessKit-click tests below re-deliver the same semantic click
/// on every pass and therefore exercise the actual UI call sites twice in one visible frame.
#[test]
fn the_same_download_is_sent_once_across_discarded_passes_but_again_next_frame() {
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    let at = h.get_by_label("Update to 0.5.0").rect().center();
    let ctx = h.ctx.clone();
    let mut launcher = h.state_mut().take().expect("the harness built the launcher");

    sent.borrow_mut().clear();
    click_steps(&mut launcher, &ctx, at, 100.0, true);
    assert_eq!(install_count(&sent), 1, "one visible frame must send one install, not one per pass: {:?}", sent.borrow());

    // A new frame is a new user gesture: the guard from the previous frame must not swallow it.
    sent.borrow_mut().clear();
    click_steps(&mut launcher, &ctx, at, 200.0, false);
    assert_eq!(install_count(&sent), 1, "the next frame must accept the same action again: {:?}", sent.borrow());
}

#[test]
/// Clicking Open across a discarded second pass increments the launch counter once for the
/// visible frame.
fn opening_an_app_counts_once_across_discarded_passes() {
    let (mut h, _sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    let at = h.get_all_by_label("Open").next().expect("an up-to-date app has an Open button").rect().center();
    let ctx = h.ctx.clone();
    let mut launcher = h.state_mut().take().expect("the harness built the launcher");
    let before = launcher.settings.launches.values().copied().sum::<u32>();
    click_steps(&mut launcher, &ctx, at, 100.0, true);
    let after = launcher.settings.launches.values().copied().sum::<u32>();
    assert_eq!(after, before + 1, "one launch gesture increments the count once");
}

#[test]
/// The real Update button, clicked through AccessKit on every pass, crosses the action boundary
/// once per frame and again on the next frame.
fn the_actual_update_button_queues_once_across_a_discarded_pass() {
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    let target = accesskit_target(&h, "Update to 0.5.0");
    let ctx = h.ctx.clone();
    let mut launcher = h.state_mut().take().expect("the harness built the launcher");
    sent.borrow_mut().clear();
    drive_accesskit_click(&mut launcher, &ctx, target, 100.0, true);
    assert_eq!(install_count(&sent), 1, "the real Update button must cross the action boundary once: {:?}", sent.borrow());
    // The next visible frame is a new gesture, not a repeated pass.
    sent.borrow_mut().clear();
    drive_accesskit_click(&mut launcher, &ctx, target, 200.0, false);
    assert_eq!(install_count(&sent), 1, "the next frame must accept the same action again: {:?}", sent.borrow());
}

#[test]
/// The real Open button, clicked through AccessKit on every pass, delivers one `Launch` and
/// increments the count once.
fn the_actual_open_button_launches_once_across_a_discarded_pass() {
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    let target = h.get_all_by_label("Open").next().expect("an up-to-date app has an Open button").accesskit_node().locate();
    let ctx = h.ctx.clone();
    let mut launcher = h.state_mut().take().expect("the harness built the launcher");
    let before = launcher.settings.launches.values().copied().sum::<u32>();
    sent.borrow_mut().clear();
    drive_accesskit_click(&mut launcher, &ctx, target, 100.0, true);
    let launches = sent.borrow().iter().filter(|c| matches!(c, Command::Launch { .. })).count();
    assert_eq!(launches, 1, "the real Open button must deliver one launch, not one per pass: {:?}", sent.borrow());
    assert_eq!(launcher.settings.launches.values().copied().sum::<u32>(), before + 1, "the launch count increments once");
}

/// What the Open half beside PhotoCraft's update reads out (0.4.1 installed, 0.5.0 out).
const KEEP_PHOTOCRAFT: &str = "Open 0.4.1 without updating. 0.5.0 stays available.";

/// The commands `sent` holds for `app`: how many launches and how many installs, counting a
/// batched `InstallAll` (always used on Linux) that includes it.
fn launches_and_installs(sent: &RefCell<Vec<Command>>, app: &str) -> (usize, usize) {
    let sent = sent.borrow();
    let launches = sent.iter().filter(|c| matches!(c, Command::Launch { app: a, .. } if a == app)).count();
    let installs = sent
        .iter()
        .filter(|c| match c {
            Command::Install { app: a } => a == app,
            Command::InstallAll { apps } => apps.iter().any(|a| a == app),
            _ => false,
        })
        .count();
    (launches, installs)
}

#[test]
/// While an update waits, the main button is split: Open keeps the installed copy and only opens
/// it, Update installs. Open, Update and the `⋯` menu sit in that order on one line in the grid
/// and in the table's narrower action column.
fn an_update_can_open_the_installed_copy_without_updating() {
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, sent) = harness(view, egui::Theme::Dark, true);
        h.run_steps(8);
        let open = h.get_by_label(KEEP_PHOTOCRAFT).rect();
        let update = h.get_by_label("Update to 0.5.0").rect();
        let menu = h.get_by_label("More actions for PhotoCraft").rect();
        assert!((open.center().y - update.center().y).abs() < 1.0, "{view:?}: one line: {open:?} {update:?}");
        match view {
            ViewMode::Grid => {
                assert!(open.right() < update.left(), "{view:?}: Open left of Update: {open:?} {update:?}");
                assert!(menu.bottom() < open.top(), "{view:?}: menu sits in the card header above footer actions: {menu:?} {open:?}");
            }
            ViewMode::Table => {
                assert!(update.right() < open.left() && open.right() < menu.left(), "{view:?}: Update, Open, menu: {update:?} {open:?} {menu:?}");
                assert!((open.center().y - menu.center().y).abs() < 1.0, "{view:?}: row actions share a line: {open:?} {menu:?}");
            }
        }

        sent.borrow_mut().clear();
        h.get_by_label(KEEP_PHOTOCRAFT).click();
        h.run_steps(2);
        assert_eq!(launches_and_installs(&sent, "photocraft"), (1, 0), "{view:?}: Open launches and installs nothing: {:?}", sent.borrow());

        sent.borrow_mut().clear();
        h.get_by_label("Update to 0.5.0").click();
        h.run_steps(2);
        assert_eq!(launches_and_installs(&sent, "photocraft"), (0, 1), "{view:?}: Update installs: {:?}", sent.borrow());
    }
}

#[test]
fn wide_table_keeps_update_open_and_menu_in_the_row() {
    let (mut h, sent) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(8);
    let open = h.get_by_label(KEEP_PHOTOCRAFT).rect();
    let update = h.get_by_label("Update to 0.5.0").rect();
    let menu = h.get_by_label("More actions for PhotoCraft").rect();
    let pin = h.get_by_label("Pin PhotoCraft to top").rect();
    assert!(update.right() < open.left() && open.right() < pin.left() && pin.right() < menu.left());
    assert!((open.center().y - menu.center().y).abs() < 1.0);
    h.get_by_label(KEEP_PHOTOCRAFT).click();
    h.run_steps(2);
    assert_eq!(launches_and_installs(&sent, "photocraft"), (1, 0));
}

fn unavailable_community_apps(view: ViewMode) -> Harness<'static, Option<LauncherUi>> {
    let mut ev = events();
    for id in ["mailcraft", "notecraft"] {
        let mut incompatible = release(id, "1.0", NOW);
        incompatible.assets.clear();
        ev.push(Event::Latest { app: id.into(), latest: LatestRelease::Found(incompatible), from: Origin::ArtCraftApi });
    }
    let (mut h, _) = harness_with(ev, view, egui::Theme::Dark, true, 1.0);
    h.set_size(egui::vec2(1280.0, 900.0));
    h.run_steps(6);
    let ctx = h.ctx.clone();
    h.state_mut().as_mut().unwrap().preview_route(&ctx, "/apps?origin=community").unwrap();
    h.run_steps(4);
    h
}

#[test]
fn unavailable_grid_buttons_share_the_card_footer_inset() {
    let mut h = unavailable_community_apps(ViewMode::Grid);
    use artcraft_launcher_ui_egui::settings::IconSize;
    for (width, size) in [(1280.0, IconSize::Large), (1440.0, IconSize::Medium), (1280.0, IconSize::Small)] {
        h.state_mut().as_mut().unwrap().settings.icon_size = size;
        h.set_size(egui::vec2(width, 900.0));
        h.run_steps(4);
        for app in ["MailCraft", "NoteCraft"] {
            let card = h.get_by_label(&format!("{app} details")).rect();
            let action = h.get_all_by_label("Not available").find(|n| card.contains(n.rect().center())).unwrap().rect();
            let status = h.get_all_by_label("Not available here").find(|n| card.contains(n.rect().center())).unwrap().rect();
            let menu = h.get_by_label(&format!("More actions for {app}")).rect();
            assert!((action.right() - menu.right()).abs() < 1.0, "{app}: footer and menu should align");
            let left = status.left() - card.left();
            let right = card.right() - action.right();
            assert!(left > 0.0 && (right - left).abs() < 1.0, "{app} at {width}: left {left}, right {right}");
        }
    }
}

#[test]
fn unavailable_table_rows_keep_the_menu_inside_the_action_column() {
    let h = unavailable_community_apps(ViewMode::Table);
    let edge = h.get_all_by_label("Actions").next().unwrap().rect().right();
    for app in ["MailCraft", "NoteCraft"] {
        let menu = h.get_by_label(&format!("More actions for {app}")).rect();
        let pin = h.get_by_label(&format!("Pin {app} to top")).rect();
        let unavailable = h.get_all_by_label("Not available").find(|node| (node.rect().center().y - menu.center().y).abs() < 1.0).unwrap();
        assert!(unavailable.rect().right() < pin.left() && pin.right() < menu.left());
        assert!((menu.right() - edge).abs() <= 1.0, "{app}: {menu:?} extends past column edge {edge}");
    }
}

#[test]
/// Only an update offers the split: up-to-date apps keep their single Open, and an app not
/// installed has nothing to open. An update whose download is already here (Retry update) is
/// split too.
fn only_a_waiting_update_splits_the_main_button() {
    let mut ev = events();
    ev.push(Event::ReadyToInstall { app: "effectcraft".into(), ready: true });
    let (mut h, sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(8);
    let splits: Vec<String> = h.query_all_by_label_contains("without updating").filter_map(|n| n.accesskit_node().label()).collect();
    assert_eq!(splits.len(), 2, "PhotoCraft and EffectCraft wait for updates: {splits:?}");
    assert!(splits.iter().any(|l| l == "Open 0.5.0 without updating. 0.6.0 stays available."), "{splits:?}");
    // LightCraft and WordCraft are up to date: each still has one plain Open.
    assert!(h.query_all_by_label("Open").count() >= 2);
    h.get_by_label("Retry install");

    sent.borrow_mut().clear();
    h.get_by_label("Retry update to 0.6.0").click();
    h.run_steps(2);
    assert_eq!(launches_and_installs(&sent, "effectcraft"), (0, 1), "{:?}", sent.borrow());
}

#[test]
/// A newer release with nothing for this computer is no update: the app opens as it is, isn't
/// counted in Update all, and has no Update button that would fail with "has no download".
fn a_newer_release_without_a_download_here_is_not_offered_as_an_update() {
    let ev = no_photocraft_download_here(events());
    let (mut h, sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(8);
    assert!(h.query_by_label("Update to 0.5.0").is_none(), "nothing to install here");
    assert!(h.query_by_label(KEEP_PHOTOCRAFT).is_none(), "no split without an update");
    h.get_by_label("Update to 0.6.0");
    h.get_by_label("Update all (1)");
    h.get_by_label_contains("0.4.1 · latest 0.5.0");
    // PhotoCraft's main button is a plain Open inside its card, which launches it.
    let card = h.get_by_label("PhotoCraft details").rect();
    sent.borrow_mut().clear();
    h.get_all_by_label("Open").find(|n| card.contains(n.rect().center())).expect("PhotoCraft's Open").click();
    h.run_steps(2);
    assert_eq!(launches_and_installs(&sent, "photocraft"), (1, 0), "{:?}", sent.borrow());
}

#[test]
/// The backend's answer outranks the UI's guess: a release with a Mac download that can't replace
/// how PhotoCraft was installed (say an AppImage when only a .deb is out) is no update either.
fn the_backends_installability_answer_decides_an_update() {
    let mut ev = events();
    ev.push(Event::Installable { app: "photocraft".into(), installable: false });
    let (mut h, _sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(8);
    assert!(h.query_by_label("Update to 0.5.0").is_none(), "the backend can't install it");
    assert!(h.query_by_label(KEEP_PHOTOCRAFT).is_none());
    h.get_by_label("Update all (1)");
    // Still a sign the release is out: a quiet note beside the installed version, saying why.
    h.get_by_label_contains("0.4.1 · latest 0.5.0").hover();
    h.run_steps(4);
    h.get_by_label_contains(OUT_OF_REACH_TIP);
}

#[test]
/// INV-07: joined controls share one divider. "Update all" meets the refresh square and the Bell
/// meets the Gear with at most one pixel of overlap and no gap, and the Bell and Gear are the same
/// size, so each pair reads as one control rather than two boxes side by side.
fn joined_controls_share_one_divider() {
    let ev = no_photocraft_download_here(events());
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(8);
    let pairs = [("Update all (1)", "Check for updates"), ("Announcements", "Settings")];
    for (left, right) in pairs {
        // The Bell's name gains ", n unread" when there are announcements, so match its start.
        let (l, r) = (h.get_by_label_contains(left).rect(), h.get_by_label(right).rect());
        let overlap = l.right() - r.left();
        assert!((0.0..=1.5).contains(&overlap), "{left} and {right} should share one edge, overlap {overlap}: {l:?} {r:?}");
        assert!((l.top() - r.top()).abs() < 0.5 && (l.bottom() - r.bottom()).abs() < 0.5, "{left} and {right} should line up: {l:?} {r:?}");

        // The right cell is painted first in the right-to-left toolbar. Its keyboard focus
        // ring must still be painted above the later left cell so the shared edge is visible.
        h.get_by_label(right).focus();
        h.run_steps(3);
        assert!(h.get_by_label(right).accesskit_node().is_focused(), "{right}");
        let focus = artcraft_launcher_ui_egui::theme::Tokens::get(&h.ctx).focus;
        let shapes = &h.output().shapes;
        let neighbour = shapes
            .iter()
            .rposition(|clipped| matches!(&clipped.shape, egui::Shape::Rect(shape) if shape.rect == l && shape.fill != egui::Color32::TRANSPARENT))
            .expect("the left cell is filled");
        let ring = shapes
            .iter()
            .rposition(|clipped| {
                matches!(&clipped.shape, egui::Shape::Rect(shape) if shape.rect.contains_rect(r) && shape.rect.width() < r.width() + 10.0
                && shape.stroke.color == focus && shape.stroke.width >= 2.0 && shape.rect.intersects(l))
            })
            .expect("the right cell's focus ring crosses the shared edge");
        assert!(ring > neighbour, "{right}'s ring remains above {left}");
    }
    let (bell, gear) = (h.get_by_label_contains("Announcements").rect(), h.get_by_label("Settings").rect());
    assert!(
        (bell.height() - gear.height()).abs() < 0.5 && (gear.width() - gear.height()).abs() < 0.5,
        "Gear should be square like the Bell: {bell:?} {gear:?}"
    );
}

#[test]
/// In the wide toolbar the button reads "Update all", so its accessible name starts with those
/// words when one app has an update, and a voice-control user can say what they see.
fn the_wide_update_all_button_is_named_by_its_visible_label() {
    let ev = no_photocraft_download_here(events());
    let (mut h, sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(8);
    assert!(h.query_by_label("Update 1 app").is_none(), "the wide toolbar shows Update all");
    sent.borrow_mut().clear();
    h.get_by_label("Update all (1)").click();
    h.run_steps(2);
    assert!(!sent.borrow().is_empty(), "the button starts the update");
}

/// The tooltip on the note beside a copy behind a release it can't take.
const OUT_OF_REACH_TIP: &str = "0.5.0 is out, but ArtCraft Launcher can't install it over this copy.";

#[test]
/// The note beside a copy behind a release it can't take shows in the table too.
fn the_table_notes_a_newer_release_that_cant_install_here() {
    let mut ev = events();
    ev.push(Event::Installable { app: "photocraft".into(), installable: false });
    let (mut h, _) = harness_with(ev, ViewMode::Table, egui::Theme::Dark, true, 1.0);
    h.run_steps(8);
    h.get_by_label("0.4.1 · latest 0.5.0").hover();
    h.run_steps(4);
    h.get_by_label_contains(OUT_OF_REACH_TIP);
}

#[test]
/// A copy its repository updates (a Flatpak from FlatPark) knows nothing of GitHub's latest, so a
/// newer release there gets no "can't install" note: its repository may well have it.
fn a_repository_copy_gets_no_out_of_reach_note() {
    let mut ev = events();
    ev.push(Event::Detected {
        app: "lightcraft".into(),
        installed: Some(Installed {
            version: version::parse("0.3.0"),
            source: InstallSource::Flatpak,
            location: "ai.storyteller.lightcraft".into(),
            package: None,
            externally_managed: true,
            origin: Some("flatpark".into()),
            installation: Some("user".into()),
        }),
    });
    ev.push(Event::Installable { app: "lightcraft".into(), installable: false });
    let (mut h, _) = harness_with(ev, ViewMode::Table, egui::Theme::Dark, true, 1.0);
    h.run_steps(8);
    assert!(h.query_all_by_label("0.3.0").next().is_some(), "LightCraft's version shows");
    assert!(h.query_by_label_contains("0.3.0 · latest").is_none(), "no note for a repository copy");
}

#[test]
/// Kept on an exact version, the release on screen can be the old track's until the check
/// finishes, so an install of it is refused for that alone: no "can't install it" note then. And
/// "Install version X" for a version that can't replace this copy is greyed out with the reason.
fn a_kept_version_gets_no_out_of_reach_note_and_says_why_it_cant_install() {
    let mut ev = events();
    ev.push(Event::Installable { app: "photocraft".into(), installable: false });
    let (mut h, sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(8);
    h.get_by_label_contains("0.4.1 · latest 0.5.0");
    h.state_mut()
        .as_mut()
        .expect("the harness built the launcher")
        .settings
        .versions
        .insert("photocraft".into(), artcraft_launcher_core::protocol::VersionTrack::Pinned("v0.5.0".into()));
    h.run_steps(4);
    assert!(h.query_by_label_contains("latest 0.5.0").is_none(), "no note while a version is kept");
    let install = h.get_by_label("Install version v0.5.0");
    assert!(install.accesskit_node().is_disabled(), "it can't replace this copy");
    install.hover();
    h.run_steps(4);
    h.get_by_label_contains("can't install version v0.5.0 over this copy");
    sent.borrow_mut().clear();
    h.get_by_label("Install version v0.5.0").click();
    h.run_steps(2);
    assert_eq!(launches_and_installs(&sent, "photocraft"), (0, 0), "a greyed-out Install sends nothing: {:?}", sent.borrow());
}

#[test]
/// A Flatpak its repository updates keeps Reinstall, the launcher's way to run `flatpak update`
/// on it, where the backend says that update would run.
fn a_repository_flatpak_keeps_reinstall() {
    let mut ev = events();
    ev.push(Event::Detected {
        app: "lightcraft".into(),
        installed: Some(Installed {
            version: version::parse("0.4.0"),
            source: InstallSource::Flatpak,
            location: "ai.storyteller.lightcraft".into(),
            package: None,
            externally_managed: true,
            origin: Some("flatpark".into()),
            installation: Some("user".into()),
        }),
    });
    ev.push(Event::Installable { app: "lightcraft".into(), installable: true });
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(8);
    h.get_by_label("More actions for LightCraft").click();
    h.run_steps(3);
    h.get_by_label("Reinstall");
}

#[test]
/// Reinstall only shows where an install would go ahead: an up-to-date copy the backend can't
/// replace (installed outside the launcher, say) has none, so it can't end in "has no download".
fn reinstall_needs_an_install_that_would_go_ahead() {
    for installable in [true, false] {
        let mut ev = events();
        ev.push(Event::Installable { app: "lightcraft".into(), installable });
        let (mut h, sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
        h.run_steps(8);
        h.get_by_label("More actions for LightCraft").click();
        h.run_steps(3);
        assert_eq!(h.query_by_label("Reinstall").is_some(), installable, "installable: {installable}");
        if installable {
            sent.borrow_mut().clear();
            h.get_by_label("Reinstall").click();
            h.run_steps(2);
            assert_eq!(launches_and_installs(&sent, "lightcraft"), (0, 1), "Reinstall installs: {:?}", sent.borrow());
        }
    }
}

/// `events`, with PhotoCraft's 0.5.0 published for Windows only: nothing the test's Mac can install.
fn no_photocraft_download_here(mut ev: Vec<Event>) -> Vec<Event> {
    for e in &mut ev {
        if let Event::Latest { app, latest: LatestRelease::Found(r), .. } = e
            && app == "photocraft"
        {
            for a in &mut r.assets {
                a.name = "photocraft-0.5.0-windows-x64.msi".into();
                a.url = "https://github.com/storytold/photocraft/releases/download/v0.5.0/photocraft-0.5.0-windows-x64.msi".into();
            }
        }
    }
    ev
}

#[test]
/// The details drawer's actions split the same way, and its Open half only opens the app.
fn the_details_drawer_splits_a_waiting_update_too() {
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    let card = h.get_by_label(KEEP_PHOTOCRAFT).rect();
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    assert_eq!(h.query_all_by_label(KEEP_PHOTOCRAFT).count(), 2, "the card's and the drawer's");
    sent.borrow_mut().clear();
    h.get_all_by_label(KEEP_PHOTOCRAFT).find(|n| n.rect() != card).expect("the drawer's Open half").click();
    h.run_steps(2);
    assert_eq!(launches_and_installs(&sent, "photocraft"), (1, 0), "{:?}", sent.borrow());
}

#[test]
/// A toast created by logic while no window ran is shown once on the first drawing pass and
/// expires relative to that pass.
fn a_job_finished_while_hidden_shows_one_fresh_toast_on_the_next_frame() {
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let sent = Rc::new(RefCell::new(Vec::new()));
    let backend = Fake {
        downloads: Default::default(),
        events: vec![Event::JobFinished { app: "photocraft".into(), result: Ok("PhotoCraft updated to 0.5.0".into()) }],
        sent: sent.clone(),
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        clock: Rc::new(Cell::new(NOW)),
    };
    // Build the harness with no launcher first: its construction pass runs at time 0, before a test
    // can set `RawInput::time`, and would otherwise consume the hidden message.
    let mut attached = false;
    // Ask for a discarded second pass on the first drawing frame: the toast path must be
    // idempotent across passes, not just across steps.
    let mut discard_once = true;
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if let Some(l) = state {
                if !attached {
                    attached = true;
                    l.attach(ui.ctx());
                }
                if discard_once {
                    discard_once = false;
                    ui.ctx().request_discard("test: discard the first drawing pass");
                }
                l.logic(&ui.ctx().clone(), &mut NoHost);
                l.ui(ui, &mut NoHost);
            }
        },
        None,
    );
    // The tray path: `logic` runs without any UI pass, with the input time of the last shown frame.
    let windowless = egui::Context::default();
    let mut launcher = LauncherUi::new(&windowless, Box::new(backend), Settings { notify: false, language: "en".into(), ..Settings::default() });
    launcher.logic(&windowless, &mut NoHost);
    *h.state_mut() = Some(launcher);
    // The visible window's clock is far ahead of the logic-only tick's stale input time. The toast
    // must be fresh on the first drawing pass and must expire relative to it.
    h.input_mut().time = Some(1000.0);
    h.run_steps(2);
    assert_eq!(h.query_all_by_label("PhotoCraft updated to 0.5.0").count(), 1, "the hidden result is shown once");
    h.run_steps(2);
    assert_eq!(h.query_all_by_label("PhotoCraft updated to 0.5.0").count(), 1, "a discarded/next pass must not duplicate it");
    // A stale expiry (old logic time + 4.5 s) would already have dropped it; at 1004.6 the real
    // 1000.0 + 4.5 deadline has passed, so the toast goes.
    h.input_mut().time = Some(1004.6);
    h.run_steps(2);
    assert!(h.query_by_label("PhotoCraft updated to 0.5.0").is_none(), "the toast expires relative to the drawing pass");
}

#[test]
/// At 560 px the toolbar's search, refresh, settings, sort and per-app menu keep their
/// accessible names, with no unnamed input widgets and a strict accessibility pass.
fn a_narrow_toolbar_names_its_controls_and_passes_strict_accessibility() {
    let (mut h, _sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(560.0, 900.0));
    h.run_steps(6);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Check for updates");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Settings");
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "More actions for PhotoCraft");
    let unnamed = h.unnamed_widgets();
    assert!(unnamed.is_empty(), "narrow toolbar has unnamed input widgets: {unnamed:?}");
    h.check_accessibility();
}

#[test]
fn install_locations_survive_settings_save_and_older_settings_use_system_default() {
    let old: Settings = serde_json::from_str(r#"{"auto_update":true}"#).unwrap();
    assert!(old.auto_update);
    assert_eq!(old.install_locations, Default::default());
    let mut settings = old;
    settings.install_locations.root = Some("/Volumes/Craft Apps".into());
    settings.install_locations.per_app.insert("photocraft".into(), "/Volumes/Photo".into());
    let restored: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    assert_eq!(restored.install_locations.folder("photocraft"), Some("/Volumes/Photo"));
    assert_eq!(restored.install_locations.folder("filmcraft"), Some("/Volumes/Craft Apps"));
}

#[test]
/// Logic without a window still consumes backend events; attaching to a new window then draws
/// the update cards.
fn keeps_working_with_no_window_then_draws_in_a_new_one() {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let backend = Fake {
        events: events(),
        sent: sent.clone(),
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    };
    let windowless = egui::Context::default();
    let mut ui = LauncherUi::new(&windowless, Box::new(backend), Settings { notify: false, ..Settings::default() });
    // No window: the backend's news is still taken in.
    ui.logic(&windowless, &mut NoHost);
    assert!(sent.borrow().contains(&Command::CheckForUpdates { force: false }));
    assert_eq!(ui.update_count(), 2);
    assert_eq!(ui.settings.last_check, Some(NOW - 180));

    let mut attached = false;
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |egui_ui, state: &mut LauncherUi| {
            if !attached {
                attached = true;
                state.attach(egui_ui.ctx());
            }
            state.logic(&egui_ui.ctx().clone(), &mut NoHost);
            state.ui(egui_ui, &mut NoHost);
        },
        ui,
    );
    h.run_steps(4);
    h.get_by_label("Update to 0.5.0");
    h.get_by_label("Update to 0.6.0");
}

#[test]
fn grid_shows_every_status_and_installs_on_click() {
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    snapshot(&mut h, "grid-dark");
    // Statuses the user asked for: installed and up to date, update with version, coming soon, and download sizes.
    assert!(h.query_all_by_label("150 MB").count() >= 3);
    assert_eq!(h.query_all_by_label("Installed · up to date").count(), 0, "an installed app carries no badge");
    h.get_by_label("Update to 0.5.0");
    h.get_by_label("Update to 0.6.0");
    // Installed cards show Current Version and their installed version numbers.
    assert!(h.query_all_by_label_contains("Current Version · ").count() >= 2);
    h.get_by_label("Current Version · 0.4.1");
    h.get_by_label("Current Version · 0.4.0");
    h.get_by_label("Current Version · 0.3.0");
    // A card not yet installed names the version Install would fetch, the same way.
    assert!(h.query_all_by_label_contains("Available Version · ").count() >= 1);
    // The window has no title bar of its own here (the web build, and the tests).
    assert!(h.query_by_label("Close").is_none());
    // The catalog keeps its footer even in the ready state.
    h.get_by_label("Discord");
    assert!(h.query_all_by_label("Coming soon").count() >= 1);
    h.get_by_label_contains("48 MB of 131 MB");
    h.get_by_label("Update all (2)").click();
    h.run_steps(2);
    assert_update_commands(&sent, &["photocraft", "effectcraft"]);
}

/// With `batch_updates` off (the default): one `InstallAll` for `apps` on Linux, where updates
/// are always batched, and one `Install` per app elsewhere.
fn assert_update_commands(sent: &RefCell<Vec<Command>>, apps: &[&str]) {
    let mut installs: Vec<Command> =
        sent.borrow().iter().filter(|c| matches!(c, Command::Install { .. } | Command::InstallAll { .. })).cloned().collect();
    for c in &mut installs {
        if let Command::InstallAll { apps } = c {
            apps.sort();
        }
    }
    installs.sort_by_key(|c| format!("{c:?}"));
    let mut apps: Vec<String> = apps.iter().map(|a| a.to_string()).collect();
    apps.sort();
    let expected =
        if cfg!(target_os = "linux") { vec![Command::InstallAll { apps }] } else { apps.into_iter().map(|app| Command::Install { app }).collect() };
    assert_eq!(installs, expected);
}

#[test]
fn downloads_can_be_paused_resumed_and_discarded() {
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    // Bring the paused and reconnecting apps on screen.
    if let Some(l) = h.state_mut().as_mut() {
        l.settings.filter = artcraft_launcher_ui_egui::settings::Filter::NotInstalled;
    }
    h.run_steps(6);
    snapshot(&mut h, "grid-downloads-dark");
    h.get_by_label_contains("Reconnecting…");
    h.get_by_label_contains("· 25%").click();
    h.run_steps(3);
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Install").last().unwrap().click();
    h.run_steps(2);
    assert!(sent.borrow().contains(&Command::Install { app: "deckcraft".into() }));
    h.get_by_label("Discard download").click();
    h.run_steps(2);
    assert!(sent.borrow().contains(&Command::Cancel { app: "deckcraft".into() }));
    h.get_all_by_label("Pause download").next().unwrap().click();
    h.run_steps(2);
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::Pause { .. })));
}

#[test]
/// A kept download offers Retry install (which only opens install) and menu Download again
/// (Cancel then Install); apps without a kept download do not offer it.
fn a_kept_download_offers_retry_install_and_download_again() {
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    if let Some(l) = h.state_mut().as_mut() {
        l.settings.filter = artcraft_launcher_ui_egui::settings::Filter::NotInstalled;
    }
    h.run_steps(6);
    // Below the fold in the restyled grid: bring the card on screen first.
    h.get_by_label("Retry install").scroll_to_me();
    h.run_steps(4);
    snapshot(&mut h, "grid-retry-install-dark");
    sent.borrow_mut().clear();
    let retry = h.get_by_label("Retry install");
    retry.click();
    h.run_steps(3);
    assert!(sent.borrow().is_empty());
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Install").last().unwrap().click();
    h.run_steps(2);
    assert_eq!(*sent.borrow(), [Command::Install { app: "cadcraft".into() }]);
    sent.borrow_mut().clear();
    // The card's … menu offers Download again.
    h.get_by_label("More actions for CADCraft").click();
    h.run_steps(3);
    snapshot(&mut h, "grid-retry-install-menu-dark");
    h.get_by_label("Download again").click();
    h.run_steps(3);
    assert_eq!(*sent.borrow(), [Command::Cancel { app: "cadcraft".into() }]);
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Install").last().unwrap().click();
    h.run_steps(2);
    assert_eq!(*sent.borrow(), [Command::Cancel { app: "cadcraft".into() }, Command::Install { app: "cadcraft".into() }]);
    // Apps without a kept download don't offer it.
    assert_eq!(h.query_all_by_label("Retry install").count(), 1);
}

#[test]
fn a_dismissed_install_prompt_is_not_called_a_cancelled_download() {
    let finished = |app: &str, why: &str| Event::JobFinished { app: app.into(), result: Err(why.into()) };
    // The password prompt was dismissed with the download kept (cadcraft) and without (pdfcraft);
    // a download was cancelled (vectorcraft).
    let mut ev = events();
    ev.push(finished("cadcraft", INSTALL_CANCELLED));
    ev.push(finished("pdfcraft", INSTALL_CANCELLED));
    ev.push(finished("vectorcraft", CANCELLED));
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    snapshot(&mut h, "grid-install-cancelled-dark");
    for toast in ["Install canceled. The download is kept for the next try.", "Install canceled", "Download canceled"] {
        assert_eq!(h.query_all_by_label(toast).count(), 1, "{toast}");
    }
}

#[test]
/// A ready update installs on Retry (the table's narrow button leaves the version to its column,
/// while its accessible name keeps it), while an up-to-date app offers Reinstall instead of
/// Download again.
fn a_kept_update_installs_on_retry_and_an_up_to_date_app_is_not_downloaded_again() {
    let mut ev = events();
    for app in ["effectcraft", "wordcraft"] {
        ev.push(Event::ReadyToInstall { app: app.into(), ready: true });
    }
    let (mut h, sent) = harness_with(ev, ViewMode::Table, egui::Theme::Dark, true, 1.0);
    h.run_steps(8);
    snapshot(&mut h, "table-retry-update-dark");
    sent.borrow_mut().clear();
    assert!(h.query_by_label("Update to 0.6.0").is_none());
    h.get_by_label("Retry update to 0.6.0").click();
    h.run_steps(2);
    assert_eq!(*sent.borrow(), [Command::Install { app: "effectcraft".into() }]);
    // WordCraft is up to date: its menu offers Reinstall, which uses the kept file.
    let row = h.get_by_role_and_label(egui::accesskit::Role::Label, "WordCraft").rect().center().y;
    h.get_all_by_label_contains("More actions").find(|n| (n.rect().center().y - row).abs() < 25.0).unwrap().click();
    h.run_steps(3);
    h.get_by_label("Reinstall");
    h.check_accessibility();
    assert!(h.query_by_label("Download again").is_none());
}

#[test]
/// A Retry update button too wide for its slot drops the version instead of pushing the menu out
/// of the row (#956): it is no wider than an Install button in the same view. Its accessible name
/// keeps the full label either way.
fn a_retry_update_button_keeps_to_its_slot_and_leaves_room_for_the_menu() {
    for view in [ViewMode::Table, ViewMode::Grid] {
        let mut ev = events();
        // Two-digit minor, as in the report: "Retry update to 0.12.0".
        ev.push(Event::Latest {
            app: "effectcraft".into(),
            latest: LatestRelease::Found(release("effectcraft", "0.12.0", NOW)),
            from: Origin::ArtCraftApi,
        });
        ev.push(Event::ReadyToInstall { app: "effectcraft".into(), ready: true });
        let (mut h, _) = harness_with(ev, view, egui::Theme::Dark, true, 1.0);
        h.run_steps(8);
        let retry = h.get_by_label("Retry update to 0.12.0").rect();
        let menu = h.get_by_label("More actions for EffectCraft").rect();
        match view {
            ViewMode::Table => {
                let open = h.get_by_label("Open 0.5.0 without updating. 0.12.0 stays available.").rect();
                assert!(
                    open.right() <= retry.left() + 2.0 && retry.right() <= menu.left(),
                    "{view:?}: open {open:?}, retry {retry:?}, menu {menu:?}"
                );
            }
            ViewMode::Grid => {
                let card = h.get_by_label("EffectCraft details").rect();
                assert!(retry.right() <= card.right() + 0.5, "{view:?}: retry {retry:?} overflows card {card:?}");
                assert!(!retry.intersects(menu), "{view:?}: retry {retry:?} overlaps menu {menu:?}");
            }
        }
    }
}

#[test]
fn an_install_waiting_for_another_says_so_and_can_be_cancelled() {
    let mut events = events();
    // Two updates reached the system's installer together: one runs, the other waits its turn.
    events.push(Event::Progress { app: "photocraft".into(), phase: JobPhase::Installing });
    events.push(Event::Progress { app: "effectcraft".into(), phase: JobPhase::Waiting });
    let (mut h, sent) = harness_with(events, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    snapshot(&mut h, "grid-waiting-dark");
    h.get_by_label("Installing…");
    h.get_by_label("Waiting for another app…");
    // Only the waiting one: the install that is running can't be called off.
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    let cancels: Vec<_> = sent.borrow().iter().filter(|c| matches!(c, Command::Cancel { .. })).cloned().collect();
    assert_eq!(cancels, [Command::Cancel { app: "effectcraft".into() }]);
}

#[test]
fn the_launcher_update_waiting_for_other_installs_can_be_cancelled() {
    let mut ev = events();
    ev.push(Event::LauncherUpdate(release("artcraft-launcher", "0.2.0", NOW)));
    ev.push(Event::Progress { app: "artcraft-launcher".into(), phase: JobPhase::Waiting });
    let (mut h, sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    snapshot(&mut h, "grid-launcher-waiting-dark");
    h.get_by_label("Waiting for other installs…");
    sent.borrow_mut().clear();
    h.get_by_label("Cancel update").click();
    h.run_steps(2);
    assert_eq!(*sent.borrow(), [Command::Cancel { app: "artcraft-launcher".into() }]);
}

#[test]
/// The launcher banner's Cancel crosses the action boundary once per visible frame.
fn the_launcher_banner_cancel_is_sent_once_across_discarded_passes() {
    let mut ev = events();
    ev.push(Event::LauncherUpdate(release("artcraft-launcher", "0.2.0", NOW)));
    ev.push(Event::Progress { app: "artcraft-launcher".into(), phase: JobPhase::Waiting });
    let (mut h, sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    let at = h.get_by_label("Cancel update").rect().center();
    let ctx = h.ctx.clone();
    let mut launcher = h.state_mut().take().expect("the harness built the launcher");
    sent.borrow_mut().clear();
    click_steps(&mut launcher, &ctx, at, 100.0, true);
    let cancels = sent.borrow().iter().filter(|c| matches!(c, Command::Cancel { .. })).count();
    assert_eq!(cancels, 1, "the banner's Cancel must cross the action boundary once: {:?}", sent.borrow());
}

#[test]
fn each_cancellation_says_what_it_called_off() {
    let finished = |app: &str, why: &str| Event::JobFinished { app: app.into(), result: Err(why.into()) };
    let mut ev = events();
    // An uninstall called off while it waited for the installer.
    ev.push(Event::Progress { app: "lightcraft".into(), phase: JobPhase::Removing });
    ev.push(Event::Progress { app: "lightcraft".into(), phase: JobPhase::Waiting });
    ev.push(finished("lightcraft", CANCELLED));
    // The launcher's own update, cancelled while it waited.
    ev.push(Event::LauncherUpdate(release("artcraft-launcher", "0.2.0", NOW)));
    ev.push(Event::Progress { app: "artcraft-launcher".into(), phase: JobPhase::Waiting });
    ev.push(finished("artcraft-launcher", CANCELLED));
    // A download cancelled mid-way.
    ev.push(finished("filmcraft", CANCELLED));
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    for toast in ["Uninstall canceled", "Update canceled", "Download canceled"] {
        assert_eq!(h.query_all_by_label(toast).count(), 1, "{toast}");
    }
}

#[test]
fn table_view_and_light_theme() {
    let (mut h, sent) = harness(ViewMode::Table, egui::Theme::Light, true);
    h.run_steps(8);
    snapshot(&mut h, "table-light");
    h.get_by_label("Update to 0.5.0").click();
    h.run_steps(2);
    assert!(sent.borrow().contains(&Command::Install { app: "photocraft".into() }));
    h.get_all_by_label("Open").next().unwrap().click();
    h.run_steps(2);
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::Launch { .. })));
}

#[test]
/// Pin floats an app above Name sort; reorder via settings is reflected; Hide clears the pin.
fn pinning_an_app_keeps_it_on_top_until_unpinned() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1300.0, 2000.0));
    h.run_steps(6);
    // Name sort would put CADCraft before PhotoCraft; a pin must still win.
    h.state_mut().as_mut().unwrap().settings.sort = artcraft_launcher_ui_egui::settings::SortKey::Name;
    h.state_mut().as_mut().unwrap().settings.sort_descending = false;
    // Keep PhotoCraft's table row in view regardless of how many apps precede it alphabetically.
    h.get_by_role(egui::accesskit::Role::TextInput).click();
    h.get_by_role(egui::accesskit::Role::TextInput).type_text("PhotoCraft");
    h.run_steps(4);
    // Close the global search suggestions before interacting with the filtered catalog.
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().visible_ids_for_test(), ["photocraft"]);
    // Card/row pin button (menu Pin to top is covered by pinned_app_menu_offers_unpin).
    h.get_by_label("Pin PhotoCraft to top").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.pinned, vec!["photocraft".to_string()]);
    h.get_by_role(egui::accesskit::Role::TextInput).click();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.key_press(egui::Key::Backspace);
    h.run_steps(4);
    let ids = h.state().as_ref().unwrap().visible_ids_for_test();
    assert_eq!(ids.first().copied(), Some("photocraft"), "pinned app stays first under Name sort: {ids:?}");
    h.state_mut().as_mut().unwrap().settings.pin_app("filmcraft");
    h.state_mut().as_mut().unwrap().settings.reorder_pinned_to("photocraft", 2);
    h.run_steps(2);
    assert_eq!(h.state().as_ref().unwrap().settings.pinned, vec!["filmcraft".to_string(), "photocraft".to_string()]);
    // One table: pins retain their exact user order across installation status.
    let ids = h.state().as_ref().unwrap().visible_ids_for_test();
    assert_eq!(&ids[..2], &["filmcraft", "photocraft"]);
    h.state_mut().as_mut().unwrap().settings.pin_app("wordcraft");
    h.state_mut().as_mut().unwrap().settings.reorder_pinned_to("photocraft", 3);
    h.run_steps(2);
    assert_eq!(&h.state().as_ref().unwrap().visible_ids_for_test()[..3], &["filmcraft", "wordcraft", "photocraft"]);
    // The table has no card-order lock (it sits beside Sort, on the cards), so the lock does not
    // hold pinned rows: they keep their reorder handles with the card order locked (#1969).
    assert!(h.state().as_ref().unwrap().settings.order_locked());
    h.get_all_by_label_contains("Reorder").next().expect("pinned rows expose reorder handles");
}

#[test]
/// Hiding a pinned app also removes it from the pin list.
fn hide_clears_pin() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.state_mut().as_mut().unwrap().settings.pin_app("photocraft");
    h.run_steps(2);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(3);
    h.get_by_label("Hide App").click();
    h.run_steps(4);
    assert!(h.state().as_ref().unwrap().settings.pinned.is_empty());
    assert!(h.state().as_ref().unwrap().settings.hidden.contains("photocraft"));
}

#[test]
/// After pinning from the menu, opening it again offers Unpin and clears the pin.
fn pinned_app_menu_offers_unpin() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(3);
    h.get_by_label("Pin to top").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.pinned, vec!["photocraft".to_string()]);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(3);
    assert!(h.query_by_label("Pin to top").is_none(), "pinned apps must not keep offering Pin to top");
    h.get_by_label("Unpin").click();
    h.run_steps(4);
    assert!(h.state().as_ref().unwrap().settings.pinned.is_empty());
}

#[test]
/// Escape during a pin drag restores the order from drag start (live hover already mutated pins).
fn escape_cancels_pin_drag_and_restores_order() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    {
        let ui = h.state_mut().as_mut().unwrap();
        ui.settings.pin_app("photocraft");
        ui.settings.pin_app("filmcraft");
        ui.settings.pin_app("wordcraft");
        assert_eq!(ui.settings.pinned, ["photocraft", "filmcraft", "wordcraft"]);
        ui.begin_pin_drag_for_test("photocraft");
        // Mid-drag: pointer has already reordered via drop targets.
        ui.settings.pinned = vec!["filmcraft".into(), "photocraft".into(), "wordcraft".into()];
    }
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    let ui = h.state().as_ref().unwrap();
    assert!(!ui.pin_dragging_for_test());
    assert_eq!(ui.settings.pinned, ["photocraft", "filmcraft", "wordcraft"]);
}

#[test]
/// The search popup finds apps the page's filter leaves out: with Installed chosen, searching
/// for an app that is not installed still offers it.
fn search_popup_finds_apps_outside_the_page_filter() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    {
        let ui = h.state_mut().as_mut().unwrap();
        ui.settings.filter = artcraft_launcher_ui_egui::settings::Filter::Installed;
        assert!(!ui.visible_ids_for_test().contains(&"deckcraft"));
    }
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("DeckCraft");
    h.run_steps(3);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: DeckCraft");
    // The query that found it does not hide the installed apps behind the drawer.
    assert!(!h.state().as_ref().unwrap().visible_ids_for_test().is_empty());
}

#[test]
/// An app the user hid stays out of search unless the Hidden list is the page's filter.
fn search_popup_only_finds_hidden_apps_in_the_hidden_filter() {
    use artcraft_launcher_ui_egui::settings::Filter;
    for filter in [Filter::All, Filter::Installed, Filter::Updates, Filter::NotInstalled, Filter::Hidden] {
        let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
        h.run_steps(4);
        {
            let ui = h.state_mut().as_mut().unwrap();
            ui.settings.hidden.insert("deckcraft".into());
            ui.settings.filter = filter;
        }
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("DeckCraft");
        h.run_steps(3);
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
        assert_eq!(
            h.query_all_by_role_and_label(egui::accesskit::Role::Dialog, "App details: DeckCraft").count(),
            usize::from(filter == Filter::Hidden)
        );
    }
}

#[test]
/// A drawer opened from search on an app outside the page's filter steps through the whole
/// catalog, back and forth, until it closes; a drawer opened from the page steps through the page.
fn search_popup_drawer_keeps_catalog_navigation_until_closed() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    let (outside, inside, visible) = {
        let ui = h.state_mut().as_mut().unwrap();
        let all = ui.visible_ids_for_test();
        ui.settings.filter = artcraft_launcher_ui_egui::settings::Filter::Installed;
        let visible = ui.visible_ids_for_test();
        let apps: Vec<_> = artcraft_launcher_core::hosted_catalog::apps()
            .iter()
            .filter(|app| all.contains(&app.id) && AppDetails::by_id(app.id).is_some())
            .collect();
        let (outside, inside) = apps
            .iter()
            .zip(apps.iter().cycle().skip(1))
            .find(|(a, b)| !visible.contains(&a.id) && visible.contains(&b.id))
            .map(|(a, b)| (*a, *b))
            .unwrap();
        (outside, inside, visible)
    };
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text(outside.name);
    h.run_steps(3);
    h.key_press(egui::Key::Enter);
    h.run_steps(12);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, &format!("App details: {}", outside.name));
    h.get_by_label("Next app").click();
    h.run_steps(12);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, &format!("App details: {}", inside.name));
    h.get_by_label("Previous app").click();
    h.run_steps(12);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, &format!("App details: {}", outside.name));
    h.get_by_label("Close (Esc)").click();
    h.run_steps(30);
    let first = artcraft_launcher_core::CraftApp::by_id(visible[0]).unwrap();
    let second = artcraft_launcher_core::CraftApp::by_id(visible[1]).unwrap();
    h.get_by_label(&format!("{} details", first.name)).click();
    h.run_steps(12);
    h.get_by_label("Next app").click();
    h.run_steps(12);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, &format!("App details: {}", second.name));
}

#[test]
/// Hiding the app a search-opened drawer shows keeps Previous and Next, and neither offers the
/// hidden app again.
fn search_popup_drawer_keeps_neighbours_after_hiding_its_app() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    let (outside, inside) = {
        let ui = h.state_mut().as_mut().unwrap();
        let all = ui.visible_ids_for_test();
        ui.settings.filter = artcraft_launcher_ui_egui::settings::Filter::Installed;
        let visible = ui.visible_ids_for_test();
        let apps: Vec<_> = artcraft_launcher_core::hosted_catalog::apps()
            .iter()
            .filter(|app| all.contains(&app.id) && AppDetails::by_id(app.id).is_some())
            .collect();
        apps.iter()
            .zip(apps.iter().cycle().skip(1))
            .find(|(a, b)| !visible.contains(&a.id) && visible.contains(&b.id))
            .map(|(a, b)| (*a, *b))
            .unwrap()
    };
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text(outside.name);
    h.run_steps(3);
    h.key_press(egui::Key::Enter);
    h.run_steps(12);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, &format!("App details: {}", outside.name));
    h.state_mut().as_mut().unwrap().settings.hidden.insert(outside.id.to_string());
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Previous app").count(), 1);
    assert_eq!(h.query_all_by_label("Next app").count(), 1);
    h.get_by_label("Next app").click();
    h.run_steps(12);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, &format!("App details: {}", inside.name));
    h.get_by_label("Previous app").click();
    h.run_steps(12);
    let outside_dialog = format!("App details: {}", outside.name);
    assert_eq!(h.query_all_by_role_and_label(egui::accesskit::Role::Dialog, &outside_dialog).count(), 0);
}

#[test]
/// Escape still restores pin order when search hides every app (grid/table never run).
fn escape_cancels_pin_drag_with_empty_results() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    {
        let ui = h.state_mut().as_mut().unwrap();
        ui.settings.pin_app("photocraft");
        ui.settings.pin_app("filmcraft");
        ui.begin_pin_drag_for_test("photocraft");
        ui.settings.pinned = vec!["filmcraft".into(), "photocraft".into()];
        // Apply search without an intervening empty frame (pointer-up would end the drag).
        ui.set_search_for_test("zzzz-no-match");
        assert!(ui.visible_ids_for_test().is_empty());
        assert!(ui.pin_dragging_for_test());
    }
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    let ui = h.state().as_ref().unwrap();
    assert!(!ui.pin_dragging_for_test());
    assert_eq!(ui.settings.pinned, ["photocraft", "filmcraft"]);
}

#[test]
/// Grid shows a Pinned section label once at least one app is pinned.
fn grid_shows_pinned_section_header() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    assert!(h.query_by_label("Pinned").is_none());
    h.state_mut().as_mut().unwrap().settings.pin_app("photocraft");
    unlock_card_order(&mut h);
    h.run_steps(4);
    h.get_by_label("Pinned");
    h.get_all_by_label_contains("Reorder PhotoCraft").next().expect("pinned card exposes a reorder handle");
}

#[test]
/// A pinned table row's grip leads its actions without taking room from them: its Open button is
/// as wide as an unpinned row's, and the menus stay in one line (#956: a squeezed button pushes
/// the menu out of the column).
fn a_pinned_table_row_keeps_its_buttons_in_line() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.run_steps(6);
    // LightCraft and WordCraft are both installed and up to date: each row offers Open.
    h.state_mut().as_mut().unwrap().settings.pin_app("lightcraft");
    unlock_card_order(&mut h);
    h.run_steps(4);
    let grip = h.get_all_by_label_contains("Reorder LightCraft").next().expect("pinned row has a grip").rect();
    let open_in_row = |menu: egui::Rect| {
        let row = menu.y_range();
        h.query_all_by_label("Open").map(|n| n.rect()).find(|r| row.contains(r.center().y)).expect("an Open button in the row")
    };
    let (pinned_menu, other_menu) = (h.get_by_label("More actions for LightCraft").rect(), h.get_by_label("More actions for WordCraft").rect());
    let (pinned_open, other_open) = (open_in_row(pinned_menu), open_in_row(other_menu));
    assert!(grip.right() <= pinned_open.left(), "grip {grip:?} leads the row's Open {pinned_open:?}");
    assert!((pinned_open.width() - other_open.width()).abs() < 0.5, "pinned {pinned_open:?} vs unpinned {other_open:?}");
    assert!((pinned_open.left() - other_open.left()).abs() < 0.5, "pinned {pinned_open:?} vs unpinned {other_open:?}");
    assert!((pinned_menu.right() - other_menu.right()).abs() < 0.5, "pinned {pinned_menu:?} vs unpinned {other_menu:?}");
}

#[test]
fn pin_drag_ignores_targets_clipped_by_the_scroll_viewport() {
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, _) = harness(view, egui::Theme::Dark, true);
        h.run_steps(6);
        let pins = vec!["photocraft".to_string(), "lightcraft".to_string(), "wordcraft".to_string()];
        h.state_mut().as_mut().unwrap().settings.pinned = pins.clone();
        unlock_card_order(&mut h);
        h.run_steps(4);
        let grip = h.get_by_label("Reorder PhotoCraft").rect().center();
        let target = h.get_by_label("WordCraft details").rect();
        let at = match view {
            ViewMode::Grid => egui::pos2(target.right() - 10.0, target.bottom() - 20.0),
            ViewMode::Table => egui::pos2(h.get_by_label("Reorder WordCraft").rect().center().x, target.bottom() - 10.0),
        };
        h.hover_at(grip);
        h.run_steps(2);
        h.drag_at(grip);
        h.run_steps(2);
        h.hover_at(grip + egui::vec2(0.0, -8.0));
        h.run_steps(2);
        assert!(h.state().as_ref().unwrap().pin_dragging_for_test(), "{view:?}: real grip starts drag");
        // Keep the target's layout position, but clip it behind the window footer.
        h.set_size(egui::vec2(1180.0, at.y + 2.0));
        h.hover_at(at);
        h.run_steps(2);
        assert_eq!(h.state().as_ref().unwrap().settings.pinned, pins, "{view:?}: clipped hover");
        h.drop_at(at);
        h.run_steps(2);
        assert_eq!(h.state().as_ref().unwrap().settings.pinned, pins, "{view:?}: clipped release");
        assert!(!h.state().as_ref().unwrap().pin_dragging_for_test());
    }
}

#[test]
fn pin_drag_accepts_the_table_grip_column() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.run_steps(6);
    h.state_mut().as_mut().unwrap().settings.pinned = vec!["photocraft".into(), "lightcraft".into(), "wordcraft".into()];
    unlock_card_order(&mut h);
    h.run_steps(4);
    let from = h.get_by_label("Reorder PhotoCraft").rect().center();
    let target = h.get_by_label("Reorder WordCraft").rect();
    h.hover_at(from);
    h.run_steps(2);
    h.drag_at(from);
    h.run_steps(2);
    h.hover_at(from + egui::vec2(0.0, -8.0));
    h.run_steps(2);
    assert!(h.state().as_ref().unwrap().pin_dragging_for_test());
    // Release directly in the last column, outside the first app cell's clip rectangle.
    h.drop_at(egui::pos2(target.center().x, target.bottom() - 2.0));
    h.run_steps(2);
    assert_eq!(h.state().as_ref().unwrap().settings.pinned, ["lightcraft", "wordcraft", "photocraft"]);
    assert!(!h.state().as_ref().unwrap().pin_dragging_for_test());
}

#[test]
/// The wide table (a window 1200 points or wider) also reorders pinned apps by dragging a grip
/// onto another pinned row.
fn pin_drag_reorders_rows_in_the_wide_table() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1300.0, 1200.0));
    h.run_steps(6);
    h.state_mut().as_mut().unwrap().settings.pinned = vec!["photocraft".into(), "lightcraft".into(), "wordcraft".into()];
    unlock_card_order(&mut h);
    h.run_steps(4);
    let from = h.get_by_label("Reorder PhotoCraft").rect().center();
    let target = h.get_by_label("Reorder WordCraft").rect();
    h.hover_at(from);
    h.run_steps(2);
    h.drag_at(from);
    h.run_steps(2);
    h.hover_at(from + egui::vec2(0.0, -8.0));
    h.run_steps(2);
    assert!(h.state().as_ref().unwrap().pin_dragging_for_test());
    // Release in the lower half of WordCraft's row, on its grip.
    h.drop_at(egui::pos2(target.center().x, target.bottom() - 2.0));
    h.run_steps(2);
    assert_eq!(h.state().as_ref().unwrap().settings.pinned, ["lightcraft", "wordcraft", "photocraft"]);
    assert!(!h.state().as_ref().unwrap().pin_dragging_for_test());
}

#[test]
/// The wide table is one list, installed or not (Jeremy, 03/12), so a pinned row drops onto any
/// other pinned row. Until then the two sections refused drops across them; this test asserted
/// that refusal and now asserts the reorder instead.
fn pin_drag_in_the_wide_table_crosses_installed_and_not_installed() {
    for (pins, from, onto, expected) in [
        (["photocraft", "pdfcraft"], "PhotoCraft", "PdfCraft", ["pdfcraft", "photocraft"]),
        (["pdfcraft", "photocraft"], "PdfCraft", "PhotoCraft", ["photocraft", "pdfcraft"]),
        (["pdfcraft", "cadcraft"], "PdfCraft", "CADCraft", ["cadcraft", "pdfcraft"]),
    ] {
        let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
        h.set_size(egui::vec2(1300.0, 1200.0));
        h.run_steps(6);
        let pins: Vec<String> = pins.iter().map(|p| p.to_string()).collect();
        h.state_mut().as_mut().unwrap().settings.pinned = pins;
        unlock_card_order(&mut h);
        h.run_steps(4);
        let start = h.get_by_label(&format!("Reorder {from}")).rect().center();
        let target = h.get_by_label(&format!("Reorder {onto}")).rect();
        h.hover_at(start);
        h.run_steps(2);
        h.drag_at(start);
        h.run_steps(2);
        h.hover_at(start + egui::vec2(0.0, -8.0));
        h.run_steps(2);
        assert!(h.state().as_ref().unwrap().pin_dragging_for_test(), "{from}: grip starts drag");
        h.drop_at(egui::pos2(target.center().x, target.bottom() - 2.0));
        h.run_steps(2);
        assert_eq!(h.state().as_ref().unwrap().settings.pinned, expected, "{from} dropped on {onto}");
        assert!(!h.state().as_ref().unwrap().pin_dragging_for_test());
    }
}

#[test]
/// Table rows offer an inline pin toggle button without opening the … menu; grid cards pin/unpin
/// through their … menu.
fn pin_toggle_button_pins_and_unpins() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("Pin PhotoCraft to top").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.pinned, vec!["photocraft".to_string()]);
    assert!(h.query_by_label("Pin PhotoCraft to top").is_none());
    h.get_by_label("Unpin PhotoCraft").click();
    h.run_steps(4);
    assert!(h.state().as_ref().unwrap().settings.pinned.is_empty());
    h.get_by_label("Pin PhotoCraft to top");

    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(3);
    h.get_by_label("Pin to top").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.pinned, vec!["photocraft".to_string()]);
    h.get_by_label("Pinned");
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(3);
    h.get_by_label("Unpin").click();
    h.run_steps(4);
    assert!(h.state().as_ref().unwrap().settings.pinned.is_empty());
}

#[test]
/// Hidden apps do not show a pin toggle (Pin to top stays out of their menu too).
fn hidden_app_has_no_pin_toggle_button() {
    use artcraft_launcher_ui_egui::card_style::CardLook;
    // A Classic card has Pin in its row of actions, a Modern one in its menu: neither offers it.
    for look in [CardLook::Modern, CardLook::Classic] {
        let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
        h.set_size(egui::vec2(1280.0, 1000.0));
        h.state_mut().as_mut().unwrap().settings.card_look = look;
        h.run_steps(6);
        if look == CardLook::Classic {
            h.get_by_label("Pin PhotoCraft to top");
        }
        h.state_mut().as_mut().unwrap().settings.hidden.insert("photocraft".into());
        h.state_mut().as_mut().unwrap().settings.filter = artcraft_launcher_ui_egui::settings::Filter::Hidden;
        h.run_steps(4);
        h.get_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft");
        assert!(h.query_by_label("Pin PhotoCraft to top").is_none(), "{look:?}");
        assert!(h.query_by_label("Unpin PhotoCraft").is_none(), "{look:?}");
        h.get_by_label("More actions for PhotoCraft").click();
        h.run_steps(3);
        assert!(h.query_by_label("Pin to top").is_none(), "{look:?}");
    }
}

#[test]
/// Hide removes an app from All into Hidden Apps; Unhide restores it, clears the hidden set and
/// returns the filter to All.
fn hiding_an_app_removes_it_until_it_is_unhidden() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.run_steps(6);
    let row = h.get_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft").rect().center().y;
    h.get_all_by_label_contains("More actions").find(|n| (n.rect().center().y - row).abs() < 25.0).unwrap().click();
    h.run_steps(3);
    h.get_by_label("Hide App").click();
    h.run_steps(4);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft").is_none());
    assert!(h.state().as_ref().unwrap().settings.hidden.contains("photocraft"));
    h.get_by_label("Hidden Apps 1").click();
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft");
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Label, "WordCraft").is_none());
    let row = h.get_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft").rect().center().y;
    h.get_all_by_label_contains("More actions").find(|n| (n.rect().center().y - row).abs() < 25.0).unwrap().click();
    h.run_steps(3);
    h.get_by_label("Unhide App").click();
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft");
    assert!(h.query_by_label("Hidden Apps 1").is_none());
    assert!(h.state().as_ref().unwrap().settings.hidden.is_empty());
    assert_eq!(h.state().as_ref().unwrap().settings.filter, artcraft_launcher_ui_egui::settings::Filter::All);
}

#[test]
fn launch_options_are_saved_per_app_and_passed_when_it_opens() {
    use egui::accesskit::Role;
    let (mut h, sent) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.run_steps(6);
    let menu = |h: &mut Harness<'static, Option<LauncherUi>>| {
        h.get_by_label("More actions for WordCraft").click();
        h.run_steps(3);
    };
    menu(&mut h);
    h.get_by_label("Launch options…").click();
    h.run_steps(3);
    let field = "Flags added each time the app is opened";
    h.get_by_role_and_label(Role::TextInput, field).click();
    h.get_by_role_and_label(Role::TextInput, field).type_text(r#"--dir "My Docs" --open"#);
    h.run_steps(3);
    h.get_by_label("Save").click();
    h.run_steps(3);
    assert_eq!(h.state().as_ref().unwrap().settings.launch_flags.get("wordcraft").map(String::as_str), Some(r#"--dir "My Docs" --open"#));

    menu(&mut h);
    h.get_all_by_label("Open").last().unwrap().click(); // the menu's
    h.run_steps(3);
    let args: Vec<String> = ["--dir", "My Docs", "--open"].map(String::from).into();
    assert!(sent.borrow().contains(&Command::Launch { app: "wordcraft".into(), args }));
    // The other apps open with nothing added.
    assert!(!h.state().as_ref().unwrap().settings.launch_flags.contains_key("lightcraft"));
}

#[test]
fn launch_options_with_an_unclosed_quote_are_not_saved_or_launched() {
    use egui::accesskit::Role;
    let (mut h, sent) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("More actions for WordCraft").click();
    h.run_steps(3);
    h.get_by_label("Launch options…").click();
    h.run_steps(3);
    let field = "Flags added each time the app is opened";
    h.get_by_role_and_label(Role::TextInput, field).click();
    h.get_by_role_and_label(Role::TextInput, field).type_text(r#"--dir "My Docs"#);
    h.run_steps(3);
    h.get_by_label("A quote isn't closed.");
    h.get_by_label("Save").click();
    h.run_steps(3);
    assert!(h.state().as_ref().unwrap().settings.launch_flags.is_empty());
    h.get_by_label("Cancel").click();
    h.run_steps(3);

    // Flags edited by hand in the settings file: the app isn't opened with half of them.
    h.state_mut().as_mut().unwrap().settings.launch_flags.insert("wordcraft".into(), "'oops".into());
    sent.borrow_mut().clear();
    h.get_by_label("More actions for WordCraft").click();
    h.run_steps(3);
    h.get_all_by_label("Open").last().unwrap().click(); // the menu's
    h.run_steps(3);
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::Launch { .. })));
}

#[test]
/// One click on the wide toolbar's View button moves to the next view, with no menu in between:
/// every size and the table come round once, then the cycle starts again.
fn view_button_cycles_on_one_click() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(6);
    let state = |h: &Harness<'static, Option<LauncherUi>>| {
        let s = &h.state().as_ref().unwrap().settings;
        (s.view, s.icon_size)
    };
    let start = state(&h);
    let mut seen = vec![start];
    for _ in 0..4 {
        h.get_by_label("View").click();
        h.run_steps(3);
        let now = state(&h);
        assert_ne!(now, *seen.last().unwrap(), "each click should change the view");
        seen.push(now);
    }
    assert_eq!(seen.last(), Some(&start), "four clicks should come back to the start: {seen:?}");
    assert!(seen.iter().any(|(v, _)| *v == ViewMode::Table), "the cycle should pass through the table: {seen:?}");

    // Right-click opens the menu without changing the view; picking Table there applies it.
    h.get_by_label("View").click_secondary();
    h.run_steps(3);
    assert_eq!(state(&h), start, "a right-click should not cycle");
    h.get_by_label("Table").click();
    h.run_steps(3);
    assert_eq!(h.state().as_ref().unwrap().settings.view, ViewMode::Table);
}

#[test]
/// The view switch stores Table, and the table names each app once in its wordmark rather than
/// again on the decorative icon.
fn switching_views() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("View").click_secondary();
    h.run_steps(3);
    h.get_by_label("Table").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.view, ViewMode::Table);
    h.get_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft");
    h.get_by_role_and_label(egui::accesskit::Role::Label, "WordCraft");
    // The row icon is decorative; the wordmark carries the name exactly once.
    assert_eq!(h.query_all_by_role_and_label(egui::accesskit::Role::Image, "PhotoCraft").count(), 0, "the table icon must not repeat the wordmark");
    assert_eq!(
        h.query_all_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft").count(),
        1,
        "the table wordmark names PhotoCraft exactly once"
    );
}

/// How far the middle of these lines of text is below the middle of the app icon beside them, in points.
fn below_icon_centre(h: &Harness<'_, Option<LauncherUi>>, lines: &[&str]) -> f32 {
    let text = lines.iter().map(|l| h.get_by_role_and_label(egui::accesskit::Role::Label, l).rect()).reduce(|a, b| a.union(b)).unwrap();
    let icon = h
        .query_all(egui_kittest::kittest::by().role(egui::accesskit::Role::Image))
        .map(|n| n.rect())
        .filter(|r| r.right() <= text.left() && r.top() < text.bottom() && r.bottom() > text.top())
        .max_by(|a, b| a.right().total_cmp(&b.right()))
        .unwrap();
    assert!(text.left() - icon.right() < 24.0, "no icon beside {lines:?}");
    text.center().y - icon.center().y
}

#[test]
fn card_identity_leaves_room_for_the_byline_and_table_text_centres_on_the_icon() {
    for (scale, suffix) in [(1.0, "-1x"), (1.5, "-1.5x"), (2.0, "-2x")] {
        let (mut h, _) = harness_at(ViewMode::Grid, egui::Theme::Dark, true, scale);
        h.run_steps(8);
        snapshot(&mut h, &format!("grid-dark{suffix}"));
        let off = below_icon_centre(&h, &["PhotoCraft", "Image editing"]);
        assert!((-30.0..0.0).contains(&off), "grid title and tagline sit above the byline at {scale}x: {off}");
        let (mut h, _) = harness_at(ViewMode::Table, egui::Theme::Light, true, scale);
        h.run_steps(8);
        snapshot(&mut h, &format!("table-light{suffix}"));
        let off = below_icon_centre(&h, &["PhotoCraft", "Image editing"]);
        assert!(off.abs() <= 0.5, "table at {scale}x: {off}");
    }
}

#[test]
fn every_table_column_sorts_both_ways() {
    use artcraft_launcher_ui_egui::settings::SortKey;
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1800.0, 1400.0));
    h.run_steps(6);
    assert!(h.query_by_label("Latest").is_none());
    assert!(h.query_by_label("Status").is_none());
    assert!(h.query_by_label("Installed").is_none());
    assert!(h.query_by_label("Not installed").is_none());
    assert!(h.query_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort").is_none());
    for (label, key) in [("App", SortKey::Name), ("Description", SortKey::Description), ("Publisher", SortKey::Publisher)] {
        h.get_by_role_and_label(egui::accesskit::Role::Button, label).click();
        h.run_steps(4);
        let ids = h.state().as_ref().unwrap().visible_ids_for_test();
        let mut expected = SUITE.iter().filter(|a| ids.contains(&a.id)).collect::<Vec<_>>();
        let value = |app: &artcraft_launcher_core::CraftApp| match key {
            SortKey::Name => app.name,
            SortKey::Description => app.tagline,
            SortKey::Publisher => app.publisher,
            _ => unreachable!(),
        };
        expected.sort_by_key(|a| value(a));
        assert_eq!(ids, expected.iter().map(|a| a.id).collect::<Vec<_>>(), "{label}: ascending rows");
        assert_eq!(h.get_by_label(label).value().as_deref(), Some("Ascending"));
        h.get_by_label(label).focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
        expected = SUITE.iter().filter(|a| ids.contains(&a.id)).collect();
        expected.sort_by_key(|a| std::cmp::Reverse(value(a)));
        assert_eq!(
            h.state().as_ref().unwrap().visible_ids_for_test(),
            expected.iter().map(|a| a.id).collect::<Vec<_>>(),
            "{label}: keyboard reverses rows"
        );
        assert_eq!(h.get_by_label(label).value().as_deref(), Some("Descending"));
    }
    h.get_by_label("Version").click();
    h.run_steps(4);
    assert_eq!(&h.state().as_ref().unwrap().visible_ids_for_test()[..4], ["effectcraft", "photocraft", "lightcraft", "wordcraft"]);
    h.get_by_label("Version").click();
    h.run_steps(4);
    assert_eq!(&h.state().as_ref().unwrap().visible_ids_for_test()[..4], ["wordcraft", "lightcraft", "photocraft", "effectcraft"]);
    h.get_by_label("0.4.0");
    h.get_by_label("0.3.0");
    h.get_by_label("0.4.1 → 0.5.0");
    h.get_by_label("0.5.0 → 0.6.0");
    h.state_mut().as_mut().unwrap().settings.pin_app("vectorcraft");
    h.run_steps(4);
    h.get_by_label("Version").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().visible_ids_for_test()[0], "vectorcraft", "pins retain their own order above sorted rows");
}

/// The first close to the tray is explained once, by a system notification (#45, #215).
#[test]
fn the_first_close_to_the_tray_is_explained_once() {
    struct Notices(Vec<(String, String)>);
    impl Host for Notices {
        fn notify(&mut self, title: &str, body: &str) {
            self.0.push((title.to_string(), body.to_string()));
        }
    }
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    let mut host = Notices(Vec::new());
    let l = h.state_mut().as_mut().unwrap();
    assert!(!l.settings.tray_hint_shown);
    l.hidden_to_tray(&mut host);
    l.hidden_to_tray(&mut host);
    assert!(l.settings.tray_hint_shown);
    assert_eq!(host.0.len(), 1, "{:?}", host.0);
    assert_eq!(host.0[0].0, "ArtCraft Launcher is still running");
    assert!(host.0[0].1.contains("tray icon"), "{}", host.0[0].1);
}

#[test]
fn community_apps_can_be_hidden_and_restored_in_settings() {
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, _) = harness(view, egui::Theme::Dark, true);
        h.run_steps(6);
        assert!(!h.state().as_ref().unwrap().settings.hide_community_apps);
        assert!(h.query_by_label("SolidCraft details").is_some());
        h.get_by_label("Settings").click();
        h.run_steps(4);
        h.get_by_label("Hide community apps").scroll_to_me();
        h.run_steps(12);
        h.get_by_label("Hide community apps").click();
        h.run_steps(2);
        assert!(h.state().as_ref().unwrap().settings.hide_community_apps);
        h.get_by_label("Done").click();
        h.run_steps(4);
        assert!(h.query_by_label("SolidCraft details").is_none());
        assert!(h.query_by_label("PhotoCraft details").is_some());
        h.get_by_label("Settings").click();
        h.run_steps(4);
        h.get_by_label("Hide community apps").scroll_to_me();
        h.run_steps(12);
        h.get_by_label("Hide community apps").click();
        h.run_steps(2);
        h.get_by_label("Done").click();
        h.run_steps(4);
        assert!(h.query_by_label("SolidCraft details").is_some());
    }
}

#[test]
fn community_visibility_preference_round_trips_and_defaults_off_for_old_settings() {
    let old: Settings = serde_json::from_str("{}").unwrap();
    assert!(!old.hide_community_apps);
    let settings = Settings { hide_community_apps: true, ..old };
    let restored: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    assert!(restored.hide_community_apps);
}

#[test]
/// The in-page Settings view announces its heading once, never opens as a modal dialog, and shows
/// the community section's Discord entry.
fn settings_link_to_discord() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(4);
    h.check_accessibility();
    assert_eq!(h.query_all_by_role(egui::accesskit::Role::Dialog).count(), 0, "Settings renders in-page, not as a modal");
    h.get_by_label("Community");
    snapshot(&mut h, "settings-dark");
    h.get_by_label("Questions, ideas and news from the ArtCraft team");
    h.get_by_label("Open Discord");
}

#[test]
/// After the taller Settings dialog, the uninstall prompt keeps its own content-sized modal with
/// its buttons close under the text (#88), and Cancel closes it.
fn the_uninstall_prompt_keeps_its_own_size_after_a_taller_dialog() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    // Settings is the tallest dialog: open it and close it again.
    h.get_by_label("Settings").click();
    h.run_steps(4);
    h.get_by_label("Done").click();
    h.run_steps(3);
    // PhotoCraft is installed, so its … menu offers Uninstall.
    h.get_by_role_and_label(egui::accesskit::Role::Button, "More actions for PhotoCraft").click();
    h.run_steps(3);
    h.get_by_label("Uninstall…").click();
    h.run_steps(4);
    h.check_accessibility();
    h.get_by_role_and_label(egui::accesskit::Role::Label, "Uninstall PhotoCraft?");
    assert_eq!(h.query_all_by_label_contains("Uninstall PhotoCraft?").count(), 1, "the title icon is decorative, not a second copy of the heading");
    snapshot(&mut h, "uninstall-prompt-dark");
    // The buttons follow the text closely, not somewhere down the height Settings had (#88).
    let text = h.get_by_label("The app will be moved to the Trash. Your documents and settings stay.").rect();
    let button = h.get_by_label("Uninstall").rect();
    let gap = button.top() - text.bottom();
    assert!((0.0..48.0).contains(&gap), "the buttons sit {gap} px below the text");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(h.query_by_label("Uninstall").is_none());
}

#[test]
/// The catalog footer and Settings have suite links; card and table menus have app-specific links.
fn links_to_the_website_github_and_each_apps_pages() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("Website");
    // Card … menu links the app's GitHub repository and Website.
    h.get_by_label("More actions for WordCraft").click();
    h.run_steps(3);
    h.get_by_label("GitHub repository");
    assert_eq!(h.query_all_by_label("Website").count(), 2, "the app link and suite footer link are both present");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    // Settings › General › Community carries Discord.
    h.get_by_label("Settings").click();
    h.run_steps(4);
    h.get_by_label("Open Discord");
    // The table's … menu also has the app's website and GitHub repo.
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("More actions for WordCraft").click();
    h.run_steps(3);
    h.get_by_label("GitHub repository");
    assert_eq!(h.query_all_by_label("Website").count(), 2, "the app link and suite footer link are both present");
}

/// Clicks the `n`th widget labelled `label` and returns the URL the app asked to open.
fn click_nth_opens(h: &mut Harness<'_, Option<LauncherUi>>, label: &str, n: usize) -> Option<String> {
    h.get_all_by_label(label).nth(n)?.click();
    for _ in 0..3 {
        h.step();
        let url = h.output().platform_output.commands.iter().find_map(|c| match c {
            egui::OutputCommand::OpenUrl(o) => Some(o.url.clone()),
            _ => None,
        });
        if url.is_some() {
            return url;
        }
    }
    None
}

fn click_opens(h: &mut Harness<'_, Option<LauncherUi>>, label: &str) -> Option<String> {
    click_nth_opens(h, label, 0)
}

/// Every URL the widgets labelled `label` open.
fn all_opened(h: &mut Harness<'_, Option<LauncherUi>>, label: &str) -> Vec<String> {
    let n = h.query_all_by_label(label).count();
    (0..n).filter_map(|i| click_nth_opens(h, label, i)).collect()
}

#[test]
/// Settings community/social links and card menu links open their expected pages.
fn links_open_the_right_pages() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    // The card's … menu opens the app's repository and releases pages.
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(3);
    assert_eq!(click_opens(&mut h, "GitHub repository").as_deref(), Some("https://github.com/storytold/photocraft"));
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(3);
    assert_eq!(click_opens(&mut h, "All releases").as_deref(), Some("https://github.com/storytold/photocraft/releases"));
    // The always-visible catalog footer also reaches the suite website and Discord.
    assert_eq!(click_opens(&mut h, "Website").as_deref(), Some("https://getartcraft.com"));
    assert_eq!(click_opens(&mut h, "Discord").as_deref(), Some("https://discord.gg/artcraft"));
    assert_eq!(click_opens(&mut h, "GitHub").as_deref(), Some("https://github.com/storytold"));
    assert_eq!(click_opens(&mut h, "X").as_deref(), Some("https://x.com/get_artcraft"));
    assert_eq!(click_opens(&mut h, "YouTube").as_deref(), Some("https://www.youtube.com/@OfficialArtcraftStudios"));
    assert_eq!(click_opens(&mut h, "TikTok").as_deref(), Some("https://www.tiktok.com/@artcraft.studios"));
    assert_eq!(click_opens(&mut h, "Instagram").as_deref(), Some("https://www.instagram.com/officialartcraftstudios"));
    assert_eq!(click_opens(&mut h, "LinkedIn").as_deref(), Some("https://www.linkedin.com/company/artcraft-ai"));
    // The Discord row in Settings › General.
    h.get_by_label("Settings").click();
    h.run_steps(4);
    assert_eq!(click_opens(&mut h, "Open Discord").as_deref(), Some("https://discord.gg/artcraft"));
}

/// An asset URL can come straight from GitHub's release JSON; it must not reach the opener when
/// it carries an opener metacharacter, whether it is shown on a card or in the launcher dialog.
#[test]
fn hostile_release_asset_urls_never_reach_the_opener() {
    const HOSTILE: &str = "https://github.com/storytold/photocraft/releases/download/v0.5.0/photocraft-0.5.0-macos-universal.dmg|calc.exe";

    let mut ev = events();
    for event in &mut ev {
        if let Event::Latest { app, latest: LatestRelease::Found(release), .. } = event
            && app.as_str() == "photocraft"
            && let Some(asset) = release.assets.first_mut()
        {
            asset.url = HOSTILE.to_string();
        }
    }
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, false, 1.0);
    h.run_steps(8);
    assert!(h.query_all_by_label("Download for macOS").count() >= 8, "the cards must offer their asset downloads");
    let opened = all_opened(&mut h, "Download for macOS");
    assert!(!opened.iter().any(|url| url.as_str() == HOSTILE), "a hostile card asset URL reached the opener: {opened:?}");

    let mut ev = events();
    let mut launcher_release = release("artcraft-launcher", "0.2.0", NOW);
    launcher_release.assets[0].url = HOSTILE.to_string();
    ev.push(Event::LauncherUpdate(launcher_release));
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, false, 1.0);
    h.run_steps(6);
    assert_eq!(h.query_all_by_label("Download").count(), 1, "the launcher update dialog must be open");
    let opened = all_opened(&mut h, "Download");
    assert!(opened.is_empty(), "a hostile launcher-dialog asset URL reached the opener: {opened:?}");
}

#[test]
fn discord_link_opens_app_when_discord_is_installed() {
    let (mut h, _) = harness_with_discord(Some(artcraft_launcher_core::catalog::DISCORD_APP_URL));
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(4);
    assert_eq!(click_opens(&mut h, "Open Discord").as_deref(), Some("discord://-/invite/artcraft"));
}

#[test]
/// Background app detection remains on its own five-minute cadence; release polling is separate.
fn looks_again_at_installed_apps_every_few_minutes_not_every_frame() {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let clock = Rc::new(Cell::new(NOW));
    let mut backend = Some(Fake {
        events: events(),
        sent: sent.clone(),
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: Default::default(),
        clock: clock.clone(),
    });
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut NoHost);
                l.ui(ui, &mut NoHost);
            }
        },
        None,
    );
    let detects = |sent: &Rc<RefCell<Vec<Command>>>| sent.borrow().iter().filter(|c| **c == Command::Detect).count();
    h.run_steps(10);
    assert_eq!(detects(&sent), 0, "the backend's own startup detection is enough");
    clock.set(NOW + 4 * 60);
    h.run_steps(10);
    assert_eq!(detects(&sent), 0, "not before five minutes");
    clock.set(NOW + 5 * 60);
    h.run_steps(10);
    assert_eq!(detects(&sent), 1, "once at five minutes, not once per frame");
}

#[test]
/// Update and restart queues `UpdateLauncher`, progress hides the button, and
/// `LauncherRestarting` asks the host to quit; the update title is announced once.
fn the_launcher_updates_itself_and_quits_to_restart() {
    struct QuitHost(Rc<Cell<bool>>);
    impl Host for QuitHost {
        fn quit(&mut self) {
            self.0.set(true);
        }
    }
    let sent = Rc::new(RefCell::new(Vec::new()));
    let mut events = events();
    events.push(Event::LauncherUpdate(release("artcraft-launcher", "0.2.0", NOW)));
    let shared_events = Rc::new(RefCell::new(Vec::new()));
    struct Scripted {
        inner: Fake,
        later: Rc<RefCell<Vec<Event>>>,
    }
    impl Backend for Scripted {
        fn send(&mut self, c: Command) {
            self.inner.send(c);
        }
        fn poll(&mut self) -> Vec<Event> {
            let mut out = self.inner.poll();
            out.extend(self.later.borrow_mut().drain(..));
            out
        }
        fn capabilities(&self) -> Capabilities {
            self.inner.capabilities()
        }
        fn platform(&self) -> Option<Platform> {
            self.inner.platform()
        }
        fn now(&self) -> i64 {
            self.inner.now()
        }
    }
    let quit = Rc::new(Cell::new(false));
    let mut host = QuitHost(quit.clone());
    let mut backend = Some(Scripted {
        inner: Fake {
            events,
            sent: sent.clone(),
            manage: true,
            pictures: Rc::default(),
            asked: Vec::new(),
            downloads: Default::default(),
            clock: Rc::new(Cell::new(NOW)),
        },
        later: shared_events.clone(),
    });
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut host);
                l.ui(ui, &mut host);
            }
        },
        None,
    );
    h.run_steps(6);
    h.get_by_role_and_label(egui::accesskit::Role::Label, "ArtCraft Launcher 0.2.0 is available.");
    assert_eq!(
        h.query_all_by_label_contains("ArtCraft Launcher 0.2.0 is available").count(),
        1,
        "the update title is announced once, not once by the icon and once by the heading"
    );
    h.get_by_label("Update and restart").click();
    h.run_steps(2);
    assert!(sent.borrow().contains(&Command::UpdateLauncher));
    // Downloading: the banner shows progress instead of the button.
    shared_events
        .borrow_mut()
        .push(Event::Progress { app: "artcraft-launcher".into(), phase: JobPhase::Downloading { done: 5 << 20, total: 10 << 20 } });
    h.run_steps(3);
    assert!(h.query_by_label("Update and restart").is_none());
    assert!(!quit.get());
    // In place: the launcher quits so the helper can start the new one.
    shared_events.borrow_mut().push(Event::LauncherRestarting);
    h.run_steps(3);
    assert!(quit.get());
}

#[test]
/// A found launcher update opens the relaunch prompt once; Later dismisses it and leaves the
/// toolbar banner.
fn launcher_update_prompts_to_relaunch_with_updated_version() {
    let mut ev = events();
    ev.push(Event::LauncherUpdate(release("artcraft-launcher", "0.2.0", NOW)));
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    // Dialog pops up on launch with the update prompt
    h.get_by_role_and_label(egui::accesskit::Role::Label, "ArtCraft Launcher 0.2.0 is available.");
    assert_eq!(
        h.query_all_by_label_contains("ArtCraft Launcher 0.2.0 is available").count(),
        1,
        "the update title is announced once, not once by the icon and once by the heading"
    );
    h.get_by_label("A new version is available. Would you like to relaunch with the updated version?");
    h.get_by_label("What's new");
    // Clicking "Later" dismisses the modal dialog
    h.get_by_label("Later").click();
    h.run_steps(3);
    assert!(h.query_by_label("A new version is available. Would you like to relaunch with the updated version?").is_none());
    // Toolbar update banner is now visible with Update and restart
    h.get_by_label("Update and restart");
}

#[test]
fn the_current_desktop_setting_is_only_offered_where_the_os_has_desktops() {
    // NoHost has no desktops (Windows, Linux, web): no setting.
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(4);
    assert!(h.query_by_label("Open on the current desktop").is_none());
    // On by default for everyone; macOS shows it in Settings (DesktopHost::has_desktops).
    assert!(Settings::default().show_on_current_desktop);
}

#[test]
/// A message a job leaves to be acknowledged is a popup that only OK takes away, and the job's
/// own result does not say it a second time as a toast.
fn a_message_to_acknowledge_stays_until_ok() {
    let kept = "PhotoCraft was moved to D:\\Apps. The old copy was left there whole.";
    let mut evs = events();
    evs.push(Event::Acknowledge { app: "photocraft".into(), message: kept.into() });
    evs.push(Event::JobFinished { app: "photocraft".into(), result: Ok(kept.into()) });
    let mut backend = Some(Fake {
        events: evs,
        sent: Rc::new(RefCell::new(Vec::new())),
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    });
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { language: "en".into(), notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut NoHost);
                l.ui(ui, &mut NoHost);
            }
        },
        None,
    );
    h.run_steps(6);
    assert_eq!(h.query_all_by_label(kept).count(), 1, "the popup says it, and no toast repeats it");
    h.get_by_label("OK").click();
    h.run_steps(4);
    assert!(h.query_by_label(kept).is_none());
}

/// A backend whose events in `later` arrive at the next poll after the test puts them there.
struct Later {
    inner: Fake,
    later: Rc<RefCell<Vec<Event>>>,
}
impl Backend for Later {
    fn send(&mut self, command: Command) {
        self.inner.send(command);
    }
    fn poll(&mut self) -> Vec<Event> {
        let mut out = self.inner.poll();
        out.append(&mut self.later.borrow_mut());
        out
    }
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }
    fn platform(&self) -> Option<Platform> {
        self.inner.platform()
    }
    fn now(&self) -> i64 {
        self.inner.now()
    }
}

#[test]
/// Settings > Storage is where a move starts, so a message that waits to be acknowledged shows
/// over Settings, and Escape closes neither of them.
fn a_message_to_acknowledge_shows_over_settings() {
    let kept = "PhotoCraft was moved to D:\\Apps. The old copy was left there whole.";
    let later = Rc::new(RefCell::new(Vec::new()));
    let mut backend = Some(Later {
        inner: Fake {
            events: events(),
            sent: Rc::new(RefCell::new(Vec::new())),
            manage: true,
            pictures: Rc::default(),
            asked: Vec::new(),
            downloads: Default::default(),
            clock: Rc::new(Cell::new(NOW)),
        },
        later: later.clone(),
    });
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { language: "en".into(), notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut NoHost);
                l.ui(ui, &mut NoHost);
            }
        },
        None,
    );
    h.run_steps(6);
    open_settings_category(&mut h, "Storage");
    let in_settings = |h: &Harness<'_, Option<LauncherUi>>| {
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Storage").any(|node| node.rect().top() > 62.0)
    };
    assert!(in_settings(&h));
    later.borrow_mut().push(Event::Acknowledge { app: "photocraft".into(), message: kept.into() });
    later.borrow_mut().push(Event::JobFinished { app: "photocraft".into(), result: Ok(kept.into()) });
    h.run_steps(6);
    assert_eq!(h.query_all_by_label(kept).count(), 1, "the popup shows over Settings, and no toast repeats it");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert_eq!(h.query_all_by_label(kept).count(), 1, "Escape does not acknowledge it");
    assert!(in_settings(&h), "and does not close Settings beneath it");
    h.get_by_label("OK").click();
    h.run_steps(4);
    assert!(h.query_by_label(kept).is_none());
    assert!(in_settings(&h), "OK closes only the popup");
}

#[test]
/// A feed alert is acknowledged only by OK (persisted). An announcement waits in the header's bell,
/// counted as unread until the bell is opened, and stays listed until its own Dismiss is clicked.
fn feed_announcements_and_alerts_show_until_dismissed() {
    use artcraft_launcher_core::notices::Notice;
    let notice = |id: &str, title: &str, link: Option<&str>| Notice {
        id: id.into(),
        title: title.into(),
        body: format!("{title} body"),
        link: link.map(str::to_string),
        created_at: None,
        expires: None,
    };
    let sent = Rc::new(RefCell::new(Vec::new()));
    let mut evs = events();
    evs.push(Event::Notices {
        announcements: vec![notice("a1", "CADCraft 1.0 is out", Some("https://getartcraft.com/news"))],
        alerts: vec![notice("x1", "Security update", Some("https://getartcraft.com/security"))],
    });
    let mut backend = Some(Fake {
        events: evs,
        sent,
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    });
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut NoHost);
                l.ui(ui, &mut NoHost);
            }
        },
        None,
    );
    h.run_steps(6);
    // The alert pops up first; OK acknowledges it for good.
    h.get_by_label("Security update");
    h.get_by_label("Open link");
    h.get_by_label("OK").click();
    h.run_steps(4);
    assert!(h.query_by_label("Security update").is_none());
    assert!(h.state().as_ref().unwrap().settings.dismissed_notices.contains("x1"));
    // The announcement is not drawn over the apps: only the bell says it is there.
    assert!(h.query_by_label("CADCraft 1.0 is out").is_none());
    h.get_by_label("Announcements, 1 unread").click();
    h.run_steps(4);
    h.get_by_label("CADCraft 1.0 is out");
    h.get_by_label("View announcement");
    // Redesigned bell marks read explicitly via "Mark all read" (or when dismissed).
    h.get_by_label("Mark all read").click();
    h.run_steps(4);
    assert!(h.query_by_label("Announcements, 1 unread").is_none());
    assert!(h.state().as_ref().unwrap().settings.read_notices.contains("a1"));
    h.get_by_label("All").click();
    h.run_steps(4);
    h.get_all_by_label("Dismiss").last().unwrap().click();
    h.run_steps(4);
    assert!(h.query_by_label("CADCraft 1.0 is out").is_none());
    assert!(h.state().as_ref().unwrap().settings.dismissed_notices.contains("a1"));
    h.get_by_label("No announcements");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(h.query_by_label("No announcements").is_none());
    assert!(h.query_by_label("Announcements, 1 unread").is_none());
}

#[test]
fn automatic_checks_run_every_twelve_minutes() {
    use artcraft_launcher_ui_egui::settings::CheckEvery;
    assert_eq!(Settings::default().check_every.seconds(), Some(720));
    // Older saved choices still load, and mean "automatically" now.
    assert_eq!(CheckEvery::Day.seconds(), Some(720));
    assert_eq!(CheckEvery::Never.seconds(), None);
}

#[test]
/// With auto-update on, outdated apps are queued for Install and the launcher for
/// `UpdateLauncher`.
fn automatic_updates_queue_installs_for_outdated_apps_and_launcher() {
    let mut ev = events();
    ev.push(Event::LauncherUpdate(release("artcraft-launcher", "0.2.0", NOW)));
    let sent = Rc::new(RefCell::new(Vec::new()));
    let sent2 = sent.clone();
    let mut backend = Some(Fake {
        events: ev,
        sent: sent2,
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    });
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { auto_update: true, notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut NoHost);
                l.ui(ui, &mut NoHost);
            }
        },
        None,
    );
    h.run_steps(4);
    assert_update_commands(&sent, &["photocraft", "effectcraft"]);
    let commands = sent.borrow().clone();
    assert!(commands.contains(&Command::UpdateLauncher), "launcher update should be queued: {commands:?}");
}

#[test]
/// Automatic updates and update notices skip a newer release with nothing for this computer: its
/// install could only fail. The other update still goes ahead.
fn automatic_updates_skip_a_release_without_a_download_here() {
    let ev = no_photocraft_download_here(events());
    let sent = Rc::new(RefCell::new(Vec::new()));
    let sent2 = sent.clone();
    let mut backend = Some(Fake {
        events: ev,
        sent: sent2,
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    });
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { auto_update: true, notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut NoHost);
                l.ui(ui, &mut NoHost);
            }
        },
        None,
    );
    h.run_steps(4);
    assert_eq!(launches_and_installs(&sent, "photocraft"), (0, 0), "{:?}", sent.borrow());
    assert_eq!(launches_and_installs(&sent, "effectcraft"), (0, 1), "{:?}", sent.borrow());
    let notified = &h.state().as_ref().expect("the harness built the launcher").settings.notified;
    assert!(!notified.contains_key("photocraft") && notified.contains_key("effectcraft"), "{notified:?}");
}

#[test]
/// FreeBSD: PhotoCraft 0.4.1 sits in /usr/local/bin, installed outside the launcher, and 0.5.0
/// publishes a matching FreeBSD tarball. The launcher won't replace a system binary, and its
/// backend says so, so with notifications and automatic updates on there is no Update button or
/// count, no notice (and 0.5.0 isn't recorded as announced), no install queued; Open still opens it.
fn a_freebsd_system_binary_is_not_offered_an_update_it_would_refuse() {
    struct Notices(Rc<RefCell<Vec<String>>>);
    impl Host for Notices {
        fn notify(&mut self, title: &str, _body: &str) {
            self.0.borrow_mut().push(title.to_string());
        }
    }
    let name = "photocraft-0.5.0-freebsd-x86_64.tar.gz";
    let tarball = Release {
        assets: vec![Asset {
            name: name.into(),
            size: 150 << 20,
            url: format!("https://github.com/storytold/photocraft/releases/download/v0.5.0/{name}"),
            sha256: None,
        }],
        ..release("photocraft", "0.5.0", NOW - 86_400)
    };
    let system = Installed {
        version: version::parse("0.4.1"),
        source: InstallSource::Binary,
        location: "/usr/local/bin/photocraft".into(),
        package: None,
        externally_managed: false,
        origin: None,
        installation: None,
    };
    let mut ev = vec![Event::Latest { app: "photocraft".into(), latest: LatestRelease::Found(tarball), from: Origin::ArtCraftApi }];
    for app in &SUITE {
        ev.push(Event::Detected { app: app.id.into(), installed: (app.id == "photocraft").then(|| system.clone()) });
    }
    // What the native backend answers for this copy: an install would refuse it.
    ev.push(Event::Installable { app: "photocraft".into(), installable: false });
    ev.push(Event::CheckFinished { at: NOW - 180, source: Source::GitHubApi, rate_limited_until: None });

    let sent = Rc::new(RefCell::new(Vec::new()));
    let notices = Rc::new(RefCell::new(Vec::new()));
    let fake = Fake {
        events: ev,
        sent: sent.clone(),
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    };
    let mut backend = Some(PlatformFake { inner: fake, platform: Platform { os: Os::FreeBsd, arch: Arch::X64 } });
    let host_notices = notices.clone();
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { auto_update: true, notify: true, ..Settings::default() }));
            }
            let mut host = Notices(host_notices.clone());
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut host);
                l.ui(ui, &mut host);
            }
        },
        None,
    );
    h.run_steps(8);

    assert!(h.query_by_label("Update to 0.5.0").is_none(), "no Update button");
    assert!(h.query_by_label_contains("without updating").is_none(), "no split");
    assert!(h.query_by_label_contains("Update all").is_none() && h.query_by_label("Update 1 app").is_none(), "no update count");
    assert!(notices.borrow().is_empty(), "no update notice: {:?}", notices.borrow());
    let launcher = h.state().as_ref().expect("the harness built the launcher");
    assert!(!launcher.settings.notified.contains_key("photocraft"), "0.5.0 isn't recorded as announced");
    assert_eq!(launches_and_installs(&sent, "photocraft"), (0, 0), "no automatic install: {:?}", sent.borrow());

    let card = h.get_by_label("PhotoCraft details").rect();
    h.get_all_by_label("Open").find(|n| card.contains(n.rect().center())).expect("PhotoCraft's Open").click();
    h.run_steps(2);
    assert_eq!(launches_and_installs(&sent, "photocraft"), (1, 0), "Open still opens it: {:?}", sent.borrow());
}

#[test]
/// With auto-update off, no app install or launcher update is queued.
fn automatic_updates_are_disabled_by_default() {
    let mut ev = events();
    ev.push(Event::LauncherUpdate(release("artcraft-launcher", "0.2.0", NOW)));
    let sent = Rc::new(RefCell::new(Vec::new()));
    let sent2 = sent.clone();
    let mut backend = Some(Fake {
        events: ev,
        sent: sent2,
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    });
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { auto_update: false, notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut NoHost);
                l.ui(ui, &mut NoHost);
            }
        },
        None,
    );
    h.run_steps(4);
    let commands = sent.borrow().clone();
    assert!(!commands.contains(&Command::Install { app: "photocraft".into() }), "photocraft should not be auto-installed when auto_update is false");
    assert!(!commands.contains(&Command::UpdateLauncher), "launcher should not be auto-updated when auto_update is false");
}

#[test]
/// The footer names release origins in ready and rate-limited states.
fn the_footer_names_the_services_behind_what_is_on_screen() {
    let footer = |extra: Vec<Event>| {
        let mut evs = events();
        evs.extend(extra);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut backend = Some(Fake {
            events: evs,
            sent,
            manage: true,
            pictures: Rc::default(),
            asked: Vec::new(),
            downloads: Default::default(),
            clock: Rc::new(Cell::new(NOW)),
        });
        let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
            move |ui, state: &mut Option<LauncherUi>| {
                if state.is_none()
                    && let Some(b) = backend.take()
                {
                    *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { notify: false, ..Settings::default() }));
                }
                if let Some(l) = state.as_mut() {
                    l.logic(&ui.ctx().clone(), &mut NoHost);
                    l.ui(ui, &mut NoHost);
                }
            },
            None,
        );
        h.run_steps(6);
        let label =
            h.get_by_label_contains("Checked ").accesskit_node().label().or_else(|| h.get_by_label_contains("Checked ").accesskit_node().value());
        label.unwrap_or_default()
    };
    let (mut ready, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    ready.run_steps(6);
    ready.get_by_label_contains("Checked ");
    let limited = Event::CheckFinished { at: NOW - 180, source: Source::GitHubApi, rate_limited_until: Some(NOW + 600) };
    assert_eq!(footer(vec![limited.clone()]), "Checked 3 min ago · using ArtCraft API");
    let from_github = vec![
        Event::Latest { app: "wordcraft".into(), latest: LatestRelease::Found(release("wordcraft", "0.3.1", NOW)), from: Origin::GitHub },
        limited,
    ];
    assert_eq!(footer(from_github), "Checked 3 min ago · using ArtCraft API and GitHub");
}

#[test]
fn web_build_offers_downloads() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, false);
    h.run_steps(8);
    snapshot(&mut h, "web-grid-dark");
    assert!(h.query_all_by_label("Download for macOS").count() >= 8);
    assert!(h.query_by_label("Install").is_none());
    assert!(h.query_by_label_contains("without updating").is_none(), "nothing installed to open on the web");
}

#[test]
/// A custom title bar shows Minimize, Maximize and Close, and Close requests the viewport close
/// command.
fn custom_title_bar_has_window_buttons() {
    struct FramelessHost;
    impl Host for FramelessHost {
        fn title_bar(&self) -> artcraft_launcher_ui_egui::TitleBar {
            artcraft_launcher_ui_egui::TitleBar::Custom
        }
    }
    let mut backend = Some(Fake {
        events: events(),
        sent: Rc::new(RefCell::new(Vec::new())),
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    });
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut FramelessHost);
                l.ui(ui, &mut FramelessHost);
            }
        },
        None,
    );
    h.run_steps(6);
    snapshot(&mut h, "grid-title-bar-dark");
    h.get_by_label("Minimize");
    h.get_by_label("Maximize");
    h.get_by_label("Close").click();
    h.step();
    let closes = h.output().viewport_output.values().any(|v| v.commands.contains(&egui::ViewportCommand::Close));
    assert!(closes, "the close button asks the window to close (the shell decides whether that hides it to the tray)");
}

/// With a dialog open, one click on the custom title bar's Close closes the window: the caption
/// buttons sit above the dialog's backdrop, as a system title bar does, so the click isn't spent
/// dismissing the dialog first (#853). The header's own controls beside them still take clicks.
#[test]
fn close_button_closes_with_a_dialog_open() {
    let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, artcraft_launcher_ui_egui::TitleBar::Custom);
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(2);
    h.get_by_label("Done");
    h.get_by_label("Close").click();
    h.step();
    let closes = h.output().viewport_output.values().any(|v| v.commands.contains(&egui::ViewportCommand::Close));
    assert!(closes, "the first click on Close closes the window");
    h.run_steps(2);
    h.get_by_label("Done");
}

/// Presses and releases at `pos`, and returns what the window was asked to do.
fn click_at(h: &mut Harness<'_, Option<LauncherUi>>, pos: egui::Pos2) -> Vec<egui::ViewportCommand> {
    let mut asked = Vec::new();
    for pressed in [true, false] {
        let input = h.input_mut();
        input.events.push(egui::Event::PointerMoved(pos));
        input.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
        asked.extend(h.output().viewport_output.values().flat_map(|v| v.commands.iter().cloned()));
    }
    h.run_steps(2);
    asked
}

/// Above a dialog the caption buttons are for the pointer alone: Tab stays in the dialog, and a
/// click just beside them is still the backdrop's (#853).
#[test]
fn the_lifted_caption_buttons_leave_tab_and_the_backdrop_to_the_dialog() {
    let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, artcraft_launcher_ui_egui::TitleBar::Custom);
    h.run_steps(6);
    let tab = |h: &mut Harness<'_, Option<LauncherUi>>| -> String {
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        let focused = h.root().query_all(egui_kittest::kittest::by()).find(|n| n.accesskit_node().is_focused());
        focused.map_or(String::new(), |n| n.accesskit_node().label().unwrap_or_default().to_string())
    };
    let caption = ["Minimize", "Maximize", "Close"];
    let reached: Vec<String> = (0..12).map(|_| tab(&mut h)).filter(|l| caption.contains(&l.as_str())).collect();
    assert_eq!(reached, caption, "without a dialog Tab reaches them in the order they're drawn");
    let open_uninstall = |h: &mut Harness<'_, Option<LauncherUi>>| {
        h.get_by_role_and_label(egui::accesskit::Role::Button, "More actions for PhotoCraft").click();
        h.run_steps(3);
        h.get_by_label("Uninstall…").click();
        h.run_steps(4);
    };
    open_uninstall(&mut h);
    for _ in 0..20 {
        let focused = tab(&mut h);
        assert!(!caption.contains(&focused.as_str()), "Tab left the dialog for {focused}");
    }
    let close = h.get_by_label("Close").rect();
    let asked = click_at(&mut h, egui::pos2(close.center().x, close.bottom() + 3.0));
    assert!(asked.is_empty(), "below Close: {asked:?}");
    assert!(h.query_by_label("Uninstall").is_none(), "a click below Close dismisses the dialog");
    open_uninstall(&mut h);
    let minimize = h.get_by_label("Minimize").rect();
    let asked = click_at(&mut h, egui::pos2(minimize.left() - 3.0, minimize.center().y));
    assert!(asked.is_empty(), "left of Minimize: {asked:?}");
    assert!(h.query_by_label("Uninstall").is_none(), "a click left of Minimize dismisses the dialog");
}

/// The details drawer stays below the caption buttons, including while the page is open.
#[test]
fn the_details_drawer_keeps_the_caption_buttons_accessible() {
    let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, artcraft_launcher_ui_egui::TitleBar::Custom);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    open_gallery(&mut h);
    for (label, command) in [
        ("Minimize", egui::ViewportCommand::Minimized(true)),
        ("Maximize", egui::ViewportCommand::Maximized(true)),
        ("Close", egui::ViewportCommand::Close),
    ] {
        let spot = h.get_by_label(label).rect().center();
        let asked = click_at(&mut h, spot);
        assert!(asked.contains(&command), "{label} did not reach the launcher window: {asked:?}");
        h.get_by_label(LEAD_PICTURE);
    }
}

/// The picture has its own close button below the window's Close.
#[test]
fn the_enlarged_pictures_close_closes_the_picture_not_the_window() {
    let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, artcraft_launcher_ui_egui::TitleBar::Custom);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    open_gallery(&mut h);
    h.get_by_label(LEAD_PICTURE).click();
    h.run_steps(4);
    let picture = h.query_all_by_label("Close (Esc)").map(|n| n.rect()).min_by(|a, b| a.top().total_cmp(&b.top())).unwrap();
    let window = h.get_by_label("Close").rect();
    assert!(picture.top() >= window.bottom(), "the picture's close overlaps the caption: {picture:?}");
    let asked = click_at(&mut h, window.center());
    assert!(asked.contains(&egui::ViewportCommand::Close), "the title bar did not receive Close: {asked:?}");
    let asked = click_at(&mut h, picture.center());
    assert!(!asked.contains(&egui::ViewportCommand::Close), "the click reached the window's Close: {asked:?}");
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Close (Esc)").count(), 1, "the enlarged picture is still open");
    assert!(h.query_by_label(LEAD_PICTURE).is_some(), "the drawer remains open after closing the enlarged picture");
}

#[test]
fn settings_opens_over_the_drawer_and_receives_input_after_enlarging_a_picture() {
    use egui::accesskit::Role;

    let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, artcraft_launcher_ui_egui::TitleBar::Custom);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    open_gallery(&mut h);
    h.get_by_label(LEAD_PICTURE).click();
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Close (Esc)").count(), 2, "the enlarged picture is open");

    let settings = h.get_by_label("Settings").rect().center();
    click_at(&mut h, settings);
    assert_eq!(h.query_all_by_label("Close (Esc)").count(), 0, "the enlarged picture and drawer yield while in-page Settings is open");
    let mut focused_language = false;
    for _ in 0..25 {
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        if h.get_by_role_and_label(Role::ComboBox, "Language").accesskit_node().is_focused() {
            focused_language = true;
            break;
        }
    }
    assert!(focused_language, "Tab reaches the Language control inside Settings");

    let done = h.get_by_label("Done").rect().center();
    click_at(&mut h, done);
    assert!(h.query_by_label("Done").is_none(), "the mouse can activate a control inside Settings");
    h.get_by_label(LEAD_PICTURE);
    assert_eq!(h.query_all_by_label("Close (Esc)").count(), 1, "the enlarged picture must stay dismissed");
}

/// Maximized, the window's top-right pixel is the screen's corner: there is no resize band there,
/// so it belongs to the close button, as it does with Windows' own caption buttons (#374).
#[test]
fn maximized_the_close_button_reaches_the_screens_corner() {
    let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, artcraft_launcher_ui_egui::TitleBar::Custom);
    h.run_steps(6);
    let set_maximized = |h: &mut Harness<'_, Option<LauncherUi>>, maximized: bool| {
        h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().maximized = Some(maximized);
        h.run_steps(2);
    };
    // Presses and releases at `pos`, and returns what the window was asked to do.
    let click = |h: &mut Harness<'_, Option<LauncherUi>>, pos: egui::Pos2| -> Vec<egui::ViewportCommand> {
        let mut asked = Vec::new();
        for pressed in [true, false] {
            let input = h.input_mut();
            input.events.push(egui::Event::PointerMoved(pos));
            input.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
            asked.extend(h.output().viewport_output.values().flat_map(|v| v.commands.iter().cloned()));
        }
        asked
    };
    // Windowed, the clickable area stops short of the button's top-right corner by the resize
    // band; maximized, it reaches it.
    let windowed = h.get_by_label("Close").rect();
    set_maximized(&mut h, true);
    let maximized = h.get_by_label("Close").rect();
    assert!(maximized.top() < windowed.top() && maximized.right() > windowed.right(), "windowed {windowed:?}, maximized {maximized:?}");
    // The button's own corner stands in for the screen's: the harness keeps the app 8 px in from
    // the window. Windowed, it is beyond the band and egui's click tolerance; maximized, it closes.
    let corner = egui::pos2(maximized.right() - 0.5, maximized.top() + 0.5);
    let asked = click(&mut h, corner);
    assert!(asked.contains(&egui::ViewportCommand::Close), "maximized: {asked:?}");
    set_maximized(&mut h, false);
    let asked = click(&mut h, corner);
    assert!(!asked.contains(&egui::ViewportCommand::Close), "windowed: {asked:?}");
    // And the window's own corner is still for resizing.
    let asked = click(&mut h, egui::pos2(1180.0 - 0.5, 0.5));
    assert!(asked.iter().any(|c| matches!(c, egui::ViewportCommand::BeginResize(_))), "{asked:?}");
}

#[test]
fn moving_along_a_resize_edge_into_a_corner_updates_the_cursor() {
    let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, artcraft_launcher_ui_egui::TitleBar::Custom);
    h.run_steps(4);
    let edge = egui::pos2(40.0, 2.0);
    let corner = egui::pos2(10.0, 2.0);
    h.hover_at(edge);
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeNorth);
    assert!(h.ctx.pointer_move_needs_pass(egui::ViewportId::ROOT, Some(edge), corner));
    h.hover_at(corner);
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeNorthWest);
}

/// A quick drag on an edge only resizes: egui sees it as one spot, so nothing nearby may click (#571).
#[test]
fn a_press_on_the_window_edge_only_resizes() {
    use egui::ViewportCommand as Asked;
    struct FramelessHost;
    impl Host for FramelessHost {
        fn title_bar(&self) -> artcraft_launcher_ui_egui::TitleBar {
            artcraft_launcher_ui_egui::TitleBar::Custom
        }
    }
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let mut backend = Some(Fake {
        downloads: Default::default(),
        events: events(),
        sent: Rc::new(RefCell::new(Vec::new())),
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        clock: Rc::new(Cell::new(NOW)),
    });
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 1200.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut FramelessHost);
                // The harness keeps its app 8 px in; a real header starts at the window's top.
                let window = ui.ctx().content_rect();
                ui.scope_builder(egui::UiBuilder::new().max_rect(window), |ui| l.ui(ui, &mut FramelessHost));
            }
        },
        None,
    );
    h.run_steps(6);
    let press = |h: &mut Harness<'_, Option<LauncherUi>>, pos: egui::Pos2| -> Vec<Asked> {
        let mut asked = Vec::new();
        for pressed in [true, false] {
            let input = h.input_mut();
            input.events.push(egui::Event::PointerMoved(pos));
            input.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
            asked.extend(h.output().viewport_output.values().flat_map(|v| v.commands.iter().cloned()));
        }
        h.run_steps(2);
        asked
    };
    let settings_open = |h: &Harness<'_, Option<LauncherUi>>| h.query_by_role_and_label(egui::accesskit::Role::Button, "Done").is_some();
    for label in ["Minimize", "Maximize", "Close", "Settings"] {
        let x = h.get_by_label(label).rect().center().x;
        let asked = press(&mut h, egui::pos2(x, 2.0));
        assert!(asked.iter().any(|c| matches!(c, Asked::BeginResize(_))), "{label}: {asked:?}");
        assert!(!asked.iter().any(|c| matches!(c, Asked::Minimized(_) | Asked::Maximized(_) | Asked::Close)), "{label}: {asked:?}");
    }
    assert!(!settings_open(&h), "the gear was pressed through the edge");
    // The first frame at a new size already covers the new edge, or Close slips out from under it.
    h.set_size(egui::vec2(1300.0, 1200.0));
    h.step();
    let x = h.get_by_label("Close").rect().center().x;
    let asked = press(&mut h, egui::pos2(x, 2.0));
    assert!(!asked.iter().any(|c| matches!(c, Asked::Close)), "after growing: {asked:?}");
    // The first frame after a restore has no edge areas to hit yet, only last frame's full buttons.
    let press_on_restore = |h: &mut Harness<'_, Option<LauncherUi>>, label: &str, y: f32| -> Vec<Asked> {
        h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().maximized = Some(true);
        h.run_steps(3);
        let x = h.get_by_label(label).rect().center().x;
        h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().maximized = Some(false);
        press(h, egui::pos2(x, y))
    };
    for label in ["Minimize", "Restore", "Close"] {
        let asked = press_on_restore(&mut h, label, 4.5);
        assert!(!asked.iter().any(|c| matches!(c, Asked::Minimized(_) | Asked::Maximized(_) | Asked::Close)), "{label} after restoring: {asked:?}");
    }
    // Just below the band, that frame's click is the button's.
    let asked = press_on_restore(&mut h, "Minimize", 5.5);
    assert!(asked.contains(&Asked::Minimized(true)), "below the band after restoring: {asked:?}");
    // A key press still works with the pointer resting on the band, and so does a click below it.
    let x = h.get_by_label("Minimize").rect().center().x;
    press(&mut h, egui::pos2(x, 4.5));
    h.get_by_label("Minimize").focus();
    h.run_steps(2);
    h.key_down(egui::Key::Enter);
    h.step();
    let asked: Vec<_> = h.output().viewport_output.values().flat_map(|v| v.commands.iter().cloned()).collect();
    assert!(asked.contains(&Asked::Minimized(true)), "by key: {asked:?}");
    h.key_up(egui::Key::Enter);
    h.step();
    for (label, want) in [("Minimize", Asked::Minimized(true)), ("Maximize", Asked::Maximized(true)), ("Close", Asked::Close)] {
        let x = h.get_by_label(label).rect().center().x;
        let asked = press(&mut h, egui::pos2(x, 5.5));
        assert!(asked.contains(&want), "{label} below the band: {asked:?}");
        assert!(!asked.iter().any(|c| matches!(c, Asked::BeginResize(_))), "{label} below the band: {asked:?}");
    }
    // A dialog's backdrop reaches the edges too; the press doesn't dismiss it.
    h.get_by_label("Settings").click();
    h.run_steps(4);
    assert!(settings_open(&h));
    let asked = press(&mut h, egui::pos2(590.0, 1198.0));
    assert!(asked.iter().any(|c| matches!(c, Asked::BeginResize(_))), "{asked:?}");
    assert!(settings_open(&h), "the dialog closed on a resize");
    // Above the dialog the caption buttons have a layer of their own (#853); the band over them still only resizes.
    for label in ["Minimize", "Maximize", "Close"] {
        let x = h.get_by_label(label).rect().center().x;
        let asked = press(&mut h, egui::pos2(x, 2.0));
        assert!(asked.iter().any(|c| matches!(c, Asked::BeginResize(_))), "{label} over the dialog: {asked:?}");
        assert!(!asked.iter().any(|c| matches!(c, Asked::Minimized(_) | Asked::Maximized(_) | Asked::Close)), "{label} over the dialog: {asked:?}");
    }
    for label in ["Minimize", "Restore", "Close"] {
        let asked = press_on_restore(&mut h, label, 4.5);
        assert!(
            !asked.iter().any(|c| matches!(c, Asked::Minimized(_) | Asked::Maximized(_) | Asked::Close)),
            "{label} restored over the dialog: {asked:?}"
        );
    }
    assert!(settings_open(&h), "the dialog closed on a resize");
}

#[test]
/// Details reuses the action row but must not show a reorder grip — there are no sibling pins to
/// drop onto in the drawer (pin toggle still appears).
fn details_drawer_hides_reorder_grip_for_pinned_apps() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.state_mut().as_mut().unwrap().settings.pin_app("photocraft");
    unlock_card_order(&mut h);
    h.run_steps(4);
    h.get_all_by_label_contains("Reorder PhotoCraft").next().expect("grid card still has a reorder grip");
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    // Exactly one Reorder control remains (the grid card behind the drawer), not a second in details.
    assert_eq!(h.query_all_by_label_contains("Reorder PhotoCraft").count(), 1, "details must not add a reorder grip");
    // Pin toggle appears in the drawer (grid cards pin/unpin through their … menu).
    assert_eq!(h.query_all_by_label("Unpin PhotoCraft").count(), 1);
    // Prefer the details … control (last in the tree) over the grid card's.
    h.get_all_by_label("More actions for PhotoCraft").last().expect("details more menu").click();
    h.run_steps(3);
    // Details … menu can Unpin, but Move up/down belong only on the list.
    h.get_by_label("Unpin");
    assert!(h.query_by_label("Move up").is_none());
    assert!(h.query_by_label("Move down").is_none());
}

#[test]
fn clicking_a_card_title_still_opens_details() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    let title = h.get_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft").rect();
    click_at(&mut h, title.center());
    h.run_steps(6);
    h.get_by_label("Website ↗");
}

#[test]
/// Clicking a card opens its details drawer with the page links, wrapping picture arrows and
/// Esc-to-close.
fn clicking_a_card_opens_its_details_drawer() {
    let (mut h, _sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    // Every app has a page: a card of each generation opens one.
    h.get_by_label("VectorCraft details");
    h.get_by_label("WordCraft details");
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    h.check_accessibility();
    assert_eq!(
        h.query_all_by_role_and_label(egui::accesskit::Role::Image, "PhotoCraft").count(),
        0,
        "the hero icon is decorative; the wordmark carries the app name"
    );
    assert_eq!(
        h.query_all_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft").count(),
        2,
        "exactly the grid card's wordmark and the details drawer's wordmark carry the app name"
    );
    snapshot(&mut h, "details-dark");
    h.get_all_by_label_contains("The image editor you already know how to use").last().unwrap();
    // The links the page offers as buttons of their own.
    h.get_by_label("Website ↗");
    h.get_by_label("GitHub ↗");
    h.get_by_label("Releases ↗");
    assert_eq!(h.query_all_by_label("What's Changed").count(), 1, "the release heading is shown once");
    h.get_by_role_and_label(egui::accesskit::Role::Image, "Windows");
    // The pictures are on the Gallery tab; enlarged, the picture arrows wrap around.
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Enlarge picture: PhotoCraft").is_none());
    open_gallery(&mut h);
    h.get_by_label(LEAD_PICTURE).click();
    h.run_steps(3);
    h.get_by_label_contains("Curves and type layers · 1/4");
    h.get_by_label("Previous picture (←)").click();
    h.run_steps(3);
    h.get_by_label_contains("Selections and masked adjustments · 4/4");
    h.get_by_label("Next picture (→)").click();
    h.run_steps(3);
    h.get_by_label_contains("Curves and type layers · 1/4");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Enlarge picture: PhotoCraft").is_none());
    // Esc closes it and the page is gone once it has slid out.
    h.key_press(egui::Key::Escape);
    h.run_steps(10);
    // The long headline belongs to the details sheet.
    assert_eq!(h.query_all_by_label_contains("The image editor you already know").count(), 0);
    h.get_by_label("PhotoCraft details");
}

#[test]
fn details_drawer_in_the_light_theme() {
    let (mut h, _sent) = harness(ViewMode::Grid, egui::Theme::Light, true);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    snapshot(&mut h, "details-light");
    h.get_all_by_label_contains("The image editor you already know how to use").last().unwrap();
}

#[test]
fn the_details_header_and_scrollbar_stay_inside_the_drawer_after_resize() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();

    for width in [1180.0, 720.0, 1000.0] {
        h.set_size(egui::vec2(width, 650.0));
        h.run_steps(12);
        let close = h.get_by_label("Close (Esc)").rect();
        let frame = h
            .output()
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(shape) if !shape.stroke.is_empty() && shape.rect.contains_rect(close) && shape.rect.height() > 400.0 => {
                    Some(shape.rect)
                }
                _ => None,
            })
            .expect("the drawer has a frame");
        assert!(frame.contains_rect(close));
        assert!(frame.width() <= 1121.0 && frame.height() <= 801.0, "{frame:?}");
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
        let scrollbar = dialog
            .query_all_by_role(egui::accesskit::Role::ScrollBar)
            .map(|node| node.rect())
            .filter(|rect| rect.height() > rect.width())
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("the details pane has a visible scrollbar");
        assert!(frame.contains_rect(scrollbar), "the scrollbar crosses the drawer frame at width {width}: {scrollbar:?} vs {frame:?}");
        // Jeremy's mockup (03/12) drops the track: the handle alone is painted, inside the bar.
        assert!(
            h.output().shapes.iter().any(|clipped| match &clipped.shape {
                egui::Shape::Rect(shape) => {
                    let painted = shape.rect.intersect(clipped.clip_rect);
                    painted.height() > 0.0 && scrollbar.expand(0.5).contains_rect(painted) && shape.fill != egui::Color32::TRANSPARENT
                }
                _ => false,
            }),
            "the scrollbar handle is painted at width {width}"
        );
    }
    h.check_accessibility();
    snapshot(&mut h, "details-bounded-dark");
}

#[test]
fn the_card_menu_rows_touch_and_its_rules_run_full_width() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(4);
    let notes = h.get_by_role_and_label(egui::accesskit::Role::Button, "Release notes").rect();
    let version = h.get_by_role_and_label(egui::accesskit::Role::Button, "Choose version").rect();
    assert_eq!((notes.left(), notes.right()), (version.left(), version.right()), "rows share one width");
    assert!((version.top() - notes.bottom()).abs() < 0.5, "rows in a group touch: {notes:?} {version:?}");
    // The rule before Pin to top runs the rows' full width, with room above and below it.
    let pin = h.get_by_role_and_label(egui::accesskit::Role::Button, "Pin to top").rect();
    let rule = h
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::LineSegment { points: [a, b], .. } if a.y == b.y && a.y > version.bottom() && a.y < pin.top() => {
                Some((a.x.min(b.x), a.x.max(b.x), a.y))
            }
            _ => None,
        })
        .expect("a rule between the groups");
    assert!(rule.0 <= version.left() + 1.0 && rule.1 >= version.right() - 1.0, "the rule spans the rows: {rule:?} vs {version:?}");
    assert!(rule.2 - version.bottom() > 4.0 && pin.top() - rule.2 > 4.0, "the rule has room each side: {rule:?}");
}

#[test]
fn card_sort_sits_beside_the_origin_tabs_and_table_sort_is_in_the_headers() {
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, _) = harness(view, egui::Theme::Dark, true);
        h.set_size(egui::vec2(1600.0, 900.0));
        h.run_steps(8);
        let community = h.get_by_label("Community").rect();
        let sorts: Vec<egui::Rect> = h.query_all_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort").map(|n| n.rect()).collect();
        if view == ViewMode::Table {
            assert!(sorts.is_empty(), "table sorting is in its headers");
            h.get_by_role_and_label(egui::accesskit::Role::Button, "App");
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Version");
            continue;
        }
        assert_eq!(sorts.len(), 1, "{view:?}: one sort control");
        let sort = sorts[0];
        assert!((sort.center().y - community.center().y).abs() < 2.0, "{view:?}: sort shares the tabs' row: {sort:?} vs {community:?}");
        assert!(sort.left() >= community.right(), "{view:?}: sort follows the tabs");
    }
}

#[test]
fn a_wide_toolbar_with_hidden_apps_has_only_one_sort_and_update_all() {
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, _) = harness(view, egui::Theme::Dark, true);
        h.set_size(egui::vec2(1220.0, 900.0));
        h.run_steps(8);
        h.state_mut().as_mut().unwrap().settings.hidden.insert("deckcraft".into());
        h.run_steps(4);
        h.get_by_label("Hidden Apps 1");
        assert_eq!(
            h.query_all_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort").count(),
            usize::from(view == ViewMode::Grid),
            "{view:?}: the table uses headers"
        );
        assert_eq!(h.query_all_by_label("Update all (2)").count(), 1, "{view:?}: one update all button");
    }
}

/// The tallest vertical scroll bar among `nodes`.
fn tallest_bar<'a>(nodes: impl Iterator<Item = egui_kittest::Node<'a>>) -> Option<egui::Rect> {
    nodes.map(|node| node.rect()).filter(|rect| rect.height() > rect.width()).max_by(|a, b| a.height().total_cmp(&b.height()))
}

/// The details card's frame: the stroked rect round the close button.
fn details_frame(h: &Harness<'_, Option<LauncherUi>>) -> egui::Rect {
    let close = h.get_by_label("Close (Esc)").rect();
    h.output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(shape) if !shape.stroke.is_empty() && shape.rect.contains_rect(close) && shape.rect.height() > 400.0 => {
                Some(shape.rect)
            }
            _ => None,
        })
        .expect("the drawer has a frame")
}

#[test]
fn the_catalog_scroll_bar_runs_down_the_window_edge_from_under_the_header() {
    let mut h = short_window(Rc::new(Cell::new(true)));
    // Wider than the cards' rail, so a bar at the rail's edge would sit well inside the window.
    h.set_size(egui::vec2(2000.0, 500.0));
    h.run_steps(8);
    // kittest's root panel keeps an 8 px margin that the launcher's own window does not.
    let edge = h.ctx.content_rect().right() - 8.0;
    let bar = tallest_bar(h.query_all_by_role(egui::accesskit::Role::ScrollBar)).expect("the short window's catalog scrolls");
    assert!(edge - bar.right() <= 2.0, "the bar is at the window's edge: {bar:?}, edge {edge}");
    let card = h.get_by_label("Image editing").rect();
    assert!(bar.left() - card.right() > 40.0, "the bar is clear of the cards' rail: {bar:?} vs {card:?}");
    let toolbar = h.get_by_label("All apps").rect();
    assert!(bar.top() <= toolbar.top(), "the bar starts above the toolbar, under the header: {bar:?} vs {toolbar:?}");
}

#[test]
fn the_narrow_catalog_table_scrolls_sideways_under_its_fixed_toolbar() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.set_size(egui::vec2(560.0, 900.0));
    h.run_steps(8);
    let status = h.get_by_role_and_label(egui::accesskit::Role::Button, "Version").rect();
    let refresh = h.get_by_label("Check for updates").rect();
    h.event(egui::Event::PointerMoved(egui::pos2(300.0, 400.0)));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(-150.0, 0.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(30);
    let moved = h.get_by_role_and_label(egui::accesskit::Role::Button, "Version").rect();
    assert!(moved.left() < status.left() - 20.0, "the table follows the horizontal scroll: {status:?} -> {moved:?}");
    assert_eq!(h.get_by_label("Check for updates").rect(), refresh, "the toolbar stays fixed");
}

#[test]
fn the_details_scroll_bar_runs_down_the_card_edge_from_its_top() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(30);
    let frame = details_frame(&h);
    let close = h.get_by_label("Close (Esc)").rect();
    let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
    let bar = tallest_bar(dialog.query_all_by_role(egui::accesskit::Role::ScrollBar)).expect("the details page scrolls");
    assert!(frame.contains_rect(bar), "{bar:?} in {frame:?}");
    // Jeremy's mockup (03/12) sets the thin handle 5 px in from the border; it still runs down
    // the card's right edge rather than beside the content.
    assert!(frame.right() - bar.right() <= 8.0, "the bar is at the card's edge: {bar:?} in {frame:?}");
    assert!(bar.top() <= close.top(), "the bar runs beside the header from the card's top: {bar:?} vs {close:?}");
}

#[test]
/// The wide details card follows Jeremy's mockup (03/12): the close button alone at the top, plain
/// Open and Update buttons, the website, source and support links in a footer bar under the page,
/// and pinning and hiding moved to the Manage tab so they stay reachable.
fn the_wide_details_card_keeps_its_header_plain_and_its_links_in_a_footer() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1600.0, 1000.0));
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(30);
    let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
    for gone in ["Next app", "Previous app", "Pin PhotoCraft to top", "More actions for PhotoCraft", "Website ↗"] {
        assert!(dialog.query_by_label(gone).is_none(), "{gone} is not on the wide card's Overview");
    }
    // Named in full ("Open 0.4.1 …"), it reads just "Open".
    let open = dialog.get_by(|n| n.role() == egui::accesskit::Role::Button && n.label().is_some_and(|l| l.starts_with("Open"))).rect();
    let update = dialog.get_by_role_and_label(egui::accesskit::Role::Button, "Update to 0.5.0").rect();
    assert!(update.left() >= open.right() + 8.0, "two buttons apart: {open:?} {update:?}");
    let close = dialog.get_by_label("Close (Esc)").rect();
    let support = dialog.get_by_role_and_label(egui::accesskit::Role::Button, "Support").rect();
    let website = dialog.get_by_role_and_label(egui::accesskit::Role::Button, "App website").rect();
    dialog.get_by_role_and_label(egui::accesskit::Role::Button, "Source code");
    assert!((support.center().y - website.center().y).abs() < 2.0 && support.top() > open.bottom(), "one footer row");
    assert!(support.right() > website.right() && support.right() <= close.right() + 8.0, "Support at the right");
    dialog.get_by_label("Manage").click();
    h.run_steps(6);
    let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
    // As buttons among the tab's Actions, not the header's pin and ⋯ (Manage tab rebuild, 05/12).
    dialog.get_by_role_and_label(egui::accesskit::Role::Button, "Pin to top");
    dialog.get_by_role_and_label(egui::accesskit::Role::Button, "Hide App");
    // A pinned version says what that means, and Release history opens the notes.
    assert!(h.query_by_label_contains("keeps it pinned").is_none());
    h.state_mut()
        .as_mut()
        .unwrap()
        .settings
        .versions
        .insert("photocraft".into(), artcraft_launcher_core::protocol::VersionTrack::Pinned("0.4.0".into()));
    h.get_by_label("Overview").click();
    h.run_steps(6);
    h.get_by_label("Installing 0.4.0 keeps it pinned.");
    h.get_by_label("Files saved by a newer version may not open in an older one.");
    h.get_by_label("Release history").click();
    h.run_steps(4);
    assert!(h.query_by_label("Installing 0.4.0 keeps it pinned.").is_none(), "the notes tab is showing");
}

#[test]
/// On the wide details page "Choose version" is one row like the facts above it: the label at the
/// left, a dropdown only as wide as its version at the right (Jeremy's mockup, 03/12).
fn the_details_version_dropdown_is_compact_and_beside_its_label() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1600.0, 1000.0));
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(30);
    snapshot(&mut h, "details-wide");
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Choose version").scroll_to_me();
    h.run_steps(4);
    let combo = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Choose version").rect();
    let label = h.get_by_role_and_label(egui::accesskit::Role::Label, "Choose version").rect();
    let release = h.get_by_role_and_label(egui::accesskit::Role::Label, "Release").rect();
    assert!((combo.center().y - label.center().y).abs() < 4.0, "one row: {combo:?} vs {label:?}");
    assert!(combo.left() > label.right() + 40.0, "the dropdown sits at the right: {combo:?} vs {label:?}");
    assert!(combo.width() < (combo.right() - release.left()) / 2.0, "the dropdown is compact, not column-wide: {combo:?}");
}

#[test]
fn scrolling_the_details_page_folds_its_header_into_a_bar_and_back() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(30);
    let headline = "The image editor you already know how to use";
    let frame = details_frame(&h);
    let close = h.get_by_label("Close (Esc)").rect();
    // The grid card behind the page carries the same line, so count against the open page.
    let open = h.query_all_by_label_contains(headline).count();
    assert!(open > 0, "the full header shows at the top");

    // Over the header: lower down, the pictures' own sideways strip would take the wheel.
    let over_header = egui::pos2(frame.center().x, frame.top() + 60.0);
    turn_wheel_at(&mut h, over_header, 10.0);
    h.run_steps(60);
    assert_eq!(h.query_all_by_label_contains(headline).count(), open - 1, "scrolled, the header folds to the bar");
    let folded = h.get_by_label("Close (Esc)").rect();
    assert!(frame.contains_rect(folded) && folded.top() - frame.top() < 40.0, "the bar stays at the card's top: {folded:?} in {frame:?}");
    assert!(folded.top() <= close.top(), "{folded:?} vs {close:?}");

    turn_wheel_at(&mut h, over_header, -10.0);
    h.run_steps(60);
    assert_eq!(h.query_all_by_label_contains(headline).count(), open, "back at the top, the full header returns");
}

#[test]
fn the_compact_details_bar_keeps_primary_actions_while_scrolled() {
    for installed in [true, false] {
        let mut ev = events();
        if !installed {
            ev.push(Event::Detected { app: "photocraft".into(), installed: None });
        }
        let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
        h.set_size(egui::vec2(1180.0, 1200.0));
        h.run_steps(8);
        // Without an installed copy, PhotoCraft moves down the catalog's Installed sort.
        h.get_by_label("PhotoCraft details").scroll_to_me();
        h.run_steps(8);
        h.get_by_label("PhotoCraft details").click();
        h.run_steps(30);
        let frame = details_frame(&h);
        turn_wheel_at(&mut h, egui::pos2(frame.center().x, frame.top() + 60.0), 10.0);
        h.run_steps(60);
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
        let close = dialog.get_by_role_and_label(egui::accesskit::Role::Button, "Close (Esc)").rect();
        assert!(close.top() - frame.top() < 40.0, "the bar has folded");
        let labels = if installed { "Update to 0.5.0" } else { "Install" };
        let primary = dialog.get_by_role_and_label(egui::accesskit::Role::Button, labels).rect();
        assert!(primary.top() >= close.bottom() && primary.bottom() <= frame.top() + 112.0, "primary action fits in folded bar: {primary:?}");
        if installed {
            let open = dialog.get_by(|n| n.role() == egui::accesskit::Role::Button && n.label().is_some_and(|l| l.starts_with("Open"))).rect();
            assert!(open.top() >= close.bottom() && open.bottom() <= frame.top() + 112.0, "Open fits in folded bar: {open:?}");
        }
    }
}

#[test]
fn the_details_header_paints_only_one_primary_action_throughout_the_fold() {
    check_folding_action("PhotoCraft", "Update to 0.5.0");
    check_folding_action("VectorCraft", "Install");
}

fn check_folding_action(app: &str, action: &str) {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1600.0, 1000.0));
    h.run_steps(8);
    let card = format!("{app} details");
    h.get_by_label(&card).scroll_to_me();
    h.run_steps(8);
    h.get_by_label(&card).click();
    h.run_steps(30);
    let frame = details_frame(&h);
    let over_header = egui::pos2(frame.center().x, frame.top() + 60.0);
    h.hover_at(over_header);
    h.run_steps(2);
    let title = format!("App details: {app}");
    let header_layout = |h: &Harness<'static, Option<LauncherUi>>| {
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, &title);
        let active: Vec<_> =
            dialog.query_all_by_role_and_label(egui::accesskit::Role::Button, action).filter(|node| !node.accesskit_node().is_disabled()).collect();
        assert_eq!(active.len(), 1, "one actionable {action} while the header folds");
        // A disabled, accessibility-hidden duplicate can still be painted over the active one.
        // Only count labels clipped to the header, excluding the grid behind the dialog.
        let header = frame.with_max_y(dialog.get_by_label("Overview").rect().top());
        let painted = h.output().shapes.iter().filter(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(text)
                if text.galley.text() == action && header.contains_rect(clipped.clip_rect)
                    && clipped.clip_rect.intersects(text.visual_bounding_rect()))
        });
        assert_eq!(painted.count(), 1, "only one {action} painted in the {app} header");
        let name = dialog.get_by_role_and_label(egui::accesskit::Role::Label, app).rect();
        let button = active[0].rect();
        let close = dialog.get_by_label("Close (Esc)").rect();
        assert!(header.contains_rect(name) && header.contains_rect(button) && header.contains_rect(close));
        assert!(name.right() < button.left() && button.right() < close.left());
        (name, button.center().y)
    };
    let (expanded, at_rest) = header_layout(&h);
    let mut previous = 0.0;
    let mut scroll_to = |scrolled: f32| {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, previous - scrolled),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(60);
        let direction = if scrolled > previous { "down" } else { "up" };
        snapshot(&mut h, &format!("details-{app}-{direction}-{scrolled}"));
        previous = scrolled;
        header_layout(&h)
    };
    let early = scroll_to(12.0);
    let before = scroll_to(24.0);
    let after = scroll_to(26.0);
    let late = scroll_to(36.0);
    let (compact, pinned) = scroll_to(48.0);
    // A small wheel movement across the old swap must only move the name partway.
    assert!(expanded.left() > before.0.left() && before.0.left() > after.0.left() && after.0.left() > compact.left());
    assert!(expanded.height() > before.0.height() && after.0.height() > compact.height());
    assert!(before.0.left() - after.0.left() < (expanded.left() - compact.left()) / 4.0);
    assert!((before.1 - (at_rest - 24.0)).abs() < 2.0, "button follows the page until pinned");
    assert!((late.1 - pinned).abs() < 2.0 && (after.1 - pinned).abs() < 2.0, "button stays pinned");
    for (offset, (expected, row)) in [(36.0, late), (26.0, after), (24.0, before), (12.0, early), (0.0, (expanded, at_rest))] {
        let (name, y) = scroll_to(offset);
        assert!(
            (name.min - expected.min).length() < 2.0 && (name.height() - expected.height()).abs() < 2.0 && (row - y).abs() < 2.0,
            "reversing the scroll must retrace the same layout at {offset}"
        );
    }
}

fn wide_download(total: u64) -> Harness<'static, Option<LauncherUi>> {
    wide_transfer(Event::Progress { app: "photocraft".into(), phase: JobPhase::Downloading { done: 1 << 20, total } })
}

fn wide_transfer(event: Event) -> Harness<'static, Option<LauncherUi>> {
    let mut events = events();
    // A resumed download can still have a saved fraction while waiting for its turn.
    if matches!(event, Event::Progress { phase: JobPhase::Queued, .. }) {
        events.push(Event::Paused { app: "photocraft".into(), download: Some(PausedDownload { done: 1 << 20, total: 4 << 20 }) });
    }
    events.push(event);
    let (mut h, _) = harness_with(events, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.set_size(egui::vec2(1600.0, 1000.0));
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(30);
    h
}

#[test]
fn wide_download_exposes_the_amount_before_scrolling() {
    let h = wide_download(4 << 20);
    let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
    dialog.get_by_role_and_label(egui::accesskit::Role::ProgressIndicator, "1 MB of 4 MB downloaded");
}

fn progress_rects(h: &Harness<'_, Option<LauncherUi>>, caption: &str) -> Vec<egui::Rect> {
    let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
    let line = dialog.get_by_label(caption).rect();
    h.output()
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.rect.top() > line.bottom() && r.rect.top() < line.bottom() + 12.0 && r.rect.height() == 3.0 => Some(r.rect),
            _ => None,
        })
        .collect::<Vec<_>>()
}

#[test]
fn wide_active_jobs_without_totals_animate() {
    for (phase, caption) in [
        (JobPhase::Queued, "Waiting for another download…"),
        (JobPhase::Installing, "Installing…"),
        (JobPhase::Verifying, "Verifying checksum…"),
        (JobPhase::Removing, "Removing…"),
        (JobPhase::Moving, "Moving…"),
        (JobPhase::Waiting, "Waiting for another app…"),
        (JobPhase::Reconnecting { done: 1 << 20, total: 0 }, "Reconnecting…"),
    ] {
        let mut h = wide_transfer(Event::Progress { app: "photocraft".into(), phase });
        let first = progress_rects(&h, caption);
        h.run_steps(4);
        assert_ne!(first, progress_rects(&h, caption), "{phase:?}");
    }
}

#[test]
fn wide_paused_downloads_stay_still() {
    for (total, caption, parts) in [(0, "1 MB downloaded", 1), (4 << 20, "1 MB of 4 MB downloaded", 2)] {
        let mut h = wide_transfer(Event::Paused { app: "photocraft".into(), download: Some(PausedDownload { done: 1 << 20, total }) });
        let first = progress_rects(&h, caption);
        assert_eq!(first.len(), parts);
        h.run_steps(4);
        assert_eq!(first, progress_rects(&h, caption));
    }
}

#[test]
fn wide_download_without_a_total_moves_the_segment() {
    let mut h = wide_download(0);
    let segment = |h: &Harness<'_, Option<LauncherUi>>| progress_rects(h, "Downloading PhotoCraft 0.5.0");
    let first = segment(&h);
    h.run_steps(4);
    assert_ne!(first, segment(&h), "the segment moves along the track");
    let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
    dialog.get_by_role_and_label(egui::accesskit::Role::ProgressIndicator, "1 MB downloaded");
}

/// Opens PhotoCraft's details on a wide window and scrolls until the header folds to its bar.
fn fold_wide_details(mut h: Harness<'static, Option<LauncherUi>>) -> (Harness<'static, Option<LauncherUi>>, egui::Rect) {
    h.set_size(egui::vec2(1600.0, 1000.0));
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(30);
    let frame = details_frame(&h);
    turn_wheel_at(&mut h, egui::pos2(frame.center().x, frame.top() + 60.0), 10.0);
    h.run_steps(60);
    let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
    assert_eq!(dialog.query_all_by_label_contains("The image editor you already know how to use").count(), 0, "the header has folded");
    (h, frame)
}

#[test]
/// Folded, the wide card's header is Jeremy's one-row bar (03/12): the wordmark at the left, plain
/// Open and Update then the close at the right, and no arrows, pin or ⋯; a download swaps the
/// buttons for Cancel, Open and Pause and adds its line under the row.
fn the_wide_details_bar_folds_to_one_row_of_plain_buttons() {
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        let (h, _) = harness(ViewMode::Grid, theme, true);
        let (mut h, frame) = fold_wide_details(h);
        snapshot(&mut h, &format!("details-wide-folded-{theme:?}"));
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
        let close = dialog.get_by_label("Close (Esc)").rect();
        assert!(close.top() - frame.top() < 40.0, "{theme:?}: the bar is at the card's top");
        let open = dialog.get_by(|n| n.role() == egui::accesskit::Role::Button && n.label().is_some_and(|l| l.starts_with("Open"))).rect();
        let update = dialog.get_by_role_and_label(egui::accesskit::Role::Button, "Update to 0.5.0").rect();
        for (name, r) in [("Open", open), ("Update", update)] {
            assert!((r.center().y - close.center().y).abs() < 2.0, "{theme:?}: {name} shares the close's row: {r:?} vs {close:?}");
        }
        assert!(open.right() < update.left() && update.right() < close.left(), "{theme:?}: Open, Update, then close");
        for gone in ["Next app", "Previous app", "Pin PhotoCraft to top", "More actions for PhotoCraft"] {
            assert!(dialog.query_by_label(gone).is_none(), "{theme:?}: no {gone} in the bar");
        }
        let mark = dialog.get_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft").rect();
        assert!(mark.right() < open.left() && (mark.center().y - close.center().y).abs() < 4.0, "{theme:?}: the wordmark leads the row");
        dialog.get_by_role_and_label(egui::accesskit::Role::Button, "App website");
    }

    let mut events = events();
    events.push(Event::Progress { app: "photocraft".into(), phase: JobPhase::Downloading { done: 40 << 20, total: 100 << 20 } });
    let (h, sent) = harness_with(events, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    let (mut h, _) = fold_wide_details(h);
    snapshot(&mut h, "details-wide-folded-download");
    let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
    let close = dialog.get_by_label("Close (Esc)").rect();
    let row: Vec<egui::Rect> =
        ["Cancel", "Open", "Pause"].iter().map(|l| dialog.get_by_role_and_label(egui::accesskit::Role::Button, l).rect()).collect();
    assert!(row.windows(2).all(|w| w[0].right() < w[1].left()) && row[2].right() < close.left(), "Cancel, Open, Pause, close: {row:?}");
    assert!(row.iter().all(|r| (r.center().y - close.center().y).abs() < 2.0), "one row");
    let line = dialog.get_by_label("Downloading PhotoCraft 0.5.0").rect();
    assert!(line.top() > close.bottom(), "the download's line sits under the row");
    assert!(dialog.query_by_label("Update to 0.5.0").is_none());
    dialog.get_by_role_and_label(egui::accesskit::Role::Button, "Pause").click();
    h.run_steps(2);
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::Pause { app } if app == "photocraft")), "Pause pauses the download");
}

/// The first tile of PhotoCraft's Gallery tab, by its accessible name.
const LEAD_PICTURE: &str = "Enlarge picture: Curves and type layers";

/// Shows the open details card's Gallery tab, where the app's pictures are.
fn open_gallery(h: &mut Harness<'static, Option<LauncherUi>>) {
    h.get_by_label("Gallery").click();
    h.run_steps(4);
}

fn fetches(sent: &Rc<RefCell<Vec<Command>>>, app: &str) -> usize {
    sent.borrow().iter().filter(|c| matches!(c, Command::FetchScreenshots { app: a } if a == app)).count()
}

/// The label of the node that has the keyboard focus, or "" when it has none.
fn focused_label(h: &Harness<'static, Option<LauncherUi>>) -> String {
    let focused = h.root().query_all(egui_kittest::kittest::by()).find(|n| n.accesskit_node().is_focused());
    focused.map_or(String::new(), |n| n.accesskit_node().label().unwrap_or_default().to_string())
}

/// Enlarged from the keyboard, the picture takes the focus like a dialog, Tab never stops on its
/// unnamed backdrop, and Esc gives the focus back to the tile that opened it (#1978).
#[test]
fn the_enlarged_picture_takes_the_focus_and_gives_it_back() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    open_gallery(&mut h);
    h.get_by_label(LEAD_PICTURE).focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Enlarge picture: PhotoCraft");
    assert_eq!(focused_label(&h), "Close (Esc)", "opening the picture moves the focus into it");
    // With the focus there, → still flips the picture and leaves the focus where it is.
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(3);
    h.get_by_label_contains("Levels with a live histogram · 2/4");
    assert_eq!(focused_label(&h), "Close (Esc)", "the arrows flip pictures, not the focus");
    // Back through the picture's controls and past them: every stop is a named control.
    for _ in 0..3 {
        h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Tab);
        h.run_steps(2);
        assert!(!focused_label(&h).is_empty(), "Tab stopped on a control with no name");
    }
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Enlarge picture: PhotoCraft").is_none());
    assert_eq!(focused_label(&h), LEAD_PICTURE, "closing gives the focus back to the tile that opened it");
}

#[test]
fn opening_a_page_asks_for_its_pictures_once_and_only_while_it_lacks_some() {
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    assert_eq!(fetches(&sent, "photocraft"), 0, "nothing is fetched before a page is opened");
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    open_gallery(&mut h);
    assert_eq!(fetches(&sent, "photocraft"), 1);
    h.get_by_label(LEAD_PICTURE);
    // Closed and opened again: the pictures are in hand, so nothing is asked.
    h.key_press(egui::Key::Escape);
    h.run_steps(10);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    open_gallery(&mut h);
    assert_eq!(fetches(&sent, "photocraft"), 1);
    h.get_by_label(LEAD_PICTURE);
    // Another page asks for its own, and a page without pictures asks for nothing.
    h.key_press(egui::Key::Escape);
    h.run_steps(10);
    h.get_by_label("VectorCraft details").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("VectorCraft details").click();
    h.run_steps(10);
    assert_eq!(fetches(&sent, "vectorcraft"), 1);
    h.key_press(egui::Key::Escape);
    h.run_steps(10);
    h.get_by_label("PdfCraft details").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("PdfCraft details").click();
    h.run_steps(10);
    assert_eq!(fetches(&sent, "pdfcraft"), 0);
}

#[test]
fn a_frame_stands_in_for_the_pictures_until_they_arrive() {
    let pictures = Rc::new(Cell::new(Pictures::Silent));
    let (mut h, sent) = harness_pictures(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, pictures.clone());
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    // The rest of the page is there while the pictures are on their way.
    h.get_all_by_label_contains("The image editor you already know how to use").last().unwrap();
    open_gallery(&mut h);
    snapshot(&mut h, "details-loading-dark");
    h.get_by_label("Loading pictures…");
    assert!(h.query_by_label(LEAD_PICTURE).is_none(), "there is nothing to enlarge yet");
    // Asking again meanwhile is not done: the answer is on its way.
    assert_eq!(fetches(&sent, "photocraft"), 1);
    pictures.set(Pictures::Online);
    h.run_steps(6);
    assert!(h.query_by_label("Loading pictures…").is_none());
    h.get_by_label(LEAD_PICTURE);
}

#[test]
fn offline_the_frame_says_so_and_opening_the_page_again_retries() {
    let pictures = Rc::new(Cell::new(Pictures::Offline));
    let (mut h, sent) = harness_pictures(events(), ViewMode::Grid, egui::Theme::Light, true, 1.0, pictures.clone());
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    h.get_all_by_label_contains("The image editor you already know how to use").last().unwrap();
    open_gallery(&mut h);
    snapshot(&mut h, "details-offline-light");
    h.get_by_label("Pictures couldn't be loaded. Reopen this page to try again.");
    assert!(h.query_by_label("Loading pictures…").is_none());
    assert!(h.query_by_label(LEAD_PICTURE).is_none());
    // Back online: the page is closed and opened again, which asks again.
    pictures.set(Pictures::Online);
    h.key_press(egui::Key::Escape);
    h.run_steps(10);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    h.get_all_by_label_contains("The image editor you already know how to use").last().unwrap();
    open_gallery(&mut h);
    assert_eq!(fetches(&sent, "photocraft"), 2);
    h.get_by_label(LEAD_PICTURE);
    assert!(h.query_by_label("Pictures couldn't be loaded. Reopen this page to try again.").is_none());
}

#[test]
fn the_enlarged_view_shows_a_frame_for_a_picture_still_missing() {
    let pictures = Rc::new(Cell::new(Pictures::SecondFails));
    let (mut h, _sent) = harness_pictures(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, pictures);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    open_gallery(&mut h);
    h.get_by_label(LEAD_PICTURE).click();
    h.run_steps(3);
    // The second picture is missing: flipping to it keeps the view open, with a frame; the others still show.
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(3);
    // Only the enlarged view says so: in the Gallery behind, a small tile has no room for the words.
    assert_eq!(h.query_all_by_label("Pictures couldn't be loaded. Reopen this page to try again.").count(), 1);
    assert_eq!(h.query_all_by_label("Close (Esc)").count(), 2, "the enlarged view is still open");
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(3);
    assert!(h.query_by_label("Pictures couldn't be loaded. Reopen this page to try again.").is_none(), "the third picture is fine");
}

#[test]
fn a_page_without_pictures_has_no_gallery() {
    let (mut h, _sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    // PdfCraft's screenshots still show its old name (PrintCraft), so its page has none for now.
    h.get_by_label("PdfCraft details").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("PdfCraft details").click();
    h.run_steps(10);
    snapshot(&mut h, "details-no-pictures-dark");
    h.get_all_by_label_contains("The open-source PDF workbench.").last().unwrap();
    h.get_by_label_contains("Search as you type");
    assert!(h.query_by_label("Gallery").is_none(), "no pictures, so no Gallery tab");
    assert!(h.query_by_label("Next picture (→)").is_none());
}

#[test]
fn release_fact_cards_align_and_platform_names_appear_above_icons() {
    use egui::{Shape, accesskit::Role};

    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    h.get_by_label("PdfCraft details").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("PdfCraft details").click();
    h.run_steps(10);

    let card_for = |label| {
        let label = h.get_by_label(label).rect();
        h.output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Rect(shape) if !shape.stroke.is_empty() && shape.rect.contains_rect(label) => Some(shape.rect),
                _ => None,
            })
            .min_by(|a, b| a.area().total_cmp(&b.area()))
            .expect("the fact has an outline")
    };
    let download = card_for("Download");
    let platforms = card_for("Platforms");
    assert!(!download.intersects(platforms), "each fact has its own card");
    assert!((download.width() - platforms.width()).abs() < 1.0, "the two cards use equal column widths");
    assert!((download.bottom() - platforms.bottom()).abs() < 1.0, "the two cards align at the bottom");

    let icon = h.get_by_role_and_label(Role::Image, "Windows").rect();
    h.hover_at(icon.center());
    h.run_steps(40);
    let tooltip = h.get_by_role_and_label(Role::Label, "Windows").rect();
    assert!(tooltip.bottom() < icon.top(), "the platform name appears above the icon");
    h.check_accessibility();
    snapshot(&mut h, "release-platform-tooltip-dark");
}

#[test]
fn release_fact_cards_fill_the_row_even_without_a_release_date() {
    let mut events = events();
    for event in &mut events {
        if let Event::Latest { app, latest: LatestRelease::Found(release), .. } = event
            && app == "photocraft"
        {
            release.published_at = None;
        }
    }
    let (mut h, _) = harness_with(events, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    h.get_by_label("Latest release").scroll_to_me();
    h.run_steps(5);
    h.check_accessibility();
    snapshot(&mut h, "release-without-date");

    assert!(h.query_by_label("Released").is_none());
    let card_for = |label| {
        let label = h.get_by_label(label).rect();
        h.output()
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(shape) if !shape.stroke.is_empty() && shape.rect.contains_rect(label) => Some(shape.rect),
                _ => None,
            })
            .min_by(|a, b| a.area().total_cmp(&b.area()))
            .expect("the fact has an outline")
    };
    // The facts share a column beside the story, two to a row; with no date there are three, and
    // the odd one takes its whole row instead of leaving half of it empty.
    let [version, download, platforms] = ["Version", "Download", "Platforms"].map(card_for);
    assert!(version.right() < download.left(), "two facts to a row: {version:?} {download:?}");
    assert!((version.width() - download.width()).abs() < 1.0 && (version.bottom() - download.bottom()).abs() < 1.0);
    assert!(platforms.top() >= version.bottom(), "the third fact starts a new row: {platforms:?}");
    assert!(
        (platforms.left() - version.left()).abs() < 1.0 && (platforms.right() - download.right()).abs() < 1.0,
        "the release facts should fill their row: {platforms:?} under {version:?} {download:?}"
    );
}

#[test]
/// Enlarge adds a second, keyboard-navigable view over the drawer; Esc closes the enlarged
/// picture before the drawer.
fn the_lead_picture_can_be_enlarged() {
    let (mut h, _sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    open_gallery(&mut h);
    // The drawer has one "Close (Esc)"; the enlarged view adds its own.
    assert_eq!(h.query_all_by_label("Close (Esc)").count(), 1);
    h.get_by_label(LEAD_PICTURE).click();
    h.run_steps(4);
    h.check_accessibility();
    snapshot(&mut h, "details-zoom-dark");
    assert_eq!(h.query_all_by_label("Close (Esc)").count(), 2);
    // The keyboard flips through the pictures there too.
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(3);
    h.get_by_label_contains("Levels with a live histogram · 2/4");
    // Esc closes the enlarged picture first, and the drawer only the second time.
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Close (Esc)").count(), 1);
    h.get_by_label(LEAD_PICTURE);
    h.key_press(egui::Key::Escape);
    h.run_steps(10);
    // The long headline belongs to the details sheet.
    assert_eq!(h.query_all_by_label_contains("The image editor you already know").count(), 0);
    h.get_by_label("PhotoCraft details");
}

/// Every page, whatever it holds: no pictures (PdfCraft), one (DesignCraft) or several. The arrow keys are
/// pressed more often than there are pictures, both ways, to wrap around the list and to do nothing on a
/// page that has one or none; the enlarged view is opened wherever there is a picture to enlarge.
#[test]
fn every_page_opens_and_pages_through_its_pictures() {
    let mut ev = events();
    // `events()` gives SoundCraft `LatestRelease::None`, which hides it from Stable as
    // nightly-only; give it a stable release here so every details page is reachable.
    ev.push(Event::Latest {
        app: "soundcraft".into(),
        latest: LatestRelease::Found(release("soundcraft", "0.2.0", NOW - 86_400)),
        from: Origin::ArtCraftApi,
    });
    let (mut h, _sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    // Tall enough to show all cards at once.
    h.set_size(egui::vec2(1180.0, 3000.0));
    h.run_steps(8);
    for d in &artcraft_launcher_core::details::DETAILS {
        let name = SUITE.iter().find(|a| a.id == d.id).map(|a| a.name).unwrap_or(d.id);
        h.get_by_label(&format!("{name} details")).scroll_to_me();
        h.run_steps(3);
        h.get_by_label(&format!("{name} details")).click();
        h.run_steps(8);
        h.get_all_by_label_contains(d.headline).last().unwrap();
        let presses = d.shots.len() + 2;
        for key in [egui::Key::ArrowRight, egui::Key::ArrowLeft] {
            for _ in 0..presses {
                h.key_press(key);
                h.run_steps(1);
            }
        }
        // The page has a Gallery tab exactly when it has a picture, and its first tile enlarges.
        assert_eq!(h.query_by_label("Gallery").is_some(), !d.shots.is_empty(), "{}", d.id);
        if !d.shots.is_empty() {
            open_gallery(&mut h);
            h.get_by_label(&format!("Enlarge picture: {}", d.shots[0].caption)).click();
            h.run_steps(3);
            for key in [egui::Key::ArrowRight, egui::Key::ArrowLeft] {
                for _ in 0..presses {
                    h.key_press(key);
                    h.run_steps(1);
                }
            }
            // A full lap in each direction brings it back to the first picture. Its caption is in the
            // enlarged view, and has a counter only when there are several pictures.
            let first = &d.shots[0];
            let caption = if d.shots.len() > 1 { format!("{} · 1/{}", first.caption, d.shots.len()) } else { first.caption.to_string() };
            assert!(h.query_all_by_label_contains(&caption).count() >= 1, "{}: {caption}", d.id);
            h.key_press(egui::Key::Escape);
            h.run_steps(3);
        }
        h.key_press(egui::Key::Escape);
        h.run_steps(10);
        // The card keeps its own copy of the line; the page's is gone.
        assert!(h.query_all_by_label_contains(d.headline).count() <= 1, "{} did not close", d.id);
    }
}

/// The drawer and the enlarged picture at sizes far below what the desktop window allows (its minimum is
/// 720 x 500, but the web build has no such floor) and far above, resized while they are open.
#[test]
fn the_drawer_and_the_enlarged_picture_survive_any_window_size() {
    let (mut h, _sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(10);
    let sizes = [(1180.0, 900.0), (720.0, 500.0), (480.0, 320.0), (320.0, 200.0), (120.0, 90.0), (40.0, 30.0), (4000.0, 2400.0)];
    for zoom in [false, true] {
        if zoom {
            open_gallery(&mut h);
            h.get_by_label(LEAD_PICTURE).click();
            h.run_steps(3);
        }
        for (w, ht) in sizes {
            h.set_size(egui::vec2(w, ht));
            h.run_steps(3);
        }
        // Back to a normal size, still working.
        h.set_size(egui::vec2(1180.0, 900.0));
        h.run_steps(4);
        if zoom {
            h.key_press(egui::Key::Escape);
            h.run_steps(3);
        }
        h.get_all_by_label_contains("The image editor you already know how to use").last().unwrap();
    }
}

#[test]
/// At 720–1180 px the rate-limit notice stays readable and clear of the footer's checked time
/// and eight right-side links.
fn the_rate_limit_notice_never_runs_under_the_footer_links() {
    for width in [720.0, 960.0, 1180.0] {
        let mut evs = events();
        evs.push(Event::CheckFinished { at: NOW - 180, source: Source::GitHubApi, rate_limited_until: Some(NOW + 1800) });
        let mut backend = Some(Fake {
            events: evs,
            sent: Rc::new(RefCell::new(Vec::new())),
            manage: true,
            pictures: Rc::default(),
            asked: Vec::new(),
            downloads: Default::default(),
            clock: Rc::new(Cell::new(NOW)),
        });
        let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(width, 900.0)).build_ui_state(
            move |ui, state: &mut Option<LauncherUi>| {
                if state.is_none()
                    && let Some(b) = backend.take()
                {
                    *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { notify: false, ..Settings::default() }));
                }
                if let Some(l) = state.as_mut() {
                    l.logic(&ui.ctx().clone(), &mut NoHost);
                    l.ui(ui, &mut NoHost);
                }
            },
            None,
        );
        h.run_steps(6);
        snapshot(&mut h, &format!("footer-rate-limited-{width}"));
        // Full or short, the notice says when GitHub can be asked again.
        let notice = h.get_by_label_contains("check at").rect();
        let checked = h.get_by_label_contains("Checked ").rect();
        // Cut short in a narrow window, but enough of it left to read.
        assert!(notice.width() >= 120.0 && notice.right() <= width, "{width}: notice {notice:?}");
        // Everything on the footer's right: the website, GitHub and Discord icons and the social icons.
        let mut right = Vec::new();
        for label in ["Website", "GitHub", "Discord", "X", "YouTube", "TikTok", "Instagram", "LinkedIn"] {
            // Centred on the notice's line: a card's "GitHub" link scrolled near the footer is not on it.
            right.extend(h.query_all_by_label(label).map(|n| n.rect()).filter(|r| (r.center().y - notice.center().y).abs() < 4.0));
        }
        assert_eq!(right.len(), 8, "{width}: {right:?}");
        assert!(h.query_by_label_contains("Installing for").is_none(), "{width}: the footer no longer names the platform");
        for r in right {
            assert!(!r.intersects(notice), "{width}: notice {notice:?} overlaps {r:?}");
            assert!(!r.intersects(checked), "{width}: check time {checked:?} overlaps {r:?}");
        }
    }
}

#[test]
/// From 880 px refresh, search, sort and view share one unclipped toolbar row without overlaps;
/// narrower, beside the page toggle, the sort picker moves to a second row under them.
fn toolbar_keeps_navigation_refresh_search_and_view_on_one_unclipped_row() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    for width in [720.0, 800.0, 880.0, 1180.0] {
        h.set_size(egui::vec2(width, 900.0));
        h.run_steps(6);
        let refresh = h.get_by_label("Check for updates").rect();
        let search = h.query_all_by_role(egui::accesskit::Role::TextInput).next().unwrap().rect();
        let view = h.get_by_label("View").rect();
        let sort = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort").rect();
        assert!(refresh.top() >= 62.0, "{width}: refresh belongs below the 62px header: {refresh:?}");
        assert!((refresh.center().y - view.center().y).abs() < 2.0, "{width}: refresh and view must share the toolbar row");
        assert!(refresh.right() <= view.left() + 1.0, "{width}: refresh overlaps view: {refresh:?}, {view:?}");
        assert!(
            search.bottom() <= 62.5 || (search.top() >= 62.0 && search.bottom() <= refresh.top() + 1.0),
            "{width}: search sits cleanly in header or above toolbar: {search:?}, {refresh:?}"
        );
        assert!(!search.intersects(refresh) && !search.intersects(view), "{width}: search overlaps toolbar controls");
        assert!(sort.top() >= refresh.bottom(), "{width}: sort stays on its own row below the toolbar: {sort:?}, {refresh:?}");
        for (label, rect) in [("refresh", refresh), ("search", search), ("sort", sort), ("view", view)] {
            assert!(rect.left() >= 0.0 && rect.right() <= width, "{width}: {label} is outside the window: {rect:?}");
        }
        h.check_accessibility();
    }
}

#[test]
fn the_toolbar_has_no_filter_dropdown() {
    use artcraft_launcher_ui_egui::settings::Filter;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    for label in ["All 13", "Installed 4", "Updates 2", "Not installed 9"] {
        assert!(h.query_by_value(label).is_none() && h.query_by_label(label).is_none(), "{label}");
    }
    // Only the sort dropdown is left.
    assert_eq!(h.query_all_by_role(egui::accesskit::Role::ComboBox).count(), 1);
    assert_eq!(h.state().as_ref().unwrap().settings.filter, Filter::All);
}

#[test]
fn saved_filters_are_migrated_on_ui_construction() {
    use artcraft_launcher_ui_egui::settings::Filter;

    for (saved, expected) in [
        (r#"{"filter":"All"}"#, Filter::All),
        (r#"{"filter":"Installed"}"#, Filter::All),
        (r#"{"filter":"Updates"}"#, Filter::All),
        (r#"{"filter":"NotInstalled"}"#, Filter::All),
        (r#"{"filter":"Hidden"}"#, Filter::Hidden),
    ] {
        let mut settings: Settings = serde_json::from_str(saved).unwrap();
        settings.language = "en".into(); // Avoid the global system-locale probe in parallel tests.
        settings.last_check = Some(NOW);
        let backend = Fake {
            events: Vec::new(),
            sent: Rc::default(),
            manage: true,
            pictures: Rc::default(),
            asked: Vec::new(),
            downloads: Default::default(),
            clock: Rc::new(Cell::new(NOW)),
        };
        let ui = LauncherUi::new(&egui::Context::default(), Box::new(backend), settings);
        assert_eq!(ui.settings.filter, expected, "{saved}");
        assert_eq!(ui.settings.last_check, Some(NOW));
    }
}

/// Checks that, at one window width, every header control stays inside the window and clear of
/// the brand text, that a custom title bar's buttons are there and inside, and snapshots the
/// three widths that matter visually.
fn assert_header_at_width(h: &mut Harness<'_, Option<LauncherUi>>, bar: artcraft_launcher_ui_egui::TitleBar, theme: egui::Theme, width: f32) {
    let brand = h
        .get_all_by_role_and_label(egui::accesskit::Role::Button, "ArtCraft")
        .find(|n| n.rect().top() <= 20.0)
        .expect("header ArtCraft home button")
        .rect();
    assert!((brand.height() - 62.0).abs() <= 1.0, "{bar:?} {width}: brand height {brand:?}");
    let header_bottom = brand.bottom();
    let header_items = ["Apps", "Fonts", "Extensions", "Settings"];
    let mut prev_right = brand.right();
    for label in header_items {
        let rect = h.get_by_label(label).rect();
        assert!(rect.left() >= 0.0 && rect.right() <= width + 0.5, "{bar:?} {width}: {label} {rect:?}");
        assert!(rect.bottom() <= header_bottom + 0.5, "{bar:?} {width}: {label} belongs in 62px header: {rect:?}");
        assert!(rect.left() >= prev_right - 0.5, "{bar:?} {width}: {label} {rect:?} overlaps previous item at {prev_right}");
        prev_right = rect.right();
    }
    for label in ["View", "Check for updates"] {
        let rect = h.get_by_label(label).rect();
        assert!(rect.left() >= 0.0 && rect.right() <= width + 0.5, "{bar:?} {width}: {label} {rect:?}");
        assert!(rect.top() >= header_bottom, "{bar:?} {width}: {label} belongs below header: {rect:?}");
    }
    if bar == artcraft_launcher_ui_egui::TitleBar::Custom {
        for label in ["Minimize", "Maximize", "Close"] {
            let rect = h.get_by_label(label).rect();
            assert!(rect.left() >= 0.0 && rect.right() <= width + 0.5, "{width}: {label} {rect:?}");
        }
    }
    if [720.0, 800.0, 1180.0].contains(&width) {
        snapshot(h, &format!("header-{theme:?}-{bar:?}-{width}"));
    }
}

/// macOS keeps its own traffic lights at the header's left. A header that also drew ours, or
/// started the logo under them, would show two sets of controls.
#[test]
fn mac_header_draws_no_window_buttons_and_starts_clear_of_the_traffic_lights() {
    use artcraft_launcher_ui_egui::TitleBar;
    let brand_left = |bar| {
        let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, bar);
        let mut lefts = Vec::new();
        for width in [720.0, 1000.0, 1280.0, 1600.0] {
            h.set_size(egui::vec2(width, 900.0));
            h.run_steps(6);
            for label in ["Minimize", "Maximize", "Close"] {
                let drawn = h.query_by_role_and_label(egui::accesskit::Role::Button, label).is_some();
                assert_eq!(drawn, bar == TitleBar::Custom, "{bar:?} at {width}: {label}");
            }
            // "ArtCraft" also names an origin tab under the header: the logo is the one at the top.
            let logo = h.get_all_by_label("ArtCraft").map(|node| node.rect()).min_by(|a, b| a.top().total_cmp(&b.top()));
            lefts.push(logo.map_or(f32::NAN, |rect| rect.left()));
        }
        lefts
    };
    let (mac, custom) = (brand_left(TitleBar::MacOs), brand_left(TitleBar::Custom));
    // The three lights end about 60 points from the window's left edge.
    for (mac, custom) in mac.iter().zip(&custom) {
        assert!(*mac >= 60.0 && mac > custom, "the logo cell starts at {mac} on macOS, {custom} elsewhere");
    }
}

#[test]
fn mac_header_leaves_a_gutter_after_settings() {
    let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, artcraft_launcher_ui_egui::TitleBar::MacOs);
    for width in [1440.0, 1280.0, 1200.0, 1600.0] {
        h.set_size(egui::vec2(width, 900.0));
        h.run_steps(6);
        let settings = h.get_by_label("Settings").rect();
        let view = h.get_by_label("View").rect();
        assert!((settings.right() - view.right()).abs() <= 2.0, "header and catalog toolbar should share a right edge: {settings:?} {view:?}");
        let search = h.get_by_label("Search apps").rect();
        let bell = h.get_by_label("Announcements").rect();
        let tabs = h.get_by_label("Fonts").rect();
        let before = search.left() - tabs.right();
        let after = bell.left() - search.right();
        assert!(before > 0.0 && (before - after).abs() < 2.0, "at {width} search gutters were {before} and {after}");
    }
}

#[test]
fn narrow_header_keeps_the_view_switch_clear_of_brand_text() {
    use artcraft_launcher_ui_egui::TitleBar;
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        for bar in [TitleBar::Native, TitleBar::MacOs, TitleBar::Custom] {
            let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, theme, true, 1.0, bar);
            h.run_steps(4);
            h.state_mut()
                .as_mut()
                .unwrap()
                .set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
            for width in (720..=1180).step_by(10).chain([720, 1180]).map(|w| w as f32) {
                h.set_size(egui::vec2(width, 900.0));
                h.run_steps(6);
                assert_header_at_width(&mut h, bar, theme, width);
            }
            h.get_by_label("View").click_secondary();
            h.run_steps(3);
            h.get_by_label("Table").click();
            h.run_steps(4);
            assert_eq!(h.state().as_ref().unwrap().settings.view, ViewMode::Table);
        }
    }
}

/// A shell on an OS whose animation setting the test switches.
struct OsMotion(Rc<Cell<bool>>);

impl Host for OsMotion {
    fn reduce_motion(&self) -> bool {
        self.0.get()
    }
}

/// The grid in a window too short for it, at 60 frames a second, on an OS asking for fewer
/// animations (`reduce`) or not. Nothing is downloading, so the window is still unless something
/// animates.
fn short_window(reduce: Rc<Cell<bool>>) -> Harness<'static, Option<LauncherUi>> {
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let events = events().into_iter().filter(|e| !matches!(e, Event::Progress { .. })).collect();
    let mut backend = Some(Fake {
        events,
        sent: Rc::default(),
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    });
    let mut host = OsMotion(reduce);
    let mut h =
        test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 500.0)).with_step_dt(1.0 / 60.0).with_max_steps(120).build_ui_state(
            move |ui, state: &mut Option<LauncherUi>| {
                if state.is_none()
                    && let Some(b) = backend.take()
                {
                    let settings = Settings { view: ViewMode::Grid, notify: false, ..Settings::default() };
                    *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), settings));
                }
                if let Some(l) = state.as_mut() {
                    l.logic(&ui.ctx().clone(), &mut host);
                    l.ui(ui, &mut host);
                }
            },
            None,
        );
    h.run_steps(8);
    h
}

/// How far down the window the grid's first card is.
fn grid_top(h: &Harness<'_, Option<LauncherUi>>) -> f32 {
    h.get_by_label("Image editing").rect().top()
}

/// Turns the mouse wheel `lines` down over the grid, by way of the shell's `raw_input_hook`. The
/// next frame takes it in.
fn turn_wheel(h: &mut Harness<'_, Option<LauncherUi>>, lines: f32) {
    turn_wheel_at(h, egui::pos2(590.0, 300.0), lines);
}

/// [`turn_wheel`] with the pointer at `at`.
fn turn_wheel_at(h: &mut Harness<'_, Option<LauncherUi>>, at: egui::Pos2, lines: f32) {
    h.hover_at(at);
    h.run_steps(2);
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, -lines),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Wheel,
    };
    let mut raw = egui::RawInput { events: vec![wheel], ..Default::default() };
    let ctx = h.ctx.clone();
    if let Some(l) = h.state_mut() {
        l.raw_input(&ctx, &mut raw);
    }
    for event in raw.events {
        h.event(event);
    }
}

#[test]
fn the_os_animation_setting_is_followed_as_it_changes() {
    let reduce = Rc::new(Cell::new(true));
    let mut h = short_window(reduce.clone());
    assert_eq!(h.ctx.global_style().animation_time, 0.0);
    // Switched back on while the launcher runs: noticed within a couple of seconds.
    reduce.set(false);
    h.run_steps(150);
    assert_eq!(h.ctx.global_style().animation_time, egui::Style::default().animation_time);
    reduce.set(true);
    h.run_steps(150);
    assert_eq!(h.ctx.global_style().animation_time, 0.0);
}

#[test]
fn with_animations_off_the_wheel_scrolls_at_once() {
    let mut h = short_window(Rc::new(Cell::new(true)));
    let notch = 3.0 * h.ctx.options(|o| o.input_options.line_scroll_speed);
    let start = grid_top(&h);
    turn_wheel(&mut h, 3.0);
    // The frame the wheel turned in, and the one that draws where it scrolled to.
    h.run_steps(2);
    let moved = start - grid_top(&h);
    assert!((moved - notch).abs() < 0.5, "moved {moved} of {notch}");
    // Nothing is left to glide.
    h.run_steps(30);
    assert_eq!(start - grid_top(&h), moved);
}

#[test]
fn with_animations_on_the_wheel_glides() {
    let mut h = short_window(Rc::new(Cell::new(false)));
    let notch = 3.0 * h.ctx.options(|o| o.input_options.line_scroll_speed);
    let start = grid_top(&h);
    turn_wheel(&mut h, 3.0);
    h.run_steps(2);
    let moved = start - grid_top(&h);
    assert!(moved > 0.0 && moved < notch / 2.0, "moved {moved} of {notch}");
    // And is there within the second.
    h.run_steps(60);
    let moved = start - grid_top(&h);
    assert!((moved - notch).abs() < 0.5, "moved {moved} of {notch}");
}

#[test]
fn pointer_motion_within_a_card_skips_redraws_until_the_target_changes() {
    let mut h = short_window(Rc::new(Cell::new(false)));
    let label = h.get_by_label("Image editing").rect().center();
    h.hover_at(label);
    h.run();

    let needs_pass = |to| h.ctx.pointer_move_needs_pass(egui::ViewportId::ROOT, Some(label), to);
    assert!(!needs_pass(label + egui::vec2(2.0, 0.0)));
    assert!(needs_pass(h.get_by_label("More actions for PhotoCraft").rect().center()));
    assert!(needs_pass(h.get_by_label("Vector illustration").rect().center()));
}

/// Moves the pointer from one card to the next. Returns how many frames are drawn before the
/// window is still again.
fn frames_to_hover_the_next_card(h: &mut Harness<'_, Option<LauncherUi>>) -> u64 {
    let cards: Vec<egui::Pos2> = ["Image editing", "Vector illustration"].map(|t| h.get_by_label(t).rect().center()).to_vec();
    // Still to begin with: the icons are in, the first card is lit and the scroll bar is showing.
    h.hover_at(cards[0]);
    h.run();
    h.hover_at(cards[1]);
    h.run()
}

#[test]
fn with_animations_off_hovering_a_card_shows_at_once() {
    let mut h = short_window(Rc::new(Cell::new(true)));
    let frames = frames_to_hover_the_next_card(&mut h);
    assert!(frames <= 5, "{frames} frames");
}

#[test]
fn with_animations_on_hovering_a_card_animates() {
    let mut h = short_window(Rc::new(Cell::new(false)));
    // The border interpolates using the active egui animation time.
    let frames = frames_to_hover_the_next_card(&mut h);
    assert!(frames > 1, "{frames} frames");
}

#[test]
fn selected_version_action_previews_its_checked_download_plan() {
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, _) = harness(view, egui::Theme::Dark, true);
        h.run_steps(4);
        h.state_mut()
            .as_mut()
            .unwrap()
            .settings
            .versions
            .insert("photocraft".into(), artcraft_launcher_core::protocol::VersionTrack::Pinned("v0.5.0".into()));
        // Keep PhotoCraft's action visible in either view (dismiss global search popup after typing).
        h.get_by_role(egui::accesskit::Role::TextInput).click();
        h.get_by_role(egui::accesskit::Role::TextInput).type_text("PhotoCraft");
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        let pos = h.get_by_label("Install version v0.5.0").rect().center();
        assert!(h.ctx.content_rect().contains(pos), "the selected-version action must be visible");
        h.hover_at(pos);
        h.run_steps(40);
        h.get_by_label("Disk image (.dmg) · 150 MB");
    }
}

#[test]
fn install_and_update_actions_preview_download_sizes() {
    for view in [ViewMode::Grid, ViewMode::Table] {
        for label in ["Install", "Update to 0.5.0"] {
            let (mut h, _) = harness(view, egui::Theme::Dark, true);
            h.run_steps(4);
            if view == ViewMode::Grid {
                assert!(h.query_all_by_label("150 MB").count() >= 2);
            }
            // Keep the action visible as the suite gains more cards (dismiss global search popup after typing).
            h.get_by_role(egui::accesskit::Role::TextInput).click();
            h.get_by_role(egui::accesskit::Role::TextInput).type_text(if label == "Install" { "VectorCraft" } else { "PhotoCraft" });
            h.run_steps(2);
            h.key_press(egui::Key::Escape);
            h.run_steps(4);
            let pos = h.get_by_label(label).rect().center();
            assert!(h.ctx.content_rect().contains(pos), "the download action must be visible before hovering");
            h.hover_at(pos);
            h.run_steps(40);
            h.get_by_label("Disk image (.dmg) · 150 MB");
            if label == "Update to 0.5.0" {
                snapshot(&mut h, if view == ViewMode::Grid { "download-size-grid" } else { "download-size-table" });
            }
        }
    }
}

#[test]
fn unknown_download_sizes_are_not_presented_as_one_kilobyte() {
    let mut ev = events();
    for event in &mut ev {
        if let Event::Latest { latest: LatestRelease::Found(r), .. } = event {
            for asset in &mut r.assets {
                asset.size = 0;
            }
        }
    }
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(4);
    h.hover_at(h.get_by_label("Update to 0.5.0").rect().center());
    h.run_steps(40);
    assert!(h.query_by_label_contains("Download size:").is_none());
    assert!(h.query_by_label("0 B").is_none());
    assert!(h.query_by_label("1 KB").is_none());
    assert!(h.query_by_label_contains("Disk image (.dmg) ·").is_none());
}

#[test]
fn details_and_download_menu_omit_unknown_download_sizes_instead_of_one_kilobyte() {
    use artcraft_launcher_core::PackageKind;
    struct LinuxArch(Fake);
    impl Backend for LinuxArch {
        fn send(&mut self, c: Command) {
            self.0.send(c);
        }
        fn poll(&mut self) -> Vec<Event> {
            self.0.poll()
        }
        fn capabilities(&self) -> Capabilities {
            self.0.capabilities()
        }
        fn platform(&self) -> Option<Platform> {
            Some(Platform { os: Os::Linux, arch: Arch::X64 })
        }
        fn now(&self) -> i64 {
            self.0.now()
        }
        fn download_size(&self, app: &str) -> Option<(PackageKind, u64)> {
            (app == "vectorcraft").then_some((PackageKind::ArchPkg, 0)).or_else(|| self.0.download_size(app))
        }
    }

    let mut ev = events();
    let mut r = release("vectorcraft", "0.25.3", NOW);
    r.notes.clear();
    r.assets = ["linux-x86_64.AppImage", "linux-x86_64.pkg.tar.zst", "linux-x86_64.tar.gz"]
        .into_iter()
        .map(|suffix| Asset {
            name: format!("vectorcraft-0.25.3-{suffix}"),
            size: 0,
            url: format!("https://github.com/storytold/vectorcraft/releases/download/v0.25.3/vectorcraft-0.25.3-{suffix}"),
            sha256: None,
        })
        .collect();
    for event in &mut ev {
        if let Event::Latest { app, latest, .. } = event
            && app == "vectorcraft"
        {
            *latest = LatestRelease::Found(r.clone());
        }
    }

    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let mut backend = Some(LinuxArch(Fake {
        events: ev,
        sent: Rc::default(),
        manage: true,
        pictures: Rc::default(),
        asked: Vec::new(),
        downloads: std::collections::BTreeMap::new(),
        clock: Rc::new(Cell::new(NOW)),
    }));
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1120.0, 760.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if state.is_none()
                && let Some(b) = backend.take()
            {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { notify: false, ..Settings::default() }));
            }
            if let Some(l) = state.as_mut() {
                l.logic(&ui.ctx().clone(), &mut NoHost);
                l.ui(ui, &mut NoHost);
            }
        },
        None,
    );
    h.run_steps(4);
    h.get_by_label("VectorCraft details").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("VectorCraft details").click();
    h.run_steps(10);
    h.get_by_label("Latest release").scroll_to_me();
    h.run_steps(5);
    snapshot(&mut h, "bug1-details-narrow");
    assert!(h.query_by_label("1 KB").is_none(), "details Download fact must not present 0 bytes as 1 KB");
    assert!(h.query_by_label("Download").is_none(), "details Download fact must be omitted when size is unknown");

    h.set_size(egui::vec2(1366.0, 736.0));
    h.run_steps(10);
    snapshot(&mut h, "bug1-details-wide");
    assert!(h.query_by_label("1 KB").is_none(), "wide details App size must not present 0 bytes as 1 KB");
    assert!(h.query_by_label("App size").is_none(), "wide details App size must be omitted when size is unknown");
    h.check_accessibility();
}

#[test]
fn manual_download_menu_omits_unknown_download_sizes_instead_of_one_kilobyte() {
    let mut r = release("vectorcraft", "0.25.3", NOW);
    r.assets = ["linux-x86_64.AppImage", "linux-x86_64.pkg.tar.zst", "linux-x86_64.tar.gz"]
        .into_iter()
        .map(|suffix| Asset {
            name: format!("vectorcraft-0.25.3-{suffix}"),
            size: 0,
            url: format!("https://github.com/storytold/vectorcraft/releases/download/v0.25.3/vectorcraft-0.25.3-{suffix}"),
            sha256: None,
        })
        .collect();
    let ev = vec![
        Event::Latest { app: "vectorcraft".into(), latest: LatestRelease::Found(r), from: Origin::ArtCraftApi },
        Event::Detected { app: "vectorcraft".into(), installed: None },
        Event::CheckFinished { at: NOW, source: Source::GitHubApi, rate_limited_until: None },
    ];
    let (mut h, _) = harness_full(
        ev,
        ViewMode::Grid,
        egui::Theme::Dark,
        false,
        1.0,
        artcraft_launcher_ui_egui::TitleBar::Native,
        Rc::default(),
        Some(Platform { os: Os::Linux, arch: Arch::X64 }),
        None,
    );
    h.run_steps(4);
    h.get_by_label("More actions for VectorCraft").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("More actions for VectorCraft").click();
    h.run_steps(4);
    h.get_by_label("Arch package (.pkg.tar.zst)");
    assert!(h.query_by_label_contains("1 KB").is_none(), "download menu must not present 0 bytes as 1 KB");
    h.check_accessibility();
}

#[test]
fn download_size_preview_uses_the_managed_plan_or_manual_platform_formats() {
    use artcraft_launcher_core::PackageKind;
    struct Windows(Fake, Option<(PackageKind, u64)>);
    impl Backend for Windows {
        fn send(&mut self, c: Command) {
            self.0.send(c);
        }
        fn poll(&mut self) -> Vec<Event> {
            self.0.poll()
        }
        fn capabilities(&self) -> Capabilities {
            self.0.capabilities()
        }
        fn platform(&self) -> Option<Platform> {
            Some(Platform { os: Os::Windows, arch: Arch::X64 })
        }
        fn now(&self) -> i64 {
            self.0.now()
        }
        fn download_size(&self, app: &str) -> Option<(PackageKind, u64)> {
            (app == "photocraft").then_some(self.1).flatten()
        }
    }
    for (manage, installer_size, has_plan) in
        [(false, 100 << 20, true), (false, 0, true), (true, 100 << 20, true), (true, 0, true), (true, 100 << 20, false)]
    {
        let mut r = release("photocraft", "0.5.0", NOW);
        r.assets = [("windows-x64.msi", installer_size), ("windows-x64-portable.zip", 2 << 30), ("linux-x86_64.AppImage", 3 << 20)]
            .into_iter()
            .map(|(suffix, size)| Asset {
                name: format!("photocraft-0.5.0-{suffix}"),
                size,
                url: format!("https://github.com/storytold/photocraft/releases/download/v0.5.0/photocraft-0.5.0-{suffix}"),
                sha256: None,
            })
            .collect();
        artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
        let mut backend = Some(Windows(
            Fake {
                events: vec![
                    Event::Latest { app: "photocraft".into(), latest: LatestRelease::Found(r), from: Origin::ArtCraftApi },
                    Event::Detected { app: "photocraft".into(), installed: None },
                    Event::CheckFinished { at: NOW, source: Source::GitHubApi, rate_limited_until: None },
                ],
                sent: Rc::default(),
                manage,
                pictures: Rc::default(),
                asked: Vec::new(),
                downloads: Default::default(),
                clock: Rc::new(Cell::new(NOW)),
            },
            has_plan.then_some((PackageKind::Msi, installer_size)),
        ));
        let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1180.0, 900.0)).build_ui_state(
            move |ui, state: &mut Option<LauncherUi>| {
                if state.is_none()
                    && let Some(b) = backend.take()
                {
                    *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), Settings { notify: false, ..Settings::default() }));
                }
                if let Some(l) = state.as_mut() {
                    l.logic(&ui.ctx().clone(), &mut NoHost);
                    l.ui(ui, &mut NoHost);
                }
            },
            None,
        );
        h.run_steps(4);
        // Keep the target card in view regardless of the suite's alphabetical order.
        h.get_by_role(egui::accesskit::Role::TextInput).click();
        h.get_by_role(egui::accesskit::Role::TextInput).type_text("PhotoCraft");
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        if manage && has_plan && installer_size > 0 {
            h.get_by_label("100 MB");
        } else if !manage && installer_size > 0 {
            h.get_by_label("100 MB – 2.0 GB");
        } else {
            assert!(
                h.query_by_label_contains("Download size:").is_none()
                    && h.query_by_label("100 MB").is_none()
                    && h.query_by_label("100 MB – 2.0 GB").is_none(),
                "an unknown managed plan or partial manual range must not imply a known size"
            );
        }
        let pos = h.get_by_label(if manage { "Install" } else { "Download for Windows" }).rect().center();
        assert!(h.ctx.content_rect().contains(pos), "the download action must be visible before hovering");
        h.hover_at(pos);
        h.run_steps(40);
        if installer_size > 0 && (!manage || has_plan) {
            h.get_by_label_contains("Installer (.msi) · 100 MB");
        } else {
            assert!(h.query_by_label_contains("Installer (.msi) ·").is_none());
        }
        if manage {
            assert!(h.query_by_label_contains("Portable (.zip) · 2.0 GB").is_none(), "managed installs download only the planned asset");
        } else {
            h.get_by_label_contains("Portable (.zip) · 2.0 GB");
        }
        assert!(h.query_by_label_contains("AppImage · 3 MB").is_none());
        if installer_size > 0 && has_plan {
            snapshot(&mut h, if manage { "download-size-windows-managed" } else { "download-size-windows-manual" });
        }
    }
}

#[test]
fn web_download_actions_also_preview_known_sizes() {
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, _) = harness(view, egui::Theme::Dark, false);
        h.run_steps(4);
        let pos = h.get_all_by_label("Download for macOS").next().unwrap().rect().center();
        h.hover_at(pos);
        h.run_steps(40);
        h.get_by_label("Disk image (.dmg) · 150 MB");
    }
}

/// The shell's `raw_input_hook` of the next frame, which hands the runtime the launcher's zoom.
fn next_frame_input(h: &mut Harness<'_, Option<LauncherUi>>) {
    let ctx = h.ctx.clone();
    if let Some(l) = h.state_mut().as_mut() {
        l.raw_input(&ctx, &mut egui::RawInput::default());
    }
}

#[test]
/// Command-plus-wheel does not zoom the main UI (Jeremy, 03/12); the zoom keys still do.
fn control_wheel_does_not_zoom_the_main_ui() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    let before = h.ctx.zoom_factor();
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        phase: egui::TouchPhase::Move,
        delta: egui::vec2(0.0, 100.0),
        modifiers: egui::Modifiers::COMMAND,
        source: egui::MouseWheelSource::Unknown,
    });
    h.step();
    next_frame_input(&mut h);
    h.run_steps(2);
    assert_eq!(h.ctx.zoom_factor(), before);
}

#[test]
/// With release notes open, keyboard zoom changes only the notes text (reset works), the wheel none,
/// while the global zoom stays put and the release heading appears once.
fn changelog_shortcuts_zoom_only_the_notes_text() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    // The grid's default order is name A-Z, so pick the app explicitly: the first card is not
    // PhotoCraft, and the heading assertion below is about this release's own page.
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(2);
    h.get_by_label("Release notes").click();
    h.run_steps(4);
    assert_eq!(
        h.query_all_by_role_and_label(egui::accesskit::Role::Image, "PhotoCraft 0.5.0").count(),
        0,
        "the Notes hero icon is decorative and must not repeat the release heading"
    );
    assert_eq!(
        h.query_all_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft 0.5.0").count(),
        1,
        "the release heading appears exactly once"
    );
    let before = h.get_by_label("What's Changed").rect().height();
    let global = h.ctx.zoom_factor();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Plus);
    h.run_steps(3);
    assert_eq!(h.ctx.zoom_factor(), global, "zooming notes must not resize the main UI");
    assert!(h.get_by_label("What's Changed").rect().height() > before);

    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Num0);
    h.run_steps(3);
    assert!((h.get_by_label("What's Changed").rect().height() - before).abs() < 0.5);
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        phase: egui::TouchPhase::Move,
        delta: egui::vec2(0.0, 100.0),
        modifiers: egui::Modifiers::COMMAND,
        source: egui::MouseWheelSource::Unknown,
    });
    h.step();
    h.run_steps(2);
    assert_eq!(h.ctx.zoom_factor(), global);
    assert!((h.get_by_label("What's Changed").rect().height() - before).abs() < 0.5, "the wheel does not zoom the notes either");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Plus);
    h.run_steps(3);
    let larger = h.get_by_label("What's Changed").rect().height();
    assert!(larger > before);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Minus);
    h.run_steps(3);
    assert!(h.get_by_label("What's Changed").rect().height() < larger);
    snapshot(&mut h, "notes-zoomed");
    h.get_by_label("Close").click();
    h.run_steps(3);
    assert_eq!(h.ctx.zoom_factor(), global);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Equals);
    h.run_steps(3);
    next_frame_input(&mut h);
    h.run_steps(2);
    assert!(h.ctx.zoom_factor() > global, "main-UI keyboard zoom should still work after closing notes");
}

#[test]
/// The notes card grows with the zoomed text, stops at the window, and comes back on reset (#594).
fn the_notes_card_follows_the_zoom_within_the_window() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(2);
    h.get_by_label("Release notes").click();
    h.run_steps(4);
    let span = |h: &Harness<'_, Option<LauncherUi>>| h.get_by_label("Close").rect().right() - h.get_by_label("Open on GitHub").rect().left();
    let usual = span(&h);
    for _ in 0..3 {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Plus);
        h.run_steps(3);
    }
    assert!(span(&h) > usual * 1.2, "the card kept its width: {usual} -> {}", span(&h));
    for _ in 0..30 {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Plus);
        h.run_steps(3);
    }
    let in_window = |h: &Harness<'_, Option<LauncherUi>>| {
        let window = h.ctx.content_rect();
        for label in ["Close", "Open on GitHub"] {
            assert!(window.contains_rect(h.get_by_label(label).rect()), "{label} left {window:?}");
        }
    };
    in_window(&h);
    // The launcher's smallest window.
    let full = h.ctx.content_rect().size();
    h.set_size(egui::vec2(720.0, 500.0));
    h.run_steps(3);
    in_window(&h);
    h.set_size(full);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Num0);
    h.run_steps(3);
    assert!((span(&h) - usual).abs() < 0.5, "reset left the card at {}, was {usual}", span(&h));
    // Below 100% only the text shrinks.
    for _ in 0..3 {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Minus);
        h.run_steps(3);
    }
    assert!((span(&h) - usual).abs() < 0.5, "zooming out left the card at {}, was {usual}", span(&h));
}

#[test]
/// Notes too long to fit take the zoom's extra height too (#594).
fn long_notes_get_a_taller_card_when_zoomed() {
    let notes: String = (0..200).map(|n| format!("Line {n}\n\n")).collect();
    let mut ev = events();
    for e in &mut ev {
        if let Event::Latest { latest: LatestRelease::Found(r), .. } = e {
            r.notes.clone_from(&notes);
        }
    }
    let (mut h, _) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(4);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(2);
    h.get_by_label("Release notes").click();
    h.run_steps(4);
    let bottom = |h: &Harness<'_, Option<LauncherUi>>| h.get_by_label("Close").rect().bottom();
    let usual = bottom(&h);
    for _ in 0..3 {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Plus);
        h.run_steps(3);
    }
    assert!(bottom(&h) > usual + 60.0, "the card kept its height: {usual} -> {}", bottom(&h));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Num0);
    h.run_steps(3);
    assert!((bottom(&h) - usual).abs() < 0.5, "reset left the card at {}, was {usual}", bottom(&h));
}

#[test]
fn command_m_minimizes_the_mac_window_only() {
    use artcraft_launcher_ui_egui::TitleBar;
    for bar in [TitleBar::MacOs, TitleBar::Native, TitleBar::Custom] {
        let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, bar);
        h.run_steps(4);
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::M,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::MAC_CMD,
        });
        h.step();
        let minimized = h.output().viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Minimized(true))));
        assert_eq!(minimized, bar == TitleBar::MacOs, "{bar:?}");
    }
}

#[test]
fn an_occupied_folder_asks_before_replacing_it() {
    let path = "/Volumes/Craft Apps/PhotoCraft.app";
    let mut ev = events();
    ev.push(Event::Occupied { app: "photocraft".into(), path: path.into() });
    ev.push(Event::JobFinished { app: "photocraft".into(), result: Err(format!("{path} already exists")) });
    let (mut h, sent) = harness_with(ev, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    h.get_by_label(&format!("{path} already exists. Installing PhotoCraft will overwrite it."));
    assert!(h.query_by_label(&format!("{path} already exists")).is_none());
    sent.borrow_mut().clear();
    h.get_by_label("Replace").click();
    h.run_steps(2);
    assert_eq!(*sent.borrow(), [Command::Replace { app: "photocraft".into(), path: path.into() }]);
    assert!(h.query_by_label("Replace").is_none());
}

#[test]
fn an_app_not_installed_has_a_grey_icon_before_and_after_hover() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1180.0, 1100.0));
    h.run_steps(8);
    let installed = h.get_by_label("PhotoCraft icon").rect();
    let missing = h.get_by_label("CADCraft icon").rect();
    // The most colourful pixel in an icon: how far apart its red, green and blue are.
    let colour = |h: &mut Harness<'_, Option<LauncherUi>>, icon: egui::Rect| {
        let image = h.render().unwrap();
        let mut most = 0_i32;
        for y in icon.top() as u32..icon.bottom() as u32 {
            for x in icon.left() as u32..icon.right() as u32 {
                let p = image.get_pixel(x, y).0;
                let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
                most = most.max(i32::from(hi) - i32::from(lo));
            }
        }
        most
    };
    let brand = colour(&mut h, installed);
    assert!(brand > 40, "the installed app has its brand colours");
    assert!(colour(&mut h, missing) * 4 < brand, "the app not installed is grey");
    h.hover_at(missing.center());
    h.run_steps(8);
    assert!(colour(&mut h, missing) * 4 < brand, "hovering does not bring the colours back");
}

/// Whether `text` is painted inside `area` (a combo box's caption has no node of its own).
fn painted_text_in(h: &Harness<'_, Option<LauncherUi>>, area: egui::Rect, text: &str) -> bool {
    h.output().shapes.iter().any(|clipped| match &clipped.shape {
        egui::Shape::Text(shape) => shape.galley.text() == text && area.contains(shape.pos + shape.galley.rect.center().to_vec2()),
        _ => false,
    })
}

#[test]
fn the_sort_offers_name_both_ways_recently_updated_and_frequently_used() {
    use artcraft_launcher_ui_egui::settings::SortKey;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort").click();
    h.run_steps(3);
    for label in ["Name (A–Z)", "Name (Z–A)", "Recently updated", "Frequently used", "Not installed", "Installed"] {
        h.get_by_label(label);
    }
    h.get_by_label("Name (Z–A)").click();
    h.run_steps(4);
    let s = &h.state().as_ref().unwrap().settings;
    assert_eq!((s.sort, s.sort_descending), (SortKey::Name, true));
    // The button now shows the order chosen (Jeremy, 03/12), and keeps its width.
    let sort = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Name (Z–A), Sort");
    let width = sort.rect().width();
    assert_eq!(sort.value().as_deref(), Some("Name (Z–A)"));
    assert!(painted_text_in(&h, sort.rect(), "Name (Z–A)"), "the button reads the chosen order");
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Name (Z–A), Sort").click();
    h.run_steps(3);
    h.get_by_label("Frequently used").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.sort, SortKey::Frequent);
    let sort = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Frequently used, Sort").rect();
    assert!(painted_text_in(&h, sort, "Frequently used"), "the button follows the new order");
    assert!((sort.width() - width).abs() < 0.5, "the button keeps its width: {width} vs {}", sort.width());
}

#[test]
/// "Group apps not installed" (Settings > Appearance) puts the apps not installed after the rest
/// under a heading of their own, in the grid and the table alike, even under a sort that would put
/// them first. A pinned app stays first, installed or not. Off, the page is one list again.
fn grouping_puts_the_apps_not_installed_last_under_their_own_heading() {
    use artcraft_launcher_ui_egui::settings::SortKey;
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, _) = harness(view, egui::Theme::Dark, true);
        h.set_size(egui::vec2(1600.0, 3000.0));
        h.run_steps(6);
        let ui = h.state().as_ref().unwrap();
        let ids = ui.visible_ids_for_test();
        let missing = ids.iter().copied().filter(|id| !ui.is_installed_for_test(id)).collect::<Vec<_>>();
        assert!(missing.len() >= 2 && missing.len() < ids.len(), "{view:?}: the fixture has both kinds: {ids:?}");
        let pinned = missing[0];
        {
            let settings = &mut h.state_mut().as_mut().unwrap().settings;
            (settings.sort, settings.sort_descending) = (SortKey::Installation, true);
            settings.pin_app(pinned);
            settings.group_not_installed = true;
        }
        h.run_steps(4);
        let ui = h.state().as_ref().unwrap();
        let ids = ui.visible_ids_for_test();
        assert_eq!(ids[0], pinned, "{view:?}: the pinned app leads: {ids:?}");
        let installed: Vec<bool> = ids[1..].iter().map(|id| ui.is_installed_for_test(id)).collect();
        assert_eq!(installed.windows(2).filter(|w| w[0] != w[1]).count(), 1, "{view:?}: installed, then not installed: {ids:?}");
        assert!(installed[0], "{view:?}: the installed apps come before the rest: {ids:?}");
        assert!(h.query_by_label("Not installed").is_some(), "{view:?}: the apps not installed have a heading");
        h.state_mut().as_mut().unwrap().settings.group_not_installed = false;
        h.run_steps(4);
        let ui = h.state().as_ref().unwrap();
        assert!(!ui.is_installed_for_test(ui.visible_ids_for_test()[1]), "{view:?}: off, the sort puts them first again");
        assert!(h.query_by_label("Not installed").is_none(), "{view:?}: off, no heading");
    }
}

#[test]
/// The Sort button names the visible order before "Sort", with the order also as its value. "Not installed" and
/// "Installed" put that group first, in one list with no section headings, in the grid and the
/// table alike. Only card views show the Sort picker; saved table orders still apply.
fn the_sort_puts_either_group_first_in_one_list() {
    use artcraft_launcher_ui_egui::settings::SortKey;
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, _) = harness(view, egui::Theme::Dark, true);
        h.set_size(egui::vec2(1600.0, 1400.0));
        h.run_steps(6);
        if view == ViewMode::Grid {
            let sort = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort");
            assert_eq!(sort.value().as_deref(), Some("Installed"), "{view:?}: the order is the value, Installed until one is chosen");
        } else {
            assert!(h.query_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort").is_none());
        }
        let ui = h.state().as_ref().unwrap();
        let first = ui.visible_ids_for_test()[0];
        assert!(ui.is_installed_for_test(first), "{view:?}: and the list follows it: {first}");
        for heading in ["Installed", "Not installed"] {
            assert!(h.query_by_label(heading).is_none(), "{view:?}: no {heading} section heading");
        }
        for not_first in [true, false] {
            h.state_mut().as_mut().unwrap().settings.sort = SortKey::Installation;
            h.state_mut().as_mut().unwrap().settings.sort_descending = not_first;
            h.run_steps(4);
            let ui = h.state().as_ref().unwrap();
            let ids = ui.visible_ids_for_test();
            let installed: Vec<bool> = ids.iter().map(|id| ui.is_installed_for_test(id)).collect();
            let switch = installed.windows(2).filter(|w| w[0] != w[1]).count();
            assert_eq!(switch, 1, "{view:?}: one group, then the other: {ids:?}");
            assert_eq!(installed[0], !not_first, "{view:?}: the chosen group leads: {ids:?}");
            if view == ViewMode::Grid {
                let order = if not_first { "Not installed" } else { "Installed" };
                let name = format!("{order}, Sort");
                let value = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, &name).value();
                assert_eq!(value.as_deref(), Some(order));
            }
        }
    }
}

#[test]
fn resizing_the_table_preserves_its_saved_sort_order() {
    use artcraft_launcher_ui_egui::settings::SortKey;
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    for (key, descending) in [
        (SortKey::Status, false),
        (SortKey::Status, true),
        (SortKey::Released, false),
        (SortKey::Description, false),
        (SortKey::Publisher, true),
        (SortKey::Installed, true),
    ] {
        h.set_size(egui::vec2(1100.0, 1000.0));
        h.run_steps(4);
        let settings = &mut h.state_mut().as_mut().unwrap().settings;
        settings.sort = key;
        settings.sort_descending = descending;
        h.run_steps(4);
        let order = h.state().as_ref().unwrap().visible_ids_for_test();
        h.set_size(egui::vec2(1600.0, 1000.0));
        h.run_steps(4);
        let settings = &h.state().as_ref().unwrap().settings;
        assert_eq!((settings.sort, settings.sort_descending), (key, descending));
        if let Some(label) = match key {
            SortKey::Description => Some("Description"),
            SortKey::Publisher => Some("Publisher"),
            SortKey::Installed => Some("Version"),
            _ => None,
        } {
            assert_eq!(h.get_by_label(label).value().as_deref(), Some(if descending { "Descending" } else { "Ascending" }));
        }
        assert_eq!(h.state().as_ref().unwrap().visible_ids_for_test(), order);
    }
}

#[test]
fn opening_an_app_counts_and_frequently_used_puts_the_most_opened_first() {
    use artcraft_launcher_ui_egui::settings::SortKey;
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.state_mut().as_mut().unwrap().settings.sort = SortKey::Frequent;
    h.run_steps(4);
    // Two installed apps open directly: LightCraft and WordCraft. Nothing opened yet, so the
    // order is the suite's, installed or not, and WordCraft may sit below the fold.
    assert_eq!(h.get_all_by_label("Open").count(), 2);
    h.get_by_label("WordCraft details").scroll_to_me();
    h.run_steps(3);
    let card = h.get_by_label("WordCraft details").rect();
    h.get_all_by_label("Open").find(|n| n.rect().center().y > card.top() && n.rect().center().y < card.top() + 220.0).unwrap().click();
    h.run_steps(3);
    assert!(sent.borrow().contains(&Command::Launch { app: "wordcraft".into(), args: vec![] }));
    assert_eq!(h.state().as_ref().unwrap().settings.launches.get("wordcraft"), Some(&1));
    h.run_steps(4);
    let word = h.get_by_label("WordCraft details").rect();
    let light = h.get_by_label("LightCraft details").rect();
    assert!(word.min.y < light.min.y || (word.min.y == light.min.y && word.min.x < light.min.x), "{word:?} {light:?}");
}

#[test]
fn an_apps_page_is_a_card_in_the_middle_with_next_and_previous_arrows_and_closes_from_outside() {
    use artcraft_launcher_core::details::AppDetails;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    let headline = |id: &str| AppDetails::by_id(id).unwrap().headline;
    let showing = |h: &Harness<'_, Option<LauncherUi>>, id: &str| h.query_all_by_label_contains(headline(id)).count() == 1;
    let mut displayed: Vec<_> = ["photocraft", "wordcraft", "lightcraft", "effectcraft"]
        .into_iter()
        .map(|id| {
            let name = artcraft_launcher_core::CraftApp::by_id(id).unwrap().name;
            (id, h.get_by_label(&format!("{name} details")).rect())
        })
        .collect();
    displayed.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()).then_with(|| a.1.left().total_cmp(&b.1.left())));
    let photo_index = displayed.iter().position(|(id, _)| *id == "photocraft").unwrap();
    let next = displayed[photo_index + 1].0;
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(12);
    assert!(showing(&h, "photocraft"));
    // A card with a margin of window all round, not a panel against one edge.
    let close = h.get_by_label("Close (Esc)").rect();
    assert!(close.right() < 1180.0 - 24.0 && close.left() > 24.0, "{close:?}");
    // Next follows the order that was actually painted before the drawer appeared.
    h.get_by_label("Next app").click();
    h.run_steps(12);
    assert!(showing(&h, next));
    h.get_by_label("Previous app").click();
    h.run_steps(12);
    assert!(showing(&h, "photocraft"));
    // A click on the card's own margin keeps it open (the card is 960 wide, centred in 1180).
    let margin = egui::pos2((1180.0 - 960.0) / 2.0 + 4.0, 450.0);
    h.hover_at(margin);
    h.run_steps(2);
    h.drag_at(margin);
    h.run_steps(2);
    h.drop_at(margin);
    h.run_steps(12);
    assert!(showing(&h, "photocraft"), "a click on the card closed it");
    // A click on the dimmed window outside the card closes it.
    h.hover_at(egui::pos2(10.0, 450.0));
    h.run_steps(2);
    h.drag_at(egui::pos2(10.0, 450.0));
    h.run_steps(2);
    h.drop_at(egui::pos2(10.0, 450.0));
    h.run_steps(30);
    assert!(!showing(&h, "photocraft"), "a click outside did not close it");
}

/// A version pin is distinct from a favorite: the lock names the exact tag and requires confirmation.
#[test]
fn version_padlock_confirms_before_unlocking_in_grid_and_table() {
    use artcraft_launcher_core::protocol::VersionTrack;
    let tip = "Version pinned to v0.4.1. Click to unlock.";
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, sent) = harness(view, egui::Theme::Dark, true);
        h.run_steps(4);
        h.state_mut().as_mut().unwrap().settings.versions.insert("photocraft".into(), VersionTrack::Pinned("v0.4.1".into()));
        h.run_steps(4);
        sent.borrow_mut().clear();
        h.get_by_label(tip).hover();
        h.run_steps(30);
        snapshot(&mut h, if view == ViewMode::Grid { "version-lock-grid" } else { "version-lock-table" });
        h.query_all_by_role_and_label(egui::accesskit::Role::Button, tip).next().unwrap().click();
        h.run_steps(4);
        h.get_by_label("Unlock version?");
        h.get_by_label("PhotoCraft is pinned to v0.4.1. Follow the latest release instead?");
        assert_eq!(h.state().as_ref().unwrap().settings.versions.get("photocraft"), Some(&VersionTrack::Pinned("v0.4.1".into())));
        assert!(!sent.borrow().iter().any(|c| matches!(c, Command::CheckForUpdates { force: true })));
        snapshot(&mut h, if view == ViewMode::Grid { "version-unlock-dialog" } else { "version-unlock-table-dialog" });
        h.get_by_label("Cancel").click();
        h.run_steps(4);
        assert_eq!(h.state().as_ref().unwrap().settings.versions.get("photocraft"), Some(&VersionTrack::Pinned("v0.4.1".into())));
        h.get_by_label(tip).click();
        h.run_steps(4);
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        assert_eq!(h.state().as_ref().unwrap().settings.versions.get("photocraft"), Some(&VersionTrack::Pinned("v0.4.1".into())));
        h.get_by_label(tip).click();
        h.run_steps(4);
        h.get_by_label("Unlock").click();
        h.run_steps(4);
        assert!(!h.state().as_ref().unwrap().settings.versions.contains_key("photocraft"));
        assert!(h.query_by_label(tip).is_none());
        assert!(sent.borrow().iter().any(|c| matches!(c, Command::Configure(options) if !options.versions.contains_key("photocraft"))));
        assert!(sent.borrow().iter().any(|c| matches!(c, Command::CheckForUpdates { force: true })));
        assert!(!sent.borrow().iter().any(|c| matches!(c, Command::Install { .. })));
    }
}

#[test]
fn a_version_padlock_does_not_unlock_a_choice_changed_after_confirmation_opened() {
    use artcraft_launcher_core::protocol::VersionTrack;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.state_mut().as_mut().unwrap().settings.versions.insert("photocraft".into(), VersionTrack::Pinned("v0.4.1".into()));
    h.run_steps(4);
    h.get_by_label("Version pinned to v0.4.1. Click to unlock.").click();
    h.run_steps(4);
    h.state_mut().as_mut().unwrap().settings.versions.insert("photocraft".into(), VersionTrack::Pinned("v0.3.0".into()));
    h.run_steps(4);
    h.get_by_label("Unlock").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.versions.get("photocraft"), Some(&VersionTrack::Pinned("v0.3.0".into())));
}

#[test]
fn favorite_and_nightly_choices_do_not_show_a_version_padlock() {
    use artcraft_launcher_core::protocol::VersionTrack;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.state_mut().as_mut().unwrap().settings.pin_app("photocraft");
    h.run_steps(4);
    assert!(h.query_by_label("Version pinned to v0.4.1. Click to unlock.").is_none());
    h.state_mut().as_mut().unwrap().settings.versions.insert("photocraft".into(), VersionTrack::Nightly);
    h.run_steps(4);
    assert!(h.query_by_label("Version pinned to v0.4.1. Click to unlock.").is_none());
}

#[test]
fn launcher_version_padlock_confirms_and_returns_to_settings() {
    use artcraft_launcher_core::protocol::VersionTrack;
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.state_mut().as_mut().unwrap().settings.launcher_version = VersionTrack::Pinned("v0.19.0".into());
    open_settings_category(&mut h, "Updates");
    h.get_by_label("Version pinned to v0.19.0. Click to unlock.").click();
    h.run_steps(4);
    h.get_by_label("Cancel").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.launcher_version, VersionTrack::Pinned("v0.19.0".into()));
    h.get_by_label("Version pinned to v0.19.0. Click to unlock.").click();
    h.run_steps(4);
    h.get_by_label("Unlock").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.launcher_version, VersionTrack::Stable);
    h.get_by_label("Launcher version");
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::Configure(options) if options.launcher_version == VersionTrack::Stable)));
}

/// Until the backend says the choice can be changed, Change is off and opens nothing, and the row
/// says so in its own text.
#[test]
fn app_access_change_is_off_while_the_backend_says_it_cannot_be_changed() {
    use artcraft_launcher_core::protocol::{McpAccess, McpAgents, McpAppAccess};
    let apps = vec![McpAppAccess { id: "photocraft".into(), name: "PhotoCraft".into(), allowed: true }];
    let agents = McpAgents {
        flag_on: true,
        gateway_found: true,
        enabled: true,
        apps: 1,
        access: McpAccess { all: true, apps, editable: false },
        ..Default::default()
    };
    let mut evs = events();
    evs.push(Event::Mcp { agents });
    let (mut h, sent) = harness_with(evs, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    open_settings_category(&mut h, "MCP connections");
    h.get_by_label("Change app access").scroll_to_me();
    h.run_steps(6);
    assert!(h.get_by_label("Change app access").accesskit_node().is_disabled(), "Change is off");
    assert!(h.query_by_label_contains("Changing this comes later.").is_some(), "the row says why");
    h.get_by_label("Change app access").click();
    h.run_steps(4);
    assert!(h.query_by_label("Only apps I choose").is_none(), "the dialog does not open");
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::McpSetAccess { .. })), "nothing is sent");
}

/// Settings › AI agents › App access: Change opens the modal, and Done sends the apps left ticked.
#[test]
fn app_access_modal_sends_only_the_apps_left_ticked() {
    use artcraft_launcher_core::protocol::{McpAccess, McpAgents, McpAppAccess};
    let app = |id: &str, name: &str| McpAppAccess { id: id.into(), name: name.into(), allowed: true };
    let access = McpAccess { all: true, apps: vec![app("photocraft", "PhotoCraft"), app("wordcraft", "WordCraft")], editable: true };
    let agents = McpAgents { flag_on: true, gateway_found: true, enabled: true, apps: 2, access, ..Default::default() };
    let mut evs = events();
    evs.push(Event::Mcp { agents });
    let (mut h, sent) = harness_with(evs, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    open_settings_category(&mut h, "MCP connections");
    h.get_by_label("Change app access").scroll_to_me();
    h.run_steps(6);
    h.get_by_label("Change app access").click();
    h.run_steps(4);
    // Cancel changes nothing.
    h.get_by_label("Only apps I choose").click();
    h.run_steps(3);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::McpSetAccess { .. })), "Cancel must not send the choice");
    h.get_by_label("Change app access").click();
    h.run_steps(4);
    h.get_by_label("Only apps I choose").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "PhotoCraft").click();
    h.run_steps(3);
    h.get_by_label("1 of 2 apps");
    // Settings' own back arrow is named Done too; the modal is drawn after it.
    h.get_all_by_label("Done").last().expect("the modal's Done").click();
    h.run_steps(3);
    let sent = sent.borrow();
    assert!(
        sent.iter().any(|c| matches!(c, Command::McpSetAccess { all: false, apps } if apps.as_slice() == ["wordcraft"])),
        "the app that was unticked is left out"
    );
}

/// Settings › AI agents › Agent workspace: each control sends only its own part, so two quick
/// changes don't undo each other. It is there while agents are off too: a folder that can't be
/// used is changed there, and says why.
#[test]
fn agent_workspace_controls_send_only_their_own_change() {
    use artcraft_launcher_core::protocol::{McpAgents, McpWorkspace, McpWorkspaceChange};
    for enabled in [true, false] {
        let workspace = McpWorkspace { folder: "D:/Work".into(), custom: true, per_app: true, problem: Some("no drive D".into()) };
        let agents = McpAgents { flag_on: true, gateway_found: true, enabled, workspace, ..Default::default() };
        let mut evs = events();
        evs.push(Event::Mcp { agents });
        let (mut h, sent) = harness_with(evs, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
        h.run_steps(6);
        open_settings_category(&mut h, "MCP connections");
        h.get_by_label_contains("no drive D");
        h.get_by_label("Subfolder for each app").scroll_to_me();
        h.run_steps(6);
        h.get_by_label("Subfolder for each app").click();
        h.run_steps(3);
        h.get_by_label("Use default").click();
        h.run_steps(3);
        snapshot(&mut h, if enabled { "agent-workspace" } else { "agent-workspace-off" });
        let sent = sent.borrow();
        let changes: Vec<_> =
            sent.iter().filter_map(|c| if let Command::McpSetWorkspace(change) = c { Some(change.clone()) } else { None }).collect();
        assert_eq!(changes, [McpWorkspaceChange::PerApp(false), McpWorkspaceChange::Folder(None)]);
    }
}

/// Settings › AI agents: the switch, and Add / Remove per MCP client, each sending one command.
#[test]
fn ai_agents_switch_and_client_buttons_send_their_commands() {
    use artcraft_launcher_core::protocol::{McpAgents, McpClient, McpClientState};
    let client = |client, name: &str, installed, added| McpClientState { client, name: name.into(), installed, added, restartable: false };
    let mut evs = events();
    evs.push(Event::Mcp {
        agents: McpAgents {
            flag_on: true,
            gateway_found: true,
            enabled: true,
            apps: 3,
            access: Default::default(),
            workspace: Default::default(),
            clients: vec![
                client(McpClient::ClaudeDesktop, "Claude Desktop", true, false),
                client(McpClient::Cursor, "Cursor", true, true),
                client(McpClient::LmStudio, "LM Studio", false, false),
            ],
            gateway: Some("C:/gw/craft-ai-mcp.exe".into()),
        },
    });
    let (mut h, sent) = harness_with(evs, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    open_settings_category(&mut h, "MCP connections");
    h.get_by_label("Other clients").scroll_to_me();
    h.run_steps(6);
    assert!(h.query_by_label("LM Studio").is_none(), "a client that isn't on this computer isn't listed");
    snapshot(&mut h, "settings-ai-agents");
    // Other clients: the configuration in each format, copied with a note saying so.
    for label in ["Copy JSON", "Copy for VS Code", "Copy for Codex (TOML)"] {
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, label).next().unwrap().scroll_to_me();
        h.run_steps(8);
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, label).next().unwrap().click();
        h.run_steps(3);
        assert!(h.query_all_by_label("Configuration copied.").next().is_some(), "{label}");
    }
    // The font sources' "Add" button comes last in the tree: it sits in the other column.
    h.get_all_by_label("Add").next().expect("client Add button").click();
    h.run_steps(3);
    h.get_by_label("Remove").click();
    h.run_steps(3);
    h.get_by_label("Allow MCP connections to Craft apps").click();
    h.run_steps(2);
    let sent = sent.borrow();
    assert!(sent.iter().any(|c| matches!(c, Command::McpSetClient { client: McpClient::ClaudeDesktop, added: true })));
    assert!(sent.iter().any(|c| matches!(c, Command::McpSetClient { client: McpClient::Cursor, added: false })));
    assert!(sent.iter().any(|c| matches!(c, Command::McpSetAgents { enabled: false })));
    assert!(
        !sent.iter().any(|c| matches!(c, Command::McpSetClient { client: McpClient::LmStudio, .. })),
        "a client that isn't installed has no button"
    );
}

/// Adding Claude Desktop says why it must restart and offers to do it; the button sends the
/// restart and goes away. Clients the launcher can't restart get no such offer.
#[test]
fn ai_agents_offer_to_restart_a_client_right_after_adding_it() {
    use artcraft_launcher_core::protocol::{McpAgents, McpClient, McpClientState};
    let agents = |added| McpAgents {
        flag_on: true,
        gateway_found: true,
        enabled: true,
        apps: 3,
        access: Default::default(),
        workspace: Default::default(),
        clients: vec![
            McpClientState { client: McpClient::ClaudeDesktop, name: "Claude Desktop".into(), installed: true, added, restartable: true },
            McpClientState { client: McpClient::ClaudeCode, name: "Claude Code".into(), installed: true, added, restartable: false },
        ],
        gateway: Some("C:/gw/craft-ai-mcp.exe".into()),
    };
    let machine = Machine { more: vec![Event::Mcp { agents: agents(false) }], ..Default::default() };
    let (mut h, sent, queue) = versions_harness(machine, None, vec![]);
    open_settings_category(&mut h, "MCP connections");
    h.get_by_label("MCP clients").scroll_to_me();
    h.run_steps(4);
    assert!(h.query_by_label("Restart Claude Desktop").is_none(), "nothing to restart before adding");
    // The font sources' "Add" button comes last in the tree: it sits in the other column.
    let adds: Vec<_> = h.get_all_by_label("Add").collect();
    adds[0].click();
    adds[1].click();
    h.run_steps(2);
    queue.borrow_mut().push(Event::Mcp { agents: agents(true) });
    h.run_steps(4);
    h.get_by_label_contains("loads its MCP servers only when it starts");
    assert!(h.query_by_label("Restart Claude Code").is_none(), "the launcher can't restart Claude Code");
    h.get_by_label("Restart Claude Desktop").click();
    h.run_steps(4);
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::McpRestartClient { client: McpClient::ClaudeDesktop })));
    assert!(h.query_by_label("Restart Claude Desktop").is_none(), "offered once");
    assert!(h.query_all_by_label("Restarting Claude Desktop…").next().is_some(), "a note says it is happening");
}

/// Without the gateway beside the launcher, Settings says so and offers no switch.
#[test]
fn ai_agents_without_the_gateway_offer_no_switch() {
    let mut evs = events();
    evs.push(Event::Mcp { agents: artcraft_launcher_core::protocol::McpAgents { flag_on: true, ..Default::default() } });
    let (mut h, _sent) = harness_with(evs, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    open_settings_category(&mut h, "MCP connections");
    h.get_by_label("The Craft gateway (craft-ai-mcp) is not installed beside the launcher.");
    assert!(h.query_by_label("Allow MCP connections to Craft apps").is_none());
}

/// When the gateway went away while agents were on, they can still be turned off and the entries
/// removed; only adding is gone.
#[test]
fn ai_agents_left_on_without_the_gateway_can_still_be_turned_off() {
    use artcraft_launcher_core::protocol::{McpAgents, McpClient, McpClientState};
    let client = |client, name: &str, added| McpClientState { client, name: name.into(), installed: true, added, restartable: false };
    let mut evs = events();
    evs.push(Event::Mcp {
        agents: McpAgents {
            flag_on: true,
            gateway_found: false,
            enabled: true,
            apps: 2,
            access: Default::default(),
            workspace: Default::default(),
            clients: vec![client(McpClient::ClaudeDesktop, "Claude Desktop", false), client(McpClient::Cursor, "Cursor", true)],
            gateway: None,
        },
    });
    let (mut h, sent) = harness_with(evs, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    open_settings_category(&mut h, "MCP connections");
    h.get_by_label("MCP clients").scroll_to_me();
    h.run_steps(6);
    assert_eq!(h.query_all_by_label("Add").count(), 0, "nothing to add without the gateway");
    h.get_by_label("Remove").click();
    h.run_steps(3);
    h.get_by_label("Allow MCP connections to Craft apps").click();
    h.run_steps(3);
    let sent = sent.borrow();
    assert!(sent.iter().any(|c| matches!(c, Command::McpSetClient { client: McpClient::Cursor, added: false })));
    assert!(sent.iter().any(|c| matches!(c, Command::McpSetAgents { enabled: false })));
}

/// With the `AI-MCP` flag off, Settings shows nothing about agents, and nothing to switch flags:
/// they are set in `ArtCraft/flags.toml` or `CRAFT_FLAGS` only.
#[test]
fn ai_agents_stay_hidden_until_their_flag_is_on() {
    use artcraft_launcher_core::protocol::McpAgents;
    let mut evs = events();
    evs.push(Event::Mcp {
        agents: McpAgents {
            flag_on: false,
            gateway_found: true,
            enabled: true,
            apps: 3,
            access: Default::default(),
            workspace: Default::default(),
            clients: vec![],
            gateway: None,
        },
    });
    let (mut h, _sent) = harness_with(evs, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(4);
    assert!(h.query_by_label("MCP connections").is_none(), "no agents page without the flag");
    assert!(h.query_by_label("Allow MCP connections to Craft apps").is_none(), "no agents box without the flag");
    assert!(h.query_by_label("Experimental features").is_none(), "flags have no switches in Settings");
    assert!(h.query_by_label("AI agents (MCP)").is_none());
}

#[test]
/// The header holds the Settings gear, the announcements bell and the Stable/Pre-Release switch
/// side by side at a wide width, a narrow one and one that needs the compact logo, in both
/// themes, without overlap or clipping.
fn header_fits_the_gear_the_bell_and_the_pre_release_switch() {
    use artcraft_launcher_core::notices::Notice;
    use egui_kittest::kittest::Queryable;
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        // 440 is narrow enough that the wordmark gives way to the compact ArtCraft mark.
        for width in [1180.0_f32, 560.0, 440.0] {
            let mut evs = events();
            evs.push(Event::Notices {
                announcements: vec![Notice {
                    id: "a1".into(),
                    title: "CADCraft 1.0 is out".into(),
                    body: "CADCraft 1.0 is out body".into(),
                    link: None,
                    created_at: None,
                    expires: None,
                }],
                alerts: vec![],
            });
            let (mut h, _) = harness_with(evs, ViewMode::Grid, theme, true, 1.0);
            h.set_size(egui::vec2(width, 800.0));
            h.run_steps(2);
            h.state_mut().as_mut().unwrap().settings.nightly_enabled = true;
            h.run_steps(6);
            let top = |h: &Harness<'static, Option<LauncherUi>>, label: &str| {
                h.query_all_by_label(label)
                    .map(|node| node.rect())
                    .min_by(|a, b| a.top().total_cmp(&b.top()))
                    .unwrap_or_else(|| panic!("{label} missing at {width}"))
            };
            let controls = [
                ("Settings", top(&h, "Settings")),
                ("bell", top(&h, "Announcements, 1 unread")),
                ("Apps", top(&h, "Apps")),
                ("Nightly", top(&h, "Nightly")),
            ];
            for (name, rect) in &controls {
                assert!(rect.left() >= 0.0 && rect.right() <= width + 0.5, "{name} is clipped at {width}: {rect:?}");
                assert!(rect.width() > 1.0, "{name} has no room at {width}: {rect:?}");
            }
            for (i, (a, ra)) in controls.iter().enumerate() {
                for (b, rb) in &controls[i + 1..] {
                    // The bell and gear are a joined pair: they share their 1-point edge.
                    assert!(!ra.shrink(1.0).intersects(rb.shrink(1.0)), "{a} overlaps {b} at {width}: {ra:?} {rb:?}");
                }
            }
            let bell = controls[1].1;
            // An inline search field stops short of the bell instead of running into it.
            if let Some(search) = h.query_all_by_label("Search apps").map(|n| n.rect()).find(|r| r.center().y < bell.bottom()) {
                assert!(search.right() + 8.0 <= bell.left(), "search runs into the bell at {width}: {search:?} {bell:?}");
            }
            let name = format!("header-{}-{}", if theme == egui::Theme::Dark { "dark" } else { "light" }, width as u32);
            snapshot(&mut h, &name);
        }
    }
}

/// Wide Settings renders in-page with three non-overlapping columns (category rail, body, and
/// right-side context cards) instead of a modal dialog.
#[test]
fn wide_settings_columns_are_about_the_same_height() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1180.0, 4000.0));
    h.run_steps(8);
    h.get_by_label("Settings").click();
    h.run_steps(8);
    assert_eq!(h.query_all_by_role(egui::accesskit::Role::Dialog).count(), 0, "Settings is an in-page route, not a modal");
    let rail = h.get_by_role_and_label(egui::accesskit::Role::Button, "General").rect();
    let body = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Language").rect();
    let aside = h.get_by_label("Quit ArtCraft Launcher").rect();
    assert!(rail.right() < body.left() && body.right() < aside.left(), "rail {rail:?}, body {body:?}, aside {aside:?}");
    assert!(aside.right() <= 1180.0, "aside stays inside window: {aside:?}");
    h.check_accessibility();
    snapshot(&mut h, "settings-wide-columns");
}

/// Without app management (the web build) the right column would have nothing in it, so wide
/// Settings is one column: every switch starts at the same left edge.
#[test]
fn settings_without_app_management_is_one_column() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, false);
    h.set_size(egui::vec2(1180.0, 4000.0));
    h.run_steps(8);
    h.get_by_label("Settings").click();
    h.run_steps(8);
    let mut edges: Vec<i64> = h
        .root()
        .children_recursive()
        .filter(|node| node.accesskit_node().role() == egui::accesskit::Role::Switch)
        .filter_map(|node| node.accesskit_node().bounding_box().map(|rect| rect.x0.round() as i64))
        .collect();
    edges.dedup();
    assert!(!edges.is_empty() && edges.iter().all(|x| *x == edges[0]), "switches start at {edges:?}");
}

/// An official app with no stable release stays hidden from the Stable tab both while Developer
/// Builds are off and after Developer Builds are enabled (it belongs only in Developer Builds).
#[test]
fn nightly_only_app_is_hidden_from_stable_even_when_nightly_enabled() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1180.0, 2600.0));
    h.run_steps(6);
    {
        let ui = h.state().as_ref().expect("launcher state");
        assert!(!ui.settings.nightly_enabled);
        assert!(!ui.visible_ids_for_test().contains(&"soundcraft"), "soundcraft has no stable release and must be hidden while nightly is off");
    }
    assert_eq!(h.query_all_by_label("Nightly only").count(), 0);

    // Enabling Developer Builds still keeps nightly-only apps out of the Stable tab.
    if let Some(ui) = h.state_mut().as_mut() {
        ui.settings.nightly_enabled = true;
    }
    h.run_steps(6);
    {
        let ui = h.state().as_ref().expect("launcher state");
        assert!(!ui.visible_ids_for_test().contains(&"soundcraft"), "soundcraft must stay hidden from Stable even when Developer Builds are enabled");
    }
    assert_eq!(h.query_all_by_label("Nightly only").count(), 0);
    assert_eq!(h.query_all_by_label("Available in Developer Builds").count(), 0);
}

#[test]
fn search_shortcut_finds_an_app_by_subsequence() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert!(field.accesskit_node().is_focused());
    field.type_text("txtur");
    h.run_steps(3);
    assert!(h.state().as_ref().unwrap().visible_ids_for_test().contains(&"texturecraft"));
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: TextureCraft");
}

/// Cmd+K behind an open Extension Details dialog leaves focus in the dialog: the search behind it
/// neither takes focus nor opens its results.
#[test]
fn search_shortcut_stays_off_behind_extension_details() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    let launcher = h.state_mut().as_mut().expect("launcher");
    launcher.set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    launcher.preview_extensions(
        serde_json::from_value(serde_json::json!({"items":[{"name":"Proof","summary":"Example","path_slug":"proof",
            "namespace":{"handle":"example","display_name":"Example"},"compatibility":[{"host":"photocraft"}]}]}))
        .expect("catalog"),
        vec![],
    );
    launcher.preview_route(&ctx, "/extensions/discover").expect("discovery");
    h.run_steps(4);
    h.get_by_label("Proof").click();
    h.run_steps(4);
    assert!(h.query_all_by_role(egui::accesskit::Role::Dialog).count() > 0, "clicking the listing must open its details");
    // A query in the field: the results would show as soon as the search opens.
    h.state_mut().as_mut().expect("launcher").set_search_for_test("Proof");
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(3);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert!(!field.accesskit_node().is_focused(), "Cmd+K must not move focus behind the dialog");
    assert!(search_results(&h).is_none(), "Cmd+K must not open the results behind the dialog");
}

/// Where the search results popup is, when it is open: the node named like the field that is not
/// the field.
fn search_results(h: &Harness<'static, Option<LauncherUi>>) -> Option<egui::Rect> {
    h.query_all_by_label("Search apps").find(|n| n.accesskit_node().role() != egui::accesskit::Role::TextInput).map(|n| n.rect())
}

/// The search popup's toggle buttons under the field, as (label, on, height): the scope buttons
/// in its heading row and the result rows.
fn search_popup_toggles(h: &Harness<'static, Option<LauncherUi>>, field_rect: egui::Rect) -> Vec<(String, bool, f32)> {
    h.query_all_by_role(egui::accesskit::Role::Button)
        .filter(|n| n.accesskit_node().toggled().is_some() && n.rect().top() >= field_rect.bottom() && n.rect().left() >= field_rect.left() - 1.0)
        .map(|n| {
            let node = n.accesskit_node();
            (node.label().unwrap_or_default(), node.toggled() == Some(egui::accesskit::Toggled::True), n.rect().height())
        })
        .collect()
}

/// `apps:` before the query searches only apps and lists more of them than the mixed list does.
#[test]
fn search_scope_prefix_lists_more_results_from_one_section() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    let field_rect = field.rect();
    field.type_text("craft");
    h.run_steps(4);
    // A result row is taller than a scope button.
    let rows = |h: &Harness<'static, Option<LauncherUi>>| {
        let toggles = search_popup_toggles(h, field_rect);
        let tallest = toggles.iter().map(|t| t.2).fold(0.0, f32::max);
        toggles.into_iter().filter(|t| t.2 >= tallest - 1.0).count()
    };
    let mixed = rows(&h);
    h.state_mut().as_mut().unwrap().set_search_for_test("apps: craft");
    h.run_steps(4);
    let scoped = rows(&h);
    assert!(scoped > mixed, "the scoped list ({scoped}) must be longer than the mixed one ({mixed})");
    let on: Vec<_> = search_popup_toggles(&h, field_rect).into_iter().filter(|t| t.1 && t.0 == "Apps").collect();
    assert_eq!(on.len(), 1, "the Apps scope button must show as on");
}

/// The search shortcut on an empty field already shows the scope buttons, with no results yet.
#[test]
fn search_shortcut_shows_the_scope_buttons_before_any_text() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(4);
    let field_rect = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").rect();
    let toggles = search_popup_toggles(&h, field_rect);
    assert!(toggles.iter().any(|t| t.0 == "Apps"), "the scope buttons must show: {toggles:?}");
    assert!(toggles.iter().all(|t| ["All", "Apps", "Fonts", "Extensions"].contains(&t.0.as_str())), "no result is listed yet: {toggles:?}");
}

/// A scope button writes its scope into the field and leaves the keyboard there; All removes
/// the scope. A query scoped to another section does not filter the app cards.
#[test]
fn search_scope_button_scopes_the_query_and_keeps_the_field_focused() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    let all_apps = h.state().as_ref().unwrap().visible_ids_for_test().len();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    let field_rect = field.rect();
    field.type_text("txtur");
    h.run_steps(4);
    let press = |h: &mut Harness<'static, Option<LauncherUi>>, scope: &str| {
        h.query_all_by_role_and_label(egui::accesskit::Role::Button, scope)
            .find(|n| n.accesskit_node().toggled().is_some() && n.rect().top() >= field_rect.bottom())
            .expect("the scope button in the results")
            .click();
        h.run_steps(4);
    };
    press(&mut h, "Fonts");
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert!(field.accesskit_node().is_focused(), "the field keeps the keyboard after a scope button");
    assert_eq!(field.accesskit_node().value().as_deref(), Some("fonts: txtur"));
    assert!(search_popup_toggles(&h, field_rect).iter().all(|t| t.0 != "TextureCraft"), "a fonts search lists no app");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().visible_ids_for_test().len(), all_apps, "a fonts query must not hide app cards");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(3);
    press(&mut h, "All");
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert_eq!(field.accesskit_node().value().as_deref(), Some("txtur"));
}

/// A scope keyword this build does not offer is plain query text for the app cards too, as it is
/// in the results.
#[test]
fn search_scope_the_build_does_not_offer_still_filters_the_app_cards() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    let ui = h.state_mut().as_mut().unwrap();
    ui.set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    ui.set_search_for_test("plugins: no-such-app");
    let offered = ui.visible_ids_for_test().len();
    ui.set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags::default());
    let not_offered = ui.visible_ids_for_test().len();
    assert!(not_offered < offered, "without Extensions the text is a query ({not_offered} cards), with it a scope ({offered})");
}

/// Opens the search with Extensions on and types `plugins: dark`, with no catalogue held yet.
fn search_plugins_for_dark(h: &mut Harness<'static, Option<LauncherUi>>) {
    h.run_steps(4);
    let launcher = h.state_mut().as_mut().expect("launcher");
    launcher.set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("plugins: dark");
    h.run_steps(4);
}

/// A catalogue page with the one listing "Dark Ink".
fn dark_ink_catalog() -> artcraft_launcher_core::extensions::CatalogPage {
    serde_json::from_value(serde_json::json!({"items":[{"name":"Dark Ink","summary":"Example","path_slug":"dark-ink",
        "namespace":{"handle":"example","display_name":"Example"},"compatibility":[{"host":"photocraft"}]}]}))
    .expect("catalog")
}

/// The Extensions scope opened before the catalogue's first page has arrived is still loading,
/// not "No matching extensions". The listings are searched once the page lands.
#[test]
fn search_scoped_to_extensions_waits_for_the_catalogue() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    let (reply, held) = std::sync::mpsc::channel();
    CATALOG_REPLY.set(Some(held));
    search_plugins_for_dark(&mut h);
    assert!(h.query_by_label("No matching extensions").is_none(), "a catalogue that is still loading is not yet \"no match\"");
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Button, "Retry").is_none(), "loading is not a failure");

    reply.send(Ok(dark_ink_catalog())).expect("the catalogue request is waiting");
    h.run_steps(6);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Button, "Dark Ink").is_some(), "the listing must show once the page lands");
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert!(field.accesskit_node().is_focused(), "a catalogue that arrives must not take the keyboard from the field");
}

/// A catalogue that could not be read is not "no matching extensions": the Extensions scope says
/// why. Retry asks again, lists what then arrives and leaves the keyboard in the field.
#[test]
fn search_scoped_to_extensions_shows_a_failed_catalogue_with_retry() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    search_plugins_for_dark(&mut h);
    assert!(h.query_by_label("No matching extensions").is_none(), "a catalogue that failed to load is not \"no match\"");
    assert!(h.query_by_label("offline").is_some(), "the results must say why the catalogue is missing");

    let (reply, held) = std::sync::mpsc::channel();
    reply.send(Ok(dark_ink_catalog())).expect("the reply is held");
    CATALOG_REPLY.set(Some(held));
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Retry").click();
    h.run_steps(6);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Button, "Dark Ink").is_some(), "Retry must load and list the catalogue");
    assert!(h.query_by_label("offline").is_none(), "the failure must clear once the catalogue is read");
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert!(field.accesskit_node().is_focused(), "Retry must leave the keyboard in the field");
}

/// A catalogue that could not be read shows with Retry in the mixed list too, above the results
/// the other sections found.
#[test]
fn search_mixed_list_shows_a_failed_catalogue_above_other_results() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    let launcher = h.state_mut().as_mut().expect("launcher");
    launcher.set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    let field_rect = field.rect();
    field.type_text("craft");
    h.run_steps(6);
    let scopes = ["All", "Apps", "Fonts", "Extensions"];
    assert!(search_popup_toggles(&h, field_rect).iter().any(|t| !scopes.contains(&t.0.as_str())), "the apps that match must still list");
    assert!(h.query_by_label("offline").is_some(), "the list must say why Extensions is missing");
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Button, "Retry").is_some(), "Retry must be offered beside other results");
}

/// A first catalogue page with the one listing "Light Ink" and more to come after it.
fn light_ink_first_page() -> artcraft_launcher_core::extensions::CatalogPage {
    serde_json::from_value(serde_json::json!({"items":[{"name":"Light Ink","summary":"Example","path_slug":"light-ink",
        "namespace":{"handle":"example","display_name":"Example"},"compatibility":[{"host":"photocraft"}]}],"next_offset":1}))
    .expect("catalog")
}

/// The search status a screen reader is told without the focus moving: the text of the live node
/// that holds `text`. A label on screen keeps its text as the node's value.
fn search_said(h: &Harness<'static, Option<LauncherUi>>, text: &str) -> Option<String> {
    h.query_all_by_label_contains(text)
        .find(|n| n.accesskit_node().live() == egui::accesskit::Live::Polite)
        .and_then(|n| n.accesskit_node().label().or_else(|| n.accesskit_node().value()))
}

/// A listing on a later catalogue page is not "No matching extensions" while that page is still
/// on its way: the results keep loading, and list it once the page lands.
#[test]
fn search_scoped_to_extensions_waits_for_later_catalogue_pages() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    let (first, held) = std::sync::mpsc::channel();
    CATALOG_REPLY.set(Some(held));
    search_plugins_for_dark(&mut h);
    let (second, held) = std::sync::mpsc::channel();
    CATALOG_REPLY.set(Some(held));
    first.send(Ok(light_ink_first_page())).expect("the first request is waiting");
    h.run_steps(6);
    assert!(h.query_by_label("No matching extensions").is_none(), "a catalogue with pages still to come is not yet \"no match\"");
    assert!(search_said(&h, "Loading").is_some(), "the wait must be said to a screen reader");

    second.send(Ok(dark_ink_catalog())).expect("the second request is waiting");
    h.run_steps(6);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Button, "Dark Ink").is_some(), "the listing must show once its page lands");
}

/// A catalogue that stopped loading part way was not searched whole, so nothing found is not
/// "No matching extensions": the results say why, with Retry.
#[test]
fn search_scoped_to_extensions_says_when_only_part_of_the_catalogue_loaded() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    let (first, held) = std::sync::mpsc::channel();
    first.send(Ok(light_ink_first_page())).expect("the reply is held");
    CATALOG_REPLY.set(Some(held));
    search_plugins_for_dark(&mut h);
    h.run_steps(4);
    assert!(h.query_by_label("No matching extensions").is_none(), "a catalogue read in part is not \"no match\"");
    assert!(search_said(&h, "offline").is_some(), "the results must say why the rest is missing, to a screen reader too");
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Button, "Retry").is_some(), "Retry must be offered");
}

/// The keyboard stays in the field while the results change, so a screen reader is told the
/// outcome through a live region: how many results there are, and when there are none.
#[test]
fn search_results_are_said_to_a_screen_reader_as_they_change() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    assert!(search_said(&h, "Results").is_none(), "an empty field lists nothing, so there is nothing to say");
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("craft");
    h.run_steps(4);
    let mixed = search_said(&h, "Results").expect("the count of results must be a live region");
    h.state_mut().as_mut().unwrap().set_search_for_test("apps: craft");
    h.run_steps(4);
    let scoped = search_said(&h, "Results").expect("the count of results must be a live region");
    assert_ne!(mixed, scoped, "a longer list must be said with its own count");
    h.state_mut().as_mut().unwrap().set_search_for_test("apps: no-such-app");
    h.run_steps(4);
    assert!(search_said(&h, "Results").is_none(), "no result is not a count");
    assert!(search_said(&h, "No apps match").is_some(), "no match must be a live region");
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert!(field.accesskit_node().is_focused(), "the keyboard stays in the field throughout");
}

/// Enter on the scope button that is already on changes nothing, and the keyboard goes back to
/// the field so typing goes on.
#[test]
fn search_scope_button_already_on_returns_the_keyboard_after_enter() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    let field_rect = field.rect();
    field.type_text("apps: craft");
    h.run_steps(4);
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "Apps")
        .find(|n| n.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True) && n.rect().top() >= field_rect.bottom())
        .expect("the Apps scope button, on")
        .focus();
    h.run_steps(2);
    assert!(!h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").accesskit_node().is_focused(), "the button has the keyboard");
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert!(field.accesskit_node().is_focused(), "Enter on the scope already on gives the keyboard back to the field");
    assert_eq!(field.accesskit_node().value().as_deref(), Some("apps: craft"));
}

/// A press on the scope button that is already on changes nothing, and the keyboard stays in the
/// field so typing goes on.
#[test]
fn search_scope_button_already_on_keeps_the_keyboard_in_the_field() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    let field_rect = field.rect();
    field.type_text("apps: craft");
    h.run_steps(4);
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "Apps")
        .find(|n| n.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True) && n.rect().top() >= field_rect.bottom())
        .expect("the Apps scope button, on")
        .click();
    h.run_steps(4);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert!(field.accesskit_node().is_focused(), "the field keeps the keyboard after a press on the scope already on");
    assert_eq!(field.accesskit_node().value().as_deref(), Some("apps: craft"));
}

/// Enter on a search result that Tab focused opens that result, not the highlighted first match.
#[test]
fn search_enter_opens_the_result_focused_with_tab() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    let field_rect = field.rect();
    field.type_text("craft");
    h.run_steps(4);
    // Result rows are the toggle buttons under the field, after the scope buttons in the popup's
    // heading; the highlighted one is toggled on.
    let rows = |h: &Harness<'static, Option<LauncherUi>>| {
        h.query_all_by_role(egui::accesskit::Role::Button)
            .filter(|n| n.accesskit_node().toggled().is_some() && n.rect().top() >= field_rect.bottom() && n.rect().left() >= field_rect.left() - 1.0)
            .filter(|n| !["All", "Apps", "Fonts", "Extensions"].contains(&n.accesskit_node().label().unwrap_or_default().as_str()))
            .map(|n| {
                let node = n.accesskit_node();
                (node.label().unwrap_or_default(), node.toggled() == Some(egui::accesskit::Toggled::True), node.is_focused())
            })
            .collect::<Vec<_>>()
    };
    let before = rows(&h);
    assert!(before.len() >= 2, "the query must list several results: {before:?}");
    let highlighted = before.iter().find(|r| r.1).map(|r| r.0.clone()).expect("a highlighted result");
    let mut focused = None;
    for _ in 0..6 {
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        focused = rows(&h).into_iter().find(|r| r.2).map(|r| r.0);
        if focused.as_ref().is_some_and(|l| *l != highlighted) {
            break;
        }
    }
    let focused = focused.expect("Tab must focus a search result");
    assert_ne!(focused, highlighted, "Tab must reach a result other than the highlighted one");
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, &format!("App details: {focused}"));
}

/// Enter while keyboard focus is on a control outside the search does not open the highlighted
/// result; Enter from the field still opens it.
#[test]
fn search_enter_with_focus_elsewhere_opens_nothing() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("craft");
    h.run_steps(4);
    let dialogs = |h: &Harness<'static, Option<LauncherUi>>| {
        h.query_all_by_role(egui::accesskit::Role::Dialog)
            .filter(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with("App details")))
            .count()
    };
    h.ctx.memory_mut(|m| m.request_focus(egui::Id::unique("a control after the search")));
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert_eq!(dialogs(&h), 0, "Enter on another control must not open a search result");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("craft");
    h.run_steps(4);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert_eq!(dialogs(&h), 1, "Enter in the field must open the highlighted result");
}

/// Cmd+K after an arrow key moved focus to a result puts focus back in the field, and the query
/// can be edited again.
#[test]
fn search_shortcut_refocuses_the_field_after_arrow_navigation() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("craft");
    h.run_steps(4);
    let focused_row = |h: &Harness<'static, Option<LauncherUi>>| {
        h.query_all_by_role(egui::accesskit::Role::Button)
            .find(|n| n.accesskit_node().toggled().is_some() && n.accesskit_node().is_focused())
            .map(|n| n.accesskit_node().label().unwrap_or_default())
    };
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(3);
    let first = focused_row(&h).expect("the arrow key must move focus to a result");
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(3);
    let second = focused_row(&h).expect("the second result has focus");
    assert_ne!(first, second, "the second Down must move to another result");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(4);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert!(field.accesskit_node().is_focused(), "Cmd+K must keep focus in the field");
    // Down from the field resumes at the highlighted result instead of the first one.
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(3);
    assert_eq!(focused_row(&h), Some(second), "Down must resume at the highlighted result");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(4);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert!(field.accesskit_node().is_focused(), "Cmd+K must return focus to the field");
    field.type_text("x");
    h.run_steps(3);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    assert_eq!(field.accesskit_node().value().as_deref(), Some("craftx"));
}

/// Tab from the last search result moves focus out of the search and closes the results.
#[test]
fn search_results_close_when_tab_leaves_the_last_result() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1200.0, 500.0));
    // The bundled fonts have no "↵" for the active row's Open badge; the app draws tofu for it.
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("craft");
    h.run_steps(4);
    // Font hits that join during the Down presses below would leave the focus short of the last result.
    wait_for_fonts(&mut h);
    assert!(search_results(&h).is_some(), "the results must be open");
    for _ in 0..40 {
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(3);
    }
    assert!(search_results(&h).is_some(), "the results must be open on the last row");
    h.key_press(egui::Key::Tab);
    h.run_steps(4);
    assert!(search_results(&h).is_none(), "Tab past the last result must close the results");
}

/// In the shortest window the global search keeps every result group below the field and the
/// results inside the window: the results scroll, and arrow keys bring the active row into view.
#[test]
fn global_search_results_scroll_inside_a_short_window() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1200.0, 500.0));
    // The bundled fonts have no "↵" for the active row's Open badge; the app draws tofu for it.
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(4);
    let launcher = h.state_mut().as_mut().expect("launcher");
    launcher.set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    launcher.preview_font_library(
        serde_json::from_value(serde_json::json!([
            {"family":"Craft Serif One","category":"Serif","stylesCount":1,"variable":false,"source":"Local","script":"Latin"},
            {"family":"Craft Serif Two","category":"Serif","stylesCount":1,"variable":false,"source":"Local","script":"Latin"},
            {"family":"Craft Serif Three","category":"Serif","stylesCount":1,"variable":false,"source":"Local","script":"Latin"}
        ]))
        .expect("font fixture"),
    );
    let item = |name: &str| {
        serde_json::json!({"name":name,"summary":"Example","path_slug":name,
        "namespace":{"handle":"example","display_name":"Example"},"compatibility":[{"host":"photocraft"}]})
    };
    launcher.preview_extensions(
        serde_json::from_value(serde_json::json!({"items":[item("Craft Ext One"),item("Craft Ext Two"),item("Craft Ext Three")]})).expect("catalog"),
        vec![],
    );
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    let field_bottom = field.rect().bottom();
    field.type_text("Craft Serif One");
    h.run_steps(4);
    let narrow = search_results(&h).expect("the results are open");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("craft");
    h.run_steps(4);
    let results = search_results(&h).expect("the results are open");
    assert!(results.bottom() <= 500.0, "the results run off the window: {results:?}");
    assert!(results.bottom() > narrow.bottom() + 52.0, "broader results must grow the viewport: {narrow:?} -> {results:?}");
    assert!(results.bottom() >= 500.0 - 32.0, "results must use the room below the field: {results:?}");
    let first = h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Serif One").rect();
    assert!(first.top() >= field_bottom, "results cover the search field: {first:?}");
    let in_view = |rect: egui::Rect| rect.top() >= field_bottom && rect.bottom() <= results.bottom();
    // The first press focuses the first row; the rest move down and stop at the last one.
    for _ in 0..12 {
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(3);
    }
    // Equal ranks sort by name, so "Craft Ext Two" is the last result.
    let last = h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Two");
    assert!(last.accesskit_node().is_focused(), "the last result must have keyboard focus");
    assert!(in_view(last.rect()), "the active last row is out of view: {:?}, results {results:?}", last.rect());
    // Reopening the search starts at the top again, with the first result in view.
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(4);
    let last = h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Two").rect();
    assert!(!in_view(last), "reopened results keep the old scroll position: {last:?}");
    for _ in 0..12 {
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(3);
    }
    let last = h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Two");
    assert!(last.accesskit_node().is_focused(), "the last result must have keyboard focus before scrolling");
    let last_before = last.rect();
    h.event(egui::Event::PointerMoved(last_before.center()));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 1000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(30);
    let last = h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Two");
    assert!(last.accesskit_node().is_focused(), "wheel scrolling must keep the keyboard target");
    assert!(!in_view(last.rect()), "wheel scrolling must hide the keyboard target: {:?}", last.rect());
    h.key_press(egui::Key::Enter);
    h.run_steps(30);
    let last = h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Two");
    assert!(in_view(last.rect()), "Enter must reveal the keyboard target before opening it: {:?}", last.rect());
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert!(search_results(&h).is_none(), "Enter on a visible target must open it and close the results");
}

/// Waits until the fonts the header search started reading are in: their hits join the results then.
fn wait_for_fonts(h: &mut Harness<'static, Option<LauncherUi>>) {
    for _ in 0..2000 {
        if h.state().as_ref().is_none_or(|l| !l.loading_fonts()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.run_steps(2);
    }
    assert!(h.state().as_ref().is_some_and(|l| !l.loading_fonts()), "the fonts never finished loading");
}

/// Font hits arrive after the other results. A result that joins the list above the focused one
/// must not move the keyboard focus to another result.
#[test]
fn global_search_keeps_the_keyboard_focus_on_its_result_when_another_joins_above_it() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1200.0, 700.0));
    h.run_steps(4);
    let item = |name: &str| {
        serde_json::json!({"name":name,"summary":"Example","path_slug":name,
        "namespace":{"handle":"example","display_name":"Example"},"compatibility":[{"host":"photocraft"}]})
    };
    let catalog = |names: &[&str]| -> Vec<serde_json::Value> { names.iter().map(|name| item(name)).collect() };
    let launcher = h.state_mut().as_mut().expect("launcher");
    launcher.set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    launcher.preview_extensions(
        serde_json::from_value(serde_json::json!({"items": catalog(&["Craft Ext One", "Craft Ext Two"])})).expect("catalog"),
        vec![],
    );
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("craft");
    h.run_steps(4);
    wait_for_fonts(&mut h);
    for _ in 0..40 {
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(3);
    }
    assert!(
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Two").accesskit_node().is_focused(),
        "the last result must have keyboard focus"
    );

    // Equal ranks sort by name, so this one joins the list above the focused result.
    let launcher = h.state_mut().as_mut().expect("launcher");
    launcher.preview_extensions(
        serde_json::from_value(serde_json::json!({"items": catalog(&["Craft Ext Alpha", "Craft Ext One", "Craft Ext Two"])})).expect("catalog"),
        vec![],
    );
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Alpha");
    assert!(
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Two").accesskit_node().is_focused(),
        "the focus moved to another result"
    );
}

/// A font store whose indexes are read only once the test lets them be, so the header search
/// stays in its loading state until then. Nothing else is asked of it.
struct HeldFontStore(std::sync::Mutex<std::sync::mpsc::Receiver<()>>);

impl craft_font_manager::store::PreviewStore for HeldFontStore {}

impl craft_font_manager::store::Installer for HeldFontStore {
    fn downloads_allowed(&self) -> bool {
        false
    }
    fn allow_downloads(&self, allowed: bool) -> Result<(), craft_font_manager::store::StoreError> {
        craft_font_manager::store::NoStore.allow_downloads(allowed)
    }
    fn install(
        &self,
        index: &craft_font_manager::index::Index,
        family: &craft_font_manager::index::Family,
        progress: &mut dyn FnMut(craft_font_manager::store::Progress),
    ) -> Result<(), craft_font_manager::store::StoreError> {
        craft_font_manager::store::NoStore.install(index, family, progress)
    }
    fn install_file(
        &self,
        index: &craft_font_manager::index::Index,
        family: &craft_font_manager::index::Family,
        path: &str,
        progress: &mut dyn FnMut(craft_font_manager::store::Progress),
    ) -> Result<(), craft_font_manager::store::StoreError> {
        craft_font_manager::store::NoStore.install_file(index, family, path, progress)
    }
    fn remove(&self, request: &craft_font_manager::store::RemoveRequest) -> Result<(), craft_font_manager::store::StoreError> {
        craft_font_manager::store::NoStore.remove(request)
    }
    fn download(
        &self,
        index: &craft_font_manager::index::Index,
        family: &craft_font_manager::index::Family,
        progress: &mut dyn FnMut(craft_font_manager::store::Progress),
    ) -> Result<Vec<craft_font_manager::store::Downloaded>, craft_font_manager::store::StoreError> {
        craft_font_manager::store::NoStore.download(index, family, progress)
    }
    fn indexes(&self) -> Result<craft_font_manager::index::Index, craft_font_manager::store::StoreError> {
        // A test that ended early dropped its end: the read goes on, so its thread ends too.
        if let Ok(held) = self.0.lock() {
            let _ = held.recv();
        }
        craft_font_manager::index::bundled().map_err(|e| craft_font_manager::store::StoreError::new(e.to_string()))
    }
}

/// The Fonts scope opened while the font indexes are still being read shows that it is loading,
/// not "No fonts found". Once the read ends the fonts are listed, the keyboard is still in the
/// field, and Down moves it to a font.
#[test]
fn search_scoped_to_fonts_waits_for_the_fonts_and_keeps_the_keyboard_in_the_field() {
    use craft_font_manager::craft_font_catalog::Os as FontOs;
    use craft_font_manager::store::Installer;
    use craft_font_manager::{Catalog, FontEnv, Options};
    use std::sync::Arc;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    let (release, held) = std::sync::mpsc::channel();
    let store: Arc<dyn Installer> = Arc::new(HeldFontStore(std::sync::Mutex::new(held)));
    let catalog = Catalog::new(FontEnv { os: FontOs::None, ..Default::default() }).with_font_service(false);
    let index = craft_font_manager::index::bundled().map_err(|e| e.to_string());
    h.state_mut().as_mut().expect("launcher").use_font_options(Options::new(Arc::new(catalog), store, index));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    let field_rect = field.rect();
    field.type_text("fonts:");
    h.run_steps(4);
    // Result rows are the toggle buttons under the field that are not scope buttons.
    let rows = |h: &Harness<'static, Option<LauncherUi>>| {
        h.query_all_by_role(egui::accesskit::Role::Button)
            .filter(|n| n.accesskit_node().toggled().is_some() && n.rect().top() >= field_rect.bottom() && n.rect().left() >= field_rect.left() - 1.0)
            .filter(|n| !["All", "Apps", "Fonts", "Extensions"].contains(&n.accesskit_node().label().unwrap_or_default().as_str()))
            .map(|n| (n.accesskit_node().label().unwrap_or_default(), n.accesskit_node().is_focused()))
            .collect::<Vec<_>>()
    };
    let field_focused = |h: &Harness<'static, Option<LauncherUi>>| {
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").accesskit_node().is_focused()
    };

    assert!(h.state().as_ref().is_some_and(LauncherUi::loading_fonts), "the search must have started reading the fonts");
    assert!(h.query_by_label("No fonts found").is_none(), "fonts that are still being read are not yet \"none found\"");
    assert!(rows(&h).is_empty(), "no font can be listed before the indexes are read: {:?}", rows(&h));
    assert!(field_focused(&h), "the field must keep the keyboard while the fonts load");

    release.send(()).expect("the index read is waiting");
    wait_for_fonts(&mut h);
    h.run_steps(4);
    let listed = rows(&h);
    assert!(!listed.is_empty(), "the fonts must be listed once they are read");
    assert!(h.query_by_label("No fonts found").is_none());
    assert!(field_focused(&h), "fonts that arrive must not take the keyboard from the field");
    assert!(listed.iter().all(|row| !row.1), "no result takes the keyboard by itself: {listed:?}");
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(3);
    assert!(rows(&h).iter().any(|row| row.1), "Down must move the keyboard to a font: {:?}", rows(&h));
}

/// Up and Enter in one frame open the visible result Up selected when the focused result was
/// scrolled out of view.
#[test]
fn global_search_up_and_enter_open_a_visible_result_from_a_hidden_focused_one() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1200.0, 500.0));
    // The bundled fonts have no "↵" for the active row's Open badge; the app draws tofu for it.
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(4);
    let launcher = h.state_mut().as_mut().expect("launcher");
    let item = |name: &str| {
        serde_json::json!({"name":name,"summary":"Example","path_slug":name,
        "namespace":{"handle":"example","display_name":"Example"},"compatibility":[{"host":"photocraft"}]})
    };
    launcher.set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    launcher.preview_extensions(
        serde_json::from_value(serde_json::json!({"items":[item("Craft Ext One"),item("Craft Ext Two"),item("Craft Ext Three")]})).expect("catalog"),
        vec![],
    );
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
    let field_bottom = field.rect().bottom();
    field.type_text("craft");
    h.run_steps(4);
    // The font hits join the results once their read ends: wait, so the list no longer changes.
    wait_for_fonts(&mut h);
    let results = search_results(&h).expect("the results are open");
    let in_view = |rect: egui::Rect| rect.top() >= field_bottom && rect.bottom() <= results.bottom();
    for _ in 0..40 {
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(3);
    }
    // Equal ranks sort by name, so "Craft Ext Two" is the last result and "Craft Ext Three" the one before it.
    let last = h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Two");
    assert!(last.accesskit_node().is_focused(), "the last result must have keyboard focus");
    let last_rect = last.rect();
    h.event(egui::Event::PointerMoved(last_rect.center()));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, last_rect.height() + 4.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(30);
    let last = h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Two");
    assert!(last.accesskit_node().is_focused(), "wheel scrolling must keep the keyboard target");
    assert!(!in_view(last.rect()), "wheel scrolling must hide the keyboard target: {:?}", last.rect());
    let previous = h.get_by_role_and_label(egui::accesskit::Role::Button, "Craft Ext Three").rect();
    assert!(in_view(previous), "the result before the keyboard target must stay in view: {previous:?}");
    for key in [egui::Key::ArrowUp, egui::Key::Enter] {
        h.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
    }
    h.step();
    h.run_steps(4);
    assert!(search_results(&h).is_none(), "Up and Enter must open the visible result and close the results");
    assert_eq!(h.state().as_ref().expect("launcher").page(), artcraft_launcher_ui_egui::Page::Extensions, "the opened result must be an extension");
    assert_eq!(
        h.state().as_ref().expect("launcher").drawn(),
        artcraft_launcher_ui_egui::Drawn::Page(artcraft_launcher_ui_egui::Page::Extensions),
        "and Extensions is what the pass drew"
    );
    // The Extensions page shows the opened extension's name as its filter chip.
    let chip = |name: &str| h.query_by_role_and_label(egui::accesskit::Role::Button, &format!("{name} ×")).is_some();
    assert!(chip("Craft Ext Three"), "the opened result must be the extension Up selected");
    assert!(!chip("Craft Ext Two") && !chip("Craft Ext One"), "only the extension Up selected must be the filter");
}

#[test]
fn font_preview_size_slider_updates_the_point_readout_with_keyboard() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1348.0, 844.0));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    let launcher = h.state_mut().as_mut().expect("launcher");
    launcher.preview_font_library(Vec::new());
    launcher.preview_route(&ctx, "/fonts?view=grid").expect("font grid");
    h.run_steps(4);
    let label = h.get_by_role_and_label(egui::accesskit::Role::Label, "Size").rect();
    let value = h.get_by_label("28 pt").rect();
    let slider = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Size");
    assert!(label.right() <= slider.rect().left() && slider.rect().right() <= value.left());
    slider.focus();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    h.get_by_label("29 pt");
    assert_eq!(h.state().as_ref().expect("launcher").settings.fonts.size, 29);
}

#[test]
fn font_grid_shows_three_specimens_across_at_reference_width() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1348.0, 844.0));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    let launcher = h.state_mut().as_mut().expect("launcher");
    let families = ["Specimen One", "Specimen Two", "Specimen Three", "Specimen Four"]
        .map(|name| serde_json::json!({"family": name, "category": "Serif", "stylesCount": 1, "variable": false, "source": "Local"}));
    launcher.preview_font_library(serde_json::from_value(serde_json::json!(families)).expect("font fixture"));
    launcher.preview_route(&ctx, "/fonts?view=grid").expect("font grid");
    h.run_steps(4);
    let first = h.get_by_label("Specimen One").rect();
    let second = h.get_by_label("Specimen Two").rect();
    let third = h.get_by_label("Specimen Three").rect();
    let fourth = h.get_by_label("Specimen Four").rect();
    assert!(first.right() < second.left() && second.right() < third.left());
    assert!((first.top() - third.top()).abs() < 1.0);
    assert!(fourth.top() > first.bottom() && (fourth.left() - first.left()).abs() < 1.0);
}

#[test]
fn font_grid_filter_survives_closing_the_popover_and_can_be_cleared() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    let launcher = h.state_mut().as_mut().expect("launcher");
    launcher.preview_font_library(
        serde_json::from_value(serde_json::json!([
            {"family":"Example Variable","category":"Serif","stylesCount":3,"variable":true,"source":"Local","script":"Latin"},
            {"family":"Example Fixed","category":"Serif","stylesCount":1,"variable":false,"source":"Local","script":"Latin"}
        ]))
        .expect("font fixture"),
    );
    launcher.preview_route(&ctx, "/fonts?view=grid").expect("font grid");
    h.run_steps(4);
    h.get_by_label("Filters").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Switch, "Variable fonts only").click();
    h.run_steps(3);
    h.get_by_label("Done").click();
    h.run_steps(3);
    assert!(h.query_by_label("Favorites · Example Fixed").is_none());
    h.get_by_label("Favorites · Example Variable");
    h.get_by_label("Filters · 1");
    h.get_by_label("1 of 2 fonts");
    h.get_by_label("Clear all").click();
    h.run_steps(3);
    h.get_by_label("Favorites · Example Fixed");
    h.get_by_label("Filters").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search fonts").focus();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search fonts").type_text("Fixed");
    h.run_steps(3);
    h.get_by_label("Done").click();
    h.run_steps(3);
    assert!(h.query_by_label("Favorites · Example Variable").is_none());
    h.get_by_label("Favorites · Example Fixed");
    h.get_by_label("Fixed ×").click();
    h.run_steps(3);
    h.get_by_label("Favorites · Example Variable");
}

#[test]
fn extension_host_tiles_work_without_an_editorial_feature() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    let launcher = h.state_mut().as_mut().expect("launcher");
    let item = |name: &str, host: &str| {
        serde_json::json!({"name":name,"summary":"Example","path_slug":name,
        "namespace":{"handle":"example","display_name":"Example"},"compatibility":[{"host":host}]})
    };
    launcher.preview_extensions(
        serde_json::from_value(serde_json::json!({"items":[item("Proof","photocraft"),item("Layout","figcraft")]})).expect("catalog"),
        vec![],
    );
    launcher.preview_route(&ctx, "/extensions/discover").expect("discovery");
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "PhotoCraft").click();
    h.run_steps(3);
    h.get_by_label("Proof");
    assert!(h.query_by_label("Layout").is_none());
    h.get_by_label("photocraft ×").click();
    h.run_steps(3);
    h.get_by_label("Layout");
}

/// A tab the launcher does not track yet (Updates; Installed before anything reports it) shows
/// only its notice: the catalog's View, Filters and type controls go with the count, as they
/// would change nothing on it. Back on Discover they return.
#[test]
fn untracked_extension_tabs_hide_the_catalog_controls() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    let launcher = h.state_mut().as_mut().expect("launcher");
    launcher.set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    launcher.preview_extensions(
        serde_json::from_value(serde_json::json!({"items":[{"name":"Proof","summary":"Example","path_slug":"proof",
            "namespace":{"handle":"example","display_name":"Example"},"compatibility":[{"host":"photocraft"}]}]}))
        .expect("catalog"),
        vec![],
    );
    launcher.preview_route(&ctx, "/extensions/discover").expect("discovery");
    h.run_steps(4);
    let controls = |h: &Harness<'static, Option<LauncherUi>>| {
        ["View", "Filters", "All types"].into_iter().filter(|label| h.query_by_label(label).is_some()).collect::<Vec<_>>()
    };
    assert_eq!(controls(&h).len(), 3, "Discover has the catalog controls: {:?}", controls(&h));
    h.get_by_label("Updates").click();
    h.run_steps(4);
    h.get_by_label("The launcher lists extensions from craft.ing. It does not install or track them yet.");
    assert!(controls(&h).is_empty(), "an untracked tab has no catalog controls: {:?}", controls(&h));
    h.get_by_label("Discover").click();
    h.run_steps(4);
    assert_eq!(controls(&h).len(), 3, "the controls return on Discover: {:?}", controls(&h));
}

#[test]
fn feature_flags_default_off_hide_their_pages_on_stable() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(6);

    // Extensions is gated off by default: hidden from the Top Bar.
    h.get_by_label("Apps");
    h.get_by_label("Fonts");
    assert!(h.query_by_label("Extensions").is_none(), "Extensions tab must stay hidden when flag is off");

    // The Community dashed card only leads to Extensions, so it is not drawn while Extensions is off.
    h.get_by_label("Community").click();
    h.run_steps(4);
    assert!(h.query_by_label("Add a community app").is_none(), "the Community card must stay hidden when Extensions flag is off");
    assert!(h.query_by_label("Open Extensions").is_none(), "Community CTA must stay hidden when Extensions flag is off");

    // Global Search omits the Extensions group when Extensions is off.
    if let Some(ui) = h.state_mut().as_mut() {
        ui.preview_extensions(
            serde_json::from_value(serde_json::json!({
                "items": [{
                    "name": "Grainroom",
                    "summary": "Film grain",
                    "path_slug": "grainroom",
                    "namespace": { "handle": "example", "display_name": "Example" },
                    "compatibility": []
                }]
            }))
            .expect("catalog"),
            vec![],
        );
    }
    h.get_by_label("Search apps").click();
    h.event(egui::Event::Text("Grainroom".into()));
    h.run_steps(4);
    // The search reads the fonts in the background and says "no match" only once that has ended.
    wait_for_fonts(&mut h);
    h.get_by_label("No apps match");
    assert!(h.query_by_label("Grainroom").is_none(), "Extensions search hits must stay hidden when flag is off");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);

    // Wide Settings: MCP connections, Extensions and API & Local Models are hidden.
    h.get_by_label("Settings").click();
    h.run_steps(6);
    assert!(h.query_by_label("MCP connections").is_none(), "Settings -> MCP connections must stay hidden when flag is off");
    assert!(h.query_by_label("Extensions").is_none(), "Settings -> Extensions must stay hidden when flag is off");
    assert!(h.query_by_label("API & Local Models").is_none(), "Settings -> API & Local Models must stay hidden when flag is off");

    // Appearance offers the launcher's own themes without a flag. Match suite follows ThemeCraft,
    // so it waits for the ThemeCraft sync flag, and Modern is the theme that shows as chosen.
    h.get_by_label("Appearance").click();
    h.run_steps(4);
    for tile in ["Modern · Theme", "Classic · Theme"] {
        assert!(h.query_by_role_and_label(egui::accesskit::Role::Button, tile).is_some(), "the launcher's own themes need no flag: {tile}");
    }
    assert!(
        h.query_by_role_and_label(egui::accesskit::Role::Button, "Match suite · Theme").is_none(),
        "Match suite must stay hidden when flag is off"
    );
    assert!(h.query_by_label("Match suite follows the theme chosen in ThemeCraft.").is_none(), "its note must stay hidden when flag is off");
    let ui = h.state().as_ref().unwrap();
    assert_eq!(ui.theme_pick().source, artcraft_launcher_ui_egui::theme_suite::ThemeSource::ArtCraft, "Modern shows as chosen");
    assert_eq!(ui.settings.theme_source, artcraft_launcher_ui_egui::theme_suite::ThemeSource::Suite, "the setting is kept for when the flag is on");
}

#[test]
fn a_click_in_the_page_leaves_the_drawn_page_as_the_one_that_drew() {
    use artcraft_launcher_ui_egui::{Drawn, Page};
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    h.state_mut().as_mut().unwrap().set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    h.run_steps(4);
    h.get_by_label("Community").click();
    h.run_steps(4);
    h.get_by_label("Open Extensions").click();
    // Stop on the pass that takes the click: Apps drew it, and Extensions draws the next one.
    for _ in 0..4 {
        h.step();
        if h.state().as_ref().unwrap().page() == Page::Extensions {
            break;
        }
    }
    let ui = h.state().as_ref().unwrap();
    assert_eq!(ui.page(), Page::Extensions, "the click must open Extensions");
    assert_eq!(ui.drawn(), Drawn::Page(Page::Apps), "the pass that took the click drew Apps");
    h.step();
    assert_eq!(h.state().as_ref().unwrap().drawn(), Drawn::Page(Page::Extensions));
}

/// Settings and the Pre-Release channel draw in place of the page, so a pass that drew one of
/// them is not named after the page under it.
#[test]
fn settings_and_nightly_are_drawn_in_their_own_name() {
    use artcraft_launcher_ui_egui::{Drawn, Page};
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.state_mut().as_mut().unwrap().settings.nightly_enabled = true;
    h.run_steps(4);
    h.get_by_label("Nightly").click();
    h.run_steps(4);
    let ui = h.state().as_ref().unwrap();
    assert_eq!((ui.drawn(), ui.page()), (Drawn::Nightly, Page::Apps));
    h.get_by_label("Settings").click();
    h.run_steps(6);
    assert_eq!(h.state().as_ref().unwrap().drawn(), Drawn::Settings);
}

#[test]
fn feature_flags_enable_extensions_ai_connections_and_themecraft_sync() {
    use artcraft_launcher_core::protocol::FeatureFlags;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    if let Some(ui) = h.state_mut().as_mut() {
        ui.set_feature_flags(FeatureFlags { extensions: true, ai_connections: true, themecraft_sync: true });
    }
    h.run_steps(4);

    // Extensions tab and Community CTA are visible when enabled.
    h.get_by_label("Extensions");
    h.get_by_label("Community").click();
    h.run_steps(4);
    h.get_by_label("Add a community app");
    h.get_by_label("Open Extensions");

    // Wide Settings shows API & Local Models, Extensions, and the theme tiles in Appearance. MCP
    // connections has its own flag (`AI-MCP`), which the backend reports with the agents state.
    h.get_by_label("Settings").click();
    h.run_steps(6);
    assert_eq!(h.query_all_by_label("Extensions").count(), 2, "Extensions appears in both Top Bar and Settings sidebar");
    h.get_by_label("API & Local Models").click();
    h.run_steps(4);
    // No shell here reads the store: the page says nothing is saved, and its controls are off.
    h.get_by_label("No AI connection is saved yet.");
    assert!(h.get_by_label("Add connection").accesskit_node().is_disabled(), "Add connection has no feature behind it yet");

    h.get_by_label("Appearance").click();
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Match suite · Theme");
}

#[test]
fn extension_filter_dropdown_picks_a_host_inside_the_filters_popover() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    let launcher = h.state_mut().as_mut().expect("launcher");
    let item = |name: &str, host: &str| {
        serde_json::json!({"name":name,"summary":"Example","path_slug":name,
        "namespace":{"handle":"example","display_name":"Example"},"compatibility":[{"host":host}]})
    };
    launcher.preview_extensions(
        serde_json::from_value(serde_json::json!({"items":[item("Proof","photocraft"),item("Layout","figcraft")]})).expect("catalog"),
        vec![],
    );
    launcher.preview_route(&ctx, "/extensions/discover").expect("discovery");
    h.run_steps(4);
    h.get_by_label("Filters").click();
    h.run_steps(3);
    h.get_by_value("All").click();
    h.run_steps(3);
    h.get_by_label("Reset filters");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "figcraft").click();
    h.run_steps(3);
    h.get_by_label("Reset filters");
    h.get_by_label("figcraft ×");
    assert!(h.query_by_label("Proof").is_none());
    h.get(egui_kittest::kittest::By::new().role(egui::accesskit::Role::ComboBox).value("figcraft")).click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "photocraft");
    let outside = egui::pos2(8.0, 892.0);
    let button =
        |pressed| egui::Event::PointerButton { pos: outside, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.event(egui::Event::PointerMoved(outside));
    h.run_steps(1);
    h.event(button(true));
    h.run_steps(1);
    h.event(button(false));
    h.run_steps(3);
    assert!(h.query_by_label("Reset filters").is_none(), "one click outside both menus closes the popover");
    h.get_by_label("Filters · 1").click();
    h.run_steps(3);
    h.get_by_label("Reset filters");
    h.state_mut().as_mut().expect("launcher").set_page(artcraft_launcher_ui_egui::Page::Apps);
    h.run_steps(3);
    h.state_mut().as_mut().expect("launcher").set_page(artcraft_launcher_ui_egui::Page::Extensions);
    h.run_steps(3);
    assert!(h.query_by_label("Reset filters").is_none(), "the popover does not reopen after its page was hidden");
    h.get(egui_kittest::kittest::By::new().role(egui::accesskit::Role::ComboBox).value("All types")).click();
    h.run_steps(3);
    h.get_by_label("Filters · 1").click();
    h.run_steps(3);
    h.get_by_label("Reset filters");
    h.get(egui_kittest::kittest::By::new().role(egui::accesskit::Role::ComboBox).value("figcraft")).click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "photocraft").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    h.get_by_label("Reset filters");
    h.get_by_label("photocraft ×");
    assert!(!egui::Popup::is_any_open(&h.ctx), "keyboard selection closes only the filter dropdown list");
    assert!(
        h.get(egui_kittest::kittest::By::new().role(egui::accesskit::Role::ComboBox).value("photocraft")).is_focused(),
        "keyboard selection gives the focus back to the filter dropdown"
    );
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(egui::Popup::is_any_open(&h.ctx), "Enter opens the filter dropdown list again");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(!egui::Popup::is_any_open(&h.ctx), "Escape closes the filter dropdown list");
    h.get_by_label("Reset filters");
    assert!(
        h.get(egui_kittest::kittest::By::new().role(egui::accesskit::Role::ComboBox).value("photocraft")).is_focused(),
        "Escape gives the focus back to the filter dropdown"
    );
    h.get(egui_kittest::kittest::By::new().role(egui::accesskit::Role::ComboBox).value("All types")).focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(egui::Popup::is_any_open(&h.ctx), "the toolbar dropdown opens with the keyboard");
    assert!(h.query_by_label("Reset filters").is_none(), "opening another popup with the keyboard closes Filters");
    h.get_by_label("Filters · 1").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    h.get_by_label("Reset filters");
    assert!(!egui::Popup::is_any_open(&h.ctx), "opening Filters with the keyboard closes the toolbar dropdown");
}

#[test]
fn font_filter_dropdown_picks_a_source_inside_the_filters_popover() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    let launcher = h.state_mut().as_mut().expect("launcher");
    launcher.preview_font_library(
        serde_json::from_value(serde_json::json!([
            {"family":"Example Local","category":"Serif","stylesCount":1,"variable":false,"source":"Local","script":"Latin"},
            {"family":"Example Remote","category":"Serif","stylesCount":1,"variable":false,"source":"Remote","script":"Latin"}
        ]))
        .expect("font fixture"),
    );
    launcher.preview_route(&ctx, "/fonts?view=grid").expect("font grid");
    h.run_steps(4);
    let filters = h.get_by_label("Filters").rect();
    h.get_by_label("Filters").click();
    h.run_steps(3);
    let sorts = ["Catalog order", "Name (A–Z)", "Styles"].map(|label| h.get_by_label(label).rect());
    for pair in sorts.windows(2) {
        assert!((pair[0].top() - pair[1].top()).abs() < 1.0, "sort buttons share one row");
        assert!((pair[0].right() - pair[1].left()).abs() < 1.0, "neighbouring buttons share an edge");
        assert!((pair[0].width() - pair[1].width()).abs() < 1.0, "sort buttons are equal width");
    }
    let tokens = artcraft_launcher_ui_egui::theme::Tokens::DARK;
    let has_frame = |shapes: &[egui::epaint::ClippedShape], rect: egui::Rect, border| {
        shapes.iter().any(|paint| {
            matches!(&paint.shape, egui::Shape::Rect(frame)
            if frame.rect == rect && frame.fill == tokens.table_header && frame.stroke == egui::Stroke::new(1.0, border))
        })
    };
    let panel = h
        .output()
        .shapes
        .iter()
        .find_map(|paint| match &paint.shape {
            egui::Shape::Rect(frame)
                if frame.fill == tokens.sunken && frame.corner_radius == egui::CornerRadius::same(2) && frame.rect.width() > 300.0 =>
            {
                Some(frame.rect)
            }
            _ => None,
        })
        .expect("a rounded filter panel");
    assert!((panel.top() - filters.bottom() - 8.0).abs() <= 2.0, "the panel is spaced below its button");
    assert!((panel.right() - filters.right()).abs() <= 2.0, "the panel aligns to the right of its button");
    let source_field = h.get_by_value("All sources").rect();
    assert!((source_field.left() - panel.left() - 18.0).abs() <= 2.0);
    assert!((panel.right() - source_field.right() - 18.0).abs() <= 2.0);
    assert!(has_frame(&h.output().shapes, source_field, tokens.line), "an unfiltered field has a filled, outlined control");
    h.get_by_value("All sources").click();
    h.run_steps(3);
    h.get_by_label("Done");
    h.get_by_label("Remote").click();
    h.run_steps(3);
    let filtered_source = h.get_by_value("Remote").rect();
    assert!(has_frame(&h.output().shapes, filtered_source, tokens.accent), "an applied filter keeps its fill and gains an accent outline");
    h.get_by_label("Done").click();
    h.run_steps(3);
    assert!(h.query_by_label("Favorites · Example Local").is_none());
    h.get_by_label("Favorites · Example Remote");
}

/// The toolbar is the first thing in the catalog's scroll area (item 8). At scroll 0 the
/// first row (the cards, or the table's header band) must start below the toolbar and clear of the
/// clip that hides scrolled content under it, so its top border is never cut. A row lying exactly
/// on that clip edge lost its border to pixel rounding at fractional scales (Jeremy, 03/12: "the
/// tops get cut off" on Community). Both views, every origin tab, whole and fractional scales.
#[test]
fn at_scroll_zero_the_first_row_starts_whole_below_the_toolbar() {
    for scale in [1.0, 1.25, 1.5] {
        for view in [ViewMode::Grid, ViewMode::Table] {
            for tab in ["All apps", "ArtCraft", "Community"] {
                let (mut h, _) = harness_at(view, egui::Theme::Dark, true, scale);
                h.set_size(egui::vec2(1600.0, 900.0));
                h.run_steps(8);
                // "ArtCraft" also names the header's wordmark: take the tab on the All apps row.
                let row = h.get_by_label("All apps").rect().center().y;
                h.query_all_by_label(tab).find(|n| (n.rect().center().y - row).abs() < 2.0).expect("the origin tab").click();
                h.run_steps(8);
                let toolbar = ["All apps", "Community"]
                    .iter()
                    .map(|l| h.get_by_label(l).rect())
                    .chain(h.query_all_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort").map(|n| n.rect()))
                    .fold(egui::Rect::NOTHING, |a, b| a.union(b));
                snapshot(&mut h, &format!("first-row-{scale}-{view:?}-{}", tab.replace(' ', "-")));
                // The catalog's shapes are the ones clipped below the toolbar's top; the toolbar's
                // own shapes keep the panel's clip.
                let first = h
                    .output()
                    .shapes
                    .iter()
                    .filter(|c| c.clip_rect.top() > toolbar.top())
                    .map(|c| (c.shape.visual_bounding_rect(), c.clip_rect))
                    .filter(|(r, _)| r.is_positive())
                    .min_by(|a, b| a.0.top().total_cmp(&b.0.top()))
                    .unwrap_or_else(|| panic!("{scale} {view:?} {tab}: the catalog paints"));
                let (shape, clip) = first;
                assert!(shape.top() >= toolbar.bottom(), "{scale} {view:?} {tab}: the first row starts below the toolbar: {shape:?} vs {toolbar:?}");
                assert!(
                    shape.top() > clip.top(),
                    "{scale} {view:?} {tab}: the first row's top border is clear of the clip edge: {shape:?} vs {clip:?}"
                );
            }
        }
    }
}

#[test]
fn redesigned_header_adapts_below_1200_px_and_moves_search_when_narrow() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.state_mut().as_mut().unwrap().set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    for width in [1280.0, 960.0, 720.0, 560.0] {
        h.set_size(egui::vec2(width, 820.0));
        h.run_steps(6);
        assert!(h.query_by_label("Craft App Suite").is_none(), "{width}: legacy 48px header must stay retired");
        assert!(h.query_by_label("Show apps as a table").is_none(), "{width}: legacy view toggle must stay retired");
        let brand = h
            .get_all_by_role_and_label(egui::accesskit::Role::Button, "ArtCraft")
            .find(|n| n.rect().top() <= 20.0)
            .expect("header brand button")
            .rect();
        assert!((brand.height() - 62.0).abs() <= 1.0, "{width}: brand height {brand:?}");
        let header_bottom = brand.bottom();
        let apps = h.get_by_label("Apps").rect();
        let fonts = h.get_by_label("Fonts").rect();
        let ext = h.get_by_label("Extensions").rect();
        let settings = h.get_by_label("Settings").rect();
        let search = h.get_by_label("Search apps").rect();
        let refresh = h.get_by_label("Check for updates").rect();
        for (name, rect) in [("brand", brand), ("Apps", apps), ("Fonts", fonts), ("Extensions", ext), ("Settings", settings)] {
            assert!(rect.left() >= 0.0 && rect.right() <= width + 0.5 && rect.bottom() <= header_bottom + 0.5, "{width}: {name} {rect:?}");
        }
        assert!(
            brand.right() <= apps.left() + 0.5
                && apps.right() <= fonts.left() + 0.5
                && fonts.right() <= ext.left() + 0.5
                && ext.right() <= settings.left() + 0.5
        );
        assert!(search.left() >= 0.0 && search.right() <= width + 0.5, "{width}: search {search:?}");
        if width >= 960.0 {
            assert!(
                search.bottom() <= header_bottom + 0.5 && search.left() >= ext.right() - 0.5 && search.right() <= settings.left() + 0.5,
                "{width}: inline search {search:?}"
            );
        } else if width <= 560.0 {
            assert!(search.top() >= header_bottom && search.bottom() <= refresh.top() + 1.0, "{width}: stacked search {search:?} above {refresh:?}");
        }
        h.check_accessibility();
    }
}

#[test]
fn search_keeps_keyboard_focus_when_resized_between_header_and_body() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 900.0));
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps").type_text("photo");
    h.run_steps(3);
    for width in [560.0, 1280.0] {
        h.set_size(egui::vec2(width, 900.0));
        h.run_steps(4);
        let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
        assert!(field.accesskit_node().is_focused(), "{width}: moving the search keeps keyboard focus");
    }
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
}

#[test]
fn hidden_installed_apps_can_be_sorted_in_grid_and_table() {
    use artcraft_launcher_ui_egui::settings::{Filter, SortKey};
    for view in [ViewMode::Grid, ViewMode::Table] {
        let (mut h, sent) = harness(view, egui::Theme::Dark, true);
        h.run_steps(4);
        let settings = &mut h.state_mut().as_mut().unwrap().settings;
        settings.hidden.insert("photocraft".into());
        settings.hidden.insert("wordcraft".into());
        settings.filter = Filter::Hidden;
        h.run_steps(4);
        if view == ViewMode::Grid {
            h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort").click();
            h.run_steps(3);
            h.get_by_label("Frequently used").click();
            h.run_steps(3);
            assert_eq!(h.state().as_ref().unwrap().settings.sort, SortKey::Frequent);
            h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Frequently used, Sort").click();
            h.run_steps(3);
            h.get_by_label("Name (Z–A)").click();
        } else {
            h.get_by_label("App").click();
            h.run_steps(3);
            h.get_by_label("App").click();
        }
        h.run_steps(4);
        assert_eq!(h.state().as_ref().unwrap().visible_ids_for_test(), ["wordcraft", "photocraft"]);
        let order = sent.borrow().iter().rev().find_map(|command| match command {
            Command::DownloadOrder(order) => Some(order.clone()),
            _ => None,
        });
        assert_eq!(order.unwrap(), ["wordcraft", "photocraft"]);
        let (word, photo) = match view {
            ViewMode::Grid => (h.get_by_label("WordCraft details").rect(), h.get_by_label("PhotoCraft details").rect()),
            ViewMode::Table => (
                h.get_by_role_and_label(egui::accesskit::Role::Label, "WordCraft").rect(),
                h.get_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft").rect(),
            ),
        };
        assert!(word.top() < photo.top() || (word.top() == photo.top() && word.left() < photo.left()));
    }
}

#[test]
fn unified_table_download_order_matches_display_even_with_an_uninstalled_pin() {
    let (mut h, sent) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.run_steps(4);
    h.state_mut().as_mut().unwrap().settings.pin_app("vectorcraft");
    h.run_steps(4);
    let order = sent
        .borrow()
        .iter()
        .rev()
        .find_map(|command| match command {
            Command::DownloadOrder(order) => Some(order.clone()),
            _ => None,
        })
        .unwrap();
    let photo = order.iter().position(|id| id == "photocraft").unwrap();
    let vector = order.iter().position(|id| id == "vectorcraft").unwrap();
    assert!(vector < photo);
    let photo = h.get_by_role_and_label(egui::accesskit::Role::Label, "PhotoCraft").rect();
    let vector = h.get_by_role_and_label(egui::accesskit::Role::Label, "VectorCraft").rect();
    assert!(vector.bottom() < photo.top(), "the visible table follows the sent ordering");
}

#[test]
fn table_pin_menu_moves_rows_across_installation_status() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1300.0, 1200.0));
    h.run_steps(4);
    h.state_mut().as_mut().unwrap().settings.pinned = vec!["photocraft".into(), "vectorcraft".into()];
    unlock_card_order(&mut h);
    h.run_steps(4);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(4);
    h.get_by_label("Move down").click();
    h.run_steps(4);
    assert_eq!(&h.state().as_ref().unwrap().visible_ids_for_test()[..2], &["vectorcraft", "photocraft"]);
    h.state_mut().as_mut().unwrap().settings.pin_app("wordcraft");
    h.run_steps(4);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(4);
    h.get_by_label("Move down").click();
    h.run_steps(4);
    assert_eq!(&h.state().as_ref().unwrap().visible_ids_for_test()[..3], &["vectorcraft", "wordcraft", "photocraft"]);
}

/// Table view shows no card-order lock, so the lock cannot hold its pinned rows: with the order
/// locked (the default) a pinned row's menu still moves it, and Grid still hides Move (#1969).
#[test]
fn table_pinned_rows_move_with_the_card_order_locked() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1300.0, 1200.0));
    h.run_steps(4);
    h.state_mut().as_mut().unwrap().settings.pinned = vec!["photocraft".into(), "vectorcraft".into()];
    h.run_steps(4);
    assert!(h.state().as_ref().unwrap().settings.order_locked());
    assert!(h.query_by_label("Unlock card order").is_none(), "Table view has no lock to open");
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(4);
    h.get_by_label("Move down").click();
    h.run_steps(4);
    assert_eq!(&h.state().as_ref().unwrap().visible_ids_for_test()[..2], &["vectorcraft", "photocraft"]);
    // Grid has the lock beside Sort, and the lock still holds its pinned cards.
    h.state_mut().as_mut().unwrap().settings.view = ViewMode::Grid;
    h.run_steps(4);
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(4);
    assert!(h.query_by_label("Move up").is_none() && h.query_by_label("Move down").is_none(), "a locked grid offers no Move");
}

#[test]
fn compact_header_menu_keeps_all_pages_and_window_controls_reachable() {
    use artcraft_launcher_ui_egui::TitleBar;
    let (mut h, _) = harness_with_title_bar(events(), ViewMode::Grid, egui::Theme::Dark, true, 1.0, TitleBar::Custom);
    h.run_steps(4);
    let launcher = h.state_mut().as_mut().unwrap();
    launcher.settings.nightly_enabled = true;
    launcher.set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { extensions: true, ..Default::default() });
    h.set_size(egui::vec2(360.0, 800.0));
    h.run_steps(6);
    let controls = ["Browse…", "Settings", "Announcements", "Minimize", "Maximize", "Close"];
    let rects: Vec<_> = controls.iter().map(|label| h.get_by_label(label).rect()).collect();
    for (i, rect) in rects.iter().enumerate() {
        assert!(rect.left() >= 0.0 && rect.right() <= 360.5, "{} {rect:?}", controls[i]);
        for other in rects.iter().skip(i + 1) {
            // The bell and gear are a joined pair: they share their 1-point edge.
            assert!(!rect.shrink(1.0).intersects(other.shrink(1.0)), "{rect:?} {other:?}");
        }
    }
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    for label in ["Apps", "Nightly", "Fonts", "Extensions"] {
        h.get_by_label(label);
    }
    h.get_by_label("Nightly").click();
    h.run_steps(4);
    h.get_by_label("Nightly settings"); // The Nightly page has no title; its toolbar marks it.
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    h.get_by_label("Apps").click();
    h.run_steps(4);
    h.get_by_label("View");
}

/// Settings > Appearance > App icons: the list of apps scrolls inside the page's column, and in a
/// short window the column scrolls too. Tab to the last app's button scrolls what has to move, so
/// the button is whole in view and not under the edge of the list or of the page.
#[test]
fn tab_brings_the_last_app_icons_row_into_view() {
    for height in [820.0, 560.0, 440.0] {
        let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
        h.set_size(egui::vec2(1280.0, height));
        h.run_steps(4);
        open_settings_category(&mut h, "Appearance");
        settings_menu_tile(&h, "App icons").expect("the App icons page").click();
        h.run_steps(4);
        let buttons: Vec<String> =
            h.query_all_by_label_contains("Set icon · ").map(|node| node.accesskit_node().label().unwrap_or_default().to_string()).collect();
        let (first, last) = (buttons.first().expect("a row").clone(), buttons.last().expect("a row").clone());
        let top_before = h.get_by_label(&last).rect().top();
        h.get_by_label(&first).focus();
        h.run_steps(3);
        for _ in 0..buttons.len() {
            if focused_label(&h) == last {
                break;
            }
            h.key_press(egui::Key::Tab);
            h.run_steps(3);
        }
        assert_eq!(focused_label(&h), last, "height {height}: Tab reaches the last row");
        assert!(h.get_by_label(&last).rect().top() < top_before, "height {height}: the last row started out of view");
        // What can be pointed at is the part inside every scroll area's view: all of the button.
        let focused = h.ctx.memory(|m| m.focused()).expect("a focused control");
        let button = h.ctx.read_response(focused).expect("the focused button");
        assert!(button.interact_rect.height() > button.rect.height() - 0.5, "height {height}: {:?} of {:?}", button.interact_rect, button.rect);
        assert!(button.rect.top() >= 0.0 && button.rect.bottom() <= height, "height {height}: {:?}", button.rect);
    }
}

#[test]
fn settings_sidebar_scrolls_to_a_focused_category_in_a_short_window() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(4);
    h.state_mut().as_mut().unwrap().set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags {
        extensions: true,
        ai_connections: true,
        ..Default::default()
    });
    h.set_size(egui::vec2(960.0, 450.0));
    h.run_steps(4);
    h.get_by_label("Settings").click();
    h.run_steps(4);
    h.get_by_label("Advanced").focus();
    h.run_steps(4);
    let advanced = h.get_by_label("Advanced");
    assert!(advanced.is_focused());
    assert!(advanced.rect().bottom() <= 450.0);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    h.get_by_label("Enable Nightly builds…");
}

/// Settings > Advanced shows the Nightly row for MCP connections only where agents can be used:
/// without the `AI-MCP` flag nothing about MCP connections is shown.
#[test]
fn advanced_shows_the_nightly_mcp_row_only_with_the_agents_flag() {
    use artcraft_launcher_core::protocol::McpAgents;
    for flag_on in [false, true] {
        let mut evs = events();
        evs.push(Event::Mcp { agents: McpAgents { flag_on, ..Default::default() } });
        let (mut h, _sent) = harness_with(evs, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
        h.run_steps(6);
        open_settings_category(&mut h, "Advanced");
        h.get_by_label("Enable Nightly builds…");
        assert_eq!(h.query_by_label("Allow MCP connections for Nightly apps").is_some(), flag_on, "flag {flag_on}");
    }
}

#[test]
fn settings_stays_in_page_and_adapts_across_narrow_breakpoints() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(4);
    for width in [1280.0, 900.0, 560.0] {
        h.set_size(egui::vec2(width, 1400.0));
        h.run_steps(6);
        assert_eq!(h.query_all_by_role(egui::accesskit::Role::Dialog).count(), 0, "{width}: Settings must never fall back to a modal");
        let rail = h.get_by_role_and_label(egui::accesskit::Role::Button, "General").rect();
        let body = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Language").rect();
        let aside = h.get_by_label("Quit ArtCraft Launcher").rect();
        for (name, rect) in [("rail", rail), ("body", body), ("aside", aside)] {
            assert!(rect.left() >= 0.0 && rect.right() <= width + 0.5, "{width}: {name} {rect:?}");
        }
        if width >= 1200.0 {
            assert!(rail.right() < body.left() && body.right() < aside.left(), "{width}: 3-col layout");
        } else if width >= 800.0 {
            assert!(rail.right() < body.left() && aside.top() >= body.bottom(), "{width}: 2-col layout with stacked context card");
        } else {
            assert!(rail.bottom() <= body.top() && aside.top() >= body.bottom(), "{width}: 1-col layout with top category tabs");
        }
        h.check_accessibility();
    }
}

#[test]
fn catalog_table_adapts_columns_below_1200_px_without_legacy_table() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    for (width, expect_description, expect_publisher) in [(1280.0, true, true), (960.0, false, true), (720.0, false, false)] {
        h.set_size(egui::vec2(width, 900.0));
        h.run_steps(6);
        assert!(h.query_by_label("Status").is_none() && h.query_by_label("Released").is_none(), "{width}: legacy 6-col table must stay retired");
        assert_eq!(h.query_all_by_label("Installed").count(), 0);
        assert_eq!(h.query_all_by_label("Not installed").count(), 0);
        h.get_by_label("Version");
        assert_eq!(h.query_all_by_label("Description").count() > 0, expect_description, "{width}: Description column visibility");
        assert_eq!(h.query_all_by_label("Publisher").count() > 0, expect_publisher, "{width}: Publisher column visibility");
        let open = h.get_by_label(KEEP_PHOTOCRAFT).rect();
        let update = h.get_by_label("Update to 0.5.0").rect();
        let menu = h.get_by_label("More actions for PhotoCraft").rect();
        assert!(update.right() < open.left() && open.right() < menu.left(), "{width}: actions order {update:?} {open:?} {menu:?}");
        h.check_accessibility();
    }
}

#[test]
fn apps_cards_not_installed_show_a_download_total_once_the_backend_sends_one() {
    let (mut quiet, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    quiet.run_steps(4);
    assert!(quiet.query_by_label_contains("downloads").is_none(), "nothing shows before a total is known");

    let mut with_counts = events();
    with_counts.push(Event::DownloadCount { app: "photocraft".into(), total: 2_750_000 });
    with_counts.push(Event::DownloadCount { app: "cadcraft".into(), total: 48_213 });
    with_counts.push(Event::DownloadCount { app: "vectorcraft".into(), total: 1 });
    with_counts.push(Event::DownloadCount { app: "mailcraft".into(), total: 3_400 });
    let (mut harness, _) = harness_with(with_counts, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
    harness.run_steps(4);
    // Cards not installed show the total on their footer line; PhotoCraft is installed, so it doesn't.
    harness.get_by_label_contains("48k downloads");
    harness.get_by_label_contains("1 download");
    harness.get_by_label_contains("3.4k downloads"); // A community app's card, not installed.
    assert!(harness.query_by_label_contains("1 downloads").is_none(), "one download reads in the singular");
    assert!(harness.query_by_label_contains("M downloads").is_none(), "an installed app's card leaves the total out");
    // The total sits on the footer line beside Install, below the publisher line.
    let total = harness.get_by_label_contains("48k downloads").rect();
    assert!(
        harness.query_all_by_label_contains("By ").all(|by| by.rect().bottom() <= total.top() || by.rect().top() >= total.bottom()),
        "the total is off the publisher line"
    );
    assert!(harness.query_by_label("Available to install").is_none(), "the Install button already says it");
}

#[test]
fn table_view_has_no_sort_picker_at_any_width() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    for width in [1000.0, 1440.0] {
        h.set_size(egui::vec2(width, 900.0));
        h.run_steps(3);
        // Its column headers sort it; a picker beside them named the wrong order (Description read as Name).
        assert!(h.query_all_by_label_contains(", Sort").next().is_none(), "{width}: no Sort picker in Table view");
    }
}

#[test]
fn folding_details_keeps_keyboard_focus_on_close() {
    // Both layouts must keep the same keyboard target through the fold.
    for width in [1440.0, 1180.0] {
        let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
        h.set_size(egui::vec2(width, 1000.0));
        h.run_steps(8);
        h.get_by_label("PhotoCraft details").click();
        h.run_steps(30);
        h.get_by_label("Close (Esc)").focus();
        h.run_steps(2);
        assert!(h.get_by_label("Close (Esc)").is_focused());
        let frame = details_frame(&h);
        h.hover_at(egui::pos2(frame.center().x, frame.top() + 60.0));
        h.run_steps(2);
        // Reverse near the old swap point as well as at the ends of the fold.
        for points in [24.0, 2.0, -2.0, -24.0, 48.0, 100.0, -124.0, -24.0] {
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -points),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(60);
            if points == 48.0 || points == 24.0 || points == -124.0 {
                snapshot(&mut h, &format!("details-focus-{width}-{points}"));
            }
            let active: Vec<_> = h
                .query_all_by_role_and_label(egui::accesskit::Role::Button, "Close (Esc)")
                .filter(|node| !node.accesskit_node().is_disabled())
                .collect();
            assert_eq!(active.len(), 1, "one active Close at {width} after scrolling {points}");
            assert!(active[0].is_focused(), "the active Close keeps focus at {width} after scrolling {points}");
        }
        h.key_press(egui::Key::Enter);
        h.run_steps(30);
        assert!(h.query_by_label("Close (Esc)").is_none(), "Enter still closes the drawer after folding and expanding");
        h.check_accessibility();
    }
}

/// The drag marks on screen, in reading order: top row first, left to right.
fn drag_marks(h: &Harness<'_, Option<LauncherUi>>) -> Vec<egui::Rect> {
    let mut marks: Vec<egui::Rect> = h.query_all_by_label_contains("Reorder ").map(|n| n.rect()).collect();
    marks.sort_by(|a, b| a.top().total_cmp(&b.top()).then(a.left().total_cmp(&b.left())));
    marks
}

/// Locked is the default (Jeremy, 05/12), so nothing moves by accident: no card shows a drag
/// mark until the lock beside Sort is opened, and closing it takes the marks away again.
#[test]
fn the_card_order_is_locked_until_the_lock_beside_sort_is_opened() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    assert!(drag_marks(&h).is_empty(), "a locked order shows no drag marks");
    let lock = h.get_by_label("Unlock card order").rect();
    let sort = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Installed, Sort").rect();
    assert!((lock.left() - sort.right()).abs() <= 2.0 && (lock.center().y - sort.center().y).abs() <= 1.0, "joined to Sort: {sort:?} / {lock:?}");
    h.get_by_label("Unlock card order").click();
    h.run_steps(3);
    assert!(!h.state().as_ref().unwrap().settings.order_locked());
    assert!(!drag_marks(&h).is_empty(), "unlocked, every card has a drag mark");
    h.get_by_label("Unlock card order").click();
    h.run_steps(3);
    assert!(h.state().as_ref().unwrap().settings.order_locked());
    assert!(drag_marks(&h).is_empty());
    // The list view has no cards to drag, so it has no lock.
    h.state_mut().as_mut().unwrap().settings.view = ViewMode::Table;
    h.run_steps(3);
    assert!(h.query_by_label("Unlock card order").is_none());
}

/// Every move works without a pointer: the arrow keys on a focused drag mark move the card one
/// place. Moving under another sort takes the order on screen as the custom order, so only the
/// two cards trade places and Sort reads Custom.
#[test]
fn arrow_keys_on_a_drag_mark_move_the_card_and_make_the_order_custom() {
    use artcraft_launcher_ui_egui::settings::SortKey;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    unlock_card_order(&mut h);
    h.run_steps(6);
    let before = h.state().as_ref().unwrap().visible_ids_for_test();
    assert_ne!(h.state().as_ref().unwrap().settings.sort, SortKey::Custom);
    let first = drag_marks(&h)[0];
    h.query_all_by_label_contains("Reorder ").find(|n| n.rect() == first).unwrap().focus();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(4);
    let after = h.state().as_ref().unwrap().visible_ids_for_test();
    assert_eq!((after[0], after[1]), (before[1], before[0]), "the first two cards traded places");
    assert_eq!(after[2..], before[2..], "no other card moved");
    assert_eq!(h.state().as_ref().unwrap().settings.sort, SortKey::Custom);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Custom, Sort");
    // The mark is named after its app, so focus followed the card: the same key moves it on.
    h.key_press(egui::Key::ArrowLeft);
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().visible_ids_for_test(), before);
}

/// With "Group apps not installed" on, a card moves only within its own section: the arrow that
/// would take the first app not installed across its heading moves nothing and leaves the sort as
/// it was, and the other arrow moves it among the apps not installed.
#[test]
fn with_grouping_on_a_card_moves_only_within_its_section() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1600.0, 3000.0));
    unlock_card_order(&mut h);
    h.state_mut().as_mut().unwrap().settings.group_not_installed = true;
    h.run_steps(6);
    let ui = h.state().as_ref().unwrap();
    let before = ui.visible_ids_for_test();
    let sort = ui.settings.sort;
    let at = before.iter().position(|id| !ui.is_installed_for_test(id)).expect("the fixture has apps not installed");
    assert!(at > 0 && before.get(at + 1).is_some_and(|id| !ui.is_installed_for_test(id)), "installed apps, then two not installed: {before:?}");
    let marks = drag_marks(&h);
    assert_eq!(marks.len(), before.len(), "every card is on screen with its mark");
    h.query_all_by_label_contains("Reorder ").find(|n| n.rect() == marks[at]).unwrap().focus();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowLeft);
    h.run_steps(4);
    let ui = h.state().as_ref().unwrap();
    assert_eq!(ui.visible_ids_for_test(), before, "no card crossed the heading");
    assert_eq!(ui.settings.sort, sort, "a move that cannot happen leaves the sort as it was");
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(4);
    let after = h.state().as_ref().unwrap().visible_ids_for_test();
    assert_eq!((after[at], after[at + 1]), (before[at + 1], before[at]), "it moves among the apps not installed");
}

/// Dragging a card by its mark moves it to the slot under the middle of the lifted card. Escape
/// during the drag puts back both the order and the sort it started from; a release keeps them.
#[test]
fn dragging_a_card_by_its_mark_reorders_it_and_escape_puts_the_order_and_sort_back() {
    use artcraft_launcher_ui_egui::settings::SortKey;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    unlock_card_order(&mut h);
    h.run_steps(6);
    let before = h.state().as_ref().unwrap().visible_ids_for_test();
    let sort = h.state().as_ref().unwrap().settings.sort;
    let lift = |h: &mut Harness<'static, Option<LauncherUi>>| {
        let marks = drag_marks(h);
        assert!((marks[0].top() - marks[1].top()).abs() < 1.0, "the first two cards share a row");
        let (from, to) = (marks[0].center(), marks[1].center());
        h.hover_at(from);
        h.run_steps(2);
        h.drag_at(from);
        h.run_steps(2);
        h.hover_at(from + egui::vec2(8.0, 0.0));
        h.run_steps(2);
        h.hover_at(to);
        h.run_steps(4);
        to
    };
    lift(&mut h);
    let moved = h.state().as_ref().unwrap().visible_ids_for_test();
    assert_eq!((moved[0], moved[1]), (before[1], before[0]), "the card under the lifted one gave up its slot");
    assert_eq!(h.state().as_ref().unwrap().settings.sort, SortKey::Custom);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().as_ref().unwrap().visible_ids_for_test(), before, "Escape puts the order back");
    assert_eq!(h.state().as_ref().unwrap().settings.sort, sort, "and the sort");
    let at = h.state().as_ref().unwrap().visible_ids_for_test();
    // Let go of the cancelled drag, then drag again and release over the slot.
    h.drop_at(egui::pos2(4.0, 4.0));
    h.run_steps(3);
    assert_eq!(h.state().as_ref().unwrap().visible_ids_for_test(), at);
    let to = lift(&mut h);
    h.drop_at(to);
    h.run_steps(4);
    let kept = h.state().as_ref().unwrap().visible_ids_for_test();
    assert_eq!((kept[0], kept[1]), (before[1], before[0]), "a release keeps the new order");
    assert_eq!(h.state().as_ref().unwrap().settings.sort, SortKey::Custom);
}

/// A drag whose button comes up on another page has ended: back on Apps, the card under the
/// pointer keeps its place.
#[test]
fn a_card_drag_released_on_another_page_moves_nothing_on_the_way_back() {
    use artcraft_launcher_ui_egui::Page;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    unlock_card_order(&mut h);
    h.run_steps(6);
    let before = h.state().as_ref().unwrap().visible_ids_for_test();
    let marks = drag_marks(&h);
    let (from, to) = (marks[0].center(), marks[1].center());
    h.hover_at(from);
    h.run_steps(2);
    h.drag_at(from);
    h.run_steps(2);
    h.hover_at(from + egui::vec2(8.0, 0.0));
    h.run_steps(2);
    h.state_mut().as_mut().unwrap().set_page(Page::Fonts);
    h.run_steps(2);
    h.hover_at(to);
    h.drop_at(to);
    h.run_steps(2);
    h.state_mut().as_mut().unwrap().set_page(Page::Apps);
    // The pointer is over the next card's slot when the page comes back.
    h.hover_at(to);
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().visible_ids_for_test(), before, "the released drag moved no card");
}

/// A right-click on an Apps card opens the same menu as its "…" button, and does not open the
/// app's details.
#[test]
fn a_right_click_on_an_apps_card_opens_its_more_menu() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    assert!(h.query_by_label("Pin to top").is_none());
    h.get_by_label("PhotoCraft details").click_secondary();
    h.run_steps(3);
    h.get_by_label("Pin to top");
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft").is_none());
}

/// The toolbar scrolls away with the cards instead of covering them. Back to top shows only once
/// the toolbar is out of sight, and brings the page back to it.
#[test]
fn back_to_top_shows_once_the_toolbar_has_scrolled_away_and_brings_it_back() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1180.0, 600.0));
    h.run_steps(8);
    let toolbar = h.get_by_label("All apps").rect();
    assert!(h.query_by_label("Back to top").is_none(), "nothing to go back to at the top of the page");
    h.event(egui::Event::PointerMoved(egui::pos2(300.0, 400.0)));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -600.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(30);
    let scrolled = h.get_by_label("All apps").rect();
    assert!(scrolled.bottom() < toolbar.top(), "the toolbar scrolled away with the cards: {toolbar:?} -> {scrolled:?}");
    h.get_by_label("Back to top").click();
    h.run_steps(30);
    assert_eq!(h.get_by_label("All apps").rect(), toolbar, "the page is back at its top");
    assert!(h.query_by_label("Back to top").is_none());
}

/// Settings > Extensions has no feature behind its controls yet, so each one is off and disabled.
/// The card beside them still leads to the Extensions page.
#[test]
fn settings_extensions_controls_stay_off_until_a_feature_exists() {
    use artcraft_launcher_core::protocol::FeatureFlags;
    use egui::accesskit::{Role, Toggled};
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    if let Some(ui) = h.state_mut().as_mut() {
        ui.set_feature_flags(FeatureFlags { extensions: true, ai_connections: false, themecraft_sync: false });
    }
    h.run_steps(4);
    open_settings_category(&mut h, "Extensions");
    for label in ["Update extensions automatically", "Extensions from other makers"] {
        let switch = h.get_by_role_and_label(Role::Switch, label);
        assert!(switch.accesskit_node().is_disabled(), "{label} must not be switchable");
        assert_eq!(switch.accesskit_node().toggled(), Some(Toggled::False), "{label} must read as off");
    }
    assert!(h.get_by_label("Browse…").accesskit_node().is_disabled(), "no plugin folder can be chosen yet");
    h.get_by_label("Open Extensions").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().page(), artcraft_launcher_ui_egui::Page::Extensions);
}

/// Reset the launcher asks first: the first click and Cancel change nothing, Cancel takes the
/// keyboard focus, and only the second click puts a setting back to its default.
#[test]
fn reset_the_launcher_asks_before_it_changes_a_setting() {
    use egui::accesskit::Role;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    let default = Settings::default().hide_community_apps;
    h.state_mut().as_mut().unwrap().settings.hide_community_apps = !default;
    open_settings_category(&mut h, "Advanced");
    let changed = |h: &Harness<'_, Option<LauncherUi>>| h.state().as_ref().unwrap().settings.hide_community_apps != default;

    h.get_by_label("Reset…").click();
    h.run_steps(3);
    assert!(changed(&h), "the first click only asks");
    h.get_by_label("This cannot be undone.");
    assert!(h.get_by_label("Cancel").accesskit_node().is_focused(), "focus goes to the safe answer");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(changed(&h), "Cancel changes nothing");

    h.get_by_label("Reset…").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Reset").click();
    h.run_steps(3);
    assert!(!changed(&h), "the second click resets the setting");
    h.get_by_label("Reset…");
}

/// The harness has a paused download and a package that waits to be installed, and both keep
/// their file in the cache. Reset still resets the settings, leaves the cache alone and says why.
#[test]
fn reset_leaves_the_cache_alone_while_a_download_needs_it() {
    use egui::accesskit::Role;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    let default = Settings::default().hide_community_apps;
    h.state_mut().as_mut().unwrap().settings.hide_community_apps = !default;
    open_settings_category(&mut h, "Advanced");
    h.get_by_label("Reset…").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Reset").click();
    h.run_steps(3);
    assert_eq!(h.state().as_ref().unwrap().settings.hide_community_apps, default, "the settings are reset");
    assert_eq!(CACHE_CLEARS.get(), 0, "the cache is not cleared under a paused download");
}

/// Settings > Appearance offers the header's logo styles as a grid of tiles: a click on a tile
/// chooses its style for the theme's draft, which the header shows, and saves nothing yet.
#[test]
fn appearance_logo_grid_chooses_the_header_logo_style() {
    use artcraft_launcher_ui_egui::brand::LogoStyle;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 1100.0));
    h.run_steps(6);
    open_settings_page(&mut h, "Appearance", "Customize");
    assert_ne!(h.state().as_ref().unwrap().settings.logo, LogoStyle::Mark, "the test must change the style");
    // A grid, not a column: the second tile is beside the first, and a later one is under it.
    let tile = |label: &str| h.get_by_role_and_label(egui::accesskit::Role::Button, label).rect();
    let [first, second, last] = [LogoStyle::ALL[0], LogoStyle::ALL[1], LogoStyle::ALL[LogoStyle::ALL.len() - 1]].map(|style| tile(style.label()));
    assert!(second.left() >= first.right() && second.top() < first.bottom(), "the second tile is beside the first: {first:?} {second:?}");
    assert!(last.top() >= first.bottom(), "the tiles wrap to a second row: {first:?} {last:?}");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "A mark").scroll_to_me();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "A mark").click();
    h.run_steps(3);
    let ui = h.state().as_ref().unwrap();
    assert_eq!(ui.theme_layout_shown().logo, LogoStyle::Mark, "the clicked tile's style is chosen");
    assert_ne!(ui.settings.logo, LogoStyle::Mark, "it is part of the draft, not saved by the click");
}

/// Density (Settings > Appearance) changes the whole launcher, not only the cards: in Compact a
/// table's buttons and its rows are shorter than in Comfortable.
#[test]
fn compact_density_makes_table_controls_and_rows_shorter() {
    let (mut h, _) = harness(ViewMode::Table, egui::Theme::Dark, true);
    h.run_steps(4);
    // The height of an Install button, and the least distance from one to the next (one row).
    let measure = |h: &Harness<'_, Option<LauncherUi>>| {
        let mut rects: Vec<_> = h.query_all_by_label("Install").map(|node| node.rect()).collect();
        rects.sort_by(|a, b| a.top().total_cmp(&b.top()));
        let row = rects.windows(2).map(|pair| pair[1].top() - pair[0].top()).filter(|step| *step > 1.0).fold(f32::INFINITY, f32::min);
        (rects.first().expect("the table offers an app to install").height(), row)
    };
    let (comfortable_button, comfortable_row) = measure(&h);
    assert!(comfortable_row.is_finite(), "the table has two rows with Install");
    h.state_mut().as_mut().unwrap().settings.compact_density = true;
    h.run_steps(4);
    let (compact_button, compact_row) = measure(&h);
    assert!(compact_button < comfortable_button, "Compact buttons are shorter: {compact_button} against {comfortable_button}");
    assert!(compact_row < comfortable_row, "Compact rows are shorter: {compact_row} against {comfortable_row}");
}

/// Appearance opens like a dropdown in the Settings side menu: while it is open its pages (Themes,
/// Customize, Display, App icons) show under it and it reports itself expanded. It opens on Theme, each page
/// shows only its own rows, and opening it again after another category starts on Theme again.
#[test]
fn appearance_opens_its_pages_under_it_in_the_settings_menu() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    // The Themes page's note about Match suite shows with the ThemeCraft sync flag.
    h.state_mut().as_mut().unwrap().set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { themecraft_sync: true, ..Default::default() });
    open_settings_category(&mut h, "Appearance");
    let expanded =
        |h: &Harness<'_, Option<LauncherUi>>| settings_menu_tile(h, "Appearance").expect("Appearance").accesskit_node().data().is_expanded();
    assert_eq!(expanded(&h), Some(true), "open, Appearance reports its pages shown");
    // A text only the Themes page has, one only Display has, and one only App icons has.
    let (mode, density, icons) = ("Match suite follows the theme chosen in ThemeCraft.", "Comfortable gives controls more room.", "Custom app icons");
    let tile = settings_menu_tile(&h, "Themes").expect("the Themes page").rect();
    assert!(tile.top() > settings_menu_tile(&h, "Appearance").unwrap().rect().bottom() - 0.5, "the pages hang under Appearance");
    assert!(h.query_by_label(mode).is_some() && h.query_by_label(density).is_none(), "Appearance opens on Theme");
    for (page, shown, hidden) in [("Display", density, mode), ("App icons", icons, density)] {
        settings_menu_tile(&h, page).unwrap_or_else(|| panic!("the {page} page")).click();
        h.run_steps(4);
        assert!(h.query_by_label(shown).is_some() && h.query_by_label(hidden).is_none(), "{page} shows its own rows only");
    }
    settings_menu_tile(&h, "Updates").expect("Updates").click();
    h.run_steps(4);
    assert!(settings_menu_tile(&h, "Display").is_none(), "closed, Appearance shows no pages");
    assert_eq!(expanded(&h), Some(false));
    settings_menu_tile(&h, "Appearance").expect("Appearance").click();
    h.run_steps(4);
    assert!(h.query_by_label(mode).is_some(), "opened again, Appearance starts on Theme");
    // By keyboard: the pages are the focus stops right after their category, and Enter opens one.
    settings_menu_tile(&h, "Appearance").expect("Appearance").focus();
    h.run_steps(2);
    for page in ["Themes", "Customize", "Display"] {
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert!(settings_menu_tile(&h, page).is_some_and(|tile| tile.is_focused()), "Tab reaches {page}");
    }
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert!(h.query_by_label(density).is_some() && h.query_by_label(mode).is_none(), "Enter opens Display");
    // Opening a category below takes the pages away above it. It keeps the focus all the same.
    settings_menu_tile(&h, "Storage").expect("Storage").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert!(settings_menu_tile(&h, "Display").is_none(), "Enter opens Storage");
    assert!(settings_menu_tile(&h, "Storage").is_some_and(|tile| tile.is_focused()), "Storage keeps the focus");
}

/// The Classic theme's cards are one height at every window width, as they were before the design
/// system, and wider than tall. In a window of one column the first one fits with its buttons.
#[test]
fn classic_cards_are_one_height_at_every_width_and_fit_a_single_column_window() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.state_mut().as_mut().unwrap().settings.theme_source = artcraft_launcher_ui_egui::theme_suite::ThemeSource::Legacy;
    let cards = [982.0, 1280.0, 1920.0, 2560.0].map(|width| {
        h.set_size(egui::vec2(width, 1000.0));
        h.run_steps(6);
        h.get_by_label("PhotoCraft details").rect()
    });
    for card in cards {
        assert!((card.height() - cards[0].height()).abs() <= 1.0, "one height at every width: {cards:?}");
        assert!(card.width() > card.height(), "wider than tall: {card:?}");
    }
    h.set_size(egui::vec2(720.0, 700.0));
    h.run_steps(6);
    let first = h.query_all_by_label_contains(" details").map(|node| node.rect()).min_by(|a, b| a.top().total_cmp(&b.top())).expect("a card");
    assert!(first.height() < first.width() * 0.6, "one column: the card keeps its own height: {first:?}");
    assert!(first.bottom() < h.ctx.content_rect().bottom(), "the first card must fit with its buttons: {first:?}");
}

#[test]
fn the_first_legacy_card_fits_a_single_column_window() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.state_mut().as_mut().unwrap().settings.theme_source = artcraft_launcher_ui_egui::theme_suite::ThemeSource::Legacy;
    h.set_size(egui::vec2(720.0, 700.0));
    h.run_steps(6);
    let first = h.query_all_by_label_contains(" details").map(|node| node.rect()).min_by(|a, b| a.top().total_cmp(&b.top())).expect("a card");
    assert!(first.bottom() < h.ctx.content_rect().bottom(), "the first card must fit with its buttons: {first:?}");
}

/// In a window too short for the Live preview and the save bar together, the bar keeps its
/// place under the column, in view, and the preview scrolls above it.
#[test]
fn the_save_bar_stays_in_view_in_a_short_window() {
    let mut h = theme_builder();
    h.set_size(egui::vec2(1280.0, 700.0));
    h.run_steps(4);
    flip_switch(&mut h, "Compact cards");
    h.run_steps(8);
    for width in [1280.0, 720.0, 560.0] {
        h.set_size(egui::vec2(width, 700.0));
        h.run_steps(8);
        for label in ["Discard", "Save as new"] {
            let rect = h.get_by_role_and_label(egui::accesskit::Role::Button, label).rect();
            assert!(h.ctx.content_rect().contains_rect(rect), "{label} out of view at {width}: {rect:?}");
        }
    }
}

/// Leaving Appearance with theme changes unsaved asks first, by the Done arrow or by another
/// category. Cancel stays with the changes; Discard drops them and goes where the click led.
#[test]
fn leaving_appearance_with_unsaved_theme_changes_asks_first() {
    use egui::accesskit::Role;
    let mut h = theme_builder();
    let unsaved = |h: &Harness<'_, Option<LauncherUi>>| h.state().as_ref().unwrap().theme_has_unsaved_changes();
    let asking = |h: &Harness<'_, Option<LauncherUi>>| h.query_by_label("Save your theme changes?").is_some();
    let in_settings = |h: &Harness<'_, Option<LauncherUi>>| h.query_by_label("Done").is_some();
    let answer = |h: &mut Harness<'_, Option<LauncherUi>>, label: &str| {
        h.get_by_role_and_label(Role::Button, label).click();
        h.run_steps(4);
    };

    flip_switch(&mut h, "Compact cards");
    h.get_by_label("Done").click();
    h.run_steps(4);
    assert!(asking(&h) && in_settings(&h), "the Done arrow asks, and Settings stays open behind the question");
    answer(&mut h, "Cancel · Match suite");
    assert!(!asking(&h) && unsaved(&h) && in_settings(&h), "Cancel keeps the changes and the page");
    assert!(h.query_by_label("Compact cards").is_some(), "Cancel stays on Customize");

    settings_menu_tile(&h, "General").expect("General in the menu").click();
    h.run_steps(4);
    assert!(asking(&h) && h.query_by_label("Compact cards").is_some(), "another category asks, with Customize still behind");
    answer(&mut h, "Discard · Match suite");
    assert!(!asking(&h) && !unsaved(&h), "Discard drops the changes");
    assert!(in_settings(&h) && h.query_by_label("Compact cards").is_none(), "and opens the category that was clicked");

    open_settings_page(&mut h, "Appearance", "Customize");
    flip_switch(&mut h, "Compact cards");
    h.get_by_label("Done").click();
    h.run_steps(4);
    assert!(asking(&h));
    answer(&mut h, "Discard · Match suite");
    assert!(!unsaved(&h) && !in_settings(&h), "Discard after the Done arrow leaves Settings");
}

/// The Theme page's editor works on a draft: a colour typed into a hex field restyles the window
/// at once as unsaved changes, the Theme setting stays as it was, and Discard brings the shown
/// theme back. The save bar is there only while there is a draft, and on a built-in theme it has
/// no Save: Save as new and Discard are the two buttons.
#[test]
fn a_colour_typed_in_the_theme_editor_shows_until_discarded() {
    use egui::accesskit::Role;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 1100.0));
    h.run_steps(4);
    open_settings_page(&mut h, "Appearance", "Customize");
    let accent = |h: &Harness<'_, Option<LauncherUi>>| artcraft_launcher_ui_egui::theme::Tokens::get(&h.ctx).accent;
    let off = |h: &Harness<'_, Option<LauncherUi>>, label: &str| h.get_by_role_and_label(Role::Button, label).accesskit_node().is_disabled();
    let (before, source) = (accent(&h), h.state().as_ref().unwrap().settings.theme_source);
    assert_eq!(save_bar_buttons(&h), [""; 0], "no save bar before an edit");
    // The side menu's Customize row says when changes wait there.
    let waiting = |h: &Harness<'_, Option<LauncherUi>>| h.get_by_role_and_label(Role::Button, "Customize").accesskit_node().description();
    assert_eq!(waiting(&h), None);
    assert!(h.query_by_label("No changes").is_none() && h.query_by_label("Unsaved changes").is_none());
    type_colour(&mut h, "Accent", "#2a9d4b");
    assert_ne!(accent(&h), before, "the typed accent shows at once");
    h.get_by_label("Unsaved changes");
    assert_eq!(save_bar_buttons(&h), ["Discard", "Save as new"], "a built-in theme is never saved over");
    assert!(!off(&h, "Save as new") && !off(&h, "Discard"), "an edit can be saved as a new theme, or dropped");
    // The bar is in the column beside the page, under the preview, so it does not scroll away.
    let (discard, preview) = (h.get_by_role_and_label(Role::Button, "Discard").rect(), h.get_by_label("Live preview").rect());
    let field = colour_swatch(&h, "Accent").rect();
    assert_eq!(waiting(&h).as_deref(), Some("Unsaved changes"), "the menu does not say that changes wait on Customize");
    assert!(discard.left() > field.right() && discard.top() > preview.bottom(), "the save bar is not under the Live preview: {discard:?}");
    assert_eq!(h.state().as_ref().unwrap().settings.theme_source, source, "a draft changes no setting");
    // The first edit adds the Name row above the colours; the field in the picker keeps the keyboard.
    let first = accent(&h);
    colour_swatch(&h, "Accent").click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::TextInput, "Hex value").click();
    h.run_steps(2);
    h.key_press(egui::Key::End);
    for typed in ["ff", "00"] {
        h.key_press(egui::Key::Backspace);
        h.key_press(egui::Key::Backspace);
        h.get_by_role_and_label(Role::TextInput, "Hex value").type_text(typed);
        h.run_steps(4);
    }
    colour_swatch(&h, "Accent").click();
    h.run_steps(4);
    assert_ne!(accent(&h), first, "a second colour typed in the same field shows too");
    // A name of two words: the space typed before the second word stays.
    h.get_by_role_and_label(Role::TextInput, "Name").scroll_to_me();
    h.run_steps(4);
    h.get_by_role_and_label(Role::TextInput, "Name").click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    for typed in ["Moss ", "green"] {
        h.get_by_role_and_label(Role::TextInput, "Name").type_text(typed);
        h.run_steps(2);
    }
    assert!(h.query_all_by_label("Moss green").next().is_some(), "the theme did not take the name as typed");
    // Even in a short window a long draft name must leave the pinned actions reachable.
    h.get_by_role_and_label(Role::TextInput, "Name").type_text(&" evergreen".repeat(20));
    h.set_size(egui::vec2(1280.0, 700.0));
    h.run_steps(8);
    let save = h.get_by_role_and_label(Role::Button, "Save as new").rect();
    assert!(save.top() > 0.0 && save.bottom() < 700.0, "a long name pushed Save out of reach: {save:?}");
    h.get_by_role_and_label(Role::Button, "Discard").scroll_to_me();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Discard").click();
    h.run_steps(4);
    assert_eq!(accent(&h), before, "Discard shows the theme as it was");
    assert!(h.query_by_label("Unsaved changes").is_none());
    assert_eq!(save_bar_buttons(&h), [""; 0], "the bar goes with the draft");
    assert_eq!(waiting(&h), None, "the menu's mark goes with the draft");
}

/// Every Settings page has the same shell, so the side menu stays where it is from page to page,
/// on a wide window too. The Theme page once widened the shell for two columns, and the menu
/// jumped left whenever it opened (a page may scroll, the shell does not widen).
#[test]
fn the_settings_menu_stays_put_from_page_to_page() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(2000.0, 1104.0));
    h.run_steps(4);
    open_settings_category(&mut h, "Appearance");
    let menu = |h: &Harness<'_, Option<LauncherUi>>| settings_menu_tile(h, "General").expect("the General tile").rect();
    let on_theme = menu(&h);
    for page in ["Customize", "Display", "App icons", "Updates", "Advanced"] {
        settings_menu_tile(&h, page).unwrap_or_else(|| panic!("the {page} tile")).click();
        h.run_steps(4);
        let moved = menu(&h);
        assert!((moved.left() - on_theme.left()).abs() < 0.5, "the menu moved between Theme and {page}: {on_theme:?} {moved:?}");
    }
}

/// The Settings side menu is one joined list while corners are square. Rounded corners part its
/// buttons, so they never touch, and Spacing widens the gap.
#[test]
fn rounded_corners_part_the_settings_side_menu_by_the_spacing() {
    use egui::accesskit::Role;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1440.0, 1000.0));
    h.run_steps(4);
    open_settings_page(&mut h, "Appearance", "Customize");
    let gap = |h: &Harness<'_, Option<LauncherUi>>| {
        let (general, updates) = (h.get_by_role_and_label(Role::Button, "General").rect(), h.get_by_role_and_label(Role::Button, "Updates").rect());
        updates.top() - general.bottom()
    };
    assert!(gap(&h).abs() < 0.5, "square corners keep the joined list: {}", gap(&h));
    h.get_by_role_and_label(Role::Button, "Rounded").scroll_to_me();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Rounded").click();
    h.run_steps(4);
    h.get_by_label("Unsaved changes");
    let rounded = gap(&h);
    assert!(rounded >= 1.0, "rounded buttons touch: {rounded}");
    h.state_mut().as_mut().unwrap().settings.spacing_pct = 200;
    h.run_steps(4);
    assert!(gap(&h) > rounded, "Spacing did not widen the menu's gaps: {rounded} to {}", gap(&h));
}

/// Choosing Compact in Settings > Appearance changes the page it is on at once: the Density
/// control itself is shorter, and choosing Comfortable gives it its room back.
#[test]
fn choosing_compact_in_settings_makes_its_own_control_shorter() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    open_settings_page(&mut h, "Appearance", "Display");
    let height = |h: &Harness<'_, Option<LauncherUi>>, label: &str| h.get_by_label(label).rect().height();
    let comfortable = height(&h, "Compact");
    h.get_by_label("Compact").click();
    h.run_steps(4);
    assert!(h.state().as_ref().unwrap().settings.compact_density);
    let compact = height(&h, "Compact");
    assert!(compact < comfortable, "the control is shorter in Compact: {compact} against {comfortable}");
    h.get_by_label("Comfortable").click();
    h.run_steps(4);
    assert!((height(&h, "Compact") - comfortable).abs() < 0.5, "Comfortable gives the room back");
}

/// At every window width, an Appearance row's control stays clear of the row's text: a control
/// too wide for the room beside its name and help goes under them instead of over them (#1968).
#[test]
fn appearance_controls_never_cover_their_rows_text() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 900.0));
    h.run_steps(4);
    open_settings_category(&mut h, "Appearance");
    // The help under each row's name, the widest part of the row's text, page by page.
    let pages: [(&str, &[&str]); 2] = [
        // The chosen theme's row of actions: its state line beside its Customize button.
        ("Themes", &["Built-in. Customize it, then Save as new makes a theme of your own."]),
        (
            "Display",
            &[
                "Follow the system or choose a mode. The same for every theme.",
                "Comfortable gives controls more room.",
                "Scales text only. Controls and icons stay the same size.",
                "Sets app icon size on cards in Apps and Nightly. The View button in Apps sets it too.",
            ],
        ),
    ];
    for (page, helps) in pages {
        settings_menu_tile(&h, page).expect("the Appearance page").click();
        h.run_steps(4);
        // Both Settings layouts: two columns (from 640 points of page) and three (from 1040).
        for width in (660..=1200).step_by(20) {
            h.set_size(egui::vec2(width as f32, 900.0));
            h.run_steps(4);
            let controls: Vec<egui::Rect> = h
                .query_all_by_role(egui::accesskit::Role::Button)
                .chain(h.query_all_by_role(egui::accesskit::Role::ComboBox))
                .map(|node| node.rect())
                .collect();
            for help in helps {
                let text = h.get_by_label(help).rect();
                for control in &controls {
                    assert!(!control.shrink(0.5).intersects(text), "{page}: at {width} points a control {control:?} covers {help:?} {text:?}");
                }
            }
        }
    }
    // Where there is room, the control stays beside its text rather than under it.
    h.set_size(egui::vec2(1440.0, 900.0));
    h.run_steps(4);
    let help = h.get_by_label("Comfortable gives controls more room.").rect();
    let compact = h.get_by_label("Compact").rect();
    assert!(compact.left() > help.right() && compact.top() < help.bottom(), "a wide row keeps Density beside its help: {compact:?} {help:?}");
}

/// A Settings row is as tall as its text needs. In Compact with the largest text size, at a width
/// where the help under "Text size" wraps to a second line, that help stays above the next row.
#[test]
fn a_compact_settings_row_grows_to_hold_help_that_wraps() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    open_settings_page(&mut h, "Appearance", "Display");
    h.get_by_label("Compact").click();
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Text size").click();
    h.run_steps(4);
    h.get_by_label("125%").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.text_scale_pct, Some(125));
    // The help's height at each width: the least is one line, and a wrapped help is taller.
    let mut heights = Vec::new();
    for width in (760..=1280).step_by(20) {
        h.set_size(egui::vec2(width as f32, 820.0));
        h.run_steps(4);
        let help = h.get_by_label("Scales text only. Controls and icons stay the same size.").rect();
        let next = h.get_by_label("Icon size").rect();
        assert!(help.bottom() <= next.top(), "at {width} wide the help ends at {} and the next row starts at {}", help.bottom(), next.top());
        heights.push(help.height());
    }
    let one_line = heights.iter().copied().fold(f32::INFINITY, f32::min);
    assert!(heights.iter().any(|height| *height > one_line * 1.5), "no width made the help wrap, so the rows were never under test");
}

/// A "Storage locations" row is as tall as its name and folder need. Its buttons are in the
/// middle of the row, so a row that holds its text has the folder end no further under them than
/// the name starts above them. In Compact with the largest text size that is still so.
#[test]
fn a_compact_storage_location_holds_its_folder_at_the_largest_text_size() {
    let picked = Rc::new(RefCell::new(Some("/Volumes/Craft Apps".to_owned())));
    let (mut h, _) = folder_harness(picked);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(8);
    open_settings_page(&mut h, "Appearance", "Display");
    h.get_by_label("Compact").click();
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Text size").click();
    h.run_steps(4);
    h.get_by_label("125%").click();
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.text_scale_pct, Some(125));
    open_settings_category(&mut h, "Storage");
    h.get_all_by_label("Change").next().expect("the install folder's Change button").click();
    h.run_steps(4);
    let folder = h.get_by_label("/Volumes/Craft Apps").rect();
    let middle = h.get_all_by_label("Change").next().expect("the install folder's Change button").rect().center().y;
    let name = h
        .get_all_by_label("Installed apps")
        .map(|node| node.rect())
        .filter(|rect| rect.top() < folder.top())
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the row's name is above its folder");
    assert!(
        folder.bottom() - middle <= middle - name.top(),
        "the folder ends {} under the middle of the row and the name starts {} above it",
        folder.bottom() - middle,
        middle - name.top()
    );
}

/// The frame in which Compact is chosen is Compact already: the Density control, drawn before the
/// choice was known, is not shown at its Comfortable height for one more frame.
#[test]
fn the_frame_that_chooses_compact_is_drawn_compact() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    open_settings_page(&mut h, "Appearance", "Display");
    let comfortable = h.get_by_label("Compact").rect().height();
    h.get_by_label("Compact").click();
    for _ in 0..4 {
        h.step();
        if h.state().as_ref().unwrap().settings.compact_density {
            break;
        }
    }
    assert!(h.state().as_ref().unwrap().settings.compact_density, "the click chose Compact");
    let compact = h.get_by_label("Compact").rect().height();
    assert!(compact < comfortable, "the control is shorter in the frame of the choice: {compact} against {comfortable}");
}

/// Pressing Escape while a Settings dropdown is open closes only the dropdown; a second Escape
/// closes Settings.
#[test]
fn escape_in_settings_dropdown_closes_only_the_dropdown() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    open_settings_page(&mut h, "Appearance", "Display");
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Text size").click();
    h.run_steps(4);
    h.get_by_label("125%");

    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(h.query_by_label("125%").is_none(), "first Escape closes the dropdown");
    assert!(h.query_by_label("Done").is_some(), "Settings stays open after dismissing the dropdown");

    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(h.query_by_label("Done").is_none(), "second Escape closes Settings");
}

/// Pressing Escape while the Details version menu is open closes only the menu; a second Escape
/// closes the Details drawer.
#[test]
fn escape_in_details_version_menu_closes_only_the_menu() {
    let (mut h, _, _) = details_version_list(Some(signed_photocraft("0.5.0")), vec![signed_photocraft("0.5.0"), signed_photocraft("0.4.0")]);
    assert!(egui::Popup::is_any_open(&h.ctx), "the version menu popup must be open before pressing Escape");

    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(!egui::Popup::is_any_open(&h.ctx), "first Escape closes the version menu");
    assert!(h.query_by_label("Close (Esc)").is_some(), "Details stays open after dismissing the version menu");

    h.key_press(egui::Key::Escape);
    h.run_steps(30);
    assert!(h.query_by_label("Close (Esc)").is_none(), "second Escape closes Details");
}

/// Clicking "Nightly settings" from the Nightly page opens Settings on Advanced, even when
/// another Settings category was visited earlier.
#[test]
fn nightly_settings_button_opens_advanced_settings_category() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 820.0));
    h.run_steps(4);
    open_settings_category(&mut h, "Appearance");
    h.get_by_label("Done").click();
    h.run_steps(4);

    h.state_mut().as_mut().unwrap().settings.nightly_enabled = true;
    h.run_steps(4);
    h.get_by_label("Nightly").click();
    h.run_steps(4);
    h.get_by_label("Nightly settings").click();
    h.run_steps(4);

    // Advanced shows the Developer builds (Nightly) section; Appearance does not.
    h.get_by_label("Turn off Nightly builds");
}

/// Settings > Appearance > Layout: Card height makes the cards of the Apps grid taller, and a
/// Card gap of 0 has neighbouring cards share one edge, in a row and from row to row.
#[test]
fn card_height_and_gap_reshape_the_apps_grid() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1440.0, 1000.0));
    h.run_steps(4);
    // The first card, and how far its nearest neighbours are to the right and below.
    let grid = |h: &Harness<'_, Option<LauncherUi>>| {
        // Every card with a details page is a button named "<app> details".
        let cards: Vec<egui::Rect> = h.query_all_by_label_contains(" details").map(|card| card.rect()).collect();
        let first = *cards.iter().min_by(|a, b| (a.top(), a.left()).partial_cmp(&(b.top(), b.left())).unwrap()).expect("cards");
        let nearest = |gaps: Vec<f32>| gaps.into_iter().fold(f32::INFINITY, f32::min);
        let right = nearest(
            cards.iter().filter(|c| (c.top() - first.top()).abs() < 1.0 && c.left() > first.left()).map(|c| c.left() - first.right()).collect(),
        );
        let below = nearest(
            cards.iter().filter(|c| (c.left() - first.left()).abs() < 1.0 && c.top() > first.top()).map(|c| c.top() - first.bottom()).collect(),
        );
        assert!(right.is_finite() && below.is_finite(), "the grid has a second column and a second row");
        (first, right, below)
    };
    let (card, right, below) = grid(&h);
    assert!(right > 1.0 && below > 1.0, "cards start apart: {right} {below}");
    let details = artcraft_launcher_core::details::AppDetails::by_id("photocraft").expect("PhotoCraft details");
    let about = details.paragraphs().next().expect("PhotoCraft has a paragraph about it");
    assert!(h.query_by_label(about).is_none(), "a card of the usual height shows its tagline only");

    h.state_mut().as_mut().unwrap().settings.card_gap_pct = 0;
    h.run_steps(4);
    let (joined, right, below) = grid(&h);
    assert!(right <= 0.0 && right > -2.0, "neighbours in a row share an edge: {right}");
    assert!(below <= 0.0 && below > -2.0, "rows share an edge: {below}");
    assert!(joined.width() >= card.width(), "the room the gaps took goes to the cards");

    h.state_mut().as_mut().unwrap().settings.card_shape_pct = 25;
    h.run_steps(4);
    let (tall, _, below) = grid(&h);
    assert!(tall.height() > joined.height() * 1.3, "the cards are taller: {} from {}", tall.height(), joined.height());
    assert!(below <= 0.0 && below > -2.0, "taller rows still share an edge: {below}");
    // The text follows the card: the room is used for the paragraph about the app, inside the
    // card, and the details page's headline stays on that page.
    let text = h.get_by_label(about).rect();
    let photocraft = h.get_by_label("PhotoCraft details").rect();
    assert!(photocraft.contains_rect(text), "the paragraph is inside its card: {text:?} in {photocraft:?}");
    assert!(h.query_by_label(details.headline).is_none(), "a card shows two texts, not three");
    let icon_before = h.get_by_label("PhotoCraft icon").rect().size();

    // Half way, the cards are square, and stay square when the window changes their width.
    h.state_mut().as_mut().unwrap().settings.card_shape_pct = 50;
    let mut widths = Vec::new();
    for window in [1440.0, 1280.0] {
        h.set_size(egui::vec2(window, 1000.0));
        h.run_steps(4);
        let (square, _, _) = grid(&h);
        assert!((square.width() - square.height()).abs() <= 1.0, "square at {window}: {square:?}");
        widths.push(square.width());
    }
    assert!((widths[0] - widths[1]).abs() > 1.0, "the two windows give cards of different widths");

    // At the end of the slider the cards are taller than wide, and each keeps its parts inside:
    // the icon, the text and the button.
    h.state_mut().as_mut().unwrap().settings.card_shape_pct = 100;
    h.run_steps(4);
    let (portrait, _, _) = grid(&h);
    assert!(portrait.height() > portrait.width() * 1.5, "{portrait:?}");
    let photocraft = h.get_by_label("PhotoCraft details").rect();
    let icon = h.get_by_label("PhotoCraft icon").rect();
    // The icon does not grow to fill the room: it keeps the size Icon size gives it.
    assert!(photocraft.contains_rect(icon), "the icon is inside its card: {icon:?} in {photocraft:?}");
    assert!((icon.size() - icon_before).length() < 0.5, "the icon kept its size: {:?} from {icon_before:?}", icon.size());
    let text = h.get_by_label(about).rect();
    assert!(photocraft.contains_rect(text) && text.top() >= icon.bottom(), "the text is under the icon: {text:?} under {icon:?}");
}

/// The card controls are on the Customize page, with the theme they belong to, and not on Display.
/// The live preview's sample card follows them.
#[test]
fn the_theme_page_offers_the_card_options() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 1100.0));
    h.run_steps(4);
    open_settings_page(&mut h, "Appearance", "Customize");
    for label in ["Card height", "Card gap"] {
        h.get_by_role_and_label(egui::accesskit::Role::Slider, label);
    }
    // The live preview's sample card follows: a taller card pushes the parts under it down, and a
    // wider gap pushes them further.
    let parts_top = |h: &Harness<'_, Option<LauncherUi>>| h.get_by_label("Primary").rect().top();
    let usual = parts_top(&h);
    h.state_mut().as_mut().unwrap().settings.card_shape_pct = 50;
    h.run_steps(4);
    let tall = parts_top(&h);
    assert!(tall > usual, "the sample card grew with Card height: {usual} to {tall}");
    h.state_mut().as_mut().unwrap().settings.card_gap_pct = 200;
    h.run_steps(4);
    assert!(parts_top(&h) > tall, "the second card moved away with Card gap");

    // The switch changes the theme's draft, which the window draws. Nothing is saved by the click.
    h.get_by_label("Color on hover").scroll_to_me();
    h.run_steps(4);
    h.get_by_label("Color on hover").click();
    h.run_steps(4);
    let ui = h.state().as_ref().unwrap();
    assert!(ui.theme_layout_shown().card_colour_hover, "the draft has the colour on hover");
    assert!(!ui.settings.card_colour_hover, "the click saved nothing");
    assert!(artcraft_launcher_ui_egui::card_style::CardStyle::get(&h.ctx).colour_hover, "the window draws the draft");

    // Card style is the theme's as well: Classic changes the draft, and saves nothing.
    use artcraft_launcher_ui_egui::card_style::CardLook;
    h.get_by_label("Classic").scroll_to_me();
    h.run_steps(4);
    h.get_by_label("Classic").click();
    h.run_steps(4);
    let ui = h.state().as_ref().unwrap();
    assert_eq!((ui.theme_layout_shown().card_look, ui.settings.card_look), (CardLook::Classic, CardLook::Modern));
    assert_eq!(artcraft_launcher_ui_egui::card_style::CardStyle::get(&h.ctx).look, CardLook::Classic, "the window draws the draft");

    // Spacing is the theme's too: on Customize, through the same draft.
    h.get_by_role_and_label(egui::accesskit::Role::Slider, "Spacing");
    open_settings_page(&mut h, "Appearance", "Display");
    for label in ["Card height", "Card gap", "Color on hover", "Compact cards", "Restore defaults", "Spacing", "Group apps not installed"] {
        assert!(h.query_by_label(label).is_none(), "Display keeps only what is the same for every theme, not {label}");
    }
    for label in ["Mode", "Density", "Text size", "Icon size"] {
        h.get_by_label(label);
    }
    // How Apps is grouped is behaviour, not look: it is on General. The draft made above is
    // asked about on the way out of Appearance.
    settings_menu_tile(&h, "General").expect("General").click();
    h.run_steps(4);
    h.get_by(|n| n.role() == egui::accesskit::Role::Button && n.label().is_some_and(|l| l.starts_with("Discard · "))).click();
    h.run_steps(4);
    h.get_by_label("Group apps not installed");
}

/// Compact cards gives minimal cards on Apps: the icon, the name and the buttons stay, the
/// description and the publisher's line go. Off brings them back.
#[test]
fn compact_cards_show_only_icon_name_and_buttons() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 1000.0));
    h.run_steps(4);
    let tagline = artcraft_launcher_core::CraftApp::by_id("photocraft").expect("PhotoCraft").tagline;
    let texts = |h: &Harness<'_, Option<LauncherUi>>| (h.query_all_by_label(tagline).count(), h.query_all_by_label_contains("By ArtCraft").count());
    let (taglines, bylines) = texts(&h);
    assert!(taglines > 0 && bylines > 0, "cards show their description and publisher");
    let buttons = h.query_all_by_role(egui::accesskit::Role::Button).count();

    h.state_mut().as_mut().unwrap().settings.card_minimal = true;
    h.run_steps(4);
    assert_eq!(texts(&h), (0, 0), "minimal cards show neither");
    h.get_by_label("PhotoCraft icon");
    h.get_by_label("PhotoCraft details");
    assert_eq!(h.query_all_by_role(egui::accesskit::Role::Button).count(), buttons, "every button is still there");

    h.state_mut().as_mut().unwrap().settings.card_minimal = false;
    h.run_steps(4);
    assert_eq!(texts(&h), (taglines, bylines));
}

/// A Compact card has its name centred on the icon beside it (Nightly's own test is in
/// `nightly.rs`). A card with its description has the name at the top of the icon, above the
/// icon's centre.
#[test]
fn a_compact_cards_name_is_centred_on_its_icon() {
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 1000.0));
    h.run_steps(4);
    // How far the name's centre is under the icon's, for the name that is beside `icon`.
    let offset = |h: &Harness<'_, Option<LauncherUi>>, icon: &str| {
        let icon = h.get_by_label(icon).rect();
        let name = h
            .query_all_by_label("PhotoCraft")
            .map(|name| name.rect())
            .find(|name| name.left() >= icon.right() && name.left() < icon.right() + 40.0 && name.intersects(icon.expand2(egui::vec2(400.0, 0.0))))
            .expect("the name beside the icon");
        (name.center().y - icon.center().y, name.height(), icon.height())
    };
    let (full, _, _) = offset(&h, "PhotoCraft icon");
    assert!(full < -4.0, "with a description the name is above the icon's centre: {full}");

    h.state_mut().as_mut().unwrap().settings.card_minimal = true;
    h.run_steps(4);
    let (compact, name_h, icon_h) = offset(&h, "PhotoCraft icon");
    assert!(compact.abs() <= 1.5, "the name is centred on the icon: {compact}");
    assert!(name_h < icon_h, "the name is its own height, not the icon's: {name_h} in {icon_h}");
}

/// A Classic card says what a Modern card says of an app not installed (the size of its
/// download, in the texts above the buttons), and its menu has the same links: the strip links only to the
/// repository.
#[test]
fn a_classic_card_keeps_the_download_size_and_the_menus_links() {
    use artcraft_launcher_ui_egui::card_style::CardLook;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 1400.0));
    h.run_steps(4);
    // Cards of apps not installed that show a size. A Classic card with an update shows one too.
    let sizes = |h: &Harness<'_, Option<LauncherUi>>| {
        let rects = |nodes: Vec<egui_kittest::Node<'_>>| nodes.into_iter().map(|node| node.rect()).collect::<Vec<_>>();
        let (installs, shown) = (rects(h.query_all_by_label("Install").collect()), rects(h.query_all_by_label_contains(" MB").collect()));
        let cards = rects(h.query_all_by_label_contains(" details").collect());
        cards.iter().filter(|card| [&installs, &shown].iter().all(|parts| parts.iter().any(|part| card.contains_rect(*part)))).count()
    };
    let modern = sizes(&h);
    assert!(modern > 0, "a Modern card not installed shows the size of its download");

    h.state_mut().as_mut().unwrap().settings.card_look = CardLook::Classic;
    h.run_steps(4);
    assert_eq!(sizes(&h), modern, "each Classic card not installed shows it too");
    let install = h.get_all_by_label("Install").next().unwrap().rect();
    let size = h.get_all_by_label_contains(" MB").map(|n| n.rect()).find(|size| install.x_range().contains(size.left() + 1.0)).unwrap();
    assert!(size.bottom() <= install.top(), "the size is in the texts, above Install: {size:?} then {install:?}");
    h.get_by_label("More actions for PhotoCraft").click();
    h.run_steps(3);
    for link in ["Website", "GitHub repository", "All releases"] {
        assert!(h.query_by_role_and_label(egui::accesskit::Role::Button, link).is_some(), "{link}");
    }
}

/// On a Classic card a first install says "Installing…" in the row of actions, with no badge above
/// it that still offers the app. A download keeps its badge.
#[test]
fn a_classic_cards_badge_never_contradicts_its_running_job() {
    use artcraft_launcher_ui_egui::card_style::CardLook;
    for (phase, badge) in [(JobPhase::Installing, None), (JobPhase::Downloading { done: 1, total: 4 }, Some("Downloading…"))] {
        let mut events = events();
        events.push(Event::Progress { app: "vectorcraft".into(), phase });
        let (mut h, _) = harness_with(events, ViewMode::Grid, egui::Theme::Dark, true, 1.0);
        h.set_size(egui::vec2(1280.0, 3000.0));
        h.state_mut().as_mut().unwrap().settings.card_look = CardLook::Classic;
        h.run_steps(4);
        let card = h.get_by_label("VectorCraft details").rect();
        let shown = |label: &str| h.query_all_by_label(label).any(|node| card.contains_rect(node.rect()));
        assert!(!shown("Available to install"), "{phase:?}");
        assert!(badge.is_none_or(shown), "{phase:?}");
    }
}

/// Card style: a Classic card has the repository link along its top and Pin in its row of
/// actions, where a Modern card keeps Pin in its menu. It is a taller card, and Pin works there.
#[test]
fn a_classic_card_has_the_link_on_top_and_pin_beside_the_main_button() {
    use artcraft_launcher_ui_egui::card_style::CardLook;
    use egui::accesskit::Role;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 1000.0));
    h.run_steps(4);
    assert!(h.query_by_label("Pin PhotoCraft to top").is_none(), "a Modern card keeps Pin in its menu");
    assert!(h.query_by_label("GitHub: PhotoCraft").is_none());
    let modern = h.get_by_label("PhotoCraft details").rect();

    h.state_mut().as_mut().unwrap().settings.card_look = CardLook::Classic;
    h.run_steps(4);
    let card = h.get_by_label("PhotoCraft details").rect();
    assert!(card.height() > modern.height(), "the strip makes the card taller: {} then {}", modern.height(), card.height());
    let icon = h.get_by_label("PhotoCraft icon").rect();
    let link = h.get_by_role_and_label(Role::Link, "GitHub: PhotoCraft").rect();
    assert!(card.contains_rect(link) && link.bottom() <= icon.top(), "the link is in the card, above the icon: {link:?} {icon:?}");
    assert!(link.center().x > card.center().x, "the link is at the right of the strip");
    let pin = h.get_by_label("Pin PhotoCraft to top").rect();
    assert!(card.contains_rect(pin) && pin.top() >= icon.bottom(), "Pin is in the card, under the icon: {pin:?}");
    // The other parts of a card are still there, each inside the card.
    for label in ["PhotoCraft icon", "More actions for PhotoCraft"] {
        let part = h.query_all_by_label(label).map(|part| part.rect()).find(|part| card.contains_rect(*part));
        let part = part.unwrap_or_else(|| panic!("{label} is in the Classic card"));
        if label != "PhotoCraft icon" {
            assert!(
                (part.center().y - pin.center().y).abs() <= 1.5 && part.left() >= pin.right(),
                "{label} is in Pin's row, after it: {part:?} {pin:?}"
            );
        }
    }
    // At its own height the card has room for the whole date line: it is clear of the buttons by
    // half a line or more, so no part of it is cut.
    let date = h.query_all_by_label_contains("Last updated").map(|date| date.rect()).find(|date| card.contains_rect(*date));
    let date = date.expect("the date of the last release is in the Classic card");
    assert!(pin.top() - date.bottom() >= date.height() / 2.0, "the date is whole, above the buttons: {date:?} {pin:?}");
    h.get_by_label("Pin PhotoCraft to top").click();
    h.run_steps(3);
    assert!(h.state().as_ref().unwrap().settings.is_pinned("photocraft"));
    assert!(h.query_by_label("Unpin PhotoCraft").is_some(), "the button now offers to unpin");
}

/// Compact cards on a Classic card, as its switch says while the style is Classic: the strip
/// stays, with its link above the icon, and the texts a Compact card drops are gone.
#[test]
fn a_compact_classic_card_keeps_its_strip_and_drops_the_other_texts() {
    use artcraft_launcher_ui_egui::card_style::CardLook;
    use egui::accesskit::Role;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 1000.0));
    h.state_mut().as_mut().unwrap().settings.card_look = CardLook::Classic;
    h.run_steps(4);
    let tagline = artcraft_launcher_core::CraftApp::by_id("photocraft").expect("PhotoCraft").tagline;
    let texts = |h: &Harness<'_, Option<LauncherUi>>| {
        [
            h.query_all_by_label(tagline).count(),
            h.query_all_by_label_contains("By ArtCraft").count(),
            h.query_all_by_label_contains("Last updated").count(),
        ]
    };
    assert!(texts(&h).iter().all(|count| *count > 0), "a Classic card shows its tagline, publisher and date: {:?}", texts(&h));
    let buttons = h.query_all_by_role(Role::Button).count();
    let links = h.query_all_by_role(Role::Link).count();

    h.state_mut().as_mut().unwrap().settings.card_minimal = true;
    h.run_steps(4);
    assert_eq!(texts(&h), [0, 0, 0], "a Compact card shows none of them");
    let (link, icon) = (h.get_by_role_and_label(Role::Link, "GitHub: PhotoCraft").rect(), h.get_by_label("PhotoCraft icon").rect());
    assert!(link.bottom() <= icon.top(), "the strip is still above the icon: {link:?} {icon:?}");
    assert_eq!(h.query_all_by_role(Role::Link).count(), links, "every card keeps its link");
    assert_eq!(h.query_all_by_role(Role::Button).count(), buttons, "every button is still there");
}

/// The Themes page is a gallery in three groups. A theme of the person's own is exported to a
/// file the shell saves, and a theme file is added as a theme of its own under Installed, chosen
/// at once. A file that is no theme adds nothing.
#[test]
fn a_theme_is_exported_to_a_file_and_added_from_one_as_installed() {
    use artcraft_launcher_ui_egui::theme_suite::ThemeSource;
    use egui::accesskit::Role;
    #[derive(Default)]
    struct Files {
        saved: Vec<(String, Vec<u8>)>,
        open: Option<Vec<u8>>,
    }
    struct FileHost(Rc<RefCell<Files>>);
    impl Host for FileHost {
        fn theme_files_supported(&self) -> bool {
            true
        }
        fn open_theme_file(&mut self) -> Result<Option<Vec<u8>>, String> {
            Ok(self.0.borrow_mut().open.take())
        }
        fn save_theme_file(&mut self, name: &str, bytes: &[u8]) -> Result<bool, String> {
            self.0.borrow_mut().saved.push((name.to_owned(), bytes.to_vec()));
            Ok(true)
        }
    }
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let files = Rc::new(RefCell::new(Files::default()));
    let mut backend = Some(Fake {
        events: vec![],
        sent: Rc::default(),
        manage: true,
        pictures: Rc::default(),
        asked: vec![],
        downloads: Default::default(),
        clock: Rc::new(Cell::new(NOW)),
    });
    let mut host = FileHost(files.clone());
    let mut h = test_harness_builder(egui::Theme::Dark).with_size(egui::vec2(1280.0, 1400.0)).build_ui_state(
        move |ui, state: &mut Option<LauncherUi>| {
            if let Some(backend) = backend.take() {
                *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), Settings { notify: false, ..Default::default() }));
            }
            if let Some(launcher) = state {
                launcher.logic(ui.ctx(), &mut host);
                launcher.ui(ui, &mut host);
            }
        },
        None,
    );
    h.run_steps(4);
    open_settings_page(&mut h, "Appearance", "Themes");
    let top = |h: &Harness<'_, Option<LauncherUi>>, label: &str| h.get_by_label(label).rect().top();
    assert!(top(&h, "Built-in") < top(&h, "Your themes") && top(&h, "Your themes") < top(&h, "Installed themes"), "three groups, in order");
    h.get_by_label("None yet. Add a theme file someone shared with you.");
    let press = |h: &mut Harness<'_, Option<LauncherUi>>, label: &str| {
        h.get_by_role_and_label(Role::Button, label).scroll_to_me();
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, label).click();
        h.run_steps(8);
    };

    // A theme of the person's own, made from a built-in: its tile is under Your themes, and its
    // row of actions is with it.
    click_button(&mut h, "Modern · Theme");
    flip_switch(&mut h, "Compact cards");
    save_as_new(&mut h);
    let tile = copy_tile(&mut h);
    let name = tile.strip_suffix(" · Theme").expect("a tile's name").to_owned();
    let at = top(&h, &tile);
    assert!(at > top(&h, "Your themes") && at < top(&h, "Installed themes"), "a theme made here is one of Your themes");

    h.get_by_label("Saves this theme as a file to share. Its cards, spacing and logo stay in the launcher.");
    press(&mut h, &format!("Export · {name}"));
    let bytes = {
        let files = files.borrow();
        assert_eq!(files.saved.len(), 1, "one file was saved");
        assert_eq!(files.saved[0].0, name);
        assert!(!files.saved[0].1.is_empty());
        files.saved[0].1.clone()
    };

    // Deleted (Delete asks first, in the row), it is in no group.
    press(&mut h, &format!("Delete · {name}"));
    press(&mut h, &format!("Delete · {name}"));
    assert!(h.query_by_label(&tile).is_none(), "the theme was deleted");
    // The keyboard was on the deleted theme's row: Customize of the row now shown has it.
    let customize = h.get_all_by_label_contains("Customize · ").find(|node| node.accesskit_node().role() == Role::Button).unwrap();
    assert!(customize.accesskit_node().is_focused(), "the keyboard is not lost with the row");
    // What an exported file leaves behind was in view under the row, and is gone with Export.
    assert!(h.query_by_label("Saves this theme as a file to share. Its cards, spacing and logo stay in the launcher.").is_none());
    assert!(h.state().as_ref().unwrap().settings.installed_themes.is_empty());

    // Its file added back: a theme under Installed, chosen, and listed as installed.
    files.borrow_mut().open = Some(bytes);
    press(&mut h, "Add theme from file");
    let ui = h.state().as_ref().unwrap();
    assert_eq!(ui.settings.theme_source, ThemeSource::Mine, "the added theme is chosen");
    let id = ui.settings.own_theme.clone().expect("the added theme's id");
    assert_eq!(ui.settings.installed_themes.iter().collect::<Vec<_>>(), [&id]);
    assert!(top(&h, &tile) > top(&h, "Installed themes"), "a theme added from a file is under Installed");
    h.get_by_label("Added to the themes of every Craft app.");

    // A file that is no theme is refused: nothing is added, and the line under the groups says why.
    files.borrow_mut().open = Some(b"not a theme".to_vec());
    press(&mut h, "Add theme from file");
    let ui = h.state().as_ref().unwrap();
    assert_eq!(ui.settings.installed_themes.len(), 1);
    assert!(h.query_by_label("Added to the themes of every Craft app.").is_none(), "the refusal replaced the line");

    // The chosen theme's Customize opens the Customize page.
    press(&mut h, &format!("Customize · {name}"));
    h.get_by_role_and_label(Role::Slider, "Card height");
}

/// Opens `page` of Appearance, if it is not the one open.
fn appearance_page(h: &mut Harness<'_, Option<LauncherUi>>, page: &str) {
    settings_menu_tile(h, page).unwrap_or_else(|| panic!("the {page} page")).click();
    h.run_steps(4);
}

/// Clicks the button `label`, scrolled into view first: a theme's tile on the Themes page, any
/// other button on Customize.
fn click_button(h: &mut Harness<'_, Option<LauncherUi>>, label: &str) {
    use egui::accesskit::Role;
    appearance_page(h, if label.ends_with(" · Theme") { "Themes" } else { "Customize" });
    h.get_by_role_and_label(Role::Button, label).scroll_to_me();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, label).click();
    h.run_steps(8);
}

/// Save as new in the save bar, under the name it suggests.
fn save_as_new(h: &mut Harness<'_, Option<LauncherUi>>) {
    click_button(h, "Save as new");
    confirm_theme_name(h);
}

/// Save in the pop-up that asks for the new theme's name.
fn confirm_theme_name(h: &mut Harness<'_, Option<LauncherUi>>) {
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Save · Name your theme").click();
    h.run_steps(8);
}

/// The swatch of the colour `name` on the Customize page: its name is followed by the hex value.
fn colour_swatch<'h>(h: &'h Harness<'_, Option<LauncherUi>>, name: &str) -> egui_kittest::Node<'h> {
    let start = format!("{name} #");
    let found = h
        .query_all_by_role(egui::accesskit::Role::ColorWell)
        .find(|node| node.accesskit_node().label().is_some_and(|label| label.starts_with(&start)));
    found.unwrap_or_else(|| panic!("no swatch for {name}"))
}

/// Opens the picker of the colour `name`, types `hex` over its value and closes the picker.
fn type_colour(h: &mut Harness<'_, Option<LauncherUi>>, name: &str, hex: &str) {
    use egui::accesskit::Role;
    colour_swatch(h, name).scroll_to_me();
    h.run_steps(4);
    colour_swatch(h, name).click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::TextInput, "Hex value").click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::TextInput, "Hex value").type_text(hex);
    h.run_steps(4);
    colour_swatch(h, name).click();
    h.run_steps(4);
    assert!(!egui::Popup::is_any_open(&h.ctx), "{name}: the picker closed");
}

fn flip_switch(h: &mut Harness<'_, Option<LauncherUi>>, label: &str) {
    appearance_page(h, "Customize");
    h.get_by_label(label).scroll_to_me();
    h.run_steps(4);
    h.get_by_label(label).click();
    h.run_steps(4);
}

/// Opens the Customize page on a tall window, so the builder's sections are all laid out.
fn theme_builder() -> Harness<'static, Option<LauncherUi>> {
    theme_builder_and_commands().0
}

fn theme_builder_and_commands() -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    let (mut h, sent) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 1100.0));
    h.run_steps(4);
    // Match suite, the theme these tests start on, is offered with the ThemeCraft sync flag.
    h.state_mut().as_mut().unwrap().set_feature_flags(artcraft_launcher_core::protocol::FeatureFlags { themecraft_sync: true, ..Default::default() });
    h.run_steps(2);
    open_settings_page(&mut h, "Appearance", "Customize");
    (h, sent)
}

/// The one tile of a theme of the person's own (named "... copy" by Save as new), by its name.
fn copy_tile(h: &mut Harness<'_, Option<LauncherUi>>) -> String {
    appearance_page(h, "Themes");
    let mut names: Vec<String> = h
        .query_all_by_role(egui::accesskit::Role::Button)
        .filter_map(|node| node.accesskit_node().label())
        .filter(|label| label.ends_with(" copy · Theme"))
        .collect();
    names.dedup();
    assert_eq!(names.len(), 1, "one theme of the person's own: {names:?}");
    names.remove(0)
}

/// A launcher whose theme library is in memory, as the web build's is, loses a saved theme on a
/// reload. The Themes page says so under Your themes, in place of saying every Craft app lists
/// them. The save bar says so beside a draft, and a save there does not send the person to
/// ThemeCraft, which never lists the theme.
#[test]
fn an_in_memory_theme_library_says_its_themes_are_not_kept() {
    let not_kept = "Themes saved here are not kept. They last until the launcher is closed or reloaded.";
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.set_size(egui::vec2(1280.0, 1100.0));
    h.run_steps(4);
    open_settings_category(&mut h, "Appearance");
    assert!(h.query_by_label(not_kept).is_some());
    assert!(h.query_by_label("Themes you save from the editor. Every Craft app lists them.").is_none());

    flip_switch(&mut h, "Compact cards");
    assert!(h.query_by_label(not_kept).is_some(), "the save bar says it beside the draft");
    save_as_new(&mut h);
    assert!(h.query_by_label(not_kept).is_some(), "and beside the save's outcome");
    assert!(h.query_by_label("Saved to your themes and shown in the launcher.").is_some());
    assert!(h.query_by_label_contains("ThemeCraft").is_none(), "no other app has the theme");
}

/// The save bar's buttons on the Customize page, in the order drawn. None of them is there while
/// the bar is not.
fn save_bar_buttons(h: &Harness<'_, Option<LauncherUi>>) -> Vec<&'static str> {
    let there = |label: &&str| h.query_by_role_and_label(egui::accesskit::Role::Button, label).is_some();
    ["Restore defaults", "Discard", "Save as new", "Save"].into_iter().filter(there).collect()
}

/// A theme chosen brings its card layout. Restore defaults is in the save bar only while a
/// built-in theme shows a layout an older launcher saved for it: alone with nothing unsaved,
/// beside Discard and Save as new with a draft. It puts the whole theme back, the draft too.
#[test]
fn restore_defaults_puts_the_theme_back_to_its_own() {
    use artcraft_launcher_ui_egui::theme_layout::ThemeLayout;
    let mut h = theme_builder();
    let saved = |h: &Harness<'_, Option<LauncherUi>>| ThemeLayout::of(&h.state().as_ref().unwrap().settings);
    let own = saved(&h);
    assert_eq!(save_bar_buttons(&h), [""; 0], "nothing to restore on a theme as it came");
    // As a launcher before the builder left it: the cards changed for a built-in theme.
    let older = |h: &mut Harness<'_, Option<LauncherUi>>| {
        let settings = &mut h.state_mut().as_mut().unwrap().settings;
        (settings.card_shape_pct, settings.card_gap_pct, settings.card_colour_hover) = (50, 0, true);
        h.run_steps(4);
    };
    older(&mut h);
    assert_eq!(saved(&h).card_gap_pct, 0, "what was saved before still shows");
    assert_eq!(save_bar_buttons(&h), ["Restore defaults"], "with no draft, Restore defaults is alone");
    assert!(h.query_by_label("Unsaved changes").is_none());
    click_button(&mut h, "Restore defaults");
    assert_eq!(saved(&h), own);
    assert_eq!(save_bar_buttons(&h), [""; 0], "restored, the bar has nothing left to offer");

    // With a draft on top, Restore defaults drops the draft as well.
    older(&mut h);
    flip_switch(&mut h, "Compact cards");
    assert!(h.state().as_ref().unwrap().theme_layout_shown().card_minimal);
    assert_eq!(save_bar_buttons(&h), ["Restore defaults", "Discard", "Save as new"]);
    click_button(&mut h, "Restore defaults");
    let ui = h.state().as_ref().unwrap();
    assert_eq!((ui.theme_layout_shown(), saved(&h)), (own, own));
    assert!(!ui.theme_has_unsaved_changes());

    // Another theme has other cards. A draft alone is Discard's to drop, not Restore defaults'.
    click_button(&mut h, "Classic · Theme");
    let classic = saved(&h);
    assert_ne!(classic, own, "the theme brought its own card layout");
    flip_switch(&mut h, "Compact cards");
    assert_eq!(save_bar_buttons(&h), ["Discard", "Save as new"]);
}

/// Exact colors keeps a picked Headings color that is hard to read, draws it, and says so beside
/// the switch for the mode it is hard to read in. Off, the text is tuned to read and nothing is said.
#[test]
fn exact_colours_say_which_picked_text_is_hard_to_read() {
    let mut h = theme_builder();
    let ink = |h: &Harness<'_, Option<LauncherUi>>| artcraft_launcher_ui_egui::theme::Tokens::get(&h.ctx).ink;
    let pick = egui::Color32::from_rgb(0x22, 0x22, 0x22);
    type_colour(&mut h, "Headings", "#222222");
    let (dark, light) = ("Hard to read in dark mode, kept as picked: Headings.", "Hard to read in light mode, kept as picked: Headings.");
    assert!(ink(&h) != pick && h.query_by_label(dark).is_none());
    flip_switch(&mut h, "Exact colors");
    assert_eq!(ink(&h), pick);
    assert!(h.query_by_label(dark).is_some() && h.query_by_label(light).is_none(), "it reads on the light pages");
    flip_switch(&mut h, "Exact colors");
    assert!(ink(&h) != pick && h.query_by_label(dark).is_none());
}

/// One draft covers everything a theme owns: a colour, a card option and the logo change together
/// as unsaved changes that the window shows, none of them is saved by its click, and Discard
/// drops all three.
#[test]
fn one_draft_covers_the_colours_the_cards_and_the_logo() {
    use artcraft_launcher_ui_egui::brand::LogoStyle;
    let mut h = theme_builder();
    let accent = |h: &Harness<'_, Option<LauncherUi>>| artcraft_launcher_ui_egui::theme::Tokens::get(&h.ctx).accent;
    let (before, settings) = (accent(&h), h.state().as_ref().unwrap().settings.clone());
    let layout = h.state().as_ref().unwrap().theme_layout_shown();

    flip_switch(&mut h, "Compact cards");
    click_button(&mut h, "A mark");
    type_colour(&mut h, "Accent", "#2a9d4b");

    let ui = h.state().as_ref().unwrap();
    let drafted = ui.theme_layout_shown();
    assert!(drafted.card_minimal && drafted.logo == LogoStyle::Mark && accent(&h) != before, "the window shows the draft");
    assert!(artcraft_launcher_ui_egui::card_style::CardStyle::get(&h.ctx).minimal, "the cards are drawn from the draft");
    assert!(ui.theme_has_unsaved_changes());
    assert_eq!(ui.settings, settings, "no click saved anything");

    click_button(&mut h, "Discard");
    let ui = h.state().as_ref().unwrap();
    assert_eq!((ui.theme_layout_shown(), accent(&h)), (layout, before), "Discard drops every part of the draft");
    assert!(!ui.theme_has_unsaved_changes());
    assert_eq!(ui.settings, settings);
}

/// The Live preview's parts share lines in a narrow column: each stays inside it, and the switch
/// beside the field does not run over it.
#[test]
fn the_live_previews_parts_stay_inside_their_column() {
    use egui::accesskit::Role;
    let h = theme_builder();
    let wide = h.get_by_role_and_label(Role::ProgressIndicator, "Downloading").rect();
    // The bar takes the column's width, which a part that is too wide would grow with it: the header
    // above ends where the page does and does not move.
    let page = h.get_by_role_and_label(Role::Button, "Settings").rect();
    assert!(wide.right() < page.right(), "the column {wide:?} runs past the page, which ends with {page:?}");
    for (role, label) in [(Role::Button, "Danger"), (Role::Button, "Update all"), (Role::TextInput, "Field"), (Role::Switch, "Switch")] {
        let part = h.get_by_role_and_label(role, label).rect();
        assert!(part.left() >= wide.left() - 1.0 && part.right() <= wide.right() + 1.0, "{label} {part:?} is outside {wide:?}");
    }
    let (field, switch) = (h.get_by_role_and_label(Role::TextInput, "Field").rect(), h.get_by_role_and_label(Role::Switch, "Switch").rect());
    assert!(field.right() < switch.left() && field.y_range().contains(switch.center().y), "{field:?} and {switch:?}");
}

/// The parts of the Live preview are samples: the switch and the joined choice change themselves
/// only, Update all says that it does nothing, and none of them saves a setting or starts anything.
#[test]
fn the_live_previews_parts_act_on_the_preview_only() {
    use egui::accesskit::{Role, Toggled};
    let (mut h, sent) = theme_builder_and_commands();
    let preview = h.get_by_role_and_label(Role::ProgressIndicator, "Downloading").rect();
    // Apps has controls of the same names, but none of them is drawn over the preview's column.
    fn part<'a>(h: &'a Harness<'_, Option<LauncherUi>>, preview: egui::Rect, role: Role, label: &'a str) -> egui_kittest::Node<'a> {
        let found = h.query_all_by_role_and_label(role, label).find(|node| preview.x_range().contains(node.rect().center().x));
        found.unwrap_or_else(|| panic!("{label} is in the preview"))
    }
    let chosen = |h: &Harness<'_, Option<LauncherUi>>, label: &'static str| {
        part(h, preview, Role::Button, label).accesskit_node().toggled() == Some(Toggled::True)
    };
    let on = |h: &Harness<'_, Option<LauncherUi>>| part(h, preview, Role::Switch, "Switch").accesskit_node().toggled() == Some(Toggled::True);
    let says = |h: &Harness<'_, Option<LauncherUi>>, label: &'static str| {
        part(h, preview, Role::Button, label).accesskit_node().description().unwrap_or_default()
    };
    for label in ["Primary", "Update all"] {
        assert!(says(&h, label).contains("It does nothing"), "{label}: {:?}", says(&h, label));
    }
    let (all, installed) = (part(&h, preview, Role::Button, "All").rect(), part(&h, preview, Role::Button, "Installed").rect());
    assert!((all.center().y - installed.center().y).abs() <= 1.0, "the joined choice stays on one line: {all:?} {installed:?}");

    let settings = h.state().as_ref().unwrap().settings.clone();
    let (was_on, was_all) = (on(&h), chosen(&h, "All"));
    assert!(was_all && !chosen(&h, "Installed"));
    sent.borrow_mut().clear();
    for (role, label) in [(Role::Switch, "Switch"), (Role::Button, "Installed"), (Role::Button, "Update all")] {
        part(&h, preview, role, label).click();
        h.run_steps(4);
    }
    assert!(on(&h) != was_on && chosen(&h, "Installed") && !chosen(&h, "All"), "the samples answer");
    let launcher = h.state().as_ref().unwrap();
    assert_eq!(launcher.settings, settings, "the samples save nothing");
    assert!(!launcher.theme_has_unsaved_changes(), "the samples change no theme");
    assert!(sent.borrow().is_empty(), "the samples start nothing: {:?}", sent.borrow());
    // The keyboard reaches what the pointer's tooltip says.
    part(&h, preview, Role::Button, "Update all").focus();
    h.run_steps(4);
    h.get_by_label("A sample of this button style. It does nothing.");
}

/// A built-in theme is never saved over: with a change on one, the bar has no Save, and Save as
/// new makes a theme of the person's own that carries the draft. The built-in keeps its own
/// layout. On the person's own theme a change brings Save, Save as new and Discard, and Save
/// writes that theme and makes no further one.
#[test]
fn a_built_in_theme_is_never_saved_over() {
    use artcraft_launcher_ui_egui::theme_layout::ThemeLayout;
    use artcraft_launcher_ui_egui::theme_suite::ThemeSource;
    use egui::accesskit::Role;
    let mut h = theme_builder();
    let off = |h: &Harness<'_, Option<LauncherUi>>, label: &str| h.get_by_role_and_label(Role::Button, label).accesskit_node().is_disabled();
    let saved = |h: &Harness<'_, Option<LauncherUi>>| ThemeLayout::of(&h.state().as_ref().unwrap().settings);
    for tile in ["Match suite · Theme", "Modern · Theme", "Classic · Theme"] {
        click_button(&mut h, tile);
        flip_switch(&mut h, "Compact cards");
        h.get_by_label("Unsaved changes");
        assert_eq!(save_bar_buttons(&h), ["Discard", "Save as new"], "{tile}: no Save on a built-in theme");
        assert!(!off(&h, "Save as new"), "{tile}");
        click_button(&mut h, "Discard");
        assert_eq!(save_bar_buttons(&h), [""; 0], "{tile}: no draft, no bar");
    }
    click_button(&mut h, "Modern · Theme");
    let built_in = saved(&h);
    flip_switch(&mut h, "Compact cards");
    save_as_new(&mut h);

    let ui = h.state().as_ref().unwrap();
    assert_eq!(ui.settings.theme_source, ThemeSource::Mine, "the new theme is shown");
    let id = ui.settings.own_theme.clone().expect("the new theme's id");
    assert!(!ui.theme_has_unsaved_changes(), "saved, there is no draft");
    assert_eq!(saved(&h), ThemeLayout { card_minimal: true, ..built_in }, "the new theme carries the draft's cards");
    assert_eq!(ui.settings.theme_layouts.keys().collect::<Vec<_>>(), [&id], "only the person's own theme has a saved layout");
    let copy = copy_tile(&mut h);

    // The built-in is as it came, and the person's own theme keeps what was saved.
    click_button(&mut h, "Modern · Theme");
    assert_eq!(saved(&h), built_in);
    click_button(&mut h, &copy);
    assert!(saved(&h).card_minimal);

    // On a theme of the person's own Save is on once there is a change, and saves over it.
    appearance_page(&mut h, "Customize");
    assert_eq!(save_bar_buttons(&h), [""; 0], "nothing to save yet");
    flip_switch(&mut h, "Color on hover");
    assert_eq!(save_bar_buttons(&h), ["Discard", "Save as new", "Save"], "a theme of the person's own can be saved over");
    assert!(!off(&h, "Save"));
    click_button(&mut h, "Save");
    let ui = h.state().as_ref().unwrap();
    assert!(saved(&h).card_colour_hover && !ui.theme_has_unsaved_changes());
    assert_eq!(ui.settings.own_theme.as_deref(), Some(id.as_str()), "Save made no other theme");
    assert_eq!(copy_tile(&mut h), copy);
}

/// The solid Update buttons are Classic's, and a theme made from it keeps them: an edit to its
/// shape or colours works on a copy, which used to draw them outlined. Outlined is a change to the
/// draft like any other.
#[test]
fn a_theme_made_from_classic_keeps_its_solid_update_buttons() {
    use artcraft_launcher_ui_egui::theme_suite::ThemeSource;
    let mut h = theme_builder();
    let solid = |h: &Harness<'_, Option<LauncherUi>>| h.state().as_ref().unwrap().theme_layout_shown().update_look.is_solid();
    assert!(!solid(&h));
    click_button(&mut h, "Classic · Theme");
    assert!(solid(&h));
    open_settings_page(&mut h, "Appearance", "Customize");
    flip_switch(&mut h, "Rounded");
    assert!(h.state().as_ref().unwrap().theme_has_unsaved_changes() && solid(&h), "the copy being edited is solid");
    // Each choice is saved as made: Outlined over Classic's own Solid, then Solid again.
    for (choice, save) in [("Outlined", "Save as new"), ("Solid", "Save")] {
        flip_switch(&mut h, choice);
        assert_eq!(solid(&h), choice == "Solid");
        if save == "Save" {
            click_button(&mut h, save)
        } else {
            save_as_new(&mut h)
        }
        h.run_steps(8);
        let ui = h.state().as_ref().unwrap();
        assert_eq!(ui.settings.theme_source, ThemeSource::Mine);
        assert!(!ui.theme_has_unsaved_changes(), "{choice} is saved");
        assert_eq!(ui.settings.update_look.is_solid(), choice == "Solid", "the theme saved is {choice}");
    }
}

/// The Update colour is one of the theme's colours: it is there while the buttons are outlined, and
/// a colour picked for them makes them solid. The light mode's buttons are solid too then, in the
/// theme's own colour and not in the one picked for the dark mode.
#[test]
fn a_picked_update_colour_makes_the_buttons_solid() {
    use artcraft_launcher_ui_egui::update_look::UpdateLook;
    let mut h = theme_builder();
    let look = |h: &Harness<'_, Option<LauncherUi>>, dark| h.state().as_ref().unwrap().theme_layout_shown().update_look_in(dark);
    assert_eq!(look(&h, true), UpdateLook::Outlined);
    type_colour(&mut h, "Update", "#ff0000");
    assert_eq!((look(&h, true), look(&h, false)), (UpdateLook::Solid(Some([255, 0, 0])), UpdateLook::Solid(None)));
    flip_switch(&mut h, "Light");
    type_colour(&mut h, "Update", "#00ff00");
    assert_eq!((look(&h, true), look(&h, false)), (UpdateLook::Solid(Some([255, 0, 0])), UpdateLook::Solid(Some([0, 255, 0]))));
}

/// Customize edits the light mode without leaving the page: Light shows the window light, a pick
/// there leaves the dark mode as it was, and the Mode setting is not changed. Leaving the page
/// shows the person's own mode again.
#[test]
fn customize_edits_either_mode_and_gives_the_mode_back() {
    let mut h = theme_builder();
    let tokens = |h: &Harness<'_, Option<LauncherUi>>| artcraft_launcher_ui_egui::theme::Tokens::get(&h.ctx);
    let (before, mode) = (tokens(&h), h.state().as_ref().unwrap().settings.theme);
    assert!(before.dark);
    flip_switch(&mut h, "Light");
    let light = tokens(&h);
    assert!(!light.dark, "the window shows the mode being edited");
    assert!(!h.state().as_ref().unwrap().theme_has_unsaved_changes(), "looking at a mode is no change");
    type_colour(&mut h, "Borders", "#c03060");
    let picked = tokens(&h);
    assert_eq!(
        (picked.line, picked.line_strong, picked.surface),
        (egui::Color32::from_rgb(0xc0, 0x30, 0x60), egui::Color32::from_rgb(0xc0, 0x30, 0x60), light.surface)
    );
    flip_switch(&mut h, "Dark");
    assert_eq!(tokens(&h).line, before.line, "the dark borders are as they were");
    flip_switch(&mut h, "Light");
    assert_eq!(tokens(&h).line, picked.line);
    open_settings_page(&mut h, "Appearance", "Display");
    h.run_steps(4);
    assert!(tokens(&h).dark, "the person's own mode is back");
    assert_eq!(h.state().as_ref().unwrap().settings.theme, mode);
}

/// The edge of each solid Update button stands out from what is really painted under it, on a card
/// at rest and under the pointer, in a table row at rest and under the pointer, on the details page
/// and in the toolbar. The theme's cards are a mid grey, far from its page, and Update is that grey
/// too, so only the edge can stand out.
#[test]
fn a_solid_update_buttons_edge_stands_out_from_what_is_painted_under_it() {
    use egui::accesskit::Role;
    fn fills(shape: &egui::Shape, clip: egui::Rect, at: egui::Pos2, out: &mut Vec<egui::epaint::RectShape>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| fills(shape, clip, at, out)),
            egui::Shape::Rect(rect) if rect.fill.a() > 0 && rect.rect.intersect(clip).contains(at) => out.push(rect.clone()),
            _ => {}
        }
    }
    let check = |h: &Harness<'static, Option<LauncherUi>>, label: &str, place: &str| {
        let button = h.query_all_by_role_and_label(Role::Button, label).last().unwrap_or_else(|| panic!("{place}: no {label}")).rect();
        // Beside the label, which is not a rectangle.
        let at = button.left_center() + egui::vec2(4.0, 0.0);
        let mut found = Vec::new();
        h.output().shapes.iter().for_each(|clipped| fills(&clipped.shape, clipped.clip_rect, at, &mut found));
        let own = found.iter().rposition(|rect| rect.rect.expand(0.5).contains_rect(button) && button.expand(0.5).contains_rect(rect.rect));
        let own = own.unwrap_or_else(|| panic!("{place}: {label} paints its fill"));
        let under = found[..own].iter().fold(egui::Color32::BLACK, |under, rect| under.blend(rect.fill));
        let ratio = craft_theme::contrast_ratio(found[own].stroke.color.into(), under.into());
        assert!(ratio >= 3.0, "{place}: the edge {:?} is {ratio:.2} on {under:?}", found[own].stroke.color);
        (under, found[own].fill)
    };
    let mut h = theme_builder();
    for name in ["Cards", "Update"] {
        type_colour(&mut h, name, "#696969");
    }
    flip_switch(&mut h, "Color on hover");
    save_as_new(&mut h);
    h.get_by_label("Done").click();
    h.run_steps(8);
    let grey = egui::Color32::from_gray(0x69);
    let update = "Update to 0.5.0";
    let (under, rest) = check(&h, update, "card");
    assert_eq!(under, grey, "the picked card colour is under the button");
    check(&h, "Update all (2)", "toolbar");
    h.get_by_role_and_label(Role::Button, update).hover();
    h.run_steps(20);
    let (under, hovered) = check(&h, update, "card under the pointer");
    assert!(under != grey && hovered != rest, "the card and its button answer the pointer");
    h.state_mut().as_mut().unwrap().settings.view = ViewMode::Table;
    h.run_steps(8);
    h.hover_at(egui::pos2(1.0, 1.0));
    h.run_steps(8);
    let (_, rest) = check(&h, update, "row");
    h.get_by_role_and_label(Role::Button, update).hover();
    h.run_steps(8);
    let (_, hovered) = check(&h, update, "row under the pointer");
    assert_ne!(hovered, rest, "the button in the row answers the pointer");
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(12);
    check(&h, update, "details page");
}

/// Choosing another theme with unsaved changes asks first, and never locks the tiles: Cancel and
/// Escape keep the changes and the theme, Discard drops them and shows the theme chosen, and Save
/// as new keeps them in a theme of the person's own before the theme chosen is shown.
#[test]
fn choosing_another_theme_with_unsaved_changes_asks_first() {
    use artcraft_launcher_ui_egui::theme_layout::ThemeLayout;
    use artcraft_launcher_ui_egui::theme_suite::ThemeSource;
    use egui::accesskit::Role;
    let mut h = theme_builder();
    let source = |h: &Harness<'_, Option<LauncherUi>>| h.state().as_ref().unwrap().settings.theme_source;
    let unsaved = |h: &Harness<'_, Option<LauncherUi>>| h.state().as_ref().unwrap().theme_has_unsaved_changes();
    let asking = |h: &Harness<'_, Option<LauncherUi>>| h.query_by_label("Save your theme changes?").is_some();
    let start = source(&h);
    assert_eq!(start, ThemeSource::Suite);

    flip_switch(&mut h, "Compact cards");
    click_button(&mut h, "Classic · Theme");
    assert!(asking(&h), "the choice asks about the unsaved changes");
    assert_eq!(source(&h), start, "nothing changes before an answer");
    assert!(h.get_by_role_and_label(Role::Button, "Cancel · Match suite").accesskit_node().is_focused(), "focus goes to the safe answer");
    h.get_by_role_and_label(Role::Button, "Cancel · Match suite").click();
    h.run_steps(4);
    assert!(!asking(&h) && unsaved(&h) && source(&h) == start, "Cancel keeps the changes and the theme");

    // Escape answers Cancel, and Settings stays open behind the question.
    click_button(&mut h, "Classic · Theme");
    assert!(asking(&h));
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(!asking(&h) && unsaved(&h) && source(&h) == start, "Escape keeps the changes and the theme");
    assert!(h.query_by_label("Done").is_some(), "Settings stays open");

    click_button(&mut h, "Classic · Theme");
    h.get_by_role_and_label(Role::Button, "Discard · Match suite").click();
    h.run_steps(4);
    assert!(!asking(&h) && !unsaved(&h), "Discard drops the changes");
    assert_eq!(source(&h), ThemeSource::Legacy, "and shows the theme chosen");
    let classic = ThemeLayout::of(&h.state().as_ref().unwrap().settings);
    assert!(!classic.card_minimal);

    // Save as new: the changes go to a theme of the person's own, then the theme chosen shows.
    flip_switch(&mut h, "Compact cards");
    click_button(&mut h, "Modern · Theme");
    h.get_by_role_and_label(Role::Button, "Save as new · Classic").click();
    h.run_steps(4);
    confirm_theme_name(&mut h);
    h.run_steps(8);
    assert!(!asking(&h) && !unsaved(&h));
    assert_eq!(source(&h), ThemeSource::ArtCraft, "the theme chosen is shown after the save");
    let ui = h.state().as_ref().unwrap();
    let id = ui.settings.own_theme.clone().expect("the saved theme's id");
    assert_eq!(ui.settings.theme_layouts.get(&id), Some(&ThemeLayout { card_minimal: true, ..classic }), "the new theme has the changes");
    assert!(!ui.settings.theme_layouts.contains_key("legacy"), "the built-in theme has no saved layout");
    copy_tile(&mut h);
}

/// Customize reads from the whole to the parts at any width: Accent, then Base, then the colours
/// to fine-tune under them.
#[test]
fn the_overall_look_comes_before_the_colours_to_fine_tune() {
    let mut h = theme_builder();
    for width in [1280.0, 760.0, 480.0] {
        h.set_size(egui::vec2(width, 900.0));
        h.run_steps(8);
        let [accent, base, header] = ["Accent", "Base", "Header"].map(|name| colour_swatch(&h, name).rect());
        assert!(accent.right() <= base.left() && accent.top() == base.top(), "{width}: {accent:?} {base:?}");
        assert!(header.top() >= base.bottom(), "{width}: {header:?} {base:?}");
    }
}

/// The names under Fine-tune are whole at every width of the window.
#[test]
fn the_names_of_the_colours_are_not_cut() {
    fn texts<'a>(shape: &'a egui::Shape, out: &mut Vec<&'a egui::Galley>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            egui::Shape::Text(text) => out.push(&text.galley),
            _ => {}
        }
    }
    let mut h = theme_builder();
    for width in [1280.0, 1000.0, 760.0, 480.0] {
        h.set_size(egui::vec2(width, 1400.0));
        h.run_steps(8);
        colour_swatch(&h, "Tabs and fields").scroll_to_me();
        h.run_steps(4);
        let mut shown = Vec::new();
        h.output().shapes.iter().for_each(|clipped| texts(&clipped.shape, &mut shown));
        for name in ["Background", "Tabs and fields", "Selected", "Headings", "Warning"] {
            let mut of_name = shown.iter().filter(|galley| galley.text() == name).peekable();
            assert!(of_name.peek().is_some(), "{width}: {name} is not drawn");
            assert!(of_name.all(|galley| !galley.elided), "{width}: {name} is cut");
        }
    }
}

/// Cards colours the cards alone, also over a new Base: the page, the header, the buttons, the wells
/// and the lines stay as the window drew them.
#[test]
fn a_new_card_colour_does_not_change_the_page() {
    let mut h = theme_builder();
    let tokens = |h: &Harness<'_, Option<LauncherUi>>| artcraft_launcher_ui_egui::theme::Tokens::get(&h.ctx);
    type_colour(&mut h, "Base", "#00ffc8");
    let before = tokens(&h);
    type_colour(&mut h, "Cards", "#0050ff");
    let after = tokens(&h);
    assert_eq!(after.surface, egui::Color32::from_rgb(0x00, 0x50, 0xff));
    let beside = |t: &artcraft_launcher_ui_egui::theme::Tokens| [t.bg, t.top_bar, t.control, t.sunken, t.popover, t.line, t.hover, t.selected];
    assert_eq!(beside(&after), beside(&before));
}

/// Opens the picker of the colour `name` and lets its pick go.
fn follow_overall_look(h: &mut Harness<'_, Option<LauncherUi>>, name: &str) {
    colour_swatch(h, name).scroll_to_me();
    h.run_steps(4);
    colour_swatch(h, name).click();
    h.run_steps(4);
    h.get_by_label("Follow overall look").scroll_to_me();
    h.run_steps(4);
    h.get_by_label("Follow overall look").click();
    h.run_steps(4);
    assert!(!egui::Popup::is_any_open(&h.ctx), "{name}: the picker closed");
}

/// A picked colour says so on its swatch, and Follow overall look in its picker lets it go, with the
/// keyboard back on the swatch. The window is then as before the pick, in the mode shown only.
#[test]
fn a_picked_colour_says_so_and_can_follow_the_overall_look_again() {
    let mut h = theme_builder();
    let tokens = |h: &Harness<'_, Option<LauncherUi>>| {
        let t = artcraft_launcher_ui_egui::theme::Tokens::get(&h.ctx);
        [t.bg, t.sunken, t.surface, t.top_bar, t.control, t.popover, t.line, t.hover, t.selected, t.ink, t.muted]
    };
    let says_picked = |h: &Harness<'_, Option<LauncherUi>>, name| colour_swatch(h, name).accesskit_node().label().unwrap().ends_with(", picked");
    let before = tokens(&h);
    for name in ["Background", "Header", "Cards", "Update"] {
        assert!(!says_picked(&h, name), "{name}: nobody picked it");
        type_colour(&mut h, name, "#c03060");
        assert!(says_picked(&h, name), "{name}");
    }
    assert_ne!(tokens(&h), before);
    flip_switch(&mut h, "Light");
    assert!(!says_picked(&h, "Header"), "picked in the dark mode only");
    type_colour(&mut h, "Header", "#c03060");
    flip_switch(&mut h, "Dark");
    for name in ["Header", "Cards", "Update", "Background"] {
        follow_overall_look(&mut h, name);
        assert!(!says_picked(&h, name) && colour_swatch(&h, name).accesskit_node().is_focused(), "{name}");
    }
    assert_eq!(tokens(&h), before);
    let layout = h.state().as_ref().unwrap().theme_layout_shown();
    assert!(!format!("{:?}", layout.update_look_in(true)).contains("Some"), "the Update buttons have no colour of their own");
    flip_switch(&mut h, "Light");
    assert!(says_picked(&h, "Header"), "the light mode keeps its pick");
}

/// Once every part has a colour of its own, Base is locked in the mode shown only: it opens no picker
/// and says why under the pointer. It is open again as soon as one part follows it.
#[test]
fn base_is_locked_once_every_part_is_picked() {
    let mut h = theme_builder();
    let locked = |h: &Harness<'_, Option<LauncherUi>>| {
        let base = colour_swatch(h, "Base");
        let said = base.accesskit_node().label().unwrap().ends_with(", locked");
        assert_eq!(base.accesskit_node().is_disabled(), said);
        said
    };
    let parts = ["Background", "Header", "Buttons", "Tabs and fields", "Selected", "Menus", "Cards", "Borders", "Headings", "Body"];
    for name in parts {
        assert!(!locked(&h), "{name} still follows Base");
        type_colour(&mut h, name, "#c03060");
    }
    assert!(locked(&h));
    colour_swatch(&h, "Base").scroll_to_me();
    h.run_steps(4);
    let at = colour_swatch(&h, "Base").rect().center();
    h.hover_at(at);
    h.run_steps(60);
    assert!(h.query_by_label_contains("so Base changes nothing").is_some(), "the padlock says why");
    h.drag_at(at);
    h.drop_at(at);
    h.run_steps(4);
    assert!(h.query_by_label("Pick a color from the window").is_none(), "a locked colour has no picker");
    flip_switch(&mut h, "Light");
    assert!(!locked(&h), "picked in the dark mode only");
    flip_switch(&mut h, "Dark");
    follow_overall_look(&mut h, "Menus");
    assert!(!locked(&h));
}

/// The page says which picked colours are not drawn as picked, and which way they went: text that
/// would not read, and a page too far from the cards for text to read on both. It says nothing of
/// colours drawn as picked.
#[test]
fn a_pick_that_is_not_drawn_as_picked_is_said() {
    let mut h = theme_builder();
    let tokens = |h: &Harness<'_, Option<LauncherUi>>| artcraft_launcher_ui_egui::theme::Tokens::get(&h.ctx);
    let said =
        |h: &Harness<'_, Option<LauncherUi>>| h.query_by_label_contains("so text stays readable").and_then(|node| node.accesskit_node().value());
    type_colour(&mut h, "Header", "#301020");
    assert_eq!(said(&h), None);
    type_colour(&mut h, "Body", "#000000");
    assert_ne!(tokens(&h).muted, egui::Color32::BLACK);
    assert_eq!(said(&h).as_deref(), Some("Lightened so text stays readable: Body."));
    follow_overall_look(&mut h, "Body");
    assert_eq!(said(&h), None);
    type_colour(&mut h, "Cards", "#ffffff");
    type_colour(&mut h, "Headings", "#ffff80");
    assert_eq!(said(&h).as_deref(), Some("Darkened so text stays readable: Headings."));
}

/// White cards on a black page, with a blue header, buttons and chosen cells, and sand tabs and fields:
/// each is drawn as picked, whatever the others are, and the text on every page reads on what is
/// painted under it.
#[test]
fn surfaces_picked_far_apart_stay_as_picked_and_their_text_reads() {
    use egui::{Color32, Rect, Shape};
    fn unreadable(shape: &Shape, clip: Rect, fills: &mut Vec<(Rect, Option<Color32>)>, out: &mut Vec<String>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| unreadable(shape, clip, fills, out)),
            Shape::Rect(rect) if rect.fill.a() > 0 => fills.push((rect.rect.intersect(clip), rect.brush.is_none().then_some(rect.fill))),
            Shape::Mesh(mesh) => fills.push((mesh.calc_bounds().intersect(clip), None)),
            Shape::Text(text) if clip.contains(text.visual_bounding_rect().center()) => {
                let at = text.visual_bounding_rect().center();
                // An icon tinted under the text is no surface; only a picture as large as the text is.
                let Some((_, Some(on))) = fills.iter().rev().find(|(rect, fill)| rect.contains(at) && fill.is_none_or(|fill| fill.a() == 255)) else {
                    return;
                };
                let section = text.galley.job.sections.first().map(|section| section.format.color);
                let vertex = text.galley.rows.iter().flat_map(|row| &row.visuals.mesh.vertices).map(|vertex| vertex.color).next();
                let color = text.override_text_color.or(vertex.filter(|color| *color != Color32::PLACEHOLDER)).unwrap_or(text.fallback_color);
                let ratio = craft_theme::contrast_ratio(color.into(), (*on).into());
                // A disabled control's text is faded.
                if color.a() == 255 && ratio < 4.4 {
                    out.push(format!("{:?} is {color:?} on {on:?}: {ratio:.2}, drawn from {section:?}", text.galley.text()));
                }
            }
            _ => {}
        }
    }
    let check = |h: &Harness<'_, Option<LauncherUi>>, place: &str| {
        let (mut fills, mut out) = (Vec::new(), Vec::new());
        h.output().shapes.iter().for_each(|clipped| unreadable(&clipped.shape, clipped.clip_rect, &mut fills, &mut out));
        assert!(out.is_empty(), "{place}: {out:#?}");
    };
    let mut h = theme_builder();
    let blue = Color32::from_rgb(0, 0x80, 0xff);
    let picks = [
        ("Background", "#000000"),
        ("Header", "#0080ff"),
        ("Buttons", "#0080ff"),
        ("Cards", "#ffffff"),
        ("Tabs and fields", "#ffe0a0"),
        ("Selected", "#0080ff"),
        ("Menus", "#ffffff"),
    ];
    for (name, hex) in picks {
        type_colour(&mut h, name, hex);
    }
    let t = artcraft_launcher_ui_egui::theme::Tokens::get(&h.ctx);
    assert_eq!((t.bg, t.top_bar, t.control, t.surface), (Color32::BLACK, blue, blue, Color32::WHITE));
    assert_eq!((t.sunken, t.segment_selected, t.popover), (Color32::from_rgb(0xff, 0xe0, 0xa0), blue, Color32::WHITE));
    for page in ["Themes", "Display", "App icons", "Customize"] {
        appearance_page(&mut h, page);
        h.run_steps(4);
        check(&h, page);
    }
    save_as_new(&mut h);
    h.get_by_label("Done").click();
    h.run_steps(8);
    for view in [ViewMode::Grid, ViewMode::Table] {
        h.state_mut().as_mut().unwrap().settings.view = view;
        h.run_steps(8);
        check(&h, &format!("{view:?}"));
    }
    h.get_by_label("PhotoCraft details").click();
    h.run_steps(12);
    check(&h, "details page");
}

/// Save as new asks for a name first: the field has the keyboard with the suggested name selected, so
/// typing replaces it, and Enter saves under it. Escape saves nothing and keeps the changes, and from
/// the question about unsaved changes it goes back to that question. No name, no Save.
#[test]
fn save_as_new_asks_for_the_themes_name() {
    use egui::accesskit::Role;
    let mut h = theme_builder();
    let open = |h: &Harness<'_, Option<LauncherUi>>| h.query_by_label("Name your theme").is_some();
    let unsaved = |h: &Harness<'_, Option<LauncherUi>>| h.state().as_ref().unwrap().theme_has_unsaved_changes();
    type_colour(&mut h, "Accent", "#2a9d4b");
    click_button(&mut h, "Save as new");
    assert!(open(&h) && unsaved(&h), "nothing is saved before a name is given");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(!open(&h) && unsaved(&h) && h.query_by_label("Done").is_some(), "Escape keeps the changes and Settings open");

    click_button(&mut h, "Classic · Theme");
    h.get_all_by_role(Role::Button)
        .find(|node| node.accesskit_node().label().is_some_and(|label| label.starts_with("Save as new · ")))
        .unwrap()
        .click();
    h.run_steps(4);
    assert!(open(&h) && h.query_by_label("Save your theme changes?").is_none(), "one pop-up at a time");
    // Clicking outside Name your theme goes back to the unsaved-changes question rather than
    // dismissing both modals in the same frame.
    let outside = egui::pos2(8.0, 8.0);
    h.drag_at(outside);
    h.drop_at(outside);
    h.run_steps(4);
    assert!(!open(&h) && h.query_by_label("Save your theme changes?").is_some(), "outside click returns to the question");

    h.get_all_by_role(Role::Button)
        .find(|node| node.accesskit_node().label().is_some_and(|label| label.starts_with("Save as new · ")))
        .unwrap()
        .click();
    h.run_steps(4);
    assert!(open(&h) && h.query_by_label("Save your theme changes?").is_none(), "one pop-up at a time");
    h.get_by_role_and_label(Role::Button, "Cancel · Name your theme").click();
    h.run_steps(4);
    assert!(!open(&h) && h.query_by_label("Save your theme changes?").is_some(), "back to the question");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);

    click_button(&mut h, "Save as new");
    let field = h.get_by_role_and_label(Role::TextInput, "Theme name");
    assert!(field.accesskit_node().is_focused());
    h.key_press(egui::Key::Backspace);
    h.run_steps(4);
    assert!(h.get_by_role_and_label(Role::Button, "Save · Name your theme").accesskit_node().is_disabled(), "no name");
    h.get_by_role_and_label(Role::TextInput, "Theme name").type_text("Moss");
    h.run_steps(4);
    h.key_press(egui::Key::Enter);
    h.run_steps(8);
    assert!(!open(&h) && !unsaved(&h));
    appearance_page(&mut h, "Themes");
    assert!(h.query_by_label("Moss · Theme").is_some(), "the theme has the name typed");

    // Naming a built-in draft after an already-saved theme and typing that same name in Save as
    // new still disambiguates it instead of saving a duplicate name.
    click_button(&mut h, "Modern · Theme");
    appearance_page(&mut h, "Customize");
    type_colour(&mut h, "Accent", "#2a9d4b");
    h.get_by_role_and_label(Role::TextInput, "Name").click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::TextInput, "Name").type_text("Moss");
    h.run_steps(4);
    click_button(&mut h, "Save as new");
    h.key_press(egui::Key::Backspace);
    h.run_steps(4);
    h.get_by_role_and_label(Role::TextInput, "Theme name").type_text("Moss");
    h.run_steps(4);
    h.key_press(egui::Key::Enter);
    h.run_steps(8);
    appearance_page(&mut h, "Themes");
    assert!(h.query_by_label("Moss 2 · Theme").is_some(), "duplicate name should be numbered");
}

#[test]
fn keyboard_selection_applies_the_language_and_closes_only_its_list() {
    use egui::accesskit::Role;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(8);
    h.get_by_label("Settings").click();
    h.run_steps(6);
    h.get_by_role_and_label(Role::ComboBox, "Language").focus();
    h.run_steps(3);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert!(egui::Popup::is_any_open(&h.ctx), "open via Enter");
    h.get_by_label("English").focus();
    h.run_steps(3);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.language, "en", "English selected");
    assert!(!egui::Popup::is_any_open(&h.ctx), "keyboard activation closes list");
    h.get_by_role_and_label(Role::ComboBox, "Language").click();
    h.run_steps(4);
    assert!(egui::Popup::is_any_open(&h.ctx), "reopen via click");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(!egui::Popup::is_any_open(&h.ctx), "close via Escape");
    h.get_by_role_and_label(Role::ComboBox, "Language");
}

fn navigate_picker(h: &mut Harness<'_, Option<LauncherUi>>, label: &str, nav: egui::Key, steps: usize, row: &str, accept: egui::Key) {
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, label).focus();
    h.run_steps(3);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    for _ in 0..steps {
        h.key_press(nav);
        h.run_steps(3);
    }
    assert!(h.get_by_label(row).accesskit_node().is_focused(), "{label} should move focus to {row} via {nav:?}");
    h.key_press(accept);
    h.run_steps(5);
    assert!(!egui::Popup::is_any_open(&h.ctx), "{label} should close after {accept:?}");
}

#[test]
fn keyboard_navigation_changes_the_grid_sort() {
    use artcraft_launcher_ui_egui::settings::SortKey;
    use egui::Key;
    for (nav, accept) in [(Key::ArrowDown, Key::Enter), (Key::Tab, Key::Space)] {
        let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
        h.run_steps(6);
        navigate_picker(&mut h, "Installed, Sort", nav, 2, "Name (Z–A)", accept);
        assert!(h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Name (Z–A), Sort").accesskit_node().is_focused());
        let settings = &h.state().as_ref().unwrap().settings;
        assert_eq!((settings.sort, settings.sort_descending), (SortKey::Name, true));
    }
}

#[test]
fn keyboard_navigation_reaches_settings_choices() {
    use egui::Key;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Light, true);
    h.run_steps(6);
    open_settings_category(&mut h, "General");
    navigate_picker(&mut h, "Language", Key::ArrowDown, 2, "English", Key::Enter);
    assert_eq!(h.state().as_ref().unwrap().settings.language, "en");
    // Reopen without moving focus explicitly, then cancel a different choice.
    for key in [Key::Enter, Key::Tab, Key::Tab] {
        h.key_press(key);
        h.run_steps(4);
    }
    h.key_press_modifiers(egui::Modifiers::SHIFT, Key::Tab);
    h.run_steps(4);
    assert!(h.get_by_label("Automatic").accesskit_node().is_focused());
    h.key_press(Key::Escape);
    h.run_steps(4);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert!(h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Language").accesskit_node().is_focused());
    assert_eq!(h.state().as_ref().unwrap().settings.language, "en");
}

#[test]
fn keyboard_navigation_applies_the_update_schedule_and_text_size() {
    use egui::Key;
    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    open_settings_category(&mut h, "Updates");
    navigate_picker(&mut h, "Check for updates", Key::ArrowDown, 2, "Only when I ask", Key::Enter);
    assert_eq!(h.state().as_ref().unwrap().settings.check_every.label(), "Only when I ask");
    navigate_picker(&mut h, "Launcher version", Key::ArrowDown, 1, "Latest release", Key::Enter);

    let (mut h, _) = harness(ViewMode::Grid, egui::Theme::Dark, true);
    h.run_steps(6);
    open_settings_page(&mut h, "Appearance", "Display");
    navigate_picker(&mut h, "Text size", Key::ArrowUp, 1, "125%", Key::Enter);
    assert_eq!(h.state().as_ref().unwrap().settings.text_scale_pct, Some(125));
}
