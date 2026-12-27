//! The lite editor's draft: seed edits reach a fully pinned theme, presets read back, copies get
//! ids the library takes.

use craft_theme::{Appearance, ColorToken, Contrast, Mode, Rgba, Size, TextSize, ThemeDef, ThemeId, builtins, format};

use super::*;
use crate::theme::Palette;

fn own() -> ThemeDef {
    crate::theme_suite::own_theme(Palette::ArtCraft).cloned().unwrap_or_else(|| panic!("the ArtCraft theme does not parse"))
}

/// The suite colour each seed shows most plainly.
fn family_token(seed: Seed) -> ColorToken {
    let path = match seed {
        Seed::Accent => "accent.indicator",
        Seed::Neutral => "surface.background",
        Seed::Good => "status.good.text",
        Seed::Warn => "status.warn.text",
        Seed::Bad => "status.bad.text",
        Seed::Info => "status.info.text",
    };
    ColorToken::from_path(path).unwrap_or_else(|| panic!("{path} is not a suite token"))
}

fn drawn(theme: &ThemeDef, mode: Mode, token: ColorToken) -> Rgba {
    let appearance = Appearance { mode, contrast: Contrast::Standard, size: Size::Comfortable, text_size: TextSize::Small, reduced_motion: false };
    craft_theme::resolve(theme, appearance, None).tokens.color.get(token)
}

/// The launcher's own theme pins nearly every colour; each seed edit still changes what it draws,
/// in both modes, and the result is a file that reads back the same.
#[test]
fn a_seed_edit_reaches_a_fully_pinned_theme() {
    let theme = own();
    let pick = Rgba([0x2a, 0x9d, 0x4b, 0xff]);
    for seed in SEEDS {
        let edited = set_seed(&theme, seed, pick).unwrap_or_else(|error| panic!("{seed:?}: {error}"));
        for mode in [Mode::Light, Mode::Dark] {
            assert_eq!(seed_color(&edited, seed, mode), pick, "{seed:?} {mode:?} seed");
            let token = family_token(seed);
            assert_ne!(drawn(&edited, mode, token), drawn(&theme, mode, token), "{seed:?} {mode:?}: {} did not follow", token.path());
        }
        let text = format::to_file(&edited).and_then(|file| format::write(&file)).unwrap_or_else(|error| panic!("{seed:?}: {error}"));
        let back = format::parse(text.as_bytes()).map(|parsed| parsed.theme).unwrap_or_else(|error| panic!("{seed:?}: {error}"));
        assert_eq!(back, edited, "{seed:?}: the saved file reads back differently");
    }
}

/// Each corner preset and edge reads back as itself, from a square theme and from a rounded one.
#[test]
fn shape_presets_read_back() {
    let rounded = builtins().iter().find(|theme| Corners::of(theme) == Some(Corners::Rounded)).cloned();
    let rounded = rounded.unwrap_or_else(|| panic!("no built-in theme with the standard radii"));
    for theme in [own(), rounded] {
        for corners in Corners::ALL {
            let edited = corners.apply(&theme).unwrap_or_else(|error| panic!("{corners:?}: {error}"));
            assert_eq!(Corners::of(&edited), Some(corners));
            assert_eq!(Edges::of(&edited), Edges::of(&theme), "{corners:?} changed the edge");
        }
        for edges in Edges::ALL {
            let edited = edges.apply(&theme).unwrap_or_else(|error| panic!("{edges:?}: {error}"));
            assert_eq!(Edges::of(&edited), edges);
        }
    }
}

/// A copy gets an id a user may hold, never the original's; a name with nothing to make an id
/// from still gets one.
#[test]
fn copies_get_user_ids() {
    let theme = own();
    for name in ["Navy (copy)", "  Café Noir!  ", "***", "CON"] {
        let copy = copy_named(&theme, name).unwrap_or_else(|| panic!("{name:?}: no id"));
        assert!(ThemeId::parse_user(copy.id.as_str()).is_ok(), "{name:?}: {} is reserved", copy.id.as_str());
        assert_ne!(copy.id, theme.id, "{name:?}");
        assert_eq!(copy.name, name);
    }
}

/// Exact colours draw each picked colour as it is, in both modes; off gives the tuned colours back.
#[test]
fn exact_colours_draw_the_picked_colours() {
    let red = Rgba([0xff, 0x00, 0x00, 0xff]);
    let tuned = set_seed(&own(), Seed::Neutral, red).unwrap_or_else(|error| panic!("{error}"));
    let page = family_token(Seed::Neutral);
    assert!(!is_exact(&tuned));
    assert_ne!(drawn(&tuned, Mode::Dark, page), red, "a red Base is tuned into a dark page");
    let exact = set_exact(&tuned, true).unwrap_or_else(|error| panic!("{error}"));
    assert!(is_exact(&exact));
    for seed in SEEDS {
        for mode in [Mode::Light, Mode::Dark] {
            assert_eq!(drawn(&exact, mode, family_token(seed)), seed_color(&exact, seed, mode), "{seed:?} {mode:?} is not drawn as picked");
        }
    }
    let back = set_exact(&exact, false).unwrap_or_else(|error| panic!("{error}"));
    assert!(!is_exact(&back));
    assert_eq!(drawn(&back, Mode::Dark, page), drawn(&tuned, Mode::Dark, page), "off does not give the tuned page back");
}

/// The suite default as the launcher finds it: its own shape and colours in a launcher block
/// (`theme_suite::with_launcher_block`), the launcher's ArtCraft theme's square shape among them.
fn suite_default_for_the_launcher() -> ThemeDef {
    let mut theme = builtins().iter().find(|theme| theme.id == ThemeId::suite_default()).cloned().unwrap_or_else(|| panic!("no suite default"));
    let own = own();
    let app = launcher().unwrap_or_else(|| panic!("the launcher's id does not parse"));
    let block =
        craft_theme::AppOverrides { pins: own.pins.clone(), high_contrast: own.high_contrast.clone(), shape: own.shape, ..Default::default() };
    theme.apps.insert(app, block);
    theme
}

/// Corners and Edges reshape the launcher when the theme gives it a shape of its own (the suite
/// default keeps it square that way), and every other app too.
#[test]
fn corners_and_edges_reach_a_launcher_with_its_own_shape() {
    let theme = suite_default_for_the_launcher();
    assert_eq!(Corners::of(&theme), Some(Corners::Square), "the launcher draws the suite default square");
    let edited = Corners::Rounded.apply(&theme).and_then(|t| Edges::Bevel.apply(&t)).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!((Corners::of(&edited), Edges::of(&edited)), (Some(Corners::Rounded), Edges::Bevel));
    for app in [launcher(), None] {
        let shape = craft_theme::resolve(&edited, standard(Mode::Dark), app.as_ref()).tokens.shape;
        assert!(shape.radius.control > 0.0, "{app:?}: still square");
        assert!(matches!(shape.edge, craft_theme::Edge::Bevel { .. }), "{app:?}: still flat");
    }
}

/// The header, the buttons, the cards and the text take the picked colour in both modes, over the
/// launcher block's own pins.
#[test]
fn parts_take_the_picked_colour() {
    let pick = Rgba([0x7a, 0x1f, 0x5c, 0xff]);
    for theme in [own(), suite_default_for_the_launcher()] {
        for part in Part::ALL {
            let swatch = Swatch::Part(part);
            let edited = set_part(&theme, part, pick).unwrap_or_else(|error| panic!("{part:?}: {error}"));
            for mode in [Mode::Light, Mode::Dark] {
                assert_eq!(swatch.color(&edited, mode), Some(pick), "{part:?} {mode:?}");
                assert_ne!(swatch.color(&theme, mode), Some(pick), "{part:?} {mode:?} was already the pick");
            }
        }
    }
}

/// A pick in the colour a one-mode built-in gives that part is still a pick: once Base was changed,
/// also under that built-in's own Base, and before any change of Base.
#[test]
fn a_pick_in_a_built_ins_own_colour_outlasts_its_base() {
    let elsewhere = Rgba([0x1d, 0x3b, 0x2a, 0xff]);
    let set = |theme: &ThemeDef, base| set_seed(theme, Seed::Neutral, base).unwrap_or_else(|error| panic!("{error}"));
    for theme in builtins().iter().filter(|theme| theme.variants != Variants::Both) {
        let Some(mode) = modes(theme).next() else { panic!("{}: no mode", theme.name) };
        let Some(card) = Swatch::Part(Part::Cards).color(theme, mode) else { panic!("{}: no card colour", theme.name) };
        let picked = set_part(&set(theme, elsewhere), Part::Cards, card).unwrap_or_else(|error| panic!("{error}"));
        let edited = set(&set(&picked, seed_color(theme, Seed::Neutral, mode)), elsewhere);
        assert_eq!(Swatch::Part(Part::Cards).color(&edited, mode), Some(card), "{}", theme.name);
        // Another colour and back again, before Base was ever changed, and with a new Accent between.
        let away = set_part(theme, Part::Cards, elsewhere).unwrap_or_else(|error| panic!("{error}"));
        let back = set_part(&away, Part::Cards, card).unwrap_or_else(|error| panic!("{error}"));
        // The launcher's block that marks the pick goes with it, so none is left empty in the file.
        let direct = set_part(&set(theme, elsewhere), Part::Cards, card).unwrap_or_else(|error| panic!("{error}"));
        assert!(set(&back, elsewhere) == direct, "{}: the two ways to one theme differ", theme.name);
        let accented = set_seed(&back, Seed::Accent, elsewhere).unwrap_or_else(|error| panic!("{error}"));
        for draft in [back, accented] {
            assert_eq!(Swatch::Part(Part::Cards).color(&set(&draft, elsewhere), mode), Some(card), "{}: picked again", theme.name);
        }
    }
}

/// A picked text colour stays when Accent changes, in a theme whose header shows the accent too:
/// there the suite frees the text on it to fit the new accent.
#[test]
fn a_new_accent_keeps_the_picked_parts() {
    let (pick, accent) = (Rgba([0x7a, 0x1f, 0x5c, 0xff]), Rgba([0xc0, 0x50, 0x10, 0xff]));
    let [chrome, soft] = ["surface.chrome", "accent.soft"].map(|path| ColorToken::from_path(path).unwrap_or_else(|| panic!("no {path}")));
    for theme in builtins() {
        let mut theme = theme.clone();
        for mode in modes(&theme) {
            let pins = theme.pins.get_mut(mode);
            pins.colors.remove(&chrome);
            pins.refs.insert(chrome, soft);
        }
        for part in [Part::Text, Part::Muted] {
            let picked = set_part(&theme, part, pick).unwrap_or_else(|error| panic!("{}: {error}", theme.name));
            let edited = set_seed(&picked, Seed::Accent, accent).unwrap_or_else(|error| panic!("{}: {error}", theme.name));
            for mode in modes(&theme) {
                assert_eq!(edited.pins.get(mode).colors.get(&part.tokens()[0]), Some(&pick), "{}: {part:?} {mode:?}", theme.name);
                assert_eq!(seed_color(&edited, Seed::Accent, mode), accent, "{}", theme.name);
            }
        }
    }
}

/// Exact colors goes on and off in every built-in theme, those with one mode among them, and draws
/// Base as picked while it is on.
#[test]
fn exact_colours_work_in_a_theme_of_one_mode() {
    let base = Rgba([0x1d, 0x3b, 0x2a, 0xff]);
    assert!(builtins().iter().any(|theme| theme.variants != Variants::Both), "no built-in has one mode");
    for theme in builtins() {
        let seeded = set_seed(theme, Seed::Neutral, base).unwrap_or_else(|error| panic!("{}: {error}", theme.name));
        let exact = set_exact(&seeded, true).unwrap_or_else(|error| panic!("{}: {error}", theme.name));
        assert!(is_exact(&exact), "{}", theme.name);
        assert_eq!(drawn(&exact, Mode::Dark, family_token(Seed::Neutral)), base, "{}", theme.name);
        let off = set_exact(&exact, false).unwrap_or_else(|error| panic!("{}: {error}", theme.name));
        assert!(!is_exact(&off), "{}", theme.name);
    }
}

/// [`Swatch::set`] of Base in each mode the theme has.
fn set_base(theme: &ThemeDef, base: Rgba, exact: bool) -> Result<ThemeDef, FormatErrors> {
    modes(theme).try_fold(theme.clone(), |theme, mode| Swatch::Seed(Seed::Neutral).set(&theme, mode, base, exact))
}

/// A colour set in one mode changes nothing the other mode draws, whichever colour it is, with Exact
/// colors on and off, and a pick made in the other mode is still one there.
#[test]
fn a_colour_set_in_one_mode_leaves_the_other_as_it_is() {
    let (pick, other_pick) = (Rgba([0x7a, 0x1f, 0x5c, 0xff]), Rgba([0x1d, 0x3b, 0x2a, 0xff]));
    let drawn_in = |theme: &ThemeDef, mode, contrast| {
        [None, launcher()].map(|app| craft_theme::resolve(theme, Appearance { contrast, ..standard(mode) }, app.as_ref()).tokens.color)
    };
    let both = builtins().iter().filter(|theme| theme.variants == Variants::Both).cloned();
    for plain in both.chain([own(), suite_default_for_the_launcher()]) {
        for (mode, other) in [(Mode::Light, Mode::Dark), (Mode::Dark, Mode::Light)] {
            for exact in [false, true] {
                let theme = set_part_in(&plain, other, Part::Cards, other_pick).and_then(|theme| set_exact(&theme, exact));
                let theme = theme.unwrap_or_else(|error| panic!("{}: {error}", plain.name));
                for swatch in SWATCHES {
                    let case = format!("{}: {} in {mode:?}, exact {exact}", plain.name, swatch.label());
                    let edited = swatch.set(&theme, mode, pick, exact).unwrap_or_else(|error| panic!("{case}: {error}"));
                    assert_eq!(swatch.color(&edited, mode), Some(pick), "{case}");
                    assert_eq!(swatch.color(&edited, other), swatch.color(&theme, other), "{case}: the other swatch");
                    for contrast in [Contrast::Standard, Contrast::High] {
                        assert!(drawn_in(&edited, other, contrast) == drawn_in(&theme, other, contrast), "{case}: {contrast:?}");
                    }
                    assert_eq!(picked_color(&edited, other, Part::Cards), Some(other_pick), "{case}: the other mode's pick");
                    assert_eq!(is_exact(&edited), exact, "{case}");
                }
            }
        }
    }
}

/// The page, header, buttons, lines, hover and selection the launcher draws in `mode`.
fn beside_cards(theme: &ThemeDef, mode: Mode) -> Vec<Rgba> {
    let tokens = craft_theme::resolve(theme, standard(mode), launcher().as_ref()).tokens;
    BESIDE_CARDS.iter().map(|&token| tokens.color(token)).collect()
}

/// A card colour changes the cards alone, also after a new Base, which frees the colours a theme
/// pins, and when Exact colors goes on and off after the pick.
#[test]
fn a_picked_card_colour_leaves_the_page_as_it_is() {
    let (pick, base) = (Rgba([0x00, 0x50, 0xff, 0xff]), Rgba([0x1d, 0x3b, 0x2a, 0xff]));
    for theme in builtins().iter().cloned().chain([own(), suite_default_for_the_launcher()]) {
        let rebased = set_seed(&theme, Seed::Neutral, base).unwrap_or_else(|error| panic!("{error}"));
        for before in [theme.clone(), rebased.clone()] {
            let picked = set_part(&before, Part::Cards, pick).unwrap_or_else(|error| panic!("{error}"));
            for mode in modes(&theme) {
                assert_eq!(beside_cards(&picked, mode), beside_cards(&before, mode), "{} {mode:?}", theme.name);
            }
        }
        let picked = set_part(&rebased, Part::Cards, pick).unwrap_or_else(|error| panic!("{error}"));
        let toggled = set_exact(&picked, true).and_then(|theme| set_exact(&theme, false)).unwrap_or_else(|error| panic!("{error}"));
        for mode in modes(&theme) {
            assert_eq!(beside_cards(&toggled, mode), beside_cards(&rebased, mode), "{} {mode:?}: Exact on and off", theme.name);
        }
    }
}

/// A picked part keeps its colour when Base changes, and the parts nobody picked follow the new
/// Base. A theme's own pins, a built-in's among them, are not picks.
#[test]
fn a_new_base_keeps_the_picked_parts() {
    let (pick, base) = (Rgba([0x7a, 0x1f, 0x5c, 0xff]), Rgba([0x1d, 0x3b, 0x2a, 0xff]));
    for theme in builtins().iter().cloned().chain([own(), suite_default_for_the_launcher()]) {
        let plain = set_seed(&theme, Seed::Neutral, base).unwrap_or_else(|error| panic!("{error}"));
        for part in Part::ALL {
            assert!(modes(&theme).all(|mode| picked_color(&theme, mode, part).is_none()), "{}: {part:?} is the theme's own", theme.name);
            let picked = set_part(&theme, part, pick).unwrap_or_else(|error| panic!("{part:?}: {error}"));
            for exact in [false, true] {
                let edited = set_base(&picked, base, exact).unwrap_or_else(|error| panic!("{part:?}: {error}"));
                for mode in [Mode::Light, Mode::Dark] {
                    assert_eq!(Swatch::Part(part).color(&edited, mode), Some(pick), "{}: {part:?} {mode:?}", theme.name);
                }
                // But for the pick, every layer is as it is with the new Base and no pick. What is
                // held beside a card pick is not in the unpicked theme's file, but drawn the same.
                let mut rest = edited.clone();
                clear_pins(&mut rest, |token| part.tokens().contains(&token));
                let mut unpicked = set_base(&theme, base, exact).unwrap_or_else(|error| panic!("{error}"));
                if part == Part::Cards {
                    for mode in modes(&theme) {
                        // The suite lifts a hover a touch where an exact text colour needs it, so near is the same.
                        let near = |(a, b): (Rgba, Rgba)| craft_theme::contrast_ratio(a, b) < 1.1;
                        let same = beside_cards(&edited, mode).into_iter().zip(beside_cards(&unpicked, mode)).all(near);
                        assert!(same, "{}: {mode:?}, exact {exact}", theme.name);
                        assert!(Part::ALL.iter().all(|&other| other == part || picked_color(&edited, mode, other).is_none()), "{}", theme.name);
                    }
                    continue;
                }
                // Exact colors has the page pinned without a pick too.
                clear_pins(&mut unpicked, |token| part.tokens().contains(&token));
                assert!(rest == unpicked, "{}: {part:?} left another part behind", theme.name);
            }
            assert!(modes(&plain).all(|mode| picked_color(&plain, mode, part).is_none()), "{part:?} follows Base");
        }
    }
}

/// How round moves every part together, in the launcher and in every other app: the rounder end
/// rounds each tier more than the slight end, and the draft still reads as rounded corners.
#[test]
fn how_round_moves_every_part_together() {
    for theme in [own(), suite_default_for_the_launcher()] {
        let rounded = Corners::Rounded.apply(&theme).unwrap_or_else(|error| panic!("{error}"));
        let [slight, round] =
            [*ROUNDNESS.start(), *ROUNDNESS.end()].map(|radius| set_roundness(&rounded, radius).unwrap_or_else(|error| panic!("{error}")));
        assert_eq!(Corners::of(&round), Some(Corners::Rounded));
        let read = |theme: &ThemeDef| roundness(theme).unwrap_or_else(|| panic!("no roundness"));
        assert!(read(&round) > read(&slight), "the slider reads back");
        for app in [launcher(), None] {
            let [a, b] = [&slight, &round].map(|theme| craft_theme::resolve(theme, standard(Mode::Dark), app.as_ref()).tokens.shape.radius);
            for (tier, slight, round) in
                [("control", a.control, b.control), ("surface", a.surface, b.surface), ("window", a.window, b.window), ("button", a.button, b.button)]
            {
                assert!(round > slight, "{app:?}: {tier} did not follow ({slight} to {round})");
            }
        }
    }
}

/// A theme whose buttons have a radius of their own goes square all over, buttons too, in the
/// launcher and in every other app.
#[test]
fn square_corners_square_the_buttons_too() {
    for theme in [own(), suite_default_for_the_launcher()] {
        let round = set_shape(&theme, ShapeValue::Radius(Some(RadiusSeed { button: Some(10.0), ..RadiusSeed::default() })))
            .unwrap_or_else(|error| panic!("{error}"));
        let square = Corners::Square.apply(&round).unwrap_or_else(|error| panic!("{error}"));
        for app in [launcher(), None] {
            let [before, after] =
                [&round, &square].map(|theme| craft_theme::resolve(theme, standard(Mode::Dark), app.as_ref()).tokens.shape.radius.button);
            assert!(before > after && after == 0.0, "{app:?}: buttons went from {before} to {after}");
        }
    }
}

/// A radius set outside the slider's range, as ThemeCraft can, reads inside it: drawing the slider
/// then moves nothing, so opening the editor starts no draft.
#[test]
fn a_radius_outside_the_sliders_range_reads_inside_it() {
    for radius in [1.0, 6.5, 32.0] {
        let theme = set_shape(&own(), ShapeValue::Radius(Some(uniform(radius)))).unwrap_or_else(|error| panic!("{error}"));
        let read = roundness(&theme).unwrap_or_else(|| panic!("{radius}: no roundness"));
        assert!(ROUNDNESS.contains(&read) && read.fract() == 0.0, "{radius} reads as {read}");
    }
}

/// The roundness slider reads the control radius the launcher draws, not the one the file states:
/// an offset on the launcher's own shape (as ThemeCraft can set) is part of it.
#[test]
fn roundness_reads_the_radius_as_drawn_with_the_launchers_offset() {
    let Some(app) = launcher() else { panic!("no launcher id") };
    let bare = ShapeSeed { radius: None, radius_offset: None, edge: None, knob: None, wells: None };
    let mut theme = own();
    theme.shape = Some(ShapeSeed { radius: Some(RadiusSeed { control: Some(6.0), ..RadiusSeed::default() }), ..bare });
    let stated = roundness(&theme).unwrap_or_else(|| panic!("no roundness"));
    theme.apps.entry(app.clone()).or_default().shape =
        Some(ShapeSeed { radius_offset: Some(RadiusOffset { control: Some(4.0), ..RadiusOffset::default() }), ..bare });
    let drawn = craft_theme::resolve(&theme, standard(Mode::Dark), Some(&app)).tokens.shape.radius.control;
    let read = roundness(&theme).unwrap_or_else(|| panic!("no roundness"));
    assert!(read > stated, "the offset did not reach the slider ({stated} to {read})");
    assert_eq!(read, drawn.round(), "the slider and the launcher disagree");
}

/// Square radii with an offset on the launcher's own shape are not square corners: the launcher
/// draws them round, so the roundness slider shows and reads what is drawn.
#[test]
fn square_radii_with_the_launchers_offset_are_not_square_corners() {
    let Some(app) = launcher() else { panic!("no launcher id") };
    let bare = ShapeSeed { radius: None, radius_offset: None, edge: None, knob: None, wells: None };
    let mut theme = Corners::Square.apply(&own()).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!((Corners::of(&theme), roundness(&theme)), (Some(Corners::Square), None));
    theme.apps.entry(app.clone()).or_default().shape =
        Some(ShapeSeed { radius_offset: Some(RadiusOffset { control: Some(4.0), ..RadiusOffset::default() }), ..bare });
    assert_ne!(Corners::of(&theme), Some(Corners::Square));
    assert!(roundness(&theme).is_some_and(|read| read > 0.0), "the slider stays hidden");
    // An offset that rounds nothing leaves the corners square.
    for flat in [0.0, -4.0] {
        theme.apps.entry(app.clone()).or_default().shape =
            Some(ShapeSeed { radius_offset: Some(RadiusOffset { control: Some(flat), ..RadiusOffset::default() }), ..bare });
        assert_eq!((Corners::of(&theme), roundness(&theme)), (Some(Corners::Square), None), "offset {flat}");
    }
}

fn assert_resolved_matches_uncached(theme: &ThemeDef, label: &str) {
    for mode in [Mode::Light, Mode::Dark] {
        let resolved = ResolvedCustomize::resolve(theme, mode);
        for part in Part::ALL {
            assert_eq!(Some(resolved.part_color(part)), Swatch::Part(part).color(theme, mode), "{label} {mode:?} {part:?} colour");
            assert_eq!(resolved.is_picked(part), is_picked(theme, mode, part), "{label} {mode:?} {part:?} picked");
        }
        for seed in SEEDS {
            assert_eq!(
                Some(resolved.swatch_color(Swatch::Seed(seed), theme, mode)),
                Swatch::Seed(seed).color(theme, mode),
                "{label} {mode:?} {seed:?}"
            );
        }
        assert_eq!(resolved.base_is_covered(), base_is_covered(theme, mode), "{label} {mode:?} base_is_covered");
        assert_eq!(Some(resolved.info_color), drawn_color(theme, mode, "status.info.text"), "{label} {mode:?} info");
        assert_eq!(resolved.is_exact, is_exact(theme), "{label} {mode:?} is_exact");
        assert_eq!(resolved.kept_text(Mode::Light), kept_text(theme, Mode::Light), "{label} {mode:?} kept light");
        assert_eq!(resolved.kept_text(Mode::Dark), kept_text(theme, Mode::Dark), "{label} {mode:?} kept dark");
        assert_eq!(resolved.corners, Corners::of(theme), "{label} {mode:?} corners");
        assert_eq!(resolved.roundness, roundness(theme), "{label} {mode:?} roundness");
        assert_eq!(resolved.edges, Edges::of(theme), "{label} {mode:?} edges");
    }
}

/// The single-pass Customize resolution matches the uncached swatch, pick, shape and preview
/// helpers across built-ins, launcher themes, edits, pin releases, Exact colors and mode flips.
#[test]
fn resolved_customize_matches_uncached_resolution_across_edits_and_modes() {
    let pick = Rgba([0x7a, 0x1f, 0x5c, 0xff]);
    let base = Rgba([0x1d, 0x3b, 0x2a, 0xff]);
    let info = Rgba([0x12, 0x88, 0xd4, 0xff]);
    let legacy = crate::theme_suite::own_theme(Palette::Legacy).cloned().unwrap_or_else(|| panic!("no legacy theme"));
    let mut themes = vec![own(), legacy, suite_default_for_the_launcher()];
    themes.extend(builtins().iter().cloned());

    for theme in themes {
        assert_resolved_matches_uncached(&theme, &theme.name);
        let rebased = set_seed(&theme, Seed::Neutral, base)
            .and_then(|t| set_seed(&t, Seed::Info, info))
            .unwrap_or_else(|error| panic!("{}: {error}", theme.name));
        assert_resolved_matches_uncached(&rebased, "rebased");

        let exact = set_exact(&rebased, true).unwrap_or_else(|error| panic!("{}: {error}", theme.name));
        assert_resolved_matches_uncached(&exact, "exact");

        let with_parts = [Part::Cards, Part::Background, Part::Text, Part::Muted, Part::Borders]
            .into_iter()
            .try_fold(exact.clone(), |t, part| set_part(&t, part, pick))
            .unwrap_or_else(|error| panic!("{}: {error}", theme.name));
        assert_resolved_matches_uncached(&with_parts, "with_parts");

        let all_picked = Part::ALL
            .into_iter()
            .try_fold(theme.clone(), |t, part| set_part(&t, part, pick))
            .unwrap_or_else(|error| panic!("{}: {error}", theme.name));
        assert_resolved_matches_uncached(&all_picked, "all_picked");

        let released = modes(&all_picked)
            .try_fold(all_picked, |t, mode| release_part_in(&t, mode, Part::Cards))
            .unwrap_or_else(|error| panic!("{}: {error}", theme.name));
        assert_resolved_matches_uncached(&released, "released");

        let shaped = Corners::Rounded
            .apply(&theme)
            .and_then(|t| set_roundness(&t, 12.0))
            .and_then(|t| Edges::Bevel.apply(&t))
            .unwrap_or_else(|error| panic!("{}: {error}", theme.name));
        assert_resolved_matches_uncached(&shaped, "shaped");
    }
}
