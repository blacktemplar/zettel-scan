//! The engine-agnostic OCR contract (`OcrResult`), documented in `docs/ocr-json.md`.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Text recognized on one image by one OCR engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrResult {
    pub schema_version: SchemaVersion,
    /// The engine that produced the result: `"paddle"`, `"mlkit"`, `"apple-vision"`,
    /// `"remote:<name>"`, ..
    pub engine: String,
    /// Width of the image in pixels.
    pub image_width: u32,
    /// Height of the image in pixels.
    pub image_height: u32,
    /// Line- or element-level fragments in any order; [`crate::rows::rebuild`] groups them into
    /// rows.
    pub fragments: Vec<OcrFragment>,
}

/// A piece of recognized text with its position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrFragment {
    pub text: String,
    pub bbox: BBox,
    /// The engine's confidence in `0.0..=1.0`, `None` if it gives none.
    pub confidence: Option<f32>,
}

/// An axis-aligned box in coordinates normalized to `0.0..=1.0` of the image's width (`x`, `w`)
/// and height (`y`, `h`), origin top-left.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BBox {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl BBox {
    /// The right edge, `x + w`.
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    /// The bottom edge, `y + h`.
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// The horizontal center.
    pub fn center_x(&self) -> f32 {
        self.x + self.w / 2.0
    }

    /// The vertical center.
    pub fn center_y(&self) -> f32 {
        self.y + self.h / 2.0
    }

    /// The smallest box containing both.
    pub fn union(&self, other: &BBox) -> BBox {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        BBox {
            x,
            y,
            w: self.right().max(other.right()) - x,
            h: self.bottom().max(other.bottom()) - y,
        }
    }
}

/// The version of the `OcrResult` schema; only [`SchemaVersion::CURRENT`] exists, so a result
/// of another version fails to deserialize.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct SchemaVersion(u32);

impl SchemaVersion {
    /// The version this crate reads and writes.
    pub const CURRENT: SchemaVersion = SchemaVersion(1);
}

impl TryFrom<u32> for SchemaVersion {
    type Error = UnsupportedSchemaVersion;

    fn try_from(version: u32) -> Result<Self, Self::Error> {
        if version == Self::CURRENT.0 {
            Ok(Self::CURRENT)
        } else {
            Err(UnsupportedSchemaVersion(version))
        }
    }
}

impl From<SchemaVersion> for u32 {
    fn from(version: SchemaVersion) -> u32 {
        version.0
    }
}

/// An `OcrResult` schema version this crate cannot read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsupportedSchemaVersion(pub u32);

impl fmt::Display for UnsupportedSchemaVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unsupported OcrResult schema version {} (supported: {})",
            self.0,
            SchemaVersion::CURRENT.0
        )
    }
}

impl std::error::Error for UnsupportedSchemaVersion {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_the_documented_example() {
        let json = r#"{
            "schema_version": 1,
            "engine": "mlkit",
            "image_width": 1000,
            "image_height": 3000,
            "fragments": [
                { "text": "Milch", "bbox": { "x": 0.05, "y": 0.3, "w": 0.1, "h": 0.01 },
                  "confidence": 0.98 },
                { "text": "1,49", "bbox": { "x": 0.8, "y": 0.3, "w": 0.08, "h": 0.01 },
                  "confidence": null }
            ]
        }"#;

        let result: OcrResult = serde_json::from_str(json).unwrap();

        assert_eq!(result.schema_version, SchemaVersion::CURRENT);
        assert_eq!(result.fragments[0].text, "Milch");
        assert_eq!(result.fragments[0].confidence, Some(0.98));
        assert_eq!(result.fragments[1].confidence, None);
    }

    #[test]
    fn rejects_other_schema_versions() {
        let json = r#"{ "schema_version": 2, "engine": "mlkit", "image_width": 1,
                        "image_height": 1, "fragments": [] }"#;

        let error = serde_json::from_str::<OcrResult>(json).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("unsupported OcrResult schema version 2")
        );
    }

    #[test]
    fn serializes_the_schema_version_as_a_number() {
        let json = serde_json::to_value(SchemaVersion::CURRENT).unwrap();

        assert_eq!(json, serde_json::json!(1));
    }

    #[test]
    fn union_contains_both_boxes() {
        // Binary fractions, so that the comparison is exact.
        let a = BBox {
            x: 0.125,
            y: 0.25,
            w: 0.25,
            h: 0.125,
        };
        let b = BBox {
            x: 0.5,
            y: 0.25,
            w: 0.125,
            h: 0.25,
        };

        assert_eq!(
            a.union(&b),
            BBox {
                x: 0.125,
                y: 0.25,
                w: 0.5,
                h: 0.25
            }
        );
    }
}
