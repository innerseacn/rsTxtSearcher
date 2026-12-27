//! 票 #55: a settings save that restarts the service must not hang the caller,
//! and the replacement service must be able to take the index writer lock.
//! 票 #54: the progress chain must keep reporting across that restart.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::Registry;
use rstxt_core::schema;
use rstxt_service::config::Config;
use rstxt_service::scanner::{ScanProgress, Scanner};
use rstxt_service::service::{Service, ServiceStatus};

fn world(tag: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("rstxt-restart-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    base
}

fn write_files(root: &PathBuf, count: usize) {
    fs::create_dir_all(root).unwrap();
    for i in 0..count {
        fs::write(
            root.join(format!("f{i}.txt")),
            format!("测试正文 第{i}段 内容"),
        )
        .unwrap();
    }
}

/// The cancel point has to cut the walk short *and* leave the registry alone:
/// `seen` is incomplete after a cancel, so running the deletion sweep would
/// delete every row the cancelled walk did not reach.
#[test]
fn cancelled_scan_stops_early_and_keeps_registry_rows() {
    let base = world("cancel");
    let root = base.join("root");
    write_files(&root, 50);

    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let index = schema::open_index_or_create(&base.join("index")).unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let registry = Registry::open(&base.join("meta.db")).unwrap();
    let mut scanner = Scanner::new(registry, indexer, cfg, base.join("logs/scan-failures.log"));

    let full = scanner.scan(std::slice::from_ref(&root), |_| {}).unwrap();
    assert!(full.done, "the first scan is a normal, complete one");
    let registered = scanner.registry().list().unwrap().len();
    assert_eq!(registered, 50);
    // A deleted file must survive a cancelled pass: `seen` is incomplete, so
    // the deletion sweep is skipped until the next complete scan (#345).
    fs::remove_file(root.join("f49.txt")).unwrap();

    // Cancel on the first progress tick, i.e. right after the walk starts.
    let stop = AtomicBool::new(false);
    let ticks: Arc<Mutex<Vec<(u64, bool)>>> = Arc::new(Mutex::new(Vec::new()));
    let log = ticks.clone();
    let partial = scanner
        .scan_cancellable(std::slice::from_ref(&root), &stop, |p| {
            log.lock().unwrap().push((p.files_seen, p.done));
            stop.store(true, Ordering::SeqCst);
        })
        .unwrap();

    assert!(
        !partial.done,
        "a cancelled scan must not report done: the UI hides the progress bar on done"
    );
    assert!(
        partial.cancelled,
        "#345: a cancelled pass reports cancelled so the UI shows the cancelled hint"
    );
    assert!(
        partial.files_seen < 50,
        "the cancel point must cut the walk short, saw {} of 50 files",
        partial.files_seen
    );
    assert_eq!(
        scanner.registry().list().unwrap().len(),
        registered,
        "a cancelled scan must not sweep deletions from an incomplete walk"
    );
    assert!(
        scanner.registry().list().unwrap().iter().any(|r| r.path.ends_with("f49.txt")),
        "the deleted file's row stays until a complete scan cleans it"
    );
    assert!(
        !ticks.lock().unwrap().is_empty(),
        "the cancelled scan still reports progress"
    );
    assert!(partial.cancellable, "#348: scan_cancellable reports cancellable");

    drop(scanner);
    let _ = fs::remove_dir_all(&base);
}

/// Dropping the service while a scan is running (what the settings save does)
/// must return promptly — the cancel flag ends the walk, so the caller is not
/// stuck behind the remaining files — and must release the index writer lock
/// so the replacement service can start right away.
#[test]
fn shutdown_during_a_running_scan_returns_promptly_and_frees_the_writer() {
    let base = world("shutdown");
    let root = base.join("root");
    write_files(&root, 600);

    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let ticks: Arc<Mutex<Vec<ScanProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let log = ticks.clone();
    let service = Service::start_in(cfg, vec![root], &base, move |p| {
        log.lock().unwrap().push(p.clone())
    })
    .expect("start");

    // `start_in` scans synchronously-flagged: the initial scan is in flight.
    assert!(
        matches!(service.status(), ServiceStatus::Scanning(_)),
        "the initial scan must be visible as Scanning"
    );

    let started = Instant::now();
    service.stop();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(10),
        "stop() took {elapsed:?} — it must not wait for the whole scan"
    );
    let seen = ticks
        .lock()
        .unwrap()
        .iter()
        .map(|p| p.files_seen)
        .max()
        .unwrap_or(0);
    assert!(
        seen < 600,
        "the cancel flag should have cut the scan short, but it saw {seen} files"
    );

    // The writer lock is taken in `Indexer::new`, so a replacement service
    // starting here proves the old one let go of it.
    let replacement = Service::start_in(Config::default(), vec![], &base, |_| {})
        .expect("replacement service starts right after the restart");
    assert!(replacement.wait_idle(Duration::from_secs(10)));
    drop(replacement);

    let _ = fs::remove_dir_all(&base);
}

/// 票 #54: progress has to keep flowing — a completed scan reports `done`
/// with its indexed count, and a rescan after new files reports again.
#[test]
fn progress_reports_done_and_counts_across_a_rescan() {
    let base = world("progress");
    let root = base.join("root");
    write_files(&root, 3);

    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let ticks: Arc<Mutex<Vec<ScanProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let log = ticks.clone();
    let service = Service::start_in(cfg, vec![root.clone()], &base, move |p| {
        log.lock().unwrap().push(p.clone())
    })
    .expect("start");

    assert!(service.wait_idle(Duration::from_secs(30)), "initial scan");
    assert!(
        ticks
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.done && p.files_indexed == 3),
        "the initial scan must report done with 3 indexed files: {:?}",
        ticks.lock().unwrap()
    );
    assert!(
        matches!(service.status(), ServiceStatus::Watching),
        "after the scan the service watches, it does not sit in Scanning"
    );

    // two more files arrive; the ones already indexed are skipped
    for i in 3..5 {
        fs::write(
            root.join(format!("f{i}.txt")),
            format!("测试正文 第{i}段 内容"),
        )
        .unwrap();
    }
    assert!(service.scan_now(), "scan_now starts a fresh scan");
    assert!(service.wait_idle(Duration::from_secs(30)), "rescan");
    assert!(
        ticks
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.done && p.files_indexed == 2),
        "the rescan must report done with 2 newly indexed files: {:?}",
        ticks.lock().unwrap()
    );

    drop(service);
    let _ = fs::remove_dir_all(&base);
}

/// #345: `cancel_scan` stops only the current round, never the watcher or
/// scheduler, and resets its flag for the next round. It also never takes the
/// scanner mutex, so it returns while the scan thread owns it.
#[test]
fn cancel_scan_ends_only_the_current_round_and_next_scan_completes() {
    let base = world("cancel-round");
    let root = base.join("root");
    write_files(&root, 2000);

    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let ticks: Arc<Mutex<Vec<ScanProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let log = ticks.clone();
    let service = Service::start_in(cfg, vec![root.clone()], &base, move |p| {
        log.lock().unwrap().push(p.clone());
    })
    .expect("start");

    assert!(
        matches!(service.status(), ServiceStatus::Scanning(_)),
        "initial scan is in flight"
    );
    let started = Instant::now();
    assert!(service.cancel_scan(), "a running scan must be cancellable");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "cancel_scan must not wait for the scanner mutex"
    );
    assert!(
        service.wait_idle(Duration::from_secs(15)),
        "cancelled scan ends promptly"
    );
    let seen = ticks
        .lock()
        .unwrap()
        .iter()
        .map(|p| p.files_seen)
        .max()
        .unwrap_or(0);
    assert!(seen < 2000, "cancel cut the walk short, saw {seen} of 2000");
    assert!(
        ticks.lock().unwrap().iter().any(|p| p.cancelled && !p.done),
        "terminal progress reports cancelled: {:?}",
        ticks.lock().unwrap()
    );
    assert!(
        ticks.lock().unwrap().iter().all(|p| p.cancellable),
        "#348: every scan progress tick is cancellable, so the UI can show the button"
    );
    assert!(!service.cancel_scan(), "no scan in flight now");
    assert!(
        matches!(service.status(), ServiceStatus::Watching),
        "watcher survives a cancelled round"
    );

    // Next round must be unaffected by the per-round cancel flag: it finishes
    // the remaining files and reports done.
    ticks.lock().unwrap().clear();
    assert!(service.scan_now(), "next scan starts");
    assert!(service.wait_idle(Duration::from_secs(30)), "next scan completes");
    assert!(
        ticks
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.done && !p.cancelled),
        "the next round is a complete scan, not cancelled"
    );
    assert_eq!(
        rstxt_core::registry::Registry::open(&base.join("meta.db"))
            .unwrap()
            .list()
            .unwrap()
            .len(),
        2000,
        "all files are indexed after the continued round"
    );

    drop(service);
    let _ = fs::remove_dir_all(&base);
}
