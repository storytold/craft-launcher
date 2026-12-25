//! Startup-only signed catalog refresh with an atomic, reverified disk fallback.
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::Once;
#[cfg(windows)]
use std::sync::OnceLock;

use artcraft_launcher_core::hosted_catalog::{
    CATALOG_URL, MAX_CATALOG_BYTES, MAX_ICON_BYTES, MAX_SIGNATURE_BYTES, SIGNATURE_URL, VerifiedCatalog, valid_icon,
};
use serde::{Deserialize, Serialize};

use crate::http::Http;
use crate::paths::{Paths, write_atomic};

static LOADED: Once = Once::new();
#[cfg(windows)]
static ACTIVE_SIGNED_CATALOG: OnceLock<SignedCatalog> = OnceLock::new();

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SignedCatalog {
    catalog: String,
    signature: String,
}

impl SignedCatalog {
    pub(crate) fn verify(&self) -> Result<VerifiedCatalog, String> {
        VerifiedCatalog::verify(self.catalog.as_bytes(), self.signature.as_bytes())
    }
}

/// The signed bytes behind the desktop catalog, even when saving them to disk failed.
#[cfg(windows)]
pub(crate) fn active_signed_catalog() -> Option<&'static SignedCatalog> {
    ACTIVE_SIGNED_CATALOG.get()
}

pub fn load_once(http: Option<&Http>, paths: &Paths) {
    LOADED.call_once(|| {
        let cache = paths.feed_cache().with_file_name("launcher-catalog.json");
        if let Some((catalog, _signed)) = load_catalog(http, &cache) {
            if catalog.rejected_entries > 0 {
                log::warn!("ignored {} invalid catalog entries", catalog.rejected_entries);
            }
            let mut icons = HashMap::new();
            let mut network_available = true;
            for (id, url, digest) in catalog.icons() {
                if artcraft_launcher_core::catalog::app_icon_png(id).is_some_and(|b| valid_icon(b, digest)) {
                    continue;
                }
                if let Some(icon) = fetch_cached_icon(http, &cache, "catalog-icon", url, digest, &mut network_available) {
                    icons.insert(id.to_string(), icon);
                }
            }
            let mut nightly_icons = HashMap::new();
            for (id, url, digest) in catalog.nightly_icons() {
                if artcraft_launcher_core::catalog::nightly_icon_png(id).is_some_and(|b| valid_icon(b, digest)) {
                    continue;
                }
                if let Some(icon) = fetch_cached_icon(http, &cache, "catalog-nightly-icon", url, digest, &mut network_available) {
                    nightly_icons.insert(id.to_string(), icon);
                }
            }
            #[cfg(windows)]
            let _ = ACTIVE_SIGNED_CATALOG.set(_signed);
            catalog.activate_with_nightly_icons(icons, nightly_icons);
        }
    });
}

fn load_catalog(http: Option<&Http>, cache: &Path) -> Option<(VerifiedCatalog, SignedCatalog)> {
    let remote = http.ok_or_else(|| "HTTPS unavailable".to_string()).and_then(|h| {
        let catalog = h.get_catalog_bytes(CATALOG_URL, MAX_CATALOG_BYTES)?.ok_or("hosted catalog is not published")?;
        let signature = h.get_catalog_bytes(SIGNATURE_URL, MAX_SIGNATURE_BYTES)?.ok_or("catalog signature is not published")?;
        let signed = SignedCatalog {
            catalog: String::from_utf8(catalog).map_err(|_| "catalog is not UTF-8")?,
            signature: String::from_utf8(signature).map_err(|_| "signature is not UTF-8")?,
        };
        Ok((signed.verify()?, signed))
    });
    match remote {
        Ok((verified, signed)) => {
            if let Ok(bytes) = serde_json::to_vec(&signed)
                && let Err(why) = write_atomic(cache, &bytes)
            {
                log::warn!("could not cache signed catalog: {why}");
            }
            Some((verified, signed))
        }
        Err(why) => {
            log::warn!("hosted catalog unavailable: {why}; trying verified cache, then bundled catalog");
            saved_catalog(cache)
        }
    }
}

fn fetch_cached_icon(http: Option<&Http>, cache: &Path, prefix: &str, url: &str, digest: &str, network_available: &mut bool) -> Option<Vec<u8>> {
    let saved = cache.with_file_name(format!("{prefix}-{digest}.png"));
    read_capped(&saved, MAX_ICON_BYTES).filter(|b| valid_icon(b, digest)).or_else(|| {
        if !*network_available {
            return None;
        }
        let bytes = match http?.get_catalog_bytes(url, MAX_ICON_BYTES) {
            Ok(bytes) => bytes?,
            Err(_) => {
                *network_available = false;
                return None;
            }
        };
        if !valid_icon(&bytes, digest) {
            return None;
        }
        if let Err(why) = write_atomic(&saved, &bytes) {
            log::warn!("could not cache {prefix}: {why}");
        }
        Some(bytes)
    })
}

fn saved_catalog(path: &Path) -> Option<(VerifiedCatalog, SignedCatalog)> {
    // JSON escaping can expand a signed TOML byte to six bytes.
    let bytes = read_capped(path, MAX_CATALOG_BYTES * 6 + MAX_SIGNATURE_BYTES + 128)?;
    let saved: SignedCatalog = serde_json::from_slice(&bytes).ok()?;
    Some((saved.verify().ok()?, saved))
}

pub(crate) fn read_capped(path: &Path, max: usize) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > max as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= max).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use artcraft_launcher_core::hosted_catalog::{BUILD_CATALOG_SIG, BUILD_CATALOG_TOML};

    #[test]
    fn fetch_cached_icon_reads_valid_disk_cache_and_rejects_tampered_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("launcher-catalog.json");
        let png = artcraft_launcher_core::catalog::app_icon_png("photocraft").unwrap();
        let digest = {
            use sha2::{Digest, Sha256};
            format!("{:x}", Sha256::digest(png))
        };
        let saved = cache.with_file_name(format!("catalog-nightly-icon-{digest}.png"));
        std::fs::write(&saved, png).unwrap();

        let mut net = true;
        let hit = fetch_cached_icon(None, &cache, "catalog-nightly-icon", "https://getartcraft.com/unused.png", &digest, &mut net);
        assert_eq!(hit.as_deref(), Some(png));

        std::fs::write(&saved, b"not a png").unwrap();
        let miss = fetch_cached_icon(None, &cache, "catalog-nightly-icon", "https://getartcraft.com/unused.png", &digest, &mut net);
        assert!(miss.is_none());

        net = false;
        let offline = fetch_cached_icon(None, &cache, "catalog-nightly-icon", "https://getartcraft.com/unused.png", &digest, &mut net);
        assert!(offline.is_none());
    }

    #[test]
    #[ignore = "requires the live signed catalog at getartcraft.com"]
    fn live_catalog_is_verified_cached_and_activated() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let http = Http::new().unwrap();
        load_once(Some(&http), &paths);
        let cache = paths.feed_cache().with_file_name("launcher-catalog.json");
        let (verified, saved) = saved_catalog(&cache).expect("live catalog must be cached and verify with the pinned key");
        assert_eq!(verified.rejected_entries, 0);
        // Exercise the actual release-feed parser against the same signed bytes the native
        // startup path just fetched, not only the app and icon metadata.
        use artcraft_launcher_core::catalog::LAUNCHER;
        use artcraft_launcher_core::feed::{Feed, FeedAnswer};
        let feed = Feed::parse_signed_catalog(saved.catalog.as_bytes(), saved.signature.as_bytes()).unwrap();
        let now = crate::now();
        assert!(matches!(feed.answer(&LAUNCHER, now), FeedAnswer::Fresh(Some(release)) if !release.assets.is_empty()));
        for app in artcraft_launcher_core::hosted_catalog::apps() {
            if feed.apps.get(app.id).is_some_and(|entry| entry.release.is_some()) {
                assert!(
                    matches!(feed.answer(app, now), FeedAnswer::Fresh(Some(release)) if !release.assets.is_empty()),
                    "invalid live stable release for {}",
                    app.id
                );
            }
        }
        assert!(feed.apps.get("photocraft").is_some_and(|entry| entry.release.is_some()));
        let icons: Vec<_> = verified.icons().collect();
        assert!(!icons.is_empty());
        for (id, _, digest) in icons {
            assert!(artcraft_launcher_core::hosted_catalog::apps().iter().any(|app| app.id == id));
            let icon = artcraft_launcher_core::catalog::app_icon_png(id).unwrap();
            assert!(valid_icon(icon, digest), "invalid live icon for {id}");
        }
    }

    #[test]
    fn cached_catalog_is_reverified_and_tampered_cache_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.json");
        let mut saved = SignedCatalog {
            catalog: std::str::from_utf8(BUILD_CATALOG_TOML).unwrap().into(),
            signature: std::str::from_utf8(BUILD_CATALOG_SIG).unwrap().into(),
        };
        write_atomic(&path, &serde_json::to_vec(&saved).unwrap()).unwrap();
        let (_, offline) = load_catalog(None, &path).unwrap();
        assert_eq!(offline.catalog, saved.catalog);
        assert_eq!(offline.signature, saved.signature);
        saved.catalog.push('\n');
        write_atomic(&path, &serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(saved_catalog(&path).is_none());
        write_atomic(&path, b"not JSON").unwrap();
        assert!(saved_catalog(&path).is_none());
    }

    #[test]
    fn verified_catalog_can_be_transferred_when_the_disk_cache_cannot_be_written() {
        let profile = tempfile::tempdir().unwrap();
        let unusable_cache = profile.path().join("cache");
        std::fs::write(&unusable_cache, "").unwrap();
        let cache = unusable_cache.join("launcher-catalog.json");
        let http = Http::new().unwrap().with_test_transport(Default::default(), |url, _| {
            Ok(match url {
                CATALOG_URL => Some(BUILD_CATALOG_TOML.to_vec()),
                SIGNATURE_URL => Some(BUILD_CATALOG_SIG.to_vec()),
                _ => None,
            })
        });
        let (_, loaded) = load_catalog(Some(&http), &cache).unwrap();
        assert!(!cache.exists());

        let transferred: SignedCatalog = serde_json::from_slice(&serde_json::to_vec(&loaded).unwrap()).unwrap();
        assert!(transferred.verify().is_ok());
        assert_eq!(transferred.catalog.as_bytes(), BUILD_CATALOG_TOML);
        assert_eq!(transferred.signature.as_bytes(), BUILD_CATALOG_SIG);
    }

    #[test]
    fn capped_cache_reads_reject_announced_or_actual_oversize() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache");
        std::fs::write(&path, b"abcd").unwrap();
        assert_eq!(read_capped(&path, 4).unwrap(), b"abcd");
        assert!(read_capped(&path, 3).is_none());
    }
}
