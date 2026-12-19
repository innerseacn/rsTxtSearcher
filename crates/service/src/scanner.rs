//! Batch scanner: walkdir over explicit roots, idempotent incremental
//! updates against the registry + index, deletion sweep, throttled progress.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::Registry;
use rstxt_plugins::PluginHost;

use crate::config::Config;
use crate::profile::ScanProfile;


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

mod admit;
mod errors;
mod extract;
mod progress;
mod rules;
mod scan;
mod session;
#[cfg(test)]
#[path = "../../plugins/tests/support/mock_plugin.rs"]
#[allow(dead_code)]
mod mock_plugin_support;
#[cfg(test)]
mod tests;

pub use errors::{ReextractError, ScanError};
pub use progress::{ReparseCounts, ScanProgress, UpdateOutcome};
