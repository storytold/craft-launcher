//! The launcher follows the suite theme: its own palettes as theme files, the suite default, and a
//! change made in another app.

use craft_theme::{Appearance, ColorToken, Contrast, ContrastChoice, Mode, SuiteChoice, TextSize, ThemeDef, ThemeId, builtins, format};
use craft_theme_store::{Op, SelectionChange};

use super::*;

fn builtin(id: &ThemeId) -> Option<ThemeDef> {
    builtins().iter().find(|theme| theme.id == *id).cloned()
}

fn wanted(source: ThemeSource) -> Wanted {
    Wanted { source, compact: false, text_percent: 100 }
}

fn chosen(id: &str) -> SuiteChoice {
    let id = ThemeId::parse(id).ok();
    SuiteChoice { theme_light: id.clone(), theme_dark: id, ..SuiteChoice::default() }
}

/// The launcher's theme files resolve to its palettes exactly, in both modes and densities.
#[test]
fn own_theme_files_draw_the_launcher_palettes() {
    for (source, palette) in
        [(ThemeSource::ArtCraft, Palette::ArtCraft), (ThemeSource::Legacy, Palette::Legacy), (ThemeSource::Classic, Palette::Classic)]
    {
        for compact in [false, true] {
            let look = resolve(Wanted { compact, ..wanted(source) }, &SuiteChoice::default(), &builtin);
            assert_eq!(look.dark, Tokens::of(palette, true), "{palette:?} dark");
            assert_eq!(look.light, Tokens::of(palette, false), "{palette:?} light");
            assert_eq!(look.palette, palette);
        }
    }
}

/// With nothing chosen in the suite, and with the suite default chosen, the launcher looks as it
/// always has.
#[test]
fn the_suite_default_draws_the_launcher_as_before() {
    for suite in [SuiteChoice::default(), chosen(craft_theme::SUITE_DEFAULT), chosen(craft_theme::APP_DEFAULT)] {
        let look = resolve(wanted(ThemeSource::Suite), &suite, &builtin);
        assert_eq!((look.dark, look.light), (Tokens::of(Palette::ArtCraft, true), Tokens::of(Palette::ArtCraft, false)), "{suite:?}");
    }
}

/// Another suite theme changes the launcher's colours; pinning ArtCraft in the launcher ignores it.
#[test]
fn a_suite_theme_restyles_the_launcher_unless_pinned() {
    let graphite = chosen("craft.graphite");
    let followed = resolve(wanted(ThemeSource::Suite), &graphite, &builtin);
    assert_ne!(followed.dark, Tokens::of(Palette::ArtCraft, true));
    assert_eq!(followed.palette, Palette::ArtCraft, "a suite theme fills unnamed colours from ArtCraft");
    let pinned = resolve(wanted(ThemeSource::ArtCraft), &graphite, &builtin);
    assert_eq!(pinned.dark, Tokens::of(Palette::ArtCraft, true));
}

/// Chosen in the suite, the Legacy theme brings all of its colours, those without a suite token too.
#[test]
fn the_legacy_theme_chosen_in_the_suite_brings_its_colours() {
    let look = resolve(wanted(ThemeSource::Suite), &chosen("artcraft-launcher.legacy"), &builtin);
    assert_eq!(look.palette, Palette::Legacy);
    assert_eq!(look.light, Tokens::of(Palette::Legacy, false));
}

/// ThemeCraft can open the launcher's files: they parse, use ids a user may hold, pin every suite
/// token the launcher reads, and are square.
#[test]
fn own_theme_files_are_suite_theme_files() {
    for palette in Palette::ALL {
        let theme = format::parse(own_theme_file(palette)).map(|parsed| parsed.theme);
        let theme = theme.unwrap_or_else(|error| panic!("{palette:?}: {error}"));
        assert!(ThemeId::parse_user(theme.id.as_str()).is_ok(), "{palette:?}: reserved id");
        for mode in [Mode::Light, Mode::Dark] {
            for path in crate::theme_map::MAP {
                let token = ColorToken::from_path(path).unwrap_or_else(|| panic!("{path} is not a suite token"));
                assert!(theme.pins.get(mode).get(token).is_some(), "{palette:?} {mode:?} does not pin {path}");
            }
        }
        let appearance =
            Appearance { mode: Mode::Dark, contrast: Contrast::Standard, size: Size::Comfortable, text_size: TextSize::Small, reduced_motion: false };
        let resolved = craft_theme::resolve(&theme, appearance, None);
        assert_eq!(resolved.tokens.shape.radius.control, 0.0, "{palette:?} has round controls");
    }
}

/// Every built-in suite theme, in standard and high contrast: the looks the contrast tests in
/// `theme.rs` also hold to the launcher's minimums.
pub(crate) fn every_suite_look() -> Vec<Tokens> {
    let mut looks = Vec::new();
    for theme in builtins() {
        for contrast in [ContrastChoice::Standard, ContrastChoice::High] {
            let suite = SuiteChoice { contrast: Some(contrast), ..chosen(theme.id.as_str()) };
            let look = resolve(wanted(ThemeSource::Suite), &suite, &builtin);
            looks.extend([look.dark, look.light]);
        }
    }
    looks
}

/// A theme another app picks reaches the launcher at its next refresh, without a restart.
#[test]
fn a_choice_made_in_another_app_is_followed_live() {
    let mut suite = SuiteTheme::memory(wanted(ThemeSource::Suite));
    suite.refresh(wanted(ThemeSource::Suite));
    let before = (suite.look().dark, suite.revision());
    let graphite = builtin(&ThemeId::parse("craft.graphite").unwrap_or_else(|_| ThemeId::suite_default()));
    let Some(graphite) = graphite else { panic!("no Graphite built-in") };
    let base = suite.watch().snapshot().accepted.clone();
    suite.watch().request(Op::Update { base, change: SelectionChange::pick_theme(&graphite) });
    assert!(suite.refresh(wanted(ThemeSource::Suite)), "the new choice changes the look");
    assert_ne!(suite.look().dark, before.0);
    assert!(suite.revision() > before.1);
    assert!(!suite.refresh(wanted(ThemeSource::Suite)), "nothing new: nothing to resolve");
    let [_, dark] = &suite.look().themes;
    assert_eq!(dark.as_ref().map(|theme| theme.id.clone()), Some(graphite.id));
}

/// High contrast chosen in the suite reaches the Fonts page's runtime, not only the launcher's own
/// colours, and Standard stays Standard.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_suites_contrast_reaches_the_fonts_page() {
    let mut framework = crate::framework::Framework::new();
    for (choice, shown) in [(ContrastChoice::High, Contrast::High), (ContrastChoice::Standard, Contrast::Standard)] {
        let suite = SuiteChoice { contrast: Some(choice), ..chosen("craft.graphite") };
        framework.set_look(&resolve(wanted(ThemeSource::Suite), &suite, &builtin));
        assert_eq!(framework.root(Mode::Dark).contrast, ContrastChoice::from(shown));
    }
}

/// A theme can pin page surfaces no one text colour reads on. The panel keeps its colour and the
/// others come nearer it, so text still reads on all of them, and on the controls and menus that
/// share its colour.
#[test]
fn text_reads_on_surfaces_pinned_far_apart() {
    let Some(theme) = builtin(&ThemeId::suite_default()) else { panic!("no suite default") };
    for mode in [Mode::Light, Mode::Dark] {
        let appearance =
            Appearance { mode, contrast: Contrast::Standard, size: Size::Comfortable, text_size: TextSize::Small, reduced_motion: false };
        let mut color = craft_theme::resolve(&theme, appearance, None).tokens.color;
        color.surface.sunken = craft_theme::Rgba([0xff, 0xff, 0xff, 0xff]);
        color.surface.panel = craft_theme::Rgba([0x00, 0x00, 0x00, 0xff]);
        let grey = craft_theme::Rgba([0x95, 0x95, 0x95, 0xff]);
        (color.surface.background, color.surface.control, color.surface.raised) = (grey, grey, grey);
        let black = craft_theme::Rgba([0x00, 0x00, 0x00, 0xff]);
        (color.text.normal, color.text.muted) = (black, black);
        let mut t = crate::theme_map::tokens(&color, mode == Mode::Dark, None, Palette::ArtCraft);
        assert_eq!(t.surface, egui::Color32::BLACK, "the panel keeps its colour");
        let mut backgrounds = vec![t.surface, t.danger_hover];
        backgrounds.extend(crate::theme_map::text_backgrounds(&mut t).map(|on| *on));
        let mut texts = vec![t.muted];
        texts.extend(crate::theme_map::text_colors(&mut t).map(|text| *text));
        for text in texts {
            for &on in &backgrounds {
                let ratio = craft_theme::contrast_ratio(text.into(), on.into());
                assert!(ratio >= 4.5, "{mode:?} {text:?} on {on:?}: {ratio:.2}");
            }
        }
    }
}
