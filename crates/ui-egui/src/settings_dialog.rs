//! The Settings dialog: a large card in the shape of the app page (see `sheet.rs`), with the
//! groups of settings in boxes, two columns once the window is wide enough.

use artcraft_launcher_core::PackageKind;
use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::settings_general::rows_card;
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

/// `points` at the scale of the Settings page `ui` is in. The page sets its body text size from
/// `settings_shell::window_scale` and every child inherits it, so the scale is read back from that size: text,
/// row heights and column widths all follow the one number, and a `ui` outside Settings (a
/// dialog that shares these helpers) keeps the scale 1.
pub(crate) fn scaled(ui: &Ui, points: f32) -> f32 {
    points * egui::TextStyle::Body.resolve(ui.style()).size / theme::Skin::LAUNCHER.body_size
}

/// The width of every control at the right of a Settings row: a picker, a segmented choice (its
/// cells share the width), a slider with its value. One width, so the controls line up down a page
/// and from page to page.
pub(crate) const CONTROL_W: f32 = 258.0;

/// The size of each of `cells` equal cells of a segmented choice in a Settings row, which together
/// are [`CONTROL_W`] wide.
pub(crate) fn choice(ui: &Ui, cells: u8) -> egui::Vec2 {
    vec2((CONTROL_W / f32::from(cells.max(1))).floor(), crate::density::sized(ui, 40.0))
}

/// A fixed row height of a Settings list (`points` is its Comfortable height): at the density,
/// then at the scale of the page ([`scaled`]).
pub(crate) fn row_scaled(ui: &Ui, points: f32) -> f32 {
    scaled(ui, crate::density::row_h(ui, points))
}

/// The shortest a row of a settings card is, so a row with a switch and one with a picker line up.
pub(crate) const ROW_MIN_H: f32 = 62.0;
/// The room above and under a row's text when the text makes the row taller than [`ROW_MIN_H`].
pub(crate) const ROW_PAD: f32 = 12.0;
/// The gap between a row's name and its help line.
pub(crate) const NAME_HELP_GAP: f32 = 3.0;
/// The room kept between a row's text and its control.
pub(crate) const TEXT_CONTROL_GAP: f32 = 24.0;
/// The least share of a row its text keeps beside the control; with less, the control goes under it.
const TEXT_MIN_SHARE: f32 = 0.4;
/// The room above a section heading, in block gaps (`density::block_gap`): 24 points at
/// Comfortable. The room under it is one block gap.
const SECTION_ABOVE: f32 = 2.4;

/// The height `label` and the `helper` line under it take when both wrap at `width`, with
/// [`NAME_HELP_GAP`] between them. An empty `helper` takes no room.
fn text_block_height(ui: &Ui, label: &str, helper: &str, width: f32) -> f32 {
    let color = ui.visuals().text_color();
    let name = ui.painter().layout(label.to_owned(), egui::TextStyle::Body.resolve(ui.style()), color, width).size().y;
    if helper.is_empty() {
        return name;
    }
    let help = ui.painter().layout(helper.to_owned(), egui::FontId::proportional(scaled(ui, 12.0)), color, width);
    name + NAME_HELP_GAP + help.size().y
}

/// A row's name and help, from the top of `ui`. Returns the name's id, for the control's label.
fn row_text(ui: &mut Ui, label: &str, helper: &str) -> egui::Id {
    ui.spacing_mut().item_spacing.y = NAME_HELP_GAP;
    let id = ui.strong(label).id;
    if !helper.is_empty() {
        note(ui, helper);
    }
    id
}

/// A row of a settings card: its name and a line of help at the left, its control at the right
/// (under them when the card is narrow), and the row divider (`settings_general::row_divider`).
/// The text is centred in the row, as a switch row's is ([`crate::settings_general::switch_row`]),
/// and takes the width the control leaves. `helper` may be empty.
pub(crate) fn setting_row(ui: &mut Ui, label: &str, helper: &str, control: impl FnOnce(&mut Ui, egui::Id)) {
    let width = ui.available_width();
    // The control's width is known only once it is drawn. It is kept from the last pass (at first,
    // the usual control width), and a pass that finds it changed is drawn again, so the frame that
    // is shown has the text at the width the control leaves.
    let control_id = ui.scope_id().with(("setting-row-control", label));
    let control_w = ui.data(|d| d.get_temp::<f32>(control_id)).unwrap_or(CONTROL_W);
    let text_width = (width - control_w - TEXT_CONTROL_GAP).floor();
    let remember = |ui: &Ui, drawn: f32| {
        if (drawn - control_w).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(control_id, drawn));
            ui.ctx().request_discard("a Settings control changed width");
        }
    };
    // A control that would leave the text too little room (a narrow card, a longer translation, a
    // larger text size) goes under the text instead of crowding it.
    if width < crate::settings_shell::FORM_MIN || text_width < width * TEXT_MIN_SHARE {
        let drawn = stacked(ui, label, helper, 10.0, control);
        remember(ui, drawn);
        return;
    }
    // The row is its fixed height at least, and taller when the name and help need it (a help
    // line that wraps, a larger text size), so the text never crosses the divider of the next row.
    let text_height = text_block_height(ui, label, helper, text_width);
    let height = (text_height + 2.0 * ROW_PAD).max(row_scaled(ui, ROW_MIN_H));
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    let mut line = ui.new_child(egui::UiBuilder::new().id_salt(label).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let id = line
        .vertical(|ui| {
            ui.set_max_width(text_width);
            ui.add_space(((height - text_height) / 2.0).floor());
            row_text(ui, label, helper)
        })
        .inner;
    let drawn = line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.horizontal(|ui| control(ui, id)).response.rect).inner;
    remember(ui, drawn.width());
    crate::settings_general::row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
}

/// A [`setting_row`] whose control is under its name and help at any width, for controls too wide
/// to share the line with them. `pad` is the space above and below.
pub(crate) fn stacked_row(ui: &mut Ui, label: &str, helper: &str, pad: f32, control: impl FnOnce(&mut Ui, egui::Id)) {
    stacked(ui, label, helper, pad, control);
}

/// [`stacked_row`], returning the width its control took.
fn stacked(ui: &mut Ui, label: &str, helper: &str, pad: f32, control: impl FnOnce(&mut Ui, egui::Id)) -> f32 {
    let start = ui.cursor().top();
    ui.add_space(pad);
    let id = ui.scope(|ui| row_text(ui, label, helper)).inner;
    ui.add_space(6.0);
    let drawn = ui.horizontal_wrapped(|ui| control(ui, id)).response.rect.width();
    ui.add_space(pad);
    let bottom = ui.cursor().top();
    if bottom > start {
        crate::settings_general::row_divider(ui, ui.max_rect().x_range(), start, bottom);
    }
    drawn
}

/// A section's heading between two cards of a Settings page: its title at the left and `note`,
/// muted, at the right (empty for none). The room above and under it follows the density and the
/// Spacing setting, so every gap between a page's sections changes with them.
pub(crate) fn section_heading(ui: &mut Ui, title: &str, note: &str) {
    let t = Tokens::get(ui.ctx());
    ui.add_space(section_gap(ui));
    ui.horizontal(|ui| {
        ui.label(widgets::heading(title, scaled(ui, 15.0), t.ink));
        if !note.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(note).size(scaled(ui, 12.0)).color(t.muted)).truncate());
            });
        }
    });
    ui.add_space(scaled(ui, crate::density::block_gap(ui)).round());
}

/// The room between two sections of a Settings page, above the second one's heading.
pub(crate) fn section_gap(ui: &Ui) -> f32 {
    scaled(ui, SECTION_ABOVE * crate::density::block_gap(ui)).round()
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
        let list = |ui: &mut Ui| {
            crate::widgets::menu_rows(ui);
            choices(ui)
        };
        egui::ComboBox::from_id_salt(salt).selected_text(shown).width(width).show_ui(ui, list).response.labelled_by(label)
    })
    .inner
}

pub(crate) fn note(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.label(RichText::new(text).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
}

/// A card in the context column beside a Settings page, under its title. No gap follows it: after
/// the column's last card, one made the column scroll with nothing more to show.
pub(crate) fn context_card(ui: &mut Ui, title: &str, height: f32, body: impl FnOnce(&mut Ui)) {
    let title = egui::Label::new(widgets::heading(title, scaled(ui, 15.0), Tokens::get(ui.ctx()).ink));
    context_card_under(ui, title, height, body);
}

/// [`context_card`], for a caller that marks the card: where it is, and a place over its fill
/// and under its title and body, to paint into.
pub(crate) fn context_card_under(ui: &mut Ui, title: egui::Label, height: f32, body: impl FnOnce(&mut Ui)) -> (egui::Rect, egui::layers::ShapeIdx) {
    let t = Tokens::get(ui.ctx());
    let card = crate::boxes::context(&t).inner_margin(egui::Margin::symmetric(20, 18)).show(ui, |ui| {
        let under = ui.painter().add(egui::Shape::Noop);
        ui.set_min_height((height - 38.0).max(0.0));
        ui.set_width(ui.available_width());
        ui.add(title);
        ui.add_space(10.0);
        body(ui);
        under
    });
    crate::boxes::bevel(ui, card.response.rect);
    (card.response.rect, card.inner)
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
                SubPage::Themes => self.settings_appearance_themes(ui, host),
                SubPage::Customize => self.settings_appearance_customize(ui),
                SubPage::Display => self.settings_appearance_display(ui),
                SubPage::AppIcons => {
                    if self.caps.manage_apps {
                        self.settings_app_icons(ui, host);
                    }
                }
            },
            Storage => self.settings_storage(ui, host),
            Agents => self.settings_agents(ui, host),
            AiConnections => self.settings_ai_connections(ui, host),
            Fonts => {
                #[cfg(not(target_arch = "wasm32"))]
                self.settings_fonts(ui);
            }
            Extensions => self.settings_extensions(ui),
            Advanced => self.settings_advanced(ui, host),
        }
    }

    /// Customize's save bar, for the theme as this frame's edits left it. Nothing on another page.
    fn settings_save_bar(&mut self, ui: &mut Ui) {
        if self.settings_category == Category::Appearance && self.settings_page == SubPage::Customize {
            let shown = self.theme_to_edit(ui.ctx().theme() == egui::Theme::Dark);
            self.theme_save_bar(ui, shown.as_deref());
        }
    }

    // Reserve the previous frame's measured height outside the scrolling column.
    fn save_bar_space(&self, ui: &Ui) -> Option<f32> {
        (self.settings_category == Category::Appearance && self.settings_page == SubPage::Customize)
            .then(|| ui.data(|d| d.get_temp::<f32>(egui::Id::unique("settings-context-save-bar"))).unwrap_or_default())
    }
    fn pinned_save_bar(&mut self, ui: &mut Ui, width: f32, page: &egui::Visuals, reserved: Option<f32>) {
        if let Some(taken) = reserved {
            let bar = egui::Id::unique("settings-context-save-bar");
            let top = ui.cursor().top();
            ui.scope(|ui| {
                *ui.visuals_mut() = page.clone();
                ui.set_width(sheet::scrolled_width(ui, width));
                ui.spacing_mut().item_spacing.x = 6.0;
                self.settings_save_bar(ui);
            });
            let took = ui.cursor().top() - top;
            let took = if took > 0.0 { took + ui.spacing().item_spacing.y } else { 0.0 };
            ui.data_mut(|d| d.insert_temp(bar, took));
            if (took - taken).abs() > 0.5 {
                ui.ctx().request_discard("the theme save bar changed height");
            }
        }
    }
    fn settings_context_cards(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        use Category::*;
        if self.settings_category == Appearance {
            // App icons has its own note first, then the same live preview as Theme and Layout:
            // its sample card shows a custom icon at the size and shape the cards have.
            if self.settings_page == SubPage::AppIcons {
                self.settings_app_icons_card(ui);
                ui.add_space(crate::density::block_gap(ui));
            }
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
        // The margin kept under a Settings column. A page over by less than it takes it and
        // does not scroll (`sheet::fitted_scroll`).
        const BOTTOM_MARGIN: f32 = 12.0;
        let size = sheet::content_rect(ui.ctx()).size();
        let scale = crate::settings_shell::window_scale(size.x);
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
        let mut close = false;
        ui.horizontal(|ui| {
            let done = ui.add_sized([36.0, 34.0], egui::Button::image(icon).frame(false)).accessible_name(tl!("Done"));
            crate::widgets::paint_focus(ui, &done, &Tokens::get(ui.ctx()));
            close = done.on_hover_text(tl!("Done")).clicked();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let about_label = crate::i18n::tr(crate::i18n::current(), "About");
                if widgets::button(ui, about_label, Kind::Secondary, 0.0).clicked() {
                    self.dialog = Some(crate::app::Dialog::About);
                }
            });
        });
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
        let height = (ui.available_height() - BOTTOM_MARGIN).max(80.0);
        let t = Tokens::get(ui.ctx());
        if avail >= 640.0 {
            let crate::settings_shell::Shell { gap, nav: sidebar, aside, center } = crate::settings_shell::shell(avail, scale);
            // The details card's scroll bar: a thin handle in a gutter of its own. egui's default
            // one floats over the right edge of the boxes it scrolls.
            let page = sheet::quiet_scroll(ui, &t);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.vertical(|ui| {
                    ui.set_width(sidebar);
                    ui.spacing_mut().item_spacing.y = crate::settings_nav::nav_gap(ui);
                    let row_height = scale * if aside.is_some() { 42.0 } else { 40.0 };
                    egui::ScrollArea::vertical().id_salt("settings-nav").max_height(height).show(ui, |ui| {
                        *ui.visuals_mut() = page.clone();
                        // Fixed-height rows: the bar never reflows them, so they take the full width.
                        ui.set_width(ui.available_width());
                        for section in categories {
                            self.settings_nav_button(ui, section, vec2(ui.available_width(), row_height));
                            // An open category's pages hang under it, a little shorter, joined to each other.
                            if section == self.settings_category {
                                ui.scope(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    self.settings_page_buttons(ui, vec2(ui.available_width(), (row_height - 6.0).round()), false);
                                });
                            }
                        }
                    });
                });
                ui.vertical(|ui| {
                    ui.set_width(center);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let reserved = if aside.is_none() { self.save_bar_space(ui) } else { None };
                    let room = (height - reserved.unwrap_or_default()).max(80.0);
                    sheet::fitted_scroll(ui, self.settings_scroll_salt(), room, BOTTOM_MARGIN, |ui| {
                        *ui.visuals_mut() = page.clone();
                        ui.set_width(sheet::scrolled_width(ui, center));
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(egui::Id::unique(crate::settings_general::PAGE_SCROLL), ui.clip_rect().top() - ui.cursor().top())
                        });
                        self.settings_category_body(ui, host);
                        if aside.is_none() {
                            ui.add_space(section_gap(ui));
                            self.settings_context_cards(ui, host);
                        }
                    });
                    self.pinned_save_bar(ui, center, &page, reserved);
                });
                if let Some(aside) = aside {
                    ui.vertical(|ui| {
                        ui.set_width(aside);
                        let reserved = self.save_bar_space(ui);
                        let room = (height - reserved.unwrap_or_default()).max(80.0);
                        sheet::fitted_scroll(ui, ("settings-context", self.settings_category as u8), room, BOTTOM_MARGIN, |ui| {
                            *ui.visuals_mut() = page.clone();
                            ui.set_width(sheet::scrolled_width(ui, aside));
                            ui.spacing_mut().item_spacing.x = 6.0;
                            self.settings_context_cards(ui, host);
                        });
                        self.pinned_save_bar(ui, aside, &page, reserved);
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
            let reserved = self.save_bar_space(ui);
            let body_h = (ui.available_height() - BOTTOM_MARGIN - reserved.unwrap_or_default()).max(80.0);
            let page = sheet::quiet_scroll(ui, &t);
            let body_w = ui.available_width();
            sheet::fitted_scroll(ui, self.settings_scroll_salt(), body_h, BOTTOM_MARGIN, |ui| {
                *ui.visuals_mut() = page.clone();
                ui.set_width(sheet::scrolled_width(ui, body_w));
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::unique(crate::settings_general::PAGE_SCROLL), ui.clip_rect().top() - ui.cursor().top()));
                self.settings_category_body(ui, host);
                ui.add_space(section_gap(ui));
                self.settings_context_cards(ui, host);
            });
            self.pinned_save_bar(ui, body_w, &page, reserved);
        }
        // The question about unsaved theme changes, whichever page asked. It takes Escape
        // before Settings does.
        self.theme_ask(ui);
        ui.set_min_height(height);
        close
    }

    /// The Windows install-format chooser: an MSI or a portable ZIP.
    pub(crate) fn windows_kinds(&mut self, ui: &mut Ui) {
        section_heading(ui, tl!("Installing on Windows"), "");
        rows_card(ui, |ui| {
            let mut choice = self
                .settings
                .preferred_kinds
                .first()
                .copied()
                .filter(|kind| matches!(kind, PackageKind::Msi | PackageKind::PortableZip))
                .or(Some(PackageKind::Msi));
            setting_row(ui, tl!("Install new apps as"), tl!("Updates always use the format an app was installed with."), |ui, label| {
                let shown = choice.map_or_else(|| crate::i18n::t(PackageKind::Msi.label()), |kind| crate::i18n::t(kind.label()));
                picker(ui, "windows-kind", shown, CONTROL_W, label, |ui| {
                    for kind in [PackageKind::Msi, PackageKind::PortableZip] {
                        ui.selectable_value(&mut choice, Some(kind), crate::i18n::t(kind.label()));
                    }
                });
            });
            self.settings.preferred_kinds = choice.into_iter().collect();
        });
    }

    /// The Linux install-format chooser: system packages, Flatpak, AppImage, and the sandbox-only
    /// tarball, with the format the launcher itself runs with as the default suggestion.
    pub(crate) fn linux_kinds(&mut self, ui: &mut Ui) {
        section_heading(ui, tl!("Installing on Linux"), "");
        rows_card(ui, |ui| {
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
            setting_row(ui, tl!("Install new apps as"), tl!("Updates always use the format an app was installed with."), |ui, label| {
                let default_label = tl!("Auto");
                let shown = choice.map_or(default_label, |k| crate::i18n::t(k.label()));
                picker(ui, "kind", shown, CONTROL_W, label, |ui| {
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
        });
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::setting_row;

    /// A row's text takes the room its control leaves, so a long help line runs on past the middle
    /// of a wide row instead of wrapping at half of it, and the name and help sit in the middle of
    /// the row's height, level with the control.
    #[test]
    fn a_rows_text_takes_the_room_its_control_leaves_and_sits_in_its_middle() {
        let (name, help) = ("Simultaneous downloads", "Downloads running together share your connection, so each one is slower.");
        let mut harness = Harness::builder().with_size(egui::vec2(760.0, 200.0)).build_ui(|ui| {
            setting_row(ui, name, help, |ui, _| {
                let _go = ui.button("Go");
            });
        });
        harness.run_steps(3);
        let (name, help, go) = (harness.get_by_label(name).rect(), harness.get_by_label(help).rect(), harness.get_by_label("Go").rect());
        assert!(help.right() > 380.0, "the help wrapped at half the row: {help:?}");
        assert!(help.right() < go.left(), "the help runs into the control: {help:?} {go:?}");
        let text_middle = (name.top() + help.bottom()) / 2.0;
        assert!((text_middle - go.center().y).abs() < 2.0, "the text is not level with the control: {name:?} {help:?} {go:?}");
    }
}
