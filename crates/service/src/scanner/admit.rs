//! Per-file admission: skip rules, idempotence and coverage recording routing.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rstxt_core::registry::FileRecord;
use rstxt_core::rootset;
use crate::profile::Stage;

use super::rules::{hidden_below, is_db_artifact, local_index_below};
use super::{ScanError, Scanner, UpdateOutcome};

/// Which entry point is asking for admission, and therefore whether an
/// unchanged signature may short-circuit the work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AdmitMode {
    /// update_if_changed: an unchanged mtime+size is a no-op.
    Idempotent,
    /// reextract_with_password (#130): extract even when the signature
    /// still matches, because the password just changed what we can read.
    Forced,
}

/// Verdict of the shared admission chain — everything both single-file
/// entry points must decide before an extractor is allowed to run.
#[derive(Debug)]
pub(super) enum Admit {
    /// Extract this file: the stat result plus the current registry row.
    Proceed {
        mtime: i64,
        size: i64,
        previous: Option<FileRecord>,
    },
    /// Excluded by skip_hidden, or gone from disk with a row to clean up.
    Removed,
    /// Nothing to do: excluded from the start, or unreadable with no row.
    Ignored,
    /// Recorded in the coverage ledger instead of the failure report.
    Unsupported,
    /// Idempotent only: the signature matched the registry row. failed
    /// says whether that row was a recorded failure (Recoll 先例: it stays
    /// failed instead of being retried every pass).
    Unchanged { failed: bool },
}

impl Admit {
    /// `Ok((mtime, size, previous))` for `Proceed`; every other verdict is a
    /// finished [`UpdateOutcome`] the caller returns as-is.
    pub(super) fn into_proceed(self) -> Result<(i64, i64, Option<FileRecord>), UpdateOutcome> {
        match self {
            Admit::Proceed {
                mtime,
                size,
                previous,
            } => Ok((mtime, size, previous)),
            Admit::Removed => Err(UpdateOutcome::Removed),
            Admit::Ignored => Err(UpdateOutcome::Ignored),
            Admit::Unsupported => Err(UpdateOutcome::Unsupported),
            Admit::Unchanged { failed: true } => Err(UpdateOutcome::UnchangedFailed),
            Admit::Unchanged { failed: false } => Err(UpdateOutcome::Unchanged),
        }
    }
}

impl Scanner {
    /// Drop a stale registry row — plus its index and coverage-ledger rows —
    /// when one exists for `path_str`; reports whether anything was removed.
    fn drop_stale_row(&mut self, path: &Path, path_str: &str) -> Result<bool, ScanError> {
        if self.registry.get(path_str)?.is_some() {
            self.remove_file(path)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// The one place a path becomes a registry/index key (票 #84).
    ///
    /// A file under a scan root reaches us spelled two ways: the walk builds it
    /// from the root as configured (`/var/folders/…`), the watcher reports it
    /// symlink-resolved (`/private/var/folders/…`). Keyed as they arrive, the
    /// same file occupies two registry rows and two index docs, and — worse —
    /// deleting it only ever removes the resolved one, because the raw-spelled
    /// row is invisible to the delete event *and* to the deletion sweep (which
    /// matches `starts_with(root)` against the configured spelling). So the key
    /// is always the **configured** spelling: `config.toml` holds the user's
    /// intent, results keep showing the path they configured, and no display
    /// path has to be resolved from the other direction.
    ///
    /// Deliberately *not* `std::fs::canonicalize` on the file: on a delete event
    /// the file is already gone, canonicalize fails, and the key would flip
    /// spelling exactly when it must not. Root rewriting is pure path algebra
    /// (the shared fold lives in [`rootset::configured_path`]).
    pub(super) fn key_for(&self, path: &Path) -> PathBuf {
        self.roots
            .iter()
            .find_map(|root| rootset::configured_path(path, root))
            .unwrap_or_else(|| path.to_path_buf())
    }

    /// Add roots the walk is about to use to the spelling table.
    ///
    /// `scan` takes its roots as an argument, and in tests those differ from
    /// `config.include_roots` (often the config has no roots at all). Folding
    /// them in here is what lets `key_for` / `under_any_root` speak of a root
    /// they were not configured with. Idempotent per spelling, so a rescan of
    /// the same roots is a no-op.
    pub(super) fn note_scan_roots(&mut self, roots: &[PathBuf]) {
        for root in roots {
            if self.roots.iter().any(|r| r == root) {
                continue;
            }
            self.root_spellings.extend(rootset::spellings(root));
            self.roots.push(root.clone());
        }
    }

    /// Every spelling of every known scan root — what the exclusion rules match
    /// against, so a path spelled differently than its root is still judged.
    pub(super) fn root_spellings(&self) -> Vec<PathBuf> {
        self.root_spellings.clone()
    }

    /// Whether `path` sits under any known scan root, in any spelling.
    pub(super) fn under_any_root(&self, path: &Path) -> bool {
        self.root_spellings
            .iter()
            .any(|s| rootset::under(path, s))
    }

    /// The one admission chain shared by both single-file entry points (#144).
    ///
    /// The order below is domain semantics, not style: the path is keyed to
    /// its configured spelling first (#84), then the exclusion rules (#81),
    /// then the stat, then the extractor gate (#98). Every stage that declares
    /// a path dead drops any stale registry row before recording its new
    /// verdict — otherwise the two ledgers (or the two spellings) disagree.
    /// Only the final signature comparison depends on mode.
    pub(super) fn admit(&mut self, path: &Path, mode: AdmitMode) -> Result<Admit, ScanError> {
        // #277: one clock around the whole chain, including every early
        // return (Unchanged / Unsupported / Removed are real admission work).
        let start = self.stage_start(Stage::Admit);
        let outcome = self.admit_inner(path, mode);
        self.stage_finish(Stage::Admit, start, path);
        outcome
    }

    pub(super) fn admit_inner(&mut self, path: &Path, mode: AdmitMode) -> Result<Admit, ScanError> {
        // 票 #84: every path is keyed by its configured spelling before
        // anything else looks at it, so the walk and the watcher can never
        // write the same file under two spellings.
        let path = &self.key_for(path);
        let path_str = path.to_string_lossy().into_owned();

        // #280: watcher events bypass `should_skip_file`, so the single-file
        // admission chain needs the same db-artifact guard as the walk.
        if is_db_artifact(path, self.registry.db_path()) {
            self.drop_stale_row(path, &path_str)?;
            return Ok(Admit::Ignored);
        }

        // #201 stage 4: a configured in-place root belongs to its own library,
        // never this one. The watcher normally routes its events to that
        // library; this guard is the backstop for any event that reaches the
        // global scanner by another path (and sweeps a pre-stage-4 stale row).
        // Ownership is the shared `library_set::owner` rule (#251 / #257), so a
        // symlink-resolved event judges the same as the watcher and the reader.
        if rstxt_core::library_set::owner(
            path,
            self.local_roots
                .iter()
                .map(PathBuf::as_path)
                .zip(self.local_spellings.iter().map(Vec::as_slice)),
        )
        .is_some()
        {
            self.drop_stale_row(path, &path_str)?;
            return Ok(Admit::Ignored);
        }

        // #201: the in-place index is never corpus, even with `skip_hidden =
        // false` (notify events bypass the walk's directory pruning entirely).
        // Drop a stale row if the rules just started excluding this path.
        if local_index_below(path, &self.root_spellings()) {
            self.drop_stale_row(path, &path_str)?;
            return Ok(Admit::Ignored);
        }

        // 票 #81: `skip_hidden` governs file names too, and a notify event must
        // land on the same verdict as the walk that would have reached it. An
        // already-registered path loses its row here, exactly like any other
        // path the rules just started excluding.
        if self.config.skip_hidden && hidden_below(path, &self.root_spellings()) {
            return Ok(if self.drop_stale_row(path, &path_str)? {
                Admit::Removed
            } else {
                Admit::Ignored
            });
        }

        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(_) => {
                return Ok(if self.drop_stale_row(path, &path_str)? {
                    Admit::Removed
                } else {
                    Admit::Ignored
                });
            }
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let size = meta.len() as i64;

        if !rstxt_parsers::is_extractable(path) {
            // 票 #98: a format with no extractor is a coverage fact, not a
            // failure — it is accounted in the coverage ledger and never in
            // `files`/`status=failed`, so the two reports cannot cross-bill.
            // The stat above is what lets the panel show size + mtime for a
            // format we will never open. A stale row from an earlier build
            // goes first (remove_file also prunes the coverage ledger, hence
            // this order).
            self.drop_stale_row(path, &path_str)?;
            self.record_unsupported(path, mtime, size)?;
            return Ok(Admit::Unsupported);
        }

        let previous = self.registry.get(&path_str)?;
        if mode == AdmitMode::Idempotent {
            if let Some(old) = &previous {
                if old.mtime_i64 == mtime && old.size == size {
                    return Ok(Admit::Unchanged {
                        failed: old.status.is_failed(),
                    });
                }
            }
        }
        Ok(Admit::Proceed {
            mtime,
            size,
            previous,
        })
    }
}
