//! The window that makes an icon pack or edits one, and the prompt that confirms a delete.
//!
//! Every picture goes through the host (`create_icon_pack`, `set_pack_picture`, ...); this crate
//! reads no file. A picked or dropped path stays a `PathBuf` from the file dialog to the host.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use egui::{RichText, vec2};

use crate::app::{Host, LauncherUi};
use crate::i18n::fmt;
use crate::settings::IconPackInfo;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Kind};

/// The longest pack name. The host's own check stays the authority; this only enables Create.
const NAME_MAX: usize = 48;
const TILES_MAX_H: f32 = 300.0;

/// What the icon pack screens keep between frames. None of it is saved.
#[derive(Default)]
pub(crate) struct IconPackUi {
    pub(crate) window: Option<PackWindow>,
    /// The pack a Delete prompt asks about.
    pub(crate) confirm_delete: Option<String>,
    /// The host's last list. It stays on show while the next scan runs.
    listed: Option<Vec<IconPackInfo>>,
    /// The scan that runs now, on the host's side.
    scan: Option<std::sync::mpsc::Receiver<Vec<IconPackInfo>>>,
    /// The list is old: scan again, once the scan that runs now is done.
    stale: bool,
    /// Settings was open in the last frame.
    settings_was_open: bool,
    /// The New pack button, drawn by Settings each frame.
    pub(crate) new_button: Option<egui::Id>,
    /// Where the focus goes when the window or prompt closes: the button that opened it.
    pub(crate) return_focus: Option<egui::Id>,
}

impl IconPackUi {
    /// The packs of the last scan, or `None` before the first one is done. A change makes the list
    /// old, and a new scan starts; the old list shows until it is done.
    pub(crate) fn packs(&mut self, host: &dyn Host, ctx: &egui::Context) -> Option<&[IconPackInfo]> {
        self.poll(ctx);
        if self.scan.is_none() && (self.stale || self.listed.is_none()) {
            self.stale = false;
            self.scan = Some(host.scan_icon_packs());
            self.poll(ctx);
        }
        self.listed.as_deref()
    }

    fn poll(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;
        let Some(scan) = &self.scan else { return };
        match scan.try_recv() {
            Ok(list) => {
                self.listed = Some(list);
                self.scan = None;
            }
            // The scan could not run: no list is better than waiting for it for good.
            Err(TryRecvError::Disconnected) => {
                self.listed.get_or_insert_with(Vec::new);
                self.scan = None;
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
        }
    }

    /// Whether a window or prompt is up: Escape is theirs then, not the Settings page's.
    pub(crate) fn open(&self) -> bool {
        self.window.is_some() || self.confirm_delete.is_some()
    }

    /// Opens the window or the prompt from the button `opener`.
    pub(crate) fn opened_by(&mut self, opener: egui::Id) {
        self.return_focus = Some(opener);
    }

    /// Called as the page is drawn: once no window or prompt is up, the focus goes back to the
    /// button that opened it. The page is enabled again in this frame, so it can take the focus.
    pub(crate) fn give_focus_back(&mut self, ctx: &egui::Context) {
        // egui still holds the closed modal's layer for one frame and refuses focus beneath it.
        if !self.open()
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && let Some(id) = self.return_focus.take()
        {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    /// The list is old: it is scanned again, and stays on show until then.
    pub(crate) fn forget(&mut self) {
        self.stale = true;
    }

    /// Asks the host for the list again each time Settings opens: a pack may have been put in
    /// its folder by hand since.
    pub(crate) fn settings_shown(&mut self, open: bool) {
        if open && !self.settings_was_open {
            self.forget();
        }
        if !open && self.settings_was_open {
            // Settings left by another route: the window and prompt go, and no stale button gets the focus.
            self.window = None;
            self.confirm_delete = None;
            self.return_focus = None;
        }
        self.settings_was_open = open;
    }
}

pub(crate) struct PackWindow {
    /// The pack being edited; `None` while a new one is made.
    edit: Option<String>,
    name: String,
    /// New pack: the picture chosen for each app.
    pictures: BTreeMap<&'static str, PathBuf>,
    error: Option<String>,
    /// The name field takes focus when the window opens.
    focus_name: bool,
}

impl PackWindow {
    pub(crate) fn create() -> Self {
        Self { edit: None, name: String::new(), pictures: BTreeMap::new(), error: None, focus_name: true }
    }

    pub(crate) fn edit(pack: &str) -> Self {
        Self { edit: Some(pack.to_owned()), name: pack.to_owned(), ..Self::create() }
    }

    /// A mirror of the host's rule, to enable the button; the host decides.
    fn name_ok(&self) -> bool {
        !self.name.is_empty() && self.name.chars().count() <= NAME_MAX
    }
}

/// Shows `error` and puts the focus back on the name field.
fn fail(win: &mut PackWindow, error: String) {
    win.error = Some(error);
    win.focus_name = true;
}

/// What the window did this frame, for the code that owns the launcher.
#[derive(Default)]
struct Outcome {
    /// The host's list changed.
    listing: bool,
    /// A picture of an existing pack changed, so the icons shown may be different.
    pictures: bool,
    renamed: Option<(String, String)>,
    /// The name of a pack that was just made.
    created: Option<String>,
}

/// The app a dropped or picked file is for: `<app id>.png`, ignoring case.
fn app_named(apps: &[&'static artcraft_launcher_core::CraftApp], path: &Path) -> Option<&'static str> {
    let png = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
    let stem = path.file_stem().and_then(|stem| stem.to_str())?;
    apps.iter().map(|app| app.id).find(|id| png && id.eq_ignore_ascii_case(stem))
}

/// Sets (`Some`) or removes (`None`) the picture of `app`, in the form or, when editing, in the host.
fn apply(host: &mut dyn Host, win: &mut PackWindow, out: &mut Outcome, app: &'static str, picture: Option<PathBuf>) {
    let result = match (win.edit.clone(), picture) {
        (None, Some(path)) => {
            win.pictures.insert(app, path);
            Ok(())
        }
        (None, None) => {
            win.pictures.remove(app);
            Ok(())
        }
        (Some(pack), Some(path)) => host.set_pack_picture(&pack, app, &path),
        (Some(pack), None) => host.remove_pack_picture(&pack, app),
    };
    match result {
        Ok(()) => {
            if win.edit.is_some() {
                out.listing = true;
                out.pictures = true;
            }
        }
        // A refused Pick, Remove or drop keeps the focus where the user pressed it.
        Err(error) => win.error = Some(error),
    }
}

impl LauncherUi {
    /// Draws the pack window and the Delete prompt, whichever are open.
    pub(crate) fn icon_pack_windows(&mut self, ctx: &egui::Context, host: &mut dyn Host) {
        self.delete_pack_prompt(ctx, host);
        self.pack_window(ctx, host);
    }

    fn pack_window(&mut self, ctx: &egui::Context, host: &mut dyn Host) {
        let Some(mut win) = self.icon_packs_ui.window.take() else { return };
        let t = Tokens::get(ctx);
        let apps: Vec<_> = self.official_apps().collect();
        let covered = win
            .edit
            .as_ref()
            .and_then(|pack| self.icon_packs_ui.packs(host, ctx).unwrap_or_default().iter().find(|info| &info.name == pack))
            .map(|info| info.apps.clone())
            .unwrap_or_default();
        // A dropped folder fills the tiles it has pictures for; a dropped file fills its own.
        let mut dropped = Vec::new();
        for file in ctx.input(|input| input.raw.dropped_files.clone()) {
            let path = file.path().to_path_buf();
            let inside = host.scan_icon_folder(&path);
            if !inside.is_empty() {
                dropped.extend(inside);
            } else if let Some(app) = app_named(&apps, &path) {
                dropped.push((app, path));
            }
        }
        let mut out = Outcome::default();
        // Cleared once per batch: a later success must not hide an earlier failure.
        if !dropped.is_empty() {
            win.error = None;
        }
        for (app, path) in dropped {
            apply(host, &mut win, &mut out, app, Some(path));
        }
        let modal = crate::sheet::modal(egui::Id::unique("icon-pack-window")).frame(crate::sheet::frame(&t).inner_margin(theme::PAD as i8));
        let response = modal.show(ctx, |ui| {
            ui.set_width(520.0f32.min((ctx.content_rect().width() - 80.0).max(0.0)));
            let title = match &win.edit {
                Some(pack) => fmt(tl!("Edit pack · {name}"), &[("name", pack)]),
                None => tl!("New pack").to_owned(),
            };
            ui.label(widgets::heading(&title, theme::DIALOG_TITLE, t.ink_strong));
            ui.add_space(14.0);
            let label = ui.label(tl!("Name"));
            let field =
                ui.add(egui::TextEdit::singleline(&mut win.name).id_salt("icon-pack-name").desired_width(f32::INFINITY)).labelled_by(label.id);
            if std::mem::take(&mut win.focus_name) {
                field.request_focus();
            }
            ui.add_space(6.0);
            ui.label(RichText::new(tl!("Drop a folder, or PNG files named after the apps, here.")).color(t.muted));
            if let Some(error) = &win.error {
                ui.add_space(6.0);
                let label = ui.label(RichText::new(error).color(t.bad));
                // A polite live region: a screen reader says the refusal without moving the focus.
                ui.ctx().accesskit_node_builder(label.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
            ui.add_space(10.0);
            let mut picked: Vec<(&'static str, Option<PathBuf>)> = Vec::new();
            egui::ScrollArea::vertical().id_salt("icon-pack-tiles").max_height(TILES_MAX_H).show(ui, |ui| {
                for app in &apps {
                    ui.horizontal(|ui| {
                        if let Some(image) = crate::icons::app_image(ui.ctx(), app.id, true) {
                            ui.add(image.fit_to_exact_size(vec2(28.0, 28.0)));
                        }
                        let has = if win.edit.is_some() { covered.contains(&app.id) } else { win.pictures.contains_key(app.id) };
                        // Room for the buttons stays, however long the text is.
                        let gap = ui.spacing().item_spacing.x;
                        let buttons = widgets::button_width(ui, tl!("Remove"), 84.0) + widgets::button_width(ui, tl!("Pick"), 74.0) + gap * 2.0;
                        let text_w = (ui.available_width() - buttons).max(40.0);
                        ui.vertical(|ui| {
                            ui.set_max_width(text_w);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.strong(app.name);
                            let (state, full) = match win.pictures.get(app.id) {
                                // Display only: the `PathBuf` itself goes to the host unchanged.
                                Some(path) if win.edit.is_none() => (
                                    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned()),
                                    Some(path.display().to_string()),
                                ),
                                _ if has => (tl!("Has a picture").to_owned(), None),
                                _ => (tl!("No picture").to_owned(), None),
                            };
                            let label = ui.add(egui::Label::new(RichText::new(state).size(12.0).color(t.muted)).truncate());
                            if let Some(full) = full {
                                label.on_hover_text(full);
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // Named for the app, so the tiles are not the same button to a screen reader.
                            let remove = format!("{} · {}", tl!("Remove"), app.name);
                            if ui
                                .add_enabled_ui(has, |ui| widgets::labelled_button(ui, tl!("Remove"), &remove, Kind::Secondary, 84.0))
                                .inner
                                .clicked()
                            {
                                picked.push((app.id, None));
                            }
                            let pick = format!("{} · {}", tl!("Pick"), app.name);
                            if widgets::labelled_button(ui, tl!("Pick"), &pick, Kind::Secondary, 74.0).clicked()
                                && let Some(path) = host.pick_icon_file()
                            {
                                picked.push((app.id, Some(path)));
                            }
                        });
                    });
                }
            });
            ui.add_space(14.0);
            let mut close = false;
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(from) = win.edit.clone() {
                        let rename = win.name_ok() && win.name != from;
                        if ui.add_enabled_ui(rename, |ui| widgets::button(ui, tl!("Rename"), Kind::Primary, 100.0)).inner.clicked() {
                            match host.rename_icon_pack(&from, &win.name) {
                                Ok(()) => {
                                    win.error = None;
                                    win.edit = Some(win.name.clone());
                                    out.listing = true;
                                    out.pictures = true;
                                    out.renamed = Some((from, win.name.clone()));
                                }
                                Err(error) => fail(&mut win, error),
                            }
                        }
                        close = widgets::button(ui, tl!("Close"), Kind::Secondary, 90.0).clicked();
                    } else {
                        let create = win.name_ok() && !win.pictures.is_empty();
                        if ui.add_enabled_ui(create, |ui| widgets::button(ui, tl!("Create"), Kind::Primary, 100.0)).inner.clicked() {
                            let pictures: Vec<_> = win.pictures.iter().map(|(app, path)| (*app, path.clone())).collect();
                            match host.create_icon_pack(&win.name, &pictures) {
                                Ok(()) => {
                                    out.listing = true;
                                    out.created = Some(win.name.clone());
                                    close = true;
                                }
                                Err(error) => fail(&mut win, error),
                            }
                        }
                        close = widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).clicked() || close;
                    }
                });
            });
            if !picked.is_empty() {
                win.error = None;
            }
            for (app, picture) in picked {
                apply(host, &mut win, &mut out, app, picture);
            }
            close
        });
        let close = response.should_close() || response.inner;
        if let Some((from, to)) = &out.renamed {
            // The pick and the locks name packs, so they follow the rename.
            if self.settings.active_icon_pack.as_deref() == Some(from) {
                self.settings.active_icon_pack = Some(to.clone());
            }
            for pinned in self.settings.locked_icons.values_mut().filter(|pinned| pinned.as_deref() == Some(from)) {
                *pinned = Some(to.clone());
            }
        }
        if out.renamed.is_some() {
            // The opening Edit button is named for the old name and is gone.
            self.icon_packs_ui.return_focus = self.icon_packs_ui.new_button;
        }
        // A pack made again under the name of the picked pack or of a pin (it was removed by hand)
        // gives the apps new pictures. Any other new pack changes none.
        if let Some(name) = &out.created {
            let named = |pack: &Option<String>| pack.as_ref() == Some(name);
            out.pictures |= named(&self.settings.active_icon_pack) || self.settings.locked_icons.values().any(named);
        }
        if out.listing {
            self.icon_packs_ui.forget();
        }
        if out.pictures {
            self.after_pack_change(ctx, host, &[]);
        }
        if !close {
            self.icon_packs_ui.window = Some(win);
        }
    }

    /// Asks once before a pack is deleted.
    fn delete_pack_prompt(&mut self, ctx: &egui::Context, host: &mut dyn Host) {
        let Some(name) = self.icon_packs_ui.confirm_delete.clone() else { return };
        let t = Tokens::get(ctx);
        let modal = crate::sheet::modal(egui::Id::unique("icon-pack-delete")).frame(crate::sheet::frame(&t).inner_margin(theme::PAD as i8));
        let (mut delete, mut cancel) = (false, false);
        let response = modal.show(ctx, |ui| {
            ui.set_width(420.0f32.min((ctx.content_rect().width() - 80.0).max(0.0)));
            ui.label(widgets::heading(&fmt(tl!("Delete {name}?"), &[("name", &name)]), theme::DIALOG_TITLE, t.ink_strong));
            ui.add_space(14.0);
            ui.label(
                RichText::new(tl!("The pack and its pictures are deleted. Apps that show one of them go back to the default icon.")).color(t.muted),
            );
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    delete = widgets::button(ui, tl!("Delete"), Kind::Danger, 110.0).clicked();
                    cancel = widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).clicked();
                });
            });
        });
        if delete {
            match host.delete_icon_pack(&name) {
                Ok(()) => {
                    // The Delete button is gone with its pack.
                    self.icon_packs_ui.return_focus = self.icon_packs_ui.new_button;
                    self.icon_packs_ui.forget();
                    self.after_pack_change(ctx, host, &[&name]);
                }
                Err(error) => self.toast_from_ui(format!("{name}: {error}"), true),
            }
        }
        if delete || cancel || response.should_close() {
            self.icon_packs_ui.confirm_delete = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Settings left while a window is up drops the window and the saved button, so a later open
    /// gives no stale focus.
    #[test]
    fn leaving_settings_drops_the_window_and_its_return_focus() {
        let mut ui = IconPackUi::default();
        ui.settings_shown(true);
        ui.opened_by(egui::Id::unique("edit"));
        ui.window = Some(PackWindow::create());
        ui.confirm_delete = Some("Neon".into());
        ui.settings_shown(false);
        assert!(!ui.open() && ui.return_focus.is_none());
    }
}
