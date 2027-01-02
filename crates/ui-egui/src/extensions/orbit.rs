//! The geometry of the featured stage: cover cards standing on an arc, as if on the outside of a
//! wide drum seen from the front. The card at offset 0 faces the viewer; the cards beside it are
//! turned away and stand further back, so they are narrower, shorter at their far edge, and fade
//! out before the arc runs off the stage.
//!
//! Only the front card has a foot with its name. A card beside it is its cover alone, so its edge
//! lies on the picture's own edges; the foot grows as a card comes to the front (`near`). The
//! eye is level with the middle of the covers, not of cover and foot, so a turned cover's top and
//! bottom edges slope by the same amount.
//!
//! Everything here is a pure function of a card's offset from the front (`d`, in cards, negative
//! to the left), so the stage can glide by changing one number. Invariants: the card at offset 0
//! is drawn at exactly `card` size plus its foot, the arc is mirrored left to right, and a card
//! past `GONE` is not drawn at all.
use egui::{Color32, Pos2, Rect, Vec2, pos2, vec2};

/// The height of the foot under a card's cover, where its name stands.
pub(super) const FOOT: f32 = 40.0;
/// How many places each side of the front may show a card.
pub(super) const REACH: i64 = 2;
/// The angle between neighbouring cards, in radians.
const STEP: f32 = 0.42;
/// How far the viewer stands from the front card, in card widths.
const EYE: f32 = 3.0;
/// The air between neighbouring cards, as a share of the drum's radius.
const AIR: f32 = 1.04;
/// A card is cut into this many upright strips, so its cover turns without a seam.
const COLUMNS: usize = 12;
/// A card is whole up to `CLEAR` places from the front and gone at `GONE`.
const CLEAR: f32 = 1.25;
const GONE: f32 = 2.3;
/// A cover's proportions, as on craft.ing's cards.
const ASPECT: f32 = 1.6;

/// How much of a card at offset `d` shows: 1 near the front, 0 where the arc leaves the stage.
pub(super) fn alpha(d: f32) -> f32 {
    ((GONE - d.abs()) / (GONE - CLEAR)).clamp(0.0, 1.0)
}

/// How much of its foot a card at offset `d` has: all of it at the front, none one place away.
pub(super) fn near(d: f32) -> f32 {
    (1.0 - d.abs()).clamp(0.0, 1.0)
}

/// What a card is painted with.
pub(super) struct Face {
    /// The cover, once it is loaded. Without one only the card's surface is painted.
    pub texture: Option<egui::load::SizedTexture>,
    pub fill: Color32,
    pub edge: egui::Stroke,
    /// The line between the cover and the foot.
    pub rule: egui::Stroke,
    pub alpha: f32,
}

/// The arc: where its front card's middle is, and that card's cover size.
pub(super) struct Orbit {
    pub centre: Pos2,
    pub card: Vec2,
}

impl Orbit {
    /// The cover size that lets the arc fill a stage `width` wide without leaving it.
    pub(super) fn card_for(width: f32) -> Vec2 {
        let wide = (width / 3.3).clamp(200.0, 480.0).round();
        vec2(wide, (wide / ASPECT).round())
    }

    /// Where the upright line at `u` (0 at the card's left edge, 1 at its right) of the card at
    /// offset `d` stands on screen, and how large things are drawn there (1 at the front).
    fn column(&self, d: f32, u: f32) -> (f32, f32) {
        let radius = self.card.x / (2.0 * (STEP / 2.0).tan()) * AIR;
        let (sin, cos) = (d * STEP).sin_cos();
        let along = (u - 0.5) * self.card.x;
        let across = radius * sin + along * cos;
        let depth = radius * (1.0 - cos) + along * sin;
        let eye = EYE * self.card.x;
        let scale = eye / (eye + depth).max(1.0);
        (self.centre.x + across * scale, scale)
    }

    /// How far apart the middles of the front card and the card beside it stand on screen: the
    /// distance a drag covers to turn the stage by one place.
    pub(super) fn pitch(&self) -> f32 {
        self.column(1.0, 0.5).0 - self.centre.x
    }

    /// Where the card at offset `d` has its top, the line between cover and foot, and its bottom,
    /// on an upright line drawn at `scale`. The cover is centred on the eye's level.
    fn rows(&self, d: f32, scale: f32) -> (f32, f32, f32) {
        let level = self.centre.y - FOOT / 2.0;
        let half = self.card.y / 2.0 * scale;
        (level - half, level + half, level + half + FOOT * near(d) * scale)
    }

    /// The upright rectangle around the card at offset `d`.
    pub(super) fn bounds(&self, d: f32) -> Rect {
        let (left, one) = self.column(d, 0.0);
        let (right, other) = self.column(d, 1.0);
        let (top, _, bottom) = self.rows(d, one.max(other));
        Rect::from_min_max(pos2(left, top), pos2(right, bottom))
    }

    /// The card at offset `d` as two upright rectangles, at the size of its far edge so they stay
    /// inside the turned card: its cover and its foot. For what is drawn flat on a card (its name,
    /// a stand-in picture).
    pub(super) fn flat(&self, d: f32) -> (Rect, Rect) {
        let ((left, one), (right, other)) = (self.column(d, 0.0), self.column(d, 1.0));
        let (top, split, bottom) = self.rows(d, one.min(other));
        (Rect::from_min_max(pos2(left, top), pos2(right, split)), Rect::from_min_max(pos2(left, split), pos2(right, bottom)))
    }

    /// Paints the card at offset `d`: its surface, its cover cropped to the card's proportions,
    /// the line over its foot while it has one, and its edge.
    pub(super) fn paint(&self, painter: &egui::Painter, d: f32, face: &Face) {
        let fill = face.fill.gamma_multiply(face.alpha);
        let tint = Color32::WHITE.gamma_multiply(face.alpha);
        // The middle of the cover, as much of it as the card's proportions hold.
        let crop = face.texture.map_or(Vec2::splat(1.0), |texture| {
            let own = texture.size.x / texture.size.y.max(1.0);
            if own > ASPECT { vec2(ASPECT / own, 1.0) } else { vec2(1.0, own / ASPECT) }
        });
        let mut surface = egui::Mesh::default();
        let mut cover = face.texture.map(|texture| egui::Mesh::with_texture(texture.id));
        let (mut upper, mut lower) = (Vec::with_capacity(COLUMNS + 1), Vec::with_capacity(COLUMNS + 1));
        let mut middle = Vec::with_capacity(COLUMNS + 1);
        for column in 0..=COLUMNS {
            let u = column as f32 / COLUMNS as f32;
            let (x, scale) = self.column(d, u);
            let (top, split, bottom) = self.rows(d, scale);
            surface.colored_vertex(pos2(x, top), fill);
            surface.colored_vertex(pos2(x, bottom), fill);
            if let Some(cover) = &mut cover {
                let across = 0.5 + (u - 0.5) * crop.x;
                cover.vertices.push(egui::epaint::Vertex { pos: pos2(x, top), uv: pos2(across, 0.5 - crop.y / 2.0), color: tint });
                cover.vertices.push(egui::epaint::Vertex { pos: pos2(x, split), uv: pos2(across, 0.5 + crop.y / 2.0), color: tint });
            }
            if column > 0 {
                let at = (column as u32 - 1) * 2;
                for mesh in std::iter::once(&mut surface).chain(cover.as_mut()) {
                    mesh.add_triangle(at, at + 1, at + 2);
                    mesh.add_triangle(at + 1, at + 3, at + 2);
                }
            }
            upper.push(pos2(x, top));
            middle.push(pos2(x, split));
            lower.push(pos2(x, bottom));
        }
        painter.add(egui::Shape::mesh(surface));
        if let Some(cover) = cover {
            painter.add(egui::Shape::mesh(cover));
        }
        let foot = near(d) * face.alpha;
        if foot > 0.0 {
            painter.add(egui::Shape::line(middle, egui::Stroke::new(face.rule.width, face.rule.color.gamma_multiply(foot))));
        }
        upper.extend(lower.into_iter().rev());
        let edge = egui::Stroke::new(face.edge.width, face.edge.color.gamma_multiply(face.alpha));
        painter.add(egui::Shape::closed_line(upper, edge));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orbit(width: f32) -> Orbit {
        Orbit { centre: pos2(width / 2.0, 200.0), card: Orbit::card_for(width) }
    }

    #[test]
    fn the_front_card_is_the_largest_and_the_arc_is_mirrored() {
        let orbit = orbit(1600.0);
        let (front, left, right) = (orbit.bounds(0.0), orbit.bounds(-1.0), orbit.bounds(1.0));
        assert!((front.width() - orbit.card.x).abs() < 0.5 && (front.height() - (orbit.card.y + FOOT)).abs() < 0.5);
        assert!(right.width() < front.width() && orbit.bounds(2.0).width() < right.width(), "a card further round is narrower");
        assert!(right.left() > front.right() && left.right() < front.left(), "neighbours stand clear of the front card");
        assert!((left.width() - right.width()).abs() < 0.5 && (front.center().x - left.left() - (right.right() - front.center().x)).abs() < 0.5);
    }

    #[test]
    fn a_card_beside_the_front_is_its_cover_alone_and_slopes_evenly() {
        let orbit = orbit(1600.0);
        let (cover, foot) = orbit.flat(0.0);
        assert!((foot.height() - FOOT).abs() < 0.5 && (cover.height() - orbit.card.y).abs() < 0.5, "the front card has its foot");
        assert!(orbit.flat(0.5).1.height() < foot.height() && orbit.flat(0.5).1.height() > 0.0, "the foot shrinks on the way round");
        for d in [-2.0, -1.0, 1.0, 2.0] {
            assert!(orbit.flat(d).1.height() < 0.01, "no foot at offset {d}");
        }
        // The near and far edges of a turned cover are centred on one level: the front cover's.
        let level = cover.center().y;
        for scale in [orbit.column(1.0, 0.0).1, orbit.column(1.0, 1.0).1] {
            let (top, split, _) = orbit.rows(1.0, scale);
            assert!(((top + split) / 2.0 - level).abs() < 0.01);
        }
    }

    #[test]
    fn the_arc_stays_on_the_stage_at_every_page_width() {
        for width in [760.0, 900.0, 1280.0, 1627.0, 2400.0] {
            let orbit = orbit(width);
            for d in [-2.5, -2.0, -1.0, 1.0, 2.0, 2.5] {
                let bounds = orbit.bounds(d);
                assert!(alpha(d) == 0.0 || (bounds.left() >= 0.0 && bounds.right() <= width), "offset {d} at width {width}: {bounds:?}");
            }
        }
    }

    #[test]
    fn a_card_fades_as_it_leaves_the_front_and_is_gone_before_the_last_place() {
        assert!(alpha(0.0) == 1.0 && alpha(1.0) == 1.0, "the front card and its neighbours are whole");
        assert!(alpha(2.0) < alpha(1.5) && alpha(2.0) > 0.0);
        assert_eq!(alpha(REACH as f32 + 0.5), 0.0, "a card is gone before it changes sides");
    }
}
