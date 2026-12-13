//! A receipt's merchant and category from the ledger (PLAN.md, Phase 8).

use zettel_scan_core::{
    backends::LedgerBackend,
    ledger::{self, History, MerchantName, Resolution},
    llm::ChoiceAnswer,
    receipt::ParsedReceipt,
};

use crate::{
    Error,
    flows::Io,
    llm::{Asked, Llm},
};

/// The merchant `parsed` is (by its keys and name) in the ledger of `backend`, and the histories
/// of it or of the candidates. The backend must have
/// [`merchant_history`](zettel_scan_core::backends::Capabilities::merchant_history).
///
/// # Errors
///
/// If the backend fails.
pub fn resolve(
    backend: &dyn LedgerBackend,
    io: &Io,
    parsed: &ParsedReceipt,
) -> Result<(Resolution, Vec<History>), Error> {
    let name = parsed.merchant.value.as_deref().and_then(MerchantName::new);
    let resolution = io.run(ledger::look_up(backend, parsed.merchant_keys.clone(), name))?;
    let histories = io.run(ledger::histories(backend, &resolution))?;
    Ok((resolution, histories))
}

/// How [`settle`] found the merchant and category.
#[derive(Debug)]
pub struct LookUp {
    pub resolution: Resolution,
    pub histories: Vec<History>,
    pub second: Second,
}

/// The second request (merchant and category) of a [`LookUp`].
#[derive(Debug)]
pub enum Second {
    /// It could change nothing.
    NotNeeded,
    Answered(Asked<ChoiceAnswer>),
    /// The receipt was settled without it.
    Failed(Error),
}

/// Looks up `parsed`'s merchant and its history in `backend`, asks `llm` to choose merchant and
/// category if that can change them, and settles them ([`ledger::settle`]). `rows` are the
/// receipt's OCR rows, `categories` the backend's. If the LLM fails, the receipt is settled
/// without its choice (and goes to review if that is uncertain). `None`: the backend keeps no
/// [`merchant_history`](zettel_scan_core::backends::Capabilities::merchant_history), nothing
/// was done.
///
/// # Errors
///
/// If the backend fails.
pub fn settle(
    backend: &dyn LedgerBackend,
    io: &Io,
    parsed: &mut ParsedReceipt,
    rows: &[&str],
    llm: &Llm,
    categories: &[String],
) -> Result<Option<LookUp>, Error> {
    if !backend.capabilities().merchant_history {
        return Ok(None);
    }
    let (resolution, histories) = resolve(backend, io, parsed)?;
    let (second, choice) = match ledger::question(parsed, &resolution, &histories) {
        Some(asked) => {
            let input = ledger::choice_input(parsed, rows, asked, categories);
            match llm.choose(&input) {
                Ok(answer) => {
                    let choice = ledger::choice(&answer.answer, asked);
                    (Second::Answered(answer), Some(choice))
                }
                Err(error) => (Second::Failed(error), None),
            }
        }
        None => (Second::NotNeeded, None),
    };
    ledger::settle(parsed, resolution.clone(), histories.clone(), choice);
    Ok(Some(LookUp {
        resolution,
        histories,
        second,
    }))
}
