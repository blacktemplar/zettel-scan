//! The German receipt code of the DSFinV-K (KassenSichV).

use std::sync::LazyLock;

use jiff::{
    Timestamp,
    civil::{Date, DateTime, date},
    tz::TimeZone,
};
use rust_decimal::Decimal;
use zettel_scan_core::{
    amount::DecimalSeparator,
    qr::{QrPayment, QrPaymentMethod, QrReceiptData, QrReceiptKind, ReceiptQrParser},
    receipt::VatAmount,
};

use super::{exact_amount, is_base64};

/// Parses the QR code that German cash registers print on receipts (DSFinV-K, Anhang I), 12
/// fields separated by `;`: `V0`, register serial number, `Kassenbeleg-V1`, process data
/// (`<type>^<5 gross amounts>^<payments>`), transaction number, signature counter, start and end
/// time (ISO 8601, UTC), signature algorithm, log time format, signature, public key.
///
/// The receipt's date-time is the end time in German time. The signature is not verified. A
/// VAT rate is `None` in the second half of 2020, when the slots of 19 % and 7 % held 16 % and
/// 5 %.
#[derive(Debug, Clone, Copy, Default)]
pub struct DsfinvkParser;

impl ReceiptQrParser for DsfinvkParser {
    fn parse(&self, payload: &str) -> Option<QrReceiptData> {
        let fields: Vec<&str> = payload.split(';').collect();
        let [
            "V0",
            register_serial,
            process_type,
            process_data,
            transaction_number,
            signature_counter,
            start_time,
            end_time,
            signature_algorithm,
            log_time_format,
            signature,
            public_key,
        ] = fields[..]
        else {
            return None;
        };

        // Some registers print `KassenBeleg-V1`.
        if !process_type.eq_ignore_ascii_case("Kassenbeleg-V1")
            || register_serial.is_empty()
            || !is_number(transaction_number)
            || !is_number(signature_counter)
            || signature_algorithm.is_empty()
            || log_time_format.is_empty()
            || !is_base64(signature)
            || !is_base64(public_key)
        {
            return None;
        }
        parse_time(start_time)?;
        let datetime = parse_time(end_time)?;

        let [kind, amounts, payments] = process_data.split('^').collect::<Vec<_>>()[..] else {
            return None;
        };
        let kind = match kind {
            "Beleg" => QrReceiptKind::Sale,
            "AVTraining" => QrReceiptKind::Training,
            "AVBelegstorno" => QrReceiptKind::Cancellation,
            // Transfers, orders, aborted receipts, invoices, ..: no purchase paid at the till.
            _ => return None,
        };

        let amounts: Vec<&str> = amounts.split('_').collect();
        if amounts.len() != SLOT_RATES.len() {
            return None;
        }
        let mut total = Decimal::ZERO;
        let mut vat = Vec::new();
        for (text, rate) in amounts.into_iter().zip(SLOT_RATES) {
            let gross = exact_amount(text, DecimalSeparator::Dot)?;
            total = total.checked_add(gross)?;
            if !gross.is_zero() {
                vat.push(VatAmount {
                    rate: rate.on(datetime.date()),
                    gross,
                });
            }
        }

        let payments = if payments.is_empty() {
            Vec::new()
        } else {
            payments
                .split('_')
                .map(parse_payment)
                .collect::<Option<_>>()?
        };

        Some(QrReceiptData {
            datetime,
            total,
            vat,
            register_id: Some(register_serial.to_owned()),
            kind,
            payments,
        })
    }
}

/// The rates of the five amount slots, in their order in the code.
const SLOT_RATES: [SlotRate; 5] = [
    SlotRate::Changed(19, 0),
    SlotRate::Changed(7, 0),
    SlotRate::Fixed(107, 1),
    SlotRate::Fixed(55, 1),
    SlotRate::Fixed(0, 0),
];

/// When the slots of 19 % and 7 % held 16 % and 5 %.
const REDUCED_RATES: (Date, Date) = (date(2020, 7, 1), date(2020, 12, 31));

/// A slot's rate as mantissa and scale.
#[derive(Debug, Clone, Copy)]
enum SlotRate {
    Fixed(i64, u32),
    /// Different during [`REDUCED_RATES`].
    Changed(i64, u32),
}

impl SlotRate {
    /// The rate on a receipt of `date`, `None` if unknown.
    fn on(self, date: Date) -> Option<Decimal> {
        match self {
            SlotRate::Changed(..) if (REDUCED_RATES.0..=REDUCED_RATES.1).contains(&date) => None,
            SlotRate::Fixed(num, scale) | SlotRate::Changed(num, scale) => {
                Some(Decimal::new(num, scale))
            }
        }
    }
}

/// German time: CET, CEST from the last Sunday of March to the last Sunday of October (the EU rule
/// since 1996), so no time zone database is needed.
static GERMAN_TIME: LazyLock<Option<TimeZone>> =
    LazyLock::new(|| TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").ok());

/// An ISO 8601 time with offset (`2019-07-10T18:41:04.000Z`) in German time.
fn parse_time(text: &str) -> Option<DateTime> {
    let timestamp: Timestamp = text.parse().ok()?;
    let tz = GERMAN_TIME.as_ref()?;
    Some(tz.to_datetime(timestamp))
}

/// `<amount>:Bar` or `<amount>:Unbar`, optionally followed by `:<currency>`.
fn parse_payment(text: &str) -> Option<QrPayment> {
    let mut parts = text.split(':');
    let amount = exact_amount(parts.next()?, DecimalSeparator::Dot)?;
    let method = match parts.next()? {
        "Bar" => QrPaymentMethod::Cash,
        "Unbar" => QrPaymentMethod::NonCash,
        _ => return None,
    };
    let currency = match parts.next() {
        None => None,
        Some(code) if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) => {
            Some(code.to_owned())
        }
        Some(_) => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(QrPayment {
        method,
        amount,
        currency,
    })
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests;
