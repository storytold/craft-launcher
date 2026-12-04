//! The order of the Nightly page: the same choices as the Apps page's Sort, applied to what each
//! Nightly card is about (its offered build, its Nightly install).
//!
//! Invariants: a sort only reorders, it never drops an entry; ties keep the catalogue's order;
//! entries with no value for the key (no build date) go last whichever way it sorts.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use artcraft_launcher_core::protocol::LatestRelease;

use crate::model::AppEntry;
use crate::settings::SortKey;

/// Sort `entries` (catalogue order) in place for the Sort choice `(key, descending)`.
/// `launches` counts how often each app was opened, for "Frequently used".
pub(crate) fn order(entries: &mut [&AppEntry], (key, descending): (SortKey, bool), launches: &BTreeMap<String, u32>) {
    let dir = |o: Ordering| if descending { o.reverse() } else { o };
    let built = |e: &AppEntry| match &e.latest {
        Some(LatestRelease::Found(release)) => release.published_at,
        _ => None,
    };
    // A stable sort, so equal keys keep the catalogue order they arrived in.
    entries.sort_by(|a, b| match key {
        SortKey::Name => dir(a.app.name.cmp(b.app.name)),
        SortKey::Released => match (built(a), built(b)) {
            (Some(x), Some(y)) => dir(x.cmp(&y)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        SortKey::Frequent => {
            let opened = |e: &AppEntry| launches.get(e.app.id).copied().unwrap_or(0);
            dir(opened(a).cmp(&opened(b)))
        }
        SortKey::Installation => dir(a.installed.is_none().cmp(&b.installed.is_none())).then(a.app.name.cmp(b.app.name)),
        _ => Ordering::Equal,
    });
}

#[cfg(test)]
mod tests {
    use artcraft_launcher_core::{CraftApp, Release};

    use super::*;

    fn entry(id: &str, published: Option<i64>) -> AppEntry {
        let mut e = AppEntry::new(CraftApp::by_id(id).unwrap());
        e.latest = published.map(|at| LatestRelease::Found(Release { published_at: Some(at), ..Default::default() }));
        e
    }

    #[test]
    fn newest_build_first_and_undated_builds_last_both_ways() {
        let (old, new, none) = (entry("photocraft", Some(1)), entry("filmcraft", Some(2)), entry("gridcraft", None));
        for descending in [true, false] {
            let mut list = vec![&none, &old, &new];
            order(&mut list, (SortKey::Released, descending), &BTreeMap::new());
            assert_eq!(list.last().map(|e| e.app.id), Some("gridcraft"), "undated stays last when descending={descending}");
            let first = if descending { "filmcraft" } else { "photocraft" };
            assert_eq!(list[0].app.id, first);
        }
    }
}
