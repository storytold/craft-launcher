//! Settings > Appearance > Theme, "Colors and shape": the ThemeCraft lite editor over the theme
//! the launcher shows. It edits the accent and base colours, the header, button, card and text colours,
//! the four status colours, whether the colours show exactly as picked, the corners and how round
//! they are, and the edge. Each change shows in the whole window at once, corners and edge included
//! ([`crate::theme_shape`]), as part of the builder's one draft (`theme_builder`). The save bar
//! saves it as a theme in the suite library, where ThemeCraft opens it for everything else
//! ([`crate::theme_draft`], `settings_theme_save`). It shows no contrast scores: ThemeCraft has
//! those. It does name a text colour that Exact colors keeps where it is hard to read.
//!
//! Invariants: a theme that is not in the user's library (a built-in, the launcher's own) is copied
//! at the first edit, never changed. Nothing here writes to the suite folder.
//!
//! The colours themselves are drawn by `settings_theme_colors`.

use craft_theme::ThemeDef;
use craft_theme::format::FormatErrors;
use egui::{RichText, Ui};

use crate::app::LauncherUi;
use crate::settings_dialog::{CONTROL_W, scaled, setting_row, stacked_row};
use crate::settings_general::rows_card;
use crate::theme::Tokens;
use crate::theme_draft::{Corners, Edges};
use crate::widgets::{self, Cell};

/// The room the roundness value takes beside its slider ("24 pt").
const ROUND_VALUE_W: f32 = 48.0;

/// Where the editor and the save bar keep the last refusal between frames.
pub(crate) fn error_id() -> egui::Id {
    egui::Id::unique("theme-editor-error")
}

impl LauncherUi {
    /// The theme the editor works on: the draft, or the theme shown in the launcher's mode (`dark`),
    /// which is not `Tokens::dark` for a theme of one variant.
    pub(crate) fn theme_to_edit(&self, dark: bool) -> Option<ThemeDef> {
        if let Some(draft) = self.suite.draft() {
            return Some(draft.clone());
        }
        let [light, dark_theme] = &self.suite.look().themes;
        let shown = if dark { dark_theme } else { light };
        shown.as_ref().map(|theme| (**theme).clone())
    }

    /// Makes `change` to the draft. The first change to a theme outside the user's library works on
    /// a copy, so built-in themes are never changed.
    pub(crate) fn edit_theme(&mut self, ui: &Ui, shown: &ThemeDef, change: impl FnOnce(&ThemeDef) -> Result<ThemeDef, FormatErrors>) {
        let error_key = error_id();
        let base = if self.suite.draft().is_some() || self.suite.in_library(&shown.id) {
            Some(shown.clone())
        } else {
            let name = crate::i18n::fmt(tl!("{name} copy"), &[("name", &shown.name)]);
            crate::theme_draft::copy_named(shown, &self.suite.free_name(&name))
        };
        let Some(base) = base else {
            ui.data_mut(|d| d.insert_temp(error_key, tl!("The copy could not be given an id.").to_owned()));
            return;
        };
        match change(&base) {
            Ok(theme) => {
                ui.data_mut(|d| d.remove::<String>(error_key));
                self.suite.set_draft(Some(theme));
            }
            Err(error) => {
                let text = crate::i18n::fmt(tl!("That change would make the theme invalid: {error}"), &[("error", &error.to_string())]);
                ui.data_mut(|d| d.insert_temp(error_key, text));
            }
        }
    }

    /// The editor's card: the Name while there is a draft of the colours, then the colours, the
    /// corners and the edges. `shown` is the theme it works on.
    pub(crate) fn settings_theme_editor(&mut self, ui: &mut Ui, shown: Option<&ThemeDef>) {
        let t = Tokens::get(ui.ctx());
        if crate::color_dropper::take_failure(ui.ctx()) {
            self.toast_from_ui(tl!("The window's colors could not be read."), true);
        }
        let Some(shown) = shown.cloned() else {
            rows_card(ui, |ui| {
                stacked_row(ui, tl!("Theme"), tl!("The theme shown has no file to edit. Choose another theme above."), 10.0, |_, _| {})
            });
            return;
        };
        rows_card(ui, |ui| {
            self.theme_name_row(ui, &shown);
            self.theme_colors(ui, &shown, &t);
            let mut exact = crate::theme_draft::is_exact(&shown);
            let was_exact = exact;
            crate::settings_general::switch_row(
                ui,
                &mut exact,
                tl!("Exact colors"),
                tl!(
                    "Use each color exactly as picked, even text that is hard to read. A background that would hide the other text still moves. Off, the theme tunes them into its pages and text."
                ),
            );
            self.hard_to_read_note(ui, &shown);
            if exact != was_exact {
                self.edit_theme(ui, &shown, |theme| crate::theme_draft::set_exact(theme, exact));
            }
            self.theme_update_row(ui);
            let mut corners = Corners::of(&shown);
            let corner_cells = Corners::ALL.map(|c| (Some(c), Cell { label: c.label(), tip: c.label(), count: None }));
            setting_row(ui, tl!("Corners"), tl!("Buttons, fields, menus and cards follow them."), |ui, _| {
                widgets::cells_filled(ui, &mut corners, &corner_cells, &[crate::settings_dialog::choice(ui, 2); 2]);
            });
            if let Some(chosen) = corners.filter(|c| Some(*c) != Corners::of(&shown)) {
                self.edit_theme(ui, &shown, |theme| chosen.apply(theme));
            }
            if let Some(mut radius) = crate::theme_draft::roundness(&shown).filter(|_| Corners::of(&shown) != Some(Corners::Square)) {
                let before = radius;
                setting_row(
                    ui,
                    tl!("How round"),
                    tl!("From slight rounding to pills. Every button, field, menu and card follows it."),
                    |ui, label| {
                        let range = crate::theme_draft::ROUNDNESS;
                        ui.label(
                            RichText::new(crate::i18n::fmt(tl!("{size} pt"), &[("size", &format!("{radius:.0}"))]))
                                .monospace()
                                .size(scaled(ui, 12.0)),
                        );
                        crate::slider::slider(ui, &mut radius, range, 1.0, CONTROL_W - ROUND_VALUE_W, label);
                    },
                );
                if (radius - before).abs() >= 0.5 {
                    self.edit_theme(ui, &shown, |theme| crate::theme_draft::set_roundness(theme, radius));
                }
            }
            let mut edges = Edges::of(&shown);
            let edge_cells = Edges::ALL.map(|e| (e, Cell { label: e.label(), tip: e.label(), count: None }));
            setting_row(ui, tl!("Edges"), tl!("Flat, or a fine bevel on controls and cards."), |ui, _| {
                widgets::cells_filled(ui, &mut edges, &edge_cells, &[crate::settings_dialog::choice(ui, 2); 2]);
            });
            if edges != Edges::of(&shown) {
                self.edit_theme(ui, &shown, |theme| edges.apply(theme));
            }
        });
    }

    /// The theme's Name, while there is a draft of its colours or shape to name. A theme that is
    /// not the person's own was copied for the draft, and this names the copy.
    fn theme_name_row(&mut self, ui: &mut Ui, shown: &ThemeDef) {
        let drafting = self.suite.draft().is_some();
        if drafting {
            setting_row(ui, tl!("Name"), "", |ui, label| {
                // The text as typed, kept while the field has the keyboard: the theme takes it
                // trimmed, and a space typed at its end must stay for the next word.
                let typed_id = egui::Id::unique("theme-editor-name");
                let typed = ui.data(|d| d.get_temp::<String>(typed_id));
                let mut name = typed.unwrap_or_else(|| shown.name.clone());
                let field = ui.add(egui::TextEdit::singleline(&mut name).desired_width(CONTROL_W)).labelled_by(label);
                if field.has_focus() {
                    ui.data_mut(|d| d.insert_temp(typed_id, name.clone()));
                } else {
                    ui.data_mut(|d| d.remove::<String>(typed_id));
                }
                let name = name.trim().to_owned();
                if field.changed() && !name.is_empty() && name != shown.name {
                    self.edit_theme(ui, shown, |theme| {
                        craft_theme::edit::apply(theme, &craft_theme::edit::Edit::SetMeta(craft_theme::edit::Meta::Name(name)))
                    });
                }
            });
        }
    }
}
