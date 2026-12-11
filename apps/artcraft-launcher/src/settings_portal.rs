//! The XDG desktop portal's settings, which a sandboxed Flatpak can read as well: the shared
//! connection and retry loop behind the desktop appearance (`system_theme.rs`) and animation
//! (`motion.rs`) watchers.

use std::time::Duration;

use zbus::blocking::{Proxy, connection::Builder};

/// The wait before the first retry, and again after a watch that ran until the portal left.
const FIRST_RETRY: Duration = Duration::from_secs(5);
/// The longest wait between retries, where there's no portal at all.
const LONGEST_RETRY: Duration = Duration::from_secs(300);

/// The portal's settings on the session bus. A call gives up after 3 seconds, so a portal that
/// hangs doesn't stall its watcher for zbus' default of 25.
pub fn settings() -> zbus::Result<Proxy<'static>> {
    let connection = Builder::session()?.method_timeout(Duration::from_secs(3)).build()?;
    Proxy::new(&connection, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Settings")
}

/// Runs `watch` again whenever it stops, for as long as `alive` says so: the portal may not be
/// up yet at login, and may restart during the session. Each time it stops, `lost` resets what
/// it published; the wait before the next try doubles, up to 5 minutes, and is back to 5
/// seconds after a watch that worked.
pub fn keep_watching(
    what: &str,
    mut alive: impl FnMut() -> bool,
    mut watch: impl FnMut() -> zbus::Result<()>,
    mut lost: impl FnMut(),
    mut sleep: impl FnMut(Duration),
) {
    let mut retry = FIRST_RETRY;
    while alive() {
        match watch() {
            Ok(()) => retry = FIRST_RETRY,
            Err(e) => log::debug!("{what} portal: {e}"),
        }
        lost();
        sleep(retry);
        retry = (retry * 2).min(LONGEST_RETRY);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    #[test]
    fn a_failed_watch_is_retried_with_a_growing_bounded_wait() {
        let watches = Cell::new(0);
        let mut losses = 0;
        let mut waits = Vec::new();
        keep_watching(
            "test",
            || watches.get() < 12,
            || {
                watches.set(watches.get() + 1);
                Err(zbus::Error::Failure("no portal".into()))
            },
            || losses += 1,
            |wait| waits.push(wait),
        );
        assert_eq!(watches.get(), 12);
        assert_eq!(losses, watches.get());
        assert!(waits.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(waits.first() < waits.last());
        assert!(waits.iter().all(|wait| *wait <= LONGEST_RETRY));
    }

    #[test]
    fn a_watch_that_worked_retries_soon_again() {
        // Two failures, then a watch that ran until the portal left.
        let results = RefCell::new(vec![Ok(()), Err(zbus::Error::Failure("gone".into())), Err(zbus::Error::Failure("gone".into()))]);
        let mut waits = Vec::new();
        keep_watching("test", || !results.borrow().is_empty(), || results.borrow_mut().pop().unwrap_or(Ok(())), || {}, |wait| waits.push(wait));
        assert!(waits.last() < waits.get(1));
    }
}
