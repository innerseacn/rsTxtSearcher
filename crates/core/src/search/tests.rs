use super::literal::*;
use super::query_build::*;
use super::ranking::*;
use super::*;
use rayon::prelude::*;
use crate::indexer::Indexer;
use crate::preview::SEARCH_GUARD;
use crate::query::{self, ParseError};
use crate::registry::{FileRecord, FileStatus};
use crate::schema::{build_schema, register_tokenizers};
use crate::shards::FileShard;
use std::collections::{HashMap, HashSet};
use tantivy::schema::TantivyDocument;
use tantivy::{Index, IndexReader};

fn record(path: &str, ext: &str, mtime: i64) -> FileRecord {
    FileRecord {
        path: path.to_string(),
        ext: ext.to_string(),
        category: "text".into(),
        mtime_i64: mtime,
        size: 1024,
        indexed_at: Some(mtime),
        status: FileStatus::Indexed,
        fail_detail: None,
        failed_at: None,
        no_text_layer: false,
    }
}

/// In-ram index with four fixture documents; reader refreshed after commit.
fn fixtures() -> (Index, IndexReader) {
    let schema = build_schema();
    let index = Index::create_in_ram(schema);
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();

    let docs = [
        (record("/lib/a.md", "md", 1_700_000_000), "我爱北京天安门"),
        (
            record("/lib/b.txt", "txt", 1_700_000_500),
            "我喜欢吃苹果香蕉",
        ),
        (record("/doc/c.md", "md", 1_600_000_000), "北极熊爱吃鱼"),
        (
            record("/doc/关于年会的纪要.md", "md", 1_700_000_800),
            "无关内容",
        ),
    ];
    for (rec, content) in docs {
        indexer.upsert(&rec, content).unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();
    (index, reader)
}

fn paths(hits: &[Hit]) -> HashSet<String> {
    hits.iter().map(|h| h.path.clone()).collect()
}

fn run(query: &str, opts: SearchOptions) -> Vec<Hit> {
    let (_index, reader) = fixtures();
    search(&reader, query, &opts).expect(query)
}

#[test]
fn precise_term_matches_content() {
    let hits = run("北京", SearchOptions::default());
    assert_eq!(paths(&hits), HashSet::from(["/lib/a.md".to_string()]));
}

#[test]
fn precise_matches_a_literal_across_word_boundaries() {
    // #92: 精准 is a literal substring, not a jieba word. `京天` spans the
    // 北京|天安门 boundary, which the old word-equality path could not see.
    let hits = run("京天", SearchOptions::default());
    assert_eq!(paths(&hits), HashSet::from(["/lib/a.md".to_string()]));
    assert!(hits[0].verified, "a precise hit is proven, not merely recalled");
}

#[test]
fn precise_literal_needs_contiguous_characters() {
    // The two halves are both present in `我爱北京天安门`, but not next to
    // each other — recall finds the candidate, verification rejects it.
    let hits = run("京安门", SearchOptions::default());
    assert!(
        hits.is_empty(),
        "a non-adjacent literal must not match: {hits:?}"
    );
}

#[test]
fn precise_matching_is_case_folded_on_both_sides() {
    let (_index, reader) = fixture_docs(&[("/d/case.txt", 1_000, 10, "Hello World")]);
    let opts = SearchOptions::default();
    for query in ["hello", "HELLO", "HeLLo", "hello world"] {
        let hits = search(&reader, query, &opts).expect(query);
        assert_eq!(paths(&hits), HashSet::from(["/d/case.txt".to_string()]), "{query:?}");
    }
    assert!(search(&reader, "goodbye", &opts).unwrap().is_empty());
}

#[test]
fn multi_atom_and_is_per_file_not_per_line() {
    // ADR-0003: each atom only has to occur somewhere in the file. The two
    // never share a line, which the retired #46 row-level AND rejected.
    let (_index, reader) = fixture_docs(&[
        ("/d/split.txt", 1_000, 10, "第一行只有苹果\n第二行只有香蕉"),
        ("/d/one.txt", 2_000, 10, "只有苹果"),
    ]);
    let hits = search(&reader, "苹果 香蕉", &SearchOptions::default()).unwrap();
    assert_eq!(paths(&hits), HashSet::from(["/d/split.txt".to_string()]));
}

#[test]
fn not_is_decided_on_verified_literals_not_grams() {
    // Both docs recall `旧` for the NOT atom; only one of them actually
    // contains the literal 「旧版」, and only that one is excluded.
    let (_index, reader) = fixture_docs(&[
        ("/d/old.txt", 1_000, 10, "这是旧版草稿 北京"),
        ("/d/new.txt", 2_000, 10, "旧词新语 北京"),
    ]);
    let hits = search(&reader, "北京 & !旧版", &SearchOptions::default()).unwrap();
    assert_eq!(paths(&hits), HashSet::from(["/d/new.txt".to_string()]));
}

#[test]
fn quoted_phrase_is_one_continuous_literal() {
    // Item 3: `"…"` is a single literal atom; it must appear verbatim,
    // spaces included. PhraseQuery is gone.
    let (_index, reader) = fixture_docs(&[(
        "/d/p.txt",
        1_000,
        10,
        "第一行 北京 天安门\n第二行 北京天安门",
    )]);
    let opts = SearchOptions::default();
    let hits = search(&reader, "\"北京天安门\"", &opts).unwrap();
    assert_eq!(paths(&hits), HashSet::from(["/d/p.txt".to_string()]));
    let spaced = search(&reader, "\"北京 天安门\"", &opts).unwrap();
    assert_eq!(
        paths(&spaced),
        HashSet::from(["/d/p.txt".to_string()]),
        "a spaced literal matches the line that spells it that way"
    );
    // Operators inside the quotes stay literal (parse-level contract).
    assert!(search(&reader, "\"北京 & 天安门\"", &opts).unwrap().is_empty());
}

#[test]
fn precise_matches_a_substring_of_the_file_name() {
    // `name_fuzzy` recall plus name verification: `aaa` inside `xaaaay.txt`
    // even though no content token covers it.
    let (_index, reader) = fixture_docs(&[("/dir/xaaaay.txt", 1_000, 10, "毫无关系的内容")]);
    let hits = search(&reader, "aaa", &SearchOptions::default()).unwrap();
    assert_eq!(paths(&hits), HashSet::from(["/dir/xaaaay.txt".to_string()]));
}

#[test]
fn phrase_is_ordered() {
    let hits = run("\"我爱\"", SearchOptions::default());
    assert_eq!(paths(&hits), HashSet::from(["/lib/a.md".to_string()]));

    let reversed = run("\"爱 我\"", SearchOptions::default());
    assert!(reversed.is_empty(), "reversed phrase must not match");
}

#[test]
fn ext_prefix_is_plain_text_now() {
    // #72: `ext:` is gone from the query language — `ext:md` parses as the
    // bare word "ext:md", which #92 then matches as one literal. No fixture
    // content or filename spells that run, so it matches nothing.
    let hits = run("ext:md", SearchOptions::default());
    assert!(hits.is_empty(), "ext:md must not select by extension: {hits:?}");
}

#[test]
fn empty_query_is_an_error() {
    let (_index, reader) = fixtures();
    // #73: the structured filters are gone, so an empty query can never be
    // a legitimate request shape — not even a filter-only one.
    for blank in ["", "   ", "\t\n "] {
        let err = search(&reader, blank, &SearchOptions::default()).unwrap_err();
        assert!(matches!(err, SearchError::EmptyQuery), "{blank:?}");
    }
}

#[test]
fn search_error_codes_are_stable() {
    let (_index, reader) = fixtures();
    let opts = SearchOptions::default();
    // empty_query is its own code — no "parse:" prefix, unlike parse:empty
    assert_eq!(
        search(&reader, "  ", &opts).unwrap_err().code().unwrap(),
        "empty_query"
    );
    assert_eq!(
        count(&reader, "  ", &opts).unwrap_err().code().unwrap(),
        "empty_query"
    );
    assert_eq!(
        search(&reader, "“未闭合", &opts)
            .unwrap_err()
            .code()
            .unwrap(),
        "parse:unterminated_quote"
    );
    assert_eq!(
        search(&reader, "a)", &opts).unwrap_err().code().unwrap(),
        "parse:unbalanced_paren"
    );
    assert_eq!(
        search(&reader, "北京 &", &opts)
            .unwrap_err()
            .code()
            .unwrap(),
        "parse:unexpected_token:&"
    );
    // tantivy failures have no code: the UI shows the Display text verbatim
    assert_eq!(SearchError::EmptyQuery.to_string(), "empty query");
    assert_eq!(
        SearchError::Parse(ParseError::UnterminatedQuote)
            .code()
            .unwrap(),
        "parse:unterminated_quote"
    );
}

#[test]
fn not_only_query_matches_complement() {
    let hits = run("!(苹果)", SearchOptions::default());
    assert_eq!(
        paths(&hits),
        HashSet::from([
            "/lib/a.md".to_string(),
            "/doc/c.md".to_string(),
            "/doc/关于年会的纪要.md".to_string(),
        ])
    );
}

#[test]
fn or_combines_alternatives() {
    let hits = run("苹果 | 北京", SearchOptions::default());
    assert_eq!(
        paths(&hits),
        HashSet::from(["/lib/a.md".to_string(), "/lib/b.txt".to_string()])
    );
}

#[test]
fn name_field_matches_even_when_content_does_not() {
    let hits = run("纪要", SearchOptions::default());
    assert_eq!(
        paths(&hits),
        HashSet::from(["/doc/关于年会的纪要.md".to_string()])
    );
}

#[test]
fn fuzzy_still_finds_name_via_precise_tokens() {
    let hits = run(
        "纪要",
        SearchOptions {
            mode: Mode::Fuzzy,
            ..Default::default()
        },
    );
    assert_eq!(
        paths(&hits),
        HashSet::from(["/doc/关于年会的纪要.md".to_string()])
    );
}

#[test]
fn and_with_ext_prefix_matches_nothing() {
    // #72: `ext:md` is an ordinary word now, and it matches no fixture —
    // so the AND with 北京 narrows to zero instead of selecting a.md.
    let hits = run("ext:md & 北京", SearchOptions::default());
    assert!(hits.is_empty(), "ext:md & 北京 must be empty: {hits:?}");
}

#[test]
fn limit_is_respected() {
    // NOT-only self-anchors to AllQuery, so this matches all four fixtures;
    // the limit must still cap the page at 2.
    let hits = run(
        "!旧版",
        SearchOptions {
            limit: 2,
            ..Default::default()
        },
    );
    assert_eq!(hits.len(), 2);
}

#[test]
fn hits_carry_stored_metadata() {
    let hits = run("北京", SearchOptions::default());
    let hit = &hits[0];
    assert_eq!(hit.name, "a.md");
    assert_eq!(hit.ext, "md");
    assert_eq!(hit.category, "text");
    assert_eq!(hit.mtime_i64, 1_700_000_000);
    assert_eq!(hit.size, 1024);
    assert!(hit.score > 0.0);
}

#[test]
fn count_reports_total_beyond_limit() {
    let (_index, reader) = fixtures();
    let opts = SearchOptions {
        limit: 1,
        ..Default::default()
    };
    let hits = search(&reader, "我", &opts).unwrap();
    assert_eq!(hits.len(), 1, "limit caps hits");
    let total = count(&reader, "我", &opts).unwrap();
    assert!(
        total >= 2,
        "total must exceed the limited hits, got {total}"
    );
}

#[test]
fn count_and_search_with_total_share_the_empty_query_guard() {
    let (_index, reader) = fixtures();
    for blank in ["", "  "] {
        assert!(matches!(
            count(&reader, blank, &SearchOptions::default()),
            Err(SearchError::EmptyQuery)
        ));
        assert!(matches!(
            search_with_total(&reader, blank, &SearchOptions::default()),
            Err(SearchError::EmptyQuery)
        ));
    }
}

/// In-ram fixture from raw tuples: (path, mtime, size, content); one commit, one segment.
fn fixture_docs(docs: &[(&str, i64, i64, &str)]) -> (Index, IndexReader) {
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    for &(path, mtime, size, content) in docs {
        let mut rec = record(path, "txt", mtime);
        rec.size = size;
        indexer.upsert(&rec, content).unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();
    (index, reader)
}

#[test]
fn default_sort_order_is_score_primary_mtime_secondary() {
    let (_index, reader) = fixture_docs(&[
        ("/d/a.txt", 1_000, 10, "排序窗口"),
        ("/d/b.txt", 2_000, 10, "排序窗口"),
        ("/d/c.txt", 3_000, 10, "排序窗口"),
        // long unrelated filler → longer field → lower BM25, despite newest mtime
        (
            "/d/d.txt",
            9_999,
            90,
            "排序窗口 苹果香蕉葡萄西瓜橘子菠萝草莓芒果石榴枣桃杏李柠檬柚蓝莓桑葚樱桃枇杷",
        ),
    ]);
    let hits = search(&reader, "排序窗口", &SearchOptions::default()).unwrap();
    let order: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(order, ["/d/c.txt", "/d/b.txt", "/d/a.txt", "/d/d.txt"]);
    assert_eq!(hits[0].score, hits[1].score, "a/b/c tie on score");
    assert_eq!(hits[1].score, hits[2].score);
    assert!(
        hits[3].score < hits[0].score,
        "filler doc loses on score despite newest mtime"
    );
}

#[test]
fn export_terms_precise_exports_the_literal_atom() {
    // #92 item 7: the preview highlight scans substrings, and precise
    // matching is a literal `contains` — so the atom is exported verbatim,
    // not cut into jieba words that would over- or under-mark.
    let terms = export_terms("北京天安门", Mode::Precise);
    assert_eq!(terms, vec!["北京天安门"]);
    assert_eq!(
        export_terms("Ext:MD", Mode::Precise),
        vec!["Ext:MD"],
        "case is preserved: the fold happens in verification, not in the term"
    );
    // empty / unparseable input yields nothing to highlight
    assert!(export_terms("", Mode::Precise).is_empty());
    assert!(export_terms("\"未闭合", Mode::Precise).is_empty());
}

#[test]
fn export_terms_phrase_is_the_same_literal_as_the_bare_word() {
    // Quotes only mark "this run is one literal" — peeling them off yields
    // exactly the atom a bare word would have contributed (#92 item 3).
    assert_eq!(
        export_terms("\"北京天安门\"", Mode::Precise),
        export_terms("北京天安门", Mode::Precise)
    );
    // A quoted run keeps its spaces: it is matched verbatim, so it must be
    // highlighted verbatim.
    assert_eq!(
        export_terms("\"北京 天安门\"", Mode::Precise),
        vec!["北京 天安门"]
    );
}

#[test]
fn export_terms_fuzzy_uses_ngram_tokens() {
    let terms = export_terms("京天", Mode::Fuzzy);
    for gram in ["京", "京天", "天"] {
        assert!(terms.contains(&gram.to_string()), "missing {gram}, got {terms:?}");
    }
    // fuzzy degrades phrases to unordered grams (mirrors `phrase_atom`)
    let phrase = export_terms("\"京天\"", Mode::Fuzzy);
    assert_ne!(phrase, vec!["京天"], "fuzzy phrase must not stay one unit");
    for gram in ["京", "京天", "天"] {
        assert!(phrase.contains(&gram.to_string()), "missing {gram}, got {phrase:?}");
    }
}

#[test]
fn export_terms_syntax_excludes_operators_and_not() {
    // #72: `ext:md` is an ordinary word now — #92 makes it one literal atom.
    // Operators, parens and the NOT subtree still never enter terms.
    let terms = export_terms("ext:md & (搜索 | 检索) & !旧版", Mode::Precise);
    assert_eq!(
        terms,
        vec!["ext:md", "搜索", "检索"],
        "operators, parens and NOT are excluded; each atom stays whole"
    );
    assert_eq!(
        export_terms("ext:md", Mode::Precise),
        vec!["ext:md"],
        "ext:md exports as one literal atom"
    );
    assert!(export_terms("!旧版", Mode::Precise).is_empty(), "negated word must not leak");
    assert!(
        export_terms("北京 & !上海", Mode::Precise).iter().all(|t| t != "上海"),
        "NOT subtree must not leak into terms"
    );
}

// ---- #92 verification budget ----

/// `n` documents whose bodies all contain `needle`, so the candidate set is
/// `n` and every one of them verifies.
fn recall_heavy_reader(n: usize, needle: &str) -> IndexReader {
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    for i in 0..n {
        indexer
            .upsert(
                &record(&format!("/bulk/f{i:05}.txt"), "txt", 1_000 + i as i64),
                needle,
            )
            .unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();
    reader
}

#[test]
fn verify_budget_is_the_documented_ceiling() {
    // Pinned because the IPC guard is the same magnitude and the ADR argues
    // from "same order of magnitude as SEARCH_GUARD"; changing it is a
    // deliberate product decision, not a refactor side effect.
    assert_eq!(VERIFY_BUDGET, 20_000);
}

#[test]
fn within_budget_the_total_is_exact() {
    let reader = recall_heavy_reader(6, "候选样本");
    let opts = SearchOptions {
        limit: 100,
        ..Default::default()
    };
    let (hits, total, lower_bound) = search_with_total(&reader, "候选样本", &opts).unwrap();
    assert_eq!(total, 6);
    assert_eq!(hits.len(), 6);
    assert!(!lower_bound, "an unexhausted budget yields an exact total");
    assert_eq!(
        count(&reader, "候选样本", &opts).unwrap(),
        total,
        "count and search_with_total must agree (#69 parity)"
    );
}

#[test]
fn over_budget_the_total_degrades_to_a_lower_bound() {
    let reader = recall_heavy_reader(6, "候选样本");
    let node = query::parse("候选样本").unwrap();
    let searcher = reader.searcher();
    let opts = SearchOptions {
        limit: 100,
        ..Default::default()
    };
    let capped = literal_search(&searcher, &node, &opts, 2).unwrap();
    assert_eq!(capped.total, 2, "only the budgeted candidates were verified");
    assert_eq!(capped.hits.len(), 2);
    assert!(
        capped.total_is_lower_bound,
        "a truncated verification must say so, never look exact"
    );
    let exact = literal_search(&searcher, &node, &opts, 6).unwrap();
    assert_eq!(exact.total, 6);
    assert!(!exact.total_is_lower_bound, "budget == candidates is not exhaustion");
    let over = literal_search(&searcher, &node, &opts, 7).unwrap();
    assert_eq!(over.total, 6);
    assert!(!over.total_is_lower_bound);
}

#[test]
fn fuzzy_never_reports_a_lower_bound() {
    // The budget is a precise-mode concern: fuzzy is a plain DocSet pass,
    // so its total is exact by construction (ADR-0003).
    let reader = recall_heavy_reader(6, "候选样本");
    let opts = SearchOptions {
        mode: Mode::Fuzzy,
        limit: 100,
        ..Default::default()
    };
    let (_, total, lower_bound) = search_with_total(&reader, "候选样本", &opts).unwrap();
    assert_eq!(total, 6);
    assert!(!lower_bound);
}

// ---- #95 parallel verification ----

/// Field-by-field comparison: #95 requires serial and parallel runs to be
/// identical, so scores compare bit-for-bit (`PartialEq` would let two
/// different NaN payloads pass).
fn assert_hits_identical(a: &[Hit], b: &[Hit], ctx: &str) {
    assert_eq!(a.len(), b.len(), "{ctx}: hit count");
    for (x, y) in a.iter().zip(b) {
        assert_eq!(x.path, y.path, "{ctx}: path");
        assert_eq!(x.name, y.name, "{ctx}: name");
        assert_eq!(x.ext, y.ext, "{ctx}: ext");
        assert_eq!(x.category, y.category, "{ctx}: category");
        assert_eq!(x.mtime_i64, y.mtime_i64, "{ctx}: mtime");
        assert_eq!(x.size, y.size, "{ctx}: size");
        assert_eq!(x.score.to_bits(), y.score.to_bits(), "{ctx}: score");
        assert_eq!(x.matched_shards, y.matched_shards, "{ctx}: matched_shards");
        assert_eq!(x.verified, y.verified, "{ctx}: verified");
    }
}

/// Real on-disk (mmap-backed) temp index with the shapes that make the
/// verify stage non-trivial: content hits, a name-only hit, a NOT atom, an
/// OR branch and a multi-shard file whose literal lives in shard 2 only.
fn on_disk_parallel_fixture() -> (tempfile::TempDir, IndexReader) {
    let dir = tempfile::tempdir().unwrap();
    let index = Index::create_in_dir(dir.path(), build_schema()).unwrap();
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    for i in 0..48 {
        let mut rec = record(&format!("/pd/f{i:03}.txt"), "txt", 1_000 + i as i64);
        rec.size = 16;
        indexer
            .upsert(&rec, &format!("并行验证 关键词 样本{i:02}"))
            .unwrap();
    }
    indexer
        .upsert(&record("/pd/关键词-only.txt", "txt", 2_000), "无关内容")
        .unwrap();
    indexer
        .upsert(&record("/pd/old.txt", "txt", 3_000), "旧版 关键词")
        .unwrap();
    indexer
        .upsert(&record("/pd/new.txt", "txt", 4_000), "新版 关键词")
        .unwrap();
    indexer
        .upsert_shards(
            &record("/pd/sharded.xlsx", "xlsx", 5_000),
            &[
                FileShard { ordinal: 0, label: "S1".into(), text: "第一分片".into() },
                FileShard { ordinal: 1, label: "S1".into(), text: "第二分片 关键词".into() },
            ],
        )
        .unwrap();
    indexer.commit().unwrap();
    reader.reload().unwrap();
    (dir, reader)
}

#[test]
fn parallel_verification_is_byte_identical_to_serial() {
    // #95 acceptance: the same query — including a budget-exhausting one —
    // under a 1-thread rayon pool and under a 4-thread pool must produce
    // identical hits (rank order, every field), total and lower-bound flag.
    let (_dir, reader) = on_disk_parallel_fixture();
    let searcher = reader.searcher();
    let serial = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let parallel = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();

    let cases: &[(&str, usize)] = &[
        ("关键词", VERIFY_BUDGET),
        ("关键词", 7), // budget exhausted → the lower-bound path must agree too
        ("关键词 & !旧版", VERIFY_BUDGET),
        ("关键词 | 第一分片", VERIFY_BUDGET),
        ("关键词 & 并行", VERIFY_BUDGET),
        ("nothing-matches-this", VERIFY_BUDGET),
    ];
    for &(query, budget) in cases {
        let node = query::parse(query).unwrap();
        let opts = SearchOptions {
            limit: 100,
            ..Default::default()
        };
        let a = serial
            .install(|| literal_search(&searcher, &node, &opts, budget))
            .unwrap();
        let b = parallel
            .install(|| literal_search(&searcher, &node, &opts, budget))
            .unwrap();
        assert_eq!(a.total, b.total, "{query:?}@{budget}: total");
        assert_eq!(
            a.total_is_lower_bound, b.total_is_lower_bound,
            "{query:?}@{budget}: lower-bound flag"
        );
        assert_hits_identical(&a.hits, &b.hits, &format!("{query:?}@{budget}"));
    }
}

/// #95 calibration: synthetic ≥50k-shard corpus + a query that exhausts the
/// 20k [`VERIFY_BUDGET`], timed under a 1-thread pool (pre-#95 serial
/// behaviour) vs the default pool (what a user gets). Re-run (release mode
/// is the meaningful one — debug inflates the serial side of grouping):
/// `cargo test --release --offline -p rstxt-core calibrate_verify_parallel -- --ignored --nocapture`
/// (`RAYON_NUM_THREADS=1` produces the serial number too — the default
/// global pool honours it.)
#[test]
#[ignore = "#95: manual calibration path, builds a 60k-doc index"]
fn calibrate_verify_parallel() {
    const DOCS: usize = 60_000;
    const NEEDLE: &str = "标定样本";
    // ~2KB bodies, all containing the needle: every one of the 60k shards
    // is a candidate and the 20k budget is filled, so the timed stage is
    // the read-back + case-fold + `contains` verification loop.
    let body = format!("{NEEDLE} {}", "填充内容并行验证".repeat(100));

    let dir = tempfile::tempdir().unwrap();
    let index = Index::create_in_dir(dir.path(), build_schema()).unwrap();
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    for i in 0..DOCS {
        let mut rec = record(&format!("/cal/f{i:06}.txt"), "txt", 1_000 + i as i64);
        rec.size = body.len() as i64;
        indexer.upsert(&rec, &body).unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();

    let searcher = reader.searcher();
    let node = query::parse(NEEDLE).unwrap();
    let opts = SearchOptions {
        limit: 100,
        ..Default::default()
    };
    let serial = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let parallel = rayon::ThreadPoolBuilder::new().build().unwrap();
    let threads = parallel.current_num_threads();

    let run = |pool: &rayon::ThreadPool| {
        let t = std::time::Instant::now();
        let out = pool
            .install(|| literal_search(&searcher, &node, &opts, VERIFY_BUDGET))
            .unwrap();
        (out, t.elapsed())
    };

    let (_warm, _) = run(&parallel); // warm caches before timing
    let (serial_out, serial_time) = run(&serial);
    let (parallel_out, parallel_time) = run(&parallel);

    assert_eq!(serial_out.total, parallel_out.total);
    assert_eq!(
        serial_out.total_is_lower_bound,
        parallel_out.total_is_lower_bound
    );
    assert!(
        parallel_out.total_is_lower_bound,
        "the synthetic query must fill the budget"
    );
    assert_eq!(parallel_out.total, VERIFY_BUDGET);
    assert_hits_identical(&serial_out.hits, &parallel_out.hits, "calibration");

    println!(
        "#95 calibration | docs={DOCS} body_bytes={} budget={VERIFY_BUDGET} total={} \
         lower_bound={} threads={threads} serial_ms={} parallel_ms={} speedup={:.2}x",
        body.len(),
        parallel_out.total,
        parallel_out.total_is_lower_bound,
        serial_time.as_millis(),
        parallel_time.as_millis(),
        serial_time.as_secs_f64() / parallel_time.as_secs_f64(),
    );

    // Stage breakdown, so the numbers say *where* the wall clock goes.
    let recall = recall_query(&node);
    let t = std::time::Instant::now();
    let ranked = rank(&searcher, recall.as_ref(), VERIFY_BUDGET + 1).unwrap();
    let rank_us = t.elapsed().as_micros();
    let t = std::time::Instant::now();
    let groups = aggregate_groups(&searcher, &ranked[..VERIFY_BUDGET]).unwrap();
    let agg_us = t.elapsed().as_micros();
    let t = std::time::Instant::now();
    let atoms = {
        let mut v = Vec::new();
        collect_literals(&node, &mut v);
        v
    };
    let collect_us = t.elapsed().as_micros();
    let verify_only = |pool: &rayon::ThreadPool| {
        let t = std::time::Instant::now();
        let satisfied = pool.install(|| {
            groups
                .par_iter()
                .map(|g| {
                    let doc: TantivyDocument = searcher.doc(g.best_addr).unwrap();
                    let satisfied = verify_file(&searcher, g, &doc, &atoms).unwrap();
                    node_satisfied(&node, &satisfied)
                })
                .collect::<Vec<bool>>()
        });
        assert_eq!(satisfied.iter().filter(|v| **v).count(), VERIFY_BUDGET);
        (satisfied.len(), t.elapsed().as_micros())
    };
    let (_, verify_serial_us) = verify_only(&serial);
    let (_, verify_parallel_us) = verify_only(&parallel);
    println!(
        "#95 stage breakdown | rank_us={rank_us} aggregate_us={agg_us} \
         collect_literals_us={collect_us} verify_serial_us={verify_serial_us} \
         verify_parallel_us={verify_parallel_us}"
    );
}

// ---- #42 shard-specific tests ----

fn shard_fixtures() -> (Index, IndexReader) {
    let schema = build_schema();
    let index = Index::create_in_ram(schema);
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();

    let rec_a = record("/data/a.xlsx", "xlsx", 100);
    let rec_b = record("/data/b.xlsx", "xlsx", 200);
    indexer
        .upsert_shards(
            &rec_a,
            &[
                FileShard { ordinal: 0, label: "S1".into(), text: "shard-a1 关键词".into() },
                FileShard { ordinal: 1, label: "S1".into(), text: "shard-a2 关键词".into() },
            ],
        )
        .unwrap();
    indexer
        .upsert_shards(
            &rec_b,
            &[FileShard { ordinal: 0, label: "S1".into(), text: "shard-b1 关键词".into() }],
        )
        .unwrap();
    indexer.commit().unwrap();
    reader.reload().unwrap();
    (index, reader)
}

#[test]
fn search_aggregates_shards_by_path() {
    let (_index, reader) = shard_fixtures();
    let hits = search(&reader, "关键词", &SearchOptions::default()).unwrap();
    // two source files, each one row
    assert_eq!(hits.len(), 2);
    let paths: HashSet<_> = hits.iter().map(|h| h.path.clone()).collect();
    assert_eq!(paths, HashSet::from(["/data/a.xlsx".into(), "/data/b.xlsx".into()]));
    let a = hits.iter().find(|h| h.path == "/data/a.xlsx").unwrap();
    assert_eq!(a.matched_shards, 2, "both shards of a.xlsx matched");
    assert_eq!(a.name, "a.xlsx");
}

#[test]
fn count_is_distinct_files_when_sharded() {
    let (_index, reader) = shard_fixtures();
    let total = count(&reader, "关键词", &SearchOptions::default()).unwrap();
    assert_eq!(total, 2, "two source files, not three shards");
}

#[test]
fn rebuild_shrink_leaves_no_residue() {
    let (index, reader) = shard_fixtures();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    let rec_a = record("/data/a.xlsx", "xlsx", 100);
    // shrink from 2 shards to 1
    indexer
        .upsert_shards(&rec_a, &[FileShard {
            ordinal: 0,
            label: "S1".into(),
            text: "only-this 关键词".into(),
        }])
        .unwrap();
    indexer.commit().unwrap();
    reader.reload().unwrap();
    assert_eq!(reader.searcher().num_docs(), 2, "a.xlsx:1 + b.xlsx:1");
    let hits = search(&reader, "关键词", &SearchOptions::default()).unwrap();
    assert_eq!(hits.len(), 2);
    let a = hits.iter().find(|h| h.path == "/data/a.xlsx").unwrap();
    assert_eq!(a.matched_shards, 1);
}

// ---- #201 stage 2: cross-library fan-out merge ----

fn reader_with(docs: &[(&str, &str)]) -> IndexReader {
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    for (i, (path, body)) in docs.iter().enumerate() {
        indexer
            .upsert(&record(path, "txt", 1_700_000_000 + i as i64), body)
            .unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();
    reader
}

// #223: the invariant makes libraries disjoint, so there is no shared path
// to dedup and no overlap to subtract — `total` is the direct sum.
#[test]
fn multi_search_disjoint_libraries_sum_totals_and_keep_paths_unique() {
    let main = reader_with(&[
        ("/m/1.txt", "跨库样本"),
        ("/m/2.txt", "跨库样本"),
    ]);
    let local = reader_with(&[
        ("/l/3.txt", "跨库样本"),
        ("/l/4.txt", "跨库样本"),
    ]);
    let readers: Vec<&IndexReader> = vec![&main, &local];
    let (hits, total, lower_bound) = search_with_total_multi(
        &readers,
        "跨库样本",
        &SearchOptions {
            mode: Mode::Precise,
            limit: 20,
            offset: 0,
        },
    )
    .unwrap();
    assert_eq!(total, 4, "disjoint libraries: main(2) + local(2) = 4");
    assert!(!lower_bound);
    assert_eq!(paths(&hits), HashSet::from([
        "/m/1.txt".to_string(),
        "/m/2.txt".to_string(),
        "/l/3.txt".to_string(),
        "/l/4.txt".to_string(),
    ]));
    let mut hp: Vec<String> = hits.iter().map(|h| h.path.clone()).collect();
    let before = hp.len();
    hp.sort();
    hp.dedup();
    assert_eq!(hp.len(), before, "one path must never appear twice");
}

#[test]
fn multi_search_with_one_reader_equals_the_single_library_path() {
    let reader = reader_with(&[("/a.txt", "等价样本"), ("/b.txt", "等价样本")]);
    let opts = SearchOptions {
        mode: Mode::Precise,
        limit: 20,
        offset: 0,
    };
    let single = search_with_total(&reader, "等价样本", &opts).unwrap();
    let multi = search_with_total_multi(&[&reader], "等价样本", &opts).unwrap();
    assert_eq!(paths(&single.0), paths(&multi.0));
    assert_eq!(single.1, multi.1, "degenerate ReaderSet keeps the exact total");
    assert_eq!(single.2, multi.2);
}

/// #222 regression guard: a single-reader call must be byte-for-byte
/// identical to `search_with_total` in **both** modes — hit order, every
/// Hit field (incl. score), `total` and `total_is_lower_bound`. The
/// non-default window (limit=2, offset=1) also catches a fast path that
/// forgets to forward the caller's `opts` and reads the whole library.
///
/// Note on red→green: the pre-#222 merge path was itself written to be
/// identical for one reader (`sort_by` on an already (score, mtime)-sorted
/// list is a no-op; overlap is 0), so this equivalence guard PASSES on the
/// old code too — its red phase is not observable. It is kept as a
/// regression guard against a wrong fast path; the performance gain is
/// evidenced by docs/benchmarks/multilib-query-perf.md, not by this test.
#[test]
fn multi_single_reader_fast_path_is_identical_to_single_search_in_both_modes() {
    let reader = reader_with(&[
        ("/lib/alpha.txt", "样本 样本 北京"),
        ("/lib/beta.txt", "样本"),
        ("/lib/gamma.txt", "样本 样本"),
        ("/lib/delta.txt", "无关内容"),
    ]);

    for mode in [Mode::Precise, Mode::Fuzzy] {
        for opts in [
            SearchOptions {
                mode,
                limit: 20,
                offset: 0,
            },
            SearchOptions {
                mode,
                limit: 2,
                offset: 1,
            },
        ] {
            let single = search_with_total(&reader, "样本", &opts).expect("single-library");
            let multi =
                search_with_total_multi(&[&reader], "样本", &opts).expect("single-reader multi");

            assert_eq!(single.1, multi.1, "{mode:?} {opts:?}: total");
            assert_eq!(single.2, multi.2, "{mode:?} {opts:?}: lower-bound flag");
            assert_eq!(
                single.0.len(),
                multi.0.len(),
                "{mode:?} {opts:?}: hit count / window"
            );
            for (i, (a, b)) in single.0.iter().zip(multi.0.iter()).enumerate() {
                assert_eq!(a.path, b.path, "{mode:?} {opts:?} hit {i}: path/order");
                assert_eq!(a.score, b.score, "{mode:?} {opts:?} hit {i}: score");
                assert_eq!(a.name, b.name, "{mode:?} {opts:?} hit {i}: name");
                assert_eq!(a.ext, b.ext, "{mode:?} {opts:?} hit {i}: ext");
                assert_eq!(a.category, b.category, "{mode:?} {opts:?} hit {i}: category");
                assert_eq!(a.mtime_i64, b.mtime_i64, "{mode:?} {opts:?} hit {i}: mtime");
                assert_eq!(a.size, b.size, "{mode:?} {opts:?} hit {i}: size");
                assert_eq!(
                    a.matched_shards, b.matched_shards,
                    "{mode:?} {opts:?} hit {i}: matched_shards"
                );
                assert_eq!(a.verified, b.verified, "{mode:?} {opts:?} hit {i}: verified");
            }
        }
    }
}

#[test]
fn multi_search_applies_the_window_after_the_merge() {
    let main = reader_with(&[("/m/a.txt", "窗口样本"), ("/m/b.txt", "窗口样本")]);
    let local = reader_with(&[("/l/c.txt", "窗口样本")]);
    let readers: Vec<&IndexReader> = vec![&main, &local];
    let all = search_with_total_multi(
        &readers,
        "窗口样本",
        &SearchOptions {
            mode: Mode::Precise,
            limit: 20,
            offset: 0,
        },
    )
    .unwrap();
    assert_eq!(all.1, 3);
    let page = search_with_total_multi(
        &readers,
        "窗口样本",
        &SearchOptions {
            mode: Mode::Precise,
            limit: 2,
            offset: 1,
        },
    )
    .unwrap();
    assert_eq!(page.1, 3, "total is independent of the window");
    assert_eq!(page.0.len(), 2);
}

#[test]
fn multi_search_total_is_a_window_independent_sum_of_disjoint_libraries() {
    // #223: with disjoint libraries `total` is the sum of the per-library
    // distinct counts and must not depend on the caller's window. The old
    // windowed-overlap case (two libraries holding the same paths) is no
    // longer legal under the #221 invariant, so it is replaced by the
    // disjoint sum. Both libraries hold five matching files each.
    let main = reader_with(&[
        ("/s/1.txt", "全量样本"),
        ("/s/2.txt", "全量样本"),
        ("/s/3.txt", "全量样本"),
        ("/s/4.txt", "全量样本"),
        ("/s/5.txt", "全量样本"),
    ]);
    let local = reader_with(&[
        ("/t/1.txt", "全量样本"),
        ("/t/2.txt", "全量样本"),
        ("/t/3.txt", "全量样本"),
        ("/t/4.txt", "全量样本"),
        ("/t/5.txt", "全量样本"),
    ]);
    let readers: Vec<&IndexReader> = vec![&main, &local];
    let (hits, total, lower_bound) = search_with_total_multi(
        &readers,
        "全量样本",
        &SearchOptions {
            mode: Mode::Precise,
            limit: 2,
            offset: 0,
        },
    )
    .unwrap();
    assert_eq!(total, 10, "disjoint total is the direct sum, window-independent");
    assert!(!lower_bound);
    assert_eq!(hits.len(), 2, "the caller's window still applies after the merge");
    assert_eq!(paths(&hits).len(), 2, "windowed hits stay distinct");
}

#[test]
fn multi_search_fuzzy_mode_uses_bounded_topdocs_and_keeps_sum_total() {
    // #211 regression: the fan-out must read each library with a bounded
    // limit. `usize::MAX` overflows TopNComputer's `vec_cap` (top_n * 2) on
    // the fuzzy path once it reaches TopDocs — every test above is
    // Mode::Precise and bypasses that collector, so only a real fuzzy run
    // catches it. #223 keeps the read bounded at SEARCH_GUARD. Simply
    // finishing this test proves there is no panic/OOM.
    let main = reader_with(&[
        ("/f/1.txt", "模糊跨库样本"),
        ("/f/2.txt", "模糊跨库样本"),
    ]);
    let local = reader_with(&[
        ("/l/3.txt", "模糊跨库样本"),
        ("/l/4.txt", "模糊跨库样本"),
    ]);
    let readers: Vec<&IndexReader> = vec![&main, &local];
    let (hits, total, lower_bound) = search_with_total_multi(
        &readers,
        "模糊跨库样本",
        &SearchOptions {
            mode: Mode::Fuzzy,
            limit: 2,
            offset: 0,
        },
    )
    .unwrap();
    assert_eq!(total, 4, "fuzzy total is the disjoint sum of per-library counts");
    assert!(!lower_bound, "fuzzy never reports a lower bound");
    assert!(!hits.is_empty(), "the fuzzy query must actually match via TopDocs");
    assert!(hits.len() <= 2, "the caller's window still applies after the merge");
    assert_eq!(paths(&hits).len(), hits.len(), "windowed hits stay distinct");
}

/// Independent reference for the new fast path: a byte-for-byte copy of
/// the pre-#223 `search_with_total_multi` fan-out merge body (full read per
/// library + per-path HashMap + dedup HashSet + overlap subtraction). Test
/// only. On disjoint libraries the two implementations must agree exactly.
fn legacy_full_merge_multi(
    readers: &[&IndexReader],
    query_str: &str,
    opts: &SearchOptions,
) -> (Vec<Hit>, usize, bool) {
    let mut merged: Vec<Hit> = Vec::new();
    let mut sum_total = 0usize;
    let mut total_is_lower_bound = false;
    let mut per_path: HashMap<String, usize> = HashMap::new();
    for reader in readers {
        let per_opts = SearchOptions {
            mode: opts.mode,
            offset: 0,
            limit: reader.searcher().num_docs() as usize,
        };
        let (hits, total, lower_bound) =
            search_with_total(reader, query_str, &per_opts).expect("legacy fan-out read");
        sum_total = sum_total.saturating_add(total);
        total_is_lower_bound |= lower_bound;
        let in_this_library: HashSet<&str> = hits.iter().map(|h| h.path.as_str()).collect();
        for path in in_this_library {
            *per_path.entry(path.to_string()).or_insert(0) += 1;
        }
        merged.extend(hits);
    }
    merged.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.mtime_i64.cmp(&a.mtime_i64))
    });
    let mut seen: HashSet<String> = HashSet::new();
    let distinct: Vec<Hit> = merged
        .into_iter()
        .filter(|h| seen.insert(h.path.clone()))
        .collect();
    let overlap: usize = per_path.values().map(|&n| n.saturating_sub(1)).sum();
    let total = sum_total.saturating_sub(overlap);
    let hits = distinct
        .into_iter()
        .skip(opts.offset)
        .take(opts.limit.max(1))
        .collect();
    (hits, total, total_is_lower_bound)
}

/// N disjoint in-memory libraries under `/bench/lib{lib}/f{ordinal}.txt`
/// (mirrors the benchmark harness). `wide = true` → every doc matches the
/// needle; `false` → exactly one doc per library matches.
fn disjoint_bench_readers(count: usize, wide: bool) -> Vec<IndexReader> {
    (0..count)
        .map(|lib| {
            let docs: Vec<(String, String)> = (0..12)
                .map(|ordinal| {
                    let path = format!("/bench/lib{lib}/f{ordinal:02}.txt");
                    let body = if wide {
                        format!("全局匹配样本 文档 {ordinal} 样本")
                    } else if ordinal == 0 {
                        format!("稀有命中标识 文档 {ordinal}")
                    } else {
                        format!("无关内容 文档 {ordinal}")
                    };
                    (path, body)
                })
                .collect();
            let refs: Vec<(&str, &str)> = docs
                .iter()
                .map(|(p, b)| (p.as_str(), b.as_str()))
                .collect();
            reader_with(&refs)
        })
        .collect()
}

fn assert_same_hits(label: &str, fast: &[Hit], legacy: &[Hit]) {
    assert_eq!(fast.len(), legacy.len(), "{label}: hit count");
    for (i, (a, b)) in fast.iter().zip(legacy.iter()).enumerate() {
        assert_eq!(a.path, b.path, "{label} hit {i}: path/order");
        assert_eq!(a.name, b.name, "{label} hit {i}: name");
        assert_eq!(a.ext, b.ext, "{label} hit {i}: ext");
        assert_eq!(a.category, b.category, "{label} hit {i}: category");
        assert_eq!(a.mtime_i64, b.mtime_i64, "{label} hit {i}: mtime");
        assert_eq!(a.size, b.size, "{label} hit {i}: size");
        assert_eq!(a.score, b.score, "{label} hit {i}: score");
        assert_eq!(
            a.matched_shards, b.matched_shards,
            "{label} hit {i}: matched_shards"
        );
        assert_eq!(a.verified, b.verified, "{label} hit {i}: verified");
    }
}

/// #223 equivalence guard. The new disjoint fast path must be byte-for-
/// byte identical to the pre-#223 full merge, for 1/2/3/4/5 readers
/// (covering the benchmark's locals=0/1/2/3/4), both modes, wide/narrow
/// hit shapes, and both a default and a non-default window. The non-default
/// window catches a fast path that forgets to forward the caller's opts.
///
/// Red→green note: on pairwise-disjoint libraries the old full merge reads
/// every hit and its overlap/dedup passes are no-ops, so this equivalence
/// guard PASSES on the pre-#223 code too — the red phase is structurally
/// unobservable. It is kept as a regression guard; the performance gain is
/// evidenced by docs/benchmarks/multilib-query-perf.md, not by this test.
#[test]
fn multi_disjoint_fast_path_matches_legacy_full_merge_in_both_modes() {
    for reader_count in [1usize, 2, 3, 4, 5] {
        for (wide, needle) in [(true, "全局匹配样本"), (false, "稀有命中标识")] {
            let owned = disjoint_bench_readers(reader_count, wide);
            let readers: Vec<&IndexReader> = owned.iter().collect();
            for mode in [Mode::Precise, Mode::Fuzzy] {
                for opts in [
                    SearchOptions { mode, limit: 20, offset: 0 },
                    SearchOptions { mode, limit: 3, offset: 1 },
                ] {
                    let label = format!(
                        "readers={reader_count} mode={mode:?} wide={wide} opts={opts:?}"
                    );
                    let fast = search_with_total_multi(&readers, needle, &opts)
                        .unwrap_or_else(|e| panic!("{label}: fast path: {e}"));
                    let legacy = legacy_full_merge_multi(&readers, needle, &opts);
                    assert_eq!(fast.1, legacy.1, "{label}: total");
                    assert_eq!(fast.2, legacy.2, "{label}: lower_bound");
                    assert_same_hits(&label, &fast.0, &legacy.0);

                    // Independently: total is the sum of per-library
                    // distinct-file counts, and the merged rows are unique.
                    let expected_total: usize = readers
                        .iter()
                        .map(|r| {
                            search_with_total(
                                r,
                                needle,
                                &SearchOptions { mode, offset: 0, limit: SEARCH_GUARD },
                            )
                            .unwrap()
                            .1
                        })
                        .sum();
                    assert_eq!(fast.1, expected_total, "{label}: total == sum of libraries");
                    let mut paths: Vec<&str> = fast.0.iter().map(|h| h.path.as_str()).collect();
                    let before = paths.len();
                    paths.sort_unstable();
                    paths.dedup();
                    assert_eq!(paths.len(), before, "{label}: no duplicate paths");
                }
            }
        }
    }
}

/// #223: explicitly verify the sum on libraries of *different* sizes
/// (the equivalence test above uses equal sizes).
#[test]
fn multi_disjoint_total_is_sum_of_distinct_counts_for_unequal_libraries() {
    let counts = [2usize, 3, 4, 5];
    let owned: Vec<IndexReader> = counts
        .iter()
        .enumerate()
        .map(|(lib, &n)| {
            let docs: Vec<(String, String)> = (0..n)
                .map(|i| {
                    (
                        format!("/unequal/lib{lib}/f{i}.txt"),
                        "不等库样本".to_string(),
                    )
                })
                .collect();
            let refs: Vec<(&str, &str)> = docs
                .iter()
                .map(|(p, b)| (p.as_str(), b.as_str()))
                .collect();
            reader_with(&refs)
        })
        .collect();
    let readers: Vec<&IndexReader> = owned.iter().collect();
    let (hits, total, lower_bound) = search_with_total_multi(
        &readers,
        "不等库样本",
        &SearchOptions { mode: Mode::Precise, limit: 20, offset: 0 },
    )
    .unwrap();
    let expected: usize = counts.iter().sum();
    assert_eq!(total, expected, "total is the direct sum: 2+3+4+5 = 14");
    assert!(!lower_bound);
    assert_eq!(hits.len(), expected, "all distinct files appear in the window");
    let mut paths: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
    let before = paths.len();
    paths.sort_unstable();
    paths.dedup();
    assert_eq!(paths.len(), before, "no duplicate path across libraries");
}

/// #219 code-review guard: pin the guard-truncation caliber at the pure
/// function seam. The `docs = 25000 > SEARCH_GUARD` baseline scenario had
/// only benchmark coverage; here a library holds more matches than the
/// 20k guard, so the fast path's per-library read is deliberately bounded
/// while the global window must still match the pre-#223 full merge
/// byte-for-byte.
///
/// Red→green note: on pairwise-disjoint libraries the old full merge is
/// itself byte-for-byte equivalent, so this equivalence guard PASSES on
/// the pre-#223 code too — the red phase against the old implementation is
/// structurally unobservable. It is kept as a regression guard; the
/// performance gain is evidenced by the benchmark doc, not by this test.
#[test]
fn multi_guard_truncated_read_matches_legacy_full_merge_in_both_modes() {
    const BIG_DOCS: usize = SEARCH_GUARD + 50;
    const SMALL_DOCS: usize = 8;
    const NEEDLE: &str = "护栏截断样本";

    // One library above the guard + one small disjoint library. Built once
    // and shared by both modes to keep the corpus-build cost to one pass.
    let big_docs: Vec<(String, String)> = (0..BIG_DOCS)
        .map(|i| {
            (
                format!("/guard/big/f{i:05}.txt"),
                format!("{NEEDLE} 文档 {i:05} 填充内容"),
            )
        })
        .collect();
    let big_refs: Vec<(&str, &str)> = big_docs
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_str()))
        .collect();
    let big = reader_with(&big_refs);

    let small_docs: Vec<(String, String)> = (0..SMALL_DOCS)
        .map(|i| {
            (
                format!("/guard/small/f{i:02}.txt"),
                format!("{NEEDLE} 文档 {i:02} 填充内容"),
            )
        })
        .collect();
    let small_refs: Vec<(&str, &str)> = small_docs
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_str()))
        .collect();
    let small = reader_with(&small_refs);

    assert!(
        big.searcher().num_docs() as usize > SEARCH_GUARD,
        "the synthetic library must exceed the 20k guard"
    );
    let readers: Vec<&IndexReader> = vec![&big, &small];

    for mode in [Mode::Precise, Mode::Fuzzy] {
        for opts in [
            SearchOptions { mode, limit: 20, offset: 0 },
            SearchOptions { mode, limit: 3, offset: 1 },
        ] {
            let label = format!("guard mode={mode:?} opts={opts:?}");
            let fast = search_with_total_multi(&readers, NEEDLE, &opts)
                .unwrap_or_else(|e| panic!("{label}: fast path: {e}"));
            let legacy = legacy_full_merge_multi(&readers, NEEDLE, &opts);
            assert_eq!(fast.1, legacy.1, "{label}: total");
            assert_eq!(fast.2, legacy.2, "{label}: lower_bound");
            assert_same_hits(&label, &fast.0, &legacy.0);

            assert!(
                fast.1 > SEARCH_GUARD,
                "{label}: disjoint total must exceed the 20k guard, got {}",
                fast.1
            );
            assert!(
                fast.0.len() <= opts.limit,
                "{label}: the caller's hit window must be respected"
            );
            let mut paths: Vec<&str> = fast.0.iter().map(|h| h.path.as_str()).collect();
            let before = paths.len();
            paths.sort_unstable();
            paths.dedup();
            assert_eq!(paths.len(), before, "{label}: no duplicate path");
        }
    }
}
