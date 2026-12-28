//! Tests for the builder across the suite's answer to a save or a delete, which arrives with a
//! later frame: what the person changes in between is never saved or dropped unasked.

use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event, FeatureFlags};

use super::*;
use crate::brand::LogoStyle;
use crate::settings::Settings;

struct NoBackend;
impl Backend for NoBackend {
    fn send(&mut self, _command: Command) {}
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
        None
    }
    fn now(&self) -> i64 {
        0
    }
}

/// What a frame does before it draws: the suite's news, then the settings follow it.
fn frame(ui: &mut LauncherUi) {
    ui.suite.refresh(&ui.wanted_theme());
    ui.apply_saved_theme();
    ui.settings.sync_theme_layout(ui.flags.themecraft_sync);
}

/// A launcher on the ArtCraft theme, and that theme as the editor has it.
fn launcher() -> (LauncherUi, ThemeDef) {
    let settings = Settings { language: "en".into(), theme_source: ThemeSource::ArtCraft, ..Settings::default() };
    let mut ui = LauncherUi::new(&egui::Context::default(), Box::new(NoBackend), settings);
    frame(&mut ui);
    let shown = (*ui.theme_to_edit(true).expect("the ArtCraft theme")).clone();
    (ui, shown)
}

/// A draft of colours and of cards, as the editor and the Cards section make them.
fn draft(ui: &mut LauncherUi, shown: &ThemeDef) -> ThemeLayout {
    let copy = crate::theme_draft::copy_named(shown, "Moss").expect("an id for the copy");
    let green = craft_theme::Rgba([0x2a, 0x9d, 0x4b, 0xff]);
    ui.suite.set_draft(Some(crate::theme_draft::set_seed(&copy, craft_theme::edit::Seed::Accent, green).expect("a colour")));
    let cards = ThemeLayout { card_minimal: true, ..ui.theme_layout_shown() };
    ui.draft_theme_layout(cards);
    cards
}

/// Frames until the saved theme has loaded and its draft is gone.
fn settle(ui: &mut LauncherUi) {
    for _ in 0..4 {
        frame(ui);
    }
}

/// A save from the ask shows the theme asked for once it has finished. With a colour changed
/// while it was on its way, the saved theme stays shown with that change, in place of dropping it.
#[test]
fn a_colour_changed_before_the_saves_answer_keeps_the_saved_theme_shown() {
    for edit_before_answer in [false, true] {
        let (mut ui, shown) = launcher();
        let at_click = draft(&mut ui, &shown);
        ui.pick_theme(ThemePick::built_in(ThemeSource::Legacy));
        assert_eq!(ui.answer_theme_ask(Answer::SaveAsNew, Some(&shown)), Ok(()));
        if edit_before_answer {
            let sent = ui.suite.draft().cloned().expect("the draft sent");
            let red = craft_theme::Rgba([0xc0, 0x39, 0x2b, 0xff]);
            ui.suite.set_draft(Some(crate::theme_draft::set_seed(&sent, craft_theme::edit::Seed::Accent, red).expect("a colour")));
        }
        settle(&mut ui);
        let id = ui.settings.own_theme.clone().expect("the saved theme's id");
        assert_eq!(ui.settings.theme_layouts.get(&id), Some(&at_click));
        if edit_before_answer {
            assert_eq!(ui.settings.theme_source, ThemeSource::Mine, "the theme chosen would drop the change");
            assert!(ui.theme_has_unsaved_changes() && ui.theme_can_save(), "the change is there to save");
        } else {
            assert_eq!(ui.settings.theme_source, ThemeSource::Legacy);
            assert!(!ui.theme_has_unsaved_changes());
        }
    }
}

/// A deleted theme takes its unsaved cards and logo with it: Match suite, shown next, has its own.
#[test]
fn deleting_the_theme_shown_drops_its_unsaved_cards_and_logo() {
    let (mut ui, shown) = launcher();
    draft(&mut ui, &shown);
    assert_eq!(ui.save_theme(&shown, true), Ok(()));
    settle(&mut ui);
    let id = ThemeId::parse_user(ui.settings.own_theme.as_deref().expect("the saved theme")).expect("a library id");
    ui.draft_theme_layout(ThemeLayout { logo: LogoStyle::Mark, ..ui.theme_layout_shown() });
    assert!(ui.theme_has_unsaved_changes());

    assert_eq!(ui.suite.delete(&id), Ok(()));
    settle(&mut ui);
    assert_eq!(ui.settings.theme_source, ThemeSource::Suite);
    assert!(!ui.theme_has_unsaved_changes());
    assert_eq!(ui.theme_layout_shown(), ThemeLayout::MODERN, "Match suite shows its own cards and logo");
}

/// Match suite follows ThemeCraft, so without the ThemeCraft sync flag it is not the choice that
/// shows or the theme that is drawn: both are Modern, and the setting is kept for the flag.
/// Choosing Modern then makes it the setting, and with the flag Match suite is back.
#[test]
fn match_suite_shows_as_modern_until_the_themecraft_sync_flag_is_on() {
    let settings = Settings { language: "en".into(), ..Settings::default() };
    let mut ui = LauncherUi::new(&egui::Context::default(), Box::new(NoBackend), settings);
    frame(&mut ui);
    assert_eq!(ui.settings.theme_source, ThemeSource::Suite, "Match suite is the default setting");
    assert_eq!(ui.theme_pick(), ThemePick::built_in(ThemeSource::ArtCraft));
    assert_eq!(ui.wanted_theme().source, ThemeSource::ArtCraft);
    assert_eq!(ui.settings.theme_source, ThemeSource::Suite, "showing Modern changed no setting");

    ui.set_feature_flags(FeatureFlags { themecraft_sync: true, ..FeatureFlags::default() });
    assert_eq!(ui.theme_pick(), ThemePick::built_in(ThemeSource::Suite));
    assert_eq!(ui.wanted_theme().source, ThemeSource::Suite);

    ui.set_feature_flags(FeatureFlags::default());
    ui.pick_theme(ThemePick::built_in(ThemeSource::ArtCraft));
    settle(&mut ui);
    assert_eq!(ui.settings.theme_source, ThemeSource::ArtCraft, "Modern, chosen, is the setting");
    // My theme with no theme chosen is Match suite: Modern's colours without the flag.
    ui.settings.theme_source = ThemeSource::Mine;
    assert_eq!((ui.theme_pick(), ui.wanted_theme().source), (ThemePick::built_in(ThemeSource::ArtCraft), ThemeSource::ArtCraft));
    // The launcher's own themes show as themselves with or without the flag.
    for source in [ThemeSource::ArtCraft, ThemeSource::Legacy, ThemeSource::Mine] {
        assert_eq!((source.shown(false), source.shown(true)), (source, source));
    }
}

/// Match suite showing as Modern (no ThemeCraft sync flag) marks the Modern tile. Choosing that
/// tile with unsaved changes asks nothing and drops nothing; another theme still asks.
#[test]
fn the_tile_already_marked_asks_nothing_about_unsaved_changes() {
    let settings = Settings { language: "en".into(), ..Settings::default() };
    let mut ui = LauncherUi::new(&egui::Context::default(), Box::new(NoBackend), settings);
    frame(&mut ui);
    let shown = ui.theme_to_edit(true).expect("the theme shown");
    let cards = draft(&mut ui, &shown);
    let modern = ThemePick::built_in(ThemeSource::ArtCraft);
    assert_eq!((ui.settings.theme_source, ui.theme_pick()), (ThemeSource::Suite, modern.clone()));

    ui.pick_theme(modern);
    assert!(ui.theme_build.asking.is_none(), "the tile was marked already");
    assert!(ui.theme_has_unsaved_changes());
    assert_eq!(ui.theme_layout_shown(), cards, "the changes stay");

    ui.pick_theme(ThemePick::built_in(ThemeSource::Legacy));
    assert!(ui.theme_build.asking.is_some(), "another theme asks first");
}

/// A launcher showing a theme of the person's own, saved with cards of its own.
fn showing_own_theme() -> (LauncherUi, ThemeId) {
    let (mut ui, shown) = launcher();
    draft(&mut ui, &shown);
    assert_eq!(ui.save_theme(&shown, true), Ok(()));
    settle(&mut ui);
    let id = ThemeId::parse_user(ui.settings.own_theme.as_deref().expect("the saved theme")).expect("a library id");
    assert_eq!(ui.theme_pick(), ThemePick::own(&id));
    (ui, id)
}

/// Another Craft app deleting the theme shown sends the launcher no answer. The launcher still
/// follows the suite again, with the suite's cards and logo, and the picker works from there.
#[test]
fn a_theme_another_app_deletes_stops_being_shown() {
    let (mut ui, id) = showing_own_theme();
    ui.set_feature_flags(FeatureFlags { themecraft_sync: true, ..FeatureFlags::default() });
    let own_cards = ui.theme_layout_shown();

    ui.suite.watch().request(craft_theme_store::Op::Delete(id.clone()));
    settle(&mut ui);
    assert_eq!(ui.theme_pick(), ThemePick::built_in(ThemeSource::Suite));
    assert_eq!((ui.settings.theme_source, ui.settings.own_theme.as_deref()), (ThemeSource::Suite, None));
    assert!(!ui.theme_has_unsaved_changes() && !ui.theme_was_deleted_elsewhere(), "nothing was unsaved");
    assert_ne!(ui.theme_layout_shown(), own_cards, "the deleted theme's cards are not Match suite's");
    assert!(!ui.settings.theme_layouts.contains_key(id.as_str()));

    ui.pick_theme(ThemePick::built_in(ThemeSource::Legacy));
    ui.pick_theme(ThemePick::built_in(ThemeSource::Suite));
    settle(&mut ui);
    assert_eq!(ui.settings.theme_source, ThemeSource::Suite, "Match suite can be chosen again");
    assert_ne!(ui.theme_layout_shown(), own_cards);
}

/// A theme deleted while the launcher was closed is not shown at the next start either.
#[test]
fn a_theme_gone_before_the_launcher_opened_is_not_shown() {
    let settings = Settings { language: "en".into(), theme_source: ThemeSource::Mine, own_theme: Some("user.gone".into()), ..Settings::default() };
    let mut ui = LauncherUi::new(&egui::Context::default(), Box::new(NoBackend), settings);
    settle(&mut ui);
    assert_eq!((ui.settings.theme_source, ui.settings.own_theme.as_deref()), (ThemeSource::Suite, None));
}

/// A theme the launcher does not show on its own but still names is forgotten too, so choosing
/// it later cannot bring the deleted theme's cards back.
#[test]
fn a_deleted_theme_not_shown_is_forgotten_and_the_choice_stays() {
    let (mut ui, id) = showing_own_theme();
    ui.pick_theme(ThemePick::built_in(ThemeSource::Legacy));
    ui.suite.watch().request(craft_theme_store::Op::Delete(id.clone()));
    settle(&mut ui);
    assert_eq!((ui.settings.theme_source, ui.settings.own_theme.as_deref()), (ThemeSource::Legacy, None));
    assert!(!ui.settings.theme_layouts.contains_key(id.as_str()));
}

/// A failed Save as new leaves its copy as the draft while the settings still name the theme it
/// was copied from. That theme deleted, in another app or here, the copy keeps its colours, cards
/// and logo: all of them are still there to save. Saved as new, the copy takes no layout from
/// the built-in that shows under it: its cards were the deleted theme's.
#[test]
fn a_copys_draft_outlives_the_theme_it_was_copied_from() {
    for deleted_here in [false, true] {
        let (mut ui, id) = showing_own_theme();
        ui.suite.keep_themes_for_test();
        let modern = ThemeLayout { card_gap_pct: 60, ..ThemeLayout::MODERN };
        ui.settings.theme_layouts.insert("artcraft".to_owned(), modern);
        let original = ui.suite.theme(&id).expect("the saved theme");
        let copy = crate::theme_draft::copy_named(&original, "Fern").expect("an id for the copy");
        ui.suite.set_draft(Some(copy.clone()));
        let cards = ThemeLayout { logo: LogoStyle::Mark, ..ui.theme_layout_shown() };
        ui.draft_theme_layout(cards);

        if deleted_here {
            assert_eq!(ui.suite.delete(&id), Ok(()));
        } else {
            ui.suite.watch().request(craft_theme_store::Op::Delete(id.clone()));
        }
        settle(&mut ui);
        assert_eq!(ui.settings.own_theme, None, "deleted here: {deleted_here}");
        assert_eq!(ui.suite.draft().map(|draft| &draft.id), Some(&copy.id), "deleted here: {deleted_here}");
        assert_eq!(ui.theme_layout_shown(), cards, "deleted here: {deleted_here}");

        let shown = ui.theme_to_edit(true).expect("the theme shown");
        assert_eq!(ui.save_theme(&shown, true), Ok(()));
        settle(&mut ui);
        let new = ui.settings.own_theme.clone().expect("the new theme");
        assert_eq!(ui.settings.theme_layouts.get(&new), Some(&cards), "deleted here: {deleted_here}");
        assert_eq!(ui.settings.theme_layouts.get("artcraft"), Some(&modern), "deleted here: {deleted_here}");
    }
}

/// The copy a failed Save as new left has no change of cards: it shows the cards saved with the
/// theme it was copied from. That theme deleted, the copy still shows them, not the suite's.
#[test]
fn a_copys_draft_keeps_the_cards_saved_with_the_theme_it_was_copied_from() {
    let (mut ui, id) = showing_own_theme();
    let saved = ui.theme_layout_shown();
    assert!(saved.card_minimal, "the theme was saved with cards of its own");
    let original = ui.suite.theme(&id).expect("the saved theme");
    let copy = crate::theme_draft::copy_named(&original, "Fern").expect("an id for the copy");
    ui.suite.set_draft(Some(copy));

    ui.suite.watch().request(craft_theme_store::Op::Delete(id));
    settle(&mut ui);
    assert_eq!(ui.settings.theme_source, ThemeSource::Suite);
    assert_eq!(ui.theme_layout_shown(), saved);
}

/// Nobody here asked for another app's delete, so it drops no unsaved change of the theme shown:
/// colours, cards and logo stay a draft over Match suite, and Save as new makes a theme of them.
/// The question about them, open at the time, closes: it named the theme that is gone.
///
/// The new theme has the deleted theme's cards, so it takes no layout from the built-in that
/// shows under the draft: a layout saved for Modern is still Modern's.
#[test]
fn unsaved_changes_outlive_a_theme_another_app_deletes() {
    for with_colours in [false, true] {
        let (mut ui, id) = showing_own_theme();
        ui.suite.keep_themes_for_test();
        let modern = ThemeLayout { card_gap_pct: 60, ..ThemeLayout::MODERN };
        ui.settings.theme_layouts.insert("artcraft".to_owned(), modern);
        let saved = ui.suite.theme(&id).expect("the saved theme");
        if with_colours {
            let red = craft_theme::Rgba([0xc0, 0x39, 0x2b, 0xff]);
            ui.suite.set_draft(Some(crate::theme_draft::set_seed(&saved, craft_theme::edit::Seed::Accent, red).expect("a colour")));
        }
        let cards = ThemeLayout { logo: LogoStyle::Mark, ..ui.theme_layout_shown() };
        ui.draft_theme_layout(cards);
        let colours = ui.suite.draft().cloned();
        ui.pick_theme(ThemePick::built_in(ThemeSource::Legacy));
        assert!(ui.theme_build.asking.is_some());

        ui.suite.watch().request(craft_theme_store::Op::Delete(id.clone()));
        settle(&mut ui);
        assert_eq!((ui.settings.theme_source, ui.settings.own_theme.as_deref()), (ThemeSource::Suite, None), "colours: {with_colours}");
        assert!(ui.theme_build.asking.is_none(), "colours: {with_colours}");
        assert!(ui.theme_has_unsaved_changes() && ui.theme_was_deleted_elsewhere(), "colours: {with_colours}");
        assert_eq!(ui.suite.draft(), colours.as_ref(), "colours: {with_colours}");
        assert_eq!(ui.theme_layout_shown(), cards, "colours: {with_colours}");

        let shown = ui.theme_to_edit(true).expect("the theme shown");
        assert_eq!(ui.save_theme(&shown, true), Ok(()));
        settle(&mut ui);
        let new = ui.settings.own_theme.clone().expect("the new theme");
        assert_eq!(ui.suite.own_themes().len(), 1, "colours: {with_colours}");
        assert_eq!(ui.settings.theme_layouts.get(&new), Some(&cards), "colours: {with_colours}");
        assert_eq!(ui.settings.theme_layouts.get("artcraft"), Some(&modern), "colours: {with_colours}");
        assert!(!ui.theme_has_unsaved_changes() && !ui.theme_was_deleted_elsewhere(), "colours: {with_colours}");
    }
}

/// A save from the question that is refused keeps the question, which shows the reason, and the
/// changes: the save bar that would show it is on another page.
#[test]
fn a_refused_save_from_the_ask_keeps_the_question() {
    let (mut ui, shown) = launcher();
    draft(&mut ui, &shown);
    let legacy = ThemePick::built_in(ThemeSource::Legacy);
    ui.pick_theme(legacy.clone());
    // A built-in theme is showing: Save has nothing it may write.
    assert!(ui.answer_theme_ask(Answer::Save, Some(&shown)).is_err());
    assert!(matches!(&ui.theme_build.asking, Some(Next::Theme(pick)) if *pick == legacy));
    assert!(ui.theme_has_unsaved_changes());
    assert_eq!(ui.settings.theme_source, ThemeSource::ArtCraft);
}

/// A launcher on the ArtCraft theme with a layout an older launcher saved for it, and that layout.
fn with_an_older_layout() -> (LauncherUi, ThemeLayout) {
    let settings: Settings = serde_json::from_str(r#"{"language":"en","theme_source":"ArtCraft","card_gap_pct":60}"#).expect("settings");
    let mut ui = LauncherUi::new(&egui::Context::default(), Box::new(NoBackend), settings);
    frame(&mut ui);
    assert!(ui.theme_can_restore(), "the built-in theme has a saved layout");
    let older = ui.theme_layout_shown();
    (ui, older)
}

/// The web build's library is in memory: a reload brings the settings back from storage and not
/// the theme saved as new. The built-in theme it was made from still has its saved layout then.
#[test]
fn a_built_in_themes_saved_layout_outlives_a_copy_that_is_not_kept() {
    let (mut ui, older) = with_an_older_layout();
    let shown = ui.theme_to_edit(true).expect("the ArtCraft theme");
    draft(&mut ui, &shown);
    assert_eq!(ui.save_theme(&shown, true), Ok(()));
    settle(&mut ui);
    assert_eq!(ui.settings.theme_source, ThemeSource::Mine);

    let stored: Settings = serde_json::from_str(&serde_json::to_string(&ui.settings).expect("json")).expect("settings");
    let mut ui = LauncherUi::new(&egui::Context::default(), Box::new(NoBackend), stored);
    settle(&mut ui);
    assert_eq!(ui.settings.theme_source, ThemeSource::Suite, "the copy is gone");
    ui.pick_theme(ThemePick::built_in(ThemeSource::ArtCraft));
    settle(&mut ui);
    assert_eq!(ui.theme_layout_shown(), older);
}

/// In the suite folder a theme saved as new lasts, and takes the built-in theme's saved layout
/// with it: the built-in is its own again. Not when another app deleted the new theme before the
/// launcher read the save's answer: the layout then stays where it was.
#[test]
fn a_built_in_themes_saved_layout_goes_only_with_a_copy_still_in_the_library() {
    for deleted in [false, true] {
        let (mut ui, older) = with_an_older_layout();
        ui.suite.keep_themes_for_test();
        let shown = ui.theme_to_edit(true).expect("the ArtCraft theme");
        draft(&mut ui, &shown);
        assert_eq!(ui.save_theme(&shown, true), Ok(()));
        if deleted {
            ui.suite.refresh(&ui.wanted_theme());
            let Some(Ok(saved)) = ui.suite.notice().cloned() else { panic!("no answer to the save") };
            ui.suite.watch().request(craft_theme_store::Op::Delete(saved.id));
        }
        settle(&mut ui);
        ui.pick_theme(ThemePick::built_in(ThemeSource::ArtCraft));
        settle(&mut ui);
        assert_eq!(ui.theme_can_restore(), deleted, "deleted: {deleted}");
        assert_eq!(ui.theme_layout_shown() == older, deleted, "deleted: {deleted}");
    }
}

#[test]
fn an_edit_before_the_save_reply_keeps_customize_open() {
    for edit in [false, true] {
        let (mut ui, shown) = launcher();
        ui.dialog = Some(Dialog::Settings);
        ui.settings_category = Category::Appearance;
        ui.settings_page = SubPage::Customize;
        let submitted = draft(&mut ui, &shown);
        let held = ui.theme_leave_guard();
        ui.dialog = None;
        ui.hold_theme_leave(held);
        assert_eq!(ui.answer_theme_ask(Answer::SaveAsNew, Some(&shown)), Ok(()));
        let later = ThemeLayout { card_minimal: !submitted.card_minimal, ..submitted };
        if edit {
            ui.draft_theme_layout(later);
        }
        settle(&mut ui);
        assert_eq!(matches!(ui.dialog, Some(Dialog::Settings)), edit);
        assert_eq!(ui.theme_has_unsaved_changes(), edit);
        if edit {
            assert_eq!(ui.settings_page, SubPage::Customize);
            assert_eq!(ui.theme_layout_shown(), later);
        }
    }
}

fn appearance_with_draft() -> (LauncherUi, ThemeDef) {
    let (mut ui, shown) = launcher();
    ui.dialog = Some(Dialog::Settings);
    ui.settings_category = Category::Appearance;
    ui.settings_page = SubPage::Display;
    draft(&mut ui, &shown);
    (ui, shown)
}

#[test]
fn a_header_choice_waits_for_confirmation_before_changing_the_page() {
    use crate::app::Page;
    let (mut ui, shown) = appearance_with_draft();
    ui.detail = Some("photocraft".into());
    ui.open_header_page(Some(Page::Fonts));
    assert_eq!(ui.answer_theme_ask(Answer::Cancel, Some(&shown)), Ok(()));
    assert!(matches!(ui.dialog, Some(Dialog::Settings)));
    assert_eq!(ui.page, Page::Apps);
    assert_eq!(ui.detail.as_deref(), Some("photocraft"));
    ui.open_header_page(None);
    assert!(!ui.nightly.active);
    assert_eq!(ui.answer_theme_ask(Answer::Discard, Some(&shown)), Ok(()));
    assert!(ui.dialog.is_none() && ui.detail.is_none() && ui.nightly.active);
}

#[test]
fn navigating_during_a_save_supersedes_the_pending_header_choice() {
    let (mut ui, shown) = appearance_with_draft();
    ui.open_header_page(None);
    assert_eq!(ui.answer_theme_ask(Answer::SaveAsNew, Some(&shown)), Ok(()));
    let held = ui.theme_leave_guard();
    ui.settings_page = SubPage::AppIcons;
    ui.hold_theme_leave(held);
    settle(&mut ui);
    assert!(matches!(ui.dialog, Some(Dialog::Settings)) && !ui.nightly.active);
    assert_eq!(ui.settings_page, SubPage::AppIcons);
    assert!(!ui.theme_has_unsaved_changes());
}

#[test]
fn a_save_conflict_reopens_the_leave_question_on_display() {
    use craft_theme::format;
    let (mut ui, id) = showing_own_theme();
    ui.dialog = Some(Dialog::Settings);
    ui.settings_category = Category::Appearance;
    ui.settings_page = SubPage::Display;
    let shown = ui.suite.theme(&id).expect("saved theme");
    ui.suite.set_draft(Some(ThemeDef { name: "My edit".into(), ..shown.clone() }));
    let expected = ui.suite.watch().snapshot().index.iter().find(|entry| entry.id == id).expect("listed").stamp;
    let other = ThemeDef { name: "Other edit".into(), ..shown.clone() };
    let bytes = format::write(&format::to_file(&other).expect("valid theme")).expect("serializable");
    ui.suite.watch().request(craft_theme_store::Op::Save { id, bytes: bytes.into_bytes().into(), expected });
    frame(&mut ui);
    ui.open_header_page(None);
    assert_eq!(ui.answer_theme_ask(Answer::Save, Some(&shown)), Ok(()));
    settle(&mut ui);
    assert!(matches!(ui.theme_build.asking, Some(Next::Header(None))));
    assert!(ui.theme_build.ask_error.as_ref().is_some_and(|error| !error.is_empty()));
    assert!(ui.theme_has_unsaved_changes() && !ui.nightly.active);
}

fn assert_cached_matches_fresh(ui: &mut LauncherUi, ui_dark: bool, mode: Mode, context: &str) -> ResolvedCustomize {
    let shown = ui.theme_to_edit(ui_dark).expect(context);
    let cached = ui.customize_resolved(ui_dark, mode).expect(context);
    assert_eq!(cached, ResolvedCustomize::resolve(&shown, mode), "{context}");
    cached
}

#[test]
fn customize_cache_reuses_steady_state_and_invalidates_on_every_change() {
    use crate::theme_draft::{Corners, Edges, Part, Swatch, release_part_in, set_exact, set_part_in, set_roundness};
    use craft_theme::Rgba;
    use craft_theme::edit::Seed;

    let (mut ui, shown) = launcher();
    let initial = assert_cached_matches_fresh(&mut ui, true, Mode::Dark, "initial dark");
    let resolves_after_first = ui.theme_build.customize_resolves;
    assert_eq!(resolves_after_first, 1);

    // Repeated reads with unchanged state must reuse the cache without recomputing.
    for _ in 0..5 {
        assert_eq!(ui.customize_resolved(true, Mode::Dark), Some(initial));
    }
    assert_eq!(ui.theme_build.customize_resolves, resolves_after_first, "steady state must hit cache");

    // Mode flip invalidates and resolves for Light, then caches steady state in Light.
    let light = assert_cached_matches_fresh(&mut ui, false, Mode::Light, "flip to light");
    assert_ne!(light, initial);
    let resolves_light = ui.theme_build.customize_resolves;
    assert!(resolves_light > resolves_after_first);
    assert_eq!(ui.customize_resolved(false, Mode::Light), Some(light));
    assert_eq!(ui.theme_build.customize_resolves, resolves_light);

    // Draft edits (seed pick, base pick, part picks, lock Base, release pin, Exact, shape) all invalidate.
    let mut current = crate::theme_draft::copy_named(&shown, "Cache Test").expect("copy id");
    let apply = |ui: &mut LauncherUi, label: &str, next: ThemeDef| {
        let before = ui.theme_build.customize_resolves;
        ui.suite.set_draft(Some(next.clone()));
        let resolved = assert_cached_matches_fresh(ui, true, Mode::Dark, label);
        assert!(ui.theme_build.customize_resolves > before, "{label} must invalidate cache");
        let after = ui.theme_build.customize_resolves;
        assert_eq!(ui.customize_resolved(true, Mode::Dark), Some(resolved), "{label} steady state must hit cache");
        assert_eq!(ui.theme_build.customize_resolves, after, "{label} steady state must not recompute");
        next
    };
    current =
        apply(&mut ui, "accent pick", Swatch::Seed(Seed::Accent).set(&current, Mode::Dark, Rgba([0x22, 0x99, 0x55, 0xff]), false).expect("accent"));
    current =
        apply(&mut ui, "base pick", Swatch::Seed(Seed::Neutral).set(&current, Mode::Dark, Rgba([0x18, 0x24, 0x38, 0xff]), false).expect("base"));
    current = apply(&mut ui, "exact on", set_exact(&current, true).expect("exact"));
    current = apply(&mut ui, "cards pick", set_part_in(&current, Mode::Dark, Part::Cards, Rgba([0x66, 0x22, 0x88, 0xff])).expect("cards"));
    current = apply(&mut ui, "rounded", Corners::Rounded.apply(&current).and_then(|t| set_roundness(&t, 14.0)).expect("round"));
    current = apply(&mut ui, "bevel", Edges::Bevel.apply(&current).expect("bevel"));

    // Covering all 10 parts locks Base; releasing one unlocks it.
    let all_picked =
        Part::ALL.into_iter().fold(current, |theme, part| set_part_in(&theme, Mode::Dark, part, Rgba([0x40, 0x50, 0x60, 0xff])).expect("part"));
    ui.suite.set_draft(Some(all_picked.clone()));
    assert!(assert_cached_matches_fresh(&mut ui, true, Mode::Dark, "all picked").base_is_covered());

    let released = release_part_in(&all_picked, Mode::Dark, Part::Cards).expect("release");
    ui.suite.set_draft(Some(released));
    assert!(!assert_cached_matches_fresh(&mut ui, true, Mode::Dark, "released").base_is_covered());

    // Discarding the draft reverts to the preset and invalidates the draft cache entry.
    ui.discard_theme_changes();
    frame(&mut ui);
    assert_eq!(assert_cached_matches_fresh(&mut ui, true, Mode::Dark, "after discard"), initial);

    // Switching preset invalidates the Look cache entry.
    let before_switch = ui.theme_build.customize_resolves;
    ui.pick_theme(ThemePick::built_in(ThemeSource::Legacy));
    frame(&mut ui);
    let legacy = assert_cached_matches_fresh(&mut ui, true, Mode::Dark, "legacy preset");
    assert_ne!(legacy, initial);
    assert!(ui.theme_build.customize_resolves > before_switch);

    // Saving a draft and settling (clearing the held draft) stays in sync with the loaded library theme.
    draft(&mut ui, &shown);
    let draft_resolved = assert_cached_matches_fresh(&mut ui, true, Mode::Dark, "before save");
    assert_eq!(ui.save_theme(&shown, true), Ok(()));
    settle(&mut ui);
    assert!(ui.suite.draft().is_none());
    let saved_resolved = assert_cached_matches_fresh(&mut ui, true, Mode::Dark, "after save settle");
    assert_eq!(saved_resolved, draft_resolved);
}
