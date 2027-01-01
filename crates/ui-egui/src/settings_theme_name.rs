//! Settings > Appearance > Customize: Save as new asks for the new theme's name before it saves, from
//! the save bar and from the question about unsaved changes (`settings_theme_save`).
//!
//! Invariants: nothing is saved before Save or Enter here. Cancel, Escape and a click outside go back
//! to where Save as new was clicked, with the changes kept. The field has the keyboard when it opens,
//! with the suggested name selected, so typing replaces it. An empty name cannot be saved.

use crate::controls::Controls as _;
use craft_theme::ThemeDef;
use egui::Ui;
use egui::text::{CCursor, CCursorRange};

use crate::app::LauncherUi;
use crate::theme::{self, Tokens};
use crate::theme_builder::Answer;
use crate::widgets::{self, Kind};

/// The pop-up's width, where the window has the room.
const NAME_W: f32 = 420.0;

/// The name being typed for a new theme.
pub(crate) struct Naming {
    name: String,
    /// The field has had the keyboard since the pop-up opened.
    opened: bool,
    /// What had the keyboard before, to have it back on Cancel.
    back: Option<egui::Id>,
}

impl LauncherUi {
    /// Asks for the name of the theme that Save as new makes from `shown`.
    pub(crate) fn ask_theme_name(&mut self, ui: &Ui, shown: &ThemeDef) {
        let name = self.new_theme_name(shown);
        self.theme_build.naming = Some(Naming { name, opened: false, back: ui.memory(|m| m.focused()) });
        ui.ctx().request_repaint();
    }

    /// The pop-up, while a name is asked for. Gives how the save went, once it was sent.
    pub(crate) fn theme_name_ask(&mut self, ui: &mut Ui) -> Option<Result<(), String>> {
        let mut naming = self.theme_build.naming.take()?;
        let shown = self.theme_to_edit(ui.ctx().theme() == egui::Theme::Dark)?;
        if !self.theme_has_unsaved_changes() {
            // They went while the pop-up was open: the theme was deleted in another app.
            return None;
        }
        let t = Tokens::get(ui.ctx());
        let field_id = egui::Id::unique("theme-new-name");
        let (mut save, mut cancel) = (false, false);
        let modal = crate::sheet::modal(egui::Id::unique("theme-name-ask")).frame(crate::sheet::frame(&t).inner_margin(theme::PAD as i8));
        let response = modal.show(ui.ctx(), |ui| {
            ui.set_width(NAME_W.min((ui.ctx().content_rect().width() - 80.0).max(0.0)));
            ui.caption(widgets::heading(tl!("Name your theme"), theme::DIALOG_TITLE, t.ink_strong));
            ui.add_space(10.0);
            let field = ui.add(egui::TextEdit::singleline(&mut naming.name).id(field_id).desired_width(f32::INFINITY));
            let field = field.accessible_name(tl!("Theme name"));
            if !naming.opened {
                field.request_focus();
                // After the field is drawn: drawn without the keyboard, it drops its selection.
                let mut state = egui::text_edit::TextEditState::load(ui.ctx(), field_id).unwrap_or_default();
                let all = CCursorRange::two(CCursor::new(0), CCursor::new(naming.name.chars().count()));
                state.cursor.set_char_range(Some(all));
                state.store(ui.ctx(), field_id);
                naming.opened = true;
            }
            let ready = !naming.name.trim().is_empty() && !self.suite.is_saving();
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(14.0);
            ui.horizontal_wrapped(|ui| {
                // Named for the theme, so neither is the same control as one behind the pop-up.
                let button = |ui: &mut Ui, on: bool, label: &str, kind: Kind| {
                    let spoken = format!("{label} · {}", tl!("Name your theme"));
                    ui.add_enabled_ui(on, |ui| widgets::labelled_button(ui, label, &spoken, kind, 0.0)).inner.clicked()
                };
                cancel = button(ui, true, tl!("Cancel"), Kind::Secondary);
                save = button(ui, ready, tl!("Save"), Kind::Primary) || (ready && enter);
            });
        });
        // Escape goes back one step, and Settings behind stays open.
        let escaped = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if save {
            self.theme_build.new_name = Some(naming.name.trim().to_owned());
            let done = if self.theme_build.asking.is_some() {
                self.answer_theme_ask(Answer::SaveAsNew, Some(&shown))
            } else {
                self.save_theme(&shown, true)
            };
            self.theme_build.new_name = None;
            return Some(done);
        }
        if cancel || escaped || response.should_close() {
            if let Some(back) = naming.back {
                ui.memory_mut(|m| m.request_focus(back));
            }
            return None;
        }
        self.theme_build.naming = Some(naming);
        None
    }
}
