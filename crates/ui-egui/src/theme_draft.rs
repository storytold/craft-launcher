//! The Theme page's lite editor works on a draft: a theme file the launcher previews before it is
//! saved to the suite library, where ThemeCraft opens it for everything this editor leaves out.
//!
//! - Edits go through craft-theme's own edit model ([`craft_theme::edit`]), so the draft is always
//!   a file ThemeCraft reads, checked with `ThemeDef::validate` as a saved file would be.
//! - A seed edit also clears the pins that seed derives, in every layer (the theme's, high
//!   contrast's and each app's): the launcher's own themes pin nearly every colour, and a pinned
//!   colour would ignore the new seed. The accent goes through `ThemeDef::with_accent`, which knows
//!   the accent's derived colours; the other seeds clear their colour families.
//! - A theme that is not the user's own (a built-in, the launcher's own) is never changed: the first
//!   edit makes a copy with a new `user.` id ([`copy_named`]).
//! - A colour is set in one mode (`set_seed_in`, `set_part_in`); the other mode keeps its own.
//! - The page, the header, the buttons, the wells, the chosen cell, the menus, the cards, the borders and
//!   the text have no seed: the editor pins their colours as picked ([`Part`]), and a pick can be let go again
//!   (`theme_draft_release.rs`).
//! - A picked card colour changes the cards and no more. The suite derives the page, the header, the
//!   buttons, the lines and the states from the card colour where a theme leaves them open, so the
//!   editor pins those as they were drawn ([`hold_beside_cards`]).
//! - The launcher draws a theme's shape unless the theme gives the launcher a shape of its own (the
//!   suite default does, to keep it square); Corners, the roundness and Edges read and change the
//!   one it draws.
//! - Pure: nothing here reads or writes the suite folder.

#[cfg(test)]
use std::borrow::Cow;
use std::ops::RangeInclusive;

use craft_theme::edit::{self, Edit, Seed, ShapeValue};
use craft_theme::format::FormatErrors;
use craft_theme::{
    AccentSeeds, AppId, AppOverrides, Appearance, ColorToken, Contrast, EdgeSeed, Mode, ModePins, Pins, RadiusOffset, RadiusSeed, Rgba, ShapeSeed,
    Size, TextSize, ThemeDef, ThemeId, Variants,
};

use crate::theme_map::Kept;

/// The seeds the editor shows, in its order: the two that shape the whole theme, then the four
/// status colours.
pub const SEEDS: [Seed; 6] = [Seed::Accent, Seed::Neutral, Seed::Good, Seed::Warn, Seed::Bad, Seed::Info];

/// One colour in the editor's grid: a seed, or a part pinned as picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swatch {
    Seed(Seed),
    Part(Part),
}

/// The editor's colours: the two seeds that shape the whole theme, the parts, then the four status
/// colours.
#[cfg(test)]
pub const SWATCHES: [Swatch; 16] = [
    Swatch::Seed(Seed::Accent),
    Swatch::Seed(Seed::Neutral),
    Swatch::Part(Part::Background),
    Swatch::Part(Part::Header),
    Swatch::Part(Part::Buttons),
    Swatch::Part(Part::Fields),
    Swatch::Part(Part::Selected),
    Swatch::Part(Part::Menus),
    Swatch::Part(Part::Cards),
    Swatch::Part(Part::Borders),
    Swatch::Part(Part::Text),
    Swatch::Part(Part::Muted),
    Swatch::Seed(Seed::Good),
    Swatch::Seed(Seed::Warn),
    Swatch::Seed(Seed::Bad),
    Swatch::Seed(Seed::Info),
];

impl Swatch {
    pub fn label(self) -> &'static str {
        match self {
            Self::Seed(seed) => seed_label(seed),
            Self::Part(part) => part.label(),
        }
    }

    /// The colour shown in `mode`: a seed's own, or the part as the launcher draws `theme`.
    #[cfg(test)]
    pub fn color(self, theme: &ThemeDef, mode: Mode) -> Option<Rgba> {
        match self {
            Self::Seed(seed) => Some(seed_color(theme, seed, mode)),
            Self::Part(part) => {
                let token = part.tokens().first()?;
                let of_text = matches!(part, Part::Text | Part::Muted);
                let theme = text_theme(theme).filter(|_| of_text).map_or(Cow::Borrowed(theme), Cow::Owned);
                Some(craft_theme::resolve(&theme, standard(mode), launcher().as_ref()).tokens.color(*token))
            }
        }
    }

    /// `theme` with this colour set to `color` in `mode`; its other mode stays as it is. With `exact`
    /// a seed's own colour stays exact ([`set_exact`]); a part is always exact.
    pub fn set(self, theme: &ThemeDef, mode: Mode, color: Rgba, exact: bool) -> Result<ThemeDef, FormatErrors> {
        match self {
            Self::Seed(seed) => {
                let out = set_seed_in(theme, mode, seed, color)?;
                if exact { set_exact(&out, true) } else { Ok(out) }
            }
            Self::Part(part) => set_part_in(theme, mode, part, color),
        }
    }
}

/// The colour of suite token `path` where the launcher draws `theme` in `mode`: for a colour the
/// launcher has no token of its own for (Info), as the other apps draw it.
#[cfg(test)]
pub fn drawn_color(theme: &ThemeDef, mode: Mode, path: &str) -> Option<Rgba> {
    let token = ColorToken::from_path(path)?;
    Some(craft_theme::resolve(theme, standard(mode), launcher().as_ref()).tokens.color(token))
}

/// The modes `theme` has colours for. A theme file refuses a pin in a mode its variants leave out.
fn modes(theme: &ThemeDef) -> impl Iterator<Item = Mode> + use<> {
    let variants = theme.variants;
    [Mode::Light, Mode::Dark].into_iter().filter(move |&mode| variants.mode_for(mode) == mode)
}

/// `theme` with `part` pinned to `color` in `mode`, in the theme's own layer. It is cleared from that
/// mode of every layer first, so no app or high contrast pin hides it. A new Base keeps it
/// ([`set_seed_in`]).
pub fn set_part_in(theme: &ThemeDef, mode: Mode, part: Part, color: Rgba) -> Result<ThemeDef, FormatErrors> {
    let mut out = theme.clone();
    pin_part(&mut out, mode, part, color);
    if part == Part::Cards {
        hold_beside_cards(&mut out, mode, theme);
    }
    out.validate()?;
    Ok(out)
}

/// Pins `part` as [`set_part_in`] does. A pick in the very colour the theme has there without one
/// ([`is_own_pin`]) leaves the theme's layer as it was, so there the launcher's own layer has the pick
/// too, which tells it from the theme's pin ([`picked_color`]).
fn pin_part(theme: &mut ThemeDef, mode: Mode, part: Part, color: Rgba) {
    clear_pins_in(theme, &[mode], |own| part.tokens().contains(&own));
    let pins = || part.tokens().iter().map(|&token| (token, color));
    theme.pins.get_mut(mode).colors.extend(pins());
    if let Some(app) = launcher().filter(|_| is_own_pin(theme, mode, part)) {
        theme.apps.entry(app).or_default().pins.get_mut(mode).colors.extend(pins());
    }
}

/// The colours the suite derives from the card colour where a theme does not pin them. The pressed
/// state is not here: it follows the hovered one.
const BESIDE_CARDS: [ColorToken; 10] = [
    ColorToken::SurfaceBackground,
    ColorToken::SurfaceSunken,
    ColorToken::SurfaceRaised,
    ColorToken::SurfaceChrome,
    ColorToken::SurfaceControl,
    ColorToken::LineBorder,
    ColorToken::LineControlEdge,
    ColorToken::LineDivider,
    ColorToken::StateHover,
    ColorToken::StateSelected,
];

/// Pins each of [`BESIDE_CARDS`] that the card pick moved in `mode` as `before` draws it, the same
/// theme without the pick. A theme can also name the card colour for one (Classic's page does):
/// that reference goes.
///
/// A colour with a swatch of its own goes in the launcher's layer only, where it is no pick
/// ([`picked_color`]): it still follows a new Base, which clears these pins ([`set_seed_in`]).
fn hold_beside_cards(theme: &mut ThemeDef, mode: Mode, before: &ThemeDef) {
    let Some(app) = launcher() else { return };
    let drawn = |theme: &ThemeDef| craft_theme::resolve(theme, standard(mode), Some(&app)).tokens;
    let (was, now) = (drawn(before), drawn(theme));
    for token in BESIDE_CARDS.into_iter().filter(|&token| now.color(token) != was.color(token)) {
        if let Some(own) = theme.apps.get_mut(&app) {
            own.pins.get_mut(mode).refs.remove(&token);
        }
        let has_swatch = Part::ALL.iter().any(|part| part.tokens().contains(&token));
        let layer = if has_swatch { &mut theme.apps.entry(app.clone()).or_default().pins } else { &mut theme.pins };
        let pins = layer.get_mut(mode);
        pins.refs.remove(&token);
        pins.colors.insert(token, was.color(token));
    }
}

/// The launcher's id among a theme's app overrides.
fn launcher() -> Option<AppId> {
    AppId::parse(crate::theme_suite::APP_ID).ok()
}

/// `mode` at standard contrast. Size and text size change no colour.
fn standard(mode: Mode) -> Appearance {
    Appearance { mode, contrast: Contrast::Standard, size: Size::Comfortable, text_size: TextSize::Small, reduced_motion: false }
}

/// The shape the launcher draws `theme` with: its own, when the theme gives it one, else the theme's.
fn drawn_shape(theme: &ThemeDef) -> Option<ShapeSeed> {
    let own = launcher().and_then(|app| theme.apps.get(&app)).and_then(|own| own.shape);
    // An app's shape lies over the theme's key by key, as the suite resolves it.
    match (own, theme.shape) {
        (Some(own), Some(base)) => Some(own.over(base)),
        (own, base) => own.or(base),
    }
}

/// `theme` with `value` on its shape, which the other apps draw, and on the launcher's own shape
/// when it has one, which the launcher draws in its place. Either alone would leave the launcher or
/// the other apps as they were.
fn set_shape(theme: &ThemeDef, value: ShapeValue) -> Result<ThemeDef, FormatErrors> {
    let mut out = edit::apply(theme, &Edit::SetShape(value))?;
    let Some(app) = launcher() else { return Ok(out) };
    let Some(own) = out.apps.get(&app).and_then(|block| block.shape) else { return Ok(out) };
    // craft-theme edits a theme's shape only, so the launcher's is edited as one, on a copy.
    let mut scratch = out.clone();
    scratch.shape = Some(own);
    let edited = edit::apply(&scratch, &Edit::SetShape(value))?.shape;
    if let Some(block) = out.apps.get_mut(&app) {
        block.shape = edited;
    }
    out.validate()?;
    Ok(out)
}

/// The seed's name in the editor.
pub fn seed_label(seed: Seed) -> &'static str {
    match seed {
        Seed::Accent => crate::i18n::t("Accent"),
        Seed::Neutral => crate::i18n::t("Base"),
        Seed::Good => crate::i18n::t("Success"),
        Seed::Warn => crate::i18n::t("Warning"),
        Seed::Bad => crate::i18n::t("Error"),
        Seed::Info => crate::i18n::t("Info"),
    }
}

/// The seed's colour in `mode`, with that mode's override applied.
pub fn seed_color(theme: &ThemeDef, seed: Seed, mode: Mode) -> Rgba {
    let seeds = theme.seeds_for(mode);
    match seed {
        Seed::Neutral => seeds.neutral,
        Seed::Accent => seeds.accent,
        Seed::Good => seeds.status.good,
        Seed::Warn => seeds.status.warn,
        Seed::Bad => seeds.status.bad,
        Seed::Info => seeds.status.info,
    }
}

/// The colour families a seed derives, as token path prefixes. The accent is not listed:
/// `with_accent` finds its colours itself.
fn derived_prefixes(seed: Seed) -> &'static [&'static str] {
    match seed {
        Seed::Neutral => &["surface.", "text.", "line.", "state."],
        Seed::Good => &["status.good."],
        Seed::Warn => &["status.warn."],
        Seed::Bad => &["status.bad."],
        Seed::Info => &["status.info."],
        Seed::Accent => &[],
    }
}

/// Removes the colour pins and references of the tokens `drop` names from every layer and mode.
fn clear_pins(theme: &mut ThemeDef, drop: impl Fn(ColorToken) -> bool) {
    clear_pins_in(theme, &[Mode::Light, Mode::Dark], drop);
}

/// [`clear_pins`] in `modes` only. An app's block that this leaves empty goes too, so a pick marked
/// there ([`pin_part`]) leaves nothing behind.
fn clear_pins_in(theme: &mut ThemeDef, modes: &[Mode], drop: impl Fn(ColorToken) -> bool) {
    let empty = AppOverrides::default();
    let had: Vec<AppId> = theme.apps.iter().filter(|(_, own)| **own != empty).map(|(app, _)| app.clone()).collect();
    let apps = theme.apps.values_mut().flat_map(|app| [&mut app.pins, &mut app.high_contrast]);
    for layer in [&mut theme.pins, &mut theme.high_contrast].into_iter().chain(apps) {
        for &mode in modes {
            let Pins { colors, refs } = layer.get_mut(mode);
            colors.retain(|token, _| !drop(*token));
            refs.retain(|token, _| !drop(*token));
        }
    }
    theme.apps.retain(|app, own| *own != empty || !had.contains(app));
}

/// The colour `part` was picked in for `mode`, or `None` when nobody picked it there: it is pinned to
/// one colour, and not as the theme has it without a pick ([`is_own_pin`]) unless it is marked as a
/// pick ([`pin_part`]).
fn picked_color(theme: &ThemeDef, mode: Mode, part: Part) -> Option<Rgba> {
    let pinned = |layer: &ModePins, color| part.tokens().iter().all(|token| layer.get(mode).colors.get(token) == Some(&color));
    let color = *theme.pins.get(mode).colors.get(part.tokens().first()?)?;
    let marked = || launcher().and_then(|app| theme.apps.get(&app)).is_some_and(|own| pinned(&own.pins, color));
    (pinned(&theme.pins, color) && (!is_own_pin(theme, mode, part) || marked())).then_some(color)
}

/// Whether `theme` can have the pin of `part` in `mode` without a pick: from a built-in theme, or for
/// the page from Exact colors, which pins it to Base ([`set_exact`]).
fn is_own_pin(theme: &ThemeDef, mode: Mode, part: Part) -> bool {
    let of_exact = || theme.pins.get(mode).colors.get(&ColorToken::SurfaceBackground) == Some(&seed_color(theme, Seed::Neutral, mode));
    (part == Part::Background && of_exact()) || is_built_in_pin(theme, mode, part)
}

/// Whether only Base changes `token`: no swatch of its own does.
fn is_of_base(token: ColorToken) -> bool {
    derived_prefixes(Seed::Neutral).iter().any(|prefix| token.path().starts_with(prefix))
        && !Part::ALL.iter().any(|part| part.tokens().contains(&token))
}

/// Whether `theme` has `part` in `mode` as a built-in theme (the suite's or the launcher's own) pins
/// it, and its Base was not changed there since: another colour that only Base changes is still the
/// built-in's. A new Base clears those, so without them a pin is a pick, whatever its colour.
///
/// shortcut: a theme that is no built-in's copy (made in ThemeCraft, or shared by someone) has its
/// own pins taken for picks, so a new Base leaves them. Compare with the theme the draft was copied
/// from once drafts record it (`based_on`).
fn is_built_in_pin(theme: &ThemeDef, mode: Mode, part: Part) -> bool {
    let launchers = crate::theme::Palette::ALL.into_iter().filter_map(crate::theme_suite::own_theme);
    craft_theme::builtins().iter().chain(launchers).filter(|own| own.variants == theme.variants).any(|own| {
        let (own, pins) = (&own.pins.get(mode).colors, &theme.pins.get(mode).colors);
        let untouched = own.iter().any(|(token, color)| is_of_base(*token) && pins.get(token) == Some(color));
        untouched && part.tokens().iter().all(|token| own.get(token) == pins.get(token))
    })
}

/// `theme` with `seed` set to `color` in `mode`, the colours that seed derives there no longer
/// pinned, so they follow it. A part the person picked ([`picked_color`]) keeps its pick, and the
/// theme's other mode stays as it is.
pub fn set_seed_in(theme: &ThemeDef, mode: Mode, seed: Seed, color: Rgba) -> Result<ThemeDef, FormatErrors> {
    let mut out = if seed == Seed::Accent { with_accent_in(theme, mode, color) } else { with_seed_in(theme, mode, seed, color)? };
    let unpicked = out.clone();
    // Both ways free colours that a pick has: Base every surface and text, and the accent the text on
    // each surface that shows it.
    if let Some(pick) = picked_color(theme, mode, Part::Cards) {
        pin_part(&mut out, mode, Part::Cards, pick);
        // Base frees the card colour and what is held beside it, which now follow the new Base.
        if seed == Seed::Neutral {
            hold_beside_cards(&mut out, mode, &unpicked);
        }
    }
    // After the cards: a colour held beside them would hide its own pick.
    for part in Part::ALL.into_iter().filter(|&part| part != Part::Cards) {
        if let Some(pick) = picked_color(theme, mode, part) {
            pin_part(&mut out, mode, part, pick);
        }
    }
    out.validate()?;
    Ok(out)
}

fn with_seed_in(theme: &ThemeDef, mode: Mode, seed: Seed, color: Rgba) -> Result<ThemeDef, FormatErrors> {
    let mut out = if theme.variants == Variants::Both {
        edit::apply(theme, &Edit::SetModeSeed { mode, seed, color: Some(color) })?
    } else {
        // The only mode it has: the theme's own seed is that mode's.
        let out = edit::apply(theme, &Edit::SetSeed { seed, color })?;
        if seed_color(&out, seed, mode) == color { out } else { edit::apply(&out, &Edit::SetModeSeed { mode, seed, color: None })? }
    };
    let prefixes = derived_prefixes(seed);
    clear_pins_in(&mut out, &[mode], |token| prefixes.iter().any(|prefix| token.path().starts_with(prefix)));
    Ok(out)
}

fn with_accent_in(theme: &ThemeDef, mode: Mode, color: Rgba) -> ThemeDef {
    if theme.variants != Variants::Both {
        return theme.with_accent(color);
    }
    let accent = |of: Mode| if of == mode { color } else { seed_color(theme, Seed::Accent, of) };
    let mut out = theme.with_accents(AccentSeeds { light: accent(Mode::Light), dark: accent(Mode::Dark) });
    // craft-theme frees the accent's colours in both modes: the other mode gets its own back.
    let other = if mode == Mode::Dark { Mode::Light } else { Mode::Dark };
    let restore = |to: &mut ModePins, from: &ModePins| *to.get_mut(other) = from.get(other).clone();
    restore(&mut out.pins, &theme.pins);
    restore(&mut out.high_contrast, &theme.high_contrast);
    for (app, own) in &mut out.apps {
        if let Some(from) = theme.apps.get(app) {
            restore(&mut own.pins, &from.pins);
            restore(&mut own.high_contrast, &from.high_contrast);
        }
    }
    out
}

/// [`set_seed_in`] each mode the theme has.
#[cfg(test)]
pub(crate) fn set_seed(theme: &ThemeDef, seed: Seed, color: Rgba) -> Result<ThemeDef, FormatErrors> {
    modes(theme).try_fold(theme.clone(), |theme, mode| set_seed_in(&theme, mode, seed, color))
}

/// [`set_part_in`] each mode the theme has.
#[cfg(test)]
pub(crate) fn set_part(theme: &ThemeDef, part: Part, color: Rgba) -> Result<ThemeDef, FormatErrors> {
    modes(theme).try_fold(theme.clone(), |theme, mode| set_part_in(&theme, mode, part, color))
}

/// The token that shows a seed's own colour: the page for Base, the accent fill for Accent, the
/// status text for the others.
fn exact_token(seed: Seed) -> Option<ColorToken> {
    ColorToken::from_path(match seed {
        Seed::Neutral => "surface.background",
        Seed::Accent => "accent.indicator",
        Seed::Good => "status.good.text",
        Seed::Warn => "status.warn.text",
        Seed::Bad => "status.bad.text",
        Seed::Info => "status.info.text",
    })
}

/// Whether `theme` shows its colours exactly as picked ([`set_exact`]): each seed's own token is
/// pinned to the seed in each mode the theme has. A picked page stands in for Base's.
pub fn is_exact(theme: &ThemeDef) -> bool {
    let page_picked = |seed, mode| seed == Seed::Neutral && picked_color(theme, mode, Part::Background).is_some();
    let shown = |seed, mode, token| theme.pins.get(mode).colors.get(&token) == Some(&seed_color(theme, seed, mode)) || page_picked(seed, mode);
    SEEDS.into_iter().all(|seed| exact_token(seed).is_some_and(|token| modes(theme).all(|mode| shown(seed, mode, token))))
}

/// `theme` with its colours exactly as picked (`exact`), or tuned from the seeds as the suite
/// derives them. Each seed's own token is cleared from every layer (an app's or high contrast's pin
/// would hide it); exact then pins it to the seed in each mode the theme has, in its own layer. A
/// picked page stays picked, on and off.
pub fn set_exact(theme: &ThemeDef, exact: bool) -> Result<ThemeDef, FormatErrors> {
    let tokens: Vec<(Seed, ColorToken)> = SEEDS.into_iter().filter_map(|seed| exact_token(seed).map(|token| (seed, token))).collect();
    let mut out = theme.clone();
    clear_pins(&mut out, |token| tokens.iter().any(|(_, own)| *own == token));
    if exact {
        for (seed, token) in tokens {
            for mode in modes(theme) {
                let color = seed_color(&out, seed, mode);
                out.pins.get_mut(mode).colors.insert(token, color);
            }
        }
    }
    for mode in modes(theme) {
        if let Some(pick) = picked_color(theme, mode, Part::Background) {
            pin_part(&mut out, mode, Part::Background, pick);
        }
    }
    if !exact {
        // The page was cleared with the exact colours, and would now follow a picked card colour.
        for mode in modes(theme).filter(|&mode| picked_color(theme, mode, Part::Cards).is_some()) {
            let mut unpicked = out.clone();
            clear_pins_in(&mut unpicked, &[mode], |token| Part::Cards.tokens().contains(&token));
            hold_beside_cards(&mut out, mode, &unpicked);
        }
    }
    out.validate()?;
    Ok(out)
}

/// The theme `theme` takes its text colours from: itself, tuned and with no surface picked. `None` for
/// a theme with neither Exact colors nor a picked surface, which is its own.
///
/// The suite tunes text nobody picked to every surface at once. A white Base is a white page in the
/// dark mode too, over dark cards, and the text became one mid grey on both, so turning Exact colors
/// on lost the text colours the editor showed (Jeremy, 22/12/2026). A picked surface did the same:
/// light tabs greyed the text on every page. Text on a surface picked far from the others is fitted
/// where it is painted (`text_surface`). A picked text colour is pinned, so it is the same either way.
pub(crate) fn text_theme(theme: &ThemeDef) -> Option<ThemeDef> {
    let surfaces = modes(theme).flat_map(|mode| Part::SURFACES.map(|part| (mode, part)));
    let picked: Vec<(Mode, Part)> = surfaces.filter(|&(mode, part)| picked_color(theme, mode, part).is_some()).collect();
    let tuned = is_exact(theme).then(|| set_exact(theme, false).ok()).flatten();
    if picked.is_empty() {
        return tuned;
    }
    let mut out = tuned.unwrap_or_else(|| theme.clone());
    for (mode, part) in picked {
        clear_pins_in(&mut out, &[mode], |token| part.tokens().contains(&token));
    }
    Some(out)
}

/// The theme editor's and Live preview's derived colours, picks and shape for one theme and mode,
/// resolved in one pass (one `craft_theme::resolve` for the theme, plus one for `text_theme` when
/// needed) so redraws do not re-resolve the theme or rescan built-ins every frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResolvedCustomize {
    part_colors: [Rgba; Part::ALL.len()],
    part_picked: [bool; Part::ALL.len()],
    /// The resolved `status.info.text` colour, for Live preview's Info badge.
    pub(crate) info_color: Rgba,
    /// Whether Exact colors is on ([`is_exact`]).
    pub(crate) is_exact: bool,
    /// The text colours Exact colors keeps as picked, indexed by `[Light, Dark]` ([`kept_text`]).
    kept_text: [Kept; 2],
    /// The corner preset drawn ([`Corners::of`]).
    pub(crate) corners: Option<Corners>,
    /// The roundness slider's position, or `None` for square corners.
    pub(crate) roundness: Option<f32>,
    /// The edge drawn ([`Edges::of`]).
    pub(crate) edges: Edges,
}

impl ResolvedCustomize {
    /// Resolves every value Customize and Live preview need for `theme` in `mode`.
    pub(crate) fn resolve(theme: &ThemeDef, mode: Mode) -> Self {
        let part_picked = Part::ALL.map(|part| picked_color(theme, mode, part).is_some());
        let is_exact = is_exact(theme);
        let kept_text = [Mode::Light, Mode::Dark].map(|m| kept_text(theme, m));
        let app = launcher();
        let base_tokens = craft_theme::resolve(theme, standard(mode), app.as_ref()).tokens;
        let text_tokens = text_theme(theme).map(|text_def| craft_theme::resolve(&text_def, standard(mode), app.as_ref()).tokens);
        let text_source = text_tokens.as_ref().unwrap_or(&base_tokens);
        let part_colors = Part::ALL.map(|part| {
            let tokens = if matches!(part, Part::Text | Part::Muted) { text_source } else { &base_tokens };
            tokens.color(part.tokens()[0])
        });
        let info_color = base_tokens.color(ColorToken::StatusInfoText);
        let corners = Corners::of(theme);
        // `shape.radius.control` depends only on the theme's shape and `Size::Comfortable`, not on `mode`.
        let roundness = (!drawn_square(theme)).then(|| base_tokens.shape.radius.control.clamp(*ROUNDNESS.start(), *ROUNDNESS.end()).round());
        let edges = Edges::of(theme);
        Self { part_colors, part_picked, info_color, is_exact, kept_text, corners, roundness, edges }
    }

    pub(crate) fn part_color(&self, part: Part) -> Rgba {
        self.part_colors[part.index()]
    }

    pub(crate) fn swatch_color(&self, swatch: Swatch, theme: &ThemeDef, mode: Mode) -> Rgba {
        match swatch {
            Swatch::Seed(seed) => seed_color(theme, seed, mode),
            Swatch::Part(part) => self.part_color(part),
        }
    }

    pub(crate) fn is_picked(&self, part: Part) -> bool {
        self.part_picked[part.index()]
    }

    pub(crate) fn base_is_covered(&self) -> bool {
        self.part_picked.iter().all(|&picked| picked)
    }

    pub(crate) fn kept_text(&self, mode: Mode) -> Kept {
        self.kept_text[usize::from(mode == Mode::Dark)]
    }
}

/// The text colours an exact `theme` keeps as picked in `mode` ([`picked_color`]). The others are
/// still fitted.
pub(crate) fn kept_text(theme: &ThemeDef, mode: Mode) -> Kept {
    let exact = is_exact(theme);
    let picked = |part| exact && picked_color(theme, mode, part).is_some();
    Kept { text: picked(Part::Text), muted: picked(Part::Muted) }
}

/// The corner presets: square, or the suite's standard radii, which follow Density; how round
/// is then the roundness slider's ([`set_roundness`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corners {
    Square,
    Rounded,
}

impl Corners {
    pub const ALL: [Self; 2] = [Self::Square, Self::Rounded];

    pub fn label(self) -> &'static str {
        match self {
            Self::Square => crate::i18n::t("Square"),
            Self::Rounded => crate::i18n::t("Rounded"),
        }
    }

    /// The preset `theme` draws, or `None` for radii set another way (in ThemeCraft). Radii set
    /// with the roundness slider ([`set_roundness`]) are Rounded.
    pub fn of(theme: &ThemeDef) -> Option<Self> {
        if drawn_square(theme) {
            return Some(Self::Square);
        }
        let (radius, offset) = drawn_shape(theme).map_or((None, None), |shape| (shape.radius, shape.radius_offset));
        match (radius, offset) {
            (Some(radius), None) if uniform_radius(&radius).is_some() => Some(Self::Rounded),
            (None, None) => Some(Self::Rounded),
            (None, Some(offset)) if offset == RadiusOffset::default() => Some(Self::Rounded),
            _ => None,
        }
    }

    /// `theme` with these corners. Its other shape fields stay.
    pub fn apply(self, theme: &ThemeDef) -> Result<ThemeDef, FormatErrors> {
        let (radius, offset) = match self {
            Self::Square => (Some(square()), None),
            Self::Rounded => (None, None),
        };
        // The radii are set whole, the button's among them: one of its own would keep buttons round
        // under Square.
        let out = set_shape(theme, ShapeValue::Radius(radius))?;
        set_shape(&out, ShapeValue::RadiusOffset(offset))
    }
}

/// Whether the launcher draws `theme` with square corners everywhere: every radius 0 and no offset
/// that rounds one again (as ThemeCraft can add, on the theme or on the launcher's own shape).
fn drawn_square(theme: &ThemeDef) -> bool {
    // An offset of 0 or less leaves a radius of 0 at 0: the suite never draws below 0.
    let rounds = |offset: RadiusOffset| [offset.control, offset.surface, offset.window, offset.panel].iter().flatten().any(|&by| by > 0.0);
    drawn_shape(theme).is_some_and(|shape| shape.radius == Some(square()) && !shape.radius_offset.is_some_and(rounds))
}

/// Square corners everywhere, switch and slider shapes included, as the launcher draws.
fn square() -> RadiusSeed {
    let zero = Some(0.0);
    RadiusSeed { control: zero, surface: zero, window: zero, panel: zero, button: zero, pill: zero }
}

/// The roundness slider's range: one radius, in points, that every element takes. A Comfortable
/// control is 34 points high (`density`), and a radius stops at half an element's height
/// (`theme_shape::corner`), so the top of the range turns buttons, fields and cells into pills.
pub const ROUNDNESS: RangeInclusive<f32> = 2.0..=24.0;

/// A pill's radius in a theme file ("full").
const FULL: f32 = 999.0;

/// One radius for every element; switches stay pills.
fn uniform(radius: f32) -> RadiusSeed {
    let all = Some(radius);
    RadiusSeed { control: all, surface: all, window: all, panel: all, button: all, pill: Some(FULL) }
}

/// The radius of a set the roundness slider made, if `set` is one.
fn uniform_radius(set: &RadiusSeed) -> Option<f32> {
    let r = set.control.filter(|&r| r > 0.0)?;
    [set.surface, set.window, set.panel, set.button].iter().all(|&other| other == Some(r)).then_some(r)
}

/// Where the roundness slider stands for `theme`: the radius it set, or the control radius the
/// theme's preset draws. `None` for square corners, which have no slider. Always a whole step
/// inside [`ROUNDNESS`], so drawing the slider never moves a radius set elsewhere (in ThemeCraft)
/// and starts a draft nobody asked for.
#[cfg(test)]
pub fn roundness(theme: &ThemeDef) -> Option<f32> {
    let on_slider = |radius: f32| radius.clamp(*ROUNDNESS.start(), *ROUNDNESS.end()).round();
    if drawn_square(theme) {
        return None;
    }
    // The radius as drawn, not as the file states it: a theme may set only some radii or add an
    // offset to them (in ThemeCraft), and the launcher's shape lies over the theme's.
    let drawn = craft_theme::resolve(theme, standard(Mode::Dark), launcher().as_ref()).tokens.shape.radius.control;
    Some(on_slider(drawn))
}

/// `theme` with every element at one `radius` (clamped to [`ROUNDNESS`]), presets and the button
/// radius cleared so nothing differs from it.
pub fn set_roundness(theme: &ThemeDef, radius: f32) -> Result<ThemeDef, FormatErrors> {
    let radius = radius.clamp(*ROUNDNESS.start(), *ROUNDNESS.end()).round();
    let out = set_shape(theme, ShapeValue::Radius(Some(uniform(radius))))?;
    set_shape(&out, ShapeValue::RadiusOffset(None))
}

/// The edge of controls and panels: flat, or a one-pixel two-tone bevel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edges {
    Flat,
    Bevel,
}

impl Edges {
    pub const ALL: [Self; 2] = [Self::Flat, Self::Bevel];

    pub fn label(self) -> &'static str {
        match self {
            Self::Flat => crate::i18n::t("Flat"),
            Self::Bevel => crate::i18n::t("Bevel"),
        }
    }

    /// The edge `theme` draws; a theme that sets none is flat.
    pub fn of(theme: &ThemeDef) -> Self {
        match drawn_shape(theme).and_then(|shape| shape.edge) {
            Some(EdgeSeed::Bevel { .. }) => Self::Bevel,
            Some(EdgeSeed::Flat) | None => Self::Flat,
        }
    }

    pub fn apply(self, theme: &ThemeDef) -> Result<ThemeDef, FormatErrors> {
        let edge = match self {
            Self::Flat => EdgeSeed::Flat,
            Self::Bevel => EdgeSeed::Bevel { width: 1.0 },
        };
        set_shape(theme, ShapeValue::Edge(Some(edge)))
    }
}

/// A `user.` id made from `name`: lowercase letters and digits joined by hyphens. The library picks
/// a free one if it is taken (import as copy).
pub fn user_id(name: &str) -> Option<ThemeId> {
    let lower: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let slug: Vec<&str> = lower.split('-').filter(|part| !part.is_empty()).collect();
    let slug = slug.join("-");
    // A collision suffix must survive truncation, or every numbered copy of a
    // long name would map to the very same id. Slugs are ASCII at this point.
    let slug = if slug.len() > 40 {
        if let Some((stem, suffix)) = slug.rsplit_once('-')
            && !suffix.is_empty()
            && suffix.len() < 39
            && suffix.bytes().all(|byte| byte.is_ascii_digit())
        {
            let stem = &stem[..stem.len().min(40 - suffix.len() - 1)];
            format!("{}-{suffix}", stem.trim_end_matches('-'))
        } else {
            slug[..40].trim_end_matches('-').to_owned()
        }
    } else {
        slug
    };
    ThemeId::parse_user(&format!("user.{slug}")).or_else(|_| ThemeId::parse_user("user.launcher-theme")).ok()
}

/// A copy of `theme` named `name`, with a `user.` id and a first version, for the library.
pub fn copy_named(theme: &ThemeDef, name: &str) -> Option<ThemeDef> {
    let mut copy = theme.clone();
    copy.id = user_id(name)?;
    name.clone_into(&mut copy.name);
    copy.version = 1;
    Some(copy)
}

#[path = "theme_draft_part.rs"]
mod part;
pub use part::Part;

#[path = "theme_draft_release.rs"]
mod release;
#[cfg(test)]
pub(crate) use release::{base_is_covered, is_picked};
pub(crate) use release::{release_part_in, rest_track};

#[cfg(test)]
#[path = "theme_draft_tests.rs"]
mod tests;
