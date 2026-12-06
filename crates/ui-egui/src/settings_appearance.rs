//! Settings > Appearance: mode, theme, density, text size and icon size, the custom app icons,
//! and the live preview beside them (Jeremy's design, 05/12).
//!
//! Invariants: every value is written live to `settings`, so the preview and the window behind
//! follow each click. The preview draws real values only (the installed version, the chosen
//! sizes); it invents no state.

use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::settings::IconSize;
use crate::settings_dialog::{context_card, setting_row};
use crate::settings_general::{card_scroll, fill_height, row_divider, rows_card};
use crate::theme::{ThemeChoice, Tokens};
use crate::widgets::{self, Cell, Kind};

/// The height of the segmented choices and of one app icon row.
const CHOICE_H: f32 = 40.0;
const ICON_ROW_H: f32 = 56.0;
/// Three-way and two-way choices share one total width, so the controls line up down the card.
const THIRD: egui::Vec2 = vec2(86.0, CHOICE_H);
const HALF: egui::Vec2 = vec2(129.0, CHOICE_H);
/// The pickers are as wide as the segmented choices.
const PICKER_W: f32 = 3.0 * 86.0;
/// The fewest app rows the list shows. It grows past that to the bottom of the settings page.
const ICON_ROWS_SHOWN: f32 = 5.0;

fn icon_size_label(size: IconSize) -> &'static str {
    match size {
        IconSize::Small => tl!("Small"),
        IconSize::Medium => tl!("Medium"),
        IconSize::Large => tl!("Large"),
    }
}

fn cell(label: &str) -> Cell<'_> {
    Cell { label, tip: label, count: None }
}

impl LauncherUi {
    pub(crate) fn settings_appearance(&mut self, ui: &mut Ui) {
        let mut theme_choice = self.settings.theme;
        let modes = ThemeChoice::ALL.map(|c| (c, cell(c.label())));
        let previous_scale = self.settings.text_scale_pct;
        rows_card(ui, |ui| {
            setting_row(ui, tl!("Mode"), tl!("Follow the system or choose a mode."), |ui, _| {
                widgets::cells_filled(ui, &mut theme_choice, &modes, &[THIRD; 3]);
            });
            setting_row(ui, tl!("Theme"), tl!("Launcher color palette."), |ui, label| {
                if self.flags.themecraft_sync {
                    let mut selected = "ArtCraft";
                    egui::ComboBox::from_id_salt("appearance-theme")
                        .selected_text(selected)
                        .width(PICKER_W)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut selected, "ArtCraft", "ArtCraft");
                        })
                        .response
                        .labelled_by(label);
                } else {
                    ui.label("ArtCraft");
                }
            });
            setting_row(ui, tl!("Density"), tl!("Comfortable gives controls more room."), |ui, _| {
                let options = [(true, cell(tl!("Compact"))), (false, cell(tl!("Comfortable")))];
                widgets::cells_filled(ui, &mut self.settings.compact_density, &options, &[HALF; 2]);
            });
            setting_row(ui, tl!("Text size"), tl!("Scales text only. Controls and icons stay the same size."), |ui, label| {
                let mut pct = self.settings.text_scale_pct.unwrap_or(100);
                egui::ComboBox::from_id_salt("appearance-text-scale")
                    .selected_text(format!("{pct}%"))
                    .width(PICKER_W)
                    .show_ui(ui, |ui| {
                        for scale in [90, 100, 110, 125] {
                            ui.selectable_value(&mut pct, scale, format!("{scale}%"));
                        }
                    })
                    .response
                    .labelled_by(label);
                if pct != self.settings.text_scale_pct.unwrap_or(100) {
                    self.settings.text_scale_pct = Some(pct);
                }
            });
            setting_row(ui, tl!("Icon size"), tl!("Sets app icon size on cards in Apps and Nightly."), |ui, _| {
                let sizes = [IconSize::Small, IconSize::Medium, IconSize::Large].map(|size| (size, cell(icon_size_label(size))));
                widgets::cells_filled(ui, &mut self.settings.icon_size, &sizes, &[THIRD; 3]);
            });
        });
        ui.add_space(14.0);
        if self.settings.text_scale_pct != previous_scale {
            self.apply_text_scale(ui.ctx());
        }
        self.settings.theme = theme_choice;
    }

    /// One row per ArtCraft app: its icon, whether that icon is the person's own, and the buttons
    /// that set, change or reset it. Community apps keep the icons they ship.
    pub(crate) fn settings_app_icons(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(widgets::heading(tl!("Custom app icons"), 15.0, t.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let note = tl!("ArtCraft apps only · Community apps keep their own icons");
                ui.add(egui::Label::new(RichText::new(note).size(12.0).color(t.muted)).truncate());
            });
        });
        ui.add_space(10.0);
        let mut failure = None;
        rows_card(ui, |ui| {
            let height = fill_height(ui, ICON_ROWS_SHOWN * ICON_ROW_H);
            card_scroll(ui, "custom-app-icons", height, |ui| {
                for entry in &self.entries {
                    let app = entry.app;
                    // The same apps the Apps page lists: not ones hidden there, and not ones that
                    // only have a Nightly build (they have no card to show the icon on).
                    if app.kind != artcraft_launcher_core::catalog::AppKind::Official || !self.in_filter(entry, crate::settings::Filter::All) {
                        continue;
                    }
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ICON_ROW_H), egui::Sense::hover());
                    let mut line =
                        ui.new_child(egui::UiBuilder::new().id_salt(app.id).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    if let Some(image) = crate::icons::app_image(line.ctx(), app.id, true) {
                        line.add(image.fit_to_exact_size(vec2(32.0, 32.0)));
                    }
                    line.add_space(4.0);
                    let custom = crate::icons::custom(line.ctx(), app.id).is_some();
                    line.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add_space(10.0);
                        ui.strong(app.name);
                        let (state, ink) = if custom { (tl!("Custom icon"), t.accent_ink) } else { (tl!("Default icon"), t.muted) };
                        ui.label(RichText::new(state).size(12.0).color(ink));
                    });
                    line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Named for the app, so two "Set icon" buttons are not the same control to a screen reader.
                        let label = if custom { tl!("Change") } else { tl!("Set icon") };
                        let change = widgets::button(ui, label, Kind::Secondary, 96.0).on_hover_text(app.name);
                        let result = if change.clicked() {
                            host.change_app_icon(app).map(|image| {
                                if let Some(image) = image {
                                    crate::icons::set_custom(ui.ctx(), app.id, Some(image));
                                }
                            })
                        } else if custom && widgets::button(ui, tl!("Reset"), Kind::Secondary, 74.0).on_hover_text(app.name).clicked() {
                            host.reset_app_icon(app).map(|()| crate::icons::set_custom(ui.ctx(), app.id, None))
                        } else {
                            Ok(())
                        };
                        if let Err(error) = result {
                            failure = Some(format!("{}: {error}", app.name));
                        }
                    });
                    row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
                }
            });
        });
        ui.add_space(14.0);
        if let Some(message) = failure {
            self.toast_from_ui(message, true);
        }
    }

    /// The cards beside Appearance: a sample app card that follows the choices, then ThemeCraft.
    pub(crate) fn settings_appearance_cards(&mut self, ui: &mut Ui) {
        context_card(ui, tl!("Live preview"), 0.0, |ui| {
            let Some(app) = artcraft_launcher_core::CraftApp::by_id("photocraft") else { return };
            let t = Tokens::get(ui.ctx());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(RichText::new(self.settings.theme.label()).size(12.0).color(t.accent_ink));
                let rest = format!(
                    " · {} · {}% · {}",
                    if self.settings.compact_density { tl!("Compact") } else { tl!("Comfortable") },
                    self.settings.text_scale_pct.unwrap_or(100),
                    icon_size_label(self.settings.icon_size)
                );
                ui.label(RichText::new(rest).size(12.0).color(t.muted));
            });
            ui.add_space(10.0);
            // Half the catalogue's icon for this setting: the sample is a small card.
            let icon = crate::catalog_layout::CatalogLayout::new(1280.0, self.settings.icon_size).icon / 2.0;
            let version = self.entry(app.id).and_then(|entry| entry.installed_label());
            let mut open = false;
            egui::Frame::new().fill(t.bg).stroke(t.hairline()).inner_margin(12).show(ui, |ui| {
                egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(14).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if let Some(image) = crate::icons::app_image(ui.ctx(), app.id, true) {
                            ui.add(image.fit_to_exact_size(vec2(icon, icon)));
                        }
                        ui.vertical(|ui| {
                            widgets::wordmark(ui, app, 16.0);
                            if let Some(version) = version {
                                ui.label(RichText::new(version).size(12.0).color(t.muted));
                            }
                        });
                    });
                    ui.add_space(if self.settings.compact_density { 4.0 } else { 10.0 });
                    ui.add(egui::Label::new(crate::i18n::tr_ctx(crate::i18n::current(), app.id, app.tagline)).truncate());
                    ui.add_space(if self.settings.compact_density { 6.0 } else { 10.0 });
                    ui.horizontal(|ui| {
                        // Both sample buttons lead to the app's own card, where the real actions are.
                        let width = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).floor();
                        let tip = tl!("App details");
                        open |= widgets::button(ui, tl!("Open"), Kind::Secondary, width).on_hover_text(tip).clicked();
                        open |= widgets::button(ui, tl!("Update"), Kind::TableUpdate, width).on_hover_text(tip).clicked();
                    });
                });
            });
            if open {
                self.dialog = None;
                self.detail_catalog_navigation = false;
                self.detail = Some(app.id.to_owned());
            }
            ui.add_space(12.0);
            ui.separator();
            ui.add_space(6.0);
            let help = tl!(
                "Mode, Density, Text size and Icon size change this preview as you choose them. Text size scales text only; Icon size scales app icons."
            );
            ui.add(egui::Label::new(RichText::new(help).size(12.0).color(t.muted)).wrap());
        });
        context_card(ui, "ThemeCraft", 0.0, |ui| {
            let t = Tokens::get(ui.ctx());
            ui.label("ArtCraft");
            ui.horizontal(|ui| {
                for fill in [t.bg, t.surface, t.control, t.line, t.accent, t.ink] {
                    let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
                    ui.painter().rect(rect, 0.0, fill, t.hairline(), egui::StrokeKind::Inside);
                }
            });
            if self.flags.extensions && widgets::button(ui, tl!("Open Extensions"), Kind::Secondary, ui.available_width()).clicked() {
                self.extensions.browse_themes();
                self.nightly.active = false;
                self.dialog = None;
                self.set_page(crate::Page::Extensions);
            }
        });
    }
}
