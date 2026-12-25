//! The storefront's rails.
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
    extensions.fixture(CatalogPage { items, next_offset: None, total: Some(10), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        // Tall enough for both rails: a rail under the fold takes no press.
        .with_size(egui::vec2(1440.0, 1300.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    // A listing can be in two rails (New and its kind's), so the first plugin is counted, not taken as one.
    let cards = |harness: &egui_kittest::Harness<'_, Extensions>, name: &str| harness.query_all_by_label(&format!("{name} · View details")).count();
    assert!(cards(&harness, "Plugin 1") > 0 && cards(&harness, "Alpha") > 0, "each kind has a rail");
    assert_eq!(cards(&harness, "Plugin 8"), 0, "a rail shows one row");
    harness.get_by_label("View all · Plugins").click();
    harness.run_steps(3);
    assert_eq!(harness.state().kind, "plugin");
    assert!(harness.query_by_label("Plugin 8 · View details").is_some() && harness.query_by_label("Alpha").is_none());
}

#[test]
fn tab_enters_a_rail_below_the_viewport_and_scrolls_the_card_into_sight() {
    let mut extensions = Extensions::default();
    let items = (0..30).map(|i| listing(&format!("Item {i}"), &format!("item-{i}"))).collect();
    extensions.fixture(CatalogPage { items, next_offset: None, total: Some(30), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1440.0, 600.0))
        .allow_missing_glyphs()
        .build_ui_state(
            |ui, (extensions, offset): &mut (Extensions, Option<f32>)| {
                let mut scroll = egui::ScrollArea::vertical();
                if let Some(offset) = offset.take() {
                    scroll = scroll.vertical_scroll_offset(offset);
                }
                scroll.show(ui, |ui| {
                    let _ = ui.button("Before rail");
                    ui.add_space(700.0);
                    extensions.body(ui, &NoBackend);
                });
            },
            (extensions, None),
        );
    harness.run_steps(3);
    harness.get_by_label("Before rail").focus();
    harness.run_steps(2);
    harness.key_press(egui::Key::Tab);
    harness.run_steps(30);
    let card = harness.get_by_label("Item 0 · View details");
    assert!(card.is_focused());
    assert!(card.rect().top() < 600.0, "the first rail card scrolls into view");

    // Move the viewport far enough to cull the first row without changing keyboard focus.
    harness.state_mut().1 = Some(3000.0);
    harness.run_steps(3);
    let card = harness.get_by_label("Item 0 · View details");
    assert!(card.rect().bottom() < 0.0);
    assert!(card.is_focused());
    harness.key_press(egui::Key::Tab);
    harness.run_steps(30);
    assert!(harness.get_by_label("Item 1 · View details").is_focused());
}
