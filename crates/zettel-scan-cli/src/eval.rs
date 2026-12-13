//! `eval`: how well the recorded LLM answers, checked by `extract`, read the fixtures, per model;
//! with a fake ledger, also which of its merchants and categories they get.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::Context;
use jiff::civil::{Date, DateTime};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use zettel_scan_core::{
    backends::jsonl::JsonLinesBackend,
    config::Config,
    extract,
    ledger::{self, MatchedBy, Merchant},
    llm::{ChoiceAnswer, ChoiceInput, LlmAnswer},
    ocr::OcrResult,
    qr,
    receipt::{ParsedReceipt, PaymentMethod, ReceiptInput, ReviewReason},
};
use zettel_scan_io::{backend::Backend, flows::Io, llm::Llm};

use crate::{read, read_ocr, rows};

/// How far the items' sum may be off the total for the items to count as read.
const ITEM_SUM_TOLERANCE: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// A wrong value is shown cut to this many characters.
const MAX_SHOWN_CHARS: usize = 20;

/// A fixture's `expected` file, as described in `fixtures/README.md`.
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
    /// What the fake ledger next to the fixture should give; `None`: not checked.
    #[serde(default)]
    ledger: Option<LedgerFields>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerFields {
    /// The ledger's merchant, by its name; `None`: a new one.
    merchant: Option<String>,
    category: Option<String>,
}

/// A recorded answer to the second request (`llm-choice/<name>.<model>.<mode>.json`): reused
/// while the question is the same and no other model is given.
#[derive(Serialize, Deserialize)]
struct RecordedChoice {
    model: String,
    input: ChoiceInput,
    answer: ChoiceAnswer,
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

/// The checked fields, in the order of [`check`]'s outcomes; `ledger` is the ledger's merchant.
const FIELDS: [&str; 8] = [
    "merchant", "date", "time", "total", "payment", "ledger", "category", "items",
];

/// How often the expected merchant was among the candidates of a parse whose merchant was
/// uncertain.
#[derive(Debug, Clone, Copy, Default)]
struct Candidates {
    parses: usize,
    found: usize,
    candidates: usize,
}

impl Candidates {
    /// Those of `parsed`, if its merchant was uncertain and `expected` names one of the ledger.
    fn of(expected: &Fields, parsed: &ParsedReceipt) -> Option<Candidates> {
        let name = expected.ledger.as_ref()?.merchant.as_ref()?;
        let settled = parsed.ledger.as_ref()?;
        if !matches!(settled.by, MatchedBy::Llm | MatchedBy::New) {
            return None;
        }
        Some(Candidates {
            parses: 1,
            found: usize::from(settled.candidates.iter().any(|other| other.name == *name)),
            candidates: settled.candidates.len(),
        })
    }

    fn add(&mut self, other: Candidates) {
        self.parses += other.parses;
        self.found += other.found;
        self.candidates += other.candidates;
    }

    fn cell(&self) -> String {
        // counts of a few hundred parses at most: exact in f64
        #[allow(clippy::cast_precision_loss)]
        let average = self.candidates as f64 / self.parses.max(1) as f64;
        format!("{} of {} ({average:.1})", self.found, self.parses)
    }
}

/// What a parse got of a field: right, or wrong with what it got: caught (the receipt goes to
/// review) or booked; or not checked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Right,
    Caught(String),
    Booked(String),
    Unchecked,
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
            Outcome::Unchecked => return "-".to_owned(),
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
            Outcome::Unchecked => {}
        }
    }
}

/// Extracts every fixture under `dir` and `dir/private` from its PaddleOCR result and each
/// recorded LLM answer (engine `paddle+MODEL`), with and without QR payloads; prints a table of
/// the fields got wrong (`?` caught by review, `✗` booked) with the reasons for review, and per
/// engine how many were right, caught and booked, and how many receipts with every field right
/// went to review all the same (false alarms).
///
/// Where a fake ledger `ledger.jsonl` is next to the fixtures, each parse is settled with it as
/// `scan --book` does, the second request's answer read from `llm-choice/`; one missing or
/// outdated is asked of `llm` (and recorded) if given, else the parse is settled without it
/// (`choice unasked` in the review column).
pub(crate) fn run(dir: &Path, llm: Option<&Llm>) -> anyhow::Result<()> {
    let mut table = vec![
        ["receipt", "engine", "mode"]
            .into_iter()
            .chain(FIELDS)
            .chain(["review"])
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    ];
    // (engine, mode) → the counts per field.
    let mut summary: BTreeMap<(String, Mode), [Counts; FIELDS.len()]> = BTreeMap::new();
    // (engine, mode) → the receipts with every field right, and those of them sent to review.
    let mut alarms: BTreeMap<(String, Mode), (usize, usize)> = BTreeMap::new();
    // (engine, mode) → the second requests answered, and those that changed the category; for
    // the parses settled with a ledger.
    let mut seconds: BTreeMap<(String, Mode), (usize, usize)> = BTreeMap::new();
    // (engine, mode) → of the parses whose merchant was uncertain and is expected in the ledger:
    // how many, how many had it among the candidates, and all their candidates.
    let mut gathered: BTreeMap<(String, Mode), Candidates> = BTreeMap::new();
    for root in [dir.to_owned(), dir.join("private")] {
        let ledger_path = root.join("ledger.jsonl");
        let reader = if ledger_path.exists() {
            let path = ledger_path.to_string_lossy().into_owned();
            let backend: Backend = Box::new(JsonLinesBackend::new(path, None));
            Some(Ledger {
                backend,
                io: Io::new()?,
            })
        } else {
            None
        };
        let categories = match &reader {
            Some(ledger) => ledger.io.run(ledger.backend.list_categories())?,
            None => Vec::new(),
        };
        for (name, fixture) in fixtures(&root)? {
            let ocr_path = root.join("ocr").join(format!("{name}.paddle.json"));
            if !ocr_path.exists() {
                continue;
            }
            let ocr = read_ocr(&ocr_path)?;
            let rows = rows::rebuild(&ocr);
            let rows: Vec<&str> = rows.iter().map(rows::Row::text).collect();
            let answers = llm_answers(&root, &name)?;
            for mode in Mode::ALL {
                for (model, answer) in &answers {
                    let engine = format!("paddle+{model}");
                    let mut parsed = extract_with(&fixture.input, &ocr, answer, mode);
                    let mut second = None;
                    if let Some(reader) = &reader {
                        let record = root
                            .join("llm-choice")
                            .join(format!("{name}.{model}.{}.json", mode.name()));
                        let asked = Asked {
                            rows: &rows,
                            categories: &categories,
                            llm,
                            record: &record,
                        };
                        second = Some(
                            settle(reader, &mut parsed, &asked)
                                .with_context(|| format!("settling {name} ({model})"))?,
                        );
                    }
                    let with_ledger = reader.is_some();
                    if with_ledger
                        && let Some(candidates) = Candidates::of(&fixture.expected, &parsed)
                    {
                        gathered
                            .entry((engine.clone(), mode))
                            .or_default()
                            .add(candidates);
                    }
                    let outcomes = check(&fixture.expected, &parsed, with_ledger);
                    let counts = summary.entry((engine.clone(), mode)).or_default();
                    for (count, outcome) in counts.iter_mut().zip(&outcomes) {
                        count.add(outcome);
                    }
                    let mut reasons = review_reasons(&parsed, with_ledger);
                    if is_all_right(&outcomes) {
                        let (all_right, alarmed) =
                            alarms.entry((engine.clone(), mode)).or_default();
                        *all_right += 1;
                        if !reasons.is_empty() {
                            *alarmed += 1;
                        }
                    }
                    if let Some(second) = second {
                        let (runs, changed) = seconds.entry((engine.clone(), mode)).or_default();
                        match second {
                            Second::NotNeeded => {}
                            Second::Unasked => reasons.push("choice unasked".to_owned()),
                            Second::Answered { changed_category } => {
                                *runs += 1;
                                *changed += usize::from(changed_category);
                            }
                        }
                    }
                    table.push(
                        [name.clone(), engine.clone(), mode.name().to_owned()]
                            .into_iter()
                            .chain(outcomes.iter().map(Outcome::cell))
                            .chain([reasons.join(" ")])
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
            .chain(["false alarms", "second requests", "among candidates"])
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    ];
    for ((engine, mode), counts) in &summary {
        let (all_right, alarmed) = alarms
            .get(&(engine.clone(), *mode))
            .copied()
            .unwrap_or_default();
        let second = seconds.get(&(engine.clone(), *mode)).map_or_else(
            || "-".to_owned(),
            |(runs, changed)| format!("{runs} ({changed} changed the category)"),
        );
        let candidates = gathered
            .get(&(engine.clone(), *mode))
            .map_or_else(|| "-".to_owned(), Candidates::cell);
        totals.push(
            [engine.clone(), mode.name().to_owned()]
                .into_iter()
                .chain(
                    counts
                        .iter()
                        .map(|count| format!("{}/{}/{}", count.right, count.caught, count.booked)),
                )
                .chain([format!("{alarmed} of {all_right}"), second, candidates])
                .collect(),
        );
    }
    println!(
        "right/caught/booked of each field; false alarms: receipts with every field but the items \
         right that went to review, of all such; with a ledger: second requests answered, and how \
         often an uncertain merchant was among the candidates (with how many on average):"
    );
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

/// What the second request needs besides the parse.
struct Asked<'a> {
    /// The receipt's OCR rows.
    rows: &'a [&'a str],
    /// The ledger's categories.
    categories: &'a [String],
    /// Asks what is not recorded, if given.
    llm: Option<&'a Llm>,
    /// The recorded answer's file.
    record: &'a Path,
}

/// What the second request did to a parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Second {
    NotNeeded,
    /// Needed, but neither recorded nor asked.
    Unasked,
    /// Answered; whether it changed the first request's category.
    Answered {
        changed_category: bool,
    },
}

/// A fake ledger and how to read it.
struct Ledger {
    backend: Backend,
    io: Io,
}

/// Settles `parsed` with `ledger`, as `scan --book` does.
fn settle(
    ledger: &Ledger,
    parsed: &mut ParsedReceipt,
    asked: &Asked<'_>,
) -> anyhow::Result<Second> {
    let (resolution, histories) =
        zettel_scan_io::ledger::resolve(&*ledger.backend, &ledger.io, parsed)?;
    let Some(question) = ledger::question(parsed, &resolution, &histories) else {
        ledger::settle(parsed, resolution, histories, None);
        return Ok(Second::NotNeeded);
    };
    let input = ledger::choice_input(parsed, asked.rows, question, asked.categories);
    let recorded: Option<RecordedChoice> = if asked.record.exists() {
        let text = read(asked.record)?;
        Some(
            serde_json::from_str(&text)
                .with_context(|| format!("parsing {}", asked.record.display()))?,
        )
    } else {
        None
    };
    let answer = match (recorded, asked.llm) {
        (Some(recorded), llm)
            if recorded.input == input
                && llm.is_none_or(|llm| llm.config.model == recorded.model) =>
        {
            Some(recorded.answer)
        }
        (_, Some(llm)) => {
            let answer = llm.choose(&input)?.answer;
            let recorded = RecordedChoice {
                model: llm.config.model.clone(),
                input,
                answer,
            };
            if let Some(dir) = asked.record.parent() {
                fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
            }
            fs::write(
                asked.record,
                serde_json::to_string_pretty(&recorded)? + "\n",
            )
            .with_context(|| format!("writing {}", asked.record.display()))?;
            Some(recorded.answer)
        }
        (_, None) => None,
    };
    let first = parsed.category.value.clone();
    let second = match &answer {
        Some(_) => Second::Answered {
            changed_category: false,
        },
        None => Second::Unasked,
    };
    let choice = answer.map(|answer| ledger::choice(&answer, question));
    ledger::settle(parsed, resolution, histories, choice);
    Ok(match second {
        Second::Answered { .. } => Second::Answered {
            changed_category: parsed.category.value != first,
        },
        other => other,
    })
}

fn extract_with(
    input: &FixtureInput,
    ocr: &OcrResult,
    answer: &LlmAnswer,
    mode: Mode,
) -> ParsedReceipt {
    let receipt = ReceiptInput {
        ocr: ocr.clone(),
        qr_payloads: match mode {
            Mode::Qr => input.qr_payloads.clone(),
            Mode::OcrOnly => Vec::new(),
        },
        captured_at: input.captured_at,
    };
    extract::extract(&receipt, answer, &input.config, qr::PARSERS, input.today)
}

/// The outcome of each of [`FIELDS`] (caught if a [`review_reasons`] sends the receipt to
/// review):
/// - merchant: the expected name's words are in the parsed one (`HOFER` in `HOFER KG`);
/// - date, time: the same day, the same hour and minute (printed times often lack seconds);
/// - total, payment: equal;
/// - ledger, category: the ledger's merchant (or a new one) and the category expected, if
///   settled `with_ledger` and expected; else unchecked;
/// - items: there are items, and they add up to the expected total.
fn check(expected: &Fields, parsed: &ParsedReceipt, with_ledger: bool) -> [Outcome; FIELDS.len()] {
    let merchant = parsed.merchant.value.as_deref();
    let merchant_right = match (&expected.merchant, merchant) {
        (Some(expected), Some(parsed)) => {
            let parsed = words(parsed);
            let expected = words(expected);
            !expected.is_empty() && expected.iter().all(|word| parsed.contains(word))
        }
        (expected, parsed) => expected.is_none() && parsed.is_none(),
    };
    let date = parsed.date.value;
    let hour_minute = |datetime: DateTime| (datetime.hour(), datetime.minute());
    let total = parsed.total.value;
    let payment = parsed.payment.value.unwrap_or(PaymentMethod::Unknown);
    let items = &parsed.line_items;
    let sum: Decimal = items.iter().filter_map(|item| item.amount).sum();
    let review = !review_reasons(parsed, with_ledger).is_empty();
    let (ledger, category) = match (&expected.ledger, &parsed.ledger) {
        (Some(expected), Some(settled)) if with_ledger => {
            let (right, got) = match &settled.merchant {
                Merchant::Existing(merchant) => (
                    expected.merchant.as_ref() == Some(&merchant.name),
                    merchant.name.clone(),
                ),
                Merchant::New(_) => (expected.merchant.is_none(), "new".to_owned()),
            };
            let category = parsed.category.value.as_deref();
            (
                Outcome::of(right, review, || got),
                Outcome::of(expected.category.as_deref() == category, review, || {
                    shown(category)
                }),
            )
        }
        _ => (Outcome::Unchecked, Outcome::Unchecked),
    };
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
        ledger,
        category,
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

/// The words of `text` in uppercase, umlauts and `ß` as OCR often reads them (`Ü` as `U`).
fn words(text: &str) -> Vec<String> {
    text.to_uppercase()
        .replace('Ä', "A")
        .replace('Ö', "O")
        .replace('Ü', "U")
        .replace('ß', "SS")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The names of the blocking reasons that send `parsed` to review, e.g. `date_not_printed`.
/// Unless settled `with_ledger`, every receipt's category is the LLM's suggestion, which a ledger
/// would settle, so the category's reasons do not count.
fn review_reasons(parsed: &ParsedReceipt, with_ledger: bool) -> Vec<String> {
    parsed
        .review_reasons
        .iter()
        .filter(|reason| {
            reason.is_blocking()
                && (with_ledger
                    || !matches!(
                        reason,
                        ReviewReason::NoCategory | ReviewReason::CategorySuggested
                    ))
        })
        .filter_map(|reason| match serde_json::to_value(reason).ok()? {
            serde_json::Value::String(name) => Some(name),
            serde_json::Value::Object(fields) => fields.keys().next().cloned(),
            _ => None,
        })
        .collect()
}

/// Whether no field but the items is wrong (items are rarely asked for).
fn is_all_right(outcomes: &[Outcome; FIELDS.len()]) -> bool {
    outcomes[..FIELDS.len() - 1]
        .iter()
        .all(|outcome| matches!(outcome, Outcome::Right | Outcome::Unchecked))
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
