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

mod controls;
use controls::font_preview_bar;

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
    /// The download consent as the Fonts tab last read it (it rereads every few seconds). The
    /// Install buttons ask this, not the store, whose answer is a file read; a click asks the store.
    pub(crate) downloads_allowed: bool,
    /// A click found the store refusing downloads while `downloads_allowed` still said yes
    /// (another Craft app turned them off since the last read). The Fonts tab takes this and
    /// reads the consent again at once, so the buttons and the note follow on the next frame.
    pub(crate) consent_refused: bool,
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

/// The grid keeps its own sentence, but the table's explicit alphabet and numeral presets
/// apply here too whenever the user has not supplied a custom sample.
fn preset_sample(preset: &str) -> &'static str {
    match preset {
        "alphabet" => "ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz",
        "numerals" => "0123456789 & ? ! @ # % ( ) [ ] { } $ € £ ¥",
        _ => tl!("Make every pixel yours"),
    }
}

impl FontGrid {
    pub fn fixture(&mut self, families: Vec<LibraryFamily>) {
        self.families = families;
        self.initialized = true;
        self.fixture = true;
    }

    /// Reads the font indexes again on the next frame the page shows: the user's sources changed.
    pub(crate) fn reload_index(&mut self) {
        if !self.fixture {
            self.initialized = false;
            self.installed_generation = None;
        }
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
            self.consent_refused = true;
            ctx.request_repaint();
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
        crate::perf::span("fonts.refresh", || self.refresh(catalog, store));
        crate::perf::span("fonts.poll_previews", || self.poll_previews(ui, store));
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
                let filtered = self.variable_only || [&self.source, &self.script, &self.language, &self.query].iter().any(|value| !value.is_empty());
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
        let sample = if settings.sample.trim().is_empty() { preset_sample(&settings.preset) } else { &settings.sample };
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
                                self.job.is_none() && self.index.is_some() && self.downloads_allowed,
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
mod tests;
