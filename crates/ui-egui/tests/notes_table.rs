//! Renders release notes with a Markdown table and checks that the rows share one grid.
//!
//! A table drawn as one shared `egui::Grid` (all rows in one grid, `end_row()` between them)
//! sizes its columns to the widest cell across every row and stripes the rows alternately.
//! Drawn as one grid per row, each row is a fresh single-row grid, so it never stripes and its
//! columns do not stretch to fit a long cell on another row. This is the regression test for
//! that fix: it renders the table through the real notes path and checks both the column
//! alignment (the columns of every row sit at the same x) and the alternating row stripes.

use artcraft_launcher_ui_egui::theme::{self, ThemeChoice};
use egui_kittest::{Harness, kittest::Queryable};

/// A harness that has the launcher's fonts, theme and English labels before its first pass, then
/// draws the notes through the real `show_scaled` path (the one the details dialog uses).
fn notes_harness(notes: &'static str) -> Harness<'static> {
    Harness::builder()
        .with_accessibility_check(true)
        .with_render_cursor(false)
        .with_context_setup(move |ctx| {
            artcraft_launcher_ui_egui::framework::install_headless(ctx);
            artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
            theme::install_fonts(ctx, None);
            theme::apply(ctx, ThemeChoice::Dark);
        })
        .with_size(egui::vec2(600.0, 400.0))
        .build_ui(move |ui| {
            artcraft_launcher_ui_egui::show_scaled(ui, notes, 1.0);
        })
}

/// The painted opaque row stripes: filled rectangles whose mid channel is the striped fill, not
/// the page background. Only a table drawn as one shared grid paints these, alternating down rows.
fn striped_rows(h: &Harness<'_>) -> Vec<egui::Rect> {
    fn walk(shape: &egui::Shape, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            egui::Shape::Rect(shape) if shape.fill.is_opaque() && shape.fill.g() > 20 && shape.fill.g() < 40 => out.push(shape.rect),
            _ => {}
        }
    }
    let mut out = Vec::new();
    h.output().shapes.iter().for_each(|c| walk(&c.shape, &mut out));
    out.sort_by(|a, b| a.top().total_cmp(&b.top()));
    out
}

#[test]
fn a_tables_rows_share_one_grid_and_its_columns_align() {
    // Two rows with a short first cell flank one with a long first cell, and one row has an
    // empty interior (middle) cell. A shared grid sizes the first column to the longest cell and
    // stripes the rows alternately; a grid per row does neither.
    let notes = "## What's Changed
| A | 11 | x |
| A much longer first column | 22 | y |
| Z | 33 | z |
| Short | | w |";
    let mut h = notes_harness(notes);
    // Let the layout settle (the first pass builds the columns; a later pass keeps them).
    h.run_steps(10);

    // The second column of every row sits at the same x: the shared grid aligns them.
    let x1 = h.get_by_label("11").rect().left();
    let x2 = h.get_by_label("22").rect().left();
    let x3 = h.get_by_label("33").rect().left();
    let tolerance = 0.5;
    assert!(
        (x1 - x2).abs() < tolerance && (x2 - x3).abs() < tolerance && (x1 - x3).abs() < tolerance,
        "the second column must sit at the same x on every row: got {x1}, {x2}, {x3}",
    );

    // The rows are striped alternately. A table drawn as one grid per row would paint no stripe
    // (each row is its own grid's row 0, which is not striped), so the two stripes prove the rows
    // share one grid and that a long first cell stretches the shared first column.
    let stripes = striped_rows(&h);
    assert!(stripes.len() >= 2, "the rows of one table must be striped: got {} stripe(s)", stripes.len(),);
    let (a, b) = (stripes[0], stripes[1]);
    assert!(b.top() > a.bottom() + 8.0, "the striped rows must alternate, not sit side by side: {a:?} {b:?}",);
    h.check_accessibility();
}
#[test]
fn a_table_cell_grows_to_its_content_width_and_keeps_placeholder_rows() {
    let notes = "| Header | Other |
| --- | --- |
| alpha beta gamma delta epsilon zeta eta theta iota kappa | end |
| - | - |";
    let mut h = notes_harness(notes);
    h.run_steps(10);

    let long = h.get_by_label("alpha beta gamma delta epsilon zeta eta theta iota kappa").rect();
    let end = h.get_by_label("end").rect();
    assert!(end.left() > long.right(), "the second column must follow the long cell, not wrap inside it: {long:?} {end:?}");

    // `| - | - |` after the header delimiter is data, not a separator row: both cells stay visible.
    assert_eq!(h.get_all_by_label("-").count(), 2, "the placeholder data row must stay visible");
    h.check_accessibility();
}
