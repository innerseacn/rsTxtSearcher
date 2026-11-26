//! Read-only operations shared by the CLI and the MCP tools (票 #106).
//!
//! Both entry points call these functions with the same [`crate::params`]
//! structs and serialise the same [`crate::model`] structs. Nothing here writes
//! to the index, the registry, `config.toml`, or the filesystem — preview only
//! reads disk bytes, open/reveal only spawns a viewer.

use std::path::Path;
use std::time::Instant;

use chrono::{DateTime, FixedOffset, Local, NaiveDate, TimeZone};
use rstxt_core::agent_api::{open_all_index_readers, open_index_reader, DataPaths, ReadOnlyRegistry};
use rstxt_core::ext_group::ext_group_for_path;
use rstxt_core::preview::{
    self as core_preview, PreviewReason as CorePreviewReason, PreviewSource as CorePreviewSource,
    SEARCH_GUARD,
};
use rstxt_core::search::{
    export_terms, search_with_total, search_with_total_multi, Mode as CoreMode, SearchOptions,
};
use rstxt_core::unindexed::{self, UnindexedFile, UnindexedGroup};

use crate::error::Error;
use crate::model::{
    CountRow, FailuresOut, HitOut, OpenOut, PreviewOut, PreviewReason, PreviewSource, SearchOut,
    StatsOut, UnindexedDrilldownOut, UnindexedFileOut, UnindexedGroupOut,
};
use crate::params::{
    FailuresParams, Filters, Mode, PreviewParams, SearchParams, SortKey,
};

pub fn search(paths: &DataPaths, params: &SearchParams) -> Result<SearchOut, Error> {
    let mode = params.mode().map_err(Error::usage)?;
    let sort = params.sort_key().map_err(Error::usage)?;
    let filters = params.filters.clone().unwrap_or_default();
    filters.validate().map_err(Error::usage)?;
    let limit = params.limit();
    let offset = params.offset();

    let options = SearchOptions {
        mode: to_core_mode(mode),
        limit: SEARCH_GUARD,
        offset: 0,
    };
    let started = Instant::now();
    let (hits, total, total_is_lower_bound) = if paths.local_index_dirs.is_empty() {
        // No in-place libraries: keep the exact single-library path so the
        // CLI/MCP output stays byte-identical to the pre-stage-3 behaviour.
        let reader = open_index_reader(&paths.index_dir()).map_err(Error::from_core)?;
        search_with_total(&reader, &params.query, &options).map_err(search_error)?
    } else {
        // Main + N in-place libraries: #221's disjoint-root invariant means
        // the merge sums per-library totals and no path can appear in two
        // libraries; only the reader set is new here (stage 3).
        let readers = open_all_index_readers(paths).map_err(Error::from_core)?;
        let refs: Vec<_> = readers.iter().collect();
        search_with_total_multi(&refs, &params.query, &options).map_err(search_error)?
    };
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let terms = export_terms(&params.query, to_core_mode(mode));
    let truncated =
        hits.len() < total || (hits.len() >= SEARCH_GUARD && total_is_lower_bound);

    let mut rows: Vec<HitOut> = hits
        .into_iter()
        .map(|hit| HitOut {
            ext_group: ext_group_for_path(Path::new(&hit.path))
                .as_str()
                .to_string(),
            path: hit.path,
            name: hit.name,
            ext: hit.ext,
            category: hit.category,
            mtime: hit.mtime_i64,
            size: hit.size,
            score: hit.score,
            matched_shards: hit.matched_shards,
            verified: hit.verified,
        })
        .collect();

    if !filters.is_empty() {
        let window = filters.time_range_at(Local::now().fixed_offset());
        rows.retain(|hit| filters.keep(hit, window));
    }
    if let Some((key, asc)) = sort {
        sort_hits(&mut rows, key, asc);
    }
    let filtered_total = rows.len();
    let page = rows.into_iter().skip(offset).take(limit).collect();

    Ok(SearchOut {
        query: params.query.clone(),
        mode: mode.as_str().to_string(),
        hits: page,
        total,
        filtered_total,
        truncated,
        total_is_lower_bound,
        elapsed_ms,
        terms,
        offset,
        limit,
    })
}

pub fn preview(paths: &DataPaths, params: &PreviewParams) -> Result<PreviewOut, Error> {
    let readers = open_all_index_readers(paths).map_err(Error::from_core)?;
    let mut fallback: Option<PreviewOut> = None;
    for reader in &readers {
        let out = preview_of(reader, &params.path, params.offset);
        // A hit may live in any library. Only a library that actually holds
        // the body can serve the preview: container formats (pdf/docx/…) always
        // report `source=Extract` even when their `text` is `None`, so the
        // source alone cannot tell "found here" from "not indexed here".
        // Return the first library with a body; keep the first result as the
        // fallback so an all-miss preview stays the empty result the UI shows.
        // With no in-place libraries this returns the one main-library result,
        // identical to the pre-stage-3 behaviour.
        if out.text.is_some() {
            return Ok(out);
        }
        if fallback.is_none() {
            fallback = Some(out);
        }
    }
    Ok(fallback.expect("open_all_index_readers always returns the main reader"))
}

pub fn stats(paths: &DataPaths) -> Result<StatsOut, Error> {
    let registry =
        ReadOnlyRegistry::open(&paths.registry_path()).map_err(Error::from_core)?;
    let stats = registry.stats().map_err(Error::from_core)?;
    Ok(StatsOut {
        data_dir: paths.data_dir.to_string_lossy().into_owned(),
        index_dir: paths.index_dir().to_string_lossy().into_owned(),
        registry_path: paths.registry_path().to_string_lossy().into_owned(),
        schema_version: stats.schema_version,
        files_total: stats.files_total,
        files_indexed: stats.files_indexed,
        files_failed: stats.files_failed,
        unsupported_total: stats.unsupported_files,
        unsupported_exts: stats.unsupported_exts,
        by_category: stats
            .by_category
            .into_iter()
            .map(|(key, count)| CountRow { key, count })
            .collect(),
        failed_by_reason: stats
            .failed_by_reason
            .into_iter()
            .map(|(key, count)| CountRow { key, count })
            .collect(),
    })
}

/// The five 未索引 groups of 票 #129, the same reading of the two ledgers the UI
/// panel shows (票 #147). The old two-ledger dump is gone: an agent asks the
/// user's question (*why is this file not searchable?*) and gets the user's
/// five answers, with an optional path-ordered drilldown into one of them.
pub fn failures(paths: &DataPaths, params: &FailuresParams) -> Result<FailuresOut, Error> {
    let registry =
        ReadOnlyRegistry::open(&paths.registry_path()).map_err(Error::from_core)?;
    let reader = registry.reader();
    let summary = unindexed::summary(&reader).map_err(Error::from_core)?;
    let total = summary.iter().map(|(_, count)| count).sum();
    let groups: Vec<UnindexedGroupOut> = summary
        .iter()
        .map(|(group, count)| UnindexedGroupOut {
            key: group.as_str().to_string(),
            count: *count,
        })
        .collect();

    let files = match params.group.as_deref() {
        None => None,
        Some(raw) => {
            let key = raw.trim().to_ascii_lowercase();
            let group = UnindexedGroup::from_key(&key).ok_or_else(|| {
                Error::usage(format!(
                    "unknown group '{raw}' (expected parse|encrypted|archive|image|other)"
                ))
            })?;
            let rows = unindexed::files(&reader, group, params.offset(), params.limit())
                .map_err(Error::from_core)?;
            // The summary count is the exact total behind the group; the rows
            // are one window of it.
            let count = summary
                .iter()
                .find(|(g, _)| *g == group)
                .map(|(_, n)| *n)
                .unwrap_or(0);
            Some(UnindexedDrilldownOut {
                group: key,
                rows: rows.iter().map(unindexed_file_out).collect(),
                total: count,
                offset: params.offset(),
            })
        }
    };

    Ok(FailuresOut {
        groups,
        total,
        files,
    })
}

/// Launch the platform opener (`open` / `open -R` / `xdg-open` / `explorer`).
pub fn open(path: &str, reveal: bool) -> Result<OpenOut, Error> {
    if !Path::new(path).exists() {
        return Err(Error::runtime("path_not_found", format!("path not found: {path}")));
    }
    let (program, args) = opener_command(path, reveal);
    std::process::Command::new(program)
        .args(&args)
        .spawn()
        .map_err(|e| Error::runtime("open_failed", format!("{program}: {e}")))?;
    Ok(OpenOut {
        action: if reveal { "reveal" } else { "open" }.to_string(),
        path: path.to_string(),
        launched: true,
    })
}

/// Pure command construction, split out so the platform branch is testable
/// without launching Finder/Explorer in CI.
pub fn opener_command(path: &str, reveal: bool) -> (&'static str, Vec<String>) {
    #[cfg(target_os = "macos")]
    {
        let mut args = Vec::new();
        if reveal {
            args.push("-R".to_string());
        }
        args.push(path.to_string());
        ("open", args)
    }
    #[cfg(target_os = "windows")]
    {
        if reveal {
            ("explorer", vec![format!("/select,{path}")])
        } else {
            ("explorer", vec![path.to_string()])
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // Linux has no portable "reveal" — xdg-open opens the file/parent.
        let _ = reveal;
        ("xdg-open", vec![path.to_string()])
    }
}

fn unindexed_file_out(row: &UnindexedFile) -> UnindexedFileOut {
    UnindexedFileOut {
        name: file_name(&row.path),
        path: row.path.clone(),
        ext: row.ext.clone(),
        group: row.group.as_str().to_string(),
        size: row.size,
        mtime: row.mtime,
        reason: row.reason.map(str::to_string),
        detail: row.detail.clone(),
        failed_at: row.failed_at,
        seen_at: row.seen_at,
    }
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn normalize_ext(raw: &str) -> String {
    raw.trim().trim_start_matches('.').to_ascii_lowercase()
}

fn to_core_mode(mode: Mode) -> CoreMode {
    match mode {
        Mode::Precise => CoreMode::Precise,
        Mode::Fuzzy => CoreMode::Fuzzy,
    }
}

fn search_error(error: rstxt_core::search::SearchError) -> Error {
    let code = error.code().unwrap_or_else(|| "search_failed".to_string());
    Error::Runtime {
        code,
        message: error.to_string(),
    }
}

fn sort_hits(hits: &mut [HitOut], key: SortKey, asc: bool) {
    // `sort_by` is stable: ties keep the backend relevance order, matching the
    // UI's client sort (#71).
    hits.sort_by(|a, b| {
        let order = match key {
            SortKey::Name => a.name.cmp(&b.name),
            SortKey::Path => a.path.cmp(&b.path),
            SortKey::Category => a.category.cmp(&b.category),
            SortKey::Mtime => a.mtime.cmp(&b.mtime),
            SortKey::Size => a.size.cmp(&b.size),
        };
        if asc {
            order
        } else {
            order.reverse()
        }
    });
}

impl Filters {
    /// Reject values the UI could never produce: unknown extension groups,
    /// unknown time presets, malformed custom dates. Checked once per request
    /// so [`Filters::keep`] stays a cheap predicate.
    fn validate(&self) -> Result<(), String> {
        for group in &self.groups {
            let key = normalize_ext(group);
            if !matches!(key.as_str(), "document" | "sheet" | "image" | "other") {
                return Err(format!(
                    "unknown group '{group}' (expected document|sheet|image|other)"
                ));
            }
        }
        match self.time.as_deref() {
            None | Some("") | Some("today") | Some("yesterday") | Some("60d") => {}
            Some(other) => {
                return Err(format!(
                    "unknown time preset '{other}' (expected today|yesterday|60d)"
                ));
            }
        }
        if let Some(value) = self.after.as_deref().filter(|s| !s.trim().is_empty()) {
            parse_day(value).map_err(|e| e.message().to_string())?;
        }
        if let Some(value) = self.before.as_deref().filter(|s| !s.trim().is_empty()) {
            parse_day(value).map_err(|e| e.message().to_string())?;
        }
        Ok(())
    }

    /// Include-only predicate. Dimensions are ANDed; values inside one
    /// dimension are ORed — the same algebra as the UI's result filters.
    fn keep(&self, hit: &HitOut, window: Option<(i64, i64)>) -> bool {
        if let Some(needle) = non_empty(&self.name) {
            if !contains_ci(&hit.name, &needle) {
                return false;
            }
        }
        if let Some(needle) = non_empty(&self.path) {
            if !contains_ci(&hit.path, &needle) {
                return false;
            }
        }
        if !self.groups.is_empty() {
            let matches = self
                .groups
                .iter()
                .any(|group| normalize_ext(group) == hit.ext_group);
            if !matches {
                return false;
            }
        }
        if !self.exts.is_empty() {
            let matches = self
                .exts
                .iter()
                .any(|ext| normalize_ext(ext) == hit.ext);
            if !matches {
                return false;
            }
        }
        if let Some((lo, hi)) = window {
            if hit.mtime < lo || hit.mtime > hi {
                return false;
            }
        }
        if let Some(lo) = self.min_size {
            if hit.size < lo {
                return false;
            }
        }
        if let Some(hi) = self.max_size {
            if hit.size > hi {
                return false;
            }
        }
        true
    }

    /// Validated time window in epoch seconds, evaluated at the injected now.
    /// Production passes Local::now().fixed_offset(); the golden vector test
    /// passes the table's fixed offset, so the same file is reproducible on any
    /// machine and in any timezone.
    ///
    /// The offset stays fixed across the whole computation, which is what makes
    /// the vectors replayable: a DST fold cannot make a midnight ambiguous here.
    /// The table only carries dates inside the offset regime of its now (UTC-4
    /// group = summer, UTC+8 group = no DST); JS resolves an ambiguous local
    /// midnight to the earlier instant (ECMA-262), and a fixed offset maps every
    /// local time exactly once, so both sides land on the same epoch.
    fn time_range_at(&self, now: DateTime<FixedOffset>) -> Option<(i64, i64)> {
        let offset = *now.offset();
        let today = now.date_naive();
        let start_today = local_midnight_at(today, offset);
        let preset = match self.time.as_deref() {
            None | Some("") => None,
            Some("today") => Some((start_today, i64::MAX)),
            Some("yesterday") => {
                let start = today
                    .pred_opt()
                    .map(|day| local_midnight_at(day, offset))
                    .unwrap_or(start_today);
                Some((start, start_today.saturating_sub(1)))
            }
            Some("60d") => Some((now.timestamp().saturating_sub(60 * 86_400), i64::MAX)),
            Some(_) => None,
        };
        let after = self
            .after
            .as_deref()
            .and_then(|s| parse_day(s).ok())
            .map(|day| local_midnight_at(day, offset));
        let before = self.before.as_deref().and_then(|s| parse_day(s).ok());
        let custom = match (after, before) {
            (None, None) => None,
            (Some(start), None) => Some((start, i64::MAX)),
            (None, Some(day)) => {
                let start = local_midnight_at(day, offset);
                Some((start, start.saturating_add(86_399)))
            }
            (Some(start), Some(day)) => {
                let end = local_midnight_at(day, offset);
                Some((start, end.saturating_add(86_399)))
            }
        };
        intersect(preset, custom)
    }
}

fn intersect(a: Option<(i64, i64)>, b: Option<(i64, i64)>) -> Option<(i64, i64)> {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some((al, ah)), Some((bl, bh))) => {
            let lo = al.max(bl);
            let hi = ah.min(bh);
            (lo <= hi).then_some((lo, hi))
        }
    }
}

fn parse_day(value: &str) -> Result<NaiveDate, Error> {
    NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d")
        .map_err(|_| Error::usage(format!("invalid date '{value}' (expected YYYY-MM-DD)")))
}

/// Local midnight of date at offset, in epoch seconds. A fixed offset maps
/// every local time exactly once, so there is no fold to disambiguate; the
/// earlier-instant rule of an ambiguous local midnight is a JS-side property
/// the vector table pins (see time_range_at).
fn local_midnight_at(date: NaiveDate, offset: FixedOffset) -> i64 {
    let naive = date.and_hms_opt(0, 0, 0).expect("midnight is valid");
    offset
        .from_local_datetime(&naive)
        .single()
        .expect("fixed offset maps every local time")
        .timestamp()
}

fn non_empty(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn preview_of(
    reader: &tantivy::IndexReader,
    path: &str,
    offset: Option<u64>,
) -> PreviewOut {
    let core = core_preview::preview_of(reader, path, offset);
    PreviewOut {
        path: path.to_string(),
        text: core.text,
        next_offset: core.next_offset,
        eof: core.eof,
        source: core.source.into(),
        reason: core.reason.map(Into::into),
    }
}

impl From<CorePreviewSource> for PreviewSource {
    fn from(source: CorePreviewSource) -> Self {
        match source {
            CorePreviewSource::Disk => PreviewSource::Disk,
            CorePreviewSource::Extract => PreviewSource::Extract,
            CorePreviewSource::Snapshot => PreviewSource::Snapshot,
        }
    }
}

impl From<CorePreviewReason> for PreviewReason {
    fn from(reason: CorePreviewReason) -> Self {
        match reason {
            CorePreviewReason::Unreadable => PreviewReason::Unreadable,
            CorePreviewReason::NonUtf8 => PreviewReason::NonUtf8,
        }
    }
}

/// Whether two `(lo, hi)` windows overlap at all — used by tests.
#[cfg(test)]
fn overlaps(a: (i64, i64), b: (i64, i64)) -> bool {
    a.0.max(b.0) <= a.1.min(b.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstxt_core::preview::PREVIEW_CHUNK;

    /// Process-unique scratch dir for tests (#140): `pid` + a monotonic
    /// counter (nanos alone can still be read as "may collide" under parallel
    /// load). Pre-cleans a stale leftover so a crashed earlier run cannot
    /// poison the next one.
    fn unique_test_dir(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rstxt-agent-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `remove_dir_all` with short retries (#140): under parallel test load
    /// (WSL and CI) the OS can transiently refuse the removal — the observed
    /// panic was `DirectoryNotEmpty` while the directory's entries were still
    /// being drained. Retrying absorbs it; a real failure still panics.
    fn remove_dir_all_retry(dir: &std::path::Path) {
        use std::time::Duration;
        for attempt in 0..5u32 {
            match std::fs::remove_dir_all(dir) {
                Ok(()) => return,
                Err(_) if attempt < 4 => {
                    std::thread::sleep(Duration::from_millis(50 * u64::from(attempt + 1)));
                }
                Err(e) => panic!(
                    "remove_dir_all({}) failed after retries: {e}",
                    dir.display()
                ),
            }
        }
    }

    /// One fixed instant for every unit test that needs a local clock:
    /// 2026-03-05 02:30:00 at UTC+8 (the vector table's Asia/Shanghai now).
    fn fixed_now() -> DateTime<FixedOffset> {
        FixedOffset::east_opt(8 * 3600)
            .expect("valid offset")
            .timestamp_opt(1_772_649_000, 0)
            .single()
            .expect("valid instant")
    }

    fn hit(name: &str, path: &str, category: &str, group: &str, mtime: i64, size: i64) -> HitOut {
        HitOut {
            path: path.into(),
            name: name.into(),
            ext: name.rsplit('.').next().unwrap_or("").into(),
            category: category.into(),
            ext_group: group.into(),
            mtime,
            size,
            score: 1.0,
            matched_shards: 1,
            verified: true,
        }
    }

    #[test]
    fn filters_and_dimension_values_inside_one_dimension() {
        let filters = Filters {
            name: Some("NOTE".into()),
            groups: vec!["document".into(), "sheet".into()],
            ..Filters::default()
        };
        assert!(filters.keep(&hit("notes.md", "/a/notes.md", "text", "document", 1, 10), filters.time_range_at(fixed_now())));
        assert!(filters.keep(&hit("Notes.xlsx", "/a/Notes.xlsx", "sheet", "sheet", 1, 10), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("notes.png", "/a/notes.png", "image", "image", 1, 10), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("other.md", "/a/other.md", "text", "document", 1, 10), filters.time_range_at(fixed_now())));
    }

    #[test]
    fn ext_filter_accepts_dotted_and_uppercase_forms() {
        let filters = Filters {
            exts: vec![".MD".into()],
            ..Filters::default()
        };
        assert!(filters.keep(&hit("a.md", "/a/a.md", "text", "document", 1, 10), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 10), filters.time_range_at(fixed_now())));
    }

    #[test]
    fn size_bounds_are_inclusive_and_anded() {
        let filters = Filters {
            min_size: Some(10),
            max_size: Some(20),
            ..Filters::default()
        };
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 10), filters.time_range_at(fixed_now())));
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 20), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 9), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 21), filters.time_range_at(fixed_now())));
    }

    #[test]
    fn custom_dates_form_an_inclusive_local_day_window() {
        let filters = Filters {
            after: Some("2026-10-01".into()),
            before: Some("2026-10-01".into()),
            ..Filters::default()
        };
        let (lo, hi) = filters.time_range_at(fixed_now()).unwrap();
        assert_eq!(hi - lo, 86_399);
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", lo, 1), filters.time_range_at(fixed_now())));
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", hi, 1), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", lo - 1, 1), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", hi + 1, 1), filters.time_range_at(fixed_now())));
    }

    #[test]
    fn preset_and_custom_window_intersect() {
        let today = local_midnight_at(fixed_now().date_naive(), *fixed_now().offset());
        let filters = Filters {
            time: Some("today".into()),
            after: Some("2020-01-01".into()),
            ..Filters::default()
        };
        let (lo, hi) = filters.time_range_at(fixed_now()).unwrap();
        assert_eq!(lo, today);
        assert_eq!(hi, i64::MAX);

        let filters = Filters {
            time: Some("yesterday".into()),
            after: Some("2020-01-01".into()),
            before: Some("2020-01-02".into()),
            ..Filters::default()
        };
        assert!(filters.time_range_at(fixed_now()).is_none(), "empty intersection disables the dimension");
    }

    #[test]
    fn filter_validation_rejects_unknown_vocabulary() {
        let filters = Filters {
            groups: vec!["code".into()],
            ..Filters::default()
        };
        assert!(filters.validate().is_err());
        let filters = Filters {
            time: Some("last-week".into()),
            ..Filters::default()
        };
        assert!(filters.validate().is_err());
        let filters = Filters {
            after: Some("10/01/2026".into()),
            ..Filters::default()
        };
        assert!(filters.validate().is_err());
        assert!(Filters::default().validate().is_ok());
    }

    #[test]
    fn sort_is_stable_and_direction_aware() {
        let mut rows = vec![
            hit("b.txt", "/z/b.txt", "text", "document", 20, 2),
            hit("a.txt", "/y/a.txt", "text", "document", 20, 1),
            hit("c.txt", "/x/c.txt", "text", "document", 10, 3),
        ];
        sort_hits(&mut rows, SortKey::Name, true);
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            vec!["a.txt", "b.txt", "c.txt"]
        );
        sort_hits(&mut rows, SortKey::Mtime, false);
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            vec!["a.txt", "b.txt", "c.txt"],
            "equal mtimes keep the input (stable) order"
        );
    }

    #[test]
    fn preview_serves_disk_chunks_and_container_extracts() {
        let dir = unique_test_dir("preview");
        let text = dir.join("a.txt");
        std::fs::write(&text, "hello").unwrap();
        let index_dir = dir.join("index");
        std::fs::create_dir_all(&index_dir).unwrap();
        let index = tantivy::Index::create_in_dir(&index_dir, rstxt_core::schema::build_schema())
            .unwrap();
        rstxt_core::schema::register_tokenizers(&index);
        let reader = index.reader().unwrap();

        let out = preview_of(&reader, text.to_str().unwrap(), None);
        assert_eq!(out.source, PreviewSource::Disk);
        assert_eq!(out.text.as_deref(), Some("hello"));
        assert!(out.eof);
        assert!(out.next_offset.is_none());

        // 票 #151: the CLI/MCP adapter is the core pipeline plus the `path`
        // field — one implementation, not a second copy.
        let core = core_preview::preview_of(&reader, text.to_str().unwrap(), None);
        assert_eq!(out.path, text.to_str().unwrap());
        assert_eq!(out.text, core.text);
        assert_eq!(out.source, PreviewSource::from(core.source));
        assert_eq!(out.reason, core.reason.map(PreviewReason::from));

        let missing = dir.join("gone.txt");
        let out = preview_of(&reader, missing.to_str().unwrap(), None);
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::Unreadable));
        assert!(out.text.is_none());

        let binary = dir.join("b.bin");
        std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
        let out = preview_of(&reader, binary.to_str().unwrap(), None);
        assert_eq!(out.reason, Some(PreviewReason::NonUtf8));

        let container = dir.join("c.pdf");
        std::fs::write(&container, b"%PDF-1.4").unwrap();
        let out = preview_of(&reader, container.to_str().unwrap(), None);
        assert_eq!(out.source, PreviewSource::Extract);
        assert!(out.text.is_none());
        remove_dir_all_retry(&dir);
    }

    #[test]
    fn disk_chunks_resume_at_the_utf8_cut() {
        let dir = unique_test_dir("chunk");
        let path = dir.join("cn.txt");
        let text = "中".repeat((PREVIEW_CHUNK / 3) + 10);
        std::fs::write(&path, &text).unwrap();
        let index_dir = dir.join("index");
        std::fs::create_dir_all(&index_dir).unwrap();
        let index = tantivy::Index::create_in_dir(&index_dir, rstxt_core::schema::build_schema())
            .unwrap();
        rstxt_core::schema::register_tokenizers(&index);
        let reader = index.reader().unwrap();

        let first = preview_of(&reader, path.to_str().unwrap(), None);
        assert_eq!(first.source, PreviewSource::Disk);
        assert!(!first.eof);
        let head = first.text.expect("disk text");
        assert_eq!(head.len(), PREVIEW_CHUNK - (PREVIEW_CHUNK % 3));
        let second = preview_of(&reader, path.to_str().unwrap(), first.next_offset);
        assert!(second.eof);
        let tail = second.text.expect("disk text");
        assert_eq!(
            head.chars().count() + tail.chars().count(),
            text.chars().count()
        );
        remove_dir_all_retry(&dir);
    }

    #[test]
    fn window_intersection_helper_is_inclusive() {
        assert!(overlaps((1, 5), (5, 9)));
        assert!(!overlaps((1, 4), (5, 9)));
    }

    // ---- golden filter vectors (票 #156 / 决策 #145 分支 A) ----

    #[derive(serde::Deserialize)]
    struct VectorTable {
        groups: Vec<VectorGroup>,
    }

    #[derive(serde::Deserialize)]
    struct VectorGroup {
        tz: String,
        #[serde(rename = "utcOffsetSeconds")]
        utc_offset_seconds: i32,
        now: i64,
        cases: Vec<VectorCase>,
    }

    #[derive(serde::Deserialize)]
    struct VectorCase {
        id: String,
        filter: serde_json::Value,
        #[serde(default)]
        unsupported_by: Vec<String>,
        expect: VectorExpect,
        rows: Vec<VectorRow>,
    }

    #[derive(serde::Deserialize)]
    struct VectorExpect {
        time: Option<[Option<i64>; 2]>,
        size: Option<[Option<i64>; 2]>,
    }

    #[derive(serde::Deserialize)]
    struct VectorRow {
        mtime: i64,
        size: i64,
        name: String,
        path: String,
        ext: String,
        #[serde(rename = "extGroup")]
        ext_group: String,
        keep: bool,
    }

    fn vector_table() -> VectorTable {
        let raw = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/filter/vectors.json"
        ))
        .expect("fixtures/filter/vectors.json must exist");
        serde_json::from_str(&raw).expect("vector table must parse")
    }

    /// i64::MAX is this side's open end; the table spells it null.
    fn open_end(hi: i64) -> Option<i64> {
        (hi < i64::MAX).then_some(hi)
    }

    /// The same fixtures/filter/vectors.json the frontend suite replays, fed
    /// through the agent's own Filters surface: identical windows, identical
    /// per-row verdicts. Cases the UI alone can express are registered with
    /// unsupported_by=["agent"] and must be *rejected* by this surface — the
    /// divergence is explicit instead of silent (决策 #145 口径 4).
    #[test]
    fn golden_filter_vectors_match_the_agent_surface() {
        let table = vector_table();
        let zones: Vec<&str> = table.groups.iter().map(|g| g.tz.as_str()).collect();
        assert!(zones.contains(&"Asia/Shanghai"), "vectors: {zones:?}");
        assert!(zones.contains(&"America/New_York"), "vectors: {zones:?}");

        let mut checked = 0usize;
        for group in &table.groups {
            let offset = FixedOffset::east_opt(group.utc_offset_seconds)
                .unwrap_or_else(|| panic!("{}: bad utcOffsetSeconds", group.tz));
            let now = DateTime::from_timestamp(group.now, 0)
                .unwrap_or_else(|| panic!("{}: bad now", group.tz))
                .with_timezone(&offset);
            for case in &group.cases {
                let label = format!("{}/{}", group.tz, case.id);
                let parsed: Result<Filters, _> = serde_json::from_value(case.filter.clone());
                if case.unsupported_by.iter().any(|engine| engine == "agent") {
                    assert!(
                        parsed.is_err(),
                        "{label}: UI-only knobs must be rejected, not silently dropped"
                    );
                    assert!(
                        case.filter.as_object().is_some_and(|object| {
                            ["nameGlob", "nameCase", "exclude", "sizePreset"]
                                .iter()
                                .any(|key| object.contains_key(*key))
                        }),
                        "{label}: unsupported_by agent needs a UI-only knob"
                    );
                    continue;
                }
                let filters = parsed.unwrap_or_else(|e| panic!("{label}: {e}"));
                filters.validate().unwrap_or_else(|e| panic!("{label}: {e}"));
                let window = filters.time_range_at(now);
                assert_eq!(
                    window.map(|(lo, hi)| [Some(lo), open_end(hi)]),
                    case.expect.time,
                    "{label}: time window"
                );
                let size = match (filters.min_size, filters.max_size) {
                    (None, None) => None,
                    (lo, hi) => Some([Some(lo.unwrap_or(0)), hi]),
                };
                assert_eq!(size, case.expect.size, "{label}: size window");
                for row in &case.rows {
                    let hit = HitOut {
                        path: row.path.clone(),
                        name: row.name.clone(),
                        ext: row.ext.clone(),
                        category: String::new(),
                        ext_group: row.ext_group.clone(),
                        mtime: row.mtime,
                        size: row.size,
                        score: 1.0,
                        matched_shards: 1,
                        verified: true,
                    };
                    assert_eq!(
                        filters.keep(&hit, window),
                        row.keep,
                        "{label}: row {}",
                        row.path
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 0, "no agent-runnable vector case");
    }

    // ---- #201 stage 3: CLI/MCP search fan-out over in-place libraries ----

    fn index_dir_with(data_dir: &std::path::Path, docs: &[(&str, &str)]) {
        let index_dir = data_dir.join("index");
        std::fs::create_dir_all(&index_dir).unwrap();
        let index =
            tantivy::Index::create_in_dir(&index_dir, rstxt_core::schema::build_schema()).unwrap();
        rstxt_core::schema::register_tokenizers(&index);
        let mut writer = rstxt_core::indexer::Indexer::new(index, 1, 15_000_000).unwrap();
        for (i, (path, body)) in docs.iter().enumerate() {
            let record = rstxt_core::registry::FileRecord {
                path: (*path).into(),
                ext: "txt".into(),
                category: "text".into(),
                mtime_i64: 1_700_000_000 + i as i64,
                size: body.len() as i64,
                indexed_at: Some(1_700_000_100),
                status: rstxt_core::registry::FileStatus::Indexed,
                fail_detail: None,
                failed_at: None,
            };
            writer.upsert(&record, body).unwrap();
        }
        writer.commit().unwrap();
    }

    #[test]
    fn search_without_local_libraries_keeps_the_single_library_path() {
        let dir = unique_test_dir("single");
        let main_dir = dir.join("main");
        index_dir_with(&main_dir, &[("/only/main.txt", "singlelibtoken")]);
        let paths = DataPaths::at(&main_dir);
        assert!(paths.local_index_dirs.is_empty());
        let params = SearchParams {
            query: "singlelibtoken".into(),
            mode: None,
            limit: None,
            offset: None,
            sort: None,
            filters: None,
        };
        let out = search(&paths, &params).unwrap();
        assert_eq!(out.total, 1);
        assert_eq!(out.hits.len(), 1);
        assert_eq!(out.hits[0].path, "/only/main.txt");
        remove_dir_all_retry(&dir);
    }

    #[test]
    fn search_fans_out_to_in_place_libraries_and_sums_totals() {
        // #219/#221 make disjoint index roots a config-time invariant, so the
        // fast merge in `search_with_total_multi` no longer de-duplicates by
        // path across libraries — the libraries cannot share a path. The old
        // "mirrored path counted once" fixture used an illegal (overlapping)
        // configuration; use isolated paths and assert the direct sum instead.
        let dir = unique_test_dir("fanout");
        let main_dir = dir.join("main");
        let local = dir.join("local").join(".rstxt-index");
        index_dir_with(&main_dir, &[("/m/main.txt", "agentfanouttoken")]);
        index_dir_with(
            &local,
            &[
                ("/l/main-copy.txt", "agentfanouttoken"),
                ("/l/only.txt", "agentfanouttoken"),
            ],
        );
        let paths = DataPaths::at_with_local_dirs(&main_dir, [local]);
        let params = SearchParams {
            query: "agentfanouttoken".into(),
            mode: None,
            limit: None,
            offset: None,
            sort: None,
            filters: None,
        };

        let out = search(&paths, &params).unwrap();
        assert_eq!(out.total, 3, "disjoint libraries: main(1) + local(2) = 3");
        let mut got: Vec<&str> = out.hits.iter().map(|hit| hit.path.as_str()).collect();
        got.sort();
        assert_eq!(got, vec!["/l/main-copy.txt", "/l/only.txt", "/m/main.txt"]);
        assert_eq!(out.filtered_total, 3);

        // The fan-out path must work in both query modes; a precise-only
        // regression test would leave the TopDocs collector unproven.
        let fuzzy = SearchParams {
            mode: Some("fuzzy".into()),
            query: "agentfanouttoken".into(),
            limit: None,
            offset: None,
            sort: None,
            filters: None,
        };
        let out = search(&paths, &fuzzy).unwrap();
        assert_eq!(out.total, 3, "fuzzy fan-out keeps the same sum total");
        assert!(!out.hits.is_empty(), "fuzzy fan-out must actually match via TopDocs");
        remove_dir_all_retry(&dir);
    }

    // ---- #212 review: preview path resolution across libraries ----

    #[test]
    fn preview_locates_a_container_body_only_indexed_in_an_in_place_library() {
        // Container formats always report `source=Extract` even when the
        // library holds no body for the path. A pdf that lives only in an
        // in-place library must not be mistaken for a hit in the main library
        // (the main library returns `Extract`/`text=None` and the old predicate
        // returned it immediately, producing an empty preview).
        let dir = unique_test_dir("preview-local-hit");
        let main_dir = dir.join("main");
        let local = dir.join("local").join(".rstxt-index");
        let pdf = "/docs/only-in-local.pdf";
        let local_body = "LOCAL 就地库抽取正文\n";
        // The main library indexes an unrelated doc; it has no row for `pdf`.
        index_dir_with(&main_dir, &[("/docs/unrelated.txt", "not the pdf")]);
        index_dir_with(&local, &[(pdf, local_body)]);
        let paths = DataPaths::at_with_local_dirs(&main_dir, [local]);
        let params = PreviewParams {
            path: pdf.into(),
            offset: None,
        };

        let out = preview(&paths, &params).unwrap();
        assert_eq!(out.source, PreviewSource::Extract);
        assert_eq!(
            out.text.as_deref(),
            Some(local_body),
            "main returns text=None; the first library holding a body must win"
        );
        assert!(out.eof);
        remove_dir_all_retry(&dir);
    }

    #[test]
    fn preview_keeps_the_main_body_when_both_libraries_hold_it() {
        // Byte-for-byte regression: when the main library already holds the
        // body, the first hit (main) is still returned unchanged.
        let dir = unique_test_dir("preview-main-hit");
        let main_dir = dir.join("main");
        let local = dir.join("local").join(".rstxt-index");
        let pdf = "/docs/shared.pdf";
        let main_body = "MAIN 主库抽取正文\n";
        index_dir_with(&main_dir, &[(pdf, main_body)]);
        index_dir_with(&local, &[(pdf, "LOCAL 另一份正文\n")]);
        let paths = DataPaths::at_with_local_dirs(&main_dir, [local]);
        let params = PreviewParams {
            path: pdf.into(),
            offset: None,
        };

        let out = preview(&paths, &params).unwrap();
        assert_eq!(out.source, PreviewSource::Extract);
        assert_eq!(
            out.text.as_deref(),
            Some(main_body),
            "main is the first library with a body"
        );
        remove_dir_all_retry(&dir);
    }
}
