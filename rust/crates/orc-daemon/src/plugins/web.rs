//! Requests the plugins make to servers the user names.
//!
//! A request may carry the user's token, so it only ever goes to the address
//! it was made for: redirects are not followed, and errors never show more of
//! a request than the server's name.

use std::error::Error as _;
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::header::HeaderMap;
use reqwest::{Client, RequestBuilder, StatusCode, redirect};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(30);
/// The most of an answer that is read.
const MAX_BYTES: usize = 8 * 1024 * 1024;

pub struct Answered {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub fn client() -> Result<&'static Client, String> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .redirect(redirect::Policy::none())
                .timeout(TIMEOUT)
                .user_agent("orc")
                .build()
                .map_err(|e| format!("Could not set up requests: {}", why(e)))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// A server's address as the user gave it: `https://` unless it says
/// otherwise, and nothing that could hide where it leads.
pub fn address(text: &str) -> Result<Url, String> {
    let text = text.trim();
    let full = if text.contains("://") {
        text.to_string()
    } else {
        format!("https://{text}")
    };
    let bad = || format!("{text:?} is not a web address such as https://example.org.");
    let url = Url::parse(&full).map_err(|_| bad())?;
    if !matches!(url.scheme(), "https" | "http") || url.host_str().is_none() {
        return Err(bad());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Leave the name and password out of the address.".into());
    }
    Ok(url)
}

/// Sends a request and reads the whole answer.
pub async fn send(request: RequestBuilder) -> Result<Answered, String> {
    let mut response = request.send().await.map_err(why)?;
    let (status, headers) = (response.status(), response.headers().clone());
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(why)? {
        if body.len() + chunk.len() > MAX_BYTES {
            return Err("The server's answer is too long to read.".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Answered {
        status,
        headers,
        body,
    })
}

fn why(error: reqwest::Error) -> String {
    let host = error.url().and_then(|u| u.host_str().map(str::to_string));
    let host = host.unwrap_or_else(|| "the server".into());
    if error.is_timeout() {
        return format!("{host} did not answer in time.");
    }
    let error = error.without_url();
    // The innermost cause is the one that says something.
    let mut cause = error.to_string();
    let mut next = error.source();
    while let Some(inner) = next {
        cause = inner.to_string();
        next = inner.source();
    }
    format!("Could not talk to {host}: {cause}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_says_where_it_leads() {
        let ok = |text: &str| address(text).unwrap().to_string();
        assert_eq!(ok("codeberg.org"), "https://codeberg.org/");
        assert_eq!(ok(" http://nas:3000/git "), "http://nas:3000/git");
        for bad in ["", "ftp://x", "https://me:pw@x.org", "file:///etc", "a b"] {
            assert!(address(bad).is_err(), "{bad}");
        }
    }
}
