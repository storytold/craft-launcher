//! Settings > Appearance > Theme: the user's own themes in the suite library, one row each, to
//! rename or delete ([`crate::theme_suite::library`]). Every Craft app shares the library, so a
//! delete asks first, in the row, and a theme every app shows cannot be deleted from here.
//!
//! Invariants: nothing is written before a rename's Save or a delete's second Delete. Opening a
//! rename or a confirm moves the keyboard into it, and closing it moves the keyboard back to the
//! button that opened it; when a delete takes the row away, the keyboard moves to the next row, or
//! the one before the last. A row grows to hold every line of its delete question.

use craft_theme::ThemeId;
use egui::{RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::settings_dialog::{note, row_scaled, scaled, section_heading};
use crate::settings_general::{row_divider, rows_card};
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

/// A delete on its way: the theme, and the row the keyboard moves to once that theme's row is gone.
#[derive(Clone, Debug)]
struct Leaving {
    id: String,
    next: Option<String>,
}

fn leaving_id() -> egui::Id {
    egui::Id::unique("theme-library-leaving")
}

/// The row the keyboard moves to when `id`'s row goes: the one after it, or the one before the last.
// shortcut: deleting the only theme leaves no row to move to, and the keyboard starts again from
// the top of the page; give the empty list a control to land on if that proves a nuisance.
fn row_after(themes: &[OwnTheme], id: &ThemeId) -> Option<String> {
    let at = themes.iter().position(|theme| theme.id == *id)?;
    let next = themes.get(at + 1).or_else(|| at.checked_sub(1).and_then(|before| themes.get(before)));
    next.map(|theme| theme.id.as_str().to_owned())
}

impl LauncherUi {
    /// Follows a delete, made here or in another Craft app: a launcher that showed the deleted
    /// theme on its own follows the suite again.
    ///
    /// A delete made here was confirmed with the theme's changes in view, and takes them. Another
    /// app's delete was not: every unsaved change stays, a draft over Match suite that Save as
    /// new makes a theme of, and the save bar says what happened.
    pub(crate) fn apply_deleted_theme(&mut self) {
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
    }

    /// Forgets deleted theme `id`. Returns whether it was the theme showing: the launcher then
    /// follows the suite. With `keep`, the cards and logo shown stay as the draft's.
    fn stop_showing_theme(&mut self, id: &ThemeId, keep: bool) -> bool {
        let shown = self.settings.own_theme.as_deref() == Some(id.as_str()) && self.settings.theme_source == ThemeSource::Mine;
        // The cards and logo shown are the draft's to save, whether changed or as the deleted
        // theme had them saved: read before that theme's are forgotten.
        let kept = (shown && keep).then(|| self.theme_layout_shown());
        self.settings.forget_theme_layout(id.as_str());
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

    /// The heading, then a row per theme of the user's own, or a line saying where they come from.
    pub(crate) fn settings_theme_library(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        // An in-memory library (the web build) reaches no other app and is gone on a reload.
        let help = if self.suite.keeps_themes() {
            tl!("Themes you save from the editor. Every Craft app lists them.")
        } else {
            tl!("Themes saved here are not kept. They last until the launcher is closed or reloaded.")
        };
        section_heading(ui, tl!("Your themes"), help);
        let themes = self.suite.own_themes();
        let mut open = ui.data(|d| d.get_temp::<Open>(open_id()));
        // A row whose theme has gone (deleted in another app) closes.
        if open.as_ref().is_some_and(|o| !themes.iter().any(|theme| theme.id.as_str() == open_target(o))) {
            open = None;
        }
        let busy = self.suite.library_busy() || self.suite.is_saving();
        // A deleted row took the keyboard's place with it: the next row has it from here. A
        // refused delete left the row, and the keyboard on it.
        if let Some(leaving) = ui.data(|d| d.get_temp::<Leaving>(leaving_id())) {
            let gone = !themes.iter().any(|theme| theme.id.as_str() == leaving.id);
            if gone && let Some(next) = &leaving.next {
                give_focus(ui, next, Target::Rename);
            }
            if gone || !self.suite.library_busy() {
                ui.data_mut(|d| d.remove::<Leaving>(leaving_id()));
            }
        }
        let mut action = None;
        rows_card(ui, |ui| {
            if themes.is_empty() {
                ui.add_space(12.0);
                note(ui, tl!("None yet. Save as new makes a theme of your own here."));
                ui.add_space(12.0);
            }
            for theme in &themes {
                if let Some(next) = self.library_row(ui, theme, &mut open, busy, &t) {
                    action = Some(next);
                }
            }
        });
        if let Some((id, done)) = action {
            // A refusal shows in the notice line under the rows.
            let _shown_below = match done {
                Done::Rename(name) => self.suite.rename(&id, &name),
                Done::Delete => {
                    let sent = self.suite.delete(&id);
                    if sent.is_ok() {
                        let leaving = Leaving { id: id.as_str().to_owned(), next: row_after(&themes, &id) };
                        ui.data_mut(|d| d.insert_temp(leaving_id(), leaving));
                    }
                    sent
                }
            };
        }
        // Announced as it changes: the keyboard is on the row, not on this line.
        let (text, ink) = match self.suite.library_notice() {
            Some(Err(error)) => (error.clone(), t.bad),
            Some(Ok(LibraryDone::Deleted(_))) => (tl!("Deleted from your themes in every Craft app.").to_owned(), t.muted),
            Some(Ok(LibraryDone::Renamed(_))) => (tl!("Renamed in every Craft app.").to_owned(), t.muted),
            None if busy => (tl!("Saving…").to_owned(), t.muted),
            None => (String::new(), t.muted),
        };
        if !text.is_empty() {
            ui.add_space(crate::density::block_gap(ui));
            let notice = ui.add(egui::Label::new(RichText::new(text).size(scaled(ui, 12.0)).color(ink)).wrap());
            ui.ctx().accesskit_node_builder(notice.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
        ui.data_mut(|d| match open {
            Some(open) => {
                d.insert_temp(open_id(), open);
            }
            None => d.remove::<Open>(open_id()),
        });
    }

    /// One theme: its name and where it shows, and Rename and Delete, or the rename field or the
    /// delete confirm when one is open. Returns what the person chose to do.
    fn library_row(&self, ui: &mut Ui, theme: &OwnTheme, open: &mut Option<Open>, busy: bool, t: &Tokens) -> Option<(ThemeId, Done)> {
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
                    line.allocate_ui(vec2(room, rect.height()), |ui| ui.add(egui::Label::new(ask)));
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
            None => self.library_names(&mut line, theme, open, busy, t),
        }
        row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
        done
    }

    /// A row at rest: the theme's name and where it shows, Rename and Delete. Delete is off for a
    /// theme every app shows, and says why.
    fn library_names(&self, line: &mut Ui, theme: &OwnTheme, open: &mut Option<Open>, busy: bool, t: &Tokens) {
        let id = theme.id.as_str();
        let everywhere = self.suite.suite_shows(&theme.id);
        let here = self.settings.theme_source == ThemeSource::Mine && self.settings.own_theme.as_deref() == Some(id);
        line.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(10.0);
            // The name is the author's, not translated.
            ui.strong(&theme.name);
            let state = match (everywhere, here) {
                (true, _) => tl!("Shown in every Craft app"),
                (false, true) => tl!("Shown in the launcher"),
                (false, false) => tl!("Saved"),
            };
            ui.label(RichText::new(state).size(scaled(ui, 12.0)).color(if everywhere || here { t.accent_ink } else { t.muted }));
        });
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
        });
    }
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
}

/// The theme an open rename or confirm belongs to.
fn open_target(open: &Open) -> &str {
    match open {
        Open::Rename { id, .. } | Open::Delete { id } => id,
    }
}
