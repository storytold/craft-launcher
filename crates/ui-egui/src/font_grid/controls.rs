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
    const THUMB_ASPECT: f32 = 0.55;
    const VALUE_WIDTH: f32 = 40.0;
    let label = ui.label(RichText::new(tl!("Size")).size(11.0).color(tokens.muted));
    let rail_width = (ui.available_width() - VALUE_WIDTH - ui.spacing().item_spacing.x).max(60.0);
    // Keep the native slider's drag, keyboard and accessibility behavior. Draw its face below.
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = rail_width;
            ui.spacing_mut().interact_size.y = 18.0;
            let visuals = ui.visuals_mut();
            visuals.selection.bg_fill = egui::Color32::TRANSPARENT;
            let states = &mut visuals.widgets;
            for state in [&mut states.inactive, &mut states.hovered, &mut states.active, &mut states.open] {
                state.bg_fill = egui::Color32::TRANSPARENT;
                state.fg_stroke = egui::Stroke::NONE;
            }
            ui.add(
                egui::Slider::new(size, MIN..=MAX)
                    .step_by(1.0)
                    .show_value(false)
                    .trailing_fill(false)
                    .handle_shape(egui::style::HandleShape::Rect { aspect_ratio: THUMB_ASPECT }),
            )
            .labelled_by(label.id)
        })
        .inner;

    // The native slider insets each endpoint by half the handle width.
    let thumb_y = response.rect.height() / 2.5;
    let thumb_x = thumb_y * THUMB_ASPECT;
    let left = response.rect.left() + thumb_x;
    let right = response.rect.right() - thumb_x;
    let y = response.rect.center().y;
    let ratio = f32::from(size.saturating_sub(MIN)) / f32::from(MAX - MIN);
    let x = egui::lerp(left..=right, ratio.clamp(0.0, 1.0));
    let painter = ui.painter();
    let track = egui::Rect::from_min_max(egui::pos2(left, y - 1.0), egui::pos2(right, y + 1.0));
    painter.rect_filled(track, 0.0, tokens.line_strong);
    painter.rect_filled(track.with_max_x(x), 0.0, tokens.accent);
    let thumb = egui::Rect::from_center_size(egui::pos2(x, y), 2.0 * egui::vec2(thumb_x, thumb_y));
    painter.rect_filled(thumb, 0.0, if tokens.dark { tokens.ink } else { tokens.surface });
    if !tokens.dark {
        // The white thumb and preview bar share the same fill in light mode.
        painter.rect_stroke(thumb, 0.0, egui::Stroke::new(1.0, tokens.muted), egui::StrokeKind::Inside);
    }
    if response.has_focus() {
        painter.rect_stroke(response.rect.expand(1.0), 0.0, egui::Stroke::new(1.0, tokens.focus), egui::StrokeKind::Inside);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.add_sized(
        [VALUE_WIDTH, 18.0],
        egui::Label::new(
            RichText::new(crate::i18n::fmt(tl!("{size} pt"), &[("size", &size.to_string())])).monospace().size(11.0).color(tokens.muted),
        )
        .selectable(false),
    );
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
        filter_panel::choice(ui, tl!("Script"), tl!("Any script"), &mut self.script, scripts);
        ui.add_space(10.0);
        let languages = self.index.iter().flat_map(|idx| idx.languages()).map(|lang| (lang.id.clone(), lang.name.clone()));
        filter_panel::choice(ui, tl!("Language"), tl!("Any language"), &mut self.language, languages);
        ui.add_space(10.0);
        let sources: BTreeSet<_> = self.families.iter().map(|family| family.source.clone()).collect();
        filter_panel::choice(ui, tl!("Source"), tl!("All sources"), &mut self.source, sources.into_iter().map(|s| (s.clone(), s)));
    }

    pub(super) fn filter_panel(&mut self, ui: &mut Ui, settings: &FontSettings) {
        if filter_panel::header(ui) {
            self.reset_filters();
        }
        filter_panel::section(ui, |ui| {
            let heading = filter_panel::label(ui, tl!("Search fonts"));
            ui.add_space(4.0);
            ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(ui.available_width()).hint_text(tl!("Search fonts")))
                .labelled_by(heading.id);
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
        filter_panel::footer(ui, &crate::i18n::tn(matching as u64, "{n} matching font", "{n} matching fonts"));
    }
}
