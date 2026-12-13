//! Builders for test data.

use std::{collections::HashMap, str::FromStr};

use jiff::civil::{DateTime, date};
use rust_decimal::Decimal;

use crate::{
    backends::{BookedReceipt, ReceiptSource},
    config::AccountRef,
    flow::{Flow, FlowError, IoOp, IoResult},
    ledger::Merchant,
    ocr::{BBox, OcrFragment, OcrResult, SchemaVersion},
    qr::{QrPayment, QrPaymentMethod, QrReceiptData, QrReceiptKind, ReceiptQrParser},
    receipt::{
        CardLast4, Field, FieldSource, ParsedReceipt, PaymentMethod, ReceiptInput, ReviewReason,
        VatAmount,
    },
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

/// Runs `flow`, answering its operations with `results` in order: the operations it asked for and
/// its output.
///
/// # Panics
///
/// If the flow asks for more operations than there are results, or for fewer.
pub(crate) fn run_scripted<T: 'static>(
    flow: Flow<T>,
    results: impl IntoIterator<Item = IoResult>,
) -> (Vec<IoOp>, Result<T, FlowError>) {
    let mut results = results.into_iter();
    let mut ops = Vec::new();
    let output = flow.run(|op| {
        let result = results
            .next()
            .unwrap_or_else(|| panic!("no result scripted for {op:?}"));
        ops.push(op);
        result
    });
    assert!(results.next().is_none(), "results left over");
    (ops, output)
}

/// A file system in memory performing [`IoOp`]s; a blob is written as its handle's bytes.
#[derive(Debug, Default)]
pub(crate) struct MemoryFiles {
    pub(crate) files: HashMap<String, Vec<u8>>,
}

impl MemoryFiles {
    pub(crate) fn perform(&mut self, op: IoOp) -> IoResult {
        match op {
            IoOp::ReadFile { path } => match self.files.get(&path) {
                Some(contents) => IoResult::FileContents(contents.clone()),
                None => IoResult::FileMissing,
            },
            IoOp::AppendFile { path, data } => {
                self.files.entry(path).or_default().extend(data);
                IoResult::FileWritten
            }
            IoOp::WriteBlob { path, blob } => {
                self.files.insert(path, blob.0.into_bytes());
                IoResult::FileWritten
            }
            IoOp::Http(request) => panic!("no HTTP in a file system: {request:?}"),
        }
    }

    /// The file at `path` as text.
    pub(crate) fn text(&self, path: &str) -> &str {
        std::str::from_utf8(&self.files[path]).unwrap()
    }
}

/// An account named `name` with the id `id`.
pub(crate) fn account(id: &str, name: &str) -> AccountRef {
    AccountRef {
        id: id.to_owned(),
        name: name.to_owned(),
    }
}

/// Builds a [`ParsedReceipt`]: by default of the LLM, with nothing found and no review reasons,
/// in EUR.
#[derive(Debug)]
pub(crate) struct ParsedBuilder(ParsedReceipt);

impl ParsedBuilder {
    pub(crate) fn new() -> Self {
        ParsedBuilder(ParsedReceipt {
            merchant: Field::none(FieldSource::Llm),
            merchant_keys: Vec::new(),
            date: Field::none(FieldSource::Llm),
            total: Field::none(FieldSource::Llm),
            currency: "EUR".to_owned(),
            payment: Field::none(FieldSource::Llm),
            card_last4: None,
            line_items: Vec::new(),
            vat_breakdown: Vec::new(),
            category: Field::none(FieldSource::Llm),
            description: String::new(),
            ledger: None,
            review_reasons: Vec::new(),
        })
    }

    /// With merchant, date and total found, so that it can be booked given an account.
    pub(crate) fn complete() -> Self {
        Self::new()
            .merchant("SPAR")
            .date(date(2026, 12, 10).at(14, 30, 0, 0))
            .total("12.34")
    }

    pub(crate) fn merchant(mut self, merchant: &str) -> Self {
        self.0.merchant = Field::new(merchant.to_owned(), FieldSource::Llm, 1.0);
        self
    }

    pub(crate) fn date(mut self, date: DateTime) -> Self {
        self.0.date = Field::new(date, FieldSource::Llm, 1.0);
        self
    }

    pub(crate) fn total(mut self, total: &str) -> Self {
        self.0.total = Field::new(amount(total), FieldSource::Llm, 1.0);
        self
    }

    pub(crate) fn payment(mut self, payment: PaymentMethod) -> Self {
        self.0.payment = Field::new(payment, FieldSource::Llm, 1.0);
        self
    }

    pub(crate) fn card(mut self, last4: &str) -> Self {
        self.0.card_last4 = CardLast4::new(last4);
        self
    }

    pub(crate) fn category(mut self, category: &str) -> Self {
        self.0.category = Field::new(category.to_owned(), FieldSource::Llm, 1.0);
        self
    }

    pub(crate) fn description(mut self, description: &str) -> Self {
        self.0.description = description.to_owned();
        self
    }

    pub(crate) fn reason(mut self, reason: ReviewReason) -> Self {
        self.0.review_reasons.push(reason);
        self
    }

    pub(crate) fn build(self) -> ParsedReceipt {
        self.0
    }
}

/// Builds a [`BookedReceipt`]: by default 12.34 EUR at SPAR on 2026-12-10 14:30, from the account
/// `cash`, with the receipt id `r1`.
#[derive(Debug)]
pub(crate) struct BookedBuilder(BookedReceipt);

impl BookedBuilder {
    pub(crate) fn new() -> Self {
        BookedBuilder(BookedReceipt {
            date: date(2026, 12, 10).at(14, 30, 0, 0),
            amount: amount("12.34"),
            currency: "EUR".to_owned(),
            account: account("cash", "Cash"),
            merchant: Merchant::New("SPAR".to_owned()),
            merchant_keys: Vec::new(),
            category: None,
            description: String::new(),
            line_items: Vec::new(),
            tags: Vec::new(),
            source: source(),
        })
    }

    pub(crate) fn receipt_id(mut self, id: &str) -> Self {
        self.0.source.receipt_id = id.to_owned();
        self
    }

    pub(crate) fn date(mut self, date: DateTime) -> Self {
        self.0.date = date;
        self
    }

    pub(crate) fn amount(mut self, total: &str) -> Self {
        self.0.amount = amount(total);
        self
    }

    pub(crate) fn category(mut self, category: &str) -> Self {
        self.0.category = Some(category.to_owned());
        self
    }

    pub(crate) fn merchant(mut self, merchant: Merchant) -> Self {
        self.0.merchant = merchant;
        self
    }

    /// With the key `key` (its text form) too.
    pub(crate) fn key(mut self, key: &str) -> Self {
        self.0.merchant_keys.push(key.parse().unwrap());
        self
    }

    pub(crate) fn build(self) -> BookedReceipt {
        self.0
    }
}

/// A [`ReceiptSource`] with the receipt id `r1`.
pub(crate) fn source() -> ReceiptSource {
    ReceiptSource {
        receipt_id: "r1".to_owned(),
        app_version: "0.1.0".to_owned(),
        ocr_engine: "test".to_owned(),
        llm_model: None,
        qr_code: false,
    }
}
