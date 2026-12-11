//! Dev tool of zettel-scan: runs the pipeline on fixtures and photos and prints the results.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use image::{DynamicImage, ImageDecoder, ImageReader};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use zettel_scan_core::{
    config::Config,
    ocr::OcrResult,
    pipeline,
    receipt::{ParsedReceipt, ReceiptInput},
    rows,
};
use zettel_scan_ocrs::Ocrs;
use zettel_scan_paddle::Paddle;

mod eval;

#[derive(Parser)]
#[command(about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Prints the rows rebuilt from an OcrResult JSON file: the lowest confidence of each row
    /// ("-" if the engine gives none), its text and the amount at its end, if any.
    Rows {
        /// The OcrResult JSON file.
        path: PathBuf,
    },
    /// Recognizes the text of a photo and prints the OcrResult JSON.
    Ocr {
        /// The photo (JPEG or PNG).
        image: PathBuf,
        #[command(flatten)]
        models: Models,
    },
    /// Prints the payloads of the QR codes in a photo, one per line.
    Qr {
        /// The photo (JPEG or PNG).
        image: PathBuf,
    },
    /// Parses a receipt from an OcrResult JSON file and prints the ParsedReceipt JSON.
    Parse {
        /// The OcrResult JSON file.
        path: PathBuf,
        /// A QR code payload of the receipt; may be repeated.
        #[arg(long = "qr")]
        qr_payloads: Vec<String>,
        #[command(flatten)]
        parsing: Parsing,
    },
    /// Reads a photo of a receipt (OCR, QR codes), parses it and prints the ParsedReceipt JSON.
    Scan {
        /// The photo (JPEG or PNG).
        image: PathBuf,
        #[command(flatten)]
        models: Models,
        #[command(flatten)]
        parsing: Parsing,
    },
    /// Parses every fixture (fixtures/README.md) with each engine's OCR result, with and without
    /// its QR codes, and prints which fields each got wrong and a summary per engine.
    Eval {
        /// The fixtures directory; its `private` subdirectory is read too.
        #[arg(default_value = "fixtures")]
        dir: PathBuf,
    },
}

#[derive(Args)]
struct Models {
    /// The OCR engine.
    #[arg(long, value_enum, default_value_t = Engine::Paddle)]
    engine: Engine,
    /// The directory of the engine's models (scripts/fetch-paddle-models.sh or
    /// scripts/fetch-ocrs-models.sh downloads them); default: `$XDG_CACHE_HOME/zettel-scan/ENGINE`,
    /// else `~/.cache/zettel-scan/ENGINE`.
    #[arg(long = "models")]
    dir: Option<PathBuf>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Engine {
    /// PaddleOCR's PP-OCRv5 models.
    Paddle,
    /// ocrs: no umlauts, weaker on photos.
    Ocrs,
}

impl Engine {
    fn name(self) -> &'static str {
        match self {
            Engine::Paddle => "paddle",
            Engine::Ocrs => "ocrs",
        }
    }
}

/// An OCR engine with its models loaded.
enum Reader {
    Paddle(Box<Paddle>),
    Ocrs(Ocrs),
}

impl Reader {
    fn recognize(&self, image: &DynamicImage) -> anyhow::Result<OcrResult> {
        Ok(match self {
            Reader::Paddle(paddle) => paddle.recognize(image)?,
            Reader::Ocrs(ocrs) => ocrs.recognize(image)?,
        })
    }
}

impl Models {
    fn load(&self) -> anyhow::Result<Reader> {
        let name = self.engine.name();
        let dir = match &self.dir {
            Some(dir) => dir.clone(),
            None => default_models_dir()?.join(name),
        };
        let context = || {
            format!(
                "loading the {name} models from {} (run scripts/fetch-{name}-models.sh)",
                dir.display()
            )
        };
        Ok(match self.engine {
            Engine::Paddle => Reader::Paddle(Box::new(Paddle::load(&dir).with_context(context)?)),
            Engine::Ocrs => Reader::Ocrs(Ocrs::load(&dir).with_context(context)?),
        })
    }
}

/// The directory of the engines' model directories.
fn default_models_dir() -> anyhow::Result<PathBuf> {
    let cache = match env::var_os("XDG_CACHE_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => match env::var_os("HOME") {
            Some(home) => PathBuf::from(home).join(".cache"),
            None => bail!("neither XDG_CACHE_HOME nor HOME is set; pass --models"),
        },
    };
    Ok(cache.join("zettel-scan"))
}

#[derive(Args)]
struct Parsing {
    /// The configuration (TOML); default: the locale packs at and de, nothing else.
    #[arg(long)]
    config: Option<PathBuf>,
    /// The date to parse on, telling implausible dates (YYYY-MM-DD); default: today (UTC).
    #[arg(long)]
    today: Option<Date>,
}

impl Parsing {
    fn parse(&self, input: &ReceiptInput) -> anyhow::Result<ParsedReceipt> {
        let config = match &self.config {
            Some(path) => toml::from_str(&read(path)?)
                .with_context(|| format!("parsing {}", path.display()))?,
            None => Config {
                locale_packs: vec!["at".to_owned(), "de".to_owned()],
                ..Config::default()
            },
        };
        let locales = zettel_scan_locales::builtin_set(&config.locale_packs)
            .context("loading the locale packs")?;
        let today = self
            .today
            .unwrap_or_else(|| TimeZone::UTC.to_datetime(Timestamp::now()).date());
        Ok(pipeline::parse(input, &config, &locales, today))
    }
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Rows { path } => print_rows(&read_ocr(&path)?),
        Command::Ocr { image, models } => {
            let ocr = models.load()?.recognize(&open_image(&image)?)?;
            print_json(&ocr)
        }
        Command::Qr { image } => {
            for payload in zettel_scan_qr::decode_image(&open_image(&image)?) {
                println!("{payload}");
            }
            Ok(())
        }
        Command::Parse {
            path,
            qr_payloads,
            parsing,
        } => {
            let input = ReceiptInput {
                ocr: read_ocr(&path)?,
                qr_payloads,
                captured_at: None,
            };
            print_json(&parsing.parse(&input)?)
        }
        Command::Scan {
            image,
            models,
            parsing,
        } => {
            let reader = models.load()?;
            let image = open_image(&image)?;
            let input = ReceiptInput {
                ocr: reader.recognize(&image)?,
                qr_payloads: zettel_scan_qr::decode_image(&image),
                captured_at: None,
            };
            print_json(&parsing.parse(&input)?)
        }
        Command::Eval { dir } => eval::run(&dir),
    }
}

fn read(path: &Path) -> anyhow::Result<String> {
    fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}

fn read_ocr(path: &Path) -> anyhow::Result<OcrResult> {
    serde_json::from_str(&read(path)?).with_context(|| format!("parsing {}", path.display()))
}

/// Opens the image at `path`, turned upright by its EXIF orientation (phone photos are often
/// stored sideways).
fn open_image(path: &Path) -> anyhow::Result<DynamicImage> {
    let context = || format!("reading the image {}", path.display());
    let mut decoder = ImageReader::open(path)
        .with_context(context)?
        .with_guessed_format()
        .with_context(context)?
        .into_decoder()
        .with_context(context)?;
    let orientation = decoder.orientation().with_context(context)?;
    let mut image = DynamicImage::from_decoder(decoder).with_context(context)?;
    image.apply_orientation(orientation);
    Ok(image)
}

fn print_json(value: &impl serde::Serialize) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn print_rows(ocr: &OcrResult) -> anyhow::Result<()> {
    let rows = rows::rebuild(ocr);
    let width = rows
        .iter()
        .map(|row| row.text().chars().count())
        .max()
        .unwrap_or(0);
    for row in &rows {
        let confidence = row
            .min_confidence()
            .map_or_else(|| "-".to_owned(), |c| format!("{c:.2}"));
        let amount = row.trailing_amount().map(|found| found.amount.to_string());
        let line = format!(
            "{confidence:>4}  {:<width$}  {}",
            row.text(),
            amount.unwrap_or_default()
        );
        println!("{}", line.trim_end());
    }
    Ok(())
}
