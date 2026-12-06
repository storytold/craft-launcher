//! Public craft.ing discovery metadata. Listings can only lead to project pages.
use serde::{Deserialize, Serialize};

pub const MARKETPLACE: &str = "https://craft.ing";
pub type CatalogReply = std::sync::mpsc::Receiver<Result<CatalogPage, String>>;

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
    pub official: bool,
    pub featured: bool,
    pub size_label: Option<String>,
    pub downloads_label: Option<String>,
    pub version: Option<String>,
    pub rating_average: Option<f32>,
    pub review_count: u32,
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
}
