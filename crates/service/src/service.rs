//! Service handle: owns the scanner, watcher and scheduler threads.
//! UI-agnostic — progress flows through a callback + status snapshots;
//! Tauri IPC wiring arrives in Step 5.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread::JoinHandle;
use std::time::Duration;
use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{self, FileRecord, FileStatus, Registry, UnsupportedExt, UnsupportedFile};
use rstxt_core::unindexed::UnindexedSource;
use rstxt_core::rootset;
use rstxt_core::unindexed::{self, UnindexedFile, UnindexedGroup, UNINDEXED_GROUPS};
use tantivy::Index;

use crate::config::{self, Config};
use crate::scheduler::Scheduler;
use crate::scanner::{
    ReextractError, ReparseCounts, ScanError, ScanProgress, Scanner, UpdateOutcome,
};
use crate::watcher::{WatchTarget, Watcher};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceStatus {
    /// No roots configured: nothing running.
    Idle,
    /// A scan is in flight (initial, scheduled, or on-demand).
    Scanning(ScanProgress),
    /// No scan running; file watching is active.
    Watching,
    /// No scan running and the file watcher is switched off (票 #99): only the
    /// periodic scan and the manual trigger update the index.
    WatchingOff,
}

#[derive(Debug)]
pub enum ServiceError {
    Io(std::io::Error),
    Index(tantivy::TantivyError),
    Registry(registry::Error),
    Config(config::ConfigError),
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServiceError::Io(e) => write!(f, "io: {e}"),
            ServiceError::Index(e) => write!(f, "index: {e}"),
            ServiceError::Registry(e) => write!(f, "registry: {e}"),
            ServiceError::Config(e) => write!(f, "config: {e}"),
        }
    }
}

impl std::error::Error for ServiceError {}

/// #130: why a single-file unlock attempt did not complete.
#[derive(Debug)]
pub enum UnlockError {
    /// A scan owns the scanner; unlocking while it runs could interleave with
    /// the walk. The UI asks the user to retry after the scan.
    Busy,
    /// The password did not verify — nothing recorded, state untouched.
    WrongPassword,
    /// Internal failure (registry/index).
    Service(ServiceError),
}

impl std::fmt::Display for UnlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UnlockError::Busy => write!(f, "a scan is running"),
            UnlockError::WrongPassword => write!(f, "wrong password"),
            UnlockError::Service(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for UnlockError {}

impl From<ReextractError> for UnlockError {
    fn from(e: ReextractError) -> Self {
        match e {
            ReextractError::WrongPassword => UnlockError::WrongPassword,
            ReextractError::Scan(ScanError::Registry(re)) => {
                UnlockError::Service(ServiceError::Registry(re))
            }
            ReextractError::Scan(ScanError::Index(te)) => {
                UnlockError::Service(ServiceError::Index(te))
            }
        }
    }
}

/// #173: why re-parsing an entire 未索引文件 group did not complete. `Busy`
/// is the explicit non-blocking answer: a scan owns the scanner mutex, so the
/// batch never waits on it and never silently reads back an empty file list.
#[derive(Debug)]
pub enum ReparseError {
    /// A scan owns the scanner; retry after it finishes.
    Busy,
    /// Internal failure (registry/index).
    Service(ServiceError),
}

impl std::fmt::Display for ReparseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReparseError::Busy => write!(f, "a scan is running"),
            ReparseError::Service(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ReparseError {}

impl From<ScanError> for ReparseError {
    fn from(e: ScanError) -> Self {
        match e {
            ScanError::Registry(re) => ReparseError::Service(ServiceError::Registry(re)),
            ScanError::Index(te) => ReparseError::Service(ServiceError::Index(te)),
        }
    }
}

impl From<std::io::Error> for ServiceError {
    fn from(e: std::io::Error) -> Self {
        ServiceError::Io(e)
    }
}
impl From<tantivy::TantivyError> for ServiceError {
    fn from(e: tantivy::TantivyError) -> Self {
        ServiceError::Index(e)
    }
}
impl From<registry::Error> for ServiceError {
    fn from(e: registry::Error) -> Self {
        ServiceError::Registry(e)
    }
}
impl From<config::ConfigError> for ServiceError {
    fn from(e: config::ConfigError) -> Self {
        ServiceError::Config(e)
    }
}

type ProgressFn = Arc<dyn Fn(&ScanProgress) + Send + Sync>;

/// #201 阶段 1：一个标记 root 的就地索引整套句柄（`<root>/.rstxt-index/`）。
/// 正文（`content` / `content_fuzzy`）与失败账本（`meta.db`）都随目录走。
/// 阶段 4 起该库由自己的 [`Scanner`] 独占写入（registry / indexer 都在
/// scanner 里），查询 / 报告 / agent 复用阶段 2/3 已落地的 fan-out。
pub struct LocalIndex {
    /// 标记要就地索引的扫描 root。
    pub root: PathBuf,
    /// `<root>/.rstxt-index`，由 root 推导，不另存指针文件。
    pub data_dir: PathBuf,
    /// Reader-capable handle into the same index the scanner writes; IPC
    /// stage 2 opens its read-only `IndexReader` from this.
    pub index: Index,
    /// `rusqlite::Connection` / tantivy's writer are `Send` but not `Sync`, so
    /// they must be behind a mutex for `Service` to stay `Sync` (Tauri state
    /// and the existing `Arc<Service>` tests require it). `Arc` lets the
    /// watcher and the scan thread share it with the owning `Service`.
    pub scanner: Arc<Mutex<Scanner>>,
    /// Second connection to the same in-place `meta.db`, used only by the
    /// failure / coverage report methods. Keeps those reads short-lived and
    /// non-blocking (票 #55): the library's own `Scanner` holds its connection
    /// for a whole scan, but reports never wait on that mutex.
    pub report_registry: Mutex<Registry>,
}

/// Upper bound on how long [`Service::shutdown`] waits for a running scan to
/// notice the cancel flag. The per-file cancel point makes a normal stop take
/// well under a second; the bound only caps a pathological file (extraction
/// is itself capped by the 2M chars / 64MiB / 5s guards), and past it the
/// scan thread is detached rather than joined.
const SCAN_CANCEL_GRACE: Duration = Duration::from_secs(30);

/// Last failure rows/count handed to the UI (票 #55). A running scan owns the
/// scanner mutex for its whole duration, so `failed_count` / `failed_files`
/// cannot block on it — while it is taken they answer from here.
///
/// 票 #98 extends the same contract to the coverage report: the aggregate is
/// cached next to the failure rows, so the panel's headline number keeps
/// answering during a scan instead of freezing the UI thread.
#[derive(Default)]
struct FailedSnapshot {
    count: usize,
    rows: Vec<FileRecord>,
    unsupported_files: usize,
    unsupported_exts: usize,
    unsupported_rollup: Vec<UnsupportedExt>,
    unsupported_rows: Vec<UnsupportedFile>,
}

pub struct Service {
    scanner: Arc<Mutex<Scanner>>,
    roots: Vec<PathBuf>,
    scanning: Arc<AtomicBool>,
    last_progress: Arc<Mutex<Option<ScanProgress>>>,
    on_progress: ProgressFn,
    scan_thread: Mutex<Option<JoinHandle<()>>>,
    watcher: Option<Watcher>,
    /// Kept so a runtime re-enable ([`Service::set_watching`]) starts the
    /// watcher on the same log path the initial start would have used (票 #99).
    watch_log: PathBuf,
    scheduler: Option<Scheduler>,
    stop: Arc<AtomicBool>,
    /// Cached failure snapshot; see [`FailedSnapshot`].
    failed_cache: Mutex<FailedSnapshot>,
    /// #201 阶段 1：建好的就地索引库，空 vec 表示 config 没有标记任何 root。
    local_indexes: Vec<LocalIndex>,
    /// #201 stage 4: every configured in-place root, including ones skipped at
    /// build time (read-only / missing). The global scanner refuses all of
    /// them so "skipped" never degrades to "fell back to the global library",
    /// and the watcher drops their events instead of redirecting them.
    local_roots: Vec<PathBuf>,
    /// #201 stage 4: `roots − local_roots`. Only these are handed to the global
    /// scanner's full scans (scheduler + manual/startup); local roots are
    /// scanned by their own libraries instead. Invariant 1.
    global_roots: Vec<PathBuf>,
}

impl Service {
    /// Production paths: `data_dir()/config.toml`, `meta.db`, `index/`
    /// (RSTXT_HOME override applies), roots taken from the config file.
    pub fn start(
        on_progress: impl Fn(&ScanProgress) + Send + Sync + 'static,
    ) -> Result<Service, ServiceError> {
        let data_dir = rstxt_core::paths::data_dir();
        let cfg = config::load(&data_dir.join("config.toml"))?;
        let roots = cfg.include_roots.clone();
        Service::start_in(cfg, roots, &data_dir, on_progress)
    }

    /// Explicit data directory (tests / custom installs): uses the given
    /// config + roots as-is.
    ///
    /// #319/#324 assembly point: every call injects the replaceable format
    /// table (built-ins + enabled plugin path claims) before building any
    /// scanner. `ipc::start_service` calls this on each `ServiceRestart`, so
    /// settings saves and direct `start_in` callers/tests all reinstall it.
    pub fn start_in(
        cfg: Config,
        roots: Vec<PathBuf>,
        data_dir: &Path,
        on_progress: impl Fn(&ScanProgress) + Send + Sync + 'static,
    ) -> Result<Service, ServiceError> {
        // #201: reject a local root that is not also a scan root before any
        // directory is created — an inconsistent config must fail explicitly.
        cfg.validate().map_err(ServiceError::Config)?;

        // #201 stage 4: every configured in-place root is off-limits to the
        // global library, whether or not its own library built successfully.
        let local_roots = cfg.local_index_roots.clone();
        // Invariant 1/6: the global scanner scans only `include_roots −
        // local_index_roots`, and its config/spelling table must NOT own any
        // local root — otherwise a resolved-spelling watcher event could be
        // misrouted into the global library. Case-folding via `rootset::same`
        // (Windows) as required by AGENTS.md:60.
        let global_roots: Vec<PathBuf> = roots
            .iter()
            .filter(|r| !local_roots.iter().any(|l| rootset::same(l, r)))
            .cloned()
            .collect();
        let mut global_cfg = cfg.clone();
        global_cfg.include_roots = global_roots.clone();

        std::fs::create_dir_all(data_dir)?;

        // #319/#324: inject the format table from built-ins plus the path
        // claims of enabled first-party plugins. A replaceable table (not a
        // one-shot OnceLock) is required because config_set rebuilds the
        // service in-process when the enabled set changes.
        let plugins_log = data_dir.join("logs").join("plugins.log");
        let discovered = rstxt_plugins::discover(&data_dir.join("plugins"), &plugins_log);
        let plugin_host = Arc::new(rstxt_plugins::PluginHost::new(
            discovered,
            &cfg.plugins,
            plugins_log,
        ));
        let mut format_table = rstxt_parsers::default_registry();
        // #324 A1.1: claims are path predicates, NOT Extractors. They only
        // make is_extractable answer true; no plugin enters the built-in
        // find()/extract() path, so one-file-one-Extracted stays intact. One
        // source (the host) decides which plugins are enabled.
        for claim in plugin_host.path_claims() {
            format_table.register_claim(Arc::new(claim));
        }
        rstxt_parsers::install_registry(format_table);

        // Same derived-pair pre-flight as `setup_state`: start_in is also
        // entered directly (service restart after settings save, tests), and
        // the registry open below must see a wiped baseline on mismatch.
        // #259: one repair pass for the main library plus every in-place
        // library that can exist. A root that is gone is skipped here (and by
        // the local-root loop below anyway); the pass never falls back to the
        // global data dir for it.
        let mut derived_dirs = Vec::with_capacity(1 + cfg.local_index_roots.len());
        derived_dirs.push(data_dir.to_path_buf());
        derived_dirs.extend(
            cfg.local_index_roots
                .iter()
                .filter(|root| root.is_dir())
                .map(|root| config::local_index_dir(root)),
        );
        rstxt_core::schema::DerivedPair::repair_all(&derived_dirs)?;

        let index = open_or_create_index(&data_dir.join("index"))?;
        let registry = Registry::open(&data_dir.join("meta.db"))?;
        // #285/#286 experiment: 4 threads + 64MB (was 2 threads in #286).
        let indexer = Indexer::new(index, 4, 64_000_000)?; // #286+exp: 4 threads is the measured sweet spot
        // Declined files are written here so a scan never loses a file without a
        // trace (the meta.db status column follows with #26 E1).
        let global_failures_log = data_dir.join("logs").join("scan-failures.log");
        let scanner = Arc::new(Mutex::new(
            Scanner::new(
                registry,
                indexer,
                global_cfg,
                global_failures_log.clone(),
            )
            // stage 4: never index a configured in-place root into the global
            // library; stale rows from older builds are swept on the first scan.
            .with_local_roots(local_roots.clone())
            .with_plugins(plugin_host.clone()),
        ));
        let scanning = Arc::new(AtomicBool::new(false));
        let last_progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let on_progress: ProgressFn = Arc::new(on_progress);

        // #201 阶段 1：主库照旧（上面那套 index/ + meta.db 逐字节不变）；
        // 每个标记 root 在自己的 `<root>/.rstxt-index/` 下另建一套。任何建库
        // 失败（只读、无权限、路径被普通文件占用、root 已不存在）只跳过该
        // root 并告警，绝不回退全局库——那会把隐私语料写进 `~/.rstxt/index`。
        // 阶段 4：就地库由自己的 scanner 扫入正文（见 build_local_index）。
        let mut local_indexes = Vec::new();
        for root in &cfg.local_index_roots {
            if !root.is_dir() {
                eprintln!(
                    "rstxt: local index root {} does not exist (skipped)",
                    root.display()
                );
                continue;
            }
            match build_local_index(root, &cfg, &global_failures_log, plugin_host.clone()) {
                Ok(set) => local_indexes.push(set),
                Err(e) => eprintln!(
                    "rstxt: cannot create local index at {}: {e} (skipped)",
                    config::local_index_dir(root).display()
                ),
            }
        }
        // Scan targets = only the libraries that actually built; every
        // configured root (incl. skipped ones) is already refused by the
        // global scanner's `local_roots` backstop above.
        let local_scan_targets: Vec<(PathBuf, Arc<Mutex<Scanner>>)> = local_indexes
            .iter()
            .map(|l| (l.root.clone(), Arc::clone(&l.scanner)))
            .collect();

        // 票 #99: `watch_enabled = false` starts the service without a watcher;
        // the scheduler and the initial scan are untouched, so the index still
        // gets built — changes just wait for a scan instead of an event.
        let watch_log = data_dir.join("logs").join("watcher.log");
        let watcher = if cfg.watch_enabled {
            // Unwatchable roots are skipped + logged inside `Watcher::start`; a
            // missing or unreadable root must not keep the service (and therefore
            // the whole app) from starting. Stage 4: route each in-place root's
            // events to its own library; skipped roots have no scanner and their
            // events are dropped, never redirected to the global library.
            Some(
                Watcher::start_routed(
                    &roots,
                    Arc::clone(&scanner),
                    watch_targets_for(&local_roots, &local_indexes),
                    &watch_log,
                )
                .map_err(|e| ServiceError::Io(std::io::Error::other(e)))?,
            )
        } else {
            None
        };

        let scheduler = Scheduler::start(cfg.scan_interval.duration(), {
            let sched_scanner = scanner.clone();
            let sched_scanning = scanning.clone();
            let sched_progress = last_progress.clone();
            let sched_roots = global_roots.clone();
            let sched_cb = on_progress.clone();
            let sched_stop = stop.clone();
            let sched_locals = local_scan_targets.clone();
            move || {
                if sched_stop.load(Ordering::SeqCst) {
                    return;
                }
                if sched_scanning.swap(true, Ordering::SeqCst) {
                    return; // coalesce with a running scan
                }
                run_scan(
                    &sched_scanner,
                    &sched_roots,
                    &sched_locals,
                    &sched_scanning,
                    &sched_progress,
                    &sched_cb,
                    &sched_stop,
                );
            }
        });

        let service = Service {
            scanner,
            roots,
            scanning,
            last_progress,
            on_progress,
            scan_thread: Mutex::new(None),
            watcher,
            watch_log,
            scheduler: Some(scheduler),
            stop,
            failed_cache: Mutex::new(FailedSnapshot::default()),
            local_indexes,
            local_roots,
            global_roots,
        };

        // initial full scan: flag flips synchronously, so status() never
        // reports Watching before the first scan has been scheduled
        service.spawn_scan();
        Ok(service)
    }

    /// Trigger a full scan on a background thread; coalesces (returns false)
    /// when one is already running.
    pub fn scan_now(&self) -> bool {
        self.spawn_scan()
    }

    /// #201 阶段 1：启动时建好的就地索引库（`local_index_roots` 的顺序）。
    /// 阶段 1 不路由查询；暴露出来是为了让单测与阶段 2 能核验落盘布局与句柄。
    pub fn local_indexes(&self) -> &[LocalIndex] {
        &self.local_indexes
    }

    pub fn status(&self) -> ServiceStatus {
        if self.scanning.load(Ordering::SeqCst) {
            let p = self
                .last_progress
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
                .unwrap_or_default();
            ServiceStatus::Scanning(p)
        } else if !self.roots.is_empty() {
            if self.watcher.is_some() {
                ServiceStatus::Watching
            } else {
                ServiceStatus::WatchingOff
            }
        } else {
            ServiceStatus::Idle
        }
    }

    /// 票 #99: flip file-event watching at runtime without rebuilding the
    /// service — scheduler and index stay untouched, which is what makes the
    /// settings switch take effect immediately. Reuses the same
    /// [`Watcher::start`] / [`Watcher::stop`] paths as service start and
    /// shutdown; stopping drops the debounce queue together with the watcher
    /// thread, so no queued event lands after the switch went off (changes
    /// from the off window are later picked up by the periodic scan, the
    /// manual trigger, or the next startup scan).
    pub fn set_watching(&mut self, enabled: bool) -> Result<(), ServiceError> {
        match (enabled, self.watcher.is_some()) {
            (true, false) => {
                self.watcher = Some(
                    Watcher::start_routed(
                        &self.roots,
                        Arc::clone(&self.scanner),
                        watch_targets_for(&self.local_roots, &self.local_indexes),
                        &self.watch_log,
                    )
                    .map_err(|e| ServiceError::Io(std::io::Error::other(e)))?,
                );
            }
            (false, true) => {
                if let Some(w) = self.watcher.take() {
                    w.stop();
                }
            }
            _ => {} // already in the requested state
        }
        Ok(())
    }

    // ---- #201 stage 2: failure/coverage reports read main + N in-place registries ----
    //
    // The main registry sits behind the scanner mutex (held for a whole scan,
    // 票 #55); the in-place registries are short-lived locks. Every report
    // below merges both with **path as the identity**, first row wins (main is
    // collected first), so a file mirrored into an in-place library is never
    // counted twice. The two ledgers stay disjoint exactly as #98 left them.

    /// Keep the first row per path. `rows` arrives main-first, so the global
    /// library wins a path held in both places. Stable: input order survives.
    fn dedup_by_path<T>(rows: Vec<T>, path: impl Fn(&T) -> &str) -> Vec<T> {
        let mut seen = HashSet::new();
        rows.into_iter()
            .filter(|row| seen.insert(path(row).to_string()))
            .collect()
    }

    /// All failed rows: main (live, or its last snapshot while a scan owns the
    /// scanner) + every in-place registry, path-ordered and de-duplicated.
    fn failed_rows_all(&self) -> Result<Vec<FileRecord>, ServiceError> {
        let mut rows = if let Some(scanner) = self.scanner_try() {
            let live = scanner.registry().list_failed()?;
            self.failed_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .rows = live.clone();
            live
        } else {
            self.failed_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .rows
                .clone()
        };
        for local in &self.local_indexes {
            let reg = local.report_registry.lock().unwrap_or_else(PoisonError::into_inner);
            rows.extend(reg.list_failed()?);
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self::dedup_by_path(rows, |r| &r.path))
    }

    /// All unsupported (no-extractor) rows, same merge rule as failed rows.
    fn unsupported_rows_all(&self) -> Result<Vec<UnsupportedFile>, ServiceError> {
        let mut rows = if let Some(scanner) = self.scanner_try() {
            let live = scanner.registry().list_unsupported_files()?;
            self.failed_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .unsupported_rows = live.clone();
            live
        } else {
            self.failed_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .unsupported_rows
                .clone()
        };
        for local in &self.local_indexes {
            let reg = local.report_registry.lock().unwrap_or_else(PoisonError::into_inner);
            rows.extend(reg.list_unsupported_files()?);
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self::dedup_by_path(rows, |f| &f.path))
    }

    /// #299: indexed scanned PDFs across all libraries. Not a third ledger:
    /// the signal lives on files.no_text_layer, and these paths are never in
    /// unsupported_file because a scanned PDF has an extractor.
    fn no_text_layer_rows_all(&self) -> Result<Vec<FileRecord>, ServiceError> {
        let mut rows = if let Some(scanner) = self.scanner_try() {
            scanner.registry().list_no_text_layer_files()?
        } else {
            Vec::new()
        };
        for local in &self.local_indexes {
            let reg = local.report_registry.lock().unwrap_or_else(PoisonError::into_inner);
            rows.extend(reg.list_no_text_layer_files()?);
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self::dedup_by_path(rows, |r| &r.path))
    }

    /// The coverage rollup rebuilt from the merged file rows (not a sum of the
    /// per-library rollups, which would double-count a mirrored path).
    fn unsupported_rollup_all(&self) -> Result<Vec<UnsupportedExt>, ServiceError> {
        let mut by_ext: BTreeMap<String, UnsupportedExt> = BTreeMap::new();
        for f in self.unsupported_rows_all()? {
            let entry = by_ext
                .entry(f.ext.clone())
                .or_insert_with(|| UnsupportedExt {
                    ext: f.ext.clone(),
                    count: 0,
                    last_seen: 0,
                });
            entry.count += 1;
            entry.last_seen = entry.last_seen.max(f.seen_at);
        }
        let mut rollup: Vec<UnsupportedExt> = by_ext.into_values().collect();
        // Same order as `Registry::list_unsupported_exts`: biggest first.
        rollup.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.ext.cmp(&b.ext)));
        Ok(rollup)
    }

    /// Every 未索引 file across both ledgers and all libraries, path-ordered,
    /// mapped with the exact group rules of `rstxt_core::unindexed` (so the
    /// summary and the drilldown cannot drift), one row per path.
    pub fn unindexed_rows_all(&self) -> Result<Vec<UnindexedFile>, ServiceError> {
        // #312: a scan in flight must answer with no rows rather than a mixed
        // half-written snapshot (failed/unsupported fall back to cache but
        // no_text_layer_rows_all returns empty while the scanner is held).
        if self.scanner_try().is_none() {
            return Ok(Vec::new());
        }
        let mut rows = Vec::new();
        for r in self.failed_rows_all()? {
            if let FileStatus::Failed(reason) = r.status {
                rows.push(UnindexedFile {
                    path: r.path,
                    ext: r.ext,
                    size: r.size,
                    mtime: r.mtime_i64,
                    group: UnindexedGroup::for_fail_reason(reason),
                    reason: Some(reason.as_str()),
                    detail: r.fail_detail,
                failed_at: r.failed_at,
                seen_at: None,
                source: UnindexedSource::Failed,
            });
            }
        }
        for f in self.unsupported_rows_all()? {
            let group = UnindexedGroup::for_ext(&f.ext);
            rows.push(UnindexedFile {
                path: f.path,
                ext: f.ext,
                size: f.size,
                mtime: f.mtime,
                group,
                reason: None,
                detail: None,
                failed_at: None,
                seen_at: Some(f.seen_at),
                source: UnindexedSource::Coverage,
            });
        }
        // #299: the image group also holds indexed scanned PDFs. They live
        // only in files, so they never enter the coverage-ledger rows above
        // and the two sources cannot double-count one path.
        for r in self.no_text_layer_rows_all()? {
            rows.push(UnindexedFile {
                path: r.path,
                ext: r.ext,
                size: r.size,
                mtime: r.mtime_i64,
                group: UnindexedGroup::Image,
                reason: None,
                detail: None,
                failed_at: None,
                seen_at: None,
                source: UnindexedSource::NoTextLayer,
            });
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self::dedup_by_path(rows, |r| &r.path))
    }

    /// Number of files whose extraction failed and is recorded in any meta.db
    /// (票 #41: the failure count belongs on the status bar; #201 stage 2:
    /// main + N in-place ledgers, distinct by path).
    ///
    /// Never blocks (票 #55): a running scan holds the scanner mutex for its
    /// entire duration and `service_status` runs on the UI thread. The main
    /// library then answers from the last cached rows; in-place ledgers are
    /// always short-lived locks.
    pub fn failed_count(&self) -> Result<usize, ServiceError> {
        let count = self.failed_rows_all()?.len();
        self.failed_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .count = count;
        Ok(count)
    }

    /// Rows whose extraction failed, ordered by path, capped at `limit`.
    /// Feeds the failure panel (path + reason + detail).
    ///
    /// Non-blocking for the same reason as [`Service::failed_count`]: while a
    /// scan owns the scanner mutex the panel shows the cached rows.
    pub fn failed_files(&self, limit: usize) -> Result<Vec<FileRecord>, ServiceError> {
        let mut rows = self.failed_rows_all()?;
        rows.truncate(limit);
        Ok(rows)
    }

    /// How many files the scanner met that no extractor can read, and how many
    /// extensions that covers (票 #98; #201 stage 2: main + N in-place ledgers,
    /// distinct by path). Both exact, both non-blocking for the same reason as
    /// [`Service::failed_count`].
    pub fn unsupported_totals(&self) -> Result<(usize, usize), ServiceError> {
        let files = self.unsupported_rows_all()?;
        let exts = files
            .iter()
            .map(|f| f.ext.as_str())
            .collect::<HashSet<_>>()
            .len();
        let totals = (files.len(), exts);
        let mut cache = self
            .failed_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache.unsupported_files = totals.0;
        cache.unsupported_exts = totals.1;
        Ok(totals)
    }

    /// The per-extension coverage rollup across all libraries, biggest first.
    /// Non-blocking; the cached rows answer while a scan owns the scanner.
    pub fn unsupported_rollup(&self) -> Result<Vec<UnsupportedExt>, ServiceError> {
        let rollup = self.unsupported_rollup_all()?;
        self.failed_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unsupported_rollup = rollup.clone();
        Ok(rollup)
    }

    /// One window of the files behind `ext` — the drilldown under a clicked
    /// rollup row. `Ok((rows, total))`: the window can be short near the end
    /// of the list, so the caller needs the total to render page controls.
    ///
    /// Non-blocking like its siblings: a scan in flight answers from the last
    /// known file rows, which is the same "here is what we knew" contract the
    /// failure panel already accepted (票 #55).
    pub fn unsupported_files(
        &self,
        ext: &str,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<UnsupportedFile>, usize), ServiceError> {
        let all = self.unsupported_rows_all()?;
        let matching: Vec<UnsupportedFile> = all
            .into_iter()
            .filter(|f| f.ext == ext)
            .collect();
        let total = matching.len();
        let rows = matching
            .into_iter()
            .skip(offset)
            .take(limit)
            .collect();
        Ok((rows, total))
    }

    /// The 未索引文件 panel's five headline counts (#129), derived read-time
    /// from the two ledgers across all libraries — see `rstxt_core::unindexed`.
    /// Non-blocking: the cached main rows answer while a scan owns the scanner;
    /// in-place ledgers stay live.
    pub fn unindexed_summary(&self) -> Result<Vec<(UnindexedGroup, usize)>, ServiceError> {
        // Keep the established non-blocking contract: a scan in flight answers
        // with no groups rather than a half-written snapshot (the panel shows
        // its own Busy line). With no in-place roots this is the old behavior
        // byte-for-byte.
        if self.scanner_try().is_none() {
            return Ok(Vec::new());
        }
        let mut counts: [(UnindexedGroup, usize); 5] = UNINDEXED_GROUPS.map(|g| (g, 0));
        for row in self.unindexed_rows_all()? {
            let idx = UNINDEXED_GROUPS
                .iter()
                .position(|g| *g == row.group)
                .expect("group always one of the five");
            counts[idx].1 += 1;
        }
        Ok(counts.into_iter().collect())
    }

    /// One window of the files behind a panel group (#129) — the drilldown
    /// under a clicked group header — with the same cross-library merge as
    /// [`Service::unindexed_summary`] so a count always equals its drilldown.
    pub fn unindexed_files(
        &self,
        group: UnindexedGroup,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<UnindexedFile>, ServiceError> {
        if self.scanner_try().is_none() {
            return Ok(Vec::new());
        }
        let rows = self.unindexed_rows_all()?;
        Ok(rows
            .into_iter()
            .filter(|r| r.group == group)
            .skip(offset)
            .take(limit)
            .collect())
    }

    /// #130: unlock one encrypted file with a password and re-index it, a
    /// forced single-file re-extract (the scanner's mtime+size skip would
    /// otherwise never retry it). The password lives in process memory for
    /// this call only — never written to config, meta.db or the index.
    ///
    /// Returns the scanner's update outcome; `UpdateOutcome::Indexed` means
    /// the file is searchable and needs no password until its mtime changes.
    /// Non-blocking: while a scan owns the scanner this answers
    /// [`UnlockError::Busy`] instead of freezing the UI thread (票 #55).
    pub fn unlock_file(&self, path: &Path, password: &str) -> Result<UpdateOutcome, UnlockError> {
        let Some(mut scanner) = self.scanner_try() else {
            return Err(UnlockError::Busy);
        };
        scanner
            .reextract_with_password(path, Some(password))
            .map_err(UnlockError::from)
    }

    /// #173: force-re-extract every file in one 未索引文件 group (across all
    /// pages), with a single index commit at the end. Only the `parse` group
    /// is offered in the UI; the IPC layer explicitly rejects the others.
    ///
    /// Non-blocking like [`Self::unlock_file`]: while a scan owns the scanner
    /// this answers [`ReparseError::Busy`] instead of freezing the UI thread
    /// (票 #55). Holding the scanner via [`Self::scanner_try`] is deliberate —
    /// the cached `unindexed_files` path returns an empty vec during a scan and
    /// would make the button look like a silent no-op, so here the full path
    /// list is read straight from a consistent registry.
    pub fn reparse_group(
        &self,
        group: UnindexedGroup,
    ) -> Result<ReparseCounts, ReparseError> {
        let Some(mut scanner) = self.scanner_try() else {
            return Err(ReparseError::Busy);
        };
        // SQLite binds LIMIT as i64: `usize::MAX` wraps to -1, so ask for the
        // whole group with `i64::MAX as usize` instead (offset 0, no paging).
        let rows = unindexed::files(scanner.registry(), group, 0, i64::MAX as usize)
            .map_err(|e| ReparseError::Service(ServiceError::Registry(e)))?;
        let paths: Vec<PathBuf> = rows
            .into_iter()
            .map(|f| PathBuf::from(f.path))
            .collect();
        Ok(scanner.reextract_many(&paths)?)
    }

    /// Non-blocking handle to the scanner: `None` while a scan owns it.
    fn scanner_try(&self) -> Option<MutexGuard<'_, Scanner>> {
        match self.scanner.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::WouldBlock) => None,
            // a poisoned scanner is still used, like every other lock here
            Err(TryLockError::Poisoned(guard)) => Some(PoisonError::into_inner(guard)),
        }
    }

    /// Wait until no scan is running (helper for tests/integrations).
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if !self.scanning.load(Ordering::SeqCst) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn spawn_scan(&self) -> bool {
        if self.scanning.swap(true, Ordering::SeqCst) {
            return false; // coalesce with the running scan
        }
        let scanner = self.scanner.clone();
        let roots = self.global_roots.clone();
        let locals: Vec<(PathBuf, Arc<Mutex<Scanner>>)> = self
            .local_indexes
            .iter()
            .map(|l| (l.root.clone(), Arc::clone(&l.scanner)))
            .collect();
        let scanning = self.scanning.clone();
        let progress = self.last_progress.clone();
        let cb = self.on_progress.clone();
        let handle = std::thread::Builder::new()
            .name("rstxt-scan".into())
            .spawn({
                let stop = self.stop.clone();
                move || run_scan(&scanner, &roots, &locals, &scanning, &progress, &cb, &stop)
            })
            .expect("spawn scan thread");
        let mut slot = self.scan_thread.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(finished) = slot.take() {
            let _ = finished.join(); // previous scan already ended (flag was false)
        }
        *slot = Some(handle);
        true
    }

    /// Stop the watcher and the scheduler, then let a running scan notice the
    /// cancel flag and join it — bounded, so the caller (the settings save
    /// that restarts the service) can never hang on it (票 #55). Past the
    /// bound the scan thread is detached instead of joined: it owns its own
    /// `Arc`s and stops at its next cancel check, while the caller goes on to
    /// build the replacement service.
    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(w) = self.watcher.take() {
            w.stop();
        }
        if let Some(s) = self.scheduler.take() {
            s.stop();
        }
        let deadline = std::time::Instant::now() + SCAN_CANCEL_GRACE;
        while self.scanning.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some(h) = self
            .scan_thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            if !self.scanning.load(Ordering::SeqCst) {
                // `scanning` is the last thing `run_scan` clears, so by the
                // time it reads false the thread only has to unwind
                let _ = h.join();
            }
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Assumes `scanning` is already true (set by the caller); always clears it.
/// `stop` is the service-wide cancel flag: a shutdown ends the scan within
/// one file (票 #55) instead of waiting for every remaining file.
///
/// #201 stage 4: the global library is scanned first (with every configured
/// in-place root excluded by the scanner's `local_roots` backstop), then each
/// built in-place library scans its own root into its own index/meta.db. The
/// `scanning` flag spans the whole sequence, so status/progress callers never
/// see a half-finished middle state.
fn run_scan(
    scanner: &Arc<Mutex<Scanner>>,
    roots: &[PathBuf],
    locals: &[(PathBuf, Arc<Mutex<Scanner>>)],
    scanning: &AtomicBool,
    store: &Mutex<Option<ScanProgress>>,
    cb: &ProgressFn,
    stop: &AtomicBool,
) {
    let emit = |p: &ScanProgress| {
        *store.lock().unwrap_or_else(PoisonError::into_inner) = Some(p.clone());
        cb(p);
    };
    {
        let mut guard = scanner.lock().unwrap_or_else(PoisonError::into_inner);
        // #319/#324: the real batch boundary is here, not at commit() — the
        // watcher and the 200-op gate also commit and would kill a plugin.
        guard.begin_plugin_batch();
        let result = guard.scan_cancellable(roots, stop, &emit);
        guard.end_plugin_batch();
        if let Ok(final_progress) = result {
            emit(&final_progress);
        }
    }
    for (root, local) in locals {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let mut guard = local.lock().unwrap_or_else(PoisonError::into_inner);
        // Same per-batch plugin lifecycle for in-place libraries: the shared
        // host starts lazily on the first claimed file and stops when this
        // scan returns.
        guard.begin_plugin_batch();
        let result = guard.scan_cancellable(std::slice::from_ref(root), stop, &emit);
        guard.end_plugin_batch();
        if let Ok(final_progress) = result {
            emit(&final_progress);
        }
    }
    scanning.store(false, Ordering::SeqCst);
}

fn open_or_create_index(index_dir: &Path) -> Result<Index, ServiceError> {
    // core helper owns the create/open split + per-handle tokenizer re-register
    Ok(rstxt_core::schema::open_index_or_create(index_dir)?)
}

/// #201 阶段 1/4：在 `<root>/.rstxt-index/` 下建一套完整的就地库。复用主库的
/// 三个入口（schema pre-flight / index / registry / Indexer），不引入新依赖，
/// 也不另存指针文件。阶段 4 起该库由自己的 `Scanner` 独占写入；`local_roots`
/// 留空——它要扫描自己的 root，不能把自身当成"别人的就地库"而跳过。
fn build_local_index(
    root: &Path,
    cfg: &Config,
    failures_log: &Path,
    plugin_host: Arc<rstxt_plugins::PluginHost>,
) -> Result<LocalIndex, ServiceError> {
    let data_dir = config::local_index_dir(root);
    std::fs::create_dir_all(&data_dir)?;
    // Second pre-flight for this library: `start_in` repairs existing roots
    // before any library is built, but `build_local_index` also owns the
    // invariant for the dir it is about to open (and is entered directly in
    // tests). A pair that `start_in` just repaired is a strict no-op here.
    rstxt_core::schema::DerivedPair::repair_all(std::slice::from_ref(&data_dir))?;
    let index = open_or_create_index(&data_dir.join("index"))?;
    let registry = Registry::open(&data_dir.join("meta.db"))?;
    // `Index` is an Arc-backed handle: clone it into the writer so the LocalIndex
    // keeps a reader-capable handle for stage 2 without a second open.
    // #286 experiment: same writer config as the global scanner (4 threads / 64MB).
    let indexer = Indexer::new(index.clone(), 4, 64_000_000)?; // #286+exp: same 4 threads / 64MB
    // Second connection for report methods: SQLite allows concurrent readers
    // with the scanner's writer, and reports never wait on the scan mutex.
    let report_registry = Registry::open(&data_dir.join("meta.db"))?;
    let scanner = Arc::new(Mutex::new(
        Scanner::new(registry, indexer, cfg.clone(), failures_log.to_path_buf())
            .with_plugins(plugin_host),
    ));
    Ok(LocalIndex {
        root: root.to_path_buf(),
        data_dir,
        index,
        scanner,
        report_registry: Mutex::new(report_registry),
    })
}

/// #201 stage 4: build the watcher's routing table. Every configured local
/// root gets an entry; a root whose library failed to build has `scanner=None`
/// so its events are dropped (never redirected to the global library).
/// [`WatchTarget::new`] caches each root's spellings once, here — routing a
/// debounced event must not `canonicalize` (#251 / #257).
fn watch_targets_for(local_roots: &[PathBuf], local_indexes: &[LocalIndex]) -> Vec<WatchTarget> {
    local_roots
        .iter()
        .map(|root| {
            WatchTarget::new(
                root.clone(),
                local_indexes
                    .iter()
                    .find(|l| rootset::same(&l.root, root))
                    .map(|l| Arc::clone(&l.scanner)),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 票 #55 regression, and the freeze itself: `service_status` runs on the
    /// UI thread and used to lock the scanner, which a running scan holds for
    /// its whole duration — so adding a large root pinned the window for the
    /// length of the scan. Holding the mutex stands in for a running scan,
    /// which keeps this deterministic.
    #[test]
    fn failure_snapshot_answers_while_the_scanner_is_busy() {
        let base = std::env::temp_dir().join(format!("rstxt-svc-failed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let service = Arc::new(Service::start_in(Config::default(), vec![], &base, |_| {}).unwrap());
        assert!(service.wait_idle(Duration::from_secs(5)), "empty-roots scan ends");

        let holder = Arc::clone(&service);
        let held = std::thread::spawn(move || {
            let _busy = holder.scanner.lock().unwrap();
            std::thread::sleep(Duration::from_millis(500));
        });

        let asker = Arc::clone(&service);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let count = asker.failed_count().expect("count");
            let rows = asker.failed_files(10).expect("rows");
            let _ = tx.send((count, rows.len()));
        });
        let answered = rx.recv_timeout(Duration::from_secs(2)).expect(
            "failed_count/failed_files must answer from the cache instead of waiting for the scanner",
        );
        assert_eq!(answered, (0, 0));

        held.join().unwrap();
        assert_eq!(service.failed_count().expect("count"), 0, "refreshed once free");

        drop(service);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #173: a batch reparse must never block behind a running scan, and must
    /// never take the "empty group" shortcut — it answers Busy explicitly.
    #[test]
    fn reparse_group_answers_busy_while_the_scanner_is_held() {
        let base = std::env::temp_dir()
            .join(format!("rstxt-svc-reparse-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let service =
            Arc::new(Service::start_in(Config::default(), vec![], &base, |_| {}).unwrap());
        assert!(service.wait_idle(Duration::from_secs(5)), "empty-roots scan ends");

        let holder = Arc::clone(&service);
        let held = std::thread::spawn(move || {
            let _busy = holder.scanner.lock().unwrap();
            std::thread::sleep(Duration::from_millis(500));
        });

        let asker = Arc::clone(&service);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let r = asker.reparse_group(UnindexedGroup::Parse);
            let _ = tx.send(matches!(r, Err(ReparseError::Busy)));
        });
        let was_busy = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("reparse_group must answer Busy instead of waiting for the scanner");
        assert!(was_busy);

        held.join().unwrap();
        drop(service);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #201 阶段 1：主库路径逐字节不变；就地库只长在标记的 root 下，且
    /// `.rstxt-index/` 里的文件绝不被当语料写进任何库。
    #[test]
    fn local_index_built_in_place_and_main_library_unchanged() {
        let base = std::env::temp_dir().join(format!("rstxt-svc-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("docs");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), "privacy text").unwrap();
        let data_dir = base.join("global");

        let cfg = Config {
            include_roots: vec![root.clone()],
            local_index_roots: vec![root.clone()],
            ..Default::default()
        };
        let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
        assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");

        let local_dir = config::local_index_dir(&root);
        assert!(
            local_dir.join("index").join("meta.json").exists(),
            "local Tantivy index created under the root"
        );
        assert!(
            local_dir.join("meta.db").exists(),
            "local failure ledger created under the root"
        );
        assert!(data_dir.join("index").join("meta.json").exists(), "main index unchanged");
        assert!(data_dir.join("meta.db").exists(), "main ledger unchanged");

        assert_eq!(service.local_indexes().len(), 1);
        assert_eq!(service.local_indexes()[0].root, root);
        assert_eq!(service.local_indexes()[0].data_dir, local_dir);

        let rows = service
            .scanner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .registry()
            .list()
            .unwrap();
        assert!(
            rows.iter().all(|r| !r.path.contains(config::LOCAL_INDEX_DIR_NAME)),
            "in-place index must never become scan corpus: {:?}",
            rows.iter().map(|r| &r.path).collect::<Vec<_>>()
        );

        drop(service);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A *missing* Tantivy index (`index/` deleted) paired with an "already
    /// indexed" meta.db baseline used to survive every restart (the
    /// incremental scan saw no changed files) — leaving the in-place library
    /// permanently unsearchable. The startup pre-flight must wipe the stale
    /// baseline and log the repair code in the library's own `startup.log`.
    /// (#259: this is repair class 1, `no-index-stale-baseline` — not an
    /// "empty index", which is the separate 0-docs class.)
    #[test]
    fn missing_index_with_stale_baseline_rebuilds_on_restart() {
        use rstxt_core::library_set::{LibrarySet, LocalOpenError};
        use rstxt_core::search::{search_with_total_multi, Mode, SearchOptions};

        let base =
            std::env::temp_dir().join(format!("rstxt-svc-stale-rebuild-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("private");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("b.txt"), "隐私关键词内容 beta").unwrap();
        let data_dir = base.join("global");

        let cfg = Config {
            include_roots: vec![root.clone()],
            local_index_roots: vec![root.clone()],
            ..Default::default()
        };
        let service = Service::start_in(cfg.clone(), vec![root.clone()], &data_dir, |_| {}).unwrap();
        assert!(service.wait_idle(Duration::from_secs(10)), "initial scan done");
        drop(service);

        // Lose only Tantivy's index/; meta.db keeps its indexed baseline.
        std::fs::remove_dir_all(config::local_index_dir(&root).join("index")).unwrap();

        let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
        assert!(service.wait_idle(Duration::from_secs(10)), "restart scan done");

        // #259: every repair writes `<code>: <message>` into the wiped dir's
        // own startup.log — the stable code is the machine-readable half.
        let repair_log = std::fs::read_to_string(
            config::local_index_dir(&root).join("logs").join("startup.log"),
        )
        .expect("a repair must be logged in the in-place library's startup.log");
        assert!(
            repair_log.contains("no-index-stale-baseline"),
            "stable repair code missing from startup.log: {repair_log}"
        );

        let main = rstxt_core::schema::open_index_or_create(&data_dir.join("index"))
            .unwrap()
            .reader()
            .unwrap();
        let locals: Vec<_> = service
            .local_indexes()
            .iter()
            .map(|l| {
                (
                    l.root.clone(),
                    l.index.reader().map_err(|e| LocalOpenError::Failed(e.to_string())),
                )
            })
            .collect();
        let set = LibrarySet::from_parts(main, locals, true).unwrap();
        let opts = SearchOptions {
            mode: Mode::Precise,
            offset: 0,
            limit: 50,
        };
        let (hits, total, _) = search_with_total_multi(&set.all(), "隐私关键词", &opts).unwrap();
        assert!(
            total > 0 && hits.iter().any(|h| h.path.contains("private")),
            "stale pair must self-heal across a restart: total={total} hits={:?}",
            hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        drop(service);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #201: a failed local build (here a plain file occupying the index dir,
    /// which fails `create_dir_all` on every platform) is skipped with a
    /// warning and never falls back to the global library.
    #[test]
    fn unwritable_local_root_is_skipped_and_main_library_starts() {
        let base =
            std::env::temp_dir().join(format!("rstxt-svc-local-blocked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("blocked");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(config::local_index_dir(&root), "occupied").unwrap();
        let data_dir = base.join("global");

        let cfg = Config {
            include_roots: vec![root.clone()],
            local_index_roots: vec![root.clone()],
            ..Default::default()
        };
        let service = Service::start_in(cfg, vec![root], &data_dir, |_| {}).unwrap();
        assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");

        assert!(
            service.local_indexes().is_empty(),
            "the failed root must be skipped, not routed to the main library"
        );
        assert!(data_dir.join("index").join("meta.json").exists());
        assert!(data_dir.join("meta.db").exists());

        drop(service);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn start_in_rejects_invalid_local_root_before_creating_anything() {
        let base =
            std::env::temp_dir().join(format!("rstxt-svc-local-invalid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let data_dir = base.join("global");
        let cfg = Config {
            include_roots: vec![],
            local_index_roots: vec![PathBuf::from("/not/a/scan/root")],
            ..Default::default()
        };
        let err = Service::start_in(cfg, vec![], &data_dir, |_| {})
            .err()
            .expect("invalid config must fail before startup");
        assert!(
            matches!(err, ServiceError::Config(config::ConfigError::InvalidLocalIndexRoots(_))),
            "got {err:?}"
        );
        assert!(!data_dir.exists(), "no directory created on an invalid config");
    }

    /// #201 stage 2: failure / coverage reports read the main + N in-place
    /// registries and de-duplicate by path — a mirrored path is one row, not
    /// two, and the two ledgers (#98/#129) stay disjoint.
    #[test]
    fn failure_reports_merge_across_main_and_local_registries() {
        use rstxt_core::registry::FailReason;

        let base = std::env::temp_dir().join(format!("rstxt-svc-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("docs");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), "hello").unwrap();
        let data_dir = base.join("global");

        let cfg = Config {
            include_roots: vec![root.clone()],
            local_index_roots: vec![root.clone()],
            ..Default::default()
        };
        let service = Service::start_in(cfg, vec![root], &data_dir, |_| {}).unwrap();
        assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");

        let failed = |path: &str, reason: FailReason| FileRecord {
            path: path.to_string(),
            ext: "bin".into(),
            category: "other".into(),
            mtime_i64: 100,
            size: 10,
            indexed_at: None,
            status: FileStatus::Failed(reason),
            fail_detail: Some(format!("detail-{path}")),
            failed_at: Some(200),
            no_text_layer: false,
        };
        let unsupported = |path: &str, ext: &str| UnsupportedFile {
            ext: ext.to_string(),
            path: path.to_string(),
            size: 10,
            mtime: 100,
            seen_at: 200,
        };

        // main: /shared (mirrored into local), /main-only ; local: /shared,
        // /local-only. The mirrored path must be counted once in every report.
        {
            let scanner = service
                .scanner
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let reg = scanner.registry();
            reg.upsert(&failed("/shared.bin", FailReason::Parse)).unwrap();
            reg.upsert(&failed("/main-only.bin", FailReason::Timeout)).unwrap();
            reg.record_unsupported(&unsupported("/main-only.zzz", "zzz")).unwrap();
        }
        {
            let local = &service.local_indexes()[0];
            // Seed the in-place meta.db through a second connection: the
            // library's own scanner owns the long-lived handle, and SQLite
            // serialises the two connections for this sequential test.
            let reg = Registry::open(&local.data_dir.join("meta.db")).unwrap();
            reg.upsert(&failed("/shared.bin", FailReason::Parse)).unwrap();
            reg.upsert(&failed("/local-only.bin", FailReason::Encrypted)).unwrap();
            reg.record_unsupported(&unsupported("/local-only.zzz", "zzz")).unwrap();
        }

        assert_eq!(service.failed_count().unwrap(), 3, "mirrored path counted once");
        let rows = service.failed_files(100).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
            vec!["/local-only.bin", "/main-only.bin", "/shared.bin"]
        );

        let summary = service.unindexed_summary().unwrap();
        let count = |g: UnindexedGroup| summary.iter().find(|(k, _)| *k == g).unwrap().1;
        // `Timeout` folds into the Parse group too (#129), and the mirrored
        // `/shared.bin` is one row — so Parse = main-only(timeout) + shared.
        assert_eq!(count(UnindexedGroup::Parse), 2);
        assert_eq!(count(UnindexedGroup::Encrypted), 1);
        assert_eq!(count(UnindexedGroup::OtherUnsupported), 2, "two distinct .zzz files");

        let parse_rows = service.unindexed_files(UnindexedGroup::Parse, 0, 100).unwrap();
        assert_eq!(
            parse_rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
            vec!["/main-only.bin", "/shared.bin"]
        );

        let (ext_rows, ext_total) = service.unsupported_files("zzz", 0, 100).unwrap();
        assert_eq!(ext_total, 2);
        assert_eq!(ext_rows.len(), 2);
        assert_eq!(service.unsupported_totals().unwrap(), (2, 1));
        let rollup = service.unsupported_rollup().unwrap();
        assert_eq!(rollup.len(), 1);
        assert_eq!(rollup[0].ext, "zzz");
        assert_eq!(rollup[0].count, 2);

        drop(service);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #201 stage 4 upgrade path: a pre-stage-4 build put the privacy root's
    /// content in the global library. On the first scan after the root becomes
    /// an in-place root, the global deletion sweep must drop that stale row
    /// (and its coverage row), leaving no residual global copy.
    #[test]
    fn stale_global_rows_for_local_root_are_swept_on_upgrade() {
        let base = std::env::temp_dir().join(format!("rstxt-svc-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("private");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("secret.txt"), "privacy body").unwrap();
        let data_dir = base.join("global");

        // pre-stage-4 config: the root is a plain include root, so the global
        // library really holds its row.
        let old_cfg = Config {
            include_roots: vec![root.clone()],
            ..Default::default()
        };
        let old = Service::start_in(old_cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
        assert!(old.wait_idle(Duration::from_secs(10)), "old scan ends");
        {
            let g = old.scanner.lock().unwrap_or_else(PoisonError::into_inner);
            assert!(g.registry().list().unwrap().iter().any(|r| {
                rootset::under(Path::new(&r.path), &root)
            }), "pre-stage-4 build really left a global row");
        }
        drop(old);

        // upgrade: same root is now configured as an in-place root.
        let new_cfg = Config {
            include_roots: vec![root.clone()],
            local_index_roots: vec![root.clone()],
            ..Default::default()
        };
        let upgraded = Service::start_in(new_cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
        assert!(upgraded.wait_idle(Duration::from_secs(10)), "upgrade scan ends");
        {
            let g = upgraded.scanner.lock().unwrap_or_else(PoisonError::into_inner);
            let leaked: Vec<_> = g.registry().list().unwrap().into_iter()
                .filter(|r| rootset::under(Path::new(&r.path), &root))
                .map(|r| r.path).collect();
            assert!(leaked.is_empty(), "stale global rows must be swept: {leaked:?}");
        }
        {
            let local = &upgraded.local_indexes()[0];
            let guard = local.scanner.lock().unwrap_or_else(PoisonError::into_inner);
            assert!(guard.registry().list().unwrap().iter().any(|r| r.path.ends_with("secret.txt")),
                "content now lives in the in-place library");
        }
        drop(upgraded);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #201 stage 4: a configured in-place root's content is written ONLY into
    /// its own library. The global library keeps no `files` row and no
    /// `unsupported` row for it — not on the initial scan, not after a re-scan.
    /// This is the boundary stage 1/2 left open (see checklist V/W).
    #[test]
    fn local_root_content_never_enters_global_library() {
        let base = std::env::temp_dir().join(format!("rstxt-svc-isolate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("private");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("secret.txt"), "privacy body").unwrap();
        std::fs::write(root.join("blob.zzz"), "x").unwrap(); // no extractor
        let data_dir = base.join("global");

        let cfg = Config {
            include_roots: vec![root.clone()],
            local_index_roots: vec![root.clone()],
            ..Default::default()
        };
        let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
        assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");

        let assert_global_isolated = |svc: &Service| {
            let g = svc.scanner.lock().unwrap_or_else(PoisonError::into_inner);
            let rows = g.registry().list().unwrap();
            assert!(
                rows.iter().all(|r| !rootset::under(Path::new(&r.path), &root)),
                "global files leaked: {:?}",
                rows.iter().map(|r| &r.path).collect::<Vec<_>>()
            );
            let uns = g.registry().list_unsupported_files().unwrap();
            assert!(
                uns.iter().all(|f| !rootset::under(Path::new(&f.path), &root)),
                "global unsupported ledger leaked"
            );
        };
        assert_global_isolated(&service);
        {
            let local = &service.local_indexes()[0];
            let guard = local.scanner.lock().unwrap_or_else(PoisonError::into_inner);
            let rows = guard.registry().list().unwrap();
            assert!(
                rows.iter().any(|r| r.path.ends_with("secret.txt")),
                "local library must hold the privacy file: {:?}",
                rows.iter().map(|r| &r.path).collect::<Vec<_>>()
            );
        }

        // a new file added after startup still lands in the local library only
        std::fs::write(root.join("secret2.txt"), "more privacy").unwrap();
        assert!(service.scan_now(), "rescan starts");
        assert!(service.wait_idle(Duration::from_secs(10)), "rescan ends");
        assert_global_isolated(&service);
        {
            let local = &service.local_indexes()[0];
            let guard = local.scanner.lock().unwrap_or_else(PoisonError::into_inner);
            let rows = guard.registry().list().unwrap();
            assert!(rows.iter().any(|r| r.path.ends_with("secret2.txt")));
        }

        drop(service);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #201 stage 4: a local root that failed to build (here its index dir is
    /// occupied by a plain file) is skipped — its content must NOT fall back to
    /// the global library, or the privacy boundary is broken exactly where the
    /// user least expects it.
    #[test]
    fn skipped_local_root_never_falls_back_to_global() {
        let base =
            std::env::temp_dir().join(format!("rstxt-svc-skip-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("blocked");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(config::local_index_dir(&root), "occupied").unwrap();
        std::fs::write(root.join("secret.txt"), "privacy body").unwrap();
        let data_dir = base.join("global");

        let cfg = Config {
            include_roots: vec![root.clone()],
            local_index_roots: vec![root.clone()],
            ..Default::default()
        };
        let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
        assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");
        assert!(service.local_indexes().is_empty(), "root was skipped");

        let g = service.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        let rows = g.registry().list().unwrap();
        assert!(
            rows.iter().all(|r| !rootset::under(Path::new(&r.path), &root)),
            "skipped read-only root must not leak into global: {:?}",
            rows.iter().map(|r| &r.path).collect::<Vec<_>>()
        );
        drop(g);
        drop(service);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #201 stage 4: deleting the directory makes the in-place index disappear
    /// with it, the global library keeps no row for the root, and a restart with
    /// the (now missing) root still configured skips it instead of rebuilding a
    /// stale global copy.
    #[test]
    fn deleting_local_root_clears_rows_in_both_libraries() {
        let base = std::env::temp_dir().join(format!("rstxt-svc-del-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("private");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("secret.txt"), "privacy body").unwrap();
        let data_dir = base.join("global");

        let cfg = Config {
            include_roots: vec![root.clone()],
            local_index_roots: vec![root.clone()],
            ..Default::default()
        };
        let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
        assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");
        let local_index_dir = config::local_index_dir(&root);
        assert!(local_index_dir.join("index").join("meta.json").exists());
        {
            let local = &service.local_indexes()[0];
            let guard = local.scanner.lock().unwrap_or_else(PoisonError::into_inner);
            assert!(!guard.registry().list().unwrap().is_empty(), "local indexed the file");
        }
        let assert_global_clean = |svc: &Service| {
            let g = svc.scanner.lock().unwrap_or_else(PoisonError::into_inner);
            assert!(
                g.registry().list().unwrap().iter().all(|r| {
                    !rootset::under(Path::new(&r.path), &root)
                }),
                "global must have no row for the in-place root"
            );
        };
        assert_global_clean(&service);

        // The local library holds SQLite/index handles into <root>/.rstxt-index
        // for the Service's lifetime. Windows cannot delete files with open
        // handles, so release the Service before removing the directory; the
        // restart below re-checks that the global library stays clean. POSIX
        // allows unlinking open files, which masked this on Linux.
        drop(service);

        // deleting the root takes its whole in-place index with it
        std::fs::remove_dir_all(&root).unwrap();
        assert!(!local_index_dir.exists(), "in-place index vanished with the directory");

        // a restart with the same config (root now missing) skips the local
        // library and never rebuilds a global copy of the old privacy content
        let cfg = Config {
            include_roots: vec![root.clone()],
            local_index_roots: vec![root.clone()],
            ..Default::default()
        };
        let restarted = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
        assert!(restarted.wait_idle(Duration::from_secs(10)), "restart scan ends");
        assert!(restarted.local_indexes().is_empty(), "missing root skipped on restart");
        assert_global_clean(&restarted);
        drop(restarted);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #201 stage 4: the `.rstxt-index` self-exclusion is a single source of
    /// truth and does not depend on `skip_hidden` — with hidden scanning on, the
    /// in-place index files never become corpus in either library.
    #[test]
    fn self_index_stays_excluded_with_hidden_scanning_off() {
        let base = std::env::temp_dir().join(format!("rstxt-svc-hidden-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("docs");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("plain.txt"), "hello").unwrap();
        let local = config::local_index_dir(&root);
        std::fs::create_dir_all(local.join("index")).unwrap();
        std::fs::write(local.join("index").join("seg.bin"), "fake index bytes").unwrap();
        let data_dir = base.join("global");

        let cfg = Config {
            include_roots: vec![root.clone()],
            local_index_roots: vec![root.clone()],
            skip_hidden: false,
            ..Default::default()
        };
        let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
        assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");

        let no_self_index = |rows: &[FileRecord]| {
            assert!(
                rows.iter().all(|r| !r.path.contains(config::LOCAL_INDEX_DIR_NAME)),
                "self-index leaked: {:?}",
                rows.iter().map(|r| &r.path).collect::<Vec<_>>()
            );
        };
        {
            let g = service.scanner.lock().unwrap_or_else(PoisonError::into_inner);
            no_self_index(&g.registry().list().unwrap());
        }
        {
            let local = &service.local_indexes()[0];
            let guard = local.scanner.lock().unwrap_or_else(PoisonError::into_inner);
            no_self_index(&guard.registry().list().unwrap());
        }

        drop(service);
        let _ = std::fs::remove_dir_all(&base);
    }

}
