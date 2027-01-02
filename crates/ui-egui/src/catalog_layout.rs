//! Viewport measurements shared by the Stable and Nightly catalogues.
use crate::settings::IconSize;

pub(crate) struct CatalogLayout {
    pub rail: f32,
    pub gap: f32,
    pub icon: f32,
    density: IconSize,
}

impl CatalogLayout {
    /// The gap between two cards in a row, in a window `viewport` wide. Every card grid uses it
    /// (Apps, Nightly, Fonts, Extensions), with `card_parts::CARD_ROW_GAP` between rows.
    pub fn gap(viewport: f32) -> f32 {
        if viewport < 768.0 {
            16.0
        } else if viewport < 3840.0 {
            20.0
        } else {
            24.0
        }
    }

    pub fn new(viewport: f32, density: IconSize) -> Self {
        let gap = Self::gap(viewport);
        let padding = if viewport < 768.0 {
            16.0
        } else if viewport < 1024.0 {
            24.0
        } else if viewport < 3840.0 {
            40.0
        } else {
            80.0
        };
        let icon = match density {
            _ if viewport < 360.0 => 52.0,
            IconSize::Small => 52.0,
            IconSize::Medium if viewport < 400.0 => 56.0,
            IconSize::Medium => 76.0,
            IconSize::Large if viewport < 460.0 => 64.0,
            IconSize::Large => 106.0,
        };
        Self { rail: (viewport - 2.0 * padding).clamp(1.0, 2880.0), gap, icon, density }
    }

    /// This layout with the gap the Card gap setting asks for (`card_style`): for the Apps and
    /// Nightly grids, which also put it between their rows (`card_parts::card_row_space`).
    pub fn for_cards(mut self, ctx: &egui::Context) -> Self {
        self.gap = crate::card_style::CardStyle::get(ctx).gap(self.gap);
        self
    }

    /// The columns of the Apps and Nightly grids in the window of `ctx`, and the width of a card,
    /// to within the room a scrollbar takes. For Settings, which shows the shape the cards have.
    pub fn card_grid(ctx: &egui::Context, density: IconSize) -> (usize, f32) {
        let layout = Self::new(ctx.content_rect().width(), density).for_cards(ctx);
        layout.columns(layout.rail)
    }

    /// Use the space inside the scroll area, which may reserve room for a scrollbar. Apps and Nightly
    /// share this rule. The minimums are 50 px wider than the first design so a Nightly card's build
    /// line ("Dec 4, 2026 · Build e3feeac · 150 MB") fits beside its buttons; at awkward
    /// widths the grid drops a column rather than cutting that line short, and the Apps grid follows
    /// suit so both pages line up (Jeremy, 04/12).
    pub fn columns(&self, available: f32) -> (usize, f32) {
        let (minimum, limit) = match self.density {
            IconSize::Small => (362.0, 7),
            IconSize::Medium => (410.0, 6),
            IconSize::Large => (470.0, 5),
        };
        let n = (((available + self.gap) / (minimum + self.gap)).floor() as usize).clamp(1, limit);
        (n, (available - (n - 1) as f32 * self.gap) / n as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_leave_room_for_the_nightly_build_line() {
        // Apps and Nightly share `columns`, so this guards both grids at Jeremy's window (04/12).
        for density in [IconSize::Small, IconSize::Medium, IconSize::Large] {
            let layout = CatalogLayout::new(1700.0, density);
            for available in (360..=2880).step_by(7).map(|w| w as f32) {
                let (n, width) = layout.columns(available);
                if n > 1 {
                    assert!(width >= 362.0, "room for the build line beside the buttons: {available} {n} {width}");
                }
            }
        }
        let (columns, _) = CatalogLayout::new(1700.0, IconSize::Small).columns(1620.0);
        assert_eq!(columns, 4, "the 4-column grid Jeremy approved at his window size");
    }
    #[test]
    fn catalogue_matches_design_viewports() {
        use IconSize::*;
        for (viewport, density, rail, gap, columns, width, icon) in [
            (320.0, Medium, 288.0, 16.0, 1, 288.0, 52.0),
            (390.0, Medium, 358.0, 16.0, 1, 358.0, 56.0),
            (440.0, Large, 408.0, 16.0, 1, 408.0, 64.0),
            (834.0, Medium, 786.0, 20.0, 1, 786.0, 76.0),
            (1440.0, Small, 1360.0, 20.0, 3, 440.0, 52.0),
            (1440.0, Medium, 1360.0, 20.0, 3, 440.0, 76.0),
            (1440.0, Large, 1360.0, 20.0, 2, 670.0, 106.0),
            (2560.0, Medium, 2480.0, 20.0, 5, 480.0, 76.0),
            (3840.0, Small, 2880.0, 24.0, 7, 390.9, 52.0),
            (3840.0, Medium, 2880.0, 24.0, 6, 460.0, 76.0),
            (7680.0, Large, 2880.0, 24.0, 5, 556.8, 106.0),
        ] {
            let metrics = CatalogLayout::new(viewport, density);
            let (n, w) = metrics.columns(metrics.rail);
            assert_eq!((metrics.rail, metrics.gap, n, metrics.icon), (rail, gap, columns, icon));
            assert!((w - width).abs() < 0.1, "{viewport}: {w}");
        }
    }
}
