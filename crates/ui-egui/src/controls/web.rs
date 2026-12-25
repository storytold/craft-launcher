//! The web catalog shares its views with desktop. It has no native Craft host,
//! so preserve the browser's existing widgets and URL handling here.
use super::Controls;
pub use egui::{Button as Action, ComboBox as Picker, Label as Caption};
use egui::{Response, Ui, WidgetText};
impl Controls for Ui {
    fn text_link(&mut self, text: impl Into<WidgetText>) -> Response {
        self.link(text)
    }
    fn caption(&mut self, text: impl Into<WidgetText>) -> Response {
        self.label(text)
    }
    fn action(&mut self, text: impl Into<WidgetText>) -> Response {
        self.button(text.into())
    }
    fn choice(&mut self, selected: bool, text: impl Into<WidgetText>) -> Response {
        self.selectable_label(selected, text.into())
    }
    fn choose<V: PartialEq>(&mut self, current: &mut V, value: V, text: impl Into<WidgetText>) -> Response {
        self.selectable_value(current, value, text.into())
    }
    fn web_link(&mut self, text: impl Into<WidgetText>, url: impl Into<String>) -> Response {
        self.hyperlink_to(text, url.into())
    }
    fn menu_rule(&mut self, spacing: f32) {
        self.add(egui::Separator::default().horizontal().spacing(spacing));
    }
    fn rule(&mut self) -> Response {
        self.separator()
    }
}
