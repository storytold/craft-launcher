//! Releasing a picked colour gives the theme as it was without the pick, whatever else is picked.

use craft_theme::{Appearance, ColorTokens, Contrast, Rgba, Variants, builtins};

use super::super::{Swatch, modes, set_exact, set_seed, set_seed_in};
use super::*;

const PICK: Rgba = Rgba([0x7a, 0x1f, 0x5c, 0xff]);
const CARD: Rgba = Rgba([0x00, 0x50, 0xff, 0xff]);
const BASE: Rgba = Rgba([0x1d, 0x3b, 0x2a, 0xff]);

fn ok(theme: Result<ThemeDef, FormatErrors>) -> ThemeDef {
    theme.unwrap_or_else(|error| panic!("{error}"))
}

/// The launcher's own themes, the suite default with the launcher's block and a theme of one mode, each
/// with its own Base and with a new one, and with Exact colors off and on.
fn starts() -> Vec<ThemeDef> {
    let launchers = crate::theme::Palette::ALL.into_iter().filter_map(crate::theme_suite::own_theme).cloned();
    let blocked = builtins().iter().filter(|theme| theme.id == ThemeId::suite_default());
    let blocked = blocked.map(|theme| crate::theme_suite::with_launcher_block(theme.clone()));
    let one_mode = builtins().iter().find(|theme| theme.variants != Variants::Both).cloned();
    assert!(one_mode.is_some(), "no built-in has one mode");
    let themes = blocked.chain(one_mode).chain(launchers);
    let based = themes.flat_map(|theme| [ok(set_seed(&theme, Seed::Neutral, BASE)), theme]);
    based.flat_map(|theme| [ok(set_exact(&theme, true)), theme]).collect()
}

/// What the launcher and the other apps draw in both modes, at both contrasts.
fn drawn(theme: &ThemeDef) -> Vec<ColorTokens> {
    let looks = [Mode::Light, Mode::Dark].into_iter().flat_map(|mode| [Contrast::Standard, Contrast::High].map(|contrast| (mode, contrast)));
    let looks = looks.flat_map(|look| [launcher(), None].map(|app| (look, app)));
    looks.map(|((mode, contrast), app)| craft_theme::resolve(theme, Appearance { contrast, ..standard(mode) }, app.as_ref()).tokens.color).collect()
}

/// A colour picked and released again is as if nobody had picked it, and follows the next Base.
#[test]
fn a_released_colour_is_as_if_it_was_never_picked() {
    for theme in starts() {
        for mode in modes(&theme) {
            for part in Part::ALL {
                let case = format!("{} {mode:?} {part:?}, exact {}", theme.name, is_exact(&theme));
                let picked = ok(set_part_in(&theme, mode, part, PICK));
                assert!(is_picked(&picked, mode, part), "{case}");
                let released = ok(release_part_in(&picked, mode, part));
                assert!(!is_picked(&released, mode, part), "{case}");
                assert!(drawn(&released) == drawn(&theme), "{case}: not as before the pick");
                assert_eq!(is_exact(&released), is_exact(&theme), "{case}");
                let next = |theme: &ThemeDef| drawn(&ok(set_seed_in(theme, mode, Seed::Neutral, PICK)));
                assert!(next(&released) == next(&theme), "{case}: does not follow Base");
            }
        }
    }
}

/// Beside a card pick, a released colour is what Base gives and not what the cards would give it, and
/// the cards keep their pick.
#[test]
fn a_colour_released_beside_picked_cards_does_not_follow_them() {
    for theme in starts() {
        for mode in modes(&theme) {
            let cards = ok(set_part_in(&theme, mode, Part::Cards, CARD));
            for part in Part::ALL.into_iter().filter(|&part| part != Part::Cards) {
                let case = format!("{} {mode:?} {part:?}, exact {}", theme.name, is_exact(&theme));
                let first = ok(set_part_in(&cards, mode, part, PICK));
                let last = ok(set_part_in(&ok(set_part_in(&theme, mode, part, PICK)), mode, Part::Cards, CARD));
                for both in [first, last] {
                    let released = ok(release_part_in(&both, mode, part));
                    assert_eq!(picked_color(&released, mode, Part::Cards), Some(CARD), "{case}");
                    let swatch = Swatch::Part(part);
                    assert_eq!(swatch.color(&released, mode), swatch.color(&cards, mode), "{case}");
                }
            }
        }
    }
}

/// Releasing the cards frees what their pick held in place, and no colour the person picked.
#[test]
fn released_cards_leave_the_other_picks() {
    for theme in starts() {
        for mode in modes(&theme) {
            for part in Part::ALL.into_iter().filter(|&part| part != Part::Cards) {
                let case = format!("{} {mode:?} {part:?}, exact {}", theme.name, is_exact(&theme));
                let alone = ok(set_part_in(&theme, mode, part, PICK));
                let both = ok(set_part_in(&alone, mode, Part::Cards, CARD));
                let released = ok(release_part_in(&both, mode, Part::Cards));
                assert_eq!(picked_color(&released, mode, part), Some(PICK), "{case}");
                assert!(drawn(&released) == drawn(&alone), "{case}: the cards left something behind");
            }
        }
    }
}

/// With every part picked, each is still drawn as picked after a new Base: what is held beside the
/// cards does not hide a pick.
#[test]
fn every_pick_is_still_drawn_after_a_new_base() {
    for theme in starts() {
        for mode in modes(&theme) {
            let all = Part::ALL.into_iter().fold(theme.clone(), |theme, part| ok(set_part_in(&theme, mode, part, PICK)));
            let based = ok(Swatch::Seed(Seed::Neutral).set(&all, mode, CARD, is_exact(&theme)));
            for part in Part::ALL {
                assert_eq!(Swatch::Part(part).color(&based, mode), Some(PICK), "{} {mode:?} {part:?}", theme.name);
            }
        }
    }
}

/// Exact colors and a picked page keep out of each other's way: the pick does not switch Exact off,
/// Exact and a new Base do not write over the pick, and a page picked in Base's own colour is a pick.
#[test]
fn a_picked_page_and_exact_colours_go_together() {
    let page = Swatch::Part(Part::Background);
    for theme in starts() {
        let exact = is_exact(&theme);
        for mode in modes(&theme) {
            for pick in [PICK, seed_color(&theme, Seed::Neutral, mode)] {
                let case = format!("{} {mode:?} {pick:?}, exact {exact}", theme.name);
                let picked = ok(set_part_in(&theme, mode, Part::Background, pick));
                assert_eq!(is_exact(&picked), exact, "{case}");
                let toggled = ok(set_exact(&picked, !exact));
                assert_eq!(is_exact(&toggled), !exact, "{case}");
                let back = ok(set_exact(&toggled, exact));
                let based = ok(Swatch::Seed(Seed::Neutral).set(&back, mode, BASE, exact));
                assert_eq!(is_exact(&based), exact, "{case}");
                for draft in [picked, toggled, back, based] {
                    assert_eq!(page.color(&draft, mode), Some(pick), "{case}");
                    assert!(is_picked(&draft, mode, Part::Background), "{case}: no longer a pick");
                }
            }
        }
    }
}
