//! Settings > Advanced: Nightly builds, the proxy in use, Reset, and the "Diagnostics & backup" card beside
//! them (Jeremy's design, 05/12).
//!
//! Invariants:
//! - Nightly consent goes through `open_nightly_consent` and `UiAction::NightlyConsent` only. The
//!   consent dialog returns keyboard focus to the button that opened it.
//! - "Allow MCP connections for Nightly apps" is drawn off and disabled: Nightly apps take no
//!   agent connections, so nothing may suggest the switch does something. It is drawn only where
//!   agents can be used (`McpAgents::flag_on`), like the MCP connections page it belongs with.
//! - The proxy list has one choice, System: the launcher has no proxy setting of its own
//!   (`native::proxy`).
//! - Reset needs a second click, changes settings only through [`reset_settings`], and never
//!   touches an installed app, a custom icon or a file of the person's.
//! - "Copy diagnostics" copies no folder path, because a path holds the account name and the
//!   text is pasted into public issues.

use egui::Ui;

use crate::RuntimeFolder;
use crate::app::{Host, LauncherUi, UiAction};
use crate::i18n::fmt;
use crate::settings::Settings;
use crate::settings_dialog::{context_card, note, setting_row};
use crate::settings_general::{fact, rows_card, switch_row};
use crate::theme::Tokens;
use crate::widgets::{self, Kind};

/// The UI library and its version, for the diagnostics. A test checks it against `Cargo.lock`.
const UI_ENGINE: &str = "egui 0.37";

/// The settings after Reset: every default, except two choices that stand for things outside the
/// settings file. Nightly consent stays, so installed Nightly copies stay in view and turning it
/// off still goes through its own action. The shortcut switch stays, because custom icons stay
/// and their shortcuts would otherwise be left changed with the switch showing off.
fn reset_settings(current: &Settings) -> Settings {
    Settings { nightly_enabled: current.nightly_enabled, update_app_shortcuts: current.update_app_shortcuts, ..Settings::default() }
}

impl LauncherUi {
    pub(crate) fn settings_advanced(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        self.settings_nightly(ui, &t);
        ui.add_space(24.0);
        ui.label(widgets::heading(tl!("Network"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
        ui.add_space(10.0);
        rows_card(ui, |ui| {
            let help = if cfg!(target_os = "windows") {
                tl!("Uses the Windows setting unless you set one.")
            } else {
                tl!("Uses the proxy environment variables, then the system proxy. Automatic configuration is not supported.")
            };
            setting_row(ui, tl!("Proxy"), help, |ui, label| {
                // One choice only: the launcher has no proxy setting of its own (`native::proxy`).
                let mut system = true;
                crate::settings_dialog::picker(ui, "settings-proxy", tl!("System"), 110.0, label, |ui| {
                    ui.selectable_value(&mut system, true, tl!("System"));
                });
            });
        });
        ui.add_space(24.0);
        ui.label(widgets::heading(tl!("Reset"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
        ui.add_space(10.0);
        rows_card(ui, |ui| self.reset_row(ui, host));
        ui.add_space(14.0);
    }

    /// Independent nightly discovery; the ordinary beta/RC filter stays in Updates.
    fn settings_nightly(&mut self, ui: &mut Ui, t: &Tokens) {
        let enabled = self.settings.nightly_enabled;
        // Where builds can't be verified yet, nothing is offered to download; a choice
        // already on can still be turned off.
        let available = self.nightly.available();
        let mut clicked = None;
        let label = if enabled { tl!("Turn off Nightly builds") } else { tl!("Enable Nightly builds…") };
        // The text keeps clear of the button: it wraps before the button's width and the same
        // gap a switch row leaves before its switch.
        let reserved = widgets::button_width(ui, label, 0.0) + 24.0;
        rows_card(ui, |ui| {
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - reserved).max(0.0));
                    ui.label(widgets::heading(
                        if enabled { tl!("Nightly builds are on") } else { tl!("Nightly builds are off") },
                        crate::settings_dialog::scaled(ui, 15.0),
                        t.ink,
                    ));
                    ui.add_space(6.0);
                    note(ui, tl!("Experimental apps with separate installations, settings and data."));
                    ui.add_space(5.0);
                    note(ui, tl!("Turning this off keeps installed Nightly copies and their data."));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let button = ui.add_enabled_ui(available || enabled, |ui| widgets::button(ui, label, Kind::Secondary, 0.0)).inner;
                    if button.clicked() {
                        clicked = Some(button.id);
                    }
                });
            });
            if !available {
                ui.add_space(6.0);
                note(ui, tl!("Developer builds aren't available on this platform yet."));
            }
            ui.add_space(14.0);
        });
        // Without the `AI-MCP` flag nothing about MCP connections is shown, this row included.
        if self.mcp_agents.flag_on {
            ui.add_space(10.0);
            rows_card(ui, |ui| {
                // Nightly apps take no agent connections yet, so the switch stays off and can't be
                // turned on: it shows where the choice will be, and says so once Nightly is on.
                let help = if enabled {
                    tl!("Nightly apps don't take MCP connections yet.")
                } else {
                    tl!("Enable Nightly builds first. Stays off by default even when Nightly builds are enabled.")
                };
                let mut off = false;
                ui.add_enabled_ui(false, |ui| switch_row(ui, &mut off, tl!("Allow MCP connections for Nightly apps"), help));
            });
        }
        if let Some(id) = clicked {
            if enabled {
                self.act(UiAction::NightlyConsent(false));
            } else {
                self.open_nightly_consent(id);
            }
        }
    }

    /// Reset, then "Reset everything?" with Cancel and Reset: the first click only asks.
    fn reset_row(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let asking_id = egui::Id::unique("settings-reset-asking");
        let asking = ui.data(|d| d.get_temp::<bool>(asking_id)).unwrap_or(false);
        let mut next = asking;
        let mut reset = false;
        let help = if asking { tl!("This cannot be undone.") } else { tl!("Clears settings and caches. Installed apps and your files stay.") };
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
        // The language and the text size are applied where they change, not each frame.
        crate::i18n::set_current(crate::app::drawable_lang(&self.settings.language, self.cjk_font));
        self.apply_text_scale(ui.ctx());
        // The same guard as Clear cache in Storage: a paused download, or a package that waits to
        // be installed, still needs its file, and the cleaner only spares files written in the
        // last minute. The settings are reset either way.
        let cleared = if self.downloads_in_use() {
            Err(tl!("Finish or cancel downloads before clearing the cache").to_owned())
        } else {
            host.clear_download_cache()
        };
        match cleared {
            Ok(()) => self.toast_from_ui(tl!("Settings were reset."), false),
            Err(e) => self.toast_from_ui(fmt(tl!("Settings were reset. The download cache was not cleared: {e}"), &[("e", &e)]), true),
        }
    }

    /// The card beside Advanced: what to quote in a report, a button that copies it, and the
    /// config and logs folders where the host has them.
    pub(crate) fn settings_advanced_card(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let version = env!("CARGO_PKG_VERSION");
        let platform = self.platform.map_or_else(|| tl!("Unknown").to_owned(), |p| p.label());
        let launcher = self.platform.map_or_else(|| version.to_owned(), |p| format!("{version} ({})", p.arch.label()));
        let os = self.platform.map_or_else(|| tl!("Unknown").to_owned(), |p| p.os.label().to_owned());
        let engine = UI_ENGINE;
        let nightly_on = self.settings.nightly_enabled;
        let has_folders = host.runtime().is_some();
        let mut failure = None;
        let mut copied = false;
        let mut exported = false;
        let mut export_failure = None;
        context_card(ui, tl!("Diagnostics & backup"), 0.0, |ui| {
            ui.spacing_mut().item_spacing.y = 7.0;
            fact(ui, tl!("Launcher"), &launcher);
            fact(ui, tl!("Platform"), &os);
            fact(ui, tl!("UI engine"), engine);
            if has_folders {
                let t = Tokens::get(ui.ctx());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tl!("Config file")).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // The file eframe keeps the settings in (`settings_file` in the desktop shell).
                        ui.label(egui::RichText::new("app.ron").monospace().size(crate::settings_dialog::scaled(ui, 11.0)).color(t.ink));
                    });
                });
            }
            fact(ui, tl!("Nightly builds"), if nightly_on { tl!("On") } else { tl!("Off") });
            ui.add_space(10.0);
            if has_folders {
                ui.strong(tl!("Before resetting"));
                note(ui, tl!("Export a copy of app.ron or grab diagnostics before resetting launcher state."));
                ui.add_space(10.0);
            }
            if widgets::button(ui, tl!("Copy diagnostics"), Kind::Secondary, ui.available_width()).clicked() {
                // Not translated: this text is read by whoever answers the report.
                let nightly = if nightly_on { "on" } else { "off" };
                let language = &self.settings.language;
                ui.ctx().copy_text(format!(
                    "ArtCraft Launcher {version}\nPlatform: {platform}\nUI engine: {engine}\nNightly builds: {nightly}\nLanguage: {language}\n"
                ));
                copied = true;
            }
            if !has_folders {
                return;
            }
            ui.add_space(6.0);
            // A button grows to fit its label, so two halves can be wider than the card. The pair
            // shares a line only when both labels fit; the second then takes what the first leaves,
            // so the pair ends on the edge of the button above. Otherwise each takes a line.
            let (export, logs) = (tl!("Export settings…"), tl!("Open logs"));
            let (full, gap) = (ui.available_width(), ui.spacing().item_spacing.x);
            let half = ((full - gap) / 2.0).floor();
            let one_line = widgets::button_width(ui, export, half) + gap + widgets::button_width(ui, logs, 0.0) <= full;
            let mut pair = |ui: &mut Ui| {
                let first = if one_line { half } else { full };
                if widgets::button(ui, export, Kind::Secondary, first).clicked() {
                    match host.export_settings() {
                        Ok(saved) => exported = saved,
                        Err(e) => export_failure = Some(e),
                    }
                }
                if widgets::button(ui, logs, Kind::Secondary, ui.available_width()).clicked()
                    && let Err(e) = host.open_runtime_folder(RuntimeFolder::Logs)
                {
                    failure = Some(e);
                }
            };
            if one_line {
                ui.horizontal(pair);
            } else {
                pair(ui);
            }
        });
        if copied {
            self.toast_from_ui(tl!("Diagnostics copied."), false);
        }
        if exported {
            self.toast_from_ui(tl!("Settings exported."), false);
        }
        if let Some(e) = export_failure {
            self.toast_from_ui(fmt(tl!("Couldn't export the settings: {e}"), &[("e", &e)]), true);
        }
        if let Some(e) = failure {
            self.toast_from_ui(fmt(tl!("Couldn't open the folder: {e}"), &[("e", &e)]), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::Queryable;

    use super::*;

    /// The diagnostics must name the egui version the launcher is built with.
    #[test]
    fn ui_engine_names_the_egui_version_in_the_lock_file() {
        let version = UI_ENGINE.strip_prefix("egui ").unwrap();
        let mut lines = include_str!("../../../Cargo.lock").lines().map(str::trim);
        assert!(lines.by_ref().any(|line| line == r#"name = "egui""#), "Cargo.lock has no egui package");
        let locked = lines.next().unwrap_or_default();
        assert!(locked.starts_with(&format!(r#"version = "{version}."#)), "{UI_ENGINE} is not the egui in Cargo.lock: {locked}");
    }

    /// Reset must not quietly turn off the two choices that stand for things outside the
    /// settings file, and must put an ordinary setting back.
    #[test]
    fn reset_keeps_nightly_consent_and_the_shortcut_switch_only() {
        let defaults = Settings::default();
        let changed = Settings {
            nightly_enabled: !defaults.nightly_enabled,
            update_app_shortcuts: !defaults.update_app_shortcuts,
            hide_community_apps: !defaults.hide_community_apps,
            ..Settings::default()
        };
        let after = reset_settings(&changed);
        assert_eq!(after.nightly_enabled, changed.nightly_enabled);
        assert_eq!(after.update_app_shortcuts, changed.update_app_shortcuts);
        assert_eq!(after.hide_community_apps, defaults.hide_community_apps);
    }

    /// A backend with nothing to report: the card under test asks it for the platform only.
    struct Quiet;
    impl artcraft_launcher_core::protocol::Backend for Quiet {
        fn send(&mut self, _command: artcraft_launcher_core::protocol::Command) {}
        fn poll(&mut self) -> Vec<artcraft_launcher_core::protocol::Event> {
            Vec::new()
        }
        fn capabilities(&self) -> artcraft_launcher_core::protocol::Capabilities {
            artcraft_launcher_core::protocol::Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
            None
        }
        fn now(&self) -> i64 {
            0
        }
    }

    /// A shell that has folders, so the card shows "Export settings…" and "Open logs".
    struct Desktop;
    impl Host for Desktop {
        fn runtime(&self) -> Option<crate::Runtime> {
            Some(crate::Runtime::default())
        }
    }

    /// "Copy diagnostics", "Export settings…" and "Open logs", in a card drawn `width` wide.
    fn buttons(width: f32) -> [egui::Rect; 3] {
        let mut backend = Some(Quiet);
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(width, 600.0))
            .allow_missing_glyphs()
            .build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    if let Some(backend) = backend.take() {
                        let settings = Settings { language: "en".into(), ..Settings::default() };
                        *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), settings));
                    }
                    if let Some(launcher) = state.as_mut() {
                        launcher.settings_advanced_card(ui, &mut Desktop);
                    }
                },
                None,
            );
        harness.run_steps(3);
        ["Copy diagnostics", "Export settings…", "Open logs"].map(|label| harness.get_by_label(label).rect())
    }

    #[test]
    fn the_two_buttons_under_copy_diagnostics_stay_between_its_edges() {
        // "Export settings…" is wider than half of the card. "Open logs" took a full half all the
        // same, and the pair ran past the right edge of the button above.
        let [copy, export, open] = buttons(360.0);
        assert!(
            (export.top() - open.top()).abs() <= 1.0 && export.right() <= open.left(),
            "a wide card keeps the pair on one line: {export:?} {open:?}"
        );
        assert!((export.left() - copy.left()).abs() <= 1.0, "the pair starts under Copy diagnostics: {export:?} {copy:?}");
        assert!((open.right() - copy.right()).abs() <= 1.0, "the pair ends under Copy diagnostics: {open:?} {copy:?}");
        // Too narrow for both labels on one line: each takes a line of its own.
        let [copy, export, open] = buttons(250.0);
        assert!(open.top() >= export.bottom(), "a narrow card stacks the pair: {export:?} {open:?}");
        for button in [export, open] {
            assert!((button.left() - copy.left()).abs() <= 1.0 && (button.right() - copy.right()).abs() <= 1.0, "{button:?} is as wide as {copy:?}");
        }
    }
}
