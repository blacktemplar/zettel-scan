//! The receipts on disk: a directory per receipt in `<data>/receipts`, holding the photo as
//! uploaded (`upload`), the receipt cut from it (`receipt.jpg`, once read) and its record
//! (`receipt.json`, replaced as a whole on every change).

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use zettel_scan_core::{
    backends::{BookedReceipt, BookingId, ReceiptEdits, ReceiptSource},
    receipt::ParsedReceipt,
};

/// A receipt's id: the time of its upload (UTC, to the millisecond), with `-2`, `-3`, .. if
/// another came at the same time. Only ASCII letters, digits, `.` and `-`, so a file name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ReceiptId(String);

impl ReceiptId {
    /// `id` if it is a receipt id's shape: 1 to 64 of ASCII letters, digits, `.` and `-`, not
    /// starting with `.`.
    pub fn parse(id: &str) -> Option<Self> {
        let shaped = (1..=64).contains(&id.len())
            && !id.starts_with('.')
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        shaped.then(|| ReceiptId(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ReceiptId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for ReceiptId {
    type Error = String;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        ReceiptId::parse(&id).ok_or_else(|| format!("{id:?} is no receipt id"))
    }
}

impl From<ReceiptId> for String {
    fn from(id: ReceiptId) -> Self {
        id.0
    }
}

/// A receipt the server took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub id: ReceiptId,
    pub uploaded: Timestamp,
    #[serde(flatten)]
    pub state: State,
}

/// Where a receipt is on its way from the photo to the ledger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    /// Waiting to be read.
    Queued,
    /// Being read (OCR, QR codes, LLM, ledger).
    Reading,
    /// Read, waiting for the user: its review reasons, or every receipt if `auto_book` is off.
    NeedsReview { read: Read },
    /// Being booked.
    Booking { read: Read },
    Booked {
        read: Read,
        /// The backend's id of the booking.
        booking: BookingId,
        /// What the backend holds.
        booked: Box<BookedReceipt>,
    },
    /// Reading or booking failed; `read` if it was read.
    Failed { read: Option<Read>, error: String },
}

impl State {
    /// The state's name, as serialized.
    pub fn name(&self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Reading => "reading",
            State::NeedsReview { .. } => "needs_review",
            State::Booking { .. } => "booking",
            State::Booked { .. } => "booked",
            State::Failed { .. } => "failed",
        }
    }

    /// What was read of the receipt, if it was.
    pub fn read(&self) -> Option<&Read> {
        match self {
            State::Queued | State::Reading => None,
            State::NeedsReview { read } | State::Booking { read } | State::Booked { read, .. } => {
                Some(read)
            }
            State::Failed { read, .. } => read.as_ref(),
        }
    }
}

/// A receipt as read, with the user's edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Read {
    pub source: ReceiptSource,
    pub parsed: ParsedReceipt,
    #[serde(default)]
    pub edits: ReceiptEdits,
    /// The user confirmed it: it is booked despite its review reasons.
    #[serde(default)]
    pub confirmed: bool,
}

/// Why the store failed.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{context} {}: {source}", path.display())]
    Io {
        context: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{} is corrupt: {source}", path.display())]
    Corrupt {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

/// The receipts in a directory.
pub struct Store {
    dir: PathBuf,
    /// Held while a receipt's record is read, changed and written, so that changes of the same
    /// receipt follow each other.
    lock: Mutex<()>,
}

/// The file of a receipt's photo as uploaded.
const UPLOAD: &str = "upload";
/// The file of a receipt's photo cut to the paper, once read.
const PHOTO: &str = "receipt.jpg";
/// The file of a receipt's record.
const RECORD: &str = "receipt.json";

impl Store {
    /// The store in `dir`, created if missing.
    ///
    /// # Errors
    ///
    /// If it cannot be created.
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        let dir = dir.join("receipts");
        fs::create_dir_all(&dir).map_err(io_error("creating", &dir))?;
        Ok(Store {
            dir,
            lock: Mutex::new(()),
        })
    }

    /// Adds a receipt of the photo `upload`, uploaded at `now`, [`State::Queued`].
    ///
    /// # Errors
    ///
    /// If it cannot be written.
    pub fn add(&self, upload: &[u8], now: Timestamp) -> Result<Receipt, StoreError> {
        let base = now.strftime("%Y%m%dT%H%M%S%.3fZ").to_string();
        let mut n = 1;
        let (id, dir) = loop {
            let id = match n {
                1 => base.clone(),
                n => format!("{base}-{n}"),
            };
            let dir = self.dir.join(&id);
            match fs::create_dir(&dir) {
                Ok(()) => break (ReceiptId(id), dir),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => n += 1,
                Err(error) => return Err(io_error("creating", &dir)(error)),
            }
        };
        let path = dir.join(UPLOAD);
        fs::write(&path, upload).map_err(io_error("writing", &path))?;
        let receipt = Receipt {
            id,
            uploaded: now,
            state: State::Queued,
        };
        self.save(&receipt)?;
        Ok(receipt)
    }

    /// The receipt `id`, `None` if there is none.
    ///
    /// # Errors
    ///
    /// If its record cannot be read.
    pub fn get(&self, id: &ReceiptId) -> Result<Option<Receipt>, StoreError> {
        let path = self.dir.join(id.as_str()).join(RECORD);
        let json = match fs::read(&path) {
            Ok(json) => json,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error("reading", &path)(error)),
        };
        serde_json::from_slice(&json)
            .map(Some)
            .map_err(|source| StoreError::Corrupt { path, source })
    }

    /// The receipts, newest first.
    ///
    /// # Errors
    ///
    /// If a record cannot be read.
    pub fn list(&self) -> Result<Vec<Receipt>, StoreError> {
        let entries = fs::read_dir(&self.dir).map_err(io_error("reading", &self.dir))?;
        let mut ids = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_error("reading", &self.dir))?;
            if let Some(id) = entry.file_name().to_str().and_then(ReceiptId::parse) {
                ids.push(id);
            }
        }
        ids.sort_by(|a, b| b.cmp(a));
        let mut receipts = Vec::new();
        for id in ids {
            // a directory without a record is an upload cut short
            if let Some(receipt) = self.get(&id)? {
                receipts.push(receipt);
            }
        }
        Ok(receipts)
    }

    /// Changes the state of the receipt `id` with `change`, and saves it if `change` succeeds.
    /// Changes of the same store follow each other. `None` if there is no such receipt.
    ///
    /// # Errors
    ///
    /// `change`'s error, or if the record cannot be read or written.
    pub fn update<T, E: From<StoreError>>(
        &self,
        id: &ReceiptId,
        change: impl FnOnce(&mut State) -> Result<T, E>,
    ) -> Result<Option<(T, Receipt)>, E> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(mut receipt) = self.get(id)? else {
            return Ok(None);
        };
        let output = change(&mut receipt.state)?;
        self.save(&receipt)?;
        Ok(Some((output, receipt)))
    }

    /// Sets the state of the receipt `id`.
    ///
    /// # Errors
    ///
    /// If the record cannot be read or written.
    pub fn set(&self, id: &ReceiptId, state: State) -> Result<Option<Receipt>, StoreError> {
        Ok(self
            .update(id, |current| {
                *current = state;
                Ok::<_, StoreError>(())
            })?
            .map(|((), receipt)| receipt))
    }

    /// The photo of the receipt `id` as uploaded.
    ///
    /// # Errors
    ///
    /// If it cannot be read.
    pub fn upload(&self, id: &ReceiptId) -> Result<Vec<u8>, StoreError> {
        let path = self.dir.join(id.as_str()).join(UPLOAD);
        fs::read(&path).map_err(io_error("reading", &path))
    }

    /// Stores `jpeg` as the photo of the receipt `id` cut to the paper.
    ///
    /// # Errors
    ///
    /// If it cannot be written.
    pub fn set_photo(&self, id: &ReceiptId, jpeg: &[u8]) -> Result<(), StoreError> {
        let path = self.dir.join(id.as_str()).join(PHOTO);
        write_atomically(&path, jpeg)
    }

    /// The photo of the receipt `id`: cut to the paper if it was read, else as uploaded; `None`
    /// if there is none.
    ///
    /// # Errors
    ///
    /// If it cannot be read.
    pub fn photo(&self, id: &ReceiptId) -> Result<Option<Vec<u8>>, StoreError> {
        let dir = self.dir.join(id.as_str());
        for name in [PHOTO, UPLOAD] {
            let path = dir.join(name);
            match fs::read(&path) {
                Ok(photo) => return Ok(Some(photo)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error("reading", &path)(error)),
            }
        }
        Ok(None)
    }

    fn save(&self, receipt: &Receipt) -> Result<(), StoreError> {
        let path = self.dir.join(receipt.id.as_str()).join(RECORD);
        let json = serde_json::to_vec_pretty(receipt).map_err(|source| StoreError::Corrupt {
            path: path.clone(),
            source,
        })?;
        write_atomically(&path, &json)
    }
}

/// Writes `contents` to `path` through a temporary file renamed over it, so that a crash leaves
/// the old contents or the new, never a part.
fn write_atomically(path: &Path, contents: &[u8]) -> Result<(), StoreError> {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, contents).map_err(io_error("writing", &temporary))?;
    fs::rename(&temporary, path).map_err(io_error("writing", path))
}

fn io_error(context: &'static str, path: &Path) -> impl FnOnce(io::Error) -> StoreError {
    let path = path.to_owned();
    move |source| StoreError::Io {
        context,
        path,
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + seconds).unwrap()
    }

    #[test]
    fn adds_a_queued_receipt_named_by_its_time() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();

        let receipt = store.add(b"photo", at(0)).unwrap();

        assert_eq!(receipt.id.as_str(), "20270115T080000.000Z");
        assert_eq!(receipt.state, State::Queued);
        assert_eq!(store.get(&receipt.id).unwrap(), Some(receipt.clone()));
        assert_eq!(store.upload(&receipt.id).unwrap(), b"photo");
    }

    #[test]
    fn gives_receipts_of_the_same_time_ids_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();

        let first = store.add(b"1", at(0)).unwrap();
        let second = store.add(b"2", at(0)).unwrap();

        assert_eq!(second.id.as_str(), format!("{}-2", first.id));
        assert_eq!(store.upload(&second.id).unwrap(), b"2");
    }

    #[test]
    fn lists_the_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let old = store.add(b"", at(0)).unwrap();
        let new = store.add(b"", at(60)).unwrap();

        let ids: Vec<ReceiptId> = store.list().unwrap().into_iter().map(|r| r.id).collect();

        assert_eq!(ids, [new.id, old.id]);
    }

    #[test]
    fn saves_a_change_only_if_it_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let id = store.add(b"", at(0)).unwrap().id;

        let failed = store.update(&id, |state| {
            *state = State::Reading;
            Err::<(), _>(StoreError::Io {
                context: "testing",
                path: PathBuf::new(),
                source: io::Error::other("no"),
            })
        });
        assert!(failed.is_err());
        assert_eq!(store.get(&id).unwrap().unwrap().state, State::Queued);

        store.set(&id, State::Reading).unwrap();
        assert_eq!(store.get(&id).unwrap().unwrap().state, State::Reading);
    }

    #[test]
    fn gives_the_photo_cut_to_the_paper_once_there_is_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let id = store.add(b"upload", at(0)).unwrap().id;
        assert_eq!(store.photo(&id).unwrap().unwrap(), b"upload");

        store.set_photo(&id, b"cut").unwrap();

        assert_eq!(store.photo(&id).unwrap().unwrap(), b"cut");
    }

    #[test]
    fn knows_no_receipt_of_an_unknown_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let id = ReceiptId::parse("20270115T080000.000Z").unwrap();

        assert_eq!(store.get(&id).unwrap(), None);
        assert_eq!(store.photo(&id).unwrap(), None);
        assert!(store.set(&id, State::Reading).unwrap().is_none());
    }

    #[test]
    fn takes_only_file_names_as_ids() {
        for id in [
            "",
            ".",
            "..",
            "../etc",
            "a/b",
            "a b",
            ".hidden",
            &"1".repeat(65),
        ] {
            assert_eq!(ReceiptId::parse(id), None, "{id:?}");
        }
        assert!(ReceiptId::parse("20270115T080000.000Z-2").is_some());
    }
}
