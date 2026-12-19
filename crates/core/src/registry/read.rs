//! Read-only view over one meta.db connection (ReadHalf) and the
//! Registry forwarding methods that lend it.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use super::{
    Error, FailReason, FileRecord, FileStatus, Registry, Result, UnsupportedExt, UnsupportedFile,
    COLUMNS, SUPPORTED_SCHEMA_VERSION,
};

/// A read-only view over one `meta.db` connection — the query half of
/// [`Registry`] (票 #147).
///
/// Every read the failure panel, the coverage report and the agent surface
/// share lives here exactly once, so `row_to_record` (including the
/// `fail_reason` decoding) and the [`COLUMNS`] list cannot drift between a
/// writable handle and a read-only one.
///
/// It normally borrows the writable handle's connection ([`Registry::reader`]);
/// [`ReadHalf::open_read_only`] is the owning constructor the read-only agent
/// surface uses, where no writable [`Registry`] may exist.
pub struct ReadHalf<'a> {
    conn: Conn<'a>,
}

/// Borrowed-or-owned connection behind a [`ReadHalf`].
///
/// The agent's zero-write contract needs a half over an *existing* file opened
/// with `SQLITE_OPEN_READ_ONLY`, so the half either borrows a writable
/// handle's connection or owns the one it opened itself.
enum Conn<'a> {
    Borrowed(&'a Connection),
    Owned(Box<Connection>),
}

impl std::ops::Deref for Conn<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        match self {
            Conn::Borrowed(conn) => conn,
            Conn::Owned(conn) => conn,
        }
    }
}

impl<'a> ReadHalf<'a> {
    /// Borrow `conn` as a read view.
    pub fn new(conn: &'a Connection) -> ReadHalf<'a> {
        ReadHalf {
            conn: Conn::Borrowed(conn),
        }
    }

    /// Open an existing `meta.db` **read-only**: no `create_dir_all`, no
    /// schema write, `SQLITE_OPEN_READ_ONLY` — SQLite itself rejects a write.
    /// A schema older than [`SUPPORTED_SCHEMA_VERSION`] is refused because
    /// only the desktop app may rebuild it.
    pub fn open_read_only(path: &Path) -> Result<ReadHalf<'static>> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let half = ReadHalf {
            conn: Conn::Owned(Box::new(conn)),
        };
        let version = half.schema_version()?;
        if version < SUPPORTED_SCHEMA_VERSION {
            return Err(Error::SchemaTooOld {
                found: version,
                expected: SUPPORTED_SCHEMA_VERSION,
            });
        }
        Ok(half)
    }

    /// Borrow this half again — lets an owning `ReadHalf<'static>` lend a
    /// shorter view.
    pub fn reborrow(&self) -> ReadHalf<'_> {
        ReadHalf::new(self.conn())
    }

    fn conn(&self) -> &Connection {
        &self.conn
    }

    fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileRecord> {
        let status_key: String = row.get(6)?;
        let fail_reason: Option<String> = row.get(7)?;
        let fail_detail: Option<String> = row.get(8)?;
        let status = match status_key.as_str() {
            "failed" => FileStatus::Failed(FailReason::from_db(
                fail_reason.as_deref().unwrap_or("parse"),
            )),
            _ => FileStatus::Indexed,
        };
        Ok(FileRecord {
            path: row.get(0)?,
            ext: row.get(1)?,
            category: row.get(2)?,
            mtime_i64: row.get(3)?,
            size: row.get(4)?,
            indexed_at: row.get(5)?,
            status,
            fail_detail,
            failed_at: row.get(9)?,
            no_text_layer: row.get::<_, i64>(10)? != 0,
        })
    }

    fn collect(&self, sql: &str) -> Result<Vec<FileRecord>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], Self::row_to_record)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Look up a single record by path.
    pub fn get(&self, path: &str) -> Result<Option<FileRecord>> {
        match self.conn.query_row(
            &format!("SELECT {COLUMNS} FROM files WHERE path = ?1"),
            [path],
            Self::row_to_record,
        ) {
            Ok(record) => Ok(Some(record)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// All records, ordered by path.
    pub fn list(&self) -> Result<Vec<FileRecord>> {
        self.collect(&format!("SELECT {COLUMNS} FROM files ORDER BY path ASC"))
    }

    /// Rows whose extraction failed, ordered by path — the failure report
    /// panel reads exactly this (票 #41: failures must be visible, not silent).
    pub fn list_failed(&self) -> Result<Vec<FileRecord>> {
        self.collect(&format!(
            "SELECT {COLUMNS} FROM files WHERE status = 'failed' ORDER BY path ASC"
        ))
    }

    /// One path-ordered window of failed rows — the failure ledger the panel
    /// and the agent both read (票 #41/#98).
    pub fn failed_files(&self, offset: usize, limit: usize) -> Result<Vec<FileRecord>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM files WHERE status = 'failed' ORDER BY path ASC LIMIT ?1 OFFSET ?2"
        ))?;
        let limit_i = limit as i64;
        let offset_i = offset as i64;
        let rows = stmt.query_map(rusqlite::params![limit_i, offset_i], Self::row_to_record)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// How many rows the registry holds in total.
    pub fn count_files(&self) -> Result<usize> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    /// Files per `category` key, key-ordered — the `stats` breakdown.
    pub fn count_by_category(&self) -> Result<Vec<(String, usize)>> {
        let mut stmt = self.conn.prepare(
            "SELECT category, COUNT(*) FROM files GROUP BY category ORDER BY category ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// How many rows are currently in a failed state — the number the status
    /// bar shows without shipping every row to the UI.
    pub fn count_failed(&self) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM files WHERE status = 'failed'",
            [],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    /// Failed rows per `fail_reason` key, key-ordered (#129): the panel's
    /// per-group headline numbers, exact even when the row list is capped.
    /// A row written before the column existed reads as `parse`, matching
    /// [`FailReason::from_db`]'s fallback.
    pub fn count_failed_by_reason(&self) -> Result<Vec<(String, usize)>> {
        let mut stmt = self.conn.prepare(
            "SELECT COALESCE(fail_reason, 'parse'), COUNT(*) FROM files
             WHERE status = 'failed' GROUP BY 1 ORDER BY 1 ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// One path-ordered window of failed rows whose reason is any of `keys`
    /// (#129) — the drilldown behind a failure-ledger group of the 未索引文件
    /// panel. A NULL `fail_reason` (a pre-#41 row) reads as `'parse'`, exactly
    /// like [`FailReason::from_db`], so legacy rows never fall out of the
    /// parse group.
    pub fn failed_files_in_reasons(
        &self,
        keys: &[&str],
        offset: usize,
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        let placeholders = keys
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 3))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT {COLUMNS} FROM files
             WHERE status = 'failed'
               AND COALESCE(fail_reason, 'parse') IN ({placeholders})
             ORDER BY path ASC LIMIT ?1 OFFSET ?2"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let limit_i = limit as i64;
        let offset_i = offset as i64;
        let mut params: Vec<&dyn rusqlite::ToSql> = vec![&limit_i, &offset_i];
        for key in keys.iter() {
            params.push(key);
        }
        let rows = stmt.query_map(params.as_slice(), Self::row_to_record)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// The per-extension rollup, biggest first, ties broken by extension so the
    /// panel's order is stable across reloads.
    pub fn list_unsupported_exts(&self) -> Result<Vec<UnsupportedExt>> {
        let mut stmt = self
            .conn
            .prepare("SELECT ext, count, last_seen FROM unsupported_ext ORDER BY count DESC, ext ASC")?;
        let rows = stmt.query_map([], |r| {
            Ok(UnsupportedExt {
                ext: r.get(0)?,
                count: r.get::<_, i64>(1)? as usize,
                last_seen: r.get(2)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// One path-ordered window of the files behind `ext`, path-ordered — the drilldown
    /// under a clicked row of [`Registry::list_unsupported_exts`].
    pub fn unsupported_files(
        &self,
        ext: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<UnsupportedFile>> {
        self.collect_unsupported(
            "SELECT ext, path, size, mtime, seen_at FROM unsupported_file
             WHERE ext = ?1 ORDER BY path ASC LIMIT ?2 OFFSET ?3",
            rusqlite::params![ext, limit as i64, offset as i64],
        )
    }

    /// One path-ordered window of the files behind *any* of `exts` (#129) —
    /// the drilldown behind a coverage-ledger group of the 未索引文件 panel,
    /// whose extensions are decided by `UnindexedGroup::for_ext`, not by one
    /// rollup row. An empty extension list yields an empty window.
    pub fn unsupported_files_in_exts(
        &self,
        exts: &[&str],
        offset: usize,
        limit: usize,
    ) -> Result<Vec<UnsupportedFile>> {
        if exts.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = exts
            .iter()
            .enumerate()
            .map(|(i, _)| format!("?{}", i + 3))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT ext, path, size, mtime, seen_at FROM unsupported_file
             WHERE ext IN ({placeholders}) ORDER BY path ASC LIMIT ?1 OFFSET ?2"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let limit_i = limit as i64;
        let offset_i = offset as i64;
        let mut params: Vec<&dyn rusqlite::ToSql> = vec![&limit_i, &offset_i];
        for ext in exts.iter() {
            params.push(ext);
        }
        let rows = stmt.query_map(params.as_slice(), |r| {
            Ok(UnsupportedFile {
                ext: r.get(0)?,
                path: r.get(1)?,
                size: r.get(2)?,
                mtime: r.get(3)?,
                seen_at: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Every unsupported file, path-ordered. The CSV export uses this so its row
    /// count matches the aggregate it is derived from without paging through
    /// the UI.
    pub fn list_unsupported_files(&self) -> Result<Vec<UnsupportedFile>> {
        self.collect_unsupported(
            "SELECT ext, path, size, mtime, seen_at FROM unsupported_file ORDER BY path ASC",
            [],
        )
    }

    fn collect_unsupported<P: rusqlite::Params>(
        &self,
        sql: &str,
        params: P,
    ) -> Result<Vec<UnsupportedFile>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params, |r| {
            Ok(UnsupportedFile {
                ext: r.get(0)?,
                path: r.get(1)?,
                size: r.get(2)?,
                mtime: r.get(3)?,
                seen_at: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// #299: how many indexed rows carry the scanned-PDF signal. Used by the
    /// image group's read-time derivation; the count always equals the
    /// drilldown from list_no_text_layer_files.
    pub fn count_no_text_layer(&self) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM files WHERE no_text_layer = 1",
            [],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    /// #299: path-ordered scanned-PDF rows behind the image group. These live
    /// only in files (never in the coverage ledger), so the two ledgers stay
    /// disjoint and the panel can merge them without double-counting.
    pub fn list_no_text_layer_files(&self) -> Result<Vec<FileRecord>> {
        self.collect(&format!(
            "SELECT {COLUMNS} FROM files WHERE no_text_layer = 1 ORDER BY path ASC"
        ))
    }

    /// How many files the coverage report holds in total.
    pub fn count_unsupported_files(&self) -> Result<usize> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM unsupported_file", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    /// Applied schema version (`PRAGMA user_version`).
    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }
}

pub trait ReadView {
    fn reader(&self) -> ReadHalf<'_>;
}

impl ReadView for Registry {
    fn reader(&self) -> ReadHalf<'_> {
        Registry::reader(self)
    }
}

impl ReadView for ReadHalf<'_> {
    fn reader(&self) -> ReadHalf<'_> {
        self.reborrow()
    }
}

impl Registry {
    /// A read view over this handle: no migration, no write path.
    pub fn reader(&self) -> ReadHalf<'_> {
        ReadHalf::new(&self.conn)
    }

    /// See [`ReadHalf::get`].
    pub fn get(&self, path: &str) -> Result<Option<FileRecord>> {
        self.reader().get(path)
    }

    /// See [`ReadHalf::list`].
    pub fn list(&self) -> Result<Vec<FileRecord>> {
        self.reader().list()
    }

    /// See [`ReadHalf::list_failed`].
    pub fn list_failed(&self) -> Result<Vec<FileRecord>> {
        self.reader().list_failed()
    }

    /// See [`ReadHalf::failed_files`].
    pub fn failed_files(&self, offset: usize, limit: usize) -> Result<Vec<FileRecord>> {
        self.reader().failed_files(offset, limit)
    }

    /// See [`ReadHalf::count_files`].
    pub fn count_files(&self) -> Result<usize> {
        self.reader().count_files()
    }

    /// See [`ReadHalf::count_failed`].
    pub fn count_failed(&self) -> Result<usize> {
        self.reader().count_failed()
    }

    /// See [`ReadHalf::count_failed_by_reason`].
    pub fn count_failed_by_reason(&self) -> Result<Vec<(String, usize)>> {
        self.reader().count_failed_by_reason()
    }

    /// See [`ReadHalf::failed_files_in_reasons`].
    pub fn failed_files_in_reasons(
        &self,
        keys: &[&str],
        offset: usize,
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        self.reader().failed_files_in_reasons(keys, offset, limit)
    }

    /// See [`ReadHalf::count_by_category`].
    pub fn count_by_category(&self) -> Result<Vec<(String, usize)>> {
        self.reader().count_by_category()
    }

    /// See [`ReadHalf::list_unsupported_exts`].
    pub fn list_unsupported_exts(&self) -> Result<Vec<UnsupportedExt>> {
        self.reader().list_unsupported_exts()
    }

    /// See [`ReadHalf::unsupported_files`].
    pub fn unsupported_files(
        &self,
        ext: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<UnsupportedFile>> {
        self.reader().unsupported_files(ext, offset, limit)
    }

    /// See [`ReadHalf::unsupported_files_in_exts`].
    pub fn unsupported_files_in_exts(
        &self,
        exts: &[&str],
        offset: usize,
        limit: usize,
    ) -> Result<Vec<UnsupportedFile>> {
        self.reader().unsupported_files_in_exts(exts, offset, limit)
    }

    /// See [`ReadHalf::list_unsupported_files`].
    pub fn list_unsupported_files(&self) -> Result<Vec<UnsupportedFile>> {
        self.reader().list_unsupported_files()
    }

    /// See [`ReadHalf::count_unsupported_files`].
    pub fn count_unsupported_files(&self) -> Result<usize> {
        self.reader().count_unsupported_files()
    }

    /// See [`ReadHalf::count_no_text_layer`].
    pub fn count_no_text_layer(&self) -> Result<usize> {
        self.reader().count_no_text_layer()
    }

    /// See [`ReadHalf::list_no_text_layer_files`].
    pub fn list_no_text_layer_files(&self) -> Result<Vec<FileRecord>> {
        self.reader().list_no_text_layer_files()
    }

    /// See [`ReadHalf::schema_version`].
    pub fn schema_version(&self) -> Result<i64> {
        self.reader().schema_version()
    }
}
