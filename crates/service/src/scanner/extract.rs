//! Extraction, shard storage, failure/coverage bookkeeping and re-extraction.

use std::path::{Path, PathBuf};
use std::time::Instant;

use rstxt_core::category::category_for_path;
use rstxt_core::registry::{
    FailReason, FileRecord, FileStatus, UnsupportedFile,
};
use rstxt_core::shards::FileShard;

use crate::profile::Stage;

use super::admit::{Admit, AdmitMode};
use super::errors::StoreError;
use super::rules::{ext_key, now_unix};
use super::{ReextractError, ReparseCounts, ScanError, ScanProgress, Scanner, UpdateOutcome};

impl Scanner {
    /// Idempotent single entry point (batch scan, notify events, races all
    /// funnel here): fresh mtime+size in the registry -> no-op.
    pub fn update_if_changed(&mut self, path: &Path) -> Result<UpdateOutcome, ScanError> {
        let path = &self.key_for(path);
        let (mtime, size, previous) = match self.admit(path, AdmitMode::Idempotent)? {
            Admit::Proceed {
                mtime,
                size,
                previous,
            } => (mtime, size, previous),
            Admit::Removed => return Ok(UpdateOutcome::Removed),
            Admit::Ignored => return Ok(UpdateOutcome::Ignored),
            Admit::Unsupported => return Ok(UpdateOutcome::Unsupported),
            Admit::Unchanged { failed: true } => return Ok(UpdateOutcome::UnchangedFailed),
            Admit::Unchanged { failed: false } => return Ok(UpdateOutcome::Unchanged),
        };

        // `password = None` → extraction can never answer WrongPassword (that
        // variant only exists on the explicit-password path), so that arm in
        // into_scan_error is unreachable from here.
        self.extract_and_store(path, mtime, size, previous, None)
            .map_err(StoreError::into_scan_error)
    }

    /// #130: force a re-extract of one file, bypassing the mtime+size skip,
    /// optionally unlocking it with `password` first. This is the only path
    /// that can index an encrypted file: the unlock password lives in process
    /// memory for the duration of this call and is never persisted anywhere.
    ///
    /// On [`ReextractError::WrongPassword`] nothing is written — the file's
    /// recorded 加密 state survives untouched, and the next scan still skips
    /// it on the unchanged signature.
    pub fn reextract_with_password(
        &mut self,
        path: &Path,
        password: Option<&str>,
    ) -> Result<UpdateOutcome, ReextractError> {
        let outcome = self.reextract_one_forced(path, password)?;
        // Single-file interactive path: commit now so the UI's next search
        // sees the unlocked content (a batch scan would commit at its end;
        // the unlock has no "end" to lean on).
        self.commit()?;
        Ok(outcome)
    }

    /// #173: the no-commit core of a forced re-extract. Both the interactive
    /// single-file path and the batch path run the same admission + extraction;
    /// they differ only in *when* (and how often) the index is committed.
    pub(super) fn reextract_one_forced(
        &mut self,
        path: &Path,
        password: Option<&str>,
    ) -> Result<UpdateOutcome, ReextractError> {
        let path = &self.key_for(path);
        let (mtime, size, previous) = match self.admit(path, AdmitMode::Forced)? {
            Admit::Proceed {
                mtime,
                size,
                previous,
            } => (mtime, size, previous),
            Admit::Removed => return Ok(UpdateOutcome::Removed),
            Admit::Ignored => return Ok(UpdateOutcome::Ignored),
            Admit::Unsupported => return Ok(UpdateOutcome::Unsupported),
            // The whole point of Forced admission: no signature check —
            // extraction runs even though the mtime+size pair is unchanged.
            Admit::Unchanged { .. } => unreachable!("Forced admission never reports Unchanged"),
        };
        self.extract_and_store(path, mtime, size, previous, password)
            .map_err(ReextractError::from)
    }

    /// #173: force-re-extract a whole group of paths with **one** index commit.
    /// Unlike [`Self::reextract_with_password`], which commits after its single
    /// file so an interactive unlock is immediately searchable, looping over
    /// N files must not pay N commits (one per file). The loop re-extracts
    /// without committing and a single [`Self::commit`] at the end publishes
    /// everything at once. `password = None` throughout — this path never
    /// unlocks encrypted containers, so a still-encrypted file simply fails
    /// again instead of pretending to succeed.
    pub fn reextract_many(&mut self, paths: &[PathBuf]) -> Result<ReparseCounts, ScanError> {
        self.reextract_many_with_progress(paths, |_| {})
    }

    /// Same single-commit forced loop, with throttled `ScanProgress` events so
    /// the existing scan progress bar can show a precise re-extract (#329).
    pub fn reextract_many_with_progress(
        &mut self,
        paths: &[PathBuf],
        emit: impl Fn(&ScanProgress),
    ) -> Result<ReparseCounts, ScanError> {
        let mut counts = ReparseCounts::default();
        let mut progress = ScanProgress::zero();
        // #348: a plugin re-extract batch is not a cancellable scan round; the
        // control layer's `scanning` flag is never set for it.
        progress.cancellable = false;
        progress.files_total = Some(paths.len() as u64);
        let started = Instant::now();
        let mut last_emit = None;
        for path in paths {
            let outcome = match self.reextract_one_forced(path, None) {
                Ok(outcome) => outcome,
                // A batch carries no password, so the parser cannot answer
                // WrongPassword; reachability guarded rather than panicking.
                Err(ReextractError::WrongPassword) => UpdateOutcome::Failed,
                Err(ReextractError::Scan(e)) => return Err(e),
            };
            progress.files_seen += 1;
            progress.record_outcome(path, Ok(outcome), &mut std::collections::HashSet::new());
            counts.record(outcome);
            if last_emit.is_none_or(|t: Instant| t.elapsed() >= super::PROGRESS_INTERVAL) {
                progress.elapsed = started.elapsed();
                progress.refresh_eta(paths.len() as u64);
                emit(&progress);
                last_emit = Some(Instant::now());
            }
        }
        // One commit for the whole group — never one per file.
        self.commit()?;
        progress.elapsed = started.elapsed();
        progress.eta = None;
        progress.done = true;
        emit(&progress);
        Ok(counts)
    }

    /// Shared tail of [`Self::update_if_changed`] and
    /// [`Self::reextract_one_forced`]: run the extraction and write the
    /// outcome to registry + index + failure log.
    pub(super) fn extract_and_store(
        &mut self,
        path: &Path,
        mtime: i64,
        size: i64,
        previous: Option<FileRecord>,
        password: Option<&str>,
    ) -> Result<UpdateOutcome, StoreError> {
        let extract_start = self.stage_start(Stage::Extract);
        let mut extracted = rstxt_parsers::extract_with_password(path, password);
        // #324 A1.1: a claimed path with no built-in extractor has an empty
        // built-in body by design. It is NOT an Unsupported file and must not
        // reach the coverage ledger before the derived-text seam runs.
        if matches!(extracted, Err(rstxt_parsers::ExtractError::Unsupported))
            && self
                .plugins
                .as_ref()
                .map(|host| host.declares(path))
                .unwrap_or(false)
        {
            extracted = Ok(rstxt_parsers::Extracted {
                text: String::new(),
                truncated: false,
                no_text_layer: false,
            });
        }
        self.stage_finish(Stage::Extract, extract_start, path);
        self.store_extracted(path, mtime, size, previous, extracted)
    }

    /// Write an already-extracted result. Single-file entry points reach it
    /// through `extract_and_store`; kept as a separate step so a future
    /// executor can hand the pure parsing work to another thread (#287).
    pub(super) fn store_extracted(
        &mut self,
        path: &Path,
        mtime: i64,
        size: i64,
        previous: Option<FileRecord>,
        extracted: Result<rstxt_parsers::Extracted, rstxt_parsers::ExtractError>,
    ) -> Result<UpdateOutcome, StoreError> {
        match extracted {
            Ok(ext) => {
                let mut rec = Self::record_for(path, mtime, size);
                // #299: carry the scanned-PDF signal from the one parse into
                // the registry row; no re-parse, and the file is still indexed
                // by name with an empty body (GLOSSARY 定案 A′).
                rec.no_text_layer = ext.no_text_layer;

                // #319/#324: derived text comes from a separate seam, never
                // from an Extractor entry. Call it only for plugin-claimed
                // paths with no built-in body (images, or no_text_layer PDFs).
                // Derived shards take ordinal 0 so preview keeps showing them.
                let mut shards: Vec<FileShard> = Vec::new();
                if let Some(host) = &self.plugins {
                    // #324 A1.3: derive only when there is no built-in body.
                    // A claimed text/Office path has real built-in text and
                    // must not be re-derived, even if its extension is listed.
                    let is_scan_pdf = category_for_path(path)
                        == rstxt_core::category::Category::Pdf
                        && ext.no_text_layer;
                    let no_builtin_body =
                        !rstxt_parsers::has_builtin_extractor(path) || is_scan_pdf;
                    if host.declares(path) && no_builtin_body {
                        // #319: a faulted plugin is disabled, not a format
                        // failure. Its claimed path is skipped without writing
                        // files or the coverage ledger (a handshake mismatch
                        // must leave both #98 ledgers untouched).
                        if !host.claims(path) {
                            return Ok(UpdateOutcome::Ignored);
                        }
                        let derived = match host.derive(path) {
                            Ok(segments) => segments,
                            Err(err) => {
                                let reason = err.fail_reason().unwrap_or(FailReason::Parse);
                                let mut err_rec = Self::record_for(path, mtime, size);
                                // #329: keep the scanned-PDF signal on a failed
                                // derive row so precise old-file recognition can
                                // retry it; non-scan failures keep no_text_layer=false.
                                err_rec.no_text_layer = ext.no_text_layer;
                                let registry_start = self.stage_start(Stage::Registry);
                                let registered = self
                                    .record_failure(
                                        err_rec,
                                        reason,
                                        err.fail_detail(),
                                        previous.as_ref(),
                                    )
                                    .map_err(StoreError::scan);
                                self.stage_finish(Stage::Registry, registry_start, path);
                                registered?;
                                self.log_failure(path, &err);
                                return Ok(UpdateOutcome::Failed);
                            }
                        };
                        // A handshake/spawn fault inside derive() disables the
                        // only claimant mid-call: skip this file the same way
                        // instead of writing an empty files row.
                        if derived.is_empty() && !host.claims(path) {
                            return Ok(UpdateOutcome::Ignored);
                        }
                        for seg in derived {
                            shards.push(FileShard {
                                ordinal: shards.len() as u32,
                                label: seg.label,
                                text: seg.text,
                            });
                        }
                    }
                }
                // Built-in body follows derived shards. Empty for plugin-only
                // paths, which keeps the two #98 ledgers disjoint (#324).
                shards.push(FileShard {
                    ordinal: shards.len() as u32,
                    label: String::new(),
                    text: ext.text,
                });
                let index_start = self.stage_start(Stage::Index);
                let indexed = self
                    .indexer
                    .upsert_shards(&rec, &shards)
                    .map_err(StoreError::scan);
                self.stage_finish(Stage::Index, index_start, path);
                indexed?;
                // 票 #98: an extractable file leaves the coverage ledger, so a
                // path is never counted as both unsupported and indexed.
                self.ensure_batch().map_err(StoreError::scan)?;
                let registry_start = self.stage_start(Stage::Registry);
                let registered = (|| -> Result<(), StoreError> {
                    self.registry
                        .remove_unsupported(&rec.path)
                        .map_err(StoreError::scan)?;
                    self.registry.upsert(&rec).map_err(StoreError::scan)
                })();
                self.stage_finish(Stage::Registry, registry_start, path);
                registered?;
                self.pending_ops += 1;
                self.maybe_commit().map_err(StoreError::scan)?;
                Ok(UpdateOutcome::Indexed)
            }
            Err(e) => {
                // #130: a wrong unlock password records nothing — the caller
                // reports it and the file keeps its 加密 state.
                if matches!(e, rstxt_parsers::ExtractError::WrongPassword) {
                    return Err(StoreError::WrongPassword);
                }
                let Some(reason) = e.fail_reason() else {
                    // Two kinds share a missing `fail_reason` and must not be
                    // treated alike (票 #98). `Unsupported` — the format has no
                    // extractor, however we learned it: the whitelist gate
                    // above never sees encrypted doc/ppt, but an extractor can
                    // decline its own container, and dropping those on the
                    // floor is what made the coverage report necessary. It goes
                    // to the coverage ledger. `Io` — the file vanished or
                    // cannot be read right now: nothing to record, drop any
                    // stale row and retry next pass.
                    if e.is_unsupported() {
                        if previous.is_some() {
                            self.remove_file(path).map_err(StoreError::scan)?;
                        }
                        let registry_start = self.stage_start(Stage::Registry);
                        let registered = self
                            .record_unsupported(path, mtime, size)
                            .map_err(StoreError::scan);
                        self.stage_finish(Stage::Registry, registry_start, path);
                        registered?;
                        return Ok(UpdateOutcome::Unsupported);
                    }
                    if previous.is_some() {
                        self.remove_file(path).map_err(StoreError::scan)?;
                        return Ok(UpdateOutcome::Removed);
                    }
                    return Ok(UpdateOutcome::Ignored);
                };
                let rec = Self::record_for(path, mtime, size);
                let registry_start = self.stage_start(Stage::Registry);
                let registered = self
                    .record_failure(rec, reason, e.fail_detail(), previous.as_ref())
                    .map_err(StoreError::scan);
                self.stage_finish(Stage::Registry, registry_start, path);
                registered?;
                // #51: never silent — the registry row is the queryable record, and the
                // scanner failure log is the human-readable one (manual checklist ③).
                self.log_failure(path, &e);
                Ok(UpdateOutcome::Failed)
            }
        }
    }

    /// Append one line per declined file to the failure log. Best-effort: a
    /// logging failure must not turn an extraction failure into a scan error,
    /// and must never be the reason a scan stops.
    pub(super) fn log_failure(&self, path: &Path, err: &rstxt_parsers::ExtractError) {
        use std::io::Write as _;
        if let Some(parent) = self.failures_log.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let line = format!("[{}] {}: {err}\n", now_unix(), path.to_string_lossy());
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.failures_log)
        {
            let _ = file.write_all(line.as_bytes());
        }
    }

    /// Record a file the scanner cannot extract in the coverage ledger (票 #98).
    ///
    /// Idempotent per path (the registry only bumps the rollup when the path
    /// is new), so a rescan that changed nothing leaves the aggregate exactly
    /// as the UI last showed it. A file that has become extractable or has
    /// been fixed is dropped from the same ledger, so a path is never counted
    /// in both reports.
    pub(super) fn record_unsupported(&mut self, path: &Path, mtime: i64, size: i64) -> Result<(), ScanError> {
        let path = &self.key_for(path);
        self.ensure_batch()?;
        self.registry.record_unsupported(&UnsupportedFile {
            ext: ext_key(path),
            path: path.to_string_lossy().into_owned(),
            size,
            mtime,
            seen_at: now_unix(),
        })?;
        self.pending_ops += 1;
        self.maybe_commit()
    }

    /// Remove `path` from registry + index + the coverage ledger; returns whether
    /// it had a `files` row (an unsupported-only path is dropped too, but it
    /// was never in the index, so it does not report as "removed").
    pub fn remove_file(&mut self, path: &Path) -> Result<bool, ScanError> {
        // 票 #84: same key as `update_if_changed`, or a delete event spelled
        // the resolved way would miss the row the walk wrote.
        let path = &self.key_for(path);
        let path_str = path.to_string_lossy().into_owned();
        self.ensure_batch()?;
        let had = self.registry.remove(&path_str)?;
        // 票 #98: the coverage ledger is swept by the same call, so a deleted
        // file leaves neither report and its extension's count is recomputed.
        self.registry.remove_unsupported(&path_str)?;
        self.indexer.remove(&path_str)?;
        self.pending_ops += 1;
        self.maybe_commit()?;
        Ok(had)
    }

    pub(super) fn record_for(path: &Path, mtime: i64, size: i64) -> FileRecord {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .unwrap_or_default();
        let category = category_for_path(path).as_str().to_string();
        FileRecord {
            path: path.to_string_lossy().into_owned(),
            ext,
            category,
            mtime_i64: mtime,
            size,
            indexed_at: Some(now_unix()),
            status: FileStatus::Indexed,
            fail_detail: None,
            failed_at: None,
            no_text_layer: false,
        }
    }

    /// Record a failed extraction: the row lands in meta.db with
    /// `status = Failed(reason)` (never in the index — completeness beats
    /// partial data, #26 Q14), and a file that *was* indexed before loses its
    /// index entry so a search cannot return stale text.
    pub(super) fn record_failure(
        &mut self,
        mut rec: FileRecord,
        reason: FailReason,
        detail: Option<String>,
        previous: Option<&FileRecord>,
    ) -> Result<(), ScanError> {
        rec.status = FileStatus::Failed(reason);
        rec.fail_detail = detail;
        rec.indexed_at = None; // never indexed → no "indexed at" to report
        rec.failed_at = Some(now_unix()); // 票 #98: the panel's per-file timestamp
        if previous.is_some_and(|p| !p.status.is_failed()) {
            self.indexer.remove(&rec.path)?;
            self.pending_ops += 1;
        }
        // 票 #98: a file that failed to extract is never an unsupported one —
        // drop it from the coverage ledger so the two reports stay disjoint.
        self.ensure_batch()?;
        self.registry.remove_unsupported(&rec.path)?;
        self.registry.upsert(&rec)?;
        self.pending_ops += 1;
        self.maybe_commit()
    }
}