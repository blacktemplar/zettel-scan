//! Descriptions of HTTP requests the core wants made, and the responses it reads: the caller
//! does the I/O.

use serde_json::Value;

/// An HTTP method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// An HTTP request for the caller to send.
#[derive(Debug, Clone, PartialEq)]
pub struct HttpRequest {
    pub method: Method,
    /// The absolute URL.
    pub url: String,
    /// Headers besides `Content-Type`, which a JSON body implies.
    pub headers: Vec<(String, String)>,
    /// Sent as `application/json` if present.
    pub body: Option<Value>,
}

/// The response to an [`HttpRequest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}
