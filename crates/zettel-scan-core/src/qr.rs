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
