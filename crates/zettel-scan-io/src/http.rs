//! Sending the core's HTTP requests.

use reqwest::blocking::{Client, RequestBuilder};
use zettel_scan_core::{
    flow::BlobRef,
    http::{Body, HttpRequest, Method},
};

use crate::Error;

/// `request` ready to send with `client`, a blob body read by `blob`.
///
/// # Errors
///
/// If `blob` has no bytes for the body's blob.
pub fn build(
    client: &Client,
    request: &HttpRequest,
    blob: impl FnOnce(&BlobRef) -> Option<Vec<u8>>,
) -> Result<RequestBuilder, Error> {
    let mut builder = match request.method {
        Method::Get => client.get(&request.url),
        Method::Post => client.post(&request.url),
        Method::Put => client.put(&request.url),
    };
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    Ok(match &request.body {
        Body::None => builder,
        Body::Json(json) => builder.json(json),
        Body::Blob {
            content_type,
            blob: handle,
        } => {
            let Some(bytes) = blob(handle) else {
                return Err(Error::NoBlob(handle.0.clone()));
            };
            builder.header("Content-Type", content_type).body(bytes)
        }
    })
}
