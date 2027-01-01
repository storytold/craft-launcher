//! Writes to the suite library from the Themes page: the editor's save ([`SuiteTheme::save`]), the
//! user's own themes listed to rename or delete ([`SuiteTheme::own_themes`]), a theme file added
//! from someone else ([`SuiteTheme::add_file`]) and a theme's file read to share
//! ([`SuiteTheme::export`]).
//!
//! A child of `theme_suite`, so the suite client stays private to the two.
//!
//! Invariants: only library themes (`user.` ids) are listed, renamed or deleted; built-ins never
//! are. A theme the suite selection shows is not deleted, since every Craft app shows it (the
//! store refuses it too). A file is added as a copy, so it never replaces a theme, and the store
//! checks it: nothing here trusts its bytes. One rename, delete, add or export at a time, and none while a save is on its way;
//! each answer arrives with a later [`SuiteTheme::refresh`]. A save over a library theme carries
//! the stamp of the file the draft started from, never a stamp read after another app could have
//! changed it. Use in all apps is done only when the suite has taken the theme choice too.

use std::sync::Arc;

use craft_theme::edit::{self, Edit, Meta};
use craft_theme::{ThemeDef, ThemeId, format};
use craft_theme_store::{FileStamp, Op, OpOutput, Problem, SelectionChange, StoreError};

use super::{Saved, Scope, SuiteTheme};

/// A save on its way to the suite folder.
#[derive(Clone, Debug)]
pub(super) struct Saving {
    scope: Scope,
    /// The draft's revision when it was sent: a later one has edits the save does not.
    draft_revision: u64,
    how: How,
}

#[derive(Clone, Debug)]
enum How {
    /// A theme new to the library, added as a copy so it never replaces another file. `sent` is
    /// the theme as the library reads the bytes sent, to know the file again
    /// ([`SuiteTheme::imported_stamp`]).
    Import { request: u64, sent: Option<Box<ThemeDef>> },
    /// A library theme saved over, guarded by the stamp it was loaded with.
    Replace,
}

/// A theme of the user's own in the suite library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnTheme {
    pub id: ThemeId,
    /// The author's name for it, not translated.
    pub name: String,
}

/// What a finished rename or delete did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LibraryDone {
    Renamed(ThemeId),
    Deleted(ThemeId),
    /// A theme file was added, under this id.
    Added(ThemeId),
    /// A theme's file was read, to be saved where the person chooses.
    Exported(ThemeId),
}

/// The largest theme file [`SuiteTheme::add_file`] takes. Theme files are a few kilobytes.
pub const THEME_FILE_MAX: usize = 1024 * 1024;

/// A rename or delete sent to the suite folder: its request and the theme, and for a rename the
/// name and the stamp of the file it replaces.
#[derive(Clone, Debug)]
enum Pending {
    Rename(u64, ThemeId, String, FileStamp),
    Delete(u64, ThemeId, u64),
    Add(u64),
    Export(u64, ThemeId),
}

impl Pending {
    fn request(&self) -> u64 {
        match self {
            Self::Rename(request, ..) | Self::Delete(request, ..) | Self::Add(request) | Self::Export(request, _) => *request,
        }
    }
}

/// The library changes' state in [`SuiteTheme`].
#[derive(Default)]
pub(super) struct LibraryState {
    pending: Option<Pending>,
    notice: Option<Result<LibraryDone, String>>,
    /// A finished delete the settings have not taken yet ([`SuiteTheme::take_deleted`]).
    deleted: Option<ThemeId>,
    /// A finished add the settings have not taken yet ([`SuiteTheme::take_added`]).
    added: Option<ThemeId>,
    /// A theme file read and not yet saved by the host ([`SuiteTheme::take_exported`]).
    exported: Option<(String, Arc<[u8]>)>,
}

fn t(text: &'static str) -> String {
    crate::i18n::t(text).to_owned()
}

impl SuiteTheme {
    /// Saves the draft to the suite library, then shows it where `scope` says. A theme new to the
    /// library goes in as a copy; one already there is saved over, unless another app changed it
    /// since it was loaded. The answer arrives with a later [`Self::refresh`].
    pub fn save(&mut self, scope: Scope) -> Result<(), String> {
        let Some(draft) = self.draft.as_deref() else {
            return Err(crate::i18n::t("There is nothing to save.").to_owned());
        };
        if self.is_saving() {
            return Err(crate::i18n::t("A save is still on its way.").to_owned());
        }
        // A delete on its way may be of this draft's theme: the save waits for its answer.
        if self.library.pending.is_some() {
            return Err(t("A change is still on its way."));
        }
        let not_written = |error: craft_theme::format::FormatErrors| {
            crate::i18n::fmt(crate::i18n::t("The theme was not saved: {error}"), &[("error", &error.to_string())])
        };
        let text = format::to_file(draft).and_then(|file| format::write(&file)).map_err(not_written)?;
        let bytes: Arc<[u8]> = Arc::from(text.into_bytes());
        // A theme deleted in another app since the draft started goes back in as a new one.
        let replaces = self.replaces.clone().filter(|(id, _)| *id == draft.id && self.client.in_library(id));
        let how = match replaces {
            Some((id, stamp)) => {
                if !self.client.save_theme(id, bytes, stamp) {
                    return Err(crate::i18n::t("A save is still on its way.").to_owned());
                }
                // The file the list holds now, not the one this save replaces: after a save the
                // list has not caught up with, those differ, and the list's is the stale one.
                self.before_save = self.stamp(&draft.id);
                How::Replace
            }
            None => {
                self.before_save = None;
                let sent = format::parse(&bytes).ok().map(|parsed| Box::new(parsed.theme));
                How::Import { request: self.client.watch().request(Op::Import { bytes, as_copy: true, show_in_apps: true }), sent }
            }
        };
        self.saving = Some(Saving { scope, draft_revision: self.draft_revision, how });
        self.notice = None;
        Ok(())
    }

    /// Saves `copy` in place of the draft, as [`Self::save`] does. Refused, the draft is back as
    /// it was, with the stamp its edit started from: a later save still replaces only the file
    /// that draft was made from, not one another app has written since.
    pub fn save_as(&mut self, copy: ThemeDef, scope: Scope) -> Result<(), String> {
        let before = (self.draft.clone(), self.replaces.clone(), self.held.clone());
        self.set_draft(Some(copy));
        let sent = self.save(scope);
        if sent.is_err() {
            (self.draft, self.replaces, self.held) = before;
            self.draft_revision += 1;
        }
        sent
    }

    /// Takes the answer to the save in flight, if it has arrived.
    pub(super) fn settle_save(&mut self) {
        let Some(Saving { scope, draft_revision, how }) = self.saving.clone() else { return };
        let lost = || crate::i18n::t("The suite folder did not answer the save. Try again.").to_owned();
        let answer = match how {
            How::Import { request, sent } => {
                let snapshot = self.client.snapshot();
                match snapshot.result(request) {
                    Some(Ok(OpOutput::Imported { id, .. })) => Some(Ok((id.clone(), self.imported_stamp(id, sent.as_deref())))),
                    Some(Err(error)) => Some(Err(error.to_string())),
                    Some(Ok(_)) => Some(Err(lost())),
                    // Pushed out of the snapshot by newer results before this refresh.
                    None if snapshot.results.first().is_some_and(|(id, _)| *id > request) => Some(Err(lost())),
                    None => None,
                }
            }
            How::Replace => self.client.take_saved().map(|(id, result)| result.map(|stamp| (id, Some(stamp))).map_err(|error| error.to_string())),
        };
        let Some(answer) = answer else { return };
        self.saving = None;
        let answer = answer.map_err(|error| crate::i18n::fmt(crate::i18n::t("The theme was not saved: {error}"), &[("error", &error)]));
        let stamp = answer.as_ref().ok().and_then(|(_, stamp)| *stamp);
        let saved = match answer {
            Ok((id, _)) => Saved { id, scope },
            Err(error) => {
                self.notice = Some(Err(error));
                return;
            }
        };
        if let Some(draft) = &mut self.draft {
            Arc::make_mut(draft).id = saved.id.clone();
        }
        self.replaces = stamp.map(|stamp| (saved.id.clone(), stamp));
        // Edits made while the save was on its way stay a draft, now of the saved theme.
        self.held = (self.draft_revision == draft_revision).then(|| saved.id.clone());
        self.draft_revision += 1;
        if saved.scope == Scope::AllApps {
            let id = Some(saved.id.clone());
            self.client
                .change(craft_theme_store::Scope::Suite, SelectionChange { theme_light: id.clone(), theme_dark: id, ..SelectionChange::default() });
            // Not done yet: the suite's answer to the choice comes with a later sync.
            self.selecting = Some(saved);
        } else {
            self.unapplied = Some(saved.clone());
            self.notice = Some(Ok(saved));
        }
    }

    /// Takes the suite's answer to the theme choice a Use in all apps save sent, once it has
    /// arrived. Refused or failed, the theme stays in the library and stays a draft, and the
    /// settings do not follow a choice that was not made.
    pub(super) fn settle_selection(&mut self) {
        if self.client.is_pending() {
            return;
        }
        let Some(saved) = self.selecting.take() else { return };
        let refused = if self.client.conflict().is_some() {
            Some(t(
                "Saved to your themes. Another Craft app chose a theme at the same time, so every app still shows that one. Choose it in ThemeCraft to show it in every app.",
            ))
        } else {
            self.client.failure().map(|(_, error)| {
                crate::i18n::fmt(crate::i18n::t("Saved to your themes, but not shown in every Craft app: {error}"), &[("error", &error.to_string())])
            })
        };
        self.client.dismiss();
        match refused {
            Some(error) => {
                self.held = None;
                self.notice = Some(Err(error));
            }
            None => {
                self.unapplied = Some(saved.clone());
                self.notice = Some(Ok(saved));
            }
        }
    }

    /// The theme of a Use in all apps choice the suite has not answered yet, for the settings to
    /// keep: a launcher that quits before the answer asks [`Self::took`] at its next start.
    pub fn handoff(&self) -> Option<&ThemeId> {
        self.selecting.as_ref().map(|saved| &saved.id)
    }

    /// Whether the suite shows theme `id` in both modes: the answer to a Use in all apps choice
    /// that an earlier run sent and quit before hearing. False when the choice was refused, or
    /// another app has chosen since. `None` when the suite's selection could not be read, so
    /// nothing is known: an unread selection is no one's choice and answers nothing.
    pub fn took(&self, id: &ThemeId) -> Option<bool> {
        if !self.client.selection_read() {
            return None;
        }
        let chosen = &self.client.accepted().suite;
        Some(chosen.theme_light.as_ref() == Some(id) && chosen.theme_dark.as_ref() == Some(id))
    }

    /// The stamp of the file an import wrote as `id`: what the next save of the draft replaces.
    /// `None` when the library's file is no longer that one, because another app saved over it
    /// before this refresh: its stamp would let the next save replace that change, so the next
    /// save goes in as a new theme instead. An import as a copy changes only the id.
    fn imported_stamp(&self, id: &ThemeId, sent: Option<&ThemeDef>) -> Option<FileStamp> {
        let entry = self.client.snapshot().index.iter().find(|entry| entry.id == *id)?;
        let ours = sent.is_some_and(|sent| ThemeDef { id: id.clone(), ..sent.clone() } == entry.theme);
        ours.then_some(entry.stamp)
    }

    /// Whether library theme `id` has gone from the library, as when another Craft app deletes
    /// it. False until the library has been listed (the snapshot at open lists none), while it
    /// cannot be listed, and for a theme whose file is there but cannot be used. The store
    /// reports a missing file of the theme the launcher shows as a problem too: that one is gone.
    /// The generation is the snapshot's own, so a listing published since is not taken for it.
    pub fn has_gone(&self, id: &ThemeId) -> bool {
        let snapshot = self.client.snapshot();
        let unsure = |problem: &Problem| match problem {
            Problem::LibraryUnreadable { kind: craft_theme_store::FileKind::Theme, .. } | Problem::Watcher(_) => true,
            Problem::File { kind: craft_theme_store::FileKind::Theme, stem, error } => {
                stem == id.as_str() && !matches!(error, StoreError::NotFound(_))
            }
            _ => false,
        };
        snapshot.generation > 0 && !snapshot.in_library(id) && !snapshot.problems.iter().any(unsure)
    }

    /// The stamp of library theme `id`'s file.
    pub(super) fn stamp(&self, id: &ThemeId) -> Option<FileStamp> {
        self.client.snapshot().index.iter().find(|entry| entry.id == *id).map(|entry| entry.stamp)
    }

    /// `name`, or `name 2`, `name 3` and so on when a library theme has the name or its id, so a
    /// new copy neither replaces nor is taken for an earlier one.
    pub fn free_name(&self, name: &str) -> String {
        let snapshot = self.client.snapshot();
        let taken = |name: &str| {
            let id = crate::theme_draft::user_id(name);
            snapshot.index.iter().any(|entry| entry.name == name || Some(&entry.id) == id.as_ref())
        };
        // Each entry may block one candidate by name and another by id.
        let numbered = (2..=snapshot.index.len().saturating_mul(2).saturating_add(2)).map(|n| format!("{name} {n}"));
        std::iter::once(name.to_owned()).chain(numbered).find(|name| !taken(name)).unwrap_or_else(|| name.to_owned())
    }

    /// The user's own themes in the library, by name.
    pub fn own_themes(&self) -> Vec<OwnTheme> {
        let mut themes: Vec<OwnTheme> = self
            .client
            .snapshot()
            .index
            .iter()
            .filter(|entry| !entry.id.is_builtin())
            .map(|entry| OwnTheme { id: entry.id.clone(), name: entry.name.clone() })
            .collect();
        themes.sort_by_cached_key(|theme| theme.name.to_lowercase());
        themes
    }

    /// Whether the suite's theme choice shows `id`, in either mode: every Craft app shows it.
    pub fn suite_shows(&self, id: &ThemeId) -> bool {
        let suite = &self.client.snapshot().accepted.suite;
        suite.theme_light.as_ref() == Some(id) || suite.theme_dark.as_ref() == Some(id)
    }

    /// True from [`Self::rename`] or [`Self::delete`] until its answer arrives.
    pub fn library_busy(&self) -> bool {
        self.library.pending.is_some()
    }

    /// The last rename's or delete's outcome.
    pub fn library_notice(&self) -> Option<&Result<LibraryDone, String>> {
        self.library.notice.as_ref()
    }

    /// A finished delete, once: the settings then stop naming the theme.
    pub fn take_deleted(&mut self) -> Option<ThemeId> {
        self.library.deleted.take()
    }

    /// A finished add, once: the settings then list the theme as installed.
    pub fn take_added(&mut self) -> Option<ThemeId> {
        self.library.added.take()
    }

    /// A theme's name and its file, once, for the host to save where the person chooses.
    pub fn take_exported(&mut self) -> Option<(String, Arc<[u8]>)> {
        self.library.exported.take()
    }

    /// Adds the theme file `bytes` to the library as a theme of its own, for every Craft app. The
    /// store parses and checks the file; one it refuses is not added, and the notice says why.
    pub fn add_file(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        let result = self.request_add(bytes);
        self.noted(result)
    }

    fn request_add(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        if bytes.len() > THEME_FILE_MAX {
            return Err(t("That file is too large to be a theme."));
        }
        self.ready_for_change()?;
        let request = self.client.watch().request(Op::Import { bytes: Arc::from(bytes), as_copy: true, show_in_apps: true });
        self.library.pending = Some(Pending::Add(request));
        self.library.notice = None;
        Ok(())
    }

    /// Reads library theme `id`'s file, to share. The answer arrives with a later
    /// [`Self::refresh`] ([`Self::take_exported`]).
    pub fn export(&mut self, id: &ThemeId) -> Result<(), String> {
        let result = self.request_export(id);
        self.noted(result)
    }

    fn request_export(&mut self, id: &ThemeId) -> Result<(), String> {
        if id.is_builtin() || !self.in_library(id) {
            return Err(t("That theme is no longer in your themes."));
        }
        self.ready_for_change()?;
        let request = self.client.watch().request(Op::Export(id.clone()));
        self.library.pending = Some(Pending::Export(request, id.clone()));
        self.library.notice = None;
        Ok(())
    }

    fn ready_for_change(&self) -> Result<(), String> {
        if self.library.pending.is_some() || self.is_saving() {
            return Err(t("A change is still on its way."));
        }
        Ok(())
    }

    /// Gives library theme `id` the name `name`, in every Craft app. The file is saved over with
    /// the stamp it was listed with, so a change another app made since is not lost. A draft of the
    /// theme takes the name too once it is saved, so saving the draft later does not undo it.
    pub fn rename(&mut self, id: &ThemeId, name: &str) -> Result<(), String> {
        let result = self.request_rename(id, name);
        self.noted(result)
    }

    fn request_rename(&mut self, id: &ThemeId, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(t("A theme needs a name."));
        }
        self.ready_for_change()?;
        let Some(entry) = self.client.snapshot().index.iter().find(|entry| entry.id == *id).cloned() else {
            return Err(t("That theme is no longer in your themes."));
        };
        let failed = |error: craft_theme::format::FormatErrors| {
            crate::i18n::fmt(crate::i18n::t("The theme was not renamed: {error}"), &[("error", &error.to_string())])
        };
        let renamed = edit::apply(&entry.theme, &Edit::SetMeta(Meta::Name(name.to_owned()))).map_err(failed)?;
        let text = format::to_file(&renamed).and_then(|file| format::write(&file)).map_err(failed)?;
        let request = self.client.watch().request(Op::Save { id: id.clone(), bytes: Arc::from(text.into_bytes()), expected: entry.stamp });
        self.library.pending = Some(Pending::Rename(request, id.clone(), name.to_owned(), entry.stamp));
        self.library.notice = None;
        Ok(())
    }

    /// Removes library theme `id` from every Craft app's library. Refused for a built-in and for a
    /// theme the suite's choice shows. A draft of it is dropped once the delete has succeeded: a
    /// refused delete leaves the draft and its unsaved edits.
    pub fn delete(&mut self, id: &ThemeId) -> Result<(), String> {
        let result = self.request_delete(id);
        self.noted(result)
    }

    /// A refusal stays on show in the notice line until the next change.
    fn noted(&mut self, result: Result<(), String>) -> Result<(), String> {
        if let Err(error) = &result {
            self.library.notice = Some(Err(error.clone()));
        }
        result
    }

    fn request_delete(&mut self, id: &ThemeId) -> Result<(), String> {
        if id.is_builtin() || !self.in_library(id) {
            return Err(t("That theme is no longer in your themes."));
        }
        if self.suite_shows(id) {
            return Err(t("Every Craft app shows this theme. Choose another in ThemeCraft first."));
        }
        self.ready_for_change()?;
        let request = self.client.watch().request(Op::Delete(id.clone()));
        self.library.pending = Some(Pending::Delete(request, id.clone(), self.draft_revision));
        self.library.notice = None;
        Ok(())
    }

    /// Takes the answer to the rename or delete in flight, if it has arrived.
    pub(super) fn settle_library(&mut self) {
        let Some(pending) = self.library.pending.clone() else { return };
        let request = pending.request();
        let snapshot = Arc::clone(self.client.snapshot());
        // Pushed out of the snapshot by newer results before this refresh: the change may have
        // been made all the same.
        let lost = snapshot.result(request).is_none();
        let answer = match snapshot.result(request) {
            Some(Ok(output)) => Ok(output),
            Some(Err(error)) => Err(error.to_string()),
            None if snapshot.results.first().is_some_and(|(first, _)| *first > request) => Err(t("The suite folder did not answer. Try again.")),
            None => return,
        };
        self.library.pending = None;
        let failed = |text: &'static str, error: String| crate::i18n::fmt(crate::i18n::t(text), &[("error", &error)]);
        self.library.notice = Some(match (pending, answer) {
            (Pending::Rename(_, id, name, replaced), Ok(output)) => {
                if let Some(draft) = self.draft.as_mut().filter(|draft| draft.id == id) {
                    Arc::make_mut(draft).name = name;
                }
                // The draft now starts from the renamed file, unless another app's change came
                // between the two: then its save must still be refused.
                if let (Some((own, stamp)), OpOutput::Saved(renamed)) = (&mut self.replaces, output)
                    && *own == id
                    && *stamp == replaced
                {
                    *stamp = *renamed;
                }
                Ok(LibraryDone::Renamed(id))
            }
            (Pending::Delete(_, id, draft_revision), Ok(_)) => {
                // The draft the delete was confirmed with goes with its theme. One edited while
                // the delete was on its way stays: saved, it goes in as a new theme.
                if self.draft_revision == draft_revision && self.draft.as_ref().is_some_and(|draft| draft.id == id) {
                    self.set_draft(None);
                }
                self.library.deleted = Some(id.clone());
                Ok(LibraryDone::Deleted(id))
            }
            (Pending::Add(_), Ok(OpOutput::Imported { id, .. })) => {
                self.library.added = Some(id.clone());
                Ok(LibraryDone::Added(id.clone()))
            }
            (Pending::Export(_, id), Ok(OpOutput::Exported(bytes))) => {
                let name = snapshot.index.iter().find(|entry| entry.id == id).map_or_else(|| id.as_str().to_owned(), |entry| entry.name.clone());
                self.library.exported = Some((name, Arc::clone(bytes)));
                Ok(LibraryDone::Exported(id))
            }
            (Pending::Add(_) | Pending::Export(..), Ok(_)) => Err(t("The suite folder did not answer. Try again.")),
            // The answer was lost, not the file: adding it again could make a second copy.
            (Pending::Add(_), Err(_)) if lost => {
                Err(t("The suite folder did not answer. The theme may be in your themes already: look before adding the file again."))
            }
            (Pending::Rename(..), Err(error)) => Err(failed("The theme was not renamed: {error}", error)),
            (Pending::Delete(..), Err(error)) => Err(failed("The theme was not deleted: {error}", error)),
            (Pending::Add(_), Err(error)) => Err(failed("The theme was not added: {error}", error)),
            (Pending::Export(..), Err(error)) => Err(failed("The theme was not exported: {error}", error)),
        });
    }
}
