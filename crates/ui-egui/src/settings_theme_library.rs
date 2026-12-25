//! Settings > Appearance > Themes: the chosen theme's row of actions, under the tiles of its group
//! (`settings_theme_tiles`). A built-in theme has Customize. A library theme has Customize, Export
//! (where the shell can save a file), Rename and Delete ([`crate::theme_suite::library`]). Every
//! Craft app shares the library, so a delete asks first, in the row, and a theme every app shows
//! cannot be deleted from here.
//!
//! Invariants: nothing is written before a rename's Save or a delete's second Delete. Export
//! writes only the file the person names in the system's dialog, once the suite has read the
//! theme's file. Opening a
//! rename or a confirm moves the keyboard into it, and closing it moves the keyboard back to the
//! button that opened it; when a delete takes the row away, focus moves to the fallback theme’s
//! Customize button. A row grows to hold every line of its delete question.

use craft_theme::ThemeId;
use egui::{RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::settings_dialog::{row_scaled, scaled};
use crate::settings_general::row_divider;
use crate::theme::Tokens;
use crate::theme_suite::ThemeSource;
use crate::theme_suite::library::{LibraryDone, OwnTheme};
use crate::widgets::{self, Kind};

/// The height of one theme's row.
const ROW_H: f32 = 56.0;
/// The row buttons' widths.
const BUTTON_W: f32 = 84.0;
/// The space above and below a delete question that makes its row grow.
const ASK_PAD: f32 = 8.0;

/// What one row is doing, kept between frames: renaming (with the name typed so far) or asking
/// whether to delete.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Open {
    Rename { id: String, name: String },
    Delete { id: String },
}

fn open_id() -> egui::Id {
    egui::Id::unique("theme-library-open")
}

fn leaving_id() -> egui::Id {
    egui::Id::unique("theme-library-leaving")
}

/// What a delete on its way does this frame, as `(settled, taken)`. `leaving` is the theme a
/// delete was sent for from its row, `shown` the theme the launcher shows on its own. `settled`:
/// the mark goes. `taken`: the delete took the theme, so the keyboard moves to the row shown in
/// its place. A mark that went while the theme was still in the library never moves the keyboard
/// afterwards: the next frame has no `leaving`.
fn leaving_step(leaving: Option<&str>, in_library: bool, shown: Option<&str>, busy: bool) -> (bool, bool) {
    let Some(id) = leaving else { return (false, false) };
    let taken = !in_library;
    (taken || shown != Some(id) || !busy, taken)
}

impl LauncherUi {
    /// Follows a delete, made here or in another Craft app: a launcher that showed the deleted
    /// theme on its own follows the suite again.
    ///
    /// A delete made here was confirmed with the theme's changes in view, and takes them. Another
    /// app's delete was not: every unsaved change stays, a draft over Match suite that Save as
    /// new makes a theme of, and the save bar says what happened.
    pub(crate) fn apply_deleted_theme(&mut self) {
        if let Some(id) = self.suite.take_added() {
            self.settings.installed_themes.insert(id.as_str().to_owned());
            self.pick_theme(crate::theme_builder::ThemePick::own(&id));
        }
        if let Some(id) = self.suite.take_deleted() {
            // A colour draft still here is of another theme (a copy a failed Save as new left),
            // or was changed after the delete was confirmed.
            let keep = self.suite.draft().is_some();
            self.stop_showing_theme(&id, keep);
        }
        // Another app's delete sends no answer here: the library no longer has the theme.
        let own = self.settings.own_theme.as_deref().and_then(|id| ThemeId::parse_user(id).ok());
        if let Some(id) = own.filter(|id| self.suite.has_gone(id)) {
            // A draft saved and only waiting for its theme to load has no change to lose.
            if !self.suite.draft_is_unsaved() && self.suite.draft().is_some_and(|draft| draft.id == id) {
                self.suite.set_draft(None);
            }
            let keep = self.theme_has_unsaved_changes();
            if self.stop_showing_theme(&id, keep) {
                self.theme_deleted_elsewhere(keep);
            }
        }
        // A theme added from a file and since deleted in another app is no longer installed.
        let suite = &self.suite;
        self.settings.installed_themes.retain(|id| !ThemeId::parse_user(id).is_ok_and(|id| suite.has_gone(&id)));
    }

    /// Forgets deleted theme `id`. Returns whether it was the theme showing: the launcher then
    /// follows the suite. With `keep`, the cards and logo shown stay as the draft's.
    fn stop_showing_theme(&mut self, id: &ThemeId, keep: bool) -> bool {
        let shown = self.settings.own_theme.as_deref() == Some(id.as_str()) && self.settings.theme_source == ThemeSource::Mine;
        // The cards and logo shown are the draft's to save, whether changed or as the deleted
        // theme had them saved: read before that theme's are forgotten.
        let kept = (shown && keep).then(|| self.theme_layout_shown());
        self.settings.forget_theme_layout(id.as_str());
        self.settings.installed_themes.remove(id.as_str());
        if self.settings.own_theme.as_deref() == Some(id.as_str()) {
            self.settings.own_theme = None;
            if shown {
                // With nothing kept, its unsaved cards and logo go with it: they are not the
                // suite theme's.
                self.keep_theme_layout_draft(kept);
                self.settings.theme_source = ThemeSource::Suite;
            }
        }
        shown
    }

    /// Saves a theme file the suite has read for Export, where the person chooses.
    pub(crate) fn save_exported_theme(&mut self, host: &mut dyn crate::app::Host) {
        let Some((name, bytes)) = self.suite.take_exported() else { return };
        match host.save_theme_file(&name, &bytes) {
            Ok(true) => self.toast(tl!("Theme file saved."), false),
            Ok(false) => {}
            Err(error) => self.toast(crate::i18n::fmt(tl!("The theme file was not saved: {error}"), &[("error", &error)]), true),
        }
    }

    /// The chosen theme's row. `files`: the shell can save a theme file, so Export is offered.
    pub(crate) fn theme_actions(&mut self, ui: &mut Ui, files: bool) {
        let t = Tokens::get(ui.ctx());
        let pick = self.theme_pick();
        let own = pick.own.as_deref().and_then(|id| ThemeId::parse_user(id).ok());
        let themes = self.suite.own_themes();
        // A delete sent from this row marks its theme as leaving. Once the delete has taken the
        // theme, the keyboard that was on its row goes to Customize of the row shown in its
        // place. While the theme is still in the library, the mark goes without moving the
        // keyboard when the delete was refused (nothing is on its way), or when the person chose
        // another theme meanwhile: the keyboard stays where they put it.
        let leaving = ui.data(|d| d.get_temp::<String>(leaving_id()));
        let in_library = leaving.as_deref().is_some_and(|id| themes.iter().any(|theme| theme.id.as_str() == id));
        let (settled, taken) = leaving_step(leaving.as_deref(), in_library, pick.own.as_deref(), self.suite.library_busy());
        if settled {
            ui.data_mut(|d| d.remove::<String>(leaving_id()));
        }
        let Some(theme) = own.and_then(|id| themes.into_iter().find(|theme| theme.id == id)) else {
            self.built_in_actions(ui, &t, taken);
            return;
        };
        // A rename or confirm left open on another theme closes.
        let mut open = ui.data(|d| d.get_temp::<Open>(open_id())).filter(|open| open_target(open) == theme.id.as_str());
        let busy = self.suite.library_busy() || self.suite.is_saving();
        if let Some((id, done)) = self.library_row(ui, &theme, &mut open, busy, files, &t) {
            // A refusal shows in the notice line under the groups.
            let _shown_below = match done {
                Done::Rename(name) => self.suite.rename(&id, &name),
                Done::Delete => {
                    let sent = self.suite.delete(&id);
                    if sent.is_ok() {
                        ui.data_mut(|d| d.insert_temp(leaving_id(), id.as_str().to_owned()));
                    }
                    sent
                }
                Done::Export => self.suite.export(&id),
                Done::Customize => {
                    self.settings_page = crate::settings_nav::SubPage::Customize;
                    Ok(())
                }
            };
        }
        ui.data_mut(|d| match open {
            Some(open) => {
                d.insert_temp(open_id(), open);
            }
            None => d.remove::<Open>(open_id()),
        });
        if files {
            // In view beside Export, not only on hover: what the file leaves behind.
            crate::settings_dialog::note(ui, tl!("Saves this theme as a file to share. Its cards, spacing and logo stay in the launcher."));
        }
    }

    /// A built-in theme's row: its name, what Customize does with it, and Customize. `focus`: a
    /// delete took the theme whose row had the keyboard, so Customize has it now.
    fn built_in_actions(&mut self, ui: &mut Ui, t: &Tokens, focus: bool) {
        let name = self.theme_name_shown();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_scaled(ui, ROW_H)), egui::Sense::hover());
        let mut line =
            ui.new_child(egui::UiBuilder::new().id_salt("built-in-theme").max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let state = if self.theme_has_unsaved_changes() {
            tl!("This theme has unsaved changes. Save or discard them in Customize.")
        } else {
            tl!("Built-in. Customize it, then Save as new makes a theme of your own.")
        };
        names(&mut line, &name, state, t.muted, rect.width() - BUTTON_W - 24.0);
        line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Named for the theme: the side menu has a Customize of its own.
            let label = format!("{} · {name}", tl!("Customize"));
            let customize = widgets::labelled_button(ui, tl!("Customize"), &label, Kind::Secondary, BUTTON_W);
            if focus {
                customize.request_focus();
            }
            if customize.clicked() {
                self.settings_page = crate::settings_nav::SubPage::Customize;
            }
        });
        row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
    }

    /// The line under the groups: what the last rename, delete or add did, or why it was refused.
    pub(crate) fn theme_library_notice(&self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let busy = self.suite.library_busy();
        // Announced as it changes: the keyboard is on the row, not on this line.
        let (text, ink) = match self.suite.library_notice() {
            Some(Err(error)) => (error.clone(), t.bad),
            Some(Ok(LibraryDone::Deleted(_))) => (tl!("Deleted from your themes in every Craft app.").to_owned(), t.muted),
            Some(Ok(LibraryDone::Renamed(_))) => (tl!("Renamed in every Craft app.").to_owned(), t.muted),
            Some(Ok(LibraryDone::Added(_))) => (tl!("Added to the themes of every Craft app.").to_owned(), t.muted),
            // The toast says where the file went.
            Some(Ok(LibraryDone::Exported(_))) => (String::new(), t.muted),
            None if busy => (tl!("Saving…").to_owned(), t.muted),
            None => (String::new(), t.muted),
        };
        if !text.is_empty() {
            ui.add_space(crate::density::block_gap(ui));
            let notice = ui.add(crate::controls::Caption::new(RichText::new(text).size(scaled(ui, 12.0)).color(ink)).wrap());
            ui.ctx().accesskit_node_builder(notice.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
    }

    /// A library theme: its name and where it shows, and its buttons, or the rename field or the
    /// delete confirm when one is open. Returns what the person chose to do.
    fn library_row(&self, ui: &mut Ui, theme: &OwnTheme, open: &mut Option<Open>, busy: bool, files: bool, t: &Tokens) -> Option<(ThemeId, Done)> {
        let id = theme.id.as_str();
        let room = (ui.available_width() - 2.0 * BUTTON_W - 24.0).max(80.0);
        // An open delete question wraps in the room beside its buttons, and the row grows to hold
        // every line, so a long name at a large text size never runs into the next row.
        let ask = matches!(open.as_ref(), Some(Open::Delete { id: asked }) if asked == id).then(|| {
            let text = crate::i18n::fmt(tl!("Delete {name} from every Craft app? This cannot be undone."), &[("name", &theme.name)]);
            egui::WidgetText::from(RichText::new(text).color(t.ink)).into_galley(ui, Some(egui::TextWrapMode::Wrap), room, egui::TextStyle::Body)
        });
        let height = ask.as_ref().map_or(0.0, |ask| ask.size().y + 2.0 * ASK_PAD).max(row_scaled(ui, ROW_H));
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
        let mut line =
            ui.new_child(egui::UiBuilder::new().id_salt(theme.id.as_str()).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let mut done = None;
        match open.clone().filter(|o| open_target(o) == id) {
            Some(Open::Rename { mut name, .. }) => {
                let width = (rect.width() - 2.0 * BUTTON_W - 24.0).max(80.0);
                let field = line.add(egui::TextEdit::singleline(&mut name).desired_width(width));
                let field = field.accessible_name(crate::i18n::fmt(tl!("New name for {name}"), &[("name", &theme.name)]));
                take_focus(&line, id, Target::Field, &field);
                let enter = field.lost_focus() && line.input(|i| i.key_pressed(egui::Key::Enter));
                // Escape closes the rename, not Settings behind it.
                let mut close = line.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close |= widgets::button(ui, tl!("Cancel"), Kind::Secondary, BUTTON_W).clicked();
                    let ready = !busy && !name.trim().is_empty() && name.trim() != theme.name;
                    let save = ui.add_enabled_ui(ready, |ui| widgets::button(ui, tl!("Save"), Kind::Primary, BUTTON_W)).inner.clicked();
                    if ready && (save || enter) {
                        done = Some((theme.id.clone(), Done::Rename(name.trim().to_owned())));
                        close = true;
                    }
                });
                *open = if close {
                    give_focus(&line, id, Target::Rename);
                    None
                } else {
                    Some(Open::Rename { id: id.to_owned(), name })
                };
            }
            Some(Open::Delete { .. }) => {
                let mut close = line.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                if let Some(ask) = ask {
                    line.allocate_ui(vec2(room, rect.height()), |ui| ui.add(crate::controls::Caption::new(ask)));
                }
                line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let cancel = widgets::button(ui, tl!("Cancel"), Kind::Secondary, BUTTON_W);
                    take_focus(ui, id, Target::Cancel, &cancel);
                    close |= cancel.clicked();
                    let label = format!("{} · {}", tl!("Delete"), theme.name);
                    let delete = ui.add_enabled_ui(!busy, |ui| widgets::labelled_button(ui, tl!("Delete"), &label, Kind::Danger, BUTTON_W)).inner;
                    if delete.clicked() {
                        done = Some((theme.id.clone(), Done::Delete));
                        close = true;
                    }
                });
                if close {
                    *open = None;
                    give_focus(&line, id, Target::Delete);
                }
            }
            None => done = self.library_names(&mut line, theme, open, busy, files, t).map(|done| (theme.id.clone(), done)),
        }
        row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
        done
    }

    /// A row at rest: the theme's name and where it shows, then Customize, Export, Rename and
    /// Delete. Delete is off for a theme every app shows, and says why. Returns Customize or
    /// Export when one was pressed.
    fn library_names(&self, line: &mut Ui, theme: &OwnTheme, open: &mut Option<Open>, busy: bool, files: bool, t: &Tokens) -> Option<Done> {
        let id = theme.id.as_str();
        let everywhere = self.suite.suite_shows(&theme.id);
        let here = self.settings.theme_source == ThemeSource::Mine && self.settings.own_theme.as_deref() == Some(id);
        let state = match (self.theme_has_unsaved_changes(), everywhere, here) {
            (true, ..) => tl!("This theme has unsaved changes. Save or discard them in Customize."),
            (false, true, _) => tl!("Shown in every Craft app"),
            (false, false, true) => tl!("Shown in the launcher"),
            (false, false, false) => tl!("Saved"),
        };
        let buttons = if files { 4.0 } else { 3.0 };
        let room = line.available_width() - buttons * (BUTTON_W + line.spacing().item_spacing.x) - 12.0;
        // The name is the author's, not translated.
        names(line, &theme.name, state, if everywhere || here { t.accent_ink } else { t.muted }, room);
        let mut done = None;
        line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = format!("{} · {}", tl!("Delete"), theme.name);
            let delete =
                ui.add_enabled_ui(!busy && !everywhere, |ui| widgets::labelled_button(ui, tl!("Delete"), &label, Kind::Danger, BUTTON_W)).inner;
            take_focus(ui, id, Target::Delete, &delete);
            let delete = delete.on_disabled_hover_text(tl!("Every Craft app shows this theme. Choose another in ThemeCraft first."));
            if delete.clicked() {
                *open = Some(Open::Delete { id: id.to_owned() });
                give_focus(ui, id, Target::Cancel);
            }
            let label = format!("{} · {}", tl!("Rename"), theme.name);
            let rename = ui.add_enabled_ui(!busy, |ui| widgets::labelled_button(ui, tl!("Rename"), &label, Kind::Secondary, BUTTON_W)).inner;
            take_focus(ui, id, Target::Rename, &rename);
            if rename.clicked() {
                *open = Some(Open::Rename { id: id.to_owned(), name: theme.name.clone() });
                give_focus(ui, id, Target::Field);
            }
            if files {
                let label = format!("{} · {}", tl!("Export"), theme.name);
                let export = ui.add_enabled_ui(!busy, |ui| widgets::labelled_button(ui, tl!("Export"), &label, Kind::Secondary, BUTTON_W)).inner;
                // What the file leaves behind is in the note under the row.
                if export.clicked() {
                    done = Some(Done::Export);
                }
            }
            // Named for the theme: the side menu has a Customize of its own.
            let label = format!("{} · {}", tl!("Customize"), theme.name);
            if widgets::labelled_button(ui, tl!("Customize"), &label, Kind::Secondary, BUTTON_W).clicked() {
                done = Some(Done::Customize);
            }
        });
        done
    }
}

/// A row's two lines of text, cut short at `room`: the theme's name, and its state under it.
fn names(line: &mut Ui, name: &str, state: &str, ink: egui::Color32, room: f32) {
    line.vertical(|ui| {
        ui.set_max_width(room.max(80.0));
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add_space(10.0);
        ui.add(crate::controls::Caption::new(RichText::new(name).strong()).truncate());
        ui.add(crate::controls::Caption::new(RichText::new(state).size(scaled(ui, 12.0)).color(ink)).truncate());
    });
}

/// Where the keyboard goes next in a row: into a rename or confirm as it opens, back to its
/// button as it closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Field,
    Cancel,
    Rename,
    Delete,
}

fn focus_id() -> egui::Id {
    egui::Id::unique("theme-library-focus")
}

/// Asks for the keyboard to move to `target` in theme `id`'s row when it is next drawn.
fn give_focus(ui: &Ui, id: &str, target: Target) {
    ui.data_mut(|d| d.insert_temp(focus_id(), (id.to_owned(), target)));
}

/// Gives `response` the keyboard if it is the `target` asked for in theme `id`'s row.
fn take_focus(ui: &Ui, id: &str, target: Target, response: &egui::Response) {
    let wanted = ui.data(|d| d.get_temp::<(String, Target)>(focus_id())).is_some_and(|(row, part)| row == id && part == target);
    if wanted {
        response.request_focus();
        ui.data_mut(|d| d.remove::<(String, Target)>(focus_id()));
    }
}

/// What a row asked for.
enum Done {
    Rename(String),
    Delete,
    Export,
    Customize,
}

/// The theme an open rename or confirm belongs to.
fn open_target(open: &Open) -> &str {
    match open {
        Open::Rename { id, .. } | Open::Delete { id } => id,
    }
}

#[cfg(test)]
mod tests {
    use super::leaving_step;

    /// The frames of one delete: what is marked, then whether the keyboard moved.
    fn frames(steps: &[(bool, Option<&str>, bool)]) -> Vec<bool> {
        let mut leaving = Some("mine");
        steps
            .iter()
            .map(|&(in_library, shown, busy)| {
                let (settled, taken) = leaving_step(leaving, in_library, shown, busy);
                if settled {
                    leaving = None;
                }
                taken
            })
            .collect()
    }

    #[test]
    fn a_theme_chosen_before_a_slow_delete_ends_keeps_the_keyboard() {
        // Still on the deleted theme when the delete takes it: the keyboard moves, once.
        assert_eq!(frames(&[(true, Some("mine"), true), (false, None, false), (false, None, false)]), [false, true, false]);
        // Another theme chosen while the delete is on its way: the keyboard never moves, also
        // when the delete takes the theme afterwards.
        assert_eq!(frames(&[(true, Some("mine"), true), (true, Some("other"), true), (false, Some("other"), false)]), [false; 3]);
        assert_eq!(frames(&[(true, None, true), (false, None, false)]), [false; 2], "a built-in chosen meanwhile");
        // A refused delete leaves the theme in the library and moves nothing.
        assert_eq!(frames(&[(true, Some("mine"), true), (true, Some("mine"), false), (true, Some("mine"), false)]), [false; 3]);
    }
}
