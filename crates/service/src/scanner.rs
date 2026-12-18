//! Batch scanner: walkdir over explicit roots, idempotent incremental
//! updates against the registry + index, deletion sweep, throttled progress.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rstxt_core::category::category_for_path;
use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{
    FailReason, FileRecord, FileStatus, Registry, UnsupportedFile,
};
use rstxt_core::rootset;
use rstxt_core::shards::FileShard;
use rstxt_plugins::PluginHost;
use walkdir::{DirEntry, WalkDir};

use crate::config::{self, Config};
use crate::profile::{Stage, ScanProfile};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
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
}

impl ScanProgress {
    fn zero() -> Self {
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
        }
    }

    /// ETA from a total and the work done so far. The total is the candidate
    /// count when known, else the registry hint (票 #209). Both boundary cases
    /// — `total == 0` (empty tree) and `processed >= total` (caught up / the
    /// candidate count was an under-estimate after mid-scan churn) — return
    /// `None` rather than panicking on an unsigned subtraction.
    fn eta_from(total_hint: u64, processed: u64, elapsed: Duration) -> Option<Duration> {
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
    fn refresh_eta(&mut self, registry_hint: u64) {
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
    fn record_outcome(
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
    fn record(&mut self, outcome: UpdateOutcome) {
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

#[derive(Debug)]
pub enum ScanError {
    Registry(rstxt_core::registry::Error),
    Index(tantivy::TantivyError),
}

/// Why a forced single-file re-extract (#130) did not complete. `WrongPassword`
/// is the ticket's dedicated semantic: nothing was recorded and the file's
/// 加密 state in meta.db is untouched — never folded into a parse failure.
#[derive(Debug)]
pub enum ReextractError {
    /// The supplied password did not verify against the container's verifier.
    WrongPassword,
    /// Internal scan failure (registry/SQL/Tantivy).
    Scan(ScanError),
}

impl std::fmt::Display for ReextractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReextractError::WrongPassword => write!(f, "wrong password"),
            ReextractError::Scan(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ReextractError {}

impl From<ScanError> for ReextractError {
    fn from(e: ScanError) -> Self {
        ReextractError::Scan(e)
    }
}

impl From<rstxt_core::registry::Error> for ReextractError {
    fn from(e: rstxt_core::registry::Error) -> Self {
        ReextractError::Scan(ScanError::Registry(e))
    }
}

impl From<tantivy::TantivyError> for ReextractError {
    fn from(e: tantivy::TantivyError) -> Self {
        ReextractError::Scan(ScanError::Index(e))
    }
}

/// What [`Scanner::extract_and_store`] can fail with, split so the unlock
/// path can answer "wrong password" without inventing a scan error.
enum StoreError {
    WrongPassword,
    Scan(ScanError),
}

impl StoreError {
    /// One unambiguous constructor for every `map_err` site (the plain
    /// `From` impls are ambiguous between ScanError/registry/Tantivy).
    fn scan(e: impl Into<ScanError>) -> Self {
        StoreError::Scan(e.into())
    }

    /// The scan-path reading of a store failure.
    ///
    /// update_if_changed calls extract_and_store with password = None, and
    /// that variant only exists on the explicit-password path, so the
    /// WrongPassword arm is unreachable from here. It is kept (rather than
    /// unreachable!) so a stray variant still lands as an internal scan
    /// error instead of a panic or a bogus parse failure.
    fn into_scan_error(self) -> ScanError {
        match self {
            StoreError::Scan(e) => e,
            StoreError::WrongPassword => ScanError::Registry(rstxt_core::registry::Error::Io(
                std::io::Error::other("WrongPassword outside the unlock path"),
            )),
        }
    }
}

impl From<StoreError> for ReextractError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::WrongPassword => ReextractError::WrongPassword,
            StoreError::Scan(e) => ReextractError::Scan(e),
        }
    }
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

const COMMIT_EVERY: u64 = 1000; // #284: Tantivy commit costs ~1s each; batch less often
/// writes serialized while pure parsing runs in parallel.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

pub struct Scanner {
    registry: Registry,
    indexer: Indexer,
    config: Config,
    /// Scan roots, as configured. The walk hands back paths built from the root
    /// exactly as configured, but notify (FSEvents) resolves it first (`/var/…`
    /// → `/private/var/…`), so one root has more than one spelling: every
    /// spelling is derived through [`rootset`] and cached in `root_spellings`,
    /// which the per-row sweep consults without repeating `canonicalize`.
    roots: Vec<PathBuf>,
    root_spellings: Vec<PathBuf>,
    pending_ops: u64,
    /// Where a declined file is written down: `<data dir>/logs/scan-failures.log`
    /// in production, a temp path in tests. Required rather than optional — a
    /// failure nobody can find afterwards is the same as a silent failure (#51).
    failures_log: PathBuf,
    /// #201 stage 4: configured in-place roots that belong to their **own**
    /// libraries, never to this one. Set only on the global scanner; a
    /// per-library scanner leaves it empty so it can index its own root. A
    /// path below any of these is refused by both the walk
    /// ([`Scanner::should_skip_file`]) and the notify funnel
    /// ([`Scanner::admit`]), and any row a pre-stage-4 build left in this
    /// library is swept on the next scan because it is never `seen` (privacy
    /// cleanup on upgrade). Read-only roots that failed to build are included
    /// here too — "skipped" must never mean "fell back to the global library".
    local_roots: Vec<PathBuf>,
    /// Every accepted spelling of each `local_roots` entry, paired by index.
    /// Computed once in [`Scanner::with_local_roots`]: the notify funnel asks
    /// "is this path someone else's" per event, and that must not
    /// `canonicalize` (decision #251 A, exec #257).
    local_spellings: Vec<Vec<PathBuf>>,
    /// #277 stage telemetry. The log path is derived from `failures_log`'s
    /// parent so no constructor signature changes; the gate is read once per
    /// process, and when off every `start` returns `None` (no clock, no alloc).
    profile: ScanProfile,
    /// #278: true while a `scan_cancellable` pass owns the write path. Only
    /// batch scans open an explicit SQLite transaction; single-file entry
    /// points (watcher, forced re-extract) keep their autocommit behaviour
    /// and simply join a scan's transaction if one is already open.
    batching: bool,
    /// #319/#324: first-party plugin host. Claim-only path admission lives in
    /// the injected format table; derived text comes from this host and is
    /// aggregated into shards by store_extracted. None in local-index
    /// scanners and in all existing tests (byte-identical behaviour).
    plugins: Option<Arc<PluginHost>>,
    #[cfg(test)]
    batch_counts: (u32, u32), // (begun, committed) — asserted by #278 tests
}

/// Which entry point is asking for admission, and therefore whether an
/// unchanged signature may short-circuit the work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdmitMode {
    /// update_if_changed: an unchanged mtime+size is a no-op.
    Idempotent,
    /// reextract_with_password (#130): extract even when the signature
    /// still matches, because the password just changed what we can read.
    Forced,
}

/// Verdict of the shared admission chain — everything both single-file
/// entry points must decide before an extractor is allowed to run.
#[derive(Debug)]
enum Admit {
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

impl Scanner {
    /// `failures_log` receives one line per file whose extraction failed; see
    /// [`Scanner::failures_log`].
    pub fn new(
        registry: Registry,
        indexer: Indexer,
        config: Config,
        failures_log: PathBuf,
    ) -> Self {
        let roots = config.include_roots.clone();
        let root_spellings = roots.iter().flat_map(|r| rootset::spellings(r)).collect();
        let profile_log = failures_log.with_file_name("scan-profile.log");
        Scanner {
            registry,
            indexer,
            config,
            roots,
            root_spellings,
            pending_ops: 0,
            failures_log,
            plugins: None,
            batching: false,
            #[cfg(test)]
            batch_counts: (0, 0),
            local_roots: Vec::new(),
            local_spellings: Vec::new(),
            profile: ScanProfile::new(profile_log),
        }
    }

    /// Start a stage clock, or `None` when profiling is off.
    fn stage_start(&self, stage: Stage) -> Option<Instant> {
        self.profile.start(stage)
    }

    /// Close a stage clock. `None` is the disabled path: nothing to record.
    fn stage_finish(&mut self, stage: Stage, start: Option<Instant>, path: &Path) {
        if let Some(start) = start {
            self.profile.record(stage, start.elapsed(), path);
        }
    }

    /// #278: join the scan's open SQLite transaction before any write.
    /// Outside a scan batching is off, so this is a no-op and every write
    /// keeps its historic autocommit behaviour.
    fn ensure_batch(&mut self) -> Result<(), ScanError> {
        if !self.batching {
            return Ok(());
        }
        let _was_open = self.registry.in_batch();
        self.registry.begin_batch().map_err(ScanError::Registry)?;
        #[cfg(test)]
        if !_was_open {
            self.batch_counts.0 += 1;
        }
        Ok(())
    }

    /// One commit, timed as the `commit` stage. Used by the periodic gate,
    /// the explicit end-of-scan commit, and the single-file paths alike.
    /// #278: Tantivy commits first, then the SQLite batch — a crash in
    /// between leaves an index row without a registry row (self-healing on
    /// the next mtime+size pass), never the reverse.
    fn commit_timed(&mut self) -> Result<(), ScanError> {
        let start = self.stage_start(Stage::Commit);
        // #282: keep `commit` as the total; split the two halves with the
        // same zero-cost gate (off = no clock, no alloc).
        let tantivy_start = self.stage_start(Stage::CommitTantivy);
        let mut result: Result<u64, ScanError> = self.indexer.commit().map_err(ScanError::Index);
        self.stage_finish(Stage::CommitTantivy, tantivy_start, Path::new("<commit-tantivy>"));
        if self.registry.in_batch() {
            let sqlite_start = self.stage_start(Stage::CommitSqlite);
            if result.is_err() {
                // Tantivy failed: never leave a half-finished SQLite batch behind.
                let _ = self.registry.rollback_batch();
            } else {
                result = self.registry.commit_batch().map_err(ScanError::Registry).map(|()| 0);
                if result.is_err() {
                    let _ = self.registry.rollback_batch();
                } else {
                    #[cfg(test)]
                    {
                        self.batch_counts.1 += 1;
                    }
                }
            }
            self.stage_finish(Stage::CommitSqlite, sqlite_start, Path::new("<commit-sqlite>"));
        }
        self.stage_finish(Stage::Commit, start, Path::new("<commit>"));
        result?;
        self.pending_ops = 0;
        Ok(())
    }

    /// #201 stage 4: mark the roots whose content lives in a separate in-place
    /// library. The global scanner receives every configured
    /// `local_index_roots` entry; a per-library scanner keeps the default empty
    /// set. Consumed by [`Scanner::should_skip_file`] / [`Scanner::admit`].
    pub(crate) fn with_local_roots(mut self, roots: Vec<PathBuf>) -> Self {
        // Cached once, at the same moment the roots arrive (#257): the notify
        // funnel consults this table per event.
        self.local_spellings = roots.iter().map(|r| rootset::spellings(r)).collect();
        self.local_roots = roots;
        self
    }

    /// #319: attach the first-party plugin host. Claim-only path predicates
    /// are injected into the parsers registry at service startup; this handle is
    /// only the derived-text seam used by store_extracted.
    pub(crate) fn with_plugins(mut self, host: Arc<PluginHost>) -> Self {
        self.plugins = Some(host);
        self
    }

    /// Mark the start of a real scan batch: plugin processes stay alive across
    /// files and are stopped once, at the end of the batch (#315/#324).
    pub(crate) fn begin_plugin_batch(&mut self) {
        if let Some(host) = &self.plugins {
            host.begin_batch();
        }
    }

    /// Never called from commit()/maybe_commit(): the watcher and the periodic
    /// batch gate also commit, which would kill a plugin mid-scan.
    pub(crate) fn end_plugin_batch(&mut self) {
        if let Some(host) = &self.plugins {
            host.end_batch();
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
    /// spelling exactly when it must not. Root rewriting is pure path algebra
    /// (the shared fold lives in [`rootset::configured_path`]).
    fn key_for(&self, path: &Path) -> PathBuf {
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
    fn note_scan_roots(&mut self, roots: &[PathBuf]) {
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
    fn root_spellings(&self) -> Vec<PathBuf> {
        self.root_spellings.clone()
    }

    /// Whether `path` sits under any known scan root, in any spelling.
    fn under_any_root(&self, path: &Path) -> bool {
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
    fn admit(&mut self, path: &Path, mode: AdmitMode) -> Result<Admit, ScanError> {
        // #277: one clock around the whole chain, including every early
        // return (Unchanged / Unsupported / Removed are real admission work).
        let start = self.stage_start(Stage::Admit);
        let outcome = self.admit_inner(path, mode);
        self.stage_finish(Stage::Admit, start, path);
        outcome
    }

    fn admit_inner(&mut self, path: &Path, mode: AdmitMode) -> Result<Admit, ScanError> {
        // 票 #84: every path is keyed by its configured spelling before
        // anything else looks at it, so the walk and the watcher can never
        // write the same file under two spellings.
        let path = &self.key_for(path);
        let path_str = path.to_string_lossy().into_owned();

        // #280: watcher events bypass `should_skip_file`, so the single-file
        // admission chain needs the same db-artifact guard as the walk.
        if is_db_artifact(path, self.registry.db_path()) {
            if self.registry.get(&path_str)?.is_some() {
                self.remove_file(path)?;
            }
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
            if self.registry.get(&path_str)?.is_some() {
                self.remove_file(path)?;
            }
            return Ok(Admit::Ignored);
        }

        // #201: the in-place index is never corpus, even with `skip_hidden =
        // false` (notify events bypass the walk's directory pruning entirely).
        // Drop a stale row if the rules just started excluding this path.
        if local_index_below(path, &self.root_spellings()) {
            if self.registry.get(&path_str)?.is_some() {
                self.remove_file(path)?;
            }
            return Ok(Admit::Ignored);
        }

        // 票 #81: `skip_hidden` governs file names too, and a notify event must
        // land on the same verdict as the walk that would have reached it. An
        // already-registered path loses its row here, exactly like any other
        // path the rules just started excluding.
        if self.config.skip_hidden && hidden_below(path, &self.root_spellings()) {
            if self.registry.get(&path_str)?.is_some() {
                self.remove_file(path)?;
                return Ok(Admit::Removed);
            }
            return Ok(Admit::Ignored);
        }

        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(_) => {
                if self.registry.get(&path_str)?.is_some() {
                    self.remove_file(path)?;
                    return Ok(Admit::Removed);
                }
                return Ok(Admit::Ignored);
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
            if self.registry.get(&path_str)?.is_some() {
                self.remove_file(path)?;
            }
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
    fn reextract_one_forced(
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
        let mut counts = ReparseCounts::default();
        for path in paths {
            let outcome = match self.reextract_one_forced(path, None) {
                Ok(outcome) => outcome,
                // A batch carries no password, so the parser cannot answer
                // WrongPassword; reachability guarded rather than panicking.
                Err(ReextractError::WrongPassword) => UpdateOutcome::Failed,
                Err(ReextractError::Scan(e)) => return Err(e),
            };
            counts.record(outcome);
        }
        // One commit for the whole group — never one per file.
        self.commit()?;
        Ok(counts)
    }

    /// Shared tail of [`Self::update_if_changed`] and
    /// [`Self::reextract_one_forced`]: run the extraction and write the
    /// outcome to registry + index + failure log.
    fn extract_and_store(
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
    fn store_extracted(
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
                                let err_rec = Self::record_for(path, mtime, size);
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

    /// Record a file the scanner cannot extract in the coverage ledger (票 #98).
    ///
    /// Idempotent per path (the registry only bumps the rollup when the path
    /// is new), so a rescan that changed nothing leaves the aggregate exactly
    /// as the UI last showed it. A file that has become extractable or has
    /// been fixed is dropped from the same ledger, so a path is never counted
    /// in both reports.
    fn record_unsupported(&mut self, path: &Path, mtime: i64, size: i64) -> Result<(), ScanError> {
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
                        let emit_start = self.stage_start(Stage::Emit);
                        on_progress(&progress);
                        self.stage_finish(Stage::Emit, emit_start, Path::new("<progress>"));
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
            progress.elapsed = start.elapsed();
            absorb_candidate_total(&total_rx, &mut progress);
            progress.refresh_eta(total_hint);
            let emit_start = self.stage_start(Stage::Emit);
            on_progress(&progress);
            self.stage_finish(Stage::Emit, emit_start, Path::new("<progress>"));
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
        let emit_start = self.stage_start(Stage::Emit);
        on_progress(&progress);
        self.stage_finish(Stage::Emit, emit_start, Path::new("<progress>"));
        self.profile.finish(roots, progress.elapsed, "complete");
        Ok(progress)
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Commit pending index ops immediately (used by the watcher after each
    /// debounced event batch so searches see fresh results).
    pub fn commit(&mut self) -> Result<(), ScanError> {
        self.commit_timed()
    }

    /// File-level exclusions for one walk entry: `skip_hidden` (票 #81) and
    /// `exclude_patterns`. The hidden rule measures components *below* a scan
    /// root — a dot-directory added as a scan root keeps indexing its plain
    /// files, the same exemption `should_descend` gives `depth == 0` — and it
    /// recognises every spelling of every root, so the walk and the watcher
    /// cannot reach opposite verdicts (#81, #84).
    fn should_skip_file(&self, path: &Path) -> bool {
        // #280: PERSIST keeps a meta.db-journal beside the registry; the app's
        // own database artifacts are never corpus, even when the data dir is
        // inside a scan root (the coverage-report integration tests do this).
        if is_db_artifact(path, self.registry.db_path()) {
            return true;
        }
        let spellings = self.root_spellings();
        should_skip_file_with(
            path,
            &ScanRules {
                cfg: &self.config,
                root_spellings: &spellings,
                local_roots: &self.local_roots,
            },
        )
    }

    fn maybe_commit(&mut self) -> Result<(), ScanError> {
        if self.pending_ops >= COMMIT_EVERY {
            self.commit_timed()?;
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
            failed_at: None,
            no_text_layer: false,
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
fn is_db_artifact(path: &Path, db: &Path) -> bool {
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

fn hidden_below<T: AsRef<Path>>(path: &Path, roots: &[T]) -> bool {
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
fn local_index_below<T: AsRef<Path>>(path: &Path, roots: &[T]) -> bool {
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

/// The immutable inputs to the file-exclusion rules (票 #209). Bundled so the
/// main walk and the parallel candidate pre-scan judge files through the very
/// same code on the very same data — their "is this a candidate?" verdicts
/// cannot drift even when skip_hidden / exclude_dirs / exclude_patterns or the
/// #201 in-place-root rules change.
struct ScanRules<'a> {
    cfg: &'a Config,
    root_spellings: &'a [PathBuf],
    local_roots: &'a [PathBuf],
}

/// File-level exclusions shared by the main walk and the candidate pre-scan.
/// Body lifted verbatim from `Scanner::should_skip_file`; the method now just
/// gathers `&self` into a [`ScanRules`] and calls this.
fn should_skip_file_with(path: &Path, rules: &ScanRules<'_>) -> bool {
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

fn should_descend(cfg: &Config, entry: &DirEntry) -> bool {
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
fn count_candidates(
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
fn absorb_candidate_total(rx: &mpsc::Receiver<u64>, progress: &mut ScanProgress) {
    if progress.files_total.is_none() {
        if let Ok(n) = rx.try_recv() {
            progress.files_total = Some(n);
        }
    }
}

/// Lowercase extension without the dot — the key both ledgers group by.
fn ext_key(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default()
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Shared cross-crate test fixture: the mock sidecar helper lives beside the
/// rstxt-plugins integration tests, and this crate includes the same file so
/// scanner lifecycle tests spawn the identical mock binary. Test-only.
#[cfg(test)]
#[path = "../../plugins/tests/support/mock_plugin.rs"]
#[allow(dead_code)]
mod mock_plugin_support;

#[cfg(test)]
mod tests {
    use super::mock_plugin_support;
    use super::*;

    /// A scan error whose origin is the registry, not the parser (票 #101).
    /// Tests build it directly: a real SQLite/Tantivy fault cannot be injected
    /// without touching `rstxt-core`, so the invariant is pinned at the exact
    /// classification point the scan loop calls.
    fn internal_error() -> ScanError {
        ScanError::Registry(rstxt_core::registry::Error::Io(std::io::Error::other(
            "simulated registry failure",
        )))
    }

    #[test]
    fn internal_scan_error_never_counts_as_a_parse_failure() {
        let mut progress = ScanProgress::zero();
        let mut exts = HashSet::new();

        progress.record_outcome(Path::new("/scanned/a.txt"), Err(internal_error()), &mut exts);

        assert_eq!(progress.files_errors, 1, "registry fault has its own ledger");
        assert_eq!(
            progress.files_failed, 0,
            "nothing was parsed, so nothing failed to parse"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_root_matching_is_case_insensitive() {
        let configured = Path::new(r"c:\Users\Inner\Docs");
        let event_path = Path::new(r"C:\users\inner\docs\a.txt");

        assert_eq!(
            rootset::configured_path(event_path, configured),
            Some(PathBuf::from(r"c:\Users\Inner\Docs\a.txt")),
            "a differently-cased event path must key back to the configured spelling"
        );
        assert!(
            rootset::spellings(configured)
                .iter()
                .any(|s| rootset::under(event_path, s)),
            "the event is owned by this root in at least one spelling"
        );
    }

    #[test]
    fn parse_failure_never_counts_as_an_internal_error() {
        let mut progress = ScanProgress::zero();
        let mut exts = HashSet::new();

        progress.record_outcome(
            Path::new("/scanned/b.txt"),
            Ok(UpdateOutcome::Failed),
            &mut exts,
        );

        assert_eq!(progress.files_failed, 1, "parser declined this file");
        assert_eq!(progress.files_errors, 0, "the scanner itself did not fail");
    }

    /// #173: the panel's summary line buckets every forced verdict into exactly
    /// one of 「已索引 / 仍失败 / 已不在」, without double-counting. `Forced`
    /// admission never yields `Unchanged`, so the buckets are unambiguous.
    #[test]
    fn reparse_counts_bucket_each_forced_outcome_once() {
        let mut counts = ReparseCounts::default();
        counts.record(UpdateOutcome::Indexed);
        counts.record(UpdateOutcome::Indexed);
        counts.record(UpdateOutcome::Failed);
        counts.record(UpdateOutcome::Removed);
        counts.record(UpdateOutcome::Ignored);
        assert_eq!(counts.indexed, 2);
        assert_eq!(counts.still_failed, 1);
        assert_eq!(counts.gone, 2, "Removed + Ignored: files no longer there");
    }

    /// #201: the in-place index directory is pruned by the walk regardless of
    /// `skip_hidden` (which is `true` by default but is user-configurable).
    #[test]
    fn local_index_dir_is_pruned_even_with_hidden_scanning_on() {
        let base =
            std::env::temp_dir().join(format!("rstxt-scanner-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("docs");
        let local = config::local_index_dir(&root);
        let notes = root.join("notes");
        std::fs::create_dir_all(&local).unwrap();
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(local.join("meta.json"), "{}").unwrap();

        let entries: Vec<DirEntry> = WalkDir::new(&root)
            .into_iter()
            .filter_map(Result::ok)
            .collect();
        let local_entry = entries
            .iter()
            .find(|e| e.path() == local.as_path())
            .expect("local index dir was walked");
        let notes_entry = entries
            .iter()
            .find(|e| e.path() == notes.as_path())
            .expect("ordinary dir was walked");

        for skip_hidden in [true, false] {
            let cfg = Config {
                skip_hidden,
                ..Default::default()
            };
            assert!(
                !should_descend(&cfg, local_entry),
                "skip_hidden={skip_hidden} must still prune the in-place index dir"
            );
            assert!(
                should_descend(&cfg, notes_entry),
                "an ordinary directory must still be descended"
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn local_index_below_matches_only_components_under_a_root() {
        let roots = vec![Path::new("/data/docs")];
        assert!(local_index_below(
            Path::new("/data/docs/.rstxt-index/index/meta.json"),
            &roots
        ));
        assert!(local_index_below(
            Path::new("/data/docs/sub/.RSTXT-INDEX/x.txt"),
            &roots
        ));
        assert!(!local_index_below(Path::new("/data/docs/notes/a.txt"), &roots));
        assert!(!local_index_below(
            Path::new("/elsewhere/.rstxt-index/a.txt"),
            &roots
        ));
    }

    /// #280: the registry db and its sidecars are app artifacts, never corpus
    /// — including when the data dir is placed under a scan root.
    #[test]
    fn db_artifacts_are_never_corpus() {
        let db = Path::new("/data/.rstxt/meta.db");
        assert!(is_db_artifact(db, db));
        for suffix in ["-journal", "-wal", "-shm"] {
            assert!(is_db_artifact(
                Path::new(&format!("/data/.rstxt/meta.db{suffix}")),
                db
            ));
        }
        assert!(!is_db_artifact(Path::new("/data/.rstxt/notes.txt"), db));
        assert!(!is_db_artifact(Path::new("/other/meta.db-journal"), db));
    }

    /// #201: notify events go straight to `admit()` and never pass the walk's
    /// directory pruning, so the admission chain itself must reject index files
    /// when `skip_hidden = false`.
    #[test]
    fn admit_ignores_local_index_files_when_hidden_scanning_is_off() {
        let base =
            std::env::temp_dir().join(format!("rstxt-scanner-admit-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("docs");
        let index_file = config::local_index_dir(&root).join("index").join("seg.bin");
        std::fs::create_dir_all(index_file.parent().unwrap()).unwrap();
        std::fs::write(&index_file, "index bytes").unwrap();
        let data = base.join("data");
        std::fs::create_dir_all(&data).unwrap();

        let registry = Registry::open(&data.join("meta.db")).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let cfg = Config {
            include_roots: vec![root],
            skip_hidden: false,
            ..Default::default()
        };
        let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));

        let outcome = scanner.update_if_changed(&index_file).unwrap();
        assert!(matches!(outcome, UpdateOutcome::Ignored), "got {outcome:?}");
        assert_eq!(scanner.registry().count_files().unwrap(), 0, "no corpus row");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// #277: the telemetry is wired into the real scan pipeline, not just
    /// unit-tested in isolation. One enabled pass writes a full seven-stage
    /// line; a disabled pass writes nothing at all.
    #[test]
    fn scan_writes_profile_log_only_when_enabled() {
        let base =
            std::env::temp_dir().join(format!("rstxt-profile-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("corpus");
        let data = base.join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(root.join("a.txt"), "hello world").unwrap();
        std::fs::write(root.join("b.rs"), "fn main() {}").unwrap();
        let log = data.join("logs").join("scan-profile.log");

        {
            let registry = Registry::open(&data.join("meta.db")).unwrap();
            let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
            let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
            let cfg = Config {
                include_roots: vec![root.clone()],
                ..Default::default()
            };
            let mut scanner =
                Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));
            scanner.profile = ScanProfile::new_at(log.clone(), true);
            let progress = scanner.scan(std::slice::from_ref(&root), |_| {}).unwrap();
            assert_eq!(progress.files_indexed, 2);
        }
        let text = std::fs::read_to_string(&log).unwrap();
        for token in [
            "status=complete",
            "walk:n=",
            "admit:n=",
            "extract:n=",
            "extract[text]:n=",
            "extract[code]:n=",
            "index:n=",
            "registry:n=",
            "commit:n=",
            "commit_tantivy:n=",
            "commit_sqlite:n=",
            "emit:n=",
        ] {
            assert!(text.contains(token), "missing {token} in: {text}");
        }

        let quiet_data = base.join("quiet");
        std::fs::create_dir_all(&quiet_data).unwrap();
        let quiet_log = quiet_data.join("logs").join("scan-profile.log");
        let registry = Registry::open(&quiet_data.join("meta.db")).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&quiet_data.join("index")).unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let cfg = Config {
            include_roots: vec![root.clone()],
            ..Default::default()
        };
        let mut scanner = Scanner::new(registry, indexer, cfg, quiet_data.join("scan-failures.log"));
        scanner.scan(std::slice::from_ref(&root), |_| {}).unwrap();
        assert!(!quiet_log.exists(), "gate off writes no log");

        let _ = std::fs::remove_dir_all(&base);
    }

    // ---- 票 #209: determinate progress ----

    #[test]
    fn eta_from_handles_zero_and_caught_up_boundaries() {
        let elapsed = Duration::from_secs(10);
        assert_eq!(ScanProgress::eta_from(0, 5, elapsed), None, "empty tree");
        assert_eq!(ScanProgress::eta_from(10, 0, elapsed), None, "no work yet");
        assert_eq!(ScanProgress::eta_from(10, 10, elapsed), None, "all done");
        assert_eq!(
            ScanProgress::eta_from(10, 12, elapsed),
            None,
            "candidate count under-estimated after mid-scan churn: no panic, no negative ETA"
        );
        assert_eq!(
            ScanProgress::eta_from(10, 5, elapsed),
            Some(Duration::from_secs(10))
        );
    }

    #[test]
    fn refresh_eta_prefers_candidate_total_and_covers_first_scan() {
        let mut p = ScanProgress::zero();
        p.files_seen = 5; // processed = 5, same unit as files_total
        p.elapsed = Duration::from_secs(10);

        // no candidate total yet → old registry hint (100) is the denominator
        p.refresh_eta(100);
        assert_eq!(p.eta, Some(Duration::from_secs(190)));

        // first scan: registry hint is 0, but a landed candidate total gives ETA
        p.files_total = Some(10);
        p.refresh_eta(0);
        assert_eq!(p.eta, Some(Duration::from_secs(10)), "first scan now has an ETA");

        // once the candidate total is known it wins over the registry hint
        p.refresh_eta(100);
        assert_eq!(p.eta, Some(Duration::from_secs(10)));
    }

    #[test]
    fn eta_uses_seen_so_failures_do_not_stall_the_estimate() {
        let mut p = ScanProgress::zero();
        p.files_total = Some(10);
        p.files_seen = 9;
        p.files_failed = 8; // only 1 indexed — indexed+skipped would be 1, not 9
        p.elapsed = Duration::from_secs(9);
        p.refresh_eta(0);
        assert!(
            p.eta.is_some_and(|e| e < Duration::from_secs(2)),
            "ETA must converge against files_seen (≈1s left), not indexed+skipped (≈81s)"
        );
    }

    #[test]
    fn absorb_candidate_total_never_blocks_or_flip_flops() {
        let (tx, rx) = mpsc::channel::<u64>();
        let mut p = ScanProgress::zero();
        absorb_candidate_total(&rx, &mut p);
        assert_eq!(p.files_total, None, "pending pre-scan keeps the bar indeterminate");

        tx.send(7).unwrap();
        tx.send(9).unwrap(); // a late value must never overwrite the first count
        absorb_candidate_total(&rx, &mut p);
        assert_eq!(p.files_total, Some(7));
    }

    #[test]
    fn candidate_count_honours_stop_without_a_partial_total() {
        let base =
            std::env::temp_dir().join(format!("rstxt-scanner-prescan-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("docs");
        std::fs::create_dir_all(&root).unwrap();
        for i in 0..3 {
            std::fs::write(root.join(format!("f{i}.txt")), "body").unwrap();
        }
        let cfg = Config {
            include_roots: vec![root.clone()],
            ..Default::default()
        };
        let spellings = vec![root.clone()];
        let stop = AtomicBool::new(true); // cancelled before the walk starts
        let finished = AtomicBool::new(false);

        let n = count_candidates(
            std::slice::from_ref(&root),
            &cfg,
            &spellings,
            &[],
            &stop,
            &finished,
        );
        assert_eq!(n, None, "a cancelled pre-scan yields no half-built total");

        stop.store(false, Ordering::Relaxed);
        let n = count_candidates(
            std::slice::from_ref(&root),
            &cfg,
            &spellings,
            &[],
            &stop,
            &finished,
        );
        assert_eq!(n, Some(3));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The candidate total and the main walk's `files_seen` must derive from
    /// the same `should_descend` / `should_skip_file` rules — otherwise the
    /// determinate bar divides by an unrelated denominator. This tree exercises
    /// hidden dirs/files, exclude_dirs, exclude_patterns, the #201 in-place
    /// index dir and a configured in-place root.
    #[test]
    fn candidate_total_matches_files_seen_under_all_exclusion_rules() {
        let base =
            std::env::temp_dir().join(format!("rstxt-scanner-total-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("docs");
        let local = root.join("private"); // nested in-place root → pruned by both walks
        for dir in [
            root.clone(),
            local.clone(),
            root.join(".hidden"),
            root.join("build"),
            config::local_index_dir(&root).join("index"),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
        }
        for f in [
            root.join("a.txt"),
            root.join("b.txt"),
            root.join(".hidden").join("h.txt"),
            root.join(".secret.txt"),
            root.join("build").join("x.txt"),
            root.join("skip.tmp"),
            config::local_index_dir(&root).join("index").join("seg.bin"),
            local.join("c.txt"),
        ] {
            std::fs::write(f, "body").unwrap();
        }

        let cfg = Config {
            include_roots: vec![root.clone()],
            exclude_dirs: vec!["build".into()],
            exclude_patterns: vec!["tmp".into()],
            skip_hidden: true,
            ..Default::default()
        };
        let data = base.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let registry = Registry::open(&data.join("meta.db")).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"))
            .with_local_roots(vec![local.clone()]);

        let stop = AtomicBool::new(false);
        let result = scanner
            .scan_cancellable(std::slice::from_ref(&root), &stop, |_| {})
            .unwrap();

        assert_eq!(result.files_total, Some(2), "only a.txt and b.txt are candidates");
        assert_eq!(result.files_seen, 2, "main walk sees the same set");
        assert!(result.done);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #257 parity: the global scanner's backstop guard answers with the same
    /// ownership rule as the reader and the watcher. The in-place root is
    /// configured under a symlink spelling; a notify-style path arrives in the
    /// resolved spelling. Before the shared primitive this fell through and the
    /// privacy file was indexed into the global library.
    #[cfg(unix)]
    #[test]
    fn admit_backstop_owns_the_resolved_spelling_of_a_local_root() {
        let base = std::env::temp_dir().join(format!(
            "rstxt-scanner-owner-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("real").join("private");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("a.txt"), "私密正文").unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(base.join("real"), &link).unwrap();

        let cfg = Config {
            include_roots: vec![base.clone()],
            ..Default::default()
        };
        let data = base.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let registry = Registry::open(&data.join("meta.db")).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"))
            .with_local_roots(vec![link.join("private")]);

        let resolved = real.join("a.txt");
        assert_eq!(
            scanner.update_if_changed(&resolved).unwrap(),
            UpdateOutcome::Ignored,
            "the resolved spelling belongs to the in-place library, not the global one"
        );
        assert!(
            scanner
                .registry()
                .get(resolved.to_str().unwrap())
                .unwrap()
                .is_none(),
            "nothing may be written to the global registry for an owned path"
        );
        // The configured spelling is owned for the same reason.
        assert_eq!(
            scanner
                .update_if_changed(&link.join("private").join("a.txt"))
                .unwrap(),
            UpdateOutcome::Ignored
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// #278: a full scan batches SQLite writes across the 200-op gate and
    /// leaves no open transaction; a fresh connection sees every committed row.
    #[test]
    fn scan_batches_writes_at_commit_every_boundary() {
        let base =
            std::env::temp_dir().join(format!("rstxt-batch-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("corpus");
        let data = base.join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let n = COMMIT_EVERY as usize + 50;
        for i in 0..n {
            std::fs::write(root.join(format!("f{i:03}.txt")), "hello world\n").unwrap();
        }
        let reg_path = data.join("meta.db");
        {
            let registry = Registry::open(&reg_path).unwrap();
            let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
            let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
            let cfg = Config {
                include_roots: vec![root.clone()],
                ..Default::default()
            };
            let mut scanner =
                Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));
            let progress = scanner.scan(std::slice::from_ref(&root), |_| {}).unwrap();
            assert_eq!(progress.files_indexed, n as u64);
            assert!(!scanner.registry().in_batch(), "no dangling transaction after scan");
            assert!(
                scanner.batch_counts.0 >= 2,
                "COMMIT_EVERY+50 ops must span more than one batch: {:?}",
                scanner.batch_counts
            );
            assert_eq!(
                scanner.batch_counts.0, scanner.batch_counts.1,
                "every begun batch was committed"
            );
        }
        let fresh = Registry::open(&reg_path).unwrap();
        assert_eq!(fresh.count_files().unwrap(), n, "fresh connection sees all rows");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #278: the single-file entry points (watcher update, watcher-style
    /// commit, remove, forced re-extract) stay autocommit and never leave an
    /// open transaction behind.
    #[test]
    fn single_file_entry_points_leave_no_open_transaction() {
        let base =
            std::env::temp_dir().join(format!("rstxt-batch-single-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("corpus");
        let data = base.join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let file = root.join("a.txt");
        std::fs::write(&file, "hello world").unwrap();
        let reg_path = data.join("meta.db");
        let registry = Registry::open(&reg_path).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let cfg = Config {
            include_roots: vec![root.clone()],
            ..Default::default()
        };
        let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));

        assert_eq!(scanner.update_if_changed(&file).unwrap(), UpdateOutcome::Indexed);
        assert!(!scanner.registry().in_batch(), "update_if_changed leaves no tx");
        scanner.commit().unwrap();
        assert!(!scanner.registry().in_batch(), "commit leaves no tx");
        let _ = scanner.reextract_with_password(&file, Some("pw"));
        assert!(!scanner.registry().in_batch(), "forced re-extract leaves no tx");
        assert!(scanner.remove_file(&file).unwrap());
        assert!(!scanner.registry().in_batch(), "remove leaves no tx");

        let fresh = Registry::open(&reg_path).unwrap();
        assert_eq!(fresh.count_files().unwrap(), 0, "all changes are committed");
        let _ = std::fs::remove_dir_all(&base);
    }

    fn plugin_host_for(
        base: &std::path::Path,
        plugins: &[(&str, &str, &str)],
    ) -> (Arc<PluginHost>, std::path::PathBuf) {
        let plugins_root = base.join("plugins");
        for (id, mode, reply) in plugins {
            let dir = mock_plugin_support::install_mock_plugin(&plugins_root, id, mode);
            mock_plugin_support::set_reply(&dir, reply);
        }
        let log = base.join("logs").join("plugins.log");
        let discovered = rstxt_plugins::discover(&plugins_root, &log);
        let mut settings = std::collections::BTreeMap::new();
        for (id, _, _) in plugins {
            settings.insert(
                (*id).to_string(),
                rstxt_plugins::PluginConfig {
                    enabled: true,
                    ..Default::default()
                },
            );
        }
        let host = Arc::new(PluginHost::new(discovered, &settings, log.clone()));
        (host, log)
    }

    /// #319: a plugin whose handshake fails is faulted + logged to
    /// plugins.log. Its claimed paths are skipped: neither `files` nor the
    /// coverage ledger (`unsupported_file` / `unsupported_ext`) gets a row,
    /// and the scan is not blocked.
    #[test]
    fn plugin_handshake_fault_writes_no_files_or_coverage_rows() {
        let base = std::env::temp_dir()
            .join(format!("rstxt-plugin-fault-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let corpus = base.join("corpus");
        let data = base.join("data");
        std::fs::create_dir_all(&corpus).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let (host, plugins_log) = plugin_host_for(&base, &[("ocr", "bad_version", "")]);

        let first = corpus.join("shot.rstxtimg");
        let second = corpus.join("other.rstxtimg");
        std::fs::write(&first, b"fake image").unwrap();
        std::fs::write(&second, b"other image").unwrap();

        let registry = Registry::open(&data.join("meta.db")).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let cfg = Config {
            include_roots: vec![corpus.clone()],
            ..Default::default()
        };
        let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"))
            .with_plugins(host.clone());

        scanner.begin_plugin_batch();
        let outcome = scanner.extract_and_store(&first, 1, 10, None, None).unwrap_or_else(|_| panic!("extract_and_store failed"));
        assert_eq!(outcome, UpdateOutcome::Ignored, "faulted plugin path skipped");
        let outcome = scanner.extract_and_store(&second, 1, 11, None, None).unwrap_or_else(|_| panic!("extract_and_store failed"));
        assert_eq!(
            outcome,
            UpdateOutcome::Ignored,
            "already-faulted plugin keeps skipping without coverage"
        );
        scanner.end_plugin_batch();

        assert_eq!(scanner.registry().count_files().unwrap(), 0, "no files row");
        assert_eq!(
            scanner.registry().count_unsupported_files().unwrap(),
            0,
            "no coverage row"
        );
        assert!(scanner.registry().list_unsupported_exts().unwrap().is_empty());
        assert!(scanner.registry().list_failed().unwrap().is_empty());

        let log = std::fs::read_to_string(&plugins_log).unwrap();
        assert!(log.contains("plugin ocr faulted"), "{log}");
        assert!(log.contains("protocol mismatch"), "{log}");
        let plugin_dir = base.join("plugins").join("ocr");
        assert!(
            mock_plugin_support::read_lines(&plugin_dir, "requests.log").is_empty(),
            "handshake failure never reaches a request"
        );
        assert_eq!(
            mock_plugin_support::read_lines(&plugin_dir, "starts.log").len(),
            1,
            "faulted plugin is disabled for the service lifetime"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #319 seam/lifecycle only: the scanner batch boundary brackets the lazy
    /// plugin process (one spawn reused across a batch, one-shot outside).
    #[test]
    fn plugin_batch_lifecycle_is_driven_by_scanner_and_stops_at_batch_end() {
        let base = std::env::temp_dir().join(format!("rstxt-plugin-lifecycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (corpus, data) = (base.join("corpus"), base.join("data"));
        std::fs::create_dir_all(&corpus).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let (host, _log) = plugin_host_for(&base, &[("ocr", "ok", "derived text")]);
        let one = corpus.join("one.rstxtimg");
        let two = corpus.join("two.rstxtimg");
        std::fs::write(&one, b"one").unwrap();
        std::fs::write(&two, b"two").unwrap();
        let plugin_dir = base.join("plugins").join("ocr");
        let registry = Registry::open(&data.join("meta.db")).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let cfg = Config { include_roots: vec![corpus.clone()], ..Default::default() };
        let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"))
            .with_plugins(host);
        assert!(mock_plugin_support::read_lines(&plugin_dir, "starts.log").is_empty());
        scanner.begin_plugin_batch();
        for file in [&one, &two] {
            let outcome = scanner
                .extract_and_store(file, 1, 3, None, None)
                .unwrap_or_else(|_| panic!("extract_and_store failed"));
            assert_eq!(outcome, UpdateOutcome::Indexed);
        }
        assert_eq!(mock_plugin_support::read_lines(&plugin_dir, "starts.log").len(), 1);
        assert_eq!(mock_plugin_support::read_lines(&plugin_dir, "requests.log").len(), 2);
        scanner.end_plugin_batch();
        let outcome = scanner
            .extract_and_store(&one, 2, 3, None, None)
            .unwrap_or_else(|_| panic!("extract_and_store failed"));
        assert_eq!(outcome, UpdateOutcome::Indexed);
        assert_eq!(mock_plugin_support::read_lines(&plugin_dir, "starts.log").len(), 2);
        drop(scanner);
        let _ = std::fs::remove_dir_all(&base);
    }

    fn scanner_for_host(
        base: &std::path::Path,
        host: Arc<PluginHost>,
    ) -> (Scanner, tantivy::IndexReader, PathBuf) {
        let corpus = base.join("corpus");
        let data = base.join("data");
        std::fs::create_dir_all(&corpus).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let registry = Registry::open(&data.join("meta.db")).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let reader = index.reader().unwrap();
        let indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
        let cfg = Config { include_roots: vec![corpus.clone()], ..Default::default() };
        let scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"))
            .with_plugins(host);
        (scanner, reader, corpus)
    }

    fn scanner_with_plugin(
        base: &std::path::Path,
        plugins: &[(&str, &str, &str)],
    ) -> (Scanner, tantivy::IndexReader, PathBuf) {
        let (host, _log) = plugin_host_for(base, plugins);
        scanner_for_host(base, host)
    }

    fn fresh_registry(base: &std::path::Path) -> Registry {
        Registry::open(&base.join("data").join("meta.db")).unwrap()
    }

    /// #320: an image with no built-in extractor, claimed by a plugin, gets
    /// derived text as the leading labeled shard. Snippet and preview read
    /// that shard through the unchanged core APIs.
    #[test]
    fn derived_text_is_leading_labeled_shard_and_is_searchable() {
        let base = std::env::temp_dir()
            .join(format!("rstxt-derived-image-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (mut scanner, reader, corpus) =
            scanner_with_plugin(&base, &[("ocr", "ok", "派生正文关键词")]);
        let file = corpus.join("shot.rstxtimg");
        std::fs::write(&file, b"not readable as text").unwrap();
        let path = file.to_string_lossy().into_owned();

        assert_eq!(
            scanner.extract_and_store(&file, 1, 20, None, None)
                .unwrap_or_else(|_| panic!("extract_and_store failed")),
            UpdateOutcome::Indexed
        );
        scanner.commit().unwrap();
        reader.reload().unwrap();

        let shards = rstxt_core::indexer::get_stored_shards(&reader, &path, 16).unwrap();
        assert_eq!(shards.len(), 2, "{shards:?}");
        assert_eq!(shards[0].ordinal, 0);
        assert_eq!(shards[0].label, "ocr", "source label is the plugin id");
        assert_eq!(shards[0].text, "派生正文关键词");
        assert_eq!(shards[1].ordinal, 1);
        assert_eq!(shards[1].label, "");
        assert_eq!(shards[1].text, "", "image has no built-in body");
        assert_eq!(
            rstxt_core::indexer::get_stored_content(&reader, &path).as_deref(),
            Some("派生正文关键词")
        );

        let snip = rstxt_core::search::snippet_for_path(
            &reader,
            &path,
            "派生正文",
            &rstxt_core::search::SearchOptions::default(),
        )
        .unwrap()
        .expect("derived shard matches");
        assert!(snip.text.contains("派生正文"), "{:?}", snip.text);
        assert!(!snip.highlights.is_empty());

        let reg = fresh_registry(&base);
        let rec = reg.get(&path).unwrap().unwrap();
        assert_eq!(rec.status, FileStatus::Indexed);
        assert!(!rec.no_text_layer);
        assert_eq!(reg.count_unsupported_files().unwrap(), 0, "no coverage row");
        assert!(reg.list_failed().unwrap().is_empty(), "no failure row");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #320/#324: a scanned PDF with no_text_layer=1 is filtered on the
    /// already-extracted signal, never re-parsed; its derived text drives
    /// preview + snippet from the leading shard.
    #[test]
    fn scanned_pdf_derived_text_drives_preview_and_snippet() {
        let base = std::env::temp_dir()
            .join(format!("rstxt-derived-pdf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (mut scanner, reader, corpus) =
            scanner_with_plugin(&base, &[("ocr", "ok", "扫描件派生正文")]);
        let file = corpus.join("scan.pdf");
        std::fs::write(&file, b"%PDF-1.4 fake").unwrap();
        let path = file.to_string_lossy().into_owned();

        let outcome = scanner
            .store_extracted(
                &file,
                1,
                13,
                None,
                Ok(rstxt_parsers::Extracted {
                    text: String::new(),
                    truncated: false,
                    no_text_layer: true,
                }),
            )
            .unwrap_or_else(|_| panic!("store_extracted failed"));
        assert_eq!(outcome, UpdateOutcome::Indexed);
        scanner.commit().unwrap();
        reader.reload().unwrap();

        let shards = rstxt_core::indexer::get_stored_shards(&reader, &path, 16).unwrap();
        assert_eq!(shards.len(), 2, "{shards:?}");
        assert_eq!(shards[0].ordinal, 0);
        assert_eq!(shards[0].label, "ocr");
        assert_eq!(shards[0].text, "扫描件派生正文");
        assert_eq!(shards[1].ordinal, 1);
        assert_eq!(shards[1].label, "");
        assert_eq!(shards[1].text, "");

        let preview = rstxt_core::preview::preview_of(&reader, &path, None);
        assert_eq!(preview.source, rstxt_core::preview::PreviewSource::Extract);
        assert_eq!(preview.text.as_deref(), Some("扫描件派生正文"));
        let snip = rstxt_core::search::snippet_for_path(
            &reader,
            &path,
            "扫描件",
            &rstxt_core::search::SearchOptions::default(),
        )
        .unwrap()
        .expect("derived shard matches");
        assert!(snip.text.contains("扫描件"), "{:?}", snip.text);

        let reg = fresh_registry(&base);
        let rec = reg.get(&path).unwrap().unwrap();
        assert_eq!(rec.status, FileStatus::Indexed);
        assert!(rec.no_text_layer, "scan signal carried into the files row");
        assert_eq!(reg.count_unsupported_files().unwrap(), 0, "never a coverage row");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #320: with several plugins claiming one path, shards stack in discovery
    /// order (id-sorted) and each keeps its own id label.
    #[test]
    fn multiple_plugins_keep_stable_shard_order_and_labels() {
        let base = std::env::temp_dir()
            .join(format!("rstxt-derived-multi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (mut scanner, reader, corpus) = scanner_with_plugin(
            &base,
            &[("alpha", "ok", "甲派生"), ("beta", "ok", "乙派生")],
        );
        let file = corpus.join("many.rstxtimg");
        std::fs::write(&file, b"image bytes").unwrap();
        let path = file.to_string_lossy().into_owned();

        assert_eq!(
            scanner.extract_and_store(&file, 1, 11, None, None)
                .unwrap_or_else(|_| panic!("extract_and_store failed")),
            UpdateOutcome::Indexed
        );
        scanner.commit().unwrap();
        reader.reload().unwrap();

        let shards = rstxt_core::indexer::get_stored_shards(&reader, &path, 16).unwrap();
        assert_eq!(shards.len(), 3, "{shards:?}");
        let got: Vec<(i64, &str, &str)> = shards
            .iter()
            .map(|s| (s.ordinal, s.label.as_str(), s.text.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![(0, "alpha", "甲派生"), (1, "beta", "乙派生"), (2, "", "")]
        );
        for id in ["alpha", "beta"] {
            let dir = base.join("plugins").join(id);
            assert_eq!(
                mock_plugin_support::read_lines(&dir, "requests.log").len(),
                1,
                "{id} derived exactly once"
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #320/#316: an unknown engine code falls back to Parse, the detail
    /// carries the plugin id, and the failed row never shares the coverage
    /// ledger with the unsupported row that existed for the same path.
    #[test]
    fn plugin_unknown_code_falls_back_to_parse_without_coverage_overlap() {
        let base = std::env::temp_dir().join(format!("rstxt-derived-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let corpus = base.join("corpus");
        let data = base.join("data");
        std::fs::create_dir_all(&corpus).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let file = corpus.join("shot.rstxtimg");
        std::fs::write(&file, b"image bytes").unwrap();
        let path = file.to_string_lossy().into_owned();

        // Before a plugin claims the path it is an unsupported file.
        {
            let registry = Registry::open(&data.join("meta.db")).unwrap();
            let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
            let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
            let cfg = Config { include_roots: vec![corpus.clone()], ..Default::default() };
            let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));
            assert_eq!(
                scanner.extract_and_store(&file, 1, 11, None, None)
                .unwrap_or_else(|_| panic!("extract_and_store failed")),
                UpdateOutcome::Unsupported
            );
            scanner.commit().unwrap();
        }
        let reg = fresh_registry(&base);
        assert_eq!(reg.count_unsupported_files().unwrap(), 1);
        assert_eq!(reg.count_failed().unwrap(), 0);

        // A plugin now claims the path and reports an unknown error code.
        let (mut scanner, reader, plugin_corpus) =
            scanner_with_plugin(&base, &[("ocr", "error_unknown", "")]);
        let file = plugin_corpus.join("shot.rstxtimg");
        assert_eq!(
            scanner.extract_and_store(&file, 1, 11, None, None)
                .unwrap_or_else(|_| panic!("extract_and_store failed")),
            UpdateOutcome::Failed
        );
        scanner.commit().unwrap();
        reader.reload().unwrap();

        let reg = fresh_registry(&base);
        let rec = reg.get(&path).unwrap().unwrap();
        assert_eq!(rec.status, FileStatus::Failed(FailReason::Parse), "unknown code -> Parse");
        assert_eq!(rec.fail_detail.as_deref(), Some("[ocr] WHAT: unknown code"));
        assert_eq!(reg.count_failed().unwrap(), 1);
        assert_eq!(reg.count_unsupported_files().unwrap(), 0, "two ledgers stay disjoint");
        assert!(reg.list_unsupported_exts().unwrap().is_empty());
        assert!(reg.list_unsupported_files().unwrap().is_empty());
        assert!(
            rstxt_core::indexer::get_stored_shards(&reader, &path, 16).is_none(),
            "a failed file is never indexed"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #320/#324 invariant: a claimed text/Office/PDF path that still has a
    /// built-in body never reaches derive, and its single-shard shape, preview
    /// and snippet are byte-for-byte the built-in ones.
    #[test]
    fn built_in_bodies_are_never_derived_and_keep_single_shard_shape() {
        let base = std::env::temp_dir()
            .join(format!("rstxt-no-derive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let plugins_root = base.join("plugins");
        let dir = mock_plugin_support::install_mock_plugin(&plugins_root, "ocr", "ok");
        mock_plugin_support::set_reply(&dir, "SHOULD_NOT_APPEAR");
        let manifest = std::fs::read_to_string(dir.join("manifest.toml")).unwrap();
        std::fs::write(
            dir.join("manifest.toml"),
            manifest.replace(
                r#"extensions = ["rstxtimg", "pdf"]"#,
                r#"extensions = ["txt", "pdf", "docx"]"#,
            ),
        )
        .unwrap();
        let log = base.join("logs").join("plugins.log");
        let discovered = rstxt_plugins::discover(&plugins_root, &log);
        let settings = std::collections::BTreeMap::from([(
            "ocr".to_string(),
            rstxt_plugins::PluginConfig { enabled: true, ..Default::default() },
        )]);
        let host = Arc::new(PluginHost::new(discovered, &settings, log));
        let (mut scanner, reader, corpus) = scanner_for_host(&base, host);

        let txt = corpus.join("a.txt");
        let pdf = corpus.join("b.pdf");
        let docx = corpus.join("c.docx");
        std::fs::write(&txt, "北京天安门 普通文本").unwrap();
        std::fs::write(&pdf, b"%PDF-1.4 fake").unwrap();
        std::fs::write(&docx, b"PK fake").unwrap();
        let txt_path = txt.to_string_lossy().into_owned();
        let pdf_path = pdf.to_string_lossy().into_owned();
        let docx_path = docx.to_string_lossy().into_owned();

        assert_eq!(
            scanner.extract_and_store(&txt, 1, 30, None, None)
                .unwrap_or_else(|_| panic!("extract_and_store failed")),
            UpdateOutcome::Indexed
        );
        for (file, body) in [(&pdf, "PDF 文本层正文"), (&docx, "Office 正文")] {
            assert_eq!(
                scanner
                    .store_extracted(
                        file,
                        1,
                        9,
                        None,
                        Ok(rstxt_parsers::Extracted {
                            text: body.to_string(),
                            truncated: false,
                            no_text_layer: false,
                        }),
                    )
                    .unwrap_or_else(|_| panic!("store_extracted failed")),
                UpdateOutcome::Indexed
            );
        }
        scanner.commit().unwrap();
        reader.reload().unwrap();

        assert!(
            mock_plugin_support::read_lines(&dir, "requests.log").is_empty(),
            "built-in bodies never call derive"
        );
        assert!(mock_plugin_support::read_lines(&dir, "starts.log").is_empty());

        for (path, body, query) in [
            (txt_path.as_str(), "北京天安门 普通文本", "北京"),
            (pdf_path.as_str(), "PDF 文本层正文", "正文"),
            (docx_path.as_str(), "Office 正文", "正文"),
        ] {
            let shards = rstxt_core::indexer::get_stored_shards(&reader, path, 16).unwrap();
            assert_eq!(shards.len(), 1, "{path}: {shards:?}");
            assert_eq!(shards[0].ordinal, 0);
            assert_eq!(shards[0].label, "");
            assert_eq!(shards[0].text, body);
            let snip = rstxt_core::search::snippet_for_path(
                &reader,
                path,
                query,
                &rstxt_core::search::SearchOptions::default(),
            )
            .unwrap()
            .unwrap();
            assert!(snip.text.contains(body), "{path}: {:?}", snip.text);
        }

        let txt_preview = rstxt_core::preview::preview_of(&reader, &txt_path, None);
        assert_eq!(txt_preview.source, rstxt_core::preview::PreviewSource::Disk);
        assert_eq!(txt_preview.text.as_deref(), Some("北京天安门 普通文本"));
        let pdf_preview = rstxt_core::preview::preview_of(&reader, &pdf_path, None);
        assert_eq!(pdf_preview.text.as_deref(), Some("PDF 文本层正文"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #320 invariant: with no plugin host attached at all, the built-in path
    /// keeps the exact single-shard shape, preview and snippet.
    #[test]
    fn no_plugin_text_file_keeps_legacy_single_shard_shape() {
        let base = std::env::temp_dir()
            .join(format!("rstxt-no-plugin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let corpus = base.join("corpus");
        let data = base.join("data");
        std::fs::create_dir_all(&corpus).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let file = corpus.join("a.txt");
        std::fs::write(&file, "北京天安门 普通文本").unwrap();
        let path = file.to_string_lossy().into_owned();
        let registry = Registry::open(&data.join("meta.db")).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let reader = index.reader().unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let cfg = Config { include_roots: vec![corpus], ..Default::default() };
        let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));
        assert_eq!(
            scanner.extract_and_store(&file, 1, 30, None, None)
                .unwrap_or_else(|_| panic!("extract_and_store failed")),
            UpdateOutcome::Indexed
        );
        scanner.commit().unwrap();
        reader.reload().unwrap();

        let shards = rstxt_core::indexer::get_stored_shards(&reader, &path, 16).unwrap();
        assert_eq!(shards.len(), 1, "{shards:?}");
        assert_eq!(shards[0].ordinal, 0);
        assert_eq!(shards[0].label, "");
        assert_eq!(shards[0].text, "北京天安门 普通文本");
        assert_eq!(
            rstxt_core::indexer::get_stored_content(&reader, &path).as_deref(),
            Some("北京天安门 普通文本")
        );
        let preview = rstxt_core::preview::preview_of(&reader, &path, None);
        assert_eq!(preview.source, rstxt_core::preview::PreviewSource::Disk);
        assert_eq!(preview.text.as_deref(), Some("北京天安门 普通文本"));
        let snip = rstxt_core::search::snippet_for_path(
            &reader,
            &path,
            "北京",
            &rstxt_core::search::SearchOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert!(snip.text.contains("北京天安门 普通文本"), "{:?}", snip.text);
        let _ = std::fs::remove_dir_all(&base);
    }

}
