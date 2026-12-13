//! Test data and fakes of the server's tests.

use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    sync::{Arc, Mutex},
};

use jiff::{Timestamp, civil::date};
use rust_decimal::Decimal;
use tempfile::TempDir;
use zettel_scan_core::{
    backends::{LedgerBackend, jsonl},
    config::{AccountRef, BackendConfig, Config},
    receipt::{Field, FieldSource, ParsedReceipt, PaymentMethod, ReviewReason},
};
use zettel_scan_io::flows::Io;

use crate::{
    notify::{Notification, Notifier},
    reader::{Reader, Reading},
    service::Service,
    store::{ReceiptId, State, Store},
};

pub(crate) fn at(seconds: i64) -> Timestamp {
    Timestamp::from_second(1_800_000_000 + seconds).unwrap()
}

pub(crate) fn amount(text: &str) -> Decimal {
    text.parse().unwrap()
}

/// Builds a [`ParsedReceipt`]: by default 12.34 EUR at SPAR on 2026-12-10 14:30, paid cash,
/// Groceries, nothing to review.
pub(crate) struct ParsedBuilder(ParsedReceipt);

impl ParsedBuilder {
    pub(crate) fn new() -> Self {
        let field = |value| Field {
            value: Some(value),
            source: FieldSource::Llm,
            confidence: 1.0,
        };
        ParsedBuilder(ParsedReceipt {
            merchant: field("SPAR".to_owned()),
            merchant_keys: Vec::new(),
            date: Field {
                value: Some(date(2026, 12, 10).at(14, 30, 0, 0)),
                source: FieldSource::Llm,
                confidence: 1.0,
            },
            total: Field {
                value: Some(amount("12.34")),
                source: FieldSource::Llm,
                confidence: 1.0,
            },
            currency: "EUR".to_owned(),
            payment: Field {
                value: Some(PaymentMethod::Cash),
                source: FieldSource::Llm,
                confidence: 1.0,
            },
            card_last4: None,
            line_items: Vec::new(),
            vat_breakdown: Vec::new(),
            category: field("Groceries".to_owned()),
            description: "SPAR: bread".to_owned(),
            ledger: None,
            review_reasons: Vec::new(),
        })
    }

    pub(crate) fn reason(mut self, reason: ReviewReason) -> Self {
        self.0.review_reasons.push(reason);
        self
    }

    pub(crate) fn payment(mut self, payment: PaymentMethod) -> Self {
        self.0.payment.value = Some(payment);
        self
    }

    pub(crate) fn no_total(mut self) -> Self {
        self.0.total.value = None;
        self
    }

    pub(crate) fn build(self) -> ParsedReceipt {
        self.0
    }
}

/// Reads what it is given, in order: a receipt or a failure.
#[derive(Default)]
struct FakeReader(Mutex<VecDeque<Result<ParsedReceipt, String>>>);

impl Reader for FakeReader {
    fn read(&self, _: &[u8], _: &dyn LedgerBackend, _: &Io) -> Result<Reading, String> {
        let next = self.0.lock().unwrap().pop_front();
        let parsed = next.unwrap_or_else(|| Err("nothing more to read".to_owned()))?;
        Ok(Reading {
            parsed,
            ocr_engine: "fake".to_owned(),
            llm_model: None,
            qr_code: false,
            photo: b"jpeg".to_vec(),
        })
    }
}

/// Keeps what it is told.
#[derive(Clone, Default)]
pub(crate) struct FakeNotifier(pub(crate) Arc<Mutex<Vec<Notification>>>);

impl Notifier for FakeNotifier {
    fn notify(&self, notification: &Notification) -> Result<(), String> {
        self.0.lock().unwrap().push(notification.clone());
        Ok(())
    }
}

/// Builds a [`Test`]: by default auto-booking, a cash account, a JSON Lines ledger with
/// photos, nothing to read.
pub(crate) struct Setup {
    auto_book: bool,
    url: Option<String>,
    reads: VecDeque<Result<ParsedReceipt, String>>,
}

impl Setup {
    pub(crate) fn new() -> Self {
        Setup {
            auto_book: true,
            url: None,
            reads: VecDeque::new(),
        }
    }

    pub(crate) fn auto_book(mut self, auto_book: bool) -> Self {
        self.auto_book = auto_book;
        self
    }

    pub(crate) fn url(mut self, url: &str) -> Self {
        self.url = Some(url.to_owned());
        self
    }

    /// The reader reads `parsed` next.
    pub(crate) fn reads(mut self, parsed: ParsedReceipt) -> Self {
        self.reads.push_back(Ok(parsed));
        self
    }

    /// The reader fails next.
    pub(crate) fn fails(mut self, error: &str) -> Self {
        self.reads.push_back(Err(error.to_owned()));
        self
    }

    pub(crate) fn build(self) -> Test {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        let config = Config {
            accounts: BTreeMap::from([(
                PaymentMethod::Cash,
                AccountRef {
                    id: "cash".to_owned(),
                    name: "Cash".to_owned(),
                },
            )]),
            backend: Some(BackendConfig::JsonLines {
                path: path("ledger.jsonl"),
                photo_dir: Some(path("photos")),
            }),
            auto_book: self.auto_book,
            ..Config::default()
        };
        let backend = zettel_scan_io::backend::backend(config.backend.as_ref().unwrap()).unwrap();
        let notified = FakeNotifier::default();
        let mut service = Service::new(
            Store::open(dir.path()).unwrap(),
            config,
            backend,
            Io::new().unwrap(),
            Box::new(FakeReader(Mutex::new(self.reads))),
        )
        .with_notifier(Box::new(notified.clone()));
        if let Some(url) = self.url {
            service = service.with_url(url);
        }
        Test {
            dir,
            service,
            notified,
        }
    }
}

pub(crate) struct Test {
    pub(crate) dir: TempDir,
    pub(crate) service: Service,
    pub(crate) notified: FakeNotifier,
}

impl Test {
    /// Uploads a photo and reads it: its id.
    pub(crate) fn scan(&self) -> ReceiptId {
        let id = self.service.upload(b"photo", at(0)).unwrap().id;
        self.service.work_queued();
        id
    }

    pub(crate) fn state(&self, id: &ReceiptId) -> State {
        self.service.get(id).unwrap().state
    }

    /// The ledger's bookings, with their edits applied.
    pub(crate) fn bookings(&self) -> Vec<jsonl::Booking> {
        match fs::read(self.dir.path().join("ledger.jsonl")) {
            Ok(contents) => jsonl::bookings(&contents).unwrap(),
            Err(_) => Vec::new(),
        }
    }

    pub(crate) fn titles(&self) -> Vec<String> {
        let notified = self.notified.0.lock().unwrap();
        notified.iter().map(|n| n.title.clone()).collect()
    }
}
