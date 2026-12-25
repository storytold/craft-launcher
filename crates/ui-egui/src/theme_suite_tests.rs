//! The launcher follows the suite theme: its own palettes as theme files, the suite default, and a
//! change made in another app.

use craft_theme::{Appearance, ColorToken, Contrast, ContrastChoice, Mode, SuiteChoice, TextSize, ThemeDef, ThemeId, builtins, format};
use craft_theme_store::{Op, SelectionChange};

use super::*;

fn builtin(id: &ThemeId) -> Option<ThemeDef> {
    builtins().iter().find(|theme| theme.id == *id).cloned()
}

fn wanted(source: ThemeSource) -> Wanted {
    Wanted { source, own: None, compact: false, text_percent: 100 }
}

fn chosen(id: &str) -> SuiteChoice {
    let id = ThemeId::parse(id).ok();
    SuiteChoice { theme_light: id.clone(), theme_dark: id, ..SuiteChoice::default() }
}

/// The launcher's two theme files resolve to its palettes exactly, in both modes and densities.
#[test]
fn own_theme_files_draw_the_launcher_palettes() {
    for (source, palette) in [(ThemeSource::ArtCraft, Palette::ArtCraft), (ThemeSource::Legacy, Palette::Legacy)] {
        for compact in [false, true] {
            let look = resolve(&Wanted { compact, ..wanted(source) }, &SuiteChoice::default(), None, &builtin);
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
        let look = resolve(&wanted(ThemeSource::Suite), &suite, None, &builtin);
        assert_eq!((look.dark, look.light), (Tokens::of(Palette::ArtCraft, true), Tokens::of(Palette::ArtCraft, false)), "{suite:?}");
    }
}

/// Another suite theme changes the launcher's colours; pinning ArtCraft in the launcher ignores it.
#[test]
fn a_suite_theme_restyles_the_launcher_unless_pinned() {
    let graphite = chosen("craft.graphite");
    let followed = resolve(&wanted(ThemeSource::Suite), &graphite, None, &builtin);
    assert_ne!(followed.dark, Tokens::of(Palette::ArtCraft, true));
    assert_eq!(followed.palette, Palette::ArtCraft, "a suite theme fills unnamed colours from ArtCraft");
    let pinned = resolve(&wanted(ThemeSource::ArtCraft), &graphite, None, &builtin);
    assert_eq!(pinned.dark, Tokens::of(Palette::ArtCraft, true));
}

/// Chosen in the suite, the Legacy theme brings all of its colours, those without a suite token too.
#[test]
fn the_legacy_theme_chosen_in_the_suite_brings_its_colours() {
    let look = resolve(&wanted(ThemeSource::Suite), &chosen("artcraft-launcher.legacy"), None, &builtin);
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
            let look = resolve(&wanted(ThemeSource::Suite), &suite, None, &builtin);
            looks.extend([look.dark, look.light]);
        }
    }
    looks
}

/// A theme another app picks reaches the launcher at its next refresh, without a restart.
#[test]
fn a_choice_made_in_another_app_is_followed_live() {
    let mut suite = SuiteTheme::memory(&wanted(ThemeSource::Suite));
    suite.refresh(&wanted(ThemeSource::Suite));
    let before = (suite.look().dark, suite.revision());
    let graphite = builtin(&ThemeId::parse("craft.graphite").unwrap_or_else(|_| ThemeId::suite_default()));
    let Some(graphite) = graphite else { panic!("no Graphite built-in") };
    let base = suite.watch().snapshot().accepted.clone();
    suite.watch().request(Op::Update { base, scope: craft_theme_store::Scope::Suite, change: SelectionChange::pick_theme(&graphite) });
    assert!(suite.refresh(&wanted(ThemeSource::Suite)), "the new choice changes the look");
    assert_ne!(suite.look().dark, before.0);
    assert!(suite.revision() > before.1);
    assert!(!suite.refresh(&wanted(ThemeSource::Suite)), "nothing new: nothing to resolve");
    let [_, dark] = &suite.look().themes;
    assert_eq!(dark.as_ref().map(|theme| theme.id.clone()), Some(graphite.id));
}

/// A draft shows at once; saved, it becomes a library theme where its scope says, and the look
/// never falls back to the theme it was copied from on the way.
#[test]
fn a_saved_draft_reaches_the_library_and_stays_shown() {
    for scope in [Scope::Launcher, Scope::AllApps] {
        let mut wanted = wanted(ThemeSource::Suite);
        let mut suite = SuiteTheme::memory(&wanted);
        suite.refresh(&wanted);
        let before = suite.look().dark;
        let Some(own) = own_theme(Palette::ArtCraft) else { panic!("the ArtCraft theme does not parse") };
        let copy = crate::theme_draft::copy_named(own, "Moss").unwrap_or_else(|| panic!("no id for the copy"));
        let draft = crate::theme_draft::set_seed(&copy, craft_theme::edit::Seed::Accent, craft_theme::Rgba([0x2a, 0x9d, 0x4b, 0xff]));
        suite.set_draft(Some(draft.unwrap_or_else(|error| panic!("{error}"))));
        assert!(suite.refresh(&wanted), "{scope:?}: the draft is previewed");
        let drafted = suite.look().dark;
        assert_ne!(drafted, before);
        assert_eq!(suite.save(scope), Ok(()), "{scope:?}");
        suite.refresh(&wanted);
        let Some(saved) = suite.take_saved() else { panic!("{scope:?}: no answer to the save") };
        assert_eq!(saved.scope, scope);
        assert!(suite.in_library(&saved.id), "{scope:?}: not in the library");
        if scope == Scope::Launcher {
            wanted = Wanted { source: ThemeSource::Mine, own: Some(saved.id.clone()), ..wanted };
        }
        for _ in 0..3 {
            suite.refresh(&wanted);
            assert_eq!(suite.look().dark, drafted, "{scope:?}: the look fell back");
        }
        assert!(suite.draft().is_none(), "{scope:?}: the draft outlived its saved theme");
        let [_, dark] = &suite.look().themes;
        assert_eq!(dark.as_ref().map(|theme| theme.id.clone()), Some(saved.id.clone()), "{scope:?}");
        let chosen = suite.watch().snapshot().accepted.suite.theme_dark.clone();
        assert_eq!(chosen == Some(saved.id), scope == Scope::AllApps, "{scope:?}: the suite's choice");
    }
}

/// Refreshes until the rename or delete in flight has its answer.
fn settle_library(suite: &mut SuiteTheme, wanted: &Wanted) {
    for _ in 0..20 {
        suite.refresh(wanted);
        if !suite.library_busy() {
            return;
        }
    }
    panic!("the library change never settled");
}

/// A saved theme is renamed in every app, and an open draft of it takes the new name, so saving
/// the draft does not undo the rename. It is deleted only when the suite's choice does not show it,
/// and a finished delete is reported once.
#[test]
fn own_themes_rename_and_delete_unless_the_suite_shows_them() {
    for scope in [Scope::Launcher, Scope::AllApps] {
        let wanted = wanted(ThemeSource::Suite);
        let mut suite = SuiteTheme::memory(&wanted);
        suite.refresh(&wanted);
        let Some(own) = own_theme(Palette::ArtCraft) else { panic!("the ArtCraft theme does not parse") };
        let copy = crate::theme_draft::copy_named(own, "Moss").unwrap_or_else(|| panic!("no id for the copy"));
        suite.set_draft(Some(copy.clone()));
        suite.refresh(&wanted);
        assert_eq!(suite.save(scope), Ok(()), "{scope:?}");
        suite.refresh(&wanted);
        let Some(saved) = suite.take_saved() else { panic!("{scope:?}: no answer to the save") };
        let mut edit = copy;
        edit.id = saved.id.clone();
        suite.set_draft(Some(edit));
        let names = |suite: &SuiteTheme| suite.own_themes().into_iter().map(|theme| theme.name).collect::<Vec<_>>();
        assert_eq!(names(&suite), ["Moss"], "{scope:?}");
        assert!(suite.rename(&saved.id, "  ").is_err(), "{scope:?}: an empty name");
        assert_eq!(suite.rename(&saved.id, "Fern"), Ok(()), "{scope:?}");
        settle_library(&mut suite, &wanted);
        assert!(matches!(suite.library_notice(), Some(Ok(library::LibraryDone::Renamed(id))) if *id == saved.id), "{scope:?}");
        assert_eq!(names(&suite), ["Fern"], "{scope:?}");
        assert_eq!(suite.draft().map(|draft| draft.name.as_str()), Some("Fern"), "{scope:?}: the open draft kept the old name");
        suite.set_draft(None);
        let deleted = suite.delete(&saved.id);
        if scope == Scope::AllApps {
            assert!(deleted.is_err(), "the suite shows it: deleting it is refused");
            assert!(suite.in_library(&saved.id));
            continue;
        }
        assert_eq!(deleted, Ok(()));
        settle_library(&mut suite, &wanted);
        assert!(!suite.in_library(&saved.id), "still in the library");
        assert_eq!(suite.take_deleted(), Some(saved.id.clone()));
        assert_eq!(suite.take_deleted(), None, "reported once");
    }
}

/// An in-memory suite whose library holds a theme named Moss, and that theme's id.
fn with_moss(wanted: &Wanted) -> (SuiteTheme, ThemeDef) {
    let mut suite = SuiteTheme::memory(wanted);
    suite.refresh(wanted);
    let Some(own) = own_theme(Palette::ArtCraft) else { panic!("the ArtCraft theme does not parse") };
    let mut moss = crate::theme_draft::copy_named(own, "Moss").unwrap_or_else(|| panic!("no id for the copy"));
    suite.set_draft(Some(moss.clone()));
    assert_eq!(suite.save(Scope::Launcher), Ok(()));
    suite.refresh(wanted);
    let Some(saved) = suite.take_saved() else { panic!("no answer to the save") };
    moss.id = saved.id;
    suite.set_draft(None);
    (suite, moss)
}

/// A second copy made from the same theme gets a name and an id of its own, so saving it leaves
/// the first copy in the library.
#[test]
fn a_second_copy_never_replaces_the_first() {
    let wanted = wanted(ThemeSource::Suite);
    let (mut suite, moss) = with_moss(&wanted);
    let name = suite.free_name("Moss");
    let copy = crate::theme_draft::copy_named(&moss, &name).unwrap_or_else(|| panic!("no id for the copy"));
    suite.set_draft(Some(copy));
    assert_eq!(suite.save(Scope::Launcher), Ok(()));
    suite.refresh(&wanted);
    let themes = suite.own_themes();
    assert_eq!(themes.len(), 2, "{themes:?}");
    assert!(themes.iter().any(|theme| theme.id == moss.id && theme.name == "Moss"), "{themes:?}");
}

/// Numbered copies of a long name keep their full display name and distinct ids.
#[test]
fn long_theme_names_get_distinct_numbered_copies() {
    let wanted = wanted(ThemeSource::Suite);
    let (mut suite, moss) = with_moss(&wanted);
    let name = "A long theme name with more than forty characters in its slug";
    let mut saved = Vec::new();
    for number in 1..=3 {
        let free = suite.free_name(name);
        let expected = if number == 1 { name.to_owned() } else { format!("{name} {number}") };
        assert_eq!(free, expected);
        let copy = crate::theme_draft::copy_named(&moss, &free).unwrap_or_else(|| panic!("no id for the copy"));
        assert!(!saved.contains(&copy.id), "copy id must not collide");
        saved.push(copy.id.clone());
        suite.set_draft(Some(copy));
        assert_eq!(suite.save(Scope::Launcher), Ok(()));
        suite.refresh(&wanted);
        suite.set_draft(None);
    }
    let themes = suite.own_themes();
    assert_eq!(themes.len(), 4);
    assert!(saved.iter().all(|id| themes.iter().any(|theme| &theme.id == id)));
}

/// A theme another app saved after the draft of it started is not saved over, and the draft stays.
#[test]
fn a_save_never_replaces_another_apps_later_change() {
    let wanted = wanted(ThemeSource::Suite);
    let (mut suite, moss) = with_moss(&wanted);
    suite.set_draft(Some(moss.clone()));
    let Some(entry) = suite.watch().snapshot().index.iter().find(|entry| entry.id == moss.id).cloned() else { panic!("not in the library") };
    let theirs = ThemeDef { name: "Theirs".into(), ..moss.clone() };
    let text = format::to_file(&theirs).and_then(|file| format::write(&file)).unwrap_or_else(|error| panic!("{error}"));
    suite.watch().request(Op::Save { id: moss.id.clone(), bytes: text.into_bytes().into(), expected: entry.stamp });
    suite.refresh(&wanted);
    assert_eq!(suite.save(Scope::Launcher), Ok(()), "sent");
    suite.refresh(&wanted);
    assert!(matches!(suite.notice(), Some(Err(_))), "{:?}", suite.notice());
    assert_eq!(suite.own_themes().first().map(|theme| theme.name.clone()), Some("Theirs".into()));
    assert!(suite.draft().is_some(), "the refused draft was lost");
}

/// A copy the suite refuses to take leaves the draft it was made from as it was. Saved next, that
/// draft still does not replace a change another app made after it started.
#[test]
fn a_refused_copy_leaves_the_draft_the_stamp_it_started_from() {
    let wanted = wanted(ThemeSource::Suite);
    let (mut suite, moss) = with_moss(&wanted);
    let write = |theme: &ThemeDef| format::to_file(theme).and_then(|file| format::write(&file)).unwrap_or_else(|error| panic!("{error}"));
    let Some(fern) = crate::theme_draft::copy_named(&moss, "Fern") else { panic!("no id for the copy") };
    suite.watch().request(Op::Import { bytes: write(&fern).into_bytes().into(), as_copy: true, show_in_apps: true });
    suite.refresh(&wanted);
    suite.set_draft(Some(ThemeDef { name: "Mine".into(), ..moss.clone() }));
    let entry = |suite: &SuiteTheme, name: &str| suite.watch().snapshot().index.iter().find(|entry| entry.name == name).cloned();
    let (Some(ours), Some(other)) = (entry(&suite, "Moss"), entry(&suite, "Fern")) else { panic!("not in the library") };
    let theirs = ThemeDef { name: "Theirs".into(), ..moss.clone() };
    suite.watch().request(Op::Save { id: moss.id.clone(), bytes: write(&theirs).into_bytes().into(), expected: ours.stamp });
    suite.refresh(&wanted);
    // A delete on its way refuses the copy at once.
    assert_eq!(suite.delete(&other.id), Ok(()), "sent");
    let Some(copy) = crate::theme_draft::copy_named(&moss, "Mine copy") else { panic!("no id for the copy") };
    assert!(suite.save_as(copy, Scope::Launcher).is_err());
    assert_eq!(suite.draft().map(|draft| (&draft.id, draft.name.as_str())), Some((&moss.id, "Mine")), "the draft is not as it was");
    settle_library(&mut suite, &wanted);
    assert_eq!(suite.save(Scope::Launcher), Ok(()), "sent");
    suite.refresh(&wanted);
    assert!(matches!(suite.notice(), Some(Err(_))), "{:?}", suite.notice());
    assert!(entry(&suite, "Theirs").is_some(), "the other app's change was saved over");
}

/// Another app saves over a theme the launcher has just added, before the launcher hears that its
/// own save is done. The launcher's next save of the draft goes in as another theme, not over that
/// change.
#[test]
fn a_save_after_an_import_never_replaces_another_apps_change() {
    let wanted = wanted(ThemeSource::Suite);
    let mut suite = SuiteTheme::memory(&wanted);
    suite.refresh(&wanted);
    let Some(own) = own_theme(Palette::ArtCraft) else { panic!("the ArtCraft theme does not parse") };
    let copy = crate::theme_draft::copy_named(own, "Moss").unwrap_or_else(|| panic!("no id for the copy"));
    suite.set_draft(Some(copy.clone()));
    assert_eq!(suite.save(Scope::Launcher), Ok(()));
    // The file is in the library, and the launcher has not looked yet.
    let Some(entry) = suite.watch().snapshot().index.iter().find(|entry| entry.name == "Moss").cloned() else { panic!("not in the library") };
    let theirs = ThemeDef { name: "Theirs".into(), ..entry.theme.clone() };
    let text = format::to_file(&theirs).and_then(|file| format::write(&file)).unwrap_or_else(|error| panic!("{error}"));
    suite.watch().request(Op::Save { id: entry.id.clone(), bytes: text.into_bytes().into(), expected: entry.stamp });
    // An edit made while the save was on its way keeps the draft open.
    suite.set_draft(Some(ThemeDef { name: "Mine".into(), ..copy }));
    suite.refresh(&wanted);
    assert_eq!(suite.save(Scope::Launcher), Ok(()), "sent");
    suite.refresh(&wanted);
    let names: Vec<String> = suite.own_themes().into_iter().map(|theme| theme.name).collect();
    assert!(names.iter().any(|name| name == "Theirs"), "{names:?}: the other app's change was saved over");
    assert!(names.iter().any(|name| name == "Mine"), "{names:?}: the launcher's save went nowhere");
}

/// Use in all apps is done only when the suite has taken the theme choice. When it has not, the
/// save says so, the settings do not follow the suite, and the draft stays to try again with.
#[test]
fn use_in_all_apps_reports_a_choice_the_suite_did_not_take() {
    let wanted = wanted(ThemeSource::Suite);
    let mut suite = SuiteTheme::memory(&wanted);
    suite.refresh(&wanted);
    let Some(own) = own_theme(Palette::ArtCraft) else { panic!("the ArtCraft theme does not parse") };
    let copy = crate::theme_draft::copy_named(own, "Moss").unwrap_or_else(|| panic!("no id for the copy"));
    suite.set_draft(Some(copy));
    assert_eq!(suite.save(Scope::AllApps), Ok(()));
    // Another app deletes the new theme before the launcher picks it for the suite.
    let Some(entry) = suite.watch().snapshot().index.iter().find(|entry| entry.name == "Moss").cloned() else { panic!("not in the library") };
    suite.watch().request(Op::Delete(entry.id));
    for _ in 0..3 {
        suite.refresh(&wanted);
    }
    assert!(!suite.is_saving(), "the save never finished");
    assert!(matches!(suite.notice(), Some(Err(_))), "{:?}", suite.notice());
    assert_eq!(suite.take_saved(), None, "the settings followed a choice that was not made");
    assert!(suite.draft().is_some(), "nothing is left to try again with");
}

/// A delete the suite folder refuses leaves the draft of that theme and its unsaved edits. A delete
/// that succeeds drops the draft.
#[test]
fn a_refused_delete_keeps_the_draft() {
    let wanted = wanted(ThemeSource::Suite);
    let (mut suite, moss) = with_moss(&wanted);
    suite.set_draft(Some(ThemeDef { name: "Edited".into(), ..moss.clone() }));
    // Another app picks the theme after the launcher last looked, so the folder refuses.
    let base = suite.watch().snapshot().accepted.clone();
    suite.watch().request(Op::Update { base, scope: craft_theme_store::Scope::Suite, change: SelectionChange::pick_theme(&moss) });
    assert_eq!(suite.delete(&moss.id), Ok(()), "sent");
    settle_library(&mut suite, &wanted);
    assert!(matches!(suite.library_notice(), Some(Err(_))), "{:?}", suite.library_notice());
    assert_eq!(suite.draft().map(|draft| draft.name.as_str()), Some("Edited"), "the refused delete lost the draft");
    // The other app picks another theme, and the delete goes through.
    let Some(graphite) = ThemeId::parse("craft.graphite").ok().and_then(|id| builtin(&id)) else { panic!("no Graphite built-in") };
    let base = suite.watch().snapshot().accepted.clone();
    suite.watch().request(Op::Update { base, scope: craft_theme_store::Scope::Suite, change: SelectionChange::pick_theme(&graphite) });
    suite.refresh(&wanted);
    assert_eq!(suite.delete(&moss.id), Ok(()), "sent");
    settle_library(&mut suite, &wanted);
    assert!(!suite.in_library(&moss.id), "still in the library");
    assert!(suite.draft().is_none(), "the draft outlived its deleted theme");
}

/// A draft edited while the delete of its theme is on its way was not what the delete was
/// confirmed with: it stays, and saved it goes in as a new theme.
#[test]
fn an_edit_made_before_the_deletes_answer_stays_a_draft() {
    let wanted = wanted(ThemeSource::Suite);
    let (mut suite, moss) = with_moss(&wanted);
    suite.set_draft(Some(ThemeDef { name: "Edited".into(), ..moss.clone() }));
    assert_eq!(suite.delete(&moss.id), Ok(()), "sent");
    suite.set_draft(Some(ThemeDef { name: "Edited again".into(), ..moss.clone() }));
    settle_library(&mut suite, &wanted);
    assert!(!suite.in_library(&moss.id), "still in the library");
    assert_eq!(suite.draft().map(|draft| draft.name.as_str()), Some("Edited again"), "the delete took an edit made after it");
    assert_eq!(suite.save(Scope::Launcher), Ok(()));
    suite.refresh(&wanted);
    assert!(suite.take_saved().is_some_and(|saved| suite.in_library(&saved.id)), "the kept draft could not be saved");
}

/// A change to a suite colour the launcher has no token for still reaches the craft-ui pages.
#[test]
fn a_change_outside_the_launchers_own_tokens_is_still_a_new_look() {
    let wanted = wanted(ThemeSource::Suite);
    let (mut suite, moss) = with_moss(&wanted);
    suite.set_draft(Some(moss.clone()));
    suite.refresh(&wanted);
    let (tokens, revision) = (suite.look().dark, suite.revision());
    let info = crate::theme_draft::set_seed(&moss, craft_theme::edit::Seed::Info, craft_theme::Rgba([0x2a, 0x9d, 0x4b, 0xff]));
    suite.set_draft(Some(info.unwrap_or_else(|error| panic!("{error}"))));
    suite.refresh(&wanted);
    assert_eq!(suite.look().dark, tokens, "the launcher has no Info colour");
    assert!(suite.revision() > revision);
}

/// High contrast chosen in the suite reaches the Fonts page's runtime, not only the launcher's own
/// colours, and Standard stays Standard.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_suites_contrast_reaches_the_fonts_page() {
    let mut framework = crate::framework::Framework::new();
    for (choice, shown) in [(ContrastChoice::High, Contrast::High), (ContrastChoice::Standard, Contrast::Standard)] {
        let suite = SuiteChoice { contrast: Some(choice), ..chosen("craft.graphite") };
        framework.set_look(&resolve(&wanted(ThemeSource::Suite), &suite, None, &builtin));
        assert_eq!(framework.root(Mode::Dark).contrast, ContrastChoice::from(shown));
    }
}

/// A theme can pin page surfaces no one text colour reads on. Every one of them keeps its colour, and
/// the text is fitted where it is painted (`text_surface`).
#[test]
fn surfaces_pinned_far_apart_keep_their_colours() {
    let Some(theme) = builtin(&ThemeId::suite_default()) else { panic!("no suite default") };
    for mode in [Mode::Light, Mode::Dark] {
        let appearance =
            Appearance { mode, contrast: Contrast::Standard, size: Size::Comfortable, text_size: TextSize::Small, reduced_motion: false };
        let tokens = craft_theme::resolve(&theme, appearance, None).tokens;
        let (mut color, shape) = (tokens.color, crate::theme_shape::Shape::of(&tokens.shape));
        color.surface.sunken = craft_theme::Rgba([0xff, 0xff, 0xff, 0xff]);
        color.surface.panel = craft_theme::Rgba([0x00, 0x00, 0x00, 0xff]);
        let grey = craft_theme::Rgba([0x95, 0x95, 0x95, 0xff]);
        (color.surface.background, color.surface.control, color.surface.raised) = (grey, grey, grey);
        let black = craft_theme::Rgba([0x00, 0x00, 0x00, 0xff]);
        (color.text.normal, color.text.muted) = (black, black);
        let t = crate::theme_map::tokens(&color, mode == Mode::Dark, None, Palette::ArtCraft, shape, Default::default());
        let grey = egui::Color32::from_gray(0x95);
        let drawn = [t.surface, t.sunken, t.bg, t.control, t.popover];
        assert_eq!(drawn, [egui::Color32::BLACK, egui::Color32::WHITE, grey, grey, grey], "{mode:?}");
        assert!(t.apart, "{mode:?}: the text is fitted where it is painted");
    }
}

/// A launcher that quit before the suite answered a Use in all apps choice asks at its next start
/// whether the suite took it: only a suite that shows that theme in both modes did.
#[test]
fn a_choice_unanswered_at_quit_was_taken_only_if_the_suite_shows_its_theme() {
    let wanted = wanted(ThemeSource::Mine);
    let (mut suite, moss) = with_moss(&wanted);
    assert_eq!(suite.took(&moss.id), Some(false), "the suite shows another theme");
    let base = suite.watch().snapshot().accepted.clone();
    let light_only = SelectionChange { theme_light: Some(moss.id.clone()), ..SelectionChange::default() };
    suite.watch().request(Op::Update { base, scope: craft_theme_store::Scope::Suite, change: light_only });
    suite.refresh(&wanted);
    assert_eq!(suite.took(&moss.id), Some(false), "one mode is not the whole choice");
    let base = suite.watch().snapshot().accepted.clone();
    suite.watch().request(Op::Update { base, scope: craft_theme_store::Scope::Suite, change: SelectionChange::pick_theme(&moss) });
    suite.refresh(&wanted);
    assert_eq!(suite.took(&moss.id), Some(true));
}

/// One pick for a text colour serves both modes, so it can be the page's own colour in one of them:
/// the text is moved until it reads there, and stays as picked where it reads already.
#[test]
fn a_picked_text_colour_reads_in_both_modes() {
    use crate::theme_draft::{Part, set_part};
    let theme = own_theme(Palette::Legacy).expect("the Classic theme");
    let wanted = Wanted { source: ThemeSource::Mine, own: None, compact: false, text_percent: 100 };
    for pick in [craft_theme::Rgba::rgb(255, 255, 255), craft_theme::Rgba::rgb(0, 0, 0)] {
        let draft = [Part::Text, Part::Muted].into_iter().try_fold(theme.clone(), |theme, part| set_part(&theme, part, pick)).expect("a valid theme");
        let look = resolve(&wanted, &SuiteChoice::default(), Some(&draft), &|_| None);
        for t in [look.dark, look.light] {
            let reads = |text: egui::Color32, min: f64| craft_theme::contrast_ratio(text.into(), t.surface.into()) >= min;
            assert!(reads(t.ink, 4.5) && reads(t.muted, 4.5) && reads(t.faint, 4.5), "{pick:?}, dark {}", t.dark);
        }
        let kept = if pick.0[0] == 255 { look.dark } else { look.light };
        assert_eq!((craft_theme::Rgba::from(kept.ink), craft_theme::Rgba::from(kept.muted)), (pick, pick), "a pick that reads is kept");
    }
}

/// A pick that nearly reads is moved until it reads on all it is drawn on, in both contrasts:
/// buttons, menus and the hovered, pressed and chosen states, wells and the header. Muted and the
/// small labels that follow it too: 3:1 is for controls, not for those labels.
#[test]
fn a_low_contrast_pick_reads_on_controls_and_under_small_labels() {
    use crate::theme_draft::{Part, set_part};
    let theme = own_theme(Palette::ArtCraft).expect("the Modern theme");
    let wanted = Wanted { source: ThemeSource::Mine, own: None, compact: false, text_percent: 100 };
    for grey in [0x60, 0x70, 0x82, 0x85] {
        let pick = craft_theme::Rgba::rgb(grey, grey, grey);
        let draft = [Part::Text, Part::Muted].into_iter().try_fold(theme.clone(), |theme, part| set_part(&theme, part, pick)).expect("a valid theme");
        for contrast in [ContrastChoice::Standard, ContrastChoice::High] {
            let look = resolve(&wanted, &SuiteChoice { contrast: Some(contrast), ..SuiteChoice::default() }, Some(&draft), &|_| None);
            for t in [look.dark, look.light] {
                let reads =
                    |text: egui::Color32, on: &[egui::Color32]| on.iter().all(|&on| craft_theme::contrast_ratio(text.into(), on.into()) >= 4.5);
                let case = format!("{grey:x}, {contrast:?}, dark {}", t.dark);
                let at_rest = [t.surface, t.bg, t.sunken, t.top_bar, t.table_header, t.control, t.popover];
                let states = [t.hover, t.table_row_hover, t.menu_item_hover, t.pressed, t.selected];
                for (name, text) in [("Text", t.ink), ("Muted", t.muted), ("small labels", t.faint)] {
                    assert!(reads(text, &at_rest) && reads(text, &states), "{case}: {name} {text:?}");
                }
            }
        }
    }
}

/// Buttons and a header picked far from the page leave no colour that reads on all. They are drawn
/// as picked: the text reads on the page and on every state, and a label on a button or a mark in
/// the header is moved until it reads there, on the launcher's own buttons and on egui's.
#[test]
fn text_reads_on_the_page_and_on_buttons_picked_far_from_it() {
    use crate::theme_draft::{Part, set_part};
    use crate::widgets::{Kind, button_look};
    let theme = own_theme(Palette::ArtCraft).expect("the Modern theme");
    let (white, grey) = (craft_theme::Rgba::rgb(255, 255, 255), craft_theme::Rgba::rgb(0x82, 0x82, 0x82));
    let picks = [(Part::Buttons, white), (Part::Header, white), (Part::Text, grey), (Part::Muted, grey)];
    let draft = picks.into_iter().try_fold(theme.clone(), |theme, (part, pick)| set_part(&theme, part, pick)).expect("a valid theme");
    let [dark, _] = drafted(&draft);
    let reads = |text: egui::Color32, on: egui::Color32| craft_theme::contrast_ratio(text.into(), on.into()) >= 4.5;
    assert_eq!((dark.control, dark.top_bar), (egui::Color32::WHITE, egui::Color32::WHITE), "drawn as picked");
    for text in [dark.ink, dark.muted, dark.faint] {
        assert!(reads_on_page(text, &dark), "{text:?}");
        assert!([dark.hover, dark.pressed, dark.selected, dark.popover].into_iter().all(|on| reads(text, on)), "{text:?} on a state");
    }
    for on in [dark.control, dark.top_bar] {
        assert!(reads(dark.ink_on(on), on) && reads(dark.muted_on(on), on), "{on:?}");
    }
    for kind in [Kind::Primary, Kind::Update, Kind::Toolbar, Kind::ToolbarUpdate, Kind::TableAction, Kind::TableUpdate, Kind::Secondary] {
        for (hovered, pressed) in [(false, false), (true, false), (true, true)] {
            let (fill, _, label) = button_look(&dark, crate::update_look::UpdateLook::default(), kind, hovered, pressed);
            assert!(reads(label, fill), "{kind:?}, hovered {hovered}, pressed {pressed}: {label:?} on {fill:?}");
        }
    }
    // egui's own button, as drawn.
    let ctx = egui::Context::default();
    let look = resolve(&wanted(ThemeSource::Mine), &SuiteChoice::default(), Some(&draft), &|_| None);
    crate::theme::apply_look(&ctx, crate::theme::ThemeChoice::Dark, &look);
    let mut labels = Vec::new();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::page_parts::chip(ui, "Chip");
        });
        output.textures_delta.clear();
        labels =
            output.shapes.iter().filter_map(|clipped| if let egui::Shape::Text(text) = &clipped.shape { Some(text.clone()) } else { None }).collect();
    }
    let color = labels.iter().map(|text| text.override_text_color.unwrap_or(text.galley.job.sections[0].format.color)).collect::<Vec<_>>();
    assert!(!color.is_empty() && color.iter().all(|&color| reads(color, dark.control)), "{color:?}");
}

/// The launcher's own palettes read on their buttons and header, so their text is not moved there.
#[test]
fn the_launchers_palettes_keep_their_text_on_controls() {
    for palette in Palette::ALL {
        for t in [true, false].map(|dark| Tokens::of(palette, dark)) {
            for on in [t.control, t.table_action, t.top_bar] {
                assert_eq!((t.ink_on(on), t.muted_on(on)), (t.ink, t.muted), "{palette:?}, dark {}", t.dark);
            }
        }
    }
}

/// Text and Muted can be one colour with only one of them picked in an Exact theme. The picked one is
/// drawn as picked on a button far from the page, and the other is still moved until it reads.
#[test]
fn an_exact_pick_does_not_keep_the_other_text_colour_of_the_same_value() {
    use crate::theme_draft::{Part, set_exact, set_part};
    use crate::widgets::{Kind, button_look};
    let theme = own_theme(Palette::ArtCraft).expect("the Modern theme");
    let white_buttons = set_part(theme, Part::Buttons, craft_theme::Rgba::rgb(255, 255, 255)).expect("valid");
    let exact = set_exact(&white_buttons, true).expect("valid");
    let [before, _] = drafted(&exact);
    let reads = |text: egui::Color32, t: &Tokens| craft_theme::contrast_ratio(text.into(), t.control.into()) >= 4.5;
    for (picked, value) in [(Part::Muted, before.ink), (Part::Text, before.muted)] {
        let [t, _] = drafted(&set_part(&exact, picked, value.into()).expect("valid"));
        assert_eq!((t.ink, t.muted, t.control), (value, value, egui::Color32::WHITE), "{picked:?} is picked in the other's colour");
        let (ink, muted) = (t.ink_on(t.control), t.muted_on(t.control));
        let (own, other) = if picked == Part::Text { (ink, muted) } else { (muted, ink) };
        assert_eq!(own, value, "{picked:?} is drawn as picked");
        assert!(!reads(value, &t) && reads(other, &t), "{picked:?} is picked: the other is {other:?}");
        let (_, _, label) = button_look(&t, crate::update_look::UpdateLook::default(), Kind::Primary, false, false);
        assert_eq!(label, ink, "a button's label is Text");
    }
}

/// Classic's copy with `base` as its Base, as the theme editor drafts it, and its look.
fn classic_copy(base: craft_theme::Rgba) -> ThemeDef {
    let theme = own_theme(Palette::Legacy).expect("the Classic theme");
    let copy = crate::theme_draft::copy_named(theme, "Classic copy").expect("a copy");
    crate::theme_draft::set_seed(&copy, craft_theme::edit::Seed::Neutral, base).expect("a valid theme")
}

pub(crate) fn drafted(draft: &ThemeDef) -> [Tokens; 2] {
    let look = resolve(&wanted(ThemeSource::Mine), &SuiteChoice::default(), Some(draft), &|_| None);
    [look.dark, look.light]
}

fn reads_on_page(text: egui::Color32, t: &Tokens) -> bool {
    [t.table_header, t.context_surface, t.bg, t.surface].iter().all(|&on| {
        let text = crate::text_surface::painted_on(t, text, on);
        craft_theme::contrast_ratio(text.into(), on.into()) >= 4.5
    })
}

/// Exact colors pins the page to Base, white here, in the dark mode too. The text colours nobody
/// picked stay those the editor showed before, not a grey tuned to that page, and still read.
#[test]
fn exact_colours_leave_the_text_as_it_was() {
    use crate::theme_draft::{Part, Swatch, set_exact};
    let tuned = classic_copy(craft_theme::Rgba::rgb(255, 255, 255));
    let exact = set_exact(&tuned, true).expect("a valid theme");
    for part in [Part::Text, Part::Muted].map(Swatch::Part) {
        for mode in [Mode::Dark, Mode::Light] {
            assert_eq!(part.color(&exact, mode), part.color(&tuned, mode), "{part:?} {mode:?}");
        }
    }
    let ([before, _], after) = (drafted(&tuned), drafted(&exact));
    assert_eq!((after[0].ink, after[0].muted), (before.ink, before.muted), "the dark mode's text changed");
    for t in after {
        assert!(reads_on_page(t.ink, &t) && reads_on_page(t.muted, &t), "dark {}: {:?} {:?}", t.dark, t.ink, t.muted);
    }
}

/// With Exact colors on, a picked Text or Muted is drawn as picked in both modes, hard to read or
/// not, and the one that was not picked still reads. Off and on again, the pick is still there.
#[test]
fn exact_colours_draw_picked_text_as_picked() {
    use crate::theme_draft::{Part, set_exact, set_part};
    for pick in [craft_theme::Rgba::rgb(0x22, 0x22, 0x22), craft_theme::Rgba::rgb(0xeb, 0xeb, 0xeb), craft_theme::Rgba::rgb(255, 0, 0)] {
        let color = egui::Color32::from_rgb(pick.0[0], pick.0[1], pick.0[2]);
        let base = classic_copy(craft_theme::Rgba::rgb(255, 255, 255));
        let text = set_exact(&set_part(&base, Part::Text, pick).expect("valid"), true).expect("valid");
        let muted = set_exact(&set_part(&base, Part::Muted, pick).expect("valid"), true).expect("valid");
        for t in drafted(&text) {
            assert_eq!((t.ink, t.ink_strong), (color, color), "dark {}", t.dark);
            assert!(reads_on_page(t.muted, &t), "dark {}: Muted was not picked and is hard to read", t.dark);
        }
        for t in drafted(&muted) {
            assert_eq!((t.muted, t.faint), (color, color), "dark {}", t.dark);
            assert!(reads_on_page(t.ink, &t), "dark {}: Text was not picked and is hard to read", t.dark);
        }
        let off = set_exact(&text, false).expect("valid");
        assert!(drafted(&off).iter().all(|t| reads_on_page(t.ink, t)), "off, the text is tuned again");
        assert_eq!(set_exact(&off, true).expect("valid"), text, "off and on lost the pick");
    }
}
