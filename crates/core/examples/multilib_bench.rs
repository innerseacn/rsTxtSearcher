//! Synthetic multi-library query benchmark for spec #219 (ticket #220).
//!
//! Zero new dependencies, offline-runnable, and **not** part of any product
//! binary (Cargo examples are built only when asked). Each library is a real
//! on-disk Tantivy index inside a temporary directory, populated with unique
//! paths so the libraries are isolated exactly as #219's config-time invariant
//! requires. The measured seam is the public
//! [`rstxt_core::search::search_with_total_multi`] function -- the same entry
//! point the desktop app and the read-only agent use.
//!
//! Two query shapes:
//! - `wide`: a needle carried by **every** document (stresses fan-out, the
//!   per-library bounded read-back at `SEARCH_GUARD`, the global (score, mtime)
//!   sort and the caller's result window). The libraries are disjoint, so
//!   there is no cross-library dedup step after #223.
//! - `narrow`: a needle carried by exactly **one** document per library.
//!
//! Run the full sweep recorded in `docs/benchmarks/multilib-query-perf.md`:
//!
//! ```sh
//! cargo run --offline --release -p rstxt-core --example multilib_bench -- \
//!     --locals 0,1,2,4 --query both --mode precise --docs 5000 --runs 5
//! ```
//!
//! `--self-check` builds a tiny fixed corpus and asserts the observable results
//! (document counts, `total`, hit-window size, path distinctness) at the same
//! public seam before any timing is trusted.

use std::collections::HashSet;
use std::env;
use std::path::Path;
use std::time::Instant;

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileRecord, FileStatus};
use rstxt_core::schema::open_index_or_create;
use rstxt_core::search::{search_with_total_multi, Mode, SearchOptions};
use tantivy::IndexReader;

/// Present in every synthetic document: the wide-hit query.
const WIDE_NEEDLE: &str = "基准样本";
/// Present in exactly one document per library: the narrow-hit query.
const NARROW_NEEDLE: &str = "稀有标识";

#[derive(Clone, Copy, PartialEq, Eq)]
enum QueryKind {
    Wide,
    Narrow,
    Both,
}

impl QueryKind {
    fn parse(value: &str) -> Self {
        match value {
            "wide" => Self::Wide,
            "narrow" => Self::Narrow,
            "both" => Self::Both,
            _ => {
                eprintln!("invalid --query {value:?}; expected wide|narrow|both");
                usage();
            }
        }
    }

    fn includes(self, kind: Self) -> bool {
        matches!(self, Self::Both) || self == kind
    }

    fn needle(self) -> &'static str {
        match self {
            Self::Wide | Self::Both => WIDE_NEEDLE,
            Self::Narrow => NARROW_NEEDLE,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Wide | Self::Both => "wide",
            Self::Narrow => "narrow",
        }
    }
}

struct Config {
    locals: Vec<usize>,
    query: QueryKind,
    mode: Mode,
    docs: usize,
    runs: usize,
}

fn usage() -> ! {
    eprintln!(
        "usage: multilib_bench [--locals 0,1,2,4] [--query wide|narrow|both] \
         [--mode precise|fuzzy] [--docs N] [--runs N] [--self-check]\n\
         --locals is the number of in-place libraries; a main library is always present,\n\
         so `N` local libraries means `N + 1` readers passed to the merge function."
    );
    std::process::exit(2);
}

fn parse_usize(flag: &str, value: &str) -> usize {
    value.parse::<usize>().unwrap_or_else(|_| {
        eprintln!("invalid {flag} value {value:?}; expected a non-negative integer");
        usage();
    })
}

fn next_value<'a>(args: &'a [String], index: &mut usize) -> &'a str {
    *index += 1;
    args.get(*index)
        .map(String::as_str)
        .unwrap_or_else(|| usage())
}

fn parse_args() -> Config {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut config = Config {
        locals: vec![0, 1, 2, 4],
        query: QueryKind::Both,
        mode: Mode::Precise,
        docs: 5_000,
        runs: 5,
    };
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        match flag {
            "--locals" => {
                config.locals = next_value(&args, &mut index)
                    .split(',')
                    .map(|part| parse_usize("--locals", part.trim()))
                    .collect();
            }
            "--query" => config.query = QueryKind::parse(next_value(&args, &mut index)),
            "--mode" => {
                config.mode = match next_value(&args, &mut index) {
                    "precise" => Mode::Precise,
                    "fuzzy" => Mode::Fuzzy,
                    other => {
                        eprintln!("invalid --mode {other:?}; expected precise|fuzzy");
                        usage();
                    }
                };
            }
            "--docs" => config.docs = parse_usize("--docs", next_value(&args, &mut index)),
            "--runs" => config.runs = parse_usize("--runs", next_value(&args, &mut index)),
            "--self-check" => {
                self_check();
                std::process::exit(0);
            }
            "--help" | "-h" => usage(),
            other => {
                eprintln!("unknown argument {other:?}");
                usage();
            }
        }
        index += 1;
    }
    if config.runs == 0 {
        eprintln!("--runs must be at least 1");
        usage();
    }
    config
}

fn record(path: &str, size: i64, ordinal: usize) -> FileRecord {
    FileRecord {
        path: path.to_string(),
        ext: "txt".to_string(),
        category: "text".to_string(),
        mtime_i64: 1_700_000_000 + ordinal as i64,
        size,
        indexed_at: Some(1_700_000_000),
        status: FileStatus::Indexed,
        fail_detail: None,
        failed_at: None,
        no_text_layer: false,
    }
}

/// Create one isolated on-disk library with `docs` files. Paths never repeat
/// across libraries, mirroring #219's "roots are pairwise disjoint" invariant.
fn build_library(root: &Path, library: usize, docs: usize) -> IndexReader {
    let dir = root.join(format!("lib{library}"));
    let index = open_index_or_create(&dir).expect("create synthetic index");
    let reader = index.reader().expect("open reader");
    let mut indexer = Indexer::new(index.clone(), 1, 32 * 1024 * 1024).expect("create indexer");
    for ordinal in 0..docs {
        let path = format!("/bench/lib{library}/f{ordinal:05}.txt");
        let body = if ordinal == 0 {
            format!("{WIDE_NEEDLE} {NARROW_NEEDLE} 文件{ordinal:05} 填充内容")
        } else {
            format!("{WIDE_NEEDLE} 文件{ordinal:05} 填充内容")
        };
        indexer
            .upsert(&record(&path, body.len() as i64, ordinal), &body)
            .expect("upsert synthetic document");
    }
    indexer.commit().expect("commit synthetic index");
    reader.reload().expect("reload reader after commit");
    reader
}

fn opts(mode: Mode) -> SearchOptions {
    SearchOptions {
        mode,
        limit: 20,
        offset: 0,
    }
}

struct Timed {
    per_run_ms: Vec<u128>,
    min_ms: u128,
    median_ms: u128,
    hits: usize,
    total: usize,
    lower_bound: bool,
}

/// Time the public merge function. One unrecorded warm-up lays out mmap pages
/// and starts the rayon pool; every recorded run must return the identical
/// observable `(hits, total, lower_bound)` tuple or the run is meaningless.
fn time_query(
    readers: &[&IndexReader],
    query: &str,
    mode: Mode,
    runs: usize,
) -> Timed {
    let opts = opts(mode);
    let warm = search_with_total_multi(readers, query, &opts).expect("warm-up query");
    let expected = (warm.0.len(), warm.1, warm.2);
    let mut per_run_ms = Vec::with_capacity(runs);
    for _ in 0..runs {
        let started = Instant::now();
        let out = search_with_total_multi(readers, query, &opts).expect("timed query");
        per_run_ms.push(started.elapsed().as_millis());
        assert_eq!(
            (out.0.len(), out.1, out.2),
            expected,
            "the same query must return the same observable result on every run"
        );
    }
    let mut sorted = per_run_ms.clone();
    sorted.sort_unstable();
    Timed {
        min_ms: sorted[0],
        median_ms: sorted[sorted.len() / 2],
        per_run_ms,
        hits: expected.0,
        total: expected.1,
        lower_bound: expected.2,
    }
}

fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Precise => "precise",
        Mode::Fuzzy => "fuzzy",
    }
}

fn print_report(
    local: usize,
    readers: usize,
    query: QueryKind,
    config: &Config,
    timed: &Timed,
) {
    println!(
        "#220 multilib_bench | platform={}/{} | mode={} | docs_per_lib={} | \
         locals={} readers={} | query={} | runs={} warmup=1 | per_run_ms={:?} | \
         min_ms={} median_ms={} | hits={} total={} lower_bound={}",
        env::consts::OS,
        env::consts::ARCH,
        mode_label(config.mode),
        config.docs,
        local,
        readers,
        query.label(),
        config.runs,
        timed.per_run_ms,
        timed.min_ms,
        timed.median_ms,
        timed.hits,
        timed.total,
        timed.lower_bound,
    );
}

/// TDD seam check: assert observable results at `search_with_total_multi`
/// before trusting any timing. A wrong corpus or a wrong merge would make the
/// baseline worthless, so this deliberately fails loudly rather than printing
/// numbers for a broken workload.
fn self_check() {
    const DOCS: usize = 8;
    let dir = tempfile::tempdir().expect("self-check tempdir");
    let libraries: Vec<IndexReader> = (0..2)
        .map(|lib| build_library(dir.path(), lib, DOCS))
        .collect();
    for readers in 1..=libraries.len() {
        let slice: Vec<&IndexReader> = libraries.iter().take(readers).collect();
        for reader in &slice {
            assert_eq!(
                reader.searcher().num_docs() as usize, DOCS,
                "each synthetic library must hold exactly the requested documents"
            );
        }
        let cfg = opts(Mode::Precise);
        let (wide_hits, wide_total, wide_lower) =
            search_with_total_multi(&slice, WIDE_NEEDLE, &cfg).expect("wide self-check query");
        assert_eq!(
            wide_total,
            DOCS * readers,
            "wide total must equal docs x readers (isolated libraries, no shared paths)"
        );
        assert!(!wide_lower, "tiny corpus must never exhaust the verification budget");
        assert!(wide_hits.len() <= cfg.limit, "the caller's hit window must be respected");
        let distinct: HashSet<&str> = wide_hits.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(distinct.len(), wide_hits.len(), "windowed paths must stay distinct");

        let (narrow_hits, narrow_total, _) =
            search_with_total_multi(&slice, NARROW_NEEDLE, &cfg).expect("narrow self-check query");
        assert_eq!(narrow_total, readers, "narrow total must be one per library");
        assert!(
            narrow_hits.iter().all(|hit| hit.path.contains("f00000")),
            "only each library's first document carries the narrow needle"
        );
    }
    println!(
        "self-check OK: docs/lib={DOCS}, wide_total=docs x readers, \
         narrow_total=readers, hit window <= limit, paths distinct"
    );
}

fn main() {
    let config = parse_args();
    let dir = tempfile::tempdir().expect("benchmark tempdir");
    let max_local = *config.locals.iter().max().expect("--locals cannot be empty");
    let libraries: Vec<IndexReader> = (0..=max_local)
        .map(|lib| build_library(dir.path(), lib, config.docs))
        .collect();

    println!(
        "#220 multilib_bench | config: locals={:?} query={} mode={} docs_per_lib={} \
         runs={} | seam=rstxt_core::search::search_with_total_multi",
        config.locals,
        config.query.label(),
        mode_label(config.mode),
        config.docs,
        config.runs,
    );
    for &local in &config.locals {
        // Always one main library plus `local` in-place libraries.
        let readers = local + 1;
        let slice: Vec<&IndexReader> = libraries.iter().take(readers).collect();
        for query in [QueryKind::Wide, QueryKind::Narrow] {
            if !config.query.includes(query) {
                continue;
            }
            let timed = time_query(&slice, query.needle(), config.mode, config.runs);
            print_report(local, readers, query, &config, &timed);
        }
    }
}
