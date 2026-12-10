//! Text normalized for keyword matching, tolerant of case and common OCR confusions.

use std::fmt;

/// Text in a canonical form for keyword matching: uppercase, umlauts and their spellings folded,
/// characters OCR confuses folded, words separated by single spaces.
///
/// The folding (after uppercasing, so `ß` becomes `SS`):
/// - `0` → `O`; `1` and `L` → `I` (OCR confuses `1`, `l` and `I`);
/// - `Ä`, `Ö`, `Ü` → `A`, `O`, `U`, and so are `AE`, `OE`, `UE` (`RÜCKGELD`, `RUECKGELD` and
///   `RUCKGELD`, umlaut dots OCR lost, all match);
/// - anything not alphanumeric separates words.
///
/// So normalized text is only for matching, never shown: `Geld 10,00` becomes `GEID IO OO`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NormalizedText(String);

impl NormalizedText {
    /// Normalizes `text`.
    pub fn new(text: &str) -> Self {
        let mut folded = String::with_capacity(text.len());
        // Whether a separator is pending between the last word and the next.
        let mut separate = false;
        for c in text.chars().flat_map(char::to_uppercase) {
            if !c.is_alphanumeric() {
                separate = !folded.is_empty();
                continue;
            }
            if separate {
                folded.push(' ');
                separate = false;
            }
            folded.push(match c {
                '0' => 'O',
                '1' | 'L' => 'I',
                'Ä' => 'A',
                'Ö' => 'O',
                'Ü' => 'U',
                c => c,
            });
        }
        // The digraphs cannot span a word boundary: words are separated by a space.
        NormalizedText(
            folded
                .replace("AE", "A")
                .replace("OE", "O")
                .replace("UE", "U"),
        )
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `keyword` occurs as whole words: `BAR` matches `BAR 20,00` but not `BARILLA`, and
    /// `ZU ZAHLEN` matches `SUMME ZU ZAHLEN`.
    pub fn contains(&self, keyword: &Keyword) -> bool {
        let text = self.0.as_str();
        let keyword = keyword.0.as_str();
        // At each word start, rather than at each occurrence: an occurrence starting inside a
        // word may overlap a whole-word one (`BAR BAR` in `XBAR BAR BAR`).
        let mut word_starts = std::iter::once(0).chain(text.match_indices(' ').map(|(i, _)| i + 1));
        word_starts.any(|start| {
            let rest = &text[start..];
            rest.strip_prefix(keyword)
                .is_some_and(|after| after.is_empty() || after.starts_with(' '))
        })
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for NormalizedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One or more words to look for in [`NormalizedText`]; never empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Keyword(String);

impl Keyword {
    /// The keyword of `text`, normalized like [`NormalizedText::new`]; `None` if nothing is left
    /// of it (no alphanumeric character).
    pub fn new(text: &str) -> Option<Self> {
        let NormalizedText(normalized) = NormalizedText::new(text);
        (!normalized.is_empty()).then_some(Keyword(normalized))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalized(text: &str) -> String {
        NormalizedText::new(text).as_str().to_owned()
    }

    fn contains(text: &str, keyword: &str) -> bool {
        NormalizedText::new(text).contains(&Keyword::new(keyword).unwrap())
    }

    #[test]
    fn uppercases() {
        assert_eq!(normalized("Summe"), "SUMME");
    }

    #[test]
    fn separates_words_by_single_spaces() {
        assert_eq!(normalized("  EC-Karte:  ***x "), "EC KARTE X");
    }

    #[test]
    fn folds_digits_ocr_confuses_with_letters() {
        assert_eq!(normalized("0O 1lIL"), "OO IIII");
    }

    #[test]
    fn folds_umlauts_their_spellings_and_lost_dots() {
        for text in ["RÜCKGELD", "Rückgeld", "RUECKGELD", "RUCKGELD"] {
            assert_eq!(normalized(text), "RUCKGEID", "{text:?}");
        }
        assert_eq!(normalized("ÄÖÜ AE OE UE äöü"), "AOU A O U AOU");
    }

    #[test]
    fn uppercases_sharp_s_to_double_s() {
        assert_eq!(normalized("Straße"), normalized("STRASSE"));
    }

    #[test]
    fn keeps_other_letters() {
        assert_eq!(normalized("Café"), "CAFÉ");
    }

    #[test]
    fn of_nothing_alphanumeric_is_empty() {
        assert!(NormalizedText::new(" -*: ").is_empty());
        assert_eq!(Keyword::new(" - "), None);
    }

    #[test]
    fn matches_keywords_despite_case_and_ocr_noise() {
        assert!(contains("Bankomat", "BANKOMAT"));
        assert!(contains("BANK0MAT", "BANKOMAT"));
        assert!(contains("Rueckgeld 0,51", "RÜCKGELD"));
        assert!(contains("Visa Debit", "visa"));
    }

    #[test]
    fn matches_only_whole_words() {
        assert!(contains("BAR 20,00", "BAR"));
        assert!(contains("20,00 BAR", "BAR"));
        assert!(!contains("BARILLA 1,99", "BAR"));
        assert!(!contains("ZWISCHENSUMME", "SUMME"));
        assert!(!contains("SUMMEN", "SUMME"));
    }

    #[test]
    fn matches_a_keyword_of_several_words_in_order() {
        assert!(contains("Summe zu zahlen: 12,34", "ZU ZAHLEN"));
        assert!(contains("MASTER-CARD", "MASTER CARD"));
        assert!(!contains("ZAHLEN ZU", "ZU ZAHLEN"));
        assert!(!contains("ZU BEZAHLEN", "ZU ZAHLEN"));
    }

    #[test]
    fn matches_a_whole_word_occurrence_overlapping_a_partial_one() {
        assert!(contains("BARILLA BAR", "BAR"));
        assert!(contains("XBAR BAR BAR", "BAR BAR"));
    }
}
