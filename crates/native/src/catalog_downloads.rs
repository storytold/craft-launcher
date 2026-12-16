//! Managed downloads from the signed app catalog. The Hub records an attempt and returns the
//! same GitHub asset already selected and authenticated by the signed app catalog.

use std::path::{Path, PathBuf};

use artcraft_launcher_core::CraftApp;
use artcraft_launcher_core::feed::{Feed, FeedAnswer};
use artcraft_launcher_core::release::{self, Asset, Release};
use sha2::{Digest, Sha256};

use crate::http::Http;

pub(crate) fn stable_release(feed: &Feed, app: &CraftApp, now: i64) -> Option<Release> {
    match feed.answer(app, now) {
        FeedAnswer::Fresh(Some(release)) if !release.prerelease => Some(release),
        _ => None,
    }
}

fn gateway(app: &CraftApp, release: &Release, asset: &Asset) -> Option<String> {
    if !release::valid_tag(&release.tag) || !release::valid_file_name(&asset.name) {
        return None;
    }
    let sha =
        asset.sha256.as_deref().filter(|digest| digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))?;
    Some(format!("https://craft.ing/api/v1/downloads/{}/{}/{}/{sha}", app.id, release.tag, asset.name))
}

pub(crate) struct Attempt {
    url: String,
    token: String,
    marker: PathBuf,
    active: bool,
    downloaded: bool,
}

impl Attempt {
    pub(crate) fn for_signed_release(paths: &crate::paths::Paths, app: &CraftApp, release: &Release, asset: &Asset) -> Option<Self> {
        let signed = crate::backend::load_signed_feed(paths)?;
        if !signed.contains_download(app, release, asset, crate::now()) {
            return None;
        }
        Self::new(app, release, asset, &crate::install::download_path(paths, asset))
    }

    fn new(app: &CraftApp, release: &Release, asset: &Asset, destination: &Path) -> Option<Self> {
        let url = gateway(app, release, asset)?;
        let marker = destination.with_file_name(format!("{:x}.download-attempt", Sha256::digest(url.as_bytes())));
        let now = crate::now();
        let nonce = std::fs::read_to_string(&marker).ok().filter(|saved| saved.len() < 64).and_then(|saved| {
            let mut fields = saved.split_whitespace();
            let started = fields.next()?.parse::<i64>().ok()?;
            let token = fields.next()?;
            let fresh = (0..23 * 60 * 60).contains(&now.saturating_sub(started));
            (fresh && token.len() == 32 && token.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then(|| token.to_string())
        });
        let token = if let Some(token) = nonce {
            token
        } else {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).ok()?;
            let token = format!("{:032x}", u128::from_be_bytes(bytes));
            let _ = crate::paths::write_atomic(&marker, format!("{now} {token}").as_bytes());
            token
        };
        Some(Self { url, token, marker, active: false, downloaded: false })
    }

    pub(crate) fn start(&mut self, http: &Http, signed_url: &str, cached: bool) -> Result<(), String> {
        self.active = http.catalog_download_attempt(&self.url, &self.token, signed_url, cached)?;
        self.downloaded = !cached;
        Ok(())
    }

    pub(crate) fn verified(&self, http: &Http) {
        if self.active && self.downloaded {
            http.catalog_download_stage(&self.url, &self.token, "verified");
        }
    }

    pub(crate) fn installed(&self, http: &Http) {
        if self.active {
            http.catalog_download_stage(&self.url, &self.token, "installed");
        }
        self.clear();
    }

    pub(crate) fn clear(&self) {
        let _ = std::fs::remove_file(&self.marker);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_identity_binds_the_app_release_and_exact_checksum() {
        let app = CraftApp::by_id("solidcraft").unwrap();
        let tag = "v0.66.0";
        let name = "solidcraft-0.66.0-linux-aarch64.AppImage";
        let sha = "a".repeat(64);
        let url = format!("https://github.com/{}/releases/download/{tag}/{name}", app.repo);
        let feed = Feed::parse_catalog_toml(&format!(
            r#"generated_at = "2026-12-15T00:00:00Z"
[[apps]]
id = "{}"
repo = "{}"
[apps.releases.stable]
tag = "{tag}"
prerelease = false
[[apps.releases.stable.assets]]
name = "{name}"
download_url = "{url}"
sha256 = "{sha}""#,
            app.id, app.repo
        ))
        .unwrap();
        let now = feed.last_fetched.unwrap();
        let release = stable_release(&feed, app, now).unwrap();
        let asset = &release.assets[0];
        let route = gateway(app, &release, asset).unwrap();
        assert!(route.contains(&format!("/solidcraft/{tag}/{name}/{sha}")));
        assert!(feed.contains_download(app, &release, asset, now));
        assert!(!feed.contains_download(CraftApp::by_id("photocraft").unwrap(), &release, asset, now));
        assert!(!feed.contains_download(app, &release, asset, now + 86_401));
        let mut changed = asset.clone();
        changed.size = 123;
        assert!(feed.contains_download(app, &release, &changed, now));
        changed.sha256 = Some("b".repeat(64));
        assert!(!feed.contains_download(app, &release, &changed, now));
        changed.sha256 = None;
        assert!(gateway(app, &release, &changed).is_none());
    }

    #[test]
    fn paused_attempt_reuses_its_token_and_success_clears_it() {
        let temp = tempfile::tempdir().unwrap();
        let app = CraftApp::by_id("photocraft").unwrap();
        let release = Release { tag: "v0.24.6".into(), ..Release::default() };
        let asset = Asset {
            url: "https://github.com/storytold/photocraft/releases/download/v0.24.6/photocraft-0.24.6-windows-x64.msi".into(),
            name: "photocraft-0.24.6-windows-x64.msi".into(),
            sha256: Some("b".repeat(64)),
            size: 0,
        };
        let path = temp.path().join(&asset.name);
        let first = Attempt::new(app, &release, &asset, &path).unwrap();
        let resumed = Attempt::new(app, &release, &asset, &path).unwrap();
        assert_eq!(first.token, resumed.token);
        resumed.clear();
        assert_ne!(first.token, Attempt::new(app, &release, &asset, &path).unwrap().token);
    }
}

#[cfg(test)]
mod release_checks;
