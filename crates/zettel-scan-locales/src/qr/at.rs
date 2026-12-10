//! The Austrian RKSV receipt code.

use jiff::civil::{Date, DateTime, date};
use rust_decimal::Decimal;
use zettel_scan_core::{
    amount::DecimalSeparator,
    qr::{QrReceiptData, QrReceiptKind, ReceiptQrParser},
    receipt::VatAmount,
};

use super::exact_amount;

/// Parses the machine-readable code that Austrian cash registers print on receipts (RKSV), 13
/// fields each after a `_`: `R1-AT<n>`, register id, receipt number, `YYYY-MM-DDThh:mm:ss`, five
/// gross amounts (`12,34`), turnover counter, certificate, previous signature, signature.
///
/// The signature is not verified. A VAT rate is `None` where the register may have booked another
/// rate into the field (see `docs/decisions.md`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RksvParser;

/// The turnover counter field of a training receipt: Base64 of `TRA`.
const TRAINING: &str = "VFJB";
/// The turnover counter field of a cancellation: Base64 of `STO`.
const CANCELLATION: &str = "U1RP";

impl ReceiptQrParser for RksvParser {
    fn parse(&self, payload: &str) -> Option<QrReceiptData> {
        let fields: Vec<&str> = payload.strip_prefix('_')?.split('_').collect();
        let [
            algorithm,
            register_id,
            receipt_number,
            datetime,
            normal,
            reduced_1,
            reduced_2,
            zero,
            special,
            counter,
            certificate,
            previous_signature,
            signature,
        ] = fields[..]
        else {
            return None;
        };

        let suite = algorithm.strip_prefix("R1-AT")?;
        if suite.is_empty() || !suite.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if [register_id, receipt_number, certificate]
            .iter()
            .any(|f| f.is_empty())
            || ![counter, previous_signature, signature]
                .iter()
                .all(|f| is_base64(f))
        {
            return None;
        }

        let datetime = parse_datetime(datetime)?;
        let mut total = Decimal::ZERO;
        let mut vat = Vec::new();
        for (slot, text) in [
            (Slot::Normal, normal),
            (Slot::Reduced1, reduced_1),
            (Slot::Reduced2, reduced_2),
            (Slot::Zero, zero),
            (Slot::Special, special),
        ] {
            let gross = exact_amount(text, DecimalSeparator::Comma)?;
            total = total.checked_add(gross)?;
            if !gross.is_zero() {
                vat.push(VatAmount {
                    rate: slot.rate(datetime.date()),
                    gross,
                });
            }
        }

        let kind = match counter {
            TRAINING => QrReceiptKind::Training,
            CANCELLATION => QrReceiptKind::Cancellation,
            _ => QrReceiptKind::Sale,
        };

        Some(QrReceiptData {
            datetime,
            total,
            vat,
            register_id: Some(register_id.to_owned()),
            kind,
            payments: Vec::new(),
        })
    }
}

/// The five amount fields, in their order in the code.
#[derive(Debug, Clone, Copy)]
enum Slot {
    Normal,
    Reduced1,
    Reduced2,
    Zero,
    Special,
}

/// When the COVID rate of 5 % applied, which registers could book into any field.
const COVID_RATE: (Date, Date) = (date(2020, 7, 1), date(2021, 12, 31));
/// From when the 4.9 % food rate is booked into `Besonders`, together with 19 %.
const FOOD_RATE_FROM: Date = date(2026, 7, 1);

impl Slot {
    /// The VAT rate of the field on a receipt of `date`, `None` if it is ambiguous.
    fn rate(self, date: Date) -> Option<Decimal> {
        if (COVID_RATE.0..=COVID_RATE.1).contains(&date) {
            return None;
        }
        Some(match self {
            Slot::Normal => Decimal::from(20),
            Slot::Reduced1 => Decimal::from(10),
            Slot::Reduced2 => Decimal::from(13),
            Slot::Zero => Decimal::ZERO,
            Slot::Special if date >= FOOD_RATE_FROM => return None,
            Slot::Special => Decimal::from(19),
        })
    }
}

/// `YYYY-MM-DDThh:mm:ss`, nothing else.
fn parse_datetime(text: &str) -> Option<DateTime> {
    let shape_ok = text.len() == 19
        && text.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            _ => b.is_ascii_digit(),
        });
    if !shape_ok {
        return None;
    }
    DateTime::strptime("%Y-%m-%dT%H:%M:%S", text).ok()
}

/// Non-empty and only of Base64 characters (either alphabet) and padding.
fn is_base64(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'='))
}

#[cfg(test)]
mod tests;
