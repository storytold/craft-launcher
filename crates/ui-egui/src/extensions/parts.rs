//! The drawn pieces of the Extensions page: the list view's table, the featured panel and the
//! listing card. They only read a listing; the one action they offer is opening its project page.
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

/// "photography · plugin": a listing's category and kind, for the small-caps line over its name.
pub(super) fn eyebrow(item: &Listing) -> String {
    let parts = [item.details.category.as_deref().unwrap_or_default(), item.details.kind.as_str()];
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
fn works(ui: &mut Ui, item: &Listing, t: &Tokens) {
    if !item.compatibility.is_empty() {
        ui.label(egui::RichText::new(tl!("Works with")).small().color(t.muted));
        hosts(ui, item, 22.0);
    } else if !item.details.platforms.is_empty() {
        crate::details::platform_icons(ui, &platforms(item), t);
    }
}

/// A listing's rating at the right end of a row that runs right to left: the average and the
/// number of reviews after a star, or that nobody has rated it yet.
fn rating_end(ui: &mut Ui, item: &Listing, t: &Tokens) {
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

impl Extensions {
    /// What the Extensions page puts in the shared Filters popover (`crate::filter_panel`).
    pub(super) fn filters(&mut self, ui: &mut Ui) {
        use crate::filter_panel;

        if filter_panel::header(ui) {
            self.reset_filters();
        }
        let items = self.page.as_ref().and_then(|page| page.as_ref().ok()).map_or(&[][..], |page| page.items.as_slice());
        let hosts: std::collections::BTreeSet<_> = items.iter().flat_map(|item| item.compatibility.iter().map(|c| c.host.clone())).collect();
        let categories: std::collections::BTreeSet<_> =
            items.iter().filter_map(|item| item.details.category.clone()).filter(|s| !s.is_empty()).collect();
        filter_panel::section(ui, |ui| {
            filter_panel::search(ui, tl!("Filter extensions"), &mut self.filter);
            ui.add_space(10.0);
            // shortcut: an app shows as the catalog names it ("photocraft"), upgrade to the app's
            // own name when the popover test in tests/ui.rs can change with it.
            filter_panel::choice(ui, tl!("Works with app"), tl!("All"), &mut self.host, hosts.into_iter().map(|host| (host.clone(), host)));
            ui.add_space(10.0);
            filter_panel::label(ui, tl!("Publisher (craft.ing)"));
            ui.add_space(5.0);
            let publishers = [(None, tl!("All")), (Some(true), tl!("Official")), (Some(false), tl!("Community"))];
            filter_panel::segments(ui, &mut self.publisher, &publishers);
            // craft.ing sends a category for some listings only; with none there is nothing to pick.
            if !categories.is_empty() {
                ui.add_space(10.0);
                let categories = categories.into_iter().map(|category| (category.clone(), category));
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
    /// shares, at the Apps table's row height and column proportions.
    pub(super) fn listing_table(ui: &mut Ui, listings: &[&Listing], t: &Tokens, thumbs: &Thumbs, detail: &mut Option<(String, String)>) {
        use egui_extras::{Column, TableBuilder};

        use crate::table::{HEADER_H, ROW_H, SIDE};

        let side = f32::from(SIDE);
        let row_h = crate::density::row_h(ui, ROW_H);
        crate::table::frame(ui, SIDE, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let left = ui.cursor().left();
            let top = ui.cursor().top();
            let inner = ui.available_width();
            let edges = egui::Rangef::new(left - side, left + inner + side);
            crate::table::header_band(ui, egui::Rect::from_x_y_ranges(edges, top..=top + HEADER_H));
            // Whole points, so no column edge falls between pixels (the button's width follows its text).
            let publisher_w = (inner * (252.0 / 1320.0)).max(140.0).round();
            let hosts_w = (inner * (174.0 / 1320.0)).max(118.0).round();
            let version_w = (inner * (174.0 / 1320.0)).max(118.0).round();
            let action_w = widgets::button_width(ui, tl!("View details"), 76.0).ceil();
            // Where each row starts. A cell that is not clipped can make its row taller than
            // `row_h`, so the dividers go where the rows are, not at steps of `row_h`.
            let mut row_tops = Vec::with_capacity(listings.len());
            TableBuilder::new(ui)
                .vscroll(false)
                .striped(false)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::remainder().at_least(180.0).clip(true))
                .column(Column::exact(publisher_w).clip(true))
                .column(Column::exact(hosts_w).clip(true))
                .column(Column::exact(version_w).clip(true))
                .column(Column::exact(action_w))
                .header(HEADER_H, |mut row| {
                    for label in [tl!("Extensions"), tl!("Publisher"), tl!("Works with"), tl!("Version")] {
                        row.col(|ui| {
                            crate::table::heading(ui, label);
                        });
                    }
                    row.col(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| crate::table::heading(ui, tl!("Actions")));
                    });
                })
                .body(|mut body| {
                    for item in listings {
                        body.row(row_h, |mut row| {
                            row.col(|ui| {
                                row_tops.push(ui.max_rect().top());
                                thumbs.tile(ui, item, 32.0, t);
                                ui.add_space(12.0);
                                let name = egui::RichText::new(&item.name).strong().color(t.ink_strong);
                                let summary = (!item.summary.is_empty()).then(|| egui::RichText::new(&item.summary).small().color(t.muted));
                                if let Some(under) = stacked(ui, name, summary) {
                                    under.on_hover_text(&item.summary);
                                }
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(fmt(tl!("by {name}"), &[("name", &item.namespace.display_name)])).truncate());
                            });
                            row.col(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                hosts(ui, item, 22.0);
                            });
                            row.col(|ui| {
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
                            row.col(|ui| {
                                let full = format!("{} · {}", tl!("View details"), item.name);
                                let size = egui::vec2(action_w, crate::density::table_control_h(ui));
                                if widgets::sized_button(ui, tl!("View details"), &full, widgets::Kind::TableAction, size).clicked() {
                                    *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
                                }
                            });
                        });
                    }
                });
            // Drawn in the table's parent so the first cell cannot clip the rules.
            for row_top in row_tops.into_iter().skip(1) {
                crate::table::rule(ui, edges, row_top);
            }
        });
    }

    pub(super) fn spotlight(ui: &mut Ui, item: &Listing, t: &Tokens, thumbs: &Thumbs, detail: &mut Option<(String, String)>) {
        const ART_H: f32 = 206.0;
        let frame = crate::boxes::surface(t).inner_margin(egui::Margin::symmetric(28, 22)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(ART_H);
            // The cover leads, at craft.ing's card proportions, with the text beside it, when there is room.
            let art = egui::vec2((ART_H * 1.6).round(), ART_H);
            let with_cover = item.cover_url().is_some() && ui.available_width() >= art.x + 24.0 + 320.0;
            let text_width = if with_cover { ui.available_width() - art.x - 24.0 } else { ui.available_width() };
            ui.horizontal_top(|ui| {
                // The widths below add up to the row, so nothing may be added between the parts.
                ui.spacing_mut().item_spacing.x = 0.0;
                if with_cover {
                    let (rect, _) = ui.allocate_exact_size(art, egui::Sense::hover());
                    thumbs.cover(ui, item, rect, t);
                    ui.add_space(24.0);
                }
                ui.vertical(|ui| {
                    ui.set_width(text_width);
                    if !with_cover {
                        thumbs.tile(ui, item, 64.0, t);
                        ui.add_space(12.0);
                    }
                    let lead = if item.details.featured { tl!("Featured") } else { tl!("Top rated") };
                    let eyebrow = if item.details.kind.is_empty() { lead.to_owned() } else { format!("{lead} · {}", item.details.kind) };
                    widgets::hud(ui, &eyebrow, t.accent_ink);
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(&item.name).size(24.0).strong().color(t.ink_strong));
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(&item.summary).color(t.muted));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let mut facts = Vec::new();
                        if let Some(rating) = item.details.rating_average {
                            star(ui, t);
                            ui.label(format!("{rating:.1} ({})", item.details.review_count));
                            facts.push(String::new());
                        }
                        if let (Some(count), Some(size)) = (&item.details.downloads_label, &item.details.size_label) {
                            facts.push(fmt(tl!("{count} downloads · {size}"), &[("count", count), ("size", size)]));
                        }
                        // ArtCraft's own, then a partner: only a publisher that is neither is community.
                        let publisher = if item.details.official { tl!("ArtCraft") } else { trust_name(item) };
                        facts.push(format!("{} ({publisher})", fmt(tl!("By {name}"), &[("name", &item.namespace.display_name)])));
                        ui.label(egui::RichText::new(facts.join(" · ").trim_start()).color(t.muted));
                    });
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        hosts(ui, item, 32.0);
                        if let Some(url) = item.project_page()
                            && widgets::labelled_button(ui, "craft.ing ↗", &format!("craft.ing ↗ · {}", item.name), widgets::Kind::Primary, 120.0)
                                .clicked()
                        {
                            widgets::open_external_link(ui.ctx(), &url);
                        }
                        if widgets::button(ui, tl!("View details"), widgets::Kind::Secondary, 120.0).clicked() {
                            *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
                        }
                    });
                });
            });
        });
        let rect = frame.response.rect;
        ui.painter().rect_filled(rect.with_max_x(rect.left() + 4.0), 0.0, t.accent);
    }

    /// The listings craft.ing features, each as a card under its cover, three to a row.
    pub(super) fn featured_row(ui: &mut Ui, items: &[&Listing], t: &Tokens, thumbs: &Thumbs, detail: &mut Option<(String, String)>) {
        ui.add_space(22.0);
        ui.label(egui::RichText::new(tl!("Featured")).size(16.0).strong().color(t.ink_strong));
        ui.add_space(8.0);
        for row in items.chunks(3) {
            ui.columns(3, |cells| {
                for (ui, item) in cells.iter_mut().zip(row) {
                    let salt = ("extension-cover-card", &item.namespace.handle, &item.path_slug);
                    crate::card_parts::framed(ui, salt, egui::Margin::same(20), |ui| {
                        ui.set_width(ui.available_width());
                        let width = ui.available_width();
                        let (art, _) = ui.allocate_exact_size(egui::vec2(width, (width / 1.6).round()), egui::Sense::hover());
                        thumbs.cover(ui, item, art, t);
                        ui.add_space(12.0);
                        // The badge keeps its place at the end; the name gives way to it.
                        ui.horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                trust_badge(ui, item, t);
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.add(egui::Label::new(egui::RichText::new(&item.name).size(17.0).strong().color(t.ink_strong)).truncate());
                                });
                            });
                        });
                        ui.add(egui::Label::new(egui::RichText::new(&item.summary).color(t.muted)).truncate()).on_hover_text(&item.summary);
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let full = format!("{} · {}", tl!("View details"), item.name);
                                if widgets::labelled_button(ui, tl!("View details"), &full, widgets::Kind::Secondary, 120.0).clicked() {
                                    *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
                                }
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    hosts(ui, item, 24.0);
                                });
                            });
                        });
                    });
                }
            });
            ui.add_space((crate::card_parts::CARD_ROW_GAP - ui.spacing().item_spacing.y).max(0.0));
        }
    }

    /// A listing as a card: what it is and who made it beside its picture, its summary in two
    /// lines, then what it works with and the two things a card can do (show the listing's
    /// details, open its project page).
    pub(super) fn card(ui: &mut Ui, item: &Listing, height: f32, t: &Tokens, thumbs: &Thumbs, detail: &mut Option<(String, String)>) {
        /// Two lines of the summary, kept even when it is shorter, so a row's cards end level.
        const SUMMARY_H: f32 = 36.0;
        let salt = ("extension-card", &item.namespace.handle, &item.path_slug);
        crate::card_parts::framed(ui, salt, egui::Margin::same(20), |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(height);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                thumbs.tile(ui, item, 56.0, t);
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
                    if widgets::labelled_button(ui, tl!("View details"), &full, widgets::Kind::Secondary, 0.0).clicked() {
                        *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
                    }
                    if let Some(url) = item.project_page()
                        && widgets::labelled_button(ui, "craft.ing ↗", &format!("craft.ing ↗ · {}", item.name), widgets::Kind::Secondary, 0.0)
                            .clicked()
                    {
                        widgets::open_external_link(ui.ctx(), &url);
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
