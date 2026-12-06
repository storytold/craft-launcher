//! Timed spans for the desktop shell's frame log. Off, and free, unless the shell turns it on.
//!
//! `span` times a piece of a frame. The shell takes the spans at the start of the next frame and
//! writes them beside that frame's time, so a slow frame names the code that was slow. On the web
//! build `span` only runs the closure: there is no frame log there.

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, PoisonError};

    static ON: AtomicBool = AtomicBool::new(false);
    static SPANS: Mutex<Vec<(&'static str, f32)>> = Mutex::new(Vec::new());

    /// Starts collecting spans. The caller must then call [`take`] every frame, or they pile up.
    pub fn enable() {
        ON.store(true, Ordering::Relaxed);
    }

    /// The spans since the last call, as (name, milliseconds), in the order they ended.
    pub fn take() -> Vec<(&'static str, f32)> {
        std::mem::take(&mut *SPANS.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn span<R>(name: &'static str, run: impl FnOnce() -> R) -> R {
        if !ON.load(Ordering::Relaxed) {
            return run();
        }
        let start = std::time::Instant::now();
        let result = run();
        SPANS.lock().unwrap_or_else(PoisonError::into_inner).push((name, start.elapsed().as_secs_f32() * 1000.0));
        result
    }

    /// Milliseconds on a clock of this module's own, for timing work that spans frames. Zero,
    /// with no clock read, while the log is off.
    pub fn now_ms() -> f64 {
        if !ON.load(Ordering::Relaxed) {
            return 0.0;
        }
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64() * 1000.0
    }

    /// Records a span timed by the caller. A name that starts with `event.` gets its own log line.
    pub fn record(name: &'static str, ms: f64) {
        if ON.load(Ordering::Relaxed) {
            SPANS.lock().unwrap_or_else(PoisonError::into_inner).push((name, ms as f32));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::{enable, now_ms, record, span, take};

#[cfg(target_arch = "wasm32")]
pub fn span<R>(_name: &'static str, run: impl FnOnce() -> R) -> R {
    run()
}

#[cfg(target_arch = "wasm32")]
pub fn now_ms() -> f64 {
    0.0
}

#[cfg(target_arch = "wasm32")]
pub fn record(_name: &'static str, _ms: f64) {}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// One test, because the switch is process-wide and never turns off again.
    #[test]
    fn spans_are_kept_only_once_enabled_and_take_empties_them() {
        assert_eq!(span("off", || 7), 7);
        record("off.record", 1.0);
        assert!(take().is_empty(), "nothing is kept before the shell turns the log on");
        assert_eq!(now_ms(), 0.0, "the clock is not read while the log is off");
        enable();
        assert_eq!(span("on", || 7), 7, "a timed closure still returns its value");
        record("event.on", 2.0);
        let names: Vec<_> = take().into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["on", "event.on"]);
        assert!(take().is_empty(), "taking the spans empties them");
    }
}
