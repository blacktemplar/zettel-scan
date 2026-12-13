//! The pipeline's input ([`ReceiptInput`]) and output ([`ParsedReceipt`]).

use jiff::civil::DateTime;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::{
    backends::BookingId,
    ledger::{LedgerMatch, MerchantKey},
    ocr::OcrResult,
};

/// Everything captured of one receipt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReceiptInput {
    pub ocr: OcrResult,
    /// Raw decoded QR code payloads, possibly none.
    pub qr_payloads: Vec<String>,
    /// When the photo was taken (receipt-local time); only a fallback for the receipt's date.
    pub captured_at: Option<DateTime>,
}

/// What the pipeline extracted from a receipt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedReceipt {
    /// The merchant's name as read.
    pub merchant: Field<String>,
    /// What identifies the merchant besides its name, most specific first.
    #[serde(default)]
    pub merchant_keys: Vec<MerchantKey>,
    pub date: Field<DateTime>,
    pub total: Field<Decimal>,
    /// ISO 4217 code: the receipt's, else the configured one.
    pub currency: String,
    pub payment: Field<PaymentMethod>,
    /// The last four digits of the card paid with, if printed.
    pub card_last4: Option<CardLast4>,
    pub line_items: Vec<LineItem>,
    /// Per VAT rate, from the QR code when there is one.
    pub vat_breakdown: Vec<VatAmount>,
    pub category: Field<String>,
    pub description: String,
    /// The merchant in the ledger and its history, once looked up there
    /// ([`ledger::settle`](crate::ledger::settle)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledger: Option<LedgerMatch>,
    /// Why the receipt needs the user's review; empty if it is safe to book automatically.
    pub review_reasons: Vec<ReviewReason>,
}

impl ParsedReceipt {
    /// Whether the receipt must not be booked without review: one of its review reasons is
    /// blocking.
    pub fn needs_review(&self) -> bool {
        self.review_reasons.iter().any(ReviewReason::is_blocking)
    }
}

/// An extracted value with where it came from and how sure the pipeline is of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field<T> {
    /// `None` if no source yielded a value.
    pub value: Option<T>,
    pub source: FieldSource,
    /// In `0.0..=1.0`.
    pub confidence: f32,
}

impl<T> Field<T> {
    pub(crate) fn new(value: T, source: FieldSource, confidence: f32) -> Self {
        Field {
            value: Some(value),
            source,
            confidence,
        }
    }

    pub(crate) fn none(source: FieldSource) -> Self {
        Field {
            value: None,
            source,
            confidence: 0.0,
        }
    }
}

/// Where a [`Field`]'s value came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldSource {
    QrCode,
    Rule,
    /// The ledger: the merchant's earlier bookings (with an LLM's choice among them).
    Ledger,
    UserInput,
    /// The photo's metadata (such as when it was taken).
    Photo,
    /// An LLM's answer.
    Llm,
}

/// How a receipt was paid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentMethod {
    Cash,
    DebitCard,
    CreditCard,
    Unknown,
}

/// The last four digits of a card number: exactly four ASCII digits.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CardLast4(String);

impl CardLast4 {
    /// `digits` if they are exactly four ASCII digits.
    pub fn new(digits: &str) -> Option<Self> {
        (digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| CardLast4(digits.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CardLast4 {
    type Error = String;

    fn try_from(digits: String) -> Result<Self, Self::Error> {
        CardLast4::new(&digits).ok_or_else(|| format!("{digits:?} is not four ASCII digits"))
    }
}

impl From<CardLast4> for String {
    fn from(digits: CardLast4) -> Self {
        digits.0
    }
}

/// One item line of a receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineItem {
    /// The row's text as recognized, without its amount.
    pub text: String,
    pub amount: Option<Decimal>,
}

/// The gross amount paid at one VAT rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VatAmount {
    /// In percent, e.g. `20` for 20 %; `None` if the source does not say which rate.
    pub rate: Option<Decimal>,
    /// Including VAT.
    pub gross: Decimal,
}

/// Why a parsed receipt needs the user's review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewReason {
    /// No total was found.
    MissingTotal,
    /// The LLM's total is printed nowhere on the receipt.
    TotalNotPrinted,
    /// The amount handed over less the change is not the total.
    PaymentMismatch { paid: Decimal, total: Decimal },
    /// No total was read; it is the amount handed over less the change.
    TotalFromPayment,
    /// The QR code's total differs from the printed one; the QR code's is used.
    TotalMismatch { qr: Decimal, ocr: Decimal },
    /// No date was found, not even the photo's.
    MissingDate,
    /// The LLM's date is printed nowhere on the receipt.
    DateNotPrinted,
    /// The date is the photo's, none was found on the receipt.
    DateFromPhoto,
    /// The date found is in the future or more than a year old.
    ImplausibleDate,
    /// No payment method was recognized.
    UnknownPayment,
    /// Keywords of more than one payment method were found.
    AmbiguousPayment,
    /// The merchant is the name read; the ledger was not asked.
    MerchantGuess,
    /// The merchant is the ledger's the LLM chose among those similar to the name read.
    MerchantSuggested,
    /// No merchant of the ledger is the receipt's: a new one, named as read.
    NewMerchant,
    /// No category was found.
    NoCategory,
    /// The category is the LLM's suggestion.
    CategorySuggested,
    /// The QR code marks a training receipt: nothing was sold.
    TrainingReceipt,
    /// The QR code marks a cancellation (storno) of an earlier sale.
    CancellationReceipt,
    /// Bookings of the same day, amount and currency exist: the receipt may be booked already.
    PossibleDuplicate { bookings: Vec<BookingId> },
}

impl ReviewReason {
    /// Whether the receipt must not be booked without review: a field that must be right (total,
    /// date, account, category) is uncertain or missing. The other reasons are informational.
    pub fn is_blocking(&self) -> bool {
        match self {
            ReviewReason::MissingTotal
            | ReviewReason::TotalNotPrinted
            | ReviewReason::PaymentMismatch { .. }
            | ReviewReason::TotalFromPayment
            | ReviewReason::DateNotPrinted
            | ReviewReason::CategorySuggested
            | ReviewReason::MissingDate
            | ReviewReason::DateFromPhoto
            | ReviewReason::ImplausibleDate
            | ReviewReason::UnknownPayment
            | ReviewReason::AmbiguousPayment
            | ReviewReason::NoCategory
            | ReviewReason::MerchantSuggested
            | ReviewReason::NewMerchant
            | ReviewReason::TrainingReceipt
            | ReviewReason::CancellationReceipt
            | ReviewReason::PossibleDuplicate { .. } => true,
            ReviewReason::TotalMismatch { .. } | ReviewReason::MerchantGuess => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use serde_json::json;

    use super::*;

    #[test]
    fn amounts_serialize_as_strings() {
        let vat = VatAmount {
            rate: Some(Decimal::from(20)),
            gross: Decimal::from_str("12.34").unwrap(),
        };

        assert_eq!(
            serde_json::to_value(vat).unwrap(),
            json!({ "rate": "20", "gross": "12.34" })
        );
    }

    #[test]
    fn field_round_trips_through_json() {
        let field = Field {
            value: Some(PaymentMethod::DebitCard),
            source: FieldSource::Llm,
            confidence: 0.5,
        };

        let json = serde_json::to_value(&field).unwrap();

        assert_eq!(
            json,
            json!({ "value": "debit_card", "source": "llm", "confidence": 0.5 })
        );
        assert_eq!(
            serde_json::from_value::<Field<PaymentMethod>>(json).unwrap(),
            field
        );
    }

    #[test]
    fn dates_serialize_as_iso_8601() {
        let input = json!({
            "ocr": { "schema_version": 1, "engine": "mlkit", "image_width": 1,
                     "image_height": 1, "fragments": [] },
            "qr_payloads": [],
            "captured_at": "2026-12-10T14:30:00",
        });

        let parsed: ReceiptInput = serde_json::from_value(input.clone()).unwrap();

        assert_eq!(
            parsed.captured_at,
            Some(jiff::civil::date(2026, 12, 10).at(14, 30, 0, 0))
        );
        assert_eq!(serde_json::to_value(&parsed).unwrap(), input);
    }
}
