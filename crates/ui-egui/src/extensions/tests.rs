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

mod market;
mod stage;
mod view;

pub(super) fn listing(name: &str, slug: &str) -> Listing {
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
        tx.send(Ok(CatalogPage { items, next_offset, total: Some(3), apart: Vec::new() })).map_err(|error| error.to_string())?;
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
        Some(CatalogPage { items: vec![listing("old", "old")], next_offset: None, total: Some(1), apart: Vec::new() })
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
        let sent = fresh
            .map(|name| CatalogPage { items: vec![listing(name, name)], next_offset: None, total: Some(1), apart: Vec::new() })
            .map_err(str::to_owned);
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
        CatalogPage {
            items: vec![listing("Ink Brush", "ink-brush"), listing("Bad Slug", "..")],
            next_offset: None,
            total: Some(2),
            apart: Vec::new(),
        },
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
    extensions
        .fixture(CatalogPage { items: vec![listing("Ink Brush", "ink-brush")], next_offset: Some(1), total: Some(2), apart: Vec::new() }, Vec::new());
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
        page: Some(Ok(CatalogPage { items: vec![listing("Ink Brush", "ink-brush")], next_offset: None, total: Some(1), apart: Vec::new() })),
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

#[test]
fn a_card_opens_the_listings_details_and_done_closes_them() {
    let mut harness = shown(false, false);
    assert!(harness.query_by_label("Studio · Community").is_none(), "the facts show only in the dialog");
    harness.get_by_label("View details · Ink Brush").click();
    harness.run_steps(3);
    assert!(harness.state().detail.is_some());
    harness.get_by_label("Studio · Community");
    assert!(harness.query_all_by_label("Not rated yet").count() > 2, "the dialog says the listing has no rating, as both cards do");
    harness.get_by_label("Done").click();
    harness.run_steps(3);
    assert!(harness.state().detail.is_none() && harness.query_by_label("Studio · Community").is_none());
}

/// What craft.ing says about a listing beyond its card reaches the page: the badge of a vetted
/// partner on the card, and its text, tags and links in the dialog. A link that is not a plain
/// https address is not offered.
#[test]
fn a_vetted_listing_shows_its_badge_and_the_dialog_its_text_tags_and_links() {
    let mut vetted = listing("Ink Brush", "ink-brush");
    vetted.summary = "Brushes".into();
    vetted.details.vetted_partner = Some(true);
    vetted.details.description = Some("Pressure curves for every brush.".into());
    vetted.details.tags = vec!["drawing".into()];
    vetted.details.project_url = Some("https://example.org/ink".into());
    vetted.details.source_url = Some("http://example.org/ink.git".into());
    let mut extensions = Extensions::default();
    extensions
        .fixture(CatalogPage { items: vec![vetted, listing("Plain", "plain")], next_offset: None, total: Some(2), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    assert_eq!(harness.query_all_by_label("Partner").count(), 1, "only the vetted listing's card carries the badge");
    assert!(harness.query_by_label("Pressure curves for every brush.").is_none(), "the longer text shows only in the dialog");
    harness.get_by_label("View details · Ink Brush").click();
    harness.run_steps(3);
    harness.get_by_label("Studio · Partner");
    harness.get_by_label("Pressure curves for every brush.");
    harness.get_by_label("drawing");
    harness.get_by_label("Website");
    assert!(harness.query_by_label("Source code").is_none(), "a link that is not https is left out");
}

/// A featured listing under its cover says who stands behind it, as an ordinary card does, and
/// the listing that leads the page names a partner as a partner, not as a community publisher.
#[test]
fn a_covered_card_shows_the_listings_trust() {
    let covered = |name: &str| {
        let mut listing = listing(name, name);
        listing.details.featured = true;
        listing.details.cover_url = Some(format!("/craft-apps/{name}.png"));
        listing
    };
    let (mut lead, mut vetted, mut official, community) = (covered("Lead"), covered("Vetted"), covered("Ours"), covered("Theirs"));
    lead.details.vetted_partner = Some(true);
    vetted.details.vetted_partner = Some(true);
    official.details.official = true;
    // The stage is put away, so only the rails' cards are counted.
    let mut extensions = Extensions { featured_hidden: true, ..Default::default() };
    extensions
        .fixture(CatalogPage { items: vec![lead, vetted, official, community], next_offset: None, total: Some(4), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1440.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    assert_eq!(harness.query_all_by_label("Partner").count(), 2);
    assert_eq!(harness.query_all_by_label("Official").count(), 1);
    assert!(harness.query_by_label("Community").is_none(), "a community listing has no badge");
}

/// List view offers View details at every width: in the table, and in the rows the table gives
/// way to in a narrow window, down to the smallest window the launcher supports (720 by 500).
#[test]
fn list_rows_open_the_listings_details_at_every_width() {
    for (width, height) in [(400.0, 700.0), (720.0, 500.0), (1280.0, 800.0)] {
        let mut harness = shown(true, false);
        harness.set_size(egui::vec2(width, height));
        harness.run_steps(3);
        let button = harness.get_by_label("View details · Ink Brush");
        let rect = button.rect();
        assert!(rect.min.x >= 0.0 && rect.max.x <= width && rect.max.y <= height, "the button is inside a {width} by {height} window: {rect:?}");
        button.click();
        harness.run_steps(3);
        assert!(harness.state().detail.is_some(), "the details open at {width} by {height}");
    }
}

/// The wide page with nothing chosen is the storefront, in the catalog's order. A chosen order
/// replaces it: the listings are one grid in that order.
#[test]
fn a_chosen_order_is_one_grid_in_place_of_the_storefront() {
    let zulu = listing("Zulu", "zulu");
    let mut alpha = listing("Alpha", "alpha");
    alpha.details.kind = "theme".into();
    let mut extensions = Extensions::default();
    extensions
        .fixture(CatalogPage { items: vec![zulu, listing("Mid", "mid"), alpha], next_offset: None, total: Some(3), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1440.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    // Reading order: rows from the top, and from the left within a row. A name sits a line lower
    // on a card that says its kind, so names less than a card apart are on one row.
    let order = |harness: &egui_kittest::Harness<'static, Extensions>| {
        let mut names = ["Zulu", "Mid", "Alpha"].map(|name| (harness.get_by_label(name).rect().left_top(), name));
        names.sort_by(|a, b| if (a.0.y - b.0.y).abs() < 60.0 { a.0.x.total_cmp(&b.0.x) } else { a.0.y.total_cmp(&b.0.y) });
        names.map(|(_, name)| name)
    };
    assert_eq!(order(&harness), ["Zulu", "Mid", "Alpha"], "the storefront keeps the catalog's order");
    harness.get_by_label("Filters").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(egui::accesskit::Role::Button, "Name (A–Z)").click();
    harness.run_steps(3);
    assert_eq!(order(&harness), ["Alpha", "Mid", "Zulu"]);
}

#[test]
fn a_type_tab_shows_only_that_kind_of_listing_and_all_brings_the_rest_back() {
    let of_kind = |name: &str, kind: &str| {
        let mut listing = listing(name, name);
        listing.details.kind = kind.into();
        listing
    };
    let mut extensions = Extensions::default();
    let items = vec![of_kind("Ink Brush", "plugin"), of_kind("Dusk", "theme"), of_kind("Grain", "plugin")];
    extensions.fixture(CatalogPage { items, next_offset: None, total: Some(3), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1440.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    harness.get_by_role_and_label(egui::accesskit::Role::Button, "Themes 1").click();
    harness.run_steps(3);
    assert_eq!(harness.state().kind, "theme");
    assert!(harness.query_by_label("Dusk").is_some() && harness.query_by_label("Ink Brush").is_none(), "only the theme is listed");
    harness.get_by_role_and_label(egui::accesskit::Role::Button, "All 3").click();
    harness.run_steps(3);
    assert!(harness.state().kind.is_empty() && harness.query_all_by_label("Ink Brush").count() > 0, "All lists every kind again");
}

#[test]
fn the_filters_popover_sorts_the_listings_by_rating_then_by_name() {
    let rated = |name: &str, rating: Option<f32>| {
        let mut listing = listing(name, name);
        listing.details.rating_average = rating;
        listing
    };
    let mut extensions = Extensions { list: true, ..Default::default() };
    let items = vec![rated("Grain", Some(3.5)), rated("Dusk", None), rated("Ink Brush", Some(4.8))];
    extensions.fixture(CatalogPage { items, next_offset: None, total: Some(3), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1440.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    // The rows from the top down, by where each name is drawn.
    let rows = |harness: &egui_kittest::Harness<'static, Extensions>| {
        let mut names = ["Grain", "Dusk", "Ink Brush"].map(|name| (harness.get_by_label(name).rect().top(), name));
        names.sort_by(|a, b| a.0.total_cmp(&b.0));
        names.map(|(_, name)| name)
    };
    assert_eq!(rows(&harness), ["Grain", "Dusk", "Ink Brush"], "the catalog's own order comes first");
    harness.get_by_label("Filters").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(egui::accesskit::Role::Button, "Rating").click();
    harness.run_steps(3);
    assert_eq!(rows(&harness), ["Ink Brush", "Grain", "Dusk"], "the best rated leads and the unrated listing is last");
    harness.get_by_role_and_label(egui::accesskit::Role::Button, "Name (A–Z)").click();
    harness.run_steps(3);
    assert_eq!(rows(&harness), ["Dusk", "Grain", "Ink Brush"]);
    harness.get_by_label("Reset filters").click();
    harness.run_steps(3);
    assert_eq!(rows(&harness), ["Grain", "Dusk", "Ink Brush"], "Reset returns to the catalog's order");
}

#[test]
fn the_details_dialog_fits_a_small_window_and_keeps_its_footer_in_sight() {
    let mut wordy = listing("Ink Brush", "ink-brush");
    wordy.summary = "A brush that follows the grain of the paper. ".repeat(80);
    let mut extensions = Extensions { detail: Some(("studio".into(), "ink-brush".into())), ..Default::default() };
    extensions.fixture(CatalogPage { items: vec![wordy], next_offset: None, total: Some(1), apart: Vec::new() }, Vec::new());
    let window = egui::vec2(720.0, 500.0);
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(window)
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    let inside = egui::Rect::from_min_size(egui::Pos2::ZERO, window);
    let done = harness.get_by_label("Done").rect();
    assert!(inside.contains_rect(done), "Done at {done:?} is outside the window");
}

#[test]
fn a_craft_app_has_one_tile_however_listings_spell_its_name_and_it_shows_them_all() {
    let app = &artcraft_launcher_core::SUITE[0];
    let works_with = |name: &str, host: String| {
        let mut listing = listing(name, &name.to_lowercase());
        listing.compatibility = vec![artcraft_launcher_core::extensions::Compatibility { host }];
        listing
    };
    let (lower, upper) = (app.name.to_lowercase(), app.name.to_uppercase());
    assert!(lower != upper && lower != app.name && upper != app.name, "no listing spells the app's name as the launcher does");
    let items = vec![works_with("Alder", lower), works_with("Birch", upper), works_with("Cedar", "Another host".into())];
    let mut extensions = Extensions::default();
    extensions.fixture(CatalogPage { items, next_offset: None, total: Some(3), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1440.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    // `get_by` takes exactly one match: the app has one tile, under the launcher's name for it.
    harness.get_by_role_and_label(egui::accesskit::Role::Button, app.name).click();
    harness.run_steps(3);
    for name in ["Alder", "Birch"] {
        assert!(harness.query_by_label(name).is_some(), "{name} works with the app, however it spells the name");
    }
    assert!(harness.query_by_label("Cedar").is_none(), "a listing for another host is not listed");
}

#[test]
fn empty_and_filtered_search_match_by_name_publisher_and_host() {
    let mut alpha = listing("Alpha Grain", "alpha");
    alpha.namespace.display_name = "North Studio".into();
    let mut beta = listing("Beta Tone", "beta");
    beta.namespace.display_name = "Prism Lab".into();
    beta.compatibility = vec![artcraft_launcher_core::extensions::Compatibility { host: "PhotoCraft".into() }];
    let mut gamma = listing("Gamma Curve", "gamma");
    gamma.namespace.display_name = "South Works".into();
    let items = vec![alpha, beta, gamma];

    let mut extensions = Extensions::default();
    extensions.fixture(CatalogPage { items: items.clone(), next_offset: None, total: Some(3), apart: Vec::new() }, Vec::new());

    // Empty and whitespace-only filters short-circuit and return every listing in catalog order.
    assert_eq!(extensions.compute_visible(&items), [0, 1, 2]);
    extensions.filter = "   ".into();
    assert_eq!(extensions.compute_visible(&items), [0, 1, 2]);

    // Matching by name, publisher display name, and host compatibility (case-insensitively).
    extensions.filter = "grain".into();
    assert_eq!(extensions.compute_visible(&items), [0]);
    extensions.filter = "PRISM".into();
    assert_eq!(extensions.compute_visible(&items), [1]);
    extensions.filter = "photocraft".into();
    assert_eq!(extensions.compute_visible(&items), [1]);
    extensions.filter = "nonexistent".into();
    assert!(extensions.compute_visible(&items).is_empty());
}

#[test]
fn off_screen_rows_are_culled_in_wide_list_and_filtered_grid() {
    let items: Vec<_> = (0..120)
        .map(|n| {
            let mut item = listing(&format!("Item {n:03}"), &format!("item-{n:03}"));
            item.details.kind = "plugin".into();
            item.details.category = Some("editing".into());
            item.summary = format!("Summary for item {n}");
            item
        })
        .collect();

    // Wide list table: 120 rows in a 1200x500 viewport only renders the visible slice (+ overscan).
    let mut list_ext = Extensions { list: true, ..Default::default() };
    list_ext.fixture(CatalogPage { items: items.clone(), next_offset: None, total: Some(120), apart: Vec::new() }, Vec::new());
    let mut list_harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1200.0, 500.0))
        .allow_missing_glyphs()
        .build_ui_state(page, list_ext);
    list_harness.run_steps(3);
    assert!(list_harness.query_by_label("View details · Item 000").is_some(), "top row is visible");
    assert!(list_harness.query_by_label("View details · Item 119").is_none(), "far off-screen row is culled");

    // Filtered card grid: 120 matching cards only renders rows intersecting the viewport (+ overscan).
    let mut grid_ext = Extensions { filter: "item".into(), ..Default::default() };
    grid_ext.fixture(CatalogPage { items, next_offset: None, total: Some(120), apart: Vec::new() }, Vec::new());
    let mut grid_harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1440.0, 600.0))
        .allow_missing_glyphs()
        .build_ui_state(page, grid_ext);
    grid_harness.run_steps(3);
    assert!(grid_harness.query_by_label("View details · Item 000").is_some(), "top card is visible");
    assert!(grid_harness.query_by_label("View details · Item 119").is_none(), "far off-screen card row is culled");
    // Verify consecutive card rows do not overlap vertically.
    let row0_bottom = grid_harness.get_by_label("View details · Item 000").rect().bottom();
    let row1_top = grid_harness.get_by_label("Item 003").rect().top();
    assert!(row1_top > row0_bottom, "row 1 ({row1_top}) must sit cleanly below row 0's controls ({row0_bottom})");
}
