//! Card options (Settings > Appearance > Layout): how tall the cards of the Apps and Nightly
//! grids are, how far apart they sit, and whether a card takes its app's colour under the pointer.
//! Together they bring back the card grid the launcher had before the design system: tall cards
//! that share their edges and light up in the app's colour.
//!
//! Card height is a percentage of the card's own height, or one of the fixed shapes in [`RATIOS`]
//! (1:1, 5:4, 4:5 ...). The slider snaps to the shapes it passes ([`stops`], [`snap`]). A card
//! locked to a shape takes its height from its width, so it keeps that shape at every window size.
//!
//! As with `density.rs`, the setting is applied in one place: [`set`] stores the [`CardStyle`] on
//! the egui context each frame, and the two grids read it with [`CardStyle::get`]. Other card
//! grids (Fonts, Extensions) keep their own size and gap.
//!
//! Invariants: a context that was never given a style draws the cards as before
//! ([`CardStyle::DEFAULT`]); a card is never shorter than its own height, whatever its shape, so
//! its text and buttons always fit; a gap of 0 % overlaps neighbours by the hairline's width, so
//! two cards share one line instead of drawing two; the hover colour is paint only, so it never
//! moves or resizes anything a click can land on.

use egui::{Color32, Context, Rect, Ui, vec2};
use serde::{Deserialize, Serialize};

use crate::settings::Settings;
use crate::theme::Tokens;

/// The Card height setting's range, in percent of the card's own height.
pub const HEIGHT: std::ops::RangeInclusive<u16> = 100..=400;
/// The Card gap setting's range, in percent of the grid's own gap. 0 joins the cards.
pub const GAP: std::ops::RangeInclusive<u16> = 0..=200;

/// A card's shape as width to height.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardRatio {
    pub w: u8,
    pub h: u8,
}

/// The shapes Card height snaps to, widest first.
pub const RATIOS: [CardRatio; 7] = [
    CardRatio { w: 2, h: 1 },
    CardRatio { w: 16, h: 9 },
    CardRatio { w: 3, h: 2 },
    CardRatio { w: 4, h: 3 },
    CardRatio { w: 5, h: 4 },
    CardRatio::SQUARE,
    CardRatio { w: 4, h: 5 },
];

impl CardRatio {
    pub const SQUARE: Self = Self { w: 1, h: 1 };

    /// "5:4": numerals, the same in every language.
    pub fn label(self) -> String {
        format!("{}:{}", self.w, self.h)
    }

    /// The height of a card `width` wide in this shape.
    pub fn height(self, width: f32) -> f32 {
        (width * f32::from(self.h) / f32::from(self.w.max(1))).round()
    }
}

/// How near a shape the slider has to come, in percent points, to take it.
const SNAP: u16 = 6;
/// The width of a card's edge, which joined cards share.
const HAIRLINE: f32 = 1.0;
/// The room one more line of a card's description takes, and the gap before the second text
/// (`card_parts::description`).
const BLURB_LINE_H: f32 = 18.0;
const BLURB_GAP: f32 = 8.0;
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
    /// The shape the cards are locked to. It decides the height in place of `height_pct`.
    pub ratio: Option<CardRatio>,
    pub gap_pct: u16,
    pub colour_hover: bool,
}

impl CardStyle {
    pub const DEFAULT: Self = Self { height_pct: 100, ratio: None, gap_pct: 100, colour_hover: false };

    /// The style `settings` asks for, each value inside its range and the shape one of [`RATIOS`].
    pub fn of(settings: &Settings) -> Self {
        Self {
            height_pct: settings.card_height_pct.clamp(*HEIGHT.start(), *HEIGHT.end()),
            ratio: settings.card_ratio.filter(|ratio| RATIOS.contains(ratio)),
            gap_pct: settings.card_gap_pct.clamp(*GAP.start(), *GAP.end()),
            colour_hover: settings.card_colour_hover,
        }
    }

    /// The style of this context: [`Self::DEFAULT`] until [`set`] says otherwise.
    pub fn get(ctx: &Context) -> Self {
        ctx.data(|data| data.get_temp(id())).unwrap_or(Self::DEFAULT)
    }

    /// The height of a card `width` wide, where `base` is its own height (at 100 %): the locked
    /// shape's height for that width, or the percentage of `base`. Never less than `base`.
    pub fn height(&self, base: f32, width: f32) -> f32 {
        let height = match self.ratio {
            Some(ratio) => ratio.height(width),
            None => (base * f32::from(self.height_pct) / 100.0).round(),
        };
        height.max(base)
    }

    /// The gap between two cards, where `base` is the grid's own gap. At 0 % it is negative:
    /// neighbours overlap by their edge and share it.
    pub fn gap(&self, base: f32) -> f32 {
        if self.gap_pct == 0 { -HAIRLINE } else { (base * f32::from(self.gap_pct) / 100.0).round().max(1.0) }
    }

    /// How many lines of description a card `height` tall shows, where `base` is its own height:
    /// one, and one more for each line the extra height holds after the gap before the second text.
    pub fn blurb_rows(base: f32, height: f32) -> usize {
        let extra = (height - base - BLURB_GAP).max(0.0);
        (1 + (extra / BLURB_LINE_H) as usize).min(BLURB_ROWS_MAX)
    }

    /// The room the lines after the first take in a card (`blurb_rows` of them in all).
    pub fn blurb_extra(rows: usize) -> f32 {
        if rows > 1 { BLURB_GAP + (rows - 1) as f32 * BLURB_LINE_H } else { 0.0 }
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
        ui.painter().extend(self.hover_shapes(&Tokens::get(ui.ctx()), rect, colour, lit));
    }

    /// What [`Self::paint_hover`] draws, for a caller that knows the card's rectangle only after
    /// its content is laid out and puts the shapes under that content.
    pub fn hover_shapes(&self, t: &Tokens, rect: Rect, colour: Color32, lit: f32) -> Vec<egui::Shape> {
        if !self.colour_hover || lit <= 0.0 {
            return Vec::new();
        }
        let inside = rect.shrink(HAIRLINE);
        let corner = crate::theme_shape::corner((t.shape.panel - HAIRLINE).max(0.0), inside);
        // The rule keeps to the flat of the top edge, clear of a theme's round corners.
        let flat = inside.shrink2(vec2(f32::from(corner.nw), 0.0));
        let rule = Rect::from_min_size(flat.min, vec2(flat.width() * lit, RULE_H));
        vec![egui::Shape::rect_filled(inside, corner, crate::theme::tint(colour, WASH * lit)), egui::Shape::rect_filled(rule, 0.0, colour)]
    }
}

/// Where each shape sits on the Card height slider for a card `width` wide whose own height is
/// `base`: the percentage that gives the shape's height. Only the shapes inside [`HEIGHT`] that
/// make the card taller than its own height: the others cannot be reached at this width.
pub fn stops(base: f32, width: f32) -> Vec<(CardRatio, u16)> {
    if base <= 0.0 {
        return Vec::new();
    }
    RATIOS
        .iter()
        .filter_map(|&ratio| {
            let pct = (ratio.height(width) / base * 100.0).round();
            (pct > f32::from(*HEIGHT.start()) && pct <= f32::from(*HEIGHT.end())).then_some((ratio, pct as u16))
        })
        .collect()
}

/// The shape the slider takes at `pct`: the nearest of `stops` within reach, with its place on
/// the slider. `skip` leaves one shape out, so a key press can step off the shape it is on.
pub fn snap(pct: u16, stops: &[(CardRatio, u16)], skip: Option<CardRatio>) -> Option<(CardRatio, u16)> {
    stops.iter().copied().filter(|(ratio, at)| Some(*ratio) != skip && at.abs_diff(pct) <= SNAP).min_by_key(|(_, at)| at.abs_diff(pct))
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
        CardStyle { height_pct, gap_pct, ..CardStyle::DEFAULT }
    }

    #[test]
    fn the_default_style_changes_nothing() {
        let default = CardStyle::of(&Settings::default());
        assert_eq!(default, CardStyle::DEFAULT);
        assert_eq!((default.height(168.0, 440.0), default.gap(20.0), CardStyle::blurb_rows(168.0, 168.0)), (168.0, 20.0, 1));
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
            let height = style(pct, 100).height(160.0, 440.0);
            let rows = CardStyle::blurb_rows(160.0, height);
            assert!(rows >= last && rows <= BLURB_ROWS_MAX);
            // The lines added fit in the height added.
            assert!(CardStyle::blurb_extra(rows) <= height - 160.0);
            last = rows;
        }
        assert!(last > 1);
    }

    #[test]
    fn saved_values_outside_the_ranges_are_brought_inside() {
        let odd = CardRatio { w: 0, h: 7 };
        let settings = Settings { card_height_pct: 9000, card_gap_pct: 9000, card_ratio: Some(odd), ..Default::default() };
        let style = CardStyle::of(&settings);
        assert!(HEIGHT.contains(&style.height_pct) && GAP.contains(&style.gap_pct));
        assert_eq!(style.ratio, None, "a shape that is not offered is not used");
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

    #[test]
    fn a_locked_shape_follows_the_width_and_never_goes_under_the_cards_own_height() {
        let square = CardStyle { ratio: Some(CardRatio::SQUARE), ..CardStyle::DEFAULT };
        for width in [362.0, 440.0, 670.0] {
            assert_eq!(square.height(168.0, width), width, "square at {width}");
        }
        // A shape too wide for the card's content keeps the content's height.
        let wide = CardStyle { ratio: Some(CardRatio { w: 2, h: 1 }), ..CardStyle::DEFAULT };
        assert_eq!(wide.height(196.0, 362.0), 196.0);
        let tall = CardStyle { ratio: Some(CardRatio { w: 4, h: 5 }), ..CardStyle::DEFAULT };
        assert!(tall.height(168.0, 440.0) > square.height(168.0, 440.0));
    }

    #[test]
    fn the_slider_takes_a_shape_it_comes_near_and_a_key_press_steps_off_it() {
        let stops = stops(168.0, 440.0);
        let &(ratio, at) = stops.iter().find(|(ratio, _)| *ratio == CardRatio::SQUARE).expect("square is in reach at this width");
        // The stop is where the percentage gives the shape's own height.
        let by_pct = style(at, 100).height(168.0, 440.0);
        assert!((by_pct - ratio.height(440.0)).abs() <= 1.0, "{by_pct}");
        assert_eq!(snap(at + SNAP, &stops, None), Some((ratio, at)));
        assert_eq!(snap(at - SNAP, &stops, None), Some((ratio, at)));
        assert_ne!(snap(at + SNAP + 1, &stops, None).map(|(ratio, _)| ratio), Some(CardRatio::SQUARE));
        // From the shape, a step that lands inside its reach still leaves it.
        assert_eq!(snap(at - 2, &stops, Some(ratio)), None);
        // Every stop is inside the slider, in the order of the shapes, widest (shortest) first.
        assert!(stops.iter().all(|(_, at)| HEIGHT.contains(at)));
        assert!(stops.windows(2).all(|pair| pair[0].1 < pair[1].1));
    }

    #[test]
    fn a_wider_card_reaches_fewer_tall_shapes() {
        // 4:5 of a 670 wide card is past the end of the slider; of a 362 wide one it is not.
        let tall = CardRatio { w: 4, h: 5 };
        assert!(stops(196.0, 362.0).iter().any(|(ratio, _)| *ratio == tall));
        assert!(!stops(196.0, 670.0).iter().any(|(ratio, _)| *ratio == tall));
    }
}
