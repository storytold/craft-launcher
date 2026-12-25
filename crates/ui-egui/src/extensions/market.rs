//! The Discover storefront: what the Extensions page shows under its toolbar while nothing is
//! searched, filtered or sorted. From the top: the Top rated and New charts once listings have
//! ratings, the kinds of listing as tabs, one rail of cards per kind (per category inside one
//! kind), then the Craft app tiles (`browse`). The featured stage (`hero`) stands over the page's
//! toolbar, so the page draws it; `featured` chooses its listings.
//!
//! A rail's card is the house catalogue card under a cover: its columns come from
//! `CatalogLayout::columns`, its height from `card_parts::card_own_height` and the places of its
//! parts from `card_parts::CardGeometry`, as the Apps and Nightly cards' do. The View button's
//! Small, Medium and Large mean the same here as there.
//!
//! Everything here leads to something the toolbar and the Filters popover can also do: a tile or
//! a rail's View all sets a filter, and a card or a chart row opens the listing's details.
use crate::controls::Controls as _;
use std::collections::BTreeMap;

use artcraft_launcher_core::extensions::{CatalogPage, Listing};
use egui::Ui;

use super::browse::CachedAppTile;
use super::thumbs::Thumbs;
use super::{Extensions, parts};
use crate::card_parts::CARD_ROW_GAP;
use crate::i18n::fmt;
use crate::theme::Tokens;

/// The narrowest page that shows the storefront; a narrower one lists the cards in one column.
pub(super) const MIN_WIDTH: f32 = 900.0;
const CHART_ROWS: usize = 5;
const CHART_HEAD_H: f32 = 46.0;
const CHART_ROW_H: f32 = 51.0;

/// A stable reference to a listing held in a [`CatalogPage`] (`items` or `apart`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListingRef {
    Item(usize),
    Apart(usize),
}

impl ListingRef {
    pub(super) fn get(self, page: &CatalogPage) -> Option<&Listing> {
        match self {
            Self::Item(i) => page.items.get(i),
            Self::Apart(i) => page.apart.get(i),
        }
    }
}

/// One cached rail group on the storefront.
pub(super) struct StorefrontGroup {
    pub key: String,
    pub title: String,
    pub indices: Vec<usize>,
}

/// Cached storefront groupings, charts, and Craft app tiles for a given catalog revision and filter.
pub(super) struct StorefrontCache {
    pub lang: crate::i18n::Lang,
    pub top: Vec<usize>,
    pub by_kind: bool,
    pub loose: Vec<usize>,
    pub groups: Vec<StorefrontGroup>,
    pub app_tiles: Vec<CachedAppTile>,
}

impl StorefrontCache {
    pub(super) fn build(items: &[Listing], visible: &[usize], kind: &str, lang: crate::i18n::Lang) -> Self {
        let mut top = top_rated_indices(items, visible);
        top.truncate(CHART_ROWS);
        // The rails follow the kinds while there are several to choose from. Inside one kind (the
        // chosen one, or the only one the catalog has) they follow its categories.
        let mut first_kind: Option<&str> = None;
        let mut several = false;
        for &idx in visible {
            let Some(item_kind) = items.get(idx).map(|item| item.details.kind.as_str()).filter(|k| !k.is_empty()) else {
                continue;
            };
            match first_kind {
                None => first_kind = Some(item_kind),
                Some(first) if first != item_kind => {
                    several = true;
                    break;
                }
                _ => {}
            }
        }
        let by_kind = kind.is_empty() && several;
        let mut grouped: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for &idx in visible {
            let Some(item) = items.get(idx) else {
                continue;
            };
            let group = if by_kind { item.details.kind.as_str() } else { item.details.category.as_deref().unwrap_or_default() };
            grouped.entry(group).or_default().push(idx);
        }
        let loose = grouped.remove("").unwrap_or_default();
        // The group with the most listings leads; groups that tie keep their alphabetical order.
        let mut sorted: Vec<(&str, Vec<usize>)> = grouped.into_iter().collect();
        sorted.sort_by_key(|(_, listings)| std::cmp::Reverse(listings.len()));
        let groups = sorted
            .into_iter()
            .map(|(group, indices)| StorefrontGroup {
                title: if by_kind { parts::kind_plural(group) } else { parts::category_name(group) },
                key: group.to_owned(),
                indices,
            })
            .collect();
        let app_tiles = super::browse::build_tiles(items, visible);
        Self { lang, top, by_kind, loose, groups, app_tiles }
    }

    pub(super) fn retranslate(&mut self, lang: crate::i18n::Lang) {
        for group in &mut self.groups {
            group.title = if self.by_kind { parts::kind_plural(&group.key) } else { parts::category_name(&group.key) };
        }
        self.lang = lang;
    }
}

/// What the storefront may change: the page's filters and the open listing.
pub(super) struct Picks<'a> {
    pub kind: &'a mut String,
    pub host: &'a mut String,
    pub category: &'a mut String,
    pub detail: &'a mut Option<(String, String)>,
    /// The size of the rails' cards.
    pub size: crate::settings::IconSize,
}

/// Cached storefront inputs borrowed from `Extensions` for one frame.
pub(super) struct StorefrontData<'a> {
    pub items: &'a [Listing],
    pub visible: &'a [usize],
    pub departments: &'a [(String, String, usize)],
    pub cache: &'a StorefrontCache,
}

/// The listings with a rating that counts, the highest first. A rating counts once three people
/// have reviewed, so one five-star review does not lead the page.
fn top_rated_indices(items: &[Listing], visible: &[usize]) -> Vec<usize> {
    let mut top: Vec<usize> = visible
        .iter()
        .copied()
        .filter(|&i| items.get(i).is_some_and(|item| item.details.rating_average.is_some() && item.details.review_count >= 3))
        .collect();
    top.sort_by(|&a, &b| {
        let ra = items.get(a).and_then(|item| item.details.rating_average).unwrap_or_default();
        let rb = items.get(b).and_then(|item| item.details.rating_average).unwrap_or_default();
        rb.total_cmp(&ra)
    });
    top
}

/// The listings for the featured stage, of `kind` when one is chosen: the ones craft.ing
/// features, wherever they stand in its catalog, or without any the top rated one.
pub(super) fn featured_refs(page: &CatalogPage, kind: &str) -> Vec<ListingRef> {
    let matches_kind = |item: &Listing| kind.is_empty() || kind.eq_ignore_ascii_case(&item.details.kind);
    let all_refs = || {
        (0..page.items.len())
            .map(ListingRef::Item)
            .chain((0..page.apart.len()).map(ListingRef::Apart))
            .filter(|r| r.get(page).is_some_and(matches_kind))
    };
    let mut stage: Vec<ListingRef> = all_refs().filter(|r| r.get(page).is_some_and(|item| item.details.featured)).take(super::hero::MOST).collect();
    if stage.is_empty() {
        let mut best: Option<(ListingRef, f32)> = None;
        for r in all_refs() {
            if let Some(item) = r.get(page)
                && let Some(rating) = item.details.rating_average
                && item.details.review_count >= 3
                && best.is_none_or(|(_, best_rating)| rating.total_cmp(&best_rating).is_gt())
            {
                best = Some((r, rating));
            }
        }
        if let Some((r, _)) = best {
            stage.push(r);
        }
    }
    stage
}

fn open(detail: &mut Option<(String, String)>, item: &Listing) {
    *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
}

/// The storefront for `data.visible`, the listings of the chosen tab in the catalog's order.
pub(super) fn storefront(ui: &mut Ui, data: &StorefrontData<'_>, t: &Tokens, thumbs: &Thumbs, picks: Picks<'_>) {
    // The same gaps as the Apps grid.
    ui.spacing_mut().item_spacing.x = crate::catalog_layout::CatalogLayout::gap(ui.ctx().content_rect().width());
    if !data.cache.top.is_empty() {
        ui.columns(2, |columns| {
            if let [rated, fresh] = columns {
                chart(rated, (data.items, t, thumbs), tl!("Top rated"), &data.cache.top, picks.detail);
                chart(fresh, (data.items, t, thumbs), tl!("New on craft.ing"), &data.visible[..data.visible.len().min(CHART_ROWS)], picks.detail);
            }
        });
    }
    departments(ui, data.departments, data.items.len(), picks.kind);

    // As many cards to a row as the Apps grid has at this size.
    let layout = crate::catalog_layout::CatalogLayout::new(ui.ctx().content_rect().width(), picks.size);
    let (across, _) = layout.columns(ui.available_width());
    // Listings in no group have no rail of their own, so they all show under New. Without them
    // and without the chart, New is the catalog's first row.
    let fresh: &[usize] = if !data.cache.loose.is_empty() {
        &data.cache.loose
    } else if data.cache.top.is_empty() && data.cache.groups.len() > 1 {
        &data.visible[..data.visible.len().min(across)]
    } else {
        &[]
    };
    if !fresh.is_empty() {
        rail(ui, (data.items, t, thumbs), (tl!("New on craft.ing"), None), fresh, (&layout, picks.size), true, picks.detail);
    }
    // One rail alone is the whole page, so it shows every listing instead of one row.
    let whole = data.cache.groups.len() == 1 && fresh.is_empty();
    for group in &data.cache.groups {
        if rail(ui, (data.items, t, thumbs), (&group.title, Some(&group.key)), &group.indices, (&layout, picks.size), whole, picks.detail) {
            *(if data.cache.by_kind { &mut *picks.kind } else { &mut *picks.category }) = group.key.clone();
        }
    }
    Extensions::browse(ui, &data.cache.app_tiles, t, picks.host);
}

/// The kinds of listing as tabs, with how many the catalog has of each: All, then the kind with
/// the most listings first. Choosing one sets the same filter as the toolbar's type menu. With
/// fewer than two kinds there is nothing to choose, and nothing is drawn.
fn departments(ui: &mut Ui, departments: &[(String, String, usize)], total_items: usize, kind: &mut String) {
    if departments.len() < 2 {
        return;
    }
    let mut options = Vec::with_capacity(departments.len() + 1);
    options.push((0, crate::widgets::Cell { label: tl!("All"), tip: tl!("All types"), count: Some((total_items, None)) }));
    for (index, (_, label, count)) in departments.iter().enumerate() {
        options.push((index + 1, crate::widgets::Cell { label: label.as_str(), tip: label.as_str(), count: Some((*count, None)) }));
    }
    let mut chosen = departments.iter().position(|(name, _, _)| name.eq_ignore_ascii_case(kind)).map_or(0, |index| index + 1);
    ui.add_space(22.0);
    ui.horizontal(|ui| {
        if crate::bar::tabs(ui, &mut chosen, &options) {
            *kind = chosen.checked_sub(1).and_then(|index| departments.get(index)).map_or_else(String::new, |(name, _, _)| name.clone());
        }
    });
}

/// A ranked list in a box: `title`, then one row per listing with its place, picture, name and
/// either its rating or what it is. A row is a button that opens the listing's details.
fn chart(ui: &mut Ui, (items, t, thumbs): (&[Listing], &Tokens, &Thumbs), title: &str, listings: &[usize], detail: &mut Option<(String, String)>) {
    const INSET: f32 = 22.0;
    crate::boxes::surface(t).inner_margin(0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(CHART_HEAD_H + CHART_ROWS as f32 * CHART_ROW_H);
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let span = ui.max_rect().x_range();
        let row_width = ui.available_width();
        let across = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(egui::vec2(row_width, CHART_HEAD_H), across, |ui| {
            ui.set_min_height(CHART_HEAD_H);
            ui.add_space(INSET);
            ui.caption(egui::RichText::new(title).size(15.0).strong().color(t.ink_strong));
        });
        for (index, &item_idx) in listings.iter().enumerate() {
            let Some(item) = items.get(item_idx) else {
                continue;
            };
            // The row's fill is decided after its content is laid out, and drawn under it.
            let fill = ui.painter().add(egui::Shape::Noop);
            let row = ui.allocate_ui_with_layout(egui::vec2(row_width, CHART_ROW_H), across, |ui| {
                ui.set_min_height(CHART_ROW_H);
                ui.style_mut().interaction.selectable_labels = false;
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add_space(INSET);
                ui.caption(egui::RichText::new(format!("{:02}", index + 1)).family(crate::theme::mono()).color(t.muted));
                thumbs.tile(ui, item, 28.0, t);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(INSET);
                    if let Some(rating) = item.details.rating_average {
                        ui.caption(egui::RichText::new(format!("{rating:.1}")).family(crate::theme::mono()).color(t.ink_strong));
                        parts::star(ui, t);
                    }
                    ui.caption(egui::RichText::new(parts::kind_name(&item.details.kind)).color(t.muted));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(crate::controls::Caption::new(egui::RichText::new(&item.name).strong().color(t.ink_strong)).truncate());
                    });
                });
            });
            let rect = row.response.rect;
            let response = ui.interact(rect, ui.scope_id().with(("extension-chart", title, index)), egui::Sense::click());
            // The name the row shows comes first.
            let full = format!("{} · {}", item.name, tl!("View details"));
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &full));
            if response.hovered() {
                ui.painter().set(fill, egui::Shape::rect_filled(rect, 0.0, t.hover_on(t.surface)));
            }
            if response.has_focus() {
                ui.painter().rect_stroke(rect.shrink(1.0), 0.0, egui::Stroke::new(1.0, t.focus), egui::StrokeKind::Inside);
            }
            ui.painter().hline(span, rect.top(), t.hairline());
            if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                open(detail, item);
            }
        }
    });
}

/// A block's heading row: `title`, how many listings the block holds and, with `link`, that word
/// as a link at the right, named for the block. Returns whether the link was pressed. The rails
/// and the featured stage share it, so every block on the page is headed the same way.
pub(super) fn heading(ui: &mut Ui, t: &Tokens, title: &str, count: usize, link: Option<&str>) -> bool {
    let mut pressed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.caption(egui::RichText::new(title).size(15.0).strong().color(t.ink_strong));
        ui.caption(egui::RichText::new(count.to_string()).family(crate::theme::mono()).color(t.muted));
        if let Some(link) = link {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                pressed = ui.text_link(link).accessible_name(format!("{link} · {title}")).clicked();
            });
        }
    });
    pressed
}

/// A rail: `title` over cards, as many to a row as `layout` gives at `size`. It shows one row,
/// with View all at the right of the title when there are more listings, or every listing when
/// `whole`. Only the rows intersecting the viewport (plus one neighbour on each side for keyboard
/// focus) are laid out. Returns whether View all was pressed.
fn rail(
    ui: &mut Ui,
    (items, t, thumbs): (&[Listing], &Tokens, &Thumbs),
    (title, group): (&str, Option<&str>),
    listings: &[usize],
    (layout, size): (&crate::catalog_layout::CatalogLayout, crate::settings::IconSize),
    whole: bool,
    detail: &mut Option<(String, String)>,
) -> bool {
    let (across, width) = layout.columns(ui.available_width());
    // The room the Apps page leaves over a block and under its heading.
    ui.add_space(28.0);
    let heading_id = ui.make_persistent_id(("extension-rail-heading", group));
    let more = ui
        .scope_builder(egui::UiBuilder::new().scope_id(heading_id), |ui| {
            heading(ui, t, title, listings.len(), (!whole && listings.len() > across).then_some(tl!("View all")))
        })
        .inner;
    ui.add_space(12.0);
    let shown = if whole { listings.len() } else { listings.len().min(across) };
    let card_w = width.floor();
    let cover_h = (card_w / 1.6).round();
    let body_h = crate::card_parts::card_own_height(ui, size);
    let card_h = cover_h + body_h;
    let row_gap = CARD_ROW_GAP.max(ui.spacing().item_spacing.y);
    let pitch = card_h + row_gap;
    let row_count = shown.div_ceil(across);
    let total_h = if row_count == 0 { 0.0 } else { row_count as f32 * pitch - row_gap };
    let (area, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), total_h), egui::Sense::hover());
    let scope = ui.make_persistent_id(("extension-rail-focus", group));
    for focus in super::visible_rows(ui, scope, area.top(), pitch, row_count) {
        let row_idx = focus.index;
        let start = row_idx * across;
        let end = (start + across).min(shown);
        let row_rect = egui::Rect::from_min_size(egui::pos2(area.left(), area.top() + row_idx as f32 * pitch), egui::vec2(area.width(), card_h));
        let mut row_ui = ui.new_child(
            egui::UiBuilder::new()
                .scope_id(ui.make_persistent_id(("extension-rail-row", group, row_idx)))
                .max_rect(row_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Min)),
        );
        row_ui.spacing_mut().item_spacing.x = layout.gap;
        for &item_idx in &listings[start..end] {
            if let Some(item) = items.get(item_idx) {
                card(&mut row_ui, item, (card_w, layout.icon, size), focus, t, thumbs, detail);
            }
        }
    }
    ui.add_space((CARD_ROW_GAP - ui.spacing().item_spacing.y).max(0.0));
    more
}

/// A rail's card, `width` wide: the listing's cover at craft.ing's card proportions (its icon
/// stands in on the same surface while craft.ing names no cover), over the house catalogue card.
/// That part is as tall as an Apps card at `size` and laid out by the same `CardGeometry`: the
/// listing's picture `icon` wide, then its name with what it is at the right, one line of its
/// summary, its publisher with its rating at the right, and along the bottom what it works with
/// and, when craft.ing gives them, its downloads and size. The whole card is one button that
/// opens the listing's details.
fn card(
    ui: &mut Ui,
    item: &Listing,
    (width, icon, size): (f32, f32, crate::settings::IconSize),
    focus: super::RowFocus,
    t: &Tokens,
    thumbs: &Thumbs,
    detail: &mut Option<(String, String)>,
) {
    let cover_h = (width / 1.6).round();
    let body_h = crate::card_parts::card_own_height(ui, size);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, cover_h + body_h), egui::Sense::click());
    // The name the card shows comes first.
    let full = format!("{} · {}", item.name, tl!("View details"));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &full));
    let lit = crate::card_parts::hover(ui, rect, ("extension-rail-card", &item.namespace.handle, &item.path_slug));
    crate::card_parts::surface(ui, rect, lit, response.has_focus());
    // Inside the card's edge, so the hover and focus lines stay whole.
    let art = rect.with_max_y(rect.top() + cover_h).shrink(1.0);
    thumbs.cover(&mut ui.new_child(egui::UiBuilder::new().max_rect(art)), item, art, t);
    ui.painter().hline(art.x_range(), art.bottom(), t.hairline());
    // Over the corner of the cover, as on craft.ing's cards. It only reads; a press still reaches the card.
    let corner = egui::Rect::from_min_max(art.min + egui::Vec2::splat(8.0), art.max);
    parts::trust_badge(&mut ui.new_child(egui::UiBuilder::new().max_rect(corner).layout(egui::Layout::left_to_right(egui::Align::Min))), item, t);

    let geometry = crate::card_parts::CardGeometry::new(rect.with_min_y(art.bottom()), icon, false);
    // The text is not a control: a press anywhere on the card reaches the card.
    let part = |ui: &mut Ui, rect: egui::Rect, layout: egui::Layout| {
        let mut part = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
        part.style_mut().interaction.selectable_labels = false;
        part.spacing_mut().interact_size.y = 0.0;
        part
    };
    let across = egui::Layout::left_to_right(egui::Align::Center);
    let from_right = egui::Layout::right_to_left(egui::Align::Center);
    thumbs.tile(&mut part(ui, geometry.icon, across), item, geometry.icon.width(), t);
    let mut identity = part(ui, geometry.info, egui::Layout::top_down(egui::Align::Min));
    identity.spacing_mut().item_spacing.y = 8.0;
    // One line high: a bare `with_layout` would take all the height the text has.
    let title = egui::vec2(identity.available_width(), identity.text_style_height(&egui::TextStyle::Body).max(geometry.name_size() + 6.0));
    identity.allocate_ui_with_layout(title, from_right, |ui| {
        let eyebrow = parts::eyebrow(item);
        if !eyebrow.is_empty() {
            crate::widgets::hud_elided(ui, &eyebrow, t.muted, ui.available_width() * 0.5);
        }
        ui.with_layout(across, |ui| {
            let name = egui::RichText::new(&item.name).size(geometry.name_size()).strong().color(t.ink_strong);
            ui.add(crate::controls::Caption::new(name).truncate());
        });
    });
    crate::card_parts::blurb(&mut identity, &item.summary, t.muted, 1);
    let mut meta = part(ui, geometry.meta(identity.min_rect().bottom()), from_right);
    parts::rating_end(&mut meta, item, t);
    meta.with_layout(across, |ui| ui.add(crate::controls::Caption::new(crate::card_parts::byline(&item.namespace.display_name, t)).truncate()));
    let foot = geometry.actions(crate::card_parts::card_action_h(ui));
    ui.painter().hline(foot.x_range(), foot.top(), t.hairline());
    let mut foot = part(ui, foot, from_right);
    // One piece of text, as in the details dialog, so the dot has the same space on each side.
    if let (Some(count), Some(size)) = (&item.details.downloads_label, &item.details.size_label) {
        foot.label(egui::RichText::new(fmt(tl!("{count} downloads · {size}"), &[("count", count), ("size", size)])).size(12.0).color(t.muted));
    }
    foot.with_layout(across, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        parts::works(ui, item, t);
    });
    if focus.register(&response) {
        response.scroll_to_me(None);
    }
    if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        open(detail, item);
    }
}
