//! Pure receipt-parsing and booking logic of zettel-scan: no I/O, no platform dependencies.

#![forbid(unsafe_code)]

pub mod amount;
pub mod config;
pub mod extract;
pub mod http;
pub mod llm;
pub mod locale;
pub mod normalize;
pub mod ocr;
pub mod pipeline;
pub mod qr;
pub mod receipt;
pub mod rows;

#[cfg(test)]
mod test_support;
