//! The I/O around zettel-scan's core, shared by the CLI and the server: photos decoded and
//! encoded, the LLM asked, the core's flows run on files and HTTP, the ledger looked up.

#![forbid(unsafe_code)]

use std::io;

use zettel_scan_core::{flow::FlowError, llm::AnswerError};

pub mod backend;
pub mod flows;
pub mod http;
pub mod ledger;
pub mod llm;
pub mod photo;

/// Why an operation of this crate failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("reading the image: {0}")]
    Image(#[source] image::ImageError),
    #[error("encoding the photo as JPEG: {0}")]
    Jpeg(#[source] image::ImageError),
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
    #[error("{context}: {source}")]
    Http {
        context: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("asking {model}: {source}")]
    Llm {
        model: String,
        #[source]
        source: AnswerError,
    },
    #[error("no blob {0:?}")]
    NoBlob(String),
    /// A secret the configuration needs is not set.
    #[error("{what} is read from ${var}")]
    NoSecret {
        what: &'static str,
        var: &'static str,
    },
    #[error(transparent)]
    Flow(#[from] FlowError),
}
