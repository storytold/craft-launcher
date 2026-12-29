//! The corners and edge of the theme shown, as the launcher draws them: Corners and Edges on the
//! Theme page, or a theme made in ThemeCraft.
//!
//! [`Shape`] rides in [`Tokens`] (`t.shape`), so every widget that reads its colours from the theme
//! reads its corners from it too. Buttons take the button radius; fields, cells and small buttons
//! the control radius; menus and popups the surface radius; cards and boxes the panel radius;
//! dialogs the window radius; switches the pill radius. Tags and badges take the small radius.
//!
//! Invariants: the launcher's own themes are square and flat ([`Shape::SQUARE`]), so they draw as
//! they always have. A bevel is drawn inside an element's edge, over its outline, round its
//! corners too, and leaves its size alone. A chosen cell's accent bar keeps to the flat of its
//! bottom edge ([`paint_underline`]).

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use craft_theme::{Edge, ShapeTokens};
use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Stroke, pos2, vec2};

use crate::theme::Tokens;

/// A two-tone edge: `light` on the lit sides (top and left), `dark` on the shaded ones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bevel {
    pub light: Color32,
    pub dark: Color32,
    pub width: f32,
}

/// Corner radii, in points, and the edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Tags, badges and bars.
    pub sm: f32,
    /// Fields, cells, small buttons.
    pub control: f32,
    /// Push buttons.
    pub button: f32,
    /// Menus and popups.
    pub surface: f32,
    /// Cards and boxes on a page.
    pub panel: f32,
    /// Dialogs.
    pub window: f32,
    /// Switches: half their height or more makes a pill.
    pub pill: f32,
    pub bevel: Option<Bevel>,
}

impl Shape {
    /// Square corners and no edge: the launcher's own look.
    pub const SQUARE: Self = Self { sm: 0.0, control: 0.0, button: 0.0, surface: 0.0, panel: 0.0, window: 0.0, pill: 0.0, bevel: None };

    /// The shape a resolved suite theme draws.
    pub fn of(shape: &ShapeTokens) -> Self {
        let r = &shape.radius;
        let color = |c: craft_theme::Rgba| {
            let [red, green, blue, alpha] = c.0;
            Color32::from_rgba_unmultiplied(red, green, blue, alpha)
        };
        let bevel = match shape.edge {
            Edge::Flat => None,
            Edge::Bevel { light, dark, width, .. } => Some(Bevel { light: color(light), dark: color(dark), width }),
        };
        Self { sm: r.sm, control: r.control, button: r.button, surface: r.surface, panel: r.panel, window: r.window, pill: r.pill, bevel }
    }
}

/// `radius` as egui's corner radius, at most `rect`'s half height so a short element turns into a
/// pill rather than overlapping corners.
pub fn corner(radius: f32, rect: Rect) -> CornerRadius {
    let fit = radius.min(rect.height() / 2.0).min(rect.width() / 2.0).max(0.0);
    CornerRadius::same(fit.round().min(255.0) as u8)
}

/// `radius` as egui's corner radius, for a frame whose size is not known yet.
pub fn radius(radius: f32) -> CornerRadius {
    CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8)
}

/// The bevel of `t`'s theme inside `rect`, whose corners are `radius`: lit along the top and left,
/// shaded along the bottom and right, each line following the corners round, so a rounded element
/// or a pill gets an unbroken edge. Nothing for a flat theme.
pub fn paint_bevel(painter: &Painter, rect: Rect, radius: f32, t: &Tokens) {
    let Some(bevel) = t.shape.bevel else { return };
    let (lit, shaded) = bevel_paths(rect, radius, bevel.width);
    painter.add(egui::Shape::line(lit, Stroke::new(bevel.width, bevel.light)));
    painter.add(egui::Shape::line(shaded, Stroke::new(bevel.width, bevel.dark)));
}

/// The bevel's two lines inside `rect` with corners of `radius`: the lit one from halfway round the
/// bottom-left corner, up the left, along the top, to halfway round the top-right corner; the
/// shaded one on from there, round the rest. Each runs `width` wide, just inside the outline.
fn bevel_paths(rect: Rect, radius: f32, width: f32) -> (Vec<Pos2>, Vec<Pos2>) {
    let r = rect.shrink(1.0 + width / 2.0);
    let outer = radius.min(rect.height() / 2.0).min(rect.width() / 2.0).max(0.0);
    let k = (outer - 1.0 - width / 2.0).max(0.0);
    // Each corner's centre, and the angle where its quarter circle starts going clockwise round
    // the element (y points down, so 0 is right and a quarter turn is down).
    let bl = (pos2(r.left() + k, r.bottom() - k), FRAC_PI_2);
    let tl = (pos2(r.left() + k, r.top() + k), PI);
    let tr = (pos2(r.right() - k, r.top() + k), PI + FRAC_PI_2);
    let br = (pos2(r.right() - k, r.bottom() - k), 0.0);
    // Enough points that a curve reads as one; a square corner is a single point.
    let steps = ((k / 3.0).ceil() as usize).clamp(1, 8);
    // The part of a corner's quarter circle from `start` to `end`, as angles into the quarter.
    let arc = |(centre, from): (Pos2, f32), start: f32, end: f32| -> Vec<Pos2> {
        (0..=steps).map(|i| from + start + (end - start) * i as f32 / steps as f32).map(|angle| centre + k * vec2(angle.cos(), angle.sin())).collect()
    };
    let mut lit = [arc(bl, FRAC_PI_4, FRAC_PI_2), arc(tl, 0.0, FRAC_PI_2), arc(tr, 0.0, FRAC_PI_4)].concat();
    let mut shaded = [arc(tr, FRAC_PI_4, FRAC_PI_2), arc(br, 0.0, FRAC_PI_2), arc(bl, 0.0, FRAC_PI_4)].concat();
    // A square corner repeats its point; a line needs each point once.
    for line in [&mut lit, &mut shaded] {
        line.dedup_by(|a, b| a.distance(*b) < 0.01);
    }
    (lit, shaded)
}

/// The house mark for a chosen cell: a 2-point `color` bar along `rect`'s bottom, kept to the flat
/// of that edge, so it never pokes out past rounded corners. A cell too round to have a flat gets a
/// short bar raised inside its curve, so colour is never the only sign. `corner` is how the cell is
/// rounded.
pub fn paint_underline(painter: &Painter, rect: Rect, corner: CornerRadius, color: Color32) {
    if let Some(bar) = underline(rect, corner) {
        painter.rect_filled(bar, 0.0, color);
    }
}

/// Where [`paint_underline`] paints: the bottom 2 points of `rect`, in from each end by that end's
/// bottom corner (at least the 1-point outline). When the corners leave less flat than a bar a
/// third of the cell wide, that bar instead, in the middle and raised until both its ends are
/// inside the curve and its outline. `None` only for a cell too small to hold either.
fn underline(rect: Rect, corner: CornerRadius) -> Option<Rect> {
    let (left, right) = (f32::from(corner.sw).max(1.0), f32::from(corner.se).max(1.0));
    let flat = Rect::from_x_y_ranges(rect.left() + left..=rect.right() - right, rect.bottom() - 2.0..=rect.bottom());
    let radius = left.max(right);
    // The curve inside the 1-point outline, and half the raised bar's width.
    let inner = (radius - 1.0).max(0.0);
    let half = (rect.width().min(rect.height()) / 6.0).min(inner);
    if flat.width() >= 2.0 * half {
        return (flat.width() > 0.0).then_some(flat);
    }
    let lift = radius - (inner * inner - half * half).sqrt();
    let x = rect.center().x;
    let bar = Rect::from_x_y_ranges(x - half..=x + half, rect.bottom() - lift - 2.0..=rect.bottom() - lift);
    (bar.width() > 0.0 && bar.top() > rect.top()).then_some(bar)
}

/// The corner radius of one cell in a joined row of cells: only the row's own outer corners round.
pub fn joined(radius: f32, rect: Rect, first: bool, last: bool) -> CornerRadius {
    let r = corner(radius, rect);
    CornerRadius {
        nw: if first { r.nw } else { 0 },
        sw: if first { r.sw } else { 0 },
        ne: if last { r.ne } else { 0 },
        se: if last { r.se } else { 0 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A radius larger than half an element's height makes a pill, never corners that cross.
    #[test]
    fn a_large_radius_turns_a_short_element_into_a_pill() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(120.0, 20.0));
        let r = corner(40.0, rect);
        assert!(f32::from(r.nw) <= rect.height() / 2.0, "{r:?}");
    }

    /// A rounded bevel runs unbroken round the element: the lit line ends where the shaded one
    /// starts and the other way round, every point inside the element, and round corners bend
    /// where square ones turn at a point.
    #[test]
    fn a_bevel_follows_rounded_corners_unbroken() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(120.0, 36.0));
        for radius in [0.0, 8.0, 40.0] {
            let (lit, shaded) = bevel_paths(rect, radius, 1.0);
            let meets = |a: Option<&Pos2>, b: Option<&Pos2>| a.zip(b).is_some_and(|(a, b)| a.distance(*b) < 0.01);
            assert!(meets(lit.last(), shaded.first()) && meets(shaded.last(), lit.first()), "{radius}: a gap in the edge");
            assert!(lit.iter().chain(&shaded).all(|p| rect.contains(*p)), "{radius}: outside the element");
            // Near the top-left corner, a rounded edge keeps away from the corner point itself.
            let nearest = lit.iter().map(|p| p.distance(rect.left_top())).fold(f32::INFINITY, f32::min);
            assert!((radius > 0.0) == (nearest > 3.0), "{radius}: {nearest}");
        }
    }

    /// A chosen cell's bar stays on the flat of its bottom edge, clear of rounded corners.
    #[test]
    fn an_underline_keeps_clear_of_rounded_corners() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(100.0, 36.0));
        let Some(bar) = underline(rect, CornerRadius { nw: 18, sw: 18, ne: 0, se: 0 }) else { panic!("no bar") };
        assert!(bar.left() >= rect.left() + 18.0 && bar.right() < rect.right() && bar.bottom() <= rect.bottom(), "{bar:?}");
        let Some(square) = underline(rect, CornerRadius::ZERO) else { panic!("no bar") };
        assert!(square.width() > bar.width(), "a square cell's bar runs nearly edge to edge");
    }

    /// A cell rounded into a circle has no flat, and is still marked: a bar inside the curve and
    /// its outline, so the chosen cell differs by more than its colour.
    #[test]
    fn a_round_cell_is_still_marked() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(36.0, 36.0));
        let Some(bar) = underline(rect, CornerRadius::same(18)) else { panic!("a round cell has no mark") };
        assert!(bar.width() > bar.height(), "{bar:?} does not read as a bar");
        for end in [bar.left_bottom(), bar.right_bottom(), bar.left_top(), bar.right_top()] {
            assert!(end.distance(rect.center()) <= 17.01, "{end:?} is on or past the outline");
        }
    }

    /// In a joined row only the outer corners round: the seams between cells stay straight.
    #[test]
    fn joined_cells_round_only_the_row_ends() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(80.0, 32.0));
        let middle = joined(6.0, rect, false, false);
        assert_eq!(middle, CornerRadius::ZERO);
        let first = joined(6.0, rect, true, false);
        assert!(first.nw > 0 && first.ne == 0, "{first:?}");
    }
}
