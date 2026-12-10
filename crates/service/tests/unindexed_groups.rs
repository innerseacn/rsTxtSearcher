//! #129 integration: the 未索引文件 panel's five groups, derived read-time
//! from the two ledgers the scanner maintains.
//!
//! One scan over a root holding one file of every kind of "not in the index":
//! an encrypted workbook pair (BIFF FILEPASS .xls + the MS-OFFCRYPTO CFB an
//! encrypted .xlsx really is), a binary .txt (parse), a .zip (archive), a
//! .png (image) and an .eml (other unsupported). What it pins:
//!
//! - the five `summary` counts are exact and disjoint — no path counted twice,
//!   no group borrowing from another;
//! - encrypted files land in the *failure* ledger under their own
//!   `fail_reason = 'encrypted'`, never in `unsupported_file`;
//! - each group's drilldown returns exactly as many rows as its count says,
//!   with the fields that ledger owns (`reason`/`failed_at` vs `seen_at`);
//! - the two-ledger mutual exclusion invariant: a path is never on both sides.

use std::fs;
use std::path::PathBuf;

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileStatus, Registry};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, SearchOptions};
use rstxt_core::unindexed::{self, UnindexedGroup, UnindexedSource};
use rstxt_service::config::Config;
use rstxt_service::scanner::Scanner;
use tantivy::Index;

struct World {
    root: PathBuf,
    scanner: Scanner,
    /// Kept alongside the scanner so a test can prove the file name is still
    /// searchable after a scan (#299).
    index: Index,
}

fn failure_log(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("rstxt-unidx-log-{}-{tag}.log", std::process::id()))
}

fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("rstxt-unidx-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let registry = Registry::open(&root.join("meta.db")).unwrap();
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    let scanner = Scanner::new(registry, indexer, Config::default(), failure_log(tag));
    World {
        root,
        scanner,
        index,
    }
}

impl World {
    fn scan(&mut self) {
        let roots = vec![self.root.clone()];
        self.scanner.scan(&roots, |_| {}).unwrap();
    }

    fn copy_fixture(&self, rel: &str, name: &str) -> PathBuf {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/corpus")
            .join(rel);
        let dst = self.root.join(name);
        fs::copy(&src, &dst).unwrap();
        dst
    }

    fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(rel);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn summary(&self) -> Vec<(UnindexedGroup, usize)> {
        unindexed::summary(self.scanner.registry()).unwrap()
    }

    fn rows(&self, group: UnindexedGroup) -> Vec<unindexed::UnindexedFile> {
        unindexed::files(self.scanner.registry(), group, 0, 1000).unwrap()
    }

    /// Every path in the coverage ledger.
    fn coverage_paths(&self) -> Vec<String> {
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

#[test]
fn one_scan_fills_exactly_the_five_groups_and_keeps_the_ledgers_disjoint() {
    let mut w = world("groups");
    let locked_xls = w.copy_fixture("office/xls/encrypted.xls", "预算.xls");
    let locked_xlsx = w.copy_fixture("office/xlsx/encrypted.xlsx", "报表.xlsx");
    let binary = w.write("broken.txt", b"head\x00tail");
    let zip = w.write("bundle.zip", b"PK\x03\x04payload");
    let image = w.write("photo.png", b"\x89PNG\r\n\x1a\nnot really parsed");
    let other = w.write("mail.eml", b"From: a@b\r\nSubject: x\r\n\r\nbody\r\n");
    let good = w.write("notes.txt", "plain text with 搜索词".as_bytes());

    w.scan();

    // ① the five counts, display order: 解析失败 / 加密 / 压缩包 / 图片 / 其它
    assert_eq!(
        w.summary(),
        vec![
            (UnindexedGroup::Parse, 1),
            (UnindexedGroup::Encrypted, 2),
            (UnindexedGroup::Archive, 1),
            (UnindexedGroup::Image, 1),
            (UnindexedGroup::OtherUnsupported, 1),
        ],
        "one file per group, encrypted pair together"
    );

    // ② the encrypted pair sits in the failure ledger, under its own reason,
    // and never in the coverage ledger
    let encrypted = w.rows(UnindexedGroup::Encrypted);
    assert_eq!(
        encrypted.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
        vec![
            locked_xlsx.to_string_lossy().as_ref(),
            locked_xls.to_string_lossy().as_ref(),
        ],
        "path-ordered, both workbook shapes caught"
    );
    for row in &encrypted {
        assert_eq!(row.reason, Some("encrypted"), "{:?}", row.path);
        assert!(row.detail.is_some(), "the panel can show why");
        assert!(row.failed_at.is_some(), "…and when");
        assert!(row.seen_at.is_none(), "a failure row has no sighting time");
        let rec = w.scanner.registry().get(&row.path).unwrap().unwrap();
        assert!(
            rec.status.is_failed(),
            "status='failed' in meta.db for {}",
            row.path
        );
        assert!(
            w.scanner.registry().remove_unsupported(&row.path).unwrap().is_none(),
            "{} must not sit in the coverage ledger too",
            row.path
        );
    }

    // ③ the other groups keep the fields their ledger owns
    let parse = w.rows(UnindexedGroup::Parse);
    assert_eq!(parse.len(), 1);
    assert_eq!(parse[0].path, binary.to_string_lossy());
    assert_eq!(parse[0].reason, Some("parse"));
    let archive = w.rows(UnindexedGroup::Archive);
    assert_eq!(archive.len(), 1);
    assert_eq!(archive[0].path, zip.to_string_lossy());
    assert_eq!(archive[0].reason, None, "coverage rows carry no reason");
    assert!(archive[0].seen_at.is_some());
    let image_rows = w.rows(UnindexedGroup::Image);
    assert_eq!(image_rows.len(), 1);
    assert_eq!(image_rows[0].path, image.to_string_lossy());
    let others = w.rows(UnindexedGroup::OtherUnsupported);
    assert_eq!(others.len(), 1);
    assert_eq!(others[0].path, other.to_string_lossy());

    // ④ the good file is in neither report
    for group in [
        UnindexedGroup::Parse,
        UnindexedGroup::Encrypted,
        UnindexedGroup::Archive,
        UnindexedGroup::Image,
        UnindexedGroup::OtherUnsupported,
    ] {
        assert!(
            !w.rows(group).iter().any(|r| r.path == good.to_string_lossy()),
            "{good:?} is indexed — it belongs to no group"
        );
    }

    // ⑤ the two-ledger invariant, end to end: no path on both sides, and the
    // group counts still add up to ledgers' own totals
    let failed: Vec<String> = w
        .scanner
        .registry()
        .list_failed()
        .unwrap()
        .into_iter()
        .map(|r| r.path)
        .collect();
    for path in w.coverage_paths() {
        assert!(
            !failed.contains(&path),
            "{path} sits in both reports — the ledgers cross-billed"
        );
    }
    let failure_total = w.scanner.registry().count_failed().unwrap();
    let coverage_total = w.scanner.registry().count_unsupported_files().unwrap();
    let group_total: usize = w.summary().iter().map(|(_, n)| n).sum();
    assert_eq!(
        group_total,
        failure_total + coverage_total,
        "the five groups partition the two ledgers exactly"
    );
}

#[test]
fn a_rescan_that_changes_nothing_leaves_every_group_where_it_was() {
    let mut w = world("rescan");
    w.copy_fixture("office/xls/encrypted.xls", "locked.xls");
    w.write("bundle.zip", b"PK\x03\x04payload");
    w.write("broken.txt", b"head\x00tail");

    w.scan();
    let first = w.summary();

    w.scan();
    assert_eq!(w.summary(), first, "an unchanged root re-derives the same groups");
}

/// #299 (定案 A′): a scanned PDF stays indexed and searchable by file name,
/// but is visible in the image group with a distinct source marker. A blank
/// PDF (no image resource) must not be mistaken for a scan, and neither file
/// enters the coverage ledger.
#[test]
fn scanned_pdf_is_searchable_and_joins_the_image_group() {
    let mut w = world("scanned-pdf");
    let scan = w.copy_fixture("pdf/image_only.pdf", "扫描件.pdf");
    let blank = w.copy_fixture("pdf/blank_no_images.pdf", "空白.pdf");
    let scan_key = scan.to_string_lossy().into_owned();
    let blank_key = blank.to_string_lossy().into_owned();

    w.scan();

    let rec = w
        .scanner
        .registry()
        .get(&scan_key)
        .unwrap()
        .expect("the scan is registered");
    assert_eq!(rec.status, FileStatus::Indexed);
    assert!(rec.indexed_at.is_some());
    assert!(rec.no_text_layer, "the scanner carried the parse signal through");
    let blank_rec = w.scanner.registry().get(&blank_key).unwrap().unwrap();
    assert!(!blank_rec.no_text_layer, "no image resource means not a scan");

    // The file name is still searchable — the value 定案 A′ preserves.
    let reader = w.index.reader().unwrap();
    let hits = search(&reader, "扫描件.pdf", &SearchOptions::default()).unwrap();
    assert!(
        hits.iter().any(|h| h.path == scan_key),
        "a scanned PDF must still be findable by file name, got {:?}",
        hits.iter().map(|h| &h.path).collect::<Vec<_>>()
    );

    let image = w.rows(UnindexedGroup::Image);
    let image_count = w
        .summary()
        .into_iter()
        .find(|(g, _)| *g == UnindexedGroup::Image)
        .unwrap()
        .1;
    assert_eq!(image.len(), image_count, "count equals drilldown");
    assert!(image.iter().any(|r| {
        r.path == scan_key
            && r.source == UnindexedSource::NoTextLayer
            && r.seen_at.is_none()
    }));
    assert!(image.iter().all(|r| r.path != blank_key));

    assert!(w.coverage_paths().iter().all(|p| !p.ends_with(".pdf")));
}
