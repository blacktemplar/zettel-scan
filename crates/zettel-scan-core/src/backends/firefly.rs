//! Bookings in Firefly III, through its REST API (v1, checked against the spec of 6.7).
//!
//! A receipt becomes a withdrawal from its account to the merchant's expense account (created by
//! name if new), with the receipt id as its external id; the photo is attached to its journal.
//! A booking's id is the transaction's (group) id, a merchant's its expense account's.
//!
//! Merchant keys are lines `zettel-scan <key>` (e.g. `zettel-scan vat: ATU13585627`) in the
//! notes: a booking's are written with it, an expense account's by the user.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use super::{
    AccountMode, BookedReceipt, BookingId, Capabilities, CategoryMode, LedgerBackend, ReceiptPatch,
};
use crate::{
    config::AccountRef,
    flow::{BlobRef, Flow, FlowError, http},
    http::{Body, HttpRequest, HttpResponse, Method, encode_query_value},
    ledger::{LedgerMerchant, Merchant, MerchantKey, MerchantRef, PastBooking},
};

/// What starts a line of the notes holding a merchant key.
const KEY_PREFIX: &str = "zettel-scan ";

/// The bookings with a key read at most; enough to tell the merchants they are booked to.
const KEY_BOOKINGS: u32 = 100;

/// Books receipts to a Firefly III instance.
#[derive(Debug, Clone)]
pub struct FireflyBackend {
    base_url: String,
    token: String,
}

impl FireflyBackend {
    /// Books to the instance at `base_url` with the personal access token `token`.
    pub fn new(base_url: String, token: String) -> Self {
        FireflyBackend { base_url, token }
    }

    /// A request to the API endpoint `path` (after `/api/v1/`, with its query if any).
    fn request(&self, method: Method, path: &str, body: Body) -> HttpRequest {
        HttpRequest {
            method,
            url: format!("{}/api/v1/{path}", self.base_url.trim_end_matches('/')),
            headers: vec![
                ("Authorization".to_owned(), format!("Bearer {}", self.token)),
                ("Accept".to_owned(), "application/json".to_owned()),
            ],
            body,
        }
    }

    /// Calls the API: the response's JSON (`null` if it has no body).
    fn call(&self, method: Method, path: &str, body: Body) -> Flow<Value> {
        http(self.request(method, path, body))
            .and_then(|response| Flow::from_result(json(&response)))
    }

    /// The `data` items of every page of the listing at `path` (with its query), from `page` on,
    /// after `items`.
    fn pages(&self, path: String, page: u32, mut items: Vec<Value>) -> Flow<Vec<Value>> {
        let backend = self.clone();
        let separator = if path.contains('?') { '&' } else { '?' };
        self.call(
            Method::Get,
            &format!("{path}{separator}page={page}"),
            Body::None,
        )
        .and_then(move |listing| {
            let Some(data) = listing.get("data").and_then(Value::as_array) else {
                return Flow::Failed(missing("data"));
            };
            items.extend(data.iter().cloned());
            let pagination = listing.pointer("/meta/pagination");
            let total_pages = pagination
                .and_then(|pagination| pagination.get("total_pages"))
                .and_then(Value::as_u64)
                .unwrap_or(1);
            if u64::from(page) < total_pages {
                backend.pages(path, page + 1, items)
            } else {
                Flow::Done(items)
            }
        })
    }

    /// Attaches the photo `blob` to the transaction journal `journal`.
    fn attach(&self, journal: String, file_name: String, blob: BlobRef) -> Flow<()> {
        let backend = self.clone();
        let attachment = json!({
            "filename": file_name,
            "attachable_type": "TransactionJournal",
            "attachable_id": journal,
            "title": "Receipt",
        });
        self.call(Method::Post, "attachments", Body::Json(attachment))
            .and_then(move |created| {
                let id = match text(&created, "/data/id") {
                    Ok(id) => id,
                    Err(error) => return Flow::Failed(error),
                };
                let photo = Body::Blob {
                    content_type: "application/octet-stream".to_owned(),
                    blob,
                };
                backend
                    .call(Method::Post, &format!("attachments/{id}/upload"), photo)
                    .map(|_| ())
            })
    }
}

/// The JSON of a successful `response` (`null` if empty), else why the request failed.
fn json(response: &HttpResponse) -> Result<Value, FlowError> {
    if !response.is_success() {
        return Err(FlowError::Rejected {
            status: response.status,
            message: rejection(response),
        });
    }
    if response.body.trim_ascii().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&response.body)
        .map_err(|error| FlowError::Corrupt(format!("the response is no JSON: {error}")))
}

/// Why Firefly refused a request: its message, with the validation errors per field (422).
fn rejection(response: &HttpResponse) -> String {
    if response.status == 401 {
        return "unauthenticated: check the access token".to_owned();
    }
    let Ok(body) = serde_json::from_slice::<Value>(&response.body) else {
        let text = String::from_utf8_lossy(&response.body);
        return text.chars().take(200).collect();
    };
    let mut message = body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("no message")
        .to_owned();
    if let Some(errors) = body.get("errors").and_then(Value::as_object) {
        let errors: Vec<String> = errors
            .iter()
            .map(|(field, messages)| {
                let messages: Vec<&str> = messages
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                format!("{field}: {}", messages.join(" "))
            })
            .collect();
        if !errors.is_empty() {
            message = format!("{message} ({})", errors.join("; "));
        }
    }
    message
}

/// The string at `pointer` in `value` (a number is taken as its digits).
fn text(value: &Value, pointer: &str) -> Result<String, FlowError> {
    match value.pointer(pointer) {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Number(number)) => Ok(number.to_string()),
        _ => Err(missing(pointer)),
    }
}

fn missing(what: &str) -> FlowError {
    FlowError::Corrupt(format!("the response lacks {what}"))
}

/// The line of the notes holding `key`.
fn key_line(key: &MerchantKey) -> String {
    format!("{KEY_PREFIX}{key}")
}

/// The merchant keys in `notes`; lines that are none are ignored.
fn keys_in(notes: &str) -> Vec<MerchantKey> {
    notes
        .lines()
        .filter_map(|line| line.trim().strip_prefix(KEY_PREFIX)?.parse().ok())
        .collect()
}

/// The splits of the transactions (groups) `transactions`.
fn splits(transactions: &[Value]) -> impl Iterator<Item = &Value> {
    transactions
        .iter()
        .filter_map(|group| group.pointer("/attributes/transactions")?.as_array())
        .flatten()
}

/// What a merchant's history needs of the split `split`.
fn past(split: &Value) -> Result<PastBooking, FlowError> {
    Ok(PastBooking {
        merchant: MerchantRef {
            id: text(split, "/destination_id")?,
            name: text(split, "/destination_name")?,
        },
        category: split
            .get("category_name")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// The `data` of a listing.
fn data(listing: &Value) -> Result<&[Value], FlowError> {
    listing
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| missing("data"))
}

/// The notes of a booked receipt: its items, one per line, its merchant keys, and what read it.
fn notes(receipt: &BookedReceipt) -> String {
    let mut lines: Vec<String> = receipt
        .line_items
        .iter()
        .map(|item| match item.amount {
            Some(amount) => format!("{} {amount}", item.text),
            None => item.text.clone(),
        })
        .collect();
    lines.extend(receipt.merchant_keys.iter().map(key_line));
    let source = &receipt.source;
    let mut read_by = vec![source.ocr_engine.clone()];
    read_by.extend(source.llm_model.clone());
    lines.push(format!(
        "parsed-by: zettel-scan {} ({}), receipt {}",
        source.app_version,
        read_by.join(", "),
        source.receipt_id
    ));
    lines.join("\n")
}

/// The split of a withdrawal of `receipt`.
fn split(receipt: &BookedReceipt) -> Value {
    let description = if receipt.description.is_empty() {
        receipt.merchant.name()
    } else {
        &receipt.description
    };
    let mut split = json!({
        "type": "withdrawal",
        "date": receipt.date.to_string(),
        "amount": receipt.amount.to_string(),
        "currency_code": receipt.currency,
        "description": description,
        "source_id": receipt.account.id,
        "tags": receipt.tags,
        "notes": notes(receipt),
        "external_id": receipt.source.receipt_id,
    });
    if let Some(fields) = split.as_object_mut() {
        let (field, value) = destination(&receipt.merchant);
        fields.insert(field.to_owned(), Value::String(value));
        if let Some(category) = &receipt.category {
            fields.insert("category_name".to_owned(), json!(category));
        }
    }
    split
}

/// The field naming the expense account of `merchant` and its value: its id if it exists, else
/// its name (Firefly creates it).
fn destination(merchant: &Merchant) -> (&'static str, String) {
    match merchant {
        Merchant::Existing(merchant) => ("destination_id", merchant.id.clone()),
        Merchant::New(name) => ("destination_name", name.clone()),
    }
}

/// The fields of a split that `patch` changes.
fn patched_fields(patch: &ReceiptPatch) -> Map<String, Value> {
    let ReceiptPatch {
        date,
        amount,
        account,
        merchant,
        category,
        description,
    } = patch;
    let mut fields = Map::new();
    let mut set = |name: &str, value: Option<String>| {
        if let Some(value) = value {
            fields.insert(name.to_owned(), Value::String(value));
        }
    };
    set("date", date.map(|date| date.to_string()));
    set("amount", amount.map(|amount| amount.to_string()));
    set(
        "source_id",
        account.as_ref().map(|account| account.id.clone()),
    );
    if let Some(merchant) = merchant {
        let (field, value) = destination(merchant);
        set(field, Some(value));
    }
    set("category_name", category.clone());
    set("description", description.clone());
    fields
}

impl LedgerBackend for FireflyBackend {
    fn id(&self) -> &str {
        "firefly"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            attachments: true,
            // Firefly creates a category named in a transaction if it is new.
            categories: CategoryMode::FreeText,
            accounts: AccountMode::FromBackend,
            duplicate_search: true,
            update: true,
            tags: true,
            merchant_history: true,
        }
    }

    fn list_accounts(&self) -> Flow<Vec<AccountRef>> {
        self.pages("accounts?type=asset".to_owned(), 1, Vec::new())
            .and_then(|accounts| {
                Flow::from_result(
                    accounts
                        .iter()
                        .map(|account| {
                            Ok(AccountRef {
                                id: text(account, "/id")?,
                                name: text(account, "/attributes/name")?,
                            })
                        })
                        .collect(),
                )
            })
    }

    fn list_categories(&self) -> Flow<Vec<String>> {
        self.pages("categories".to_owned(), 1, Vec::new())
            .and_then(|categories| {
                Flow::from_result(
                    categories
                        .iter()
                        .map(|category| text(category, "/attributes/name"))
                        .collect::<Result<BTreeSet<_>, _>>()
                        .map(|names| names.into_iter().collect()),
                )
            })
    }

    fn find_duplicates(&self, receipt: &BookedReceipt) -> Flow<Vec<BookingId>> {
        let query = format!(
            "type:withdrawal date_on:{} amount:{} currency_is:{}",
            receipt.date.date(),
            receipt.amount,
            receipt.currency
        );
        let path = format!("search/transactions?query={}", encode_query_value(&query));
        self.pages(path, 1, Vec::new()).and_then(|found| {
            Flow::from_result(
                found
                    .iter()
                    .map(|transaction| text(transaction, "/id").map(BookingId))
                    .collect(),
            )
        })
    }

    fn book(&self, receipt: &BookedReceipt, photo: Option<BlobRef>) -> Flow<BookingId> {
        let backend = self.clone();
        let file_name = format!("receipt-{}.jpg", receipt.source.receipt_id);
        let transaction = json!({
            // A request repeated after a lost response is refused instead of booked twice.
            "error_if_duplicate_hash": true,
            "apply_rules": true,
            "transactions": [split(receipt)],
        });
        self.call(Method::Post, "transactions", Body::Json(transaction))
            .and_then(move |created| {
                let ids = text(&created, "/data/id").and_then(|id| {
                    Ok((
                        BookingId(id),
                        text(
                            &created,
                            "/data/attributes/transactions/0/transaction_journal_id",
                        )?,
                    ))
                });
                let (id, journal) = match ids {
                    Ok(ids) => ids,
                    Err(error) => return Flow::Failed(error),
                };
                let Some(blob) = photo else {
                    return Flow::Done(id);
                };
                let booking = id.clone();
                backend
                    .attach(journal, file_name, blob)
                    .map_err(|error| FlowError::NotAttached {
                        booking,
                        error: Box::new(error),
                    })
                    .map(|()| id)
            })
    }

    fn update(&self, id: &BookingId, patch: &ReceiptPatch) -> Flow<()> {
        let backend = self.clone();
        let fields = patched_fields(patch);
        let path = format!("transactions/{}", encode_query_value(&id.0));
        let unknown = id.0.clone();
        http(self.request(Method::Get, &path, Body::None)).and_then(move |response| {
            if response.status == 404 {
                return Flow::Failed(FlowError::UnknownBooking(unknown));
            }
            let journal = json(&response).and_then(|group| {
                text(
                    &group,
                    "/data/attributes/transactions/0/transaction_journal_id",
                )
            });
            let journal = match journal {
                Ok(journal) => journal,
                Err(error) => return Flow::Failed(error),
            };
            let mut split = fields;
            split.insert("transaction_journal_id".to_owned(), Value::String(journal));
            let update = json!({ "apply_rules": true, "transactions": [split] });
            backend
                .call(Method::Put, &path, Body::Json(update))
                .map(|_| ())
        })
    }

    fn list_merchants(&self) -> Flow<Vec<LedgerMerchant>> {
        self.pages("accounts?type=expense".to_owned(), 1, Vec::new())
            .and_then(|accounts| {
                Flow::from_result(
                    accounts
                        .iter()
                        .map(|account| {
                            Ok(LedgerMerchant {
                                merchant: MerchantRef {
                                    id: text(account, "/id")?,
                                    name: text(account, "/attributes/name")?,
                                },
                                keys: account
                                    .pointer("/attributes/notes")
                                    .and_then(Value::as_str)
                                    .map(keys_in)
                                    .unwrap_or_default(),
                            })
                        })
                        .collect(),
                )
            })
    }

    fn bookings_of(&self, merchant: &MerchantRef, limit: u32) -> Flow<Vec<PastBooking>> {
        let id = merchant.id.clone();
        let path = format!(
            "accounts/{}/transactions?type=withdrawal&limit={limit}",
            encode_query_value(&id)
        );
        // the newest first (checked on Firefly 6.7.17)
        self.call(Method::Get, &path, Body::None)
            .and_then(move |listing| {
                Flow::from_result(data(&listing).and_then(|transactions| {
                    splits(transactions)
                        .filter(|split| text(split, "/destination_id").is_ok_and(|to| to == id))
                        .map(past)
                        .collect()
                }))
            })
    }

    fn bookings_with_key(&self, key: &MerchantKey) -> Flow<Vec<PastBooking>> {
        let line = key_line(key);
        if line.contains('"') {
            // it cannot be searched for as a phrase
            return Flow::Done(Vec::new());
        }
        let query = format!("type:withdrawal notes_contains:\"{line}\"");
        let path = format!(
            "search/transactions?query={}&limit={KEY_BOOKINGS}",
            encode_query_value(&query)
        );
        self.call(Method::Get, &path, Body::None)
            .and_then(move |listing| {
                // The search finds the line as part of others too (`name: spar` in `name: spar
                // markt`): only whole lines count.
                Flow::from_result(data(&listing).and_then(|transactions| {
                    splits(transactions)
                        .filter(|split| {
                            split
                                .get("notes")
                                .and_then(Value::as_str)
                                .is_some_and(|notes| {
                                    notes.lines().any(|other| other.trim() == line)
                                })
                        })
                        .map(past)
                        .collect()
                }))
            })
    }
}

#[cfg(test)]
mod tests;
