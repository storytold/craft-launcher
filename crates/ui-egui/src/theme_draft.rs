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
//! - The header, the buttons, the cards and the text have no seed: the editor pins their colours as picked
//!   ([`Part`]).
//! - The launcher draws a theme's shape unless the theme gives the launcher a shape of its own (the
//!   suite default does, to keep it square); Corners, the roundness and Edges read and change the
//!   one it draws.
//! - Pure: nothing here reads or writes the suite folder.

use std::ops::RangeInclusive;

use craft_theme::edit::{self, Edit, Seed, ShapeValue};
use craft_theme::format::FormatErrors;
use craft_theme::{
    AppId, AppOverrides, Appearance, ColorToken, Contrast, EdgeSeed, Mode, ModePins, Pins, RadiusOffset, RadiusSeed, Rgba, ShapeSeed, Size, TextSize,
    ThemeDef, ThemeId, Variants,
};
use std::borrow::Cow;

use crate::theme_map::Kept;

/// The seeds the editor shows, in its order: the two that shape the whole theme, then the four
/// status colours.
pub const SEEDS: [Seed; 6] = [Seed::Accent, Seed::Neutral, Seed::Good, Seed::Warn, Seed::Bad, Seed::Info];

/// A colour the editor pins as picked, beside the seeds: it has no seed of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The header bar (`surface.chrome`).
    Header,
    /// Buttons, the header's among them (`surface.control`).
    Buttons,
    /// Cards and the boxes on a page (`surface.panel`).
    Cards,
    /// Headings, names and the text of controls (`text.normal`). The editor calls it Headings.
    Text,
    /// Descriptions and other secondary text (`text.muted`), which the editor calls Body. The faint
    /// text of small labels (`text.faint`) goes with it, or it would stay the old colour beside it.
    Muted,
}

impl Part {
    pub const ALL: [Self; 5] = [Self::Header, Self::Buttons, Self::Cards, Self::Text, Self::Muted];

    pub fn label(self) -> &'static str {
        match self {
            Self::Header => crate::i18n::t("Header"),
            Self::Buttons => crate::i18n::t("Buttons"),
            Self::Cards => crate::i18n::t("Cards"),
            Self::Text => crate::i18n::t("Headings"),
            Self::Muted => crate::i18n::t("Body"),
        }
    }

    /// The token this colour is read from, and those pinned with it.
    fn tokens(self) -> &'static [ColorToken] {
        match self {
            Self::Header => &[ColorToken::SurfaceChrome],
            Self::Buttons => &[ColorToken::SurfaceControl],
            Self::Cards => &[ColorToken::SurfacePanel],
            Self::Text => &[ColorToken::TextNormal],
            Self::Muted => &[ColorToken::TextMuted, ColorToken::TextFaint],
        }
    }
}

/// One colour in the editor's grid: a seed, or a part pinned as picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swatch {
    Seed(Seed),
    Part(Part),
}

/// The editor's colours, in its order: the two seeds that shape the whole theme, the header, the
/// buttons, the cards and the text, then the four status colours.
pub const SWATCHES: [Swatch; 11] = [
    Swatch::Seed(Seed::Accent),
    Swatch::Seed(Seed::Neutral),
    Swatch::Part(Part::Header),
    Swatch::Part(Part::Buttons),
    Swatch::Part(Part::Cards),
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

    /// `theme` with this colour set to `color`. With `exact` a seed's own colour stays exact
    /// ([`set_exact`]); a part is always exact.
    pub fn set(self, theme: &ThemeDef, color: Rgba, exact: bool) -> Result<ThemeDef, FormatErrors> {
        match self {
            Self::Seed(seed) => {
                let out = set_seed(theme, seed, color)?;
                if exact { set_exact(&out, true) } else { Ok(out) }
            }
            Self::Part(part) => set_part(theme, part, color),
        }
    }
}

/// The colour of suite token `path` where the launcher draws `theme` in `mode`: for a colour the
/// launcher has no token of its own for (Info), as the other apps draw it.
pub fn drawn_color(theme: &ThemeDef, mode: Mode, path: &str) -> Option<Rgba> {
    let token = ColorToken::from_path(path)?;
    Some(craft_theme::resolve(theme, standard(mode), launcher().as_ref()).tokens.color(token))
}

/// The modes `theme` has colours for. A theme file refuses a pin in a mode its variants leave out.
fn modes(theme: &ThemeDef) -> impl Iterator<Item = Mode> + use<> {
    let variants = theme.variants;
    [Mode::Light, Mode::Dark].into_iter().filter(move |&mode| variants.mode_for(mode) == mode)
}

/// `theme` with `part` pinned to `color` in each mode it has, in the theme's own layer. It is cleared from
/// every layer first, so no app or high contrast pin hides it. A new Base keeps it ([`set_seed`]).
pub fn set_part(theme: &ThemeDef, part: Part, color: Rgba) -> Result<ThemeDef, FormatErrors> {
    let mut out = theme.clone();
    pin_part(&mut out, part, color);
    out.validate()?;
    Ok(out)
}

/// Pins `part` as [`set_part`] does. A pick in the very colour a built-in theme pins the part to
/// leaves the theme's layer as it was, so there the launcher's own layer has the pick too, which
/// tells it from the built-in's pin ([`picked_color`]).
fn pin_part(theme: &mut ThemeDef, part: Part, color: Rgba) {
    clear_pins(theme, |own| part.tokens().contains(&own));
    let pins = || part.tokens().iter().map(|&token| (token, color));
    for mode in modes(theme) {
        theme.pins.get_mut(mode).colors.extend(pins());
    }
    if let Some(app) = launcher().filter(|_| is_built_in_pin(theme, part)) {
        for mode in modes(theme) {
            theme.apps.entry(app.clone()).or_default().pins.get_mut(mode).colors.extend(pins());
        }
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

/// Removes the colour pins and references of the tokens `drop` names from every layer. An app's
/// block that this leaves empty goes too, so a pick marked there ([`pin_part`]) leaves nothing behind.
fn clear_pins(theme: &mut ThemeDef, drop: impl Fn(ColorToken) -> bool) {
    let empty = AppOverrides::default();
    let had: Vec<AppId> = theme.apps.iter().filter(|(_, own)| **own != empty).map(|(app, _)| app.clone()).collect();
    let apps = theme.apps.values_mut().flat_map(|app| [&mut app.pins, &mut app.high_contrast]);
    for layer in [&mut theme.pins, &mut theme.high_contrast].into_iter().chain(apps) {
        for pins in [&mut layer.light, &mut layer.dark] {
            let Pins { colors, refs } = pins;
            colors.retain(|token, _| !drop(*token));
            refs.retain(|token, _| !drop(*token));
        }
    }
    theme.apps.retain(|app, own| *own != empty || !had.contains(app));
}

/// The colour `part` was picked in, or `None` when nobody picked it. A pick is pinned to one colour in
/// every mode the theme has, as [`set_part`] does. The suite's and the launcher's own pins differ by
/// mode, and those of a built-in theme of one mode are known by [`is_built_in_pin`].
fn picked_color(theme: &ThemeDef, part: Part) -> Option<Rgba> {
    let pinned =
        |layer: &ModePins, color| modes(theme).all(|mode| part.tokens().iter().all(|token| layer.get(mode).colors.get(token) == Some(&color)));
    let color = *theme.pins.get(modes(theme).next()?).colors.get(part.tokens().first()?)?;
    let marked = || launcher().and_then(|app| theme.apps.get(&app)).is_some_and(|own| pinned(&own.pins, color));
    (pinned(&theme.pins, color) && (!is_built_in_pin(theme, part) || marked())).then_some(color)
}

/// Whether `theme` has `part` as a built-in theme of one mode pins it, and its Base was not changed
/// since: the built-in's lines are still pinned. A new Base clears those, and no part or accent sets
/// them, so without them a pin is a pick, whatever its colour.
///
/// shortcut: a one-mode theme that is no built-in's copy (made in ThemeCraft, or shared by someone)
/// has its own pins taken for picks, so a new Base leaves them. Compare with the theme the draft was
/// copied from once drafts record it (`based_on`).
fn is_built_in_pin(theme: &ThemeDef, part: Part) -> bool {
    craft_theme::builtins().iter().filter(|own| own.variants != Variants::Both && own.variants == theme.variants).any(|own| {
        modes(own).all(|mode| {
            let (own, pins) = (&own.pins.get(mode).colors, &theme.pins.get(mode).colors);
            let untouched = own.iter().any(|(token, color)| token.path().starts_with("line.") && pins.get(token) == Some(color));
            untouched && part.tokens().iter().all(|token| own.get(token) == pins.get(token))
        })
    })
}

/// `theme` with `seed` set to `color` in both modes, the colours that seed derives no longer
/// pinned, so they follow it. A part the person picked ([`picked_color`]) keeps its pick.
pub fn set_seed(theme: &ThemeDef, seed: Seed, color: Rgba) -> Result<ThemeDef, FormatErrors> {
    let mut out = if seed == Seed::Accent {
        theme.with_accent(color)
    } else {
        let mut out = edit::apply(theme, &Edit::SetSeed { seed, color })?;
        for mode in [Mode::Light, Mode::Dark] {
            if seed_color(&out, seed, mode) != color {
                out = edit::apply(&out, &Edit::SetModeSeed { mode, seed, color: None })?;
            }
        }
        let prefixes = derived_prefixes(seed);
        clear_pins(&mut out, |token| prefixes.iter().any(|prefix| token.path().starts_with(prefix)));
        out
    };
    // Both ways free colours that a pick has: Base every surface and text, and `with_accent` the
    // text on each surface that shows the accent.
    for part in Part::ALL {
        if let Some(pick) = picked_color(theme, part) {
            pin_part(&mut out, part, pick);
        }
    }
    out.validate()?;
    Ok(out)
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
/// pinned to the seed in each mode the theme has.
pub fn is_exact(theme: &ThemeDef) -> bool {
    SEEDS.into_iter().all(|seed| {
        exact_token(seed)
            .is_some_and(|token| modes(theme).all(|mode| theme.pins.get(mode).colors.get(&token) == Some(&seed_color(theme, seed, mode))))
    })
}

/// `theme` with its colours exactly as picked (`exact`), or tuned from the seeds as the suite
/// derives them. Each seed's own token is cleared from every layer (an app's or high contrast's pin
/// would hide it); exact then pins it to the seed in each mode the theme has, in its own layer.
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
    out.validate()?;
    Ok(out)
}

/// The theme an exact `theme` takes its text colours from: itself, tuned. `None` for a theme that is
/// not exact, which is its own.
///
/// The suite tunes text nobody picked to the pinned page. A white Base is a white page in the dark
/// mode too, over dark cards, and the text became one mid grey on both, so turning Exact colors on
/// lost the text colours the editor showed (Jeremy, 22/12/2026). A picked text colour is pinned,
/// so it is the same in both themes.
pub(crate) fn text_theme(theme: &ThemeDef) -> Option<ThemeDef> {
    is_exact(theme).then(|| set_exact(theme, false).ok()).flatten()
}

/// The text colours an exact `theme` keeps as picked ([`picked_color`]). The others are still fitted.
pub(crate) fn kept_text(theme: &ThemeDef) -> Kept {
    let exact = is_exact(theme);
    let picked = |part| exact && picked_color(theme, part).is_some();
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
    let slug: String = slug.join("-").chars().take(40).collect();
    let slug = slug.trim_end_matches('-');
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

#[cfg(test)]
#[path = "theme_draft_tests.rs"]
mod tests;
