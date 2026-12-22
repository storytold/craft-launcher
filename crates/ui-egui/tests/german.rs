//! The German UI, in its own test binary: the UI language is process-wide, so it can't share one
//! with the English UI tests. `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots (run with
//! `-- --test-threads=1`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event, JobPhase, LatestRelease, Origin, PausedDownload, Source};
use artcraft_launcher_core::release::{Asset, Release};
use artcraft_launcher_core::status::InstallSource;
use artcraft_launcher_core::{Arch, Installed, Os, PackageKind, Platform, SUITE, version};
use artcraft_launcher_ui_egui::settings::ViewMode;
use artcraft_launcher_ui_egui::{Host, LauncherUi, Settings};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

const NOW: i64 = 1_791_500_000;

struct Fake {
    events: Vec<Event>,
    sent: Rc<RefCell<Vec<Command>>>,
    manage: bool,
    clock: Rc<Cell<i64>>,
}

impl Backend for Fake {
    fn send(&mut self, command: Command) {
        self.sent.borrow_mut().push(command);
    }
    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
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
    fn download_size(&self, _app: &str) -> Option<(PackageKind, u64)> {
        Some((PackageKind::Dmg, 150 << 20))
    }
}

struct NoHost;
impl Host for NoHost {}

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
    ev.push(Event::CheckFinished { at: NOW - 180, source: Source::GitHubApi, rate_limited_until: None });
    ev
}

fn harness_language(
    view: ViewMode,
    theme: egui::Theme,
    manage: bool,
    language: &str,
    extra: Vec<Event>,
) -> (Harness<'static, Option<LauncherUi>>, Rc<RefCell<Vec<Command>>>) {
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let sent = Rc::new(RefCell::new(Vec::new()));
    let sent2 = sent.clone();
    let mut events = events();
    events.extend(extra);
    let mut backend = Some(Fake { events, sent: sent2, manage, clock: Rc::new(Cell::new(NOW)) });
    let settings = Settings { view, notify: false, language: language.into(), ..Settings::default() };
    let harness = Harness::builder()
        .with_context_setup(artcraft_launcher_ui_egui::framework::install_headless)
        .with_size(egui::vec2(1180.0, 900.0))
        .with_theme(theme)
        .build_ui_state(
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
                    *state = Some(LauncherUi::new(ui.ctx(), Box::new(b), s));
                }
                if let Some(l) = state.as_mut() {
                    l.logic(&ui.ctx().clone(), &mut NoHost);
                    l.ui(ui, &mut NoHost);
                }
            },
            None,
        );
    (harness, sent)
}

fn snapshot(h: &mut Harness<'_, Option<LauncherUi>>, name: &str) {
    let Some(dir) = std::env::var_os("ARTCRAFT_LAUNCHER_SNAPSHOTS") else { return };
    let img = h.render().unwrap();
    img.save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
}

// One test: the UI language is process-wide.
#[test]
fn german_switches_persists_and_keeps_install_actions() {
    let (mut h, sent) = harness_language(ViewMode::Grid, egui::Theme::Dark, true, "en", Vec::new());
    h.run_steps(6);
    h.get_by_label("Settings").click();
    h.run_steps(3);
    h.get_by_value("English").click();
    h.run_steps(2);
    h.get_by_label("Deutsch").click();
    h.run_steps(3);
    h.get_by_value("Deutsch");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Updates").click();
    h.run_steps(3);
    h.get_by_label("Nach Updates suchen");
    snapshot(&mut h, "settings-de-dark");
    let settings = h.state().as_ref().unwrap().settings.clone();
    assert_eq!(settings.language, "de");
    let saved = serde_json::to_string(&settings).unwrap();
    let restored: Settings = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored.language, "de");
    h.get_by_label("Fertig").click();
    h.run_steps(3);
    h.get_by_label("Bildbearbeitung");
    h.get_by_label("Auf 0.5.0 aktualisieren");
    // Product names stay in English.
    assert!(h.query_by_label("Launcher").is_none());
    snapshot(&mut h, "grid-de-dark");
    h.get_by_label("Alle aktualisieren (2)").click();
    h.run_steps(2);
    // One InstallAll where updates are batched (always on Linux), else one Install per app.
    let installs: Vec<_> = sent
        .borrow()
        .iter()
        .flat_map(|c| match c {
            Command::Install { app } => vec![app.clone()],
            Command::InstallAll { apps } => apps.clone(),
            _ => vec![],
        })
        .collect();
    assert_eq!(installs, ["photocraft", "effectcraft"]);

    let (mut table, _) = harness_language(ViewMode::Table, egui::Theme::Light, true, &restored.language, Vec::new());
    table.run_steps(6);
    table.get_by_label("Version");
    table.get_by_label("Details zu PhotoCraft").click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains(". Okt. 2026").count() >= 1);
    snapshot(&mut table, "table-de-light");
    // Kept downloads: German retry labels stay clear of the `⋯` menu in the catalog table (#956).
    let kept = ["photocraft", "vectorcraft"].map(|app| Event::ReadyToInstall { app: app.into(), ready: true });
    let (mut retry, _) = harness_language(ViewMode::Table, egui::Theme::Light, true, &restored.language, kept.into());
    retry.run_steps(6);
    for app in ["PhotoCraft", "VectorCraft"] {
        let menu = retry.get_by_label(&format!("Weitere Aktionen für {app}")).rect();
        let main = main_button_in_line(&retry, menu, app);
        assert!(main.right() <= menu.left(), "{app}: {main:?} overlaps the menu {menu:?}");
    }
    let (mut web, _) = harness_language(ViewMode::Grid, egui::Theme::Dark, false, &restored.language, Vec::new());
    web.run_steps(6);
    assert!(web.query_all_by_label("Für macOS herunterladen").count() >= 3);
    for width in [720.0, 800.0, 1180.0] {
        web.set_size(egui::vec2(width, 900.0));
        web.run_steps(6);
        for label in ["View", "Settings", "Check for updates"] {
            let rect = web.get_by_label(artcraft_launcher_ui_egui::i18n::t(label)).rect();
            assert!(rect.left() >= 0.0 && rect.right() <= width, "{width}: {label} {rect:?}");
        }
    }
    for language in &artcraft_launcher_ui_egui::i18n::LANGUAGES {
        main_buttons_fit_the_narrowest_window(language.code);
    }
    a_table_update_keeps_open_and_update_clear_of_the_menu();
    classic_cards_show_every_part_at_the_largest_text_size();
}

/// At the largest Text size, on narrow and wide Classic cards, with German's longer labels: the
/// download size and the date are whole, inside the card and above its row of actions.
fn classic_cards_show_every_part_at_the_largest_text_size() {
    use artcraft_launcher_ui_egui::{card_style::CardLook, i18n::t, settings::IconSize};
    let (mut h, _) = harness_language(ViewMode::Grid, egui::Theme::Dark, true, "de", Vec::new());
    h.run_steps(4);
    h.get_by_label(t("Settings")).click();
    h.run_steps(3);
    for page in ["Appearance", "Display"] {
        h.get_by_role_and_label(egui::accesskit::Role::Button, t(page)).click();
        h.run_steps(3);
    }
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, t("Text size")).click();
    h.run_steps(3);
    h.get_by_label("125%").click();
    h.run_steps(3);
    h.get_by_label(t("Done")).click();
    h.run_steps(3);
    let settings = &mut h.state_mut().as_mut().unwrap().settings;
    assert_eq!(settings.text_scale_pct, Some(125));
    settings.card_look = CardLook::Classic;
    for (width, icon_size) in [(720.0, IconSize::Medium), (1000.0, IconSize::Medium), (1280.0, IconSize::Medium), (1000.0, IconSize::Small)] {
        h.state_mut().as_mut().unwrap().settings.icon_size = icon_size;
        h.set_size(egui::vec2(width, 6000.0));
        h.run_steps(8);
        let of = |text: &str| h.query_all_by_label_contains(text).map(|node| node.rect()).collect::<Vec<_>>();
        let installs: Vec<_> = h.query_all_by_label(t("Install")).map(|node| node.rect()).collect();
        let (dates, sizes) = (of("Zuletzt aktualisiert: "), of("Downloadgröße: "));
        let mut whole = 0;
        for card in of("Details zu ") {
            let Some(install) = installs.iter().find(|install| card.contains_rect(**install)) else { continue };
            for (name, parts) in [("date", &dates), ("download size", &sizes)] {
                // Some apps in the fixture have no release, so no size and no date.
                let Some(part) = parts.iter().find(|part| card.intersects(**part)) else { continue };
                assert!(card.contains_rect(*part) && part.bottom() <= install.top(), "{width}: the {name} {part:?} is cut: {install:?} in {card:?}");
                whole += 1;
            }
        }
        assert!(whole >= 8, "{width}: cards with both parts: {whole}");
        h.set_size(egui::vec2(width, 900.0));
        h.run_steps(4);
        snapshot(&mut h, &format!("classic-de-125-{width}-{icon_size:?}"));
    }
}

/// In the redesigned catalog table, Open and Update sit side by side cleanly inside the row,
/// clear of the `⋯` menu, and clicking Open launches without installing.
fn a_table_update_keeps_open_and_update_clear_of_the_menu() {
    let (mut h, sent) = harness_language(ViewMode::Table, egui::Theme::Dark, true, "de", Vec::new());
    h.run_steps(8);
    let keep = "0.4.1 ohne Aktualisierung öffnen. 0.5.0 bleibt verfügbar.";
    let open = h.get_by_label(keep).rect();
    let update = h.get_by_label("Auf 0.5.0 aktualisieren").rect();
    let menu = h.get_by_label("Weitere Aktionen für PhotoCraft").rect();
    assert!((open.center().y - update.center().y).abs() < 2.0, "Open beside Update: {open:?} {update:?}");
    assert!(update.right() <= open.left() + 0.5 && open.right() <= menu.left(), "both clear of each other and menu {menu:?}: {update:?} {open:?}");
    // The pair stays inside its own row: the next row's controls start below it.
    let next = h
        .query_all_by_label_contains("Weitere Aktionen für")
        .map(|n| n.rect())
        .filter(|r| r.top() > menu.top())
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("a row below PhotoCraft's");
    assert!(update.bottom() < next.top(), "Update {update:?} runs into the next row {next:?}");

    sent.borrow_mut().clear();
    h.get_by_label(keep).click();
    h.run_steps(2);
    let sent = sent.borrow();
    assert!(sent.iter().any(|c| matches!(c, Command::Launch { app, .. } if app == "photocraft")), "{sent:?}");
    assert!(!sent.iter().any(|c| matches!(c, Command::Install { .. })), "{sent:?}");
}

/// How far from the `⋯` menu's middle a row's main button can be: a stacked Open and Update sit
/// half a button (and half the seam) above and below it. Rows are further apart than this.
const STACKED_OFFSET: f32 = 20.0;

/// The main button of the row whose `⋯` menu is `menu` (the one ending nearest the menu), after
/// checking it is in line with the menu.
fn main_button_in_line(h: &Harness<'static, Option<LauncherUi>>, menu: egui::Rect, what: &str) -> egui::Rect {
    let near: Vec<egui::Rect> = h
        .query_all_by_role(egui::accesskit::Role::Button)
        .map(|n| n.rect())
        .filter(|r| (r.center().y - menu.center().y).abs() < STACKED_OFFSET && r.left() < menu.left() && r.height() < 40.0)
        .collect();
    let main = *near.iter().max_by(|a, b| a.right().total_cmp(&b.right())).unwrap_or_else(|| panic!("{what}: no main button by {menu:?}"));
    let column: Vec<&egui::Rect> = near.iter().filter(|r| (r.right() - main.right()).abs() < 0.5 && (r.left() - main.left()).abs() < 0.5).collect();
    let (top, bottom) = column.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(t, b), r| (t.min(r.top()), b.max(r.bottom())));
    let middle = (top + bottom) / 2.0;
    assert!((middle - menu.center().y).abs() < 2.0, "{what}: {column:?} not in line with the menu {menu:?}");
    main
}

/// At the launcher's narrowest, no main button crowds out the `⋯` menu or leaves the window (#956):
/// a kept update, a kept install and a plain update, in both views, whichever label `language` has.
fn main_buttons_fit_the_narrowest_window(language: &str) {
    use artcraft_launcher_ui_egui::i18n::{fmt, t};
    for view in [ViewMode::Table, ViewMode::Grid] {
        let kept = ["photocraft", "vectorcraft"].map(|app| Event::ReadyToInstall { app: app.into(), ready: true });
        let (mut h, _) = harness_language(view, egui::Theme::Dark, true, language, kept.into());
        h.set_size(egui::vec2(720.0, 1600.0));
        h.run_steps(8);
        for app in ["PhotoCraft", "VectorCraft", "EffectCraft"] {
            let menu = h.get_by_label(&fmt(t("More actions for {name}"), &[("name", app)])).rect();
            if view == ViewMode::Table {
                let main = main_button_in_line(&h, menu, &format!("{language} {view:?} {app}"));
                assert!(main.right() <= menu.left(), "{language} {view:?} {app}: {main:?} overlaps the menu {menu:?}");
            } else {
                // On redesigned cards the `⋯` menu sits in the card's top-right corner and stays inside 720 px.
                assert!(menu.right() <= 720.0, "{language} {view:?} {app}: the menu left the window: {menu:?}");
            }
        }
    }
}
