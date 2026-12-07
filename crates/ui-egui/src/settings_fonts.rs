//! Settings > Fonts: the font store's download consent, previews, where a new font goes and the
//! preview server as one card of rows, the font sources in a card of their own (`font_sources.rs`),
//! and the "Shared fonts" card beside them (Jeremy's design, 05/12). Desktop only: the web build
//! has no font store.
//!
//! Invariants: every setting here belongs to the font store all Craft apps share, so it is read
//! from the store and never kept by the launcher.

use egui::Ui;

use crate::app::{Host, LauncherUi};
use crate::i18n::{fmt, tn};
use crate::settings_dialog::{context_card, note};
use crate::settings_general::{fact, folder, rows_card, switch_row};
use crate::settings_storage::StorageFolder;
use crate::widgets::{self, Kind, human_bytes};

impl LauncherUi {
    pub(crate) fn settings_fonts(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        let mut failure = None;
        rows_card(ui, |ui| {
            let mut allowed = self.fonts.downloads_allowed(now);
            let help = tl!("Fonts download from their sources only when you install one. Every Craft app shares this setting.");
            if switch_row(ui, &mut allowed, tl!("Allow font downloads"), help).changed()
                && let Err(e) = self.fonts.set_downloads_allowed(allowed)
            {
                failure = Some(fmt(tl!("Couldn't change the font download setting: {e}"), &[("e", &e)]));
            }
            self.fonts.previews_switch_row(ui);
            // Only where a font can be copied into the system's font folder at all.
            if let Some(mut only) = self.fonts.craft_apps_only(now) {
                let help = tl!(
                    "Off: installing also copies fonts to your system's fonts folder, for all apps. Fonts already installed keep their own setting."
                );
                if switch_row(ui, &mut only, tl!("Keep fonts in Craft apps only"), help).changed()
                    && let Err(e) = self.fonts.set_craft_apps_only(only)
                {
                    failure = Some(fmt(tl!("Couldn't change where new fonts go: {e}"), &[("e", &e)]));
                }
            }
            self.fonts.preview_server_row(ui);
        });
        ui.add_space(24.0);
        self.fonts.sources_ui(ui);
        ui.add_space(14.0);
        if let Some(text) = failure {
            self.toast_from_ui(text, true);
        }
    }

    /// The card beside Fonts: how many families the shared store holds, the store's folder, and a
    /// button that opens it.
    pub(crate) fn settings_fonts_card(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let now = ui.input(|i| i.time);
        let store = self.fonts.store_summary(now);
        let mut failure = None;
        context_card(ui, tl!("Shared fonts"), 0.0, |ui| {
            let families = |n: usize| tn(n as u64, "{n} family", "{n} families");
            fact(ui, tl!("Installed"), &format!("{} · {}", families(store.families), human_bytes(store.bytes)));
            ui.separator();
            let Some(path) = &store.folder else {
                note(ui, tl!("This computer has no shared font folder."));
                return;
            };
            folder(ui, tl!("Shared folder"), path);
            ui.add_space(4.0);
            note(ui, tl!("Every Craft app reads its fonts from this folder."));
            ui.add_space(10.0);
            if widgets::button(ui, tl!("Open fonts folder"), Kind::Secondary, ui.available_width()).clicked()
                && let Err(e) = host.open_storage_folder(StorageFolder::Fonts, None)
            {
                failure = Some(e);
            }
        });
        if let Some(e) = failure {
            self.toast_from_ui(fmt(tl!("Couldn't open the folder: {e}"), &[("e", &e)]), true);
        }
    }
}
