use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;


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
    /// [`SUPPORTED_SCHEMA_VERSION`]. Only the desktop app may rebuild it, so
    /// the read half refuses instead of writing (票 #147).
    SchemaTooOld { found: i64, expected: i64 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Sql(e) => write!(f, "sql: {e}"),
            Error::Io(e) => write!(f, "io: {e}"),
            Error::SchemaTooOld { found, expected } => write!(
                f,
                "registry schema version {found} is older than {expected}; open the app once to rebuild it"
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

/// Schema version this crate writes **and** the read half understands.
/// A read-only open refuses anything older; it never writes or rebuilds.
pub const SUPPORTED_SCHEMA_VERSION: i64 = 4;

/// Column order shared by `row_to_record` and every SELECT in read.rs —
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

mod connection;
mod read;
mod write;
#[cfg(test)]
mod tests;

pub use read::{ReadHalf, ReadView};
