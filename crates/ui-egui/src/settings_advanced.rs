//! Settings > Advanced: Nightly builds, the proxy in use, Reset, and the "Diagnostics" card beside
//! them (Jeremy's design, 05/12).
//!
//! Invariants:
//! - Nightly consent goes through `open_nightly_consent` and `UiAction::NightlyConsent` only. The
//!   switch keeps its name, because the consent dialog returns keyboard focus to it.
//! - The proxy row is read-only: the launcher has no proxy setting of its own (`native::proxy`).
//! - Reset needs a second click, changes settings only through [`reset_settings`], and never
//!   touches an installed app, a custom icon or a file of the person's.
//! - "Copy diagnostics" copies no folder path, because a path holds the account name and the
//!   text is pasted into public issues.

use egui::Ui;

use crate::app::{Host, LauncherUi, UiAction};
use crate::i18n::fmt;
use crate::settings::Settings;
use crate::settings_dialog::{context_card, note, setting_row};
use crate::settings_general::{fact, rows_card, switch_row};
use crate::theme::Tokens;
use crate::widgets::{self, Kind};
use crate::{RuntimeFolder, nightly};

/// The settings after Reset: every default, except the one choice that stands for something outside
/// the settings file. Nightly consent stays, so installed Nightly copies stay in view and turning
/// it off still goes through its own action.
fn reset_settings(current: &Settings) -> Settings {
    Settings { nightly_enabled: current.nightly_enabled, ..Settings::default() }
}

impl LauncherUi {
    pub(crate) fn settings_advanced(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        self.settings_nightly(ui, &t);
        ui.add_space(24.0);
        ui.label(widgets::heading(tl!("Network"), 15.0, t.ink));
        ui.add_space(10.0);
        rows_card(ui, |ui| {
            let help = tl!("Uses the proxy environment variables, then the system proxy. Automatic configuration is not supported.");
            setting_row(ui, tl!("Proxy"), help, |ui, _| {
                ui.label(tl!("System"));
            });
        });
        ui.add_space(24.0);
        ui.label(widgets::heading(tl!("Reset"), 15.0, t.ink));
        ui.add_space(10.0);
        rows_card(ui, |ui| self.reset_row(ui, host));
        ui.add_space(14.0);
    }

    /// Independent nightly discovery; the ordinary beta/RC filter stays in Updates.
    fn settings_nightly(&mut self, ui: &mut Ui, t: &Tokens) {
        rows_card(ui, |ui| {
            ui.add_space(12.0);
            ui.label(widgets::heading(tl!("Nightly builds"), 15.0, t.ink));
            ui.add_space(6.0);
            // Moved here from the Nightly page header, which is now a toolbar only (04/12).
            nightly::nightly_intro(ui, t);
            ui.add_space(6.0);
            let mut enabled = self.settings.nightly_enabled;
            // Where builds can't be verified yet, nothing is offered to download; a choice
            // already on can still be turned off.
            let available = self.nightly.available();
            let help = tl!("Separate installs, settings and data. Turning this off keeps installed copies and their data.");
            let response = ui
                .add_enabled_ui(available || enabled, |ui| switch_row(ui, &mut enabled, tl!("Discover nightly builds (Developer Builds page)"), help))
                .inner;
            if !available {
                note(ui, tl!("Developer builds aren't available on this platform yet."));
                ui.add_space(10.0);
            }
            if response.changed() {
                if enabled {
                    self.open_nightly_consent(response.id);
                } else {
                    self.act(UiAction::NightlyConsent(false));
                }
            }
        });
    }

    /// Reset, then "Reset everything?" with Cancel and Reset: the first click only asks.
    fn reset_row(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let asking_id = egui::Id::unique("settings-reset-asking");
        let asking = ui.data(|d| d.get_temp::<bool>(asking_id)).unwrap_or(false);
        let mut next = asking;
        let mut reset = false;
        let help = if asking {
            tl!("This cannot be undone.")
        } else {
            tl!("Puts every setting back to its default and clears the download cache. Installed apps and your files stay.")
        };
        setting_row(ui, tl!("Reset the launcher"), help, |ui, _| {
            if !asking {
                next = widgets::button(ui, tl!("Reset…"), Kind::Secondary, 0.0).clicked();
                return;
            }
            // Right to left: Reset is at the edge, Cancel before it.
            if widgets::button(ui, tl!("Reset"), Kind::Primary, 0.0).clicked() {
                reset = true;
                next = false;
            }
            let cancel = widgets::button(ui, tl!("Cancel"), Kind::Secondary, 0.0);
            if ui.data(|d| d.get_temp::<bool>(asking_id.with("focus"))).unwrap_or(false) {
                // The button that was clicked is gone, so keyboard focus goes to the safe answer.
                cancel.request_focus();
            }
            if cancel.clicked() {
                next = false;
            }
        });
        ui.data_mut(|d| {
            d.insert_temp(asking_id.with("focus"), next && !asking);
            d.insert_temp(asking_id, next);
        });
        if !reset {
            return;
        }
        self.settings = reset_settings(&self.settings);
        match host.clear_download_cache() {
            Ok(()) => self.toast_from_ui(tl!("Settings were reset."), false),
            Err(e) => self.toast_from_ui(fmt(tl!("Settings were reset. The download cache was not cleared: {e}"), &[("e", &e)]), true),
        }
    }

    /// The card beside Advanced: what to quote in a report, a button that copies it, and the
    /// config and logs folders where the host has them.
    pub(crate) fn settings_advanced_card(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let version = env!("CARGO_PKG_VERSION");
        let platform = self.platform.map_or_else(|| tl!("Unknown").to_owned(), |p| p.label());
        let nightly_on = self.settings.nightly_enabled;
        let has_folders = host.runtime().is_some();
        let mut failure = None;
        let mut copied = false;
        context_card(ui, tl!("Diagnostics"), 0.0, |ui| {
            fact(ui, tl!("Launcher"), version);
            fact(ui, tl!("Platform"), &platform);
            fact(ui, tl!("Nightly builds"), if nightly_on { tl!("On") } else { tl!("Off") });
            ui.separator();
            if has_folders {
                note(ui, tl!("Before you reset, copy the settings file from the config folder."));
                ui.add_space(10.0);
            }
            if widgets::button(ui, tl!("Copy diagnostics"), Kind::Secondary, ui.available_width()).clicked() {
                // Not translated: this text is read by whoever answers the report.
                let nightly = if nightly_on { "on" } else { "off" };
                let language = &self.settings.language;
                ui.ctx().copy_text(format!("ArtCraft Launcher {version}\nPlatform: {platform}\nNightly builds: {nightly}\nLanguage: {language}\n"));
                copied = true;
            }
            if !has_folders {
                return;
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let width = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).floor();
                for (label, which) in [(tl!("Open config"), RuntimeFolder::Config), (tl!("Open logs"), RuntimeFolder::Logs)] {
                    if widgets::button(ui, label, Kind::Secondary, width).clicked()
                        && let Err(e) = host.open_runtime_folder(which)
                    {
                        failure = Some(e);
                    }
                }
            });
        });
        if copied {
            self.toast_from_ui(tl!("Diagnostics copied."), false);
        }
        if let Some(e) = failure {
            self.toast_from_ui(fmt(tl!("Couldn't open the folder: {e}"), &[("e", &e)]), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reset must not quietly turn off the choice that stands for something outside the settings
    /// file, and must put an ordinary setting back.
    #[test]
    fn reset_keeps_nightly_consent_only() {
        let defaults = Settings::default();
        let changed =
            Settings { nightly_enabled: !defaults.nightly_enabled, hide_community_apps: !defaults.hide_community_apps, ..Settings::default() };
        let after = reset_settings(&changed);
        assert_eq!(after.nightly_enabled, changed.nightly_enabled);
        assert_eq!(after.hide_community_apps, defaults.hide_community_apps);
    }
}
