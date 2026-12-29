//! The browser backend and entry point.

use crate::concurrent::{Gallery, Stop, shared_limit};
use std::cell::RefCell;
use std::ops::ControlFlow;
use std::rc::Rc;

use artcraft_launcher_core::details::{AppDetails, MAX_SCREENSHOT_BYTES, looks_like_jpeg};
use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event, LatestRelease, Origin, Source};
use artcraft_launcher_core::release;
use artcraft_launcher_core::{Arch, Os, Platform, catalog, version};
use artcraft_launcher_ui_egui::{Host, LauncherUi, Settings, i18n};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

const SETTINGS_KEY: &str = "settings";
/// Cap simultaneous GitHub API requests to speed up startup without tripping secondary rate limits
/// or saturating browser connections.
const MAX_CONCURRENT_RELEASE_FETCHES: usize = 4;
/// Cap simultaneous screenshot downloads so the lead picture finishes quickly while the remaining
/// shots load in parallel.
const MAX_CONCURRENT_SCREENSHOT_FETCHES: usize = 4;

enum CheckTarget {
    App(&'static catalog::CraftApp),
    Launcher,
}

/// Abort the browser fetch if its Rust future is dropped before the reply has arrived.
struct FetchGuard(web_sys::AbortController);

impl FetchGuard {
    fn attach(init: &web_sys::RequestInit) -> Option<Self> {
        let controller = web_sys::AbortController::new().ok()?;
        init.set_signal(Some(&controller.signal()));
        Some(Self(controller))
    }
}

impl Drop for FetchGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn latest_from_result(result: Result<LatestRelease, Option<i64>>) -> LatestRelease {
    result.unwrap_or_else(|e| {
        LatestRelease::Failed(if e.is_some() { "GitHub's hourly limit was reached".into() } else { "couldn't reach GitHub".into() })
    })
}

/// Tell the UI the browser's languages (`?lang=ru` in the address first, as `ARTCRAFT_LAUNCHER_LOCALE`
/// does on the desktop) before the first frame, so the Automatic interface language follows the
/// browser; and show the loading text in that language.
fn detect_language() {
    let window = match web_sys::window() {
        Some(w) => w,
        None => return,
    };
    let document = match window.document() {
        Some(d) => d,
        None => return,
    };
    let mut tags = Vec::new();

    // ?lang=xx in the URL takes priority.
    if let Ok(href) = window.location().href() {
        tags.extend(crate::lang_params(&href));
    }

    // Then the browser's preferred languages.
    let navigator = window.navigator();
    let langs: js_sys::Array = navigator.languages();
    for i in 0..langs.length() {
        if let Some(v) = langs.get(i).as_string() {
            tags.push(v);
        }
    }
    if let Some(lang) = navigator.language() {
        tags.push(lang);
    }
    i18n::set_system_locales(&tags);

    // Screen readers and spell-check follow the page language: match <html lang>
    // to what was detected (`en` when the browser asks for nothing supported).
    if let Some(root) = document.document_element() {
        let _ = root.set_attribute("lang", i18n::system_lang().code());
    }

    // Update loading text in the detected language.
    if let Some(el) = document.get_element_by_id("launcher_loading") {
        el.set_text_content(Some(i18n::tr(i18n::system_lang(), "Loading ArtCraft Launcher…")));
    }
}
pub fn start() {
    eframe::WebLogger::init(log::LevelFilter::Warn).ok();
    // Detect language before starting the UI.
    detect_language();
    wasm_bindgen_futures::spawn_local(async {
        let Some(document) = web_sys::window().and_then(|w| w.document()) else { return };
        let Some(canvas) = document.get_element_by_id("launcher_canvas").and_then(|c| c.dyn_into::<web_sys::HtmlCanvasElement>().ok()) else {
            log::error!("no canvas");
            return;
        };
        let platform = visitor_platform().await;
        let result = eframe::WebRunner::new()
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new(move |cc| {
                    let ctx = cc.egui_ctx.clone();
                    let settings: Settings = cc.storage.and_then(|s| eframe::get_value(s, SETTINGS_KEY)).unwrap_or_default();
                    let backend = WebBackend::new(ctx.clone(), platform);
                    Ok(Box::new(WebApp { ui: LauncherUi::new(&ctx, Box::new(backend), settings) }))
                }),
            )
            .await;
        if let Some(loading) = document.get_element_by_id("launcher_loading") {
            loading.remove();
        }
        if let Err(e) = result {
            log::error!("couldn't start: {e:?}");
        }
    });
}

/// The browser: nothing of the desktop's, but it knows whether the visitor asked for fewer animations.
struct WebHost;

impl Host for WebHost {
    fn reduce_motion(&self) -> bool {
        web_sys::window().and_then(|w| w.match_media("(prefers-reduced-motion: reduce)").ok().flatten()).is_some_and(|query| query.matches())
    }
}

struct WebApp {
    ui: LauncherUi,
}

impl eframe::App for WebApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui.logic(ctx, &mut WebHost);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.ui.ui(ui, &mut WebHost);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.ui.raw_input(ctx, raw_input);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, SETTINGS_KEY, &self.ui.settings);
    }
}

type PictureBatch = (&'static str, Vec<&'static str>);

struct WebBackend {
    events: Rc<RefCell<Vec<Event>>>,
    ctx: egui::Context,
    visitor: Option<(Os, Option<Arch>)>,
    checking: Rc<RefCell<bool>>,
    prereleases: bool,
    /// Apps whose details pictures are on their way (a second request meanwhile does nothing).
    pictures_busy: Rc<RefCell<std::collections::HashSet<PictureBatch>>>,
}

impl WebBackend {
    fn new(ctx: egui::Context, visitor: Option<(Os, Option<Arch>)>) -> Self {
        Self { events: Rc::default(), ctx, visitor, checking: Rc::default(), prereleases: false, pictures_busy: Rc::default() }
    }

    /// Fetches the pictures of an app's details page, lead first, with bounded concurrency.
    /// The browser keeps them in its own cache, so there is nothing to save here.
    fn fetch_screenshots(&self, app: &str) {
        let Some(details) = AppDetails::by_id(app) else { return };
        let batch: PictureBatch = (details.id, details.shots.iter().map(|shot| shot.key).collect());
        if !self.pictures_busy.borrow_mut().insert(batch.clone()) {
            return;
        }
        let (events, ctx, busy) = (self.events.clone(), self.ctx.clone(), self.pictures_busy.clone());
        wasm_bindgen_futures::spawn_local(async move {
            // Once the network has failed the rest would fail the same way: stop starting new
            // fetches and say so for any remaining shots at once.
            let mut offline: Option<String> = None;
            let mut shots = details.shots.iter().enumerate();
            let mut gallery = Gallery::new(details.shots.len());
            let emit = |index: usize, result| {
                events.borrow_mut().push(Event::Screenshot { app: details.id.to_string(), key: details.shots[index].key.to_string(), result });
                ctx.request_repaint();
            };
            crate::concurrent::for_each_bounded(
                &mut shots,
                MAX_CONCURRENT_SCREENSHOT_FETCHES,
                move |(index, shot)| async move {
                    let result = match details.screenshot_url(shot.key) {
                        Some(url) => picture_or_fallback(details, shot.key, &url).await,
                        None => Err(PictureError::Picture("this page has no such picture".to_string())),
                    };
                    (index, result)
                },
                |(index, result)| {
                    let result = match result {
                        Err(PictureError::Network(why)) => {
                            offline = Some(why);
                            return ControlFlow::Break(if index == 0 { Stop::Cancel } else { Stop::Drain });
                        }
                        Err(PictureError::Picture(why)) => Err(why),
                        Ok(bytes) => Ok(bytes),
                    };
                    gallery.receive(index, result, emit);
                    ControlFlow::Continue(())
                },
            )
            .await;
            busy.borrow_mut().remove(&batch);
            gallery.finish(offline, emit);
        });
    }

    fn check(&self) {
        if self.checking.replace(true) {
            return;
        }
        let events = self.events.clone();
        let ctx = self.ctx.clone();
        let checking = self.checking.clone();
        let pre = self.prereleases;
        wasm_bindgen_futures::spawn_local(async move {
            events.borrow_mut().push(Event::CheckStarted);
            crate::hosted_catalog::refresh_once().await;
            events.borrow_mut().push(Event::CatalogUpdated);
            ctx.request_repaint();
            let mut rate_limited = None;
            let apps = artcraft_launcher_core::hosted_catalog::apps();
            let mut reported = std::collections::HashSet::new();
            let mut targets = std::iter::once(CheckTarget::Launcher).chain(apps.iter().map(CheckTarget::App));
            crate::concurrent::for_each_bounded(
                &mut targets,
                MAX_CONCURRENT_RELEASE_FETCHES,
                move |target| async move {
                    let result = match target {
                        CheckTarget::App(app) => latest_for_app(app, pre).await,
                        CheckTarget::Launcher => latest(&release::ReleaseQuery::for_app(&catalog::LAUNCHER, catalog::LAUNCHER_REPO), false).await,
                    };
                    (target, result)
                },
                |(target, result)| {
                    if let Err(Some(reset)) = &result {
                        rate_limited = rate_limited.max(Some(*reset));
                    }
                    match target {
                        CheckTarget::App(app) => {
                            reported.insert(app.id);
                            events.borrow_mut().push(Event::Latest {
                                app: app.id.to_string(),
                                latest: latest_from_result(result),
                                from: Origin::GitHub,
                            });
                            ctx.request_repaint();
                        }
                        CheckTarget::Launcher => {
                            if let Ok(LatestRelease::Found(r)) = result
                                && let (Some(l), Some(c)) = (r.version.as_ref(), version::parse(env!("CARGO_PKG_VERSION")))
                                && version::is_newer(l, &c)
                            {
                                events.borrow_mut().push(Event::LauncherUpdate(r));
                                ctx.request_repaint();
                            }
                        }
                    }
                    if rate_limited.is_some() { ControlFlow::Break(Stop::Drain) } else { ControlFlow::Continue(()) }
                },
            )
            .await;
            if rate_limited.is_some() {
                for app in apps {
                    if !reported.contains(app.id) {
                        events.borrow_mut().push(Event::Latest {
                            app: app.id.to_string(),
                            latest: LatestRelease::Failed("GitHub's hourly limit was reached".into()),
                            from: Origin::GitHub,
                        });
                    }
                }
            }
            let at = (js_sys::Date::now() / 1000.0) as i64;
            events.borrow_mut().push(Event::CheckFinished { at, source: Source::GitHubApi, rate_limited_until: rate_limited });
            *checking.borrow_mut() = false;
            ctx.request_repaint();
        });
    }
}

/// The picture at `url` (getartcraft.com), or else the same picture from the GitHub fallback. A
/// picture-specific answer from the fallback is kept, so it doesn't read as a network failure.
async fn picture_or_fallback(details: &AppDetails, key: &str, url: &str) -> Result<Vec<u8>, PictureError> {
    let primary = match picture(url).await {
        Ok(bytes) => return Ok(bytes),
        Err(primary) => primary,
    };
    let Some(fallback) = details.screenshot_fallback_url(key) else { return Err(primary) };
    match picture(&fallback).await {
        Ok(bytes) => Ok(bytes),
        Err(fallback @ PictureError::Picture(_)) => Err(fallback),
        Err(PictureError::Network(_)) => Err(primary),
    }
}

/// Why a picture couldn't be had.
enum PictureError {
    /// This picture only: it isn't published, or what came back isn't a picture.
    Picture(String),
    /// The network or the server: the other pictures would fail the same way.
    Network(String),
}

/// One picture of a details page. The size cap is checked on the announced length first and again
/// on what arrived; the bytes must start like a JPEG.
async fn picture(url: &str) -> Result<Vec<u8>, PictureError> {
    let offline = |what: &str| PictureError::Network(format!("couldn't load a picture ({what})"));
    let window = web_sys::window().ok_or_else(|| offline("no window"))?;
    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    init.set_mode(web_sys::RequestMode::Cors);
    let _guard = FetchGuard::attach(&init);
    let request = web_sys::Request::new_with_str_and_init(url, &init).map_err(|_| offline("bad request"))?;
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|_| offline("no connection"))?
        .dyn_into()
        .map_err(|_| offline("no answer"))?;
    match resp.status() {
        200 => {}
        404 => return Err(PictureError::Picture("this picture isn't published".into())),
        status => return Err(PictureError::Network(format!("the server answered HTTP {status}"))),
    }
    let too_big = || PictureError::Picture(format!("a picture of more than {MAX_SCREENSHOT_BYTES} bytes"));
    let announced = resp.headers().get("content-length").ok().flatten().and_then(|n| n.parse::<usize>().ok());
    if announced.is_some_and(|n| n > MAX_SCREENSHOT_BYTES) {
        return Err(too_big());
    }
    let buffer = JsFuture::from(resp.array_buffer().map_err(|_| offline("unreadable"))?).await.map_err(|_| offline("unreadable"))?;
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    if bytes.len() > MAX_SCREENSHOT_BYTES {
        return Err(too_big());
    }
    if !looks_like_jpeg(&bytes) {
        return Err(PictureError::Picture("the answer isn't a JPEG picture".into()));
    }
    Ok(bytes)
}

/// Releases per page of the browser's pre-release lookup, as on main.
const PRERELEASE_PAGE: usize = 30;

/// The body of one GitHub answer, or `None` when the repository has no such release (404).
/// `Err(Some(reset))` when rate-limited, `Err(None)` on other failures.
async fn release_answer(url: &str) -> Result<Option<String>, Option<i64>> {
    let window = web_sys::window().ok_or(None)?;
    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    init.set_mode(web_sys::RequestMode::Cors);
    let _guard = FetchGuard::attach(&init);
    let request = web_sys::Request::new_with_str_and_init(url, &init).map_err(|_| None)?;
    let _ = request.headers().set("Accept", "application/vnd.github+json");
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_request(&request)).await.map_err(|_| None)?.dyn_into().map_err(|_| None)?;
    match resp.status() {
        200 => {}
        404 => return Ok(None),
        403 | 429 => {
            let remaining = resp.headers().get("x-ratelimit-remaining").ok().flatten();
            let retry = resp.headers().get("retry-after").ok().flatten();
            if !shared_limit(resp.status(), remaining.as_deref(), retry.as_deref()) {
                return Err(None);
            }
            let reset = resp.headers().get("x-ratelimit-reset").ok().flatten().and_then(|r| r.parse().ok());
            return Err(Some(reset.unwrap_or(0)));
        }
        _ => return Err(None),
    }
    let text = JsFuture::from(resp.text().map_err(|_| None)?).await.map_err(|_| None)?.as_string().ok_or(None)?;
    Ok(Some(text))
}

/// How many entries GitHub returned on one list page, drafts included.
fn page_items(text: &str) -> Result<usize, Option<i64>> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| None)?;
    value.as_array().map(Vec::len).ok_or(None)
}

/// The latest release for an app, falling back to its former repository name if needed.
async fn latest_for_app(app: &'static catalog::CraftApp, pre: bool) -> Result<LatestRelease, Option<i64>> {
    let query = release::ReleaseQuery::for_app(app, app.repo);
    let result = latest(&query, pre).await;
    // No release under `repo`: its former name may have one (storytold/craft-launcher#1593).
    if let (Ok(LatestRelease::None), Some(former)) = (&result, query.former()) {
        return latest(&former, pre).await;
    }
    result
}

/// The latest release; `Err(Some(reset))` when rate-limited, `Err(None)` on other failures.
async fn latest(query: &release::ReleaseQuery, prereleases: bool) -> Result<LatestRelease, Option<i64>> {
    let repo = query.repo.as_str();
    if !prereleases {
        let Some(text) = release_answer(&format!("https://api.github.com/repos/{repo}/releases/latest")).await? else {
            return Ok(LatestRelease::None);
        };
        let found = release::parse_github_release(&text, repo).map_err(|_| None)?;
        if !release::ordinary_release_allowed(&found) {
            return Err(None);
        }
        return Ok(LatestRelease::Found(found));
    }
    // A page full of Nightlies is not "no release": keep looking, to the same bound the desktop
    // uses, so an ordinary release behind one cannot be reported as absence. An unfinished lookup
    // is an error, never `None`.
    for page in 1..=release::ORDINARY_PAGES {
        let url = if page == 1 {
            format!("https://api.github.com/repos/{repo}/releases?per_page={PRERELEASE_PAGE}")
        } else {
            format!("https://api.github.com/repos/{repo}/releases?per_page={PRERELEASE_PAGE}&page={page}")
        };
        let Some(text) = release_answer(&url).await? else {
            // A first page that is missing means the repository has no releases; a later page that
            // disappears leaves this lookup unfinished, which is an error, never "no release".
            return crate::missing_page(page);
        };
        if let Some(found) = release::parse_github_release_list(&text, repo, true).map_err(|_| None)? {
            // A Nightly is never an ordinary latest release, for any app.
            if !release::ordinary_release_allowed(&found) {
                return Err(None);
            }
            return Ok(LatestRelease::Found(found));
        }
        if page_items(&text)? < PRERELEASE_PAGE {
            return Ok(LatestRelease::None);
        }
    }
    Err(None)
}

/// The visitor's OS and CPU, as far as the browser says.
async fn visitor_platform() -> Option<(Os, Option<Arch>)> {
    let nav = web_sys::window()?.navigator();
    let ua = nav.user_agent().ok()?.to_lowercase();
    if ua.contains("iphone") || ua.contains("ipad") || (ua.contains("macintosh") && nav.max_touch_points() > 1) {
        return None;
    }
    let os = if ua.contains("windows") {
        Os::Windows
    } else if ua.contains("mac os") || ua.contains("macintosh") {
        Os::MacOs
    } else if ua.contains("freebsd") {
        Os::FreeBsd
    } else if ua.contains("linux") && !ua.contains("android") {
        Os::Linux
    } else {
        return None;
    };
    let arch = if ua.contains("aarch64") || ua.contains("arm64") || ua.contains("armv8") {
        Some(Arch::Arm64)
    } else if os == Os::MacOs {
        mac_arch_hint(&nav).await
    } else if ua.contains("riscv") {
        Some(Arch::Riscv64)
    } else {
        Some(Arch::X64)
    };
    Some((os, arch))
}

// Both Mac CPUs report "Intel Mac OS X" in reduced user agents.
async fn mac_arch_hint(nav: &web_sys::Navigator) -> Option<Arch> {
    let hints = js_sys::Reflect::get(nav, &"userAgentData".into()).ok()?;
    let get = js_sys::Reflect::get(&hints, &"getHighEntropyValues".into()).ok()?.dyn_into::<js_sys::Function>().ok()?;
    let request = get.call1(&hints, &js_sys::Array::of1(&"architecture".into())).ok()?.dyn_into::<js_sys::Promise>().ok()?;
    let values = JsFuture::from(request).await.ok()?;
    match js_sys::Reflect::get(&values, &"architecture".into()).ok()?.as_string()?.as_str() {
        "arm" | "arm64" | "aarch64" => Some(Arch::Arm64),
        "x86" | "x86_64" | "x64" => Some(Arch::X64),
        _ => None,
    }
}

impl Backend for WebBackend {
    fn send(&mut self, command: Command) {
        match command {
            Command::CheckForUpdates { .. } => self.check(),
            Command::FetchScreenshots { app } => self.fetch_screenshots(&app),
            Command::Configure(o) => {
                let changed = o.prereleases != self.prereleases;
                self.prereleases = o.prereleases;
                if changed {
                    self.check();
                }
            }
            _ => {}
        }
    }

    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: false, reveal_label: "", self_update: false, desktop_shortcuts: false }
    }

    fn platform(&self) -> Option<Platform> {
        let (os, arch) = self.visitor?;
        Some(Platform { os, arch: arch? })
    }

    fn manual_download_page(&self, release: &release::Release) -> Option<String> {
        (matches!(self.visitor, Some((Os::MacOs, None))) && release.assets.iter().any(|asset| asset.name.ends_with(".dmg")))
            .then(|| release.html_url.clone())
    }

    fn now(&self) -> i64 {
        (js_sys::Date::now() / 1000.0) as i64
    }
}
