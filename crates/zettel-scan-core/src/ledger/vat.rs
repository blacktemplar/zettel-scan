//! VAT identification numbers: their shape, their check digit where the country's check is
//! implemented, and finding them in a receipt's text.

use std::{fmt, sync::LazyLock};

use regex::Regex;
use serde::{Deserialize, Serialize};

/// A VAT identification number: its two-letter country prefix and number, without separators,
/// letters upper case. Checked by its check digit where its country's check is implemented
/// ([`VatId::is_checked`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct VatId(String);

/// Why a text is no [`VatId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidVatId {
    /// Not a country prefix and 2 to 13 letters or digits (at least two of them digits), or not
    /// of its country's shape.
    Shape,
    /// Its check digit does not hold.
    CheckDigit,
}

impl fmt::Display for InvalidVatId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            InvalidVatId::Shape => "not shaped like a VAT id",
            InvalidVatId::CheckDigit => "its check digit does not hold",
        })
    }
}

impl std::error::Error for InvalidVatId {}

/// The countries whose check is implemented, by prefix.
const CHECKED: [&str; 2] = ["AT", "DE"];

impl VatId {
    /// `text` as a VAT id: spaces, `-`, `.`, `,` and `/` dropped, letters upper-cased; for a
    /// country whose check is implemented, its shape and check digit checked.
    ///
    /// # Errors
    ///
    /// If it is not shaped like a VAT id or its check digit does not hold.
    pub fn new(text: &str) -> Result<VatId, InvalidVatId> {
        let compact: String = text
            .chars()
            .filter(|c| !matches!(c, ' ' | '-' | '.' | ',' | '/'))
            .flat_map(char::to_uppercase)
            .collect();
        let (country, number) = compact.split_at_checked(2).ok_or(InvalidVatId::Shape)?;
        let shaped = country.chars().all(|c| c.is_ascii_uppercase())
            && (2..=13).contains(&number.len())
            && number.chars().all(|c| c.is_ascii_alphanumeric())
            && number.chars().filter(char::is_ascii_digit).count() >= 2;
        if !shaped {
            return Err(InvalidVatId::Shape);
        }
        match country {
            "AT" => check_at(number)?,
            "DE" => check_de(number)?,
            _ => {}
        }
        Ok(VatId(compact))
    }

    /// Whether its country's check is implemented, so its check digit was checked.
    pub fn is_checked(&self) -> bool {
        CHECKED.contains(&&self.0[..2])
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for VatId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<VatId> for String {
    fn from(id: VatId) -> Self {
        id.0
    }
}

impl TryFrom<String> for VatId {
    type Error = InvalidVatId;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        VatId::new(&text)
    }
}

/// The digits of `number`, if it is `len` ASCII digits.
fn digits(number: &str, len: usize) -> Result<Vec<u32>, InvalidVatId> {
    let digits: Vec<u32> = number.chars().filter_map(|c| c.to_digit(10)).collect();
    if digits.len() == len && number.len() == len {
        Ok(digits)
    } else {
        Err(InvalidVatId::Shape)
    }
}

/// Austria (`ATU` and 8 digits): the 2nd, 4th and 6th digit doubled and replaced by their digit
/// sum, the 7 digits summed to `s`; the 8th is `(96 - s) mod 10`.
fn check_at(number: &str) -> Result<(), InvalidVatId> {
    let digits = digits(number.strip_prefix('U').ok_or(InvalidVatId::Shape)?, 8)?;
    let sum: u32 = digits[..7]
        .iter()
        .enumerate()
        .map(|(index, &digit)| {
            if index % 2 == 1 {
                let doubled = digit * 2;
                doubled / 10 + doubled % 10
            } else {
                digit
            }
        })
        .sum();
    if (96 - sum) % 10 == digits[7] {
        Ok(())
    } else {
        Err(InvalidVatId::CheckDigit)
    }
}

/// Germany (`DE` and 9 digits, the first not 0): ISO 7064 MOD 11,10 over all 9.
fn check_de(number: &str) -> Result<(), InvalidVatId> {
    let digits = digits(number, 9)?;
    if digits[0] == 0 {
        return Err(InvalidVatId::Shape);
    }
    let check = digits.iter().fold(5, |check, &digit| {
        let product = if check == 0 { 10 } else { check };
        ((product * 2) % 11 + digit) % 10
    });
    if check == 1 {
        Ok(())
    } else {
        Err(InvalidVatId::CheckDigit)
    }
}

/// VAT ids of the countries whose check is implemented, separators allowed between their parts.
/// `[0-9]`, not `\d`, which also matches non-ASCII digits; no `\s`, which would span lines.
static PRINTED: LazyLock<Regex> = LazyLock::new(|| {
    // Allowed by AGENTS.md: the pattern is a literal and the tests run the regex.
    Regex::new(
        r"\b(?:AT[ .,/-]*U[ .,/-]*(?:[0-9][ .,/-]?){7}[0-9]|DE[ .,/-]*(?:[0-9][ .,/-]?){8}[0-9])\b",
    )
    .expect("the VAT id pattern is valid")
});

/// The VAT ids printed in `text` whose check holds, of the countries whose check is implemented;
/// each once, in the order printed.
pub fn find(text: &str) -> Vec<VatId> {
    let mut found: Vec<VatId> = Vec::new();
    for printed in PRINTED.find_iter(text) {
        if let Ok(id) = VatId::new(printed.as_str())
            && !found.contains(&id)
        {
            found.push(id);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_austrian_ids() {
        // python-stdnum's examples (stdnum/at/uid.py)
        assert!(VatId::new("AT U13585627").is_ok());
        assert_eq!(VatId::new("ATU13585626"), Err(InvalidVatId::CheckDigit));
        assert_eq!(VatId::new("ATU1358562"), Err(InvalidVatId::Shape));
        assert_eq!(VatId::new("AT13585627"), Err(InvalidVatId::Shape));
    }

    #[test]
    fn checks_german_ids() {
        // python-stdnum's examples (stdnum/de/vat.py)
        assert_eq!(
            VatId::new("DE 136,695 976").map(String::from),
            Ok("DE136695976".to_owned())
        );
        assert_eq!(VatId::new("DE136695978"), Err(InvalidVatId::CheckDigit));
        assert_eq!(VatId::new("DE036695976"), Err(InvalidVatId::Shape));
    }

    #[test]
    fn takes_other_countries_by_their_shape_unchecked() {
        let id = VatId::new("es-b12345678").unwrap();

        assert_eq!(id.as_str(), "ESB12345678");
        assert!(!id.is_checked());
        assert!(VatId::new("ATU13585627").unwrap().is_checked());
        assert_eq!(VatId::new("UID"), Err(InvalidVatId::Shape));
        assert_eq!(VatId::new("ESABCDEFG"), Err(InvalidVatId::Shape));
    }

    #[test]
    fn finds_ids_printed_with_separators_and_labels() {
        let text = "UID-NR.ATU13585627\nATU 13585627\nUID: ATU-13585627 Tel. 0123\n\
                    USt-IdNr. DE 136 695 976";

        let found: Vec<String> = find(text).into_iter().map(String::from).collect();

        assert_eq!(found, ["ATU13585627", "DE136695976"]);
    }

    #[test]
    fn finds_no_id_whose_check_fails_or_that_is_part_of_a_word() {
        assert_eq!(find("ATU13585626"), []);
        assert_eq!(find("CATU13585627"), []);
        assert_eq!(find("ATU135856270"), []);
    }
}
