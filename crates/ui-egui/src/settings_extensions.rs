//! Settings > Extensions: the rows of Jeremy's design (05/12) and the card beside them.
//!
//! Invariants: the launcher only lists extensions from craft.ing and links to their project
//! pages. It does not install, update, load or track one. So every control here is drawn off and
//! disabled, with a help line that says so, until a feature exists behind it. Nothing on this page
//! is saved. Do not enable a control before the thing it switches works.

use egui::Ui;

use crate::app::LauncherUi;
use crate::settings_dialog::{context_card, note, setting_row};
use crate::settings_general::{rows_card, switch_row};
use crate::theme::Tokens;
use crate::widgets::{self, Kind};

impl LauncherUi {
    pub(crate) fn settings_extensions(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        rows_card(ui, |ui| {
            ui.add_enabled_ui(false, |ui| {
                let help = tl!("Coming later. The launcher does not install or update extensions yet.");
                switch_row(ui, &mut false, tl!("Update extensions automatically"), help);
                let help = tl!("Coming later. The launcher does not load plugins from a folder yet.");
                setting_row(ui, tl!("Extra plugin folder"), help, |ui, _| {
                    widgets::button(ui, tl!("Browse…"), Kind::Secondary, 0.0);
                });
            });
        });
        ui.add_space(24.0);
        ui.label(widgets::heading(tl!("Safety"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
        ui.add_space(10.0);
        rows_card(ui, |ui| {
            ui.add_enabled_ui(false, |ui| {
                let help = tl!("Coming later, once review and signing are in place.");
                switch_row(ui, &mut false, tl!("Extensions from other makers"), help);
            });
        });
        ui.add_space(14.0);
    }

    /// The card beside Extensions: what the launcher does with extensions today, and the way to
    /// the Extensions page and to craft.ing.
    pub(crate) fn settings_extensions_card(&mut self, ui: &mut Ui) {
        context_card(ui, tl!("Extensions"), 0.0, |ui| {
            note(ui, tl!("The launcher lists extensions from craft.ing. It does not install or track them yet."));
            ui.add_space(10.0);
            if widgets::button(ui, tl!("Open Extensions"), Kind::Secondary, ui.available_width()).clicked() {
                self.nightly.active = false;
                self.dialog = None;
                self.set_page(crate::Page::Extensions);
            }
            ui.add_space(6.0);
            if ui.link("craft.ing ↗").clicked() {
                widgets::open_external_link(ui.ctx(), "https://craft.ing");
            }
        });
    }
}
