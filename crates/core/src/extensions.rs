//! Public craft.ing discovery metadata. The only thing fetched for a listing is a picture that
//! craft.ing serves itself. A listing leads to its craft.ing project page and to the web links
//! its publisher gave ([`Listing::links`]), which only ever open in the browser.
use serde::{Deserialize, Serialize};

mod meta;
pub use meta::{Link, Trust};

pub const MARKETPLACE: &str = "https://craft.ing";
pub type CatalogReply = std::sync::mpsc::Receiver<Result<CatalogPage, String>>;
pub type PackageReply = std::sync::mpsc::Receiver<Result<Option<PackageOffer>, String>>;

/// The native backend checks the confirmed digest against a fresh signed offer before acting.
pub enum PackageAction {
    Inspect,
    Install { sha256: String },
    SetEnabled { sha256: String, app: String, enabled: bool },
}

/// Display data returned by the native backend after checking the signed catalogue.
pub struct PackageOffer {
    pub name: String,
    pub extension_id: String,
    pub version: String,
    pub kind: String,
    pub sha256: String,
    pub size: u64,
    pub installed: bool,
    pub apps: Vec<PackageApp>,
}

pub struct PackageApp {
    pub id: String,
    pub enabled: bool,
}

#[derive(Deserialize, Serialize)]
pub struct CatalogPage {
    pub items: Vec<Listing>,
    pub next_offset: Option<u32>,
    pub total: Option<usize>,
}

#[derive(Deserialize, Serialize)]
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

#[derive(Default, Deserialize, Serialize)]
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
#[derive(Default, Deserialize, Serialize)]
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

#[derive(Deserialize)]
struct FeaturedProject {
    public_id: String,
}

impl CatalogPage {
    /// Marks the listings craft.ing features and gives each the cover its featured list names,
    /// when that is one the launcher may fetch; otherwise the listing keeps the cover it has.
    /// Applying the list again changes nothing more, so it can be applied each time listings are
    /// added.
    pub fn apply_featured(&mut self, featured: &Featured) {
        for entry in &featured.items {
            if let Some(listing) =
                self.items.iter_mut().find(|listing| listing.details.public_id.as_deref() == Some(entry.project.public_id.as_str()))
            {
                listing.details.featured = true;
                if entry.thumbnail_url.as_deref().is_some_and(|named| hosted_picture(named, true).is_some()) {
                    listing.details.cover_url.clone_from(&entry.thumbnail_url);
                }
            }
        }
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

#[derive(Deserialize, Serialize)]
pub struct Publisher {
    pub handle: String,
    pub display_name: String,
}

#[derive(Deserialize, Serialize)]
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
    /// Only a PNG, JPEG or WebP that craft.ing serves itself is fetched: a path on craft.ing, or a
    /// full craft.ing address. A picture on any other host is not fetched, because a listing must
    /// not be able to point the launcher at a server of its publisher's choosing.
    pub fn thumbnail_url(&self) -> Option<String> {
        hosted_picture(self.details.icon_url.as_deref()?, false)
    }

    /// Where the launcher fetches this listing's cover (the wide picture on craft.ing's cards), by
    /// the same rule as [`Listing::thumbnail_url`]. A cover may also be one of craft.ing's own
    /// project images, which have no file ending.
    pub fn cover_url(&self) -> Option<String> {
        hosted_picture(self.details.cover_url.as_deref()?, true)
    }
}

/// The craft.ing address of the picture a catalog names, or `None` when it is not a plain path on
/// craft.ing to a PNG, JPEG or WebP (or, with `project_image`, to one of craft.ing's project images).
fn hosted_picture(named: &str, project_image: bool) -> Option<String> {
    let path = named.strip_prefix(MARKETPLACE).unwrap_or(named);
    let plain = path.len() <= 256
        && path.starts_with('/')
        && !path.contains("//")
        && !path.contains("..")
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'));
    let kind = path.rsplit_once('.').map(|(_, kind)| kind.to_ascii_lowercase());
    let picture = matches!(kind.as_deref(), Some("png" | "jpg" | "jpeg" | "webp"))
        || (project_image && path.strip_prefix("/api/v1/project-images/").is_some_and(|id| !id.is_empty() && !id.contains(['/', '.'])));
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
        page.items[0].details.icon_url = Some("/api/v1/project-images/image_1".into());
        assert_eq!(page.items[0].thumbnail_url(), None, "only a cover may be a project image");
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
