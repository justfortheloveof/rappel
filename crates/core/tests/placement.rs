use rappel_core::{CursorMonitor, Point, Size, WorkArea, placement};

const WORK_AREA: WorkArea = WorkArea {
    left: 0.0,
    top: 0.0,
    right: 1920.0,
    bottom: 1032.0,
};

const WINDOW: Size = Size {
    width: 800.0,
    height: 600.0,
};

#[test]
fn a_cursor_monitor_is_a_work_area_with_a_scale_factor() {
    let monitor = CursorMonitor {
        work_area: WORK_AREA,
        scale_factor: 1.5,
    };
    assert_eq!(monitor.work_area, WORK_AREA);
    assert_eq!(monitor.scale_factor, 1.5);
}

#[test]
fn a_window_is_centered_in_the_work_area() {
    let point = placement(WORK_AREA, WINDOW);
    assert_eq!(point, Point { x: 560.0, y: 216.0 });
}

#[test]
fn a_window_larger_than_the_work_area_is_centered_anyway_with_a_negative_top_left() {
    let point = placement(
        WORK_AREA,
        Size {
            width: 2400.0,
            height: 1200.0,
        },
    );
    assert_eq!(
        point,
        Point {
            x: -240.0,
            y: -84.0
        }
    );
}

#[test]
fn a_non_integer_work_area_center_stays_fractional() {
    let work_area = WorkArea {
        left: 0.0,
        top: 0.0,
        right: 1001.0,
        bottom: 751.0,
    };
    let point = placement(work_area, WINDOW);
    assert_eq!(point, Point { x: 100.5, y: 75.5 });
}

#[test]
fn a_zero_size_lands_on_the_work_area_center() {
    let point = placement(
        WORK_AREA,
        Size {
            width: 0.0,
            height: 0.0,
        },
    );
    assert_eq!(point, Point { x: 960.0, y: 516.0 });
}
