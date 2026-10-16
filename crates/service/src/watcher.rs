//! notify watcher: recursive root watches, 500ms per-path debounce,
//! events funnelled into the idempotent `Scanner::update_if_changed` /
//! `remove_file` single points. Events arriving during a full scan queue
//! up and are drained afterwards (idempotence makes the race safe).

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::{EventKind, ModifyKind, RenameMode};
use notify::{RecommendedWatcher, RecursiveMode};
use notify::Watcher as _;

use crate::scanner::Scanner;

const DEBOUNCE: Duration = Duration::from_millis(500);
const TICK: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Update,
    Remove,
}

struct Pending {
    action: Action,
    touched: Instant,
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
    pub fn start(
        roots: &[PathBuf],
        scanner: Arc<Mutex<Scanner>>,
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
            .spawn(move || run(rx, scanner, flag))
            .expect("spawn watcher thread");

        Ok(Watcher {
            stop,
            handle: Some(handle),
            _watcher: watcher,
        })
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Best-effort: record an unwatchable root in `<data dir>/logs/watcher.log`
/// (one line per failure, unix timestamp like `paths::log_fallback`), and echo
/// it to stderr for dev builds. A logging failure must never affect startup.
fn log_watch_failure(watch_log: &Path, root: &Path, err: &notify::Error) {
    eprintln!("rstxt: cannot watch {}: {err} (skipped)", root.display());
    if let Some(dir) = watch_log.parent() {
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[{now}] cannot watch {}: {err} (skipped)\n", root.display());
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(watch_log)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

fn classify(kind: &EventKind) -> Option<Action> {
    match kind {
        EventKind::Remove(_) => Some(Action::Remove),
        EventKind::Create(_) | EventKind::Modify(_) => Some(Action::Update),
        _ => None,
    }
}

fn run(
    rx: std::sync::mpsc::Receiver<notify::Result<notify::Event>>,
    scanner: Arc<Mutex<Scanner>>,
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
            // try_lock: never block behind a running full scan — pending
            // stays queued and drains on a later tick (idempotent anyway)
            let Ok(mut guard) = scanner.try_lock() else {
                continue;
            };
            for path in due {
                if let Some(p) = pending.remove(&path) {
                    match p.action {
                        Action::Update => {
                            let _ = guard.update_if_changed(&path);
                        }
                        Action::Remove => {
                            let _ = guard.remove_file(&path);
                        }
                    }
                }
            }
            let _ = guard.commit();
        }
    }
}
