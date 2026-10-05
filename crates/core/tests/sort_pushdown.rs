//! Sort pushdown over the **whole** result set (ticket #60, follows #36).
//!
//! Covers what used to be manual-only (docs/manual-test-checklist.md A 区第 1 条):
//!   1. mtime / size sorting orders every hit, not just the current page, and the
//!      order survives offset paging (rank 2001+ is reachable and ordered).
//!   2. The default order is score-primary with mtime-desc as the tie-break.
//!   3. Dropping the sort key (the backend half of the header's tri-state reset,
//!      i.e. the third click) returns the relevance order.
//!
//! All indexes are `Index::create_in_ram` — nothing touches `~/.rstxt/`, the
//! filesystem, or the registry. Run with:
//!     cargo test --offline -p rstxt-core sort

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileRecord, FileStatus};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, SearchOptions, SortBy};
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

fn mtime_of(i: usize) -> i64 {
    1_000 + i as i64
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
        };
        indexer.upsert(&rec, content).unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();
    (index, reader)
}

/// N equal-score docs; size order is a permutation of mtime order so the two
/// sort keys can never be mistaken for each other.
fn tie_score_fixture() -> (Index, IndexReader) {
    let docs: Vec<(String, i64, i64, &str)> = (0..N)
        .map(|i| (path_of(i), mtime_of(i), size_of(i), TERM))
        .collect();
    fixture_docs(&docs)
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

fn opts(sort: Option<SortBy>, asc: bool, limit: usize, offset: usize) -> SearchOptions {
    SearchOptions {
        sort,
        asc,
        limit,
        offset,
        ..Default::default()
    }
}

fn paths_of(hits: &[rstxt_core::search::Hit]) -> Vec<String> {
    hits.iter().map(|h| h.path.clone()).collect()
}

/// Fetch the whole result set and slice it client-side — the reference order
/// the paged fetches must reproduce exactly.
fn full_paths(reader: &IndexReader, sort: Option<SortBy>, asc: bool) -> Vec<String> {
    paths_of(&search(reader, TERM, &opts(sort, asc, N, 0)).unwrap())
}

/// Same sequence, fetched as `page` hits at a time via `offset` (backend paging).
fn paged_paths(reader: &IndexReader, sort: Option<SortBy>, asc: bool, page: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < N {
        let hits = search(reader, TERM, &opts(sort, asc, page, offset)).unwrap();
        assert_eq!(
            hits.len(),
            (N - offset).min(page),
            "page at offset {offset} must be full"
        );
        out.extend(paths_of(&hits));
        offset += page;
    }
    out
}

/// Independent expectation: order all docs by `key_of` and the given direction.
fn expected_order(key_of: impl Fn(usize) -> i64, asc: bool) -> Vec<String> {
    let mut keyed: Vec<(i64, String)> = (0..N).map(|i| (key_of(i), path_of(i))).collect();
    keyed.sort_by(|a, b| if asc { a.0.cmp(&b.0) } else { b.0.cmp(&a.0) });
    keyed.into_iter().map(|(_, p)| p).collect()
}

fn index_of(path: &str) -> usize {
    path.trim_start_matches("/sort/f")
        .trim_end_matches(".txt")
        .parse()
        .unwrap()
}

#[test]
fn sort_by_mtime_orders_full_result_set_across_offset_pages() {
    let (_index, reader) = tie_score_fixture();

    for asc in [false, true] {
        let full = full_paths(&reader, Some(SortBy::Mtime), asc);
        assert_eq!(full.len(), N, "mtime sort must not drop any hit");
        assert_eq!(full, expected_order(mtime_of, asc), "mtime {asc} order");

        // The single-page read of the tail is still globally ordered: page 2's
        // first hit continues the direction across the boundary, so the order
        // is not re-computed per page.
        let tail = search(&reader, TERM, &opts(Some(SortBy::Mtime), asc, 100, 2_000)).unwrap();
        assert_eq!(tail.len(), 100, "rank 2001+ reachable by offset");
        let last_key = mtime_of(index_of(&full[1_999]));
        let first_key = mtime_of(index_of(&tail[0].path));
        assert_eq!(
            tail[0].path, full[2_000],
            "tail page continues the sequence"
        );
        if asc {
            assert!(first_key > last_key, "asc continues past the boundary");
        } else {
            assert!(first_key < last_key, "desc continues past the boundary");
        }

        // Paging must be a pure slice of the global order.
        assert_eq!(
            paged_paths(&reader, Some(SortBy::Mtime), asc, 300),
            full,
            "offset paging == one big fetch (mtime, asc={asc})"
        );
    }
}

#[test]
fn sort_by_size_orders_full_result_set_across_offset_pages() {
    let (_index, reader) = tie_score_fixture();

    for asc in [false, true] {
        let full = full_paths(&reader, Some(SortBy::Size), asc);
        assert_eq!(full.len(), N, "size sort must not drop any hit");
        assert_eq!(full, expected_order(size_of, asc), "size {asc} order");
        // Guards against a size sort that quietly degenerates into mtime order.
        assert_ne!(
            full,
            expected_order(mtime_of, asc),
            "size order must differ from mtime order (asc={asc})"
        );

        let tail = search(&reader, TERM, &opts(Some(SortBy::Size), asc, 100, 2_000)).unwrap();
        assert_eq!(tail.len(), 100, "size rank 2001+ reachable by offset");
        assert_eq!(
            tail[0].path, full[2_000],
            "tail page continues the sequence"
        );
        assert_eq!(
            paged_paths(&reader, Some(SortBy::Size), asc, 300),
            full,
            "offset paging == one big fetch (size, asc={asc})"
        );
    }
}

#[test]
fn sort_default_order_is_score_primary_mtime_secondary() {
    let (_index, reader) = mixed_score_fixture();
    const HALF: usize = N / 2;

    let hits = search(&reader, TERM, &opts(None, false, N, 0)).unwrap();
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

    // Relevance order is also global: paging equals the single big fetch.
    assert_eq!(paged_paths(&reader, None, false, 300), paths_of(&hits));
}

#[test]
fn sort_reset_returns_to_relevance_order_over_full_result_set() {
    // Backend half of the header's third click: the frontend drops `sort`, so
    // `sort: None` must reproduce the relevance order for the whole result set.
    let (_index, reader) = mixed_score_fixture();
    const HALF: usize = N / 2;

    // click 1: 修改时间 ascending
    let by_mtime_asc = full_paths(&reader, Some(SortBy::Mtime), true);
    // click 2: 大小 descending
    let by_size_desc = full_paths(&reader, Some(SortBy::Size), false);
    // click 3: 相关度 (sort dropped)
    let relevance = full_paths(&reader, None, false);

    assert_ne!(by_mtime_asc, by_size_desc, "click 2 must change the order");
    assert_ne!(
        relevance, by_mtime_asc,
        "click 3 must leave the mtime-ascending order"
    );
    assert_ne!(
        relevance, by_size_desc,
        "click 3 must leave the size-descending order"
    );

    // Back to score-primary / mtime-desc, not a reversal of either click.
    let expected: Vec<String> = (0..N)
        .rev()
        .filter(|i| *i < HALF)
        .chain((HALF..N).rev())
        .map(path_of)
        .collect();
    assert_eq!(relevance, expected);

    // ... and the reset order holds past the first page too.
    let page2 = search(&reader, TERM, &opts(None, false, 50, 2_000)).unwrap();
    assert_eq!(page2.len(), 50);
    assert_eq!(
        paths_of(&page2),
        relevance[2_000..2_050],
        "relevance page 2001+ continues the global order"
    );
    assert_eq!(
        paged_paths(&reader, None, false, 400),
        relevance,
        "offset paging == one big fetch (relevance)"
    );
}
