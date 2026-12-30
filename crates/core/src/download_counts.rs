//! Lifetime download totals: reading GitHub's release list and adding up every asset's
//! `download_count`. Pure, so the desktop backend and tests share it; the requests, the daily
//! cache and the GitHub budget live in `artcraft-launcher-native`'s `download_counts`.

use serde::Deserialize;

/// Releases asked for per page.
pub const PAGE: usize = 100;
/// The most pages read for one repo. Ten pages is a thousand releases, well past any Craft app;
/// a bound keeps a runaway repo from spending the hour's budget on one total.
pub const MAX_PAGES: usize = 10;
/// How long a saved total stands before GitHub is asked again (Unix seconds).
pub const FRESH_FOR: i64 = 24 * 60 * 60;

#[derive(Deserialize)]
struct ReleaseRow {
    #[serde(default)]
    assets: Vec<AssetRow>,
}

#[derive(Deserialize)]
struct AssetRow {
    #[serde(default)]
    download_count: u64,
}

/// What one page of a release list came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    /// The sum of its assets' download counts.
    pub total: u64,
    /// How many releases it listed. None on the first page means the repo has no release, which
    /// is not the same as releases nobody has downloaded.
    pub releases: usize,
}

impl Page {
    /// Whether the page was full, so another may follow.
    pub fn full(&self) -> bool {
        self.releases >= PAGE
    }
}

/// One page of `GET /repos/{repo}/releases`.
pub fn page_total(text: &str) -> Result<Page, String> {
    let rows: Vec<ReleaseRow> = serde_json::from_str(text).map_err(|e| format!("unreadable answer from GitHub ({e})"))?;
    let total = rows.iter().flat_map(|r| &r.assets).fold(0u64, |sum, a| sum.saturating_add(a.download_count));
    Ok(Page { total, releases: rows.len() })
}

/// The URL of page `page` (from 1) of `repo`'s release list.
pub fn page_url(repo: &str, page: usize) -> String {
    let base = format!("https://api.github.com/repos/{repo}/releases?per_page={PAGE}");
    if page <= 1 { base } else { format!("{base}&page={page}") }
}

/// Whether a total saved at `fetched_at` should be asked for again at `now`. A clock set back
/// (a save from the future) also asks again rather than trusting the save for ever.
pub fn stale(fetched_at: i64, now: i64) -> bool {
    now < fetched_at || now - fetched_at >= FRESH_FOR
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(rows: usize, per_asset: u64) -> String {
        let row = format!(r#"{{"tag_name":"v1","assets":[{{"download_count":{per_asset}}},{{"download_count":{per_asset}}}]}}"#);
        format!("[{}]", vec![row; rows].join(","))
    }

    #[test]
    fn a_page_adds_every_asset_of_every_release() {
        let short = page_total(&page(3, 5)).unwrap();
        assert_eq!((short.total, short.releases), (30, 3));
        assert!(!short.full(), "a short page is the last");
        assert!(page_total(&page(PAGE, 1)).unwrap().full(), "a full page may have another after it");
        assert_eq!(page_total("[]").unwrap().releases, 0, "an empty list is a page with no release");
    }

    #[test]
    fn releases_without_assets_or_counts_add_nothing_and_never_overflow() {
        let total = page_total(r#"[{"tag_name":"v1"},{"assets":[{}]},{"assets":[{"download_count":7}]}]"#).unwrap().total;
        assert_eq!(total, 7);
        let max = format!(r#"[{{"assets":[{{"download_count":{m}}},{{"download_count":{m}}}]}}]"#, m = u64::MAX);
        assert_eq!(page_total(&max).unwrap().total, u64::MAX);
    }

    #[test]
    fn an_answer_that_is_not_a_release_list_is_an_error() {
        assert!(page_total(r#"{"message":"Not Found"}"#).is_err());
        assert!(page_total("<html>").is_err());
    }

    #[test]
    fn a_saved_total_is_asked_again_after_a_day_or_when_the_clock_went_back() {
        assert!(!stale(1_000, 1_000 + FRESH_FOR - 1));
        assert!(stale(1_000, 1_000 + FRESH_FOR));
        assert!(stale(1_000, 999));
    }
}
