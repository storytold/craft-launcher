//! Settings > Appearance, the two pages a theme is chosen and made on, beside the Live preview
//! (Jeremy, 18/12/2026: pick a theme on a page of its own, then edit or create one).
//! - Themes, the gallery: the theme tiles in their groups (`settings_theme_tiles`), and under the
//!   tiles the chosen theme's row of actions (`settings_theme_library`).
//! - Customize: Colors and shape (the ThemeCraft lite editor, `settings_theme_editor`), Cards,
//!   Spacing and Logo (here), and under the Live preview the save bar (`settings_theme_save`).
//!
//! Invariants: every control on Customize changes the builder's draft only (`theme_builder`): the
//! window and the preview follow each click, and nothing is saved before the save bar's Save or
//! Save as new. The cards, the spacing and the logo are the theme's, so they are here and not on
//! Display.

use crate::controls::Controls as _;
use egui::{RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::brand::LogoStyle;
use crate::settings_dialog::{CONTROL_W, scaled, section_heading, setting_row};
use crate::settings_general::{rows_card, switch_row};
use crate::theme::Tokens;
use crate::theme_layout::ThemeLayout;
use crate::widgets;

/// The room a slider's value takes beside it ("200%").
const SLIDER_VALUE_W: f32 = 48.0;
/// A logo tile's height, the height of the name under a tile's picture, and the gap between tiles.
const LOGO_TILE_H: f32 = 84.0;
const TILE_NAME_H: f32 = 28.0;
const LOGO_GAP: f32 = 8.0;

/// One choice in a grid of tiles (a theme, a logo style): `stage` paints its picture, and its
/// name is under it, cut short with an ellipsis where the tile is narrow. The chosen tile has
/// the accent outline, the selected fill and stronger ink, and reports itself as selected. It
/// takes the keyboard like a button. `named` is its name to a screen reader: it starts with
/// `label`, and says more where the label alone is another control's name too.
pub(crate) fn choice_tile(
    ui: &mut Ui,
    size: egui::Vec2,
    on: bool,
    label: &str,
    named: &str,
    t: &Tokens,
    stage: impl FnOnce(&Ui, egui::Rect),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let picture = rect.with_max_y(rect.bottom() - scaled(ui, TILE_NAME_H));
    let (fill, ink) = match (on, resp.hovered()) {
        (true, _) => (t.segment_selected, t.ink_strong),
        (false, true) => (t.hover_on(t.sunken), t.ink_strong),
        (false, false) => (t.sunken, t.muted),
    };
    ui.painter().rect_filled(rect, 0.0, fill);
    stage(ui, picture);
    let mut name = egui::text::LayoutJob::simple_singleline(label.to_owned(), egui::FontId::proportional(scaled(ui, 12.0)), ink);
    name.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 12.0).max(0.0));
    let name = ui.painter().layout_job(name);
    let at = rect.with_min_y(picture.bottom()).center() - name.size() / 2.0;
    ui.painter().galley(at, name, ink);
    let outline = if on { egui::Stroke::new(2.0, t.accent) } else { t.hairline() };
    ui.painter().rect_stroke(rect, 0.0, outline, egui::StrokeKind::Inside);
    if resp.has_focus() {
        widgets::paint_focus_ring(ui, rect, t);
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, named));
    resp.on_hover_text(label).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The logo styles as a grid of tiles, each showing its logo as the header draws it. Three to a
/// row, two where the card is narrow.
fn logo_grid(ui: &mut Ui, value: &mut LogoStyle) {
    let t = Tokens::get(ui.ctx());
    let width = ui.available_width();
    let columns = if width < 420.0 { 2.0 } else { 3.0 };
    ui.spacing_mut().item_spacing = vec2(LOGO_GAP, LOGO_GAP);
    let size = vec2(((width - LOGO_GAP * (columns - 1.0)) / columns).floor(), scaled(ui, LOGO_TILE_H));
    ui.horizontal_wrapped(|ui| {
        for style in LogoStyle::ALL {
            let tile = choice_tile(ui, size, *value == style, style.label(), style.label(), &t, |ui, stage| {
                ui.painter().rect_filled(stage, 0.0, t.top_bar);
                // The header's size, or smaller where the tile is too narrow for the wordmark.
                let natural = crate::brand::size(style, false);
                let logo = natural * ((stage.width() - 24.0) / natural.x).min(1.0);
                crate::brand::paint(ui, style, false, egui::Rect::from_center_size(stage.center(), logo), &t);
            });
            if tile.clicked() {
                *value = style;
            }
        }
    });
}

/// A slider's value beside it, in percent.
fn percent(ui: &mut Ui, pct: u16) {
    ui.caption(RichText::new(format!("{pct}%")).monospace().size(scaled(ui, 12.0)));
}

/// Card height: one slider with three fixed points, marked under the track (`card_style`). The
/// helper names the shape at each of them, then says what a window one column wide does: there
/// the slider changes nothing to see (`card_parts::card_row_height`), whatever its value.
fn card_height_row(ui: &mut Ui, layout: &mut ThemeLayout) {
    use crate::card_style::{SHAPE, SQUARE};
    let (first, last) = (*SHAPE.start(), *SHAPE.end());
    let shape = match layout.card_shape_pct {
        pct if pct == first => tl!("Cards have their original shape. Drag to make them taller in Apps and Nightly."),
        SQUARE => tl!("Square cards (1:1)."),
        pct if pct >= last => tl!("Cards are as tall for their width as the original is wide for its height."),
        pct if pct < SQUARE => tl!("Between the original shape and square."),
        _ => tl!("Taller than square."),
    };
    let helper = format!("{shape} {}", tl!("In a window one column wide, a card keeps its own height."));
    setting_row(ui, tl!("Card height"), &helper, |ui, label| {
        let pct = &mut layout.card_shape_pct;
        percent(ui, *pct);
        let slider = crate::slider::slider(ui, pct, SHAPE, 5.0, CONTROL_W - SLIDER_VALUE_W, label);
        crate::slider::paint_marks(ui, &slider, f64::from(first)..=f64::from(last), [first, SQUARE, last].map(f64::from));
    });
}

impl LauncherUi {
    /// Appearance > Themes: the gallery. Choosing a tile with changes unsaved asks about them
    /// (`settings_categories` draws the question, on every page).
    pub(crate) fn settings_appearance_themes(&mut self, ui: &mut Ui, host: &mut dyn crate::app::Host) {
        self.theme_gallery(ui, host);
    }

    /// Appearance > Customize: the builder's sections in order. Its save bar is under the Live
    /// preview (`settings_context_cards`).
    pub(crate) fn settings_appearance_customize(&mut self, ui: &mut Ui) {
        // The theme the editor and the saves work on, as it is before this frame's edits.
        let shown = self.theme_to_edit(ui.ctx().theme() == egui::Theme::Dark);
        // No heading above the first card, as on every Settings page.
        self.settings_theme_editor(ui, shown.as_ref());
        section_heading(ui, tl!("Cards"), tl!("In Apps and Nightly"));
        self.theme_cards(ui);
        section_heading(ui, tl!("Spacing"), tl!("In the whole launcher"));
        self.theme_spacing(ui);
        section_heading(ui, tl!("Logo"), tl!("The ArtCraft logo in the header."));
        self.theme_logo(ui);
    }

    /// The theme's cards: their style, their height, their gap, the colour under the pointer and Compact cards.
    fn theme_cards(&mut self, ui: &mut Ui) {
        let mut layout = self.theme_layout_shown();
        rows_card(ui, |ui| {
            let looks = crate::card_style::CardLook::ALL.map(|look| (look, widgets::Cell { label: look.label(), tip: look.label(), count: None }));
            setting_row(
                ui,
                tl!("Card style"),
                tl!("Classic puts the version and the GitHub link along the top of each card in Apps and Nightly."),
                |ui, _| {
                    widgets::cells_filled(ui, &mut layout.card_look, &looks, &[crate::settings_dialog::choice(ui, 2); 2]);
                },
            );
            card_height_row(ui, &mut layout);
            setting_row(ui, tl!("Card gap"), tl!("Room between cards in Apps and Nightly. At 0% the cards share their edges."), |ui, label| {
                let pct = &mut layout.card_gap_pct;
                percent(ui, *pct);
                crate::slider::slider(ui, pct, crate::card_style::GAP, 10.0, CONTROL_W - SLIDER_VALUE_W, label);
            });
            switch_row(
                ui,
                &mut layout.card_colour_hover,
                tl!("Color on hover"),
                tl!("A card under the pointer takes its app's color in Apps and Nightly."),
            );
            // A Classic card's strip is that style's own part, so a Compact card keeps it, and the
            // switch says so while the style is Classic.
            let compact_help = if layout.card_look == crate::card_style::CardLook::Classic {
                tl!("Cards in Apps and Nightly show only the top strip, the icon, the name and the buttons.")
            } else {
                tl!("Cards in Apps and Nightly show only the icon, the name and the buttons.")
            };
            switch_row(ui, &mut layout.card_minimal, tl!("Compact cards"), compact_help);
        });
        self.draft_theme_layout(layout);
    }

    /// The theme's spacing: the room between the launcher's parts.
    fn theme_spacing(&mut self, ui: &mut Ui) {
        let mut layout = self.theme_layout_shown();
        rows_card(ui, |ui| {
            setting_row(ui, tl!("Spacing"), tl!("Room between buttons, cells and sections."), |ui, label| {
                let pct = &mut layout.spacing_pct;
                percent(ui, *pct);
                crate::slider::slider(ui, pct, crate::density::SPACING, 10.0, CONTROL_W - SLIDER_VALUE_W, label);
            });
        });
        self.draft_theme_layout(layout);
    }

    /// The theme's logo: the style the header draws.
    fn theme_logo(&mut self, ui: &mut Ui) {
        let mut layout = self.theme_layout_shown();
        rows_card(ui, |ui| {
            ui.add_space(crate::settings_dialog::ROW_PAD);
            logo_grid(ui, &mut layout.logo);
            ui.add_space(crate::settings_dialog::ROW_PAD);
        });
        self.draft_theme_layout(layout);
    }
}
