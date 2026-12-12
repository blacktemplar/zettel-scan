//! Descriptions of HTTP requests the core wants made: the caller does the I/O and hands the
//! responses back to the module that made the request.

use serde_json::Value;

use crate::flow::BlobRef;

/// An HTTP method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
}

/// An HTTP request for the caller to send.
#[derive(Debug, Clone, PartialEq)]
pub struct HttpRequest {
    pub method: Method,
    /// The absolute URL, its query encoded.
    pub url: String,
    /// Headers besides `Content-Type`, which the body implies.
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

/// The body of an [`HttpRequest`].
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    None,
    /// Sent as `application/json`.
    Json(Value),
    /// The blob's bytes, sent as `content_type`.
    Blob {
        content_type: String,
        blob: BlobRef,
    },
}

/// The response to an [`HttpRequest`], whatever its status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Whether the status is 2xx.
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// `value` percent-encoded for a URL's query: all but ASCII letters, digits and `-._~`.
pub fn encode_query_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_all_but_unreserved_characters() {
        assert_eq!(
            encode_query_value("date_on:2026-02-28 amount:1.5 ä&"),
            "date_on%3A2026-02-28%20amount%3A1.5%20%C3%A4%26"
        );
    }
}
