//! Settings > Appearance > Customize, the Colors rows of the theme editor's card: which mode is
//! edited, then two steps: "Overall look", the two colours the whole theme comes from, in larger
//! swatches, and "Fine-tune", the colours that change one thing each. A colour is its swatch and its
//! name; the exact value is in the picker the swatch opens (`color_picker`), so the page stays calm.
//!
//! Invariants:
//! - The Light and Dark switch shows the whole window in that mode while Customize is open
//!   (`LauncherUi::customize_mode`). The Mode setting is not touched, and is back on leaving.
//! - A colour that follows the overall look until it is picked (`Standing::Picked`) shows a mark on
//!   its swatch once it is, and its picker lets the pick go.
//! - Base has a padlock and no picker once every part has a pick (`Standing::Locked`), and says why
//!   under the pointer and with the keyboard on it. It opens again when a pick is let go.
//! - A pick changes the mode shown and no other ([`Swatch::set`], `ThemeLayout::with_update_fill`).
//! - The Update colour is here with the others, though it is kept in the theme's layout and not in
//!   its file (`update_look`): where a colour is stored is not the person's concern. The row that
//!   makes the Update buttons solid is `settings_theme_update`.

use craft_theme::edit::Seed;
use craft_theme::{Mode, Rgba, ThemeDef, Variants};
use egui::{Color32, RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::color_columns::columns;
use crate::settings_dialog::{ROW_PAD, scaled, setting_row, stacked_row};
use crate::theme::{ThemeChoice, Tokens};
use crate::theme_draft::{Part, Swatch};
use crate::theme_layout::ThemeLayout;
use crate::widgets::{self, Cell};

/// The side of a colour's swatch: under Fine-tune, and larger for the colours of the overall look.
const WELL: f32 = 28.0;
const WELL_LARGE: f32 = 44.0;
/// The side of the mark on a picked colour's swatch, and its distance from the swatch's edges.
const MARK: f32 = 9.0;
const MARK_INSET: f32 = 3.0;
/// The side of the plate under the padlock.
const LOCK_PLATE: f32 = 22.0;
/// The room between a swatch and its name, and the least height of the two: the whole of it is the
/// button.
const NAME_GAP: f32 = 8.0;
const CELL_H: f32 = 32.0;
/// The width of a colour in a narrow page, and the room between one and the next.
const CELL_W: f32 = 108.0;
const CELL_GAP: f32 = 8.0;
/// The column of the groups' names, and the room for colours under which the name goes above them.
const GROUP_W: f32 = 110.0;
const ROOM_MIN: f32 = 2.0 * CELL_W + CELL_GAP;
/// What the picker's popup keeps of the window's height above and below its body: its own margin
/// and border, and a gap to the window's edge.
const PICKER_EDGE: f32 = 24.0;

/// One colour of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GridColor {
    /// In the theme's file.
    Theme(Swatch),
    /// The fill of the solid Update buttons, in the theme's layout.
    Update,
}

impl GridColor {
    /// What this colour does in the mode of `t`.
    fn standing(self, shown: &ThemeDef, layout: ThemeLayout, t: &Tokens) -> Standing {
        let of_pick = |picked| if picked { Standing::Picked } else { Standing::Follows };
        match self {
            Self::Theme(Swatch::Seed(Seed::Neutral)) if crate::theme_draft::base_is_covered(shown, mode_of(t)) => Standing::Locked,
            Self::Theme(Swatch::Seed(_)) => Standing::Seed,
            Self::Theme(Swatch::Part(part)) => of_pick(crate::theme_draft::is_picked(shown, mode_of(t), part)),
            Self::Update => of_pick(layout.update_fill_is_picked(t.dark)),
        }
    }
}

/// What a colour does in the theme as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    /// It has its own colour always, and nothing to follow.
    Seed,
    /// Base, while every part it gives a colour to has a pick: it shows nowhere, so it is locked.
    Locked,
    /// Nobody picked it: it follows the overall look.
    Follows,
    Picked,
}

impl Standing {
    /// Whether there is a pick to let go. `None` for a colour that has nothing to follow.
    fn picked(self) -> Option<bool> {
        match self {
            Self::Seed | Self::Locked => None,
            Self::Follows => Some(false),
            Self::Picked => Some(true),
        }
    }
}

/// What a colour's picker was used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Pick(Rgba),
    /// The pick is let go, and the colour follows the overall look.
    Release,
}

/// The colours the whole theme comes from.
const OVERALL: [Seed; 2] = [Seed::Accent, Seed::Neutral];

/// The groups of Fine-tune in their order: what one part of the window has for itself, and what
/// marks a message.
fn fine_groups() -> [(&'static str, Vec<GridColor>); 2] {
    let parts = Part::ALL.into_iter().map(|part| GridColor::Theme(Swatch::Part(part))).chain([GridColor::Update]).collect();
    let messages = [Seed::Good, Seed::Warn, Seed::Bad, Seed::Info].map(|seed| GridColor::Theme(Swatch::Seed(seed)));
    [(tl!("Parts"), parts), (tl!("Messages"), messages.to_vec())]
}

fn color32(color: Rgba) -> Color32 {
    let [r, g, b, a] = color.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn mode_of(t: &Tokens) -> Mode {
    if t.dark { Mode::Dark } else { Mode::Light }
}

/// A colour's swatch, `well` a side, and its name, `width` wide in all: one button that opens the
/// colour picker. `standing` is [`GridColor::standing`].
/// Returns what changed this frame.
///
/// shortcut: the launcher's own picker (`color_picker`, `color_dropper`), not craft-color-ui's
/// `ColorPopover`, which needs the craft-ui runtime that the launcher installs only for Fonts (and
/// `tests/ui.rs` not at all). Move to `ColorPopover` once the launcher installs that runtime for
/// every page.
fn colour_well(ui: &mut Ui, name: &str, current: Rgba, standing: Standing, width: f32, well: f32, t: &Tokens) -> Option<Change> {
    let (cell, _) = ui.allocate_exact_size(vec2(width, scaled(ui, CELL_H).max(well)), egui::Sense::hover());
    let rect = egui::Rect::from_min_size(egui::pos2(cell.left(), cell.center().y - well / 2.0), vec2(well, well));
    let response = ui.interact(cell, egui::Id::unique("theme-editor-seed").with(name), egui::Sense::click());
    let mut spoken = format!("{name} {}", current.to_hex());
    match standing {
        Standing::Picked => spoken = crate::i18n::fmt(tl!("{color}, picked"), &[("color", &spoken)]),
        Standing::Locked => spoken = crate::i18n::fmt(tl!("{color}, locked"), &[("color", &spoken)]),
        Standing::Seed | Standing::Follows => {}
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ColorWell, standing != Standing::Locked, &spoken));
    let edge = if response.hovered() { t.line_strong } else { t.line };
    ui.painter().rect(rect, 0.0, color32(current), egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    if standing == Standing::Locked {
        // On a plate of the card's colour, so it stands out from any swatch.
        let plate = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(LOCK_PLATE));
        ui.painter().rect_filled(plate, 0.0, t.surface);
        widgets::paint_glyph(ui.painter(), plate, widgets::Glyph::Lock, crate::theme_map::readable_ink(t));
    }
    if standing == Standing::Picked {
        // The text colour in a rim of the card's: one of the two stands out from any swatch.
        let corner = egui::pos2(rect.right() - MARK_INSET - MARK, rect.top() + MARK_INSET);
        let mark = egui::Rect::from_min_size(corner, vec2(MARK, MARK));
        let rim = egui::Stroke::new(1.5, t.surface);
        ui.painter().rect(mark, 0.0, crate::theme_map::readable_ink(t), rim, egui::StrokeKind::Inside);
    }
    let text_left = rect.right() + NAME_GAP;
    let galley = name_galley(ui, name, egui::TextWrapMode::Truncate, cell.right() - text_left, t);
    ui.painter().galley(egui::pos2(text_left, cell.center().y - galley.size().y / 2.0), galley, t.ink);
    widgets::paint_focus(ui, &response, t);
    if standing == Standing::Locked {
        let why = tl!("Every part has its own color, so Base changes nothing. Let one follow the overall look to unlock it.");
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(why));
        if response.has_focus() {
            response.show_tooltip_text(why);
        } else {
            response.on_hover_text(why);
        }
        return None;
    }
    let popup = egui::Popup::default_response_id(&response);
    let mut edit = crate::color_picker::Edit::default();
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .accessible_name(name)
        .frame(egui::Frame::new().fill(t.popover).stroke(t.hairline()).inner_margin(12))
        .show(|ui| {
            // A short window, or a high zoom, has less height than the picker. Its body scrolls
            // then, so the hue bar and the fields under the square stay reachable.
            let room = ui.ctx().content_rect().height() - 2.0 * PICKER_EDGE;
            egui::ScrollArea::vertical().max_height(room).show(ui, |ui| {
                edit = crate::color_picker::color_picker(ui, response.id, current, standing.picked(), t);
            });
        });
    if edit.eyedropper {
        // The popup closes so the colours under it can be picked too.
        egui::Popup::close_id(ui.ctx(), popup);
        crate::color_dropper::start(ui.ctx(), response.id);
    }
    // After the popup: the click that picks is over by the time the popup is back, so it does not
    // count as a click outside it.
    if let Some(end) = crate::color_dropper::show(ui.ctx(), response.id, rect.center(), t) {
        egui::Popup::open_id(ui.ctx(), popup);
        response.request_focus();
        if let crate::color_dropper::End::Picked(color) = end {
            edit.color = Some(color);
        }
    }
    if edit.release {
        // Its button is off now, so the keyboard goes back to the swatch.
        egui::Popup::close_id(ui.ctx(), popup);
        response.request_focus();
        return Some(Change::Release);
    }
    edit.color.filter(|color| *color != current).map(Change::Pick)
}

fn name_galley(ui: &Ui, name: &str, wrap: egui::TextWrapMode, room: f32, t: &Tokens) -> std::sync::Arc<egui::Galley> {
    let text = RichText::new(name).size(scaled(ui, 13.0)).color(t.ink);
    egui::WidgetText::from(text).into_galley(ui, Some(wrap), room, egui::FontSelection::Default)
}

/// The width a colour under Fine-tune needs for its swatch and its whole name.
fn natural_width(ui: &Ui, name: &str, t: &Tokens) -> f32 {
    (WELL + NAME_GAP + name_galley(ui, name, egui::TextWrapMode::Extend, f32::INFINITY, t).size().x).ceil()
}

/// The colour the launcher draws `part` in, for text on a card.
fn drawn(part: Part, t: &Tokens) -> Color32 {
    match part {
        Part::Background => t.bg,
        Part::Header => t.top_bar,
        Part::Buttons => t.control,
        Part::Fields => t.sunken,
        Part::Selected => t.segment_selected,
        Part::Menus => t.popover,
        Part::Cards => t.surface,
        Part::Borders => t.line,
        Part::Text => t.ink_on(t.surface),
        Part::Muted => t.muted_on(t.surface),
    }
}

/// Whether nobody could tell `a` from `b`: white text is drawn a step off white (`theme_map::TEXT_WHITE`).
fn same_to_the_eye(a: Color32, b: Color32) -> bool {
    a.to_array().into_iter().zip(b.to_array()).all(|(a, b)| a.abs_diff(b) <= 5)
}

/// What to say of the colours picked in the mode of `t` that are not drawn as picked, or `None`
/// where all are: text is moved until it reads (`theme_map`), and high contrast moves more.
fn moved_text(shown: &ThemeDef, t: &Tokens) -> Option<String> {
    let mode = mode_of(t);
    let (mut lighter, mut darker) = (Vec::new(), Vec::new());
    for part in Part::ALL.into_iter().filter(|&part| crate::theme_draft::is_picked(shown, mode, part)) {
        let Some(pick) = Swatch::Part(part).color(shown, mode).filter(|&pick| !same_to_the_eye(color32(pick), drawn(part, t))) else { continue };
        let from_black = |color: Rgba| craft_theme::contrast_ratio(color, Rgba::from(Color32::BLACK));
        let moved = if from_black(drawn(part, t).into()) >= from_black(pick) { &mut lighter } else { &mut darker };
        moved.push(part.label());
    }
    let lines = [(tl!("Lightened so text stays readable: {colors}."), lighter), (tl!("Darkened so text stays readable: {colors}."), darker)];
    let said = lines.into_iter().filter(|(_, colors)| !colors.is_empty());
    let said = said.map(|(text, colors)| crate::i18n::fmt(text, &[("colors", &colors.join(", "))])).collect::<Vec<_>>();
    (!said.is_empty()).then(|| said.join(" "))
}

/// A line about the colours, which a screen reader says when it comes up. It reads whatever the
/// text colours picked.
fn note(ui: &mut Ui, text: String) {
    let ink = crate::theme_map::readable_ink(&Tokens::get(ui.ctx()));
    let line = ui.add(crate::controls::Caption::new(RichText::new(text).size(scaled(ui, 12.0)).color(ink)).wrap());
    ui.ctx().accesskit_node_builder(line.id, |node| node.set_live(egui::accesskit::Live::Polite));
}

/// A group of Fine-tune: its name, and its colours beside it, or under it where the room is short.
/// `beside` is [`names_beside`] and `widths` the columns' ([`columns`]). `well` draws one colour at a
/// width and a swatch side.
fn fine_group(
    ui: &mut Ui,
    group: &str,
    colors: &[GridColor],
    beside: bool,
    widths: &[f32],
    t: &Tokens,
    well: &mut impl FnMut(&mut Ui, GridColor, f32, f32),
) {
    let mut swatches = |ui: &mut Ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(CELL_GAP, 4.0);
            // egui does not wrap a layout inside a wrapping line, so the colours are dealt into
            // lines here.
            for line in colors.chunks(widths.len().max(1)) {
                ui.horizontal(|ui| line.iter().zip(widths).for_each(|(&color, &width)| well(ui, color, width, WELL)));
            }
        });
    };
    let name = crate::controls::Caption::new(RichText::new(group).size(scaled(ui, 13.0)).color(t.muted)).truncate();
    if !beside {
        ui.add(name);
        swatches(ui);
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(vec2(GROUP_W, scaled(ui, CELL_H)), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(GROUP_W);
            ui.add(name);
        });
        swatches(ui);
    });
}

/// Whether a group's name stands beside its colours in `room`, and not above them.
fn names_beside(room: f32) -> bool {
    room - GROUP_W >= ROOM_MIN
}

impl LauncherUi {
    /// The Colors rows: the mode switch, the overall look, and the colours to fine-tune.
    pub(crate) fn theme_colors(&mut self, ui: &mut Ui, shown: &ThemeDef, t: &Tokens) {
        self.color_mode_row(ui, shown);
        let layout = self.theme_layout_shown();
        let update_fill = Rgba::from(layout.update_look_in(t.dark).fill_when_solid(t));
        let label = |color: GridColor| match color {
            GridColor::Theme(swatch) => swatch.label(),
            GridColor::Update => tl!("Update"),
        };
        let mut changed = None;
        let mut well = |ui: &mut Ui, color: GridColor, width: f32, side: f32| {
            let current = match color {
                GridColor::Theme(swatch) => swatch.color(shown, mode_of(t)),
                GridColor::Update => Some(update_fill),
            };
            let Some(current) = current else { return };
            if let Some(change) = colour_well(ui, label(color), current, color.standing(shown, layout, t), width, side, t) {
                changed = Some((color, change));
            }
        };
        setting_row(ui, tl!("Overall look"), tl!("Two colors shape the whole theme."), |ui, _| {
            // The two stand under the Light and Dark cells of the row above, at their width.
            let width = crate::settings_dialog::choice(ui, 2).x;
            // A row's control is laid out from the right, which would put Base first.
            let left_to_right = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(vec2(2.0 * width, WELL_LARGE), left_to_right, |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for seed in OVERALL {
                    well(ui, GridColor::Theme(Swatch::Seed(seed)), width, WELL_LARGE);
                }
            });
        });
        let help = tl!("Marked colors are your picks. They stay when the overall look changes.");
        stacked_row(ui, tl!("Fine-tune"), help, ROW_PAD, |ui, _| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = vec2(CELL_GAP, 4.0);
                let groups = fine_groups();
                let beside = names_beside(ui.available_width());
                let room = ui.available_width() - if beside { GROUP_W } else { 0.0 };
                let needs = groups.each_ref().map(|(_, colors)| colors.iter().map(|&color| natural_width(ui, label(color), t)).collect::<Vec<_>>());
                let widths = columns(room, CELL_GAP, &needs);
                for (index, (group, colors)) in groups.into_iter().enumerate() {
                    if index > 0 {
                        ui.add_space(8.0);
                    }
                    fine_group(ui, group, &colors, beside, &widths, t, &mut well);
                }
                if let Some(text) = moved_text(shown, t) {
                    ui.add_space(4.0);
                    note(ui, text);
                }
            });
        });
        match changed {
            Some((GridColor::Theme(swatch), Change::Pick(color))) => {
                let exact = crate::theme_draft::is_exact(shown);
                self.edit_theme(ui, shown, |theme| swatch.set(theme, mode_of(t), color, exact));
            }
            // A colour picked for buttons that are outlined is a wish for solid ones.
            Some((GridColor::Update, Change::Pick(Rgba([r, g, b, _])))) => {
                self.draft_theme_layout(layout.with_update_fill(t.dark, [r, g, b]));
            }
            Some((GridColor::Theme(Swatch::Part(part)), Change::Release)) => {
                self.edit_theme(ui, shown, |theme| crate::theme_draft::release_part_in(theme, mode_of(t), part));
            }
            Some((GridColor::Update, Change::Release)) => self.draft_theme_layout(layout.without_update_fill(t.dark)),
            // A seed has nothing to follow, and its picker no button for it.
            Some((GridColor::Theme(Swatch::Seed(_)), Change::Release)) | None => {}
        }
    }

    /// Which mode is shown and edited. A theme with one mode says so: it looks the same in both, so
    /// a switch would change nothing.
    fn color_mode_row(&mut self, ui: &mut Ui, shown: &ThemeDef) {
        let [light, dark] = &self.suite.look().themes;
        // The suite can pair a light theme with a dark one, each with its own mode.
        let paired = light.as_ref().map(|theme| &theme.id) != dark.as_ref().map(|theme| &theme.id);
        if shown.variants != Variants::Both && !paired {
            let only = if shown.variants.mode_for(Mode::Dark) == Mode::Dark {
                tl!("This theme has only a dark mode.")
            } else {
                tl!("This theme has only a light mode.")
            };
            setting_row(ui, tl!("Colors"), only, |_, _| {});
            return;
        }
        let now = ui.ctx().theme() == egui::Theme::Dark;
        let mut dark = now;
        let cells = [(false, tl!("Light")), (true, tl!("Dark"))].map(|(value, label)| (value, Cell { label, tip: label, count: None }));
        setting_row(ui, tl!("Colors"), tl!("Light and dark have their own colors."), |ui, _| {
            widgets::cells_filled(ui, &mut dark, &cells, &[crate::settings_dialog::choice(ui, 2); 2]);
        });
        if dark != now {
            self.customize_mode = Some(if dark { ThemeChoice::Dark } else { ThemeChoice::Light });
            ui.ctx().request_repaint();
        }
    }

    /// Under Exact colors: the picked text colours that are hard to read somewhere, by mode.
    /// Nothing is drawn while they all read.
    pub(crate) fn hard_to_read_note(&self, ui: &mut Ui, shown: &ThemeDef) {
        let look = self.suite.look();
        // A theme of one variant draws the same in both modes, which is one line.
        let modes = [Some(look.tokens(true)), Some(look.tokens(false)).filter(|light| light.dark != look.tokens(true).dark)];
        for t in modes.into_iter().flatten() {
            let kept = crate::theme_draft::kept_text(shown, mode_of(&t));
            let hard = [(kept.text, Part::Text, t.ink), (kept.muted, Part::Muted, t.muted)]
                .into_iter()
                .filter(|&(kept, _, color)| kept && !crate::theme_map::reads_everywhere(color, &t))
                .map(|(_, part, _)| part.label())
                .collect::<Vec<_>>();
            if hard.is_empty() {
                continue;
            }
            let text = if t.dark {
                tl!("Hard to read in dark mode, kept as picked: {colors}.")
            } else {
                tl!("Hard to read in light mode, kept as picked: {colors}.")
            };
            note(ui, crate::i18n::fmt(text, &[("colors", &hard.join(", "))]));
            ui.add_space(6.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme_draft::SWATCHES;

    /// Every colour of the theme has a place, and only one.
    #[test]
    fn every_colour_is_in_one_step() {
        let overall = OVERALL.map(|seed| GridColor::Theme(Swatch::Seed(seed)));
        let shown = overall.into_iter().chain(fine_groups().into_iter().flat_map(|(_, colors)| colors)).collect::<Vec<_>>();
        for swatch in SWATCHES {
            assert_eq!(shown.iter().filter(|&&color| color == GridColor::Theme(swatch)).count(), 1, "{}", swatch.label());
        }
        assert!(shown.contains(&GridColor::Update));
    }

    /// In a window shorter than the picker (1360 by 500 at 170 % zoom), the fields under the
    /// picker's square can be brought inside the window: the picker's body scrolls.
    #[test]
    fn the_whole_colour_picker_is_reachable_in_a_short_window() {
        use egui_kittest::kittest::Queryable as _;
        let screen = vec2(800.0, 294.0);
        let current = Rgba::from_hex("#336699").expect("a colour");
        let mut harness = egui_kittest::Harness::builder().with_size(screen).build_ui(|ui| {
            let t = Tokens::get(ui.ctx());
            // The well sits half way down, as in the editor: the picker fits neither over nor under it.
            ui.add_space(screen.y / 2.0);
            colour_well(ui, SWATCHES[0].label(), current, Standing::Picked, CELL_W, WELL, &t);
        });
        // The picker's button is in the launcher's own font.
        crate::theme::install_fonts(&harness.ctx, None);
        harness.run();
        harness.get_by_role(egui::accesskit::Role::ColorWell).click();
        harness.run();
        // The picker's popup is the one layer over the page. All of it is inside the window, so
        // its body, which scrolls, can bring the hue bar and the fields into view.
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, screen);
        let popups: Vec<egui::Rect> = harness.ctx.memory(|memory| {
            let layers = memory.areas().visible_layer_ids();
            layers.iter().filter(|layer| layer.order != egui::Order::Background).filter_map(|layer| memory.area_rect(layer.id)).collect()
        });
        assert!(!popups.is_empty(), "the picker is open");
        for popup in popups {
            assert!(window.contains_rect(popup), "the picker {popup:?} is outside the {screen:?} window");
        }
    }

    /// The eyedropper takes the colour drawn under the click, with the picker's popup out of the
    /// way, and the picker comes back. Escape leaves it with no colour picked.
    #[test]
    fn the_eyedropper_picks_a_colour_from_the_window() {
        use egui_kittest::kittest::Queryable as _;
        let sample = Rgba([200, 30, 90, 255]);
        let spot = egui::Rect::from_min_size(egui::pos2(60.0, 80.0), vec2(120.0, 120.0));
        let start = Rgba([51, 102, 153, 255]);
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(800.0, 600.0)).build_ui_state(
            |ui, picked: &mut Rgba| {
                egui_extras::install_image_loaders(ui.ctx());
                let t = Tokens::get(ui.ctx());
                ui.painter().rect_filled(spot, 0.0, color32(sample));
                if let Some(Change::Pick(color)) = colour_well(ui, "Accent", *picked, Standing::Seed, CELL_W, WELL, &t) {
                    *picked = color;
                }
            },
            start,
        );
        harness.run();
        harness.get_by_role(egui::accesskit::Role::ColorWell).click();
        harness.run();
        for (escape, expected) in [(true, start), (false, sample)] {
            harness.get_by_label("Pick a color from the window").click();
            harness.run_steps(4);
            assert!(crate::color_dropper::active(&harness.ctx) && !egui::Popup::is_any_open(&harness.ctx), "the popup is out of the way");
            if escape {
                harness.key_press(egui::Key::Escape);
            } else {
                harness.hover_at(spot.center());
                harness.run_steps(2);
                harness.drag_at(spot.center());
                harness.drop_at(spot.center());
            }
            harness.run_steps(4);
            assert_eq!(*harness.state(), expected);
            assert!(!crate::color_dropper::active(&harness.ctx) && egui::Popup::is_any_open(&harness.ctx), "the picker is back");
        }
    }
}
