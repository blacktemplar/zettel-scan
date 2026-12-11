//! Text normalized for keyword matching, tolerant of case and common OCR confusions.

use std::fmt;

/// Text in a canonical form for keyword matching: uppercase, umlauts and their spellings folded,
/// characters OCR confuses folded, words separated by single spaces.
///
/// The folding (after uppercasing, so `ß` becomes `SS`):
/// - `0` → `O`; `1` and `L` → `I` (OCR confuses `1`, `l` and `I`); `M` → `N` (and `m` and `n`);
/// - `Ä`, `Ö`, `Ü` → `A`, `O`, `U`, and so are `AE`, `OE`, `UE` (`RÜCKGELD`, `RUECKGELD` and
///   `RUCKGELD`, umlaut dots OCR lost, all match);
/// - anything not alphanumeric separates words, except that single letters separated by one
///   character each form a word (`B a r` is `BAR`, as printed letter-spaced).
///
/// So normalized text is only for matching, never shown: `Geld 10,00` becomes `GEID IO OO`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NormalizedText(String);

impl NormalizedText {
    /// Normalizes `text`.
    pub fn new(text: &str) -> Self {
        let mut words: Vec<String> = Vec::new();
        // Whether the last word is a single letter followed by exactly one separator, so that a
        // following single letter continues it (`B a r` is `BAR`).
        let mut spaced = false;
        for (separator, word) in words_of(text) {
            let letter = word.chars().count() == 1 && word.chars().all(char::is_alphabetic);
            match words.last_mut() {
                Some(last) if spaced && letter && separator == 1 => last.push_str(word),
                _ => words.push(word.to_owned()),
            }
            spaced = letter;
        }
        let folded: Vec<String> = words.iter().map(|word| fold(word)).collect();
        // The digraphs cannot span a word boundary: words are separated by a space.
        NormalizedText(
            folded
                .join(" ")
                .replace("AE", "A")
                .replace("OE", "O")
                .replace("UE", "U"),
        )
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `keyword` occurs as whole words: `BAR` matches `BAR 20,00` but not `BARILLA`, and
    /// `ZU ZAHLEN` matches `SUMME ZU ZAHLEN`. A keyword word of at least [`FUZZY_MIN_CHARS`]
    /// characters also matches a word with one of its characters misread or missing (`SUMME`
    /// matches `SAMME` and `SMME`, not `SUMMEN`).
    pub fn contains(&self, keyword: &Keyword) -> bool {
        let text: Vec<&str> = self.0.split(' ').collect();
        let keyword: Vec<&str> = keyword.0.split(' ').collect();
        text.windows(keyword.len()).any(|words| {
            words
                .iter()
                .zip(&keyword)
                .all(|(word, keyword)| word_matches(word, keyword))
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

/// A keyword word with at least this many characters tolerates one misread or missing one.
pub const FUZZY_MIN_CHARS: usize = 5;

/// Whether `word` is `keyword`, or, for a long enough keyword, it with one character replaced or
/// left out.
fn word_matches(word: &str, keyword: &str) -> bool {
    if word == keyword {
        return true;
    }
    let (word, keyword): (Vec<char>, Vec<char>) =
        (word.chars().collect(), keyword.chars().collect());
    if keyword.len() < FUZZY_MIN_CHARS {
        return false;
    }
    // The characters the two share at the start and, after those, at the end.
    let prefix = word
        .iter()
        .zip(&keyword)
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = word[prefix..]
        .iter()
        .rev()
        .zip(keyword[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let differing = |chars: &[char]| chars.len() - prefix - suffix;
    match (word.len() + 1).cmp(&keyword.len()) {
        // One left out.
        std::cmp::Ordering::Equal => differing(&word) == 0 && differing(&keyword) == 1,
        // One replaced.
        std::cmp::Ordering::Greater if word.len() == keyword.len() => {
            differing(&word) == 1 && differing(&keyword) == 1
        }
        _ => false,
    }
}

/// The alphanumeric words of `text`, each with the number of characters separating it from the
/// previous word (or the start).
fn words_of(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut separator = 0;
    text.split(|c: char| !c.is_alphanumeric())
        .filter_map(move |word| {
            if word.is_empty() {
                separator += 1;
                return None;
            }
            let found = (separator, word);
            separator = 1;
            Some(found)
        })
}

/// `word` uppercased and folded as described at [`NormalizedText`].
fn fold(word: &str) -> String {
    word.chars()
        .flat_map(char::to_uppercase)
        .map(|c| match c {
            '0' => 'O',
            '1' | 'L' => 'I',
            'M' => 'N',
            'Ä' => 'A',
            'Ö' => 'O',
            'Ü' => 'U',
            c => c,
        })
        .collect()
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
        assert_eq!(normalized("Summe"), "SUNNE");
    }

    #[test]
    fn separates_words_by_single_spaces() {
        assert_eq!(normalized("  EC-Karte:  ***x "), "EC KARTE X");
    }

    #[test]
    fn folds_digits_ocr_confuses_with_letters() {
        assert_eq!(normalized("0O 1lIL"), "OO IIII");
        assert_eq!(normalized("Mn"), "NN");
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
    fn joins_letter_spaced_words() {
        assert_eq!(normalized("B a r"), "BAR");
        assert_eq!(
            normalized("G e g e b e n  B a r 20,00"),
            "GEGEBEN BAR 2O OO"
        );
        assert_eq!(normalized("Summe E U R"), "SUNNE EUR");
    }

    #[test]
    fn keeps_single_letters_apart_from_words_and_digits() {
        assert_eq!(normalized("A 10,0% Netto"), "A IO O NETTO");
        assert_eq!(normalized("V PAY"), "V PAY");
        assert_eq!(normalized("Milch x 2"), "NIICH X 2");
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
    fn matches_a_long_word_with_one_character_misread_or_missing() {
        assert!(contains("SAMME 43,18", "SUMME"));
        assert!(contains("SMME 43,18", "SUMME"));
        assert!(contains("ENDSUNME 34,99", "ENDSUMME"));
        assert!(contains("PUCKGELD 11,82", "RÜCKGELD"));
        assert!(contains("Summe zu zahIem", "ZU ZAHLEN"));
        assert!(contains("Summ 1,00", "SUMME"));
        assert!(contains("UMME", "SUMME"));
        assert!(contains("Sunne 17.98", "SUMME"));
    }

    #[test]
    fn matches_no_long_word_with_more_wrong_or_an_extra_character() {
        assert!(!contains("SAMMEL", "SUMME"));
        assert!(!contains("SUMMEN", "SUMME"));
        assert!(!contains("SAMMA", "SUMME"));
        assert!(!contains("SMM", "SUMME"));
    }

    #[test]
    fn matches_short_words_exactly() {
        assert!(!contains("BAP 20,00", "BAR"));
        assert!(!contains("VIS4", "VISA"));
        assert!(!contains("MWS", "MWST"));
    }

    #[test]
    fn matches_a_whole_word_occurrence_overlapping_a_partial_one() {
        assert!(contains("BARILLA BAR", "BAR"));
        assert!(contains("XBAR BAR BAR", "BAR BAR"));
    }
}
