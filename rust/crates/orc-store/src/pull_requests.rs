//! The pull requests attached to a chat. Use inside [`crate::Store::write`] /
//! [`crate::Store::read`].
//!
//! What the code host says about one is kept as the JSON the daemon made of
//! it, so this table does not change with each host or fact added.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};

use crate::{format_time, parse_time};

/// How a pull request came to be attached.
pub mod source {
    /// orc found it by the chat's branch.
    pub const BRANCH: &str = "branch";
    /// The user attached it.
    pub const MANUAL: &str = "manual";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedPullRequest {
    /// Its page; names it within the chat.
    pub url: String,
    pub provider: String,
    /// See [`source`].
    pub source: String,
    /// What the host last said (JSON), and when.
    pub summary: String,
    pub observed_at: DateTime<Utc>,
}

/// The chat's attached pull requests, in the order they were attached.
pub fn list(conn: &Connection, session_id: &str) -> Result<Vec<AttachedPullRequest>> {
    let mut stmt = conn.prepare(
        "SELECT url, provider, source, summary, observed_at FROM session_pull_requests
         WHERE session_id = ?1 AND detached_at IS NULL ORDER BY attached_at, rowid",
    )?;
    let rows = stmt.query_map([session_id], |row| {
        Ok(AttachedPullRequest {
            url: row.get(0)?,
            provider: row.get(1)?,
            source: row.get(2)?,
            summary: row.get(3)?,
            observed_at: parse_time(&row.get::<_, String>(4)?)?,
        })
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list attached pull requests")
}

/// The link and summary of every pull request the chat has or had attached.
pub fn known(conn: &Connection, session_id: &str) -> Result<Vec<(String, String)>> {
    let mut stmt =
        conn.prepare("SELECT url, summary FROM session_pull_requests WHERE session_id = ?1")?;
    let rows = stmt.query_map([session_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list known pull requests")
}

/// Attaches a pull request the user named, also one detached before.
pub fn attach(conn: &Connection, session_id: &str, pr: &AttachedPullRequest) -> Result<()> {
    insert(
        conn,
        session_id,
        pr,
        "attached_at = CASE WHEN detached_at IS NULL THEN attached_at ELSE excluded.attached_at END,
         source = CASE WHEN detached_at IS NULL THEN source ELSE excluded.source END,
         detached_at = NULL",
    )
}

/// Attaches a pull request found by its branch. One the user detached stays
/// detached.
pub fn attach_found(conn: &Connection, session_id: &str, pr: &AttachedPullRequest) -> Result<()> {
    insert(conn, session_id, pr, "detached_at = detached_at")
}

fn insert(conn: &Connection, session_id: &str, pr: &AttachedPullRequest, also: &str) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO session_pull_requests
                 (session_id, url, provider, source, summary, observed_at, attached_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
             ON CONFLICT (session_id, url) DO UPDATE SET
                 summary = excluded.summary, observed_at = excluded.observed_at, {also}"
        ),
        params![
            session_id,
            pr.url,
            pr.provider,
            pr.source,
            pr.summary,
            format_time(pr.observed_at),
        ],
    )
    .context("attach pull request")?;
    Ok(())
}

/// Records what the host now says about an attached pull request.
pub fn observe(
    conn: &Connection,
    session_id: &str,
    url: &str,
    summary: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE session_pull_requests SET summary = ?3, observed_at = ?4
         WHERE session_id = ?1 AND url = ?2",
        params![session_id, url, summary, format_time(now)],
    )
    .context("update attached pull request")?;
    Ok(())
}

/// Detaches a pull request. Returns whether it was attached.
pub fn detach(conn: &Connection, session_id: &str, url: &str, now: DateTime<Utc>) -> Result<bool> {
    let changed = conn
        .execute(
            "UPDATE session_pull_requests SET detached_at = ?3
             WHERE session_id = ?1 AND url = ?2 AND detached_at IS NULL",
            params![session_id, url, format_time(now)],
        )
        .context("detach pull request")?;
    Ok(changed > 0)
}
