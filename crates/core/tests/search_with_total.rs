//! #69 — one DocSet pass must yield exactly what the old two passes did:
//! `search_with_total`'s `total` vs `count()` (path-dedup file counting, #42/#46)
//! and its `hits` vs `search()`, field by field.
//!
//! Four case classes, per the ticket: multi-shard text/code/csv/xlsx corpus,
//! empty results, everything filtered out, plus limit/offset/sort matrices and
//! error parity. All indexes are `Index::create_in_ram` — nothing touches
//! `~/.rstxt/`. Run with:
//!     cargo test --offline -p rstxt-core search_with_total

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileRecord, FileStatus};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{
    count, search, search_with_total, Hit, SearchError, SearchOptions, SortBy,
};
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
fn assert_parity(reader: &IndexReader, query: &str, opts: &SearchOptions) -> (Vec<Hit>, usize) {
    let (new_hits, new_total) = search_with_total(reader, query, opts).expect(query);
    let old_total = count(reader, query, opts).expect(query);
    let old_hits = search(reader, query, opts).expect(query);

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
        assert_eq!(a.snippet_text, b.snippet_text, "hit[{i}] snippet_text");
        assert_eq!(
            a.snippet_highlights, b.snippet_highlights,
            "hit[{i}] snippet_highlights"
        );
        assert_eq!(a.matched_shards, b.matched_shards, "hit[{i}] matched_shards");
        assert_eq!(a.verified, b.verified, "hit[{i}] verified");
        assert_eq!(a.early_stopped, b.early_stopped, "hit[{i}] early_stopped");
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
fn total_equals_count_when_filters_exclude_everything() {
    let reader = fixtures();

    // category whitelist with no members in the corpus → everything filtered out
    let opts = SearchOptions {
        categories: Some(vec!["pdf".to_string()]),
        ..Default::default()
    };
    let (hits, total) = assert_parity(&reader, TERM, &opts);
    assert!(hits.is_empty());
    assert_eq!(total, 0);

    // dir filter pointing nowhere → same
    let opts = SearchOptions {
        dir: Some("/nowhere/".to_string()),
        ..Default::default()
    };
    let (hits, total) = assert_parity(&reader, TERM, &opts);
    assert!(hits.is_empty());
    assert_eq!(total, 0);

    // filter-only (empty query + dir): all five files, both entry points agree
    let opts = SearchOptions {
        dir: Some("/corp/".to_string()),
        ..Default::default()
    };
    let (hits, total) = assert_parity(&reader, "", &opts);
    assert_eq!(total, 5, "filter-only positive contract unchanged by #69");
    assert_eq!(hits.len(), 5);
}

#[test]
fn total_equals_count_under_limit_offset_and_sort_matrix() {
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
                sort: Some(SortBy::Mtime),
                asc: false,
                limit: 3,
                ..Default::default()
            },
            3,
        ),
        (
            SearchOptions {
                sort: Some(SortBy::Mtime),
                asc: true,
                limit: 2,
                offset: 2,
                ..Default::default()
            },
            2,
        ),
        (
            SearchOptions {
                sort: Some(SortBy::Size),
                asc: true,
                limit: 4,
                ..Default::default()
            },
            4,
        ),
        (
            SearchOptions {
                sort: Some(SortBy::Size),
                asc: false,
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
        assert_eq!(total, 4, "total ignores limit/offset/sort: {opts:?}");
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
