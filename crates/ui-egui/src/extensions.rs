//! Read-only project discovery. All platform-specific transport belongs to the backend.
use artcraft_launcher_core::extensions::{CatalogPage, CatalogReply, Listing, MARKETPLACE};
use artcraft_launcher_core::protocol::Backend;
use egui::Ui;

use crate::i18n::fmt;
use crate::theme::Tokens;
use crate::widgets;

mod browse;
mod decode;
mod detail;
mod featured;
mod load;
mod parts;
mod sort;
mod thumbs;

/// The page's three views. Only Discover has a source today: the launcher does not install or
/// track extensions, so Installed and Updates say so instead of showing a count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Discover,
    Installed,
    Updates,
}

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
    sort: sort::Order,
    expanded_shelves: [bool; 2],
    detail: Option<(String, String)>,
    installed: Option<Vec<String>>,
    pub(crate) tab: Tab,
    /// When the first catalog request and the latest one were sent (`perf::now_ms`), for the frame log.
    load_started: Option<f64>,
    request_started: f64,
    /// The saved catalog was looked for (once, on the first load).
    seeded: bool,
    /// `page` holds the saved catalog while fresh pages gather in `incoming`.
    refreshing: bool,
    incoming: Option<Result<CatalogPage, String>>,
    /// Loading stopped after a failure, until Retry or another window.
    halted: bool,
    /// Why a later request failed while listings were already in sight.
    failure: Option<String>,
    /// Requests sent for the window on show.
    requests: u32,
    /// The offset the latest request asked for: a reply must name a next offset past it.
    asked: u32,
    /// Where each window before this one started, oldest first: what Previous returns to.
    earlier: Vec<u32>,
    /// The listings' pictures, asked for as the catalog arrives.
    thumbs: thumbs::Thumbs,
    /// The covers of the featured listings, which come apart from the catalog.
    covers: featured::Covers,
}

impl Extensions {
    pub fn browse_themes(&mut self) {
        self.tab = Tab::Discover;
        self.filter.clear();
        self.publisher = None;
        self.host.clear();
        self.category.clear();
        self.kind = "theme".to_owned();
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

    /// Clears the search text and every filter: Reset in the Filters popover and Clear all after
    /// the chips.
    pub(super) fn reset_filters(&mut self) {
        self.filter.clear();
        self.kind.clear();
        self.host.clear();
        self.category.clear();
        self.publisher = None;
        self.sort = sort::Order::Catalog;
    }

    /// Whether the chosen tab has nothing behind it: Updates always, and Installed until a
    /// backend reports what is installed. The page then says so instead of listing anything.
    fn untracked(&self) -> bool {
        match self.tab {
            Tab::Discover => false,
            Tab::Installed => self.installed.is_none(),
            Tab::Updates => true,
        }
    }

    /// The tabs and the catalog controls: the page's toolbar in the shared scrolling shell.
    pub fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            // A count shows only when something reports it; no source means no number.
            let installed = self.installed.as_ref().map(|installed| (installed.len(), None));
            let choices = [
                (Tab::Discover, widgets::Cell { label: tl!("Discover"), tip: tl!("Discover"), count: None }),
                (Tab::Installed, widgets::Cell { label: tl!("Installed"), tip: tl!("Installed"), count: installed }),
                (Tab::Updates, widgets::Cell { label: tl!("Updates"), tip: tl!("Updates"), count: None }),
            ];
            crate::bar::tabs(ui, &mut self.tab, &choices);
            if crate::bar::text_button(ui, "craft.ing ↗").clicked() {
                widgets::open_external_link(ui.ctx(), MARKETPLACE);
            }
            if !cfg!(target_arch = "wasm32") {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (glyph, current, next) =
                        if self.list { ("list", tl!("List"), tl!("Grid")) } else { ("layout-grid", tl!("Grid"), tl!("List")) };
                    if crate::bar::view_button(ui, glyph, current, next).clicked() {
                        self.list = !self.list;
                    }
                    let active =
                        usize::from(self.publisher.is_some()) + [&self.host, &self.category, &self.filter].iter().filter(|v| !v.is_empty()).count();
                    crate::filter_panel::button(ui, active, |ui| self.filters(ui));
                    let kinds: std::collections::BTreeSet<_> = self
                        .page
                        .as_ref()
                        .and_then(|p| p.as_ref().ok())
                        .into_iter()
                        .flat_map(|page| &page.items)
                        .map(|p| p.details.kind.as_str())
                        .filter(|s| !s.is_empty())
                        .collect();
                    let kinds: Vec<String> = kinds.into_iter().map(str::to_owned).collect();
                    crate::bar::dropdown(ui, "extension-kind", tl!("All types"), tl!("All"), &mut self.kind, kinds.iter().map(String::as_str));
                    if let Some(Ok(page)) = &self.page
                        && !self.untracked()
                    {
                        let count = if self.tab == Tab::Installed { self.installed.as_ref().map(Vec::len) } else { page.total };
                        if let Some(count) = count {
                            crate::bar::count(ui, &fmt(tl!("{count} extensions"), &[("count", &count.to_string())]));
                        }
                    }
                });
            }
        });
    }

    /// The chosen tab's content, below the toolbar. The shell owns the scrolling.
    pub fn body(&mut self, ui: &mut Ui, backend: &dyn Backend) {
        if cfg!(target_arch = "wasm32") {
            return;
        }
        let t = Tokens::get(ui.ctx());
        if self.untracked() {
            ui.label(egui::RichText::new(tl!("The launcher lists extensions from craft.ing. It does not install or track them yet.")).color(t.muted));
            return;
        }
        self.load(ui.ctx(), backend);
        // Only the first page waits behind the loading state. Later pages add to the listings in
        // sight (a spinner under them says more is coming), so the page appears after one request.
        if self.pending.is_some() && self.page.is_none() {
            crate::page_parts::loading(ui);
            return;
        }
        let Some(Ok(page)) = &self.page else {
            let message = self.page.as_ref().and_then(|page| page.as_ref().err()).map(String::as_str);
            if crate::page_parts::error(ui, message) {
                self.retry();
            }
            return;
        };
        self.thumbs.sync(ui.ctx(), backend, &page.items);
        if self.publisher.is_some() || [&self.host, &self.category, &self.kind, &self.filter].iter().any(|s| !s.is_empty()) {
            let mut clear_all = false;
            ui.horizontal_wrapped(|ui| {
                use crate::page_parts::chip;
                for value in [&mut self.host, &mut self.category, &mut self.kind, &mut self.filter] {
                    if !value.is_empty() && chip(ui, value) {
                        value.clear();
                    }
                }
                if let Some(official) = self.publisher
                    && chip(ui, if official { tl!("Official") } else { tl!("Community") })
                {
                    self.publisher = None;
                }
                clear_all = crate::page_parts::clear_all(ui);
            });
            if clear_all {
                // As `reset_filters`, field by field: the catalog page is still borrowed here.
                for value in [&mut self.host, &mut self.category, &mut self.kind, &mut self.filter] {
                    value.clear();
                }
                self.publisher = None;
                self.sort = sort::Order::Catalog;
            }
            ui.add_space(12.0);
        }
        let installed_only = self.tab == Tab::Installed;
        let filter = self.filter.trim().to_lowercase();
        let mut visible: Vec<_> = page
            .items
            .iter()
            .filter(|p| {
                (!installed_only || self.installed.as_ref().is_some_and(|ids| ids.contains(&p.path_slug)))
                    && self.publisher.is_none_or(|official| official == p.details.official)
                    && (self.category.is_empty() || p.details.category.as_deref() == Some(self.category.as_str()))
                    && (self.host.is_empty() || p.compatibility.iter().any(|c| c.host.eq_ignore_ascii_case(&self.host)))
                    && (self.kind.is_empty() || self.kind.eq_ignore_ascii_case(&p.details.kind))
                    && (p.name.to_lowercase().contains(&filter)
                        || p.namespace.display_name.to_lowercase().contains(&filter)
                        || p.compatibility.iter().any(|c| c.host.to_lowercase().contains(&filter)))
            })
            .collect();
        sort::arrange(&mut visible, self.sort);
        // The Filters popover shows this count beside Done.
        ui.data_mut(|d| d.insert_temp(egui::Id::unique("extensions-matching"), visible.len()));
        ui.scope(|ui| {
            ui.set_width(ui.available_width());
            if visible.is_empty() {
                crate::page_parts::empty(ui, tl!("No matching extensions"));
                return;
            }
            if (installed_only || self.list) && ui.available_width() >= 900.0 {
                Self::listing_table(ui, &visible, &t, &self.thumbs, &mut self.detail);
                return;
            }
            if installed_only || self.list {
                for item in visible {
                    crate::boxes::surface(&t).inner_margin(16).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            self.thumbs.tile(ui, item, 40.0, &t);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                ui.add(egui::Label::new(egui::RichText::new(&item.name).strong().color(t.ink_strong)).wrap());
                                if !item.summary.is_empty() {
                                    ui.add(egui::Label::new(egui::RichText::new(&item.summary).small().color(t.muted)).wrap());
                                }
                                ui.horizontal_wrapped(|ui| {
                                    parts::hosts(ui, item, 18.0);
                                    let rating = item.details.rating_average.map(|rating| format!("{rating:.1} / 5"));
                                    let facts: Vec<&str> = [item.details.version.as_deref(), rating.as_deref()].into_iter().flatten().collect();
                                    if !facts.is_empty() {
                                        ui.label(egui::RichText::new(facts.join(" · ")).small().color(t.muted));
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    let full = format!("{} · {}", tl!("View details"), item.name);
                                    if widgets::labelled_button(ui, tl!("View details"), &full, widgets::Kind::Secondary, 0.0).clicked() {
                                        self.detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
                                    }
                                    Self::project_link(ui, item);
                                });
                            });
                        });
                    });
                    ui.add_space(2.0);
                }
                return;
            }
            // The same gaps as the Apps grid.
            let gap = crate::catalog_layout::CatalogLayout::gap(ui.ctx().content_rect().width());
            ui.spacing_mut().item_spacing.x = gap;
            let cols = ((ui.available_width() + gap) / (536.0 + gap)).floor().clamp(1.0, 6.0) as usize;
            let browsing = filter.is_empty() && self.host.is_empty() && self.kind.is_empty() && self.category.is_empty() && self.publisher.is_none();
            // The curated layout (a lead, covers, shelves) is the catalog's own order. Another
            // order is one grid in that order, so nothing is drawn above a listing that sorts first.
            let curated = self.sort == sort::Order::Catalog;
            let spotlight = if cols > 1 && browsing && curated {
                // A rating counts once three people have reviewed, so one five-star review does not lead the page.
                visible.iter().copied().find(|item| item.details.featured).or_else(|| {
                    visible
                        .iter()
                        .copied()
                        .filter(|item| item.details.review_count >= 3)
                        .filter_map(|item| item.details.rating_average.map(|score| (item, score)))
                        .max_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(item, _)| item)
                })
            } else {
                None
            };
            if let Some(spotlight) = spotlight {
                // Top rated needs listings with enough reviews; with none, the featured panel takes the row.
                let rated = visible.iter().any(|item| item.details.rating_average.is_some() && item.details.review_count >= 3);
                if !rated {
                    Self::spotlight(ui, spotlight, &t, &self.thumbs, &mut self.detail);
                }
                ui.horizontal_top(|ui| {
                    if !rated {
                        return;
                    }
                    let width = ui.available_width() - gap;
                    ui.vertical(|ui| {
                        ui.set_width(width * (880.0 / 1340.0));
                        Self::spotlight(ui, spotlight, &t, &self.thumbs, &mut self.detail);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(width * (460.0 / 1340.0));
                        crate::boxes::surface(&t).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(250.0);
                            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                            let span = ui.max_rect().x_range();
                            let row_width = ui.available_width();
                            ui.allocate_ui_with_layout(egui::vec2(row_width, 46.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_min_height(46.0);
                                ui.add_space(22.0);
                                ui.label(egui::RichText::new(tl!("Top rated")).size(15.0).strong().color(t.ink_strong));
                            });
                            let mut ranked = visible.clone();
                            ranked.sort_by(|a, b| {
                                b.details.rating_average.unwrap_or_default().total_cmp(&a.details.rating_average.unwrap_or_default())
                            });
                            for (index, item) in ranked
                                .into_iter()
                                .filter(|item| item.details.rating_average.is_some() && item.details.review_count >= 3)
                                .take(4)
                                .enumerate()
                            {
                                let row =
                                    ui.allocate_ui_with_layout(egui::vec2(row_width, 51.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        ui.set_min_height(51.0);
                                        ui.spacing_mut().item_spacing.x = 12.0;
                                        ui.add_space(22.0);
                                        ui.label(egui::RichText::new(format!("{:02}", index + 1)).family(crate::theme::mono()).color(t.muted));
                                        self.thumbs.tile(ui, item, 24.0, &t);
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.add_space(22.0);
                                            ui.label(
                                                egui::RichText::new(format!("{:.1}", item.details.rating_average.unwrap_or_default()))
                                                    .family(crate::theme::mono())
                                                    .color(t.ink_strong),
                                            );
                                            parts::star(ui, &t);
                                            let kind = parts::kind_name(&item.details.kind);
                                            let facts: Vec<&str> = [kind.as_str(), item.details.downloads_label.as_deref().unwrap_or_default()]
                                                .into_iter()
                                                .filter(|s| !s.is_empty())
                                                .collect();
                                            ui.label(egui::RichText::new(facts.join(" · ")).color(t.muted));
                                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                ui.add(egui::Label::new(egui::RichText::new(&item.name).strong().color(t.ink_strong)).truncate());
                                            });
                                        });
                                    });
                                ui.painter().hline(span, row.response.rect.top(), t.hairline());
                            }
                        });
                    });
                });
            }
            // craft.ing's other featured listings show under their covers, as on its own cards.
            let covers = cols > 1 && browsing && curated;
            let apart = |item: &Listing| spotlight.is_some_and(|lead| std::ptr::eq(item, lead)) || (covers && item.cover_url().is_some());
            let covered: Vec<_> = visible
                .iter()
                .copied()
                .filter(|item| covers && item.cover_url().is_some() && !spotlight.is_some_and(|lead| std::ptr::eq(*item, lead)))
                .collect();
            if !covered.is_empty() {
                Self::featured_row(ui, &covered, &t, &self.thumbs, &mut self.detail);
            }
            if cols > 1 && browsing {
                Self::browse(ui, &page.items, &visible, &t, &mut self.kind, &mut self.host);
            }
            let (themes, projects): (Vec<_>, Vec<_>) = visible
                .into_iter()
                .filter(|item| !apart(item))
                .partition(|item| curated && matches!(item.details.kind.to_ascii_lowercase().as_str(), "theme" | "themes" | "preset" | "presets"));
            // One shelf alone is the whole page, so it shows every listing instead of one row.
            let single = themes.is_empty() || projects.is_empty();
            for ((heading, items), expanded) in
                [(tl!("New on craft.ing"), projects), (tl!("Themes and presets"), themes)].into_iter().zip(&mut self.expanded_shelves)
            {
                if items.is_empty() {
                    continue;
                }
                ui.add_space(22.0);
                ui.horizontal(|ui| {
                    if !curated {
                        return;
                    }
                    ui.label(egui::RichText::new(heading).size(16.0).strong().color(t.ink_strong));
                    if items.len() > cols && browsing && !single {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.link(if *expanded { tl!("Show less") } else { tl!("View all") }).clicked() {
                                *expanded = !*expanded;
                            }
                        });
                    }
                });
                ui.add_space(8.0);
                let count = if *expanded || !browsing || single { items.len() } else { items.len().min(cols) };
                for row in items[..count].chunks(cols) {
                    ui.columns(cols, |cells| {
                        for (cell, item) in cells.iter_mut().zip(row) {
                            Self::card(cell, item, 150.0, &t, &self.thumbs, &mut self.detail);
                        }
                    });
                    ui.add_space((crate::card_parts::CARD_ROW_GAP - ui.spacing().item_spacing.y).max(0.0));
                }
            }
        });
        if self.pending.is_some() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.spinner());
        }
        // A later page failed: the listings above stay, and Retry asks for that page again.
        let retry = self.failure.is_some() && crate::page_parts::error(ui, self.failure.as_deref());
        Self::detail_dialog(ui, &page.items, &self.thumbs, &mut self.detail);
        let next = page.next_offset.filter(|n| *n > self.offset);
        ui.horizontal(|ui| {
            if !self.earlier.is_empty() && widgets::button(ui, tl!("Previous"), widgets::Kind::Secondary, 0.0).clicked() {
                self.back();
            } else if let Some(next) = next
                && widgets::button(ui, tl!("Next"), widgets::Kind::Secondary, 0.0).clicked()
            {
                self.forward(next);
            } else if retry {
                self.retry();
            }
        });
    }
}

#[cfg(test)]
mod picture_tests;
#[cfg(test)]
mod tests;
