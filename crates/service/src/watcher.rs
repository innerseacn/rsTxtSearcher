//! notify watcher: recursive root watches, 500ms per-path debounce,
//! events funnelled into the idempotent `Scanner::update_if_changed` /
//! `remove_file` single points. Events arriving during a full scan queue
//! up and are drained afterwards (idempotence makes the race safe).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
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
    pub fn start(roots: &[PathBuf], scanner: Arc<Mutex<Scanner>>) -> notify::Result<Watcher> {
        let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
        let mut watcher = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        })?;
        for root in roots {
            watcher.watch(root, RecursiveMode::Recursive)?;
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

fn classify(kind: &EventKind) -> Option<Action> {
    match kind {
        EventKind::Remove(_) => Some(Action::Remove),
        EventKind::Create(_) | EventKind::Modify(_) => Some(Action::Update),
        _ => None,
    }
}

fn lock<'a>(scanner: &'a Arc<Mutex<Scanner>>) -> std::sync::MutexGuard<'a, Scanner> {
    scanner.lock().unwrap_or_else(PoisonError::into_inner)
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
            let mut guard = lock(&scanner);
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

    // flush what is still pending at shutdown (bounded by DEBOUNCE)
    if !pending.is_empty() {
        let mut guard = lock(&scanner);
        for (path, p) in pending {
            match p.action {
                Action::Update => {
                    let _ = guard.update_if_changed(&path);
                }
                Action::Remove => {
                    let _ = guard.remove_file(&path);
                }
            }
        }
        let _ = guard.commit();
    }
}
