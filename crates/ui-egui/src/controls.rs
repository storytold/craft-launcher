//! Shared vocabulary for the desktop controls and the web catalog.
//! Only the desktop build installs the Craft UI host.
use egui::{Response, WidgetText};

#[cfg(not(target_arch = "wasm32"))]
mod desktop;
#[cfg(not(target_arch = "wasm32"))]
pub use desktop::{Action, Caption, Picker};

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Action, Caption, Picker};

pub trait Controls {
    fn text_link(&mut self, text: impl Into<WidgetText>) -> Response;
    fn caption(&mut self, text: impl Into<WidgetText>) -> Response;
    fn action(&mut self, text: impl Into<WidgetText>) -> Response;
    fn choice(&mut self, selected: bool, text: impl Into<WidgetText>) -> Response;
    fn choose<V: PartialEq>(&mut self, current: &mut V, value: V, text: impl Into<WidgetText>) -> Response;
    fn menu_rule(&mut self, spacing: f32);
    fn rule(&mut self) -> Response;
    fn web_link(&mut self, text: impl Into<WidgetText>, url: impl Into<String>) -> Response;
}
