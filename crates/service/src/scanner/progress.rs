//! Scan progress, per-file outcomes and reparse counters.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use super::rules::ext_key;
use super::ScanError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanProgress {
    pub files_seen: u64,
    /// 候选文件总数（票 #209）。`None` = 并行预扫描未完成 / 被取消 / 失败，
    /// UI 保持 indeterminate 跑马灯；`Some(n)` = 候选数（含 unchanged 文件，
    /// 可能高估本次真正入库数），UI 切确定式填充。空目录是 `Some(0)`，
    /// **不是** `None` —— 不用 0 兼表"未定"与"空目录"。
    pub files_total: Option<u64>,
    pub files_indexed: u64,
    pub files_skipped: u64,
    pub files_removed: u64,
    pub files_failed: u64,
    /// Internal scan errors (registry/SQL/Tantivy) that abort a per-file op —
    /// NOT extraction failures. Counted here so "N 个解析失败" does not absorb
    /// DB/index failures (票 #101). Mirrors `files_failed`: the two ledgers stay
    /// disjoint; the failure headline never absorbs internal errors.
    pub files_errors: u64,
    /// Files met this pass that no extractor can read (票 #98) — a coverage
    /// fact, not an error, and never counted in `files_failed`.
    pub files_unsupported: u64,
    /// Distinct unsupported extensions met this pass.
    pub unsupported_exts: u64,
    /// Unsupported rows the deletion sweep dropped — reported apart from
    /// `files_removed` so "indexed files went away" keeps its meaning.
    pub files_unsupported_removed: u64,
    pub elapsed: Duration,
    /// Estimated time left. The denominator is the candidate count once the
    /// parallel pre-scan lands (`files_total = Some(n)`), so even a first scan
    /// gets an ETA; while it is still pending we fall back to the registry row
    /// count. `None` when the denominator is 0 or all work is done (票 #209).
    pub eta: Option<Duration>,
    pub done: bool,
    /// #345: true when this pass ended through a cancel point (user cancel or
    /// shutdown) rather than a complete walk. `done` stays false; the UI hides
    /// the progress bar on either terminal flag but only shows the cancelled
    /// status hint when this is true.
    pub cancelled: bool,
    /// #348: whether the progress source has a cancel point. Full scan rounds
    /// (startup / manual / scheduler) set `true`; plugin old-file re-extraction
    /// reuses the same `scan_progress` event but has no `scanning` flag and no
    /// cancel point, so it emits `false` and the UI must not offer a cancel
    /// button. Carried on every progress tick, so no status-poll race.
    pub cancellable: bool,
}

impl Default for ScanProgress {
    fn default() -> Self {
        Self::zero()
    }
}

impl ScanProgress {
    pub(super) fn zero() -> Self {
        ScanProgress {
            files_seen: 0,
            files_total: None,
            files_indexed: 0,
            files_skipped: 0,
            files_removed: 0,
            files_failed: 0,
            files_errors: 0,
            files_unsupported: 0,
            unsupported_exts: 0,
            files_unsupported_removed: 0,
            elapsed: Duration::ZERO,
            eta: None,
            done: false,
            cancelled: false,
            cancellable: true,
        }
    }

    /// ETA from a total and the work done so far. The total is the candidate
    /// count when known, else the registry hint (票 #209). Both boundary cases
    /// — `total == 0` (empty tree) and `processed >= total` (caught up / the
    /// candidate count was an under-estimate after mid-scan churn) — return
    /// `None` rather than panicking on an unsigned subtraction.
    pub(super) fn eta_from(total_hint: u64, processed: u64, elapsed: Duration) -> Option<Duration> {
        if total_hint == 0 || processed == 0 || processed >= total_hint {
            return None;
        }
        let remaining = total_hint - processed;
        Some(elapsed.mul_f64(remaining as f64 / processed as f64))
    }

    /// Recompute the ETA against the candidate total once known (票 #209).
    /// Called at every emit point so the switch from registry hint to
    /// `files_total` is reflected in the same progress snapshot that carries
    /// the new denominator.
    pub(super) fn refresh_eta(&mut self, registry_hint: u64) {
        let total = self.files_total.unwrap_or(registry_hint);
        // `files_total` counts candidate files — the same set the walk counts
        // in `files_seen` — so the numerator must be `files_seen` for the units
        // to line up. `indexed + skipped` would omit failures and never let the
        // ETA converge to zero on a corpus with failed extractions (票 #209).
        self.eta = Self::eta_from(total, self.files_seen, self.elapsed);
    }

    /// Attribute one per-file outcome to exactly one ledger (票 #101).
    ///
    /// `Ok(Failed)` is an extraction failure: the parser declined the file, so
    /// it belongs to `files_failed` (and to the failure report). `Err(..)` is
    /// the scanner itself failing — registry/SQL/Tantivy — and belongs to
    /// `files_errors`: it says nothing about the file's parseability, and
    /// counting it as a parse failure makes "N 个解析失败" lie. The two never
    /// cross-bill. Coverage outcomes stay in their own counters too (票 #98).
    pub(super) fn record_outcome(
        &mut self,
        path: &Path,
        outcome: Result<UpdateOutcome, ScanError>,
        seen_unsupported_exts: &mut HashSet<String>,
    ) {
        match outcome {
            Ok(UpdateOutcome::Indexed) => self.files_indexed += 1,
            Ok(UpdateOutcome::Unchanged) | Ok(UpdateOutcome::UnchangedFailed) => {
                self.files_skipped += 1
            }
            Ok(UpdateOutcome::Removed) => self.files_removed += 1,
            Ok(UpdateOutcome::Failed) => self.files_failed += 1,
            Ok(UpdateOutcome::Unsupported) => {
                self.files_unsupported += 1;
                seen_unsupported_exts.insert(ext_key(path));
            }
            Ok(UpdateOutcome::Ignored) => {}
            Err(err) => {
                self.files_errors += 1;
                // 票 #101: still never silent (#51), but the failure headline
                // must not absorb internal errors — log them on their own line.
                eprintln!(
                    "rstxt: internal scan error for {}: {err} (not a parse failure)",
                    path.to_string_lossy()
                );
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// New or changed file: extracted and written to registry + index.
    Indexed,
    /// Registry mtime+size already match the file on disk.
    Unchanged,
    /// Signature (mtime+size) unchanged since a recorded failure → skipped
    /// without retrying (Recoll 先例, #26 Q14). The registry row is the trace.
    UnchangedFailed,
    /// Previously indexed file removed from registry + index.
    Removed,
    /// Nothing to do (vanished before registration / unreadable).
    Ignored,
    /// No extractor exists for this file's format (票 #98). Counted in the
    /// coverage report (`unsupported_ext` / `unsupported_file`), never in the
    /// failure report — the two ledgers hold disjoint paths.
    Unsupported,
    /// Extraction failed: recorded as `status = Failed(reason)` in meta.db,
    /// absent from the index. Retried only when the signature changes.
    Failed,
}

/// #173: the one-line result of re-parsing a whole 未索引文件 group. The
/// counts come straight from bucketing each file's [`UpdateOutcome`] — no
/// second source of truth — so the panel's 「已索引 / 仍失败 / 已不在」 line
/// always adds up to the group size it was run against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReparseCounts {
    /// Files whose forced re-extraction succeeded (`UpdateOutcome::Indexed`).
    pub indexed: usize,
    /// Files still not in the index after the retry (`Failed` and any other
    /// non-indexed verdict) — they stay in the group.
    pub still_failed: usize,
    /// Files that vanished between listing and executing (`Removed`/`Ignored`).
    pub gone: usize,
}

impl ReparseCounts {
    /// Attribute one file's verdict to exactly one bucket. `Forced` admission
    /// never yields `Unchanged`/`UnchangedFailed`, and a parse-group file that
    /// cannot be extracted any more stays `Failed` — so the mapping has no
    /// ambiguous case.
    pub(super) fn record(&mut self, outcome: UpdateOutcome) {
        match outcome {
            UpdateOutcome::Indexed => self.indexed += 1,
            UpdateOutcome::Removed | UpdateOutcome::Ignored => self.gone += 1,
            UpdateOutcome::Failed
            | UpdateOutcome::Unsupported
            | UpdateOutcome::Unchanged
            | UpdateOutcome::UnchangedFailed => self.still_failed += 1,
        }
    }
}
