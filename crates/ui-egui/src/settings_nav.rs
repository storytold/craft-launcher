//! The Settings side menu: a button per category, and under a category with pages of its own
//! (Appearance: Themes, Customize, Display, App icons) those pages, shown like a dropdown while the category
//! is open (Jeremy, 15/12: Appearance had grown too long for one page).
//!
//! Invariants:
//! - A category with pages always has one of them open, and opening the category opens its first.
//! - The pages are focus stops right after their category, so Tab walks the menu in the order it
//!   is drawn. The category's button reports whether its pages show (expanded).
//! - Every button's id comes from its category or page, not from its place in the menu: opening
//!   another category takes the pages away, and the focus must stay on the button pressed.
//! - A narrow dialog, whose categories wrap as a row of buttons, shows the pages as a second row.
//! - With square corners the menu is one joined list. With rounded corners joined buttons would
//!   touch, so they stand apart by [`nav_gap`], which follows Spacing, and an open category's
//!   pages sit in a rounded box of their own.

use egui::{Ui, vec2};

use crate::app::LauncherUi;
use crate::settings_dialog::Category;
use crate::theme::{self, Tokens};

/// A page inside a Settings category.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SubPage {
    /// The theme gallery: pick a theme.
    #[default]
    Themes,
    /// Edit the theme picked, or make one from it.
    Customize,
    /// The choices that are the same for every theme: mode, density, text size, icon size.
    Display,
    AppIcons,
}

impl SubPage {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Themes => tl!("Themes"),
            Self::Customize => tl!("Customize"),
            Self::Display => tl!("Display"),
            Self::AppIcons => tl!("App icons"),
        }
    }
}

/// A tile at least this wide puts its text at the left; a narrower one centres it.
const WIDE_TILE: f32 = 160.0;
/// How far in from the menu's edge a category's name starts on a wide tile. Its pages' guide
/// runs down from there.
const TEXT_INSET: f32 = 18.0;
/// How far a page's name sits in from the guide.
const PAGE_INDENT: f32 = 14.0;
/// How far the guide, and the open page's stretch of it, stop short of the rows around them.
const GUIDE_INSET: f32 = 6.0;
/// The radius of the dot on a page's row while it has changes that are not saved.
const UNSAVED_DOT: f32 = 3.0;

/// Whether the theme rounds the menu's buttons, so they cannot share their edges.
fn rounded(t: &Tokens) -> bool {
    t.shape.control > 0.0
}

/// The gap between the side menu's buttons: none while corners are square, so the menu reads as
/// one joined list; with rounded corners the density's gap between widgets, which Spacing widens
/// or narrows.
pub(crate) fn nav_gap(ui: &Ui) -> f32 {
    if rounded(&Tokens::get(ui.ctx())) { crate::density::Density::get(ui.ctx()).item_spacing.y } else { 0.0 }
}

/// A category's tile: framed, and filled while it is open or hovered.
fn category_tile(ui: &mut Ui, section: Category, size: egui::Vec2, active: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let label = section.label();
    let (_, rect) = ui.allocate_space(size);
    let response = ui.interact(rect, egui::Id::unique(("settings-nav-category", section as u8)), egui::Sense::click());
    let fill = if active {
        t.segment_selected
    } else if response.hovered() {
        t.hover_on(t.sunken)
    } else {
        t.sunken
    };
    ui.painter().rect(rect, crate::theme_shape::corner(t.shape.control, rect), fill, t.hairline(), egui::StrokeKind::Inside);
    let (text_pos, align) = if size.x >= WIDE_TILE {
        (rect.left_center() + vec2(TEXT_INSET, 0.0), egui::Align2::LEFT_CENTER)
    } else {
        (rect.center(), egui::Align2::CENTER_CENTER)
    };
    let font = egui::FontId::new(crate::settings_dialog::scaled(ui, 14.0), theme::medium());
    ui.painter().text(text_pos, align, label, font, if active { t.ink } else { t.muted });
    nav_info(ui, &response, label, active, &t);
    response
}

/// A page under its open category, quieter than the category: smaller text and no frame of its
/// own (Jeremy, 15/12). In the side menu it stays inside the menu's block, on the menu's fill
/// between its two edges with no rule between pages (`joined`; with rounded corners the group's
/// box is drawn once instead), so the pages read as one group under their category;
/// `settings_page_buttons` draws the guide they hang on. In the narrow dialog's second row it is
/// plain text, and the open page takes the house mark for a choice, an accent rule along its
/// bottom. Hovering lifts its text to full ink.
fn page_row(ui: &mut Ui, page: SubPage, size: egui::Vec2, active: bool, in_menu: bool, joined: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let label = page.label();
    let (_, rect) = ui.allocate_space(size);
    let response = ui.interact(rect, egui::Id::unique(("settings-nav-page", page as u8)), egui::Sense::click());
    let painter = ui.painter();
    if in_menu && joined {
        let edge = t.hairline();
        painter.rect_filled(rect, 0.0, t.sunken);
        painter.vline(rect.left() + edge.width / 2.0, rect.y_range(), edge);
        painter.vline(rect.right() - edge.width / 2.0, rect.y_range(), edge);
    } else if !in_menu && active {
        painter.rect_filled(rect.with_min_y(rect.bottom() - 2.0), 0.0, t.accent);
    }
    let (text_pos, align) = if in_menu {
        (rect.left_center() + vec2(TEXT_INSET + PAGE_INDENT, 0.0), egui::Align2::LEFT_CENTER)
    } else {
        (rect.center(), egui::Align2::CENTER_CENTER)
    };
    let font = egui::FontId::new(crate::settings_dialog::scaled(ui, 13.0), theme::medium());
    painter.text(text_pos, align, label, font, if active || response.hovered() { t.ink } else { t.muted });
    nav_info(ui, &response, label, active, &t);
    response
}

/// What every button of the menu shares: its role and whether it is the open one, scrolling into
/// view when it takes focus, and the focus ring.
fn nav_info(ui: &Ui, response: &egui::Response, label: &str, active: bool, t: &Tokens) {
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    crate::widgets::paint_focus(ui, response, t);
}

impl LauncherUi {
    /// The pages `category` opens into, in menu order; empty for a category of one page.
    pub(crate) fn settings_pages(&self, category: Category) -> Vec<SubPage> {
        match category {
            Category::Appearance => [SubPage::Themes, SubPage::Customize, SubPage::Display, SubPage::AppIcons]
                .into_iter()
                .filter(|page| *page != SubPage::AppIcons || self.caps.manage_apps)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Opens `category` on its first page. A category already open keeps the page it is on.
    pub(crate) fn open_settings_category(&mut self, category: Category) {
        if self.settings_category != category {
            self.settings_category = category;
            self.settings_page = self.settings_pages(category).first().copied().unwrap_or_default();
        }
    }

    /// Keeps the open page one of the open category's (a page can go away with the app's
    /// capabilities), falling back to the first.
    pub(crate) fn settings_page_in_force(&mut self) {
        let pages = self.settings_pages(self.settings_category);
        if !pages.is_empty() && !pages.contains(&self.settings_page) {
            self.settings_page = pages[0];
        }
    }

    /// A category's tile. One with pages carries a chevron (on a wide tile) that points down
    /// while the category is open, and reports whether its pages show.
    pub(crate) fn settings_nav_button(&mut self, ui: &mut Ui, section: Category, size: egui::Vec2) {
        let active = self.settings_category == section;
        let response = category_tile(ui, section, size, active);
        if !self.settings_pages(section).is_empty() {
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_expanded(active));
            if size.x >= WIDE_TILE
                && let Some(icon) = crate::icons::glyph("chevron-down")
            {
                let t = Tokens::get(ui.ctx());
                let at = egui::Rect::from_center_size(response.rect.right_center() - vec2(20.0, 0.0), egui::Vec2::splat(14.0));
                let turn = if active { 0.0 } else { -std::f32::consts::FRAC_PI_2 };
                egui::Image::new(icon).tint(if active { t.ink } else { t.muted }).rotate(turn, vec2(0.5, 0.5)).paint_at(ui, at);
            }
        }
        if active {
            let t = Tokens::get(ui.ctx());
            let corner = crate::theme_shape::corner(t.shape.control, response.rect);
            crate::theme_shape::paint_underline(ui.painter(), response.rect, corner, t.accent);
        }
        if response.clicked() {
            self.open_settings_category(section);
        }
    }

    /// The open category's pages. In the side menu they are rows of `size` that hang on a
    /// hairline guide running down from the category's name, with the open page's stretch of it
    /// in the accent colour, and the group ends on the menu's rule, or with rounded corners sits in
    /// a rounded box of its own. `fit` is the narrow dialog's second row instead, each page as wide
    /// as its text. Nothing for a category of one page.
    pub(crate) fn settings_page_buttons(&mut self, ui: &mut Ui, size: egui::Vec2, fit: bool) {
        let apart = !fit && rounded(&Tokens::get(ui.ctx()));
        // The rounded group's box, painted behind its rows once their size is known.
        let backdrop = apart.then(|| ui.painter().add(egui::Shape::Noop));
        let mut rows = Vec::new();
        for page in self.settings_pages(self.settings_category) {
            let size = if fit {
                let font = egui::FontId::new(crate::settings_dialog::scaled(ui, 13.0), theme::medium());
                vec2(ui.painter().layout_no_wrap(page.label().to_owned(), font, Tokens::get(ui.ctx()).ink).size().x + 24.0, size.y)
            } else {
                size
            };
            let open = self.settings_page == page;
            let mut response = page_row(ui, page, size, open, !fit, !apart);
            // Changes wait on Customize: a dot says so from any page of the category, and where
            // the save bar is.
            if page == SubPage::Customize && self.theme_has_unsaved_changes() {
                let t = Tokens::get(ui.ctx());
                let at = if fit {
                    response.rect.right_top() + vec2(-UNSAVED_DOT - 3.0, UNSAVED_DOT + 4.0)
                } else {
                    response.rect.right_center() - vec2(16.0, 0.0)
                };
                ui.painter().circle_filled(at, UNSAVED_DOT, t.accent);
                let says = tl!("Unsaved changes");
                ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(says));
                response = response.on_hover_text(says);
            }
            if response.clicked() {
                self.settings_page = page;
            }
            rows.push((response.rect, open));
        }
        let (Some((first, _)), Some((last, _))) = (rows.first(), rows.last()) else { return };
        if fit {
            return;
        }
        let t = Tokens::get(ui.ctx());
        let painter = ui.painter();
        let x = first.left() + TEXT_INSET;
        painter.vline(x + 0.5, first.top() + GUIDE_INSET..=last.bottom() - GUIDE_INSET, t.hairline());
        if let Some((open, _)) = rows.iter().find(|(_, open)| *open) {
            let mark = egui::Rect::from_x_y_ranges(x..=x + 2.0, open.top() + GUIDE_INSET..=open.bottom() - GUIDE_INSET);
            painter.rect_filled(mark, 0.0, t.accent);
        }
        match backdrop {
            Some(backdrop) => {
                let group = first.union(*last);
                let corner = crate::theme_shape::corner(t.shape.control, group);
                painter.set(backdrop, egui::epaint::RectShape::new(group, corner, t.sunken, t.hairline(), egui::StrokeKind::Inside));
            }
            None => {
                painter.hline(first.x_range(), last.bottom() - t.hairline().width / 2.0, t.hairline());
            }
        }
    }
}
