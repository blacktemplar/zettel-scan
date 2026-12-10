//! Receipt data from country-specific QR codes.

use jiff::civil::DateTime;
use rust_decimal::Decimal;

use crate::receipt::VatAmount;

/// Parses the QR code payload of one country's receipts (e.g. the Austrian RKSV code).
pub trait ReceiptQrParser {
    /// The receipt data in `payload`; `None` if it is not a receipt code this parser knows or is
    /// malformed. Never panics.
    fn parse(&self, payload: &str) -> Option<QrReceiptData>;
}

/// What a receipt's QR code says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrReceiptData {
    /// When the receipt was issued, in receipt-local time.
    pub datetime: DateTime,
    /// The gross total.
    pub total: Decimal,
    /// The gross amounts per VAT rate.
    pub vat: Vec<VatAmount>,
    /// The cash register's id, stable per shop, if the code has one.
    pub register_id: Option<String>,
}
