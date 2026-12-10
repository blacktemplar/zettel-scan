use jiff::civil::{date, time};
use serde_json::json;

use super::*;
use crate::test_support::PackBuilder;

fn error_of(pack: PackBuilder) -> String {
    pack.build().unwrap_err().to_string()
}

fn texts(texts: &[&str]) -> Vec<NormalizedText> {
    texts.iter().map(|text| NormalizedText::new(text)).collect()
}

fn date_format(format: &str) -> DateFormat {
    DateFormat::try_from(format.to_owned()).unwrap()
}

#[test]
fn loads_a_valid_pack() {
    let pack = PackBuilder::new()
        .set("code", "at")
        .set("currency", "EUR")
        .set("date_formats", json!(["%d.%m.%Y", "%d.%m.%Y %H:%M"]))
        .build()
        .unwrap();

    assert_eq!(pack.code(), "at");
    assert_eq!(pack.currency(), "EUR");
    let formats: Vec<_> = pack.date_formats().iter().map(DateFormat::as_str).collect();
    assert_eq!(formats, ["%d.%m.%Y", "%d.%m.%Y %H:%M"]);
}

#[test]
fn rejects_unknown_keys() {
    assert!(error_of(PackBuilder::new().set("currancy", "EUR")).contains("unknown field"));
    assert!(
        error_of(PackBuilder::new().set("payment.cheque", json!([]))).contains("unknown field")
    );
}

#[test]
fn rejects_missing_keys() {
    assert!(error_of(PackBuilder::new().remove("total_exclude")).contains("missing field"));
    assert!(error_of(PackBuilder::new().remove("payment.credit")).contains("missing field"));
}

#[test]
fn rejects_a_code_that_is_not_two_lowercase_letters() {
    for code in ["", "a", "AT", "aut", "a1"] {
        assert!(
            matches!(
                PackBuilder::new().set("code", code).build(),
                Err(error) if error.to_string().contains("is not two lowercase ASCII letters")
            ),
            "{code:?}"
        );
    }
}

#[test]
fn rejects_a_currency_that_is_not_three_uppercase_letters() {
    for currency in ["", "EU", "eur", "EURO", "€"] {
        assert!(
            error_of(PackBuilder::new().set("currency", currency))
                .contains("is not three uppercase ASCII letters"),
            "{currency:?}"
        );
    }
}

#[test]
fn requires_a_date_format_and_a_total_keyword() {
    assert!(
        error_of(PackBuilder::new().set("date_formats", json!([])))
            .contains("date_formats is empty")
    );
    assert!(
        error_of(PackBuilder::new().set("total_keywords", json!([])))
            .contains("total_keywords is empty")
    );
}

#[test]
fn rejects_a_date_format_jiff_cannot_use() {
    // `%Z` needs a time zone, which a civil date-time lacks; `%Q` is no directive.
    for format in ["%d.%m.%Y %Z", "%Q"] {
        assert!(
            error_of(PackBuilder::new().set("date_formats", json!([format])))
                .contains("is unusable"),
            "{format:?}"
        );
    }
}

#[test]
fn rejects_a_date_format_without_a_full_date() {
    for format in ["%d.%m.", "%H:%M", "%m.%Y"] {
        assert!(
            error_of(PackBuilder::new().set("date_formats", json!([format])))
                .contains("does not contain a full date"),
            "{format:?}"
        );
    }
}

#[test]
fn rejects_a_keyword_without_letters_or_digits() {
    let error = error_of(PackBuilder::new().set("payment.debit", json!(["BANKOMAT", " - "])));

    assert!(error.contains(r#"keyword " - " in payment.debit has no letter or digit"#));
}

#[test]
fn rejects_an_invalid_card_pattern() {
    let pack = PackBuilder::new().set("payment.card_last4_patterns", json!([r"\*+(\d{4}"]));

    assert!(error_of(pack).contains("is invalid"));
}

#[test]
fn rejects_a_card_pattern_without_capture_group() {
    let pack = PackBuilder::new().set("payment.card_last4_patterns", json!([r"\*+\d{4}"]));

    assert!(error_of(pack).contains("has no capture group"));
}

#[test]
fn reads_a_date_at_the_start_of_the_text() {
    let parsed = date_format("%d.%m.%Y").parse_prefix("10.12.2026 14:30 Kassa 2");

    assert_eq!(
        parsed,
        Some((
            PrintedDate {
                date: date(2026, 12, 10),
                time: None
            },
            10
        ))
    );
}

#[test]
fn reads_a_date_with_time() {
    let format = date_format("%d.%m.%Y %H:%M");

    assert!(format.has_time());
    assert_eq!(
        format.parse_prefix("10.12.2026 14:30"),
        Some((
            PrintedDate {
                date: date(2026, 12, 10),
                time: Some(time(14, 30, 0, 0))
            },
            16
        ))
    );
}

#[test]
fn reads_a_two_digit_year() {
    let parsed = date_format("%d.%m.%y").parse_prefix("10.12.26");

    assert_eq!(
        parsed.map(|(printed, _)| printed.date),
        Some(date(2026, 12, 10))
    );
}

#[test]
fn reads_no_date_followed_by_a_digit() {
    assert_eq!(date_format("%d.%m.%y").parse_prefix("10.12.2026"), None);
    assert_eq!(
        date_format("%d.%m.%y").parse_prefix("10.12.202614:30"),
        None
    );
}

#[test]
fn reads_a_date_followed_by_a_time_without_space() {
    let parsed = date_format("%d.%m.%Y").parse_prefix("27.02.202613:49 0432/2");

    assert_eq!(
        parsed,
        Some((
            PrintedDate {
                date: date(2026, 2, 27),
                time: None
            },
            10
        ))
    );
}

#[test]
fn reads_no_short_year_with_a_four_digit_year_format() {
    for text in ["10.12.26", "10.12.026", "10.12.6"] {
        assert_eq!(date_format("%d.%m.%Y").parse_prefix(text), None, "{text:?}");
    }
}

#[test]
fn reads_no_date_that_does_not_exist_or_is_elsewhere() {
    let format = date_format("%d.%m.%Y");

    assert!(!format.has_time());
    for text in ["31.02.2026", "Datum 10.12.2026", "10.12.", ""] {
        assert_eq!(format.parse_prefix(text), None, "{text:?}");
    }
}

#[test]
fn recognizes_total_labels() {
    let pack = PackBuilder::new()
        .set("total_keywords", json!(["SUMME", "ZU ZAHLEN"]))
        .set("total_exclude", json!(["ZWISCHENSUMME", "MWST"]))
        .build()
        .unwrap();

    for text in ["Summe", "SUMME EUR", "Zu zahlen:", "SUMME:"] {
        assert!(pack.is_total_label(&NormalizedText::new(text)), "{text:?}");
    }
    for text in ["Zwischensumme", "Summe MwSt", "Milch", "SUMMEN"] {
        assert!(!pack.is_total_label(&NormalizedText::new(text)), "{text:?}");
    }
}

#[test]
fn excludes_rows_from_items_and_totals() {
    let pack = PackBuilder::new()
        .set("total_exclude", json!(["MWST"]))
        .set("item_exclude", json!(["PFAND"]))
        .build()
        .unwrap();
    let text = NormalizedText::new;

    assert!(pack.is_item_excluded(&text("Pfand 0,25")));
    assert!(!pack.is_item_excluded(&text("MwSt 20%")));
    assert!(pack.is_total_excluded(&text("MwSt 20%")));
    assert!(!pack.is_total_excluded(&text("Pfand 0,25")));
    assert!(!pack.is_item_excluded(&text("Milch")));
}

#[test]
fn skips_merchants_matching_a_pattern_in_any_case() {
    let pack = PackBuilder::new()
        .set("merchant_skip", json!([r"ATU\s?\d{8}", r"stra(ss|ß)e"]))
        .build()
        .unwrap();

    for text in ["UID: ATU12345678", "Hauptstrasse 1", "HAUPTSTRASSE 1"] {
        assert!(pack.is_merchant_skipped(text), "{text:?}");
    }
    assert!(!pack.is_merchant_skipped("Greißlerei Muster"));
}

#[test]
fn rejects_an_invalid_merchant_skip_pattern() {
    let pack = PackBuilder::new().set("merchant_skip", json!(["(TEL"]));

    assert!(error_of(pack).contains("merchant_skip pattern \"(TEL\" is invalid"));
}

fn payment_pack() -> LocalePack {
    PackBuilder::new()
        .set("payment.cash", json!(["BAR", "GEGEBEN", "RÜCKGELD"]))
        .set("payment.debit", json!(["BANKOMAT", "DEBIT"]))
        .set("payment.credit", json!(["VISA", "MASTERCARD"]))
        .build()
        .unwrap()
}

#[test]
fn finds_the_payment_class_of_a_keyword() {
    let pack = payment_pack();

    for (text, class) in [
        ("BAR 20,00", PaymentClass::Cash),
        ("Bankomat 12,34", PaymentClass::DebitCard),
        ("VISA 12,34", PaymentClass::CreditCard),
    ] {
        assert_eq!(
            pack.payment(&texts(&["Milch 1,49", text])),
            PaymentMatch::Found(class),
            "{text:?}"
        );
    }
}

#[test]
fn finds_no_payment_class_without_keywords() {
    assert_eq!(
        payment_pack().payment(&texts(&["Milch 1,49", "BARILLA 1,99"])),
        PaymentMatch::NotFound
    );
}

#[test]
fn prefers_card_keywords_over_cash_keywords() {
    let rows = texts(&["Gegeben Bankomat 12,34", "Rückgeld 0,00"]);

    assert_eq!(
        payment_pack().payment(&rows),
        PaymentMatch::Found(PaymentClass::DebitCard)
    );
}

#[test]
fn is_ambiguous_with_debit_and_credit_keywords() {
    for rows in [
        texts(&["VISA DEBIT"]),
        texts(&["Mastercard", "BAR", "Bankomat"]),
    ] {
        assert_eq!(payment_pack().payment(&rows), PaymentMatch::Ambiguous);
    }
}

#[test]
fn payment_class_converts_to_payment_method() {
    assert_eq!(
        PaymentMethod::from(PaymentClass::DebitCard),
        PaymentMethod::DebitCard
    );
}

fn card_pack() -> LocalePack {
    PackBuilder::new()
        .set(
            "payment.card_last4_patterns",
            json!([r"\*{2,}\s?(\d{4})", r"X{4,}\s?(\d{4})"]),
        )
        .build()
        .unwrap()
}

#[test]
fn finds_the_last_four_card_digits() {
    let pack = card_pack();

    for text in [
        "Karte ************1234",
        "**** 1234",
        "XXXXXXXXXXXX1234",
        "xxxx 1234",
    ] {
        assert_eq!(
            pack.card_last4(text).as_ref().map(|digits| digits.as_str()),
            Some("1234"),
            "{text:?}"
        );
    }
}

#[test]
fn finds_no_card_digits_that_are_not_four_ascii_digits() {
    let pack = card_pack();

    for text in ["Milch 1,49", "1234", "****123", "**** ١٢٣٤"] {
        assert_eq!(pack.card_last4(text), None, "{text:?}");
    }
}

#[test]
fn takes_the_first_participating_group() {
    let pack = PackBuilder::new()
        .set(
            "payment.card_last4_patterns",
            json!([r"\*+(\d{4})|X+(\d{4})"]),
        )
        .build()
        .unwrap();

    assert_eq!(
        pack.card_last4("XXXX5678")
            .as_ref()
            .map(|digits| digits.as_str()),
        Some("5678")
    );
}
