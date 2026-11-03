//! Shared JSON output model (票 #106). Field names mirror the UI IPC DTOs where
//! they exist (`HitOut`, `PreviewOut`, `UnindexedGroupOut`,
//! `UnindexedFileOut`) so the agent surface is a second view of one contract,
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

/// One group of the 「未索引文件」 panel (#129): the stable machine key
/// (`parse` | `encrypted` | `archive` | `image` | `other`) plus its exact
/// count — the same five groups and display order the UI renders.
#[derive(Debug, Clone, Serialize)]
pub struct UnindexedGroupOut {
    pub key: String,
    pub count: usize,
}

/// One file behind a group, unified across the two ledgers: a failure row
/// fills `reason`/`detail`/`failed_at`, a coverage row fills `seen_at`.
/// Field-for-field the UI's `UnindexedFileOut`.
#[derive(Debug, Clone, Serialize)]
pub struct UnindexedFileOut {
    pub name: String,
    pub path: String,
    pub ext: String,
    /// The group the row was asked for, echoed so consumers can badge rows.
    pub group: String,
    pub size: i64,
    pub mtime: i64,
    /// Failure ledger only: the stable `fail_reason` key.
    pub reason: Option<String>,
    /// Failure ledger only: the parser's human-readable excerpt.
    pub detail: Option<String>,
    /// Failure ledger only: when the failure was recorded.
    pub failed_at: Option<i64>,
    /// Coverage ledger only: when the scanner last saw the file.
    pub seen_at: Option<i64>,
}

/// Path drilldown under one group (present only when `group` was given).
#[derive(Debug, Clone, Serialize)]
pub struct UnindexedDrilldownOut {
    pub group: String,
    pub rows: Vec<UnindexedFileOut>,
    /// Files behind the group in total, not the window size.
    pub total: usize,
    pub offset: usize,
}

/// `failures` output — the five groups of 票 #129, the same reading of the two
/// ledgers (extraction failures vs. formats with no extractor) the UI panel
/// shows, so an agent asks the question the user asks: *why is this file not
/// searchable?* 票 #147 replaced the raw two-ledger dump with this shape and
/// keeps no legacy form.
#[derive(Debug, Clone, Serialize)]
pub struct FailuresOut {
    pub groups: Vec<UnindexedGroupOut>,
    /// Files behind all five groups (both ledgers, no double counting).
    pub total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<UnindexedDrilldownOut>,
}

/// `open` / `reveal` output.
#[derive(Debug, Clone, Serialize)]
pub struct OpenOut {
    pub action: String,
    pub path: String,
    pub launched: bool,
}
