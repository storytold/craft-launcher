//! The View button on the Extensions toolbar.
use super::*;

#[test]
fn the_view_button_steps_the_rail_cards_through_small_medium_and_large_then_the_list() {
    // The rails take their columns from the Apps grid (`CatalogLayout::columns`), where two sizes
    // next to each other can have the same number at one width. Small always has more than Large.
    // The page starts with Small cards.
    let mut extensions = Extensions::default();
    // More plugins than one row of a rail holds at any size, and a second kind so the rails go by kind.
    let mut items: Vec<_> = (1..=12).map(|n| listing(&format!("Plugin {n}"), &format!("plugin-{n}"))).collect();
    items.iter_mut().for_each(|item| item.details.kind = "plugin".into());
    items.push(listing("Dusk", "dusk"));
    items[12].details.kind = "theme".into();
    extensions.fixture(CatalogPage { items, next_offset: None, total: Some(13), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(2560.0, 1400.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    let in_a_row = |harness: &egui_kittest::Harness<'_, Extensions>| {
        (1..=12).filter(|n| harness.query_all_by_label(&format!("Plugin {n} · View details")).next().is_some()).count()
    };
    let mut rows = vec![in_a_row(&harness)];
    for _ in 0..2 {
        harness.get_by_label("View").click();
        harness.run_steps(3);
        rows.push(in_a_row(&harness));
    }
    assert!(rows[0] >= rows[1] && rows[1] >= rows[2] && rows[0] > rows[2], "a larger card leaves fewer in a row: {rows:?}");
    harness.get_by_label("View").click();
    harness.run_steps(3);
    assert!(harness.state().list, "after Large comes the list");
}

#[test]
fn the_view_button_also_sizes_the_cards_of_a_search() {
    let mut extensions = Extensions { filter: "plugin".into(), ..Default::default() };
    let items: Vec<_> = (1..=12).map(|n| listing(&format!("Plugin {n}"), &format!("plugin-{n}"))).collect();
    extensions.fixture(CatalogPage { items, next_offset: None, total: Some(12), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(2560.0, 1400.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    // The cards of the first row: their buttons are level with the first card's.
    let in_a_row = |harness: &egui_kittest::Harness<'_, Extensions>| {
        let top = |n: usize| harness.get_by_label(&format!("View details · Plugin {n}")).rect().top();
        (1..=12).filter(|n| (top(*n) - top(1)).abs() < 1.0).count()
    };
    let mut rows = vec![in_a_row(&harness)];
    for _ in 0..2 {
        harness.get_by_label("View").click();
        harness.run_steps(3);
        rows.push(in_a_row(&harness));
    }
    assert!(rows[0] >= rows[1] && rows[1] >= rows[2] && rows[0] > rows[2], "a larger card leaves fewer in a row: {rows:?}");
}

#[test]
fn a_listing_with_a_name_of_many_lines_keeps_its_dialogs_footer_in_the_window() {
    let name = ["Brush"; 30].join(
        "
",
    );
    let mut extensions = Extensions { detail: Some(("studio".into(), "brush".into())), ..Default::default() };
    extensions.fixture(CatalogPage { items: vec![listing(&name, "brush")], next_offset: None, total: Some(1), apart: Vec::new() }, Vec::new());
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(720.0, 500.0))
        .allow_missing_glyphs()
        .build_ui_state(page, extensions);
    harness.run_steps(3);
    // The header's title is the name on one line, cut short; it and the footer are in the window.
    let (title, done) = (harness.get_by_label_contains("Brush Brush").rect(), harness.get_by_label("Done").rect());
    assert!(title.top() >= 0.0 && title.bottom() <= done.top() && done.bottom() <= 500.0, "the title {title:?} and Done {done:?}");
    assert!(harness.query_all_by_label(&name).next().is_some(), "the whole name is still on the page");
}
