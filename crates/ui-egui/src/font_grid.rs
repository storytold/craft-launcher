//! The desktop font library. Installation uses the same verified font store as the list view.
use craft_font_store::preview::{Instance, PreviewKey, Previews, Subset};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, mpsc};

use craft_font_manager::Catalog;
use craft_font_manager::index::Index;
use craft_font_manager::store::Installer;
use egui::{FontFamily, RichText, Ui};
use serde::Deserialize;

use crate::settings::{FontSettings, ViewMode};
use crate::widgets::{self, Kind};

const CARD_HEIGHT: f32 = 156.0;
const CARD_GAP: f32 = 18.0;
const MIN_CARD_WIDTH: f32 = 340.0;
const FILTER_PANEL_WIDTH: f32 = 324.0;
const FILTER_PANEL_INSET: i8 = 18;
const FILTER_LABEL_SIZE: f32 = 11.0;
const FILTER_GAP: f32 = 8.0;
use crate::theme::Tokens;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFamily {
    pub family: String,
    #[serde(skip)]
    source_id: String,
    pub category: String,
    pub styles_count: usize,
    pub variable: bool,
    pub source: String,
    #[serde(default)]
    script: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub favourite: bool,
}

/// Records the family's "available to all apps" choice and copies it into the OS user font
/// folder when that is the choice, as an install from the Fonts panel does.
/// `files` is the family's folder in the store, which tells it from a family of the same name
/// installed from another source.
/// Returns `false` when the copy was refused, which leaves the family installed for the Craft apps only.
fn share(installer: &dyn Installer, family: &str, files: &[std::path::PathBuf]) -> Result<bool, String> {
    if !installer.available_to_all_supported() {
        return Ok(true);
    }
    let share = installer.shares(family, files);
    installer.set_available_to_all_choice(family, files, share).map_err(|e| e.to_string())?;
    if share && let craft_font_manager::store::MadeAvailable::Refused(_) = installer.make_available(family, files).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    Ok(true)
}

/// How an install from the grid ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Installed {
    /// Installed, and shared as the family's "available to all apps" choice asks.
    Done,
    /// Installed for the Craft apps only: the copy into the OS user font folder was refused.
    CopyRefused,
    /// The store no longer lists the family's folder after the install, so nothing was shared.
    Gone,
}

/// The folders among the store's installed `families` that hold the index family whose folder
/// in the store is `dir`. A folder of another source can end in the same path (`<source>/abel`
/// beside google/fonts' `abel`); the store root is the shallowest folder holding `dir`, so only
/// the matches at that depth are kept.
fn store_folder(families: Vec<(String, Vec<std::path::PathBuf>)>, dir: &str) -> Vec<std::path::PathBuf> {
    let matches: Vec<_> = families.into_iter().flat_map(|(_, folders)| folders).filter(|folder| folder.ends_with(dir)).collect();
    let depth = matches.iter().map(|folder| folder.components().count()).min();
    matches.into_iter().filter(|folder| Some(folder.components().count()) == depth).collect()
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Section {
    #[default]
    All,
    Installed,
    Favourites,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum FontOrder {
    #[default]
    Catalog,
    Name,
    Styles,
}

fn font_preview_bar(ui: &mut Ui, settings: &mut FontSettings) {
    let tokens = Tokens::get(ui.ctx());
    egui::Frame::new().fill(tokens.surface).stroke(tokens.hairline()).inner_margin(egui::Margin::symmetric(13, 0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            let preview_label = ui.label(RichText::new(tl!("Preview")).size(11.0).color(tokens.muted));
            ui.separator();
            let size_width = (ui.available_width() * 0.45).clamp(180.0, 244.0);
            let text_width = (ui.available_width() - size_width - 2.0 * ui.spacing().item_spacing.x - 1.0).max(44.0);
            ui.add(
                egui::TextEdit::singleline(&mut settings.sample)
                    .align(egui::Align2::LEFT_CENTER)
                    .frame(egui::Frame::NONE)
                    .desired_width(text_width)
                    .hint_text(tl!("Make every pixel yours")),
            )
            .labelled_by(preview_label.id);
            let (divider, _) = ui.allocate_exact_size(egui::vec2(1.0, 34.0), egui::Sense::hover());
            ui.painter().rect_filled(divider, 0.0, tokens.line);
            ui.add_space(4.0);
            preview_size_slider(ui, &mut settings.size, tokens);
        });
    });
}

fn preview_size_slider(ui: &mut Ui, size: &mut u16, tokens: Tokens) {
    const MIN: u16 = 14;
    const MAX: u16 = 64;
    const THUMB_ASPECT: f32 = 0.55;
    const VALUE_WIDTH: f32 = 40.0;
    let label = ui.label(RichText::new(tl!("Size")).size(11.0).color(tokens.muted));
    let rail_width = (ui.available_width() - VALUE_WIDTH - ui.spacing().item_spacing.x).max(60.0);
    // Keep the native slider's drag, keyboard and accessibility behavior. Draw its face below.
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = rail_width;
            ui.spacing_mut().interact_size.y = 18.0;
            let visuals = ui.visuals_mut();
            visuals.selection.bg_fill = egui::Color32::TRANSPARENT;
            let states = &mut visuals.widgets;
            for state in [&mut states.inactive, &mut states.hovered, &mut states.active, &mut states.open] {
                state.bg_fill = egui::Color32::TRANSPARENT;
                state.fg_stroke = egui::Stroke::NONE;
            }
            ui.add(
                egui::Slider::new(size, MIN..=MAX)
                    .step_by(1.0)
                    .show_value(false)
                    .trailing_fill(false)
                    .handle_shape(egui::style::HandleShape::Rect { aspect_ratio: THUMB_ASPECT }),
            )
            .labelled_by(label.id)
        })
        .inner;

    // The native slider insets each endpoint by half the handle width.
    let thumb_y = response.rect.height() / 2.5;
    let thumb_x = thumb_y * THUMB_ASPECT;
    let left = response.rect.left() + thumb_x;
    let right = response.rect.right() - thumb_x;
    let y = response.rect.center().y;
    let ratio = f32::from(size.saturating_sub(MIN)) / f32::from(MAX - MIN);
    let x = egui::lerp(left..=right, ratio.clamp(0.0, 1.0));
    let painter = ui.painter();
    let track = egui::Rect::from_min_max(egui::pos2(left, y - 1.0), egui::pos2(right, y + 1.0));
    painter.rect_filled(track, 0.0, tokens.line_strong);
    painter.rect_filled(track.with_max_x(x), 0.0, tokens.accent);
    let thumb = egui::Rect::from_center_size(egui::pos2(x, y), 2.0 * egui::vec2(thumb_x, thumb_y));
    painter.rect_filled(thumb, 0.0, if tokens.dark { tokens.ink } else { tokens.surface });
    if !tokens.dark {
        // The white thumb and preview bar share the same fill in light mode.
        painter.rect_stroke(thumb, 0.0, egui::Stroke::new(1.0, tokens.muted), egui::StrokeKind::Inside);
    }
    if response.has_focus() {
        painter.rect_stroke(response.rect.expand(1.0), 0.0, egui::Stroke::new(1.0, tokens.focus), egui::StrokeKind::Inside);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.add_sized(
        [VALUE_WIDTH, 18.0],
        egui::Label::new(
            RichText::new(crate::i18n::fmt(tl!("{size} pt"), &[("size", &size.to_string())])).monospace().size(11.0).color(tokens.muted),
        )
        .selectable(false),
    );
}

fn filter_rule(ui: &mut Ui, tokens: Tokens) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, tokens.table_divider);
}

fn font_sort_row(ui: &mut Ui, sort: &mut FontOrder) {
    let tokens = Tokens::get(ui.ctx());
    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 29.0), egui::Sense::hover());
    let choices = [(FontOrder::Catalog, tl!("Catalog order")), (FontOrder::Name, tl!("Name (A–Z)")), (FontOrder::Styles, tl!("Styles"))];
    let width = row.width() / choices.len() as f32;
    let painter = ui.painter();
    for (index, (order, label)) in choices.into_iter().enumerate() {
        let rect = egui::Rect::from_min_size(row.min + egui::vec2(index as f32 * width, 0.0), egui::vec2(width, row.height()));
        let response = ui.interact(rect, ui.scope_id().with(("font-sort", index)), egui::Sense::click());
        if response.clicked() {
            *sort = order;
            ui.ctx().request_repaint();
        }
        let selected = *sort == order;
        let (fill, ink) = if selected {
            (tokens.segment_selected, tokens.ink)
        } else if response.hovered() {
            (tokens.hover, tokens.ink)
        } else {
            (tokens.table_header, tokens.muted)
        };
        painter.rect_filled(rect, 0.0, fill);
        let mut layout =
            egui::text::LayoutJob::simple(label.to_owned(), egui::FontId::proportional(crate::theme::BUTTON_SIZE), ink, (width - 12.0).max(0.0));
        layout.wrap.max_rows = 1;
        layout.wrap.break_anywhere = true;
        let galley = painter.layout_job(layout);
        painter.galley(rect.center() - galley.size() / 2.0, galley, ink);
        if selected {
            painter.rect_filled(rect.with_min_y(rect.bottom() - 2.0).shrink2(egui::vec2(1.0, 0.0)), 0.0, tokens.accent);
        }
        if index > 0 {
            painter.vline(rect.left(), row.top()..=row.bottom(), tokens.hairline());
        }
        if response.has_focus() {
            painter.rect_stroke(rect.shrink(1.0), 0.0, egui::Stroke::new(1.0, tokens.focus), egui::StrokeKind::Inside);
        }
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
        response.on_hover_text(label).on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    painter.rect_stroke(row, 0.0, tokens.hairline(), egui::StrokeKind::Inside);
}

fn filter_choice(ui: &mut Ui, label: &str, any: &str, value: &mut String, choices: impl IntoIterator<Item = (String, String)>) {
    let t = Tokens::get(ui.ctx());
    let heading = ui.label(RichText::new(label).size(FILTER_LABEL_SIZE).color(t.muted));
    ui.add_space(4.0);
    let choices: Vec<_> = choices.into_iter().collect();
    let selected = choices.iter().find(|(key, _)| key == value).map_or(any, |(_, name)| name).to_owned();
    let popup_style = ui.style().as_ref().clone().into();
    let field_background = ui.painter().add(egui::Shape::Noop);
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size.y = 30.0;
            ui.spacing_mut().button_padding = egui::vec2(11.0, 5.0);
            let visuals = &mut ui.visuals_mut().widgets;
            for state in [&mut visuals.inactive, &mut visuals.hovered, &mut visuals.active, &mut visuals.open] {
                state.weak_bg_fill = egui::Color32::TRANSPARENT;
                state.bg_stroke = egui::Stroke::NONE;
                state.expansion = 0.0;
            }
            let color = if value.is_empty() { t.muted } else { t.ink };
            let combo = egui::ComboBox::from_id_salt(label)
                .selected_text(RichText::new(selected).size(12.0).color(color))
                .width(ui.available_width())
                .height(260.0)
                .truncate()
                .popup_style(popup_style)
                .icon(move |ui, rect, _, _| {
                    let center = rect.center();
                    ui.painter().add(egui::Shape::line(
                        vec![center + egui::vec2(-4.0, -2.0), center + egui::vec2(0.0, 2.0), center + egui::vec2(4.0, -2.0)],
                        egui::Stroke::new(1.4, t.muted),
                    ));
                });
            widgets::filter_dropdown(ui, combo, |ui| {
                let mut response = ui.selectable_value(value, String::new(), any);
                for (key, name) in choices {
                    response |= ui.selectable_value(value, key, name);
                }
                response
            })
            .response
            .labelled_by(heading.id)
        })
        .inner;
    let border = if response.has_focus() {
        t.focus
    } else if !value.is_empty() {
        t.accent
    } else {
        t.line
    };
    ui.painter().set(
        field_background,
        egui::epaint::RectShape::new(response.rect, 0.0, t.table_header, egui::Stroke::new(1.0, border), egui::StrokeKind::Inside),
    );
}

fn variable_switch(ui: &mut Ui, value: &mut bool) {
    let t = Tokens::get(ui.ctx());
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let label = tl!("Variable fonts only");
    let painter = ui.painter();
    painter.text(rect.left_top() + egui::vec2(0.0, 5.0), egui::Align2::LEFT_TOP, label, egui::FontId::proportional(13.0), t.ink);
    painter.text(
        rect.left_top() + egui::vec2(0.0, 23.0),
        egui::Align2::LEFT_TOP,
        tl!("Continuous weight and optical axes"),
        egui::FontId::proportional(11.0),
        t.muted,
    );
    // The shared square switch (INV-01, `toggle_*` tokens), right-aligned in the row.
    let track =
        egui::Rect::from_min_size(rect.right_center() - egui::vec2(crate::toggle::TRACK.x, crate::toggle::TRACK.y / 2.0), crate::toggle::TRACK);
    crate::toggle::paint_track(ui, &response, track, *value, &t);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *value, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand);
}

#[derive(Default)]
pub(crate) struct FontGrid {
    families: Vec<LibraryFamily>,
    index: Option<Arc<Index>>,
    initialized: bool,
    fixture: bool,
    pub(crate) specimens: HashMap<String, &'static [u8]>,
    category: String,
    installed_generation: Option<u64>,
    registered_bytes: usize,
    requested: BTreeSet<String>,
    previews: Option<Previews>,
    pending_previews: HashMap<PreviewKey, String>,
    preview_available: bool,
    check_preview_after: f64,
    section: Section,
    pub query: String,
    script: String,
    language: String,
    source: String,
    sort: FontOrder,
    variable_only: bool,
    pub full_library: bool,
    /// The family being installed, and the install's result.
    job: Option<(String, mpsc::Receiver<Result<Installed, String>>)>,
    message: Option<String>,
}

impl FontGrid {
    pub fn fixture(&mut self, families: Vec<LibraryFamily>) {
        self.families = families;
        self.initialized = true;
        self.fixture = true;
    }

    fn refresh(&mut self, catalog: &Arc<Catalog>, store: &Arc<dyn Installer>) {
        if self.fixture {
            return;
        }
        if !self.initialized {
            self.initialized = true;
            catalog.scan_in_background();
            match store.indexes() {
                Ok(index) => {
                    self.families = index
                        .families()
                        .iter()
                        .map(|f| LibraryFamily {
                            family: f.family.clone(),
                            source_id: f.source.clone(),
                            script: String::new(),
                            category: f.categories.first().map(|s| s.replace('_', " ").to_lowercase()).unwrap_or_default(),
                            styles_count: f.files.len(),
                            variable: f.files.iter().any(|file| !file.axes.is_empty()),
                            source: craft_font_manager::index::source_label(&index, f).0.to_owned(),
                            installed: false,
                            favourite: false,
                        })
                        .collect();
                    self.index = Some(Arc::new(index));
                }
                Err(error) => self.message = Some(error.to_string()),
            }
        }
        let generation = catalog.generation();
        if self.installed_generation == Some(generation) {
            return;
        }
        self.installed_generation = Some(generation);
        let installed = craft_font_manager::installed::group(&catalog.faces());
        let names: BTreeSet<_> = installed.iter().map(|f| f.name.as_str()).collect();
        let mut known = BTreeSet::new();
        self.families.retain(|f| self.index.as_ref().is_some_and(|index| index.family(&f.family).is_some()));
        for f in &mut self.families {
            f.installed = names.contains(f.family.as_str());
            known.insert(f.family.clone());
        }
        for f in installed {
            if known.insert(f.name.clone()) {
                self.families.push(LibraryFamily {
                    family: f.name,
                    source_id: String::new(),
                    script: String::new(),
                    source: tl!("Installed").to_owned(),
                    category: String::new(),
                    styles_count: f.faces.len(),
                    variable: false,
                    installed: true,
                    favourite: false,
                });
            }
        }
    }

    pub(crate) fn search(&mut self, catalog: &Arc<Catalog>, store: &Arc<dyn Installer>, query: &str) -> Vec<(String, String)> {
        self.refresh(catalog, store);
        let mut hits: Vec<_> = self
            .families
            .iter()
            .filter_map(|f| {
                let rank = crate::views::search_rank(&f.family, query)?;
                Some((std::cmp::Reverse(rank), f.family.clone(), f.category.clone()))
            })
            .collect();
        hits.sort_unstable();
        hits.truncate(3);
        hits.into_iter().map(|(_, family, category)| (family, category)).collect()
    }

    fn typeface(&mut self, ui: &Ui, catalog: &Arc<Catalog>, item: &LibraryFamily) -> FontFamily {
        let key = format!("library-preview/{}", item.family);
        let family = FontFamily::Name(key.clone().into());
        if ui.ctx().fonts(|fonts| fonts.definitions().families.contains_key(&family)) {
            return family;
        }
        if let Some(bytes) = self.specimens.get(&item.family).copied() {
            self.register(ui, &key, bytes.to_vec(), 0);
            return FontFamily::Proportional;
        }
        if self.registered_bytes >= 16 * 1024 * 1024 || self.requested.contains(&key) {
            return FontFamily::Proportional;
        }
        if item.installed {
            self.requested.insert(key.clone());
            let faces = catalog.load_family(&item.family);
            if let Some(face) = faces.first()
                && face.data.bytes.len() <= 4 * 1024 * 1024
            {
                self.register(ui, &key, face.data.bytes.to_vec(), face.data.index);
            }
        } else if self.preview_available
            && let Some(pool) = &self.previews
            && let Some(f) = self.index.as_ref().and_then(|i| i.family_from(&item.source_id, &item.family))
            && f.is_curated()
            && let Some(file) = f.files.iter().min_by_key(|file| file.weight.abs_diff(400))
            && let Some(preview) = PreviewKey::new(&file.sha256, Instance::List, Subset::Ascii)
        {
            self.requested.insert(key.clone());
            self.pending_previews.insert(preview.clone(), key);
            pool.request(preview, 0);
        }
        FontFamily::Proportional
    }

    fn register(&mut self, ui: &Ui, key: &str, bytes: Vec<u8>, index: u32) {
        use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
        if self.registered_bytes.saturating_add(bytes.len()) > 16 * 1024 * 1024 {
            return;
        }
        self.registered_bytes += bytes.len();
        let mut data = egui::FontData::from_owned(bytes);
        data.index = index;
        ui.ctx().add_font(FontInsert::new(
            key,
            data,
            vec![InsertFontFamily { family: FontFamily::Name(key.into()), priority: FontPriority::Highest }],
        ));
    }

    fn poll_previews(&mut self, ui: &Ui, store: &Arc<dyn Installer>) {
        if self.fixture {
            return;
        }
        let pool = self.previews.get_or_insert_with(|| {
            let ctx = ui.ctx().clone();
            Previews::new(Arc::clone(store) as Arc<dyn craft_font_store::PreviewStore>).on_ready(move || ctx.request_repaint())
        });
        let now = ui.input(|i| i.time);
        if now >= self.check_preview_after {
            self.preview_available = pool.available();
            self.check_preview_after = now + 3.0;
        }
        for result in pool.poll() {
            if let Some(name) = self.pending_previews.remove(&result.key)
                && let Ok(bytes) = result.font
            {
                self.register(ui, &name, bytes, 0);
            }
        }
    }

    fn start(&mut self, item: &LibraryFamily, store: &Arc<dyn Installer>, ctx: &egui::Context) {
        let Some(index) = self.index.clone() else {
            return;
        };
        if !store.downloads_allowed() {
            return;
        }
        let name = item.family.clone();
        let label = name.clone();
        let source = item.source_id.clone();
        let installer = Arc::clone(store);
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.message = None;
        match std::thread::Builder::new().name("font-library-install".into()).spawn(move || {
            let result = index.family_from(&source, &name).ok_or_else(|| name.clone()).and_then(|family| {
                installer.install(&index, family, &mut |_| {}).map_err(|e| e.to_string())?;
                // With no folder, the sharing calls would match any installed family of the same name.
                let folder = store_folder(installer.store_families(), family.dir());
                if folder.is_empty() {
                    return Ok(Installed::Gone);
                }
                share(installer.as_ref(), &name, &folder).map(|done| if done { Installed::Done } else { Installed::CopyRefused })
            });
            let _ = tx.send(result);
            ctx.request_repaint();
        }) {
            Ok(_) => self.job = Some((label, rx)),
            Err(error) => self.message = Some(error.to_string()),
        }
    }

    fn reset_filters(&mut self) {
        self.source.clear();
        self.script.clear();
        self.language.clear();
        self.category.clear();
        self.query.clear();
        self.variable_only = false;
        self.sort = FontOrder::Catalog;
    }

    fn filter_choices(&mut self, ui: &mut Ui) {
        let scripts: BTreeSet<_> = self
            .index
            .iter()
            .flat_map(|idx| idx.scripts())
            .map(|script| (script.id.clone(), script.name.clone()))
            .chain(self.families.iter().filter(|family| !family.script.is_empty()).map(|family| (family.script.clone(), family.script.clone())))
            .collect();
        filter_choice(ui, tl!("Script"), tl!("Any script"), &mut self.script, scripts);
        ui.add_space(10.0);
        let languages = self.index.iter().flat_map(|idx| idx.languages()).map(|lang| (lang.id.clone(), lang.name.clone()));
        filter_choice(ui, tl!("Language"), tl!("Any language"), &mut self.language, languages);
        ui.add_space(10.0);
        let sources: BTreeSet<_> = self.families.iter().map(|family| family.source.clone()).collect();
        filter_choice(ui, tl!("Source"), tl!("All sources"), &mut self.source, sources.into_iter().map(|s| (s.clone(), s)));
    }

    fn filter_panel(&mut self, ui: &mut Ui, settings: &FontSettings) {
        ui.set_width(FILTER_PANEL_WIDTH);
        ui.spacing_mut().item_spacing.y = 0.0;
        let t = Tokens::get(ui.ctx());
        egui::Frame::new().inner_margin(egui::Margin::symmetric(FILTER_PANEL_INSET, 11)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(21.0);
                ui.label(RichText::new(tl!("Filters")).size(14.0).strong().color(t.ink));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let reset =
                        ui.add(egui::Link::new(RichText::new(tl!("Reset")).size(12.0).color(t.accent_ink))).accessible_name(tl!("Reset filters"));
                    if reset.clicked() {
                        self.reset_filters();
                    }
                });
            });
        });
        filter_rule(ui, t);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(FILTER_PANEL_INSET, 14)).show(ui, |ui| {
            self.filter_choices(ui);
            ui.add_space(10.0);
            filter_rule(ui, t);
            ui.add_space(6.0);
            variable_switch(ui, &mut self.variable_only);
            ui.add_space(6.0);
            filter_rule(ui, t);
            ui.add_space(9.0);
            ui.label(RichText::new(tl!("Sort by")).size(FILTER_LABEL_SIZE).color(t.muted));
            ui.add_space(5.0);
            font_sort_row(ui, &mut self.sort);
        });
        filter_rule(ui, t);
        let needle = self.query.trim().to_lowercase();
        let matching = self.families.iter().filter(|family| self.matches(family, settings, &needle)).count();
        egui::Frame::new().inner_margin(egui::Margin::symmetric(FILTER_PANEL_INSET, 9)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let count = crate::i18n::tn(matching as u64, "{n} matching font", "{n} matching fonts");
                ui.label(RichText::new(count).size(FILTER_LABEL_SIZE).color(t.muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::sized_button(ui, tl!("Done"), tl!("Done"), Kind::Consent, egui::vec2(67.0, 28.0)).clicked() {
                        ui.close();
                    }
                });
            });
        });
    }

    fn locale_matches(&self, family: &LibraryFamily) -> bool {
        if self.script.is_empty() && self.language.is_empty() {
            return true;
        }
        let indexed = self.index.as_ref().and_then(|index| index.family_from(&family.source_id, &family.family).map(|record| (index, record)));
        (self.script.is_empty() || self.script == family.script || indexed.is_some_and(|(_, record)| record.scripts.contains(&self.script)))
            && (self.language.is_empty()
                || indexed.is_some_and(|(index, record)| record.languages(index).any(|language| language.id == self.language)))
    }

    fn matches(&self, item: &LibraryFamily, settings: &FontSettings, needle: &str) -> bool {
        (self.section != Section::Installed || item.installed)
            && (self.section != Section::Favourites || settings.favourites.contains(&item.family))
            && (self.category.is_empty() || item.category == self.category)
            && (self.source.is_empty() || self.source == item.source)
            && self.locale_matches(item)
            && (!self.variable_only || item.variable)
            && (needle.is_empty() || item.family.to_lowercase().contains(needle))
    }

    pub(crate) fn view_switch(&mut self, ui: &mut Ui) {
        let mut view = if self.full_library { ViewMode::Table } else { ViewMode::Grid };
        // Joined text cells, like the Details tabs. "Table" until the framed List layout lands (P4-5, #1803).
        let options = [
            (ViewMode::Grid, crate::widgets::Cell { label: tl!("Grid"), tip: tl!("Grid"), count: None }),
            (ViewMode::Table, crate::widgets::Cell { label: tl!("Table"), tip: tl!("Table"), count: None }),
        ];
        let size = egui::vec2(64.0, crate::theme::CONTROL_H);
        crate::widgets::cells_filled(ui, &mut view, &options, &[size, size]);
        self.full_library = view == ViewMode::Table;
    }

    pub fn show(&mut self, ui: &mut Ui, catalog: &Arc<Catalog>, store: &Arc<dyn Installer>, settings: &mut FontSettings) {
        self.refresh(catalog, store);
        self.poll_previews(ui, store);
        if let Some((_, rx)) = &self.job {
            match rx.try_recv() {
                Ok(result) => {
                    self.message = match result {
                        Ok(Installed::Done) => None,
                        Ok(Installed::CopyRefused) => {
                            Some(tl!("Installed for the Craft apps only: the copy into the system font folder was refused").to_owned())
                        }
                        Ok(Installed::Gone) => Some(tl!("The font is no longer installed, so it was not shared").to_owned()),
                        Err(error) => Some(error),
                    };
                    self.job = None;
                    catalog.scan_in_background();
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    self.message = Some(tl!("Connection lost").to_owned());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        ui.horizontal_wrapped(|ui| {
            let count = self.families.iter().filter(|f| f.installed).count();
            crate::widgets::cells(
                ui,
                &mut self.section,
                &[
                    (Section::All, crate::widgets::Cell { label: tl!("All fonts"), count: None, tip: tl!("All fonts") }),
                    (Section::Installed, crate::widgets::Cell { label: tl!("Installed"), count: Some((count, None)), tip: tl!("Installed") }),
                    (Section::Favourites, crate::widgets::Cell { label: tl!("Favourites"), count: None, tip: tl!("Favourites") }),
                ],
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.view_switch(ui);
                let t = Tokens::get(ui.ctx());
                let filters = widgets::button(ui, tl!("Filters"), Kind::Secondary, 90.0);
                let frame = egui::Frame::new().fill(t.sunken).stroke(egui::Stroke::new(1.0, t.line_strong)).corner_radius(2.0);
                widgets::filter_popover_with_frame(&filters, Some((frame, FILTER_GAP)), |ui| self.filter_panel(ui, settings));
                let filtered = self.variable_only || [&self.source, &self.script, &self.language].iter().any(|value| !value.is_empty());
                if filtered {
                    ui.painter().rect_stroke(filters.rect, 0.0, egui::Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
                }
                egui::ComboBox::from_id_salt("font-category")
                    .selected_text(if self.category.is_empty() { tl!("All categories") } else { &self.category })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.category, String::new(), tl!("All categories"));
                        let kinds: BTreeSet<_> = self.families.iter().map(|f| f.category.as_str()).filter(|s| !s.is_empty()).collect();
                        for category in kinds {
                            ui.selectable_value(&mut self.category, category.to_owned(), category);
                        }
                    })
                    .response
                    .accessible_name(tl!("All categories"));
                let count = crate::i18n::tn(self.families.len() as u64, "{n} font", "{n} fonts");
                ui.label(RichText::new(count).small().color(t.muted));
            });
        });
        ui.add_space(10.0);
        font_preview_bar(ui, settings);
        let t = Tokens::get(ui.ctx());
        if let Some(message) = &self.message {
            let response = ui.label(message);
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
        let needle = self.query.trim().to_lowercase();
        let mut shown: Vec<_> =
            self.families.iter().enumerate().filter(|(_, family)| self.matches(family, settings, &needle)).map(|(i, _)| i).collect();
        match self.sort {
            FontOrder::Catalog => {}
            FontOrder::Name => shown.sort_by_cached_key(|i| self.families[*i].family.to_lowercase()),
            FontOrder::Styles => shown.sort_by_key(|i| std::cmp::Reverse(self.families[*i].styles_count)),
        }
        let filtered = self.variable_only || [&self.source, &self.category, &self.script, &self.language, &self.query].iter().any(|s| !s.is_empty());
        if filtered {
            ui.horizontal_wrapped(|ui| {
                for value in [&mut self.category, &mut self.script, &mut self.language, &mut self.source, &mut self.query] {
                    if !value.is_empty() && ui.button(format!("{value} ×")).clicked() {
                        value.clear();
                    }
                }
                if self.variable_only && ui.button(format!("{} ×", tl!("Variable fonts"))).clicked() {
                    self.variable_only = false;
                }
                if ui.link(tl!("Reset filters")).clicked() {
                    self.reset_filters();
                }
                ui.small(format!("{} / {}", shown.len(), self.families.len()));
            });
        }
        if shown.is_empty() {
            ui.label(tl!("No fonts found"));
            return;
        }
        let columns = ((ui.available_width() + CARD_GAP) / (MIN_CARD_WIDTH + CARD_GAP)).floor().clamp(1.0, 6.0) as usize;
        let width = (ui.available_width() - (columns - 1) as f32 * CARD_GAP) / columns as f32;
        let sample = if settings.sample.is_empty() { tl!("Make every pixel yours") } else { &settings.sample };
        ui.add_space(18.0);
        ui.spacing_mut().item_spacing.y = CARD_GAP;
        egui::ScrollArea::vertical().id_salt("font-library").show_rows(ui, CARD_HEIGHT, shown.len().div_ceil(columns), |ui, range| {
            for row in range {
                let Some(items) = shown.get(row * columns..((row + 1) * columns).min(shown.len())) else {
                    continue;
                };
                let (area, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), CARD_HEIGHT), egui::Sense::hover());
                for (column, i) in items.iter().enumerate() {
                    let Some(item) = self.families.get(*i).cloned() else {
                        continue;
                    };
                    let family = self.typeface(ui, catalog, &item);
                    let rect =
                        egui::Rect::from_min_size(area.min + egui::vec2((width + CARD_GAP) * column as f32, 0.0), egui::vec2(width, CARD_HEIGHT));
                    ui.painter().rect(rect, egui::CornerRadius::ZERO, t.surface, t.hairline(), egui::StrokeKind::Inside);
                    let mut card =
                        ui.new_child(egui::UiBuilder::new().id_salt(("font-preview", &item.family, &item.source)).max_rect(rect.shrink(20.0)));
                    let preview = egui::Rect::from_min_max(rect.min + egui::vec2(18.0, 18.0), rect.right_top() + egui::vec2(-54.0, 90.0));
                    let mut specimen =
                        egui::text::LayoutJob::simple(sample.to_owned(), egui::FontId::new(settings.size as f32, family), t.ink, preview.width());
                    specimen.wrap.max_rows = 2;
                    card.scope_builder(egui::UiBuilder::new().max_rect(preview), |ui| {
                        ui.set_clip_rect(ui.clip_rect().intersect(preview));
                        ui.add(egui::Label::new(specimen).wrap()).on_hover_text(sample);
                    });
                    let active = settings.favourites.contains(&item.family);
                    if let Some(star) = crate::icons::glyph("star") {
                        let button = egui::Button::image(egui::Image::new(star).fit_to_exact_size(egui::Vec2::splat(18.0)).tint(if active {
                            t.accent_ink
                        } else {
                            t.muted
                        }))
                        .selected(active);
                        let response = card
                            .put(egui::Rect::from_min_size(rect.right_top() + egui::vec2(-45.0, 11.0), egui::Vec2::splat(32.0)), button)
                            .accessible_name(format!("{} · {}", tl!("Favourites"), item.family));
                        if response.clicked() {
                            if active {
                                settings.favourites.remove(&item.family);
                            } else {
                                settings.favourites.insert(item.family.clone());
                            }
                        }
                    }
                    let inner = rect.shrink(20.0);
                    card.painter().rect_filled(
                        egui::Rect::from_min_size(inner.left_top() + egui::vec2(0.0, 72.0), egui::vec2(inner.width(), 1.0)),
                        0.0,
                        t.table_divider,
                    );
                    let metadata = egui::Rect::from_min_max(rect.left_top() + egui::vec2(18.0, 104.0), rect.right_bottom() - egui::vec2(116.0, 10.0));
                    card.scope_builder(egui::UiBuilder::new().max_rect(metadata), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(egui::Label::new(RichText::new(&item.family).strong()).truncate());
                        let styles = crate::i18n::fmt(tl!("{count} styles"), &[("count", &item.styles_count.to_string())]);
                        let mut details = Vec::with_capacity(4);
                        if !item.category.is_empty() {
                            details.push(item.category.as_str());
                        }
                        details.push(&styles);
                        if item.variable {
                            details.push(tl!("Variable"));
                        }
                        details.push(&item.source);
                        let info = details.join(" · ");
                        ui.add(egui::Label::new(RichText::new(&info).small().color(t.muted)).truncate()).on_hover_text(info);
                    });
                    let action = egui::Rect::from_min_size(rect.right_bottom() - egui::vec2(110.0, 46.0), egui::vec2(92.0, 32.0));
                    card.scope_builder(egui::UiBuilder::new().max_rect(action).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
                        if item.installed {
                            ui.small(tl!("Installed"));
                        } else if self.job.as_ref().is_some_and(|(name, _)| name == &item.family) {
                            ui.spinner();
                        } else if ui
                            .add_enabled(
                                self.job.is_none() && self.index.is_some() && store.downloads_allowed(),
                                egui::Button::new(tl!("Install")).min_size(action.size()),
                            )
                            .clicked()
                        {
                            self.start(&item, store, ui.ctx());
                        }
                    });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_font_manager::store::{Call, FakeStore};

    /// Installs Abel from the grid into a fake store in a folder named for `name`, after `prepare`
    /// sets the store up, and returns the store and the job's result.
    /// The fake writes a family to a folder named for the family (`Abel`), while the store writes it
    /// to the family's index folder (`abel`). With `in_store_folder`, that folder is made while the
    /// install is running, so the store lists it only once the install has started; without it, the
    /// store holds no folder for the family.
    fn install_abel(name: &str, in_store_folder: bool, prepare: impl FnOnce(&FakeStore)) -> (Arc<FakeStore>, Result<Installed, String>) {
        let dir = std::env::temp_dir().join(format!("font-grid-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let index = craft_font_manager::index::bundled().unwrap();
        let abel = index.family("Abel").unwrap().clone();
        let files = abel.files.iter().map(|f| (f.path.clone(), epaint_default_fonts::UBUNTU_LIGHT.to_vec())).collect();
        let fake = Arc::new(FakeStore::new(&dir, files));
        fake.allow_downloads(true).unwrap();
        prepare(&fake);
        let store: Arc<dyn Installer> = fake.clone();
        let mut grid = FontGrid { index: Some(Arc::new(index)), ..FontGrid::default() };
        let item = LibraryFamily {
            family: abel.family.clone(),
            source_id: abel.source.clone(),
            script: String::new(),
            category: String::new(),
            styles_count: abel.files.len(),
            variable: false,
            source: String::new(),
            installed: false,
            favourite: false,
        };
        if in_store_folder {
            fake.hold();
        }
        grid.start(&item, &store, &egui::Context::default());
        if in_store_folder {
            // The held download waits inside the install, so the folder appears after the install began.
            while !fake.calls().iter().any(|call| matches!(call, Call::Install(_))) {
                std::thread::yield_now();
            }
            std::fs::create_dir_all(dir.join(abel.dir())).unwrap();
            fake.release();
        }
        let (_, rx) = grid.job.take().unwrap();
        let result = rx.recv().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        (fake, result)
    }

    #[test]
    fn an_install_from_the_grid_makes_the_family_available_to_all_apps() {
        let (fake, result) = install_abel("share", true, |_| {});
        assert_eq!(result, Ok(Installed::Done));
        assert!(fake.is_available_to_all("Abel", &[]), "the grid's install skipped the copy into the OS font folder");
    }

    #[test]
    fn an_install_whose_folder_is_gone_shares_nothing() {
        let (fake, result) = install_abel("gone", false, |_| {});
        assert_eq!(result, Ok(Installed::Gone), "sharing ran without the installed source's folder");
        assert_eq!(fake.available_to_all_choice("Abel", &[]), None, "the sharing choice was recorded for a family of the same name");
        assert!(!fake.is_available_to_all("Abel", &[]), "a family of the same name was copied into the OS font folder");
    }

    #[test]
    fn a_refused_copy_from_the_grid_is_reported() {
        let (fake, result) = install_abel("refused", true, |fake| {
            let conflict = craft_font_manager::store::Conflict { postscript: Some("Abel-Regular".into()), path: "/fonts/Abel-Regular.ttf".into() };
            fake.refuse_next(vec![conflict]);
        });
        assert_eq!(result, Ok(Installed::CopyRefused), "the refused copy was not reported");
        assert!(!fake.is_available_to_all("Abel", &[]));
    }

    #[test]
    fn a_new_install_clears_the_last_notice() {
        let dir = std::env::temp_dir().join(format!("font-grid-notice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let index = craft_font_manager::index::bundled().unwrap();
        let abel = index.family("Abel").unwrap().clone();
        let files = abel.files.iter().map(|f| (f.path.clone(), epaint_default_fonts::UBUNTU_LIGHT.to_vec())).collect();
        let fake = Arc::new(FakeStore::new(&dir, files));
        fake.allow_downloads(true).unwrap();
        fake.hold();
        let store: Arc<dyn Installer> = fake.clone();
        let refused = tl!("Installed for the Craft apps only: the copy into the system font folder was refused").to_owned();
        let mut grid = FontGrid { index: Some(Arc::new(index)), message: Some(refused), ..FontGrid::default() };
        let item = LibraryFamily {
            family: abel.family.clone(),
            source_id: abel.source.clone(),
            script: String::new(),
            category: String::new(),
            styles_count: abel.files.len(),
            variable: false,
            source: String::new(),
            installed: false,
            favourite: false,
        };
        grid.start(&item, &store, &egui::Context::default());
        let message = grid.message.clone();
        fake.release();
        if let Some((_, rx)) = grid.job.take() {
            let _ = rx.recv();
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(message, None, "the earlier notice stayed while the next install ran");
    }

    #[test]
    fn sharing_targets_the_folder_of_the_installed_source() {
        let root = std::path::PathBuf::from("store");
        let families = vec![
            ("Abel".to_owned(), vec![root.join("first").join("abel")]),
            ("Abel".to_owned(), vec![root.join("second").join("abel")]),
            ("Abril".to_owned(), vec![root.join("abril")]),
        ];
        assert_eq!(store_folder(families.clone(), "second/abel"), vec![root.join("second").join("abel")]);
        assert_eq!(store_folder(families, "first/abel"), vec![root.join("first").join("abel")]);
        let families = vec![("Abel".to_owned(), vec![root.join("custom").join("abel")]), ("Abel".to_owned(), vec![root.join("abel")])];
        assert_eq!(store_folder(families, "abel"), vec![root.join("abel")], "a folder of another source ending in the same path was shared");
    }
}
