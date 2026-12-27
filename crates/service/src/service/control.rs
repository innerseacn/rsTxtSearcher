//! Service control: status, watching toggle, scan trigger, stop and shutdown.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use crate::scanner::{ScanProgress, Scanner};
use crate::watcher::Watcher;

use super::start::{run_scan, watch_targets_for};
use super::{LocalIndex, Service, ServiceError, ServiceStatus, SCAN_CANCEL_GRACE};

impl Service {
    /// Trigger a full scan on a background thread; coalesces (returns false)
    /// when one is already running.
    pub fn scan_now(&self) -> bool {
        self.spawn_scan()
    }

    /// #345: cancel only the current scan round (global + in-place libraries),
    /// keeping whatever was already committed. Never takes the scanner mutex
    /// (held for the whole round by the scan thread), so it returns at once;
    /// returns false when no scan is running. Watcher/scheduler are untouched.
    pub fn cancel_scan(&self) -> bool {
        if !self.scanning.load(Ordering::SeqCst) {
            return false;
        }
        self.scan_cancel.store(true, Ordering::SeqCst);
        true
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

    /// Non-blocking handle to the scanner: `None` while a scan owns it.
    pub(super) fn scanner_try(&self) -> Option<MutexGuard<'_, Scanner>> {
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

    /// #348: clear the status slot before a cancellable scan round starts, so
    /// stale non-cancellable progress from a plugin re-extract is never exposed.
    pub(super) fn reset_progress(slot: &Mutex<Option<ScanProgress>>) {
        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(ScanProgress::default());
    }

    pub(super) fn spawn_scan(&self) -> bool {
        if self.scanning.swap(true, Ordering::SeqCst) {
            return false; // coalesce with the running scan
        }
        // #345: this round owns `scan_cancel`; clear any latch left by a
        // previous cancel/shutdown before the scan thread starts.
        self.scan_cancel.store(false, Ordering::SeqCst);
        // #348: a plugin re-extract may have left non-cancellable progress in
        // the status slot; a fresh scan round is always cancellable.
        Self::reset_progress(&self.last_progress);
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
                let scan_cancel = self.scan_cancel.clone();
                move || {
                    run_scan(
                        &scanner,
                        &roots,
                        &locals,
                        &scanning,
                        &progress,
                        &cb,
                        &stop,
                        &scan_cancel,
                    )
                }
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
    pub(super) fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // #345: a running scan polls `stop || scan_cancel` through one fused
        // flag, so latching here guarantees shutdown wins even if a scheduler
        // job races the stop flag.
        self.scan_cancel.store(true, Ordering::SeqCst);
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
