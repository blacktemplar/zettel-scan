use std::{collections::BTreeSet, fs, path::Path};

use zettel_scan_core::{
    locale::{PaymentClass, PaymentMatch},
    normalize::NormalizedText,
};

use super::*;

fn pack(code: &str) -> LocalePack {
    builtin(code).unwrap()
}

fn payment(pack: &LocalePack, rows: &[&str]) -> PaymentMatch {
    let rows: Vec<_> = rows.iter().map(|row| NormalizedText::new(row)).collect();
    pack.payment(&rows)
}

fn is_total_label(pack: &LocalePack, text: &str) -> bool {
    pack.is_total_label(&NormalizedText::new(text))
}

#[test]
fn every_builtin_pack_loads_under_its_code() {
    for &code in BUILTIN {
        assert_eq!(pack(code).code(), code);
    }
}

#[test]
fn builtin_lists_every_pack_file() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs");
    let files: BTreeSet<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let expected: BTreeSet<_> = BUILTIN.iter().map(|code| format!("{code}.toml")).collect();

    assert_eq!(files, expected);
}

#[test]
fn rejects_an_unknown_code() {
    assert!(matches!(builtin("xx"), Err(LoadError::Unknown(code)) if code == "xx"));
}

#[test]
fn reports_where_a_pack_is_invalid() {
    let error = parse("code = \"xx\"\ncolour = 1\n")
        .unwrap_err()
        .to_string();

    assert!(error.contains("unknown field `colour`"), "{error}");
    assert!(error.contains("line 2"), "{error}");
}

#[test]
fn austrian_pack_reads_euro_amounts_and_dates() {
    let at = pack("at");

    assert_eq!(at.currency(), "EUR");
    let dates: Vec<_> = at
        .date_formats()
        .iter()
        .filter_map(|format| format.parse_prefix("10.12.2026 14:30:05"))
        .collect();
    assert_eq!(dates.len(), 3, "all but the two-digit year one: {dates:?}");
}

#[test]
fn austrian_pack_recognizes_total_labels() {
    let at = pack("at");

    for text in [
        "SUMME",
        "Summe EUR",
        "Zu zahlen",
        "Gesamt",
        "BETRAG",
        "HOFER PREIS EUR",
        "ENDSUMME",
    ] {
        assert!(is_total_label(&at, text), "{text:?}");
    }
    for text in [
        "Zwischensumme",
        "MwSt 20% Summe",
        "Netto Summe",
        "Gegeben",
        "Rückgeld",
    ] {
        assert!(!is_total_label(&at, text), "{text:?}");
    }
}

#[test]
fn austrian_pack_recognizes_payment_methods() {
    let at = pack("at");

    for (rows, expected) in [
        (
            &["BAR", "Rückgeld 0,51"][..],
            PaymentMatch::Found(PaymentClass::Cash),
        ),
        (&["B a r"], PaymentMatch::Found(PaymentClass::Cash)),
        (
            &["Gegeben BANKOMAT 12,34"],
            PaymentMatch::Found(PaymentClass::DebitCard),
        ),
        (
            &["NFC Bankomat"],
            PaymentMatch::Found(PaymentClass::DebitCard),
        ),
        (
            &["Kreditkarte VISA"],
            PaymentMatch::Found(PaymentClass::CreditCard),
        ),
        (
            &["MASTER CARD"],
            PaymentMatch::Found(PaymentClass::CreditCard),
        ),
        (&["Debit Mastercard"], PaymentMatch::Ambiguous),
        (&["Visa Debit"], PaymentMatch::Ambiguous),
        (&["Barilla Spaghetti 1,99"], PaymentMatch::NotFound),
    ] {
        assert_eq!(payment(&at, rows), expected, "{rows:?}");
    }
}

#[test]
fn austrian_pack_tells_payment_from_change() {
    let at = pack("at");
    let normalized = NormalizedText::new;

    for text in ["ZAHLUNG BAR", "Gegeben Bar", "Gegeben BANKOMAT"] {
        assert!(at.is_payment_label(&normalized(text)), "{text:?}");
    }
    for text in ["RÜCKGELD", "Restgeld EUR", "Zurück (EUR)", "Retour"] {
        assert!(at.is_change_label(&normalized(text)), "{text:?}");
        assert!(!at.is_payment_label(&normalized(text)), "{text:?}");
    }
}

#[test]
fn austrian_pack_finds_the_card_digits() {
    let at = pack("at");

    assert_eq!(
        at.card_last4("Karte: ************4321")
            .as_ref()
            .map(|digits| digits.as_str()),
        Some("4321")
    );
    assert_eq!(
        at.card_last4("PAN XXXXXXXXXXXX 4321")
            .as_ref()
            .map(|digits| digits.as_str()),
        Some("4321")
    );
}

#[test]
fn german_pack_recognizes_girocard() {
    let de = pack("de");

    for rows in [&["girocard"][..], &["EC-Karte"], &["Electronic Cash"]] {
        assert_eq!(
            payment(&de, rows),
            PaymentMatch::Found(PaymentClass::DebitCard),
            "{rows:?}"
        );
    }
}

#[test]
fn german_pack_recognizes_total_labels() {
    let de = pack("de");

    assert!(is_total_label(&de, "Endsumme"));
    assert!(is_total_label(&de, "Gesamtbetrag EUR"));
    assert!(!is_total_label(&de, "Zwischensumme"));
}

#[test]
fn austrian_pack_skips_header_rows_that_are_no_merchant() {
    let at = pack("at");

    for text in [
        "UID: ATU12345678",
        "Tel. 01 234 56 78",
        "Hauptstraße 12",
        "Mariahilfer Str. 3a",
        "1060 Wien",
        "A-8010 Graz",
        "www.example.at",
        "Rechnung Nr. 4711",
        "Willkommen!",
    ] {
        assert!(at.is_merchant_skipped(text), "{text:?}");
    }
    for text in ["Greißlerei Muster", "BILLA AG", "Bäckerei Ring"] {
        assert!(!at.is_merchant_skipped(text), "{text:?}");
    }
}

#[test]
fn german_pack_skips_tax_ids() {
    let de = pack("de");

    for text in [
        "USt-IdNr. DE123456789",
        "St.-Nr. 12/345/67890",
        "10115 Berlin",
    ] {
        assert!(de.is_merchant_skipped(text), "{text:?}");
    }
}

#[test]
fn packs_exclude_deposit_rows_from_items() {
    for &code in BUILTIN {
        assert!(
            pack(code).is_item_excluded(&NormalizedText::new("Pfand 0,25")),
            "{code}"
        );
    }
}

#[test]
fn builtin_set_has_the_locales_in_order_with_their_qr_parsers() {
    let set = builtin_set(&["de", "at"]).unwrap();

    let codes: Vec<_> = set.iter().map(|locale| locale.pack().code()).collect();
    assert_eq!(codes, ["de", "at"]);
    assert!(set.iter().all(|locale| locale.qr_parser().is_some()));
}

#[test]
fn builtin_set_needs_known_codes() {
    assert!(matches!(
        builtin_set(&[] as &[&str]),
        Err(LoadError::NoLocales)
    ));
    assert!(matches!(builtin_set(&["at", "xx"]), Err(LoadError::Unknown(code)) if code == "xx"));
}
