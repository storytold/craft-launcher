//! The Settings dialog: a large card in the shape of the app page (see `sheet.rs`), with the
//! groups of settings in boxes, two columns once the window is wide enough.

use artcraft_launcher_core::PackageKind;
use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::settings_nav::SubPage;
use crate::sheet;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Kind};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Category {
    #[default]
    General,
    Updates,
    Appearance,
    Storage,
    Agents,
    AiConnections,
    Fonts,
    Extensions,
    Advanced,
}

impl Category {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::General => tl!("General"),
            Self::Updates => tl!("Updates"),
            Self::Appearance => tl!("Appearance"),
            Self::Storage => tl!("Storage"),
            Self::Agents => tl!("MCP connections"),
            Self::AiConnections => tl!("API & Local Models"),
            Self::Fonts => tl!("Fonts"),
            Self::Extensions => tl!("Extensions"),
            Self::Advanced => tl!("Advanced"),
        }
    }
}

/// A label with its control at the right; the control drops under the label when they don't fit.
///
/// The control receives the label's node id so it can be associated with the visible text for
/// accessibility (0.37's kittest fails unnamed input widgets).
fn row(ui: &mut Ui, label: &str, control_width: f32, add: &mut dyn FnMut(&mut Ui, egui::Id)) {
    let t = Tokens::get(ui.ctx());
    let rtl = crate::i18n::current().rtl();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let label_width = ui.painter().layout_no_wrap(label.to_string(), font, t.ink).size().x;
    if label_width + control_width + ui.spacing().item_spacing.x > ui.available_width() {
        let label = ui.label(label);
        add(ui, label.id);
    } else {
        let outer = if rtl { egui::Layout::right_to_left(egui::Align::Center) } else { egui::Layout::left_to_right(egui::Align::Center) };
        let inner = if rtl { egui::Layout::left_to_right(egui::Align::Center) } else { egui::Layout::right_to_left(egui::Align::Center) };
        ui.allocate_ui_with_layout(vec2(ui.available_width(), crate::density::control_h(ui)), outer, |ui| {
            let label = ui.label(label);
            ui.with_layout(inner, |ui| {
                // A ComboBox grows to the width its layout offers, so leaving it loose made it
                // start at the label's last glyph and paint over the words at a narrow dialog
                // width. A fixed-width allocation at the opposite edge keeps it clear of the label
                // and still leaves the dialog itself as narrow as before.
                let width = control_width.min(ui.available_width());
                ui.allocate_ui_with_layout(vec2(width, crate::density::control_h(ui)), outer, |ui| {
                    add(ui, label.id);
                });
            });
        });
    }
}

/// A row of a settings card: its name and a line of help at the left, its control at the right
/// (under them when the card is narrow), and the row divider (`settings_general::row_divider`).
/// Settings grows with the window: its usual size up to [`SCALE_FROM`] points wide, then evenly
/// larger up to [`SCALE_MAX`] at [`SCALE_TO`], so the text is not small on a large screen.
const SCALE_FROM: f32 = 1440.0;
const SCALE_TO: f32 = 2560.0;
const SCALE_MAX: f32 = 1.25;

/// How much larger Settings is drawn in a window `width` points wide.
fn window_scale(width: f32) -> f32 {
    1.0 + ((width - SCALE_FROM) / (SCALE_TO - SCALE_FROM)).clamp(0.0, 1.0) * (SCALE_MAX - 1.0)
}

/// `points` at the scale of the Settings page `ui` is in. The page sets its body text size from
/// [`window_scale`] and every child inherits it, so the scale is read back from that size: text,
/// row heights and column widths all follow the one number, and a `ui` outside Settings (a
/// dialog that shares these helpers) keeps the scale 1.
pub(crate) fn scaled(ui: &Ui, points: f32) -> f32 {
    points * egui::TextStyle::Body.resolve(ui.style()).size / theme::Skin::LAUNCHER.body_size
}

/// The size of one cell of a segmented choice in a Settings row, `width` wide.
pub(crate) fn choice(ui: &Ui, width: f32) -> egui::Vec2 {
    vec2(width, crate::density::sized(ui, 40.0))
}

/// A fixed row height of a Settings list (`points` is its Comfortable height): at the density,
/// then at the scale of the page ([`scaled`]).
pub(crate) fn row_scaled(ui: &Ui, points: f32) -> f32 {
    scaled(ui, crate::density::row_h(ui, points))
}

/// The space above the name in a [`setting_row`].
const SETTING_ROW_LEAD: f32 = 10.0;

/// The height `label` and the `helper` line under it take when both wrap at `width`: what
/// `ui.strong(label)` then `settings_general::note(ui, helper)` add to a vertical `ui`.
fn text_block_height(ui: &Ui, label: &str, helper: &str, width: f32) -> f32 {
    let color = ui.visuals().text_color();
    let name = ui.painter().layout(label.to_owned(), egui::TextStyle::Body.resolve(ui.style()), color, width);
    let help = ui.painter().layout(helper.to_owned(), egui::FontId::proportional(scaled(ui, 12.0)), color, width);
    name.size().y + ui.spacing().item_spacing.y + help.size().y
}

pub(crate) fn setting_row(ui: &mut Ui, label: &str, helper: &str, control: impl FnOnce(&mut Ui, egui::Id)) {
    let width = ui.available_width();
    // The text takes a share of the row and the control the rest, at the right. A control wider
    // than that rest (a narrow card, a longer translation, a larger text size) goes under the text
    // instead of over it. Its width is known only once it is drawn: a pass that finds the control
    // over the text keeps that width and is drawn again, and the row stays stacked until the room
    // beside the text holds the width.
    let text_width = (width * 0.47).floor();
    let room = width - text_width - ui.spacing().item_spacing.x;
    let too_wide_id = ui.scope_id().with(("setting-row-too-wide", label));
    if width < 440.0 || ui.data(|d| d.get_temp::<f32>(too_wide_id)).is_some_and(|needed| needed > room) {
        stacked_row(ui, label, helper, 10.0, control);
        return;
    }
    let rtl = crate::i18n::current().rtl();
    let outer = if rtl { egui::Layout::right_to_left(egui::Align::Center) } else { egui::Layout::left_to_right(egui::Align::Center) };
    let inner = if rtl { egui::Layout::left_to_right(egui::Align::Center) } else { egui::Layout::right_to_left(egui::Align::Center) };
    // The row is its fixed height at least, and taller when the name and help need it (a help
    // line that wraps, a larger text size), so the text never crosses the divider of the next row.
    let text_height = SETTING_ROW_LEAD + text_block_height(ui, label, helper, text_width);
    let height = (text_height + 4.0).max(row_scaled(ui, 62.0));
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    let mut line = ui.new_child(egui::UiBuilder::new().id_salt(label).max_rect(rect).layout(outer));
    let text = if rtl {
        line.allocate_ui_with_layout(vec2(text_width, height), egui::Layout::top_down(egui::Align::Max), |ui| {
            ui.set_max_width(text_width);
            ui.add_space(SETTING_ROW_LEAD);
            let label = ui.strong(label);
            note(ui, helper);
            label.id
        })
    } else {
        line.vertical(|ui| {
            ui.set_max_width(text_width);
            ui.add_space(SETTING_ROW_LEAD);
            let label = ui.strong(label);
            note(ui, helper);
            label.id
        })
    };
    let id = text.inner;
    let drawn = line
        .with_layout(inner, |ui| {
            if rtl {
                ui.scope_builder(egui::UiBuilder::new().layout(outer), |ui| control(ui, id)).response.rect
            } else {
                ui.horizontal(|ui| control(ui, id)).response.rect
            }
        })
        .inner;
    let overlaps = if rtl { drawn.right() > text.response.rect.left() } else { drawn.left() < text.response.rect.right() };
    if overlaps {
        ui.data_mut(|d| d.insert_temp(too_wide_id, drawn.width()));
        ui.ctx().request_discard("a Settings control is wider than the room beside its text");
    }
    crate::settings_general::row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
}

/// A [`setting_row`] whose control is under its name and help at any width, for controls too wide
/// to share the line with them. `pad` is the space above and below.
pub(crate) fn stacked_row(ui: &mut Ui, label: &str, helper: &str, pad: f32, control: impl FnOnce(&mut Ui, egui::Id)) {
    let start = ui.cursor().top();
    ui.add_space(pad);
    let id = ui.strong(label).id;
    note(ui, helper);
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| control(ui, id));
    ui.add_space(pad);
    let bottom = ui.cursor().top();
    if bottom > start {
        crate::settings_general::row_divider(ui, ui.max_rect().x_range(), start, bottom);
    }
}

/// A dropdown in a Settings row, drawn as the toolbar's (`bar::dropdown_style`). `shown` is the
/// text of the chosen entry, `width` the width of the box and `label` the id of the row's visible
/// name, which names the dropdown for assistive technology. `choices` fills the list.
pub(crate) fn picker<R>(
    ui: &mut Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    shown: impl Into<egui::WidgetText>,
    width: f32,
    label: egui::Id,
    choices: impl FnOnce(&mut Ui) -> R,
) -> egui::Response {
    ui.scope(|ui| {
        crate::bar::dropdown_style(ui);
        egui::ComboBox::from_id_salt(salt).selected_text(shown).width(width).show_ui(ui, choices).response.labelled_by(label)
    })
    .inner
}
pub(crate) fn note(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.label(RichText::new(text).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
}

pub(crate) fn context_card(ui: &mut Ui, title: &str, height: f32, body: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    crate::boxes::context(&t).inner_margin(egui::Margin::symmetric(20, 18)).show(ui, |ui| {
        ui.set_min_height((height - 38.0).max(0.0));
        ui.set_width(ui.available_width());
        ui.label(widgets::heading(title, crate::settings_dialog::scaled(ui, 15.0), t.ink));
        ui.add_space(10.0);
        body(ui);
    });
    ui.add_space(42.0);
}

impl LauncherUi {
    fn visible_settings_categories(&self) -> Vec<Category> {
        use Category::*;
        [General, Updates, Appearance, Storage, Agents, AiConnections, Fonts, Extensions, Advanced]
            .into_iter()
            .filter(|section| self.settings_category_visible(*section))
            .collect()
    }

    /// The settings body's scroll state is kept per category and page, so each opens at its top.
    fn settings_scroll_salt(&self) -> (&'static str, u8, u8) {
        ("settings-category", self.settings_category as u8, self.settings_page as u8)
    }

    fn settings_category_body(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        use Category::*;
        match self.settings_category {
            General => {
                self.settings_general(ui, host);
            }
            Updates => self.settings_updates(ui),
            Appearance => match self.settings_page {
                SubPage::Theme => self.settings_appearance_theme(ui),
                SubPage::Layout => self.settings_appearance_layout(ui),
                SubPage::AppIcons => {
                    if self.caps.manage_apps {
                        self.settings_app_icons(ui, host);
                    }
                }
            },
            Storage => self.settings_storage(ui, host),
            Agents => self.settings_agents(ui),
            AiConnections => self.settings_ai_connections(ui, host),
            Fonts => {
                #[cfg(not(target_arch = "wasm32"))]
                self.settings_fonts(ui);
            }
            Extensions => self.settings_extensions(ui),
            Advanced => self.settings_advanced(ui, host),
        }
    }

    fn settings_context_cards(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        use Category::*;
        if self.settings_category == Appearance {
            self.settings_appearance_cards(ui);
            return;
        }
        if self.settings_category == Agents {
            self.settings_agents_card(ui);
            return;
        }
        if self.settings_category == AiConnections {
            self.settings_ai_connections_card(ui, host);
            return;
        }
        if self.settings_category == Advanced {
            self.settings_advanced_card(ui, host);
            return;
        }
        if self.settings_category == Extensions {
            self.settings_extensions_card(ui);
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.settings_category == Fonts {
            self.settings_fonts_card(ui, host);
            return;
        }
        if self.settings_category == General && self.settings_runtime_card(ui, host) {
            return;
        }
        if self.settings_category == Storage && self.settings_storage_card(ui, host) {
            return;
        }
        if self.settings_category == Updates && self.settings_whats_new_card(ui) {
            return;
        }
        context_card(ui, tl!("ArtCraft Launcher"), 0.0, |ui| {
            ui.label(format!("{} {}", tl!("Version"), env!("CARGO_PKG_VERSION")));
            if let Some(platform) = self.platform {
                ui.label(platform.label());
            }
            if self.caps.manage_apps && widgets::button(ui, tl!("Quit ArtCraft Launcher"), Kind::Secondary, 0.0).clicked() {
                host.quit();
            }
        });
    }

    fn settings_category_visible(&self, section: Category) -> bool {
        use Category::*;
        match section {
            General | Updates | Appearance => true,
            Storage | Fonts | Advanced => self.caps.manage_apps,
            Agents => self.caps.manage_apps && self.mcp_agents.flag_on,
            AiConnections => self.caps.manage_apps && self.flags.ai_connections,
            Extensions => self.flags.extensions,
        }
    }

    pub(crate) fn settings_categories(&mut self, ui: &mut Ui, host: &mut dyn Host) -> bool {
        let size = sheet::content_rect(ui.ctx()).size();
        let scale = window_scale(size.x);
        if scale > 1.0 {
            for font in ui.style_mut().text_styles.values_mut() {
                font.size *= scale;
            }
        }
        ui.set_width(ui.available_width());
        let icon = egui::Image::new(egui::include_image!("../../../assets/ui-icons/arrow-right.svg"))
            .fit_to_exact_size(vec2(18.0, 18.0))
            .rotate(std::f32::consts::PI, vec2(0.5, 0.5))
            .tint(Tokens::get(ui.ctx()).ink);
        let close = ui.add_sized([36.0, 34.0], egui::Button::image(icon).frame(false)).accessible_name(tl!("Done"));
        crate::widgets::paint_focus(ui, &close, &Tokens::get(ui.ctx()));
        let close = close.on_hover_text(tl!("Done")).clicked();
        ui.add_space(8.0);
        let categories = self.visible_settings_categories();
        if !categories.contains(&self.settings_category) {
            self.open_settings_category(Category::General);
        }
        self.settings_page_in_force();
        let avail = ui.available_width();
        // The room that is left under the Done arrow, less a margin above the window's edge. A
        // fixed guess here left a band unused, so a page a little taller than the guess scrolled
        // by a few points with empty room under it.
        let height = (ui.available_height() - 12.0).max(80.0);
        let t = Tokens::get(ui.ctx());
        if avail >= 640.0 {
            let (gap, sidebar, aside) = if avail >= 1160.0 {
                (46.0, 240.0 * scale, Some(268.0 * scale))
            } else if avail >= 1040.0 {
                (28.0, 200.0 * scale, Some(240.0 * scale))
            } else {
                (24.0, 188.0 * scale, None)
            };
            let center = match aside {
                Some(aside) => (avail - sidebar - aside - 2.0 * gap).max(260.0),
                None => (avail - sidebar - gap).max(240.0),
            };
            // The details card's scroll bar: a thin handle in a gutter of its own. egui's default
            // one floats over the right edge of the boxes it scrolls.
            let page = sheet::quiet_scroll(ui, &t);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.vertical(|ui| {
                    ui.set_width(sidebar);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let row_height = scale * if aside.is_some() { 42.0 } else { 40.0 };
                    egui::ScrollArea::vertical().id_salt("settings-nav").max_height(height).show(ui, |ui| {
                        *ui.visuals_mut() = page.clone();
                        ui.set_width(ui.available_width());
                        for section in categories {
                            self.settings_nav_button(ui, section, vec2(ui.available_width(), row_height));
                            // An open category's pages hang under it, a little shorter.
                            if section == self.settings_category {
                                self.settings_page_buttons(ui, vec2(ui.available_width(), (row_height - 6.0).round()), false);
                            }
                        }
                    });
                });
                ui.vertical(|ui| {
                    ui.set_width(center);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    egui::ScrollArea::vertical().id_salt(self.settings_scroll_salt()).max_height(height).show(ui, |ui| {
                        *ui.visuals_mut() = page.clone();
                        ui.set_width(ui.available_width());
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(egui::Id::unique(crate::settings_general::PAGE_SCROLL), ui.clip_rect().top() - ui.cursor().top())
                        });
                        self.settings_category_body(ui, host);
                        if aside.is_none() {
                            ui.add_space(12.0);
                            self.settings_context_cards(ui, host);
                        }
                    });
                });
                if let Some(aside) = aside {
                    ui.vertical(|ui| {
                        ui.set_width(aside);
                        egui::ScrollArea::vertical().id_salt(("settings-context", self.settings_category as u8)).max_height(height).show(ui, |ui| {
                            *ui.visuals_mut() = page.clone();
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.x = 6.0;
                            self.settings_context_cards(ui, host);
                        });
                    });
                }
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for section in categories {
                    let text_w = ui
                        .painter()
                        .layout_no_wrap(
                            section.label().to_owned(),
                            egui::FontId::new(crate::settings_dialog::scaled(ui, 14.0), theme::medium()),
                            Tokens::get(ui.ctx()).ink,
                        )
                        .size()
                        .x;
                    self.settings_nav_button(ui, section, vec2(text_w + 24.0, 36.0));
                }
            });
            // The open category's pages, as a second row.
            if !self.settings_pages(self.settings_category).is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    self.settings_page_buttons(ui, vec2(0.0, 32.0), true);
                });
            }
            ui.add_space(12.0);
            let body_h = (ui.available_height() - 12.0).max(80.0);
            let page = sheet::quiet_scroll(ui, &t);
            egui::ScrollArea::vertical().id_salt(self.settings_scroll_salt()).max_height(body_h).show(ui, |ui| {
                *ui.visuals_mut() = page;
                ui.set_width(ui.available_width());
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::unique(crate::settings_general::PAGE_SCROLL), ui.clip_rect().top() - ui.cursor().top()));
                self.settings_category_body(ui, host);
                ui.add_space(12.0);
                self.settings_context_cards(ui, host);
            });
        }
        ui.set_min_height(height);
        close
    }

    /// Where apps go and in what format, for the desktop builds that manage installs.
    /// The Windows install-format chooser: an MSI or a portable ZIP.
    pub(crate) fn windows_kinds(&mut self, ui: &mut Ui) {
        sheet::panel(ui, tl!("Installing on Windows"), |ui| {
            let mut choice = self
                .settings
                .preferred_kinds
                .first()
                .copied()
                .filter(|kind| matches!(kind, PackageKind::Msi | PackageKind::PortableZip))
                .or(Some(PackageKind::Msi));
            row(ui, tl!("Install new apps as"), 210.0, &mut |ui, label| {
                let shown = choice.map_or_else(|| crate::i18n::t(PackageKind::Msi.label()), |kind| crate::i18n::t(kind.label()));
                picker(ui, "windows-kind", shown, 210.0, label, |ui| {
                    for kind in [PackageKind::Msi, PackageKind::PortableZip] {
                        ui.selectable_value(&mut choice, Some(kind), crate::i18n::t(kind.label()));
                    }
                });
            });
            self.settings.preferred_kinds = choice.into_iter().collect();
            note(ui, tl!("Updates always use the format an app was installed with."));
        });
    }

    /// The Linux install-format chooser: system packages, Flatpak, AppImage, and the sandbox-only
    /// tarball, with the format the launcher itself runs with as the default suggestion.
    pub(crate) fn linux_kinds(&mut self, ui: &mut Ui) {
        sheet::panel(ui, tl!("Installing on Linux"), |ui| {
            let is_flatpak = crate::settings::is_flatpak_sandbox();
            let is_appimage = crate::settings::is_appimage();
            let default_kind = if is_flatpak {
                Some(PackageKind::Flatpak)
            } else if is_appimage {
                Some(PackageKind::AppImage)
            } else {
                None
            };
            let inferred: Vec<_> = default_kind.into_iter().collect();
            let explicit = self.settings.preferred_kinds_is_explicit(&inferred);
            let original = if explicit { self.settings.preferred_kinds.first().copied() } else { None };
            let mut choice = original;
            row(ui, tl!("Install new apps as"), 210.0, &mut |ui, label| {
                let default_label = tl!("Auto");
                let shown = choice.map_or(default_label, |k| crate::i18n::t(k.label()));
                picker(ui, "kind", shown, 210.0, label, |ui| {
                    ui.selectable_value(&mut choice, None, default_label);
                    for k in [PackageKind::Deb, PackageKind::Rpm, PackageKind::ArchPkg, PackageKind::Flatpak, PackageKind::AppImage] {
                        ui.selectable_value(&mut choice, Some(k), crate::i18n::t(k.label()));
                    }
                    // The tarball is unpacked and run inside the launcher's own sandbox, so it
                    // is only ever on offer there (as the fallback when the host has no Flatpak).
                    if is_flatpak {
                        ui.selectable_value(&mut choice, Some(PackageKind::TarGz), crate::i18n::t(PackageKind::TarGz.label()));
                    }
                });
            });
            if choice != original {
                self.settings.preferred_kinds_explicit = Some(choice.is_some());
                self.settings.preferred_kinds = choice.or(default_kind).into_iter().collect();
            }
            note(ui, tl!("Updates always use the format an app was installed with."));
        });
    }
}

#[cfg(test)]
mod scale_tests {
    use super::{SCALE_FROM, SCALE_TO, window_scale};

    /// Settings must not shrink in a small window, must grow as the window widens, and must stop growing.
    #[test]
    fn settings_grows_with_the_window_between_a_floor_and_a_cap() {
        let (small, usual, middle, large, huge) = (
            window_scale(800.0),
            window_scale(SCALE_FROM),
            window_scale((SCALE_FROM + SCALE_TO) / 2.0),
            window_scale(SCALE_TO),
            window_scale(SCALE_TO * 2.0),
        );
        assert!((small - usual).abs() < f32::EPSILON, "a small window keeps the usual size: {small} {usual}");
        assert!(usual < middle && middle < large, "wider is larger: {usual} {middle} {large}");
        assert!((huge - large).abs() < f32::EPSILON, "the growth stops: {large} {huge}");
    }
}
