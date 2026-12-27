//! #51 at the pipeline layer: what the scanner + indexer do with PDFs that are
//! far past the old 2M character cap, and with a PDF that cannot be read at all.
//! Both halves of the manual checklist item land here:
//!
//! ① the *tail* of a huge PDF is searchable — the document is indexed whole,
//! not shortened at some cap (latin and CJK) — and ② a broken PDF is visible
//! three ways (counted in the scan summary, named with its reason in the failure
//! log, recorded in meta.db as `status=failed`) instead of silently vanishing.
//!
//! The stress samples are generated per run by the deterministic generator in
//! `scripts/` — never committed (millions of characters do not belong in git) and
//! never left next to its output (it would land in the scan root). The
//! extraction-level twin, which checks the same documents' *text* with a budget
//! no machine can outrun, is `stress_pdf_past_the_old_character_cap_keeps_its_tail`
//! and `stress_cjk_pdf_decodes_its_tail_without_mojibake` in
//! `crates/parsers/src/pdf.rs`.
//!
//! Everything here lives in a per-process temp dir; the real `~/.rstxt/` is
//! never touched.
//!
//! One test, one scan, on purpose: the production `PDF_TIMEOUT` is 5s and a
//! debug build needs ~2s per sample, so letting two samples extract side by side
//! would have them time each other out (verified — that is how this file failed
//! its first full-workspace run).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FailReason, FileStatus, Registry};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, SearchOptions};
use rstxt_service::config::Config;
use rstxt_service::scanner::{ScanProgress, Scanner};
use tantivy::Index;

struct World {
    root: PathBuf,
    reader: tantivy::IndexReader,
    scanner: Scanner,
    failures_log: PathBuf,
}

impl World {
    fn new(tag: &str) -> World {
        let base =
            std::env::temp_dir().join(format!("rstxt-pdf-stress-{}-{tag}", std::process::id()));
        let root = base.join("root");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&root).unwrap();

        // The failure log lives *outside* the scan root: here the data dir is the
        // scan root, so a log inside it would be picked up as a scanned file (#51).
        let failures_log =
            std::env::temp_dir().join(format!("rstxt-pdf-stress-log-{}-{tag}.log", std::process::id()));
        let _ = fs::remove_file(&failures_log);

        let registry = Registry::open(&base.join("meta.db")).unwrap();
        let index = Index::create_in_ram(build_schema());
        register_tokenizers(&index);
        let reader = index.reader().unwrap();
        let indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let scanner = Scanner::new(registry, indexer, Config::default(), failures_log.clone());
        World {
            root,
            reader,
            scanner,
            failures_log,
        }
    }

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
            elapsed: Duration::ZERO,
            eta: None,
            done: false,
            cancelled: false,
            cancellable: true,
        };
        self.scanner.scan(&roots, |p| last = p.clone()).expect("scan runs");
        self.reader.reload().unwrap();
        last
    }

    fn hits(&self, query: &str) -> Vec<String> {
        self.reader.reload().unwrap();
        let hits = search(&self.reader, query, &SearchOptions::default()).expect("search runs");
        let mut paths: Vec<String> = hits.iter().map(|h| h.path.clone()).collect();
        paths.sort();
        paths
    }

    fn failed_paths(&self) -> Vec<String> {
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

    fn fail_reason(&self, path: &str) -> Option<FailReason> {
        let record = self
            .scanner
            .registry()
            .get(path)
            .expect("registry read")
            .expect("a row for this path");
        match record.status {
            FileStatus::Failed(reason) => Some(reason),
            FileStatus::Indexed => None,
        }
    }
}

/// A working Python 3, named `python3` on Unix and usually `python` on
/// Windows. The Microsoft Store alias is not a real interpreter: it exits
/// non-zero with no `Python ...` version line, so probe before trusting it.
#[cfg(not(windows))]
fn python_candidates() -> Vec<PathBuf> {
    vec!["python3".into(), "python".into()]
}

#[cfg(windows)]
fn python_candidates() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = vec!["python3".into(), "python".into()];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        for version in ["Python313", "Python312", "Python311"] {
            candidates.push(
                PathBuf::from(&local)
                    .join("Programs")
                    .join("Python")
                    .join(version)
                    .join("python.exe"),
            );
        }
    }
    candidates
}

fn python_command() -> Option<PathBuf> {
    python_candidates().into_iter().find(|candidate| {
        Command::new(candidate)
            .arg("--version")
            .output()
            .is_ok_and(|out| {
                out.status.success() && String::from_utf8_lossy(&out.stdout).contains("Python")
            })
    })
}

/// Generate both stress samples into a temp dir *outside* the scan root, so the
/// scanner only ever sees the copies the test makes.
fn generate_stress() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rstxt-pdf-stress-src-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create the temp stress dir");

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let generator = repo_root.join("scripts/generate-pdf-fixtures.py");
    let python = python_command().unwrap_or_else(|| {
        panic!(
            "python3 or python is required to generate the stress samples ({})",
            generator.display()
        )
    });
    let out = Command::new(python)
        .arg(&generator)
        .arg("--stress")
        .arg(&dir)
        .arg("--pages")
        .arg("1000")
        .current_dir(repo_root)
        .output()
        .unwrap_or_else(|e| {
            panic!(
                "python3 or python is required to generate the stress samples ({}): {e}",
                generator.display()
            )
        });
    assert!(
        out.status.success(),
        "stress generation failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    dir
}

/// How many times a scan may be repeated when the only problem is that the
/// machine was too slow for the 5s PDF budget. Nothing else is retried.
const SLOW_MACHINE_RETRIES: usize = 2;

/// The manual item's ① + ② + ③ in a single pass over a single scan root: a
/// ~2.27M character latin PDF and a ~1M character CJK PDF both land in the index
/// whole, tails included, while a broken `.pdf` next to them is refused loudly.
///
/// `final` and `second` are words of the latin sample's two final-page marker
/// lines and occur nowhere else in it, so a hit can only come from the *end* of
/// the document — precisely what the old 2M cut threw away.
#[test]
fn stress_pdf_tails_are_searchable_and_a_broken_pdf_is_visible_as_a_failure() {
    let src = generate_stress();

    // CI runners (#141): a debug build needs far more than the production 5s to
    // extract a ~2.27M-char sample, and shrinking the sample would pull the
    // tail back under the old 2M cut — the very regression this test guards.
    // So CI widens the clock instead; local runs keep the strict 5s budget.
    if std::env::var_os("CI").is_some() {
        std::env::set_var("RSTXT_PDF_TIMEOUT_SECS", "25");
    }

    // The scan runs on a *fresh* world per attempt: a declined file keeps its
    // signature, and the scanner deliberately never retries such a row (the
    // Recoll precedent), so a plain second pass would skip it instead of
    // extracting it again.
    let mut attempt = 0;
    let (progress, w) = loop {
        let mut w = World::new(&format!("e2e-{attempt}"));
        fs::copy(src.join("stress_latin.pdf"), w.root.join("big_latin.pdf")).unwrap();
        fs::copy(src.join("stress_cjk.pdf"), w.root.join("big_cjk.pdf")).unwrap();
        fs::write(w.root.join("broken.pdf"), "not a pdf at all").unwrap();

        let progress = w.scan();
        let declined_for_time = ["big_latin.pdf", "big_cjk.pdf"]
            .iter()
            .any(|name| w.fail_reason(&w.root.join(name).to_string_lossy()) == Some(FailReason::Timeout));
        if !declined_for_time || attempt >= SLOW_MACHINE_RETRIES {
            assert!(
                !declined_for_time,
                "a stress sample was declined on the 5s extraction budget after {attempt} \
                 attempts — this machine is too slow for a debug build to prove the \
                 no-truncation contract through the scanner (the extraction-level twin in \
                 crates/parsers/src/pdf.rs still covers it with a generous budget)"
            );
            break (progress, w);
        }
        attempt += 1;
        eprintln!(
            "note: attempt {attempt} declined a stress sample on the 5s extraction budget \
             (slow machine, not a #51 regression); retrying on a fresh world"
        );
    };

    // Nothing may be dropped quietly: three files in, every one accounted for.
    assert_eq!(progress.files_seen, 3, "all three pdfs reach the scanner");
    assert_eq!(
        progress.files_indexed, 2,
        "both stress samples must be indexed whole, not declined: {progress:?}"
    );
    assert_eq!(
        progress.files_failed, 1,
        "the broken pdf must be counted as a failure, not dropped: {progress:?}"
    );

    // ① no truncation: the tail of a document the old cap cut at 2M characters is
    // searchable through the index — latin and CJK alike.
    assert!(
        !w.hits("final").is_empty(),
        "the latin sample's last-page marker must be searchable"
    );
    assert!(
        !w.hits("second").is_empty(),
        "the latin sample's second-to-last marker must be searchable"
    );
    assert!(
        !w.hits("尾部标记在最后一页").is_empty(),
        "the CJK sample's tail marker must be searchable (no mojibake)"
    );
    assert!(
        !w.hits("倒数第二行的标记").is_empty(),
        "the CJK line before the tail must be searchable too"
    );
    assert!(
        !w.hits("压力测试内容").is_empty(),
        "CJK body text must be searchable"
    );

    // ③ the refusal is findable: meta.db carries status=failed with a reason, and
    // the failure log names the file *and* the reason, or nobody can act on it.
    let broken = w.root.join("broken.pdf").to_string_lossy().into_owned();
    let record = w
        .scanner
        .registry()
        .get(&broken)
        .expect("registry read")
        .expect("the declined file has a row");
    assert_eq!(
        record.status,
        FileStatus::Failed(FailReason::Parse),
        "meta.db must record the refusal, not an indexed row"
    );
    assert!(
        record.fail_detail.is_some(),
        "the failed row carries the parser's reason"
    );
    assert_eq!(
        w.failed_paths(),
        vec![broken],
        "exactly one row lists as failed, and it is the broken one"
    );

    let log = fs::read_to_string(&w.failures_log).expect("the failure log must exist");
    assert!(log.contains("broken.pdf"), "log names the file: {log}");
    assert!(log.contains("parse:"), "log carries the reason: {log}");

    // Nothing from the broken file reaches the index.
    assert!(
        w.hits("not a pdf at all").is_empty(),
        "a declined file must leave no content behind"
    );
}