#![cfg_attr(not(any(target_os = "linux", target_os = "macos", target_os = "windows")), allow(dead_code))] // Helpers for tests that run only where Nightly installs are staged.
use super::*;
use crate::nightly_lookup::{self, Outcome};

fn fixture() -> (tempfile::TempDir, Arc<Shared>, Paths, Platform) {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    let mut shared = tests::shared();
    shared.channel = artcraft_launcher_core::nightly::InstallChannel::Nightly;
    shared.options.lock().unwrap().nightly_enabled = true;
    (temp, Arc::new(shared), paths, Platform { os: Os::Linux, arch: artcraft_launcher_core::Arch::X64 })
}
fn app() -> &'static CraftApp {
    CraftApp::by_id("photocraft").unwrap()
}
fn complete(shared: &Shared, paths: &Paths, platform: Platform, run: u64) {
    let key = nightly_lookup::key(app(), platform);
    let now = crate::now();
    {
        let mut state = shared.nightly_state.lock().unwrap();
        state.begin(std::slice::from_ref(&key), &Default::default(), now, true, true);
        state.attempt(&key, now);
    }
    finish_nightly_result(app(), platform, 0, Outcome::Verified(Box::new(nightly_lookup::tests::verified(run))), Origin::GitHub, shared, paths);
    shared.nightly_state.lock().unwrap().finish();
}
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))] // A Nightly install plan is staged only there.
#[test]
fn selection_ui_and_install_gate_agree_and_failed_refresh_retains_stale_success() {
    let (_temp, shared, paths, platform) = fixture();
    complete(&shared, &paths, platform, 20);
    assert_eq!(installable_event(app(), &shared, Some(platform), None), Some(Event::Installable { app: "photocraft".into(), installable: true }));
    assert!(nightly_install_plan(app(), &shared, &paths, Some(platform)).is_ok());
    let key = nightly_lookup::key(app(), platform);
    let verified_at = shared.nightly_state.lock().unwrap().record(&key).verified_at;
    let previous = shared.latest.lock().unwrap().get("photocraft").cloned().unwrap();
    finish_nightly_result(
        app(),
        platform,
        0,
        Outcome::Indeterminate(crate::http::NightlyHttpError { over_budget: false, why: "offline".into(), retry_at: Some(crate::now() + 120) }),
        Origin::GitHub,
        &shared,
        &paths,
    );
    assert_eq!(shared.latest.lock().unwrap().get("photocraft"), Some(&previous));
    assert!(shared.nightly_verified.lock().unwrap().contains_key("photocraft"));
    assert_eq!(shared.nightly_state.lock().unwrap().record(&key).verified_at, verified_at);
    assert!(nightly_install_plan(app(), &shared, &paths, Some(platform)).is_err());
    assert_eq!(installable_event(app(), &shared, Some(platform), None), Some(Event::Installable { app: "photocraft".into(), installable: false }));
}
#[test]
fn later_off_and_off_then_on_drop_older_generation_without_promoting_or_advancing_success() {
    let (_temp, shared, paths, platform) = fixture();
    complete(&shared, &paths, platform, 20);
    let previous = shared.latest.lock().unwrap().get("photocraft").cloned().unwrap();
    let key = nightly_lookup::key(app(), platform);
    let before = shared.nightly_state.lock().unwrap().record(&key).verified_at;
    shared.options.lock().unwrap().nightly_enabled = false;
    shared.nightly_state.lock().unwrap().invalidate();
    finish_nightly_result(app(), platform, 0, Outcome::Verified(Box::new(nightly_lookup::tests::verified(30))), Origin::GitHub, &shared, &paths);
    shared.options.lock().unwrap().nightly_enabled = true;
    shared.nightly_state.lock().unwrap().invalidate();
    finish_nightly_result(app(), platform, 0, Outcome::Verified(Box::new(nightly_lookup::tests::verified(30))), Origin::GitHub, &shared, &paths);
    assert_eq!(shared.latest.lock().unwrap().get("photocraft"), Some(&previous));
    assert_eq!(shared.nightly_state.lock().unwrap().record(&key).verified_at, before);
    assert!(nightly_install_plan(app(), &shared, &paths, Some(platform)).is_err());
}
#[test]
fn an_older_complete_response_does_not_implicitly_regress_the_verified_selection() {
    let (_temp, shared, paths, platform) = fixture();
    complete(&shared, &paths, platform, 20);
    let key = nightly_lookup::key(app(), platform);
    let before = shared.nightly_state.lock().unwrap().record(&key).verified_at;
    finish_nightly_result(app(), platform, 0, Outcome::Verified(Box::new(nightly_lookup::tests::verified(10))), Origin::GitHub, &shared, &paths);
    assert!(shared.latest.lock().unwrap().get("photocraft").unwrap().tag.contains(".20.1."));
    let record = shared.nightly_state.lock().unwrap().record(&key);
    assert_eq!(record.verified_at, before);
    assert!(!record.complete);
    assert!(record.message.unwrap().contains("regress"));
}

#[test]
fn actual_backend_fresh_off_schedules_nothing_and_later_off_cancels_queued_sweep() {
    let (_temp, shared, paths, platform) = fixture();
    shared.options.lock().unwrap().nightly_enabled = false;
    type Task = Box<dyn FnOnce() + Send>;
    let queued: Arc<Mutex<Vec<Task>>> = Arc::new(Mutex::new(Vec::new()));
    let target = queued.clone();
    let mut backend = NativeBackend {
        shared: shared.clone(),
        paths: paths.clone(),
        http: None,
        source: None,
        platform: Some(platform),
        pins: None,
        spawn: Arc::new(move |task| target.lock().unwrap().push(task)),
    };
    backend.check(false);
    backend.check(true);
    assert!(queued.lock().unwrap().is_empty());
    assert!(!paths.nightly_checks().exists());
    backend.send(Command::Configure(BackendOptions { nightly_enabled: true, ..Default::default() }));
    backend.check(true);
    backend.check(false);
    assert_eq!(queued.lock().unwrap().len(), 1, "actual concurrent asks coalesce before spawning");
    backend.send(Command::Configure(BackendOptions::default()));
    let task = queued.lock().unwrap().remove(0);
    task();
    assert!(queued.lock().unwrap().is_empty());
    assert!(shared.nightly_verified.lock().unwrap().is_empty());
    // The signed catalog sweep schedules the whole due roster, but withdrawing consent
    // before the worker starts still prevents every lookup and verified promotion.
    let state = shared.nightly_state.lock().unwrap();
    let attempted: Vec<_> = artcraft_launcher_core::hosted_catalog::apps()
        .iter()
        .filter(|app| app.has_separate_nightly_channel() && app.runs_on(platform.os))
        .filter(|app| state.record(&nightly_lookup::key(app, platform)).attempted_at.is_some())
        .collect();
    assert!(attempted.is_empty(), "unstarted apps do not consume their next check turn");
    assert!(!shared.checking.load(Ordering::SeqCst));
}

#[cfg(unix)]
#[test]
fn failed_attempt_metadata_write_refreshes_stale_ui_state_without_spawning_or_changing_stable_data() {
    let (temp, shared, paths, platform) = fixture();
    complete(&shared, &paths, platform, 20);
    let key = nightly_lookup::key(app(), platform);
    // Age the verified record itself: replay now samples its own clock, not the
    // scheduling request's synthetic future time. A storage refusal must keep this
    // genuinely expired offer visibly stale without changing the stable sentinel.
    {
        let mut state = shared.nightly_state.lock().unwrap();
        state.outcome(&key, crate::now() - nightly_lookup::EVERY, &Outcome::Verified(Box::new(nightly_lookup::tests::verified(20))));
        state.save(&paths).unwrap();
    }
    let before = shared.nightly_state.lock().unwrap().record(&key);
    let sentinel = temp.path().join("stable-sentinel");
    std::fs::write(&sentinel, b"stable data").unwrap();
    std::fs::remove_file(paths.nightly_checks()).unwrap();
    std::fs::hard_link(&sentinel, paths.nightly_checks()).unwrap();
    shared.events.lock().unwrap().clear();
    let spawned = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = spawned.clone();
    let backend = NativeBackend {
        shared: shared.clone(),
        paths: paths.clone(),
        http: None,
        source: None,
        platform: Some(platform),
        pins: None,
        spawn: Arc::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
        }),
    };
    backend.check_nightly_at(true, before.attempted_at.unwrap() + nightly_lookup::EVERY);
    assert_eq!(spawned.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::read(sentinel).unwrap(), b"stable data");
    assert_eq!(shared.nightly_state.lock().unwrap().record(&key).verified_at, before.verified_at);
    let events = shared.events.lock().unwrap();
    assert!(events.iter().any(|event| matches!(event,Event::NightlyStatus{status,..} if status.stale && status.verified_at==before.verified_at)));
    assert!(events.iter().any(|event| matches!(event, Event::Installable { installable: false, .. })));
    assert!(shared.nightly_verified.lock().unwrap().contains_key("photocraft"));
}

#[test]
fn failed_result_save_retains_maximum_known_retry_and_flushes_it_before_admission() {
    let (temp, shared, paths, platform) = fixture();
    complete(&shared, &paths, platform, 20);
    let key = nightly_lookup::key(app(), platform);
    let before = shared.nightly_state.lock().unwrap().record(&key);
    let deadline = before.attempted_at.unwrap() + 3600;
    let saved = temp.path().join("before-result-checks.json");
    std::fs::rename(paths.nightly_checks(), &saved).unwrap();
    std::fs::create_dir(paths.nightly_checks()).unwrap();
    finish_nightly_result(
        app(),
        platform,
        0,
        Outcome::Indeterminate(crate::http::NightlyHttpError { over_budget: false, why: "limited".into(), retry_at: Some(deadline) }),
        Origin::GitHub,
        &shared,
        &paths,
    );
    {
        let mut state = shared.nightly_state.lock().unwrap();
        state.finish();
        state.outcome(
            &key,
            before.attempted_at.unwrap() + 20,
            &Outcome::Indeterminate(crate::http::NightlyHttpError {
                over_budget: false,
                why: "subsequent storage failure".into(),
                retry_at: Some(deadline - 60),
            }),
        );
        let failed = state.record(&key);
        assert_eq!(failed.retry_at, Some(deadline));
        assert_eq!(failed.verified_at, before.verified_at);
        assert_eq!(failed.tag, before.tag);
        assert!(!failed.complete);
    }
    assert!(shared.nightly_verified.lock().unwrap().contains_key("photocraft"));
    assert!(nightly_install_plan(app(), &shared, &paths, Some(platform)).is_err());
    assert!(shared.events.lock().unwrap().iter().any(|event|matches!(event,Event::NightlyStatus{status,..} if status.stale && status.retry_at==Some(deadline) && status.verified_at==before.verified_at)));
    std::fs::remove_dir(paths.nightly_checks()).unwrap();
    std::fs::rename(saved, paths.nightly_checks()).unwrap();
    assert_eq!(nightly_lookup::State::load(&paths).record(&key).retry_at, None, "uncommitted retry is explicitly not durable across process loss");
    let spawned = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = spawned.clone();
    let backend = NativeBackend {
        shared: shared.clone(),
        paths: paths.clone(),
        http: None,
        source: None,
        platform: Some(platform),
        pins: None,
        spawn: Arc::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
        }),
    };
    backend.check_nightly_at(true, before.attempted_at.unwrap() + 60);
    assert_eq!(spawned.load(Ordering::SeqCst), 0, "storage recovery cannot bypass a known server deadline");
    let restored = nightly_lookup::State::load(&paths).record(&key);
    assert_eq!(restored.retry_at, Some(deadline), "recovered storage commits pending backoff even while admission remains denied");
    assert_eq!(restored.verified_at, before.verified_at);
    assert!(!restored.complete);
}

#[cfg(unix)]
#[test]
fn unreadable_existing_metadata_blocks_restart_without_replacement_until_valid_reload() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (_temp, original, paths, platform) = fixture();
    complete(&original, &paths, platform, 20);
    let key = nightly_lookup::key(app(), platform);
    let before = original.nightly_state.lock().unwrap().record(&key);
    let deadline = before.attempted_at.unwrap() + 3600;
    finish_nightly_result(
        app(),
        platform,
        0,
        Outcome::Indeterminate(crate::http::NightlyHttpError { over_budget: false, why: "limited".into(), retry_at: Some(deadline) }),
        Origin::GitHub,
        &original,
        &paths,
    );
    let bytes = std::fs::read(paths.nightly_checks()).unwrap();
    let inode = std::fs::metadata(paths.nightly_checks()).unwrap().ino();
    std::fs::set_permissions(paths.nightly_checks(), std::fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(
        std::fs::File::open(paths.nightly_checks()).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied,
        "fixture must run as an ordinary owner, like Launcher"
    );
    let mut restarted = tests::shared();
    restarted.channel = artcraft_launcher_core::nightly::InstallChannel::Nightly;
    restarted.options.lock().unwrap().nightly_enabled = true;
    *restarted.nightly_state.get_mut().unwrap() = nightly_lookup::State::load(&paths);
    let restarted = Arc::new(restarted);
    let spawned = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = spawned.clone();
    let backend = NativeBackend {
        shared: restarted.clone(),
        paths: paths.clone(),
        http: None,
        source: None,
        platform: Some(platform),
        pins: None,
        spawn: Arc::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
        }),
    };
    backend.check_nightly_at(true, before.attempted_at.unwrap() + 60);
    assert_eq!(spawned.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::metadata(paths.nightly_checks()).unwrap().ino(), inode, "writable parent must not replace unreadable metadata");
    assert_eq!(std::fs::metadata(paths.nightly_checks()).unwrap().permissions().mode() & 0o777, 0);
    assert!(restarted.events.lock().unwrap().iter().any(|event|matches!(event,Event::NightlyStatus{status,..} if status.stale && status.message.as_ref().is_some_and(|why|why.contains("Could not read")))));
    std::fs::set_permissions(paths.nightly_checks(), std::fs::Permissions::from_mode(0o600)).unwrap();
    backend.check_nightly_at(true, before.attempted_at.unwrap() + 60);
    assert_eq!(spawned.load(Ordering::SeqCst), 0, "valid reload recovers and honors the stored retry deadline");
    assert_eq!(restarted.nightly_state.lock().unwrap().record(&key).retry_at, Some(deadline));
    assert_eq!(std::fs::read(paths.nightly_checks()).unwrap(), bytes);
    backend.check_nightly_at(true, deadline);
    assert_eq!(spawned.load(Ordering::SeqCst), 1, "admission resumes only after valid recovery and the absolute deadline");
}

#[test]
fn catalog_verified_nightly_publishes_the_same_install_gate_with_feed_origin() {
    let (_temp, shared, paths, platform) = fixture();
    finish_nightly_result(app(), platform, 0, Outcome::Verified(Box::new(nightly_lookup::tests::verified(20))), Origin::ArtCraftApi, &shared, &paths);
    let events = shared.events.lock().unwrap();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Latest {app, latest: LatestRelease::Found(_), from: Origin::ArtCraftApi} if app == "photocraft"))
    );
    assert!(events.iter().any(|event| matches!(event, Event::Installable { app, installable: true } if app == "photocraft")));
}

#[test]
fn nightly_catalog_fetches_one_signed_snapshot_and_reverifies_held_cache() {
    use artcraft_launcher_core::hosted_catalog::{BUILD_CATALOG_SIG, BUILD_CATALOG_TOML, CATALOG_URL, SIGNATURE_URL};
    let (_temp, _shared, paths, _) = fixture();
    let http = Http::new().unwrap();
    let throttle = Mutex::new(FeedThrottle::new());
    let hits = std::cell::Cell::new(0);
    let get = |url: &str, _| {
        hits.set(hits.get() + 1);
        match url {
            CATALOG_URL => Ok(Some(BUILD_CATALOG_TOML.to_vec())),
            SIGNATURE_URL => Ok(Some(BUILD_CATALOG_SIG.to_vec())),
            _ => panic!("unexpected URL"),
        }
    };
    let feed = nightly_catalog_with_fetch(&http, &paths, &throttle, &|| true, get).unwrap();
    assert!(feed.channel_aware);
    assert_eq!(hits.get(), 2, "document and detached signature exactly once");
    assert_eq!(nightly_catalog_with_fetch(&http, &paths, &throttle, &|| true, get), Some(feed));
    assert_eq!(hits.get(), 2, "held request reuses the pinned-key-verified cache");
    crate::paths::write_atomic(&paths.feed_cache(), b"not a signed catalog").unwrap();
    assert!(nightly_catalog_with_fetch(&http, &paths, &throttle, &|| true, get).is_none());
    assert_eq!(hits.get(), 2);
    assert!(nightly_catalog_with_fetch(&http, &paths, &throttle, &|| false, get).is_none());
}

#[test]
fn nightly_catalog_fetch_stops_before_signature_if_consent_is_withdrawn() {
    use artcraft_launcher_core::hosted_catalog::{BUILD_CATALOG_TOML, CATALOG_URL};
    let (_temp, _shared, paths, _) = fixture();
    let http = Http::new().unwrap();
    let throttle = Mutex::new(FeedThrottle::new());
    let enabled = std::cell::Cell::new(true);
    assert!(
        nightly_catalog_with_fetch(&http, &paths, &throttle, &|| enabled.get(), |url, _| {
            assert_eq!(url, CATALOG_URL);
            enabled.set(false);
            Ok(Some(BUILD_CATALOG_TOML.to_vec()))
        })
        .is_none()
    );
    assert!(!paths.feed_cache().exists());
}

#[test]
fn real_sweep_lists_catalog_even_when_the_github_budget_is_spent() {
    let (_temp, shared, paths, platform) = fixture();
    let now = crate::now();
    let (mut feed, _, body) = nightly_lookup::tests::catalog_fixture("v1.0.0-nightly.20261120.20.1.gabcdefabcdef", true);
    feed.last_fetched = Some(now);
    let entry = feed.apps.get_mut(app().id).unwrap();
    entry.fetched_at = Some(now);
    entry.nightly.as_mut().unwrap().reconciled_at = Some(now);
    let release = nightly_lookup::catalog_candidate(&feed, app(), now, None).unwrap();
    let verified = crate::nightly::verified_descriptor(app(), release, &body, platform).unwrap().unwrap();
    shared.nightly_verified.lock().unwrap().insert(app().id.into(), verified);
    *shared.nightly_catalog_fixture.lock().unwrap() = Some(feed);
    let cad = CraftApp::by_id("cadcraft").unwrap();
    shared.manifest.lock().unwrap().apps.insert(
        cad.id.into(),
        crate::manifest::Record {
            version: "1.0.0".into(),
            kind: PackageKind::TarGz,
            path: paths.apps().join("cadcraft/cadcraft"),
            installed_at: now,
            files: vec![],
            needs_root: false,
        },
    );
    let budget = crate::github_budget::GitHubBudget::in_memory(crate::github_budget::DEVELOPER_BUILDS);
    while budget.take(Priority::User, now).is_ok() {}
    let http = Http::new().unwrap().without_token().with_budget(budget);
    let backend = NativeBackend {
        shared: shared.clone(),
        paths: paths.clone(),
        http: Some(http),
        source: None,
        platform: Some(platform),
        pins: None,
        spawn: Arc::new(|task| task()),
    };
    backend.check(false);
    let state = shared.nightly_state.lock().unwrap();
    assert!(state.record(&nightly_lookup::key(cad, platform)).attempted_at.is_some(), "missing catalog entries are reported without GitHub fallback");
    assert!(!state.record(&nightly_lookup::key(cad, platform)).complete);
    assert!(state.record(&nightly_lookup::key(app(), platform)).complete, "cached verified candidate still completes after quota refusal");
    assert!(state.record(&nightly_lookup::key(app(), platform)).attempted_at.is_some());
    let events = shared.events.lock().unwrap();
    assert!(events.iter().any(|e| matches!(e,Event::Latest {app,from:Origin::ArtCraftApi,latest:LatestRelease::Found(_)} if app=="photocraft")));
    assert!(events.iter().any(|e| matches!(e, Event::CheckFinished { source: Source::Feed, .. })));
}

#[test]
fn unavailable_https_keeps_unstarted_apps_due() {
    let (_temp, shared, paths, platform) = fixture();
    let backend = NativeBackend {
        shared: shared.clone(),
        paths,
        http: None,
        source: None,
        platform: Some(platform),
        pins: None,
        spawn: Arc::new(|task| task()),
    };
    backend.check(false);
    let state = shared.nightly_state.lock().unwrap();
    assert!(backend.nightly_apps().iter().all(|app| state.record(&nightly_lookup::key(app, platform)).attempted_at.is_none()));
    assert!(
        shared
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event,Event::Notice {result:Err(why),..} if why.contains("Secure Nightly connections")))
    );
}

fn replay_fixture(paths: &Paths, shared: Arc<Shared>, platform: Platform, now: i64) -> NativeBackend {
    let backend = NativeBackend {
        shared,
        paths: paths.clone(),
        http: None,
        source: None,
        platform: Some(platform),
        pins: None,
        spawn: Arc::new(|_| {}), // Never make a live lookup; the replay and scheduling events are observable before any worker.
    };
    let keys = backend.nightly_apps().iter().map(|app| nightly_lookup::key(app, platform)).collect::<Vec<_>>();
    let mut state = nightly_lookup::State::default();
    state.begin(&keys, &Default::default(), now, true, true);
    for key in keys {
        state.attempt(&key, now);
        state.outcome(&key, now, &Outcome::NoCompatibleBuild);
    }
    state.finish();
    state.save(paths).unwrap();
    *backend.shared.nightly_state.lock().unwrap() = nightly_lookup::State::load(paths);
    backend
}

#[test]
fn persisted_absence_replays_the_live_ui_contract_only_while_fresh_and_consented() {
    let (_temp, shared, paths, platform) = fixture();
    let now = crate::now();
    let key = nightly_lookup::key(app(), platform);
    *shared.options.lock().unwrap() = BackendOptions::default();
    let mut backend = replay_fixture(&paths, shared.clone(), platform, now);
    let for_photo = |events: Vec<Event>| {
        events
            .into_iter()
            .filter(|event| match event {
                Event::NightlyStatus { app, .. } | Event::Latest { app, .. } | Event::Installable { app, .. } => app == "photocraft",
                _ => false,
            })
            .collect::<Vec<_>>()
    };
    backend.replay_nightly_status(|| now);
    assert!(matches!(for_photo(backend.poll()).as_slice(), [Event::NightlyStatus { status, .. }] if status.stale));

    backend.send(Command::Configure(BackendOptions { nightly_enabled: true, ..Default::default() }));
    let events = for_photo(backend.poll());
    assert!(events.iter().any(|event| matches!(event, Event::NightlyStatus { status, .. } if status.stale)));
    assert!(!events.iter().any(|event| matches!(event, Event::Latest { .. })), "first opt-in must not promote saved answers");

    let generation = shared.nightly_state.lock().unwrap().generation;
    finish_nightly_result(app(), platform, generation, Outcome::NotListed { published_at: now }, Origin::ArtCraftApi, &shared, &paths);
    let live = for_photo(backend.poll());
    let Some(expected) = live.windows(3).find(|events| {
        matches!(events, [
        Event::Installable { installable: false, .. },
        Event::Latest { latest: LatestRelease::None, from: Origin::ArtCraftApi, .. },
        Event::NightlyStatus { status, .. },
    ] if !status.stale)
    }) else {
        panic!("missing live NoCompatibleBuild batch: {live:?}");
    };
    let verified_at = nightly_lookup::State::load(&paths).record(&key).verified_at.unwrap();
    backend.check_nightly_at(false, verified_at); // Coalesced: replay the completed result through the normal entry point.
    let replayed = for_photo(backend.poll());
    assert!(replayed.windows(3).any(|events| events == expected), "live={expected:?}, replayed={replayed:?}");
    assert!(selected_nightly(app(), &shared, platform).is_err());
    assert!(shared.nightly_verified.lock().unwrap().is_empty());
    assert!(shared.latest.lock().unwrap().is_empty());

    let assert_stale = |backend: &mut NativeBackend, at| {
        backend.poll();
        backend.replay_nightly_status(|| at);
        let events = for_photo(backend.poll());
        assert!(events.iter().any(|event| matches!(event, Event::NightlyStatus { status, .. } if status.stale)));
        assert!(!events.iter().any(|event| matches!(event, Event::Latest { .. } | Event::Installable { installable: true, .. })), "{events:?}");
    };
    assert_stale(&mut backend, verified_at + nightly_lookup::EVERY);
    assert_stale(&mut backend, verified_at - 1);
    {
        let mut state = shared.nightly_state.lock().unwrap();
        state.outcome(
            &key,
            now,
            &Outcome::Indeterminate(crate::http::NightlyHttpError { over_budget: false, why: "controlled offline check".into(), retry_at: None }),
        );
    }
    assert_stale(&mut backend, now);
    {
        let mut state = shared.nightly_state.lock().unwrap();
        state.outcome(&key, now, &Outcome::Verified(Box::new(nightly_lookup::tests::verified(20))));
        state.save(&paths).unwrap();
        *state = nightly_lookup::State::load(&paths);
    }
    assert_stale(&mut backend, now);
    assert!(selected_nightly(app(), &shared, platform).is_err());

    // Reconstruct the persisted absence, then actually turn the setting off and back on.
    shared.nightly_state.lock().unwrap().outcome(&key, now, &Outcome::NoCompatibleBuild);
    backend.send(Command::Configure(BackendOptions::default()));
    backend.send(Command::Configure(BackendOptions { nightly_enabled: true, ..Default::default() }));
    assert_stale(&mut backend, now);
}

// These recovery tests begin after a real catalog activation, not at startup. A later
// no-HTTP deferral must not itself consume the activation refresh obligation.
fn completed_catalog_activation(backend: &NativeBackend, now: i64) {
    let platform = backend.platform.unwrap();
    let keys = backend.nightly_apps().iter().map(|app| nightly_lookup::key(app, platform)).collect::<Vec<_>>();
    let mut state = backend.shared.nightly_state.lock().unwrap();
    assert!(!state.begin(&keys, &Default::default(), now, true, true).is_empty());
    let generation = state.generation;
    state.catalog_started(generation);
    for key in keys {
        state.defer(&key);
    }
    state.finish();
}

#[test]
fn scheduling_write_failure_clears_only_after_a_confirmed_write() {
    let (_temp, shared, paths, platform) = fixture();
    let now = crate::now();
    let mut backend = replay_fixture(&paths, shared, platform, now - 120);
    completed_catalog_activation(&backend, now - 120);
    let checks = paths.nightly_checks();
    std::fs::remove_file(&checks).unwrap();
    std::fs::create_dir(&checks).unwrap();
    backend.check_nightly_at(true, now); // A real filesystem refusal, before lookup.
    assert!(backend.poll().iter().any(|event| matches!(event, Event::NightlyScheduling { result: Err(_), .. })));
    backend.replay_nightly_status(|| now);
    assert!(!backend.poll().iter().any(|event| matches!(event, Event::NightlyScheduling { result: Ok(()), .. })));
    backend.check_nightly_at(false, now); // Coalesced checks must retry the failing write too.
    let events = backend.poll();
    assert!(events.iter().any(|event| matches!(event, Event::NightlyScheduling { result: Err(_), .. })));
    assert!(!events.iter().any(|event| matches!(event, Event::NightlyScheduling { result: Ok(()), .. })));
    std::fs::remove_dir(&checks).unwrap();
    backend.check_nightly_at(false, now);
    let events = backend.poll();
    assert!(checks.is_file());
    assert!(events.iter().any(|event| matches!(event, Event::NightlyScheduling { result: Ok(()), .. })), "{events:?}");
    assert!(events.iter().any(|event| matches!(event, Event::NightlyStatus { status, .. } if !status.stale)));
}

#[test]
fn scheduling_load_failure_is_not_cleared_by_an_absent_file() {
    let (_temp, shared, paths, platform) = fixture();
    let now = crate::now();
    *shared.options.lock().unwrap() = BackendOptions::default();
    let mut backend = replay_fixture(&paths, shared.clone(), platform, now);
    let checks = paths.nightly_checks();
    let good = std::fs::read(&checks).unwrap();
    std::fs::write(&checks, b"unreadable scheduling record").unwrap();
    *shared.nightly_state.lock().unwrap() = nightly_lookup::State::load(&paths);
    backend.send(Command::Configure(BackendOptions { nightly_enabled: true, ..Default::default() }));
    assert!(backend.poll().iter().any(|event| matches!(event, Event::NightlyScheduling { result: Err(_), .. })));
    std::fs::remove_file(&checks).unwrap();
    backend.check_nightly_at(false, now);
    let events = backend.poll();
    assert!(events.iter().any(|event| matches!(event, Event::NightlyScheduling { result: Err(_), .. })));
    assert!(!events.iter().any(|event| matches!(event, Event::NightlyScheduling { result: Ok(()), .. })));
    std::fs::write(&checks, good).unwrap();
    backend.check_nightly_at(false, now);
    let events = backend.poll();
    assert!(events.iter().any(|event| matches!(event, Event::NightlyScheduling { result: Ok(()), .. })), "{events:?}");
    assert!(events.iter().any(|event| matches!(event, Event::NightlyStatus { status, .. } if status.stale)));
    assert!(!events.iter().any(|event| matches!(event, Event::Latest { .. })), "repair must not revive a pre-consent result");
}

#[cfg(target_os = "linux")]
#[test]
fn failed_open_completion_is_queued_before_same_app_uninstall_can_start() {
    use std::sync::mpsc;
    let (_temp, shared, paths, platform) = fixture();
    Manifest::default().save(&paths.manifest()).unwrap();
    let mut backend = NativeBackend {
        shared: shared.clone(),
        paths,
        http: None,
        source: None,
        platform: Some(platform),
        pins: None,
        spawn: Arc::new(|work| work()),
    };
    let open = backend.prepare_job("photocraft", Work::Launch(Vec::new())).unwrap();
    let (at_completion, completion) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let open = std::thread::spawn(move || {
        REVIEW_AFTER_JOB_COMPLETION.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                at_completion.send(()).unwrap();
                resumed.recv_timeout(Duration::from_secs(5)).unwrap();
            }));
        });
        open();
    });
    completion.recv_timeout(Duration::from_secs(5)).unwrap();
    // Completion is enqueued, but neither poll's queue nor admission's locks may be
    // observed until retirement is complete. This seam needs no scheduling sleeps.
    let poll_excluded = shared.events.try_lock().is_err();
    let admission_excluded = shared.reporting.try_lock().is_err();
    let app_excluded = shared.jobs.try_lock().is_err();
    let process_excluded = shared.lifecycle.jobs.try_lock().is_err();
    resume.send(()).unwrap();
    open.join().unwrap();
    assert!(poll_excluded && admission_excluded && app_excluded && process_excluded);
    assert!(!backend.has_active_jobs());
    backend.send(Command::Uninstall { app: "photocraft".into() });
    let events = backend.poll();
    let completed_open =
        events.iter().position(|event| matches!(event, Event::NightlyJobFinished { operation: NightlyOperation::Open, .. })).unwrap();
    let next_progress = events.iter().position(|event| matches!(event, Event::Progress { phase: JobPhase::Removing, .. })).unwrap();
    assert!(completed_open < next_progress, "the next same-app progress must not overtake Open: {events:?}");
    assert!(!backend.has_active_jobs());
}

#[test]
fn replay_samples_after_the_state_lock_and_rejects_real_clock_rollback() {
    let (_temp, shared, paths, platform) = fixture();
    let request_at = 1000;
    let verified_at = request_at + 1;
    let mut backend = replay_fixture(&paths, shared.clone(), platform, verified_at);
    let key = nightly_lookup::key(app(), platform);
    // The caller sampled request_at before a concurrent worker completed. The replay
    // clock observes that worker only after its state is acquired, not at request time.
    backend.replay_nightly_status(|| {
        assert!(shared.nightly_state.try_lock().is_err(), "sample after locking state");
        assert_eq!(shared.nightly_verified.try_lock().unwrap().len(), 0);
        verified_at
    });
    assert!(backend.poll().iter().any(|event| matches!(event, Event::NightlyStatus { app, status } if app == "photocraft" && !status.stale)));
    backend.replay_nightly_status(|| request_at);
    assert!(backend.poll().iter().any(|event| matches!(event, Event::NightlyStatus { app, status } if app == "photocraft" && status.stale)));
    assert!(!shared.nightly_state.lock().unwrap().fresh(&key, request_at));
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
fn deferred_sweep_restores_installability_without_bypassing_signed_source_or_format_eligibility() {
    for case in ["uninstalled", "older copy", "same copy", "no eager token", "missing listing", "unsupported format", "no build"] {
        let (_temp, shared, paths, platform) = fixture();
        complete(&shared, &paths, platform, 20);
        let key = nightly_lookup::key(app(), platform);
        let detected = if matches!(case, "older copy" | "same copy" | "unsupported format") {
            let run = if case == "same copy" { 20 } else { 10 };
            let version = nightly_lookup::tests::verified(run).release().version.clone().unwrap();
            let path = paths.apps().join(app().id);
            shared.manifest.lock().unwrap().apps.insert(
                app().id.into(),
                crate::manifest::Record {
                    version: version.to_string(),
                    kind: if case == "unsupported format" { PackageKind::Flatpak } else { PackageKind::TarGz },
                    path: path.clone(),
                    installed_at: 1,
                    files: Vec::new(),
                    needs_root: false,
                },
            );
            Some(Installed {
                version: Some(version),
                source: artcraft_launcher_core::InstallSource::Launcher,
                location: path.display().to_string(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            })
        } else {
            None
        };
        match case {
            "no eager token" => {
                shared.nightly_verified.lock().unwrap().clear();
            }
            "missing listing" => {
                shared.nightly_listings.lock().unwrap().clear();
            }
            "no build" => {
                finish_nightly_result(app(), platform, 0, Outcome::NotListed { published_at: crate::now() }, Origin::ArtCraftApi, &shared, &paths);
            }
            _ => {}
        }
        type Task = Box<dyn FnOnce() + Send>;
        let queued: Arc<Mutex<Vec<Task>>> = Arc::new(Mutex::new(Vec::new()));
        let target = queued.clone();
        let mut backend = NativeBackend {
            shared: shared.clone(),
            paths,
            http: None,
            source: None,
            platform: Some(platform),
            pins: None,
            spawn: Arc::new(move |task| target.lock().unwrap().push(task)),
        };
        let attempted_at = shared.nightly_state.lock().unwrap().record(&key).attempted_at.unwrap();
        backend.check_nightly_at(true, attempted_at + 61);
        assert_eq!(queued.lock().unwrap().len(), 1);
        assert!(!shared.nightly_state.lock().unwrap().record(&key).complete);
        publish_detected(app(), detected, &shared, Some(platform));
        assert!(backend.poll().iter().any(|event| matches!(event, Event::Installable { app, installable: false } if app == "photocraft")));
        queued.lock().unwrap().remove(0)(); // No HTTP: the actual sweep defers every app.
        let events = backend.poll();
        assert!(
            events.windows(2).any(|pair| matches!(pair,
                [Event::Installable { app, installable }, Event::NightlyStatus { status, .. }]
                if app == "photocraft" && *installable == matches!(case, "uninstalled" | "older copy" | "no eager token") && status.stale == (case == "missing listing")
            )),
            "case={case}, events={events:?}"
        );
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
fn nightly_install_plan_and_planned_download_honor_settings_and_flatpak_first_default() {
    use serde_json::json;
    use sha2::{Digest, Sha256};

    let (_temp, shared, paths, platform) = fixture();
    let tag = "v1.0.0-nightly.20261120.42.1.gabcdefabcdef";
    let ver = artcraft_launcher_core::version::parse(tag).unwrap();
    let prefix = format!("https://github.com/{}/releases/download/{tag}/", app().repo);
    let sha_a = "a".repeat(64);
    let sha_b = "b".repeat(64);
    let mut artifacts_json = Vec::new();
    let mut assets = Vec::new();
    for (format, suffix, size) in [
        ("flatpak", "linux-x86_64.flatpak", 500_u64),
        ("deb", "linux-x86_64.deb", 400_u64),
        ("appimage", "linux-x86_64.AppImage", 350_u64),
        ("tar_gz", "linux-x86_64-nightly.tar.gz", 300_u64),
    ] {
        let name = format!("photocraft-{ver}-{suffix}");
        let sig_name = format!("{name}.asc");
        let url = format!("{prefix}{name}");
        let sig_url = format!("{prefix}{sig_name}");
        artifacts_json.push(json!({
            "target": {"os": "linux", "arch": "x86_64", "format": format},
            "asset": {"name": name, "url": url, "size": size, "sha256": sha_a},
            "signature": {"name": sig_name, "url": sig_url, "size": 64, "sha256": sha_b},
            "isolation": {"package_identity": "ai.storyteller.photocraft.nightly", "profile_contract": "nightly", "profile_version": 1, "associations": "none"}
        }));
        assets.push(Asset { name, url, size, sha256: Some(sha_a.clone()) });
        assets.push(Asset { name: sig_name, url: sig_url, size: 64, sha256: Some(sha_b.clone()) });
    }
    let body = serde_json::to_vec(&json!({
        "schema": "craft-nightly/v2",
        "channel": "nightly",
        "app": "photocraft",
        "repository": app().repo,
        "tag": tag,
        "source_commit": "abcdefabcdefabcdefabcdefabcdefabcdefabcd",
        "published_at": 1795190400_i64,
        "artifacts": artifacts_json,
    }))
    .unwrap();
    assets.push(Asset {
        name: "NIGHTLY.json".into(),
        url: format!("{prefix}NIGHTLY.json"),
        size: body.len() as u64,
        sha256: Some(format!("{:x}", Sha256::digest(&body))),
    });
    let release = Release { tag: tag.into(), version: Some(ver), prerelease: true, published_at: Some(1795190400), assets, ..Default::default() };
    let verified = crate::nightly::verified_descriptor(app(), release, &body, platform).unwrap().unwrap();
    let key = nightly_lookup::key(app(), platform);
    let now = crate::now();
    {
        let mut state = shared.nightly_state.lock().unwrap();
        state.begin(std::slice::from_ref(&key), &Default::default(), now, true, true);
        state.attempt(&key, now);
    }
    *shared.system.lock().unwrap() = Some((
        Instant::now(),
        install::SystemKinds { available: vec![PackageKind::Deb, PackageKind::Flatpak, PackageKind::AppImage], can_pacman: false },
    ));
    finish_nightly_result(app(), platform, 0, Outcome::Verified(Box::new(verified)), Origin::GitHub, &shared, &paths);
    shared.nightly_state.lock().unwrap().finish();

    // Just after startup the system may not have been asked yet. The install's worker asks it,
    // so a build chosen from an empty view would be refused as a different package: nothing is
    // offered or selected until the view is known.
    let asked = shared.system.lock().unwrap().take();
    let options = shared.options.lock().unwrap().clone();
    assert!(selected_nightly(app(), &shared, platform).is_err());
    assert!(planned_download(app(), &shared, &paths, Some(platform), &options).is_none());
    assert!(!nightly_installable(app(), &shared, Some(platform), &options, &shared.last_system_kinds(), true));
    *shared.system.lock().unwrap() = asked;
    assert_eq!(
        selected_nightly(app(), &shared, platform).unwrap().kind,
        nightly_install_plan(app(), &shared, &paths, Some(platform)).unwrap().artifact.kind
    );

    // Default (empty Settings kinds) picks Flatpak first.
    let plan = nightly_install_plan(app(), &shared, &paths, Some(platform)).unwrap();
    assert_eq!(plan.artifact.kind, PackageKind::Flatpak);
    let options = shared.options.lock().unwrap().clone();
    let (_, kind, size) = planned_download(app(), &shared, &paths, Some(platform), &options).unwrap();
    assert_eq!((kind, size), (PackageKind::Flatpak, 500));

    // The AppImage-host UI forwards an empty preference when automatic, but an explicit
    // AppImage choice overrides Flatpak and uses its own download size.
    shared.options.lock().unwrap().kinds = vec![PackageKind::AppImage];
    let plan = nightly_install_plan(app(), &shared, &paths, Some(platform)).unwrap();
    assert_eq!(plan.artifact.kind, PackageKind::AppImage);
    let options = shared.options.lock().unwrap().clone();
    let (_, kind, size) = planned_download(app(), &shared, &paths, Some(platform), &options).unwrap();
    assert_eq!((kind, size), (PackageKind::AppImage, 350));

    // Settings override picks Deb.
    shared.options.lock().unwrap().kinds = vec![PackageKind::Deb];
    let plan = nightly_install_plan(app(), &shared, &paths, Some(platform)).unwrap();
    assert_eq!(plan.artifact.kind, PackageKind::Deb);
    let options = shared.options.lock().unwrap().clone();
    let (_, kind, size) = planned_download(app(), &shared, &paths, Some(platform), &options).unwrap();
    assert_eq!((kind, size), (PackageKind::Deb, 400));

    // Unowned program folder blocks TarGz (private folder) but does not block Flatpak.
    std::fs::create_dir_all(paths.apps().join("photocraft")).unwrap();
    shared.options.lock().unwrap().kinds = vec![PackageKind::TarGz];
    assert!(nightly_install_plan(app(), &shared, &paths, Some(platform)).is_err());
    shared.options.lock().unwrap().kinds = vec![PackageKind::Flatpak];
    assert_eq!(nightly_install_plan(app(), &shared, &paths, Some(platform)).unwrap().artifact.kind, PackageKind::Flatpak);
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[test]
fn nightly_cancel_without_active_job_discards_off_ui_thread_while_active_job_cancels_immediately() {
    let (_temp, shared, paths, platform) = fixture();
    complete(&shared, &paths, platform, 20);
    let plan = nightly_install_plan(app(), &shared, &paths, Some(platform)).unwrap();
    let dest = install::download_path(&paths, &plan.artifact.asset);
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    std::fs::write(&dest, vec![0u8; plan.artifact.asset.size as usize]).unwrap();

    type Task = Box<dyn FnOnce() + Send>;
    let queued: Arc<Mutex<Vec<Task>>> = Arc::new(Mutex::new(Vec::new()));
    let target = queued.clone();
    let mut backend = NativeBackend {
        shared: shared.clone(),
        paths: paths.clone(),
        http: None,
        source: None,
        platform: Some(platform),
        pins: None,
        spawn: Arc::new(move |task| target.lock().unwrap().push(task)),
    };
    // Publish the exact download shown by the UI before Cancel.
    report_partial(app(), &shared, &paths, Some(platform));
    // No active job: Cancel queues the discard on the worker rather than probing on the UI thread.
    backend.send(Command::Cancel { app: "photocraft".into() });
    assert_eq!(queued.lock().unwrap().len(), 1, "discard work must run off the UI thread");
    assert!(dest.exists(), "file is discarded by the worker, not synchronously on the UI thread");
    // A new selection arrives before the discard runs. Its download is not the cancelled file.
    let newer = dest.with_file_name("newer-nightly.bin");
    std::fs::write(&newer, b"new").unwrap();
    shared.invalidate_download_size(app().id);
    let revision = shared.download_revision(app().id);
    assert!(shared.report_download(app().id, revision, Some((PackageKind::TarGz, 3)), Some((newer.clone(), 3)), None, true));
    queued.lock().unwrap().remove(0)();
    assert!(!dest.exists());
    assert_eq!(std::fs::read(&newer).unwrap(), b"new");

    // Active job: Cancel signals Stop immediately without spawning a discard worker.
    let stop = Arc::new(Stop::default());
    shared.jobs.lock().unwrap().insert("photocraft".into(), stop.clone());
    backend.send(Command::Cancel { app: "photocraft".into() });
    assert!(stop.check().is_err(), "active job must be cancelled immediately");
    assert!(queued.lock().unwrap().is_empty());
}

#[test]
fn deferred_save_recovery_republishes_eligibility_even_when_the_next_check_is_coalesced() {
    for keep_listing in [true, false] {
        let (_temp, shared, paths, platform) = fixture();
        let now = crate::now();
        type Task = Box<dyn FnOnce() + Send>;
        let queued: Arc<Mutex<Vec<Task>>> = Arc::new(Mutex::new(Vec::new()));
        let target = queued.clone();
        let mut backend = replay_fixture(&paths, shared.clone(), platform, now);
        completed_catalog_activation(&backend, now);
        backend.spawn = Arc::new(move |task| target.lock().unwrap().push(task));
        finish_nightly_result(app(), platform, 0, Outcome::Verified(Box::new(nightly_lookup::tests::verified(20))), Origin::GitHub, &shared, &paths);
        backend.check_nightly_at(true, now + 61);
        publish_detected(app(), None, &shared, Some(platform));
        assert!(backend.poll().iter().any(|event| matches!(event, Event::Installable { app, installable: false } if app == "photocraft")));
        let checks = paths.nightly_checks();
        std::fs::remove_file(&checks).unwrap();
        std::fs::create_dir(&checks).unwrap();
        queued.lock().unwrap().remove(0)(); // Real deferral, but saving the restored rows fails.
        assert!(backend.poll().iter().any(|event| matches!(event, Event::NightlyScheduling { result: Err(_), .. })));
        assert!(shared.nightly_state.lock().unwrap().record(&nightly_lookup::key(app(), platform)).complete);
        shared.nightly_verified.lock().unwrap().clear(); // Display/recovery never needs an eager GitHub token.
        if !keep_listing {
            shared.nightly_listings.lock().unwrap().remove(app().id);
        }
        std::fs::remove_dir(&checks).unwrap();
        backend.check_nightly_at(false, now); // Every previous attempt is recent; no new sweep.
        assert!(queued.lock().unwrap().is_empty());
        let events = backend.poll();
        assert!(events.iter().any(|event| matches!(event, Event::NightlyScheduling { result: Ok(()), .. })));
        assert!(
            events
                .iter()
                .any(|event| matches!(event, Event::Installable { app, installable } if app == "photocraft" && *installable == keep_listing)),
            "{events:?}"
        );
        assert!(
            events.iter().any(|event| matches!(event, Event::NightlyStatus { app, status } if app == "photocraft" && status.stale != keep_listing))
        );
        let saved = nightly_lookup::State::load(&paths);
        let key = nightly_lookup::key(app(), platform);
        let verified_at = saved.record(&key).verified_at.unwrap();
        assert!(saved.fresh_build(&key, verified_at));
        assert!(!saved.fresh_build(&key, verified_at - 1), "a real clock rollback still rejects the build");
    }
}

#[test]
fn later_result_save_clears_the_diagnostic_from_a_coalesced_failed_save() {
    let (_temp, shared, paths, platform) = fixture();
    let now = crate::now();
    let mut backend = replay_fixture(&paths, shared.clone(), platform, now);
    let apps = backend.nightly_apps();
    let keys = apps.iter().map(|app| nightly_lookup::key(app, platform)).collect::<Vec<_>>();
    assert!(!shared.nightly_state.lock().unwrap().begin(&keys, &Default::default(), now + 61, true, true).is_empty());
    let checks = paths.nightly_checks();
    std::fs::remove_file(&checks).unwrap();
    std::fs::create_dir(&checks).unwrap();
    finish_nightly_result(app(), platform, 0, Outcome::NoCompatibleBuild, Origin::GitHub, &shared, &paths);
    backend.check_nightly_at(false, now + 61); // Concurrent request reports the pending write refusal.
    let failed = backend.poll();
    assert!(failed.iter().any(|event| matches!(event, Event::NightlyScheduling { result: Err(_), .. })));
    assert!(!failed.iter().any(|event| matches!(event, Event::NightlyScheduling { result: Ok(()), .. })));
    std::fs::remove_dir(&checks).unwrap();
    let later = apps.iter().find(|other| other.id != app().id).unwrap();
    finish_nightly_result(later, platform, 0, Outcome::NoCompatibleBuild, Origin::GitHub, &shared, &paths);
    let events = backend.poll();
    assert!(events.iter().any(|event| matches!(event, Event::NightlyScheduling { result: Ok(()), .. })), "{events:?}");
    assert!(nightly_lookup::State::load(&paths).fresh(&nightly_lookup::key(later, platform), crate::now()), "success must follow a confirmed write");
    backend.check_nightly_at(false, now + 61); // State no longer has a pending save for prepare to recover.
    assert!(!backend.poll().iter().any(|event| matches!(event, Event::NightlyScheduling { result: Err(_), .. })));
}

#[test]
fn an_older_scheduling_failure_cannot_overwrite_a_later_confirmed_save() {
    for failed_prepare in [true, false] {
        let (_temp, shared, paths, platform) = fixture();
        let now = crate::now();
        let mut backend = replay_fixture(&paths, shared.clone(), platform, now);
        let later = backend.nightly_apps().into_iter().find(|other| other.id != app().id).unwrap();
        let checks = paths.nightly_checks();
        std::fs::remove_file(&checks).unwrap();
        std::fs::create_dir(&checks).unwrap();
        if failed_prepare {
            // A failed result makes the next request enter prepare's pending-save path.
            finish_nightly_result(app(), platform, 0, Outcome::NoCompatibleBuild, Origin::GitHub, &shared, &paths);
        }
        backend.poll();
        let (at_gap, gap) = std::sync::mpsc::channel();
        let (resume, resumed) = std::sync::mpsc::channel();
        let check = std::thread::spawn(move || {
            REVIEW_AFTER_SCHEDULING_FAILURE.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    at_gap.send(()).unwrap();
                    resumed.recv_timeout(Duration::from_secs(5)).unwrap();
                }));
            });
            backend.check_nightly_at(true, now + 61);
        });
        gap.recv_timeout(Duration::from_secs(5)).unwrap();
        // The failing check has released its locks but has not replayed/reported yet.
        // Persist a repaired result in exactly the gap where the older error used to land late.
        std::fs::remove_dir(&checks).unwrap();
        finish_nightly_result(&later, platform, 0, Outcome::NoCompatibleBuild, Origin::GitHub, &shared, &paths);
        resume.send(()).unwrap();
        check.join().unwrap();
        let events = std::mem::take(&mut *shared.events.lock().unwrap());
        let failure = events.iter().position(|event| matches!(event, Event::NightlyScheduling { result: Err(_), .. })).unwrap();
        let recovery = events.iter().position(|event| matches!(event, Event::NightlyScheduling { result: Ok(()), .. })).unwrap();
        assert!(failure < recovery, "failed_prepare={failed_prepare}: {events:?}");
        let diagnostic = events
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::NightlyScheduling { result, .. } => Some(result),
                _ => None,
            })
            .unwrap();
        assert!(diagnostic.is_ok(), "the UI must retain the newer persisted recovery");
        assert!(nightly_lookup::State::load(&paths).fresh(&nightly_lookup::key(&later, platform), crate::now()));
    }
}
