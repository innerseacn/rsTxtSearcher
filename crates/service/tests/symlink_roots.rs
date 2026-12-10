#![cfg(unix)]

//! #84 — a scan root that is itself a symlink: the walk and the notify watcher
//! spell the same file differently (raw root vs symlink-resolved root), so one
//! file used to leave two registry rows / two index docs.
//!
//! Everything here runs in temp dirs; no real `~/.rstxt/` is touched.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rstxt_core::registry::Registry;
use rstxt_core::search::{search, SearchOptions};
use rstxt_service::config::Config;
use rstxt_service::service::Service;
use tantivy::Index;

const WORD: &str = "symlinkprobe";

struct World {
    real: PathBuf,
    link: PathBuf,
    data: PathBuf,
}

/// A real directory plus a symlink pointing at it. The link is what gets
/// configured as the scan root, so the walk builds paths from it while FSEvents
/// reports the resolved spelling.
fn world(tag: &str) -> World {
    let base = std::env::temp_dir().join(format!("rstxt-symlink-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let real = base.join("real");
    let link = base.join("link");
    let data = base.join("data");
    fs::create_dir_all(&real).unwrap();
    fs::create_dir_all(&data).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, &link).unwrap();
    fs::write(real.join("one.md"), format!("{WORD} first")).unwrap();
    World { real, link, data }
}

/// Registry rows keyed by the file *name*, so a duplicate spelled two ways shows
/// up as two entries with the same name.
fn registry_names(w: &World) -> BTreeSet<String> {
    let registry = Registry::open(&w.data.join("meta.db")).unwrap();
    registry
        .list()
        .unwrap()
        .iter()
        .map(|r| Path::new(&r.path).file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

/// How many registry rows exist for one file name — the duplicate detector.
fn registry_count(w: &World, name: &str) -> usize {
    let registry = Registry::open(&w.data.join("meta.db")).unwrap();
    registry
        .list()
        .unwrap()
        .iter()
        .filter(|r| Path::new(&r.path).file_name().is_some_and(|n| n == name))
        .count()
}

fn hit_paths(w: &World) -> Vec<String> {
    let index = Index::open_in_dir(w.data.join("index")).expect("open index dir");
    rstxt_core::schema::register_tokenizers(&index);
    let reader = index.reader().unwrap();
    reader.reload().unwrap();
    let hits = search(&reader, WORD, &SearchOptions::default()).unwrap();
    drop(reader);
    hits.into_iter().map(|h| h.path).collect()
}

fn start(w: &World) -> Service {
    let cfg = Config {
        include_roots: vec![w.link.clone()],
        ..Config::default()
    };
    Service::start_in(cfg, vec![w.link.clone()], &w.data, |_| {}).expect("service start")
}

/// #84 step 1: walk the symlinked root, then let the watcher index a new file
/// through the same root. The registry must end up with exactly one row per
/// file — never two rows spelling the same file two ways.
#[test]
fn symlinked_root_yields_one_registry_row_per_file_across_walk_and_notify() {
    let w = world("dedup");
    let service = start(&w);
    assert!(service.wait_idle(Duration::from_secs(20)), "initial scan settles");

    // the walk already put one.md in; prove it before trusting the rest
    assert_eq!(
        registry_count(&w, "one.md"),
        1,
        "precondition: the walk indexed one.md exactly once, registry={:?}",
        registry_names(&w)
    );

    // A *modified* file is the sharpest case: the walk already wrote it under
    // the configured root spelling (`…/link/one.md`), then the watcher reports
    // the change under the resolved spelling (`…/real/one.md`). Same file, two
    // keys, two rows.
    fs::write(
        w.real.join("one.md"),
        format!("{WORD} first rewritten body"),
    )
    .unwrap();

    // A file created while the watcher is live rides the notify path too, but
    // only the resolved spelling ever reaches the registry for it.
    fs::write(w.real.join("two.md"), format!("{WORD} second")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while registry_count(&w, "two.md") == 0 || !hit_paths(&w).iter().any(|p| p.contains("one.md"))
    {
        assert!(
            Instant::now() < deadline,
            "watcher never indexed two.md / the rewritten one.md, registry={:?}",
            registry_names(&w)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(1500)); // same debounce bucket + drain tick

    assert_eq!(
        registry_count(&w, "two.md"),
        1,
        "the same file indexed twice — walk and notify disagreed on its spelling, registry={:?}",
        registry_names(&w)
    );
    assert_eq!(
        registry_count(&w, "one.md"),
        1,
        "one.md must not gain a second row from its rewrite, registry={:?}",
        registry_names(&w)
    );

    let hits = hit_paths(&w);
    assert_eq!(
        hits.len(),
        2,
        "search results must not carry the same file twice, got {hits:?}"
    );

    drop(service);
}

/// #84 step 3/4: deletion. Removing a file has to leave *no* row behind — the
/// sweep used to recognise only the raw root spelling, so a row written in the
/// resolved spelling survived the delete and came back as a phantom hit.
#[test]
fn deleting_through_a_symlinked_root_leaves_no_registry_row() {
    let w = world("delete");
    let service = start(&w);
    assert!(service.wait_idle(Duration::from_secs(20)), "initial scan settles");
    assert_eq!(registry_count(&w, "one.md"), 1, "precondition: one row for one.md");

    fs::write(w.real.join("two.md"), format!("{WORD} second")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while registry_count(&w, "two.md") == 0 {
        assert!(Instant::now() < deadline, "watcher never indexed two.md");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(1500));

    // delete both files: one through the resolved path, one through the link
    fs::remove_file(w.real.join("two.md")).unwrap();
    fs::remove_file(w.link.join("one.md")).unwrap();

    let deadline = Instant::now() + Duration::from_secs(15);
    while registry_names(&w).iter().any(|n| n == "two.md" || n == "one.md") {
        assert!(
            Instant::now() < deadline,
            "deleted files still registered: {:?}",
            registry_names(&w)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        registry_names(&w).is_empty(),
        "every row must be gone after the delete, got {:?}",
        registry_names(&w)
    );
    // The index doc is dropped in the same batch but committed at the end of
    // it, so it can trail the registry row by a moment — poll, don't assume.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !hit_paths(&w).is_empty() {
        assert!(
            Instant::now() < deadline,
            "no phantom hits may survive the delete"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    drop(service);
}

/// The full-scan sweep must agree with the watcher: after a rescan, a file that
/// is still on disk is still exactly one row, and a file that is gone is gone
/// from both the registry and the index.
#[test]
fn rescan_of_a_symlinked_root_stays_idempotent() {
    let w = world("rescan");
    let first = start(&w);
    assert!(first.wait_idle(Duration::from_secs(20)), "first scan settles");
    let after_first = registry_names(&w);
    assert_eq!(after_first, BTreeSet::from(["one.md".to_string()]));
    drop(first);

    fs::write(w.real.join("three.md"), format!("{WORD} third")).unwrap();

    let second = start(&w);
    assert!(second.wait_idle(Duration::from_secs(20)), "rescan settles");
    let after_second = registry_names(&w);
    assert_eq!(
        after_second,
        BTreeSet::from(["one.md".to_string(), "three.md".to_string()]),
        "rescan must add three.md once and keep one.md once"
    );
    assert_eq!(hit_paths(&w).len(), 2, "index agrees with the registry");
    drop(second);

    fs::remove_file(w.real.join("three.md")).unwrap();
    let third = start(&w);
    assert!(third.wait_idle(Duration::from_secs(20)), "third scan settles");
    assert_eq!(
        registry_names(&w),
        BTreeSet::from(["one.md".to_string()]),
        "the sweep must drop the row of a file deleted between runs"
    );
    assert_eq!(hit_paths(&w).len(), 1);
    drop(third);
}

/// No schema migration: a duplicate row an older build already wrote (same
/// file, resolved spelling) is swept by the next full scan, because the sweep
/// recognises every spelling of every root. One pass, one row, nothing to
/// rewrite by hand.
#[test]
fn a_legacy_duplicate_row_is_swept_by_the_next_full_scan() {
    let w = world("legacy");
    let service = start(&w);
    assert!(service.wait_idle(Duration::from_secs(20)), "initial scan settles");
    drop(service);

    // Forge the row the pre-#84 watcher would have written.
    let legacy_path = w
        .real
        .join("one.md")
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    {
        use rstxt_core::registry::{FileRecord, FileStatus};
        let registry = Registry::open(&w.data.join("meta.db")).unwrap();
        registry
            .upsert(&FileRecord {
                path: legacy_path.clone(),
                ext: "md".into(),
                category: "text".into(),
                mtime_i64: 0,
                size: 0,
                indexed_at: None,
                status: FileStatus::Indexed,
                fail_detail: None,
                failed_at: None,
                no_text_layer: false,
            })
            .unwrap();
    }
    assert_eq!(
        registry_count(&w, "one.md"),
        2,
        "precondition: the file is registered twice, registry={:?}",
        registry_names(&w)
    );

    let service = start(&w);
    assert!(service.wait_idle(Duration::from_secs(20)), "rescan settles");
    assert_eq!(
        registry_count(&w, "one.md"),
        1,
        "the stale spelling must be swept, registry={:?}",
        registry_names(&w)
    );
    assert_eq!(hit_paths(&w).len(), 1, "and the index agrees");
    drop(service);
}
