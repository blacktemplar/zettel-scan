//! Builders for test data.

use std::str::FromStr;

use jiff::civil::{DateTime, date};
use rust_decimal::Decimal;

use crate::{
    ocr::{BBox, OcrFragment, OcrResult, SchemaVersion},
    qr::{QrPayment, QrPaymentMethod, QrReceiptData, QrReceiptKind, ReceiptQrParser},
    receipt::{ReceiptInput, VatAmount},
};

/// The amount of `text`, e.g. `"12.34"`.
pub(crate) fn amount(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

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

/// Builds a [`ReceiptInput`] line by line, top to bottom, without QR codes or photo time.
#[derive(Debug, Default)]
pub(crate) struct ReceiptBuilder {
    ocr: OcrBuilder,
    lines: usize,
    qr_payloads: Vec<String>,
    captured_at: Option<DateTime>,
}

impl ReceiptBuilder {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// A line of one fragment with confidence 0.95.
    pub(crate) fn line(self, text: &str) -> Self {
        self.line_with_confidence(text, Some(0.95))
    }

    pub(crate) fn line_with_confidence(mut self, text: &str, confidence: Option<f32>) -> Self {
        let mut fragment = fragment(text).at(0.1, 0.02 * (self.lines + 1) as f32);
        if let Some(confidence) = confidence {
            fragment = fragment.confidence(confidence);
        }
        self.ocr = self.ocr.fragment(fragment);
        self.lines += 1;
        self
    }

    pub(crate) fn lines(self, texts: &[&str]) -> Self {
        texts.iter().fold(self, |receipt, text| receipt.line(text))
    }

    pub(crate) fn qr(mut self, payload: &str) -> Self {
        self.qr_payloads.push(payload.to_owned());
        self
    }

    pub(crate) fn captured_at(mut self, captured_at: DateTime) -> Self {
        self.captured_at = Some(captured_at);
        self
    }

    pub(crate) fn build(self) -> ReceiptInput {
        ReceiptInput {
            ocr: self.ocr.build(),
            qr_payloads: self.qr_payloads,
            captured_at: self.captured_at,
        }
    }
}

/// Builds [`QrReceiptData`]: by default a sale of 10.00 on 2026-12-01 12:00, without VAT,
/// register id or payments.
#[derive(Debug, Clone)]
pub(crate) struct QrBuilder(pub(crate) QrReceiptData);

impl QrBuilder {
    pub(crate) fn new() -> Self {
        QrBuilder(QrReceiptData {
            datetime: date(2026, 12, 1).at(12, 0, 0, 0),
            total: amount("10.00"),
            vat: Vec::new(),
            register_id: None,
            kind: QrReceiptKind::Sale,
            payments: Vec::new(),
        })
    }

    pub(crate) fn datetime(mut self, datetime: DateTime) -> Self {
        self.0.datetime = datetime;
        self
    }

    pub(crate) fn total(mut self, total: &str) -> Self {
        self.0.total = amount(total);
        self
    }

    pub(crate) fn vat(mut self, vat: VatAmount) -> Self {
        self.0.vat.push(vat);
        self
    }

    pub(crate) fn register_id(mut self, id: &str) -> Self {
        self.0.register_id = Some(id.to_owned());
        self
    }

    pub(crate) fn kind(mut self, kind: QrReceiptKind) -> Self {
        self.0.kind = kind;
        self
    }

    pub(crate) fn payment(mut self, method: QrPaymentMethod) -> Self {
        self.0.payments.push(QrPayment {
            method,
            amount: self.0.total,
            currency: None,
        });
        self
    }
}

/// Reads the payload `"qr"` as its data.
pub(crate) struct FakeQrParser(pub(crate) QrReceiptData);

impl ReceiptQrParser for FakeQrParser {
    fn parse(&self, payload: &str) -> Option<QrReceiptData> {
        (payload == "qr").then(|| self.0.clone())
    }
}
