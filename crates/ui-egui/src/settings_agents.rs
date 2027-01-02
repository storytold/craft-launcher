//! Settings > AI agents: the switch that lets MCP clients reach the installed Craft apps through
//! the `craft-ai-mcp` gateway, Add or Remove per client, the configuration to copy for any other
//! client, and the "MCP config preview" card beside them (Jeremy's design, 05/12).
//!
//! Invariants: the switch is the person's consent (off: no agent reaches any app, and the entries
//! added here are removed). "MCP clients" lists only the clients found on this computer, and one
//! that is not found but still has our entry, so the entry can be removed. The page shows nothing
//! the launcher does not know: no address or transport. App access is in
//! `settings_agents_access.rs`.

use crate::controls::Controls as _;
use artcraft_launcher_core::mcp_config::{McpConfigFormat, mcp_config};
use artcraft_launcher_core::protocol::{Command, McpClientState, McpWorkspaceChange};
use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::i18n::fmt;
use crate::settings_dialog::{context_card, note, stacked_row};
use crate::settings_general::{card_scroll, row_divider, rows_card, switch_row};
use crate::settings_storage::{StorageFolder, location_row, open_button};
use crate::theme::Tokens;
use crate::widgets::{self, Kind};

/// One client in "MCP clients", and how many show before the list scrolls.
const CLIENT_ROW_H: f32 = 74.0;
const CLIENTS_SHOWN: f32 = 6.0;

/// Text on a plate of its own in the monospace face: a configuration to read, not to edit.
fn snippet_plate(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    crate::boxes::plate(&t).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(crate::controls::Caption::new(RichText::new(text).monospace().size(crate::settings_dialog::scaled(ui, 11.0)).color(t.ink)).wrap());
    });
}

impl LauncherUi {
    pub(crate) fn settings_agents(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        // Behind the `AI-MCP` feature flag, set in `ArtCraft/flags.toml` or `CRAFT_FLAGS` only.
        if !self.caps.manage_apps || !self.mcp_agents.flag_on {
            return;
        }
        let t = Tokens::get(ui.ctx());
        let agents = self.mcp_agents.clone();
        if !agents.gateway_found {
            note(ui, tl!("The Craft gateway (craft-ai-mcp) is not installed beside the launcher."));
            ui.add_space(8.0);
            // Without the gateway there is nothing to turn on; a switch already on can go off.
            if !agents.enabled {
                return;
            }
        }
        rows_card(ui, |ui| {
            let mut on = agents.enabled;
            let helper = tl!(
                "While this is on, AI apps that use MCP, such as Claude, Cursor or LM Studio, can work with every installed Craft app through one entry. While it is off, no MCP client can reach them, and the entries added here are removed."
            );
            if switch_row(ui, &mut on, tl!("Allow MCP connections to Craft apps"), helper).changed() {
                self.act_command(Command::McpSetAgents { enabled: on });
            }
        });
        if !agents.enabled {
            // Also while off: a folder that can't be used is changed here before turning on.
            self.agent_workspace_rows(ui, host);
            return;
        }
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            ui.caption(widgets::heading(tl!("MCP clients"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let help = tl!("Adds the Craft apps to that client. Restart the client afterwards.");
                ui.add(crate::controls::Caption::new(RichText::new(help).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted)).truncate());
            });
        });
        ui.add_space(10.0);
        rows_card(ui, |ui| {
            let list_height = CLIENTS_SHOWN * crate::settings_dialog::row_scaled(ui, CLIENT_ROW_H);
            card_scroll(ui, "agent-apps", list_height, |ui| {
                let mut found = false;
                for client in agents.clients.iter().filter(|c| c.installed || c.added) {
                    found = true;
                    self.client_row(ui, client, agents.gateway_found);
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
        self.agent_workspace_rows(ui, host);
        self.agent_access_row(ui);
        crate::theme::with_readable_text(ui.ctx(), || self.agent_access_modal(ui.ctx()));
        ui.add_space(14.0);
    }

    /// "Agent workspace": the folder the apps open and save files in for agents, and whether each
    /// app gets its own in it.
    fn agent_workspace_rows(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        let workspace = self.mcp_agents.workspace.clone();
        ui.add_space(24.0);
        ui.label(widgets::heading(tl!("Agent workspace"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
        ui.add_space(4.0);
        note(
            ui,
            tl!(
                "Craft apps open and save files for MCP clients only in this folder. Restart the client after a change. An app may use its open window only while the agent folder in its own preferences is the same."
            ),
        );
        if let Some(reason) = &workspace.problem {
            ui.add_space(4.0);
            ui.colored_label(t.warn, fmt(tl!("Some apps are left out: {reason}"), &[("reason", reason)]));
        }
        ui.add_space(10.0);
        let mut change = None;
        let mut failure = None;
        rows_card(ui, |ui| {
            let name = tl!("Workspace folder");
            location_row(ui, name, &workspace.folder, "", |ui| {
                if widgets::labelled_button(ui, tl!("Change"), tl!("Change workspace folder"), Kind::Secondary, 96.0).clicked()
                    && let Some(picked) = host.pick_folder(Some(workspace.folder.as_str()))
                {
                    change = Some(McpWorkspaceChange::Folder(Some(picked)));
                }
                if workspace.custom && widgets::button(ui, tl!("Use default"), Kind::Secondary, 110.0).clicked() {
                    change = Some(McpWorkspaceChange::Folder(None));
                }
                failure = open_button(ui, name, !workspace.folder.is_empty(), || {
                    host.open_storage_folder(StorageFolder::AgentWorkspace, Some(&workspace.folder))
                });
            });
            let mut per_app = workspace.per_app;
            let help = tl!("Each app works in its own folder inside the workspace. While this is off, all apps share one folder.");
            if switch_row(ui, &mut per_app, tl!("Subfolder for each app"), help).changed() {
                change = Some(McpWorkspaceChange::PerApp(per_app));
            }
        });
        if let Some(change) = change {
            self.act_command(Command::McpSetWorkspace(change));
        }
        if let Some(message) = failure {
            self.toast(message, true);
        }
    }

    /// One MCP client: its name and state, and Add or Remove at the right. Add is offered
    /// only for a client that is installed, while the gateway is there to add.
    fn client_row(&mut self, ui: &mut Ui, c: &McpClientState, can_add: bool) {
        let t = Tokens::get(ui.ctx());
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), crate::settings_dialog::row_scaled(ui, CLIENT_ROW_H)), egui::Sense::hover());
        let mut line = ui.new_child(egui::UiBuilder::new().id_salt(&c.name).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        line.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(18.0);
            ui.caption(egui::RichText::from(&c.name).strong());
            // A client that is listed is installed, or has our entry left from when it was.
            let (state, ink) = if c.added { (tl!("Added"), t.accent_ink) } else { (tl!("Installed"), t.muted) };
            ui.caption(RichText::new(state).size(crate::settings_dialog::scaled(ui, 12.0)).color(ink));
        });
        line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            if !(c.added || c.installed && can_add) {
                return;
            }
            let label = if c.added { tl!("Remove") } else { tl!("Add") };
            // The name and the hover say which client, so two "Add" buttons are not the same control.
            let name = format!("{label} · {}", c.name);
            if widgets::labelled_button(ui, label, &name, Kind::Secondary, 132.0).on_hover_text(&c.name).clicked() {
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
