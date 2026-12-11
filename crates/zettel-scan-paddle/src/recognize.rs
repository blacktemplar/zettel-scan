//! Text line recognition: the line's image, the model's input, and the text from its output (as
//! PaddleOCR's `CTCLabelDecode`).

use image::{Rgb, RgbImage, imageops};
use rten_imageproc::PointF;
use rten_tensor::{NdTensor, NdTensorView};

use crate::detect::Quad;

/// The model's input height.
const HEIGHT: u32 = 48;

/// The model's input is at least this wide; a shorter line is padded.
const MIN_WIDTH: u32 = 320;

/// A line image at least this many times as high as wide is turned a quarter counter-clockwise:
/// it is a line printed vertically.
const VERTICAL_RATIO: f32 = 1.5;

/// The pixels of `image` inside `quad`, straightened into a rectangle as wide and high as the
/// quad's longer edges (clamped to the image's edge outside it).
pub(crate) fn line_image(image: &RgbImage, quad: &Quad) -> RgbImage {
    let width = (quad.width() as u32).max(1);
    let height = (quad.height() as u32).max(1);
    let across = vector(quad.top_left, quad.top_right);
    let down = vector(quad.top_left, quad.bottom_left);
    let line = RgbImage::from_fn(width, height, |x, y| {
        let u = (x as f32 + 0.5) / width as f32;
        let v = (y as f32 + 0.5) / height as f32;
        sample(
            image,
            quad.top_left.x + u * across.0 + v * down.0 - 0.5,
            quad.top_left.y + u * across.1 + v * down.1 - 0.5,
        )
    });
    if height as f32 >= VERTICAL_RATIO * width as f32 {
        imageops::rotate270(&line)
    } else {
        line
    }
}

fn vector(from: PointF, to: PointF) -> (f32, f32) {
    (to.x - from.x, to.y - from.y)
}

/// The bilinear interpolation of `image` at `(x, y)` (pixel centers at integers), clamped to the
/// image's edge.
fn sample(image: &RgbImage, x: f32, y: f32) -> Rgb<u8> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Rgb([0, 0, 0]);
    }
    let x = x.clamp(0.0, (width - 1) as f32);
    let y = y.clamp(0.0, (height - 1) as f32);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let pixel = |x, y| image.get_pixel(x, y).0.map(f32::from);
    let (a, b, c, d) = (pixel(x0, y0), pixel(x1, y0), pixel(x0, y1), pixel(x1, y1));
    Rgb(std::array::from_fn(|i| {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bottom = c[i] + (d[i] - c[i]) * fx;
        (top + (bottom - top) * fy).round() as u8
    }))
}

/// The model input of the line image `line`: resized to [`HEIGHT`] keeping its aspect ratio,
/// padded on the right to at least [`MIN_WIDTH`]; BGR, scaled to -1..1 (padding 0); shape
/// `[1, 3, HEIGHT, W]`.
pub(crate) fn input(line: &RgbImage) -> NdTensor<f32, 4> {
    let (width, height) = line.dimensions();
    let resized_width =
        ((HEIGHT as f32 * width as f32 / height.max(1) as f32).ceil() as u32).max(1);
    let resized = imageops::resize(line, resized_width, HEIGHT, imageops::FilterType::Triangle);
    let input_width = resized_width.max(MIN_WIDTH);
    NdTensor::from_fn(
        [1, 3, HEIGHT as usize, input_width as usize],
        |[_, c, y, x]| {
            if x as u32 >= resized_width {
                return 0.0;
            }
            // BGR: the channel order the model was trained on.
            let value = resized.get_pixel(x as u32, y as u32).0[2 - c];
            f32::from(value) / 127.5 - 1.0
        },
    )
}

/// The text of the model's output `probabilities` (`[T, C]`: per position, the probability of
/// each class) and its confidence, the mean probability of its characters; `None` if it has no
/// character.
///
/// Class 0 is the blank, classes `1..=alphabet.len()` the alphabet's characters, any further
/// class a space. Per position the likeliest class is taken; repeats of a class without a blank
/// between are one character.
pub(crate) fn decode(
    probabilities: NdTensorView<f32, 2>,
    alphabet: &[String],
) -> Option<(String, f32)> {
    let mut text = String::new();
    let (mut sum, mut count) = (0.0, 0usize);
    let mut previous = None;
    for position in probabilities.axis_iter(0) {
        let Some((class, probability)) = position
            .iter()
            .copied()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
        else {
            continue;
        };
        if class != 0 && previous != Some(class) {
            text.push_str(alphabet.get(class - 1).map_or(" ", String::as_str));
            sum += probability;
            count += 1;
        }
        previous = Some(class);
    }
    (count > 0).then(|| (text, sum / count as f32))
}

#[cfg(test)]
mod tests;
