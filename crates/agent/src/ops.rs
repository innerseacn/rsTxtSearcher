//! Read-only operations shared by the CLI and the MCP tools (票 #106).
//!
//! Both entry points call these functions with the same [`crate::params`]
//! structs and serialise the same [`crate::model`] structs. Nothing here writes
//! to the index, the registry, `config.toml`, or the filesystem — preview only
//! reads disk bytes, open/reveal only spawns a viewer.

use std::path::Path;
use std::time::Instant;

use chrono::{Local, NaiveDate, TimeZone};
use rstxt_core::agent_api::{open_index_reader, DataPaths, ReadOnlyRegistry};
use rstxt_core::category::{category_for_path, is_delimited_sheet, Category};
use rstxt_core::ext_group::ext_group_for_path;
use rstxt_core::indexer::get_stored_content;
use rstxt_core::registry::{FileRecord, FileStatus};
use rstxt_core::search::{export_terms, search_with_total, Mode as CoreMode, SearchOptions};

use crate::error::Error;
use crate::model::{
    CountRow, FailedFileOut, FailuresOut, HitOut, OpenOut, PreviewOut, PreviewReason,
    PreviewSource, SearchOut, StatsOut, UnsupportedDrilldownOut, UnsupportedExtOut,
    UnsupportedFileOut,
};
use crate::params::{
    FailuresParams, Filters, Mode, PreviewParams, SearchParams, SortKey,
};

/// Same ceiling as the UI (`ipc.rs::SEARCH_GUARD`): the agent fetches one full
/// window from offset 0 and pages client-side, exactly like the UI since #70.
const FETCH_LIMIT: usize = 20_000;

/// Disk preview chunk, same as the UI (`ipc.rs::PREVIEW_CHUNK`).
const PREVIEW_CHUNK: usize = 256 * 1024;

pub fn search(paths: &DataPaths, params: &SearchParams) -> Result<SearchOut, Error> {
    let mode = params.mode().map_err(Error::usage)?;
    let sort = params.sort_key().map_err(Error::usage)?;
    let filters = params.filters.clone().unwrap_or_default();
    filters.validate().map_err(Error::usage)?;
    let limit = params.limit();
    let offset = params.offset();

    let reader = open_index_reader(&paths.index_dir()).map_err(Error::from_core)?;
    let options = SearchOptions {
        mode: to_core_mode(mode),
        limit: FETCH_LIMIT,
        offset: 0,
    };
    let started = Instant::now();
    let (hits, total, total_is_lower_bound) =
        search_with_total(&reader, &params.query, &options).map_err(search_error)?;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let terms = export_terms(&params.query, to_core_mode(mode));
    let truncated =
        hits.len() < total || (hits.len() >= FETCH_LIMIT && total_is_lower_bound);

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
        let window = filters.time_range();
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
    let reader = open_index_reader(&paths.index_dir()).map_err(Error::from_core)?;
    Ok(preview_of(&reader, &params.path, params.offset))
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

pub fn failures(paths: &DataPaths, params: &FailuresParams) -> Result<FailuresOut, Error> {
    let registry =
        ReadOnlyRegistry::open(&paths.registry_path()).map_err(Error::from_core)?;
    let failed = registry
        .failed_files(params.limit(), params.offset())
        .map_err(Error::from_core)?;
    let failed_total = registry.count_failed().map_err(Error::from_core)?;
    let unsupported_exts = registry.unsupported_exts().map_err(Error::from_core)?;
    let unsupported_total = registry
        .count_unsupported_files()
        .map_err(Error::from_core)?;

    let unsupported_files = match &params.ext {
        None => None,
        Some(raw) => {
            let ext = normalize_ext(raw);
            let rows = registry
                .unsupported_files(&ext, params.drill_limit(), params.drill_offset())
                .map_err(Error::from_core)?;
            let total = registry
                .count_unsupported_files_for_ext(&ext)
                .map_err(Error::from_core)?;
            Some(UnsupportedDrilldownOut {
                ext,
                rows: rows.iter().map(unsupported_file_out).collect(),
                total,
                offset: params.drill_offset(),
            })
        }
    };

    Ok(FailuresOut {
        failed: failed.iter().map(failed_file_out).collect(),
        failed_total,
        unsupported_exts: unsupported_exts.iter().map(unsupported_ext_out).collect(),
        unsupported_total,
        unsupported_files,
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

fn failed_file_out(record: &FileRecord) -> FailedFileOut {
    let reason = match &record.status {
        FileStatus::Failed(reason) => reason.as_str().to_string(),
        FileStatus::Indexed => "indexed".to_string(),
    };
    FailedFileOut {
        name: file_name(&record.path),
        path: record.path.clone(),
        ext: record.ext.clone(),
        category: record.category.clone(),
        reason,
        detail: record.fail_detail.clone(),
        mtime: record.mtime_i64,
        size: record.size,
        failed_at: record.failed_at,
    }
}

fn unsupported_ext_out(row: &rstxt_core::registry::UnsupportedExt) -> UnsupportedExtOut {
    UnsupportedExtOut {
        ext: row.ext.clone(),
        count: row.count,
        last_seen: row.last_seen,
    }
}

fn unsupported_file_out(row: &rstxt_core::registry::UnsupportedFile) -> UnsupportedFileOut {
    UnsupportedFileOut {
        name: file_name(&row.path),
        path: row.path.clone(),
        ext: row.ext.clone(),
        size: row.size,
        mtime: row.mtime,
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

    /// Validated time window in local-time epoch seconds. Custom dates and a
    /// preset intersect, exactly like the UI; an empty intersection disables
    /// the dimension (again the UI behaviour).
    fn time_range(&self) -> Option<(i64, i64)> {
        let preset = match self.time.as_deref() {
            None => None,
            Some("") => None,
            Some("today") => {
                let start = local_midnight(Local::now().date_naive());
                Some((start, i64::MAX))
            }
            Some("yesterday") => {
                let today = Local::now().date_naive();
                let start = local_midnight(today.pred_opt().unwrap_or(today));
                Some((start, local_midnight(today).saturating_sub(1)))
            }
            Some("60d") => {
                let now = Local::now().timestamp();
                Some((now.saturating_sub(60 * 86_400), i64::MAX))
            }
            Some(_) => None,
        };
        let after = self.after.as_deref().and_then(|s| parse_day(s).ok());
        let before = self.before.as_deref().and_then(|s| parse_day(s).ok());
        let custom = match (after, before) {
            (None, None) => None,
            (Some(start), None) => Some((start, i64::MAX)),
            (None, Some(day)) => Some((day, day.saturating_add(86_399))),
            (Some(start), Some(day)) => {
                Some((start, day.saturating_add(86_399)))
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

fn parse_day(value: &str) -> Result<i64, Error> {
    let date = NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d").map_err(|_| {
        Error::usage(format!(
            "invalid date '{value}' (expected YYYY-MM-DD)"
        ))
    })?;
    Ok(local_midnight(date))
}

fn local_midnight(date: NaiveDate) -> i64 {
    let naive = date.and_hms_opt(0, 0, 0).expect("midnight is valid");
    match Local.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) => dt.timestamp(),
        chrono::LocalResult::Ambiguous(a, b) => a.timestamp().min(b.timestamp()),
        // A DST jump can erase local midnight; fall back to 00:00 UTC — a
        // one-day bound is still honest, only the boundary shifts by the gap.
        chrono::LocalResult::None => naive.and_utc().timestamp(),
    }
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
    if !serves_disk_text(path) {
        return one_shot(reader, path, PreviewSource::Extract, None);
    }
    match read_disk_chunk(path, offset.unwrap_or(0)) {
        Ok(chunk) => PreviewOut {
            path: path.to_string(),
            text: Some(chunk.text),
            next_offset: chunk.next_offset,
            eof: chunk.eof,
            source: PreviewSource::Disk,
            reason: None,
        },
        Err(ChunkError::NonUtf8) => one_shot(
            reader,
            path,
            PreviewSource::Snapshot,
            Some(PreviewReason::NonUtf8),
        ),
        Err(ChunkError::Io) => one_shot(
            reader,
            path,
            PreviewSource::Snapshot,
            Some(PreviewReason::Unreadable),
        ),
    }
}

fn serves_disk_text(path: &str) -> bool {
    let path = Path::new(path);
    match category_for_path(path) {
        Category::Word | Category::Slides | Category::Pdf => false,
        Category::Sheet => is_delimited_sheet(path),
        _ => true,
    }
}

fn one_shot(
    reader: &tantivy::IndexReader,
    path: &str,
    source: PreviewSource,
    reason: Option<PreviewReason>,
) -> PreviewOut {
    PreviewOut {
        path: path.to_string(),
        text: get_stored_content(reader, path),
        next_offset: None,
        eof: true,
        source,
        reason,
    }
}

struct DiskChunk {
    text: String,
    next_offset: Option<u64>,
    eof: bool,
}

enum ChunkError {
    NonUtf8,
    Io,
}

fn read_disk_chunk(path: &str, offset: u64) -> Result<DiskChunk, ChunkError> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(path).map_err(|_| ChunkError::Io)?;
    if offset > 0 {
        file.seek(SeekFrom::Start(offset)).map_err(|_| ChunkError::Io)?;
    }
    let file_len = file.metadata().map_err(|_| ChunkError::Io)?.len();
    let mut buf = vec![0u8; PREVIEW_CHUNK];
    let mut filled = 0usize;
    while filled < PREVIEW_CHUNK {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ChunkError::Io),
        }
    }
    let buf = &buf[..filled];
    let full = filled == PREVIEW_CHUNK;
    let end = match std::str::from_utf8(buf) {
        Ok(_) => filled,
        Err(e) if full && e.valid_up_to() > 0 => e.valid_up_to(),
        Err(_) => return Err(ChunkError::NonUtf8),
    };
    let eof = end == filled && offset + filled as u64 >= file_len;
    Ok(DiskChunk {
        text: String::from_utf8(buf[..end].to_vec()).expect("prefix validated above"),
        next_offset: if eof {
            None
        } else {
            Some(offset + end as u64)
        },
        eof,
    })
}

/// Whether two `(lo, hi)` windows overlap at all — used by tests.
#[cfg(test)]
fn overlaps(a: (i64, i64), b: (i64, i64)) -> bool {
    a.0.max(b.0) <= a.1.min(b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(filters.keep(&hit("notes.md", "/a/notes.md", "text", "document", 1, 10), filters.time_range()));
        assert!(filters.keep(&hit("Notes.xlsx", "/a/Notes.xlsx", "sheet", "sheet", 1, 10), filters.time_range()));
        assert!(!filters.keep(&hit("notes.png", "/a/notes.png", "image", "image", 1, 10), filters.time_range()));
        assert!(!filters.keep(&hit("other.md", "/a/other.md", "text", "document", 1, 10), filters.time_range()));
    }

    #[test]
    fn ext_filter_accepts_dotted_and_uppercase_forms() {
        let filters = Filters {
            exts: vec![".MD".into()],
            ..Filters::default()
        };
        assert!(filters.keep(&hit("a.md", "/a/a.md", "text", "document", 1, 10), filters.time_range()));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 10), filters.time_range()));
    }

    #[test]
    fn size_bounds_are_inclusive_and_anded() {
        let filters = Filters {
            min_size: Some(10),
            max_size: Some(20),
            ..Filters::default()
        };
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 10), filters.time_range()));
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 20), filters.time_range()));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 9), filters.time_range()));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 21), filters.time_range()));
    }

    #[test]
    fn custom_dates_form_an_inclusive_local_day_window() {
        let filters = Filters {
            after: Some("2026-10-01".into()),
            before: Some("2026-10-01".into()),
            ..Filters::default()
        };
        let (lo, hi) = filters.time_range().unwrap();
        assert_eq!(hi - lo, 86_399);
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", lo, 1), filters.time_range()));
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", hi, 1), filters.time_range()));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", lo - 1, 1), filters.time_range()));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", hi + 1, 1), filters.time_range()));
    }

    #[test]
    fn preset_and_custom_window_intersect() {
        let today = local_midnight(Local::now().date_naive());
        let filters = Filters {
            time: Some("today".into()),
            after: Some("2020-01-01".into()),
            ..Filters::default()
        };
        let (lo, hi) = filters.time_range().unwrap();
        assert_eq!(lo, today);
        assert_eq!(hi, i64::MAX);

        let filters = Filters {
            time: Some("yesterday".into()),
            after: Some("2020-01-01".into()),
            before: Some("2020-01-02".into()),
            ..Filters::default()
        };
        assert!(filters.time_range().is_none(), "empty intersection disables the dimension");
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
        let first = read_disk_chunk(path.to_str().unwrap(), 0).ok().unwrap();
        assert!(!first.eof);
        assert_eq!(first.text.len(), PREVIEW_CHUNK - (PREVIEW_CHUNK % 3));
        let next = first.next_offset.unwrap();
        let second = read_disk_chunk(path.to_str().unwrap(), next).ok().unwrap();
        assert!(second.eof);
        assert_eq!(
            first.text.chars().count() + second.text.chars().count(),
            text.chars().count()
        );
        remove_dir_all_retry(&dir);
    }

    #[test]
    fn window_intersection_helper_is_inclusive() {
        assert!(overlaps((1, 5), (5, 9)));
        assert!(!overlaps((1, 4), (5, 9)));
    }
}
