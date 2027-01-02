//! Card options (Settings > Appearance > Theme, Cards): the shape of the cards of the Apps and Nightly
//! grids, how far apart they sit, and whether a card takes its app's colour under the pointer.
//! Together they bring back the card grid the launcher had before the design system: tall cards
//! that share their edges and light up in the app's colour.
//!
//! Card height is one slider with three fixed points: 0 is the card's own shape, 50 is a square,
//! and 100 is the card's own shape turned on its side (as tall for its width as it was wide for
//! its height). Anything between is the person's choice. The height comes from the card's width,
//! so a square stays a square at every window size.
//!
//! As with `density.rs`, the setting is applied in one place: [`set`] stores the [`CardStyle`] on
//! the egui context each frame, and the two grids read it with [`CardStyle::get`]. Other card
//! grids (Fonts, Extensions) keep their own size and gap. `card_parts::CardGeometry` lays a
//! taller card's parts out so they use the room.
//!
//! Invariants: a context that was never given a style draws the cards as before
//! ([`CardStyle::DEFAULT`]); a card is never shorter than its own height, so its text and buttons
//! always fit; a gap of 0 % overlaps neighbours by the hairline's width, so two cards share one
//! line instead of drawing two; the hover colour is paint only, so it never moves or resizes
//! anything a click can land on.

use egui::{Color32, Context, Rect, Ui, vec2};

use crate::settings::Settings;
use crate::theme::Tokens;

/// The Card height setting's range: 0 the card's own shape, [`SQUARE`] a square, 100 the card's
/// own shape turned on its side.
pub const SHAPE: std::ops::RangeInclusive<u16> = 0..=100;
/// Where on [`SHAPE`] the cards are square.
pub const SQUARE: u16 = 50;
/// The Card gap setting's range, in percent of the grid's own gap. 0 joins the cards.
pub const GAP: std::ops::RangeInclusive<u16> = 0..=200;

/// The width of a card's edge, which joined cards share.
const HAIRLINE: f32 = 1.0;
/// The hover rule along a card's top edge, and how far the icon rises.
const RULE_H: f32 = 2.0;
const ICON_LIFT: f32 = 4.0;
/// How much of the app's colour washes over a card under the pointer.
const WASH: f32 = 0.06;

/// How the parts of an Apps card are arranged (Customize > Cards > Card style).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CardLook {
    /// The card the launcher had before the design system (`card_classic`): the version and the
    /// repository link along the top, and Pin and the menu in the row of actions.
    Classic,
    /// The design system's card: the icon and the texts, the "…" button in the corner. Also what
    /// a style this launcher does not know reads as.
    #[default]
    #[serde(other)]
    Modern,
}

impl CardLook {
    pub const ALL: [Self; 2] = [Self::Modern, Self::Classic];

    pub fn label(self) -> &'static str {
        match self {
            Self::Modern => crate::i18n::t("Modern"),
            Self::Classic => crate::i18n::t("Classic"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardStyle {
    pub look: CardLook,
    pub shape_pct: u16,
    pub gap_pct: u16,
    pub colour_hover: bool,
    /// Minimal cards: only the icon, the name and the buttons, with no description and no
    /// publisher or version line (the Compact cards switch; Jeremy, 18/12/2026, from a request
    /// for a view "where you only see the logos, buttons and app name"). The table and the
    /// details page still give the rest. It is its own switch, not Density's Compact: Compact
    /// keeps every text and only tightens the room around it. A Classic card keeps its top strip,
    /// with the version or build and the repository link: the strip is what makes the card
    /// Classic, and the switch's help says so while the style is Classic.
    pub minimal: bool,
}

impl CardStyle {
    pub const DEFAULT: Self = Self { look: CardLook::Modern, shape_pct: 0, gap_pct: 100, colour_hover: false, minimal: false };

    /// The style `settings` asks for, each value inside its range.
    pub fn of(settings: &Settings) -> Self {
        Self::of_layout(&crate::theme_layout::ThemeLayout::of(settings))
    }

    /// The style of a theme's card layout, each value inside its range: the saved one, or the
    /// Theme page's draft while it has one.
    pub fn of_layout(layout: &crate::theme_layout::ThemeLayout) -> Self {
        Self {
            look: layout.card_look,
            shape_pct: layout.card_shape_pct.min(*SHAPE.end()),
            gap_pct: layout.card_gap_pct.clamp(*GAP.start(), *GAP.end()),
            colour_hover: layout.card_colour_hover,
            minimal: layout.card_minimal,
        }
    }

    /// The style of this context: [`Self::DEFAULT`] until [`set`] says otherwise.
    pub fn get(ctx: &Context) -> Self {
        ctx.data(|data| data.get_temp(id())).unwrap_or(Self::DEFAULT)
    }

    /// The height of a card `width` wide, where `base` is its own height: `base` at 0, `width` at
    /// [`SQUARE`], and at 100 the height that makes it as tall for its width as it was wide for
    /// its height. Even steps between. Never less than `base`.
    pub fn height(&self, base: f32, width: f32) -> f32 {
        if base <= 0.0 {
            return base;
        }
        // A card already taller than wide has no square above its own height.
        let square = width.max(base);
        let turned = square * square / base;
        let (from, to, part) = if self.shape_pct <= SQUARE {
            (base, square, f32::from(self.shape_pct) / f32::from(SQUARE))
        } else {
            (square, turned, f32::from(self.shape_pct.min(*SHAPE.end()) - SQUARE) / f32::from(*SHAPE.end() - SQUARE))
        };
        egui::lerp(from..=to, part).round()
    }

    /// The gap between two cards, where `base` is the grid's own gap. At 0 % it is negative:
    /// neighbours overlap by their edge and share it.
    pub fn gap(&self, base: f32) -> f32 {
        if self.gap_pct == 0 { -HAIRLINE } else { (base * f32::from(self.gap_pct) / 100.0).round().max(1.0) }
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
        accent_shapes(t, rect, colour, lit, lit)
    }
}

/// A box at `rect` marked in `colour`, as a card under the pointer is: a faint wash (`wash` times
/// the hover's own) and a rule along the top edge, `rule` of its length from the left.
pub fn accent_shapes(t: &Tokens, rect: Rect, colour: Color32, wash: f32, rule: f32) -> Vec<egui::Shape> {
    let inside = rect.shrink(HAIRLINE);
    let corner = crate::theme_shape::corner((t.shape.panel - HAIRLINE).max(0.0), inside);
    // The rule keeps to the flat of the top edge, clear of a theme's round corners.
    let flat = inside.shrink2(vec2(f32::from(corner.nw), 0.0));
    let rule = Rect::from_min_size(flat.min, vec2(flat.width() * rule.clamp(0.0, 1.0), RULE_H));
    vec![egui::Shape::rect_filled(inside, corner, crate::theme::tint(colour, WASH * wash)), egui::Shape::rect_filled(rule, 0.0, colour)]
}

/// The darkest and the lightest a card's `surface` gets under the pointer, whatever the app's
/// colour: what reads on both reads on the card at rest and at any point of its colour hover.
pub(crate) fn washed_surfaces(surface: Color32) -> [Color32; 2] {
    [Color32::BLACK, Color32::WHITE].map(|colour| surface.blend(crate::theme::tint(colour, WASH)))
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

    fn shape(shape_pct: u16) -> CardStyle {
        CardStyle { shape_pct, ..CardStyle::DEFAULT }
    }

    fn gap(gap_pct: u16) -> CardStyle {
        CardStyle { gap_pct, ..CardStyle::DEFAULT }
    }

    #[test]
    fn the_default_style_changes_nothing() {
        let default = CardStyle::of(&Settings::default());
        assert_eq!(default, CardStyle::DEFAULT);
        assert_eq!((default.height(168.0, 440.0), default.gap(20.0)), (168.0, 20.0));
    }

    #[test]
    fn a_gap_of_zero_joins_cards_on_one_edge_and_any_other_gap_keeps_them_apart() {
        assert!(gap(0).gap(20.0) < 0.0, "neighbours overlap by their edge");
        for pct in 1..=*GAP.end() {
            assert!(gap(pct).gap(20.0) >= 1.0, "{pct}% leaves a gap");
        }
        assert!(gap(200).gap(20.0) > gap(100).gap(20.0));
    }

    #[test]
    fn the_slider_has_the_cards_own_shape_a_square_and_the_shape_turned_on_its_side() {
        for (base, width) in [(168.0_f32, 440.0_f32), (196.0, 670.0), (160.0, 362.0)] {
            assert_eq!(shape(0).height(base, width), base);
            assert_eq!(shape(SQUARE).height(base, width), width, "square at {width}");
            // Turned on its side: height to width is what width to height was.
            let turned = shape(100).height(base, width);
            assert!((turned / width - width / base).abs() < 0.01, "{turned} for {width} by {base}");
        }
    }

    #[test]
    fn every_step_of_the_slider_makes_the_card_taller() {
        let heights: Vec<f32> = SHAPE.map(|pct| shape(pct).height(168.0, 440.0)).collect();
        assert!(heights.windows(2).all(|pair| pair[1] > pair[0]), "{heights:?}");
    }

    #[test]
    fn a_card_already_taller_than_wide_never_gets_shorter() {
        for pct in SHAPE {
            assert!(shape(pct).height(300.0, 200.0) >= 300.0);
        }
    }

    #[test]
    fn saved_values_outside_the_ranges_are_brought_inside() {
        let style = CardStyle::of(&Settings { card_shape_pct: 9000, card_gap_pct: 9000, ..Default::default() });
        assert!(SHAPE.contains(&style.shape_pct) && GAP.contains(&style.gap_pct));
    }

    #[test]
    fn minimal_cards_are_their_own_switch_and_not_density() {
        assert!(CardStyle::of(&Settings { card_minimal: true, ..Default::default() }).minimal);
        assert!(!CardStyle::of(&Settings { compact_density: true, ..Default::default() }).minimal);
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
