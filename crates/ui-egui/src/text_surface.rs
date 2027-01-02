//! Text that reads on whatever is painted under it, for a theme with surfaces too far apart for one
//! text colour (white cards on a black page: [`Tokens::apart`]).
//!
//! The launcher draws its text in a few colours shared by every surface. Moving the surfaces until one
//! colour reads on them all changed the page, the header and the buttons with the card colour, picked
//! or not. So the surfaces stay, and the finished frame is gone over once: each text or line icon in one
//! of the shared text colours is moved until it reads on the fill painted under it.
//!
//! Invariants:
//! - Only the shared text colours are changed. A colour chosen for its own fill (a button's label), an
//!   app's own colours, its icon and pictures stay, and so does a text colour kept as picked (Exact colors).
//! - Text over a picture stays as it is: what is under it is not one colour.
//! - A theme whose text reads everywhere costs one lookup a frame.

use std::collections::HashMap;
use std::sync::Arc;

use egui::emath::TSTransform;
use egui::epaint::text::PlacedRow;
use egui::epaint::{ClippedShape, ColorMode, PathShape, TextShape};
use egui::{Color32, Pos2, Rect, Shape};

use crate::theme::Tokens;
use crate::theme_map::{readable, text_colors, with_readable_text};

/// Fades less than this are not looked at: nobody reads text that faint.
const LEAST_ALPHA: u8 = 40;
/// How far a faded colour can be from the one it was faded from, in steps of a channel.
const ROUNDING: u8 = 6;

/// The pass over each finished frame, as an egui plugin.
pub(crate) struct TextSurface;

impl egui::Plugin for TextSurface {
    fn debug_name(&self) -> &'static str {
        "launcher-text-surface"
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let t = Tokens::get(ctx);
        if t.apart {
            Pass::new(&t).shapes(&mut output.shapes);
        }
    }
}

/// Whether a picture tinted `tint` is drawn in its own colours, faded or not.
fn is_untinted(tint: Color32) -> bool {
    [tint.r(), tint.g(), tint.b()] == [tint.a(); 3]
}

struct Pass {
    /// The text colours to fit.
    texts: Vec<Color32>,
    /// The colours of borders and dividers: a line in one of these is not an icon's, also where a person
    /// picked one colour for borders and text.
    lines: [Color32; 4],
    page: Color32,
    /// What was painted so far, in order. `None` is a picture.
    painted: Vec<(Rect, Option<Color32>)>,
    /// Scratch buffer for translucent layers collected in [`Self::under`].
    over: Vec<Color32>,
    fitted: HashMap<(Color32, Color32), Color32>,
}

impl Pass {
    fn new(t: &Tokens) -> Self {
        let is_kept =
            |color: Color32| (t.kept.text && (color == t.ink || color == t.ink_strong)) || (t.kept.muted && (color == t.muted || color == t.faint));
        let mut texts = Vec::new();
        let mut push_shared = |mut t: Tokens| {
            let muted = t.muted;
            for color in text_colors(&mut t).map(|color| *color).into_iter().chain([muted]) {
                if !is_kept(color) && !texts.contains(&color) {
                    texts.push(color);
                }
            }
        };
        push_shared(*t);
        // A prompt has its text as if no colour were kept.
        if t.kept.text || t.kept.muted {
            push_shared(with_readable_text(*t));
        }
        Self {
            texts,
            lines: [t.line, t.line_strong, t.table_divider, t.hover_border],
            page: t.bg,
            painted: Vec::new(),
            over: Vec::new(),
            fitted: HashMap::new(),
        }
    }

    fn shapes(&mut self, shapes: &mut [ClippedShape]) {
        for clipped in shapes {
            self.shape(&mut clipped.shape, clipped.clip_rect, clipped.transform_after_tessellation);
        }
    }

    fn push_painted(&mut self, rect: Rect, fill: Option<Color32>) {
        if !rect.is_negative() {
            self.painted.push((rect, fill));
        }
    }

    /// `to` is where the shape is moved after it is tessellated; `clip` is in the window's own points.
    fn shape(&mut self, shape: &mut Shape, clip: Rect, to: TSTransform) {
        match shape {
            Shape::Vec(shapes) => shapes.iter_mut().for_each(|shape| self.shape(shape, clip, to)),
            Shape::PaintChunk(shapes) => {
                for inner in Arc::make_mut(shapes) {
                    self.shape(&mut inner.shape, clip.intersect(to * inner.clip_rect), to * inner.transform_after_tessellation);
                }
            }
            Shape::Rect(rect) if rect.brush.is_some() => {
                // A line icon is a picture tinted in a text colour. Any other picture hides what is under
                // it, an app's icon among them: that one is tinted white, which no text colour is.
                if !is_untinted(rect.fill) && self.is_text(rect.fill) {
                    rect.fill = self.fit(rect.fill, to * rect.rect.center());
                } else {
                    self.push_painted((to * rect.rect).intersect(clip), None);
                }
            }
            Shape::Rect(rect) if rect.fill.a() > 0 && rect.blur_width == 0.0 => {
                self.push_painted((to * rect.rect).intersect(clip), Some(rect.fill));
            }
            Shape::Mesh(mesh) => self.push_painted((to * mesh.calc_bounds()).intersect(clip), None),
            Shape::LineSegment { points, stroke } if !self.lines.contains(&stroke.color) => {
                stroke.color = self.fit(stroke.color, to * points[0].lerp(points[1], 0.5));
            }
            Shape::Path(path) => self.path(path, to),
            Shape::Text(text) => self.text(text, to),
            _ => {}
        }
    }

    fn path(&mut self, path: &mut PathShape, to: TSTransform) {
        let fill_is_text = self.is_text(path.fill);
        let stroke_is_text = matches!(path.stroke.color, ColorMode::Solid(color) if !self.lines.contains(&color) && self.is_text(color));
        if !fill_is_text && !stroke_is_text {
            return;
        }
        let Some(on) = self.under(to * Rect::from_points(&path.points).center()) else { return };
        if fill_is_text {
            path.fill = self.fit_on(path.fill, on);
        }
        if let ColorMode::Solid(color) = &mut path.stroke.color
            && stroke_is_text
        {
            *color = self.fit_on(*color, on);
        }
    }

    fn text(&mut self, text: &mut TextShape, to: TSTransform) {
        let at = to * text.visual_bounding_rect().center();
        let Some(on) = self.under(at) else { return };
        text.fallback_color = self.fit_on(text.fallback_color, on);
        if let Some(color) = text.override_text_color {
            text.override_text_color = Some(self.fit_on(color, on));
            return;
        }
        let Some(first) = text.galley.rows.iter().position(|row| self.row_changes(row, on)) else {
            return;
        };
        let mut last = None;
        for (i, row) in Arc::make_mut(&mut text.galley).rows.iter_mut().skip(first).enumerate() {
            if i == 0 || self.row_changes(row, on) {
                self.fit_row(row, on, &mut last);
            }
        }
    }

    fn row_changes(&mut self, row: &PlacedRow, on: Color32) -> bool {
        let mut last = None;
        row.visuals.mesh.vertices.iter().any(|vertex| {
            let color = vertex.color;
            if color == Color32::PLACEHOLDER || last == Some(color) {
                return false;
            }
            if self.fit_on(color, on) != color {
                return true;
            }
            last = Some(color);
            false
        })
    }

    fn fit_row(&mut self, row: &mut PlacedRow, on: Color32, last: &mut Option<(Color32, Color32)>) {
        for vertex in &mut Arc::make_mut(&mut row.row).visuals.mesh.vertices {
            let color = vertex.color;
            if color == Color32::PLACEHOLDER {
                continue;
            }
            vertex.color = match *last {
                Some((from, to)) if from == color => to,
                _ => {
                    let to = self.fit_on(color, on);
                    *last = Some((color, to));
                    to
                }
            };
        }
    }

    fn is_text(&self, color: Color32) -> bool {
        self.shared(color).is_some()
    }

    /// The shared text colour `color` is, or was before it was faded.
    fn shared(&self, color: Color32) -> Option<Color32> {
        if color.a() == 255 {
            return self.texts.contains(&color).then_some(color);
        }
        if color.a() < LEAST_ALPHA {
            return None;
        }
        let [r, g, b, _] = color.to_srgba_unmultiplied();
        let near = |text: &&Color32| [(text.r(), r), (text.g(), g), (text.b(), b)].iter().all(|(a, b)| a.abs_diff(*b) <= ROUNDING);
        self.texts.iter().find(near).copied()
    }

    fn fit_shared(&mut self, text: Color32, color: Color32, on: Color32) -> Color32 {
        let fitted = *self.fitted.entry((text, on)).or_insert_with(|| readable(text, on));
        if fitted == text { color } else { fitted.gamma_multiply_u8(color.a()) }
    }

    /// `color`, moved until it reads on `on` if it is a shared text colour.
    fn fit_on(&mut self, color: Color32, on: Color32) -> Color32 {
        let Some(text) = self.shared(color) else { return color };
        self.fit_shared(text, color, on)
    }

    /// `color`, moved until it reads on what is under `at` if it is a shared text colour.
    fn fit(&mut self, color: Color32, at: Pos2) -> Color32 {
        let Some(text) = self.shared(color) else { return color };
        let Some(on) = self.under(at) else { return color };
        self.fit_shared(text, color, on)
    }

    /// The colour painted at `at` so far, or `None` for a picture.
    fn under(&mut self, at: Pos2) -> Option<Color32> {
        self.over.clear();
        let mut base = self.page;
        for (_, fill) in self.painted.iter().rev().filter(|(rect, _)| rect.contains(at)) {
            let fill = (*fill)?;
            if fill.a() == 255 {
                base = fill;
                break;
            }
            self.over.push(fill);
        }
        Some(self.over.iter().rev().fold(base, |under, &fill| under.blend(fill)))
    }
}

/// `color` as text in `t` is painted on `on`.
#[cfg(test)]
pub(crate) fn painted_on(t: &Tokens, color: Color32, on: Color32) -> Color32 {
    let mut pass = Pass::new(t);
    pass.painted.push((Rect::EVERYTHING, Some(on)));
    if t.apart { pass.fit(color, Pos2::ZERO) } else { color }
}

#[cfg(test)]
#[path = "text_surface_tests.rs"]
mod tests;
