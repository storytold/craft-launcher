//! Covers for the listings that are Craft apps: the lead screenshot of the app's own details page
//! (`core::details`), which the launcher already fetches for the details drawer.
//!
//! craft.ing's catalog names no cover (only its featured list does), so until it does, a listing
//! for an app the launcher installs borrows that app's picture. A listing craft.ing gives a cover
//! keeps its own. The pictures arrive through the app's picture store, already checked there
//! (`details::Picture::from_result`), and the drawer draws the same bytes under the same address.
//!
//! A listing is taken for a Craft app as `parts::craft_app` says, as `Thumbs::tile` does for icons.
// shortcut: asking for an app's pictures fetches its whole page, not only the lead picture (they
// are saved on disk, and the drawer then opens with them). Upgrade to a lead-only request when
// `Command::FetchScreenshots` can name one picture.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::extensions::Listing;

use crate::details::Picture;

#[derive(Default)]
pub(super) struct AppShots {
    /// Apps whose pictures were asked for. An app is asked for once, so pictures that cannot be
    /// had are not fetched again on every frame.
    asked: HashSet<&'static str>,
    held: HashMap<&'static str, Arc<[u8]>>,
}

/// The app a listing stands for and the name of its lead picture, when it has a page with one.
fn lead(item: &Listing) -> Option<(&'static str, &'static str)> {
    let details = AppDetails::by_id(super::parts::craft_app(item)?)?;
    Some((details.id, details.shots.first()?.key))
}

impl AppShots {
    /// The apps among `listings` whose lead picture is wanted (the listing has no cover of its
    /// own) and has not been asked for. They count as asked from now on.
    pub(super) fn wanted(&mut self, listings: &[Listing]) -> Vec<&'static str> {
        let apps = listings.iter().filter(|item| item.cover_url().is_none()).filter_map(|item| Some(lead(item)?.0));
        apps.filter(|app| self.asked.insert(app)).collect()
    }

    /// Takes the lead pictures that have arrived in the app's picture store.
    pub(super) fn hold(&mut self, listings: &[Listing], pictures: &HashMap<(String, String), Picture>) {
        for (app, key) in listings.iter().filter_map(lead) {
            if self.asked.contains(app)
                && !self.held.contains_key(app)
                && let Some(Picture::Ready(bytes)) = pictures.get(&(app.to_owned(), key.to_owned()))
            {
                self.held.insert(app, bytes.clone());
            }
        }
    }

    /// The lead picture of the app `item` stands for, once it has arrived.
    pub(super) fn source(&self, item: &Listing) -> Option<egui::ImageSource<'static>> {
        let (app, key) = lead(item)?;
        let bytes = self.held.get(app)?.clone();
        Some(egui::ImageSource::Bytes { uri: format!("bytes://screenshots/{app}/{key}.jpg").into(), bytes: egui::load::Bytes::Shared(bytes) })
    }
}
