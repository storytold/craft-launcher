//! Native macOS menus are owned by craft-menu; the launcher handles only its own actions.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use artcraft_launcher_ui_egui::i18n;
use craft_keymap::{Chord, Key, Mods};
use craft_menu::{Gate, Item, ItemRole, LayoutOptions, Menu, MenuBar, MenuRole, NativeMenu, Node, mac, mac_layout};

use super::Waker;

const APP_NAME: &str = "ArtCraft Launcher";
const ABOUT: &str = "launcher.menu.about";
const SETTINGS: &str = "launcher.menu.settings";
const CHECK: &str = "launcher.menu.check";
const QUIT: &str = "launcher.menu.quit";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    About,
    Settings,
    Check,
    Quit,
}

fn action(id: &str) -> Option<Action> {
    match id {
        ABOUT => Some(Action::About),
        SETTINGS => Some(Action::Settings),
        CHECK => Some(Action::Check),
        QUIT => Some(Action::Quit),
        _ => None,
    }
}

fn model(lang: i18n::Lang, typing: bool, settings_allowed: bool) -> MenuBar {
    let label = |source| i18n::tr(lang, source).to_owned();
    let app = Menu::new(
        APP_NAME,
        vec![
            Item::new(ABOUT, label("About ArtCraft Launcher")).role(ItemRole::About).into(),
            Item::new(SETTINGS, label("Settings")).role(ItemRole::Settings).enabled(settings_allowed).into(),
            Item::new(CHECK, label("Check for Updates")).into(),
            // An explicit Quit runs the launcher's shutdown path, not the window's close-to-tray path.
            Item::new(QUIT, label("Quit ArtCraft Launcher")).role(ItemRole::Quit).into(),
        ],
    )
    .role(MenuRole::App);

    // Give the active egui text field its usual edit shortcuts; craft-menu passes keyboard and
    // clicked edit actions back to the focused field and substitutes native responders in system
    // panels. There is no launcher-wide document or clipboard model.
    let edit = |id, source, key, mods| Item::new(id, label(source)).shortcut(Chord::new(mods, key)).enabled(typing).into();
    let edit = Menu::new(
        label("Edit"),
        vec![
            edit("launcher.menu.undo", "Undo", Key::Z, Mods::CMD),
            edit("launcher.menu.redo", "Redo", Key::Z, Mods { shift: true, ..Mods::CMD }),
            Node::Separator,
            edit("launcher.menu.cut", "Cut", Key::X, Mods::CMD),
            edit("launcher.menu.copy", "Copy", Key::C, Mods::CMD),
            edit("launcher.menu.paste", "Paste", Key::V, Mods::CMD),
            Node::Separator,
            edit("launcher.menu.selectAll", "Select All", Key::A, Mods::CMD),
        ],
    )
    .role(MenuRole::Edit);
    MenuBar::new(vec![app, edit])
}

fn layout(model: &MenuBar, lang: i18n::Lang) -> craft_menu::Layout {
    mac_layout(model, &LayoutOptions::new(APP_NAME).label(&|source| i18n::tr(lang, source).to_owned()))
}

pub(crate) struct Native {
    bar: NativeMenu,
    rx: Receiver<Action>,
}

impl Native {
    pub(crate) fn install(ctx: &egui::Context, waker: &Arc<Waker>) -> Option<Self> {
        let lang = i18n::current();
        let initial = layout(&model(lang, false, true), lang);
        let Some(mut bar) = mac::install_with(ctx, &initial.bar, mac::MacOptions::default().update_while_open(true)) else {
            log::warn!("couldn't install native application menus; keeping the existing window and tray controls");
            return None;
        };
        let (tx, rx) = channel();
        let waker = waker.clone();
        // Queue app actions directly from the menu callback: the window can be hidden or minimized
        // and have no visible UI pass. The shell drains the queue in logic and uses the same quit
        // request as the tray. Edit keys still go through the shared driver's egui input path.
        bar.on_command(Box::new(move |command| {
            let Some(action) = action(&command.id) else { return false };
            if action == Action::Quit {
                waker.quit_from_tray();
            }
            let _ = tx.send(action);
            waker.wake();
            true
        }));
        Some(Self { bar, rx })
    }

    pub(crate) fn poll(&mut self, ctx: &egui::Context) {
        self.bar.set_gate(Gate::default().text_editing(ctx.egui_wants_keyboard_input()));
        self.bar.poll(ctx);
    }

    pub(crate) fn actions(&mut self, ctx: &egui::Context, settings_allowed: bool) -> Vec<Action> {
        self.poll(ctx);
        // Built-in window actions and clipboard paste run through the shared driver. The app's
        // clicked commands were already consumed by its hook.
        let _ = self.bar.take_clicks(ctx);
        let lang = i18n::current();
        let typing = ctx.egui_wants_keyboard_input();
        let model = model(lang, typing, settings_allowed);
        let key = (lang.code(), typing, settings_allowed);
        let _ = self.bar.sync_with(&key, || layout(&model, lang));
        self.rx.try_iter().collect()
    }
}

pub(crate) fn show_about() {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        objc2_app_kit::NSApplication::sharedApplication(mtm).orderFrontStandardAboutPanel(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_menu_quit_is_not_the_shared_window_close_command() {
        let lang = i18n::Lang::EN;
        let bar = layout(&model(lang, false, true), lang).bar;
        let items = bar.items();
        let quit = items.iter().find(|item| item.role == Some(ItemRole::Quit)).expect("Quit item");
        assert_eq!(action(&quit.command.id), Some(Action::Quit));
        assert_eq!(quit.shortcut, Some(Chord::new(Mods::CMD, Key::Q)));
        assert!(items.iter().any(|item| action(&item.command.id) == Some(Action::Settings) && item.role == Some(ItemRole::Settings)));
        assert!(items.iter().any(|item| action(&item.command.id) == Some(Action::Check)));
        assert!(items.iter().any(|item| action(&item.command.id) == Some(Action::About)));
    }

    #[test]
    fn edit_menu_tracks_text_focus_and_does_not_route_to_launcher_actions() {
        for typing in [false, true] {
            let lang = i18n::Lang::EN;
            let bar = model(lang, typing, true);
            let edit = bar.menus.iter().find(|menu| menu.role == MenuRole::Edit).expect("Edit menu");
            let items: Vec<_> = edit
                .children
                .iter()
                .filter_map(|node| match node {
                    Node::Item(item) => Some(item),
                    _ => None,
                })
                .collect();
            assert_eq!(items.len(), 6);
            assert!(items.iter().all(|item| item.enabled == typing && item.shortcut.is_some() && action(&item.command.id).is_none()));
        }
    }
}
