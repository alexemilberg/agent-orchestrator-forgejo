//! Per-device API tokens. Use inside [`crate::Store::write`] /
//! [`crate::Store::read`].
//!
//! Only a hash of each token is stored (the daemon computes it); the token
//! itself is shown once when it is created. Revoking a token deletes its row.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::{format_time, parse_time};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceToken {
    pub id: String,
    /// What the user called the device ("laptop"); unique.
    pub name: String,
    pub created_at: DateTime<Utc>,
    /// When a request last presented the token, to the minute or so.
    pub last_used_at: Option<DateTime<Utc>>,
}

/// Why a token could not be created.
#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error("a device token named {0:?} already exists")]
    NameTaken(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

const COLUMNS: &str = "id, name, created_at, last_used_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<DeviceToken> {
    let last_used: Option<String> = row.get(3)?;
    Ok(DeviceToken {
        id: row.get(0)?,
        name: row.get(1)?,
        created_at: parse_time(&row.get::<_, String>(2)?)?,
        last_used_at: last_used.as_deref().map(parse_time).transpose()?,
    })
}

pub fn insert(
    conn: &Connection,
    id: &str,
    name: &str,
    token_hash: &str,
    now: DateTime<Utc>,
) -> std::result::Result<DeviceToken, CreateError> {
    let taken: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM device_tokens WHERE name = ?1)",
            params![name],
            |row| row.get(0),
        )
        .context("look up device token name")?;
    if taken {
        return Err(CreateError::NameTaken(name.to_string()));
    }
    conn.execute(
        "INSERT INTO device_tokens (id, name, token_hash, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![id, name, token_hash, format_time(now)],
    )
    .context("insert device token")?;
    Ok(DeviceToken {
        id: id.to_string(),
        name: name.to_string(),
        created_at: now,
        last_used_at: None,
    })
}

/// Every token, oldest first.
pub fn list(conn: &Connection) -> Result<Vec<DeviceToken>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM device_tokens ORDER BY created_at, name"
        ))
        .context("prepare device token list")?;
    let rows = stmt
        .query_map([], from_row)
        .context("list device tokens")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("read device tokens")?;
    Ok(rows)
}

/// Whether any token exists.
pub fn any(conn: &Connection) -> Result<bool> {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM device_tokens)", [], |row| {
        row.get(0)
    })
    .context("count device tokens")
}

/// The token with this hash, if there is one.
pub fn find_by_hash(conn: &Connection, token_hash: &str) -> Result<Option<DeviceToken>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM device_tokens WHERE token_hash = ?1"),
        params![token_hash],
        from_row,
    )
    .optional()
    .context("look up device token")
}

/// Records a use of the token.
pub fn touch(conn: &Connection, id: &str, now: DateTime<Utc>) -> Result<()> {
    conn.execute(
        "UPDATE device_tokens SET last_used_at = ?2 WHERE id = ?1",
        params![id, format_time(now)],
    )
    .context("record device token use")?;
    Ok(())
}

/// Deletes the token with this name (or id). Returns it, or `None` if there
/// was none.
pub fn delete(conn: &Connection, name_or_id: &str) -> Result<Option<DeviceToken>> {
    let found = conn
        .query_row(
            &format!(
                "SELECT {COLUMNS} FROM device_tokens WHERE name = ?1 OR id = ?1 \
                 ORDER BY name = ?1 DESC LIMIT 1"
            ),
            params![name_or_id],
            from_row,
        )
        .optional()
        .context("look up device token")?;
    if let Some(token) = &found {
        conn.execute("DELETE FROM device_tokens WHERE id = ?1", params![token.id])
            .context("delete device token")?;
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    async fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    #[tokio::test]
    async fn create_find_touch_list_delete() {
        let store = store().await;
        let now = Utc::now();
        let (created, _) = store
            .write(move |conn| {
                Ok((
                    insert(conn, "t1", "laptop", "hash-1", now).map_err(anyhow::Error::from)?,
                    vec![],
                ))
            })
            .await
            .unwrap();
        assert_eq!(created.name, "laptop");
        assert_eq!(created.last_used_at, None);

        let found = store
            .read(|conn| find_by_hash(conn, "hash-1"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.id, "t1");
        assert!(
            store
                .read(|conn| find_by_hash(conn, "other"))
                .await
                .unwrap()
                .is_none()
        );

        store
            .write(move |conn| Ok((touch(conn, "t1", now)?, vec![])))
            .await
            .unwrap();
        let listed = store.read(list).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].last_used_at.is_some());
        assert!(store.read(any).await.unwrap());

        let deleted = store
            .write(|conn| Ok((delete(conn, "laptop")?, vec![])))
            .await
            .unwrap()
            .0;
        assert_eq!(deleted.map(|t| t.id), Some("t1".to_string()));
        assert!(!store.read(any).await.unwrap());
        let again = store
            .write(|conn| Ok((delete(conn, "laptop")?, vec![])))
            .await
            .unwrap()
            .0;
        assert!(again.is_none());
    }

    #[tokio::test]
    async fn names_are_unique() {
        let store = store().await;
        let now = Utc::now();
        store
            .write(move |conn| {
                Ok((
                    insert(conn, "t1", "laptop", "hash-1", now).map_err(anyhow::Error::from)?,
                    vec![],
                ))
            })
            .await
            .unwrap();
        let err = store
            .read(move |conn| {
                Ok(insert(conn, "t2", "laptop", "hash-2", now)
                    .err()
                    .map(|e| e.to_string()))
            })
            .await
            .unwrap();
        assert_eq!(
            err.as_deref(),
            Some("a device token named \"laptop\" already exists")
        );
    }

    #[tokio::test]
    async fn delete_by_id() {
        let store = store().await;
        let now = Utc::now();
        store
            .write(move |conn| {
                Ok((
                    insert(conn, "t1", "desktop", "hash-1", now).map_err(anyhow::Error::from)?,
                    vec![],
                ))
            })
            .await
            .unwrap();
        let deleted = store
            .write(|conn| Ok((delete(conn, "t1")?, vec![])))
            .await
            .unwrap()
            .0;
        assert_eq!(deleted.map(|t| t.name), Some("desktop".to_string()));
    }
}
