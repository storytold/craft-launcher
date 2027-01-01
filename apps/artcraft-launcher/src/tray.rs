//! The tray (menu bar) icon: show the window, check for updates, quit.

use artcraft_launcher_ui_egui::i18n;

use std::sync::mpsc::{Receiver, Sender, channel};

#[cfg(not(target_os = "macos"))]
use tray_icon::menu::MenuEvent;
use tray_icon::menu::{Menu, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, PartialEq, Eq)]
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

// The tray shares muda's process-wide callback with the application menu on macOS.
// Never use command IDs from the application menu here.
const SHOW_ID: &str = "launcher.tray.show";
const CHECK_ID: &str = "launcher.tray.check";
const WEBSITE_ID: &str = "launcher.tray.website";
const GITHUB_ID: &str = "launcher.tray.github";
const DISCORD_ID: &str = "launcher.tray.discord";
const QUIT_ID: &str = "launcher.tray.quit";

fn action_for_id(id: &str) -> Option<TrayAction> {
    use artcraft_launcher_core::catalog::{GITHUB_URL, WEBSITE_URL};
    match id {
        SHOW_ID => Some(TrayAction::Show),
        CHECK_ID => Some(TrayAction::Check),
        WEBSITE_ID => Some(TrayAction::Open(WEBSITE_URL)),
        GITHUB_ID => Some(TrayAction::Open(GITHUB_URL)),
        DISCORD_ID => Some(TrayAction::Open(artcraft_launcher_native::process::discord_url())),
        QUIT_ID => Some(TrayAction::Quit),
        _ => None,
    }
}

/// Dispatch a recognized tray command exactly once, waking even a hidden window. Quit arms
/// the shutdown watchdog before delivery, so a stalled UI cannot lose the request.
fn dispatch_action(id: &str, tx: &Sender<TrayAction>, wake: impl Fn(), on_quit: impl Fn()) -> bool {
    let Some(action) = action_for_id(id) else { return false };
    if matches!(action, TrayAction::Quit) {
        on_quit();
    }
    let _ = tx.send(action);
    wake();
    true
}

impl Tray {
    /// Creates the tray icon. `wake` repaints the UI so it sees the action, even when hidden.
    /// `on_quit` runs when Quit is picked, before the UI can see it: the UI may never get to.
    pub fn new(wake: impl Fn() + Send + Sync + Clone + 'static, on_quit: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        let show = MenuItem::with_id(SHOW_ID, i18n::t("Show ArtCraft Launcher"), true, None);
        let check = MenuItem::with_id(CHECK_ID, i18n::t("Check for Updates"), true, None);
        let website = MenuItem::with_id(WEBSITE_ID, i18n::t("Visit getartcraft.com"), true, None);
        let github = MenuItem::with_id(GITHUB_ID, i18n::t("ArtCraft on GitHub"), true, None);
        let discord = MenuItem::with_id(DISCORD_ID, i18n::t("Join the ArtCraft Discord"), true, None);
        let quit = MenuItem::with_id(QUIT_ID, i18n::t("Quit ArtCraft Launcher"), true, None);
        let menu = Menu::new();
        menu.append_items(&[&show, &check, &PredefinedMenuItem::separator(), &website, &github, &discord, &PredefinedMenuItem::separator(), &quit])
            .map_err(|e| e.to_string())?;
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
            let dispatch = move |id: &str| dispatch_action(id, &tx, &wake, &on_quit);
            #[cfg(target_os = "macos")]
            if !craft_menu::mac::register_auxiliary_handler(std::sync::Arc::new(move |id, _| dispatch(id))) {
                return Err("couldn't register the tray menu handler".into());
            }
            #[cfg(not(target_os = "macos"))]
            MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
                let _ = dispatch(e.id.as_ref());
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
        Ok(Self { icon, show: show_id, check: check_id, quit: quit_id, rx, tooltip: String::new(), language: String::new(), labels })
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
    fn tray_routes_only_its_own_ids() {
        assert_eq!(action_for_id(SHOW_ID), Some(TrayAction::Show));
        assert_eq!(action_for_id(CHECK_ID), Some(TrayAction::Check));
        assert_eq!(action_for_id(QUIT_ID), Some(TrayAction::Quit));
        assert!(matches!(action_for_id(WEBSITE_ID), Some(TrayAction::Open(_))));
        assert!(matches!(action_for_id(GITHUB_ID), Some(TrayAction::Open(_))));
        assert!(matches!(action_for_id(DISCORD_ID), Some(TrayAction::Open(_))));
        for id in ["launcher.menu.quit", "launcher.menu.settings", "launcher.menu.check", "launcher.tray.unknown"] {
            assert_eq!(action_for_id(id), None, "{id}");
        }
    }

    #[test]
    fn tray_dispatch_wakes_once_and_arms_quit_before_delivery() {
        use std::cell::RefCell;
        let (tx, rx) = channel();
        let events = RefCell::new(Vec::new());
        let wake = || events.borrow_mut().push("wake");
        let quit = || {
            assert!(rx.try_recv().is_err(), "watchdog must arm before delivery");
            events.borrow_mut().push("quit");
        };
        assert!(!dispatch_action("launcher.menu.quit", &tx, wake, quit));
        assert!(events.borrow().is_empty());
        assert!(dispatch_action(SHOW_ID, &tx, wake, quit));
        assert_eq!(rx.try_recv().unwrap(), TrayAction::Show);
        assert!(dispatch_action(CHECK_ID, &tx, wake, quit));
        assert_eq!(rx.try_recv().unwrap(), TrayAction::Check);
        assert!(dispatch_action(QUIT_ID, &tx, wake, quit));
        assert_eq!(rx.try_recv().unwrap(), TrayAction::Quit);
        assert!(rx.try_recv().is_err());
        assert_eq!(*events.borrow(), ["wake", "wake", "quit", "wake"]);
    }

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
