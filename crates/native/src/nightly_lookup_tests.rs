use super::*;
use artcraft_launcher_core::release::Priority;
use artcraft_launcher_core::{Arch, Os};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cell::Cell;

const NOW: i64 = 1_795_190_400;
fn app() -> &'static CraftApp {
    CraftApp::by_id("photocraft").unwrap()
}
fn platform() -> Platform {
    Platform { os: Os::Linux, arch: Arch::X64 }
}
fn tag(run: u64) -> String {
    format!("v1.0.0-nightly.20261120.{run}.1.gabcdefabcdef")
}
fn api(page: usize) -> String {
    if page == 1 {
        format!("https://api.github.com/repos/{}/releases?per_page=100", app().repo)
    } else {
        format!("https://api.github.com/repos/{}/releases?per_page=100&page={page}", app().repo)
    }
}

/// `key()` is what the Nightly scheduling state is saved under, and it contains the adapter's
/// Debug name. PhotoCraft's three keys read exactly as they did before the adapter became a table
/// row; a changed Debug name would silently drop every existing user's saved scheduling state.
#[test]
fn every_app_is_verified_within_six_hours_under_the_developers_budget() {
    // The real Developer Builds budget, no token, every sweep automatic: a refused request must
    // never cost an app its turn, or the apps late in the roster would never be looked up. Ten of
    // the hour's fifteen requests are already spent, so the first sweep is refused outright and
    // the five sweeps after it still cover all fifteen apps.
    let budget = crate::github_budget::GitHubBudget::in_memory(crate::github_budget::DEVELOPER_BUILDS);
    for _ in 0..10 {
        assert!(budget.take(Priority::User, NOW).is_ok(), "the user's own checks spend the hour first");
    }
    let keys: Vec<String> = (0..15).map(|index| format!("key-{index:02}")).collect();
    let installed = BTreeSet::new();
    let mut state = State::default();
    let mut now = NOW;
    let mut refusals = 0;
    for _ in 0..6 {
        let chosen = state.begin(&keys, &installed, now, false, true);
        let mut refused = false;
        let mut used = 0;
        for key in &chosen {
            if !reserve_fallback(false, false, &mut used) {
                state.defer(key);
                continue;
            }
            if refused || budget.take(Priority::Discovery, now).is_err() {
                refused = true;
                refusals += 1;
                state.defer(key);
                assert_eq!(state.records.get(key).and_then(|record| record.attempted_at), None, "a refusal leaves the key where it was");
                continue;
            }
            state.attempt(key, now);
            state.outcome(key, now, &Outcome::NoCompatibleBuild);
        }
        state.finish();
        now += 60 * 60;
    }
    for key in &keys {
        assert!(
            state.records.get(key).and_then(|record| record.verified_at).is_some_and(|at| at < NOW + 6 * 60 * 60),
            "{key} was verified within six hours"
        );
    }
    assert_eq!(refusals, DISCOVERY_PER_SWEEP, "the refused sweep deferred its whole choice");
}

#[test]
fn an_installed_copy_is_due_hourly_while_an_app_nobody_installed_waits_six() {
    let installed: BTreeSet<String> = ["installed".to_string()].into();
    let keys: Vec<String> = ["installed", "other"].iter().map(|key| key.to_string()).collect();
    let mut state = State::default();
    for key in &keys {
        state.records.insert(key.clone(), Record { attempted_at: Some(NOW - 61 * 60), ..Record::default() });
    }
    assert_eq!(state.begin(&keys, &installed, NOW, false, true), vec!["installed".to_string()]);
    state.finish();
    assert!(state.begin(&keys, &installed, NOW + EVERY, false, true).contains(&"other".to_string()));
}

#[test]
fn a_sweep_takes_installed_first_then_never_attempted_then_the_longest_waiting() {
    let installed: BTreeSet<String> = ["installed".to_string()].into();
    let keys: Vec<String> = ["stale", "fresh", "installed", "never"].iter().map(|key| key.to_string()).collect();
    let mut state = State::default();
    // Past the six-hour discovery cadence, or they would not be due at all; the installed copy is
    // due on its own hourly clock.
    for (key, ago) in [("stale", 8 * 60 * 60), ("fresh", 7 * 60 * 60), ("installed", 2 * 60 * 60)] {
        state.records.insert(key.to_string(), Record { attempted_at: Some(NOW - ago), ..Record::default() });
    }
    assert_eq!(state.begin(&keys, &installed, NOW, false, true), vec!["installed", "never", "stale", "fresh"]);
    state.finish();
    // Catalog discovery can inspect every due app; only fallback uses the old three-app allowance.
    let mut state = State::default();
    let keys: Vec<String> = ["a", "b", "c", "d", "e"].iter().map(|key| key.to_string()).collect();
    assert_eq!(state.begin(&keys, &BTreeSet::new(), NOW, false, true), vec!["a", "b", "c", "d", "e"]);
    let mut used = 0;
    assert!((0..3).all(|_| reserve_fallback(false, false, &mut used)));
    assert!(!reserve_fallback(false, false, &mut used));
    assert!(reserve_fallback(false, true, &mut used));
    assert!(reserve_fallback(true, false, &mut used));
}

#[test]
fn a_deferred_key_keeps_its_place_and_finish_forgets_its_old_values() {
    let installed = BTreeSet::new();
    let keys: Vec<String> = ["a", "b", "c", "d"].iter().map(|key| key.to_string()).collect();
    let mut state = State::default();
    assert_eq!(state.begin(&keys, &installed, NOW, false, true), vec!["a", "b", "c", "d"]);
    state.attempt("a", NOW);
    state.defer("b");
    state.defer("c");
    state.defer("d");
    assert_eq!(state.records.get("b").and_then(|record| record.attempted_at), None, "the refusal never happened");
    assert!(state.deferred_from.contains_key("b"), "the sweep remembers what it stamped");
    state.finish();
    assert!(state.deferred_from.is_empty(), "finish forgets the previous values");
    assert_eq!(state.begin(&keys, &installed, NOW + 60, false, true), vec!["b", "c", "d"]);
}

/// A deadline the apps ahead of this one used up is the launcher's own limit, not this app's
/// failure: the outcome is marked the way a budget refusal is, so the sweep defers this app and
/// everyone behind it instead of costing them their place.
#[test]
fn a_deadline_used_up_before_a_lookup_starts_is_a_launcher_refusal() {
    let elapsed = Cell::new(MAX_TIME);
    let mut calls = 0;
    let outcome = lookup(
        app(),
        platform(),
        NOW,
        &mut |_, _, _, _| {
            calls += 1;
            Ok(Some(b"[]".to_vec()))
        },
        &|| elapsed.get(),
        &|| true,
    );
    match outcome {
        Outcome::Indeterminate(error) => {
            assert!(error.over_budget, "a deadline refusal is deferred, not saved as this app's failure");
            assert!(error.why.contains("before this lookup started"), "{}", error.why);
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(calls, 0, "the deadline is checked before any request is made");
}

/// A deadline an app spends itself is its own failure, not the launcher's: it records that and waits
/// its normal cadence. Deferring it would put a slow app back at the front of the queue every sweep.
#[test]
fn a_deadline_an_app_spends_itself_is_its_own_failure() {
    let elapsed = Cell::new(Duration::ZERO);
    let mut calls = 0;
    let outcome = lookup(
        app(),
        platform(),
        NOW,
        &mut |_, _, _, _| {
            calls += 1;
            elapsed.set(MAX_TIME);
            Ok(Some(b"[]".to_vec()))
        },
        &|| elapsed.get(),
        &|| true,
    );
    match outcome {
        Outcome::Indeterminate(error) => {
            assert!(!error.over_budget, "the app that spent the deadline is not deferred");
            assert!(error.why.contains("elapsed-time budget"), "{}", error.why);
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(calls, 1);
}

/// A sweep that began before Nightly was switched off must not put a record back through `defer`:
/// `invalidate` forgets the snapshot, so the record stays incomplete until a real lookup verifies it.
#[test]
fn invalidate_forgets_a_sweeps_deferred_snapshot() {
    let installed = BTreeSet::new();
    let keys: Vec<String> = ["a", "b"].iter().map(|key| key.to_string()).collect();
    let mut state = State::default();
    state.records.insert("a".into(), Record { verified_at: Some(NOW - 60), complete: true, ..Record::default() });
    assert!(state.begin(&keys, &installed, NOW, true, true).contains(&"a".to_string()));
    state.invalidate();
    state.defer("a");
    let record = state.records.get("a").unwrap();
    assert!(!record.complete, "a deferral cannot revive a record across a generation change");
    assert_eq!(record.attempted_at, None, "the unstarted app remains due");
}

#[test]
fn persisted_scheduling_keys_keep_each_apps_existing_identity() {
    assert_eq!(
        key(app(), Platform { os: Os::Linux, arch: Arch::X64 }),
        "craft-nightly/v1:storytold/photocraft:photocraft:Linux:X64:PhotoCraftLinuxV1"
    );
    assert_eq!(
        key(app(), Platform { os: Os::Windows, arch: Arch::X64 }),
        "craft-nightly/v1:storytold/photocraft:photocraft:Windows:X64:PhotoCraftWindowsV1"
    );
    assert_eq!(
        key(app(), Platform { os: Os::MacOs, arch: Arch::Arm64 }),
        "craft-nightly/v1:storytold/photocraft:photocraft:MacOs:Arm64:PhotoCraftMacV1"
    );
    let cad = CraftApp::by_id("cadcraft").unwrap();
    assert_eq!(key(cad, Platform { os: Os::Linux, arch: Arch::X64 }), "craft-nightly/v1:storytold/cadcraft:cadcraft:Linux:X64:CADCraftLinuxV1");
    assert_eq!(key(cad, Platform { os: Os::Windows, arch: Arch::X64 }), "craft-nightly/v1:storytold/cadcraft:cadcraft:Windows:X64:CADCraftWindowsV1");
    let pdf = CraftApp::by_id("pdfcraft").unwrap();
    assert_eq!(key(pdf, Platform { os: Os::Linux, arch: Arch::X64 }), "craft-nightly/v1:storytold/pdfcraft:pdfcraft:Linux:X64:PdfCraftLinuxV1");
    let ca = CraftApp::by_id("craft-anything").unwrap();
    assert_eq!(
        key(ca, Platform { os: Os::Linux, arch: Arch::X64 }),
        "craft-nightly/v1:storytold/craft-anything:craft-anything:Linux:X64:CraftAnythingLinuxV1"
    );
    // An app with no Nightly adapter keeps its one shared unsupported identity.
    let solid = CraftApp::by_id("solidcraft").unwrap();
    assert_eq!(key(solid, Platform { os: Os::Linux, arch: Arch::X64 }), "craft-nightly/v1:tangency-labs/solidcraft:solidcraft:Linux:X64:unsupported");
}

/// Entirely synthetic metadata/body fixture; its payload is never downloaded or executed.
pub(crate) fn candidate(tag: &str, linux: bool) -> (Value, String, Vec<u8>) {
    let version = version::parse(tag).unwrap();
    let (os, arch, format, suffix) = if linux {
        ("linux", "x86_64", "tar_gz", "linux-x86_64-nightly.tar.gz")
    } else {
        ("macos", "aarch64", "portable_zip", "macos-aarch64-nightly.zip")
    };
    let name = format!("photocraft-{version}-{suffix}");
    let prefix = format!("https://github.com/{}/releases/download/{tag}/", app().repo);
    let mut value = json!({"schema":"craft-nightly/v2","channel":"nightly","app":"photocraft","repository":app().repo,
        "tag":tag,"source_commit":"abcdefabcdefabcdefabcdefabcdefabcdefabcd","published_at":NOW,
        "artifacts":[{"target":{"os":os,"arch":arch,"format":format},"asset":{"name":name,"url":format!("{prefix}{name}"),"size":123,"sha256":"a".repeat(64)},
            "isolation":{"package_identity":"ai.storyteller.photocraft.nightly","profile_contract":"nightly","profile_version":1,"associations":"none"}}]});
    let signature_name = format!("{name}.asc");
    if linux {
        value["artifacts"][0]["signature"] =
            json!({"name":signature_name,"url":format!("{prefix}{signature_name}"),"size":123,"sha256":"b".repeat(64)});
    }
    let body = serde_json::to_vec(&value).unwrap();
    let url = format!("{prefix}NIGHTLY.json");
    let mut item = json!({"draft":false,"prerelease":true,"tag_name":tag,"published_at":"2026-11-20T16:00:00Z","assets":[
        {"name":name,"browser_download_url":format!("{prefix}{name}"),"size":123,"digest":format!("sha256:{}","a".repeat(64))},
        {"name":"NIGHTLY.json","browser_download_url":url,"size":body.len(),"digest":format!("sha256:{:x}",Sha256::digest(&body))}]});
    if linux {
        item["assets"].as_array_mut().unwrap().push(json!({"name":signature_name,"browser_download_url":format!("{prefix}{signature_name}"),"size":123,"digest":format!("sha256:{}","b".repeat(64))}));
    }
    (item, url, body)
}
fn ordinary(index: usize) -> Value {
    json!({"draft":false,"prerelease":false,"tag_name":format!("v9.0.{index}"),"assets":[]})
}
fn fixtures(items: Vec<Value>, resources: Vec<(String, Vec<u8>)>) -> BTreeMap<String, Vec<u8>> {
    let mut data: BTreeMap<_, _> = resources.into_iter().collect();
    data.insert(api(1), serde_json::to_vec(&items).unwrap());
    data
}
fn ask(data: &BTreeMap<String, Vec<u8>>) -> Outcome {
    lookup(app(), platform(), NOW, &mut |url, _, _, _| Ok(data.get(url).cloned()), &|| Duration::ZERO, &|| true)
}
pub(crate) fn verified(run: u64) -> VerifiedRelease {
    let (item, _, body) = candidate(&tag(run), true);
    let release = artcraft_launcher_core::release::parse_github_release(&item.to_string(), app().repo).unwrap();
    crate::nightly::verified_descriptor(app(), release, &body, platform()).unwrap().unwrap()
}

#[test]
fn complete_lookup_uses_semver_and_checks_compatible_coverage_not_publication_order() {
    let (mut newer, nu, nb) = candidate(&tag(20), true);
    let (mut older, ou, ob) = candidate(&tag(10), true);
    newer["published_at"] = json!("2026-11-20T16:00:00Z");
    older["published_at"] = json!("2026-11-21T16:00:00Z");
    let (unsupported, uu, ub) = candidate(&tag(30), false);
    let data = fixtures(vec![older, newer, unsupported], vec![(nu, nb), (ou, ob), (uu, ub)]);
    let Outcome::Verified(selected) = ask(&data) else { panic!("complete compatible lookup should select") };
    assert_eq!(selected.release().tag, tag(20));
}

#[test]
fn valid_unsupported_descriptor_is_authoritative_but_invalid_higher_is_indeterminate() {
    let (unsupported, url, body) = candidate(&tag(30), false);
    assert!(matches!(ask(&fixtures(vec![unsupported], vec![(url, body)])), Outcome::NoCompatibleBuild));
    let (good, gu, gb) = candidate(&tag(10), true);
    let (bad, bu, mut bb) = candidate(&tag(20), true);
    bb.push(b' ');
    assert!(matches!(ask(&fixtures(vec![good, bad], vec![(gu, gb), (bu, bb)])), Outcome::Indeterminate(_)));
    let invalid = json!({"draft":false,"prerelease":true,"tag_name":"v1.0.0-nightly.20261120.001.1.gabcdefabcdef","assets":[]});
    assert!(matches!(ask(&fixtures(vec![invalid], vec![])), Outcome::Indeterminate(_)));
    assert!(matches!(ask(&fixtures(vec![], vec![])), Outcome::NoCompatibleBuild));
}

#[test]
fn mixed_full_pages_continue_until_complete_and_budget_exhaustion_discards_seen_candidate() {
    let (item, url, body) = candidate(&tag(20), true);
    let mut data = fixtures((0..100).map(ordinary).collect(), vec![(url.clone(), body.clone())]);
    data.insert(api(2), serde_json::to_vec(&vec![item.clone()]).unwrap());
    assert!(matches!(ask(&data), Outcome::Verified(_)));
    let mut first: Vec<_> = (0..99).map(ordinary).collect();
    first.push(item);
    data.insert(api(1), serde_json::to_vec(&first).unwrap());
    for page in 2..=MAX_PAGES {
        data.insert(api(page), serde_json::to_vec(&(0..100).map(|i| ordinary(i + page * 100)).collect::<Vec<_>>()).unwrap());
    }
    let mut requests = 0;
    let outcome = lookup(
        app(),
        platform(),
        NOW,
        &mut |url, _, _, _| {
            requests += 1;
            Ok(data.get(url).cloned())
        },
        &|| Duration::ZERO,
        &|| true,
    );
    assert!(matches!(outcome, Outcome::Indeterminate(_)));
    assert_eq!(requests, MAX_PAGES, "all bounded pages, no unseen sixth page or premature descriptor fetch");
}

#[test]
fn descriptor_request_budget_is_indeterminate_before_a_compatible_winner() {
    let mut items = Vec::new();
    let mut resources = Vec::new();
    for run in 1..=MAX_REQUESTS + 2 {
        let (item, url, body) = candidate(&tag(run as u64), false);
        items.push(item);
        resources.push((url, body));
    }
    let data = fixtures(items, resources);
    let mut requests = 0;
    let outcome = lookup(
        app(),
        platform(),
        NOW,
        &mut |url, _, _, _| {
            requests += 1;
            Ok(data.get(url).cloned())
        },
        &|| Duration::ZERO,
        &|| true,
    );
    assert!(matches!(outcome, Outcome::Indeterminate(_)));
    assert_eq!(requests, MAX_REQUESTS);
}

#[test]
fn elapsed_and_returned_byte_limits_discard_partial_answers() {
    let elapsed = Cell::new(Duration::ZERO);
    let mut calls = 0;
    let result = lookup(
        app(),
        platform(),
        NOW,
        &mut |_, _, remaining, _| {
            assert!(remaining <= MAX_TIME);
            calls += 1;
            elapsed.set(MAX_TIME);
            Ok(Some(b"[]".to_vec()))
        },
        &|| elapsed.get(),
        &|| true,
    );
    assert!(matches!(result, Outcome::Indeterminate(_)));
    assert_eq!(calls, 1);
    let result = lookup(app(), platform(), NOW, &mut |_, max, _, _| Ok(Some(vec![b' '; max + 1])), &|| Duration::ZERO, &|| true);
    assert!(matches!(result, Outcome::Indeterminate(_)));
}

#[test]
fn cumulative_returned_byte_budget_is_indeterminate_with_candidate_metadata_and_incomplete_coverage() {
    let (item, descriptor_url, _) = candidate(&tag(20), true);
    let mut first: Vec<_> = (0..99).map(ordinary).collect();
    first.push(item);
    let remainder = 1024;
    let mut calls = 0;
    let mut returned_bytes = 0;
    let mut caps = Vec::new();
    let outcome = lookup(
        app(),
        platform(),
        NOW,
        &mut |url, max, _, _| {
            calls += 1;
            assert_ne!(url, descriptor_url, "incomplete page coverage must not fetch a descriptor");
            assert_eq!(url, api(calls), "all requests must cover release pages in order");
            caps.push(max);
            if calls == MAX_PAGES {
                assert_eq!(max, remainder, "the fifth page receives the positive remaining total budget");
                assert_eq!(returned_bytes, MAX_BYTES - remainder);
                return Err(failure("The remaining total byte budget cannot cover this page."));
            }
            let items = if url == api(1) { first.clone() } else { (0..100).map(ordinary).collect() };
            let mut body = serde_json::to_vec(&items).unwrap();
            body.resize(if calls == 1 { MAX_PAGE_BYTES - remainder } else { MAX_PAGE_BYTES }, b' ');
            returned_bytes += body.len();
            Ok(Some(body))
        },
        &|| Duration::ZERO,
        &|| true,
    );
    assert!(matches!(outcome, Outcome::Indeterminate(_)));
    assert_eq!(calls, MAX_PAGES);
    assert_eq!(returned_bytes, MAX_BYTES - remainder);
    assert!(caps[..MAX_PAGES - 1].iter().all(|max| *max == MAX_PAGE_BYTES));
    assert_eq!(caps.last(), Some(&remainder));
}

#[test]
fn fresh_off_and_off_during_a_response_make_no_followup_request_or_selection() {
    let mut calls = 0;
    let off = lookup(
        app(),
        platform(),
        NOW,
        &mut |_, _, _, _| {
            calls += 1;
            Ok(Some(b"[]".to_vec()))
        },
        &|| Duration::ZERO,
        &|| false,
    );
    assert!(matches!(off, Outcome::Indeterminate(_)));
    assert_eq!(calls, 0);
    let enabled = Cell::new(true);
    let (item, _, _) = candidate(&tag(20), true);
    let mut calls = 0;
    let later_off = lookup(
        app(),
        platform(),
        NOW,
        &mut |_, _, _, _| {
            calls += 1;
            enabled.set(false);
            Ok(Some(serde_json::to_vec(&vec![item.clone()]).unwrap()))
        },
        &|| Duration::ZERO,
        &|| enabled.get(),
    );
    assert!(matches!(later_off, Outcome::Indeterminate(_)));
    assert_eq!(calls, 1);
}

#[test]
fn metadata_keeps_attempt_and_verified_success_distinct_without_body_or_token_cache() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    let key = key(app(), platform());
    let mut state = State::default();
    assert_eq!(state.begin(std::slice::from_ref(&key), &Default::default(), NOW, false, true).as_slice(), std::slice::from_ref(&key));
    state.attempt(&key, NOW);
    state.persist_outcome(&paths, &key, NOW, &Outcome::Verified(Box::new(verified(20)))).unwrap();
    state.finish();
    assert!(state.fresh(&key, NOW));
    let later = NOW + EVERY;
    assert!(!state.begin(std::slice::from_ref(&key), &Default::default(), later, false, true).is_empty());
    state.attempt(&key, later);
    let error = Outcome::Indeterminate(NightlyHttpError { over_budget: false, why: "offline".into(), retry_at: Some(later + 120), route: None });
    let (record, _) = state.persist_outcome(&paths, &key, later, &error).unwrap();
    state.finish();
    assert_eq!(record.attempted_at, Some(later));
    assert_eq!(record.verified_at, Some(NOW));
    assert!(record.status(false, None).stale);
    assert_eq!(record.tag, Some(tag(20)));
    assert!(!state.fresh(&key, later));
    let restored = State::load(&paths);
    assert_eq!(restored.record(&key).verified_at, Some(NOW));
    assert!(restored.record(&key).status(false, None).stale);
    let disk = std::fs::read_to_string(paths.nightly_checks()).unwrap();
    assert!(!disk.contains("assets"));
    assert!(!disk.contains("source_commit"));
    assert!(!paths.release_cache().exists());
}

#[test]
fn six_hour_boundaries_manual_coalescing_and_clock_rollback_are_explicit() {
    let key = key(app(), platform());
    let mut state = State::default();
    assert!(state.begin(std::slice::from_ref(&key), &Default::default(), NOW, false, false).is_empty());
    assert!(!state.begin(std::slice::from_ref(&key), &Default::default(), NOW, false, true).is_empty());
    state.attempt(&key, NOW);
    state.finish();
    assert!(state.begin(std::slice::from_ref(&key), &Default::default(), NOW + EVERY - 1, false, true).is_empty());
    assert!(state.begin(std::slice::from_ref(&key), &Default::default(), NOW + 59, true, true).is_empty());
    assert!(!state.begin(std::slice::from_ref(&key), &Default::default(), NOW + 60, true, true).is_empty());
    state.attempt(&key, NOW + 60);
    state.finish();
    assert!(!state.begin(std::slice::from_ref(&key), &Default::default(), NOW + 60 + EVERY, false, true).is_empty());
    state.attempt(&key, NOW + 60 + EVERY);
    state.finish();
    assert!(
        !state.begin(std::slice::from_ref(&key), &Default::default(), NOW - 60, false, true).is_empty(),
        "future attempts are stale after rollback"
    );
    state.attempt(&key, NOW - 60);
    state.finish();
    state.outcome(
        &key,
        NOW,
        &Outcome::Indeterminate(NightlyHttpError { over_budget: false, why: "limited".into(), retry_at: Some(NOW + 120), route: None }),
    );
    assert!(
        state.begin(std::slice::from_ref(&key), &Default::default(), NOW - 120, true, true).is_empty(),
        "rollback never bypasses an absolute server backoff"
    );
    assert!(state.begin(std::slice::from_ref(&key), &Default::default(), NOW + 119, true, true).is_empty());
    assert!(!state.begin(std::slice::from_ref(&key), &Default::default(), NOW + 120, true, true).is_empty());
}

#[test]
fn simultaneous_manual_calls_share_one_inflight_lease() {
    let state = std::sync::Arc::new(std::sync::Mutex::new(State::default()));
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(12));
    let handles: Vec<_> = (0..12)
        .map(|_| {
            let state = state.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                !state.lock().unwrap().begin(&[key(app(), platform())], &Default::default(), NOW, true, true).is_empty()
            })
        })
        .collect();
    let starts = handles.into_iter().map(|thread| usize::from(thread.join().unwrap())).sum::<usize>();
    assert_eq!(starts, 1);
}

#[cfg(unix)]
#[test]
fn scheduling_write_refuses_shared_or_aliased_files_without_touching_stable_data() {
    let temp = tempfile::tempdir().unwrap();
    let stable = Paths::under(&temp.path().canonicalize().unwrap());
    std::fs::create_dir_all(&stable.data).unwrap();
    std::fs::write(stable.manifest(), b"stable sentinel").unwrap();
    let paths = stable.clone().for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    std::fs::create_dir_all(&paths.data).unwrap();
    std::fs::hard_link(stable.manifest(), paths.nightly_checks()).unwrap();
    let state = State::default();
    assert!(state.save(&paths).is_err());
    assert_eq!(std::fs::read(stable.manifest()).unwrap(), b"stable sentinel");
    std::fs::remove_file(paths.nightly_checks()).unwrap();
    std::os::unix::fs::symlink(stable.manifest(), paths.nightly_checks()).unwrap();
    assert!(state.save(&paths).is_err());
    assert_eq!(std::fs::read(stable.manifest()).unwrap(), b"stable sentinel");
}

#[test]
fn final_coverage_checks_deadline_after_the_last_descriptor_validation_boundary() {
    let (item, url, body) = candidate(&tag(20), true);
    let data = fixtures(vec![item], vec![(url.clone(), body)]);
    let elapsed = Cell::new(Duration::ZERO);
    let final_response = Cell::new(false);
    let outcome = lookup(
        app(),
        platform(),
        NOW,
        &mut |asked, _, _, _| {
            if asked == url {
                final_response.set(true);
            }
            Ok(data.get(asked).cloned())
        },
        &|| elapsed.get(),
        &|| {
            if final_response.replace(false) {
                elapsed.set(MAX_TIME);
            }
            true
        },
    );
    assert!(matches!(outcome, Outcome::Indeterminate(_)));
}

#[test]
fn unknown_publication_or_channel_flags_never_become_authoritative_absence() {
    let unknown = json!({"tag_name":"v1.0.0-nightly.20261120.20.1.gabcdefabcdef","assets":[]});
    assert!(matches!(ask(&fixtures(vec![unknown], vec![])), Outcome::Indeterminate(_)));
}

/// Authored normal producer fixture: checksums plus isolation descriptor are distinct GETs.
fn producer_candidate(tag: &str, linux: bool) -> (Value, Vec<(String, Vec<u8>)>) {
    let (mut item, descriptor_url, body) = candidate(tag, linux);
    let assets = item["assets"].as_array_mut().unwrap();
    let sums: String = assets
        .iter()
        .map(|asset| format!("{}  {}\n", asset["digest"].as_str().unwrap().strip_prefix("sha256:").unwrap(), asset["name"].as_str().unwrap()))
        .collect();
    let sums_url = format!("https://github.com/{}/releases/download/{tag}/SHA256SUMS.txt", app().repo);
    assets.push(json!({"name":"SHA256SUMS.txt","browser_download_url":sums_url,"size":sums.len()}));
    (item, vec![(descriptor_url, body), (sums_url, sums.into_bytes())])
}

#[test]
fn retained_two_resource_history_is_order_independent_and_only_verifies_the_winner() {
    for reverse in [false, true] {
        let mut items = Vec::new();
        let mut resources = Vec::new();
        for run in 1..=20 {
            let (item, files) = producer_candidate(&tag(run), true);
            items.push(item);
            resources.extend(files);
        }
        if reverse {
            items.reverse();
        }
        let data = fixtures(items, resources);
        let mut asked = Vec::new();
        let outcome = lookup(
            app(),
            platform(),
            NOW,
            &mut |url, _, _, _| {
                asked.push(url.to_owned());
                Ok(data.get(url).cloned())
            },
            &|| Duration::ZERO,
            &|| true,
        );
        let Outcome::Verified(winner) = outcome else { panic!("normal retained history must remain discoverable") };
        assert_eq!(winner.release().tag, tag(20));
        assert_eq!(asked.len(), 3, "one complete page and the winning checksums/descriptor, not every older body");
        assert!(asked[1..].iter().all(|url| url.contains(&format!("/{}/", tag(20)))));
    }
}

#[test]
fn higher_unsupported_contenders_are_verified_before_the_compatible_winner() {
    let (lower, lower_files) = producer_candidate(&tag(10), true);
    let (winner, winner_files) = producer_candidate(&tag(20), true);
    let (higher, higher_files) = producer_candidate(&tag(30), false);
    let data = fixtures(vec![lower, higher, winner], lower_files.into_iter().chain(winner_files).chain(higher_files).collect());
    let mut asked = Vec::new();
    let outcome = lookup(
        app(),
        platform(),
        NOW,
        &mut |url, _, _, _| {
            asked.push(url.to_owned());
            Ok(data.get(url).cloned())
        },
        &|| Duration::ZERO,
        &|| true,
    );
    let Outcome::Verified(winner) = outcome else { panic!("valid unsupported row cannot hide a compatible lower version") };
    assert_eq!(winner.release().tag, tag(20));
    assert_eq!(asked.len(), 5);
    assert!(!asked.iter().any(|url| url.contains(&format!("/{}/", tag(10)))));
    assert!(asked[1].contains(&tag(30)));
    assert!(asked[3].contains(&tag(20)));
}

#[test]
fn invalid_potential_winner_refuses_but_dominated_descriptor_body_is_unnecessary() {
    for invalid_is_higher in [false, true] {
        let (valid, vu, vb) = candidate(&tag(20), true);
        let bad_tag = tag(if invalid_is_higher { 30 } else { 10 });
        let (bad, bu, mut bb) = candidate(&bad_tag, true);
        bb.push(b' ');
        let data = fixtures(vec![bad, valid], vec![(vu, vb), (bu.clone(), bb)]);
        let mut asked = Vec::new();
        let outcome = lookup(
            app(),
            platform(),
            NOW,
            &mut |url, _, _, _| {
                asked.push(url.to_owned());
                Ok(data.get(url).cloned())
            },
            &|| Duration::ZERO,
            &|| true,
        );
        if invalid_is_higher {
            assert!(matches!(outcome, Outcome::Indeterminate(_)));
            assert!(asked.contains(&bu));
        } else {
            let Outcome::Verified(winner) = outcome else { panic!("dominated invalid body is not winner evidence") };
            assert_eq!(winner.release().tag, tag(20));
            assert!(!asked.contains(&bu));
        }
    }
}

#[test]
fn equal_semver_build_metadata_and_optional_v_use_the_same_lexical_identity_tie() {
    let canonical = tag(20);
    let bare = canonical.strip_prefix('v').unwrap().to_owned();
    for (left, right) in [(canonical.clone(), bare), (format!("{canonical}+zzz"), format!("{canonical}+aaa"))] {
        for reverse in [false, true] {
            let (a, au, ab) = candidate(&left, true);
            let (b, bu, bb) = candidate(&right, true);
            let mut items = vec![a, b];
            if reverse {
                items.reverse();
            }
            let data = fixtures(items, vec![(au, ab), (bu, bb)]);
            let outcome = ask(&data);
            let Outcome::Verified(winner) = outcome else { panic!("equal-precedence canonical identities must remain verifiable; got {outcome:?}") };
            assert_eq!(winner.release().tag, left.clone().min(right.clone()));
        }
    }
}

#[test]
fn malformed_existing_metadata_is_not_fresh_absence_and_requires_valid_reload() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    let row = key(app(), platform());
    let mut fresh = State::load(&paths);
    assert!(!fresh.begin(std::slice::from_ref(&row), &Default::default(), NOW, false, true).is_empty());
    fresh.save(&paths).unwrap();
    fresh.finish();
    let valid = std::fs::read(paths.nightly_checks()).unwrap();
    std::fs::write(paths.nightly_checks(), b"malformed existing metadata").unwrap();
    let mut blocked = State::load(&paths);
    assert!(blocked.record(&row).message.is_some());
    assert!(blocked.begin(std::slice::from_ref(&row), &Default::default(), NOW + EVERY, true, true).is_empty());
    assert!(blocked.save(&paths).is_err());
    assert!(blocked.prepare(&paths).is_err());
    assert_eq!(std::fs::read(paths.nightly_checks()).unwrap(), b"malformed existing metadata");
    std::fs::remove_file(paths.nightly_checks()).unwrap();
    assert!(blocked.prepare(&paths).is_err(), "absence after an error is not a reset");
    std::fs::write(paths.nightly_checks(), valid).unwrap();
    blocked.prepare(&paths).unwrap();
    assert!(blocked.record(&row).message.is_none());
    assert!(!blocked.begin(std::slice::from_ref(&row), &Default::default(), NOW + EVERY, true, true).is_empty());
}

#[test]
fn review_probe_ordinary_release_tags_do_not_poison_nightly_lookup() {
    let (nightly, url, body) = candidate(&tag(20), true);
    let ordinary = json!({"draft":false,"prerelease":false,"tag_name":"release/2026","assets":[]});
    let data = fixtures(vec![ordinary, nightly], vec![(url, body)]);
    let outcome = ask(&data);
    assert!(matches!(outcome, Outcome::Verified(_)), "an explicitly ordinary tag must not poison compatible Nightly coverage");
    for uncertain in
        [json!({"draft":false,"tag_name":"release/2026","assets":[]}), json!({"draft":false,"prerelease":true,"tag_name":"release/2026","assets":[]})]
    {
        assert!(
            matches!(ask(&fixtures(vec![uncertain], vec![])), Outcome::Indeterminate(_)),
            "a missing flag or malformed potential pre-release remains indeterminate"
        );
    }
}

#[test]
fn shared_selection_core_and_native_rank_one_mixed_canonical_list_identically() {
    use artcraft_launcher_core::protocol::VersionTrack;
    let high = tag(20);
    let bare = high.strip_prefix('v').unwrap();
    let expected = format!("{bare}+aaa");
    let tags = [tag(10), format!("{high}+zzz"), format!("{high}+aaa"), format!("{bare}+zzz"), expected.clone()];
    let mut items = Vec::new();
    let mut winner_body = None;
    for (index, tag) in tags.iter().enumerate() {
        let (mut item, url, body) = candidate(tag, true);
        item["published_at"] = json!(if index == 0 { "2026-11-21T16:00:00Z" } else { "2026-11-20T16:00:00Z" });
        if tag == &expected {
            winner_body = Some((url, body));
        }
        items.push(item);
    }
    items.push(ordinary(0));
    items.push(json!({"draft":false,"prerelease":true,"tag_name":"v9.0.0-beta.1","assets":[]}));
    for rotation in 0..3 {
        let mut permutation = items.clone();
        permutation.rotate_left(rotation);
        if rotation == 1 {
            permutation.reverse();
        }
        let core = artcraft_launcher_core::release::parse_github_versions(&serde_json::to_string(&permutation).unwrap(), app().repo).unwrap();
        let selected = artcraft_launcher_core::release::choose_version(&core, &VersionTrack::Nightly).unwrap();
        assert_eq!(selected.tag, expected);
        // Only the winner's body exists: dominated descriptor bodies are not newly fetched.
        let data = fixtures(permutation, vec![winner_body.clone().unwrap()]);
        let Outcome::Verified(native) = ask(&data) else { panic!("canonical mixed-list lookup must verify the shared core winner") };
        assert_eq!(native.release().tag, selected.tag);
    }
}
#[test]
fn shared_selection_native_missing_winning_evidence_is_not_an_ordinary_checksum_filter() {
    use artcraft_launcher_core::protocol::VersionTrack;
    let (low, url, body) = candidate(&tag(10), true);
    let (mut high, _, _) = candidate(&tag(20), true);
    high["assets"] = json!([]);
    let items = vec![low, high];
    let core = artcraft_launcher_core::release::parse_github_versions(&serde_json::to_string(&items).unwrap(), app().repo).unwrap();
    assert_eq!(artcraft_launcher_core::release::choose_version(&core, &VersionTrack::Nightly).unwrap().tag, tag(10));
    assert!(
        matches!(ask(&fixtures(items, vec![(url, body)])), Outcome::Indeterminate(_)),
        "the native channel must not silently turn missing winning evidence into a lower verified selection"
    );
}
#[test]
fn shared_selection_unconfigured_platform_lookup_refuses_before_any_network_body() {
    let mut requests = 0;
    let result = lookup(
        app(),
        // Intel Macs have no Nightly row; Apple silicon is admitted by its pinned signing team.
        Platform { os: Os::MacOs, arch: Arch::X64 },
        NOW,
        &mut |_, _, _, _| {
            requests += 1;
            Ok(None)
        },
        &|| Duration::ZERO,
        &|| true,
    );
    assert!(matches!(result, Outcome::Indeterminate(_)));
    assert_eq!(requests, 0);
}

#[test]
fn signed_catalog_selects_all_due_apps_without_the_fallback_cap() {
    let keys: Vec<_> = (0..15).map(|index| format!("app-{index:02}")).collect();
    let mut state = State::default();
    assert_eq!(state.begin(&keys, &BTreeSet::new(), NOW, false, true), keys);
}

pub(crate) fn catalog_fixture(tag: &str, linux: bool) -> (artcraft_launcher_core::feed::Feed, String, Vec<u8>) {
    use artcraft_launcher_core::feed::{Feed, FeedApp, FeedRelease};
    let (item, url, body) = candidate(tag, linux);
    let release = artcraft_launcher_core::release::parse_github_release(&item.to_string(), app().repo).unwrap();
    let feed = Feed {
        channel_aware: true,
        last_fetched: Some(NOW),
        apps: [(
            app().id.into(),
            FeedApp {
                repo: Some(app().repo.into()),
                fetched_at: Some(NOW),
                nightly: Some(FeedRelease {
                    tag: release.tag,
                    published_at: release.published_at,
                    reconciled_at: Some(NOW),
                    prerelease: true,
                    assets: release.assets.into_iter().map(|a| (a.name, a.size, a.url, a.sha256)).collect(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    (feed, url, body)
}

#[test]
fn complete_catalog_candidate_uses_only_descriptor_then_reuses_same_verified_identity() {
    let (feed, descriptor_url, body) = catalog_fixture(&tag(20), true);
    // The fixture represents an already verified signed document. Signature verification is
    // separately tested at the ingestion boundary; this tests the native selection boundary.
    let release = catalog_candidate(&feed, app(), NOW + 1, None).unwrap();
    let mut calls = Vec::new();
    let verified = verify_catalog(
        app(),
        platform(),
        NOW + 1,
        (release.clone(), None),
        &mut |url, _, _, _| {
            calls.push(url.to_owned());
            Ok(Some(body.clone()))
        },
        &|| Duration::ZERO,
        &|| true,
    )
    .unwrap()
    .unwrap();
    assert_eq!(calls, [descriptor_url]);
    assert_eq!(verified.release().tag, tag(20));
    let again = verify_catalog(
        app(),
        platform(),
        NOW + 2,
        (release, Some(&verified)),
        &mut |_, _, _, _| panic!("unchanged catalog needs no GitHub request"),
        &|| Duration::ZERO,
        &|| true,
    )
    .unwrap()
    .unwrap();
    assert_eq!(again.release().tag, tag(20));
}

#[test]
fn stale_missing_or_incomplete_catalog_and_a_newer_remembered_tag_require_github() {
    let (mut feed, _, _) = catalog_fixture(&tag(20), true);
    assert!(catalog_candidate(&feed, app(), NOW + 2 * 3600 + 1, None).is_none());
    assert!(catalog_candidate(&feed, app(), NOW + 1, Some(&tag(30))).is_none());
    feed.apps.get_mut(app().id).unwrap().nightly.as_mut().unwrap().published_at = None;
    assert!(catalog_candidate(&feed, app(), NOW + 1, None).is_none());
    feed.apps.get_mut(app().id).unwrap().nightly = None;
    assert!(catalog_candidate(&feed, app(), NOW + 1, None).is_none());
}

#[test]
fn catalog_without_the_current_platform_target_is_not_authoritative_absence() {
    let (feed, _, body) = catalog_fixture(&tag(20), false);
    let release = catalog_candidate(&feed, app(), NOW + 1, None).unwrap();
    let selected =
        verify_catalog(app(), platform(), NOW + 1, (release, None), &mut |_, _, _, _| Ok(Some(body.clone())), &|| Duration::ZERO, &|| true).unwrap();
    assert!(selected.is_none(), "caller must fall back to other GitHub candidates");
}

#[test]
fn catalog_uses_each_admitted_app_and_platform_row() {
    use artcraft_launcher_core::feed::{Feed, FeedApp, FeedRelease};
    let mut checked = 0;
    for app in artcraft_launcher_core::hosted_catalog::apps().iter().filter(|app| app.has_separate_nightly_channel()) {
        for (platform, os, arch, format, suffix) in [
            (Platform { os: Os::Linux, arch: Arch::X64 }, "linux", "x86_64", "tar_gz", "linux-x86_64-nightly.tar.gz"),
            (Platform { os: Os::MacOs, arch: Arch::Arm64 }, "macos", "aarch64", "portable_zip", "macos-aarch64-nightly.zip"),
            (Platform { os: Os::Windows, arch: Arch::X64 }, "windows", "x86_64", "portable_zip", "windows-x86_64-nightly.zip"),
        ] {
            let adapter = crate::nightly_profile::admit_new(app, platform).unwrap();
            let tag = tag(20);
            let version = version::parse(&tag).unwrap();
            let prefix = format!("https://github.com/{}/releases/download/{tag}/", app.repo);
            let name = format!("{}-{version}-{suffix}", app.id);
            let url = format!("{prefix}{name}");
            let sha = "a".repeat(64);
            let mut artifact = json!({"target":{"os":os,"arch":arch,"format":format}, "asset":{"name":name,"url":url,"size":123,"sha256":sha},"isolation":{"package_identity":format!("ai.storyteller.{}.nightly",app.id),"profile_contract":"nightly","profile_version":1,"associations":"none"}});
            let mut assets = vec![(name.clone(), 123, url, Some(sha))];
            if os == "linux" {
                let signature = format!("{name}.asc");
                let url = format!("{prefix}{signature}");
                let sha = "b".repeat(64);
                artifact["signature"] = json!({"name":signature,"url":url,"size":123,"sha256":sha});
                assets.push((signature, 123, url, Some(sha)));
            }
            let descriptor = serde_json::to_vec(&json!({"schema":"craft-nightly/v2","channel":"nightly","app":app.id,"repository":app.repo,"tag":tag,"source_commit":"abcdefabcdefabcdefabcdefabcdefabcdefabcd","published_at":NOW,"artifacts":[artifact]})).unwrap();
            let descriptor_url = format!("{prefix}NIGHTLY.json");
            assets.push(("NIGHTLY.json".into(), descriptor.len() as u64, descriptor_url.clone(), Some(format!("{:x}", Sha256::digest(&descriptor)))));
            let feed = Feed {
                channel_aware: true,
                last_fetched: Some(NOW),
                apps: [(
                    app.id.into(),
                    FeedApp {
                        repo: Some(app.repo.into()),
                        fetched_at: Some(NOW),
                        nightly: Some(FeedRelease {
                            tag,
                            published_at: Some(NOW),
                            reconciled_at: Some(NOW),
                            prerelease: true,
                            assets,
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )]
                .into(),
                ..Default::default()
            };
            let release = catalog_candidate(&feed, app, NOW + 1, None).unwrap();
            let result = verify_catalog(
                app,
                platform,
                NOW + 1,
                (release, None),
                &mut |url, _, _, _| {
                    assert_eq!(url, descriptor_url);
                    Ok(Some(descriptor.clone()))
                },
                &|| Duration::ZERO,
                &|| true,
            )
            .unwrap()
            .unwrap();
            assert_eq!(result.adapter(), adapter);
            checked += 1;
        }
    }
    assert_eq!(checked, 3 * artcraft_launcher_core::hosted_catalog::apps().iter().filter(|app| app.has_separate_nightly_channel()).count());
}

#[test]
fn catalog_first_lookup_preserves_fallback_selection_and_the_request_allowance() {
    let (feed, descriptor_url, body) = catalog_fixture(&tag(20), true);
    let release = catalog_candidate(&feed, app(), NOW + 1, None).unwrap();
    let mut used = DISCOVERY_PER_SWEEP;
    let mut calls = Vec::new();
    let answer = lookup_prefer_catalog(
        app(),
        platform(),
        NOW + 1,
        LookupPolicy {
            candidate: Some(release.clone()),
            previous: None,
            backoff: None,
            github_blocked: false,
            before_lookup: &mut || Ok(()),
            manual: false,
            installed: false,
            fallback_used: &mut used,
        },
        &mut |url, _, _, _| {
            calls.push(url.to_owned());
            Ok(Some(body.clone()))
        },
        &|| Duration::ZERO,
        &|| true,
    )
    .unwrap();
    assert_eq!(answer.1, Origin::ArtCraftApi);
    let Outcome::Verified(verified) = answer.0 else { panic!("catalog candidate must verify") };
    assert_eq!(calls, [descriptor_url]);
    assert_eq!(used, DISCOVERY_PER_SWEEP);
    let answer = lookup_prefer_catalog(
        app(),
        platform(),
        NOW + 2,
        LookupPolicy {
            candidate: Some(release),
            previous: Some(&verified),
            backoff: None,
            github_blocked: false,
            before_lookup: &mut || Ok(()),
            manual: false,
            installed: false,
            fallback_used: &mut used,
        },
        &mut |_, _, _, _| panic!("unchanged candidate needs no request"),
        &|| Duration::ZERO,
        &|| true,
    )
    .unwrap();
    assert!(matches!(answer, (Outcome::Verified(_), Origin::ArtCraftApi)));
    assert!(
        lookup_prefer_catalog(
            app(),
            platform(),
            NOW + 2,
            LookupPolicy {
                candidate: None,
                previous: None,
                backoff: None,
                github_blocked: false,
                before_lookup: &mut || Ok(()),
                manual: false,
                installed: false,
                fallback_used: &mut used
            },
            &mut |_, _, _, _| panic!("cap must defer missing catalog entries"),
            &|| Duration::ZERO,
            &|| true
        )
        .is_none()
    );

    let (api_row, api_descriptor, api_body) = candidate(&tag(10), true);
    let data = fixtures(vec![api_row], vec![(api_descriptor, api_body)]);
    let (unsupported_feed, unsupported_url, unsupported_body) = catalog_fixture(&tag(20), false);
    let unsupported = catalog_candidate(&unsupported_feed, app(), NOW + 1, None).unwrap();
    let mut used = 0;
    let mut asked = Vec::new();
    let answer = lookup_prefer_catalog(
        app(),
        platform(),
        NOW + 1,
        LookupPolicy {
            candidate: Some(unsupported),
            previous: None,
            backoff: None,
            github_blocked: false,
            before_lookup: &mut || Ok(()),
            manual: false,
            installed: false,
            fallback_used: &mut used,
        },
        &mut |url, _, _, _| {
            asked.push(url.to_owned());
            if url == unsupported_url { Ok(Some(unsupported_body.clone())) } else { Ok(data.get(url).cloned()) }
        },
        &|| Duration::ZERO,
        &|| true,
    )
    .unwrap();
    assert_eq!(answer.1, Origin::GitHub);
    assert!(matches!(answer.0,Outcome::Verified(v) if v.release().tag==tag(10)));
    assert_eq!(used, 1);
    assert_eq!(asked[0], unsupported_url);
    assert_eq!(asked[1], api(1));
}

#[test]
fn catalog_first_lookup_respects_backoff_and_falls_back_if_descriptor_is_unavailable() {
    let (feed, _, _) = catalog_fixture(&tag(20), true);
    let release = catalog_candidate(&feed, app(), NOW + 1, None).unwrap();
    let mut used = 0;
    let answer = lookup_prefer_catalog(
        app(),
        platform(),
        NOW + 1,
        LookupPolicy {
            candidate: Some(release.clone()),
            previous: None,
            backoff: Some(NOW + 600),
            github_blocked: false,
            before_lookup: &mut || panic!("backoff is not an attempt"),
            manual: true,
            installed: false,
            fallback_used: &mut used,
        },
        &mut |_, _, _, _| panic!("no network during backoff"),
        &|| Duration::ZERO,
        &|| true,
    );
    assert!(answer.is_none());
    let answer = lookup_prefer_catalog(
        app(),
        platform(),
        NOW + 1,
        LookupPolicy {
            candidate: Some(release.clone()),
            previous: None,
            backoff: None,
            github_blocked: false,
            before_lookup: &mut || Ok(()),
            manual: true,
            installed: false,
            fallback_used: &mut used,
        },
        &mut |_, _, _, _| Err(NightlyHttpError { over_budget: false, why: "server backoff".into(), retry_at: Some(NOW + 600), route: None }),
        &|| Duration::ZERO,
        &|| true,
    )
    .unwrap();
    assert!(matches!(answer,(Outcome::Indeterminate(e),Origin::ArtCraftApi) if e.retry_at==Some(NOW+600)));
    let mut calls = Vec::new();
    let answer = lookup_prefer_catalog(
        app(),
        platform(),
        NOW + 1,
        LookupPolicy {
            candidate: Some(release),
            previous: None,
            backoff: None,
            github_blocked: false,
            before_lookup: &mut || Ok(()),
            manual: true,
            installed: false,
            fallback_used: &mut used,
        },
        &mut |url, _, _, _| {
            calls.push(url.to_owned());
            if url == api(1) { Ok(Some(b"[]".to_vec())) } else { Ok(None) }
        },
        &|| Duration::ZERO,
        &|| true,
    )
    .unwrap();
    assert!(matches!(answer, (Outcome::NoCompatibleBuild, Origin::GitHub)));
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1], api(1));
}

#[test]
fn catalog_descriptor_failure_counts_as_attempt_when_fallback_is_unavailable() {
    let (feed, descriptor_url, _) = catalog_fixture(&tag(20), true);
    let release = catalog_candidate(&feed, app(), NOW + 1, None).unwrap();
    for github_blocked in [false, true] {
        let mut used = if github_blocked { 0 } else { DISCOVERY_PER_SWEEP };
        let mut attempts = 0;
        let mut requests = 0;
        let answer = lookup_prefer_catalog(
            app(),
            platform(),
            NOW + 1,
            LookupPolicy {
                candidate: Some(release.clone()),
                previous: None,
                backoff: None,
                github_blocked,
                before_lookup: &mut || {
                    attempts += 1;
                    Ok(())
                },
                manual: false,
                installed: false,
                fallback_used: &mut used,
            },
            &mut |url, _, _, _| {
                assert_eq!(url, descriptor_url);
                requests += 1;
                Ok(None)
            },
            &|| Duration::ZERO,
            &|| true,
        );
        assert!(matches!(answer, Some((Outcome::Indeterminate(error), Origin::ArtCraftApi)) if error.why.contains("not found")));
        assert_eq!((attempts, requests), (1, 1));
    }
}

#[test]
fn generated_catalog_time_does_not_refresh_old_reconciliation() {
    let (mut feed, _, _) = catalog_fixture(&tag(20), true);
    let now = NOW + 3 * 3600;
    feed.last_fetched = Some(now);
    let entry = feed.apps.get_mut(app().id).unwrap();
    entry.fetched_at = Some(now);
    assert!(catalog_candidate(&feed, app(), now, None).is_none());
    feed.apps.get_mut(app().id).unwrap().nightly.as_mut().unwrap().reconciled_at = Some(now);
    assert!(catalog_candidate(&feed, app(), now, None).is_some());
    feed.apps.get_mut(app().id).unwrap().nightly.as_mut().unwrap().reconciled_at = None;
    assert!(catalog_candidate(&feed, app(), now, None).is_none());
}

#[test]
fn queued_apps_keep_previous_attempts_across_process_exit_and_server_backoff() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    let keys = vec!["first".to_string(), "second".to_string(), "third".to_string()];
    let mut state = State::default();
    assert_eq!(state.begin(&keys, &Default::default(), NOW, false, true), keys);
    state.attempt("first", NOW);
    state
        .persist_outcome(
            &paths,
            "first",
            NOW,
            &Outcome::Indeterminate(NightlyHttpError { over_budget: false, why: "offline".into(), retry_at: Some(NOW + 120), route: None }),
        )
        .unwrap();
    // Simulate a restart before the other two queued apps reached a lookup.
    let mut restarted = State::load(&paths);
    assert_eq!(restarted.record("first").attempted_at, Some(NOW));
    assert_eq!(restarted.record("second").attempted_at, None);
    assert!(restarted.begin(&keys, &Default::default(), NOW + 119, false, true).is_empty());
    assert_eq!(restarted.begin(&keys, &Default::default(), NOW + 120, false, true), vec!["second", "third"]);
}

#[test]
fn a_refusal_holds_back_only_the_address_that_gave_it() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    let keys = vec!["first".to_string()];
    let accelerator = "https://gh-proxy.org/";
    let mut state = State::default();
    state.set_route(Some(accelerator.into()));
    assert_eq!(state.begin(&keys, &Default::default(), NOW, false, true), keys);
    state
        .persist_outcome(
            &paths,
            "first",
            NOW,
            &Outcome::Indeterminate(NightlyHttpError {
                over_budget: false,
                why: "limited".into(),
                retry_at: Some(NOW + 600),
                route: Some(accelerator.into()),
            }),
        )
        .unwrap();
    state.finish();
    // The accelerator's refusal is its own: the wait keeps it from asking again...
    assert!(state.begin(&keys, &Default::default(), NOW + 1, true, true).is_empty());
    // ...while GitHub directly was never told to wait, so it may ask now.
    state.set_route(None);
    assert_eq!(state.begin(&keys, &Default::default(), NOW + 1, true, true), keys);
    state.finish();
    // Switching back finds the accelerator's wait still standing rather than cleared.
    state.set_route(Some(accelerator.into()));
    assert!(state.begin(&keys, &Default::default(), NOW + 2, true, true).is_empty());
    assert_eq!(state.begin(&keys, &Default::default(), NOW + 601, true, true), keys);
}

#[test]
fn a_builds_verification_wait_belongs_to_the_address_that_gave_it() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    let (feed, _, _) = catalog_fixture(&tag(20), true);
    let listing = catalog_listing(&feed, app(), None).unwrap();
    let accelerator = "https://gh-proxy.org/";
    let mut state = State::default();
    state.set_route(Some(accelerator.into()));
    state.persist_outcome(&paths, "app", NOW, &Outcome::Listed(Box::new(listing))).unwrap();
    state
        .persist_outcome(
            &paths,
            "app",
            NOW,
            &Outcome::VerificationFailed {
                tag: tag(20),
                error: NightlyHttpError { why: "limited".into(), retry_at: Some(NOW + 3600), over_budget: false, route: Some(accelerator.into()) },
            },
        )
        .unwrap();
    // The accelerator's wait holds the build back on the accelerator...
    assert!(state.record("app").verification_retry(&tag(20), Some(accelerator), NOW + 1).is_some());
    assert_eq!(state.record("app").status(true, Some(accelerator)).verification_retry_at, Some(NOW + 3600));
    // ...and nowhere else, so switching address asks the same build again.
    assert!(state.record("app").verification_retry(&tag(20), None, NOW + 1).is_none());
    assert!(state.record("app").status(true, None).verification_retry_at.is_none());
    // A direct refusal is the direct address's own: it does not become the accelerator's wait.
    state.set_route(None);
    state
        .persist_outcome(
            &paths,
            "app",
            NOW + 10,
            &Outcome::VerificationFailed {
                tag: tag(20),
                error: NightlyHttpError { why: "limited".into(), retry_at: Some(NOW + 600), over_budget: false, route: None },
            },
        )
        .unwrap();
    assert_eq!(state.record("app").verification_retry(&tag(20), None, NOW + 11), Some(NOW + 600));
    assert_eq!(
        state.record("app").verification_retry(&tag(20), Some(accelerator), NOW + 11),
        Some(NOW + 3600),
        "the accelerator keeps its own, later deadline"
    );
    // Both waits survive a reload, so switching back after a restart restores the accelerator's.
    let reloaded = State::load(&paths);
    assert_eq!(reloaded.record("app").verification_retry(&tag(20), Some(accelerator), NOW + 11), Some(NOW + 3600));
    assert_eq!(reloaded.record("app").verification_retry(&tag(20), None, NOW + 11), Some(NOW + 600));
}

#[test]
fn a_builds_own_refusal_survives_the_bound_that_keeps_the_file_small() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    let (feed, _, _) = catalog_fixture(&tag(20), true);
    let listing = catalog_listing(&feed, app(), None).unwrap();
    let accelerator = "https://gh-proxy.org/";
    let refused = |run: u64, until: i64, route: Option<&str>| Outcome::VerificationFailed {
        tag: tag(run),
        error: NightlyHttpError { why: "limited".into(), retry_at: Some(until), over_budget: false, route: route.map(str::to_owned) },
    };
    let mut state = State::default();
    // The accelerator holds the published slot with a deadline no direct refusal beats, so every
    // direct refusal is recorded in the history instead of replacing it.
    state.set_route(Some(accelerator.into()));
    state.persist_outcome(&paths, "photocraft", NOW, &refused(20, NOW + 3600, Some(accelerator))).unwrap();
    // Older builds' direct refusals pile up there, because the history only drops a wait when the
    // same build is refused again on the same address.
    state.set_route(None);
    for (step, run) in [21u64, 22, 23, 24].into_iter().enumerate() {
        state.persist_outcome(&paths, "photocraft", NOW + step as i64, &refused(run, NOW + 900 - step as i64 * 100, None)).unwrap();
        state.persist_outcome(&paths, "photocraft", NOW + step as i64, &Outcome::Listed(Box::new(listing.clone()))).unwrap();
    }
    assert_eq!(state.record("photocraft").verification_routes.len(), MAX_VERIFICATION_ROUTES);
    // The history is full, and this refusal's deadline is earlier than every one held there, so
    // evicting the earliest deadline would throw away the wait just recorded.
    state.persist_outcome(&paths, "photocraft", NOW + 10, &refused(25, NOW + 300, None)).unwrap();
    assert_eq!(
        state.record("photocraft").verification_retry(&tag(25), None, NOW + 11),
        Some(NOW + 300),
        "the refusal just recorded still holds back the address that gave it"
    );
    assert!(state.record("photocraft").verification_routes.len() <= MAX_VERIFICATION_ROUTES, "the history stays inside its bound");
}

#[test]
fn changed_descriptor_metadata_on_same_tag_does_not_reuse_old_token() {
    let (feed, _, body) = catalog_fixture(&tag(20), true);
    let mut release = catalog_candidate(&feed, app(), NOW + 1, None).unwrap();
    let verified =
        verify_catalog(app(), platform(), NOW + 1, (release.clone(), None), &mut |_, _, _, _| Ok(Some(body.clone())), &|| Duration::ZERO, &|| true)
            .unwrap()
            .unwrap();
    release.assets.iter_mut().find(|a| a.name == "NIGHTLY.json").unwrap().sha256 = Some("c".repeat(64));
    let mut calls = 0;
    assert!(
        verify_catalog(
            app(),
            platform(),
            NOW + 2,
            (release, Some(&verified)),
            &mut |_, _, _, _| {
                calls += 1;
                Ok(Some(body.clone()))
            },
            &|| Duration::ZERO,
            &|| true
        )
        .is_err()
    );
    assert_eq!(calls, 1);
}

#[test]
fn review_omission_matches_repository_identity_and_expires_from_publication() {
    let now = NOW + 2 * 3600 - 60;
    let mut feed = artcraft_launcher_core::feed::Feed {
        channel_aware: true,
        last_fetched: Some(NOW),
        nightly_absences: [(app().id.into(), "Storytold/PhotoCraft".into())].into(),
        ..Default::default()
    };
    assert_eq!(catalog_omission_time(&feed, app(), now), Some(NOW));
    feed.nightly_absences.insert(app().id.into(), "another/photocraft".into());
    assert!(!catalog_not_listed(&feed, app(), now));
    let mut state = State::default();
    state.outcome("app", now, &Outcome::NotListed { published_at: NOW });
    assert!(state.fresh("app", now));
    assert!(!state.fresh("app", now + 61), "replaying an omission does not give it a new lifetime");
    assert_eq!(state.record("app").verified_at, Some(NOW));
}

#[test]
fn review_followup_live_and_replayed_omissions_share_one_expiry_boundary() {
    let feed = artcraft_launcher_core::feed::Feed {
        channel_aware: true,
        last_fetched: Some(NOW),
        nightly_absences: [(app().id.into(), app().repo.into())].into(),
        ..Default::default()
    };
    for age in [0, 2 * 3600 - 1, 2 * 3600, 2 * 3600 + 1] {
        let now = NOW + age;
        let accepted = catalog_omission_time(&feed, app(), now).is_some();
        let mut state = State::default();
        let record = state.outcome("app", now, &Outcome::NotListed { published_at: NOW });
        assert_eq!(accepted, record.complete, "age {age}: an omission the sweep accepts must also be a complete result");
        assert_eq!(accepted, state.fresh("app", now), "age {age}");
        assert_eq!(accepted, record.status(true, None).valid_until.is_some_and(|until| now <= until), "age {age}");
    }
}

#[test]
fn review_followup_expiry_revalidation_keeps_the_coalescing_window() {
    let keys = vec!["app".to_string()];
    let expiries: BTreeMap<String, i64> = [("app".to_string(), NOW)].into();
    let mut state = State::default();
    assert_eq!(state.begin_at(&keys, &BTreeSet::new(), &expiries, NOW - 1, true, true), keys);
    state.attempt("app", NOW - 1);
    state.finish();
    for manual in [true, false] {
        assert!(
            state.begin_at(&keys, &BTreeSet::new(), &expiries, NOW + 1, manual, true).is_empty(),
            "manual={manual}: an expiry right after a check does not start a second sweep inside the coalescing window"
        );
    }
    assert_eq!(state.begin_at(&keys, &BTreeSet::new(), &expiries, NOW - 1 + 60, false, true), keys, "the automatic expiry wakeup still runs");
    state.attempt("app", NOW + 59);
    state.finish();
    assert!(state.begin_at(&keys, &BTreeSet::new(), &expiries, NOW + 200, false, true).is_empty(), "one revalidation per expiry");
}

#[test]
fn review_startup_survives_failed_scheduling_save_and_retries_transient_failures() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    let keys = vec!["app".to_string()];
    let mut original = State::default();
    original.begin(&keys, &Default::default(), NOW, false, true);
    original.attempt("app", NOW);
    original.persist_outcome(&paths, "app", NOW, &Outcome::Indeterminate(failure("temporarily offline"))).unwrap();
    let mut restarted = State::load(&paths);
    assert_eq!(restarted.begin(&keys, &Default::default(), NOW + 1, false, true), keys);
    // A failed save releases the sweep without ever entering the catalog worker.
    restarted.finish();
    assert_eq!(restarted.begin(&keys, &Default::default(), NOW + 2, false, true), keys);
    restarted.catalog_started();
    restarted.attempt("app", NOW + 2);
    restarted.finish();
    assert!(restarted.begin(&keys, &Default::default(), NOW + 3, false, true).is_empty());
}

#[test]
fn review_verification_deadline_is_exact_durable_and_independent_of_catalog_cadence() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    let (feed, _, _) = catalog_fixture(&tag(20), true);
    let listing = catalog_listing(&feed, app(), None).unwrap();
    let mut state = State::default();
    state.persist_outcome(&paths, "app", NOW, &Outcome::Listed(Box::new(listing.clone()))).unwrap();
    state
        .persist_outcome(
            &paths,
            "app",
            NOW,
            &Outcome::VerificationFailed {
                tag: tag(20),
                error: NightlyHttpError { why: "limited".into(), retry_at: Some(NOW + 3600), over_budget: false, route: None },
            },
        )
        .unwrap();
    let mut reloaded = State::load(&paths);
    assert!(reloaded.backoff(NOW + 1).is_none());
    assert!(reloaded.record("app").verification_retry(&tag(20), None, NOW + 1).is_some());
    assert!(reloaded.record("app").verification_retry(&tag(30), None, NOW + 1).is_none());
    assert!(reloaded.record("app").verification_retry(&tag(20), None, NOW + 3601).is_none());
    reloaded.persist_outcome(&paths, "app", NOW + 1, &Outcome::Listed(Box::new(listing))).unwrap();
    assert!(reloaded.fresh("app", NOW + 1));
    assert!(reloaded.record("app").verification_retry(&tag(20), None, NOW + 1).is_some(), "catalog refresh cannot clear descriptor backoff");
}

/// Authored old-format fixture: deliberately not serialized from the current `Record`.
/// The old writer had no `verification` key, including when its value would be null today.
pub(crate) fn legacy_scheduling_fixture(now: i64) -> String {
    let until = now + 3600;
    format!(
        r#"{{"records":{{
        "craft-nightly/v1:storytold/photocraft:photocraft:Linux:X64:PhotoCraftLinuxV1":{{
            "attempted_at":{now},"verified_at":{now},"retry_at":{until},
            "tag":"v1.0.0-nightly.20261120.20.1.gabcdefabcdef","message":"Old GitHub Retry-After","complete":false
        }},
        "unrelated":{{"attempted_at":{now},"verified_at":{now},"retry_at":null,"tag":null,"message":"Retained result","complete":true}}
    }}}}"#
    )
}

#[test]
fn review_legacy_generic_hold_is_removed_on_load_and_repaired_reread_without_resetting_records() {
    for repair in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        std::fs::create_dir_all(&paths.data).unwrap();
        let fixture = legacy_scheduling_fixture(NOW);
        let mut state = if repair {
            std::fs::write(paths.nightly_checks(), b"unreadable old metadata").unwrap();
            State::load(&paths)
        } else {
            std::fs::write(paths.nightly_checks(), &fixture).unwrap();
            State::load(&paths)
        };
        std::fs::write(paths.nightly_checks(), &fixture).unwrap();
        state.prepare(&paths).unwrap();
        assert!(state.backoff(NOW).is_none(), "an old GitHub hold is not an ArtCraft catalog hold");
        let mut expected: Value = serde_json::from_str(&fixture).unwrap();
        for record in expected["records"].as_object_mut().unwrap().values_mut() {
            record["retry_at"] = Value::Null;
            record["verification"] = Value::Null;
        }
        assert_eq!(
            serde_json::to_value(Metadata { records: state.records.clone() }).unwrap(),
            expected,
            "only the ambiguous legacy hold changes; identities, attempts, messages and unrelated records survive"
        );
    }
}

#[test]
fn legacy_no_build_is_not_a_signed_catalog_omission() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
    std::fs::create_dir_all(&paths.data).unwrap();
    let mut fixture: Value = serde_json::from_str(&legacy_scheduling_fixture(NOW)).unwrap();
    fixture["records"]["unrelated"]["message"] = Value::Null;
    std::fs::write(paths.nightly_checks(), serde_json::to_vec(&fixture).unwrap()).unwrap();
    let state = State::load(&paths);
    assert!(!state.record("unrelated").no_compatible_build());
    assert!(!state.fresh("unrelated", NOW));
}

#[test]
fn review_current_catalog_and_exact_build_holds_survive_load_and_repaired_reread() {
    for repair in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::under(&temp.path().canonicalize().unwrap()).for_channel(artcraft_launcher_core::nightly::InstallChannel::Nightly);
        let mut original = State::default();
        original
            .persist_outcome(
                &paths,
                "catalog",
                NOW,
                &Outcome::Indeterminate(NightlyHttpError {
                    over_budget: false,
                    why: "ArtCraft catalog Retry-After".into(),
                    retry_at: Some(NOW + 120),
                    route: None,
                }),
            )
            .unwrap();
        let (feed, _, _) = catalog_fixture(&tag(20), true);
        original.persist_outcome(&paths, "build", NOW, &Outcome::Listed(Box::new(catalog_listing(&feed, app(), None).unwrap()))).unwrap();
        original
            .persist_outcome(
                &paths,
                "build",
                NOW,
                &Outcome::VerificationFailed {
                    tag: tag(20),
                    error: NightlyHttpError { over_budget: false, why: "descriptor Retry-After".into(), retry_at: Some(NOW + 3600), route: None },
                },
            )
            .unwrap();
        let bytes = std::fs::read(paths.nightly_checks()).unwrap();
        let serialized: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(
            serialized["records"]["catalog"].get("verification").is_some_and(Value::is_null),
            "the current writer must distinguish explicit null from a missing legacy field"
        );
        let mut restored = if repair {
            std::fs::write(paths.nightly_checks(), b"unreadable current metadata").unwrap();
            State::load(&paths)
        } else {
            State::load(&paths)
        };
        std::fs::write(paths.nightly_checks(), bytes).unwrap();
        restored.prepare(&paths).unwrap();
        assert_eq!(serde_json::to_value(Metadata { records: restored.records.clone() }).unwrap(), serialized);
        assert_eq!(restored.backoff(NOW), original.backoff(NOW));
        assert_eq!(
            restored.record("build").verification_retry(&tag(20), None, NOW),
            original.record("build").verification_retry(&tag(20), None, NOW)
        );
    }
}

#[test]
fn review_record_status_bounds_match_build_and_absence_freshness_without_promoting_rollback_or_stale_records() {
    for verified_at in [1_000_000, i64::MAX - 1] {
        for tag in [None, Some("v1.0.0-nightly.20261120.20.1.gabcdefabcdef".to_owned())] {
            let mut state = State::default();
            state.records.insert("app/platform".into(), Record { verified_at: Some(verified_at), complete: true, tag, ..Default::default() });
            let status = state.record("app/platform").status(state.fresh("app/platform", verified_at), None);
            let until = status.valid_until.unwrap();
            assert!(state.fresh("app/platform", until));
            assert!(status.current_verified_at(until).is_some());
            if let Some(next) = until.checked_add(1) {
                assert!(!state.fresh("app/platform", next));
                assert!(status.current_verified_at(next).is_none());
            }
            assert!(status.current_verified_at(verified_at - 1).is_none());
            let stale = NightlyStatus { stale: true, ..status };
            assert!(stale.current_verified_at(verified_at).is_none());
        }
    }
}
