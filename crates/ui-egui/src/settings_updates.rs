//! Settings > Updates: how often to check, what happens with an update, the release channel and
//! the launcher's own version, with a "What's new" card beside them (Jeremy's design, 05/12).
//!
//! Invariants: every value is written live to `settings`; nothing here keeps state of its own.
//! The card beside the page shows only what the launcher's published releases say. It is left
//! out when the running version's release is not known, so nothing is invented.

use artcraft_launcher_core::catalog::{LAUNCHER, LAUNCHER_ID};
use artcraft_launcher_core::protocol::Command;
use egui::{RichText, Ui};

use crate::app::LauncherUi;
use crate::i18n::fmt;
use crate::settings::CheckEvery;
use crate::settings_dialog::{CONTROL_W, context_card, section_heading, setting_row};
use crate::settings_general::{rows_card, switch_row};
use crate::theme::Tokens;
use crate::widgets::{self, Cell, Kind};

impl LauncherUi {
    /// Update scheduling and opt-ins. Enabling automatic updates while the backend manages apps
    /// runs a pass over pending updates at once. Rows a host cannot act on are left out.
    pub(crate) fn settings_updates(&mut self, ui: &mut Ui) {
        self.request_versions(LAUNCHER_ID);
        rows_card(ui, |ui| {
            let mut every = self.settings.check_every;
            setting_row(ui, tl!("Check for updates"), tl!("How often the launcher looks for new versions."), |ui, label| {
                crate::settings_dialog::picker(ui, "every", every.label(), CONTROL_W, label, |ui| {
                    for e in CheckEvery::ALL {
                        ui.selectable_value(&mut every, e, e.label());
                    }
                });
            });
            self.settings.check_every = every;
            if self.caps.manage_apps
                && switch_row(
                    ui,
                    &mut self.settings.auto_update,
                    tl!("Install updates automatically"),
                    tl!("Downloads and installs app updates in the background."),
                )
                .changed()
                && self.settings.auto_update
            {
                self.trigger_auto_updates();
            }
            switch_row(
                ui,
                &mut self.settings.notify,
                tl!("Notify me when an update is ready"),
                tl!("Shows a notification when an installed app has an update."),
            );
            // Linux always batches (`Settings::updates_batched`), so there is nothing to choose.
            if self.caps.manage_apps && !cfg!(target_os = "linux") {
                switch_row(
                    ui,
                    &mut self.settings.batch_updates,
                    tl!("Ask for permission once"),
                    tl!("One prompt covers every app when you update them all."),
                );
                if !self.settings.keep_shared_installs.is_empty() {
                    let names: Vec<String> = self
                        .settings
                        .keep_shared_installs
                        .iter()
                        .map(|id| self.entry(id).map_or_else(|| id.clone(), |e| e.app.name.to_string()))
                        .collect();
                    crate::settings_dialog::note(
                        ui,
                        &fmt(tl!("These apps update for everyone without asking: {apps}"), &[("apps", &names.join(", "))]),
                    );
                    if widgets::button(ui, tl!("Ask again how to update apps installed for everyone"), Kind::Secondary, 0.0).clicked() {
                        self.settings.keep_shared_installs.clear();
                    }
                }
                let mut at_once = self.settings.simultaneous_downloads.min(4);
                let no_limit = tl!("No limit").to_string();
                setting_row(
                    ui,
                    tl!("Simultaneous downloads"),
                    tl!("Downloads running together share your connection, so each one is slower."),
                    |ui, label| {
                        let shown = if at_once == 0 { no_limit.clone() } else { at_once.to_string() };
                        crate::settings_dialog::picker(ui, "at_once", shown, CONTROL_W, label, |ui| {
                            for n in 1..=4 {
                                ui.selectable_value(&mut at_once, n, n.to_string());
                            }
                            ui.selectable_value(&mut at_once, 0, no_limit.clone());
                        });
                    },
                );
                self.settings.simultaneous_downloads = at_once;
            }
        });

        section_heading(ui, tl!("Release channel"), "");
        rows_card(ui, |ui| {
            // The setting covers updates as well as new installs, so the row does not say "new installs".
            let helper = tl!("Beta gets features early and can replace your stable installation. Each app can override this.");
            setting_row(ui, tl!("Default channel"), helper, |ui, _| {
                let (stable, beta) = (tl!("Stable"), tl!("Beta"));
                let options = [(false, Cell { label: stable, tip: stable, count: None }), (true, Cell { label: beta, tip: beta, count: None })];
                widgets::cells_filled(ui, &mut self.settings.prereleases, &options, &[crate::settings_dialog::choice(ui, 2); 2]);
            });
        });

        section_heading(ui, tl!("Launcher"), "");
        rows_card(ui, |ui| {
            let name = format!("ArtCraft Launcher {}", env!("CARGO_PKG_VERSION"));
            let status = self.launcher_check_status();
            setting_row(ui, &name, &status, |ui, _| {
                let busy = self.checking;
                if ui.add_enabled_ui(!busy, |ui| widgets::button(ui, tl!("Check now"), Kind::Secondary, 0.0)).inner.clicked() {
                    self.act_command(Command::CheckForUpdates { force: true });
                }
            });
            if self.caps.manage_apps {
                setting_row(ui, tl!("Launcher version"), tl!("Stay on the newest version, or keep one you choose."), |ui, label| {
                    self.version_combo(ui, LAUNCHER_ID, &LAUNCHER, CONTROL_W, label);
                    self.version_lock(ui, LAUNCHER_ID);
                });
            }
        });
        self.launcher_version_notes(ui);
    }

    /// The line under the launcher's name: whether it is up to date and when that was last checked.
    fn launcher_check_status(&self) -> String {
        if self.checking {
            return tl!("Checking for updates…").to_string();
        }
        if let Some(update) = &self.launcher_update {
            return fmt(tl!("Version {version} is available"), &[("version", &update.version_label())]);
        }
        match self.settings.last_check {
            Some(at) => {
                let ago = crate::views::ago_text(at, self.backend.now());
                fmt(tl!("Up to date · checked {ago}"), &[("ago", &ago)])
            }
            None => tl!("Not checked yet").to_string(),
        }
    }

    /// The card beside Updates: the running version's release, with its date and notes. Returns
    /// `false`, drawing nothing, until that release is known.
    pub(crate) fn settings_whats_new_card(&mut self, ui: &mut Ui) -> bool {
        let running = artcraft_launcher_core::version::parse(env!("CARGO_PKG_VERSION"));
        let Some(release) = self
            .version_lists
            .get(LAUNCHER_ID)
            .and_then(|list| list.as_ref().ok())
            .and_then(|releases| releases.iter().find(|r| r.version.is_some() && r.version == running))
            .cloned()
        else {
            return false;
        };
        let title = fmt(tl!("What's new in {version}"), &[("version", env!("CARGO_PKG_VERSION"))]);
        context_card(ui, &title, 0.0, |ui| {
            let t = Tokens::get(ui.ctx());
            let channel = if release.prerelease { tl!("Beta") } else { tl!("Stable") };
            let released = match release.published_at {
                Some(at) => format!("{} · {channel}", fmt(tl!("Released {date}"), &[("date", &crate::views::date_text(at))])),
                None => channel.to_string(),
            };
            ui.label(RichText::new(released).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
            if !release.notes.trim().is_empty() {
                ui.add_space(12.0);
                egui::ScrollArea::vertical().id_salt("whats-new-notes").max_height(260.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    crate::notes::show_scaled(ui, &release.notes, 0.9);
                });
            }
            ui.add_space(14.0);
            if widgets::button(ui, tl!("Full release notes"), Kind::Secondary, ui.available_width()).clicked() {
                widgets::open_external_link(ui.ctx(), &release.html_url);
            }
        });
        true
    }
}
