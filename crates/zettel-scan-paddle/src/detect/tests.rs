use super::*;

fn point(x: f32, y: f32) -> PointF {
    PointF::from_yx(y, x)
}

/// Builds a probability map of `width` × `height`, 0 by default.
struct MapBuilder(NdTensor<f32, 2>);

impl MapBuilder {
    fn new(width: usize, height: usize) -> Self {
        MapBuilder(NdTensor::zeros([height, width]))
    }

    /// Sets the rectangle from `(x, y)`, `width` × `height`, to `probability`.
    fn rect(mut self, x: usize, y: usize, width: usize, height: usize, probability: f32) -> Self {
        for row in y..y + height {
            for column in x..x + width {
                self.0[[row, column]] = probability;
            }
        }
        self
    }
}

#[test]
fn orders_the_corners_clockwise_from_the_top_left() {
    let quad = Quad::from_corners([
        point(10.0, 5.0),
        point(0.0, 5.0),
        point(10.0, 0.0),
        point(0.0, 0.0),
    ]);

    assert_eq!(
        quad,
        Quad {
            top_left: point(0.0, 0.0),
            top_right: point(10.0, 0.0),
            bottom_right: point(10.0, 5.0),
            bottom_left: point(0.0, 5.0),
        }
    );
    assert_eq!((quad.width(), quad.height()), (10.0, 5.0));
    assert_eq!(quad.bounds(), (0.0, 0.0, 10.0, 5.0));
}

#[test]
fn input_is_bgr_scaled_to_minus_one_to_one_in_sides_of_multiples_of_32() {
    let image = RgbImage::from_pixel(100, 50, image::Rgb([255, 0, 127]));

    let input = input(&image, 2000);

    // 100 × 50 rounds to 96 × 64.
    assert_eq!(input.shape(), [1, 3, 64, 96]);
    let pixel: Vec<f32> = (0..3).map(|c| input[[0, c, 10, 10]]).collect();
    assert!((pixel[0] - -0.0039).abs() < 0.001, "{pixel:?}");
    assert_eq!(pixel[1..], [-1.0, 1.0]);
}

#[test]
fn input_is_scaled_down_to_the_longer_side() {
    let image = RgbImage::new(4000, 3000);

    assert_eq!(input(&image, 2000).shape(), [1, 3, 1504, 2016]);
}

#[test]
fn finds_each_line_grown_by_the_unclip_distance() {
    let map = MapBuilder::new(200, 100)
        .rect(20, 10, 100, 10, 0.9)
        .rect(20, 40, 60, 10, 0.9)
        .0;

    let mut found = boxes(map.view(), 400, 200);
    found.sort_by(|a, b| a.top_left.y.total_cmp(&b.top_left.y));

    assert_eq!(found.len(), 2);
    // About 100 × 10 (as the contour runs through the pixel centers, a bit less), grown by
    // area × 1.6 / perimeter ≈ 7 on each side, then scaled by 2.
    let (left, top, right, bottom) = found[0].bounds();
    for (value, expected) in [(left, 26.0), (top, 6.0), (right, 252.0), (bottom, 52.0)] {
        assert!((value - expected).abs() <= 4.0, "{:?}", found[0].bounds());
    }
}

#[test]
fn keeps_lines_close_above_each_other_apart() {
    let map = MapBuilder::new(200, 100)
        .rect(20, 10, 100, 8, 0.9)
        .rect(20, 20, 100, 8, 0.9)
        .0;

    assert_eq!(boxes(map.view(), 200, 100).len(), 2);
}

#[test]
fn drops_faint_and_tiny_regions() {
    let map = MapBuilder::new(200, 100)
        .rect(20, 10, 100, 10, 0.4)
        .rect(20, 50, 2, 2, 0.9)
        .0;

    assert_eq!(boxes(map.view(), 200, 100), []);
}
