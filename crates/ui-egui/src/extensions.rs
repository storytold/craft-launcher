//! Read-only project discovery. All platform-specific transport belongs to the backend.
use artcraft_launcher_core::extensions::{CatalogPage, CatalogReply, Listing, MARKETPLACE};
use artcraft_launcher_core::protocol::Backend;
use egui::Ui;

use crate::i18n::fmt;
use crate::theme::Tokens;
use crate::widgets;

#[derive(Default)]
pub(crate) struct Extensions {
    pending: Option<CatalogReply>,
    page: Option<Result<CatalogPage, String>>,
    offset: u32,
    pub(crate) filter: String,
    publisher: Option<bool>,
    host: String,
    category: String,
    list: bool,
    kind: String,
    expanded_shelves: [bool; 2],
    detail: Option<(String, String)>,
    installed: Option<Vec<String>>,
    pub(crate) installed_only: bool,
}

impl Extensions {
    pub fn browse_themes(&mut self) {
        self.installed_only = false;
        self.filter.clear();
        self.publisher = None;
        self.host.clear();
        self.category.clear();
        self.kind = "theme".to_owned();
    }

    /// Shows the listing a search hit names: the name becomes the text filter and every other
    /// filter is cleared, so a type, host, category or publisher filter left set does not hide it.
    pub fn open_hit(&mut self, name: String) {
        self.installed_only = false;
        self.publisher = None;
        self.host.clear();
        self.category.clear();
        self.kind.clear();
        self.filter = name;
    }

    pub fn load(&mut self, ctx: &egui::Context, backend: &dyn Backend) {
        if self.page.is_none() && self.pending.is_none() {
            match backend.extension_catalog(self.offset) {
                Ok(rx) => self.pending = Some(rx),
                Err(message) => self.page = Some(Err(message)),
            }
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(result) => self.page = Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.page = Some(Err(tl!("Connection lost").to_owned())),
            }
            self.pending = None;
        }
    }

    pub fn search(&self, query: &str) -> Vec<(String, String)> {
        let Some(Ok(page)) = &self.page else {
            return Vec::new();
        };
        let mut hits: Vec<_> = page
            .items
            .iter()
            .filter_map(|r| {
                let rank = crate::views::search_rank(&r.name, query)?;
                Some((std::cmp::Reverse(rank), r.name.clone(), r.summary.clone()))
            })
            .collect();
        hits.sort_unstable();
        hits.into_iter().take(3).map(|(_, name, summary)| (name, summary)).collect()
    }

    pub fn fixture(&mut self, catalog: CatalogPage, installed: Vec<String>) {
        self.page = Some(Ok(catalog));
        self.installed = Some(installed);
    }

    fn filters(&mut self, ui: &mut Ui) {
        ui.set_min_width(270.0);
        ui.horizontal(|ui| {
            ui.strong(tl!("Filters"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tl!("Reset filters")).clicked() {
                    self.filter.clear();
                    self.kind.clear();
                    self.host.clear();
                    self.category.clear();
                    self.publisher = None;
                }
            });
        });
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tl!("Filter extensions"))).accessible_name(tl!("Filter extensions"));
        let items = self.page.as_ref().and_then(|page| page.as_ref().ok()).map_or(&[][..], |page| page.items.as_slice());
        let hosts: std::collections::BTreeSet<_> = items.iter().flat_map(|item| item.compatibility.iter().map(|c| c.host.as_str())).collect();
        let categories: std::collections::BTreeSet<_> =
            items.iter().filter_map(|item| item.details.category.as_deref()).filter(|s| !s.is_empty()).collect();
        for (label, choices, value) in [(tl!("Works with"), hosts, &mut self.host), (tl!("Category"), categories, &mut self.category)] {
            if choices.is_empty() {
                continue;
            }
            ui.horizontal(|ui| {
                let heading = ui.label(label);
                let combo = egui::ComboBox::from_id_salt(label).selected_text(if value.is_empty() { tl!("All") } else { value.as_str() });
                widgets::filter_dropdown(ui, combo, |ui| {
                    let mut response = ui.selectable_value(value, String::new(), tl!("All"));
                    for name in choices {
                        response |= ui.selectable_value(value, name.to_owned(), name);
                    }
                    response
                })
                .response
                .labelled_by(heading.id);
            });
        }
        ui.label(tl!("Publisher"));
        ui.horizontal(|ui| {
            for (value, label) in [(None, tl!("All")), (Some(true), tl!("ArtCraft")), (Some(false), tl!("Community"))] {
                ui.selectable_value(&mut self.publisher, value, label);
            }
        });
        if ui.button(tl!("Done")).clicked() {
            ui.close();
        }
    }

    pub fn show(&mut self, ui: &mut Ui, backend: &dyn Backend) {
        let t = Tokens::get(ui.ctx());
        ui.horizontal_wrapped(|ui| {
            let mut choices = vec![(false, widgets::Cell { label: tl!("Discover"), tip: tl!("Discover"), count: None })];
            if let Some(installed) = &self.installed {
                choices.push((true, widgets::Cell { label: tl!("Installed"), tip: tl!("Installed"), count: Some((installed.len(), None)) }));
            }
            widgets::cells(ui, &mut self.installed_only, &choices);
            if ui.link("craft.ing ↗").clicked() {
                widgets::open_external_link(ui.ctx(), MARKETPLACE);
            }
            if !cfg!(target_arch = "wasm32") {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(icon) = crate::icons::glyph(if self.list { "list" } else { "layout-grid" })
                        && widgets::nav_icon(ui, icon, tl!("View"), 36.0, false).clicked()
                    {
                        self.list = !self.list;
                    }
                    let filters = widgets::button(ui, tl!("Filters"), widgets::Kind::Secondary, 88.0);
                    widgets::filter_popover(&filters, |ui| self.filters(ui));
                    let kinds: std::collections::BTreeSet<_> = self
                        .page
                        .as_ref()
                        .and_then(|p| p.as_ref().ok())
                        .into_iter()
                        .flat_map(|page| &page.items)
                        .map(|p| p.details.kind.as_str())
                        .filter(|s| !s.is_empty())
                        .collect();
                    egui::ComboBox::from_id_salt("extension-kind")
                        .selected_text(if self.kind.is_empty() { tl!("All types") } else { &self.kind })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.kind, String::new(), tl!("All"));
                            for kind in kinds {
                                ui.selectable_value(&mut self.kind, kind.to_owned(), kind);
                            }
                        })
                        .response
                        .accessible_name(tl!("All types"));
                    if let Some(Ok(page)) = &self.page {
                        let count = if self.installed_only { self.installed.as_ref().map(Vec::len) } else { page.total };
                        if let Some(count) = count {
                            ui.small(fmt(tl!("{count} extensions"), &[("count", &count.to_string())]));
                        }
                    }
                });
            }
        });
        if cfg!(target_arch = "wasm32") {
            return;
        }
        self.load(ui.ctx(), backend);
        if self.pending.is_some() {
            ui.spinner();
            return;
        }
        let Some(Ok(page)) = &self.page else {
            if let Some(Err(message)) = &self.page {
                ui.label(message);
            }
            if ui.button(tl!("Retry")).clicked() {
                self.page = None;
            }
            return;
        };
        if self.publisher.is_some() || [&self.host, &self.category, &self.kind, &self.filter].iter().any(|s| !s.is_empty()) {
            ui.horizontal_wrapped(|ui| {
                for value in [&mut self.host, &mut self.category, &mut self.kind, &mut self.filter] {
                    if !value.is_empty() && ui.button(format!("{value} ×")).clicked() {
                        value.clear();
                    }
                }
                if let Some(official) = self.publisher
                    && ui.button(format!("{} ×", if official { tl!("ArtCraft") } else { tl!("Community") })).clicked()
                {
                    self.publisher = None;
                }
            });
        }
        ui.add_space(if self.installed_only { 20.0 } else { 16.0 });
        let filter = self.filter.trim().to_lowercase();
        let visible: Vec<_> = page
            .items
            .iter()
            .filter(|p| {
                (!self.installed_only || self.installed.as_ref().is_some_and(|ids| ids.contains(&p.path_slug)))
                    && self.publisher.is_none_or(|official| official == p.details.official)
                    && (self.category.is_empty() || p.details.category.as_deref() == Some(self.category.as_str()))
                    && (self.host.is_empty() || p.compatibility.iter().any(|c| c.host.eq_ignore_ascii_case(&self.host)))
                    && (self.kind.is_empty() || self.kind.eq_ignore_ascii_case(&p.details.kind))
                    && (p.name.to_lowercase().contains(&filter)
                        || p.namespace.display_name.to_lowercase().contains(&filter)
                        || p.compatibility.iter().any(|c| c.host.to_lowercase().contains(&filter)))
            })
            .collect();
        let paging = self.offset > 0 || page.next_offset.is_some_and(|offset| offset > self.offset);
        let h = ui.available_height() - if paging { 42.0 } else { 0.0 };
        egui::ScrollArea::vertical().max_height(h.max(32.0)).id_salt("extension-list").show(ui, |ui| {
            ui.set_width(ui.available_width());
            if visible.is_empty() {
                ui.label(tl!("No matching extensions"));
                return;
            }
            if (self.installed_only || self.list) && ui.available_width() >= 900.0 {
                Self::listing_table(ui, &visible, &t, &mut self.detail);
                return;
            }
            if self.installed_only || self.list {
                for item in visible {
                    egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(16).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width() * 0.40);
                                ui.strong(&item.name);
                                ui.small(&item.summary);
                                Self::project_link(ui, item);
                            });
                            ui.vertical(|ui| {
                                ui.set_width(240.0_f32.min(ui.available_width() * 0.4));
                                for host in &item.compatibility {
                                    ui.small(&host.host);
                                }
                            });
                            ui.label(item.details.version.as_deref().unwrap_or_default());
                            if let Some(rating) = item.details.rating_average {
                                ui.small(format!("{rating:.1} / 5"));
                            }
                        });
                    });
                }
                return;
            }
            ui.spacing_mut().item_spacing.x = 20.0;
            let cols = ((ui.available_width() + 20.0) / 420.0).floor().clamp(1.0, 6.0) as usize;
            let browsing = filter.is_empty() && self.host.is_empty() && self.kind.is_empty() && self.category.is_empty() && self.publisher.is_none();
            let spotlight = if cols > 1 && browsing {
                visible.iter().copied().find(|item| item.details.featured).or_else(|| {
                    visible
                        .iter()
                        .copied()
                        .filter_map(|item| item.details.rating_average.map(|score| (item, score)))
                        .max_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(item, _)| item)
                })
            } else {
                None
            };
            if let Some(spotlight) = spotlight {
                ui.horizontal_top(|ui| {
                    let width = ui.available_width() - 20.0;
                    ui.vertical(|ui| {
                        ui.set_width(width * (880.0 / 1340.0));
                        Self::spotlight(ui, spotlight, &t, &mut self.detail);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(width * (460.0 / 1340.0));
                        egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(16).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(162.0);
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.strong(tl!("Top rated"));
                            let mut ranked = visible.clone();
                            ranked.sort_by(|a, b| {
                                b.details.rating_average.unwrap_or_default().total_cmp(&a.details.rating_average.unwrap_or_default())
                            });
                            for (index, item) in ranked.into_iter().filter(|item| item.details.rating_average.is_some()).take(4).enumerate() {
                                ui.horizontal(|ui| {
                                    ui.small(format!("{:02}", index + 1));
                                    ui.label(&item.name);
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.small(format!("{:.1} / 5", item.details.rating_average.unwrap_or_default()));
                                    });
                                });
                            }
                        });
                    });
                });
            }
            if cols > 1 && browsing {
                ui.add_space(12.0);
                let hosts: std::collections::BTreeSet<_> = visible.iter().flat_map(|p| p.compatibility.iter().map(|c| c.host.as_str())).collect();
                if !hosts.is_empty() {
                    ui.strong(tl!("Browse by Craft app"));
                    ui.horizontal_wrapped(|ui| {
                        let count = 8;
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let tile = ((ui.available_width() + 12.0) / count as f32 - 12.0).clamp(108.0, 160.0);
                        for host in hosts.iter().take(8) {
                            let app = artcraft_launcher_core::SUITE.iter().find(|app| app.name.eq_ignore_ascii_case(host));
                            let label = app.map_or(*host, |app| app.name);
                            let mut button = egui::Button::new(label);
                            if let Some(image) = app.and_then(|app| crate::icons::app_image(ui.ctx(), app.id, true)) {
                                button = egui::Button::image_and_text(image.fit_to_exact_size(egui::vec2(26.0, 26.0)), label);
                            }
                            if ui.add_sized([tile, 52.0], button.fill(t.surface).stroke(t.hairline())).clicked() {
                                self.host = host.to_string();
                            }
                        }
                    });
                }
            }
            let (themes, projects): (Vec<_>, Vec<_>) = visible
                .into_iter()
                .filter(|item| !spotlight.is_some_and(|featured| std::ptr::eq(*item, featured)))
                .partition(|item| matches!(item.details.kind.to_ascii_lowercase().as_str(), "theme" | "themes" | "preset" | "presets"));
            for ((heading, items), expanded) in
                [(tl!("New on craft.ing"), projects), (tl!("Themes and presets"), themes)].into_iter().zip(&mut self.expanded_shelves)
            {
                if items.is_empty() {
                    continue;
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.strong(heading);
                    if items.len() > cols && browsing {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.link(if *expanded { tl!("Show less") } else { tl!("View all") }).clicked() {
                                *expanded = !*expanded;
                            }
                        });
                    }
                });
                let count = if *expanded || !browsing { items.len() } else { items.len().min(cols) };
                for row in items[..count].chunks(cols) {
                    ui.columns(cols, |cells| {
                        for (cell, item) in cells.iter_mut().zip(row) {
                            Self::card(cell, item, 134.0, &t);
                        }
                    });
                }
            }
        });
        if let Some((publisher, slug)) = &self.detail {
            if let Some(item) = page.items.iter().find(|item| &item.path_slug == slug && &item.namespace.handle == publisher) {
                let dialog = crate::sheet::modal(egui::Id::unique("extension-details")).show(ui.ctx(), |ui| {
                    ui.set_max_width(440.0_f32.min(ui.ctx().content_rect().width() - 40.0));
                    ui.heading(&item.name);
                    ui.label(&item.summary);
                    ui.label(fmt(tl!("by {name}"), &[("name", &item.namespace.display_name)]));
                    let hosts = item.compatibility.iter().map(|host| host.host.as_str()).collect::<Vec<_>>().join(", ");
                    if !hosts.is_empty() {
                        ui.label(format!("{} · {hosts}", tl!("Works with")));
                    }
                    if let Some(version) = &item.details.version {
                        ui.label(format!("{} · {version}", tl!("Version")));
                    }
                    if let Some(size) = &item.details.size_label {
                        ui.label(size);
                    }
                    if let Some(url) = item.project_page()
                        && ui.link("craft.ing ↗").clicked()
                    {
                        widgets::open_external_link(ui.ctx(), &url);
                    }
                    if widgets::button(ui, tl!("Done"), widgets::Kind::Secondary, 80.0).clicked() {
                        ui.close();
                    }
                });
                dialog.response.clone().accessible_name(&item.name);
                if dialog.should_close() {
                    self.detail = None;
                }
            } else {
                self.detail = None;
            }
        }
        let next = page.next_offset.filter(|n| *n > self.offset);
        ui.horizontal(|ui| {
            if self.offset > 0 && ui.button(tl!("Previous")).clicked() {
                self.offset = self.offset.saturating_sub(24);
                self.page = None;
            }
            if let Some(next) = next
                && ui.button(tl!("Next")).clicked()
            {
                self.offset = next;
                self.page = None;
            }
        });
    }

    fn listing_table(ui: &mut Ui, listings: &[&Listing], t: &Tokens, detail: &mut Option<(String, String)>) {
        use egui_extras::{Column, TableBuilder};

        let width = ui.available_width();
        let row_spacing = ui.spacing().item_spacing;
        egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(egui::Margin::symmetric(23, 0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let left = ui.cursor().left();
            let top = ui.cursor().top();
            let head = egui::Rect::from_min_size(egui::pos2(left - 23.0, top), egui::vec2(width - 2.0, 36.0));
            ui.painter().rect_filled(head, 0.0, t.context_surface);
            let inner = ui.available_width();
            TableBuilder::new(ui)
                .vscroll(false)
                .striped(false)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::exact(inner * 0.317).clip(true))
                .column(Column::exact(inner * 0.19).clip(true))
                .column(Column::remainder())
                .column(Column::exact(inner * 0.15))
                .header(36.0, |mut row| {
                    for label in [tl!("Extensions"), tl!("Works with"), tl!("Version"), tl!("Actions")] {
                        row.col(|ui| {
                            widgets::hud(ui, label, t.table_heading());
                        });
                    }
                })
                .body(|mut body| {
                    for item in listings {
                        body.row(80.0, |mut row| {
                            row.col(|ui| {
                                ui.spacing_mut().item_spacing = row_spacing;
                                let glyph = match item.details.kind.to_ascii_lowercase().as_str() {
                                    "theme" => "palette",
                                    "brushes" => "paintbrush",
                                    "plugin" => "puzzle",
                                    _ => "boxes",
                                };
                                if let Some(icon) = crate::icons::glyph(glyph) {
                                    ui.add(egui::Image::new(icon).fit_to_exact_size(egui::Vec2::splat(44.0)).tint(t.accent_ink));
                                }
                                ui.vertical(|ui| {
                                    ui.add(egui::Label::new(egui::RichText::new(&item.name).strong()).truncate());
                                    ui.add(egui::Label::new(egui::RichText::new(&item.summary).small().color(t.muted)).truncate())
                                        .on_hover_text(&item.summary);
                                });
                            });
                            row.col(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                for host in &item.compatibility {
                                    let app = artcraft_launcher_core::SUITE.iter().find(|app| app.name.eq_ignore_ascii_case(&host.host));
                                    if let Some(image) = app.and_then(|app| crate::icons::app_image(ui.ctx(), app.id, true)) {
                                        ui.add(image.fit_to_exact_size(egui::Vec2::splat(22.0)).alt_text(&host.host)).on_hover_text(&host.host);
                                    } else {
                                        ui.small(&host.host);
                                    }
                                }
                            });
                            row.col(|ui| {
                                ui.vertical(|ui| {
                                    if let Some(version) = &item.details.version {
                                        ui.label(version);
                                    }
                                    if let Some(size) = &item.details.size_label {
                                        ui.small(size);
                                    }
                                    if let Some(rating) = item.details.rating_average {
                                        ui.small(format!("{rating:.1} / 5"));
                                    }
                                });
                            });
                            row.col(|ui| {
                                if widgets::button(ui, tl!("View details"), widgets::Kind::Secondary, 100.0)
                                    .accessible_name(format!("{} · {}", tl!("View details"), item.name))
                                    .clicked()
                                {
                                    *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
                                }
                            });
                        });
                    }
                });
            for index in 1..listings.len() {
                let y = top + 36.0 + index as f32 * 80.0;
                ui.painter().rect_filled(egui::Rect::from_min_size(egui::pos2(left, y), egui::vec2(inner, 1.0)), 0.0, t.table_divider);
            }
            let (footer, _) = ui.allocate_exact_size(egui::vec2(inner, 54.0), egui::Sense::hover());
            let background = footer.expand2(egui::vec2(23.0, 0.0));
            ui.painter().rect_filled(background, 0.0, t.context_surface);
            ui.painter().hline(background.x_range(), footer.top(), t.hairline());
            ui.scope_builder(egui::UiBuilder::new().max_rect(footer).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                ui.small(tl!("Catalog source"));
                ui.add_space(8.0);
                if ui.link("craft.ing ↗").clicked() {
                    widgets::open_external_link(ui.ctx(), MARKETPLACE);
                }
            });
        });
    }
    fn spotlight(ui: &mut Ui, item: &Listing, t: &Tokens, detail: &mut Option<(String, String)>) {
        let frame = egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(egui::Margin::symmetric(23, 15)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(164.0);
            widgets::hud(ui, if item.details.featured { tl!("Featured") } else { tl!("Top rated") }, t.accent_ink);
            ui.add_space(6.0);
            ui.label(egui::RichText::new(&item.name).size(20.0).strong());
            ui.label(&item.summary);
            ui.small(fmt(tl!("by {name}"), &[("name", &item.namespace.display_name)]));
            if let (Some(count), Some(size)) = (&item.details.downloads_label, &item.details.size_label) {
                ui.small(fmt(tl!("{count} downloads · {size}"), &[("count", count), ("size", size)]));
            }
            ui.horizontal_wrapped(|ui| {
                for host in &item.compatibility {
                    if let Some(app) = artcraft_launcher_core::SUITE.iter().find(|app| app.name.eq_ignore_ascii_case(&host.host))
                        && let Some(icon) = crate::icons::app_image(ui.ctx(), app.id, true)
                    {
                        ui.add(icon.fit_to_exact_size(egui::Vec2::splat(24.0)).alt_text(&host.host)).on_hover_text(&host.host);
                    } else {
                        ui.small(&host.host);
                    }
                }
                if widgets::button(ui, tl!("View details"), widgets::Kind::Secondary, 108.0).clicked() {
                    *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
                }
                if let Some(url) = item.project_page()
                    && ui.link("craft.ing ↗").accessible_name(format!("{} · craft.ing", item.name)).clicked()
                {
                    widgets::open_external_link(ui.ctx(), &url);
                }
            });
        });
        let rect = frame.response.rect;
        ui.painter().rect_filled(rect.with_max_x(rect.left() + 4.0), 0.0, t.accent);
    }

    fn card(ui: &mut Ui, item: &artcraft_launcher_core::extensions::Listing, height: f32, t: &Tokens) {
        egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(16).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(height);
            ui.horizontal(|ui| {
                let shape = match item.details.kind.to_lowercase().as_str() {
                    "theme" => "palette",
                    "brushes" => "paintbrush",
                    "plugin" => "puzzle",
                    _ => "boxes",
                };
                if let Some(icon) = crate::icons::glyph(shape) {
                    ui.add(egui::Image::new(icon).fit_to_exact_size(egui::vec2(32.0, 32.0)).tint(t.accent_ink));
                }
                ui.vertical(|ui| {
                    ui.strong(&item.name);
                    ui.label(&item.summary);
                });
            });
            ui.small(fmt(tl!("by {name}"), &[("name", &item.namespace.display_name)]));
            ui.horizontal_wrapped(|ui| {
                for host in &item.compatibility {
                    ui.small(&host.host);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.small(&item.details.kind);
                if let Some(version) = &item.details.version {
                    ui.small(version);
                }
                Self::project_link(ui, item);
            });
        });
    }
    fn project_link(ui: &mut Ui, item: &artcraft_launcher_core::extensions::Listing) {
        if let Some(url) = item.project_page()
            && ui.link("craft.ing ↗").accessible_name(format!("craft.ing ↗ · {}", item.name)).clicked()
        {
            widgets::open_external_link(ui.ctx(), &url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use artcraft_launcher_core::extensions::{Listing, Publisher};
    use artcraft_launcher_core::protocol::{Capabilities, Command, Event};
    use egui_kittest::kittest::Queryable;

    struct NoBackend;
    impl Backend for NoBackend {
        fn send(&mut self, _command: Command) {}
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
            None
        }
        fn now(&self) -> i64 {
            0
        }
    }

    fn listing(name: &str, slug: &str) -> Listing {
        Listing {
            details: Default::default(),
            name: name.into(),
            summary: String::new(),
            namespace: Publisher { handle: "studio".into(), display_name: "Studio".into() },
            path_slug: slug.into(),
            compatibility: Vec::new(),
        }
    }

    fn shown(list: bool, installed_only: bool) -> egui_kittest::Harness<'static, Extensions> {
        let mut extensions = Extensions { list, installed_only, ..Default::default() };
        extensions.fixture(
            CatalogPage { items: vec![listing("Ink Brush", "ink-brush"), listing("Bad Slug", "..")], next_offset: None, total: Some(2) },
            vec!["ink-brush".into(), "..".into()],
        );
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(400.0, 700.0))
            .allow_missing_glyphs()
            .build_ui_state(|ui, extensions: &mut Extensions| extensions.show(ui, &NoBackend), extensions);
        harness.run_steps(3);
        harness
    }

    #[test]
    fn list_and_installed_rows_link_to_the_project_page_like_cards() {
        for (list, installed_only) in [(false, false), (true, false), (false, true)] {
            let mut harness = shown(list, installed_only);
            let link = harness.query_all_by_label("craft.ing ↗ · Ink Brush").next();
            assert!(link.is_some(), "list={list} installed_only={installed_only}");
            if let Some(link) = link {
                let rect = link.rect();
                assert!(rect.max.x <= 400.0, "the link stays inside a narrow row: {rect:?}");
                link.click_accesskit();
            }
            assert!(harness.query_all_by_label("craft.ing ↗ · Bad Slug").next().is_none(), "list={list} installed_only={installed_only}");
            harness.step();
            let opened_urls: Vec<_> = harness
                .output()
                .platform_output
                .commands
                .iter()
                .filter_map(|command| match command {
                    egui::OutputCommand::OpenUrl(open) => Some(open.url.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(opened_urls, ["https://craft.ing/studio/ink-brush"], "list={list} installed_only={installed_only}");
        }
    }

    #[test]
    fn a_search_hit_shows_its_listing_whatever_filters_were_set() {
        let mut extensions = Extensions {
            kind: "theme".into(),
            host: "Example Host".into(),
            category: "Example".into(),
            publisher: Some(true),
            installed_only: true,
            ..Default::default()
        };
        let mut plugin = listing("Ink Brush", "ink-brush");
        plugin.details.kind = "plugin".into();
        extensions.fixture(CatalogPage { items: vec![plugin], next_offset: None, total: None }, Vec::new());
        extensions.open_hit("Ink Brush".into());
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(400.0, 700.0))
            .allow_missing_glyphs()
            .build_ui_state(|ui, extensions: &mut Extensions| extensions.show(ui, &NoBackend), extensions);
        harness.run_steps(3);
        assert!(harness.query_all_by_label("craft.ing ↗ · Ink Brush").next().is_some(), "a filter left set hid the listing the hit named");
    }
}
