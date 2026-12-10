//! Default result order over the **whole** result set (ticket #60, kept through #70).
//!
//! Pins the one ordering the backend still owns after the server-side sort layer
//! was retired (#70): score-primary with mtime-desc as the tie-break.
//!
//! What used to live here alongside it was deleted with `SearchOptions.sort/asc`:
//!   1. mtime / size sort pushdown over the full result set (both directions) —
//!      ordering beyond the default is now a pure frontend concern (T4/#71);
//!   2. offset-paging equivalence ("paged sequence == one big fetch", rank
//!      2001+ reachable) — the IPC layer stopped paging, it fetches one full
//!      window from offset 0;
//!   3. the backend half of the header tri-state reset ("third click returns to
//!      relevance") — the tri-state cycle itself is local now, `sort: None`
//!      no longer exists as a request shape.
//!
//! All indexes are `Index::create_in_ram` — nothing touches `~/.rstxt/`, the
//! filesystem, or the registry. Run with:
//!     cargo test --offline -p rstxt-core sort

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileRecord, FileStatus};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, SearchOptions};
use tantivy::{Index, IndexReader};

/// More hits than the old 2000-result ranking window, so anything that silently
/// capped at 2000 (or re-sorted per page) fails here.
const N: usize = 2_100;
/// Sizes are a permutation of `1..=N` (7919 is coprime with 2100), so size order
/// is deliberately unrelated to mtime order.
const SIZE_STRIDE: usize = 7_919;

const TERM: &str = "排序窗口";
/// Long unrelated filler: longer field → lower BM25 for the same query term.
const FILLER: &str = "苹果香蕉葡萄西瓜橘子菠萝草莓芒果石榴枣桃杏李柠檬柚蓝莓桑葚樱桃枇杷";

fn path_of(i: usize) -> String {
    format!("/sort/f{i:05}.txt")
}

fn size_of(i: usize) -> i64 {
    ((i * SIZE_STRIDE) % N + 1) as i64
}

fn fixture_docs(docs: &[(String, i64, i64, &str)]) -> (Index, IndexReader) {
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    for (path, mtime, size, content) in docs {
        let rec = FileRecord {
            path: path.clone(),
            ext: "txt".to_string(),
            category: "text".into(),
            mtime_i64: *mtime,
            size: *size,
            indexed_at: Some(*mtime),
            status: FileStatus::Indexed,
            fail_detail: None,
            failed_at: None,
            no_text_layer: false,
        };
        indexer.upsert(&rec, content).unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();
    (index, reader)
}

/// Two BM25 tiers so the default order can be checked as *score first*:
/// `0..HALF` are high-score and old, `HALF..N` are low-score and newer, so a
/// pure mtime order would interleave both tiers and fail the assertion.
fn mixed_score_fixture() -> (Index, IndexReader) {
    const HALF: usize = N / 2;
    let docs: Vec<(String, i64, i64, String)> = (0..N)
        .map(|i| {
            let content = if i < HALF {
                TERM.to_string()
            } else {
                format!("{TERM} {FILLER}")
            };
            let mtime = if i < HALF {
                10_000 + i as i64
            } else {
                (i - HALF) as i64
            };
            (path_of(i), mtime, size_of(i), content)
        })
        .collect();
    let docs: Vec<(String, i64, i64, &str)> = docs
        .iter()
        .map(|(p, m, s, c)| (p.clone(), *m, *s, c.as_str()))
        .collect();
    fixture_docs(&docs)
}

fn opts(limit: usize, offset: usize) -> SearchOptions {
    SearchOptions { limit, offset, ..Default::default() }
}

fn paths_of(hits: &[rstxt_core::search::Hit]) -> Vec<String> {
    hits.iter().map(|h| h.path.clone()).collect()
}

#[test]
fn sort_default_order_is_score_primary_mtime_secondary() {
    let (_index, reader) = mixed_score_fixture();
    const HALF: usize = N / 2;

    let hits = search(&reader, TERM, &opts(N, 0)).unwrap();
    assert_eq!(hits.len(), N);

    // All N docs tie on score inside their tier (identical content), so the
    // tie-break (mtime desc) is what orders each tier: high tier first even
    // though its mtimes are all newer-looking, low tier after.
    let expected: Vec<String> = (0..N)
        .rev()
        .filter(|i| *i < HALF)
        .chain((HALF..N).rev())
        .map(path_of)
        .collect();
    assert_eq!(
        paths_of(&hits),
        expected,
        "score primary, mtime desc secondary"
    );

    let high_max = hits[HALF - 1].score;
    let low_max = hits[HALF].score;
    assert!(
        high_max > low_max,
        "tier split must be a real score gap: {high_max} vs {low_max}"
    );
    let tied = |ids: std::ops::Range<usize>| {
        ids.map(|i| hits[i].score)
            .collect::<Vec<_>>()
            .windows(2)
            .all(|w| (w[0] - w[1]).abs() < 1e-6)
    };
    assert!(tied(0..HALF), "score tie inside the high tier");
    assert!(tied(HALF..N), "score tie inside the low tier");
    // Ties really do fall back to mtime, newest first.
    assert!(hits[0].mtime_i64 > hits[1].mtime_i64);
    assert_eq!(hits[HALF - 1].mtime_i64, 10_000);
    assert_eq!(hits[HALF].mtime_i64, (HALF - 1) as i64);
}
