//! Batch scanner: walkdir over explicit roots, idempotent incremental
//! updates against the registry + index, deletion sweep, throttled progress.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rstxt_core::category::category_for_path;
use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FailReason, FileRecord, FileStatus, Registry};
use rstxt_core::shards::FileShard;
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
    /// Signature (mtime+size) unchanged since a recorded failure → skipped
    /// without retrying (Recoll 先例, #26 Q14). The registry row is the trace.
    UnchangedFailed,
    /// Previously indexed file removed from registry + index.
    Removed,
    /// Nothing to do (unsupported category / vanished before registration).
    Ignored,
    /// Extraction failed: recorded as `status = Failed(reason)` in meta.db,
    /// absent from the index. Retried only when the signature changes.
    Failed,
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
    /// Scan roots with every spelling we accept for them, computed once — see
    /// [`RootSpelling`]. The walk hands back paths built from the root exactly
    /// as configured, but notify (FSEvents) resolves it first (`/var/…` →
    /// `/private/var/…`), so one root has more than one spelling and both the
    /// exclusion rules (#81) and the registry keys (#84) have to speak all of
    /// them.
    roots: Vec<RootSpelling>,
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
        let roots = config
            .include_roots
            .iter()
            .map(|r| RootSpelling::new(r))
            .collect();
        Scanner {
            registry,
            indexer,
            config,
            roots,
            pending_ops: 0,
            failures_log,
        }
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
    /// spelling exactly when it must not. Root rewriting is pure path algebra.
    fn key_for(&self, path: &Path) -> PathBuf {
        self.roots
            .iter()
            .find_map(|root| root.configured_path(path))
            .unwrap_or_else(|| path.to_path_buf())
    }

    /// Add roots the walk is about to use to the spelling table.
    ///
    /// `scan` takes its roots as an argument, and in tests those differ from
    /// `config.include_roots` (often the config has no roots at all). Folding
    /// them in here is what lets `key_for` / `under_any_root` speak of a root
    /// they were not configured with. Idempotent per spelling, so a rescan of
    /// the same roots is a no-op.
    fn note_scan_roots(&mut self, roots: &[PathBuf]) {
        for root in roots {
            if self.roots.iter().any(|r| r.configured == *root) {
                continue;
            }
            self.roots.push(RootSpelling::new(root));
        }
    }

    /// Every spelling of every known scan root — what the exclusion rules match
    /// against, so a path spelled differently than its root is still judged.
    fn root_spellings(&self) -> Vec<PathBuf> {
        self.roots.iter().flat_map(|r| r.all_spellings()).collect()
    }

    /// Whether `path` sits under any known scan root, in any spelling.
    fn under_any_root(&self, path: &Path) -> bool {
        self.roots.iter().any(|r| r.owns(path))
    }

    /// Idempotent single entry point (batch scan, notify events, races all
    /// funnel here): fresh mtime+size in the registry -> no-op.
    pub fn update_if_changed(&mut self, path: &Path) -> Result<UpdateOutcome, ScanError> {
        // 票 #84: every path is keyed by its configured spelling before
        // anything else looks at it, so the walk and the watcher can never
        // write the same file under two spellings.
        let path = &self.key_for(path);
        let path_str = path.to_string_lossy().into_owned();

        // 票 #81: `skip_hidden` governs file names too, and a notify event must
        // land on the same verdict as the walk that would have reached it. An
        // already-registered path loses its row here, exactly like any other
        // path the rules just started excluding.
        if self.config.skip_hidden && hidden_below(path, &self.root_spellings()) {
            if self.registry.get(&path_str)?.is_some() {
                self.remove_file(path)?;
                return Ok(UpdateOutcome::Removed);
            }
            return Ok(UpdateOutcome::Ignored);
        }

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
                // signature unchanged → no work. A recorded failure stays
                // failed instead of being retried every pass (Recoll 先例).
                return Ok(if old.status.is_failed() {
                    UpdateOutcome::UnchangedFailed
                } else {
                    UpdateOutcome::Unchanged
                });
            }
        }

        match rstxt_parsers::extract(path) {
            Ok(ext) => {
                let rec = Self::record_for(path, mtime, size);
                // E3/E4 office extractors will return `Vec<FileShard>`; today
                // every extractor yields one body, so we write a single shard.
                // The multi-shard path is `Indexer::upsert_shards` — no other
                // change needed in the scanner.
                let shards = vec![FileShard::single(&ext.text)];
                self.indexer.upsert_shards(&rec, &shards)?;
                self.registry.upsert(&rec)?;
                self.pending_ops += 1;
                self.maybe_commit()?;
                Ok(UpdateOutcome::Indexed)
            }
            Err(e) => {
                let Some(reason) = e.fail_reason() else {
                    // Not a recordable per-file content failure (the file
                    // vanished / cannot be read, or has no extractor yet):
                    // drop any stale row and let the next pass retry.
                    if previous.is_some() {
                        self.remove_file(path)?;
                        return Ok(UpdateOutcome::Removed);
                    }
                    return Ok(UpdateOutcome::Ignored);
                };
                let rec = Self::record_for(path, mtime, size);
                self.record_failure(rec, reason, e.fail_detail(), previous.as_ref())?;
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
        // 票 #84: same key as `update_if_changed`, or a delete event spelled
        // the resolved way would miss the row the walk wrote.
        let path = &self.key_for(path);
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
        let start = Instant::now();
        let registry_rows = self.registry.list()?;
        let total_hint = registry_rows
            .iter()
            .filter(|r| self.under_any_root(Path::new(&r.path)))
            .count() as u64;

        let mut progress = ScanProgress::zero();
        let mut seen: HashSet<String> = HashSet::new();
        let mut last_emit: Option<Instant> = None;

        let mut cancelled = false;
        'roots: for root in roots {
            let cfg = self.config.clone();
            let walker = WalkDir::new(root)
                .into_iter()
                .filter_entry(move |e| should_descend(&cfg, e));
            for entry_res in walker {
                if stop.load(Ordering::Relaxed) {
                    cancelled = true;
                    break 'roots;
                }
                let Ok(entry) = entry_res else { continue };
                if entry.file_type().is_dir() {
                    continue;
                }
                let path = entry.path();
                if self.should_skip_file(path) {
                    continue;
                }
                // 票 #84: the sweep below compares these keys, so `seen` has to
                // hold the same spelling the registry does.
                seen.insert(self.key_for(path).to_string_lossy().into_owned());
                progress.files_seen += 1;
                match self.update_if_changed(path) {
                    Ok(UpdateOutcome::Indexed) => progress.files_indexed += 1,
                    Ok(UpdateOutcome::Unchanged) | Ok(UpdateOutcome::UnchangedFailed) => {
                        progress.files_skipped += 1
                    }
                    Ok(UpdateOutcome::Removed) => progress.files_removed += 1,
                    Ok(UpdateOutcome::Failed) => progress.files_failed += 1,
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

        if cancelled {
            // partial walk: committing what we indexed is safe, sweeping is not
            self.indexer.commit()?;
            self.pending_ops = 0;
            progress.elapsed = start.elapsed();
            on_progress(&progress);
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
            if self.under_any_root(Path::new(&rec.path)) {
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

    /// File-level exclusions for one walk entry: `skip_hidden` (票 #81) and
    /// `exclude_patterns`. The hidden rule measures components *below* a scan
    /// root — a dot-directory added as a scan root keeps indexing its plain
    /// files, the same exemption `should_descend` gives `depth == 0` — and it
    /// recognises every spelling of every root, so the walk and the watcher
    /// cannot reach opposite verdicts (#81, #84).
    fn should_skip_file(&self, path: &Path) -> bool {
        if self.config.skip_hidden && hidden_below(path, &self.root_spellings()) {
            return true;
        }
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
            status: FileStatus::Indexed,
            fail_detail: None,
        }
    }

    /// Record a failed extraction: the row lands in meta.db with
    /// `status = Failed(reason)` (never in the index — completeness beats
    /// partial data, #26 Q14), and a file that *was* indexed before loses its
    /// index entry so a search cannot return stale text.
    fn record_failure(
        &mut self,
        mut rec: FileRecord,
        reason: FailReason,
        detail: Option<String>,
        previous: Option<&FileRecord>,
    ) -> Result<(), ScanError> {
        rec.status = FileStatus::Failed(reason);
        rec.fail_detail = detail;
        rec.indexed_at = None; // never indexed → no "indexed at" to report
        if previous.is_some_and(|p| !p.status.is_failed()) {
            self.indexer.remove(&rec.path)?;
            self.pending_ops += 1;
        }
        self.registry.upsert(&rec)?;
        self.pending_ops += 1;
        self.maybe_commit()
    }
}

/// One scan root together with every spelling it is known by.
///
/// A scan root is a *configured* path, but the operating system reports paths
/// under it in whatever spelling the root resolves to: on macOS a `/var/…`
/// root (and every `$TMPDIR`) comes back from FSEvents as `/private/var/…`, on
/// Linux `/home/u` and a bind mount may differ the same way, and a Windows
/// junction resolves on every event. The configured spelling is the one the
/// user wrote in `config.toml` and the one results display, so it is also the
/// one we key the registry and the index by — see [`Scanner::key_for`].
#[derive(Debug, Clone)]
struct RootSpelling {
    /// The root as configured: the spelling all keys are written in.
    configured: PathBuf,
    /// The symlink-resolved spelling, when it differs (`None` if the root is
    /// already fully resolved, or does not exist).
    resolved: Option<PathBuf>,
}

impl RootSpelling {
    fn new(configured: &Path) -> Self {
        let resolved = std::fs::canonicalize(configured)
            .ok()
            .filter(|c| c != configured);
        RootSpelling {
            configured: configured.to_path_buf(),
            resolved,
        }
    }

    /// `path` rewritten onto the configured spelling, or `None` when `path` is
    /// not under this root at all.
    fn configured_path(&self, path: &Path) -> Option<PathBuf> {
        if let Ok(rel) = path.strip_prefix(&self.configured) {
            return Some(self.configured.join(rel));
        }
        let resolved = self.resolved.as_ref()?;
        let rel = path.strip_prefix(resolved).ok()?;
        Some(self.configured.join(rel))
    }

    /// Both spellings, for the exclusion rules to match against.
    fn all_spellings(&self) -> Vec<PathBuf> {
        let mut out = vec![self.configured.clone()];
        if let Some(resolved) = &self.resolved {
            out.push(resolved.clone());
        }
        out
    }

    /// Whether `path` is under this root in any spelling.
    fn owns(&self, path: &Path) -> bool {
        path.starts_with(&self.configured)
            || self
                .resolved
                .as_ref()
                .is_some_and(|resolved| path.starts_with(resolved))
    }
}

/// `skip_hidden` (票 #81): true when `path` carries a `.`-prefixed component
/// *below* one of `roots`. Roots themselves are exempt — a hidden directory you
/// asked to scan keeps indexing its plain files — and the same root-relative
/// rule feeds both the walk (`should_skip_file`) and the notify funnel
/// (`update_if_changed`) so they can never disagree. Callers pass every
/// spelling of the root they have ([`Scanner::rule_roots`]); a path outside all
/// of them is not ours to judge → `false`.
fn hidden_below<T: AsRef<Path>>(path: &Path, roots: &[T]) -> bool {
    roots.iter().any(|root| {
        path.strip_prefix(root.as_ref()).is_ok_and(|rel| {
            rel.components()
                .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
        })
    })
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
