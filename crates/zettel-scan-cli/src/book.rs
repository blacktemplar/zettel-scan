//! Booking a scanned receipt, and exporting the JSON Lines backend's bookings.

use std::{
    env,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, bail};
use clap::{Args, ValueEnum};
use jiff::Timestamp;
use reqwest::blocking::Client;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use zettel_scan_core::{
    backends::{
        BookedReceipt, LedgerBackend, ReceiptEdits, ReceiptSource,
        firefly::FireflyBackend,
        jsonl::{self, JsonLinesBackend},
    },
    config::{BackendConfig, Config},
    flow::{BlobRef, Flow, IoOp, IoResult},
    http::{Body, HttpRequest, HttpResponse, Method},
    ledger::{self, History, MatchedBy, Merchant, MerchantName, Resolution},
    receipt::{ParsedReceipt, PaymentMethod, ReviewReason},
};

use crate::{http, llm::Llm};

#[derive(Args)]
pub(crate) struct ScanBooking {
    /// Books the receipt to the configured backend (`[backend]`). One that needs review is booked
    /// only with --confirm; one not booked is saved to book later (`book`).
    #[arg(long)]
    book: bool,
    #[command(flatten)]
    review: Review,
}

/// How to book a receipt: the user's review of it.
#[derive(Args)]
pub(crate) struct Review {
    /// Books the receipt even if it needs review: you checked it.
    #[arg(long)]
    confirm: bool,
    /// Prints what would be written instead of writing it.
    #[arg(long)]
    dry_run: bool,
    /// The merchant to book, over the one read: the ledger's of this name (ignoring case), else
    /// a new one.
    #[arg(long)]
    merchant: Option<String>,
    /// The category to book, over the one suggested.
    #[arg(long)]
    category: Option<String>,
    /// The payment method, over the one read (decides the account unless the card is known).
    #[arg(long, value_enum)]
    payment: Option<Payment>,
    /// The total to book, over the one read.
    #[arg(long)]
    total: Option<Decimal>,
    /// The directory of the receipts waiting to be booked; default:
    /// `$XDG_DATA_HOME/zettel-scan/pending`, else `~/.local/share/zettel-scan/pending`.
    #[arg(long)]
    pending: Option<PathBuf>,
}

impl Review {
    fn edits(&self) -> ReceiptEdits {
        ReceiptEdits {
            merchant: self.merchant.clone().map(Merchant::New),
            category: self.category.clone(),
            payment: self.payment.map(PaymentMethod::from),
            total: self.total,
            ..ReceiptEdits::default()
        }
    }

    fn pending_dir(&self) -> anyhow::Result<PathBuf> {
        if let Some(dir) = &self.pending {
            return Ok(dir.clone());
        }
        let data = match env::var_os("XDG_DATA_HOME").filter(|dir| !dir.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => match env::var_os("HOME") {
                Some(home) => PathBuf::from(home).join(".local/share"),
                None => bail!("neither XDG_DATA_HOME nor HOME is set; pass --pending"),
            },
        };
        Ok(data.join("zettel-scan/pending"))
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Payment {
    Cash,
    DebitCard,
    CreditCard,
}

impl From<Payment> for PaymentMethod {
    fn from(payment: Payment) -> Self {
        match payment {
            Payment::Cash => PaymentMethod::Cash,
            Payment::DebitCard => PaymentMethod::DebitCard,
            Payment::CreditCard => PaymentMethod::CreditCard,
        }
    }
}

impl ScanBooking {
    /// Checks that no option of booking is given without `--book`.
    pub(crate) fn check(&self) -> anyhow::Result<()> {
        let review = &self.review;
        let options = review.confirm
            || review.dry_run
            || review.edits() != ReceiptEdits::default()
            || review.pending.is_some();
        if options && !self.book {
            bail!("--confirm, --dry-run, the corrections and --pending need --book");
        }
        Ok(())
    }
}

/// What is known of where a receipt came from, but its id.
pub(crate) struct Source {
    pub(crate) ocr_engine: String,
    pub(crate) llm_model: String,
    pub(crate) qr_code: bool,
}

/// A receipt waiting to be booked: `<id>.json` in the pending directory, its photo `<id>.jpg`.
#[derive(Serialize, Deserialize)]
struct Pending {
    source: ReceiptSource,
    parsed: ParsedReceipt,
}

/// The handle of the photo in the booking flows.
const PHOTO: &str = "photo";

/// Books the scanned receipt `parsed` (with its photo, a JPEG) as `args` say; nothing without
/// `--book`. It is saved to the pending directory first, and removed from it once booked.
///
/// # Errors
///
/// If the receipt cannot be saved, no backend is configured, the receipt lacks a value, or the
/// backend fails.
pub(crate) fn scan(
    args: &ScanBooking,
    config: &Config,
    parsed: ParsedReceipt,
    source: Source,
    photo: Vec<u8>,
) -> anyhow::Result<()> {
    if !args.book {
        return Ok(());
    }
    let pending = Pending {
        source: ReceiptSource {
            receipt_id: receipt_id(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            ocr_engine: source.ocr_engine,
            llm_model: Some(source.llm_model),
            qr_code: source.qr_code,
        },
        parsed,
    };
    let dir = args.review.pending_dir()?;
    let (json, jpeg) = paths(&dir, &pending.source.receipt_id);
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    fs::write(&json, serde_json::to_string_pretty(&pending)? + "\n")
        .with_context(|| format!("writing {}", json.display()))?;
    fs::write(&jpeg, &photo).with_context(|| format!("writing {}", jpeg.display()))?;
    settle(&args.review, config, &pending, Some(photo), &dir)
}

/// Books the pending receipt `id` as `review` says, or lists the pending receipts without one.
///
/// # Errors
///
/// If the receipt cannot be read, no backend is configured, the receipt lacks a value, or the
/// backend fails.
pub(crate) fn pending(id: Option<&str>, review: &Review, config: &Config) -> anyhow::Result<()> {
    let dir = review.pending_dir()?;
    let Some(id) = id else {
        return list(&dir);
    };
    let (json, jpeg) = paths(&dir, id);
    let text = fs::read_to_string(&json).with_context(|| {
        format!(
            "reading {} (`book` lists the pending receipts)",
            json.display()
        )
    })?;
    let pending: Pending =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", json.display()))?;
    let photo = match fs::read(&jpeg) {
        Ok(photo) => Some(photo),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("reading {}", jpeg.display())),
    };
    print!("{}", serde_json::to_string_pretty(&pending.parsed)? + "\n");
    settle(review, config, &pending, photo, &dir)
}

/// The receipt file and photo of the pending receipt `id` in `dir`.
fn paths(dir: &Path, id: &str) -> (PathBuf, PathBuf) {
    (
        dir.join(format!("{id}.json")),
        dir.join(format!("{id}.jpg")),
    )
}

/// Prints the pending receipts in `dir`, oldest first, with why they wait.
fn list(dir: &Path) -> anyhow::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            println!("no pending receipts in {}", dir.display());
            return Ok(());
        }
        Err(error) => return Err(error).with_context(|| format!("reading {}", dir.display())),
    };
    let mut paths: Vec<PathBuf> = entries
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()
        .with_context(|| format!("reading {}", dir.display()))?;
    paths.retain(|path| {
        path.extension()
            .is_some_and(|extension| extension == "json")
    });
    paths.sort();
    if paths.is_empty() {
        println!("no pending receipts in {}", dir.display());
    }
    for path in paths {
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let pending: Pending =
            serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        let parsed = &pending.parsed;
        let show = |value: Option<String>| value.unwrap_or_else(|| "?".to_owned());
        let reasons: Vec<String> = parsed
            .review_reasons
            .iter()
            .filter(|reason| reason.is_blocking())
            .map(|reason| serde_json::to_string(reason).unwrap_or_default())
            .collect();
        println!(
            "{}  {}  {}  {}  {}",
            pending.source.receipt_id,
            show(parsed.date.value.map(|date| date.to_string())),
            show(
                parsed
                    .total
                    .value
                    .map(|total| format!("{total} {}", parsed.currency))
            ),
            show(parsed.merchant.value.clone()),
            reasons.join(" "),
        );
    }
    Ok(())
}

/// Books `pending` as `review` says, and removes it from `dir` once booked; else says how to
/// book it later.
fn settle(
    review: &Review,
    config: &Config,
    pending: &Pending,
    photo: Option<Vec<u8>>,
    dir: &Path,
) -> anyhow::Result<()> {
    let id = &pending.source.receipt_id;
    let later = || {
        println!(
            "saved as {id}: book it with `zettel-scan-cli book {id} --confirm` (with --config, \
             and --merchant, --category, --payment or --total to correct)"
        );
    };
    match attempt(review, config, pending, photo)? {
        Outcome::Booked => {
            let (json, jpeg) = paths(dir, id);
            for path in [json, jpeg] {
                match fs::remove_file(&path) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => {
                        return Err(error).with_context(|| format!("removing {}", path.display()));
                    }
                    _ => {}
                }
            }
        }
        Outcome::NotBooked => later(),
    }
    Ok(())
}

/// Whether [`attempt`] booked the receipt.
enum Outcome {
    Booked,
    /// It needs review, or the run was dry.
    NotBooked,
}

/// Books `pending` (with its photo, a JPEG, if given) as `review` says.
///
/// # Errors
///
/// If no backend is configured, the receipt lacks a value, or the backend fails.
fn attempt(
    review: &Review,
    config: &Config,
    pending: &Pending,
    photo: Option<Vec<u8>>,
) -> anyhow::Result<Outcome> {
    let backend = backend(config)?;
    let mut io = Io::new(photo, review.dry_run)?;
    let mut edits = review.edits();
    if let Some(Merchant::New(name)) = &edits.merchant
        && backend.capabilities().merchant_history
    {
        let merchants = run(backend.list_merchants(), &mut io)?.unwrap_or_default();
        if let Some(existing) = merchants
            .into_iter()
            .find(|merchant| merchant.merchant.name.to_lowercase() == name.to_lowercase())
        {
            edits.merchant = Some(Merchant::Existing(existing.merchant));
        }
    }
    let receipt = BookedReceipt::new(&pending.parsed, &edits, config, pending.source.clone())?;
    println!("== Booking ({})", backend.id());
    print!("{}", serde_json::to_string_pretty(&receipt)? + "\n");

    // Reads only, so run in a dry run too.
    let duplicates = run(backend.find_duplicates(&receipt), &mut io)?.unwrap_or_default();
    let mut reasons: Vec<ReviewReason> = pending
        .parsed
        .review_reasons
        .iter()
        .filter(|reason| reason.is_blocking() && !resolved(reason, &edits))
        .cloned()
        .collect();
    if !duplicates.is_empty() {
        reasons.push(ReviewReason::PossibleDuplicate {
            bookings: duplicates,
        });
    }
    if !reasons.is_empty() && !review.confirm {
        println!(
            "not booked: it needs review ({})",
            serde_json::to_string(&reasons)?
        );
        return Ok(Outcome::NotBooked);
    }
    let photo = io.photo.is_some().then(|| BlobRef(PHOTO.to_owned()));
    match (run(backend.book(&receipt, photo), &mut io)?, review.dry_run) {
        (Some(id), false) => {
            println!("booked as {id}");
            return Ok(Outcome::Booked);
        }
        (Some(id), true) => println!("would be booked as {id}"),
        (None, _) => println!("dry run: stopped there, as the next steps need its response"),
    }
    Ok(Outcome::NotBooked)
}

/// Looks up `parsed`'s merchant and its history in the configured backend, if `args` book and
/// it has [`merchant_history`](zettel_scan_core::backends::Capabilities::merchant_history), asks
/// `llm` to choose merchant and category if that can change them, and settles them
/// ([`ledger::settle`]). `rows` are the receipt's OCR rows, `categories` the backend's. If the
/// LLM fails, the receipt is settled without its choice (and goes to review if that is
/// uncertain).
///
/// # Errors
///
/// If no backend is configured or it fails.
pub(crate) fn look_up(
    args: &ScanBooking,
    config: &Config,
    parsed: &mut ParsedReceipt,
    rows: &[&str],
    llm: &Llm,
    categories: &[String],
) -> anyhow::Result<()> {
    if !args.book {
        return Ok(());
    }
    let Some(mut reader) = LedgerReader::new(config)? else {
        return Ok(());
    };
    let (resolution, histories) = reader.resolve(parsed)?;
    print_ledger(&resolution, &histories);
    let choice = match ledger::question(parsed, &resolution, &histories) {
        Some(asked) => {
            let input = ledger::choice_input(parsed, rows, asked, categories);
            match llm.choose(&input) {
                Ok(answer) => {
                    println!("== LLM choice ({}, {})", llm.config.model, answer.cost());
                    print!("{}", serde_json::to_string_pretty(&answer.answer)? + "\n");
                    Some(ledger::choice(&answer.answer, asked))
                }
                Err(error) => {
                    println!("== LLM choice failed, settled without it: {error:#}");
                    None
                }
            }
        }
        None => {
            println!("== LLM choice: not needed");
            None
        }
    };
    ledger::settle(parsed, resolution, histories, choice);
    println!("== Settled");
    print!(
        "{}",
        serde_json::to_string_pretty(&(&parsed.ledger, &parsed.category, &parsed.review_reasons))?
            + "\n"
    );
    Ok(())
}

/// Reads a ledger's merchants and their histories, writing nothing.
pub(crate) struct LedgerReader {
    backend: Box<dyn LedgerBackend>,
    io: Io,
}

impl LedgerReader {
    /// A reader of `config`'s backend; `None` if it keeps no merchant history.
    ///
    /// # Errors
    ///
    /// If no backend is configured or its client cannot be built.
    pub(crate) fn new(config: &Config) -> anyhow::Result<Option<Self>> {
        LedgerReader::of(backend(config)?)
    }

    /// A reader of `backend`; `None` if it keeps no merchant history.
    ///
    /// # Errors
    ///
    /// If the HTTP client cannot be built.
    pub(crate) fn of(backend: Box<dyn LedgerBackend>) -> anyhow::Result<Option<Self>> {
        if !backend.capabilities().merchant_history {
            return Ok(None);
        }
        Ok(Some(LedgerReader {
            backend,
            io: Io::new(None, false)?,
        }))
    }

    /// The merchant `parsed` is (by its keys and name) and the histories of it or of the
    /// candidates.
    ///
    /// # Errors
    ///
    /// If the backend fails.
    pub(crate) fn resolve(
        &mut self,
        parsed: &ParsedReceipt,
    ) -> anyhow::Result<(Resolution, Vec<History>)> {
        let name = parsed.merchant.value.as_deref().and_then(MerchantName::new);
        let resolution = run(
            ledger::look_up(&*self.backend, parsed.merchant_keys.clone(), name),
            &mut self.io,
        )?
        .context("looking up the merchant")?;
        let histories = run(ledger::histories(&*self.backend, &resolution), &mut self.io)?
            .context("reading the merchant's history")?;
        Ok((resolution, histories))
    }

    /// The ledger's categories.
    ///
    /// # Errors
    ///
    /// If the backend fails.
    pub(crate) fn categories(&mut self) -> anyhow::Result<Vec<String>> {
        Ok(run(self.backend.list_categories(), &mut self.io)?.unwrap_or_default())
    }
}

/// Prints how the merchant was resolved and the histories read.
fn print_ledger(resolution: &Resolution, histories: &[History]) {
    match resolution {
        Resolution::Certain { merchant, by } => {
            let by = match by {
                MatchedBy::Key(key) => format!("by the key {key}"),
                MatchedBy::Name => "by its name".to_owned(),
                MatchedBy::Llm | MatchedBy::New => format!("{by:?}"),
            };
            println!("== Ledger: {} ({by})", merchant.name);
        }
        Resolution::Uncertain { candidates } if candidates.is_empty() => {
            println!("== Ledger: no merchant like it");
        }
        Resolution::Uncertain { .. } => println!("== Ledger: candidates"),
    }
    for history in histories {
        println!(
            "{}  {}  {}",
            history.merchant.id,
            history.merchant.name,
            history.shares.summary()
        );
    }
}

/// The categories of the configured backend for the LLM to choose from, if `args` book.
///
/// # Errors
///
/// If no backend is configured or it fails.
pub(crate) fn categories(args: &ScanBooking, config: &Config) -> anyhow::Result<Vec<String>> {
    if !args.book {
        return Ok(Vec::new());
    }
    let categories = run(
        backend(config)?.list_categories(),
        &mut Io::new(None, false)?,
    )?;
    Ok(categories.unwrap_or_default())
}

/// Prints the accounts and categories of the configured backend.
///
/// # Errors
///
/// If no backend is configured or it fails.
pub(crate) fn show(config: &Config) -> anyhow::Result<()> {
    let backend = backend(config)?;
    let mut io = Io::new(None, false)?;
    println!("== Accounts ({})", backend.id());
    for account in run(backend.list_accounts(), &mut io)?.unwrap_or_default() {
        println!("{}  {}", account.id, account.name);
    }
    println!("== Categories");
    for category in run(backend.list_categories(), &mut io)?.unwrap_or_default() {
        println!("{category}");
    }
    Ok(())
}

/// Whether `edits` settle what `reason` asks the user to review.
fn resolved(reason: &ReviewReason, edits: &ReceiptEdits) -> bool {
    match reason {
        ReviewReason::NoCategory | ReviewReason::CategorySuggested => edits.category.is_some(),
        ReviewReason::MerchantGuess
        | ReviewReason::MerchantSuggested
        | ReviewReason::NewMerchant => edits.merchant.is_some(),
        ReviewReason::UnknownPayment | ReviewReason::AmbiguousPayment => edits.payment.is_some(),
        ReviewReason::MissingTotal
        | ReviewReason::TotalNotPrinted
        | ReviewReason::PaymentMismatch { .. }
        | ReviewReason::TotalFromPayment
        | ReviewReason::TotalMismatch { .. } => edits.total.is_some(),
        _ => false,
    }
}

/// The configured backend.
fn backend(config: &Config) -> anyhow::Result<Box<dyn LedgerBackend>> {
    match &config.backend {
        Some(BackendConfig::JsonLines { path, photo_dir }) => Ok(Box::new(JsonLinesBackend::new(
            path.clone(),
            photo_dir.clone(),
        ))),
        Some(BackendConfig::Firefly { base_url }) => {
            let token = env::var(FIREFLY_TOKEN).with_context(|| {
                format!("Firefly's personal access token is read from ${FIREFLY_TOKEN}")
            })?;
            Ok(Box::new(FireflyBackend::new(base_url.clone(), token)))
        }
        None => bail!("no backend to book to: configure [backend]"),
    }
}

/// The environment variable holding Firefly's personal access token.
const FIREFLY_TOKEN: &str = "ZETTEL_SCAN_FIREFLY_TOKEN";

/// How long a backend's server may take to answer.
const HTTP_TIMEOUT: Duration = Duration::from_secs(60);

/// A new receipt's id: the time now (UTC), to the millisecond.
fn receipt_id() -> String {
    Timestamp::now().strftime("%Y%m%dT%H%M%S%.3fZ").to_string()
}

/// Runs `flow` with `io`: its output, `None` if a dry run stopped it at a request that writes
/// (whose response the flow needs to go on).
fn run<T: 'static>(flow: Flow<T>, io: &mut Io) -> anyhow::Result<Option<T>> {
    let mut flow = flow;
    loop {
        match flow {
            Flow::Io(IoOp::Http(request), _) if io.dry_run && request.method != Method::Get => {
                print_request(&request);
                return Ok(None);
            }
            Flow::Io(op, next) => flow = next.resume(io.perform(op)),
            Flow::Done(output) => return Ok(Some(output)),
            Flow::Failed(error) => return Err(error.into()),
        }
    }
}

/// Prints the request that would be sent, without its headers (they hold the token).
fn print_request(request: &HttpRequest) {
    println!("would send: {:?} {}", request.method, request.url);
    match &request.body {
        Body::None => {}
        Body::Json(json) => {
            println!("{}", serde_json::to_string_pretty(json).unwrap_or_default());
        }
        Body::Blob { content_type, blob } => println!("({content_type}: {})", blob.0),
    }
}

/// Performs the flows' operations: files (relative paths: to the working directory) and HTTP.
struct Io {
    /// The photo's JPEG, the blob [`PHOTO`].
    photo: Option<Vec<u8>>,
    /// Print file writes instead of doing them; reads are done. [`run`] stops at requests that
    /// write.
    dry_run: bool,
    client: Client,
}

impl Io {
    fn new(photo: Option<Vec<u8>>, dry_run: bool) -> anyhow::Result<Self> {
        Ok(Io {
            photo,
            dry_run,
            client: Client::builder().timeout(HTTP_TIMEOUT).build()?,
        })
    }

    /// The bytes of `blob`.
    fn blob(&self, blob: &BlobRef) -> Option<Vec<u8>> {
        self.photo.clone().filter(|_| blob.0 == PHOTO)
    }

    fn perform(&mut self, op: IoOp) -> IoResult {
        match self.try_perform(op) {
            Ok(result) => result,
            Err(error) => IoResult::Failed(format!("{error:#}")),
        }
    }

    fn try_perform(&mut self, op: IoOp) -> anyhow::Result<IoResult> {
        match op {
            IoOp::ReadFile { path } => match fs::read(&path) {
                Ok(contents) => Ok(IoResult::FileContents(contents)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(IoResult::FileMissing),
                Err(error) => Err(error).with_context(|| format!("reading {path}")),
            },
            IoOp::AppendFile { path, data } => {
                if self.dry_run {
                    print!("would append to {path}: {}", String::from_utf8_lossy(&data));
                } else {
                    OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&path)
                        .and_then(|mut file| file.write_all(&data))
                        .with_context(|| format!("appending to {path}"))?;
                }
                Ok(IoResult::FileWritten)
            }
            IoOp::Http(request) => {
                let response = http::build(&self.client, &request, |blob| self.blob(blob))?
                    .send()
                    .with_context(|| format!("sending a request to {}", request.url))?;
                let status = response.status().as_u16();
                let body = response
                    .bytes()
                    .with_context(|| format!("reading the response of {}", request.url))?;
                Ok(IoResult::Http(HttpResponse {
                    status,
                    body: body.to_vec(),
                }))
            }
            IoOp::WriteBlob { path, blob } => {
                let Some(photo) = self.blob(&blob) else {
                    bail!("no blob {:?}", blob.0);
                };
                if self.dry_run {
                    println!("would write the photo to {path}");
                } else {
                    if let Some(dir) = Path::new(&path).parent() {
                        fs::create_dir_all(dir)
                            .with_context(|| format!("creating {}", dir.display()))?;
                    }
                    fs::write(&path, photo).with_context(|| format!("writing {path}"))?;
                }
                Ok(IoResult::FileWritten)
            }
        }
    }
}

/// Prints the bookings of the JSON Lines file at `path` as CSV, one row per booking with the
/// patches applied.
pub(crate) fn export(path: &Path) -> anyhow::Result<()> {
    let contents = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let bookings = jsonl::bookings(&contents).with_context(|| format!("in {}", path.display()))?;
    let mut out = io::stdout().lock();
    let header = [
        "id",
        "date",
        "amount",
        "currency",
        "account",
        "merchant",
        "category",
        "description",
        "tags",
        "photo",
    ];
    writeln!(out, "{}", csv_row(header.map(str::to_owned)))?;
    for booking in bookings {
        let receipt = booking.receipt;
        let row = [
            booking.id.0,
            receipt.date.to_string(),
            receipt.amount.to_string(),
            receipt.currency,
            receipt.account.name,
            receipt.merchant.name().to_owned(),
            receipt.category.unwrap_or_default(),
            receipt.description,
            receipt.tags.join(" "),
            booking.photo.unwrap_or_default(),
        ];
        writeln!(out, "{}", csv_row(row))?;
    }
    Ok(())
}

/// `fields` as a CSV row (RFC 4180): quoted where they hold a comma, quote or line break.
fn csv_row(fields: impl IntoIterator<Item = String>) -> String {
    fields
        .into_iter()
        .map(|field| {
            if field.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", field.replace('"', "\"\""))
            } else {
                field
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_csv_fields_only_where_needed() {
        let row = csv_row(["a".to_owned(), "b,c".to_owned(), "say \"hi\"".to_owned()]);

        assert_eq!(row, r#"a,"b,c","say ""hi""""#);
    }

    #[test]
    fn an_edited_category_settles_the_categorys_review() {
        let edits = ReceiptEdits {
            category: Some("Drugstore".to_owned()),
            ..ReceiptEdits::default()
        };

        assert!(resolved(&ReviewReason::NoCategory, &edits));
        assert!(resolved(&ReviewReason::CategorySuggested, &edits));
        assert!(!resolved(&ReviewReason::DateNotPrinted, &edits));
        assert!(!resolved(
            &ReviewReason::NoCategory,
            &ReceiptEdits::default()
        ));
    }

    #[test]
    fn receipt_ids_are_file_names() {
        let id = receipt_id();

        assert!(
            id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'),
            "{id}"
        );
    }
}

/// The Firefly backend against the dev container's dummy Firefly III, seeded by
/// `scripts/seed-firefly-dev.py` (see `.devcontainer/README.md`); ignored by default, since the
/// hooks and CI have none: `cargo test -p zettel-scan-cli -- --ignored`. It books a receipt
/// there, once.
#[cfg(test)]
mod firefly_dev_tests {
    use zettel_scan_core::{
        backends::{LedgerBackend, firefly::FireflyBackend},
        ledger::{LedgerMerchant, Merchant, MerchantRef},
    };

    use super::{BookedReceipt, Io, run};

    fn backend() -> FireflyBackend {
        let url = std::env::var("FIREFLY_DEV_URL").expect("FIREFLY_DEV_URL is set");
        let token_file =
            std::env::var("FIREFLY_DEV_TOKEN_FILE").expect("FIREFLY_DEV_TOKEN_FILE is set");
        let token = std::fs::read_to_string(token_file).unwrap();
        FireflyBackend::new(url, token.trim().to_owned())
    }

    fn merchant(merchants: &[LedgerMerchant], name: &str) -> MerchantRef {
        merchants
            .iter()
            .find(|merchant| merchant.merchant.name == name)
            .unwrap_or_else(|| panic!("{name} is a merchant of the seed"))
            .merchant
            .clone()
    }

    #[test]
    #[ignore = "needs the dev container's dummy Firefly III"]
    fn reads_the_seeded_merchants_history() {
        let backend = backend();
        let mut io = Io::new(None, false).unwrap();

        let merchants = run(backend.list_merchants(), &mut io).unwrap().unwrap();
        let billa = merchant(&merchants, "Billa");
        let bookings = run(backend.bookings_of(&billa, 100), &mut io)
            .unwrap()
            .unwrap();

        // the seed: 16 Groceries, 2 Household, 1 Drugstore, 1 without
        assert_eq!(bookings.len(), 20);
        assert!(bookings.iter().all(|booking| booking.merchant == billa));
        let groceries = bookings
            .iter()
            .filter(|booking| booking.category.as_deref() == Some("Groceries"))
            .count();
        assert_eq!(groceries, 16);
        assert_eq!(
            bookings
                .iter()
                .filter(|booking| booking.category.is_none())
                .count(),
            1
        );
        let limited = run(backend.bookings_of(&billa, 5), &mut io)
            .unwrap()
            .unwrap();
        assert_eq!(limited.len(), 5);
    }

    #[test]
    #[ignore = "needs the dev container's dummy Firefly III"]
    fn finds_a_booking_by_its_whole_key() {
        let backend = backend();
        let mut io = Io::new(None, false).unwrap();
        let merchants = run(backend.list_merchants(), &mut io).unwrap().unwrap();
        let spar = merchant(&merchants, "Spar");
        let receipt: BookedReceipt = serde_json::from_value(serde_json::json!({
            "date": "2026-08-01T12:00:00",
            "amount": "1.00",
            "currency": "EUR",
            "account": { "id": "2", "name": "Bargeld" },
            "merchant": { "id": spar.id, "name": spar.name },
            "merchant_keys": ["register: zettel-scan-test-till"],
            "category": "Groceries",
            "description": "key test",
            "line_items": [],
            "tags": [],
            "source": { "receipt_id": "firefly-dev-test", "app_version": "0.0.0",
                        "ocr_engine": "test", "llm_model": null, "qr_code": false },
        }))
        .unwrap();
        assert_eq!(receipt.merchant, Merchant::Existing(spar.clone()));

        let whole = "register: zettel-scan-test-till".parse().unwrap();
        let part = "register: zettel-scan-test".parse().unwrap();
        // booked once per instance: Firefly refuses the same booking again
        let booked = run(backend.bookings_with_key(&whole), &mut io)
            .unwrap()
            .unwrap();
        if booked.is_empty() {
            run(backend.book(&receipt, None), &mut io).unwrap();
        }
        let found = run(backend.bookings_with_key(&whole), &mut io)
            .unwrap()
            .unwrap();

        assert!(!found.is_empty());
        assert!(found.iter().all(|booking| booking.merchant == spar));
        assert_eq!(
            run(backend.bookings_with_key(&part), &mut io)
                .unwrap()
                .unwrap(),
            []
        );
    }
}
