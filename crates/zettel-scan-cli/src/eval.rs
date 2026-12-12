//! `eval`: how well the pipeline reads the fixtures, per engine.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::Context;
use jiff::civil::{Date, DateTime};
use rust_decimal::Decimal;
use serde::Deserialize;
use zettel_scan_core::{
    config::Config,
    extract,
    llm::LlmAnswer,
    normalize::{Keyword, NormalizedText},
    ocr::OcrResult,
    pipeline,
    qr::ReceiptQrParser,
    receipt::{ParsedReceipt, PaymentMethod, ReceiptInput, ReviewReason},
};

use crate::{read, read_ocr};

/// How far the items' sum may be off the total for the items to count as read.
const ITEM_SUM_TOLERANCE: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// A wrong value is shown cut to this many characters.
const MAX_SHOWN_CHARS: usize = 20;

/// A fixture's `expected` file, as described in `fixtures/README.md` (the golden test in
/// `zettel-scan-locales` reads the same format).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    input: FixtureInput,
    expected: Fields,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FixtureInput {
    config: Config,
    today: Date,
    qr_payloads: Vec<String>,
    captured_at: Option<DateTime>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fields {
    merchant: Option<String>,
    date: Option<DateTime>,
    total: Option<Decimal>,
    payment: PaymentMethod,
}

/// Whether the parse gets the receipt's QR payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Mode {
    /// With the QR payloads of the `expected` file.
    Qr,
    /// Without: what the OCR alone gives.
    OcrOnly,
}

impl Mode {
    const ALL: [Mode; 2] = [Mode::Qr, Mode::OcrOnly];

    fn name(self) -> &'static str {
        match self {
            Mode::Qr => "qr",
            Mode::OcrOnly => "ocr",
        }
    }
}

/// The checked fields, in the order of [`check`]'s outcomes.
const FIELDS: [&str; 6] = ["merchant", "date", "time", "total", "payment", "items"];

/// What a parse got of a field: right, or wrong with what it got: caught (the receipt goes to
/// review) or booked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Right,
    Caught(String),
    Booked(String),
}

impl Outcome {
    /// The outcome of a field of a receipt that `needs_review`.
    fn of(right: bool, needs_review: bool, got: impl FnOnce() -> String) -> Self {
        match (right, needs_review) {
            (true, _) => Outcome::Right,
            (false, true) => Outcome::Caught(got()),
            (false, false) => Outcome::Booked(got()),
        }
    }

    fn cell(&self) -> String {
        let (mark, got) = match self {
            Outcome::Right => return "ok".to_owned(),
            Outcome::Caught(got) => ("?", got),
            Outcome::Booked(got) => ("✗", got),
        };
        if got.chars().count() > MAX_SHOWN_CHARS {
            let cut: String = got.chars().take(MAX_SHOWN_CHARS - 1).collect();
            format!("{mark} {cut}…")
        } else {
            format!("{mark} {got}")
        }
    }
}

/// How many parses got a field right, wrong but caught, and wrong and booked.
#[derive(Debug, Clone, Copy, Default)]
struct Counts {
    right: usize,
    caught: usize,
    booked: usize,
}

impl Counts {
    fn add(&mut self, outcome: &Outcome) {
        match outcome {
            Outcome::Right => self.right += 1,
            Outcome::Caught(_) => self.caught += 1,
            Outcome::Booked(_) => self.booked += 1,
        }
    }
}

/// Parses every fixture under `dir` and `dir/private` with each engine's OCR result, and extracts
/// it from each recorded LLM answer (engine `paddle+MODEL`), with and without QR payloads; prints
/// a table of the fields got wrong (`?` caught by review, `✗` booked) and per engine how many
/// were right, caught and booked.
pub(crate) fn run(dir: &Path) -> anyhow::Result<()> {
    let mut table = vec![
        ["receipt", "engine", "mode"]
            .into_iter()
            .chain(FIELDS)
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    ];
    // (engine, mode) → the counts per field.
    let mut summary: BTreeMap<(String, Mode), [Counts; FIELDS.len()]> = BTreeMap::new();
    for root in [dir.to_owned(), dir.join("private")] {
        for (name, fixture) in fixtures(&root)? {
            let ocr = ocr_results(&root, &name)?;
            let answers = llm_answers(&root, &name)?;
            let paddle = ocr.iter().find(|(engine, _)| engine == "paddle");
            for mode in Mode::ALL {
                let mut parses = Vec::new();
                for (engine, ocr) in &ocr {
                    parses.push((engine.clone(), parse(&fixture.input, ocr, mode)?));
                }
                if let Some((_, ocr)) = paddle {
                    for (model, answer) in &answers {
                        let parsed = extract_with(&fixture.input, ocr, answer, mode)?;
                        parses.push((format!("paddle+{model}"), parsed));
                    }
                }
                for (engine, parsed) in parses {
                    let outcomes = check(&fixture.expected, &parsed);
                    let counts = summary.entry((engine.clone(), mode)).or_default();
                    for (count, outcome) in counts.iter_mut().zip(&outcomes) {
                        count.add(outcome);
                    }
                    table.push(
                        [name.clone(), engine.clone(), mode.name().to_owned()]
                            .into_iter()
                            .chain(outcomes.iter().map(Outcome::cell))
                            .collect(),
                    );
                }
            }
        }
    }
    print_table(&table);
    println!();
    let mut totals = vec![
        ["engine", "mode"]
            .into_iter()
            .chain(FIELDS)
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    ];
    for ((engine, mode), counts) in &summary {
        totals.push(
            [engine.clone(), mode.name().to_owned()]
                .into_iter()
                .chain(
                    counts
                        .iter()
                        .map(|count| format!("{}/{}/{}", count.right, count.caught, count.booked)),
                )
                .collect(),
        );
    }
    println!("right/caught/booked of each field:");
    print_table(&totals);
    Ok(())
}

/// The fixtures with an `expected` file under `root`, by name; none if `root` does not exist.
fn fixtures(root: &Path) -> anyhow::Result<Vec<(String, Fixture)>> {
    let mut fixtures = Vec::new();
    for path in files(&root.join("expected"))? {
        let Some(name) = file_name(&path).strip_suffix(".expected.json") else {
            continue;
        };
        let fixture = serde_json::from_str(&read(&path)?)
            .with_context(|| format!("parsing {}", path.display()))?;
        fixtures.push((name.to_owned(), fixture));
    }
    Ok(fixtures)
}

/// The OCR results of the fixture `name` under `root`, by engine.
fn ocr_results(root: &Path, name: &str) -> anyhow::Result<Vec<(String, OcrResult)>> {
    let prefix = format!("{name}.");
    let mut results = Vec::new();
    for path in files(&root.join("ocr"))? {
        let Some(engine) = file_name(&path)
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".json"))
        else {
            continue;
        };
        // `<name>.<engine>.json` only: `bipa` must not take `bipa-2.ocrs.json`.
        if engine.contains('.') {
            continue;
        }
        results.push((engine.to_owned(), read_ocr(&path)?));
    }
    Ok(results)
}

/// The recorded LLM answers of the fixture `name` under `root` (`llm/<name>.<model>.json`), by
/// model.
fn llm_answers(root: &Path, name: &str) -> anyhow::Result<Vec<(String, LlmAnswer)>> {
    let prefix = format!("{name}.");
    let mut answers = Vec::new();
    for path in files(&root.join("llm"))? {
        let Some(model) = file_name(&path)
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".json"))
        else {
            continue;
        };
        let answer = serde_json::from_str(&read(&path)?)
            .with_context(|| format!("parsing {}", path.display()))?;
        answers.push((model.to_owned(), answer));
    }
    Ok(answers)
}

/// The files in `dir`, sorted by name; none if `dir` does not exist.
fn files(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

fn parse(input: &FixtureInput, ocr: &OcrResult, mode: Mode) -> anyhow::Result<ParsedReceipt> {
    let locales = zettel_scan_locales::builtin_set(&input.config.locale_packs)
        .context("loading the locale packs")?;
    let receipt = ReceiptInput {
        ocr: ocr.clone(),
        qr_payloads: match mode {
            Mode::Qr => input.qr_payloads.clone(),
            Mode::OcrOnly => Vec::new(),
        },
        captured_at: input.captured_at,
    };
    Ok(pipeline::parse(
        &receipt,
        &input.config,
        &locales,
        input.today,
    ))
}

fn extract_with(
    input: &FixtureInput,
    ocr: &OcrResult,
    answer: &LlmAnswer,
    mode: Mode,
) -> anyhow::Result<ParsedReceipt> {
    let locales = zettel_scan_locales::builtin_set(&input.config.locale_packs)
        .context("loading the locale packs")?;
    let receipt = ReceiptInput {
        ocr: ocr.clone(),
        qr_payloads: match mode {
            Mode::Qr => input.qr_payloads.clone(),
            Mode::OcrOnly => Vec::new(),
        },
        captured_at: input.captured_at,
    };
    let parsers: Vec<&dyn ReceiptQrParser> = locales
        .iter()
        .filter_map(|locale| {
            locale
                .qr_parser()
                .map(|parser| parser as &dyn ReceiptQrParser)
        })
        .collect();
    Ok(extract::extract(
        &receipt,
        answer,
        &input.config,
        &parsers,
        locales.first().pack().currency(),
        input.today,
    ))
}

/// The outcome of each of [`FIELDS`] (caught if a blocking reason other than the category's
/// sends the receipt to review):
/// - merchant: the expected name's words are in the parsed one (`HOFER` in `HOFER KG`);
/// - date, time: the same day, the same hour and minute (printed times often lack seconds);
/// - total, payment: equal;
/// - items: there are items, and they add up to the expected total.
fn check(expected: &Fields, parsed: &ParsedReceipt) -> [Outcome; FIELDS.len()] {
    let merchant = parsed.merchant.value.as_deref();
    let merchant_right = match (&expected.merchant, merchant) {
        (Some(expected), Some(parsed)) => Keyword::new(expected)
            .is_some_and(|expected| NormalizedText::new(parsed).contains(&expected)),
        (expected, parsed) => expected.is_none() && parsed.is_none(),
    };
    let date = parsed.date.value;
    let hour_minute = |datetime: DateTime| (datetime.hour(), datetime.minute());
    let total = parsed.total.value;
    let payment = parsed.payment.value.unwrap_or(PaymentMethod::Unknown);
    let items = &parsed.line_items;
    let sum: Decimal = items.iter().filter_map(|item| item.amount).sum();
    // The fixtures have no merchant rules, so every receipt lacks a category; a user's rules
    // give it, so the category's reasons do not count.
    let review = parsed.review_reasons.iter().any(|reason| {
        reason.is_blocking()
            && !matches!(
                reason,
                ReviewReason::NoCategory | ReviewReason::CategorySuggested
            )
    });
    [
        Outcome::of(merchant_right, review, || shown(merchant)),
        Outcome::of(
            expected.date.map(|date| date.date()) == date.map(|date| date.date()),
            review,
            || shown(date.map(|date| date.date())),
        ),
        Outcome::of(
            expected.date.map(hour_minute) == date.map(hour_minute),
            review,
            || shown(date.map(|date| date.time().strftime("%H:%M"))),
        ),
        Outcome::of(expected.total == total, review, || shown(total)),
        Outcome::of(expected.payment == payment, review, || {
            serde_json::to_value(payment)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default()
        }),
        Outcome::of(
            !items.is_empty()
                && expected
                    .total
                    .is_some_and(|total| (sum - total).abs() <= ITEM_SUM_TOLERANCE),
            review,
            || format!("{} = {sum}", items.len()),
        ),
    ]
}

/// `value`, or `none`.
fn shown(value: Option<impl ToString>) -> String {
    value.map_or_else(|| "none".to_owned(), |value| value.to_string())
}

/// Prints `rows` in columns as wide as their widest cell.
fn print_table(rows: &[Vec<String>]) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|column| {
            rows.iter()
                .filter_map(|row| row.get(column))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    for row in rows {
        let line: Vec<String> = row
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        println!("{}", line.join("  ").trim_end());
    }
}

#[cfg(test)]
mod tests;
