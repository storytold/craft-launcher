//! The Filters popover every catalogue page shares (Fonts and Extensions), so the pages look and
//! behave the same: one button, one frame, one set of rows. A page supplies only its labels,
//! choices and state; a new kind of row goes here, not into one page.
//!
//! A panel is [`header`], then [`section`] holding the rows ([`label`], [`search`], [`choice`], [`switch`],
//! [`segments`], with [`rule`] between groups), then [`footer`]. [`button`] draws the toolbar
//! button and opens the panel under it. Colours come only from [`Tokens`]; every switch, choice
//! and segment exposes its visible label.

use egui::{RichText, Ui};

use crate::theme::Tokens;
use crate::widgets::{self, Kind};

const WIDTH: f32 = 324.0;
const INSET: i8 = 18;
const LABEL_SIZE: f32 = 11.0;
/// The gap between the toolbar button and the panel.
const GAP: f32 = 8.0;

/// The toolbar's Filters button, which opens the panel drawn by `add_contents`. With `active`
/// filters set, the button shows their number and takes the accent outline.
pub(crate) fn button(ui: &mut Ui, id_salt: &'static str, active: usize, add_contents: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    let label = if active == 0 { tl!("Filters").to_owned() } else { format!("{} · {active}", tl!("Filters")) };
    let filters = widgets::button(ui, &label, Kind::Secondary, widgets::button_width(ui, &label, 90.0));
    let frame = egui::Frame::new().fill(t.sunken).stroke(egui::Stroke::new(1.0, t.line_strong)).corner_radius(2.0);
    // The anchor can move when filtering removes content above the toolbar.
    let id = ui.make_persistent_id(("filter-popover", id_salt));
    widgets::filter_popover(&filters, id, Some((frame, GAP)), add_contents);
    if active > 0 {
        ui.painter().rect_stroke(filters.rect, 0.0, egui::Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
    }
}

/// The panel's title row and the rule under it. Call it first: it sets the panel's width.
/// Returns whether Reset was pressed.
pub(crate) fn header(ui: &mut Ui) -> bool {
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing.y = 0.0;
    let t = Tokens::get(ui.ctx());
    let mut reset = false;
    egui::Frame::new().inner_margin(egui::Margin::symmetric(INSET, 11)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(21.0);
            ui.label(RichText::new(tl!("Filters")).size(14.0).strong().color(t.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                reset = ui
                    .add(egui::Link::new(RichText::new(tl!("Reset")).size(12.0).color(t.accent_ink)))
                    .accessible_name(tl!("Reset filters"))
                    .clicked();
            });
        });
    });
    crate::boxes::rule(ui);
    reset
}

/// The inset block that holds the panel's rows.
pub(crate) fn section(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(INSET, 14)).show(ui, add_contents);
}

/// A row's small muted caption.
pub(crate) fn label(ui: &mut Ui, text: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    ui.label(RichText::new(text).size(LABEL_SIZE).color(t.muted))
}

/// A captioned text field, `caption` also its hint while it is empty. It is drawn as [`choice`]
/// draws its field, so the two read as one set: the same fill, height and one-pixel edge, which
/// takes the accent colour while there is text and the focus colour while it has the focus.
pub(crate) fn search(ui: &mut Ui, caption: &str, text: &mut String) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let heading = label(ui, caption);
    ui.add_space(4.0);
    let id = ui.scope_id().with(("filter-panel-search", caption));
    let border = if ui.memory(|memory| memory.has_focus(id)) {
        t.focus
    } else if !text.is_empty() {
        t.accent
    } else {
        t.line
    };
    // The field's whole look is this frame: the theme's own text field frame hardly shows on the panel.
    let frame = egui::Frame::new().fill(t.table_header).stroke(egui::Stroke::new(1.0, border)).inner_margin(egui::Margin::symmetric(11, 5));
    let edit = egui::TextEdit::singleline(text)
        .id(id)
        .frame(frame)
        .font(egui::FontId::proportional(12.0))
        .text_color(t.ink)
        .hint_text(RichText::new(caption).size(12.0).color(t.muted))
        .min_size(egui::vec2(0.0, crate::density::table_control_h(ui)))
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(ui.available_width());
    ui.add(edit).labelled_by(heading.id)
}

/// A captioned dropdown over `choices` (key, shown name); `any` is the entry that clears it.
/// The field takes the accent border while a choice is set.
pub(crate) fn choice(ui: &mut Ui, caption: &str, any: &str, value: &mut String, choices: impl IntoIterator<Item = (String, String)>) {
    let t = Tokens::get(ui.ctx());
    let heading = label(ui, caption);
    ui.add_space(4.0);
    let choices: Vec<_> = choices.into_iter().collect();
    let selected = choices.iter().find(|(key, _)| key == value).map_or(any, |(_, name)| name).to_owned();
    let popup_style = ui.style().as_ref().clone().into();
    let field_background = ui.painter().add(egui::Shape::Noop);
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size.y = crate::density::table_control_h(ui);
            ui.spacing_mut().button_padding = egui::vec2(11.0, 5.0);
            let visuals = &mut ui.visuals_mut().widgets;
            for state in [&mut visuals.inactive, &mut visuals.hovered, &mut visuals.active, &mut visuals.open] {
                state.weak_bg_fill = egui::Color32::TRANSPARENT;
                state.bg_stroke = egui::Stroke::NONE;
                state.expansion = 0.0;
            }
            let color = if value.is_empty() { t.muted } else { t.ink };
            let combo = egui::ComboBox::from_id_salt(caption)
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

/// A row that is one switch: its `title`, a `help` line under it, and the shared square switch
/// (INV-01, `toggle_*` tokens) at the right.
// The web build has no Fonts page, the only caller so far.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn switch(ui: &mut Ui, title: &str, help: &str, value: &mut bool) {
    let t = Tokens::get(ui.ctx());
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let painter = ui.painter();
    painter.text(rect.left_top() + egui::vec2(0.0, 5.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(13.0), t.ink);
    painter.text(rect.left_top() + egui::vec2(0.0, 23.0), egui::Align2::LEFT_TOP, help, egui::FontId::proportional(11.0), t.muted);
    let track =
        egui::Rect::from_min_size(rect.right_center() - egui::vec2(crate::toggle::TRACK.x, crate::toggle::TRACK.y / 2.0), crate::toggle::TRACK);
    crate::toggle::paint_track(ui, &response, track, *value, &t);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *value, title));
    response.on_hover_cursor(egui::CursorIcon::PointingHand);
}

/// One row of equal cells, exactly one chosen (a sort order, a publisher): the chosen cell is
/// filled and underlined in the accent colour.
pub(crate) fn segments<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, choices: &[(T, &str)]) {
    let tokens = Tokens::get(ui.ctx());
    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 29.0), egui::Sense::hover());
    let width = row.width() / choices.len().max(1) as f32;
    // Two rows in one panel differ by their first label, so their cells keep separate ids.
    let salt = choices.first().map_or("", |(_, label)| label);
    let painter = ui.painter();
    for (index, (choice, label)) in choices.iter().copied().enumerate() {
        let rect = egui::Rect::from_min_size(row.min + egui::vec2(index as f32 * width, 0.0), egui::vec2(width, row.height()));
        let response = ui.interact(rect, ui.scope_id().with(("filter-segments", salt, index)), egui::Sense::click());
        if response.clicked() {
            *value = choice;
            ui.ctx().request_repaint();
        }
        let selected = *value == choice;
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

/// The panel's last row, under a rule: `count` (how many listings match) and Done, which closes
/// the panel.
pub(crate) fn footer(ui: &mut Ui, count: &str) {
    let t = Tokens::get(ui.ctx());
    crate::boxes::rule(ui);
    egui::Frame::new().inner_margin(egui::Margin::symmetric(INSET, 9)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(count).size(LABEL_SIZE).color(t.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::sized_button(ui, tl!("Done"), tl!("Done"), Kind::Consent, egui::vec2(67.0, 28.0)).clicked() {
                    ui.close();
                }
            });
        });
    });
}
