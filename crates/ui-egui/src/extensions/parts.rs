//! The drawn pieces of the Extensions page: the installed table, the featured panel and the
//! listing card. They only read a listing; the one action they offer is opening its project page.
use artcraft_launcher_core::extensions::{Listing, MARKETPLACE};
use egui::Ui;

use super::Extensions;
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
            let heading = filter_panel::label(ui, tl!("Filter extensions"));
            ui.add_space(4.0);
            ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(ui.available_width()).hint_text(tl!("Filter extensions")))
                .labelled_by(heading.id);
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
        });
        // The page stores how many listings pass the filters when it draws them.
        let matching = ui.data(|d| d.get_temp::<usize>(egui::Id::unique("extensions-matching"))).unwrap_or_default();
        filter_panel::footer(ui, &fmt(tl!("{count} matching on craft.ing"), &[("count", &matching.to_string())]));
    }

    pub(super) fn listing_table(ui: &mut Ui, listings: &[&Listing], t: &Tokens, detail: &mut Option<(String, String)>) {
        use egui_extras::{Column, TableBuilder};

        use crate::table::{HEADER_H, SIDE};

        let row_spacing = ui.spacing().item_spacing;
        let side = f32::from(SIDE);
        // A listing row is 80 px tall at Comfortable.
        let row_h = crate::density::row_h(ui, 80.0);
        // The frame, heading row and dividers every table shares (`table.rs`).
        crate::table::frame(ui, SIDE, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let left = ui.cursor().left();
            let top = ui.cursor().top();
            let inner = ui.available_width();
            let edges = egui::Rangef::new(left - side, left + inner + side);
            crate::table::header_band(ui, egui::Rect::from_x_y_ranges(edges, top..=top + HEADER_H));
            // Where each row starts. A cell that is not clipped can make its row taller than
            // `row_h`, so the dividers go where the rows are, not at steps of `row_h`.
            let mut row_tops = Vec::with_capacity(listings.len());
            TableBuilder::new(ui)
                .vscroll(false)
                .striped(false)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::exact(inner * 0.317).clip(true))
                .column(Column::exact(inner * 0.19).clip(true))
                .column(Column::remainder())
                .column(Column::exact(inner * 0.15))
                .header(HEADER_H, |mut row| {
                    for label in [tl!("Extensions"), tl!("Works with"), tl!("Version"), tl!("Actions")] {
                        row.col(|ui| {
                            crate::table::heading(ui, label);
                        });
                    }
                })
                .body(|mut body| {
                    for item in listings {
                        body.row(row_h, |mut row| {
                            row.col(|ui| {
                                row_tops.push(ui.max_rect().top());
                                ui.spacing_mut().item_spacing = row_spacing;
                                if let Some(icon) = crate::icons::glyph(kind_glyph(&item.details.kind)) {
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
                                hosts(ui, item, 22.0);
                            });
                            row.col(|ui| {
                                ui.vertical(|ui| {
                                    if let Some(version) = &item.details.version {
                                        // One line: a version that wrapped would be taller than the row.
                                        ui.add(egui::Label::new(version).truncate()).on_hover_text(version);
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
            for row_top in row_tops.into_iter().skip(1) {
                crate::table::rule(ui, edges, row_top);
            }
            let (footer, _) = ui.allocate_exact_size(egui::vec2(inner, 54.0), egui::Sense::hover());
            let background = footer.expand2(egui::vec2(side, 0.0));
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
    pub(super) fn spotlight(ui: &mut Ui, item: &Listing, t: &Tokens, detail: &mut Option<(String, String)>) {
        let frame = crate::boxes::surface(t).inner_margin(egui::Margin::symmetric(28, 22)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(206.0);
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
                let publisher = if item.details.official { tl!("ArtCraft") } else { tl!("Community") };
                facts.push(format!("{} ({publisher})", fmt(tl!("By {name}"), &[("name", &item.namespace.display_name)])));
                ui.label(egui::RichText::new(facts.join(" · ").trim_start()).color(t.muted));
            });
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                hosts(ui, item, 32.0);
                if let Some(url) = item.project_page()
                    && widgets::labelled_button(ui, "craft.ing ↗", &format!("craft.ing ↗ · {}", item.name), widgets::Kind::Primary, 120.0).clicked()
                {
                    widgets::open_external_link(ui.ctx(), &url);
                }
                if widgets::button(ui, tl!("View details"), widgets::Kind::Secondary, 120.0).clicked() {
                    *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
                }
            });
        });
        let rect = frame.response.rect;
        ui.painter().rect_filled(rect.with_max_x(rect.left() + 4.0), 0.0, t.accent);
    }

    pub(super) fn card(ui: &mut Ui, item: &artcraft_launcher_core::extensions::Listing, height: f32, t: &Tokens) {
        let salt = ("extension-card", &item.namespace.handle, &item.path_slug);
        crate::card_parts::framed(ui, salt, egui::Margin::same(20), |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(height);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                let (tile, _) = ui.allocate_exact_size(egui::Vec2::splat(72.0), egui::Sense::hover());
                ui.painter().rect_filled(tile, 0.0, t.context_surface);
                if let Some(icon) = crate::icons::glyph(kind_glyph(&item.details.kind)) {
                    egui::Image::new(icon).tint(t.accent_ink).paint_at(ui, egui::Rect::from_center_size(tile.center(), egui::Vec2::splat(34.0)));
                }
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(egui::RichText::new(kind_name(&item.details.kind)).color(t.muted));
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(egui::RichText::new(&item.name).size(17.0).strong().color(t.ink_strong)).truncate());
                            });
                        });
                    });
                    ui.add(egui::Label::new(&item.summary).truncate()).on_hover_text(&item.summary);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(rating) = item.details.rating_average {
                                ui.label(format!("{rating:.1} ({})", item.details.review_count));
                                star(ui, t);
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                let publisher = if item.details.official { tl!("ArtCraft") } else { tl!("Community") };
                                let by = format!("{} · {publisher}", fmt(tl!("By {name}"), &[("name", &item.namespace.display_name)]));
                                ui.add(egui::Label::new(egui::RichText::new(by).small().color(t.muted)).truncate());
                            });
                        });
                    });
                });
            });
            ui.add_space(10.0);
            crate::boxes::rule(ui);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.set_min_height(if item.compatibility.is_empty() && item.details.downloads_label.is_none() { 34.0 } else { 52.0 });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Max), |ui| {
                    if let Some(url) = item.project_page()
                        && widgets::labelled_button(ui, "craft.ing ↗", &format!("craft.ing ↗ · {}", item.name), widgets::Kind::Secondary, 120.0)
                            .clicked()
                    {
                        widgets::open_external_link(ui.ctx(), &url);
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if !item.compatibility.is_empty() {
                                ui.label(egui::RichText::new(tl!("Works with")).small().color(t.muted));
                            }
                            hosts(ui, item, 24.0);
                        });
                        if let (Some(count), Some(size)) = (&item.details.downloads_label, &item.details.size_label) {
                            ui.label(
                                egui::RichText::new(fmt(tl!("{count} downloads · {size}"), &[("count", count), ("size", size)]))
                                    .small()
                                    .color(t.muted),
                            );
                        }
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
