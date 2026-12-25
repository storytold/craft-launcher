//! The drawn pieces of the Extensions page: the Filters popover's rows, the list view's table and
//! the listing card. They only read a listing; the one action they offer is opening its project page.
use artcraft_launcher_core::extensions::Listing;
use egui::Ui;

use super::Extensions;
use super::thumbs::Thumbs;
use crate::i18n::fmt;
use crate::theme::Tokens;
use crate::widgets;

/// The icon that stands for a kind of extension.
pub(super) fn kind_glyph(kind: &str) -> &'static str {
    match kind.to_ascii_lowercase().as_str() {
        "theme" => "palette",
        "brushes" => "paintbrush",
        "plugin" => "puzzle",
        _ => "boxes",
    }
}

/// A kind as the catalog names it, with a capital first letter.
pub(super) fn kind_name(kind: &str) -> String {
    let mut name = kind.to_owned();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    name
}

/// The heading over the listings of one kind: "Plugins" for "plugin". A kind the launcher does
/// not know keeps the catalog's name.
pub(super) fn kind_plural(kind: &str) -> String {
    match kind.to_ascii_lowercase().as_str() {
        "app" | "apps" => tl!("Apps").to_owned(),
        "game" | "games" => tl!("Games").to_owned(),
        "plugin" | "plugins" => tl!("Plugins").to_owned(),
        "mod" | "mods" => tl!("Mods").to_owned(),
        "theme" | "themes" => tl!("Themes").to_owned(),
        _ => kind_name(kind),
    }
}

/// A category as a heading: "Developer tools" for the catalog's "developer-tools".
pub(super) fn category_name(category: &str) -> String {
    kind_name(&category.replace(['-', '_'], " "))
}

/// The id of the Craft app a listing stands for, if it is one. craft.ing marks the suite's own
/// listings official and gives them the kind "app"; a slug alone does not say so, since another
/// publisher's project can have the same one.
pub(super) fn craft_app(item: &Listing) -> Option<&str> {
    (item.details.official && item.details.kind.eq_ignore_ascii_case("app")).then_some(item.path_slug.as_str())
}

/// The most characters of a listing's name a dialog's header shows.
const TITLE_CHARS: usize = 80;

/// A listing's name for a dialog's header, which does not scroll: on one line, and cut short
/// with "…" past `TITLE_CHARS`. Publishers choose the name, and the catalog sets it no limit.
pub(super) fn title(item: &Listing) -> String {
    let line = item.name.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(TITLE_CHARS) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line,
    }
}

/// "photography · plugin": a listing's category and kind, for the small-caps line over its name.
pub(super) fn eyebrow(item: &Listing) -> String {
    let category = item.details.category.as_deref().unwrap_or_default().replace(['-', '_'], " ");
    let parts = [category.as_str(), item.details.kind.as_str()];
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// Who stands behind a listing, in words: "Official", "Partner" or "Community".
pub(super) fn trust_name(item: &Listing) -> &'static str {
    use artcraft_launcher_core::extensions::Trust;
    match item.trust() {
        Trust::Official => tl!("Official"),
        Trust::Partner => tl!("Partner"),
        Trust::Community => tl!("Community"),
    }
}

/// The badge of a listing craft.ing vouches for: "Official" for ArtCraft's own, "Partner"
/// for a publisher it checked. A community listing has none. The words carry the meaning; the
/// colour only sets the two apart.
pub(super) fn trust_badge(ui: &mut Ui, item: &Listing, t: &Tokens) {
    use artcraft_launcher_core::extensions::Trust;
    let color = match item.trust() {
        Trust::Official => t.accent_ink,
        Trust::Partner => t.good,
        Trust::Community => return,
    };
    widgets::badge(ui, trust_name(item), color);
}

/// A listing's platforms by the names the platform icons know, comma separated.
pub(super) fn platforms(item: &Listing) -> String {
    let named = item.details.platforms.iter().map(|platform| match platform.to_ascii_lowercase().as_str() {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        "freebsd" => "FreeBSD",
        "web" => "Web",
        _ => platform.as_str(),
    });
    named.collect::<Vec<_>>().join(", ")
}

/// What a listing runs with or on: the Craft apps it works with, or else its platforms.
pub(super) fn works(ui: &mut Ui, item: &Listing, t: &Tokens) {
    if !item.compatibility.is_empty() {
        ui.label(egui::RichText::new(tl!("Works with")).small().color(t.muted));
        hosts(ui, item, 22.0);
    } else if !item.details.platforms.is_empty() {
        crate::details::platform_icons(ui, &platforms(item), t);
    }
}

/// A listing's rating at the right end of a row that runs right to left: the average and the
/// number of reviews after a star, or that nobody has rated it yet.
pub(super) fn rating_end(ui: &mut Ui, item: &Listing, t: &Tokens) {
    if let Some(rating) = item.details.rating_average {
        ui.label(format!("{rating:.1} ({})", item.details.review_count));
        star(ui, t);
    } else {
        ui.label(egui::RichText::new(tl!("Not rated yet")).small().color(t.muted));
    }
}

/// The star beside a rating.
pub(super) fn star(ui: &mut Ui, t: &Tokens) {
    if let Some(star) = crate::icons::glyph("star-filled") {
        ui.add(egui::Image::new(star).fit_to_exact_size(egui::Vec2::splat(14.0)).tint(t.line_strong));
    }
}

/// The apps a listing works with: each Craft app as its icon, `size` wide and named for
/// assistive technology, and any other host as text.
pub(super) fn hosts(ui: &mut Ui, item: &Listing, size: f32) {
    for host in &item.compatibility {
        if let Some(app) = artcraft_launcher_core::SUITE.iter().find(|app| app.name.eq_ignore_ascii_case(&host.host))
            && let Some(icon) = crate::icons::app_image(ui.ctx(), app.id, true)
        {
            ui.add(icon.fit_to_exact_size(egui::Vec2::splat(size)).alt_text(&host.host)).on_hover_text(&host.host);
        } else {
            ui.small(&host.host);
        }
    }
}

/// One line over another in a table cell, placed in the row as one block: a bare `ui.vertical`
/// would start at the top of the row while the icon beside it sits in the middle. Returns the
/// lower line's response, if there is one.
fn stacked(ui: &mut Ui, over: egui::RichText, under: Option<egui::RichText>) -> Option<egui::Response> {
    const GAP: f32 = 2.0;
    let mut height = ui.text_style_height(&egui::TextStyle::Body);
    if under.is_some() {
        height += GAP + ui.text_style_height(&egui::TextStyle::Small);
    }
    let block = egui::vec2(ui.available_width(), height);
    ui.allocate_ui_with_layout(block, egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = GAP;
        ui.add(egui::Label::new(over).truncate());
        under.map(|under| ui.add(egui::Label::new(under).truncate()))
    })
    .inner
}

/// A child of `ui` confined to `rect`; `salt` keeps the ids of its widgets apart from other rows'.
fn table_cell<R>(
    ui: &mut Ui,
    rect: egui::Rect,
    layout: egui::Layout,
    salt: impl std::hash::Hash + std::fmt::Debug,
    clip: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let mut child = ui.new_child(egui::UiBuilder::new().scope_id(ui.make_persistent_id(salt)).max_rect(rect).layout(layout));
    if clip {
        child.set_clip_rect(ui.clip_rect().intersect(rect));
    }
    add(&mut child)
}

impl Extensions {
    /// What the Extensions page puts in the shared Filters popover (`crate::filter_panel`).
    pub(super) fn filters(&mut self, ui: &mut Ui) {
        use crate::filter_panel;

        if filter_panel::header(ui) {
            self.reset_filters();
        }
        self.ensure_catalog_cache();
        filter_panel::section(ui, |ui| {
            filter_panel::search(ui, tl!("Filter extensions"), &mut self.filter);
            ui.add_space(10.0);
            // shortcut: an app shows as the catalog names it ("photocraft"), upgrade to the app's
            // own name when the popover test in tests/ui.rs can change with it.
            filter_panel::choice(
                ui,
                tl!("Works with app"),
                tl!("All"),
                &mut self.host,
                self.catalog_cache.hosts.iter().map(|host| (host.clone(), host.clone())),
            );
            ui.add_space(10.0);
            filter_panel::label(ui, tl!("Publisher (craft.ing)"));
            ui.add_space(5.0);
            let publishers = [(None, tl!("All")), (Some(true), tl!("Official")), (Some(false), tl!("Community"))];
            filter_panel::segments(ui, &mut self.publisher, &publishers);
            // craft.ing sends a category for some listings only; with none there is nothing to pick.
            if !self.catalog_cache.categories.is_empty() {
                ui.add_space(10.0);
                let categories = self.catalog_cache.categories.iter().map(|category| (category.clone(), category.clone()));
                filter_panel::choice(ui, tl!("Category"), tl!("All categories"), &mut self.category, categories);
            }
            ui.add_space(10.0);
            crate::boxes::rule(ui);
            ui.add_space(9.0);
            filter_panel::label(ui, tl!("Sort by"));
            ui.add_space(5.0);
            use super::sort::Order;
            let orders = [(Order::Catalog, tl!("Catalog order")), (Order::Name, tl!("Name (A–Z)")), (Order::Rating, tl!("Rating"))];
            filter_panel::segments(ui, &mut self.sort, &orders);
        });
        // The page stores how many listings pass the filters when it draws them.
        let matching = ui.data(|d| d.get_temp::<usize>(egui::Id::unique("extensions-matching"))).unwrap_or_default();
        filter_panel::footer(ui, &fmt(tl!("{count} matching on craft.ing"), &[("count", &matching.to_string())]));
    }

    /// The list view: one row per listing in the frame, heading row and dividers every table
    /// shares, at the Apps table's row height and column proportions. Only the rows whose
    /// vertical span intersects the viewport (plus one neighbour on each side for keyboard
    /// navigation) are laid out each frame.
    pub(super) fn listing_table(
        ui: &mut Ui,
        items: &[Listing],
        listings: &[usize],
        t: &Tokens,
        thumbs: &Thumbs,
        detail: &mut Option<(String, String)>,
    ) {
        use egui::{Align, Layout, Rangef, Rect, vec2};

        use crate::table::{HEADER_H, ROW_H, SIDE};

        const COL_GAP: f32 = 8.0;
        let side = f32::from(SIDE);
        let stacked_h = ui.text_style_height(&egui::TextStyle::Body) + 2.0 + ui.text_style_height(&egui::TextStyle::Small) + 8.0;
        let row_h = crate::density::row_h(ui, ROW_H).max(crate::density::table_control_h(ui) + 8.0).max(stacked_h);
        crate::table::frame(ui, SIDE, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let inner = ui.available_width();
            let (head, _) = ui.allocate_exact_size(vec2(inner, HEADER_H), egui::Sense::hover());
            let left = head.left();
            let right = head.right();
            let edges = Rangef::new(left - side, right + side);
            crate::table::header_band(ui, Rect::from_x_y_ranges(edges, head.y_range()));
            // Whole points, so no column edge falls between pixels (the button's width follows its text).
            let publisher_w = (inner * (252.0 / 1320.0)).max(140.0).round();
            let hosts_w = (inner * (174.0 / 1320.0)).max(118.0).round();
            let version_w = (inner * (174.0 / 1320.0)).max(118.0).round();
            let action_w = widgets::button_width(ui, tl!("View details"), 76.0).ceil();
            let col_action = Rangef::new((right - action_w).max(left), right);
            let col_version = Rangef::new((col_action.min - COL_GAP - version_w).max(left), (col_action.min - COL_GAP).max(left));
            let col_hosts = Rangef::new((col_version.min - COL_GAP - hosts_w).max(left), (col_version.min - COL_GAP).max(left));
            let col_publisher = Rangef::new((col_hosts.min - COL_GAP - publisher_w).max(left), (col_hosts.min - COL_GAP).max(left));
            let col_name = Rangef::new(left, (col_publisher.min - COL_GAP).max(left));

            let across = Layout::left_to_right(Align::Center);
            let from_right = Layout::right_to_left(Align::Center);
            for (range, label) in
                [(col_name, tl!("Extensions")), (col_publisher, tl!("Publisher")), (col_hosts, tl!("Works with")), (col_version, tl!("Version"))]
            {
                table_cell(ui, Rect::from_x_y_ranges(range, head.y_range()), across, ("extension-list-head", label), true, |ui| {
                    crate::table::heading(ui, label);
                });
            }
            table_cell(ui, Rect::from_x_y_ranges(col_action, head.y_range()), from_right, ("extension-list-head", tl!("Actions")), false, |ui| {
                crate::table::heading(ui, tl!("Actions"));
            });

            let total_h = listings.len() as f32 * row_h;
            let (body_rect, _) = ui.allocate_exact_size(vec2(inner, total_h), egui::Sense::hover());
            let scope = ui.make_persistent_id("extensions-table-focus");
            let visible = super::visible_rows(ui, scope, body_rect.top(), row_h, listings.len());
            let control_h = crate::density::table_control_h(ui);
            for focus in visible {
                let row_idx = focus.index;
                let Some(item) = listings.get(row_idx).and_then(|&i| items.get(i)) else {
                    continue;
                };
                let row_top = body_rect.top() + row_idx as f32 * row_h;
                let row_y = Rangef::new(row_top, row_top + row_h);
                if row_idx > 0 {
                    crate::table::rule(ui, edges, row_top);
                }
                let row_salt = (&item.namespace.handle, &item.path_slug, row_idx);
                table_cell(ui, Rect::from_x_y_ranges(col_name, row_y), across, ("extension-list-name", row_salt), true, |ui| {
                    thumbs.tile(ui, item, 32.0, t);
                    ui.add_space(12.0);
                    let name = egui::RichText::new(&item.name).strong().color(t.ink_strong);
                    let summary = (!item.summary.is_empty()).then(|| egui::RichText::new(&item.summary).small().color(t.muted));
                    if let Some(under) = stacked(ui, name, summary) {
                        under.on_hover_text(&item.summary);
                    }
                });
                table_cell(ui, Rect::from_x_y_ranges(col_publisher, row_y), across, ("extension-list-publisher", row_salt), true, |ui| {
                    ui.add(egui::Label::new(fmt(tl!("by {name}"), &[("name", &item.namespace.display_name)])).truncate());
                });
                table_cell(ui, Rect::from_x_y_ranges(col_hosts, row_y), across, ("extension-list-hosts", row_salt), true, |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    hosts(ui, item, 22.0);
                });
                table_cell(ui, Rect::from_x_y_ranges(col_version, row_y), across, ("extension-list-version", row_salt), true, |ui| {
                    let rating = item.details.rating_average.map(|rating| format!("{rating:.1} / 5"));
                    let facts: Vec<&str> = [item.details.size_label.as_deref(), rating.as_deref()].into_iter().flatten().collect();
                    let facts = (!facts.is_empty()).then(|| egui::RichText::new(facts.join(" · ")).small().color(t.muted));
                    match (&item.details.version, facts) {
                        (Some(version), facts) => {
                            stacked(ui, egui::RichText::new(version), facts);
                        }
                        (None, Some(facts)) => {
                            ui.label(facts);
                        }
                        (None, None) => {}
                    }
                });
                table_cell(ui, Rect::from_x_y_ranges(col_action, row_y), across, ("extension-list-action", row_salt), false, |ui| {
                    let full = format!("{} · {}", tl!("View details"), item.name);
                    let size = vec2(action_w, control_h);
                    let response = widgets::sized_button(ui, tl!("View details"), &full, widgets::Kind::TableAction, size);
                    if response.gained_focus() {
                        focus.remember(&response);
                        ui.scroll_to_rect(Rect::from_x_y_ranges(edges, row_y), None);
                    }
                    if response.clicked() {
                        *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
                    }
                });
            }
        });
    }

    /// The uniform inner height of a grid [`Self::card`] whose name fits on one line.
    pub(super) fn card_inner_height(ui: &Ui, icon: f32) -> f32 {
        let (hud_family, _) = crate::card_type::label(ui);
        let body_family = crate::card_type::body(ui);
        let (hud_h, name_h, blurb_h) = ui.fonts_mut(|f| {
            (
                f.row_height(&egui::FontId::new(crate::theme::HUD_SIZE, hud_family)),
                f.row_height(&egui::FontId::new(17.0, egui::FontFamily::Proportional)),
                f.row_height(&egui::FontId::new(13.0, body_family)),
            )
        });
        let meta_h = ui.text_style_height(&egui::TextStyle::Body).max(widgets::BADGE_H).max(ui.spacing().interact_size.y);
        let top_h = icon.max(hud_h + 4.0 + name_h + 4.0 + meta_h);
        let summary_h = 36.0_f32.max(2.0 * blurb_h);
        let action_h = crate::density::control_h(ui).max(ui.spacing().interact_size.y);
        // Top row, summary box (at least 36 px), 1 px rule, action row, 32 px explicit spaces,
        // and 3 vertical item spacings between the four blocks.
        let content = top_h + summary_h + 1.0 + action_h + 32.0 + 3.0 * ui.spacing().item_spacing.y;
        150.0_f32.max(content.ceil())
    }

    /// A listing as a card at least `height` tall: what it is and who made it beside its picture
    /// (`icon` wide), its summary in two lines, then what it works with and the two things a card
    /// can do (show the listing's details, open its project page).
    pub(super) fn card(
        ui: &mut Ui,
        item: &Listing,
        (height, icon): (f32, f32),
        focus: super::RowFocus,
        t: &Tokens,
        thumbs: &Thumbs,
        detail: &mut Option<(String, String)>,
    ) {
        /// Two lines of the summary, kept even when it is shorter, so a row's cards end level.
        const SUMMARY_H: f32 = 36.0;
        let salt = ("extension-card", &item.namespace.handle, &item.path_slug);
        crate::card_parts::framed(ui, salt, egui::Margin::same(20), |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(height);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                thumbs.tile(ui, item, icon, t);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
                    let eyebrow = eyebrow(item);
                    if !eyebrow.is_empty() {
                        widgets::hud_elided(ui, &eyebrow, t.muted, ui.available_width());
                    }
                    ui.add(egui::Label::new(egui::RichText::new(&item.name).size(17.0).strong().color(t.ink_strong)).truncate());
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            rating_end(ui, item, t);
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                trust_badge(ui, item, t);
                                ui.add(egui::Label::new(crate::card_parts::byline(&item.namespace.display_name, t)).truncate());
                            });
                        });
                    });
                });
            });
            ui.add_space(12.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), SUMMARY_H), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_height(SUMMARY_H);
                crate::card_parts::blurb(ui, &item.summary, t.muted, 2);
            });
            ui.add_space(10.0);
            crate::boxes::rule(ui);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let full = format!("{} · {}", tl!("View details"), item.name);
                    let details_btn = widgets::labelled_button(ui, tl!("View details"), &full, widgets::Kind::Secondary, 0.0);
                    if details_btn.gained_focus() {
                        focus.remember(&details_btn);
                        details_btn.scroll_to_me(None);
                    }
                    if details_btn.clicked() {
                        *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
                    }
                    if let Some(url) = item.project_page() {
                        let link_btn =
                            widgets::labelled_button(ui, "craft.ing ↗", &format!("craft.ing ↗ · {}", item.name), widgets::Kind::Secondary, 0.0);
                        if link_btn.gained_focus() {
                            focus.remember(&link_btn);
                            link_btn.scroll_to_me(None);
                        }
                        if link_btn.clicked() {
                            widgets::open_external_link(ui.ctx(), &url);
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        works(ui, item, t);
                    });
                });
            });
        });
    }
    pub(super) fn project_link(ui: &mut Ui, item: &artcraft_launcher_core::extensions::Listing) {
        if let Some(url) = item.project_page()
            && ui.link("craft.ing ↗").accessible_name(format!("craft.ing ↗ · {}", item.name)).clicked()
        {
            widgets::open_external_link(ui.ctx(), &url);
        }
    }
}
