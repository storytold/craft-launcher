//! Settings > AI connections: the saved connections, which app uses which, and the "Credentials &
//! routing" card beside them (Jeremy's design, 05/12).
//!
//! Invariants: the launcher only reads craft-ai's shared store. It cannot add, change or test a
//! connection, so Manage, Add connection, the per-app choice and Test all connections are drawn
//! off, with a line that says so. Do not enable one before the thing it does works. The page
//! shows what the store says (on or off), never "connected": the launcher contacts no connection.

use crate::controls::Controls as _;
use artcraft_launcher_core::CraftApp;
use artcraft_launcher_core::ai_connections::{AiAppUse, AiConnection};
use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::i18n::fmt;
use crate::settings_dialog::{context_card, note};
use crate::settings_general::{fact, row_divider, rows_card};
use crate::theme::Tokens;
use crate::widgets::{self, Kind};

const CONNECTION_ROW_H: f32 = 66.0;
const APP_ROW_H: f32 = 46.0;
/// The room a connection's state gets, at the left of its Manage button.
const STATE_W: f32 = 124.0;
/// The width of an app's choice, as wide as a state and a Manage button together.
const CHOICE_W: f32 = 238.0;
/// The flag that shows this page (`AI_CONNECTIONS` in the native crate's `flags.rs`).
const FLAG_KEY: &str = "AI-CONNECTIONS";

/// Why the controls of this page are off.
fn coming_later() -> &'static str {
    tl!("Coming later. The launcher shows the connections saved for the Craft apps. It cannot add, change or test one yet.")
}

/// The line under a connection's name: its adapter, where it is, and whether a key is saved.
fn subtitle(c: &AiConnection) -> String {
    let place = match &c.endpoint {
        Some(endpoint) => endpoint.as_str(),
        None if c.local => tl!("On this computer"),
        None => tl!("Online"),
    };
    let mut parts = vec![c.provider.as_str(), place];
    if c.has_key {
        parts.push(tl!("Key saved"));
    }
    parts.join(" · ")
}

/// One saved connection: its name and facts, its state, and Manage (off) at the right.
fn connection_row(ui: &mut Ui, index: usize, c: &AiConnection) {
    let t = Tokens::get(ui.ctx());
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), crate::settings_dialog::row_scaled(ui, CONNECTION_ROW_H)), egui::Sense::hover());
    let mut line = ui
        .new_child(egui::UiBuilder::new().id_salt(("ai-connection", index)).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    line.vertical(|ui| {
        // No space above: the row's layout centres the two lines, so extra space at the top
        // would push the second line down onto the divider.
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            ui.caption(egui::RichText::from(&c.name).strong());
            if c.default {
                ui.add_space(8.0);
                ui.caption(RichText::new(tl!("Default")).size(crate::settings_dialog::scaled(ui, 11.0)).color(t.muted));
            }
        });
        ui.caption(RichText::new(subtitle(c)).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
    });
    line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add_enabled_ui(false, |ui| {
            // The name says which connection, so two "Manage" buttons are not the same control.
            let name = fmt(tl!("Manage {name}"), &[("name", &c.name)]);
            widgets::labelled_button(ui, tl!("Manage"), &name, Kind::Secondary, 108.0).on_disabled_hover_text(coming_later());
        });
        ui.allocate_ui_with_layout(vec2(STATE_W, crate::density::control_h(ui)), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            // The word carries the state; the colour only repeats it.
            let (state, ink) = if c.enabled { (tl!("On"), t.muted) } else { (tl!("Off"), t.warn) };
            ui.caption(RichText::new(state).size(crate::settings_dialog::scaled(ui, 13.0)).color(ink));
        });
    });
    row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
}

/// One app and the connections it chose, in a choice that is off.
fn app_row(ui: &mut Ui, app_use: &AiAppUse) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), crate::settings_dialog::row_scaled(ui, APP_ROW_H)), egui::Sense::hover());
    let mut line = ui
        .new_child(egui::UiBuilder::new().id_salt(("ai-app", &app_use.app)).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    if let Some(image) = crate::icons::app_image(line.ctx(), &app_use.app, true) {
        line.add(image.fit_to_exact_size(vec2(24.0, 24.0)));
        line.add_space(4.0);
    }
    let name = CraftApp::by_id(&app_use.app).map_or(app_use.app.as_str(), |app| app.name);
    let label = line.label(name).id;
    line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add_enabled_ui(false, |ui| {
            let width = CHOICE_W.min(ui.available_width());
            crate::settings_dialog::picker(ui, ("ai-app-choice", &app_use.app), app_use.connections.join(", "), width, label, |_| {})
                .on_disabled_hover_text(coming_later());
        });
    });
    row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
}

impl LauncherUi {
    pub(crate) fn settings_ai_connections(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        let shown = host.ai_connections().unwrap_or_default();
        rows_card(ui, |ui| {
            for (index, connection) in shown.connections.iter().enumerate() {
                connection_row(ui, index, connection);
            }
            if shown.connections.is_empty() {
                ui.add_space(18.0);
                note(ui, tl!("No AI connection is saved yet."));
                ui.add_space(18.0);
            }
        });
        ui.add_space(18.0);
        ui.add_enabled_ui(false, |ui| {
            widgets::button(ui, tl!("Add connection"), Kind::Secondary, 162.0).on_disabled_hover_text(coming_later());
        });
        ui.add_space(8.0);
        ui.add(crate::controls::Caption::new(RichText::new(coming_later()).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted)).wrap());
        ui.add_space(24.0);
        ui.caption(widgets::heading(tl!("Which app uses which"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
        ui.add_space(10.0);
        rows_card(ui, |ui| {
            for app_use in &shown.apps {
                app_row(ui, app_use);
            }
            if shown.apps.is_empty() {
                ui.add_space(18.0);
                note(ui, tl!("No app has chosen a connection of its own."));
                ui.add_space(18.0);
            }
        });
        ui.add_space(8.0);
        note(ui, tl!("Apps without a choice of their own use the default connection."));
        ui.add_space(14.0);
    }

    /// The card beside AI connections: how many keys and local connections are saved, the flag
    /// that shows the page, and Test all connections (off).
    pub(crate) fn settings_ai_connections_card(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        let shown = host.ai_connections().unwrap_or_default();
        context_card(ui, tl!("Credentials & routing"), 0.0, |ui| {
            let with_key: Vec<&str> = shown.connections.iter().filter(|c| c.has_key).map(|c| c.name.as_str()).collect();
            let keys = if with_key.is_empty() { "0".to_owned() } else { format!("{} ({})", with_key.len(), with_key.join(", ")) };
            fact(ui, tl!("Saved keys"), &keys);
            fact(ui, tl!("Local connections"), &shown.connections.iter().filter(|c| c.local).count().to_string());
            ui.add_space(14.0);
            ui.caption(widgets::heading(tl!("Feature flag"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
            ui.add_space(6.0);
            fact(ui, tl!("Flag key"), FLAG_KEY);
            fact(ui, tl!("Default"), tl!("Hidden (off)"));
            note(ui, tl!("This page shows only while the flag is on."));
            ui.rule();
            ui.add_enabled_ui(false, |ui| {
                widgets::button(ui, tl!("Test all connections"), Kind::Secondary, ui.available_width()).on_disabled_hover_text(coming_later());
            });
        });
    }
}
