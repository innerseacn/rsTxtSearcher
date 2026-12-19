//! Pure file-exclusion / candidate-counting rules shared by the walk and watcher.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

use rstxt_core::rootset;
use walkdir::{DirEntry, WalkDir};

use crate::config::{self, Config};

use super::ScanProgress;

/// The immutable inputs to the file-exclusion rules (票 #209). Bundled so the
/// main walk and the parallel candidate pre-scan judge files through the very
/// same code on the very same data — their "is this a candidate?" verdicts
/// cannot drift even when skip_hidden / exclude_dirs / exclude_patterns or the
/// #201 in-place-root rules change.
pub(super) struct ScanRules<'a> {
    pub(super) cfg: &'a Config,
    pub(super) root_spellings: &'a [PathBuf],
    pub(super) local_roots: &'a [PathBuf],
}

/// `skip_hidden` (票 #81): true when `path` carries a `.`-prefixed component
/// *below* one of `roots`. Roots themselves are exempt — a hidden directory you
/// asked to scan keeps indexing its plain files — and the same root-relative
/// rule feeds both the walk (`should_skip_file`) and the notify funnel
/// (`update_if_changed`) so they can never disagree. Callers pass every
/// spelling of the root they have ([`Scanner::root_spellings`], derived from
/// [`rootset::spellings`]); a path outside all of them is not ours to judge →
/// `false`.
/// #280: the registry db and its PERSIST/WAL sidecars are app artifacts,
/// never corpus — otherwise a data dir placed under a scan root makes a
/// phantom `db-journal` row appear in the coverage report.
pub(super) fn is_db_artifact(path: &Path, db: &Path) -> bool {
    if path == db {
        return true;
    }
    let (Some(name), Some(other)) = (
        db.file_name().and_then(|n| n.to_str()),
        path.file_name().and_then(|n| n.to_str()),
    ) else {
        return false;
    };
    path.parent() == db.parent()
        && ["-journal", "-wal", "-shm"]
            .iter()
            .any(|suffix| other == format!("{name}{suffix}"))
}

pub(super) fn hidden_below<T: AsRef<Path>>(path: &Path, roots: &[T]) -> bool {
    roots.iter().any(|root| {
        rootset::relative(path, root.as_ref()).is_some_and(|rel| {
            rel.components()
                .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
        })
    })
}

/// #201: a path component named `.rstxt-index` below a scan root is an
/// in-place index, never corpus. Unlike [`hidden_below`] this does **not**
/// depend on `skip_hidden`: a user who re-enables hidden scanning or replaces
/// `exclude_dirs` must still not index their own index files. The notify funnel
/// reaches `admit()` without passing through `should_descend` / `should_skip_file`,
/// so the single-file admission chain guards it too.
pub(super) fn local_index_below<T: AsRef<Path>>(path: &Path, roots: &[T]) -> bool {
    roots.iter().any(|root| {
        rootset::relative(path, root.as_ref()).is_some_and(|rel| {
            rel.components().any(|c| {
                c.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(config::LOCAL_INDEX_DIR_NAME)
            })
        })
    })
}

/// File-level exclusions shared by the main walk and the candidate pre-scan.
/// Body lifted verbatim from `Scanner::should_skip_file`; the method now just
/// gathers `&self` into a [`ScanRules`] and calls this.
pub(super) fn should_skip_file_with(path: &Path, rules: &ScanRules<'_>) -> bool {
    // #201 stage 4: content of a configured in-place root is scanned into
    // that root's own library only — never into this (global) one. Skipping
    // it here also means the deletion sweep (which only trusts `seen`)
    // removes any stale row a pre-stage-4 build left behind.
    if rules
        .local_roots
        .iter()
        .any(|r| rootset::under(path, r))
    {
        return true;
    }
    if local_index_below(path, rules.root_spellings) {
        return true; // #201: in-place index files are never corpus
    }
    if rules.cfg.skip_hidden && hidden_below(path, rules.root_spellings) {
        return true;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let name = name.to_lowercase();
    rules.cfg.exclude_patterns.iter().any(|p| {
        let p = p.to_lowercase();
        name.starts_with(&p) || name.ends_with(&p)
    })
}

pub(super) fn should_descend(cfg: &Config, entry: &DirEntry) -> bool {
    if entry.depth() == 0 {
        return true; // the root itself, even when hidden
    }
    if !entry.file_type().is_dir() {
        return true; // file-level skips happen in the scan loop
    }
    let name = entry.file_name().to_string_lossy().to_lowercase();
    if name.eq_ignore_ascii_case(config::LOCAL_INDEX_DIR_NAME) {
        return false; // #201: never descend into an in-place index dir
    }
    if cfg.skip_hidden && name.starts_with('.') {
        return false;
    }
    !cfg.exclude_dirs.iter().any(|d| d.eq_ignore_ascii_case(&name))
}

/// 票 #209: a lightweight, read-only walk that counts the *candidate* files
/// the main walk would reach and not skip. It only reads directory entries —
/// never file contents, never `update_if_changed`, never touches the
/// registry/index — so it can run in parallel with the main walk on a clone of
/// the immutable rule inputs. Unchanged files are counted too: this is a
/// candidate count, it may over-estimate the files actually ingested this
/// pass but never under-estimates the work the main walk has to look at.
///
/// Returns `Some(count)` only when every root was walked to completion;
/// either the service stop flag (#55) or a local "main walk finished" flag
/// ends the walk within one directory entry and yields `None`, so a cancelled
/// scan never publishes a half-built total and a pre-scan that lost the race
/// never delays shutdown.
pub(super) fn count_candidates(
    roots: &[PathBuf],
    cfg: &Config,
    root_spellings: &[PathBuf],
    local_roots: &[PathBuf],
    stop: &AtomicBool,
    finished: &AtomicBool,
) -> Option<u64> {
    let rules = ScanRules {
        cfg,
        root_spellings,
        local_roots,
    };
    let mut count = 0u64;
    let mut complete = true;
    'roots: for root in roots {
        // Mirror the main walk's per-root setup: an owned config/local set for
        // the `filter_entry` closure, the same `should_descend` + #201
        // in-place-root pruning (in-place roots belong to their own library).
        let walker_cfg = cfg.clone();
        let walker_locals = local_roots.to_vec();
        let walker = WalkDir::new(root).into_iter().filter_entry(move |e| {
            if !should_descend(&walker_cfg, e) {
                return false;
            }
            if e.file_type().is_dir()
                && walker_locals
                    .iter()
                    .any(|r| rootset::under(e.path(), r))
            {
                return false;
            }
            true
        });
        for entry_res in walker {
            if stop.load(Ordering::Relaxed) || finished.load(Ordering::Relaxed) {
                complete = false; // cut short: never publish a partial total
                break 'roots;
            }
            let Ok(entry) = entry_res else { continue };
            if entry.file_type().is_dir() {
                continue;
            }
            if should_skip_file_with(entry.path(), &rules) {
                continue;
            }
            count += 1;
        }
    }
    complete.then_some(count)
}

/// Pick up the parallel pre-scan's total once it arrives. `try_recv` never
/// blocks, so a pre-scan that is cancelled / still running simply leaves
/// `files_total = None` and the UI keeps its indeterminate bar (票 #209).
pub(super) fn absorb_candidate_total(rx: &mpsc::Receiver<u64>, progress: &mut ScanProgress) {
    if progress.files_total.is_none() {
        if let Ok(n) = rx.try_recv() {
            progress.files_total = Some(n);
        }
    }
}

/// Lowercase extension without the dot — the key both ledgers group by.
pub(super) fn ext_key(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default()
}

pub(super) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
