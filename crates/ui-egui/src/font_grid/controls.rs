//! The Fonts grid's own controls: the preview bar and size slider, and what the Fonts page puts
//! in the shared Filters popover (`crate::filter_panel` draws the rows).
//!
//! A child of `font_grid`, so the popover reads and resets the grid's private filter state.
//! Colours come only from [`Tokens`].

use std::collections::BTreeSet;

use egui::{RichText, Ui};

use super::{FontGrid, FontOrder};
use crate::filter_panel;
use crate::settings::FontSettings;
use crate::theme::Tokens;

pub(super) fn font_preview_bar(ui: &mut Ui, settings: &mut FontSettings) {
    let tokens = Tokens::get(ui.ctx());
    let preset_sample = super::preset_sample(&settings.preset);
    crate::boxes::surface(&tokens).inner_margin(egui::Margin::symmetric(13, 0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            let preview_label = ui.label(RichText::new(tl!("Preview")).size(11.0).color(tokens.muted));
            ui.separator();
            let size_width = (ui.available_width() * 0.45).clamp(180.0, 244.0);
            let text_width = (ui.available_width() - size_width - 2.0 * ui.spacing().item_spacing.x - 1.0).max(44.0);
            ui.add(
                egui::TextEdit::singleline(&mut settings.sample)
                    .align(egui::Align2::LEFT_CENTER)
                    .frame(egui::Frame::NONE)
                    .desired_width(text_width)
                    .hint_text(preset_sample),
            )
            .labelled_by(preview_label.id);
            crate::widgets::rule(ui, 34.0);
            ui.add_space(4.0);
            preview_size_slider(ui, &mut settings.size, tokens);
        });
    });
}

fn preview_size_slider(ui: &mut Ui, size: &mut u16, tokens: Tokens) {
    // Craft Font Manager's panel uses the same bounds, so a size saved by another Craft app is
    // never clamped here.
    const MIN: u16 = 12;
    const MAX: u16 = 120;
    const VALUE_WIDTH: f32 = 40.0;
    let label = ui.label(RichText::new(tl!("Size")).size(11.0).color(tokens.muted));
    let rail_width = (ui.available_width() - VALUE_WIDTH - ui.spacing().item_spacing.x).max(60.0);
    crate::slider::slider(ui, size, MIN..=MAX, 1.0, rail_width, label.id);
    ui.add_sized(
        [VALUE_WIDTH, 18.0],
        egui::Label::new(
            RichText::new(crate::i18n::fmt(tl!("{size} pt"), &[("size", &size.to_string())])).monospace().size(11.0).color(tokens.muted),
        )
        .selectable(false),
    );
}

fn choice_name(name: &str, alternate: Option<&str>) -> String {
    match alternate {
        Some(other) if !other.is_empty() && other != name => format!("{name} · {other}"),
        _ => name.to_owned(),
    }
}

impl FontGrid {
    fn filter_choices(&mut self, ui: &mut Ui) {
        let scripts: BTreeSet<_> = self
            .index
            .iter()
            .flat_map(|idx| idx.scripts())
            .map(|script| (script.id.clone(), script.name.clone()))
            .chain(self.families.iter().filter(|family| !family.script.is_empty()).map(|family| (family.script.clone(), family.script.clone())))
            .collect();
        let scripts = scripts.into_iter().map(|(key, name)| (key, choice_name(&name, Some(crate::i18n::t(&name)))));
        filter_panel::searchable_choice(ui, tl!("Script"), tl!("Any script"), &mut self.script, scripts);
        ui.add_space(10.0);
        let languages =
            self.index.iter().flat_map(|idx| idx.languages()).map(|lang| (lang.id.clone(), choice_name(&lang.name, lang.autonym.as_deref())));
        filter_panel::searchable_choice(ui, tl!("Language"), tl!("Any language"), &mut self.language, languages);
        ui.add_space(10.0);
        let sources: BTreeSet<_> = self.families.iter().map(|family| family.source.clone()).collect();
        filter_panel::choice(ui, tl!("Source"), tl!("All sources"), &mut self.source, sources.into_iter().map(|s| (s.clone(), s)));
    }

    pub(super) fn filter_panel(&mut self, ui: &mut Ui, settings: &FontSettings) {
        if filter_panel::header(ui) {
            self.reset_filters();
        }
        filter_panel::section(ui, |ui| {
            filter_panel::search(ui, tl!("Search fonts"), &mut self.query);
            ui.add_space(10.0);
            self.filter_choices(ui);
            ui.add_space(10.0);
            crate::boxes::rule(ui);
            ui.add_space(6.0);
            filter_panel::switch(ui, tl!("Variable fonts only"), tl!("Continuous weight and optical axes"), &mut self.variable_only);
            ui.add_space(6.0);
            crate::boxes::rule(ui);
            ui.add_space(9.0);
            filter_panel::label(ui, tl!("Sort by"));
            ui.add_space(5.0);
            let orders = [(FontOrder::Catalog, tl!("Catalog order")), (FontOrder::Name, tl!("Name (A–Z)")), (FontOrder::Styles, tl!("Styles"))];
            filter_panel::segments(ui, &mut self.sort, &orders);
        });
        let needle = self.query.trim().to_lowercase();
        let matching = self.families.iter().filter(|family| self.matches(family, settings, &needle)).count();
        // No count while the page is still loading its fonts: the list is not whole before that.
        let count = if self.warm() { crate::i18n::tn(matching as u64, "{n} matching font", "{n} matching fonts") } else { String::new() };
        filter_panel::footer(ui, &count);
    }
}
