//! Finds the receipt in a photo: the largest bright, colourless region.

use image::{GrayImage, Luma, RgbImage, imageops};

/// The photo is searched at this length of its longer side.
const SEARCH_SIDE: u32 = 600;

/// A pixel is paper if its saturation (0–255) is below this, and its brightness above the
/// photo's Otsu threshold.
const MAX_SATURATION: u8 = 60;

/// The mask is closed, then opened, with a square of this many pixels a side (at
/// [`SEARCH_SIDE`]): closing fills the print, opening cuts thin bridges to the background.
const MORPHOLOGY_SIDE: u32 = 7;

/// A region smaller than this share of the photo is no receipt.
const MIN_SHARE: f32 = 0.05;

/// The region is padded by this share of the photo's longer side on each side.
const PADDING: f32 = 0.02;

/// A rectangle of pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Region {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The part of `image` holding the receipt, padded: the bounding box of the largest bright,
/// colourless connected region; `None` if there is none of at least [`MIN_SHARE`] of the image.
///
/// Where the paper touches a bright wall or table, the two are one region, and the result is
/// most of the photo.
pub(crate) fn region(image: &RgbImage) -> Option<Region> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let scale = (SEARCH_SIDE as f32 / width.max(height) as f32).min(1.0);
    let small = imageops::thumbnail(
        image,
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    );
    let mask = paper_mask(&small);
    let mask = open(&close(&mask, MORPHOLOGY_SIDE), MORPHOLOGY_SIDE);
    let (found, area) = largest_component(&mask)?;
    if (area as f32) < MIN_SHARE * (mask.width() * mask.height()) as f32 {
        return None;
    }
    let pad = PADDING * width.max(height) as f32;
    let to_image = |value: u32, padding: f32, limit: u32| {
        ((value as f32 / scale + padding).round().max(0.0) as u32).min(limit)
    };
    let x = to_image(found.x, -pad, width);
    let y = to_image(found.y, -pad, height);
    let right = to_image(found.x + found.width, pad, width);
    let bottom = to_image(found.y + found.height, pad, height);
    Some(Region {
        x,
        y,
        width: right.saturating_sub(x),
        height: bottom.saturating_sub(y),
    })
}

/// 255 where `image` is bright (above its Otsu threshold) and colourless, else 0.
fn paper_mask(image: &RgbImage) -> GrayImage {
    let value = |pixel: &image::Rgb<u8>| pixel.0.iter().copied().max().unwrap_or(0);
    let mut histogram = [0u32; 256];
    for pixel in image.pixels() {
        histogram[usize::from(value(pixel))] += 1;
    }
    let threshold = otsu(&histogram);
    GrayImage::from_fn(image.width(), image.height(), |x, y| {
        let pixel = image.get_pixel(x, y);
        let max = value(pixel);
        let min = pixel.0.iter().copied().min().unwrap_or(0);
        // The saturation of HSV, scaled to 0–255.
        let saturation = if max == 0 {
            0
        } else {
            u32::from(max - min) * 255 / u32::from(max)
        };
        let is_paper = max > threshold && saturation < u32::from(MAX_SATURATION);
        Luma([if is_paper { 255 } else { 0 }])
    })
}

/// The threshold (Otsu's method) that best splits `histogram` into two classes: values above it
/// are the bright class.
fn otsu(histogram: &[u32; 256]) -> u8 {
    let total: f64 = histogram.iter().map(|&count| f64::from(count)).sum();
    let sum: f64 = (0..=255u8)
        .map(|value| f64::from(value) * f64::from(histogram[usize::from(value)]))
        .sum();
    let (mut best, mut best_variance) = (0u8, -1.0);
    let (mut dark_count, mut dark_sum) = (0.0, 0.0);
    for value in 0..=255u8 {
        dark_count += f64::from(histogram[usize::from(value)]);
        dark_sum += f64::from(value) * f64::from(histogram[usize::from(value)]);
        let bright_count = total - dark_count;
        if dark_count == 0.0 || bright_count == 0.0 {
            continue;
        }
        let difference = dark_sum / dark_count - (sum - dark_sum) / bright_count;
        let variance = dark_count * bright_count * difference * difference;
        if variance > best_variance {
            (best, best_variance) = (value, variance);
        }
    }
    best
}

/// `mask` dilated, then eroded, with a square of `side` pixels.
fn close(mask: &GrayImage, side: u32) -> GrayImage {
    erode(&dilate(mask, side), side)
}

/// `mask` eroded, then dilated, with a square of `side` pixels.
fn open(mask: &GrayImage, side: u32) -> GrayImage {
    dilate(&erode(mask, side), side)
}

/// Each pixel the maximum of the square of `side` pixels around it (within the image).
fn dilate(mask: &GrayImage, side: u32) -> GrayImage {
    filter(mask, side, u8::max)
}

/// Each pixel the minimum of the square of `side` pixels around it (within the image).
fn erode(mask: &GrayImage, side: u32) -> GrayImage {
    filter(mask, side, u8::min)
}

/// Combines each pixel's square of `side` pixels (within the image) with `combine`, row-wise
/// then column-wise.
fn filter(mask: &GrayImage, side: u32, combine: fn(u8, u8) -> u8) -> GrayImage {
    let (width, height) = mask.dimensions();
    let radius = side / 2;
    let along = |get: &dyn Fn(u32) -> u8, at: u32, length: u32| {
        (at.saturating_sub(radius)..=(at + radius).min(length - 1))
            .map(get)
            .reduce(combine)
            .unwrap_or(0)
    };
    let rows = GrayImage::from_fn(width, height, |x, y| {
        Luma([along(&|i| mask.get_pixel(i, y).0[0], x, width)])
    });
    GrayImage::from_fn(width, height, |x, y| {
        Luma([along(&|i| rows.get_pixel(x, i).0[0], y, height)])
    })
}

/// The bounding box and area (in pixels) of the largest 8-connected region of nonzero pixels of
/// `mask`; `None` if there is none.
fn largest_component(mask: &GrayImage) -> Option<(Region, u32)> {
    let (width, height) = mask.dimensions();
    let mut seen = vec![false; (width * height) as usize];
    let index = |x: u32, y: u32| (y * width + x) as usize;
    let mut best: Option<(Region, u32)> = None;
    let mut stack = Vec::new();
    for start_y in 0..height {
        for start_x in 0..width {
            if seen[index(start_x, start_y)] || mask.get_pixel(start_x, start_y).0[0] == 0 {
                continue;
            }
            seen[index(start_x, start_y)] = true;
            stack.push((start_x, start_y));
            let (mut left, mut top, mut right, mut bottom) = (start_x, start_y, start_x, start_y);
            let mut area = 0;
            while let Some((x, y)) = stack.pop() {
                area += 1;
                (left, top) = (left.min(x), top.min(y));
                (right, bottom) = (right.max(x), bottom.max(y));
                for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                    for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                        if !seen[index(nx, ny)] && mask.get_pixel(nx, ny).0[0] != 0 {
                            seen[index(nx, ny)] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            if best.is_none_or(|(_, best_area)| area > best_area) {
                let region = Region {
                    x: left,
                    y: top,
                    width: right - left + 1,
                    height: bottom - top + 1,
                };
                best = Some((region, area));
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::*;

    /// A photo of `width` × `height` pixels of wood (brown), with a receipt (white, with lines of
    /// black print) at `receipt`.
    struct PhotoBuilder {
        width: u32,
        height: u32,
        receipt: Option<Region>,
    }

    impl PhotoBuilder {
        fn new() -> Self {
            PhotoBuilder {
                width: 300,
                height: 400,
                receipt: None,
            }
        }

        fn receipt(mut self, x: u32, y: u32, width: u32, height: u32) -> Self {
            self.receipt = Some(Region {
                x,
                y,
                width,
                height,
            });
            self
        }

        fn build(self) -> RgbImage {
            RgbImage::from_fn(self.width, self.height, |x, y| {
                let on_receipt = self.receipt.is_some_and(|r| {
                    (r.x..r.x + r.width).contains(&x) && (r.y..r.y + r.height).contains(&y)
                });
                match (on_receipt, y % 12 < 3 && x % 9 < 6) {
                    (true, true) => Rgb([20, 20, 20]),
                    (true, false) => Rgb([235, 235, 230]),
                    (false, _) => Rgb([150, 100, 60]),
                }
            })
        }
    }

    #[test]
    fn finds_the_receipt_on_a_table() {
        let photo = PhotoBuilder::new().receipt(100, 50, 100, 300).build();

        let found = region(&photo).unwrap();

        // Padded by 2 % of 400 pixels.
        assert_eq!(
            found,
            Region {
                x: 92,
                y: 42,
                width: 116,
                height: 316
            }
        );
    }

    #[test]
    fn finds_no_receipt_in_a_photo_without_paper() {
        assert_eq!(region(&PhotoBuilder::new().build()), None);
    }

    #[test]
    fn finds_no_receipt_in_a_tiny_bright_spot() {
        let photo = PhotoBuilder::new().receipt(10, 10, 20, 20).build();

        assert_eq!(region(&photo), None);
    }

    #[test]
    fn otsu_splits_two_peaks_between_them() {
        let mut histogram = [0; 256];
        histogram[50] = 100;
        histogram[200] = 100;

        let threshold = otsu(&histogram);

        assert!((50..200).contains(&threshold), "{threshold}");
    }
}
