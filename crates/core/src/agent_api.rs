//! Read-only accessors shared by the agent interfaces (`rstxt-agent` CLI and
//! its MCP stdio server, 票 #106).
//!
//! This module exists because the writable [`crate::registry::Registry`] always
//! creates the database file and runs migrations on open — both forbidden for
//! the agent surface (read-only by contract: never initialise, never migrate,
//! never write config/index). Everything here is deliberately side-effect free:
//!
//! - `meta.db` is opened with `SQLITE_OPEN_READ_ONLY`;
//! - the Tantivy index is opened through `Index::open_in_dir` (no writer, no
//!   lock, no directory creation) and must match the compiled schema exactly;
//! - missing files are reported as errors, never created.
//!
//! Keeping the SQL and the schema gate in `rstxt-core` means the agent entry
//! points cannot drift from the registry/index contract owned here.

use std::fmt;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use crate::registry::{FailReason, FileRecord, FileStatus, UnsupportedExt, UnsupportedFile};

/// Schema version this read-only API understands (`unsupported_ext` /
/// `unsupported_file` + `files.failed_at`, 票 #98).
pub const SUPPORTED_SCHEMA_VERSION: i64 = 3;

/// Error from a read-only agent operation. Every variant is a *refusal* — none
/// of these paths creates or repairs a file.
#[derive(Debug)]
pub enum AgentError {
    /// The resolved data directory holds no `meta.db` (index never built, wrong
    /// `RSTXT_HOME`, …).
    MissingRegistry(PathBuf),
    /// The resolved data directory holds no `index/meta.json`.
    MissingIndex(PathBuf),
    /// `meta.db` predates [`SUPPORTED_SCHEMA_VERSION`]; only the desktop app
    /// migrates it (agent is read-only).
    SchemaTooOld { found: i64, expected: i64 },
    /// On-disk index schema differs from the compiled one. The desktop app
    /// wipes and rebuilds it on startup (ADR-0002); the agent must refuse
    /// instead of reading wrong field ordinals.
    SchemaMismatch { on_disk: usize, expected: usize },
    Io(std::io::Error),
    Sql(rusqlite::Error),
    Tantivy(tantivy::TantivyError),
}

impl fmt::Display for AgentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AgentError::MissingRegistry(path) => {
                write!(f, "registry not found: {} (build the index in the app first)", path.display())
            }
            AgentError::MissingIndex(path) => {
                write!(f, "index not found: {} (build the index in the app first)", path.display())
            }
            AgentError::SchemaTooOld { found, expected } => write!(
                f,
                "registry schema version {found} is older than {expected}; open the app once to migrate it"
            ),
            AgentError::SchemaMismatch { on_disk, expected } => write!(
                f,
                "index schema has {on_disk} fields, expected {expected}; open the app once to rebuild it"
            ),
            AgentError::Io(e) => write!(f, "io: {e}"),
            AgentError::Sql(e) => write!(f, "sql: {e}"),
            AgentError::Tantivy(e) => write!(f, "tantivy: {e}"),
        }
    }
}

impl std::error::Error for AgentError {}

impl From<std::io::Error> for AgentError {
    fn from(e: std::io::Error) -> Self {
        AgentError::Io(e)
    }
}

impl From<rusqlite::Error> for AgentError {
    fn from(e: rusqlite::Error) -> Self {
        AgentError::Sql(e)
    }
}

impl From<tantivy::TantivyError> for AgentError {
    fn from(e: tantivy::TantivyError) -> Self {
        AgentError::Tantivy(e)
    }
}

/// Paths the agent reads. Resolution goes through the same chain as the app
/// (`RSTXT_HOME` > pointer file > `~/.rstxt`, see [`crate::paths`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPaths {
    pub data_dir: PathBuf,
}

impl DataPaths {
    /// Resolve the live data directory with the app's precedence
    /// (`$RSTXT_HOME` > pointer `current` > pointer `previous` > `~/.rstxt`)
    /// but **without logging**. [`crate::paths::data_dir`] writes
    /// `logs/data-dir.log` when a pointer falls back; a read-only entry point
    /// must not create that file.
    pub fn resolve() -> Self {
        DataPaths {
            data_dir: readonly_data_dir(),
        }
    }

    /// Pin an explicit data directory (tests, `--data-dir` style overrides).
    pub fn at(data_dir: impl Into<PathBuf>) -> Self {
        DataPaths {
            data_dir: data_dir.into(),
        }
    }

    pub fn index_dir(&self) -> PathBuf {
        self.data_dir.join("index")
    }

    pub fn registry_path(&self) -> PathBuf {
        self.data_dir.join("meta.db")
    }
}

/// Side-effect-free twin of [`crate::paths::data_dir`]: same precedence chain,
/// no `data-dir.log` fallback write.
fn readonly_data_dir() -> PathBuf {
    if let Some(value) = std::env::var_os("RSTXT_HOME") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    match crate::paths::read_pointer(&crate::paths::pointer_path()) {
        crate::paths::PointerFile::Has(relocation) => {
            if relocation.current.is_dir() {
                relocation.current
            } else if let Some(previous) = relocation.previous.filter(|p| p.is_dir()) {
                previous
            } else {
                default_home().join(".rstxt")
            }
        }
        _ => default_home().join(".rstxt"),
    }
}

fn default_home() -> PathBuf {
    crate::paths::home_dir()
}

/// Open the Tantivy index for reads only.
///
/// Refuses a missing index (never creates one), refuses a schema that differs
/// from [`crate::schema::build_schema`] (field handles are positional; reading
/// through a drifted schema is the crash documented in GLOSSARY.md), and
/// registers the tokenizers on the handle exactly like every other open path.
pub fn open_index_reader(index_dir: &Path) -> Result<tantivy::IndexReader, AgentError> {
    if !index_dir.join("meta.json").is_file() {
        return Err(AgentError::MissingIndex(index_dir.to_path_buf()));
    }
    let index = tantivy::Index::open_in_dir(index_dir)?;
    let on_disk = index.schema();
    let expected = crate::schema::build_schema();
    if on_disk != expected {
        return Err(AgentError::SchemaMismatch {
            on_disk: on_disk.fields().count(),
            expected: expected.fields().count(),
        });
    }
    crate::schema::register_tokenizers(&index);
    Ok(index.reader()?)
}

/// Totals the `stats` op reports. `by_category` / `failed_by_reason` are
/// `(key, count)` pairs sorted by key so repeated runs are byte-identical.
///
/// #129 compatibility note: the JSON shapes are unchanged, but
/// `failed_by_reason` can now carry an `"encrypted"` key and the failure
/// list's `reason` field can now read `"encrypted"` (alongside
/// `parse` / `too_large` / `timeout`). Consumers should treat any key they do
/// not know as "this file is broken and not in the index" — the same
/// conservative reading [`FailReason::from_db`] applies — rather than
/// filtering the row out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryStats {
    pub schema_version: i64,
    pub files_total: usize,
    pub files_indexed: usize,
    pub files_failed: usize,
    pub unsupported_files: usize,
    pub unsupported_exts: usize,
    pub by_category: Vec<(String, usize)>,
    pub failed_by_reason: Vec<(String, usize)>,
}

/// Read-only handle to `meta.db`.
///
/// Constructed with `SQLITE_OPEN_READ_ONLY`: SQLite itself rejects writes, and
/// no migration ladder is reachable from this type.
pub struct ReadOnlyRegistry {
    conn: Connection,
}

impl ReadOnlyRegistry {
    /// Open an existing `meta.db` read-only. Never creates the file.
    pub fn open(path: &Path) -> Result<Self, AgentError> {
        if !path.is_file() {
            return Err(AgentError::MissingRegistry(path.to_path_buf()));
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let registry = ReadOnlyRegistry { conn };
        let version = registry.schema_version()?;
        if version < SUPPORTED_SCHEMA_VERSION {
            return Err(AgentError::SchemaTooOld {
                found: version,
                expected: SUPPORTED_SCHEMA_VERSION,
            });
        }
        Ok(registry)
    }

    /// Applied schema version (`PRAGMA user_version`), read without migrating.
    pub fn schema_version(&self) -> Result<i64, AgentError> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    /// Aggregate counters and grouped breakdowns for the `stats` op.
    pub fn stats(&self) -> Result<RegistryStats, AgentError> {
        let files_total = self.count("SELECT COUNT(*) FROM files", [])?;
        let files_failed = self.count("SELECT COUNT(*) FROM files WHERE status = 'failed'", [])?;
        let unsupported_files = self.count("SELECT COUNT(*) FROM unsupported_file", [])?;
        let unsupported_exts = self.count("SELECT COUNT(*) FROM unsupported_ext", [])?;
        Ok(RegistryStats {
            schema_version: self.schema_version()?,
            files_total,
            files_indexed: files_total.saturating_sub(files_failed),
            files_failed,
            unsupported_files,
            unsupported_exts,
            by_category: self.grouped(
                "SELECT category, COUNT(*) FROM files GROUP BY category ORDER BY category ASC",
            )?,
            failed_by_reason: self.grouped(
                "SELECT COALESCE(fail_reason, 'parse'), COUNT(*) FROM files
                 WHERE status = 'failed' GROUP BY 1 ORDER BY 1 ASC",
            )?,
        })
    }

    /// One window of failed rows, path-ordered — the same ledger the app's
    /// failure panel shows (票 #41/#98).
    pub fn failed_files(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<FileRecord>, AgentError> {
        let mut stmt = self.conn.prepare(
            "SELECT path, ext, category, mtime_i64, size, indexed_at, status,
                    fail_reason, fail_detail, failed_at
             FROM files WHERE status = 'failed'
             ORDER BY path ASC LIMIT ?1 OFFSET ?2",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![limit as i64, offset as i64],
            row_to_record,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Exact number of failed rows, independent of the window.
    pub fn count_failed(&self) -> Result<usize, AgentError> {
        self.count("SELECT COUNT(*) FROM files WHERE status = 'failed'", [])
    }

    /// Per-extension coverage rollup (票 #98), biggest first then extension.
    pub fn unsupported_exts(&self) -> Result<Vec<UnsupportedExt>, AgentError> {
        let mut stmt = self.conn.prepare(
            "SELECT ext, count, last_seen FROM unsupported_ext
             ORDER BY count DESC, ext ASC",
        )?;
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

    /// One path-ordered window of the files behind `ext`.
    pub fn unsupported_files(
        &self,
        ext: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<UnsupportedFile>, AgentError> {
        let mut stmt = self.conn.prepare(
            "SELECT ext, path, size, mtime, seen_at FROM unsupported_file
             WHERE ext = ?1 ORDER BY path ASC LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![ext, limit as i64, offset as i64],
            |r| {
                Ok(UnsupportedFile {
                    ext: r.get(0)?,
                    path: r.get(1)?,
                    size: r.get(2)?,
                    mtime: r.get(3)?,
                    seen_at: r.get(4)?,
                })
            },
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Exact number of unsupported files in total.
    pub fn count_unsupported_files(&self) -> Result<usize, AgentError> {
        self.count("SELECT COUNT(*) FROM unsupported_file", [])
    }

    /// Exact number of unsupported files carrying `ext`.
    pub fn count_unsupported_files_for_ext(&self, ext: &str) -> Result<usize, AgentError> {
        self.count(
            "SELECT COUNT(*) FROM unsupported_file WHERE ext = ?1",
            [ext],
        )
    }

    fn count<P: rusqlite::Params>(&self, sql: &str, params: P) -> Result<usize, AgentError> {
        Ok(self.conn.query_row(sql, params, |r| r.get::<_, i64>(0))? as usize)
    }

    fn grouped(&self, sql: &str) -> Result<Vec<(String, usize)>, AgentError> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

/// Row mapping for the failure list — identical semantics to the writable
/// registry's private mapper (a failed row always carries a reason; unknown
/// keys read as `Parse`, the most conservative reading).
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Registry, UnsupportedFile};
    use crate::schema::build_schema;
    use std::fs;
    use tantivy::Index;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rstxt-agent-api-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn record(path: &str, status: FileStatus) -> FileRecord {
        FileRecord {
            path: path.into(),
            ext: "txt".into(),
            category: "text".into(),
            mtime_i64: 1_700_000_000,
            size: 7,
            indexed_at: Some(1_700_000_100),
            status,
            fail_detail: match status {
                FileStatus::Failed(_) => Some("bad bytes".into()),
                FileStatus::Indexed => None,
            },
            failed_at: match status {
                FileStatus::Failed(_) => Some(1_700_000_200),
                FileStatus::Indexed => None,
            },
        }
    }

    fn seeded_registry(dir: &Path) -> PathBuf {
        let path = dir.join("meta.db");
        {
            let registry = Registry::open(&path).unwrap();
            registry.upsert(&record("/tmp/a.txt", FileStatus::Indexed)).unwrap();
            registry
                .upsert(&record(
                    "/tmp/b.txt",
                    FileStatus::Failed(FailReason::Parse),
                ))
                .unwrap();
            registry
                .record_unsupported(&UnsupportedFile {
                    ext: "dwg".into(),
                    path: "/tmp/plan.dwg".into(),
                    size: 12,
                    mtime: 1_700_000_000,
                    seen_at: 1_700_000_300,
                })
                .unwrap();
        }
        path
    }

    #[test]
    fn readonly_queries_report_the_same_ledgers_and_never_touch_the_file() {
        let dir = temp_dir("registry");
        let path = seeded_registry(&dir);
        let before = fs::read(&path).unwrap();
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();

        let registry = ReadOnlyRegistry::open(&path).unwrap();
        let stats = registry.stats().unwrap();
        assert_eq!(stats.schema_version, SUPPORTED_SCHEMA_VERSION);
        assert_eq!(stats.files_total, 2);
        assert_eq!(stats.files_indexed, 1);
        assert_eq!(stats.files_failed, 1);
        assert_eq!(stats.unsupported_files, 1);
        assert_eq!(stats.unsupported_exts, 1);
        assert_eq!(stats.by_category, vec![("text".to_string(), 2)]);
        assert_eq!(stats.failed_by_reason, vec![("parse".to_string(), 1)]);

        let failed = registry.failed_files(10, 0).unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].path, "/tmp/b.txt");
        assert!(failed[0].status.is_failed());
        assert_eq!(failed[0].fail_detail.as_deref(), Some("bad bytes"));
        assert_eq!(failed[0].failed_at, Some(1_700_000_200));
        assert_eq!(registry.count_failed().unwrap(), 1);

        let exts = registry.unsupported_exts().unwrap();
        assert_eq!(exts.len(), 1);
        assert_eq!(exts[0].ext, "dwg");
        assert_eq!(exts[0].count, 1);
        assert_eq!(
            registry.unsupported_files("dwg", 10, 0).unwrap()[0].path,
            "/tmp/plan.dwg"
        );
        assert_eq!(registry.count_unsupported_files().unwrap(), 1);
        assert_eq!(registry.count_unsupported_files_for_ext("dwg").unwrap(), 1);
        assert_eq!(registry.count_unsupported_files_for_ext("zip").unwrap(), 0);

        drop(registry);
        assert_eq!(fs::read(&path).unwrap(), before, "meta.db bytes changed");
        assert_eq!(
            fs::metadata(&path).unwrap().modified().unwrap(),
            mtime,
            "meta.db mtime changed"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_registry_is_refused_instead_of_created() {
        let dir = temp_dir("missing-registry");
        let path = dir.join("meta.db");
        let err = match ReadOnlyRegistry::open(&path) {
            Err(err) => err,
            Ok(_) => panic!("read-only open unexpectedly succeeded"),
        };
        assert!(matches!(err, AgentError::MissingRegistry(_)));
        assert!(!path.exists(), "read-only open must not create meta.db");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_schema_is_refused_without_migrating_it() {
        let dir = temp_dir("old-schema");
        let path = dir.join("meta.db");
        {
            let conn = Connection::open(&path).unwrap();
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
        let before = fs::read(&path).unwrap();
        let err = match ReadOnlyRegistry::open(&path) {
            Err(err) => err,
            Ok(_) => panic!("old schema unexpectedly opened"),
        };
        match err {
            AgentError::SchemaTooOld { found, expected } => {
                assert_eq!(found, 1);
                assert_eq!(expected, SUPPORTED_SCHEMA_VERSION);
            }
            other => panic!("unexpected error: {other}"),
        }
        assert_eq!(fs::read(&path).unwrap(), before, "schema was migrated");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn index_reader_opens_existing_index_and_never_creates_one() {
        let dir = temp_dir("index");
        let index_dir = dir.join("index");
        fs::create_dir_all(&index_dir).unwrap();
        {
            let index = Index::create_in_dir(&index_dir, build_schema()).unwrap();
            crate::schema::register_tokenizers(&index);
            let mut writer: tantivy::IndexWriter = index.writer(20_000_000).unwrap();
            writer.commit().unwrap();
        }
        let reader = open_index_reader(&index_dir).unwrap();
        assert_eq!(reader.searcher().num_docs(), 0);

        let missing = dir.join("missing-index");
        let err = match open_index_reader(&missing) {
            Err(err) => err,
            Ok(_) => panic!("missing index unexpectedly opened"),
        };
        assert!(matches!(err, AgentError::MissingIndex(_)));
        assert!(!missing.exists(), "read-only open must not create the index");
        drop(reader);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn index_schema_drift_is_refused_instead_of_read() {
        let dir = temp_dir("index-drift");
        let index_dir = dir.join("index");
        fs::create_dir_all(&index_dir).unwrap();
        {
            let mut builder = tantivy::schema::Schema::builder();
            builder.add_text_field("only", tantivy::schema::STRING);
            let index = Index::create_in_dir(&index_dir, builder.build()).unwrap();
            let mut writer: tantivy::IndexWriter = index.writer(20_000_000).unwrap();
            writer.commit().unwrap();
        }
        let err = match open_index_reader(&index_dir) {
            Err(err) => err,
            Ok(_) => panic!("drifted schema unexpectedly opened"),
        };
        match err {
            AgentError::SchemaMismatch { on_disk, expected } => {
                assert_eq!(on_disk, 1);
                assert_eq!(expected, build_schema().fields().count());
            }
            other => panic!("unexpected error: {other}"),
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
