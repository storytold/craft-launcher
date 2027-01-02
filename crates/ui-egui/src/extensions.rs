//! Read-only project discovery. All platform-specific transport belongs to the backend.
use crate::controls::Controls as _;
use std::collections::{BTreeMap, BTreeSet, HashSet};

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
mod hero;
mod load;
mod market;
mod orbit;
mod parts;
mod sort;
mod thumbs;
mod turn;

/// Retain the keyboard row even when wheel scrolling takes it far outside the viewport.
/// egui drops focus when the widget disappears, so stable IDs alone are insufficient.
#[derive(Clone, Copy)]
struct RowFocus {
    scope: egui::Id,
    index: usize,
}

impl RowFocus {
    /// Tab can move focus before this pass lays out any rows. Record every rendered
    /// button so the next one can be found before its first gained-focus response.
    fn register(self, response: &egui::Response) -> bool {
        let focused = response.has_focus();
        response.ctx.data_mut(|data| {
            let was_focused = data.get_temp::<(Self, bool)>(response.id).is_some_and(|(_, held)| held);
            data.insert_temp(response.id, (self, focused));
            focused && !was_focused
        })
    }
}

/// Include neighbors of the viewport and focus so Tab can step into the next row. Keep
/// the nearest boundary row when the entire section is outside the viewport.
fn visible_rows(ui: &Ui, scope: egui::Id, top: f32, pitch: f32, count: usize) -> impl Iterator<Item = RowFocus> + use<> {
    let view = ui.clip_rect().y_range();
    let first = (((view.min - top) / pitch).floor().max(0.0) as usize).min(count);
    let last = (((view.max - top) / pitch).ceil().max(0.0) as usize).min(count);
    let viewport = first.saturating_sub(1)..(last + 1).min(count);
    let retained = ui
        .memory(|memory| memory.focused())
        .and_then(|id| ui.data(|data| data.get_temp::<(RowFocus, bool)>(id)))
        .filter(|(row, _)| row.scope == scope && row.index < count)
        .map_or(0..0, |(row, _)| row.index.saturating_sub(1)..(row.index + 2).min(count));
    // Visit both ranges in layout order, without constructing any intermediate rows.
    let above = retained.start..retained.end.min(viewport.start);
    let below = retained.start.max(viewport.end)..retained.end;
    above.chain(viewport).chain(below).map(move |index| RowFocus { scope, index })
}

/// Catalog-derived metadata cached by `catalog_revision` (and translated labels by `lang`).
#[derive(Default)]
struct CatalogCache {
    revision: Option<u64>,
    lang: Option<crate::i18n::Lang>,
    kinds: Vec<String>,
    hosts: Vec<String>,
    categories: Vec<String>,
    /// `(kind_key, plural_label, count)` sorted by descending count then alphabetically.
    departments: Vec<(String, String, usize)>,
}

/// Cached featured stage picks keyed by `(catalog_revision, kind)`.
#[derive(Default)]
struct FeaturedCache {
    revision: Option<u64>,
    kind: String,
    picks: Vec<market::ListingRef>,
}

/// Filter, tab, and sort state that determines `ViewCache::visible`.
#[derive(PartialEq, Eq)]
struct ViewKey {
    revision: u64,
    tab: Tab,
    publisher: Option<bool>,
    host: String,
    category: String,
    kind: String,
    filter: String,
    sort: sort::Order,
}

/// Cached filtered/sorted listing indices and optional storefront grouping for one [`ViewKey`].
#[derive(Default)]
struct ViewCache {
    key: Option<ViewKey>,
    visible: Vec<usize>,
    has_multiline_text: bool,
    storefront: Option<market::StorefrontCache>,
}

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
    /// Monotonically incremented whenever `page` or `installed` changes, so per-frame helpers skip
    /// rebuilding unchanged sets, groupings, and thumbnail requests.
    catalog_revision: u64,
    catalog_cache: CatalogCache,
    featured_cache: FeaturedCache,
    view_cache: ViewCache,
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
        self.bump_catalog();
    }

    pub(super) fn bump_catalog(&mut self) {
        self.catalog_revision = self.catalog_revision.wrapping_add(1);
    }

    pub(super) fn ensure_catalog_cache(&mut self) {
        let lang = crate::i18n::current();
        if self.catalog_cache.revision == Some(self.catalog_revision) {
            if self.catalog_cache.lang != Some(lang) {
                for (kind, label, _) in &mut self.catalog_cache.departments {
                    *label = parts::kind_plural(kind);
                }
                self.catalog_cache.lang = Some(lang);
            }
            return;
        }
        let mut kinds = BTreeSet::new();
        let mut hosts = BTreeSet::new();
        let mut categories = BTreeSet::new();
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        if let Some(Ok(page)) = &self.page {
            for item in &page.items {
                if !item.details.kind.is_empty() {
                    let k = item.details.kind.as_str();
                    kinds.insert(k);
                    *counts.entry(k).or_default() += 1;
                }
                for compat in &item.compatibility {
                    hosts.insert(compat.host.as_str());
                }
                if let Some(cat) = item.details.category.as_deref().filter(|s| !s.is_empty()) {
                    categories.insert(cat);
                }
            }
        }
        let mut dept: Vec<(&str, usize)> = counts.into_iter().collect();
        dept.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        self.catalog_cache = CatalogCache {
            revision: Some(self.catalog_revision),
            lang: Some(lang),
            kinds: kinds.into_iter().map(str::to_owned).collect(),
            hosts: hosts.into_iter().map(str::to_owned).collect(),
            categories: categories.into_iter().map(str::to_owned).collect(),
            departments: dept.into_iter().map(|(name, count)| (name.to_owned(), parts::kind_plural(name), count)).collect(),
        };
    }

    fn ensure_featured_cache(&mut self) {
        if self.featured_cache.revision == Some(self.catalog_revision) && self.featured_cache.kind == self.kind {
            return;
        }
        let picks = match &self.page {
            Some(Ok(page)) => market::featured_refs(page, &self.kind),
            _ => Vec::new(),
        };
        self.featured_cache = FeaturedCache { revision: Some(self.catalog_revision), kind: self.kind.clone(), picks };
    }

    fn compute_visible(&self, items: &[Listing]) -> Vec<usize> {
        let installed_only = self.tab == Tab::Installed;
        let installed: Option<HashSet<&str>> = installed_only.then(|| self.installed.iter().flatten().map(String::as_str).collect());
        let filter = self.filter.trim();
        let filter_lower = (!filter.is_empty()).then(|| filter.to_lowercase());
        let mut visible: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                (!installed_only || installed.as_ref().is_some_and(|ids| ids.contains(p.path_slug.as_str())))
                    && self.publisher.is_none_or(|official| official == p.details.official)
                    && (self.category.is_empty() || p.details.category.as_deref() == Some(self.category.as_str()))
                    && (self.host.is_empty() || p.compatibility.iter().any(|c| c.host.eq_ignore_ascii_case(&self.host)))
                    && (self.kind.is_empty() || self.kind.eq_ignore_ascii_case(&p.details.kind))
                    && filter_lower.as_deref().is_none_or(|needle| {
                        p.name.to_lowercase().contains(needle)
                            || p.namespace.display_name.to_lowercase().contains(needle)
                            || p.compatibility.iter().any(|c| c.host.to_lowercase().contains(needle))
                    })
            })
            .map(|(i, _)| i)
            .collect();
        sort::arrange_indices(&mut visible, items, self.sort);
        visible
    }

    fn ensure_view_cache(&mut self, need_storefront: bool) {
        let Some(Ok(page)) = &self.page else {
            self.view_cache = ViewCache::default();
            return;
        };
        let lang = crate::i18n::current();
        let valid = self.view_cache.key.as_ref().is_some_and(|key| {
            key.revision == self.catalog_revision
                && key.tab == self.tab
                && key.publisher == self.publisher
                && key.sort == self.sort
                && key.host == self.host
                && key.category == self.category
                && key.kind == self.kind
                && key.filter == self.filter
        });
        if !valid {
            let visible = self.compute_visible(&page.items);
            let has_multiline_text = visible.iter().any(|&i| {
                page.items.get(i).is_some_and(|item| {
                    item.name.contains('\n')
                        || item.namespace.display_name.contains('\n')
                        || item.compatibility.iter().any(|host| host.host.contains('\n'))
                })
            });
            self.view_cache = ViewCache {
                key: Some(ViewKey {
                    revision: self.catalog_revision,
                    tab: self.tab,
                    publisher: self.publisher,
                    host: self.host.clone(),
                    category: self.category.clone(),
                    kind: self.kind.clone(),
                    filter: self.filter.clone(),
                    sort: self.sort,
                }),
                visible,
                has_multiline_text,
                storefront: None,
            };
        }
        if need_storefront {
            match &mut self.view_cache.storefront {
                Some(storefront) if storefront.lang == lang => {}
                Some(storefront) => storefront.retranslate(lang),
                None => {
                    self.view_cache.storefront = Some(market::StorefrontCache::build(&page.items, &self.view_cache.visible, &self.kind, lang));
                }
            }
        }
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
        self.ensure_featured_cache();
        let Some(Ok(page)) = &self.page else {
            return;
        };
        if self.featured_cache.picks.is_empty() {
            return;
        }
        let picks: Vec<&Listing> = self.featured_cache.picks.iter().filter_map(|r| r.get(page)).collect();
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
                    self.ensure_catalog_cache();
                    let count = self.page.as_ref().and_then(|page| page.as_ref().ok()).and_then(|page| {
                        let count = if self.tab == Tab::Installed { self.installed.as_ref().map(Vec::len) } else { page.total };
                        count.map(|count| fmt(tl!("{count} extensions"), &[("count", &count.to_string())]))
                    });
                    // The dropdown leaves the count its room, so the count stays clear of the tabs.
                    let after = count.as_deref().map_or(0.0, |count| crate::bar::count_width(ui, count));
                    crate::bar::dropdown(
                        ui,
                        "extension-kind",
                        tl!("All types"),
                        tl!("All"),
                        &mut self.kind,
                        self.catalog_cache.kinds.iter().map(String::as_str),
                        after,
                    );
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
            ui.caption(
                egui::RichText::new(tl!("The launcher lists extensions from craft.ing. It does not install or track them yet.")).color(t.muted),
            );
            return;
        }
        self.load(ui.ctx(), backend);
        // Only the first page waits behind the loading state. Later pages add to the listings in
        // sight (a spinner under them says more is coming), so the page appears after one request.
        if self.first_page_pending() {
            crate::page_parts::loading(ui);
            return;
        }
        if !matches!(self.page, Some(Ok(_))) {
            if crate::page_parts::error(ui, self.load_error()) {
                self.retry();
            }
            return;
        }
        if let Some(Ok(page)) = &self.page {
            self.thumbs.sync(ui.ctx(), backend, self.catalog_revision, page.listings());
        }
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
                self.reset_filters();
            }
            ui.add_space(12.0);
        }
        let installed_only = self.tab == Tab::Installed;
        let (browsing, size) = (self.browsing(), self.card_size());
        let storefront_mode = !installed_only && !self.list && browsing && ui.available_width() >= market::MIN_WIDTH;
        self.ensure_view_cache(storefront_mode);
        if storefront_mode {
            self.ensure_catalog_cache();
        }
        let Some(Ok(page)) = &self.page else {
            return;
        };
        let visible = &self.view_cache.visible;
        // The Filters popover shows this count beside Done.
        ui.data_mut(|d| d.insert_temp(egui::Id::unique("extensions-matching"), visible.len()));
        ui.scope(|ui| {
            ui.set_width(ui.available_width());
            if visible.is_empty() {
                crate::page_parts::empty(ui, tl!("No matching extensions"));
                return;
            }
            if (installed_only || self.list) && ui.available_width() >= 900.0 {
                Self::listing_table(ui, &page.items, visible, &t, &self.thumbs, &mut self.detail);
                return;
            }
            if installed_only || self.list {
                for &item_idx in visible {
                    let Some(item) = page.items.get(item_idx) else {
                        continue;
                    };
                    crate::boxes::surface(&t).inner_margin(16).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            self.thumbs.tile(ui, item, 40.0, &t);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                ui.add(crate::controls::Caption::new(egui::RichText::new(&item.name).strong().color(t.ink_strong)).wrap());
                                if !item.summary.is_empty() {
                                    ui.add(crate::controls::Caption::new(egui::RichText::new(&item.summary).small().color(t.muted)).wrap());
                                }
                                ui.horizontal_wrapped(|ui| {
                                    parts::hosts(ui, item, 18.0);
                                    let rating = item.details.rating_average.map(|rating| format!("{rating:.1} / 5"));
                                    let facts: Vec<&str> = [item.details.version.as_deref(), rating.as_deref()].into_iter().flatten().collect();
                                    if !facts.is_empty() {
                                        ui.caption(egui::RichText::new(facts.join(" · ")).small().color(t.muted));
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
            if storefront_mode && let Some(storefront) = &self.view_cache.storefront {
                let picks =
                    market::Picks { kind: &mut self.kind, host: &mut self.host, category: &mut self.category, detail: &mut self.detail, size };
                let data = market::StorefrontData { items: &page.items, visible, departments: &self.catalog_cache.departments, cache: storefront };
                market::storefront(ui, &data, &t, &self.thumbs, picks);
                return;
            }
            // The same gaps as the Apps grid, and as many cards to a row as it has at this size.
            let layout = crate::catalog_layout::CatalogLayout::new(ui.ctx().content_rect().width(), size);
            ui.spacing_mut().item_spacing.x = layout.gap;
            let (cols, card_w) = layout.columns(ui.available_width());
            let inner_h = Self::card_inner_height(ui, layout.icon);
            if self.view_cache.has_multiline_text {
                for (index, row) in visible.chunks(cols).enumerate() {
                    let focus = RowFocus { scope: ui.make_persistent_id("extensions-grid-focus"), index };
                    ui.columns(cols, |cells| {
                        for (cell, &item_idx) in cells.iter_mut().zip(row) {
                            if let Some(item) = page.items.get(item_idx) {
                                Self::card(cell, item, (inner_h, layout.icon), focus, &t, &self.thumbs, &mut self.detail);
                            }
                        }
                    });
                    ui.add_space((crate::card_parts::CARD_ROW_GAP - ui.spacing().item_spacing.y).max(0.0));
                }
            } else {
                let card_h = inner_h + 40.0;
                let row_gap = crate::card_parts::CARD_ROW_GAP.max(ui.spacing().item_spacing.y);
                let pitch = card_h + row_gap;
                let row_count = visible.len().div_ceil(cols);
                let total_h = if row_count == 0 { 0.0 } else { row_count as f32 * pitch - row_gap };
                let (area, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), total_h), egui::Sense::hover());
                let scope = ui.make_persistent_id("extensions-grid-focus");
                for focus in visible_rows(ui, scope, area.top(), pitch, row_count) {
                    let row_idx = focus.index;
                    let start = row_idx * cols;
                    let end = (start + cols).min(visible.len());
                    let row_top = area.top() + row_idx as f32 * pitch;
                    for (col_idx, &item_idx) in visible[start..end].iter().enumerate() {
                        let Some(item) = page.items.get(item_idx) else {
                            continue;
                        };
                        let cell_rect = egui::Rect::from_min_size(
                            egui::pos2(area.left() + col_idx as f32 * (card_w + layout.gap), row_top),
                            egui::vec2(card_w, card_h),
                        );
                        let mut cell = ui.new_child(
                            egui::UiBuilder::new()
                                .scope_id(ui.make_persistent_id(("extension-grid-cell", row_idx, col_idx)))
                                .max_rect(cell_rect)
                                .layout(egui::Layout::top_down(egui::Align::Min)),
                        );
                        Self::card(&mut cell, item, (inner_h, layout.icon), focus, &t, &self.thumbs, &mut self.detail);
                    }
                }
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
