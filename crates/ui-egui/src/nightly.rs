//! Pre-release discovery and consent. The same backend contract owns all side effects.

use artcraft_launcher_core::Platform;
use artcraft_launcher_core::protocol::{Backend, BackendOptions, Command, Event, JobPhase, LatestRelease, NightlyOperation, NightlyStatus};
use egui::{RichText, Ui};
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::app::{LauncherUi, UiAction};
use crate::model::AppEntry;
use crate::settings::Settings;
use crate::theme::Tokens;

/// Validated metadata from a well-formed nightly version (`X.Y.Z-nightly.YYYYMMDD.<run>.<attempt>.g<12hex>`).
///
/// Nightly tags encode a build calendar day, not a publication instant. Do not pass this
/// through `local_time`: changing time zones must never change a build's identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NightlyBuild {
    year: i64,
    month: u32,
    day: u32,
    /// 7-character short revision id (after the leading `g`), stored inline with no allocation.
    short_id: [u8; 7],
}

impl NightlyBuild {
    fn parse_version(version: &artcraft_launcher_core::version::Version) -> Option<Self> {
        let mut parts = version.pre.as_str().split('.');
        let (Some(channel), Some(date), Some(run), Some(attempt), Some(revision), None) =
            (parts.next(), parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        if channel != "nightly"
            || date.len() != 8
            || !date.bytes().all(|c| c.is_ascii_digit())
            || !run.parse::<u64>().is_ok_and(|n| n > 0)
            || !attempt.parse::<u64>().is_ok_and(|n| n > 0)
            || revision.len() != 13
            || !revision.starts_with('g')
            || !revision.get(1..)?.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return None;
        }
        let year: i64 = date.get(..4)?.parse().ok()?;
        let month: u32 = date.get(4..6)?.parse().ok()?;
        let day: u32 = date.get(6..)?.parse().ok()?;
        if year == 0 || !artcraft_launcher_core::time::is_valid_civil_date(year, month, day) {
            return None;
        }
        let short_id: [u8; 7] = revision.as_bytes().get(1..8)?.try_into().ok()?;
        Some(Self { year, month, day, short_id })
    }

    /// "ace4bfc": the build's short id, which a card shows in the app's colour. The word "Build"
    /// stays muted, as "Current Version" does on an Apps card (Jeremy, 05/12).
    fn short_id(&self) -> &str {
        std::str::from_utf8(&self.short_id).unwrap_or_default()
    }

    /// "Build ace4bfc": the part of the build line that names the build.
    fn name(&self) -> String {
        crate::i18n::fmt(tl!("Build {id}"), &[("id", self.short_id())])
    }
}

/// Parses an immutable release tag once into its semver version and optional nightly metadata.
fn parse_nightly_tag(tag: &str) -> (Option<artcraft_launcher_core::version::Version>, Option<NightlyBuild>) {
    let parsed = artcraft_launcher_core::version::parse(tag);
    let build = parsed.as_ref().and_then(NightlyBuild::parse_version);
    (parsed, build)
}

#[cfg(test)]
fn nightly_build_date(text: &str) -> Option<(i64, u32, u32)> {
    parse_nightly_tag(text).1.map(|build| (build.year, build.month, build.day))
}

/// "Nov 20, 2026 · Build ace4bfc": the tag's build day, written like every other date, then its
/// short revision. The build comes last so its id ends the line, where an Apps card has its
/// version (Jeremy, 05/12). None for a tag that is not a well-formed nightly.
#[cfg(test)]
fn nightly_build_label(version: &str) -> Option<String> {
    let build = parse_nightly_tag(version).1?;
    Some(format!("{} · {}", crate::views::civil_date_text(build.year, build.month, build.day), build.name()))
}

#[cfg(test)]
fn nightly_build_name(version: &str) -> Option<String> {
    parse_nightly_tag(version).1.map(|build| build.name())
}

#[cfg(test)]
fn nightly_build_id(version: &str) -> Option<String> {
    parse_nightly_tag(version).1.map(|build| build.short_id().to_owned())
}

/// What a card's bottom row shows: the build line, its full version for hover, and which
/// actions apply.
struct Footer {
    meta: String,
    /// The build's id inside `meta` (not the word "Build"), as a byte range of it.
    build: Option<std::ops::Range<usize>>,
    full: Option<String>,
    can_install: bool,
    installed: bool,
}

/// The width a list row's actions take at their natural size, each with the `gap` before it.
fn list_actions_width(ui: &Ui, offer_install: bool, installed: bool, gap: f32) -> f32 {
    use crate::widgets::button_width;
    let install = if installed { tl!("Update") } else { tl!("Install") };
    [offer_install.then(|| button_width(ui, install, 0.0)), installed.then(|| button_width(ui, tl!("Open"), 0.0))]
        .into_iter()
        .flatten()
        .map(|width| width + gap)
        .sum()
}

/// The Nightly table's headings, in the heading row `head`. `version` is where a row's build line
/// starts. Each heading has a slot of its own and is cut short inside it, so two never share
/// space and none widens the table: the first ends before `version`, the last (the actions) takes
/// its own width at the right, up to half of what follows `version`, and the middle one has what
/// is left between them. With `stacked` rows no column lines up under the last two, so the first
/// heading stands alone.
fn table_headings(ui: &mut Ui, head: egui::Rect, version: f32, stacked: bool, labels: [&str; 3]) {
    const GAP: f32 = 14.0;
    let color = Tokens::get(ui.ctx()).table_heading();
    let mut place = |label: &str, from: f32, to: f32, at_right: bool| -> Option<egui::Rect> {
        let slot = egui::Rect::from_x_y_ranges(from..=to, head.y_range());
        if slot.width() <= 0.0 {
            return None;
        }
        let layout = if at_right { egui::Layout::right_to_left(egui::Align::Center) } else { egui::Layout::left_to_right(egui::Align::Center) };
        let mut column = ui.new_child(egui::UiBuilder::new().id_salt(("nightly-heading", label)).max_rect(slot).layout(layout));
        Some(crate::widgets::hud_elided(&mut column, label, color, slot.width()).rect)
    };
    let [app, build, actions] = labels;
    if stacked {
        place(app, head.left(), head.right(), false);
        return;
    }
    place(app, head.left(), version - GAP, false);
    let actions_left = place(actions, version + (head.right() - version) / 2.0, head.right(), true).map_or(head.right(), |rect| rect.left());
    place(build, version, actions_left - GAP, false);
}

/// The width a card's build line needs to show all of its text.
fn build_line_width(ui: &Ui, footer: &Footer, tokens: &Tokens) -> f32 {
    ui.painter().layout_no_wrap(footer.meta.clone(), build_line_font(ui), tokens.muted).size().x.ceil()
}

/// The build line's type: the strip's on a Classic card, as written, so the build's id stays exact.
fn build_line_font(ui: &Ui) -> egui::FontId {
    if crate::card_type::is_classic(ui) {
        egui::FontId::new(crate::theme::HUD_SIZE, crate::card_type::label(ui).0)
    } else {
        egui::FontId::proportional(12.0)
    }
}

/// The build line, starting at the left of a `size` slot and cut short when it does not fit. With
/// a full version to show it is a Tab stop, and shows that version on hover or focus.
///
/// `ink`: the colour for the build's name, as an Apps card colours its version; None leaves the
/// whole line muted.
fn build_line(ui: &mut Ui, footer: &Footer, tokens: &Tokens, size: egui::Vec2, ink: Option<egui::Color32>) {
    let text: egui::WidgetText = match (ink, &footer.build) {
        (Some(ink), Some(build)) => crate::card_parts::two_tone(&footer.meta, build.clone(), ink, tokens.muted, build_line_font(ui)).into(),
        _ => RichText::new(footer.meta.as_str()).font(build_line_font(ui)).color(tokens.muted).into(),
    };
    // Left to right inside its room, so the text starts at the slot's left edge. `add_sized`
    // centred it, which left the build line floating mid-card (Jeremy, 05/12).
    let label = ui
        .allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(size);
            ui.add(
                egui::Label::new(text)
                    .truncate()
                    // A Tab stop only when there is a full version to show, so the keyboard reaches it too.
                    .sense(if footer.full.is_some() { egui::Sense::focusable_noninteractive() } else { egui::Sense::hover() }),
            )
        })
        .inner;
    if let Some(full) = &footer.full {
        // The short build id is for reading; the full version stays one hover, or one Tab, away.
        if label.has_focus() {
            crate::widgets::paint_focus_ring(ui, label.rect, tokens);
            label.show_tooltip_text(full.as_str());
        }
        label.on_hover_text(full);
    }
}

/// A card's build line (`meta`) and the byte range of its highlighted build id (`build`), built
/// from an optional state ("Last seen") and an already-parsed [`NightlyBuild`]. No download size
/// and no lifetime download total: Nightly does not need them (Jeremy, 04/12 and 05/12).
fn build_meta_and_highlight(state: Option<&str>, full: Option<&str>, parsed: Option<NightlyBuild>) -> (String, Option<std::ops::Range<usize>>) {
    const SEP: &str = " · ";
    let Some(full) = full else {
        return (state.unwrap_or_default().to_owned(), None);
    };
    match parsed {
        Some(build) => {
            let date = crate::views::civil_date_text(build.year, build.month, build.day);
            let name = build.name();
            let mut meta = String::with_capacity(state.map_or(0, |s| s.len() + SEP.len()) + date.len() + SEP.len() + name.len());
            if let Some(state) = state {
                meta.push_str(state);
                meta.push_str(SEP);
            }
            meta.push_str(&date);
            meta.push_str(SEP);
            let name_start = meta.len();
            meta.push_str(&name);
            let short_id = build.short_id();
            let highlight = name.find(short_id).map(|offset| {
                let at = name_start + offset;
                at..at + short_id.len()
            });
            (meta, highlight)
        }
        None => {
            let mut meta = String::with_capacity(state.map_or(0, |s| s.len() + SEP.len()) + full.len());
            if let Some(state) = state {
                meta.push_str(state);
                meta.push_str(SEP);
            }
            let start = meta.len();
            meta.push_str(full);
            (meta, Some(start..start + full.len()))
        }
    }
}

/// Builds a card's footer metadata, install eligibility, and blocked flag while parsing the
/// release tag at most once per card draw.
fn nightly_card_footer(entry: &AppEntry, status: Option<&NightlyStatus>, enabled: bool, now: i64) -> (Footer, bool) {
    let needs_verification = status.and_then(|status| status.current_verified_at(now)).is_none();
    let verification_held = status.and_then(|status| status.verification_retry_at).is_some_and(|until| now < until);
    let latest_tag = match &entry.latest {
        Some(LatestRelease::Found(release)) => Some(release.tag.as_str()),
        _ => None,
    };
    let installed_version = entry.installed.as_ref().and_then(|copy| copy.version.as_ref());
    let installed = entry.installed.is_some();
    let maybe_can_install = enabled && latest_tag.is_some() && entry.installable == Some(true) && !needs_verification && !verification_held;
    let needs_latest = (enabled && !installed) || maybe_can_install;
    let (parsed_latest, latest_build) = needs_latest.then_some(latest_tag).flatten().map(parse_nightly_tag).unwrap_or((None, None));
    let can_install = maybe_can_install && nightly_update_available_parsed(installed_version, parsed_latest.as_ref(), latest_build) != Some(false);
    let show_candidate = enabled && (!installed || can_install) && latest_tag.is_some();
    let blocked = !installed && !can_install && !needs_verification && !verification_held && show_candidate;
    let (state, full, build_info) = if show_candidate {
        let state = (!installed && !can_install).then_some(tl!("Last seen"));
        let full = parsed_latest.as_ref().map_or_else(|| latest_tag.unwrap_or_default().to_owned(), ToString::to_string);
        (state, Some(full), latest_build)
    } else if let Some(installed) = installed_version {
        (None, Some(installed.to_string()), NightlyBuild::parse_version(installed))
    } else {
        (None, None, None)
    };
    let (meta, build) = build_meta_and_highlight(state, full.as_deref(), build_info);
    (Footer { meta, build, full, can_install, installed }, blocked)
}

#[cfg(test)]
fn build_meta(state: Option<&str>, version: Option<&str>) -> String {
    let parsed = version.and_then(|v| parse_nightly_tag(v).1);
    build_meta_and_highlight(state, version, parsed).0
}

#[cfg(test)]
fn nightly_release_version(entry: &AppEntry) -> Option<String> {
    let Some(LatestRelease::Found(release)) = &entry.latest else { return None };
    // The immutable tag is authoritative; a cached parsed field is only a convenience.
    Some(artcraft_launcher_core::version::parse(&release.tag).map_or_else(|| release.tag.clone(), |version| version.to_string()))
}

/// The card's caption and progress for a running Nightly job, in the same words as other jobs.
fn nightly_job_progress(phase: JobPhase) -> (Option<f32>, String) {
    match phase {
        JobPhase::Downloading { done, total } if total > 0 => (
            Some(done as f32 / total as f32),
            crate::fmt(
                tl!("Downloading {done} of {total}"),
                &[("done", &crate::widgets::human_bytes(done)), ("total", &crate::widgets::human_bytes(total))],
            ),
        ),
        JobPhase::Downloading { .. } | JobPhase::Reconnecting { .. } => (None, tl!("Downloading…").to_string()),
        JobPhase::Verifying => (None, tl!("Verifying…").to_string()),
        JobPhase::Queued => (None, tl!("Waiting for another download…").to_string()),
        JobPhase::Waiting => (None, tl!("Waiting for other installs…").to_string()),
        JobPhase::Installing => (None, tl!("Installing…").to_string()),
        JobPhase::Removing => (None, tl!("Removing…").to_string()),
        JobPhase::Moving => (None, tl!("Moving…").to_string()),
    }
}

/// The line the Developer Builds page shows while a catalog hold (a server backoff or the ArtCraft
/// throttle) is holding the next check back. Developer Builds discovery never asks GitHub, so it
/// uses the stable page's neutral short wording. `None` when there is no hold in the future.
fn held_back_line(until: Option<i64>, now: i64) -> Option<String> {
    use crate::i18n::fmt;
    let until = until.filter(|until| *until > now)?;
    let (hour, minute) = crate::local_time::clock(until);
    Some(fmt(tl!("Next check at {time}"), &[("time", &format!("{hour:02}:{minute:02}"))]))
}

fn nightly_ago(at: i64, now: i64) -> String {
    use crate::i18n::tn;
    use artcraft_launcher_core::time::{TimeAgo, ago_kind};
    match ago_kind(at, now) {
        TimeAgo::JustNow => tl!("just now").into(),
        TimeAgo::Minutes(n) => tn(n, "{n} min ago", "{n} min ago"),
        TimeAgo::Hours(n) => tn(n, "{n} h ago", "{n} h ago"),
        TimeAgo::Yesterday => tl!("yesterday").into(),
        TimeAgo::Days(n) => tn(n, "{n} day ago", "{n} days ago"),
        TimeAgo::Date(at) => crate::views::date_text(at),
    }
}

fn retry_line(retry_at: Option<i64>, now: i64) -> Option<String> {
    let at = retry_at.filter(|at| *at > now)?;
    let minutes = at.saturating_sub(now).saturating_add(59) / 60;
    Some(crate::fmt(tl!("Retry available in {minutes} min"), &[("minutes", &minutes.to_string())]))
}

fn is_no_candidate_error(why: &str) -> bool {
    why.contains("no current candidate")
}

fn check_problem(entry: &AppEntry, status: &NightlyStatus, now: i64, tokens: &Tokens) -> Option<(&'static str, egui::Color32)> {
    // A build's descriptor wait is why its Install is held; Check details shows until when.
    if status.message.is_some()
        || matches!(entry.latest, Some(LatestRelease::Failed(_)))
        || status.verification_retry_at.is_some_and(|until| now < until)
    {
        return Some((tl!("Couldn’t verify the latest build."), tokens.bad));
    }
    if status.current_verified_at(now).is_none() {
        return if status.verified_at.is_some() {
            Some((tl!("Build info is outdated."), tokens.warn))
        } else {
            status.attempted_at.map(|_| (tl!("No verified build information."), tokens.muted))
        };
    }
    match &entry.latest {
        Some(LatestRelease::Found(_)) if entry.installable != Some(true) && !nightly_install_is_redundant(entry) => {
            Some((tl!("This build can’t be installed."), tokens.warn))
        }
        None => Some((tl!("No verified build information."), tokens.muted)),
        _ => None,
    }
}

fn nightly_check_details_id() -> egui::Id {
    egui::Id::unique("nightly-check-details-popup")
}

fn scroll_check_details(ui: &Ui, trigger: &egui::Response, line: f32, page: f32) {
    ui.memory_mut(|memory| {
        memory.set_focus_lock_filter(trigger.id, egui::EventFilter { vertical_arrows: true, ..Default::default() });
    });
    let delta = ui.input_mut(|input| {
        let mut delta = 0.0;
        for (key, distance) in [(egui::Key::ArrowUp, line), (egui::Key::ArrowDown, -line), (egui::Key::PageUp, page), (egui::Key::PageDown, -page)] {
            if input.consume_key(egui::Modifiers::NONE, key) {
                delta += distance;
            }
        }
        delta
    });
    if delta != 0.0 {
        ui.scroll_with_delta_animation(egui::vec2(0.0, delta), egui::style::ScrollAnimation::none());
    }
}

fn nightly_status_times(ui: &mut Ui, status: &NightlyStatus, now: i64) {
    let time = |ui: &mut Ui, template, at| {
        let text = crate::fmt(template, &[("ago", &nightly_ago(at, now))]);
        let style = RichText::new(text).small().monospace().color(Tokens::get(ui.ctx()).muted);
        ui.add(egui::Label::new(style).wrap());
    };
    if let Some(at) = status.verified_at {
        time(ui, tl!("Last verified: {ago}"), at);
    }
    if let Some(at) = status.attempted_at.filter(|at| Some(*at) != status.verified_at) {
        time(ui, tl!("Last attempt: {ago}"), at);
    }
    if let Some(line) = retry_line(status.retry_at.into_iter().chain(status.verification_retry_at).max(), now) {
        ui.add(egui::Label::new(line).wrap());
    }
}

// Compare the immutable tag, not the cached parsed version. An unknown build is
// neither a known redundant install nor a proven upgrade.
fn nightly_update_available_parsed(
    installed: Option<&artcraft_launcher_core::version::Version>,
    latest: Option<&artcraft_launcher_core::version::Version>,
    latest_build: Option<NightlyBuild>,
) -> Option<bool> {
    let installed = installed?;
    let latest = latest?;
    latest_build?;
    NightlyBuild::parse_version(installed)?;
    Some(artcraft_launcher_core::version::is_update(latest, installed))
}

fn nightly_update_available(entry: &AppEntry) -> Option<bool> {
    let installed = entry.installed.as_ref()?.version.as_ref()?;
    let Some(LatestRelease::Found(release)) = &entry.latest else { return None };
    let (latest, latest_build) = parse_nightly_tag(&release.tag);
    nightly_update_available_parsed(Some(installed), latest.as_ref(), latest_build)
}

fn nightly_install_is_redundant(entry: &AppEntry) -> bool {
    nightly_update_available(entry) == Some(false)
}

fn nightly_failure(app: &str, reason: &str, template: &str) -> String {
    let name = artcraft_launcher_core::CraftApp::by_id(app).map_or(app, |app| app.name);
    crate::fmt(template, &[("app", name), ("reason", &crate::i18n::msg(reason))])
}

pub(crate) struct NightlyState {
    backend: Option<Box<dyn Backend>>,
    /// Whether the Nightly backend has been requested from the stable backend yet.
    initialized: bool,
    /// New builds can be discovered and installed here: the platform's signing trust is
    /// configured. Copies already installed are managed either way.
    available: bool,
    pub active: bool,
    pub consent_open: bool,
    consent_focus: bool,
    return_focus: Option<egui::Id>,
    return_settings: bool,
    pub(crate) focus_tab: bool,
    pub entries: Vec<Arc<AppEntry>>,
    options: Option<BackendOptions>,
    checked_at: Option<i64>,
    /// When the launcher's own GitHub budget will let the next sweep ask again, from the backend's
    /// `CheckFinished`. The page says it is waiting for GitHub instead of reporting "nothing found".
    held_back_until: Option<i64>,
    attempted_at: Option<i64>,
    // Request throttling is not evidence that Native actually attempted a lookup.
    requested_at: Option<i64>,
    statuses: BTreeMap<String, NightlyStatus>,
    checking: bool,
    catalog_refresh_pending: bool,
    catalog_added_apps: Vec<&'static str>,
    // Only live check failures, never replayed statuses, should raise a toast.
    // Keep per-app failures until CheckFinished so an unreleased app's "no current candidate"
    // error can be suppressed when other apps in the same signed catalog loaded cleanly.
    check_failures: Vec<(String, String)>,
    storage_notices: Vec<(String, String)>,
    scheduling_error: Option<(String, String)>,
    uninstall: Option<String>,
    uninstall_focus: bool,
}

impl NightlyState {
    pub fn new(backend: Option<Box<dyn Backend>>, platform: Option<Platform>) -> Self {
        // Without a nightly context the page already says installation is unavailable.
        let available = backend.as_ref().is_none_or(|backend| backend.nightly_available());
        Self::with_state(backend, available, true, platform)
    }

    /// Builds Nightly UI state without constructing the separate Nightly backend yet.
    /// `LauncherUi::ensure_nightly_backend` attaches the real context on first demand.
    pub fn deferred(available: bool, platform: Option<Platform>) -> Self {
        Self::with_state(None, available, false, platform)
    }

    fn with_state(backend: Option<Box<dyn Backend>>, available: bool, initialized: bool, platform: Option<Platform>) -> Self {
        Self {
            backend,
            initialized,
            available,
            active: false,
            consent_open: false,
            consent_focus: false,
            return_focus: None,
            return_settings: false,
            focus_tab: false,
            entries: artcraft_launcher_core::hosted_catalog::apps()
                .iter()
                .filter(|app| app.has_separate_nightly_channel() && platform.is_none_or(|p| app.runs_on(p.os)))
                .map(|app| Arc::new(AppEntry::new(app)))
                .collect(),
            options: None,
            checked_at: None,
            held_back_until: None,
            attempted_at: None,
            requested_at: None,
            statuses: BTreeMap::new(),
            checking: false,
            catalog_refresh_pending: false,
            catalog_added_apps: Vec::new(),
            check_failures: Vec::new(),
            storage_notices: Vec::new(),
            scheduling_error: None,
            uninstall: None,
            uninstall_focus: false,
        }
    }

    fn entry_mut(&mut self, id: &str) -> Option<&mut AppEntry> {
        self.entries.iter_mut().find(|entry| entry.app.id == id).map(Arc::make_mut)
    }

    /// Whether the separate Nightly backend has already been created (or injected by a test).
    pub(crate) fn is_initialized(&self) -> bool {
        self.initialized || self.backend.is_some()
    }

    /// Attaches the lazily created Nightly backend and refreshes availability from it.
    pub(crate) fn attach_backend(&mut self, backend: Option<Box<dyn Backend>>) {
        self.available = backend.as_ref().is_none_or(|backend| backend.nightly_available());
        self.backend = backend;
        self.initialized = true;
        self.options = None;
    }

    pub(crate) fn set_available(&mut self, available: bool) {
        self.available = available;
    }

    /// Brings Nightly's roster in step after `hosted_catalog` activates a newer signed catalog.
    /// Existing entries keep their detected/latest/job state; newly added official apps trigger
    /// detection and a follow-up check (or replay once any in-flight check finishes) so their
    /// cards appear without restarting or waiting for the next hourly sweep.
    pub fn sync_catalog(&mut self, platform: Option<Platform>, settings: &Settings) {
        let catalog = artcraft_launcher_core::hosted_catalog::apps();
        let mut added = false;
        for app in catalog.iter().filter(|app| app.has_separate_nightly_channel() && platform.is_none_or(|p| app.runs_on(p.os))) {
            if let Some(entry) = self.entry_mut(app.id) {
                entry.app = app;
            } else {
                self.entries.push(Arc::new(AppEntry::new(app)));
                if !self.catalog_added_apps.contains(&app.id) {
                    self.catalog_added_apps.push(app.id);
                }
                added = true;
            }
        }
        self.entries.sort_by_key(|entry| catalog.iter().position(|app| app.id == entry.app.id));
        if !added {
            return;
        }
        self.catalog_refresh_pending = true;
        if self.backend.is_none() {
            return;
        }
        self.configure(settings);
        let Some(backend) = &mut self.backend else { return };
        backend.send(Command::Detect);
        if self.available && settings.nightly_enabled && !self.checking {
            self.catalog_refresh_pending = false;
            self.requested_at = Some(backend.now());
            backend.send(Command::CheckForUpdates { force: false });
        }
    }

    // Initial discovery lives only in Settings. Retained installations keep a management
    // destination after switching off; hiding it would strand Open/Reveal/Uninstall.
    fn destination_visible(&self, enabled: bool) -> bool {
        // Errors, including unusable Pre-Release storage, never stand in for consent; once
        // consent is given the page shows them as scoped errors.
        self.discovering(enabled) || self.entries.iter().any(|entry| entry.installed.is_some())
    }

    /// Whether new builds are looked for and offered: consent, on a platform that can verify them.
    fn discovering(&self, enabled: bool) -> bool {
        enabled && self.available
    }

    /// Whether Nightly runs background discovery checks that need periodic ticks.
    pub(crate) fn has_scheduled_checks(&self, settings: &Settings) -> bool {
        self.backend.is_some() && self.discovering(settings.nightly_enabled)
    }

    pub(crate) fn available(&self) -> bool {
        self.available
    }

    /// The "Uninstall developer build?" prompt is open.
    pub(crate) fn uninstall_open(&self) -> bool {
        self.uninstall.is_some()
    }

    pub fn busy(&self) -> bool {
        self.backend.as_ref().is_some_and(|backend| backend.has_active_jobs()) || self.entries.iter().any(|entry| entry.job.is_some())
    }

    pub(crate) fn entry_visible(entry: &AppEntry, enabled: bool) -> bool {
        entry.installed.is_some() || entry.job.is_some() || (enabled && matches!(&entry.latest, Some(LatestRelease::Found(_))))
    }

    /// Whether the signed catalog responded cleanly for at least one app right now.
    fn catalog_has_fresh_entry(&self, now: i64) -> bool {
        self.entries.iter().any(|entry| {
            matches!(entry.latest, Some(LatestRelease::Found(_) | LatestRelease::None))
                && self.statuses.get(entry.app.id).and_then(|status| status.current_verified_at(now)).is_some()
        })
    }

    /// An unreleased app with no installed copy, no active job, and no catalog entry yet
    /// returns the generic "no current candidate" indeterminate error while other apps in
    /// the same signed catalog load cleanly. Treat it as quietly absent rather than a failure.
    fn is_hidden_uncatalogued(&self, entry: &AppEntry, now: i64) -> bool {
        if entry.installed.is_some() || entry.job.is_some() || matches!(entry.latest, Some(LatestRelease::Found(_))) {
            return false;
        }
        if !self.catalog_has_fresh_entry(now) {
            return false;
        }
        let Some(status) = self.statuses.get(entry.app.id) else {
            return false;
        };
        if status.retry_at.is_some_and(|until| now < until) || status.verification_retry_at.is_some_and(|until| now < until) {
            return false;
        }
        matches!(&entry.latest, Some(LatestRelease::Failed(why)) if is_no_candidate_error(why))
            || (entry.latest.is_none() && status.message.as_deref().is_some_and(is_no_candidate_error))
    }

    fn take_check_failure_toast(&mut self, at: i64, enabled: bool) -> Option<String> {
        let failures = std::mem::take(&mut self.check_failures);
        if !enabled {
            return None;
        }
        let now = self.backend.as_ref().map_or(at, |backend| backend.now());
        let (app, why) = failures
            .into_iter()
            .find(|(app, _)| self.entries.iter().find(|entry| entry.app.id == app).is_none_or(|entry| !self.is_hidden_uncatalogued(entry, now)))?;
        Some(nightly_failure(&app, &why, tl!("Couldn’t check {app} for updates: {reason}")))
    }

    fn can_install_precheck(&self, entry: &AppEntry, enabled: bool, now: i64) -> bool {
        let status = enabled.then(|| self.statuses.get(entry.app.id)).flatten();
        // A date, cached result or retained copy is not an installation capability.
        // The existing UI offer gate is unchanged and Native still revalidates.
        let needs_verification = status.and_then(|status| status.current_verified_at(now)).is_none();
        // A descriptor wait holds Install by this clock until it ends; Native's eligibility stays the
        // package answer, so Install returns at the deadline without another event.
        let verification_held = status.and_then(|status| status.verification_retry_at).is_some_and(|until| now < until);
        enabled
            && entry.installable == Some(true)
            && matches!(entry.latest, Some(LatestRelease::Found(_)))
            && !needs_verification
            && !verification_held
    }

    pub(crate) fn can_install(&self, entry: &AppEntry, enabled: bool, now: i64) -> bool {
        self.can_install_precheck(entry, enabled, now) && !nightly_install_is_redundant(entry)
    }

    /// Installed developer builds that are currently eligible to update automatically.
    pub(crate) fn auto_update_candidates(&self, settings: &Settings) -> Vec<(String, artcraft_launcher_core::Release)> {
        let Some(backend) = self.backend.as_ref() else { return Vec::new() };
        let enabled = self.discovering(settings.nightly_enabled);
        if !enabled {
            return Vec::new();
        }
        let now = backend.now();
        self.entries
            .iter()
            .filter(|entry| {
                entry.job.is_none()
                    && self.uninstall.as_deref() != Some(entry.app.id)
                    && self.can_install_precheck(entry, enabled, now)
                    && nightly_update_available(entry) == Some(true)
            })
            .filter_map(|entry| {
                let Some(LatestRelease::Found(offer)) = &entry.latest else { return None };
                Some((entry.app.id.to_string(), offer.clone()))
            })
            .collect()
    }

    pub fn configure(&mut self, settings: &Settings) {
        let options = BackendOptions {
            kinds: settings.nightly_preferred_kinds(),
            nightly_enabled: self.discovering(settings.nightly_enabled),
            simultaneous_downloads: settings.simultaneous_downloads,
            ..Default::default()
        };
        let Some(backend) = &mut self.backend else { return };
        if self.options.as_ref() != Some(&options) {
            backend.send(Command::Configure(options.clone()));
            self.options = Some(options);
        }
    }

    pub fn send(&mut self, command: Command, enabled: bool) {
        if !self.discovering(enabled)
            && matches!(
                &command,
                Command::Install { .. }
                    | Command::InstallOffer { .. }
                    | Command::InstallChosen { .. }
                    | Command::InstallAll { .. }
                    | Command::Replace { .. }
                    | Command::CheckForUpdates { .. }
            )
        {
            return; // Consent is not inferred from installed copies or from an old pending click.
        }
        if let Some(backend) = &mut self.backend {
            if matches!(&command, Command::CheckForUpdates { .. }) {
                self.requested_at = Some(backend.now());
            }
            backend.send(command);
        }
    }

    pub fn logic(&mut self, settings: &Settings) -> Vec<String> {
        let mut failure_toasts = Vec::new();
        self.configure(settings);
        let events = self.backend.as_mut().map_or_else(Vec::new, |backend| backend.poll());
        for event in events {
            match event {
                Event::CheckStarted => {
                    self.checking = true;
                    self.check_failures.clear();
                    self.held_back_until = None;
                }
                Event::CheckFinished { at, rate_limited_until, .. } => {
                    if let Some(failure) = self.take_check_failure_toast(at, settings.nightly_enabled) {
                        failure_toasts.push(failure);
                    }
                    self.checking = false;
                    // Only a launcher-budget hold is worth saying out loud on this page: a server's
                    // own backoff arrives through each app's status.
                    self.held_back_until = rate_limited_until;
                    // If a pre-catalog sweep was already in flight on the backend when CatalogUpdated
                    // arrived (before CheckStarted reached the UI), our immediate CheckForUpdates
                    // was coalesced into it. Ask once more now that the sweep has ended.
                    if !self.catalog_added_apps.is_empty() {
                        self.catalog_added_apps.clear();
                        self.catalog_refresh_pending = true;
                    }
                }
                Event::NightlyStatus { app, mut status } if self.entries.iter().any(|entry| entry.app.id == app) => {
                    if status.attempted_at.is_some() || status.verified_at.is_some() || status.retry_at.is_some() || status.message.is_some() {
                        self.catalog_added_apps.retain(|id| *id != app);
                    }
                    status.message = status.message.map(|message| message.chars().take(512).collect());
                    self.statuses.insert(app, status);
                    self.attempted_at = self.statuses.values().filter_map(|status| status.attempted_at).max();
                    self.checked_at = self.statuses.values().filter_map(|status| status.verified_at).max();
                }
                Event::Latest { app, mut latest, from } => {
                    // An in-flight check can finish after consent is withdrawn. It must not
                    // create discoveries or replace the retained local-management presentation.
                    if self.available
                        && settings.nightly_enabled
                        && let Some(entry) = self.entries.iter_mut().find(|e| e.app.id == app)
                    {
                        let entry = Arc::make_mut(entry);
                        if let LatestRelease::Failed(why) = &mut latest {
                            *why = why.chars().take(512).collect();
                            if self.checking && !self.check_failures.iter().any(|(failed_app, _)| failed_app == &app) {
                                self.check_failures.push((app.clone(), why.clone()));
                            }
                            let status = self.statuses.entry(app).or_default();
                            status.stale = true;
                            status.message = Some(why.clone());
                            entry.installable = Some(false);
                        }
                        if !(matches!(latest, LatestRelease::Failed(_)) && matches!(entry.latest, Some(LatestRelease::Found(_)))) {
                            entry.latest = Some(latest);
                            entry.origin = Some(from);
                        }
                    }
                }
                Event::Detected { app, installed } => {
                    if let Some(entry) = self.entry_mut(&app) {
                        entry.installed = installed;
                        entry.detected = true;
                    }
                }
                Event::Installable { app, installable } => {
                    let eligible = self.available && settings.nightly_enabled && installable;
                    if let Some(entry) = self.entry_mut(&app) {
                        entry.installable = Some(eligible);
                    }
                }
                Event::Progress { app, phase } => {
                    if let Some(entry) = self.entry_mut(&app) {
                        entry.job = Some(phase);
                    }
                }
                Event::NightlyJobFinished { app, operation, result } => {
                    // Reserved completions are queued before the next job can report progress.
                    // Open never reports a phase of its own.
                    if operation != NightlyOperation::Open
                        && let Some(entry) = self.entry_mut(&app)
                    {
                        entry.job = None;
                    }
                    if let Err(why) = result {
                        failure_toasts.push(nightly_job_failure(&app, operation, &why));
                    }
                }
                Event::NightlyJobRefused { app, operation, error } => {
                    failure_toasts.push(nightly_job_failure(&app, operation, &error));
                }
                Event::NightlyRevealFailed { app, error } => {
                    failure_toasts.push(nightly_failure(&app, &error, tl!("Couldn’t show the {app} developer build: {reason}")));
                }
                Event::NightlyScheduling { app, result } => {
                    self.scheduling_error = result.err().map(|why| (app, why));
                }
                // Local storage refusals do not recover just because discovery works again.
                Event::Notice { app, result: Err(why) } if !self.storage_notices.iter().any(|(old_app, old)| *old_app == app && *old == why) => {
                    self.storage_notices.push((app, why));
                    if self.storage_notices.len() > 4 {
                        self.storage_notices.remove(0);
                    }
                }
                _ => {}
            }
        }
        let Some(backend) = &mut self.backend else { return failure_toasts };
        // Nightly asks on its own hourly clock, independent of Stable's preference; the backend
        // decides which apps are due. Poll persisted metadata before requesting work; Native remains
        // the final gate, including the budget, server backoff and manual request coalescing.
        let now = backend.now();
        // Like Native, treat an attempt in the future after clock rollback as stale.
        let hourly_due = self.attempted_at.is_none_or(|at| now < at || now.saturating_sub(at) >= 60 * 60);
        // A hold the launcher's own budget imposed decides the next check by itself: while it runs,
        // nothing is asked even if the hourly gate would say yes; once it passes, ask at once rather
        // than wait out the hour of a sweep that never ran. Consent, coalescing and server backoff
        // still guard the request. A sweep that completed without a hold keeps the hourly gate.
        // A signed offer or omission that expired after its last check is revalidated without
        // waiting out the hour, by Native's own rule: only once its last attempt is a minute old,
        // and only until an attempt lands after the expiry. A catalog hold still decides first.
        let expiry_due = self.statuses.values().any(|status| {
            status.valid_until.is_some_and(|until| now > until && status.attempted_at.is_none_or(|at| at <= until && now.saturating_sub(at) >= 60))
        });
        let due = match self.held_back_until {
            Some(until) => now >= until,
            None => hourly_due || expiry_due,
        };
        // Unacknowledged requests are coalesced briefly, not treated as actual attempts.
        // A future request permits one replacement, which resets this baseline to now.
        let request_allowed = self.requested_at.is_none_or(|at| now < at || now.saturating_sub(at) >= 60);
        let retry_allowed = self.statuses.values().all(|status| status.retry_at.is_none_or(|at| now >= at));
        let scheduled = due && request_allowed && retry_allowed;
        if self.available && settings.nightly_enabled && !self.checking && (self.catalog_refresh_pending || scheduled) {
            self.catalog_refresh_pending = false;
            // A request is not a successful verification, including when Native coalesces it.
            self.requested_at = Some(now);
            if scheduled {
                // The hold has been answered: a fresh hold, if any, arrives with the next CheckFinished.
                self.held_back_until = None;
            }
            backend.send(Command::CheckForUpdates { force: false });
        }
        failure_toasts
    }
}

fn nightly_job_failure(app: &str, operation: NightlyOperation, why: &str) -> String {
    let label = match operation {
        NightlyOperation::Open => tl!("Couldn’t open the {app} developer build: {reason}"),
        NightlyOperation::Install => tl!("Couldn’t finish installing the {app} developer build: {reason}"),
        NightlyOperation::Uninstall => tl!("Couldn’t finish uninstalling the {app} developer build: {reason}"),
    };
    nightly_failure(app, why, label)
}

impl LauncherUi {
    pub(crate) fn open_nightly_consent(&mut self, return_focus: egui::Id) {
        self.nightly.consent_open = true;
        self.nightly.consent_focus = true;
        self.nightly.return_focus = Some(return_focus);
        self.nightly.return_settings = matches!(self.dialog, Some(crate::app::Dialog::Settings));
    }

    /// Whether the Nightly tab belongs in the top bar.
    /// Clearing stale active state here also handles removal of the final retained copy.
    pub(crate) fn nightly_tab_visible(&mut self) -> bool {
        if self.settings.nightly_enabled {
            self.ensure_nightly_backend();
        }
        if !self.nightly.destination_visible(self.settings.nightly_enabled) {
            self.nightly.active = false;
            self.nightly.focus_tab = false;
            return false;
        }
        true
    }

    /// The page has no title, only a toolbar laid out like the Apps page's: Sort on the left; on
    /// the right the view button at the far edge, then refresh and Nightly settings. The channel
    /// warning lives in Settings beside the switch that turns it on or off (Jeremy, 04/12).
    pub(crate) fn nightly_toolbar(&mut self, ui: &mut Ui) {
        let discovering = self.nightly.discovering(self.settings.nightly_enabled);
        let now = self.nightly.backend.as_ref().map_or(0, |backend| backend.now());
        let retry_allowed = self.nightly.statuses.values().all(|status| status.retry_at.is_none_or(|at| now >= at));
        let update_count = if discovering { self.nightly_update_count(now) } else { 0 };
        let mut second_row = false;
        ui.horizontal(|ui| {
            // No column headers in the Nightly list, so Sort stays in both views.
            self.sort_picker(ui);
            // What the right-hand group needs: the view button (36), 12 px, refresh (36) with
            // Update all (104) joined to it, and Nightly settings. Where the rail has no room for
            // it beside Sort, Nightly settings and Update all take a second row at the right, as
            // Update all does on Apps (`views::toolbar_compact_row`); the view button and refresh
            // stay.
            let gap = ui.spacing().item_spacing.x;
            let check = if discovering { 36.0 + if update_count == 0 { 0.0 } else { 104.0 } + gap } else { 0.0 };
            let needed = 36.0 + 12.0 + check + crate::widgets::button_width(ui, tl!("Nightly settings"), 0.0);
            second_row = ui.available_width() < needed;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Same place and spacing as on Apps (`views::toolbar_row`).
                self.view_menu(ui);
                ui.add_space((12.0 - ui.spacing().item_spacing.x).max(0.0));
                if discovering {
                    // Refresh with Update all joined to it, as on Apps (`views::toolbar_row`).
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let busy = self.nightly.checking;
                        let check = ui.add_enabled_ui(retry_allowed, |ui| crate::bar::refresh_button(ui, tl!("Check for updates"), busy)).inner;
                        if check.clicked() {
                            self.act(UiAction::NightlyCommand(Command::CheckForUpdates { force: true }));
                        }
                        if update_count > 0 && !second_row {
                            ui.add_space(-crate::widgets::JOINED_OVERLAP);
                            self.nightly_update_all(ui, update_count, now);
                        }
                    });
                }
                if !second_row {
                    self.nightly_settings_button(ui);
                }
            });
        });
        if second_row {
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                if update_count > 0 {
                    self.nightly_update_all(ui, update_count, now);
                }
                self.nightly_settings_button(ui);
            });
        }
    }

    /// The toolbar's Update all: one install per eligible update ([`Self::nightly_updates`]),
    /// materialized only when clicked so steady frames never clone release offers.
    fn nightly_update_all(&mut self, ui: &mut Ui, count: usize, now: i64) {
        if crate::bar::update_all_button(ui, count).clicked() {
            for update in self.nightly_updates(now) {
                self.act(UiAction::NightlyCommand(update));
            }
        }
    }

    /// The toolbar's way to the Nightly settings.
    fn nightly_settings_button(&mut self, ui: &mut Ui) {
        // The toolbar's hairline, as on Update all beside it (Jeremy, 05/12).
        if crate::bar::text_button(ui, tl!("Nightly settings")).clicked() {
            self.settings_category = crate::settings_dialog::Category::Advanced;
            self.dialog = Some(crate::app::Dialog::Settings);
        }
    }

    /// Count of installed Nightly copies eligible for Update all, without cloning their offers.
    fn nightly_update_count(&self, now: i64) -> usize {
        self.nightly
            .entries
            .iter()
            .filter(|entry| {
                entry.installed.is_some()
                    && entry.job.is_none()
                    && matches!(&entry.latest, Some(LatestRelease::Found(_)))
                    && self.nightly.can_install(entry, true, now)
            })
            .count()
    }

    /// One install command per installed Nightly copy with a newer build on offer and no job
    /// running: what Update all starts. Each is bound to the build its card shows.
    fn nightly_updates(&self, now: i64) -> Vec<Command> {
        self.nightly
            .entries
            .iter()
            .filter(|entry| entry.installed.is_some() && entry.job.is_none() && self.nightly.can_install(entry, true, now))
            .filter_map(|entry| match &entry.latest {
                Some(LatestRelease::Found(offer)) => Some(Command::InstallOffer { app: entry.app.id.into(), offer: Box::new(offer.clone()) }),
                _ => None,
            })
            .collect()
    }

    fn nightly_check_status(&self, now: i64) -> Option<String> {
        if self.nightly.checking {
            return Some(tl!("Checking for updates…").into());
        }
        let mut current = 0;
        let mut expected = 0;
        let mut oldest = None::<i64>;
        let mut has_build = false;
        for entry in &self.nightly.entries {
            if self.nightly.is_hidden_uncatalogued(entry, now) {
                continue;
            }
            expected += 1;
            if let Some(status) = self.nightly.statuses.get(entry.app.id)
                && let Some(verified_at) = status.current_verified_at(now)
                && matches!(entry.latest, Some(LatestRelease::Found(_) | LatestRelease::None))
            {
                // A fresh NotListed omission anchors `verified_at` to the catalog's publication
                // time so its expiry tracks the signed snapshot. Show the actual check time when
                // this current entry was checked more recently, so clicking "Check for updates"
                // updates "Checked {ago}" instead of staying pinned to the catalog's age.
                let checked_at = status.attempted_at.filter(|&attempted| attempted >= verified_at && attempted <= now).unwrap_or(verified_at);
                current += 1;
                oldest = Some(oldest.map_or(checked_at, |then| then.min(checked_at)));
                has_build |= matches!(entry.latest, Some(LatestRelease::Found(_)));
            }
        }
        // One Check button is held back by the longest per-app backoff. It must not
        // be offered as recovery in the summary while that button is disabled.
        let retry = self.nightly.statuses.values().filter_map(|status| status.retry_at).max();
        let wait = retry_line(retry, now).or_else(|| held_back_line(self.nightly.held_back_until, now));
        if !self.nightly.storage_notices.is_empty() || self.nightly.scheduling_error.is_some() {
            // The actionable reason is in Check details.
            let problem = tl!("Developer builds need attention.");
            return Some(wait.map_or_else(|| problem.into(), |wait| format!("{problem} {wait}")));
        }
        if wait.is_some() {
            return wait;
        }
        if current == expected
            && let Some(at) = oldest
        {
            let ago = nightly_ago(at, now);
            return Some(if has_build {
                crate::fmt(tl!("Checked {ago}"), &[("ago", &ago)])
            } else {
                crate::fmt(tl!("No developer builds available · checked {ago}"), &[("ago", &ago)])
            });
        }
        if current > 0 || self.nightly.checked_at.is_some() || self.nightly.attempted_at.is_some() {
            // Saved timestamps belong in Check details, not a summary with no current answer.
            None
        } else {
            Some(tl!("Not checked yet").into())
        }
    }

    pub(crate) fn nightly_check_summary(&self, ui: &mut Ui) {
        if !self.nightly.discovering(self.settings.nightly_enabled) {
            return;
        }
        let now = self.nightly.backend.as_ref().map_or(0, |backend| backend.now());
        if let Some(summary) = self.nightly_check_status(now) {
            let response = crate::widgets::hud_elided(ui, &summary, Tokens::get(ui.ctx()).muted, ui.available_width().max(0.0));
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
    }

    fn has_nightly_check_details(&self, now: i64, tokens: &Tokens) -> bool {
        self.nightly.scheduling_error.is_some()
            || !self.nightly.storage_notices.is_empty()
            || self.nightly.entries.iter().any(|entry| {
                !self.nightly.is_hidden_uncatalogued(entry, now)
                    && self.nightly.statuses.get(entry.app.id).and_then(|s| check_problem(entry, s, now, tokens)).is_some()
            })
    }

    fn nightly_check_details(&self, ui: &mut Ui, now: i64) {
        self.nightly_storage_notices(ui, true);
        if let Some((app, why)) = &self.nightly.scheduling_error {
            ui.add(egui::Label::new(nightly_failure(app, why, tl!("{app} developer build: {reason}"))).wrap());
        }
        let mut separated = self.nightly.scheduling_error.is_some() || !self.nightly.storage_notices.is_empty();
        for entry in &self.nightly.entries {
            if self.nightly.is_hidden_uncatalogued(entry, now) {
                continue;
            }
            let tokens = Tokens::get(ui.ctx());
            let Some(status) = self.nightly.statuses.get(entry.app.id) else { continue };
            let Some((label, color)) = check_problem(entry, status, now, &tokens) else {
                continue;
            };
            if separated {
                ui.add_space(crate::theme::PAD / 6.0);
                ui.separator();
            }
            separated = true;
            let reason = |ui: &mut Ui| {
                ui.add(egui::Label::new(crate::widgets::heading(entry.app.name, crate::theme::DIALOG_TITLE, tokens.ink_strong)).wrap());
                ui.horizontal(|ui| {
                    let diameter = ui.text_style_height(&egui::TextStyle::Small) * 0.5;
                    let (dot, _) = ui.allocate_exact_size(egui::Vec2::splat(diameter), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), diameter / 2.0, color);
                    let text = status.message.as_deref().map(crate::i18n::msg).unwrap_or_else(|| label.to_owned());
                    ui.add(egui::Label::new(RichText::new(text).color(tokens.ink)).wrap());
                });
            };
            if ui.available_width() >= 440.0 && (status.verified_at.is_some() || status.attempted_at.is_some()) {
                let width = ui.available_width();
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(width * 0.56);
                        reason(ui);
                    });
                    ui.vertical(|ui| nightly_status_times(ui, status, now));
                });
            } else {
                reason(ui);
                nightly_status_times(ui, status, now);
            }
        }
    }

    pub(crate) fn nightly_check_details_trigger(&self, ui: &mut Ui) -> Option<egui::Response> {
        let now = self.nightly.backend.as_ref().map_or(0, |backend| backend.now());
        if !self.nightly.discovering(self.settings.nightly_enabled) || !self.has_nightly_check_details(now, &Tokens::get(ui.ctx())) {
            return None;
        }
        let arrow = egui::Atom::paint(egui::vec2(8.0, 8.0), |ui, args| {
            let c = args.rect.center();
            ui.painter().add(egui::Shape::line(
                vec![c + egui::vec2(-3.0, 1.5), c + egui::vec2(0.0, -1.5), c + egui::vec2(3.0, 1.5)],
                egui::Stroke::new(1.2, args.fallback_text_color),
            ));
        });
        ui.spacing_mut().button_padding.x = crate::theme::PAD / 6.0;
        Some(ui.add(egui::Button::new((RichText::new(tl!("Check details")).small(), arrow)).truncate().frame_when_inactive(false)))
    }

    /// A read-only disclosure: its trigger stays focused for scrolling and Escape, while the
    /// popup's contents are also exposed beneath it in the accessibility tree.
    pub(crate) fn nightly_check_details_popup(&self, ctx: &egui::Context, trigger: Option<egui::Response>) {
        let id = nightly_check_details_id();
        let Some(trigger) = trigger else {
            egui::Popup::close_id(ctx, id);
            return;
        };
        let screen = ctx.content_rect();
        let t = Tokens::get(ctx);
        let frame = egui::Frame::new()
            .fill(t.bg)
            .stroke(egui::Stroke::new(1.0, t.line_strong))
            .inner_margin(crate::density::Density::get(ctx).box_margin)
            .shadow(crate::theme::shadow(&t));
        let margins = frame.total_margin().sum();
        let gap = crate::theme::PAD / 4.0;
        let width = 560.0_f32.min(screen.width() - 2.0 * gap);
        let height = trigger.rect.top() - screen.top() - 2.0 * gap - margins.y;
        let was_open = egui::Popup::is_id_open(ctx, id);
        let blocked = !self.nightly.active
            || !self.nightly.discovering(self.settings.nightly_enabled)
            || self.dialog.is_some()
            || self.nightly.uninstall.is_some()
            || self.nightly.consent_open
            || self.detail.is_some()
            || self.bell_open
            || width <= margins.x
            || height <= 0.0;
        let escaped = was_open && !blocked && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let tabbed = was_open && ctx.input(|i| i.key_pressed(egui::Key::Tab));
        if blocked || escaped || tabbed {
            egui::Popup::close_id(ctx, id);
            if escaped {
                trigger.request_focus();
            }
        } else if trigger.clicked() || was_open {
            if trigger.clicked() {
                trigger.request_focus();
            }
            let x = trigger.rect.left().min(screen.right() - gap - width).max(screen.left() + gap);
            let now = self.nightly.backend.as_ref().map_or(0, |backend| backend.now());
            egui::Popup::from_toggle_button_response(&trigger)
                .id(id)
                .at_position(egui::pos2(x, trigger.rect.top()))
                .align(egui::RectAlign::TOP_START)
                .align_alternatives(&[])
                .gap(gap)
                .width(width)
                .frame(frame)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .accessible_name(tl!("Check details"))
                .show(|ui| {
                    ui.set_width(width - margins.x);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                    let line = ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y;
                    let max_height = height.min(12.0 * line);
                    ui.set_max_height(max_height);
                    let scroll = egui::ScrollArea::vertical().max_height(max_height).min_scrolled_height(0.0).auto_shrink([false, true]);
                    scroll.show(ui, |ui| {
                        if trigger.has_focus() {
                            scroll_check_details(ui, &trigger, line, max_height);
                        }
                        self.nightly_check_details(ui, now);
                    });
                });
            if was_open && !egui::Popup::is_id_open(ctx, id) && ctx.memory(|m| m.focused().is_none()) {
                trigger.request_focus();
            }
        }
        let expanded = egui::Popup::is_id_open(ctx, id);
        ctx.accesskit_node_builder(trigger.id, |node| {
            node.set_role(egui::accesskit::Role::DisclosureTriangle);
            node.set_expanded(expanded);
        });
    }

    fn nightly_storage_notices(&self, ui: &mut Ui, in_check_details: bool) {
        for (app, why) in &self.nightly.storage_notices {
            if in_check_details && self.nightly.statuses.get(app).is_some_and(|status| status.message.as_ref() == Some(why)) {
                continue; // The app's check details already carry this explanation.
            }
            ui.add(egui::Label::new(nightly_failure(app, why, tl!("{app} developer build: {reason}"))).wrap());
        }
    }

    /// The notices and the cards or list rows, below the toolbar. The shell
    /// (`LauncherUi::scrolling_page`) owns the scroll area, the search, the toolbar's place and
    /// Back to top, the same as for the Apps page (Jeremy, 05/12: the two pages share behaviour).
    pub(crate) fn nightly_page_body(&mut self, ui: &mut Ui) {
        let tokens = Tokens::get(ui.ctx());
        let notices_top = ui.cursor().top();
        {
            if self.settings.nightly_enabled && !self.nightly.available() {
                crate::boxes::sunken(&tokens).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(tl!("Developer builds aren't available on this platform yet.")).strong()).wrap());
                    ui.add(
                        egui::Label::new(tl!("Separate installs, settings and data. Turning this off keeps installed copies and their data.")).wrap(),
                    );
                    if crate::widgets::button(ui, tl!("Turn off developer builds"), crate::widgets::Kind::Secondary, 0.0).clicked() {
                        self.act(UiAction::NightlyConsent(false));
                    }
                });
            } else if !self.settings.nightly_enabled {
                crate::boxes::sunken(&tokens).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(tl!("Developer builds are off.")).strong());
                    ui.add(
                        egui::Label::new(tl!(
                            "Installed copies and their data are kept. To discover new builds, enable developer builds in Settings."
                        ))
                        .wrap(),
                    );
                    // Only Settings may enable the channel; this page only manages retained copies.
                    if crate::widgets::button(ui, tl!("Settings"), crate::widgets::Kind::Secondary, 0.0).clicked() {
                        self.settings_category = crate::settings_dialog::Category::Advanced;
                        self.dialog = Some(crate::app::Dialog::Settings);
                    }
                });
            }
            if self.nightly.backend.is_none() {
                ui.label(tl!("Developer build installation is unavailable on this platform."));
            }
            let enabled = self.nightly.discovering(self.settings.nightly_enabled);
            let now = self.nightly.backend.as_ref().map_or(0, |backend| backend.now());
            let entries = self.nightly.entries.clone();
            let mut visible: Vec<&AppEntry> = entries.iter().map(Arc::as_ref).filter(|e| NightlyState::entry_visible(e, enabled)).collect();
            // The same order the toolbar's Sort caption names.
            crate::nightly_sort::apply(&mut visible, &self.settings);
            self.cards_on_screen = visible.iter().map(|entry| entry.app.id).collect();
            if !enabled {
                self.nightly_storage_notices(ui, false);
            }
            // The shell already leaves the gap under the toolbar; notices need their own below them.
            if ui.cursor().top() > notices_top {
                ui.add_space(12.0);
            }
            if visible.is_empty() && enabled && self.nightly.backend.is_some() {
                let state = &self.nightly;
                let failed = state.scheduling_error.is_some()
                    || entries.iter().any(|e| {
                        (matches!(e.latest, Some(LatestRelease::Failed(_))) || state.statuses.get(e.app.id).is_some_and(|s| s.message.is_some()))
                            && !state.is_hidden_uncatalogued(e, now)
                    });
                let message = if state.checking {
                    tl!("Looking for developer builds…")
                } else if !failed && state.catalog_has_fresh_entry(now) {
                    tl!("No developer builds are available right now.")
                } else if failed || state.attempted_at.is_some() {
                    tl!("Couldn’t load developer builds. Check your connection and try again.")
                } else {
                    tl!("Check for updates to find developer builds.")
                };
                let retry = !state.checking
                    && state.held_back_until.is_none_or(|at| now >= at)
                    && state.statuses.values().all(|status| status.retry_at.is_none_or(|at| now >= at));
                let next = state.attempted_at.filter(|at| *at <= now).map(|at| at.saturating_add(NightlyStatus::MANUAL_COALESCE));
                crate::boxes::sunken(&tokens).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(message).wrap());
                    if !retry {
                        return;
                    }
                    if let Some(wait) = retry_line(next, now) {
                        ui.label(wait);
                        if let Some(at) = next {
                            ui.ctx().request_repaint_after(std::time::Duration::from_secs(at.saturating_sub(now) as u64));
                        }
                    } else if crate::widgets::button(ui, tl!("Check again"), crate::widgets::Kind::Secondary, 0.0).clicked() {
                        self.act(UiAction::NightlyCommand(Command::CheckForUpdates { force: true }));
                    }
                });
                return;
            }
            if self.settings.view == crate::settings::ViewMode::Table {
                // The frame, heading row and dividers every table shares (`table.rs`), as on Apps.
                use crate::table::{HEADER_H, SIDE};
                const ICON: f32 = 36.0;
                const GAP: f32 = 14.0;
                let content_spacing = egui::vec2(ui.spacing().item_spacing.x, 4.0);
                crate::table::frame(ui, SIDE, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let (head, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HEADER_H), egui::Sense::hover());
                    let edges = head.x_range().expand(f32::from(SIDE));
                    crate::table::header_band(ui, egui::Rect::from_x_y_ranges(edges, head.y_range()));
                    // Where a row puts its build line (`nightly_card_body`): after the icon and the name.
                    let version = head.left() + ICON + GAP + ((head.width() - ICON - GAP) * 0.38).max(160.0) + GAP;
                    // A row puts its build line and actions below its name when the actions do not
                    // fit beside it. Rows differ in their actions, so the columns hold for every
                    // row only when the widest set fits.
                    let stacked = head.right() - version < list_actions_width(ui, true, true, GAP);
                    table_headings(ui, head, version, stacked, [tl!("App"), tl!("Version"), tl!("Actions")]);
                    for (index, entry) in visible.iter().enumerate() {
                        let row = egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 10)).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = content_spacing;
                            ui.set_width(ui.available_width());
                            ui.push_id(entry.app.id, |ui| self.nightly_card(ui, entry, enabled, now, ICON, true));
                        });
                        if index + 1 < visible.len() {
                            crate::table::rule(ui, edges, row.response.rect.bottom());
                        }
                    }
                });
                crate::sheet::end_space(ui, 24.0);
                return;
            }
            // The same grid as the Apps page (`views::grid_block`): row heights, gaps and card
            // rectangles come from the shared card geometry, so the two pages' cards line up
            // (Jeremy, 05/12: Apps is the standard).
            let width = ui.available_width();
            let layout = crate::catalog_layout::CatalogLayout::new(ui.ctx().content_rect().width(), self.settings.icon_size).for_cards(ui.ctx());
            let (columns, card_width) = layout.columns(width);
            let mut rows = visible.chunks(columns).peekable();
            while let Some(row) = rows.next() {
                let height = crate::card_parts::card_row_height(ui, self.settings.icon_size, card_width, columns);
                let (area, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
                for (column, entry) in row.iter().enumerate() {
                    let min = area.min + egui::vec2(column as f32 * (card_width + layout.gap), 0.0);
                    let slot = egui::Rect::from_min_size(min, egui::vec2(card_width, height));
                    // As on Apps: the slot takes the drop; the card may be sliding or lifted.
                    self.order_drop_target(ui, entry.app.id, slot, ui.clip_rect());
                    let place = self.card_place(ui, entry.app.id, slot);
                    let mut card = crate::card_order::card_ui(ui, entry.app.id, &place);
                    self.nightly_card(&mut card, entry, enabled, now, layout.icon, false);
                }
                if rows.peek().is_some() {
                    ui.add_space(crate::card_parts::card_row_space(ui));
                }
            }
            crate::sheet::end_space(ui, 24.0);
        }
    }

    /// One app on the Nightly page: a card (`list` false) or a list row (`list` true). Both show the
    /// same identity, build line and actions; only the arrangement differs.
    ///
    /// The rarer actions (Show in folder, Open stable, the links, Uninstall…) are in the card's
    /// menu. As on an Apps card it opens from the card's "…" button, from a right-click on the
    /// card, or from Shift+F10 while the card has keyboard focus (Jeremy, 05/12). Every card has
    /// the menu, so every card is a focus stop.
    fn nightly_card(&mut self, ui: &mut Ui, entry: &AppEntry, enabled: bool, now: i64, icon_size: f32, list: bool) {
        let card = ui.scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
            self.nightly_card_body(ui, entry, enabled, now, icon_size, list);
        });
        let name = crate::i18n::fmt(tl!("More actions for {name}"), &[("name", entry.app.name)]);
        let response = card.response;
        if response.has_focus() {
            let accent = Tokens::get(ui.ctx()).accent;
            ui.painter().rect_stroke(response.rect.expand(4.0), 0.0, egui::Stroke::new(2.0, accent), egui::StrokeKind::Outside);
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, &name));
        let mut uninstall = false;
        crate::widgets::context_menu_popup(&response, false, |ui| uninstall = self.nightly_menu_items(ui, entry));
        // Removal needs its own confirmation, independent of opt-in or stable records; the
        // dialog gives focus back to the card whose menu opened it.
        if uninstall {
            self.nightly_uninstall_prompt(entry.app.id, response.id);
        }
    }

    /// The rows of a Nightly card's menu, the same from the "…" button and from a right-click.
    /// Returns whether Uninstall… was chosen: the caller asks for confirmation, and knows which
    /// control gets the focus back.
    fn nightly_menu_items(&mut self, ui: &mut Ui, entry: &AppEntry) -> bool {
        let id = entry.app.id;
        let installed = entry.installed.is_some();
        let mut any = false;
        if installed {
            any = true;
            if ui.button(tl!("Show in folder")).clicked() {
                self.act(UiAction::NightlyCommand(Command::Reveal { app: id.into() }));
                ui.close();
            }
        }
        // Existing stable actions always go to the stable backend, never this context.
        if self.is_installed(id) {
            any = true;
            if ui.button(tl!("Open stable")).clicked() {
                self.launch_app(id);
                ui.close();
            }
        }
        // Cards move in the user's own order (`card_order`); list rows have no drag mark.
        if self.settings.view == crate::settings::ViewMode::Grid && !self.settings.order_locked() {
            if any {
                crate::widgets::menu_separator(ui);
            }
            any = self.menu_order(ui, id) || any;
        }
        if any {
            crate::widgets::menu_separator(ui);
        }
        for (label, url) in [(tl!("Website"), entry.app.website()), (tl!("GitHub repository"), entry.app.repo_url())] {
            if ui.button(label).clicked() {
                crate::widgets::open_external_link(ui.ctx(), &url);
                ui.close();
            }
        }
        let mut uninstall = false;
        if installed {
            crate::widgets::menu_separator(ui);
            if ui.button(RichText::new(tl!("Uninstall…")).color(Tokens::get(ui.ctx()).bad)).clicked() {
                uninstall = true;
                ui.close();
            }
        }
        uninstall
    }

    fn nightly_card_body(&mut self, ui: &mut Ui, entry: &AppEntry, enabled: bool, now: i64, icon_size: f32, list: bool) {
        let tokens = &Tokens::get(ui.ctx());
        let status = enabled.then(|| self.nightly.statuses.get(entry.app.id)).flatten();
        let (footer, blocked) = nightly_card_footer(entry, status, enabled, now);
        let (can_install, installed) = (footer.can_install, footer.installed);
        let nightly_only = self.entry(entry.app.id).is_some_and(|stable| self.is_nightly_only(stable));
        let name = |ui: &mut Ui, size: f32| {
            ui.horizontal_wrapped(|ui| {
                crate::widgets::wordmark(ui, entry.app, size);
                if nightly_only {
                    crate::widgets::badge(ui, tl!("Nightly only"), tokens.accent_ink);
                }
            });
        };
        let tagline = crate::i18n::tr_ctx(crate::i18n::current(), entry.app.id, entry.app.tagline);
        if list {
            const GAP: f32 = 14.0;
            // Between the name and the tagline under it.
            const LINES_GAP: f32 = 2.0;
            // The footer sits beside the identity while the row has room for its actions there.
            // A narrower row (the web build and the preview go below the desktop's minimum width)
            // puts it on a line of its own, below: the buttons do not shrink, so beside the
            // identity they ran past the row's edge.
            let beside = {
                let identity_w = ((ui.available_width() - icon_size - GAP) * 0.38).max(160.0);
                let (install, open) = (entry.job.is_none() && can_install, installed);
                ui.available_width() - icon_size - identity_w - GAP * 2.0 >= list_actions_width(ui, install, open, GAP)
            };
            // The line's height is known before its first part is placed, so the icon, the name
            // over the tagline, the build line and the buttons are all centred in the same
            // height, as in an Apps row. A line that grows as its parts arrive leaves the icon
            // where the shorter line put it, above the middle of the text.
            let name_h = ui.painter().layout_job(crate::widgets::wordmark_text(ui, entry.app, 15.0, true)).size().y;
            let name_h = if nightly_only { name_h.max(crate::widgets::BADGE_H) } else { name_h };
            let tagline_h = ui.painter().layout_no_wrap(tagline.to_string(), egui::FontId::proportional(13.0), tokens.muted).size().y;
            let identity_h = name_h + LINES_GAP + tagline_h;
            let line_h = identity_h.max(icon_size).max(crate::density::control_h(ui));
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), line_h), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                crate::icons::nightly_icon(ui, entry.app.id, entry.app.name, icon_size);
                let identity_w = if beside { (ui.available_width() * 0.38).max(160.0) } else { ui.available_width() };
                ui.allocate_ui_with_layout(egui::vec2(identity_w, identity_h), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(identity_w);
                    ui.spacing_mut().item_spacing.y = LINES_GAP;
                    // The name's line is as tall as its text, not as a control: a wrapping line
                    // starts at the control height, which made this block taller than `identity_h`.
                    ui.spacing_mut().interact_size.y = name_h;
                    name(ui, 15.0);
                    crate::card_parts::blurb(ui, tagline, tokens.muted, 1);
                });
                if beside {
                    self.nightly_footer(ui, entry, &footer, tokens);
                }
            });
            if !beside {
                self.nightly_footer(ui, entry, &footer, tokens);
            }
        } else {
            self.nightly_grid_card(ui, entry, &footer, blocked, nightly_only, icon_size);
            return;
        }
        if blocked {
            ui.add(egui::Label::new(RichText::new(tl!("This build can’t be installed.")).small().color(tokens.muted)).wrap());
        }
        if let Some(phase) = entry.job {
            let (fraction, caption) = nightly_job_progress(phase);
            crate::widgets::progress(ui, fraction, &caption, tokens.accent, ui.available_width());
        }
    }

    /// A Nightly card, laid out from the same geometry as an Apps card (`card_parts::CardGeometry`):
    /// icon, name, description and publisher in the same places, the build where an Apps card
    /// shows its version, and the same action row (Jeremy, 05/12: Apps is the standard).
    ///
    /// The build line sits on the publisher's line, on the right, where an Apps card shows its
    /// version, with the build's id in the app's colour (Jeremy, 05/12). The buttons fill the
    /// action row: Open alone, Open and Update in halves, or Install.
    fn nightly_grid_card(&mut self, ui: &mut Ui, entry: &AppEntry, footer: &Footer, blocked: bool, nightly_only: bool, icon_size: f32) {
        use crate::card_parts::CardGeometry;
        use egui::{Align, Layout};
        let tokens = &Tokens::get(ui.ctx());
        let rect = ui.max_rect();
        ui.allocate_rect(rect, egui::Sense::hover());
        let own_h = crate::card_parts::card_own_height(ui, self.settings.icon_size);
        let geometry = CardGeometry::shaped(rect, icon_size, true, own_h);
        // The same surface as an Apps card: its edge lights on hover.
        let lit = crate::card_parts::hover(ui, rect, ("nightly-card-hover", entry.app.id));
        crate::card_parts::surface(ui, rect, lit, false);
        // As on an Apps card: Color on hover puts the app's colour over the surface.
        let style = crate::card_style::CardStyle::get(ui.ctx());
        style.paint_hover(ui, rect, tokens.app_ink(entry.app), lit);
        // The same drag mark as an Apps card (`card_order`).
        self.order_mark(ui, crate::card_order::card_mark_zone(rect), entry.app.id, entry.app.name);
        // Card style: the Classic card arranges the same parts its own way (`nightly_classic`).
        if style.look == crate::card_style::CardLook::Classic {
            let at = nightly_classic::At { rect, icon_size, lit };
            self.nightly_card_classic(ui, entry, footer, at, blocked, nightly_only);
            return;
        }
        let part = |ui: &mut Ui, salt: &'static str, rect: egui::Rect, layout: Layout| {
            ui.new_child(egui::UiBuilder::new().id_salt(salt).max_rect(rect).layout(layout))
        };
        let mut icon = part(ui, "icon", style.icon(geometry.icon, lit), Layout::top_down(Align::Min));
        crate::icons::nightly_icon(&mut icon, entry.app.id, entry.app.name, geometry.icon.width());

        let installed = footer.installed;
        // A minimal card has its name centred on the icon (`CardGeometry::identity`).
        let (info, layout) = geometry.identity(style.minimal);
        // The header's row is as tall as its text, or as the icon when the name is centred on it: a
        // row centres its parts in its own height, and a part of no height would hang under the centre.
        let row_h = if layout.is_horizontal() { info.height() } else { 0.0 };
        let mut identity = part(ui, "identity", info, layout);
        identity.spacing_mut().item_spacing.y = 8.0;
        identity.spacing_mut().interact_size.y = row_h;
        // One line always: a header that wrapped pushed the publisher's line down into the
        // action row. The name is cut short to leave the badge its width.
        identity.horizontal(|ui| {
            let badge = if nightly_only { crate::widgets::badge_width(ui, tl!("Nightly only")) + ui.spacing().item_spacing.x } else { 0.0 };
            let name = egui::vec2((ui.available_width() - badge).max(0.0), row_h);
            ui.allocate_ui_with_layout(name, Layout::left_to_right(Align::Center), |ui| {
                let text = crate::widgets::wordmark_text(ui, entry.app, geometry.name_size(), true);
                ui.add(egui::Label::new(text).selectable(false).truncate());
            });
            if nightly_only {
                crate::widgets::badge(ui, tl!("Nightly only"), tokens.accent_ink);
            }
        });
        // As on an Apps card: the same lines of description, and the publisher's line at one place
        // on every card, so every card has the same height and spacing (`card_row_height`).
        // A minimal card (`CardStyle::minimal`) stops at the name, as on Apps.
        if !style.minimal {
            crate::card_parts::description(&mut identity, entry.app, tokens.muted, geometry.blurb_rows());
            let byline = egui::Label::new(crate::card_parts::byline(entry.app.publisher, tokens)).selectable(false).truncate();
            let mut meta = part(ui, "meta", geometry.meta(identity.min_rect().bottom()), Layout::left_to_right(Align::Center));
            meta.spacing_mut().interact_size.y = 0.0;
            meta.add(byline);
            if !footer.meta.is_empty() {
                meta.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let width = build_line_width(ui, footer, tokens).min(ui.available_width());
                    build_line(ui, footer, tokens, egui::vec2(width, 18.0), Some(tokens.app_ink(entry.app)));
                });
            }
        }

        // The "…" button, where an Apps card has it; as there, not while a job runs.
        if entry.job.is_none() {
            let size = 32.0;
            let slot = egui::Rect::from_min_size(geometry.content.right_top() + egui::vec2(-size, 11.0), egui::Vec2::splat(size));
            let mut menu = part(ui, "menu", slot, Layout::left_to_right(Align::Center));
            menu.spacing_mut().button_padding = egui::Vec2::splat(4.0);
            menu.spacing_mut().interact_size.y = size;
            let mut uninstall = false;
            let button = crate::widgets::more_menu(&mut menu, entry.app.name, size, |ui| uninstall = self.nightly_menu_items(ui, entry));
            if uninstall {
                self.nightly_uninstall_prompt(entry.app.id, button.id);
            }
        }

        let mut actions = part(ui, "actions", geometry.actions(crate::card_parts::card_action_h(ui)), Layout::left_to_right(Align::Center));
        actions.spacing_mut().interact_size.y = crate::card_parts::card_action_h(ui);
        if let Some(phase) = entry.job {
            let (fraction, caption) = nightly_job_progress(phase);
            let width = actions.available_width();
            crate::widgets::progress(&mut actions, fraction, &caption, tokens.accent, width);
            return;
        }
        let offer_install = footer.can_install;
        if installed {
            // As on an Apps card: Open alone fills the row; Open and Update share it in halves.
            const GAP: f32 = 12.0;
            actions.spacing_mut().item_spacing.x = GAP;
            let width = if offer_install { (actions.available_width() - GAP) * 0.5 } else { actions.available_width() };
            self.nightly_actions(&mut actions, entry, offer_install, true, tl!("Update"), width);
            return;
        }
        if blocked {
            actions.add(egui::Label::new(RichText::new(tl!("This build can’t be installed.")).size(12.0).color(tokens.muted)).truncate());
        } else if offer_install {
            let width = actions.available_width();
            self.nightly_actions(&mut actions, entry, true, false, tl!("Install"), width);
        }
    }

    /// A list row's build line and actions, on one line: the build line gets the room the actions
    /// leave, and the line wraps when there is none.
    fn nightly_footer(&mut self, ui: &mut Ui, entry: &AppEntry, footer: &Footer, tokens: &Tokens) {
        let (installed, offer_install) = (footer.installed, entry.job.is_none() && footer.can_install);
        let install_label = if installed { tl!("Update") } else { tl!("Install") };
        // Wrapped, so on a line too narrow for the build line and the actions together the build
        // line takes the line and the buttons go below it.
        ui.horizontal_wrapped(|ui| {
            // `floor`: buttons round their width up, and a line exactly full would wrap its last one.
            let room = (ui.available_width() - list_actions_width(ui, offer_install, installed, ui.spacing().item_spacing.x) - 1.0).floor();
            let width = if room >= 0.0 { room } else { ui.available_width() };
            build_line(ui, footer, tokens, egui::vec2(width, crate::density::control_h(ui)), None);
            self.nightly_actions(ui, entry, offer_install, installed, install_label, 0.0);
        });
    }

    /// The card's actions, each at least `width` wide. As on an Apps card: Install is Primary,
    /// Open is Secondary, and an installed copy with an update waiting shows Open then Update
    /// (`Kind::Update`) as one split button, which is also the keyboard order (Jeremy, 05/12).
    fn nightly_actions(&mut self, ui: &mut Ui, entry: &AppEntry, offer_install: bool, installed: bool, install_label: &str, width: f32) {
        use crate::widgets::{Half, Kind, Split, SplitFit, button, split_button};
        let open_label = tl!("Open");
        let (open, install) = if offer_install && installed {
            let gap = ui.spacing().item_spacing.x;
            let fit = SplitFit { left: open_label, right: install_label, left_w: width, right_w: width, gap };
            let (open, install) = split_button(
                ui,
                Half { label: open_label, kind: Kind::Secondary, enabled: true },
                Half { label: install_label, kind: Kind::Update, enabled: true },
                Split::Side(fit),
            );
            (Some(open), Some(install))
        } else {
            (
                installed.then(|| button(ui, open_label, Kind::Secondary, width)),
                // Not installed, or the split button above would have it: a first install.
                offer_install.then(|| button(ui, install_label, Kind::Primary, width)),
            )
        };
        if open.is_some_and(|open| open.clicked()) {
            self.act(UiAction::NightlyCommand(Command::Launch { app: entry.app.id.into(), args: Vec::new() }));
        }
        if install.is_some_and(|install| install.clicked())
            && let Some(LatestRelease::Found(offer)) = &entry.latest
        {
            // Bound to the build this card shows: Native refuses if its offer changed since.
            let offer = Box::new(offer.clone());
            self.act(UiAction::NightlyCommand(Command::InstallOffer { app: entry.app.id.into(), offer }));
        }
    }

    pub(crate) fn nightly_consent_modal(&mut self, ctx: &egui::Context) {
        crate::theme::with_readable_text(ctx, || self.nightly_prompt(ctx));
    }

    /// The developer build's removal or Nightly's consent, the one that is open.
    fn nightly_prompt(&mut self, ctx: &egui::Context) {
        if self.nightly.uninstall.is_none() && !self.nightly.consent_open {
            if let Some(id) = self.nightly.return_focus.take() {
                ctx.memory_mut(|m| m.request_focus(id));
            }
            return;
        }
        let tokens = Tokens::get(ctx);
        let frame = egui::Frame::new()
            .fill(tokens.surface)
            .stroke(egui::Stroke::new(1.0, tokens.line_strong))
            .shadow(crate::theme::shadow(&tokens))
            .inner_margin(24);
        if let Some(id) = self.nightly.uninstall.clone() {
            let mut remove = false;
            let mut cancel = false;
            let response = crate::sheet::modal(egui::Id::unique("nightly-uninstall-v1")).frame(frame).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 32.0).clamp(300.0, 600.0).min(ctx.content_rect().width()));
                ui.label(crate::widgets::heading(tl!("Uninstall developer build?"), crate::theme::DIALOG_TITLE, tokens.ink_strong));
                ui.add_space(8.0);
                ui.add(egui::Label::new(tl!("Only this developer build will be removed. Stable copies and user data are kept.")).wrap());
                ui.add_space(16.0);
                ui.horizontal_wrapped(|ui| {
                    let no = crate::widgets::button(ui, tl!("Cancel"), crate::widgets::Kind::Secondary, 0.0);
                    if self.nightly.uninstall_focus {
                        no.request_focus();
                        self.nightly.uninstall_focus = false;
                    }
                    cancel = no.clicked();
                    remove = crate::widgets::button(ui, tl!("Uninstall developer build"), crate::widgets::Kind::Danger, 0.0).clicked();
                });
            });
            if remove {
                self.act(UiAction::NightlyCommand(Command::Uninstall { app: id }));
                self.nightly.return_focus = None;
            }
            if remove || cancel || response.should_close() {
                self.nightly.uninstall = None;
            }
            return;
        }
        let mut enable = false;
        let mut cancel = false;
        let id = egui::Id::unique("nightly-consent-v1");
        let response = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, -30.0)))
            .backdrop_color(egui::Color32::TRANSPARENT)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ui.ctx().layer_painter(ui.layer_id()).rect_filled(crate::sheet::content_rect(ctx), 0.0, crate::theme::consent_scrim());
                frame.show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 80.0).clamp(1.0, 550.0));
                    ui.label(crate::widgets::heading(tl!("Enable Nightly builds?"), crate::theme::DIALOG_TITLE, tokens.ink_strong));
                    ui.add_space(22.0);
                    ui.add(egui::Label::new(RichText::new(tl!("Experimental builds may crash or lose unsaved work.")).strong()).wrap());
                    ui.add_space(18.0);
                    ui.add(egui::Label::new(tl!("Each Nightly installs alongside its Stable app, with separate settings and data.")).wrap());
                    ui.add_space(28.0);
                    ui.add(egui::Label::new(tl!("Back up important files. Files saved in Nightly may not open in Stable.")).wrap());
                    ui.add_space(28.0);
                    // Says nothing about MCP: Nightly apps take no agent connections yet (Settings > Advanced).
                    ui.add(
                        egui::Label::new(RichText::new(tl!("Enabling discovery does not install any apps.")).size(12.0).color(tokens.muted)).wrap(),
                    );
                    let button_bottom = (300.0 - (ui.cursor().top() - ui.min_rect().top()) - crate::density::control_h(ui)).max(16.0);
                    ui.add_space(button_bottom);
                    let actions_width = crate::widgets::button_width(ui, tl!("Cancel"), 100.0)
                        + crate::widgets::button_width(ui, tl!("Enable Nightly builds"), 208.0)
                        + ui.spacing().item_spacing.x;
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space((ui.available_width() - actions_width - ui.spacing().item_spacing.x).max(0.0));
                        let no = crate::widgets::button(ui, tl!("Cancel"), crate::widgets::Kind::Secondary, 100.0);
                        if self.nightly.consent_focus {
                            no.request_focus();
                            self.nightly.consent_focus = false;
                        }
                        cancel = no.clicked();
                        enable = crate::widgets::button(ui, tl!("Enable Nightly builds"), crate::widgets::Kind::Consent, 208.0).clicked();
                    });
                });
            });
        if enable {
            self.dialog = None;
            self.act(UiAction::NightlyConsent(true));
            self.nightly.return_focus = None;
            self.nightly.focus_tab = true;
        } else if cancel || response.should_close() {
            self.nightly.consent_open = false; // Cancel/Escape/outside never grants consent.
            if self.nightly.return_settings {
                self.dialog = Some(crate::app::Dialog::Settings);
            }
            // Restore focus next frame, after the returned control is present again.
        }
    }

    fn nightly_uninstall_prompt(&mut self, id: &str, return_focus: egui::Id) {
        self.nightly.uninstall = Some(id.into());
        self.nightly.uninstall_focus = true;
        self.nightly.return_focus = Some(return_focus);
    }
}

#[path = "nightly_classic.rs"]
mod nightly_classic;

#[cfg(test)]
mod tests {
    use super::*;
    use artcraft_launcher_core::PackageKind;
    use artcraft_launcher_core::protocol::Capabilities;
    use std::cell::RefCell;
    use std::rc::Rc;

    pub(super) struct Recorder(pub(super) Rc<RefCell<Vec<Command>>>);
    impl Backend for Recorder {
        fn send(&mut self, command: Command) {
            self.0.borrow_mut().push(command);
        }
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<Platform> {
            None
        }
        fn now(&self) -> i64 {
            1000
        }
    }

    #[test]
    fn appimage_host_automatic_settings_leave_nightly_preference_to_planner() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut state = NightlyState::new(Some(Box::new(Recorder(sent.clone()))), None);
        let mut settings = Settings {
            nightly_enabled: true,
            preferred_kinds: vec![PackageKind::AppImage],
            preferred_kinds_explicit: Some(false),
            ..Default::default()
        };
        state.configure(&settings);
        assert!(matches!(sent.borrow().last(), Some(Command::Configure(options)) if options.kinds.is_empty()));
        settings.preferred_kinds_explicit = Some(true);
        state.configure(&settings);
        assert!(matches!(sent.borrow().last(), Some(Command::Configure(options)) if options.kinds == [PackageKind::AppImage]));
    }

    #[test]
    fn off_keeps_installed_copies_but_rejects_new_install_and_update_commands() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut state = NightlyState::new(Some(Box::new(Recorder(sent.clone()))), None);
        let mut settings = Settings { nightly_enabled: true, ..Default::default() };
        Arc::make_mut(&mut state.entries[0]).installed = Some(artcraft_launcher_core::Installed {
            version: None,
            source: artcraft_launcher_core::InstallSource::Launcher,
            location: "/nightly/photo".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        });
        let before = state.entries[0].installed.clone();
        state.configure(&settings);
        settings.nightly_enabled = false;
        state.configure(&settings);
        sent.borrow_mut().clear();
        state.send(Command::Install { app: "photocraft".into() }, false);
        state.send(Command::InstallAll { apps: vec!["photocraft".into()] }, false);
        state.send(Command::CheckForUpdates { force: true }, false);
        state.send(Command::Launch { app: "photocraft".into(), args: Vec::new() }, false);
        state.send(Command::Reveal { app: "photocraft".into() }, false);
        assert_eq!(state.entries[0].installed, before);
        assert!(!sent.borrow().iter().any(|c| matches!(
            c,
            Command::Install { .. } | Command::InstallAll { .. } | Command::CheckForUpdates { .. } | Command::Uninstall { .. }
        )));
        assert!(sent.borrow().iter().any(|c| matches!(c, Command::Launch { .. })));
        assert!(sent.borrow().iter().any(|c| matches!(c, Command::Reveal { .. })));
    }

    #[test]
    fn stable_and_nightly_commands_do_not_share_the_same_backend_instance() {
        let stable = Rc::new(RefCell::new(Vec::new()));
        let nightly = Rc::new(RefCell::new(Vec::new()));
        let mut stable_backend = Recorder(stable.clone());
        let mut state = NightlyState::new(Some(Box::new(Recorder(nightly.clone()))), None);
        state.send(Command::Install { app: "photocraft".into() }, true);
        stable_backend.send(Command::Launch { app: "photocraft".into(), args: Vec::new() });
        assert!(!stable.borrow().iter().any(|c| matches!(c, Command::Install { .. })));
        assert!(!nightly.borrow().iter().any(|c| matches!(c, Command::Launch { .. })));
    }

    #[test]
    fn old_settings_do_not_grant_pre_release_consent() {
        let settings: Settings = serde_json::from_str(r#"{"prereleases":true,"versions":{"photocraft":"Nightly"}}"#).unwrap();
        assert!(!settings.nightly_enabled);
        let saved = serde_json::to_string(&settings).unwrap();
        assert!(!serde_json::from_str::<Settings>(&saved).unwrap().nightly_enabled);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut nightly = NightlyState::new(Some(Box::new(Recorder(sent.clone()))), None);
        nightly.configure(&settings);
        assert!(
            matches!(sent.borrow().as_slice(), [Command::Configure(options)] if !options.nightly_enabled && !options.prereleases),
            "legacy beta/RC opt-in sends only disabled nightly configuration, never discovery or install work"
        );
    }
}

#[cfg(test)]
mod keyboard_tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Host;
    impl crate::Host for Host {}

    #[test]
    fn consent_has_real_keyboard_focus_escape_cancels_and_confirm_is_explicit() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut backend = Some(super::tests::Recorder(sent));
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1180.0, 900.0)).build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    if state.is_none()
                        && let Some(backend) = backend.take()
                    {
                        *state = Some(LauncherUi::new(
                            ui.ctx(),
                            Box::new(backend),
                            Settings { language: "en".into(), notify: false, ..Default::default() },
                        ));
                    }
                    if let Some(launcher) = state {
                        launcher.logic(&ui.ctx().clone(), &mut Host);
                        launcher.ui(ui, &mut Host);
                    }
                },
                None,
            );
        harness.run_steps(5);
        assert!(harness.query_by_label("Try nightly builds").is_none());
        assert!(harness.query_by_label("Nightly settings").is_none(), "no first-run OFF destination");
        harness.get_by_label("Settings").focus();
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Updates").click();
        harness.run_steps(3);
        harness.get_by_label("Beta").click();
        harness.run_steps(3);
        assert!(harness.state().as_ref().unwrap().settings.prereleases, "the existing beta/RC filter still changes independently");
        assert!(!harness.state().as_ref().unwrap().settings.nightly_enabled);
        assert!(!harness.state().as_ref().unwrap().nightly.consent_open);
        assert!(harness.query_by_label("Nightly").is_none(), "the beta/RC filter never opts into nightly discovery");
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Advanced").click();
        harness.run_steps(3);
        harness.get_by_label("Enable Nightly builds…").focus();
        harness.key_press(egui::Key::Space);
        harness.run_steps(3);
        assert!(!harness.state().as_ref().unwrap().settings.nightly_enabled);
        assert!(harness.get_by_label("Cancel").accesskit_node().is_focused());
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        assert!(!harness.state().as_ref().unwrap().settings.nightly_enabled);
        assert!(!harness.state().as_ref().unwrap().nightly.consent_open);
        assert!(matches!(harness.state().as_ref().unwrap().dialog, Some(crate::app::Dialog::Settings)));
        assert!(harness.state().as_ref().unwrap().settings.prereleases, "cancelling nightly consent keeps the beta/RC choice");
        assert!(harness.get_by_label("Enable Nightly builds…").accesskit_node().is_focused(), "Cancel restores focus to the Settings button");
        harness.get_by_label("Enable Nightly builds…").focus();
        harness.key_press(egui::Key::Space);
        harness.run_steps(3);
        harness.key_press(egui::Key::Tab);
        harness.run_steps(2);
        assert!(harness.get_by_label("Enable Nightly builds").accesskit_node().is_focused());
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        assert!(harness.state().as_ref().unwrap().settings.nightly_enabled);
        assert!(harness.state().as_ref().unwrap().settings.prereleases, "nightly confirmation does not alter the beta/RC filter");
        assert!(harness.state().as_ref().unwrap().nightly.active, "dedicated destination appears only after consent");
        assert!(!harness.state().as_ref().unwrap().nightly.consent_open);
        assert!(harness.get_by_role_and_label(egui::accesskit::Role::Button, "Nightly").accesskit_node().is_focused());
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn unavailable_backend_does_not_retry_a_failed_check_every_frame() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut state = NightlyState::new(Some(Box::new(super::tests::Recorder(sent.clone()))), None);
        let settings = Settings { nightly_enabled: true, ..Default::default() };
        for _ in 0..20 {
            state.logic(&settings);
        }
        assert_eq!(sent.borrow().iter().filter(|c| matches!(c, Command::CheckForUpdates { .. })).count(), 1);
    }
}

#[cfg(test)]
mod discovery_tests {
    use super::*;

    #[test]
    fn first_run_off_hides_destination_until_settings_consent() {
        let state = NightlyState::new(None, None);
        assert!(!state.destination_visible(false));
        assert!(state.destination_visible(true));
        assert!(state.entries.iter().all(|entry| entry.installed.is_none()));
    }

    #[test]
    fn switching_off_keeps_retained_copy_management_without_granting_consent() {
        let mut state = NightlyState::new(None, None);
        let copy = artcraft_launcher_core::Installed {
            version: None,
            source: artcraft_launcher_core::InstallSource::Launcher,
            location: "/nightly/photo".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        Arc::make_mut(&mut state.entries[0]).installed = Some(copy.clone());
        assert!(state.destination_visible(false));
        assert!(!Settings::default().nightly_enabled);
        assert_eq!(state.entries[0].installed, Some(copy));
        Arc::make_mut(&mut state.entries[0]).installed = None;
        assert!(!state.destination_visible(false));
    }
}

#[cfg(test)]
mod build_date_tests {
    use super::*;
    const VERSION: &str = "0.23.1-nightly.20261120.20261120211929.1.gace4bfc68195";
    fn entry() -> AppEntry {
        AppEntry::new(artcraft_launcher_core::hosted_catalog::apps().iter().find(|app| app.id == "photocraft").unwrap())
    }
    #[test]
    fn build_date_is_a_validated_calendar_day_not_a_local_timestamp() {
        assert_eq!(nightly_build_date(VERSION), Some((2026, 11, 20)));
        assert_eq!(nightly_build_date(&format!("v{VERSION}")), Some((2026, 11, 20)));
        assert_eq!(nightly_build_date(&format!("artcraft-v{VERSION}")), Some((2026, 11, 20)));
        assert_eq!(nightly_build_date(&format!("{VERSION}+commit.99")), Some((2026, 11, 20)));
        assert_eq!(nightly_build_date("0.23.1-nightly.20240229.1.1.gace4bfc68195"), Some((2024, 2, 29)));
        assert_eq!(nightly_build_date("0.23.1-nightly.20000229.1.1.gACE4BFC68195"), Some((2000, 2, 29)));
        assert_eq!(nightly_build_id(VERSION).as_deref(), Some("ace4bfc"));
        assert_eq!(nightly_build_id(&format!("v{VERSION}+meta")).as_deref(), Some("ace4bfc"));
        assert_eq!(nightly_build_id("0.23.1-nightly.20000229.1.1.gACE4BFC68195").as_deref(), Some("ACE4BFC"));
        assert_eq!(nightly_build_name(VERSION), Some(crate::i18n::fmt(tl!("Build {id}"), &[("id", "ace4bfc")])));
    }
    #[test]
    fn malformed_and_non_calendar_tags_never_invent_a_build_day() {
        for bad in [
            "",
            "nightly",
            "nightly-2026-11-20",
            "0.23.1-nightly-2026-11-20",
            "v0.23.1",
            "0.23.1",
            "0.23.1-beta.20261120.1.1.gace4bfc68195",
            "0.23.1-nightly.00000101.1.1.gace4bfc68195",
            "0.23.1-nightly.19000229.1.1.gace4bfc68195",
            "0.23.1-nightly.20260229.1.1.gace4bfc68195",
            "0.23.1-nightly.20260230.1.1.gace4bfc68195",
            "0.23.1-nightly.20260431.1.1.gace4bfc68195",
            "0.23.1-nightly.20261301.1.1.gace4bfc68195",
            "0.23.1-nightly.20261100.1.1.gace4bfc68195",
            "0.23.1-nightly.20261120.0.1.gace4bfc68195",
            "0.23.1-nightly.20261120.1.0.gace4bfc68195",
            "0.23.1-nightly.20261120.1.1.gbad",
            "0.23.1-nightly.20261120.1.1.gace4bfc681950",
            "0.23.1-nightly.20261120.1.1.ace4bfc681950",
            "0.23.1-nightly.20261120.1.1.gace4bfc68195.extra",
            "0.23.1-nightly.20261120.1.1.gxxxxxxxxxxxx",
        ] {
            assert_eq!(nightly_build_date(bad), None, "{bad}");
            assert_eq!(nightly_build_label(bad), None, "{bad}");
            assert_eq!(nightly_build_name(bad), None, "{bad}");
            assert_eq!(nightly_build_id(bad), None, "{bad}");
        }
    }
    #[test]
    fn build_label_names_the_short_revision_and_the_tags_day() {
        let label = nightly_build_label(VERSION).unwrap();
        assert!(label.ends_with("· Build ace4bfc") && label.contains("2026"), "{label}");
        // An unrecognised tag is still shown, whole, rather than dropped.
        assert!(build_meta(Some("Installed"), Some("v1.2.3")).ends_with("v1.2.3"));
        assert!(build_meta(Some("Last seen"), Some("nightly-2026-11-20")).ends_with("nightly-2026-11-20"));
    }
    #[test]
    fn build_day_comes_from_the_tag_not_publication_or_a_stale_parsed_version() {
        let mut entry = entry();
        entry.latest = Some(LatestRelease::Found(artcraft_launcher_core::Release {
            tag: format!("v{VERSION}"),
            version: artcraft_launcher_core::version::parse("0.23.1"),
            published_at: Some(1_795_294_800),
            ..Default::default()
        }));
        let full = nightly_release_version(&entry).unwrap();
        assert_eq!(full, VERSION);
        assert_eq!(nightly_build_label(&full), nightly_build_label(VERSION));
        assert!(nightly_build_label(&full).is_some_and(|label| label.contains("20")));
    }
    #[test]
    fn update_available_and_card_footer_match_across_tag_formats() {
        const NEWER: &str = "0.23.1-nightly.20261121.20261121033640.1.gf0e5170d529c";
        const SAME_DAY_LATER_RUN: &str = "0.23.1-nightly.20261120.20261120211930.1.gace4bfc68195";
        let installed = |ver: &str| artcraft_launcher_core::Installed {
            version: artcraft_launcher_core::version::parse(ver),
            source: artcraft_launcher_core::InstallSource::Launcher,
            location: "/nightly/photo".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let release = |tag: &str| {
            LatestRelease::Found(artcraft_launcher_core::Release {
                tag: tag.into(),
                // Stale cached version must never override the immutable tag.
                version: artcraft_launcher_core::version::parse("0.1.0"),
                ..Default::default()
            })
        };
        let mut app = entry();
        app.installed = Some(installed(VERSION));
        app.latest = Some(release(&format!("v{NEWER}")));
        assert_eq!(nightly_update_available(&app), Some(true));
        app.latest = Some(release(SAME_DAY_LATER_RUN));
        assert_eq!(nightly_update_available(&app), Some(true));
        app.latest = Some(release(&format!("v{VERSION}")));
        assert_eq!(nightly_update_available(&app), Some(false));
        for non_nightly in ["v0.24.0", "nightly-2026-11-21", "0.23.1-nightly-2026-11-21", "0.23.1-beta.1"] {
            app.latest = Some(release(non_nightly));
            assert_eq!(nightly_update_available(&app), None, "{non_nightly}");
        }

        // Card footer parses once and slices the exact highlight range for both nightly and fallback tags.
        let status = NightlyStatus { attempted_at: Some(1000), verified_at: Some(1000), ..Default::default() };
        app.installed = Some(installed(VERSION));
        app.latest = Some(release(&format!("v{NEWER}")));
        app.installable = Some(true);
        let (footer, blocked) = nightly_card_footer(&app, Some(&status), true, 1000);
        assert!(footer.can_install && footer.installed && !blocked);
        assert_eq!(footer.full.as_deref(), Some(NEWER));
        let range = footer.build.clone().unwrap();
        assert_eq!(&footer.meta[range], "f0e5170");

        // Uninstalled fallback tags highlight the full version/tag after "Last seen · ".
        app.installed = None;
        app.installable = Some(false);
        for (raw, expected_full) in [("nightly-2026-11-20", "nightly-2026-11-20"), ("v1.2.3", "1.2.3")] {
            app.latest = Some(release(raw));
            let (footer, blocked) = nightly_card_footer(&app, Some(&status), true, 1000);
            assert!(!footer.can_install && blocked, "{raw}");
            assert_eq!(footer.full.as_deref(), Some(expected_full), "{raw}");
            let prefix = format!("{} · ", tl!("Last seen"));
            assert!(footer.meta.starts_with(&prefix), "{raw}: {}", footer.meta);
            let range = footer.build.clone().unwrap();
            assert_eq!(&footer.meta[range], expected_full, "{raw}");
        }
    }
    #[test]
    fn nightly_entries_share_arc_allocations_on_clone_and_copy_on_write_on_event() {
        let mut state = NightlyState::new(None, None);
        assert!(state.entries.len() >= 2);
        let snapshot = state.entries.clone();
        for (a, b) in state.entries.iter().zip(&snapshot) {
            assert!(Arc::ptr_eq(a, b), "per-frame entries clone must only bump Arc refcounts");
        }
        let target_id = state.entries[0].app.id;
        state.entry_mut(target_id).unwrap().detected = true;
        assert!(!Arc::ptr_eq(&state.entries[0], &snapshot[0]), "mutated entry copies on write");
        assert!(Arc::ptr_eq(&state.entries[1], &snapshot[1]), "untouched entries remain shared");
    }
}

/// The widest a header switch label is drawn, in points before its padding. A longer
/// translation is cut short with "…" so it can't push the gear and the bell out of the
/// header; the full label stays in its tooltip and accessible name.
#[cfg(test)]
const CHANNEL_LABEL_MAX: f32 = 140.0;
/// The switch buttons' horizontal padding on both sides, plus a point so a label that fits
/// isn't cut by rounding.
#[cfg(test)]
const CHANNEL_LABEL_PAD: f32 = 25.0;

/// The font a header switch button lays its label out in.
#[cfg(test)]
fn channel_label_font(ui: &Ui) -> egui::FontId {
    stock_button_style(ui).atom_layout.text_style.font_id
}

/// The stock style Button lays its label out with (this SDK's default uses Body, not
/// TextStyle::Button), read without a widget id: `Ui::widget_style` asks for another frame
/// whenever the id has no response yet, which for a measurement is every frame.
#[cfg(test)]
fn stock_button_style(ui: &Ui) -> egui::widget_style::ButtonStyle {
    ui.ctx().get_widget_style(&egui::widget_style::StyleArgs {
        classes: &Default::default(),
        state: Default::default(),
        stack: ui.stack(),
        style: ui.style(),
        ctx: ui.ctx(),
    })
}

/// The width one header switch button takes, its label capped at [`CHANNEL_LABEL_MAX`].
#[cfg(test)]
fn channel_label_width(ui: &Ui, label: &str) -> f32 {
    let natural = ui.painter().layout_no_wrap(label.into(), channel_label_font(ui), Tokens::get(ui.ctx()).ink).size().x;
    natural.min(CHANNEL_LABEL_MAX) + CHANNEL_LABEL_PAD
}

/// The Stable / Developer Builds switch; returns the Developer Builds tab.
#[cfg(test)]
fn channel_switch(ui: &mut Ui, active: &mut bool, [stable, nightly]: [&str; 2]) -> egui::Response {
    let tokens = Tokens::get(ui.ctx());
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().button_padding.x = 12.0;
        ui.visuals_mut().selection.bg_fill = tokens.invert_bg;
        ui.visuals_mut().selection.stroke.color = tokens.invert_fg;
        ui.horizontal(|ui| {
            let mut tab = |ui: &mut Ui, label: &str, value: bool| {
                let color = if *active == value { tokens.invert_fg } else { tokens.ink };
                let width = channel_label_width(ui, label);
                let cut = width - CHANNEL_LABEL_PAD >= CHANNEL_LABEL_MAX;
                let mut response = ui
                    .scope(|ui| {
                        ui.set_max_width(width);
                        ui.add(egui::Button::selectable(*active == value, RichText::new(label).color(color)).truncate())
                    })
                    .inner;
                if cut {
                    response = response.on_hover_text(label);
                }
                if response.clicked() && *active != value {
                    *active = value;
                    response.mark_changed();
                }
                response
            };
            tab(ui, stable, false);
            tab(ui, nightly, true)
        })
        .inner
    })
    .inner
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::cell::RefCell;
    use std::rc::Rc;

    const VERSION: &str = "0.23.1-nightly.20261120.20261120211929.1.gace4bfc68195";
    struct Host;
    impl crate::Host for Host {}

    fn page(width: f32) -> Harness<'static, Option<LauncherUi>> {
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(width, 900.0)).build_ui_state(
                |ui, state: &mut Option<LauncherUi>| {
                    if state.is_none() {
                        let backend = super::tests::Recorder(Rc::new(RefCell::new(Vec::new())));
                        let mut launcher = LauncherUi::new(
                            ui.ctx(),
                            Box::new(backend),
                            Settings { language: "en".into(), notify: false, nightly_enabled: true, ..Default::default() },
                        );
                        launcher.nightly.active = true;
                        let photo = Arc::make_mut(launcher.nightly.entries.iter_mut().find(|entry| entry.app.id == "photocraft").unwrap());
                        photo.latest =
                            Some(LatestRelease::Found(artcraft_launcher_core::Release { tag: format!("v{VERSION}"), ..Default::default() }));
                        *state = Some(launcher);
                    }
                    if let Some(launcher) = state {
                        launcher.logic(&ui.ctx().clone(), &mut Host);
                        launcher.ui(ui, &mut Host);
                    }
                },
                None,
            );
        harness.run_steps(5);
        harness
    }

    #[test]
    fn a_long_switch_label_is_cut_short_and_keeps_its_full_name() {
        const LONG: &str = "Сборки для разработчиков с ночными изменениями";
        let mut harness = Harness::new_ui_state(
            |ui, active: &mut bool| {
                channel_switch(ui, active, ["Stable", LONG]);
            },
            false,
        );
        assert!(harness.try_run().is_ok(), "measuring the labels doesn't ask for frame after frame");
        let tab = harness.get_by_label(LONG);
        assert!(tab.rect().width() <= CHANNEL_LABEL_MAX + CHANNEL_LABEL_PAD + 0.5, "the label is capped: {:?}", tab.rect());
        tab.click();
        harness.run_steps(2);
        assert!(*harness.state(), "the cut-short tab still switches");
        let stable = harness.get_by_label("Stable").rect();
        assert!(stable.width() < CHANNEL_LABEL_MAX, "a short label keeps its own width: {stable:?}");
    }

    /// The Sort combobox: its name is "<order>, Sort", so it is found by role and suffix.
    fn sort_rect(harness: &Harness<'static, Option<LauncherUi>>) -> egui::Rect {
        harness
            .get_all_by_role(egui::accesskit::Role::ComboBox)
            .find(|node| node.accesskit_node().label().is_some_and(|label| label.ends_with(", Sort")))
            .unwrap()
            .rect()
    }

    #[test]
    fn toolbar_keeps_sort_left_and_actions_right_without_a_title_at_any_width() {
        for width in [1120.0, 432.0] {
            let harness = page(width);
            let sort = sort_rect(&harness);
            let settings = harness.get_by_label("Nightly settings").rect();
            let check = harness.get_by_label("Check for updates").rect();
            let view = harness.get_by_role_and_label(egui::accesskit::Role::Button, "View").rect();
            // Laid out like Apps: Sort | ... | Nightly settings, refresh, view at the far edge.
            assert!(sort.right() <= settings.left(), "{width}: Sort stays left of the actions: {sort:?} / {settings:?}");
            assert!(check.right() <= view.left(), "{width}: {check:?} {view:?}");
            assert!(view.right() <= width, "{width}: controls stay within the viewport: {view:?}");
            for rect in [sort, check] {
                assert!((rect.center().y - view.center().y).abs() <= 1.0, "{width}: one toolbar row: {rect:?} / {view:?}");
            }
            // Nightly settings is on that row, left of refresh, wherever the row has room for it
            // beside Sort and the lock joined to Sort. Where it has none, the button is on a row
            // of its own below (`the_toolbar_takes_a_second_row_where_one_is_too_narrow`).
            let lock = harness.get_by_label("Unlock card order").rect();
            let on_the_row = (settings.center().y - view.center().y).abs() <= 1.0;
            assert!(on_the_row || width < 1120.0, "{width}: a wide toolbar is one row: {settings:?} / {view:?}");
            if on_the_row {
                assert!(lock.right() <= settings.left() && settings.right() <= check.left(), "{width}: {lock:?} {settings:?} {check:?}");
            } else {
                assert!(settings.top() >= sort.bottom() && settings.right() <= view.right(), "{width}: a second row at the right: {settings:?}");
            }
        }
    }

    #[test]
    fn opening_a_search_hit_leaves_the_nightly_page() {
        for width in [1300.0, 560.0] {
            let mut harness = page(width);
            harness.state_mut().as_mut().unwrap().preview_font_library(Vec::new());
            harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
            harness.run_steps(2);
            let field = harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search apps");
            assert!(field.accesskit_node().is_focused(), "{width}: shortcut focuses search on Nightly");
            field.type_text("PhotoCraft");
            harness.run_steps(2);
            harness.key_press(egui::Key::Enter);
            harness.run_steps(2);
            let launcher = harness.state().as_ref().unwrap();
            assert_eq!(launcher.detail.as_deref(), Some("photocraft"), "{width}: the search hit opens its app");
            assert!(!launcher.nightly.active, "the opened app shows instead of the Nightly page");
        }
    }

    #[test]
    fn build_line_shows_the_short_build_inside_the_card_and_the_exact_version_on_hover() {
        let mut harness = page(432.0);
        let line = harness.get_by_label_contains("Build ace4bfc");
        let text = line.accesskit_node().value().unwrap_or_default();
        assert!(text.starts_with("Last seen · ") && text.contains("2026"), "state, build id and day read together: {text}");
        assert!(line.rect().right() < 432.0, "the build line stays inside the card: {:?}", line.rect());
        assert!(harness.query_by_label_contains(VERSION).is_none(), "the long identifier is one hover away, not on the card");
        line.hover();
        harness.run_steps(4);
        harness.get_by_label_contains(VERSION);
    }

    #[test]
    fn build_line_shows_the_exact_version_on_keyboard_focus() {
        let mut harness = page(432.0);
        assert!(harness.query_by_label_contains(VERSION).is_none());
        harness.get_by_label_contains("Build ace4bfc").focus();
        harness.run_steps(4);
        harness.get_by_label_contains(VERSION);
    }

    #[test]
    fn toolbar_reaches_nightly_settings_by_keyboard_where_the_channel_turns_off() {
        let mut harness = page(1180.0);
        harness.get_by_label("Nightly settings").focus();
        harness.run_steps(2);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        assert!(matches!(harness.state().as_ref().unwrap().dialog, Some(crate::app::Dialog::Settings)), "the button opens Settings");
        // The channel switch is only in Settings now; turning it off there leaves the channel.
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Advanced").click();
        harness.run_steps(3);
        harness.get_by_label("Turn off Nightly builds").focus();
        harness.run_steps(2);
        harness.key_press(egui::Key::Space);
        harness.run_steps(3);
        assert!(!harness.state().as_ref().unwrap().settings.nightly_enabled);
    }

    #[test]
    fn a_table_column_sort_from_apps_reads_as_name_order_on_nightly() {
        let mut harness = page(1180.0);
        let settings = &mut harness.state_mut().as_mut().unwrap().settings;
        (settings.view, settings.sort, settings.sort_descending) = (crate::settings::ViewMode::Table, crate::settings::SortKey::Description, true);
        harness.run_steps(3);
        // Nightly has no Description column: the caption names the order the list is really in.
        harness.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Name (A–Z), Sort");
    }

    #[test]
    fn the_build_line_leaves_out_the_apps_download_total() {
        let mut harness = page(1180.0);
        std::sync::Arc::make_mut(harness.state_mut().as_mut().unwrap().entries.iter_mut().find(|e| e.app.id == "photocraft").unwrap()).downloads =
            Some(1_250_000);
        harness.run_steps(3);
        harness.get_by_label_contains("Build ace4bfc");
        assert!(harness.query_by_label_contains("downloads").is_none(), "download totals belong to Apps cards not yet installed");
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;
    #[test]
    fn review_cached_catalog_install_action_expires_without_another_backend_event() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::{NodeT, Queryable};
        struct Host;
        impl crate::Host for Host {}
        let fake = FakeBackend::default();
        let now = 1_000_000;
        let until = now + 1;
        fake.now.set(now);
        let version = "0.23.1-nightly.20261121.20261121033640.1.gf0e5170d529c";
        fake.events.borrow_mut().extend([
            Event::Detected { app: "photocraft".into(), installed: None },
            Event::Installable { app: "photocraft".into(), installable: true },
            Event::Latest {
                app: "photocraft".into(),
                latest: LatestRelease::Found(artcraft_launcher_core::Release {
                    tag: format!("v{version}"),
                    version: artcraft_launcher_core::version::parse(version),
                    prerelease: true,
                    ..Default::default()
                }),
                from: Origin::ArtCraftApi,
            },
            Event::NightlyStatus {
                app: "photocraft".into(),
                status: NightlyStatus { attempted_at: Some(now), verified_at: Some(now), valid_until: Some(until), ..Default::default() },
            },
        ]);
        let bridge = fake.clone();
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1180.0, 900.0)).build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    let launcher = state.get_or_insert_with(|| {
                        let mut launcher = LauncherUi::new(
                            ui.ctx(),
                            Box::new(FakeBackend::default()),
                            Settings { language: "en".into(), nightly_enabled: true, notify: false, ..Default::default() },
                        );
                        launcher.nightly = NightlyState::new(Some(Box::new(bridge.clone())), None);
                        launcher.nightly.active = true;
                        launcher
                    });
                    launcher.logic(&ui.ctx().clone(), &mut Host);
                    launcher.ui(ui, &mut Host);
                },
                None,
            );
        harness.run_steps(5);
        assert!(!harness.get_by_label("Install").accesskit_node().is_disabled());
        assert!(fake.events.borrow().is_empty(), "the cached producer snapshot has been consumed");
        fake.now.set(until);
        harness.run_steps(3);
        harness.get_by_label("Install").focus();
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        let installs = || fake.sent.borrow().iter().filter(|command| matches!(command, Command::InstallOffer { .. })).count();
        assert!(installs() > 0, "the last accepted second still offers the exact-build install command");
        let before = installs();
        fake.now.set(until + 1);
        harness.run_steps(3);
        assert!(harness.query_by_label("Install").is_none(), "a cached Installable(true) cannot outlive its signed source");
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        assert_eq!(installs(), before, "the expired action cannot be invoked by keyboard");
    }

    #[test]
    fn review_followup_build_wait_restores_install_at_its_deadline_without_another_event() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        struct Host;
        impl crate::Host for Host {}
        for listing_expires_first in [false, true] {
            let fake = FakeBackend::default();
            let now = 1_000_000;
            let wait_until = now + 60;
            let valid_until = if listing_expires_first { wait_until - 1 } else { now + 3600 };
            fake.now.set(now);
            let version = "0.23.1-nightly.20261121.20261121033640.1.gf0e5170d529c";
            fake.events.borrow_mut().extend([
                Event::Detected { app: "photocraft".into(), installed: None },
                Event::Installable { app: "photocraft".into(), installable: true },
                Event::Latest {
                    app: "photocraft".into(),
                    latest: LatestRelease::Found(artcraft_launcher_core::Release {
                        tag: format!("v{version}"),
                        version: artcraft_launcher_core::version::parse(version),
                        prerelease: true,
                        ..Default::default()
                    }),
                    from: Origin::ArtCraftApi,
                },
                Event::NightlyStatus {
                    app: "photocraft".into(),
                    status: NightlyStatus {
                        attempted_at: Some(now),
                        verified_at: Some(now),
                        verification_retry_at: Some(wait_until),
                        valid_until: Some(valid_until),
                        ..Default::default()
                    },
                },
            ]);
            let bridge = fake.clone();
            let mut harness =
                Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1180.0, 900.0)).build_ui_state(
                    move |ui, state: &mut Option<LauncherUi>| {
                        let launcher = state.get_or_insert_with(|| {
                            let mut launcher = LauncherUi::new(
                                ui.ctx(),
                                Box::new(FakeBackend::default()),
                                Settings { language: "en".into(), nightly_enabled: true, notify: false, ..Default::default() },
                            );
                            launcher.nightly = NightlyState::new(Some(Box::new(bridge.clone())), None);
                            launcher.nightly.active = true;
                            launcher
                        });
                        launcher.logic(&ui.ctx().clone(), &mut Host);
                        launcher.ui(ui, &mut Host);
                    },
                    None,
                );
            harness.run_steps(5);
            assert!(harness.query_by_label("Install").is_none(), "the descriptor wait holds Install (expires first: {listing_expires_first})");
            assert!(fake.events.borrow().is_empty());
            fake.now.set(wait_until);
            harness.run_steps(3);
            let install = harness.query_by_label("Install");
            if listing_expires_first {
                assert!(install.is_none(), "a listing that expired during the wait stays ineligible");
            } else {
                install.expect("the wait ending restores Install without another backend event").focus();
                harness.key_press(egui::Key::Enter);
                harness.run_steps(3);
                assert!(fake.sent.borrow().iter().any(|command| matches!(command, Command::InstallOffer { .. })));
            }
        }
    }

    use artcraft_launcher_core::protocol::{Capabilities, Origin, Source};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct FakeBackend {
        events: Rc<RefCell<Vec<Event>>>,
        sent: Rc<RefCell<Vec<Command>>>,
        now: Rc<Cell<i64>>,
        active_jobs: Rc<Cell<bool>>,
    }
    impl Backend for FakeBackend {
        fn has_active_jobs(&self) -> bool {
            self.active_jobs.get()
        }
        fn send(&mut self, command: Command) {
            self.sent.borrow_mut().push(command);
        }
        fn poll(&mut self) -> Vec<Event> {
            std::mem::take(&mut *self.events.borrow_mut())
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<Platform> {
            None
        }
        fn now(&self) -> i64 {
            self.now.get()
        }
    }
    #[test]
    fn review_probe_nightly_jobs_block_quit_before_progress_through_off_until_terminal() {
        let fake = FakeBackend::default();
        let stable = FakeBackend::default();
        let ctx = egui::Context::default();
        let mut ui = LauncherUi::new(&ctx, Box::new(stable), Settings { language: "en".into(), ..Default::default() });
        ui.nightly = NightlyState::new(Some(Box::new(fake.clone())), None);
        let mut settings = Settings { nightly_enabled: true, ..Default::default() };
        assert!(!ui.busy());
        fake.active_jobs.set(true); // Native admission has happened; no progress event exists yet.
        assert!(ui.busy());
        fake.events.borrow_mut().push(Event::Progress { app: "photocraft".into(), phase: artcraft_launcher_core::protocol::JobPhase::Removing });
        ui.nightly.logic(&settings);
        assert!(ui.nightly.entries.iter().find(|entry| entry.app.id == "photocraft").unwrap().job.is_some());
        settings.nightly_enabled = false;
        ui.nightly.logic(&settings);
        assert!(ui.busy());
        fake.active_jobs.set(false);
        fake.events.borrow_mut().push(Event::NightlyJobFinished {
            app: "photocraft".into(),
            operation: NightlyOperation::Uninstall,
            result: Ok("finished".into()),
        });
        ui.nightly.logic(&settings);
        assert!(!ui.busy());
        fake.events.borrow_mut().push(Event::CheckStarted);
        ui.nightly.logic(&settings);
        assert!(ui.nightly.checking);
        assert!(!ui.busy());
        fake.events.borrow_mut().push(Event::Progress { app: "photocraft".into(), phase: artcraft_launcher_core::protocol::JobPhase::Installing });
        ui.nightly.logic(&settings);
        assert!(ui.busy());
        fake.events.borrow_mut().push(Event::NightlyJobFinished {
            app: "photocraft".into(),
            operation: NightlyOperation::Install,
            result: Err("cancelled".into()),
        });
        ui.nightly.logic(&settings);
        assert!(!ui.busy());
    }

    fn status(attempted_at: i64, verified_at: i64, stale: bool, retry_at: Option<i64>) -> Event {
        Event::NightlyStatus {
            app: "photocraft".into(),
            status: NightlyStatus {
                attempted_at: Some(attempted_at),
                verified_at: Some(verified_at),
                stale,
                retry_at,
                verification_retry_at: None,
                valid_from: None,
                valid_until: None,
                message: stale.then(|| "offline".into()),
            },
        }
    }
    fn found() -> Event {
        Event::Latest {
            app: "photocraft".into(),
            latest: LatestRelease::Found(artcraft_launcher_core::Release {
                tag: "v0.23.1-nightly.20261120.1.1.gace4bfc68195".into(),
                ..Default::default()
            }),
            from: Origin::GitHub,
        }
    }
    fn finished(at: i64) -> Event {
        Event::CheckFinished { at, source: Source::GitHubApi, rate_limited_until: None }
    }
    fn checks(fake: &FakeBackend) -> usize {
        fake.sent.borrow().iter().filter(|command| matches!(command, Command::CheckForUpdates { .. })).count()
    }

    #[test]
    fn review_build_verification_wait_does_not_pause_scheduled_catalog_or_other_apps() {
        let fake = FakeBackend::default();
        fake.now.set(5000);
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        let settings = Settings { nightly_enabled: true, ..Default::default() };
        fake.events.borrow_mut().extend([
            Event::NightlyStatus {
                app: "photocraft".into(),
                status: NightlyStatus {
                    attempted_at: Some(100),
                    verified_at: Some(100),
                    verification_retry_at: Some(9000),
                    stale: true,
                    message: Some("descriptor server limited".into()),
                    ..Default::default()
                },
            },
            Event::Installable { app: "photocraft".into(), installable: false },
            Event::NightlyStatus { app: "filmcraft".into(), status: NightlyStatus { verified_at: Some(5000), ..Default::default() } },
            Event::Installable { app: "filmcraft".into(), installable: true },
            finished(100),
        ]);
        state.logic(&settings);
        assert_eq!(checks(&fake), 1, "one build’s descriptor deadline is not a catalog hold");
        assert!(fake.sent.borrow().iter().any(|command| matches!(command, Command::CheckForUpdates { force: false })));
        assert_eq!(state.entries.iter().find(|entry| entry.app.id == "photocraft").unwrap().installable, Some(false));
        assert_eq!(state.entries.iter().find(|entry| entry.app.id == "filmcraft").unwrap().installable, Some(true));
        assert!(state.statuses["photocraft"].verification_retry_at.is_some_and(|until| until > fake.now.get()));
    }

    #[test]
    fn review_followup_expired_offer_asks_for_one_revalidation_before_the_hourly_gate() {
        let fake = FakeBackend::default();
        fake.now.set(5000);
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        let settings = Settings { nightly_enabled: true, ..Default::default() };
        let status = |attempted: i64| Event::NightlyStatus {
            app: "photocraft".into(),
            status: NightlyStatus { attempted_at: Some(attempted), verified_at: Some(4000), valid_until: Some(4900), ..Default::default() },
        };
        fake.events.borrow_mut().extend([status(4000), finished(4000)]);
        state.logic(&settings);
        assert_eq!(checks(&fake), 1, "an offer that expired after its last check is revalidated before the hourly gate");
        // The revalidation ran, but the signed source is still past its bound: wait for the hourly gate.
        fake.events.borrow_mut().extend([Event::CheckStarted, status(5050), finished(5050)]);
        fake.now.set(5100);
        state.logic(&settings);
        fake.now.set(5200);
        state.logic(&settings);
        assert_eq!(checks(&fake), 1, "a source that stays stale is not polled again before the hourly gate");
    }

    #[test]
    fn failed_after_success_stops_spinner_without_advancing_verified_time_or_losing_selection() {
        let fake = FakeBackend::default();
        fake.now.set(100);
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        let settings = Settings { nightly_enabled: true, ..Default::default() };
        fake.events.borrow_mut().extend([Event::CheckStarted, found(), status(100, 100, false, None), finished(100)]);
        state.logic(&settings);
        let previous = state.entries.iter().find(|entry| entry.app.id == "photocraft").unwrap().latest.clone();
        fake.now.set(200);
        fake.events.borrow_mut().extend([
            Event::CheckStarted,
            Event::Latest { app: "photocraft".into(), latest: LatestRelease::Failed("offline".into()), from: Origin::ArtCraftApi },
            status(200, 100, true, Some(600)),
            finished(201),
        ]);
        let toasts = state.logic(&settings);
        assert_eq!(toasts.len(), 1);
        assert!(toasts[0].contains("PhotoCraft") && toasts[0].contains("offline"));
        fake.events.borrow_mut().push(status(200, 100, true, Some(600)));
        assert!(state.logic(&settings).is_empty(), "replaying status must not raise another toast");
        let entry = state.entries.iter().find(|entry| entry.app.id == "photocraft").unwrap();
        assert_eq!(entry.latest, previous);
        assert_eq!(entry.origin, Some(Origin::GitHub));
        assert_eq!(entry.installable, Some(false));
        assert!(!state.checking);
        assert_eq!(state.checked_at, Some(100));
        assert_eq!(state.attempted_at, Some(200));
        assert!(state.statuses["photocraft"].stale);
        assert_eq!(state.statuses["photocraft"].message.as_deref(), Some("offline"));
    }

    #[test]
    fn a_budget_hold_is_shown_as_waiting_and_cleared_by_the_next_check() {
        let fake = FakeBackend::default();
        fake.now.set(1000);
        let hold = Event::CheckFinished { at: 1000, source: Source::GitHubApi, rate_limited_until: Some(1000 + 60 * 60) };
        fake.events.borrow_mut().extend([Event::CheckStarted, hold]);
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        state.logic(&Settings::default());
        assert_eq!(state.held_back_until, Some(1000 + 60 * 60), "a held-back sweep says when the catalog is asked again");
        let (hour, minute) = crate::local_time::clock(1000 + 60 * 60);
        assert_eq!(held_back_line(state.held_back_until, 1000).as_deref(), Some(format!("Next check at {hour:02}:{minute:02}").as_str()));
        assert_eq!(held_back_line(state.held_back_until, 1000 + 60 * 60), None, "a hold that has passed says nothing");
        fake.events.borrow_mut().push(Event::CheckStarted);
        state.logic(&Settings::default());
        assert_eq!(state.held_back_until, None, "the next check clears it");
    }

    #[test]
    fn an_expired_budget_hold_makes_the_next_check_eligible_without_waiting_the_hour() {
        let fake = FakeBackend::default();
        fake.now.set(1000);
        // A sweep that ran and found nothing, held back by the launcher's budget until 1600.
        fake.events.borrow_mut().extend([
            Event::CheckStarted,
            status(400, 400, true, None),
            Event::CheckFinished { at: 1000, source: Source::GitHubApi, rate_limited_until: Some(1600) },
        ]);
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        let enabled = Settings { nightly_enabled: true, ..Default::default() };
        fake.now.set(1599);
        state.logic(&enabled);
        assert_eq!(checks(&fake), 0, "still inside the hold");
        fake.now.set(1600);
        state.logic(&enabled);
        assert_eq!(checks(&fake), 1, "the hold has passed, so ask now instead of waiting for the hourly gate");
        assert_eq!(state.held_back_until, None, "the hold is spent once it has been answered");
        fake.now.set(1601);
        state.logic(&enabled);
        assert_eq!(checks(&fake), 1, "unacknowledged requests still coalesce");
    }

    #[test]
    fn a_hold_left_by_a_partly_refused_sweep_is_waited_out_and_then_asks_for_the_deferred_app() {
        // One sweep: PhotoCraft's Nightly verified, then the launcher's budget refused the rest, so
        // the backend deferred FilmCraft (its attempt time is put back, which is what makes it due
        // again). The page must not ask before the hold expires, must ask at the moment it does, and
        // every other guard must still stand.
        let fake = FakeBackend::default();
        fake.now.set(1000);
        let deferred = Event::NightlyStatus {
            app: "filmcraft".into(),
            status: NightlyStatus {
                attempted_at: None,
                verified_at: None,
                retry_at: None,
                verification_retry_at: None,
                valid_from: None,
                valid_until: None,
                stale: false,
                message: None,
            },
        };
        fake.events.borrow_mut().extend([
            Event::CheckStarted,
            status(1000, 1000, false, None),
            deferred,
            Event::CheckFinished { at: 1000, source: Source::GitHubApi, rate_limited_until: Some(1600) },
        ]);
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        let enabled = Settings { nightly_enabled: true, ..Default::default() };

        // Inside the hold: the hourly gate alone would also say no, so this only proves patience.
        fake.now.set(1599);
        state.logic(&enabled);
        assert_eq!(checks(&fake), 0, "nothing is asked while the budget is still holding the sweep");

        // The deferred app is due at the backend (its attempt time was put back); the page asks now
        // rather than waiting the rest of the hour, and the sweep that runs picks it up.
        fake.now.set(1600);
        state.logic(&enabled);
        assert_eq!(checks(&fake), 1, "the hold has expired, so ask for the deferred app");
        assert_eq!(state.held_back_until, None, "the hold is spent once it has been answered");

        // Coalescing: an unacknowledged request is not repeated.
        fake.now.set(1601);
        state.logic(&enabled);
        assert_eq!(checks(&fake), 1, "a request already sent is coalesced for sixty seconds");

        // Consent still wins: with Nightly switched off, an expired hold asks nothing.
        let fake = FakeBackend::default();
        fake.now.set(2000);
        fake.events
            .borrow_mut()
            .extend([Event::CheckStarted, Event::CheckFinished { at: 2000, source: Source::GitHubApi, rate_limited_until: Some(2500) }]);
        let mut off = NightlyState::new(Some(Box::new(fake.clone())), None);
        fake.now.set(2600);
        off.logic(&Settings::default());
        assert_eq!(checks(&fake), 0, "consent is not inferred from an expired budget hold");

        // A server's own backoff still holds the page back even when the launcher's hold has passed.
        let fake = FakeBackend::default();
        fake.now.set(3000);
        fake.events.borrow_mut().extend([
            Event::CheckStarted,
            status(3000, 3000, false, Some(3600)),
            Event::CheckFinished { at: 3000, source: Source::GitHubApi, rate_limited_until: Some(3100) },
        ]);
        let mut backed_off = NightlyState::new(Some(Box::new(fake.clone())), None);
        fake.now.set(3100);
        backed_off.logic(&enabled);
        assert_eq!(checks(&fake), 0, "an app's server backoff still gates the request");
        fake.now.set(3600);
        backed_off.logic(&enabled);
        assert_eq!(checks(&fake), 1, "and the request goes once the server's backoff is over");

        // A hold still in the future is honoured, not treated as expired.
        let fake = FakeBackend::default();
        fake.now.set(4000);
        // An attempt just now, so the hourly gate itself says no, and a hold ten minutes out.
        fake.events.borrow_mut().extend([
            Event::CheckStarted,
            status(4000, 4000, false, None),
            Event::CheckFinished { at: 4000, source: Source::GitHubApi, rate_limited_until: Some(4600) },
        ]);
        let mut later = NightlyState::new(Some(Box::new(fake.clone())), None);
        later.logic(&enabled);
        assert_eq!(checks(&fake), 0, "a future hold is waited out");
        fake.now.set(4600);
        later.logic(&enabled);
        assert_eq!(checks(&fake), 1, "and asking resumes when it passes");
    }

    #[test]
    fn a_future_hold_holds_even_when_the_hourly_gate_would_ask() {
        // Two shapes of an already-due page: an attempt long enough ago, and no attempt at all.
        for attempt in [Some(-2600), None] {
            let fake = FakeBackend::default();
            fake.now.set(1000);
            let mut events = vec![Event::CheckStarted];
            if let Some(at) = attempt {
                events.push(status(at, at, false, None));
            }
            events.push(Event::CheckFinished { at: 1000, source: Source::GitHubApi, rate_limited_until: Some(1600) });
            fake.events.borrow_mut().extend(events);
            let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
            let enabled = Settings { nightly_enabled: true, ..Default::default() };
            fake.now.set(1599);
            state.logic(&enabled);
            assert_eq!(checks(&fake), 0, "{attempt:?}: a running hold is honoured though the hourly gate says yes");
            fake.now.set(1600);
            state.logic(&enabled);
            assert_eq!(checks(&fake), 1, "{attempt:?}: and asking resumes the moment it passes");
        }
    }

    #[test]
    fn completion_without_verified_status_never_claims_success() {
        let fake = FakeBackend::default();
        fake.now.set(100);
        fake.events.borrow_mut().extend([Event::CheckStarted, finished(100)]);
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        state.logic(&Settings::default());
        assert!(!state.checking);
        assert_eq!(state.checked_at, None);
        assert_eq!(state.attempted_at, None);
        assert_eq!(checks(&fake), 0);
    }

    #[test]
    fn persisted_attempt_controls_hourly_boundary_independently_of_stable_and_clock_rollback() {
        for check_every in [crate::settings::CheckEvery::Hour, crate::settings::CheckEvery::Day, crate::settings::CheckEvery::Never] {
            let fake = FakeBackend::default();
            fake.events.borrow_mut().push(status(1000, 500, true, None));
            fake.now.set(1000 + 60 * 60 - 1);
            let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
            let settings = Settings { nightly_enabled: true, check_every, ..Default::default() };
            state.logic(&settings);
            assert_eq!(checks(&fake), 0, "restart polls persisted scheduling metadata before any request");
            assert!(state.entries.iter().all(|entry| entry.latest.is_none()), "metadata never recreates a release body");
            fake.now.set(1000 + 60 * 60);
            state.logic(&settings);
            assert_eq!(checks(&fake), 1);
            state.logic(&settings);
            assert_eq!(checks(&fake), 1, "an unacknowledged request is throttled, not recorded as an actual attempt");
            // Roll back far enough that the saved actual attempt remains in the future
            // throughout the short request-coalescing boundary below.
            fake.now.set(900);
            for _ in 0..3 {
                state.logic(&settings);
            }
            assert_eq!(checks(&fake), 2, "future attempt is due, but a future request resets only once after rollback");
            fake.now.set(900 + 59);
            state.logic(&settings);
            assert_eq!(checks(&fake), 2, "unacknowledged requests coalesce for sixty seconds");
            fake.now.set(900 + 60);
            state.logic(&settings);
            assert_eq!(checks(&fake), 3, "an unacknowledged request can be retried after the short coalescing window");
            assert_eq!(state.attempted_at, Some(1000));
            assert_eq!(state.checked_at, Some(500));
            fake.events.borrow_mut().push(status(960, 500, true, None));
            state.logic(&settings);
            assert_eq!(state.attempted_at, Some(960));
            assert_eq!(state.checked_at, Some(500));
            fake.now.set(960 + 60 * 60 - 1);
            state.logic(&settings);
            assert_eq!(checks(&fake), 3, "a confirmed actual attempt restores the hourly policy");
            fake.now.set(960 + 60 * 60);
            state.logic(&settings);
            assert_eq!(checks(&fake), 4);
        }
    }

    #[test]
    fn server_backoff_defers_due_automatic_requests() {
        let fake = FakeBackend::default();
        let retry = 1000 + 8 * 60 * 60;
        fake.now.set(retry - 1);
        fake.events.borrow_mut().push(status(1000, 500, true, Some(retry)));
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        let settings = Settings { nightly_enabled: true, ..Default::default() };
        state.logic(&settings);
        assert_eq!(checks(&fake), 0);
        fake.now.set(retry);
        state.logic(&settings);
        assert_eq!(checks(&fake), 1);
    }

    #[test]
    fn scheduling_recovery_exposes_checked_time_without_hiding_a_storage_refusal() {
        let fake = FakeBackend::default();
        let now = 1000;
        fake.now.set(now);
        let settings = Settings { language: "en".into(), nightly_enabled: true, ..Default::default() };
        let mut ui = LauncherUi::new(&egui::Context::default(), Box::new(FakeBackend::default()), settings.clone());
        ui.nightly = NightlyState::new(Some(Box::new(fake.clone())), None);
        let check_error = || Event::NightlyScheduling { app: "photocraft".into(), result: Err("controlled scheduling write refusal".into()) };
        let recovered = || Event::NightlyScheduling { app: "photocraft".into(), result: Ok(()) };
        let room = "Developer builds need attention.";
        fake.events.borrow_mut().push(check_error());
        ui.nightly.logic(&settings);
        assert_eq!(ui.nightly_check_status(now).as_deref(), Some(room));

        // The Native replay contract: explicit no-build, non-installable, and a fresh timestamp.
        for entry in &ui.nightly.entries {
            fake.events.borrow_mut().extend([
                Event::Installable { app: entry.app.id.into(), installable: false },
                Event::Latest { app: entry.app.id.into(), latest: LatestRelease::None, from: Origin::GitHub },
                Event::NightlyStatus {
                    app: entry.app.id.into(),
                    status: NightlyStatus { attempted_at: Some(now), verified_at: Some(now), ..Default::default() },
                },
            ]);
        }
        fake.events.borrow_mut().push(finished(now));
        ui.nightly.logic(&settings);
        assert_eq!(ui.nightly_check_status(now).as_deref(), Some(room), "latest status and CheckFinished do not prove local recovery");
        fake.events.borrow_mut().push(recovered());
        ui.nightly.logic(&settings);
        assert_eq!(ui.nightly_check_status(now).as_deref(), Some("No developer builds available · checked just now"));
        assert!(ui.nightly.entries.iter().all(|entry| entry.installable == Some(false)));
        assert!(ui.nightly_check_status(now + NightlyStatus::FRESH_FOR).is_none(), "old absences are not current even without another event");

        let storage = "The profile folder contains an alias.";
        fake.events.borrow_mut().extend([
            check_error(),
            Event::Notice { app: "photocraft".into(), result: Err(storage.into()) },
            recovered(),
            finished(now),
        ]);
        ui.nightly.logic(&settings);
        assert!(ui.nightly.scheduling_error.is_none());
        assert_eq!(ui.nightly_check_status(now).as_deref(), Some(room));
        assert!(ui.nightly.storage_notices.iter().any(|(_, error)| error == storage));
    }

    #[test]
    fn check_status_uses_check_time_when_not_listed_apps_anchor_verified_at_to_catalog_age() {
        let fake = FakeBackend::default();
        let published_at = 1_000;
        let now = published_at + 6 * 60;
        let omission_valid_until = published_at + 2 * 60 * 60 - 1;
        fake.now.set(now);
        let settings = Settings { language: "en".into(), nightly_enabled: true, ..Default::default() };
        let mut ui = LauncherUi::new(&egui::Context::default(), Box::new(FakeBackend::default()), settings.clone());
        ui.nightly = NightlyState::new(Some(Box::new(fake.clone())), None);
        assert!(ui.nightly.entries.len() >= 2);

        for (index, entry) in ui.nightly.entries.iter().enumerate() {
            let (latest, status) = if index == 0 {
                (
                    LatestRelease::Found(artcraft_launcher_core::Release::default()),
                    NightlyStatus {
                        attempted_at: Some(now),
                        verified_at: Some(now),
                        valid_from: Some(published_at),
                        valid_until: Some(published_at + 2 * 60 * 60),
                        ..Default::default()
                    },
                )
            } else {
                (
                    LatestRelease::None,
                    NightlyStatus {
                        attempted_at: Some(now),
                        verified_at: Some(published_at),
                        valid_until: Some(omission_valid_until),
                        ..Default::default()
                    },
                )
            };
            fake.events.borrow_mut().extend([
                Event::Latest { app: entry.app.id.into(), latest, from: Origin::ArtCraftApi },
                Event::NightlyStatus { app: entry.app.id.into(), status },
            ]);
        }
        fake.events.borrow_mut().push(finished(now));
        ui.nightly.logic(&settings);

        assert_eq!(
            ui.nightly_check_status(now).as_deref(),
            Some("Checked just now"),
            "fresh NotListed omissions must not pin the summary to an older catalog generation time"
        );
        assert_eq!(ui.nightly_check_status(now + 3 * 60).as_deref(), Some("Checked 3 min ago"));
        assert!(
            ui.nightly_check_status(omission_valid_until + 1).is_none(),
            "NotListed expiry must remain anchored to the signed catalog publication time"
        );

        // If every app is NotListed and the clock rolls back before `attempted_at` (still after
        // `published_at`), fall back to `verified_at` rather than trusting a future attempt time.
        let first_id = ui.nightly.entries[0].app.id.to_owned();
        fake.events.borrow_mut().extend([
            Event::Latest { app: first_id.clone(), latest: LatestRelease::None, from: Origin::ArtCraftApi },
            Event::NightlyStatus {
                app: first_id,
                status: NightlyStatus {
                    attempted_at: Some(now),
                    verified_at: Some(published_at),
                    valid_until: Some(omission_valid_until),
                    ..Default::default()
                },
            },
        ]);
        ui.nightly.logic(&settings);
        assert_eq!(ui.nightly_check_status(now).as_deref(), Some("No developer builds available · checked just now"));
        assert_eq!(ui.nightly_check_status(published_at + 2 * 60).as_deref(), Some("No developer builds available · checked 2 min ago"));
    }

    #[test]
    fn storage_refusals_deduplicate_only_the_same_app_and_reason() {
        let fake = FakeBackend::default();
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        let why = "The profile folder contains an alias.";
        for app in ["photocraft", "photocraft", "gridcraft"] {
            fake.events.borrow_mut().push(Event::Notice { app: app.into(), result: Err(why.into()) });
        }
        state.logic(&Settings::default());
        for app in ["photocraft", "gridcraft"] {
            assert_eq!(
                state.storage_notices.iter().filter(|(id, reason)| id == app && reason == why).count(),
                1,
                "each unresolved app keeps its own refusal"
            );
        }
    }

    #[test]
    fn unusable_storage_errors_never_open_the_destination_without_consent() {
        let fake = FakeBackend::default();
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        let refusal = "Developer build storage is unavailable: the nightly folder contains an alias.";
        fake.events.borrow_mut().push(Event::Notice { app: "photocraft".into(), result: Err(refusal.into()) });
        state.logic(&Settings::default());
        assert!(!state.destination_visible(false), "an error is not consent");
        assert!(state.destination_visible(true));
        assert!(state.storage_notices.iter().any(|(_, notice)| notice == refusal), "after consent the page can show the scoped refusal");
    }

    #[test]
    fn failed_open_and_refused_request_do_not_clear_same_app_uninstall_progress() {
        let fake = FakeBackend::default();
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        fake.events.borrow_mut().extend([
            Event::NightlyJobFinished { app: "photocraft".into(), operation: NightlyOperation::Open, result: Err("controlled spawn failure".into()) },
            Event::Progress { app: "photocraft".into(), phase: JobPhase::Removing },
            Event::NightlyJobRefused { app: "photocraft".into(), operation: NightlyOperation::Install, error: "controlled admission refusal".into() },
        ]);
        let toasts = state.logic(&Settings::default());
        assert_eq!(
            toasts,
            [
                "Couldn’t open the PhotoCraft developer build: controlled spawn failure",
                "Couldn’t finish installing the PhotoCraft developer build: controlled admission refusal",
            ]
        );
        assert_eq!(state.entries.iter().find(|entry| entry.app.id == "photocraft").unwrap().job, Some(JobPhase::Removing));
        assert!(state.busy());
        fake.events.borrow_mut().push(Event::NightlyJobFinished {
            app: "photocraft".into(),
            operation: NightlyOperation::Uninstall,
            result: Ok("removed".into()),
        });
        assert!(state.logic(&Settings::default()).is_empty());
        assert!(!state.busy());
    }

    #[test]
    fn reveal_and_last_copy_removal_failures_toast_once_even_while_off() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        const REVEAL: &str = "Couldn’t show the PhotoCraft developer build: The folder could not be opened.";
        const REMOVE: &str = "Couldn’t finish uninstalling the PhotoCraft developer build: Could not save the removal record.";
        struct Host;
        impl crate::Host for Host {}
        let fake = FakeBackend::default();
        fake.now.set(1000);
        fake.events.borrow_mut().extend([
            Event::Detected {
                app: "photocraft".into(),
                installed: Some(artcraft_launcher_core::Installed {
                    version: None,
                    source: artcraft_launcher_core::InstallSource::Launcher,
                    location: "/fixtures/PhotoCraft Nightly".into(),
                    package: None,
                    externally_managed: false,
                    origin: None,
                    installation: None,
                }),
            },
            Event::Progress { app: "photocraft".into(), phase: JobPhase::Removing },
        ]);
        let backend = fake.clone();
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(560.0, 900.0)).build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    let launcher = state.get_or_insert_with(|| {
                        let mut launcher = LauncherUi::new(
                            ui.ctx(),
                            Box::new(FakeBackend::default()),
                            Settings { language: "en".into(), notify: false, ..Default::default() },
                        );
                        launcher.nightly = NightlyState::new(Some(Box::new(backend.clone())), None);
                        launcher.nightly.active = true;
                        launcher
                    });
                    launcher.logic(ui.ctx(), &mut Host);
                    launcher.ui(ui, &mut Host);
                },
                None,
            );
        harness.run_steps(5);
        harness.get_by_label("Removing…");
        fake.events.borrow_mut().extend([
            Event::NightlyRevealFailed { app: "photocraft".into(), error: "The folder could not be opened.".into() },
            Event::NightlyJobFinished { app: "gridcraft".into(), operation: NightlyOperation::Open, result: Ok("Fixture success.".into()) },
            status(1000, 1000, true, None),
        ]);
        harness.run_steps(5);
        assert_eq!(harness.get_all_by_label(REVEAL).count(), 1);
        let alert = harness.get_by_role(egui::accesskit::Role::Alert);
        alert.get_by_label(REVEAL);
        harness.get_by_label("Removing…");
        assert!(harness.query_by_label("Fixture success.").is_none());
        harness.get_by_label(REVEAL).click();
        harness.run_steps(4);
        assert!(harness.query_by_label(REVEAL).is_none(), "dismissal must not replay the failure");

        fake.events.borrow_mut().extend([
            Event::Detected { app: "photocraft".into(), installed: None },
            Event::NightlyJobFinished {
                app: "photocraft".into(),
                operation: NightlyOperation::Uninstall,
                result: Err("Could not save the removal record.".into()),
            },
        ]);
        harness.run_steps(6);
        assert!(harness.query_by_label("Nightly settings").is_none(), "off with no copies leaves the destination");
        harness.get_by_role(egui::accesskit::Role::Alert).get_by_label(REMOVE);
        assert_eq!(harness.get_all_by_label(REMOVE).count(), 1);
    }

    #[test]
    fn off_ignores_in_flight_discoveries_and_blocks_all_remote_actions() {
        let fake = FakeBackend::default();
        fake.now.set(1000);
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        fake.events.borrow_mut().extend([found(), status(100, 100, false, None), finished(100)]);
        state.logic(&Settings::default());
        assert!(!state.destination_visible(false));
        assert!(state.entries.iter().all(|entry| entry.latest.is_none()));
        assert_eq!(checks(&fake), 0);
        let enabled = Settings { nightly_enabled: true, ..Default::default() };
        fake.events.borrow_mut().push(found());
        state.logic(&enabled);
        let previous = state.entries.iter().find(|entry| entry.app.id == "photocraft").unwrap().latest.clone();
        fake.events.borrow_mut().push(Event::Latest { app: "photocraft".into(), latest: LatestRelease::None, from: Origin::GitHub });
        state.logic(&Settings::default());
        assert_eq!(state.entries.iter().find(|entry| entry.app.id == "photocraft").unwrap().latest, previous);
        fake.sent.borrow_mut().clear();
        state.send(Command::CheckForUpdates { force: true }, false);
        state.send(Command::Install { app: "photocraft".into() }, false);
        state.send(Command::InstallAll { apps: vec!["photocraft".into()] }, false);
        for _ in 0..3 {
            state.logic(&Settings::default());
        }
        assert!(fake.sent.borrow().is_empty());
    }

    #[test]
    fn expanded_diagnostics_keep_distinct_times_and_bounded_failure() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let fake = FakeBackend::default();
        fake.now.set(500);
        let mut value = NightlyStatus {
            attempted_at: Some(440),
            verified_at: Some(100),
            retry_at: Some(800),
            verification_retry_at: None,
            valid_from: None,
            valid_until: None,
            stale: true,
            message: Some("x".repeat(2000)),
        };
        fake.events.borrow_mut().push(Event::NightlyStatus { app: "photocraft".into(), status: value.clone() });
        let mut state = NightlyState::new(Some(Box::new(fake)), None);
        state.logic(&Settings::default());
        value = state.statuses["photocraft"].clone();
        assert_eq!(value.message.as_ref().unwrap().len(), 512);
        value.message = Some("offline".into());
        let mut harness = Harness::new_ui(move |ui| {
            crate::i18n::set_current(crate::i18n::Lang::EN);
            nightly_status_times(ui, &value, 500);
        });
        harness.run_steps(3);
        assert!(harness.query_by_label("Last verified: 6 min ago").is_some());
        assert!(harness.query_by_label("Last attempt: 1 min ago").is_some());
        // Message rendering is covered by the mixed-check popup test.
        assert!(harness.query_by_label("Retry available in 5 min").is_some());
    }

    #[test]
    fn indeterminate_uncatalogued_app_suppresses_toast_only_when_catalog_is_healthy_and_uninstalled() {
        const NO_CANDIDATE: &str = "The signed Developer Builds catalog is unavailable or has no current candidate. Refresh before installing; retained copies can still be opened.";
        let fake = FakeBackend::default();
        fake.now.set(1000);
        let mut state = NightlyState::new(Some(Box::new(fake.clone())), None);
        let settings = Settings { nightly_enabled: true, ..Default::default() };

        // Even when an unreleased app's indeterminate failure arrives before a healthy app's
        // catalog offer, CheckFinished suppresses the toast because the signed catalog loaded.
        fake.events.borrow_mut().extend([
            Event::CheckStarted,
            Event::Latest { app: "gridcraft".into(), latest: LatestRelease::Failed(NO_CANDIDATE.into()), from: Origin::ArtCraftApi },
            Event::NightlyStatus {
                app: "gridcraft".into(),
                status: NightlyStatus { attempted_at: Some(1000), stale: true, message: Some(NO_CANDIDATE.into()), ..Default::default() },
            },
            found(),
            status(1000, 1000, false, None),
            finished(1000),
        ]);
        let toasts = state.logic(&settings);
        assert!(toasts.is_empty(), "unreleased uncatalogued app must not toast when the catalog loaded: {toasts:?}");
        let grid = state.entries.iter().find(|entry| entry.app.id == "gridcraft").unwrap();
        let photo = state.entries.iter().find(|entry| entry.app.id == "photocraft").unwrap();
        assert!(!NightlyState::entry_visible(grid, true));
        assert!(NightlyState::entry_visible(photo, true));

        // If the app already has an installed nightly copy on disk, it stays visible and errors
        // are not suppressed.
        Arc::make_mut(state.entries.iter_mut().find(|entry| entry.app.id == "gridcraft").unwrap()).installed =
            Some(artcraft_launcher_core::Installed {
                version: artcraft_launcher_core::version::parse("0.23.1-nightly.20261120.1.1.gace4bfc68195"),
                source: artcraft_launcher_core::InstallSource::Launcher,
                location: "/apps/GridCraft Nightly".into(),
                package: None,
                externally_managed: false,
                origin: None,
                installation: None,
            });
        fake.events.borrow_mut().extend([
            Event::CheckStarted,
            Event::Latest { app: "gridcraft".into(), latest: LatestRelease::Failed(NO_CANDIDATE.into()), from: Origin::ArtCraftApi },
            finished(1000),
        ]);
        let toasts = state.logic(&settings);
        assert_eq!(toasts.len(), 1);
        assert!(toasts[0].contains("GridCraft"));
        let grid = state.entries.iter().find(|entry| entry.app.id == "gridcraft").unwrap();
        assert!(NightlyState::entry_visible(grid, true));

        // When the entire catalog is offline (no app has a fresh result), the offline failure still toasts.
        let offline_fake = FakeBackend::default();
        offline_fake.now.set(1000);
        let mut offline_state = NightlyState::new(Some(Box::new(offline_fake.clone())), None);
        offline_fake.events.borrow_mut().extend([
            Event::CheckStarted,
            Event::Latest { app: "photocraft".into(), latest: LatestRelease::Failed(NO_CANDIDATE.into()), from: Origin::ArtCraftApi },
            Event::Latest { app: "gridcraft".into(), latest: LatestRelease::Failed(NO_CANDIDATE.into()), from: Origin::ArtCraftApi },
            finished(1000),
        ]);
        let toasts = offline_state.logic(&settings);
        assert_eq!(toasts.len(), 1, "offline catalog must still surface a failure toast");
    }
}

#[cfg(test)]
mod polish_tests {
    use super::*;
    use crate::theme::ThemeChoice;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::cell::RefCell;
    use std::rc::Rc;

    const CURRENT: &str = "0.23.1-nightly.20261121.20261121033640.1.gf0e5170d529c";
    const OLDER: &str = "0.23.1-nightly.20261120.20261120211929.1.gace4bfc68195";
    const EARLIER_SAME_DAY: &str = "0.23.1-nightly.20261121.20261121033639.1.gf0e5170d529c";
    type Commands = Rc<RefCell<Vec<Command>>>;
    struct Host;
    impl crate::Host for Host {}

    /// The page's one card, or its "…" button: both are named "More actions for {name}", as on an
    /// Apps card, so the role tells them apart.
    fn more_actions<'a>(harness: &'a Harness<'static, Option<LauncherUi>>, role: egui::accesskit::Role) -> egui_kittest::Node<'a> {
        let mut found = harness.get_all_by_label_contains("More actions for").filter(|node| node.accesskit_node().role() == role);
        let node = found.next().unwrap_or_else(|| panic!("a {role:?} named More actions for …"));
        assert!(found.next().is_none(), "one {role:?} named More actions for …");
        node
    }

    fn card<'a>(harness: &'a Harness<'static, Option<LauncherUi>>) -> egui_kittest::Node<'a> {
        more_actions(harness, egui::accesskit::Role::Group)
    }

    /// Opens the card's menu, where Show in folder and Uninstall… live, the keyboard way: focus
    /// the card, then Shift+F10.
    fn open_more_menu(harness: &mut Harness<'static, Option<LauncherUi>>) {
        card(harness).focus();
        harness.run_steps(2);
        harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::F10);
        harness.run_steps(3);
    }

    /// Hovers the card's build line (found by its start), so its full version shows.
    fn hover_build_line(harness: &mut Harness<'static, Option<LauncherUi>>, start: &str) {
        harness.get_by_label_contains(start).hover();
        harness.run_steps(4);
    }

    #[derive(Clone)]
    struct Card {
        // None is no copy; Some(None) is a copy whose version could not be read.
        installed: Option<Option<&'static str>>,
        latest: Option<LatestRelease>,
        installable: Option<bool>,
        enabled: bool,
        status: Option<NightlyStatus>,
    }
    fn release(tag: &str) -> LatestRelease {
        LatestRelease::Found(artcraft_launcher_core::Release {
            tag: format!("v{tag}"),
            version: artcraft_launcher_core::version::parse(tag),
            prerelease: true,
            ..Default::default()
        })
    }
    fn current() -> Card {
        Card {
            installed: Some(Some(CURRENT)),
            latest: Some(release(CURRENT)),
            installable: Some(false),
            enabled: true,
            status: Some(NightlyStatus { attempted_at: Some(1000), verified_at: Some(1000), ..Default::default() }),
        }
    }
    fn page(width: f32, theme: ThemeChoice, card: Card, sent: Commands) -> Harness<'static, Option<LauncherUi>> {
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(width, 900.0)).build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    let launcher = state.get_or_insert_with(|| {
                        let stable = super::tests::Recorder(Rc::new(RefCell::new(Vec::new())));
                        let mut launcher = LauncherUi::new(
                            ui.ctx(),
                            Box::new(stable),
                            Settings { language: "en".into(), notify: false, theme, nightly_enabled: card.enabled, ..Default::default() },
                        );
                        launcher.nightly.backend = Some(Box::new(super::tests::Recorder(sent.clone())));
                        launcher.nightly.active = true;
                        if let Some(status) = &card.status {
                            launcher.nightly.statuses.insert("photocraft".into(), status.clone());
                            launcher.nightly.checked_at = status.verified_at;
                            launcher.nightly.attempted_at = status.attempted_at;
                        }
                        let photo = Arc::make_mut(launcher.nightly.entries.iter_mut().find(|entry| entry.app.id == "photocraft").unwrap());
                        photo.detected = true;
                        photo.latest = card.latest.clone();
                        photo.installable = card.installable;
                        photo.installed = card.installed.map(|version| artcraft_launcher_core::Installed {
                            version: version.and_then(artcraft_launcher_core::version::parse),
                            source: artcraft_launcher_core::InstallSource::Launcher,
                            location: "/apps/PhotoCraft Nightly".into(),
                            package: None,
                            externally_managed: false,
                            origin: None,
                            installation: None,
                        });
                        launcher
                    });
                    launcher.logic(&ui.ctx().clone(), &mut Host);
                    launcher.ui(ui, &mut Host);
                },
                None,
            );
        harness.run_steps(5);
        harness
    }

    #[test]
    fn an_empty_nightly_page_explains_a_failed_check_and_can_retry() {
        let sent: Commands = Rc::default();
        let card = Card {
            installed: None,
            latest: Some(LatestRelease::Failed("offline".into())),
            status: Some(NightlyStatus { attempted_at: Some(1000), ..Default::default() }),
            ..current()
        };
        let mut harness = page(560.0, ThemeChoice::Dark, card, sent.clone());
        harness.get_by_label("Couldn’t load developer builds. Check your connection and try again.");
        harness.get_by_label("Retry available in 1 min");
        assert!(harness.query_by_label("Check again").is_none());
        harness.state_mut().as_mut().unwrap().nightly.attempted_at = Some(1000 - NightlyStatus::MANUAL_COALESCE);
        harness.run_steps(4);
        sent.borrow_mut().clear();
        harness.get_by_label("Check again").click();
        harness.run_steps(4);
        assert!(sent.borrow().iter().any(|c| matches!(c, Command::CheckForUpdates { force: true })));
    }

    #[test]
    fn a_narrow_table_row_keeps_its_actions_inside_the_row() {
        // Update and Open beside the identity need more room than a narrow row has (the web build
        // and the preview go below the desktop's minimum width); they drop below it instead.
        let table = |width: f32| {
            let card = Card { installed: Some(Some(OLDER)), installable: Some(true), ..current() };
            let mut harness = page(width, ThemeChoice::Light, card, Rc::default());
            harness.state_mut().as_mut().unwrap().settings.view = crate::settings::ViewMode::Table;
            harness.run_steps(5);
            harness
        };
        let narrow = table(320.0);
        let row = card(&narrow).rect();
        // A row that fits is as far from the window's right edge as from its left.
        assert!(row.right() <= 320.0 - row.left() + 1.0, "the row {row:?} fits the window");
        for label in ["Update", "Open"] {
            let button = narrow.get_by_label(label).rect();
            assert!(row.contains_rect(button), "{label} {button:?} stays inside its row {row:?}");
        }
        let wide = table(1180.0);
        let (update, open) = (wide.get_by_label("Update").rect(), wide.get_by_label("Open").rect());
        assert!((update.top() - open.top()).abs() <= 1.0 && open.right() <= update.left(), "a wide row keeps one line: {open:?} {update:?}");
    }

    #[test]
    fn a_table_row_centres_its_icon_on_its_text_and_its_buttons() {
        // The icon was placed before the row knew how tall its text was, so it sat above the
        // middle of the name and tagline, and above the middle of the buttons.
        let mut harness = page(1180.0, ThemeChoice::Light, current(), Rc::default());
        harness.state_mut().as_mut().unwrap().settings.view = crate::settings::ViewMode::Table;
        harness.run_steps(5);
        let icon = harness.get_by_label("PhotoCraft · Developer Build icon").rect();
        let open = harness.get_by_label("Open").rect();
        let name = harness.query_all_by_label("PhotoCraft").next().expect("the row shows the app's name").rect();
        let tagline = harness.get_by_label("Image editing").rect();
        let text = (name.top() + tagline.bottom()) / 2.0;
        assert!((icon.center().y - text).abs() <= 1.5, "the icon {icon:?} is level with the name {name:?} over the tagline {tagline:?}");
        assert!((icon.center().y - open.center().y).abs() <= 1.5, "the icon {icon:?} is level with Open {open:?}");
    }

    /// The headings' rects by label, with `labels` drawn in a heading row `width` wide whose build
    /// column starts 200 points in.
    fn headings(width: f32, stacked: bool, labels: [&'static str; 3]) -> Vec<Option<egui::Rect>> {
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(width + 40.0, 120.0))
            .allow_missing_glyphs()
            .build_ui(move |ui| {
                let (head, _) = ui.allocate_exact_size(egui::vec2(width, crate::table::HEADER_H), egui::Sense::hover());
                super::table_headings(ui, head, head.left() + 200.0, stacked, labels);
            });
        harness.run_steps(3);
        labels.iter().map(|label| harness.query_all_by_label(label).next().map(|node| node.rect())).collect()
    }

    #[test]
    fn the_table_headings_never_share_space_and_only_the_first_stands_over_stacked_rows() {
        // Labels as long as a translation can make them, in a heading row too narrow for them.
        let long = ["Application", "Version of the developer build", "Actions you can take on it"];
        for labels in [["App", "Version", "Actions"], long] {
            let rects = headings(420.0, false, labels);
            let [Some(app), Some(version), Some(actions)] = rects[..] else {
                panic!("every heading shows beside the others: {rects:?}");
            };
            assert!(app.right() <= version.left() && version.right() <= actions.left(), "{labels:?} overlap: {app:?} {version:?} {actions:?}");
            assert!(actions.right() <= app.left() + 420.0 + 0.5, "{labels:?}: the last heading stays inside the row: {actions:?}");
        }
        let rects = headings(300.0, true, long);
        assert!(rects[0].is_some() && rects[1].is_none() && rects[2].is_none(), "stacked rows have one heading: {rects:?}");
    }

    #[test]
    fn a_narrow_table_shows_one_heading_and_a_wide_one_all_three() {
        let table = |width: f32| {
            let card = Card { installed: Some(Some(OLDER)), installable: Some(true), ..current() };
            let mut harness = page(width, ThemeChoice::Light, card, Rc::default());
            harness.state_mut().as_mut().unwrap().settings.view = crate::settings::ViewMode::Table;
            harness.run_steps(5);
            harness
        };
        let shows = |harness: &egui_kittest::Harness<'_, Option<LauncherUi>>, label: &str| harness.query_all_by_label(label).next().is_some();
        // 320 points is the width at which the same row stacks (`a_narrow_table_row_keeps_its_actions_inside_the_row`).
        let narrow = table(320.0);
        assert!(shows(&narrow, "App") && !shows(&narrow, "Version") && !shows(&narrow, "Actions"), "rows that stack have one heading");
        let wide = table(1180.0);
        assert!(shows(&wide, "App") && shows(&wide, "Version") && shows(&wide, "Actions"), "rows on one line have a heading a column");
    }

    #[test]
    fn review_followup_card_install_names_the_build_it_shows() {
        for (installed, label) in [(None, "Install"), (Some(Some(OLDER)), "Update")] {
            let sent: Commands = Rc::default();
            let card = Card { installed, installable: Some(true), ..current() };
            let mut harness = page(1180.0, ThemeChoice::Light, card, sent.clone());
            harness.get_by_label(label).focus();
            harness.key_press(egui::Key::Enter);
            harness.run_steps(3);
            let shown = format!("v{CURRENT}");
            assert!(
                sent.borrow().iter().any(|command| !matches!(command, Command::Install { .. }) && format!("{command:?}").contains(&shown)),
                "{label} must carry the exact build the card shows, not just the app: {:?}",
                sent.borrow()
            );
        }
    }

    #[test]
    fn review_verification_wait_keeps_manual_catalog_check_enabled_and_install_blocked() {
        let sent: Commands = Rc::default();
        let card = Card {
            installed: None,
            // Native keeps a current, compatible listing eligible; the wait is a separate time hold.
            installable: Some(true),
            status: Some(NightlyStatus { verified_at: Some(1000), verification_retry_at: Some(4600), ..Default::default() }),
            ..current()
        };
        let mut harness = page(1180.0, ThemeChoice::Light, card, sent.clone());
        assert!(harness.query_by_label("Install").is_none(), "a held build has no actionable Install control");
        assert!(harness.query_by_label("This build can’t be installed.").is_none(), "a timed wait is not a package incompatibility");
        harness.get_by_role_and_label(egui::accesskit::Role::DisclosureTriangle, "Check details").focus();
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        assert!(harness.query_by_label("Retry available in 60 min").is_some(), "the build wait remains visible in per-app Check details");
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        let check = harness.get_by_label("Check for updates");
        assert!(!check.accesskit_node().is_disabled());
        check.focus();
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        assert!(sent.borrow().iter().any(|command| matches!(command, Command::CheckForUpdates { force: true })));
        assert!(!sent.borrow().iter().any(|command| matches!(command, Command::Install { .. } | Command::InstallOffer { .. })));
    }

    #[test]
    fn install_action_distinguishes_current_new_older_blocked_and_unknown_copies() {
        let mut stale_cache = current();
        if let Some(LatestRelease::Found(release)) = &mut stale_cache.latest {
            release.version = artcraft_launcher_core::version::parse(OLDER);
        }
        let cases = [
            ("current", current(), false),
            ("immutable tag overrides stale cache", stale_cache, false),
            ("missing", Card { installed: None, installable: Some(true), ..current() }, true),
            ("older", Card { installed: Some(Some(OLDER)), installable: Some(true), ..current() }, true),
            ("earlier same day", Card { installed: Some(Some(EARLIER_SAME_DAY)), installable: Some(true), ..current() }, true),
            ("blocked newer build", Card { installed: Some(Some(OLDER)), ..current() }, false),
            ("no verified status", Card { installed: Some(Some(OLDER)), installable: Some(true), status: None, ..current() }, false),
            (
                "stale verified status",
                Card {
                    installed: Some(Some(OLDER)),
                    installable: Some(true),
                    status: Some(NightlyStatus { verified_at: Some(1000), stale: true, ..Default::default() }),
                    ..current()
                },
                false,
            ),
            ("non-nightly installed version", Card { installed: Some(Some("0.23.1")), ..current() }, false),
            ("unknown installed version", Card { installed: Some(None), ..current() }, false),
            ("unknown latest version", Card { latest: Some(release("invalid")), ..current() }, false),
            ("failed lookup", Card { latest: Some(LatestRelease::Failed("offline".into())), ..current() }, false),
            ("no available release", Card { latest: Some(LatestRelease::None), ..current() }, false),
            ("pending lookup", Card { latest: None, ..current() }, false),
            ("OFF with cached newer build", Card { installed: Some(Some(OLDER)), installable: Some(true), enabled: false, ..current() }, false),
        ];
        for theme in [ThemeChoice::Light, ThemeChoice::Dark] {
            for width in [560.0, 1180.0] {
                for (name, card, install) in &cases {
                    let sent = Rc::new(RefCell::new(Vec::new()));
                    let mut harness = page(width, theme, card.clone(), sent.clone());
                    let label = if card.installed.is_some() { "Update" } else { "Install" };
                    let button = harness.query_by_label(label);
                    if *install {
                        let button = button.unwrap_or_else(|| panic!("missing install action: {name}"));
                        assert!(!button.accesskit_node().is_disabled(), "{name}");
                        assert!(button.rect().right() < width, "{name}: {:?}", button.rect());
                        button.focus();
                        harness.key_press(egui::Key::Enter);
                        harness.run_steps(3);
                        assert!(sent.borrow().iter().any(|cmd| matches!(cmd, Command::InstallOffer { app, .. } if app == "photocraft")), "{name}");
                    } else {
                        assert!(button.is_none(), "unavailable or redundant install action: {name}");
                    }
                    if card.installed.is_some() {
                        harness.get_by_label("Open");
                        open_more_menu(&mut harness);
                        harness.get_by_label("Show in folder");
                        harness.get_by_label("Uninstall…");
                    }
                }
            }
        }
    }

    #[test]
    fn stale_installed_and_first_time_cards_offer_recovery_not_installation() {
        for installed in [Some(Some(CURRENT)), None] {
            let card = Card {
                installed,
                latest: if installed.is_some() { None } else { Some(release(CURRENT)) },
                installable: Some(true), // A previous offer does not keep a stale build installable.
                status: Some(NightlyStatus { stale: true, ..current().status.unwrap() }),
                ..current()
            };
            let sent = Rc::new(RefCell::new(Vec::new()));
            let mut harness = page(560.0, ThemeChoice::Dark, card, sent.clone());
            assert!(harness.query_by_label("Check for updates to see what’s available.").is_none());
            harness.get_by_role_and_label(egui::accesskit::Role::DisclosureTriangle, "Check details");
            // The card still names the build it last saw; its exact version is on hover.
            // An installed copy's line is the build alone; a build not installed says "Last seen".
            let last_seen = harness.query_all_by_label_contains("Last seen · ").count();
            assert_eq!(last_seen >= 1, installed.is_none(), "only a build that is not installed says Last seen");
            assert!(harness.query_by_label_contains("Installed · ").is_none(), "the line does not say Installed");
            hover_build_line(&mut harness, "Build f0e5170");
            harness.get_by_label_contains(CURRENT);
            assert!(harness.query_by_label("Not checked yet").is_none());
            assert!(harness.query_by_label("Last verified: just now").is_none());
            assert!(harness.query_by_label("Install").is_none());
            assert!(harness.query_by_label("Update").is_none());
            harness.get_by_label("Check for updates").focus();
            harness.key_press(egui::Key::Enter);
            harness.run_steps(3);
            assert!(sent.borrow().iter().any(|command| matches!(command, Command::CheckForUpdates { force: true })));
            harness.state_mut().as_mut().unwrap().nightly.checking = true;
            harness.run_steps(3);
            harness.get_by_label("Checking for updates…");
        }
    }

    #[test]
    fn same_day_installed_and_available_ids_are_distinct_and_off_hides_the_offer() {
        let card = Card { installed: Some(Some(EARLIER_SAME_DAY)), installable: Some(true), ..current() };
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut harness = page(560.0, ThemeChoice::Dark, card, sent);
        // Same day, same short id: the exact version on hover tells the two builds apart. The line
        // no longer says "Update available": the Update button does (Jeremy, 05/12).
        assert!(harness.query_by_label_contains("Update available").is_none());
        harness.get_by_label("Update");
        hover_build_line(&mut harness, "Build f0e5170");
        harness.get_by_label_contains(CURRENT);
        assert!(harness.query_by_label_contains(EARLIER_SAME_DAY).is_none(), "the offer names the available build");
        harness.state_mut().as_mut().unwrap().nightly.statuses.get_mut("photocraft").unwrap().stale = true;
        harness.run_steps(5);
        assert!(harness.query_by_label_contains("Installed · ").is_none(), "the line does not say Installed");
        hover_build_line(&mut harness, "Build f0e5170");
        harness.get_by_label_contains(EARLIER_SAME_DAY);
        assert!(harness.query_by_label_contains(CURRENT).is_none(), "don’t show a stale candidate next to an installed copy");
        harness.state_mut().as_mut().unwrap().settings.nightly_enabled = false;
        harness.run_steps(5);
        assert!(harness.query_by_label_contains("Installed · ").is_none(), "the line does not say Installed");
        hover_build_line(&mut harness, "Build f0e5170");
        harness.get_by_label_contains(EARLIER_SAME_DAY);
        assert!(harness.query_by_label_contains(CURRENT).is_none());
        assert!(harness.query_by_label("Check details").is_none());
        assert!(harness.query_by_label("Check for updates").is_none());
        assert!(harness.query_by_label("Update").is_none());
        harness.get_by_label("Open");
        open_more_menu(&mut harness);
        harness.get_by_label("Show in folder");
        harness.get_by_label("Uninstall…");
    }

    #[test]
    fn channel_check_time_requires_current_results_not_just_saved_timestamps() {
        let mut harness = page(560.0, ThemeChoice::Dark, current(), Rc::default());
        assert!(harness.query_by_label("Some apps still need to be checked.").is_none());
        assert!(harness.query_by_label("Check details").is_none(), "healthy answers need no disclosure");
        let state = &mut harness.state_mut().as_mut().unwrap().nightly;
        for entry in &mut state.entries {
            let entry = Arc::make_mut(entry);
            entry.latest = Some(LatestRelease::None);
            state.statuses.insert(entry.app.id.into(), NightlyStatus { verified_at: Some(1000), ..Default::default() });
        }
        harness.run_steps(4);
        harness.get_by_label("No developer builds available · checked just now");
        let state = &mut harness.state_mut().as_mut().unwrap().nightly;
        for entry in &mut state.entries {
            Arc::make_mut(entry).latest = None;
        }
        harness.run_steps(4);
        assert!(harness.query_by_label("No developer builds available · checked just now").is_none());
        assert!(harness.state().as_ref().unwrap().nightly_check_status(1000).is_none());
        assert!(harness.query_by_label("Not checked yet").is_none());
        assert!(harness.query_by_label("Last verified: just now").is_none());
        harness.get_by_label("Check details").focus();
        harness.key_press(egui::Key::Enter);
        harness.run_steps(10);
        assert!(harness.get_all_by_label("Last verified: just now").next().is_some());
        assert!(harness.get_by_role_and_label(egui::accesskit::Role::DisclosureTriangle, "Check details").is_focused());
    }

    #[test]
    fn mixed_check_keeps_verified_install_available_while_failed_apps_wait() {
        let card = Card { installed: None, installable: Some(true), ..current() };
        let mut harness = page(1120.0, ThemeChoice::Dark, card, Rc::default());
        let state = &mut harness.state_mut().as_mut().unwrap().nightly;
        let grid = Arc::make_mut(state.entries.iter_mut().find(|entry| entry.app.id == "gridcraft").unwrap());
        grid.latest = Some(LatestRelease::Failed("Offline fixture".into()));
        state.statuses.insert(
            "gridcraft".into(),
            NightlyStatus {
                attempted_at: Some(975),
                retry_at: Some(1300),
                stale: true,
                message: Some("Offline fixture".into()),
                ..Default::default()
            },
        );
        harness.run_steps(4);
        let summary = harness.get_by_label("Retry available in 5 min");
        let check = harness.get_by_label("Check for updates");
        assert!(check.accesskit_node().is_disabled());
        assert!(check.rect().bottom() < summary.rect().top());
        assert!(summary.rect().right() <= harness.get_by_label("Website").rect().left(), "footer status leaves room for links");
        assert!(!harness.get_by_label("Install").accesskit_node().is_disabled());
        assert!(harness.query_by_label("Offline fixture").is_none());
        harness.get_by_role_and_label(egui::accesskit::Role::DisclosureTriangle, "Check details").focus();
        harness.key_press(egui::Key::Enter);
        harness.run_steps(10);
        harness.get_by_label("Offline fixture");
        let reason = harness.get_by_label("Offline fixture").rect();
        assert!(harness.query_by_label("Available to install").is_none(), "only the failing app is in details");
        let popup = harness.ctx.memory(|m| m.area_rect(nightly_check_details_id())).unwrap();
        assert!(harness.ctx.content_rect().contains_rect(popup) && popup.contains_rect(reason));
        assert!(
            (popup.left() - harness.get_by_role_and_label(egui::accesskit::Role::DisclosureTriangle, "Check details").rect().left()).abs() <= 1.0
        );
        assert!(harness.get_by_role_and_label(egui::accesskit::Role::DisclosureTriangle, "Check details").is_focused());
        harness.key_press(egui::Key::Enter);
        harness.run_steps(10);
        assert!(harness.query_by_label("Offline fixture").is_none());
        assert!(harness.get_by_role_and_label(egui::accesskit::Role::DisclosureTriangle, "Check details").is_focused());
    }

    #[test]
    fn check_details_suppress_a_storage_reason_only_for_its_own_app() {
        let mut harness = page(1120.0, ThemeChoice::Dark, current(), Rc::default());
        let why = "The profile folder contains an alias.";
        let photo_notice = nightly_failure("photocraft", why, tl!("{app} developer build: {reason}"));
        let grid_notice = nightly_failure("gridcraft", why, tl!("{app} developer build: {reason}"));
        let state = &mut harness.state_mut().as_mut().unwrap().nightly;
        state.storage_notices = vec![("photocraft".into(), why.into()), ("gridcraft".into(), why.into())];
        state.statuses.insert("gridcraft".into(), NightlyStatus { stale: true, message: Some(why.into()), ..Default::default() });
        harness.run_steps(4);
        harness.get_by_role_and_label(egui::accesskit::Role::DisclosureTriangle, "Check details").focus();
        harness.key_press(egui::Key::Enter);
        harness.run_steps(10);
        harness.get_by_label(&photo_notice); // GridCraft's matching check reason cannot hide PhotoCraft's refusal.
        assert!(harness.query_by_label(&grid_notice).is_none(), "GridCraft already shows this reason in its own check details");
        harness.get_by_label(why);
        assert!(harness.get_by_role_and_label(egui::accesskit::Role::DisclosureTriangle, "Check details").is_focused());
    }

    #[test]
    fn mixed_height_cards_share_grid_tracks_on_the_last_row() {
        // Wide enough for two Nightly columns at the shared `CatalogLayout::columns` minimum.
        let mut harness = page(960.0, ThemeChoice::Dark, current(), Rc::default());
        let state = &mut harness.state_mut().as_mut().unwrap().nightly;
        let mut names = vec!["PhotoCraft"];
        for entry in state.entries.iter_mut().filter(|entry| entry.app.id != "photocraft").take(2) {
            let entry = Arc::make_mut(entry);
            entry.latest = Some(release(CURRENT));
            names.push(entry.app.name);
        }
        harness.run_steps(4);
        // Read the actual painted frame around each accessible app heading, not the grid's target size.
        let mut cards: Vec<_> = names
            .into_iter()
            .map(|name| {
                let title = harness.get_by_label(name).rect();
                harness
                    .output()
                    .shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::Shape::Rect(shape) if shape.stroke.color == Tokens::DARK.line && shape.rect.contains_rect(title) => Some(shape.rect),
                        _ => None,
                    })
                    .min_by(|a, b| a.area().total_cmp(&b.area()))
                    .unwrap()
            })
            .collect();
        cards.sort_by(|a, b| a.top().total_cmp(&b.top()).then_with(|| a.left().total_cmp(&b.left())));
        let [left, right, last] = cards[..] else { panic!("three app cards") };
        // The same gutters as the Apps grid: the layout's gap between columns, the shared row gap
        // between rows.
        let row_gap = crate::card_parts::CARD_ROW_GAP;
        assert!((right.left() - left.right() - 20.0).abs() <= 1.0 && (last.top() - right.bottom() - row_gap).abs() <= 1.0, "card gutters: {cards:?}");
        assert!((left.width() - right.width()).abs() <= 1.0 && (left.height() - right.height()).abs() <= 1.0);
        assert!((last.left() - left.left()).abs() <= 1.0 && (last.right() - left.right()).abs() <= 1.0);
    }

    #[test]
    fn footer_check_details_can_scroll_without_reflowing_the_cards() {
        use egui::accesskit::Role;
        // Enough cards to scroll the underlying page, and enough diagnostic text to scroll the popup.
        let mut harness = page(320.0, ThemeChoice::Dark, current(), Rc::default());
        harness.set_size(egui::vec2(320.0, 620.0));
        let state = &mut harness.state_mut().as_mut().unwrap().nightly;
        let reason =
            format!("{}\n{}", "The development release service could not be reached. ".repeat(4), "No fresh result is available. ".repeat(4));
        for (index, entry) in state.entries.iter_mut().enumerate() {
            let entry = Arc::make_mut(entry);
            entry.latest = Some(release(CURRENT));
            state
                .statuses
                .insert(entry.app.id.into(), NightlyStatus { message: Some(format!("Diagnostic {index}: {reason}")), ..Default::default() });
        }
        let first = format!("Diagnostic 0: {reason}");
        harness.run_steps(5);
        let card = harness.get_by_label("Open").rect();
        let trigger = harness.get_by_role_and_label(Role::DisclosureTriangle, "Check details");
        let anchor = trigger.rect();
        assert!(anchor.right() < harness.get_by_label("Website").rect().left());
        assert!(anchor.top() > card.bottom(), "card {card:?} must clear footer trigger {anchor:?}");
        assert_eq!(trigger.accesskit_node().data().is_expanded(), Some(false));
        trigger.focus();
        harness.key_press(egui::Key::Enter);
        harness.run_steps(5);
        let screen = harness.ctx.content_rect();
        let popup = harness.ctx.memory(|m| m.area_rect(nightly_check_details_id())).unwrap();
        assert!(screen.contains_rect(popup), "{popup:?} escaped {screen:?}");
        assert!(popup.bottom() < anchor.top());
        let trigger = harness.get_by_role_and_label(Role::DisclosureTriangle, "Check details");
        assert_eq!(trigger.accesskit_node().data().is_expanded(), Some(true));
        assert!(trigger.is_focused());
        let top = harness.get_by_label(&first).rect();
        assert!(top.height() > harness.get_by_label("Check for updates").rect().height());
        assert!(top.right() <= popup.right());
        assert_eq!(harness.get_by_label("Open").rect(), card);

        harness.key_press(egui::Key::ArrowDown);
        harness.run_steps(3);
        let arrow = harness.get_by_label(&first).rect().top();
        assert!(arrow < top.top());
        harness.hover_at(popup.center());
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -75.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(6);
        assert!(harness.get_by_label(&first).rect().top() < arrow);
        assert_eq!(harness.get_by_label("Open").rect(), card, "popup scrolling leaked to the page");
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        assert!(harness.query_by_label(&first).is_none());
        assert!(harness.get_by_role_and_label(Role::DisclosureTriangle, "Check details").is_focused());
    }

    #[test]
    fn footer_check_details_fit_a_short_window_and_do_not_return_after_leaving() {
        use egui::accesskit::Role;
        let mut harness = page(432.0, ThemeChoice::Dark, current(), Rc::default());
        harness.set_size(egui::vec2(320.0, 150.0));
        let state = &mut harness.state_mut().as_mut().unwrap().nightly;
        let status = state.statuses.get_mut("photocraft").unwrap();
        status.message = Some("Short-window diagnostic. ".repeat(18));
        let diagnostic = status.message.clone().unwrap();
        harness.run_steps(5);
        let open = |harness: &mut Harness<'_, Option<LauncherUi>>| {
            harness.get_by_role_and_label(Role::DisclosureTriangle, "Check details").click();
            harness.run_steps(5);
            harness.get_by_label(&diagnostic);
        };
        open(&mut harness);
        let popup = harness.ctx.memory(|m| m.area_rect(nightly_check_details_id())).unwrap();
        assert!(harness.ctx.content_rect().contains_rect(popup), "{popup:?}");
        assert!(popup.bottom() < harness.get_by_role_and_label(Role::DisclosureTriangle, "Check details").rect().top());

        // Blank space outside the popup. Use a real pointer click, not an AccessKit action.
        let outside = egui::pos2(2.0, 130.0);
        harness.hover_at(outside);
        harness.drag_at(outside);
        harness.run_steps(1);
        harness.drop_at(outside);
        harness.run_steps(4);
        assert!(harness.query_by_label(&diagnostic).is_none());
        assert!(harness.get_by_role_and_label(Role::DisclosureTriangle, "Check details").is_focused());

        open(&mut harness);
        harness.state_mut().as_mut().unwrap().dialog = Some(crate::app::Dialog::Settings);
        harness.run_steps(4);
        assert!(harness.query_by_label(&diagnostic).is_none());
        harness.state_mut().as_mut().unwrap().dialog = None;
        harness.run_steps(4);
        assert!(harness.query_by_label(&diagnostic).is_none());

        open(&mut harness);
        harness.state_mut().as_mut().unwrap().nightly.active = false;
        harness.run_steps(4);
        assert!(harness.query_by_label(&diagnostic).is_none());
        assert!(harness.query_by_label("Check details").is_none());
        harness.get_by_label("View");
        harness.state_mut().as_mut().unwrap().nightly.active = true;
        harness.run_steps(4);
        assert!(harness.query_by_label(&diagnostic).is_none());
    }

    #[test]
    fn card_buttons_fill_the_action_row_under_the_build_line() {
        // A first install, as on an Apps card (Jeremy, 05/12): the build line is on the
        // publisher's line, and Install fills the action row under it.
        let card = Card { installed: None, installable: Some(true), ..current() };
        for width in [1180.0, 760.0] {
            let harness = page(width, ThemeChoice::Light, card.clone(), Rc::default());
            let line = harness.get_by_label_contains("Build f0e5170").rect();
            let publisher = harness.get_by_label_contains("By ").rect();
            let install = harness.get_by_label("Install").rect();
            let group = more_actions(&harness, egui::accesskit::Role::Group).rect();
            assert!(line.bottom() <= install.top(), "{width}: the build line is above Install: {line:?} / {install:?}");
            assert!((line.center().y - publisher.center().y).abs() <= 2.0, "{width}: on the publisher's line: {line:?} / {publisher:?}");
            assert!(publisher.right() <= line.left(), "{width}: to the right of the publisher: {publisher:?} / {line:?}");
            assert!(install.width() > group.width() * 0.8, "{width}: Install fills the row: {install:?} / {group:?}");
        }
        // An update: the build line is on the publisher's line too, and Open then Update share
        // the whole action row in halves.
        let installed = Card { installed: Some(Some(OLDER)), installable: Some(true), ..current() };
        let harness = page(1180.0, ThemeChoice::Light, installed, Rc::default());
        let line = harness.get_by_label_contains("Build f0e5170").rect();
        let update = harness.get_by_label("Update").rect();
        let open = harness.get_by_label("Open").rect();
        let group = more_actions(&harness, egui::accesskit::Role::Group).rect();
        assert!(line.bottom() <= open.top(), "the build line is above the buttons: {line:?} / {open:?}");
        assert!((update.top() - open.top()).abs() <= 1.0 && open.right() <= update.left(), "Open, then Update, on one row: {open:?} / {update:?}");
        assert!((update.width() - open.width()).abs() <= 1.0, "an even split: {update:?} / {open:?}");
        assert!(open.width() + update.width() > group.width() * 0.8, "the buttons fill the row: {open:?} {update:?} / {group:?}");
        // At a narrow card the buttons keep their even split and stay inside the card.
        let card = Card { installed: Some(Some(OLDER)), installable: Some(true), ..current() };
        let harness = page(1640.0, ThemeChoice::Light, card, Rc::default());
        let group = more_actions(&harness, egui::accesskit::Role::Group).rect();
        let open = harness.get_by_label("Open").rect();
        let update = harness.get_by_label("Update").rect();
        assert!(
            (update.width() - open.width()).abs() <= 1.0 && update.right() <= group.right() + 0.5 && open.left() >= group.left() - 0.5,
            "inside the card: {update:?} {open:?} / {group:?}"
        );
    }

    #[test]
    fn every_card_in_a_row_puts_its_footer_at_the_same_height() {
        // Taglines of one and two lines, and a badge, sit side by side; their footers still line up.
        let card = Card { installed: None, installable: Some(true), ..current() };
        for width in [1705.0, 1180.0] {
            let mut harness = page(width, ThemeChoice::Dark, card.clone(), Rc::default());
            let nightly = &mut harness.state_mut().as_mut().unwrap().nightly;
            let status = nightly.statuses.get("photocraft").cloned().unwrap();
            for entry in &mut nightly.entries {
                let entry = Arc::make_mut(entry);
                entry.detected = true;
                entry.latest = card.latest.clone();
                entry.installable = Some(true);
                nightly.statuses.insert(entry.app.id.into(), status.clone());
            }
            harness.run_steps(6);
            let tops: Vec<f32> = harness.get_all_by_label("Install").map(|node| node.rect().top()).collect();
            let mut shared = 0;
            for (i, a) in tops.iter().enumerate() {
                for b in &tops[i + 1..] {
                    // Buttons less than a card apart are in the same row, and must match exactly.
                    if (a - b).abs() < 60.0 {
                        assert!((a - b).abs() <= 1.0, "{width}: one row, one footer height: {tops:?}");
                        shared += 1;
                    }
                }
            }
            assert!(shared > 0, "{width}: the page has rows of several cards: {tops:?}");
        }
    }

    /// In a narrow window the toolbar takes a second row, so no control is cut off or drawn over
    /// another, with Update all shown or not. A wide window keeps the one row.
    #[test]
    fn the_toolbar_takes_a_second_row_where_one_is_too_narrow() {
        let update = || Card { installed: Some(Some(OLDER)), installable: Some(true), ..current() };
        let controls = |harness: &Harness<'static, Option<LauncherUi>>| {
            let mut rects: Vec<(String, egui::Rect)> = ["Check for updates", "Update all (1)", "Nightly settings", "Unlock card order"]
                .into_iter()
                .filter_map(|label| harness.query_by_label(label).map(|node| (label.to_string(), node.rect())))
                .collect();
            rects.extend(harness.query_all_by_role(egui::accesskit::Role::ComboBox).map(|node| ("Sort".to_string(), node.rect())));
            rects
        };
        for (card, count) in [(current(), 4), (update(), 5)] {
            let mut harness = page(320.0, ThemeChoice::Dark, card, Rc::default());
            harness.run_steps(4);
            let rects = controls(&harness);
            assert_eq!(rects.len(), count, "{rects:?}");
            for (i, (name, rect)) in rects.iter().enumerate() {
                assert!(rect.left() >= 0.0 && rect.right() <= 320.0, "{name} is inside the window: {rect:?}");
                for (other, taken) in &rects[i + 1..] {
                    assert!(!rect.shrink(1.0).intersects(taken.shrink(1.0)), "{name} {rect:?} is clear of {other} {taken:?}");
                }
            }
        }
        let mut harness = page(1180.0, ThemeChoice::Dark, update(), Rc::default());
        harness.run_steps(4);
        let rects = controls(&harness);
        assert!(rects.iter().all(|(_, rect)| (rect.center().y - rects[0].1.center().y).abs() <= 2.0), "one row when it fits: {rects:?}");
    }

    /// A "Nightly only" card's header stays on one line, so the publisher's line under it never
    /// reaches the buttons, on the smallest card in a narrow window too.
    #[test]
    fn a_nightly_only_cards_header_keeps_the_publisher_line_clear_of_the_buttons() {
        let mut harness = page(320.0, ThemeChoice::Dark, current(), Rc::default());
        {
            let state = harness.state_mut().as_mut().unwrap();
            state.settings.icon_size = crate::settings::IconSize::Small;
            state.settings.compact_density = true;
            for entry in &mut state.entries {
                let entry = std::sync::Arc::make_mut(entry);
                entry.detected = true;
                entry.installed = None;
                entry.latest = Some(LatestRelease::None);
            }
        }
        harness.run_steps(5);
        let badges: Vec<_> = harness.query_all_by_label("Nightly only").map(|node| node.rect()).collect();
        assert!(!badges.is_empty(), "the page shows Nightly-only apps");
        let bylines: Vec<_> = harness.query_all_by_label_contains("By ").map(|node| node.rect()).collect();
        let buttons: Vec<_> =
            ["Open", "Install"].into_iter().flat_map(|label| harness.query_all_by_label(label).map(|node| node.rect()).collect::<Vec<_>>()).collect();
        for badge in badges {
            assert!(badge.right() <= 320.0, "the badge is inside the window: {badge:?}");
            // The card's own publisher line and buttons: the first of each below the badge.
            let below = |rects: &[egui::Rect]| rects.iter().copied().filter(|r| r.top() > badge.top()).min_by(|a, b| a.top().total_cmp(&b.top()));
            let (Some(byline), Some(button)) = (below(&bylines), below(&buttons)) else { panic!("a card has a publisher line and a button") };
            assert!(byline.bottom() <= button.top() + 0.5, "publisher line {byline:?} is above the buttons {button:?}");
        }
    }

    /// A Compact card (`CardStyle::minimal`) has its name centred on the icon beside it, as on Apps.
    #[test]
    fn a_compact_nightly_cards_name_is_centred_on_its_icon() {
        let mut harness = page(1180.0, ThemeChoice::Dark, current(), Rc::default());
        // How far the name's centre is under the centre of the icon it is beside.
        let offset = |harness: &Harness<'static, Option<LauncherUi>>| {
            let icon = harness.get_by_label_contains("PhotoCraft · Developer Build icon").rect();
            let beside =
                |name: &egui::Rect| name.left() >= icon.right() && name.left() < icon.right() + 40.0 && name.y_range().intersects(icon.y_range());
            let name = harness.query_all_by_label("PhotoCraft").map(|name| name.rect()).find(beside).expect("the name beside the icon");
            name.center().y - icon.center().y
        };
        let full = offset(&harness);
        assert!(full < -4.0, "with a description the name is above the icon's centre: {full}");
        harness.state_mut().as_mut().unwrap().settings.card_minimal = true;
        harness.run_steps(5);
        let compact = offset(&harness);
        assert!(compact.abs() <= 1.5, "the name is centred on the icon: {compact}");
    }

    /// Card style Classic arranges a Nightly card as it does an Apps card: a strip along the top
    /// with the repository link, above the icon, and the "…" menu in the row of actions beside
    /// Open. A Modern card has no such link, and its menu at the top.
    #[test]
    fn a_classic_nightly_card_has_the_strip_on_top_and_the_menu_beside_open() {
        use crate::card_style::CardLook;
        let mut harness = page(1180.0, ThemeChoice::Dark, current(), Rc::default());
        let menu_by_open = |harness: &Harness<'static, Option<LauncherUi>>| {
            let (menu, open) = (more_actions(harness, egui::accesskit::Role::Button).rect(), harness.get_by_label("Open").rect());
            menu.y_range().intersects(open.y_range())
        };
        assert!(harness.query_by_label("GitHub: PhotoCraft").is_none(), "a Modern card has no strip");
        assert!(!menu_by_open(&harness), "a Modern card has its menu at the top");
        harness.state_mut().as_mut().unwrap().settings.card_look = CardLook::Classic;
        harness.run_steps(5);
        let link = harness.get_by_role_and_label(egui::accesskit::Role::Link, "GitHub: PhotoCraft").rect();
        let icon = harness.get_by_label_contains("PhotoCraft · Developer Build icon").rect();
        assert!(link.bottom() <= icon.top(), "the strip is above the icon: {link:?} {icon:?}");
        assert!(menu_by_open(&harness), "the menu is in the row of actions");
        let (menu, open) = (more_actions(&harness, egui::accesskit::Role::Button).rect(), harness.get_by_label("Open").rect());
        assert!(open.right() <= menu.left(), "Open keeps clear of the menu: {open:?} {menu:?}");
    }

    /// At the largest Text size a Classic Nightly card still holds its texts and its row of
    /// actions, on a narrow and on a wide card.
    #[test]
    fn a_classic_nightly_card_holds_its_parts_at_the_largest_text_size() {
        use crate::card_style::CardLook;
        for width in [720.0, 1180.0] {
            let mut harness = page(width, ThemeChoice::Dark, current(), Rc::default());
            let settings = &mut harness.state_mut().as_mut().unwrap().settings;
            (settings.card_look, settings.text_scale_pct) = (CardLook::Classic, Some(125));
            let ctx = harness.ctx.clone();
            harness.state_mut().as_mut().unwrap().apply_text_scale(&ctx);
            harness.run_steps(6);
            let icon = harness.get_by_label_contains("PhotoCraft · Developer Build icon").rect();
            let open = harness.get_by_label("Open").rect();
            let headline = artcraft_launcher_core::details::AppDetails::by_id("photocraft").expect("PhotoCraft has details").headline;
            let text = harness.query_all_by_label(headline).map(|node| node.rect()).find(|text| text.top() >= icon.bottom()).expect("the headline");
            assert!(text.bottom() <= open.top(), "{width}: the headline {text:?} is above Open {open:?}");
            assert!(open.left() >= 0.0 && open.right() <= width, "{width}: {open:?}");
        }
    }

    /// Compact cards on a Classic Nightly card, as on Apps: the strip stays, with its link above
    /// the icon, and the tagline goes.
    #[test]
    fn a_compact_classic_nightly_card_keeps_its_strip_and_drops_the_tagline() {
        use crate::card_style::CardLook;
        let mut harness = page(1180.0, ThemeChoice::Dark, current(), Rc::default());
        harness.state_mut().as_mut().unwrap().settings.card_look = CardLook::Classic;
        harness.run_steps(5);
        let tagline = artcraft_launcher_core::CraftApp::by_id("photocraft").map_or("", |app| app.tagline);
        assert!(harness.query_all_by_label(tagline).count() > 0, "a Classic card shows its tagline");
        harness.state_mut().as_mut().unwrap().settings.card_minimal = true;
        harness.run_steps(5);
        assert_eq!(harness.query_all_by_label(tagline).count(), 0, "a Compact card does not");
        let link = harness.get_by_role_and_label(egui::accesskit::Role::Link, "GitHub: PhotoCraft").rect();
        let icon = harness.get_by_label_contains("PhotoCraft · Developer Build icon").rect();
        assert!(link.bottom() <= icon.top(), "the strip is still above the icon: {link:?} {icon:?}");
    }

    /// Update all, joined to refresh as on Apps, starts one install per installed copy with a
    /// newer build, each bound to the build its card shows. A copy that is current offers none.
    #[test]
    fn update_all_installs_the_newer_build_of_each_installed_copy() {
        let sent: Commands = Rc::default();
        let harness = page(1180.0, ThemeChoice::Dark, current(), sent.clone());
        assert!(harness.query_by_label_contains("Update all").is_none(), "nothing to update");
        let card = Card { installed: Some(Some(OLDER)), installable: Some(true), ..current() };
        let mut harness = page(1180.0, ThemeChoice::Dark, card, sent.clone());
        let (all, refresh) = (harness.get_by_label("Update all (1)").rect(), harness.get_by_label("Check for updates").rect());
        assert!(
            (all.top() - refresh.top()).abs() <= 1.0 && all.left() <= refresh.right() + 1.0 && all.right() >= refresh.left() - 1.0,
            "joined to refresh"
        );
        harness.get_by_label("Update all (1)").click();
        harness.run_steps(3);
        let installs = sent.borrow().iter().filter(|cmd| matches!(cmd, Command::InstallOffer { app, .. } if app == "photocraft")).count();
        assert_eq!(installs, 1, "one install, of the card's own offer: {:?}", sent.borrow());
    }

    /// Every Nightly card has the menu, so a card with no copy installed is a focus stop too: its
    /// menu holds the links, and no Uninstall.
    #[test]
    fn a_card_with_nothing_installed_still_has_a_menu_with_its_links() {
        let card = Card { installed: None, installable: Some(true), ..current() };
        let mut harness = page(1180.0, ThemeChoice::Dark, card, Rc::default());
        // The page footer has its own Website and GitHub links, so count the rows the menu adds.
        let count = |harness: &Harness<'static, Option<LauncherUi>>, label: &str| harness.query_all_by_label(label).count();
        let (websites, repositories) = (count(&harness, "Website"), count(&harness, "GitHub repository"));
        open_more_menu(&mut harness);
        assert_eq!(count(&harness, "Website"), websites + 1, "the menu adds a Website row");
        assert_eq!(count(&harness, "GitHub repository"), repositories + 1, "the menu adds a repository row");
        assert!(harness.query_by_label("Uninstall…").is_none() && harness.query_by_label("Show in folder").is_none());
    }

    #[test]
    fn card_keeps_show_in_folder_and_uninstall_in_its_context_menu() {
        let sent: Commands = Rc::default();
        let mut harness = page(1180.0, ThemeChoice::Light, current(), sent.clone());
        harness.get_by_label("Open");
        assert!(harness.query_by_label("Show in folder").is_none(), "rarer actions stay out of the card row");
        assert!(harness.query_by_label("Uninstall…").is_none());
        // As on an Apps card, the "…" button opens the menu (Jeremy, 05/12) ...
        more_actions(&harness, egui::accesskit::Role::Button).click();
        harness.run_steps(3);
        harness.get_by_label("Show in folder");
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        assert!(harness.query_by_label("Show in folder").is_none(), "Escape closes the menu");
        // ... and so does a right-click on the card, but not a primary click.
        card(&harness).click();
        harness.run_steps(3);
        assert!(harness.query_by_label("Show in folder").is_none(), "a primary click on the card opens nothing");
        card(&harness).click_secondary();
        harness.run_steps(3);
        harness.get_by_label("Show in folder").click();
        harness.run_steps(3);
        assert!(sent.borrow().iter().any(|cmd| matches!(cmd, Command::Reveal { app } if app == "photocraft")));
        assert!(harness.query_by_label("Show in folder").is_none(), "choosing an item closes the menu");
        open_more_menu(&mut harness);
        harness.get_by_label("Uninstall…").click();
        harness.run_steps(3);
        harness.get_by_label("Uninstall developer build?");
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        assert!(card(&harness).accesskit_node().is_focused(), "focus returns to the card");
        assert!(!sent.borrow().iter().any(|cmd| matches!(cmd, Command::Uninstall { .. })));
    }

    /// The contrast of each text painted in the open prompt, which holds `title` and `button`, on
    /// what is painted under it.
    fn prompt_contrasts(harness: &Harness<'static, Option<LauncherUi>>, title: &str, button: &str) -> Vec<(String, f64)> {
        fn flat<'a>(shape: &'a egui::Shape, out: &mut Vec<&'a egui::Shape>) {
            if let egui::Shape::Vec(shapes) = shape { shapes.iter().for_each(|shape| flat(shape, out)) } else { out.push(shape) }
        }
        let mut shapes = Vec::new();
        harness.output().shapes.iter().for_each(|clipped| flat(&clipped.shape, &mut shapes));
        let holds = harness.get_by_label(title).rect().union(harness.get_by_label(button).rect());
        // A blurred one is the prompt's shadow, under its fill.
        let fill = |shape: &egui::Shape| match shape {
            egui::Shape::Rect(rect) if rect.blur_width == 0.0 => Some((rect.rect, rect.fill)),
            _ => None,
        };
        let start = shapes.iter().rposition(|shape| fill(shape).is_some_and(|(rect, _)| rect.contains_rect(holds))).expect("the prompt's fill");
        let (mut fills, mut found) = (Vec::new(), Vec::new());
        for shape in &shapes[start..] {
            fills.extend(fill(shape));
            if let egui::Shape::Text(text) = shape {
                let at = text.visual_bounding_rect().center();
                let under = fills.iter().filter(|(rect, _)| rect.contains(at)).fold(egui::Color32::BLACK, |under, (_, fill)| under.blend(*fill));
                let own = text.galley.job.sections[0].format.color;
                let own = if own == egui::Color32::PLACEHOLDER { text.fallback_color } else { own };
                let color = text.override_text_color.unwrap_or(own);
                found.push((text.galley.text().to_owned(), craft_theme::contrast_ratio(color.into(), under.into())));
            }
        }
        found
    }

    /// Exact colors keeps a picked text colour that is hard to read on every page, but not in a
    /// prompt that is answered on what it says, nor on its buttons.
    #[test]
    fn prompts_read_with_text_colours_kept_as_picked() {
        use crate::app::Dialog;
        use crate::theme_draft::{Part, copy_named, set_exact, set_part};
        use artcraft_launcher_core::protocol::WayBack;
        type Open = fn(&mut LauncherUi);
        let prompts: [(&str, [&str; 2], Open); 7] = [
            ("Enable Nightly builds?", ["Cancel", "Enable Nightly builds"], |ui| ui.open_nightly_consent(egui::Id::unique("prompt"))),
            ("Uninstall developer build?", ["Cancel", "Uninstall developer build"], |ui| {
                ui.nightly_uninstall_prompt("photocraft", egui::Id::unique("prompt"));
            }),
            ("Uninstall PhotoCraft?", ["Cancel", "Uninstall"], |ui| ui.dialog = Some(Dialog::ConfirmUninstall("photocraft".into()))),
            ("Replace what's there?", ["Cancel", "Replace"], |ui| {
                ui.dialog = Some(Dialog::Replace { app: "photocraft".into(), path: "/apps/PhotoCraft".into() });
            }),
            ("Go back to 0.1.0?", ["Cancel", "Go back"], |ui| {
                ui.dialog = Some(Dialog::GoBackFallback {
                    app: "photocraft".into(),
                    installed: "v0.2.0".into(),
                    chosen: "v0.1.0".into(),
                    fallback: WayBack::Nothing,
                });
            }),
            ("Unlock version?", ["Cancel", "Unlock"], |ui| {
                ui.dialog = Some(Dialog::UnlockVersion { app: "photocraft".into(), tag: "v0.1.0".into() });
            }),
            ("The old copy could not be removed.", ["OK", "OK"], |ui| {
                ui.to_acknowledge.push(("photocraft".into(), "The old copy could not be removed.".into()))
            }),
        ];
        for theme in [ThemeChoice::Light, ThemeChoice::Dark] {
            for (title, buttons, open) in prompts {
                let mut harness = page(1180.0, theme, current(), Rc::default());
                let surface = Tokens::get(&harness.ctx).surface;
                let own = crate::theme_suite::own_theme(crate::theme::Palette::ArtCraft).unwrap();
                let draft = [Part::Text, Part::Muted]
                    .into_iter()
                    .fold(copy_named(own, "Lost").unwrap(), |draft, part| set_part(&draft, part, surface.into()).unwrap());
                let launcher = harness.state_mut().as_mut().unwrap();
                launcher.suite.set_draft(Some(set_exact(&draft, true).unwrap()));
                open(launcher);
                harness.run_steps(5);
                let t = Tokens::get(&harness.ctx);
                assert_eq!((t.ink, t.muted), (surface, surface), "{title}: the page keeps the picks");
                for hovered in buttons {
                    harness.get_by_label(hovered).hover();
                    harness.run_steps(3);
                    let texts = prompt_contrasts(&harness, title, hovered);
                    assert!(texts.len() >= 3, "{title}: a title, what it says and its buttons: {texts:?}");
                    for (text, ratio) in texts {
                        assert!(ratio >= 4.5, "{theme:?}, {title}, over {hovered}: {text:?} is {ratio:.2}");
                    }
                }
            }
        }
    }

    #[test]
    fn uninstall_modal_keeps_safe_keyboard_confirmation_and_responsive_layout() {
        for theme in [ThemeChoice::Light, ThemeChoice::Dark] {
            for width in [560.0, 1180.0] {
                let mut consent = page(width, theme, current(), Rc::new(RefCell::new(Vec::new())));
                consent.state_mut().as_mut().unwrap().open_nightly_consent(egui::Id::unique("polish-consent-reference"));
                consent.run_steps(3);
                let consent_title = consent.get_by_label("Enable Nightly builds?").rect();
                let consent_frame = consent.ctx.memory(|memory| memory.area_rect(egui::Id::unique("nightly-consent-v1"))).unwrap();
                let consent_padding = consent_title.min - consent_frame.min;
                for enabled in [false, true] {
                    let sent = Rc::new(RefCell::new(Vec::new()));
                    let mut harness = page(width, theme, Card { enabled, ..current() }, sent.clone());
                    for cancel_key in [egui::Key::Escape, egui::Key::Enter] {
                        open_more_menu(&mut harness);
                        harness.get_by_label("Uninstall…").focus();
                        harness.key_press(egui::Key::Enter);
                        harness.run_steps(3);
                        let title = harness.get_by_label("Uninstall developer build?").rect();
                        let body = harness.get_by_label("Only this developer build will be removed. Stable copies and user data are kept.").rect();
                        let cancel = harness.get_by_label("Cancel");
                        let frame = harness.ctx.memory(|memory| memory.area_rect(egui::Id::unique("nightly-uninstall-v1"))).unwrap();
                        let padding = title.min - frame.min;
                        assert!((padding - consent_padding).length() < 1.0, "uninstall uses the consent modal's padded frame");
                        assert_eq!(title.height(), consent_title.height(), "both confirmations use the same title typography");
                        assert!(cancel.accesskit_node().is_focused());
                        assert!(title.left() > 0.0 && title.right() < width, "heading stays inside the viewport");
                        assert!(title.bottom() < body.top() && body.bottom() < cancel.rect().top(), "dialog sections have breathing room");
                        assert!(body.left() > 0.0 && body.right() < width, "explanation wraps inside the viewport");
                        assert!(harness.query_by_role(egui::accesskit::Role::Dialog).is_some());
                        harness.key_press(cancel_key);
                        harness.run_steps(3);
                        assert!(harness.state().as_ref().unwrap().nightly.uninstall.is_none());
                        assert!(card(&harness).accesskit_node().is_focused(), "focus returns to the card whose menu opened the dialog");
                        assert!(!sent.borrow().iter().any(|cmd| matches!(cmd, Command::Uninstall { .. })));
                        assert!(harness.state().as_ref().unwrap().nightly.entries.iter().any(|entry| entry.installed.is_some()));
                    }
                    open_more_menu(&mut harness);
                    harness.get_by_label("Uninstall…").focus();
                    harness.key_press(egui::Key::Enter);
                    harness.run_steps(3);
                    harness.key_press(egui::Key::Tab);
                    harness.run_steps(2);
                    assert!(harness.get_by_label("Uninstall developer build").accesskit_node().is_focused());
                    harness.key_press(egui::Key::Enter);
                    harness.run_steps(3);
                    assert_eq!(sent.borrow().iter().filter(|cmd| matches!(cmd, Command::Uninstall { app } if app == "photocraft")).count(), 1);
                    assert_eq!(harness.state().as_ref().unwrap().settings.nightly_enabled, enabled);
                }
            }
        }
    }
    #[test]
    fn shared_selection_pre_release_destination_lists_every_explicit_channel_app_on_every_host() {
        for os in [artcraft_launcher_core::Os::Windows, artcraft_launcher_core::Os::Linux, artcraft_launcher_core::Os::MacOs] {
            let state = NightlyState::new(None, Some(Platform { os, arch: artcraft_launcher_core::Arch::X64 }));
            let expected: Vec<&str> = artcraft_launcher_core::hosted_catalog::apps()
                .iter()
                .filter(|app| app.has_separate_nightly_channel() && app.runs_on(os))
                .map(|app| app.id)
                .collect();
            assert!(expected.len() > 1, "the destination is not a one-app page: {expected:?}");
            assert_eq!(state.entries.iter().map(|entry| entry.app.id).collect::<Vec<_>>(), expected, "{os:?}");
        }
    }
    #[test]
    fn a_running_install_shows_its_progress_instead_of_the_install_action() {
        let sent: Commands = Rc::default();
        let card = Card { installed: None, installable: Some(true), ..current() };
        let mut harness = page(1180.0, ThemeChoice::Light, card, sent);
        assert!(harness.query_by_label("Install").is_some(), "precondition: an installable build offers the install action");
        let set_job = |harness: &mut Harness<'static, Option<LauncherUi>>, job: Option<JobPhase>| {
            let launcher = harness.state_mut().as_mut().unwrap();
            Arc::make_mut(launcher.nightly.entries.iter_mut().find(|entry| entry.app.id == "photocraft").unwrap()).job = job;
        };
        for (phase, caption) in [
            (JobPhase::Downloading { done: 0, total: 0 }, "Downloading…"),
            (JobPhase::Verifying, "Verifying…"),
            (JobPhase::Installing, "Installing…"),
        ] {
            set_job(&mut harness, Some(phase));
            harness.run_steps(3);
            assert!(harness.query_by_label("Install").is_none(), "{caption}: the install action must not stay clickable while installing");
            let progress = harness.get_by_label(caption);
            assert_eq!(progress.accesskit_node().role(), egui::accesskit::Role::ProgressIndicator, "{caption}");
        }
        set_job(&mut harness, None);
        harness.run_steps(3);
        assert!(harness.query_by_label("Install").is_some(), "the action returns when the job ends");
    }

    #[test]
    fn not_listed_and_indeterminate_uninstalled_apps_are_hidden_without_error() {
        const NO_CANDIDATE: &str = "The signed Developer Builds catalog is unavailable or has no current candidate. Refresh before installing; retained copies can still be opened.";
        let card = Card { installed: None, installable: Some(true), ..current() };
        let mut harness = page(1120.0, ThemeChoice::Dark, card, Rc::default());
        let mut not_listed_names = Vec::new();
        {
            let state = &mut harness.state_mut().as_mut().unwrap().nightly;
            for entry in &mut state.entries {
                if entry.app.id == "photocraft" {
                    continue;
                }
                let entry = Arc::make_mut(entry);
                if entry.app.id == "gridcraft" {
                    entry.latest = Some(LatestRelease::Failed(NO_CANDIDATE.into()));
                    state.statuses.insert(
                        entry.app.id.into(),
                        NightlyStatus { attempted_at: Some(1000), stale: true, message: Some(NO_CANDIDATE.into()), ..Default::default() },
                    );
                } else {
                    entry.latest = Some(LatestRelease::None);
                    state
                        .statuses
                        .insert(entry.app.id.into(), NightlyStatus { attempted_at: Some(1000), verified_at: Some(1000), ..Default::default() });
                    not_listed_names.push(entry.app.name);
                }
            }
        }
        harness.run_steps(4);
        harness.get_by_label("PhotoCraft");
        harness.get_by_label("Install");
        assert!(harness.query_by_label("GridCraft").is_none(), "indeterminate uncatalogued app must be omitted");
        for name in not_listed_names {
            assert!(harness.query_by_label(name).is_none(), "NotListed app {name} must be omitted");
        }
        assert!(harness.query_by_label("Check details").is_none(), "hidden unreleased apps must not trigger Check details");
        harness.get_by_label("Checked just now");

        // If the last visible build is withdrawn, the verified catalog is still healthy.
        let state = &mut harness.state_mut().as_mut().unwrap().nightly;
        Arc::make_mut(state.entries.iter_mut().find(|e| e.app.id == "photocraft").unwrap()).latest = Some(LatestRelease::None);
        harness.run_steps(4);
        harness.get_by_label("No developer builds are available right now.");

        // A failed partial sweep can also arrive through status alone.
        let state = &mut harness.state_mut().as_mut().unwrap().nightly;
        Arc::make_mut(state.entries.iter_mut().find(|e| e.app.id == "gridcraft").unwrap()).latest = None;
        state.statuses.get_mut("gridcraft").unwrap().message = Some("The signed Developer Builds catalog is unavailable.".into());
        harness.run_steps(4);
        harness.get_by_label("Couldn’t load developer builds. Check your connection and try again.");
    }

    #[test]
    fn installed_nightly_app_stays_visible_when_not_listed_or_indeterminate() {
        const NO_CANDIDATE: &str = "The signed Developer Builds catalog is unavailable or has no current candidate. Refresh before installing; retained copies can still be opened.";

        let not_listed = Card { installed: Some(Some(CURRENT)), latest: Some(LatestRelease::None), installable: Some(false), ..current() };
        let harness = page(1120.0, ThemeChoice::Dark, not_listed, Rc::default());
        harness.get_by_label("PhotoCraft");
        harness.get_by_label("Open");

        let indeterminate = Card {
            installed: Some(Some(CURRENT)),
            latest: Some(LatestRelease::Failed(NO_CANDIDATE.into())),
            installable: Some(false),
            status: Some(NightlyStatus { attempted_at: Some(1000), stale: true, message: Some(NO_CANDIDATE.into()), ..Default::default() }),
            ..current()
        };
        let mut harness = page(1120.0, ThemeChoice::Dark, indeterminate, Rc::default());
        {
            let state = &mut harness.state_mut().as_mut().unwrap().nightly;
            let grid = Arc::make_mut(state.entries.iter_mut().find(|entry| entry.app.id == "gridcraft").unwrap());
            grid.latest = Some(release(CURRENT));
            grid.installable = Some(true);
            state.statuses.insert("gridcraft".into(), NightlyStatus { attempted_at: Some(1000), verified_at: Some(1000), ..Default::default() });
        }
        harness.run_steps(4);
        harness.get_by_label("PhotoCraft");
        harness.get_by_label("Open");
        assert!(harness.query_by_label("Check details").is_some(), "installed app's indeterminate status stays visible in Check details");
    }
}

#[cfg(test)]
mod trust_gate_tests {
    use super::*;
    use artcraft_launcher_core::protocol::Capabilities;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// A nightly context whose platform trust is (or isn't) configured, as Native reports it.
    struct Context {
        available: bool,
        sent: Rc<RefCell<Vec<Command>>>,
        events: Rc<RefCell<Vec<Event>>>,
    }
    impl Backend for Context {
        fn nightly_available(&self) -> bool {
            self.available
        }
        fn send(&mut self, command: Command) {
            self.sent.borrow_mut().push(command);
        }
        fn poll(&mut self) -> Vec<Event> {
            std::mem::take(&mut *self.events.borrow_mut())
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<Platform> {
            None
        }
        fn now(&self) -> i64 {
            1000
        }
    }

    type Sent = Rc<RefCell<Vec<Command>>>;
    type Pending = Rc<RefCell<Vec<Event>>>;

    fn context(available: bool) -> (NightlyState, Sent, Pending) {
        let (sent, events) = (Rc::default(), Rc::default());
        let backend = Context { available, sent: Rc::clone(&sent), events: Rc::clone(&events) };
        (NightlyState::new(Some(Box::new(backend)), None), sent, events)
    }

    fn installed_copy() -> artcraft_launcher_core::Installed {
        artcraft_launcher_core::Installed {
            version: None,
            source: artcraft_launcher_core::InstallSource::Launcher,
            location: "/nightly/photo".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        }
    }

    fn discovery(sent: &[Command]) -> bool {
        sent.iter()
            .any(|c| matches!(c, Command::Install { .. } | Command::InstallAll { .. } | Command::Replace { .. } | Command::CheckForUpdates { .. }))
    }

    /// With consent but no configured trust nothing is looked for or offered, so nobody
    /// downloads a build only to have the signature check refuse it. Copies already installed
    /// stay manageable.
    #[test]
    fn unconfigured_trust_offers_no_discovery_or_install_but_keeps_management() {
        let (mut state, sent, events) = context(false);
        let settings = Settings { nightly_enabled: true, ..Default::default() };
        assert!(!state.available());
        state.logic(&settings);
        assert!(!discovery(&sent.borrow()), "{:?}", sent.borrow());
        assert!(
            sent.borrow().iter().any(|c| matches!(c, Command::Configure(options) if !options.nightly_enabled)),
            "the context is configured without discovery: {:?}",
            sent.borrow()
        );
        state.send(Command::Install { app: "photocraft".into() }, true);
        state.send(Command::CheckForUpdates { force: true }, true);
        assert!(!discovery(&sent.borrow()));
        events.borrow_mut().extend([
            Event::Latest {
                app: "photocraft".into(),
                latest: LatestRelease::Found(artcraft_launcher_core::Release::default()),
                from: artcraft_launcher_core::protocol::Origin::GitHub,
            },
            Event::Installable { app: "photocraft".into(), installable: true },
        ]);
        state.logic(&settings);
        assert!(state.entries[0].latest.is_none(), "no discovery is shown");
        assert_eq!(state.entries[0].installable, Some(false));
        assert!(!state.destination_visible(true), "no Developer Builds page without a copy to manage");
        Arc::make_mut(&mut state.entries[0]).installed = Some(installed_copy());
        assert!(state.destination_visible(true) && state.destination_visible(false), "a retained copy keeps its page");
        sent.borrow_mut().clear();
        for command in [
            Command::Launch { app: "photocraft".into(), args: Vec::new() },
            Command::Reveal { app: "photocraft".into() },
            Command::Uninstall { app: "photocraft".into() },
        ] {
            state.send(command, true);
        }
        assert_eq!(sent.borrow().len(), 3, "Open, Show and Uninstall still reach the backend: {:?}", sent.borrow());
    }

    #[test]
    fn configured_trust_discovers_and_installs_with_consent() {
        let (mut state, sent, events) = context(true);
        let settings = Settings { nightly_enabled: true, ..Default::default() };
        assert!(state.available());
        state.logic(&settings);
        assert!(sent.borrow().iter().any(|c| matches!(c, Command::CheckForUpdates { .. })), "{:?}", sent.borrow());
        assert!(state.destination_visible(true));
        events.borrow_mut().push(Event::Installable { app: "photocraft".into(), installable: true });
        state.logic(&settings);
        assert_eq!(state.entries[0].installable, Some(true));
        state.send(Command::Install { app: "photocraft".into() }, true);
        assert!(sent.borrow().iter().any(|c| matches!(c, Command::Install { .. })));
        // Consent is still needed where trust is configured.
        let (mut off, sent, _) = context(true);
        off.logic(&Settings::default());
        off.send(Command::Install { app: "photocraft".into() }, false);
        assert!(!discovery(&sent.borrow()));
    }

    /// The stable backend, handing out a nightly context with or without configured trust.
    struct Stable(bool);
    impl Backend for Stable {
        fn nightly_context(&self) -> Option<Box<dyn Backend>> {
            Some(Box::new(Context { available: self.0, sent: Rc::default(), events: Rc::default() }))
        }
        fn send(&mut self, _: Command) {}
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<Platform> {
            None
        }
        fn now(&self) -> i64 {
            1000
        }
    }

    struct Host;
    impl crate::Host for Host {}

    fn settings_open(available: bool, nightly_enabled: bool) -> Harness<'static, Option<LauncherUi>> {
        let mut backend = Some(Stable(available));
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1180.0, 900.0)).build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    if state.is_none()
                        && let Some(backend) = backend.take()
                    {
                        let settings = Settings { language: "en".into(), notify: false, nightly_enabled, ..Default::default() };
                        *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), settings));
                    }
                    if let Some(launcher) = state {
                        launcher.logic(&ui.ctx().clone(), &mut Host);
                        launcher.ui(ui, &mut Host);
                    }
                },
                None,
            );
        harness.run_steps(5);
        harness.get_by_label("Settings").focus();
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        assert!(matches!(harness.state().as_ref().unwrap().dialog, Some(crate::app::Dialog::Settings)));
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Advanced").click();
        harness.run_steps(3);
        harness
    }

    const ENABLE: &str = "Enable Nightly builds…";
    const TURN_OFF: &str = "Turn off Nightly builds";
    const NOT_YET: &str = "Developer builds aren't available on this platform yet.";

    #[test]
    fn settings_says_pre_release_is_not_available_yet_without_configured_trust() {
        let mut harness = settings_open(false, false);
        assert!(harness.get_by_label(ENABLE).accesskit_node().is_disabled(), "consent can't be given");
        harness.get_by_label(NOT_YET);
        // By keyboard, as a user reaches it: the Settings sheet scrolls, so a pointer click
        // depends on where the panel happens to be.
        harness.get_by_label(ENABLE).focus();
        harness.key_press(egui::Key::Space);
        harness.run_steps(3);
        let state = harness.state().as_ref().unwrap();
        assert!(!state.settings.nightly_enabled && !state.nightly.consent_open);
        assert!(harness.query_by_label("Nightly settings").is_none(), "no Developer Builds destination");
    }

    #[test]
    fn settings_offers_pre_release_with_configured_trust() {
        let harness = settings_open(true, false);
        assert!(!harness.get_by_label(ENABLE).accesskit_node().is_disabled());
        assert!(harness.query_by_label(NOT_YET).is_none());
    }

    /// Consent given before the build lost (or never had) trust can still be withdrawn.
    #[test]
    fn an_earlier_choice_can_still_be_turned_off_without_configured_trust() {
        let mut harness = settings_open(false, true);
        assert!(!harness.get_by_label(TURN_OFF).accesskit_node().is_disabled());
        harness.get_by_label(NOT_YET);
        harness.get_by_label(TURN_OFF).focus();
        harness.key_press(egui::Key::Space);
        harness.run_steps(3);
        assert!(!harness.state().as_ref().unwrap().settings.nightly_enabled);
    }
}

#[cfg(test)]
mod auto_update_tests {
    use super::*;
    use artcraft_launcher_core::protocol::{Capabilities, Origin, Source};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    const NOW: i64 = 5_000;
    const OLD_TAG: &str = "0.23.1-nightly.20261119.1.1.g000000000001";
    const NEW_TAG: &str = "v0.23.1-nightly.20261120.1.1.gace4bfc68195";
    const NEWER_TAG: &str = "v0.23.1-nightly.20261121.1.1.gace4bfc68196";

    struct Host;
    impl crate::Host for Host {}

    struct NightlyFake {
        sent: Rc<RefCell<Vec<Command>>>,
        events: Rc<RefCell<Vec<Event>>>,
        clock: Rc<Cell<i64>>,
    }
    impl Backend for NightlyFake {
        fn send(&mut self, command: Command) {
            self.sent.borrow_mut().push(command);
        }
        fn poll(&mut self) -> Vec<Event> {
            std::mem::take(&mut *self.events.borrow_mut())
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<Platform> {
            None
        }
        fn now(&self) -> i64 {
            self.clock.get()
        }
    }

    struct StableFake {
        manage_apps: bool,
        nightly_sent: Rc<RefCell<Vec<Command>>>,
        nightly_events: Rc<RefCell<Vec<Event>>>,
        clock: Rc<Cell<i64>>,
    }
    impl Backend for StableFake {
        fn nightly_context(&self) -> Option<Box<dyn Backend>> {
            Some(Box::new(NightlyFake {
                sent: Rc::clone(&self.nightly_sent),
                events: Rc::clone(&self.nightly_events),
                clock: Rc::clone(&self.clock),
            }))
        }
        fn send(&mut self, _: Command) {}
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: self.manage_apps, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<Platform> {
            None
        }
        fn now(&self) -> i64 {
            self.clock.get()
        }
    }

    fn installed(version: &str) -> artcraft_launcher_core::Installed {
        artcraft_launcher_core::Installed {
            version: artcraft_launcher_core::version::parse(version),
            source: artcraft_launcher_core::InstallSource::Launcher,
            location: "/nightly/photo".into(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        }
    }

    fn offer_events(installed_version: Option<&str>, latest_tag: &str) -> Vec<Event> {
        vec![
            Event::Detected { app: "photocraft".into(), installed: installed_version.map(installed) },
            Event::NightlyStatus {
                app: "photocraft".into(),
                status: NightlyStatus { attempted_at: Some(NOW), verified_at: Some(NOW), ..Default::default() },
            },
            Event::Latest {
                app: "photocraft".into(),
                latest: LatestRelease::Found(artcraft_launcher_core::Release { tag: latest_tag.into(), ..Default::default() }),
                from: Origin::GitHub,
            },
            Event::Installable { app: "photocraft".into(), installable: true },
            Event::CheckFinished { at: NOW, source: Source::GitHubApi, rate_limited_until: None },
        ]
    }

    fn install_offers(sent: &RefCell<Vec<Command>>) -> Vec<(String, String)> {
        sent.borrow()
            .iter()
            .filter_map(|command| match command {
                Command::InstallOffer { app, offer } => Some((app.clone(), offer.tag.clone())),
                _ => None,
            })
            .collect()
    }

    type Sent = Rc<RefCell<Vec<Command>>>;
    type Pending = Rc<RefCell<Vec<Event>>>;

    struct Fixture {
        ctx: egui::Context,
        launcher: LauncherUi,
        sent: Sent,
        events: Pending,
        clock: Rc<Cell<i64>>,
    }

    fn setup(auto_update: bool, manage_apps: bool) -> Fixture {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let events = Rc::new(RefCell::new(Vec::new()));
        let clock = Rc::new(Cell::new(NOW));
        let stable = StableFake { manage_apps, nightly_sent: Rc::clone(&sent), nightly_events: Rc::clone(&events), clock: Rc::clone(&clock) };
        let ctx = egui::Context::default();
        let settings = Settings { auto_update, nightly_enabled: true, notify: false, ..Default::default() };
        let launcher = LauncherUi::new(&ctx, Box::new(stable), settings);
        Fixture { ctx, launcher, sent, events, clock }
    }

    #[test]
    fn installed_nightly_auto_updates_once_per_tag_and_queues_newer_tags() {
        let mut f = setup(true, true);
        f.events.borrow_mut().extend(offer_events(Some(OLD_TAG), NEW_TAG));
        f.launcher.logic(&f.ctx, &mut Host);
        assert_eq!(install_offers(&f.sent), [("photocraft".to_string(), NEW_TAG.to_string())]);

        // Repeat ticks and duplicate check events for the same tag do not re-queue.
        f.launcher.logic(&f.ctx, &mut Host);
        f.events.borrow_mut().push(Event::CheckFinished { at: NOW, source: Source::GitHubApi, rate_limited_until: None });
        f.launcher.logic(&f.ctx, &mut Host);
        assert_eq!(install_offers(&f.sent), [("photocraft".to_string(), NEW_TAG.to_string())]);

        // A newer nightly tag is queued once.
        f.events.borrow_mut().extend([
            Event::Latest {
                app: "photocraft".into(),
                latest: LatestRelease::Found(artcraft_launcher_core::Release { tag: NEWER_TAG.into(), ..Default::default() }),
                from: Origin::GitHub,
            },
            Event::CheckFinished { at: NOW, source: Source::GitHubApi, rate_limited_until: None },
        ]);
        f.launcher.logic(&f.ctx, &mut Host);
        assert_eq!(install_offers(&f.sent), [("photocraft".to_string(), NEW_TAG.to_string()), ("photocraft".to_string(), NEWER_TAG.to_string())]);
    }

    #[test]
    fn nightly_auto_update_is_not_queued_when_auto_update_is_disabled() {
        let mut f = setup(false, true);
        f.events.borrow_mut().extend(offer_events(Some(OLD_TAG), NEW_TAG));
        f.launcher.logic(&f.ctx, &mut Host);
        f.launcher.logic(&f.ctx, &mut Host);
        assert!(install_offers(&f.sent).is_empty(), "expected no nightly auto-update: {:?}", f.sent.borrow());
    }

    /// Ignore updates is about the Stable copy, whose menu holds it: a Developer Build is a copy of
    /// its own, with no such control on its page, so it keeps following automatic updates.
    #[test]
    fn ignoring_the_stable_copys_updates_leaves_the_nightly_auto_update_alone() {
        let mut f = setup(true, true);
        f.launcher.toggle_ignore_updates("photocraft");
        assert!(f.launcher.settings.updates_ignored("photocraft"));
        f.events.borrow_mut().extend(offer_events(Some(OLD_TAG), NEW_TAG));
        f.launcher.logic(&f.ctx, &mut Host);
        assert_eq!(install_offers(&f.sent), [("photocraft".to_string(), NEW_TAG.to_string())]);
    }

    #[test]
    fn uninstalled_nightly_is_not_auto_installed() {
        let mut f = setup(true, true);
        f.events.borrow_mut().extend(offer_events(None, NEW_TAG));
        f.launcher.logic(&f.ctx, &mut Host);
        f.launcher.logic(&f.ctx, &mut Host);
        assert!(install_offers(&f.sent).is_empty(), "must never auto-install an uninstalled nightly: {:?}", f.sent.borrow());
    }

    #[test]
    fn installed_nightly_waits_until_verification_hold_expires_without_an_event() {
        let mut f = setup(true, true);
        f.events.borrow_mut().extend(offer_events(Some(OLD_TAG), NEW_TAG));
        f.events.borrow_mut().push(Event::NightlyStatus {
            app: "photocraft".into(),
            status: NightlyStatus { attempted_at: Some(NOW), verified_at: Some(NOW), verification_retry_at: Some(NOW + 2), ..Default::default() },
        });
        f.launcher.logic(&f.ctx, &mut Host);
        assert!(install_offers(&f.sent).is_empty());
        f.clock.set(NOW + 1);
        f.launcher.logic(&f.ctx, &mut Host);
        assert!(install_offers(&f.sent).is_empty());
        f.clock.set(NOW + 2);
        f.launcher.logic(&f.ctx, &mut Host);
        assert_eq!(install_offers(&f.sent), [("photocraft".to_string(), NEW_TAG.to_string())]);
        f.launcher.logic(&f.ctx, &mut Host);
        assert_eq!(install_offers(&f.sent).len(), 1);
    }

    #[test]
    fn auto_update_requires_a_known_older_nightly_build() {
        for (existing, offer) in [("unknown", NEW_TAG), ("0.23.1", NEW_TAG), ("0.23.1-nightly", NEW_TAG), (NEWER_TAG, NEW_TAG), (OLD_TAG, "v0.23.2")]
        {
            let mut f = setup(true, true);
            f.events.borrow_mut().extend(offer_events(Some(existing), offer));
            f.launcher.logic(&f.ctx, &mut Host);
            assert!(install_offers(&f.sent).is_empty(), "could not prove upgrade from {existing} to {offer}");
        }
    }

    #[test]
    fn installed_nightly_skips_auto_update_when_current_busy_or_unmanaged() {
        // Already up to date.
        let mut f = setup(true, true);
        f.events.borrow_mut().extend(offer_events(Some(NEW_TAG), NEW_TAG));
        f.launcher.logic(&f.ctx, &mut Host);
        assert!(install_offers(&f.sent).is_empty(), "up-to-date nightly should not re-update: {:?}", f.sent.borrow());

        // Active nightly job in progress.
        let mut f = setup(true, true);
        f.events.borrow_mut().push(Event::Progress { app: "photocraft".into(), phase: JobPhase::Downloading { done: 10, total: 100 } });
        f.events.borrow_mut().extend(offer_events(Some(OLD_TAG), NEW_TAG));
        f.launcher.logic(&f.ctx, &mut Host);
        assert!(install_offers(&f.sent).is_empty(), "busy nightly should not queue another update: {:?}", f.sent.borrow());

        // Platform without manage_apps capability.
        let mut f = setup(true, false);
        f.events.borrow_mut().extend(offer_events(Some(OLD_TAG), NEW_TAG));
        f.launcher.logic(&f.ctx, &mut Host);
        assert!(install_offers(&f.sent).is_empty(), "unmanaged host should not auto-update nightlies: {:?}", f.sent.borrow());
    }
}

/// Developer Builds UI driven by a real Native backend's own events (Native's `test-support`
/// bridge; Linux, where its fixture's signing trust is configured). Only the UI's clock is injected.
#[cfg(test)]
#[cfg(target_os = "linux")]
mod native_bridge_tests {
    use super::*;
    use artcraft_launcher_core::protocol::Capabilities;
    use artcraft_launcher_native::backend::test_support::{Scenario, developer_builds_backend};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Mutex;

    struct Host;
    impl crate::Host for Host {}

    struct Stable;
    impl Backend for Stable {
        fn send(&mut self, _: Command) {}
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<Platform> {
            None
        }
        fn now(&self) -> i64 {
            0
        }
    }

    /// The real Native backend, with every command it is sent recorded and the UI's clock injected.
    struct Clocked {
        native: artcraft_launcher_native::NativeBackend,
        now: Rc<Cell<i64>>,
        sent: Rc<RefCell<Vec<Command>>>,
    }
    impl Backend for Clocked {
        fn has_active_jobs(&self) -> bool {
            self.native.has_active_jobs()
        }
        fn nightly_available(&self) -> bool {
            self.native.nightly_available()
        }
        fn send(&mut self, command: Command) {
            self.sent.borrow_mut().push(command.clone());
            self.native.send(command);
        }
        fn poll(&mut self) -> Vec<Event> {
            self.native.poll()
        }
        fn capabilities(&self) -> Capabilities {
            self.native.capabilities()
        }
        fn platform(&self) -> Option<Platform> {
            self.native.platform()
        }
        fn now(&self) -> i64 {
            self.now.get()
        }
    }

    struct Bridge {
        harness: Harness<'static, Option<LauncherUi>>,
        clock: Rc<Cell<i64>>,
        sent: Rc<RefCell<Vec<Command>>>,
        requests: Arc<Mutex<Vec<String>>>,
        offer: artcraft_launcher_core::Release,
        root: std::path::PathBuf,
    }
    impl Drop for Bridge {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn bridge(name: &str, scenario: &Scenario) -> Bridge {
        let root = std::env::temp_dir().join(format!("artcraft-ui-native-bridge-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (native, offer) = developer_builds_backend(&root, requests.clone(), scenario).unwrap();
        let clock = Rc::new(Cell::new(artcraft_launcher_native::now()));
        let sent: Rc<RefCell<Vec<Command>>> = Rc::default();
        let mut backend = Some(Clocked { native, now: clock.clone(), sent: sent.clone() });
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1180.0, 900.0)).build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    let launcher = state.get_or_insert_with(|| {
                        let mut launcher = LauncherUi::new(
                            ui.ctx(),
                            Box::new(Stable),
                            Settings { language: "en".into(), nightly_enabled: true, notify: false, ..Default::default() },
                        );
                        let native = backend.take().map(|backend| Box::new(backend) as Box<dyn Backend>);
                        launcher.nightly = NightlyState::new(native, None);
                        launcher.nightly.active = true;
                        launcher
                    });
                    launcher.logic(&ui.ctx().clone(), &mut Host);
                    launcher.ui(ui, &mut Host);
                },
                None,
            );
        harness.run_steps(5);
        Bridge { harness, clock, sent, requests, offer, root }
    }

    fn checks(sent: &RefCell<Vec<Command>>) -> usize {
        sent.borrow().iter().filter(|command| matches!(command, Command::CheckForUpdates { .. })).count()
    }

    #[test]
    fn review_followup_real_native_retry_after_holds_install_until_its_deadline_without_a_refresh() {
        let mut b = bridge("retry-after", &Scenario { retry_after: 600, ..Default::default() });
        b.harness.get_by_label("Install").focus();
        b.harness.key_press(egui::Key::Enter);
        b.harness.run_steps(5);
        assert_eq!(b.requests.lock().unwrap().len(), 1, "the click asked only for the selected build's descriptor: {:?} {:?}", b.requests, b.sent);
        assert!(b.harness.query_by_label("Install").is_none(), "Native's real Retry-After holds Install");
        let deadline = b.harness.state().as_ref().unwrap().nightly.statuses["photocraft"].verification_retry_at.unwrap();
        b.clock.set(deadline - 1);
        b.harness.run_steps(3);
        assert!(b.harness.query_by_label("Install").is_none());
        b.clock.set(deadline);
        b.harness.run_steps(3);
        b.harness.get_by_label("Install").focus();
        b.harness.key_press(egui::Key::Enter);
        b.harness.run_steps(3);
        let offers: Vec<_> = b
            .sent
            .borrow()
            .iter()
            .filter_map(|command| match command {
                Command::InstallOffer { offer, .. } => Some((**offer).clone()),
                _ => None,
            })
            .collect();
        assert_eq!(offers, [b.offer.clone(), b.offer.clone()], "the same current offer returns at the deadline");
        assert_eq!(checks(&b.sent), 0, "no catalog refresh restored it");
    }

    #[test]
    fn review_followup_real_native_catalog_hold_retries_an_expired_offer_exactly_at_its_deadline() {
        let now = artcraft_launcher_native::now();
        let held = now + 900;
        let scenario =
            Scenario { reconciled_at: now - 2 * 60 * 60 - 10, checked_at: now - 120, catalog_held_until: Some(held), ..Default::default() };
        let mut b = bridge("catalog-hold", &scenario);
        assert_eq!(checks(&b.sent), 1, "the expired offer was revalidated before the hourly gate: {:?}", b.sent);
        assert!(b.requests.lock().unwrap().is_empty(), "the ArtCraft throttle held that request");
        assert_eq!(b.harness.state().as_ref().unwrap().nightly.held_back_until, Some(held), "Native reported the hold's deadline");
        for at in [now + 60, now + 300, held - 1] {
            b.clock.set(at);
            b.harness.run_steps(2);
            assert_eq!(checks(&b.sent), 1, "no request before the hold ends ({at})");
        }
        b.clock.set(held);
        b.harness.run_steps(3);
        assert_eq!(checks(&b.sent), 2, "exactly one automatic retry at the deadline");
        assert!(!b.sent.borrow().iter().any(|command| matches!(command, Command::CheckForUpdates { force: true })), "no manual action");
    }
}
