//! The Settings side menu: a button per category, and under a category with pages of its own
//! (Appearance: Theme, Layout, App icons) those pages, shown like a dropdown while the category
//! is open (Jeremy, 15/12: Appearance had grown too long for one page).
//!
//! Invariants:
//! - A category with pages always has one of them open, and opening the category opens its first.
//! - The pages are focus stops right after their category, so Tab walks the menu in the order it
//!   is drawn. The category's button reports whether its pages show (expanded).
//! - A narrow dialog, whose categories wrap as a row of buttons, shows the pages as a second row.

use egui::{Ui, vec2};

use crate::app::LauncherUi;
use crate::settings_dialog::Category;
use crate::theme::{self, Tokens};

/// A page inside a Settings category.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SubPage {
    #[default]
    Theme,
    Layout,
    AppIcons,
}

impl SubPage {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Theme => tl!("Theme"),
            Self::Layout => tl!("Layout"),
            Self::AppIcons => tl!("App icons"),
        }
    }
}

/// A tile at least this wide puts its text at the left; a narrower one centres it.
const WIDE_TILE: f32 = 160.0;
/// How far a page's name sits in from its category's.
const PAGE_INDENT: f32 = 14.0;

/// One button of the side menu. A category tile is filled while it is open; a page tile is marked
/// by an accent rule on its left edge instead, so an open category and its open page don't read
/// as two selections.
fn nav_tile(ui: &mut Ui, label: &str, size: egui::Vec2, active: bool, page: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if active && !page {
        t.segment_selected
    } else if response.hovered() {
        t.hover
    } else {
        t.sunken
    };
    ui.painter().rect(rect, 0.0, fill, t.hairline(), egui::StrokeKind::Inside);
    let wide = size.x >= WIDE_TILE;
    let indent = if page { PAGE_INDENT } else { 0.0 };
    let (text_pos, align) =
        if wide { (rect.left_center() + vec2(18.0 + indent, 0.0), egui::Align2::LEFT_CENTER) } else { (rect.center(), egui::Align2::CENTER_CENTER) };
    let font = egui::FontId::new(crate::settings_dialog::scaled(ui, if page { 13.0 } else { 14.0 }), theme::medium());
    ui.painter().text(text_pos, align, label, font, if active { t.ink } else { t.muted });
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    crate::widgets::paint_focus(ui, &response, &t);
    if active && page {
        ui.painter().vline(rect.left() + 1.0, rect.y_range(), egui::Stroke::new(2.0, t.accent));
    }
    response
}

impl LauncherUi {
    /// The pages `category` opens into, in menu order; empty for a category of one page.
    pub(crate) fn settings_pages(&self, category: Category) -> Vec<SubPage> {
        match category {
            Category::Appearance => [SubPage::Theme, SubPage::Layout, SubPage::AppIcons]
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
        let response = nav_tile(ui, section.label(), size, active, false);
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
            ui.painter().hline(response.rect.x_range(), response.rect.bottom() - 1.0, egui::Stroke::new(2.0, t.accent));
        }
        if response.clicked() {
            self.open_settings_category(section);
        }
    }

    /// The open category's pages, as tiles of `size`; `fit` sizes each tile to its text instead
    /// (the narrow dialog's row). Nothing for a category of one page.
    pub(crate) fn settings_page_buttons(&mut self, ui: &mut Ui, size: egui::Vec2, fit: bool) {
        for page in self.settings_pages(self.settings_category) {
            let size = if fit {
                let font = egui::FontId::new(crate::settings_dialog::scaled(ui, 13.0), theme::medium());
                vec2(ui.painter().layout_no_wrap(page.label().to_owned(), font, Tokens::get(ui.ctx()).ink).size().x + 24.0, size.y)
            } else {
                size
            };
            if nav_tile(ui, page.label(), size, self.settings_page == page, true).clicked() {
                self.settings_page = page;
            }
        }
    }
}
