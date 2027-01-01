//! #67 — the `skip_hidden` half of the 过滤与设置 manual item, as an integration
//! test over real temp directories (no touching of a real `~/.rstxt/`).
//!
//! What the hand test did: put a dotfile-ish path in a scanned directory, flip
//! the 隐藏文件 switch, rescan, and look at the results. What this pins down:
//! the switch reaches the scanner, hidden *directories* are pruned while it is
//! on, turning it off admits their contents, and a second rescan of the same
//! tree is idempotent (no duplicates, no drift) — which is what 「重扫后一致」
//! meant by hand. Since 票 #81 the same switch also governs file names, so a
//! root-level `.dotfile` follows every flip of the flag instead of being
//! indexed either way.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rstxt_core::registry::Registry;
use rstxt_core::search::{search, SearchOptions};
use rstxt_service::config::Config;
use rstxt_service::service::Service;
use tantivy::Index;

/// Shared by every fixture file so one query returns exactly the indexed set.
const WORD: &str = "hiddenprobe";

struct World {
    root: PathBuf,
    data: PathBuf,
}

fn world(tag: &str) -> World {
    let base = std::env::temp_dir().join(format!("rstxt-hidden-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("root");
    let data = base.join("data");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("visible.md"), format!("{WORD} visible")).unwrap();
    fs::create_dir_all(root.join(".hidden")).unwrap();
    fs::write(
        root.join(".hidden/inside.md"),
        format!("{WORD} inside-hidden-dir"),
    )
    .unwrap();
    fs::write(root.join(".dotfile.md"), format!("{WORD} root-dotfile")).unwrap();
    World { root, data }
}

/// What an end user would see: file names of everything matching [`WORD`].
/// Opens its own index handle, so it also works while a service is running
/// (票 #81 notify test polls this mid-watch).
fn hit_names(w: &World) -> BTreeSet<String> {
    let index = Index::open_in_dir(w.data.join("index")).expect("open index dir");
    rstxt_core::schema::register_tokenizers(&index); // per-handle registry
    let reader = index.reader().unwrap();
    reader.reload().unwrap();
    let hits = search(&reader, WORD, &SearchOptions::default())
        .unwrap()
        .into_iter()
        .map(|h| h.name)
        .collect();
    drop(reader);
    hits
}

/// File names of every registry row (the index must agree with these).
fn registry_names(w: &World) -> BTreeSet<String> {
    let registry = Registry::open(&w.data.join("meta.db")).unwrap();
    registry
        .list()
        .unwrap()
        .iter()
        .map(|r| Path::new(&r.path).file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

/// Scan once with the given `skip_hidden` flag, wait for the scan to settle, and
/// report what an end user would see (search hits) plus the registry rows.
fn scan_and_read(w: &World, skip_hidden: bool) -> (BTreeSet<String>, BTreeSet<String>) {
    let cfg = Config {
        include_roots: vec![w.root.clone()],
        skip_hidden,
        ..Default::default()
    };
    let service = Service::start_in(cfg, vec![w.root.clone()], &w.data, |_| {})
        .expect("service start");
    assert!(service.wait_idle(Duration::from_secs(20)), "scan finishes");

    let hits = hit_names(w);
    drop(service);

    let rows = registry_names(w);
    (hits, rows)
}

#[test]
fn skip_hidden_on_prunes_hidden_directories_from_hits_and_registry() {
    let w = world("on");
    let (hits, rows) = scan_and_read(&w, true);

    assert!(
        hits.contains("visible.md"),
        "the plain file is always indexed, got {hits:?}"
    );
    assert!(
        !hits.contains("inside.md"),
        "隐藏文件=on must prune .hidden/ before anything under it is extracted, got {hits:?}"
    );
    assert!(
        !rows.iter().any(|r| r == "inside.md"),
        "a pruned path must leave no registry row behind either, got {rows:?}"
    );
}

#[test]
fn skip_hidden_off_admits_hidden_dir_contents_and_rescan_stays_identical() {
    let w = world("off");
    let (hits_on, _) = scan_and_read(&w, true);
    assert!(
        !hits_on.contains("inside.md"),
        "precondition: hidden dir is out of reach while the flag is on"
    );

    // Turning the switch off must bring the hidden directory's contents back…
    let (hits_off, rows_off) = scan_and_read(&w, false);
    assert!(
        hits_off.contains("inside.md"),
        "skip_hidden=false must descend into .hidden/ and index it, got {hits_off:?}"
    );
    assert!(
        rows_off.contains("inside.md"),
        "and the registry must agree with the index, got {rows_off:?}"
    );
    assert!(
        hits_off.contains("visible.md"),
        "previously indexed files must survive the flip, got {hits_off:?}"
    );

    // …and a second rescan of the same tree must change nothing: 「重扫后一致」.
    let (hits_again, rows_again) = scan_and_read(&w, false);
    assert_eq!(hits_again, hits_off, "rescan must not drift or duplicate hits");
    assert_eq!(rows_again, rows_off, "rescan must not duplicate registry rows");
}

#[test]
fn skip_hidden_off_admits_a_hidden_nested_file_inside_a_visible_dir() {
    // The flag prunes *path components*, so a dot-directory nested under a plain
    // directory goes away with it — the case a hand test can easily miss because
    // the top-level walk looks unaffected.
    let w = world("nested");
    fs::create_dir_all(w.root.join("sub/.deep")).unwrap();
    fs::write(
        w.root.join("sub/.deep/buried.md"),
        format!("{WORD} buried"),
    )
    .unwrap();

    let (_, _) = scan_and_read(&w, true); // first pass with the flag on
    let (hits_off, _) = scan_and_read(&w, false);
    assert!(
        hits_off.contains("buried.md"),
        "nested hidden dir is pruned while skip_hidden=on and admitted once off, got {hits_off:?}"
    );
}

#[test]
fn hidden_root_dotfile_follows_skip_hidden() {
    // 票 #81: the switch governs file *names* too, so a root-level `.dotfile`
    // must behave exactly like `.hidden/x.txt`: out of hits and registry while
    // the switch is on, back in once it is off, and swept away again if the
    // switch is turned back on (规则即语义 — the walk never sees it).
    let w = world("dotfile");

    let (hits_on, rows_on) = scan_and_read(&w, true);
    assert!(
        !hits_on.contains(".dotfile.md"),
        "skip_hidden=true must keep the root-level dotfile out of search results, got {hits_on:?}"
    );
    assert!(
        !rows_on.contains(".dotfile.md"),
        "…and out of the registry too, got {rows_on:?}"
    );
    assert!(
        !hits_on.contains("inside.md"),
        "precondition: hidden dir stays pruned while the flag is on, got {hits_on:?}"
    );
    assert!(
        hits_on.contains("visible.md"),
        "the plain file is always indexed, got {hits_on:?}"
    );

    let (hits_off, rows_off) = scan_and_read(&w, false);
    assert!(
        hits_off.contains(".dotfile.md"),
        "skip_hidden=false must admit the root-level dotfile, got {hits_off:?}"
    );
    assert!(
        rows_off.contains(".dotfile.md"),
        "and the registry must agree with the index, got {rows_off:?}"
    );
    assert!(
        hits_off.contains("inside.md"),
        "hidden dir contents come back with the flag off, got {hits_off:?}"
    );

    // Flipping back on must sweep both away — a rule change is only real if
    // the next full pass enforces it on already-indexed paths.
    let (hits_again, rows_again) = scan_and_read(&w, true);
    assert!(
        !hits_again.contains(".dotfile.md"),
        "turning the switch back on must drop the dotfile again, got {hits_again:?}"
    );
    assert!(
        !rows_again.contains(".dotfile.md"),
        "…registry row included, got {rows_again:?}"
    );
    assert!(
        !hits_again.contains("inside.md"),
        "hidden dir contents are swept too, got {hits_again:?}"
    );
    assert!(
        hits_again.contains("visible.md"),
        "visible files must survive every flip, got {hits_again:?}"
    );
}

/// 票 #81, the second half: the walk is not the only way in. A notify event
/// for a root-level dotfile — or for anything under a hidden dir — must reach
/// the same verdict `should_skip_file` would have reached, because both funnel
/// through `Scanner::update_if_changed`.
#[test]
fn notify_events_for_hidden_paths_never_reach_the_index() {
    let w = world("notify-hidden");
    let cfg = Config {
        include_roots: vec![w.root.clone()],
        skip_hidden: true,
        ..Config::default()
    };
    let service = Service::start_in(cfg, vec![w.root.clone()], &w.data, |_| {})
        .expect("service start");
    assert!(service.wait_idle(Duration::from_secs(20)), "initial scan settles");

    // Positive control: the plain file rides the very same watcher batch, so
    // the negative assertions below cannot be explained by "watcher asleep".
    let live = w.root.join("live.txt");
    fs::write(&live, format!("{WORD} watcher-is-alive")).unwrap();
    fs::write(w.root.join(".dotfile.md"), format!("{WORD} root-dotfile-live")).unwrap();
    fs::write(w.root.join(".hidden/inside.md"), format!("{WORD} inside-live")).unwrap();

    // Windows' ReadDirectoryChangesW can drop a single create event under CI
    // load (or deliver it before a short debounce window). Re-arm `live.txt`
    // with a fresh signature every ~700ms — longer than the 500ms debounce so
    // a quiet period still drains — until the watcher proves it is alive. The
    // hidden files are written once, so every re-arm only reinforces the same
    // positive control; the final negative assertions are unchanged.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut poke = 0usize;
    let mut last_poke = Instant::now();
    while !hit_names(&w).contains("live.txt") {
        assert!(
            Instant::now() < deadline,
            "positive control: the plain file must be indexed by the watcher"
        );
        if last_poke.elapsed() >= Duration::from_millis(700) {
            poke += 1;
            fs::write(&live, format!("{WORD} watcher-is-alive #{poke}")).unwrap();
            last_poke = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Same 500ms debounce bucket as `live.txt`, plus slack for the drain tick.
    std::thread::sleep(Duration::from_millis(1500));

    let hits = hit_names(&w);
    let rows = registry_names(&w);
    assert!(
        !hits.contains(".dotfile.md"),
        "a notify event must not index a root-level dotfile while skip_hidden=on, got {hits:?}"
    );
    assert!(
        !rows.contains(".dotfile.md"),
        "…and it must not leave a registry row either, got {rows:?}"
    );
    assert!(
        !hits.contains("inside.md"),
        "a notify event under a hidden dir stays out too, got {hits:?}"
    );
    assert!(
        !rows.contains("inside.md"),
        "…registry agrees, got {rows:?}"
    );
    assert!(
        hits.contains("live.txt") && hits.contains("visible.md"),
        "visible files keep flowing through the watcher, got {hits:?}"
    );

    drop(service);
}