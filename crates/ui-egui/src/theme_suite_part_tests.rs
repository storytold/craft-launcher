//! What the theme editor's parts change in the launcher, and what they leave: each picked colour its own
//! part only.

use super::tests::drafted;
use super::*;

/// A picked surface or edge changes no other colour the launcher has: white tabs or cards do not move
/// the text, the states or the page, also once Base was changed and the suite derives them.
#[test]
fn a_picked_part_changes_no_other_part() {
    use crate::theme_draft::{Part, Swatch, set_part, set_seed};
    let own = own_theme(Palette::ArtCraft).expect("the Modern theme");
    let based = set_seed(own, craft_theme::edit::Seed::Neutral, craft_theme::Rgba::rgb(0x1d, 0x3b, 0x2a)).expect("valid");
    let white = craft_theme::Rgba::rgb(255, 255, 255);
    for theme in [own.clone(), based] {
        for part in Part::ALL.into_iter().filter(|part| !matches!(part, Part::Text | Part::Muted)) {
            let picked = set_part(&theme, part, white).expect("valid");
            for mode in [Mode::Dark, Mode::Light] {
                assert_eq!(Swatch::Part(part).color(&picked, mode), Some(white), "{part:?} {mode:?}");
                for other in Part::ALL.into_iter().filter(|&other| other != part).map(Swatch::Part) {
                    assert_eq!(other.color(&picked, mode), other.color(&theme, mode), "{part:?} moved {other:?} in {mode:?}");
                }
            }
            for (before, after) in drafted(&theme).into_iter().zip(drafted(&picked)) {
                let states = |t: &Tokens| [t.hover, t.pressed, t.ink, t.muted];
                // The suite moves a state by a step or two for the text on it, so near is the same.
                let near = |(a, b): (egui::Color32, egui::Color32)| craft_theme::contrast_ratio(a.into(), b.into()) < 1.1;
                let same = states(&after).into_iter().zip(states(&before)).all(near);
                assert!(same, "{part:?}, dark {}: {:?} was {:?}", after.dark, states(&after), states(&before));
            }
        }
    }
}

/// The bar of a switch that is off, and of a slider, is a control and not an edge: Borders leaves it,
/// and Tabs and fields colours it.
#[test]
fn a_switch_and_a_slider_follow_the_controls_and_not_the_borders() {
    use crate::theme_draft::{Part, set_part};
    let theme = own_theme(Palette::ArtCraft).expect("the Modern theme");
    let copy = crate::theme_draft::copy_named(theme, "Copy").expect("a copy");
    let (red, blue) = (craft_theme::Rgba::rgb(255, 0, 0), craft_theme::Rgba::rgb(0, 0x50, 0xff));
    let on = egui::Color32::from_rgb(0, 0x50, 0xff);
    let bars = |t: Tokens| (t.toggle_track_off, t.slider_track);
    let bordered = set_part(&copy, Part::Borders, red).expect("valid");
    assert_eq!(drafted(&bordered).map(bars), drafted(&copy).map(bars));
    let both = set_part(&bordered, Part::Fields, blue).expect("valid");
    assert_eq!(drafted(&both).map(bars), [(on, on); 2]);
    let as_cards = drafted(&set_part(&both, Part::Cards, blue).expect("valid"));
    assert!(as_cards.into_iter().all(|t| t.slider_track != t.surface), "a bar in the card's colour is still seen");
}

/// What is under the pointer is lit from its own colour: white menus and tabs stay light, and every
/// palette of the launcher's keeps the hover it was tuned with.
#[test]
fn hover_belongs_to_the_surface_it_is_on() {
    use crate::theme_draft::{Part, set_part};
    for palette in Palette::ALL {
        for t in [true, false].map(|dark| Tokens::of(palette, dark)) {
            for on in [t.control, t.sunken, t.popover, t.surface, t.top_bar, t.table_header] {
                assert_eq!(t.hover_on(on), t.hover, "{palette:?}, dark {}: on {on:?}", t.dark);
            }
        }
    }
    // A copy, as the editor makes one: a theme of the launcher's own keeps its tuned states.
    let theme = crate::theme_draft::copy_named(own_theme(Palette::ArtCraft).expect("the Modern theme"), "Copy").expect("a copy");
    let white = craft_theme::Rgba::rgb(255, 255, 255);
    let picked = [Part::Menus, Part::Fields].into_iter().try_fold(theme.clone(), |theme, part| set_part(&theme, part, white)).expect("valid");
    let [dark, _] = drafted(&picked);
    for lit in [dark.menu_item_hover, dark.hover_on(dark.sunken)] {
        assert!(lit != egui::Color32::WHITE && craft_theme::contrast_ratio(lit.into(), white) < 1.6, "{lit:?}");
    }
}
