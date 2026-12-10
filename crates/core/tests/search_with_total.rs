//! #69 — one DocSet pass must yield exactly what the old two passes did:
//! `search_with_total`'s `total` vs `count()` (path-dedup file counting, #42/#46)
//! and its `hits` vs `search()`, field by field.
//!
//! Four case classes, per the ticket: multi-shard text/code/csv/xlsx corpus,
//! empty results, everything filtered out, plus limit/offset matrices and
//! error parity. All indexes are `Index::create_in_ram` — nothing touches
//! `~/.rstxt/`. Run with:
//!     cargo test --offline -p rstxt-core search_with_total

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileRecord, FileStatus};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{
    count, search, search_with_total, search_with_total_multi,
    search_with_total_multi_profiled, Hit, SearchError, SearchOptions,
};
use std::time::Duration;
use rstxt_core::shards::FileShard;
use tantivy::{Index, IndexReader};

/// Deliberately multi-shard per file: the count must dedup shards into files.
const TERM: &str = "关键词";

fn record(path: &str, ext: &str, category: &str, mtime: i64) -> FileRecord {
    FileRecord {
        path: path.to_string(),
        ext: ext.to_string(),
        category: category.to_string(),
        mtime_i64: mtime,
        size: 1_024,
        indexed_at: Some(mtime),
        status: FileStatus::Indexed,
        fail_detail: None,
        failed_at: None,
        no_text_layer: false,
    }
}

fn shard(ordinal: u32, label: &str, text: String) -> FileShard {
    FileShard {
        ordinal,
        label: label.to_string(),
        text,
    }
}

/// Four multi-shard files — one per format class of the ticket
/// (text / code / csv / xlsx) — plus one non-matching single-shard filler.
/// 9 shards across 5 files, of which exactly 4 carry `TERM`.
fn fixtures() -> IndexReader {
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();

    indexer
        .upsert_shards(
            &record("/corp/notes.txt", "txt", "text", 100),
            &[
                shard(0, "S1", format!("第一片 {TERM} 出现在文本")),
                shard(1, "S1", format!("第二片 {TERM} 再次出现")),
            ],
        )
        .unwrap();
    indexer
        .upsert_shards(
            &record("/corp/main.rs", "rs", "code", 200),
            &[
                shard(0, "P1", format!("// 第一段注释 {TERM}")),
                shard(1, "P1", format!("// 第二段注释 {TERM}")),
            ],
        )
        .unwrap();
    indexer
        .upsert_shards(
            &record("/corp/data.csv", "csv", "sheet", 300),
            &[
                shard(0, "row:1", "id,name\n1,上游".to_string()),
                shard(1, "row:2", format!("2,{TERM}行")),
            ],
        )
        .unwrap();
    indexer
        .upsert_shards(
            &record("/corp/book.xlsx", "xlsx", "sheet", 400),
            &[
                shard(0, "sheet1", format!("表格单元格 {TERM}")),
                shard(1, "sheet1", format!("另一个单元格 {TERM}")),
            ],
        )
        .unwrap();
    // filler shares no term with `TERM`'s query — must never be counted
    indexer
        .upsert(&record("/corp/filler.txt", "txt", "text", 500), "完全无关的内容")
        .unwrap();

    indexer.commit().unwrap();
    reader.reload().unwrap();
    reader
}

/// The whole contract of #69 in one assertion pair: same total as the old
/// `count()`, same hits as the old `search()` — every field, same order.
///
/// #92 adds the third element: precise mode is literal verification, not a
/// DocSet pass, so the lower-bound flag has to agree across entry points too —
/// a `total` that silently means something different per caller is exactly the
/// bug #69 was filed against.
fn assert_parity(reader: &IndexReader, query: &str, opts: &SearchOptions) -> (Vec<Hit>, usize) {
    let (new_hits, new_total, lower_bound) = search_with_total(reader, query, opts).expect(query);
    let old_total = count(reader, query, opts).expect(query);
    let old_hits = search(reader, query, opts).expect(query);

    assert!(
        !lower_bound,
        "these fixtures are far below VERIFY_BUDGET, so the total must stay exact: {query:?}"
    );
    assert_eq!(
        new_total, old_total,
        "total diverged from count() for {query:?} with {opts:?}"
    );
    assert_eq!(
        new_hits.len(),
        old_hits.len(),
        "hit count diverged from search() for {query:?}"
    );
    for (i, (a, b)) in new_hits.iter().zip(old_hits.iter()).enumerate() {
        assert_eq!(a.path, b.path, "hit[{i}] path");
        assert_eq!(a.name, b.name, "hit[{i}] name");
        assert_eq!(a.ext, b.ext, "hit[{i}] ext");
        assert_eq!(a.category, b.category, "hit[{i}] category");
        assert_eq!(a.mtime_i64, b.mtime_i64, "hit[{i}] mtime_i64");
        assert_eq!(a.size, b.size, "hit[{i}] size");
        assert_eq!(a.score, b.score, "hit[{i}] score");
        assert_eq!(a.matched_shards, b.matched_shards, "hit[{i}] matched_shards");
        assert_eq!(a.verified, b.verified, "hit[{i}] verified");
    }
    (new_hits, new_total)
}

#[test]
fn total_equals_count_across_multi_shard_text_code_csv_xlsx() {
    let reader = fixtures();
    let (hits, total) = assert_parity(&reader, TERM, &SearchOptions::default());
    // 7 matching shard docs across 4 source files (filler never matches):
    // the count口径 must be distinct paths, not shard docs (#42/#46).
    assert_eq!(total, 4, "multi-shard files count once each");
    assert_eq!(hits.len(), 4);
    let mut shard_counts: Vec<(&str, usize)> = hits
        .iter()
        .map(|h| (h.path.as_str(), h.matched_shards))
        .collect();
    shard_counts.sort();
    assert_eq!(
        shard_counts,
        [
            ("/corp/book.xlsx", 2),
            ("/corp/data.csv", 1), // its first shard carries no TERM
            ("/corp/main.rs", 2),
            ("/corp/notes.txt", 2),
        ],
        "all four format classes are multi-shard (docs > files)"
    );
}

#[test]
fn total_equals_count_on_empty_result() {
    let reader = fixtures();
    let (hits, total) = assert_parity(&reader, "绝无此词xyz", &SearchOptions::default());
    assert!(hits.is_empty());
    assert_eq!(total, 0);
}

#[test]
fn total_is_zero_when_the_term_matches_nothing() {
    let reader = fixtures();
    // #73 retired the structured filters, so "everything excluded" is now only
    // reachable through the query itself — both entry points must agree on 0.
    let opts = SearchOptions::default();
    let (hits, total) = assert_parity(&reader, "绝无此词xyz", &opts);
    assert!(hits.is_empty());
    assert_eq!(total, 0);
}

#[test]
fn total_equals_count_under_limit_and_offset_matrix() {
    let reader = fixtures();
    // (opts, expected window length) — total must stay 4 in every cell: the
    // new entry counts the full DocSet regardless of paging, like count() did.
    let cases: Vec<(SearchOptions, usize)> = vec![
        (
            SearchOptions {
                limit: 1,
                ..Default::default()
            },
            1,
        ),
        (
            SearchOptions {
                limit: 2,
                offset: 3,
                ..Default::default()
            },
            1,
        ),
        (
            SearchOptions {
                limit: 3,
                ..Default::default()
            },
            3,
        ),
        (
            SearchOptions {
                limit: 2,
                offset: 2,
                ..Default::default()
            },
            2,
        ),
        (
            SearchOptions {
                limit: 4,
                ..Default::default()
            },
            4,
        ),
        (
            SearchOptions {
                limit: 1,
                offset: 4,
                ..Default::default()
            },
            0,
        ),
        (
            SearchOptions {
                limit: 5,
                offset: 10,
                ..Default::default()
            },
            0,
        ),
    ];
    for (opts, window) in cases {
        let (hits, total) = assert_parity(&reader, TERM, &opts);
        assert_eq!(total, 4, "total ignores limit/offset: {opts:?}");
        assert_eq!(hits.len(), window, "window size for {opts:?}");
    }
}

#[test]
fn search_with_total_errors_match_the_old_pair() {
    let reader = fixtures();

    // empty query without filters → empty_query from every entry point
    let e_new = search_with_total(&reader, "  ", &SearchOptions::default()).unwrap_err();
    let e_count = count(&reader, "  ", &SearchOptions::default()).unwrap_err();
    let e_search = search(&reader, "  ", &SearchOptions::default()).unwrap_err();
    assert!(matches!(&e_new, SearchError::EmptyQuery));
    assert_eq!(e_new.code().as_deref(), Some("empty_query"));
    assert_eq!(e_new.code(), e_count.code());
    assert_eq!(e_new.code(), e_search.code());

    // parse error → same machine code as count()
    let e_new =
        search_with_total(&reader, "\"未闭合", &SearchOptions::default()).unwrap_err();
    let e_count = count(&reader, "\"未闭合", &SearchOptions::default()).unwrap_err();
    assert!(matches!(&e_new, SearchError::Parse(_)));
    assert_eq!(e_new.code().as_deref(), Some("parse:unterminated_quote"));
    assert_eq!(e_new.code(), e_count.code());
}
#[test]
fn profiled_multi_matches_plain_and_records_each_library() {
    let reader = fixtures();
    let opts = SearchOptions::default();
    let plain = search_with_total_multi(&[&reader], TERM, &opts).unwrap();
    let (hits, total, lower, timings) =
        search_with_total_multi_profiled(&[&reader], TERM, &opts).unwrap();

    // Same semantics — profiling never changes results.
    assert_eq!(hits.len(), plain.0.len());
    assert_eq!(
        hits.iter().map(|h| h.path.as_str()).collect::<Vec<_>>(),
        plain.0.iter().map(|h| h.path.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(total, plain.1);
    assert_eq!(lower, plain.2);

    // One row per reader, wall time observed, at least one phase non-zero.
    assert_eq!(timings.libraries.len(), 1);
    assert!(timings.libraries[0].total > Duration::ZERO);
    let phases = timings.libraries[0].phases;
    assert!(
        phases.parse > Duration::ZERO
            || phases.recall_rank > Duration::ZERO
            || phases.collect > Duration::ZERO
    );
}

