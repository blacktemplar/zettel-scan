//! Descriptions of HTTP requests the core wants made: the caller does the I/O and hands the
//! responses back to the module that made the request.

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
