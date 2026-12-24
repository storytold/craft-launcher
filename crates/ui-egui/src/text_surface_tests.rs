//! Text is fitted to what is under it, and nothing else in the frame changes.

use egui::{Color32, Rect, Shape, pos2, vec2};

use super::*;
use crate::theme_map::Kept;

/// White cards on a black page: the text is drawn for neither.
fn tokens() -> Tokens {
    let grey = Color32::from_gray(0x90);
    Tokens { apart: true, bg: Color32::BLACK, surface: Color32::WHITE, ink: grey, ink_strong: grey, muted: grey, faint: grey, ..Tokens::DARK }
}

fn line(at: egui::Pos2, color: Color32) -> Shape {
    Shape::line_segment([at, at + vec2(4.0, 0.0)], egui::Stroke::new(1.0, color))
}

/// The colours of the lines in `shapes` after the pass.
fn passed(t: &Tokens, shapes: Vec<Shape>) -> Vec<Color32> {
    let clip = Rect::EVERYTHING;
    let mut shapes: Vec<ClippedShape> = shapes.into_iter().map(|shape| ClippedShape::new(clip, shape)).collect();
    Pass::new(t).shapes(&mut shapes);
    shapes.iter().filter_map(|clipped| if let Shape::LineSegment { stroke, .. } = &clipped.shape { Some(stroke.color) } else { None }).collect()
}

/// A shape egui moves after laying it out (a scrolled list drawn again) is looked at where it ends up.
#[test]
fn a_moved_shape_is_fitted_where_it_ends_up() {
    let t = tokens();
    let card = Rect::from_min_size(pos2(100.0, 0.0), vec2(100.0, 100.0));
    let mut moved = ClippedShape::new(Rect::EVERYTHING, line(pos2(10.0, 50.0), t.ink));
    moved.transform_after_tessellation = TSTransform::from_translation(vec2(140.0, 0.0));
    let mut shapes = [ClippedShape::new(Rect::EVERYTHING, Shape::rect_filled(card, 0.0, Color32::WHITE)), moved];
    Pass::new(&t).shapes(&mut shapes);
    assert!(matches!(&shapes[1].shape, Shape::LineSegment { stroke, .. } if stroke.color != t.ink));
}

/// One text colour is drawn darker on a white card and stays on the black page, a faded one stays as
/// faded, and a colour that is not a text colour, or a text colour kept as picked, is left alone.
#[test]
fn text_is_fitted_to_what_is_painted_under_it() {
    let t = tokens();
    let card = Rect::from_min_size(pos2(100.0, 0.0), vec2(100.0, 100.0));
    let own = Color32::from_rgb(0xff, 0xf0, 0x80);
    let faded = t.ink.gamma_multiply_u8(128);
    let (page, on_card) = (pos2(10.0, 50.0), pos2(150.0, 50.0));
    let frame = || {
        vec![
            line(on_card, t.ink),
            Shape::rect_filled(card, 0.0, Color32::WHITE),
            line(page, t.ink),
            line(on_card, t.ink),
            line(on_card, faded),
            line(on_card, own),
        ]
    };
    let drawn = passed(&t, frame());
    let reads = |color: Color32, on: Color32| craft_theme::contrast_ratio(color.into(), on.into()) >= 4.5;
    assert_eq!((drawn[0], drawn[1]), (t.ink, t.ink), "it reads on the page, where the card was not painted yet");
    assert!(drawn[2] != t.ink && reads(drawn[2], Color32::WHITE), "{:?}", drawn[2]);
    assert!(drawn[3] != faded && drawn[3].a() == faded.a(), "{:?}", drawn[3]);
    assert_eq!(drawn[4], own);
    let kept = Tokens { kept: Kept { text: true, muted: true }, ..t };
    assert_eq!(passed(&kept, frame())[2], t.ink, "kept as picked");
}

/// An app's icon, full or faded, keeps its own colours on any surface, with white picked for the text
/// too, while a line icon in that text colour is still fitted.
#[test]
fn an_apps_icon_is_never_changed() {
    use crate::theme_draft::{Part, copy_named, set_part};
    let theme = crate::theme_suite::own_theme(crate::theme::Palette::ArtCraft).expect("the Modern theme");
    let white = craft_theme::Rgba::rgb(255, 255, 255);
    let copy = copy_named(theme, "Copy").expect("a copy");
    let picked = [Part::Cards, Part::Text, Part::Muted].into_iter().try_fold(copy, |theme, part| set_part(&theme, part, white)).expect("valid");
    let t = crate::theme_suite::tests::drafted(&picked)[0];
    assert!(t.apart);
    let tinted = |tint: Color32| {
        let card = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
        let mut icon = egui::epaint::RectShape::filled(card.shrink(30.0), 0.0, tint);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        icon.brush = Some(Arc::new(egui::epaint::Brush { fill_texture_id: egui::TextureId::User(7), uv }));
        let mut shapes = [Shape::rect_filled(card, 0.0, Color32::WHITE), icon.into()].map(|shape| ClippedShape::new(Rect::EVERYTHING, shape));
        Pass::new(&t).shapes(&mut shapes);
        let Shape::Rect(icon) = &shapes[1].shape else { panic!("the icon is gone") };
        icon.fill
    };
    for alpha in 40..=255 {
        let tint = Color32::WHITE.gamma_multiply_u8(alpha);
        assert_eq!(tinted(tint), tint, "alpha {alpha}");
    }
    for ink in [t.ink, t.muted] {
        assert_ne!(tinted(ink), ink, "a line icon on a white card");
    }
}
