//! Transport spies never contact GitHub or install/execute a synthetic program.
use super::*;
use crate::nightly_lookup::{self, Outcome};
use artcraft_launcher_core::hosted_catalog::{BUILD_CATALOG_SIG, BUILD_CATALOG_TOML, CATALOG_URL, SIGNATURE_URL};
use std::sync::atomic::AtomicUsize;

type Requests = Arc<Mutex<Vec<String>>>;
fn app() -> &'static CraftApp {
    CraftApp::by_id("photocraft").unwrap()
}
fn setup() -> (tempfile::TempDir, NativeBackend, Requests) {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    let mut shared = tests::shared();
    shared.channel = artcraft_launcher_core::nightly::InstallChannel::Nightly;
    shared.options.lock().unwrap().nightly_enabled = true;
    let requests = Arc::new(Mutex::new(Vec::new()));
    let backend = NativeBackend {
        shared: Arc::new(shared),
        paths,
        http: None,
        source: None,
        platform: Some(Platform { os: Os::Linux, arch: artcraft_launcher_core::Arch::X64 }),
        pins: None,
        spawn: Arc::new(|task| task()),
    };
    (temp, backend, requests)
}
fn assert_catalog_only(requests: &Requests, label: &str) {
    let requests = requests.lock().unwrap();
    assert!(!requests.is_empty(), "{label} should ask ArtCraft");
    assert!(requests.iter().all(|url| matches!(url.as_str(), CATALOG_URL | SIGNATURE_URL)), "{label}: {requests:?}");
    println!("{label}: getartcraft.com={}, api.github.com=0, github.com=0, payloads=0", requests.len());
}
#[test]
fn cold_warm_manual_scheduled_and_failed_catalog_refresh_never_contact_github() {
    let (_temp, mut backend, requests) = setup();
    let mode = Arc::new(AtomicUsize::new(0));
    let reply_mode = mode.clone();
    backend.http = Some(Http::new().unwrap().without_token().with_test_transport(requests.clone(), move |url, _| {
        if reply_mode.load(Ordering::SeqCst) == 1 {
            return Err(FeedError::failed("offline"));
        }
        match url {
            CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
            SIGNATURE_URL if reply_mode.load(Ordering::SeqCst) == 2 => Ok(Some(b"bad signature".to_vec())),
            SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
            _ => panic!("background transport asked GitHub: {url}"),
        }
    }));
    backend.check(false);
    assert_catalog_only(&requests, "cold startup");
    assert_eq!(requests.lock().unwrap().len(), 2);
    assert!(backend.paths.feed_cache().is_file());
    assert!(backend.shared.nightly_verified.lock().unwrap().is_empty(), "listing cannot mint an install token");
    requests.lock().unwrap().clear();
    backend.shared.events.lock().unwrap().clear();
    backend.replay_cache();
    assert!(requests.lock().unwrap().is_empty(), "warm cache is rendered before any network work");
    assert!(
        backend
            .shared
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Event::Latest { latest: LatestRelease::Found(_), from: Origin::ArtCraftApi, .. }))
    );
    *backend.shared.nightly_state.lock().unwrap() = nightly_lookup::State::load(&backend.paths);
    *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::new();
    backend.check(false);
    assert_catalog_only(&requests, "warm startup refresh");
    for (manual, fail, label) in [
        (true, 0, "manual refresh"),
        (false, 0, "scheduled check"),
        (true, 1, "offline refresh using signed cache"),
        (true, 2, "bad signature using signed cache"),
    ] {
        requests.lock().unwrap().clear();
        *backend.shared.nightly_state.lock().unwrap() = nightly_lookup::State::default();
        *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::new();
        mode.store(fail, Ordering::SeqCst);
        backend.check(manual);
        assert_catalog_only(&requests, label);
        assert_eq!(requests.lock().unwrap().len(), if fail == 1 { 1 } else { 2 });
        assert!(backend.shared.nightly_verified.lock().unwrap().is_empty());
    }
    // No cache, failed source: no release API, release pages, descriptors or fallback.
    requests.lock().unwrap().clear();
    std::fs::remove_file(backend.paths.feed_cache()).unwrap();
    *backend.shared.nightly_state.lock().unwrap() = nightly_lookup::State::default();
    *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::new();
    mode.store(1, Ordering::SeqCst);
    backend.check(true);
    assert_catalog_only(&requests, "missing catalog and offline source");
    backend.shared.options.lock().unwrap().nightly_enabled = false;
    requests.lock().unwrap().clear();
    backend.check(true);
    assert!(requests.lock().unwrap().is_empty());
}

fn test_catalog(run: u64) -> (Feed, String, Vec<u8>) {
    let now = crate::now();
    let (mut feed, descriptor_url, body) = nightly_lookup::tests::catalog_fixture(&format!("v1.0.0-nightly.20261120.{run}.1.gabcdefabcdef"), true);
    feed.last_fetched = Some(now);
    let entry = feed.apps.get_mut(app().id).unwrap();
    entry.fetched_at = Some(now);
    entry.nightly.as_mut().unwrap().reconciled_at = Some(now);
    (feed, descriptor_url, body)
}

fn selection(backend: &NativeBackend, run: u64) -> (String, Vec<u8>, Release) {
    let (feed, descriptor_url, body) = test_catalog(run);
    let listing = nightly_lookup::catalog_listing(&feed, app(), None).unwrap();
    let release = listing.release.clone();
    let generation = backend.shared.nightly_state.lock().unwrap().generation;
    finish_nightly_result(
        app(),
        backend.platform.unwrap(),
        generation,
        Outcome::Listed(Box::new(listing)),
        Origin::ArtCraftApi,
        &backend.shared,
        &backend.paths,
    );
    (descriptor_url, body, release)
}
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn install_verifies_only_the_exact_selected_build_before_requesting_its_payload() {
    let (_temp, mut backend, requests) = setup();
    let (descriptor_url, body, release) = selection(&backend, 20);
    let payload = listed_nightly_asset(app(), &release, backend.platform.unwrap()).unwrap().url.clone();
    let expected = descriptor_url.clone();
    backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), move |url, _| {
        assert_eq!(url, expected, "only the selected exact descriptor may be verified");
        Ok(Some(body.clone()))
    }));
    assert!(backend.shared.nightly_verified.lock().unwrap().is_empty());
    assert_eq!(
        installable_event(app(), &backend.shared, backend.platform, None),
        Some(Event::Installable { app: app().id.into(), installable: true })
    );
    assert!(backend.start_job(app().id, Work::Install(None)));
    assert_eq!(*requests.lock().unwrap(), [descriptor_url, payload]);
    assert!(!backend.paths.manifest().exists());
    assert!(
        backend
            .shared
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Event::NightlyJobFinished { operation: NightlyOperation::Install, result: Err(why), .. } if why.contains("intercepted")))
    );
    println!("selected install: getartcraft.com=0, api.github.com=0, github.com=2 (selected descriptor + selected payload), other apps=0");
}
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn missing_changed_or_invalid_descriptor_never_requests_payload_or_installs() {
    for reply in [None, Some(b"changed descriptor".to_vec()), Some(b"{}".to_vec())] {
        let (_temp, mut backend, requests) = setup();
        let (descriptor_url, _, _) = selection(&backend, 20);
        backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), move |_, _| Ok(reply.clone())));
        assert!(backend.start_job(app().id, Work::Install(None)));
        assert_eq!(*requests.lock().unwrap(), [descriptor_url]);
        assert!(!backend.paths.manifest().exists());
        assert!(!backend.paths.apps().join(app().id).exists());
        assert!(backend.shared.nightly_verified.lock().unwrap().is_empty());
        println!("failed selected verification: github.com=1 (descriptor), api.github.com=0, payloads=0, installs=0");
    }
}
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn changed_selection_queued_install_and_off_then_on_never_substitute_a_build() {
    for revoke_consent in [false, true] {
        let (_temp, mut backend, requests) = setup();
        selection(&backend, 20);
        backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), |_, _| panic!("obsolete install must not fetch")));
        let queued = Arc::new(Mutex::new(Vec::<Box<dyn FnOnce() + Send>>::new()));
        let target = queued.clone();
        backend.spawn = Arc::new(move |task| target.lock().unwrap().push(task));
        assert!(backend.start_job(app().id, Work::Install(None)));
        if revoke_consent {
            backend.shared.options.lock().unwrap().nightly_enabled = false;
            backend.shared.nightly_state.lock().unwrap().invalidate();
            backend.shared.options.lock().unwrap().nightly_enabled = true;
        }
        selection(&backend, if revoke_consent { 20 } else { 30 });
        queued.lock().unwrap().remove(0)();
        assert!(requests.lock().unwrap().is_empty());
        assert!(!backend.paths.manifest().exists());
        assert!(
            backend
                .shared
                .events
                .lock()
                .unwrap()
                .iter()
                .any(|event| matches!(event, Event::NightlyJobFinished { operation: NightlyOperation::Install, result: Err(why), .. } if why.contains("changed")))
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn update_verifies_only_the_selected_build_and_failed_verification_keeps_the_owned_copy() {
    for invalid in [false, true] {
        let (_temp, mut backend, requests) = setup();
        let file = backend.paths.cache.join("synthetic.tar.gz");
        std::fs::create_dir_all(&backend.paths.cache).unwrap();
        crate::nightly_unix::tests::archive(&file, &[("photocraft", &crate::nightly_unix::tests::program(), 0o755)]);
        let mut package = crate::nightly_unix::tests::package(&file, &backend.paths, None);
        package.version = "1.0.0-nightly.20261120.10.1.gabcdefabcdef";
        let record = crate::nightly_unix::install(package, &mut |record| {
            let mut manifest = Manifest::default();
            manifest.apps.insert(app().id.into(), record.clone());
            manifest.save(&backend.paths.manifest())
        })
        .unwrap();
        store_nightly_manifest(&backend.shared, Manifest::load(&backend.paths.manifest()));
        let before = std::fs::read(&record.path).unwrap();
        let installed = crate::nightly::owned_installation(app(), &record, &backend.paths, backend.platform.unwrap()).unwrap();
        publish_detected(app(), Some(installed), &backend.shared, backend.platform);
        let (descriptor_url, body, release) = selection(&backend, 20);
        let payload = listed_nightly_asset(app(), &release, backend.platform.unwrap()).unwrap().url.clone();
        backend.http = Some(
            Http::new()
                .unwrap()
                .with_test_transport(requests.clone(), move |_, _| Ok(Some(if invalid { b"changed".to_vec() } else { body.clone() }))),
        );
        backend.send(Command::Install { app: app().id.into() });
        let expected = if invalid { vec![descriptor_url] } else { vec![descriptor_url, payload] };
        assert_eq!(*requests.lock().unwrap(), expected);
        assert_eq!(Manifest::load(&backend.paths.manifest()).apps.get(app().id), Some(&record));
        assert_eq!(std::fs::read(&record.path).unwrap(), before);
        // Losing network/catalog availability or opting out does not remove Open eligibility.
        backend.shared.options.lock().unwrap().nightly_enabled = false;
        assert!(!backend.refuse_unavailable_nightly_job(app().id, &Work::Launch(Vec::new())));
        assert!(crate::nightly::owned_installation(app(), &record, &backend.paths, backend.platform.unwrap()).is_ok());
        println!(
            "selected update (invalid={invalid}): github.com={}, api.github.com=0, other apps=0, commits=0, owned copy retained",
            expected.len()
        );
    }
}

#[test]
fn stale_listing_is_displayable_but_cannot_start_an_install() {
    let (_temp, mut backend, requests) = setup();
    selection(&backend, 20);
    backend.shared.nightly_listings.lock().unwrap().get_mut(app().id).unwrap().reconciled_at = crate::now() - 3 * 3600;
    backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), |_, _| panic!("stale listing must not fetch")));
    assert!(backend.shared.latest.lock().unwrap().contains_key(app().id));
    assert_eq!(
        installable_event(app(), &backend.shared, backend.platform, None),
        Some(Event::Installable { app: app().id.into(), installable: false })
    );
    assert!(!backend.start_job(app().id, Work::Install(None)));
    assert!(requests.lock().unwrap().is_empty());
    assert!(
        backend
            .shared
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Event::NightlyJobRefused { operation: NightlyOperation::Install, error, .. } if error.contains("Refresh")))
    );
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn descriptor_response_observes_opt_out_and_server_retry_before_any_payload() {
    for withdraw in [true, false] {
        let (_temp, mut backend, requests) = setup();
        let (url, body, _) = selection(&backend, 20);
        let shared = backend.shared.clone();
        backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), move |_, _| {
            if withdraw {
                shared.options.lock().unwrap().nightly_enabled = false;
                shared.nightly_state.lock().unwrap().invalidate();
                Ok(Some(body.clone()))
            } else {
                Err(FeedError { why: "server asked us to wait".into(), throttled: true, retry_after: Some(3600) })
            }
        }));
        assert!(backend.start_job(app().id, Work::Install(None)));
        assert_eq!(*requests.lock().unwrap(), [url]);
        assert!(!backend.paths.manifest().exists());
        if !withdraw {
            let state = nightly_lookup::State::load(&backend.paths);
            assert!(state.backoff(crate::now()).is_none(), "descriptor backoff does not block the catalog scheduler");
            let key = nightly_lookup::key(app(), backend.platform.unwrap());
            let tag = backend.shared.latest.lock().unwrap()[app().id].tag.clone();
            assert!(state.record(&key).verification_retry(&tag, crate::now()).is_some());
            assert!(!backend.start_job(app().id, Work::Install(None)), "retry cannot bypass the recorded refusal");
            assert_eq!(requests.lock().unwrap().len(), 1);
        }
    }
}

#[test]
fn explicit_fresh_catalog_absence_removes_an_offer_but_unknown_and_stale_do_not_claim_absence() {
    let (_temp, backend, _) = setup();
    selection(&backend, 20);
    let now = crate::now();
    let mut feed = Feed::parse_catalog_toml(
        r#"generated_at = "2026-11-20T00:00:00Z"
[[apps]]
id = "photocraft"
repo = "storytold/photocraft"
[apps.releases]
"#,
    )
    .unwrap();
    feed.last_fetched = Some(now);
    assert!(nightly_lookup::catalog_not_listed(&feed, app(), now));
    *backend.shared.nightly_catalog_fixture.lock().unwrap() = Some(feed.clone());
    let mut backend = backend;
    backend.http = Some(Http::new().unwrap());
    backend.check(true);
    assert!(!backend.shared.latest.lock().unwrap().contains_key(app().id));
    assert!(!backend.shared.nightly_listings.lock().unwrap().contains_key(app().id));
    backend.replay_nightly_status(crate::now);
    assert!(
        backend
            .shared
            .events
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::NightlyStatus { app: id, status } if id == app().id => Some(!status.stale && status.message.is_none()),
                _ => None,
            })
            .unwrap()
    );
    assert!(
        backend
            .shared
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Event::Latest { app: id, latest: LatestRelease::None, .. } if id == app().id))
    );
    assert!(
        !backend
            .shared
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Event::Latest { app: id, latest: LatestRelease::Failed(_), .. } if id == app().id))
    );
    feed.last_fetched = Some(now - 3 * 3600);
    assert!(!nightly_lookup::catalog_not_listed(&feed, app(), now));
    feed.nightly_absences.clear();
    feed.last_fetched = Some(now);
    assert!(!nightly_lookup::catalog_not_listed(&feed, app(), now), "missing/invalid is not explicit absence");
}

#[cfg(target_os = "linux")]
fn multi_format_selection(backend: &NativeBackend) -> (String, Vec<u8>) {
    use sha2::{Digest, Sha256};
    let (url, body, mut release) = selection(backend, 20);
    let mut descriptor: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let tar = descriptor["artifacts"].as_array().unwrap().iter().find(|artifact| artifact["target"]["os"] == "linux").unwrap().clone();
    for (format, suffix) in [("flatpak", "linux-x86_64.flatpak"), ("appimage", "linux-x86_64.AppImage")] {
        let mut artifact = tar.clone();
        artifact["target"]["format"] = format.into();
        for member in ["asset", "signature"] {
            for field in ["name", "url"] {
                let value = artifact[member][field].as_str().unwrap().replace("linux-x86_64-nightly.tar.gz", suffix);
                artifact[member][field] = value.into();
            }
            release.assets.push(Asset {
                name: artifact[member]["name"].as_str().unwrap().into(),
                url: artifact[member]["url"].as_str().unwrap().into(),
                size: artifact[member]["size"].as_u64().unwrap(),
                sha256: Some(artifact[member]["sha256"].as_str().unwrap().into()),
            });
        }
        descriptor["artifacts"].as_array_mut().unwrap().push(artifact);
    }
    let body = serde_json::to_vec(&descriptor).unwrap();
    let metadata = release.assets.iter_mut().find(|asset| asset.name == "NIGHTLY.json").unwrap();
    metadata.size = body.len() as u64;
    metadata.sha256 = Some(format!("{:x}", Sha256::digest(&body)));
    *backend.shared.system.lock().unwrap() =
        Some((Instant::now(), install::SystemKinds { available: vec![PackageKind::Flatpak, PackageKind::AppImage], can_pacman: false }));
    finish_nightly_result(
        app(),
        backend.platform.unwrap(),
        0,
        Outcome::Listed(Box::new(nightly_lookup::Listing { release, reconciled_at: crate::now() })),
        Origin::ArtCraftApi,
        &backend.shared,
        &backend.paths,
    );
    (url, body)
}

#[cfg(target_os = "linux")]
#[test]
fn catalog_selection_keeps_flatpak_first_settings_and_exact_queued_package_identity() {
    for change_settings in [false, true] {
        let (_temp, mut backend, requests) = setup();
        let (descriptor_url, body) = multi_format_selection(&backend);
        assert_eq!(selected_nightly(app(), &backend.shared, backend.platform.unwrap()).unwrap().kind, PackageKind::Flatpak);
        backend.shared.options.lock().unwrap().kinds = vec![PackageKind::AppImage];
        let selected = selected_nightly(app(), &backend.shared, backend.platform.unwrap()).unwrap();
        assert_eq!(selected.kind, PackageKind::AppImage);
        backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), move |_, _| Ok(Some(body.clone()))));
        let queued = Arc::new(Mutex::new(Vec::<Box<dyn FnOnce() + Send>>::new()));
        let target = queued.clone();
        backend.spawn = Arc::new(move |task| target.lock().unwrap().push(task));
        assert!(backend.start_job(app().id, Work::Install(None)));
        if change_settings {
            backend.shared.options.lock().unwrap().kinds = vec![PackageKind::TarGz];
        }
        queued.lock().unwrap().remove(0)();
        if change_settings {
            assert!(requests.lock().unwrap().is_empty(), "a queued app must not substitute a changed package choice");
        } else {
            assert_eq!(*requests.lock().unwrap(), [descriptor_url, selected.asset.url]);
            println!("selected AppImage: github.com=2 (selected descriptor + selected package), api.github.com=0, other formats=0");
        }
        assert!(!backend.paths.manifest().exists());
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn review_inflight_delayed_descriptor_for_a_cannot_invalidate_newly_published_b_or_attach_its_backoff() {
    for server_error in [false, true] {
        let (_temp, mut backend, requests) = setup();
        let (url, body, _) = selection(&backend, 20);
        let publisher = NativeBackend {
            shared: backend.shared.clone(),
            paths: backend.paths.clone(),
            http: None,
            source: None,
            platform: backend.platform,
            pins: None,
            spawn: Arc::new(|_| panic!("publication fixture does not spawn")),
        };
        backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), move |_, _| {
            // A's request has started; publish B before allowing A's response to arrive.
            selection(&publisher, 30);
            if server_error {
                Err(FeedError { why: "A is rate limited".into(), throttled: true, retry_after: Some(3600) })
            } else {
                Ok(Some(body.clone()))
            }
        }));
        assert!(backend.start_job(app().id, Work::Install(None)));
        assert_eq!(*requests.lock().unwrap(), [url]);
        let selected = selected_nightly(app(), &backend.shared, backend.platform.unwrap()).unwrap();
        assert!(selected.release.tag.contains(".30.1."));
        let record = backend.shared.nightly_state.lock().unwrap().record(&nightly_lookup::key(app(), backend.platform.unwrap()));
        assert!(record.complete);
        assert!(record.message.is_none());
        assert!(record.retry_at.is_none(), "A cannot attach a retry deadline to B");
        assert_eq!(
            installable_event(app(), &backend.shared, backend.platform, None),
            Some(Event::Installable { app: app().id.into(), installable: true })
        );
        assert!(!backend.paths.manifest().exists());
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn review_inflight_cancel_during_descriptor_response_is_job_local_and_keeps_the_catalog_offer_eligible() {
    for server_error in [false, true] {
        let (_temp, mut backend, requests) = setup();
        let (url, body, _) = selection(&backend, 20);
        let before = selected_nightly(app(), &backend.shared, backend.platform.unwrap()).unwrap();
        let shared = backend.shared.clone();
        let cancel_paths = backend.paths.clone();
        backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), move |_, _| {
            let mut canceller = NativeBackend {
                shared: shared.clone(),
                paths: cancel_paths.clone(),
                http: None,
                source: None,
                platform: None,
                pins: None,
                spawn: Arc::new(|_| panic!("active cancellation must not spawn")),
            };
            canceller.send(Command::Cancel { app: app().id.into() });
            if server_error {
                Err(FeedError { why: "cancelled request returned a limit".into(), throttled: true, retry_after: Some(3600) })
            } else {
                Ok(Some(body.clone()))
            }
        }));
        assert!(backend.start_job(app().id, Work::Install(None)));
        assert_eq!(*requests.lock().unwrap(), [url]);
        assert_eq!(selected_nightly(app(), &backend.shared, backend.platform.unwrap()).unwrap(), before);
        let record = backend.shared.nightly_state.lock().unwrap().record(&nightly_lookup::key(app(), backend.platform.unwrap()));
        assert!(record.complete && record.message.is_none() && record.retry_at.is_none());
        assert!(
            backend
                .shared
                .events
                .lock()
                .unwrap()
                .iter()
                .any(|event| matches!(event, Event::NightlyJobFinished { operation: NightlyOperation::Install, result: Err(why), .. } if why == artcraft_launcher_core::protocol::CANCELLED))
        );
        assert!(!backend.paths.manifest().exists());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn review_inflight_format_change_during_descriptor_response_cannot_invalidate_the_current_format_offer() {
    let (_temp, mut backend, requests) = setup();
    let (url, _) = multi_format_selection(&backend);
    backend.shared.options.lock().unwrap().kinds = vec![PackageKind::AppImage];
    let shared = backend.shared.clone();
    backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), move |_, _| {
        shared.options.lock().unwrap().kinds = vec![PackageKind::TarGz];
        Err(FeedError { why: "old format request was limited".into(), throttled: true, retry_after: Some(3600) })
    }));
    assert!(backend.start_job(app().id, Work::Install(None)));
    assert_eq!(*requests.lock().unwrap(), [url]);
    assert_eq!(selected_nightly(app(), &backend.shared, backend.platform.unwrap()).unwrap().kind, PackageKind::TarGz);
    let record = backend.shared.nightly_state.lock().unwrap().record(&nightly_lookup::key(app(), backend.platform.unwrap()));
    assert!(record.complete && record.retry_at.is_none() && record.message.is_none());
    assert!(!backend.paths.manifest().exists());
}

#[test]
fn review_cached_newer_listing_is_visible_but_cannot_borrow_an_older_records_eligibility() {
    let (_temp, backend, requests) = setup();
    selection(&backend, 20);
    let (feed, _, _) = test_catalog(30);
    backend.shared.events.lock().unwrap().clear();
    backend.replay_nightly_feed(&feed);
    assert!(requests.lock().unwrap().is_empty());
    assert!(backend.shared.events.lock().unwrap().iter().any(|event| matches!(event,
        Event::Latest { app: id, latest: LatestRelease::Found(release), .. } if id == app().id && release.tag.contains(".30.1."))));
    assert_eq!(
        installable_event(app(), &backend.shared, backend.platform, None),
        Some(Event::Installable { app: app().id.into(), installable: false })
    );
    assert!(backend.shared.events.lock().unwrap().iter().all(|event| !matches!(event,
        Event::Installable { app: id, installable: true } if id == app().id)));
    assert!(selected_nightly(app(), &backend.shared, backend.platform.unwrap()).is_err());
    selection(&backend, 30);
    assert!(selected_nightly(app(), &backend.shared, backend.platform.unwrap()).is_ok());
}

#[test]
fn review_catalog_publication_updates_ready_reports_and_preserves_an_unchanged_plan() {
    let (_temp, mut backend, _) = setup();
    let (_, _, first) = selection(&backend, 20);
    let first_asset = listed_nightly_asset(app(), &first, backend.platform.unwrap()).unwrap();
    let first_path = install::download_path(&backend.paths, first_asset);
    std::fs::create_dir_all(first_path.parent().unwrap()).unwrap();
    std::fs::write(&first_path, vec![0; first_asset.size as usize]).unwrap();
    report_partial(app(), &backend.shared, &backend.paths, backend.platform);
    assert_eq!(tests::last_ready(backend.poll()), Some(true));
    let (_, _, second) = selection(&backend, 30);
    assert_eq!(tests::last_ready(backend.poll()), Some(false));
    let second_asset = listed_nightly_asset(app(), &second, backend.platform.unwrap()).unwrap();
    let second_path = install::download_path(&backend.paths, second_asset);
    assert_ne!(first_path, second_path);
    assert_eq!(backend.shared.download_sizes.lock().unwrap()[app().id].target.as_ref().map(|(path, _)| path), Some(&second_path));
    std::fs::write(&second_path, vec![0; second_asset.size as usize]).unwrap();
    report_partial(app(), &backend.shared, &backend.paths, backend.platform);
    assert_eq!(tests::last_ready(backend.poll()), Some(true));
    selection(&backend, 30);
    assert_eq!(tests::last_ready(backend.poll()), Some(true), "identical metadata keeps its ready download");
    finish_nightly_result(
        app(),
        backend.platform.unwrap(),
        0,
        Outcome::NotListed { published_at: crate::now() },
        Origin::ArtCraftApi,
        &backend.shared,
        &backend.paths,
    );
    assert_eq!(tests::last_ready(backend.poll()), Some(false));
    assert!(backend.download_size(app().id).is_none());
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn review_descriptor_deadline_does_not_block_artcraft_refresh_or_get_cleared_by_it() {
    let (_temp, mut backend, requests) = setup();
    let (_, _, release) = selection(&backend, 20);
    backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), |_, _| {
        Err(FeedError { why: "GitHub descriptor limited".into(), throttled: true, retry_after: Some(3600) })
    }));
    assert!(backend.start_job(app().id, Work::Install(None)));
    let key = nightly_lookup::key(app(), backend.platform.unwrap());
    let deadline = backend.shared.nightly_state.lock().unwrap().record(&key).verification_retry(&release.tag, crate::now()).unwrap();
    assert!(backend.shared.nightly_state.lock().unwrap().backoff(crate::now()).is_none());
    assert!(backend.shared.events.lock().unwrap().iter().any(|event| matches!(event,
        Event::NightlyStatus { app: id, status } if id == app().id && status.retry_at.is_none() && status.verification_retry_at == Some(deadline))));
    // The catalog refresh can still run and successfully re-list this exact candidate.
    let other = CraftApp::by_id("filmcraft").unwrap();
    let mut catalog = test_catalog(20).0;
    let mut other_entry = catalog.apps[app().id].clone();
    other_entry.repo = Some(other.repo.into());
    // Synthetic signed-listing metadata is not an install token; FilmCraft would still need
    // its own descriptor verification before any payload request.
    for asset in &mut other_entry.nightly.as_mut().unwrap().assets {
        asset.0 = asset.0.replace(app().name, other.name).replace(app().id, other.id);
        asset.2 = asset.2.replace(app().repo, other.repo).replace(app().name, other.name).replace(app().id, other.id);
    }
    catalog.apps.insert(other.id.into(), other_entry);
    *backend.shared.nightly_catalog_fixture.lock().unwrap() = Some(catalog);
    backend.http = Some(Http::new().unwrap());
    backend.check(true);
    let record = backend.shared.nightly_state.lock().unwrap().record(&key);
    assert!(record.complete);
    assert!(selected_nightly(other, &backend.shared, backend.platform.unwrap()).is_ok(), "another app remains eligible during the descriptor hold");
    assert!(record.status(true).retry_at.is_none());
    assert_eq!(record.status(true).verification_retry_at, Some(deadline));
    assert_eq!(record.verification_retry(&release.tag, crate::now()), Some(deadline));
    assert!(backend.nightly_apps().iter().any(|other| other.id != app().id
        && backend.shared.nightly_state.lock().unwrap().record(&nightly_lookup::key(other, backend.platform.unwrap())).attempted_at.is_some()));
    *backend.shared.nightly_state.lock().unwrap() = nightly_lookup::State::load(&backend.paths);
    assert!(!backend.start_job(app().id, Work::Install(None)), "refresh/restart cannot bypass the active descriptor wait");
    // Exercise actual catalog transport dispatches as well: the GitHub wait is not an ArtCraft throttle.
    requests.lock().unwrap().clear();
    *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::new();
    backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), |url, _| match url {
        CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
        SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
        _ => panic!("catalog refresh contacted GitHub during descriptor backoff"),
    }));
    backend.check(true);
    assert_catalog_only(&requests, "catalog refresh during descriptor backoff");
    assert_eq!(requests.lock().unwrap().len(), 2);
    assert_eq!(backend.shared.nightly_state.lock().unwrap().record(&key).verification_retry(&release.tag, crate::now()), Some(deadline));
}

#[cfg(unix)]
#[test]
fn review_failed_startup_save_does_not_consume_activation_revalidation() {
    let (temp, mut backend, _) = setup();
    selection(&backend, 20);
    let key = nightly_lookup::key(app(), backend.platform.unwrap());
    let now = crate::now();
    // Persist a recent attempt, so only activation override can revalidate it.
    {
        let mut state = backend.shared.nightly_state.lock().unwrap();
        state.begin(std::slice::from_ref(&key), &Default::default(), now, true, true);
        state.attempt(&key, now);
        state.finish();
        state.save(&backend.paths).unwrap();
    }
    *backend.shared.nightly_state.lock().unwrap() = nightly_lookup::State::load(&backend.paths);
    let saved = temp.path().join("saved-checks");
    std::fs::rename(backend.paths.nightly_checks(), &saved).unwrap();
    std::fs::hard_link(&saved, backend.paths.nightly_checks()).unwrap();
    let queued = Arc::new(Mutex::new(Vec::<Box<dyn FnOnce() + Send>>::new()));
    let target = queued.clone();
    backend.spawn = Arc::new(move |task| target.lock().unwrap().push(task));
    backend.check(false);
    assert!(queued.lock().unwrap().is_empty());
    std::fs::remove_file(backend.paths.nightly_checks()).unwrap();
    std::fs::rename(saved, backend.paths.nightly_checks()).unwrap();
    backend.check(false);
    assert_eq!(queued.lock().unwrap().len(), 1, "storage recovery still gets its first catalog attempt");
}

#[test]
fn review_disabled_checks_do_not_replay_or_reverify_the_disk_catalog() {
    let (_temp, mut backend, _) = setup();
    let http = Http::new().unwrap();
    nightly_catalog_with_fetch(&http, &backend.paths, &backend.shared.feed_throttle, &|| true, |url, _| match url {
        CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
        SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
        _ => panic!("unexpected catalog URL"),
    })
    .unwrap();
    backend.shared.options.lock().unwrap().nightly_enabled = false;
    backend.shared.events.lock().unwrap().clear();
    backend.check(true);
    assert!(backend.poll().is_empty(), "cache replay happens at activation, not each check dispatch");
}

#[test]
fn review_legacy_github_hold_allows_manual_and_scheduled_catalog_after_load_or_repair() {
    for repair in [false, true] {
        for manual in [false, true] {
            let (_temp, mut backend, requests) = setup();
            let now = crate::now();
            std::fs::create_dir_all(&backend.paths.data).unwrap();
            let fixture = nightly_lookup::tests::legacy_scheduling_fixture(now - 1);
            let state = if repair {
                std::fs::write(backend.paths.nightly_checks(), b"old metadata needing repair").unwrap();
                let blocked = nightly_lookup::State::load(&backend.paths);
                std::fs::write(backend.paths.nightly_checks(), &fixture).unwrap();
                blocked
            } else {
                std::fs::write(backend.paths.nightly_checks(), &fixture).unwrap();
                nightly_lookup::State::load(&backend.paths)
            };
            *backend.shared.nightly_state.lock().unwrap() = state;
            backend.http = Some(Http::new().unwrap().without_token().with_test_transport(requests.clone(), |url, _| match url {
                CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
                SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
                _ => panic!("legacy upgrade contacted GitHub: {url}"),
            }));
            backend.check_nightly_at(manual, now);
            assert_catalog_only(&requests, &format!("legacy upgrade repair={repair} manual={manual}"));
            let record = backend.shared.nightly_state.lock().unwrap().record(&nightly_lookup::key(app(), backend.platform.unwrap()));
            assert_eq!(record.attempted_at, Some(now), "the recent legacy app must join the activation refresh, including after repaired reread");
            assert!(record.status(false).retry_at.is_none());
        }
    }
}

#[test]
fn review_legacy_migration_preserves_the_independent_persisted_artcraft_throttle() {
    let (_temp, mut backend, requests) = setup();
    *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::load(&backend.paths.feed_throttle(), crate::now());
    backend.http = Some(Http::new().unwrap().without_token().with_test_transport(requests.clone(), |url, _| {
        assert_eq!(url, CATALOG_URL);
        Err(FeedError { why: "ArtCraft HTTP 429".into(), throttled: true, retry_after: Some(3600) })
    }));
    backend.check(true);
    assert_catalog_only(&requests, "ArtCraft throttle before legacy migration");
    let throttle_bytes = std::fs::read(backend.paths.feed_throttle()).unwrap();
    let now = crate::now();
    std::fs::write(backend.paths.nightly_checks(), nightly_lookup::tests::legacy_scheduling_fixture(now - 1)).unwrap();
    *backend.shared.nightly_state.lock().unwrap() = nightly_lookup::State::load(&backend.paths);
    *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::load(&backend.paths.feed_throttle(), now);
    assert!(backend.shared.feed_throttle.lock().unwrap().wait(now) > 0);
    requests.lock().unwrap().clear();
    backend.check(true);
    assert!(requests.lock().unwrap().is_empty(), "a real persisted ArtCraft throttle still prevents transport");
    assert!(backend.shared.feed_throttle.lock().unwrap().wait(crate::now()) > 0);
    assert_eq!(std::fs::read(backend.paths.feed_throttle()).unwrap(), throttle_bytes);
}

#[test]
fn review_cached_catalog_status_and_admission_share_the_source_expiry_without_an_eager_token() {
    let (_temp, backend, requests) = setup();
    selection(&backend, 20);
    let now = crate::now();
    let mut catalog = test_catalog(20).0;
    let reconciled = now - 2 * 60 * 60 + 10 * 60;
    let row = catalog.apps.get_mut(app().id).unwrap().nightly.as_mut().unwrap();
    row.reconciled_at = Some(reconciled);
    row.published_at = Some(reconciled - 1);
    backend.shared.events.lock().unwrap().clear();
    backend.replay_nightly_feed(&catalog);
    let events = backend.shared.events.lock().unwrap();
    assert!(events.iter().any(|event| matches!(event, Event::Installable { app: id, installable: true } if id == app().id)));
    let status = events
        .iter()
        .find_map(|event| match event {
            Event::NightlyStatus { app: id, status } if id == app().id => Some(status.clone()),
            _ => None,
        })
        .unwrap();
    drop(events);
    let until = status.valid_until.unwrap();
    assert!(status.current_verified_at(until).is_some(), "the last source-valid second remains eligible");
    assert!(status.current_verified_at(until + 1).is_none(), "the UI expires without waiting for another event");
    assert!(status.current_verified_at(status.verified_at.unwrap() - 1).is_none(), "rollback cannot promote future metadata");
    let platform = backend.platform.unwrap();
    let state = backend.shared.nightly_state.lock().unwrap();
    let key = nightly_lookup::key(app(), platform);
    assert_eq!(status.verified_at, state.record(&key).verified_at, "source expiry must not rewrite the last completed lookup time");
    assert!(status.verified_at.is_some_and(|at| at > reconciled));
    assert!(state.fresh_build(&key, until + 1), "recent lookup completion alone would still look current");
    assert!(nightly_offer_ready(app(), &backend.shared, platform, &state, until));
    assert!(!nightly_offer_ready(app(), &backend.shared, platform, &state, until + 1));
    assert!(backend.shared.nightly_verified.lock().unwrap().is_empty(), "a cached listing is not an eager GitHub install token");
    assert!(requests.lock().unwrap().is_empty());
}

#[test]
fn review_integration_activation_replay_keeps_a_conflicting_cached_listing_visible_until_reconciled() {
    for has_listing in [false, true] {
        let (_temp, mut backend, requests) = setup();
        let platform = backend.platform.unwrap();
        let now = crate::now();
        let key = nightly_lookup::key(app(), platform);
        finish_nightly_result(
            app(),
            platform,
            0,
            Outcome::NotListed { published_at: now - 60 },
            Origin::ArtCraftApi,
            &backend.shared,
            &backend.paths,
        );
        *backend.shared.nightly_state.lock().unwrap() = nightly_lookup::State::load(&backend.paths);
        let mut catalog = test_catalog(20).0;
        let expected_tag = nightly_lookup::catalog_listing(&catalog, app(), None).unwrap().release.tag;
        if !has_listing {
            catalog.apps.get_mut(app().id).unwrap().nightly = None;
        }
        backend.poll();
        // The production activation order: signed cache first, persisted scheduling status next.
        backend.replay_nightly_feed(&catalog);
        backend.replay_nightly_status(|| now);
        let events = backend.poll();
        let latest = events
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::Latest { app: id, latest, .. } if id == app().id => Some(latest),
                _ => None,
            })
            .unwrap();
        let status = events
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::NightlyStatus { app: id, status } if id == app().id => Some(status),
                _ => None,
            })
            .unwrap();
        if has_listing {
            assert!(
                matches!(latest, LatestRelease::Found(release) if release.tag == expected_tag),
                "status replay must retain the signed cached card as Last seen, not overwrite it with an older absence: {events:?}"
            );
            assert!(status.stale && status.current_verified_at(now).is_none());
            assert!(!events.iter().any(|event| matches!(event, Event::Latest { app: id, latest: LatestRelease::None, .. } if id == app().id)));
        } else {
            assert!(matches!(latest, LatestRelease::None), "an authoritative matching absence must still replay");
            assert!(!status.stale && status.current_verified_at(now).is_some());
        }
        assert!(!events.iter().any(|event| matches!(event, Event::Installable { app: id, installable: true } if id == app().id)));
        assert!(!nightly_offer_ready(app(), &backend.shared, platform, &backend.shared.nightly_state.lock().unwrap(), now));
        assert_eq!(backend.shared.nightly_state.lock().unwrap().record(&key).verified_at, Some(now - 60));
        if has_listing {
            let listing = backend.shared.nightly_listings.lock().unwrap()[app().id].clone();
            finish_nightly_result(app(), platform, 0, Outcome::Listed(Box::new(listing)), Origin::ArtCraftApi, &backend.shared, &backend.paths);
            backend.replay_nightly_status(crate::now);
            let reconciled = backend.poll();
            assert!(reconciled.iter().any(|event| matches!(event, Event::Installable { app: id, installable: true } if id == app().id)));
            assert!(
                reconciled
                    .iter()
                    .rev()
                    .find_map(|event| match event {
                        Event::NightlyStatus { app: id, status } if id == app().id => Some(!status.stale),
                        _ => None,
                    })
                    .unwrap()
            );
            assert!(nightly_offer_ready(app(), &backend.shared, platform, &backend.shared.nightly_state.lock().unwrap(), crate::now()));
        }
        assert!(backend.shared.nightly_verified.lock().unwrap().is_empty(), "reconciliation must not mint an eager GitHub token");
        assert!(requests.lock().unwrap().is_empty(), "activation replay never fetches a descriptor or payload");
    }
}

#[test]
fn review_integration_refused_install_click_is_typed_and_starts_no_download() {
    let (_temp, mut backend, requests) = setup();
    selection(&backend, 20);
    backend.shared.nightly_listings.lock().unwrap().clear();
    backend.poll();
    let spawned = Arc::new(AtomicUsize::new(0));
    let spawned_jobs = spawned.clone();
    backend.spawn = Arc::new(move |_| {
        spawned_jobs.fetch_add(1, Ordering::SeqCst);
    });
    backend.http = Some(Http::new().unwrap().without_token().with_test_transport(requests.clone(), |url, _| panic!("refused click fetched {url}")));
    backend.send(Command::Install { app: app().id.into() });
    let events = backend.poll();
    assert!(
        events.iter().any(|event| matches!(event,
            Event::NightlyJobRefused { app: id, operation: artcraft_launcher_core::protocol::NightlyOperation::Install, error }
            if id == app().id && error.contains("Refresh")
        )),
        "a refused click must reach the Nightly UI's visible feedback path: {events:?}"
    );
    assert!(!events.iter().any(|event| matches!(event, Event::JobFinished { .. })), "the Nightly UI ignores generic completion");
    assert_eq!(spawned.load(Ordering::SeqCst), 0);
    assert!(!backend.has_active_jobs());
    assert!(requests.lock().unwrap().is_empty());
}

fn app_events<'a>(events: &'a [Event]) -> impl DoubleEndedIterator<Item = &'a Event> + 'a {
    events.iter().filter(|event| match event {
        Event::Installable { app: id, .. } | Event::Latest { app: id, .. } | Event::NightlyStatus { app: id, .. } => id == app().id,
        Event::NightlyJobFinished { app: id, .. } | Event::NightlyJobRefused { app: id, .. } => id == app().id,
        _ => false,
    })
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn review_followup_install_rechecks_the_selection_after_its_download_turn() {
    let (_temp, mut backend, requests) = setup();
    let (descriptor_url, body, _) = selection(&backend, 20);
    let expected = descriptor_url.clone();
    backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), move |url, _| {
        if url == expected { Ok(Some(body.clone())) } else { Err(FeedError::failed("payload intercepted")) }
    }));
    let shared = backend.shared.clone();
    let paths = backend.paths.clone();
    let platform = backend.platform.unwrap();
    // The catalog publishes another build while this job waits in the download line.
    crate::install::REVIEW_AFTER_DOWNLOAD_TURN.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            let listing = nightly_lookup::catalog_listing(&test_catalog(30).0, app(), None).unwrap();
            let generation = shared.nightly_state.lock().unwrap().generation;
            finish_nightly_result(app(), platform, generation, Outcome::Listed(Box::new(listing)), Origin::ArtCraftApi, &shared, &paths);
        }));
    });
    assert!(backend.start_job(app().id, Work::Install(None)));
    assert!(crate::install::REVIEW_AFTER_DOWNLOAD_TURN.with(|hook| hook.borrow().is_none()), "the job reached its download turn");
    assert_eq!(*requests.lock().unwrap(), [descriptor_url], "a superseded package must not be requested after the turn");
    assert!(!backend.paths.manifest().exists());
    assert!(backend.shared.events.lock().unwrap().iter().any(|event| matches!(event,
        Event::NightlyJobFinished { operation: NightlyOperation::Install, result: Err(why), .. } if why.contains("changed"))));
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn review_followup_descriptor_failure_updates_the_build_status_without_a_catalog_failure() {
    let (_temp, mut backend, requests) = setup();
    selection(&backend, 20);
    backend.poll();
    backend.http =
        Some(Http::new().unwrap().with_test_transport(requests.clone(), |_, _| {
            Err(FeedError { why: "descriptor limited".into(), throttled: true, retry_after: Some(3600) })
        }));
    assert!(backend.start_job(app().id, Work::Install(None)));
    assert_eq!(requests.lock().unwrap().len(), 1);
    let events = backend.poll();
    let now = crate::now();
    assert!(app_events(&events).any(|event| matches!(event, Event::NightlyJobFinished { operation: NightlyOperation::Install, result: Err(_), .. })));
    // The build's own status carries the server's wait (a genuine Retry-After is a time hold, so no
    // failure message is recorded against the still-current listing).
    assert!(app_events(&events).any(|event| matches!(event,
        Event::NightlyStatus { status, .. } if status.verification_retry_at.is_some_and(|until| until > now))));
    assert!(
        !app_events(&events).any(|event| matches!(event, Event::Latest { latest: LatestRelease::Failed(_), .. })),
        "an install's descriptor verification is not a catalog check failure: {events:?}"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn review_followup_verification_wait_is_a_time_hold_not_package_ineligibility() {
    let (_temp, mut backend, requests) = setup();
    let (_, _, release) = selection(&backend, 20);
    backend.http =
        Some(Http::new().unwrap().with_test_transport(requests.clone(), |_, _| {
            Err(FeedError { why: "descriptor limited".into(), throttled: true, retry_after: Some(3600) })
        }));
    assert!(backend.start_job(app().id, Work::Install(None)));
    let key = nightly_lookup::key(app(), backend.platform.unwrap());
    let deadline = backend.shared.nightly_state.lock().unwrap().record(&key).verification_retry(&release.tag, crate::now()).unwrap();
    backend.poll();
    // Refresh re-lists the same exact build while its descriptor wait is still active.
    selection(&backend, 20);
    let events = backend.poll();
    let installable = app_events(&events).rev().find_map(|event| match event {
        Event::Installable { installable, .. } => Some(*installable),
        _ => None,
    });
    let status = app_events(&events)
        .rev()
        .find_map(|event| match event {
            Event::NightlyStatus { status, .. } => Some(status.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        installable,
        Some(true),
        "package eligibility must survive the wait, so the UI can offer Install when it ends without another event: {events:?}"
    );
    assert_eq!(status.verification_retry_at, Some(deadline), "the time-based hold is published separately");
    assert!(status.current_verified_at(crate::now()).is_some());
    assert!(!backend.start_job(app().id, Work::Install(None)), "Native admission still applies the wait");
    assert_eq!(requests.lock().unwrap().len(), 1);
}

#[test]
fn review_followup_status_carries_the_listing_reconciliation_as_its_lower_bound() {
    let (_temp, backend, _) = setup();
    selection(&backend, 20);
    let now = crate::now();
    // A later signed cache reconciled this same build after the last completed check.
    backend.shared.nightly_listings.lock().unwrap().get_mut(app().id).unwrap().reconciled_at = now + 300;
    let platform = backend.platform.unwrap();
    let state = backend.shared.nightly_state.lock().unwrap();
    let status = nightly_status_with_state(app(), &backend.shared, platform, &state, true, now + 400);
    assert!(status.current_verified_at(now + 400).is_some());
    assert!(!nightly_offer_ready(app(), &backend.shared, platform, &state, now + 100), "Native refuses before the reconciliation");
    assert!(status.current_verified_at(now + 100).is_none(), "after clock rollback the UI must agree with Native admission");
}

#[test]
fn review_followup_held_catalog_request_spends_no_turn_or_activation_revalidation() {
    for cached in [false, true] {
        let (_temp, mut backend, requests) = setup();
        backend.http = Some(Http::new().unwrap().without_token().with_test_transport(requests.clone(), |url, _| match url {
            CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
            SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
            _ => panic!("catalog check contacted GitHub: {url}"),
        }));
        let now = crate::now();
        let platform = backend.platform.unwrap();
        let keys: Vec<_> = backend.nightly_apps().iter().map(|app| nightly_lookup::key(app, platform)).collect();
        if cached {
            backend.check(false);
            assert_eq!(requests.lock().unwrap().len(), 2);
            requests.lock().unwrap().clear();
            // A new process: activation revalidation is pending again.
            *backend.shared.nightly_state.lock().unwrap() = nightly_lookup::State::load(&backend.paths);
        }
        let attempts = |backend: &NativeBackend| -> Vec<_> {
            let state = backend.shared.nightly_state.lock().unwrap();
            keys.iter().map(|key| state.record(key).attempted_at).collect()
        };
        let before = attempts(&backend);
        std::fs::create_dir_all(backend.paths.feed_throttle().parent().unwrap()).unwrap();
        std::fs::write(backend.paths.feed_throttle(), serde_json::json!({ "not_before": now + 3600, "failures": 1, "throttles": 0 }).to_string())
            .unwrap();
        *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::load(&backend.paths.feed_throttle(), now);
        backend.poll();
        backend.check_nightly_at(false, now + 10);
        assert!(requests.lock().unwrap().is_empty(), "the ArtCraft throttle holds the request");
        assert_eq!(attempts(&backend), before, "cached={cached}: a request that was never sent costs no app its turn");
        let events = backend.poll();
        assert!(
            !events.iter().any(|event| matches!(event, Event::Latest { latest: LatestRelease::Failed(_), .. })),
            "cached={cached}: a held request is not a failed request: {events:?}"
        );
        // Once the hold ends, the next scheduled check asks ArtCraft.
        *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::new();
        backend.check_nightly_at(false, now + 3700);
        assert_catalog_only(&requests, &format!("first scheduled check after a hold (cached={cached})"));
    }
}

#[test]
fn review_followup_expired_uninstalled_offer_is_revalidated_before_its_cadence() {
    let (_temp, mut backend, requests) = setup();
    let platform = backend.platform.unwrap();
    let now = crate::now();
    let reconciled = now - 2 * 60 * 60 - 120;
    let checked = reconciled + 60;
    let mut feed = test_catalog(20).0;
    let row = feed.apps.get_mut(app().id).unwrap().nightly.as_mut().unwrap();
    row.reconciled_at = Some(reconciled);
    row.published_at = Some(reconciled - 1);
    let listing = nightly_lookup::catalog_listing(&feed, app(), None).unwrap();
    let keys: Vec<_> = backend.nightly_apps().iter().map(|app| nightly_lookup::key(app, platform)).collect();
    let key = nightly_lookup::key(app(), platform);
    {
        let mut state = backend.shared.nightly_state.lock().unwrap();
        let mut chosen = state.begin(&keys, &Default::default(), checked, false, true);
        chosen.sort();
        let mut expected = keys.clone();
        expected.sort();
        assert_eq!(chosen, expected);
        // A completed prior catalog sweep: activation revalidation is already spent.
        let generation = state.generation;
        state.catalog_started(generation);
        for key in &keys {
            state.attempt(key, checked);
        }
        state.outcome(&key, checked, &Outcome::Listed(Box::new(listing.clone())));
        state.finish();
    }
    backend.shared.nightly_listings.lock().unwrap().insert(app().id.into(), listing);
    backend.http = Some(Http::new().unwrap().without_token().with_test_transport(requests.clone(), |url, _| match url {
        CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
        SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
        _ => panic!("catalog check contacted GitHub: {url}"),
    }));
    *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::new();
    // Well inside the six-hour uninstalled cadence, but after the signed offer expired.
    backend.check(false);
    assert_catalog_only(&requests, "scheduled revalidation of an expired uninstalled offer");
    assert!(backend.shared.nightly_state.lock().unwrap().record(&key).attempted_at.is_some_and(|at| at > checked));
}

fn last_for_app(events: &[Event]) -> (Option<bool>, Option<artcraft_launcher_core::protocol::NightlyStatus>) {
    let installable = app_events(events).rev().find_map(|event| match event {
        Event::Installable { installable, .. } => Some(*installable),
        _ => None,
    });
    let status = app_events(events).rev().find_map(|event| match event {
        Event::NightlyStatus { status, .. } => Some(status.clone()),
        _ => None,
    });
    (installable, status)
}

#[test]
fn review_followup_held_catalog_deadline_reaches_check_completion_and_gates_automatic_sweeps() {
    let (_temp, mut backend, requests) = setup();
    backend.http = Some(Http::new().unwrap().without_token().with_test_transport(requests.clone(), |url, _| match url {
        CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
        SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
        _ => panic!("catalog check contacted GitHub: {url}"),
    }));
    let now = crate::now();
    let deadline = now + 3600;
    std::fs::create_dir_all(backend.paths.feed_throttle().parent().unwrap()).unwrap();
    std::fs::write(backend.paths.feed_throttle(), serde_json::json!({ "not_before": deadline, "failures": 1, "throttles": 0 }).to_string()).unwrap();
    *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::load(&backend.paths.feed_throttle(), now);
    backend.check_nightly_at(false, now);
    let events = backend.poll();
    let finished = events.iter().find_map(|event| match event {
        Event::CheckFinished { rate_limited_until, .. } => Some(*rate_limited_until),
        _ => None,
    });
    assert_eq!(finished, Some(Some(deadline)), "the held sweep says when the catalog may be asked: {events:?}");
    let platform = backend.platform.unwrap();
    for app in backend.nightly_apps() {
        let status = nightly_status_with_state(&app, &backend.shared, platform, &backend.shared.nightly_state.lock().unwrap(), true, now);
        assert!(status.retry_at.is_none() && status.verification_retry_at.is_none(), "the hold is a catalog deadline only, not a stored retry");
    }
    // Before the deadline an automatic check starts no sweep at all; at it, one sweep asks ArtCraft.
    *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::new();
    backend.check_nightly_at(false, deadline - 1);
    assert!(requests.lock().unwrap().is_empty());
    assert!(!backend.poll().iter().any(|event| matches!(event, Event::CheckStarted)), "no early automatic sweep");
    backend.check_nightly_at(false, deadline);
    assert_catalog_only(&requests, "the first automatic check at the hold's deadline");
    assert_eq!(requests.lock().unwrap().len(), 2);
}

#[test]
fn manual_check_clears_earlier_catalog_hold_when_fetch_succeeds() {
    let (_temp, mut backend, requests) = setup();
    backend.http = Some(Http::new().unwrap().without_token().with_test_transport(requests.clone(), |url, _| match url {
        CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
        SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
        _ => panic!("catalog check contacted GitHub: {url}"),
    }));
    let now = crate::now();
    let deadline = now + 3600;
    std::fs::create_dir_all(backend.paths.feed_throttle().parent().unwrap()).unwrap();
    std::fs::write(backend.paths.feed_throttle(), serde_json::json!({ "not_before": deadline, "failures": 1, "throttles": 0 }).to_string()).unwrap();
    *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::load(&backend.paths.feed_throttle(), now);
    backend.check_nightly_at(false, now);
    let _ = backend.poll();

    // Once the throttle itself allows a fetch again, a manual check before `deadline` succeeds
    // and clears the stale catalog hold from CheckFinished.
    *backend.shared.feed_throttle.lock().unwrap() = FeedThrottle::new();
    backend.check_nightly_at(true, now + 10);
    let events = backend.poll();
    let finished = events.iter().find_map(|event| match event {
        Event::CheckFinished { rate_limited_until, .. } => Some(*rate_limited_until),
        _ => None,
    });
    assert_eq!(finished, Some(None), "a successful manual check must clear an earlier catalog hold: {events:?}");
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn review_followup_install_offer_must_be_the_build_the_card_showed() {
    let (_temp, mut backend, requests) = setup();
    let (_, _, shown) = selection(&backend, 20);
    // Same tag, one package checksum changed by a later signed publication.
    let mut same_tag = shown.clone();
    same_tag.assets[0].sha256 = Some("c".repeat(64));
    for current in [Some(30), None] {
        let (_temp, mut backend, requests) = setup();
        selection(&backend, 20);
        match current {
            Some(run) => {
                selection(&backend, run);
            }
            None => {
                let mut listing = backend.shared.nightly_listings.lock().unwrap()[app().id].clone();
                listing.release = same_tag.clone();
                let generation = backend.shared.nightly_state.lock().unwrap().generation;
                finish_nightly_result(
                    app(),
                    backend.platform.unwrap(),
                    generation,
                    Outcome::Listed(Box::new(listing)),
                    Origin::ArtCraftApi,
                    &backend.shared,
                    &backend.paths,
                );
            }
        }
        backend.poll();
        backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), |url, _| panic!("a refused offer fetched {url}")));
        backend.send(Command::InstallOffer { app: app().id.into(), offer: Box::new(shown.clone()) });
        let events = backend.poll();
        assert!(
            events.iter().any(|event| matches!(event,
                Event::NightlyJobRefused { app: id, operation: NightlyOperation::Install, error } if id == app().id && error.contains("changed after it was shown"))),
            "the shown build must be refused visibly once the offer changed: {events:?}"
        );
        assert!(!events.iter().any(|event| matches!(event, Event::JobFinished { .. } | Event::NightlyJobFinished { .. } | Event::Progress { .. })));
        assert!(!backend.has_active_jobs(), "nothing is reserved");
        assert!(requests.lock().unwrap().is_empty(), "no descriptor or package request");
    }
    // The exact current offer proceeds to its own descriptor, then its package.
    let (descriptor_url, body, current) = selection(&backend, 30);
    let payload = listed_nightly_asset(app(), &current, backend.platform.unwrap()).unwrap().url.clone();
    let expected = descriptor_url.clone();
    backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), move |url, _| {
        assert_eq!(url, expected);
        Ok(Some(body.clone()))
    }));
    backend.send(Command::InstallOffer { app: app().id.into(), offer: Box::new(current) });
    assert_eq!(*requests.lock().unwrap(), [descriptor_url, payload]);
    // The app-only command keeps its meaning for headless callers.
    assert!(backend.shared.events.lock().unwrap().iter().all(|event| !matches!(event, Event::NightlyJobRefused { .. })));
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn review_followup_server_retry_after_keeps_the_current_offer_and_the_next_click_verifies_again() {
    let (_temp, mut backend, requests) = setup();
    let (descriptor_url, _, release) = selection(&backend, 20);
    backend.poll();
    backend.http =
        Some(Http::new().unwrap().with_test_transport(requests.clone(), |_, _| {
            Err(FeedError { why: "descriptor limited".into(), throttled: true, retry_after: Some(600) })
        }));
    assert!(backend.start_job(app().id, Work::Install(None)));
    let events = backend.poll();
    let now = crate::now();
    let (installable, status) = last_for_app(&events);
    let status = status.unwrap();
    // No catalog refresh in between: the producer itself keeps the offer current and eligible.
    assert_eq!(installable, Some(true), "a genuine Retry-After is a time hold, not ineligibility: {events:?}");
    assert!(!status.stale && status.current_verified_at(now).is_some(), "{status:?}");
    let deadline = status.verification_retry_at.unwrap();
    assert!(deadline > now);
    assert!(!backend.start_job(app().id, Work::Install(None)), "admission holds the build until its deadline");
    assert_eq!(requests.lock().unwrap().as_slice(), std::slice::from_ref(&descriptor_url));
    // Native's time passes the deadline (the stored deadline is moved into the past).
    let mut saved: serde_json::Value = serde_json::from_slice(&std::fs::read(backend.paths.nightly_checks()).unwrap()).unwrap();
    let key = nightly_lookup::key(app(), backend.platform.unwrap());
    saved["records"][&key]["verification"]["until"] = serde_json::json!(now - 1);
    std::fs::write(backend.paths.nightly_checks(), serde_json::to_vec(&saved).unwrap()).unwrap();
    *backend.shared.nightly_state.lock().unwrap() = nightly_lookup::State::load(&backend.paths);
    assert_eq!(backend.shared.nightly_state.lock().unwrap().record(&key).tag.as_deref(), Some(release.tag.as_str()));
    assert!(backend.start_job(app().id, Work::Install(None)), "the same offer is admitted once the wait is over");
    assert_eq!(*requests.lock().unwrap(), [descriptor_url.clone(), descriptor_url], "the next click verifies the descriptor again");
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn review_followup_other_verification_failures_and_storage_failure_stay_blocked() {
    for case in ["malformed", "storage", "expired"] {
        let (_temp, mut backend, requests) = setup();
        selection(&backend, 20);
        backend.poll();
        let limited = case != "malformed";
        backend.http = Some(Http::new().unwrap().with_test_transport(requests.clone(), move |_, _| {
            if limited {
                Err(FeedError { why: "descriptor limited".into(), throttled: true, retry_after: Some(600) })
            } else {
                Ok(Some(b"{}".to_vec()))
            }
        }));
        if case == "storage" {
            // A second link makes the scheduling file refuse writes, so the result cannot be persisted.
            std::fs::hard_link(backend.paths.nightly_checks(), backend.paths.data.join("extra-link")).unwrap();
        }
        assert!(backend.start_job(app().id, Work::Install(None)));
        if case == "expired" {
            backend.shared.nightly_listings.lock().unwrap().get_mut(app().id).unwrap().reconciled_at = crate::now() - 3 * 3600;
            report_installable(app(), &backend.shared, backend.platform);
        }
        let events = backend.poll();
        let (installable, status) = last_for_app(&events);
        assert_eq!(installable, Some(false), "{case}: {events:?}");
        if case != "expired" {
            assert!(status.unwrap().stale, "{case}");
        }
    }
}

#[test]
fn check_nightly_replays_cached_offer_when_nothing_is_due() {
    // Part 1: fresh offer replay when nothing is due (uses `test_catalog` so `reconciled_at` is
    // always fresh regardless of `BUILD_CATALOG_TOML` age in cached builds).
    {
        let (_temp, mut backend, _requests) = setup();
        let (feed, _, _) = test_catalog(40);
        *backend.shared.nightly_catalog_fixture.lock().unwrap() = Some(feed);
        backend.http = Some(Http::new().unwrap());
        backend.check(false);
        let initial = backend.poll();
        assert!(
            initial.iter().any(|event| matches!(event, Event::Latest { app: id, latest: LatestRelease::Found(_), .. } if id == app().id)),
            "cold sweep should publish a fresh listing: {initial:?}"
        );

        // Second check while schedule is fresh must not start a new sweep, yet must replay the
        // installable offer so a newly synced UI roster receives Latest(Found) and Installable(true).
        backend.check(false);
        let replayed = backend.poll();
        assert!(!replayed.iter().any(|event| matches!(event, Event::CheckStarted)), "fresh schedule must not start another sweep: {replayed:?}");
        assert!(
            replayed.iter().any(|event| matches!(event, Event::Latest { app: id, latest: LatestRelease::Found(_), .. } if id == app().id)),
            "expected cached Nightly offer replay when nothing is due: {replayed:?}"
        );
        let (installable, status) = last_for_app(&replayed);
        assert_eq!(installable, Some(true), "{replayed:?}");
        assert!(status.is_some_and(|s| !s.stale && s.current_verified_at(crate::now()).is_some()), "{replayed:?}");
    }

    // Part 2: signed disk-cache recovery when in-memory `latest` and `nightly_listings` are empty
    // (e.g. after a restart whose startup `replay_cache` ran before `hosted_catalog` activated the app).
    let (_temp, mut backend, requests) = setup();
    backend.http = Some(Http::new().unwrap().without_token().with_test_transport(requests.clone(), move |url, _| match url {
        CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
        SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
        _ => panic!("background transport asked GitHub: {url}"),
    }));
    backend.check(false);
    let initial = backend.poll();
    assert!(
        initial.iter().any(|event| matches!(event, Event::Latest { app: id, latest: LatestRelease::Found(_), .. } if id == app().id)),
        "cold sweep should publish a signed catalog listing: {initial:?}"
    );
    requests.lock().unwrap().clear();

    backend.shared.latest.lock().unwrap().remove(app().id);
    backend.shared.nightly_listings.lock().unwrap().remove(app().id);
    backend.check(false);
    assert!(requests.lock().unwrap().is_empty(), "fresh schedule must not hit the network again");
    let replayed = backend.poll();
    assert!(!replayed.iter().any(|event| matches!(event, Event::CheckStarted)), "fresh schedule must not start another sweep: {replayed:?}");
    assert!(
        replayed.iter().any(|event| matches!(event, Event::Latest { app: id, latest: LatestRelease::Found(_), .. } if id == app().id)),
        "expected signed disk cache replay when nothing is due: {replayed:?}"
    );
    assert!(backend.shared.latest.lock().unwrap().contains_key(app().id));
    assert!(backend.shared.nightly_listings.lock().unwrap().contains_key(app().id));
    let (installable, status) = last_for_app(&replayed);
    assert!(installable.is_some(), "{replayed:?}");
    assert!(status.is_some_and(|s| s.attempted_at.is_some()), "{replayed:?}");
}

#[test]
fn detect_nightly_records_reruns_when_requested_during_in_flight_pass() {
    let (_temp, mut backend, _requests) = setup();
    // First: a request while `detecting` is already set records `detect_pending` instead of being dropped.
    backend.shared.detecting.store(true, Ordering::SeqCst);
    backend.detect_nightly_records();
    assert!(backend.shared.detect_pending.load(Ordering::SeqCst));
    backend.shared.detecting.store(false, Ordering::SeqCst);
    backend.shared.detect_pending.store(false, Ordering::SeqCst);

    // Second: a Detect arriving mid-pass (e.g. from Event::CatalogUpdated) queues one follow-up pass.
    let passes = Arc::new(AtomicUsize::new(0));
    let passes_hook = passes.clone();
    let shared_hook = backend.shared.clone();
    *backend.shared.nightly_detection_observer.lock().unwrap() = Some(Box::new(move |_| {
        if passes_hook.fetch_add(1, Ordering::SeqCst) == 0 {
            shared_hook.detect_pending.store(true, Ordering::SeqCst);
        }
    }));
    backend.detect_nightly_records();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut detected_count = 0usize;
    while std::time::Instant::now() < deadline {
        for event in backend.poll() {
            if matches!(event, Event::Detected { app: id, .. } if id == app().id) {
                detected_count += 1;
            }
        }
        if detected_count >= 2 && !backend.shared.detecting.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(passes.load(Ordering::SeqCst), 1, "observer fired on the first pass");
    assert!(detected_count >= 2, "expected a second detection pass for queued Detect, got {detected_count}");
    assert!(!backend.shared.detecting.load(Ordering::SeqCst));
    assert!(!backend.shared.detect_pending.load(Ordering::SeqCst));
}
