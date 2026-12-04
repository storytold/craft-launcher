//! Test-only bridge, compiled only with the `test-support` feature (enabled solely by another
//! crate's non-wasm dev-dependency; never by production, desktop or wasm builds). It builds a real
//! Developer Builds backend whose every HTTP request goes to an in-memory answer, so UI tests are
//! driven by events Native itself produces rather than hand-written ones. Payload downloads are
//! still intercepted and nothing is installed or executed.

use std::sync::{Arc, Mutex, PoisonError};

use artcraft_launcher_core::protocol::{Origin, VersionTrack};
use artcraft_launcher_core::{CraftApp, Platform, Release, version};

use super::{NativeBackend, finish_nightly_result};
use crate::http::{FeedError, Http};
use crate::paths::Paths;

/// What [`developer_builds_backend`] sets up. Times are Unix seconds.
pub struct Scenario {
    /// Every request is answered with the server asking to retry after this many seconds.
    pub retry_after: i64,
    /// When the signed catalog last reconciled the one PhotoCraft offer.
    pub reconciled_at: i64,
    /// When the catalog check that published that offer started.
    pub checked_at: i64,
    /// A persisted ArtCraft throttle hold on catalog requests until this time, if any.
    pub catalog_held_until: Option<i64>,
}

impl Default for Scenario {
    fn default() -> Self {
        let now = crate::now();
        Self { retry_after: 600, reconciled_at: now, checked_at: now, catalog_held_until: None }
    }
}

/// A synthetic PhotoCraft Linux x64 Developer Build release, with its package, detached signature
/// and checksum-bound `NIGHTLY.json` asset. Metadata only: no body of it is ever served.
fn synthetic_release(app: &CraftApp, tag: &str) -> Result<Release, String> {
    use sha2::Digest as _;
    let version = version::parse(tag).ok_or("The fixture tag is not a version.")?;
    let name = format!("photocraft-{version}-linux-x86_64-nightly.tar.gz");
    let prefix = format!("https://github.com/{}/releases/download/{tag}/", app.repo);
    let descriptor = format!("{{\"schema\":\"craft-nightly/v2\",\"tag\":\"{tag}\"}}");
    let item = serde_json::json!({"draft":false,"prerelease":true,"tag_name":tag,"published_at":"2026-11-20T16:00:00Z","assets":[
        {"name":name,"browser_download_url":format!("{prefix}{name}"),"size":123,"digest":format!("sha256:{}","a".repeat(64))},
        {"name":format!("{name}.asc"),"browser_download_url":format!("{prefix}{name}.asc"),"size":123,"digest":format!("sha256:{}","b".repeat(64))},
        {"name":"NIGHTLY.json","browser_download_url":format!("{prefix}NIGHTLY.json"),"size":descriptor.len(),
            "digest":format!("sha256:{:x}", sha2::Sha256::digest(descriptor.as_bytes()))}]});
    artcraft_launcher_core::release::parse_github_release(&item.to_string(), app.repo)
}

/// A Developer Builds backend under `root` for Linux x64 with consent on and jobs run on the
/// caller's thread. Every request is recorded in `requests` and answered as `scenario` says. One
/// PhotoCraft offer is published the way a completed catalog check publishes it (the sweep's own
/// scheduling steps and result publication); that release is returned.
pub fn developer_builds_backend(
    root: &std::path::Path,
    requests: Arc<Mutex<Vec<String>>>,
    scenario: &Scenario,
) -> Result<(NativeBackend, Release), String> {
    let paths = Paths::under(root).for_channel(CHANNEL);
    if let Some(until) = scenario.catalog_held_until {
        if let Some(folder) = paths.feed_throttle().parent() {
            std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        }
        let saved = serde_json::json!({ "not_before": until, "failures": 1, "throttles": 0 }).to_string();
        std::fs::write(paths.feed_throttle(), saved).map_err(|e| e.to_string())?;
    }
    let (mut backend, platform) = offline_backend(paths);
    let retry_after = scenario.retry_after;
    backend.http = Some(Http::new()?.with_test_transport(requests, move |_, _| {
        Err(FeedError { why: "The server asked to retry later.".into(), throttled: true, retry_after: Some(retry_after) })
    }));
    {
        // Consent on, already in the shape the Developer Builds context's Configure normalizes to,
        // so the UI's first Configure is not a settings change that starts a catalog check.
        let mut options = backend.shared.options.lock().unwrap_or_else(PoisonError::into_inner);
        options.nightly_enabled = true;
        options.prereleases = true;
        options.launcher_version = VersionTrack::Nightly;
        options.versions = artcraft_launcher_core::hosted_catalog::apps()
            .iter()
            .filter(|app| app.kind == artcraft_launcher_core::catalog::AppKind::Official)
            .map(|app| (app.id.into(), VersionTrack::Nightly))
            .collect();
    }
    let app = CraftApp::by_id("photocraft").ok_or("PhotoCraft is not in the catalog.")?;
    let release = synthetic_release(app, "v1.0.0-nightly.20261120.20.1.gabcdefabcdef")?;
    let key = crate::nightly_lookup::key(app, platform);
    let generation = {
        let mut state = backend.shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner);
        let keys = std::slice::from_ref(&key);
        let none = std::collections::BTreeMap::new();
        if !state.begin_at(keys, &std::collections::BTreeSet::new(), &none, scenario.checked_at, true, true).contains(&key) {
            return Err("Fixture could not begin catalog check.".into());
        }
        state.catalog_started();
        state.attempt(&key, scenario.checked_at);
        state.generation
    };
    let listing = crate::nightly_lookup::Listing { release: release.clone(), reconciled_at: scenario.reconciled_at };
    let outcome = crate::nightly_lookup::Outcome::Listed(Box::new(listing));
    finish_nightly_result(app, platform, generation, outcome, Origin::ArtCraftApi, &backend.shared, &backend.paths);
    backend.shared.nightly_state.lock().unwrap_or_else(PoisonError::into_inner).finish();
    if !backend.shared.nightly_listings.lock().unwrap_or_else(PoisonError::into_inner).contains_key(app.id) {
        return Err("Fixture could not publish catalog offer.".into());
    }
    Ok((backend, release))
}

/// A Developer Builds backend under `root` for Linux x64 that touches nothing outside it, for UI
/// tests of the icon pack import (`Command::ImportIconPack`, `Command::RemoveIconPack`). Every HTTP
/// request is answered with an error in memory, and the channel is Nightly, so a pack change never
/// applies an icon to the desktop and no PowerShell runs. Packs saved under `root` are loaded at
/// start-up, so a second backend on the same `root` is a restart. Pack changes answer from their
/// the caller's thread, so `Event::IconPacksChanged` is there at the next
/// [`Backend::poll`](artcraft_launcher_core::protocol::Backend::poll).
pub fn icon_pack_backend(root: &std::path::Path) -> NativeBackend {
    let (mut backend, _) = offline_backend(Paths::under(root).for_channel(CHANNEL));
    backend.http = Http::new().ok().map(|http| {
        http.with_test_transport(Arc::default(), |_, _| {
            Err(FeedError { why: "No network in this test.".into(), throttled: false, retry_after: None })
        })
    });
    backend.shared.offline_pack_changes.store(true, std::sync::atomic::Ordering::Relaxed);
    backend.load_icon_packs();
    backend
}

const CHANNEL: artcraft_launcher_core::nightly::InstallChannel = artcraft_launcher_core::nightly::InstallChannel::Nightly;

/// A Nightly backend on `paths` for Linux x64 that runs its jobs on the caller's thread; the
/// caller sets `http`. The platform is returned too.
fn offline_backend(paths: Paths) -> (NativeBackend, Platform) {
    let mut backend = NativeBackend::with_paths(CHANNEL, || {}, paths);
    let platform = Platform { os: artcraft_launcher_core::Os::Linux, arch: artcraft_launcher_core::Arch::X64 };
    backend.platform = Some(platform);
    backend.spawn = Arc::new(|task| task());
    (backend, platform)
}
