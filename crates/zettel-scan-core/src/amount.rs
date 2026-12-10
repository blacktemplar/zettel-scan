//! Amounts printed on receipts.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// The character between the units and the cents of an amount.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DecimalSeparator {
    #[serde(rename = ",")]
    Comma,
    #[serde(rename = ".")]
    Dot,
}

impl DecimalSeparator {
    /// The separator as a character.
    pub fn as_char(self) -> char {
        match self {
            DecimalSeparator::Comma => ',',
            DecimalSeparator::Dot => '.',
        }
    }
}

/// An amount at the end of a line, with the text before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrailingAmount<'a> {
    pub amount: Decimal,
    /// The text before the amount, without trailing whitespace.
    pub label: &'a str,
}

/// Finds an amount at the end of `line`: 1 to 5 digits, `separator`, 2 digits, preceded by the
/// start of the line or whitespace. A minus directly before or after it makes it negative
/// (`-0,50`, `0,50-`); a tax class marker after it (one uppercase ASCII letter or `*`, after
/// whitespace) is skipped.
///
/// Thousands separators are not supported: `1.234,56` yields `None`, not `234,56`.
pub fn trailing_amount(line: &str, separator: DecimalSeparator) -> Option<TrailingAmount<'_>> {
    let mut rest = strip_tax_marker(line.trim_end());
    let mut negative = false;
    if let Some(stripped) = rest.strip_suffix('-') {
        rest = stripped;
        negative = true;
    }

    let (rest, cents) = split_digits_suffix(rest);
    if cents.len() != 2 {
        return None;
    }
    let rest = rest.strip_suffix(separator.as_char())?;
    let (mut rest, units) = split_digits_suffix(rest);
    if !(1..=5).contains(&units.len()) {
        return None;
    }
    if !negative && let Some(stripped) = rest.strip_suffix('-') {
        rest = stripped;
        negative = true;
    }
    if rest.chars().next_back().is_some_and(|c| !c.is_whitespace()) {
        return None;
    }

    let mantissa = digits_value(units) * 100 + digits_value(cents);
    let mantissa = if negative { -mantissa } else { mantissa };
    Some(TrailingAmount {
        amount: Decimal::new(mantissa, 2),
        label: rest.trim_end(),
    })
}

/// Strips a trailing tax class marker (`" A"`, `" *"`) from `line`, if it has one.
fn strip_tax_marker(line: &str) -> &str {
    let mut chars = line.chars().rev();
    let is_marker = chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == '*')
        && chars.next().is_some_and(char::is_whitespace);
    if is_marker {
        // The marker is ASCII, so one byte.
        line[..line.len() - 1].trim_end()
    } else {
        line
    }
}

/// Splits `text` into everything before its trailing ASCII digits and those digits.
fn split_digits_suffix(text: &str) -> (&str, &str) {
    let digits_start = text.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    text.split_at(digits_start)
}

/// The value of at most 7 ASCII digits.
fn digits_value(digits: &str) -> i64 {
    digits
        .bytes()
        .fold(0, |value, digit| value * 10 + i64::from(digit - b'0'))
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn amount(text: &str) -> Decimal {
        Decimal::from_str(text).unwrap()
    }

    #[test]
    fn finds_an_amount_after_a_label() {
        let found = trailing_amount("Milch 3,5%  1,49", DecimalSeparator::Comma).unwrap();

        assert_eq!(
            found,
            TrailingAmount {
                amount: amount("1.49"),
                label: "Milch 3,5%"
            }
        );
    }

    #[test]
    fn finds_an_amount_alone_on_its_line() {
        let found = trailing_amount("12345,67", DecimalSeparator::Comma).unwrap();

        assert_eq!(
            found,
            TrailingAmount {
                amount: amount("12345.67"),
                label: ""
            }
        );
    }

    #[test]
    fn uses_the_given_separator() {
        assert_eq!(
            trailing_amount("Milk 1.49", DecimalSeparator::Dot).map(|found| found.amount),
            Some(amount("1.49"))
        );
        assert_eq!(trailing_amount("Milk 1.49", DecimalSeparator::Comma), None);
    }

    #[test]
    fn reads_a_minus_before_or_after_the_amount() {
        for line in ["Rabatt -0,50", "Rabatt 0,50-"] {
            let found = trailing_amount(line, DecimalSeparator::Comma).unwrap();

            assert_eq!(
                found,
                TrailingAmount {
                    amount: amount("-0.50"),
                    label: "Rabatt"
                }
            );
        }
    }

    #[test]
    fn skips_a_tax_class_marker() {
        for line in ["Brot 2,99 A", "Brot 2,99 *", "Brot 2,99  B  "] {
            let found = trailing_amount(line, DecimalSeparator::Comma).unwrap();

            assert_eq!(
                found,
                TrailingAmount {
                    amount: amount("2.99"),
                    label: "Brot"
                }
            );
        }
    }

    #[test]
    fn rejects_what_is_not_a_trailing_amount() {
        for line in [
            "",
            "Milch",
            "1,49 Milch",
            "Milch 1,4",
            "Milch 1,499",
            "Milch 123456,00",
            "Summe 1.234,56",
            "Milch1,49",
            "Milch 1,49 EUR",
            "Milch 1,49A",
            "Milch ,49",
            "Rabatt -0,50-",
        ] {
            assert_eq!(
                trailing_amount(line, DecimalSeparator::Comma),
                None,
                "{line:?}"
            );
        }
    }

    #[test]
    fn separator_deserializes_from_its_character() {
        let separator: DecimalSeparator = serde_json::from_str(r#"",""#).unwrap();

        assert_eq!(separator, DecimalSeparator::Comma);
    }
}
