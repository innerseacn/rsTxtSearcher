//! Step 4 e2e: config.toml -> Service::start_in -> initial scan -> search
//! via an independent index handle -> scan_now after change -> stop ->
//! registry assertions on disk -> restart (reopen branch).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rstxt_core::registry::Registry;
use rstxt_core::search::{search, SearchOptions};
use rstxt_service::config::{self, Config, ScanInterval};
use rstxt_service::scanner::ScanProgress;
use rstxt_service::service::{Service, ServiceStatus};
use tantivy::Index;

struct World {
    root: PathBuf,
    data: PathBuf,
}

fn world(tag: &str) -> World {
    let base = std::env::temp_dir().join(format!("rstxt-svc-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("root");
    let data = base.join("data");
    fs::create_dir_all(&root).unwrap();
    World { root, data }
}

fn external_hits(data: &Path, query: &str) -> Vec<String> {
    let index = Index::open_in_dir(data.join("index")).expect("open index dir");
    rstxt_core::schema::register_tokenizers(&index); // per-handle registry
    let reader = index.reader().unwrap();
    reader.reload().unwrap();
    let hits = search(&reader, query, &SearchOptions::default()).unwrap();
    hits.iter().map(|h| h.path.clone()).collect()
}

#[test]
fn service_e2e_lifecycle() {
    let w = world("e2e");
    fs::write(w.root.join("hello.txt"), "服务集成验证词 甲").unwrap();
    fs::write(w.root.join("second.txt"), "另一个文件内容 乙").unwrap();

    // config.toml round-trip -> roots come from the file
    let cfg = Config {
        include_roots: vec![w.root.clone()],
        scan_interval: ScanInterval::OneHour,
        ..Default::default()
    };
    let cfg_path = w.data.join("config.toml");
    config::save(&cfg, &cfg_path).unwrap();
    let loaded = config::load(&cfg_path).unwrap();
    assert_eq!(loaded.include_roots, vec![w.root.clone()]);

    let progress_log: Arc<Mutex<Vec<ScanProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let log = progress_log.clone();
    let service = Service::start_in(
        loaded.clone(),
        loaded.include_roots.clone(),
        &w.data,
        move |p| log.lock().unwrap().push(p.clone()),
    )
    .expect("service start");

    // flag flips synchronously: first status is either mid-scan or already
    // done (tiny dir), but never Idle
    assert!(
        !matches!(service.status(), ServiceStatus::Idle),
        "roots configured -> not Idle"
    );
    assert!(service.wait_idle(Duration::from_secs(10)), "initial scan finishes");

    {
        let log = progress_log.lock().unwrap();
        let final_p = log.last().expect("progress emitted");
        assert!(final_p.done, "final progress marked done");
        assert_eq!(final_p.files_indexed, 2, "both files indexed");
    }

    // independent handle proves disk persistence
    let hits = external_hits(&w.data, "服务集成验证词");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].ends_with("hello.txt"));

    // modify + explicit scan_now
    fs::write(w.root.join("hello.txt"), "服务集成验证词 变更后新增内容 丙").unwrap();
    assert!(service.scan_now(), "scan_now starts when idle");
    assert!(service.wait_idle(Duration::from_secs(10)), "scan_now finishes");
    let hits = external_hits(&w.data, "变更后新增内容");
    assert_eq!(hits.len(), 1, "updated content visible after scan_now");

    // delete + explicit scan_now
    fs::remove_file(w.root.join("second.txt")).unwrap();
    assert!(service.scan_now(), "second scan_now starts");
    assert!(service.wait_idle(Duration::from_secs(10)));
    let hits = external_hits(&w.data, "另一个文件内容");
    assert!(hits.is_empty(), "deleted file leaves the index");

    // clean stop, then assert registry on disk with a single connection
    service.stop();
    let reg = Registry::open(&w.data.join("meta.db")).unwrap();
    let rows = reg.list().unwrap();
    assert_eq!(rows.len(), 1, "only hello.txt remains: {:?}", rows);
    assert!(rows[0].path.ends_with("hello.txt"));

    // restart: open_or_create_index takes the reopen branch
    let service2 = Service::start_in(loaded.clone(), loaded.include_roots.clone(), &w.data, |_| {})
        .expect("restart");
    assert!(service2.wait_idle(Duration::from_secs(10)));
    let hits = external_hits(&w.data, "服务集成验证词");
    assert_eq!(hits.len(), 1, "reopen keeps content searchable");
    service2.stop();
}

#[test]
fn empty_roots_service_is_idle_and_stoppable() {
    let w = world("noroots");
    let service = Service::start_in(Config::default(), vec![], &w.data, |_| {}).expect("start");
    assert!(service.wait_idle(Duration::from_secs(5)));
    assert_eq!(service.status(), ServiceStatus::Idle);
    service.stop();
}

#[test]
fn stale_schema_is_rebuilt_on_start() {
    let w = world("stale");
    fs::write(w.root.join("hello.txt"), "旧schema重建词 丁").unwrap();

    // An index left behind by an older build: a stale field layout in the data dir.
    let stale = {
        let mut b = tantivy::schema::Schema::builder();
        b.add_text_field("path", tantivy::schema::STRING | tantivy::schema::STORED);
        b.build()
    };
    fs::create_dir_all(w.data.join("index")).unwrap();
    Index::create_in_dir(w.data.join("index"), stale).unwrap();

    let cfg = Config {
        include_roots: vec![w.root.clone()],
        scan_interval: ScanInterval::OneHour,
        ..Default::default()
    };
    let service = Service::start_in(cfg.clone(), cfg.include_roots.clone(), &w.data, |_| {})
        .expect("start with stale index");
    assert!(service.wait_idle(Duration::from_secs(10)));

    // pre-flight wiped it; open created a current-schema index; the startup
    // scan repopulated it from scratch
    let index = Index::open_in_dir(w.data.join("index")).expect("rebuilt index");
    assert!(index.schema().get_field("shard").is_ok(), "rebuilt with the current schema");
    drop(index);
    let hits = external_hits(&w.data, "旧schema重建词");
    assert_eq!(hits.len(), 1, "startup scan repopulated the fresh index");
    service.stop();
}

/// Regression: one configured root the watcher cannot resolve (deleted dir, or
/// a parent the process may not read) used to fail `Service::start_in` —
/// Tauri's setup hook then aborted with
/// `Failed to setup app: ... io: No path was found. about [...]` and the app
/// never opened. The service must start, index the healthy roots, and record
/// the bad one in `logs/watcher.log`.
#[test]
fn unwatchable_scan_root_does_not_block_service_start() {
    let w = world("bad-root");
    // A configured root that no longer resolves — this is what made the whole
    // app refuse to open. #221: keep it a *sibling* of the healthy root, since
    // a nested pair is now rejected by the config-time invariant before any
    // watcher is installed.
    let gone = w.root.parent().unwrap().join("gone");
    fs::write(w.root.join("hello.txt"), "坏根启动回归词").unwrap();

    let cfg = Config {
        include_roots: vec![gone.clone(), w.root.clone()],
        ..Default::default()
    };
    let service = Service::start_in(cfg.clone(), cfg.include_roots.clone(), &w.data, |_| {})
        .expect("an unwatchable root must not keep the service from starting");
    assert!(
        service.wait_idle(Duration::from_secs(10)),
        "initial scan finishes despite the bad root"
    );

    let hits = external_hits(&w.data, "回归词");
    assert_eq!(hits.len(), 1, "healthy root still indexed");
    service.stop();

    let logged = fs::read_to_string(w.data.join("logs").join("watcher.log")).unwrap_or_default();
    // notify reports a platform-specific reason: FSEvents says "No path was
    // found", while Windows says the path is neither a file nor a directory.
    let reason = if cfg!(windows) {
        "neither a file nor a directory"
    } else {
        "No path was found"
    };
    assert!(
        logged.contains("gone") && logged.contains(reason),
        "the bad root is recorded in watcher.log, got: {logged:?}"
    );
}
