//! The window that builds or edits an imported icon pack: one tile per app, files dropped on a
//! tile or typed by path, then Import. The window only collects what the user chose; the backend
//! checks and stores the pictures (`Command::ImportIconPack`).
//!
//! Invariants: every colour comes from [`Tokens`]; nothing here sends a command, [`IconImport::show`]
//! hands the command back; a drop never reads file contents, only lists a dropped folder's names.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use artcraft_launcher_core::protocol::Command;
use artcraft_launcher_core::{CraftApp, IconStyle, SUITE, icons};
use egui::{Rect, RichText, Ui, vec2};

use crate::i18n::fmt;
use crate::sheet;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Kind};

/// The width a tile is drawn at, at least.
const TILE_W: f32 = 250.0;
const TILE_GAP: f32 = 10.0;
const LOGO: f32 = 40.0;

/// What the window asks its caller to do.
pub(crate) enum Act {
    None,
    /// Send this command and wait for `IconPacksChanged`.
    Send(Command),
    /// Close the window.
    Close,
}

/// The command the window sent and waits for the answer to.
#[derive(Debug, Default, PartialEq, Eq)]
enum Pending {
    #[default]
    None,
    /// An import, by request number.
    Import(u64),
    /// The removal of the chosen pack, by request number.
    Remove(u64),
}

/// What an answer meant for the window that was waiting for it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The pack was stored.
    Saved,
    /// The pack was deleted.
    Removed,
    /// The backend refused; the window shows why.
    Failed,
}

/// The window's state, kept while it is open.
#[derive(Default)]
pub(crate) struct IconImport {
    /// The imported pack being edited; `None` for a new one.
    pack: Option<String>,
    label: String,
    /// The typed or dropped path of each app's picture, by app id.
    files: BTreeMap<&'static str, String>,
    /// Where each tile was drawn last frame, for a drop's hit test.
    rects: Vec<(&'static CraftApp, Rect)>,
    /// Dropped names that matched no app.
    unmatched: Vec<String>,
    /// The apps the last drop filled, as a sentence.
    added: Option<String>,
    error: Option<String>,
    /// The command that is on its way: its answer decides what happens next.
    pending: Pending,
    /// The number of the last command sent. It survives [`IconImport::open`], so the answer to a
    /// command of a window that was closed is never taken for the answer of a later one.
    last_request: u64,
    /// Counts the windows opened, so each starts with its own scroll position.
    opening: u64,
    confirm_remove: bool,
    /// The question just opened: its safe answer takes focus.
    confirm_focus: bool,
    focus_first: bool,
}

impl IconImport {
    /// A fresh window for a new pack, focus on its first field.
    pub(crate) fn open(&mut self) {
        *self = Self { focus_first: true, last_request: self.last_request, opening: self.opening + 1, ..Self::default() };
    }

    /// Whether the window sent a command and waits for its answer.
    fn is_waiting(&self) -> bool {
        self.pending != Pending::None
    }

    /// The number for the next command the window sends.
    fn next_request(&mut self) -> u64 {
        self.last_request += 1;
        self.last_request
    }

    /// Takes the answer to `request` if it is the window's own: what it meant, or `None` for an
    /// answer to a command this window did not send (the start-up load has no request). A refusal
    /// stays in the window as its error message.
    pub(crate) fn on_pack_answer(&mut self, request: Option<u64>, result: &Result<Option<String>, String>) -> Option<Outcome> {
        let own = match (&self.pending, request) {
            (Pending::Import(sent) | Pending::Remove(sent), Some(answered)) => *sent == answered,
            _ => false,
        };
        if !own {
            return None;
        }
        Some(match (std::mem::take(&mut self.pending), result) {
            (_, Err(why)) => {
                self.error = Some(why.clone());
                Outcome::Failed
            }
            (Pending::Remove(_), Ok(_)) => Outcome::Removed,
            _ => Outcome::Saved,
        })
    }

    fn choose(&mut self, pack: Option<String>) {
        self.label = pack.as_deref().and_then(icons::label).map(Cow::into_owned).unwrap_or_default();
        self.pack = pack;
        self.files.clear();
        self.unmatched.clear();
        self.added = None;
        self.error = None;
        self.confirm_remove = false;
    }

    /// The tile under `pos`, as drawn last frame.
    fn tile_at(&self, pos: egui::Pos2) -> Option<&'static CraftApp> {
        self.rects.iter().find(|(_, rect)| rect.contains(pos)).map(|(app, _)| *app)
    }

    /// Puts what the user dropped onto the tiles.
    fn take_drop(&mut self, ctx: &egui::Context) {
        let (dropped, pos) = ctx.input(|i| (i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>(), i.pointer.latest_pos()));
        if dropped.is_empty() {
            return;
        }
        let target = pos.and_then(|p| self.tile_at(p));
        let (assigned, mut unmatched) = assign_dropped(&dropped, target, &list_dir);
        let mut apps: Vec<&str> = Vec::new();
        for (app, path) in assigned {
            match path.to_str() {
                Some(path) => {
                    self.files.insert(app.id, path.to_string());
                    apps.push(app.name);
                }
                None => unmatched.push(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            }
        }
        self.error = None;
        self.added = (!apps.is_empty()).then(|| fmt(tl!("Files added for: {apps}"), &[("apps", &apps.join(", "))]));
        self.unmatched = unmatched;
    }

    /// The Import click: the command, or why there is none.
    fn import_command(&mut self) -> Option<Command> {
        let label = match icons::check_label(&self.label) {
            Ok(label) => label,
            Err(problem) => return self.refuse(label_problem(problem).to_string()),
        };
        let files: Vec<(String, String)> = SUITE
            .iter()
            .filter_map(|app| self.files.get(app.id).map(|p| (app.id.to_string(), p.trim().to_string())))
            .filter(|(_, p)| !p.is_empty())
            .collect();
        if self.pack.is_none() && files.is_empty() {
            return self.refuse(tl!("Add at least one file.").to_string());
        }
        self.error = None;
        let request = self.next_request();
        self.pending = Pending::Import(request);
        Some(Command::ImportIconPack { request, pack: self.pack.clone(), label, files })
    }

    fn refuse(&mut self, why: String) -> Option<Command> {
        self.error = Some(why);
        None
    }

    /// Draws the window. Only the tiles' drop targets and the buttons change state or send.
    pub(crate) fn show(&mut self, ui: &mut Ui) -> Act {
        let ctx = ui.ctx().clone();
        let t = Tokens::get(&ctx);
        // A pack that is gone (removed elsewhere) leaves a new one to fill in.
        if self.pack.as_deref().is_some_and(|p| icons::pack(p).is_none()) {
            self.choose(None);
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let hover_tile = if hovering { ctx.input(|i| i.pointer.latest_pos()).and_then(|p| self.tile_at(p)) } else { None };
        self.take_drop(&ctx);

        let size = sheet::size(&ctx, vec2(900.0, 760.0));
        ui.set_width(size.x);
        ui.set_max_height(size.y);
        let hero_h =
            sheet::hero(ui, Some(crate::icons::artcraft_mark()), tl!("Import icon pack"), tl!("Your own pictures for the app icons"), |_| {});
        let footer_h = theme::CONTROL_H + 32.0 + 40.0;
        let body_h = (size.y - hero_h - footer_h - 2.0).max(0.0);
        let saved = sheet::accent_scroll(ui, &t, t.accent);
        let mut next_rects = Vec::with_capacity(SUITE.len());
        egui::ScrollArea::vertical().id_salt(("icon-import-body", self.opening)).max_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
            *ui.visuals_mut() = saved;
            egui::Frame::new().inner_margin(egui::Margin::same(theme::PAD as i8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.choice_fields(ui);
                ui.add_space(10.0);
                ui.add(egui::Label::new(RichText::new(tl!("Drop PNG files on an app, or type a file path in its field. Files named after an app, such as photocraft.png, go to that app, and so does a folder of them.")).size(12.0).color(t.muted)).wrap());
                ui.add_space(12.0);
                self.tiles(ui, hover_tile, &mut next_rects);
            });
        });
        self.rects = next_rects;

        let rule_y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), rule_y, t.hairline());
        let mut act = Act::None;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(theme::PAD as i8, 16)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // The window's own messages: a toast would cover its buttons and a click on one would
            // close the window. Each is a live region, so a screen reader hears it.
            for (text, colour) in self.messages(&t) {
                let line = ui.add(egui::Label::new(RichText::new(text).color(colour)).wrap());
                ui.ctx().accesskit_node_builder(line.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
            ui.add_space(6.0);
            act = self.footer(ui, &t);
        });
        act
    }

    /// The lines above the buttons: what is going on, why it failed, what the last drop did.
    fn messages(&self, t: &Tokens) -> Vec<(String, egui::Color32)> {
        let mut lines = Vec::new();
        if self.is_waiting() {
            lines.push((tl!("Saving the icon pack…").to_string(), t.muted));
            return lines;
        }
        if let Some(error) = &self.error {
            lines.push((crate::i18n::msg(error), t.bad));
        }
        if let Some(added) = &self.added {
            lines.push((added.clone(), t.muted));
        }
        if !self.unmatched.is_empty() {
            lines.push((fmt(tl!("Not matched to an app: {files}"), &[("files", &self.unmatched.join(", "))]), t.bad));
        }
        lines
    }

    /// The pack choice (when there are packs to edit) and the pack name.
    fn choice_fields(&mut self, ui: &mut Ui) {
        let imported = icons::imported_packs();
        let focus = std::mem::take(&mut self.focus_first);
        if !imported.is_empty() {
            let label = ui.label(tl!("Icon pack"));
            let mut choice = self.pack.clone();
            let selected = choice.as_deref().and_then(icons::label).map_or_else(|| tl!("New pack").to_string(), Cow::into_owned);
            let combo = egui::ComboBox::from_id_salt("icon-import-pack").selected_text(selected).width(ui.available_width()).show_ui(ui, |ui| {
                ui.selectable_value(&mut choice, None, tl!("New pack"));
                for pack in &imported {
                    ui.selectable_value(&mut choice, Some(pack.id.to_string()), pack.label.to_string());
                }
            });
            if focus {
                combo.response.request_focus();
            }
            combo.response.labelled_by(label.id);
            if choice != self.pack {
                self.choose(choice);
            }
            ui.add_space(8.0);
        }
        let label = ui.label(tl!("Pack name"));
        let waiting = self.is_waiting();
        let name = ui
            .add(egui::TextEdit::singleline(&mut self.label).id_salt("icon-import-name").desired_width(f32::INFINITY).interactive(!waiting))
            .labelled_by(label.id);
        if focus && imported.is_empty() {
            name.request_focus();
        }
    }

    fn tiles(&mut self, ui: &mut Ui, hover_tile: Option<&'static CraftApp>, rects: &mut Vec<(&'static CraftApp, Rect)>) {
        let columns = (((ui.available_width() + TILE_GAP) / (TILE_W + TILE_GAP)).floor() as usize).max(1);
        let width = ((ui.available_width() - TILE_GAP * (columns - 1) as f32) / columns as f32).floor().max(1.0);
        let mut focus_next: Option<egui::Id> = None;
        for (row, apps) in SUITE.chunks(columns).enumerate() {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = TILE_GAP;
                for (column, app) in apps.iter().enumerate() {
                    let hovered = hover_tile.is_some_and(|hover| hover.id == app.id);
                    let rect = self.tile(ui, app, width, hovered, &mut focus_next, SUITE.get(row * columns + column + 1));
                    rects.push((app, rect));
                }
            });
            ui.add_space(TILE_GAP);
        }
        if let Some(id) = focus_next {
            ui.memory_mut(|m| m.request_focus(id));
        }
    }

    /// One app: its logo, name, status and file field. Returns where it was drawn.
    fn tile(
        &mut self,
        ui: &mut Ui,
        app: &'static CraftApp,
        width: f32,
        hovered: bool,
        focus_next: &mut Option<egui::Id>,
        next: Option<&CraftApp>,
    ) -> Rect {
        let t = Tokens::get(ui.ctx());
        let stroke = if hovered { egui::Stroke::new(2.0, t.accent) } else { t.hairline() };
        let shown = egui::Frame::new().stroke(stroke).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            // The row of tiles runs left to right; one tile's contents run down.
            ui.vertical(|ui| {
                ui.set_width(width - 20.0);
                ui.horizontal(|ui| {
                    let style = match &self.pack {
                        Some(pack) if icons::artwork(app.id, pack).is_some() => IconStyle::Pack(pack.as_str().into()),
                        _ => IconStyle::Default,
                    };
                    if let Some(logo) = crate::icons::app(app.id, &style) {
                        // Decorative: the name beside it says which app this is.
                        ui.add(egui::Image::new(logo).fit_to_exact_size(vec2(LOGO, LOGO)));
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new(app.name).family(theme::semibold()).color(t.ink_strong));
                        let (text, colour) = self.status(app, hovered, &t);
                        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(colour)).wrap());
                    });
                });
                ui.add_space(6.0);
                let label = ui.label(RichText::new(fmt(tl!("{name} file"), &[("name", app.name)])).size(12.0).color(t.muted));
                let id = egui::Id::unique(("icon-import-file", app.id));
                let mut text = self.files.get(app.id).cloned().unwrap_or_default();
                let field = ui
                    .add(
                        egui::TextEdit::singleline(&mut text)
                            .id(id)
                            .hint_text(format!("{}.png", app.id))
                            .desired_width(f32::INFINITY)
                            .interactive(!self.is_waiting()),
                    )
                    .labelled_by(label.id);
                // Enter confirms the path (a path copied as text often comes in quotes) and moves on.
                if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    text = text.trim().trim_matches('"').trim().to_string();
                    *focus_next = Some(next.map_or(id, |n| egui::Id::unique(("icon-import-file", n.id))));
                }
                if text.trim().is_empty() {
                    self.files.remove(app.id);
                } else {
                    self.files.insert(app.id, text);
                }
            });
        });
        // Only what is on screen takes a drop: a tile scrolled out of view is not under the pointer.
        shown.response.rect.intersect(ui.clip_rect())
    }

    /// What this tile will do on Import, in words (colour is not the only signal).
    fn status(&self, app: &CraftApp, hovered: bool, t: &Tokens) -> (String, egui::Color32) {
        if hovered {
            return (fmt(tl!("Drop to use for {name}"), &[("name", app.name)]), t.accent_ink);
        }
        match self.files.get(app.id).map(|p| p.trim()).filter(|p| !p.is_empty()) {
            Some(path) if icons::is_png(path) => {
                let name = Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
                (fmt(tl!("Chosen: {file}"), &[("file", &name)]), t.good)
            }
            Some(_) => (tl!("Not a PNG file").to_string(), t.bad),
            None if self.pack.as_deref().is_some_and(|p| icons::has_artwork(app.id, p)) => {
                (tl!("Keeps the picture from this pack").to_string(), t.muted)
            }
            None => (tl!("Keeps the app's own icon").to_string(), t.muted),
        }
    }

    /// The question before a removal: Keep (focused first) or Remove, and Escape for Keep.
    fn confirm_remove_row(&mut self, ui: &mut Ui, t: &Tokens, pack: String) -> Act {
        let mut act = Act::None;
        let name = icons::label(&pack).map(Cow::into_owned).unwrap_or_default();
        ui.add(
            egui::Label::new(
                RichText::new(fmt(tl!("Remove {name}? Apps that use it go back to the default icon."), &[("name", &name)])).color(t.ink),
            )
            .wrap(),
        );
        ui.add_space(6.0);
        let waiting = self.is_waiting();
        ui.horizontal(|ui| {
            let keep = widgets::button(ui, tl!("Keep pack"), Kind::Secondary, 110.0);
            if std::mem::take(&mut self.confirm_focus) {
                keep.request_focus();
            }
            if keep.clicked() {
                self.confirm_remove = false;
            }
            let remove = ui.add_enabled_ui(!waiting, |ui| widgets::button(ui, tl!("Remove pack"), Kind::Danger, 110.0)).inner;
            if remove.clicked() {
                let request = self.next_request();
                self.pending = Pending::Remove(request);
                self.confirm_remove = false;
                act = Act::Send(Command::RemoveIconPack { request, pack });
            }
        });
        // Escape cancels the question, not the window.
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.confirm_remove = false;
        }
        act
    }

    fn footer(&mut self, ui: &mut Ui, t: &Tokens) -> Act {
        let mut act = Act::None;
        if self.confirm_remove
            && let Some(pack) = self.pack.clone()
        {
            return self.confirm_remove_row(ui, t, pack);
        }
        let waiting = self.is_waiting();
        ui.horizontal(|ui| {
            if self.pack.is_some() && widgets::button(ui, tl!("Remove pack"), Kind::Secondary, 110.0).clicked() {
                self.confirm_remove = true;
                self.confirm_focus = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let import = ui.add_enabled_ui(!waiting, |ui| widgets::button(ui, tl!("Import"), Kind::Primary, 110.0)).inner;
                if import.clicked()
                    && let Some(command) = self.import_command()
                {
                    act = Act::Send(command);
                }
                if widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).clicked() {
                    act = Act::Close;
                }
            });
        });
        act
    }
}

/// Why a pack name is not accepted, in the UI's language (`LabelError`'s own text is English).
fn label_problem(problem: icons::LabelError) -> &'static str {
    match problem {
        icons::LabelError::Empty => tl!("The pack needs a name."),
        icons::LabelError::TooLong => tl!("The pack name is longer than 60 characters."),
        icons::LabelError::Control => tl!("The pack name holds a control character."),
    }
}

/// The entries of a folder, or `None` when `dir` is not a folder (or the browser has no folders).
#[cfg(not(target_arch = "wasm32"))]
fn list_dir(dir: &Path) -> Option<Vec<PathBuf>> {
    /// A folder dropped here lists no more than this many entries.
    const MAX_LISTED: usize = 1000;
    Some(std::fs::read_dir(dir).ok()?.filter_map(|entry| entry.ok().map(|e| e.path())).take(MAX_LISTED).collect())
}

#[cfg(target_arch = "wasm32")]
fn list_dir(_dir: &Path) -> Option<Vec<PathBuf>> {
    None
}

/// Sorts dropped paths onto apps. With a `target` tile the first file goes to that app; every
/// other file, and every file when nothing was hit, goes to the app its name says
/// (`PhotoCraft.PNG`), and the names that say none come back as the second list. A folder
/// (`list_dir` knows its entries) adds its `<app>.png` files; its other `.png` files come back
/// as unmatched and its entries of other kinds (a README, `.DS_Store`) are ignored.
pub(crate) fn assign_dropped(
    paths: &[PathBuf],
    target: Option<&'static CraftApp>,
    list_dir: &dyn Fn(&Path) -> Option<Vec<PathBuf>>,
) -> (Vec<(&'static CraftApp, PathBuf)>, Vec<String>) {
    let mut assigned = Vec::new();
    let mut unmatched = Vec::new();
    let mut target = target;
    let name_of = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for path in paths {
        if let Some(entries) = list_dir(path) {
            for entry in entries {
                let name = name_of(&entry);
                if let Some(app) = icons::app_for_file_name(&name) {
                    assigned.push((app, entry));
                } else if icons::is_png(&name) {
                    unmatched.push(name);
                }
            }
        } else if let Some(app) = target.take() {
            assigned.push((app, path.clone()));
        } else if let Some(app) = icons::app_for_file_name(&name_of(path)) {
            assigned.push((app, path.clone()));
        } else {
            unmatched.push(name_of(path));
        }
    }
    (assigned, unmatched)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(put: &[(&'static CraftApp, PathBuf)]) -> Vec<(&'static str, PathBuf)> {
        put.iter().map(|(app, path)| (app.id, path.clone())).collect()
    }

    #[test]
    fn dropped_files_go_to_the_tile_or_by_name() {
        let no_dirs = |_: &Path| None;
        let (put, unmatched) = assign_dropped(&[PathBuf::from("C:/x/a.png")], CraftApp::by_id("vectorcraft"), &no_dirs);
        assert_eq!(ids(&put), vec![("vectorcraft", PathBuf::from("C:/x/a.png"))]);
        assert!(unmatched.is_empty());

        let (put, unmatched) = assign_dropped(&[PathBuf::from("C:/x/PhotoCraft.PNG"), PathBuf::from("C:/x/notes.png")], None, &no_dirs);
        assert_eq!(ids(&put), vec![("photocraft", PathBuf::from("C:/x/PhotoCraft.PNG"))]);
        assert_eq!(unmatched, vec!["notes.png".to_string()]);

        let folder = PathBuf::from("C:/x/set");
        let listing = |dir: &Path| (dir == Path::new("C:/x/set")).then(|| vec![dir.join("filmcraft.png"), dir.join("readme.txt")]);
        let (put, unmatched) = assign_dropped(std::slice::from_ref(&folder), None, &listing);
        assert_eq!(ids(&put), vec![("filmcraft", folder.join("filmcraft.png"))]);
        assert!(unmatched.is_empty(), "{unmatched:?}");

        let listing = |dir: &Path| {
            (dir == Path::new("C:/x/set")).then(|| vec![dir.join("filmcraft.png"), dir.join("Wide.PNG"), dir.join("README"), dir.join(".DS_Store")])
        };
        let (put, unmatched) = assign_dropped(std::slice::from_ref(&folder), None, &listing);
        assert_eq!(put.len(), 1);
        assert_eq!(unmatched, vec!["Wide.PNG".to_string()], "a PNG that fits no app is named, other files are ignored");
    }
}
