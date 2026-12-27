//! Service handle: owns the scanner, watcher and scheduler threads.
//! UI-agnostic — progress flows through a callback + status snapshots;
//! Tauri IPC wiring arrives in Step 5.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use rstxt_core::registry::{FileRecord, Registry, UnsupportedExt, UnsupportedFile};
use rstxt_plugins::PluginHost;
use tantivy::Index;

use crate::scheduler::Scheduler;
use crate::scanner::{ScanProgress, Scanner};
use crate::watcher::Watcher;

mod control;
mod errors;
pub(crate) mod queries;
mod start;
#[cfg(test)]
mod tests;

pub use errors::{ReparseError, ServiceError, ServiceStatus, UnlockError};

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
    /// #345: per-round user cancel flag, distinct from `stop` (shutdown also
    /// stops watcher/scheduler). Reset when each round wins `scanning`, so a
    /// cancelled round never poisons the next one.
    scan_cancel: Arc<AtomicBool>,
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
    /// #329: shared plugin host — exposes in-memory counters and the claim set
    /// used by precise old-file re-extraction.
    plugin_host: Arc<PluginHost>,
}
