//! Opening the connection, schema create/reset, and explicit write batches.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Error, Registry, Result, SUPPORTED_SCHEMA_VERSION};

impl Registry {
    /// Open (creating if needed) the registry database at `path`.
    pub fn open(path: &Path) -> Result<Registry> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = rusqlite::Connection::open(path)?;
        // #278: WAL + NORMAL take the per-file fsync out of the write path.
        // Best effort: network shares / read-only filesystems can refuse WAL,
        // in which case SQLite's default rollback journal still works.
        // #278: NORMAL drops one of the two fsyncs left per batch.
        // #280: PERSIST keeps the rollback journal file instead of deleting
        // it after every batch COMMIT — WAL was rejected because a read-only
        // agent open creates -wal/-shm (#106), while PERSIST leaves only the
        // same -journal file that a read-only open never touches.
        let _ = conn.execute_batch("PRAGMA journal_mode=PERSIST;");
        let _ = conn.execute_batch("PRAGMA synchronous=NORMAL;");
        Self::migrate(&conn)?;
        Ok(Registry {
            conn,
            path: path.to_path_buf(),
            in_batch: AtomicBool::new(false),
        })
    }

    /// Create the only schema this build reads and writes (v4). A pre-refactor
    /// database is not migrated: it is recreated empty so the app re-indexes
    /// from disk (old data compatibility was dropped on 2026-12-19).
    pub(super) fn migrate(conn: &rusqlite::Connection) -> Result<()> {
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version >= SUPPORTED_SCHEMA_VERSION {
            return Ok(());
        }
        if version > 0 {
            conn.execute_batch(
                "DROP TABLE IF EXISTS files;
                DROP TABLE IF EXISTS unsupported_ext;
                DROP TABLE IF EXISTS unsupported_file;",
            )?;
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS files (
                path TEXT PRIMARY KEY NOT NULL,
                ext TEXT NOT NULL,
                category TEXT NOT NULL,
                mtime_i64 INTEGER NOT NULL,
                size INTEGER NOT NULL,
                indexed_at INTEGER,
                status TEXT NOT NULL DEFAULT 'indexed',
                fail_reason TEXT,
                fail_detail TEXT,
                failed_at INTEGER,
                no_text_layer INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS unsupported_ext (
                ext TEXT PRIMARY KEY NOT NULL,
                count INTEGER NOT NULL,
                last_seen INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS unsupported_file (
                ext TEXT NOT NULL,
                path TEXT PRIMARY KEY NOT NULL,
                size INTEGER NOT NULL,
                mtime INTEGER NOT NULL,
                seen_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS unsupported_file_by_ext
                ON unsupported_file(ext);
            PRAGMA user_version = 4;",
        )?;
        Ok(())
    }

    /// #278: open one explicit transaction for a batch of writes. All
    /// `Registry` writes run on `self.conn`, so once this is open they join
    /// the transaction without any per-call change. Idempotent.
    pub fn begin_batch(&self) -> Result<()> {
        if self.in_batch.load(Ordering::Relaxed) {
            return Ok(());
        }
        self.conn.execute_batch("BEGIN")?;
        self.in_batch.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Commit the open batch. Idempotent when none is open.
    pub fn commit_batch(&self) -> Result<()> {
        if !self.in_batch.load(Ordering::Relaxed) {
            return Ok(());
        }
        self.conn.execute_batch("COMMIT")?;
        self.in_batch.store(false, Ordering::Relaxed);
        Ok(())
    }

    /// Discard the open batch. Idempotent when none is open.
    pub fn rollback_batch(&self) -> Result<()> {
        if !self.in_batch.load(Ordering::Relaxed) {
            return Ok(());
        }
        self.conn.execute_batch("ROLLBACK")?;
        self.in_batch.store(false, Ordering::Relaxed);
        Ok(())
    }

    pub fn in_batch(&self) -> bool {
        self.in_batch.load(Ordering::Relaxed)
    }

    /// The database file this handle owns (#280).
    pub fn db_path(&self) -> &Path {
        &self.path
    }

    /// Observed journal mode. #280 uses PERSIST (not WAL): WAL makes a
    /// read-only agent open create -wal/-shm sidecars, violating #106's
    /// unchanged-data-dir contract; PERSIST's -journal file is not touched
    /// by a read-only open.
    pub fn journal_mode(&self) -> Result<String> {
        self.conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .map_err(Error::from)
    }
}
