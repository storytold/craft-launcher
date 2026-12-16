//! The details dialog of the Extensions page: one listing's facts, text, tags and links, as
//! craft.ing's catalog gives them. Signed package actions are available on native builds with an
//! approved root.
use artcraft_launcher_core::extensions::{Link, Listing};
use artcraft_launcher_core::protocol::Backend;
use egui::Ui;

use super::package::PackagePanel;
use super::thumbs::Thumbs;
use super::{Extensions, parts};
use crate::i18n::fmt;
use crate::theme::{self, Tokens};
use crate::widgets;

/// What a fact shows under its name.
pub(super) enum Value {
    Text(String),
    /// The Craft apps the listing works with, as their icons.
    Hosts,
    /// The platforms the listing runs on, as their icons.
    Platforms(String),
}

/// The facts the catalog gives for `item`, in the order the dialog shows them. A fact the
/// catalog does not give is left out, except the rating, which says nobody has rated it. `brief`
/// leaves out the type, category and publisher, for a place that already names them (the
/// featured stage).
pub(super) fn facts(item: &Listing, brief: bool) -> Vec<(&'static str, Value)> {
    let details = &item.details;
    let mut facts = Vec::new();
    if !brief {
        if !details.kind.is_empty() {
            facts.push((tl!("Type"), Value::Text(parts::kind_name(&details.kind))));
        }
        if let Some(category) = details.category.as_deref().filter(|category| !category.is_empty()) {
            facts.push((tl!("Category"), Value::Text(parts::kind_name(category))));
        }
        facts.push((tl!("Publisher"), Value::Text(format!("{} · {}", item.namespace.display_name, parts::trust_name(item)))));
    }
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
    if let Some(listed) = item.published_at() {
        facts.push((tl!("Listed"), Value::Text(crate::views::date_text(listed))));
    }
    facts
}

/// Two facts side by side, each under its name.
pub(super) fn fact_pair(ui: &mut Ui, item: &Listing, t: &Tokens, pair: &[(&'static str, Value)]) {
    ui.columns(2, |cols| {
        for (ui, (label, value)) in cols.iter_mut().zip(pair) {
            ui.spacing_mut().item_spacing.y = 2.0;
            // The token the table headings use: the theme's tests hold it to 4.5:1 on this
            // background in both appearances.
            widgets::hud(ui, label, t.table_heading());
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
                Value::Platforms(platforms) => crate::details::platform_icons(ui, platforms, t),
            }
        }
    });
}

/// The listing's tags as small badges, then its publisher's links, each under its heading. A
/// link shows where it leads on hover and opens in the browser.
fn tags_and_links(ui: &mut Ui, item: &Listing, t: &Tokens) {
    let tags: Vec<&str> = item.tags().collect();
    if !tags.is_empty() {
        widgets::hud(ui, tl!("Tags"), t.table_heading());
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for tag in tags {
                widgets::badge(ui, tag, t.muted);
            }
        });
        ui.add_space(12.0);
    }
    let links = item.links();
    if !links.is_empty() {
        widgets::hud(ui, tl!("Links"), t.table_heading());
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(18.0, 6.0);
            for (kind, url) in links {
                let name = match kind {
                    Link::Website => tl!("Website"),
                    Link::Source => tl!("Source code"),
                    Link::Licence => tl!("License"),
                    Link::Wiki => tl!("Wiki"),
                };
                widgets::hud_link(ui, name, url);
            }
        });
        ui.add_space(12.0);
    }
}

impl Extensions {
    /// The body of the dialog: the listing's summary and description, its facts two to a row,
    /// then its tags and links.
    fn detail_body(ui: &mut Ui, item: &Listing, t: &Tokens) {
        egui::Frame::new().inner_margin(egui::Margin::same(theme::PAD as i8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // The header shows a long name cut short; here it is whole.
            if parts::title(item) != item.name {
                ui.add(egui::Label::new(egui::RichText::new(&item.name).strong().color(t.ink_strong)).wrap());
                ui.add_space(14.0);
            }
            if !item.summary.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(&item.summary).color(t.ink)).wrap());
                ui.add_space(14.0);
            }
            if let Some(description) = item.description() {
                ui.add(egui::Label::new(egui::RichText::new(description).color(t.muted)).wrap());
                ui.add_space(14.0);
            }
            for pair in facts(item, false).chunks(2) {
                fact_pair(ui, item, t, pair);
                ui.add_space(12.0);
            }
            tags_and_links(ui, item, t);
            if let (Some(count), Some(size)) = (&item.details.downloads_label, &item.details.size_label) {
                ui.label(egui::RichText::new(fmt(tl!("{count} downloads · {size}"), &[("count", count), ("size", size)])).small().color(t.muted));
            }
        });
    }

    /// Shows the dialog for the listing `detail` names, and forgets the name when the dialog
    /// closes or the listing is no longer in `items`.
    pub(super) fn detail_dialog(
        ui: &mut Ui,
        items: &[Listing],
        thumbs: &Thumbs,
        detail: &mut Option<(String, String)>,
        package: &mut Option<PackagePanel>,
        backend: &dyn Backend,
    ) {
        let Some((publisher, slug)) = detail.as_ref() else {
            *package = None;
            return;
        };
        let Some(item) = items.iter().find(|item| &item.path_slug == slug && &item.namespace.handle == publisher) else {
            *detail = None;
            *package = None;
            return;
        };
        if backend.extension_packages_available()
            && let Some(project) = &item.details.public_id
        {
            if package.as_ref().is_none_or(|panel| panel.project != *project) {
                *package = Some(PackagePanel::open(project, backend));
            }
        } else {
            *package = None;
        }
        let t = Tokens::get(ui.ctx());
        let dialog = crate::sheet::modal(egui::Id::unique("extension-details")).frame(crate::sheet::frame(&t)).show(ui.ctx(), |ui| {
            // No taller than the window: the listing's text and facts scroll between the header and
            // the footer, which stay in sight.
            let size = crate::sheet::size(ui.ctx(), egui::vec2(560.0, f32::INFINITY));
            ui.set_width(size.x);
            ui.set_max_height(size.y);
            // The header does not scroll, so it takes the name on one line and no longer than a
            // header's; the body has the whole of a name that was cut.
            let title = parts::title(item);
            let hero_h = crate::sheet::hero(ui, thumbs.picture(ui.ctx(), item), &title, &parts::eyebrow(item), |ui| parts::trust_badge(ui, item, &t));
            let footer_h = crate::density::control_h(ui) + 32.0;
            let body_h = (size.y - hero_h - footer_h - 2.0).max(0.0);
            let saved = crate::sheet::accent_scroll(ui, &t, t.accent);
            egui::ScrollArea::vertical().id_salt("extension-details-body").max_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
                *ui.visuals_mut() = saved;
                Self::detail_body(ui, item, &t);
                if let Some(panel) = package {
                    egui::Frame::new().inner_margin(egui::Margin::same(theme::PAD as i8)).show(ui, |ui| panel.show(ui, backend));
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
            *package = None;
        }
    }
}
