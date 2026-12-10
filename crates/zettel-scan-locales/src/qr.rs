//! Parsers of the receipt QR codes of the built-in locales.

mod at;
mod de;

use rust_decimal::Decimal;
use zettel_scan_core::{amount::DecimalSeparator, qr::ReceiptQrParser};

pub use self::{at::RksvParser, de::DsfinvkParser};

/// The QR code parser of the built-in locale `code`, if its receipts have a code we parse.
pub fn parser(code: &str) -> Option<&'static (dyn ReceiptQrParser + Sync)> {
    match code {
        "at" => Some(&RksvParser),
        "de" => Some(&DsfinvkParser),
        _ => None,
    }
}

/// `text` as an amount if it is exactly one: an optional `-`, digits, `separator`, two digits.
fn exact_amount(text: &str, separator: DecimalSeparator) -> Option<Decimal> {
    let (int, frac) = text.split_once(separator.as_char())?;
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
        exact_amount(text, DecimalSeparator::Comma)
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

    #[test]
    fn parser_is_there_for_at_and_de_only() {
        assert!(parser("at").is_some());
        assert!(parser("de").is_some());
        assert!(parser("xx").is_none());
    }
}
