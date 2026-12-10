//! Golden tests: every fixture with expected fields (`fixtures/expected/<name>.expected.json`)
//! parses to them from each engine's OCR (`fixtures/ocr/<name>.<engine>.json`), and the whole
//! `ParsedReceipt` matches its snapshot. The format is described in `fixtures/README.md`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use jiff::civil::{Date, DateTime};
use rust_decimal::Decimal;
use serde::Deserialize;
use zettel_scan_core::{
    config::Config,
    ocr::OcrResult,
    pipeline,
    receipt::{PaymentMethod, ReceiptInput},
};
use zettel_scan_locales::builtin_set;

/// The hand-made fixtures are at least this many.
const MIN_FIXTURES: usize = 5;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    input: FixtureInput,
    expected: Fields,
}

/// What the pipeline gets besides the OCR result.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FixtureInput {
    config: Config,
    /// The date the receipt is parsed on.
    today: Date,
    qr_payloads: Vec<String>,
    captured_at: Option<DateTime>,
}

/// The fields a fixture's receipt must parse to.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fields {
    merchant: Option<String>,
    date: Option<DateTime>,
    total: Option<Decimal>,
    payment: PaymentMethod,
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

/// The files in `dir`, sorted by name.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    files
}

fn file_name(path: &Path) -> &str {
    path.file_name().unwrap().to_str().unwrap()
}

/// The OCR results of the fixture `name`, by engine.
fn ocr_results(name: &str) -> Vec<(String, OcrResult)> {
    let prefix = format!("{name}.");
    files(&fixtures_dir().join("ocr"))
        .into_iter()
        .filter_map(|path| {
            let engine = file_name(&path)
                .strip_prefix(&prefix)?
                .strip_suffix(".json")?
                .to_owned();
            let ocr = serde_json::from_str(&fs::read_to_string(&path).unwrap())
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            Some((engine, ocr))
        })
        .collect()
}

#[test]
fn fixtures_parse_to_their_expected_fields() {
    let mut fixtures = 0;
    for path in files(&fixtures_dir().join("expected")) {
        let Some(name) = file_name(&path).strip_suffix(".expected.json") else {
            continue;
        };
        let fixture: Fixture = serde_json::from_str(&fs::read_to_string(&path).unwrap())
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let input = fixture.input;
        let locales = builtin_set(&input.config.locale_packs).unwrap();
        let ocr_results = ocr_results(name);
        assert!(!ocr_results.is_empty(), "{name}: no OCR result");

        for (engine, ocr) in ocr_results {
            let receipt = ReceiptInput {
                ocr,
                qr_payloads: input.qr_payloads.clone(),
                captured_at: input.captured_at,
            };

            let parsed = pipeline::parse(&receipt, &input.config, &locales, None, input.today);

            let fields = Fields {
                merchant: parsed.merchant.value.clone(),
                date: parsed.date.value,
                total: parsed.total.value,
                payment: parsed.payment.value.unwrap_or(PaymentMethod::Unknown),
            };
            assert_eq!(fields, fixture.expected, "{name}.{engine}");
            insta::assert_json_snapshot!(format!("{name}.{engine}"), parsed);
        }
        fixtures += 1;
    }
    assert!(fixtures >= MIN_FIXTURES, "only {fixtures} fixtures");
}
