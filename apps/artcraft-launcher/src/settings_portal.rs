//! The XDG desktop portal's settings, which a sandboxed Flatpak can read as well: the shared
//! connection and retry loop behind the desktop appearance (`system_theme.rs`) and animation
//! (`motion.rs`) watchers.

use std::time::Duration;

use zbus::MatchRule;
use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::{MessageIterator, Proxy, connection::Builder, proxy::Builder as ProxyBuilder};
use zbus::message::Type as MessageType;
use zbus::proxy::CacheProperties;
use zbus::zvariant::OwnedValue;

const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS_IFACE: &str = "org.freedesktop.portal.Settings";
const DBUS_IFACE: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";

/// The wait before the first retry, and again after a watch that ran until the portal left.
const FIRST_RETRY: Duration = Duration::from_secs(5);
/// The longest wait between retries, where there's no portal at all.
const LONGEST_RETRY: Duration = Duration::from_secs(300);

/// An event on the portal settings watch stream.
#[derive(Debug)]
pub enum PortalEvent {
    SettingChanged(String, String, OwnedValue),
    OwnerLost,
    OwnerAcquired,
}

/// The portal's settings on the session bus. A call gives up after 3 seconds, so a portal that
/// hangs doesn't stall its watcher for zbus' default of 25.
pub fn settings() -> zbus::Result<Proxy<'static>> {
    let connection = Builder::session()?.method_timeout(Duration::from_secs(3)).build()?;
    ProxyBuilder::new(&connection)
        .destination(PORTAL_BUS)?
        .path(PORTAL_PATH)?
        .interface(SETTINGS_IFACE)?
        .cache_properties(CacheProperties::No)
        .build()
}

/// Subscribes to both `SettingChanged` signals (optionally filtered to one `(namespace, key)`)
/// and `NameOwnerChanged` for `org.freedesktop.portal.Desktop`. This connection only watches
/// events; synchronous reads on the settings proxy must not feed their replies into its bounded
/// queue while the consumer is waiting for those replies.
pub fn events(filter: Option<(&str, &str)>) -> zbus::Result<PortalEvents> {
    let connection = Builder::session()?.method_timeout(Duration::from_secs(3)).build()?;
    let dbus = DBusProxy::new(&connection)?;
    let mut setting_rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender(PORTAL_BUS)?
        .interface(SETTINGS_IFACE)?
        .member("SettingChanged")?
        .path(PORTAL_PATH)?;
    if let Some((namespace, key)) = filter {
        setting_rule = setting_rule.arg(0, namespace)?.arg(1, key)?;
    }
    dbus.add_match_rule(setting_rule.build())?;
    let owner_rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender(DBUS_IFACE)?
        .interface(DBUS_IFACE)?
        .member("NameOwnerChanged")?
        .path(DBUS_PATH)?
        .arg(0, PORTAL_BUS)?
        .build();
    dbus.add_match_rule(owner_rule)?;
    Ok(PortalEvents { messages: MessageIterator::from(&connection) })
}

/// Blocking stream of [`PortalEvent`]s produced by [`events`].
pub struct PortalEvents {
    messages: MessageIterator,
}

impl Iterator for PortalEvents {
    type Item = zbus::Result<PortalEvent>;

    fn next(&mut self) -> Option<Self::Item> {
        for message in self.messages.by_ref() {
            match message {
                Ok(msg) => match classify_signal(&msg) {
                    Ok(Some(event)) => return Some(Ok(event)),
                    Ok(None) => continue,
                    Err(e) => return Some(Err(e)),
                },
                Err(e) => return Some(Err(e)),
            }
        }
        None
    }
}

/// Turns a D-Bus message into a [`PortalEvent`] when it is one of our subscribed signals;
/// unrelated messages on the connection (such as our own method replies) return `Ok(None)`.
fn classify_signal(msg: &zbus::Message) -> zbus::Result<Option<PortalEvent>> {
    let header = msg.header();
    if header.message_type() != MessageType::Signal {
        return Ok(None);
    }
    let interface = header.interface().map(|i| i.as_str());
    let member = header.member().map(|m| m.as_str());
    match (interface, member) {
        (Some(SETTINGS_IFACE), Some("SettingChanged")) => {
            let (namespace, key, value): (String, String, OwnedValue) = msg.body().deserialize()?;
            Ok(Some(PortalEvent::SettingChanged(namespace, key, value)))
        }
        (Some(DBUS_IFACE), Some("NameOwnerChanged"))
            if header.sender().is_some_and(|sender| sender.as_str() == DBUS_IFACE)
                && header.path().is_some_and(|path| path.as_str() == DBUS_PATH) =>
        {
            let (name, _old_owner, new_owner): (String, String, String) = msg.body().deserialize()?;
            if name != PORTAL_BUS {
                return Ok(None);
            }
            Ok(Some(if new_owner.is_empty() { PortalEvent::OwnerLost } else { PortalEvent::OwnerAcquired }))
        }
        _ => Ok(None),
    }
}

/// Whether a D-Bus error means the requested setting key is absent on this desktop rather than a
/// portal or transport failure.
fn is_not_found(err: &zbus::Error) -> bool {
    matches!(err, zbus::Error::MethodError(name, _, _) if name.as_str() == "org.freedesktop.portal.Error.NotFound")
}

/// Whether a D-Bus error means `ReadOne` is not implemented by an older portal, so we should
/// fall back to `Read`.
fn is_unknown_method(err: &zbus::Error) -> bool {
    matches!(err, zbus::Error::MethodError(name, _, _) if name.as_str() == "org.freedesktop.DBus.Error.UnknownMethod")
}

/// Reads one portal setting, falling back from `ReadOne` to `Read` only when the portal does not
/// support `ReadOne`. Absent keys return `Ok(None)`; timeouts, missing-portal errors, and bus
/// failures propagate so [`keep_watching`] retries.
pub fn read_setting(settings: &Proxy<'_>, namespace: &str, key: &str) -> zbus::Result<Option<OwnedValue>> {
    read_setting_with(|method| settings.call(method, &(namespace, key)))
}

fn read_setting_with(mut call: impl FnMut(&str) -> zbus::Result<OwnedValue>) -> zbus::Result<Option<OwnedValue>> {
    match call("ReadOne") {
        Ok(value) => Ok(Some(value)),
        Err(e) if is_not_found(&e) => Ok(None),
        Err(e) if is_unknown_method(&e) => match call("Read") {
            Ok(value) => Ok(Some(value)),
            Err(e) if is_not_found(&e) => Ok(None),
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    }
}

/// Runs `watch` again whenever it stops, for as long as `alive` says so: the portal may not be
/// up yet at login, and may restart during the session. Each time it stops, `lost` resets what
/// it published; the wait before the next try doubles, up to 5 minutes, and is back to 5
/// seconds after a watch that worked.
pub fn keep_watching(
    what: &str,
    mut alive: impl FnMut() -> bool,
    mut watch: impl FnMut(&mut dyn FnMut()) -> zbus::Result<()>,
    mut lost: impl FnMut(),
    mut sleep: impl FnMut(Duration),
) {
    let mut retry = FIRST_RETRY;
    while alive() {
        let mut ready = false;
        if let Err(e) = watch(&mut || ready = true) {
            log::debug!("{what} portal: {e}");
        }
        if ready {
            retry = FIRST_RETRY;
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
            |_| {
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
        // Two startup failures, then a watch that initialized but later lost the portal.
        let results = RefCell::new(vec![true, false, false]);
        let mut waits = Vec::new();
        keep_watching(
            "test",
            || !results.borrow().is_empty(),
            |ready| {
                if results.borrow_mut().pop().unwrap() {
                    ready();
                }
                Err(zbus::Error::Failure("gone".into()))
            },
            || {},
            |wait| waits.push(wait),
        );
        assert_eq!(waits, [FIRST_RETRY, FIRST_RETRY * 2, FIRST_RETRY]);
    }

    fn method_error(name: &'static str) -> zbus::Error {
        let error_name = zbus::names::OwnedErrorName::try_from(name).unwrap();
        let msg = zbus::Message::method_call("/", "Ping").unwrap().interface("org.example.Test").unwrap().build(&()).unwrap();
        zbus::Error::MethodError(error_name, None, msg)
    }

    #[test]
    fn read_setting_falls_back_on_unknown_method_and_propagates_transport_errors() {
        let mut called = Vec::new();
        let val = read_setting_with(|m| {
            called.push(m.to_owned());
            if m == "ReadOne" { Err(method_error("org.freedesktop.DBus.Error.UnknownMethod")) } else { Ok(OwnedValue::from(1u32)) }
        })
        .unwrap();
        assert_eq!(called, ["ReadOne", "Read"]);
        assert!(val.is_some());

        // NotFound returns Ok(None) without falling back.
        let mut called = Vec::new();
        let absent = read_setting_with(|m| {
            called.push(m.to_owned());
            Err(method_error("org.freedesktop.portal.Error.NotFound"))
        })
        .unwrap();
        assert_eq!(called, ["ReadOne"]);
        assert!(absent.is_none());

        // Timeouts / service-unknown propagate immediately so keep_watching retries.
        let mut called = Vec::new();
        let err = read_setting_with(|m| {
            called.push(m.to_owned());
            Err(method_error("org.freedesktop.DBus.Error.NoReply"))
        });
        assert_eq!(called, ["ReadOne"]);
        assert!(err.is_err());
    }

    #[test]
    fn classify_signal_tracks_portal_owner_loss_and_acquisition() {
        let lost_msg = zbus::Message::signal(DBUS_PATH, DBUS_IFACE, "NameOwnerChanged")
            .unwrap()
            .sender(DBUS_IFACE)
            .unwrap()
            .build(&(PORTAL_BUS, ":1.42", ""))
            .unwrap();
        assert!(matches!(classify_signal(&lost_msg).unwrap(), Some(PortalEvent::OwnerLost)));

        let acquired_msg = zbus::Message::signal(DBUS_PATH, DBUS_IFACE, "NameOwnerChanged")
            .unwrap()
            .sender(DBUS_IFACE)
            .unwrap()
            .build(&(PORTAL_BUS, "", ":1.99"))
            .unwrap();
        assert!(matches!(classify_signal(&acquired_msg).unwrap(), Some(PortalEvent::OwnerAcquired)));

        let other_msg = zbus::Message::signal(DBUS_PATH, DBUS_IFACE, "NameOwnerChanged")
            .unwrap()
            .sender(DBUS_IFACE)
            .unwrap()
            .build(&("org.example.Other", ":1.1", ""))
            .unwrap();
        assert!(classify_signal(&other_msg).unwrap().is_none());

        let other_sender = zbus::Message::signal(DBUS_PATH, DBUS_IFACE, "NameOwnerChanged")
            .unwrap()
            .sender(":1.22")
            .unwrap()
            .build(&(PORTAL_BUS, ":1.42", ""))
            .unwrap();
        assert!(classify_signal(&other_sender).unwrap().is_none());

        let changed_msg = zbus::Message::signal(PORTAL_PATH, SETTINGS_IFACE, "SettingChanged")
            .unwrap()
            .build(&("org.freedesktop.appearance", "reduced-motion", OwnedValue::from(1u32)))
            .unwrap();
        assert!(matches!(
            classify_signal(&changed_msg).unwrap(),
            Some(PortalEvent::SettingChanged(ns, key, _)) if ns == "org.freedesktop.appearance" && key == "reduced-motion"
        ));
    }
}
