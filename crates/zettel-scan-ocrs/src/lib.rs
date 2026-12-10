//! OCR of receipt photos with [`ocrs`] into an [`OcrResult`]: a development engine, to read
//! photos on a desktop. `ocrs` recognizes no umlauts or `ß` (its alphabet is ASCII and `€`).

use std::path::{Path, PathBuf};

use image::DynamicImage;
use ocrs::{ImageSource, OcrEngine, OcrEngineParams, TextItem, TextLine};
use rten::Model;
use zettel_scan_core::ocr::{BBox, OcrFragment, OcrResult, SchemaVersion};

/// The engine id in the [`OcrResult`]s of this crate.
pub const ENGINE: &str = "ocrs";

/// The file name of the text detection model, in the models directory.
pub const DETECTION_MODEL: &str = "text-detection.onnx";

/// The file name of the text recognition model, in the models directory.
pub const RECOGNITION_MODEL: &str = "text-recognition.onnx";

/// Why OCR failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot load the model {}", path.display())]
    Model {
        path: PathBuf,
        source: rten::LoadError,
    },
    #[error("ocrs failed")]
    Ocrs(#[from] ocrs::OcrError),
    #[error("cannot pass the image to ocrs")]
    Image(#[from] ocrs::ImageSourceError),
}

/// The `ocrs` engine with its models loaded.
pub struct Ocrs {
    engine: OcrEngine,
}

impl Ocrs {
    /// Loads the models [`DETECTION_MODEL`] and [`RECOGNITION_MODEL`] from the directory `models`.
    ///
    /// # Errors
    ///
    /// If a model is missing or cannot be loaded, or the engine rejects them.
    pub fn load(models: &Path) -> Result<Self, Error> {
        let load = |name: &str| {
            let path = models.join(name);
            Model::load_file(&path).map_err(|source| Error::Model { path, source })
        };
        let engine = OcrEngine::new(OcrEngineParams {
            detection_model: Some(load(DETECTION_MODEL)?),
            recognition_model: Some(load(RECOGNITION_MODEL)?),
            ..OcrEngineParams::default()
        })?;
        Ok(Ocrs { engine })
    }

    /// Recognizes the text of `image`, one fragment per word, without confidences (`ocrs` gives
    /// none).
    ///
    /// # Errors
    ///
    /// If `ocrs` fails.
    pub fn recognize(&self, image: &DynamicImage) -> Result<OcrResult, Error> {
        let image = image.to_rgb8();
        let source = ImageSource::from_bytes(image.as_raw(), image.dimensions())?;
        let input = self.engine.prepare_input(source)?;
        let words = self.engine.detect_words(&input)?;
        let lines = self.engine.find_text_lines(&input, &words);
        let lines = self.engine.recognize_text(&input, &lines)?;
        Ok(OcrResult {
            schema_version: SchemaVersion::CURRENT,
            engine: ENGINE.to_owned(),
            image_width: image.width(),
            image_height: image.height(),
            fragments: fragments(&lines, image.width(), image.height()),
        })
    }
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
mod tests {
    use ocrs::TextChar;
    use rten_imageproc::Rect;

    use super::*;

    /// A line of `text` at `top` and `left`, each character 10 pixels wide and 20 high.
    fn line(text: &str, top: i32, left: i32) -> Option<TextLine> {
        let chars = text
            .chars()
            .zip(0..)
            .map(|(char, i)| TextChar {
                char,
                rect: Rect::from_tlhw(top, left + i * 10, 20, 10),
            })
            .collect();
        Some(TextLine::new(chars))
    }

    fn texts(fragments: &[OcrFragment]) -> Vec<&str> {
        fragments.iter().map(|f| f.text.as_str()).collect()
    }

    #[test]
    fn gives_a_fragment_per_word() {
        let fragments = fragments(&[line("Milch 1,49", 0, 0)], 1000, 1000);

        assert_eq!(texts(&fragments), ["Milch", "1,49"]);
        assert!(fragments.iter().all(|f| f.confidence.is_none()));
    }

    #[test]
    fn normalizes_the_boxes_to_the_image() {
        let fragments = fragments(&[line("SUMME", 300, 100)], 1000, 2000);

        assert_eq!(
            fragments[0].bbox,
            BBox {
                x: 0.1,
                y: 0.15,
                w: 0.05,
                h: 0.01
            }
        );
    }

    #[test]
    fn skips_lines_without_text_and_of_one_character() {
        let fragments = fragments(&[None, line(".", 0, 0), line("BAR", 40, 0)], 1000, 1000);

        assert_eq!(texts(&fragments), ["BAR"]);
    }
}
