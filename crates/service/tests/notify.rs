//! Step 4 verify (PLAN:131): add/modify/delete a file, wait for the notify
//! event, confirm the search results update. Plus scheduler timing.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::Registry;
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, SearchOptions};
use rstxt_service::config::Config;
use rstxt_service::scheduler::Scheduler;
use rstxt_service::scanner::Scanner;
use rstxt_service::watcher::Watcher;
use tantivy::Index;

struct World {
    root: PathBuf,
    reader: tantivy::IndexReader,
    scanner: Arc<Mutex<Scanner>>,
}

fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("rstxt-watch-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let registry = Registry::open(&root.join("meta.db")).unwrap();
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let scanner = Scanner::new(
        registry,
        indexer,
        Config::default(),
        root.join("logs").join("scan-failures.log"),
    );
    World {
        root,
        reader,
        scanner: Arc::new(Mutex::new(scanner)),
    }
}

impl World {
    fn watch_log(&self) -> PathBuf {
        self.root.join("logs").join("watcher.log")
    }
    fn hits(&self, query: &str) -> Vec<String> {
        self.reader.reload().unwrap();
        let hits = search(&self.reader, query, &SearchOptions::default()).unwrap();
        hits.iter().map(|h| h.path.clone()).collect()
    }

    /// Poll until `query` matches (present) or stops matching (!present).
    fn wait_for(&self, query: &str, present: bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if !self.hits(query).is_empty() == present {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }
}

#[test]
fn notify_add_modify_delete_updates_search_results() {
    let w = world("plan131");
    let roots = vec![w.root.clone()];
    let watcher =
        Watcher::start(&roots, w.scanner.clone(), &w.watch_log()).expect("start watcher");
    let file = w.root.join("juice.txt");

    // add
    fs::write(&file, "苹果香蕉汁配方").unwrap();
    assert!(
        w.wait_for("苹果香蕉", true),
        "created file must become searchable (PLAN:131 add)"
    );

    // modify (size change guarantees change detection)
    fs::write(&file, "苹果香蕉汁配方 冰镇更好喝哦").unwrap();
    assert!(
        w.wait_for("冰镇", true),
        "modified content must become searchable (PLAN:131 modify)"
    );

    // delete
    fs::remove_file(&file).unwrap();
    assert!(
        w.wait_for("苹果香蕉", false),
        "deleted file must leave the index (PLAN:131 delete)"
    );

    watcher.stop();
}

#[test]
fn renamed_file_moves_between_paths() {
    let w = world("rename");
    let roots = vec![w.root.clone()];
    let watcher =
        Watcher::start(&roots, w.scanner.clone(), &w.watch_log()).expect("start watcher");
    let old = w.root.join("before.txt");
    let new = w.root.join("after.txt");

    fs::write(&old, "重命名测试内容独特词").unwrap();
    assert!(w.wait_for("重命名", true), "created before rename");

    fs::rename(&old, &new).unwrap();
    assert!(w.wait_for("重命名", true), "content still searchable after rename");

    // old path must be gone: registered set contains after.txt only
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let reg = w.scanner.lock().unwrap().registry().list().unwrap();
        let paths: Vec<_> = reg.iter().map(|r| r.path.clone()).collect();
        let old_present = paths.iter().any(|p| p.ends_with("before.txt"));
        let new_present = paths.iter().any(|p| p.ends_with("after.txt"));
        if !old_present && new_present {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "rename must settle: paths={paths:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    watcher.stop();
}

#[test]
fn scheduler_fires_periodically_and_stops() {
    let counter = Arc::new(AtomicU64::new(0));
    let c = counter.clone();
    let sched = Scheduler::start(Duration::from_millis(120), move || {
        c.fetch_add(1, Ordering::SeqCst);
    });

    std::thread::sleep(Duration::from_millis(500));
    let during = counter.load(Ordering::SeqCst);
    assert!(during >= 2, "job should fire at least twice in ~500ms, got {during}");

    sched.stop();
    let after_stop = counter.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        counter.load(Ordering::SeqCst),
        after_stop,
        "no firing after stop"
    );
}

/// Regression: a root the watcher cannot resolve (path gone, or an unreadable
/// `d---------` parent — the exact shape that aborted the app at startup with
/// `io: No path was found. about [...]`) must be skipped + logged, never fail
/// `Watcher::start`. The healthy sibling root keeps working.
#[cfg(unix)]
#[test]
fn unwatchable_root_is_skipped_and_logged_not_fatal() {
    let w = world("bad-root");
    // A path the watcher cannot resolve (parent gone / no permission) makes
    // notify answer `No path was found. about [...]` — the exact error that
    // used to abort the app at startup.
    let missing = w.root.join("gone");
    let roots = vec![missing.clone(), w.root.clone()];
    let watcher = Watcher::start(&roots, w.scanner.clone(), &w.watch_log())
        .expect("one unwatchable root must not fail the watcher");

    // healthy root still delivers events after the skipped one
    fs::write(w.root.join("ok.txt"), "跳过坏根之后好根仍收到通知").unwrap();
    assert!(
        w.wait_for("通知", true),
        "healthy root must still be watched"
    );
    watcher.stop();

    let logged = fs::read_to_string(w.watch_log()).unwrap_or_default();
    assert!(
        logged.contains("gone") && logged.contains("No path was found"),
        "unwatchable root must be recorded in watcher.log, got: {logged:?}"
    );
}
