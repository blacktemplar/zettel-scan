use jiff::civil::date;

use super::*;
use crate::{
    config::{AccountRef, CardAccount, CardKind},
    llm::ItemAnswer,
    receipt::VatAmount,
    test_support::{FakeQrParser, QrBuilder, ReceiptBuilder, amount as dec},
};

const TODAY: Date = date(2026, 12, 10);

/// Builds an extraction: by default of the LLM's empty answer, without QR codes, rules or cards,
/// in EUR, on [`TODAY`].
#[derive(Default)]
struct Extract {
    answer: LlmAnswer,
    config: Config,
    qr: Option<QrReceiptData>,
}

impl Extract {
    fn new() -> Self {
        Self::default()
    }

    fn answer(mut self, change: impl FnOnce(&mut LlmAnswer)) -> Self {
        change(&mut self.answer);
        self
    }

    /// A QR parser reading the payload `"qr"` as `qr`.
    fn qr(mut self, qr: QrBuilder) -> Self {
        self.qr = Some(qr.0);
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

    fn run(&self, receipt: ReceiptBuilder) -> ParsedReceipt {
        let parser = self.qr.clone().map(FakeQrParser);
        let parsers: Vec<&(dyn ReceiptQrParser + Sync)> = parser
            .iter()
            .map(|parser| parser as &(dyn ReceiptQrParser + Sync))
            .collect();
        extract(
            &receipt.build(),
            &self.answer,
            &self.config,
            &parsers,
            TODAY,
        )
    }
}

fn text(value: &str) -> Option<String> {
    Some(value.to_owned())
}

fn has(receipt: &ParsedReceipt, reason: &ReviewReason) -> bool {
    receipt.review_reasons.contains(reason)
}

#[test]
fn takes_the_llm_total_printed_on_the_receipt() {
    let receipt = Extract::new()
        .answer(|a| a.total = text("43,83"))
        .run(ReceiptBuilder::new().lines(&["SUMME: 49.31", "SUMME: 43,83"]));

    assert_eq!(receipt.total.value, Some(dec("43.83")));
    assert_eq!(receipt.total.source, FieldSource::Llm);
    assert!(!has(&receipt, &ReviewReason::TotalNotPrinted));
}

#[test]
fn flags_a_total_printed_nowhere() {
    let receipt = Extract::new()
        .answer(|a| a.total = text("4,36"))
        .run(ReceiptBuilder::new().lines(&["Preis € 4,00", "inkl. USt € 0,36"]));

    assert_eq!(receipt.total.value, Some(dec("4.36")));
    assert!(has(&receipt, &ReviewReason::TotalNotPrinted));
    assert!(receipt.needs_review());
}

#[test]
fn flags_a_total_that_is_not_the_amount_handed_over_less_the_change() {
    let receipt = Extract::new()
        .answer(|a| {
            a.total = text("73,51");
            a.amount_given = text("73,51");
            a.change = text("0,72");
        })
        .run(ReceiptBuilder::new().lines(&["73,51 7,35", "0,72"]));

    assert!(has(
        &receipt,
        &ReviewReason::PaymentMismatch {
            paid: dec("72.79"),
            total: dec("73.51")
        }
    ));
}

#[test]
fn accepts_a_total_that_is_the_amount_handed_over_less_the_change() {
    let receipt = Extract::new()
        .answer(|a| {
            a.total = text("31,22");
            a.amount_given = text("41,22");
            a.change = text("10,00");
        })
        .run(ReceiptBuilder::new().lines(&["ME: 31,22", "BAR 41,22", "RÜCKGELD 10,00"]));

    assert_eq!(receipt.total.confidence, CHECKED_CONFIDENCE);
    assert!(receipt.review_reasons.iter().all(|reason| !matches!(
        reason,
        ReviewReason::PaymentMismatch { .. } | ReviewReason::TotalNotPrinted
    )));
}

#[test]
fn takes_a_negative_change_as_given_back() {
    let receipt = Extract::new()
        .answer(|a| {
            a.total = text("34,99");
            a.amount_given = text("50,00");
            a.change = text("-15,01");
        })
        .run(ReceiptBuilder::new().lines(&["Summe 34,99", "Bar 50,00", "Zurück -15,01"]));

    assert!(
        !receipt
            .review_reasons
            .iter()
            .any(|reason| matches!(reason, ReviewReason::PaymentMismatch { .. })),
        "{:?}",
        receipt.review_reasons
    );
}

#[test]
fn derives_the_total_from_the_payment_to_review() {
    let receipt = Extract::new()
        .answer(|a| {
            a.amount_given = text("41,22");
            a.change = text("10,00");
        })
        .run(ReceiptBuilder::new());

    assert_eq!(receipt.total.value, Some(dec("31.22")));
    assert!(has(&receipt, &ReviewReason::TotalFromPayment));
}

#[test]
fn flags_a_missing_total() {
    let receipt = Extract::new().run(ReceiptBuilder::new());

    assert_eq!(receipt.total.value, None);
    assert!(has(&receipt, &ReviewReason::MissingTotal));
}

#[test]
fn takes_the_total_of_the_qr_code_and_notes_a_differing_llm_total() {
    let receipt = Extract::new()
        .qr(QrBuilder::new().total("10.00"))
        .answer(|a| a.total = text("1,00"))
        .run(ReceiptBuilder::new().qr("qr"));

    assert_eq!(receipt.total.value, Some(dec("10.00")));
    assert_eq!(receipt.total.source, FieldSource::QrCode);
    assert!(has(
        &receipt,
        &ReviewReason::TotalMismatch {
            qr: dec("10.00"),
            ocr: dec("1.00")
        }
    ));
}

#[test]
fn takes_the_llm_date_printed_on_the_receipt() {
    let receipt = Extract::new()
        .answer(|a| {
            a.date = text("2026-06-29");
            a.time = text("12:49");
        })
        .run(ReceiptBuilder::new().line("Einkauf 29.06.2026 12:4U"));

    assert_eq!(receipt.date.value, Some(date(2026, 6, 29).at(12, 49, 0, 0)));
    assert!(!has(&receipt, &ReviewReason::DateNotPrinted));
}

#[test]
fn finds_a_date_printed_month_first_or_with_slashes_and_a_short_year() {
    let receipt = Extract::new()
        .answer(|a| a.date = text("2026-09-12"))
        .run(ReceiptBuilder::new().line("6017 803523 12/09/26"));

    assert!(!has(&receipt, &ReviewReason::DateNotPrinted));
}

#[test]
fn finds_a_date_whose_month_is_a_word() {
    for line in [
        "gültig am Sa., 29. Nov. 2025",
        "Nov 29, 2025 3:15 PM",
        "29 novembre 2025",
    ] {
        let receipt = Extract::new()
            .answer(|a| a.date = text("2025-11-29"))
            .run(ReceiptBuilder::new().line(line));

        assert!(!has(&receipt, &ReviewReason::DateNotPrinted), "{line}");
    }
}

#[test]
fn flags_a_date_whose_day_and_year_are_on_different_lines() {
    let receipt = Extract::new()
        .answer(|a| a.date = text("2025-11-29"))
        .run(ReceiptBuilder::new().lines(&["Kasse 29", "2025 Danke"]));

    assert!(has(&receipt, &ReviewReason::DateNotPrinted));
}

#[test]
fn reads_a_date_the_llm_wrote_day_first() {
    let receipt = Extract::new()
        .answer(|a| a.date = text("27.02.2026"))
        .run(ReceiptBuilder::new().line("27.02.2026"));

    assert_eq!(receipt.date.value, Some(date(2026, 2, 27).at(0, 0, 0, 0)));
}

#[test]
fn flags_a_date_printed_nowhere() {
    let receipt = Extract::new()
        .answer(|a| a.date = text("2026-06-17"))
        .run(ReceiptBuilder::new().line("12/09/26"));

    assert!(has(&receipt, &ReviewReason::DateNotPrinted));
}

#[test]
fn flags_an_implausible_date() {
    let receipt = Extract::new()
        .answer(|a| a.date = text("2025-02-25"))
        .run(ReceiptBuilder::new().line("25.02.26"));

    assert!(has(&receipt, &ReviewReason::ImplausibleDate));
}

#[test]
fn takes_the_date_of_the_qr_code() {
    let receipt = Extract::new()
        .qr(QrBuilder::new().datetime(date(2026, 12, 1).at(9, 30, 0, 0)))
        .answer(|a| a.date = text("2026-11-01"))
        .run(ReceiptBuilder::new().qr("qr"));

    assert_eq!(receipt.date.value, Some(date(2026, 12, 1).at(9, 30, 0, 0)));
    assert_eq!(receipt.date.source, FieldSource::QrCode);
}

#[test]
fn takes_the_photos_date_to_review_without_another() {
    let captured_at = date(2026, 12, 9).at(7, 48, 0, 0);

    let receipt = Extract::new().run(ReceiptBuilder::new().captured_at(captured_at));

    assert_eq!(receipt.date.value, Some(captured_at));
    assert_eq!(receipt.date.source, FieldSource::Photo);
    assert!(has(&receipt, &ReviewReason::DateFromPhoto));
}

#[test]
fn flags_a_training_receipt_of_the_qr_code() {
    let receipt = Extract::new()
        .qr(QrBuilder::new().kind(QrReceiptKind::Training))
        .run(ReceiptBuilder::new().qr("qr"));

    assert!(has(&receipt, &ReviewReason::TrainingReceipt));
}

#[test]
fn takes_the_vat_of_the_qr_code() {
    let vat = VatAmount {
        rate: Some(dec("20")),
        gross: dec("10.00"),
    };

    let receipt = Extract::new()
        .qr(QrBuilder::new().vat(vat))
        .run(ReceiptBuilder::new().qr("qr"));

    assert_eq!(receipt.vat_breakdown, [vat]);
}

#[test]
fn the_users_card_decides_the_payment() {
    let receipt = Extract::new()
        .card("8575", CardKind::Debit)
        .answer(|a| {
            a.payment = Some(PaymentAnswer::CreditCard);
            a.card_last4 = text("8575");
        })
        .run(ReceiptBuilder::new().line("XXX xXXX xXXX 8575"));

    assert_eq!(receipt.payment.value, Some(PaymentMethod::DebitCard));
    assert_eq!(receipt.card_last4, CardLast4::new("8575"));
}

#[test]
fn ignores_card_digits_printed_nowhere() {
    let receipt = Extract::new()
        .card("8575", CardKind::Debit)
        .answer(|a| a.card_last4 = text("8575"))
        .run(ReceiptBuilder::new());

    assert_eq!(receipt.card_last4, None);
    assert_ne!(receipt.payment.value, Some(PaymentMethod::DebitCard));
}

#[test]
fn takes_the_llm_payment() {
    let receipt = Extract::new()
        .answer(|a| a.payment = Some(PaymentAnswer::DebitCard))
        .run(ReceiptBuilder::new());

    assert_eq!(receipt.payment.value, Some(PaymentMethod::DebitCard));
    assert_eq!(receipt.payment.source, FieldSource::Llm);
}

#[test]
fn takes_cash_if_change_was_given_back() {
    let receipt = Extract::new()
        .answer(|a| {
            a.payment = Some(PaymentAnswer::Other);
            a.change = text("5,70");
        })
        .run(ReceiptBuilder::new());

    assert_eq!(receipt.payment.value, Some(PaymentMethod::Cash));
}

#[test]
fn flags_an_unknown_payment() {
    let receipt = Extract::new().run(ReceiptBuilder::new());

    assert_eq!(receipt.payment.value, Some(PaymentMethod::Unknown));
    assert!(has(&receipt, &ReviewReason::UnknownPayment));
}

#[test]
fn takes_cash_from_the_qr_code() {
    let receipt = Extract::new()
        .qr(QrBuilder::new().payment(QrPaymentMethod::Cash))
        .answer(|a| a.payment = Some(PaymentAnswer::CreditCard))
        .run(ReceiptBuilder::new().qr("qr"));

    assert_eq!(receipt.payment.value, Some(PaymentMethod::Cash));
    assert_eq!(receipt.payment.source, FieldSource::QrCode);
}

#[test]
fn flags_cash_against_a_non_cash_qr_payment() {
    let receipt = Extract::new()
        .qr(QrBuilder::new().payment(QrPaymentMethod::NonCash))
        .answer(|a| a.payment = Some(PaymentAnswer::Cash))
        .run(ReceiptBuilder::new().qr("qr"));

    assert!(has(&receipt, &ReviewReason::AmbiguousPayment));
}

/// The text forms of `receipt`'s merchant keys.
fn keys(receipt: &ParsedReceipt) -> Vec<String> {
    receipt
        .merchant_keys
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn keys_the_merchant_by_register_id_name_and_printed_vat_id() {
    let receipt = Extract::new()
        .qr(QrBuilder::new().register_id("KASSE-1"))
        .answer(|a| a.merchant = text("SPAR-Supermarkt Meusburger GmbH"))
        .run(
            ReceiptBuilder::new()
                .qr("qr")
                .line("SPAR")
                .line("UID: ATU 13585627"),
        );

    assert_eq!(
        keys(&receipt),
        [
            "register: KASSE-1",
            "name: spar supermarkt meusburger",
            "vat: ATU13585627"
        ]
    );
}

#[test]
fn keys_by_the_llms_vat_id_only_if_printed_and_none_was_found() {
    let printed = Extract::new()
        .answer(|a| a.vat_id = text("ESB-12345678"))
        .run(ReceiptBuilder::new().line("CIF B12345678"));
    let not_printed = Extract::new()
        .answer(|a| a.vat_id = text("ESB12345678"))
        .run(ReceiptBuilder::new().line("CIF B12345679"));
    let found_too = Extract::new()
        .answer(|a| a.vat_id = text("ESB12345678"))
        .run(ReceiptBuilder::new().line("ESB12345678 ATU13585627"));

    assert_eq!(keys(&printed), ["vat: ESB12345678"]);
    assert!(keys(&not_printed).is_empty());
    assert_eq!(keys(&found_too), ["vat: ATU13585627"]);
}

#[test]
fn keys_no_vat_id_whose_check_fails() {
    let receipt = Extract::new()
        .answer(|a| a.vat_id = text("ATU13585626"))
        .run(ReceiptBuilder::new().line("ATU13585626"));

    assert!(keys(&receipt).is_empty());
}

#[test]
fn takes_the_llm_merchant_as_a_guess() {
    let receipt = Extract::new()
        .answer(|a| a.merchant = text("  Gasthof   Traube "))
        .run(ReceiptBuilder::new());

    assert_eq!(receipt.merchant.value.as_deref(), Some("Gasthof Traube"));
    assert!(has(&receipt, &ReviewReason::MerchantGuess));
}

#[test]
fn a_suggested_category_goes_to_review() {
    let receipt = Extract::new()
        .answer(|a| a.category = text("Groceries"))
        .run(ReceiptBuilder::new());

    assert_eq!(receipt.category.value.as_deref(), Some("Groceries"));
    assert!(has(&receipt, &ReviewReason::CategorySuggested));
    assert!(receipt.needs_review());
}

#[test]
fn describes_the_merchant_and_the_summary_or_items() {
    let summary = Extract::new()
        .answer(|a| {
            a.merchant = text("BIPA");
            a.summary = text("diapers");
        })
        .run(ReceiptBuilder::new());
    let items = Extract::new()
        .answer(|a| {
            a.merchant = text("BIPA");
            a.items = vec![ItemAnswer {
                name: "Pampers".to_owned(),
                amount: text("9,99"),
            }];
        })
        .run(ReceiptBuilder::new());

    assert_eq!(summary.description, "BIPA: diapers");
    assert_eq!(items.description, "BIPA: Pampers");
    assert_eq!(items.line_items[0].amount, Some(dec("9.99")));
}

#[test]
fn takes_the_llm_currency_or_the_default() {
    let answered = Extract::new()
        .answer(|a| a.currency = text("CHF"))
        .run(ReceiptBuilder::new());
    let unanswered = Extract::new()
        .answer(|a| a.currency = text("euro"))
        .run(ReceiptBuilder::new());

    assert_eq!(answered.currency, "CHF");
    assert_eq!(unanswered.currency, "EUR");
}

#[test]
fn reads_amounts_as_the_llm_writes_them() {
    assert_eq!(amount("12,34"), Some(dec("12.34")));
    assert_eq!(amount("12.34"), Some(dec("12.34")));
    assert_eq!(amount("€ 1.234,56"), Some(dec("1234.56")));
    assert_eq!(amount("-0,50"), Some(dec("-0.50")));
    assert_eq!(amount("12"), Some(dec("12")));
    assert_eq!(amount("none"), None);
}

#[test]
fn finds_the_amounts_printed_side_by_side() {
    let receipt = ReceiptBuilder::new().line("1,00 2,00 *3,50").build();

    let printed = Printed::new(&rows::rebuild(&receipt.ocr));

    assert_eq!(printed.amounts, [dec("1.00"), dec("2.00"), dec("3.50")]);
}
