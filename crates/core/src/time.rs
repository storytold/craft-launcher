//! Just enough calendar to read GitHub's timestamps and show them (the conversion goes through
//! chrono; this module owns only the parsing and the output format strings).
//!
//! # Internationalisation
//! [`format_ago`] and [`format_date`] are English-only fallbacks. Translatable UI must use
//! [`ago_kind`] plus [`month_short_en`] (or [`civil_from_unix`] directly) and render through
//! the UI crate's `tl!` / `trn` / `fmt` helpers, so this crate stays pure and wasm-safe with
//! no dependency on `ui-egui`:
//! - [`TimeAgo::JustNow`] → `tl!("just now")`
//! - [`TimeAgo::Minutes(n)`] → `trn(n, "{n} min ago", "{n} min ago")`
//! - [`TimeAgo::Hours(n)`] → `trn(n, "{n} h ago", "{n} h ago")`
//! - [`TimeAgo::Yesterday`] → `tl!("yesterday")`
//! - [`TimeAgo::Days(n)`] → `trn(n, "{n} day ago", "{n} days ago")`
//! - [`TimeAgo::Date(secs)`] → `fmt(tl!("{month} {day}, {year}"), …)` with the month from
//!   [`month_short_en`] translated via `tr_ctx("month", …)` and `{day}` / `{year}` filled in.

use chrono::{Datelike, Days, NaiveDate};

/// What a relative timestamp means, without any language attached.
///
/// The UI translates each variant (`tl!` / `trn` / `fmt`); see the module docs. Counts are
/// non-negative. [`TimeAgo::Date`] carries the original Unix time for the date fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimeAgo {
    /// Less than a minute old (or in the future).
    JustNow,
    /// Minutes old (1–59).
    Minutes(u64),
    /// Hours old (1–23).
    Hours(u64),
    /// Between one and two days old.
    Yesterday,
    /// Days old (2–29).
    Days(u64),
    /// Thirty days or older: show the calendar date; carries the original Unix time.
    Date(i64),
}

/// Seconds since the Unix epoch for an RFC 3339 UTC timestamp such as `2026-10-08T14:52:50Z`.
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    let bytes = text.trim().as_bytes();
    if bytes.len() < 19 || bytes.get(4) != Some(&b'-') || bytes.get(7) != Some(&b'-') || !matches!(bytes.get(10), Some(b'T' | b't' | b' ')) {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<i64> {
        let slice = std::str::from_utf8(bytes.get(from..to)?).ok()?;
        if !slice.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        slice.parse().ok()
    };
    let (year, month, day) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hour, minute, second) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // Offsets other than Z: GitHub always sends Z, but honour ±hh:mm if present.
    let tail = std::str::from_utf8(bytes.get(19..)?).ok()?;
    let tail = tail.strip_prefix('.').map_or(tail, |t| t.trim_start_matches(|c: char| c.is_ascii_digit()));
    let offset = match tail {
        "" | "Z" | "z" => 0,
        t if t.len() == 6 && (t.starts_with('+') || t.starts_with('-')) => {
            let sign = if t.starts_with('-') { -1 } else { 1 };
            let offset_hours: i64 = t.get(1..3)?.parse().ok()?;
            let offset_minutes: i64 = t.get(4..6)?.parse().ok()?;
            sign * (offset_hours * 3600 + offset_minutes * 60)
        }
        _ => return None,
    };
    Some(days_from_civil(year, month, day)? * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// Whether `(year, month, day)` is a valid date on the Gregorian calendar (via chrono), with no
/// rollover for days past a month's length.
pub fn is_valid_civil_date(year: i64, month: u32, day: u32) -> bool {
    let Ok(y) = i32::try_from(year) else {
        return false;
    };
    // Years are limited to -9999..=9999, the span the implementation this replaces accepted;
    // chrono's range is far wider, so the bounds are checked explicitly to keep the same
    // answers.
    if !(-9999..=9999).contains(&y) {
        return false;
    }
    NaiveDate::from_ymd_opt(y, month, day).is_some()
}

/// Days since 1970-01-01 (through chrono's civil calendar). A day past the month's length rolls
/// over the way the old Hinnant arithmetic did (e.g. `2026-02-30` → `2026-03-02`). `None` for a
/// year outside chrono's range, or a day before the 1st.
fn days_from_civil(y: i64, m: i64, d: i64) -> Option<i64> {
    let first = NaiveDate::from_ymd_opt(i32::try_from(y).ok()?, u32::try_from(m).ok()?, 1)?;
    let date = first.checked_add_days(Days::new(u64::try_from(d.checked_sub(1)?).ok()?))?;
    Some(i64::from(date.to_epoch_days()))
}

/// `(hour, minute)` of the Unix time `secs` on a UTC clock. The seconds wrap onto the
/// 24-hour clock, so every `i64` has an answer.
pub fn clock_from_unix(secs: i64) -> (i8, i8) {
    let secs_of_day = secs.rem_euclid(86_400);
    (i8::try_from(secs_of_day / 3_600).unwrap_or(0), i8::try_from(secs_of_day % 3_600 / 60).unwrap_or(0))
}

/// (year, month, day) for a Unix time (UTC). chrono's civil calendar spans only about ±262,000
/// years, far narrower than the whole `i64` the old hand-rolled `Hinnant` code converted, so the
/// instant is first moved into range by whole 400-year Gregorian cycles (the calendar repeats every
/// 400 years = `146_097` days; the range extension craft-contrib's standards/time.md sanctions) and the real year
/// restored afterwards. chrono still does the month/day; the cycle count only shifts the year,
/// keeping every `i64` exact (e.g. `i64::MAX` → year 292277026596, `i64::MIN` → year
/// -292277022657), with no epoch fallback for a value the old code converted.
pub fn civil_from_unix(secs: i64) -> (i64, u32, u32) {
    let days = secs.div_euclid(86_400);
    let (cycles, rest) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    // `rest` is in `0..146_097` (under one 400-year cycle), so it fits an `i32` and the date always
    // lands in 1970..=2369, comfortably inside chrono's range; the 1970-01-01 fallback is unreachable.
    let date = i32::try_from(rest).ok().and_then(NaiveDate::from_epoch_days).unwrap_or_default();
    // Restore the real year through `i128` so `cycles * 400` can't overflow at the `i64` extremes.
    let y = i128::from(date.year()) + i128::from(cycles) * 400;
    let year = i64::try_from(y).unwrap_or(if y < 0 { i64::MIN } else { i64::MAX });
    (year, date.month(), date.day())
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// English three-letter month abbreviation for month `m` (1–12); `"?"` when out of range.
/// Source key for `tr_ctx("month", …)` at the call site; never shown untranslated in
/// non-English UI.
pub fn month_short_en(m: u32) -> &'static str {
    if (1..=12).contains(&m) { MONTHS.get((m - 1) as usize).copied().unwrap_or("?") } else { "?" }
}

/// `Oct 8, 2026`
pub fn format_date(secs: i64) -> String {
    let (y, m, d) = civil_from_unix(secs);
    let month = month_short_en(m);
    format!("{month} {d}, {y}")
}

/// Classify a timestamp for translation-neutral rendering (no allocation, no English).
/// Thresholds match [`format_ago`]: <60s → [`TimeAgo::JustNow`], <1h → minutes,
/// <1d → hours, <2d → yesterday, <30d → days, older → [`TimeAgo::Date`].
pub fn ago_kind(secs: i64, now: i64) -> TimeAgo {
    let dt = now.saturating_sub(secs);
    if dt < 60 {
        TimeAgo::JustNow
    } else if dt < 3600 {
        TimeAgo::Minutes(u64::try_from(dt / 60).unwrap_or(0))
    } else if dt < 86_400 {
        TimeAgo::Hours(u64::try_from(dt / 3600).unwrap_or(0))
    } else if dt < 172_800 {
        TimeAgo::Yesterday
    } else if dt < 2_592_000 {
        TimeAgo::Days(u64::try_from(dt / 86_400).unwrap_or(0))
    } else {
        TimeAgo::Date(secs)
    }
}

/// `just now`, `5 min ago`, `3 h ago`, `yesterday`, `4 days ago`, or the date.
///
/// English-only fallback; translatable UI should match on [`ago_kind`] instead.
pub fn format_ago(secs: i64, now: i64) -> String {
    match ago_kind(secs, now) {
        TimeAgo::JustNow => "just now".into(),
        TimeAgo::Minutes(n) => format!("{n} min ago"),
        TimeAgo::Hours(n) => format!("{n} h ago"),
        TimeAgo::Yesterday => "yesterday".into(),
        TimeAgo::Days(n) => format!("{n} days ago"),
        TimeAgo::Date(s) => format_date(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_reads_any_unix_time() {
        assert_eq!(clock_from_unix(0), (0, 0));
        assert_eq!(clock_from_unix(13 * 3600 + 7 * 60 + 59), (13, 7));
        assert_eq!(clock_from_unix(-60), (23, 59), "before 1970 the clock runs back from midnight");
        assert_eq!(clock_from_unix(i64::MAX), (15, 30));
        assert_eq!(clock_from_unix(i64::MIN), (8, 29));
    }

    #[test]
    fn reads_github_timestamps() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-10-08T14:52:50Z"), Some(1_791_471_170));
        assert_eq!(parse_rfc3339("2026-10-08T16:52:50+02:00"), Some(1_791_471_170));
        assert_eq!(parse_rfc3339("2026-10-08T14:52:50.123Z"), Some(1_791_471_170));
        for bad in ["", "2026-10-08", "2026-13-08T00:00:00Z", "2026-10-08T14:52:50Q", "20x6-10-08T14:52:50Z"] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn shows_dates_people_read() {
        assert_eq!(format_date(1_791_471_170), "Oct 8, 2026");
        assert_eq!(civil_from_unix(951_782_400), (2000, 2, 29));
        // Year 10000 is inside chrono's range; the `i64` extremes below are far outside it, and the
        // 400-year cycle reduction keeps the dates the old conversion produced.
        assert_eq!(civil_from_unix(253_402_300_800), (10000, 1, 1));
        // The `i64` extremes stay the dates the old Hinnant code produced, not the epoch.
        assert_eq!(civil_from_unix(i64::MAX), (292_277_026_596, 12, 4));
        assert_eq!(civil_from_unix(i64::MIN), (-292_277_022_657, 1, 27));
        assert_eq!(format_date(i64::MAX), "Dec 4, 292277026596");
        assert_eq!(format_date(i64::MIN), "Jan 27, -292277022657");
        let now = 1_791_471_170;
        assert_eq!(format_ago(now - 5, now), "just now");
        assert_eq!(format_ago(now - 600, now), "10 min ago");
        assert_eq!(format_ago(now - 7200, now), "2 h ago");
        assert_eq!(format_ago(now - 90_000, now), "yesterday");
        assert_eq!(format_ago(now - 5 * 86_400, now), "5 days ago");
        assert_eq!(format_ago(now - 90 * 86_400, now), "Jul 10, 2026");
    }

    #[test]
    fn ago_kind_matches_the_english_fallback() {
        let now = 1_791_471_170;
        let cases: [(i64, TimeAgo, &str); 7] = [
            (5, TimeAgo::JustNow, "just now"),
            (600, TimeAgo::Minutes(10), "10 min ago"),
            (7200, TimeAgo::Hours(2), "2 h ago"),
            (90_000, TimeAgo::Yesterday, "yesterday"),
            (5 * 86_400, TimeAgo::Days(5), "5 days ago"),
            (90 * 86_400, TimeAgo::Date(now - 90 * 86_400), "Jul 10, 2026"),
            (-30, TimeAgo::JustNow, "just now"),
        ];
        for (delta, kind, english) in cases {
            assert_eq!(ago_kind(now - delta, now), kind, "{english}");
            assert_eq!(format_ago(now - delta, now), english);
        }
        // Boundaries.
        assert_eq!(ago_kind(now - 59, now), TimeAgo::JustNow);
        assert_eq!(ago_kind(now - 60, now), TimeAgo::Minutes(1));
        assert_eq!(ago_kind(now - 3599, now), TimeAgo::Minutes(59));
        assert_eq!(ago_kind(now - 3600, now), TimeAgo::Hours(1));
        assert_eq!(ago_kind(now - 86_399, now), TimeAgo::Hours(23));
        assert_eq!(ago_kind(now - 86_400, now), TimeAgo::Yesterday);
        assert_eq!(ago_kind(now - 172_799, now), TimeAgo::Yesterday);
        assert_eq!(ago_kind(now - 172_800, now), TimeAgo::Days(2));
        assert_eq!(ago_kind(now - 2_591_999, now), TimeAgo::Days(29));
        assert!(matches!(ago_kind(now - 2_592_000, now), TimeAgo::Date(_)));
    }

    #[test]
    fn month_keys_cover_the_calendar() {
        let names = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        for (i, name) in names.iter().enumerate() {
            let m = u32::try_from(i + 1).unwrap_or(1);
            assert_eq!(month_short_en(m), *name);
        }
        assert_eq!(month_short_en(0), "?");
        assert_eq!(month_short_en(13), "?");
    }

    #[test]
    fn validates_gregorian_calendar_dates_without_rollover() {
        for (y, m, d) in [(2026, 11, 20), (2024, 2, 29), (2000, 2, 29), (2026, 1, 31), (2026, 12, 31)] {
            assert!(is_valid_civil_date(y, m, d), "{y}-{m:02}-{d:02}");
        }
        for (y, m, d) in [(2026, 2, 29), (1900, 2, 29), (2026, 2, 30), (2026, 4, 31), (2026, 0, 10), (2026, 13, 1), (2026, 11, 0), (10_000, 1, 1)] {
            assert!(!is_valid_civil_date(y, m, d), "{y}-{m:02}-{d:02}");
        }
    }
}
