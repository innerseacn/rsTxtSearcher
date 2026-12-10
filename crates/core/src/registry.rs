use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{Connection, OpenFlags};

/// A file known to the index registry (meta.db).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    /// Absolute path (string form, used as primary key)
    pub path: String,
    /// Lowercase extension without the dot (`""` for none)
    pub ext: String,
    /// Category key: text|code|word|sheet|slides|pdf|email|archive|other
    pub category: String,
    /// Last modification time, unix seconds
    pub mtime_i64: i64,
    /// File size in bytes
    pub size: i64,
    /// When the content was last indexed, unix seconds; `None` = registered but not indexed yet
    pub indexed_at: Option<i64>,
    /// Indexed, or a recorded extraction failure (nothing was written to the
    /// index for a failed row).
    pub status: FileStatus,
    /// Parser message behind a `Failed(Parse)` row; `None` for every other status.
    pub fail_detail: Option<String>,
    /// When the failure was recorded, unix seconds. `None` on an indexed row —
    /// and on failure rows written before this column existed (票 #98), which
    /// the panel renders as unknown rather than inventing a date for.
    pub failed_at: Option<i64>,
    /// #299: a scanned PDF (pages + no text layer + image resources). Kept on
    /// the indexed files row — never in the coverage ledger — so the file name
    /// stays searchable while the 未索引文件 panel can still show it in the
    /// image group. Only PDF rows may set this; every other format is 0.
    pub no_text_layer: bool,
}

/// One extension the scanner keeps meeting and cannot extract, rolled up
/// (`票 #98`: the whitelist outside used to disappear silently, so a user had no
/// way to learn which formats were never indexed). `count` is the number of
/// [`UnsupportedFile`]s carrying `ext`; it is kept in step by
/// [`Registry::record_unsupported`] / [`Registry::remove_unsupported`] and can
/// be rebuilt from the file table with
/// [`Registry::recompute_unsupported_counts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedExt {
    /// Lowercase extension without the dot; `""` for an extensionless file.
    pub ext: String,
    pub count: usize,
    /// Unix seconds of the most recent sighting of this extension.
    pub last_seen: i64,
}

/// One file the scanner skipped for having no extractor (票 #98). Distinct from
/// a `Failed` row in every way that matters: no reason, no parser message, no
/// retry — and the two ledgers never hold the same path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedFile {
    pub ext: String,
    /// Same key spelling as `files.path` (the configured root spelling, #84).
    pub path: String,
    pub size: i64,
    /// File modification time, unix seconds — the file's own stamp, unlike
    /// `seen_at`.
    pub mtime: i64,
    /// When the scanner last saw it, unix seconds.
    pub seen_at: i64,
}

/// Why an extraction failed. Mirrors the `ExtractError` variants that are
/// worth remembering: a guard rejection or a broken container will still be
/// there on the next pass, so the row is recorded and only retried when the
/// file's signature (mtime+size) changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailReason {
    /// Declined by a format guard (size ceiling) before/while reading.
    TooLarge,
    /// Extraction exceeded its wall-clock budget.
    Timeout,
    /// The bytes are not a well-formed instance of the container.
    Parse,
    /// The container is intact but password-protected (#129): the bytes are
    /// fine and the format is supported, the only missing piece is a key the
    /// user holds. Still a `files` row (the failure ledger), because the file
    /// has a supported format and could be indexed once unlocked.
    Encrypted,
}

impl FailReason {
    /// The meta.db key (`files.fail_reason`).
    pub fn as_str(&self) -> &'static str {
        match self {
            FailReason::TooLarge => "too_large",
            FailReason::Timeout => "timeout",
            FailReason::Parse => "parse",
            FailReason::Encrypted => "encrypted",
        }
    }

    /// Inverse of [`FailReason::as_str`]; unknown keys read as `Parse`
    /// (the most conservative "this file is broken" reading).
    pub fn from_db(key: &str) -> FailReason {
        match key {
            "too_large" => FailReason::TooLarge,
            "timeout" => FailReason::Timeout,
            "encrypted" => FailReason::Encrypted,
            _ => FailReason::Parse,
        }
    }
}

/// State of a registry row: content in the index, or a recorded failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Indexed,
    Failed(FailReason),
}

impl FileStatus {
    pub fn is_failed(&self) -> bool {
        matches!(self, FileStatus::Failed(_))
    }
}

#[derive(Debug)]
pub enum Error {
    Sql(rusqlite::Error),
    Io(std::io::Error),
    /// A read-only open found a database older than
    /// [`SUPPORTED_SCHEMA_VERSION`]. Only the desktop app migrates, so the
    /// read half refuses instead of writing (票 #147).
    SchemaTooOld { found: i64, expected: i64 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Sql(e) => write!(f, "sql: {e}"),
            Error::Io(e) => write!(f, "io: {e}"),
            Error::SchemaTooOld { found, expected } => write!(
                f,
                "registry schema version {found} is older than {expected}; open the app once to migrate it"
            ),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Sql(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Schema version this crate writes **and** the read half understands
/// (`unsupported_ext` / `unsupported_file` + `files.failed_at` from 票 #98,
/// plus `files.no_text_layer` from #299).
/// A read-only open refuses anything older; it never migrates.
pub const SUPPORTED_SCHEMA_VERSION: i64 = 4;

/// Column order shared by `row_to_record` and every SELECT in this module —
/// one list so a new column cannot be added to one query and forgotten in another.
const COLUMNS: &str =
    "path, ext, category, mtime_i64, size, indexed_at, status, fail_reason, fail_detail, failed_at, no_text_layer";
pub struct Registry {
    conn: rusqlite::Connection,
    /// #280: the db path, so the scanner can keep its own journal sidecars
    /// out of the coverage ledger when the data dir sits under a scan root.
    path: PathBuf,
    /// #278: whether an explicit `BEGIN ... COMMIT` batch is open on `conn`.
    /// The flag lives here (not in `Scanner`) so every write path can ask
    /// without the borrow-only `rusqlite::Transaction` self-reference.
    in_batch: AtomicBool,
}

impl Registry {
    /// Open (creating if needed) the registry database at `path`, running migrations.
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

    fn migrate(conn: &rusqlite::Connection) -> Result<()> {
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version < 1 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS files (
                    path TEXT PRIMARY KEY NOT NULL,
                    ext TEXT NOT NULL,
                    category TEXT NOT NULL,
                    mtime_i64 INTEGER NOT NULL,
                    size INTEGER NOT NULL,
                    indexed_at INTEGER
                );
                PRAGMA user_version = 1;",
            )?;
        }
        if version < 2 {
            // failure bookkeeping (票 #41): status + why + parser message.
            // Rows written before this migration read as Indexed via the
            // column default, so no backfill is needed.
            conn.execute_batch(
                "ALTER TABLE files ADD COLUMN status TEXT NOT NULL DEFAULT 'indexed';
                ALTER TABLE files ADD COLUMN fail_reason TEXT;
                ALTER TABLE files ADD COLUMN fail_detail TEXT;
                PRAGMA user_version = 2;",
            )?;
        }
        if version < 3 {
            // 票 #98: the coverage report. `unsupported_file` is the source of
            // truth (one row per path, rewritten on every sighting);
            // `unsupported_ext` is its per-extension rollup, kept in step by
            // record/remove and rebuildable. `files.failed_at` leaves existing
            // failure rows NULL — they predate the column, and inventing a date
            // for them would be a lie the UI cannot label as unknown.
            conn.execute_batch(
                "ALTER TABLE files ADD COLUMN failed_at INTEGER;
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
                PRAGMA user_version = 3;",
            )?;
        }
        if version < 4 {
            // #299 (定案 A′): a read-only derived signal for scanned PDFs.
            // The file stays in files (name searchable, empty body) and is NOT
            // written to unsupported_file/unsupported_ext, so the two ledgers
            // remain disjoint. Existing rows default to 0 — no backfill and no
            // re-index needed.
            conn.execute_batch(
                "ALTER TABLE files ADD COLUMN no_text_layer INTEGER NOT NULL DEFAULT 0;
                PRAGMA user_version = 4;",
            )?;
        }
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

    /// Insert or replace the record keyed by `path`.
    pub fn upsert(&self, record: &FileRecord) -> Result<()> {
        // #299 write-point invariant: only a PDF row may carry the signal.
        assert!(
            !record.no_text_layer || record.ext.eq_ignore_ascii_case("pdf"),
            "no_text_layer is only valid on a pdf row (got ext={})",
            record.ext
        );
        let (status_key, reason_key) = match record.status {
            FileStatus::Indexed => ("indexed", None),
            FileStatus::Failed(reason) => ("failed", Some(reason.as_str())),
        };
        self.conn.execute(
            "INSERT INTO files(path, ext, category, mtime_i64, size, indexed_at, status, fail_reason, fail_detail, failed_at, no_text_layer)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(path) DO UPDATE SET
               ext = excluded.ext,
               category = excluded.category,
               mtime_i64 = excluded.mtime_i64,
               size = excluded.size,
               indexed_at = excluded.indexed_at,
               status = excluded.status,
               fail_reason = excluded.fail_reason,
               fail_detail = excluded.fail_detail,
               failed_at = excluded.failed_at,
               no_text_layer = excluded.no_text_layer",
            rusqlite::params![
                record.path,
                record.ext,
                record.category,
                record.mtime_i64,
                record.size,
                record.indexed_at,
                status_key,
                reason_key,
                record.fail_detail,
                record.failed_at,
                record.no_text_layer as i64
            ],
        )?;
        Ok(())
    }

    /// Delete one record; returns whether a row was removed.
    pub fn remove(&self, path: &str) -> Result<bool> {
        let n = self.conn.execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(n > 0)
    }

    /// Record that the scanner met a file it has no extractor for (票 #98).
    ///
    /// Idempotent per path: a second sighting of the same file only moves
    /// `seen_at` and `size`, it must not inflate the rollup — otherwise the
    /// aggregate and the drilldown would disagree on a rescan that changed
    /// nothing, and the panel's headline number would be a lie. A file whose
    /// extension changed (only reachable when an old build wrote it) moves its
    /// vote from the old extension to the new one.
    pub fn record_unsupported(&self, file: &UnsupportedFile) -> Result<()> {
        let previous: Option<String> = self
            .conn
            .query_row(
                "SELECT ext FROM unsupported_file WHERE path = ?1",
                [&file.path],
                |r| r.get(0),
            )
            .ok();
        self.conn.execute(
            "INSERT INTO unsupported_file(ext, path, size, mtime, seen_at)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET
               ext = excluded.ext,
               size = excluded.size,
               mtime = excluded.mtime,
               seen_at = excluded.seen_at",
            rusqlite::params![file.ext, file.path, file.size, file.mtime, file.seen_at],
        )?;
        if previous.as_deref() != Some(file.ext.as_str()) {
            // only a path we have not seen (or one that changed extension)
            // changes the rollup
            if let Some(old) = previous.as_deref() {
                self.adjust_ext(old, -1)?;
            }
            self.adjust_ext(&file.ext, 1)?;
        }
        self.conn.execute(
            "UPDATE unsupported_ext SET last_seen = MAX(last_seen, ?2) WHERE ext = ?1",
            rusqlite::params![file.ext, file.seen_at],
        )?;
        Ok(())
    }

    /// One vote for `ext` in the rollup (creating the row on first sight).
    fn adjust_ext(&self, ext: &str, delta: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO unsupported_ext(ext, count, last_seen) VALUES(?1, 0, 0)
             ON CONFLICT(ext) DO NOTHING",
            [ext],
        )?;
        self.conn.execute(
            "UPDATE unsupported_ext SET count = MAX(0, count + ?2) WHERE ext = ?1",
            rusqlite::params![ext, delta],
        )?;
        self.conn.execute("DELETE FROM unsupported_ext WHERE ext = ?1 AND count = 0", [ext])?;
        Ok(())
    }

    /// Forget a file from the coverage report; returns the extension it was
    /// filed under, or `None` when it was not recorded.
    ///
    /// The rollup is *recomputed* from the file table rather than decremented,
    /// so repeated removals, a sweep that already deleted the row, and a
    /// file that was counted under another extension all leave the aggregate
    /// equal to the drilldown.
    pub fn remove_unsupported(&self, path: &str) -> Result<Option<String>> {
        let ext: Option<String> = self
            .conn
            .query_row(
                "SELECT ext FROM unsupported_file WHERE path = ?1",
                [path],
                |r| r.get(0),
            )
            .ok();
        self.conn
            .execute("DELETE FROM unsupported_file WHERE path = ?1", [path])?;
        if let Some(ext) = &ext {
            self.recompute_ext_count(ext)?;
        }
        Ok(ext)
    }

    fn recompute_ext_count(&self, ext: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE unsupported_ext
             SET count = (SELECT COUNT(*) FROM unsupported_file WHERE ext = unsupported_ext.ext)
             WHERE ext = ?1",
            [ext],
        )?;
        self.conn
            .execute("DELETE FROM unsupported_ext WHERE ext = ?1 AND count = 0", [ext])?;
        Ok(())
    }

    /// Rebuild every rollup count from the file table — the belt to
    /// [`Registry::record_unsupported`]'s braces: one statement per extension,
    /// called after a deletion sweep so a long-lived database cannot drift
    /// away from the drilldown it is supposed to summarize.
    pub fn recompute_unsupported_counts(&self) -> Result<()> {
        self.conn.execute(
            "UPDATE unsupported_ext
             SET count = (SELECT COUNT(*) FROM unsupported_file WHERE ext = unsupported_ext.ext)",
            [],
        )?;
        self.conn
            .execute("DELETE FROM unsupported_ext WHERE count = 0", [])?;
        Ok(())
    }

    // ---- read half (票 #147) ----
    //
    // The queries live on [`ReadHalf`], so the read-only agent surface runs the
    // same SQL and the same `row_to_record` decoding as this writable handle.
    // The delegations below keep the existing call sites (service, IPC) as they
    // are; new code should take a [`ReadHalf`] instead of widening `Registry`.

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
    /// migration ladder, `SQLITE_OPEN_READ_ONLY` — SQLite itself rejects a
    /// write. A schema older than [`SUPPORTED_SCHEMA_VERSION`] is refused
    /// instead of migrated, because only the desktop app migrates it.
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

/// Anything that can lend a [`ReadHalf`]: the writable [`Registry`] and a
/// borrowed half itself.
///
/// Read-only consumers ([`crate::unindexed`]) take this instead of
/// `&Registry`, so the service (writable handle) and the agent (read-only
/// half) run the same grouping code without either one owning a second copy of
/// the queries (票 #147).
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_db(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("rstxt-registry-{}-{tag}.db", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    fn sample(path: &str) -> FileRecord {
        FileRecord {
            path: path.to_string(),
            ext: "md".into(),
            category: "text".into(),
            mtime_i64: 1_700_000_000,
            size: 4096,
            indexed_at: None,
            status: FileStatus::Indexed,
            fail_detail: None,
            failed_at: None,
            no_text_layer: false,
        }
    }

    /// #299: the flag round-trips through upsert, the read half, and the two
    /// derived queries, and an upsert back to false clears it.
    #[test]
    fn no_text_layer_roundtrips_and_can_be_cleared() {
        let p = temp_db("no-text-layer");
        let reg = Registry::open(&p).unwrap();
        let mut scan = sample("/a/scanned.pdf");
        scan.ext = "pdf".into();
        scan.category = "pdf".into();
        scan.no_text_layer = true;
        reg.upsert(&scan).unwrap();

        assert_eq!(reg.get(&scan.path).unwrap(), Some(scan.clone()));
        assert_eq!(reg.count_no_text_layer().unwrap(), 1);
        assert_eq!(reg.list_no_text_layer_files().unwrap(), vec![scan.clone()]);
        assert_eq!(reg.schema_version().unwrap(), 4);

        scan.no_text_layer = false;
        reg.upsert(&scan).unwrap();
        assert_eq!(reg.count_no_text_layer().unwrap(), 0);
        assert!(reg.list_no_text_layer_files().unwrap().is_empty());
        let _ = std::fs::remove_file(&p);
    }

    /// #299 write-point invariant: only a PDF row may carry the signal.
    #[test]
    #[should_panic(expected = "no_text_layer is only valid on a pdf row")]
    fn no_text_layer_on_a_non_pdf_is_rejected() {
        let p = temp_db("bad-flag");
        let reg = Registry::open(&p).unwrap();
        let mut bad = sample("/a/notes.md");
        bad.no_text_layer = true;
        reg.upsert(&bad).unwrap();
    }

    /// #299 migration 3 -> 4: an existing database keeps every row and the
    /// new column defaults to 0 — no backfill, no re-index, no data loss.
    #[test]
    fn migration_from_version_3_defaults_the_flag_without_touching_rows() {
        let p = temp_db("v3-migration");
        {
            let conn = rusqlite::Connection::open(&p).unwrap();
            conn.execute_batch(
                "CREATE TABLE files (
                    path TEXT PRIMARY KEY NOT NULL,
                    ext TEXT NOT NULL,
                    category TEXT NOT NULL,
                    mtime_i64 INTEGER NOT NULL,
                    size INTEGER NOT NULL,
                    indexed_at INTEGER,
                    status TEXT NOT NULL DEFAULT 'indexed',
                    fail_reason TEXT,
                    fail_detail TEXT,
                    failed_at INTEGER
                 );
                 INSERT INTO files(path, ext, category, mtime_i64, size, indexed_at)
                 VALUES('/old/notes.md', 'md', 'text', 100, 20, 50);
                 PRAGMA user_version = 3;",
            )
            .unwrap();
        }
        let reg = Registry::open(&p).unwrap();
        assert_eq!(reg.schema_version().unwrap(), 4);
        let old = reg.get("/old/notes.md").unwrap().expect("row survived migration");
        assert!(!old.no_text_layer, "legacy rows default to 0");
        assert_eq!(old.size, 20);
        assert_eq!(reg.count_no_text_layer().unwrap(), 0);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn open_creates_parent_dirs_and_is_idempotent() {
        let p = std::env::temp_dir()
            .join(format!("rstxt-nested-{}", std::process::id()))
            .join("sub")
            .join("meta.db");
        let _ = std::fs::remove_dir_all(p.parent().unwrap().parent().unwrap());

        let r1 = Registry::open(&p).unwrap();
        assert_eq!(r1.schema_version().unwrap(), 4);
        drop(r1);

        let r2 = Registry::open(&p).unwrap();
        assert_eq!(r2.schema_version().unwrap(), 4);
        assert_eq!(r2.list().unwrap().len(), 0);

        let _ = std::fs::remove_dir_all(p.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn upsert_and_get_roundtrip() {
        let p = temp_db("roundtrip");
        let reg = Registry::open(&p).unwrap();
        let rec = sample("/Users/demo/notes/readme.md");
        reg.upsert(&rec).unwrap();
        assert_eq!(reg.get(&rec.path).unwrap(), Some(rec));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn upsert_updates_in_place() {
        let p = temp_db("update");
        let reg = Registry::open(&p).unwrap();
        let rec = sample("/a/b.txt");
        reg.upsert(&rec).unwrap();
        let mut newer = rec.clone();
        newer.mtime_i64 += 60;
        newer.size = 5000;
        newer.indexed_at = Some(1_700_000_100);
        reg.upsert(&newer).unwrap();
        assert_eq!(reg.get("/a/b.txt").unwrap(), Some(newer));
        assert_eq!(reg.list().unwrap().len(), 1, "upsert must not duplicate");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn list_is_sorted_by_path() {
        let p = temp_db("list");
        let reg = Registry::open(&p).unwrap();
        for path in ["/z/last.txt", "/a/first.txt", "/m/mid.txt"] {
            reg.upsert(&sample(path)).unwrap();
        }
        let paths: Vec<String> = reg.list().unwrap().into_iter().map(|r| r.path).collect();
        assert_eq!(paths, vec!["/a/first.txt", "/m/mid.txt", "/z/last.txt"]);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn remove_deletes_and_reports() {
        let p = temp_db("remove");
        let reg = Registry::open(&p).unwrap();
        let rec = sample("/gone.txt");
        reg.upsert(&rec).unwrap();
        assert!(reg.remove("/gone.txt").unwrap());
        assert_eq!(reg.get("/gone.txt").unwrap(), None);
        assert!(!reg.remove("/gone.txt").unwrap(), "second remove reports false");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn empty_ext_and_category_are_preserved() {
        let p = temp_db("empty-ext");
        let reg = Registry::open(&p).unwrap();
        let mut rec = sample("/Makefile");
        rec.ext = String::new();
        rec.category = "other".into();
        reg.upsert(&rec).unwrap();
        assert_eq!(reg.get("/Makefile").unwrap(), Some(rec));
        let _ = std::fs::remove_file(&p);

    }
    #[test]
    fn fail_reason_keys_roundtrip() {
        for r in [FailReason::TooLarge, FailReason::Timeout, FailReason::Parse] {
            assert_eq!(FailReason::from_db(r.as_str()), r);
        }
        assert_eq!(FailReason::from_db("too_large"), FailReason::TooLarge);
        assert_eq!(FailReason::from_db("timeout"), FailReason::Timeout);
        assert_eq!(FailReason::from_db("parse"), FailReason::Parse);
        // #129: encryption is its own key, and it survives the round trip —
        // a fallback to `Parse` here would silently re-merge the two groups.
        assert_eq!(FailReason::Encrypted.as_str(), "encrypted");
        assert_eq!(FailReason::from_db("encrypted"), FailReason::Encrypted);
        // unknown / missing keys must not invent a success
        assert_eq!(FailReason::from_db("nonsense"), FailReason::Parse);
        assert!(FileStatus::Failed(FailReason::Timeout).is_failed());
        assert!(!FileStatus::Indexed.is_failed());
    }

    #[test]
    fn failed_files_in_reasons_pages_a_group_and_reads_legacy_nulls_as_parse() {
        let p = temp_db("failed-by-group");
        let reg = Registry::open(&p).unwrap();
        let mut legacy = sample("/a/legacy.pdf");
        legacy.status = FileStatus::Failed(FailReason::Parse);
        for (path, status) in [
            ("/a/locked.doc", FileStatus::Failed(FailReason::Encrypted)),
            ("/a/broken.pdf", FileStatus::Failed(FailReason::Parse)),
            ("/a/huge.pdf", FileStatus::Failed(FailReason::TooLarge)),
        ] {
            let mut rec = sample(path);
            rec.status = status;
            reg.upsert(&rec).unwrap();
        }
        // a row written before `fail_reason` existed: NULL in the column, the
        // shape every pre-#41 failure row has
        reg.conn
            .execute(
                "INSERT INTO files(path, ext, category, mtime_i64, size, indexed_at, status, fail_reason, fail_detail, failed_at)
                 VALUES('/a/legacy.pdf','pdf','pdf',1700000000,4096,NULL,'failed',NULL,NULL,1700000001)",
                [],
            )
            .unwrap();
        drop(legacy);

        let parse_group: Vec<String> = reg
            .failed_files_in_reasons(&["parse", "too_large", "timeout"], 0, 100)
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
        assert_eq!(
            parse_group,
            vec!["/a/broken.pdf", "/a/huge.pdf", "/a/legacy.pdf"],
            "path-ordered; a NULL reason rides with the parse group"
        );
        let encrypted: Vec<String> = reg
            .failed_files_in_reasons(&["encrypted"], 0, 100)
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
        assert_eq!(encrypted, vec!["/a/locked.doc"]);
        // paging partitions the same set
        let paged: Vec<String> = (0..2)
            .flat_map(|page| {
                reg.failed_files_in_reasons(&["parse", "too_large", "timeout"], page * 2, 2)
                    .unwrap()
                    .into_iter()
                    .map(|r| r.path)
            })
            .collect();
        assert_eq!(paged.len(), 3, "two pages of two hold three rows");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn unsupported_files_in_exts_unions_rolls_up_and_pages() {
        let p = temp_db("unsupported-in-exts");
        let reg = Registry::open(&p).unwrap();
        for (i, (path, ext)) in [
            ("/a/one.rtf", "rtf"),
            ("/a/two.rtf", "rtf"),
            ("/b/pic.png", "png"),
        ]
        .into_iter()
        .enumerate()
        {
            reg.record_unsupported(&unsupported(path, ext, 1_700_000_000 + i as i64))
                .unwrap();
        }
        let both: Vec<String> = reg
            .unsupported_files_in_exts(&["rtf", "png"], 0, 100)
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert_eq!(both, vec!["/a/one.rtf", "/a/two.rtf", "/b/pic.png"]);
        assert_eq!(
            reg.unsupported_files_in_exts(&[], 0, 100).unwrap(),
            Vec::new(),
            "an empty extension list is an empty window, not a full table"
        );
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn failed_rows_are_counted_per_reason_key() {
        let p = temp_db("failed-by-reason");
        let reg = Registry::open(&p).unwrap();
        for (path, status) in [
            ("/a/one.doc", FileStatus::Failed(FailReason::Encrypted)),
            ("/a/two.xls", FileStatus::Failed(FailReason::Encrypted)),
            ("/a/broken.pdf", FileStatus::Failed(FailReason::Parse)),
            ("/a/fine.txt", FileStatus::Indexed),
        ] {
            let mut rec = sample(path);
            rec.status = status;
            reg.upsert(&rec).unwrap();
        }
        assert_eq!(
            reg.count_failed_by_reason().unwrap(),
            vec![
                ("encrypted".to_string(), 2),
                ("parse".to_string(), 1),
            ],
            "grouped by the stored key, key-ordered, indexed rows excluded"
        );
        assert_eq!(reg.count_failed().unwrap(), 3);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn failed_rows_are_recorded_with_reason_and_detail() {
        let p = temp_db("failed-rows");
        let reg = Registry::open(&p).unwrap();

        let mut broken = sample("/a/broken.pdf");
        broken.status = FileStatus::Failed(FailReason::Parse);
        broken.fail_detail = Some("bad xref".into());
        let mut huge = sample("/a/huge.pdf");
        huge.status = FileStatus::Failed(FailReason::TooLarge);
        let mut slow = sample("/a/slow.pdf");
        slow.status = FileStatus::Failed(FailReason::Timeout);
        let ok = sample("/a/fine.pdf");

        for rec in [&broken, &huge, &slow, &ok] {
            reg.upsert(rec).unwrap();
        }

        let back = reg.get(&broken.path).unwrap().unwrap();
        assert_eq!(back.status, FileStatus::Failed(FailReason::Parse));
        assert_eq!(back.fail_detail.as_deref(), Some("bad xref"));
        assert_eq!(
            reg.get(&huge.path).unwrap().unwrap().status,
            FileStatus::Failed(FailReason::TooLarge)
        );
        assert_eq!(
            reg.get(&slow.path).unwrap().unwrap().status,
            FileStatus::Failed(FailReason::Timeout)
        );

        let indexed = reg.get(&ok.path).unwrap().unwrap();
        assert_eq!(indexed.status, FileStatus::Indexed);
        assert_eq!(indexed.fail_detail, None);

        let failed = reg.list_failed().unwrap();
        assert_eq!(
            failed.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
            vec!["/a/broken.pdf", "/a/huge.pdf", "/a/slow.pdf"],
            "only failures are reported, sorted by path"
        );
        assert_eq!(reg.list().unwrap().len(), 4, "indexed rows stay listed");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn upsert_clears_a_previous_failure_when_the_file_starts_extracting() {
        let p = temp_db("failure-cleared");
        let reg = Registry::open(&p).unwrap();
        let mut rec = sample("/a/flip.pdf");
        rec.status = FileStatus::Failed(FailReason::Timeout);
        rec.fail_detail = None;
        reg.upsert(&rec).unwrap();

        let mut healed = rec.clone();
        healed.status = FileStatus::Indexed;
        healed.indexed_at = Some(1_700_000_500);
        reg.upsert(&healed).unwrap();

        let back = reg.get(&rec.path).unwrap().unwrap();
        assert_eq!(back.status, FileStatus::Indexed, "stale failure must be overwritten");
        assert!(reg.list_failed().unwrap().is_empty());
        let _ = std::fs::remove_file(&p);
    }


    #[test]
    fn a_version_1_database_gains_the_failure_columns() {
        let p = temp_db("v1-migration");
        {
            // hand-build the v1 schema (Step 4 shape) and leave one row behind
            let conn = rusqlite::Connection::open(&p).unwrap();
            conn.execute_batch(
                "CREATE TABLE files (
                    path TEXT PRIMARY KEY NOT NULL,
                    ext TEXT NOT NULL,
                    category TEXT NOT NULL,
                    mtime_i64 INTEGER NOT NULL,
                    size INTEGER NOT NULL,
                    indexed_at INTEGER
                );
                INSERT INTO files VALUES('/legacy/a.txt','txt','text',1700000000,12,1700000001);
                PRAGMA user_version = 1;",
            )
            .unwrap();
        }

        let reg = Registry::open(&p).unwrap();
        assert_eq!(reg.schema_version().unwrap(), 4);
        let legacy = reg.get("/legacy/a.txt").unwrap().unwrap();
        assert_eq!(legacy.status, FileStatus::Indexed, "pre-migration rows read as indexed");
        assert_eq!(legacy.size, 12);
        assert_eq!(legacy.indexed_at, Some(1_700_000_001));

        // and the new columns are writable on a migrated database
        let mut failed = legacy.clone();
        failed.status = FileStatus::Failed(FailReason::TooLarge);
        failed.fail_detail = Some("128MiB".into());
        reg.upsert(&failed).unwrap();
        assert_eq!(
            reg.get("/legacy/a.txt").unwrap().unwrap().status,
            FileStatus::Failed(FailReason::TooLarge)
        );
        let _ = std::fs::remove_file(&p);
    }

    fn unsupported(path: &str, ext: &str, seen_at: i64) -> UnsupportedFile {
        UnsupportedFile {
            ext: ext.to_string(),
            path: path.to_string(),
            size: 128,
            mtime: 1_700_000_000,
            seen_at,
        }
    }

    #[test]
    fn unsupported_files_roll_up_per_extension_with_the_file_count() {
        let p = temp_db("unsupported-rollup");
        let reg = Registry::open(&p).unwrap();
        for (i, (path, ext)) in [
            ("/a/one.rtf", "rtf"),
            ("/a/two.rtf", "rtf"),
            ("/a/three.rtf", "rtf"),
            ("/b/mail.eml", "eml"),
        ]
        .into_iter()
        .enumerate()
        {
            reg.record_unsupported(&unsupported(path, ext, 1_700_000_000 + i as i64))
                .unwrap();
        }

        let rollup = reg.list_unsupported_exts().unwrap();
        assert_eq!(rollup.len(), 2, "two extensions, not four files");
        assert_eq!(rollup[0].ext, "rtf");
        assert_eq!(rollup[0].count, 3, "rollup count equals the drilldown size");
        assert_eq!(rollup[0].last_seen, 1_700_000_002);
        assert_eq!(rollup[1].ext, "eml");
        assert_eq!(rollup[1].count, 1);
        assert_eq!(reg.count_unsupported_files().unwrap(), 4);

        let drill = reg.unsupported_files("rtf", 0, 10).unwrap();
        assert_eq!(
            drill.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            vec!["/a/one.rtf", "/a/three.rtf", "/a/two.rtf"],
            "drilldown is path-ordered and matches the aggregate"
        );
        assert_eq!(drill.len(), rollup[0].count);
        assert_eq!(drill[0].mtime, 1_700_000_000, "the file keeps its own stamp");
        assert_eq!(drill[0].seen_at, 1_700_000_000, "and when we saw it");

        // paging must partition the same set, never duplicate or drop
        let paged: Vec<String> = (0..3)
            .flat_map(|page| {
                reg.unsupported_files("rtf", page * 2, 2)
                    .unwrap()
                    .into_iter()
                    .map(|f| f.path)
            })
            .collect();
        assert_eq!(paged, vec!["/a/one.rtf", "/a/three.rtf", "/a/two.rtf"]);
        assert_eq!(reg.list_unsupported_files().unwrap().len(), 4);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn a_resighting_does_not_inflate_the_rollup_but_moves_last_seen() {
        let p = temp_db("unsupported-idempotent");
        let reg = Registry::open(&p).unwrap();
        reg.record_unsupported(&unsupported("/a/one.rtf", "rtf", 1_700_000_000))
            .unwrap();
        reg.record_unsupported(&unsupported("/a/one.rtf", "rtf", 1_700_000_900))
            .unwrap();
        reg.record_unsupported(&unsupported("/a/one.rtf", "rtf", 1_700_000_100))
            .unwrap();

        let rollup = reg.list_unsupported_exts().unwrap();
        assert_eq!(rollup.len(), 1);
        assert_eq!(
            rollup[0].count, 1,
            "an unchanged file seen three times is still one file"
        );
        assert_eq!(
            rollup[0].last_seen, 1_700_000_900,
            "last_seen only moves forward"
        );
        assert_eq!(
            reg.unsupported_files("rtf", 0, 10).unwrap()[0].seen_at,
            1_700_000_100,
            "the file row is rewritten with the newest sighting"
        );
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn removing_an_unsupported_file_recomputes_the_rollup() {
        let p = temp_db("unsupported-remove");
        let reg = Registry::open(&p).unwrap();
        for path in ["/a/one.rtf", "/a/two.rtf"] {
            reg.record_unsupported(&unsupported(path, "rtf", 1_700_000_000))
                .unwrap();
        }
        reg.record_unsupported(&unsupported("/b/mail.eml", "eml", 1_700_000_000))
            .unwrap();

        assert_eq!(reg.remove_unsupported("/a/one.rtf").unwrap().as_deref(), Some("rtf"));
        let rollup = reg.list_unsupported_exts().unwrap();
        assert_eq!(rollup.len(), 2);
        assert_eq!(rollup[0].count, 1, "rtf shrinks to the row that is left");
        assert_eq!(rollup[0].count, reg.unsupported_files("rtf", 0, 99).unwrap().len());

        // the last one drops the extension out of the rollup entirely
        assert_eq!(reg.remove_unsupported("/a/two.rtf").unwrap().as_deref(), Some("rtf"));
        assert_eq!(
            reg.list_unsupported_exts().unwrap().len(),
            1,
            "an extension with no files left is not reported"
        );
        assert_eq!(reg.count_unsupported_files().unwrap(), 1);
        // removing twice is not a second decrement
        assert_eq!(reg.remove_unsupported("/a/two.rtf").unwrap(), None);
        assert_eq!(reg.unsupported_files("rtf", 0, 99).unwrap().len(), 0);

        assert_eq!(
            reg.list_unsupported_exts()
                .unwrap()
                .iter()
                .map(|e| e.count)
                .sum::<usize>(),
            reg.count_unsupported_files().unwrap(),
            "aggregate and file table agree after removals"
        );
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn recompute_repairs_a_drifted_rollup() {
        let p = temp_db("unsupported-recompute");
        let reg = Registry::open(&p).unwrap();
        for path in ["/a/one.rtf", "/a/two.rtf", "/b/mail.eml"] {
            let ext = if path.ends_with("rtf") { "rtf" } else { "eml" };
            reg.record_unsupported(&unsupported(path, ext, 1_700_000_000))
                .unwrap();
        }
        // simulate a database whose rollup disagrees with its file table
        reg.conn
            .execute("UPDATE unsupported_ext SET count = 99", [])
            .unwrap();
        reg.recompute_unsupported_counts().unwrap();
        let rollup = reg.list_unsupported_exts().unwrap();
        assert_eq!(rollup.len(), 2);
        assert_eq!(rollup[0].ext, "rtf");
        assert_eq!(rollup[0].count, 2);
        assert_eq!(rollup[1].count, 1);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn a_failed_row_carries_its_timestamp_and_a_legacy_one_stays_empty() {
        let p = temp_db("failed-at");
        let reg = Registry::open(&p).unwrap();
        let mut rec = sample("/a/broken.pdf");
        rec.status = FileStatus::Failed(FailReason::Parse);
        rec.failed_at = Some(1_700_000_500);
        reg.upsert(&rec).unwrap();
        assert_eq!(
            reg.get(&rec.path).unwrap().unwrap().failed_at,
            Some(1_700_000_500)
        );

        // indexed rows carry no failure time
        let ok = sample("/a/fine.pdf");
        reg.upsert(&ok).unwrap();
        assert_eq!(reg.get(&ok.path).unwrap().unwrap().failed_at, None);

        // a row written before the column reads as unknown, not as epoch
        let legacy = reg.get(&rec.path).unwrap().unwrap();
        let mut older = legacy.clone();
        older.failed_at = None;
        reg.upsert(&older).unwrap();
        assert_eq!(reg.get(&rec.path).unwrap().unwrap().failed_at, None);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn a_version_2_database_gains_the_coverage_tables_and_failed_at() {
        let p = temp_db("v2-migration");
        {
            let conn = rusqlite::Connection::open(&p).unwrap();
            conn.execute_batch(
                "CREATE TABLE files (
                    path TEXT PRIMARY KEY NOT NULL,
                    ext TEXT NOT NULL,
                    category TEXT NOT NULL,
                    mtime_i64 INTEGER NOT NULL,
                    size INTEGER NOT NULL,
                    indexed_at INTEGER,
                    status TEXT NOT NULL DEFAULT 'indexed',
                    fail_reason TEXT,
                    fail_detail TEXT
                );
                INSERT INTO files VALUES('/legacy/broken.pdf','pdf','pdf',1700000000,12,NULL,
                    'failed','parse','bad xref');
                PRAGMA user_version = 2;",
            )
            .unwrap();
        }

        let reg = Registry::open(&p).unwrap();
        assert_eq!(reg.schema_version().unwrap(), 4);
        let legacy = reg.get("/legacy/broken.pdf").unwrap().unwrap();
        assert_eq!(legacy.status, FileStatus::Failed(FailReason::Parse));
        assert_eq!(
            legacy.failed_at, None,
            "a pre-migration failure has no date to report"
        );
        assert_eq!(reg.count_failed().unwrap(), 1);
        assert_eq!(
            reg.list_unsupported_exts().unwrap().len(),
            0,
            "the coverage tables start empty and are not backfilled from failures"
        );
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn read_half_reads_an_existing_database_without_touching_it() {
        let p = temp_db("read-half");
        {
            let reg = Registry::open(&p).unwrap();
            reg.upsert(&sample("/a/one.txt")).unwrap();
            reg.upsert(&sample("/a/two.txt")).unwrap();
        }
        let bytes = std::fs::read(&p).unwrap();
        let mtime = std::fs::metadata(&p).unwrap().modified().unwrap();

        let half = ReadHalf::open_read_only(&p).unwrap();
        assert_eq!(half.schema_version().unwrap(), SUPPORTED_SCHEMA_VERSION);
        assert_eq!(half.count_files().unwrap(), 2);
        assert_eq!(half.list().unwrap().len(), 2);
        assert!(half.get("/a/one.txt").unwrap().is_some());
        drop(half);

        assert_eq!(std::fs::read(&p).unwrap(), bytes, "read half wrote to meta.db");
        assert_eq!(
            std::fs::metadata(&p).unwrap().modified().unwrap(),
            mtime,
            "read half changed meta.db mtime"
        );
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn read_half_refuses_a_missing_database_and_creates_nothing() {
        let dir = std::env::temp_dir().join(format!("rstxt-no-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("meta.db");

        let err = match ReadHalf::open_read_only(&p) {
            Err(err) => err,
            Ok(_) => panic!("read-only open of a missing database succeeded"),
        };
        assert!(matches!(err, Error::Sql(_)), "unexpected error: {err}");
        assert!(!dir.exists(), "read-only open must not create the directory");
        assert!(!p.exists(), "read-only open must not create meta.db");
    }

    #[test]
    fn read_half_refuses_an_old_schema_without_migrating_it() {
        let p = temp_db("read-half-old");
        {
            let conn = Connection::open(&p).unwrap();
            conn.execute_batch(
                "CREATE TABLE files (
                    path TEXT PRIMARY KEY NOT NULL,
                    ext TEXT NOT NULL,
                    category TEXT NOT NULL,
                    mtime_i64 INTEGER NOT NULL,
                    size INTEGER NOT NULL,
                    indexed_at INTEGER
                );
                PRAGMA user_version = 1;",
            )
            .unwrap();
        }
        let before = std::fs::read(&p).unwrap();
        let err = match ReadHalf::open_read_only(&p) {
            Err(err) => err,
            Ok(_) => panic!("old schema unexpectedly opened"),
        };
        match err {
            Error::SchemaTooOld { found, expected } => {
                assert_eq!(found, 1);
                assert_eq!(expected, SUPPORTED_SCHEMA_VERSION);
            }
            other => panic!("unexpected error: {other}"),
        }
        assert_eq!(std::fs::read(&p).unwrap(), before, "schema was migrated");
        let _ = std::fs::remove_file(&p);
    }

    /// #280: PERSIST keeps the rollback journal file across commits; a
    /// read-only agent open must not rewrite it (#106 zero-write contract).
    #[test]
    fn open_uses_persist_journal_and_normal_sync() {
        let p = temp_db("journal");
        let reg = Registry::open(&p).unwrap();
        assert_eq!(reg.journal_mode().unwrap(), "persist");
        let sync: i64 = reg
            .conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sync, 1, "NORMAL");

        let journal = PathBuf::from(format!("{}-journal", p.display()));
        assert!(journal.exists(), "PERSIST keeps the journal file");
        let bytes = std::fs::read(&journal).unwrap();
        let mtime = std::fs::metadata(&journal).unwrap().modified().unwrap();
        let half = ReadHalf::open_read_only(&p).unwrap();
        drop(half);
        assert_eq!(std::fs::read(&journal).unwrap(), bytes, "#106: journal unchanged");
        assert_eq!(
            std::fs::metadata(&journal).unwrap().modified().unwrap(),
            mtime,
            "#106: journal mtime unchanged"
        );
        for suffix in ["wal", "shm"] {
            assert!(
                !Path::new(&format!("{}.{suffix}", p.display())).exists(),
                "no WAL sidecars"
            );
        }
        drop(reg);
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(&journal);
    }

    /// #278: one explicit transaction groups writes; rollback discards the
    /// whole batch, commit keeps it and leaves no open transaction behind.
    #[test]
    fn explicit_batch_rolls_back_and_commits() {
        let p = temp_db("batch");
        let reg = Registry::open(&p).unwrap();
        let a = sample("/a.txt");
        let b = sample("/b.txt");

        reg.begin_batch().unwrap();
        assert!(reg.in_batch());
        reg.upsert(&a).unwrap();
        reg.upsert(&b).unwrap();
        reg.rollback_batch().unwrap();
        assert!(!reg.in_batch());
        assert!(reg.get(&a.path).unwrap().is_none());
        assert!(reg.get(&b.path).unwrap().is_none());

        reg.begin_batch().unwrap();
        reg.begin_batch().unwrap(); // idempotent
        reg.upsert(&a).unwrap();
        reg.commit_batch().unwrap();
        reg.commit_batch().unwrap(); // idempotent
        assert!(!reg.in_batch());
        assert_eq!(reg.get(&a.path).unwrap(), Some(a.clone()));
        let fresh = Registry::open(&p).unwrap();
        assert!(fresh.get(&a.path).unwrap().is_some());
        assert!(fresh.get(&b.path).unwrap().is_none(), "rolled back row stays absent");
        let _ = std::fs::remove_file(&p);
    }
}
