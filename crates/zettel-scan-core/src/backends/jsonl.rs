//! Bookings in a JSON Lines file: one JSON object per line, appended, never rewritten.
//!
//! A line is a booking (`{"type": "booking", "schema_version": 1, "id": .., "receipt":
//! BookedReceipt, "photo": path or null}`) or a change of an earlier one (`{"type": "patch",
//! "schema_version": 1, "id": .., "patch": ReceiptPatch}`); readers apply the patches in order
//! ([`bookings`]). A booking's id is its receipt's id
//! ([`ReceiptSource::receipt_id`](super::ReceiptSource::receipt_id)); its photo is written to
//! `<photo_dir>/<id>.jpg`. A merchant's id is its name.

use std::{cmp::Reverse, collections::BTreeSet};

use serde::{Deserialize, Serialize};

use super::{
    AccountMode, BookedReceipt, BookingId, Capabilities, CategoryMode, LedgerBackend, ReceiptPatch,
};
use crate::{
    config::AccountRef,
    flow::{BlobRef, Flow, FlowError, append_file, read_file, write_blob},
    ledger::{LedgerMerchant, MerchantKey, MerchantRef, PastBooking},
};

/// The version of the lines written.
pub const SCHEMA_VERSION: u32 = 1;

/// Books receipts to a JSON Lines file.
#[derive(Debug, Clone)]
pub struct JsonLinesBackend {
    path: String,
    photo_dir: Option<String>,
}

impl JsonLinesBackend {
    /// Books to the file at `path`, and the photos to `photo_dir` if given.
    pub fn new(path: String, photo_dir: Option<String>) -> Self {
        JsonLinesBackend { path, photo_dir }
    }

    /// The bookings of the file, then `then` of them.
    fn read<T: 'static>(
        &self,
        then: impl FnOnce(Vec<Booking>) -> Result<T, FlowError> + Send + 'static,
    ) -> Flow<T> {
        read_file(self.path.clone()).and_then(|contents| {
            Flow::from_result(bookings(&contents.unwrap_or_default()).and_then(then))
        })
    }
}

/// A booking of the file, with the patches of it applied.
#[derive(Debug, Clone, PartialEq)]
pub struct Booking {
    pub id: BookingId,
    pub receipt: BookedReceipt,
    /// The path of its photo, if kept.
    pub photo: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Line {
    Booking {
        schema_version: u32,
        id: BookingId,
        receipt: Box<BookedReceipt>,
        photo: Option<String>,
    },
    Patch {
        schema_version: u32,
        id: BookingId,
        patch: ReceiptPatch,
    },
}

impl Line {
    fn schema_version(&self) -> u32 {
        match self {
            Line::Booking { schema_version, .. } | Line::Patch { schema_version, .. } => {
                *schema_version
            }
        }
    }

    /// The line as written to the file, with its newline.
    fn to_bytes(&self) -> Result<Vec<u8>, FlowError> {
        let mut bytes =
            serde_json::to_vec(self).map_err(|error| FlowError::Corrupt(error.to_string()))?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

/// The bookings of a JSON Lines file's `contents`, in the order booked, with the patches applied.
///
/// # Errors
///
/// [`FlowError::Corrupt`] if a line is no booking or patch of a known schema version, or a patch
/// is of no earlier booking.
pub fn bookings(contents: &[u8]) -> Result<Vec<Booking>, FlowError> {
    let mut bookings: Vec<Booking> = Vec::new();
    for (index, line) in contents.split(|&byte| byte == b'\n').enumerate() {
        let corrupt =
            |message: String| FlowError::Corrupt(format!("line {}: {message}", index + 1));
        if line.trim_ascii().is_empty() {
            continue;
        }
        let line: Line =
            serde_json::from_slice(line).map_err(|error| corrupt(error.to_string()))?;
        if line.schema_version() != SCHEMA_VERSION {
            return Err(corrupt(format!(
                "schema version {} is not supported",
                line.schema_version()
            )));
        }
        match line {
            Line::Booking {
                id, receipt, photo, ..
            } => bookings.push(Booking {
                id,
                receipt: *receipt,
                photo,
            }),
            Line::Patch { id, patch, .. } => {
                let booking = bookings
                    .iter_mut()
                    .find(|booking| booking.id == id)
                    .ok_or_else(|| corrupt(format!("a patch of {id:?}, which is not booked")))?;
                booking.receipt = booking.receipt.clone().patched(&patch);
            }
        }
    }
    Ok(bookings)
}

impl Booking {
    /// What a merchant's history needs of it.
    fn past(&self) -> PastBooking {
        let name = self.receipt.merchant.name().to_owned();
        PastBooking {
            merchant: MerchantRef {
                id: name.clone(),
                name,
            },
            category: self.receipt.category.clone(),
        }
    }
}

/// `id` as part of a file name: characters other than ASCII letters, digits, `-` and `_` replaced
/// by `_`.
fn file_name(id: &BookingId) -> String {
    id.0.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

impl LedgerBackend for JsonLinesBackend {
    fn id(&self) -> &str {
        "jsonl"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            attachments: self.photo_dir.is_some(),
            categories: CategoryMode::FreeText,
            accounts: AccountMode::FreeText,
            duplicate_search: true,
            update: true,
            tags: true,
            merchant_history: true,
        }
    }

    fn list_accounts(&self) -> Flow<Vec<AccountRef>> {
        Flow::Done(Vec::new())
    }

    fn list_categories(&self) -> Flow<Vec<String>> {
        self.read(|bookings| {
            let categories: BTreeSet<String> = bookings
                .into_iter()
                .filter_map(|booking| booking.receipt.category)
                .collect();
            Ok(categories.into_iter().collect())
        })
    }

    fn find_duplicates(&self, receipt: &BookedReceipt) -> Flow<Vec<BookingId>> {
        let receipt = receipt.clone();
        self.read(move |bookings| {
            Ok(bookings
                .into_iter()
                .filter(|booking| {
                    let booked = &booking.receipt;
                    booked.date.date() == receipt.date.date()
                        && booked.amount == receipt.amount
                        && booked.currency == receipt.currency
                })
                .map(|booking| booking.id)
                .collect())
        })
    }

    fn book(&self, receipt: &BookedReceipt, photo: Option<BlobRef>) -> Flow<BookingId> {
        let id = BookingId(receipt.source.receipt_id.clone());
        let photo = photo.zip(self.photo_dir.as_ref()).map(|(blob, dir)| {
            let dir = dir.strip_suffix('/').unwrap_or(dir);
            (format!("{dir}/{}.jpg", file_name(&id)), blob)
        });
        let line = Line::Booking {
            schema_version: SCHEMA_VERSION,
            id: id.clone(),
            receipt: Box::new(receipt.clone()),
            photo: photo.as_ref().map(|(path, _)| path.clone()),
        };
        let bytes = match line.to_bytes() {
            Ok(bytes) => bytes,
            Err(error) => return Flow::Failed(error),
        };
        let path = self.path.clone();
        let written = match photo {
            Some((photo_path, blob)) => write_blob(photo_path, blob),
            None => Flow::Done(()),
        };
        written.and_then(|()| append_file(path, bytes).map(|()| id))
    }

    fn update(&self, id: &BookingId, patch: &ReceiptPatch) -> Flow<()> {
        let line = Line::Patch {
            schema_version: SCHEMA_VERSION,
            id: id.clone(),
            patch: patch.clone(),
        };
        let id = id.clone();
        let path = self.path.clone();
        self.read(move |bookings| {
            if bookings.iter().any(|booking| booking.id == id) {
                line.to_bytes()
            } else {
                Err(FlowError::UnknownBooking(id.0))
            }
        })
        .and_then(|bytes| append_file(path, bytes))
    }

    fn list_merchants(&self) -> Flow<Vec<LedgerMerchant>> {
        self.read(|bookings| {
            let names: BTreeSet<String> = bookings
                .iter()
                .map(|booking| booking.receipt.merchant.name().to_owned())
                .collect();
            Ok(names
                .into_iter()
                .map(|name| LedgerMerchant {
                    merchant: MerchantRef {
                        id: name.clone(),
                        name,
                    },
                    keys: Vec::new(),
                })
                .collect())
        })
    }

    fn bookings_of(&self, merchant: &MerchantRef, limit: u32) -> Flow<Vec<PastBooking>> {
        let name = merchant.id.clone();
        self.read(move |mut bookings| {
            bookings.retain(|booking| booking.receipt.merchant.name() == name);
            // stable: of a day, the last booked first
            bookings.reverse();
            bookings.sort_by_key(|booking| Reverse(booking.receipt.date));
            Ok(bookings
                .iter()
                .take(usize::try_from(limit).unwrap_or(usize::MAX))
                .map(Booking::past)
                .collect())
        })
    }

    fn bookings_with_key(&self, key: &MerchantKey) -> Flow<Vec<PastBooking>> {
        let key = key.clone();
        self.read(move |bookings| {
            Ok(bookings
                .iter()
                .filter(|booking| booking.receipt.merchant_keys.contains(&key))
                .map(Booking::past)
                .collect())
        })
    }
}

#[cfg(test)]
mod tests;
