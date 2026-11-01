//! Shared JSON output model (票 #106). Field names mirror the UI IPC DTOs where
//! they exist (`HitOut`, `PreviewOut`, `FailedFileOut`, `UnsupportedExtOut`,
//! `UnsupportedFileOut`) so the agent surface is a second view of one contract,
//! not a second contract.

use serde::Serialize;

/// One search hit. Extends the UI's [`HitOut`] with the diagnostics the UI
/// drops (`score`, `matched_shards`, `verified`) — everything else is field-for-
/// field identical.
#[derive(Debug, Clone, Serialize)]
pub struct HitOut {
    pub path: String,
    pub name: String,
    pub ext: String,
    pub category: String,
    /// Result-filter group (`document`/`sheet`/`image`/`other`) — NOT the
    /// index `category` field (GLOSSARY.md「扩展名分组」).
    pub ext_group: String,
    pub mtime: i64,
    pub size: i64,
    pub score: f32,
    pub matched_shards: usize,
    pub verified: bool,
}

/// `search` output. `total` / `truncated` / `total_is_lower_bound` /
/// `elapsed_ms` / `terms` carry the same meaning as the UI `SearchOut`.
/// `filtered_total` counts matches after result filters but before paging,
/// which is the number to use with `offset`/`limit`.
#[derive(Debug, Clone, Serialize)]
pub struct SearchOut {
    pub query: String,
    pub mode: String,
    pub hits: Vec<HitOut>,
    /// Distinct files matching the query **before** result filters (same as
    /// the UI counter).
    pub total: usize,
    /// Distinct files left after result filters, before paging.
    pub filtered_total: usize,
    /// The 20,000-row fetch guard cut the result set, or the precise-verify
    /// budget ran out at the cap — never a silent truncation (#70/#92).
    pub truncated: bool,
    pub total_is_lower_bound: bool,
    pub elapsed_ms: u64,
    pub terms: Vec<String>,
    pub offset: usize,
    pub limit: usize,
}

/// Where preview text came from (ADR-0004), identical to the UI enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewSource {
    Disk,
    Extract,
    Snapshot,
}

/// Why a preview fell back to the index snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewReason {
    Unreadable,
    NonUtf8,
}

/// `preview` output — same fields and chunk semantics as the UI `PreviewOut`.
#[derive(Debug, Clone, Serialize)]
pub struct PreviewOut {
    pub path: String,
    /// `None` when the index holds no body for the path.
    pub text: Option<String>,
    /// Byte offset of the next disk chunk; absent at eof and for one-shots.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u64>,
    pub eof: bool,
    pub source: PreviewSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<PreviewReason>,
}

/// One `(key, count)` pair, used for the grouped stats breakdowns.
#[derive(Debug, Clone, Serialize)]
pub struct CountRow {
    pub key: String,
    pub count: usize,
}

/// `stats` output.
#[derive(Debug, Clone, Serialize)]
pub struct StatsOut {
    pub data_dir: String,
    pub index_dir: String,
    pub registry_path: String,
    pub schema_version: i64,
    pub files_total: usize,
    pub files_indexed: usize,
    pub files_failed: usize,
    pub unsupported_total: usize,
    pub unsupported_exts: usize,
    pub by_category: Vec<CountRow>,
    /// Stable `fail_reason` keys (`parse` / `too_large` / `timeout` / — since
    /// #129 — `encrypted`). The JSON shape is unchanged; new keys may appear
    /// over time, so consumers must treat an unknown key as "broken, not
    /// indexed", never drop it.
    pub failed_by_reason: Vec<CountRow>,
}

/// One recorded extraction failure, field-for-field the UI's `FailedFileOut`.
#[derive(Debug, Clone, Serialize)]
pub struct FailedFileOut {
    pub name: String,
    pub path: String,
    pub ext: String,
    pub category: String,
    /// Since #129 this can also read `"encrypted"` — same conservative rule
    /// as `StatsOut::failed_by_reason` for keys a consumer does not know.
    pub reason: String,
    pub detail: Option<String>,
    pub mtime: i64,
    pub size: i64,
    pub failed_at: Option<i64>,
}

/// One row of the coverage rollup, same as the UI's `UnsupportedExtOut`.
#[derive(Debug, Clone, Serialize)]
pub struct UnsupportedExtOut {
    pub ext: String,
    pub count: usize,
    pub last_seen: i64,
}

/// One unsupported file, same as the UI's `UnsupportedFileOut`.
#[derive(Debug, Clone, Serialize)]
pub struct UnsupportedFileOut {
    pub name: String,
    pub path: String,
    pub ext: String,
    pub size: i64,
    pub mtime: i64,
    pub seen_at: i64,
}

/// Path drilldown under one extension (only present when `ext` was given).
#[derive(Debug, Clone, Serialize)]
pub struct UnsupportedDrilldownOut {
    pub ext: String,
    pub rows: Vec<UnsupportedFileOut>,
    pub total: usize,
    pub offset: usize,
}

/// `failures` output — the two mutually exclusive ledgers of 票 #98, in one
/// report so an agent gets the whole picture in one call.
#[derive(Debug, Clone, Serialize)]
pub struct FailuresOut {
    pub failed: Vec<FailedFileOut>,
    pub failed_total: usize,
    pub unsupported_exts: Vec<UnsupportedExtOut>,
    pub unsupported_total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsupported_files: Option<UnsupportedDrilldownOut>,
}

/// `open` / `reveal` output.
#[derive(Debug, Clone, Serialize)]
pub struct OpenOut {
    pub action: String,
    pub path: String,
    pub launched: bool,
}
