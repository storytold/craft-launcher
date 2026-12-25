//! Read-only project discovery. All platform-specific transport belongs to the backend.
use artcraft_launcher_core::extensions::{CatalogPage, CatalogReply, MARKETPLACE};
use artcraft_launcher_core::protocol::Backend;
use egui::Ui;

use crate::i18n::fmt;
use crate::theme::Tokens;
use crate::widgets;

mod browse;
mod decode;
mod detail;
mod featured;
mod hero;
mod load;
mod market;
mod orbit;
mod parts;
mod sort;
mod thumbs;
mod turn;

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
    /// The size of the storefront's cards: the View button's Small, Medium and Large, as on Apps.
    /// Small until the View button chooses one (`card_size`).
    // shortcut: the size lasts until the launcher closes, as `list` does. Upgrade to a saved
    // setting when the Extensions view is saved (the toolbar has no access to `Settings` yet).
    size: Option<crate::settings::IconSize>,
    kind: String,
    sort: sort::Order,
    /// Which of the featured listings leads the storefront's stage, and where its arc is.
    stage: turn::Stage,
    /// The featured stage is put away (Hide in its heading row). The shell keeps the choice
    /// in `Settings::hide_featured_extensions`.
    pub(crate) featured_hidden: bool,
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
    /// The `limit` best matches for `query` on the loaded catalogue page, as (name, summary).
    pub fn search(&self, query: &str, limit: usize) -> Vec<(String, String)> {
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
        hits.into_iter().take(limit).map(|(_, name, summary)| (name, summary)).collect()
    }

    /// The first catalogue page is still on its way: there is nothing to list or search yet.
    pub(crate) fn first_page_pending(&self) -> bool {
        self.pending.is_some() && self.page.is_none()
    }

    /// Why there is no catalogue to list or search, when the first page could not be read.
    pub(crate) fn load_error(&self) -> Option<&str> {
        self.page.as_ref()?.as_ref().err().map(String::as_str)
    }

    /// A listing's details dialog is open (or asked for, until the page draws it).
    pub(crate) fn detail_open(&self) -> bool {
        self.detail.is_some()
    }

    /// Test-only: programmatically open an extension's detail dialog.
    #[cfg(test)]
    pub(crate) fn set_detail_open(&mut self, handle: String, slug: String) {
        self.detail = Some((handle, slug));
    }

    pub fn fixture(&mut self, catalog: CatalogPage, installed: Vec<String>) {
        self.page = Some(Ok(catalog));
        self.installed = Some(installed);
    }

    /// Drops textures and timers tied to a destroyed `egui::Context` when moving to a new window.
    pub(crate) fn attach(&mut self) {
        self.thumbs.detach_context();
        self.stage.started = false;
        self.stage.turned = 0.0;
        self.stage.held = None;
        self.stage.attended = false;
    }

    #[cfg(test)]
    pub(crate) fn seed_context_state_for_test(&mut self, ctx: &egui::Context) {
        self.thumbs.seed_context_state_for_test(ctx);
        self.stage.started = true;
        self.stage.turned = 42.0;
    }

    #[cfg(test)]
    pub(crate) fn has_context_state_for_test(&self) -> bool {
        self.thumbs.has_context_state_for_test() || self.stage.started || self.stage.turned > 0.0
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

    /// The size of the storefront's cards. The page starts with Small ones, so a row shows the
    /// most listings.
    fn card_size(&self) -> crate::settings::IconSize {
        self.size.unwrap_or(crate::settings::IconSize::Small)
    }

    /// Whether the page is the storefront: Discover as cards, with nothing searched, filtered or
    /// sorted. A chosen type keeps the storefront, of that type.
    fn browsing(&self) -> bool {
        self.tab == Tab::Discover
            && !self.list
            && self.filter.trim().is_empty()
            && self.host.is_empty()
            && self.category.is_empty()
            && self.publisher.is_none()
            && self.sort == sort::Order::Catalog
    }

    /// The featured block, over the toolbar, while the page is the storefront and wide enough for
    /// it: a heading row as the rails have, with Hide or Show at its right, then the stage unless
    /// it is put away. The row stays when the stage is hidden, so the control never moves.
    fn featured(&mut self, ui: &mut Ui) {
        if cfg!(target_arch = "wasm32") || !self.browsing() || ui.available_width() < market::MIN_WIDTH {
            return;
        }
        let Some(Ok(page)) = &self.page else {
            return;
        };
        let picks = market::featured(page, &self.kind);
        if picks.is_empty() {
            return;
        }
        let t = Tokens::get(ui.ctx());
        let word = if self.featured_hidden { tl!("Show") } else { tl!("Hide") };
        if market::heading(ui, &t, tl!("Featured"), picks.len().min(hero::MOST), Some(word)) {
            self.featured_hidden = !self.featured_hidden;
        }
        // The room a rail leaves under its heading.
        ui.add_space(12.0);
        if !self.featured_hidden {
            hero::stage(ui, &picks, &t, &self.thumbs, &mut self.stage, &mut self.detail);
            ui.add_space(18.0);
        }
    }

    /// The featured stage, then the tabs and the catalog controls: the page's toolbar in the
    /// shared scrolling shell.
    pub fn toolbar(&mut self, ui: &mut Ui) {
        self.featured(ui);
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
            // A tab the launcher does not track shows only its notice (`body`): the catalog's
            // controls and count would change nothing on it.
            if !cfg!(target_arch = "wasm32") && !self.untracked() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // One click moves to the next view, in the order the Apps page uses.
                    use crate::settings::{IconSize, ViewMode, next_view};
                    let view = |list: bool| if list { ViewMode::Table } else { ViewMode::Grid };
                    let named = |view: ViewMode, size: IconSize| match (view, size) {
                        (ViewMode::Table, _) => ("list", tl!("List")),
                        (_, IconSize::Small) => ("grid-3x3", tl!("Small")),
                        (_, IconSize::Medium) => ("layout-grid", tl!("Medium")),
                        (_, IconSize::Large) => ("square", tl!("Large")),
                    };
                    let (glyph, current) = named(view(self.list), self.card_size());
                    let (next_view, next_size) = next_view(view(self.list), self.card_size());
                    if crate::bar::view_button(ui, glyph, current, named(next_view, next_size).1).clicked() {
                        self.list = next_view == ViewMode::Table;
                        self.size = Some(next_size);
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
                    let count = self.page.as_ref().and_then(|page| page.as_ref().ok()).and_then(|page| {
                        let count = if self.tab == Tab::Installed { self.installed.as_ref().map(Vec::len) } else { page.total };
                        count.map(|count| fmt(tl!("{count} extensions"), &[("count", &count.to_string())]))
                    });
                    // The dropdown leaves the count its room, so the count stays clear of the tabs.
                    let after = count.as_deref().map_or(0.0, |count| crate::bar::count_width(ui, count));
                    crate::bar::dropdown(ui, "extension-kind", tl!("All types"), tl!("All"), &mut self.kind, kinds.iter().map(String::as_str), after);
                    if let Some(count) = &count {
                        crate::bar::count(ui, count);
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
        if self.first_page_pending() {
            crate::page_parts::loading(ui);
            return;
        }
        let Some(Ok(page)) = &self.page else {
            if crate::page_parts::error(ui, self.load_error()) {
                self.retry();
            }
            return;
        };
        self.thumbs.sync(ui.ctx(), backend, page.listings());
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
        let (browsing, size) = (self.browsing(), self.card_size());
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
            // Nothing searched, filtered or sorted: the storefront, of every kind or of the chosen
            // one. Otherwise, and on a page too narrow for it, the listings asked for, as cards.
            if browsing && ui.available_width() >= market::MIN_WIDTH {
                let picks =
                    market::Picks { kind: &mut self.kind, host: &mut self.host, category: &mut self.category, detail: &mut self.detail, size };
                market::storefront(ui, &page.items, &visible, &t, &self.thumbs, picks);
                return;
            }
            // The same gaps as the Apps grid, and as many cards to a row as it has at this size.
            let layout = crate::catalog_layout::CatalogLayout::new(ui.ctx().content_rect().width(), size);
            ui.spacing_mut().item_spacing.x = layout.gap;
            let (cols, _) = layout.columns(ui.available_width());
            for row in visible.chunks(cols) {
                ui.columns(cols, |cells| {
                    for (cell, item) in cells.iter_mut().zip(row) {
                        Self::card(cell, item, (150.0, layout.icon), &t, &self.thumbs, &mut self.detail);
                    }
                });
                ui.add_space((crate::card_parts::CARD_ROW_GAP - ui.spacing().item_spacing.y).max(0.0));
            }
        });
        if self.pending.is_some() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| crate::widgets::busy_spinner(ui, None, None));
        }
        // A later page failed: the listings above stay, and Retry asks for that page again.
        let retry = self.failure.is_some() && crate::page_parts::error(ui, self.failure.as_deref());
        Self::detail_dialog(ui, page, &self.thumbs, &mut self.detail);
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
