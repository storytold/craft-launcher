//! Card options (Settings > Appearance > Layout): how tall the cards of the Apps and Nightly
//! grids are, how far apart they sit, and whether a card takes its app's colour under the pointer.
//! Together they bring back the card grid the launcher had before the design system: tall cards
//! that share their edges and light up in the app's colour.
//!
//! As with `density.rs`, the setting is applied in one place: [`set`] stores the [`CardStyle`] on
//! the egui context each frame, and the two grids read it with [`CardStyle::get`]. Other card
//! grids (Fonts, Extensions) keep their own size and gap.
//!
//! Invariants: a context that was never given a style draws the cards as before
//! ([`CardStyle::DEFAULT`]); a gap of 0 % overlaps neighbours by the hairline's width, so two
//! cards share one line instead of drawing two; the hover colour is paint only, so it never moves
//! or resizes anything a click can land on.

use egui::{Color32, Context, Rect, Ui, vec2};

use crate::settings::Settings;
use crate::theme::Tokens;

/// The Card height setting's range, in percent of the card's own height.
pub const HEIGHT: std::ops::RangeInclusive<u16> = 100..=250;
/// The Card gap setting's range, in percent of the grid's own gap. 0 joins the cards.
pub const GAP: std::ops::RangeInclusive<u16> = 0..=200;

/// The width of a card's edge, which joined cards share.
const HAIRLINE: f32 = 1.0;
/// The room one more line of a card's description takes.
const BLURB_LINE_H: f32 = 18.0;
/// The most lines of description a tall card shows.
const BLURB_ROWS_MAX: usize = 6;
/// The hover rule along a card's top edge, and how far the icon rises.
const RULE_H: f32 = 2.0;
const ICON_LIFT: f32 = 4.0;
/// How much of the app's colour washes over a card under the pointer.
const WASH: f32 = 0.06;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardStyle {
    pub height_pct: u16,
    pub gap_pct: u16,
    pub colour_hover: bool,
}

impl CardStyle {
    pub const DEFAULT: Self = Self { height_pct: 100, gap_pct: 100, colour_hover: false };

    /// The style `settings` asks for, each value inside its range.
    pub fn of(settings: &Settings) -> Self {
        Self {
            height_pct: settings.card_height_pct.clamp(*HEIGHT.start(), *HEIGHT.end()),
            gap_pct: settings.card_gap_pct.clamp(*GAP.start(), *GAP.end()),
            colour_hover: settings.card_colour_hover,
        }
    }

    /// The style of this context: [`Self::DEFAULT`] until [`set`] says otherwise.
    pub fn get(ctx: &Context) -> Self {
        ctx.data(|data| data.get_temp(id())).unwrap_or(Self::DEFAULT)
    }

    /// A card's height, where `base` is its height at 100 %.
    pub fn height(&self, base: f32) -> f32 {
        (base * f32::from(self.height_pct) / 100.0).round()
    }

    /// The gap between two cards, where `base` is the grid's own gap. At 0 % it is negative:
    /// neighbours overlap by their edge and share it.
    pub fn gap(&self, base: f32) -> f32 {
        if self.gap_pct == 0 { -HAIRLINE } else { (base * f32::from(self.gap_pct) / 100.0).round().max(1.0) }
    }

    /// How many lines of description a card shows, where `base` is its height at 100 %: one, and
    /// one more for each line the extra height holds.
    pub fn blurb_rows(&self, base: f32) -> usize {
        let extra = (self.height(base) - base).max(0.0);
        (1 + (extra / BLURB_LINE_H) as usize).min(BLURB_ROWS_MAX)
    }

    /// Whether a card under the pointer shows an app that is not installed in its colours.
    pub fn colours_card(&self, ui: &Ui, rect: Rect) -> bool {
        self.colour_hover && ui.rect_contains_pointer(rect)
    }

    /// Where a card's icon is drawn: `icon`, risen a little while the card is lit (`lit` runs
    /// from 0 to 1, see `card_parts::hover`).
    pub fn icon(&self, icon: Rect, lit: f32) -> Rect {
        if self.colour_hover { icon.translate(vec2(0.0, -ICON_LIFT * lit)) } else { icon }
    }

    /// The colour hover over a card's surface at `rect`: a faint wash of `colour`, and a rule in
    /// it that grows from the left along the top edge. Nothing while `lit` is 0 or the option is off.
    pub fn paint_hover(&self, ui: &Ui, rect: Rect, colour: Color32, lit: f32) {
        if !self.colour_hover || lit <= 0.0 {
            return;
        }
        let t = Tokens::get(ui.ctx());
        let inside = rect.shrink(HAIRLINE);
        let corner = crate::theme_shape::corner((t.shape.panel - HAIRLINE).max(0.0), inside);
        ui.painter().rect_filled(inside, corner, crate::theme::tint(colour, WASH * lit));
        // The rule keeps to the flat of the top edge, clear of a theme's round corners.
        let flat = inside.shrink2(vec2(f32::from(corner.nw), 0.0));
        ui.painter().rect_filled(Rect::from_min_size(flat.min, vec2(flat.width() * lit, RULE_H)), 0.0, colour);
    }
}

fn id() -> egui::Id {
    egui::Id::unique("launcher-card-style")
}

/// Makes `style` the card style of `ctx`. Cheap to call each frame.
pub fn set(ctx: &Context, style: CardStyle) {
    if CardStyle::get(ctx) != style {
        ctx.data_mut(|data| data.insert_temp(id(), style));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(height_pct: u16, gap_pct: u16) -> CardStyle {
        CardStyle { height_pct, gap_pct, colour_hover: false }
    }

    #[test]
    fn the_default_style_changes_nothing() {
        let default = CardStyle::of(&Settings::default());
        assert_eq!(default, CardStyle::DEFAULT);
        assert_eq!((default.height(168.0), default.gap(20.0), default.blurb_rows(168.0)), (168.0, 20.0, 1));
    }

    #[test]
    fn a_gap_of_zero_joins_cards_on_one_edge_and_any_other_gap_keeps_them_apart() {
        assert!(style(100, 0).gap(20.0) < 0.0, "neighbours overlap by their edge");
        for pct in 1..=*GAP.end() {
            assert!(style(100, pct).gap(20.0) >= 1.0, "{pct}% leaves a gap");
        }
        assert!(style(100, 200).gap(20.0) > style(100, 100).gap(20.0));
    }

    #[test]
    fn a_taller_card_shows_more_of_the_description_up_to_a_limit() {
        let mut last = 1;
        for pct in HEIGHT.step_by(10) {
            let rows = style(pct, 100).blurb_rows(160.0);
            assert!(rows >= last && rows <= BLURB_ROWS_MAX);
            // The lines added fit in the height added.
            assert!((rows - 1) as f32 * BLURB_LINE_H <= style(pct, 100).height(160.0) - 160.0);
            last = rows;
        }
        assert!(last > 1);
    }

    #[test]
    fn saved_values_outside_the_ranges_are_brought_inside() {
        let settings = Settings { card_height_pct: 9000, card_gap_pct: 9000, ..Default::default() };
        let style = CardStyle::of(&settings);
        assert!(HEIGHT.contains(&style.height_pct) && GAP.contains(&style.gap_pct));
        let low = CardStyle::of(&Settings { card_height_pct: 0, ..Default::default() });
        assert_eq!(low.height_pct, *HEIGHT.start());
    }

    #[test]
    fn the_icon_rises_only_with_colour_on_hover() {
        let icon = Rect::from_min_size(egui::pos2(10.0, 10.0), vec2(52.0, 52.0));
        assert_eq!(CardStyle::DEFAULT.icon(icon, 1.0), icon);
        let lit = CardStyle { colour_hover: true, ..CardStyle::DEFAULT };
        assert!(lit.icon(icon, 1.0).top() < icon.top());
        assert_eq!(lit.icon(icon, 0.0), icon);
    }
}
