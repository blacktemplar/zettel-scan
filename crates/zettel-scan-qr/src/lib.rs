//! Portable QR decoding from image bytes for zettel-scan.

use image::DynamicImage;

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
    let mut prepared = rqrr::PreparedImage::prepare(image.to_luma8());
    prepared
        .detect_grids()
        .into_iter()
        .filter_map(|grid| grid.decode().ok())
        .map(|(_, payload)| payload)
        .collect()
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
    fn finds_no_code_in_a_blank_image() {
        let blank = GrayImage::from_pixel(200, 200, Luma([255]));

        assert!(decode_image(&blank.into()).is_empty());
    }

    #[test]
    fn rejects_bytes_that_are_no_image() {
        assert!(decode(b"no image").is_err());
    }
}
