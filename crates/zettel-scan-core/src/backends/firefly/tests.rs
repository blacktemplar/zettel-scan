use std::str::FromStr;

use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::*;
use crate::{
    backends::tests::{contract, history_contract},
    flow::{IoOp, IoResult},
    ledger::{Merchant, MerchantRef},
    receipt::LineItem,
    test_support::{BookedBuilder, amount, run_scripted},
};

const BASE: &str = "https://ff.test/";

fn backend() -> FireflyBackend {
    FireflyBackend::new(BASE.to_owned(), "secret".to_owned())
}

fn response(status: u16, body: &Value) -> IoResult {
    IoResult::Http(HttpResponse {
        status,
        body: if body.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(body).unwrap()
        },
    })
}

/// The response creating the transaction 7 with the journal 70.
fn created() -> IoResult {
    response(
        200,
        &json!({ "data": { "id": "7", "attributes": {
            "transactions": [{ "transaction_journal_id": "70" }] } } }),
    )
}

fn request(op: &IoOp) -> &HttpRequest {
    match op {
        IoOp::Http(request) => request,
        other => panic!("{other:?}"),
    }
}

fn json_body(op: &IoOp) -> &Value {
    match &request(op).body {
        Body::Json(body) => body,
        other => panic!("{other:?}"),
    }
}

/// `text` percent-decoded.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap();
            decoded.push(u8::from_str_radix(hex, 16).unwrap());
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).unwrap()
}

/// A Firefly instance in memory, answering the requests the backend makes as the API does.
#[derive(Default)]
struct FakeFirefly {
    /// Transaction id, journal id, split.
    transactions: Vec<(String, String, Map<String, Value>)>,
    /// The expense accounts' names, their ids counting from 1.
    expense_accounts: Vec<String>,
}

impl FakeFirefly {
    fn perform(&mut self, op: IoOp) -> IoResult {
        let request = request(&op);
        let path = request.url.strip_prefix("https://ff.test/api/v1/").unwrap();
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let parts: Vec<&str> = path.split('/').collect();
        match (request.method, parts.as_slice()) {
            (Method::Post, ["transactions"]) => {
                let Body::Json(body) = &request.body else {
                    panic!()
                };
                let mut split = body["transactions"][0].as_object().unwrap().clone();
                self.set_destination(&mut split);
                let id = (self.transactions.len() + 1).to_string();
                let journal = format!("{id}0");
                self.transactions.push((id.clone(), journal.clone(), split));
                response(200, &self.group(&id))
            }
            (Method::Get, ["transactions", id]) => match self.find(id) {
                Some(_) => response(200, &self.group(id)),
                None => response(404, &json!({ "message": "Resource not found" })),
            },
            (Method::Put, ["transactions", id]) => {
                let Body::Json(body) = &request.body else {
                    panic!()
                };
                let fields = body["transactions"][0].as_object().unwrap().clone();
                let index = self.find(id).unwrap();
                let (_, journal, split) = &mut self.transactions[index];
                assert_eq!(fields["transaction_journal_id"], json!(journal));
                split.extend(fields);
                response(200, &self.group(id))
            }
            (Method::Get, ["accounts"]) => {
                assert_eq!(query, "type=expense&page=1");
                let data: Vec<Value> = (self.expense_accounts.iter().enumerate())
                    .map(|(index, name)| {
                        json!({ "id": (index + 1).to_string(),
                                "attributes": { "name": name, "notes": null } })
                    })
                    .collect();
                response(200, &json!({ "data": data }))
            }
            (Method::Get, ["accounts", account, "transactions"]) => {
                let mut data: Vec<Value> = self
                    .transactions
                    .iter()
                    .filter(|(_, _, split)| split["destination_id"] == json!(account))
                    .map(|(id, _, _)| self.group(id)["data"].clone())
                    .collect();
                data.reverse();
                response(200, &json!({ "data": data }))
            }
            (Method::Get, ["search", "transactions"]) => {
                let query = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("query="))
                    .map(decode)
                    .unwrap();
                if let Some(phrase) = query.strip_prefix("type:withdrawal notes_contains:") {
                    // as Firefly: the phrase anywhere in the notes
                    let phrase = phrase.trim_matches('"');
                    let data: Vec<Value> = self
                        .transactions
                        .iter()
                        .filter(|(_, _, split)| {
                            split["notes"].as_str().unwrap_or("").contains(phrase)
                        })
                        .map(|(id, _, _)| self.group(id)["data"].clone())
                        .collect();
                    return response(200, &json!({ "data": data }));
                }
                let term = |name: &str| {
                    query
                        .split(' ')
                        .find_map(|term| term.strip_prefix(name))
                        .unwrap()
                        .to_owned()
                };
                let (day, total) = (term("date_on:"), term("amount:"));
                let data: Vec<Value> = self
                    .transactions
                    .iter()
                    .filter(|(_, _, split)| {
                        split["date"].as_str().unwrap().starts_with(&day)
                            && Decimal::from_str(split["amount"].as_str().unwrap()).unwrap()
                                == Decimal::from_str(&total).unwrap()
                    })
                    .map(|(id, _, _)| self.group(id)["data"].clone())
                    .collect();
                response(
                    200,
                    &json!({ "data": data,
                             "meta": { "pagination": { "current_page": 1, "total_pages": 1 } } }),
                )
            }
            other => panic!("unexpected request {other:?}"),
        }
    }

    /// Names `split`'s expense account by id and name, created if new, as Firefly does.
    fn set_destination(&mut self, split: &mut Map<String, Value>) {
        let id = match (split.get("destination_id"), split.get("destination_name")) {
            (Some(id), _) => id.as_str().unwrap().to_owned(),
            (None, Some(name)) => {
                let name = name.as_str().unwrap().to_owned();
                let index = match self
                    .expense_accounts
                    .iter()
                    .position(|other| *other == name)
                {
                    Some(index) => index,
                    None => {
                        self.expense_accounts.push(name);
                        self.expense_accounts.len() - 1
                    }
                };
                (index + 1).to_string()
            }
            (None, None) => panic!("no destination"),
        };
        let index: usize = id.parse().unwrap();
        split.insert("destination_id".to_owned(), json!(id));
        split.insert(
            "destination_name".to_owned(),
            json!(self.expense_accounts[index - 1]),
        );
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.transactions
            .iter()
            .position(|(other, _, _)| other == id)
    }

    fn group(&self, id: &str) -> Value {
        let (_, journal, split) = &self.transactions[self.find(id).unwrap()];
        let mut split = split.clone();
        split.insert("transaction_journal_id".to_owned(), json!(journal));
        json!({ "data": { "id": id, "attributes": { "transactions": [split] } } })
    }
}

#[test]
fn keeps_the_contract() {
    let mut firefly = FakeFirefly::default();

    contract(&backend(), |op| firefly.perform(op));
}

#[test]
fn keeps_the_history_contract() {
    let mut firefly = FakeFirefly::default();

    history_contract(&backend(), |op| firefly.perform(op));
}

#[test]
fn books_to_an_existing_merchant_by_its_id_with_the_keys_in_the_notes() {
    let receipt = BookedBuilder::new()
        .merchant(Merchant::Existing(MerchantRef {
            id: "6".to_owned(),
            name: "Spar".to_owned(),
        }))
        .key("name: spar supermarkt")
        .key("vat: ATU13585627")
        .build();

    let (ops, _) = run_scripted(backend().book(&receipt, None), [created()]);

    let split = &json_body(&ops[0])["transactions"][0];
    assert_eq!(split["destination_id"], "6");
    assert!(split.get("destination_name").is_none());
    assert_eq!(
        split["notes"],
        "zettel-scan name: spar supermarkt\nzettel-scan vat: ATU13585627\n\
         parsed-by: zettel-scan 0.1.0 (test), receipt r1"
    );
}

#[test]
fn lists_the_expense_accounts_with_the_keys_in_their_notes() {
    let notes = "Supermarket\nzettel-scan vat: ATU13585627\nzettel-scan name:\nzettel-scan x";
    let accounts = json!({ "data": [
        { "id": "6", "attributes": { "name": "Spar", "notes": notes } },
        { "id": "7", "attributes": { "name": "OMV", "notes": null } },
    ] });

    let (ops, merchants) = run_scripted(backend().list_merchants(), [response(200, &accounts)]);

    assert_eq!(
        request(&ops[0]).url,
        "https://ff.test/api/v1/accounts?type=expense&page=1"
    );
    let merchants = merchants.unwrap();
    assert_eq!(merchants[0].merchant.name, "Spar");
    assert_eq!(merchants[0].keys, ["vat: ATU13585627".parse().unwrap()]);
    assert!(merchants[1].keys.is_empty());
}

#[test]
fn asks_for_a_merchants_newest_withdrawals() {
    let spar = MerchantRef {
        id: "6".to_owned(),
        name: "Spar".to_owned(),
    };

    let (ops, _) = run_scripted(
        backend().bookings_of(&spar, 100),
        [response(200, &json!({ "data": [] }))],
    );

    assert_eq!(
        request(&ops[0]).url,
        "https://ff.test/api/v1/accounts/6/transactions?type=withdrawal&limit=100"
    );
}

#[test]
fn books_a_withdrawal_from_the_account_to_the_merchant() {
    let mut receipt = BookedBuilder::new().category("Groceries").build();
    receipt.description = "SPAR: milk, bread".to_owned();
    receipt.tags = vec!["receipt-auto".to_owned()];
    receipt.line_items = vec![LineItem {
        text: "Milch".to_owned(),
        amount: Some(amount("1.49")),
    }];

    let (ops, id) = run_scripted(backend().book(&receipt, None), [created()]);

    assert_eq!(id, Ok(BookingId("7".to_owned())));
    let request = request(&ops[0]);
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "https://ff.test/api/v1/transactions");
    assert!(
        request
            .headers
            .contains(&("Authorization".to_owned(), "Bearer secret".to_owned()))
    );
    assert_eq!(
        json_body(&ops[0]),
        &json!({
            "error_if_duplicate_hash": true,
            "apply_rules": true,
            "transactions": [{
                "type": "withdrawal",
                "date": "2026-12-10T14:30:00",
                "amount": "12.34",
                "currency_code": "EUR",
                "description": "SPAR: milk, bread",
                "source_id": "cash",
                "destination_name": "SPAR",
                "category_name": "Groceries",
                "tags": ["receipt-auto"],
                "notes": "Milch 1.49\nparsed-by: zettel-scan 0.1.0 (test), receipt r1",
                "external_id": "r1",
            }],
        })
    );
}

#[test]
fn describes_a_receipt_without_description_by_its_merchant_and_sends_no_category() {
    let (ops, _) = run_scripted(
        backend().book(&BookedBuilder::new().build(), None),
        [created()],
    );

    let split = &json_body(&ops[0])["transactions"][0];
    assert_eq!(split["description"], "SPAR");
    assert!(split.get("category_name").is_none());
}

#[test]
fn attaches_the_photo_to_the_journal() {
    let photo = BlobRef("photo".to_owned());

    let (ops, id) = run_scripted(
        backend().book(&BookedBuilder::new().build(), Some(photo.clone())),
        [
            created(),
            response(200, &json!({ "data": { "id": "3" } })),
            response(204, &Value::Null),
        ],
    );

    assert_eq!(id, Ok(BookingId("7".to_owned())));
    assert_eq!(request(&ops[1]).url, "https://ff.test/api/v1/attachments");
    assert_eq!(
        json_body(&ops[1]),
        &json!({ "filename": "receipt-r1.jpg", "attachable_type": "TransactionJournal",
                 "attachable_id": "70", "title": "Receipt" })
    );
    let upload = request(&ops[2]);
    assert_eq!(upload.url, "https://ff.test/api/v1/attachments/3/upload");
    assert_eq!(
        upload.body,
        Body::Blob {
            content_type: "application/octet-stream".to_owned(),
            blob: photo
        }
    );
}

#[test]
fn reports_the_booking_whose_photo_was_not_attached() {
    let (_, id) = run_scripted(
        backend().book(
            &BookedBuilder::new().build(),
            Some(BlobRef("photo".to_owned())),
        ),
        [
            created(),
            response(500, &json!({ "message": "Internal error" })),
        ],
    );

    assert!(matches!(
        id,
        Err(FlowError::NotAttached { booking, error })
            if booking.0 == "7" && matches!(*error, FlowError::Rejected { status: 500, .. })
    ));
}

#[test]
fn surfaces_an_unauthenticated_request() {
    let (_, id) = run_scripted(
        backend().book(&BookedBuilder::new().build(), None),
        [response(401, &json!({ "message": "Unauthenticated." }))],
    );

    assert_eq!(
        id,
        Err(FlowError::Rejected {
            status: 401,
            message: "unauthenticated: check the access token".to_owned()
        })
    );
}

#[test]
fn surfaces_the_validation_errors_of_a_refused_booking() {
    let refused = json!({
        "message": "The given data was invalid.",
        "errors": { "transactions.0.source_id": ["This value is invalid for this field."] },
    });

    let (_, id) = run_scripted(
        backend().book(&BookedBuilder::new().build(), None),
        [response(422, &refused)],
    );

    assert_eq!(
        id,
        Err(FlowError::Rejected {
            status: 422,
            message: "The given data was invalid. (transactions.0.source_id: This value is \
                      invalid for this field.)"
                .to_owned()
        })
    );
}

#[test]
fn searches_withdrawals_of_the_same_day_amount_and_currency() {
    let (ops, duplicates) = run_scripted(
        backend().find_duplicates(&BookedBuilder::new().build()),
        [response(200, &json!({ "data": [{ "id": "5" }] }))],
    );

    assert_eq!(duplicates, Ok(vec![BookingId("5".to_owned())]));
    let url = &request(&ops[0]).url;
    let query = url
        .strip_prefix("https://ff.test/api/v1/search/transactions?query=")
        .unwrap();
    assert_eq!(
        decode(query),
        "type:withdrawal date_on:2026-12-10 amount:12.34 currency_is:EUR&page=1"
    );
}

#[test]
fn lists_the_asset_accounts_of_every_page() {
    let page = |id: &str, name: &str, current: u32| {
        response(
            200,
            &json!({ "data": [{ "id": id, "attributes": { "name": name } }],
                     "meta": { "pagination": { "current_page": current, "total_pages": 2 } } }),
        )
    };

    let (ops, accounts) = run_scripted(
        backend().list_accounts(),
        [page("1", "Giro", 1), page("4", "Cash", 2)],
    );

    assert_eq!(
        request(&ops[1]).url,
        "https://ff.test/api/v1/accounts?type=asset&page=2"
    );
    let accounts = accounts.unwrap();
    assert_eq!(accounts.len(), 2);
    assert_eq!(
        (accounts[1].id.as_str(), accounts[1].name.as_str()),
        ("4", "Cash")
    );
}

#[test]
fn lists_the_categories_sorted() {
    let categories = json!({ "data": [
        { "id": "1", "attributes": { "name": "Groceries" } },
        { "id": "2", "attributes": { "name": "Car" } },
    ] });

    let (_, names) = run_scripted(backend().list_categories(), [response(200, &categories)]);

    assert_eq!(names, Ok(vec!["Car".to_owned(), "Groceries".to_owned()]));
}

#[test]
fn updates_only_the_patched_fields_of_the_journal() {
    let patch = ReceiptPatch {
        category: Some("Food".to_owned()),
        ..ReceiptPatch::default()
    };

    let (ops, updated) = run_scripted(
        backend().update(&BookingId("7".to_owned()), &patch),
        [created(), created()],
    );

    assert_eq!(updated, Ok(()));
    assert_eq!(request(&ops[0]).method, Method::Get);
    assert_eq!(request(&ops[1]).method, Method::Put);
    assert_eq!(
        request(&ops[1]).url,
        "https://ff.test/api/v1/transactions/7"
    );
    assert_eq!(
        json_body(&ops[1]),
        &json!({ "apply_rules": true, "transactions": [
            { "transaction_journal_id": "70", "category_name": "Food" }] })
    );
}

#[test]
fn does_not_update_an_unknown_booking() {
    let (ops, updated) = run_scripted(
        backend().update(&BookingId("9".to_owned()), &ReceiptPatch::default()),
        [response(404, &json!({ "message": "Resource not found" }))],
    );

    assert_eq!(ops.len(), 1);
    assert_eq!(updated, Err(FlowError::UnknownBooking("9".to_owned())));
}
