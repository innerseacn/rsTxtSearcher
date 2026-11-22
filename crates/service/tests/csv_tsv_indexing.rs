//! #63: the "csv/tsv 进索引" manual checklist item, automated end to end.
//!
//! The checklist used to require a human to drop four files into a scan root,
//! wait for a scan, and type queries into the UI. This runs the same scenario
//! headlessly: a temp scan root, one full scan, then searches against the real
//! index. What it pins:
//!
//! - `a.csv` (UTF-8) and `c.tsv` bodies are searchable — before #53 only the
//!   *filename* reached the index.
//! - `b.csv` (GBK) decodes through the `.txt` pipeline, so its Chinese is
//!   searchable and its snippet is readable, not mojibake.
//! - `d.xlsx` still takes the workbook path and stays searchable.
//! - an extension-less `foo` is `other` → no extractor → not indexed at all.
//!
//! Extraction-level counterparts live in
//! `crates/parsers/tests/csv_tsv_extraction.rs`.

use std::fs;
use std::path::{Path, PathBuf};

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::Registry;
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, snippet_for_path, SearchOptions};
use rstxt_service::config::Config;
use rstxt_service::scanner::{ScanProgress, Scanner};
use tantivy::Index;

/// A legacy-encoded (GBK) table. Byte-embedded so the expectation cannot drift
/// with a fixture regenerator; its UTF-8 form is `GBK_CSV_TEXT`.
const GBK_CSV_BYTES: &[u8] = &[
    0xB1, 0xE0, 0xBA, 0xC5, 0x2C, 0xC6, 0xB7, 0xC3, 0xFB, 0x2C, 0xC5, 0xFA, 0xB4, 0xCE, 0x2C, 0xD6,
    0xCA, 0xBC, 0xEC, 0xBD, 0xE1, 0xC2, 0xDB, 0x0A, 0x47, 0x57, 0x2D, 0x39, 0x30, 0x30, 0x31, 0x2C,
    0xC7, 0xE0, 0xBB, 0xA8, 0xB4, 0xC9, 0xC6, 0xBF, 0x2C, 0xB5, 0xDA, 0xC6, 0xDF, 0xC5, 0xFA, 0x2C,
    0xBA, 0xCF, 0xB8, 0xF1, 0xCE, 0xDE, 0xC1, 0xD1, 0x0A, 0x47, 0x57, 0x2D, 0x39, 0x30, 0x30, 0x32,
    0x2C, 0xD7, 0xCF, 0xC9, 0xB0, 0xB2, 0xE8, 0xBA, 0xF8, 0x2C, 0xB5, 0xDA, 0xC8, 0xFD, 0xC5, 0xFA,
    0x2C, 0xD3, 0xD4, 0xC3, 0xE6, 0xC7, 0xE1, 0xCE, 0xA2, 0xBF, 0xC4, 0xC5, 0xF6, 0x0A, 0x47, 0x57,
    0x2D, 0x39, 0x30, 0x30, 0x33, 0x2C, 0xD6, 0xF1, 0xB1, 0xE0, 0xB5, 0xC6, 0xC1, 0xFD, 0x2C, 0xB5,
    0xDA, 0xCA, 0xAE, 0xD2, 0xBB, 0xC5, 0xFA, 0x2C, 0xBA, 0xCF, 0xB8, 0xF1, 0x0A,
];

const GBK_CSV_TEXT: &str = "编号,品名,批次,质检结论\n\
GW-9001,青花瓷瓶,第七批,合格无裂\n\
GW-9002,紫砂茶壶,第三批,釉面轻微磕碰\n\
GW-9003,竹编灯笼,第十一批,合格\n";

/// Search terms are deliberately disjoint across the four files, so each query
/// must resolve to exactly one of them — a term that leaked into a second file
/// would turn "searchable" into a claim about the wrong file.
struct World {
    root: PathBuf,
    /// Tracked here so `Drop` can clean it up: the scanner does not hand the
    /// failure-log path back, and these tests must not change it.
    failures_log: PathBuf,
    reader: tantivy::IndexReader,
    scanner: Scanner,
}

impl World {
    /// A temp scan root that doubles as the data dir. The failure log is put
    /// *outside* it on purpose: a log inside the scan root would itself be
    /// scanned as a file (#51).
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("rstxt-sheets-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let registry = Registry::open(&root.join("meta.db")).unwrap();
        let index = Index::create_in_ram(build_schema());
        register_tokenizers(&index);
        let reader = index.reader().unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let failures_log = std::env::temp_dir().join(format!(
            "rstxt-sheets-{}-{tag}.failures.log",
            std::process::id()
        ));
        let _ = fs::remove_file(&failures_log);
        let scanner = Scanner::new(registry, indexer, Config::default(), failures_log.clone());
        World {
            root,
            failures_log,
            reader,
            scanner,
        }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn copy_fixture(&self, rel: &str, name: &str) -> PathBuf {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/corpus")
            .join(rel);
        let dst = self.root.join(name);
        fs::copy(&src, &dst).unwrap();
        dst
    }

    /// One full scan over the whole root, then make the new segments visible.
    fn scan(&mut self) -> ScanProgress {
        let roots = vec![self.root.clone()];
        let mut last = ScanProgress {
            files_seen: 0,
            files_total: None, // #209: candidate total pending in this test harness
            files_indexed: 0,
            files_skipped: 0,
            files_removed: 0,
            files_failed: 0,
            files_errors: 0,
            files_unsupported: 0,
            unsupported_exts: 0,
            files_unsupported_removed: 0,
            elapsed: std::time::Duration::ZERO,
            eta: None,
            done: false,
        };
        self.scanner.scan(&roots, |p| last = p.clone()).unwrap();
        self.reader.reload().unwrap();
        last
    }

    /// Sorted paths of every hit for `query`.
    fn hits(&self, query: &str) -> Vec<String> {
        self.reader.reload().unwrap();
        let hits = search(&self.reader, query, &SearchOptions::default()).unwrap();
        let mut v: Vec<String> = hits.iter().map(|h| h.path.clone()).collect();
        v.sort();
        v
    }

    /// Assert `query` resolves to exactly `expected` — nothing else, not even
    /// a sibling file that happens to share vocabulary.
    fn assert_only(&self, query: &str, expected: &Path, note: &str) {
        assert_eq!(
            self.hits(query),
            vec![expected.to_string_lossy().to_string()],
            "{note}: `{query}` must hit only {}",
            expected.display()
        );
    }

    /// Assert `query` hits `expected`, allowing other files to match too. Used
    /// where a control file deliberately shares its content with the subject.
    fn assert_hits(&self, query: &str, expected: &Path, note: &str) {
        assert!(
            self.hits(query).contains(&expected.to_string_lossy().to_string()),
            "{note}: `{query}` must hit {}",
            expected.display()
        );
    }

    fn registered(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .scanner
            .registry()
            .list()
            .unwrap()
            .iter()
            .map(|r| r.path.clone())
            .collect();
        v.sort();
        v
    }

    fn failed(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .scanner
            .registry()
            .list_failed()
            .unwrap()
            .iter()
            .map(|r| r.path.clone())
            .collect();
        v.sort();
        v
    }
    fn snippet_for(&self, query: &str, path: &Path) -> String {
        self.reader.reload().unwrap();
        let path_str = path.to_string_lossy();
        let snip = snippet_for_path(&self.reader, &path_str, query, &SearchOptions::default())
            .expect("reader is fine")
            .unwrap_or_else(|| panic!("no snippet for {query:?} in {}", path.display()));
        assert!(
            !snip.highlights.is_empty(),
            "snippet for {query:?} should mark the match"
        );
        snip.text
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_file(&self.failures_log);
    }
}

/// The checklist scenario verbatim: four table files plus an extension-less
/// file in one scan root, one scan, then a query per file.
#[test]
fn csv_tsv_xlsx_corpus_is_indexed_and_searchable() {
    let mut w = World::new("corpus");

    let a = w.write(
        "a.csv",
        "编号,负责人,状态\nPR-4401,高原,已归档\nPR-4402,马原,待复核\n".as_bytes(),
    );
    let b = w.write("b.csv", GBK_CSV_BYTES);
    let c = w.write(
        "c.tsv",
        "工单号\t描述\t状态\nTK-77\tauditledger 抽查\t完成\n".as_bytes(),
    );
    let d = w.copy_fixture("office/xlsx/cjk_rows10.xlsx", "d.xlsx");
    // ④ an extension-less, non-special name: `other`, so no extractor.
    let plain = w.write("foo", "这是一份没有扩展名的纯文本文件\n".as_bytes());

    let progress = w.scan();

    assert_eq!(progress.files_indexed, 4, "csv + gbk csv + tsv + xlsx");
    assert_eq!(progress.files_failed, 0, "none of these may fail");
    assert!(w.failed().is_empty(), "{:?}", w.failed());
    assert!(progress.done);

    let registered = w.registered();
    assert_eq!(registered.len(), 4, "four rows in meta.db");
    assert!(
        !registered.contains(&plain.to_string_lossy().to_string()),
        "extension-less file must not be registered: {registered:?}"
    );
    // Every search resolves to its own file, proving the *body* was indexed
    // rather than just the name.
    w.assert_only("高原", &a, "utf-8 csv body");
    w.assert_only("青花瓷瓶", &b, "gbk csv body");
    w.assert_only("auditledger", &c, "tsv body");
    w.assert_only("张伟", &d, "xlsx body");
}

/// Checklist item ②: the GBK file must be *readable*, not merely present. The
/// snippet is what the UI shows, so mojibake would be visible there even if a
/// loose search still matched.
#[test]
fn gbk_csv_hit_snippet_is_readable_chinese_not_mojibake() {
    let mut w = World::new("gbk");
    let b = w.write("b.csv", GBK_CSV_BYTES);
    // A control file with identical content in UTF-8: same rows, already fine.
    let utf8_twin = w.write("control.csv", GBK_CSV_TEXT.as_bytes());

    let progress = w.scan();
    assert_eq!(progress.files_indexed, 2, "gbk + utf8 twin both land");
    assert!(w.failed().is_empty(), "{:?}", w.failed());

    for (query, label) in [("青花瓷瓶", "product name"), ("紫砂茶壶", "second row")] {
        let snippet = w.snippet_for(query, &b);
        assert!(
            snippet.contains(query),
            "{label}: GBK snippet must contain {query:?}, got {snippet:?}"
        );
        assert!(
            !snippet.contains('\u{FFFD}'),
            "{label}: GBK snippet has replacement chars: {snippet:?}"
        );
    }

    // Same query, same text as the UTF-8 twin: the two snippets must agree.
    // If a wrong legacy codec had been guessed for the GBK file, the decoded
    // text would differ from the twin and the search would not land at all.
    let gbk_text = w.snippet_for("青花瓷瓶", &b);
    let utf8_text = w.snippet_for("青花瓷瓶", &utf8_twin);
    assert_eq!(
        gbk_text, utf8_text,
        "GBK and UTF-8 twins must decode to the same text"
    );

    // The whole table must be reachable, not just one row: read it back
    // through the extractor and compare byte for byte, then query cells that
    // sit in different rows and columns.
    let decoded = rstxt_parsers::extract(&b).unwrap().text;
    assert_eq!(decoded, GBK_CSV_TEXT, "indexed text must match the table");
    for term in ["编号", "品名", "批次", "GW-9001", "第七批", "合格无裂", "釉面轻微磕碰"] {
        w.assert_hits(term, &b, "gbk table cell");
    }
}

/// Checklist item ④ on its own: an extension-less file is skipped silently —
/// not indexed, not counted as a failure. The boundary is the category table,
/// so the control file pins that the skip is about the missing extension.
#[test]
fn extensionless_file_is_not_indexed() {
    let mut w = World::new("noext");
    let plain = w.write("foo", "无扩展名文件里的独特词 绝密内容\n".as_bytes());
    let makefile = w.write("Makefile", "all:\n\t@echo 极简编译标记\n".as_bytes());

    let progress = w.scan();

    assert!(
        !w.registered().contains(&plain.to_string_lossy().to_string()),
        "extension-less file must stay out of the index"
    );
    assert!(
        w.hits("绝密内容").is_empty(),
        "extension-less file content must not be searchable"
    );
    // Skipped, not failed: there is no extractor, which is not an error.
    assert!(w.failed().is_empty(), "{:?}", w.failed());
    assert_eq!(progress.files_failed, 0);
    // The control proves the walk really saw the directory — so the skip is a
    // category decision about `foo`, not the file being missed entirely.
    assert_eq!(w.registered().len(), 1, "only the Makefile lands");
    assert_eq!(w.registered()[0], makefile.to_string_lossy());
    w.assert_only("极简编译标记", &makefile, "Makefile control");
}

/// Body text must reach the index for the *whole* table, not just the rows a
/// parser might skip, and re-scanning must neither duplicate nor lose it.
#[test]
fn csv_body_text_survives_rescan_incrementally() {
    let mut w = World::new("rescan");
    let b = w.write("b.csv", GBK_CSV_BYTES);

    let first = w.scan();
    assert_eq!(first.files_indexed, 1);
    assert_eq!(w.registered().len(), 1, "one row, no duplicates");
    w.assert_only("合格无裂", &b, "last row of the gbk table");

    let second = w.scan();
    assert_eq!(second.files_indexed, 0, "unchanged file is skipped");
    assert_eq!(second.files_skipped, 1);
    assert_eq!(w.registered().len(), 1, "still one row");
    w.assert_only("合格无裂", &b, "body survives the rescan");
}