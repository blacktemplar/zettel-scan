use std::fs;

use zettel_scan_core::receipt::PaymentMethod;

use super::*;
use crate::test_support::{ParsedBuilder, Setup, amount, at};

#[test]
fn books_a_receipt_with_nothing_to_review_with_its_photo() {
    let test = Setup::new().reads(ParsedBuilder::new().build()).build();

    let id = test.scan();

    assert_eq!(test.state(&id).name(), "booked");
    let bookings = test.bookings();
    assert_eq!(bookings.len(), 1);
    assert_eq!(bookings[0].receipt.amount, amount("12.34"));
    assert_eq!(bookings[0].receipt.source.receipt_id, id.as_str());
    let photo = bookings[0].photo.as_ref().unwrap();
    assert_eq!(fs::read(photo).unwrap(), b"jpeg");
    assert_eq!(test.titles(), ["Booked: SPAR, 12.34 EUR"]);
}

#[test]
fn keeps_every_receipt_for_review_without_auto_book() {
    let test = Setup::new()
        .auto_book(false)
        .reads(ParsedBuilder::new().build())
        .build();

    let id = test.scan();

    assert_eq!(test.state(&id).name(), "needs_review");
    assert!(test.bookings().is_empty());
    assert_eq!(test.titles(), ["To review: SPAR, 12.34 EUR"]);
}

#[test]
fn keeps_a_doubtful_receipt_for_review_until_confirmed() {
    let parsed = ParsedBuilder::new()
        .reason(ReviewReason::NewMerchant)
        .build();
    let test = Setup::new().reads(parsed).build();
    let id = test.scan();
    let summary = &test.service.list().unwrap()[0];
    assert_eq!(summary.state, "needs_review");
    assert_eq!(summary.review, [ReviewReason::NewMerchant]);
    assert!(test.bookings().is_empty());

    let receipt = test.service.book(&id).unwrap();

    assert_eq!(receipt.state.name(), "booked");
    assert_eq!(test.bookings().len(), 1);
    assert_eq!(test.titles(), ["To review: SPAR, 12.34 EUR"]);
}

#[test]
fn keeps_a_possible_duplicate_for_review() {
    let test = Setup::new()
        .reads(ParsedBuilder::new().build())
        .reads(ParsedBuilder::new().build())
        .build();
    test.scan();

    let id = test.scan();

    let State::NeedsReview { read } = test.state(&id) else {
        panic!("not to review: {:?}", test.state(&id));
    };
    let [ReviewReason::PossibleDuplicate { bookings }] = &read.parsed.review_reasons[..] else {
        panic!("{:?}", read.parsed.review_reasons);
    };
    assert_eq!(bookings, &[test.bookings()[0].id.clone()]);
}

#[test]
fn reads_a_receipt_that_failed_to_be_read_again_on_retry() {
    let test = Setup::new()
        .fails("the LLM is down")
        .reads(ParsedBuilder::new().build())
        .build();
    let id = test.scan();
    assert_eq!(
        test.state(&id),
        State::Failed {
            read: None,
            error: "the LLM is down".to_owned()
        }
    );
    assert_eq!(test.titles(), ["Receipt failed"]);

    assert_eq!(test.service.retry(&id).unwrap().state, State::Queued);
    test.service.work_queued();

    assert_eq!(test.state(&id).name(), "booked");
}

#[test]
fn books_a_receipt_without_account_once_edited_and_retried() {
    let parsed = ParsedBuilder::new()
        .payment(PaymentMethod::CreditCard)
        .build();
    let test = Setup::new().reads(parsed).build();
    let id = test.scan();
    let State::Failed { error, .. } = test.state(&id) else {
        panic!("not failed: {:?}", test.state(&id));
    };
    assert!(error.contains("CreditCard"), "{error}");

    let edits = ReceiptEdits {
        payment: Some(PaymentMethod::Cash),
        ..ReceiptEdits::default()
    };
    test.service.edit(&id, edits).unwrap();
    let receipt = test.service.retry(&id).unwrap();

    assert_eq!(receipt.state.name(), "booked");
    assert_eq!(test.bookings()[0].receipt.account.id, "cash");
}

#[test]
fn refuses_to_book_a_receipt_lacking_a_value() {
    let parsed = ParsedBuilder::new()
        .no_total()
        .reason(ReviewReason::MissingTotal)
        .build();
    let test = Setup::new().reads(parsed).build();
    let id = test.scan();

    let result = test.service.book(&id);

    assert!(
        matches!(result, Err(ServiceError::NotBookable(NotBookable::NoTotal))),
        "{result:?}"
    );
    assert_eq!(test.state(&id).name(), "needs_review");
}

#[test]
fn books_the_edits_of_a_receipt_waiting_for_review() {
    let test = Setup::new()
        .auto_book(false)
        .reads(ParsedBuilder::new().build())
        .build();
    let id = test.scan();
    let edits = ReceiptEdits {
        total: Some(amount("9.99")),
        ..ReceiptEdits::default()
    };

    test.service.edit(&id, edits).unwrap();
    test.service.book(&id).unwrap();

    assert_eq!(test.bookings()[0].receipt.amount, amount("9.99"));
}

#[test]
fn an_edit_of_a_booked_receipt_changes_its_booking() {
    let test = Setup::new().reads(ParsedBuilder::new().build()).build();
    let id = test.scan();
    let edits = ReceiptEdits {
        category: Some("Household".to_owned()),
        ..ReceiptEdits::default()
    };

    let receipt = test.service.edit(&id, edits).unwrap();

    let State::Booked { booked, .. } = receipt.state else {
        panic!("not booked: {:?}", receipt.state);
    };
    assert_eq!(booked.category.as_deref(), Some("Household"));
    let bookings = test.bookings();
    assert_eq!(bookings.len(), 1);
    assert_eq!(bookings[0].receipt.category.as_deref(), Some("Household"));
}

#[test]
fn refuses_to_book_a_receipt_not_yet_read() {
    let test = Setup::new().build();
    let id = test.service.upload(b"photo", at(0)).unwrap().id;

    let result = test.service.book(&id);

    assert!(
        matches!(
            result,
            Err(ServiceError::Conflict {
                state: "queued",
                ..
            })
        ),
        "{result:?}"
    );
}

#[test]
fn takes_up_what_a_stop_interrupted() {
    let test = Setup::new()
        .auto_book(false)
        .reads(ParsedBuilder::new().build())
        .reads(ParsedBuilder::new().build())
        .build();
    let booking = test.scan();
    let reading = test.service.upload(b"photo", at(60)).unwrap().id;
    // as a stop leaves them
    let store = Store::open(test.dir.path()).unwrap();
    let State::NeedsReview { read } = test.state(&booking) else {
        panic!("not to review: {:?}", test.state(&booking));
    };
    store.set(&booking, State::Booking { read }).unwrap();
    store.set(&reading, State::Reading).unwrap();
    let restarted = Setup::new()
        .auto_book(false)
        .reads(ParsedBuilder::new().build())
        .build();
    let service = Service {
        store,
        ..restarted.service
    };

    service.recover().unwrap();
    service.work_queued();

    let state = |id| service.get(id).unwrap().state;
    let State::Failed {
        read: Some(_),
        error,
    } = state(&booking)
    else {
        panic!("not failed: {:?}", state(&booking));
    };
    assert_eq!(error, INTERRUPTED);
    assert_eq!(state(&reading).name(), "needs_review");
}

#[test]
fn links_the_receipt_in_notifications() {
    let test = Setup::new()
        .url("https://receipts.example.org/")
        .reads(ParsedBuilder::new().build())
        .build();

    let id = test.scan();

    let notified = test.notified.0.lock().unwrap();
    assert_eq!(
        notified[0].link,
        Some(format!("https://receipts.example.org/receipts/{id}"))
    );
}
