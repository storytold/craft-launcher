//! The Settings dialog: a large card in the shape of the app page (see `sheet.rs`), with the
//! groups of settings in boxes, two columns once the window is wide enough.

use artcraft_launcher_core::mcp_config::{McpConfigFormat, mcp_config};
use artcraft_launcher_core::protocol::{Command, McpClientState};
use artcraft_launcher_core::{IconStyle, Os, PackageKind, icons};
use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::i18n::fmt;
use crate::settings::{CheckEvery, Settings};
use crate::sheet;
use crate::theme::{self, ThemeChoice, Tokens};
use crate::widgets::{self, Cell, Kind};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Category {
    #[default]
    General,
    Updates,
    Appearance,
    IconPacks,
    Storage,
    Agents,
    Fonts,
    Extensions,
    Advanced,
}

impl Category {
    fn label(self) -> &'static str {
        match self {
            Self::General => tl!("General"),
            Self::Updates => tl!("Updates"),
            Self::Appearance => tl!("Appearance"),
            Self::IconPacks => tl!("Icon packs"),
            Self::Storage => tl!("Storage"),
            Self::Agents => tl!("AI agents"),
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
    let font = egui::TextStyle::Body.resolve(ui.style());
    let label_width = ui.painter().layout_no_wrap(label.to_string(), font, t.ink).size().x;
    if label_width + control_width + ui.spacing().item_spacing.x > ui.available_width() {
        let label = ui.label(label);
        add(ui, label.id);
    } else {
        ui.horizontal(|ui| {
            let label = ui.label(label);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // A ComboBox grows to the width its layout offers, so leaving it loose made it
                // start at the label's last glyph and paint over the words at a narrow dialog
                // width. A fixed-width allocation at the right keeps it clear of the label and
                // still leaves the dialog itself as narrow as before.
                let width = control_width.min(ui.available_width());
                ui.allocate_ui_with_layout(vec2(width, theme::CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    add(ui, label.id);
                });
            });
        });
    }
}

fn appearance_row(ui: &mut Ui, label: &str, helper: &str, control: impl FnOnce(&mut Ui, egui::Id)) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 62.0), egui::Sense::hover());
    let mut line = ui.new_child(egui::UiBuilder::new().id_salt(label).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let id = line
        .vertical(|ui| {
            ui.set_max_width((width * 0.47).floor());
            ui.add_space(10.0);
            let label = ui.strong(label);
            note(ui, helper);
            label.id
        })
        .inner;
    line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.horizontal(|ui| control(ui, id));
    });
    ui.painter().hline(rect.x_range(), rect.bottom(), egui::Stroke::new(1.0, Tokens::get(ui.ctx()).table_divider));
}

fn note(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.label(RichText::new(text).size(12.0).color(t.muted));
}

fn context_card(ui: &mut Ui, title: &str, height: f32, body: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    egui::Frame::new().fill(t.context_surface).stroke(t.hairline()).inner_margin(egui::Margin::symmetric(20, 18)).show(ui, |ui| {
        ui.set_min_height((height - 38.0).max(0.0));
        ui.set_width(ui.available_width());
        ui.label(widgets::heading(title, 15.0, t.ink));
        ui.add_space(10.0);
        body(ui);
    });
    ui.add_space(42.0);
}

impl LauncherUi {
    pub(crate) fn settings_dialog(&mut self, ui: &mut Ui, host: &mut dyn Host) -> bool {
        if ui.ctx().content_rect().width() >= 1200.0 {
            return self.settings_categories(ui, host);
        }
        let t = Tokens::get(ui.ctx());
        let size = sheet::size(ui.ctx(), vec2(1000.0, 820.0));
        ui.set_width(size.x);
        ui.set_max_height(size.y);
        let hero_h = sheet::hero(
            ui,
            Some(crate::icons::artcraft_mark()),
            tl!("Settings"),
            &format!("ArtCraft Launcher {}", env!("CARGO_PKG_VERSION")),
            |_| {},
        );

        let quit_width = widgets::button_width(ui, tl!("Quit ArtCraft Launcher"), 0.0);
        let done_width = widgets::button_width(ui, tl!("Done"), 90.0);
        let stack_actions = self.caps.manage_apps && quit_width + done_width + ui.spacing().item_spacing.x + 48.0 > size.x;
        let footer_h = if stack_actions { 2.0 * theme::CONTROL_H + ui.spacing().item_spacing.y } else { theme::CONTROL_H } + 32.0;
        let body_h = (size.y - hero_h - footer_h - 2.0).max(0.0);

        let wide = size.x >= theme::DIALOG_COLUMNS_FROM;
        let saved = sheet::accent_scroll(ui, &t, t.accent);
        egui::ScrollArea::vertical().id_salt("settings-body").max_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
            *ui.visuals_mut() = saved;
            egui::Frame::new().inner_margin(egui::Margin::same(theme::PAD as i8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.settings_contents(ui, host, wide);
            });
        });

        let rule_y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), rule_y, t.hairline());
        let mut close = false;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(theme::PAD as i8, 16)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let quit = |ui: &mut Ui, host: &mut dyn Host| {
                if self.caps.manage_apps && widgets::button(ui, tl!("Quit ArtCraft Launcher"), Kind::Secondary, 0.0).clicked() {
                    host.quit();
                }
            };
            if stack_actions {
                quit(ui, host);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = widgets::button(ui, tl!("Done"), Kind::Primary, 90.0).clicked();
                });
            } else {
                ui.horizontal(|ui| {
                    quit(ui, host);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = widgets::button(ui, tl!("Done"), Kind::Primary, 90.0).clicked();
                    });
                });
            }
        });
        close
    }

    pub(crate) fn settings_categories(&mut self, ui: &mut Ui, host: &mut dyn Host) -> bool {
        use Category::*;
        let size = sheet::content_rect(ui.ctx()).size();
        ui.set_width(ui.available_width());
        let icon = egui::Image::new(egui::include_image!("../../../assets/ui-icons/arrow-right.svg"))
            .fit_to_exact_size(vec2(18.0, 18.0))
            .rotate(std::f32::consts::PI, vec2(0.5, 0.5))
            .tint(Tokens::get(ui.ctx()).ink);
        let close =
            ui.add_sized([36.0, 34.0], egui::Button::image(icon).frame(false)).accessible_name(tl!("Done")).on_hover_text(tl!("Done")).clicked();
        ui.add_space(8.0);
        let height = (size.y - 104.0).max(80.0);
        let gap = 46.0;
        let sidebar = 240.0;
        let aside = 268.0;
        let center = ui.available_width() - sidebar - aside - 2.0 * gap;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.vertical(|ui| {
                ui.set_width(sidebar);
                ui.spacing_mut().item_spacing.y = 0.0;
                for section in [General, Updates, Appearance, IconPacks, Storage, Agents, Fonts, Extensions, Advanced] {
                    if (section == Agents && !self.mcp_agents.flag_on)
                        || (matches!(section, Storage | Agents | Fonts | Advanced) && !self.caps.manage_apps)
                    {
                        continue;
                    }
                    let active = self.settings_category == section;
                    let t = Tokens::get(ui.ctx());
                    let (rect, response) = ui.allocate_exact_size(vec2(sidebar, 42.0), egui::Sense::click());
                    let fill = if active {
                        t.selected_tab
                    } else if response.hovered() {
                        t.hover
                    } else {
                        t.sunken
                    };
                    ui.painter().rect(rect, 0.0, fill, t.hairline(), egui::StrokeKind::Inside);
                    ui.painter().text(
                        rect.left_center() + vec2(18.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        section.label(),
                        egui::FontId::new(14.0, theme::medium()),
                        if active { t.ink } else { t.muted },
                    );
                    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, section.label()));
                    if response.has_focus() {
                        ui.painter().rect_stroke(rect.shrink(1.0), 0.0, egui::Stroke::new(1.0, t.focus), egui::StrokeKind::Inside);
                    }
                    if active {
                        ui.painter().hline(response.rect.x_range(), response.rect.bottom() - 1.0, egui::Stroke::new(2.0, t.accent));
                    }
                    if response.clicked() {
                        // Another category answers an open removal question with Keep.
                        if section != self.settings_category {
                            self.icon_removal_ask = None;
                        }
                        self.settings_category = section;
                    }
                }
            });
            ui.vertical(|ui| {
                ui.set_width(center);
                ui.spacing_mut().item_spacing.x = 8.0;
                egui::ScrollArea::vertical().id_salt(("settings-category", self.settings_category as u8)).max_height(height).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match self.settings_category {
                        General => {
                            self.settings_language(ui);
                            ui.checkbox(&mut self.settings.hide_community_apps, tl!("Hide community apps"));
                            self.settings_background(ui, host);
                            self.settings_community(ui);
                        }
                        Updates => self.settings_updates(ui),
                        Appearance => {
                            self.settings_appearance(ui);
                            if self.caps.manage_apps {
                                self.settings_app_icons(ui, host);
                            }
                        }
                        IconPacks => self.settings_icon_styles(ui),
                        Storage => self.settings_install(ui, host),
                        Agents => self.settings_agents(ui),
                        Fonts => {
                            #[cfg(not(target_arch = "wasm32"))]
                            self.settings_fonts(ui);
                        }
                        Extensions => sheet::panel(ui, tl!("Extensions"), |ui| {
                            if ui.link("craft.ing ↗").clicked() {
                                widgets::open_external_link(ui.ctx(), "https://craft.ing");
                            }
                        }),
                        Advanced => self.settings_nightly(ui),
                    }
                });
            });
            ui.vertical(|ui| {
                ui.set_width(aside);
                egui::ScrollArea::vertical().id_salt(("settings-context", self.settings_category as u8)).max_height(height).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if self.settings_category == Appearance {
                        context_card(ui, tl!("Preview"), 329.0, |ui| {
                            if let Some(app) = artcraft_launcher_core::CraftApp::by_id("photocraft") {
                                let t = Tokens::get(ui.ctx());
                                let icon_size = match self.settings.icon_size {
                                    crate::settings::IconSize::Small => tl!("Small"),
                                    crate::settings::IconSize::Medium => tl!("Medium"),
                                    crate::settings::IconSize::Large => tl!("Large"),
                                };
                                ui.small(format!(
                                    "{} · {} · {}% · {}",
                                    self.settings.theme.label(),
                                    if self.settings.compact_density { tl!("Compact") } else { tl!("Comfortable") },
                                    self.settings.text_scale_pct.unwrap_or(100),
                                    icon_size
                                ));
                                ui.add_space(8.0);
                                let version = self.entry(app.id).and_then(|entry| entry.installed_label());
                                egui::Frame::new().fill(t.bg).stroke(t.hairline()).inner_margin(12).show(ui, |ui| {
                                    egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(14).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            if let Some(icon) = crate::icons::app_image(ui.ctx(), app.id, &self.settings.icon_for(app), true) {
                                                ui.add(icon.fit_to_exact_size(vec2(32.0, 32.0)));
                                            }
                                            ui.vertical(|ui| {
                                                widgets::wordmark(ui, app, 16.0);
                                                if let Some(version) = version {
                                                    ui.small(version);
                                                }
                                            });
                                        });
                                        ui.add_space(if self.settings.compact_density { 2.0 } else { 6.0 });
                                        ui.add(egui::Label::new(crate::i18n::tr_ctx(crate::i18n::current(), app.id, app.tagline)).truncate());
                                        ui.add_space(6.0);
                                        if widgets::button(ui, tl!("App details"), Kind::Secondary, ui.available_width()).clicked() {
                                            self.dialog = None;
                                            self.detail_catalog_navigation = false;
                                            self.detail = Some(app.id.to_owned());
                                        }
                                    });
                                });
                            }
                        });
                    }
                    if self.settings_category == Agents {
                        context_card(ui, tl!("Copy JSON"), 401.0, |ui| {
                            if let Some(gateway) = self.mcp_agents.gateway.as_deref() {
                                let snippet = mcp_config(McpConfigFormat::Json, gateway);
                                ui.add(egui::Label::new(RichText::new(&snippet).small()).wrap());
                                if widgets::button(ui, tl!("Copy JSON"), Kind::Secondary, ui.available_width()).clicked() {
                                    ui.ctx().copy_text(snippet);
                                }
                            }
                            ui.separator();
                            ui.label(tl!("Apps agents can reach: {count}").replace("{count}", &self.mcp_agents.apps.to_string()));
                        });
                        return;
                    }
                    if self.settings_category == Appearance {
                        context_card(ui, "ThemeCraft", 272.0, |ui| {
                            let t = Tokens::get(ui.ctx());
                            ui.label("ArtCraft");
                            ui.horizontal(|ui| {
                                for fill in [t.bg, t.surface, t.control, t.line, t.accent, t.ink] {
                                    let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
                                    ui.painter().rect(rect, 0.0, fill, t.hairline(), egui::StrokeKind::Inside);
                                }
                            });
                            if widgets::button(ui, tl!("Open Extensions"), Kind::Secondary, ui.available_width()).clicked() {
                                self.extensions.browse_themes();
                                self.dialog = None;
                                self.set_page(crate::Page::Extensions);
                            }
                        });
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
                });
            });
        });
        ui.set_min_height(height);
        close
    }

    fn settings_contents(&mut self, ui: &mut Ui, host: &mut dyn Host, wide: bool) {
        // The right column holds install, fonts and background settings, which need app
        // management, and Icon packs. Without app management (the web build) only Icon packs would
        // be left there, so one column is drawn.
        let wide = wide && self.caps.manage_apps;
        // The columns are drawn from two closures that both need `self` and `host`: the pieces
        // are drawn one after the other, through a cell, never at the same time (were they ever,
        // the second would be skipped rather than panic).
        let state = std::cell::RefCell::new((&mut *self, host));
        sheet::columns(
            ui,
            wide,
            theme::COLUMN_GAP,
            |ui| {
                let Ok(mut state) = state.try_borrow_mut() else {
                    return;
                };
                let (this, _) = &mut *state;
                this.settings_language(ui);
                this.settings_updates(ui);
                this.settings_appearance(ui);
                this.settings_nightly(ui);
                this.settings_agents(ui);
            },
            |ui| {
                let Ok(mut state) = state.try_borrow_mut() else {
                    return;
                };
                let (this, host) = &mut *state;
                this.settings_install(ui, &mut **host);
                #[cfg(not(target_arch = "wasm32"))]
                this.settings_fonts(ui);
                this.settings_background(ui, &mut **host);
                // Here rather than under Appearance: the left column is already the longer one. The sidebar
                // layout has its own Icon packs category.
                this.settings_icon_styles(ui);
                this.settings_community(ui);
            },
        );
    }

    /// The language picker. It changes the preference immediately but keeps this pass on a language
    /// that can be drawn now; a CJK face is installed by the next pass's font gate. When that face
    /// is unavailable, an English-only notice explains why the interface stays English.
    fn settings_language(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let mut lang_code = self.settings.language.clone();
        let installed = self.cjk_font;
        sheet::panel_with_heading(ui, tl!("Language"), |ui, heading| {
            let width = ui.available_width();
            egui::ComboBox::from_id_salt("language")
                .selected_text(Settings::language_label(&lang_code, installed))
                .width(width)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut lang_code, Settings::LANGUAGE_AUTO.to_string(), tl!("Auto"));
                    for lang in crate::i18n::Lang::for_picker() {
                        ui.selectable_value(&mut lang_code, lang.code().to_string(), Settings::language_label(lang.code(), installed));
                    }
                })
                .response
                .labelled_by(heading);
        });
        if lang_code != self.settings.language {
            self.settings.language = lang_code;
            // A CJK face selected here is installed at the next pass's font gate; keep this pass on
            // a language that can be drawn now rather than asking for missing glyphs.
            crate::i18n::set_current(crate::app::drawable_lang(&self.settings.language, self.cjk_font));
            ui.ctx().request_repaint();
        }
        let pref = crate::i18n::Lang::from_pref(&self.settings.language);
        if pref.needs_cjk_font() && !theme::cjk_font_available(pref) {
            // In English on purpose: the language asked for can't be drawn.
            let text = "No font for this language was found on this system, so the interface stays in English. \
                        Installing one (for example Noto Sans CJK or Noto Sans Georgian) and restarting fixes it.";
            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(t.warn)).wrap());
            ui.add_space(14.0);
        }
    }

    /// Update scheduling and opt-ins. Values are written live; enabling automatic updates while the
    /// backend manages apps runs a pass over pending updates at once. The automatic-update checkbox
    /// is hidden on hosts that cannot manage apps.
    fn settings_updates(&mut self, ui: &mut Ui) {
        let launcher_id = artcraft_launcher_core::catalog::LAUNCHER_ID;
        self.request_versions(launcher_id);
        sheet::panel(ui, tl!("Updates"), |ui| {
            let mut every = self.settings.check_every;
            row(ui, tl!("Check for updates"), 150.0, &mut |ui, label| {
                egui::ComboBox::from_id_salt("every")
                    .selected_text(every.label())
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for e in CheckEvery::ALL {
                            ui.selectable_value(&mut every, e, e.label());
                        }
                    })
                    .response
                    .labelled_by(label);
            });
            self.settings.check_every = every;
            if self.caps.manage_apps
                && ui.checkbox(&mut self.settings.auto_update, tl!("Automatically download and install updates")).changed()
                && self.settings.auto_update
            {
                self.trigger_auto_updates();
            }
            // Linux always batches (`Settings::updates_batched`), so there is nothing to choose.
            if self.caps.manage_apps && !cfg!(target_os = "linux") {
                ui.checkbox(&mut self.settings.batch_updates, tl!("Ask for permission once when updating all apps"));
                let mut at_once = self.settings.simultaneous_downloads.min(4);
                let no_limit = tl!("No limit").to_string();
                row(ui, tl!("Simultaneous downloads"), 150.0, &mut |ui, label| {
                    egui::ComboBox::from_id_salt("at_once")
                        .selected_text(if at_once == 0 { no_limit.clone() } else { at_once.to_string() })
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for n in 1..=4 {
                                ui.selectable_value(&mut at_once, n, n.to_string());
                            }
                            ui.selectable_value(&mut at_once, 0, no_limit.clone());
                        })
                        .response
                        .labelled_by(label);
                });
                self.settings.simultaneous_downloads = at_once;
                note(ui, tl!("Downloads running together share your connection, so each one is slower."));
            }
            ui.checkbox(&mut self.settings.notify, tl!("Notify me when an installed app has an update"));
            ui.checkbox(&mut self.settings.prereleases, tl!("Include pre-releases (betas and release candidates)"));
            note(ui, tl!("Betas and release candidates can replace your stable installation."));
            row(ui, tl!("Launcher version"), 200.0, &mut |ui, label| {
                self.version_combo(ui, launcher_id, &artcraft_launcher_core::catalog::LAUNCHER, 200.0, label);
                self.version_lock(ui, launcher_id);
            });
            self.launcher_version_notes(ui);
        });
    }

    /// Independent nightly discovery; the ordinary beta/RC filter stays in Updates.
    fn settings_nightly(&mut self, ui: &mut Ui) {
        sheet::panel(ui, tl!("Nightly builds"), |ui| {
            let mut enabled = self.settings.nightly_enabled;
            // Where builds can't be verified yet, nothing is offered to download; a choice
            // already on can still be turned off.
            let available = self.nightly.available();
            let interactive = available || enabled;
            let checkbox = egui::Checkbox::new(&mut enabled, tl!("Discover nightly builds (Developer Builds page)"));
            let response = ui.add_enabled(interactive, checkbox);
            if !available {
                note(ui, tl!("Developer builds aren't available on this platform yet."));
            }
            if response.changed() {
                if enabled {
                    self.open_nightly_consent(response.id);
                    if !crate::views::wide_header(ui.ctx()) {
                        self.dialog = None;
                    }
                } else {
                    self.act(crate::app::UiAction::NightlyConsent(false));
                }
            }
            note(ui, tl!("Separate installs, settings and data. Turning this off keeps installed copies and their data."));
        });
    }

    /// Where apps go and in what format, for the desktop builds that manage installs.
    fn settings_install(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        if !self.caps.manage_apps {
            return;
        }
        sheet::panel(ui, tl!("Default install folder"), |ui| {
            if self.custom_install_folders() {
                let mut folder = self.settings.install_locations.root.clone().unwrap_or_default();
                let default = self.suite_default_folder(host);
                Self::folder_field(ui, &mut folder, default.as_deref(), host);
                self.settings.install_locations.root = (!folder.is_empty()).then_some(folder);
                note(ui, tl!("New installs use this folder. Updates stay in their current location."));
                if self.platform.is_some_and(|p| p.os == Os::Linux) {
                    note(ui, tl!("On Linux, custom folders use AppImage format."));
                }
            } else {
                ui.label(tl!("The system manages install locations here."));
            }
        });

        if self.platform.is_some_and(|p| p.os == Os::Windows) {
            self.windows_kinds(ui);
        }

        if self.platform.is_some_and(|p| p.os == Os::Linux) {
            self.linux_kinds(ui);
        }
    }

    /// The Windows install-format chooser: an MSI or a portable ZIP.
    fn windows_kinds(&mut self, ui: &mut Ui) {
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
                egui::ComboBox::from_id_salt("windows-kind")
                    .selected_text(shown)
                    .width(210.0)
                    .show_ui(ui, |ui| {
                        for kind in [PackageKind::Msi, PackageKind::PortableZip] {
                            ui.selectable_value(&mut choice, Some(kind), crate::i18n::t(kind.label()));
                        }
                    })
                    .response
                    .labelled_by(label);
            });
            self.settings.preferred_kinds = choice.into_iter().collect();
            note(ui, tl!("Updates always use the format an app was installed with."));
        });
    }

    /// The Linux install-format chooser: system packages, Flatpak, AppImage, and the sandbox-only
    /// tarball, with the format the launcher itself runs with as the default suggestion.
    fn linux_kinds(&mut self, ui: &mut Ui) {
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
                egui::ComboBox::from_id_salt("kind")
                    .selected_text(shown)
                    .width(210.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut choice, None, default_label);
                        for k in [PackageKind::Deb, PackageKind::Rpm, PackageKind::ArchPkg, PackageKind::Flatpak, PackageKind::AppImage] {
                            ui.selectable_value(&mut choice, Some(k), crate::i18n::t(k.label()));
                        }
                        // The tarball is unpacked and run inside the launcher's own sandbox, so it
                        // is only ever on offer there (as the fallback when the host has no Flatpak).
                        if is_flatpak {
                            ui.selectable_value(&mut choice, Some(PackageKind::TarGz), crate::i18n::t(PackageKind::TarGz.label()));
                        }
                    })
                    .response
                    .labelled_by(label);
            });
            if choice != original {
                self.settings.preferred_kinds_explicit = Some(choice.is_some());
                self.settings.preferred_kinds = choice.or(default_kind).into_iter().collect();
            }
            note(ui, tl!("Updates always use the format an app was installed with."));
        });
    }

    /// The font store's download consent, preview settings and font sources, which every Craft app
    /// shares.
    #[cfg(not(target_arch = "wasm32"))]
    fn settings_fonts(&mut self, ui: &mut Ui) {
        sheet::panel(ui, tl!("Fonts"), |ui| {
            let now = ui.input(|i| i.time);
            let mut allowed = self.fonts.downloads_allowed(now);
            if ui.checkbox(&mut allowed, tl!("Allow font downloads")).changed()
                && let Err(e) = self.fonts.set_downloads_allowed(allowed)
            {
                self.toast_from_ui(fmt(tl!("Couldn't change the font download setting: {e}"), &[("e", &e)]), true);
            }
            note(
                ui,
                tl!(
                    "Fonts download from their sources only when you install one. Font previews have their own setting below. Every Craft app shares this setting."
                ),
            );
            ui.add_space(10.0);
            self.fonts.preview_settings_ui(ui);
            ui.add_space(10.0);
            widgets::hud(ui, tl!("Sources"), Tokens::get(ui.ctx()).faint);
            ui.add_space(2.0);
            self.fonts.sources_ui(ui, &self.framework.host, &self.settings.fonts);
        });
    }

    /// Tray, desktop and login-item choices. The whole panel is omitted when the host cannot manage
    /// apps or has no tray, desktops and login item; a failed login-item change becomes a UI toast
    /// instead of being ignored.
    fn settings_background(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        // Nothing to show on a host with no tray, desktops or login item: no empty box.
        if !self.caps.manage_apps || !(host.has_tray() || host.has_desktops() || host.login_item().is_some()) {
            return;
        }
        sheet::panel(ui, tl!("Running in the background"), |ui| {
            if host.has_tray() {
                ui.checkbox(&mut self.settings.close_to_tray, tl!("Keep running in the tray when the window is closed"));
            }
            if host.has_desktops() {
                ui.checkbox(&mut self.settings.show_on_current_desktop, tl!("Show the window on the current desktop")).on_hover_text(tl!(
                    "When on, opening the launcher from the menu bar brings its window to the desktop you're on. When off, macOS switches you to the desktop the window was on."
                ));
                ui.add_enabled_ui(host.has_tray() && self.settings.close_to_tray, |ui| {
                    ui.checkbox(&mut self.settings.hide_from_dock_when_hidden, tl!("Hide ArtCraft Launcher from the Dock while in the background"));
                });
            }
            if let Some(mut on) = host.login_item()
                && ui.checkbox(&mut on, tl!("Start ArtCraft Launcher when I log in")).changed()
                && let Err(e) = host.set_login_item(on)
            {
                self.toast_from_ui(fmt(tl!("Couldn't change the login item: {e}"), &[("e", &e)]), true);
            }
        });
    }

    /// Community links (Discord, website, GitHub and the social icons) opened through the safe
    /// external-link path; it queues no app actions.
    fn settings_community(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        sheet::panel(ui, tl!("Community"), |ui| {
            ui.label(RichText::new(tl!("Questions, ideas and news from the ArtCraft team")).color(t.muted));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                use artcraft_launcher_core::catalog::{GITHUB_URL, WEBSITE_URL};
                if widgets::button(ui, tl!("Join the Discord"), Kind::Primary, 0.0).on_hover_text(self.discord_url).clicked() {
                    widgets::open_external_link(ui.ctx(), self.discord_url);
                }
                if widgets::button(ui, tl!("Website"), Kind::Secondary, 0.0).on_hover_text(WEBSITE_URL).clicked() {
                    widgets::open_external_link(ui.ctx(), WEBSITE_URL);
                }
                if widgets::button(ui, tl!("GitHub"), Kind::Secondary, 0.0).on_hover_text(GITHUB_URL).clicked() {
                    widgets::open_external_link(ui.ctx(), GITHUB_URL);
                }
                // Wrap the social links as a group so their icons stay together.
                let width = widgets::icon_links_width(artcraft_launcher_core::catalog::SOCIAL.len(), 16.0);
                ui.allocate_ui_with_layout(vec2(width, theme::CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    widgets::social_icons(ui, 16.0);
                });
            });
        });
    }

    fn settings_app_icons(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let mut failure = None;
        sheet::panel(ui, tl!("Custom app icons"), |ui| {
            for entry in &self.entries {
                let app = entry.app;
                if app.kind != artcraft_launcher_core::catalog::AppKind::Official {
                    continue;
                }
                ui.push_id(app.id, |ui| {
                    ui.separator();
                    ui.horizontal(|ui| {
                        if let Some(image) = crate::icons::app_image(ui.ctx(), app.id, &self.settings.icon_for(app), true) {
                            ui.add(image.fit_to_exact_size(vec2(32.0, 32.0)));
                        }
                        ui.label(app.name);
                        let custom = crate::icons::custom(ui.ctx(), app.id).is_some();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let label = if custom { tl!("Change icon") } else { tl!("Set icon") };
                            let result = if widgets::button(ui, label, Kind::Secondary, 86.0).clicked() {
                                host.change_app_icon(app).map(|image| {
                                    if let Some(image) = image {
                                        crate::icons::set_custom(ui.ctx(), app.id, Some(image));
                                    }
                                })
                            } else if custom && widgets::button(ui, tl!("Reset icon"), Kind::Secondary, 80.0).clicked() {
                                host.reset_app_icon(app).map(|()| crate::icons::set_custom(ui.ctx(), app.id, None))
                            } else {
                                Ok(())
                            };
                            if let Err(error) = result {
                                failure = Some(format!("{}: {error}", app.name));
                            }
                        });
                    });
                });
            }
        });
        if let Some(message) = failure {
            self.toast_from_ui(message, true);
        }
    }

    fn settings_appearance(&mut self, ui: &mut Ui) {
        let mut theme_choice = self.settings.theme;
        let desktop = crate::views::wide_header(ui.ctx());
        let modes = ThemeChoice::ALL.map(|c| (c, Cell { label: c.label(), tip: c.label(), count: None }));
        let previous_scale = self.settings.text_scale_pct;
        let mut icon_sizes = |ui: &mut Ui| {
            use crate::settings::IconSize;
            let sizes = [(IconSize::Small, tl!("Small")), (IconSize::Medium, tl!("Medium")), (IconSize::Large, tl!("Large"))];
            widgets::cells(ui, &mut self.settings.icon_size, &sizes.map(|(size, label)| (size, Cell { label, tip: label, count: None })));
        };
        if desktop {
            let t = Tokens::get(ui.ctx());
            egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(egui::Margin::symmetric(19, 4)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                appearance_row(ui, tl!("Mode"), tl!("Follow the system or choose a mode."), |ui, _| {
                    widgets::cells(ui, &mut theme_choice, &modes);
                });
                appearance_row(ui, tl!("Theme"), tl!("Launcher color palette."), |ui, _| {
                    ui.label("ArtCraft");
                });
                appearance_row(ui, tl!("Density"), tl!("Comfortable gives controls more room."), |ui, _| {
                    widgets::cells(
                        ui,
                        &mut self.settings.compact_density,
                        &[
                            (true, Cell { label: tl!("Compact"), tip: tl!("Compact"), count: None }),
                            (false, Cell { label: tl!("Comfortable"), tip: tl!("Comfortable"), count: None }),
                        ],
                    );
                });
                appearance_row(ui, tl!("Text size"), tl!("Scales interface text."), |ui, label| {
                    let mut pct = self.settings.text_scale_pct.unwrap_or(100);
                    egui::ComboBox::from_id_salt("appearance-text-scale")
                        .selected_text(format!("{pct}%"))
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
                appearance_row(ui, tl!("Icon size"), tl!("Sets the app icon size on catalog cards."), |ui, _| icon_sizes(ui));
            });
            ui.add_space(14.0);
        } else {
            sheet::panel(ui, tl!("Appearance"), |ui| {
                ui.horizontal(|ui| widgets::cells(ui, &mut theme_choice, &modes));
                ui.label(tl!("Icon size"));
                ui.horizontal_wrapped(icon_sizes);
                ui.checkbox(&mut self.settings.hide_community_apps, tl!("Hide community apps"));
            });
        }
        if self.settings.text_scale_pct != previous_scale {
            self.apply_text_scale(ui.ctx());
        }
        self.settings.theme = theme_choice;
    }

    /// The Craft Apps' icons, in the launcher and on the desktop alike: one style for every app,
    /// and the way back to it once single apps were given their own (an installed app's menu).
    fn settings_icon_styles(&mut self, ui: &mut Ui) {
        let mut icon_choice = self.settings.icon_style.clone();
        let labels: Vec<(IconStyle, std::borrow::Cow<'static, str>)> = IconStyle::all()
            .into_iter()
            .map(|style| {
                let label = crate::icons::icon_style_label(&style);
                (style, label)
            })
            .collect();
        let styles: Vec<(IconStyle, Cell)> = labels.iter().map(|(style, label)| (style.clone(), Cell { label, tip: label, count: None })).collect();
        sheet::panel(ui, tl!("Icon packs"), |ui| {
            // Rows of whole cells: with up to 32 imported packs one row would pass the panel.
            let room = ui.available_width();
            for row in widgets::cell_rows(room, &styles.iter().map(|(_, cell)| widgets::cell_width(ui, cell)).collect::<Vec<_>>()) {
                ui.horizontal(|ui| {
                    widgets::cells(ui, &mut icon_choice, &styles[row]);
                });
            }
            self.settings_pack_actions(ui, &icon_choice);
            if self.settings.has_icon_overrides() {
                ui.add_space(6.0);
                if widgets::button(ui, tl!("Use for every app"), Kind::Secondary, 0.0).clicked() {
                    self.settings.app_icons.clear();
                }
            }
            note(ui, tl!("Apps without an ArtCraft alternate keep their own icon."));
            if self.caps.import_icon_packs {
                ui.add_space(6.0);
                let import = widgets::button(ui, tl!("Import icon pack…"), Kind::Secondary, 0.0);
                // Not in the frame of a click: egui gives focus up to the clicked spot then, and
                // "Remove pack" hands focus here in the frame it is clicked.
                let clicking = ui.input(|i| i.pointer.any_click());
                if !clicking && self.focus_return.take_if(|target| *target == crate::app::FocusTarget::Import).is_some() {
                    import.request_focus();
                }
                if import.clicked() {
                    self.icon_import.open();
                    self.dialog = Some(crate::app::Dialog::IconPackImport);
                }
            }
        });
        self.settings.icon_style = icon_choice;
    }

    /// "Edit…" and "Remove…" for the chosen style while it is an imported pack, or the question
    /// that comes before a removal: "Keep pack" (focused first) or "Remove pack"; Escape means
    /// Keep and does not close Settings. Both buttons wait while a removal of the pack is on its
    /// way.
    fn settings_pack_actions(&mut self, ui: &mut Ui, style: &IconStyle) {
        let pack = match style {
            IconStyle::Pack(id) if self.caps.import_icon_packs && icons::pack(id).is_some_and(|p| p.is_imported()) => Some(id.to_string()),
            _ => None,
        };
        let Some(pack) = pack else {
            // No such buttons now: a focus that was meant for them has nowhere to go.
            if matches!(self.focus_return, Some(crate::app::FocusTarget::Edit | crate::app::FocusTarget::Remove)) {
                self.focus_return = None;
            }
            self.icon_removal_ask = None;
            return;
        };
        let t = Tokens::get(ui.ctx());
        let removing = self.pack_removals.iter().any(|(_, sent)| *sent == pack);
        if removing || self.icon_removal_ask.as_ref().is_some_and(|ask| *ask != pack) {
            self.icon_removal_ask = None;
        }
        ui.add_space(6.0);
        if self.icon_removal_ask.is_some() {
            let name = icons::label(&pack).map(std::borrow::Cow::into_owned).unwrap_or_default();
            ui.add(
                egui::Label::new(
                    RichText::new(fmt(tl!("Remove {name}? Apps that use it go back to the default icon."), &[("name", &name)])).color(t.ink),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let keep = widgets::button(ui, tl!("Keep pack"), Kind::Secondary, 110.0);
                // The question just opened: its safe answer takes focus.
                if self.focus_return.take_if(|target| *target == crate::app::FocusTarget::Remove).is_some() {
                    keep.request_focus();
                }
                let remove = widgets::button(ui, tl!("Remove pack"), Kind::Danger, 110.0);
                // Escape answers Keep; the question, not Settings, takes it.
                let escaped = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                if keep.clicked() || escaped {
                    self.icon_removal_ask = None;
                    self.focus_return = Some(crate::app::FocusTarget::Remove);
                }
                if remove.clicked() {
                    let request = self.icon_import.next_request();
                    self.pack_removals.push((request, pack.clone()));
                    self.act_command(Command::RemoveIconPack { request, pack: pack.clone() });
                    self.icon_removal_ask = None;
                    self.focus_return = Some(crate::app::FocusTarget::Import);
                }
            });
            return;
        }
        ui.horizontal(|ui| {
            let edit = ui.add_enabled_ui(!removing, |ui| widgets::button(ui, tl!("Edit…"), Kind::Secondary, 0.0)).inner;
            if self.focus_return.take_if(|target| *target == crate::app::FocusTarget::Edit).is_some() {
                edit.request_focus();
            }
            if edit.clicked() {
                self.icon_import.open_edit(pack.clone());
                self.dialog = Some(crate::app::Dialog::IconPackImport);
            }
            let remove = ui.add_enabled_ui(!removing, |ui| widgets::button(ui, tl!("Remove…"), Kind::Secondary, 0.0)).inner;
            if self.focus_return.take_if(|target| *target == crate::app::FocusTarget::Remove).is_some() {
                remove.request_focus();
            }
            if remove.clicked() {
                self.icon_removal_ask = Some(pack.clone());
                // Next frame the question is there and Keep takes focus.
                self.focus_return = Some(crate::app::FocusTarget::Remove);
            }
        });
    }

    /// AI agents: one switch that lets MCP clients reach every installed Craft app through the
    /// `craft-ai-mcp` gateway (it is the person's consent: off, no agent reaches any app), then
    /// quick install (Add/Remove per MCP client found here) and the configuration to copy for any
    /// other client.
    fn settings_agents(&mut self, ui: &mut Ui) {
        // Behind the `AI-MCP` feature flag, set in `ArtCraft/flags.toml` or `CRAFT_FLAGS` only.
        if !self.caps.manage_apps || !self.mcp_agents.flag_on {
            return;
        }
        let t = Tokens::get(ui.ctx());
        let agents = self.mcp_agents.clone();
        sheet::panel(ui, tl!("AI agents"), |ui| {
            if !agents.gateway_found {
                ui.label(RichText::new(tl!("The Craft gateway (craft-ai-mcp) is not installed beside the launcher.")).size(12.0).color(t.muted));
            }
            if !agents.gateway_found && !agents.enabled {
                return;
            }
            let mut on = agents.enabled;
            if ui.checkbox(&mut on, tl!("Let AI agents use Craft apps")).changed() {
                self.act_command(Command::McpSetAgents { enabled: on });
            }
            note(
                ui,
                tl!(
                    "While this is on, AI apps that use MCP, such as Claude, Cursor or LM Studio, can work with every installed Craft app through one entry. While it is off, no agent can reach them, and the entries added here are removed."
                ),
            );
        });
        if !agents.enabled {
            return;
        }
        sheet::panel(ui, tl!("Quick install"), |ui| {
            note(ui, tl!("Adds the Craft apps to that client. Restart the client afterwards."));
            ui.add_space(4.0);
            for c in &agents.clients {
                self.draw_client_row(ui, &t, c, agents.gateway_found);
            }
            if let Some(gateway) = agents.gateway.as_deref() {
                ui.add_space(10.0);
                ui.label(RichText::new(tl!("Other clients")).strong());
                note(ui, tl!("Copy the configuration and paste it into the client's MCP settings."));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for format in McpConfigFormat::ALL {
                        let label = match format {
                            McpConfigFormat::Json => tl!("Copy JSON"),
                            McpConfigFormat::VsCode => tl!("Copy for VS Code"),
                            McpConfigFormat::CodexToml => tl!("Copy for Codex (TOML)"),
                        };
                        if ui.button(label).clicked() {
                            ui.ctx().copy_text(mcp_config(format, gateway));
                            self.toast(tl!("Configuration copied."), false);
                        }
                    }
                });
            }
        });
        sheet::panel(ui, tl!("App access"), |ui| {
            ui.label(tl!("Apps agents can reach: {count}").replace("{count}", &agents.apps.to_string()));
        });
    }

    /// One MCP client: its name, and Add or Remove (or "Not installed" when it isn't). Add is
    /// offered only while the gateway is there to add.
    fn draw_client_row(&mut self, ui: &mut Ui, t: &Tokens, c: &McpClientState, can_add: bool) {
        if crate::views::wide_header(ui.ctx()) {
            let icon = match c.client {
                artcraft_launcher_core::protocol::McpClient::ClaudeDesktop | artcraft_launcher_core::protocol::McpClient::ClaudeCode => {
                    egui::include_image!("../../../assets/agent-logos/claude.png")
                }
                artcraft_launcher_core::protocol::McpClient::Cursor => egui::include_image!("../../../assets/agent-logos/cursor.png"),
                artcraft_launcher_core::protocol::McpClient::LmStudio => egui::include_image!("../../../assets/agent-logos/lmstudio.png"),
            };
            egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(10).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(28.0, 28.0)).tint(t.ink));
                    ui.vertical(|ui| {
                        ui.strong(&c.name);
                        ui.small(if c.added {
                            tl!("Added")
                        } else if c.installed {
                            tl!("Installed")
                        } else {
                            tl!("Not installed")
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if c.added || c.installed && can_add {
                            let label = if c.added { tl!("Remove") } else { tl!("Add") };
                            if widgets::button(ui, label, Kind::Secondary, 100.0).clicked() {
                                self.act_command(Command::McpSetClient { client: c.client, added: !c.added });
                                self.mcp_restart_offer = (!c.added && c.restartable).then_some(c.client);
                            }
                        }
                    });
                });
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(c.name.as_str());
                if c.added {
                    ui.label(RichText::new(tl!("Added")).size(12.0).color(t.muted));
                    if ui.button(tl!("Remove")).clicked() {
                        self.act_command(Command::McpSetClient { client: c.client, added: false });
                        self.mcp_restart_offer = None;
                    }
                } else if c.installed && can_add {
                    if ui.button(tl!("Add")).clicked() {
                        self.act_command(Command::McpSetClient { client: c.client, added: true });
                        if c.restartable {
                            self.mcp_restart_offer = Some(c.client);
                        }
                    }
                } else if !c.installed {
                    ui.label(RichText::new(tl!("Not installed")).size(12.0).color(t.muted));
                }
            });
        }
        // A client reads its MCP servers only when it starts: right after adding, say so and offer
        // to do the restart, which people otherwise miss.
        if c.added && c.restartable && self.mcp_restart_offer == Some(c.client) {
            let name = [("client", c.name.as_str())];
            note(
                ui,
                &fmt(
                    tl!(
                        "{client} loads its MCP servers only when it starts, so the Craft apps appear after a restart. Restarting closes {client}, including a reply it is still writing."
                    ),
                    &name,
                ),
            );
            if ui.button(fmt(tl!("Restart {client}"), &name)).clicked() {
                self.act_command(Command::McpRestartClient { client: c.client });
                self.mcp_restart_offer = None;
                self.toast(fmt(tl!("Restarting {client}…"), &name), false);
            }
            ui.add_space(4.0);
        }
    }
}
