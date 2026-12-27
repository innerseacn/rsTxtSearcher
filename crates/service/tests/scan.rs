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

/// Where the scanner writes its failure log. Deliberately outside the scan root
/// (see `world`): in tests the data dir IS the scan root.
fn failure_log(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("rstxt-scan-log-{}-{tag}.log", std::process::id()))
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
    // The failure log lives *outside* the scan root: here the data dir IS the
    // scan root, so a log inside it would be picked up as a scanned file (#51).
    let scanner = Scanner::new(
        registry,
        indexer,
        Config::default(),
        failure_log(tag),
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
        self.scan_roots(&roots)
    }

    /// Same progress-capturing harness as `scan`, over explicit roots.
    fn scan_roots(&mut self, roots: &[PathBuf]) -> ScanProgress {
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
            cancelled: false,
            cancellable: true,
        };
        self.scanner
            .scan(roots, |p| last = p.clone())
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
fn csv_and_tsv_files_are_extracted_and_indexed() {
    let mut w = world("sheets");
    fs::write(p(&w, "名单.csv"), "姓名,职务\n张三,科长\n李四,主任\n").unwrap();
    fs::write(p(&w, "staff.tsv"), "name\tduty\nchen\tclerk\n").unwrap();
    // 白名单未放行的工作簿：无抽取器 → 整条忽略（不入库、不算失败，票 #41 明确不做）
    // 不支持的工作簿：无抽取器 → 整条忽略（不入库、不算失败）
    fs::write(p(&w, "表.ods"), b"fake ods data").unwrap();
    let progress = w.scan();

    assert_eq!(progress.files_indexed, 2, "csv + tsv pass the pipeline");
    assert!(w.failed().is_empty(), "no failures for the csv/tsv pair");
    assert_eq!(w.registered().len(), 2);
    assert!(!w.registered().iter().any(|p| p.ends_with(".ods")));

    assert!(!w.hits("科长").is_empty(), "csv cell searchable");
    assert!(!w.hits("clerk").is_empty(), "tsv cell searchable");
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
fn file_turned_binary_loses_index_entry_but_is_recorded_failed() {
    let mut w = world("binary");
    fs::write(p(&w, "a.txt"), "原本是文本").unwrap();
    w.scan();
    assert_eq!(w.registered().len(), 1);

    fs::write(p(&w, "a.txt"), [0u8, 1, 2, 3, 0, 0, 9]).unwrap();
    let progress = w.scan();

    // 失败要可上报（票 #41）：行留在 meta.db 里带 status=failed，
    // 只是旧文本从索引里消失——不能让搜索返回过期内容。
    assert_eq!(progress.files_failed, 1);
    assert_eq!(progress.files_errors, 0, "a parser refusal is not a scan error");
    assert_eq!(progress.files_removed, 0);
    assert_eq!(w.registered().len(), 1);
    assert!(w.failed().len() == 1, "failure recorded for the report");
    assert!(w.hits("原本是文本").is_empty());
}

#[test]
fn first_time_failure_is_recorded_and_not_retried_every_pass() {
    let mut w = world("failfirst");
    fs::write(p(&w, "bad.txt"), [0u8, 1, 2, 3, 0, 0, 9]).unwrap();
    fs::write(p(&w, "good.txt"), "正常内容").unwrap();

    let progress = w.scan();
    assert_eq!(progress.files_failed, 1);
    assert_eq!(progress.files_indexed, 1);
    let failed = w.failed();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].ends_with("bad.txt"), "bad.txt is the failed one");
    assert_eq!(w.hits("正常内容").len(), 1, "healthy file still indexed");

    // 签名未变的失败文件不再重试（Recoll 先例）：第二轮零动作。
    let again = w.scan();
    assert_eq!(again.files_failed, 0);
    assert_eq!(again.files_indexed, 0);
    assert_eq!(again.files_skipped, 2);
    assert_eq!(w.failed().len(), 1, "still exactly one recorded failure");
}

#[test]
fn repaired_file_clears_its_failure_row() {
    let mut w = world("repair");
    fs::write(p(&w, "a.txt"), [0u8, 1, 2, 3, 0, 0, 9]).unwrap();
    w.scan();
    assert_eq!(w.failed().len(), 1);

    fs::write(p(&w, "a.txt"), "修好了").unwrap();
    w.scan();

    assert!(w.failed().is_empty(), "failure cleared after repair");
    assert!(!w.hits("修好了").is_empty(), "repaired content is searchable");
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
    // Keep the registry DB — and the transient `meta.db-journal` SQLite writes
    // next to it during the walk — out of the scan root, exactly as the failure
    // log already is. The #209 pre-scan and the main walk must judge the same
    // file set: with the DB inside the root the pre-scan can count a `-journal`
    // file the walk never sees (`files_total = Some(6)` vs `files_seen = 5`),
    // which leaves work "remaining" at the final emit and produces a spurious
    // first-scan ETA. That made this test depend on thread arrival order.
    let corpus = p(&w, "corpus");
    fs::create_dir_all(&corpus).unwrap();
    for i in 0..5 {
        fs::write(corpus.join(format!("f{i}.txt")), "内容内容").unwrap();
    }
    let first = w.scan_roots(std::slice::from_ref(&corpus));
    assert_eq!(first.files_indexed, 5);
    // Candidate count == files_seen here, so both pre-scan race outcomes give
    // the same answer: total landed -> caught up (None); still pending ->
    // registry hint is 0 on a first scan (None).
    assert!(
        first.eta.is_none(),
        "first scan has no work left against its candidate total -> eta None: {first:?}"
    );
    let second = w.scan_roots(&[corpus]);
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

/// A declined file must be visible three ways — counted in the scan summary,
/// named with its reason in the failure log, and recorded in meta.db as
/// status=failed (#41) — and must leave no content behind in the index (#51).
/// All-or-nothing on content, never silent on the refusal.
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
    assert_eq!(
        progress.files_errors, 0,
        "a parser refusal is not a scan error: {progress:?}"
    );
    // Contract after merging #41 (registry-recorded failures) with #51 (never
    // silent): the declined file gets a meta.db row with status=failed — that
    // row is the queryable "this was declined" record the UI failure panel
    // lists (#41) — and no half-written content reaches the index.
    assert!(
        w.failed().iter().any(|p| p.ends_with("broken.pdf")),
        "a declined file is recorded as declined: {:?}",
        w.failed()
    );
    assert!(
        w.hits("not a pdf at all").is_empty(),
        "declined file has no content"
    );
    let log = fs::read_to_string(failure_log("declined")).expect("the failure log must exist");
    assert!(log.contains("broken.pdf"), "log names the file: {log}");
    assert!(log.contains("parse:"), "log carries the reason: {log}");
}

/// A file that indexed fine and then stops extracting must lose its stale
/// content *and* stay recorded as failed: an index row whose content silently
/// went stale is worse than none, and a vanished row hides the breakage.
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

    // Decay of a previously indexed file is recorded as a failure rather than a
    // plain removal (#41): the row survives with status=failed so the user can
    // see it, while the stale text leaves the index (files_removed stays 0 —
    // that's the same contract as file_turned_binary_loses_index_entry_but_is_recorded_failed).
    assert_eq!(progress.files_removed, 0);
    assert_eq!(progress.files_failed, 1);
    assert!(
        w.failed().iter().any(|p| p.ends_with("paper.pdf")),
        "decayed file stays visible as failed: {:?}",
        w.failed()
    );
    assert!(
        w.hits("全文搜索引擎原理").is_empty(),
        "old text unsearchable"
    );
    let log = fs::read_to_string(failure_log("decayed")).expect("the failure log must exist");
    assert!(log.contains("paper.pdf"), "log names the file: {log}");
}
