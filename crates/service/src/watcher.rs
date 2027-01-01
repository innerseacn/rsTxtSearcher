//! notify watcher: recursive root watches, 500ms per-path debounce,
//! events funnelled into the idempotent `Scanner::update_if_changed` /
//! `remove_file` single points. Events arriving during a full scan queue
//! up and are drained afterwards (idempotence makes the race safe).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::{EventKind, ModifyKind, RenameMode};
use notify::{RecommendedWatcher, RecursiveMode};
use notify::Watcher as _;
use rstxt_core::rootset;

use crate::scanner::Scanner;

const DEBOUNCE: Duration = Duration::from_millis(500);
const TICK: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Update,
    Remove,
}

#[derive(Clone, Copy)]
struct Pending {
    action: Action,
    touched: Instant,
}

/// #201 stage 4: one configured in-place root and the scanner that owns its
/// library. `scanner = None` means the root was skipped at build time (read-only
/// / no write permission / path occupied) — events below it are dropped, never
/// redirected to the global library, so a privacy root cannot leak through the
/// watcher even when its own library could not be created.
pub struct WatchTarget {
    pub root: PathBuf,
    /// Every accepted spelling of `root`, computed once by [`WatchTarget::new`].
    /// An event may arrive symlink-resolved and must still be owned by this
    /// library; recomputing per event would `canonicalize` on the debounce path.
    pub spellings: Vec<PathBuf>,
    pub scanner: Option<Arc<Mutex<Scanner>>>,
}

impl WatchTarget {
    /// The only constructor: caches the spellings so routing is pure path
    /// algebra (#251 / #257).
    pub fn new(root: PathBuf, scanner: Option<Arc<Mutex<Scanner>>>) -> Self {
        let spellings = rootset::spellings(&root);
        Self {
            root,
            spellings,
            scanner,
        }
    }
}

/// Which configured in-place root owns `path` (longest matching root wins —
/// the same [`rstxt_core::library_set::owner`] rule the read surfaces use).
/// `None` means the global library. Every spelling of each root is checked, so
/// a symlink-resolved notify event cannot misroute.
fn target_index(path: &Path, locals: &[WatchTarget]) -> Option<usize> {
    rstxt_core::library_set::owner(
        path,
        locals
            .iter()
            .map(|t| (t.root.as_path(), t.spellings.as_slice())),
    )
}

pub struct Watcher {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    // kept alive: dropping it closes the notify channel and ends the thread
    _watcher: RecommendedWatcher,
}

impl Watcher {
    /// Start watching every root. A root that cannot be watched (missing,
    /// permission denied, unmounted) is **skipped and logged** to `watch_log`
    /// instead of failing: one bad root must never keep the whole app from
    /// starting (a `d---------` parent dir used to abort Tauri's setup hook
    /// with `io: No path was found. about [...]`).
    /// Global-only watcher (no in-place libraries). Kept for the existing
    /// notify integration tests and for services with no `local_index_roots`.
    pub fn start(
        roots: &[PathBuf],
        scanner: Arc<Mutex<Scanner>>,
        watch_log: &Path,
    ) -> notify::Result<Watcher> {
        Self::start_routed(roots, scanner, Vec::new(), watch_log)
    }

    /// #201 stage 4: watch every root but route each event to the library that
    /// owns its path — a local root's own in-place scanner, the global scanner
    /// otherwise. A skipped local root has no scanner and its events are
    /// dropped rather than leaked into the global library.
    pub fn start_routed(
        roots: &[PathBuf],
        scanner: Arc<Mutex<Scanner>>,
        local_targets: Vec<WatchTarget>,
        watch_log: &Path,
    ) -> notify::Result<Watcher> {
        let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
        let mut watcher = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        })?;
        for root in roots {
            if let Err(e) = watcher.watch(root, RecursiveMode::Recursive) {
                log_watch_failure(watch_log, root, &e);
            }
        }

        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = thread::Builder::new()
            .name("rstxt-watcher".into())
            .spawn(move || run(rx, scanner, local_targets, flag))
            .expect("spawn watcher thread");

        Ok(Watcher {
            stop,
            handle: Some(handle),
            _watcher: watcher,
        })
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Best-effort: record an unwatchable root in `<data dir>/logs/watcher.log`
/// (one line per failure, unix timestamp like `paths::log_fallback`), and echo
/// it to stderr for dev builds. A logging failure must never affect startup.
fn log_watch_failure(watch_log: &Path, root: &Path, err: &notify::Error) {
    eprintln!("rstxt: cannot watch {}: {err} (skipped)", root.display());
    rstxt_core::paths::append_log_line(
        watch_log,
        &format!("cannot watch {}: {err} (skipped)", root.display()),
    );
}

fn classify(kind: &EventKind) -> Option<Action> {
    match kind {
        EventKind::Remove(_) => Some(Action::Remove),
        EventKind::Create(_) | EventKind::Modify(_) => Some(Action::Update),
        _ => None,
    }
}

/// Drain one bucket of due events into its owning scanner.
///
/// `scanner = None` means the owning local root was skipped at build time
/// (read-only / failed-build, a permanent state). Its events are dropped:
/// every path is removed from `pending` so it cannot be re-queued and retried
/// on every later debounce tick (permanent retention + CPU spin), and is
/// never redirected to the global scanner (privacy).
///
/// A held `try_lock`, by contrast, is a *transient* state: the events stay in
/// `pending` and drain on a later tick once the full scan releases the lock.
/// The two cases must not share the same early-return semantics.
fn drain_bucket(
    bucket: &[PathBuf],
    scanner: Option<&Arc<Mutex<Scanner>>>,
    pending: &mut HashMap<PathBuf, Pending>,
) {
    let Some(scanner) = scanner else {
        // skipped (read-only / failed-build) local root: drop its events,
        // never redirect to the global library (privacy) and never leave them
        // in `pending` to be re-dequeued every tick.
        for path in bucket {
            pending.remove(path);
        }
        return;
    };
    // try_lock: never block behind a running full scan — pending stays queued
    // and drains on a later tick (idempotent anyway)
    let Ok(mut guard) = scanner.try_lock() else {
        return;
    };
    let mut drained: Vec<(PathBuf, Pending)> = Vec::new();
    let mut failed: Vec<PathBuf> = Vec::new();
    for path in bucket {
        if let Some(p) = pending.remove(path) {
            let result = match p.action {
                Action::Update => guard.update_if_changed(path).map(|_| ()),
                Action::Remove => guard.remove_file(path).map(|_| ()),
            };
            if let Err(err) = result {
                eprintln!("rstxt: watcher event failed for {}: {err}", path.display());
                failed.push(path.clone());
            }
            drained.push((path.clone(), p));
        }
    }
    let commit_ok = match guard.commit() {
        Ok(()) => true,
        Err(err) => {
            eprintln!("rstxt: watcher commit failed: {err}");
            false
        }
    };
    requeue_failed(drained, &failed, commit_ok, Instant::now(), pending);
}

/// Re-queue events whose single-file update/removal or the batch commit failed.
/// Transient Windows IO / registry / index errors must not drop an event forever
/// (the next full scan can be 30 minutes away); `update_if_changed` and
/// `remove_file` are idempotent, so a later debounce tick can safely retry.
fn requeue_failed(
    drained: Vec<(PathBuf, Pending)>,
    failed: &[PathBuf],
    commit_ok: bool,
    now: Instant,
    pending: &mut HashMap<PathBuf, Pending>,
) {
    for (path, p) in drained {
        if !commit_ok || failed.contains(&path) {
            pending.insert(
                path,
                Pending {
                    action: p.action,
                    touched: now,
                },
            );
        }
    }
}

fn run(
    rx: std::sync::mpsc::Receiver<notify::Result<notify::Event>>,
    scanner: Arc<Mutex<Scanner>>,
    local_targets: Vec<WatchTarget>,
    stop: Arc<AtomicBool>,
) {
    let mut pending: HashMap<PathBuf, Pending> = HashMap::new();

    loop {
        match rx.recv_timeout(TICK) {
            Ok(Ok(event)) => {
                let now = Instant::now();
                let both_rename = matches!(
                    event.kind,
                    EventKind::Modify(ModifyKind::Name(RenameMode::Both))
                ) && event.paths.len() >= 2;
                if both_rename {
                    // paths[0] = from, paths[1] = to
                    pending.insert(
                        event.paths[0].clone(),
                        Pending {
                            action: Action::Remove,
                            touched: now,
                        },
                    );
                    pending.insert(
                        event.paths[1].clone(),
                        Pending {
                            action: Action::Update,
                            touched: now,
                        },
                    );
                } else if let Some(action) = classify(&event.kind) {
                    for path in &event.paths {
                        pending.insert(
                            path.clone(),
                            Pending {
                                action,
                                touched: now,
                            },
                        );
                    }
                }
            }
            Ok(Err(_)) => {} // notify-level error: ignore, next event comes
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if stop.load(Ordering::SeqCst) {
            // #99: switching watching off stops here — `pending` (the 500ms
            // debounce queue) dies with this stack frame, so no event captured
            // before the stop lands after it. The off window is closed by the
            // periodic/manual/startup scans instead.
            break;
        }

        // drain everything whose quiet period elapsed
        let now = Instant::now();
        let due: Vec<PathBuf> = pending
            .iter()
            .filter(|(_, p)| now.duration_since(p.touched) >= DEBOUNCE)
            .map(|(k, _)| k.clone())
            .collect();
        if !due.is_empty() {
            // #201 stage 4: bucket each event by the library that owns its
            // path, so a local root's create/modify/delete lands in that
            // root's in-place library — never the global one. Index 0 is the
            // global scanner, 1.. are `local_targets` (longest-root wins).
            let mut buckets: Vec<Vec<PathBuf>> = vec![Vec::new(); local_targets.len() + 1];
            for path in &due {
                let idx = target_index(path, &local_targets).map_or(0, |i| i + 1);
                buckets[idx].push(path.clone());
            }
            for (idx, bucket) in buckets.iter().enumerate() {
                if bucket.is_empty() {
                    continue;
                }
                let target = if idx == 0 {
                    Some(&scanner)
                } else {
                    // a skipped (read-only) local root has no scanner: drop its
                    // events instead of leaking them into the global library
                    local_targets[idx - 1].scanner.as_ref()
                };
                drain_bucket(bucket, target, &mut pending);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(root: &str) -> WatchTarget {
        WatchTarget::new(PathBuf::from(root), None)
    }

    /// #201 stage 4 (coordinator invariant 6) / #257: a symlink-resolved event
    /// path must still be owned by the local library whose root was configured
    /// by the other spelling — otherwise it falls through to the global scanner
    /// and breaks the isolation. Both sides of the alias are asserted so the
    /// parity with `LibrarySet::reader_for` is explicit.
    #[cfg(unix)]
    #[test]
    fn target_index_routes_symlink_resolved_event_to_local_root() {
        let base = std::env::temp_dir().join(format!(
            "rstxt-watch-spell-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("real").join("private");
        std::fs::create_dir_all(&real).unwrap();
        let link_parent = base.join("link");
        std::fs::create_dir_all(&link_parent).unwrap();
        let link = link_parent.join("private");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let locals = vec![WatchTarget::new(link.clone(), None)];
        // notify reports the canonical path; config held the symlink spelling.
        assert_eq!(target_index(&real.join("a.txt"), &locals), Some(0));
        assert_eq!(target_index(&link.join("b.txt"), &locals), Some(0));
        assert_eq!(target_index(&base.join("elsewhere").join("c.txt"), &locals), None);

        // #257: the spelling table is cached at construction. Routing keeps
        // working for the resolved spelling after the alias disappears; a
        // fresh target no longer resolves it.
        std::fs::remove_file(&link).unwrap();
        assert_eq!(
            target_index(&real.join("a.txt"), &locals),
            Some(0),
            "routing reads the cached spellings, not a per-event canonicalize"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// #257: the deeper root may be configured through an alias — its
    /// *resolved* spelling still outranks the parent's configured spelling,
    /// exactly as `owner` does for the reader and the scanner.
    #[cfg(unix)]
    #[test]
    fn target_index_parity_with_reader_tie_break_on_nested_roots() {
        let base = std::env::temp_dir().join(format!(
            "rstxt-watch-nested-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let docs = base.join("docs");
        let private = docs.join("private");
        std::fs::create_dir_all(&private).unwrap();
        let alias = docs.join("alias");
        std::os::unix::fs::symlink(&private, &alias).unwrap();

        let locals = vec![
            target(docs.to_str().unwrap()),
            WatchTarget::new(alias.clone(), None),
        ];
        assert_eq!(
            target_index(&private.join("a.txt"), &locals),
            Some(1),
            "the deeper root owns its resolved spelling even when configured via an alias"
        );
        assert_eq!(target_index(&docs.join("public/a.txt"), &locals), Some(0));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn target_index_routes_by_longest_local_root() {
        let locals = vec![target("/data/docs"), target("/data/docs/private")];
        // nested root wins over its parent
        assert_eq!(target_index(Path::new("/data/docs/private/a.txt"), &locals), Some(1));
        // parent root still owns its own files
        assert_eq!(target_index(Path::new("/data/docs/public/a.txt"), &locals), Some(0));
        // a path merely sharing a string prefix is not "under" the root
        assert_eq!(target_index(Path::new("/data/docscape/a.txt"), &locals), None);
        // outside every local root => global
        assert_eq!(target_index(Path::new("/elsewhere/a.txt"), &locals), None);
    }

    /// #213 blocking: a skipped (read-only / failed-build) local root has no
    /// scanner. Its due events must be removed from `pending`, otherwise the
    /// 500ms debounce tick re-detects them as due and re-queues them forever
    /// (permanent retention + CPU spin). No real notify thread: construct
    /// `pending` + a `scanner=None` local bucket and assert it is drained.
    #[test]
    fn drain_bucket_drops_events_of_skipped_local_root() {
        let now = Instant::now();
        let paths: Vec<PathBuf> = ["/data/private/a.txt", "/data/private/b.txt", "/data/private/c.txt"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let mut pending: HashMap<PathBuf, Pending> = HashMap::new();
        for path in &paths {
            pending.insert(
                path.clone(),
                Pending {
                    action: Action::Update,
                    touched: now,
                },
            );
        }
        assert_eq!(pending.len(), paths.len());

        // scanner = None: a skipped local root whose events must be dropped
        drain_bucket(&paths, None, &mut pending);

        assert!(
            pending.is_empty(),
            "skipped local root's events must be dequeued, not re-queued every tick"
        );
    }

    /// A transient `update_if_changed` / `commit` failure must leave the event
    /// in `pending` for the next debounce tick instead of losing it until the
    /// next full scan (which can be 30 minutes away).
    #[test]
    fn requeue_failed_retries_only_errored_events_when_commit_succeeds() {
        let now = Instant::now();
        let paths: Vec<PathBuf> = ["/data/a.txt", "/data/b.txt", "/data/c.txt"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let drained: Vec<(PathBuf, Pending)> = paths
            .iter()
            .map(|path| {
                (
                    path.clone(),
                    Pending {
                        action: Action::Update,
                        touched: now,
                    },
                )
            })
            .collect();
        let mut pending = HashMap::new();
        for (path, _) in &drained {
            pending.remove(path);
        }

        // commit ok: only the failed path is retried
        requeue_failed(drained.clone(), &[paths[1].clone()], true, now, &mut pending);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending.get(&paths[1]).unwrap().action, Action::Update);
        assert_eq!(pending.get(&paths[1]).unwrap().touched, now);

        // commit failed: the whole bucket must be retried, not just the errored path
        pending.clear();
        requeue_failed(drained, &[paths[1].clone()], false, now, &mut pending);
        assert_eq!(pending.len(), paths.len());
        assert!(pending.values().all(|p| p.touched == now));
    }
}
