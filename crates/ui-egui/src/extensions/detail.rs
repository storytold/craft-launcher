//! The details dialog of the Extensions page: one listing's facts, as craft.ing's catalog gives
//! them, under the header every large dialog shares. It only reads the listing; its one action
//! opens the project page on craft.ing.
use artcraft_launcher_core::extensions::Listing;
use egui::Ui;

use super::thumbs::Thumbs;
use super::{Extensions, parts};
use crate::i18n::fmt;
use crate::theme::{self, Tokens};
use crate::widgets;

/// What a fact shows under its name.
enum Value {
    Text(String),
    /// The Craft apps the listing works with, as their icons.
    Hosts,
    /// The platforms the listing runs on, as their icons.
    Platforms(String),
}

/// The facts the catalog gives for `item`, in the order the dialog shows them. A fact the
/// catalog does not give is left out, except the rating, which says nobody has rated it.
fn facts(item: &Listing) -> Vec<(&'static str, Value)> {
    let details = &item.details;
    let mut facts = Vec::new();
    if !details.kind.is_empty() {
        facts.push((tl!("Type"), Value::Text(parts::kind_name(&details.kind))));
    }
    if let Some(category) = details.category.as_deref().filter(|category| !category.is_empty()) {
        facts.push((tl!("Category"), Value::Text(parts::kind_name(category))));
    }
    let publisher = if details.official { tl!("Official") } else { tl!("Community") };
    facts.push((tl!("Publisher"), Value::Text(format!("{} · {publisher}", item.namespace.display_name))));
    if let Some(version) = &details.version {
        facts.push((tl!("Version"), Value::Text(version.clone())));
    }
    let rating =
        details.rating_average.map_or_else(|| tl!("Not rated yet").to_owned(), |rating| format!("{rating:.1} / 5 ({})", details.review_count));
    facts.push((tl!("Rating"), Value::Text(rating)));
    if !details.platforms.is_empty() {
        facts.push((tl!("Platforms"), Value::Platforms(parts::platforms(item))));
    }
    if !item.compatibility.is_empty() {
        facts.push((tl!("Works with"), Value::Hosts));
    }
    facts
}

impl Extensions {
    /// Shows the dialog for the listing `detail` names, and forgets the name when the dialog
    /// closes or the listing is no longer in `items`.
    pub(super) fn detail_dialog(ui: &mut Ui, items: &[Listing], thumbs: &Thumbs, detail: &mut Option<(String, String)>) {
        let Some((publisher, slug)) = detail.as_ref() else { return };
        let Some(item) = items.iter().find(|item| &item.path_slug == slug && &item.namespace.handle == publisher) else {
            *detail = None;
            return;
        };
        let t = Tokens::get(ui.ctx());
        let dialog = crate::sheet::modal(egui::Id::unique("extension-details")).frame(crate::sheet::frame(&t)).show(ui.ctx(), |ui| {
            ui.set_width(560.0_f32.min(ui.ctx().content_rect().width() - 40.0));
            crate::sheet::hero(ui, thumbs.picture(item), &item.name, &parts::eyebrow(item), |_| {});
            egui::Frame::new().inner_margin(egui::Margin::same(theme::PAD as i8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !item.summary.is_empty() {
                    ui.add(egui::Label::new(egui::RichText::new(&item.summary).color(t.ink)).wrap());
                    ui.add_space(14.0);
                }
                for pair in facts(item).chunks(2) {
                    ui.columns(2, |cols| {
                        for (ui, (label, value)) in cols.iter_mut().zip(pair) {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            widgets::hud(ui, label, t.faint);
                            match value {
                                Value::Text(text) => {
                                    ui.add(egui::Label::new(egui::RichText::new(text).size(14.0).color(t.ink_strong)).wrap());
                                }
                                Value::Hosts => {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        parts::hosts(ui, item, 22.0);
                                    });
                                }
                                Value::Platforms(platforms) => crate::details::platform_icons(ui, platforms, &t),
                            }
                        }
                    });
                    ui.add_space(12.0);
                }
                if let (Some(count), Some(size)) = (&item.details.downloads_label, &item.details.size_label) {
                    ui.label(egui::RichText::new(fmt(tl!("{count} downloads · {size}"), &[("count", count), ("size", size)])).small().color(t.muted));
                }
            });
            ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), t.hairline());
            egui::Frame::new().inner_margin(egui::Margin::symmetric(theme::PAD as i8, 16)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if let Some(url) = item.project_page()
                        && widgets::labelled_button(ui, "craft.ing ↗", &format!("craft.ing ↗ · {}", item.name), widgets::Kind::Primary, 120.0)
                            .clicked()
                    {
                        widgets::open_external_link(ui.ctx(), &url);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::button(ui, tl!("Done"), widgets::Kind::Secondary, 90.0).clicked() {
                            ui.close();
                        }
                    });
                });
            });
        });
        dialog.response.clone().accessible_name(&item.name);
        if dialog.should_close() {
            *detail = None;
        }
    }
}
