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
//! points cannot drift from the registry/index contract owned here. Since
//! 票 #147 the registry queries live on [`crate::registry::ReadHalf`] and this
//! module is a thin adapter over it: no SQL, no column list, no row decoding.

use std::fmt;
use std::ops::Deref;
use std::path::{Path, PathBuf};

use crate::registry::ReadHalf;

/// Schema version this read-only API understands (`unsupported_ext` /
/// `unsupported_file` + `files.failed_at`, 票 #98) — the same constant the read
/// half enforces on [`ReadHalf::open_read_only`].
pub use crate::registry::SUPPORTED_SCHEMA_VERSION;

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

impl From<crate::registry::Error> for AgentError {
    fn from(e: crate::registry::Error) -> Self {
        match e {
            crate::registry::Error::Sql(e) => AgentError::Sql(e),
            crate::registry::Error::Io(e) => AgentError::Io(e),
            crate::registry::Error::SchemaTooOld { found, expected } => {
                AgentError::SchemaTooOld { found, expected }
            }
        }
    }
}

impl From<tantivy::TantivyError> for AgentError {
    fn from(e: tantivy::TantivyError) -> Self {
        AgentError::Tantivy(e)
    }
}

/// Name of the in-place index directory under a local root (`#201` 阶段 1).
/// Mirrors `rstxt_service::config::LOCAL_INDEX_DIR_NAME`; `rstxt-core` cannot
/// depend on `rstxt-service` (that would invert the crate graph), so both
/// spellings are pinned by tests in each crate.
const LOCAL_INDEX_DIR_NAME: &str = ".rstxt-index";

/// Paths the agent reads. Resolution goes through the same chain as the app
/// (`RSTXT_HOME` > pointer file > `~/.rstxt`, see [`crate::paths`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPaths {
    pub data_dir: PathBuf,
    /// In-place index data dirs derived from `config.toml`'s
    /// `local_index_roots` — each `<root>/.rstxt-index`. Empty means the
    /// read-only surface behaves exactly like the single-library app.
    pub local_index_dirs: Vec<PathBuf>,
}

impl DataPaths {
    /// Resolve the live data directory with the app's precedence
    /// (`$RSTXT_HOME` > pointer `current` > pointer `previous` > `~/.rstxt`)
    /// but **without logging**. [`crate::paths::data_dir`] writes
    /// `logs/data-dir.log` when a pointer falls back; a read-only entry point
    /// must not create that file. Local index dirs are derived by *reading*
    /// `<data_dir>/config.toml` — never by creating a file or a directory.
    pub fn resolve() -> Self {
        Self::from_data_dir(readonly_data_dir())
    }

    /// Derive both data dir and local index dirs from an explicit data dir.
    /// Kept private so tests can prove the zero-write contract without
    /// mutating the process-wide `RSTXT_HOME`.
    fn from_data_dir(data_dir: PathBuf) -> Self {
        let local_index_dirs = local_index_dirs_from_config(&data_dir);
        DataPaths {
            data_dir,
            local_index_dirs,
        }
    }

    /// Pin an explicit data directory (tests, `--data-dir` style overrides).
    /// No locals are injected, so the single-library behaviour is unchanged.
    pub fn at(data_dir: impl Into<PathBuf>) -> Self {
        DataPaths {
            data_dir: data_dir.into(),
            local_index_dirs: Vec::new(),
        }
    }

    /// Pin explicit local index data dirs (tests) without reading config.
    pub fn at_with_local_dirs(
        data_dir: impl Into<PathBuf>,
        local_index_dirs: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        DataPaths {
            data_dir: data_dir.into(),
            local_index_dirs: local_index_dirs.into_iter().collect(),
        }
    }

    pub fn index_dir(&self) -> PathBuf {
        self.data_dir.join("index")
    }

    pub fn registry_path(&self) -> PathBuf {
        self.data_dir.join("meta.db")
    }
}

/// Read `local_index_roots` from `<data_dir>/config.toml` without writing
/// anything. The agent cannot depend on `rstxt-service` (that would invert the
/// crate dependency graph), so this recognises the TOML string array the app
/// writes — both the pretty multi-line form from `toml::to_string_pretty` and
/// a compact one-line form. A missing, unreadable or malformed config degrades
/// to "no local indexes": the read-only default, never a write, a created
/// file, or a changed mtime.
fn local_index_dirs_from_config(data_dir: &Path) -> Vec<PathBuf> {
    let text = match std::fs::read_to_string(data_dir.join("config.toml")) {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };
    parse_toml_string_array(&text, "local_index_roots")
        .into_iter()
        .map(PathBuf::from)
        .map(|root| root.join(LOCAL_INDEX_DIR_NAME))
        .collect()
}

/// Minimal TOML reader for one top-level `key = ["str", ...]` array. Only the
/// value slice after `=` is interpreted; the key must start a line so a key
/// inside a comment or another string is not mistaken for the real one.
/// Quotes and the common backslash escapes are handled so Windows paths
/// written by `toml` (with escaped `\\`) round-trip to the right path.
fn parse_toml_string_array(text: &str, key: &str) -> Vec<String> {
    let mut tail = text;
    let after_eq = loop {
        let Some(pos) = tail.find(key) else {
            return Vec::new();
        };
        let at_line_start = tail[..pos]
            .rsplit('\n')
            .next()
            .is_some_and(|line| line.trim().is_empty());
        let rest = &tail[pos + key.len()..];
        if at_line_start && rest.trim_start().starts_with('=') {
            break rest.trim_start();
        }
        tail = rest;
    };

    let bytes = after_eq.as_bytes();
    // Skip '=' then whitespace/comments until the opening bracket.
    let mut i = 1usize;
    while i < bytes.len() && bytes[i] != b'[' {
        if matches!(bytes[i], b'\n' | b'#') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            // Consume the newline itself. Without this, a bare `\n` between
            // `=` and `[` (legal TOML, e.g. `roots =\n[...]`) leaves `i` on the
            // newline and the outer loop never advances. The `#` branch needs
            // the same step to step past its comment line.
            if i < bytes.len() {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    if i >= bytes.len() {
        return Vec::new();
    }
    i += 1; // past '['

    let mut values = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b']' => break,
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' | b'\'' => {
                let quote = bytes[i];
                i += 1;
                let mut value = String::new();
                while i < bytes.len() {
                    let byte = bytes[i];
                    if byte == quote {
                        i += 1;
                        break;
                    }
                    if quote == b'"' && byte == b'\\' && i + 1 < bytes.len() {
                        let escaped = bytes[i + 1];
                        match escaped {
                            b'"' => value.push('"'),
                            b'\\' => value.push('\\'),
                            b'n' => value.push('\n'),
                            b't' => value.push('\t'),
                            b'r' => value.push('\r'),
                            b'u' | b'U' => {
                                let digits = if escaped == b'u' { 4 } else { 8 };
                                if i + 2 + digits <= bytes.len() {
                                    if let Ok(code) = u32::from_str_radix(
                                        &after_eq[i + 2..i + 2 + digits],
                                        16,
                                    ) {
                                        if let Some(ch) = char::from_u32(code) {
                                            value.push(ch);
                                        }
                                    }
                                    i += 2 + digits;
                                    continue;
                                }
                                value.push(escaped as char);
                            }
                            other => value.push(other as char),
                        }
                        i += 2;
                        continue;
                    }
                    if !after_eq.is_char_boundary(i) {
                        i += 1;
                        continue;
                    }
                    let ch = after_eq[i..].chars().next().unwrap_or('\u{fffd}');
                    value.push(ch);
                    i += ch.len_utf8();
                }
                values.push(value);
            }
            _ => i += 1,
        }
    }
    values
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

/// Open the main library plus every configured in-place library, read-only
/// (`#201` stage 3). The main library is mandatory: its error propagates
/// unchanged, so a caller with no in-place libraries resolves to exactly the
/// single-reader path used before this stage.
///
/// An in-place directory that is configured but has no `index/meta.json` yet
/// (root removed, index not built, `#210` skipped a read-only root) is simply
/// absent from the returned set — no directory is created. A directory that
/// *exists* but fails for any other reason (schema drift, I/O, Tantivy error)
/// is refused, never silently skipped: reading a drifted index would be the
/// crash GLOSSARY.md warns about. Every open goes through `open_index_reader`,
/// so the zero-write / no-migration contract is shared by all libraries.
pub fn open_all_index_readers(
    paths: &DataPaths,
) -> Result<Vec<tantivy::IndexReader>, AgentError> {
    let mut readers = Vec::with_capacity(1 + paths.local_index_dirs.len());
    readers.push(open_index_reader(&paths.index_dir())?);
    for local in &paths.local_index_dirs {
        match open_index_reader(&local.join("index")) {
            Ok(reader) => readers.push(reader),
            Err(AgentError::MissingIndex(_)) => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(readers)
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

/// Read-only handle to `meta.db` — a thin wrapper over [`ReadHalf`] (票 #147).
///
/// Opened with `SQLITE_OPEN_READ_ONLY` by [`ReadHalf::open_read_only`]:
/// SQLite itself rejects writes, and no migration ladder is reachable from
/// here. Every query lives on the read half, so this type carries no SQL of
/// its own — only the `stats` report, which is an agent-surface composition.
pub struct ReadOnlyRegistry {
    half: ReadHalf<'static>,
}

impl ReadOnlyRegistry {
    /// Open an existing `meta.db` read-only. Never creates the file.
    pub fn open(path: &Path) -> Result<Self, AgentError> {
        if !path.is_file() {
            return Err(AgentError::MissingRegistry(path.to_path_buf()));
        }
        Ok(ReadOnlyRegistry {
            half: ReadHalf::open_read_only(path)?,
        })
    }

    /// The borrowed read half: every registry query the agent needs.
    pub fn reader(&self) -> ReadHalf<'_> {
        self.half.reborrow()
    }

    /// Aggregate counters and grouped breakdowns for the `stats` op.
    pub fn stats(&self) -> Result<RegistryStats, AgentError> {
        let reader = self.reader();
        let files_total = reader.count_files()?;
        let files_failed = reader.count_failed()?;
        Ok(RegistryStats {
            schema_version: reader.schema_version()?,
            files_total,
            files_indexed: files_total.saturating_sub(files_failed),
            files_failed,
            unsupported_files: reader.count_unsupported_files()?,
            unsupported_exts: reader.list_unsupported_exts()?.len(),
            by_category: reader.count_by_category()?,
            failed_by_reason: reader.count_failed_by_reason()?,
        })
    }
}

impl Deref for ReadOnlyRegistry {
    type Target = ReadHalf<'static>;

    fn deref(&self) -> &Self::Target {
        &self.half
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{FailReason, FileRecord, FileStatus, Registry, UnsupportedFile};
    use crate::schema::build_schema;
    use rusqlite::Connection;
    use std::fs;
    use std::sync::mpsc;
    use std::time::Duration;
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

    /// Build an empty on-disk index with the compiled schema (no writer left
    /// alive) so `open_index_reader` can exercise the real directory layout.
    fn built_index_dir(index_dir: &Path) {
        fs::create_dir_all(index_dir).unwrap();
        let index = Index::create_in_dir(index_dir, build_schema()).unwrap();
        crate::schema::register_tokenizers(&index);
        let mut writer: tantivy::IndexWriter = index.writer(20_000_000).unwrap();
        writer.commit().unwrap();
    }

    /// Recursive `(path, mtime)` snapshot used to prove a read-only operation
    /// created nothing and touched no existing file's mtime.
    fn mtime_snapshot(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, std::time::SystemTime)>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
                    out.push((path, mtime));
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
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

        let failed = registry.failed_files(0, 10).unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].path, "/tmp/b.txt");
        assert!(failed[0].status.is_failed());
        assert_eq!(failed[0].fail_detail.as_deref(), Some("bad bytes"));
        assert_eq!(failed[0].failed_at, Some(1_700_000_200));
        assert_eq!(registry.count_failed().unwrap(), 1);

        let exts = registry.list_unsupported_exts().unwrap();
        assert_eq!(exts.len(), 1);
        assert_eq!(exts[0].ext, "dwg");
        assert_eq!(exts[0].count, 1);
        assert_eq!(
            registry.unsupported_files("dwg", 0, 10).unwrap()[0].path,
            "/tmp/plan.dwg"
        );
        assert_eq!(registry.count_unsupported_files().unwrap(), 1);
        assert!(registry.unsupported_files("zip", 0, 10).unwrap().is_empty());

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

    // ---- #201 stage 3: agent multi-library read-only ----

    #[test]
    fn data_paths_derives_local_index_dirs_from_config_without_writing() {
        let dir = temp_dir("paths-config");
        fs::write(
            dir.join("config.toml"),
            concat!(
                "include_roots = [\"/data/main\"]\n",
                "local_index_roots = [\n",
                "    \"/data/private\",\n",
                "    \"C:\\\\Users\\\\me\\\\docs\",\n",
                "]\n",
                "scan_interval = \"30s\"\n",
            ),
        )
        .unwrap();
        let before = mtime_snapshot(&dir);
        let paths = DataPaths::from_data_dir(dir.clone());
        assert_eq!(
            paths.local_index_dirs,
            vec![
                PathBuf::from("/data/private").join(LOCAL_INDEX_DIR_NAME),
                PathBuf::from("C:\\Users\\me\\docs").join(LOCAL_INDEX_DIR_NAME),
            ],
            "each local root maps to its <root>/.rstxt-index data dir"
        );
        assert_eq!(mtime_snapshot(&dir), before, "deriving paths must not write");
        assert!(!dir.join("logs").exists(), "no data-dir.log may be created");

        // Test injection stays available and does not read the config.
        assert!(DataPaths::at(&dir).local_index_dirs.is_empty());
        assert_eq!(
            DataPaths::at_with_local_dirs(&dir, [PathBuf::from("/x")]).local_index_dirs,
            vec![PathBuf::from("/x")]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn config_without_local_roots_degrades_to_a_single_library() {
        let dir = temp_dir("paths-empty");
        assert!(DataPaths::from_data_dir(dir.clone()).local_index_dirs.is_empty());
        fs::write(
            dir.join("config.toml"),
            "scan_interval = \"30s\"\nlocal_index_roots = []\n",
        )
        .unwrap();
        assert!(DataPaths::from_data_dir(dir.clone()).local_index_dirs.is_empty());

        // A key mentioned only inside a comment or another string is not the
        // real top-level key.
        fs::write(
            dir.join("config.toml"),
            "# local_index_roots = [\"/trap\"]\nnote = \"local_index_roots = [/trap]\"\n",
        )
        .unwrap();
        assert!(DataPaths::from_data_dir(dir.clone()).local_index_dirs.is_empty());

        // Compact inline form and literal (single-quoted) strings also work.
        fs::write(dir.join("config.toml"), "local_index_roots = ['/a', '/b']\n").unwrap();
        assert_eq!(
            DataPaths::from_data_dir(dir.clone()).local_index_dirs,
            vec![
                PathBuf::from("/a").join(LOCAL_INDEX_DIR_NAME),
                PathBuf::from("/b").join(LOCAL_INDEX_DIR_NAME),
            ]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    /// Run a config parse on a helper thread and fail in seconds if it spins.
    /// A regression of the `=`-to-`[` newline loop used to hang the whole test
    /// job until CI's timeout; bounding it here keeps the red cheap.
    fn within_two_seconds<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
        rx.recv_timeout(Duration::from_secs(2))
            .expect("config array parsing must terminate, not loop forever")
    }

    #[test]
    fn config_array_with_newline_after_equals_parses_without_hanging_and_stays_readonly() {
        let dir = temp_dir("paths-newline");
        // Legal TOML: a bare line break between `=` and `[`. The old reader
        // left `i` on the newline and the skip loop never advanced.
        fs::write(
            dir.join("config.toml"),
            "scan_interval = \"30s\"\nlocal_index_roots =\n[\n    \"/data/one\",\n    \"D:\\\\docs\\\\two\",\n]\n",
        )
        .unwrap();
        let before = mtime_snapshot(&dir);
        let roots_dir = dir.clone();
        let roots = within_two_seconds(move || local_index_dirs_from_config(&roots_dir));
        assert_eq!(
            roots,
            vec![
                PathBuf::from("/data/one").join(LOCAL_INDEX_DIR_NAME),
                PathBuf::from("D:\\docs\\two").join(LOCAL_INDEX_DIR_NAME),
            ]
        );
        let paths_dir = dir.clone();
        let paths = within_two_seconds(move || DataPaths::from_data_dir(paths_dir));
        assert_eq!(paths.local_index_dirs, roots, "both entry points agree");
        assert_eq!(mtime_snapshot(&dir), before, "reading config must not write");
        assert!(!dir.join("logs").exists(), "no data-dir.log may be created");

        // The compact one-line form keeps its pre-fix result byte-for-byte.
        fs::write(dir.join("config.toml"), "local_index_roots = [\"/a\", \"/b\"]\n").unwrap();
        let before = mtime_snapshot(&dir);
        let compact_dir = dir.clone();
        let paths = within_two_seconds(move || DataPaths::from_data_dir(compact_dir));
        assert_eq!(
            paths.local_index_dirs,
            vec![
                PathBuf::from("/a").join(LOCAL_INDEX_DIR_NAME),
                PathBuf::from("/b").join(LOCAL_INDEX_DIR_NAME),
            ]
        );
        assert_eq!(mtime_snapshot(&dir), before, "compact form must not write either");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn open_all_index_readers_includes_locals_and_never_writes() {
        let dir = temp_dir("readers-multi");
        let main_dir = dir.join("data");
        let local_a = dir.join("a").join(LOCAL_INDEX_DIR_NAME);
        let local_b = dir.join("b").join(LOCAL_INDEX_DIR_NAME);
        let missing = dir.join("gone").join(LOCAL_INDEX_DIR_NAME);
        built_index_dir(&main_dir.join("index"));
        built_index_dir(&local_a.join("index"));
        built_index_dir(&local_b.join("index"));

        let paths = DataPaths::at_with_local_dirs(
            &main_dir,
            [local_a.clone(), local_b.clone(), missing.clone()],
        );
        let before = mtime_snapshot(&dir);
        let readers = open_all_index_readers(&paths).unwrap();
        assert_eq!(
            readers.len(),
            3,
            "main + two built locals; the unbuilt one is skipped"
        );
        assert!(readers.iter().all(|r| r.searcher().num_docs() == 0));
        assert_eq!(mtime_snapshot(&dir), before, "opening readers must not write");
        assert!(!missing.exists(), "a configured local must never be created");
        drop(readers);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn open_all_index_readers_refuses_a_drifted_local_index() {
        let dir = temp_dir("readers-drift");
        let main_dir = dir.join("data");
        let local = dir.join("local").join(LOCAL_INDEX_DIR_NAME);
        built_index_dir(&main_dir.join("index"));
        let drifted = local.join("index");
        fs::create_dir_all(&drifted).unwrap();
        let mut builder = tantivy::schema::Schema::builder();
        builder.add_text_field("only", tantivy::schema::STRING);
        let index = Index::create_in_dir(&drifted, builder.build()).unwrap();
        let mut writer: tantivy::IndexWriter = index.writer(20_000_000).unwrap();
        writer.commit().unwrap();

        let paths = DataPaths::at_with_local_dirs(&main_dir, [local]);
        let err = match open_all_index_readers(&paths) {
            Err(err) => err,
            Ok(_) => panic!("drifted local index unexpectedly opened"),
        };
        assert!(
            matches!(err, AgentError::SchemaMismatch { .. }),
            "schema drift must be refused, never silently skipped: {err}"
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
