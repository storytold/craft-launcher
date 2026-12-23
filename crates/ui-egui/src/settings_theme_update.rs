//! Settings > Appearance > Customize, the row for the buttons that install an update: outlined or
//! solid ([`crate::update_look`]). The fill of a solid one is with the other colours
//! (`settings_theme_colors`).
//!
//! Invariants: like the cards and the logo it is part of the theme's layout, so it changes the
//! builder's draft only (`theme_builder`) and leaves the theme's file as it is.

use egui::Ui;

use crate::app::LauncherUi;
use crate::settings_dialog::setting_row;
use crate::update_look::UpdateLook;
use crate::widgets::{self, Cell};

impl LauncherUi {
    pub(crate) fn theme_update_row(&mut self, ui: &mut Ui) {
        let mut layout = self.theme_layout_shown();
        let mut solid = layout.update_look.is_solid();
        let cells = [(false, tl!("Outlined")), (true, tl!("Solid"))].map(|(value, label)| (value, Cell { label, tip: label, count: None }));
        let helper = tl!(
            "Solid fills the buttons that install an update with the Update color. Their label turns black or white where it would be hard to read."
        );
        setting_row(ui, tl!("Update buttons"), helper, |ui, _| {
            widgets::cells_filled(ui, &mut solid, &cells, &[crate::settings_dialog::choice(ui, 2); 2]);
        });
        if solid != layout.update_look.is_solid() {
            // Outlined holds no colour, so Outlined and then Solid is also the way back from a
            // picked colour to the theme's own.
            layout.update_look = if solid { UpdateLook::Solid(None) } else { UpdateLook::Outlined };
            layout.update_light = None;
            self.draft_theme_layout(layout);
        }
    }
}
