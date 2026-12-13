use jiff::civil::date;

use super::*;
use crate::{
    config::{CardAccount, CardKind},
    flow::{IoOp, IoResult},
    ledger::{LedgerMatch, MatchedBy, MerchantRef, PastBooking, Shares},
    receipt::CardLast4,
    test_support::{BookedBuilder, ParsedBuilder, account, amount, source},
};

/// A config mapping cash to the account `wallet`.
fn config() -> Config {
    let mut config = Config::default();
    config
        .accounts
        .insert(PaymentMethod::Cash, account("wallet", "Wallet"));
    config
}

fn book(parsed: ParsedBuilder, edits: &ReceiptEdits) -> Result<BookedReceipt, NotBookable> {
    BookedReceipt::new(&parsed.build(), edits, &config(), source())
}

#[test]
fn books_the_parsed_values() {
    let parsed = ParsedBuilder::complete()
        .payment(PaymentMethod::Cash)
        .category("Food");

    let booked = book(parsed, &ReceiptEdits::default()).unwrap();

    assert_eq!(booked.merchant, Merchant::New("SPAR".to_owned()));
    assert_eq!(booked.date, date(2026, 12, 10).at(14, 30, 0, 0));
    assert_eq!(booked.amount, amount("12.34"));
    assert_eq!(booked.currency, "EUR");
    assert_eq!(booked.account, account("wallet", "Wallet"));
    assert_eq!(booked.category.as_deref(), Some("Food"));
    assert_eq!(booked.tags, ["receipt-auto"]);
}

#[test]
fn books_the_edits_over_the_parsed_values() {
    let edits = ReceiptEdits {
        merchant: Some(Merchant::New("Spar Dornbirn".to_owned())),
        total: Some(amount("1.00")),
        account: Some(account("giro", "Giro")),
        category: Some("Household".to_owned()),
        ..ReceiptEdits::default()
    };

    let booked = book(ParsedBuilder::complete().category("Food"), &edits).unwrap();

    assert_eq!(booked.merchant.name(), "Spar Dornbirn");
    assert_eq!(booked.amount, amount("1.00"));
    assert_eq!(booked.account, account("giro", "Giro"));
    assert_eq!(booked.category.as_deref(), Some("Household"));
}

#[test]
fn books_the_merchant_found_in_the_ledger() {
    let mut parsed = ParsedBuilder::complete()
        .merchant("SPAR-Supermarkt")
        .description("SPAR-Supermarkt: milk")
        .payment(PaymentMethod::Cash)
        .build();
    let spar = Merchant::Existing(MerchantRef {
        id: "6".to_owned(),
        name: "Spar".to_owned(),
    });
    parsed.ledger = Some(LedgerMatch {
        merchant: spar.clone(),
        by: MatchedBy::Name,
        shares: Shares::default(),
        candidates: Vec::new(),
    });

    let booked =
        BookedReceipt::new(&parsed, &ReceiptEdits::default(), &config(), source()).unwrap();

    assert_eq!(booked.merchant, spar);
    assert_eq!(booked.description, "Spar: milk");
}

#[test]
fn renames_the_merchant_at_the_start_of_the_description() {
    let parsed = ParsedBuilder::complete()
        .merchant("BIPA Parfumerien GmbH")
        .description("BIPA Parfumerien GmbH: diapers")
        .payment(PaymentMethod::Cash);
    let edits = ReceiptEdits {
        merchant: Some(Merchant::Existing(MerchantRef {
            id: "4".to_owned(),
            name: "BIPA".to_owned(),
        })),
        ..ReceiptEdits::default()
    };

    let booked = book(parsed, &edits).unwrap();

    assert_eq!(booked.description, "BIPA: diapers");
}

#[test]
fn books_a_card_payment_to_the_cards_account() {
    let mut config = config();
    config.card_last4_map.insert(
        CardLast4::new("1234").unwrap(),
        CardAccount {
            kind: CardKind::Debit,
            account: account("giro", "Giro"),
        },
    );
    config
        .accounts
        .insert(PaymentMethod::DebitCard, account("other", "Other"));
    let parsed = ParsedBuilder::complete()
        .payment(PaymentMethod::DebitCard)
        .card("1234")
        .build();

    let booked = BookedReceipt::new(&parsed, &ReceiptEdits::default(), &config, source()).unwrap();

    assert_eq!(booked.account, account("giro", "Giro"));
}

#[test]
fn books_a_payment_edited_to_cash_to_the_cash_account_despite_a_card() {
    let parsed = ParsedBuilder::complete()
        .payment(PaymentMethod::DebitCard)
        .card("1234");
    let edits = ReceiptEdits {
        payment: Some(PaymentMethod::Cash),
        ..ReceiptEdits::default()
    };

    let booked = book(parsed, &edits).unwrap();

    assert_eq!(booked.account, account("wallet", "Wallet"));
}

#[test]
fn refuses_a_payment_method_without_account() {
    let parsed = ParsedBuilder::complete().payment(PaymentMethod::CreditCard);

    assert_eq!(
        book(parsed, &ReceiptEdits::default()),
        Err(NotBookable::NoAccount(PaymentMethod::CreditCard))
    );
}

#[test]
fn refuses_a_receipt_without_merchant_date_or_total() {
    let cash = |parsed: ParsedBuilder| parsed.payment(PaymentMethod::Cash);
    let none = ReceiptEdits::default();

    assert_eq!(
        book(
            cash(
                ParsedBuilder::new()
                    .date(date(2026, 1, 1).at(0, 0, 0, 0))
                    .total("1")
            ),
            &none
        ),
        Err(NotBookable::NoMerchant)
    );
    assert_eq!(
        book(cash(ParsedBuilder::new().merchant("A").total("1")), &none),
        Err(NotBookable::NoDate)
    );
    assert_eq!(
        book(
            cash(
                ParsedBuilder::new()
                    .merchant("A")
                    .date(date(2026, 1, 1).at(0, 0, 0, 0))
            ),
            &none
        ),
        Err(NotBookable::NoTotal)
    );
}

#[test]
fn tags_nothing_if_the_tag_is_empty() {
    let mut config = config();
    config.tag = String::new();
    let parsed = ParsedBuilder::complete()
        .payment(PaymentMethod::Cash)
        .build();

    let booked = BookedReceipt::new(&parsed, &ReceiptEdits::default(), &config, source()).unwrap();

    assert!(booked.tags.is_empty());
}

#[test]
fn a_patch_changes_only_what_it_sets() {
    let booked = BookedBuilder::new().category("Food").build();
    let patch = ReceiptPatch {
        amount: Some(amount("2.00")),
        ..ReceiptPatch::default()
    };

    let patched = booked.clone().patched(&patch);

    assert_eq!(
        patched,
        BookedReceipt {
            amount: amount("2.00"),
            ..booked
        }
    );
}

#[test]
fn the_patch_to_an_edited_booking_holds_what_changed() {
    let booked = BookedBuilder::new().category("Food").build();
    let edited = BookedBuilder::new()
        .amount("2.00")
        .category("Household")
        .build();

    let patch = booked.patch_to(&edited);

    assert_eq!(
        patch,
        ReceiptPatch {
            amount: Some(amount("2.00")),
            category: Some("Household".to_owned()),
            ..ReceiptPatch::default()
        }
    );
    assert_eq!(booked.patched(&patch), edited);
}

#[test]
fn the_patch_to_the_same_booking_is_empty() {
    let booked = BookedBuilder::new().category("Food").build();

    assert_eq!(booked.patch_to(&booked), ReceiptPatch::default());
}

/// What every backend must do, run against `backend` with `perform` doing the I/O: a booked
/// receipt is found as a duplicate of the same day and amount, and an update changes it.
pub(crate) fn contract(backend: &dyn LedgerBackend, mut perform: impl FnMut(IoOp) -> IoResult) {
    let receipt = BookedBuilder::new().build();

    let id = run(backend.book(&receipt, None), &mut perform);

    let same_day = BookedBuilder::new()
        .date(date(2026, 12, 10).at(9, 0, 0, 0))
        .build();
    assert_eq!(
        run(backend.find_duplicates(&same_day), &mut perform),
        std::slice::from_ref(&id)
    );
    let next_day = BookedBuilder::new()
        .date(date(2026, 12, 11).at(14, 30, 0, 0))
        .build();
    assert_eq!(run(backend.find_duplicates(&next_day), &mut perform), []);

    let patch = ReceiptPatch {
        amount: Some(amount("99.00")),
        ..ReceiptPatch::default()
    };
    run(backend.update(&id, &patch), &mut perform);

    assert_eq!(run(backend.find_duplicates(&receipt), &mut perform), []);
    let patched = BookedBuilder::new().amount("99.00").build();
    assert_eq!(run(backend.find_duplicates(&patched), &mut perform), [id]);
}

/// What every backend with [`Capabilities::merchant_history`] must do, run against `backend`
/// with `perform` doing the I/O: a booked receipt's merchant is listed, and its booking found by
/// the merchant and by the receipt's keys.
pub(crate) fn history_contract(
    backend: &dyn LedgerBackend,
    mut perform: impl FnMut(IoOp) -> IoResult,
) {
    assert!(backend.capabilities().merchant_history);
    let receipt = BookedBuilder::new()
        .merchant(Merchant::New("Billa".to_owned()))
        .key("name: billa markt")
        .key("vat: ATU13585627")
        .category("Food")
        .build();
    run(backend.book(&receipt, None), &mut perform);
    let other = BookedBuilder::new()
        .receipt_id("r2")
        .merchant(Merchant::New("Spar".to_owned()))
        .key("name: billa")
        .build();
    run(backend.book(&other, None), &mut perform);

    let merchants = run(backend.list_merchants(), &mut perform);
    let billa = merchants
        .iter()
        .find(|merchant| merchant.merchant.name == "Billa")
        .unwrap()
        .merchant
        .clone();
    let booking = PastBooking {
        merchant: billa.clone(),
        category: Some("Food".to_owned()),
    };
    assert_eq!(
        run(backend.bookings_of(&billa, 10), &mut perform),
        std::slice::from_ref(&booking)
    );
    let vat = "vat: ATU13585627".parse().unwrap();
    assert_eq!(
        run(backend.bookings_with_key(&vat), &mut perform),
        std::slice::from_ref(&booking)
    );
    // the whole key, not a part of it
    let name = "name: billa".parse().unwrap();
    let found = run(backend.bookings_with_key(&name), &mut perform);
    assert_eq!(
        found
            .iter()
            .map(|booking| booking.merchant.name.as_str())
            .collect::<Vec<_>>(),
        ["Spar"]
    );
}

fn run<T: 'static>(flow: Flow<T>, perform: &mut impl FnMut(IoOp) -> IoResult) -> T {
    flow.run(perform).unwrap()
}
