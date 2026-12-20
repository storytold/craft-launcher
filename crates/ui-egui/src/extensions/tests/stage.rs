//! The featured stage on the Extensions page: where it stands, its Hide and Show, and the ways
//! to turn it.
use super::*;
use egui::accesskit::Role;
use egui_kittest::kittest::NodeT;

/// The page with two featured themes and a plugin, in a window `width` wide.
fn featured_page(width: f32) -> egui_kittest::Harness<'static, Extensions> {
    let of = |name: &str, kind: &str, featured: bool| {
        let mut listing = listing(name, name);
        listing.details.kind = kind.into();
        listing.details.featured = featured;
        listing.summary = format!("{name} adds grain, halation and print curves to every Craft app that edits pictures.");
        listing
    };
    let items = vec![of("Alpha", "theme", true), of("Beta", "theme", true), of("Gamma", "plugin", false)];
    let mut extensions = Extensions::default();
    extensions.fixture(CatalogPage { items, next_offset: None, total: Some(3), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(width, 1300.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    harness
}

#[test]
fn the_featured_heading_hides_and_shows_the_stage_and_stays_where_it_was() {
    let mut harness = featured_page(1440.0);
    let hide = harness.get_by_label("Hide · Featured").rect();
    let tick = harness.get_by_role_and_label(Role::Button, "Featured · Beta").rect();
    assert!(hide.bottom() < tick.top(), "the control is over the stage it hides");
    assert!(tick.bottom() < harness.get_by_label("craft.ing ↗").rect().top(), "the toolbar is under the stage");
    harness.get_by_label("Hide · Featured").click();
    harness.run_steps(3);
    assert!(harness.state().featured_hidden);
    assert!(harness.query_by_role_and_label(Role::Button, "Featured · Beta").is_none(), "the stage is gone");
    assert!(harness.query_all_by_label("Gamma · View details").next().is_some(), "the rails stay");
    let show = harness.get_by_label("Show · Featured").rect();
    assert!((show.right() - hide.right()).abs() < 1.0 && (show.top() - hide.top()).abs() < 1.0, "Show stands where Hide did: {show:?}, {hide:?}");
    assert!(show.bottom() < harness.get_by_label("craft.ing ↗").rect().top(), "still over the toolbar");
    harness.get_by_label("Show · Featured").click();
    harness.run_steps(3);
    assert!(harness.query_by_role_and_label(Role::Button, "Featured · Beta").is_some(), "and Show brings it back");
}

/// Whether the tick named `name` is the one of the listing in front.
fn leads(harness: &egui_kittest::Harness<'static, Extensions>, name: &str) -> bool {
    harness.get_by_role_and_label(Role::Button, name).accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
}

#[test]
fn the_stage_follows_its_ticks_and_its_previous_and_next_buttons() {
    let mut harness = featured_page(1440.0);
    assert!(harness.query_by_label("craft.ing ↗ · Alpha").is_some() && harness.query_by_label("craft.ing ↗ · Beta").is_none());
    harness.get_by_role_and_label(Role::Button, "Featured · Beta").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("craft.ing ↗ · Beta").is_some(), "the listing whose tick is pressed takes the stage");
    assert!(harness.query_by_label("craft.ing ↗ · Alpha").is_none());
    harness.get_by_role_and_label(Role::Button, "Next · Featured").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("craft.ing ↗ · Alpha").is_some(), "Next goes on round to the first listing");
    harness.get_by_role_and_label(Role::Button, "Previous · Featured").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("craft.ing ↗ · Beta").is_some());
}

#[test]
fn an_arrow_key_on_a_tick_turns_the_stage_and_takes_the_focus_along() {
    let mut harness = featured_page(1440.0);
    harness.get_by_role_and_label(Role::Button, "Featured · Alpha").focus();
    harness.run_steps(2);
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(3);
    assert!(leads(&harness, "Featured · Beta"), "the next listing leads");
    assert!(harness.get_by_role_and_label(Role::Button, "Featured · Beta").is_focused(), "and its tick has the focus");
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(3);
    assert!(leads(&harness, "Featured · Alpha"), "past the last tick comes the first");
}

#[test]
fn a_wide_stage_has_its_words_left_of_the_cards_and_a_narrow_one_under_them() {
    let harness = featured_page(1640.0);
    let (words, tick) = (harness.get_by_label("View details").rect(), harness.get_by_role_and_label(Role::Button, "Featured · Alpha").rect());
    assert!(words.right() < tick.left() && words.top() < tick.bottom(), "in one row: {words:?} beside {tick:?}");
    assert!(harness.query_by_label("Rating").is_some(), "with the listing's facts, which the row has no room for");
    let harness = featured_page(1000.0);
    let (words, tick) = (harness.get_by_label("View details").rect(), harness.get_by_role_and_label(Role::Button, "Featured · Alpha").rect());
    assert!(words.top() > tick.bottom(), "under the cards: {words:?} below {tick:?}");
    assert!(harness.query_by_label("Rating").is_none());
}

#[test]
fn a_pointer_drag_across_the_cards_turns_the_stage() {
    let mut harness = featured_page(1640.0);
    assert!(leads(&harness, "Featured · Alpha"));
    // A press on the front card, over the ticks, pulled a card's width to the left.
    let from = harness.get_by_role_and_label(Role::Button, "Featured · Alpha").rect().center() - egui::vec2(0.0, 150.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    harness.event(egui::Event::PointerMoved(from));
    harness.event(button(from, true));
    harness.step();
    for step in 1..=8 {
        harness.event(egui::Event::PointerMoved(from - egui::vec2(40.0 * step as f32, 0.0)));
        harness.step();
    }
    harness.event(button(from - egui::vec2(320.0, 0.0), false));
    harness.run_steps(3);
    assert!(leads(&harness, "Featured · Beta"), "the next listing leads");
    assert!(harness.query_by_label("Done").is_none(), "and the drag did not open the card's details");
}

/// The launcher loads the start of the catalog, and the featured projects can all stand past it.
#[test]
fn a_featured_project_past_the_loaded_listings_takes_the_stage_and_opens_its_details() {
    let mut catalog = CatalogPage { items: vec![listing("Plain", "plain")], next_offset: Some(1), total: Some(2), apart: Vec::new() };
    let far = br#"{"items":[{"thumbnail_url":null,"project":{"name":"Far","summary":"","path_slug":"far","public_id":"far",
        "namespace":{"handle":"studio","display_name":"Studio"}}}]}"#;
    catalog.apply_featured(&artcraft_launcher_core::extensions::Featured::parse(far).unwrap());
    let mut extensions = Extensions::default();
    extensions.fixture(catalog, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1440.0, 1300.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    assert!(harness.query_by_label("Hide · Featured").is_some(), "the banner is there");
    assert_eq!(harness.query_all_by_label("Far · View details").count(), 1, "only the banner's card: the listings do not gain one");
    harness.get_by_label("View details").click();
    harness.run_steps(3);
    assert!(harness.state().detail_open(), "its details stay open, though the catalog has not reached it");
}
