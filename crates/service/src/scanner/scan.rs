//! Full scan loop: walk roots, yield candidates, batch commits, deletion sweep.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Instant;

use rstxt_core::rootset;
use walkdir::WalkDir;

use crate::profile::Stage;

use super::rules::{absorb_candidate_total, count_candidates, should_descend};
use super::{ScanError, ScanProgress, Scanner, PROGRESS_INTERVAL};

impl Scanner {
    /// Emit one progress sample under the Emit stage timing — the walk,
    /// cancelled and final emit points share this triple.
    fn emit_progress(
        &mut self,
        progress: &ScanProgress,
        on_progress: &mut impl FnMut(&ScanProgress),
    ) {
        let emit_start = self.stage_start(Stage::Emit);
        on_progress(progress);
        self.stage_finish(Stage::Emit, emit_start, Path::new("<progress>"));
    }

    /// Walk every root, apply exclusions, update incrementally, sweep
    /// deletions under the scanned roots, commit, report progress.
    pub fn scan(
        &mut self,
        roots: &[PathBuf],
        on_progress: impl FnMut(&ScanProgress),
    ) -> Result<ScanProgress, ScanError> {
        static NEVER_CANCEL: AtomicBool = AtomicBool::new(false);
        self.scan_cancellable(roots, &NEVER_CANCEL, on_progress)
    }

    /// [`Scanner::scan`] plus a cancel point: `stop` is polled once per walk
    /// entry, so a shutdown during a long scan ends it within one file
    /// instead of running to completion (票 #55).
    ///
    /// A cancelled scan still commits what it indexed, but it reports
    /// `done == false` (so the UI does not hide the progress bar of the
    /// replacement service) and it skips the deletion sweep — `seen` is
    /// incomplete, and sweeping with it would drop live rows.
    pub fn scan_cancellable(
        &mut self,
        roots: &[PathBuf],
        stop: &AtomicBool,
        mut on_progress: impl FnMut(&ScanProgress),
    ) -> Result<ScanProgress, ScanError> {
        // The walk roots may be spelled differently from `config.include_roots`
        // (tests hand `scan` explicit roots), so they join the spelling table
        // before anything is keyed. Idempotent: re-scanning the same root adds
        // nothing.
        self.note_scan_roots(roots);
        // #277: one pass = one log line. Watcher events between scans also
        // enter `update_if_changed`, but their samples are cleared here.
        self.profile.reset();
        self.batching = true; // #278: one explicit SQLite transaction per 200 ops
        let start = Instant::now();
        let registry_rows = self.registry.list()?;
        let total_hint = registry_rows
            .iter()
            .filter(|r| self.under_any_root(Path::new(&r.path)))
            .count() as u64;
        // 票 #98: the coverage ledger is swept by the same `seen` set, so a
        // deleted .rtf leaves the report instead of counting forever. Snapshotted
        // before the walk, like the registry rows above.
        let unsupported_rows = self.registry.list_unsupported_files()?;

        let mut progress = ScanProgress::zero();
        let mut seen: HashSet<String> = HashSet::new();
        let mut seen_unsupported_exts: HashSet<String> = HashSet::new();
        let mut last_emit: Option<Instant> = None;

        // 票 #209: start the candidate pre-scan in parallel with the main walk
        // below. It borrows only clones of the immutable rule inputs, so the
        // main walk keeps exclusive `&mut self`. `files_total` stays `None`
        // until the count arrives — the progress bar remains indeterminate in
        // the meantime. Both walks poll the same `stop` (#55).
        let pre_cfg = self.config.clone();
        let pre_spellings = self.root_spellings();
        let pre_local_roots = self.local_roots.clone();
        let pre_roots = roots.to_vec();
        let prescan_finished = AtomicBool::new(false);
        let (total_tx, total_rx) = mpsc::channel::<u64>();

        let cancelled = std::thread::scope(|scope| {
            scope.spawn(|| {
                if let Some(n) = count_candidates(
                    &pre_roots,
                    &pre_cfg,
                    &pre_spellings,
                    &pre_local_roots,
                    stop,
                    &prescan_finished,
                ) {
                    let _ = total_tx.send(n);
                }
            });

            let mut cancelled = false;
            'roots: for root in roots {
                let cfg = self.config.clone();
                let local_roots = self.local_roots.clone();
                let walker = WalkDir::new(root).into_iter().filter_entry(move |e| {
                    if !should_descend(&cfg, e) {
                        return false;
                    }
                    // #201 stage 4: never walk a configured in-place root from the
                    // global scan — its content belongs to its own library, and
                    // walking it here would read every privacy file twice. Applies
                    // to the root itself and to one nested under a global root.
                    if e.file_type().is_dir()
                        && local_roots
                            .iter()
                            .any(|r| rootset::under(e.path(), r))
                    {
                        return false;
                    }
                    true
                });
                for entry_res in walker {
                    if stop.load(Ordering::Relaxed) {
                        cancelled = true;
                        break 'roots;
                    }
                    // #277: walk time ends at the admission boundary, so it
                    // measures enumeration + exclusion, not the file's work.
                    let walk_start = self.stage_start(Stage::Walk);
                    let Ok(entry) = entry_res else {
                        self.stage_finish(Stage::Walk, walk_start, root);
                        continue;
                    };
                    if entry.file_type().is_dir() {
                        self.stage_finish(Stage::Walk, walk_start, entry.path());
                        continue;
                    }
                    let path = entry.path();
                    if self.should_skip_file(path) {
                        self.stage_finish(Stage::Walk, walk_start, path);
                        continue;
                    }
                    // 票 #84: the sweep below compares these keys, so `seen` has to
                    // hold the same spelling the registry does.
                    seen.insert(self.key_for(path).to_string_lossy().into_owned());
                    progress.files_seen += 1;
                    self.stage_finish(Stage::Walk, walk_start, path);
                    let outcome = self.update_if_changed(path);
                    progress.record_outcome(path, outcome, &mut seen_unsupported_exts);
                    if last_emit.is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL) {
                        absorb_candidate_total(&total_rx, &mut progress);
                        progress.elapsed = start.elapsed();
                        progress.refresh_eta(total_hint);
                        self.emit_progress(&progress, &mut on_progress);
                        last_emit = Some(Instant::now());
                    }
                }
            }
            // The main walk is done: let a still-running pre-scan wind down
            // within one entry instead of delaying the scope / shutdown. Its
            // late count is ignored because `done` hides the bar anyway.
            prescan_finished.store(true, Ordering::Relaxed);
            cancelled
        });

        if cancelled {
            // partial walk: committing what we indexed is safe, sweeping is not
            let committed = self.commit_timed();
            self.batching = false;
            committed?;
            progress.cancelled = true;
            progress.elapsed = start.elapsed();
            absorb_candidate_total(&total_rx, &mut progress);
            progress.refresh_eta(total_hint);
            self.emit_progress(&progress, &mut on_progress);
            self.profile.finish(roots, progress.elapsed, "cancelled");
            return Ok(progress);
        }

        // deletion sweep: registered rows under these roots that the walk
        // never saw (deleted, or newly excluded by rules)
        for rec in &registry_rows {
            if seen.contains(&rec.path) {
                continue;
            }
            // 票 #84: every spelling of every root counts. Rows are written in
            // the configured spelling, so this mostly agrees with `roots` — but
            // a row left behind by an older build (or by a root that has since
            // been re-pointed) still gets swept instead of lingering forever.
            // #201 stage 4: also sweep stale rows a pre-stage-4 build left
            // under a configured in-place root. Those roots are deliberately
            // NOT in this scanner's (filtered) spelling table, so
            // `under_any_root` alone would let the privacy row linger forever.
            let owned = self.under_any_root(Path::new(&rec.path))
                || self
                    .local_roots
                    .iter()
                    .any(|r| rootset::under(Path::new(&rec.path), r));
            if owned {
                self.registry.remove(&rec.path)?;
                self.indexer.remove(&rec.path)?;
                self.pending_ops += 1;
                progress.files_removed += 1;
            }
        }

        // 票 #98: same sweep, coverage ledger. Reported apart from
        // `files_removed` — these files were never indexed, and folding them in
        // would make "removed from the index" count files it never had.
        for f in &unsupported_rows {
            if seen.contains(&f.path) {
                continue;
            }
            // #201 stage 4: same stale-row cleanup for the coverage ledger
            // (pre-stage-4 rows under a local root).
            let owned = self.under_any_root(Path::new(&f.path))
                || self
                    .local_roots
                    .iter()
                    .any(|r| rootset::under(Path::new(&f.path), r));
            if owned {
                self.registry.remove_unsupported(&f.path)?;
                self.pending_ops += 1;
                progress.files_unsupported_removed += 1;
            }
        }
        // the rollups are maintained incrementally; one recompute after the
        // sweep keeps a long-lived database from drifting away from the
        // drilldown it summarizes.
        let registry_start = self.stage_start(Stage::Registry);
        self.ensure_batch()?;
        let recomputed = self.registry.recompute_unsupported_counts();
        self.stage_finish(Stage::Registry, registry_start, Path::new("<sweep>"));
        if let Err(e) = recomputed {
            let _ = self.registry.rollback_batch();
            self.batching = false;
            return Err(e.into());
        }

        progress.unsupported_exts = seen_unsupported_exts.len() as u64;

        let committed = self.commit_timed();
        self.batching = false;
        committed?;
        progress.done = true;
        progress.elapsed = start.elapsed();
        absorb_candidate_total(&total_rx, &mut progress);
        progress.refresh_eta(total_hint);
        self.emit_progress(&progress, &mut on_progress);
        self.profile.finish(roots, progress.elapsed, "complete");
        Ok(progress)
    }
}
