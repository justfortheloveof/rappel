//! Conversions between native logical window pixels and egui viewport units.
//!
//! Window size is persisted in native logical pixels: device-independent
//! window pixels before Interface Scale, scaled by the OS display scale.
//! egui viewport geometry is in points, which include Interface Scale, while
//! placement work areas are in the target monitor's physical pixels.

use eframe::egui;
use rappel_core::{Point, Size, WindowSize};

/// The frame's conversion factors between logical, point and physical units.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ViewportUnits {
    zoom_factor: f32,
    pixels_per_point: f32,
}

impl ViewportUnits {
    pub(crate) fn new(zoom_factor: f32, pixels_per_point: f32) -> Self {
        Self {
            zoom_factor,
            pixels_per_point,
        }
    }

    pub(crate) fn from_context(ctx: &egui::Context) -> Self {
        Self::new(ctx.zoom_factor(), ctx.pixels_per_point())
    }

    /// The viewport's native display scale with Interface Scale zoom removed.
    pub(crate) fn native_scale(&self) -> f64 {
        f64::from(self.pixels_per_point) / f64::from(self.zoom_factor)
    }

    /// Converts a native logical pixel extent to egui viewport points.
    pub(crate) fn points_from_logical_pixels(&self, [width, height]: [f32; 2]) -> [f32; 2] {
        [width / self.zoom_factor, height / self.zoom_factor]
    }

    /// Converts an egui viewport-point extent to native logical pixels.
    pub(crate) fn logical_pixels_from_points(&self, [width, height]: [f32; 2]) -> [f32; 2] {
        [width * self.zoom_factor, height * self.zoom_factor]
    }

    /// Converts a canonical window size to the viewport points of `InnerSize`.
    pub(crate) fn inner_size_points(&self, size: WindowSize) -> egui::Vec2 {
        let [width, height] =
            self.points_from_logical_pixels([size.width as f32, size.height as f32]);
        egui::vec2(width, height)
    }

    /// Predicts a target monitor's physical extent from a viewport-point extent.
    pub(crate) fn target_physical_size(&self, points: [f32; 2], target_monitor_scale: f64) -> Size {
        let [width, height] = self.logical_pixels_from_points(points);
        Size {
            width: f64::from(width) * target_monitor_scale,
            height: f64::from(height) * target_monitor_scale,
        }
    }

    /// Converts a physical point to `OuterPosition` viewport points. The
    /// backend multiplies by the same `pixels_per_point`, so the division
    /// cancels and the OS receives the physical-pixel target.
    pub(crate) fn outer_position_from_physical(&self, point: Point) -> egui::Pos2 {
        let pixels_per_point = f64::from(self.pixels_per_point);
        egui::pos2(
            (point.x / pixels_per_point) as f32,
            (point.y / pixels_per_point) as f32,
        )
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui;
    use rappel_core::{Point, Size, WindowSize};

    use super::ViewportUnits;

    #[test]
    fn native_scale_removes_the_interface_scale_zoom() {
        let units = ViewportUnits::new(1.5, 2.25);

        assert!((units.native_scale() - 1.5).abs() < 1e-6);
    }

    #[test]
    fn native_logical_pixels_convert_to_points_and_back_at_150_percent_interface_scale() {
        let units = ViewportUnits::new(1.5, 2.25);

        assert_eq!(
            units.points_from_logical_pixels([1200.0, 900.0]),
            [800.0, 600.0]
        );
        assert_eq!(
            units.logical_pixels_from_points([800.0, 600.0]),
            [1200.0, 900.0]
        );
    }

    #[test]
    fn logical_pixels_round_trip_through_points_at_125_percent_interface_scale() {
        let units = ViewportUnits::new(1.25, 1.25);
        let points = units.points_from_logical_pixels([1000.0, 750.0]);

        assert_eq!(points, [800.0, 600.0]);
        assert_eq!(units.logical_pixels_from_points(points), [1000.0, 750.0]);
    }

    #[test]
    fn a_window_size_becomes_inner_size_viewport_points() {
        let units = ViewportUnits::new(1.5, 2.25);

        assert_eq!(
            units.inner_size_points(WindowSize {
                width: 1200,
                height: 900,
            }),
            egui::vec2(800.0, 600.0)
        );
    }

    #[test]
    fn target_physical_size_uses_interface_scale_and_the_target_monitors_scale() {
        let units = ViewportUnits::new(1.5, 2.25);

        assert_eq!(
            units.target_physical_size([800.0, 600.0], 1.0),
            Size {
                width: 1200.0,
                height: 900.0,
            }
        );
        assert_eq!(
            units.target_physical_size([800.0, 600.0], 1.5),
            Size {
                width: 1800.0,
                height: 1350.0,
            }
        );
        assert_eq!(
            units.target_physical_size([800.0, 600.0], 2.0),
            Size {
                width: 2400.0,
                height: 1800.0,
            }
        );
    }

    #[test]
    fn a_physical_point_becomes_outer_position_points() {
        let units = ViewportUnits::new(1.5, 2.25);

        assert_eq!(
            units.outer_position_from_physical(Point { x: 675.0, y: 585.0 }),
            egui::pos2(300.0, 260.0)
        );
    }

    #[test]
    fn placement_units_compose_at_non_100_percent_interface_scale_and_native_scale() {
        let units = ViewportUnits::new(1.5, 2.25);
        let physical_size = units.target_physical_size([800.0, 600.0], 1.5);
        let physical_top_left = Point {
            x: (3600.0 - physical_size.width) / 2.0,
            y: (2700.0 - physical_size.height) / 2.0,
        };

        assert_eq!(
            physical_size,
            Size {
                width: 1800.0,
                height: 1350.0,
            }
        );
        assert_eq!(
            units.outer_position_from_physical(physical_top_left),
            egui::pos2(400.0, 300.0)
        );
    }
}
