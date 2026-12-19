//! Who may use the downloads folder right now.
//!
//! Two kinds of work touch the folder (`Paths::downloads`):
//! - A job that uses it for downloads, packages or installer session files. It holds a
//!   [`CacheUse`] from the moment it is admitted until it ends. Any number may hold one at once.
//! - A change to the folder as a whole: moving it, clearing it, Reset. It holds the one
//!   [`CacheChange`] for as long as it runs.
//!
//! Invariant: a `CacheChange` and a `CacheUse` for the same profile never exist together, and
//! neither waits for the other. Whoever asks second is refused with a message for the person, so
//! a job can never have its files moved or removed under it, and a move can never miss a file a
//! job is still writing. A disabled button in Settings is a courtesy on top of this, not the
//! guard.
//!
//! The gate is per profile (the Stable and Developer Build profiles keep separate downloads),
//! keyed by the profile's data folder, which also keeps tests with their own folders apart.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::paths::Paths;

#[derive(Default)]
struct State {
    users: usize,
    changing: bool,
}

static GATES: Mutex<BTreeMap<PathBuf, State>> = Mutex::new(BTreeMap::new());

fn gates() -> MutexGuard<'static, BTreeMap<PathBuf, State>> {
    GATES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes the profile's state, and forgets a profile nobody holds.
fn release(profile: &PathBuf, change: impl FnOnce(&mut State)) {
    let mut gates = gates();
    if let Some(state) = gates.get_mut(profile) {
        change(state);
        if state.users == 0 && !state.changing {
            gates.remove(profile);
        }
    }
}

/// A job's hold on the downloads folder. Dropping it (the job ended, or never ran) gives it up.
#[derive(Debug)]
pub struct CacheUse(PathBuf);

impl Drop for CacheUse {
    fn drop(&mut self) {
        release(&self.0, |state| state.users = state.users.saturating_sub(1));
    }
}

/// The hold of a move, clear or reset on the downloads folder. Dropping it gives it up.
#[derive(Debug)]
pub struct CacheChange(PathBuf);

impl Drop for CacheChange {
    fn drop(&mut self) {
        release(&self.0, |state| state.changing = false);
    }
}

/// Admits a job that uses the downloads folder, unless the folder is being changed.
pub fn enter(paths: &Paths) -> Result<CacheUse, String> {
    let mut gates = gates();
    let state = gates.entry(paths.data.clone()).or_default();
    if state.changing {
        return Err("The downloads folder is being moved or cleared. Try again in a moment.".into());
    }
    state.users += 1;
    Ok(CacheUse(paths.data.clone()))
}

/// Admits a change to the downloads folder, unless a job is using it or another change runs.
pub fn change(paths: &Paths) -> Result<CacheChange, String> {
    let mut gates = gates();
    let state = gates.entry(paths.data.clone()).or_default();
    if state.changing {
        return Err("The downloads folder is already being moved or cleared.".into());
    }
    if state.users > 0 {
        return Err("An app operation is using the downloads folder. Finish or cancel it first.".into());
    }
    state.changing = true;
    Ok(CacheChange(paths.data.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_and_a_change_never_hold_the_folder_together() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());

        let (first, second) = (enter(&paths).unwrap(), enter(&paths).unwrap());
        assert!(change(&paths).is_err(), "two jobs hold it");
        drop(first);
        assert!(change(&paths).is_err(), "one job still holds it");
        drop(second);

        let moving = change(&paths).unwrap();
        assert!(enter(&paths).is_err(), "no job starts under a move");
        assert!(change(&paths).is_err(), "one change at a time");
        drop(moving);
        assert!(enter(&paths).is_ok());
    }

    #[test]
    fn each_profile_has_its_own_gate() {
        let (one, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let _moving = change(&Paths::under(one.path())).unwrap();
        assert!(enter(&Paths::under(other.path())).is_ok());
    }
}
