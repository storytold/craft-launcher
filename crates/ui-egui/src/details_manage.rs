//! The details card's Manage tab, and the installed-copy actions it shares with an app's "…" menu.
//!
//! The tab reads top to bottom as: what the copy is (Installation), what can be done with it
//! (Actions, house buttons of one width in a wrapping row), and, apart under a rule, Uninstall.
//! It used to print the "…" menu's rows as bare text buttons under a pin and a "…" button
//! (Jeremy, 05/12: "clean that up").
//!
//! Invariants:
//! - One list ([`LauncherUi::installed_actions`]) feeds both the tab and the menu, so they can't
//!   drift apart, and one function ([`LauncherUi::run_installed`]) does what each row asks.
//! - Uninstall is last, set apart, and marked by more than colour (its own place and the "…"
//!   that says it asks first).

use artcraft_launcher_core::PackageKind;
use artcraft_launcher_core::format_switch::FormatSwitch;
use artcraft_launcher_core::protocol::{Command, VersionTrack};
use artcraft_launcher_core::status::AppStatus;
use egui::{RichText, Ui};

use crate::app::{Dialog, LauncherUi};
use crate::details_wide::fact_row;
use crate::i18n::t;
use crate::model::AppEntry;
use crate::settings::Filter;
use crate::theme::Tokens;
use crate::widgets::{self, Kind};

/// The width every Actions button has, so the row reads as a set.
const ACTION_W: f32 = 190.0;
const GAP: f32 = 10.0;

/// Something to do with an installed copy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum InstalledAction {
    IgnoreUpdates,
    LaunchOptions,
    Reveal,
    DesktopShortcut,
    Reinstall,
    /// Install the app in this other format, then remove the old copy (`Command::SwitchFormat`).
    SwitchFormat(PackageKind),
    Uninstall,
}

impl LauncherUi {
    /// What an installed copy of `entry` offers here, in menu order, each with its label.
    /// Uninstall is always last.
    pub(crate) fn installed_actions(&self, entry: &AppEntry, status: &AppStatus) -> Vec<(InstalledAction, &'static str)> {
        let ignore = if self.settings.updates_ignored(entry.app.id) { tl!("Stop ignoring updates") } else { tl!("Ignore updates") };
        let mut actions = vec![
            (InstalledAction::IgnoreUpdates, ignore),
            (InstalledAction::LaunchOptions, tl!("Launch options…")),
            (InstalledAction::Reveal, t(self.caps.reveal_label)),
        ];
        if self.caps.desktop_shortcuts {
            actions.push((InstalledAction::DesktopShortcut, tl!("Add desktop shortcut")));
        }
        if *status == AppStatus::UpToDate && entry.installs_here(self.platform) {
            actions.push((InstalledAction::Reinstall, tl!("Reinstall")));
        }
        if let Some(switch) = self.format_switch(entry) {
            let label = match switch.to {
                PackageKind::Flatpak => tl!("Switch to Flatpak…"),
                _ => tl!("Switch to AppImage…"),
            };
            actions.push((InstalledAction::SwitchFormat(switch.to), label));
        }
        actions.push((InstalledAction::Uninstall, tl!("Uninstall…")));
        actions
    }

    /// The switch to the preferred format (Settings > "Install new apps as") that `entry`'s
    /// installed copy can make now, as [`artcraft_launcher_core::format_switch::format_switch`]
    /// decides: none while a job runs on it, or while it follows other than the latest release.
    pub(crate) fn format_switch(&self, entry: &AppEntry) -> Option<FormatSwitch> {
        // A pinned version or the nightly track installs only its own release, which the backend
        // checks: the switch goes to the latest release, so it isn't offered there.
        let stable = self.settings.versions.get(entry.app.id).is_none_or(|track| *track == VersionTrack::Stable);
        if !self.caps.manage_apps || entry.job.is_some() || !stable {
            return None;
        }
        artcraft_launcher_core::format_switch::format_switch(
            entry.app,
            entry.installed.as_ref()?,
            entry.release()?,
            self.platform?,
            &self.settings.preferred_kinds,
        )
    }

    pub(crate) fn run_installed(&mut self, action: InstalledAction, id: &str) {
        match action {
            InstalledAction::IgnoreUpdates => self.toggle_ignore_updates(id),
            InstalledAction::LaunchOptions => {
                let flags = self.settings.launch_flags.get(id).cloned().unwrap_or_default();
                self.dialog = Some(Dialog::LaunchFlags { app: id.to_string(), flags });
            }
            InstalledAction::Reveal => self.act_command(Command::Reveal { app: id.to_string() }),
            InstalledAction::DesktopShortcut => self.act_command(Command::CreateDesktopShortcut { app: id.to_string() }),
            InstalledAction::Reinstall => self.install_app(id),
            InstalledAction::SwitchFormat(to) => self.dialog = Some(Dialog::SwitchFormat { app: id.to_string(), to }),
            InstalledAction::Uninstall => self.dialog = Some(Dialog::ConfirmUninstall(id.to_string())),
        }
    }

    /// Hides `id`, or shows it again, keeping the Hidden filter sane when the hidden set empties.
    /// Hiding also clears a pin, so a hidden app can't float back into the main list.
    pub(crate) fn toggle_hidden(&mut self, id: &str) {
        if self.settings.hidden.contains(id) {
            self.settings.hidden.remove(id);
            if self.settings.hidden.is_empty() && self.settings.filter == Filter::Hidden {
                self.settings.filter = Filter::All;
            }
        } else {
            self.settings.unpin_app(id);
            self.settings.hidden.insert(id.to_string());
        }
    }

    /// What the installed copy is, as rows like the Overview's Installation column: its version,
    /// what installed it, which releases it follows, its launch options when any are set, and
    /// where it is. The launcher has no install date or size on disk for a copy, so none is shown.
    fn installation_facts(&mut self, ui: &mut Ui, entry: &AppEntry, t: &Tokens) {
        let Some(install) = &entry.installed else { return };
        let id = entry.app.id;
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.label(widgets::heading(tl!("Installation"), 16.0, t.ink));
        ui.add_space(4.0);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let name = |ui: &mut Ui, label: &str| ui.label(RichText::new(label).color(t.muted));
            if let Some(version) = entry.installed_label() {
                fact_row(ui, |ui| {
                    name(ui, tl!("Version"));
                    ui.with_layout(right, |ui| ui.label(version));
                });
            }
            fact_row(ui, |ui| {
                name(ui, tl!("Installed with"));
                ui.with_layout(right, |ui| ui.label(crate::i18n::t(install.source.label())));
            });
            fact_row(ui, |ui| {
                name(ui, tl!("Updates"));
                ui.with_layout(right, |ui| {
                    if self.settings.updates_ignored(id) {
                        ui.label(tl!("Ignored"));
                        self.updates_ignored_indicator(ui, id);
                    } else {
                        match self.settings.versions.get(id).cloned().unwrap_or_default() {
                            VersionTrack::Stable => {
                                ui.label(tl!("Latest release"));
                            }
                            VersionTrack::Nightly => {
                                ui.label(tl!("Nightly"));
                            }
                            VersionTrack::Pinned(tag) => {
                                // Right to left: the words, then the lock that offers to unpin.
                                ui.label(crate::i18n::fmt(tl!("Pinned to {version}"), &[("version", &tag)]));
                                self.version_lock(ui, id);
                            }
                        }
                    }
                });
            });
            // A setting that can't be seen is easy to forget: show the options a launch uses.
            if let Some(flags) = self.settings.launch_flags.get(id).filter(|flags| !flags.trim().is_empty()) {
                fact_row(ui, |ui| {
                    name(ui, tl!("Launch options"));
                    ui.with_layout(right, |ui| ui.add(egui::Label::new(RichText::new(flags).monospace()).truncate()));
                });
            }
            fact_row(ui, |ui| {
                name(ui, tl!("Location"));
                ui.with_layout(right, |ui| {
                    if widgets::sized_button(ui, tl!("Copy path"), tl!("Copy path"), Kind::Secondary, egui::vec2(0.0, 24.0)).clicked() {
                        ui.ctx().copy_text(install.location.clone());
                    }
                    ui.add_space(8.0);
                    // A long path gives way to "…" rather than pushing the row wider; its hover shows it whole.
                    ui.add(egui::Label::new(&install.location).truncate()).on_hover_text(&install.location);
                });
            });
        });
    }

    pub(crate) fn detail_management(&mut self, ui: &mut Ui, entry: &AppEntry) {
        let t = Tokens::get(ui.ctx());
        let id = entry.app.id;
        let status = self.entry_status(entry);
        let actions = if entry.installed.is_some() && self.caps.manage_apps { self.installed_actions(entry, &status) } else { Vec::new() };

        if entry.installed.is_some() {
            self.installation_facts(ui, entry, &t);
            ui.add_space(20.0);
        }

        ui.label(widgets::heading(tl!("Actions"), 16.0, t.ink));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
            if widgets::button(ui, tl!("Choose version"), Kind::Secondary, ACTION_W).clicked() {
                self.open_versions(id);
            }
            for (action, label) in actions.iter().filter(|(action, _)| *action != InstalledAction::Uninstall) {
                if widgets::button(ui, label, Kind::Secondary, ACTION_W).clicked() {
                    self.run_installed(*action, id);
                }
            }
            // Only where Install would download: an up-to-date app would be reinstalled.
            let again =
                self.caps.manage_apps && entry.ready && entry.paused.is_none() && matches!(status, AppStatus::Available | AppStatus::UpdateAvailable);
            if again && widgets::button(ui, tl!("Download again"), Kind::Secondary, ACTION_W).clicked() {
                self.act_command(Command::Cancel { app: id.to_string() });
                self.install_app(id);
            }
            // The wide header has no pin or "…" button (Jeremy's mockup, 03/12): pin and hide
            // are here instead. Narrower cards keep them in the header.
            if crate::details_wide::mockup_layout(ui.ctx()) {
                let (pinned, hidden) = (self.settings.is_pinned(id), self.settings.hidden.contains(id));
                if pinned && widgets::button(ui, tl!("Unpin"), Kind::Secondary, ACTION_W).clicked() {
                    self.settings.unpin_app(id);
                }
                if !pinned && !hidden && widgets::button(ui, tl!("Pin to top"), Kind::Secondary, ACTION_W).clicked() {
                    self.settings.pin_app(id);
                }
                let hide = if hidden { tl!("Unhide App") } else { tl!("Hide App") };
                if widgets::button(ui, hide, Kind::Secondary, ACTION_W).clicked() {
                    self.toggle_hidden(id);
                }
            }
        });

        if actions.iter().any(|(action, _)| *action == InstalledAction::Uninstall) {
            ui.add_space(20.0);
            let rule = ui.available_rect_before_wrap();
            ui.painter().hline(rule.x_range(), rule.top() + 0.5, t.hairline());
            ui.add_space(20.0);
            if widgets::button(ui, tl!("Uninstall…"), Kind::Danger, ACTION_W).clicked() {
                self.run_installed(InstalledAction::Uninstall, id);
            }
        }
    }
}
