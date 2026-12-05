//! Schema migrations, tracked in SQLite's `user_version`.
//!
//! Each entry runs once, in order, inside its own transaction. Never edit or
//! reorder a released entry; append a new one.

use anyhow::{Context, Result, bail};
use rusqlite::Connection;

const MIGRATIONS: &[&str] = &[
    // 1: projects and the change log.
    r#"
    CREATE TABLE projects (
        id              TEXT PRIMARY KEY,
        path            TEXT NOT NULL,
        display_name    TEXT NOT NULL,
        kind            TEXT NOT NULL DEFAULT 'single_repo',
        repo_origin_url TEXT NOT NULL DEFAULT '',
        -- Explicit session prefix; empty means derived from the id.
        session_prefix  TEXT NOT NULL DEFAULT '',
        registered_at   TEXT NOT NULL,
        -- Set when the project is removed. Rows are kept: a project's history
        -- outlives its registration, and its session prefix stays reserved.
        archived_at     TEXT
    );

    CREATE TABLE change_log (
        seq         INTEGER PRIMARY KEY AUTOINCREMENT,
        project_id  TEXT NOT NULL DEFAULT '',
        session_id  TEXT,
        event_type  TEXT NOT NULL,
        payload     TEXT NOT NULL,
        created_at  TEXT NOT NULL
    );
    "#,
];

/// The schema version this build writes.
pub const LATEST: i64 = MIGRATIONS.len() as i64;

pub fn run(conn: &mut Connection) -> Result<()> {
    let current: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .context("read schema version")?;
    if current > LATEST {
        bail!(
            "the database has schema version {current}, but this aors only knows up to {LATEST}; \
             it was written by a newer aors"
        );
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let version = index as i64 + 1;
        let tx = conn.transaction().context("begin migration")?;
        tx.execute_batch(sql)
            .with_context(|| format!("apply migration {version}"))?;
        tx.pragma_update(None, "user_version", version)
            .context("record schema version")?;
        tx.commit()
            .with_context(|| format!("commit migration {version}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_a_fresh_database_and_is_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        run(&mut conn).unwrap();
        run(&mut conn).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, LATEST);
    }

    #[test]
    fn refuses_a_newer_schema() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", LATEST + 1)
            .unwrap();
        let err = run(&mut conn).unwrap_err();
        assert!(err.to_string().contains("newer aors"), "{err}");
    }
}
