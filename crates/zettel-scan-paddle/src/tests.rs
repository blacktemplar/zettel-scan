use rten_imageproc::PointF;

use super::*;

/// The quad of an axis-aligned box.
fn rect(left: f32, top: f32, right: f32, bottom: f32) -> Quad {
    let point = |x, y| PointF::from_yx(y, x);
    Quad {
        top_left: point(left, top),
        top_right: point(right, top),
        bottom_right: point(right, bottom),
        bottom_left: point(left, bottom),
    }
}

#[test]
fn lines_run_across_if_most_area_is_in_wide_boxes() {
    let wide = rect(0.0, 0.0, 100.0, 10.0);
    let tall = rect(0.0, 0.0, 10.0, 40.0);

    assert!(runs_across(&[wide, tall]));
    assert!(!runs_across(&[wide, tall, tall, tall]));
    assert!(runs_across(&[]));
}

#[test]
fn scales_down_to_the_longer_side_only() {
    assert_eq!(
        scale_down(&RgbImage::new(400, 300), 200).dimensions(),
        (200, 150)
    );
    assert_eq!(
        scale_down(&RgbImage::new(40, 30), 200).dimensions(),
        (40, 30)
    );
}
