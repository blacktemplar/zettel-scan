use axum::{
    body::Body,
    http::{Method, Request},
};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use super::*;
use crate::test_support::{self, Setup};

const TOKEN: &str = "0123456789abcdef";

/// The start of a JPEG file, all its format is told by.
const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0";

/// Builds a request to the API: by default a `GET` of `path` with the token.
struct RequestBuilder {
    method: Method,
    path: String,
    token: Option<String>,
    body: Vec<u8>,
}

impl RequestBuilder {
    fn get(path: &str) -> Self {
        RequestBuilder {
            method: Method::GET,
            path: path.to_owned(),
            token: Some(TOKEN.to_owned()),
            body: Vec::new(),
        }
    }

    fn post(path: &str) -> Self {
        RequestBuilder {
            method: Method::POST,
            ..Self::get(path)
        }
    }

    fn token(mut self, token: Option<&str>) -> Self {
        self.token = token.map(str::to_owned);
        self
    }

    fn body(mut self, body: &[u8]) -> Self {
        self.body = body.to_vec();
        self
    }

    /// Sends the request to `router`: the response's status and JSON (`Null` if none).
    fn send(self, router: &Router) -> (StatusCode, Value) {
        let mut request = Request::builder().method(self.method).uri(self.path);
        if let Some(token) = self.token {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        let request = request.body(Body::from(self.body)).unwrap();
        // A runtime per request: the service's blocking HTTP clients stay outside of it.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let response = router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let json = serde_json::from_slice(&body).unwrap_or(Value::Null);
            (status, json)
        })
    }
}

/// The API of a service as [`Setup`] builds it, with the token [`TOKEN`]; the service's
/// directory lasts as long as the test.
fn router(setup: Setup) -> (Router, Test) {
    let test_support::Test { dir, service, .. } = setup.build();
    let service = Arc::new(service);
    let token = ApiToken::new(TOKEN.to_owned()).unwrap();
    (
        super::router(Arc::clone(&service), token),
        Test { dir, service },
    )
}

/// What the test keeps of the service: its directory, and itself, dropped outside a runtime.
struct Test {
    #[expect(dead_code, reason = "kept for its drop")]
    dir: tempfile::TempDir,
    #[expect(dead_code, reason = "kept for its drop")]
    service: Arc<Service>,
}

#[test]
fn refuses_a_request_without_the_token() {
    let (router, _test) = router(Setup::new());

    for token in [None, Some("0123456789abcdeX"), Some("short")] {
        let (status, json) = RequestBuilder::get("/api/receipts")
            .token(token)
            .send(&router);

        assert_eq!(status, StatusCode::UNAUTHORIZED, "{token:?}");
        assert_eq!(json["error"], "the bearer token is missing or wrong");
    }
}

#[test]
fn takes_a_photo_and_lists_it_as_queued() {
    let (router, _test) = router(Setup::new());

    let (status, receipt) = RequestBuilder::post("/api/receipts")
        .body(JPEG)
        .send(&router);
    let (_, list) = RequestBuilder::get("/api/receipts").send(&router);

    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(receipt["state"], "queued");
    assert_eq!(list[0]["id"], receipt["id"]);
    assert_eq!(list[0]["state"], "queued");
}

#[test]
fn takes_a_photo_larger_than_axums_default_limit() {
    let (router, _test) = router(Setup::new());
    let mut photo = JPEG.to_vec();
    photo.resize(8 * 1024 * 1024, 0);

    let (status, _) = RequestBuilder::post("/api/receipts")
        .body(&photo)
        .send(&router);

    assert_eq!(status, StatusCode::ACCEPTED);
}

#[test]
fn refuses_an_upload_that_is_no_image() {
    let (router, _test) = router(Setup::new());

    let (status, _) = RequestBuilder::post("/api/receipts")
        .body(b"%PDF-1.7")
        .send(&router);

    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[test]
fn knows_no_receipt_of_an_unknown_id() {
    let (router, _test) = router(Setup::new());

    for path in [
        "/api/receipts/20270115T080000.000Z",
        "/api/receipts/..%2Fetc",
    ] {
        let (status, _) = RequestBuilder::get(path).send(&router);

        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[test]
fn refuses_to_book_a_receipt_not_yet_read() {
    let (router, _test) = router(Setup::new());
    let (_, receipt) = RequestBuilder::post("/api/receipts")
        .body(JPEG)
        .send(&router);
    let id = receipt["id"].as_str().unwrap();

    let (status, json) = RequestBuilder::post(&format!("/api/receipts/{id}/book")).send(&router);

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        json["error"],
        "the receipt is queued, so it cannot be booked"
    );
}

#[test]
fn compares_tokens_whole() {
    let token = ApiToken::new(TOKEN.to_owned()).unwrap();

    assert!(token.matches(TOKEN));
    assert!(!token.matches(&TOKEN[..15]));
    assert!(!token.matches(&format!("{TOKEN}0")));
    assert!(ApiToken::new("too short".to_owned()).is_none());
}
