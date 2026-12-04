//! Keep the last usable native window geometry instead of eframe's minimized snapshot.
//!
//! eframe writes its own `window` entry before calling `App::save`. On Windows,
//! a minimized window may report a zero inner size or off-screen coordinates. Preserve
//! the last valid geometry and replace that entry when the launcher is saved.

use eframe::Storage;
use egui_winit::WindowSettings;

const WINDOW_KEY: &str = "window";

/// A missing or tiny inner size must not override our initial 1120 x 760 viewport.
fn is_valid(settings: &WindowSettings, pixels_per_point: f32) -> bool {
    if !usable_scale(pixels_per_point) {
        return false;
    }
    let size = settings.inner_size_points();
    let [min_width, min_height] = crate::MIN_WINDOW_SIZE;
    let fits = |value: f32, minimum: f32| {
        // The native minimum is rounded to a whole pixel. Do not let an implausibly tiny scale
        // turn that rounding allowance into permission for a materially undersized window.
        let rounded = (minimum * pixels_per_point).round() / pixels_per_point;
        value.is_finite() && rounded.is_finite() && value >= rounded.max(minimum - 0.5)
    };
    fits(size.x, min_width) && fits(size.y, min_height)
}

// egui-winit keeps these fields private. Read just the fields needed to validate a stored
// position before eframe uses its scale factor to restore it.
#[derive(serde::Deserialize)]
struct SavedWindow {
    normal_geometry: SavedGeometry,
}

#[derive(serde::Deserialize)]
struct SavedGeometry {
    scale_factor: f32,
    outer_position_pixels: Option<SavedPosition>,
}

#[derive(serde::Deserialize)]
struct SavedPosition {
    x: f32,
    y: f32,
}

fn usable_scale(scale: f32) -> bool {
    scale.is_finite() && scale > 0.0
}

/// Decode the actual eframe value and reject unsafe normal geometry before it is restored.
pub fn decode(text: &str, zoom_factor: f32) -> Option<WindowSettings> {
    let saved: SavedWindow = ron::from_str(text).ok()?;
    let geometry = saved.normal_geometry;
    if !usable_scale(geometry.scale_factor)
        || geometry.outer_position_pixels.is_some_and(|p| {
            !p.x.is_finite() || !p.y.is_finite() || !(p.x / geometry.scale_factor).is_finite() || !(p.y / geometry.scale_factor).is_finite()
        })
    {
        return None;
    }
    let settings = ron::from_str::<WindowSettings>(text).ok()?;
    is_valid(&settings, geometry.scale_factor * zoom_factor).then_some(settings)
}

/// The zoom eframe restores from the same storage, or its default if absent or invalid.
pub fn saved_zoom(storage: &dyn Storage) -> f32 {
    eframe::get_value::<egui::Memory>(storage, "egui").map(|memory| memory.options.zoom_factor).filter(|zoom| usable_scale(*zoom)).unwrap_or(1.0)
}

#[derive(Default)]
pub struct WindowState {
    last_valid: Option<WindowSettings>,
    observed: Option<WindowObservation>,
}

/// Geometry and window state already sampled by eframe for the current X11 viewport.
#[derive(Clone, Copy, PartialEq)]
struct WindowObservation {
    inner_rect: egui::Rect,
    outer_rect: Option<egui::Rect>,
    native_scale: Option<f32>,
    zoom_factor: f32,
    maximized: Option<bool>,
    fullscreen: Option<bool>,
}

impl WindowObservation {
    fn new(info: &egui::ViewportInfo, zoom_factor: f32) -> Option<Self> {
        Some(Self {
            inner_rect: info.inner_rect?,
            outer_rect: info.outer_rect,
            native_scale: info.native_pixels_per_point,
            zoom_factor,
            maximized: info.maximized,
            fullscreen: info.fullscreen,
        })
    }
}

fn can_record(visible: bool, minimized: Option<bool>, native_visible: Option<bool>, expanded: bool, has_normal: bool) -> bool {
    visible && minimized != Some(true) && native_visible != Some(false) && (!expanded || has_normal)
}

impl WindowState {
    pub fn new(storage: Option<&dyn Storage>) -> Self {
        let last_valid = storage.and_then(|storage| storage.get_string(WINDOW_KEY).and_then(|text| decode(&text, saved_zoom(storage))));
        Self { last_valid, observed: None }
    }

    /// Remember actual native geometry only while the window can be safely measured.
    pub fn record(&mut self, frame: &eframe::Frame, ctx: &egui::Context, visible: bool) {
        if !visible {
            self.observed = None;
            return;
        }
        let Some(window) = frame.winit_window() else { return };
        let zoom_factor = ctx.zoom_factor();
        let observed = if cfg!(target_os = "linux") {
            // egui-winit has already collected these window properties. Wayland has no
            // viewport position, so it falls back to sampling the native window.
            let (minimized, observed) = ctx.input(|input| {
                let info = input.viewport();
                (info.minimized == Some(true), WindowObservation::new(info, zoom_factor))
            });
            if minimized {
                self.observed = None;
                return;
            }
            if observed.is_some() && self.observed == observed {
                return;
            }
            observed
        } else {
            None
        };
        let last_normal = self.last_valid.map(|settings| settings.normal_geometry());
        // A first frame that is already maximized has no trustworthy normal geometry to save.
        if !can_record(
            visible,
            window.is_minimized(),
            window.is_visible(),
            window.is_maximized() || window.fullscreen().is_some(),
            last_normal.is_some(),
        ) {
            return;
        }
        if !usable_scale(window.scale_factor() as f32) || !usable_scale(zoom_factor) {
            return;
        }
        let geometry = WindowSettings::from_window(zoom_factor, window, last_normal);
        if is_valid(&geometry, window.scale_factor() as f32 * zoom_factor) {
            self.last_valid = Some(geometry);
            self.observed = observed;
        }
    }

    /// eframe wrote its possibly minimized snapshot *before* `App::save`.
    pub fn save(&self, storage: &mut dyn Storage) {
        if let Some(geometry) = &self.last_valid {
            eframe::set_value(storage, WINDOW_KEY, geometry);
        } else {
            // On an initial minimized start with no valid frame, let the next launch
            // use the default 1120 x 760 size rather than a zero-sized snapshot.
            storage.remove_string(WINDOW_KEY);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[derive(Default)]
    struct TestStorage(HashMap<String, String>);

    impl Storage for TestStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }

        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_owned(), value);
        }

        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }

        fn flush(&mut self) {}
    }

    #[test]
    fn observation_tracks_window_changes_but_ignores_focus() {
        let mut info = egui::ViewportInfo {
            inner_rect: Some(egui::Rect::from_min_size(egui::pos2(30.0, 40.0), egui::vec2(1120.0, 760.0))),
            native_pixels_per_point: Some(1.0),
            maximized: Some(false),
            ..Default::default()
        };
        let original = WindowObservation::new(&info, 1.0);
        assert!(original.is_some());
        info.focused = Some(true);
        assert!(WindowObservation::new(&info, 1.0) == original);
        assert!(WindowObservation::new(&info, 1.5) != original);

        info.inner_rect = info.inner_rect.map(|rect| rect.translate(egui::vec2(-20.0, 45.0)));
        let moved = WindowObservation::new(&info, 1.0);
        assert!(moved != original);
        info.maximized = Some(true);
        assert!(WindowObservation::new(&info, 1.0) != moved);
        info.inner_rect = None;
        assert!(WindowObservation::new(&info, 1.0).is_none());
    }

    #[test]
    fn only_accepts_usable_size() {
        for (width, height, expected) in [
            (1120.0, 760.0, true),
            (720.0, 500.0, true),
            (0.0, 0.0, false),
            (64.0, 64.0, false),
            (719.0, 500.0, false),
            (720.0, 499.0, false),
            (-1.0, 760.0, false),
        ] {
            let serialized = format!(
                "(normal_geometry:(outer_position_pixels:None,scale_factor:1.0,inner_size_points:(x:{width:?},y:{height:?})),fullscreen:false,maximized:false)"
            );
            let candidate = ron::from_str::<WindowSettings>(&serialized);
            assert_eq!(candidate.as_ref().ok().map(|settings| is_valid(settings, 1.0)), Some(expected), "{serialized}");
        }
    }

    #[test]
    fn native_pixel_rounding_at_minimum_is_valid_at_live_and_saved_zoom() {
        let scale = 1.25_f32;
        let zoom = 1.25_f32;
        let pixels_per_point = scale * zoom;
        let height = (500.0 * pixels_per_point).round() / pixels_per_point;
        let window = |h: f32| {
            format!(
                "(normal_geometry:(outer_position_pixels:None,scale_factor:{scale:?},inner_size_points:(x:720.0,y:{h:?})),fullscreen:false,maximized:false)"
            )
        };
        let settings: WindowSettings = ron::from_str(&window(height)).unwrap();
        assert!(is_valid(&settings, pixels_per_point), "rounded native minimum must record");
        assert!(!is_valid(&settings, scale), "zoom changes the native pixel minimum");
        let mut storage = TestStorage::default();
        storage.set_string(WINDOW_KEY, window(height));
        let mut memory = egui::Memory::default();
        memory.options.zoom_factor = zoom;
        eframe::set_value(&mut storage, "egui", &memory);
        assert!(WindowState::new(Some(&storage)).last_valid.is_some(), "saved zoom must restore the rounded size");
        storage.set_string(WINDOW_KEY, window(499.0));
        assert!(WindowState::new(Some(&storage)).last_valid.is_none(), "materially undersized stays invalid");
        assert!(decode(&window(0.0), zoom).is_none());
        assert!(decode(&window(height), f32::NAN).is_none());
    }

    #[test]
    fn a_valid_size_without_saved_coordinates_is_accepted() {
        let window =
            "(normal_geometry:(outer_position_pixels:None,scale_factor:1.0,inner_size_points:(x:1120.0,y:760.0)),fullscreen:false,maximized:false)";
        let mut storage = TestStorage::default();
        storage.set_string(WINDOW_KEY, window.to_owned());
        let state = WindowState::new(Some(&storage));
        assert!(state.last_valid.is_some());
    }

    #[test]
    fn stored_scale_and_position_must_be_finite_and_scale_positive() {
        let window = |scale: &str, position: &str| {
            format!(
                "(normal_geometry:(outer_position_pixels:{position},scale_factor:{scale},inner_size_points:(x:1120.0,y:760.0)),fullscreen:false,maximized:false)"
            )
        };
        assert!(decode(&window("1.0", "Some((x:-150.0,y:-80.0))"), 1.0).is_some());
        assert!(decode(&window("0.0", "None"), 1.0).is_none());
        assert!(decode(&window("-1.0", "None"), 1.0).is_none());
        assert!(decode(&window("1e-40", "Some((x:150.0,y:80.0))"), 1.0).is_none());
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let value = ron::to_string(&value).unwrap();
            assert!(decode(&window(&value, "None"), 1.0).is_none());
            assert!(decode(&window("1.0", &format!("Some((x:{value},y:1.0))")), 1.0).is_none());
            assert!(decode(&window("1.0", &format!("Some((x:1.0,y:{value}))")), 1.0).is_none());
        }
        assert!(!usable_scale(0.0));
        assert!(!usable_scale(f32::NAN));
        assert!(!usable_scale(f32::INFINITY));
    }

    #[test]
    fn ignores_invalid_geometry_already_in_storage() {
        let mut storage = TestStorage::default();
        storage.set_string(
            WINDOW_KEY,
            "(normal_geometry:(outer_position_pixels:None,scale_factor:1.0,inner_size_points:(x:0.0,y:0.0)),fullscreen:false,maximized:false)"
                .to_owned(),
        );
        let state = WindowState::new(Some(&storage));
        state.save(&mut storage);
        assert_eq!(storage.get_string(WINDOW_KEY), None);
    }

    #[test]
    fn saved_good_geometry_replaces_a_minimized_snapshot() {
        let mut storage = TestStorage::default();
        let last_valid = "(normal_geometry:(outer_position_pixels:Some((x:150.0,y:80.0)),scale_factor:1.0,inner_size_points:(x:1120.0,y:760.0)),fullscreen:false,maximized:false)";
        storage.set_string(WINDOW_KEY, last_valid.to_owned());
        let state = WindowState::new(Some(&storage));
        // Simulate what eframe did just before calling App::save.
        storage.set_string(WINDOW_KEY, "(inner_size_points:Some((x:0.0,y:0.0)))".to_owned());
        state.save(&mut storage);
        let saved = storage.get_string(WINDOW_KEY).and_then(|s| ron::from_str::<WindowSettings>(&s).ok());
        assert_eq!(saved.map(|s| s.inner_size_points()), Some(egui::vec2(1120.0, 760.0)));
    }

    #[test]
    fn no_valid_geometry_removes_minimized_snapshot() {
        let mut storage = TestStorage::default();
        let state = WindowState::new(None);
        storage.set_string(WINDOW_KEY, "(inner_size_points:Some((x:0.0,y:0.0)))".to_owned());
        state.save(&mut storage);
        assert_eq!(storage.get_string(WINDOW_KEY), None);
    }

    #[test]
    fn hidden_or_minimized_frames_do_not_replace_normal_geometry() {
        assert!(can_record(true, Some(false), Some(true), false, false));
        assert!(!can_record(false, Some(false), Some(true), false, true));
        assert!(!can_record(true, Some(true), Some(true), false, true));
        assert!(!can_record(true, Some(false), Some(false), false, true));
        assert!(!can_record(true, Some(false), Some(true), true, false));
        assert!(can_record(true, Some(false), Some(true), true, true));
    }

    #[test]
    fn expanded_window_keeps_normal_geometry_and_window_flags() {
        for (fullscreen, maximized) in [(true, false), (false, true)] {
            let window = format!(
                "(normal_geometry:(outer_position_pixels:Some((x:-150.0,y:80.0)),scale_factor:1.0,inner_size_points:(x:1120.0,y:760.0)),fullscreen:{fullscreen},maximized:{maximized})"
            );
            let mut storage = TestStorage::default();
            storage.set_string(WINDOW_KEY, window);
            let state = WindowState::new(Some(&storage));
            storage.set_string(WINDOW_KEY, "invalid minimized snapshot".into());
            state.save(&mut storage);
            let saved = storage.get_string(WINDOW_KEY).unwrap();
            let settings: WindowSettings = ron::from_str(&saved).unwrap();
            assert_eq!(settings.inner_size_points(), egui::vec2(1120.0, 760.0));
            assert!(saved.contains(&format!("fullscreen:{fullscreen}")));
            assert!(saved.contains(&format!("maximized:{maximized}")));
            assert!(saved.contains("-150"));
        }
    }
}
