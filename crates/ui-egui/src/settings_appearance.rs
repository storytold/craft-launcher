//! Settings > Appearance, in three pages (`settings_nav`): Theme (mode, palette and logo, then the
//! ThemeCraft editor and the user's saved themes, one column that scrolls), Layout (density,
//! spacing, text size, icon size, card height, gap and hover, grouping the apps not installed) and
//! App icons (the custom app icons). The live preview is beside Theme and Layout
//! (`settings_theme_preview`); App icons has a card of its own.
//!
//! Invariant: every value is written live to `settings`, so the preview and the window behind
//! follow each click.

use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::brand::LogoStyle;
use crate::settings::IconSize;
use crate::settings_dialog::{CONTROL_W, context_card, note, setting_row};
use crate::settings_general::{card_scroll, fill_height, row_divider, rows_card, switch_row};
use crate::theme::{ThemeChoice, Tokens};
use crate::theme_suite::ThemeSource;
use crate::widgets::{self, Cell, Kind};

/// The height of one app icon row.
const ICON_ROW_H: f32 = 56.0;
/// The room a slider's value takes beside it ("200%").
const SPACING_VALUE_W: f32 = 48.0;
/// What Card height moves by, in percent points.
const HEIGHT_STEP: u16 = 5;
/// A logo tile's height, the height of the name under its logo, and the gap between tiles.
const LOGO_TILE_H: f32 = 84.0;
const LOGO_NAME_H: f32 = 28.0;
const LOGO_GAP: f32 = 8.0;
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

/// The logo styles as a grid of tiles, each showing its logo as the header draws it. Three to a
/// row, two where the card is narrow.
fn logo_grid(ui: &mut Ui, value: &mut LogoStyle) {
    let t = Tokens::get(ui.ctx());
    let width = ui.available_width();
    let columns = if width < 420.0 { 2.0 } else { 3.0 };
    ui.spacing_mut().item_spacing = vec2(LOGO_GAP, LOGO_GAP);
    let size = vec2(((width - LOGO_GAP * (columns - 1.0)) / columns).floor(), crate::settings_dialog::scaled(ui, LOGO_TILE_H));
    for style in LogoStyle::ALL {
        logo_tile(ui, value, style, size, &t);
    }
}

/// One logo style: its logo on the header's background, its name under it. The chosen tile has
/// the accent outline, the selected fill and stronger ink, and reports itself as selected.
fn logo_tile(ui: &mut Ui, value: &mut LogoStyle, style: LogoStyle, size: egui::Vec2, t: &Tokens) {
    let on = *value == style;
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let name_h = crate::settings_dialog::scaled(ui, LOGO_NAME_H);
    let stage = rect.with_max_y(rect.bottom() - name_h);
    let (fill, ink) = match (on, resp.hovered()) {
        (true, _) => (t.segment_selected, t.ink_strong),
        (false, true) => (t.hover, t.ink_strong),
        (false, false) => (t.sunken, t.muted),
    };
    ui.painter().rect_filled(rect, 0.0, fill);
    ui.painter().rect_filled(stage, 0.0, t.top_bar);
    // The header's size, or smaller where the tile is too narrow for the wordmark.
    let natural = crate::brand::size(style, false);
    let logo = natural * ((stage.width() - 24.0) / natural.x).min(1.0);
    crate::brand::paint(ui, style, false, egui::Rect::from_center_size(stage.center(), logo), t);
    let name = egui::FontId::proportional(crate::settings_dialog::scaled(ui, 12.0));
    ui.painter().text(rect.with_min_y(stage.bottom()).center(), egui::Align2::CENTER_CENTER, style.label(), name, ink);
    let outline = if on { egui::Stroke::new(2.0, t.accent) } else { t.hairline() };
    ui.painter().rect_stroke(rect, 0.0, outline, egui::StrokeKind::Inside);
    if resp.has_focus() {
        widgets::paint_focus_ring(ui, rect, t);
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, style.label()));
    if resp.on_hover_text(style.label()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *value = style;
    }
}

fn cell(label: &str) -> Cell<'_> {
    Cell { label, tip: label, count: None }
}

impl LauncherUi {
    /// The Theme picker's name for `source`: the launcher's own library theme by its name.
    fn theme_source_label(&self, source: ThemeSource) -> String {
        let own = self.settings.own_theme.as_deref().and_then(|id| craft_theme::ThemeId::parse_user(id).ok());
        match own.filter(|_| source == ThemeSource::Mine).and_then(|id| self.suite.theme(&id)) {
            // The name is the author's, not translated.
            Some(theme) => theme.name,
            None => source.label().to_owned(),
        }
    }

    /// Appearance > Theme, in one column: the choices ([`Self::theme_choices`]), the ThemeCraft
    /// lite editor ([`crate::settings_theme_editor`]) and the user's saved themes
    /// ([`crate::settings_theme_library`]).
    pub(crate) fn settings_appearance_theme(&mut self, ui: &mut Ui) {
        self.theme_choices(ui);
        self.settings_theme_editor(ui);
        self.settings_theme_library(ui);
    }

    /// Mode, palette and the header's logo.
    fn theme_choices(&mut self, ui: &mut Ui) {
        let mut theme_choice = self.settings.theme;
        let modes = ThemeChoice::ALL.map(|c| (c, cell(c.label())));
        let mut sources = ThemeSource::ALL.to_vec();
        if self.settings.own_theme.is_some() {
            sources.push(ThemeSource::Mine);
        }
        let labels: Vec<(ThemeSource, String)> = sources.into_iter().map(|source| (source, self.theme_source_label(source))).collect();
        let shown = self.theme_source_label(self.settings.theme_source);
        rows_card(ui, |ui| {
            setting_row(ui, tl!("Mode"), tl!("Follow the system or choose a mode."), |ui, _| {
                widgets::cells_filled(ui, &mut theme_choice, &modes, &[crate::settings_dialog::choice(ui, 3); 3]);
            });
            // Unsaved changes in the editor show in place of any theme picked here, so the picker
            // waits for them to be saved or discarded instead of seeming to do nothing.
            let drafting = self.suite.draft().is_some();
            let help = if drafting {
                tl!("Save or discard your theme changes below to pick another theme.")
            } else {
                tl!("Match suite follows the theme chosen in ThemeCraft.")
            };
            setting_row(ui, tl!("Theme"), help, |ui, label| {
                let source = &mut self.settings.theme_source;
                ui.add_enabled_ui(!drafting, |ui| {
                    crate::settings_dialog::picker(ui, "appearance-theme", shown, CONTROL_W, label, |ui| {
                        for (choice, name) in &labels {
                            ui.selectable_value(source, *choice, name.as_str());
                        }
                    });
                });
            });
            crate::settings_dialog::stacked_row(ui, tl!("Logo"), tl!("The ArtCraft logo in the header."), 10.0, |ui, _| {
                logo_grid(ui, &mut self.settings.logo);
            });
        });
        self.settings.theme = theme_choice;
    }

    /// Appearance > Layout: how much room controls, text and icons take, and how Apps is grouped.
    pub(crate) fn settings_appearance_layout(&mut self, ui: &mut Ui) {
        let previous_scale = self.settings.text_scale_pct;
        rows_card(ui, |ui| {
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
            setting_row(
                ui,
                tl!("Spacing"),
                tl!("Room between buttons, cells and sections. The launcher keeps it: themes do not carry spacing yet."),
                |ui, label| {
                    let pct = &mut self.settings.spacing_pct;
                    ui.label(RichText::new(format!("{pct}%")).monospace().size(crate::settings_dialog::scaled(ui, 12.0)));
                    crate::slider::slider(ui, pct, crate::density::SPACING, 10.0, CONTROL_W - SPACING_VALUE_W, label);
                },
            );
            setting_row(ui, tl!("Text size"), tl!("Scales text only. Controls and icons stay the same size."), |ui, label| {
                let mut pct = self.settings.text_scale_pct.unwrap_or(100);
                crate::settings_dialog::picker(ui, "appearance-text-scale", format!("{pct}%"), CONTROL_W, label, |ui| {
                    for scale in [90, 100, 110, 125] {
                        ui.selectable_value(&mut pct, scale, format!("{scale}%"));
                    }
                });
                if pct != self.settings.text_scale_pct.unwrap_or(100) {
                    self.settings.text_scale_pct = Some(pct);
                }
            });
            setting_row(ui, tl!("Icon size"), tl!("Sets app icon size on cards in Apps and Nightly."), |ui, _| {
                let sizes = [IconSize::Small, IconSize::Medium, IconSize::Large].map(|size| (size, cell(icon_size_label(size))));
                widgets::cells_filled(ui, &mut self.settings.icon_size, &sizes, &[crate::settings_dialog::choice(ui, 3); 3]);
            });
            self.card_height_row(ui);
            setting_row(ui, tl!("Card gap"), tl!("Room between cards in Apps and Nightly. At 0% the cards share their edges."), |ui, label| {
                let pct = &mut self.settings.card_gap_pct;
                ui.label(RichText::new(format!("{pct}%")).monospace().size(crate::settings_dialog::scaled(ui, 12.0)));
                crate::slider::slider(ui, pct, crate::card_style::GAP, 10.0, CONTROL_W - SPACING_VALUE_W, label);
            });
            switch_row(
                ui,
                &mut self.settings.card_colour_hover,
                tl!("Color on hover"),
                tl!("A card under the pointer takes its app's color in Apps and Nightly."),
            );
            switch_row(
                ui,
                &mut self.settings.group_not_installed,
                tl!("Group apps not installed"),
                tl!("Lists apps you have not installed in their own section at the bottom of Apps."),
            );
        });
        if self.settings.text_scale_pct != previous_scale {
            self.apply_text_scale(ui.ctx());
        }
    }

    /// Card height: a percentage, or one of the shapes the slider snaps to (`card_style`). The
    /// marks under the track are the shapes in reach for the cards as wide as they are now. On a
    /// shape, the value and the helper name it, and the cards keep it at any window size.
    fn card_height_row(&mut self, ui: &mut Ui) {
        use crate::card_style::{self, CardRatio};
        let base = crate::card_parts::card_own_height(ui, self.settings.icon_size);
        let width = crate::catalog_layout::CatalogLayout::card_width(ui.ctx(), self.settings.icon_size);
        let stops = card_style::stops(base, width);
        let locked = card_style::CardStyle::of(&self.settings).ratio;
        // The thumb stays beside the shape's mark, which moves as the window changes the cards'
        // width. The percentage is kept on the slider's step: the slider rounds a value between
        // steps by itself, and that would read as a change nobody made. The shape, not the
        // percentage, gives a locked card its exact height.
        if let Some(&(_, at)) = stops.iter().find(|(ratio, _)| Some(*ratio) == locked) {
            self.settings.card_height_pct = (at + HEIGHT_STEP / 2) / HEIGHT_STEP * HEIGHT_STEP;
        }
        let helper = match locked {
            Some(CardRatio::SQUARE) => tl!("Square cards (1:1). They keep this shape at any window size.").to_owned(),
            Some(ratio) => {
                crate::i18n::fmt(tl!("Cards are {ratio}, width to height. They keep this shape at any window size."), &[("ratio", &ratio.label())])
            }
            None => tl!("How tall cards are in Apps and Nightly. The marks are fixed shapes, such as square.").to_owned(),
        };
        setting_row(ui, tl!("Card height"), &helper, |ui, label| {
            let value = locked.map_or_else(|| format!("{}%", self.settings.card_height_pct), CardRatio::label);
            ui.label(RichText::new(value).monospace().size(crate::settings_dialog::scaled(ui, 12.0)));
            let mut pct = self.settings.card_height_pct;
            let slider = crate::slider::slider(ui, &mut pct, card_style::HEIGHT, f64::from(HEIGHT_STEP), CONTROL_W - SPACING_VALUE_W, label);
            let range = f64::from(*card_style::HEIGHT.start())..=f64::from(*card_style::HEIGHT.end());
            crate::slider::paint_marks(ui, &slider, range, stops.iter().map(|(_, at)| f64::from(*at)));
            if pct != self.settings.card_height_pct {
                // The pointer stays on a shape while it is near the mark, on the frame it lets go
                // too (the slider still follows it then, and is no longer dragged). A key press
                // from a shape always leaves it, or the arrow keys could never step off.
                let skip = locked.filter(|_| slider.interact_pointer_pos().is_none());
                self.settings.card_ratio = card_style::snap(pct, &stops, skip).map(|(ratio, _)| ratio);
                self.settings.card_height_pct = pct;
            }
        });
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

    /// The card beside App icons: which apps take a custom icon. The live preview is about the
    /// theme and the sizes, so it stays with Theme and Layout.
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
            card_scroll(ui, "custom-app-icons", height, |ui| {
                for entry in &self.entries {
                    let app = entry.app;
                    // The same apps the Apps page lists: not ones hidden there, and not ones that
                    // only have a Nightly build (they have no card to show the icon on).
                    if app.kind != artcraft_launcher_core::catalog::AppKind::Official || !self.in_filter(entry, crate::settings::Filter::All) {
                        continue;
                    }
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), crate::settings_dialog::row_scaled(ui, ICON_ROW_H)), egui::Sense::hover());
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
                        let shortcut = self.shortcut_icons.get(app.id).filter(|_| custom && self.settings.update_app_shortcuts);
                        let state = shortcut.map_or_else(|| state.to_owned(), |shortcut| format!("{state} · {}", shortcut.label()));
                        ui.label(RichText::new(state).size(crate::settings_dialog::scaled(ui, 12.0)).color(ink));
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
