//! #67 — the `skip_hidden` half of the 过滤与设置 manual item, as an integration
//! test over real temp directories (no touching of a real `~/.rstxt/`).
//!
//! What the hand test did: put a dotfile-ish path in a scanned directory, flip
//! the 隐藏文件 switch, rescan, and look at the results. What this pins down:
//! the switch reaches the scanner, hidden *directories* are pruned while it is
//! on, turning it off admits their contents, and a second rescan of the same
//! tree is idempotent (no duplicates, no drift) — which is what 「重扫后一致」
//! meant by hand.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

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
    drop(service);

    let registry = Registry::open(&w.data.join("meta.db")).unwrap();
    let rows = registry
        .list()
        .unwrap()
        .iter()
        .map(|r| Path::new(&r.path).file_name().unwrap().to_string_lossy().into_owned())
        .collect();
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
fn hidden_root_dotfile_is_indexed_regardless_of_the_flag_known_divergence() {
    // KNOWN DIVERGENCE (#67 bug ticket): `Config::skip_hidden` is documented as
    // "skip any path component starting with `.`", but the scan loop only applies
    // it to *directories* (`should_descend`); `should_skip_file` never looks at
    // the flag. So a root-level dotfile is indexed even while the switch is on.
    // This test pins the current behaviour so the fix has a ready-made
    // expectation to flip — do NOT read it as "this is correct".
    let w = world("dotfile");
    let (hits_on, _) = scan_and_read(&w, true);
    assert!(
        hits_on.contains(".dotfile.md"),
        "today .dotfile.md is indexed even with skip_hidden=true (divergence), got {hits_on:?}"
    );
    let (hits_off, _) = scan_and_read(&w, false);
    assert!(
        hits_off.contains(".dotfile.md"),
        "and it stays indexed with skip_hidden=false — the flag changes nothing for it, got {hits_off:?}"
    );
}