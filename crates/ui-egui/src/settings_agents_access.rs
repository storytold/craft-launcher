//! Settings > AI agents > App access: the row with its Change button, and the modal that picks
//! which installed Craft apps agents can use (Jeremy's design, 05/12).
//!
//! Invariants: the modal edits a draft. Nothing changes until Done, which sends one
//! `McpSetAccess`; Cancel, Escape or a click outside drops the draft. The list is the installed
//! apps the backend says agents can work with, never the whole catalog.

use crate::controls::Controls as _;
use artcraft_launcher_core::CraftApp;
use artcraft_launcher_core::protocol::Command;
use egui::{RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::i18n::fmt;
use crate::settings_dialog::{note, setting_row};
use crate::settings_general::rows_card;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Kind};

/// How many apps of the modal's list show before it scrolls, and the least a row is tall.
const APPS_SHOWN: f32 = 6.0;
const ROW_MIN_H: f32 = 56.0;
/// The square a choice is marked in, and the space between it and the text.
const BOX: f32 = 18.0;
const BOX_GAP: f32 = 12.0;

/// The choice being edited in the modal.
#[derive(Clone, Debug, Default)]
pub(crate) struct AccessDraft {
    all: bool,
    chosen: Vec<String>,
    filter: String,
}

/// What a [`choice_row`] is: one of a set (the square holds a smaller square), or a tick.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    OneOf,
    Tick,
}

/// A row that is one choice: a square at the left, filled with the accent colour while on, and
/// its title with a line of help under it. The whole row is the target, and assistive technology
/// hears one radio button or checkbox named after the title, with the help as its description.
fn choice_row(ui: &mut Ui, on: bool, mark: Mark, title: &str, help: &str, height: f32) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let width = ui.available_width();
    let text_width = (width - BOX - BOX_GAP).max(0.0);
    let ink = if ui.is_enabled() { t.ink } else { t.muted };
    let title_galley =
        ui.painter().layout(title.to_owned(), egui::FontId::new(crate::settings_dialog::scaled(ui, 14.0), theme::medium()), ink, text_width);
    let help_galley = (!help.is_empty())
        .then(|| ui.painter().layout(help.to_owned(), egui::FontId::proportional(crate::settings_dialog::scaled(ui, 12.0)), t.muted, text_width));
    let text_height = title_galley.size().y + help_galley.as_ref().map_or(0.0, |galley| 3.0 + galley.size().y);
    let (rect, response) = ui.allocate_exact_size(vec2(width, (text_height + 12.0).max(height)), egui::Sense::click());
    let role = if mark == Mark::OneOf { egui::Role::RadioButton } else { egui::Role::CheckBox };
    response.widget_info(|| egui::WidgetInfo::selected(role, ui.is_enabled(), on, title));
    if !help.is_empty() {
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(help));
    }
    if ui.is_rect_visible(rect) {
        let top = rect.center().y - text_height / 2.0;
        let square = egui::Rect::from_min_size(egui::pos2(rect.left(), top + 1.0), vec2(BOX, BOX));
        if on {
            // The switch's own colours: the same "on" everywhere in Settings.
            let fill = if ui.is_enabled() { t.toggle_track_on } else { t.line_strong };
            ui.painter().rect_filled(square, 0.0, fill);
            if mark == Mark::OneOf {
                ui.painter().rect_filled(square.shrink(6.0), 0.0, t.toggle_knob);
            } else if let Some(icon) = crate::icons::glyph("check") {
                egui::Image::new(icon).tint(t.toggle_knob).paint_at(ui, square.shrink(3.0));
            }
        } else {
            let line = if response.hovered() { t.ink } else { t.muted };
            ui.painter().rect_stroke(square, 0.0, egui::Stroke::new(1.5, line), egui::StrokeKind::Inside);
        }
        let left = rect.left() + BOX + BOX_GAP;
        let help_top = top + title_galley.size().y + 3.0;
        ui.painter().galley(egui::pos2(left, top), title_galley, ink);
        if let Some(galley) = help_galley {
            ui.painter().galley(egui::pos2(left, help_top), galley, t.muted);
        }
        widgets::paint_focus(ui, &response, &t);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl LauncherUi {
    /// The "App access" card of Settings > AI agents: how many apps agents can use, and Change.
    pub(crate) fn agent_access_row(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let access = &self.mcp_agents.access;
        let total = access.apps.len().to_string();
        let allowed = access.apps.iter().filter(|app| app.allowed).count().to_string();
        let help = if access.apps.is_empty() {
            tl!("No installed Craft app works with MCP yet.").to_owned()
        } else if access.all {
            fmt(tl!("All {count} installed apps. An app you install later is included."), &[("count", &total)])
        } else {
            fmt(tl!("{count} of {total} installed apps. New apps stay off until you turn them on."), &[("count", &allowed), ("total", &total)])
        };
        // Rule 15: the reason is in the row's own text, not only in a hover.
        let editable = access.editable;
        let help = if editable { help } else { format!("{help} {}", tl!("Changing this comes later.")) };
        ui.add_space(24.0);
        ui.caption(widgets::heading(tl!("App access"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
        ui.add_space(10.0);
        let mut open = false;
        rows_card(ui, |ui| {
            setting_row(ui, tl!("Apps MCP clients can use"), &help, |ui, _| {
                let button = ui
                    .add_enabled_ui(editable, |ui| widgets::labelled_button(ui, tl!("Change"), tl!("Change app access"), Kind::Secondary, 108.0))
                    .inner;
                open = button.clicked();
            });
        });
        if open {
            let access = &self.mcp_agents.access;
            let chosen = access.apps.iter().filter(|app| app.allowed).map(|app| app.id.clone()).collect();
            self.agent_access = Some(AccessDraft { all: access.all, chosen, filter: String::new() });
        }
    }

    /// The App access modal, while its draft is open.
    pub(crate) fn agent_access_modal(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.agent_access.take() else {
            return;
        };
        let t = Tokens::get(ctx);
        let apps = self.mcp_agents.access.apps.clone();
        let frame = crate::sheet::frame(&t).inner_margin(theme::PAD as i8);
        let (mut done, mut cancel) = (false, false);
        let response = crate::sheet::modal(egui::Id::unique("agent-access")).frame(frame).show(ctx, |ui| {
            ui.set_width(520.0f32.min(ctx.content_rect().width() - 80.0));
            ui.caption(RichText::new(tl!("App access")).size(18.0).family(theme::semibold()).color(t.ink_strong));
            note(ui, tl!("Choose which Craft apps MCP clients can use."));
            note(ui, tl!("A change applies the next time an AI app connects. One that is running keeps the apps it started with."));
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            if choice_row(ui, draft.all, Mark::OneOf, tl!("All installed apps"), tl!("Includes apps you install later."), 46.0).clicked() {
                draft.all = true;
            }
            if choice_row(ui, !draft.all, Mark::OneOf, tl!("Only apps I choose"), tl!("New apps stay off until you turn them on."), 46.0).clicked() {
                draft.all = false;
            }
            ui.add_space(14.0);
            ui.add_enabled_ui(!draft.all, |ui| {
                let hint = tl!("Search installed apps");
                let margin = egui::Margin { left: 36, right: 10, top: 0, bottom: 0 };
                let search = egui::TextEdit::singleline(&mut draft.filter)
                    .id_salt("agent-access-search")
                    .hint_text(hint)
                    .desired_width(f32::INFINITY)
                    .min_size(vec2(0.0, 40.0))
                    .align(egui::Align2::LEFT_CENTER)
                    .margin(margin);
                let field = ui.add(search).accessible_name(hint);
                if let Some(icon) = crate::icons::glyph("search") {
                    let at = egui::Rect::from_center_size(egui::pos2(field.rect.left() + 18.0, field.rect.center().y), vec2(14.0, 14.0));
                    egui::Image::new(icon).tint(t.muted).paint_at(ui, at);
                }
                ui.add_space(8.0);
                let needle = draft.filter.trim().to_lowercase();
                let height = (APPS_SHOWN * ROW_MIN_H).min(ctx.content_rect().height() * 0.4);
                egui::ScrollArea::vertical().id_salt("agent-access-apps").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                    let mut shown = 0;
                    for app in apps.iter().filter(|app| needle.is_empty() || app.name.to_lowercase().contains(&needle)) {
                        let on = draft.all || draft.chosen.contains(&app.id);
                        let tagline =
                            CraftApp::by_id(&app.id).map_or("", |known| crate::i18n::tr_ctx(crate::i18n::current(), known.id, known.tagline));
                        let row = choice_row(ui, on, Mark::Tick, &app.name, tagline, ROW_MIN_H);
                        if shown > 0 {
                            ui.painter().hline(row.rect.x_range(), row.rect.top(), egui::Stroke::new(1.0, t.table_divider));
                        }
                        shown += 1;
                        if row.clicked() {
                            draft.chosen.retain(|id| id != &app.id);
                            if !on {
                                draft.chosen.push(app.id.clone());
                            }
                        }
                    }
                    if shown == 0 {
                        let none =
                            if apps.is_empty() { tl!("No installed Craft app works with MCP yet.") } else { tl!("No app matches the search.") };
                        ui.add_space(12.0);
                        note(ui, none);
                        ui.add_space(12.0);
                    }
                });
            });
            ui.add_space(8.0);
            let count = if draft.all { apps.len() } else { apps.iter().filter(|app| draft.chosen.contains(&app.id)).count() };
            note(ui, &fmt(tl!("{count} of {total} apps"), &[("count", &count.to_string()), ("total", &apps.len().to_string())]));
            ui.add_space(10.0);
            // A row: a right-to-left layout straight in the column would fill the height left.
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    done = widgets::button(ui, tl!("Done"), Kind::Primary, 108.0).clicked();
                    cancel = widgets::button(ui, tl!("Cancel"), Kind::Secondary, 108.0).clicked();
                });
            });
        });
        if done {
            self.act_command(Command::McpSetAccess { all: draft.all, apps: draft.chosen });
        } else if !(cancel || response.should_close()) {
            self.agent_access = Some(draft);
        }
    }
}
