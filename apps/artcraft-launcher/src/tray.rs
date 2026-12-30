//! The tray (menu bar) icon: show the window, check for updates, quit.

use artcraft_launcher_ui_egui::i18n;

use std::sync::mpsc::{Receiver, Sender, channel};

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum TrayAction {
    Toggle,
    Show,
    Check,
    Open(&'static str),
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    show: MenuId,
    check: MenuId,
    quit: MenuId,
    rx: Receiver<TrayAction>,
    tooltip: String,
    language: String,
    labels: Vec<(MenuItem, &'static str)>,
    #[cfg(all(unix, not(target_os = "macos")))]
    sni: sni::Monitor,
}

fn load_icon() -> Result<tray_icon::Icon, String> {
    // The ArtCraft "A" mark (an ArtCraft trademark, not MIT/Apache: docs/brand/LICENSE-brand.txt).
    // macOS tints the black mark to the menu bar's colours as a template image; elsewhere the
    // blue mark is shown as supplied.
    let bytes: &[u8] = if cfg!(target_os = "macos") {
        include_bytes!("../../../docs/brand/artcraft-mark-black-44.png")
    } else {
        include_bytes!("../../../docs/brand/artcraft-mark-64.png")
    };
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?.into_rgba8();
    let (w, h) = img.dimensions();
    tray_icon::Icon::from_rgba(img.into_raw(), w, h).map_err(|e| e.to_string())
}

/// Names the icon for Linux and the BSDs. tray-icon's default id is "<pid>-<n>" and the title is
/// empty, and StatusNotifierItem hosts (KDE, GNOME's AppIndicator extension) fall back to the id
/// when there is no title, so the tray showed a number like "61965-1" instead of the app name.
/// Windows and macOS keep tray-icon's defaults: there the title is drawn next to the icon (macOS)
/// or unsupported (Windows), and the id never reaches the user.
fn identity(builder: TrayIconBuilder) -> TrayIconBuilder {
    if cfg!(any(target_os = "macos", target_os = "windows")) { builder } else { builder.with_id("artcraft-launcher").with_title("ArtCraft Launcher") }
}

/// On Linux and the BSDs, `tray-icon`'s `ksni` backend builds with `assume_sni_available(true)`,
/// so `TrayIconBuilder::build()` succeeds even on desktops without a StatusNotifier host (such as
/// stock GNOME). Monitor `org.kde.StatusNotifierWatcher` in the background so:
/// - normal startup never blocks the UI thread waiting on D-Bus,
/// - closing the window or starting with `--hidden` never hides into a non-existent tray, and
/// - a panel that registers its StatusNotifier host after login enables the tray automatically.
#[cfg(all(unix, not(target_os = "macos")))]
mod sni {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use zbus::MatchRule;
    use zbus::blocking::fdo::DBusProxy;
    use zbus::blocking::{MessageIterator, Proxy, connection::Builder, proxy::Builder as ProxyBuilder};
    use zbus::message::Type as MessageType;
    use zbus::proxy::CacheProperties;

    const WATCHER_BUS: &str = "org.kde.StatusNotifierWatcher";
    const WATCHER_PATH: &str = "/StatusNotifierWatcher";
    const WATCHER_IFACE: &str = "org.kde.StatusNotifierWatcher";
    const DBUS_IFACE: &str = "org.freedesktop.DBus";
    const DBUS_PATH: &str = "/org/freedesktop/DBus";

    const METHOD_TIMEOUT: Duration = Duration::from_secs(2);
    pub(super) const INITIAL_WAIT: Duration = Duration::from_secs(2);
    const FIRST_RETRY: Duration = Duration::from_secs(2);
    const LONGEST_RETRY: Duration = Duration::from_secs(60);

    #[derive(Debug, PartialEq, Eq)]
    enum SniEvent {
        HostRegistered,
        HostUnregistered,
        WatcherLost,
        WatcherAcquired,
    }

    pub(super) struct Monitor {
        available: Arc<AtomicBool>,
        ready: Arc<(Mutex<bool>, Condvar)>,
        started: Instant,
    }

    impl Monitor {
        pub(super) fn start(wake: impl Fn() + Send + 'static) -> Self {
            let started = Instant::now();
            let available = Arc::new(AtomicBool::new(false));
            let ready = Arc::new((Mutex::new(false), Condvar::new()));
            let state = Arc::downgrade(&available);
            let ready_bg = Arc::clone(&ready);
            let mark_ready = move || {
                let (lock, cv) = &*ready_bg;
                let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
                if !*done {
                    *done = true;
                    cv.notify_all();
                }
            };
            if let Err(e) = std::thread::Builder::new().name("sni-host".into()).spawn(move || {
                let publish = |avail: bool| {
                    if let Some(flag) = state.upgrade()
                        && flag.swap(avail, Ordering::Relaxed) != avail
                    {
                        wake();
                    }
                };
                let mut retry = FIRST_RETRY;
                while state.strong_count() > 0 {
                    match watch(&publish, &mark_ready) {
                        Ok(()) => retry = FIRST_RETRY,
                        Err(e) => log::debug!("StatusNotifierWatcher: {e}"),
                    }
                    mark_ready();
                    publish(false);
                    std::thread::sleep(retry);
                    retry = (retry * 2).min(LONGEST_RETRY);
                }
            }) {
                log::warn!("couldn't watch StatusNotifierWatcher: {e}");
                let (lock, cv) = &*ready;
                *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
                cv.notify_all();
            }
            Self { available, ready, started }
        }

        pub(super) fn is_available(&self) -> bool {
            self.available.load(Ordering::Relaxed)
        }

        /// Waits for the first host check, at most until `timeout` after the monitor started, so
        /// several waits (a `--hidden` start can wait twice) share one deadline.
        pub(super) fn wait_initial(&self, timeout: Duration) {
            let (lock, cv) = &*self.ready;
            let deadline = self.started + timeout;
            let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
            while !*done {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                let (guard, result) = cv.wait_timeout(done, remaining).unwrap_or_else(PoisonError::into_inner);
                done = guard;
                if result.timed_out() {
                    break;
                }
            }
        }
    }

    /// A transient read error is not a permanent "no host" observation. Publish the safe
    /// value immediately, then let the caller restart its watch.
    fn publish_host_result<E>(result: Result<bool, E>, publish: &impl Fn(bool)) -> Result<(), E> {
        publish(result.as_ref().copied().unwrap_or(false));
        result.map(|_| ())
    }

    fn read_host_available(proxy: &Proxy<'_>, publish: &impl Fn(bool)) -> zbus::Result<()> {
        publish_host_result(proxy.get_property::<bool>("IsStatusNotifierHostRegistered"), publish)
    }

    fn classify_signal(msg: &zbus::Message) -> zbus::Result<Option<SniEvent>> {
        let header = msg.header();
        if header.message_type() != MessageType::Signal {
            return Ok(None);
        }
        let interface = header.interface().map(|i| i.as_str());
        let member = header.member().map(|m| m.as_str());
        match (interface, member) {
            (Some(WATCHER_IFACE), Some("StatusNotifierHostRegistered")) => Ok(Some(SniEvent::HostRegistered)),
            (Some(WATCHER_IFACE), Some("StatusNotifierHostUnregistered")) => Ok(Some(SniEvent::HostUnregistered)),
            (Some(DBUS_IFACE), Some("NameOwnerChanged")) if header.sender().is_some_and(|sender| sender.as_str() == DBUS_IFACE) => {
                let (name, _old_owner, new_owner): (String, String, String) = msg.body().deserialize()?;
                if name != WATCHER_BUS {
                    return Ok(None);
                }
                Ok(Some(if new_owner.is_empty() { SniEvent::WatcherLost } else { SniEvent::WatcherAcquired }))
            }
            _ => Ok(None),
        }
    }

    fn watch(publish: &impl Fn(bool), mark_ready: &impl Fn()) -> zbus::Result<()> {
        let conn = Builder::session()?.method_timeout(METHOD_TIMEOUT).build()?;
        // Disable property caching so `get_property` issues `Get` (subject to `method_timeout`)
        // instead of an un-timed `GetAll`.
        let proxy = ProxyBuilder::new(&conn)
            .destination(WATCHER_BUS)?
            .path(WATCHER_PATH)?
            .interface(WATCHER_IFACE)?
            .cache_properties(CacheProperties::No)
            .build()?;
        let dbus = DBusProxy::new(&conn)?;
        for member in ["StatusNotifierHostRegistered", "StatusNotifierHostUnregistered"] {
            let rule = MatchRule::builder().msg_type(MessageType::Signal).interface(WATCHER_IFACE)?.member(member)?.path(WATCHER_PATH)?.build();
            dbus.add_match_rule(rule)?;
        }
        let owner_rule = MatchRule::builder()
            .msg_type(MessageType::Signal)
            .sender(DBUS_IFACE)?
            .interface(DBUS_IFACE)?
            .member("NameOwnerChanged")?
            .path(DBUS_PATH)?
            .arg(0, WATCHER_BUS)?
            .build();
        dbus.add_match_rule(owner_rule)?;
        // Subscribe before reading so a host registering during startup is not missed.
        let messages = MessageIterator::from(&conn);
        read_host_available(&proxy, publish)?;
        mark_ready();
        for message in messages {
            let msg = message?;
            match classify_signal(&msg)? {
                Some(SniEvent::HostRegistered | SniEvent::HostUnregistered | SniEvent::WatcherAcquired) => read_host_available(&proxy, publish)?,
                Some(SniEvent::WatcherLost) => publish(false),
                None => {}
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn host_availability_decision_covers_host_no_host_and_bus_error() {
            let available = std::cell::Cell::new(false);
            let publish = |value| available.set(value);
            assert_eq!(publish_host_result(Ok::<_, &str>(true), &publish), Ok(()));
            assert!(available.get());
            assert_eq!(publish_host_result(Ok::<_, &str>(false), &publish), Ok(()));
            assert!(!available.get());
            available.set(true);
            assert_eq!(publish_host_result(Err("session bus unavailable"), &publish), Err("session bus unavailable"));
            assert!(!available.get());
        }

        #[test]
        fn waits_for_the_first_host_check_share_one_deadline() {
            let monitor = Monitor {
                available: Arc::new(AtomicBool::new(false)),
                ready: Arc::new((Mutex::new(false), Condvar::new())),
                started: Instant::now(),
            };
            let timeout = Duration::from_millis(300);
            let begun = Instant::now();
            monitor.wait_initial(timeout);
            monitor.wait_initial(timeout);
            // The check never finishes; the second wait must not start a fresh timeout.
            assert!(begun.elapsed() < timeout * 2);
        }

        #[test]
        fn classify_signal_handles_host_and_watcher_lifecycle() {
            let registered = zbus::Message::signal(WATCHER_PATH, WATCHER_IFACE, "StatusNotifierHostRegistered").unwrap().build(&()).unwrap();
            assert_eq!(classify_signal(&registered).unwrap(), Some(SniEvent::HostRegistered));

            let unregistered = zbus::Message::signal(WATCHER_PATH, WATCHER_IFACE, "StatusNotifierHostUnregistered").unwrap().build(&()).unwrap();
            assert_eq!(classify_signal(&unregistered).unwrap(), Some(SniEvent::HostUnregistered));

            let owner_changed = |name: &str, old: &str, new: &str| {
                zbus::Message::signal(DBUS_PATH, DBUS_IFACE, "NameOwnerChanged")
                    .unwrap()
                    .sender(DBUS_IFACE)
                    .unwrap()
                    .build(&(name, old, new))
                    .unwrap()
            };
            let lost = owner_changed(WATCHER_BUS, ":1.7", "");
            assert_eq!(classify_signal(&lost).unwrap(), Some(SniEvent::WatcherLost));

            let acquired = owner_changed(WATCHER_BUS, "", ":1.9");
            assert_eq!(classify_signal(&acquired).unwrap(), Some(SniEvent::WatcherAcquired));

            let other = owner_changed("org.example.Other", ":1.1", "");
            assert_eq!(classify_signal(&other).unwrap(), None);
        }
    }
}

impl Tray {
    /// Creates the tray icon. `wake` repaints the UI so it sees the action, even when hidden.
    /// `on_quit` runs when Quit is picked, before the UI can see it: the UI may never get to.
    pub fn new(wake: impl Fn() + Send + Sync + Clone + 'static, on_quit: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        #[cfg(all(unix, not(target_os = "macos")))]
        let sni = sni::Monitor::start({
            let wake = wake.clone();
            move || wake()
        });
        let show = MenuItem::new(i18n::t("Show ArtCraft Launcher"), true, None);
        let check = MenuItem::new(i18n::t("Check for Updates"), true, None);
        use artcraft_launcher_core::catalog::{GITHUB_URL, WEBSITE_URL};
        let website = MenuItem::new(i18n::t("Visit getartcraft.com"), true, None);
        let github = MenuItem::new(i18n::t("ArtCraft on GitHub"), true, None);
        let discord = MenuItem::new(i18n::t("Join the ArtCraft Discord"), true, None);
        let quit = MenuItem::new(i18n::t("Quit ArtCraft Launcher"), true, None);
        let menu = Menu::new();
        menu.append_items(&[&show, &check, &PredefinedMenuItem::separator(), &website, &github, &discord, &PredefinedMenuItem::separator(), &quit])
            .map_err(|e| e.to_string())?;
        let links = [(website.id().clone(), WEBSITE_URL), (github.id().clone(), GITHUB_URL)];
        let discord_id = discord.id().clone();
        let image = load_icon()?;
        let builder = identity(TrayIconBuilder::new()).with_menu(Box::new(menu));
        // macOS draws the icon as a template image (recoloured for light and dark menu bars).
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(image);
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(image);
        let icon = builder.with_menu_on_left_click(cfg!(target_os = "macos")).with_tooltip("ArtCraft Launcher").build().map_err(|e| e.to_string())?;
        let (tx, rx): (Sender<TrayAction>, Receiver<TrayAction>) = channel();
        let (show_id, check_id, quit_id) = (show.id().clone(), check.id().clone(), quit.id().clone());
        {
            let tx = tx.clone();
            let wake = wake.clone();
            let ids = (show_id.clone(), check_id.clone(), quit_id.clone(), discord_id);
            MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
                let action = if e.id == ids.0 {
                    TrayAction::Show
                } else if e.id == ids.1 {
                    TrayAction::Check
                } else if e.id == ids.2 {
                    TrayAction::Quit
                } else if e.id == ids.3 {
                    TrayAction::Open(artcraft_launcher_native::process::discord_url())
                } else if let Some((_, url)) = links.iter().find(|(id, _)| *id == e.id) {
                    TrayAction::Open(url)
                } else {
                    return;
                };
                if matches!(action, TrayAction::Quit) {
                    on_quit();
                }
                let _ = tx.send(action);
                wake();
            }));
        }
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                let _ = tx.send(TrayAction::Toggle);
                wake();
            }
        }));
        let labels = vec![
            (show, "Show ArtCraft Launcher"),
            (check, "Check for Updates"),
            (website, "Visit getartcraft.com"),
            (github, "ArtCraft on GitHub"),
            (discord, "Join the ArtCraft Discord"),
            (quit, "Quit ArtCraft Launcher"),
        ];
        Ok(Self {
            icon,
            show: show_id,
            check: check_id,
            quit: quit_id,
            rx,
            tooltip: String::new(),
            language: String::new(),
            labels,
            #[cfg(all(unix, not(target_os = "macos")))]
            sni,
        })
    }

    /// Whether the tray icon is backed by a live system tray host.
    pub fn is_available(&self) -> bool {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            self.sni.is_available()
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        {
            true
        }
    }

    /// Waits briefly for the initial StatusNotifier host check on Linux and the BSDs. Called only
    /// on `--hidden` startup (before mapping a window) so normal startup never blocks the UI thread.
    pub fn wait_for_host_check(&self) {
        #[cfg(all(unix, not(target_os = "macos")))]
        self.sni.wait_initial(sni::INITIAL_WAIT);
    }

    pub fn actions(&self) -> Vec<TrayAction> {
        self.rx.try_iter().collect()
    }

    /// Shows or hides the menu-bar icon to match the macOS window lifecycle.
    #[cfg(target_os = "macos")]
    pub fn set_visible(&self, visible: bool) -> Result<(), String> {
        self.icon.set_visible(visible).map_err(|e| e.to_string())
    }

    pub fn set_updates(&mut self, count: usize) {
        let lang = i18n::current();
        if self.language != lang.code() {
            for (item, source) in &self.labels {
                item.set_text(i18n::tr(lang, source));
            }
            self.language = lang.code().to_string();
        }
        let tip = if count == 0 {
            "ArtCraft Launcher".to_string()
        } else {
            i18n::trn(lang, count as u64, "ArtCraft Launcher · {n} update available", "ArtCraft Launcher · {n} updates available")
        };
        if tip != self.tooltip {
            let _ = self.icon.set_tooltip(Some(&tip));
            self.tooltip = tip;
        }
    }

    #[allow(dead_code)]
    pub fn ids(&self) -> (&MenuId, &MenuId, &MenuId) {
        (&self.show, &self.check, &self.quit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_tray_has_a_stable_id_not_the_process_id() {
        let id = identity(TrayIconBuilder::new()).id().clone();
        let pid = std::process::id().to_string();
        if cfg!(any(target_os = "macos", target_os = "windows")) {
            // Left as tray-icon picks it there: "<pid>-<n>".
            assert!(id.as_ref().starts_with(&pid), "{id:?}");
        } else {
            assert_eq!(id.as_ref(), "artcraft-launcher");
        }
    }
}
