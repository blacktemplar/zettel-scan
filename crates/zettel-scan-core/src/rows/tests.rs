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
