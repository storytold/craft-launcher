//! Settings > Storage: the downloads cache, the room each installed app takes, where new apps
//! are installed, and the "Disk & folders" card beside them (Jeremy's design, 05/12).
//!
//! Invariants: every number comes from the host (`Host::storage`), which measures off the UI
//! thread; a number that is not known yet is not drawn, never guessed. The page shows nothing it
//! cannot do: there is no row for a feature the launcher does not have.

use artcraft_launcher_core::protocol::{Command, JobPhase};
use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::i18n::fmt;
use crate::settings_dialog::{context_card, note, section_heading, setting_row};
use crate::settings_general::{card_scroll, fill_height, folder, row_divider, rows_card};
use crate::theme::Tokens;
use crate::widgets::{self, Kind, human_bytes};

/// One app in "Space used by apps", and the fewest the list shows. The list is last on the page
/// and grows past that to the bottom of it.
const APP_ROW_H: f32 = 44.0;
const APP_ROWS_SHOWN: f32 = 6.0;
/// A row of "Storage locations".
const LOCATION_ROW_H: f32 = 60.0;
/// The room above the name in a "Storage locations" row at Comfortable, and between the name and
/// its folder.
const LOCATION_LEAD: f32 = 8.0;
const LOCATION_GAP: f32 = 5.0;

/// An installed app passed to the host for storage measurement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageApp {
    pub id: String,
    pub location: String,
    pub source: artcraft_launcher_core::InstallSource,
    pub installation: Option<String>,
}

/// The disk new apps are installed on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    /// The drive's letter on Windows (`C:`); `None` where disks have no short name.
    pub name: Option<String>,
    /// Bytes this account can still use, and the disk's size.
    pub free: u64,
    pub total: u64,
}

/// What the host knows about storage. Sizes are in bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Storage {
    /// The folder downloads are kept in, shortened for display, and what it holds.
    pub cache_folder: String,
    pub cache_bytes: u64,
    /// The person chose the downloads folder (so "Use default" applies).
    pub cache_custom: bool,
    /// The downloads are being moved to another folder right now.
    pub cache_moving: bool,
    /// Why the last move failed, reported once.
    pub cache_failure: Option<String>,
    pub disk: Option<Disk>,
    /// Each measured app's id and the room its installed copy takes.
    pub app_bytes: Vec<(String, u64)>,
    /// Each measured app's id and whether its installed copy can be moved.
    pub app_moves: Vec<(String, MoveSupport)>,
    /// The folder the Craft apps share AI models in, shortened for display. `None` until the
    /// person sets one up in an app: the row is not drawn for a folder that is not there.
    pub models_folder: Option<String>,
    /// The first measurement has not finished: `app_bytes` and `cache_bytes` are not known yet.
    pub measuring: bool,
}

/// Whether "Move" applies to an installed copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveSupport {
    /// The launcher unpacked this copy itself and can move its files.
    Yes,
    /// Installed for every account: moving it needs elevation, which the launcher does not do yet.
    AllUsers,
    /// Installed by the system's installer for this account: the launcher has that installer
    /// remove it and install it again in the new folder.
    PerUser,
    /// The system, a package manager or the person keeps this copy.
    No,
}

impl MoveSupport {
    /// Whether the row gets a Move button. A copy the launcher can't move shows only its size.
    fn movable(self) -> bool {
        matches!(self, Self::Yes | Self::PerUser)
    }

    /// What Move does when it is not a plain move of files, for the hover text of the button.
    fn hint(self) -> Option<&'static str> {
        (self == Self::PerUser).then(|| tl!("Windows removes this app, then installs it again in the folder you pick. That needs a connection."))
    }
}

/// A folder [`Host::open_storage_folder`] can show in the file manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageFolder {
    Apps,
    Cache,
    /// The folder agents work in, given by path.
    AgentWorkspace,
    /// The shared AI models folder. The host finds it itself.
    Models,
    /// The font store every Craft app shares. The host finds it itself.
    Fonts,
}

/// What the page handed the card beside it this frame: the host's answer and the install folder.
#[derive(Clone)]
struct Shown {
    storage: Storage,
    apps_folder: Option<String>,
}

fn shown_id() -> egui::Id {
    egui::Id::unique("settings-storage-shown")
}

/// A row of "Storage locations": a name, its folder on a plate of its own in the monospace face,
/// and its buttons at the right. `help` is the hover text of the folder; a row has no help line.
pub(crate) fn location_row(ui: &mut Ui, name: &str, path: &str, help: &str, buttons: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    let plate = crate::boxes::plate(&t).inner_margin(egui::Margin::symmetric(8, 3));
    let path_font = egui::FontId::monospace(crate::settings_dialog::scaled(ui, 12.0));
    // Compact takes its trim from the room above and below the text, half each.
    let lead = LOCATION_LEAD - crate::density::Density::get(ui.ctx()).row_trim / 2.0;
    // The row is its fixed height at least, and taller when the name and the plate need it (a
    // larger text size), so the plate never crosses the divider of the next row.
    // shortcut: the name is measured as one line; measure it wrapped if a name ever gets long.
    let name_height = ui.painter().layout_no_wrap(name.to_owned(), egui::TextStyle::Body.resolve(ui.style()), t.ink).size().y;
    let path_height = ui.painter().layout_no_wrap(path.to_owned(), path_font.clone(), t.ink).size().y;
    let text_height = lead + name_height + LOCATION_GAP + path_height + plate.total_margin().sum().y;
    let height = (text_height + 4.0).max(crate::settings_dialog::row_scaled(ui, LOCATION_ROW_H));
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    let mut line = ui.new_child(egui::UiBuilder::new().id_salt(name).max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
    buttons(&mut line);
    line.add_space(8.0);
    line.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = LOCATION_GAP;
        ui.add_space(lead);
        ui.strong(name);
        let shown = plate.show(ui, |ui| ui.add(egui::Label::new(RichText::new(path).font(path_font).color(t.ink)).truncate())).inner;
        if !help.is_empty() {
            shown.on_hover_text(help);
        }
    });
    row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
}

/// The Open button of a "Storage locations" row. Returns why the folder could not be opened.
pub(crate) fn open_button(ui: &mut Ui, name: &str, enabled: bool, open: impl FnOnce() -> Result<(), String>) -> Option<String> {
    let label = fmt(tl!("Open {name}"), &[("name", name)]);
    let button = ui.add_enabled_ui(enabled, |ui| widgets::labelled_button(ui, tl!("Open"), &label, Kind::Secondary, 76.0)).inner;
    if !button.clicked() {
        return None;
    }
    open().err().map(|e| fmt(tl!("Couldn't open the folder: {e}"), &[("e", &e)]))
}

/// The used part of a disk as a bar, named for a screen reader by `caption`.
fn disk_bar(ui: &mut Ui, used: f32, caption: &str) {
    let t = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, t.control);
    let mut fill = rect;
    fill.set_width(rect.width() * used.clamp(0.0, 1.0));
    ui.painter().rect_filled(fill, 0.0, t.accent);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, caption));
}

impl LauncherUi {
    /// A download is running, paused or waiting to be installed: its file is in the cache.
    pub(crate) fn downloads_in_use(&self) -> bool {
        self.entries.iter().any(|entry| entry.job.is_some() || entry.paused.is_some() || entry.ready || entry.interrupted)
    }

    pub(crate) fn settings_storage(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        if !self.caps.manage_apps {
            return;
        }
        let default_folder = self.suite_default_folder(host);
        let custom = self.settings.install_locations.root.clone();
        let apps_folder = custom.clone().or(default_folder);
        let installed: Vec<StorageApp> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let inst = entry.installed.as_ref()?;
                Some(StorageApp {
                    id: entry.app.id.to_owned(),
                    location: inst.location.clone(),
                    source: inst.source,
                    installation: inst.installation.clone(),
                })
            })
            .collect();
        let storage = host.storage(&installed, apps_folder.as_deref());
        ui.ctx().data_mut(|data| match &storage {
            Some(storage) => {
                data.insert_temp(shown_id(), Shown { storage: storage.clone(), apps_folder: apps_folder.clone() });
            }
            None => data.remove::<Shown>(shown_id()),
        });
        let mut failure =
            storage.as_ref().and_then(|storage| storage.cache_failure.as_ref()).map(|e| fmt(tl!("Couldn't move the downloads: {e}"), &[("e", e)]));
        let mut cleared = false;
        // Clearing or moving the cache under a download would cut that download.
        let cache_free = !self.downloads_in_use() && storage.as_ref().is_some_and(|storage| !storage.cache_moving);

        if let Some(storage) = &storage {
            rows_card(ui, |ui| {
                let size = if storage.measuring { tl!("Measuring…").to_owned() } else { human_bytes(storage.cache_bytes) };
                let helper = fmt(tl!("{size} of paused and unfinished downloads. They are removed after 30 days."), &[("size", &size)]);
                setting_row(ui, tl!("Downloads cache"), &helper, |ui, _| {
                    let clear = ui
                        .add_enabled_ui(cache_free && storage.cache_bytes > 0, |ui| widgets::button(ui, tl!("Clear cache"), Kind::Secondary, 124.0))
                        .inner;
                    if !cache_free {
                        clear.clone().on_disabled_hover_text(tl!("Finish or cancel downloads before clearing the cache"));
                    }
                    if clear.clicked() {
                        match host.clear_download_cache() {
                            Ok(()) => cleared = true,
                            Err(e) => failure = Some(fmt(tl!("Couldn't clear the cache: {e}"), &[("e", &e)])),
                        }
                    }
                });
            });
            // Only under the cache card: with nothing above it the page opens with a card, as every page does.
            section_heading(ui, tl!("Storage locations"), "");
        }
        rows_card(ui, |ui| {
            if self.custom_install_folders() {
                let path = apps_folder.clone().unwrap_or_else(|| tl!("System default").to_owned());
                let help = if self.platform.is_some_and(|p| p.os == artcraft_launcher_core::Os::Linux) {
                    tl!("On Linux, custom folders use AppImage format.")
                } else {
                    tl!("New installs use this folder. Updates stay in their current location.")
                };
                location_row(ui, tl!("Installed apps"), &path, help, |ui| {
                    if widgets::button(ui, tl!("Change"), Kind::Secondary, 96.0).clicked()
                        && let Some(picked) = host.pick_folder(apps_folder.as_deref())
                    {
                        self.settings.install_locations.root = Some(picked);
                    }
                    if custom.is_some() && widgets::button(ui, tl!("Use default"), Kind::Secondary, 110.0).clicked() {
                        self.settings.install_locations.root = None;
                    }
                    let opened = open_button(ui, tl!("Installed apps"), apps_folder.is_some(), || {
                        host.open_storage_folder(StorageFolder::Apps, apps_folder.as_deref())
                    });
                    failure = opened.or(failure.take());
                });
            } else {
                location_row(ui, tl!("Installed apps"), tl!("The system manages install locations here."), "", |_| {});
            }
            if let Some(storage) = &storage {
                // A move in progress is said where the folder is: the folder is about to change.
                let (path, help) = if storage.cache_moving {
                    (tl!("Moving downloads…"), "")
                } else {
                    (storage.cache_folder.as_str(), tl!("Change moves the downloads there, into a folder of the launcher's own."))
                };
                location_row(ui, tl!("Installer cache"), path, help, |ui| {
                    ui.add_enabled_ui(cache_free, |ui| {
                        // `None`: back to the default folder.
                        let mut target = None;
                        if widgets::button(ui, tl!("Change"), Kind::Secondary, 96.0).clicked()
                            && let Some(picked) = host.pick_folder(None)
                        {
                            target = Some(Some(picked));
                        }
                        if storage.cache_custom && widgets::button(ui, tl!("Use default"), Kind::Secondary, 110.0).clicked() {
                            target = Some(None);
                        }
                        if let Some(target) = target
                            && let Err(e) = host.move_download_cache(target.as_deref())
                        {
                            failure = Some(fmt(tl!("Couldn't move the downloads: {e}"), &[("e", &e)]));
                        }
                    });
                    let opened = open_button(ui, tl!("Installer cache"), true, || host.open_storage_folder(StorageFolder::Cache, None));
                    failure = opened.or(failure.take());
                });
                // Shown, not moved: craft-ai owns this folder and has no way to move it yet.
                if let Some(models) = &storage.models_folder {
                    location_row(
                        ui,
                        tl!("Shared AI models"),
                        models,
                        tl!("Model files the Craft apps share. Change the folder in an app's AI settings."),
                        |ui| {
                            let opened = open_button(ui, tl!("Shared AI models"), true, || host.open_storage_folder(StorageFolder::Models, None));
                            failure = opened.or(failure.take());
                        },
                    );
                }
            }
        });
        self.local_builds(ui, host);
        // How new apps are packaged, as before: only where this system offers a choice.
        match self.platform.map(|p| p.os) {
            Some(artcraft_launcher_core::Os::Windows) => self.windows_kinds(ui),
            Some(artcraft_launcher_core::Os::Linux) => self.linux_kinds(ui),
            _ => {}
        }
        // Last, so the list can take the rest of the page.
        if let Some(storage) = &storage {
            self.app_sizes(ui, storage, host);
        }

        if cleared {
            self.toast_from_ui(tl!("Downloads cache cleared"), false);
        }
        if let Some(message) = failure {
            self.toast_from_ui(message, true);
        }
    }

    /// The folder of the developer's own checkouts, in builds that open them.
    fn local_builds(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        if !host.local_checkouts() {
            return;
        }
        section_heading(ui, tl!("Local builds"), "");
        rows_card(ui, |ui| {
            let folder = self.settings.local_checkouts.clone();
            location_row(ui, tl!("Checkouts folder"), folder.as_deref().unwrap_or(tl!("Off")), "", |ui| {
                if widgets::button(ui, tl!("Change"), Kind::Secondary, 96.0).clicked()
                    && let Some(picked) = host.pick_folder(folder.as_deref())
                {
                    self.settings.local_checkouts = Some(picked);
                }
                if folder.is_some() && widgets::button(ui, tl!("Turn off"), Kind::Secondary, 96.0).clicked() {
                    self.settings.local_checkouts = None;
                }
            });
        });
        note(
            ui,
            tl!(
                "An app with a checkout here (a folder named like the app) opens its own build from target/release instead of the installed copy. Local builds aren't verified, and the launcher never updates or removes them."
            ),
        );
    }

    /// "Space used by apps": the total, then each measured app, largest first. A copy the
    /// launcher can move also gets a Move button. Move asks for a folder and hands the work to the backend ([`Command::Move`]).
    fn app_sizes(&mut self, ui: &mut Ui, storage: &Storage, host: &mut dyn Host) {
        let t = Tokens::get(ui.ctx());
        section_heading(ui, tl!("Space used by apps"), "");
        let mut sizes: Vec<(&'static artcraft_launcher_core::CraftApp, u64)> =
            storage.app_bytes.iter().filter_map(|(id, bytes)| Some((self.entry(id)?.app, *bytes))).collect();
        sizes.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.name.cmp(b.0.name)));
        let mut moves = Vec::new();
        rows_card(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), crate::settings_dialog::scaled(ui, 54.0)), egui::Sense::hover());
            let mut line = ui
                .new_child(egui::UiBuilder::new().id_salt("app-sizes-total").max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
            if storage.measuring {
                // Folders are being walked off this thread: the list below is empty until then.
                crate::widgets::busy_spinner(&mut line, Some(16.0), Some(t.muted));
                line.label(RichText::new(tl!("Measuring…")).color(t.muted));
            } else {
                let total = human_bytes(sizes.iter().map(|(_, bytes)| bytes).sum());
                line.label(widgets::heading(&fmt(tl!("{size} in total"), &[("size", &total)]), crate::settings_dialog::scaled(ui, 15.0), t.ink));
                line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let count = fmt(tl!("{count} installed"), &[("count", &sizes.len().to_string())]);
                    ui.label(RichText::new(count).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
                });
            }
            let height = fill_height(ui, APP_ROWS_SHOWN * crate::settings_dialog::row_scaled(ui, APP_ROW_H));
            card_scroll(ui, "app-sizes", height, |ui| {
                for (app, bytes) in &sizes {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), crate::settings_dialog::row_scaled(ui, APP_ROW_H)), egui::Sense::hover());
                    let mut line =
                        ui.new_child(egui::UiBuilder::new().id_salt(app.id).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    if let Some(image) = crate::icons::app_image(line.ctx(), app.id, true) {
                        line.add(image.fit_to_exact_size(vec2(24.0, 24.0)));
                    }
                    line.add_space(4.0);
                    line.label(app.name);
                    let job = self.entry(app.id).and_then(|entry| entry.job);
                    let support = storage.app_moves.iter().find(|(id, _)| id == app.id).map_or(MoveSupport::No, |(_, support)| *support);
                    line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(8.0);
                        if support.movable() {
                            ui.add_enabled_ui(job.is_none(), |ui| {
                                let name = fmt(tl!("Move {name}"), &[("name", app.name)]);
                                let button = widgets::labelled_button(ui, tl!("Move"), &name, Kind::Secondary, 76.0);
                                if job.is_some() {
                                    button.clone().on_disabled_hover_text(tl!("Wait until this app's current job has finished."));
                                } else if let Some(hint) = support.hint() {
                                    button.clone().on_hover_text(hint);
                                }
                                if button.clicked()
                                    && let Some(folder) = host.pick_folder(None)
                                {
                                    moves.push(Command::Move { app: app.id.to_owned(), folder });
                                }
                            });
                            ui.add_space(8.0);
                        }
                        let size = if job == Some(JobPhase::Moving) { tl!("Moving…").to_owned() } else { human_bytes(*bytes) };
                        ui.label(RichText::new(size).monospace().size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
                    });
                    row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
                }
            });
        });
        for command in moves {
            self.act_command(command);
        }
    }

    /// The card beside Storage: the disk's free room and the folders. `false` when the host
    /// reports no storage (the web build), so the default card shows instead.
    pub(crate) fn settings_storage_card(&mut self, ui: &mut Ui, host: &mut dyn Host) -> bool {
        let Some(Shown { storage, apps_folder }) = ui.ctx().data(|data| data.get_temp::<Shown>(shown_id())) else {
            return false;
        };
        let mut failure = None;
        context_card(ui, tl!("Disk & folders"), 0.0, |ui| {
            let t = Tokens::get(ui.ctx());
            if let Some(disk) = &storage.disk {
                let name = disk.name.as_ref().map_or_else(|| tl!("Disk").to_owned(), |name| fmt(tl!("Drive {name}"), &[("name", name)]));
                let free = fmt(tl!("{size} free"), &[("size", &human_bytes(disk.free))]);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&name).size(crate::settings_dialog::scaled(ui, 13.0)).color(t.ink));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.strong(&free));
                });
                let used = disk.total.saturating_sub(disk.free);
                let caption = fmt(tl!("{used} used of {total}"), &[("used", &human_bytes(used)), ("total", &human_bytes(disk.total))]);
                disk_bar(ui, if disk.total == 0 { 0.0 } else { used as f32 / disk.total as f32 }, &format!("{name}: {caption}"));
                ui.add_space(4.0);
                note(ui, &caption);
                ui.separator();
            }
            if let Some(apps) = &apps_folder {
                folder(ui, tl!("Installed apps"), apps);
                ui.add_space(6.0);
            }
            folder(ui, tl!("Installer cache"), &storage.cache_folder);
            if let Some(models) = &storage.models_folder {
                ui.add_space(6.0);
                folder(ui, tl!("Shared AI models"), models);
            }
            ui.separator();
            ui.horizontal(|ui| {
                let width = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).floor();
                let apps = ui.add_enabled_ui(apps_folder.is_some(), |ui| widgets::button(ui, tl!("Open apps"), Kind::Secondary, width)).inner;
                if apps.clicked()
                    && let Err(e) = host.open_storage_folder(StorageFolder::Apps, apps_folder.as_deref())
                {
                    failure = Some(e);
                }
                if widgets::button(ui, tl!("Open cache"), Kind::Secondary, width).clicked()
                    && let Err(e) = host.open_storage_folder(StorageFolder::Cache, None)
                {
                    failure = Some(e);
                }
            });
            if storage.models_folder.is_some()
                && widgets::button(ui, tl!("Open models"), Kind::Secondary, ui.available_width()).clicked()
                && let Err(e) = host.open_storage_folder(StorageFolder::Models, None)
            {
                failure = Some(e);
            }
        });
        if let Some(e) = failure {
            self.toast_from_ui(fmt(tl!("Couldn't open the folder: {e}"), &[("e", &e)]), true);
        }
        true
    }
}
