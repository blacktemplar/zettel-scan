//! OCR of receipt photos with [`ocrs`] into an [`OcrResult`]: a development engine, to read
//! photos on a desktop. `ocrs` recognizes no umlauts or `ß` (its alphabet is ASCII and `€`).

use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use image::{DynamicImage, RgbImage, imageops::FilterType};
use ocrs::{ImageSource, OcrEngine, OcrEngineParams, OcrInput, TextItem, TextLine};
use regex::Regex;
use rten::{Dimension, Model};
use rten_imageproc::{
    BoundingRect, Point, RetrievalMode, RotatedRect, find_contours, min_area_rect, simplify_polygon,
};
use rten_tensor::{NdTensorView, prelude::*};
use zettel_scan_core::ocr::{BBox, OcrFragment, OcrResult, SchemaVersion};

/// The engine id in the [`OcrResult`]s of this crate.
pub const ENGINE: &str = "ocrs";

/// The file name of the text detection model, in the models directory.
pub const DETECTION_MODEL: &str = "text-detection.onnx";

/// The file name of the text recognition model, in the models directory.
pub const RECOGNITION_MODEL: &str = "text-recognition.onnx";

/// A pixel is text if the detection model gives it at least this probability. ocrs's own 0.2
/// merges the digits of prices printed directly above each other into one box.
const TEXT_THRESHOLD: f32 = 0.5;

/// Detected boxes are grown by this many pixels on each side (as ocrs does): the model marks a
/// word's core only.
const BOX_EXPANSION: f32 = 3.0;

/// Detected boxes smaller than this many square pixels are noise (as in ocrs).
const MIN_BOX_AREA: f32 = 100.0;

/// The text region reaches from this share of the first pass's words' left edges to the
/// complementary share of their right edges, so that a few stray detections beside the receipt
/// do not widen it.
const REGION_EDGE_QUANTILE: f32 = 0.02;

/// The text region is padded by this share of its width on each side.
const REGION_PADDING: f32 = 0.05;

/// Detection strips overlap by this share of their height above and below their core, so that
/// every line lies wholly in the strip whose core holds its center.
const STRIP_MARGIN: f32 = 0.125;

/// Why OCR failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot load the model {}", path.display())]
    Model {
        path: PathBuf,
        source: rten::LoadError,
    },
    #[error("the detection model's input size is not fixed")]
    DetectionInputSize,
    #[error("ocrs failed")]
    Ocrs(#[from] ocrs::OcrError),
    #[error("cannot pass the image to ocrs")]
    Image(#[from] ocrs::ImageSourceError),
}

/// The `ocrs` engine with its models loaded.
pub struct Ocrs {
    engine: OcrEngine,
    /// The detection model's input width and height; ocrs resizes every image to it.
    detection_size: (u32, u32),
}

impl Ocrs {
    /// Loads the models [`DETECTION_MODEL`] and [`RECOGNITION_MODEL`] from the directory `models`.
    ///
    /// # Errors
    ///
    /// If a model is missing or cannot be loaded, its input size is not fixed, or the engine
    /// rejects them.
    pub fn load(models: &Path) -> Result<Self, Error> {
        let load = |name: &str| {
            let path = models.join(name);
            Model::load_file(&path).map_err(|source| Error::Model { path, source })
        };
        let detection = load(DETECTION_MODEL)?;
        // The input is [batch, channels, height, width].
        let detection_size = match detection.input_shape(0).as_deref() {
            Some([.., Dimension::Fixed(height), Dimension::Fixed(width)]) => (
                u32::try_from(*width).map_err(|_| Error::DetectionInputSize)?,
                u32::try_from(*height).map_err(|_| Error::DetectionInputSize)?,
            ),
            _ => return Err(Error::DetectionInputSize),
        };
        let engine = OcrEngine::new(OcrEngineParams {
            detection_model: Some(detection),
            recognition_model: Some(load(RECOGNITION_MODEL)?),
            ..OcrEngineParams::default()
        })?;
        Ok(Ocrs {
            engine,
            detection_size,
        })
    }

    /// Recognizes the text of `image`, one fragment per word, without confidences (`ocrs` gives
    /// none).
    ///
    /// ocrs reads horizontal text only, so `image` is first turned (by a multiple of 90°) to
    /// where its text reads best; the result's size and boxes are those of the turned image.
    ///
    /// # Errors
    ///
    /// If `ocrs` fails.
    pub fn recognize(&self, image: &DynamicImage) -> Result<OcrResult, Error> {
        let mut pass = self.first_pass(image.clone())?;
        for turn in [Turn::Quarter, Turn::Half, Turn::ThreeQuarters] {
            let turned = self.first_pass(turn.apply(image))?;
            // Strictly better only, so that on a tie the photo stays as it is.
            if turned.score > pass.score {
                pass = turned;
            }
        }
        let words = self.detect_words(&pass.image, &pass.words)?;
        let lines = self.engine.find_text_lines(&pass.input, &words);
        let lines = self.engine.recognize_text(&pass.input, &lines)?;
        let (width, height) = (pass.image.width(), pass.image.height());
        Ok(OcrResult {
            schema_version: SchemaVersion::CURRENT,
            engine: ENGINE.to_owned(),
            image_width: width,
            image_height: height,
            fragments: fragments(&lines, width, height),
        })
    }

    /// Reads `image` with ocrs's own detection: too coarse for the words (see
    /// [`Ocrs::detect_words`]), but enough to tell where the text is and how well it reads.
    fn first_pass(&self, image: DynamicImage) -> Result<Pass, Error> {
        let input = self.prepare(&image.to_rgb8())?;
        let words = self.engine.detect_words(&input)?;
        let lines = self.engine.find_text_lines(&input, &words);
        let texts = self.engine.recognize_text(&input, &lines)?;
        let score = readability(texts.iter().flatten().flat_map(|line| {
            line.words()
                .map(|word| word.to_string())
                .collect::<Vec<_>>()
        }));
        Ok(Pass {
            image,
            input,
            words,
            score,
        })
    }

    fn prepare(&self, image: &RgbImage) -> Result<OcrInput, Error> {
        let source = ImageSource::from_bytes(image.as_raw(), image.dimensions())?;
        Ok(self.engine.prepare_input(source)?)
    }

    /// The word boxes of `image`, in its pixels, given the words `first` of its first pass.
    ///
    /// ocrs resizes the whole image to the detection model's input size, which leaves the text
    /// of a receipt photo a few pixels high. So the first pass at that size only gives the text
    /// region; the words are detected in it, scaled to the model's input width, in strips of the
    /// model's input height.
    fn detect_words(
        &self,
        image: &DynamicImage,
        first: &[RotatedRect],
    ) -> Result<Vec<RotatedRect>, Error> {
        let boxes: Vec<_> = first.iter().map(RotatedRect::bounding_rect).collect();
        let Some(region) = text_region(&boxes, image.width(), image.height()) else {
            return Ok(Vec::new());
        };
        let (width, height) = self.detection_size;
        let scale = (width as f32 / region.width as f32).min(1.0);
        let scaled = image
            .crop_imm(region.x, region.y, region.width, region.height)
            .resize_exact(
                ((region.width as f32 * scale).round() as u32).max(1),
                ((region.height as f32 * scale).round() as u32).max(1),
                FilterType::Triangle,
            )
            .to_rgb8();

        let mut words = Vec::new();
        for strip in strips(scaled.height(), height) {
            let rows = strip.rows.clone();
            let tile = image::imageops::crop_imm(
                &scaled,
                0,
                rows.start,
                scaled.width(),
                rows.len() as u32,
            )
            .to_image();
            let mask = self.engine.detect_text_pixels(&self.prepare(&tile)?)?;
            for word in word_boxes(mask.view(), TEXT_THRESHOLD) {
                let center = word.center();
                let y = center.y + rows.start as f32;
                if !strip.core.contains(&(y as u32)) {
                    continue;
                }
                words.push(RotatedRect::new(
                    Point::from_yx(
                        y / scale + region.y as f32,
                        center.x / scale + region.x as f32,
                    ),
                    word.up_axis(),
                    word.width() / scale,
                    word.height() / scale,
                ));
            }
        }
        Ok(words)
    }
}

/// An image read by [`Ocrs::first_pass`].
struct Pass {
    image: DynamicImage,
    input: OcrInput,
    /// The word boxes ocrs's own detection found.
    words: Vec<RotatedRect>,
    /// The [`readability`] of the words recognized in them.
    score: usize,
}

/// How far an image is turned clockwise (not at all is not needed).
#[derive(Debug, Clone, Copy)]
enum Turn {
    Quarter,
    Half,
    ThreeQuarters,
}

impl Turn {
    fn apply(self, image: &DynamicImage) -> DynamicImage {
        match self {
            Turn::Quarter => image.rotate90(),
            Turn::Half => image.rotate180(),
            Turn::ThreeQuarters => image.rotate270(),
        }
    }
}

/// How well text reads: the number of its words that look like words or numbers. Text read
/// upside down or sideways comes out as a mix of letters, digits and punctuation.
fn readability(words: impl IntoIterator<Item = String>) -> usize {
    words
        .into_iter()
        .filter(|word| CLEAN_WORD.is_match(word))
        .count()
}

/// Three or more letters (optionally hyphenated, or followed by a punctuation mark), or a number
/// (optionally with a decimal part).
static CLEAN_WORD: LazyLock<Regex> = LazyLock::new(|| {
    // Allowed by AGENTS.md: the pattern is a literal and the tests run the regex.
    Regex::new(r"^(?:[A-Za-z]{3,}[.,:]?|[A-Za-z]+-[A-Za-z]+|[0-9]+(?:[.,][0-9]+)?)$")
        .expect("the clean word pattern is valid")
});

/// A rectangle of an image, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Region {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// The region of a `width` × `height` image holding the text whose word boxes are `boxes`: from
/// near the leftmost to near the rightmost word (see [`REGION_EDGE_QUANTILE`]), from the top
/// word to the bottom one, padded and clipped to the image. `None` without boxes.
fn text_region(boxes: &[rten_imageproc::RectF], width: u32, height: u32) -> Option<Region> {
    let quantile = |mut values: Vec<f32>, q: f32| {
        values.sort_by(f32::total_cmp);
        values
            .get(((values.len().saturating_sub(1)) as f32 * q).round() as usize)
            .copied()
    };
    let left = quantile(
        boxes.iter().map(|b| b.left()).collect(),
        REGION_EDGE_QUANTILE,
    )?;
    let right = quantile(
        boxes.iter().map(|b| b.right()).collect(),
        1.0 - REGION_EDGE_QUANTILE,
    )?;
    let top = boxes.iter().map(|b| b.top()).reduce(f32::min)?;
    let bottom = boxes.iter().map(|b| b.bottom()).reduce(f32::max)?;
    let padding = (right - left).max(0.0) * REGION_PADDING;
    let clip = |value: f32, max: u32| value.clamp(0.0, max as f32).round() as u32;
    let (x0, x1) = (clip(left - padding, width), clip(right + padding, width));
    let (y0, y1) = (clip(top - padding, height), clip(bottom + padding, height));
    (x1 > x0 && y1 > y0).then_some(Region {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

/// A horizontal strip of an image detected on its own: its `rows` and, within them, its `core`.
/// The cores tile the image; a word belongs to the strip whose core holds its center.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Strip {
    rows: Range<u32>,
    core: Range<u32>,
}

/// The strips, at most `strip_height` rows each, of an image `height` rows high.
fn strips(height: u32, strip_height: u32) -> Vec<Strip> {
    let margin = (strip_height as f32 * STRIP_MARGIN) as u32;
    let step = strip_height.saturating_sub(2 * margin).max(1);
    let mut strips = Vec::new();
    let mut core_start = 0;
    while core_start < height {
        let core_end = (core_start + step).min(height);
        let top = core_start.saturating_sub(margin);
        strips.push(Strip {
            rows: top..(top + strip_height).min(height),
            core: core_start..core_end,
        });
        core_start = core_end;
    }
    strips
}

/// The word boxes in `mask`, the detection model's text probability per pixel: each connected
/// region of pixels of at least `threshold`, grown by [`BOX_EXPANSION`], without the tiny ones.
fn word_boxes(mask: NdTensorView<f32, 2>, threshold: f32) -> Vec<RotatedRect> {
    let binary = mask.map(|probability| *probability >= threshold);
    find_contours(binary.view(), RetrievalMode::External)
        .iter()
        .filter_map(|contour| {
            let points: Vec<_> = contour.iter().map(|point| point.to_f32()).collect();
            min_area_rect(&simplify_polygon(&points, 2.0)).map(|mut rect| {
                rect.resize(
                    rect.width() + 2.0 * BOX_EXPANSION,
                    rect.height() + 2.0 * BOX_EXPANSION,
                );
                rect
            })
        })
        .filter(|rect| rect.area() >= MIN_BOX_AREA)
        .collect()
}

/// The words of `lines` as fragments, with boxes normalized to the image's `width` and `height`.
fn fragments(lines: &[Option<TextLine>], width: u32, height: u32) -> Vec<OcrFragment> {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    lines
        .iter()
        .flatten()
        // A line of one character is mostly noise (ocrs's own example drops them).
        .filter(|line| line.chars().len() > 1)
        .flat_map(TextLine::words)
        .map(|word| {
            let rect = word.bounding_rect();
            let fraction = |value: i32, of: f32| (value as f32 / of).clamp(0.0, 1.0);
            let x = fraction(rect.left(), width);
            let y = fraction(rect.top(), height);
            OcrFragment {
                text: word.to_string(),
                bbox: BBox {
                    x,
                    y,
                    w: fraction(rect.width(), width).min(1.0 - x),
                    h: fraction(rect.height(), height).min(1.0 - y),
                },
                confidence: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
