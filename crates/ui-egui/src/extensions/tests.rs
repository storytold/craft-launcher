//! Tests for the Extensions page: catalog loading, the tabs and the project links.
use super::*;
use artcraft_launcher_core::extensions::{Listing, Publisher};
use artcraft_launcher_core::protocol::{Capabilities, Command, Event};
use egui_kittest::kittest::Queryable;

struct NoBackend;
impl Backend for NoBackend {
    fn send(&mut self, _command: Command) {}
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
        None
    }
    fn now(&self) -> i64 {
        0
    }
}

fn listing(name: &str, slug: &str) -> Listing {
    Listing {
        details: Default::default(),
        name: name.into(),
        summary: String::new(),
        namespace: Publisher { handle: "studio".into(), display_name: "Studio".into() },
        path_slug: slug.into(),
        compatibility: Vec::new(),
    }
}

/// Serves two listings, then one, then an empty page that still names a next offset.
struct Paged(std::sync::Mutex<Vec<u32>>);
impl Backend for Paged {
    fn send(&mut self, _command: Command) {}
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
        None
    }
    fn now(&self) -> i64 {
        0
    }
    fn extension_catalog(&self, offset: u32) -> Result<CatalogReply, String> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(offset);
        let (items, next_offset) = match offset {
            0 => (vec![listing("a", "a"), listing("b", "b")], Some(2)),
            2 => (vec![listing("c", "c")], Some(3)),
            _ => (Vec::new(), Some(3)),
        };
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(Ok(CatalogPage { items, next_offset, total: Some(3) })).map_err(|error| error.to_string())?;
        Ok(rx)
    }
}

#[test]
fn the_whole_catalog_loads_and_an_empty_page_ends_it() {
    let backend = Paged(Default::default());
    let mut extensions = Extensions::default();
    let ctx = egui::Context::default();
    for _ in 0..10 {
        extensions.load(&ctx, &backend);
    }
    let names: Vec<_> = match &extensions.page {
        Some(Ok(page)) => page.items.iter().map(|item| item.name.as_str()).collect(),
        _ => Vec::new(),
    };
    assert_eq!(names, ["a", "b", "c"], "every page's listings are kept, in order");
    let asked = backend.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(*asked, [0, 2, 3], "loading stops at the empty page instead of asking again");
}

/// Holds a saved catalog ("old") and hands out one reply the test answers when it chooses.
struct Saved {
    reply: std::sync::Mutex<Option<CatalogReply>>,
    kept: std::sync::Mutex<Vec<Vec<String>>>,
}
impl Backend for Saved {
    fn send(&mut self, _command: Command) {}
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
        None
    }
    fn now(&self) -> i64 {
        0
    }
    fn extension_catalog(&self, _offset: u32) -> Result<CatalogReply, String> {
        self.reply.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take().ok_or_else(|| "asked twice".to_owned())
    }
    fn saved_extension_catalog(&self) -> Option<CatalogPage> {
        Some(CatalogPage { items: vec![listing("old", "old")], next_offset: None, total: Some(1) })
    }
    fn save_extension_catalog(&self, catalog: &CatalogPage) {
        let names = catalog.items.iter().map(|item| item.name.clone()).collect();
        self.kept.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(names);
    }
}

fn held(extensions: &Extensions) -> Vec<&str> {
    match &extensions.page {
        Some(Ok(page)) => page.items.iter().map(|item| item.name.as_str()).collect(),
        _ => Vec::new(),
    }
}

#[test]
fn a_saved_catalog_shows_at_once_and_gives_way_to_the_fresh_one() {
    for fresh in [Ok("new"), Err("offline")] {
        let (answer, reply) = std::sync::mpsc::sync_channel(1);
        let backend = Saved { reply: std::sync::Mutex::new(Some(reply)), kept: Default::default() };
        let mut extensions = Extensions::default();
        let ctx = egui::Context::default();
        extensions.load(&ctx, &backend);
        assert_eq!(held(&extensions), ["old"], "the saved listings are held before any answer");
        assert!(extensions.pending.is_some(), "and a fresh catalog is asked for behind them");
        let sent = fresh.map(|name| CatalogPage { items: vec![listing(name, name)], next_offset: None, total: Some(1) }).map_err(str::to_owned);
        assert!(answer.send(sent).is_ok());
        for _ in 0..3 {
            extensions.load(&ctx, &backend);
        }
        let kept = backend.kept.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match fresh {
            Ok(name) => {
                assert_eq!(held(&extensions), [name], "the fresh catalog replaces the saved one");
                assert_eq!(*kept, [vec![name.to_owned()]], "and is kept for the next launch, once");
            }
            Err(_) => {
                assert_eq!(held(&extensions), ["old"], "a failed refresh leaves the saved listings");
                assert!(kept.is_empty(), "and keeps nothing");
            }
        }
    }
}

/// The page as the shell draws it: the toolbar, then the chosen tab's content.
fn page(ui: &mut Ui, extensions: &mut Extensions) {
    extensions.toolbar(ui);
    extensions.body(ui, &NoBackend);
}

fn shown(list: bool, installed_only: bool) -> egui_kittest::Harness<'static, Extensions> {
    let tab = if installed_only { Tab::Installed } else { Tab::Discover };
    let mut extensions = Extensions { list, tab, ..Default::default() };
    extensions.fixture(
        CatalogPage { items: vec![listing("Ink Brush", "ink-brush"), listing("Bad Slug", "..")], next_offset: None, total: Some(2) },
        vec!["ink-brush".into(), "..".into()],
    );
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(400.0, 700.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    harness
}

#[test]
fn list_and_installed_rows_link_to_the_project_page_like_cards() {
    for (list, installed_only) in [(false, false), (true, false), (false, true)] {
        let mut harness = shown(list, installed_only);
        let link = harness.query_all_by_label("craft.ing ↗ · Ink Brush").next();
        assert!(link.is_some(), "list={list} installed_only={installed_only}");
        if let Some(link) = link {
            let rect = link.rect();
            assert!(rect.max.x <= 400.0, "the link stays inside a narrow row: {rect:?}");
            link.click_accesskit();
        }
        assert!(harness.query_all_by_label("craft.ing ↗ · Bad Slug").next().is_none(), "list={list} installed_only={installed_only}");
        harness.step();
        let opened_urls: Vec<_> = harness
            .output()
            .platform_output
            .commands
            .iter()
            .filter_map(|command| match command {
                egui::OutputCommand::OpenUrl(open) => Some(open.url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(opened_urls, ["https://craft.ing/studio/ink-brush"], "list={list} installed_only={installed_only}");
    }
}

#[test]
fn listings_already_held_show_while_a_later_page_loads() {
    // The sender stays alive and silent: the second page is still on its way.
    let (_later, reply) = std::sync::mpsc::sync_channel(1);
    let mut extensions = Extensions::default();
    extensions.fixture(CatalogPage { items: vec![listing("Ink Brush", "ink-brush")], next_offset: Some(1), total: Some(2) }, Vec::new());
    extensions.pending = Some(reply);
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(400.0, 700.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    assert!(harness.query_all_by_label("craft.ing ↗ · Ink Brush").next().is_some(), "the first page is not hidden by the loading state");
}

/// The native backend reports no installed extensions, so Installed and Updates still show as
/// tabs but carry no count and list nothing: they say the launcher does not track them.
#[test]
fn installed_and_updates_show_without_a_source_and_say_nothing_is_tracked() {
    let note = "The launcher lists extensions from craft.ing. It does not install or track them yet.";
    let extensions = Extensions {
        page: Some(Ok(CatalogPage { items: vec![listing("Ink Brush", "ink-brush")], next_offset: None, total: Some(1) })),
        ..Default::default()
    };
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(900.0, 700.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    assert!(harness.query_by_label("Ink Brush").is_some(), "Discover lists the catalog");
    assert!(harness.query_by_label(note).is_none(), "Discover has a source");
    for tab in ["Installed", "Updates"] {
        harness.get_by_label(tab).click();
        harness.run_steps(3);
        assert!(harness.query_by_label(note).is_some(), "{tab} says nothing is tracked");
        assert!(harness.query_by_label("Ink Brush").is_none(), "{tab} lists nothing it cannot know");
        assert!(harness.query_by_label("1 extensions").is_none(), "{tab} shows no count");
    }
    harness.get_by_label("Discover").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("Ink Brush").is_some(), "Discover comes back");
}

#[test]
fn clear_all_after_the_chips_removes_every_filter() {
    let mut harness = shown(false, false);
    harness.state_mut().filter = "Ink".into();
    harness.state_mut().publisher = Some(false);
    harness.run_steps(3);
    assert!(harness.query_by_label("Ink ×").is_some(), "the search text is a removable chip");
    assert!(harness.query_by_label("Community ×").is_some(), "the publisher filter is a removable chip");
    harness.get_by_label("Clear all").click();
    harness.run_steps(3);
    let extensions = harness.state();
    assert!(extensions.filter.is_empty() && extensions.publisher.is_none(), "Clear all removes the search text and the filters");
    assert!(harness.query_by_label("Clear all").is_none(), "with no filter there are no chips and no Clear all");
}

#[test]
fn the_filters_search_field_is_as_tall_and_as_wide_as_the_dropdown_under_it() {
    let mut harness = shown(false, false);
    harness.get_by_label("Filters").click();
    harness.run_steps(3);
    let field = harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Filter extensions").rect();
    let dropdown = harness.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Works with app").rect();
    assert!((field.height() - dropdown.height()).abs() < 0.5, "the field {field:?} and the dropdown {dropdown:?} differ in height");
    assert!((field.width() - dropdown.width()).abs() < 0.5, "the field {field:?} and the dropdown {dropdown:?} differ in width");
    assert!(field.bottom() <= dropdown.top(), "the field {field:?} ends over the dropdown {dropdown:?}");
}
