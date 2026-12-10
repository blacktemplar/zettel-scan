//! Portable QR decoding from image bytes for zettel-scan.

use image::{DynamicImage, GrayImage, Luma};

/// An image that could not be read.
#[derive(Debug, thiserror::Error)]
#[error("cannot read the image")]
pub struct ImageError(#[from] image::ImageError);

/// The payloads of the QR codes found in `bytes`, an encoded image (JPEG or PNG), in the order
/// found; codes that fail to decode are left out.
///
/// # Errors
///
/// If `bytes` is no image of a supported format.
pub fn decode(bytes: &[u8]) -> Result<Vec<String>, ImageError> {
    Ok(decode_image(&image::load_from_memory(bytes)?))
}

/// The payloads of the QR codes found in `image`, in the order found; codes that fail to decode
/// are left out.
pub fn decode_image(image: &DynamicImage) -> Vec<String> {
    let gray = image.to_luma8();
    let found = decode_prepared(rqrr::PreparedImage::prepare(gray.clone()));
    if !found.is_empty() {
        return found;
    }
    // rqrr thresholds against a running average over an eighth of the image's width: in a photo
    // that is about as wide as the code, so a shadow across the code turns its white modules
    // black.
    decode_prepared(rqrr::PreparedImage::without_preparation(binarize(&gray)))
}

fn decode_prepared(mut prepared: rqrr::PreparedImage<GrayImage>) -> Vec<String> {
    prepared
        .detect_grids()
        .into_iter()
        .filter_map(|grid| grid.decode().ok())
        .map(|(_, payload)| payload)
        .collect()
}

/// The side of the window a pixel is compared with, as a share of the image's longer side.
const WINDOW_SHARE: u32 = 40;

/// The smallest window side.
const MIN_WINDOW: u32 = 15;

/// The largest window side, so that a row's window sum fits a `u16`.
const MAX_WINDOW: u32 = 255;

/// A pixel is black if it is darker than this percentage of its window's mean.
const BLACK_BELOW_PERCENT: u64 = 95;

/// `image` in rqrr's binary form (1 black, 0 white): each pixel compared with the mean of the
/// square window around it (clipped at the edges).
fn binarize(image: &GrayImage) -> GrayImage {
    let (width, height) = image.dimensions();
    let radius = (width.max(height) / WINDOW_SHARE).clamp(MIN_WINDOW, MAX_WINDOW) / 2;
    // A u16 per pixel, not a u32 integral image: this also runs on phones.
    let window = |at: u32, len: u32| at.saturating_sub(radius)..(at + radius + 1).min(len);
    let mut row_sums = vec![0u16; (width * height) as usize];
    for y in 0..height {
        let row = &image.as_raw()[(y * width) as usize..((y + 1) * width) as usize];
        let mut prefix = Vec::with_capacity(row.len() + 1);
        prefix.push(0u32);
        for &pixel in row {
            prefix.push(prefix[prefix.len() - 1] + u32::from(pixel));
        }
        for x in 0..width {
            let span = window(x, width);
            let sum = prefix[span.end as usize] - prefix[span.start as usize];
            // At most 255 × MAX_WINDOW, so never saturated.
            row_sums[(y * width + x) as usize] = u16::try_from(sum).unwrap_or(u16::MAX);
        }
    }
    GrayImage::from_fn(width, height, |x, y| {
        let rows = window(y, height);
        let columns = window(x, width);
        let sum: u64 = rows
            .clone()
            .map(|row| u64::from(row_sums[(row * width + x) as usize]))
            .sum();
        let count = u64::from((rows.end - rows.start) * (columns.end - columns.start));
        let pixel = u64::from(image.get_pixel(x, y)[0]);
        Luma([u8::from(pixel * count * 100 < sum * BLACK_BELOW_PERCENT)])
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{GrayImage, ImageFormat, Luma, imageops};
    use qrcode::QrCode;

    use super::*;

    /// A payload as long as an RKSV receipt code's.
    const PAYLOAD: &str = "_R1-AT1_KASSE-1_4711_2026-12-05T14:30:00_12,34_0,00_0,00_0,00_0,00_\
        AbCdEfGhIjKl=_1a2b3c4d_MnOpQrStUvWx=_YzAbCdEfGhIjKlMnOpQrStUvWxYzAbCdEfGhIjKlMnOpQrStUvWxYz\
        AbCdEfGhIjKlMnOpQrStUvWxYzAbCdEfGhIjKlMnOp==";

    fn qr_image(payload: &str) -> GrayImage {
        QrCode::new(payload).unwrap().render::<Luma<u8>>().build()
    }

    fn png(image: &GrayImage) -> Vec<u8> {
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    #[test]
    fn decodes_a_qr_code() {
        assert_eq!(decode(&png(&qr_image(PAYLOAD))).unwrap(), [PAYLOAD]);
    }

    #[test]
    fn decodes_a_qr_code_within_a_larger_image() {
        let code = qr_image(PAYLOAD);
        let mut page = GrayImage::from_pixel(code.width() * 3, code.height() * 4, Luma([255]));
        imageops::overlay(
            &mut page,
            &code,
            i64::from(code.width()),
            i64::from(code.height() * 2),
        );

        assert_eq!(decode_image(&page.into()), [PAYLOAD]);
    }

    #[test]
    fn decodes_a_code_in_a_large_photo_with_a_shadow_across_it() {
        // As on a photo of a receipt: the code about a tenth of the photo wide, the shadow of a
        // hand falling across it, darkening its right half to half the light.
        let code = imageops::resize(&qr_image(PAYLOAD), 360, 360, imageops::FilterType::Nearest);
        let mut photo = GrayImage::from_pixel(3000, 4000, Luma([235]));
        imageops::overlay(&mut photo, &code, 1300, 3000);
        for (x, _, pixel) in photo.enumerate_pixels_mut() {
            let shadow = ((x as f32 - 1480.0) / 180.0).clamp(0.0, 1.0);
            pixel[0] = (f32::from(pixel[0]) * (1.0 - 0.5 * shadow)) as u8;
        }

        assert_eq!(decode_image(&photo.into()), [PAYLOAD]);
    }

    #[test]
    fn finds_no_code_in_a_blank_image() {
        let blank = GrayImage::from_pixel(200, 200, Luma([255]));

        assert!(decode_image(&blank.into()).is_empty());
    }

    #[test]
    fn rejects_bytes_that_are_no_image() {
        assert!(decode(b"no image").is_err());
    }
}
