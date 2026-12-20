//! The Filters popover every catalogue page shares (Fonts and Extensions), so the pages look and
//! behave the same: one button, one frame, one set of rows. A page supplies only its labels,
//! choices and state; a new kind of row goes here, not into one page.
//!
//! A panel is [`header`], then [`section`] holding the rows ([`label`], [`search`], [`choice`], [`switch`],
//! [`segments`], with [`rule`] between groups), then [`footer`]. [`button`] draws the toolbar
//! button and opens the panel under it. Colours come only from [`Tokens`]; every switch, choice
//! and segment exposes its visible label.

use egui::{AtomExt, RichText, Ui};

use crate::theme::Tokens;
use crate::widgets::{self, Kind};

const WIDTH: f32 = 324.0;
const INSET: i8 = 18;
const LABEL_SIZE: f32 = 11.0;
const CHOICE_HEIGHT: f32 = 260.0;
/// The gap between the toolbar button and the panel.
const GAP: f32 = 8.0;

/// The toolbar's Filters button, which opens the panel drawn by `add_contents`. With `active`
/// filters set, the button shows their number and takes the accent outline.
pub(crate) fn button(ui: &mut Ui, active: usize, add_contents: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    let label = if active == 0 { tl!("Filters").to_owned() } else { format!("{} · {active}", tl!("Filters")) };
    let filters = widgets::button(ui, &label, Kind::Secondary, widgets::button_width(ui, &label, 90.0));
    let frame = egui::Frame::new().fill(t.sunken).stroke(egui::Stroke::new(1.0, t.line_strong)).corner_radius(2.0);
    widgets::filter_popover(&filters, Some((frame, GAP)), add_contents);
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
    let heading = label(ui, caption);
    ui.add_space(4.0);
    let id = ui.scope_id().with(("filter-panel-search", caption));
    search_field(ui, id, caption, text).labelled_by(heading.id)
}

fn search_field(ui: &mut Ui, id: egui::Id, caption: &str, text: &mut String) -> egui::Response {
    let t = Tokens::get(ui.ctx());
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
    ui.add(edit)
}

/// A captioned dropdown over `choices` (key, shown name); `any` is the entry that clears it.
/// The field takes the accent border while a choice is set.
pub(crate) fn choice(ui: &mut Ui, caption: &str, any: &str, value: &mut String, choices: impl IntoIterator<Item = (String, String)>) {
    choice_impl(ui, caption, any, value, choices, false);
}

/// In the native Fonts panel, type a prefix in place to scroll the complete list.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn searchable_choice(ui: &mut Ui, caption: &str, any: &str, value: &mut String, choices: impl IntoIterator<Item = (String, String)>) {
    choice_impl(ui, caption, any, value, choices, true);
}

#[derive(Clone, Default)]
struct ChoiceSearch {
    text: String,
    cursor: usize,
    catalog: u64,
    missing: bool,
    focus_next: bool,
    pass: u64,
}

/// Primary labels take priority over native names and codes, so "ru" lands on
/// the first Ru… entry in the alphabetic list, even when another row has code ru.
fn prefix_row(choices: &[(String, String)], text: &str) -> Option<usize> {
    let prefix = text.trim().to_lowercase();
    if prefix.is_empty() {
        return Some(0);
    }
    let mut alternate = None;
    let mut code = None;
    for (index, (key, name)) in choices.iter().enumerate() {
        let row = index + 1; // Row zero clears the filter.
        if name.to_lowercase().starts_with(&prefix) {
            return Some(row);
        }
        if alternate.is_none() && name.split_once(" · ").is_some_and(|(_, other)| other.to_lowercase().starts_with(&prefix)) {
            alternate = Some(row);
        }
        if code.is_none() && (key.eq_ignore_ascii_case(&prefix) || key.split('_').next().is_some_and(|s| s.eq_ignore_ascii_case(&prefix))) {
            code = Some(row);
        }
    }
    alternate.or(code)
}

fn catalog_hash(choices: &[(String, String)]) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    choices.hash(&mut hash);
    hash.finish()
}

fn edit_choice(ui: &mut Ui, popup: egui::Id, heading: egui::Id, any: &str, value: &mut String, choices: &[(String, String)]) {
    let id = popup.with("edit");
    let pass = ui.ctx().cumulative_pass_nr();
    let previous = ui.data(|d| d.get_temp::<ChoiceSearch>(id)).filter(|state| state.pass + 1 >= pass);
    let opening = previous.is_none();
    let mut state = previous.unwrap_or_default();
    state.pass = pass;
    // The opening pointer click can take focus back during the popup's sizing pass.
    if opening || state.focus_next {
        ui.memory_mut(|m| m.request_focus(id));
        state.focus_next = ui.is_sizing_pass() || ui.input(|i| i.pointer.any_click());
        if state.focus_next {
            ui.ctx().request_repaint();
        }
    }
    if opening {
        state.cursor = choices.iter().position(|(key, _)| key == value).map_or(0, |i| i + 1);
    }
    let key = |key| !opening && ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
    let down = key(egui::Key::ArrowDown);
    let up = key(egui::Key::ArrowUp);
    let enter = key(egui::Key::Enter);
    let edit = search_field(ui, id, any, &mut state.text).labelled_by(heading);
    // The index can finish loading or be replaced while the user is typing.
    let catalog = catalog_hash(choices);
    let refresh = edit.changed() || (!state.text.is_empty() && catalog != state.catalog);
    state.catalog = catalog;
    if refresh {
        let hit = prefix_row(choices, &state.text);
        state.missing = hit.is_none();
        if let Some(row) = hit {
            state.cursor = row;
        }
    } else if down || up {
        state.missing = false;
        state.cursor = if down { state.cursor + 1 } else { state.cursor.saturating_sub(1) };
    }
    state.cursor = state.cursor.min(choices.len());
    // Keep the field editable when the user clicks to move the caret.
    let close = if edit.hovered() { egui::PopupCloseBehavior::IgnoreClicks } else { egui::PopupCloseBehavior::CloseOnClickOutside };
    // Virtual rows cannot expand the popup to fit labels that are currently off screen.
    let width = edit.rect.width().max(416.0).min(ui.ctx().content_rect().width());
    let mut restore = enter || ui.input(|i| i.key_pressed(egui::Key::Escape));
    egui::Popup::menu(&edit)
        .id(popup)
        .width(width)
        .max_height_from_constrain(true)
        .open_memory(None)
        .close_behavior(close)
        .style(ui.style().as_ref().clone())
        .show(|ui| {
            widgets::track_filter_dropdown(ui);
            ui.set_min_width(ui.available_width());
            // Wheel scrolling can leave the keyboard cursor outside the rendered rows.
            if enter && !state.missing {
                *value = state.cursor.checked_sub(1).and_then(|i| choices.get(i)).map(|(key, _)| key.clone()).unwrap_or_default();
                ui.close();
            }
            if state.missing {
                let status = ui.weak(crate::i18n::fmt(tl!("Results: {count}"), &[("count", "0")]));
                ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
            let height = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y);
            let viewport = CHOICE_HEIGHT;
            let mut scroll = egui::ScrollArea::vertical().max_height(viewport);
            if opening || (refresh && !state.missing) || up || down {
                let stride = height + ui.spacing().item_spacing.y;
                let bottom = (choices.len() as f32 * stride + height - viewport).max(0.0);
                scroll = scroll.vertical_scroll_offset((state.cursor as f32 * stride).min(bottom));
            }
            scroll.show_rows(ui, height, choices.len() + 1, |ui, rows| {
                for i in rows {
                    let (key, name) = if i == 0 {
                        ("", any)
                    } else {
                        let (key, name) = &choices[i - 1];
                        (key.as_str(), name.as_str())
                    };
                    let mut row = ui.add_sized(
                        [ui.available_width(), height],
                        egui::Button::selectable(key == value, name.atom_grow(true).atom_align(egui::Align2::LEFT_CENTER)).truncate(),
                    );
                    if i == state.cursor && !state.missing && edit.has_focus() {
                        // Keep the caret in the editor while exposing the highlighted option to AccessKit.
                        ui.ctx().accesskit_node_builder(edit.id, |node| node.set_active_descendant(row.id.accesskit_id()));
                        row = row.highlight();
                    }
                    if row.clicked() {
                        restore = !row.clicked_by(egui::PointerButton::Primary);
                        *value = key.to_owned();
                        ui.close();
                    }
                }
            });
        });
    if !egui::Popup::is_id_open(ui.ctx(), popup) {
        edit.surrender_focus();
        if restore {
            ui.data_mut(|d| d.insert_temp(heading.with("restore-focus"), true));
        }
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(id, state));
}

fn choice_impl(ui: &mut Ui, caption: &str, any: &str, value: &mut String, choices: impl IntoIterator<Item = (String, String)>, searchable: bool) {
    let t = Tokens::get(ui.ctx());
    let heading = label(ui, caption);
    ui.add_space(4.0);
    let mut choices: Vec<_> = choices.into_iter().collect();
    let anchor = heading.id.with("editable-choice");
    if searchable && let Some(popup) = ui.data(|d| d.get_temp::<egui::Id>(anchor)).filter(|id| egui::Popup::is_id_open(ui.ctx(), *id)) {
        choices.sort_by_cached_key(|(_, name)| name.split_once(" · ").map_or(name.as_str(), |(primary, _)| primary).to_lowercase());
        edit_choice(ui, popup, heading.id, any, value, &choices);
        return;
    }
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
                .height(CHOICE_HEIGHT)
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
                if searchable {
                    // Switch the trigger to a text field while this same popup is open.
                    let popup = ui.layer_id().id;
                    ui.data_mut(|d| d.insert_temp(anchor, popup));
                    ui.ctx().request_discard("edit the open filter in place");
                    return ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover());
                }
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
    if searchable && ui.data_mut(|d| d.remove_temp::<bool>(heading.id.with("restore-focus"))).unwrap_or_default() {
        response.request_focus();
    }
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

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod choice_tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    fn languages() -> Vec<(String, String)> {
        [("be_Cyrl", "Belarusian"), ("ro_Latn", "Romanian"), ("ru_Cyrl", "Russian · Русский"), ("rue_Cyrl", "Rusyn")]
            .map(|(id, name)| (id.to_owned(), name.to_owned()))
            .to_vec()
    }

    #[test]
    fn choice_search_tracks_the_prefix_without_removing_rows() {
        let choices = languages();
        assert_eq!(prefix_row(&choices, "r"), Some(2));
        assert_eq!(prefix_row(&choices, "ru"), Some(3));
        assert_eq!(prefix_row(&choices, "rusy"), Some(4));
        for text in [" рус ", "Ru_cYrL", "rUss"] {
            assert_eq!(prefix_row(&choices, text), Some(3));
        }
        assert_eq!(prefix_row(&choices, "xyz"), None);
        let scripts = [("Cyrl".to_owned(), "Cyrillic · Кириллица".to_owned())];
        for text in ["кир", "CYRL", "cyr"] {
            assert_eq!(prefix_row(&scripts, text), Some(1));
        }
    }

    #[test]
    fn choice_search_scrolls_a_long_list_as_the_prefix_grows_and_shrinks() {
        let mut h = Harness::new_ui_state(
            |ui, value: &mut String| {
                let choices = ["Zulu", "Rundi", "Romanian", "Arabic"].into_iter().flat_map(|name| {
                    (0..40).map(move |n| {
                        let label = format!("{name} {n:02}");
                        (label.clone(), label)
                    })
                });
                searchable_choice(ui, "Language", "Any language", value, choices);
            },
            String::new(),
        );
        h.run_steps(3);
        h.get_by_value("Any language").click();
        h.run_steps(3);
        h.event(egui::Event::Text("r".into()));
        h.run_steps(3);
        let first = h.get_by_label("Romanian 00").rect();
        let sixth = h.get_by_label("Romanian 05").rect();
        assert!(sixth.top() > first.bottom());
        h.event(egui::Event::Text("u".into()));
        h.run_steps(3);
        h.get_by_label("Rundi 00");
        h.key_press(egui::Key::Backspace);
        h.run_steps(3);
        let row = h.get_by_label("Romanian 00").rect();
        h.event(egui::Event::PointerMoved(row.center()));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -480.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(30);
        assert!(h.query_by_label("Romanian 00").is_none());
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state(), "Romanian 00");
    }

    #[test]
    fn choice_search_rechecks_the_query_when_the_index_arrives() {
        let mut h = Harness::new_ui_state(
            |ui, (value, choices): &mut (String, Vec<(String, String)>)| {
                searchable_choice(ui, "Language", "Any language", value, choices.clone());
            },
            (String::new(), Vec::new()),
        );
        h.run_steps(3);
        h.get_by_value("Any language").click();
        h.run_steps(3);
        h.event(egui::Event::Text("rus".into()));
        h.run_steps(3);
        h.get_by_label("Results: 0");
        h.state_mut().1 = languages();
        h.run_steps(3);
        assert!(h.query_by_label("Results: 0").is_none());
        assert!(h.get_by_label("Russian · Русский").accesskit_node().is_focused());
        h.get_by_label("Rusyn").click_accesskit();
        h.run_steps(3);
        assert_eq!(h.state().0, "rue_Cyrl");
        assert!(h.get_by_value("Rusyn").accesskit_node().is_focused());
    }

    #[test]
    fn choice_search_takes_input_on_open_and_commits_only_on_selection() {
        let mut h =
            Harness::new_ui_state(|ui, value: &mut String| searchable_choice(ui, "Language", "Any language", value, languages()), String::new());
        h.set_size(egui::vec2(800.0, 600.0));
        h.run_steps(3);
        let trigger = h.get_by_value("Any language").rect();
        h.get_by_value("Any language").click();
        h.run_steps(3);
        h.event(egui::Event::Text("r".into()));
        h.run_steps(2);
        h.event(egui::Event::Text("u".into()));
        h.run_steps(3);
        let input = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Language").rect();
        assert!(trigger.contains(input.center()), "the search replaces the trigger in place");
        h.get_by_label("Rusyn");
        h.get_by_label("Belarusian");
        assert!(h.state().is_empty());
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(2);
        assert!(h.get_by_label("Rusyn").accesskit_node().is_focused());
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state(), "rue_Cyrl");
        assert!(h.get_by_value("Rusyn").accesskit_node().is_focused());
        h.get_by_value("Rusyn").click();
        h.run_steps(3);
        h.event(egui::Event::Text("xyz".into()));
        h.run_steps(3);
        h.get_by_label("Results: 0");
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert_eq!(h.state(), "rue_Cyrl");
        assert!(h.get_by_value("Rusyn").accesskit_node().is_focused());
        h.get_by_value("Rusyn").click();
        h.run_steps(3);
        h.get_by_label("Any language").click();
        h.run_steps(3);
        assert!(h.state().is_empty());
    }
}
