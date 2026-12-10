use std::str::FromStr;

use rust_decimal::Decimal;

use super::*;
use crate::test_support::{OcrBuilder, fragment};

/// The texts of each row's fragments.
fn fragment_texts(rows: &[Row]) -> Vec<Vec<&str>> {
    rows.iter()
        .map(|row| row.fragments().iter().map(|f| f.text.as_str()).collect())
        .collect()
}

#[test]
fn no_fragments_give_no_rows() {
    assert_eq!(rebuild(&OcrBuilder::new().build()), Vec::new());
}

#[test]
fn item_and_price_as_separate_fragments_form_one_row() {
    let ocr = OcrBuilder::new()
        .fragment(fragment("Milch").at(0.05, 0.30))
        .fragment(fragment("1,49").at(0.8, 0.30))
        .fragment(fragment("Brot").at(0.05, 0.315))
        .fragment(fragment("2,99").at(0.8, 0.315))
        .build();

    assert_eq!(
        fragment_texts(&rebuild(&ocr)),
        [["Milch", "1,49"], ["Brot", "2,99"]]
    );
}

#[test]
fn input_order_does_not_matter() {
    let ocr = OcrBuilder::new()
        .fragment(fragment("2,99").at(0.8, 0.315))
        .fragment(fragment("1,49").at(0.8, 0.30))
        .fragment(fragment("Brot").at(0.05, 0.315))
        .fragment(fragment("Milch").at(0.05, 0.30))
        .build();

    assert_eq!(
        fragment_texts(&rebuild(&ocr)),
        [["Milch", "1,49"], ["Brot", "2,99"]]
    );
}

/// Rows of an item at the left and its price at the right, 1.3 lines apart, the prices
/// `drift` lower than their items (higher if negative), below a header.
fn skewed_receipt(drift: f32) -> OcrResult {
    let items = [
        ("Milch", "1,49"),
        ("Vollkornbrot", "2,99"),
        ("Butter", "2,29"),
        ("Äpfel lose", "3,10"),
        ("Joghurt", "0,89"),
    ];
    items
        .iter()
        .enumerate()
        .fold(
            OcrBuilder::new().fragment(fragment("BILLA").at(0.4, 0.27)),
            |ocr, (i, (item, price))| {
                let y = 0.3 + i as f32 * 0.013;
                ocr.fragment(fragment(item).at(0.05, y))
                    .fragment(fragment(price).at(0.8, y + drift))
            },
        )
        .build()
}

#[test]
fn slightly_skewed_rows_keep_items_with_their_prices() {
    let expected = [
        vec!["BILLA"],
        vec!["Milch", "1,49"],
        vec!["Vollkornbrot", "2,99"],
        vec!["Butter", "2,29"],
        vec!["Äpfel lose", "3,10"],
        vec!["Joghurt", "0,89"],
    ];
    // Prices 0.6 lines off their items, so 0.7 lines off the next (or previous) row's items.
    for drift in [0.006, -0.006] {
        assert_eq!(
            fragment_texts(&rebuild(&skewed_receipt(drift))),
            expected,
            "drift {drift}"
        );
    }
}

#[test]
fn tightly_spaced_tilted_lines_with_tall_prices_stay_apart() {
    // The boxes of a photo of a real receipt: tilted by about 1.7°, lines about one box height
    // apart, and two price boxes spanning several lines (`TALL`, `1.x`).
    let boxes = [
        ("DER", 0.3320, 0.3113, 0.0277, 0.0118),
        ("BESTE", 0.3687, 0.3090, 0.0443, 0.0130),
        ("PREIS", 0.4207, 0.3080, 0.0437, 0.0138),
        ("A1", 0.3340, 0.3230, 0.0553, 0.0138),
        ("A2", 0.3960, 0.3207, 0.0863, 0.0135),
        ("1.39", 0.6333, 0.3165, 0.0350, 0.0125),
        ("B1", 0.3360, 0.3360, 0.0540, 0.0138),
        ("B2", 0.3980, 0.3337, 0.1120, 0.0138),
        ("TALL", 0.6313, 0.3285, 0.0373, 0.0400),
        ("1.", 0.6337, 0.3305, 0.0150, 0.0118),
        ("C1", 0.3373, 0.3490, 0.0543, 0.0132),
        ("C2", 0.3990, 0.3485, 0.0533, 0.0120),
        ("C3", 0.4593, 0.3483, 0.0257, 0.0112),
        ("D1", 0.3387, 0.3618, 0.0457, 0.0135),
        ("D2", 0.3923, 0.3613, 0.0260, 0.0130),
        ("D3", 0.4263, 0.3598, 0.0847, 0.0132),
        ("1.x", 0.6327, 0.3563, 0.0140, 0.0123),
        ("E1", 0.3390, 0.3748, 0.0463, 0.0138),
        ("E2", 0.3930, 0.3743, 0.0360, 0.0125),
        ("E3", 0.4357, 0.3733, 0.0420, 0.0120),
        ("1.99", 0.6320, 0.3673, 0.0343, 0.0145),
    ];
    let ocr = boxes
        .iter()
        .fold(OcrBuilder::new(), |ocr, (text, x, y, w, h)| {
            ocr.fragment(fragment(text).at(*x, *y).width(*w).height(*h))
        })
        .build();

    let rows = rebuild(&ocr);

    // The labels' rows; where the prices go is not the point.
    let labels: Vec<Vec<&str>> = fragment_texts(&rows)
        .into_iter()
        .map(|texts| {
            texts
                .into_iter()
                .filter(|text| !text.starts_with('1') && *text != "TALL")
                .collect()
        })
        .collect();
    assert_eq!(
        labels,
        [
            vec!["DER", "BESTE", "PREIS"],
            vec!["A1", "A2"],
            vec!["B1", "B2"],
            vec!["C1", "C2", "C3"],
            vec!["D1", "D2", "D3"],
            vec!["E1", "E2", "E3"],
        ]
    );
}

#[test]
fn two_column_layout() {
    let ocr = OcrBuilder::new()
        .fragment(fragment("Datum: 10.12.2026").at(0.05, 0.20))
        .fragment(fragment("Zeit: 14:30").at(0.6, 0.20))
        .fragment(fragment("Milch").at(0.05, 0.22))
        .fragment(fragment("1,49 A").at(0.75, 0.22))
        .fragment(fragment("2 x 1,49").at(0.08, 0.235))
        .fragment(fragment("Joghurt").at(0.05, 0.25))
        .fragment(fragment("2,98 A").at(0.75, 0.25))
        // Printed bold, twice as high, on the same baseline as its label.
        .fragment(fragment("SUMME").at(0.05, 0.28))
        .fragment(fragment("4,47").at(0.75, 0.27).height(0.02))
        .fragment(fragment("BAR").at(0.05, 0.30))
        .fragment(fragment("5,00").at(0.75, 0.30))
        .build();

    assert_eq!(
        fragment_texts(&rebuild(&ocr)),
        [
            vec!["Datum: 10.12.2026", "Zeit: 14:30"],
            vec!["Milch", "1,49 A"],
            vec!["2 x 1,49"],
            vec!["Joghurt", "2,98 A"],
            vec!["SUMME", "4,47"],
            vec!["BAR", "5,00"],
        ]
    );
}

#[test]
fn gaps_become_as_many_spaces_as_characters_fit() {
    let ocr = OcrBuilder::new()
        .fragment(fragment("A").at(0.1, 0.1).width(0.01))
        .fragment(fragment("B").at(0.15, 0.1).width(0.01))
        .build();

    assert_eq!(rebuild(&ocr)[0].text(), "A    B");
}

#[test]
fn touching_fragments_are_separated_by_one_space() {
    let ocr = OcrBuilder::new()
        .fragment(fragment("Zu").at(0.1, 0.1).width(0.02))
        .fragment(fragment("zahlen").at(0.115, 0.1).width(0.06))
        .build();

    assert_eq!(rebuild(&ocr)[0].text(), "Zu zahlen");
}

#[test]
fn fragments_are_trimmed_and_blank_ones_dropped() {
    let ocr = OcrBuilder::new()
        .fragment(fragment(" Milch ").at(0.1, 0.1))
        .fragment(fragment("  ").at(0.5, 0.1))
        .fragment(fragment("").at(0.1, 0.5))
        .build();

    assert_eq!(fragment_texts(&rebuild(&ocr)), [["Milch"]]);
}

#[test]
fn keeps_the_lowest_confidence() {
    let ocr = OcrBuilder::new()
        .fragment(fragment("Milch").at(0.05, 0.1).confidence(0.9))
        .fragment(fragment("3,5%").at(0.3, 0.1))
        .fragment(fragment("1,49").at(0.8, 0.1).confidence(0.7))
        .fragment(fragment("Brot").at(0.05, 0.2))
        .build();

    let rows = rebuild(&ocr);

    assert_eq!(rows[0].min_confidence(), Some(0.7));
    assert_eq!(rows[1].min_confidence(), None);
}

#[test]
fn bbox_contains_all_fragments() {
    let ocr = OcrBuilder::new()
        .fragment(fragment("SUMME").at(0.125, 0.5).width(0.25).height(0.125))
        .fragment(fragment("4,47").at(0.75, 0.375).width(0.125).height(0.25))
        .build();

    assert_eq!(
        rebuild(&ocr)[0].bbox(),
        BBox {
            x: 0.125,
            y: 0.375,
            w: 0.75,
            h: 0.25
        }
    );
}

#[test]
fn finds_the_amount_at_the_row_end() {
    let ocr = OcrBuilder::new()
        .fragment(fragment("Milch").at(0.05, 0.1))
        .fragment(fragment("1,49").at(0.8, 0.1))
        .fragment(fragment("A").at(0.9, 0.1))
        .build();

    let rows = rebuild(&ocr);
    let found = rows[0].trailing_amount(DecimalSeparator::Comma).unwrap();

    assert_eq!(found.amount, Decimal::from_str("1.49").unwrap());
    assert_eq!(found.label, "Milch");
}
