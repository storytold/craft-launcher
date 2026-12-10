//! Settings > Appearance: the icon pack library. A row per pack with Use, Edit and Delete, and
//! the buttons that make a new pack or stop using the active one.

use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::icon_pack_window::PackWindow;
use crate::settings_general::{row_divider, rows_card};
use crate::theme::Tokens;
use crate::widgets::{self, Kind};

const ROW_H: f32 = 56.0;
/// The least width the pack name keeps beside the buttons; narrower rows put the buttons under it.
const NAME_MIN_W: f32 = 160.0;

impl LauncherUi {
    /// The picked pack and the packs the locks pin that the host confirms are gone. A lookup that
    /// fails, or a pack the list does not show, confirms nothing: that pack and its pins stay.
    fn missing_packs(&self, host: &dyn Host) -> Vec<String> {
        let mut names: Vec<&String> = self.settings.active_icon_pack.iter().chain(self.settings.locked_icons.values().flatten()).collect();
        names.sort();
        names.dedup();
        names.into_iter().filter(|name| host.icon_pack_exists(name) == Ok(false)).cloned().collect()
    }

    /// Shown only where the host keeps packs.
    pub(crate) fn settings_icon_packs(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        if !host.icon_packs_supported() {
            return;
        }
        let t = Tokens::get(ui.ctx());
        let listing = self.icon_packs_ui.packs(host, ui.ctx());
        // Before the first scan is done there is nothing to say yet, not even that there are no packs.
        let (loaded, packs) = (listing.is_some(), listing.unwrap_or_default());
        let active = self.settings.active_icon_pack.clone();
        let (mut new, mut clear, mut refresh, mut used, mut edit, mut delete) = (false, false, false, None, None, None);
        // The button that opens a window or prompt, to give the focus back to.
        let (mut opener, mut new_id) = (None, None);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(widgets::heading(tl!("Icon packs"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let new_button = widgets::button(ui, tl!("New pack"), Kind::Primary, 100.0);
                new = new_button.clicked();
                new_id = Some(new_button.id);
                if new {
                    opener = Some(new_button.id);
                }
                if active.is_some() {
                    clear = widgets::button(ui, tl!("Clear pack"), Kind::Secondary, 100.0).clicked();
                }
                let name = format!("{} · {}", tl!("Refresh"), tl!("Icon packs"));
                refresh = widgets::labelled_button(ui, tl!("Refresh"), &name, Kind::Secondary, 100.0).clicked();
            });
        });
        ui.add_space(10.0);
        // Use, Edit, Delete in reading order, at the right edge: a right-to-left layout
        // would put Delete first in the keyboard order.
        let labels = [tl!("Use"), tl!("Edit"), tl!("Delete")];
        let widths = labels.map(|label| widgets::button_width(ui, label, 70.0));
        let gap = ui.spacing().item_spacing.x;
        let total = widths.iter().sum::<f32>() + gap * 2.0;
        let button_h = crate::density::control_h(ui).max(ui.spacing().interact_size.y);
        rows_card(ui, |ui| {
            if loaded && packs.is_empty() {
                ui.add_space(14.0);
                ui.label(RichText::new(tl!("No icon packs yet")).color(t.muted));
                ui.add_space(14.0);
            }
            for pack in packs {
                let is_active = active.as_deref() == Some(pack.name.as_str());
                let row_h = crate::settings_dialog::row_scaled(ui, ROW_H);
                // The name ends where the buttons start. When that leaves it too little, the buttons
                // get a line of their own under it.
                let narrow = ui.available_width() - total - gap < NAME_MIN_W;
                let height = if narrow { row_h + button_h + 6.0 } else { row_h };
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
                let text = if narrow {
                    egui::Rect::from_min_size(rect.min, vec2(rect.width(), row_h))
                } else {
                    egui::Rect::from_min_max(rect.min, egui::pos2(rect.right() - total - gap, rect.bottom()))
                };
                let mut line =
                    ui.new_child(egui::UiBuilder::new().id_salt(&pack.name).max_rect(text).layout(egui::Layout::left_to_right(egui::Align::Center)));
                line.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add_space(10.0);
                    ui.add(egui::Label::new(RichText::new(&pack.name).strong()).truncate());
                    ui.horizontal(|ui| {
                        let count = crate::i18n::tn(pack.apps.len() as u64, "{n} app", "{n} apps");
                        ui.label(RichText::new(count).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
                        // The state is a word, not only a colour.
                        if is_active {
                            ui.label(RichText::new(tl!("Active")).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.accent_ink));
                        }
                    });
                });
                let top = if narrow { rect.bottom() - button_h - 4.0 } else { rect.center().y - button_h / 2.0 };
                let buttons = egui::Rect::from_min_size(egui::pos2((rect.right() - total).max(rect.left()), top), vec2(total, button_h));
                let mut controls = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt((&pack.name, "buttons"))
                        .max_rect(buttons)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                let name = |verb: &str| format!("{verb} · {}", pack.name);
                if controls
                    .add_enabled_ui(!is_active, |ui| widgets::labelled_button(ui, labels[0], &name(labels[0]), Kind::Secondary, widths[0]))
                    .inner
                    .clicked()
                {
                    used = Some(pack.name.clone());
                }
                let edit_button = widgets::labelled_button(&mut controls, labels[1], &name(labels[1]), Kind::Secondary, widths[1]);
                if edit_button.clicked() {
                    edit = Some(pack.name.clone());
                    opener = Some(edit_button.id);
                }
                let delete_button = widgets::labelled_button(&mut controls, labels[2], &name(labels[2]), Kind::Secondary, widths[2]);
                if delete_button.clicked() {
                    delete = Some(pack.name.clone());
                    opener = Some(delete_button.id);
                }
                row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
            }
        });
        ui.add_space(14.0);
        let ctx = ui.ctx().clone();
        self.icon_packs_ui.new_button = new_id;
        if let Some(opener) = opener {
            self.icon_packs_ui.opened_by(opener);
        }
        if refresh {
            // Packs placed by hand and changed pictures show: ask the host again for both.
            self.icon_packs_ui.forget();
            // A pack folder removed by hand is no longer picked or pinned, as after a delete in the launcher.
            let gone = self.missing_packs(host);
            self.after_pack_change(&ctx, host, &gone.iter().map(String::as_str).collect::<Vec<_>>());
        }
        if new {
            self.icon_packs_ui.window = Some(PackWindow::create());
        }
        if let Some(name) = edit {
            self.icon_packs_ui.window = Some(PackWindow::edit(&name));
        }
        if delete.is_some() {
            self.icon_packs_ui.confirm_delete = delete;
        }
        if let Some(name) = used {
            self.use_icon_pack(&ctx, host, Some(&name));
        }
        if clear {
            self.use_icon_pack(&ctx, host, None);
        }
    }
}
