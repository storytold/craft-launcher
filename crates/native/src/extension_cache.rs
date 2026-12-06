//! The last first page of the craft.ing catalog, kept on disk so Extensions shows listings at
//! once on the next launch while it asks for fresh ones.
//!
//! The file is a convenience copy of public listings, not a trusted source: it is read with a
//! size cap and parsed by the same types as a network answer, and a listing can still only lead
//! to its craft.ing project page (`Listing::project_page`). An unreadable file means no copy.
use std::path::{Path, PathBuf};

use artcraft_launcher_core::extensions::CatalogPage;

use crate::paths::{Paths, write_atomic};

/// Far above a real page of listings, and small enough to read on the UI thread.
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

/// Serialised on the caller's thread so the caller keeps its catalog; write with [`write`].
pub(crate) fn encode(catalog: &CatalogPage) -> Option<Vec<u8>> {
    serde_json::to_vec(catalog).ok().filter(|bytes| bytes.len() <= MAX_BYTES)
}

pub(crate) fn write(path: &Path, bytes: &[u8]) {
    if let Err(why) = write_atomic(path, bytes) {
        log::warn!("could not save the extension catalog: {why}");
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
        write(&file, &encode(&catalog).unwrap());
        let saved = load(&file).expect("the saved catalog loads");
        let item = &saved.items[0];
        assert_eq!((item.name.as_str(), item.path_slug.as_str(), item.namespace.handle.as_str()), ("Ink Brush", "ink-brush", "studio"));
        assert_eq!((item.details.kind.as_str(), item.details.featured, item.details.review_count), ("plugin", true, 3));
        assert_eq!(item.compatibility[0].host, "PhotoCraft");
        assert_eq!(saved.total, Some(1));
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
}
