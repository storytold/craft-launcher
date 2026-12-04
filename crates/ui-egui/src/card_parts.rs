//! Small pieces of an app card's text: the version in its top strip, the publisher and download
//! total, and the short description and last-updated line in its body.
//!
//! Invariants: nothing is drawn that has no content; dates come from `views::date_text`.

use artcraft_launcher_core::status::AppStatus;
use egui::{Color32, FontId, Ui};

use crate::i18n::fmt;
use crate::model::AppEntry;

/// Keep the localized publisher credit one accessible label, with emphasis on the name, followed
/// by the app's lifetime download total once the backend has sent one (nothing until then).
pub(crate) fn byline(publisher: &str, downloads: Option<u64>, t: &crate::theme::Tokens) -> egui::text::LayoutJob {
    let (before, after) = tl!("By {name}").split_once("{name}").unwrap_or(("", ""));
    let regular = egui::TextFormat::simple(FontId::proportional(12.0), t.muted);
    let mut job = egui::text::LayoutJob::default();
    job.append(before, 0.0, regular.clone());
    job.append(publisher, 0.0, egui::TextFormat::simple(FontId::new(12.0, crate::theme::semibold()), t.ink));
    job.append(after, 0.0, regular.clone());
    if let Some(total) = downloads {
        job.append(&format!(" · {}", downloads_text(total)), 0.0, regular);
    }
    job
}

/// "48.2k downloads": a lifetime download total, short, in the plural form `total` takes.
pub(crate) fn downloads_text(total: u64) -> String {
    fmt(&crate::i18n::tn(total, "{count} download", "{count} downloads"), &[("count", &compact_count(total))])
}

/// 999, 1.2k, 48k, 1.3M: three significant figures at most, so the total never crowds a card line.
// shortcut: "." and "k"/"M" in every language; use the locale's number format when the i18n layer
// gains one.
fn compact_count(n: u64) -> String {
    let one_place = |x: f64, unit: &str| {
        let text = format!("{x:.1}");
        format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text))
    };
    let x = n as f64;
    match n {
        0..1_000 => n.to_string(),
        1_000..9_950 => one_place(x / 1e3, "k"),
        9_950..999_500 => format!("{:.0}k", x / 1e3),
        999_500..9_950_000 => one_place(x / 1e6, "M"),
        _ => format!("{:.0}M", x / 1e6),
    }
}

/// The version in a card's top strip, as pieces `(text, highlight)`: only a highlighted piece takes
/// the app's colour. "v0.4.0" for an app; "0.5.0 → 0.6.0" when an update is waiting, with only the
/// new version highlighted; "v0.4.0 · latest 0.6.0" for a version kept on purpose (`behind`, the
/// newer release), the note left plain so it informs without asking for anything. Empty when
/// nothing is known yet.
pub(crate) fn strip_version(e: &AppEntry, status: &AppStatus, behind: Option<&str>) -> Vec<(String, bool)> {
    if e.installed_without_stable_release() {
        return vec![(tl!("No stable release").to_string(), false)];
    }
    let installed = e.installed.as_ref().and_then(|i| i.version.as_ref().map(ToString::to_string));
    let latest = e.latest_label();
    match (status, installed.as_deref(), latest.as_deref()) {
        (AppStatus::UpdateAvailable, Some(i), Some(l)) => vec![(format!("{i} → "), false), (l.to_string(), true)],
        (_, Some(i), _) => {
            let mut parts = vec![(format!("v{i}"), true)];
            if let Some(newer) = behind {
                parts.push((format!(" · {}", fmt(tl!("latest {version}"), &[("version", newer)])), false));
            }
            parts
        }
        (_, None, Some(l)) => vec![(format!("v{l}"), true)],
        _ => Vec::new(),
    }
}

/// "Last updated: Oct 7, 2026": the day of the app's latest release on this computer's calendar,
/// written like every other date in the launcher.
pub(crate) fn last_updated(e: &AppEntry) -> Option<String> {
    let at = e.release().and_then(|r| r.published_at)?;
    Some(fmt(tl!("Last updated: {date}"), &[("date", &crate::views::date_text(at))]))
}

/// `text` in at most `rows` lines, ending in "…" when it is cut.
pub(crate) fn blurb(ui: &mut Ui, text: &str, color: Color32, rows: usize) {
    let mut job = egui::text::LayoutJob::simple(text.to_string(), FontId::proportional(13.0), color, ui.available_width());
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = false;
    job.wrap.overflow_character = Some('…');
    // Not selectable, so a click on the text still opens the app's page.
    ui.add(egui::Label::new(job).selectable(false));
}

#[cfg(test)]
mod count_tests {
    use super::compact_count;

    #[test]
    fn totals_stay_short_and_never_round_up_into_the_next_unit_badly() {
        let shown: Vec<_> = [7, 999, 1_000, 1_249, 9_949, 9_950, 48_213, 999_499, 999_500, 1_250_000, 12_400_000].map(compact_count).into();
        assert_eq!(shown, ["7", "999", "1k", "1.2k", "9.9k", "10k", "48k", "999k", "1M", "1.2M", "12M"]);
    }
}

#[cfg(test)]
mod tests {
    use artcraft_launcher_core::protocol::LatestRelease;
    use artcraft_launcher_core::{CraftApp, InstallSource, Installed, Release, version};

    use super::*;

    fn entry(installed: &str, latest: &str) -> AppEntry {
        let mut e = AppEntry::new(CraftApp::by_id("photocraft").unwrap());
        e.installed = Some(Installed {
            version: version::parse(installed),
            source: InstallSource::Msi,
            location: String::new(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        });
        e.latest = Some(LatestRelease::Found(Release { tag: format!("v{latest}"), version: version::parse(latest), ..Default::default() }));
        e
    }

    #[test]
    fn an_update_colours_only_the_new_version() {
        let parts = strip_version(&entry("0.5.0", "0.6.0"), &AppStatus::UpdateAvailable, None);
        assert_eq!(parts, [("0.5.0 → ".to_string(), false), ("0.6.0".to_string(), true)]);
    }

    #[test]
    fn a_kept_version_notes_the_newer_release_without_colour() {
        let parts = strip_version(&entry("0.16.0", "0.16.0"), &AppStatus::UpToDate, Some("0.17.0"));
        assert_eq!(parts, [("v0.16.0".to_string(), true), (" · latest 0.17.0".to_string(), false)]);
        // Nothing newer: just the version.
        assert_eq!(strip_version(&entry("0.17.0", "0.17.0"), &AppStatus::UpToDate, None), [("v0.17.0".to_string(), true)]);
    }
}
