//! The last whole craft.ing catalog, kept on disk so Extensions shows listings at once on the
//! next launch while it asks for fresh ones.
//!
//! The file is a convenience copy of public listings, not a trusted source: it is read with a
//! size cap and parsed by the same types as a network answer, and a listing can still only lead
//! to its craft.ing project page (`Listing::project_page`). An unreadable file means no copy.
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use artcraft_launcher_core::extensions::CatalogPage;

use crate::paths::{Paths, write_atomic};

/// Ten pages at the response cap of one page each would be 5 MiB; real pages are far smaller.
const MAX_BYTES: usize = 2 * 1024 * 1024;

pub(crate) fn path(paths: &Paths) -> PathBuf {
    paths.feed_cache().with_file_name("launcher-extensions.json")
}

/// The saved catalog, or `None` when there is none, it is too large, unreadable or empty.
pub(crate) fn load(path: &Path) -> Option<CatalogPage> {
    let bytes = crate::hosted_catalog::read_capped(path, MAX_BYTES)?;
    let catalog: CatalogPage = serde_json::from_slice(&bytes).ok()?;
    (!catalog.items.is_empty()).then_some(catalog)
}

/// Serialised on the caller's thread so the caller keeps its catalog; write with [`Saves`].
///
/// The featured listings held apart are an extra: when they take the copy over the cap, the
/// catalog's own listings are kept without them, and the featured list brings them back.
pub(crate) fn encode(catalog: &CatalogPage) -> Option<Vec<u8>> {
    let fits = |bytes: &Vec<u8>| bytes.len() <= MAX_BYTES;
    serde_json::to_vec(catalog).ok().filter(fits).or_else(|| {
        if catalog.apart.is_empty() {
            return None;
        }
        let own = CatalogPage { items: catalog.items.clone(), next_offset: catalog.next_offset, total: catalog.total, apart: Vec::new() };
        serde_json::to_vec(&own).ok().filter(fits)
    })
}

fn write(path: &Path, bytes: &[u8]) {
    if let Err(why) = write_atomic(path, bytes) {
        log::warn!("could not save the extension catalog: {why}");
    }
}

/// The saves that wait to be written, so the copy on disk is always the last one handed in.
///
/// `write_atomic` makes each file whole, but two writer threads can finish in either order, so
/// an older page could land on top of a newer one. Here one writer works at a time and takes
/// only the newest save: a save handed in while another is being written waits its turn, and
/// replaces any older one that still waits.
pub(crate) struct Saves {
    state: Mutex<State>,
}

struct State {
    waiting: Option<(PathBuf, Vec<u8>)>,
    writing: bool,
}

/// The saves of this process. There is one cache file, so one line for it.
pub(crate) static SAVES: Saves = Saves::new();

impl Saves {
    pub(crate) const fn new() -> Self {
        Self { state: Mutex::new(State { waiting: None, writing: false }) }
    }

    /// Hands in the newest copy. Returns true when no writer is at work: the caller must then
    /// run [`Saves::write_all`] off the UI thread, or call [`Saves::give_up`] if it cannot.
    #[must_use]
    pub(crate) fn submit(&self, path: PathBuf, bytes: Vec<u8>) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.waiting = Some((path, bytes));
        !std::mem::replace(&mut state.writing, true)
    }

    /// Writes the newest copy, and again while a newer one came in meanwhile.
    pub(crate) fn write_all(&self) {
        loop {
            let next = {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                let next = state.waiting.take();
                state.writing = next.is_some();
                next
            };
            let Some((path, bytes)) = next else { return };
            write(&path, &bytes);
        }
    }

    /// The writer could not start: drops the waiting copy so the next save starts one again.
    pub(crate) fn give_up(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.waiting = None;
        state.writing = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page as craft.ing sends it, with the flattened detail fields beside the listing's own.
    const PAGE: &str = r#"{"items":[{"name":"Ink Brush","summary":"Brushes","namespace":{"handle":"studio","display_name":"Studio"},
        "path_slug":"ink-brush","kind":"plugin","featured":true,"rating_average":4.5,"review_count":3,
        "compatibility":[{"host":"PhotoCraft"}]}],"next_offset":null,"total":1}"#;

    #[test]
    fn a_saved_catalog_reads_back_with_its_details() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("launcher-extensions.json");
        let catalog: CatalogPage = serde_json::from_str(PAGE).unwrap();
        let saves = Saves::new();
        assert!(saves.submit(file.clone(), encode(&catalog).unwrap()), "the first save starts a writer");
        saves.write_all();
        let saved = load(&file).expect("the saved catalog loads");
        let item = &saved.items[0];
        assert_eq!((item.name.as_str(), item.path_slug.as_str(), item.namespace.handle.as_str()), ("Ink Brush", "ink-brush", "studio"));
        assert_eq!((item.details.kind.as_str(), item.details.featured, item.details.review_count), ("plugin", true, 3));
        assert_eq!(item.compatibility[0].host, "PhotoCraft");
        assert_eq!(saved.total, Some(1));
    }

    #[test]
    fn featured_listings_too_large_to_keep_do_not_cost_the_catalog_its_copy() {
        let mut catalog: CatalogPage = serde_json::from_str(PAGE).unwrap();
        let mut far = catalog.items[0].clone();
        far.details.description = Some("a".repeat(MAX_BYTES));
        catalog.apart.push(far);
        let kept: CatalogPage = serde_json::from_slice(&encode(&catalog).expect("the catalog's own listings fit")).unwrap();
        assert_eq!((kept.items.len(), kept.apart.len(), kept.total), (1, 0, Some(1)));
        // Its own listings over the cap are still no copy.
        catalog.items[0].details.description = Some("a".repeat(MAX_BYTES));
        assert!(encode(&catalog).is_none());
    }

    #[test]
    fn a_missing_broken_empty_or_oversized_file_is_no_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("launcher-extensions.json");
        assert!(load(&file).is_none(), "missing");
        std::fs::write(&file, b"not JSON").unwrap();
        assert!(load(&file).is_none(), "broken");
        std::fs::write(&file, br#"{"items":[],"next_offset":null,"total":0}"#).unwrap();
        assert!(load(&file).is_none(), "empty");
        let mut big = PAGE.as_bytes().to_vec();
        big.resize(MAX_BYTES + 1, b' ');
        std::fs::write(&file, big).unwrap();
        assert!(load(&file).is_none(), "oversized");
    }

    /// A populated page is handed in, then an empty one before the writer has run: the empty
    /// one is the last word, so the listings that are gone do not come back on the next launch.
    #[test]
    fn the_last_save_handed_in_is_the_one_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("launcher-extensions.json");
        let populated: CatalogPage = serde_json::from_str(PAGE).unwrap();
        let empty = CatalogPage { items: Vec::new(), next_offset: None, total: Some(0), apart: Vec::new() };
        let saves = Saves::new();
        assert!(saves.submit(file.clone(), encode(&populated).unwrap()));
        assert!(!saves.submit(file.clone(), encode(&empty).unwrap()), "a second save does not start a second writer");
        saves.write_all();
        assert!(load(&file).is_none(), "the empty page won");
        // The writer has finished, so the next save starts one again, and it too is written.
        assert!(saves.submit(file.clone(), encode(&populated).unwrap()));
        saves.write_all();
        assert!(load(&file).is_some());
    }
}
