use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FailReason, FileStatus, Registry};
#[cfg(windows)]
use rstxt_core::rootset;
use rstxt_plugins::PluginHost;
use walkdir::{DirEntry, WalkDir};

use crate::config::{self, Config};
use crate::profile::ScanProfile;

use super::rules::{absorb_candidate_total, count_candidates, is_db_artifact, local_index_below, should_descend};
use super::mock_plugin_support;
use super::*;

/// A scan error whose origin is the registry, not the parser (票 #101).
/// Tests build it directly: a real SQLite/Tantivy fault cannot be injected
/// without touching `rstxt-core`, so the invariant is pinned at the exact
/// classification point the scan loop calls.
fn internal_error() -> ScanError {
    ScanError::Registry(rstxt_core::registry::Error::Io(std::io::Error::other(
        "simulated registry failure",
    )))
}

#[test]
fn internal_scan_error_never_counts_as_a_parse_failure() {
    let mut progress = ScanProgress::zero();
    let mut exts = HashSet::new();

    progress.record_outcome(Path::new("/scanned/a.txt"), Err(internal_error()), &mut exts);

    assert_eq!(progress.files_errors, 1, "registry fault has its own ledger");
    assert_eq!(
        progress.files_failed, 0,
        "nothing was parsed, so nothing failed to parse"
    );
}

#[cfg(windows)]
#[test]
fn windows_root_matching_is_case_insensitive() {
    let configured = Path::new(r"c:\Users\Inner\Docs");
    let event_path = Path::new(r"C:\users\inner\docs\a.txt");

    assert_eq!(
        rootset::configured_path(event_path, configured),
        Some(PathBuf::from(r"c:\Users\Inner\Docs\a.txt")),
        "a differently-cased event path must key back to the configured spelling"
    );
    assert!(
        rootset::spellings(configured)
            .iter()
            .any(|s| rootset::under(event_path, s)),
        "the event is owned by this root in at least one spelling"
    );
}

#[test]
fn parse_failure_never_counts_as_an_internal_error() {
    let mut progress = ScanProgress::zero();
    let mut exts = HashSet::new();

    progress.record_outcome(
        Path::new("/scanned/b.txt"),
        Ok(UpdateOutcome::Failed),
        &mut exts,
    );

    assert_eq!(progress.files_failed, 1, "parser declined this file");
    assert_eq!(progress.files_errors, 0, "the scanner itself did not fail");
}

/// #173: the panel's summary line buckets every forced verdict into exactly
/// one of 「已索引 / 仍失败 / 已不在」, without double-counting. `Forced`
/// admission never yields `Unchanged`, so the buckets are unambiguous.
#[test]
fn reparse_counts_bucket_each_forced_outcome_once() {
    let mut counts = ReparseCounts::default();
    counts.record(UpdateOutcome::Indexed);
    counts.record(UpdateOutcome::Indexed);
    counts.record(UpdateOutcome::Failed);
    counts.record(UpdateOutcome::Removed);
    counts.record(UpdateOutcome::Ignored);
    assert_eq!(counts.indexed, 2);
    assert_eq!(counts.still_failed, 1);
    assert_eq!(counts.gone, 2, "Removed + Ignored: files no longer there");
}

/// #201: the in-place index directory is pruned by the walk regardless of
/// `skip_hidden` (which is `true` by default but is user-configurable).
#[test]
fn local_index_dir_is_pruned_even_with_hidden_scanning_on() {
    let base =
        std::env::temp_dir().join(format!("rstxt-scanner-local-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("docs");
    let local = config::local_index_dir(&root);
    let notes = root.join("notes");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(local.join("meta.json"), "{}").unwrap();

    let entries: Vec<DirEntry> = WalkDir::new(&root)
        .into_iter()
        .filter_map(Result::ok)
        .collect();
    let local_entry = entries
        .iter()
        .find(|e| e.path() == local.as_path())
        .expect("local index dir was walked");
    let notes_entry = entries
        .iter()
        .find(|e| e.path() == notes.as_path())
        .expect("ordinary dir was walked");

    for skip_hidden in [true, false] {
        let cfg = Config {
            skip_hidden,
            ..Default::default()
        };
        assert!(
            !should_descend(&cfg, local_entry),
            "skip_hidden={skip_hidden} must still prune the in-place index dir"
        );
        assert!(
            should_descend(&cfg, notes_entry),
            "an ordinary directory must still be descended"
        );
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn local_index_below_matches_only_components_under_a_root() {
    let roots = vec![Path::new("/data/docs")];
    assert!(local_index_below(
        Path::new("/data/docs/.rstxt-index/index/meta.json"),
        &roots
    ));
    assert!(local_index_below(
        Path::new("/data/docs/sub/.RSTXT-INDEX/x.txt"),
        &roots
    ));
    assert!(!local_index_below(Path::new("/data/docs/notes/a.txt"), &roots));
    assert!(!local_index_below(
        Path::new("/elsewhere/.rstxt-index/a.txt"),
        &roots
    ));
}

/// #280: the registry db and its sidecars are app artifacts, never corpus
/// — including when the data dir is placed under a scan root.
#[test]
fn db_artifacts_are_never_corpus() {
    let db = Path::new("/data/.rstxt/meta.db");
    assert!(is_db_artifact(db, db));
    for suffix in ["-journal", "-wal", "-shm"] {
        assert!(is_db_artifact(
            Path::new(&format!("/data/.rstxt/meta.db{suffix}")),
            db
        ));
    }
    assert!(!is_db_artifact(Path::new("/data/.rstxt/notes.txt"), db));
    assert!(!is_db_artifact(Path::new("/other/meta.db-journal"), db));
}

/// #201: notify events go straight to `admit()` and never pass the walk's
/// directory pruning, so the admission chain itself must reject index files
/// when `skip_hidden = false`.
#[test]
fn admit_ignores_local_index_files_when_hidden_scanning_is_off() {
    let base =
        std::env::temp_dir().join(format!("rstxt-scanner-admit-local-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("docs");
    let index_file = config::local_index_dir(&root).join("index").join("seg.bin");
    std::fs::create_dir_all(index_file.parent().unwrap()).unwrap();
    std::fs::write(&index_file, "index bytes").unwrap();
    let data = base.join("data");
    std::fs::create_dir_all(&data).unwrap();

    let registry = Registry::open(&data.join("meta.db")).unwrap();
    let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let cfg = Config {
        include_roots: vec![root],
        skip_hidden: false,
        ..Default::default()
    };
    let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));

    let outcome = scanner.update_if_changed(&index_file).unwrap();
    assert!(matches!(outcome, UpdateOutcome::Ignored), "got {outcome:?}");
    assert_eq!(scanner.registry().count_files().unwrap(), 0, "no corpus row");

    let _ = std::fs::remove_dir_all(&base);
}

/// #277: the telemetry is wired into the real scan pipeline, not just
/// unit-tested in isolation. One enabled pass writes a full seven-stage
/// line; a disabled pass writes nothing at all.
#[test]
fn scan_writes_profile_log_only_when_enabled() {
    let base =
        std::env::temp_dir().join(format!("rstxt-profile-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("corpus");
    let data = base.join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(root.join("a.txt"), "hello world").unwrap();
    std::fs::write(root.join("b.rs"), "fn main() {}").unwrap();
    let log = data.join("logs").join("scan-profile.log");

    {
        let registry = Registry::open(&data.join("meta.db")).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let cfg = Config {
            include_roots: vec![root.clone()],
            ..Default::default()
        };
        let mut scanner =
            Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));
        scanner.profile = ScanProfile::new_at(log.clone(), true);
        let progress = scanner.scan(std::slice::from_ref(&root), |_| {}).unwrap();
        assert_eq!(progress.files_indexed, 2);
    }
    let text = std::fs::read_to_string(&log).unwrap();
    for token in [
        "status=complete",
        "walk:n=",
        "admit:n=",
        "extract:n=",
        "extract[text]:n=",
        "extract[code]:n=",
        "index:n=",
        "registry:n=",
        "commit:n=",
        "commit_tantivy:n=",
        "commit_sqlite:n=",
        "emit:n=",
    ] {
        assert!(text.contains(token), "missing {token} in: {text}");
    }

    let quiet_data = base.join("quiet");
    std::fs::create_dir_all(&quiet_data).unwrap();
    let quiet_log = quiet_data.join("logs").join("scan-profile.log");
    let registry = Registry::open(&quiet_data.join("meta.db")).unwrap();
    let index = rstxt_core::schema::open_index_or_create(&quiet_data.join("index")).unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let mut scanner = Scanner::new(registry, indexer, cfg, quiet_data.join("scan-failures.log"));
    scanner.scan(std::slice::from_ref(&root), |_| {}).unwrap();
    assert!(!quiet_log.exists(), "gate off writes no log");

    let _ = std::fs::remove_dir_all(&base);
}

// ---- 票 #209: determinate progress ----

#[test]
fn eta_from_handles_zero_and_caught_up_boundaries() {
    let elapsed = Duration::from_secs(10);
    assert_eq!(ScanProgress::eta_from(0, 5, elapsed), None, "empty tree");
    assert_eq!(ScanProgress::eta_from(10, 0, elapsed), None, "no work yet");
    assert_eq!(ScanProgress::eta_from(10, 10, elapsed), None, "all done");
    assert_eq!(
        ScanProgress::eta_from(10, 12, elapsed),
        None,
        "candidate count under-estimated after mid-scan churn: no panic, no negative ETA"
    );
    assert_eq!(
        ScanProgress::eta_from(10, 5, elapsed),
        Some(Duration::from_secs(10))
    );
}

#[test]
fn refresh_eta_prefers_candidate_total_and_covers_first_scan() {
    let mut p = ScanProgress::zero();
    p.files_seen = 5; // processed = 5, same unit as files_total
    p.elapsed = Duration::from_secs(10);

    // no candidate total yet → old registry hint (100) is the denominator
    p.refresh_eta(100);
    assert_eq!(p.eta, Some(Duration::from_secs(190)));

    // first scan: registry hint is 0, but a landed candidate total gives ETA
    p.files_total = Some(10);
    p.refresh_eta(0);
    assert_eq!(p.eta, Some(Duration::from_secs(10)), "first scan now has an ETA");

    // once the candidate total is known it wins over the registry hint
    p.refresh_eta(100);
    assert_eq!(p.eta, Some(Duration::from_secs(10)));
}

#[test]
fn eta_uses_seen_so_failures_do_not_stall_the_estimate() {
    let mut p = ScanProgress::zero();
    p.files_total = Some(10);
    p.files_seen = 9;
    p.files_failed = 8; // only 1 indexed — indexed+skipped would be 1, not 9
    p.elapsed = Duration::from_secs(9);
    p.refresh_eta(0);
    assert!(
        p.eta.is_some_and(|e| e < Duration::from_secs(2)),
        "ETA must converge against files_seen (≈1s left), not indexed+skipped (≈81s)"
    );
}

#[test]
fn absorb_candidate_total_never_blocks_or_flip_flops() {
    let (tx, rx) = mpsc::channel::<u64>();
    let mut p = ScanProgress::zero();
    absorb_candidate_total(&rx, &mut p);
    assert_eq!(p.files_total, None, "pending pre-scan keeps the bar indeterminate");

    tx.send(7).unwrap();
    tx.send(9).unwrap(); // a late value must never overwrite the first count
    absorb_candidate_total(&rx, &mut p);
    assert_eq!(p.files_total, Some(7));
}

#[test]
fn candidate_count_honours_stop_without_a_partial_total() {
    let base =
        std::env::temp_dir().join(format!("rstxt-scanner-prescan-stop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("docs");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..3 {
        std::fs::write(root.join(format!("f{i}.txt")), "body").unwrap();
    }
    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let spellings = vec![root.clone()];
    let stop = AtomicBool::new(true); // cancelled before the walk starts
    let finished = AtomicBool::new(false);

    let n = count_candidates(
        std::slice::from_ref(&root),
        &cfg,
        &spellings,
        &[],
        &stop,
        &finished,
    );
    assert_eq!(n, None, "a cancelled pre-scan yields no half-built total");

    stop.store(false, Ordering::Relaxed);
    let n = count_candidates(
        std::slice::from_ref(&root),
        &cfg,
        &spellings,
        &[],
        &stop,
        &finished,
    );
    assert_eq!(n, Some(3));
    let _ = std::fs::remove_dir_all(&base);
}

/// The candidate total and the main walk's `files_seen` must derive from
/// the same `should_descend` / `should_skip_file` rules — otherwise the
/// determinate bar divides by an unrelated denominator. This tree exercises
/// hidden dirs/files, exclude_dirs, exclude_patterns, the #201 in-place
/// index dir and a configured in-place root.
#[test]
fn candidate_total_matches_files_seen_under_all_exclusion_rules() {
    let base =
        std::env::temp_dir().join(format!("rstxt-scanner-total-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("docs");
    let local = root.join("private"); // nested in-place root → pruned by both walks
    for dir in [
        root.clone(),
        local.clone(),
        root.join(".hidden"),
        root.join("build"),
        config::local_index_dir(&root).join("index"),
    ] {
        std::fs::create_dir_all(&dir).unwrap();
    }
    for f in [
        root.join("a.txt"),
        root.join("b.txt"),
        root.join(".hidden").join("h.txt"),
        root.join(".secret.txt"),
        root.join("build").join("x.txt"),
        root.join("skip.tmp"),
        config::local_index_dir(&root).join("index").join("seg.bin"),
        local.join("c.txt"),
    ] {
        std::fs::write(f, "body").unwrap();
    }

    let cfg = Config {
        include_roots: vec![root.clone()],
        exclude_dirs: vec!["build".into()],
        exclude_patterns: vec!["tmp".into()],
        skip_hidden: true,
        ..Default::default()
    };
    let data = base.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let registry = Registry::open(&data.join("meta.db")).unwrap();
    let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"))
        .with_local_roots(vec![local.clone()]);

    let stop = AtomicBool::new(false);
    let result = scanner
        .scan_cancellable(std::slice::from_ref(&root), &stop, |_| {})
        .unwrap();

    // The parallel pre-scan may be cut short when the main walk finishes
    // first (late count ignored because `done` hides the bar), leaving
    // `files_total = None`; when it lands it must match the walked set.
    assert!(
        result.files_total.is_none_or(|n| n == result.files_seen),
        "candidate total must agree with files_seen: {:?}",
        result.files_total
    );
    assert_eq!(result.files_seen, 2, "only a.txt and b.txt are candidates");
    assert!(result.done);
    let _ = std::fs::remove_dir_all(&base);
}

/// #257 parity: the global scanner's backstop guard answers with the same
/// ownership rule as the reader and the watcher. The in-place root is
/// configured under a symlink spelling; a notify-style path arrives in the
/// resolved spelling. Before the shared primitive this fell through and the
/// privacy file was indexed into the global library.
#[cfg(unix)]
#[test]
fn admit_backstop_owns_the_resolved_spelling_of_a_local_root() {
    let base = std::env::temp_dir().join(format!(
        "rstxt-scanner-owner-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let real = base.join("real").join("private");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("a.txt"), "私密正文").unwrap();
    let link = base.join("link");
    std::os::unix::fs::symlink(base.join("real"), &link).unwrap();

    let cfg = Config {
        include_roots: vec![base.clone()],
        ..Default::default()
    };
    let data = base.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let registry = Registry::open(&data.join("meta.db")).unwrap();
    let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"))
        .with_local_roots(vec![link.join("private")]);

    let resolved = real.join("a.txt");
    assert_eq!(
        scanner.update_if_changed(&resolved).unwrap(),
        UpdateOutcome::Ignored,
        "the resolved spelling belongs to the in-place library, not the global one"
    );
    assert!(
        scanner
            .registry()
            .get(resolved.to_str().unwrap())
            .unwrap()
            .is_none(),
        "nothing may be written to the global registry for an owned path"
    );
    // The configured spelling is owned for the same reason.
    assert_eq!(
        scanner
            .update_if_changed(&link.join("private").join("a.txt"))
            .unwrap(),
        UpdateOutcome::Ignored
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// #278: a full scan batches SQLite writes across the 200-op gate and
/// leaves no open transaction; a fresh connection sees every committed row.
#[test]
fn scan_batches_writes_at_commit_every_boundary() {
    let base =
        std::env::temp_dir().join(format!("rstxt-batch-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("corpus");
    let data = base.join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let n = COMMIT_EVERY as usize + 50;
    for i in 0..n {
        std::fs::write(root.join(format!("f{i:03}.txt")), "hello world\n").unwrap();
    }
    let reg_path = data.join("meta.db");
    {
        let registry = Registry::open(&reg_path).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let cfg = Config {
            include_roots: vec![root.clone()],
            ..Default::default()
        };
        let mut scanner =
            Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));
        let progress = scanner.scan(std::slice::from_ref(&root), |_| {}).unwrap();
        assert_eq!(progress.files_indexed, n as u64);
        assert!(!scanner.registry().in_batch(), "no dangling transaction after scan");
        assert!(
            scanner.batch_counts.0 >= 2,
            "COMMIT_EVERY+50 ops must span more than one batch: {:?}",
            scanner.batch_counts
        );
        assert_eq!(
            scanner.batch_counts.0, scanner.batch_counts.1,
            "every begun batch was committed"
        );
    }
    let fresh = Registry::open(&reg_path).unwrap();
    assert_eq!(fresh.count_files().unwrap(), n, "fresh connection sees all rows");
    let _ = std::fs::remove_dir_all(&base);
}

/// #278: the single-file entry points (watcher update, watcher-style
/// commit, remove, forced re-extract) stay autocommit and never leave an
/// open transaction behind.
#[test]
fn single_file_entry_points_leave_no_open_transaction() {
    let base =
        std::env::temp_dir().join(format!("rstxt-batch-single-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("corpus");
    let data = base.join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let file = root.join("a.txt");
    std::fs::write(&file, "hello world").unwrap();
    let reg_path = data.join("meta.db");
    let registry = Registry::open(&reg_path).unwrap();
    let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));

    assert_eq!(scanner.update_if_changed(&file).unwrap(), UpdateOutcome::Indexed);
    assert!(!scanner.registry().in_batch(), "update_if_changed leaves no tx");
    scanner.commit().unwrap();
    assert!(!scanner.registry().in_batch(), "commit leaves no tx");
    let _ = scanner.reextract_with_password(&file, Some("pw"));
    assert!(!scanner.registry().in_batch(), "forced re-extract leaves no tx");
    assert!(scanner.remove_file(&file).unwrap());
    assert!(!scanner.registry().in_batch(), "remove leaves no tx");

    let fresh = Registry::open(&reg_path).unwrap();
    assert_eq!(fresh.count_files().unwrap(), 0, "all changes are committed");
    let _ = std::fs::remove_dir_all(&base);
}

fn plugin_host_for(
    base: &std::path::Path,
    plugins: &[(&str, &str, &str)],
) -> (Arc<PluginHost>, std::path::PathBuf) {
    let plugins_root = base.join("plugins");
    for (id, mode, reply) in plugins {
        let dir = mock_plugin_support::install_mock_plugin(&plugins_root, id, mode);
        mock_plugin_support::set_reply(&dir, reply);
    }
    let log = base.join("logs").join("plugins.log");
    let discovered = rstxt_plugins::discover(&plugins_root, &log);
    let mut settings = std::collections::BTreeMap::new();
    for (id, _, _) in plugins {
        settings.insert(
            (*id).to_string(),
            rstxt_plugins::PluginConfig {
                enabled: true,
                ..Default::default()
            },
        );
    }
    let host = Arc::new(PluginHost::new(discovered, &settings, log.clone()));
    (host, log)
}

/// #319: a plugin whose handshake fails is faulted + logged to
/// plugins.log. Its claimed paths are skipped: neither `files` nor the
/// coverage ledger (`unsupported_file` / `unsupported_ext`) gets a row,
/// and the scan is not blocked.
#[test]
fn plugin_handshake_fault_writes_no_files_or_coverage_rows() {
    let base = std::env::temp_dir()
        .join(format!("rstxt-plugin-fault-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let corpus = base.join("corpus");
    let data = base.join("data");
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let (host, plugins_log) = plugin_host_for(&base, &[("ocr", "bad_version", "")]);

    let first = corpus.join("shot.rstxtimg");
    let second = corpus.join("other.rstxtimg");
    std::fs::write(&first, b"fake image").unwrap();
    std::fs::write(&second, b"other image").unwrap();

    let registry = Registry::open(&data.join("meta.db")).unwrap();
    let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let cfg = Config {
        include_roots: vec![corpus.clone()],
        ..Default::default()
    };
    let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"))
        .with_plugins(host.clone());

    scanner.begin_plugin_batch();
    let outcome = scanner.extract_and_store(&first, 1, 10, None, None).unwrap_or_else(|_| panic!("extract_and_store failed"));
    assert_eq!(outcome, UpdateOutcome::Ignored, "faulted plugin path skipped");
    let outcome = scanner.extract_and_store(&second, 1, 11, None, None).unwrap_or_else(|_| panic!("extract_and_store failed"));
    assert_eq!(
        outcome,
        UpdateOutcome::Ignored,
        "already-faulted plugin keeps skipping without coverage"
    );
    scanner.end_plugin_batch();

    assert_eq!(scanner.registry().count_files().unwrap(), 0, "no files row");
    assert_eq!(
        scanner.registry().count_unsupported_files().unwrap(),
        0,
        "no coverage row"
    );
    assert!(scanner.registry().list_unsupported_exts().unwrap().is_empty());
    assert!(scanner.registry().list_failed().unwrap().is_empty());

    let log = std::fs::read_to_string(&plugins_log).unwrap();
    assert!(log.contains("plugin ocr faulted"), "{log}");
    assert!(log.contains("protocol mismatch"), "{log}");
    let plugin_dir = base.join("plugins").join("ocr");
    assert!(
        mock_plugin_support::read_lines(&plugin_dir, "requests.log").is_empty(),
        "handshake failure never reaches a request"
    );
    assert_eq!(
        mock_plugin_support::read_lines(&plugin_dir, "starts.log").len(),
        1,
        "faulted plugin is disabled for the service lifetime"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// #319 seam/lifecycle only: the scanner batch boundary brackets the lazy
/// plugin process (one spawn reused across a batch, one-shot outside).
#[test]
fn plugin_batch_lifecycle_is_driven_by_scanner_and_stops_at_batch_end() {
    let base = std::env::temp_dir().join(format!("rstxt-plugin-lifecycle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (corpus, data) = (base.join("corpus"), base.join("data"));
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let (host, _log) = plugin_host_for(&base, &[("ocr", "ok", "derived text")]);
    let one = corpus.join("one.rstxtimg");
    let two = corpus.join("two.rstxtimg");
    std::fs::write(&one, b"one").unwrap();
    std::fs::write(&two, b"two").unwrap();
    let plugin_dir = base.join("plugins").join("ocr");
    let registry = Registry::open(&data.join("meta.db")).unwrap();
    let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let cfg = Config { include_roots: vec![corpus.clone()], ..Default::default() };
    let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"))
        .with_plugins(host);
    assert!(mock_plugin_support::read_lines(&plugin_dir, "starts.log").is_empty());
    scanner.begin_plugin_batch();
    for file in [&one, &two] {
        let outcome = scanner
            .extract_and_store(file, 1, 3, None, None)
            .unwrap_or_else(|_| panic!("extract_and_store failed"));
        assert_eq!(outcome, UpdateOutcome::Indexed);
    }
    assert_eq!(mock_plugin_support::read_lines(&plugin_dir, "starts.log").len(), 1);
    assert_eq!(mock_plugin_support::read_lines(&plugin_dir, "requests.log").len(), 2);
    scanner.end_plugin_batch();
    let outcome = scanner
        .extract_and_store(&one, 2, 3, None, None)
        .unwrap_or_else(|_| panic!("extract_and_store failed"));
    assert_eq!(outcome, UpdateOutcome::Indexed);
    assert_eq!(mock_plugin_support::read_lines(&plugin_dir, "starts.log").len(), 2);
    drop(scanner);
    let _ = std::fs::remove_dir_all(&base);
}

fn scanner_for_host(
    base: &std::path::Path,
    host: Arc<PluginHost>,
) -> (Scanner, tantivy::IndexReader, PathBuf) {
    let corpus = base.join("corpus");
    let data = base.join("data");
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let registry = Registry::open(&data.join("meta.db")).unwrap();
    let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
    let reader = index.reader().unwrap();
    let indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    let cfg = Config { include_roots: vec![corpus.clone()], ..Default::default() };
    let scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"))
        .with_plugins(host);
    (scanner, reader, corpus)
}

fn scanner_with_plugin(
    base: &std::path::Path,
    plugins: &[(&str, &str, &str)],
) -> (Scanner, tantivy::IndexReader, PathBuf) {
    let (host, _log) = plugin_host_for(base, plugins);
    scanner_for_host(base, host)
}

fn fresh_registry(base: &std::path::Path) -> Registry {
    Registry::open(&base.join("data").join("meta.db")).unwrap()
}

/// #320: an image with no built-in extractor, claimed by a plugin, gets
/// derived text as the leading labeled shard. Preview and search read
/// that shard through the unchanged core APIs.
#[test]
fn derived_text_is_leading_labeled_shard_and_is_searchable() {
    let base = std::env::temp_dir()
        .join(format!("rstxt-derived-image-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (mut scanner, reader, corpus) =
        scanner_with_plugin(&base, &[("ocr", "ok", "派生正文关键词")]);
    let file = corpus.join("shot.rstxtimg");
    std::fs::write(&file, b"not readable as text").unwrap();
    let path = file.to_string_lossy().into_owned();

    assert_eq!(
        scanner.extract_and_store(&file, 1, 20, None, None)
            .unwrap_or_else(|_| panic!("extract_and_store failed")),
        UpdateOutcome::Indexed
    );
    scanner.commit().unwrap();
    reader.reload().unwrap();

    let shards = rstxt_core::indexer::get_stored_shards(&reader, &path, 16).unwrap();
    assert_eq!(shards.len(), 2, "{shards:?}");
    assert_eq!(shards[0].ordinal, 0);
    assert_eq!(shards[0].label, "ocr", "source label is the plugin id");
    assert_eq!(shards[0].text, "派生正文关键词");
    assert_eq!(shards[1].ordinal, 1);
    assert_eq!(shards[1].label, "");
    assert_eq!(shards[1].text, "", "image has no built-in body");
    assert_eq!(
        rstxt_core::indexer::get_stored_content(&reader, &path).as_deref(),
        Some("派生正文关键词")
    );

    let hits = rstxt_core::search::search(
        &reader,
        "派生正文",
        &rstxt_core::search::SearchOptions::default(),
    )
    .unwrap();
    assert!(hits.iter().any(|h| h.path == path), "derived text must be searchable");

    let reg = fresh_registry(&base);
    let rec = reg.get(&path).unwrap().unwrap();
    assert_eq!(rec.status, FileStatus::Indexed);
    assert!(!rec.no_text_layer);
    assert_eq!(reg.count_unsupported_files().unwrap(), 0, "no coverage row");
    assert!(reg.list_failed().unwrap().is_empty(), "no failure row");
    let _ = std::fs::remove_dir_all(&base);
}

/// #320/#324: a scanned PDF with no_text_layer=1 is filtered on the
/// already-extracted signal, never re-parsed; its derived text drives
/// preview + search from the leading shard.
#[test]
fn scanned_pdf_derived_text_drives_preview_and_search() {
    let base = std::env::temp_dir()
        .join(format!("rstxt-derived-pdf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (mut scanner, reader, corpus) =
        scanner_with_plugin(&base, &[("ocr", "ok", "扫描件派生正文")]);
    let file = corpus.join("scan.pdf");
    std::fs::write(&file, b"%PDF-1.4 fake").unwrap();
    let path = file.to_string_lossy().into_owned();

    let outcome = scanner
        .store_extracted(
            &file,
            1,
            13,
            None,
            Ok(rstxt_parsers::Extracted {
                text: String::new(),
                truncated: false,
                no_text_layer: true,
            }),
        )
        .unwrap_or_else(|_| panic!("store_extracted failed"));
    assert_eq!(outcome, UpdateOutcome::Indexed);
    scanner.commit().unwrap();
    reader.reload().unwrap();

    let shards = rstxt_core::indexer::get_stored_shards(&reader, &path, 16).unwrap();
    assert_eq!(shards.len(), 2, "{shards:?}");
    assert_eq!(shards[0].ordinal, 0);
    assert_eq!(shards[0].label, "ocr");
    assert_eq!(shards[0].text, "扫描件派生正文");
    assert_eq!(shards[1].ordinal, 1);
    assert_eq!(shards[1].label, "");
    assert_eq!(shards[1].text, "");

    let preview = rstxt_core::preview::preview_of(&reader, &path, None);
    assert_eq!(preview.source, rstxt_core::preview::PreviewSource::Extract);
    assert_eq!(preview.text.as_deref(), Some("扫描件派生正文"));
    let hits = rstxt_core::search::search(
        &reader,
        "扫描件",
        &rstxt_core::search::SearchOptions::default(),
    )
    .unwrap();
    assert!(hits.iter().any(|h| h.path == path), "derived text must be searchable");

    let reg = fresh_registry(&base);
    let rec = reg.get(&path).unwrap().unwrap();
    assert_eq!(rec.status, FileStatus::Indexed);
    assert!(rec.no_text_layer, "scan signal carried into the files row");
    assert_eq!(reg.count_unsupported_files().unwrap(), 0, "never a coverage row");
    let _ = std::fs::remove_dir_all(&base);
}

/// #320: with several plugins claiming one path, shards stack in discovery
/// order (id-sorted) and each keeps its own id label.
#[test]
fn multiple_plugins_keep_stable_shard_order_and_labels() {
    let base = std::env::temp_dir()
        .join(format!("rstxt-derived-multi-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (mut scanner, reader, corpus) = scanner_with_plugin(
        &base,
        &[("alpha", "ok", "甲派生"), ("beta", "ok", "乙派生")],
    );
    let file = corpus.join("many.rstxtimg");
    std::fs::write(&file, b"image bytes").unwrap();
    let path = file.to_string_lossy().into_owned();

    assert_eq!(
        scanner.extract_and_store(&file, 1, 11, None, None)
            .unwrap_or_else(|_| panic!("extract_and_store failed")),
        UpdateOutcome::Indexed
    );
    scanner.commit().unwrap();
    reader.reload().unwrap();

    let shards = rstxt_core::indexer::get_stored_shards(&reader, &path, 16).unwrap();
    assert_eq!(shards.len(), 3, "{shards:?}");
    let got: Vec<(i64, &str, &str)> = shards
        .iter()
        .map(|s| (s.ordinal, s.label.as_str(), s.text.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![(0, "alpha", "甲派生"), (1, "beta", "乙派生"), (2, "", "")]
    );
    for id in ["alpha", "beta"] {
        let dir = base.join("plugins").join(id);
        assert_eq!(
            mock_plugin_support::read_lines(&dir, "requests.log").len(),
            1,
            "{id} derived exactly once"
        );
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// #320/#316: an unknown engine code falls back to Parse, the detail
/// carries the plugin id, and the failed row never shares the coverage
/// ledger with the unsupported row that existed for the same path.
#[test]
fn plugin_unknown_code_falls_back_to_parse_without_coverage_overlap() {
    let base = std::env::temp_dir().join(format!("rstxt-derived-error-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let corpus = base.join("corpus");
    let data = base.join("data");
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let file = corpus.join("shot.rstxtimg");
    std::fs::write(&file, b"image bytes").unwrap();
    let path = file.to_string_lossy().into_owned();

    // Before a plugin claims the path it is an unsupported file.
    {
        let registry = Registry::open(&data.join("meta.db")).unwrap();
        let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let cfg = Config { include_roots: vec![corpus.clone()], ..Default::default() };
        let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));
        assert_eq!(
            scanner.extract_and_store(&file, 1, 11, None, None)
            .unwrap_or_else(|_| panic!("extract_and_store failed")),
            UpdateOutcome::Unsupported
        );
        scanner.commit().unwrap();
    }
    let reg = fresh_registry(&base);
    assert_eq!(reg.count_unsupported_files().unwrap(), 1);
    assert_eq!(reg.count_failed().unwrap(), 0);

    // A plugin now claims the path and reports an unknown error code.
    let (mut scanner, reader, plugin_corpus) =
        scanner_with_plugin(&base, &[("ocr", "error_unknown", "")]);
    let file = plugin_corpus.join("shot.rstxtimg");
    assert_eq!(
        scanner.extract_and_store(&file, 1, 11, None, None)
            .unwrap_or_else(|_| panic!("extract_and_store failed")),
        UpdateOutcome::Failed
    );
    scanner.commit().unwrap();
    reader.reload().unwrap();

    let reg = fresh_registry(&base);
    let rec = reg.get(&path).unwrap().unwrap();
    assert_eq!(rec.status, FileStatus::Failed(FailReason::Parse), "unknown code -> Parse");
    assert_eq!(rec.fail_detail.as_deref(), Some("[ocr] WHAT: unknown code"));
    assert_eq!(reg.count_failed().unwrap(), 1);
    assert_eq!(reg.count_unsupported_files().unwrap(), 0, "two ledgers stay disjoint");
    assert!(reg.list_unsupported_exts().unwrap().is_empty());
    assert!(reg.list_unsupported_files().unwrap().is_empty());
    assert!(
        rstxt_core::indexer::get_stored_shards(&reader, &path, 16).is_none(),
        "a failed file is never indexed"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// #320/#324 invariant: a claimed text/Office/PDF path that still has a
/// built-in body never reaches derive, and its single-shard shape, preview
/// and snippet are byte-for-byte the built-in ones.
#[test]
fn built_in_bodies_are_never_derived_and_keep_single_shard_shape() {
    let base = std::env::temp_dir()
        .join(format!("rstxt-no-derive-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let plugins_root = base.join("plugins");
    let dir = mock_plugin_support::install_mock_plugin(&plugins_root, "ocr", "ok");
    mock_plugin_support::set_reply(&dir, "SHOULD_NOT_APPEAR");
    let manifest = std::fs::read_to_string(dir.join("manifest.toml")).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        manifest.replace(
            r#"extensions = ["rstxtimg", "pdf"]"#,
            r#"extensions = ["txt", "pdf", "docx"]"#,
        ),
    )
    .unwrap();
    let log = base.join("logs").join("plugins.log");
    let discovered = rstxt_plugins::discover(&plugins_root, &log);
    let settings = std::collections::BTreeMap::from([(
        "ocr".to_string(),
        rstxt_plugins::PluginConfig { enabled: true, ..Default::default() },
    )]);
    let host = Arc::new(PluginHost::new(discovered, &settings, log));
    let (mut scanner, reader, corpus) = scanner_for_host(&base, host);

    let txt = corpus.join("a.txt");
    let pdf = corpus.join("b.pdf");
    let docx = corpus.join("c.docx");
    std::fs::write(&txt, "北京天安门 普通文本").unwrap();
    std::fs::write(&pdf, b"%PDF-1.4 fake").unwrap();
    std::fs::write(&docx, b"PK fake").unwrap();
    let txt_path = txt.to_string_lossy().into_owned();
    let pdf_path = pdf.to_string_lossy().into_owned();
    let docx_path = docx.to_string_lossy().into_owned();

    assert_eq!(
        scanner.extract_and_store(&txt, 1, 30, None, None)
            .unwrap_or_else(|_| panic!("extract_and_store failed")),
        UpdateOutcome::Indexed
    );
    for (file, body) in [(&pdf, "PDF 文本层正文"), (&docx, "Office 正文")] {
        assert_eq!(
            scanner
                .store_extracted(
                    file,
                    1,
                    9,
                    None,
                    Ok(rstxt_parsers::Extracted {
                        text: body.to_string(),
                        truncated: false,
                        no_text_layer: false,
                    }),
                )
                .unwrap_or_else(|_| panic!("store_extracted failed")),
            UpdateOutcome::Indexed
        );
    }
    scanner.commit().unwrap();
    reader.reload().unwrap();

    assert!(
        mock_plugin_support::read_lines(&dir, "requests.log").is_empty(),
        "built-in bodies never call derive"
    );
    assert!(mock_plugin_support::read_lines(&dir, "starts.log").is_empty());

    for (path, body) in [
        (txt_path.as_str(), "北京天安门 普通文本"),
        (pdf_path.as_str(), "PDF 文本层正文"),
        (docx_path.as_str(), "Office 正文"),
    ] {
        let shards = rstxt_core::indexer::get_stored_shards(&reader, path, 16).unwrap();
        assert_eq!(shards.len(), 1, "{path}: {shards:?}");
        assert_eq!(shards[0].ordinal, 0);
        assert_eq!(shards[0].label, "");
        assert_eq!(shards[0].text, body);
    }

    let txt_preview = rstxt_core::preview::preview_of(&reader, &txt_path, None);
    assert_eq!(txt_preview.source, rstxt_core::preview::PreviewSource::Disk);
    assert_eq!(txt_preview.text.as_deref(), Some("北京天安门 普通文本"));
    let pdf_preview = rstxt_core::preview::preview_of(&reader, &pdf_path, None);
    assert_eq!(pdf_preview.text.as_deref(), Some("PDF 文本层正文"));
    let _ = std::fs::remove_dir_all(&base);
}

/// #320 invariant: with no plugin host attached at all, the built-in path
/// keeps the exact single-shard shape and preview.
#[test]
fn no_plugin_text_file_keeps_legacy_single_shard_shape() {
    let base = std::env::temp_dir()
        .join(format!("rstxt-no-plugin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let corpus = base.join("corpus");
    let data = base.join("data");
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let file = corpus.join("a.txt");
    std::fs::write(&file, "北京天安门 普通文本").unwrap();
    let path = file.to_string_lossy().into_owned();
    let registry = Registry::open(&data.join("meta.db")).unwrap();
    let index = rstxt_core::schema::open_index_or_create(&data.join("index")).unwrap();
    let reader = index.reader().unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let cfg = Config { include_roots: vec![corpus], ..Default::default() };
    let mut scanner = Scanner::new(registry, indexer, cfg, data.join("scan-failures.log"));
    assert_eq!(
        scanner.extract_and_store(&file, 1, 30, None, None)
            .unwrap_or_else(|_| panic!("extract_and_store failed")),
        UpdateOutcome::Indexed
    );
    scanner.commit().unwrap();
    reader.reload().unwrap();

    let shards = rstxt_core::indexer::get_stored_shards(&reader, &path, 16).unwrap();
    assert_eq!(shards.len(), 1, "{shards:?}");
    assert_eq!(shards[0].ordinal, 0);
    assert_eq!(shards[0].label, "");
    assert_eq!(shards[0].text, "北京天安门 普通文本");
    assert_eq!(
        rstxt_core::indexer::get_stored_content(&reader, &path).as_deref(),
        Some("北京天安门 普通文本")
    );
    let preview = rstxt_core::preview::preview_of(&reader, &path, None);
    assert_eq!(preview.source, rstxt_core::preview::PreviewSource::Disk);
    assert_eq!(preview.text.as_deref(), Some("北京天安门 普通文本"));
    let _ = std::fs::remove_dir_all(&base);
}

/// #329 review fix: a scanned PDF whose OCR derive fails must keep
/// no_text_layer=1 in its failure row so claimed_old_files can retry it;
/// encrypted, corrupt and text-layer PDF failures stay unclaimed.
#[test]
fn ocr_failed_scanned_pdf_keeps_no_text_layer_and_is_claimed_for_retry() {
    use crate::service::queries::claimed_old_files;
    use rstxt_parsers::ExtractError;
    use rstxt_plugins::manifest::PluginManifest;
    use rstxt_plugins::PluginClaim;

    let base = std::env::temp_dir()
        .join(format!("rstxt-ocr-failed-pdf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (mut scanner, _reader, corpus) =
        scanner_with_plugin(&base, &[("ocr", "error_unknown", "")]);

    let scan = corpus.join("scan.pdf");
    let encrypted = corpus.join("encrypted.pdf");
    let broken = corpus.join("broken.pdf");
    let text = corpus.join("text.pdf");
    for file in [&scan, &encrypted, &broken, &text] {
        std::fs::write(file, b"%PDF-1.4 fake").unwrap();
    }
    scanner.begin_plugin_batch();
    assert_eq!(
        scanner
            .store_extracted(
                &scan,
                1,
                13,
                None,
                Ok(rstxt_parsers::Extracted {
                    text: String::new(),
                    truncated: false,
                    no_text_layer: true,
                }),
            )
            .unwrap_or_else(|_| panic!("store_extracted failed")),
        UpdateOutcome::Failed,
        "OCR engine error on a scanned PDF fails the file"
    );
    assert_eq!(
        scanner
            .store_extracted(&encrypted, 1, 13, None, Err(ExtractError::Encrypted))
            .unwrap_or_else(|_| panic!("store_extracted failed")),
        UpdateOutcome::Failed
    );
    assert_eq!(
        scanner
            .store_extracted(
                &broken,
                1,
                13,
                None,
                Err(ExtractError::Parse("broken pdf".into()))
            )
            .unwrap_or_else(|_| panic!("store_extracted failed")),
        UpdateOutcome::Failed
    );
    assert_eq!(
        scanner
            .store_extracted(
                &text,
                1,
                13,
                None,
                Ok(rstxt_parsers::Extracted {
                    text: "有文本层正文".into(),
                    truncated: false,
                    no_text_layer: false,
                }),
            )
            .unwrap_or_else(|_| panic!("store_extracted failed")),
        UpdateOutcome::Indexed
    );
    scanner.end_plugin_batch();
    scanner.commit().unwrap();

    let reg = fresh_registry(&base);
    let scan_path = scan.to_string_lossy().into_owned();
    let row = reg.get(&scan_path).unwrap().unwrap();
    assert_eq!(row.status, FileStatus::Failed(FailReason::Parse));
    assert!(row.no_text_layer, "failed OCR row must keep the scanned-PDF signal");
    for file in [&encrypted, &broken, &text] {
        let row = reg.get(&file.to_string_lossy()).unwrap().unwrap();
        assert!(!row.no_text_layer, "{} must not carry no_text_layer", file.display());
    }
    assert_eq!(reg.list_failed().unwrap().len(), 3);

    let manifest: PluginManifest = toml::from_str(r#"id = "ocr"
version = "0.1.0"
protocol_version = 1
executable = "mock"

[claims]
extensions = ["rstxtimg"]
categories = ["pdf"]
no_text_layer = true
"#).unwrap();
    let claim = PluginClaim::new(&manifest);
    assert_eq!(
        claimed_old_files(&reg, &claim).unwrap(),
        vec![std::path::PathBuf::from(scan_path)],
        "only the failed scanned PDF is claimed for old-file retry"
    );
    let _ = std::fs::remove_dir_all(&base);
}
