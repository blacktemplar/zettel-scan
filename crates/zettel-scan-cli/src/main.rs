//! Dev tool of zettel-scan: runs the pipeline on fixtures and prints the results.

use std::{fs, path::PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};
use zettel_scan_core::{ocr::OcrResult, rows};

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
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Rows { path } => print_rows(&path),
    }
}

fn print_rows(path: &PathBuf) -> anyhow::Result<()> {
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
