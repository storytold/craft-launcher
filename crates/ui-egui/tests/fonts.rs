//! The Fonts page: Craft Font Manager beside the apps in the toolbar's page toggle, and its
//! download switch, preview settings and sources in Settings. The page runs against the bundled Google Fonts
//! index, a font folder made per test (the launcher's own Inter, Archivo and Geist Mono, and
//! egui's Ubuntu Light, as installed fonts) and a fake font store.
//! `ARTCRAFT_LAUNCHER_SNAPSHOTS=<dir>` also saves screenshots; `ARTCRAFT_LAUNCHER_SNAPSHOT_FONTS=<dir>`
//! adds the fonts in that folder to the installed ones, and
//! `ARTCRAFT_LAUNCHER_SNAPSHOT_GOOGLE_FONTS=<google/fonts checkout>` has the fake store "download"
//! real files from it.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event};
use artcraft_launcher_core::{Os, Platform};
use artcraft_launcher_ui_egui::{Host, LauncherUi, Page, Settings};
use craft_font_manager::craft_font_catalog::Os as FontOs;
use craft_font_manager::index::Index;
use craft_font_manager::store::{FakeStore, PreviewStore};
use craft_font_manager::{Catalog, FontEnv, Options};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{By, NodeT, Queryable};

struct Quiet;

impl Backend for Quiet {
    fn send(&mut self, _: Command) {}
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: true, reveal_label: "Show in file manager", self_update: false, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<Platform> {
        Some(Platform { os: Os::Linux, arch: artcraft_launcher_core::Arch::X64 })
    }
    fn now(&self) -> i64 {
        1_760_000_000
    }
}

struct NoHost;
impl Host for NoHost {}

/// Fonts on "the system": the launcher's own faces, egui's Ubuntu Light, and any in
/// `ARTCRAFT_LAUNCHER_SNAPSHOT_FONTS`.
fn system_fonts(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    for name in ["Inter-Variable.ttf", "Archivo-Variable.ttf", "GeistMono-Variable.ttf"] {
        std::fs::copy(assets.join(name), dir.join(name)).unwrap();
    }
    std::fs::write(dir.join("Ubuntu-Light.ttf"), epaint_default_fonts::UBUNTU_LIGHT).unwrap();
    if let Some(extra) = std::env::var_os("ARTCRAFT_LAUNCHER_SNAPSHOT_FONTS") {
        for entry in std::fs::read_dir(extra).into_iter().flatten().flatten() {
            let _ = std::fs::copy(entry.path(), dir.join(entry.file_name()));
        }
    }
}

const USER_INDEX: &str = "https://fonts.example.org/index.json";

/// An index a user could add as a source: its own Abel, at google/fonts' path for the file.
fn user_index() -> Vec<u8> {
    format!(
        r#"{{"schema":1,"version":"1.1","source":"examplefonts","commit":"{commit}",
        "source_info":{{"id":"examplefonts","name":"Example Fonts","curated":true,"file_urls":["https://fonts.example.org/files/{{path}}"]}},
        "languages":[{{"id":"en_Latn","name":"English","script":"Latn","population":1}}],
        "scripts":[{{"id":"Latn","name":"Latin"}}],
        "families":[{{"family":"Abel","source":"examplefonts","designer":"MADType","categories":["SANS_SERIF"],"license":"OFL","license_path":null,"languages":[0],"scripts":["Latn"],
          "files":[{{"path":"ofl/abel/Abel-Regular.ttf","size":35220,"sha256":"{sha}","style":"normal","weight":400,"axes":[],"postscript":[]}}]}}]}}"#,
        commit = "1".repeat(40),
        sha = "0a".repeat(32),
    )
    .into_bytes()
}

/// A store that "downloads" every file of Abel as egui's Ubuntu Light, and with
/// `ARTCRAFT_LAUNCHER_SNAPSHOT_GOOGLE_FONTS` any file of the index.
fn store(dir: &Path, index: &Index) -> Arc<FakeStore> {
    if let Some(checkout) = std::env::var_os("ARTCRAFT_LAUNCHER_SNAPSHOT_GOOGLE_FONTS") {
        return Arc::new(FakeStore::new(dir, HashMap::new()).serving(checkout).serving_index(USER_INDEX, user_index()));
    }
    let mut files = HashMap::new();
    for file in index.family("Abel").map(|f| f.files.clone()).unwrap_or_default() {
        files.insert(file.path, epaint_default_fonts::UBUNTU_LIGHT.to_vec());
    }
    Arc::new(FakeStore::new(dir, files).serving_index(USER_INDEX, user_index()))
}

fn launcher(name: &str, language: &str) -> (Harness<'static, Option<LauncherUi>>, Arc<FakeStore>) {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fonts").join(name);
    let _ = std::fs::remove_dir_all(&root);
    system_fonts(&root.join("usr/share/fonts"));
    let store_dir = root.join("store");
    std::fs::create_dir_all(&store_dir).unwrap();
    let env = FontEnv { os: FontOs::Unix, root: root.clone(), font_store: Some(store_dir.clone()), ..FontEnv::default() };
    let catalog = Arc::new(Catalog::new(env).with_font_service(false));
    catalog.rescan();
    let index = craft_font_manager::index::bundled().unwrap();
    let store = store(&store_dir, &index);
    let index = craft_font_manager::store::Installer::indexes(&*store).map_err(|e| e.0);
    let mut options = Some(Options::new(catalog, store.clone(), index));
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    let settings = Settings { notify: false, language: language.into(), ..Settings::default() };
    let harness = Harness::builder()
        .with_context_setup(artcraft_launcher_ui_egui::framework::install_headless)
        .with_size(egui::vec2(1120.0, 760.0))
        .with_theme(egui::Theme::Dark)
        // The index's samples cover every script (Korean, Thai…), and the cards draw them before
        // their faces load; the test's fonts don't cover them all.
        .allow_missing_glyphs()
        .build_ui_state(
            move |ui, state: &mut Option<LauncherUi>| {
                if state.is_none() {
                    let mut s = settings.clone();
                    s.theme = artcraft_launcher_ui_egui::theme::ThemeChoice::Dark;
                    let mut launcher = LauncherUi::new(ui.ctx(), Box::new(Quiet), s);
                    if let Some(options) = options.take() {
                        launcher.use_font_options(options);
                    }
                    *state = Some(launcher);
                }
                if let Some(l) = state.as_mut() {
                    l.logic(&ui.ctx().clone(), &mut NoHost);
                    l.ui(ui, &mut NoHost);
                }
            },
            None,
        );
    (harness, store)
}

fn settle(h: &mut Harness<'_, Option<LauncherUi>>) {
    // The shell's `raw_input_hook`, which gives the runtime the launcher's theme and host.
    let ctx = h.ctx.clone();
    if let Some(l) = h.state_mut().as_mut() {
        l.raw_input(&ctx, &mut egui::RawInput::default());
    }
    h.run_steps(6);
    // The Fonts page reads the indexes and scans the installed fonts on threads of their own.
    for _ in 0..400 {
        if h.state().as_ref().is_none_or(|l| !l.loading_fonts()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.run_steps(6);
    }
}

fn click(h: &mut Harness<'_, Option<LauncherUi>>, label: &str) {
    h.get_all_by_label(label).next().unwrap_or_else(|| panic!("no {label:?}")).click();
    settle(h);
}

fn fonts_page(h: &mut Harness<'_, Option<LauncherUi>>) {
    settle(h);
    h.get_by_role_and_label(Role::Button, "Fonts").click();
    settle(h);
    assert_eq!(h.state().as_ref().map(LauncherUi::page), Some(Page::Fonts));
}

fn open_font_settings(h: &mut Harness<'_, Option<LauncherUi>>) {
    click(h, "Settings");
    // Two "Fonts" buttons exist: the top-bar page tab and the Settings sidebar category.
    // The Settings sidebar category sits lower than the 62 px top bar.
    h.get_all_by_role_and_label(Role::Button, "Fonts")
        .find(|n| n.rect().top() > 62.0)
        .unwrap_or_else(|| panic!("no Fonts Settings category"))
        .click();
    settle(h);
}

/// The number of families the Fonts page says it lists ("1,842 fonts").
fn font_count(h: &Harness<'_, Option<LauncherUi>>) -> usize {
    h.query_all(By::new().predicate(|n| n.label().or(n.value()).is_some_and(|l| l.ends_with(" fonts"))))
        .filter_map(|n| n.accesskit_node().label().or(n.accesskit_node().value()).map(|l| l.chars().filter(char::is_ascii_digit).collect::<String>()))
        .find_map(|digits| digits.parse().ok())
        .unwrap_or_else(|| panic!("no font count on the page"))
}

#[test]
fn the_page_toggle_switches_between_apps_and_fonts() {
    let (mut h, _) = launcher("page-toggle", "en");
    assert_eq!(h.state().as_ref().map(LauncherUi::page), Some(Page::Apps));
    assert!(h.query_by_label("View").is_some());
    fonts_page(&mut h);
    // The redesigned font grid renders below 1200 px, and apps' toolbar controls give way. The
    // shared View button stays: on Fonts it moves between the grid and the list.
    assert!(h.query_by_label("View").is_some());
    assert!(h.query_by_label("Check for updates").is_none());
    assert!(h.query_by_label("All fonts").is_some());
    // List draws the same families as one framed table, without building Craft Font Manager's panel.
    assert!(h.query_by_label("Styles & source").is_none(), "the grid has no column headings");
    click(&mut h, "View");
    for heading in ["Font", "Styles & source", "Status"] {
        assert!(h.query_by_label(heading).is_some(), "the list has a {heading} column");
    }
    assert!(h.query_all_by_label("Install").next().is_some(), "rows offer Install");
    click(&mut h, "View");
    assert!(h.query_by_label("Styles & source").is_none());

    h.get_by_role_and_label(Role::Button, "Apps").click();
    settle(&mut h);
    assert_eq!(h.state().as_ref().map(LauncherUi::page), Some(Page::Apps));
    assert!(h.query_by_label("View").is_some());
    assert!(h.query_by_label("Check for updates").is_some());
}

/// The toolbar's tab `name`, which a count can follow. A card says "Installed" too, but not as a
/// button, and its star is "Favorites · Abel".
fn tab<'h>(h: &'h Harness<'_, Option<LauncherUi>>, name: &'h str) -> egui_kittest::Node<'h> {
    h.get_by(move |n| {
        n.role() == Role::Button
            && n.label().is_some_and(|l| l.strip_prefix(name).is_some_and(|rest| rest.trim_start().chars().all(|c| c.is_ascii_digit())))
    })
}

/// How many fonts the page lists on its tab `name`, from "{matched} of {total} fonts".
fn listed_on(h: &mut Harness<'_, Option<LauncherUi>>, name: &str) -> (usize, usize) {
    tab(h, name).click();
    settle(h);
    let text = h
        .query_all(By::new().predicate(|n| n.value().is_some_and(|v| v.ends_with(" fonts") && v.contains(" of "))))
        .find_map(|n| n.accesskit_node().value())
        .unwrap_or_else(|| panic!("no count on {name}"));
    let numbers: Vec<usize> = text.split(' ').filter_map(|word| word.parse().ok()).collect();
    (numbers[0], numbers[1])
}

#[test]
fn the_not_installed_tab_lists_every_font_the_installed_tab_does_not() {
    let (mut h, _) = launcher("not-installed", "en");
    fonts_page(&mut h);
    let (installed, total) = listed_on(&mut h, "Installed");
    assert!(installed > 0 && installed < total, "{installed} of {total}");
    assert_eq!(listed_on(&mut h, "Not installed"), (total - installed, total));
}

/// In the smallest window the tabs leave the other controls too little room beside them, most of
/// all where the tabs' words are long.
#[test]
fn the_toolbar_keeps_its_controls_clear_of_the_tabs_in_a_narrow_window() {
    let (mut h, _) = launcher("narrow-toolbar", "ru");
    h.set_size(egui::vec2(720.0, 500.0));
    settle(&mut h);
    h.state_mut().as_mut().unwrap().set_page(Page::Fonts);
    settle(&mut h);
    let count = h.get_by(|n| n.role() == Role::Label && n.value().is_some_and(|v| v.ends_with(" fonts"))).rect();
    let tabs = ["Все шрифты", "Установлено", "Не установлены", "Избранное"].map(|name| tab(&h, name).rect());
    let named = |role, label| h.get_by_role_and_label(role, label).rect();
    let controls = [named(Role::Button, "Вид"), named(Role::Button, "Фильтры"), named(Role::ComboBox, "Все категории"), count];
    for (i, tab) in tabs.iter().enumerate() {
        assert!(tab.left() >= 0.0 && tab.right() <= 720.0, "tab {i} runs out of the window: {tab:?}");
    }
    for (i, control) in controls.iter().enumerate() {
        assert!(control.left() >= 0.0 && control.right() <= 720.0, "control {i} runs out of the window: {control:?}");
        for other in tabs.iter().chain(&controls[i + 1..]) {
            assert!(!control.shrink(0.5).intersects(other.shrink(0.5)), "control {i} at {control:?} is over {other:?}");
        }
    }
}

#[test]
fn pointer_motion_through_font_card_padding_updates_hover_at_the_gap() {
    let (mut h, store) = launcher("font-card-padding-hover", "en");
    craft_font_manager::store::Installer::allow_downloads(&*store, true).unwrap();
    fonts_page(&mut h);
    let install = h.query_all_by_label("Install").next().expect("a visible font card").rect();
    // Install ends 14 points above the card's bottom edge, followed by the 16-point row gap.
    // Stay clear of Install's interact radius while crossing from card padding into the row gap.
    let padding = egui::pos2(install.center().x, install.bottom() + 8.0);
    let gap = egui::pos2(install.center().x, install.bottom() + 20.0);
    h.hover_at(padding);
    h.run();
    assert!(!h.ctx.pointer_move_needs_pass(egui::ViewportId::ROOT, Some(padding), padding + egui::vec2(2.0, 0.0)));
    assert!(h.ctx.pointer_move_needs_pass(egui::ViewportId::ROOT, Some(padding), gap));
}

#[test]
fn pointer_motion_between_blank_font_list_rows_updates_hover() {
    let (mut h, store) = launcher("font-list-padding-hover", "en");
    craft_font_manager::store::Installer::allow_downloads(&*store, true).unwrap();
    fonts_page(&mut h);
    click(&mut h, "View");
    let install: Vec<_> = h.query_all_by_label("Install").take(2).map(|node| node.rect()).collect();
    assert_eq!(install.len(), 2, "two visible font rows");
    // The right inset provides empty row space beyond the status buttons.
    let a = egui::pos2(install[0].right() + 20.0, install[0].center().y);
    let b = egui::pos2(a.x, install[1].center().y);
    h.hover_at(a);
    h.run();
    assert!(!h.ctx.pointer_move_needs_pass(egui::ViewportId::ROOT, Some(a), a + egui::vec2(2.0, 0.0)));
    assert!(h.ctx.pointer_move_needs_pass(egui::ViewportId::ROOT, Some(a), b));
}

#[test]
fn preview_settings_are_shared_between_grid_and_list() {
    let (mut h, _) = launcher("preview-size-switch", "en");
    h.set_size(egui::vec2(1348.0, 844.0));
    fonts_page(&mut h);
    let fonts = |h: &Harness<'_, Option<LauncherUi>>| h.state().as_ref().unwrap().settings.fonts.clone();
    let initial = fonts(&h).size;
    let row = |h: &Harness<'_, Option<LauncherUi>>| {
        let mut tops: Vec<f32> = h.query_all_by_label("Install").map(|n| n.rect().top()).collect();
        tops.sort_by(f32::total_cmp);
        tops.windows(2).map(|pair| pair[1] - pair[0]).find(|gap| *gap > 1.0).unwrap_or_else(|| panic!("fewer than two rows"))
    };

    click(&mut h, "View");
    let before = row(&h);
    h.get_by_role_and_label(Role::Slider, "Size").focus();
    settle(&mut h);
    for _ in 0..12 {
        h.key_press(egui::Key::ArrowRight);
        settle(&mut h);
    }
    let larger = fonts(&h).size;
    assert!(larger > initial, "the list's slider changes the preview size");
    assert!(row(&h) > before, "rows grow with the specimen so it is never cut");
    click(&mut h, "View");
    assert_eq!(fonts(&h).size, larger, "the grid keeps the list's size");
    h.get_by_label(&format!("{larger} pt"));

    h.get_by_role_and_label(Role::TextInput, "Preview").focus();
    settle(&mut h);
    h.get_by_role_and_label(Role::TextInput, "Preview").type_text("Custom specimen");
    settle(&mut h);
    click(&mut h, "View");
    assert_eq!(fonts(&h).sample, "Custom specimen", "the list keeps the grid's sample");
    assert!(h.query_all_by_label("Custom specimen").next().is_some(), "rows draw the custom sample");
}

#[test]
fn font_downloads_are_switched_in_settings() {
    let (mut h, store) = launcher("settings", "en");
    settle(&mut h);
    open_font_settings(&mut h);
    let switch = || "Allow font downloads";
    assert!(!craft_font_manager::store::Installer::downloads_allowed(&*store));
    click(&mut h, switch());
    assert!(craft_font_manager::store::Installer::downloads_allowed(&*store));
    click(&mut h, switch());
    assert!(!craft_font_manager::store::Installer::downloads_allowed(&*store));
}

#[test]
fn sources_are_added_in_settings() {
    let (mut h, store) = launcher("sources", "en");
    craft_font_manager::store::Installer::allow_downloads(&*store, true).unwrap();
    fonts_page(&mut h);
    click(&mut h, "View");
    let before = font_count(&h);
    open_font_settings(&mut h);
    add_source(&mut h);
    assert!(h.query_all_by_label("Not curated").next().is_some());
    click(&mut h, "Done");
    assert_eq!(font_count(&h), before + 1, "the page lists the new source's family without a restart");
}

#[test]
fn preview_settings_are_set_in_settings() {
    let (mut h, store) = launcher("preview-server", "en");
    let service = || store.preview_service();
    let refused = |h: &Harness<'_, Option<LauncherUi>>| {
        h.query_all(By::new().predicate(|n| n.value().or(n.label()).is_some_and(|l| l.contains("Couldn't use this server")))).next().is_some()
    };
    settle(&mut h);
    open_font_settings(&mut h);
    assert_eq!(service(), None, "the fake store has no default server");

    // The server field is a row of the card, beside the previews switch.
    assert!(h.query_all_by_label("Show font previews").next().is_some(), "the previews switch is there");
    let field = "Font preview server";
    h.get_by_role_and_label(Role::TextInput, field).focus();
    h.step();
    h.get_by_role_and_label(Role::TextInput, field).type_text("http://192.0.2.1/");
    h.step();
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert_eq!(service(), None, "plain http only to this computer");
    assert!(refused(&h));

    h.get_by_role_and_label(Role::TextInput, field).focus();
    h.step();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::TextInput, field).type_text("http://127.0.0.1:9/");
    h.step();
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert_eq!(service().as_deref(), Some("http://127.0.0.1:9"));
    assert!(!refused(&h));

    // Space toggles the focused switch: the Fonts box can be below the dialog's fold.
    let enabled = || store.previews_enabled();
    assert!(enabled(), "previews are on by default");
    let switch = "Show font previews";
    h.get_by_role_and_label(Role::Switch, switch).focus();
    h.step();
    h.key_press(egui::Key::Space);
    settle(&mut h);
    assert!(!enabled());
    h.key_press(egui::Key::Space);
    settle(&mut h);
    assert!(enabled());
}

/// Types the example source into Settings and adds it, then waits for its index.
fn add_source(h: &mut Harness<'_, Option<LauncherUi>>) {
    h.get_by_role_and_label(Role::TextInput, "Index address").focus();
    h.step();
    h.get_by_role_and_label(Role::TextInput, "Index address").type_text(USER_INDEX);
    h.step();
    // Enter adds it: the Fonts box can be below the dialog's fold, where a click wouldn't land.
    h.key_press(egui::Key::Enter);
    wait_for_sources(h);
}

fn wait_for_sources(h: &mut Harness<'_, Option<LauncherUi>>) {
    h.step();
    for _ in 0..400 {
        h.step();
        if h.state().as_ref().is_some_and(|l| !l.fetching_font_sources()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    settle(h);
}

fn search(h: &mut Harness<'_, Option<LauncherUi>>, text: &str) {
    h.get_by_role_and_label(Role::TextInput, "Search").focus();
    h.step();
    h.get_by_role_and_label(Role::TextInput, "Search").type_text(text);
    settle(h);
}

fn install_abel(h: &mut Harness<'_, Option<LauncherUi>>) {
    search(h, "abel");
    click(h, "Install");
}

/// The tab reads the shared consent every few seconds, so another Craft app can turn downloads
/// off between two reads. A click then finds the store refusing, and the page must follow at
/// once instead of leaving a live-looking button that does nothing.
#[test]
fn a_click_the_store_refuses_turns_install_off_at_once() {
    let (mut h, store) = launcher("consent-revoked", "en");
    craft_font_manager::store::Installer::allow_downloads(&*store, true).unwrap();
    fonts_page(&mut h);
    let install = |h: &Harness<'_, Option<LauncherUi>>| h.get_all_by_label("Install").next().is_some_and(|n| n.accesskit_node().is_disabled());
    assert!(!install(&h), "Install is on while downloads are allowed");
    craft_font_manager::store::Installer::allow_downloads(&*store, false).unwrap();
    // Two frames only: one takes the click, the next shows the answer. A longer wait would let
    // the tab's own reread turn the button off and hide a click that is not acted on.
    h.get_all_by_label("Install").next().unwrap().click();
    h.run_steps(2);
    assert!(install(&h), "the refused click did not turn Install off");
}

fn open_card(h: &mut Harness<'_, Option<LauncherUi>>, family: &str) {
    let label = format!("{family}, ");
    h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with(&label))).click();
    settle(h);
    h.key_press(egui::Key::Enter);
    settle(h);
}

fn scroll_down(h: &mut Harness<'_, Option<LauncherUi>>, at: egui::Pos2, points: f32) {
    h.event(egui::Event::PointerMoved(at));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -points),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Wheel,
    });
    h.run_steps(20);
}

fn snapshot(h: &mut Harness<'_, Option<LauncherUi>>, dir: &std::ffi::OsStr, name: &str) {
    h.run_steps(12);
    let image = h.render().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    image.save(Path::new(dir).join(format!("{name}.png"))).unwrap();
}

#[test]
fn screenshots() {
    let Some(dir) = std::env::var_os("ARTCRAFT_LAUNCHER_SNAPSHOTS") else { return };
    let shot = |name: &str, language: &str, f: &dyn Fn(&mut Harness<'_, Option<LauncherUi>>, &FakeStore)| {
        let (mut h, store) = launcher(&format!("shot-{name}"), language);
        // The panel reads the setting when it first shows.
        craft_font_manager::store::Installer::allow_downloads(&*store, name != "fonts-downloads-off").unwrap();
        if language == "en" {
            fonts_page(&mut h);
        } else {
            settle(&mut h);
            if let Some(l) = h.state_mut().as_mut() {
                l.set_page(Page::Fonts);
            }
            settle(&mut h);
        }
        f(&mut h, &store);
        snapshot(&mut h, &dir, name);
        store.release();
    };
    shot("apps", "en", &|h, _| {
        h.get_by_role_and_label(Role::Button, "Apps").click();
        settle(h);
    });
    shot("fonts-downloads-off", "en", &|_, _| {});
    shot("fonts-catalogue", "en", &|_, _| {});
    shot("fonts-downloading", "en", &|h, store| {
        store.hold();
        install_abel(h);
        h.run_steps(10);
    });
    shot("fonts-error", "en", &|h, store| {
        store.fail_next("couldn't reach cdn.jsdelivr.net or raw.githubusercontent.com");
        install_abel(h);
        h.run_steps(30);
    });
    shot("fonts-empty-search", "en", &|h, _| {
        search(h, "Garamondish");
    });
    shot("fonts-installed", "en", &|h, _| {
        install_abel(h);
        h.run_steps(30);
        h.get_by(|n| n.role() == Role::Tab && n.label().is_some_and(|l| l.starts_with("Installed"))).click();
        settle(h);
    });
    shot("fonts-details", "en", &|h, _| {
        open_card(h, "ABeeZee");
        h.run_steps(20);
    });
    shot("fonts-details-installed", "en", &|h, _| {
        search(h, "inter");
        open_card(h, "Inter");
        h.run_steps(20);
    });
    // Without a Japanese face the launcher stays in English and the Japanese labels don't exist.
    if artcraft_launcher_ui_egui::theme::cjk_font_available(artcraft_launcher_ui_egui::i18n::Lang::JA) {
        shot("fonts-japanese", "ja", &|h, _| {
            h.run_steps(40);
        });
    }
    shot("fonts-settings", "en", &|h, store| {
        click(h, "Settings");
        add_source(h);
        // The Fonts box is below the dialog's fold.
        scroll_down(h, egui::pos2(800.0, 500.0), 470.0);
        store.change_index(USER_INDEX);
        click(h, "Update sources");
        wait_for_sources(h);
    });
    shot("fonts-not-curated", "en", &|h, _| {
        click(h, "Settings");
        add_source(h);
        click(h, "Done");
        search(h, "abel");
        h.run_steps(30);
    });
    shot("fonts-sources-filter", "en", &|h, _| {
        // Over the categories: the language list scrolls by itself.
        scroll_down(h, egui::pos2(250.0, 300.0), 900.0);
        h.get_by_role_and_label(Role::ComboBox, "Source").click();
        settle(h);
        click(h, "Noto");
        h.run_steps(20);
    });
}

/// Fonts is drawn in the shell the Apps page uses: its toolbar scrolls away with the fonts, and
/// Back to top shows once it is out of sight and brings it back.
#[test]
fn the_fonts_toolbar_scrolls_away_and_back_to_top_brings_it_back() {
    let (mut h, _) = launcher("back-to-top", "en");
    h.set_size(egui::vec2(1180.0, 600.0));
    fonts_page(&mut h);
    let toolbar = h.get_by_label("All fonts").rect();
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
    let scrolled = h.get_by_label("All fonts").rect();
    assert!(scrolled.bottom() < toolbar.top(), "the toolbar scrolled away with the fonts: {toolbar:?} -> {scrolled:?}");
    assert!(h.query_all_by_label("Install").next().is_some(), "the rows in sight are drawn after scrolling");
    h.get_by_label("Back to top").click();
    h.run_steps(30);
    assert_eq!(h.get_by_label("All fonts").rect(), toolbar, "the page is back at its top");
    assert!(h.query_by_label("Back to top").is_none());
}
