//! Dev tool of zettel-scan: runs the pipeline on fixtures and prints the results.

use std::{fs, path::PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand, ValueEnum};
use zettel_scan_core::{amount::DecimalSeparator, ocr::OcrResult, rows};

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
        /// The decimal separator of amounts.
        #[arg(long, value_enum, default_value_t = Separator::Comma)]
        decimal_separator: Separator,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Separator {
    Comma,
    Dot,
}

impl From<Separator> for DecimalSeparator {
    fn from(separator: Separator) -> Self {
        match separator {
            Separator::Comma => DecimalSeparator::Comma,
            Separator::Dot => DecimalSeparator::Dot,
        }
    }
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Rows {
            path,
            decimal_separator,
        } => print_rows(&path, decimal_separator.into()),
    }
}

fn print_rows(path: &PathBuf, separator: DecimalSeparator) -> anyhow::Result<()> {
    let json = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let ocr: OcrResult =
        serde_json::from_str(&json).with_context(|| format!("parsing {}", path.display()))?;

    let rows = rows::rebuild(&ocr);
    let width = rows
        .iter()
        .map(|row| row.text().chars().count())
        .max()
        .unwrap_or(0);
    for row in &rows {
        let confidence = row
            .min_confidence()
            .map_or_else(|| "-".to_owned(), |c| format!("{c:.2}"));
        let amount = row
            .trailing_amount(separator)
            .map(|found| found.amount.to_string());
        let line = format!(
            "{confidence:>4}  {:<width$}  {}",
            row.text(),
            amount.unwrap_or_default()
        );
        println!("{}", line.trim_end());
    }
    Ok(())
}
