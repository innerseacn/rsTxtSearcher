//! Step 4 integration tests: Scanner over temp directories (explicit paths,
//! no RSTXT_HOME reliance).

use std::fs;
use std::path::PathBuf;

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::Registry;
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, SearchOptions};
use rstxt_service::config::Config;
use rstxt_service::scanner::{ScanProgress, Scanner};
use tantivy::Index;

struct World {
    root: PathBuf,
    reader: tantivy::IndexReader,
    scanner: Scanner,
}

fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("rstxt-scan-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let registry = Registry::open(&root.join("meta.db")).unwrap();
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
    let scanner = Scanner::new(
        registry,
        indexer,
        Config::default(),
        root.join("logs").join("scan-failures.log"),
    );
    World {
        root,
        reader,
        scanner,
    }
}

impl World {
    fn scan(&mut self) -> ScanProgress {
        let roots = vec![self.root.clone()];
        let mut last = ScanProgress {
            files_seen: 0,
            files_indexed: 0,
            files_skipped: 0,
            files_removed: 0,
            files_failed: 0,
            elapsed: std::time::Duration::ZERO,
            eta: None,
            done: false,
        };
        self.scanner
            .scan(&roots, |p| last = p.clone())
            .unwrap();
        self.reader.reload().unwrap();
        last
    }

    fn hits(&self, query: &str) -> Vec<String> {
        self.reader.reload().unwrap();
        let hits = search(&self.reader, query, &SearchOptions::default()).unwrap();
        let mut v: Vec<String> = hits.iter().map(|h| h.path.clone()).collect();
        v.sort();
        v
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
}

fn p(world: &World, rel: impl AsRef<std::path::Path>) -> PathBuf {
    world.root.join(rel)
}

#[test]
fn first_scan_indexes_only_allowed_files() {
    let mut w = world("first");
    fs::create_dir_all(w.root.join("sub")).unwrap();
    fs::create_dir_all(w.root.join("node_modules")).unwrap();
    fs::create_dir_all(w.root.join(".hidden")).unwrap();

    fs::write(p(&w, "a.txt"), "全文搜索测试内容").unwrap();
    fs::write(p(&w, "sub/b.rs"), "fn helper() {}").unwrap();
    fs::write(p(&w, "c.md"), "笔记内容").unwrap();
    fs::write(p(&w, "node_modules/junk.txt"), "不该入库node").unwrap();
    fs::write(p(&w, ".hidden/secret.txt"), "隐藏目录内容").unwrap();
    fs::write(p(&w, "notes.tmp"), "临时垃圾文件").unwrap();

    let progress = w.scan();

    assert_eq!(progress.files_seen, 3, "a.txt + sub/b.rs + c.md");
    assert_eq!(progress.files_indexed, 3);
    assert_eq!(progress.files_skipped, 0);
    assert!(progress.done);
    assert_eq!(w.registered().len(), 3);
    assert!(!w.registered().iter().any(|p| p.contains("junk")));
    assert!(!w.registered().iter().any(|p| p.contains("secret")));
    assert!(!w.registered().iter().any(|p| p.ends_with(".tmp")));

    assert!(!w.hits("全文搜索").is_empty(), "a.txt searchable");
    assert!(w.hits("不该入库node").is_empty(), "excluded dir not searchable");
}

#[test]
fn second_scan_skips_unchanged() {
    let mut w = world("rescan");
    fs::write(p(&w, "a.txt"), "内容甲").unwrap();
    fs::write(p(&w, "b.txt"), "内容乙").unwrap();

    let first = w.scan();
    assert_eq!(first.files_indexed, 2);

    let second = w.scan();
    assert_eq!(second.files_indexed, 0, "nothing changed");
    assert_eq!(second.files_skipped, 2);
    assert_eq!(second.files_removed, 0);
}

#[test]
fn modified_file_is_reindexed() {
    let mut w = world("modify");
    fs::write(p(&w, "a.txt"), "旧内容甲").unwrap();
    w.scan();
    assert!(!w.hits("旧内容甲").is_empty());

    // size change guarantees detection regardless of mtime granularity
    fs::write(p(&w, "a.txt"), "变更后的新内容 更长了 乙乙乙").unwrap();
    let progress = w.scan();

    assert_eq!(progress.files_indexed, 1);
    assert_eq!(progress.files_skipped, 0);
    assert!(!w.hits("变更后的新内容").is_empty(), "new content found");
    assert!(w.hits("旧内容甲").is_empty(), "old content replaced");
}

#[test]
fn deleted_file_is_swept() {
    let mut w = world("delete");
    fs::write(p(&w, "a.txt"), "保留内容").unwrap();
    fs::write(p(&w, "b.txt"), "将被删除的内容").unwrap();
    w.scan();
    assert_eq!(w.registered().len(), 2);

    fs::remove_file(p(&w, "b.txt")).unwrap();
    let progress = w.scan();

    assert_eq!(progress.files_removed, 1);
    assert_eq!(w.registered().len(), 1);
    assert!(w.hits("将被删除的内容").is_empty());
    assert!(!w.hits("保留内容").is_empty());
}

#[test]
fn file_turned_binary_is_removed_from_index() {
    let mut w = world("binary");
    fs::write(p(&w, "a.txt"), "原本是文本").unwrap();
    w.scan();
    assert_eq!(w.registered().len(), 1);

    fs::write(p(&w, "a.txt"), [0u8, 1, 2, 3, 0, 0, 9]).unwrap();
    let progress = w.scan();

    assert_eq!(progress.files_removed, 1, "extract fails -> double delete");
    assert!(w.registered().is_empty());
    assert!(w.hits("原本是文本").is_empty());
}

#[test]
fn empty_roots_scan_is_a_noop() {
    let mut w = world("noroots");
    fs::write(p(&w, "a.txt"), "内容").unwrap();
    let progress = w.scanner.scan(&[], |_| {}).unwrap();
    assert_eq!(progress.files_seen, 0);
    assert_eq!(progress.files_indexed, 0);
    assert!(progress.done);
}

#[test]
fn progress_reports_eta_after_total_hint_known() {
    let mut w = world("eta");
    for i in 0..5 {
        fs::write(p(&w, format!("f{i}.txt")), "内容内容").unwrap();
    }
    let first = w.scan();
    assert_eq!(first.files_indexed, 5);
    assert!(first.eta.is_none(), "first scan has no total hint -> eta None");
    let second = w.scan();
    assert_eq!(second.files_skipped, 5);
}

/// End-to-end proof that PDFs are no longer skipped: the fixture's only
/// character map is the predefined /UniGB-UCS2-H encoding, so a hit here means
/// the CID registry tables did their job.
#[test]
fn pdf_text_layer_is_indexed_and_searchable() {
    let mut w = world("pdf");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/corpus/pdf/cjk_predefined.pdf");
    fs::copy(&fixture, p(&w, "paper.pdf")).unwrap();

    let progress = w.scan();
    assert_eq!(progress.files_seen, 1);
    assert_eq!(progress.files_indexed, 1, "pdf must not be skipped");
    assert_eq!(w.registered().len(), 1);

    assert!(
        !w.hits("全文搜索引擎原理").is_empty(),
        "chinese text inside the pdf must be searchable"
    );
    assert!(
        !w.hits("北京地铁四号线").is_empty(),
        "second line of the same pdf"
    );
}

/// A declined file must be visible twice over — counted in the scan summary and
/// named with its reason in the failure log — and must leave nothing behind:
/// no registry row, no index entry. All-or-nothing is the contract (#51).
#[test]
fn a_declined_pdf_is_counted_logged_and_never_partially_indexed() {
    let mut w = world("declined");
    fs::write(p(&w, "good.txt"), "正常内容").unwrap();
    fs::write(p(&w, "broken.pdf"), "not a pdf at all").unwrap();

    let progress = w.scan();

    assert_eq!(progress.files_indexed, 1, "only the good file lands");
    assert_eq!(
        progress.files_failed, 1,
        "a declined file must be counted, not dropped: {progress:?}"
    );
    assert!(
        w.registered().iter().all(|p| !p.ends_with("broken.pdf")),
        "nothing half-written for a declined file: {:?}",
        w.registered()
    );
    assert!(
        w.hits("not a pdf at all").is_empty(),
        "declined file has no content"
    );
    let log = fs::read_to_string(w.root.join("logs").join("scan-failures.log"))
        .expect("the failure log must exist");
    assert!(log.contains("broken.pdf"), "log names the file: {log}");
    assert!(log.contains("parse:"), "log carries the reason: {log}");
}

/// A file that indexed fine and then stops extracting must be pulled *and*
/// recorded: an index row whose content silently went stale is worse than none.
#[test]
fn a_pdf_that_stops_extracting_is_removed_and_logged() {
    let mut w = world("decayed");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/corpus/pdf/cjk_predefined.pdf");
    fs::copy(&fixture, p(&w, "paper.pdf")).unwrap();
    w.scan();
    assert_eq!(w.registered().len(), 1);

    fs::write(p(&w, "paper.pdf"), "not a pdf any more").unwrap();
    let progress = w.scan();

    assert_eq!(progress.files_removed, 1);
    assert!(w.registered().is_empty(), "stale content must not linger");
    assert!(
        w.hits("全文搜索引擎原理").is_empty(),
        "old text unsearchable"
    );
    let log = fs::read_to_string(w.root.join("logs").join("scan-failures.log"))
        .expect("the failure log must exist");
    assert!(log.contains("paper.pdf"), "log names the file: {log}");
}
