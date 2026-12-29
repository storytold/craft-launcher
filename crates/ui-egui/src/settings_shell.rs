//! The Settings shell's columns, from the design system (launcher-redesign
//! `DESIGN_SYSTEM_DOCKET.md`, Settings `05`): at its cap a 240-point nav, a 760-point form column
//! and a 268-point context column, 46 apart, in a 1360-point rail. Settings grows with the window
//! ([`window_scale`]), the nav and context columns with it.
//!
//! Invariants: the rail is never wider than the window's own (`CatalogLayout::rail`), and every
//! page has the same rail, so the side menu stays where it is from page to page (a
//! page may scroll, the shell does not widen).

/// The Settings rail's cap with one form column.
pub(crate) const RAIL: f32 = 1360.0;
/// The gap between the shell's columns at its widest tier.
pub(crate) const GAP: f32 = 46.0;
/// The narrowest form column that keeps a setting row's control beside its text; a row in a
/// narrower one puts the control under its text (`settings_dialog::setting_row`).
pub(crate) const FORM_MIN: f32 = 440.0;

/// Settings grows with the window: its usual size up to [`SCALE_FROM`] points wide, then evenly
/// larger up to [`SCALE_MAX`] at [`SCALE_TO`], so the text is not small on a large screen.
const SCALE_FROM: f32 = 1440.0;
const SCALE_TO: f32 = 2560.0;
const SCALE_MAX: f32 = 1.25;

/// How much larger Settings is drawn in a window `width` points wide.
pub(crate) fn window_scale(width: f32) -> f32 {
    1.0 + ((width - SCALE_FROM) / (SCALE_TO - SCALE_FROM)).clamp(0.0, 1.0) * (SCALE_MAX - 1.0)
}

/// The shell's columns in a rail `avail` wide, at Settings' `scale`. `aside` is the context column,
/// which goes under the form on a narrower rail.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shell {
    pub gap: f32,
    pub nav: f32,
    pub aside: Option<f32>,
    pub center: f32,
}

pub(crate) fn shell(avail: f32, scale: f32) -> Shell {
    let (gap, nav, aside) = if avail >= 1160.0 {
        (GAP, 240.0 * scale, Some(268.0 * scale))
    } else if avail >= 1040.0 {
        (28.0, 200.0 * scale, Some(240.0 * scale))
    } else {
        (24.0, 188.0 * scale, None)
    };
    let center = match aside {
        Some(aside) => (avail - nav - aside - 2.0 * gap).max(260.0),
        None => (avail - nav - gap).max(240.0),
    };
    Shell { gap, nav, aside, center }
}

/// The Settings rail in a window whose page rail is `page_rail`: the shell's cap at most.
pub(crate) fn rail(page_rail: f32) -> f32 {
    page_rail.min(RAIL)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Settings must not shrink in a small window, must grow as the window widens, and must stop growing.
    #[test]
    fn settings_grows_with_the_window_between_a_floor_and_a_cap() {
        let (small, usual, middle, large, huge) = (
            window_scale(800.0),
            window_scale(SCALE_FROM),
            window_scale((SCALE_FROM + SCALE_TO) / 2.0),
            window_scale(SCALE_TO),
            window_scale(SCALE_TO * 2.0),
        );
        assert!((small - usual).abs() < f32::EPSILON, "a small window keeps the usual size: {small} {usual}");
        assert!(usual < middle && middle < large, "wider is larger: {usual} {middle} {large}");
        assert!((huge - large).abs() < f32::EPSILON, "the growth stops: {large} {huge}");
    }
}
