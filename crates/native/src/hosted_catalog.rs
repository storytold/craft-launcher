//! Startup-only signed catalog refresh with an atomic, reverified disk fallback.
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::Once;

use artcraft_launcher_core::hosted_catalog::{
    CATALOG_URL, MAX_CATALOG_BYTES, MAX_ICON_BYTES, MAX_SIGNATURE_BYTES, SIGNATURE_URL, VerifiedCatalog, valid_icon,
};
use serde::{Deserialize, Serialize};

use crate::http::{CatalogFetch, Http};
use crate::paths::{Paths, write_atomic};

/// Maximum disk cache size for a JSON-wrapped signed catalog (`catalog`, `signature`, optional `etag`).
/// JSON escaping can expand each signed byte up to six bytes.
pub(crate) const MAX_SIGNED_CATALOG_CACHE_BYTES: usize = MAX_CATALOG_BYTES * 6 + MAX_SIGNATURE_BYTES * 6 + crate::http::MAX_ETAG_BYTES * 6 + 256;

static LOADED: Once = Once::new();

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    catalog: String,
    signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
}

/// Signed catalog payload already verified against the pinned Ed25519 key and confirmed fresh
/// against [`CATALOG_URL`] during [`load_once_with_payload`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedCatalogPayload {
    catalog: String,
    signature: String,
    etag: Option<String>,
    #[cfg(test)]
    not_modified: bool,
}

impl VerifiedCatalogPayload {
    pub(crate) fn catalog(&self) -> &str {
        &self.catalog
    }

    pub(crate) fn signature(&self) -> &str {
        &self.signature
    }

    pub(crate) fn etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn not_modified(&self) -> bool {
        self.not_modified
    }

    #[cfg(test)]
    pub(crate) fn from_verified_for_test(catalog: &str, signature: &str, etag: Option<String>, not_modified: bool) -> Result<Self, String> {
        VerifiedCatalog::verify(catalog.as_bytes(), signature.as_bytes())?;
        Ok(Self { catalog: catalog.to_owned(), signature: signature.to_owned(), etag: crate::http::valid_etag(etag.as_deref()), not_modified })
    }
}

pub fn load_once(http: Option<&Http>, paths: &Paths) {
    let _ = load_once_with_payload(http, paths);
}

/// Loads and activates the hosted catalog once per process, returning the verified remote payload
/// when this call confirmed it fresh against [`CATALOG_URL`] (HTTP 200 or 304) so the release
/// feed check in the same cycle can reuse it without a second download or signature check.
pub(crate) fn load_once_with_payload(http: Option<&Http>, paths: &Paths) -> Option<VerifiedCatalogPayload> {
    let mut payload = None;
    run_once(&LOADED, || {
        let cache = paths.feed_cache().with_file_name("launcher-catalog.json");
        let (catalog, fresh) = match http {
            Some(h) => {
                let fetch = |url: &str, max: usize, etag: Option<&str>| h.get_catalog_feed_bytes_conditional(url, max, etag).map_err(|e| e.why);
                load_catalog_with(&cache, Some(&fetch))
            }
            None => load_catalog_with(&cache, None),
        };
        payload = fresh;
        if let Some(catalog) = catalog {
            activate_catalog(catalog, http, &cache);
        }
    });
    payload
}

type CatalogFetchFn<'a> = &'a dyn Fn(&str, usize, Option<&str>) -> Result<CatalogFetch, String>;

fn load_catalog_with(cache: &Path, fetch: Option<CatalogFetchFn<'_>>) -> (Option<VerifiedCatalog>, Option<VerifiedCatalogPayload>) {
    let cached = load_saved_catalog(cache);
    let Some(fetch) = fetch else {
        log::warn!("hosted catalog unavailable: HTTPS unavailable; trying verified cache, then bundled catalog");
        return (cached.map(|(verified, _)| verified), None);
    };
    let cached_etag = cached.as_ref().and_then(|(_, saved)| saved.etag.as_deref());
    match fetch(CATALOG_URL, MAX_CATALOG_BYTES, cached_etag) {
        Ok(CatalogFetch::NotModified) => match cached {
            Some((verified, saved)) => {
                let payload = VerifiedCatalogPayload {
                    catalog: saved.catalog,
                    signature: saved.signature,
                    etag: saved.etag,
                    #[cfg(test)]
                    not_modified: true,
                };
                (Some(verified), Some(payload))
            }
            None => {
                log::warn!("hosted catalog unavailable: server returned HTTP 304 without a verified cache; trying bundled catalog");
                (None, None)
            }
        },
        Ok(CatalogFetch::Body { bytes: catalog, etag }) => {
            let fetched = fetch(SIGNATURE_URL, MAX_SIGNATURE_BYTES, None)
                .and_then(|sig| match sig {
                    CatalogFetch::Body { bytes, .. } => Ok(bytes),
                    CatalogFetch::NotFound => Err("catalog signature is not published".into()),
                    CatalogFetch::NotModified => Err("unexpected HTTP 304 for catalog signature".into()),
                })
                .and_then(|signature| {
                    let verified = VerifiedCatalog::verify(&catalog, &signature)?;
                    let saved = Saved {
                        catalog: String::from_utf8(catalog).map_err(|_| "catalog is not UTF-8")?,
                        signature: String::from_utf8(signature).map_err(|_| "signature is not UTF-8")?,
                        etag: crate::http::valid_etag(etag.as_deref()),
                    };
                    Ok((verified, saved))
                });
            match fetched {
                Ok((verified, saved)) => {
                    let unchanged = cached.as_ref().is_some_and(|(_, old)| old == &saved);
                    if !unchanged
                        && let Ok(bytes) = serde_json::to_vec(&saved)
                        && let Err(why) = write_atomic(cache, &bytes)
                    {
                        log::warn!("could not cache signed catalog: {why}");
                    }
                    let payload = VerifiedCatalogPayload {
                        catalog: saved.catalog,
                        signature: saved.signature,
                        etag: saved.etag,
                        #[cfg(test)]
                        not_modified: false,
                    };
                    (Some(verified), Some(payload))
                }
                Err(why) => {
                    log::warn!("hosted catalog unavailable: {why}; trying verified cache, then bundled catalog");
                    (cached.map(|(verified, _)| verified), None)
                }
            }
        }
        Ok(CatalogFetch::NotFound) => {
            log::warn!("hosted catalog unavailable: hosted catalog is not published; trying verified cache, then bundled catalog");
            (cached.map(|(verified, _)| verified), None)
        }
        Err(why) => {
            log::warn!("hosted catalog unavailable: {why}; trying verified cache, then bundled catalog");
            (cached.map(|(verified, _)| verified), None)
        }
    }
}

fn activate_catalog(catalog: VerifiedCatalog, http: Option<&Http>, cache: &Path) {
    if catalog.rejected_entries > 0 {
        log::warn!("ignored {} invalid catalog entries", catalog.rejected_entries);
    }
    let mut icons = HashMap::new();
    let mut network_available = true;
    for (id, url, digest) in catalog.icons() {
        if artcraft_launcher_core::catalog::app_icon_png(id).is_some_and(|b| valid_icon(b, digest)) {
            continue;
        }
        if let Some(icon) = fetch_cached_icon(http, cache, "catalog-icon", url, digest, &mut network_available) {
            icons.insert(id.to_string(), icon);
        }
    }
    let mut nightly_icons = HashMap::new();
    for (id, url, digest) in catalog.nightly_icons() {
        if artcraft_launcher_core::catalog::nightly_icon_png(id).is_some_and(|b| valid_icon(b, digest)) {
            continue;
        }
        if let Some(icon) = fetch_cached_icon(http, cache, "catalog-nightly-icon", url, digest, &mut network_available) {
            nightly_icons.insert(id.to_string(), icon);
        }
    }
    catalog.activate_with_nightly_icons(icons, nightly_icons);
}

/// Runs `load` unless an earlier call got through it. A panic in it ends neither the check that
/// asked, which the window waits for, nor the next try (#1577).
fn run_once(loaded: &Once, load: impl FnOnce()) {
    let attempt = std::panic::AssertUnwindSafe(|| loaded.call_once_force(|_| load()));
    if std::panic::catch_unwind(attempt).is_err() {
        log::error!("loading the app catalog panicked; the next check tries again");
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

fn load_saved_catalog(path: &Path) -> Option<(VerifiedCatalog, Saved)> {
    let bytes = read_capped(path, MAX_SIGNED_CATALOG_CACHE_BYTES)?;
    let mut saved: Saved = serde_json::from_slice(&bytes).ok()?;
    let verified = VerifiedCatalog::verify(saved.catalog.as_bytes(), saved.signature.as_bytes()).ok()?;
    saved.etag = crate::http::valid_etag(saved.etag.as_deref());
    Some((verified, saved))
}

#[cfg(test)]
fn saved_catalog(path: &Path) -> Option<VerifiedCatalog> {
    load_saved_catalog(path).map(|(verified, _)| verified)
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

    #[test]
    fn a_panic_while_the_catalog_loads_ends_neither_the_check_nor_the_next_try() {
        let loaded = Once::new();
        run_once(&loaded, || panic!("no transport for this proxy"));
        let mut times = 0;
        for _ in 0..3 {
            run_once(&loaded, || times += 1);
        }
        assert_eq!(times, 1, "the next try loads it, and later ones leave it");
    }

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
        let verified = saved_catalog(&cache).expect("live catalog must be cached and verify with the pinned key");
        assert_eq!(verified.rejected_entries, 0);
        // Exercise the actual release-feed parser against the same signed bytes the native
        // startup path just fetched, not only the app and icon metadata.
        use artcraft_launcher_core::catalog::LAUNCHER;
        use artcraft_launcher_core::feed::{Feed, FeedAnswer};
        let saved: Saved = serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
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
        let mut saved = Saved {
            catalog: std::str::from_utf8(artcraft_launcher_core::hosted_catalog::BUILD_CATALOG_TOML).unwrap().into(),
            signature: std::str::from_utf8(artcraft_launcher_core::hosted_catalog::BUILD_CATALOG_SIG).unwrap().into(),
            etag: None,
        };
        write_atomic(&path, &serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(saved_catalog(&path).is_some());
        saved.catalog.push('\n');
        write_atomic(&path, &serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(saved_catalog(&path).is_none());
        write_atomic(&path, b"not JSON").unwrap();
        assert!(saved_catalog(&path).is_none());
    }

    #[test]
    fn hosted_catalog_reuses_verified_cache_on_not_modified_without_rewriting_disk() {
        use artcraft_launcher_core::hosted_catalog::{BUILD_CATALOG_SIG, BUILD_CATALOG_TOML};
        use std::cell::RefCell;
        use std::time::{Duration, SystemTime};

        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("launcher-catalog.json");
        let catalog_text = std::str::from_utf8(BUILD_CATALOG_TOML).unwrap();
        let sig_text = std::str::from_utf8(BUILD_CATALOG_SIG).unwrap();

        // Backward compatibility: an existing cache written without an `etag` field still loads.
        let legacy_json = serde_json::json!({ "catalog": catalog_text, "signature": sig_text });
        write_atomic(&cache, &serde_json::to_vec(&legacy_json).unwrap()).unwrap();
        let (_, loaded_legacy) = load_saved_catalog(&cache).unwrap();
        assert_eq!(loaded_legacy.etag, None);

        // First conditional refresh: legacy cache has no ETag, so the server answers 200 + ETag
        // and the launcher saves the ETag alongside the signed payload.
        let seen = RefCell::new(Vec::<(String, Option<String>)>::new());
        let first_fetch = |url: &str, _max: usize, etag: Option<&str>| {
            seen.borrow_mut().push((url.to_owned(), etag.map(str::to_owned)));
            match url {
                CATALOG_URL => Ok(CatalogFetch::Body { bytes: BUILD_CATALOG_TOML.to_vec(), etag: Some("\"cat-v1\"".into()) }),
                SIGNATURE_URL => Ok(CatalogFetch::Body { bytes: BUILD_CATALOG_SIG.to_vec(), etag: None }),
                other => Err(format!("unexpected URL {other}")),
            }
        };
        let (verified, payload) = load_catalog_with(&cache, Some(&first_fetch));
        assert!(verified.is_some());
        let payload = payload.unwrap();
        assert_eq!(payload.etag(), Some("\"cat-v1\""));
        assert!(!payload.not_modified());
        assert_eq!(*seen.borrow(), vec![(CATALOG_URL.to_owned(), None), (SIGNATURE_URL.to_owned(), None)]);

        // Rewind mtime well into the past so any rewrite/fsync would visibly advance it.
        let old_mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        std::fs::File::options().write(true).open(&cache).unwrap().set_modified(old_mtime).unwrap();
        let before_mtime = std::fs::metadata(&cache).unwrap().modified().unwrap();

        // Second refresh: sends cached ETag, receives 304 Not Modified, skips .sig and disk write.
        seen.borrow_mut().clear();
        let not_modified_fetch = |url: &str, _max: usize, etag: Option<&str>| {
            seen.borrow_mut().push((url.to_owned(), etag.map(str::to_owned)));
            assert_eq!(url, CATALOG_URL, "304 Not Modified must not request the detached signature");
            assert_eq!(etag, Some("\"cat-v1\""));
            Ok(CatalogFetch::NotModified)
        };
        let (verified, payload) = load_catalog_with(&cache, Some(&not_modified_fetch));
        assert!(verified.is_some());
        let payload = payload.unwrap();
        assert_eq!(payload.catalog(), catalog_text);
        assert_eq!(payload.signature(), sig_text);
        assert_eq!(payload.etag(), Some("\"cat-v1\""));
        assert!(payload.not_modified());
        assert_eq!(seen.borrow().len(), 1);
        assert_eq!(std::fs::metadata(&cache).unwrap().modified().unwrap(), before_mtime, "304 must not rewrite disk");

        // A tampered cache with a valid-looking ETag must never send If-None-Match.
        let tampered = Saved { catalog: format!("{catalog_text}\n"), signature: sig_text.into(), etag: Some("\"cat-v1\"".into()) };
        write_atomic(&cache, &serde_json::to_vec(&tampered).unwrap()).unwrap();
        seen.borrow_mut().clear();
        let (verified, _) = load_catalog_with(&cache, Some(&first_fetch));
        assert!(verified.is_some());
        assert_eq!(seen.borrow()[0], (CATALOG_URL.to_owned(), None), "tampered cache cannot revalidate via ETag");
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
