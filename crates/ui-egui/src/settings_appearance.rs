//! Settings > Appearance, the two pages that are no theme's (`settings_nav`): Display (the
//! choices that are the same for every theme: mode, density, text size, icon size) and App icons
//! (the custom app icons). The live preview is beside them (`settings_theme_preview`); App icons
//! has a note card of its own above it. Themes and Customize are in `settings_theme_tiles` and
//! `settings_theme_builder`.
//!
//! Invariant: every value here is written live to `settings`, so the preview and the window behind
//! follow each click. What a theme owns (its cards, its logo, its spacing) is not here: it goes
//! through the Customize page's draft. Density and Text size resolve as the suite's Size and text
//! size, which themes do not carry (storytold/craft-libs#9114).

use crate::controls::Controls as _;
use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::settings::IconSize;
use crate::settings_dialog::{CONTROL_W, context_card, note, setting_row};
use crate::settings_general::{card_scroll, fill_height, row_divider, rows_card, switch_row};
use crate::theme::ThemeChoice;
use crate::theme::Tokens;
use crate::widgets::{self, Cell, Kind};

/// The height of one app icon row.
const ICON_ROW_H: f32 = 56.0;
/// The fewest app rows the list shows. It grows past that to the bottom of the settings page.
const ICON_ROWS_SHOWN: f32 = 5.0;

pub(crate) fn icon_size_label(size: IconSize) -> &'static str {
    match size {
        IconSize::Small => tl!("Small"),
        IconSize::Medium => tl!("Medium"),
        IconSize::Large => tl!("Large"),
    }
}

/// What became of an app's shortcuts when its custom icon was put on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutIcon {
    /// At least one of the person's own shortcuts shows the icon.
    Updated,
    /// The app's shortcuts are shared by every account, and those are not changed.
    Shared,
    /// The app is not installed, or has no shortcut that may be changed.
    NoneFound,
    /// The host reported an error (shown once as a toast).
    Failed,
}

impl ShortcutIcon {
    fn label(self) -> &'static str {
        match self {
            Self::Updated => tl!("Shortcut updated"),
            Self::Shared => tl!("Shortcut is shared by all users"),
            Self::NoneFound => tl!("No shortcut to update"),
            Self::Failed => tl!("Shortcut not updated"),
        }
    }
}

/// The switch's helper names what this system calls an app's shortcut.
fn shortcuts_helper() -> &'static str {
    if cfg!(windows) {
        tl!("Also update desktop and Start menu shortcut icons when you set a custom app icon")
    } else {
        tl!("Also update the app's menu icon when you set a custom app icon")
    }
}

fn cell(label: &str) -> Cell<'_> {
    Cell { label, tip: label, count: None }
}

impl LauncherUi {
    /// Appearance > Display: the mode, and how much room controls, text and icons take. The same
    /// for every theme.
    pub(crate) fn settings_appearance_display(&mut self, ui: &mut Ui) {
        let previous_scale = self.settings.text_scale_pct;
        rows_card(ui, |ui| {
            let modes = ThemeChoice::ALL.map(|c| (c, cell(c.label())));
            setting_row(ui, tl!("Mode"), tl!("Follow the system or choose a mode. The same for every theme."), |ui, _| {
                widgets::cells_filled(ui, &mut self.settings.theme, &modes, &[crate::settings_dialog::choice(ui, 3); 3]);
            });
            setting_row(ui, tl!("Density"), tl!("Comfortable gives controls more room."), |ui, _| {
                let options = [(true, cell(tl!("Compact"))), (false, cell(tl!("Comfortable")))];
                let previous = self.settings.compact_density;
                widgets::cells_filled(ui, &mut self.settings.compact_density, &options, &[crate::settings_dialog::choice(ui, 2); 2]);
                if self.settings.compact_density != previous {
                    // What this pass drew so far has the old density. Draw the pass again, so the
                    // frame that is shown is one density from top to bottom.
                    ui.ctx().request_discard("the density changed");
                }
            });
            setting_row(ui, tl!("Text size"), tl!("Scales text only. Controls and icons stay the same size."), |ui, label| {
                let mut pct = self.settings.text_scale_pct.unwrap_or(100);
                crate::settings_dialog::picker(ui, "appearance-text-scale", format!("{pct}%"), CONTROL_W, label, |ui| {
                    for scale in [90, 100, 110, 125] {
                        ui.choose(&mut pct, scale, format!("{scale}%"));
                    }
                });
                if pct != self.settings.text_scale_pct.unwrap_or(100) {
                    self.settings.text_scale_pct = Some(pct);
                }
            });
            setting_row(
                ui,
                tl!("Icon size"),
                tl!("Sets app icon size on cards in Apps and Nightly. The View button in Apps sets it too."),
                |ui, _| {
                    let sizes = [IconSize::Small, IconSize::Medium, IconSize::Large].map(|size| (size, cell(icon_size_label(size))));
                    widgets::cells_filled(ui, &mut self.settings.icon_size, &sizes, &[crate::settings_dialog::choice(ui, 3); 3]);
                },
            );
        });
        if self.settings.text_scale_pct != previous_scale {
            self.apply_text_scale(ui.ctx());
        }
    }

    /// Puts each custom icon on its app's shortcuts once, while "Update app shortcuts" is on. An
    /// app is done when it is in `shortcut_icons`; taking it out (a new icon) has it done again.
    /// It waits for detection, which says where the app is installed.
    // shortcut: an app update can write its shortcut again with the default icon, and this runs
    // again only at the next launcher start; hook the install-finished event if that is reported.
    pub(crate) fn sync_app_shortcuts(&mut self, ctx: &egui::Context, host: &mut dyn Host) {
        if !self.settings.update_app_shortcuts || !self.caps.manage_apps || !host.app_shortcuts_supported() {
            return;
        }
        let mut failures = Vec::new();
        for entry in &self.entries {
            let app = entry.app;
            if !entry.detected || self.shortcut_icons.contains_key(app.id) || crate::icons::custom(ctx, app.id).is_none() {
                continue;
            }
            // Not installed yet: it is done once it is, not marked done now with nothing to change.
            let Some(location) = entry.installed.as_ref().map(|installed| installed.location.as_str()) else { continue };
            let state = host.sync_app_shortcut(app, Some(location), true).unwrap_or_else(|error| {
                failures.push(format!("{}: {error}", app.name));
                ShortcutIcon::Failed
            });
            self.shortcut_icons.insert(app.id, state);
        }
        if !failures.is_empty() {
            self.toast(failures.join("\n"), true);
        }
    }

    /// Puts the shortcuts of `apps` back as they were before their custom icons. Whether every
    /// one was put back; a failure is shown as a toast.
    fn restore_app_shortcuts(&mut self, apps: &[&'static artcraft_launcher_core::CraftApp], host: &mut dyn Host) -> bool {
        let mut failures = Vec::new();
        for app in apps {
            let location = self.entry(app.id).and_then(|entry| entry.installed.as_ref()).map(|installed| installed.location.clone());
            match host.sync_app_shortcut(app, location.as_deref(), false) {
                Ok(_) => {
                    self.shortcut_icons.remove(app.id);
                    self.shortcut_resets_unfinished.remove(app.id);
                }
                // Kept as done, not taken out: taking it out would have `sync_app_shortcuts` put
                // the icon back on the shortcuts that were restored, before Reset is tried again.
                Err(error) => {
                    failures.push(format!("{}: {error}", app.name));
                    self.shortcut_icons.insert(app.id, ShortcutIcon::Failed);
                    self.shortcut_resets_unfinished.insert(app.id);
                }
            }
        }
        let done = failures.is_empty();
        if !done {
            self.toast_from_ui(failures.join("\n"), true);
        }
        done
    }

    /// The card beside App icons, above the live preview: which apps take a custom icon.
    pub(crate) fn settings_app_icons_card(&mut self, ui: &mut Ui) {
        context_card(ui, tl!("Custom app icons"), 0.0, |ui| {
            note(ui, tl!("ArtCraft apps only · Community apps keep their own icons"));
        });
    }

    /// One row per ArtCraft app: its icon, whether that icon is the person's own, and the buttons
    /// that set, change or reset it. Community apps keep the icons they ship.
    pub(crate) fn settings_app_icons(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        let mut failure = None;
        // Shortcut work waits until the rows are drawn: it needs `self` whole.
        let (mut new_icon, mut reset, mut switched) = (None, None, false);
        let shortcuts = host.app_shortcuts_supported();
        rows_card(ui, |ui| {
            if shortcuts {
                let mut on = self.settings.update_app_shortcuts;
                switched = switch_row(ui, &mut on, tl!("Update app shortcuts"), shortcuts_helper()).changed();
                self.settings.update_app_shortcuts = on;
            }
            let height = fill_height(ui, ICON_ROWS_SHOWN * crate::settings_dialog::row_scaled(ui, ICON_ROW_H));
            // The same apps the Apps page lists: not ones hidden there, and not ones that only
            // have a Nightly build (they have no card to show the icon on).
            let listed = |this: &Self, entry: &crate::model::AppEntry| {
                entry.app.kind == artcraft_launcher_core::catalog::AppKind::Official && this.in_filter(entry, crate::settings::Filter::All)
            };
            let rows = self.entries.iter().filter(|entry| listed(self, entry)).count();
            // Rows that are over the list by a few points give them up, so the last one is whole.
            let row_h = crate::settings_general::fitted_row(crate::settings_dialog::row_scaled(ui, ICON_ROW_H), rows, height);
            card_scroll(ui, "custom-app-icons", height, |ui| {
                for entry in &self.entries {
                    let app = entry.app;
                    if !listed(self, entry) {
                        continue;
                    }
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), egui::Sense::hover());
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
                        ui.caption(egui::RichText::from(app.name).strong());
                        let (state, ink) = if custom { (tl!("Custom icon"), t.accent_ink) } else { (tl!("Default icon"), t.muted) };
                        let shortcut = self.shortcut_icons.get(app.id).filter(|_| custom && self.settings.update_app_shortcuts);
                        let state = shortcut.map_or_else(|| state.to_owned(), |shortcut| format!("{state} · {}", shortcut.label()));
                        ui.caption(RichText::new(state).size(crate::settings_dialog::scaled(ui, 12.0)).color(ink));
                    });
                    line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Named for the app, so two "Set icon" buttons are not the same control to a screen reader.
                        let label = if custom { tl!("Change") } else { tl!("Set icon") };
                        let change =
                            widgets::labelled_button(ui, label, &format!("{label} · {}", app.name), Kind::Secondary, 96.0).on_hover_text(app.name);
                        let result = if change.clicked() {
                            host.change_app_icon(app).map(|image| {
                                if let Some(image) = image {
                                    crate::icons::set_custom(ui.ctx(), app.id, Some(image));
                                    new_icon = Some(app.id);
                                }
                            })
                        } else if custom
                            && widgets::labelled_button(ui, tl!("Reset"), &format!("{} · {}", tl!("Reset"), app.name), Kind::Secondary, 74.0)
                                .on_hover_text(app.name)
                                .clicked()
                        {
                            // Done below, shortcuts first: it needs `self` whole.
                            reset = Some(app);
                            Ok(())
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
        if let Some(message) = failure {
            self.toast_from_ui(message, true);
        }
        // A new icon is put on the shortcuts by `sync_app_shortcuts`, on the next pass.
        if let Some(id) = new_icon {
            self.shortcut_icons.remove(id);
            self.shortcut_resets_unfinished.remove(id);
        }
        // Reset puts the shortcuts back even with the switch off: they may hold an icon from
        // when it was on. The shortcuts come first, and the picture stays if they could not be
        // put back: a shortcut may still show it, and the row keeps its Reset to try again.
        if let Some(app) = reset
            && (!shortcuts || self.restore_app_shortcuts(&[app], host))
        {
            match host.reset_app_icon(app) {
                Ok(()) => crate::icons::set_custom(ui.ctx(), app.id, None),
                Err(error) => self.toast_from_ui(format!("{}: {error}", app.name), true),
            }
        }
        if switched && !self.settings.update_app_shortcuts {
            let apps: Vec<_> = self.entries.iter().map(|entry| entry.app).filter(|app| crate::icons::custom(ui.ctx(), app.id).is_some()).collect();
            self.restore_app_shortcuts(&apps, host);
        }
    }
}
