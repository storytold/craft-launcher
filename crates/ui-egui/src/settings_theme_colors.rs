//! Settings > Appearance > Customize, the Colors row of the theme editor's card: the theme's colours
//! in a grid, each with its name, the well that opens the picker (`color_picker`) and its hex field.
//!
//! The Update colour is in the grid with the others, though it is kept in the theme's layout and
//! not in its file (`update_look`): where a colour is stored is not the person's concern. The row
//! that makes the Update buttons solid is `settings_theme_update`.

use craft_theme::{Mode, Rgba, ThemeDef};
use egui::{Color32, RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::settings_dialog::{scaled, stacked_row};
use crate::theme::Tokens;
use crate::theme_draft::{Part, SWATCHES, Swatch};
use crate::widgets;

/// One colour's place in the grid: its name, its well and its hex field, wide enough for a whole
/// `#rrggbb` and the field's own margins.
const SEED_NAME_W: f32 = 64.0;
const WELL: f32 = 28.0;
const HEX_W: f32 = 100.0;
/// The room between a colour's parts, and between one colour and the next.
const PART_GAP: f32 = 6.0;
const SEED_GAP: f32 = 18.0;
/// What the picker's popup keeps of the window's height above and below its body: its own margin
/// and border, and a gap to the window's edge.
const PICKER_EDGE: f32 = 24.0;
/// The most colours on one line.
const SEEDS_PER_LINE: usize = 3;

/// How the colours share a line `available` wide: how many go on it, and the width of each one's
/// hex field. The colours on a line take its whole width between them, and the hex field has
/// what the name and the well leave, so no room is left over at the end of the line and the hex
/// value is not cut. A field is never narrower than [`HEX_W`], on a line too narrow for one colour.
fn seed_grid(available: f32) -> (usize, f32) {
    let fixed = SEED_NAME_W + WELL + 2.0 * PART_GAP;
    let one = fixed + HEX_W;
    let per_line = ((available + SEED_GAP) / (one + SEED_GAP)).floor().clamp(1.0, SEEDS_PER_LINE as f32) as usize;
    let cell = (available - (per_line - 1) as f32 * SEED_GAP) / per_line as f32;
    (per_line, (cell - fixed).floor().max(HEX_W))
}

/// One colour of the grid.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GridColor {
    /// In the theme's file.
    Theme(Swatch),
    /// The fill of the solid Update buttons, in the theme's layout.
    Update,
}

/// The grid's colours, in its order. Update comes before the two text colours, which puts those
/// side by side on lines of two and of three.
fn grid_colors() -> impl Iterator<Item = GridColor> {
    SWATCHES.into_iter().flat_map(|swatch| {
        let update = (swatch == Swatch::Part(Part::Text)).then_some(GridColor::Update);
        [update, Some(GridColor::Theme(swatch))].into_iter().flatten()
    })
}

fn color32(color: Rgba) -> Color32 {
    let [r, g, b, a] = color.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// A colour's well and hex field keep one id each, whatever is drawn around them, so the first
/// edit (which adds the Name row) leaves the field's focus and the open picker where they were.
fn seed_id(name: &str, part: &str) -> egui::Id {
    egui::Id::unique("theme-editor-seed").with((name, part))
}

/// `#rrggbb`, with or without its `#`, as an opaque colour.
fn parse_hex(text: &str) -> Option<Rgba> {
    let text = text.trim();
    let digits = text.strip_prefix('#').unwrap_or(text);
    (digits.len() == 6).then(|| Rgba::from_hex(&format!("#{digits}"))).flatten()
}

/// The swatch that opens the colour picker. Returns the colour picked this frame.
///
/// shortcut: the launcher's own picker (`color_picker`, `color_dropper`), not craft-color-ui's
/// `ColorPopover`, which needs the craft-ui runtime that the launcher installs only for Fonts (and
/// `tests/ui.rs` not at all). Move to `ColorPopover` once the launcher installs that runtime for
/// every page.
fn colour_well(ui: &mut Ui, name: &str, current: Rgba, t: &Tokens) -> Option<Rgba> {
    let size = vec2(WELL, WELL);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let response = ui.interact(rect, seed_id(name, "well"), egui::Sense::click());
    let spoken = format!("{name} {}", current.to_hex());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ColorWell, true, &spoken));
    let edge = if response.hovered() { t.line_strong } else { t.line };
    ui.painter().rect(rect, 0.0, color32(current), egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    widgets::paint_focus(ui, &response, t);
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
                edit = crate::color_picker::color_picker(ui, response.id, current, t);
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
    edit.color.filter(|color| *color != current)
}

/// The hex field beside a well: the keyboard's way to a colour. A valid `#rrggbb` applies as it is
/// typed; anything else waits, and leaving the field shows the colour in force again.
/// `width`: the field's own, from [`seed_grid`].
fn hex_field(ui: &mut Ui, name: &str, current: Rgba, label: egui::Id, width: f32) -> Option<Rgba> {
    // The text typed so far, kept between frames while the field has the keyboard.
    let id = seed_id(name, "typed");
    let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| current.to_hex());
    let field = egui::TextEdit::singleline(&mut text).id(seed_id(name, "hex")).char_limit(7).desired_width(width).font(egui::TextStyle::Monospace);
    let response = ui.add(field).labelled_by(label);
    let picked = response.changed().then(|| parse_hex(&text)).flatten();
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
    picked.filter(|color| *color != current)
}

impl LauncherUi {
    /// The Colors row: the theme's colours in their grid.
    pub(crate) fn theme_colors(&mut self, ui: &mut Ui, shown: &ThemeDef, t: &Tokens) {
        let mode = if t.dark { Mode::Dark } else { Mode::Light };
        let mut picked = None;
        let update_fill = Rgba::from(self.theme_layout_shown().update_look.fill_when_solid(t));
        stacked_row(
            ui,
            tl!("Colors"),
            tl!(
                "Accent and Base shape the whole theme. Header, Buttons, Cards, Headings and Body keep your pick when they change. With Exact colors off, text you could not read is adjusted. Success, Warning, Error and Info mark messages."
            ),
            10.0,
            |ui, _| {
                // egui does not wrap a layout inside a wrapping line, so the colours are dealt
                // into lines here: as many as the card's width holds, three at most, sharing
                // the line's width (`seed_grid`).
                let (per_line, hex_w) = seed_grid(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(SEED_GAP, 10.0);
                    for line in grid_colors().collect::<Vec<_>>().chunks(per_line) {
                        ui.horizontal(|ui| {
                            for &color in line {
                                let (label, current) = match color {
                                    GridColor::Theme(swatch) => (swatch.label(), swatch.color(shown, mode)),
                                    GridColor::Update => (tl!("Update"), Some(update_fill)),
                                };
                                let Some(current) = current else { continue };
                                ui.scope(|ui| {
                                    ui.spacing_mut().item_spacing.x = PART_GAP;
                                    let name = ui.add_sized(vec2(SEED_NAME_W, WELL), egui::Label::new(label).truncate()).id;
                                    let well = colour_well(ui, label, current, t);
                                    let typed = hex_field(ui, label, current, name, hex_w);
                                    if let Some(pick) = well.or(typed) {
                                        picked = Some((color, pick));
                                    }
                                });
                            }
                        });
                    }
                });
            },
        );
        match picked {
            Some((GridColor::Theme(swatch), color)) => {
                let exact = crate::theme_draft::is_exact(shown);
                self.edit_theme(ui, shown, |theme| swatch.set(theme, color, exact));
            }
            // A colour picked for buttons that are outlined is a wish for solid ones.
            Some((GridColor::Update, Rgba([r, g, b, _]))) => {
                let update_look = crate::update_look::UpdateLook::Solid(Some([r, g, b]));
                self.draft_theme_layout(crate::theme_layout::ThemeLayout { update_look, ..self.theme_layout_shown() });
            }
            None => {}
        }
    }

    /// Under Exact colors: the picked text colours that are hard to read somewhere, by mode, as
    /// one pick serves both. Nothing is drawn while they all read.
    pub(crate) fn hard_to_read_note(&self, ui: &mut Ui, shown: &ThemeDef) {
        let kept = crate::theme_draft::kept_text(shown);
        let look = self.suite.look();
        // A theme of one variant draws the same in both modes, which is one line.
        let modes = [Some(look.tokens(true)), Some(look.tokens(false)).filter(|light| light.dark != look.tokens(true).dark)];
        for t in modes.into_iter().flatten() {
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
            let text = crate::i18n::fmt(text, &[("colors", &hard.join(", "))]);
            let ink = crate::theme_map::readable_ink(&Tokens::get(ui.ctx()));
            let line = ui.add(egui::Label::new(RichText::new(text).size(scaled(ui, 12.0)).color(ink)).wrap());
            ui.ctx().accesskit_node_builder(line.id, |node| node.set_live(egui::accesskit::Live::Polite));
            ui.add_space(6.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colours on a line take its whole width: nothing is left over at its end, a hex field
    /// is never narrower than its own width, and a line holds three colours at most.
    #[test]
    fn the_colours_share_the_whole_line() {
        let fixed = SEED_NAME_W + WELL + 2.0 * PART_GAP;
        for available in [150.0_f32, 204.0, 300.0, 425.0, 426.0, 590.0, 648.0, 900.0, 1400.0] {
            let (per_line, hex_w) = seed_grid(available);
            assert!((1..=SEEDS_PER_LINE).contains(&per_line), "{available}: {per_line}");
            assert!(hex_w >= HEX_W, "{available}: the hex value has its room ({hex_w})");
            let used = per_line as f32 * (fixed + hex_w) + (per_line - 1) as f32 * SEED_GAP;
            if available >= fixed + HEX_W {
                // Within a point a colour of the line's end: the widths are whole points.
                assert!(used <= available && available - used < per_line as f32, "{available}: {used} of it used");
            }
        }
        assert_eq!(seed_grid(590.0).0, 2, "the card in a 1280 window holds two");
        assert!(seed_grid(590.0).1 > HEX_W + 60.0, "and they take the room a third would not fit in");
        assert_eq!(seed_grid(648.0), (3, HEX_W));
    }

    /// Headings and Body are read together, so no line break comes between them.
    #[test]
    fn the_two_text_colours_share_a_line() {
        let colors = grid_colors().collect::<Vec<_>>();
        for per_line in 2..=SEEDS_PER_LINE {
            let together = colors
                .chunks(per_line)
                .any(|line| [Part::Text, Part::Muted].iter().all(|&part| line.contains(&GridColor::Theme(Swatch::Part(part)))));
            assert!(together, "{per_line} on a line");
        }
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
            colour_well(ui, SWATCHES[0].label(), current, &t);
        });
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
                if let Some(color) = colour_well(ui, "Accent", *picked, &t) {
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
