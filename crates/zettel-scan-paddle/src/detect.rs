//! Text line detection: the model's input, and the line boxes from its probability map (as
//! PaddleOCR's `DBPostProcess`).

use image::{RgbImage, imageops};
use rten_imageproc::{
    BoundingRect, PointF, RetrievalMode, RotatedRect, find_contours, min_area_rect,
};
use rten_tensor::{NdTensor, NdTensorView, prelude::*};

/// A pixel is text if the model gives it more than this probability.
const THRESHOLD: f32 = 0.3;

/// A box is kept if the mean probability inside it is at least this.
const BOX_THRESHOLD: f32 = 0.5;

/// Boxes are grown by their area times this, divided by their perimeter, on each side: the model
/// marks a line's core only.
const UNCLIP_RATIO: f32 = 1.6;

/// Boxes with a side shorter than this many pixels of the probability map are noise.
const MIN_SIDE: f32 = 3.0;

/// The model's input sides are multiples of this.
const SIDE_MULTIPLE: u32 = 32;

/// A quadrilateral in image coordinates, its corners clockwise from the top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Quad {
    pub(crate) top_left: PointF,
    pub(crate) top_right: PointF,
    pub(crate) bottom_right: PointF,
    pub(crate) bottom_left: PointF,
}

impl Quad {
    /// The quad of `corners` in any order: the two leftmost are the left corners, the upper of
    /// each pair the top one.
    pub(crate) fn from_corners(mut corners: [PointF; 4]) -> Self {
        corners.sort_by(|a, b| a.x.total_cmp(&b.x));
        let [a, b, c, d] = corners;
        let (top_left, bottom_left) = if a.y <= b.y { (a, b) } else { (b, a) };
        let (top_right, bottom_right) = if c.y <= d.y { (c, d) } else { (d, c) };
        Quad {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }

    /// The length of the longer of the top and bottom edges.
    pub(crate) fn width(&self) -> f32 {
        distance(self.top_left, self.top_right).max(distance(self.bottom_left, self.bottom_right))
    }

    /// The length of the longer of the left and right edges.
    pub(crate) fn height(&self) -> f32 {
        distance(self.top_left, self.bottom_left).max(distance(self.top_right, self.bottom_right))
    }

    /// The axis-aligned bounding box: left, top, right, bottom.
    pub(crate) fn bounds(&self) -> (f32, f32, f32, f32) {
        let corners = [
            self.top_left,
            self.top_right,
            self.bottom_right,
            self.bottom_left,
        ];
        let fold = |f: fn(f32, f32) -> f32, coordinate: fn(&PointF) -> f32, start: f32| {
            corners.iter().map(coordinate).fold(start, f)
        };
        (
            fold(f32::min, |p| p.x, f32::INFINITY),
            fold(f32::min, |p| p.y, f32::INFINITY),
            fold(f32::max, |p| p.x, f32::NEG_INFINITY),
            fold(f32::max, |p| p.y, f32::NEG_INFINITY),
        )
    }
}

fn distance(a: PointF, b: PointF) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// The model input of `image`: resized so that its longer side is at most `max_side`, both sides
/// rounded to multiples of [`SIDE_MULTIPLE`]; BGR, scaled to -1..1; shape `[1, 3, H, W]`.
pub(crate) fn input(image: &RgbImage, max_side: u32) -> NdTensor<f32, 4> {
    let (width, height) = image.dimensions();
    let scale = (max_side as f32 / width.max(height).max(1) as f32).min(1.0);
    let side = |length: u32| {
        let rounded = (length as f32 * scale / SIDE_MULTIPLE as f32).round() as u32;
        rounded.max(1) * SIDE_MULTIPLE
    };
    let resized = imageops::resize(
        image,
        side(width),
        side(height),
        imageops::FilterType::Triangle,
    );
    let (width, height) = resized.dimensions();
    NdTensor::from_fn([1, 3, height as usize, width as usize], |[_, c, y, x]| {
        // BGR: the channel order the model was trained on.
        let value = resized.get_pixel(x as u32, y as u32).0[2 - c];
        f32::from(value) / 127.5 - 1.0
    })
}

/// The line boxes in `probabilities` (the model's output, `[H, W]`), in the coordinates of an
/// image of `width` × `height` pixels.
pub(crate) fn boxes(probabilities: NdTensorView<f32, 2>, width: u32, height: u32) -> Vec<Quad> {
    let [map_height, map_width] = probabilities.shape();
    if map_height == 0 || map_width == 0 {
        return Vec::new();
    }
    let mask = dilate(&probabilities.map(|&p| p > THRESHOLD));
    let scale_x = width as f32 / map_width as f32;
    let scale_y = height as f32 / map_height as f32;
    find_contours(mask.view(), RetrievalMode::External)
        .iter()
        .filter_map(|contour| {
            let points: Vec<PointF> = contour.iter().map(|point| point.to_f32()).collect();
            let rect = min_area_rect(&points)?;
            if rect.width().min(rect.height()) < MIN_SIDE
                || mean_inside(probabilities, &rect) < BOX_THRESHOLD
            {
                return None;
            }
            let rect = unclip(&rect);
            if rect.width().min(rect.height()) < MIN_SIDE + 2.0 {
                return None;
            }
            let corners = rect.corners().map(|corner| {
                PointF::from_yx(
                    (corner.y * scale_y).round().clamp(0.0, height as f32),
                    (corner.x * scale_x).round().clamp(0.0, width as f32),
                )
            });
            let quad = Quad::from_corners(corners);
            (quad.width() > 3.0 && quad.height() > 3.0).then_some(quad)
        })
        .collect()
}

/// `mask` with each true pixel also setting the pixels right of and below it.
fn dilate(mask: &NdTensor<bool, 2>) -> NdTensor<bool, 2> {
    let [height, width] = mask.shape();
    NdTensor::from_fn([height, width], |[y, x]| {
        let at = |y: Option<usize>, x: Option<usize>| match (y, x) {
            (Some(y), Some(x)) => mask[[y, x]],
            _ => false,
        };
        at(Some(y), Some(x))
            || at(Some(y), x.checked_sub(1))
            || at(y.checked_sub(1), Some(x))
            || at(y.checked_sub(1), x.checked_sub(1))
    })
}

/// The mean of `probabilities` over the pixels whose centers lie in `rect`; 0 if none.
fn mean_inside(probabilities: NdTensorView<f32, 2>, rect: &RotatedRect) -> f32 {
    let [height, width] = probabilities.shape();
    let bounds = rect.bounding_rect();
    let range = |low: f32, high: f32, length: usize| {
        let clamp = |value: f32| (value.max(0.0) as usize).min(length);
        clamp(low.floor())..clamp(high.ceil() + 1.0)
    };
    let (mut sum, mut count) = (0.0, 0usize);
    for y in range(bounds.top(), bounds.bottom(), height) {
        for x in range(bounds.left(), bounds.right(), width) {
            if rect.contains(PointF::from_yx(y as f32, x as f32)) {
                sum += probabilities[[y, x]];
                count += 1;
            }
        }
    }
    if count == 0 { 0.0 } else { sum / count as f32 }
}

/// `rect` grown by its area times [`UNCLIP_RATIO`] divided by its perimeter on each side.
fn unclip(rect: &RotatedRect) -> RotatedRect {
    let perimeter = 2.0 * (rect.width() + rect.height());
    let grow = if perimeter > 0.0 {
        rect.area() * UNCLIP_RATIO / perimeter
    } else {
        0.0
    };
    rect.expanded(2.0 * grow, 2.0 * grow)
}

#[cfg(test)]
mod tests;
