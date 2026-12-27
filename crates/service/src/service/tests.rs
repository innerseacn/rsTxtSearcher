use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::scheduler::Scheduler;
use rstxt_core::registry::{FileRecord, FileStatus, Registry, UnsupportedFile};
use rstxt_core::rootset;
use rstxt_core::unindexed::UnindexedGroup;

use crate::config::{self, Config};
use super::*;

/// 票 #55 regression, and the freeze itself: `service_status` runs on the
/// UI thread and used to lock the scanner, which a running scan holds for
/// its whole duration — so adding a large root pinned the window for the
/// length of the scan. Holding the mutex stands in for a running scan,
/// which keeps this deterministic.
#[test]
fn failure_snapshot_answers_while_the_scanner_is_busy() {
    let base = std::env::temp_dir().join(format!("rstxt-svc-failed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let service = Arc::new(Service::start_in(Config::default(), vec![], &base, |_| {}).unwrap());
    assert!(service.wait_idle(Duration::from_secs(5)), "empty-roots scan ends");

    let holder = Arc::clone(&service);
    let held = std::thread::spawn(move || {
        let _busy = holder.scanner.lock().unwrap();
        std::thread::sleep(Duration::from_millis(500));
    });

    let asker = Arc::clone(&service);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let count = asker.failed_count().expect("count");
        let rows = asker.failed_files(10).expect("rows");
        let _ = tx.send((count, rows.len()));
    });
    let answered = rx.recv_timeout(Duration::from_secs(2)).expect(
        "failed_count/failed_files must answer from the cache instead of waiting for the scanner",
    );
    assert_eq!(answered, (0, 0));

    held.join().unwrap();
    assert_eq!(service.failed_count().expect("count"), 0, "refreshed once free");

    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// #173: a batch reparse must never block behind a running scan, and must
/// never take the "empty group" shortcut — it answers Busy explicitly.
#[test]
fn reparse_group_answers_busy_while_the_scanner_is_held() {
    let base = std::env::temp_dir()
        .join(format!("rstxt-svc-reparse-busy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let service =
        Arc::new(Service::start_in(Config::default(), vec![], &base, |_| {}).unwrap());
    assert!(service.wait_idle(Duration::from_secs(5)), "empty-roots scan ends");

    let holder = Arc::clone(&service);
    let held = std::thread::spawn(move || {
        let _busy = holder.scanner.lock().unwrap();
        std::thread::sleep(Duration::from_millis(500));
    });

    let asker = Arc::clone(&service);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = asker.reparse_group(UnindexedGroup::Parse);
        let _ = tx.send(matches!(r, Err(ReparseError::Busy)));
    });
    let was_busy = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("reparse_group must answer Busy instead of waiting for the scanner");
    assert!(was_busy);

    held.join().unwrap();
    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// #201 阶段 1：主库路径逐字节不变；就地库只长在标记的 root 下，且
/// `.rstxt-index/` 里的文件绝不被当语料写进任何库。
#[test]
fn local_index_built_in_place_and_main_library_unchanged() {
    let base = std::env::temp_dir().join(format!("rstxt-svc-local-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("docs");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "privacy text").unwrap();
    let data_dir = base.join("global");

    let cfg = Config {
        include_roots: vec![root.clone()],
        local_index_roots: vec![root.clone()],
        ..Default::default()
    };
    let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
    assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");

    let local_dir = config::local_index_dir(&root);
    assert!(
        local_dir.join("index").join("meta.json").exists(),
        "local Tantivy index created under the root"
    );
    assert!(
        local_dir.join("meta.db").exists(),
        "local failure ledger created under the root"
    );
    assert!(data_dir.join("index").join("meta.json").exists(), "main index unchanged");
    assert!(data_dir.join("meta.db").exists(), "main ledger unchanged");

    assert_eq!(service.local_indexes().len(), 1);
    assert_eq!(service.local_indexes()[0].root, root);
    assert_eq!(service.local_indexes()[0].data_dir, local_dir);

    let rows = service
        .scanner
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .registry()
        .list()
        .unwrap();
    assert!(
        rows.iter().all(|r| !r.path.contains(config::LOCAL_INDEX_DIR_NAME)),
        "in-place index must never become scan corpus: {:?}",
        rows.iter().map(|r| &r.path).collect::<Vec<_>>()
    );

    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// A *missing* Tantivy index (`index/` deleted) paired with an "already
/// indexed" meta.db baseline used to survive every restart (the
/// incremental scan saw no changed files) — leaving the in-place library
/// permanently unsearchable. The startup pre-flight must wipe the stale
/// baseline and log the repair code in the library's own `startup.log`.
/// (#259: this is repair class 1, `no-index-stale-baseline` — not an
/// "empty index", which is the separate 0-docs class.)
#[test]
fn missing_index_with_stale_baseline_rebuilds_on_restart() {
    use rstxt_core::library_set::{LibrarySet, LocalOpenError};
    use rstxt_core::search::{search_with_total_multi, Mode, SearchOptions};

    let base =
        std::env::temp_dir().join(format!("rstxt-svc-stale-rebuild-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("private");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("b.txt"), "隐私关键词内容 beta").unwrap();
    let data_dir = base.join("global");

    let cfg = Config {
        include_roots: vec![root.clone()],
        local_index_roots: vec![root.clone()],
        ..Default::default()
    };
    let service = Service::start_in(cfg.clone(), vec![root.clone()], &data_dir, |_| {}).unwrap();
    assert!(service.wait_idle(Duration::from_secs(10)), "initial scan done");
    drop(service);

    // Lose only Tantivy's index/; meta.db keeps its indexed baseline.
    std::fs::remove_dir_all(config::local_index_dir(&root).join("index")).unwrap();

    let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
    assert!(service.wait_idle(Duration::from_secs(10)), "restart scan done");

    // #259: every repair writes `<code>: <message>` into the wiped dir's
    // own startup.log — the stable code is the machine-readable half.
    let repair_log = std::fs::read_to_string(
        config::local_index_dir(&root).join("logs").join("startup.log"),
    )
    .expect("a repair must be logged in the in-place library's startup.log");
    assert!(
        repair_log.contains("no-index-stale-baseline"),
        "stable repair code missing from startup.log: {repair_log}"
    );

    let main = rstxt_core::schema::open_index_or_create(&data_dir.join("index"))
        .unwrap()
        .reader()
        .unwrap();
    let locals: Vec<_> = service
        .local_indexes()
        .iter()
        .map(|l| {
            (
                l.root.clone(),
                l.index.reader().map_err(|e| LocalOpenError::Failed(e.to_string())),
            )
        })
        .collect();
    let set = LibrarySet::from_parts(main, locals, true).unwrap();
    let opts = SearchOptions {
        mode: Mode::Precise,
        offset: 0,
        limit: 50,
    };
    let (hits, total, _) = search_with_total_multi(&set.all(), "隐私关键词", &opts).unwrap();
    assert!(
        total > 0 && hits.iter().any(|h| h.path.contains("private")),
        "stale pair must self-heal across a restart: total={total} hits={:?}",
        hits.iter().map(|h| &h.path).collect::<Vec<_>>()
    );

    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// #201: a failed local build (here a plain file occupying the index dir,
/// which fails `create_dir_all` on every platform) is skipped with a
/// warning and never falls back to the global library.
#[test]
fn unwritable_local_root_is_skipped_and_main_library_starts() {
    let base =
        std::env::temp_dir().join(format!("rstxt-svc-local-blocked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("blocked");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(config::local_index_dir(&root), "occupied").unwrap();
    let data_dir = base.join("global");

    let cfg = Config {
        include_roots: vec![root.clone()],
        local_index_roots: vec![root.clone()],
        ..Default::default()
    };
    let service = Service::start_in(cfg, vec![root], &data_dir, |_| {}).unwrap();
    assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");

    assert!(
        service.local_indexes().is_empty(),
        "the failed root must be skipped, not routed to the main library"
    );
    assert!(data_dir.join("index").join("meta.json").exists());
    assert!(data_dir.join("meta.db").exists());

    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn start_in_rejects_invalid_local_root_before_creating_anything() {
    let base =
        std::env::temp_dir().join(format!("rstxt-svc-local-invalid-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let data_dir = base.join("global");
    let cfg = Config {
        include_roots: vec![],
        local_index_roots: vec![PathBuf::from("/not/a/scan/root")],
        ..Default::default()
    };
    let err = Service::start_in(cfg, vec![], &data_dir, |_| {})
        .err()
        .expect("invalid config must fail before startup");
    assert!(
        matches!(err, ServiceError::Config(config::ConfigError::InvalidLocalIndexRoots(_))),
        "got {err:?}"
    );
    assert!(!data_dir.exists(), "no directory created on an invalid config");
}

/// #201 stage 2: failure / coverage reports read the main + N in-place
/// registries and de-duplicate by path — a mirrored path is one row, not
/// two, and the two ledgers (#98/#129) stay disjoint.
#[test]
fn failure_reports_merge_across_main_and_local_registries() {
    use rstxt_core::registry::FailReason;

    let base = std::env::temp_dir().join(format!("rstxt-svc-merge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("docs");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "hello").unwrap();
    let data_dir = base.join("global");

    let cfg = Config {
        include_roots: vec![root.clone()],
        local_index_roots: vec![root.clone()],
        ..Default::default()
    };
    let service = Service::start_in(cfg, vec![root], &data_dir, |_| {}).unwrap();
    assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");

    let failed = |path: &str, reason: FailReason| FileRecord {
        path: path.to_string(),
        ext: "bin".into(),
        category: "other".into(),
        mtime_i64: 100,
        size: 10,
        indexed_at: None,
        status: FileStatus::Failed(reason),
        fail_detail: Some(format!("detail-{path}")),
        failed_at: Some(200),
        no_text_layer: false,
    };
    let unsupported = |path: &str, ext: &str| UnsupportedFile {
        ext: ext.to_string(),
        path: path.to_string(),
        size: 10,
        mtime: 100,
        seen_at: 200,
    };

    // main: /shared (mirrored into local), /main-only ; local: /shared,
    // /local-only. The mirrored path must be counted once in every report.
    {
        let scanner = service
            .scanner
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let reg = scanner.registry();
        reg.upsert(&failed("/shared.bin", FailReason::Parse)).unwrap();
        reg.upsert(&failed("/main-only.bin", FailReason::Timeout)).unwrap();
        reg.record_unsupported(&unsupported("/main-only.zzz", "zzz")).unwrap();
    }
    {
        let local = &service.local_indexes()[0];
        // Seed the in-place meta.db through a second connection: the
        // library's own scanner owns the long-lived handle, and SQLite
        // serialises the two connections for this sequential test.
        let reg = Registry::open(&local.data_dir.join("meta.db")).unwrap();
        reg.upsert(&failed("/shared.bin", FailReason::Parse)).unwrap();
        reg.upsert(&failed("/local-only.bin", FailReason::Encrypted)).unwrap();
        reg.record_unsupported(&unsupported("/local-only.zzz", "zzz")).unwrap();
    }

    assert_eq!(service.failed_count().unwrap(), 3, "mirrored path counted once");
    let rows = service.failed_files(100).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
        vec!["/local-only.bin", "/main-only.bin", "/shared.bin"]
    );

    let summary = service.unindexed_summary().unwrap();
    let count = |g: UnindexedGroup| summary.iter().find(|(k, _)| *k == g).unwrap().1;
    // `Timeout` folds into the Parse group too (#129), and the mirrored
    // `/shared.bin` is one row — so Parse = main-only(timeout) + shared.
    assert_eq!(count(UnindexedGroup::Parse), 2);
    assert_eq!(count(UnindexedGroup::Encrypted), 1);
    assert_eq!(count(UnindexedGroup::OtherUnsupported), 2, "two distinct .zzz files");

    let parse_rows = service.unindexed_files(UnindexedGroup::Parse, 0, 100).unwrap();
    assert_eq!(
        parse_rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
        vec!["/main-only.bin", "/shared.bin"]
    );

    let (ext_rows, ext_total) = service.unsupported_files("zzz", 0, 100).unwrap();
    assert_eq!(ext_total, 2);
    assert_eq!(ext_rows.len(), 2);
    assert_eq!(service.unsupported_totals().unwrap(), (2, 1));
    let rollup = service.unsupported_rollup().unwrap();
    assert_eq!(rollup.len(), 1);
    assert_eq!(rollup[0].ext, "zzz");
    assert_eq!(rollup[0].count, 2);

    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// #201 stage 4 upgrade path: a pre-stage-4 build put the privacy root's
/// content in the global library. On the first scan after the root becomes
/// an in-place root, the global deletion sweep must drop that stale row
/// (and its coverage row), leaving no residual global copy.
#[test]
fn stale_global_rows_for_local_root_are_swept_on_upgrade() {
    let base = std::env::temp_dir().join(format!("rstxt-svc-stale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("private");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("secret.txt"), "privacy body").unwrap();
    let data_dir = base.join("global");

    // pre-stage-4 config: the root is a plain include root, so the global
    // library really holds its row.
    let old_cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let old = Service::start_in(old_cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
    assert!(old.wait_idle(Duration::from_secs(10)), "old scan ends");
    {
        let g = old.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(g.registry().list().unwrap().iter().any(|r| {
            rootset::under(Path::new(&r.path), &root)
        }), "pre-stage-4 build really left a global row");
    }
    drop(old);

    // upgrade: same root is now configured as an in-place root.
    let new_cfg = Config {
        include_roots: vec![root.clone()],
        local_index_roots: vec![root.clone()],
        ..Default::default()
    };
    let upgraded = Service::start_in(new_cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
    assert!(upgraded.wait_idle(Duration::from_secs(10)), "upgrade scan ends");
    {
        let g = upgraded.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        let leaked: Vec<_> = g.registry().list().unwrap().into_iter()
            .filter(|r| rootset::under(Path::new(&r.path), &root))
            .map(|r| r.path).collect();
        assert!(leaked.is_empty(), "stale global rows must be swept: {leaked:?}");
    }
    {
        let local = &upgraded.local_indexes()[0];
        let guard = local.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(guard.registry().list().unwrap().iter().any(|r| r.path.ends_with("secret.txt")),
            "content now lives in the in-place library");
    }
    drop(upgraded);
    let _ = std::fs::remove_dir_all(&base);
}

/// #201 stage 4: a configured in-place root's content is written ONLY into
/// its own library. The global library keeps no `files` row and no
/// `unsupported` row for it — not on the initial scan, not after a re-scan.
/// This is the boundary stage 1/2 left open (see checklist V/W).
#[test]
fn local_root_content_never_enters_global_library() {
    let base = std::env::temp_dir().join(format!("rstxt-svc-isolate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("private");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("secret.txt"), "privacy body").unwrap();
    std::fs::write(root.join("blob.zzz"), "x").unwrap(); // no extractor
    let data_dir = base.join("global");

    let cfg = Config {
        include_roots: vec![root.clone()],
        local_index_roots: vec![root.clone()],
        ..Default::default()
    };
    let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
    assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");

    let assert_global_isolated = |svc: &Service| {
        let g = svc.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        let rows = g.registry().list().unwrap();
        assert!(
            rows.iter().all(|r| !rootset::under(Path::new(&r.path), &root)),
            "global files leaked: {:?}",
            rows.iter().map(|r| &r.path).collect::<Vec<_>>()
        );
        let uns = g.registry().list_unsupported_files().unwrap();
        assert!(
            uns.iter().all(|f| !rootset::under(Path::new(&f.path), &root)),
            "global unsupported ledger leaked"
        );
    };
    assert_global_isolated(&service);
    {
        let local = &service.local_indexes()[0];
        let guard = local.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        let rows = guard.registry().list().unwrap();
        assert!(
            rows.iter().any(|r| r.path.ends_with("secret.txt")),
            "local library must hold the privacy file: {:?}",
            rows.iter().map(|r| &r.path).collect::<Vec<_>>()
        );
    }

    // a new file added after startup still lands in the local library only
    std::fs::write(root.join("secret2.txt"), "more privacy").unwrap();
    assert!(service.scan_now(), "rescan starts");
    assert!(service.wait_idle(Duration::from_secs(10)), "rescan ends");
    assert_global_isolated(&service);
    {
        let local = &service.local_indexes()[0];
        let guard = local.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        let rows = guard.registry().list().unwrap();
        assert!(rows.iter().any(|r| r.path.ends_with("secret2.txt")));
    }

    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// #201 stage 4: a local root that failed to build (here its index dir is
/// occupied by a plain file) is skipped — its content must NOT fall back to
/// the global library, or the privacy boundary is broken exactly where the
/// user least expects it.
#[test]
fn skipped_local_root_never_falls_back_to_global() {
    let base =
        std::env::temp_dir().join(format!("rstxt-svc-skip-fallback-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("blocked");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(config::local_index_dir(&root), "occupied").unwrap();
    std::fs::write(root.join("secret.txt"), "privacy body").unwrap();
    let data_dir = base.join("global");

    let cfg = Config {
        include_roots: vec![root.clone()],
        local_index_roots: vec![root.clone()],
        ..Default::default()
    };
    let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
    assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");
    assert!(service.local_indexes().is_empty(), "root was skipped");

    let g = service.scanner.lock().unwrap_or_else(PoisonError::into_inner);
    let rows = g.registry().list().unwrap();
    assert!(
        rows.iter().all(|r| !rootset::under(Path::new(&r.path), &root)),
        "skipped read-only root must not leak into global: {:?}",
        rows.iter().map(|r| &r.path).collect::<Vec<_>>()
    );
    drop(g);
    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// #201 stage 4: deleting the directory makes the in-place index disappear
/// with it, the global library keeps no row for the root, and a restart with
/// the (now missing) root still configured skips it instead of rebuilding a
/// stale global copy.
#[test]
fn deleting_local_root_clears_rows_in_both_libraries() {
    let base = std::env::temp_dir().join(format!("rstxt-svc-del-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("private");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("secret.txt"), "privacy body").unwrap();
    let data_dir = base.join("global");

    let cfg = Config {
        include_roots: vec![root.clone()],
        local_index_roots: vec![root.clone()],
        ..Default::default()
    };
    let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
    assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");
    let local_index_dir = config::local_index_dir(&root);
    assert!(local_index_dir.join("index").join("meta.json").exists());
    {
        let local = &service.local_indexes()[0];
        let guard = local.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(!guard.registry().list().unwrap().is_empty(), "local indexed the file");
    }
    let assert_global_clean = |svc: &Service| {
        let g = svc.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(
            g.registry().list().unwrap().iter().all(|r| {
                !rootset::under(Path::new(&r.path), &root)
            }),
            "global must have no row for the in-place root"
        );
    };
    assert_global_clean(&service);

    // The local library holds SQLite/index handles into <root>/.rstxt-index
    // for the Service's lifetime. Windows cannot delete files with open
    // handles, so release the Service before removing the directory; the
    // restart below re-checks that the global library stays clean. POSIX
    // allows unlinking open files, which masked this on Linux.
    drop(service);

    // deleting the root takes its whole in-place index with it
    std::fs::remove_dir_all(&root).unwrap();
    assert!(!local_index_dir.exists(), "in-place index vanished with the directory");

    // a restart with the same config (root now missing) skips the local
    // library and never rebuilds a global copy of the old privacy content
    let cfg = Config {
        include_roots: vec![root.clone()],
        local_index_roots: vec![root.clone()],
        ..Default::default()
    };
    let restarted = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
    assert!(restarted.wait_idle(Duration::from_secs(10)), "restart scan ends");
    assert!(restarted.local_indexes().is_empty(), "missing root skipped on restart");
    assert_global_clean(&restarted);
    drop(restarted);
    let _ = std::fs::remove_dir_all(&base);
}

/// #201 stage 4: the `.rstxt-index` self-exclusion is a single source of
/// truth and does not depend on `skip_hidden` — with hidden scanning on, the
/// in-place index files never become corpus in either library.
#[test]
fn self_index_stays_excluded_with_hidden_scanning_off() {
    let base = std::env::temp_dir().join(format!("rstxt-svc-hidden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("docs");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("plain.txt"), "hello").unwrap();
    let local = config::local_index_dir(&root);
    std::fs::create_dir_all(local.join("index")).unwrap();
    std::fs::write(local.join("index").join("seg.bin"), "fake index bytes").unwrap();
    let data_dir = base.join("global");

    let cfg = Config {
        include_roots: vec![root.clone()],
        local_index_roots: vec![root.clone()],
        skip_hidden: false,
        ..Default::default()
    };
    let service = Service::start_in(cfg, vec![root.clone()], &data_dir, |_| {}).unwrap();
    assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");

    let no_self_index = |rows: &[FileRecord]| {
        assert!(
            rows.iter().all(|r| !r.path.contains(config::LOCAL_INDEX_DIR_NAME)),
            "self-index leaked: {:?}",
            rows.iter().map(|r| &r.path).collect::<Vec<_>>()
        );
    };
    {
        let g = service.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        no_self_index(&g.registry().list().unwrap());
    }
    {
        let local = &service.local_indexes()[0];
        let guard = local.scanner.lock().unwrap_or_else(PoisonError::into_inner);
        no_self_index(&guard.registry().list().unwrap());
    }

    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// #329: precise old-file recognition selects only the declared image
/// extensions, scanned PDFs (no_text_layer), and failed claimed paths — never
/// other files from the same libraries.
#[test]
fn claimed_old_files_only_selects_manifest_claimed_paths() {
    use rstxt_core::registry::{FailReason, FileRecord, FileStatus, UnsupportedFile};
    use rstxt_plugins::manifest::PluginManifest;
    use rstxt_plugins::PluginClaim;

    let base = std::env::temp_dir().join(format!("rstxt-svc-claimed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let reg = Registry::open(&base.join("meta.db")).unwrap();
    reg.record_unsupported(&UnsupportedFile {
        ext: "png".into(), path: "/corpus/a.png".into(), size: 1, mtime: 1, seen_at: 1,
    }).unwrap();
    reg.record_unsupported(&UnsupportedFile {
        ext: "txt".into(), path: "/corpus/b.txt".into(), size: 1, mtime: 1, seen_at: 1,
    }).unwrap();
    let rec = |path: &str, ext: &str, category: &str, status: FileStatus, no_text_layer: bool| FileRecord {
        path: path.into(), ext: ext.into(), category: category.into(),
        mtime_i64: 1, size: 1, indexed_at: Some(1), status,
        fail_detail: None, failed_at: None, no_text_layer,
    };
    reg.upsert(&rec("/corpus/scan.pdf", "pdf", "pdf", FileStatus::Indexed, true)).unwrap();
    reg.upsert(&rec("/corpus/text.pdf", "pdf", "pdf", FileStatus::Indexed, false)).unwrap();
    reg.upsert(&rec("/corpus/fail.png", "png", "image", FileStatus::Failed(FailReason::Parse), false)).unwrap();
    reg.upsert(&rec("/corpus/fail.txt", "txt", "text", FileStatus::Failed(FailReason::Parse), false)).unwrap();

    let manifest: PluginManifest = toml::from_str(r#"id = "ocr"
version = "0.1.0"
protocol_version = 1
executable = "sidecar"

[claims]
extensions = ["png"]
categories = ["pdf"]
no_text_layer = true
"#).unwrap();
    let claim = PluginClaim::new(&manifest);
    let paths = super::queries::claimed_old_files(&reg, &claim).unwrap();
    assert_eq!(
        paths,
        vec![
            PathBuf::from("/corpus/a.png"),
            PathBuf::from("/corpus/fail.png"),
            PathBuf::from("/corpus/scan.pdf"),
        ]
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// #329 review fix: for a category-based PDF claim with manifest
/// `no_text_layer = true`, only rows carrying the registry signal
/// `no_text_layer = 1` are claimed. Failed encrypted / corrupt / text-layer
/// PDFs must stay in the failure ledger, and unsupported-ledger PDF rows are
/// never pulled in by the category claim.
#[test]
fn claimed_old_files_uses_row_no_text_layer_for_failed_pdfs() {
    use rstxt_core::registry::{FailReason, FileRecord, FileStatus, UnsupportedFile};
    use rstxt_plugins::manifest::PluginManifest;
    use rstxt_plugins::PluginClaim;

    let base = std::env::temp_dir().join(format!(
        "rstxt-svc-claimed-pdf-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let reg = Registry::open(&base.join("meta.db")).unwrap();
    reg.record_unsupported(&UnsupportedFile {
        ext: "png".into(), path: "/corpus/a.png".into(), size: 1, mtime: 1, seen_at: 1,
    }).unwrap();
    reg.record_unsupported(&UnsupportedFile {
        ext: "pdf".into(), path: "/corpus/stale-unsupported.pdf".into(), size: 1, mtime: 1, seen_at: 1,
    }).unwrap();
    let rec = |path: &str, ext: &str, category: &str, status: FileStatus, no_text_layer: bool| FileRecord {
        path: path.into(), ext: ext.into(), category: category.into(),
        mtime_i64: 1, size: 1, indexed_at: Some(1), status,
        fail_detail: None, failed_at: None, no_text_layer,
    };
    reg.upsert(&rec("/corpus/scan.pdf", "pdf", "pdf", FileStatus::Indexed, true)).unwrap();
    reg.upsert(&rec("/corpus/scan-failed.pdf", "pdf", "pdf", FileStatus::Failed(FailReason::Parse), true)).unwrap();
    reg.upsert(&rec("/corpus/encrypted.pdf", "pdf", "pdf", FileStatus::Failed(FailReason::Encrypted), false)).unwrap();
    reg.upsert(&rec("/corpus/broken.pdf", "pdf", "pdf", FileStatus::Failed(FailReason::Parse), false)).unwrap();
    reg.upsert(&rec("/corpus/text-failed.pdf", "pdf", "pdf", FileStatus::Failed(FailReason::Parse), false)).unwrap();
    reg.upsert(&rec("/corpus/fail.png", "png", "image", FileStatus::Failed(FailReason::Parse), false)).unwrap();

    let manifest: PluginManifest = toml::from_str(r#"id = "ocr"
version = "0.1.0"
protocol_version = 1
executable = "sidecar"

[claims]
extensions = ["png"]
categories = ["pdf"]
no_text_layer = true
"#).unwrap();
    let claim = PluginClaim::new(&manifest);
    let paths = super::queries::claimed_old_files(&reg, &claim).unwrap();
    assert_eq!(
        paths,
        vec![
            PathBuf::from("/corpus/a.png"),
            PathBuf::from("/corpus/fail.png"),
            PathBuf::from("/corpus/scan-failed.pdf"),
            PathBuf::from("/corpus/scan.pdf"),
        ]
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// #329: precise recognition never waits behind a running scan; it answers
/// Busy so the UI can disable the button and retry.
#[test]
fn reextract_plugin_answers_busy_while_the_scanner_is_held() {
    use rstxt_plugins::manifest::PluginManifest;

    let base = std::env::temp_dir().join(format!("rstxt-svc-plugin-busy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let service = Arc::new(Service::start_in(Config::default(), vec![], &base, |_| {}).unwrap());
    assert!(service.wait_idle(Duration::from_secs(5)), "empty-roots scan ends");

    let holder = Arc::clone(&service);
    let held = std::thread::spawn(move || {
        let _busy = holder.scanner.lock().unwrap();
        std::thread::sleep(Duration::from_millis(300));
    });

    let asker = Arc::clone(&service);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let manifest: PluginManifest = toml::from_str(r#"id = "ocr"
version = "0.1.0"
protocol_version = 1
executable = "sidecar"
[claims]
extensions = ["png"]
"#).unwrap();
        let _ = tx.send(asker.reextract_plugin(&manifest, |_| {}));
    });
    let res = rx.recv_timeout(Duration::from_secs(2)).expect("must answer promptly");
    assert!(matches!(res, Err(ReparseError::Busy)));
    held.join().unwrap();
    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// #345 / #348: after cancelling the current round, the periodic scheduler
/// must fire the production job at its next due tick and finish a complete
/// round — status Watching alone never proved the scheduler survived.
#[test]
fn cancel_then_scheduler_starts_and_completes_next_round() {
    let base = std::env::temp_dir().join(format!("rstxt-svc-sched-cancel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("root");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..2000 {
        std::fs::write(root.join(format!("f{i}.txt")), format!("测试正文 第{i}段 内容")).unwrap();
    }
    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let ticks: Arc<Mutex<Vec<ScanProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&ticks);
    let service = Service::start_in(cfg, vec![root.clone()], &base, move |p| {
        log.lock().unwrap().push(p.clone());
    })
    .expect("start");

    assert!(
        matches!(service.status(), ServiceStatus::Scanning(_)),
        "initial scan is in flight"
    );
    assert!(service.cancel_scan(), "running scan is cancellable");
    assert!(service.wait_idle(Duration::from_secs(20)), "cancelled scan ends");
    assert!(
        ticks.lock().unwrap().iter().any(|p| p.cancelled && !p.done),
        "cancelled round reports cancelled"
    );
    assert!(
        ticks.lock().unwrap().iter().all(|p| p.cancellable),
        "scan rounds report cancellable progress"
    );
    assert!(
        !ticks.lock().unwrap().iter().any(|p| p.done),
        "initial round did not complete"
    );
    ticks.lock().unwrap().clear();

    // Config's minimum interval is 30 minutes; drive the exact production
    // scheduler job at a short interval so the next due tick is observable.
    let scheduler = Scheduler::start(Duration::from_millis(400), service.scheduler_job());
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut completed = false;
    while Instant::now() < deadline {
        if ticks
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.done && !p.cancelled && p.files_seen == 2000)
        {
            completed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    scheduler.stop();
    assert!(
        completed,
        "scheduler started and finished a full next round: {:?}",
        ticks
            .lock()
            .unwrap()
            .iter()
            .map(|p| (p.files_seen, p.done, p.cancelled, p.cancellable))
            .collect::<Vec<_>>()
    );
    assert!(ticks.lock().unwrap().iter().all(|p| p.cancellable));
    assert_eq!(
        Registry::open(&base.join("meta.db")).unwrap().list().unwrap().len(),
        2000,
        "all files are indexed by the scheduler round"
    );

    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// #345 / #348: after cancelling the current round, the still-running watcher
/// must actually ingest a new file and a modified file into registry + index.
#[test]
fn cancel_then_watcher_indexes_new_and_changed_files() {
    let base = std::env::temp_dir().join(format!("rstxt-svc-watch-cancel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("root");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..2000 {
        std::fs::write(root.join(format!("f{i}.txt")), format!("测试正文 第{i}段 内容")).unwrap();
    }
    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let ticks: Arc<Mutex<Vec<ScanProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&ticks);
    let service = Service::start_in(cfg, vec![root.clone()], &base, move |p| {
        log.lock().unwrap().push(p.clone());
    })
    .expect("start");

    assert!(
        matches!(service.status(), ServiceStatus::Scanning(_)),
        "initial scan is in flight"
    );
    assert!(service.cancel_scan(), "running scan is cancellable");
    assert!(service.wait_idle(Duration::from_secs(20)), "cancelled scan ends");
    assert_eq!(
        service.status(),
        ServiceStatus::Watching,
        "watcher survives the cancelled round"
    );
    ticks.lock().unwrap().clear();

    // No manual scan_now: both changes must land via the watcher event path.
    std::fs::write(root.join("watched-new.txt"), "watcheruniquealpha 新文件").unwrap();
    std::fs::write(root.join("f0.txt"), "watcheruniquebeta 修改内容").unwrap();

    let index = rstxt_core::schema::open_index_or_create(&base.join("index")).unwrap();
    let registry = Registry::open(&base.join("meta.db")).unwrap();
    let opts = rstxt_core::search::SearchOptions {
        mode: rstxt_core::search::Mode::Precise,
        limit: 100,
        offset: 0,
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut ingested = false;
    while Instant::now() < deadline {
        let rows = registry.list().unwrap();
        let reader = index.reader().unwrap();
        let new_hit = rstxt_core::search::search_with_total(&reader, "watcheruniquealpha", &opts)
            .unwrap()
            .0
            .iter()
            .any(|h| h.path.ends_with("watched-new.txt"));
        let mod_hit = rstxt_core::search::search_with_total(&reader, "watcheruniquebeta", &opts)
            .unwrap()
            .0
            .iter()
            .any(|h| h.path.ends_with("f0.txt"));
        if new_hit
            && mod_hit
            && rows.iter().any(|r| r.path.ends_with("watched-new.txt"))
            && rows.iter().any(|r| r.path.ends_with("f0.txt"))
        {
            ingested = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        ingested,
        "watcher ingested new and modified files after cancel: {:?}",
        ticks.lock().unwrap()
    );
    assert!(
        ticks.lock().unwrap().iter().all(|p| p.cancellable),
        "watcher progress is cancellable scan progress"
    );

    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}

/// #348: plugin re-extraction reuses the scan_progress event but has no
/// scanning flag and no cancel point, so its ticks are non-cancellable and
/// cancel_scan must answer false rather than silently pretending to cancel.
#[test]
fn reextract_progress_is_not_cancellable_and_cancel_scan_answers_false() {
    use rstxt_plugins::manifest::PluginManifest;

    let base = std::env::temp_dir().join(format!("rstxt-svc-reextract-src-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("image.png"), b"not a real png").unwrap();
    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let ticks: Arc<Mutex<Vec<ScanProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&ticks);
    let service = Service::start_in(cfg, vec![root.clone()], &base, move |p| {
        log.lock().unwrap().push(p.clone());
    })
    .expect("start");
    assert!(service.wait_idle(Duration::from_secs(10)), "initial scan ends");
    ticks.lock().unwrap().clear();

    let manifest: PluginManifest = toml::from_str(
        r#"id = "ocr"
version = "0.1.0"
protocol_version = 1
executable = "sidecar"
[claims]
extensions = ["png"]
"#,
    )
    .unwrap();
    let counts = service
        .reextract_plugin(&manifest, |p| {
            assert!(
                !service.cancel_scan(),
                "cancel_scan must answer false during a plugin re-extract"
            );
            ticks.lock().unwrap().push(p.clone());
        })
        .expect("reextract");
    assert_eq!(counts.still_failed, 1);
    let seen = ticks.lock().unwrap().clone();
    assert!(!seen.is_empty(), "re-extract emitted progress");
    assert!(
        seen.iter().all(|p| !p.cancellable),
        "re-extract ticks must be non-cancellable: {:?}",
        seen
    );
    assert!(seen.last().unwrap().done, "re-extract ends with done");
    assert_eq!(
        service.status(),
        ServiceStatus::Watching,
        "re-extract never claims the scanning state"
    );

    // A fresh scan round right after re-extract is cancellable again.
    ticks.lock().unwrap().clear();
    assert!(service.scan_now(), "next scan starts");
    assert!(service.wait_idle(Duration::from_secs(10)), "next scan completes");
    assert!(
        ticks.lock().unwrap().iter().all(|p| p.cancellable),
        "scan after re-extract restores cancellable progress"
    );

    drop(service);
    let _ = std::fs::remove_dir_all(&base);
}
