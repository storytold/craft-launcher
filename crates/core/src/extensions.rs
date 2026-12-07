//! Public craft.ing discovery metadata and the native extension manager's responses.
use serde::{Deserialize, Serialize};

pub const MARKETPLACE: &str = "https://craft.ing";
pub type CatalogReply = std::sync::mpsc::Receiver<Result<CatalogPage, String>>;
pub type PackageReply = std::sync::mpsc::Receiver<Result<Option<PackageOffer>, String>>;

/// The native backend checks the confirmed digest against a fresh signed offer before acting.
pub enum PackageAction {
    Inspect,
    Install { sha256: String },
    SetEnabled { sha256: String, app: String, enabled: bool },
}

/// Display data returned by the native backend. Marketplace JSON cannot populate it.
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
    pub public_id: Option<String>,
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
