//! Toolbar controls every catalogue page shares (Apps, Nightly, Fonts, Extensions): the tabs, the
//! view button, the dropdown, the count, the text button, the refresh button, Update all, the
//! card order's lock and a plain icon button. A page supplies only labels, choices and state; a
//! new toolbar control goes here, not into one page.
//!
//! The icon squares are drawn by `buttons::square`; this file gives each its name and state.
//!
//! Invariants: every control is [`h`] tall; every colour comes from [`Tokens`]; nothing here owns
//! state, the caller passes the value in; every control exposes its visible label or its tip.

use crate::controls::Controls as _;
use egui::{Ui, vec2};

use crate::buttons::{Mark, Tone};
use crate::theme::Tokens;

/// The height of every toolbar control, at the density of `ui`.
pub(crate) fn h(ui: &Ui) -> f32 {
    crate::density::sized(ui, 36.0)
}

/// A page's tabs: joined cells, [`h`] tall and as wide as their labels, the chosen one underlined.
/// Returns whether the choice changed.
pub(crate) fn tabs<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, crate::widgets::Cell<'_>)]) -> bool {
    let sizes = vec![vec2(0.0, h(ui)); options.len()];
    crate::widgets::cells_with_focus(ui, value, options, 0.0, false, &sizes)
}

/// The most room [`tabs`] takes, whichever tab is chosen. The chosen one's label is bold, so the
/// row's own width changes with the choice.
pub(crate) fn tabs_width<T>(ui: &Ui, options: &[(T, crate::widgets::Cell<'_>)]) -> f32 {
    options.iter().map(|(_, cell)| crate::widgets::chosen_cell_width(ui, cell)).sum()
}

/// The View button: a square holding `glyph`, the icon of the view shown now. Its accessible
/// name is "View" with `current` as its value; the hover text names `current` and `next`, the
/// view a click moves to. The caller changes the view on a click.
pub(crate) fn view_button(ui: &mut Ui, glyph: &str, current: &str, next: &str) -> egui::Response {
    let response = crate::buttons::square(ui, Mark::Named(glyph), Tone::Raised, false);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tl!("View"));
        info.current_text_value = Some(current.to_string());
        info
    });
    response.on_hover_text(format!("{current} → {next}"))
}

/// Makes the dropdowns drawn in `ui` toolbar controls: the sunken fill, the same hairline as the
/// tabs beside them (egui's own widget border is the strong line, which read as bold there:
/// Jeremy, 05/12) and [`h`] tall. Call it inside a `ui.scope`.
pub(crate) fn dropdown_style(ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.weak_bg_fill = t.sunken;
    widgets.inactive.bg_fill = t.sunken;
    (widgets.inactive.bg_stroke, widgets.hovered.bg_stroke, widgets.open.bg_stroke) = (t.hairline(), t.hairline(), t.hairline());
    ui.spacing_mut().interact_size.y = h(ui);
}

/// What a combo box's button holds beside its caption: the padding on both sides, the chevron
/// and the gap before it. Read from the spacing in use, which the density setting changes.
fn dropdown_chrome(ui: &Ui) -> f32 {
    let spacing = ui.spacing();
    2.0 * spacing.button_padding.x + spacing.icon_spacing + spacing.icon_width
}

/// The width of a dropdown's button that shows any of `labels` whole: the longest one, laid out
/// as the combo box lays out its caption (13 pt), and room for the chevron and the padding
/// ([`dropdown_chrome`]). Without it a combo box has egui's own 100 points and cuts a longer choice.
pub(crate) fn dropdown_width<'a>(ui: &Ui, labels: impl IntoIterator<Item = &'a str>) -> f32 {
    let longest = labels
        .into_iter()
        .map(|label| {
            egui::WidgetText::from(egui::RichText::new(label).size(13.0))
                .into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    longest + dropdown_chrome(ui)
}

/// The widest a toolbar dropdown's button gets. A choice can be text from outside the launcher
/// (a category of a font index the person added), with no limit on its length.
const DROPDOWN_MAX_W: f32 = 240.0;

/// The widest a dropdown's list gets, before the window's own width limits it.
const DROPDOWN_LIST_MAX_W: f32 = 360.0;

/// A toolbar dropdown over text `choices`. With nothing chosen (`value` empty) it shows
/// `placeholder`, which is also its accessible name; `any` is the list entry that clears it.
/// Its button is as wide as its longest choice, so choosing one does not change its width, up to
/// [`DROPDOWN_MAX_W`] and the room left in its row: a longer choice is cut with an ellipsis and
/// shown whole under the pointer. `after` is the room the row keeps for what is drawn after the
/// dropdown (the count: [`count_width`]), which the dropdown leaves free. The list shows every
/// choice whole, on more lines where one is wider than the list may be, and keeps the choice the
/// keyboard is on in view.
pub(crate) fn dropdown<'a>(
    ui: &mut Ui,
    salt: &str,
    placeholder: &str,
    any: &str,
    value: &mut String,
    choices: impl IntoIterator<Item = &'a str>,
    after: f32,
) -> egui::Response {
    let choices: Vec<&str> = choices.into_iter().collect();
    let whole = dropdown_width(ui, choices.iter().copied().chain([placeholder, any]));
    let width = whole.min(DROPDOWN_MAX_W).min((ui.available_width() - after).max(0.0));
    // The button is laid out in this much room and no more: the choice shown is cut to it.
    ui.allocate_ui(vec2(width, h(ui)), |ui| {
        dropdown_style(ui);
        let shown = if value.is_empty() { placeholder } else { value.as_str() }.to_owned();
        // A row is its text and the button padding, where the button has its text and the chevron.
        let row = whole - dropdown_chrome(ui) + 2.0 * ui.spacing().button_padding.x;
        let list = row.min(DROPDOWN_LIST_MAX_W).min(ui.ctx().content_rect().width() - 32.0);
        egui::ComboBox::from_id_salt(salt)
            .selected_text(egui::RichText::new(shown).size(13.0))
            .width(width)
            .truncate()
            .show_ui(ui, |ui| {
                crate::widgets::menu_rows(ui);
                // As wide as the longest row where that fits, so only a longer one wraps.
                ui.set_width(list.max(ui.available_width()));
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                dropdown_choice(ui, value, "", any);
                for choice in choices {
                    dropdown_choice(ui, value, choice, choice);
                }
            })
            .response
            .accessible_name(placeholder)
    })
    .inner
}

/// One row of a dropdown's list. The list scrolls once its choices wrap onto more lines, so the
/// row the keyboard moves to is brought into view.
fn dropdown_choice(ui: &mut Ui, value: &mut String, choice: &str, label: &str) {
    // A long family category can wrap across multiple lines in this menu.
    let response = ui.selectable_value(value, choice.to_owned(), label);
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
}

/// The type a [`count`] is set in.
fn count_text(text: &str) -> egui::RichText {
    egui::RichText::new(text).small()
}

/// How many things the page lists, in the toolbar's small muted type.
pub(crate) fn count(ui: &mut Ui, text: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    ui.caption(count_text(text).color(t.muted))
}

/// The room a [`count`] of `text` takes in a toolbar row, with the gap before it. A control drawn
/// before the count in the same row leaves this much free ([`dropdown`]).
pub(crate) fn count_width(ui: &Ui, text: &str) -> f32 {
    let galley = egui::WidgetText::from(count_text(text)).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Body);
    galley.size().x + ui.spacing().item_spacing.x
}

/// A toolbar button with a text label, in the toolbar's hairline.
pub(crate) fn text_button(ui: &mut Ui, label: &str) -> egui::Response {
    let size = vec2(crate::widgets::button_width(ui, label, 0.0), h(ui));
    crate::widgets::sized_button(ui, label, label, crate::widgets::Kind::Toolbar, size)
}

/// A square icon control in the same hairline box as the refresh control, lit the same way on
/// hover. `glyph` is a name [`crate::icons::glyph`] knows; `tip` is its accessible name and hover text.
pub fn icon_button(ui: &mut Ui, glyph: &str, tip: &str) -> egui::Response {
    let resp = crate::buttons::square(ui, Mark::Named(glyph), Tone::Raised, false);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tip));
    resp.on_hover_text(tip)
}

/// The card order's lock, joined to Sort: a square filled like the Sort box, inverted while the
/// order is unlocked (Jeremy, 05/12: unlocked is the lit state), with a closed or an open padlock
/// so colour is not the only sign. `name` is its accessible name, selected while unlocked; `tip`
/// says what a click does.
pub fn lock_toggle(ui: &mut Ui, locked: bool, name: &str, tip: &str) -> egui::Response {
    use crate::widgets::Glyph;
    let (mark, tone) = if locked { (Glyph::Lock, Tone::Sunken) } else { (Glyph::LockOpen, Tone::Lit) };
    let resp = crate::buttons::square(ui, Mark::Drawn(mark), tone, false);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), !locked, name));
    resp.on_hover_text(tip)
}

/// The toolbar's Update all button, joined to the refresh control on its right. The Apps and
/// Nightly toolbars both draw it; each page starts its own updates on a click. `updates` is how
/// many apps it would update.
pub fn update_all_button(ui: &mut Ui, updates: usize) -> egui::Response {
    use crate::i18n::fmt;
    let count = updates.to_string();
    let label = if updates == 1 { tl!("Update 1 app").to_string() } else { fmt(tl!("Update all ({count})"), &[("count", &count)]) };
    // The button shows "Update all", so its accessible name starts with that caption.
    let name = fmt(tl!("Update all ({count})"), &[("count", &count)]);
    let size = vec2(104.0 + crate::widgets::JOINED_OVERLAP, h(ui));
    crate::widgets::sized_button(ui, tl!("Update all"), &name, crate::widgets::Kind::ToolbarUpdate, size).on_hover_text(label)
}

/// The refresh control: a 36 px square in a hairline box. While `busy` it shows a spinner and
/// ignores clicks.
pub fn refresh_button(ui: &mut Ui, tip: &str, busy: bool) -> egui::Response {
    let resp = crate::buttons::square(ui, Mark::Named("refresh-cw"), Tone::Raised, busy);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !busy && ui.is_enabled(), tip));
    resp.on_hover_text(tip)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dropdown's button holds its longest choice whole: wider than egui's own 100 points for a
    /// long one, and the same whichever choice is listed first.
    #[test]
    fn a_dropdown_is_as_wide_as_its_longest_choice() {
        egui::__run_test_ui(|ui| {
            let (short, long) = ("All", "Handwriting and display faces");
            let wide = dropdown_width(ui, [short, long]);
            assert!(wide > 100.0 && wide > dropdown_width(ui, [short]), "{wide}");
            assert_eq!(wide, dropdown_width(ui, [long, short]));
            assert_eq!(dropdown_width(ui, [long]), wide, "the longest choice alone sets the width");
        });
    }

    /// In the launcher's own spacing the button has room for its longest choice: it is no narrower
    /// than egui draws that caption with no limit on its width, so the caption is not cut.
    #[test]
    fn a_dropdown_has_room_for_its_longest_choice_in_the_launchers_spacing() {
        egui::__run_test_ui(|ui| {
            ui.spacing_mut().button_padding.x = 12.0;
            ui.spacing_mut().icon_spacing = 10.0;
            let long = "Handwriting and display faces";
            let unlimited = egui::ComboBox::from_id_salt("unlimited")
                .selected_text(egui::RichText::new(long).size(13.0))
                .width(0.0)
                .wrap_mode(egui::TextWrapMode::Extend)
                .show_ui(ui, |_| {})
                .response
                .rect
                .width();
            let ours = dropdown_width(ui, [long]);
            assert!(ours >= unlimited, "{ours} is narrower than the caption needs ({unlimited})");
        });
    }

    /// The count drawn after a dropdown keeps its room: beside a choice that would take the whole
    /// row, the count is still inside the row and clear of the dropdown.
    #[test]
    fn a_dropdown_leaves_the_count_its_room() {
        egui::__run_test_ui(|ui| {
            let (long, text) = ("Calligraphy and decorative display faces", "1449 of 1450 fonts");
            let row = egui::Rect::from_min_size(ui.cursor().min, vec2(320.0, h(ui)));
            let mut group = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::right_to_left(egui::Align::Center)));
            let after = count_width(&group, text);
            let closed = dropdown(&mut group, "kind", "All categories", "All categories", &mut String::new(), [long, "Serif"], after);
            let counted = count(&mut group, text);
            assert!(row.contains_rect(counted.rect), "the count {:?} is outside its row {row:?}", counted.rect);
            assert!(counted.rect.right() <= closed.rect.left(), "the count {:?} is under the dropdown {:?}", counted.rect, closed.rect);
        });
    }

    /// Choices that wrap make the list taller than it may be, so it scrolls. The choice the
    /// keyboard moves to stays in the list's own layer: it is not cut off under the list's end.
    #[test]
    fn the_choice_the_keyboard_is_on_stays_in_view() {
        use egui_kittest::kittest::Queryable as _;
        let wrapping: Vec<String> =
            ["Brush", "Chalk", "Engraved", "Stencil"].iter().map(|kind| format!("{kind} {}", "and display faces ".repeat(8))).collect();
        let mut value = String::new();
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(1280.0, 800.0)).build_ui(|ui| {
            let choices = wrapping.iter().map(String::as_str).chain(["Serif"]);
            dropdown(ui, "kind", "All categories", "All categories", &mut value, choices, 0.0);
        });
        harness.run();
        harness.get_by_role(egui::accesskit::Role::ComboBox).focus();
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        let list = harness.ctx.layer_id_at(harness.get_by_label_contains("Brush").rect().center()).expect("the open list");
        let mut serif = None;
        for _ in 0..12 {
            harness.key_press(egui::Key::ArrowDown);
            harness.run();
            let row = harness.get_by_label("Serif");
            if row.is_focused() {
                serif = Some(row.rect());
                break;
            }
        }
        let serif = serif.expect("the arrow keys reach the last choice");
        for point in [serif.center_top() + vec2(0.0, 1.0), serif.center_bottom() - vec2(0.0, 1.0)] {
            assert_eq!(harness.ctx.layer_id_at(point), Some(list), "{serif:?} is outside the list at {point:?}");
        }
    }

    /// A choice can be far longer than the window is wide (a font index names its categories).
    /// The closed dropdown stays inside its toolbar group with that choice not chosen, where it
    /// would otherwise take the choice's whole width.
    #[test]
    fn a_dropdown_with_a_very_long_choice_stays_inside_its_row() {
        egui::__run_test_ui(|ui| {
            let long = "Handwriting and display faces ".repeat(12);
            assert!(dropdown_width(ui, [long.as_str()]) > 720.0, "wider than the smallest window");
            let row = egui::Rect::from_min_size(ui.cursor().min, vec2(320.0, h(ui)));
            let mut group = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::right_to_left(egui::Align::Center)));
            let mut value = String::new();
            let closed = dropdown(&mut group, "kind", "All categories", "All categories", &mut value, [long.as_str(), "Serif"], 0.0);
            assert!(row.contains_rect(closed.rect), "{:?} in {row:?}", closed.rect);
            assert!(closed.rect.width() > dropdown_width(&group, ["All categories"]), "still wider than its caption");
            // With the long choice chosen it is no wider.
            let mut group = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::right_to_left(egui::Align::Center)));
            let chosen = dropdown(&mut group, "chosen", "All categories", "All categories", &mut long.clone(), [long.as_str(), "Serif"], 0.0);
            assert!(row.contains_rect(chosen.rect) && chosen.rect.width() <= closed.rect.width(), "{:?}", chosen.rect);
        });
    }
}
