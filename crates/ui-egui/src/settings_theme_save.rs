//! Settings > Appearance > Theme: the builder's one save bar, and the question it asks when
//! another theme is chosen with changes unsaved.
//!
//! The bar is a card under the builder's sections: the theme's name and whether it has unsaved
//! changes, what Save can do for this theme, how the last save went, then Restore defaults,
//! Discard, Save as new and Save.
//!
//! Invariants: nothing is written before a click on Save or Save as new, here or in the question.
//! Save is off for a built-in theme, and the bar says so in words, not only by the button. The
//! status is announced as it changes. The question takes the keyboard to Cancel when it opens,
//! and Escape answers Cancel without closing Settings behind it.

use craft_theme::ThemeDef;
use egui::{RichText, Ui};

use crate::app::LauncherUi;
use crate::settings_dialog::{NAME_HELP_GAP, ROW_PAD, note, scaled};
use crate::settings_general::rows_card;
use crate::theme::{self, Tokens};
use crate::theme_builder::Answer;
use crate::theme_suite::{Saved, Scope, ThemeSource};
use crate::widgets::{self, Kind};

/// The question's width, where the window has the room.
const ASK_W: f32 = 460.0;

/// What a click in the bar asked for.
#[derive(Clone, Copy)]
enum Act {
    Restore,
    Discard,
    Save { as_new: bool },
}

impl LauncherUi {
    /// The name the bar and the question show: the draft's, the person's own theme's, or the
    /// built-in choice's.
    pub(crate) fn theme_name_shown(&self) -> String {
        if let Some(draft) = self.suite.draft() {
            return draft.name.clone();
        }
        let pick = self.theme_pick();
        let own = pick.own.as_deref().and_then(|id| craft_theme::ThemeId::parse_user(id).ok()).and_then(|id| self.suite.theme(&id));
        // A library theme's name is its author's, not translated.
        own.map_or_else(|| pick.source.label().to_owned(), |theme| theme.name)
    }

    /// The save bar. `shown` is the theme the editor works on; without one there is nothing to
    /// make a new theme from.
    pub(crate) fn theme_save_bar(&mut self, ui: &mut Ui, shown: Option<&ThemeDef>) {
        let t = Tokens::get(ui.ctx());
        let unsaved = self.theme_has_unsaved_changes();
        let saving = self.suite.is_saving();
        let built_in = self.theme_pick().source != ThemeSource::Mine;
        let name = self.theme_name_shown();
        let error = ui.data(|d| d.get_temp::<String>(crate::settings_theme_editor::error_id()));
        let notice = match self.suite.notice() {
            Some(Ok(Saved { scope: Scope::Launcher, .. })) => {
                Some((tl!("Saved to your themes and shown in the launcher. Open it in ThemeCraft to edit the rest.").to_owned(), t.muted))
            }
            Some(Ok(Saved { scope: Scope::AllApps, .. })) => Some((tl!("Saved to your themes and shown in every Craft app.").to_owned(), t.muted)),
            Some(Err(error)) => Some((error.clone(), t.bad)),
            None => None,
        };
        let mut act = None;
        rows_card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = NAME_HELP_GAP;
            ui.add_space(ROW_PAD);
            ui.horizontal_wrapped(|ui| {
                ui.strong(&name);
                let state = if saving {
                    tl!("Saving…")
                } else if unsaved {
                    tl!("Unsaved changes")
                } else {
                    tl!("No changes")
                };
                let ink = if unsaved { t.accent_ink } else { t.muted };
                let state = ui.label(RichText::new(state).size(scaled(ui, 12.0)).color(ink));
                // Announced as it changes: the keyboard is on the control that changed it.
                ui.ctx().accesskit_node_builder(state.id, |node| node.set_live(egui::accesskit::Live::Polite));
            });
            if built_in {
                note(ui, tl!("Built-in themes cannot be changed. Save as new makes a theme of your own."));
                if self.settings.theme_layout_is_overridden() {
                    note(ui, tl!("Card or logo changes saved earlier still show. Restore defaults removes them."));
                }
            } else {
                note(ui, tl!("Save changes this theme of yours. Save as new makes another."));
            }
            for (text, ink) in error.map(|error| (error, t.bad)).into_iter().chain(notice) {
                ui.add(egui::Label::new(RichText::new(text).size(scaled(ui, 12.0)).color(ink)).wrap());
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let mut button = |ui: &mut Ui, on: bool, label: &str, kind: Kind, does: Act| {
                    if ui.add_enabled_ui(on, |ui| widgets::button(ui, label, kind, 0.0)).inner.clicked() {
                        act = Some(does);
                    }
                };
                button(ui, self.theme_can_restore() && !saving, tl!("Restore defaults"), Kind::Secondary, Act::Restore);
                button(ui, unsaved && !saving, tl!("Discard"), Kind::Secondary, Act::Discard);
                button(ui, shown.is_some() && !saving, tl!("Save as new"), Kind::Secondary, Act::Save { as_new: true });
                button(ui, self.theme_can_save(), tl!("Save"), Kind::Primary, Act::Save { as_new: false });
            });
            ui.add_space(ROW_PAD);
        });
        let done = match act {
            None => return,
            Some(Act::Restore) => {
                self.restore_theme_defaults();
                Ok(())
            }
            Some(Act::Discard) => {
                self.discard_theme_changes();
                Ok(())
            }
            Some(Act::Save { as_new }) => shown.map_or(Ok(()), |shown| self.save_theme(shown, as_new)),
        };
        note_error(ui, done);
    }

    /// The question asked when another theme is chosen with changes unsaved: save them, as a new
    /// theme or (a theme of the person's own) over it, discard them, or stay.
    pub(crate) fn theme_ask(&mut self, ui: &mut Ui, shown: Option<&ThemeDef>) {
        if self.theme_build.asking.is_none() {
            return;
        }
        let t = Tokens::get(ui.ctx());
        let name = self.theme_name_shown();
        let can_save = self.theme_can_save();
        let saving = self.suite.is_saving();
        let opened = egui::Id::unique("theme-ask-opened");
        let first = !ui.data(|d| d.get_temp::<bool>(opened).unwrap_or(false));
        let mut answer = None;
        let modal = crate::sheet::modal(egui::Id::unique("theme-ask")).frame(crate::sheet::frame(&t).inner_margin(theme::PAD as i8));
        let response = modal.show(ui.ctx(), |ui| {
            ui.set_width(ASK_W.min(ui.ctx().content_rect().width() - 80.0));
            ui.label(widgets::heading(tl!("Save your theme changes?"), theme::DIALOG_TITLE, t.ink_strong));
            ui.add_space(6.0);
            let text =
                crate::i18n::fmt(tl!("{name} has changes that are not saved. Choosing another theme without saving drops them."), &[("name", &name)]);
            ui.add(egui::Label::new(RichText::new(text).color(t.muted)).wrap());
            ui.add_space(14.0);
            ui.horizontal_wrapped(|ui| {
                // Each is named for the theme, so it is not the same control as the save bar's.
                let button = |ui: &mut Ui, on: bool, label: &str, kind: Kind| {
                    ui.add_enabled_ui(on, |ui| widgets::labelled_button(ui, label, &format!("{label} · {name}"), kind, 0.0)).inner
                };
                let cancel = button(ui, true, tl!("Cancel"), Kind::Secondary);
                if first {
                    // The tile that was clicked is behind the question: the safe answer takes the keyboard.
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    answer = Some(Answer::Cancel);
                }
                if button(ui, !saving, tl!("Discard"), Kind::Secondary).clicked() {
                    answer = Some(Answer::Discard);
                }
                let new_kind = if can_save { Kind::Secondary } else { Kind::Primary };
                if button(ui, shown.is_some() && !saving, tl!("Save as new"), new_kind).clicked() {
                    answer = Some(Answer::SaveAsNew);
                }
                if can_save && button(ui, true, tl!("Save"), Kind::Primary).clicked() {
                    answer = Some(Answer::Save);
                }
            });
        });
        // Escape or a click outside answers Cancel, and Settings behind stays open.
        let escaped = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if answer.is_none() && (escaped || response.should_close()) {
            answer = Some(Answer::Cancel);
        }
        ui.data_mut(|d| d.insert_temp(opened, answer.is_none()));
        if let Some(answer) = answer {
            let done = self.answer_theme_ask(answer, shown);
            note_error(ui, done);
        }
    }
}

/// Keeps a refusal for the bar to show, or clears the last one.
fn note_error(ui: &Ui, done: Result<(), String>) {
    let id = crate::settings_theme_editor::error_id();
    ui.data_mut(|d| match done {
        Ok(()) => d.remove::<String>(id),
        Err(error) => {
            d.insert_temp(id, error);
        }
    });
}
