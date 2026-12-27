//! Service startup: watcher/scheduler/scan thread wiring and local libraries.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use rstxt_core::indexer::Indexer;
use rstxt_core::registry::Registry;
use rstxt_core::rootset;
use tantivy::Index;

use crate::config::{self, Config};
use crate::scheduler::Scheduler;
use crate::scanner::{
    ScanProgress, Scanner,
};
use crate::watcher::{WatchTarget, Watcher};

use super::{FailedSnapshot, LocalIndex, ProgressFn, Service, ServiceError};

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
        let scan_cancel = Arc::new(AtomicBool::new(false));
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

        let mut service = Service {
            scanner,
            roots,
            scanning,
            last_progress,
            on_progress,
            scan_thread: Mutex::new(None),
            watcher,
            watch_log,
            scheduler: None,
            stop,
            scan_cancel,
            failed_cache: Mutex::new(FailedSnapshot::default()),
            local_indexes,
            local_roots,
            global_roots,
            plugin_host,
        };

        service.scheduler = Some(Scheduler::start(
            cfg.scan_interval.duration(),
            service.scheduler_job(),
        ));

        // initial full scan: flag flips synchronously, so status() never
        // reports Watching before the first scan has been scheduled
        service.spawn_scan();
        Ok(service)
    }

    /// #348: the periodic scheduler's job, shared with unit tests so they can
    /// drive a short-interval scheduler through the exact production path.
    pub(super) fn scheduler_job(&self) -> impl Fn() + Send + 'static {
        let sched_scanner = Arc::clone(&self.scanner);
        let sched_scanning = Arc::clone(&self.scanning);
        let sched_progress = Arc::clone(&self.last_progress);
        let sched_roots = self.global_roots.clone();
        let sched_cb = Arc::clone(&self.on_progress);
        let sched_stop = Arc::clone(&self.stop);
        let sched_cancel = Arc::clone(&self.scan_cancel);
        let sched_locals = self
            .local_indexes
            .iter()
            .map(|l| (l.root.clone(), Arc::clone(&l.scanner)))
            .collect::<Vec<_>>();
        move || {
            if sched_stop.load(Ordering::SeqCst) {
                return;
            }
            if sched_scanning.swap(true, Ordering::SeqCst) {
                return; // coalesce with a running scan
            }
            // #345: reset the per-round cancel flag only after winning
            // `scanning` and confirming shutdown is not in progress.
            if sched_stop.load(Ordering::SeqCst) {
                sched_scanning.store(false, Ordering::SeqCst);
                return;
            }
            sched_cancel.store(false, Ordering::SeqCst);
            // #348: never expose a stale non-cancellable progress snapshot from
            // a plugin re-extract as the opening state of a scan round.
            *sched_progress.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(ScanProgress::default());
            run_scan(
                &sched_scanner,
                &sched_roots,
                &sched_locals,
                &sched_scanning,
                &sched_progress,
                &sched_cb,
                &sched_stop,
                &sched_cancel,
            );
        }
    }
}

/// Assumes `scanning` is already true (set by the caller); always clears it.
/// `stop` is the service-wide shutdown flag (票 #55); `scan_cancel` is the
/// #345 per-round user cancel flag. Both cancel the entire round (global +
/// in-place libraries) via one fused flag polled at every walk entry; neither
/// is set by a takeover of `scanning` so they stay distinct.
///
/// #201 stage 4: the global library is scanned first (with every configured
/// in-place root excluded by the scanner's `local_roots` backstop), then each
/// built in-place library scans its own root into its own index/meta.db. The
/// `scanning` flag spans the whole sequence, so status/progress callers never
/// see a half-finished middle state.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_scan(
    scanner: &Arc<Mutex<Scanner>>,
    roots: &[PathBuf],
    locals: &[(PathBuf, Arc<Mutex<Scanner>>)],
    scanning: &AtomicBool,
    store: &Mutex<Option<ScanProgress>>,
    cb: &ProgressFn,
    stop: &Arc<AtomicBool>,
    scan_cancel: &Arc<AtomicBool>,
) {
    // `scan_cancellable` and its parallel candidate pre-scan poll a single
    // AtomicBool. Fuse `stop || scan_cancel` into `cancel` through a short
    // relay thread; it stops as soon as the round ends or either flag latches.
    let cancel = Arc::new(AtomicBool::new(
        stop.load(Ordering::SeqCst) || scan_cancel.load(Ordering::SeqCst),
    ));
    let relay = {
        let c = Arc::clone(&cancel);
        let stop = Arc::clone(stop);
        let scan_cancel = Arc::clone(scan_cancel);
        std::thread::spawn(move || {
            while !c.load(Ordering::Relaxed) {
                if stop.load(Ordering::SeqCst) || scan_cancel.load(Ordering::SeqCst) {
                    c.store(true, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };
    let emit = |p: &ScanProgress| {
        *store.lock().unwrap_or_else(PoisonError::into_inner) = Some(p.clone());
        cb(p);
    };
    {
        let mut guard = scanner.lock().unwrap_or_else(PoisonError::into_inner);
        // #319/#324: the real batch boundary is here, not at commit() — the
        // watcher and the 200-op gate also commit and would kill a plugin.
        guard.begin_plugin_batch();
        let result = guard.scan_cancellable(roots, &cancel, &emit);
        guard.end_plugin_batch();
        if let Ok(final_progress) = result {
            emit(&final_progress);
        }
    }
    for (root, local) in locals {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let mut guard = local.lock().unwrap_or_else(PoisonError::into_inner);
        // Same per-batch plugin lifecycle for in-place libraries: the shared
        // host starts lazily on the first claimed file and stops when this
        // scan returns.
        guard.begin_plugin_batch();
        let result = guard.scan_cancellable(std::slice::from_ref(root), &cancel, &emit);
        guard.end_plugin_batch();
        if let Ok(final_progress) = result {
            emit(&final_progress);
        }
    }
    // A cancel arriving between two library passes has no `scan_cancellable`
    // branch to emit the terminal progress; synthesize it so the UI still
    // hides the bar and shows the cancelled hint.
    if cancel.load(Ordering::SeqCst) {
        let slot = store.lock().unwrap_or_else(PoisonError::into_inner);
        let needs_emit = slot.as_ref().is_none_or(|p| !p.cancelled && !p.done);
        if needs_emit {
            let mut p = slot.clone().unwrap_or_default();
            p.cancelled = true;
            drop(slot);
            emit(&p);
        }
    }
    cancel.store(true, Ordering::SeqCst);
    let _ = relay.join();
    scanning.store(false, Ordering::SeqCst);
}

pub(super) fn open_or_create_index(index_dir: &Path) -> Result<Index, ServiceError> {
    // core helper owns the create/open split + per-handle tokenizer re-register
    Ok(rstxt_core::schema::open_index_or_create(index_dir)?)
}

/// #201 阶段 1/4：在 `<root>/.rstxt-index/` 下建一套完整的就地库。复用主库的
/// 三个入口（schema pre-flight / index / registry / Indexer），不引入新依赖，
/// 也不另存指针文件。阶段 4 起该库由自己的 `Scanner` 独占写入；`local_roots`
/// 留空——它要扫描自己的 root，不能把自身当成"别人的就地库"而跳过。
pub(super) fn build_local_index(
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
pub(super) fn watch_targets_for(local_roots: &[PathBuf], local_indexes: &[LocalIndex]) -> Vec<WatchTarget> {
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