use std::fmt;
use std::path::Path;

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
}

impl FailReason {
    /// The meta.db key (`files.fail_reason`).
    pub fn as_str(&self) -> &'static str {
        match self {
            FailReason::TooLarge => "too_large",
            FailReason::Timeout => "timeout",
            FailReason::Parse => "parse",
        }
    }

    /// Inverse of [`FailReason::as_str`]; unknown keys read as `Parse`
    /// (the most conservative "this file is broken" reading).
    pub fn from_db(key: &str) -> FailReason {
        match key {
            "too_large" => FailReason::TooLarge,
            "timeout" => FailReason::Timeout,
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
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Sql(e) => write!(f, "sql: {e}"),
            Error::Io(e) => write!(f, "io: {e}"),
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


/// Column order shared by `row_to_record` and every SELECT in this module —
/// one list so a new column cannot be added to one query and forgotten in another.
const COLUMNS: &str = "path, ext, category, mtime_i64, size, indexed_at, status, fail_reason, fail_detail";
pub struct Registry {
    conn: rusqlite::Connection,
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
        Self::migrate(&conn)?;
        Ok(Registry { conn })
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
        Ok(())
    }

    /// Insert or replace the record keyed by `path`.
    pub fn upsert(&self, record: &FileRecord) -> Result<()> {
        let (status_key, reason_key) = match record.status {
            FileStatus::Indexed => ("indexed", None),
            FileStatus::Failed(reason) => ("failed", Some(reason.as_str())),
        };
        self.conn.execute(
            "INSERT INTO files(path, ext, category, mtime_i64, size, indexed_at, status, fail_reason, fail_detail)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(path) DO UPDATE SET
               ext = excluded.ext,
               category = excluded.category,
               mtime_i64 = excluded.mtime_i64,
               size = excluded.size,
               indexed_at = excluded.indexed_at,
               status = excluded.status,
               fail_reason = excluded.fail_reason,
               fail_detail = excluded.fail_detail",
            rusqlite::params![
                record.path,
                record.ext,
                record.category,
                record.mtime_i64,
                record.size,
                record.indexed_at,
                status_key,
                reason_key,
                record.fail_detail
            ],
        )?;
        Ok(())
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

    /// Delete one record; returns whether a row was removed.
    pub fn remove(&self, path: &str) -> Result<bool> {
        let n = self.conn.execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(n > 0)
    }

    /// Applied schema version (`PRAGMA user_version`).
    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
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
        }
    }

    #[test]
    fn open_creates_parent_dirs_and_is_idempotent() {
        let p = std::env::temp_dir()
            .join(format!("rstxt-nested-{}", std::process::id()))
            .join("sub")
            .join("meta.db");
        let _ = std::fs::remove_dir_all(p.parent().unwrap().parent().unwrap());

        let r1 = Registry::open(&p).unwrap();
        assert_eq!(r1.schema_version().unwrap(), 2);
        drop(r1);

        let r2 = Registry::open(&p).unwrap();
        assert_eq!(r2.schema_version().unwrap(), 2);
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
        // unknown / missing keys must not invent a success
        assert_eq!(FailReason::from_db("nonsense"), FailReason::Parse);
        assert!(FileStatus::Failed(FailReason::Timeout).is_failed());
        assert!(!FileStatus::Indexed.is_failed());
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
        assert_eq!(reg.schema_version().unwrap(), 2);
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
}
