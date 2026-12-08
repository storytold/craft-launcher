//! The Craft app tiles of the Extensions storefront: one per Craft app that listings work with.
//! Pressing a tile sets that filter, as the Filters popover does, so a tile changes nothing it
//! cannot.
use artcraft_launcher_core::extensions::Listing;
use egui::Ui;

use super::Extensions;
use crate::i18n::fmt;
use crate::theme::Tokens;

const TILE_H: f32 = 64.0;
const PICTURE: f32 = 36.0;
/// The most tiles a row of tiles shows.
const MOST: usize = 8;

/// The heading over a row of tiles.
fn heading(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add_space(22.0);
    ui.label(egui::RichText::new(text).size(16.0).strong().color(t.ink_strong));
    ui.add_space(8.0);
}

/// How wide each of `shown` tiles is, so that they fill the row between a least and a most width.
fn tile_width(ui: &Ui, shown: usize) -> f32 {
    ((ui.available_width() + 16.0) / shown.max(1) as f32 - 16.5).clamp(150.0, 280.0)
}

/// One tile, `width` wide: the app's icon when the launcher has one, `label`, and how many
/// listings it leads to. It is a button named `label`. Returns whether it was pressed.
fn tile(ui: &mut Ui, t: &Tokens, width: f32, salt: (&str, &str), picture: Option<egui::Image<'static>>, label: &str, count: usize) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, TILE_H), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let lit = crate::card_parts::hover(ui, rect, salt);
    crate::card_parts::surface(ui, rect, lit, response.has_focus());
    let mut text_left = rect.left() + 14.0;
    let place = egui::Rect::from_min_size(egui::pos2(text_left, rect.center().y - PICTURE / 2.0), egui::Vec2::splat(PICTURE));
    if let Some(image) = picture {
        image.paint_at(ui, place);
        text_left += PICTURE + 12.0;
    }
    let painter = ui.painter().with_clip_rect(rect.shrink(8.0));
    painter.text(
        egui::pos2(text_left, rect.center().y - 1.0),
        egui::Align2::LEFT_BOTTOM,
        label,
        egui::FontId::new(14.0, crate::theme::semibold()),
        t.ink_strong,
    );
    painter.text(
        egui::pos2(text_left, rect.center().y + 3.0),
        egui::Align2::LEFT_TOP,
        fmt(tl!("{count} extensions"), &[("count", &count.to_string())]),
        egui::FontId::proportional(12.0),
        t.muted,
    );
    response.clicked()
}

/// A tile for a Craft app that listings work with.
struct AppTile<'a> {
    id: &'static str,
    name: &'static str,
    /// The app's name as a listing in sight writes it: what the app filter is set to, so that it
    /// is one of the choices the Filters popover offers.
    listed: &'a str,
    count: usize,
}

/// The Craft apps the `visible` listings work with, in order of name, each with how many of
/// `items` work with it. An app is one tile however a listing writes its name, and is matched as
/// the results filter matches it, so a tile's count is what pressing it shows.
fn app_tiles<'a>(items: &[Listing], visible: &[&'a Listing]) -> Vec<AppTile<'a>> {
    let mut tiles: Vec<_> = artcraft_launcher_core::SUITE
        .iter()
        .filter_map(|app| {
            let named = |host: &str| app.name.eq_ignore_ascii_case(host);
            let listed = visible.iter().flat_map(|item| &item.compatibility).map(|c| c.host.as_str()).find(|host| named(host))?;
            let count = items.iter().filter(|item| item.compatibility.iter().any(|c| named(&c.host))).count();
            Some(AppTile { id: app.id, name: app.name, listed, count })
        })
        .collect();
    tiles.sort_by_key(|tile| tile.name);
    tiles
}

impl Extensions {
    /// The Craft apps the `visible` listings work with, one tile each. A pressed tile sets `host`.
    /// `items` is the whole catalog, for the count on each tile.
    pub(super) fn browse(ui: &mut Ui, items: &[Listing], visible: &[&Listing], t: &Tokens, host: &mut String) {
        let apps = app_tiles(items, visible);
        if apps.is_empty() {
            return;
        }
        heading(ui, t, tl!("Browse by Craft app"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(16.0, 12.0);
            let width = tile_width(ui, apps.len().min(MOST));
            for app in apps.into_iter().take(MOST) {
                let picture = crate::icons::app_image(ui.ctx(), app.id, true);
                if tile(ui, t, width, ("extension-app-tile", app.id), picture, app.name, app.count) {
                    app.listed.clone_into(host);
                }
            }
        });
    }
}
