//! What the server does with receipts: reads them in the order they came, books those it may,
//! keeps the others for review, and books, edits and retries them as the user says.

use std::{
    collections::VecDeque,
    sync::{Condvar, Mutex, PoisonError},
};

use jiff::{Timestamp, civil::DateTime};
use rust_decimal::Decimal;
use serde::Serialize;
use zettel_scan_core::{
    backends::{BookedReceipt, NotBookable, ReceiptEdits, ReceiptSource},
    config::Config,
    flow::BlobRef,
    receipt::ReviewReason,
};
use zettel_scan_io::{backend::Backend, flows::Io};

use crate::{
    notify::{Notification, Notifier},
    reader::Reader,
    store::{Read, Receipt, ReceiptId, State, Store, StoreError},
};

/// Why the service could not do what it was asked.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("there is no receipt {0}")]
    NotFound(ReceiptId),
    /// The receipt's state does not allow it.
    #[error("the receipt is {state}, so it cannot be {what}")]
    Conflict {
        state: &'static str,
        what: &'static str,
    },
    #[error("the receipt cannot be booked: {0}")]
    NotBookable(#[from] NotBookable),
    #[error("the backend {0} cannot change bookings")]
    NoUpdate(String),
    #[error("the backend failed: {0}")]
    Backend(#[from] zettel_scan_io::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// The error of a receipt left [`State::Booking`] by a restart.
const INTERRUPTED: &str = "the server stopped while booking it, which may have been booked: \
                           retrying checks for that";

/// The blob of a receipt's photo in the booking flows.
const PHOTO: &str = "photo";

/// The receipts and what is done with them.
pub struct Service {
    store: Store,
    config: Config,
    backend: Backend,
    io: Io,
    reader: Box<dyn Reader>,
    notifier: Option<Box<dyn Notifier>>,
    /// The server's address as the user's devices reach it, for links in notifications.
    url: Option<String>,
    /// Held while the backend books or changes a booking: one at a time, so that a duplicate
    /// check sees the bookings before it.
    booking: Mutex<()>,
    queue: Queue,
}

impl Service {
    /// A service keeping its receipts in `store`, booking them to `backend` as `config` says
    /// (with `io`), reading them with `reader`.
    pub fn new(
        store: Store,
        config: Config,
        backend: Backend,
        io: Io,
        reader: Box<dyn Reader>,
    ) -> Self {
        Service {
            store,
            config,
            backend,
            io,
            reader,
            notifier: None,
            url: None,
            booking: Mutex::new(()),
            queue: Queue::default(),
        }
    }

    /// This service, telling the user with `notifier` of each receipt read: booked, waiting for
    /// review or failed.
    #[must_use]
    pub fn with_notifier(mut self, notifier: Box<dyn Notifier>) -> Self {
        self.notifier = Some(notifier);
        self
    }

    /// This service, linking receipts in notifications as `<url>/receipts/<id>`.
    #[must_use]
    pub fn with_url(mut self, url: String) -> Self {
        self.url = Some(url.trim_end_matches('/').to_owned());
        self
    }

    /// Takes up what a stop interrupted: receipts being read are read again, those being booked
    /// failed (booking them again checks for a duplicate); queues the receipts waiting to be
    /// read, oldest first. Call it once, before [`Service::work`].
    ///
    /// # Errors
    ///
    /// If the store fails.
    pub fn recover(&self) -> Result<(), StoreError> {
        for receipt in self.store.list()?.into_iter().rev() {
            let id = receipt.id;
            match receipt.state {
                State::Queued => self.queue.push(id),
                State::Reading => {
                    self.store.set(&id, State::Queued)?;
                    self.queue.push(id);
                }
                State::Booking { read } => {
                    let failed = State::Failed {
                        read: Some(read),
                        error: INTERRUPTED.to_owned(),
                    };
                    self.store.set(&id, failed)?;
                }
                State::NeedsReview { .. } | State::Booked { .. } | State::Failed { .. } => {}
            }
        }
        Ok(())
    }

    /// Reads the queued receipts as they come, one at a time; never returns.
    pub fn work(&self) -> ! {
        loop {
            let id = self.queue.wait();
            self.process(&id);
        }
    }

    /// Reads the queued receipts, until none is left.
    #[cfg(test)]
    pub fn work_queued(&self) {
        while let Some(id) = self.queue.pop() {
            self.process(&id);
        }
    }

    /// Takes the photo `upload` (JPEG or PNG), uploaded at `now`, and queues it to be read.
    ///
    /// # Errors
    ///
    /// If the store fails.
    pub fn upload(&self, upload: &[u8], now: Timestamp) -> Result<Receipt, ServiceError> {
        let receipt = self.store.add(upload, now)?;
        self.queue.push(receipt.id.clone());
        Ok(receipt)
    }

    /// The receipts, newest first.
    ///
    /// # Errors
    ///
    /// If the store fails.
    pub fn list(&self) -> Result<Vec<Summary>, ServiceError> {
        Ok(self.store.list()?.iter().map(Summary::of).collect())
    }

    /// The receipt `id`.
    ///
    /// # Errors
    ///
    /// If there is none, or the store fails.
    pub fn get(&self, id: &ReceiptId) -> Result<Receipt, ServiceError> {
        self.store
            .get(id)?
            .ok_or_else(|| ServiceError::NotFound(id.clone()))
    }

    /// The photo of the receipt `id` (JPEG or PNG): cut to the paper once read.
    ///
    /// # Errors
    ///
    /// If there is none, or the store fails.
    pub fn photo(&self, id: &ReceiptId) -> Result<Vec<u8>, ServiceError> {
        self.store
            .photo(id)?
            .ok_or_else(|| ServiceError::NotFound(id.clone()))
    }

    /// Replaces the user's edits of the receipt `id` with `edits`. A booked receipt's booking is
    /// changed with them.
    ///
    /// # Errors
    ///
    /// If there is no such receipt, it is not read or is being booked, its booking cannot be
    /// changed (the backend cannot, or the edits leave a value it needs missing), or the backend
    /// or the store fails.
    pub fn edit(&self, id: &ReceiptId, edits: ReceiptEdits) -> Result<Receipt, ServiceError> {
        if matches!(self.get(id)?.state, State::Booked { .. }) {
            return self.edit_booked(id, edits);
        }
        let updated = self.store.update(id, |state| match state {
            State::NeedsReview { read }
            | State::Failed {
                read: Some(read), ..
            } => {
                read.edits = edits;
                Ok(())
            }
            other => Err(ServiceError::Conflict {
                state: other.name(),
                what: "edited",
            }),
        })?;
        self.found(id, updated)
    }

    fn edit_booked(&self, id: &ReceiptId, edits: ReceiptEdits) -> Result<Receipt, ServiceError> {
        let _booking = self.booking.lock().unwrap_or_else(PoisonError::into_inner);
        // Only edits change a booked receipt, and they hold the lock: it is still booked.
        let state = self.get(id)?.state;
        let State::Booked {
            read,
            booking,
            booked,
        } = state
        else {
            return Err(ServiceError::Conflict {
                state: state.name(),
                what: "edited",
            });
        };
        if !self.backend.capabilities().update {
            return Err(ServiceError::NoUpdate(self.backend.id().to_owned()));
        }
        let edited = BookedReceipt::new(&read.parsed, &edits, &self.config, read.source.clone())?;
        let patch = booked.patch_to(&edited);
        if patch != Default::default() {
            self.io.run(self.backend.update(&booking, &patch))?;
        }
        let state = State::Booked {
            read: Read { edits, ..read },
            booked: Box::new(booked.patched(&patch)),
            booking,
        };
        self.save(id, state)
    }

    /// Books the receipt `id` waiting for review or failed, as the user confirmed it: whatever
    /// its review reasons.
    ///
    /// # Errors
    ///
    /// If there is no such receipt, it is in another state, a value it needs is missing, or the
    /// store fails. The backend's failure is the receipt's: it is [`State::Failed`].
    pub fn book(&self, id: &ReceiptId) -> Result<Receipt, ServiceError> {
        let claimed = self.store.update(id, |state| {
            let read = match state {
                State::NeedsReview { read }
                | State::Failed {
                    read: Some(read), ..
                } => read,
                other => {
                    return Err(ServiceError::Conflict {
                        state: other.name(),
                        what: "booked",
                    });
                }
            };
            BookedReceipt::new(&read.parsed, &read.edits, &self.config, read.source.clone())?;
            let read = Read {
                confirmed: true,
                ..read.clone()
            };
            *state = State::Booking { read: read.clone() };
            Ok(read)
        })?;
        let Some((read, _)) = claimed else {
            return Err(ServiceError::NotFound(id.clone()));
        };
        self.settle(id, read)
    }

    /// Tries the failed receipt `id` again: reads it again if it was not read, else books it if
    /// it may be.
    ///
    /// # Errors
    ///
    /// If there is no such receipt, it did not fail, or the store fails.
    pub fn retry(&self, id: &ReceiptId) -> Result<Receipt, ServiceError> {
        let claimed = self.store.update(id, |state| match state {
            State::Failed { read: None, .. } => {
                *state = State::Queued;
                Ok(None)
            }
            State::Failed {
                read: Some(read), ..
            } => {
                let read = read.clone();
                *state = State::Booking { read: read.clone() };
                Ok(Some(read))
            }
            other => Err(ServiceError::Conflict {
                state: other.name(),
                what: "retried",
            }),
        })?;
        let Some((read, receipt)) = claimed else {
            return Err(ServiceError::NotFound(id.clone()));
        };
        match read {
            Some(read) => self.settle(id, read),
            None => {
                self.queue.push(id.clone());
                Ok(receipt)
            }
        }
    }

    /// Reads the queued receipt `id`, books it if it may, and tells the user.
    fn process(&self, id: &ReceiptId) {
        if let Err(error) = self.try_process(id) {
            eprintln!("receipt {id}: {error}");
        }
    }

    fn try_process(&self, id: &ReceiptId) -> Result<(), ServiceError> {
        let claimed = self.store.update(id, |state| {
            let queued = *state == State::Queued;
            if queued {
                *state = State::Reading;
            }
            Ok::<_, StoreError>(queued)
        })?;
        if !matches!(claimed, Some((true, _))) {
            return Ok(());
        }
        let upload = self.store.upload(id)?;
        let receipt = match self.reader.read(&upload, &*self.backend, &self.io) {
            Ok(reading) => {
                self.store.set_photo(id, &reading.photo)?;
                let read = Read {
                    source: ReceiptSource {
                        receipt_id: id.to_string(),
                        app_version: env!("CARGO_PKG_VERSION").to_owned(),
                        ocr_engine: reading.ocr_engine,
                        llm_model: reading.llm_model,
                        qr_code: reading.qr_code,
                    },
                    parsed: reading.parsed,
                    edits: ReceiptEdits::default(),
                    confirmed: false,
                };
                self.settle(id, read)?
            }
            Err(error) => {
                let failed = State::Failed { read: None, error };
                self.save(id, failed)?
            }
        };
        self.notify(&receipt);
        Ok(())
    }

    /// Books `read`, the receipt `id` this caller holds (being read or booked), if it may be:
    /// confirmed, or with nothing to review and `auto_book` on; else it waits for review, as
    /// it does if a booking of the same day and amount exists (unless confirmed). A receipt
    /// lacking a value or failing in the backend fails.
    fn settle(&self, id: &ReceiptId, mut read: Read) -> Result<Receipt, ServiceError> {
        if !read.confirmed && (read.parsed.needs_review() || !self.config.auto_book) {
            return self.save(id, State::NeedsReview { read });
        }
        let booked = match BookedReceipt::new(
            &read.parsed,
            &read.edits,
            &self.config,
            read.source.clone(),
        ) {
            Ok(booked) => booked,
            Err(error) => return self.fail(id, read, &error),
        };
        self.save(id, State::Booking { read: read.clone() })?;
        let _booking = self.booking.lock().unwrap_or_else(PoisonError::into_inner);
        if !read.confirmed {
            match self.io.run(self.backend.find_duplicates(&booked)) {
                Ok(bookings) if !bookings.is_empty() => {
                    let reasons = &mut read.parsed.review_reasons;
                    reasons
                        .retain(|reason| !matches!(reason, ReviewReason::PossibleDuplicate { .. }));
                    reasons.push(ReviewReason::PossibleDuplicate { bookings });
                    return self.save(id, State::NeedsReview { read });
                }
                Ok(_) => {}
                Err(error) => return self.fail(id, read, &error),
            }
        }
        let photo = self.store.photo(id)?;
        let blob = photo.as_ref().map(|_| BlobRef(PHOTO.to_owned()));
        let io = match photo {
            Some(photo) => self.io.clone().with_blob(BlobRef(PHOTO.to_owned()), photo),
            None => self.io.clone(),
        };
        match io.run(self.backend.book(&booked, blob)) {
            Ok(booking) => self.save(
                id,
                State::Booked {
                    read,
                    booking,
                    booked: Box::new(booked),
                },
            ),
            Err(error) => self.fail(id, read, &error),
        }
    }

    fn fail(
        &self,
        id: &ReceiptId,
        read: Read,
        error: &dyn std::error::Error,
    ) -> Result<Receipt, ServiceError> {
        let failed = State::Failed {
            read: Some(read),
            error: error.to_string(),
        };
        self.save(id, failed)
    }

    fn save(&self, id: &ReceiptId, state: State) -> Result<Receipt, ServiceError> {
        self.store
            .set(id, state)?
            .ok_or_else(|| ServiceError::NotFound(id.clone()))
    }

    /// The receipt of an update, if there was one to update.
    fn found(
        &self,
        id: &ReceiptId,
        updated: Option<((), Receipt)>,
    ) -> Result<Receipt, ServiceError> {
        updated
            .map(|((), receipt)| receipt)
            .ok_or_else(|| ServiceError::NotFound(id.clone()))
    }

    /// Tells the user what became of the receipt read.
    fn notify(&self, receipt: &Receipt) {
        let Some(notifier) = &self.notifier else {
            return;
        };
        let summary = Summary::of(receipt);
        let what = || {
            let merchant = summary.merchant.as_deref().unwrap_or("?");
            match (summary.total, &summary.currency) {
                (Some(total), Some(currency)) => format!("{merchant}, {total} {currency}"),
                _ => merchant.to_owned(),
            }
        };
        let (title, message) = match &receipt.state {
            State::Booked { booked, .. } => (
                format!("Booked: {}", what()),
                match &booked.category {
                    Some(category) => format!("{category}: {}", booked.description),
                    None => booked.description.clone(),
                },
            ),
            State::NeedsReview { .. } => (
                format!("To review: {}", what()),
                if summary.review.is_empty() {
                    "Nothing doubtful; it waits for you, as auto_book is off.".to_owned()
                } else {
                    let reasons: Vec<String> = summary.review.iter().map(describe).collect();
                    reasons.join(", ")
                },
            ),
            State::Failed { error, .. } => ("Receipt failed".to_owned(), error.clone()),
            State::Queued | State::Reading | State::Booking { .. } => return,
        };
        let notification = Notification {
            title,
            message,
            link: self
                .url
                .as_ref()
                .map(|url| format!("{url}/receipts/{}", receipt.id)),
        };
        if let Err(error) = notifier.notify(&notification) {
            eprintln!("receipt {}: notifying failed: {error}", receipt.id);
        }
    }
}

/// `reason` in a few words.
fn describe(reason: &ReviewReason) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|value| match value {
            serde_json::Value::String(name) => Some(name),
            serde_json::Value::Object(map) => map.keys().next().cloned(),
            _ => None,
        })
        .unwrap_or_default()
        .replace('_', " ")
}

/// A receipt in the list: the values it is (or would be) booked with.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub id: ReceiptId,
    pub uploaded: Timestamp,
    pub state: &'static str,
    pub merchant: Option<String>,
    pub date: Option<DateTime>,
    pub total: Option<Decimal>,
    pub currency: Option<String>,
    pub category: Option<String>,
    /// Why it waits for review: the blocking review reasons.
    pub review: Vec<ReviewReason>,
    /// Why it failed.
    pub error: Option<String>,
}

impl Summary {
    fn of(receipt: &Receipt) -> Self {
        let read = receipt.state.read();
        let edits = read.map(|read| &read.edits);
        let parsed = read.map(|read| &read.parsed);
        let (merchant, date, total, category) = match &receipt.state {
            State::Booked { booked, .. } => (
                Some(booked.merchant.name().to_owned()),
                Some(booked.date),
                Some(booked.amount),
                booked.category.clone(),
            ),
            _ => (
                edits
                    .and_then(|edits| edits.merchant.as_ref())
                    .or_else(|| parsed?.ledger.as_ref().map(|ledger| &ledger.merchant))
                    .map(|merchant| merchant.name().to_owned())
                    .or_else(|| parsed?.merchant.value.clone()),
                edits
                    .and_then(|edits| edits.date)
                    .or_else(|| parsed?.date.value),
                edits
                    .and_then(|edits| edits.total)
                    .or_else(|| parsed?.total.value),
                edits
                    .and_then(|edits| edits.category.clone())
                    .or_else(|| parsed?.category.value.clone()),
            ),
        };
        Summary {
            id: receipt.id.clone(),
            uploaded: receipt.uploaded,
            state: receipt.state.name(),
            merchant,
            date,
            total,
            currency: parsed.map(|parsed| parsed.currency.clone()),
            category,
            review: match &receipt.state {
                State::NeedsReview { read } => read
                    .parsed
                    .review_reasons
                    .iter()
                    .filter(|reason| reason.is_blocking())
                    .cloned()
                    .collect(),
                _ => Vec::new(),
            },
            error: match &receipt.state {
                State::Failed { error, .. } => Some(error.clone()),
                _ => None,
            },
        }
    }
}

/// The receipts waiting to be read, oldest first.
#[derive(Default)]
struct Queue {
    ids: Mutex<VecDeque<ReceiptId>>,
    added: Condvar,
}

impl Queue {
    fn push(&self, id: ReceiptId) {
        self.ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(id);
        self.added.notify_one();
    }

    #[cfg(test)]
    fn pop(&self) -> Option<ReceiptId> {
        self.ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }

    /// The oldest receipt, once there is one.
    fn wait(&self) -> ReceiptId {
        let mut ids = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(id) = ids.pop_front() {
                return id;
            }
            ids = self.added.wait(ids).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

#[cfg(test)]
mod tests;
