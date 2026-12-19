//! Scanner construction, commit batching and per-file skip helper.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::Registry;
use rstxt_plugins::PluginHost;

use rstxt_core::rootset;
use crate::config::Config;
use crate::profile::{ScanProfile, Stage};

use super::rules::{is_db_artifact, should_skip_file_with, ScanRules};
use super::{ScanError, Scanner, COMMIT_EVERY};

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
    pub(super) fn stage_start(&self, stage: Stage) -> Option<Instant> {
        self.profile.start(stage)
    }

    /// Close a stage clock. `None` is the disabled path: nothing to record.
    pub(super) fn stage_finish(&mut self, stage: Stage, start: Option<Instant>, path: &Path) {
        if let Some(start) = start {
            self.profile.record(stage, start.elapsed(), path);
        }
    }

    /// #278: join the scan's open SQLite transaction before any write.
    /// Outside a scan batching is off, so this is a no-op and every write
    /// keeps its historic autocommit behaviour.
    pub(super) fn ensure_batch(&mut self) -> Result<(), ScanError> {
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
    pub(super) fn commit_timed(&mut self) -> Result<(), ScanError> {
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
    pub(super) fn should_skip_file(&self, path: &Path) -> bool {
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

    pub(super) fn maybe_commit(&mut self) -> Result<(), ScanError> {
        if self.pending_ops >= COMMIT_EVERY {
            self.commit_timed()?;
        }
        Ok(())
    }
}
