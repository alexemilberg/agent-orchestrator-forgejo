//! Access control for `/api/v1/*`.
//!
//! By default the daemon listens on loopback only, but anything on the
//! machine can reach loopback, including web pages in the user's browser
//! (CSRF, DNS rebinding). Two rules close that:
//!
//! 1. A request carrying an `Origin` header comes from a browser page and is
//!    refused. The desktop app calls the daemon from its main process, which
//!    sends no `Origin`; the renderer never talks to the daemon directly.
//! 2. Every request must carry `Authorization: Bearer <token>`. The token is
//!    either the daemon's own, minted per start (or handed in by the desktop
//!    app that spawned it) and stored only in the run file, or a device token
//!    made with `orcd token create`, for computers that reach a daemon on
//!    another machine (see [`crate::device_tokens`]).

use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, ORIGIN};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use orc_store::Store;

use crate::envelope::ApiError;

/// The environment variable `orcd serve` reads its token from. Never passed
/// on to the processes the daemon starts (see [`orc_acp::TOKEN_ENV`]).
pub use orc_acp::TOKEN_ENV;

/// Bytes of randomness in a generated token (hex-encoded to twice as many chars).
const TOKEN_BYTES: usize = 32;

/// Shortest token accepted from the environment.
pub const MIN_TOKEN_LEN: usize = 32;

/// A fresh random bearer token.
pub fn generate_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|err| anyhow::anyhow!("generate token: {err}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Middleware state: the daemon's own token, and the store that holds the
/// device tokens.
#[derive(Clone)]
pub struct Auth {
    pub token: std::sync::Arc<str>,
    pub store: Store,
}

pub async fn require_token(State(auth): State<Auth>, req: Request, next: Next) -> Response {
    if req.headers().contains_key(ORIGIN) {
        return ApiError::browser_origin().into_response();
    }
    let presented = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let Some(presented) = presented else {
        return ApiError::unauthorized().into_response();
    };
    if constant_time_eq(presented.as_bytes(), auth.token.as_bytes()) {
        return next.run(req).await;
    }
    match crate::device_tokens::verify(&auth.store, presented).await {
        Ok(true) => next.run(req).await,
        Ok(false) => ApiError::unauthorized().into_response(),
        Err(err) => {
            tracing::warn!(error = %format!("{err:#}"), "could not check a device token");
            ApiError::unauthorized().into_response()
        }
    }
}

/// Compares without an early exit on the first differing byte, so response
/// timing does not reveal how much of a guessed token was right.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_tokens_are_long_unique_hex() {
        let a = generate_token().unwrap();
        let b = generate_token().unwrap();
        assert_eq!(a.len(), TOKEN_BYTES * 2);
        assert!(a.len() >= MIN_TOKEN_LEN);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn constant_time_eq_matches_eq() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(constant_time_eq(b"", b""));
    }
}
