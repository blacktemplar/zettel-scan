//! Receipt data from country-specific QR codes, and the parsers of the codes we know.

mod at;
mod de;

use jiff::civil::DateTime;
use rust_decimal::Decimal;

pub use self::{at::RksvParser, de::DsfinvkParser};
use crate::receipt::VatAmount;

/// The parsers of every receipt code we know; a payload's format tells which one reads it.
pub const PARSERS: &[&(dyn ReceiptQrParser + Sync)] = &[&RksvParser, &DsfinvkParser];

/// Parses the QR code payload of one country's receipts (e.g. the Austrian RKSV code).
pub trait ReceiptQrParser {
    /// The receipt data in `payload`; `None` if it is not a receipt code this parser knows or is
    /// malformed. Never panics.
    fn parse(&self, payload: &str) -> Option<QrReceiptData>;
}

impl<T: ReceiptQrParser + ?Sized> ReceiptQrParser for &T {
    fn parse(&self, payload: &str) -> Option<QrReceiptData> {
        (**self).parse(payload)
    }
}

/// What a receipt's QR code says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrReceiptData {
    /// When the receipt was issued, in receipt-local time.
    pub datetime: DateTime,
    /// The gross total; negative on a cancellation.
    pub total: Decimal,
    /// The gross amounts per VAT rate, only the non-zero ones.
    pub vat: Vec<VatAmount>,
    /// The cash register's id, stable per shop, if the code has one.
    pub register_id: Option<String>,
    pub kind: QrReceiptKind,
    /// How the total was paid; empty if the code does not say.
    pub payments: Vec<QrPayment>,
}

/// What kind of transaction a receipt's QR code records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QrReceiptKind {
    /// An ordinary sale.
    Sale,
    /// A training receipt: nothing was sold.
    Training,
    /// A cancellation (storno) of an earlier sale.
    Cancellation,
}

/// One payment of a receipt, as its QR code records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrPayment {
    pub method: QrPaymentMethod,
    /// In `currency`.
    pub amount: Decimal,
    /// ISO 4217 code as the QR code names it; `None` if it names none: the receipt's currency.
    pub currency: Option<String>,
}

/// How a payment was made, as far as a QR code tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QrPaymentMethod {
    Cash,
    /// Card or other non-cash payment.
    NonCash,
}

/// `text` as an amount if it is exactly one: an optional `-`, digits, `separator`, two digits.
fn exact_amount(text: &str, separator: char) -> Option<Decimal> {
    let (int, frac) = text.split_once(separator)?;
    let digits = int.strip_prefix('-').unwrap_or(int);
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(digits) || frac.len() != 2 || !all_digits(frac) {
        return None;
    }
    format!("{int}.{frac}").parse().ok()
}

/// Non-empty and only of Base64 characters (either alphabet) and padding.
fn is_base64(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'_' | b'='))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn amount(text: &str) -> Option<Decimal> {
        exact_amount(text, ',')
    }

    #[test]
    fn exact_amount_reads_signed_amounts_with_two_decimals() {
        assert_eq!(amount("12,34"), Some(Decimal::new(1234, 2)));
        assert_eq!(amount("-0,50"), Some(Decimal::new(-50, 2)));
        assert_eq!(amount("0,00"), Some(Decimal::ZERO));
    }

    #[test]
    fn exact_amount_rejects_anything_else() {
        for text in [
            "", "12", "12,3", "12,345", ",34", "-,34", "+1,00", "1.000,00", " 1,00", "1,00 ",
            "1,0a", "--1,00", "1.00",
        ] {
            assert_eq!(amount(text), None, "{text:?}");
        }
    }

    #[test]
    fn exact_amount_rejects_amounts_beyond_decimal() {
        assert_eq!(amount(&format!("{},00", "9".repeat(40))), None);
    }
}
