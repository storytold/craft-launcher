// Historical bounded enumeration probes. Not compiled into the launcher.
use super::*;

/// Complete bounded release-page coverage, then verify candidates in canonical preference
/// order. Invalid potentially winning evidence is indeterminate; a compatible winner proves
/// dominated descriptor bodies unnecessary. A full last page never proves complete coverage.
#[cfg(test)]
pub(crate) fn lookup<'a>(
    app: &CraftApp,
    platform: Platform,
    now: i64,
    fetch: &'a mut Fetch<'a>,
    elapsed: &'a dyn Fn() -> Duration,
    enabled: &'a dyn Fn() -> bool,
) -> Outcome {
    let mut budget = Budget { fetch, elapsed, enabled, now, requests: 0, bytes: 0 };
    outcome(scan(app, platform, &mut budget))
}

fn outcome(result: Result<Option<VerifiedRelease>, NightlyHttpError>) -> Outcome {
    match result {
        Ok(Some(verified)) => Outcome::Verified(Box::new(verified)),
        Ok(None) => Outcome::NoCompatibleBuild,
        Err(error) => Outcome::Indeterminate(error),
    }
}

/// Inputs to one app's lookup; the fallback allowance is shared by the entire sweep.
pub(crate) struct LookupPolicy<'a> {
    pub candidate: Option<Release>,
    pub previous: Option<&'a VerifiedRelease>,
    pub backoff: Option<i64>,
    pub github_blocked: bool,
    pub before_lookup: &'a mut dyn FnMut() -> Result<(), NightlyHttpError>,
    pub manual: bool,
    pub installed: bool,
    pub fallback_used: &'a mut usize,
}

/// A compatible catalog result avoids release enumeration. Fallback uses the same cumulative
/// request/byte/deadline budget, and `None` means the app retains its place in the next sweep.
pub(crate) fn lookup_prefer_catalog<'a>(
    app: &CraftApp,
    platform: Platform,
    now: i64,
    policy: LookupPolicy<'_>,
    fetch: &'a mut Fetch<'a>,
    elapsed: &'a dyn Fn() -> Duration,
    enabled: &'a dyn Fn() -> bool,
) -> Option<(Outcome, Origin)> {
    if policy.backoff.is_some() {
        return None;
    }
    let mut budget = Budget { fetch, elapsed, enabled, now, requests: 0, bytes: 0 };
    let mut started = false;
    let mut catalog_failure = None;
    if let Some(release) = policy.candidate {
        if let Err(error) = (policy.before_lookup)() {
            return Some((Outcome::Indeterminate(error), Origin::ArtCraftApi));
        }
        started = true;
        match verify_catalog_candidate(app, platform, (release, policy.previous), &mut budget) {
            Ok(Some(verified)) => return Some((Outcome::Verified(Box::new(verified)), Origin::ArtCraftApi)),
            Ok(None) => {}
            Err(error) if error.over_budget || error.retry_at.is_some() => return Some((Outcome::Indeterminate(error), Origin::ArtCraftApi)),
            Err(error) => {
                log::info!("{}: catalog Nightly could not be verified; falling back: {}", app.id, error.why);
                if budget.requests > 0 {
                    catalog_failure = Some(error);
                }
            }
        }
    }
    if policy.github_blocked || !reserve_fallback(policy.manual, policy.installed, policy.fallback_used) {
        // A failed descriptor request is a real attempt, even if enumeration is withheld.
        return catalog_failure.map(|error| (Outcome::Indeterminate(error), Origin::ArtCraftApi));
    }
    if !started && let Err(error) = (policy.before_lookup)() {
        return Some((Outcome::Indeterminate(error), Origin::GitHub));
    }
    Some((outcome(scan(app, platform, &mut budget)), Origin::GitHub))
}

fn scan(app: &CraftApp, platform: Platform, budget: &mut Budget<'_>) -> Result<Option<VerifiedRelease>, NightlyHttpError> {
    crate::nightly_profile::admit_new(app, platform).map_err(failure)?;
    let mut candidates = Vec::new();
    let mut seen = BTreeSet::new();
    let mut covered = false;
    for page in 1..=MAX_PAGES {
        let mut url = format!("https://api.github.com/repos/{}/releases?per_page={PER_PAGE}", app.repo);
        if page > 1 {
            url.push_str(&format!("&page={page}"));
        }
        let body = budget.get(&url, MAX_PAGE_BYTES)?;
        let json: serde_json::Value = serde_json::from_slice(&body).map_err(|_| failure("Unreadable Nightly release page."))?;
        let entries =
            json.as_array().filter(|list| list.len() <= PER_PAGE).ok_or_else(|| failure("The Nightly page was not a bounded release array."))?;
        for item in entries {
            match item["draft"].as_bool() {
                Some(true) => continue,
                Some(false) => {}
                None => return Err(failure("The Nightly page has indeterminate publication state.")),
            }
            if item["prerelease"].as_bool() == Some(false) {
                continue; // Ordinary releases need not use the Nightly tag grammar.
            }
            if item["prerelease"].as_bool().is_none() {
                return Err(failure("The Nightly page has indeterminate channel state."));
            }
            let release = artcraft_launcher_core::release::parse_github_release(&item.to_string(), app.repo).map_err(failure)?;
            let declared_nightly = release.prerelease && release.tag.split(['.', '-']).any(|part| part.eq_ignore_ascii_case("nightly"));
            if !declared_nightly && !artcraft_launcher_core::release::is_nightly(&release) {
                continue;
            }
            artcraft_launcher_core::release::canonical_nightly_version(&release)
                .ok_or_else(|| failure("A Nightly candidate has a noncanonical or mismatched SemVer identity."))?;
            if !seen.insert(release.tag.clone()) {
                return Err(failure("The Nightly pages repeated a release; coverage is indeterminate."));
            }
            candidates.push(release);
        }
        if entries.len() < PER_PAGE {
            budget.coverage_complete()?;
            covered = true;
            break;
        }
    }
    if !covered {
        return Err(failure("The Nightly page budget ended before complete supported-target coverage, even if a candidate was seen."));
    }
    // Candidate identity errors above stay indeterminate; unlike ordinary selection, missing
    // checksum/descriptor evidence must reach verification instead of silently disappearing.
    for release in
        artcraft_launcher_core::release::ranked_nightly_candidates(&candidates, artcraft_launcher_core::release::NightlySelection::Canonical)
    {
        if let Some(verified) = budget.verify(app, release.clone(), platform, true)? {
            budget.coverage_complete()?;
            return Ok(Some(verified));
        }
    }
    budget.coverage_complete()?;
    Ok(None)
}
