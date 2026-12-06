//! Frame log for performance checks. It is off unless `ARTCRAFT_LAUNCHER_FRAME_LOG` names a file.
//!
//! About once a second, on the first frame after that second ends, it writes one line: seconds
//! since the first frame, how many frames were drawn, the mean and longest frame time eframe
//! reported, and which code asked for the repaints. A still window that keeps drawing shows up as
//! lines with many frames, and the causes say which call keeps it awake. No frames, no lines.
//!
//! A frame longer than [`SLOW`] also gets its own `slow` line at once, with the page and the
//! timed spans the UI crate recorded during it (`artcraft_launcher_ui_egui::perf`). A span named
//! `event.*` (a catalog request, say) gets an `event` line whatever the frame took.
//!
//! The log holds page names, timings and the source lines that asked for a repaint: nothing
//! about the user or their files.
//!
//! shortcut: frame time is eframe's own `cpu_usage` (UI and tessellation, not GPU present);
//! upgrade to a GPU timer if present time ever needs measuring.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

struct Log {
    out: File,
    start: Instant,
    since: Instant,
    frames: u32,
    total: f32,
    longest: f32,
    causes: BTreeMap<String, u32>,
    /// egui's number for the last frame counted, so a frame drawn in several passes counts once.
    counted: Option<u64>,
    /// The page the last UI pass drew ([`drew`]): the frame the time and the spans belong to.
    page: String,
}

/// A frame this long gets its own line: about one frame of a 240 Hz display.
const SLOW: f32 = 0.004;

static LOG: OnceLock<Option<Mutex<Log>>> = OnceLock::new();

fn open() -> Option<Mutex<Log>> {
    let path = std::env::var_os("ARTCRAFT_LAUNCHER_FRAME_LOG")?;
    let out = File::create(path).ok()?;
    let now = Instant::now();
    artcraft_launcher_ui_egui::perf::enable();
    Some(Mutex::new(Log {
        out,
        start: now,
        since: now,
        frames: 0,
        total: 0.0,
        longest: 0.0,
        causes: BTreeMap::new(),
        counted: None,
        page: String::new(),
    }))
}

/// Notes the page a UI pass drew (`LauncherUi::drawn_page`). Call after each pass: a click in the
/// header changes the page before it is drawn, and a click in the page changes it after, so
/// neither the page at the start of the pass nor the one at its end is always the one drawn.
pub fn drew(page: &dyn std::fmt::Debug) {
    let Some(log) = LOG.get_or_init(open) else { return };
    log.lock().unwrap_or_else(PoisonError::into_inner).page = format!("{page:?}");
}

/// Counts this frame. Call at the start of each UI pass, and [`drew`] after it.
pub fn frame(ctx: &egui::Context, frame: &eframe::Frame) {
    let Some(log) = LOG.get_or_init(open) else { return };
    let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
    // egui can run the UI again for the same frame (`request_discard`). The frame counts once,
    // and the spans of its later passes stay with it until the next frame takes them.
    let nr = ctx.cumulative_frame_nr();
    if log.counted == Some(nr) {
        return;
    }
    log.counted = Some(nr);
    // The time and the spans read below are the previous frame's, so the page it drew names them.
    let page = log.page.clone();
    if log.since.elapsed() >= Duration::from_secs(1) && log.frames > 0 {
        let causes: Vec<String> = log.causes.iter().map(|(cause, count)| format!("{count}x {cause}")).collect();
        let line = format!(
            "t={:.1}s frames={} mean_ms={:.2} longest_ms={:.2} causes=[{}]\n",
            log.since.duration_since(log.start).as_secs_f32(),
            log.frames,
            log.total / log.frames as f32 * 1000.0,
            log.longest * 1000.0,
            causes.join("; ")
        );
        // A failed write only loses a diagnostic line.
        let _ = log.out.write_all(line.as_bytes());
        log.since = Instant::now();
        log.frames = 0;
        log.total = 0.0;
        log.longest = 0.0;
        log.causes.clear();
    }
    log.frames += 1;
    // eframe reports the time the previous frame took.
    let took = frame.info().cpu_usage.unwrap_or(0.0);
    log.total += took;
    let spans = artcraft_launcher_ui_egui::perf::take();
    for (name, ms) in spans.iter().filter(|(name, _)| name.starts_with("event.")) {
        let line = format!("event t={:.2}s page={page} {name}={ms:.0}ms\n", log.start.elapsed().as_secs_f32());
        let _ = log.out.write_all(line.as_bytes());
    }
    if took >= SLOW {
        let spans: Vec<String> = spans.iter().map(|(name, ms)| format!("{name}={ms:.2}")).collect();
        let line = format!("slow t={:.1}s page={page} ms={:.2} spans=[{}]\n", log.start.elapsed().as_secs_f32(), took * 1000.0, spans.join(" "));
        let _ = log.out.write_all(line.as_bytes());
    }
    log.longest = log.longest.max(took);
    for cause in ctx.repaint_causes() {
        *log.causes.entry(cause.to_string()).or_insert(0) += 1;
    }
}
