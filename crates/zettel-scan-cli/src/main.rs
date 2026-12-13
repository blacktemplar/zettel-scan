//! Dev tool of zettel-scan: runs the pipeline on fixtures and photos and prints the results.

use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage, codecs::jpeg::JpegEncoder};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use zettel_scan_core::{
    config::Config,
    extract,
    llm::{LlmAnswer, receipt_text},
    ocr::OcrResult,
    qr,
    receipt::{ParsedReceipt, ReceiptInput},
    rows,
};
use zettel_scan_paddle::Paddle;

mod book;
mod eval;
mod http;
mod llm;

#[derive(Parser)]
#[command(about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Prints the rows rebuilt from an OcrResult JSON file: the lowest confidence of each row
    /// ("-" if the engine gives none) and its text.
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
    /// Reads a photo of a receipt: prints each step (OCR rows, QR codes, the LLM's answer, the
    /// receipt extracted from it) and how long it took; books it with --book.
    Scan {
        /// The photo (JPEG or PNG).
        image: PathBuf,
        #[command(flatten)]
        models: Models,
        #[command(flatten)]
        parsing: Parsing,
        #[command(flatten)]
        llm: llm::LlmArgs,
        #[command(flatten)]
        booking: book::ScanBooking,
    },
    /// Asks an LLM to read a receipt from an OcrResult JSON file, and prints its rows, the LLM's
    /// answer and the receipt extracted from it.
    Llm {
        /// The OcrResult JSON file.
        path: PathBuf,
        /// A QR code payload of the receipt; may be repeated.
        #[arg(long = "qr")]
        qr_payloads: Vec<String>,
        #[command(flatten)]
        parsing: Parsing,
        #[command(flatten)]
        llm: llm::LlmArgs,
    },
    /// Sends a small receipt to an LLM in each output mode and prints which give an answer.
    LlmCheck {
        #[command(flatten)]
        parsing: Parsing,
        #[command(flatten)]
        llm: llm::LlmArgs,
    },
    /// Extracts every fixture (fixtures/README.md) from each recorded LLM answer, with and without
    /// its QR codes, and prints which fields each got wrong and a summary per model.
    Eval {
        /// The fixtures directory; its `private` subdirectory is read too.
        #[arg(default_value = "fixtures")]
        dir: PathBuf,
        /// Asks this LLM the second requests not recorded (with a fake ledger).
        #[command(flatten)]
        llm: llm::LlmArgs,
    },
    /// Books a receipt `scan --book` saved without booking it, with no new OCR or LLM run; lists
    /// the receipts waiting without an id.
    Book {
        /// The receipt's id, as `scan --book` printed it.
        id: Option<String>,
        #[command(flatten)]
        parsing: Parsing,
        #[command(flatten)]
        review: book::Review,
    },
    /// Prints the accounts and categories of the configured backend (`[backend]`); reads only.
    Backend {
        #[command(flatten)]
        parsing: Parsing,
    },
    /// Prints the bookings of a JSON Lines file (the `json_lines` backend) as CSV.
    Export {
        /// The JSON Lines file.
        path: PathBuf,
    },
}

#[derive(Args)]
struct Models {
    /// The OCR engine.
    #[arg(long, value_enum, default_value_t = Engine::Paddle)]
    engine: Engine,
    /// The directory of the engine's models (scripts/fetch-paddle-models.sh downloads them);
    /// default: `$XDG_CACHE_HOME/zettel-scan/ENGINE`, else `~/.cache/zettel-scan/ENGINE`.
    #[arg(long = "models")]
    dir: Option<PathBuf>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Engine {
    /// PaddleOCR's PP-OCRv5 models.
    Paddle,
}

impl Engine {
    fn name(self) -> &'static str {
        match self {
            Engine::Paddle => "paddle",
        }
    }
}

/// An OCR engine with its models loaded.
enum Reader {
    Paddle(Box<Paddle>),
}

impl Reader {
    fn recognize(&self, image: &DynamicImage) -> anyhow::Result<OcrResult> {
        Ok(self.recognize_receipt(image)?.0)
    }

    /// The OCR result of `image` and the receipt as read (cut from the photo, upright).
    fn recognize_receipt(&self, image: &DynamicImage) -> anyhow::Result<(OcrResult, RgbImage)> {
        Ok(match self {
            Reader::Paddle(paddle) => paddle.recognize_receipt(image)?,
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
    /// The configuration (TOML); default: empty.
    #[arg(long)]
    config: Option<PathBuf>,
    /// The date to parse on, telling implausible dates (YYYY-MM-DD); default: today (UTC).
    #[arg(long)]
    today: Option<Date>,
}

impl Parsing {
    fn config(&self) -> anyhow::Result<Config> {
        Ok(match &self.config {
            Some(path) => toml::from_str(&read(path)?)
                .with_context(|| format!("parsing {}", path.display()))?,
            None => Config::default(),
        })
    }

    fn extract(&self, input: &ReceiptInput, answer: &LlmAnswer) -> anyhow::Result<ParsedReceipt> {
        Ok(extract::extract(
            input,
            answer,
            &self.config()?,
            qr::PARSERS,
            self.today(),
        ))
    }

    fn today(&self) -> Date {
        self.today
            .unwrap_or_else(|| TimeZone::UTC.to_datetime(Timestamp::now()).date())
    }

    /// The configured LLM with `args` over it.
    ///
    /// # Errors
    ///
    /// If no model is set in either.
    fn llm(&self, args: &llm::LlmArgs) -> anyhow::Result<llm::Llm> {
        args.llm(self.config()?.llm)?
            .context("no LLM: pass --llm-model or configure [llm]")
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
        Command::Scan {
            image,
            models,
            parsing,
            llm: args,
            booking,
        } => {
            booking.check()?;
            let llm = parsing.llm(&args)?;
            let reader = models.load()?;
            let image = open_image(&image)?;
            let start = Instant::now();
            let (ocr, receipt) = reader.recognize_receipt(&image)?;
            let ocr_time = start.elapsed();
            let input = ReceiptInput {
                ocr,
                qr_payloads: zettel_scan_qr::decode_image(&image),
                captured_at: None,
            };
            let megapixels = llm.config.image_megapixels;
            let image_url = (megapixels > 0.0)
                .then(|| llm::image_url(&receipt, megapixels))
                .transpose()?;
            let config = parsing.config()?;
            let categories = book::categories(&booking, &config)?;
            let mut parsed = report(
                &input,
                Some(ocr_time),
                &llm,
                image_url.as_deref(),
                &categories,
                &parsing,
                args.record.as_deref(),
            )?;
            let rows = rows::rebuild(&input.ocr);
            let rows: Vec<&str> = rows.iter().map(rows::Row::text).collect();
            book::look_up(&booking, &config, &mut parsed, &rows, &llm, &categories)?;
            let source = book::Source {
                ocr_engine: input.ocr.engine.clone(),
                llm_model: llm.config.model.clone(),
                qr_code: !input.qr_payloads.is_empty(),
            };
            book::scan(&booking, &config, parsed, source, jpeg(&receipt)?)
        }
        Command::Llm {
            path,
            qr_payloads,
            parsing,
            llm: args,
        } => {
            let llm = parsing.llm(&args)?;
            let input = ReceiptInput {
                ocr: read_ocr(&path)?,
                qr_payloads,
                captured_at: None,
            };
            // The photo is not at hand: the text only.
            if args
                .image_megapixels
                .is_some_and(|megapixels| megapixels > 0.0)
            {
                bail!("--llm-image needs the photo: use scan");
            }
            report(
                &input,
                None,
                &llm,
                None,
                &[],
                &parsing,
                args.record.as_deref(),
            )?;
            Ok(())
        }
        Command::LlmCheck { parsing, llm } => llm::check(parsing.llm(&llm)?),
        Command::Eval { dir, llm } => eval::run(&dir, llm.llm(None)?.as_ref()),
        Command::Export { path } => book::export(&path),
        Command::Backend { parsing } => book::show(&parsing.config()?),
        Command::Book {
            id,
            parsing,
            review,
        } => book::pending(id.as_deref(), &review, &parsing.config()?),
    }
}

/// Prints each step of reading `input`: its OCR rows (with how long OCR took, if given), its QR
/// codes, the answer of `llm` (choosing among `categories`; written to `record` if given) and the
/// receipt extracted from it, which it returns.
fn report(
    input: &ReceiptInput,
    ocr_time: Option<Duration>,
    llm: &llm::Llm,
    image_url: Option<&str>,
    categories: &[String],
    parsing: &Parsing,
    record: Option<&Path>,
) -> anyhow::Result<ParsedReceipt> {
    match ocr_time {
        Some(time) => println!("== OCR ({}, {:.1} s)", input.ocr.engine, time.as_secs_f32()),
        None => println!("== OCR ({})", input.ocr.engine),
    }
    print_rows(&input.ocr)?;
    println!("== QR codes: {}", input.qr_payloads.len());
    for payload in &input.qr_payloads {
        println!("{payload}");
    }
    let text = receipt_text(&rows::rebuild(&input.ocr));
    let asked = llm.read(&text, image_url, categories)?;
    println!("== LLM ({}, {})", llm.config.model, asked.cost());
    print_json(&asked.answer)?;
    if let Some(path) = record {
        let json = serde_json::to_string_pretty(&asked.answer)?;
        fs::write(path, json + "\n").with_context(|| format!("writing {}", path.display()))?;
    }
    println!("== Extracted");
    let parsed = parsing.extract(input, &asked.answer)?;
    print_json(&parsed)?;
    Ok(parsed)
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

/// `image` as a JPEG.
fn jpeg(image: &RgbImage) -> anyhow::Result<Vec<u8>> {
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
        .encode_image(image)
        .context("encoding the photo as JPEG")?;
    Ok(jpeg)
}

/// The quality of the JPEGs made of photos (for the LLM and the booking).
const JPEG_QUALITY: u8 = 85;

fn print_json(value: &impl serde::Serialize) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn print_rows(ocr: &OcrResult) -> anyhow::Result<()> {
    let rows = rows::rebuild(ocr);
    for row in &rows {
        let confidence = row
            .min_confidence()
            .map_or_else(|| "-".to_owned(), |c| format!("{c:.2}"));
        println!("{confidence:>4}  {}", row.text());
    }
    Ok(())
}
