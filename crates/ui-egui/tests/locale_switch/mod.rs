//! Shared harness for switching the UI language with a mixed, command-recording catalog.
use artcraft_launcher_ui_egui::settings::ViewMode;

use super::locale_fixture::{self, Fixture, LocaleHarness, Sent};

pub fn harness_language(view: ViewMode, theme: egui::Theme, manage: bool, language: &str) -> (LocaleHarness, Sent) {
    let fixture = Fixture { manage, rich: true, ..Default::default() };
    locale_fixture::harness(view, theme, language, fixture, Vec::new())
}
