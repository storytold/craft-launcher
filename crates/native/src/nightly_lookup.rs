//! Signed-catalog Nightly listings, bounded install verification and metadata-only scheduling. Ordinary versions(),
//! Stable/beta/Pinned and disk release/descriptor caches do not participate.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::time::Duration;

use artcraft_launcher_core::protocol::NightlyStatus;
#[cfg(test)]
use artcraft_launcher_core::protocol::Origin;
use artcraft_launcher_core::{CraftApp, Platform, Release, version};
use serde::{Deserialize, Serialize};

use crate::http::NightlyHttpError;
use crate::nightly::VerifiedRelease;
use crate::paths::Paths;

pub(crate) const EVERY: i64 = NightlyStatus::FRESH_FOR;
/// An installed app's Nightly is checked every hour: that is the copy its user is running.
const INSTALLED_EVERY: i64 = 60 * 60;
/// At most this many apps nobody has installed are looked up in one automatic sweep, so the whole
/// roster stays inside its six-hour cadence without spending an hour's GitHub budget at once.
#[cfg(test)]
pub(crate) const DISCOVERY_PER_SWEEP: usize = 3;
const MANUAL_COALESCE: i64 = 60;
#[cfg(test)]
const PER_PAGE: usize = 100;
#[cfg(test)]
const MAX_PAGES: usize = 5;
const MAX_REQUESTS: usize = 32;
#[cfg(test)]
const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_TIME: Duration = Duration::from_secs(30);
const MAX_RECORDS: usize = 64;
/// One build is verified through at most a direct address and one accelerator, so a route list is
/// a handful of entries rather than a log.
const MAX_VERIFICATION_ROUTES: usize = 4;
const MAX_METADATA: u64 = 64 * 1024;

/// Only per-app GitHub enumeration spends the automatic discovery allowance. Installed apps
/// and manual checks keep their existing priority; catalog answers need no allowance.
#[cfg(test)]
pub(crate) fn reserve_fallback(manual: bool, installed: bool, used: &mut usize) -> bool {
    if manual || installed {
        return true;
    }
    if *used >= DISCOVERY_PER_SWEEP {
        return false;
    }
    *used += 1;
    true
}

type Fetch<'a> = dyn FnMut(&str, usize, Duration, i64) -> Result<Option<Vec<u8>>, NightlyHttpError> + 'a;

#[derive(Debug)]
pub(crate) enum Outcome {
    Listed(Box<Listing>),
    /// This fresh signed publication has no Nightly listing, not proof about all GitHub releases.
    NotListed {
        published_at: i64,
    },
    VerificationFailed {
        tag: String,
        error: NightlyHttpError,
    },
    #[cfg(test)]
    Verified(Box<VerifiedRelease>),
    #[cfg(test)]
    NoCompatibleBuild,
    Indeterminate(NightlyHttpError),
}

struct Budget<'a> {
    fetch: &'a mut Fetch<'a>,
    elapsed: &'a dyn Fn() -> Duration,
    enabled: &'a dyn Fn() -> bool,
    now: i64,
    requests: usize,
    bytes: usize,
}

fn failure(why: impl Into<String>) -> NightlyHttpError {
    NightlyHttpError { over_budget: false, why: why.into(), retry_at: None, route: None }
}

/// The launcher's own limit stopped this app before it made a request: the GitHub budget, or a
/// deadline earlier apps in the sweep had already used up. It is not a failure of this app, so the
/// sweep defers it and the apps behind it instead of costing them their queue position.
fn withheld(why: &str) -> NightlyHttpError {
    NightlyHttpError { over_budget: true, why: why.into(), retry_at: None, route: None }
}

impl Budget<'_> {
    fn get(&mut self, url: &str, max: usize) -> Result<Vec<u8>, NightlyHttpError> {
        if !(self.enabled)() {
            return Err(failure("Developer build discovery was turned off."));
        }
        // A deadline used up before this app asked for anything was spent by the apps ahead of it, so
        // this app keeps its turn. One it spends itself is this app's own failure: it records that and
        // waits its normal cadence, which is what stops a slow app from taking the deadline every
        // sweep and starving everyone behind it.
        let deadline = || {
            if self.requests == 0 {
                withheld("The Nightly discovery elapsed-time budget was exhausted before this lookup started.")
            } else {
                failure("The Nightly discovery elapsed-time budget was exhausted.")
            }
        };
        let remaining = MAX_TIME.checked_sub((self.elapsed)()).filter(|time| !time.is_zero()).ok_or_else(deadline)?;
        if self.requests >= MAX_REQUESTS || self.bytes >= MAX_BYTES {
            return Err(failure("The Nightly discovery request or returned-byte budget was exhausted."));
        }
        self.requests += 1;
        let max = max.min(MAX_BYTES - self.bytes);
        let now = self.now.saturating_add((self.elapsed)().as_secs().try_into().unwrap_or(i64::MAX));
        let body = (self.fetch)(url, max, remaining, now)?
            .ok_or_else(|| failure("A required Nightly discovery resource was not found; absence is indeterminate."))?;
        if body.len() > max {
            return Err(failure("A Nightly response exceeded its returned-byte budget."));
        }
        self.bytes += body.len();
        if (self.elapsed)() >= MAX_TIME {
            return Err(failure("The Nightly discovery elapsed-time budget was exhausted."));
        }
        if !(self.enabled)() {
            return Err(failure("Developer build discovery was turned off."));
        }
        Ok(body)
    }

    fn coverage_complete(&self) -> Result<(), NightlyHttpError> {
        if !(self.enabled)() {
            return Err(failure("Developer build discovery was turned off."));
        }
        if (self.elapsed)() >= MAX_TIME {
            return Err(failure("The Nightly discovery elapsed-time budget was exhausted before final coverage."));
        }
        Ok(())
    }

    fn verify(
        &mut self,
        app: &CraftApp,
        mut release: Release,
        platform: Platform,
        fetch_sums: bool,
    ) -> Result<Option<VerifiedRelease>, NightlyHttpError> {
        if fetch_sums && let Some(sums) = release.sums_asset() {
            if !artcraft_launcher_core::release::valid_file_name(&sums.name)
                || sums.url != format!("https://github.com/{}/releases/download/{}/{}", app.repo, release.tag, sums.name)
            {
                return Err(failure("The Nightly checksums are outside the exact app release."));
            }
            let body = self.get(&sums.url, 1024 * 1024)?;
            let text = std::str::from_utf8(&body).map_err(|_| failure("The Nightly checksum file is not UTF-8."))?;
            release.apply_sums(&artcraft_launcher_core::release::parse_sha256sums(text));
        }
        let descriptor = release
            .assets
            .iter()
            .find(|asset| asset.name == artcraft_launcher_core::nightly::MANIFEST_NAME)
            .ok_or_else(|| failure("A Nightly candidate is missing its isolation descriptor."))?;
        if descriptor.size == 0
            || descriptor.size > artcraft_launcher_core::nightly::MAX_MANIFEST_BYTES as u64
            || descriptor.sha256.is_none()
            || descriptor.url != format!("https://github.com/{}/releases/download/{}/NIGHTLY.json", app.repo, release.tag)
        {
            return Err(failure("A Nightly candidate has no bounded, exact-release checksum-verifiable descriptor."));
        }
        let body = self.get(&descriptor.url, artcraft_launcher_core::nightly::MAX_MANIFEST_BYTES)?;
        crate::nightly::verified_descriptor(app, release, &body, platform).map_err(failure)
    }
}

/// Signed catalog metadata is a display/selection record, never installation authority.
#[derive(Clone, Debug)]
pub(crate) struct Listing {
    pub release: Release,
    pub reconciled_at: i64,
}

impl Listing {
    pub(crate) fn valid_until(&self) -> i64 {
        self.reconciled_at.saturating_add(2 * 60 * 60)
    }

    pub(crate) fn fresh(&self, now: i64) -> bool {
        (0..=2 * 60 * 60).contains(&now.saturating_sub(self.reconciled_at))
    }
}

/// Validate even stale cached metadata for display, without refreshing its reconciliation time.
pub(crate) fn catalog_listing(feed: &artcraft_launcher_core::feed::Feed, app: &CraftApp, previous: Option<&str>) -> Option<Listing> {
    let reconciled_at = feed.apps.get(app.id)?.nightly.as_ref()?.reconciled_at?;
    let release = catalog_candidate(feed, app, reconciled_at, previous)?;
    Some(Listing { release, reconciled_at })
}

/// Only an explicitly omitted channel in a fresh signed publication removes a catalog offer.
/// A missing app, malformed channel, old publication or failure is still unknown, never absence.
pub(crate) fn catalog_not_listed(feed: &artcraft_launcher_core::feed::Feed, app: &CraftApp, now: i64) -> bool {
    catalog_omission_time(feed, app, now).is_some()
}

/// The omission's window is the no-build record's: the sweep, cache replay, the recorded result
/// and its status all stop accepting it at the same second.
pub(crate) fn catalog_omission_time(feed: &artcraft_launcher_core::feed::Feed, app: &CraftApp, now: i64) -> Option<i64> {
    let published_at = feed.last_fetched?;
    (feed.channel_aware
        && feed.nightly_absences.get(app.id).is_some_and(|repo| repo.eq_ignore_ascii_case(app.repo))
        && (0..2 * 60 * 60).contains(&now.saturating_sub(published_at)))
    .then_some(published_at)
}

/// The catalog is one signed publication snapshot, not a proof that every older target is absent.
/// Missing, stale or incomplete entries cannot authorize an install. They never trigger GitHub fallback.
pub(crate) fn catalog_candidate(feed: &artcraft_launcher_core::feed::Feed, app: &CraftApp, now: i64, previous_tag: Option<&str>) -> Option<Release> {
    use artcraft_launcher_core::feed::FeedAnswer;
    // Re-signing an unchanged website must not refresh the release reconciliation timestamp.
    let generated = feed.last_fetched?;
    let reconciled = feed.apps.get(app.id)?.nightly.as_ref()?.reconciled_at?;
    if !feed.channel_aware || reconciled > generated || !(0..=2 * 60 * 60).contains(&now.saturating_sub(reconciled)) {
        return None;
    }
    let FeedAnswer::Fresh(Some(release)) = feed.answer_nightly(app, now) else { return None };
    let version = artcraft_launcher_core::release::canonical_nightly_version(&release)?;
    if previous_tag.and_then(artcraft_launcher_core::version::parse).is_some_and(|old| artcraft_launcher_core::version::is_newer(&old, &version))
        || release.published_at.is_none_or(|at| at <= 0 || at > reconciled)
        || !release.assets.iter().any(|a| a.name == artcraft_launcher_core::nightly::MANIFEST_NAME && a.size > 0 && a.sha256.is_some())
    {
        return None;
    }
    Some(release)
}

/// Reverify only the selected exact catalog release. Display metadata and old tokens cannot
/// bypass this descriptor request; a checksum, adapter or deadline failure never falls back.
pub(crate) fn verify_selected<'a>(
    app: &CraftApp,
    platform: Platform,
    now: i64,
    release: Release,
    fetch: &'a mut Fetch<'a>,
    elapsed: &'a dyn Fn() -> Duration,
    enabled: &'a dyn Fn() -> bool,
) -> Result<Option<VerifiedRelease>, NightlyHttpError> {
    let mut budget = Budget { fetch, elapsed, enabled, now, requests: 0, bytes: 0 };
    verify_selected_with_budget(app, platform, release, &mut budget)
}

fn verify_selected_with_budget(
    app: &CraftApp,
    platform: Platform,
    release: Release,
    budget: &mut Budget<'_>,
) -> Result<Option<VerifiedRelease>, NightlyHttpError> {
    crate::nightly_profile::admit_new(app, platform).map_err(failure)?;
    budget.coverage_complete()?;
    let selected = budget.verify(app, release, platform, false)?;
    budget.coverage_complete()?;
    Ok(selected)
}

/// Verify the catalog's exact immutable candidate with the same descriptor, adapter and size/hash
/// checks as the GitHub path. Its signed checksums came from the published SHA256SUMS, so we need
/// only the descriptor body, not another checksum-list or release API call. A previously verified
/// identical snapshot needs no descriptor download either. Never synthesize a token from metadata.
#[cfg(test)]
pub(crate) fn verify_catalog<'a>(
    app: &CraftApp,
    platform: Platform,
    now: i64,
    candidate: (Release, Option<&VerifiedRelease>),
    fetch: &'a mut Fetch<'a>,
    elapsed: &'a dyn Fn() -> Duration,
    enabled: &'a dyn Fn() -> bool,
) -> Result<Option<VerifiedRelease>, NightlyHttpError> {
    let mut budget = Budget { fetch, elapsed, enabled, now, requests: 0, bytes: 0 };
    verify_catalog_candidate(app, platform, candidate, &mut budget)
}

#[cfg(test)]
fn verify_catalog_candidate(
    app: &CraftApp,
    platform: Platform,
    candidate: (Release, Option<&VerifiedRelease>),
    budget: &mut Budget<'_>,
) -> Result<Option<VerifiedRelease>, NightlyHttpError> {
    crate::nightly_profile::admit_new(app, platform).map_err(failure)?;
    let (release, previous) = candidate;
    budget.coverage_complete()?;
    if let Some(previous) = previous
        && previous.release() == &release
        && crate::nightly_profile::for_app(app, platform).ok() == Some(previous.adapter())
    {
        return Ok(Some(previous.clone()));
    }
    verify_selected_with_budget(app, platform, release, budget)
}

#[cfg(test)]
#[path = "nightly_lookup_legacy_tests.rs"]
mod legacy_tests;
#[cfg(test)]
use legacy_tests::*;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub attempted_at: Option<i64>,
    pub verified_at: Option<i64>,
    pub retry_at: Option<i64>,
    /// The route `retry_at` was given by, so a refusal only holds back the address that gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_route: Option<String>,
    /// Descriptor backoff is bound to one exact release, not the ArtCraft catalog scheduler.
    pub verification: Option<VerificationRetry>,
    /// Every other address's verification wait on the same build, so one address's refusal never
    /// costs another its deadline and switching back restores it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verification_routes: Vec<VerificationRetry>,
    /// A bounded display identity only, never an install token or cached release.
    pub tag: Option<String>,
    pub message: Option<String>,
    pub complete: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VerificationRetry {
    tag: String,
    until: i64,
    /// The route that refused this exact build: switching address is another answer to ask for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<String>,
}

impl Record {
    pub(crate) fn verification_retry(&self, tag: &str, route: Option<&str>, now: i64) -> Option<i64> {
        std::iter::once(self.verification.as_ref())
            .flatten()
            .chain(self.verification_routes.iter())
            .filter(|retry| retry.tag == tag && retry.until > now && retry.route.as_deref() == route)
            .map(|retry| retry.until)
            .max()
    }

    /// Stores a verification wait for exactly the route that gave it, leaving every other route's
    /// unexpired wait on the same build alone. The wait in `verification` is the one the published
    /// status reads, so the route it already belongs to keeps that slot.
    fn hold_verification(&mut self, tag: &str, until: i64, route: Option<String>) {
        // One wait per build and address: a newer refusal replaces that pair rather than joining it.
        self.verification_routes.retain(|retry| retry.tag != tag || retry.route != route);
        let fresh = VerificationRetry { tag: tag.into(), until, route };
        if self.verification.as_ref().is_some_and(|held| held.route == fresh.route) {
            // A different build's wait in this slot is one this route still owes, so it moves to the
            // history rather than being dropped.
            if let Some(previous) = self.verification.replace(fresh.clone())
                && previous.tag != tag
            {
                self.verification_routes.push(previous);
            }
        } else {
            self.verification_routes.push(fresh.clone());
            // Keep the latest deadline in the published slot so a single-route reader still sees the
            // wait it must honour; every other route waits in `verification_routes`.
            if self.verification.as_ref().is_none_or(|current| current.until < until)
                && let Some(previous) = self.verification.replace(self.verification_routes.swap_remove(self.verification_routes.len() - 1))
            {
                self.verification_routes.push(previous);
            }
        }
        // Only a direct address and the configured accelerator are ever in play, but a record can
        // outlive the builds it names. If it ever holds more than the bound, the earliest deadline
        // among the other waits goes first: evicting the one just recorded would hand the address
        // that gave it the very next request.
        while self.verification_routes.len() > MAX_VERIFICATION_ROUTES {
            let victim = self
                .verification_routes
                .iter()
                .enumerate()
                .filter(|(_, retry)| retry.tag != fresh.tag || retry.route != fresh.route)
                .min_by_key(|(_, retry)| retry.until)
                .map(|(index, _)| index);
            match victim {
                Some(index) => {
                    self.verification_routes.swap_remove(index);
                }
                None => break,
            }
        }
    }

    /// Until when this record's server backoff holds back `route`, if it holds it at all.
    fn hold(&self, route: Option<&str>, now: i64) -> Option<i64> {
        self.retry_at.filter(|at| *at > now && self.retry_route.as_deref() == route)
    }

    /// Whether a server's refusal is still recorded against `route`, deadline or not. A record
    /// holding for another address is one this address has never been told about.
    fn held(&self, route: Option<&str>) -> bool {
        self.retry_at.is_some() && self.retry_route.as_deref() == route
    }

    pub(crate) fn no_compatible_build(&self) -> bool {
        self.complete && self.tag.is_none() && self.message.is_none() && self.retry_at.is_none()
    }

    pub(crate) fn status(&self, fresh: bool, route: Option<&str>) -> NightlyStatus {
        let lifetime = if self.tag.is_none() { 2 * 60 * 60 } else { EVERY };
        NightlyStatus {
            attempted_at: self.attempted_at,
            verified_at: self.verified_at,
            retry_at: self.retry_at,
            verification_retry_at: self.verification_wait(route),
            valid_from: None,
            valid_until: self.verified_at.map(|at| at.saturating_add(lifetime - 1)),
            stale: !fresh,
            message: self.message.clone(),
        }
    }

    /// The verification wait recorded for `route` on the build this record currently names.
    fn verification_wait(&self, route: Option<&str>) -> Option<i64> {
        let tag = self.tag.as_deref()?;
        std::iter::once(self.verification.as_ref())
            .flatten()
            .chain(self.verification_routes.iter())
            .filter(|retry| retry.tag == tag && retry.route.as_deref() == route)
            .map(|retry| retry.until)
            .max()
    }

    /// `expires` is the last second the signed source behind this record is current (its
    /// status's `valid_until`). An offer or omission that expired after the last attempt is
    /// revalidated rather than waiting out the cadence; one attempt after expiry ends that. It
    /// never shortens the manual coalescing window, so two sweeps are never a minute apart.
    fn due(&self, route: Option<&str>, now: i64, manual: bool, installed: bool, expires: Option<i64>) -> bool {
        if self.hold(route, now).is_some() {
            return false;
        }
        if expires.is_some_and(|until| now > until && self.attempted_at.is_none_or(|at| at <= until && now.saturating_sub(at) >= MANUAL_COALESCE)) {
            return true;
        }
        let wait = if manual {
            MANUAL_COALESCE
        } else if installed {
            INSTALLED_EVERY
        } else {
            EVERY
        };
        // A future attempt after clock rollback is stale, not an indefinite cadence lockout.
        self.attempted_at.is_none_or(|at| now < at || now.saturating_sub(at) >= wait)
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    records: BTreeMap<String, Record>,
}

#[derive(Default)]
pub(crate) struct State {
    records: BTreeMap<String, Record>,
    pub generation: u64,
    in_flight: bool,
    /// Revalidate the catalog once per process, even if per-app discovery was recently scheduled.
    startup: bool,
    load_error: Option<String>,
    pending_save: bool,
    /// Until when the ArtCraft throttle holds catalog requests, as the last held sweep saw it.
    /// Automatic sweeps wait for it instead of re-queueing apps that cannot be asked yet.
    held_until: Option<i64>,
    /// For each key this sweep chose, its `(attempted_at, complete)` before `begin` stamped it. A
    /// key the GitHub budget refused goes back to those values, so it keeps its place in the queue
    /// instead of waiting out a full cadence for a request that was never made.
    deferred_from: BTreeMap<String, (Option<i64>, bool)>,
    /// The accelerator every request in this state goes through, as the backend last set it. A
    /// server's refusal only holds back the address that gave it, so holds are read against this:
    /// switching accelerator is another answer to ask for, and switching back restores its hold.
    route: Option<String>,
}

pub(crate) fn key(app: &CraftApp, platform: Platform) -> String {
    let adapter = crate::nightly_profile::for_app(app, platform).map(|adapter| format!("{adapter:?}")).unwrap_or_else(|_| "unsupported".into());
    format!("craft-nightly/v1:{}:{}:{:?}:{:?}:{adapter}", app.repo, app.id, platform.os, platform.arch)
}

impl State {
    /// The accelerator this state asks through; `None` is GitHub directly.
    pub(crate) fn route(&self) -> Option<&str> {
        self.route.as_deref()
    }

    /// Follows a changed accelerator setting. Holds stay, each keyed by the route that gave it.
    pub(crate) fn set_route(&mut self, route: Option<String>) {
        self.route = route;
    }

    fn read_metadata(paths: &Paths) -> Result<Option<Metadata>, String> {
        crate::nightly_profile::validate_paths(paths)?;
        match std::fs::symlink_metadata(paths.nightly_checks()) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
            Ok(_) => {}
        }
        crate::nightly_profile::validate_file(&paths.nightly_checks())?;
        let mut bytes = Vec::new();
        std::fs::File::open(paths.nightly_checks())
            .and_then(|file| file.take(MAX_METADATA + 1).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_METADATA {
            return Err("Nightly scheduling metadata exceeds its limit.".into());
        }
        let mut data: Metadata = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if data.records.len() > MAX_RECORDS
            || data.records.iter().any(|(key, record)| {
                key.len() > 256
                    // A route list is a handful of addresses, never a growing log.
                    || record.verification_routes.len() > MAX_VERIFICATION_ROUTES
                    || record.message.as_ref().is_some_and(|text| text.len() > 512)
                    || record.tag.as_ref().is_some_and(|tag| {
                        tag.len() > 64
                            || artcraft_launcher_core::release::canonical_nightly_version(&Release {
                                tag: tag.clone(),
                                version: version::parse(tag),
                                prerelease: true,
                                ..Default::default()
                            })
                            .is_none()
                    })
                    || record
                        .verification
                        .iter()
                        .chain(&record.verification_routes)
                        .any(|retry| retry.tag.len() > 64 || version::parse(&retry.tag).is_none() || retry.until < 0)
                    || [record.attempted_at, record.verified_at, record.retry_at].into_iter().flatten().any(|at| at < 0)
            })
        {
            return Err("Invalid Nightly scheduling metadata.".into());
        }
        // Current writers emit `verification` even when it is null. Older records lack it,
        // and their generic Retry-After may belong to GitHub rather than the ArtCraft catalog.
        // Inspect this existing discriminator only after typed and bounded validation; retain
        // every other field, current catalog hold and exact-build hold. FeedThrottle is separate.
        let wire: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        let records = wire.get("records").and_then(serde_json::Value::as_object).ok_or_else(|| "Invalid Nightly scheduling metadata.".to_owned())?;
        for (key, record) in &mut data.records {
            if records.get(key).is_none_or(|wire| wire.get("verification").is_none()) {
                record.retry_at = None;
                if record.no_compatible_build() {
                    record.complete = false;
                    record.verified_at = None;
                }
            }
        }
        Ok(Some(data))
    }

    pub(crate) fn load(paths: &Paths) -> Self {
        match Self::read_metadata(paths) {
            Ok(data) => Self { records: data.unwrap_or_default().records, startup: true, ..Default::default() },
            Err(error) => Self { load_error: Some(error.chars().take(120).collect()), startup: true, ..Default::default() },
        }
    }

    /// Only a valid existing file clears a previous read error; absence is not a reset policy.
    pub(crate) fn prepare(&mut self, paths: &Paths) -> Result<bool, String> {
        let recovering = self.load_error.is_some() || self.pending_save;
        if self.load_error.is_some() {
            match Self::read_metadata(paths) {
                Ok(Some(data)) => {
                    self.records = data.records;
                    self.load_error = None;
                    // Repairing a file must not restore answers from before consent changed.
                    if self.generation != 0 {
                        self.mark_stale();
                    }
                }
                result => {
                    let error = result
                        .err()
                        .unwrap_or_else(|| "Previously unreadable Nightly scheduling metadata is now absent; restore a valid file.".into());
                    self.load_error = Some(error.chars().take(120).collect());
                    return Err(error);
                }
            }
        }
        if self.pending_save {
            self.save_schedule(paths)?;
        }
        Ok(recovering)
    }

    /// Returns whether this confirmed write recovered a previous save failure.
    pub(crate) fn save_schedule(&mut self, paths: &Paths) -> Result<bool, String> {
        let recovering = self.pending_save;
        let result = self.save(paths);
        self.pending_save = result.is_err();
        result.map(|()| recovering)
    }

    pub(crate) fn save(&self, paths: &Paths) -> Result<(), String> {
        if let Some(error) = &self.load_error {
            return Err(format!("Nightly scheduling metadata could not be read: {error}"));
        }
        crate::nightly_profile::validate_paths(paths)?;
        crate::nightly_profile::validate_file(&paths.nightly_checks())?;
        let bytes = serde_json::to_vec(&Metadata { records: self.records.clone() }).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_METADATA {
            return Err("Nightly scheduling metadata exceeds its limit.".into());
        }
        crate::paths::write_atomic(&paths.nightly_checks(), &bytes)
    }

    pub(crate) fn record(&self, key: &str) -> Record {
        let mut record = self.records.get(key).cloned().unwrap_or_default();
        if let Some(error) = &self.load_error {
            record.complete = false;
            record.message = Some(format!("Could not read Nightly scheduling metadata: {error}").chars().take(120).collect());
        }
        record
    }

    #[cfg(test)]
    pub(crate) fn begin(&mut self, keys: &[String], installed: &BTreeSet<String>, now: i64, manual: bool, enabled: bool) -> Vec<String> {
        self.begin_at(keys, installed, &BTreeMap::new(), now, manual, enabled)
    }

    /// `expiries` maps a key to the last second its signed source is current ([`Record::due`]).
    pub(crate) fn begin_at(
        &mut self,
        keys: &[String],
        installed: &BTreeSet<String>,
        expiries: &BTreeMap<String, i64>,
        now: i64,
        manual: bool,
        enabled: bool,
    ) -> Vec<String> {
        if !enabled || self.in_flight || self.load_error.is_some() || self.pending_save {
            return Vec::new();
        }
        // Retain only current source-owned row identities, not an unbounded history.
        self.records.retain(|key, _| keys.contains(key));
        if self.backoff(now).is_some() || (!manual && self.held_until.is_some_and(|until| now < until)) {
            return Vec::new();
        }
        // Installed copies first (their user is running the Nightly and expects it hourly), then apps
        // never looked up, then the longest-waiting, so every sweep keeps taking the front of the queue.
        let mut due: Vec<&String> = keys
            .iter()
            .filter(|key| {
                let record = self.record(key);
                (self.startup && !record.held(self.route()))
                    || record.due(self.route(), now, manual, installed.contains(*key), expiries.get(*key).copied())
            })
            .collect();
        due.sort_by_key(|key| {
            let attempted_at = self.records.get(*key).and_then(|record| record.attempted_at);
            (!installed.contains(*key), attempted_at, (*key).clone())
        });
        let chosen: Vec<_> = due.into_iter().take(MAX_RECORDS).cloned().collect();
        if chosen.is_empty() {
            return chosen;
        }
        self.deferred_from.clear();
        for key in &chosen {
            let previous = self.records.get(key).cloned().unwrap_or_default();
            self.deferred_from.insert(key.clone(), (previous.attempted_at, previous.complete));
            let record = self.records.entry(key.clone()).or_default();
            // Queueing is not an attempt. A crash or opt-out before the worker reaches this app
            // must not consume its six-hour turn.
            record.complete = false;
        }
        self.in_flight = true;
        chosen
    }

    /// The ArtCraft throttle held this sweep's catalog request until `until`. Nothing was asked,
    /// so no app is charged a turn and activation revalidation stays pending.
    pub(crate) fn hold_catalog(&mut self, until: i64) {
        self.held_until = Some(until);
    }

    /// A subsequent catalog request succeeded, so any earlier throttle hold no longer applies.
    pub(crate) fn clear_catalog_hold(&mut self) {
        self.held_until = None;
    }

    /// The ArtCraft throttle's hold on catalog requests, while it lasts.
    pub(crate) fn catalog_hold(&self, now: i64) -> Option<i64> {
        self.held_until.filter(|until| *until > now)
    }

    pub(crate) fn catalog_started(&mut self) {
        if self.in_flight {
            self.startup = false;
        }
    }

    /// Mark a lookup only when it actually starts, never when merely queued.
    pub(crate) fn attempt(&mut self, key: &str, now: i64) {
        if self.deferred_from.contains_key(key) {
            let record = self.records.entry(key.to_owned()).or_default();
            record.attempted_at = Some(now);
            record.complete = false;
        }
    }

    /// Puts a key this sweep chose back where it was: a budget refusal never happened, so it must not
    /// cost the app its turn or leave a failure behind. Keys `begin` did not choose are left alone.
    pub(crate) fn defer(&mut self, key: &str) {
        let Some((attempted_at, complete)) = self.deferred_from.get(key).copied() else { return };
        let record = self.records.entry(key.to_string()).or_default();
        record.attempted_at = attempted_at;
        record.complete = complete;
    }

    pub(crate) fn backoff(&self, now: i64) -> Option<i64> {
        let route = self.route();
        self.records.values().filter_map(|record| record.hold(route, now)).max()
    }

    pub(crate) fn finish(&mut self) {
        self.in_flight = false;
        self.deferred_from.clear();
    }

    pub(crate) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        // A sweep that started in the old generation must not restore a record's `complete` through
        // `defer` after this: with no snapshot, its deferrals leave the record incomplete.
        self.deferred_from.clear();
        self.mark_stale();
    }

    fn mark_stale(&mut self) {
        for record in self.records.values_mut() {
            record.complete = false;
        }
    }

    pub(crate) fn fresh(&self, key: &str, now: i64) -> bool {
        let record = self.record(key);
        let lifetime = if record.tag.is_none() { 2 * 60 * 60 } else { EVERY };
        record.complete && record.verified_at.is_some_and(|at| now >= at && now.saturating_sub(at) < lifetime)
    }

    pub(crate) fn fresh_build(&self, key: &str, now: i64) -> bool {
        self.fresh(key, now) && self.records.get(key).is_some_and(|record| record.tag.is_some())
    }

    pub(crate) fn persist_outcome(&mut self, paths: &Paths, key: &str, now: i64, outcome: &Outcome) -> Result<(Record, bool), String> {
        let previous = self.records.clone();
        let record = self.outcome(key, now, outcome);
        let recovering = match self.save_schedule(paths) {
            Ok(recovering) => recovering,
            Err(error) => {
                self.records = previous;
                if record.verification.is_some() {
                    self.records.entry(key.into()).or_default().verification = record.verification.clone();
                }
                if !record.verification_routes.is_empty() {
                    self.records.entry(key.into()).or_default().verification_routes = record.verification_routes.clone();
                }
                self.outcome(
                    key,
                    now,
                    &Outcome::Indeterminate(NightlyHttpError {
                        over_budget: false,
                        why: format!("Could not persist Nightly result metadata: {error}"),
                        retry_at: record.retry_at,
                        route: record.retry_route.clone(),
                    }),
                );
                return Err(error);
            }
        };
        Ok((record, recovering))
    }

    pub(crate) fn outcome(&mut self, key: &str, now: i64, outcome: &Outcome) -> Record {
        // Every hold this records belongs to the address this sweep is asking through.
        let route = self.route.clone();
        let record = self.records.entry(key.into()).or_default();
        match outcome {
            Outcome::Listed(listing) => {
                record.verified_at = Some(now);
                record.tag = Some(listing.release.tag.clone());
                record.retry_at = None;
                record.message = None;
                record.complete = listing.fresh(now);
            }
            #[cfg(test)]
            Outcome::Verified(verified) => {
                record.verified_at = Some(now);
                record.tag = Some(verified.release().tag.clone());
                record.retry_at = None;
                record.message = None;
                record.complete = true;
            }
            Outcome::NotListed { published_at } => {
                record.verified_at = Some(*published_at);
                record.tag = None;
                record.retry_at = None;
                record.message = None;
                record.complete = (0..2 * 60 * 60).contains(&now.saturating_sub(*published_at));
            }
            Outcome::VerificationFailed { tag, error } => {
                let server_wait = error.retry_at.filter(|at| *at > now);
                // The refusal belongs to the address that actually answered. A direct refusal
                // carries no route and must not be credited to the accelerator this sweep used.
                let refused_by = error.route.clone();
                let until = record.verification_retry(tag, refused_by.as_deref(), now).into_iter().chain(server_wait).max();
                if let Some(until) = until {
                    record.hold_verification(tag, until, refused_by);
                }
                // A server's Retry-After on this exact recorded build is a time hold, not evidence
                // against its signed listing: the listing stays current and the hold is published
                // by its deadline; the next admitted click verifies the descriptor again. Any other
                // verification failure leaves the selection stale until a catalog check.
                if server_wait.is_none() || record.tag.as_deref() != Some(tag.as_str()) {
                    record.message = Some(error.why.chars().take(120).collect());
                    record.complete = false;
                }
            }
            #[cfg(test)]
            Outcome::NoCompatibleBuild => {
                record.verified_at = Some(now);
                record.tag = None;
                record.retry_at = None;
                record.message = None;
                record.complete = true;
            }
            Outcome::Indeterminate(error) => {
                record.message = Some(error.why.chars().take(120).collect());
                // The hold carries the route that gave it: a wait another address asked for is not
                // this one's. The later of this route's existing hold and the new refusal wins.
                let mut hold = record.hold(route.as_deref(), now).map(|at| (at, route.clone()));
                if let Some(at) = error.retry_at.filter(|at| *at > now)
                    && hold.as_ref().is_none_or(|(kept, _)| at > *kept)
                {
                    hold = Some((at, error.route.clone().or_else(|| route.clone())));
                }
                record.retry_at = hold.as_ref().map(|(at, _)| *at);
                record.retry_route = hold.and_then(|(_, route)| route);
                record.complete = false;
            }
        }
        record.clone()
    }
}

#[cfg(test)]
#[path = "nightly_lookup_tests.rs"]
pub(crate) mod tests;
