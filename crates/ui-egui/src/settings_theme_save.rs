//! Settings > Appearance > Theme: the builder's one save bar, and the question it asks when
//! another theme is chosen, or Appearance is left, with changes unsaved.
//!
//! The bar stays below the scrolling preview column or, on narrow windows, below
//! the single scrolling page. It is drawn only while it has
//! something to say or do (Jeremy, 18/12/2026: idle, it repeated the Themes gallery). With unsaved
//! changes it shows the theme's name, "Unsaved changes", then Discard and Save as new, and Save
//! too on a theme of the person's own. While there are changes to save, the card is marked in
//! the accent and Customize has a dot in the side menu (`settings_nav`), so the bar is found. Restore defaults is there, alone if nothing is unsaved, only while a built-in
//! theme shows a layout an older launcher saved for it. After a save the bar stays as one line
//! that says how it went, with no buttons.
//!
//! Invariants: nothing is written before a click on Save or Save as new, here or in the question.
//! A built-in theme has no Save button, in the bar or the question. No button is drawn that can
//! never be pressed in the state shown; one is off only while a save is in flight. The status and
//! the save's outcome are announced as they change. The question takes the keyboard to Cancel
//! when it opens, and Escape answers Cancel without closing Settings behind it. A save from the
//! question that fails leaves it open with the reason in it.
//!
//! shortcut: when Discard or a save takes the bar away, the keyboard's place goes with its button
//! and nothing says "No changes". Give the focus a place to land if people report it.

use crate::controls::Controls as _;
use craft_theme::ThemeDef;
use egui::{RichText, Ui};

use crate::app::LauncherUi;
use crate::settings_dialog::{NAME_HELP_GAP, context_card_under, note, scaled};
use crate::theme::{self, Tokens};
use crate::theme_builder::{Answer, Next};
use crate::theme_suite::{Saved, Scope, ThemeSource};
use crate::widgets::{self, Kind};

/// The question's width, where the window has the room.
const ASK_W: f32 = 460.0;
/// How long the bar takes to arrive with the first change.
const ARRIVE_SECS: f32 = 0.3;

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
        let name = self.theme_name_shown();
        let error = ui.data(|d| d.get_temp::<String>(crate::settings_theme_editor::error_id()));
        let notice = match self.suite.notice() {
            Some(Ok(Saved { scope: Scope::Launcher, .. })) if self.suite.keeps_themes() => {
                Some((tl!("Saved to your themes and shown in the launcher. Open it in ThemeCraft to edit the rest.").to_owned(), t.muted))
            }
            // An in-memory library reaches no other app: ThemeCraft never lists the theme.
            Some(Ok(Saved { scope: Scope::Launcher, .. })) => Some((tl!("Saved to your themes and shown in the launcher.").to_owned(), t.muted)),
            Some(Ok(Saved { scope: Scope::AllApps, .. })) => Some((tl!("Saved to your themes and shown in every Craft app.").to_owned(), t.muted)),
            Some(Err(error)) => Some((error.clone(), t.bad)),
            None => None,
        };
        let said: Vec<_> = error.map(|error| (error, t.bad)).into_iter().chain(notice).collect();
        let draft = self.theme_has_unsaved_changes() || self.suite.is_saving();
        // The card arrives once, with the first change: 0 to 1. At once where motion is reduced.
        let time = if ui.style().animation_time > 0.0 { ARRIVE_SECS } else { 0.0 };
        let arrived = ui.ctx().animate_bool_with_time(egui::Id::unique("theme-save-bar-arrive"), draft, time);
        if !draft && !self.theme_can_restore() && said.is_empty() {
            return;
        }
        // The gap comes with the bar: left under the preview alone, it made the column scroll by
        // its own height.
        ui.add_space(crate::density::block_gap(ui));
        let mut act = None;
        // The column's own card, as the preview above it, under the theme's name. With changes to
        // save it is marked in the accent, as a card under the pointer is, so it is not taken for
        // more of the preview: it fades in, its rule grows and its wash settles from twice as strong.
        ui.scope(|ui| {
            if draft {
                ui.multiply_opacity((2.0 * arrived).min(1.0));
            }
            // A wrapping name can push the actions below the pinned column.
            let title = crate::controls::Caption::new(widgets::heading(&name, scaled(ui, 15.0), t.ink)).truncate();
            let (rect, under) = context_card_under(ui, title, 0.0, |ui| act = self.theme_save_rows(ui, shown, said));
            if draft {
                ui.painter().set(under, crate::card_style::accent_shapes(&t, rect, t.accent, 2.0 - arrived, arrived));
            }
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
            Some(Act::Save { as_new: true }) => {
                if let Some(shown) = shown {
                    self.ask_theme_name(ui, shown);
                }
                Ok(())
            }
            Some(Act::Save { as_new: false }) => shown.map_or(Ok(()), |shown| self.save_theme(shown, false)),
        };
        note_error(ui, done);
    }

    /// What the bar's card holds under the theme's name: the status, the notes, `said` (a refusal,
    /// how the last save went), and the buttons that apply. Gives the button that was clicked.
    fn theme_save_rows(&self, ui: &mut Ui, shown: Option<&ThemeDef>, said: Vec<(String, egui::Color32)>) -> Option<Act> {
        let t = Tokens::get(ui.ctx());
        let (unsaved, saving) = (self.theme_has_unsaved_changes(), self.suite.is_saving());
        let (draft, restorable) = (unsaved || saving, self.theme_can_restore());
        // Save is drawn only where it can write. It stays, off, while a save is in flight, so the
        // row does not jump.
        let save = self.theme_pick().source == ThemeSource::Mine && (self.theme_can_save() || saving);
        let mut act = None;
        ui.spacing_mut().item_spacing.y = NAME_HELP_GAP;
        // Announced as it changes: the keyboard is on the control that changed it.
        let live = |ui: &Ui, said: &egui::Response| {
            ui.ctx().accesskit_node_builder(said.id, |node| node.set_live(egui::accesskit::Live::Polite));
        };
        if draft {
            let state = if saving { tl!("Saving…") } else { tl!("Unsaved changes") };
            let ink = if unsaved { t.accent_ink } else { t.muted };
            let state = ui.caption(RichText::new(state).size(scaled(ui, 12.0)).color(ink));
            live(ui, &state);
        }
        if restorable {
            note(ui, tl!("Card, spacing or logo changes saved earlier still show. Restore defaults removes them."));
        }
        if save {
            note(ui, tl!("Save changes this theme of yours. Save as new makes another."));
        }
        if !self.suite.keeps_themes() {
            note(ui, tl!("Themes saved here are not kept. They last until the launcher is closed or reloaded."));
        }
        let gone = self
            .theme_was_deleted_elsewhere()
            .then(|| (tl!("This theme was deleted in another Craft app. Save as new keeps your changes.").to_owned(), t.ink));
        for (text, ink) in gone.into_iter().chain(said) {
            let line = ui.add(crate::controls::Caption::new(RichText::new(text).size(scaled(ui, 12.0)).color(ink)).wrap());
            live(ui, &line);
        }
        if draft || restorable {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let mut button = |ui: &mut Ui, on: bool, label: &str, kind: Kind, does: Act| {
                    if ui.add_enabled_ui(on, |ui| widgets::button(ui, label, kind, 0.0)).inner.clicked() {
                        act = Some(does);
                    }
                };
                if restorable {
                    button(ui, !saving, tl!("Restore defaults"), Kind::Secondary, Act::Restore);
                }
                if draft {
                    button(ui, !saving, tl!("Discard"), Kind::Secondary, Act::Discard);
                    // The one way to keep a change to a built-in theme, so it leads there.
                    let kind = if save { Kind::Secondary } else { Kind::Primary };
                    button(ui, shown.is_some() && !saving, tl!("Save as new"), kind, Act::Save { as_new: true });
                }
                if save {
                    button(ui, self.theme_can_save(), tl!("Save"), Kind::Primary, Act::Save { as_new: false });
                }
            });
        }
        act
    }

    /// The question asked when another theme is chosen, or Appearance is left, with changes
    /// unsaved: save them, as a new theme or (a theme of the person's own) over it, discard them,
    /// or stay.
    pub(crate) fn theme_ask(&mut self, ui: &mut Ui) {
        let opened = egui::Id::unique("theme-ask-opened");
        let was_naming = self.theme_build.naming.is_some();
        if let Some(done) = self.theme_name_ask(ui) {
            note_error(ui, done);
        }
        if was_naming {
            // Wait for the next frame before showing the unsaved-changes question again so an
            // outside click that closed the name pop-up cannot dismiss the question too, and keep
            // `opened` so any save refusal from the name pop-up is not cleared on return.
            if self.theme_build.naming.is_none() && self.theme_build.asking.is_some() {
                ui.ctx().request_repaint();
            } else if self.theme_build.asking.is_none() {
                ui.data_mut(|d| d.remove::<bool>(opened));
            }
            return;
        }
        // The name is asked for in this question's place, and Cancel there comes back to it.
        let Some(next) = self.theme_build.asking.clone().filter(|_| self.theme_build.naming.is_none()) else {
            ui.data_mut(|d| d.remove::<bool>(opened));
            return;
        };
        // The theme the saves work on.
        let shown = self.theme_to_edit(ui.ctx().theme() == egui::Theme::Dark);
        let shown = shown.as_deref();
        let drops = match next {
            Next::Theme(_) => tl!("{name} has changes that are not saved. Choosing another theme without saving drops them."),
            Next::Leave(_) | Next::Header(_) => tl!("{name} has changes that are not saved. Leaving without saving drops them."),
        };
        let t = Tokens::get(ui.ctx());
        let name = self.theme_name_shown();
        let can_save = self.theme_can_save();
        let saving = self.suite.is_saving();
        let first = !ui.data(|d| d.get_temp::<bool>(opened).unwrap_or(false));
        if first {
            // A refusal the save bar showed earlier is not this question's.
            note_error(ui, Ok(()));
        }
        let error = self.theme_build.ask_error.clone().or_else(|| ui.data(|d| d.get_temp::<String>(crate::settings_theme_editor::error_id())));
        let mut answer = None;
        let modal = crate::sheet::modal(egui::Id::unique("theme-ask")).frame(crate::sheet::frame(&t).inner_margin(theme::PAD as i8));
        let response = modal.show(ui.ctx(), |ui| {
            ui.set_width(ASK_W.min(ui.ctx().content_rect().width() - 80.0));
            ui.caption(widgets::heading(tl!("Save your theme changes?"), theme::DIALOG_TITLE, t.ink_strong));
            ui.add_space(6.0);
            let text = crate::i18n::fmt(drops, &[("name", &name)]);
            ui.add(crate::controls::Caption::new(RichText::new(text).color(t.muted)).wrap());
            // A save that failed leaves the question open, and says why here: the save bar is on
            // another page. Announced as it appears.
            if let Some(error) = &error {
                ui.add_space(6.0);
                let line = ui.add(crate::controls::Caption::new(RichText::new(error).color(t.bad)).wrap());
                ui.ctx().accesskit_node_builder(line.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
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
        ui.data_mut(|d| d.insert_temp(opened, answer.is_none() || matches!(answer, Some(Answer::SaveAsNew))));
        if let (Some(Answer::SaveAsNew), Some(shown)) = (answer, shown) {
            self.ask_theme_name(ui, shown);
        } else if let Some(answer) = answer {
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
