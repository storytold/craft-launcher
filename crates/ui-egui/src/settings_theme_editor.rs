//! Settings > Appearance > Theme: the ThemeCraft card, a lite editor over the theme the launcher
//! shows. It edits the accent and base colours, the header, button and card colours, the four
//! status colours, whether the colours show exactly as picked, the corners and how round they are,
//! and the edge. Each change shows in the whole window at once, corners and edge included
//! ([`crate::theme_shape`]). It saves the result as a theme in the suite library, where ThemeCraft
//! opens it for everything else ([`crate::theme_draft`], [`crate::theme_suite::SuiteTheme::save`]).
//! It shows no contrast scores: ThemeCraft has those. It is a section of the Theme page in a card
//! like every other, and its save buttons show only while there is a draft.
//!
//! Invariants: a theme that is not in the user's library (a built-in, the launcher's own) is copied
//! at the first edit, never changed. Nothing is written to the suite folder before Use in launcher
//! or Use in all apps.

use craft_theme::format::FormatErrors;
use craft_theme::{Mode, Rgba, ThemeDef};
use egui::{Color32, RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::settings_dialog::{CONTROL_W, NAME_HELP_GAP, note, scaled, section_heading, setting_row, stacked_row};
use crate::settings_general::{row_divider, rows_card};
use crate::theme::Tokens;
use crate::theme_draft::{Corners, Edges, SWATCHES, Swatch};
use crate::theme_suite::{Saved, Scope, ThemeSource};
use crate::widgets::{self, Cell, Kind};

/// The room the roundness value takes beside its slider ("24 pt").
const ROUND_VALUE_W: f32 = 48.0;
/// One colour's place in the grid: its name, its well and its hex field.
const SEED_NAME_W: f32 = 64.0;
const WELL: f32 = 28.0;
const HEX_W: f32 = 84.0;
/// The room between a colour's parts, and between one colour and the next.
const PART_GAP: f32 = 6.0;
const SEED_GAP: f32 = 18.0;
/// A hex field is wider than its text by its own margins; this is room to spare for them.
const FIELD_SLACK: f32 = 16.0;

fn color32(color: Rgba) -> Color32 {
    let [r, g, b, a] = color.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn rgba(color: Color32) -> Rgba {
    Rgba(color.to_srgba_unmultiplied())
}

/// Where the editor keeps its last error between frames.
fn error_id() -> egui::Id {
    egui::Id::unique("theme-editor-error")
}

/// A colour's well and hex field keep one id each, whatever is drawn around them, so the first
/// edit (which adds the Name row) leaves the field's focus and the open picker where they were.
fn seed_id(swatch: Swatch, part: &str) -> egui::Id {
    egui::Id::unique("theme-editor-seed").with((swatch.label(), part))
}

/// `#rrggbb`, with or without its `#`, as an opaque colour.
fn parse_hex(text: &str) -> Option<Rgba> {
    let text = text.trim();
    let digits = text.strip_prefix('#').unwrap_or(text);
    (digits.len() == 6).then(|| Rgba::from_hex(&format!("#{digits}"))).flatten()
}

/// The swatch that opens the colour picker. Returns the colour picked this frame.
///
/// shortcut: egui's own picker in a house-styled popup, not craft-color-ui's `ColorPopover`, which
/// needs the craft-ui runtime that the launcher installs only for Fonts (and `tests/ui.rs` not at
/// all). Move to `ColorPopover` once the launcher installs that runtime for every page.
fn colour_well(ui: &mut Ui, swatch: Swatch, current: Rgba, t: &Tokens) -> Option<Rgba> {
    let size = vec2(WELL, WELL);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let response = ui.interact(rect, seed_id(swatch, "well"), egui::Sense::click());
    let name = format!("{} {}", swatch.label(), current.to_hex());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ColorWell, true, &name));
    let edge = if response.hovered() { t.line_strong } else { t.line };
    ui.painter().rect(rect, 0.0, color32(current), egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    widgets::paint_focus(ui, &response, t);
    let mut color = color32(current);
    let mut changed = false;
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .accessible_name(swatch.label())
        .frame(egui::Frame::new().fill(t.popover).stroke(t.hairline()).inner_margin(12))
        .show(|ui| changed = egui::color_picker::color_picker_color32(ui, &mut color, egui::color_picker::Alpha::Opaque));
    (changed && rgba(color) != current).then(|| rgba(color))
}

/// The hex field beside a well: the keyboard's way to a colour. A valid `#rrggbb` applies as it is
/// typed; anything else waits, and leaving the field shows the colour in force again.
fn hex_field(ui: &mut Ui, swatch: Swatch, current: Rgba, label: egui::Id) -> Option<Rgba> {
    // The text typed so far, kept between frames while the field has the keyboard.
    let id = seed_id(swatch, "typed");
    let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| current.to_hex());
    let field = egui::TextEdit::singleline(&mut text).id(seed_id(swatch, "hex")).char_limit(7).desired_width(HEX_W).font(egui::TextStyle::Monospace);
    let response = ui.add(field).labelled_by(label);
    let picked = response.changed().then(|| parse_hex(&text)).flatten();
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
    picked.filter(|color| *color != current)
}

impl LauncherUi {
    /// The theme the editor works on: the draft, or the theme shown in the launcher's mode (`dark`),
    /// which is not `Tokens::dark` for a theme of one variant.
    fn theme_to_edit(&self, dark: bool) -> Option<ThemeDef> {
        if let Some(draft) = self.suite.draft() {
            return Some(draft.clone());
        }
        let [light, dark_theme] = &self.suite.look().themes;
        let shown = if dark { dark_theme } else { light };
        shown.as_ref().map(|theme| (**theme).clone())
    }

    /// Makes `change` to the draft. The first change to a theme outside the user's library works on
    /// a copy, so built-in themes are never changed.
    fn edit_theme(&mut self, ui: &Ui, shown: &ThemeDef, change: impl FnOnce(&ThemeDef) -> Result<ThemeDef, FormatErrors>) {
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

    /// The settings follow a finished save: Use in launcher shows the theme here only, Use in all
    /// apps follows the suite, which now shows it. They follow a finished delete too
    /// ([`Self::apply_deleted_theme`]). A Use in all apps choice the suite has not answered yet is
    /// kept in the settings until it is answered, so a launcher that quits before the answer takes
    /// it up at its next start ([`Self::open_suite`]) and does not stay on the theme it had before.
    pub(crate) fn apply_saved_theme(&mut self) {
        self.apply_deleted_theme();
        if let Some(Saved { id, scope }) = self.suite.take_saved() {
            match scope {
                Scope::Launcher => {
                    self.settings.own_theme = Some(id.as_str().to_owned());
                    self.settings.theme_source = ThemeSource::Mine;
                }
                Scope::AllApps => self.settings.theme_source = ThemeSource::Suite,
            }
        }
        self.settings.suite_handoff = self.suite.handoff().map(|id| id.as_str().to_owned());
    }

    /// The ThemeCraft section under the Theme page's choices: the shown theme, the lite editor, and
    /// the buttons that save the draft or drop it.
    pub(crate) fn settings_theme_editor(&mut self, ui: &mut Ui) {
        section_heading(ui, "ThemeCraft", "");
        let t = Tokens::get(ui.ctx());
        let mode = if t.dark { Mode::Dark } else { Mode::Light };
        let Some(shown) = self.theme_to_edit(ui.ctx().theme() == egui::Theme::Dark) else {
            rows_card(ui, |ui| {
                stacked_row(ui, tl!("Theme"), tl!("The theme shown has no file to edit. Choose another theme above."), 10.0, |_, _| {})
            });
            return;
        };
        rows_card(ui, |ui| {
            self.theme_editor_header(ui, &shown, &t);
            let mut picked = None;
            stacked_row(
                ui,
                tl!("Colors"),
                tl!(
                    "Accent and Base shape the whole theme. Header, Buttons and Cards show as picked, until a new Base resets them. Success, Warning, Error and Info mark messages."
                ),
                10.0,
                |ui, _| {
                    // egui does not wrap a layout inside a wrapping line, so the colours are dealt
                    // into lines here: as many as the card's width holds, three at most.
                    let one = SEED_NAME_W + WELL + HEX_W + FIELD_SLACK + 2.0 * PART_GAP;
                    let per_line = ((ui.available_width() + SEED_GAP) / (one + SEED_GAP)).floor().clamp(1.0, 3.0) as usize;
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = vec2(SEED_GAP, 10.0);
                        for line in SWATCHES.chunks(per_line) {
                            ui.horizontal(|ui| {
                                for &swatch in line {
                                    let Some(current) = swatch.color(&shown, mode) else { continue };
                                    ui.scope(|ui| {
                                        ui.spacing_mut().item_spacing.x = PART_GAP;
                                        let name = ui.add_sized(vec2(SEED_NAME_W, WELL), egui::Label::new(swatch.label()).truncate()).id;
                                        let well = colour_well(ui, swatch, current, &t);
                                        let typed = hex_field(ui, swatch, current, name);
                                        if let Some(color) = well.or(typed) {
                                            picked = Some((swatch, color));
                                        }
                                    });
                                }
                            });
                        }
                    });
                },
            );
            let mut exact = crate::theme_draft::is_exact(&shown);
            if let Some((swatch, color)) = picked {
                self.edit_theme(ui, &shown, |theme| swatch.set(theme, color, exact));
            }
            let was_exact = exact;
            crate::settings_general::switch_row(
                ui,
                &mut exact,
                tl!("Exact colors"),
                tl!("Use each color exactly as picked. Off, the theme tunes them into its pages and text."),
            );
            if exact != was_exact {
                self.edit_theme(ui, &shown, |theme| crate::theme_draft::set_exact(theme, exact));
            }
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
            self.theme_editor_actions(ui, &t);
        });
    }

    /// The theme's name and colours as the launcher draws them, with whether it has unsaved edits
    /// or how to start, then its Name while there is a draft.
    fn theme_editor_header(&mut self, ui: &mut Ui, shown: &ThemeDef, t: &Tokens) {
        let drafting = self.suite.draft().is_some();
        let status = if drafting {
            tl!("Unsaved changes")
        } else {
            tl!("Change a color, the corners or the edges to start. A theme that is not yours is copied first.")
        };
        // The name is the author's, not translated.
        stacked_row(ui, &shown.name, status, 10.0, |ui, _| {
            for fill in [t.bg, t.surface, t.control, t.line, t.accent, t.ink] {
                let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
                ui.painter().rect(rect, 0.0, fill, t.hairline(), egui::StrokeKind::Inside);
            }
        });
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

    /// The last row of the card: how the last save went, and while there is a draft the buttons
    /// that save it or drop it. Not drawn when there is nothing to say or do.
    fn theme_editor_actions(&mut self, ui: &mut Ui, t: &Tokens) {
        let drafting = self.suite.draft().is_some();
        let saving = self.suite.is_saving();
        let error = ui.data(|d| d.get_temp::<String>(error_id()));
        let notice = match self.suite.notice() {
            Some(Ok(Saved { scope: Scope::Launcher, .. })) => {
                Some((tl!("Saved to your themes and shown in the launcher. Open it in ThemeCraft to edit the rest.").to_owned(), t.muted))
            }
            Some(Ok(Saved { scope: Scope::AllApps, .. })) => Some((tl!("Saved to your themes and shown in every Craft app.").to_owned(), t.muted)),
            Some(Err(error)) => Some((error.clone(), t.bad)),
            None => None,
        };
        if !drafting && !saving && error.is_none() && notice.is_none() {
            return;
        }
        let start = ui.cursor().top();
        let mut scope = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = NAME_HELP_GAP;
            ui.add_space(12.0);
            for (text, ink) in error.map(|error| (error, t.bad)).into_iter().chain(notice) {
                ui.add(egui::Label::new(RichText::new(text).size(scaled(ui, 12.0)).color(ink)).wrap());
            }
            if saving {
                note(ui, tl!("Saving…"));
            }
            if drafting || saving {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(drafting && !saving, |ui| {
                        if widgets::button(ui, tl!("Use in launcher"), Kind::Primary, 0.0).clicked() {
                            scope = Some(Scope::Launcher);
                        }
                        if widgets::button(ui, tl!("Use in all apps"), Kind::Secondary, 0.0).clicked() {
                            scope = Some(Scope::AllApps);
                        }
                        if widgets::button(ui, tl!("Discard"), Kind::Secondary, 0.0).clicked() {
                            self.suite.set_draft(None);
                            ui.data_mut(|d| d.remove::<String>(error_id()));
                        }
                    });
                });
            }
            ui.add_space(12.0);
        });
        row_divider(ui, ui.max_rect().x_range(), start, ui.cursor().top());
        if let Some(scope) = scope {
            let saved = self.suite.save(scope);
            ui.data_mut(|d| match saved {
                Ok(()) => d.remove::<String>(error_id()),
                Err(error) => {
                    d.insert_temp(error_id(), error);
                }
            });
        }
    }
}
