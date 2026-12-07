//! What a listing says about itself beyond its card: who stands behind it, its longer text, its
//! tags and its publisher's links.
//!
//! All of it is text a publisher wrote, so each reader here bounds what it hands the page: a
//! description and a tag have a longest length, and a link is offered only when it is a plain
//! `https` address the browser can be given ([`crate::release::safe_web_link`]). The launcher
//! never fetches a publisher's link.
use serde::Deserialize;

use super::{CatalogPage, Listing, ListingDetails};

/// The most characters of a description the page shows.
const MAX_DESCRIPTION: usize = 2000;
/// The most tags the page shows, and the longest one it shows.
const MAX_TAGS: usize = 8;
const MAX_TAG: usize = 32;

/// Who stands behind a listing, as craft.ing marks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    /// ArtCraft's own.
    Official,
    /// A publisher craft.ing checked and vouches for.
    VettedPartner,
    Community,
}

/// One of the publisher's links, by what it leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Website,
    Source,
    Licence,
    Wiki,
}

/// One page of craft.ing's full catalog (`/api/v1/catalog`): only what [`CatalogPage::fill_details`]
/// reads of it.
#[derive(Deserialize)]
struct FullPage {
    items: Vec<ListingDetails>,
    next_offset: Option<u32>,
}

impl CatalogPage {
    /// Whether a listing still lacks something the full catalog could give it: its longer text,
    /// whether its publisher is vetted, its tags or a publisher's link. Each is judged apart, so a
    /// listing that has its text and no tags is still filled.
    // shortcut: a listing that truly has no tag or no link reads as lacking them, so the full
    // catalog is read for it each time. Upgrade when the launcher endpoint sends these fields, so
    // that an empty list can be told from a missing one.
    pub fn wants_details(&self) -> bool {
        self.items.iter().any(|listing| listing.details.public_id.is_some() && !listing.details.filled())
    }

    /// Gives each listing the metadata one page of the full catalog holds for it, matched by
    /// `public_id`. It adds no listing, and it keeps what a listing already says. Returns the
    /// offset of the full catalog's next page; a page that cannot be read changes nothing.
    pub fn fill_details(&mut self, full: &[u8]) -> Option<u32> {
        let full: FullPage = serde_json::from_slice(full).ok()?;
        for more in full.items {
            let Some(id) = more.public_id.as_deref() else { continue };
            if let Some(listing) = self.items.iter_mut().find(|listing| listing.details.public_id.as_deref() == Some(id)) {
                listing.details.fill(more);
            }
        }
        full.next_offset
    }
}

impl ListingDetails {
    /// Whether the listing has every kind of metadata the full catalog adds.
    fn filled(&self) -> bool {
        let link = [&self.project_url, &self.source_url, &self.license_url, &self.wiki_url].into_iter().any(Option::is_some);
        self.description.is_some() && self.vetted_partner.is_some() && !self.tags.is_empty() && link
    }

    /// Takes from `more` only what this listing does not say. A value the listing gives, such as
    /// a publisher marked as not vetted, is kept.
    fn fill(&mut self, more: Self) {
        fn or<T>(mine: &mut Option<T>, theirs: Option<T>) {
            if mine.is_none() {
                *mine = theirs;
            }
        }
        or(&mut self.vetted_partner, more.vetted_partner);
        or(&mut self.verification_status, more.verification_status);
        or(&mut self.description, more.description);
        or(&mut self.published_at, more.published_at);
        or(&mut self.project_url, more.project_url);
        or(&mut self.source_url, more.source_url);
        or(&mut self.license_url, more.license_url);
        or(&mut self.wiki_url, more.wiki_url);
        or(&mut self.source_verified_at, more.source_verified_at);
        or(&mut self.source_browser, more.source_browser);
        if self.tags.is_empty() {
            self.tags = more.tags;
        }
        if self.acquisition_links.is_empty() {
            self.acquisition_links = more.acquisition_links;
        }
        if self.community_links.is_empty() {
            self.community_links = more.community_links;
        }
    }
}

impl Listing {
    pub fn trust(&self) -> Trust {
        match (self.details.official, self.details.vetted_partner) {
            (true, _) => Trust::Official,
            (false, Some(true)) => Trust::VettedPartner,
            (false, _) => Trust::Community,
        }
    }

    /// The longer text under the summary, or `None` when there is none or it only repeats the
    /// summary. Cut at a character boundary when it is longer than the page shows.
    pub fn description(&self) -> Option<&str> {
        let text = self.details.description.as_deref()?.trim();
        let end = text.char_indices().nth(MAX_DESCRIPTION).map_or(text.len(), |(at, _)| at);
        text.get(..end).filter(|text| !text.is_empty() && *text != self.summary.trim())
    }

    /// The tags the page shows: the first few that are short, printable words.
    pub fn tags(&self) -> impl Iterator<Item = &str> {
        let shown = |tag: &&str| !tag.is_empty() && tag.chars().count() <= MAX_TAG && !tag.chars().any(char::is_control);
        self.details.tags.iter().map(|tag| tag.trim()).filter(shown).take(MAX_TAGS)
    }

    /// When the project was listed, in seconds since 1970.
    pub fn published_at(&self) -> Option<i64> {
        crate::time::parse_rfc3339(self.details.published_at.as_deref()?)
    }

    /// The publisher's links the launcher offers, in the order the page shows them. A link that
    /// is not a plain `https` address is left out.
    pub fn links(&self) -> Vec<(Link, &str)> {
        let details = &self.details;
        [
            (Link::Website, &details.project_url),
            (Link::Source, &details.source_url),
            (Link::Licence, &details.license_url),
            (Link::Wiki, &details.wiki_url),
        ]
        .into_iter()
        .filter_map(|(kind, url)| Some((kind, url.as_deref()?)))
        .filter(|(_, url)| crate::release::safe_web_link(url))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A listing as the launcher endpoint sends it today: no metadata beyond the card's.
    fn bare(id: &str) -> String {
        format!(
            r#"{{"name":"{id}","summary":"Short","namespace":{{"handle":"studio","display_name":""}},"path_slug":"{id}","public_id":"{id}","icon_url":"/craft-apps/{id}.webp"}}"#
        )
    }

    fn page(listings: &[String]) -> CatalogPage {
        serde_json::from_str(&format!(r#"{{"items":[{}],"next_offset":null,"total":{}}}"#, listings.join(","), listings.len())).unwrap()
    }

    /// One item of the full catalog, with the fields craft.ing sends on 07/12/2026.
    const FULL: &str = r#"{"items":[{"id":"a","slug":"a","path_slug":"a","name":"A","kind":"app","category":"design","summary":"Short",
        "description":"Longer text.","project_url":"https://example.org/a","community_links":{"discord":"https://discord.gg/a","reddit":null},
        "acquisition_links":{"windows":"https://example.org/a/releases"},"source_url":"https://github.com/studio/a",
        "source_verified_at":"2026-12-03T17:22:34.707629+00:00","license_url":"https://github.com/studio/a/blob/main/LICENSE",
        "wiki_url":null,"version":"v1","artwork_key":null,"platforms":["windows"],"tags":["rust","drawing"],"compatibility":[],
        "official":false,"vetted_partner":true,"verification_status":"unverified","review_count":0,
        "published_at":"2026-12-03T17:22:34.707629+00:00","icon_url":null,"rating_average":null,
        "publisher":{"handle":"studio","display_name":"Studio"},"namespace":{"kind":"organization","handle":"studio","display_name":"Studio"},
        "public_id":"a","source_browser":"github",
        "screenshots":[{"id":"g","alt":"A","url":"/api/v1/project-images/image_1","kind":"image","label":"L"}]},
        {"public_id":"not listed","description":"Elsewhere","vetted_partner":false}],"next_offset":60,"total":74}"#;

    #[test]
    fn the_full_catalog_fills_a_listing_without_adding_or_replacing() {
        let mut page = page(&[bare("a"), bare("b")]);
        assert!(page.wants_details());
        assert_eq!(page.fill_details(b"not JSON"), None);
        assert_eq!(page.items[0].description(), None, "an unreadable page changes nothing");
        assert_eq!(page.fill_details(FULL.as_bytes()), Some(60));
        assert_eq!(page.items.len(), 2, "a project the launcher endpoint leaves out is not added");
        let a = &page.items[0];
        assert_eq!((a.trust(), a.description()), (Trust::VettedPartner, Some("Longer text.")));
        assert_eq!(a.tags().collect::<Vec<_>>(), ["rust", "drawing"]);
        assert!(a.published_at().is_some());
        assert_eq!(a.details.acquisition_links.len() + a.details.community_links.len(), 3, "a place with no address still parses");
        assert_eq!(a.thumbnail_url().as_deref(), Some("https://craft.ing/craft-apps/a.webp"), "the listing keeps its own icon");
        assert_eq!(page.items[1].trust(), Trust::Community);
        // What the launcher saves is read back the same.
        let saved: CatalogPage = serde_json::from_str(&serde_json::to_string(&page).unwrap()).unwrap();
        assert_eq!(saved.items[0].links(), page.items[0].links());
        assert_eq!(saved.items[0].links().len(), 3);
    }

    /// Each kind of metadata is filled apart from the others, and what the launcher endpoint says
    /// is kept, also when it says a publisher is not vetted.
    #[test]
    fn the_full_catalog_fills_only_what_a_listing_leaves_out() {
        // The bare listing with more fields before its closing brace.
        let listing = |more: &str| format!("{},{more}}}", bare("a").trim_end_matches('}'));
        // Its text is there; its tags, links and trust are not.
        let mut some = page(&[listing(r#""description":"Mine""#)]);
        assert!(some.wants_details(), "a description alone is not all of the metadata");
        some.fill_details(FULL.as_bytes());
        let a = &some.items[0];
        assert_eq!((a.description(), a.trust()), (Some("Mine"), Trust::VettedPartner));
        assert_eq!((a.tags().count(), a.links().len()), (2, 3));
        assert!(!some.wants_details(), "nothing is left to ask for");

        // The launcher says the publisher is not vetted: the full catalog does not overrule it.
        let mut unvetted = page(&[listing(r#""vetted_partner":false"#)]);
        unvetted.fill_details(FULL.as_bytes());
        assert_eq!(unvetted.items[0].trust(), Trust::Community);
        assert_eq!(unvetted.items[0].description(), Some("Longer text."), "the rest is still filled");

        // A listing that says everything is not asked about.
        let whole = page(&[listing(r#""description":"Mine","vetted_partner":false,"tags":["x"],"source_url":"https://example.org/a""#)]);
        assert!(!whole.wants_details());
    }

    #[test]
    fn only_a_plain_https_address_is_offered_as_a_link() {
        let mut page = page(&[bare("a")]);
        let listing = &mut page.items[0];
        listing.details.project_url = Some("https://example.org/a".into());
        listing.details.source_url = Some("http://example.org/a".into());
        listing.details.license_url = Some("javascript:alert(1)".into());
        listing.details.wiki_url = Some("https://craft.ing@example.org/a".into());
        assert_eq!(listing.links(), [(Link::Website, "https://example.org/a")]);
        listing.details.project_url = Some("https://example.org/a|calc".into());
        assert!(listing.links().is_empty());
    }

    #[test]
    fn publisher_text_is_bounded_before_the_page_shows_it() {
        let mut page = page(&[bare("a")]);
        let listing = &mut page.items[0];
        listing.details.description = Some(" Short ".into());
        assert_eq!(listing.description(), None, "a description that repeats the summary");
        listing.details.description = Some("é".repeat(MAX_DESCRIPTION + 5));
        assert_eq!(listing.description().map(|text| text.chars().count()), Some(MAX_DESCRIPTION));
        listing.details.tags = (0..20).map(|n| format!("tag{n}")).chain([String::new(), "x".repeat(MAX_TAG + 1), "a\u{7}b".into()]).collect();
        listing.details.tags.rotate_right(3);
        let tags: Vec<_> = listing.tags().collect();
        assert_eq!(tags.len(), MAX_TAGS);
        assert!(tags.iter().all(|tag| tag.starts_with("tag")));
    }
}
