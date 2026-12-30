//! Public craft.ing discovery metadata. The only thing fetched for a listing is a picture that
//! craft.ing serves itself. A listing leads to its craft.ing project page and to the web links
//! its publisher gave ([`Listing::links`]), which only ever open in the browser.
use serde::{Deserialize, Serialize};

mod meta;
pub use meta::{Link, Trust};

pub const MARKETPLACE: &str = "https://craft.ing";
pub type CatalogReply = std::sync::mpsc::Receiver<Result<CatalogPage, String>>;

#[derive(Deserialize, Serialize)]
pub struct CatalogPage {
    pub items: Vec<Listing>,
    pub next_offset: Option<u32>,
    pub total: Option<usize>,
    /// The featured listings that are not in `items`, as the featured list describes them
    /// ([`CatalogPage::apply_featured`]). The launcher loads only the start of the catalog, and a
    /// featured project can stand anywhere in it. They are kept apart so that `items` stays what
    /// the catalog sent: its count and its offsets are what paging goes by.
    #[serde(default)]
    pub apart: Vec<Listing>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Listing {
    #[serde(flatten)]
    pub details: ListingDetails,
    pub name: String,
    pub summary: String,
    pub namespace: Publisher,
    pub path_slug: String,
    #[serde(default)]
    pub compatibility: Vec<Compatibility>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ListingDetails {
    pub kind: String,
    pub category: Option<String>,
    /// Where the project runs, as craft.ing names each platform ("macos", "web").
    pub platforms: Vec<String>,
    pub official: bool,
    pub featured: bool,
    pub size_label: Option<String>,
    pub downloads_label: Option<String>,
    pub version: Option<String>,
    pub rating_average: Option<f32>,
    pub review_count: u32,
    /// The listing's picture as craft.ing names it; only [`Listing::thumbnail_url`] turns it into
    /// an address the launcher fetches.
    pub icon_url: Option<String>,
    /// craft.ing's id for the project, which its featured list names.
    pub public_id: Option<String>,
    /// The listing's cover (the wide picture on craft.ing's cards), under the name craft.ing gives
    /// it, `thumbnail_url`. Its featured list names one ([`CatalogPage::apply_featured`]); the
    /// catalog is read for one too, so a cover shows when the catalog names it. Only
    /// [`Listing::cover_url`] turns it into an address the launcher fetches.
    #[serde(alias = "thumbnail_url")]
    pub cover_url: Option<String>,
    /// craft.ing checked this publisher and vouches for it, though it is not ArtCraft's own.
    pub vetted_partner: Option<bool>,
    /// How far craft.ing has checked the project ("unverified", ...), as craft.ing words it.
    pub verification_status: Option<String>,
    /// The longer text under the summary; read through [`Listing::description`].
    pub description: Option<String>,
    /// The publisher's own words for the project; read through [`Listing::tags`].
    pub tags: Vec<String>,
    /// When the project was listed, as RFC 3339; read through [`Listing::published_at`].
    pub published_at: Option<String>,
    /// The publisher's links. Publishers choose these addresses, so only [`Listing::links`]
    /// turns one into a link the launcher offers, and the launcher never fetches one.
    pub project_url: Option<String>,
    pub source_url: Option<String>,
    pub license_url: Option<String>,
    pub wiki_url: Option<String>,
    /// When craft.ing last confirmed the source link, as RFC 3339, and the forge it is on.
    pub source_verified_at: Option<String>,
    pub source_browser: Option<String>,
    /// Where to get the project, by platform ("windows", "web"), and its community places by
    /// name ("discord"); craft.ing sends a name with no address for a place the project lacks.
    /// Kept as craft.ing sends them; nothing in the launcher offers them yet.
    pub acquisition_links: std::collections::BTreeMap<String, Option<String>>,
    pub community_links: std::collections::BTreeMap<String, Option<String>>,
    /// The project's gallery, as craft.ing sends it. Kept; nothing in the launcher shows it yet.
    pub screenshots: Vec<Screenshot>,
}

/// One picture of a project's gallery on craft.ing.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Screenshot {
    pub url: Option<String>,
    pub alt: Option<String>,
    pub label: Option<String>,
    pub kind: Option<String>,
}

/// craft.ing's featured list (`/api/v1/featured`): only what the launcher reads of it.
#[derive(Deserialize)]
pub struct Featured {
    items: Vec<FeaturedItem>,
}

/// The featured list, sent once it has been fetched and read. It is asked for apart from the
/// catalog, so a page of listings never waits for it. A list that cannot be had sends nothing.
pub type FeaturedReply = std::sync::mpsc::Receiver<Featured>;

impl Featured {
    /// The list in `bytes`, or `None` when they cannot be read as one.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }
}

#[derive(Deserialize)]
struct FeaturedItem {
    thumbnail_url: Option<String>,
    project: FeaturedProject,
}

/// The project an entry features. craft.ing describes it as its catalog would; an entry that does
/// not read as a listing still names one, so it never costs the rest of the list.
#[derive(Deserialize)]
#[serde(untagged)]
enum FeaturedProject {
    Listing(Box<Listing>),
    Named { public_id: String },
}

impl FeaturedProject {
    fn public_id(&self) -> Option<&str> {
        match self {
            Self::Listing(listing) => listing.details.public_id.as_deref(),
            Self::Named { public_id } => Some(public_id),
        }
    }
}

impl CatalogPage {
    /// Marks the listings craft.ing features and gives each the cover its featured list names,
    /// when that is one the launcher may fetch; otherwise the listing keeps the cover it has.
    /// A featured project that is not in `items` goes in `apart`, and leaves it once `items` has
    /// it. Applying the list again changes nothing more, so it can be applied each time listings
    /// are added.
    pub fn apply_featured(&mut self, featured: &Featured) {
        self.apart.clear();
        for entry in &featured.items {
            let Some(id) = entry.project.public_id() else { continue };
            let described = match &entry.project {
                FeaturedProject::Listing(listing) => Some(listing.as_ref()),
                FeaturedProject::Named { .. } => None,
            };
            // The same project by craft.ing's id, or by its publisher and name in the address: the
            // details dialog finds a listing by those two, so two listings must never share them.
            let named = |held: &Listing| {
                held.details.public_id.as_deref() == Some(id)
                    || described.is_some_and(|listing| listing.path_slug == held.path_slug && listing.namespace.handle == held.namespace.handle)
            };
            let listing = if let Some(held) = self.items.iter_mut().find(|listing| named(listing)) {
                held
            } else if let Some(at) = self.apart.iter().position(named) {
                // Featured twice: the one listing held apart takes this entry's cover too.
                let Some(held) = self.apart.get_mut(at) else { continue };
                held
            } else if let Some(listing) = described {
                self.apart.push(listing.clone());
                let Some(added) = self.apart.last_mut() else { continue };
                added
            } else {
                continue;
            };
            listing.details.featured = true;
            if entry.thumbnail_url.as_deref().is_some_and(|named| hosted_picture(named).is_some()) {
                listing.details.cover_url.clone_from(&entry.thumbnail_url);
            }
        }
    }

    /// Every listing held: the catalog's own, then the featured ones it has not reached.
    pub fn listings(&self) -> impl Iterator<Item = &Listing> {
        self.items.iter().chain(&self.apart)
    }
}

/// The most bytes a listing's picture may be. craft.ing's icons are about 10 kB; its covers run
/// from 60 kB to 900 kB, so the limit is the details pictures' 2 MiB.
pub const MAX_THUMBNAIL_BYTES: usize = crate::details::MAX_SCREENSHOT_BYTES;
/// The widest and tallest a thumbnail may say it is, so a small file cannot ask the image loader
/// for an enormous buffer.
pub const MAX_THUMBNAIL_SIDE: u32 = 2048;
/// Thumbnails as they arrive: the address asked for, then the picture or why there is none.
pub type ThumbnailReply = std::sync::mpsc::Receiver<(String, Result<Vec<u8>, String>)>;

pub use crate::picture::picture_size;

/// Whether `bytes` is a picture the launcher shows as a thumbnail: a whole PNG, JPEG or WebP within
/// the byte and pixel limits ([`picture_size`] says what whole means). Checked before a picture is
/// saved and again before it is handed to the image loader. It does not decode: a picture that
/// passes and still does not decode is drawn as the listing's icon.
pub fn thumbnail_ok(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_THUMBNAIL_BYTES
        && picture_size(bytes).is_some_and(|(width, height)| (1..=MAX_THUMBNAIL_SIDE).contains(&width) && (1..=MAX_THUMBNAIL_SIDE).contains(&height))
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Publisher {
    pub handle: String,
    pub display_name: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Compatibility {
    pub host: String,
}

impl Listing {
    pub fn project_page(&self) -> Option<String> {
        let valid = |s: &str| !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        (valid(&self.namespace.handle) && valid(&self.path_slug)).then(|| format!("{MARKETPLACE}/{}/{}", self.namespace.handle, self.path_slug))
    }

    /// Where the launcher fetches this listing's thumbnail (its square icon), or `None` when it
    /// shows no picture.
    ///
    /// Only a PNG, JPEG or WebP, or one of craft.ing's project images, that craft.ing serves itself
    /// is fetched: a path on craft.ing, or a full craft.ing address. A picture on any other host is
    /// not fetched, because a listing must not be able to point the launcher at a server of its
    /// publisher's choosing.
    pub fn thumbnail_url(&self) -> Option<String> {
        hosted_picture(self.details.icon_url.as_deref()?)
    }

    /// Where the launcher fetches this listing's cover (the wide picture on craft.ing's cards), by
    /// the same rule as [`Listing::thumbnail_url`].
    pub fn cover_url(&self) -> Option<String> {
        hosted_picture(self.details.cover_url.as_deref()?)
    }
}

/// The craft.ing address of the picture a catalog names, or `None` when it is not a plain path on
/// craft.ing to a PNG, JPEG or WebP, or to one of craft.ing's project images (which have no file ending).
fn hosted_picture(named: &str) -> Option<String> {
    let path = named.strip_prefix(MARKETPLACE).unwrap_or(named);
    let plain = path.len() <= 256
        && path.starts_with('/')
        && !path.contains("//")
        && !path.contains("..")
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'));
    let kind = path.rsplit_once('.').map(|(_, kind)| kind.to_ascii_lowercase());
    let picture = matches!(kind.as_deref(), Some("png" | "jpg" | "jpeg" | "webp"))
        || path.strip_prefix("/api/v1/project-images/").is_some_and(|id| !id.is_empty() && !id.contains(['/', '.']));
    (plain && picture).then(|| format!("{MARKETPLACE}{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_links_stay_inside_the_publisher_namespace() {
        let mut listing = Listing {
            details: Default::default(),
            name: String::new(),
            summary: String::new(),
            compatibility: Vec::new(),
            namespace: Publisher { handle: "studio".into(), display_name: String::new() },
            path_slug: "ink-brush".into(),
        };
        assert_eq!(listing.project_page().as_deref(), Some("https://craft.ing/studio/ink-brush"));
        for invalid in ["..", "%2f", "//example.org", "project?redirect=elsewhere", ""] {
            listing.path_slug = invalid.to_owned();
            assert_eq!(listing.project_page(), None);
        }
    }

    #[test]
    fn only_a_picture_on_craft_ing_is_a_thumbnail_address() {
        let mut listing: Listing =
            serde_json::from_str(r#"{"name":"a","summary":"","namespace":{"handle":"studio","display_name":""},"path_slug":"a"}"#).unwrap();
        assert_eq!(listing.thumbnail_url(), None, "no picture named");
        for (named, fetched) in [
            ("/craft-apps/photocraft.webp", Some("https://craft.ing/craft-apps/photocraft.webp")),
            ("https://craft.ing/craft-apps/a.PNG", Some("https://craft.ing/craft-apps/a.PNG")),
            ("https://notecraft.cloud/assets/icon-256.png", None),
            ("https://craft.ing.example.org/a.png", None),
            ("https://craft.ing@example.org/a.png", None),
            ("//example.org/a.png", None),
            ("/a/../b.png", None),
            ("/a.png?next=https://example.org", None),
            ("/craft-apps/artcraft.svg", None),
            ("/craft-apps/photocraft", None),
            ("/api/v1/project-images/image_1", Some("https://craft.ing/api/v1/project-images/image_1")),
            ("https://example.org/api/v1/project-images/image_1", None),
            ("/api/v1/project-images/", None),
            ("/api/v1/project-images/image_1/edit", None),
        ] {
            listing.details.icon_url = Some(named.to_owned());
            assert_eq!(listing.thumbnail_url().as_deref(), fetched, "{named}");
        }
    }

    #[test]
    fn a_catalog_that_names_a_cover_gives_the_listing_one() {
        let listing: Listing = serde_json::from_str(
            r#"{"name":"a","summary":"","namespace":{"handle":"studio","display_name":""},"path_slug":"a",
                "thumbnail_url":"/api/v1/project-images/image_1"}"#,
        )
        .unwrap();
        assert_eq!(listing.cover_url().as_deref(), Some("https://craft.ing/api/v1/project-images/image_1"));
        // What the launcher saves is read back the same.
        let saved: Listing = serde_json::from_str(&serde_json::to_string(&listing).unwrap()).unwrap();
        assert_eq!(saved.cover_url(), listing.cover_url());
    }

    #[test]
    fn featured_listings_get_their_cover_from_the_featured_list() {
        let listing = |id: &str, more: &str| {
            format!(
                r#"{{"name":"{id}","summary":"","namespace":{{"handle":"studio","display_name":""}},"path_slug":"{id}","public_id":"{id}"{more}}}"#
            )
        };
        let own = r#","thumbnail_url":"/api/v1/project-images/own""#;
        let listings = [listing("a", ""), listing("b", ""), listing("c", own), listing("d", own)];
        let mut page: CatalogPage = serde_json::from_str(&format!(r#"{{"items":[{}],"next_offset":null,"total":4}}"#, listings.join(","))).unwrap();
        assert!(Featured::parse(b"not JSON").is_none(), "an unreadable list is no list");
        let featured = Featured::parse(
            br#"{"items":[{"thumbnail_url":"/api/v1/project-images/image_1","project":{"public_id":"a"}},
                {"thumbnail_url":"https://example.org/cover.png","project":{"public_id":"b"}},
                {"thumbnail_url":null,"project":{"public_id":"c"}},
                {"thumbnail_url":"https://example.org/cover.png","project":{"public_id":"d"}},
                {"thumbnail_url":null,"project":{"public_id":"not listed"}}]}"#,
        )
        .unwrap();
        page.apply_featured(&featured);
        assert!(page.items[0].details.featured && page.items[1].details.featured);
        assert_eq!(page.items[0].cover_url().as_deref(), Some("https://craft.ing/api/v1/project-images/image_1"));
        assert_eq!(page.items[1].cover_url(), None, "a cover on another host is not fetched");
        for kept in &page.items[2..] {
            assert!(kept.details.featured);
            assert_eq!(kept.cover_url().as_deref(), Some("https://craft.ing/api/v1/project-images/own"), "a listing keeps its own cover");
        }
    }

    #[test]
    fn a_featured_project_the_catalog_has_not_reached_is_held_apart_until_it_has() {
        let listing = |id: &str| {
            format!(r#"{{"name":"{id}","summary":"","namespace":{{"handle":"studio","display_name":""}},"path_slug":"{id}","public_id":"{id}"}}"#)
        };
        let page = |ids: &[&str]| -> CatalogPage {
            let items: Vec<String> = ids.iter().map(|id| listing(id)).collect();
            serde_json::from_str(&format!(r#"{{"items":[{}],"next_offset":1,"total":9}}"#, items.join(","))).unwrap()
        };
        let ids = |listings: &[Listing]| -> Vec<String> { listings.iter().map(|listing| listing.path_slug.clone()).collect() };
        // "far" is featured twice, and "bare" has too little to show as a listing.
        let far = format!(r#"{{"thumbnail_url":"/far.png","project":{}}}"#, listing("far"));
        let featured =
            Featured::parse(format!(r#"{{"items":[{far},{{"thumbnail_url":null,"project":{{"public_id":"bare"}}}},{far}]}}"#).as_bytes()).unwrap();
        let mut held = page(&["near"]);
        held.apply_featured(&featured);
        held.apply_featured(&featured);
        assert_eq!(
            (ids(&held.items), ids(&held.apart)),
            (vec!["near".to_owned()], vec!["far".to_owned()]),
            "the catalog's own listings are untouched"
        );
        assert!(held.apart[0].details.featured && held.apart[0].cover_url().is_some());
        // What the launcher saves is read back with it.
        let mut saved: CatalogPage = serde_json::from_str(&serde_json::to_string(&held).unwrap()).unwrap();
        assert_eq!(ids(&saved.apart), ["far"]);
        saved.items.append(&mut page(&["far"]).items);
        saved.apply_featured(&featured);
        assert!(saved.apart.is_empty() && saved.items[1].details.featured, "once the catalog has it, it is held once");

        // Featured twice, the cover named only the second time: the one listing held apart has it.
        let bare = format!(r#"{{"thumbnail_url":null,"project":{}}}"#, listing("far"));
        let twice = Featured::parse(format!(r#"{{"items":[{bare},{far}]}}"#).as_bytes()).unwrap();
        let mut held = page(&["near"]);
        held.apply_featured(&twice);
        assert_eq!(ids(&held.apart), ["far"]);
        assert!(held.apart[0].cover_url().is_some(), "a later entry's cover is not lost");

        // The catalog's copy has no id, as an older catalog sends it: it is the same listing by
        // its publisher and its name in the address, so the featured one is not held beside it.
        let mut held: CatalogPage = serde_json::from_str(
            r#"{"items":[{"name":"far","summary":"","namespace":{"handle":"studio","display_name":""},"path_slug":"far"}],"total":1}"#,
        )
        .unwrap();
        held.apply_featured(&featured);
        assert!(held.apart.is_empty() && held.items[0].details.featured && held.items[0].cover_url().is_some());
    }

    #[test]
    fn a_thumbnail_is_a_small_whole_picture_of_a_known_kind() {
        // A PNG of `width` by 64 with (empty) image data, whole or cut short after its header.
        let png = |width: u32, whole: bool| {
            let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
            png.extend_from_slice(&width.to_be_bytes());
            png.extend_from_slice(&64u32.to_be_bytes());
            png.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
            if whole {
                png.extend_from_slice(b"\0\0\0\0IDAT\0\0\0\0\0\0\0\0IEND\0\0\0\0");
            }
            png
        };
        assert_eq!(picture_size(&png(128, true)), Some((128, 64)));
        assert!(thumbnail_ok(&png(128, true)) && thumbnail_ok(&png(MAX_THUMBNAIL_SIDE, true)));
        assert!(!thumbnail_ok(&png(128, false)), "a header with no picture after it");
        assert!(!thumbnail_ok(&png(MAX_THUMBNAIL_SIDE + 1, true)), "wider than the limit");
        let mut heavy = png(128, true);
        heavy.resize(MAX_THUMBNAIL_BYTES + 1, 0);
        assert!(!thumbnail_ok(&heavy), "more bytes than the limit");
        for not_a_picture in [&b"<!DOCTYPE html>"[..], b"RIFF\0\0\0\0WAVEfmt ", b"<svg xmlns='http://www.w3.org/2000/svg'/>", b""] {
            assert!(!thumbnail_ok(not_a_picture));
        }
    }
}
