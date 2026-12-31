//! What every catalogue card shares (Apps, Nightly, Fonts, Extensions): the surface with its
//! hover and focus edge ([`surface`], [`framed`], [`hover`]), the row gap and the geometry, plus
//! the small pieces of an app card's text: the version in its top strip, the publisher, the
//! download total, and the short description and last-updated line in its body.
//!
//! Invariants: a card is drawn on [`surface`] or in [`framed`], never on a page's own rectangle;
//! nothing is drawn that has no content; dates come from `views::date_text`; colours come only
//! from the theme tokens.

use artcraft_launcher_core::status::AppStatus;
use egui::{Color32, FontId, Ui};

use crate::i18n::fmt;
use crate::model::AppEntry;

/// Keep the localized publisher credit one accessible label, with emphasis on the name.
pub(crate) fn byline(publisher: &str, t: &crate::theme::Tokens) -> egui::text::LayoutJob {
    let (before, after) = tl!("By {name}").split_once("{name}").unwrap_or(("", ""));
    let regular = egui::TextFormat::simple(FontId::proportional(12.0), t.muted);
    let mut job = egui::text::LayoutJob::default();
    job.append(before, 0.0, regular.clone());
    job.append(publisher, 0.0, egui::TextFormat::simple(FontId::new(12.0, crate::theme::semibold()), t.ink));
    job.append(after, 0.0, regular);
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

/// "Current Version · 0.4.0" on an installed card, "Available Version · 0.6.0" on one not yet
/// installed: the same line at the same place, so a card reads the same either way (Jeremy,
/// 05/12). One piece of text, so the dot has the same space on each side: as two labels the dot
/// sat against the label, with the gap between widgets on its other side. `room` is the width
/// it may take beside the publisher line; a longer version (a nightly string) elides inside it
/// instead of drawing over that line (#2227).
pub(crate) fn version_note(ui: &mut Ui, label: &str, version: &str, ink: Color32, muted: Color32, room: f32) -> egui::Response {
    let prefix = format!("{label} · ");
    let text = format!("{prefix}{version}");
    let job = two_tone(&text, prefix.len()..prefix.len() + version.len(), ink, muted, FontId::proportional(12.0));
    elided_label(ui, job, &text, None, room)
}

/// A one-line label eliding inside `room`. When the text elides, the full text shows on hover
/// and the label is a Tab stop that shows it on focus, as the Nightly page's build line does;
/// `tip` is shown with it, and on its own when nothing elides. Screen readers get the full text
/// either way, from the label itself. The job is laid out here and handed to the label as a
/// galley, because a label given the job would replace its truncation width with the width
/// available to it, which is wider than `room` where a lock sits beside the text.
pub(crate) fn elided_label(ui: &mut Ui, mut job: egui::text::LayoutJob, text: &str, tip: Option<String>, room: f32) -> egui::Response {
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.min(ui.available_width()).max(0.0));
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    let sense = if elided { egui::Sense::focusable_noninteractive() } else { egui::Sense::hover() };
    let resp = ui.add(egui::Label::new(galley).sense(sense));
    let hover = match (elided, tip) {
        (true, Some(tip)) => Some(format!("{text}\n{tip}")),
        (true, None) => Some(text.to_string()),
        (false, tip) => tip,
    };
    match hover {
        Some(hover) => {
            if resp.has_focus() {
                crate::widgets::paint_focus_ring(ui, resp.rect, &crate::theme::Tokens::get(ui.ctx()));
                resp.show_tooltip_text(&hover);
            }
            resp.on_hover_text(hover)
        }
        None => resp,
    }
}

/// `text` in the small muted type of a card's meta line, with `highlight` (a byte range of it) in
/// `ink`. A range that is not on character boundaries highlights nothing.
pub(crate) fn two_tone(text: &str, highlight: std::ops::Range<usize>, ink: Color32, muted: Color32, font: FontId) -> egui::text::LayoutJob {
    let format = |color| egui::TextFormat::simple(font.clone(), color);
    let mut job = egui::text::LayoutJob::default();
    match (text.get(..highlight.start), text.get(highlight.clone()), text.get(highlight.end..)) {
        (Some(before), Some(marked), Some(after)) => {
            job.append(before, 0.0, format(muted));
            job.append(marked, 0.0, format(ink));
            job.append(after, 0.0, format(muted));
        }
        _ => job.append(text, 0.0, format(muted)),
    }
    job
}

/// `text` in at most `rows` lines, ending in "…" when it is cut.
pub(crate) fn blurb(ui: &mut Ui, text: &str, color: Color32, rows: usize) {
    let mut job = egui::text::LayoutJob::simple(text.to_string(), FontId::new(13.0, crate::card_type::body(ui)), color, ui.available_width());
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = false;
    job.wrap.overflow_character = Some('…');
    // Not selectable, so a click on the text still opens the app's page.
    ui.add(egui::Label::new(job).selectable(false));
}

/// An app card's description in `rows` lines ([`CardGeometry::blurb_rows`]): the tagline as a
/// subheading, then, on a card with room for more, the first paragraph about the app from its
/// details page. Two texts and no more: the details page's headline stays on that page, because
/// three stacked texts read as a jumble (Jeremy, 18/12/2026). An app without a details page gives
/// its tagline all the lines.
pub(crate) fn description(ui: &mut Ui, app: &artcraft_launcher_core::CraftApp, color: Color32, rows: usize) {
    let lang = crate::i18n::current();
    let tagline = crate::i18n::tr_ctx(lang, app.id, app.tagline);
    let Some(details) = artcraft_launcher_core::details::AppDetails::by_id(app.id).filter(|_| rows > 1) else {
        blurb(ui, tagline, color, rows);
        return;
    };
    blurb(ui, tagline, color, 1);
    if let Some(about) = details.paragraphs().next() {
        blurb(ui, crate::i18n::tr_ctx(lang, details.id, about), color, rows - 1);
    }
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

/// How far the pointer has lit the card at `rect`: 0 away from it, 1 over it. It fades over
/// egui's animation time, which is zero under reduced motion (`motion::apply`). `salt` names the
/// card among its neighbours.
pub(crate) fn hover(ui: &Ui, rect: egui::Rect, salt: impl std::hash::Hash + std::fmt::Debug) -> f32 {
    ui.ctx().animate_bool_with_time(ui.scope_id().with(salt), ui.rect_contains_pointer(rect), ui.style().animation_time)
}

/// A card's edge: the hairline, lit towards the hover border by `hover` (see [`hover`]), or the
/// 2 px accent line while the card has keyboard focus.
fn edge(t: &crate::theme::Tokens, hover: f32, focused: bool) -> egui::Stroke {
    if focused { egui::Stroke::new(2.0, t.accent_ink) } else { egui::Stroke::new(1.0, t.hairline().color.lerp_to_gamma(t.card_hover_border, hover)) }
}

/// The surface of a catalogue card at `rect`: the surface fill inside its [`edge`], with the
/// theme's panel corners and bevel.
pub(crate) fn surface(ui: &Ui, rect: egui::Rect, hover: f32, focused: bool) {
    let t = crate::theme::Tokens::get(ui.ctx());
    ui.painter().rect(rect, crate::theme_shape::corner(t.shape.panel, rect), t.surface, edge(&t, hover, focused), egui::StrokeKind::Inside);
    crate::theme_shape::paint_bevel(ui.painter(), rect, t.shape.panel, &t);
}

/// A card as tall as its content, for a page that lays its cards out in columns: the same
/// surface and hover edge as [`surface`], `margin` inside it. `salt` names the card.
pub(crate) fn framed<R>(
    ui: &mut Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    margin: egui::Margin,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let t = crate::theme::Tokens::get(ui.ctx());
    let card = crate::boxes::surface(&t).inner_margin(margin).show(ui, add_contents);
    let rect = card.response.rect;
    ui.painter().rect_stroke(rect, crate::theme_shape::corner(t.shape.panel, rect), edge(&t, hover(ui, rect, salt), false), egui::StrokeKind::Inside);
    crate::theme_shape::paint_bevel(ui.painter(), rect, t.shape.panel, &t);
    card
}

/// The gap between two rows of cards.
pub(crate) const CARD_ROW_GAP: f32 = 16.0;

/// The height of a card's action row: its buttons, and the text beside them. A little taller
/// than a control, at either density.
pub(crate) fn card_action_h(ui: &Ui) -> f32 {
    crate::density::control_h(ui) + 2.0
}

/// The height of every card in a grid, the same on the Apps and Nightly pages and for every
/// row. It does not depend on what is installed: rows of different heights made the grid look
/// uneven, most of all in a custom order, where an app that isn't installed can sit in any row
/// (Jeremy, 05/12). So every card shows the same lines of description and lays out the same.
/// The Card height setting gives every card one shape for its width `card_w` (`card_style`).
///
/// The setting shapes cards that sit side by side. In a grid of one column (`columns`) a card
/// is as wide as the window, so a square would be as tall as the window is wide and put the
/// buttons of even the first card below the fold: there a card keeps its own height.
pub(crate) fn card_row_height(ui: &Ui, icon_size: crate::settings::IconSize, card_w: f32, columns: usize) -> f32 {
    // A Classic card has a strip along its top and a line more under its texts, so it starts
    // taller. A Nightly card has the same parts (`nightly_classic`), so the same height.
    let style = crate::card_style::CardStyle::get(ui.ctx());
    let own = if style.look == crate::card_style::CardLook::Classic { classic_own_height(ui, icon_size) } else { card_own_height(ui, icon_size) };
    if columns <= 1 { own } else { style.height(own, card_w) }
}

/// The strip along the top of a Classic card (`card_classic`, `nightly_classic`).
pub(crate) const CLASSIC_STRIP_H: f32 = 40.0;

/// A Classic card's side and bottom padding, the gap from the strip to the icon, and the gap from
/// the icon to the texts under it.
pub(crate) const CLASSIC_PAD: f32 = 20.0;
pub(crate) const CLASSIC_ICON_TOP: f32 = 18.0;
pub(crate) const CLASSIC_TEXTS_TOP: f32 = 14.0;
/// The gap between two lines of a Classic card's texts, and the room kept clear above its buttons.
pub(crate) const CLASSIC_TEXT_GAP: f32 = 6.0;
pub(crate) const CLASSIC_TEXTS_CLEAR: f32 = 8.0;

/// The height every card had in v0.20.9, with the icon it had then. A Classic card is this tall
/// for a larger icon by the icon's growth, and taller only where its texts need it (Text size).
const CLASSIC_H: f32 = 314.0;
const CLASSIC_ICON: f32 = 56.0;

/// A Classic card's icon for the one the Icon size setting gives: never smaller than v0.20.9's.
pub(crate) fn classic_icon(icon_size: f32) -> f32 {
    icon_size.max(CLASSIC_ICON)
}

/// The gap between the name and the tagline under it on a Classic card.
const CLASSIC_LINES_GAP: f32 = 4.0;

/// The heights of the name and of the tagline beside a Classic card's icon.
fn classic_name_lines(ui: &Ui) -> (f32, f32) {
    use crate::{card_type, theme_faces::CLASSIC_BODY};
    let name = FontId::new(card_type::NAME, card_type::name(card_type::NAME).0);
    let tagline = FontId::new(card_type::TAGLINE, CLASSIC_BODY.family());
    ui.fonts_mut(|fonts| (fonts.row_height(&name), fonts.row_height(&tagline)))
}

/// Beside a Classic card's icon (`card_classic`, `nightly_classic`): the name with `badge` over
/// the tagline, the two lines centred on the icon. A Compact card has the name alone there.
/// `part` makes the `Ui` these are drawn in, so each card keeps its own id for it. Returns the
/// rectangle they take, up to `right`, and the height of the tagline's line.
pub(crate) fn classic_identity(
    ui: &mut Ui,
    app: &artcraft_launcher_core::CraftApp,
    icon_rect: egui::Rect,
    right: f32,
    badge: &str,
    in_colour: bool,
    part: impl FnOnce(&mut Ui, egui::Rect) -> Ui,
) -> (egui::Rect, f32) {
    use crate::{card_type, widgets};
    let t = crate::theme::Tokens::get(ui.ctx());
    let tagline_font = FontId::new(card_type::TAGLINE, card_type::body(ui));
    let minimal = crate::card_style::CardStyle::get(ui.ctx()).minimal;
    let (name_h, tagline_h) = classic_name_lines(ui);
    let block = if minimal { name_h } else { name_h + CLASSIC_LINES_GAP + tagline_h };
    let beside = egui::Rect::from_min_max(
        egui::pos2(icon_rect.right() + 14.0, (icon_rect.center().y - block / 2.0).max(icon_rect.top())),
        egui::pos2(right, icon_rect.bottom().max(icon_rect.top() + block)),
    );
    let mut identity = part(ui, beside);
    identity.spacing_mut().item_spacing.y = CLASSIC_LINES_GAP;
    identity.spacing_mut().interact_size.y = 0.0;
    identity.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let badge_w = if minimal { 0.0 } else { widgets::badge_width(ui, badge) + ui.spacing().item_spacing.x };
        // The name takes the width of its text, so the badge sits against it; it is cut short
        // only to leave the badge its room.
        let text = widgets::wordmark_text(ui, app, card_type::NAME, in_colour);
        let wide = ui.painter().layout_job(text.clone()).size().x.ceil();
        let name = egui::vec2(wide.min((ui.available_width() - badge_w).max(0.0)), name_h);
        let row = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(name, row, |ui| ui.add(egui::Label::new(text).selectable(false).truncate()));
        if !minimal {
            widgets::badge(ui, badge, t.accent_ink);
        }
    });
    if !minimal {
        let tagline = crate::i18n::tr_ctx(crate::i18n::current(), app.id, app.tagline);
        identity.add(egui::Label::new(egui::RichText::new(tagline).font(tagline_font).color(t.muted)).selectable(false).truncate());
    }
    (beside, tagline_h)
}

/// A Classic card's own height: v0.20.9's, or what its parts need where that is more (a larger
/// icon or Text size), so the date under the texts is never cut. Its parts are the strip, the
/// icon, a badge, the download size, two lines of the headline, the date and the actions. A
/// Compact card has none of those texts, so it is only as tall as the rest.
fn classic_own_height(ui: &Ui, icon_size: crate::settings::IconSize) -> f32 {
    let icon = classic_icon(crate::catalog_layout::CatalogLayout::new(ui.ctx().content_rect().width(), icon_size).icon);
    let around = CLASSIC_STRIP_H + CLASSIC_ICON_TOP + icon + crate::density::control_h(ui) + CLASSIC_PAD;
    if crate::card_style::CardStyle::get(ui.ctx()).minimal {
        return around + CLASSIC_TEXTS_TOP;
    }
    let texts = crate::widgets::BADGE_H + 4.0 * classic_line_h(ui) + 3.0 * CLASSIC_TEXT_GAP;
    // At a large Text size the name over the tagline is taller than a small icon, and the texts
    // start under whichever ends lower.
    let (name_h, tagline_h) = classic_name_lines(ui);
    let taller = (name_h + CLASSIC_LINES_GAP + tagline_h - icon).max(0.0);
    (around + taller + CLASSIC_TEXTS_TOP + texts + CLASSIC_TEXTS_CLEAR).max(CLASSIC_H + icon - CLASSIC_ICON).ceil()
}

/// The height of a line of a Classic card's texts. The small lines are a little shorter.
pub(crate) fn classic_line_h(ui: &Ui) -> f32 {
    let font = FontId::new(crate::card_type::TEXT, crate::theme_faces::CLASSIC_BODY.family());
    ui.fonts_mut(|fonts| fonts.row_height(&font))
}

/// The space to add between two rows of cards of the Apps and Nightly grids, after the gap egui
/// puts there itself. Negative where the Card gap setting joins the rows.
pub(crate) fn card_row_space(ui: &Ui) -> f32 {
    let gap = crate::card_style::CardStyle::get(ui.ctx()).gap(CARD_ROW_GAP);
    let own = ui.spacing().item_spacing.y;
    if gap < 0.0 { gap - own } else { (gap - own).max(0.0) }
}

/// A card's own height: what it is at a Card height of 100 %. Cards outside the Apps and Nightly
/// grids that take an app card's height use this, so the Card height setting leaves them alone.
pub(crate) fn card_own_height(ui: &Ui, icon_size: crate::settings::IconSize) -> f32 {
    use crate::settings::IconSize;
    let height = match icon_size {
        IconSize::Large => 196.0,
        IconSize::Small => 160.0,
        IconSize::Medium => 168.0,
    };
    height - crate::density::Density::get(ui.ctx()).card_trim
}

/// Where the parts of a catalogue card sit inside its rectangle. The Apps and Nightly pages both
/// lay their cards out from this, so the two stay the same (Jeremy, 05/12: Apps is the standard).
///
/// A card taller than its own height ([`Self::shaped`], Card height in `card_style`) uses the
/// room for text: the description takes more lines, and the publisher's line stays just above the
/// buttons. A card about as tall as it is wide, or taller, is stacked: the icon on top and the
/// text under it at the card's full width.
///
/// The icon and the name keep the size the Icon size setting gives them at every card height
/// (Jeremy, 18/12/2026: the icon must not grow to fill the room).
pub(crate) struct CardGeometry {
    pub rect: egui::Rect,
    /// The card inside its side padding: the action row and the right edge of the text.
    pub content: egui::Rect,
    pub icon: egui::Rect,
    /// The name, description and publisher: beside the icon, or under it on a stacked card.
    pub info: egui::Rect,
    /// How much taller the card is than its own height.
    extra: f32,
}

/// A card this tall for its width, or taller, is stacked.
const STACK_FROM: f32 = 0.9;
/// One line of a card's description, and the gap between two texts (the identity's spacing).
const BLURB_LINE_H: f32 = 18.0;
const TEXT_GAP: f32 = 8.0;
/// The most lines of description a card shows.
const BLURB_ROWS_MAX: usize = 12;

impl CardGeometry {
    /// A card at its own height. `corner_menu`: keep the top right clear for a card's "…" button.
    pub(crate) fn new(rect: egui::Rect, icon_size: f32, corner_menu: bool) -> Self {
        Self::shaped(rect, icon_size, corner_menu, rect.height())
    }

    /// A card whose own height is `own_h`: taller than that, its parts use the room.
    pub(crate) fn shaped(rect: egui::Rect, icon_size: f32, corner_menu: bool, own_h: f32) -> Self {
        use egui::vec2;
        let extra = (rect.height() - own_h).max(0.0);
        let stacked = extra > 0.0 && rect.height() >= STACK_FROM * rect.width();
        let content = rect.shrink2(vec2(20.0, 0.0));
        let icon = egui::Rect::from_min_size(rect.min + vec2(24.0, 24.0), egui::Vec2::splat(icon_size));
        let right = if corner_menu { 52.0 } else { 20.0 };
        let info = if stacked {
            egui::Rect::from_min_max(icon.left_bottom() + vec2(0.0, 16.0), rect.right_bottom() - vec2(20.0, 54.0))
        } else {
            egui::Rect::from_min_max(icon.right_top() + vec2(16.0, 0.0), rect.right_bottom() - vec2(right, 54.0))
        };
        Self { rect, content, icon, info, extra }
    }

    /// Whether the text is under the icon, not beside it.
    pub(crate) fn stacked(&self) -> bool {
        self.info.top() >= self.icon.bottom()
    }

    /// Where the name and the texts under it go, and how they are laid out. A card that shows
    /// only its name (`CardStyle::minimal`) has it beside the icon and centred on it (Jeremy,
    /// 18/12/2026); a stacked card keeps the name under the icon.
    pub(crate) fn identity(&self, minimal: bool) -> (egui::Rect, egui::Layout) {
        if minimal && !self.stacked() {
            let beside = egui::Rect::from_x_y_ranges(self.info.x_range(), self.icon.y_range());
            (beside, egui::Layout::left_to_right(egui::Align::Center))
        } else {
            (self.info, egui::Layout::top_down(egui::Align::Min))
        }
    }

    /// The size of the name on a card with this icon.
    pub(crate) fn name_size(&self) -> f32 {
        if self.icon.width() > 76.0 { 17.0 } else { 16.0 }
    }

    /// Where the publisher's line goes when the text above leaves it there: at its usual place
    /// on a card of its own height, and just above the buttons on a taller one.
    fn meta_top(&self) -> f32 {
        (self.rect.top() + 80.0 + self.extra).min(self.rect.bottom() - 74.0)
    }

    /// How many lines of description fit between the name and the publisher's line: one on a
    /// card of its own height, more on a taller one.
    pub(crate) fn blurb_rows(&self) -> usize {
        let name = self.name_size() + 12.0;
        let room = self.meta_top() - 2.0 - self.info.top() - name;
        // The second text has a gap before it.
        let more = ((room - BLURB_LINE_H - TEXT_GAP) / BLURB_LINE_H).max(0.0) as usize;
        (1 + more).min(BLURB_ROWS_MAX)
    }

    /// The line under a card's description: publisher on the left, version or build on the
    /// right. Every card has it at the same place, installed or not. `identity_bottom` is where
    /// the text above it ended.
    pub(crate) fn meta(&self, identity_bottom: f32) -> egui::Rect {
        let top = self.meta_top().max(identity_bottom + 2.0);
        egui::Rect::from_min_size(egui::pos2(self.info.left(), top), egui::vec2(self.content.right() - self.info.left(), 18.0))
    }

    /// The action row along the card's bottom, `height` tall.
    pub(crate) fn actions(&self, height: f32) -> egui::Rect {
        egui::Rect::from_min_size(self.content.left_bottom() + egui::vec2(0.0, -16.0 - height), egui::vec2(self.content.width(), height))
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;

    fn card(width: f32, height: f32) -> CardGeometry {
        CardGeometry::shaped(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(width, height)), 76.0, true, 168.0)
    }

    #[test]
    fn a_card_of_its_own_height_is_laid_out_as_before() {
        let (plain, shaped) = (CardGeometry::new(card(440.0, 168.0).rect, 76.0, true), card(440.0, 168.0));
        assert_eq!((plain.icon, plain.info, plain.meta(0.0)), (shaped.icon, shaped.info, shaped.meta(0.0)));
        assert_eq!((shaped.icon.width(), shaped.blurb_rows(), shaped.name_size()), (76.0, 1, 16.0));
    }

    #[test]
    fn a_taller_card_uses_its_room_at_every_height() {
        for width in [362.0, 440.0, 670.0] {
            let mut rows = 1;
            for height in (168..=1200).step_by(8).map(|h| h as f32) {
                let g = card(width, height);
                assert!(g.rect.contains_rect(g.icon) && g.rect.contains_rect(g.info), "{width} by {height}");
                // The text has real width, and the lines counted end above the publisher's line.
                assert!(g.info.width() >= 150.0, "{width} by {height}: {}", g.info.width());
                let text = g.name_size() + 12.0 + BLURB_LINE_H + (g.blurb_rows() - 1) as f32 * BLURB_LINE_H + TEXT_GAP;
                assert!(g.blurb_rows() == 1 || g.info.top() + text <= g.meta(0.0).top(), "{width} by {height}");
                // The publisher's line and the buttons never meet.
                assert!(g.meta(0.0).bottom() <= g.actions(36.0).top(), "{width} by {height}");
                // The icon keeps the size it was given, whatever the card's height.
                assert_eq!(g.icon.size(), egui::Vec2::splat(76.0), "{width} by {height}");
                rows = g.blurb_rows().max(rows);
            }
            assert!(rows > 1, "{width}: the text grew ({rows})");
        }
    }

    #[test]
    fn a_card_as_tall_as_wide_puts_its_text_under_the_icon() {
        let square = card(440.0, 440.0);
        assert!(square.info.top() >= square.icon.bottom() && square.info.left() == square.icon.left());
        assert!(square.info.width() > card(440.0, 300.0).info.width(), "the text has the card's width");
        let wide = card(440.0, 300.0);
        assert!(wide.info.left() >= wide.icon.right(), "a wide card keeps the text beside the icon");
    }
}
