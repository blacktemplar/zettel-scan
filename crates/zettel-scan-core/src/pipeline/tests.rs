use std::str::FromStr;

use jiff::civil::{date, time};
use serde_json::json;

use super::*;
use crate::{
    config::{AccountRef, CardAccount, CardKind, MerchantPattern},
    qr::{QrPayment, ReceiptQrParser},
    receipt::VatAmount,
    test_support::{OcrBuilder, PackBuilder, fragment},
};

const TODAY: Date = date(2026, 12, 10);

fn amount(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

/// Builds a [`ReceiptInput`] line by line, top to bottom, without QR codes or photo time.
#[derive(Debug, Default)]
struct ReceiptBuilder {
    ocr: OcrBuilder,
    lines: usize,
    qr_payloads: Vec<String>,
    captured_at: Option<DateTime>,
}

impl ReceiptBuilder {
    fn new() -> Self {
        Self::default()
    }

    /// A line of one fragment with confidence 0.95.
    fn line(self, text: &str) -> Self {
        self.line_with_confidence(text, Some(0.95))
    }

    fn line_with_confidence(mut self, text: &str, confidence: Option<f32>) -> Self {
        let mut fragment = fragment(text).at(0.1, 0.02 * (self.lines + 1) as f32);
        if let Some(confidence) = confidence {
            fragment = fragment.confidence(confidence);
        }
        self.ocr = self.ocr.fragment(fragment);
        self.lines += 1;
        self
    }

    fn lines(self, texts: &[&str]) -> Self {
        texts.iter().fold(self, |receipt, text| receipt.line(text))
    }

    fn qr(mut self, payload: &str) -> Self {
        self.qr_payloads.push(payload.to_owned());
        self
    }

    fn captured_at(mut self, captured_at: DateTime) -> Self {
        self.captured_at = Some(captured_at);
        self
    }

    fn build(self) -> ReceiptInput {
        ReceiptInput {
            ocr: self.ocr.build(),
            qr_payloads: self.qr_payloads,
            captured_at: self.captured_at,
        }
    }
}

/// Builds [`QrReceiptData`]: by default a sale of 10.00 on 2026-12-01 12:00, without VAT,
/// register id or payments.
#[derive(Debug, Clone)]
struct QrBuilder(QrReceiptData);

impl QrBuilder {
    fn new() -> Self {
        QrBuilder(QrReceiptData {
            datetime: date(2026, 12, 1).at(12, 0, 0, 0),
            total: amount("10.00"),
            vat: Vec::new(),
            register_id: None,
            kind: QrReceiptKind::Sale,
            payments: Vec::new(),
        })
    }

    fn datetime(mut self, datetime: DateTime) -> Self {
        self.0.datetime = datetime;
        self
    }

    fn total(mut self, total: &str) -> Self {
        self.0.total = amount(total);
        self
    }

    fn vat(mut self, vat: VatAmount) -> Self {
        self.0.vat.push(vat);
        self
    }

    fn register_id(mut self, id: &str) -> Self {
        self.0.register_id = Some(id.to_owned());
        self
    }

    fn kind(mut self, kind: QrReceiptKind) -> Self {
        self.0.kind = kind;
        self
    }

    fn payment(mut self, method: QrPaymentMethod) -> Self {
        self.0.payments.push(QrPayment {
            method,
            amount: self.0.total,
            currency: None,
        });
        self
    }
}

/// Reads the payload `"qr"` as its data.
struct FakeQrParser(QrReceiptData);

impl ReceiptQrParser for FakeQrParser {
    fn parse(&self, payload: &str) -> Option<QrReceiptData> {
        (payload == "qr").then(|| self.0.clone())
    }
}

/// Builds a parse: by default with one locale from [`PackBuilder`]'s defaults plus the cash
/// keyword `BAR`, without QR parser, merchant rules or cards, on [`TODAY`].
struct Parse {
    packs: Vec<(PackBuilder, Option<QrReceiptData>)>,
    config: Config,
}

impl Parse {
    fn new() -> Self {
        Parse {
            packs: vec![(PackBuilder::new().set("payment.cash", json!(["BAR"])), None)],
            config: Config::default(),
        }
    }

    /// Changes the (first) pack.
    fn pack(mut self, change: impl FnOnce(PackBuilder) -> PackBuilder) -> Self {
        let (pack, qr) = self.packs.remove(0);
        self.packs.insert(0, (change(pack), qr));
        self
    }

    /// Gives the (first) locale a QR parser that reads the payload `"qr"` as `qr`.
    fn qr(mut self, qr: QrBuilder) -> Self {
        self.packs[0].1 = Some(qr.0);
        self
    }

    /// Adds a locale after the others.
    fn locale(mut self, pack: PackBuilder, qr: Option<QrBuilder>) -> Self {
        self.packs.push((pack, qr.map(|qr| qr.0)));
        self
    }

    fn card(mut self, digits: &str, kind: CardKind) -> Self {
        let account = AccountRef {
            id: "1".to_owned(),
            name: "Card".to_owned(),
        };
        self.config.card_last4_map.insert(
            CardLast4::new(digits).unwrap(),
            CardAccount { kind, account },
        );
        self
    }

    fn merchant_rule(mut self, key: MerchantKey, merchant: &str, category: Option<&str>) -> Self {
        self.config.merchant_map.push(MerchantRule {
            key,
            merchant: merchant.to_owned(),
            category: category.map(str::to_owned),
        });
        self
    }

    fn run(&self, receipt: ReceiptBuilder) -> ParsedReceipt {
        let locales = self
            .packs
            .iter()
            .map(|(pack, qr)| {
                let qr = qr
                    .clone()
                    .map(|qr| Box::new(FakeQrParser(qr)) as Box<dyn ReceiptQrParser + Send + Sync>);
                Locale::new(pack.clone().build().unwrap(), qr)
            })
            .collect();
        parse(
            &receipt.build(),
            &self.config,
            &LocaleSet::new(locales).unwrap(),
            TODAY,
        )
    }
}

fn pattern(pattern: &str) -> MerchantKey {
    MerchantKey::Pattern(MerchantPattern::new(pattern).unwrap())
}

fn has(receipt: &ParsedReceipt, reason: &ReviewReason) -> bool {
    receipt.review_reasons.contains(reason)
}

// Date

#[test]
fn takes_the_date_of_the_qr_code() {
    let qr = QrBuilder::new().datetime(date(2026, 12, 3).at(9, 15, 0, 0));

    let receipt = Parse::new()
        .qr(qr)
        .run(ReceiptBuilder::new().line("05.12.2026").qr("qr"));

    assert_eq!(receipt.date.value, Some(date(2026, 12, 3).at(9, 15, 0, 0)));
    assert_eq!(receipt.date.source, FieldSource::QrCode);
}

#[test]
fn reads_the_printed_date_with_the_time_after_it() {
    let receipt = Parse::new().run(ReceiptBuilder::new().line("Datum: 05.12.2026  Zeit: 14:30"));

    assert_eq!(receipt.date.value, Some(date(2026, 12, 5).at(14, 30, 0, 0)));
    assert_eq!(receipt.date.source, FieldSource::Ocr);
    assert_eq!(receipt.date.confidence, 0.95);
    assert!(!has(&receipt, &ReviewReason::ImplausibleDate));
}

#[test]
fn reads_a_date_without_time_as_midnight() {
    let receipt = Parse::new().run(ReceiptBuilder::new().line("05.12.2026"));

    assert_eq!(receipt.date.value, Some(date(2026, 12, 5).at(0, 0, 0, 0)));
}

#[test]
fn reads_the_time_of_a_format_with_time() {
    let receipt = Parse::new()
        .pack(|pack| pack.set("date_formats", json!(["%d.%m.%Y %H:%M", "%d.%m.%Y"])))
        .run(ReceiptBuilder::new().line("05.12.2026 08:01 Kassa 3 12:00"));

    assert_eq!(receipt.date.value, Some(date(2026, 12, 5).at(8, 1, 0, 0)));
}

#[test]
fn reads_a_two_digit_year_after_formats_with_four() {
    let receipt = Parse::new()
        .pack(|pack| {
            pack.set(
                "date_formats",
                json!(["%d.%m.%Y %H:%M", "%d.%m.%Y", "%d.%m.%y"]),
            )
        })
        .run(ReceiptBuilder::new().line("A013/001 27.10.26 15:16"));

    assert_eq!(
        receipt.date.value,
        Some(date(2026, 10, 27).at(15, 16, 0, 0))
    );
}

#[test]
fn reads_a_date_with_the_time_glued_to_it() {
    let receipt = Parse::new().run(ReceiptBuilder::new().line("27.02.202613:4904322112986/2"));

    assert_eq!(receipt.date.value, Some(date(2026, 2, 27).at(13, 49, 0, 0)));
}

#[test]
fn prefers_a_plausible_date() {
    let receipt = Parse::new().run(
        ReceiptBuilder::new()
            .line("Gutschein gültig bis 31.12.2027")
            .lines(&["Milch", "Brot"])
            .line("01.12.2026"),
    );

    assert_eq!(receipt.date.value, Some(date(2026, 12, 1).at(0, 0, 0, 0)));
}

#[test]
fn prefers_a_date_near_the_top_or_bottom() {
    let receipt = Parse::new().run(
        ReceiptBuilder::new()
            .lines(&["Shop", "Aktion bis 08.12.2026", "Milch", "Brot"])
            .line("01.12.2026"),
    );

    assert_eq!(receipt.date.value, Some(date(2026, 12, 1).at(0, 0, 0, 0)));
}

#[test]
fn flags_an_implausible_date() {
    for printed in ["11.12.2026", "09.12.2025"] {
        let receipt = Parse::new().run(ReceiptBuilder::new().line(printed));

        assert!(receipt.date.value.is_some(), "{printed}");
        assert!(has(&receipt, &ReviewReason::ImplausibleDate), "{printed}");
    }
}

#[test]
fn accepts_dates_from_today_back_to_a_year_ago() {
    for printed in ["10.12.2026", "10.12.2025"] {
        let receipt = Parse::new().run(ReceiptBuilder::new().line(printed));

        assert!(!has(&receipt, &ReviewReason::ImplausibleDate), "{printed}");
    }
}

#[test]
fn flags_an_implausible_date_of_the_qr_code() {
    let qr = QrBuilder::new().datetime(date(2027, 1, 1).at(0, 0, 0, 0));

    let receipt = Parse::new().qr(qr).run(ReceiptBuilder::new().qr("qr"));

    assert!(has(&receipt, &ReviewReason::ImplausibleDate));
}

#[test]
fn falls_back_to_the_photo_date() {
    let captured_at = date(2026, 12, 9).at(18, 0, 0, 0);

    let receipt = Parse::new().run(ReceiptBuilder::new().line("Milch").captured_at(captured_at));

    assert_eq!(receipt.date.value, Some(captured_at));
    assert_eq!(receipt.date.source, FieldSource::Photo);
    assert!(has(&receipt, &ReviewReason::DateFromPhoto));
}

#[test]
fn flags_a_missing_date() {
    let receipt = Parse::new().run(ReceiptBuilder::new().line("Milch"));

    assert_eq!(receipt.date.value, None);
    assert!(has(&receipt, &ReviewReason::MissingDate));
}

// Total

#[test]
fn reads_the_total_of_the_total_row() {
    let receipt = Parse::new().run(ReceiptBuilder::new().lines(&["Milch 1,49", "SUMME 1,49"]));

    assert_eq!(receipt.total.value, Some(amount("1.49")));
    assert_eq!(receipt.total.source, FieldSource::Ocr);
}

#[test]
fn takes_the_largest_of_several_totals() {
    let receipt = Parse::new()
        .pack(|pack| pack.set("total_keywords", json!(["SUMME", "BETRAG"])))
        .run(ReceiptBuilder::new().lines(&["SUMME 12,30", "Bon-Summe 2,00", "Betrag 12,30"]));

    assert_eq!(receipt.total.value, Some(amount("12.30")));
}

#[test]
fn takes_the_topmost_of_equal_totals() {
    let receipt = Parse::new()
        .pack(|pack| pack.set("total_keywords", json!(["SUMME", "BETRAG"])))
        .run(ReceiptBuilder::new().lines(&[
            "Milch 1,49",
            "SUMME 5,00",
            "Visa 5,00",
            "Betrag 5,00",
        ]));

    let texts: Vec<_> = receipt.line_items.iter().map(|item| &item.text).collect();
    assert_eq!(texts, ["Milch"]);
}

#[test]
fn prefers_a_total_the_items_add_up_to() {
    let receipt = Parse::new().run(ReceiptBuilder::new().lines(&[
        "Milch 1,49",
        "Brot 2,99",
        "SUMME 4,48",
        "Gutschein 50,00",
        "Bonus-Summe 50,00",
    ]));

    assert_eq!(receipt.total.value, Some(amount("4.48")));
    let texts: Vec<_> = receipt.line_items.iter().map(|item| &item.text).collect();
    assert_eq!(texts, ["Milch", "Brot"]);
}

#[test]
fn ends_the_items_at_the_total_of_the_qr_code() {
    let receipt = Parse::new().qr(QrBuilder::new().total("12.34")).run(
        ReceiptBuilder::new()
            .lines(&[
                "Milch 1,00",
                "SUMME 12,34",
                "Bruttobetrag 12,34",
                "Summe 50,00",
            ])
            .qr("qr"),
    );

    let texts: Vec<_> = receipt.line_items.iter().map(|item| &item.text).collect();
    assert_eq!(texts, ["Milch"]);
    assert!(
        !receipt
            .review_reasons
            .iter()
            .any(|reason| matches!(reason, ReviewReason::TotalMismatch { .. }))
    );
}

#[test]
fn takes_the_amount_beside_a_total_label_without_one() {
    for lines in [
        &["Milch 1,49", "Brot 2,99", "4,48", "SUMME:", "BAR 5,00"][..],
        &["Milch 1,49", "Brot 2,99", "SUMME:", "4,48", "BAR 5,00"],
    ] {
        let receipt = Parse::new().run(ReceiptBuilder::new().lines(lines));

        assert_eq!(receipt.total.value, Some(amount("4.48")), "{lines:?}");
        let texts: Vec<_> = receipt.line_items.iter().map(|item| &item.text).collect();
        assert_eq!(texts, ["Milch", "Brot"], "{lines:?}");
    }
}

#[test]
fn takes_no_amount_of_a_labeled_row_beside_a_total_label() {
    let receipt =
        Parse::new().run(ReceiptBuilder::new().lines(&["Milch 1,49", "SUMME:", "Gutschein 5,00"]));

    assert_eq!(receipt.total.value, None);
}

/// A pack whose payment rows name the cash `BAR` and the change `RÜCKGELD`.
fn change_pack(pack: PackBuilder) -> PackBuilder {
    pack.set("payment.change", json!(["RÜCKGELD"]))
}

#[test]
fn derives_the_total_from_the_payment_without_a_total_row() {
    for change in ["RÜCKGELD 10,00", "Rückgeld -10,00"] {
        let receipt = Parse::new()
            .pack(change_pack)
            .run(ReceiptBuilder::new().lines(&[
                "Milch 1,49",
                "ME: 31,22",
                "ZAHLUNG BAR 41,22",
                change,
            ]));

        assert_eq!(receipt.total.value, Some(amount("31.22")), "{change}");
        assert_eq!(receipt.total.confidence, PAYMENT_TOTAL_CONFIDENCE);
        assert!(has(&receipt, &ReviewReason::LowConfidenceTotal));
        let texts: Vec<_> = receipt.line_items.iter().map(|item| &item.text).collect();
        assert_eq!(texts, ["Milch"]);
    }
}

#[test]
fn takes_the_payment_as_total_without_change() {
    let receipt = Parse::new()
        .pack(change_pack)
        .run(ReceiptBuilder::new().lines(&["Wasser 4,00", "Zwischensumme 61,40", "Bar 61,40"]));

    assert_eq!(receipt.total.value, Some(amount("61.40")));
}

#[test]
fn derives_no_total_from_the_payment_with_a_total_row() {
    let receipt = Parse::new()
        .pack(change_pack)
        .run(ReceiptBuilder::new().lines(&["SUMME 31,22", "BAR 41,22", "RÜCKGELD 10,00"]));

    assert_eq!(receipt.total.value, Some(amount("31.22")));
    assert_eq!(receipt.total.confidence, 0.95);
}

#[test]
fn skips_excluded_total_rows() {
    let receipt = Parse::new()
        .pack(|pack| pack.set("total_exclude", json!(["MWST"])))
        .run(ReceiptBuilder::new().lines(&["SUMME 3,00", "MwSt Summe 30,00"]));

    assert_eq!(receipt.total.value, Some(amount("3.00")));
}

#[test]
fn takes_the_total_of_the_qr_code() {
    let receipt = Parse::new()
        .qr(QrBuilder::new().total("12.34"))
        .run(ReceiptBuilder::new().line("SUMME 12,34").qr("qr"));

    assert_eq!(receipt.total.value, Some(amount("12.34")));
    assert_eq!(receipt.total.source, FieldSource::QrCode);
    assert!(
        !receipt
            .review_reasons
            .iter()
            .any(|reason| matches!(reason, ReviewReason::TotalMismatch { .. }))
    );
}

#[test]
fn notes_a_printed_total_differing_from_the_qr_code() {
    let receipt = Parse::new()
        .qr(QrBuilder::new().total("12.34"))
        .run(ReceiptBuilder::new().line("SUMME 12,84").qr("qr"));

    assert_eq!(receipt.total.value, Some(amount("12.34")));
    let mismatch = ReviewReason::TotalMismatch {
        qr: amount("12.34"),
        ocr: amount("12.84"),
    };
    assert!(has(&receipt, &mismatch));
}

#[test]
fn flags_a_printed_total_read_with_low_confidence() {
    for confidence in [Some(0.6), None] {
        let receipt = Parse::new().run(
            ReceiptBuilder::new()
                .line("Milch 1,49")
                .line_with_confidence("SUMME 7,49", confidence),
        );

        assert_eq!(receipt.total.value, Some(amount("7.49")));
        assert!(
            has(&receipt, &ReviewReason::LowConfidenceTotal),
            "{confidence:?}"
        );
    }
}

#[test]
fn trusts_a_total_the_items_add_up_to() {
    let receipt = Parse::new().run(
        ReceiptBuilder::new()
            .lines(&["Milch 1,49", "Brot 2,99"])
            .line_with_confidence("SUMME 4,50", Some(0.6)),
    );

    assert_eq!(receipt.total.value, Some(amount("4.50")));
    assert_eq!(receipt.total.confidence, CORROBORATED_TOTAL_CONFIDENCE);
    assert!(!has(&receipt, &ReviewReason::LowConfidenceTotal));
}

#[test]
fn flags_a_missing_total() {
    let receipt = Parse::new().run(ReceiptBuilder::new().line("Milch 1,49"));

    assert_eq!(receipt.total.value, None);
    assert!(has(&receipt, &ReviewReason::MissingTotal));
}

// Line items

#[test]
fn takes_the_rows_with_an_amount_above_the_total_as_items() {
    let receipt = Parse::new()
        .pack(|pack| pack.set("total_exclude", json!(["ZWISCHENSUMME"])))
        .run(ReceiptBuilder::new().lines(&[
            "Shop",
            "Milch  1,49",
            "Zwischensumme 1,49",
            "Rabatt -0,20",
            "SUMME 1,29",
            "BAR 5,00",
        ]));

    assert_eq!(
        receipt.line_items,
        [
            LineItem {
                text: "Milch".to_owned(),
                amount: Some(amount("1.49"))
            },
            LineItem {
                text: "Rabatt".to_owned(),
                amount: Some(amount("-0.20"))
            },
        ]
    );
}

#[test]
fn counts_deposit_to_the_total_but_not_as_item() {
    let receipt = Parse::new()
        .pack(|pack| pack.set("item_exclude", json!(["PFAND"])))
        .run(
            ReceiptBuilder::new()
                .lines(&["Bier 1,29", "Pfand 0,29"])
                .line_with_confidence("SUMME 1,58", Some(0.6)),
        );

    let texts: Vec<_> = receipt.line_items.iter().map(|item| &item.text).collect();
    assert_eq!(texts, ["Bier"]);
    assert!(!has(&receipt, &ReviewReason::LowConfidenceTotal));
}

#[test]
fn joins_a_quantity_row_with_the_name_above() {
    let receipt = Parse::new().run(ReceiptBuilder::new().lines(&[
        "Joghurt Natur",
        "2 x 0,79   1,58",
        "SUMME 1,58",
    ]));

    assert_eq!(receipt.line_items[0].text, "Joghurt Natur 2 x 0,79");
}

#[test]
fn skips_a_quantity_row_above_its_item() {
    let receipt = Parse::new().run(ReceiptBuilder::new().lines(&[
        "2 x 0,89",
        "Joghurt Natur 1,78",
        "0,5 kg x 3,98",
        "Käse 1,99",
        "SUMME 3,77",
    ]));

    let texts: Vec<_> = receipt.line_items.iter().map(|item| &item.text).collect();
    assert_eq!(texts, ["Joghurt Natur", "Käse"]);
}

#[test]
fn finds_no_items_without_a_total_row() {
    let receipt = Parse::new().run(ReceiptBuilder::new().line("Milch 1,49"));

    assert_eq!(receipt.line_items, []);
}

// Payment

fn card_pack(pack: PackBuilder) -> PackBuilder {
    pack.set("payment.debit", json!(["DEBIT"]))
        .set("payment.credit", json!(["VISA"]))
        .set("payment.card_last4_patterns", json!([r"\*+(\d{4})"]))
}

#[test]
fn takes_the_payment_method_of_a_known_card() {
    let receipt = Parse::new()
        .pack(card_pack)
        .card("4321", CardKind::Credit)
        .run(ReceiptBuilder::new().lines(&["VISA DEBIT", "****4321"]));

    assert_eq!(receipt.payment.value, Some(PaymentMethod::CreditCard));
    assert_eq!(receipt.card_last4, CardLast4::new("4321"));
    assert!(!has(&receipt, &ReviewReason::AmbiguousPayment));
}

#[test]
fn reads_the_payment_method_from_keywords() {
    let receipt = Parse::new()
        .pack(card_pack)
        .run(ReceiptBuilder::new().lines(&["VISA", "****4321"]));

    assert_eq!(receipt.payment.value, Some(PaymentMethod::CreditCard));
    assert_eq!(receipt.payment.source, FieldSource::Rule);
    assert_eq!(receipt.card_last4, CardLast4::new("4321"));
    assert!(!has(&receipt, &ReviewReason::UnknownPayment));
}

#[test]
fn flags_ambiguous_payment_keywords() {
    let receipt = Parse::new()
        .pack(card_pack)
        .run(ReceiptBuilder::new().line("VISA DEBIT"));

    assert_eq!(receipt.payment.value, Some(PaymentMethod::Unknown));
    assert!(has(&receipt, &ReviewReason::AmbiguousPayment));
}

#[test]
fn flags_an_unknown_payment_method() {
    let receipt = Parse::new().run(ReceiptBuilder::new().line("Milch 1,49"));

    assert_eq!(receipt.payment.value, Some(PaymentMethod::Unknown));
    assert!(has(&receipt, &ReviewReason::UnknownPayment));
}

#[test]
fn takes_cash_from_the_qr_code() {
    let receipt = Parse::new()
        .qr(QrBuilder::new().payment(QrPaymentMethod::Cash))
        .run(ReceiptBuilder::new().qr("qr"));

    assert_eq!(receipt.payment.value, Some(PaymentMethod::Cash));
    assert_eq!(receipt.payment.source, FieldSource::QrCode);
}

#[test]
fn reads_the_card_of_a_non_cash_qr_payment_from_keywords() {
    let receipt = Parse::new()
        .pack(card_pack)
        .qr(QrBuilder::new().payment(QrPaymentMethod::NonCash))
        .run(ReceiptBuilder::new().line("Debit").qr("qr"));

    assert_eq!(receipt.payment.value, Some(PaymentMethod::DebitCard));
}

#[test]
fn flags_a_non_cash_qr_payment_without_card_keywords() {
    for line in ["Milch", "BAR"] {
        let receipt = Parse::new()
            .qr(QrBuilder::new().payment(QrPaymentMethod::NonCash))
            .run(ReceiptBuilder::new().line(line).qr("qr"));

        assert_eq!(
            receipt.payment.value,
            Some(PaymentMethod::Unknown),
            "{line}"
        );
        assert!(has(&receipt, &ReviewReason::UnknownPayment), "{line}");
    }
}

#[test]
fn flags_a_qr_payment_partly_in_cash() {
    let qr = QrBuilder::new()
        .payment(QrPaymentMethod::Cash)
        .payment(QrPaymentMethod::NonCash);

    let receipt = Parse::new().qr(qr).run(ReceiptBuilder::new().qr("qr"));

    assert_eq!(receipt.payment.value, Some(PaymentMethod::Unknown));
    assert!(has(&receipt, &ReviewReason::AmbiguousPayment));
}

// Merchant and category

#[test]
fn names_the_merchant_by_the_register_id() {
    let receipt = Parse::new()
        .qr(QrBuilder::new().register_id("KASSE-7"))
        .merchant_rule(pattern("shop"), "By pattern", None)
        .merchant_rule(
            MerchantKey::RegisterId("KASSE-7".to_owned()),
            "Bäckerei",
            Some("Food"),
        )
        .run(ReceiptBuilder::new().line("Shop").qr("qr"));

    assert_eq!(receipt.merchant.value.as_deref(), Some("Bäckerei"));
    assert_eq!(receipt.merchant.source, FieldSource::MerchantMap);
    assert_eq!(receipt.category.value.as_deref(), Some("Food"));
    assert_eq!(receipt.category.source, FieldSource::MerchantMap);
    assert!(!has(&receipt, &ReviewReason::MerchantGuess));
}

#[test]
fn names_the_merchant_by_a_pattern_on_the_top_rows() {
    let parse = Parse::new().merchant_rule(pattern(r"^billa\b"), "BILLA", None);

    let found = parse.run(ReceiptBuilder::new().lines(&["Filiale 12", "Billa AG"]));
    let too_low = parse.run(ReceiptBuilder::new().lines(&["1", "2", "3", "4", "5", "Billa AG"]));

    assert_eq!(found.merchant.value.as_deref(), Some("BILLA"));
    assert_eq!(too_low.merchant.source, FieldSource::Ocr);
}

#[test]
fn guesses_the_merchant_from_the_first_fitting_row() {
    let receipt = Parse::new()
        .pack(|pack| pack.set("merchant_skip", json!(["^Willkommen"])))
        .run(ReceiptBuilder::new().lines(&[
            "Willkommen bei",
            "**",
            "05.12.2026 Filiale",
            "Greißlerei   Muster",
            "Milch 1,49",
        ]));

    assert_eq!(receipt.merchant.value.as_deref(), Some("Greißlerei Muster"));
    assert_eq!(receipt.merchant.source, FieldSource::Ocr);
    assert_eq!(receipt.merchant.confidence, MERCHANT_GUESS_CONFIDENCE);
    assert!(has(&receipt, &ReviewReason::MerchantGuess));
}

#[test]
fn guesses_no_merchant_below_the_first_amount() {
    let receipt = Parse::new().run(ReceiptBuilder::new().lines(&["1,49", "Milch"]));

    assert_eq!(receipt.merchant.value, None);
    assert!(has(&receipt, &ReviewReason::MerchantGuess));
}

#[test]
fn blocks_without_a_category() {
    let receipt = Parse::new().run(ReceiptBuilder::new().line("Shop"));

    assert_eq!(receipt.category.value, None);
    assert!(has(&receipt, &ReviewReason::NoCategory));
    assert!(ReviewReason::NoCategory.is_blocking());
}

// Description

#[test]
fn describes_the_merchant_and_the_most_expensive_items() {
    let receipt = Parse::new().run(ReceiptBuilder::new().lines(&[
        "Shop",
        "VOLLM. 3,5% 1L   1,49",
        "BROT   2,99",
        "2 x 0,10   0,20",
        "KAESE GOUDA JUNG IN SCHEIBEN 150G  3,49",
        "SUMME 8,17",
    ]));

    assert_eq!(
        receipt.description,
        "Shop: Kaese Gouda Jung In…, Brot, Vollm."
    );
}

#[test]
fn describes_repeated_items_once() {
    let receipt = Parse::new().run(ReceiptBuilder::new().lines(&[
        "Shop",
        "1 Bier 0,5l 4,20",
        "1 Bier 0,5l 4,20",
        "1 Brezel 1,90",
        "SUMME 10,30",
    ]));

    assert_eq!(receipt.description, "Shop: Bier, Brezel");
}

#[test]
fn describes_by_the_merchant_alone_without_items() {
    let receipt = Parse::new().run(ReceiptBuilder::new().line("Shop"));

    assert_eq!(receipt.description, "Shop");
}

#[test]
fn cuts_the_description_to_its_maximum_length() {
    let merchant = "M".repeat(120);

    let receipt = Parse::new().run(ReceiptBuilder::new().line(&merchant));

    assert_eq!(receipt.description.chars().count(), DESCRIPTION_MAX_CHARS);
    assert!(receipt.description.ends_with('…'));
}

// QR codes and locales

#[test]
fn flags_training_and_cancellation_receipts() {
    for (kind, reason) in [
        (QrReceiptKind::Training, ReviewReason::TrainingReceipt),
        (
            QrReceiptKind::Cancellation,
            ReviewReason::CancellationReceipt,
        ),
    ] {
        let receipt = Parse::new()
            .qr(QrBuilder::new().kind(kind))
            .run(ReceiptBuilder::new().qr("qr"));

        assert!(has(&receipt, &reason), "{kind:?}");
        assert!(receipt.needs_review(), "{kind:?}");
    }
}

#[test]
fn takes_the_vat_breakdown_of_the_qr_code() {
    let vat = VatAmount {
        rate: Some(amount("20")),
        gross: amount("10.00"),
    };

    let receipt = Parse::new()
        .qr(QrBuilder::new().vat(vat))
        .run(ReceiptBuilder::new().qr("qr"));

    assert_eq!(receipt.vat_breakdown, [vat]);
}

#[test]
fn ignores_qr_codes_the_parser_does_not_read() {
    let receipt = Parse::new()
        .qr(QrBuilder::new())
        .run(ReceiptBuilder::new().qr("other"));

    assert_eq!(receipt.total.source, FieldSource::Ocr);
}

#[test]
fn prefers_the_locale_that_reads_the_qr_code() {
    let receipt = Parse::new()
        .locale(
            PackBuilder::new().set("currency", "CHF"),
            Some(QrBuilder::new()),
        )
        .run(
            ReceiptBuilder::new()
                .lines(&["05.12.2026", "SUMME 10,00", "BAR"])
                .qr("qr"),
        );

    assert_eq!(receipt.currency, "CHF");
    assert_eq!(receipt.total.source, FieldSource::QrCode);
}

#[test]
fn prefers_the_locale_with_fewer_blocking_reasons() {
    let receipt = Parse::new()
        .locale(
            PackBuilder::new()
                .set("currency", "USD")
                .set("total_keywords", json!(["TOTAL"])),
            None,
        )
        .run(ReceiptBuilder::new().lines(&["TOTAL 10.00", "05.12.2026"]));

    assert_eq!(receipt.currency, "USD");
    assert_eq!(receipt.total.value, Some(amount("10.00")));
}

#[test]
fn prefers_the_first_locale_on_a_tie() {
    let receipt = Parse::new()
        .locale(PackBuilder::new().set("currency", "CHF"), None)
        .run(ReceiptBuilder::new().line("SUMME 10,00"));

    assert_eq!(receipt.currency, "EUR");
}

// Helpers

#[test]
fn time_in_finds_a_time_that_is_no_part_of_a_longer_number() {
    assert_eq!(time_in("Zeit 14:30"), Some(time(14, 30, 0, 0)));
    assert_eq!(time_in("8:05:59 Uhr"), Some(time(8, 5, 59, 0)));
    for text in ["", "24:00", "14:3", "114:30", "12:30:", "1,49"] {
        assert_eq!(time_in(text), None, "{text:?}");
    }
}

#[test]
fn abbreviate_title_cases_the_words_with_letters() {
    assert_eq!(abbreviate("VOLLM. 3,5% 1L"), "Vollm.");
    assert_eq!(abbreviate("ÄPFEL GALA 1KG"), "Äpfel Gala");
    assert_eq!(abbreviate("2 x 0,10"), "");
}
