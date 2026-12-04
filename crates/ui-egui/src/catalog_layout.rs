//! Viewport measurements shared by the Stable and Nightly catalogues.
use crate::settings::IconSize;

pub(crate) struct CatalogLayout {
    pub rail: f32,
    pub gap: f32,
    pub icon: f32,
    density: IconSize,
}

impl CatalogLayout {
    pub fn new(viewport: f32, density: IconSize) -> Self {
        let (padding, gap) = if viewport < 768.0 {
            (16.0, 16.0)
        } else if viewport < 1024.0 {
            (24.0, 20.0)
        } else if viewport < 3840.0 {
            (40.0, 20.0)
        } else {
            (80.0, 24.0)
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

    /// Use the space inside the scroll area, which may reserve room for a scrollbar.
    pub fn columns(&self, available: f32) -> (usize, f32) {
        let (minimum, limit) = match self.density {
            IconSize::Small => (312.0, 7),
            IconSize::Medium => (360.0, 6),
            IconSize::Large => (420.0, 5),
        };
        let n = (((available + self.gap) / (minimum + self.gap)).floor() as usize).clamp(1, limit);
        (n, (available - (n - 1) as f32 * self.gap) / n as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalogue_matches_design_viewports() {
        use IconSize::*;
        for (viewport, density, rail, gap, columns, width, icon) in [
            (320.0, Medium, 288.0, 16.0, 1, 288.0, 52.0),
            (390.0, Medium, 358.0, 16.0, 1, 358.0, 56.0),
            (440.0, Large, 408.0, 16.0, 1, 408.0, 64.0),
            (834.0, Medium, 786.0, 20.0, 2, 383.0, 76.0),
            (1440.0, Small, 1360.0, 20.0, 4, 325.0, 52.0),
            (1440.0, Medium, 1360.0, 20.0, 3, 440.0, 76.0),
            (1440.0, Large, 1360.0, 20.0, 3, 440.0, 106.0),
            (2560.0, Medium, 2480.0, 20.0, 6, 396.7, 76.0),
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
