//! The desktop font library. Installation uses the same verified font store as the list view.
use craft_font_store::preview::{Instance, PreviewKey, Previews, Subset};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, mpsc};

use craft_font_manager::Catalog;
use craft_font_manager::index::Index;
use craft_font_manager::store::Installer;
use egui::{FontFamily, RichText, Ui};
use serde::Deserialize;

use crate::settings::FontSettings;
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

/// The notice an install from the grid leaves, in English; the grid translates it when it draws it.
fn notice(result: Result<Installed, String>) -> Option<String> {
    match result {
        Ok(Installed::Done) => None,
        Ok(Installed::CopyRefused) => Some("Installed for the Craft apps only: the copy into the system font folder was refused".to_owned()),
        Ok(Installed::Gone) => Some("The font is no longer installed, so it was not shared".to_owned()),
        Err(error) => Some(error),
    }
}

/// Draws a notice from [`notice`] in the language the UI is drawn in.
fn show_notice(ui: &mut Ui, message: &str) {
    let response = ui.label(crate::i18n::t(message));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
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

fn filter_choice(ui: &mut Ui, label: &str, any: &str, value: &mut String, choices: impl IntoIterator<Item = (String, String)>) {
    ui.horizontal(|ui| {
        let heading = ui.label(label);
        let choices: Vec<_> = choices.into_iter().collect();
        let selected = choices.iter().find(|(key, _)| key == value).map_or(any, |(_, name)| name);
        crate::widgets::filter_dropdown(ui, egui::ComboBox::from_id_salt(label).selected_text(selected), |ui| {
            let mut response = ui.selectable_value(value, String::new(), any);
            for (key, name) in choices {
                response |= ui.selectable_value(value, key, name);
            }
            response
        })
        .response
        .labelled_by(heading.id);
    });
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

    fn filter_panel(&mut self, ui: &mut Ui) {
        ui.set_min_width(270.0);
        ui.horizontal(|ui| {
            ui.strong(tl!("Filters"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tl!("Reset filters")).clicked() {
                    self.reset_filters();
                }
            });
        });
        ui.add(egui::TextEdit::singleline(&mut self.query).hint_text(tl!("Search fonts"))).accessible_name(tl!("Search fonts"));
        let scripts: BTreeSet<_> = self
            .index
            .iter()
            .flat_map(|idx| idx.scripts())
            .map(|script| (script.id.clone(), script.name.clone()))
            .chain(self.families.iter().filter(|family| !family.script.is_empty()).map(|family| (family.script.clone(), family.script.clone())))
            .collect();
        filter_choice(ui, tl!("Script"), tl!("Any script"), &mut self.script, scripts);
        let languages = self.index.iter().flat_map(|idx| idx.languages()).map(|lang| (lang.id.clone(), lang.name.clone()));
        filter_choice(ui, tl!("Language"), tl!("Any language"), &mut self.language, languages);
        let sources: BTreeSet<_> = self.families.iter().map(|family| family.source.clone()).collect();
        filter_choice(ui, tl!("Source"), tl!("All sources"), &mut self.source, sources.into_iter().map(|s| (s.clone(), s)));
        ui.checkbox(&mut self.variable_only, tl!("Variable fonts"));
        ui.horizontal_wrapped(|ui| {
            ui.label(tl!("Sort"));
            for (order, label) in
                [(FontOrder::Catalog, tl!("Catalog order")), (FontOrder::Name, tl!("Name (A–Z)")), (FontOrder::Styles, tl!("Styles"))]
            {
                ui.selectable_value(&mut self.sort, order, label);
            }
        });
        if ui.button(tl!("Done")).clicked() {
            ui.close();
        }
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

    pub fn show(&mut self, ui: &mut Ui, catalog: &Arc<Catalog>, store: &Arc<dyn Installer>, settings: &mut FontSettings) {
        self.refresh(catalog, store);
        self.poll_previews(ui, store);
        if let Some((_, rx)) = &self.job {
            match rx.try_recv() {
                Ok(result) => {
                    self.message = notice(result);
                    self.job = None;
                    catalog.scan_in_background();
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    self.message = Some("Connection lost".to_owned());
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
                if ui.button(tl!("Table")).clicked() {
                    self.full_library = true;
                }
                let filters = crate::widgets::button(ui, tl!("Filters"), crate::widgets::Kind::Secondary, 82.0);
                crate::widgets::filter_popover(&filters, |ui| self.filter_panel(ui));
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
                ui.small(self.families.len().to_string());
            });
        });
        ui.add_space(10.0);
        let t = Tokens::get(ui.ctx());
        egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(egui::Margin::symmetric(13, 0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                let label = ui.label(tl!("Preview"));
                ui.separator();
                ui.add(
                    egui::TextEdit::singleline(&mut settings.sample)
                        .align(egui::Align2::LEFT_CENTER)
                        .frame(egui::Frame::NONE)
                        .desired_width((ui.available_width() - 240.0).max(60.0))
                        .hint_text(tl!("Make every pixel yours")),
                )
                .labelled_by(label.id);
                ui.separator();
                ui.add(egui::Slider::new(&mut settings.size, 14..=64).suffix(" pt")).accessible_name(tl!("Text size"));
            });
        });
        if let Some(message) = &self.message {
            show_notice(ui, message);
        }
        let needle = self.query.trim().to_lowercase();
        let mut shown: Vec<_> = self
            .families
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                (self.section != Section::Installed || f.installed)
                    && (self.section != Section::Favourites || settings.favourites.contains(&f.family))
                    && (self.category.is_empty() || f.category == self.category)
                    && (self.source.is_empty() || self.source == f.source)
                    && self.locale_matches(f)
                    && (!self.variable_only || f.variable)
                    && (needle.is_empty() || f.family.to_lowercase().contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();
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
        let columns = ((ui.available_width() + 20.0) / 440.0).floor().clamp(1.0, 6.0) as usize;
        let width = (ui.available_width() - (columns - 1) as f32 * 20.0) / columns as f32;
        let sample = if settings.sample.is_empty() { tl!("Make every pixel yours") } else { &settings.sample };
        ui.add_space(18.0);
        ui.spacing_mut().item_spacing.y = 20.0;
        egui::ScrollArea::vertical().id_salt("font-library").show_rows(ui, 168.0, shown.len().div_ceil(columns), |ui, range| {
            for row in range {
                let Some(items) = shown.get(row * columns..((row + 1) * columns).min(shown.len())) else {
                    continue;
                };
                let (area, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 168.0), egui::Sense::hover());
                for (column, i) in items.iter().enumerate() {
                    let Some(item) = self.families.get(*i).cloned() else {
                        continue;
                    };
                    let family = self.typeface(ui, catalog, &item);
                    let rect = egui::Rect::from_min_size(area.min + egui::vec2((width + 20.0) * column as f32, 0.0), egui::vec2(width, 168.0));
                    ui.painter().rect(rect, egui::CornerRadius::ZERO, t.surface, t.hairline(), egui::StrokeKind::Inside);
                    let mut card =
                        ui.new_child(egui::UiBuilder::new().id_salt(("font-preview", &item.family, &item.source)).max_rect(rect.shrink(20.0)));
                    let preview = egui::Rect::from_min_max(rect.min + egui::vec2(20.0, 20.0), rect.right_top() + egui::vec2(-64.0, 96.0));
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
                        egui::Rect::from_min_size(inner.left_top() + egui::vec2(0.0, 80.0), egui::vec2(inner.width(), 1.0)),
                        0.0,
                        t.table_divider,
                    );
                    let metadata = egui::Rect::from_min_max(rect.left_top() + egui::vec2(20.0, 111.0), rect.right_bottom() - egui::vec2(126.0, 10.0));
                    card.scope_builder(egui::UiBuilder::new().max_rect(metadata), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(egui::Label::new(RichText::new(&item.family).strong()).truncate());
                        let styles = crate::i18n::fmt(tl!("{count} styles"), &[("count", &item.styles_count.to_string())]);
                        let info = format!("{} · {} · {}", item.category, styles, item.source);
                        ui.add(egui::Label::new(RichText::new(&info).small().color(t.muted)).truncate()).on_hover_text(info);
                    });
                    let action = egui::Rect::from_min_size(rect.right_bottom() - egui::vec2(120.0, 50.0), egui::vec2(100.0, 34.0));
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
    fn install_notices_are_kept_in_english() {
        use egui_kittest::kittest::Queryable;
        crate::i18n::set_current(crate::i18n::Lang::DE);
        let refused = notice(Ok(Installed::CopyRefused));
        let gone = notice(Ok(Installed::Gone));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let english = "Installed for the Craft apps only: the copy into the system font folder was refused";
        assert_eq!(refused.as_deref(), Some(english), "the notice was translated when it arrived");
        assert_eq!(gone.as_deref(), Some("The font is no longer installed, so it was not shared"), "the notice was translated when it arrived");
        let german = crate::i18n::tr(crate::i18n::Lang::DE, english);
        assert_ne!(german, english, "the German catalog has no row for the notice");
        let stored = refused.unwrap_or_default();
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .allow_missing_glyphs()
            .build_ui(move |ui| show_notice(ui, &stored));
        harness.run();
        assert!(harness.query_all_by_label(english).next().is_some(), "the notice was not drawn in English");
        crate::i18n::set_current(crate::i18n::Lang::DE);
        harness.run();
        let drawn = harness.query_all_by_label(german).next().is_some();
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert!(drawn, "the notice did not follow the language change");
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
