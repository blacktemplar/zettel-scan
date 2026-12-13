//! Pure receipt-parsing and booking logic of zettel-scan: no I/O, no platform dependencies.

#![forbid(unsafe_code)]

pub mod backends;
pub mod config;
pub mod extract;
pub mod flow;
pub mod http;
pub mod ledger;
pub mod llm;
pub mod ocr;
pub mod qr;
pub mod receipt;
pub mod rows;

#[cfg(test)]
mod test_support;
