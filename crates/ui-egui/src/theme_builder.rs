//! The Theme page's builder (Settings > Appearance > Theme): one draft for everything a theme owns,
//! and the rules for saving it. The page draws it (`settings_theme_builder`, `settings_theme_tiles`,
//! `settings_theme_save`); this module is its state and what each button does.
//!
//! One draft has two parts: the colours and shape, a theme file the suite previews
//! ([`crate::theme_suite::SuiteTheme::draft`], `theme_draft`), and the card layout and logo
//! ([`ThemeBuild`], `theme_layout`). They are saved, discarded and restored together.
//!
//! Invariants:
//! - Nothing is saved as a control is touched. The draft shows in the window and the preview
//!   ([`LauncherUi::theme_layout_shown`]) until Save, Save as new, Discard or Restore defaults.
//! - A save commits both parts as they were at its click. The suite answers a save of colours
//!   with a later frame; a change made in between is in neither part saved, and stays unsaved.
//! - A built-in theme (Match suite, the launcher's own) is never saved over: Save is for a theme
//!   in the person's library only, and Save as new makes one ([`LauncherUi::theme_can_save`]).
//! - The suite folder is written only by the saves `theme_suite` already has: a new library theme,
//!   or a save over a library theme the person owns. A change to the cards or the logo alone
//!   writes the launcher's settings only.
//! - Choosing another theme with unsaved changes asks first ([`ThemeBuild::asking`]); it never
//!   drops or saves them unasked.
//! - So does leaving Appearance, for another category or out of Settings, by any control
//!   ([`LauncherUi::hold_theme_leave`]): the person stays until they answer.
//! - Another Craft app deleting the theme being changed drops none of the changes: they stay a
//!   draft, shown over Match suite, to save as a new theme ([`LauncherUi::theme_deleted_elsewhere`]).

use craft_theme::{Mode, ThemeDef, ThemeId};

use crate::app::{Dialog, LauncherUi};
use crate::settings_dialog::Category;
use crate::settings_nav::SubPage;
use crate::theme_draft::ResolvedCustomize;
use crate::theme_layout::ThemeLayout;
use crate::theme_suite::{Saved, Scope, ThemeSource};

/// A choice on the Theme page: a built-in source, or a library theme of the person's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemePick {
    pub source: ThemeSource,
    /// The library id, for [`ThemeSource::Mine`].
    pub own: Option<String>,
}

impl ThemePick {
    pub fn built_in(source: ThemeSource) -> Self {
        Self { source, own: None }
    }

    pub fn own(id: &ThemeId) -> Self {
        Self { source: ThemeSource::Mine, own: Some(id.as_str().to_owned()) }
    }
}

/// What the person answered when asked about unsaved changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Save,
    SaveAsNew,
    Discard,
    Cancel,
}

/// What waits on an answer about unsaved changes.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Next {
    /// Another theme, chosen on Themes.
    Theme(ThemePick),
    /// Out of Appearance: to a page of another category, or with `None` out of Settings.
    Leave(Option<(Category, SubPage)>),
    /// A header page, or Nightly. Apply its navigation only after confirmation.
    Header(Option<crate::app::Page>),
}

/// Which theme [`CustomizeCache`] was resolved from: the active draft at its revision, or the
/// suite look's theme for the UI's light/dark mode at the suite's revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CustomizeThemeKey {
    Draft(u64),
    Look { revision: u64, dark: bool },
}

/// Snapshot key for [`CustomizeCache`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CustomizeKey {
    theme: CustomizeThemeKey,
    mode: Mode,
}

/// Cached [`ResolvedCustomize`] for Settings > Appearance > Customize and Live preview.
struct CustomizeCache {
    key: CustomizeKey,
    resolved: ResolvedCustomize,
}

/// The builder's own state, beside the suite's colour draft.
#[derive(Default)]
pub(crate) struct ThemeBuild {
    /// The card layout and logo as changed and not yet saved. `None` while they are as saved.
    layout: Option<ThemeLayout>,
    /// What was asked for while there were unsaved changes: the page asks what to do with them.
    pub(crate) asking: Option<Next>,
    /// The name being asked for, after Save as new (`settings_theme_name`).
    pub(crate) naming: Option<crate::settings_theme_name::Naming>,
    /// The name given for the theme being saved as new. Without one it gets a name of its own.
    pub(crate) new_name: Option<String>,
    /// What to do once the save in flight has finished (Save or Save as new in the ask).
    then: Option<Next>,
    /// A failure returned after the question closed. Show it when reopening the question.
    pub(crate) ask_error: Option<String>,
    /// The layout submitted with the colour draft, independent of later edits, and where it
    /// came from ([`LauncherUi::draft_origin`]), read then: the theme showing can change while
    /// the save is on its way.
    submitted: Option<(ThemeLayout, Option<String>)>,
    /// Another Craft app deleted the theme the unsaved changes are of. The save bar says so until
    /// they are saved or dropped.
    orphaned: bool,
    /// The unsaved cards and logo are those of a theme deleted since, here or in another Craft
    /// app, kept as a draft over the built-in theme that shows in its place.
    of_deleted: bool,
    /// The tiles' colours, kept until the suite or the mode changes (`settings_theme_tiles`).
    pub(crate) swatches: Option<crate::settings_theme_tiles::Swatches>,
    /// The editor's and Live preview's resolved colours, picks and shape for the theme shown,
    /// kept until the draft, the suite look or the mode changes.
    customize: Option<CustomizeCache>,
    /// How many times [`LauncherUi::customize_resolved`] had to recompute (cache misses).
    #[cfg(test)]
    pub(crate) customize_resolves: u64,
}

impl LauncherUi {
    /// The resolved swatches, picks, shape and preview colours for the theme Customize and Live
    /// preview work on in `mode`, cached until the draft, the suite look or the mode changes.
    pub(crate) fn customize_resolved(&mut self, ui_dark: bool, mode: Mode) -> Option<ResolvedCustomize> {
        let key = if self.suite.draft().is_some() {
            CustomizeKey { theme: CustomizeThemeKey::Draft(self.suite.draft_revision()), mode }
        } else {
            self.suite.look().themes[usize::from(ui_dark)].as_ref()?;
            CustomizeKey { theme: CustomizeThemeKey::Look { revision: self.suite.revision(), dark: ui_dark }, mode }
        };
        if let Some(cached) = &self.theme_build.customize
            && cached.key == key
        {
            return Some(cached.resolved);
        }
        let shown = self.suite.draft().or_else(|| self.suite.look().themes[usize::from(ui_dark)].as_deref())?;
        let resolved = ResolvedCustomize::resolve(shown, mode);
        #[cfg(test)]
        {
            self.theme_build.customize_resolves += 1;
        }
        self.theme_build.customize = Some(CustomizeCache { key, resolved });
        Some(resolved)
    }

    /// The card layout and logo the window draws: the builder's draft, else the saved ones of the
    /// theme that is showing.
    pub fn theme_layout_shown(&self) -> ThemeLayout {
        self.theme_build.layout.unwrap_or_else(|| ThemeLayout::of(&self.settings))
    }

    /// Takes `layout` as the draft. Put back as saved, there is no draft again.
    pub(crate) fn draft_theme_layout(&mut self, layout: ThemeLayout) {
        self.theme_build.layout = (layout != ThemeLayout::of(&self.settings)).then_some(layout);
    }

    /// Whether the colours, the shape, the cards or the logo have a change that is not saved.
    /// A saved draft still shown while its theme loads is not one.
    pub fn theme_has_unsaved_changes(&self) -> bool {
        self.suite.draft_is_unsaved() || self.theme_build.layout.is_some()
    }

    /// Whether the unsaved changes are of a theme another Craft app has deleted since.
    pub fn theme_was_deleted_elsewhere(&self) -> bool {
        self.theme_build.orphaned
    }

    /// Another Craft app deleted the theme that was showing. The question about its unsaved
    /// changes closes: it named a theme that is gone. `kept` says the changes are still here.
    pub(crate) fn theme_deleted_elsewhere(&mut self, kept: bool) {
        self.theme_build.asking = None;
        self.theme_build.ask_error = None;
        self.theme_build.orphaned = kept;
    }

    /// The library theme of the person's own that is showing, if one is.
    fn own_theme_shown(&self) -> Option<ThemeId> {
        let id = self.settings.own_theme.as_deref().filter(|_| self.settings.theme_source == ThemeSource::Mine)?;
        ThemeId::parse_user(id).ok().filter(|id| self.suite.in_library(id))
    }

    /// The choice that is showing. A theme of the person's own that has gone from the library
    /// shows as Match suite, which is what the launcher then draws. Without the ThemeCraft sync
    /// flag Match suite is not offered and draws as Modern (`ThemeSource::shown`), so Modern is
    /// the choice that shows.
    pub fn theme_pick(&self) -> ThemePick {
        let kept = self.kept_theme_pick();
        if kept.own.is_some() { kept } else { ThemePick::built_in(kept.source.shown(self.flags.themecraft_sync)) }
    }

    /// The choice the settings hold, whatever the flags let show.
    fn kept_theme_pick(&self) -> ThemePick {
        match (self.settings.theme_source, self.own_theme_shown()) {
            (ThemeSource::Mine, Some(id)) => ThemePick::own(&id),
            (ThemeSource::Mine, None) => ThemePick::built_in(ThemeSource::Suite),
            (source, _) => ThemePick::built_in(source),
        }
    }

    /// Whether Save may write: the theme showing is the person's own, and the colour draft, if
    /// there is one, is of that theme (not a copy a failed Save as new left behind).
    pub fn theme_can_save(&self) -> bool {
        let Some(own) = self.own_theme_shown() else { return false };
        self.theme_has_unsaved_changes() && !self.suite.is_saving() && self.suite.draft().is_none_or(|draft| draft.id == own)
    }

    /// Whether Restore defaults has anything to put back: a built-in theme is showing with a
    /// layout an older launcher saved for it. Unsaved changes are Discard's, and a theme of the
    /// person's own has no defaults but what it was saved with.
    pub fn theme_can_restore(&self) -> bool {
        self.own_theme_shown().is_none() && self.settings.theme_layout_is_overridden()
    }

    /// The unsaved cards and logo once the theme shown was deleted: `kept` for changes that
    /// outlive it, else none. `kept` is a draft even where it matches the settings, which
    /// are the deleted theme's until the next theme's are applied.
    pub(crate) fn keep_theme_layout_draft(&mut self, kept: Option<ThemeLayout>) {
        self.theme_build.of_deleted = kept.is_some();
        self.theme_build.layout = kept;
    }

    /// Drops every unsaved change: the theme shows as saved.
    pub(crate) fn discard_theme_changes(&mut self) {
        self.suite.set_draft(None);
        self.theme_build.layout = None;
        self.theme_build.orphaned = false;
        self.theme_build.of_deleted = false;
    }

    /// A built-in theme back to its defaults: its own colours, cards and logo, with the layout an
    /// older launcher saved for it forgotten and any unsaved change dropped. A theme of the
    /// person's own is left as it is ([`Self::theme_can_restore`]).
    pub(crate) fn restore_theme_defaults(&mut self) {
        if self.theme_can_restore() {
            self.discard_theme_changes();
            self.settings.restore_theme_layout(self.flags.themecraft_sync);
        }
    }

    /// Saves the draft. `as_new` makes a library theme of the person's own from it, whatever theme
    /// is showing; without it the person's own theme that is showing is saved over. `shown` is
    /// the theme the editor works on. The suite's answer to a save of colours arrives with a later
    /// frame ([`Self::apply_saved_theme`]).
    pub(crate) fn save_theme(&mut self, shown: &ThemeDef, as_new: bool) -> Result<(), String> {
        if as_new {
            // Save as new needs a change. One can go while the question is open: the theme
            // shown is deleted in another app, and its draft with it.
            if !self.theme_has_unsaved_changes() {
                return Err(tl!("There is nothing to save.").to_owned());
            }
            return self.save_theme_as_new(shown);
        }
        if !self.theme_can_save() {
            return Err(tl!("Built-in themes cannot be changed. Save as new makes a theme of your own.").to_owned());
        }
        if self.suite.draft().is_some() {
            return self.submit_theme();
        }
        // The cards or the logo alone: the theme's file stays as it is.
        if let Some(id) = self.own_theme_shown() {
            let layout = self.theme_layout_shown();
            self.settings.save_theme_layout(id.as_str(), layout);
            self.theme_build.layout = None;
            self.show_theme_asked_for();
        }
        Ok(())
    }

    /// The key of the built-in theme whose layout the unsaved changes started from. `None` for
    /// a theme of the person's own, and for changes that outlived a theme deleted here or in
    /// another app: their cards and logo are that theme's, not those of the built-in that shows
    /// under them.
    fn draft_origin(&self) -> Option<String> {
        if self.theme_build.of_deleted { None } else { self.settings.built_in_layout_key(self.flags.themecraft_sync) }
    }

    fn submit_theme(&mut self) -> Result<(), String> {
        let submitted = (self.theme_layout_shown(), self.draft_origin());
        self.suite.save(Scope::Launcher)?;
        self.theme_build.submitted = Some(submitted);
        Ok(())
    }

    /// The name Save as new suggests: the one typed for the draft, else that of a copy.
    pub(crate) fn new_theme_name(&self, shown: &ThemeDef) -> String {
        let draft = self.suite.draft();
        let base = draft.unwrap_or(shown);
        let in_library = self.suite.in_library(&base.id);
        let named = if in_library { self.suite.theme(&base.id).is_some_and(|saved| saved.name != base.name) } else { draft.is_some() };
        let name = if named { base.name.clone() } else { crate::i18n::fmt(tl!("{name} copy"), &[("name", &base.name)]) };
        self.suite.free_name(&name)
    }

    fn save_theme_as_new(&mut self, shown: &ThemeDef) -> Result<(), String> {
        let before = self.suite.draft().cloned();
        let base = before.clone().unwrap_or_else(|| shown.clone());
        let in_library = self.suite.in_library(&base.id);
        // A draft of a built-in theme is a copy with an id of its own already (`edit_theme`),
        // unless its name now collides with a saved theme or the person chose another name.
        let given = self.theme_build.new_name.take().map(|name| self.suite.free_name(&name));
        let keep_base =
            !in_library && before.is_some() && given.as_deref().is_none_or(|name| name == base.name) && self.suite.free_name(&base.name) == base.name;
        let theme = if keep_base {
            base
        } else {
            let name = given.unwrap_or_else(|| self.new_theme_name(shown));
            crate::theme_draft::copy_named(&base, &name).ok_or_else(|| tl!("The copy could not be given an id.").to_owned())?
        };
        let submitted = (self.theme_layout_shown(), self.draft_origin());
        self.suite.save_as(theme, Scope::Launcher)?;
        self.theme_build.submitted = Some(submitted);
        Ok(())
    }

    /// Chooses `pick` on the Theme page. With unsaved changes it asks first.
    ///
    /// Compared with the choice the settings hold, not the one that shows: Match suite drawn as
    /// Modern (no ThemeCraft sync flag) becomes Modern itself when Modern is chosen, with the
    /// cards and logo kept for Modern. With unsaved changes that choice waits: the tile already
    /// marked changes nothing to see, so it has no question to ask and the changes stay.
    pub(crate) fn pick_theme(&mut self, pick: ThemePick) {
        if pick == self.kept_theme_pick() {
            return;
        }
        if self.theme_has_unsaved_changes() {
            if pick != self.theme_pick() {
                self.theme_build.asking = Some(Next::Theme(pick));
            }
        } else {
            self.show_theme(pick);
        }
    }

    /// Whether Settings is open on Customize.
    pub(crate) fn on_customize(&self) -> bool {
        matches!(self.dialog, Some(Dialog::Settings)) && self.settings_category == Category::Appearance && self.settings_page == SubPage::Customize
    }

    /// The mode the window is drawn in: the one Customize edits while it is open, else the setting.
    pub(crate) fn mode_shown(&self) -> crate::theme::ThemeChoice {
        self.customize_mode.unwrap_or(self.settings.theme)
    }

    /// Whether leaving Appearance in this frame is to be asked about: Settings is on Appearance
    /// with changes not saved, and no question is open. During a save, track navigation
    /// so a later choice supersedes the destination that was waiting for the save.
    pub(crate) fn theme_leave_guard(&self) -> Option<SubPage> {
        let here = matches!(self.dialog, Some(Dialog::Settings)) && self.settings_category == Category::Appearance;
        (here && self.theme_build.asking.is_none() && (self.theme_build.then.is_some() || self.theme_has_unsaved_changes()))
            .then_some(self.settings_page)
    }

    /// Called when the frame is drawn, with what [`Self::theme_leave_guard`] gave before it. If a
    /// control took the person out of Appearance (the Done arrow, Escape, another category, a
    /// page of the header), they are put back on `held` and asked about the changes first. Where
    /// they were going is kept for the answer. One place, so no way out is missed.
    pub(crate) fn hold_theme_leave(&mut self, held: Option<SubPage>) {
        let Some(page) = held else { return };
        if self.suite.is_saving() {
            if !matches!(self.dialog, Some(Dialog::Settings)) || self.settings_category != Category::Appearance || self.settings_page != page {
                self.theme_build.then = None;
            }
            return;
        }
        if !self.theme_has_unsaved_changes() {
            return;
        }
        let to = match &self.dialog {
            None => None,
            Some(Dialog::Settings) if self.settings_category != Category::Appearance => Some((self.settings_category, self.settings_page)),
            // Still on Appearance, or a dialog opened over Settings.
            Some(_) => return,
        };
        self.dialog = Some(Dialog::Settings);
        self.settings_category = Category::Appearance;
        self.settings_page = page;
        self.theme_build.asking = Some(Next::Leave(to));
    }

    /// What to do with the unsaved changes before what was asked for is done. Cancel keeps the
    /// changes, the theme and the page. A failed save keeps them too, and says why.
    pub(crate) fn answer_theme_ask(&mut self, answer: Answer, shown: Option<&ThemeDef>) -> Result<(), String> {
        let Some(pick) = self.theme_build.asking.take() else { return Ok(()) };
        self.theme_build.ask_error = None;
        match answer {
            Answer::Cancel => Ok(()),
            Answer::Discard => {
                self.discard_theme_changes();
                self.follow(pick);
                Ok(())
            }
            Answer::Save | Answer::SaveAsNew => {
                self.theme_build.then = Some(pick.clone());
                let saved = match shown {
                    Some(shown) => self.save_theme(shown, answer == Answer::SaveAsNew),
                    None => Err(tl!("There is nothing to save.").to_owned()),
                };
                if saved.is_err() {
                    // The question stays open to say why, where the save bar is on another page.
                    self.theme_build.then = None;
                    self.theme_build.asking = Some(pick);
                }
                saved
            }
        }
    }

    /// Shows `pick`, with nothing unsaved left over.
    fn show_theme(&mut self, pick: ThemePick) {
        // A saved draft stays shown until its theme loads, which a theme no longer chosen never
        // does: dropped here, it cannot hide the theme picked.
        self.discard_theme_changes();
        self.settings.theme_source = pick.source;
        if let Some(own) = pick.own {
            self.settings.own_theme = Some(own);
        }
    }

    /// Does what the question was about, now that the changes are saved or dropped.
    fn follow(&mut self, next: Next) {
        match next {
            Next::Theme(pick) => self.show_theme(pick),
            Next::Header(page) => self.show_header_page(page),
            Next::Leave(None) => self.dialog = None,
            Next::Leave(Some((category, page))) => {
                self.settings_category = category;
                self.settings_page = page;
            }
        }
    }

    fn show_theme_asked_for(&mut self) {
        if let Some(next) = self.theme_build.then.take() {
            self.follow(next);
        }
    }

    /// The settings follow a finished save: the saved theme is shown in the launcher with the
    /// card layout and logo of the draft, then the theme asked for, if the save came from the
    /// ask. They follow a finished delete too ([`Self::apply_deleted_theme`]). Called once a frame.
    pub(crate) fn apply_saved_theme(&mut self) {
        self.apply_deleted_theme();
        // A pending suite choice must survive a quit, including when running in the tray.
        self.settings.suite_handoff = self.suite.handoff().map(|id| id.as_str().to_owned());
        if let Some(Err(error)) = self.suite.notice() {
            self.theme_build.submitted = None;
            // The save bar is only on Customize. Reopen the question on the page
            // that requested the save so a late refusal is visible there too.
            if let Some(next) = self.theme_build.then.take() {
                self.theme_build.asking = Some(next);
                self.theme_build.ask_error = Some(error.clone());
            }
        }
        let Some(Saved { id, scope }) = self.suite.take_saved() else { return };
        self.theme_build.orphaned = false;
        self.theme_build.of_deleted = false;
        match scope {
            Scope::Launcher => {
                // Even a change back to the previous settings is now an unsaved edit.
                let current = self.theme_layout_shown();
                let (submitted, from) = self.theme_build.submitted.take().unwrap_or((current, None));
                // The older layout of the built-in the draft came from goes with the new theme
                // only where that theme lasts: an in-memory library loses it on a reload, and
                // another app may have deleted it before this answer was read.
                let lasting = self.suite.keeps_themes() && self.suite.in_library(&id);
                self.settings.show_saved_theme(id.as_str(), submitted, from.filter(|_| lasting).as_deref());
                self.draft_theme_layout(current);
                // A change made while the save was on its way, of cards, logo or colours, is in
                // no saved theme: the theme asked for would drop it, so this one stays shown.
                if current != submitted || self.suite.draft_is_unsaved() {
                    self.theme_build.then = None;
                }
            }
            Scope::AllApps => self.settings.theme_source = ThemeSource::Suite,
        }
        self.show_theme_asked_for();
    }
}

#[cfg(test)]
#[path = "theme_builder_tests.rs"]
mod tests;
