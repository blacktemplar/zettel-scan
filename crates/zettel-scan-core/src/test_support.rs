//! Builders for test data.

use crate::ocr::{BBox, OcrFragment, OcrResult, SchemaVersion};

/// Builds an [`OcrResult`] of a 1000 × 3000 pixel image without fragments by default.
#[derive(Debug, Default)]
pub(crate) struct OcrBuilder {
    fragments: Vec<OcrFragment>,
}

impl OcrBuilder {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn fragment(mut self, fragment: FragmentBuilder) -> Self {
        self.fragments.push(fragment.build());
        self
    }

    pub(crate) fn build(self) -> OcrResult {
        OcrResult {
            schema_version: SchemaVersion::CURRENT,
            engine: "test".to_owned(),
            image_width: 1000,
            image_height: 3000,
            fragments: self.fragments,
        }
    }
}

/// Builds an [`OcrFragment`]: by default at `(0.1, 0.1)`, [`FragmentBuilder::HEIGHT`] high,
/// [`FragmentBuilder::CHAR_WIDTH`] wide per character, without confidence.
#[derive(Debug)]
pub(crate) struct FragmentBuilder {
    text: String,
    x: f32,
    y: f32,
    w: Option<f32>,
    h: f32,
    confidence: Option<f32>,
}

impl FragmentBuilder {
    pub(crate) const CHAR_WIDTH: f32 = 0.0125;
    pub(crate) const HEIGHT: f32 = 0.01;

    /// Its top left corner.
    pub(crate) fn at(mut self, x: f32, y: f32) -> Self {
        self.x = x;
        self.y = y;
        self
    }

    pub(crate) fn width(mut self, w: f32) -> Self {
        self.w = Some(w);
        self
    }

    pub(crate) fn height(mut self, h: f32) -> Self {
        self.h = h;
        self
    }

    pub(crate) fn confidence(mut self, confidence: f32) -> Self {
        self.confidence = Some(confidence);
        self
    }

    pub(crate) fn build(self) -> OcrFragment {
        let w = self
            .w
            .unwrap_or(self.text.chars().count() as f32 * Self::CHAR_WIDTH);
        OcrFragment {
            bbox: BBox {
                x: self.x,
                y: self.y,
                w,
                h: self.h,
            },
            text: self.text,
            confidence: self.confidence,
        }
    }
}

/// A [`FragmentBuilder`] of `text`.
pub(crate) fn fragment(text: &str) -> FragmentBuilder {
    FragmentBuilder {
        text: text.to_owned(),
        x: 0.1,
        y: 0.1,
        w: None,
        h: FragmentBuilder::HEIGHT,
        confidence: None,
    }
}
