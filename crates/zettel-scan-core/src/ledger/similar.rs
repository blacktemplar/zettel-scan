//! How similar two merchant names are, to gather the ledger's merchants a receipt's may be.
//!
//! A baseline (PLAN.md Phase 8, "Choosing the candidates"): the higher of two measures. Shared
//! words find a ledger's short name in a receipt's long one (`Spar` in `SPAR-Supermarkt Sabrina
//! Meusburger`), also inside a longer word (`spar` in `interspar`); character trigrams find a
//! name misread by OCR (`SPARO`, `BlLLA`).

use std::collections::BTreeSet;

use super::MerchantName;

/// Words shorter than this count only if equal, not inside longer ones.
const MIN_PART_CHARS: usize = 4;

/// How similar the name `read` from a receipt is to the ledger's name `ledger`, in `0.0..=1.0`.
pub(crate) fn similarity(read: &MerchantName, ledger: &MerchantName) -> f64 {
    words(read, ledger).max(trigrams(read, ledger))
}

/// The share of `ledger`'s words found among `read`'s: equal, or (at least
/// [`MIN_PART_CHARS`] long) one inside the other.
fn words(read: &MerchantName, ledger: &MerchantName) -> f64 {
    let read: Vec<&str> = read.words().collect();
    let ledger: Vec<&str> = ledger.words().collect();
    let found = ledger
        .iter()
        .filter(|word| {
            read.iter().any(|other| {
                other == *word
                    || (word.chars().count().min(other.chars().count()) >= MIN_PART_CHARS
                        && (other.contains(*word) || word.contains(other)))
            })
        })
        .count();
    ratio(found, ledger.len())
}

/// The Sørensen-Dice coefficient of the names' character trigrams (with a space at either end).
fn trigrams(read: &MerchantName, ledger: &MerchantName) -> f64 {
    let (read, ledger) = (grams(read), grams(ledger));
    ratio(
        2 * read.intersection(&ledger).count(),
        read.len() + ledger.len(),
    )
}

fn grams(name: &MerchantName) -> BTreeSet<[char; 3]> {
    let chars: Vec<char> = format!(" {name} ").chars().collect();
    chars
        .windows(3)
        .map(|window| [window[0], window[1], window[2]])
        .collect()
}

/// `part / whole`, 0 if `whole` is.
fn ratio(part: usize, whole: usize) -> f64 {
    if whole == 0 {
        return 0.0;
    }
    // names are short: the counts are far below f64's exact integers
    #[allow(clippy::cast_precision_loss)]
    let ratio = part as f64 / whole as f64;
    ratio
}

#[cfg(test)]
mod tests {
    use super::*;

    fn similar(read: &str, ledger: &str) -> f64 {
        similarity(
            &MerchantName::new(read).unwrap(),
            &MerchantName::new(ledger).unwrap(),
        )
    }

    #[test]
    fn finds_the_ledgers_short_name_in_a_long_one_read() {
        assert!((similar("SPAR-Supermarkt Sabrina Meusburger", "Spar") - 1.0).abs() < 1e-9);
        assert!(similar("INTERSPAR Dornbirn", "Spar") > 0.99);
    }

    #[test]
    fn finds_a_misread_name_by_its_trigrams() {
        assert!(similar("SPARO", "Spar") > 0.5);
        assert!(similar("BlLLA", "Billa") > 0.3);
    }

    #[test]
    fn short_words_count_only_if_equal() {
        assert!(similar("dm drogerie markt", "Hofer") < 0.1);
        assert!(similar("OMV Tankstelle", "Omvx") < 0.5);
    }

    #[test]
    fn unrelated_names_are_not_similar() {
        assert!(similar("Sutterlüty", "Interspar") < 0.2);
    }
}
