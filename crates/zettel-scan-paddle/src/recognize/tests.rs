use image::Rgb;
use rten_tensor::{NdTensor, prelude::*};

use super::*;

fn point(x: f32, y: f32) -> PointF {
    PointF::from_yx(y, x)
}

fn quad(left: f32, top: f32, right: f32, bottom: f32) -> Quad {
    Quad {
        top_left: point(left, top),
        top_right: point(right, top),
        bottom_right: point(right, bottom),
        bottom_left: point(left, bottom),
    }
}

/// An image whose pixel `(x, y)` is `(x, y, 0)`.
fn gradient(width: u32, height: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, y| Rgb([x as u8, y as u8, 0]))
}

#[test]
fn cuts_out_an_axis_aligned_line_exactly() {
    let line = line_image(&gradient(50, 50), &quad(10.0, 20.0, 30.0, 25.0));

    assert_eq!(line.dimensions(), (20, 5));
    assert_eq!(line.get_pixel(0, 0), &Rgb([10, 20, 0]));
    assert_eq!(line.get_pixel(19, 4), &Rgb([29, 24, 0]));
}

#[test]
fn turns_a_vertical_line_a_quarter_counter_clockwise() {
    let line = line_image(&gradient(50, 50), &quad(10.0, 10.0, 15.0, 40.0));

    assert_eq!(line.dimensions(), (30, 5));
    // The top right corner of the cut goes to the top left.
    assert_eq!(line.get_pixel(0, 0), &Rgb([14, 10, 0]));
}

#[test]
fn input_is_48_high_and_at_least_320_wide_padded_with_zeros() {
    let line = RgbImage::from_pixel(96, 24, Rgb([255, 255, 255]));

    let input = input(&line);

    assert_eq!(input.shape(), [1, 3, 48, 320]);
    assert_eq!(input[[0, 0, 10, 191]], 1.0);
    assert_eq!(input[[0, 0, 10, 192]], 0.0);
}

#[test]
fn input_of_a_long_line_is_as_wide_as_it_scales() {
    let line = RgbImage::new(1000, 24);

    assert_eq!(input(&line).shape(), [1, 3, 48, 2000]);
}

/// Model output of one position per entry of `classes`, each the likeliest with `probability`.
fn output(classes: &[(usize, f32)], class_count: usize) -> NdTensor<f32, 2> {
    NdTensor::from_fn([classes.len(), class_count], |[position, class]| {
        let (likeliest, probability) = classes[position];
        if class == likeliest {
            probability
        } else {
            (1.0 - probability) / class_count as f32
        }
    })
}

#[test]
fn decodes_without_blanks_and_repeats() {
    let alphabet = ["a".to_owned(), "b".to_owned()];
    // a a _ a b _ (space) b
    let probabilities = output(
        &[
            (1, 0.9),
            (1, 0.9),
            (0, 0.9),
            (1, 0.8),
            (2, 0.6),
            (0, 0.9),
            (3, 0.9),
            (2, 0.9),
        ],
        4,
    );

    let (text, confidence) = decode(probabilities.view(), &alphabet).unwrap();

    assert_eq!(text, "aab b");
    assert!((confidence - (0.9 + 0.8 + 0.6 + 0.9 + 0.9) / 5.0).abs() < 1e-6);
}

#[test]
fn decodes_only_blanks_to_nothing() {
    let probabilities = output(&[(0, 0.9), (0, 0.9)], 3);

    assert_eq!(decode(probabilities.view(), &["a".to_owned()]), None);
}
