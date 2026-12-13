//! Reading a receipt's photo: OCR, QR codes, the LLM, the checks and the ledger.

use jiff::{Timestamp, tz::TimeZone};
use zettel_scan_core::{
    backends::LedgerBackend,
    config::Config,
    extract,
    llm::receipt_text,
    qr,
    receipt::{ParsedReceipt, ReceiptInput},
    rows,
};
use zettel_scan_io::{flows::Io, llm::Llm, photo};
use zettel_scan_paddle::Paddle;

/// A receipt read from its photo.
#[derive(Debug, Clone)]
pub struct Reading {
    /// With its merchant and category settled by the ledger, if the backend keeps a history.
    pub parsed: ParsedReceipt,
    pub ocr_engine: String,
    pub llm_model: Option<String>,
    /// Whether a QR code was read.
    pub qr_code: bool,
    /// The receipt cut from the photo, upright, as a JPEG.
    pub photo: Vec<u8>,
}

/// Reads receipts.
pub trait Reader: Send + Sync {
    /// Reads the receipt on the photo `upload` (JPEG or PNG), looking up its merchant and
    /// category in `ledger` with `io`.
    ///
    /// # Errors
    ///
    /// Why it could not be read.
    fn read(&self, upload: &[u8], ledger: &dyn LedgerBackend, io: &Io) -> Result<Reading, String>;
}

/// Reads receipts with PaddleOCR and an LLM.
pub struct Pipeline {
    pub paddle: Paddle,
    pub llm: Llm,
    pub config: Config,
}

#[derive(Debug, thiserror::Error)]
enum ReadError {
    #[error("OCR: {0}")]
    Ocr(#[from] zettel_scan_paddle::Error),
    #[error(transparent)]
    Io(#[from] zettel_scan_io::Error),
}

impl Pipeline {
    fn try_read(
        &self,
        upload: &[u8],
        ledger: &dyn LedgerBackend,
        io: &Io,
    ) -> Result<Reading, ReadError> {
        let image = photo::decode(upload)?;
        let (ocr, receipt) = self.paddle.recognize_receipt(&image)?;
        let input = ReceiptInput {
            ocr,
            qr_payloads: zettel_scan_qr::decode_image(&image),
            captured_at: None,
        };
        let categories = io.run(ledger.list_categories())?;
        let megapixels = self.llm.config.image_megapixels;
        let image_url = (megapixels > 0.0)
            .then(|| photo::data_url(&receipt, megapixels))
            .transpose()?;
        let rows = rows::rebuild(&input.ocr);
        let answer = self
            .llm
            .read(&receipt_text(&rows), image_url.as_deref(), &categories)?
            .answer;
        let today = TimeZone::UTC.to_datetime(Timestamp::now()).date();
        let mut parsed = extract::extract(&input, &answer, &self.config, qr::PARSERS, today);
        let rows: Vec<&str> = rows.iter().map(rows::Row::text).collect();
        zettel_scan_io::ledger::settle(ledger, io, &mut parsed, &rows, &self.llm, &categories)?;
        Ok(Reading {
            parsed,
            ocr_engine: input.ocr.engine,
            llm_model: Some(self.llm.config.model.clone()),
            qr_code: !input.qr_payloads.is_empty(),
            photo: photo::jpeg(&receipt)?,
        })
    }
}

impl Reader for Pipeline {
    fn read(&self, upload: &[u8], ledger: &dyn LedgerBackend, io: &Io) -> Result<Reading, String> {
        self.try_read(upload, ledger, io)
            .map_err(|error| error.to_string())
    }
}
