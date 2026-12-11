//! Settings > Appearance: mode, theme, logo, density, text size and icon size, the custom app icons,
//! and the live preview beside them (Jeremy's design, 05/12).
//!
//! Invariants: every value is written live to `settings`, so the preview and the window behind
//! follow each click. The preview draws real values only (the installed version, the chosen
//! sizes); it invents no state.

use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::brand::LogoStyle;
use crate::settings::IconSize;
use crate::settings_dialog::{context_card, setting_row};
use crate::settings_general::{card_scroll, fill_height, row_divider, rows_card, switch_row};
use crate::theme::{ThemeChoice, Tokens};
use crate::widgets::{self, Cell, Kind};

/// The height of one app icon row.
const ICON_ROW_H: f32 = 56.0;
/// Three-way and two-way choices share one total width, so the controls line up down the card.
const THIRD: f32 = 86.0;
const HALF: f32 = 129.0;
/// The pickers are as wide as the segmented choices.
const PICKER_W: f32 = 3.0 * 86.0;
/// A logo tile's height, the height of the name under its logo, and the gap between tiles.
const LOGO_TILE_H: f32 = 84.0;
const LOGO_NAME_H: f32 = 28.0;
const LOGO_GAP: f32 = 8.0;
/// The fewest app rows the list shows. It grows past that to the bottom of the settings page.
const ICON_ROWS_SHOWN: f32 = 5.0;

fn icon_size_label(size: IconSize) -> &'static str {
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
    pub(crate) fn settings_appearance(&mut self, ui: &mut Ui) {
        let mut theme_choice = self.settings.theme;
        let modes = ThemeChoice::ALL.map(|c| (c, cell(c.label())));
        let previous_scale = self.settings.text_scale_pct;
        rows_card(ui, |ui| {
            setting_row(ui, tl!("Mode"), tl!("Follow the system or choose a mode."), |ui, _| {
                widgets::cells_filled(ui, &mut theme_choice, &modes, &[crate::settings_dialog::choice(ui, THIRD); 3]);
            });
            setting_row(ui, tl!("Theme"), tl!("Launcher color palette."), |ui, label| {
                if self.flags.themecraft_sync {
                    let mut selected = "ArtCraft";
                    crate::settings_dialog::picker(ui, "appearance-theme", selected, PICKER_W, label, |ui| {
                        ui.selectable_value(&mut selected, "ArtCraft", "ArtCraft");
                    });
                } else {
                    ui.label("ArtCraft");
                }
            });
            crate::settings_dialog::stacked_row(ui, tl!("Logo"), tl!("The ArtCraft logo in the header."), 10.0, |ui, _| {
                logo_grid(ui, &mut self.settings.logo);
            });
            setting_row(ui, tl!("Density"), tl!("Comfortable gives controls more room."), |ui, _| {
                let options = [(true, cell(tl!("Compact"))), (false, cell(tl!("Comfortable")))];
                let previous = self.settings.compact_density;
                widgets::cells_filled(ui, &mut self.settings.compact_density, &options, &[crate::settings_dialog::choice(ui, HALF); 2]);
                if self.settings.compact_density != previous {
                    // What this pass drew so far has the old density. Draw the pass again, so the
                    // frame that is shown is one density from top to bottom.
                    ui.ctx().request_discard("the density changed");
                }
            });
            setting_row(ui, tl!("Text size"), tl!("Scales text only. Controls and icons stay the same size."), |ui, label| {
                let mut pct = self.settings.text_scale_pct.unwrap_or(100);
                crate::settings_dialog::picker(ui, "appearance-text-scale", format!("{pct}%"), PICKER_W, label, |ui| {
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
                widgets::cells_filled(ui, &mut self.settings.icon_size, &sizes, &[crate::settings_dialog::choice(ui, THIRD); 3]);
            });
        });
        ui.add_space(14.0);
        if self.settings.text_scale_pct != previous_scale {
            self.apply_text_scale(ui.ctx());
        }
        self.settings.theme = theme_choice;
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
            let state = host.sync_app_shortcut(app, Some(location), true, &self.settings.icon_prefs()).unwrap_or_else(|error| {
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
    pub(crate) fn restore_app_shortcuts(&mut self, apps: &[&'static artcraft_launcher_core::CraftApp], host: &mut dyn Host) -> bool {
        let mut failures = Vec::new();
        for app in apps {
            let location = self.entry(app.id).and_then(|entry| entry.installed.as_ref()).map(|installed| installed.location.clone());
            match host.sync_app_shortcut(app, location.as_deref(), false, &self.settings.icon_prefs()) {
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

    /// Reset for one app: its shortcuts first, then its own picture. A failure is a toast and the
    /// app keeps its picture; whether it was reset.
    fn reset_own_icon(&mut self, ctx: &egui::Context, host: &mut dyn Host, app: &'static artcraft_launcher_core::CraftApp) -> bool {
        if host.app_shortcuts_supported() && !self.restore_app_shortcuts(&[app], host) {
            return false;
        }
        match host.reset_app_icon(app) {
            Ok(()) => {
                // Gone before the reload, so the reload does not restore the shortcuts a second time.
                // The texture goes with it: a reload that then fails must not keep a deleted picture.
                self.icon_sources.remove(app.id);
                crate::icons::set_custom(ctx, app.id, None);
                true
            }
            Err(error) => {
                self.toast_from_ui(format!("{}: {error}", app.name), true);
                false
            }
        }
    }

    /// Makes `name` the active icon pack (`None`: no pack, the apps keep their own pictures). Apps
    /// that are not locked lose their own picture to the pack; one whose reset fails keeps it.
    pub(crate) fn use_icon_pack(&mut self, ctx: &egui::Context, host: &mut dyn Host, name: Option<&str>) {
        if let Some(name) = name {
            // The list may be old: a pack removed by hand must be found before any picture goes.
            match host.icon_pack_exists(name) {
                Ok(true) => {}
                Ok(false) => return self.icon_packs_ui.forget(),
                Err(error) => return self.toast_from_ui(format!("{name}: {error}"), true),
            }
            let apps: Vec<_> = self
                .entries
                .iter()
                .map(|entry| entry.app)
                .filter(|app| !self.settings.locked_icons.contains_key(app.id) && self.icon_sources.get(app.id) == Some(&crate::IconSource::Own))
                .collect();
            for app in apps {
                self.reset_own_icon(ctx, host, app);
            }
        }
        self.settings.active_icon_pack = name.map(str::to_owned);
        self.reload_app_icons(ctx, host, None);
    }

    /// After a pack was edited or deleted (`deleted` names the packs that are gone): a deleted
    /// active pack is no longer picked, and every app shows what the host now resolves for it.
    pub(crate) fn after_pack_change(&mut self, ctx: &egui::Context, host: &mut dyn Host, deleted: &[&str]) {
        if self.settings.active_icon_pack.as_deref().is_some_and(|active| deleted.contains(&active)) {
            self.settings.active_icon_pack = None;
        }
        // A lock pinned to a deleted name must not pick up a new pack of the same name.
        for pin in self.settings.locked_icons.values_mut().filter(|pin| pin.as_deref().is_some_and(|name| deleted.contains(&name))) {
            *pin = None;
        }
        self.reload_app_icons(ctx, host, None);
    }

    /// One row per ArtCraft app: its icon, whether that icon is the person's own, and the buttons
    /// that set, change or reset it. Community apps keep the icons they ship.
    pub(crate) fn settings_app_icons(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(widgets::heading(tl!("Custom app icons"), crate::settings_dialog::scaled(ui, 15.0), t.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let note = tl!("ArtCraft apps only · Community apps keep their own icons");
                ui.add(egui::Label::new(RichText::new(note).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted)).truncate());
            });
        });
        ui.add_space(10.0);
        let mut failure = None;
        // Shortcut work waits until the rows are drawn: it needs `self` whole.
        let (mut new_icon, mut reset, mut lock, mut switched) = (None, None, None, false);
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
                    let source = self.icon_sources.get(app.id);
                    let locked = self.settings.locked_icons.contains_key(app.id);
                    line.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add_space(10.0);
                        ui.strong(app.name);
                        let (state, ink) = match source {
                            Some(crate::IconSource::Own) => (tl!("Custom icon").to_owned(), t.accent_ink),
                            Some(crate::IconSource::Pack(name)) => (crate::i18n::fmt(tl!("Pack: {name}"), &[("name", name)]), t.accent_ink),
                            None => (tl!("Default icon").to_owned(), t.muted),
                        };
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
                        } else if source == Some(&crate::IconSource::Own)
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
                        // The state is in the text, not only in the button's look.
                        let text = if locked { tl!("Locked") } else { tl!("Lock") };
                        let kind = if locked { Kind::Primary } else { Kind::Secondary };
                        let name = format!("{text} · {}", app.name);
                        let toggle = widgets::labelled_button(ui, text, &name, kind, 84.0);
                        toggle.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, locked, &name));
                        if toggle.on_hover_text(app.name).clicked() {
                            lock = Some(app);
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
        // The picked picture is the app's own, as the host saved it: no second read is needed to
        // say so. `sync_app_shortcuts` puts it on the shortcuts on the next pass.
        let ctx = ui.ctx().clone();
        if let Some(id) = new_icon {
            self.icon_sources.insert(id, crate::IconSource::Own);
            self.shortcut_icons.remove(id);
            self.shortcut_resets_unfinished.remove(id);
        }
        // Reset puts the shortcuts back even with the switch off: they may hold an icon from
        // when it was on. The shortcuts come first, and the picture stays if they could not be
        // put back: a shortcut may still show it, and the row keeps its Reset to try again.
        if let Some(app) = reset
            && self.reset_own_icon(&ctx, host, app)
        {
            self.reload_app_icons(&ctx, host, Some(&[app.id]));
        }
        // A lock pins the app to the pack it shows now (none when it shows its own picture or the
        // default); an unlock lets it follow the active pack. No file is written.
        if let Some(app) = lock {
            if self.settings.locked_icons.remove(app.id).is_none() {
                let pinned = match self.icon_sources.get(app.id) {
                    Some(crate::IconSource::Pack(name)) => Some(name.clone()),
                    _ => None,
                };
                self.settings.locked_icons.insert(app.id.to_owned(), pinned);
            }
            self.reload_app_icons(&ctx, host, Some(&[app.id]));
        }
        if switched && !self.settings.update_app_shortcuts {
            let apps: Vec<_> = self.entries.iter().map(|entry| entry.app).filter(|app| crate::icons::custom(ui.ctx(), app.id).is_some()).collect();
            self.restore_app_shortcuts(&apps, host);
        }
    }

    /// The cards beside Appearance: a sample app card that follows the choices, then ThemeCraft.
    pub(crate) fn settings_appearance_cards(&mut self, ui: &mut Ui) {
        context_card(ui, tl!("Live preview"), 0.0, |ui| {
            let Some(app) = artcraft_launcher_core::CraftApp::by_id("photocraft") else { return };
            let t = Tokens::get(ui.ctx());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(RichText::new(self.settings.theme.label()).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.accent_ink));
                let rest = format!(
                    " · {} · {}% · {}",
                    if self.settings.compact_density { tl!("Compact") } else { tl!("Comfortable") },
                    self.settings.text_scale_pct.unwrap_or(100),
                    icon_size_label(self.settings.icon_size)
                );
                ui.label(RichText::new(rest).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
            });
            ui.add_space(10.0);
            // Half the catalogue's icon for this setting: the sample is a small card.
            let icon = crate::catalog_layout::CatalogLayout::new(1280.0, self.settings.icon_size).icon / 2.0;
            let version = self.entry(app.id).and_then(|entry| entry.installed_label());
            let mut open = false;
            egui::Frame::new().fill(t.top_bar).stroke(t.hairline()).inner_margin(12).show(ui, |ui| {
                // The header's logo, as chosen, on the header's own background.
                let logo = crate::brand::size(self.settings.logo, false);
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), crate::brand::MARK), egui::Sense::hover());
                let rect = egui::Rect::from_min_size(egui::pos2(row.left(), row.center().y - logo.y / 2.0), logo);
                crate::brand::paint(ui, self.settings.logo, false, rect, &t);
                ui.add_space(10.0);
                crate::boxes::surface(&t).inner_margin(14).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if let Some(image) = crate::icons::app_image(ui.ctx(), app.id, true) {
                            ui.add(image.fit_to_exact_size(vec2(icon, icon)));
                        }
                        ui.vertical(|ui| {
                            widgets::wordmark(ui, app, 16.0);
                            if let Some(version) = version {
                                ui.label(RichText::new(version).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
                            }
                        });
                    });
                    ui.add_space(crate::density::block_gap(ui));
                    ui.add(egui::Label::new(crate::i18n::tr_ctx(crate::i18n::current(), app.id, app.tagline)).truncate());
                    ui.add_space(crate::density::block_gap(ui));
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
            ui.add(egui::Label::new(RichText::new(help).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted)).wrap());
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
