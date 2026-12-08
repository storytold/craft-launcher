//! What a listing says about itself beyond its card: who stands behind it, its longer text, its
//! tags and its publisher's links.
//!
//! All of it is text a publisher wrote, so each reader here bounds what it hands the page: a
//! description and a tag have a longest length, and a link is offered only when it is a plain
//! `https` address the browser can be given ([`crate::release::safe_web_link`]). The launcher
//! never fetches a publisher's link.
use super::Listing;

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
    /// A publisher craft.ing checked and vouches for. It comes before `Community`: a partner is
    /// never shown as a community publisher.
    Partner,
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

impl Listing {
    pub fn trust(&self) -> Trust {
        match (self.details.official, self.details.vetted_partner) {
            (true, _) => Trust::Official,
            (false, Some(true)) => Trust::Partner,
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
    use crate::extensions::CatalogPage;

    /// A listing with no metadata beyond the card's.
    fn bare(id: &str) -> String {
        format!(
            r#"{{"name":"{id}","summary":"Short","namespace":{{"handle":"studio","display_name":""}},"path_slug":"{id}","public_id":"{id}","icon_url":"/craft-apps/{id}.webp"}}"#
        )
    }

    fn page(listings: &[String]) -> CatalogPage {
        serde_json::from_str(&format!(r#"{{"items":[{}],"next_offset":null,"total":{}}}"#, listings.join(","), listings.len())).unwrap()
    }

    /// One listing as the launcher endpoint sends it, with the fields craft.ing sends on 07/12/2026.
    const WHOLE: &str = r#"{"id":"a","slug":"a","path_slug":"a","name":"A","kind":"app","category":"design","summary":"Short",
        "description":"Longer text.","project_url":"https://example.org/a","community_links":{"discord":"https://discord.gg/a","reddit":null},
        "acquisition_links":{"windows":"https://example.org/a/releases"},"source_url":"https://github.com/studio/a",
        "source_verified_at":"2026-12-03T17:22:34.707629+00:00","license_url":"https://github.com/studio/a/blob/main/LICENSE",
        "wiki_url":null,"version":"v1","artwork_key":null,"platforms":["windows"],"tags":["rust","drawing"],"compatibility":[],
        "official":false,"vetted_partner":true,"verification_status":"unverified","review_count":0,
        "published_at":"2026-12-03T17:22:34.707629+00:00","icon_url":"/craft-apps/a.webp","rating_average":null,
        "publisher":{"handle":"studio","display_name":"Studio"},"namespace":{"kind":"organization","handle":"studio","display_name":"Studio"},
        "public_id":"a","source_browser":"github",
        "screenshots":[{"id":"g","alt":"A","url":"/api/v1/project-images/image_1","kind":"image","label":"L"}]}"#;

    #[test]
    fn a_listings_metadata_is_read_from_the_listing_itself_and_one_without_any_is_whole() {
        let page = page(&[WHOLE.to_owned(), bare("b")]);
        let a = &page.items[0];
        assert_eq!((a.trust(), a.description()), (Trust::Partner, Some("Longer text.")));
        assert_eq!(a.tags().collect::<Vec<_>>(), ["rust", "drawing"]);
        assert!(a.published_at().is_some());
        assert_eq!(a.details.acquisition_links.len() + a.details.community_links.len(), 3, "a place with no address still parses");
        let b = &page.items[1];
        assert_eq!((b.trust(), b.description(), b.tags().count(), b.links().len()), (Trust::Community, None, 0, 0));
        // What the launcher saves is read back the same.
        let saved: CatalogPage = serde_json::from_str(&serde_json::to_string(&page).unwrap()).unwrap();
        assert_eq!(saved.items[0].links(), page.items[0].links());
        assert_eq!(saved.items[0].links().len(), 3);
    }

    /// ArtCraft's own comes first, then a partner; only a publisher that is neither is community.
    #[test]
    fn a_partner_is_never_a_community_publisher() {
        let mut page = page(&[bare("a")]);
        let listing = &mut page.items[0];
        listing.details.vetted_partner = Some(true);
        assert_eq!(listing.trust(), Trust::Partner);
        listing.details.official = true;
        assert_eq!(listing.trust(), Trust::Official);
        listing.details = Default::default();
        assert_eq!(listing.trust(), Trust::Community);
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
