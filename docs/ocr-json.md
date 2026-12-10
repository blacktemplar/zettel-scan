# The `OcrResult` JSON contract

Every OCR engine (ML Kit on Android, Apple Vision on iOS, an open-source engine, a remote
service) hands its result to the core in this format, so that the core does not depend on any
engine. The Rust types are `zettel_scan_core::ocr::{OcrResult, OcrFragment, BBox}`.

## Version 1

```json
{
  "schema_version": 1,
  "engine": "mlkit",
  "image_width": 1000,
  "image_height": 3000,
  "fragments": [
    { "text": "Milch", "bbox": { "x": 0.05, "y": 0.3, "w": 0.1, "h": 0.01 }, "confidence": 0.98 },
    { "text": "1,49", "bbox": { "x": 0.8, "y": 0.3, "w": 0.08, "h": 0.01 }, "confidence": null }
  ]
}
```

| Field | Type | Meaning |
|---|---|---|
| `schema_version` | integer | `1`. Readers reject versions they do not know. |
| `engine` | string | Who recognized the text: `"mlkit"`, `"apple-vision"`, `"ocrs"`, `"remote:<name>"`, .. |
| `image_width`, `image_height` | integer | Size of the recognized image in pixels. |
| `fragments` | array | The recognized text pieces, in any order. |
| `fragments[].text` | string | The text as recognized. |
| `fragments[].bbox` | object | Axis-aligned box, `x`/`w` as fractions of the image's width, `y`/`h` of its height (`0.0..=1.0`), origin **top-left**. |
| `fragments[].confidence` | number or `null` | The engine's confidence in `0.0..=1.0`; `null` if it gives none. |

- Fragments are **lines or elements** (words), whatever the engine gives; the core rebuilds the
  receipt's rows itself (`zettel_scan_core::rows::rebuild`), also when the photo is slightly
  skewed. Engines need not merge or order fragments.
- Engines whose origin is bottom-left (Apple Vision) convert in their adapter:
  `y = 1 - y_vision - h`.

A change that old readers would misread bumps `schema_version`.
