use std::str::FromStr;

use jiff::civil::date;
use zettel_scan_core::receipt::{Field, FieldSource, LineItem};

use super::*;

fn amount(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

fn field<T>(value: Option<T>) -> Field<T> {
    Field {
        value,
        source: FieldSource::Llm,
        confidence: 1.0,
    }
}

/// Builds the expected [`Fields`]: by default `SHOP`, 2026-02-25 09:40, 9.00, cash.
struct ExpectedBuilder(Fields);

impl ExpectedBuilder {
    fn new() -> Self {
        ExpectedBuilder(Fields {
            merchant: Some("SHOP".to_owned()),
            date: Some(date(2026, 2, 25).at(9, 40, 0, 0)),
            total: Some(amount("9.00")),
            payment: PaymentMethod::Cash,
        })
    }

    fn merchant(mut self, merchant: Option<&str>) -> Self {
        self.0.merchant = merchant.map(str::to_owned);
        self
    }
}

/// Builds a [`ParsedReceipt`] that [`ExpectedBuilder`]'s defaults match: `SHOP`,
/// 2026-02-25 09:40:00, 9.00, cash, the items `A` 4.00 and `B` 5.00.
struct ParsedBuilder(ParsedReceipt);

impl ParsedBuilder {
    fn new() -> Self {
        let item = |text: &str, price| LineItem {
            text: text.to_owned(),
            amount: Some(amount(price)),
        };
        ParsedBuilder(ParsedReceipt {
            merchant: field(Some("SHOP".to_owned())),
            merchant_keys: Vec::new(),
            date: field(Some(date(2026, 2, 25).at(9, 40, 0, 0))),
            total: field(Some(amount("9.00"))),
            currency: "EUR".to_owned(),
            payment: field(Some(PaymentMethod::Cash)),
            card_last4: None,
            line_items: vec![item("A", "4.00"), item("B", "5.00")],
            vat_breakdown: Vec::new(),
            category: field(None),
            description: String::new(),
            ledger: None,
            review_reasons: Vec::new(),
        })
    }

    fn merchant(mut self, merchant: Option<&str>) -> Self {
        self.0.merchant = field(merchant.map(str::to_owned));
        self
    }

    fn date(mut self, date: Option<DateTime>) -> Self {
        self.0.date = field(date);
        self
    }

    fn total(mut self, total: &str) -> Self {
        self.0.total = field(Some(amount(total)));
        self
    }

    fn payment(mut self, payment: Option<PaymentMethod>) -> Self {
        self.0.payment = field(payment);
        self
    }

    fn review(mut self, reason: ReviewReason) -> Self {
        self.0.review_reasons.push(reason);
        self
    }

    fn items(mut self, amounts: &[&str]) -> Self {
        self.0.line_items = amounts
            .iter()
            .map(|price| LineItem {
                text: "X".to_owned(),
                amount: Some(amount(price)),
            })
            .collect();
        self
    }
}

/// The outcome of `field` (one of [`FIELDS`]).
fn outcome(expected: ExpectedBuilder, parsed: ParsedBuilder, field: &str) -> Outcome {
    let index = FIELDS.iter().position(|name| *name == field).unwrap();
    check(&expected.0, &parsed.0)[index].clone()
}

/// A wrong value of a receipt that is booked (needs no review).
fn wrong(got: &str) -> Outcome {
    Outcome::Booked(got.to_owned())
}

#[test]
fn a_matching_parse_is_right_in_every_field() {
    let outcomes = check(&ExpectedBuilder::new().0, &ParsedBuilder::new().0);

    assert_eq!(outcomes, [(); FIELDS.len()].map(|()| Outcome::Right));
}

#[test]
fn the_merchant_is_right_if_it_contains_the_expected_words() {
    let right = |parsed| {
        outcome(
            ExpectedBuilder::new().merchant(Some("Sutterlüty")),
            ParsedBuilder::new().merchant(parsed),
            "merchant",
        ) == Outcome::Right
    };

    assert!(right(Some("SUTTERLUTY Dornbirn")));
    assert!(!right(Some("Sutter")));
    assert!(!right(None));
    assert_eq!(
        outcome(
            ExpectedBuilder::new().merchant(None),
            ParsedBuilder::new().merchant(None),
            "merchant"
        ),
        Outcome::Right
    );
}

#[test]
fn the_date_and_time_are_checked_apart_without_seconds() {
    let date_and_time = |parsed| {
        let parsed = || ParsedBuilder::new().date(parsed);
        (
            outcome(ExpectedBuilder::new(), parsed(), "date"),
            outcome(ExpectedBuilder::new(), parsed(), "time"),
        )
    };

    assert_eq!(
        date_and_time(Some(date(2026, 2, 25).at(9, 40, 59, 0))),
        (Outcome::Right, Outcome::Right)
    );
    assert_eq!(
        date_and_time(Some(date(2026, 2, 25).at(0, 0, 0, 0))),
        (Outcome::Right, wrong("00:00"))
    );
    assert_eq!(
        date_and_time(Some(date(2025, 2, 25).at(9, 40, 0, 0))),
        (wrong("2025-02-25"), Outcome::Right)
    );
    assert_eq!(date_and_time(None), (wrong("none"), wrong("none")));
}

#[test]
fn shows_the_wrong_total_and_payment() {
    assert_eq!(
        outcome(
            ExpectedBuilder::new(),
            ParsedBuilder::new().total("90.00"),
            "total"
        ),
        wrong("90.00")
    );
    assert_eq!(
        outcome(
            ExpectedBuilder::new(),
            ParsedBuilder::new().payment(None),
            "payment"
        ),
        wrong("unknown")
    );
}

#[test]
fn the_items_are_right_if_they_add_up_to_the_expected_total() {
    let items = |amounts| {
        outcome(
            ExpectedBuilder::new(),
            ParsedBuilder::new().items(amounts),
            "items",
        )
    };

    assert_eq!(items(&["4.00", "4.96"]), Outcome::Right);
    assert_eq!(items(&["4.00", "4.00"]), wrong("2 = 8.00"));
    assert_eq!(items(&[]), wrong("0 = 0"));
}

#[test]
fn a_wrong_value_of_a_receipt_to_review_is_caught() {
    assert_eq!(
        outcome(
            ExpectedBuilder::new(),
            ParsedBuilder::new()
                .total("4.36")
                .review(ReviewReason::TotalNotPrinted),
            "total"
        ),
        Outcome::Caught("4.36".to_owned())
    );
}

#[test]
fn shows_a_caught_value_with_a_question_mark_and_a_booked_one_with_a_cross() {
    assert_eq!(Outcome::Caught("4.36".to_owned()).cell(), "? 4.36");
    assert_eq!(wrong("4.36").cell(), "✗ 4.36");
    assert_eq!(Outcome::Right.cell(), "ok");
}

#[test]
fn a_missing_category_alone_catches_nothing() {
    assert_eq!(
        outcome(
            ExpectedBuilder::new(),
            ParsedBuilder::new()
                .total("4.36")
                .review(ReviewReason::NoCategory),
            "total"
        ),
        wrong("4.36")
    );
}
