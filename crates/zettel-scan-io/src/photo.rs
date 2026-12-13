//! Photos: decoded upright, encoded as JPEG, scaled down for the LLM.

use std::{io::Cursor, path::Path};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use image::{
    DynamicImage, ImageDecoder, ImageReader, RgbImage,
    codecs::jpeg::JpegEncoder,
    imageops::{self, FilterType},
};

use crate::Error;

/// The quality of the JPEGs made of photos (for the LLM and the booking).
pub const JPEG_QUALITY: u8 = 85;

/// Decodes the photo `bytes` (JPEG or PNG), turned upright by its EXIF orientation (phone
/// photos are often stored sideways).
///
/// # Errors
///
/// If it is no image of a supported format.
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, Error> {
    upright(
        ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|source| Error::Io {
                context: "reading the image".to_owned(),
                source,
            })?,
    )
}

/// Opens the photo at `path` (JPEG or PNG), turned upright as [`decode`] does.
///
/// # Errors
///
/// If it cannot be read or is no image of a supported format.
pub fn open(path: &Path) -> Result<DynamicImage, Error> {
    let file_error = |source| Error::Io {
        context: format!("reading the image {}", path.display()),
        source,
    };
    upright(
        ImageReader::open(path)
            .map_err(file_error)?
            .with_guessed_format()
            .map_err(file_error)?,
    )
}

fn upright<R: std::io::BufRead + std::io::Seek>(
    reader: ImageReader<R>,
) -> Result<DynamicImage, Error> {
    let mut decoder = reader.into_decoder().map_err(Error::Image)?;
    let orientation = decoder.orientation().map_err(Error::Image)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(Error::Image)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// `image` as a JPEG of [`JPEG_QUALITY`].
///
/// # Errors
///
/// If the encoder fails.
pub fn jpeg(image: &RgbImage) -> Result<Vec<u8>, Error> {
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
        .encode_image(image)
        .map_err(Error::Jpeg)?;
    Ok(jpeg)
}

/// `image` scaled down to at most `megapixels` (never up) as a JPEG `data:` URL.
///
/// # Errors
///
/// If the encoder fails.
pub fn data_url(image: &RgbImage, megapixels: f32) -> Result<String, Error> {
    let (width, height) = image.dimensions();
    let pixels = f64::from(width) * f64::from(height);
    let scale = (f64::from(megapixels) * 1e6 / pixels).sqrt().min(1.0);
    // Rounded down, at least a pixel: the result is in 1..=width (height).
    let side = |length: u32| ((f64::from(length) * scale) as u32).max(1);
    let scaled = imageops::resize(image, side(width), side(height), FilterType::Triangle);
    Ok(format!(
        "data:image/jpeg;base64,{}",
        BASE64_STANDARD.encode(jpeg(&scaled)?)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_jpeg_it_encoded() {
        let image = RgbImage::from_pixel(40, 20, image::Rgb([200, 100, 50]));

        let decoded = decode(&jpeg(&image).unwrap()).unwrap();

        assert_eq!((decoded.width(), decoded.height()), (40, 20));
    }

    #[test]
    fn refuses_what_is_no_image() {
        assert!(matches!(decode(b"no image"), Err(Error::Image(_))));
    }

    #[test]
    fn scales_down_to_the_megapixels_but_never_up() {
        let image = RgbImage::new(2000, 1000);
        let size = |url: &str| {
            let data = url.strip_prefix("data:image/jpeg;base64,").unwrap();
            let decoded = decode(&BASE64_STANDARD.decode(data).unwrap()).unwrap();
            (decoded.width(), decoded.height())
        };

        assert_eq!(size(&data_url(&image, 0.5).unwrap()), (1000, 500));
        assert_eq!(size(&data_url(&image, 8.0).unwrap()), (2000, 1000));
    }
}
