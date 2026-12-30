//! Lifetime download totals for Apps cards of apps not yet installed (#1803, Jeremy 04/12/2026).
//!
//! Rate-limit design. Each total costs one GitHub API request per hundred releases of the app's
//! own repo, so it is the cheapest data the launcher asks for and the least urgent:
//! - A saved total stands for a day ([`FRESH_FOR`]); within that day GitHub is never asked again
//!   about that repo, restarts included (the totals live in `download-counts.json`).
//! - Every request goes through the GitHub budget at [`Priority::Stats`], the lowest priority, which
//!   keeps back more requests than any other kind. Update checks therefore always get their share.
//! - The first refusal ends the pass: an over-budget answer, GitHub's own rate limit, or an
//!   unreachable network. The rest wait for the next pass instead of queueing up.
//! - A repo that answered badly is not asked again for a day either, so a renamed or private repo
//!   can't spend a request on every pass.
//! - An app whose repo was renamed is counted under its other name when the first is not on
//!   GitHub or has no release ([`Counted::other_repo`]), as an update check finds its releases
//!   under either name.
//! - Passes never overlap ([`Pass`]), and the desktop backend starts one only after an update check
//!   has finished, so counts never compete with the check that started them.

use std::collections::BTreeMap;
use std::path::Path;

use artcraft_launcher_core::download_counts::{MAX_PAGES, page_total, page_url, stale};
use serde::{Deserialize, Serialize};

use crate::http::Fetched;

#[cfg(doc)]
use artcraft_launcher_core::{download_counts::FRESH_FOR, release::Priority};

/// Paused by policy. Changing this requires a reviewed rebuild. The cached
/// GitHub totals stay on disk and are separate from update metadata.
pub(crate) const ENABLED: bool = false;

/// One repo's saved answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    /// When GitHub was last asked (Unix seconds), answered or not.
    asked_at: i64,
    /// The last total GitHub gave, kept when a later ask failed.
    total: Option<u64>,
}

#[derive(Default, Serialize, Deserialize)]
struct CacheFile {
    repos: BTreeMap<String, Saved>,
}

/// One app to count: its id, the repo asked first, and the repo's other name, if it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Counted {
    pub app: String,
    pub repo: String,
    /// Asked when `repo` is not on GitHub or has no release: the app's former repo, or its
    /// current one when the feed still names the former.
    pub other_repo: Option<String>,
}

impl Counted {
    /// `app` counted under `repo`, the name the feed gives its repo.
    pub(crate) fn of(app: &artcraft_launcher_core::CraftApp, repo: String) -> Self {
        let other_repo = [Some(app.repo), app.former_repo].into_iter().flatten().find(|name| !name.eq_ignore_ascii_case(&repo)).map(str::to_string);
        Self { app: app.id.to_string(), repo, other_repo }
    }
}

/// What asking about one repo came to.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Total(u64),
    /// The repo is there and has no release at all. Its other name, if any, is asked next; when
    /// that has none either, nothing downloaded is the total.
    Empty,
    /// GitHub has no such repo. Its other name, if any, is asked next.
    Missing(String),
    /// GitHub, or the launcher's own budget, said "not now", or the network is gone: stop the pass.
    Hold,
    /// This repo couldn't be counted; the others still can.
    Failed(String),
}

/// Adds up every page of `repo`'s release list through `fetch`.
fn total(repo: &str, fetch: &mut impl FnMut(&str) -> Result<Fetched, String>) -> Outcome {
    let mut sum = 0u64;
    for page in 1..=MAX_PAGES {
        match fetch(&page_url(repo, page)) {
            Ok(Fetched::Body { text, .. }) => match page_total(&text) {
                Ok(found) if page == 1 && found.releases == 0 => return Outcome::Empty,
                Ok(found) => {
                    sum = sum.saturating_add(found.total);
                    if !found.full() {
                        return Outcome::Total(sum);
                    }
                }
                Err(why) => return Outcome::Failed(why),
            },
            Ok(Fetched::RateLimited { .. } | Fetched::OverBudget { .. }) => return Outcome::Hold,
            Ok(Fetched::NotFound) => return Outcome::Missing(format!("{repo} isn't on GitHub")),
            Ok(Fetched::NotModified) => return Outcome::Failed("GitHub said nothing changed to a request that named no version".into()),
            Err(why) if crate::http::is_unreachable(&why) => return Outcome::Hold,
            Err(why) => return Outcome::Failed(why),
        }
    }
    // The last page allowed was still full, so older releases are uncounted. A partial sum is not
    // a lifetime total: report none, so the card shows nothing rather than a number that is too
    // low. shortcut: a repo past MAX_PAGES (a thousand releases) never gets a total; raise
    // MAX_PAGES if an app ever publishes that many.
    Outcome::Failed(format!("{repo} has more releases than {MAX_PAGES} pages hold"))
}

/// One pass over `apps`: every saved total is reported at once through `emit`, then each repo
/// whose total is older than a day is asked again until GitHub or the budget says no. A total is
/// saved under the repo asked first, whichever name answered.
pub(crate) fn run(path: &Path, apps: &[Counted], now: i64, mut fetch: impl FnMut(&str) -> Result<Fetched, String>, mut emit: impl FnMut(&str, u64)) {
    let mut cache: CacheFile = std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    for Counted { app, repo, .. } in apps {
        if let Some(total) = cache.repos.get(repo).and_then(|saved| saved.total) {
            emit(app, total);
        }
    }
    // Longest-waiting first, never-asked before all: a pass the budget cuts short must not always
    // spend itself on the catalog's first apps, or the community apps listed last would never get
    // a total (Jeremy, 04/12). The sort is stable, so ties keep the catalog's order.
    let mut due: Vec<_> = apps
        .iter()
        .map(|counted| (counted, cache.repos.get(&counted.repo).copied().unwrap_or_default()))
        .filter(|(_, saved)| stale(saved.asked_at, now))
        .collect();
    due.sort_by_key(|(_, saved)| saved.asked_at);
    let mut changed = false;
    for (Counted { app, repo, other_repo }, _) in due {
        // Read the saved answer now, not from the list made before the pass: two catalog apps can
        // share one repo, and the second must not put back the total the first just replaced.
        let saved = cache.repos.get(repo).copied().unwrap_or_default();
        if !stale(saved.asked_at, now) {
            // Its repo was already asked in this pass, for another app: one request serves both.
            if let Some(total) = saved.total {
                emit(app, total);
            }
            continue;
        }
        let outcome = match (total(repo, &mut fetch), other_repo) {
            (Outcome::Missing(_), Some(other)) => total(other, &mut fetch),
            (Outcome::Empty, Some(other)) => match total(other, &mut fetch) {
                // The other name has nothing to add: the repo asked first stands, with no release.
                Outcome::Empty | Outcome::Missing(_) => Outcome::Empty,
                // A total, a hold, or a failure. A failure settles nothing, so the saved total stays.
                other => other,
            },
            (outcome, _) => outcome,
        };
        let total = match outcome {
            Outcome::Hold => break,
            Outcome::Total(total) => {
                emit(app, total);
                Some(total)
            }
            Outcome::Empty => {
                emit(app, 0);
                Some(0)
            }
            Outcome::Missing(why) | Outcome::Failed(why) => {
                log::info!("download count for {repo}: {why}");
                saved.total
            }
        };
        cache.repos.insert(repo.clone(), Saved { asked_at: now, total });
        changed = true;
    }
    if changed {
        match serde_json::to_vec(&cache) {
            Ok(bytes) => {
                if let Err(e) = crate::paths::write_atomic(path, &bytes) {
                    log::warn!("download counts: {e}");
                }
            }
            Err(e) => log::warn!("download counts: {e}"),
        }
    }
}

/// Marks a pass as running; a second pass started meanwhile does nothing.
pub(crate) struct Pass<'a>(&'a std::sync::atomic::AtomicBool);

impl<'a> Pass<'a> {
    pub(crate) fn start(flag: &'a std::sync::atomic::AtomicBool) -> Option<Self> {
        // `then`, not `then_some`: the guard must not exist when the pass is refused, or dropping
        // it would clear the running pass's flag and let a third pass start beside it.
        (!flag.swap(true, std::sync::atomic::Ordering::SeqCst)).then(|| Self(flag))
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use artcraft_launcher_core::download_counts::{FRESH_FOR, PAGE};
    use std::cell::RefCell;

    const NOW: i64 = 1_800_000_000;

    fn page(releases: usize, each: u64) -> Fetched {
        let row = format!(r#"{{"assets":[{{"download_count":{each}}}]}}"#);
        Fetched::Body { text: format!("[{}]", vec![row; releases].join(",")), etag: None }
    }

    fn apps(list: &[(&str, &str)]) -> Vec<Counted> {
        list.iter().map(|(a, r)| Counted { app: a.to_string(), repo: r.to_string(), other_repo: None }).collect()
    }

    fn pass(path: &Path, apps: &[Counted], now: i64, answer: impl Fn(&str) -> Result<Fetched, String>) -> (Vec<String>, Vec<(String, u64)>) {
        let asked = RefCell::new(Vec::new());
        let mut shown = Vec::new();
        run(
            path,
            apps,
            now,
            |url| {
                asked.borrow_mut().push(url.to_string());
                answer(url)
            },
            |app, total| shown.push((app.to_string(), total)),
        );
        (asked.into_inner(), shown)
    }

    #[test]
    fn every_page_of_a_repo_is_added_up_and_the_total_is_kept_for_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("counts.json");
        let list = apps(&[("photocraft", "storytold/photocraft")]);
        let answer = |url: &str| Ok(if url.contains("page=2") { page(3, 10) } else { page(PAGE, 1) });
        let (asked, shown) = pass(&path, &list, NOW, answer);
        assert_eq!(asked.len(), 2, "a full first page leads to a second");
        assert_eq!(shown, vec![("photocraft".to_string(), PAGE as u64 + 30)]);

        let (asked, shown) = pass(&path, &list, NOW + FRESH_FOR - 1, answer);
        assert!(asked.is_empty(), "within a day GitHub isn't asked again");
        assert_eq!(shown, vec![("photocraft".to_string(), PAGE as u64 + 30)], "the saved total still shows");

        let (asked, _) = pass(&path, &list, NOW + FRESH_FOR, answer);
        assert!(!asked.is_empty(), "after a day it is asked again");
    }

    #[test]
    fn the_first_refusal_ends_the_pass_and_the_rest_wait() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("counts.json");
        let list = apps(&[("a", "o/a"), ("b", "o/b"), ("c", "o/c")]);
        let (asked, shown) =
            pass(&path, &list, NOW, |url| Ok(if url.contains("/o/b/") { Fetched::OverBudget { until: NOW + 60 } } else { page(1, 4) }));
        assert_eq!(asked.len(), 2, "c waits for the next pass");
        assert_eq!(shown, vec![("a".to_string(), 4)]);
        let (asked, _) = pass(&path, &list, NOW + 60, |_| Ok(page(1, 4)));
        assert_eq!(asked.len(), 2, "b and c are asked next time, a stays saved");
    }

    #[test]
    fn a_pass_cut_short_asks_the_longest_waiting_repos_first_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("counts.json");
        let list = apps(&[("a", "o/a"), ("b", "o/b"), ("community", "c/c")]);
        let refuse_c = |url: &str| Ok(if url.contains("/c/c/") { Fetched::OverBudget { until: NOW + 60 } } else { page(1, 4) });
        let (asked, _) = pass(&path, &list, NOW, refuse_c);
        assert_eq!(asked.len(), 3, "the budget runs out on the last app");
        // A day on, every repo is due again, and the budget again allows only one request.
        let one = std::cell::Cell::new(true);
        let (asked, shown) = pass(&path, &list, NOW + FRESH_FOR, |_| {
            Ok(if one.replace(false) { page(1, 7) } else { Fetched::OverBudget { until: NOW + FRESH_FOR + 60 } })
        });
        assert!(asked[0].contains("/c/c/"), "the never-counted repo goes first: {asked:?}");
        assert!(shown.contains(&("community".to_string(), 7)), "{shown:?}");
    }

    #[test]
    fn a_repo_that_fails_keeps_its_last_total_and_waits_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("counts.json");
        let list = apps(&[("a", "o/a")]);
        pass(&path, &list, NOW, |_| Ok(page(1, 9)));
        let (_, shown) = pass(&path, &list, NOW + FRESH_FOR, |_| Ok(Fetched::NotFound));
        assert_eq!(shown, vec![("a".to_string(), 9)], "the old total still shows");
        let (asked, _) = pass(&path, &list, NOW + FRESH_FOR + 60, |_| Ok(page(1, 9)));
        assert!(asked.is_empty(), "a failed repo isn't asked again on every pass");
    }

    #[test]
    fn a_renamed_repo_is_counted_under_its_other_name_when_the_first_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("counts.json");
        let mut app = *artcraft_launcher_core::CraftApp::by_id("photocraft").unwrap();
        app.former_repo = Some("old-owner/photocraft");
        let list = vec![Counted::of(&app, app.repo.to_string())];
        let old_only = |url: &str| Ok(if url.contains("/old-owner/") { page(1, 6) } else { Fetched::NotFound });
        let (asked, shown) = pass(&path, &list, NOW, old_only);
        assert_eq!(asked.len(), 2, "the former name is asked after the current one: {asked:?}");
        assert_eq!(shown, vec![("photocraft".to_string(), 6)]);
        let (asked, shown) = pass(&path, &list, NOW + 60, old_only);
        assert!(asked.is_empty(), "the total is kept for a day like any other");
        assert_eq!(shown, vec![("photocraft".to_string(), 6)]);

        // The current name answers: the former one is never asked.
        let fresh = dir.path().join("fresh.json");
        let (asked, shown) = pass(&fresh, &list, NOW, |_| Ok(page(1, 4)));
        assert_eq!((asked.len(), shown), (1, vec![("photocraft".to_string(), 4)]));
        // The feed still names the former repo: the current one is the other name.
        assert_eq!(Counted::of(&app, "old-owner/photocraft".into()).other_repo.as_deref(), Some(app.repo));
    }

    #[test]
    fn a_repo_with_no_release_asks_its_other_name_but_unloved_releases_count_as_zero() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = *artcraft_launcher_core::CraftApp::by_id("photocraft").unwrap();
        app.former_repo = Some("old-owner/photocraft");
        let list = vec![Counted::of(&app, app.repo.to_string())];
        let shown_for = |name: &str, answer: &dyn Fn(&str) -> Fetched| pass(&dir.path().join(name), &list, NOW, |url| Ok(answer(url)));
        // The current repo lists no release: the former one's total is the app's.
        let (asked, shown) = shown_for("moved.json", &|url| if url.contains("/old-owner/") { page(2, 3) } else { page(0, 0) });
        assert_eq!((asked.len(), shown), (2, vec![("photocraft".to_string(), 6)]));
        // Releases that nobody downloaded are an answer: the former repo is not asked.
        let (asked, shown) = shown_for("unloved.json", &|url| if url.contains("/old-owner/") { page(2, 3) } else { page(1, 0) });
        assert_eq!((asked.len(), shown), (1, vec![("photocraft".to_string(), 0)]));
        // Neither name has a release: the total is zero, as for an app with one name.
        let (_, shown) = shown_for("none.json", &|_| page(0, 0));
        assert_eq!(shown, vec![("photocraft".to_string(), 0)]);
        // The other name answers badly: that settles nothing, so a total saved earlier stays.
        let kept = dir.path().join("kept.json");
        pass(&kept, &list, NOW, |_| Ok(page(1, 9)));
        let garbled = |url: &str| Ok(if url.contains("/old-owner/") { Fetched::Body { text: "<html>".into(), etag: None } } else { page(0, 0) });
        pass(&kept, &list, NOW + FRESH_FOR, garbled);
        let (_, shown) = pass(&kept, &list, NOW + FRESH_FOR + 1, |_| Ok(Fetched::NotFound));
        assert_eq!(shown, vec![("photocraft".to_string(), 9)], "the saved total was not replaced by zero");
    }

    #[test]
    fn a_repo_with_more_releases_than_are_read_gets_no_total() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("counts.json");
        let list = apps(&[("a", "o/a")]);
        let (asked, shown) = pass(&path, &list, NOW, |_| Ok(page(PAGE, 1)));
        assert_eq!(asked.len(), MAX_PAGES, "reading stops at the page limit");
        assert!(shown.is_empty(), "a partial sum is not shown as a lifetime total: {shown:?}");
    }

    #[test]
    fn two_apps_of_one_repo_share_one_request_and_one_total() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("counts.json");
        let list = apps(&[("a", "o/shared"), ("b", "o/shared")]);
        pass(&path, &list, NOW, |_| Ok(page(1, 4)));
        // A day on the total has grown. The first answer must reach both apps and stay saved.
        let later = NOW + FRESH_FOR;
        let (asked, shown) = pass(&path, &list, later, |_| Ok(page(1, 9)));
        assert_eq!(asked.len(), 1, "one request for the shared repo");
        let last = |app: &str| shown.iter().rev().find(|(a, _)| a == app).map(|(_, total)| *total);
        assert_eq!((last("a"), last("b")), (Some(9), Some(9)));
        let (_, shown) = pass(&path, &list, later + 1, |_| Ok(Fetched::NotFound));
        assert_eq!(shown, vec![("a".to_string(), 9), ("b".to_string(), 9)], "the new total is the saved one");
    }

    #[test]
    fn an_unreachable_network_holds_like_a_rate_limit() {
        let mut fetch = |_: &str| Err(format!("{} GitHub (offline)", crate::http::UNREACHABLE));
        assert_eq!(total("o/a", &mut fetch), Outcome::Hold);
    }

    #[test]
    fn a_second_pass_does_not_start_while_one_runs() {
        let flag = std::sync::atomic::AtomicBool::new(false);
        let first = Pass::start(&flag);
        assert!(first.is_some());
        assert!(Pass::start(&flag).is_none());
        assert!(Pass::start(&flag).is_none(), "a refused pass doesn't free the running one");
        drop(first);
        assert!(Pass::start(&flag).is_some());
    }
}
