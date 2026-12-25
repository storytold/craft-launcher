//! The GitHub budget: the ceiling one launcher sets itself on GitHub API requests an hour, below
//! GitHub's own rate limit, which every machine on the network shares (#713, docs/github-budget.md).

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use artcraft_launcher_core::release::Priority;
use serde::{Deserialize, Serialize};

/// Requests an hour for the stable launcher.
pub(crate) const STABLE: usize = 30;
/// Requests an hour for the Developer Builds backend, which shares the machine's network.
pub(crate) const DEVELOPER_BUILDS: usize = 15;
const HOUR: i64 = 60 * 60;
/// Requests left to the rest of the network: stop this many short of GitHub's own count.
const NETWORK_RESERVE: i64 = 10;
/// The longest GitHub's own count is trusted to hold requests back, as for GitHub's refusals
/// ([`crate::source`]): a computer clock behind GitHub's can't stretch it past this.
const MAX_NETWORK_WAIT: i64 = HOUR;

/// Requests kept back for more urgent ones.
// lean: fixed reserves per priority; a queue ordered by priority if user actions still starve.
fn held_back(priority: Priority) -> i64 {
    match priority {
        Priority::User => 0,
        Priority::Installed => 2,
        Priority::NotInstalled => 4,
        Priority::NightlyTrack => 6,
        Priority::Discovery => 8,
        Priority::Stats => 10,
    }
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    /// When each request of the last hour was made (Unix seconds), oldest first.
    asked: Vec<i64>,
    /// GitHub's own count from its last answer: requests left, and when they refill.
    github: Option<(i64, i64)>,
    /// Monotonic counter bumped on each in-memory mutation so disk writes never regress.
    #[serde(skip)]
    generation: u64,
}

pub(crate) struct GitHubBudget {
    limit: usize,
    /// Where the last hour is kept, so quitting and starting again doesn't refill it.
    path: Option<PathBuf>,
    state: Mutex<State>,
    /// Serializes disk writes outside `state` and records the newest generation already flushed.
    save_lock: Mutex<u64>,
}

impl GitHubBudget {
    pub(crate) fn in_memory(limit: usize) -> Self {
        Self { limit, path: None, state: Mutex::new(State::default()), save_lock: Mutex::new(0) }
    }

    /// The budget kept in `path`; an unreadable file starts afresh.
    pub(crate) fn load(path: PathBuf, limit: usize) -> Self {
        let state = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        Self { limit, path: Some(path), state: Mutex::new(state), save_lock: Mutex::new(0) }
    }

    /// Takes one request for `priority` at `now`, or says when the next one is free.
    pub(crate) fn take(&self, priority: Priority, now: i64) -> Result<(), i64> {
        let target = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            // A clock set back can't keep requests in the window for longer than an hour.
            state.asked.retain(|at| *at > now - HOUR && *at <= now);
            if let Some(until) = self.wait(&state, priority, now) {
                return Err(until);
            }
            state.asked.push(now);
            // Counted against GitHub's count at once: requests in flight on other threads haven't
            // answered with a newer one yet.
            if let Some((remaining, reset)) = state.github.filter(|(_, reset)| *reset > now && *reset - now <= MAX_NETWORK_WAIT) {
                state.github = Some((remaining - 1, reset));
            }
            state.generation += 1;
            state.generation
        };
        self.persist(target);
        Ok(())
    }

    /// When a request of `priority` could go again, or `None` when one may go now. `take` refuses
    /// with exactly this instant, so a time the UI shows is a time the budget honours: one rule,
    /// not one here and one there that can drift apart.
    fn wait(&self, state: &State, priority: Priority, now: i64) -> Option<i64> {
        // A refill time further off than GitHub ever names comes from a clock set back since.
        let network = state.github.filter(|(_, reset)| *reset > now && *reset - now <= MAX_NETWORK_WAIT);
        let own = self.limit as i64 - state.asked.len() as i64;
        let left = network.map_or(own, |(remaining, _)| own.min(remaining - NETWORK_RESERVE));
        let needed = held_back(priority) + 1;
        if left >= needed {
            return None;
        }
        // Free once enough of this hour's requests have aged out, and GitHub's count has refilled
        // if that is what stands in the way.
        let expiring = usize::try_from(needed - own).unwrap_or(0);
        let own_free = if expiring == 0 { now } else { state.asked.get(expiring - 1).map_or(now, |at| at + HOUR) };
        let network_free = network.filter(|(remaining, _)| remaining - NETWORK_RESERVE < needed).map_or(now, |(_, reset)| reset);
        Some(own_free.max(network_free))
    }

    /// Notes GitHub's own count from an answer's `X-RateLimit-Remaining` and `X-RateLimit-Reset`
    /// at `now`. Answers can arrive out of order: within one window the lowest count stands, an
    /// answer from an earlier window is ignored, and a later window replaces the count.
    pub(crate) fn observe(&self, remaining: Option<i64>, reset: Option<i64>, now: i64) {
        if let (Some(remaining), Some(reset)) = (remaining, reset) {
            let reset = reset.min(now + MAX_NETWORK_WAIT);
            let target = {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                let next = match state.github {
                    Some((known, window)) if window > now && reset == window => Some((known.min(remaining), window)),
                    // A late answer from a window GitHub has since refilled says nothing about this one.
                    Some((known, window)) if window > now && reset < window => Some((known, window)),
                    _ => Some((remaining, reset)),
                };
                if next == state.github {
                    return;
                }
                state.github = next;
                state.generation += 1;
                state.generation
            };
            self.persist(target);
        }
    }

    /// Writes the latest state outside `self.state`, serialized by `self.save_lock` so an older
    /// snapshot can never overwrite a newer one and concurrent callers are not blocked by fsync.
    fn persist(&self, target: u64) {
        let Some(path) = &self.path else { return };
        let mut saved = self.save_lock.lock().unwrap_or_else(PoisonError::into_inner);
        if *saved >= target {
            return;
        }
        // Lock ordering is always `save_lock` then `state`, never the reverse.
        let snapshot = {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            serde_json::to_vec(&*state).map(|bytes| (bytes, state.generation))
        };
        match snapshot {
            Ok((bytes, generation)) => match crate::paths::write_atomic(path, &bytes) {
                Ok(()) => *saved = generation,
                Err(e) => log::warn!("GitHub budget: {e}"),
            },
            Err(e) => log::warn!("GitHub budget: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_791_500_000;

    #[test]
    fn the_budget_holds_back_requests_for_the_user_and_refills_within_the_hour() {
        let budget = GitHubBudget::in_memory(STABLE);
        let mut background = 0;
        while budget.take(Priority::NotInstalled, NOW).is_ok() {
            background += 1;
        }
        assert!(background < STABLE, "background checks leave room for the user");
        let mut user = 0;
        while budget.take(Priority::User, NOW + 1).is_ok() {
            user += 1;
        }
        assert!(user > 0 && background + user == STABLE, "the user gets the rest, and no more");
        let free = budget.take(Priority::User, NOW + 2).unwrap_err();
        assert!(free > NOW + 2 && free <= NOW + HOUR, "the next request frees within the hour");
        assert!(budget.take(Priority::User, free).is_ok());
    }

    #[test]
    fn githubs_own_count_stops_the_launcher_early_until_it_refills() {
        let budget = GitHubBudget::in_memory(STABLE);
        budget.observe(Some(NETWORK_RESERVE + 1), Some(NOW + 600), NOW);
        assert!(budget.take(Priority::User, NOW).is_ok(), "one left before the reserve");
        budget.observe(Some(NETWORK_RESERVE), Some(NOW + 600), NOW);
        assert_eq!(budget.take(Priority::User, NOW), Err(NOW + 600), "the rest is the network's");
        assert!(budget.take(Priority::User, NOW + 600).is_ok(), "GitHub's count refilled");
    }

    #[test]
    fn requests_in_flight_count_against_githubs_count_before_it_answers() {
        let budget = GitHubBudget::in_memory(STABLE);
        budget.observe(Some(NETWORK_RESERVE + 2), Some(NOW + 600), NOW);
        let mut taken = 0;
        while budget.take(Priority::User, NOW).is_ok() {
            taken += 1;
        }
        assert_eq!(taken, 2, "only what is left above the reserve, though no answer came back");
    }

    #[test]
    fn an_older_answer_doesnt_give_back_what_a_newer_one_spent() {
        let budget = GitHubBudget::in_memory(STABLE);
        budget.observe(Some(NETWORK_RESERVE), Some(NOW + 600), NOW);
        budget.observe(Some(NETWORK_RESERVE + 1), Some(NOW + 600), NOW);
        assert!(budget.take(Priority::User, NOW).is_err(), "the lower count of the window stands");
        // A new window refills it.
        budget.observe(Some(50), Some(NOW + 600 + HOUR), NOW + 601);
        assert!(budget.take(Priority::User, NOW + 601).is_ok());
    }

    #[test]
    fn a_late_answer_from_the_last_window_doesnt_empty_the_new_one() {
        let budget = GitHubBudget::in_memory(STABLE);
        budget.observe(Some(59), Some(NOW + HOUR), NOW);
        budget.observe(Some(0), Some(NOW + 1), NOW);
        assert!(budget.take(Priority::User, NOW).is_ok(), "the refilled window's count stands");
    }

    #[test]
    fn a_far_off_refill_time_holds_requests_back_no_longer_than_an_hour() {
        let budget = GitHubBudget::in_memory(STABLE);
        // A computer clock two days behind GitHub's.
        budget.observe(Some(0), Some(NOW + 2 * 86_400), NOW);
        let free = budget.take(Priority::User, NOW).unwrap_err();
        assert!(free <= NOW + MAX_NETWORK_WAIT, "held until {free}");
        assert!(budget.take(Priority::User, NOW + MAX_NETWORK_WAIT).is_ok());
    }

    #[test]
    fn the_last_hour_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("github-budget.json");
        let budget = GitHubBudget::load(path.clone(), DEVELOPER_BUILDS);
        while budget.take(Priority::User, NOW).is_ok() {}
        assert!(GitHubBudget::load(path, DEVELOPER_BUILDS).take(Priority::User, NOW + 60).is_err());
    }

    #[test]
    fn persisting_does_not_hold_the_budget_lock_across_disk_io() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("github-budget.json");
        let budget = std::sync::Arc::new(GitHubBudget::load(path.clone(), 1));
        let flush_in_flight = budget.save_lock.lock().unwrap();
        let writer = {
            let budget = std::sync::Arc::clone(&budget);
            std::thread::spawn(move || budget.take(Priority::User, NOW))
        };
        while budget.state.lock().unwrap().asked.is_empty() {
            std::thread::yield_now();
        }
        // `state` was released before `save_lock`, so another budget check completes without
        // waiting on the disk flush.
        assert!(budget.take(Priority::User, NOW).is_err());
        drop(flush_in_flight);
        assert_eq!(writer.join().unwrap(), Ok(()));
        assert!(GitHubBudget::load(path, 1).take(Priority::User, NOW + 60).is_err());
    }

    #[test]
    fn concurrent_takes_and_observes_persist_without_losing_updates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("github-budget.json");
        let budget = std::sync::Arc::new(GitHubBudget::load(path.clone(), STABLE));
        let taken: usize = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..6)
                .map(|worker| {
                    let budget = std::sync::Arc::clone(&budget);
                    scope.spawn(move || {
                        let mut count = 0;
                        while budget.take(Priority::User, NOW).is_ok() {
                            count += 1;
                            budget.observe(Some(50 - worker), Some(NOW + HOUR), NOW);
                        }
                        count
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).sum()
        });
        assert_eq!(taken, STABLE);
        assert!(GitHubBudget::load(path, STABLE).take(Priority::User, NOW + 60).is_err());
    }
}
