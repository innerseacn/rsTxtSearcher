//! Search API types + re-exports; the implementation lives in the child
//! modules: query_build (query/term assembly), literal (precise substring
//! verification) and ranking (scored/fuzzy search, grouping and fan-out).

use std::time::Duration;

use crate::query::ParseError;

mod literal;
mod query_build;
mod ranking;
#[cfg(test)]
mod tests;

pub use query_build::{build_query, export_terms};
pub use ranking::{
    count, search, search_with_total, search_with_total_multi,
    search_with_total_multi_profiled,
};


/// #290: optional per-stage timings for one query. All fields stay zero unless
/// the caller opted in through [`search_with_total_multi_profiled`]; the normal
/// search path allocates nothing and calls no `Instant::now()`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhaseTimings {
    /// Query parse + top-level query assembly.
    pub parse: Duration,
    /// Recall (n-gram / literal shards) plus relevance ranking.
    pub recall_rank: Duration,
    /// Grouping into files, precise-mode verification and doc read-back.
    pub collect: Duration,
}

/// Timing of one library inside a fan-out query.
#[derive(Debug, Clone, Default)]
pub struct LibraryTiming {
    /// Wall time of the whole library query.
    pub total: Duration,
    pub phases: PhaseTimings,
}

/// Timings of one fan-out query: one row per library plus the merge/window step.
#[derive(Debug, Clone, Default)]
pub struct SearchTimings {
    pub libraries: Vec<LibraryTiming>,
    /// Debug-dedup assertion + global sort + windowing.
    pub merge: Duration,
}


/// Verification budget (#92): the number of candidate shards a precise-mode
/// query may read back and `contains`-verify before it stops. Precise recall
/// is deliberately over-broad (n-gram candidates ≫ literal hits — searching
/// 「搜索」 recalls every file containing 「搜」 or 「索」), so an unbounded
/// verification is close to a full-library body scan. Exhausting the budget
/// returns what was verified and flips `total` to a **lower bound** — never a
/// silent cut (ADR-0003, GLOSSARY.md「精准模式」). Same order of magnitude as the
/// IPC result guard.
pub const VERIFY_BUDGET: usize = 20_000;

/// Search mode: precise (literal substring, #92) or fuzzy (n-gram, any position).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Precise,
    Fuzzy,
}

#[derive(Debug, Clone)]
pub struct SearchOptions {
    pub mode: Mode,
    pub limit: usize,
    /// Offset into the ordered result set. The IPC layer always fetches one
    /// full window from offset 0 since #70 (server-side sort/paging retired);
    /// kept for the rank budget and tests.
    pub offset: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            mode: Mode::Precise,
            limit: 20,
            offset: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub path: String,
    pub name: String,
    pub ext: String,
    pub category: String,
    pub mtime_i64: i64,
    pub size: i64,
    pub score: f32,
    /// Matching shards of this file — exact when the path fast field is available
    /// (fresh indexes, #42); lower-bounded otherwise (legacy indexes with no
    /// shard fast column — every doc is a single shard so the count is usually 1).
    pub matched_shards: usize,
    /// True when this hit was proven by reading back stored text — precise
    /// mode always is (literal `contains` verification, #92); fuzzy hits are
    /// pure recall and come back `false`.
    pub verified: bool,
}

/// Outcome of a precise-mode run (#92): the windowed hits, the **total** and
/// whether that total is exact. `total_is_lower_bound` is the machine-readable
/// 「下界口径」 flag the IPC response carries (#92 item 6): when the
/// [`VERIFY_BUDGET`] ran out, `total` counts only the verified candidates and
/// the real number is somewhere above it.
pub struct LiteralSearch {
    pub hits: Vec<Hit>,
    pub total: usize,
    pub total_is_lower_bound: bool,
}

#[derive(Debug)]
pub enum SearchError {
    Parse(ParseError),
    Tantivy(tantivy::TantivyError),
    EmptyQuery,
}

impl SearchError {
    /// Stable machine code for the frontend i18n map (#30 decision 2b). `None`
    /// means "no code" — the caller sends the `Display` text and the UI shows it
    /// verbatim (tantivy / lock errors are not localized, decision 2d).
    pub fn code(&self) -> Option<String> {
        match self {
            SearchError::Parse(e) => Some(e.code()),
            SearchError::EmptyQuery => Some("empty_query".to_string()),
            SearchError::Tantivy(_) => None,
        }
    }
}

impl std::fmt::Display for SearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SearchError::Parse(e) => write!(f, "parse: {e}"),
            SearchError::Tantivy(e) => write!(f, "tantivy: {e}"),
            SearchError::EmptyQuery => write!(f, "empty query"),
        }
    }
}

impl std::error::Error for SearchError {}

impl From<ParseError> for SearchError {
    fn from(e: ParseError) -> Self {
        SearchError::Parse(e)
    }
}

impl From<tantivy::TantivyError> for SearchError {
    fn from(e: tantivy::TantivyError) -> Self {
        SearchError::Tantivy(e)
    }
}

