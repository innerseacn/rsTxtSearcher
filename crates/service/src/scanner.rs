//! Batch scanner: walkdir over explicit roots, idempotent incremental
//! updates against the registry + index, deletion sweep, throttled progress.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rstxt_core::category::category_for_path;
use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileRecord, Registry};
use walkdir::{DirEntry, WalkDir};

use crate::config::Config;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScanProgress {
    pub files_seen: u64,
    pub files_indexed: u64,
    pub files_skipped: u64,
    pub files_removed: u64,
    pub files_failed: u64,
    pub elapsed: Duration,
    /// Estimated time left, based on the previous registry count as total
    /// hint; `None` while the total is unknown (first scan).
    pub eta: Option<Duration>,
    pub done: bool,
}

impl ScanProgress {
    fn zero() -> Self {
        ScanProgress {
            files_seen: 0,
            files_indexed: 0,
            files_skipped: 0,
            files_removed: 0,
            files_failed: 0,
            elapsed: Duration::ZERO,
            eta: None,
            done: false,
        }
    }

    fn eta_from(total_hint: u64, processed: u64, elapsed: Duration) -> Option<Duration> {
        if total_hint == 0 || processed == 0 || processed >= total_hint {
            return None;
        }
        let remaining = total_hint - processed;
        Some(elapsed.mul_f64(remaining as f64 / processed as f64))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// New or changed file: extracted and written to registry + index.
    Indexed,
    /// Registry mtime+size already match the file on disk.
    Unchanged,
    /// Previously indexed file removed from registry + index.
    Removed,
    /// Nothing to do (unsupported category / vanished before registration).
    Ignored,
    /// Extract failed for a file that was never indexed: not registered, not
    /// indexed, recorded in the scanner's failure log and counted in
    /// `ScanProgress::files_failed`. Not silent by design (#51): a declined
    /// file must be findable as declined, not as "nothing searchable in it".
    FailedNew,
}

#[derive(Debug)]
pub enum ScanError {
    Registry(rstxt_core::registry::Error),
    Index(tantivy::TantivyError),
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanError::Registry(e) => write!(f, "registry: {e}"),
            ScanError::Index(e) => write!(f, "index: {e}"),
        }
    }
}

impl std::error::Error for ScanError {}

impl From<rstxt_core::registry::Error> for ScanError {
    fn from(e: rstxt_core::registry::Error) -> Self {
        ScanError::Registry(e)
    }
}

impl From<tantivy::TantivyError> for ScanError {
    fn from(e: tantivy::TantivyError) -> Self {
        ScanError::Index(e)
    }
}

const COMMIT_EVERY: u64 = 200;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

pub struct Scanner {
    registry: Registry,
    indexer: Indexer,
    config: Config,
    pending_ops: u64,
    /// Where a declined file is written down: `<data dir>/logs/scan-failures.log`
    /// in production, a temp path in tests. Required rather than optional — a
    /// failure nobody can find afterwards is the same as a silent failure (#51).
    failures_log: PathBuf,
}

impl Scanner {
    /// `failures_log` receives one line per file whose extraction failed; see
    /// [`Scanner::failures_log`].
    pub fn new(
        registry: Registry,
        indexer: Indexer,
        config: Config,
        failures_log: PathBuf,
    ) -> Self {
        Scanner {
            registry,
            indexer,
            config,
            pending_ops: 0,
            failures_log,
        }
    }

    /// Idempotent single entry point (batch scan, notify events, races all
    /// funnel here): fresh mtime+size in the registry -> no-op.
    pub fn update_if_changed(&mut self, path: &Path) -> Result<UpdateOutcome, ScanError> {
        let path_str = path.to_string_lossy().into_owned();

        if !rstxt_parsers::is_extractable(path) {
            if self.registry.get(&path_str)?.is_some() {
                self.remove_file(path)?;
                return Ok(UpdateOutcome::Removed);
            }
            return Ok(UpdateOutcome::Ignored);
        }

        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(_) => {
                if self.registry.get(&path_str)?.is_some() {
                    self.remove_file(path)?;
                    return Ok(UpdateOutcome::Removed);
                }
                return Ok(UpdateOutcome::Ignored);
            }
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let size = meta.len() as i64;

        let previous = self.registry.get(&path_str)?;
        if let Some(old) = &previous {
            if old.mtime_i64 == mtime && old.size == size {
                return Ok(UpdateOutcome::Unchanged);
            }
        }

        match rstxt_parsers::extract(path) {
            Ok(ext) => {
                let rec = Self::record_for(path, mtime, size);
                self.indexer.upsert(&rec, &ext.text)?;
                self.registry.upsert(&rec)?;
                self.pending_ops += 1;
                self.maybe_commit()?;
                Ok(UpdateOutcome::Indexed)
            }
            Err(e) => {
                // Never silent, and never partial: a declined file is not
                // registered or indexed at all, and the reason is written down
                // so "this file has no searchable text" can be told apart from
                // "this file was never accepted" (#51).
                self.log_failure(path, &e);
                if previous.is_some() {
                    self.remove_file(path)?;
                    Ok(UpdateOutcome::Removed)
                } else {
                    Ok(UpdateOutcome::FailedNew)
                }
            }
        }
    }

    /// Append one line per declined file to the failure log. Best-effort: a
    /// logging failure must not turn an extraction failure into a scan error,
    /// and must never be the reason a scan stops.
    fn log_failure(&self, path: &Path, err: &rstxt_parsers::ExtractError) {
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

    /// Remove `path` from registry + index; returns whether it was registered.
    pub fn remove_file(&mut self, path: &Path) -> Result<bool, ScanError> {
        let path_str = path.to_string_lossy().into_owned();
        let had = self.registry.remove(&path_str)?;
        self.indexer.remove(&path_str)?;
        self.pending_ops += 1;
        self.maybe_commit()?;
        Ok(had)
    }

    /// Walk every root, apply exclusions, update incrementally, sweep
    /// deletions under the scanned roots, commit, report progress.
    pub fn scan(
        &mut self,
        roots: &[PathBuf],
        mut on_progress: impl FnMut(&ScanProgress),
    ) -> Result<ScanProgress, ScanError> {
        let start = Instant::now();
        let registry_rows = self.registry.list()?;
        let total_hint = registry_rows
            .iter()
            .filter(|r| roots.iter().any(|root| Path::new(&r.path).starts_with(root)))
            .count() as u64;

        let mut progress = ScanProgress::zero();
        let mut seen: HashSet<String> = HashSet::new();
        let mut last_emit: Option<Instant> = None;

        for root in roots {
            let cfg = self.config.clone();
            let walker = WalkDir::new(root)
                .into_iter()
                .filter_entry(move |e| should_descend(&cfg, e));
            for entry_res in walker {
                let Ok(entry) = entry_res else { continue };
                if entry.file_type().is_dir() {
                    continue;
                }
                let path = entry.path();
                if self.should_skip_file(path) {
                    continue;
                }
                seen.insert(path.to_string_lossy().into_owned());
                progress.files_seen += 1;
                match self.update_if_changed(path) {
                    Ok(UpdateOutcome::Indexed) => progress.files_indexed += 1,
                    Ok(UpdateOutcome::Unchanged) => progress.files_skipped += 1,
                    Ok(UpdateOutcome::Removed) => progress.files_removed += 1,
                    // A declined file is a failure the user needs to see, not a neutral
                    // no-op: it counts here and its reason is in the failure log.
                    Ok(UpdateOutcome::FailedNew) => progress.files_failed += 1,
                    Ok(UpdateOutcome::Ignored) => {}
                    Err(_) => progress.files_failed += 1,
                }
                if last_emit.is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL) {
                    progress.elapsed = start.elapsed();
                    let processed = progress.files_indexed + progress.files_skipped;
                    progress.eta = ScanProgress::eta_from(total_hint, processed, progress.elapsed);
                    on_progress(&progress);
                    last_emit = Some(Instant::now());
                }
            }
        }

        // deletion sweep: registered rows under these roots that the walk
        // never saw (deleted, or newly excluded by rules)
        for rec in &registry_rows {
            if seen.contains(&rec.path) {
                continue;
            }
            if roots
                .iter()
                .any(|root| Path::new(&rec.path).starts_with(root))
            {
                self.registry.remove(&rec.path)?;
                self.indexer.remove(&rec.path)?;
                self.pending_ops += 1;
                progress.files_removed += 1;
            }
        }

        self.indexer.commit()?;
        self.pending_ops = 0;
        progress.done = true;
        progress.elapsed = start.elapsed();
        let processed = progress.files_indexed + progress.files_skipped;
        progress.eta = ScanProgress::eta_from(total_hint, processed, progress.elapsed);
        on_progress(&progress);
        Ok(progress)
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Commit pending index ops immediately (used by the watcher after each
    /// debounced event batch so searches see fresh results).
    pub fn commit(&mut self) -> Result<(), ScanError> {
        self.indexer.commit()?;
        self.pending_ops = 0;
        Ok(())
    }

    fn should_skip_file(&self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let name = name.to_lowercase();
        self.config.exclude_patterns.iter().any(|p| {
            let p = p.to_lowercase();
            name.starts_with(&p) || name.ends_with(&p)
        })
    }

    fn maybe_commit(&mut self) -> Result<(), ScanError> {
        if self.pending_ops >= COMMIT_EVERY {
            self.indexer.commit()?;
            self.pending_ops = 0;
        }
        Ok(())
    }

    fn record_for(path: &Path, mtime: i64, size: i64) -> FileRecord {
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
        }
    }
}

fn should_descend(cfg: &Config, entry: &DirEntry) -> bool {
    if entry.depth() == 0 {
        return true; // the root itself, even when hidden
    }
    if !entry.file_type().is_dir() {
        return true; // file-level skips happen in the scan loop
    }
    let name = entry.file_name().to_string_lossy().to_lowercase();
    if cfg.skip_hidden && name.starts_with('.') {
        return false;
    }
    !cfg.exclude_dirs.iter().any(|d| d.eq_ignore_ascii_case(&name))
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
