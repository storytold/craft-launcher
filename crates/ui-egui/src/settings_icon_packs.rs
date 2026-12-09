//! Settings > Icon packs: the style the Craft Apps' icons wear, the imported packs, and the
//! buttons to import, edit and remove one.

use artcraft_launcher_core::protocol::Command;
use artcraft_launcher_core::{IconStyle, icons};
use egui::{RichText, Ui};

use crate::app::{FocusTarget, LauncherUi};
use crate::i18n::fmt;
use crate::settings_dialog::note;
use crate::sheet;
use crate::theme::Tokens;
use crate::widgets::{self, Cell, Kind};

impl LauncherUi {
    /// The Craft Apps' icons, in the launcher and on the desktop alike: one style for every app,
    /// and the way back to it once single apps were given their own (an installed app's menu).
    pub(crate) fn settings_icon_styles(&mut self, ui: &mut Ui) {
        let mut icon_choice = self.settings.icon_style.clone();
        let labels: Vec<(IconStyle, std::borrow::Cow<'static, str>)> = IconStyle::all()
            .into_iter()
            .map(|style| {
                let label = crate::icons::icon_style_label(&style);
                (style, label)
            })
            .collect();
        let styles: Vec<(IconStyle, Cell)> = labels.iter().map(|(style, label)| (style.clone(), Cell { label, tip: label, count: None })).collect();
        sheet::panel(ui, tl!("Icon packs"), |ui| {
            // Rows of whole cells: with up to 32 imported packs one row would pass the panel.
            let room = ui.available_width();
            for row in widgets::cell_rows(room, &styles.iter().map(|(_, cell)| widgets::cell_width(ui, cell)).collect::<Vec<_>>()) {
                ui.horizontal(|ui| {
                    widgets::cells(ui, &mut icon_choice, &styles[row]);
                });
            }
            self.settings_pack_actions(ui, &icon_choice);
            if self.settings.has_icon_overrides() {
                ui.add_space(6.0);
                if widgets::button(ui, tl!("Use for every app"), Kind::Secondary, 0.0).clicked() {
                    self.settings.use_for_every_app();
                }
            }
            note(ui, tl!("Apps without an ArtCraft alternate keep their own icon."));
            if self.caps.import_icon_packs {
                ui.add_space(6.0);
                let import = widgets::button(ui, tl!("Import icon pack…"), Kind::Secondary, 0.0);
                self.take_focus(ui, &import, FocusTarget::Import);
                if import.clicked() {
                    self.icon_import.open();
                    self.dialog = Some(crate::app::Dialog::IconPackImport);
                }
            }
        });
        self.settings.icon_style = icon_choice;
    }

    /// "Edit…" and "Remove…" for the chosen style while it is an imported pack, or the question
    /// that comes before a removal: "Keep pack" (focused first) or "Remove pack"; Escape means
    /// Keep and does not close Settings. Both buttons wait while a removal of the pack is on its
    /// way.
    fn settings_pack_actions(&mut self, ui: &mut Ui, style: &IconStyle) {
        let pack = match style {
            IconStyle::Pack(id) if self.caps.import_icon_packs && icons::pack(id).is_some_and(|p| p.is_imported()) => Some(&**id),
            _ => None,
        };
        let Some(pack) = pack else {
            // No such buttons now: a focus that was meant for them has nowhere to go.
            if matches!(self.focus_return, Some(FocusTarget::Edit | FocusTarget::Remove | FocusTarget::Keep)) {
                self.focus_return = None;
            }
            self.icon_removal_ask = None;
            return;
        };
        let removing = self.pack_removals.iter().any(|(_, sent)| sent == pack);
        if removing || self.icon_removal_ask.as_ref().is_some_and(|ask| ask != pack) {
            self.icon_removal_ask = None;
        }
        ui.add_space(6.0);
        if self.icon_removal_ask.is_some() {
            let t = Tokens::get(ui.ctx());
            let name = icons::label(pack).map(std::borrow::Cow::into_owned).unwrap_or_default();
            ui.add(
                egui::Label::new(
                    RichText::new(fmt(tl!("Remove {name}? Apps that use it go back to the default icon."), &[("name", &name)])).color(t.ink),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let keep = widgets::button(ui, tl!("Keep pack"), Kind::Secondary, 110.0);
                // The question just opened: its safe answer takes focus.
                self.take_focus(ui, &keep, FocusTarget::Keep);
                let remove = widgets::button(ui, tl!("Remove pack"), Kind::Danger, 110.0);
                // Escape answers Keep; the question, not Settings, takes it.
                let escaped = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                if keep.clicked() || escaped {
                    self.icon_removal_ask = None;
                    self.focus_return = Some(FocusTarget::Remove);
                }
                if remove.clicked() {
                    let request = self.icon_import.next_request();
                    self.pack_removals.push((request, pack.to_string()));
                    self.act_command(Command::RemoveIconPack { request, pack: pack.to_string() });
                    self.icon_removal_ask = None;
                    self.focus_return = Some(FocusTarget::Import);
                }
            });
            return;
        }
        ui.horizontal(|ui| {
            let edit = ui.add_enabled_ui(!removing, |ui| widgets::button(ui, tl!("Edit…"), Kind::Secondary, 0.0)).inner;
            self.take_focus(ui, &edit, FocusTarget::Edit);
            if edit.clicked() {
                self.icon_import.open_edit(pack.to_string());
                self.dialog = Some(crate::app::Dialog::IconPackImport);
            }
            let remove = ui.add_enabled_ui(!removing, |ui| widgets::button(ui, tl!("Remove…"), Kind::Secondary, 0.0)).inner;
            self.take_focus(ui, &remove, FocusTarget::Remove);
            if remove.clicked() {
                self.icon_removal_ask = Some(pack.to_string());
                // Next frame the question is there and Keep takes focus.
                self.focus_return = Some(FocusTarget::Keep);
            }
        });
    }

    /// Gives `button` the focus that waits for `target`. Never in the frame of a click: egui gives
    /// focus up to the clicked spot then, and "Remove pack" hands focus on in the frame it is
    /// clicked. The focus waits for the next frame instead.
    fn take_focus(&mut self, ui: &Ui, button: &egui::Response, target: FocusTarget) {
        if self.focus_return != Some(target) || ui.input(|i| i.pointer.any_click()) {
            return;
        }
        self.focus_return = None;
        button.request_focus();
    }
}
