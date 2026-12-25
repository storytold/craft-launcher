//! Letting a picked colour go, so it follows the overall look again ([`release_part_in`]): the other
//! half of `set_part_in`.
//!
//! Invariants:
//! - A released colour is the one the theme has without the pick: the built-in theme's own while the
//!   draft still has that theme's Base ([`origin`]), else what the suite derives from Base. With Exact
//!   colors on, the page is Base itself.
//! - Other picks stay, and so does the theme's other mode.
//! - A card pick holds colours in place (`hold_beside_cards`). They go with it, and a colour released
//!   beside a card pick is held as Base gives it, not left open to follow the cards.

use craft_theme::edit::Seed;
use craft_theme::format::FormatErrors;
use craft_theme::{AppOverrides, Appearance, ColorToken, Mode, ModePins, ThemeDef, ThemeId};

use crate::theme_map::RestTrack;

use super::{BESIDE_CARDS, Part, clear_pins_in, is_exact, is_of_base, launcher, picked_color, seed_color, set_part_in, standard};

/// How far a held colour can be from the one Base gives now, in steps of a channel, and still be
/// taken for a held one: the suite nudges a state for the text on it.
const NEAR: u8 = 4;

/// Whether the person picked `part` in `mode`.
pub(crate) fn is_picked(theme: &ThemeDef, mode: Mode, part: Part) -> bool {
    picked_color(theme, mode, part).is_some()
}

/// Whether every part that follows Base has a pick in `mode`, so that a new Base would show nowhere.
#[cfg(test)]
pub(crate) fn base_is_covered(theme: &ThemeDef, mode: Mode) -> bool {
    Part::ALL.into_iter().all(|part| is_picked(theme, mode, part))
}

/// `theme` with the pick of `part` in `mode` let go. A part nobody picked leaves `theme` as it is.
pub(crate) fn release_part_in(theme: &ThemeDef, mode: Mode, part: Part) -> Result<ThemeDef, FormatErrors> {
    if !is_picked(theme, mode, part) {
        return Ok(theme.clone());
    }
    if let Some(card) = picked_color(theme, mode, Part::Cards).filter(|_| part != Part::Cards) {
        // Without the card pick the part is what Base gives, and the pick then holds it there.
        let bare = release_part_in(theme, mode, Part::Cards)?;
        return set_part_in(&release_part_in(&bare, mode, part)?, mode, Part::Cards, card);
    }
    let origin = origin(theme, mode);
    let mut tokens = part.tokens().to_vec();
    if part == Part::Cards {
        tokens.extend(held_beside_cards(theme, mode, origin.as_ref()));
    }
    let mut out = theme.clone();
    clear_pins_in(&mut out, &[mode], |token| tokens.contains(&token));
    if let Some(origin) = &origin {
        restore_pins(&mut out, origin, mode, &tokens);
    }
    if part == Part::Background && is_exact(theme) {
        clear_pins_in(&mut out, &[mode], |token| token == ColorToken::SurfaceBackground);
        out.pins.get_mut(mode).colors.insert(ColorToken::SurfaceBackground, seed_color(theme, Seed::Neutral, mode));
    }
    out.validate()?;
    Ok(out)
}

/// Where the launcher takes the bar of a slider and of a switch that is off from, in `look`.
pub(crate) fn rest_track(theme: &ThemeDef, look: Appearance) -> RestTrack {
    if is_picked(theme, look.mode, Part::Fields) {
        return RestTrack::Well;
    }
    if !is_picked(theme, look.mode, Part::Borders) {
        return RestTrack::Theme;
    }
    release_part_in(theme, look.mode, Part::Borders).map_or(RestTrack::Theme, |free| {
        RestTrack::Edge(craft_theme::resolve(&free, look, launcher().as_ref()).tokens.color(ColorToken::LineControlEdge))
    })
}

/// The colours that the card pick of `theme` holds in place in `mode`: pinned beside the cards, by no
/// pick, and not by the theme itself. Those of a theme with no `origin` are told by their colour, which
/// is then the one Base gives.
fn held_beside_cards(theme: &ThemeDef, mode: Mode, origin: Option<&ThemeDef>) -> Vec<ColorToken> {
    let app = launcher();
    let pinned = |theme: &ThemeDef, token| {
        let own = app.as_ref().and_then(|app| theme.apps.get(app)).map(|own| own.pins.get(mode));
        own.is_some_and(|pins| pins.colors.contains_key(&token)) || theme.pins.get(mode).colors.contains_key(&token)
    };
    let picked = |token| Part::ALL.into_iter().any(|part| part.tokens().contains(&token) && is_picked(theme, mode, part));
    let of_exact = |token| token == ColorToken::SurfaceBackground && is_exact(theme);
    let mut held = BESIDE_CARDS.to_vec();
    held.retain(|&token| pinned(theme, token) && !picked(token) && !of_exact(token));
    if let Some(origin) = origin {
        held.retain(|&token| !pinned(origin, token));
        return held;
    }
    let mut free = theme.clone();
    clear_pins_in(&mut free, &[mode], |token| held.contains(&token) || Part::Cards.tokens().contains(&token));
    let [now, given] = [theme, &free].map(|theme| craft_theme::resolve(theme, standard(mode), app.as_ref()).tokens);
    held.retain(|&token| now.color(token).0.into_iter().zip(given.color(token).0).all(|(a, b)| a.abs_diff(b) <= NEAR));
    held
}

/// The built-in theme (the suite's or the launcher's own) that `theme` is a copy of, while `theme`
/// still has its Base in `mode`: the one it shares the most pins with that only Base changes.
fn origin(theme: &ThemeDef, mode: Mode) -> Option<ThemeDef> {
    let app = launcher()?;
    let shared = |own: &ThemeDef| {
        let same = |own: &ModePins, pins: &ModePins| {
            let pins = &pins.get(mode).colors;
            own.get(mode).colors.iter().filter(|(token, color)| is_of_base(**token) && pins.get(*token) == Some(*color)).count()
        };
        let in_app = own.apps.get(&app).zip(theme.apps.get(&app)).map_or(0, |(own, block)| same(&own.pins, &block.pins));
        same(&own.pins, &theme.pins) + in_app
    };
    let launchers = crate::theme::Palette::ALL.into_iter().filter_map(crate::theme_suite::own_theme);
    // The suite default is shown with a block for the launcher. Of two that share as much the last
    // wins, so it is first: a copy without the block is of the plain theme.
    let blocked = craft_theme::builtins().iter().filter(|own| own.id == ThemeId::suite_default());
    let blocked = blocked.map(|own| crate::theme_suite::with_launcher_block(own.clone()));
    blocked
        .chain(craft_theme::builtins().iter().chain(launchers).cloned())
        .filter(|own| own.variants == theme.variants && seed_color(own, Seed::Neutral, mode) == seed_color(theme, Seed::Neutral, mode))
        .map(|own| (shared(&own), own))
        .filter(|(shared, _)| *shared > 0)
        .max_by_key(|(shared, _)| *shared)
        .map(|(_, own)| own)
}

/// Gives `theme` the pins and references `origin` has for `tokens` in `mode`, in every layer.
fn restore_pins(theme: &mut ThemeDef, origin: &ThemeDef, mode: Mode, tokens: &[ColorToken]) {
    let restore = |to: &mut ModePins, from: &ModePins| {
        let (to, from) = (to.get_mut(mode), from.get(mode));
        to.colors.extend(from.colors.iter().filter(|(token, _)| tokens.contains(token)).map(|(token, color)| (*token, *color)));
        to.refs.extend(from.refs.iter().filter(|(token, _)| tokens.contains(token)).map(|(token, to)| (*token, *to)));
    };
    restore(&mut theme.pins, &origin.pins);
    restore(&mut theme.high_contrast, &origin.high_contrast);
    for (app, from) in &origin.apps {
        // A block that was left out of the copy stays out unless it has something to give back.
        let had = theme.apps.contains_key(app);
        let own = theme.apps.entry(app.clone()).or_default();
        restore(&mut own.pins, &from.pins);
        restore(&mut own.high_contrast, &from.high_contrast);
        if !had && *own == AppOverrides::default() {
            theme.apps.remove(app);
        }
    }
}

#[cfg(test)]
#[path = "theme_draft_release_tests.rs"]
mod tests;
