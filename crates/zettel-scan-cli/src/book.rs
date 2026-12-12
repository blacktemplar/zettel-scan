//! Booking a scanned receipt, and exporting the JSON Lines backend's bookings.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use anyhow::{Context, bail};
use clap::Args;
use jiff::Timestamp;
use zettel_scan_core::{
    backends::{
        BookedReceipt, LedgerBackend, ReceiptEdits, ReceiptSource,
        jsonl::{self, JsonLinesBackend},
    },
    config::{BackendConfig, Config},
    flow::{BlobRef, Flow, IoOp, IoResult},
    receipt::{ParsedReceipt, ReviewReason},
};

#[derive(Args)]
pub(crate) struct BookArgs {
    /// Books the receipt to the configured backend (`[backend]`). One that needs review is booked
    /// only with --confirm.
    #[arg(long)]
    book: bool,
    /// Books the receipt even if it needs review: you checked what is printed.
    #[arg(long, requires = "book")]
    confirm: bool,
    /// Prints what would be written instead of writing it.
    #[arg(long, requires = "book")]
    dry_run: bool,
    /// The merchant to book, over the one read.
    #[arg(long, requires = "book")]
    merchant: Option<String>,
    /// The category to book, over the one suggested.
    #[arg(long, requires = "book")]
    category: Option<String>,
}

/// What is known of where a receipt came from, but its id.
pub(crate) struct Source {
    pub(crate) ocr_engine: String,
    pub(crate) llm_model: String,
    pub(crate) qr_code: bool,
}

/// The handle of the photo in the booking flows.
const PHOTO: &str = "photo";

/// Books `parsed` (with its photo, a JPEG, if given) as `args` say; nothing without `--book`.
///
/// # Errors
///
/// If no backend is configured, the receipt lacks a value, needs review without `--confirm`,
/// or the backend fails.
pub(crate) fn book(
    args: &BookArgs,
    config: &Config,
    parsed: &ParsedReceipt,
    source: Source,
    photo: Option<Vec<u8>>,
) -> anyhow::Result<()> {
    if !args.book {
        return Ok(());
    }
    let backend = backend(config)?;
    let edits = ReceiptEdits {
        merchant: args.merchant.clone(),
        category: args.category.clone(),
        ..ReceiptEdits::default()
    };
    let source = ReceiptSource {
        receipt_id: receipt_id(),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        ocr_engine: source.ocr_engine,
        llm_model: Some(source.llm_model),
        qr_code: source.qr_code,
    };
    let receipt = BookedReceipt::new(parsed, &edits, config, source)?;
    println!("== Booking ({})", backend.id());
    print!("{}", serde_json::to_string_pretty(&receipt)? + "\n");

    let mut files = Files {
        photo,
        dry_run: args.dry_run,
    };
    let duplicates = run(backend.find_duplicates(&receipt), &mut files)?;
    let mut reasons: Vec<ReviewReason> = parsed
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
    if !reasons.is_empty() && !args.confirm {
        bail!(
            "not booked: it needs review ({}); check it and book it with --confirm, with \
             --merchant or --category to correct those",
            serde_json::to_string(&reasons)?
        );
    }
    let photo = files.photo.is_some().then(|| BlobRef(PHOTO.to_owned()));
    let id = run(backend.book(&receipt, photo), &mut files)?;
    match args.dry_run {
        true => println!("would be booked as {id}"),
        false => println!("booked as {id}"),
    }
    Ok(())
}

/// Whether `edits` settle what `reason` asks the user to review.
fn resolved(reason: &ReviewReason, edits: &ReceiptEdits) -> bool {
    match reason {
        ReviewReason::NoCategory | ReviewReason::CategorySuggested => edits.category.is_some(),
        ReviewReason::MerchantGuess => edits.merchant.is_some(),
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
        None => bail!("no backend to book to: configure [backend]"),
    }
}

/// A new receipt's id: the time now (UTC), to the millisecond.
fn receipt_id() -> String {
    Timestamp::now().strftime("%Y%m%dT%H%M%S%.3fZ").to_string()
}

fn run<T: 'static>(flow: Flow<T>, files: &mut Files) -> anyhow::Result<T> {
    Ok(flow.run(|op| files.perform(op))?)
}

/// Performs the flows' operations on the file system (relative paths: to the working
/// directory).
struct Files {
    /// The photo's JPEG, the blob [`PHOTO`].
    photo: Option<Vec<u8>>,
    /// Print writes instead of doing them; reads are done.
    dry_run: bool,
}

impl Files {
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
            IoOp::WriteBlob { path, blob } => {
                let Some(photo) = self.photo.as_ref().filter(|_| blob.0 == PHOTO) else {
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
            receipt.merchant,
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
