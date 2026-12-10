//! Amounts printed on receipts.

use std::sync::LazyLock;

use regex::Regex;
use rust_decimal::Decimal;

/// The character between the units and the cents of an amount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecimalSeparator {
    Comma,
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

/// Finds an amount at the end of `line`: 1 to 5 digits, a decimal separator (`,` or `.`, in
/// any locale: followed by exactly two digits it is no thousands separator), optionally one
/// space (as OCR reads some fonts), 2 digits, preceded by the start of the line or whitespace. A
/// minus directly before or after it makes it negative (`-0,50`, `0,50-`); a `*` directly before
/// it (`*61,40`) and a tax class marker after it (one uppercase ASCII letter or `*`, after
/// whitespace or not: `2,99 A`, `2,99A`) are skipped.
///
/// Thousands separators are not supported: `1.234,56` yields `None`, not `234,56`.
pub fn trailing_amount(line: &str) -> Option<TrailingAmount<'_>> {
    let captures = AMOUNT.captures(line)?;
    let minus_before = captures.name("minus_before").is_some();
    let minus_after = captures.name("minus_after").is_some();
    if minus_before && minus_after {
        return None;
    }
    // Not optional in the regex, so present whenever it matched.
    let (units, cents) = (captures.name("units")?, captures.name("cents")?);
    let mantissa = digits_value(units.as_str()) * 100 + digits_value(cents.as_str());
    let mantissa = if minus_before || minus_after {
        -mantissa
    } else {
        mantissa
    };
    let start = captures.get(0)?.start();
    Some(TrailingAmount {
        amount: Decimal::new(mantissa, 2),
        label: line[..start].trim_end(),
    })
}

/// A trailing amount, preceded by the line start or whitespace, followed by an optional tax class
/// marker. `[0-9]`, not `\d`, which also matches non-ASCII digits.
static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
    // Allowed by AGENTS.md: the pattern is a literal and the tests run the regex.
    Regex::new(
        r"(?x)
        (?:^|\s)
        (?<minus_before>-)?
        \*?
        (?<units>[0-9]{1,5}) [.,] \x20? (?<cents>[0-9]{2})
        (?<minus_after>-)?
        (?:\s*[A-Z*])?  # tax class marker
        \s*$",
    )
    .expect("the amount pattern is valid")
});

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
        let found = trailing_amount("Milch 3,5%  1,49").unwrap();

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
        let found = trailing_amount("12345,67").unwrap();

        assert_eq!(
            found,
            TrailingAmount {
                amount: amount("12345.67"),
                label: ""
            }
        );
    }

    #[test]
    fn reads_a_comma_or_a_dot_as_the_decimal_separator() {
        for line in ["Milch 1,49", "Milch 1.49"] {
            assert_eq!(
                trailing_amount(line).map(|found| found.amount),
                Some(amount("1.49")),
                "{line:?}"
            );
        }
    }

    #[test]
    fn reads_one_space_after_the_separator() {
        // As ocrs reads the dot of some receipt fonts.
        assert_eq!(
            trailing_amount("Summe EUR 54. 13").map(|found| found.amount),
            Some(amount("54.13"))
        );
    }

    #[test]
    fn reads_a_minus_before_or_after_the_amount() {
        for line in ["Rabatt -0,50", "Rabatt 0,50-"] {
            let found = trailing_amount(line).unwrap();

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
        for line in ["Brot 2,99 A", "Brot 2,99 *", "Brot 2,99  B  ", "Brot 2,99A"] {
            let found = trailing_amount(line).unwrap();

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
    fn skips_a_star_before_the_amount() {
        let found = trailing_amount("Bar  *61,40").unwrap();

        assert_eq!(
            found,
            TrailingAmount {
                amount: amount("61.40"),
                label: "Bar"
            }
        );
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
            "Summe 1,234.56",
            "Milch 1.  49",
            "Milch 1 49",
            "Milch1,49",
            "Milch 1,49 EUR",
            "Milch 1,49AB",
            "Milch ,49",
            "Rabatt -0,50-",
        ] {
            assert_eq!(trailing_amount(line), None, "{line:?}");
        }
    }
}
