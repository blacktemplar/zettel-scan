//! OCR of receipt photos with PaddleOCR's PP-OCRv5 models (mobile text detection, Latin text
//! recognition), run by `rten`, into an [`OcrResult`]: the desktop engine.
//!
//! A photo is cut to the receipt paper, turned upright, scaled to at most [`WORKING_SIDE`]
//! pixels, its text lines detected, and each line recognized. Each line is one fragment, with the
//! mean probability of its characters as confidence.

mod detect;
mod paper;
mod recognize;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use image::{DynamicImage, RgbImage, imageops};
use rten::Model;
use rten_tensor::{NdTensor, prelude::*};
use zettel_scan_core::ocr::{BBox, OcrFragment, OcrResult, SchemaVersion};

use crate::detect::Quad;

/// The engine id in the [`OcrResult`]s of this crate.
pub const ENGINE: &str = "paddle";

/// The file name of the text detection model (ONNX), in the models directory.
pub const DETECTION_MODEL: &str = "text-detection.onnx";

/// The file name of the text recognition model (ONNX), in the models directory.
pub const RECOGNITION_MODEL: &str = "text-recognition.onnx";

/// The file name of the recognition model's alphabet, one character per line, in the models
/// directory.
pub const ALPHABET: &str = "text-recognition.txt";

/// The photo is read at most this many pixels on its longer side.
pub const WORKING_SIDE: u32 = 2000;

/// Whether the lines run across or down is told from detection at this longer side.
const ORIENTATION_SIDE: u32 = 960;

/// Whether the text is upside down is told from this many of the widest lines.
const FLIP_SAMPLE_LINES: usize = 10;

/// Lines recognized with a lower confidence are dropped (mostly noise: logos, barcodes).
const MIN_LINE_CONFIDENCE: f32 = 0.5;

/// Why OCR failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot load the model {}", path.display())]
    Model {
        path: PathBuf,
        source: rten::LoadError,
    },
    #[error("cannot read the alphabet {}", path.display())]
    Alphabet { path: PathBuf, source: io::Error },
    #[error("the alphabet {} is empty", path.display())]
    EmptyAlphabet { path: PathBuf },
    #[error("the {model} model failed")]
    Run {
        model: &'static str,
        source: rten::RunError,
    },
    #[error("the {model} model's output has an unexpected shape")]
    Output { model: &'static str },
}

/// PaddleOCR's models, loaded.
pub struct Paddle {
    detection: Model,
    recognition: Model,
    alphabet: Vec<String>,
}

impl Paddle {
    /// Loads [`DETECTION_MODEL`], [`RECOGNITION_MODEL`] and [`ALPHABET`] from the directory
    /// `models` (`scripts/fetch-paddle-models.sh` writes them).
    ///
    /// # Errors
    ///
    /// If a file is missing or cannot be read, or the alphabet is empty.
    pub fn load(models: &Path) -> Result<Self, Error> {
        let model = |name: &str| {
            let path = models.join(name);
            Model::load_file(&path).map_err(|source| Error::Model { path, source })
        };
        let path = models.join(ALPHABET);
        let alphabet: Vec<String> = fs::read_to_string(&path)
            .map_err(|source| Error::Alphabet {
                path: path.clone(),
                source,
            })?
            .lines()
            .map(str::to_owned)
            .collect();
        if alphabet.is_empty() {
            return Err(Error::EmptyAlphabet { path });
        }
        Ok(Paddle {
            detection: model(DETECTION_MODEL)?,
            recognition: model(RECOGNITION_MODEL)?,
            alphabet,
        })
    }

    /// Recognizes the text of the receipt photo `image` (upright or not). The result describes
    /// the receipt as cut from the photo and turned upright: its size and boxes.
    ///
    /// # Errors
    ///
    /// If a model fails or returns output of an unexpected shape.
    pub fn recognize(&self, image: &DynamicImage) -> Result<OcrResult, Error> {
        Ok(self.recognize_receipt(image)?.0)
    }

    /// As [`Paddle::recognize`], with the receipt as read: cut from the photo, turned upright and
    /// scaled to at most [`WORKING_SIDE`] pixels on its longer side.
    ///
    /// # Errors
    ///
    /// As [`Paddle::recognize`].
    pub fn recognize_receipt(&self, image: &DynamicImage) -> Result<(OcrResult, RgbImage), Error> {
        let mut image = image.to_rgb8();
        if let Some(region) = paper::region(&image) {
            image = imageops::crop_imm(&image, region.x, region.y, region.width, region.height)
                .to_image();
        }
        if !self.lines_run_across(&image)? {
            image = imageops::rotate90(&image);
        }
        let (width, height) = image.dimensions();
        let mut working = scale_down(&image, WORKING_SIDE);
        let mut lines = self.detect(&working, WORKING_SIDE)?;
        if self.is_upside_down(&working, &lines)? {
            working = imageops::rotate180(&working);
            lines = self.detect(&working, WORKING_SIDE)?;
        }
        let result = self.result(&working, &lines, width, height)?;
        Ok((result, working))
    }

    /// The [`OcrResult`] of the `lines` of `working`, describing an image of `width` × `height`.
    fn result(
        &self,
        working: &RgbImage,
        lines: &[Quad],
        width: u32,
        height: u32,
    ) -> Result<OcrResult, Error> {
        let (working_width, working_height) = working.dimensions();
        let mut fragments = Vec::new();
        for quad in lines {
            let Some((text, confidence)) = self.read(working, quad)? else {
                continue;
            };
            if confidence < MIN_LINE_CONFIDENCE || text.trim().is_empty() {
                continue;
            }
            let (left, top, right, bottom) = quad.bounds();
            let fraction = |value: f32, of: u32| (value / of.max(1) as f32).clamp(0.0, 1.0);
            let (x, y) = (fraction(left, working_width), fraction(top, working_height));
            fragments.push(OcrFragment {
                text,
                bbox: BBox {
                    x,
                    y,
                    w: (fraction(right, working_width) - x).max(0.0),
                    h: (fraction(bottom, working_height) - y).max(0.0),
                },
                confidence: Some(confidence),
            });
        }
        Ok(OcrResult {
            schema_version: SchemaVersion::CURRENT,
            engine: ENGINE.to_owned(),
            image_width: width,
            image_height: height,
            fragments,
        })
    }

    /// The text lines of `image`, detected at most `max_side` pixels on its longer side, in its
    /// coordinates.
    fn detect(&self, image: &RgbImage, max_side: u32) -> Result<Vec<Quad>, Error> {
        const MODEL: &str = "detection";
        let input = detect::input(image, max_side);
        let output = self
            .detection
            .run_one(input.view().into(), None)
            .map_err(|source| Error::Run {
                model: MODEL,
                source,
            })?;
        let probabilities: NdTensor<f32, 4> = output
            .try_into()
            .map_err(|_| Error::Output { model: MODEL })?;
        let (width, height) = image.dimensions();
        Ok(detect::boxes(probabilities.slice((0, 0)), width, height))
    }

    /// The text of the line `quad` of `image`, and its confidence; `None` if no character was
    /// recognized.
    fn read(&self, image: &RgbImage, quad: &Quad) -> Result<Option<(String, f32)>, Error> {
        self.read_line(&recognize::line_image(image, quad))
    }

    /// The text of the line image `line`, and its confidence.
    fn read_line(&self, line: &RgbImage) -> Result<Option<(String, f32)>, Error> {
        const MODEL: &str = "recognition";
        let input = recognize::input(line);
        let output = self
            .recognition
            .run_one(input.view().into(), None)
            .map_err(|source| Error::Run {
                model: MODEL,
                source,
            })?;
        let probabilities: NdTensor<f32, 3> = output
            .try_into()
            .map_err(|_| Error::Output { model: MODEL })?;
        Ok(recognize::decode(probabilities.slice(0), &self.alphabet))
    }

    /// Whether the text lines of `image` run across rather than down: whether the lines found at
    /// [`ORIENTATION_SIDE`] cover more area in boxes wider than high than in boxes higher than
    /// wide.
    fn lines_run_across(&self, image: &RgbImage) -> Result<bool, Error> {
        let small = scale_down(image, ORIENTATION_SIDE);
        Ok(runs_across(&self.detect(&small, ORIENTATION_SIDE)?))
    }

    /// Whether the text of `image`, whose `lines` run across, is upside down: whether the
    /// [`FLIP_SAMPLE_LINES`] widest lines read with more confidence turned half around.
    fn is_upside_down(&self, image: &RgbImage, lines: &[Quad]) -> Result<bool, Error> {
        let mut widest: Vec<&Quad> = lines.iter().collect();
        widest.sort_by(|a, b| b.width().total_cmp(&a.width()));
        let (mut upright, mut turned) = (0.0, 0.0);
        for quad in widest.into_iter().take(FLIP_SAMPLE_LINES) {
            let line = recognize::line_image(image, quad);
            upright += self
                .read_line(&line)?
                .map_or(0.0, |(_, confidence)| confidence);
            turned += self
                .read_line(&imageops::rotate180(&line))?
                .map_or(0.0, |(_, confidence)| confidence);
        }
        Ok(turned > upright)
    }
}

/// Whether `lines` cover more area in boxes wider than high than in boxes higher than wide.
fn runs_across(lines: &[Quad]) -> bool {
    let (mut across, mut down) = (0.0, 0.0);
    for quad in lines {
        let (left, top, right, bottom) = quad.bounds();
        let (width, height) = (right - left, bottom - top);
        if width >= height {
            across += width * height;
        } else {
            down += width * height;
        }
    }
    across >= down
}

/// `image` scaled down so that its longer side is at most `max_side` pixels.
fn scale_down(image: &RgbImage, max_side: u32) -> RgbImage {
    let (width, height) = image.dimensions();
    let scale = max_side as f32 / width.max(height).max(1) as f32;
    if scale >= 1.0 {
        return image.clone();
    }
    imageops::resize(
        image,
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
        imageops::FilterType::Triangle,
    )
}

#[cfg(test)]
mod tests;
