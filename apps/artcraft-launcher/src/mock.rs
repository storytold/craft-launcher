//! Local, deterministic UI preview driven by the design handoff fixture.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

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
    announcements: Vec<Announcement>,
    extensions: Vec<Extension>,
    settings: Preferences,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Extension {
    id: String,
    name: String,
    tagline: String,
    author: String,
    works_with: Vec<String>,
    installed: bool,
}

#[derive(Deserialize)]
struct Preferences {
    appearance: Appearance,
}

#[derive(Deserialize)]
struct Appearance {
    mode: ThemeChoice,
}

#[derive(Deserialize)]
struct Announcement {
    id: String,
    title: String,
    body: String,
    unread: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: String,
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

struct PreviewBackend {
    events: Vec<Event>,
    sizes: BTreeMap<String, u64>,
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
                self.events.push(Event::Progress { app, phase: JobPhase::Downloading { done: fraction(percent)?, total: size } })
            }
            Transfer::Paused { percent } => {
                self.events.push(Event::Paused { app, download: Some(PausedDownload { done: fraction(percent)?, total: size }) })
            }
            Transfer::Installing => self.events.push(Event::Progress { app, phase: JobPhase::Installing }),
            Transfer::Interrupted => self.events.push(Event::Paused { app, download: Some(PausedDownload { done: 0, total: size }) }),
            Transfer::Ready | Transfer::Available => {}
        }
        Ok(())
    }
}

impl Backend for PreviewBackend {
    fn send(&mut self, command: Command) {
        if matches!(command, Command::CheckForUpdates { .. }) {
            self.events.push(Event::CheckFinished { at: PREVIEW_TIME, source: Source::Cache, rate_limited_until: None });
        }
    }
    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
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

struct Preview(LauncherUi, Option<String>);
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
        self.0.raw_input(ctx, input);
    }
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.0.logic(ctx, &mut PreviewHost);
        if let Some(route) = self.1.take()
            && let Err(error) = self.0.preview_route(ctx, &route)
        {
            eprintln!("ArtCraft Launcher: {error}");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.0.ui(ui, &mut PreviewHost);
        ui.ctx().output_mut(|out| out.commands.retain(|command| !matches!(command, egui::OutputCommand::OpenUrl(_))));
    }
}

pub fn run(path: &Path, route: Option<String>) -> Result<(), String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if bytes.len() > MAX_BYTES {
        return Err("Fixture exceeds 2 MiB".into());
    }
    let fixture: Fixture = serde_json::from_slice(&bytes).map_err(|error| format!("Invalid preview fixture: {error}"))?;
    let mut backend = PreviewBackend { events: Vec::new(), sizes: BTreeMap::new() };
    for row in fixture.apps {
        backend.add(row)?;
    }
    let ids: BTreeSet<_> = backend.sizes.keys().cloned().collect();
    let mut settings = Settings { language: "en".into(), theme: fixture.settings.appearance.mode, ..Settings::default() };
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
    backend.events.push(Event::Mcp {
        agents: McpAgents {
            flag_on: true,
            enabled: true,
            gateway_found: true,
            apps: installed_count,
            gateway: Some("craft-ai-mcp".into()),
            clients: [(McpClient::ClaudeDesktop, "Claude"), (McpClient::Cursor, "Cursor")]
                .into_iter()
                .map(|(client, name)| McpClientState {
                    client,
                    name: name.into(),
                    installed: true,
                    added: client == McpClient::ClaudeDesktop,
                    restartable: false,
                })
                .collect(),
        },
    });
    let installed = fixture.extensions.iter().filter(|item| item.installed).map(|item| item.id.clone()).collect();
    let catalog = CatalogPage {
        next_offset: None,
        items: fixture
            .extensions
            .into_iter()
            .map(|item| Listing {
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
    eframe::run_native(
        "ArtCraft Launcher",
        options,
        Box::new(move |cc| {
            framework::install(&cc.egui_ctx, "artcraft-launcher-preview")?;
            let mut ui = LauncherUi::new(&cc.egui_ctx, Box::new(backend), settings);
            ui.use_preview_catalog(&ids);
            ui.preview_extensions(catalog, installed);
            Ok(Box::new(Preview(ui, route)))
        }),
    )
    .map_err(|error| error.to_string())
}
