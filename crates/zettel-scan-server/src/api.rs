//! The HTTP API under `/api`, every route authenticated by the bearer token (docs/server.md).

use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{
        HeaderValue, StatusCode,
        header::{AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE},
    },
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use image::ImageFormat;
use jiff::Timestamp;
use serde_json::json;
use zettel_scan_core::backends::ReceiptEdits;

use crate::{
    service::{Service, ServiceError},
    store::ReceiptId,
};

/// The largest photo taken, in bytes: a phone's full-size photo, with room to spare.
const MAX_UPLOAD: usize = 32 * 1024 * 1024;

/// The secret a client authenticates with: at least [`ApiToken::MIN_LEN`] characters.
pub struct ApiToken(String);

impl ApiToken {
    pub const MIN_LEN: usize = 16;

    /// `token` if it is long enough.
    pub fn new(token: String) -> Option<Self> {
        (token.chars().count() >= Self::MIN_LEN).then_some(ApiToken(token))
    }

    /// Whether `given` is the token, compared in a time that does not tell how much of it is.
    fn matches(&self, given: &str) -> bool {
        let token = self.0.as_bytes();
        let given = given.as_bytes();
        given.len() == token.len()
            && given
                .iter()
                .zip(token)
                .fold(0, |differ, (a, b)| differ | (a ^ b))
                == 0
    }
}

/// The API's routes, serving `service` to clients with `token`.
pub fn router(service: Arc<Service>, token: ApiToken) -> Router {
    let api = Router::new()
        .route(
            "/receipts",
            get(list)
                .post(upload)
                .layer(DefaultBodyLimit::max(MAX_UPLOAD)),
        )
        .route("/receipts/{id}", get(receipt))
        .route("/receipts/{id}/photo", get(photo))
        .route("/receipts/{id}/edits", put(edit))
        .route("/receipts/{id}/book", post(book))
        .route("/receipts/{id}/retry", post(retry))
        .route_layer(middleware::from_fn_with_state(
            Arc::new(token),
            authenticate,
        ))
        .with_state(service);
    Router::new().nest("/api", api)
}

async fn authenticate(
    State(token): State<Arc<ApiToken>>,
    request: Request,
    next: Next,
) -> Response {
    let given = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if given.is_some_and(|given| token.matches(given)) {
        return next.run(request).await;
    }
    let mut response = ApiError::new(
        StatusCode::UNAUTHORIZED,
        "the bearer token is missing or wrong",
    )
    .into_response();
    response
        .headers_mut()
        .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    response
}

/// An error as the API answers it: its status and `{"error": message}`.
#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        ApiError {
            status,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

impl From<ServiceError> for ApiError {
    fn from(error: ServiceError) -> Self {
        let status = match &error {
            ServiceError::NotFound(_) => StatusCode::NOT_FOUND,
            ServiceError::Conflict { .. } | ServiceError::NoUpdate(_) => StatusCode::CONFLICT,
            ServiceError::NotBookable(_) => StatusCode::UNPROCESSABLE_ENTITY,
            ServiceError::Backend(_) => StatusCode::BAD_GATEWAY,
            ServiceError::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError::new(status, error.to_string())
    }
}

/// Runs `f` of the service on a thread that may block (files, the backend).
async fn blocking<T: Send + 'static>(
    service: Arc<Service>,
    f: impl FnOnce(&Service) -> Result<T, ServiceError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(move || f(&service))
        .await
        .map_err(|error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(ApiError::from)
}

/// The receipt id of a path; an id of no receipt's shape is of no receipt.
fn receipt_id(id: &str) -> Result<ReceiptId, ApiError> {
    ReceiptId::parse(id)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, format!("there is no receipt {id}")))
}

async fn upload(State(service): State<Arc<Service>>, body: Bytes) -> Result<Response, ApiError> {
    match image::guess_format(&body) {
        Ok(ImageFormat::Jpeg | ImageFormat::Png) => {}
        _ => {
            return Err(ApiError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "the body is no JPEG or PNG image",
            ));
        }
    }
    let now = Timestamp::now();
    let receipt = blocking(service, move |service| service.upload(&body, now)).await?;
    Ok((StatusCode::ACCEPTED, Json(receipt)).into_response())
}

async fn list(State(service): State<Arc<Service>>) -> Result<Response, ApiError> {
    let receipts = blocking(service, Service::list).await?;
    Ok(Json(receipts).into_response())
}

async fn receipt(
    State(service): State<Arc<Service>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = receipt_id(&id)?;
    let receipt = blocking(service, move |service| service.get(&id)).await?;
    Ok(Json(receipt).into_response())
}

async fn photo(
    State(service): State<Arc<Service>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = receipt_id(&id)?;
    let photo = blocking(service, move |service| service.photo(&id)).await?;
    let content_type = match image::guess_format(&photo) {
        Ok(ImageFormat::Png) => "image/png",
        _ => "image/jpeg",
    };
    Ok(([(CONTENT_TYPE, content_type)], photo).into_response())
}

async fn edit(
    State(service): State<Arc<Service>>,
    Path(id): Path<String>,
    Json(edits): Json<ReceiptEdits>,
) -> Result<Response, ApiError> {
    let id = receipt_id(&id)?;
    let receipt = blocking(service, move |service| service.edit(&id, edits)).await?;
    Ok(Json(receipt).into_response())
}

async fn book(
    State(service): State<Arc<Service>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = receipt_id(&id)?;
    let receipt = blocking(service, move |service| service.book(&id)).await?;
    Ok(Json(receipt).into_response())
}

async fn retry(
    State(service): State<Arc<Service>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = receipt_id(&id)?;
    let receipt = blocking(service, move |service| service.retry(&id)).await?;
    Ok(Json(receipt).into_response())
}

#[cfg(test)]
mod tests;
