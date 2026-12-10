//! Settings > AI agents: the switch that lets MCP clients reach the installed Craft apps through
//! the `craft-ai-mcp` gateway, Add or Remove per client, the configuration to copy for any other
//! client, and the "MCP config preview" card beside them (Jeremy's design, 05/12).
//!
//! Invariants: the switch is the person's consent (off: no agent reaches any app, and the entries
//! added here are removed). "MCP clients" lists only the clients found on this computer, and one
//! that is not found but still has our entry, so the entry can be removed. The page shows nothing
//! the launcher does not know: no address or transport. App access is in
//! `settings_agents_access.rs`.

use artcraft_launcher_core::mcp_config::{McpConfigFormat, mcp_config};
use artcraft_launcher_core::protocol::{Command, McpClient, McpClientState};
use egui::{RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::i18n::fmt;
use crate::settings_dialog::{context_card, note, stacked_row};
use crate::settings_general::{card_scroll, row_divider, rows_card, switch_row};
use crate::theme::Tokens;
use crate::widgets::{self, Kind};

/// One client in "MCP clients", and how many show before the list scrolls.
const CLIENT_ROW_H: f32 = 74.0;
const CLIENTS_SHOWN: f32 = 6.0;

fn logo(client: McpClient) -> egui::ImageSource<'static> {
    match client {
        McpClient::ClaudeDesktop | McpClient::ClaudeCode => egui::include_image!("../../../assets/agent-logos/claude.png"),
        McpClient::Cursor => egui::include_image!("../../../assets/agent-logos/cursor.png"),
        McpClient::LmStudio => egui::include_image!("../../../assets/agent-logos/lmstudio.png"),
    }
}

/// Text on a plate of its own in the monospace face: a configuration to read, not to edit.
fn snippet_plate(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    crate::boxes::plate(&t).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(text).monospace().size(crate::settings_dialog::scaled(ui, 11.0)).color(t.ink)).wrap());
    });
}

impl LauncherUi {
    pub(crate) fn settings_agents(&mut self, ui: &mut Ui) {
        // Shown while agents can be used here, or something of theirs is left to take away
        // (`McpAgents::offered`). `AI-MCP` is set in `ArtCraft/flags.toml` or `CRAFT_FLAGS` only.
        if !self.caps.manage_apps || !self.mcp_agents.offered() {
            return;
        }
        let t = Tokens::get(ui.ctx());
        let agents = self.mcp_agents.clone();
        // Turning agents off removes every entry added here, but one can be left when its client's
        // configuration could not be written. Such a client stays listed, with Remove alone. The
        // same holds while agents are on and the flag is turned off by name: what is there can be
        // taken away, and nothing can be added or copied.
        let left_only = !agents.enabled || !agents.flag_on;
        let entry_left = agents.clients.iter().any(|c| c.added);
        if !agents.gateway_found {
            note(ui, tl!("The Craft gateway (craft-ai-mcp) is not installed beside the launcher."));
            ui.add_space(8.0);
            // Agents that are on keep their switch, so they can be turned off from here.
            if !agents.enabled && !entry_left {
                return;
            }
        }
        // Without the gateway, or with the flag turned off, there is nothing to turn on; a switch
        // already on can go off.
        let switch = agents.enabled || agents.flag_on && agents.gateway_found;
        // Turning agents off with the flag turned off takes the switch away while it has keyboard focus.
        // When a client entry is left the page stays, so focus goes to that client's Remove.
        let switch_focus = egui::Id::unique("agents-switch-had-focus");
        let mut focus_remove = !switch && ui.data_mut(|d| d.remove_temp::<bool>(switch_focus)).unwrap_or(false);
        if switch {
            rows_card(ui, |ui| {
                let mut on = agents.enabled;
                let helper = tl!(
                    "While this is on, AI apps that use MCP, such as Claude, Cursor or LM Studio, can work with every installed Craft app through one entry. While it is off, no MCP client can reach them, and the entries added here are removed."
                );
                let response = switch_row(ui, &mut on, tl!("Allow MCP connections to Craft apps"), helper);
                let focused = response.has_focus();
                ui.data_mut(|d| d.insert_temp(switch_focus, focused));
                if response.changed() {
                    self.act_command(Command::McpSetAgents { enabled: on });
                }
            });
            ui.add_space(24.0);
        }
        if left_only && !entry_left {
            return;
        }
        ui.horizontal(|ui| {
            ui.label(widgets::heading(tl!("MCP clients"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let help = tl!("Adds the Craft apps to that client. Restart the client afterwards.");
                ui.add(egui::Label::new(RichText::new(help).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted)).truncate());
            });
        });
        ui.add_space(10.0);
        rows_card(ui, |ui| {
            let list_height = crate::settings_dialog::scaled(ui, CLIENTS_SHOWN * CLIENT_ROW_H);
            card_scroll(ui, "agent-apps", list_height, |ui| {
                let mut found = false;
                for client in agents.clients.iter().filter(|c| c.added || c.installed && !left_only) {
                    found = true;
                    self.client_row(ui, client, agents.gateway_found && !left_only, std::mem::take(&mut focus_remove) && client.added);
                }
                if !found {
                    ui.add_space(18.0);
                    note(ui, tl!("No supported AI app was found on this computer."));
                    ui.add_space(18.0);
                }
            });
            if let Some(gateway) = agents.gateway.as_deref() {
                let help = tl!("Copy the configuration and paste it into the client's MCP settings.");
                // Three buttons are wider than the half of the row a control gets: they go under.
                stacked_row(ui, tl!("Other clients"), help, 14.0, |ui, _| {
                    for format in McpConfigFormat::ALL {
                        let label = match format {
                            McpConfigFormat::Json => tl!("Copy JSON"),
                            McpConfigFormat::VsCode => tl!("Copy for VS Code"),
                            McpConfigFormat::CodexToml => tl!("Copy for Codex (TOML)"),
                        };
                        if widgets::button(ui, label, Kind::Secondary, 0.0).clicked() {
                            ui.ctx().copy_text(mcp_config(format, gateway));
                            self.toast(tl!("Configuration copied."), false);
                        }
                    }
                });
            }
        });
        if left_only {
            return;
        }
        self.agent_access_row(ui);
        self.agent_access_modal(ui.ctx());
        ui.add_space(14.0);
    }

    /// One MCP client: its logo, name and state, and Add or Remove at the right. Add is offered
    /// only for a client that is installed, while the gateway is there to add.
    /// `take_focus` moves keyboard focus to its button.
    fn client_row(&mut self, ui: &mut Ui, c: &McpClientState, can_add: bool, take_focus: bool) {
        let t = Tokens::get(ui.ctx());
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), crate::settings_dialog::scaled(ui, CLIENT_ROW_H)), egui::Sense::hover());
        let mut line = ui.new_child(egui::UiBuilder::new().id_salt(&c.name).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        line.add(egui::Image::new(logo(c.client)).fit_to_exact_size(vec2(28.0, 28.0)).tint(t.ink));
        line.add_space(12.0);
        line.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(18.0);
            ui.strong(&c.name);
            // A client that is listed is installed, or has our entry left from when it was.
            let (state, ink) = if c.added { (tl!("Added"), t.accent_ink) } else { (tl!("Installed"), t.muted) };
            ui.label(RichText::new(state).size(crate::settings_dialog::scaled(ui, 12.0)).color(ink));
        });
        line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            if !(c.added || c.installed && can_add) {
                return;
            }
            let label = if c.added { tl!("Remove") } else { tl!("Add") };
            // The hover names the client, so two "Add" buttons are not the same control.
            let button = widgets::button(ui, label, Kind::Secondary, 132.0).on_hover_text(&c.name);
            if take_focus {
                button.request_focus();
            }
            if button.clicked() {
                self.act_command(Command::McpSetClient { client: c.client, added: !c.added });
                if c.added {
                    if self.mcp_restart_offer == Some(c.client) {
                        self.mcp_restart_offer = None;
                    }
                } else if c.restartable {
                    self.mcp_restart_offer = Some(c.client);
                }
            }
        });
        row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
        // A client reads its MCP servers only when it starts: right after adding, say so and offer
        // to do the restart, which people otherwise miss.
        if c.added && c.restartable && self.mcp_restart_offer == Some(c.client) {
            let name = [("client", c.name.as_str())];
            note(
                ui,
                &fmt(
                    tl!(
                        "{client} loads its MCP servers only when it starts, so the Craft apps appear after a restart. Restarting closes {client}, including a reply it is still writing."
                    ),
                    &name,
                ),
            );
            ui.add_space(6.0);
            if widgets::button(ui, &fmt(tl!("Restart {client}"), &name), Kind::Secondary, 0.0).clicked() {
                self.act_command(Command::McpRestartClient { client: c.client });
                self.mcp_restart_offer = None;
                self.toast(fmt(tl!("Restarting {client}…"), &name), false);
            }
            ui.add_space(12.0);
        }
    }

    /// The card beside AI agents: the configuration Copy JSON copies.
    pub(crate) fn settings_agents_card(&mut self, ui: &mut Ui) {
        // While agents cannot be used here the page only takes things away: there is no
        // configuration to preview, and the gateway is not the reason.
        if !self.mcp_agents.flag_on {
            return;
        }
        context_card(ui, tl!("MCP config preview"), 0.0, |ui| {
            if let Some(gateway) = self.mcp_agents.gateway.as_deref() {
                let snippet = mcp_config(McpConfigFormat::Json, gateway);
                note(ui, tl!("Snippet copied by Copy JSON"));
                ui.add_space(8.0);
                snippet_plate(ui, &snippet);
                ui.add_space(8.0);
                if widgets::button(ui, tl!("Copy JSON"), Kind::Secondary, ui.available_width()).clicked() {
                    ui.ctx().copy_text(snippet);
                }
            } else {
                note(ui, tl!("The configuration shows here while the Craft gateway is installed."));
            }
        });
    }
}
