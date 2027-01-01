//! The Brazilian Portuguese (pt-BR) UI test and snapshot generator.

mod locale_fixture;

use artcraft_launcher_core::Os;
use artcraft_launcher_ui_egui::settings::ViewMode;
use egui_kittest::kittest::Queryable;

fn harness(view: ViewMode) -> locale_fixture::LocaleHarness {
    let fixture = locale_fixture::Fixture { os: Os::Windows, ..Default::default() };
    locale_fixture::harness(view, egui::Theme::Dark, "pt-BR", fixture, Vec::new()).0
}

#[test]
fn portuguese_ui_translates_labels_dates_and_messages() {
    let mut h = harness(ViewMode::Grid);
    h.run_steps(8);
    assert!(h.query_by_label("Launcher").is_none());
    assert!(h.query_all_by_label("ArtCraft").count() >= 1);
    h.get_by_label("Edição de imagens");
    h.get_by_label("Atualizar para 0.5.0");
    h.get_by_label_contains("Conferindo a soma de verificação…");
    h.get_by_label("LightCraft atualizado para 0.5.0");

    let mut table = harness(ViewMode::Table);
    table.run_steps(8);
    table.get_by_label("Versão");
    table.get_by_label("Detalhes de PhotoCraft").click();
    table.run_steps(8);
    assert!(table.query_all_by_label_contains("de ago. de 2026").count() >= 1);
}

/// Brazilian Portuguese writes the launcher's longest dates ("29 de ago. de 2026"): App Details
/// must show one whole, not cut to "29 de ago...".
#[test]
fn the_table_shows_the_longest_dates_whole() {
    let mut h = harness(ViewMode::Table);
    h.run_steps(4);
    h.get_by_label("Detalhes de PhotoCraft").click();
    h.run_steps(8);
    let text = "29 de ago. de 2026";
    let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let whole = h.ctx.fonts_mut(|f| f.layout_no_wrap(text.into(), font, egui::Color32::WHITE).size().x);
    let date = h.get_all_by_label_contains(text).next().expect("a release date in details");
    // A label cut with an ellipsis keeps its full text, so only its width tells.
    assert!(date.rect().width() >= whole - 0.5, "{:?} of {whole}", date.rect());
}
