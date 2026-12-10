//! JSON error bodies in the Go daemon's shape
//! (`backend/internal/httpd/envelope`): `{error, code, message, requestId}`,
//! plus `details` when there are any. Clients written against the Go API can
//! read Rust errors unchanged.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    #[serde(skip)]
    pub status: StatusCode,
    /// Broad error class, e.g. `unauthorized`, `not_found`.
    pub error: &'static str,
    /// Stable machine-readable code, e.g. `ROUTE_NOT_FOUND`.
    pub code: &'static str,
    pub message: String,
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Map<String, Value>>,
}

impl ApiError {
    pub fn new(
        status: StatusCode,
        error: &'static str,
        code: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            error,
            code,
            message: message.into(),
            request_id: uuid::Uuid::new_v4().to_string(),
            details: None,
        }
    }

    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "UNAUTHORIZED",
            "a valid bearer token is required",
        )
    }

    pub fn browser_origin() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "ORIGIN_NOT_ALLOWED",
            "browser requests are not accepted",
        )
    }

    pub fn route_not_found() -> Self {
        Self::not_found("ROUTE_NOT_FOUND", "no such route")
    }

    // The Go daemon's kinds (`httpd/envelope.httpStatus`): status and wire word.

    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", code, message)
    }

    pub fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", code, message)
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "conflict", code, message)
    }

    pub fn internal(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", code, message)
    }

    /// An internal error whose cause is logged, never sent to the client.
    pub fn internal_cause(code: &'static str, message: &str, cause: &anyhow::Error) -> Self {
        tracing::error!(code, error = %format!("{cause:#}"), "{message}");
        Self::internal(code, message.to_string())
    }

    /// The body of a request that is not valid JSON for the endpoint.
    pub fn invalid_json(err: &serde_json::Error) -> Self {
        Self::bad_request("INVALID_JSON", format!("Request body is invalid: {err}"))
    }

    /// Adds `details`, e.g. `json!({"existingProjectId": "x"})`. Non-objects are ignored.
    pub fn with_details(mut self, details: Value) -> Self {
        if let Value::Object(map) = details {
            self.details = Some(map);
        }
        self
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self)).into_response()
    }
}
