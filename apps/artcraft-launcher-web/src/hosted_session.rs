//! Browser session data and ordering for hosted workspace verification.

use std::cell::Cell;

#[derive(Clone)]
#[cfg_attr(all(target_arch = "wasm32", feature = "server"), derive(serde::Deserialize))]
pub(crate) struct Session {
    pub(crate) namespace: String,
    pub(crate) label: String,
    pub(crate) admin: bool,
    pub(crate) csrf: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionUpdate {
    None,
    AccountDetailsChanged,
    Expire,
}

#[derive(Default)]
pub(crate) struct SessionVerification(Cell<u64>);

impl SessionVerification {
    pub(crate) fn begin(&self) -> u64 {
        let request = self.0.get().wrapping_add(1);
        self.0.set(request);
        request
    }

    /// A missing response session denotes the server reporting that sign-in is required.
    pub(crate) fn apply(&self, request: u64, current: &mut Option<Session>, refreshed: Option<Session>) -> SessionUpdate {
        if self.0.get() != request {
            return SessionUpdate::None;
        }
        let Some(previous) = current.as_mut() else { return SessionUpdate::None };
        let Some(refreshed) = refreshed else { return SessionUpdate::Expire };
        if previous.namespace != refreshed.namespace {
            return SessionUpdate::Expire;
        }

        let details_changed = previous.label != refreshed.label || previous.admin != refreshed.admin;
        *previous = refreshed;
        if details_changed { SessionUpdate::AccountDetailsChanged } else { SessionUpdate::None }
    }
}

#[cfg(test)]
mod tests {
    use super::{Session, SessionUpdate, SessionVerification};

    fn session(namespace: &str, csrf: &str) -> Session {
        Session { namespace: namespace.into(), label: String::from("Test account"), admin: false, csrf: csrf.into() }
    }

    #[test]
    fn same_account_refresh_replaces_the_csrf_token_without_rebuilding_the_workspace() {
        let verification = SessionVerification::default();
        let mut current = Some(session("account", "original"));
        let refreshed = session("account", "refreshed");
        let fresh_token = refreshed.csrf.clone();

        assert_eq!(verification.apply(verification.begin(), &mut current, Some(refreshed)), SessionUpdate::None);
        assert_eq!(current.as_ref().map(|session| &session.csrf), Some(&fresh_token));
    }

    #[test]
    fn earlier_verifications_cannot_replace_or_expire_a_refreshed_session() {
        let verification = SessionVerification::default();
        let mut current = Some(session("account", "original"));
        let earlier = verification.begin();
        let latest = verification.begin();
        let mut refreshed = session("account", "refreshed");
        refreshed.admin = true;
        let fresh_token = refreshed.csrf.clone();

        assert_eq!(verification.apply(latest, &mut current, Some(refreshed)), SessionUpdate::AccountDetailsChanged);
        assert_eq!(verification.apply(earlier, &mut current, Some(session("account", "stale"))), SessionUpdate::None);
        assert_eq!(verification.apply(earlier, &mut current, None), SessionUpdate::None);
        assert_eq!(current.as_ref().map(|session| &session.csrf), Some(&fresh_token));
        assert!(current.is_some_and(|session| session.admin));
    }

    #[test]
    fn the_latest_verification_expires_a_workspace_when_signed_out_or_switched_to_another_account() {
        let verification = SessionVerification::default();
        let mut current = Some(session("account", "original"));

        assert_eq!(verification.apply(verification.begin(), &mut current, None), SessionUpdate::Expire);
        assert_eq!(verification.apply(verification.begin(), &mut current, Some(session("other-account", "unrelated"))), SessionUpdate::Expire);
        assert!(current.is_some_and(|session| session.namespace == "account"));
    }
}
