//! Settings > Appearance > Themes, the gallery: the themes as a grid of tiles (Match suite, the
//! launcher's own themes, then the person's own library themes), each with a strip of its colours
//! over its name, then the Mode row and the way on to Customize.
//!
//! Invariants: a tile only chooses ([`LauncherUi::pick_theme`], which asks first when there are
//! unsaved changes); it writes nothing to the suite folder. The colours are the ones the launcher
//! would draw that theme with (`theme_suite::resolve`), worked out again only when the suite, the
//! mode or the list of themes changes.

use egui::{Color32, Ui, vec2};

use crate::app::LauncherUi;
use crate::settings_dialog::{scaled, setting_row, stacked_row};
use crate::settings_general::rows_card;
use crate::settings_theme_builder::choice_tile;
use crate::theme::{ThemeChoice, Tokens};
use crate::theme_builder::ThemePick;
use crate::theme_suite::{ThemeSource, Wanted};
use crate::widgets::{self, Cell, Kind};

/// A tile's height, and the gap between tiles.
const TILE_H: f32 = 64.0;
const TILE_GAP: f32 = 8.0;
/// How many colours a tile shows: the page, a card, the accent and the text.
const COLOURS: usize = 4;

/// The tiles' colours and what they were worked out from.
pub(crate) struct Swatches {
    generation: u64,
    dark: bool,
    of: Vec<(ThemePick, [Color32; COLOURS])>,
}

impl LauncherUi {
    /// The choices, in the grid's order, with the name each tile shows.
    fn theme_tiles(&self) -> Vec<(ThemePick, String)> {
        let built_in = ThemeSource::ALL.into_iter().map(|source| (ThemePick::built_in(source), source.label().to_owned()));
        // A library theme's name is its author's, not translated.
        let own = self.suite.own_themes().into_iter().map(|theme| (ThemePick::own(&theme.id), theme.name));
        built_in.chain(own).collect()
    }

    /// The colours of each tile, from the cache while the suite, the mode and the themes are the
    /// same.
    fn theme_swatches(&mut self, tiles: &[(ThemePick, String)], dark: bool) -> Vec<[Color32; COLOURS]> {
        let generation = self.suite.generation();
        let fresh = self.theme_build.swatches.as_ref().is_some_and(|kept| {
            kept.generation == generation && kept.dark == dark && kept.of.iter().map(|(pick, _)| pick).eq(tiles.iter().map(|(pick, _)| pick))
        });
        if !fresh {
            let base = Wanted::of(&self.settings);
            let of = tiles
                .iter()
                .map(|(pick, _)| {
                    let own = pick.own.as_deref().and_then(|id| craft_theme::ThemeId::parse_user(id).ok());
                    let look = self.suite.preview_look(&Wanted { source: pick.source, own, ..base.clone() });
                    let t = look.tokens(dark);
                    (pick.clone(), [t.bg, t.surface, t.accent, t.ink])
                })
                .collect();
            self.theme_build.swatches = Some(Swatches { generation, dark, of });
        }
        self.theme_build.swatches.as_ref().map(|kept| kept.of.iter().map(|(_, colours)| *colours).collect()).unwrap_or_default()
    }

    /// The first card of the Themes page: the theme tiles, Mode, then Customize.
    pub(crate) fn theme_start_from(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let tiles = self.theme_tiles();
        let swatches = self.theme_swatches(&tiles, ui.ctx().theme() == egui::Theme::Dark);
        let chosen = self.theme_pick();
        let mut picked = None;
        let mut mode = self.settings.theme;
        let mut customize = false;
        let name = self.theme_name_shown();
        rows_card(ui, |ui| {
            stacked_row(ui, tl!("Theme"), tl!("Match suite follows the theme chosen in ThemeCraft."), 10.0, |ui, _| {
                let width = ui.available_width();
                let columns = if width < 420.0 { 2.0 } else { 3.0 };
                ui.spacing_mut().item_spacing = vec2(TILE_GAP, TILE_GAP);
                let size = vec2(((width - TILE_GAP * (columns - 1.0)) / columns).floor(), scaled(ui, TILE_H));
                for ((pick, name), colours) in tiles.iter().zip(&swatches) {
                    // "ArtCraft" alone is the header logo's name too.
                    let named = format!("{name} · {}", tl!("Theme"));
                    let tile = choice_tile(ui, size, *pick == chosen, name, &named, &t, |ui, stage| {
                        let strip = stage.shrink(8.0);
                        let each = strip.width() / COLOURS as f32;
                        for (i, colour) in colours.iter().enumerate() {
                            let left = strip.left() + each * i as f32;
                            let cell = egui::Rect::from_min_max(egui::pos2(left, strip.top()), egui::pos2(left + each, strip.bottom()));
                            ui.painter().rect_filled(cell, 0.0, *colour);
                        }
                        ui.painter().rect_stroke(strip, 0.0, t.hairline(), egui::StrokeKind::Inside);
                    });
                    if tile.clicked() {
                        picked = Some(pick.clone());
                    }
                }
            });
            let modes = ThemeChoice::ALL.map(|c| (c, Cell { label: c.label(), tip: c.label(), count: None }));
            setting_row(ui, tl!("Mode"), tl!("Follow the system or choose a mode."), |ui, _| {
                widgets::cells_filled(ui, &mut mode, &modes, &[crate::settings_dialog::choice(ui, 3); 3]);
            });
            let help = if self.theme_has_unsaved_changes() {
                tl!("This theme has unsaved changes. Save or discard them in Customize.")
            } else {
                tl!("Change this theme's colors, cards and logo, or make a theme of your own from it.")
            };
            setting_row(ui, &name, help, |ui, _| {
                // Named for the theme: the side menu has a Customize of its own.
                let label = format!("{} · {name}", tl!("Customize"));
                customize = widgets::labelled_button(ui, tl!("Customize"), &label, Kind::Secondary, 0.0).clicked();
            });
        });
        self.settings.theme = mode;
        if customize {
            self.settings_page = crate::settings_nav::SubPage::Customize;
        }
        if let Some(pick) = picked {
            self.pick_theme(pick);
        }
    }
}
