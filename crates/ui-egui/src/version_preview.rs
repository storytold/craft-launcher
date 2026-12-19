//! The version a person is only looking at in the details card.
//!
//! A pick in the card's version list is a look at that release, not a choice: the header offers
//! "Install version X", and closing the card or moving to another app drops the look. Invariants:
//!
//! - A look never reaches `settings.versions`. So it is never saved, also not when the launcher
//!   quits with the card open, and it is never the update policy.
//! - The backend is told about it ([`LauncherUi::backend_versions`]), because it has to check that
//!   release before the header can offer it. The release on screen is then the one looked at, so
//!   while a look is pending, automatic updates and "Update all" leave that app alone
//!   ([`LauncherUi::previewing`]).
//! - A look becomes the choice only when an install of that app is sent, which is after any folder
//!   or replace prompt ([`LauncherUi::commit_version_preview`]).

use std::collections::BTreeMap;

use artcraft_launcher_core::protocol::VersionTrack;

use crate::app::LauncherUi;

impl LauncherUi {
    /// What `id` follows on screen: the version being looked at, else the saved choice.
    pub(crate) fn version_track(&self, id: &str) -> VersionTrack {
        match &self.version_preview {
            Some((app, track)) if app == id => track.clone(),
            _ => self.settings.versions.get(id).cloned().unwrap_or_default(),
        }
    }

    /// Whether a version of `id` is only being looked at.
    pub(crate) fn previewing(&self, id: &str) -> bool {
        self.version_preview.as_ref().is_some_and(|(app, _)| app == id)
    }

    /// The versions the backend checks: the saved choices, with the one being looked at in place
    /// of its app's.
    pub(crate) fn backend_versions(&self) -> BTreeMap<String, VersionTrack> {
        let mut versions = self.settings.versions.clone();
        if let Some((app, track)) = &self.version_preview {
            if *track == VersionTrack::Stable {
                versions.remove(app);
            } else {
                versions.insert(app.clone(), track.clone());
            }
        }
        versions
    }

    /// Looks at `track` for `id`, and checks again so the release on screen is that one. Picking
    /// the saved choice ends the look.
    pub(crate) fn preview_version(&mut self, id: &str, track: VersionTrack) {
        let saved = self.settings.versions.get(id).cloned().unwrap_or_default();
        self.version_preview = (track != saved).then(|| (id.to_string(), track));
        self.configure();
        self.check_now_from_ui();
    }

    /// An install of `id` is being sent: the version looked at is now the choice.
    pub(crate) fn commit_version_preview(&mut self, id: &str) {
        let Some((app, track)) = self.version_preview.take_if(|(app, _)| app == id) else {
            return;
        };
        if track == VersionTrack::Stable {
            self.settings.versions.remove(&app);
        } else {
            self.settings.versions.insert(app, track);
        }
    }

    /// The details card closed, or moved to another app, without an install: the version picked in
    /// its list was only a look, so the saved choice shows again (Jeremy, 05/12). A prompt opened
    /// from the card (the install folder) keeps the look until it is answered.
    pub(crate) fn revert_left_preview(&mut self) {
        if self.dialog.is_none() && self.version_preview.as_ref().is_some_and(|(app, _)| self.detail.as_deref() != Some(app.as_str())) {
            self.drop_version_preview();
        }
    }

    /// Ends a look without keeping it, and checks again so the card shows the saved choice's release.
    pub(crate) fn drop_version_preview(&mut self) {
        if self.version_preview.take().is_some() {
            self.configure();
            self.check_now_from_ui();
        }
    }
}
