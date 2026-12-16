//! The stable PhotoCraft download pilot. The Hub records an attempt and returns the
//! same GitHub asset already selected and authenticated by the signed app catalog.

use std::path::{Path, PathBuf};

use artcraft_launcher_core::feed::{Feed, FeedAnswer};
use artcraft_launcher_core::protocol::VersionTrack;
use artcraft_launcher_core::release::{Asset, Release};
use artcraft_launcher_core::{CraftApp, Os, PackageKind, Platform};

use crate::http::Http;

pub(crate) fn enabled(app: &CraftApp, platform: Option<Platform>, track: &VersionTrack, prereleases: bool) -> bool {
    app.id == "photocraft"
        && platform.is_some_and(|platform| matches!(platform.os, Os::MacOs | Os::Windows))
        && *track == VersionTrack::Stable
        && !prereleases
}

pub(crate) fn release(feed: &Feed, app: &CraftApp, now: i64) -> Option<Release> {
    match feed.answer(app, now) {
        FeedAnswer::Fresh(Some(release)) if !release.prerelease => Some(release),
        _ => None,
    }
}

fn gateway(release: &Release, asset: &Asset, kind: PackageKind) -> Option<String> {
    let tag = release.tag.strip_prefix('v')?;
    let components: Vec<_> = tag.split('.').collect();
    if components.len() != 3 || components.iter().any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit())) {
        return None;
    }
    let versioned_name = format!("photocraft-{tag}-");
    let filename = asset.name.strip_prefix(&versioned_name)?;
    let valid = match kind {
        PackageKind::Dmg => matches!(filename, "macos-universal.dmg" | "macos-aarch64.dmg" | "macos-x86_64.dmg"),
        PackageKind::Msi => matches!(filename, "windows-arm64.msi" | "windows-x64.msi" | "windows-x86.msi"),
        _ => false,
    };
    let sha =
        asset.sha256.as_deref().filter(|digest| digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))?;
    if !valid || asset.url != format!("https://github.com/storytold/photocraft/releases/download/{}/{}", release.tag, asset.name) {
        return None;
    }
    Some(format!("https://craft.ing/api/v1/downloads/photocraft/{}/{}/{sha}", release.tag, asset.name))
}

pub(crate) struct Attempt {
    url: String,
    token: String,
    marker: PathBuf,
    active: bool,
    downloaded: bool,
}

impl Attempt {
    pub(crate) fn new(release: &Release, asset: &Asset, kind: PackageKind, destination: &Path) -> Option<Self> {
        let url = gateway(release, asset, kind)?;
        let marker = destination.with_file_name(format!("{}.photocraft-attempt", asset.name));
        let now = crate::now();
        let sha = asset.sha256.as_deref()?;
        let nonce = std::fs::read_to_string(&marker).ok().filter(|saved| saved.len() < 140).and_then(|saved| {
            let mut fields = saved.split_whitespace();
            let digest = fields.next()?;
            let started = fields.next()?.parse::<i64>().ok()?;
            let token = fields.next()?;
            let fresh = (0..23 * 60 * 60).contains(&now.saturating_sub(started));
            (digest == sha && fresh && token.len() == 32 && token.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
                .then(|| token.to_string())
        });
        let token = if let Some(token) = nonce {
            token
        } else {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).ok()?;
            let token = format!("{:032x}", u128::from_be_bytes(bytes));
            let _ = crate::paths::write_atomic(&marker, format!("{sha} {now} {token}").as_bytes());
            token
        };
        Some(Self { url, token, marker, active: false, downloaded: false })
    }

    pub(crate) fn start(&mut self, http: &Http, signed_url: &str, cached: bool) -> Result<(), String> {
        self.active = http.photo_craft_attempt(&self.url, &self.token, signed_url, cached)?;
        self.downloaded = !cached;
        Ok(())
    }

    pub(crate) fn verified(&self, http: &Http) {
        if self.active && self.downloaded {
            http.photo_craft_stage(&self.url, &self.token, "verified");
        }
    }

    pub(crate) fn installed(&self, http: &Http) {
        if self.active {
            http.photo_craft_stage(&self.url, &self.token, "installed");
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
    fn routes_only_the_exact_hashed_stable_installer() {
        let release = Release { tag: "v0.24.6".into(), ..Release::default() };
        for (filename, kind) in [("macos-universal.dmg", PackageKind::Dmg), ("windows-arm64.msi", PackageKind::Msi)] {
            let name = format!("photocraft-0.24.6-{filename}");
            let mut asset = Asset {
                url: format!("https://github.com/storytold/photocraft/releases/download/v0.24.6/{name}"),
                name,
                sha256: Some("a".repeat(64)),
                size: 0,
            };
            assert!(gateway(&release, &asset, kind).is_some());
            asset.url.push_str("?alternate");
            assert!(gateway(&release, &asset, kind).is_none());
            asset.url.truncate(asset.url.len() - "?alternate".len());
            asset.sha256 = None;
            assert!(gateway(&release, &asset, kind).is_none());
        }
    }

    #[test]
    fn paused_attempt_reuses_its_token_and_success_clears_it() {
        let temp = tempfile::tempdir().unwrap();
        let release = Release { tag: "v0.24.6".into(), ..Release::default() };
        let asset = Asset {
            url: "https://github.com/storytold/photocraft/releases/download/v0.24.6/photocraft-0.24.6-windows-x64.msi".into(),
            name: "photocraft-0.24.6-windows-x64.msi".into(),
            sha256: Some("b".repeat(64)),
            size: 5,
        };
        let path = temp.path().join(&asset.name);
        let first = Attempt::new(&release, &asset, PackageKind::Msi, &path).unwrap();
        let resumed = Attempt::new(&release, &asset, PackageKind::Msi, &path).unwrap();
        assert_eq!(first.token, resumed.token);
        resumed.clear();
        assert_ne!(first.token, Attempt::new(&release, &asset, PackageKind::Msi, &path).unwrap().token);
    }
}
