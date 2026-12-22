//! Settings > Appearance > Themes, the gallery (Jeremy, 18/12/2026: "more like a gallery, showing
//! default themes, custom made themes and themes that others have made and the user has
//! installed"). Three groups of tiles: Built-in (Match suite and the launcher's own), Yours (the
//! library themes made here or in another Craft app) and Installed (the library themes this
//! launcher added from a theme file). Each tile is a small picture of the launcher in that theme:
//! its header with its logo, and two cards in its colours, shape and gap. Under the tiles of the
//! group that holds the chosen theme is that theme's row of actions (`settings_theme_library`).
//!
//! Invariants: a tile only chooses ([`LauncherUi::pick_theme`], which asks first when there are
//! unsaved changes); it writes nothing to the suite folder. The colours are the ones the launcher
//! would draw that theme with (`theme_suite::resolve`), worked out again only when the suite, the
//! mode or the list of themes changes. A theme file is added only from a file the person picks,
//! as a copy, and the suite's theme store checks it.
// shortcut: Installed is the launcher's own record (`Settings::installed_themes`), because a theme
// file has no field for where it came from. A theme added in ThemeCraft shows under Yours. Read
// the origin from the file once craft-libs carries one.

use egui::{Rect, Ui, pos2, vec2};

use crate::app::{Host, LauncherUi};
use crate::settings_dialog::{ROW_PAD, note, scaled, section_heading, setting_row};
use crate::settings_general::rows_card;
use crate::settings_theme_builder::choice_tile;
use crate::theme::Tokens;
use crate::theme_builder::ThemePick;
use crate::theme_layout::ThemeLayout;
use crate::theme_suite::{ThemeSource, Wanted};
use crate::widgets::{self, Kind};

/// A tile's height, and the gap between tiles.
const TILE_H: f32 = 148.0;
const TILE_GAP: f32 = 8.0;

/// The tiles' colours and what they were worked out from.
pub(crate) struct Swatches {
    generation: u64,
    dark: bool,
    of: Vec<(ThemePick, Tokens)>,
}

/// Where a theme came from, as far as the launcher can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    BuiltIn,
    Yours,
    Installed,
}

impl Group {
    const ALL: [Self; 3] = [Self::BuiltIn, Self::Yours, Self::Installed];

    fn title(self) -> &'static str {
        match self {
            Self::BuiltIn => tl!("Built-in"),
            Self::Yours => tl!("Your themes"),
            Self::Installed => tl!("Installed themes"),
        }
    }

    /// `kept`: the library lasts. An in-memory one (the web build) reaches no other app and is
    /// gone on a reload.
    /// `follows_suite`: Match suite is among the built-in themes (the ThemeCraft sync flag).
    fn note(self, kept: bool, follows_suite: bool) -> &'static str {
        match self {
            Self::BuiltIn if !follows_suite => "",
            Self::BuiltIn => tl!("Match suite follows the theme chosen in ThemeCraft."),
            Self::Yours if kept => tl!("Themes you save from the editor. Every Craft app lists them."),
            Self::Yours => tl!("Themes saved here are not kept. They last until the launcher is closed or reloaded."),
            Self::Installed => tl!("Themes added from a file someone shared."),
        }
    }

    /// What the group says while it has no theme.
    fn empty(self) -> &'static str {
        match self {
            Self::Installed => tl!("None yet. Add a theme file someone shared with you."),
            Self::BuiltIn | Self::Yours => tl!("None yet. Save as new makes a theme of your own here."),
        }
    }
}

/// One tile: its group, the choice it makes and the name it shows.
type Tile = (Group, ThemePick, String);

impl LauncherUi {
    /// The choices, in the gallery's order.
    fn theme_tiles(&self) -> Vec<Tile> {
        // Match suite follows ThemeCraft, so it is offered only with the ThemeCraft sync flag.
        let follows_suite = self.flags.themecraft_sync;
        let built_in = ThemeSource::ALL
            .into_iter()
            .filter(move |source| *source != ThemeSource::Suite || follows_suite)
            .map(|source| (Group::BuiltIn, ThemePick::built_in(source), source.label().to_owned()));
        // A library theme's name is its author's, not translated.
        let own = self.suite.own_themes().into_iter().map(|theme| {
            let group = if self.settings.installed_themes.contains(theme.id.as_str()) { Group::Installed } else { Group::Yours };
            (group, ThemePick::own(&theme.id), theme.name)
        });
        built_in.chain(own).collect()
    }

    /// The colours of each tile, from the cache while the suite, the mode and the themes are the
    /// same.
    fn theme_swatches(&mut self, tiles: &[Tile], dark: bool) -> Vec<Tokens> {
        let generation = self.suite.generation();
        let fresh = self.theme_build.swatches.as_ref().is_some_and(|kept| {
            kept.generation == generation && kept.dark == dark && kept.of.iter().map(|(pick, _)| pick).eq(tiles.iter().map(|(_, pick, _)| pick))
        });
        if !fresh {
            let base = self.wanted_theme();
            let of = tiles
                .iter()
                .map(|(_, pick, _)| {
                    let own = pick.own.as_deref().and_then(|id| craft_theme::ThemeId::parse_user(id).ok());
                    let look = self.suite.preview_look(&Wanted { source: pick.source, own, ..base.clone() });
                    (pick.clone(), look.tokens(dark))
                })
                .collect();
            self.theme_build.swatches = Some(Swatches { generation, dark, of });
        }
        self.theme_build.swatches.as_ref().map(|kept| kept.of.iter().map(|(_, tokens)| *tokens).collect()).unwrap_or_default()
    }

    /// The Themes page: the three groups of tiles, the chosen theme's actions under its group, and
    /// the way to add a theme file.
    pub(crate) fn theme_gallery(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        let tiles = self.theme_tiles();
        let swatches = self.theme_swatches(&tiles, ui.ctx().theme() == egui::Theme::Dark);
        let chosen = self.theme_pick();
        let files = host.theme_files_supported();
        let busy = self.suite.library_busy() || self.suite.is_saving();
        let (mut picked, mut add) = (None, false);
        for group in Group::ALL {
            let members: Vec<_> = tiles.iter().zip(&swatches).filter(|((of, ..), _)| *of == group).collect();
            // Where no theme file can be added, an empty Installed group has nothing to say.
            if group == Group::Installed && members.is_empty() && !files {
                continue;
            }
            section_heading(ui, group.title(), group.note(self.suite.keeps_themes(), self.flags.themecraft_sync));
            rows_card(ui, |ui| {
                ui.add_space(ROW_PAD);
                if members.is_empty() {
                    note(ui, group.empty());
                } else {
                    let width = ui.available_width();
                    let columns = if width < 420.0 { 2.0 } else { 3.0 };
                    let size = vec2(((width - TILE_GAP * (columns - 1.0)) / columns).floor(), scaled(ui, TILE_H));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(TILE_GAP, TILE_GAP);
                        for ((_, pick, name), tokens) in &members {
                            let on = *pick == chosen;
                            // The chosen theme shows its draft; the others what is saved for them.
                            let layout = if on { self.theme_layout_shown() } else { self.settings.theme_layout_of(pick.source, pick.own.as_deref()) };
                            // Named as a theme: a tile's name alone ("Classic") says nothing of what it chooses.
                            let named = format!("{name} · {}", tl!("Theme"));
                            if choice_tile(ui, size, on, name, &named, &t, |ui, stage| paint_sample(ui, stage.shrink(8.0), tokens, &layout, &t))
                                .clicked()
                            {
                                picked = Some(pick.clone());
                            }
                        }
                    });
                }
                ui.add_space(ROW_PAD);
                if members.iter().any(|((_, pick, _), _)| *pick == chosen) {
                    self.theme_actions(ui, files);
                }
                if group == Group::Installed && files {
                    setting_row(ui, tl!("Add a theme"), tl!("It is checked, then added as a theme of its own in every Craft app."), |ui, _| {
                        add = ui.add_enabled_ui(!busy, |ui| widgets::button(ui, tl!("Add theme from file"), Kind::Secondary, 0.0)).inner.clicked();
                    });
                }
            });
        }
        self.theme_library_notice(ui);
        if let Some(pick) = picked {
            self.pick_theme(pick);
        }
        if add {
            match host.open_theme_file() {
                // A refusal shows in the notice line under the groups.
                Ok(Some(bytes)) => drop(self.suite.add_file(bytes)),
                Ok(None) => {}
                Err(error) => self.toast_from_ui(error, true),
            }
        }
    }
}

/// A small picture of the launcher in a theme: the header with the theme's logo, and two cards in
/// its colours, at its Card height and Card gap. `outer` is the theme the page itself is drawn in.
fn paint_sample(ui: &Ui, stage: Rect, t: &Tokens, layout: &ThemeLayout, outer: &Tokens) {
    let painter = ui.painter().with_clip_rect(stage.intersect(ui.clip_rect()));
    painter.rect_filled(stage, 0.0, t.bg);
    let bar = stage.with_max_y(stage.top() + (stage.height() * 0.2).max(14.0));
    painter.rect_filled(bar, 0.0, t.top_bar);
    let natural = crate::brand::size(layout.logo, false);
    let logo = natural * ((bar.height() - 6.0) / natural.y.max(1.0)).min((bar.width() - 12.0) / natural.x.max(1.0));
    crate::brand::paint(ui, layout.logo, false, Rect::from_min_size(pos2(bar.left() + 6.0, bar.center().y - logo.y / 2.0), logo), t);

    let area = Rect::from_min_max(bar.left_bottom(), stage.max).shrink(6.0);
    let style = crate::card_style::CardStyle::of_layout(layout);
    // Joined cards share one edge; apart, the gap follows Card gap.
    let gap = if layout.card_gap_pct == 0 { -1.0 } else { style.gap(6.0) };
    let card_w = ((area.width() - gap) / 2.0).floor();
    let card_h = style.height(card_w * 0.5, card_w).min(area.height());
    for column in 0..2 {
        let card = Rect::from_min_size(area.min + vec2(column as f32 * (card_w + gap), 0.0), vec2(card_w, card_h));
        painter.rect(card, 0.0, t.surface, t.hairline(), egui::StrokeKind::Inside);
        let icon = Rect::from_min_size(card.min + vec2(5.0, 5.0), egui::Vec2::splat((card_h * 0.3).clamp(6.0, 14.0)));
        painter.rect_filled(icon, 0.0, t.muted);
        let line = |top: f32, width: f32, colour| {
            painter.rect_filled(
                Rect::from_min_size(pos2(icon.right() + 4.0, top), vec2(width.min(card.right() - icon.right() - 8.0), 2.0)),
                0.0,
                colour,
            );
        };
        line(icon.top() + 1.0, card_w * 0.4, t.ink);
        if !layout.card_minimal {
            line(icon.top() + 6.0, card_w * 0.55, t.muted);
        }
        let button = Rect::from_min_max(pos2(card.left() + 5.0, card.bottom() - 10.0), pos2(card.right() - 5.0, card.bottom() - 5.0));
        if button.top() > icon.bottom() {
            if column == 0 {
                painter.rect_filled(button, 0.0, t.accent);
            } else {
                painter.rect_stroke(button, 0.0, t.hairline(), egui::StrokeKind::Inside);
            }
        }
    }
    painter.rect_stroke(stage, 0.0, outer.hairline(), egui::StrokeKind::Inside);
}
