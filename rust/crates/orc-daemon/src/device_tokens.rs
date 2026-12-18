//! Device tokens: one bearer token per computer that reaches a daemon on
//! another machine, made, listed and revoked with `orcd token`.
//!
//! - A token is `orc_` and 64 hex characters (256 random bits); the prefix
//!   lets secret scanners recognise one.
//! - Only its SHA-256 is stored. With that much randomness a plain hash is
//!   enough: there is nothing to guess, so no slow password hash is needed,
//!   and looking a token up by its hash reveals nothing through timing.
//! - Revoking deletes the row; the next request with that token is refused.
//!   An event stream already open keeps running until it reconnects.
//! - The `orcd token` commands open the database directly, so they work
//!   whether the daemon is running or not; the daemon reads the table on
//!   every request that does not carry its own token.

use std::time::Duration;

use anyhow::{Result, bail};
use chrono::Utc;
use orc_store::Store;
use orc_store::device_tokens::{self, CreateError};
use sha2::{Digest, Sha256};

pub use orc_store::device_tokens::DeviceToken;

/// What every device token starts with.
pub const PREFIX: &str = "orc_";

/// Longest device name, in characters.
pub const MAX_NAME_LEN: usize = 64;

/// A use is recorded at most this often per token, so a busy client does not
/// write to the database on every request.
const TOUCH_EVERY: Duration = Duration::from_secs(60);

fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn check_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("a device token needs a name, such as the computer's");
    }
    if name.chars().count() > MAX_NAME_LEN {
        bail!("a device token name is at most {MAX_NAME_LEN} characters");
    }
    if name.chars().any(char::is_control) {
        bail!("a device token name cannot contain control characters");
    }
    Ok(name.to_string())
}

/// Makes a token for the device `name`. Returns it with the token itself,
/// which is not stored and cannot be shown again.
pub async fn create(store: &Store, name: &str) -> Result<(DeviceToken, String)> {
    let name = check_name(name)?;
    let token = format!("{PREFIX}{}", crate::auth::generate_token()?);
    let token_hash = hash(&token);
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now();
    let (record, _) = store
        .write(move |conn| {
            match device_tokens::insert(conn, &id, &name, &token_hash, now) {
                Ok(record) => Ok((record, vec![])),
                Err(CreateError::NameTaken(name)) => {
                    bail!("a device token named {name:?} already exists; revoke it first or pick another name")
                }
                Err(CreateError::Other(err)) => Err(err),
            }
        })
        .await?;
    Ok((record, token))
}

/// Every device token, oldest first.
pub async fn list(store: &Store) -> Result<Vec<DeviceToken>> {
    store.read(device_tokens::list).await
}

/// Whether any device token exists.
pub async fn any(store: &Store) -> Result<bool> {
    store.read(device_tokens::any).await
}

/// Revokes the token named (or with the id) `name_or_id`; `None` if there is none.
pub async fn revoke(store: &Store, name_or_id: &str) -> Result<Option<DeviceToken>> {
    let key = name_or_id.trim().to_string();
    Ok(store
        .write(move |conn| Ok((device_tokens::delete(conn, &key)?, vec![])))
        .await?
        .0)
}

/// Whether `presented` is a device token, recording its use.
pub async fn verify(store: &Store, presented: &str) -> Result<bool> {
    if !presented.starts_with(PREFIX) {
        return Ok(false);
    }
    let token_hash = hash(presented);
    let Some(found) = store
        .read(move |conn| device_tokens::find_by_hash(conn, &token_hash))
        .await?
    else {
        return Ok(false);
    };
    let now = Utc::now();
    let stale = found
        .last_used_at
        .is_none_or(|at| (now - at).to_std().is_ok_and(|since| since >= TOUCH_EVERY));
    if stale {
        let id = found.id;
        if let Err(err) = store
            .write(move |conn| Ok((device_tokens::touch(conn, &id, now)?, vec![])))
            .await
        {
            tracing::warn!(error = %format!("{err:#}"), "could not record a device token's use");
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_created_token_verifies_until_revoked() {
        let store = Store::open_in_memory().unwrap();
        let (record, token) = create(&store, "  laptop ").await.unwrap();
        assert_eq!(record.name, "laptop");
        assert!(token.starts_with(PREFIX));
        assert_eq!(token.len(), PREFIX.len() + 64);

        assert!(verify(&store, &token).await.unwrap());
        assert!(!verify(&store, &format!("{token}x")).await.unwrap());
        assert!(!verify(&store, "not-a-device-token").await.unwrap());
        let listed = list(&store).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].last_used_at.is_some(), "the use is recorded");

        let revoked = revoke(&store, "laptop").await.unwrap();
        assert_eq!(revoked.map(|t| t.id), Some(record.id));
        assert!(!verify(&store, &token).await.unwrap());
        assert!(revoke(&store, "laptop").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn the_token_itself_is_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("orc.db");
        let store = Store::open(&db).unwrap();
        let (_, token) = create(&store, "desktop").await.unwrap();
        drop(store);
        let bytes = std::fs::read(&db).unwrap();
        let wal = std::fs::read(dir.path().join("orc.db-wal")).unwrap_or_default();
        let needle = token.as_bytes();
        for data in [&bytes, &wal] {
            assert!(!data.windows(needle.len()).any(|w| w == needle));
        }
    }

    #[tokio::test]
    async fn names_are_checked() {
        let store = Store::open_in_memory().unwrap();
        assert!(create(&store, "   ").await.is_err());
        assert!(create(&store, &"x".repeat(MAX_NAME_LEN + 1)).await.is_err());
        assert!(create(&store, "a\nb").await.is_err());
        create(&store, "laptop").await.unwrap();
        let err = create(&store, "laptop").await.unwrap_err().to_string();
        assert!(err.contains("already exists"), "{err}");
    }
}
