use serde_json::{Value, json};

use super::*;
use crate::{
    backends::tests::{contract, history_contract},
    flow::{IoOp, IoResult},
    ledger::Merchant,
    test_support::{BookedBuilder, MemoryFiles, amount, run_scripted},
};

const PATH: &str = "receipts.jsonl";

fn backend() -> JsonLinesBackend {
    JsonLinesBackend::new(PATH.to_owned(), None)
}

fn with_photos() -> JsonLinesBackend {
    JsonLinesBackend::new(PATH.to_owned(), Some("photos/".to_owned()))
}

/// The lines of `files`' JSON Lines file, parsed.
fn lines(files: &MemoryFiles) -> Vec<Value> {
    files
        .text(PATH)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn keeps_the_contract() {
    let mut files = MemoryFiles::default();

    contract(&backend(), |op| files.perform(op));
}

#[test]
fn keeps_the_history_contract() {
    let mut files = MemoryFiles::default();

    history_contract(&backend(), |op| files.perform(op));
}

#[test]
fn gives_a_merchants_newest_bookings_first() {
    let mut files = MemoryFiles::default();
    for (id, day, category) in [("a", 3, "Old"), ("b", 9, "New"), ("c", 5, "Mid")] {
        let receipt = BookedBuilder::new()
            .receipt_id(id)
            .date(jiff::civil::date(2026, 12, day).at(12, 0, 0, 0))
            .category(category)
            .build();
        backend()
            .book(&receipt, None)
            .run(|op| files.perform(op))
            .unwrap();
    }
    let spar = MerchantRef {
        id: "SPAR".to_owned(),
        name: "SPAR".to_owned(),
    };

    let bookings = backend()
        .bookings_of(&spar, 2)
        .run(|op| files.perform(op))
        .unwrap();

    let categories: Vec<_> = bookings
        .iter()
        .map(|booking| booking.category.as_deref())
        .collect();
    assert_eq!(categories, [Some("New"), Some("Mid")]);
}

#[test]
fn reads_a_booking_written_before_merchant_keys() {
    let mut line = serde_json::to_value(Line::Booking {
        schema_version: SCHEMA_VERSION,
        id: BookingId("r1".to_owned()),
        receipt: Box::new(BookedBuilder::new().build()),
        photo: None,
    })
    .unwrap();
    line["receipt"]
        .as_object_mut()
        .unwrap()
        .remove("merchant_keys");

    let bookings = bookings(line.to_string().as_bytes()).unwrap();

    assert_eq!(
        bookings[0].receipt.merchant,
        Merchant::New("SPAR".to_owned())
    );
    assert!(bookings[0].receipt.merchant_keys.is_empty());
}

#[test]
fn books_a_line_per_receipt_with_its_receipt_id() {
    let mut files = MemoryFiles::default();
    let receipt = BookedBuilder::new().receipt_id("r7").build();

    let id = backend().book(&receipt, None).run(|op| files.perform(op));

    assert_eq!(id, Ok(BookingId("r7".to_owned())));
    let lines = lines(&files);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["type"], "booking");
    assert_eq!(lines[0]["schema_version"], 1);
    assert_eq!(lines[0]["id"], "r7");
    assert_eq!(lines[0]["receipt"]["amount"], "12.34");
    assert_eq!(lines[0]["receipt"]["date"], "2026-12-10T14:30:00");
    assert_eq!(lines[0]["photo"], Value::Null);
}

#[test]
fn writes_the_photo_first_and_books_its_path() {
    let receipt = BookedBuilder::new().receipt_id("r/1").build();
    let photo = BlobRef("photo".to_owned());

    let (ops, id) = run_scripted(
        with_photos().book(&receipt, Some(photo.clone())),
        [IoResult::FileWritten, IoResult::FileWritten],
    );

    assert!(id.is_ok());
    assert_eq!(
        ops[0],
        IoOp::WriteBlob {
            path: "photos/r_1.jpg".to_owned(),
            blob: photo
        }
    );
    let IoOp::AppendFile { path, data } = &ops[1] else {
        panic!("{:?}", ops[1]);
    };
    assert_eq!(path, PATH);
    let line: Value = serde_json::from_slice(data).unwrap();
    assert_eq!(line["photo"], "photos/r_1.jpg");
}

#[test]
fn does_not_book_if_the_photo_cannot_be_written() {
    let receipt = BookedBuilder::new().build();

    let (ops, id) = run_scripted(
        with_photos().book(&receipt, Some(BlobRef("photo".to_owned()))),
        [IoResult::Failed("disk full".to_owned())],
    );

    assert_eq!(ops.len(), 1);
    assert_eq!(id, Err(FlowError::Io("disk full".to_owned())));
}

#[test]
fn keeps_no_photo_without_photo_dir() {
    let mut files = MemoryFiles::default();
    let receipt = BookedBuilder::new().build();

    backend()
        .book(&receipt, Some(BlobRef("photo".to_owned())))
        .run(|op| files.perform(op))
        .unwrap();

    assert_eq!(files.files.len(), 1);
    assert!(!backend().capabilities().attachments);
    assert!(with_photos().capabilities().attachments);
}

#[test]
fn lists_the_categories_used() {
    let mut files = MemoryFiles::default();
    for (id, category) in [
        ("a", Some("Food")),
        ("b", None),
        ("c", Some("Car")),
        ("d", Some("Food")),
    ] {
        let mut receipt = BookedBuilder::new().receipt_id(id);
        if let Some(category) = category {
            receipt = receipt.category(category);
        }
        backend()
            .book(&receipt.build(), None)
            .run(|op| files.perform(op))
            .unwrap();
    }

    let categories = backend().list_categories().run(|op| files.perform(op));

    assert_eq!(categories, Ok(vec!["Car".to_owned(), "Food".to_owned()]));
}

#[test]
fn finds_no_duplicates_without_file() {
    let (_, duplicates) = run_scripted(
        backend().find_duplicates(&BookedBuilder::new().build()),
        [IoResult::FileMissing],
    );

    assert_eq!(duplicates, Ok(Vec::new()));
}

#[test]
fn appends_a_patch_of_a_booking() {
    let mut files = MemoryFiles::default();
    let id = backend()
        .book(&BookedBuilder::new().build(), None)
        .run(|op| files.perform(op))
        .unwrap();
    let patch = ReceiptPatch {
        category: Some("Food".to_owned()),
        ..ReceiptPatch::default()
    };

    backend()
        .update(&id, &patch)
        .run(|op| files.perform(op))
        .unwrap();

    assert_eq!(
        lines(&files)[1],
        json!({ "type": "patch", "schema_version": 1, "id": "r1",
                "patch": { "category": "Food" } })
    );
    let bookings = bookings(&files.files[PATH]).unwrap();
    assert_eq!(bookings.len(), 1);
    assert_eq!(bookings[0].receipt.category.as_deref(), Some("Food"));
}

#[test]
fn does_not_update_an_unknown_booking() {
    let mut files = MemoryFiles::default();

    let updated = backend()
        .update(&BookingId("r9".to_owned()), &ReceiptPatch::default())
        .run(|op| files.perform(op));

    assert_eq!(updated, Err(FlowError::UnknownBooking("r9".to_owned())));
    assert!(files.files.is_empty());
}

#[test]
fn reads_bookings_and_applies_patches_in_order() {
    let mut files = MemoryFiles::default();
    let id = backend()
        .book(&BookedBuilder::new().build(), None)
        .run(|op| files.perform(op))
        .unwrap();
    for total in ["1.00", "2.00"] {
        let patch = ReceiptPatch {
            amount: Some(amount(total)),
            ..ReceiptPatch::default()
        };
        backend()
            .update(&id, &patch)
            .run(|op| files.perform(op))
            .unwrap();
    }

    let bookings = bookings(&files.files[PATH]).unwrap();

    assert_eq!(bookings[0].receipt.amount, amount("2.00"));
}

#[test]
fn rejects_a_line_of_another_schema_version() {
    let line = br#"{"type": "patch", "schema_version": 2, "id": "r1", "patch": {}}"#;

    assert!(matches!(
        bookings(line),
        Err(FlowError::Corrupt(message)) if message.starts_with("line 1: schema version 2")
    ));
}

#[test]
fn rejects_a_patch_of_no_booking() {
    let line = br#"{"type": "patch", "schema_version": 1, "id": "r1", "patch": {}}"#;

    assert!(matches!(bookings(line), Err(FlowError::Corrupt(_))));
}

#[test]
fn rejects_a_line_that_is_no_json() {
    assert!(matches!(
        bookings(b"\n{\n"),
        Err(FlowError::Corrupt(message)) if message.starts_with("line 2:")
    ));
}
