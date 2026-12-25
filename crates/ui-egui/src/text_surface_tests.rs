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

fn layout_job(job: egui::text::LayoutJob) -> Arc<egui::Galley> {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
    output.textures_delta.clear();
    ctx.fonts_mut(|f| f.layout_job(job))
}

fn text_galley(text: &str, color: Color32) -> Arc<egui::Galley> {
    let format = egui::TextFormat { color, ..Default::default() };
    layout_job(egui::text::LayoutJob::single_section(text.to_owned(), format))
}

fn picture_rect(rect: Rect) -> Shape {
    let mut icon = egui::epaint::RectShape::filled(rect, 0.0, Color32::WHITE);
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    icon.brush = Some(Arc::new(egui::epaint::Brush { fill_texture_id: egui::TextureId::User(9), uv }));
    icon.into()
}

/// Already-readable text (opaque, faded, or over a picture) leaves the shared `Arc<Galley>` intact
/// instead of cloning its mesh on every frame.
#[test]
fn already_readable_text_does_not_clone_shared_galley() {
    let t = tokens();
    let faded = t.ink.gamma_multiply_u8(128);
    let opaque_galley = text_galley("Readable on page", t.ink);
    let faded_galley = text_galley("Faded on page", faded);
    let picture_galley = text_galley("Over picture", t.ink);
    for (galley, expected) in [(&opaque_galley, t.ink), (&faded_galley, faded), (&picture_galley, t.ink)] {
        assert!(!galley.rows.is_empty());
        assert!(galley.rows.iter().flat_map(|r| &r.visuals.mesh.vertices).all(|v| v.color == expected));
        assert!(galley.rows.iter().any(|r| !r.visuals.mesh.vertices.is_empty()));
    }
    let opaque_before = Arc::clone(&opaque_galley);
    let opaque_row_before = Arc::clone(&opaque_galley.rows[0].row);
    let faded_before = Arc::clone(&faded_galley);
    let picture_before = Arc::clone(&picture_galley);

    let pic_area = Rect::from_min_size(pos2(300.0, 0.0), vec2(200.0, 100.0));
    let mut shapes = [
        Shape::Text(TextShape::new(pos2(10.0, 10.0), opaque_galley, t.ink)),
        Shape::Text(TextShape::new(pos2(10.0, 40.0), faded_galley, faded)),
        Shape::rect_filled(pic_area, 0.0, Color32::WHITE),
        picture_rect(pic_area),
        Shape::Text(TextShape::new(pos2(310.0, 10.0), picture_galley, t.ink)),
    ]
    .map(|shape| ClippedShape::new(Rect::EVERYTHING, shape));

    Pass::new(&t).shapes(&mut shapes);

    let Shape::Text(opaque_after) = &shapes[0].shape else { panic!("missing opaque text") };
    let Shape::Text(faded_after) = &shapes[1].shape else { panic!("missing faded text") };
    let Shape::Text(picture_after) = &shapes[4].shape else { panic!("missing picture text") };
    assert!(Arc::ptr_eq(&opaque_after.galley, &opaque_before), "opaque readable galley should stay shared");
    assert!(Arc::ptr_eq(&opaque_after.galley.rows[0].row, &opaque_row_before), "opaque readable row should stay shared");
    assert!(Arc::ptr_eq(&faded_after.galley, &faded_before), "faded readable galley should stay shared");
    assert!(Arc::ptr_eq(&picture_after.galley, &picture_before), "text over a picture should stay shared");
    assert_eq!(opaque_after.fallback_color, t.ink);
    assert_eq!(faded_after.fallback_color, faded);
    assert_eq!(picture_after.fallback_color, t.ink);
}

/// Unreadable text on a contrasting surface (including blended translucent layers) is still rewritten
/// to read, while rows whose vertices do not change keep their shared `Arc<Row>`.
#[test]
fn text_on_contrasting_surface_rewrites_only_unreadable_rows() {
    let t = tokens();
    let own = Color32::from_rgb(0xff, 0xf0, 0x80);
    let mut job = egui::text::LayoutJob::default();
    job.append("own colour row\n", 0.0, egui::TextFormat { color: own, ..Default::default() });
    job.append("shared ink row", 0.0, egui::TextFormat { color: t.ink, ..Default::default() });
    let multi = layout_job(job);
    assert_eq!(multi.rows.len(), 2);
    assert!(multi.rows[0].visuals.mesh.vertices.iter().all(|v| v.color == own));
    assert!(multi.rows[1].visuals.mesh.vertices.iter().all(|v| v.color == t.ink));
    let multi_before = Arc::clone(&multi);
    let row0_before = Arc::clone(&multi.rows[0].row);

    let dark_veil = Color32::from_black_alpha(230);
    let light_veil = Color32::from_black_alpha(20);
    let dark_veil_galley = text_galley("Dark veil", t.ink);
    let dark_veil_before = Arc::clone(&dark_veil_galley);
    let light_veil_galley = text_galley("Light veil", t.ink);

    let card = Rect::from_min_size(pos2(0.0, 0.0), vec2(220.0, 100.0));
    let pic_area = Rect::from_min_size(pos2(240.0, 0.0), vec2(220.0, 100.0));
    let dark_area = Rect::from_min_size(pos2(480.0, 0.0), vec2(220.0, 100.0));
    let light_area = Rect::from_min_size(pos2(720.0, 0.0), vec2(220.0, 100.0));

    let mut shapes = [
        Shape::rect_filled(card, 0.0, Color32::WHITE),
        Shape::Text(TextShape::new(pos2(10.0, 10.0), multi, t.ink)),
        // A translucent layer above a picture leaves the scratch buffer populated before returning None.
        Shape::rect_filled(pic_area, 0.0, Color32::WHITE),
        picture_rect(pic_area),
        Shape::rect_filled(pic_area, 0.0, light_veil),
        line(pos2(260.0, 20.0), t.ink),
        // Dark translucent veil over white makes `t.ink` readable again.
        Shape::rect_filled(dark_area, 0.0, Color32::WHITE),
        Shape::rect_filled(dark_area, 0.0, dark_veil),
        Shape::Text(TextShape::new(pos2(490.0, 10.0), dark_veil_galley, t.ink)),
        // Light translucent veil over white still requires rewriting `t.ink`.
        Shape::rect_filled(light_area, 0.0, Color32::WHITE),
        Shape::rect_filled(light_area, 0.0, light_veil),
        Shape::Text(TextShape::new(pos2(730.0, 10.0), light_veil_galley, t.ink)),
    ]
    .map(|shape| ClippedShape::new(Rect::EVERYTHING, shape));

    Pass::new(&t).shapes(&mut shapes);

    let expected_on_white = painted_on(&t, t.ink, Color32::WHITE);
    assert_ne!(expected_on_white, t.ink);
    assert!(craft_theme::contrast_ratio(expected_on_white.into(), Color32::WHITE.into()) >= 4.5);

    let Shape::Text(multi_after) = &shapes[1].shape else { panic!("missing multi-row text") };
    assert!(!Arc::ptr_eq(&multi_after.galley, &multi_before), "rewritten galley must copy-on-write");
    assert!(Arc::ptr_eq(&multi_after.galley.rows[0].row, &row0_before), "unchanged row should stay shared");
    assert!(multi_after.galley.rows[0].visuals.mesh.vertices.iter().all(|v| v.color == own));
    assert!(multi_after.galley.rows[1].visuals.mesh.vertices.iter().all(|v| v.color == expected_on_white));
    assert!(multi_before.rows[1].visuals.mesh.vertices.iter().all(|v| v.color == t.ink));
    assert_eq!(multi_after.fallback_color, expected_on_white);

    assert!(matches!(&shapes[5].shape, Shape::LineSegment { stroke, .. } if stroke.color == t.ink));

    let Shape::Text(dark_after) = &shapes[8].shape else { panic!("missing dark-veil text") };
    assert!(Arc::ptr_eq(&dark_after.galley, &dark_veil_before), "readable text on dark veil should stay shared");

    let expected_on_light_veil = painted_on(&t, t.ink, Color32::WHITE.blend(light_veil));
    assert_ne!(expected_on_light_veil, t.ink);
    let Shape::Text(light_after) = &shapes[11].shape else { panic!("missing light-veil text") };
    assert!(light_after.galley.rows[0].visuals.mesh.vertices.iter().all(|v| v.color == expected_on_light_veil));
    assert_eq!(light_after.fallback_color, expected_on_light_veil);
}
