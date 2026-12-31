//! Fit Craft UI controls into the existing rows, menus and dialogs.
//! Keep each row's font metrics, wrapping policy, tab order and response IDs.
use craft_ui::buttons::{ActiveLook, Button, ToggleButton};
use craft_ui::contract::{Bind, Props, Show};
use craft_ui::display::{Divider, Elide, Text};
use craft_ui::fonts::FontRef;
use craft_ui::primitives::DocRun;
use egui::{Color32, Response, TextStyle, TextWrapMode, Ui, Vec2, Widget, WidgetText};

use super::Controls;

impl Controls for Ui {
    fn text_link(&mut self, text: impl Into<WidgetText>) -> Response {
        match text.into() {
            WidgetText::Text(text) => craft_ui::buttons::Link::new(text.to_string()).show(self).response,
            // Formatted text keeps its size and colour, as `web_link` does.
            formatted => self.link(formatted),
        }
    }
    fn caption(&mut self, text: impl Into<WidgetText>) -> Response {
        self.add(Caption::new(text))
    }

    fn action(&mut self, text: impl Into<WidgetText>) -> Response {
        self.add(Action::new(text))
    }

    fn choice(&mut self, selected: bool, text: impl Into<WidgetText>) -> Response {
        self.add(Action::selectable(selected, text))
    }

    fn choose<V: PartialEq>(&mut self, current: &mut V, value: V, text: impl Into<WidgetText>) -> Response {
        // A host popup owns keyboard focus. Its selectable rows accept
        // Enter from that focus and dismiss even without a pointer click.
        let response = self.selectable_value(current, value, text.into());
        if response.clicked() {
            self.close();
        }
        response
    }

    fn web_link(&mut self, text: impl Into<WidgetText>, url: impl Into<String>) -> Response {
        match text.into() {
            WidgetText::Text(text) => craft_ui::buttons::Link::new(text.to_string()).url(url.into()).show(self).response,
            formatted => self.hyperlink_to(formatted, url.into()),
        }
    }
    fn menu_rule(&mut self, spacing: f32) {
        let width = if self.is_sizing_pass() { 0.0 } else { self.available_width() };
        let (id, rect) = self.allocate_space(egui::vec2(width, spacing));
        Divider::horizontal().id(id).show_at(self, rect);
    }
    fn rule(&mut self) -> Response {
        let horizontal = self.layout().is_horizontal();
        let room = if self.is_sizing_pass() { Vec2::ZERO } else { self.available_size_before_wrap() };
        let (divider, size) =
            if horizontal { (Divider::vertical(), egui::vec2(6., room.y)) } else { (Divider::horizontal(), egui::vec2(room.x, 6.)) };
        let (id, rect) = self.allocate_space(size);
        divider.id(id).show_at(self, rect)
    }
}

/// Resolve existing typography roles, including font overrides and coloured
/// document runs, without flattening data and prose to the same face.
pub struct Caption {
    text: WidgetText,
    wrap: Option<TextWrapMode>,
    selectable: Option<bool>,
}
impl Caption {
    pub fn new(text: impl Into<WidgetText>) -> Self {
        Self { text: text.into(), wrap: None, selectable: None }
    }
    pub fn truncate(mut self) -> Self {
        self.wrap = Some(TextWrapMode::Truncate);
        self
    }
    pub fn wrap(mut self) -> Self {
        self.wrap = Some(TextWrapMode::Wrap);
        self
    }
    pub fn selectable(mut self, selectable: bool) -> Self {
        self.selectable = Some(selectable);
        self
    }
}
impl Widget for Caption {
    fn ui(self, ui: &mut Ui) -> Response {
        let mode = self.wrap.unwrap_or_else(|| ui.wrap_mode());
        let selectable = self.selectable.unwrap_or(ui.style().interaction.selectable_labels);
        // The host shares a selection across adjacent labels. Craft SelectableText
        // owns a separate selection per control. Keep preformatted wordmarks and
        // bylines in their original layout too, avoiding a second layout per row.
        if selectable || matches!(self.text, WidgetText::LayoutJob(_) | WidgetText::Galley(_)) {
            return ui.add(egui::Label::new(self.text).wrap_mode(mode).selectable(selectable));
        }
        display_caption(ui, self.text, mode)
    }
}

fn display_caption(ui: &mut Ui, text: WidgetText, mode: TextWrapMode) -> Response {
    let galley = text.into_galley(ui, Some(mode), ui.available_width(), TextStyle::Body);
    // Document spans cannot retain all of a galley's spacing. Keep
    // spaced samples in one label with the original accessible value.
    if galley.job.sections.iter().any(|s| s.leading_space != 0.0 || s.format.extra_letter_spacing != 0.0) {
        let response = ui.add(egui::Label::new(galley.clone()).selectable(false));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.clear_label();
            node.set_value(galley.text().to_owned());
        });
        return response;
    }
    let runs: Vec<_> = galley
        .job
        .sections
        .iter()
        .map(|section| {
            let f = &section.format;
            let face = match &f.font_id.family {
                egui::FontFamily::Monospace => FontRef::monospace(),
                egui::FontFamily::Proportional => FontRef::proportional(),
                egui::FontFamily::Name(name) => FontRef::named(name),
            };
            let ink = if f.color == Color32::PLACEHOLDER { ui.visuals().text_color() } else { f.color };
            let mut span = DocRun::new(&galley.job.text[section.byte_range.start.0..section.byte_range.end.0], face, f.font_id.size, ink.into());
            span.italic = f.italics;
            span.underline = !f.underline.is_empty();
            span.strikethrough = !f.strikethrough.is_empty();
            span
        })
        .collect();
    let (id, rect) = ui.allocate_space(galley.size());
    let rect = ui.layout().align_size_within_rect(galley.size(), rect);
    let how = if mode == TextWrapMode::Truncate { Elide::End } else { Elide::Off };
    let response = Text::spans(&runs).id(id).elide(how).show_at(ui, rect);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        // Preserve intentional line breaks in the accessible value.
        node.clear_label();
        node.set_value(galley.text().to_owned());
    });
    response
}

pub struct Action {
    minimum: Vec2,
    label: WidgetText,
    selected: Option<bool>,
    frame: bool,
}

impl Action {
    pub fn new(label: impl Into<WidgetText>) -> Self {
        Self { minimum: Vec2::ZERO, label: label.into(), selected: None, frame: true }
    }
    pub fn selectable(selected: bool, label: impl Into<WidgetText>) -> Self {
        Self { selected: Some(selected), ..Self::new(label) }
    }

    pub fn min_size(mut self, size: Vec2) -> Self {
        self.minimum = size;
        self
    }
    pub fn frame(mut self, frame: bool) -> Self {
        self.frame = frame;
        self
    }
}

impl Widget for Action {
    fn ui(self, ui: &mut Ui) -> Response {
        // Plain labels use the theme's normal face. A rich label already has
        // a layout, so let Craft handle the button and paint that layout once.
        // A disabled action always takes the Craft disabled face, whatever
        // colour its label asked for.
        let plain = matches!(&self.label, WidgetText::Text(_));
        let formatted = ui.is_enabled() && !plain;
        let label = self.label.text().to_owned();
        let face = TextStyle::Button;
        let pad = ui.spacing().button_padding;
        let text = self.label.into_galley(ui, Some(TextWrapMode::Extend), f32::INFINITY, face);
        let mut size = text.size() + 2. * pad;
        size.y = size.y.max(ui.spacing().interact_size.y);
        if ui.wrap_mode() == TextWrapMode::Truncate {
            size.x = size.x.min(ui.available_width());
        }
        let (id, rect) = ui.allocate_space(size.max(self.minimum));
        let menu = egui::containers::menu::is_in_menu(ui);
        // The popup owns keyboard focus, including focus moved to a
        // menu item and activated during the same input pass.
        let menu_key = menu
            && ui.is_enabled()
            && ui.memory(|m| m.has_focus(id))
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) || i.consume_key(egui::Modifiers::NONE, egui::Key::Space));
        let (mut response, activated) = if let Some(selected) = self.selected {
            let mut button = ToggleButton::new(label, Bind::given(selected)).active_look(ActiveLook::Solid).id(id);
            if formatted || menu {
                // The toggle face centres its label. A menu row keeps the
                // launcher's inset instead, like the plain rows beside it.
                button = button.painted("");
            }
            let result = button.show_at(ui, rect);
            if formatted || menu {
                let x = if menu { rect.left() + pad.x } else { rect.center().x - text.size().x * 0.5 };
                let start = egui::pos2(x, rect.center().y - text.size().y * 0.5);
                let ink = ui.style().interact_selectable(&result.edit.response, selected).fg_stroke.color;
                let painter = ui.painter().with_clip_rect(rect);
                if selected && plain {
                    // A plain label is laid out in the theme's text colour, which is dark in
                    // a light theme. The selected row's solid fill needs the selection's own.
                    painter.galley_with_override_text_color(start, text, ink);
                } else {
                    painter.galley(start, text, ink);
                }
            }
            (result.edit.response, menu_key || result.clicks > 0)
        } else {
            let mut button = Button::new(label).tight().id(id);
            if menu {
                // Menu rows take the entire hit area, but their text follows
                // the launcher's inset and the row's font and warning colour.
                button = button.variant(craft_theme::Variant::GHOST).painted("");
            } else if !self.frame {
                button = button.variant(craft_theme::Variant::GHOST);
            }
            if formatted && !menu {
                button = button.painted("");
            }
            let result = button.show_at(ui, rect);
            if menu || formatted {
                let x = if menu { rect.left() + pad.x } else { rect.center().x - text.size().x * 0.5 };
                let start = egui::pos2(x, rect.center().y - text.size().y * 0.5);
                ui.painter().with_clip_rect(rect).galley(start, text, ui.style().interact(&result.response).text_color());
            }
            let activated = menu_key || result.clicked();
            (result.response, activated)
        };
        // The host menu stack uses non-pointer clicks to restore focus.
        if response.enabled() && activated && !response.clicked() {
            response.flags.insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
        }
        response
    }
}

// The Craft focus service clears the host direction and can take the arrow
// press before the popup runs. Restore only this open menu's navigation from
// the original events. The host handles row order, disabled items and wrapping.
fn restore_picker_navigation(ui: &Ui, anchor: egui::Id, list: egui::Id) {
    use egui::{Event, FocusDirection, Key};
    let direction = ui.input(|i| {
        i.raw.events.iter().rev().find_map(|event| {
            let Event::Key { key, pressed: true, modifiers, .. } = event else { return None };
            match key {
                Key::ArrowDown if !modifiers.any() => Some(FocusDirection::Down),
                Key::ArrowUp if !modifiers.any() => Some(FocusDirection::Up),
                Key::Tab if !modifiers.any() => Some(FocusDirection::Next),
                Key::Tab if modifiers.shift_only() => Some(FocusDirection::Previous),
                _ => None,
            }
        })
    });
    if let Some(direction) = direction {
        let focused = ui.memory(|m| m.focused());
        if focused.is_none_or(|id| id == anchor || ui.ctx().widget_rect_last_pass(id).is_some_and(|w| w.layer_id.id == list)) {
            ui.memory_mut(|m| m.move_focus(direction));
        }
    }
}

/// The picker face belongs to Craft. The popup shares the host's menu stack so
/// Escape closes the list before the underlying dialog.
pub struct Picker {
    widget_key: egui::IdSalt,
    value: WidgetText,
    height: Option<f32>,
    width: Option<f32>,
}

impl Picker {
    pub fn from_id_salt(widget_key: impl egui::AsIdSalt) -> Self {
        Self { widget_key: egui::IdSalt::new(widget_key), value: WidgetText::default(), width: None, height: None }
    }
    pub fn selected_text(mut self, value: impl Into<WidgetText>) -> Self {
        self.value = value.into();
        self
    }
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
    pub fn show_ui<R>(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<Option<R>> {
        let id = ui.make_persistent_id(self.widget_key);
        let list = id.with("popup");
        let value = self.value.text().to_owned();
        let text = self.value.into_galley(ui, Some(TextWrapMode::Extend), f32::INFINITY, TextStyle::Button);
        let natural = text.size().x + ui.spacing().icon_width + ui.spacing().icon_spacing + 2. * ui.spacing().button_padding.x;
        let width = self.width.unwrap_or(ui.spacing().combo_width).max(natural);
        let size = egui::vec2(width, ui.spacing().interact_size.y);
        if craft_ui::runtime::measure::active(ui.ctx()) || !ui.is_visible() {
            return egui::InnerResponse { inner: None, response: ui.allocate_response(size, egui::Sense::hover()) };
        }
        let was_open = egui::Popup::is_id_open(ui.ctx(), list);
        if was_open {
            restore_picker_navigation(ui, id, list);
        }
        let (_, rect) = ui.allocate_space(size);
        let button = Button::new(value.clone())
            .id(id)
            .frame(craft_ui::buttons::ButtonFrame::Dropdown)
            .align(craft_ui::primitives::HAlign::Start)
            .trailing_icon(craft_ui::controls::disclosure::DisclosureGlyph::dropdown_of(craft_ui::controls::disclosure::DropdownArrow::Triangle))
            .popup(craft_ui::contract::PopupKind::Listbox)
            .expanded(was_open)
            .show_at(ui, rect);
        let activated = button.clicked() || button.response.clicked();
        let response = button.response;
        let height = self.height.unwrap_or(ui.spacing().combo_height);
        let inner = egui::Popup::menu(&response)
            .open_memory(activated.then_some(egui::SetOpenCommand::Toggle))
            .id(list)
            .width(rect.width())
            .max_height_from_constrain(true)
            .style(egui::style::StyleModifier::default())
            .show(|ui| {
                ui.set_min_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                        contents(ui)
                    })
                    .inner
            })
            .map(|outer| outer.inner);
        let open = egui::Popup::is_id_open(ui.ctx(), list);
        if was_open && !open && !ui.input(|i| i.pointer.any_click()) {
            // A keyboard close removes the focused row. Let the next key
            // reopen the picker or move on from it in the normal tab order.
            response.request_focus();
        }
        if open {
            ui.ctx().accesskit_node_builder(list, |node| node.set_role(egui::accesskit::Role::ListBox));
        }
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_role(egui::accesskit::Role::ComboBox);
            // The row supplies the label. The selected entry is only the current value.
            node.clear_label();
            node.set_value(value);
            node.set_expanded(open);
        });
        egui::InnerResponse { response, inner }
    }
}
