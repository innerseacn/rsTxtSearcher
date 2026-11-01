//! 票 #98 integration tests: the coverage report over temp directories —
//! unsupported formats roll up per extension, drill down to the exact files
//! behind each count, and never share a path with the failure report.
//!
//! The samples are written as raw bytes in a temp dir (`.rtf` / `.zip` / `.eml`
//! / `.dwg` need no generator: a format we cannot read is *by definition* not
//! read at all), so nothing here touches `fixtures/corpus/`.

use std::fs;
use std::path::{Path, PathBuf};

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileStatus, Registry, UnsupportedExt};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_service::config::Config;
use rstxt_service::scanner::{ScanProgress, Scanner};
use tantivy::Index;

struct World {
    root: PathBuf,
    scanner: Scanner,
}

fn failure_log(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("rstxt-cov-log-{}-{tag}.log", std::process::id()))
}

fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("rstxt-cov-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let registry = Registry::open(&root.join("meta.db")).unwrap();
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    // outside the scan root: here the data dir IS the scan root (#51)
    let scanner = Scanner::new(registry, indexer, Config::default(), failure_log(tag));
    World { root, scanner }
}

impl World {
    fn scan(&mut self) -> ScanProgress {
        let roots = vec![self.root.clone()];
        let mut last = ScanProgress::default();
        self.scanner.scan(&roots, |p| last = p.clone()).unwrap();
        last
    }

    fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        path
    }

    fn rollup(&self) -> Vec<UnsupportedExt> {
        self.scanner.registry().list_unsupported_exts().unwrap()
    }

    fn counts(&self) -> Vec<(String, usize)> {
        self.rollup()
            .into_iter()
            .map(|e| (e.ext, e.count))
            .collect()
    }

    fn drill(&self, ext: &str) -> Vec<String> {
        self.scanner
            .registry()
            .unsupported_files(ext, 0, 1000)
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect()
    }

    fn failed(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .scanner
            .registry()
            .list_failed()
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
        v.sort();
        v
    }

    fn unsupported_paths(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .scanner
            .registry()
            .list_unsupported_files()
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        v.sort();
        v
    }
}

fn counts_by_ext(v: &[UnsupportedExt]) -> Vec<(String, usize)> {
    v.iter().map(|e| (e.ext.clone(), e.count)).collect()
}

/// A `.txt` with a NUL in the sniff window: inside the whitelist, but not
/// decodable → a *failure*, never a coverage row.
fn binary_txt() -> Vec<u8> {
    let mut v = b"hello ".to_vec();
    v.push(0);
    v.extend_from_slice(b"world");
    v
}

#[test]
fn unsupported_formats_roll_up_per_extension_and_drill_down_to_the_same_files() {
    let mut w = world("rollup");
    for name in ["a.rtf", "b.rtf", "c.rtf"] {
        w.write(name, b"{\\rtf1\\ansi hello}");
    }
    w.write("one.zip", b"PK\x03\x04rest");
    w.write("two.zip", b"PK\x03\x04rest");
    w.write("mail.eml", b"From: a@b\r\nSubject: x\r\n\r\nbody\r\n");
    w.write("plan.dwg", b"AC1015 not ours");
    let broken = w.write("broken.txt", &binary_txt());
    w.write("good.txt", b"plain text with searchable words");

    let progress = w.scan();

    // the aggregate the panel headlines
    assert_eq!(
        w.counts(),
        vec![
            ("rtf".into(), 3),
            ("zip".into(), 2),
            ("dwg".into(), 1),
            ("eml".into(), 1),
        ],
        "four extensions, seven files, biggest first, ties by extension"
    );
    assert_eq!(
        w.scanner.registry().count_unsupported_files().unwrap(),
        7,
        "the rollup total equals the file table"
    );
    assert_eq!(progress.files_unsupported, 7, "progress counts coverage rows");
    assert_eq!(progress.unsupported_exts, 4, "…and their distinct extensions");
    assert_eq!(
        progress.files_failed, 1,
        "the binary .txt is a failure, and only a failure: {progress:?}"
    );
    assert_eq!(progress.files_indexed, 1, "the good .txt still indexes");

    // the drilldown behind each row is exactly as many files as the row claims
    for (ext, count) in w.counts() {
        assert_eq!(
            w.drill(&ext).len(),
            count,
            "drilldown size matches the aggregate for {ext}"
        );
    }
    assert_eq!(
        w.drill("rtf"),
        vec![
            w.root.join("a.rtf").to_string_lossy().into_owned(),
            w.root.join("b.rtf").to_string_lossy().into_owned(),
            w.root.join("c.rtf").to_string_lossy().into_owned(),
        ],
        "path-ordered"
    );

    // the two ledgers are disjoint — neither the same path twice, nor one
    // ledger's count borrowing from the other
    assert_eq!(
        w.failed(),
        vec![broken.to_string_lossy().into_owned()],
        "only the undecodable whitelist file failed"
    );
    let failed = w.failed();
    for path in w.unsupported_paths() {
        assert!(
            !failed.contains(&path),
            "{path} is in both reports — the ledgers must never cross-bill"
        );
        assert!(
            w.scanner.registry().get(&path).unwrap().is_none(),
            "{path} must not have a row in `files` at all"
        );
    }

    // the failure row carries its own timestamp (票 #98)
    let record = w
        .scanner
        .registry()
        .get(&broken.to_string_lossy())
        .unwrap()
        .unwrap();
    assert!(matches!(record.status, FileStatus::Failed(_)));
    assert!(
        record.failed_at.is_some_and(|t| t > 1_700_000_000),
        "the failure row is stamped: {:?}",
        record.failed_at
    );

    // an unsupported file keeps its own mtime and the sighting time beside it
    let rtf = w.scanner.registry().unsupported_files("rtf", 0, 1).unwrap()[0].clone();
    assert!(rtf.mtime > 1_700_000_000, "the file's own stamp");
    assert!(rtf.seen_at >= rtf.mtime, "seen_at is when we looked");
    assert!(w.rollup().iter().all(|e| e.last_seen >= rtf.mtime));
}

#[test]
fn a_rescan_that_changes_nothing_leaves_both_reports_alone() {
    let mut w = world("rescan");
    for name in ["a.rtf", "b.rtf", "c.zip"] {
        w.write(name, b"payload");
    }
    w.write("broken.txt", &binary_txt());

    let first = w.scan();
    assert_eq!(counts_by_ext(&w.rollup()).len(), 2);
    let before: Vec<String> = w.drill("rtf");

    let second = w.scan();
    assert_eq!(
        w.counts(),
        vec![("rtf".into(), 2), ("zip".into(), 1)],
        "an unchanged file seen again is still one file"
    );
    assert_eq!(w.drill("rtf"), before);
    assert_eq!(w.failed().len(), 1, "and still exactly one failure");
    assert_eq!(
        first.files_unsupported, second.files_unsupported,
        "both passes see the same unsupported files"
    );
}

#[test]
fn deleting_an_unsupported_file_shrinks_the_rollup_and_the_extension_can_disappear() {
    let mut w = world("delete");
    for name in ["a.rtf", "b.rtf", "c.zip"] {
        w.write(name, b"payload");
    }
    w.scan();
    assert_eq!(w.counts(), vec![("rtf".into(), 2), ("zip".into(), 1)]);

    let gone = w.root.join("a.rtf");
    fs::remove_file(&gone).unwrap();

    // a notify delete event: the same call a watcher makes. It reports "not
    // indexed" (an .rtf never had a `files` row) but still drops the coverage row.
    assert!(
        !w.scanner.remove_file(&gone).unwrap(),
        "an unsupported file was never in the index"
    );
    assert_eq!(w.counts(), vec![("rtf".into(), 1), ("zip".into(), 1)]);
    assert_eq!(w.drill("rtf"), vec![w.root.join("b.rtf").to_string_lossy().into_owned()]);

    // …and the batch sweep agrees, for a file deleted while the app was closed
    fs::remove_file(w.root.join("b.rtf")).unwrap();
    let progress = w.scan();
    assert_eq!(
        w.counts(),
        vec![("zip".into(), 1)],
        "the emptied extension is gone from the rollup"
    );
    assert_eq!(progress.files_unsupported_removed, 1);
    assert_eq!(progress.files_removed, 0, "…and is not booked as an indexed removal");
    assert_eq!(
        w.scanner.registry().count_unsupported_files().unwrap(),
        1
    );
}

#[test]
fn a_file_that_stops_being_unsupported_leaves_the_coverage_ledger() {
    let mut w = world("heal");
    let path = w.write("later.txt", b"\x00 not decodable yet");
    w.scan();
    assert_eq!(w.failed(), vec![path.to_string_lossy().into_owned()]);
    assert!(
        w.unsupported_paths().is_empty(),
        "a whitelist file that failed is not a coverage row"
    );

    fs::write(&path, b"now perfectly decodable text").unwrap();
    let progress = w.scan();
    assert!(w.failed().is_empty(), "the failure row is replaced");
    assert!(
        w.unsupported_paths().is_empty(),
        "still nothing in the coverage ledger"
    );
    assert_eq!(progress.files_indexed, 1);
}

#[test]
fn an_unsupported_file_nested_deep_is_reported_under_its_extension() {
    let mut w = world("nested");
    w.write("sub/dir/deep/report.eml", b"From: a@b\r\n\r\nbody\r\n");
    w.scan();
    assert_eq!(w.counts(), vec![("eml".into(), 1)]);
    assert_eq!(w.drill("eml").len(), 1);
    assert_eq!(
        w.scanner.registry().count_unsupported_files().unwrap(),
        1,
        "the rollup is the single source of the drilldown size"
    );
}

#[test]
fn an_encrypted_office_file_is_a_failure_row_in_its_own_group_not_a_coverage_row() {
    // #97 put encrypted doc/ppt in the coverage ledger ("no path without the
    // password"); #129 corrected that — the path exists, the key does not, and
    // a supported format must not vanish from both reports. The file now gets
    // a `files` row with `fail_reason = 'encrypted'`, and the coverage ledger
    // keeps none of it.
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("fixtures/corpus/office/doc/encrypted.doc");
    if !fixture.exists() {
        eprintln!("skipping: {} is not built", fixture.display());
        return;
    }
    let mut w = world("encrypted");
    let doc = w.root.join("encrypted.doc");
    fs::copy(&fixture, &doc).unwrap();
    // an encrypted doc is a *supported* extension, so the whitelist gate must
    // not see it — the refusal happens inside the extractor
    assert!(
        rstxt_parsers::is_extractable(&doc),
        "the gate lets .doc through; the extractor declines it"
    );

    let progress = w.scan();
    assert_eq!(progress.files_failed, 1, "a supported format we cannot open: {progress:?}");
    assert_eq!(
        progress.files_unsupported, 0,
        "the coverage ledger must not absorb it again"
    );
    assert!(w.counts().is_empty(), "no coverage rollup row");
    let failed = w.failed();
    assert_eq!(
        failed,
        vec![doc.to_string_lossy().into_owned()],
        "the failure ledger holds the file"
    );
    let record = w.scanner.registry().get(&doc.to_string_lossy()).unwrap().unwrap();
    assert_eq!(
        record.status,
        FileStatus::Failed(rstxt_core::registry::FailReason::Encrypted),
        "its own reason, not merged into parse"
    );
    assert!(
        rstxt_core::unindexed::UnindexedGroup::for_fail_reason(
            rstxt_core::registry::FailReason::Encrypted
        ) == rstxt_core::unindexed::UnindexedGroup::Encrypted,
        "the panel derives a 加密 group, not 解析失败"
    );
}