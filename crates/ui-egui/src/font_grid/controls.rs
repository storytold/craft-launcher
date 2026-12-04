//! The Fonts grid's own controls: the preview bar and size slider, the Filters popover's rows
//! (choice dropdowns, the Variable fonts only switch, the sort row) and the popover itself.
//!
//! A child of `font_grid`, so the popover reads and resets the grid's private filter state.
//! Colours come only from [`Tokens`]; every switch and choice exposes its visible label.

use std::collections::BTreeSet;

use egui::{RichText, Ui};

use super::{FILTER_LABEL_SIZE, FILTER_PANEL_INSET, FILTER_PANEL_WIDTH, FontGrid, FontOrder};
use crate::settings::FontSettings;
use crate::theme::Tokens;
use crate::widgets::{self, Kind};

pub(super) fn font_preview_bar(ui: &mut Ui, settings: &mut FontSettings) {
    let tokens = Tokens::get(ui.ctx());
    let preset_sample = super::preset_sample(&settings.preset);
    egui::Frame::new().fill(tokens.surface).stroke(tokens.hairline()).inner_margin(egui::Margin::symmetric(13, 0)).show(ui, |ui| {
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
            let (divider, _) = ui.allocate_exact_size(egui::vec2(1.0, 34.0), egui::Sense::hover());
            ui.painter().rect_filled(divider, 0.0, tokens.line);
            ui.add_space(4.0);
            preview_size_slider(ui, &mut settings.size, tokens);
        });
    });
}

fn preview_size_slider(ui: &mut Ui, size: &mut u16, tokens: Tokens) {
    // The shared FontsPanel toolbar uses the same bounds, so changing views never clamps
    // a legitimate preview size.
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

fn filter_rule(ui: &mut Ui, tokens: Tokens) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, tokens.table_divider);
}

fn font_sort_row(ui: &mut Ui, sort: &mut FontOrder) {
    let tokens = Tokens::get(ui.ctx());
    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 29.0), egui::Sense::hover());
    let choices = [(FontOrder::Catalog, tl!("Catalog order")), (FontOrder::Name, tl!("Name (A–Z)")), (FontOrder::Styles, tl!("Styles"))];
    let width = row.width() / choices.len() as f32;
    let painter = ui.painter();
    for (index, (order, label)) in choices.into_iter().enumerate() {
        let rect = egui::Rect::from_min_size(row.min + egui::vec2(index as f32 * width, 0.0), egui::vec2(width, row.height()));
        let response = ui.interact(rect, ui.scope_id().with(("font-sort", index)), egui::Sense::click());
        if response.clicked() {
            *sort = order;
            ui.ctx().request_repaint();
        }
        let selected = *sort == order;
        let (fill, ink) = if selected {
            (tokens.segment_selected, tokens.ink)
        } else if response.hovered() {
            (tokens.hover, tokens.ink)
        } else {
            (tokens.table_header, tokens.muted)
        };
        painter.rect_filled(rect, 0.0, fill);
        let mut layout =
            egui::text::LayoutJob::simple(label.to_owned(), egui::FontId::proportional(crate::theme::BUTTON_SIZE), ink, (width - 12.0).max(0.0));
        layout.wrap.max_rows = 1;
        layout.wrap.break_anywhere = true;
        let galley = painter.layout_job(layout);
        painter.galley(rect.center() - galley.size() / 2.0, galley, ink);
        if selected {
            painter.rect_filled(rect.with_min_y(rect.bottom() - 2.0).shrink2(egui::vec2(1.0, 0.0)), 0.0, tokens.accent);
        }
        if index > 0 {
            painter.vline(rect.left(), row.top()..=row.bottom(), tokens.hairline());
        }
        if response.has_focus() {
            painter.rect_stroke(rect.shrink(1.0), 0.0, egui::Stroke::new(1.0, tokens.focus), egui::StrokeKind::Inside);
        }
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
        response.on_hover_text(label).on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    painter.rect_stroke(row, 0.0, tokens.hairline(), egui::StrokeKind::Inside);
}

fn filter_choice(ui: &mut Ui, label: &str, any: &str, value: &mut String, choices: impl IntoIterator<Item = (String, String)>) {
    let t = Tokens::get(ui.ctx());
    let heading = ui.label(RichText::new(label).size(FILTER_LABEL_SIZE).color(t.muted));
    ui.add_space(4.0);
    let choices: Vec<_> = choices.into_iter().collect();
    let selected = choices.iter().find(|(key, _)| key == value).map_or(any, |(_, name)| name).to_owned();
    let popup_style = ui.style().as_ref().clone().into();
    let field_background = ui.painter().add(egui::Shape::Noop);
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size.y = 30.0;
            ui.spacing_mut().button_padding = egui::vec2(11.0, 5.0);
            let visuals = &mut ui.visuals_mut().widgets;
            for state in [&mut visuals.inactive, &mut visuals.hovered, &mut visuals.active, &mut visuals.open] {
                state.weak_bg_fill = egui::Color32::TRANSPARENT;
                state.bg_stroke = egui::Stroke::NONE;
                state.expansion = 0.0;
            }
            let color = if value.is_empty() { t.muted } else { t.ink };
            let combo = egui::ComboBox::from_id_salt(label)
                .selected_text(RichText::new(selected).size(12.0).color(color))
                .width(ui.available_width())
                .height(260.0)
                .truncate()
                .popup_style(popup_style)
                .icon(move |ui, rect, _, _| {
                    let center = rect.center();
                    ui.painter().add(egui::Shape::line(
                        vec![center + egui::vec2(-4.0, -2.0), center + egui::vec2(0.0, 2.0), center + egui::vec2(4.0, -2.0)],
                        egui::Stroke::new(1.4, t.muted),
                    ));
                });
            widgets::filter_dropdown(ui, combo, |ui| {
                let mut response = ui.selectable_value(value, String::new(), any);
                for (key, name) in choices {
                    response |= ui.selectable_value(value, key, name);
                }
                response
            })
            .response
            .labelled_by(heading.id)
        })
        .inner;
    let border = if response.has_focus() {
        t.focus
    } else if !value.is_empty() {
        t.accent
    } else {
        t.line
    };
    ui.painter().set(
        field_background,
        egui::epaint::RectShape::new(response.rect, 0.0, t.table_header, egui::Stroke::new(1.0, border), egui::StrokeKind::Inside),
    );
}

fn variable_switch(ui: &mut Ui, value: &mut bool) {
    let t = Tokens::get(ui.ctx());
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let label = tl!("Variable fonts only");
    let painter = ui.painter();
    painter.text(rect.left_top() + egui::vec2(0.0, 5.0), egui::Align2::LEFT_TOP, label, egui::FontId::proportional(13.0), t.ink);
    painter.text(
        rect.left_top() + egui::vec2(0.0, 23.0),
        egui::Align2::LEFT_TOP,
        tl!("Continuous weight and optical axes"),
        egui::FontId::proportional(11.0),
        t.muted,
    );
    // The shared square switch (INV-01, `toggle_*` tokens), right-aligned in the row.
    let track =
        egui::Rect::from_min_size(rect.right_center() - egui::vec2(crate::toggle::TRACK.x, crate::toggle::TRACK.y / 2.0), crate::toggle::TRACK);
    crate::toggle::paint_track(ui, &response, track, *value, &t);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *value, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand);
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
        filter_choice(ui, tl!("Script"), tl!("Any script"), &mut self.script, scripts);
        ui.add_space(10.0);
        let languages = self.index.iter().flat_map(|idx| idx.languages()).map(|lang| (lang.id.clone(), lang.name.clone()));
        filter_choice(ui, tl!("Language"), tl!("Any language"), &mut self.language, languages);
        ui.add_space(10.0);
        let sources: BTreeSet<_> = self.families.iter().map(|family| family.source.clone()).collect();
        filter_choice(ui, tl!("Source"), tl!("All sources"), &mut self.source, sources.into_iter().map(|s| (s.clone(), s)));
    }

    pub(super) fn filter_panel(&mut self, ui: &mut Ui, settings: &FontSettings) {
        ui.set_width(FILTER_PANEL_WIDTH);
        ui.spacing_mut().item_spacing.y = 0.0;
        let t = Tokens::get(ui.ctx());
        egui::Frame::new().inner_margin(egui::Margin::symmetric(FILTER_PANEL_INSET, 11)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(21.0);
                ui.label(RichText::new(tl!("Filters")).size(14.0).strong().color(t.ink));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let reset =
                        ui.add(egui::Link::new(RichText::new(tl!("Reset")).size(12.0).color(t.accent_ink))).accessible_name(tl!("Reset filters"));
                    if reset.clicked() {
                        self.reset_filters();
                    }
                });
            });
        });
        filter_rule(ui, t);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(FILTER_PANEL_INSET, 14)).show(ui, |ui| {
            let heading = ui.label(RichText::new(tl!("Search fonts")).size(FILTER_LABEL_SIZE).color(t.muted));
            ui.add_space(4.0);
            ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(ui.available_width()).hint_text(tl!("Search fonts")))
                .labelled_by(heading.id);
            ui.add_space(10.0);
            self.filter_choices(ui);
            ui.add_space(10.0);
            filter_rule(ui, t);
            ui.add_space(6.0);
            variable_switch(ui, &mut self.variable_only);
            ui.add_space(6.0);
            filter_rule(ui, t);
            ui.add_space(9.0);
            ui.label(RichText::new(tl!("Sort by")).size(FILTER_LABEL_SIZE).color(t.muted));
            ui.add_space(5.0);
            font_sort_row(ui, &mut self.sort);
        });
        filter_rule(ui, t);
        let needle = self.query.trim().to_lowercase();
        let matching = self.families.iter().filter(|family| self.matches(family, settings, &needle)).count();
        egui::Frame::new().inner_margin(egui::Margin::symmetric(FILTER_PANEL_INSET, 9)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let count = crate::i18n::tn(matching as u64, "{n} matching font", "{n} matching fonts");
                ui.label(RichText::new(count).size(FILTER_LABEL_SIZE).color(t.muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::sized_button(ui, tl!("Done"), tl!("Done"), Kind::Consent, egui::vec2(67.0, 28.0)).clicked() {
                        ui.close();
                    }
                });
            });
        });
    }
}
