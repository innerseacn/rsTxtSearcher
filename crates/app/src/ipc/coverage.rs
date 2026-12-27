use rstxt_core::unindexed::CoverageReport;
#[cfg(test)]
use rstxt_core::unindexed::UnindexedSource;
use rstxt_service::scanner::UpdateOutcome;
use rstxt_service::service::{ReparseError, Service, UnlockError};
use serde::Serialize;
use tauri::State;

use super::AppState;

/// One group of the 未索引文件 panel (#129): the stable machine key (also the
/// i18n key suffix and the `unindexed_files` argument) plus its exact count.
#[derive(Debug, Clone, Serialize)]
pub struct UnindexedGroupOut {
    /// `parse` | `encrypted` | `archive` | `image` | `other`.
    pub key: String,
    pub count: usize,
}

/// One file behind a panel group, unified across the two ledgers: a failure
/// row fills `reason`/`detail`/`failed_at`, a coverage row fills `seen_at`.
#[derive(Debug, Clone, Serialize)]
pub struct UnindexedFileOut {
    pub name: String,
    pub path: String,
    pub ext: String,
    /// The group the row was asked for, echoed so the UI can badge rows.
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
    /// #299: which source produced this row — `failed` | `coverage` |
    /// `no_text_layer`. The UI uses it to tell an indexed scanned PDF apart
    /// from an image that simply has no extractor.
    pub source: String,
}

/// Drilldown window per page (票 #98); the CSV export is not paged.
const UNSUPPORTED_PAGE_LIMIT: usize = 50;

/// The 未索引文件 panel's five headline counts (#129), always all five groups
/// in display order (解析失败 / 加密 / 压缩包 / 图片 / 其它不支持) — zero
/// counts are real facts, not omissions. A projection of the coverage-report
/// Module's summary view, read-time from the two ledgers; no count borrows
/// from another.
#[tauri::command]
pub fn unindexed_summary(state: State<'_, AppState>) -> Result<Vec<UnindexedGroupOut>, String> {
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Ok(Vec::new());
    };
    Ok(coverage_report(s)?
        .summary()
        .into_iter()
        .map(|(group, count)| UnindexedGroupOut {
            key: group.as_str().to_string(),
            count,
        })
        .collect())
}

/// Build the one coverage-report Module from the Service's unified deep read
/// model (#306/#312). The five groups partition the same row set; collecting
/// them here means the summary, the paged drilldown and the CSV export all
/// derive from this single Module instead of each re-assembling its own DTO.
/// When a scan owns the scanner the Service returns no rows (the panel shows
/// its Busy line); otherwise one read feeds all three views from the same row
/// set.
fn coverage_report(s: &Service) -> Result<CoverageReport, String> {
    let rows = s.unindexed_rows_all().map_err(|e| e.to_string())?;
    Ok(CoverageReport::new(rows))
}

/// A limit at or above this asks for every row of a group (the export path in
/// failures.ts uses Number.MAX_SAFE_INTEGER); a smaller one is a drilldown
/// page. Both go through the same Module: export uses its unpaged view, the
/// drilldown its paged one, so the two sets can never drift.
const UNINDEXED_EXPORT_ALL: usize = 1_000_000_000;

/// Project one row of the coverage-report Module to its IPC DTO. The source
/// marker is read from the single UnindexedSource enum, never re-guessed from
/// the group or extension (#299/#306).
fn unindexed_file_out(f: rstxt_core::UnindexedFile) -> UnindexedFileOut {
    let name = std::path::Path::new(&f.path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| f.path.clone());
    UnindexedFileOut {
        name,
        path: f.path,
        ext: f.ext,
        group: f.group.as_str().to_string(),
        size: f.size,
        mtime: f.mtime,
        reason: f.reason.map(str::to_string),
        detail: f.detail,
        failed_at: f.failed_at,
        seen_at: f.seen_at,
        source: f.source.as_str().to_string(),
    }
}

/// One window of the files behind a clicked panel group (#129), or every row
/// when the caller asks for the export set. Both are views of the same Module:
/// the caller pages without a second source of truth, and the CSV written by
/// the UI is exactly the export view of this same row set.
#[tauri::command]
pub fn unindexed_files(
    state: State<'_, AppState>,
    group: String,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<Vec<UnindexedFileOut>, String> {
    let parsed = rstxt_core::UnindexedGroup::from_key(&group)
        .ok_or_else(|| format!("unknown unindexed group: {group}"))?;
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Ok(Vec::new());
    };
    let report = coverage_report(s)?;
    let limit = limit.unwrap_or(UNSUPPORTED_PAGE_LIMIT);
    let rows = if limit >= UNINDEXED_EXPORT_ALL {
        report.export_rows(parsed)
    } else {
        report.page(parsed, offset.unwrap_or(0), limit)
    };
    Ok(rows.into_iter().map(unindexed_file_out).collect())
}

#[tauri::command]
pub fn scan_now(state: State<'_, AppState>) -> Result<bool, String> {
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    Ok(slot.as_ref().map(|s| s.scan_now()).unwrap_or(false))
}

/// #345: cancel the current scan round without shutting down watcher/scheduler.
/// Returns whether a scan was in progress.
#[tauri::command]
pub fn cancel_scan(state: State<'_, AppState>) -> Result<bool, String> {
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    Ok(slot.as_ref().map(|s| s.cancel_scan()).unwrap_or(false))
}

/// One unlock attempt's result. `indexed` is what the UI keys on (refresh the
/// panel, the file is searchable now); `outcome` carries the scanner's raw
/// verdict for the other cases.
#[derive(Debug, Clone, Serialize)]
pub struct UnlockOut {
    pub indexed: bool,
    /// `indexed` | `failed` | `ignored` | `removed` | `unsupported` |
    /// `unchanged` | `unchanged_failed`.
    pub outcome: String,
}

/// Unlock one encrypted file with a password and re-index it (#130). The
/// password lives in process memory for the duration of this call — it is
/// never written to config, meta.db or the index.
///
/// Error strings the frontend maps to zh/en: `wrong_password` (dedicated
/// semantic — keep the file's 加密 state), `scan_in_progress`, plus the raw
/// service error text for internal failures.
#[tauri::command]
pub fn unlock_file(
    state: State<'_, AppState>,
    path: String,
    password: String,
) -> Result<UnlockOut, String> {
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Err("service_unavailable".into());
    };
    match s.unlock_file(std::path::Path::new(&path), &password) {
        Ok(outcome) => {
            let name = match outcome {
                UpdateOutcome::Indexed => "indexed",
                UpdateOutcome::Unchanged => "unchanged",
                UpdateOutcome::UnchangedFailed => "unchanged_failed",
                UpdateOutcome::Removed => "removed",
                UpdateOutcome::Ignored => "ignored",
                UpdateOutcome::Unsupported => "unsupported",
                UpdateOutcome::Failed => "failed",
            };
            Ok(UnlockOut {
                indexed: matches!(outcome, UpdateOutcome::Indexed),
                outcome: name.into(),
            })
        }
        Err(e) => Err(match e {
            UnlockError::Busy => "scan_in_progress".into(),
            UnlockError::WrongPassword => "wrong_password".into(),
            UnlockError::Service(se) => se.to_string(),
        }),
    }
}

/// #173: the one-line result of re-parsing a whole 未索引文件 group. Counts
/// come straight from the service's `UpdateOutcome` buckets.
#[derive(Debug, Clone, Serialize)]
pub struct ReparseGroupOut {
    pub indexed: usize,
    pub still_failed: usize,
    pub gone: usize,
}

/// #173: force-re-extract every file in the `parse` group (across all pages)
/// with one index commit, then let the panel refresh itself. Only `parse` is
/// actionable — `encrypted` has its own unlock button, and the coverage-ledger
/// groups (archive/image/other) are rejected at `admit` time as `Unsupported`,
/// so a forced re-extract there would be a guaranteed no-op.
///
/// `async` (票 #55): a sync command body runs on the UI thread, and a whole
/// group of files is far too much work to freeze the window for. Errors the
/// frontend maps to zh/en: `scan_in_progress` (explicit Busy, never a silent
/// empty list), `service_unavailable`, `reparse_group_not_parse`, plus the raw
/// service error text for internal failures.
#[tauri::command]
pub async fn reparse_group(
    state: State<'_, AppState>,
    group: String,
) -> Result<ReparseGroupOut, String> {
    let parsed = rstxt_core::UnindexedGroup::from_key(&group)
        .ok_or_else(|| format!("unknown unindexed group: {group}"))?;
    if parsed != rstxt_core::UnindexedGroup::Parse {
        return Err("reparse_group_not_parse".into());
    }
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Err("service_unavailable".into());
    };
    match s.reparse_group(parsed) {
        Ok(c) => Ok(ReparseGroupOut {
            indexed: c.indexed,
            still_failed: c.still_failed,
            gone: c.gone,
        }),
        Err(e) => Err(match e {
            ReparseError::Busy => "scan_in_progress".into(),
            ReparseError::Service(se) => se.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unindexed_projection_reads_the_single_source_enum() {
        fn row(source: UnindexedSource) -> rstxt_core::UnindexedFile {
            rstxt_core::UnindexedFile {
                path: "/dir/x.pdf".into(),
                ext: "pdf".into(),
                size: 1,
                mtime: 2,
                group: rstxt_core::UnindexedGroup::Image,
                reason: None,
                detail: None,
                failed_at: None,
                seen_at: None,
                source,
            }
        }
        for (source, want) in [
            (UnindexedSource::Failed, "failed"),
            (UnindexedSource::Coverage, "coverage"),
            (UnindexedSource::NoTextLayer, "no_text_layer"),
        ] {
            let out = unindexed_file_out(row(source));
            assert_eq!(out.source, want, "one enum drives the IPC marker");
            assert_eq!(out.group, "image");
            assert_eq!(out.name, "x.pdf");
        }
    }
}
