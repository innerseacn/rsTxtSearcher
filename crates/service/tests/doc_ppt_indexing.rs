//! #97: the doc/ppt manual checklist item, automated end to end.
//!
//! The scenario the checklist asks a human to run: drop legacy Office samples
//! into a scan root, scan, and search. This runs it headlessly on a temp root
//! with the committed corpus (`fixtures/corpus/office/{doc,ppt}/`). What it
//! pins:
//!
//! - `cjk_doc.doc` (Word 97 binary) is searchable *including* the CP1252
//!   compressed piece — before #97 its正文 never left the OLE container.
//! - `cjk_slides.ppt` is searchable through all three text atom kinds
//!   (TextChars / TextBytes / CString).
//! - `encrypted.{doc,ppt}` (password-protected) fail *loudly* since #129, each
//!   under its own `fail_reason = 'encrypted'` (加密, not 解析失败); `legacy.doc`
//!   (Word 6/95) stays a silent coverage skip — no reader exists at all.
//! - `garbage.{doc,ppt}` (wrong magic) and an over-gate `.doc` fail *loudly*
//!   (registry `status=failed` + reason + failure log), never silently.
//!
//! Extraction-level counterparts live in `crates/parsers/src/ole.rs`.

use std::fs;
use std::path::{Path, PathBuf};

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FailReason, FileStatus, Registry};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, snippet_for_path, SearchOptions};
use rstxt_service::config::Config;
use rstxt_service::scanner::{ScanProgress, Scanner};
use tantivy::Index;

/// The #97 size gate, mirrored from `crates/parsers/src/ole.rs`
/// (`OLE_MAX_FILE_BYTES`); the sparse sample is one byte past it.
const OLE_GATE: u64 = 128 * 1024 * 1024;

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
        let root = std::env::temp_dir().join(format!("rstxt-doc-ppt-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let registry = Registry::open(&root.join("meta.db")).unwrap();
        let index = Index::create_in_ram(build_schema());
        register_tokenizers(&index);
        let reader = index.reader().unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let failures_log =
            std::env::temp_dir().join(format!("rstxt-doc-ppt-{}-{tag}.failures.log", std::process::id()));
        let _ = fs::remove_file(&failures_log);
        let scanner = Scanner::new(registry, indexer, Config::default(), failures_log.clone());
        World {
            root,
            failures_log,
            reader,
            scanner,
        }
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

    fn registered(&self, path: &Path) -> Option<FileStatus> {
        self.scanner
            .registry()
            .get(&path.to_string_lossy())
            .expect("registry read")
            .map(|r| r.status)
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

/// A `.doc` one byte past the extraction gate. Sparse on purpose: `set_len`
/// makes it instant, and the scanner only ever stats it (the gate refuses it
/// before any read, so its zeroes are never parsed).
fn write_oversized(path: &Path) {
    let file = fs::File::create(path).unwrap();
    file.set_len(OLE_GATE + 1).unwrap();
}

/// The checklist scenario verbatim: doc/ppt samples in one scan root, one
/// scan, then a query per searchable file and a row check per refused one.
#[test]
fn doc_ppt_corpus_is_indexed_searchable_and_refusals_are_visible() {
    let mut w = World::new("corpus");
    let doc = w.copy_fixture("office/doc/cjk_doc.doc", "cjk_doc.doc");
    let ppt = w.copy_fixture("office/ppt/cjk_slides.ppt", "cjk_slides.ppt");
    let encrypted_doc = w.copy_fixture("office/doc/encrypted.doc", "encrypted.doc");
    let legacy_doc = w.copy_fixture("office/doc/legacy.doc", "legacy.doc");
    let garbage_doc = w.copy_fixture("office/doc/garbage.doc", "garbage.doc");
    let encrypted_ppt = w.copy_fixture("office/ppt/encrypted.ppt", "encrypted.ppt");
    let garbage_ppt = w.copy_fixture("office/ppt/garbage.ppt", "garbage.ppt");
    let oversized = w.root.join("oversized.doc");
    write_oversized(&oversized);

    let progress = w.scan();

    // Nothing may be dropped quietly: eight files in, every one accounted for.
    assert_eq!(progress.files_seen, 8, "all eight files reach the scanner");
    assert_eq!(
        progress.files_indexed, 2,
        "the well-formed doc/ppt must be indexed: {progress:?}"
    );
    assert_eq!(
        progress.files_failed, 5,
        "two wrong-magic samples, the over-gate doc and the two encrypted \
         office files are failures: {progress:?}"
    );
    assert_eq!(
        progress.files_unsupported, 1,
        "only Word 6/95 has no reader at all"
    );

    // ① the well-formed samples are searchable, each term disjoint from every
    // other file so a hit can only come from the file under test.
    w.assert_only("办公室文档", &doc, "doc 正文（UTF-16LE piece）");
    w.assert_only("compressed", &doc, "doc 正文（CP1252/fCompressed piece）");
    w.assert_only("quoted", &doc, "CP1252 piece 内弯引号里的词");
    w.assert_only("会议纪要", &ppt, "ppt TextCharsAtom");
    w.assert_only("budget", &ppt, "ppt TextBytesAtom");
    w.assert_only("备注", &ppt, "ppt CString");

    // ② the excerpt a human reads first is clean text, not mojibake.
    let snip = w.snippet_for("办公室文档", &doc);
    assert!(snip.contains("办公室文档"), "snippet text: {snip:?}");
    assert!(!snip.contains('\u{FFFD}'), "no replacement char: {snip:?}");

    // ③ password-protected documents carry a `files` row under their own
    // reason since #129 (#97 had them vanish into the coverage ledger);
    // Word 6/95 stays a bare skip — no reader exists, password or not.
    assert_eq!(
        w.registered(&encrypted_doc),
        Some(FileStatus::Failed(FailReason::Encrypted)),
        "an encrypted doc is 加密, and visible"
    );
    assert_eq!(
        w.registered(&encrypted_ppt),
        Some(FileStatus::Failed(FailReason::Encrypted)),
        "an encrypted ppt is 加密, and visible"
    );
    assert_eq!(
        w.registered(&legacy_doc),
        None,
        "Word 6/95 is 不支持, not a failure"
    );

    // ④ refusals are loud: a row with a reason and a human-readable log line.
    let record = w
        .scanner
        .registry()
        .get(&garbage_doc.to_string_lossy())
        .expect("registry read")
        .expect("the wrong-magic doc has a row");
    assert_eq!(
        record.status,
        FileStatus::Failed(FailReason::Parse),
        "wrong magic is a parse failure"
    );
    assert!(
        record.fail_detail.is_some(),
        "the failed row carries the parser's reason"
    );
    assert_eq!(
        w.registered(&oversized),
        Some(FileStatus::Failed(FailReason::TooLarge)),
        "the over-gate doc is declined before it is read"
    );
    assert_eq!(
        w.failed(),
        vec![
            encrypted_doc.to_string_lossy().to_string(),
            encrypted_ppt.to_string_lossy().to_string(),
            garbage_doc.to_string_lossy().to_string(),
            garbage_ppt.to_string_lossy().to_string(),
            oversized.to_string_lossy().to_string(),
        ],
        "exactly the five refused files list as failed, nothing else"
    );

    let log = fs::read_to_string(&w.failures_log).expect("the failure log must exist");
    assert!(log.contains("garbage.doc"), "log names the file: {log}");
    assert!(log.contains("parse:"), "log carries the reason: {log}");
    assert!(log.contains("oversized.doc"), "log names the over-gate file: {log}");
    assert!(log.contains("too large"), "log carries the reason: {log}");
    assert!(log.contains("encrypted.doc"), "log names the encrypted file: {log}");
    assert!(
        log.contains("encrypted: password required"),
        "the encrypted files carry their own reason: {log}"
    );

    // Refused bytes leave no content behind — not even the marker strings
    // both garbage samples share.
    assert!(
        w.hits("container").is_empty(),
        "a refused file must leave no content in the index"
    );

    // ⑤ a second pass re-extracts nothing: the two indexed files and the five
    // failed rows all come back unchanged; the skip stays a skip.
    let again = w.scan();
    assert_eq!(again.files_indexed, 0, "rescan re-indexes nothing: {again:?}");
    assert_eq!(again.files_failed, 0, "rescan re-fails nothing: {again:?}");
    assert_eq!(
        again.files_skipped, 7,
        "two indexed + five failed rows are unchanged: {again:?}"
    );
}
