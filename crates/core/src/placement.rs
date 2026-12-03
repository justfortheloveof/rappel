//! The placement rule: where a window opens, in unit-agnostic terms.

/// A **Work area**: the portion of a monitor not covered by the taskbar, in the
/// virtual-screen coordinate space, in any unit.
// `f64` is not `Eq`, so the derives stop at `PartialEq`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkArea {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// The **Cursor monitor**: the work area of the monitor that contains the mouse
/// cursor, with that monitor's scale factor (96 DPI = 1.0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CursorMonitor {
    pub work_area: WorkArea,
    pub scale_factor: f64,
}

/// A 2-D extent in any unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

/// A point in the virtual-screen coordinate space, in any unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// The **Placement**: the top-left of a window of `size` centered in `work_area`.
/// Both arguments and the result are in the same unit. There is no clamping:
/// a window larger than the work area is centered anyway.
pub fn placement(work_area: WorkArea, size: Size) -> Point {
    let center = Point {
        x: (work_area.left + work_area.right) / 2.0,
        y: (work_area.top + work_area.bottom) / 2.0,
    };
    Point {
        x: center.x - size.width / 2.0,
        y: center.y - size.height / 2.0,
    }
}
