//! Local, deterministic UI preview driven by the design handoff fixture.
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use artcraft_launcher_core::notices::Notice;
use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event, JobPhase, LatestRelease, Origin, PausedDownload, Source};
use artcraft_launcher_core::{Arch, Asset, CraftApp, InstallSource, Installed, Os, PackageKind, Platform, Release, version};
use artcraft_launcher_ui_egui::{Host, LauncherUi, Settings, TitleBar, framework, theme::ThemeChoice};
use serde::Deserialize;

const MAX_BYTES: usize = 2 * 1024 * 1024;
const PREVIEW_TIME: i64 = 1_796_256_000;

#[derive(Deserialize)]
struct Fixture {
    apps: Vec<Row>,
    fonts: Vec<artcraft_launcher_ui_egui::font_grid::LibraryFamily>,
    announcements: Vec<Announcement>,
    extensions: Vec<Extension>,
    settings: Preferences,
    #[serde(rename = "nightlyApps")]
    nightly_apps: Vec<NightlyRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Extension {
    kind: String,
    official: bool,
    #[serde(default)]
    featured: bool,
    size_label: Option<String>,
    downloads_label: Option<String>,
    version: String,
    rating: f32,
    review_count: u32,
    id: String,
    name: String,
    tagline: String,
    author: String,
    works_with: Vec<String>,
    installed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NightlyRow {
    id: String,
    build_hash: String,
    build_date: String,
    size_mb: u64,
    installed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct General {
    keep_in_tray: bool,
    open_on_current_desktop: bool,
    hide_community_apps: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdatePrefs {
    check_frequency: String,
    auto_install: bool,
    notify_when_ready: bool,
}

#[derive(Deserialize)]
struct Preferences {
    general: General,
    updates: UpdatePrefs,
    appearance: Appearance,
    #[serde(rename = "aiAgents")]
    ai_agents: Agents,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Agents {
    enabled: bool,
    added_clients: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Appearance {
    mode: ThemeChoice,
    icon_size: artcraft_launcher_ui_egui::settings::IconSize,
    density: String,
    text_scale_pct: u16,
}

#[derive(Deserialize)]
struct Announcement {
    id: String,
    title: String,
    body: String,
    unread: bool,
    #[serde(rename = "targetRoute")]
    target_route: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: String,
    downloads_label: Option<String>,
    installed: bool,
    installed_version: Option<String>,
    available_version: Option<String>,
    size_mb: u64,
    transfer: Transfer,
}

#[derive(Deserialize)]
#[serde(tag = "kind")]
enum Transfer {
    Available,
    Downloading { percent: u8 },
    Paused { percent: u8 },
    Interrupted,
    Installing,
    Ready,
}

#[derive(Default)]
struct PreviewBackend {
    agents: artcraft_launcher_core::protocol::McpAgents,
    releases: BTreeMap<String, Release>,
    progress: BTreeMap<String, u64>,
    running: BTreeMap<String, std::time::Instant>,
    nightly: std::cell::RefCell<Option<Box<PreviewBackend>>>,
    events: Vec<Event>,
    sizes: BTreeMap<String, u64>,
    /// The number of each app's paused download, as reported in [`PausedDownload::id`].
    paused_ids: BTreeMap<String, u64>,
    next_paused_id: u64,
}

impl PreviewBackend {
    fn add(&mut self, row: Row) -> Result<(), String> {
        let app = CraftApp::by_id(&row.id).ok_or_else(|| format!("Unknown fixture app {}", row.id))?;
        let size = row.size_mb.checked_mul(1024 * 1024).ok_or("Fixture app size is too large")?;
        if self.sizes.insert(row.id.clone(), size).is_some() {
            return Err(format!("Duplicate fixture app {}", row.id));
        }
        let installed = row.installed.then(|| Installed {
            version: row.installed_version.as_deref().and_then(version::parse),
            source: InstallSource::Msi,
            location: format!(r"C:\Program Files\ArtCraft\{}", app.name),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        });
        self.events.push(Event::Detected { app: row.id.clone(), installed });
        if let Some(tag) = row.available_version.or(row.installed_version) {
            let release = Release {
                version: version::parse(&tag),
                tag: format!("v{tag}"),
                name: format!("{} {tag}", app.name),
                assets: vec![Asset { name: format!("{}-{tag}-windows-x64.msi", app.id), size, ..Default::default() }],
                ..Default::default()
            };
            self.releases.insert(row.id.clone(), release.clone());
            self.events.push(Event::Latest { app: row.id.clone(), latest: LatestRelease::Found(release), from: Origin::ArtCraftApi });
        }
        let fraction = |percent: u8| -> Result<u64, String> {
            if percent > 100 {
                return Err("Fixture transfer percentage exceeds 100".into());
            }
            Ok((size / 100) * u64::from(percent) + (size % 100) * u64::from(percent) / 100)
        };
        let app = row.id;
        match row.transfer {
            Transfer::Downloading { percent } => {
                self.progress.insert(app.clone(), fraction(percent)?);
                self.events.push(Event::Progress { app, phase: JobPhase::Downloading { done: fraction(percent)?, total: size } })
            }
            Transfer::Paused { percent } => {
                self.progress.insert(app.clone(), fraction(percent)?);
                let id = self.pause_id(&app);
                self.events.push(Event::Paused { app, download: Some(PausedDownload { done: fraction(percent)?, total: size, id }), chosen: None })
            }
            Transfer::Installing => self.events.push(Event::Progress { app, phase: JobPhase::Installing }),
            Transfer::Interrupted => {
                self.progress.insert(app.clone(), 0);
                let id = self.pause_id(&app);
                self.events.push(Event::Paused { app: app.clone(), download: Some(PausedDownload { done: 0, total: size, id }), chosen: None });
                self.events.push(Event::JobFinished { app, result: Err(artcraft_launcher_core::protocol::PAUSED_BY_CONNECTION.into()) });
            }
            Transfer::Ready | Transfer::Available => {}
        }
        Ok(())
    }
}

impl PreviewBackend {
    /// Numbers a newly paused download, so a Discard of an earlier one deletes nothing.
    fn pause_id(&mut self, app: &str) -> u64 {
        self.next_paused_id += 1;
        self.paused_ids.insert(app.to_owned(), self.next_paused_id);
        self.next_paused_id
    }

    fn download(&mut self, app: String) {
        self.paused_ids.remove(&app);
        if let Some(&total) = self.sizes.get(&app) {
            let done = *self.progress.entry(app.clone()).or_default();
            self.events.push(Event::Paused { app: app.clone(), download: None, chosen: None });
            self.events.push(Event::Progress { app: app.clone(), phase: JobPhase::Downloading { done, total } });
            self.running.insert(app, std::time::Instant::now());
        }
    }

    fn advance(&mut self) {
        let due: Vec<_> =
            self.running.iter().filter(|(_, at)| at.elapsed() >= std::time::Duration::from_millis(400)).map(|(id, _)| id.clone()).collect();
        for app in due {
            let Some(&total) = self.sizes.get(&app) else {
                continue;
            };
            let done = self.progress.entry(app.clone()).or_default();
            if *done >= total {
                let Some(release) = self.releases.get(&app) else {
                    continue;
                };
                self.events.push(Event::Detected {
                    app: app.clone(),
                    installed: Some(Installed {
                        version: release.version.clone(),
                        source: InstallSource::Msi,
                        location: format!(r"C:\Program Files\ArtCraft\{app}"),
                        package: None,
                        externally_managed: false,
                        origin: None,
                        installation: None,
                    }),
                });
                self.events.push(Event::JobFinished { app: app.clone(), result: Ok(release.name.clone()) });
                self.progress.remove(&app);
                self.running.remove(&app);
            } else {
                *done = done.saturating_add(total.div_ceil(12)).min(total);
                let phase = if *done == total { JobPhase::Installing } else { JobPhase::Downloading { done: *done, total } };
                self.events.push(Event::Progress { app: app.clone(), phase });
                self.running.insert(app, std::time::Instant::now());
            }
        }
    }
}

impl Backend for PreviewBackend {
    fn send(&mut self, command: Command) {
        match command {
            Command::CheckForUpdates { .. } => {
                self.events.push(Event::CheckFinished { at: PREVIEW_TIME, source: Source::Cache, rate_limited_until: None })
            }
            Command::Install { app } | Command::Replace { app, .. } | Command::InstallChosen { app, .. } | Command::InstallOffer { app, .. } => {
                self.download(app)
            }
            Command::InstallAll { apps } => {
                for app in apps {
                    self.download(app);
                }
            }
            Command::Pause { app } => {
                self.running.remove(&app);
                if let (Some(&done), Some(&total)) = (self.progress.get(&app), self.sizes.get(&app)) {
                    let id = self.pause_id(&app);
                    self.events.push(Event::Paused { app: app.clone(), download: Some(PausedDownload { done, total, id }), chosen: None });
                    self.events.push(Event::JobFinished { app, result: Err(artcraft_launcher_core::protocol::PAUSED.into()) });
                }
            }
            Command::Cancel { app } => {
                self.running.remove(&app);
                self.progress.remove(&app);
                self.paused_ids.remove(&app);
                self.events.push(Event::Paused { app: app.clone(), download: None, chosen: None });
                self.events.push(Event::JobFinished { app, result: Err(artcraft_launcher_core::protocol::CANCELLED.into()) });
            }
            Command::Discard { app, download } => {
                let deleted = !self.running.contains_key(&app) && self.paused_ids.get(&app) == Some(&download);
                if deleted {
                    self.paused_ids.remove(&app);
                    self.progress.remove(&app);
                    self.events.push(Event::Paused { app: app.clone(), download: None, chosen: None });
                }
                self.events.push(Event::DownloadDiscarded { app, download, deleted });
            }
            Command::McpState => self.events.push(Event::Mcp { agents: self.agents.clone() }),
            Command::McpSetAgents { enabled } => {
                self.agents.enabled = enabled;
                if !enabled {
                    for row in &mut self.agents.clients {
                        row.added = false;
                    }
                }
                self.events.push(Event::Mcp { agents: self.agents.clone() });
            }
            Command::McpSetClient { client, added } if self.agents.enabled => {
                if let Some(row) = self.agents.clients.iter_mut().find(|row| row.client == client) {
                    row.added = added;
                }
                self.events.push(Event::Mcp { agents: self.agents.clone() });
            }
            Command::Uninstall { app } => self.events.push(Event::Detected { app, installed: None }),
            Command::ListVersions { app } => {
                self.events.push(Event::Versions { result: Ok(self.releases.get(&app).cloned().into_iter().collect()), app })
            }
            _ => {}
        }
    }
    fn poll(&mut self) -> Vec<Event> {
        self.advance();
        std::mem::take(&mut self.events)
    }
    fn nightly_context(&self) -> Option<Box<dyn Backend>> {
        self.nightly.borrow_mut().take().map(|backend| backend as Box<dyn Backend>)
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: true, reveal_label: "Show in folder", self_update: false, desktop_shortcuts: false }
    }
    fn platform(&self) -> Option<Platform> {
        Some(Platform { os: Os::Windows, arch: Arch::X64 })
    }
    fn download_size(&self, app: &str) -> Option<(PackageKind, u64)> {
        self.sizes.get(app).map(|size| (PackageKind::Msi, *size))
    }
    fn now(&self) -> i64 {
        PREVIEW_TIME
    }
}

struct Preview {
    ui: LauncherUi,
    route: Option<String>,
    auto_update: Option<bool>,
    capture: Option<PathBuf>,
    started: Instant,
    waiting: Option<Instant>,
    result: mpsc::Sender<Result<(), String>>,
}

fn save_capture(path: &Path, image: &egui::ColorImage) -> Result<(), String> {
    let width = u32::try_from(image.width()).map_err(|error| error.to_string())?;
    let height = u32::try_from(image.height()).map_err(|error| error.to_string())?;
    let pixels: Vec<_> = image.pixels.iter().flat_map(|pixel| pixel.to_array()).collect();
    image::save_buffer_with_format(path, &pixels, width, height, image::ColorType::Rgba8, image::ImageFormat::Png)
        .map_err(|error| format!("{}: {error}", path.display()))
}
struct PreviewHost;
impl Host for PreviewHost {
    fn title_bar(&self) -> TitleBar {
        TitleBar::Custom
    }
    fn reduce_motion(&self) -> bool {
        true
    }
}
impl eframe::App for Preview {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.ui.raw_input(ctx, input);
    }
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        // Golden images use physical pixels. Render the capture at the reference
        // scale even on a Retina display, leaving interactive previews at native scale.
        if self.capture.is_some() {
            if (ctx.pixels_per_point() - 1.0).abs() > 0.001 {
                self.ui.set_zoom(ctx, 1.0 / ctx.native_pixels_per_point().unwrap_or(1.0));
            } else if ctx.content_rect().size() != egui::vec2(1440.0, 900.0) {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1440.0, 900.0)));
            }
        }
        self.ui.logic(ctx, &mut PreviewHost);
        if let Some(auto) = self.auto_update.take() {
            self.ui.settings.auto_update = auto;
        }
        if let Some(route) = self.route.take()
            && let Err(error) = self.ui.preview_route(ctx, &route)
        {
            let _ = self.result.send(Err(error.to_string()));
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.ui.ui(ui, &mut PreviewHost);
        ui.ctx().output_mut(|out| out.commands.retain(|command| !matches!(command, egui::OutputCommand::OpenUrl(_))));
        if self.capture.is_some() {
            let at_reference_size = (ui.ctx().pixels_per_point() - 1.0).abs() <= 0.001 && ui.ctx().content_rect().size() == egui::vec2(1440.0, 900.0);
            if !at_reference_size && self.started.elapsed() >= Duration::from_secs(10) {
                let _ = self.result.send(Err(format!(
                    "Display could not fit the 1440 × 900 reference viewport: {:?} at {} px/pt",
                    ui.ctx().content_rect(),
                    ui.ctx().pixels_per_point()
                )));
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            if !at_reference_size || self.started.elapsed() < Duration::from_millis(600) {
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            } else if let Some(path) = self.capture.take() {
                self.waiting = Some(Instant::now());
                ui.ctx().request_repaint_after(Duration::from_secs(10));
                let ctx = ui.ctx().clone();
                let result = self.result.clone();
                ui.ctx().request_screenshot(move |image| {
                    let _ = result.send(save_capture(&path, &image));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    ctx.request_repaint();
                });
            }
        }
        if self.waiting.is_some_and(|start| start.elapsed() >= Duration::from_secs(10)) {
            let _ = self.result.send(Err("Renderer timed out capturing this window".into()));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

pub fn run_cli(args: Vec<std::ffi::OsString>) -> Result<(), String> {
    let mut args = args.into_iter();
    let mut fixture = None;
    let mut route = None;
    let mut capture = None;
    while let Some(option) = args.next() {
        let value = args
            .next()
            .filter(|value| !value.to_string_lossy().starts_with("--"))
            .ok_or_else(|| format!("{} needs a value", option.to_string_lossy()))?;
        match option.to_str() {
            Some("--mock-state") => fixture = Some(PathBuf::from(value)),
            Some("--mock-route") => route = Some(value.into_string().map_err(|_| "Invalid route encoding")?),
            Some("--mock-capture") => capture = Some(PathBuf::from(value)),
            _ => return Err(format!("Unknown preview argument {}", option.to_string_lossy())),
        }
    }
    let fixture = fixture.ok_or("--mock-state needs a fixture path")?;
    run(&fixture, route, capture)
}

fn run(path: &Path, route: Option<String>, capture: Option<PathBuf>) -> Result<(), String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if bytes.len() > MAX_BYTES {
        return Err("Fixture exceeds 2 MiB".into());
    }
    let fixture: Fixture = serde_json::from_slice(&bytes).map_err(|error| format!("Invalid preview fixture: {error}"))?;
    let mut backend = PreviewBackend::default();
    let labels = fixture.apps.iter().filter_map(|row| Some((row.id.clone(), row.downloads_label.clone()?))).collect();
    let ids: Vec<_> = fixture.apps.iter().map(|row| row.id.clone()).collect();
    for row in fixture.apps {
        backend.add(row)?;
    }
    let mut nightly = PreviewBackend::default();
    for row in fixture.nightly_apps {
        let Some(id) = row.id.strip_suffix("-nightly") else {
            return Err(format!("Invalid nightly fixture ID {}", row.id));
        };
        if row.build_hash.len() != 7 || !row.build_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("Invalid nightly revision {}", row.build_hash));
        }
        let date = jiff::civil::Date::strptime("%d %b %Y", &row.build_date).map_err(|error| format!("Invalid nightly date for {id}: {error}"))?;
        let version = format!("0.0.0-nightly.{}.1.1.g{}00000", date.strftime("%Y%m%d"), row.build_hash);
        nightly.add(Row {
            id: id.into(),
            downloads_label: None,
            installed: row.installed,
            installed_version: row.installed.then(|| version.clone()),
            available_version: Some(version),
            size_mb: row.size_mb,
            transfer: if row.installed { Transfer::Ready } else { Transfer::Available },
        })?;
    }
    backend.nightly.replace(Some(Box::new(nightly)));
    let prefs = fixture.settings;
    let auto_update = prefs.updates.auto_install;
    let mut settings = Settings {
        language: "en".into(),
        theme: prefs.appearance.mode,
        icon_size: prefs.appearance.icon_size,
        compact_density: prefs.appearance.density == "Compact",
        text_scale_pct: Some(prefs.appearance.text_scale_pct),
        close_to_tray: prefs.general.keep_in_tray,
        show_on_current_desktop: prefs.general.open_on_current_desktop,
        hide_community_apps: prefs.general.hide_community_apps,
        notify: prefs.updates.notify_when_ready,
        check_every: match prefs.updates.check_frequency.as_str() {
            "Daily" => artcraft_launcher_ui_egui::settings::CheckEvery::Day,
            "Hourly" => artcraft_launcher_ui_egui::settings::CheckEvery::Hour,
            _ => artcraft_launcher_ui_egui::settings::CheckEvery::Never,
        },
        ..Settings::default()
    };
    let notice_pages = fixture
        .announcements
        .iter()
        .filter_map(|row| {
            let page = match row.target_route.as_str() {
                "/extensions/discover" => artcraft_launcher_ui_egui::Page::Extensions,
                "/fonts" => artcraft_launcher_ui_egui::Page::Fonts,
                _ => return None,
            };
            Some((row.id.clone(), page))
        })
        .collect();
    let announcements = fixture
        .announcements
        .into_iter()
        .map(|row| {
            if !row.unread {
                settings.read_notices.insert(row.id.clone());
            }
            Notice { id: row.id, title: row.title, body: row.body, created_at: None, expires: None, link: None }
        })
        .collect();
    backend.events.push(Event::Notices { announcements, alerts: Vec::new() });
    use artcraft_launcher_core::extensions::{CatalogPage, Compatibility, Listing, Publisher};
    use artcraft_launcher_core::protocol::{McpAgents, McpClient, McpClientState};
    let installed_count = backend.events.iter().filter(|e| matches!(e, Event::Detected { installed: Some(_), .. })).count();
    backend.agents = McpAgents {
        flag_on: true,
        enabled: prefs.ai_agents.enabled,
        gateway_found: true,
        apps: installed_count,
        gateway: Some("craft-ai-mcp".into()),
        clients: [
            (McpClient::ClaudeDesktop, "Claude"),
            (McpClient::ClaudeCode, "Claude Code"),
            (McpClient::Cursor, "Cursor"),
            (McpClient::LmStudio, "LM Studio"),
        ]
        .into_iter()
        .map(|(client, name)| McpClientState {
            client,
            name: name.into(),
            installed: true,
            added: prefs.ai_agents.enabled && prefs.ai_agents.added_clients.iter().any(|added| added == name),
            restartable: false,
        })
        .collect(),
    };
    backend.events.push(Event::Mcp { agents: backend.agents.clone() });
    let installed = fixture.extensions.iter().filter(|item| item.installed).map(|item| item.id.clone()).collect();
    let catalog = CatalogPage {
        total: Some(fixture.extensions.len()),
        next_offset: None,
        items: fixture
            .extensions
            .into_iter()
            .map(|item| Listing {
                details: artcraft_launcher_core::extensions::ListingDetails {
                    kind: item.kind,
                    category: None,
                    official: item.official,
                    featured: item.featured,
                    size_label: item.size_label,
                    downloads_label: item.downloads_label,
                    version: Some(item.version),
                    rating_average: Some(item.rating),
                    review_count: item.review_count,
                },
                name: item.name,
                summary: item.tagline,
                path_slug: item.id,
                namespace: Publisher { handle: String::new(), display_name: item.author },
                compatibility: item.works_with.into_iter().map(|host| Compatibility { host }).collect(),
            })
            .collect(),
    };
    let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut options = super::native_options(false, None);
    options.persist_window = false;
    options.persistence_path = Some(scratch.path().join("preview.ron"));
    options.viewport = options.viewport.with_inner_size([1440.0, 900.0]).with_min_inner_size([320.0, 400.0]).with_app_id("artcraft-launcher-preview");
    let capturing = capture.is_some();
    let (result, outcome) = mpsc::channel();
    eframe::run_native(
        "ArtCraft Launcher",
        options,
        Box::new(move |cc| {
            framework::install(&cc.egui_ctx, "artcraft-launcher-preview")?;
            let mut ui = LauncherUi::new(&cc.egui_ctx, Box::new(backend), settings);
            ui.use_preview_catalog(&ids);
            ui.preview_download_labels(&labels);
            ui.preview_font_library(fixture.fonts);
            ui.preview_font_faces([
                ("Inter", include_bytes!("../../../docs/preview-fonts/inter.ttf").as_slice()),
                ("Montserrat", include_bytes!("../../../docs/preview-fonts/montserrat.ttf").as_slice()),
                ("Merriweather", include_bytes!("../../../docs/preview-fonts/merriweather.ttf").as_slice()),
                ("JetBrains Mono", include_bytes!("../../../docs/preview-fonts/jetbrainsmono.ttf").as_slice()),
                ("DM Sans", include_bytes!("../../../docs/preview-fonts/dmsans.ttf").as_slice()),
                ("Playfair Display", include_bytes!("../../../docs/preview-fonts/playfairdisplay.ttf").as_slice()),
                ("Lato", include_bytes!("../../../docs/preview-fonts/lato.ttf").as_slice()),
                ("Source Serif 4", include_bytes!("../../../docs/preview-fonts/sourceserif4.ttf").as_slice()),
                ("Nunito Sans", include_bytes!("../../../docs/preview-fonts/nunitosans.ttf").as_slice()),
                ("Poppins", include_bytes!("../../../docs/preview-fonts/poppins.ttf").as_slice()),
                ("Liberation Mono", include_bytes!("../../../docs/preview-fonts/liberationmono.ttf").as_slice()),
            ]);
            ui.settings.fonts.size = 28;
            ui.preview_extensions(catalog, installed);
            ui.preview_notice_pages(notice_pages);
            Ok(Box::new(Preview { ui, route, auto_update: Some(auto_update), capture, started: Instant::now(), waiting: None, result }))
        }),
    )
    .map_err(|error| error.to_string())?;
    match outcome.try_recv() {
        Ok(outcome) => outcome,
        Err(_) if capturing => Err("Window closed before the screenshot completed".into()),
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paused_backend() -> PreviewBackend {
        let mut backend = PreviewBackend::default();
        backend.sizes.insert("app".into(), 1200);
        backend.progress.insert("app".into(), 300);
        backend.send(Command::Pause { app: "app".into() });
        backend.events.clear();
        backend
    }

    #[test]
    fn discarding_the_paused_download_reports_it_deleted() {
        let mut backend = paused_backend();
        backend.send(Command::Discard { app: "app".into(), download: 1 });
        let events = backend.poll();
        assert!(
            events.iter().any(|event| matches!(event, Event::DownloadDiscarded { download: 1, deleted: true, .. })),
            "no deleted DownloadDiscarded in {events:?}"
        );
        assert!(!backend.progress.contains_key("app"));
    }

    #[test]
    fn discarding_an_earlier_download_keeps_the_paused_one() {
        let mut backend = paused_backend();
        backend.send(Command::Cancel { app: "app".into() });
        backend.progress.insert("app".into(), 300);
        backend.send(Command::Pause { app: "app".into() });
        backend.events.clear();

        backend.send(Command::Discard { app: "app".into(), download: 1 });

        let events = backend.poll();
        assert!(
            events.iter().any(|event| matches!(event, Event::DownloadDiscarded { download: 1, deleted: false, .. })),
            "no refused DownloadDiscarded in {events:?}"
        );
        assert_eq!(backend.progress.get("app"), Some(&300));
    }

    #[test]
    fn an_interrupted_fixture_download_can_be_discarded() {
        let mut backend = PreviewBackend::default();
        let row = Row {
            id: "photocraft".into(),
            downloads_label: None,
            installed: false,
            installed_version: None,
            available_version: None,
            size_mb: 1,
            transfer: Transfer::Interrupted,
        };
        backend.add(row).unwrap();
        let id = backend.paused_ids["photocraft"];

        backend.send(Command::Discard { app: "photocraft".into(), download: id });

        let events = backend.poll();
        assert!(events.iter().any(|event| matches!(event, Event::DownloadDiscarded { deleted: true, .. })), "{events:?}");
    }
}
