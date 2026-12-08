//! The storefront's rails and the covers Craft app listings borrow.
use super::*;

#[test]
fn a_rail_shows_one_row_and_its_view_all_filters_by_kind() {
    let of = |name: &str, kind: &str| {
        let mut listing = listing(name, name);
        listing.details.kind = kind.into();
        listing
    };
    let mut items = vec![of("Alpha", "theme"), of("Beta", "theme")];
    // More plugins than one row of a rail holds at any width.
    items.extend((1..=8).map(|n| of(&format!("Plugin {n}"), "plugin")));
    let mut extensions = Extensions::default();
    extensions.fixture(CatalogPage { items, next_offset: None, total: Some(10) }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        // Tall enough for both rails: a rail under the fold takes no press.
        .with_size(egui::vec2(1440.0, 1300.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    // A listing can be in two rails (New and its kind's), so the first plugin is counted, not taken as one.
    let cards = |harness: &egui_kittest::Harness<'_, Extensions>, name: &str| harness.query_all_by_label(&format!("View details · {name}")).count();
    assert!(cards(&harness, "Plugin 1") > 0 && cards(&harness, "Alpha") > 0, "each kind has a rail");
    assert_eq!(cards(&harness, "Plugin 8"), 0, "a rail shows one row");
    harness.get_by_label("View all · Plugins").click();
    harness.run_steps(3);
    assert_eq!(harness.state().kind, "plugin");
    assert!(harness.query_by_label("View details · Plugin 8").is_some() && harness.query_by_label("Alpha").is_none());
}

#[test]
fn a_craft_app_listing_without_a_cover_borrows_the_apps_lead_screenshot() {
    use artcraft_launcher_core::details::AppDetails;
    let key = AppDetails::by_id("photocraft").and_then(|app| app.shots.first()).map(|shot| shot.key).unwrap_or_default();
    assert!(!key.is_empty(), "PhotoCraft has a details page with pictures");
    let mut covered = listing("VectorCraft", "vectorcraft");
    covered.details.cover_url = Some("/api/v1/project-images/image_1".into());
    let mut extensions = Extensions::default();
    let items = vec![listing("PhotoCraft", "photocraft"), listing("Ink Brush", "ink-brush"), covered];
    extensions.fixture(CatalogPage { items, next_offset: None, total: Some(3) }, Vec::new());
    assert_eq!(extensions.app_shots_wanted(), ["photocraft"], "only the app whose listing has no cover of its own");
    assert!(extensions.app_shots_wanted().is_empty(), "an app is asked for once");

    // Whether the listing at `index` has a borrowed cover to draw.
    let borrows = |extensions: &Extensions, index: usize| {
        let page = extensions.page.as_ref().and_then(|page| page.as_ref().ok());
        page.and_then(|page| extensions.thumbs.apps.source(&page.items[index])).is_some()
    };
    assert!(!borrows(&extensions, 0), "nothing shows before the picture arrives");
    let mut pictures = std::collections::HashMap::new();
    pictures.insert(("photocraft".to_owned(), key.to_owned()), crate::details::Picture::Ready(vec![0xFF, 0xD8].into()));
    extensions.hold_app_shots(&pictures);
    assert!(borrows(&extensions, 0));
    assert!(!borrows(&extensions, 1), "a listing that is no Craft app borrows nothing");
}
