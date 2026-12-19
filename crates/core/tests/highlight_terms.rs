//! #38 preview-highlight semantics — the backend half as an integration test.
//!
//! The UI `<mark>` rendering is out of scope here (UI changes are not manually
//! tested per the 2026-12-09 standing order); what is pinned here is the payload
//! the preview highlight is driven by:
//!
//! - `search::export_terms` → the semantic terms the preview marks (随模式变化),
//! - `snippet_for_path` ranges → the ranges the hover popup marks (#74).
//!
//! Both are asserted against a real on-disk index over real files, so the terms
//! are checked against documents that actually matched — not just against the
//! parser in isolation.
//!
//! Note on "语法模式": since #48 the UI has only 精准/模糊 — the boolean /
//! `!` parser is *always* active, so the syntax semantics this file
//! pins are exercised as a syntax expression under each `Mode`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileRecord, FileStatus};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{export_terms, search, snippet_for_path, Hit, Mode, SearchOptions};
use tantivy::{Index, IndexReader};

/// Three documents chosen so the three highlight modes diverge on one word:
///
/// - `a.md` — 北京天安门 + 长城 + 旧版 (the NOT subtree has something to exclude)
/// - `b.txt` — 苹果香蕉 (no 北京, so `北京 & !旧版` drops it)
/// - `c.md` — 北京 … 天安门 but *not* adjacent, no 旧版 (so precise ANDs it in
///   while a quoted phrase and fuzzy both drop it; also the only
///   `北京 & !旧版` hit)
fn fixture(tag: &str) -> (IndexReader, PathBuf) {
    let root = std::env::temp_dir().join(format!("rstxt-hl-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("index")).unwrap();

    let docs = [
        (
            root.join("a.md"),
            "我爱北京天安门，长城的雪景很壮观。这是旧版草稿。",
            "md",
        ),
        (root.join("b.txt"), "苹果香蕉汁配方。", "txt"),
        (
            root.join("c.md"),
    "讨论了北京的秋天，也去看了天安门。",
            "md",
        ),
    ];

    let index = Index::create_in_dir(root.join("index"), build_schema()).unwrap();
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    for (path, content, ext) in &docs {
        let mtime = 1_700_000_000;
        indexer
            .upsert(
                &FileRecord {
                    path: path.to_string_lossy().to_string(),
                    ext: (*ext).to_string(),
                    category: "text".into(),
                    mtime_i64: mtime,
                    size: content.len() as i64,
                    indexed_at: Some(mtime),
                    status: FileStatus::Indexed,
                    fail_detail: None,
                    failed_at: None,
                    no_text_layer: false,
                },
                content,
            )
            .unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();
    (reader, root)
}

fn opts(mode: Mode) -> SearchOptions {
    SearchOptions {
        mode,
        ..Default::default()
    }
}

/// Indexed path of a fixture document, as the index stores it.
fn at(root: &Path, name: &str) -> String {
    root.join(name).to_string_lossy().to_string()
}

fn paths(hits: &[Hit]) -> HashSet<String> {
    hits.iter().map(|h| h.path.clone()).collect()
}

/// The slices the hover popup actually marks, in fragment order. Delegates to
/// the on-demand `snippet(path, query)` chain (#74); a miss (no fragment) marks
/// nothing.
fn marked(reader: &IndexReader, query: &str, mode: Mode, hit: &Hit) -> Vec<String> {
    let Some(snip) = snippet_for_path(reader, &hit.path, query, &opts(mode)).expect("reader is fine")
    else {
        return Vec::new();
    };
    snip.highlights
        .iter()
        .filter_map(|r| snip.text.get(r.clone()).map(|s| s.to_string()))
        .collect()
}

/// #92 — the two modes no longer highlight the same spans, and precise is now
/// the *stricter* matcher: a literal substring implies every one of its
/// n-grams is present, so precise hits are always a subset of fuzzy hits. Both
/// facts are pinned here because the preview highlight is driven by whichever
/// set the backend exports.
#[test]
fn precise_exports_the_literal_atom_and_fuzzy_exports_grams() {
    let (reader, root) = fixture("same-word");
    let query = "北京天安门";

    // 精准: the atom itself — one mark, exactly what `contains` looks for.
    assert_eq!(
        export_terms(query, Mode::Precise),
        vec!["北京天安门".to_string()],
        "precise highlights the literal atom as one unit"
    );

    // 模糊: ngram(1–2) of the same string.
    assert_eq!(
        export_terms(query, Mode::Fuzzy),
        vec![
            "北", "北京", "京", "京天", "天", "天安", "安", "安门", "门",
        ]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>(),
        "fuzzy highlights ngrams, so it can mark partial words"
    );

    let precise: HashSet<String> = export_terms(query, Mode::Precise).into_iter().collect();
    let fuzzy: HashSet<String> = export_terms(query, Mode::Fuzzy).into_iter().collect();
    assert!(
        fuzzy.contains("京天") && !precise.contains("京天"),
        "cross-boundary gram is fuzzy-only: precise marks the literal, nothing finer"
    );

    // Both modes now agree on *which file* 「北京天安门」 is in — c.md carries
    // 北京 and 天安门 but not next to each other, so neither mode takes it.
    let precise_hits = search(&reader, query, &opts(Mode::Precise)).unwrap();
    assert_eq!(
        paths(&precise_hits),
        HashSet::from([at(&root, "a.md")]),
        "precise: the literal must appear contiguously"
    );
    let fuzzy_hits = search(&reader, query, &opts(Mode::Fuzzy)).unwrap();
    assert_eq!(
        paths(&fuzzy_hits),
        HashSet::from([at(&root, "a.md")]),
        "fuzzy: every gram must be present"
    );

    // The invariant #92 buys, stated once: a literal substring implies every
    // one of its n-grams is present, so precise can never return a file fuzzy
    // rejects. (ADR-0003 calls recall *complete*; this is the property that
    // makes the budget a truncation of the count, never a source of misses
    // inside the verified window.)
    for q in ["北京", "安门", "北京天安门", "京天", "长城", "秋"] {
        let precise_set = paths(&search(&reader, q, &opts(Mode::Precise)).unwrap());
        let fuzzy_set = paths(&search(&reader, q, &opts(Mode::Fuzzy)).unwrap());
        assert!(
            precise_set.is_subset(&fuzzy_set),
            "{q:?}: precise {precise_set:?} must be a subset of fuzzy {fuzzy_set:?}"
        );
    }

    // 京天 spans the 北京|天安门 boundary. #92 exists so that precise can see
    // it — crossing a word boundary is the whole point of the change.
    for mode in [Mode::Precise, Mode::Fuzzy] {
        let hits = paths(&search(&reader, "京天", &opts(mode)).unwrap());
        assert_eq!(
            hits,
            HashSet::from([at(&root, "a.md")]),
            "京天 occurs verbatim in a.md only — {mode:?}"
        );
    }

    fs::remove_dir_all(&root).unwrap();
}

/// Done when #2 — 语法表达式: the `!` subtree and the operators / parentheses
/// themselves never reach the highlight terms. #72: `ext:md` is an ordinary
/// word now, so it exports its jieba tokens like any other term. The parser is
/// always active (#48), so this holds under both modes.
#[test]
fn highlight_terms_syntax_expression_excludes_operators_and_not() {
    let (reader, root) = fixture("syntax");

    let precise = export_terms("ext:md & (北京 | 长城) & !旧版", Mode::Precise);
    assert_eq!(
        precise,
        vec!["ext:md", "北京", "长城"],
        "each atom is one literal; operators, parens and NOT still excluded"
    );

    // Same expression under fuzzy: grams of every positive atom, still nothing
    // from the NOT subtree or the operators.
    let fuzzy = export_terms("ext:md & (北京 | 长城) & !旧版", Mode::Fuzzy);
    assert_eq!(
        fuzzy,
        vec![
            "e", "ex", "x", "xt", "t", "t:", ":", ":m", "m", "md", "d", "北", "北京", "京",
            "长", "长城", "城",
        ]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>(),
        "fuzzy degrades every atom to grams and still excludes NOT/operators"
    );

    // Belt and braces on the raw shapes: `ext:md` exports its jieba tokens
    // (it is a word now), while the NOT subtree still yields nothing.
    assert_eq!(
        export_terms("ext:md", Mode::Precise),
        vec!["ext:md"],
        "ext:md is a word now: it exports as one literal atom"
    );
    for q in ["!旧版", "北京 & !旧版"] {
        assert!(
            !export_terms(q, Mode::Precise).iter().any(|t| t.contains("旧版")),
            "negated word leaked into terms for {q:?}"
        );
    }

    // The NOT subtree must still *filter* — the terms dropping 旧版 is not the
    // same as the search ignoring it.
    let hits = search(&reader, "北京 & !旧版", &opts(Mode::Precise)).unwrap();
    let hit_paths = paths(&hits);
    assert_eq!(hit_paths.len(), 1, "a.md is excluded by !旧版: {hit_paths:?}");
    assert!(hit_paths.iter().any(|p| p.ends_with("c.md")));
    assert!(
        !hit_paths.iter().any(|p| p.ends_with("a.md")),
        "NOT must still narrow the result set"
    );

    fs::remove_dir_all(&root).unwrap();
}

/// #92 — 引号短语 and a bare word are now the *same* atom: quotes only promise
/// "this run is one literal", and one literal is all a bare word is too. The
/// fuzzy side is unchanged (grams, so no whole-phrase term).
#[test]
fn highlight_terms_quoted_phrase_equals_the_bare_literal_in_precise() {
    let (reader, root) = fixture("phrase");
    let phrase = "\"北京天安门\"";

    assert_eq!(
        export_terms(phrase, Mode::Precise),
        export_terms("北京天安门", Mode::Precise),
        "quotes are a hint about atom boundaries, nothing more"
    );
    assert_eq!(
        export_terms("北京 天安门", Mode::Precise),
        vec!["北京", "天安门"],
        "bare juxtaposition is still two separate atoms (per-file AND)"
    );

    // Fuzzy degrades the phrase to unordered grams, so the whole-phrase term
    // must NOT appear (mirrors the fuzzy atom builder).
    let fuzzy = export_terms(phrase, Mode::Fuzzy);
    assert!(
        !fuzzy.contains(&"北京天安门".to_string()),
        "fuzzy phrases degrade to grams: {fuzzy:?}"
    );
    assert!(fuzzy.contains(&"北京".to_string()) && fuzzy.contains(&"安门".to_string()));

    // Both forms match the same file — the phrase is still a *literal*, so
    // c.md (北京 … 天安门, not adjacent) is out for the same reason the unquoted
    // form leaves it out now.
    let hits = search(&reader, phrase, &opts(Mode::Precise)).unwrap();
    assert_eq!(paths(&hits), HashSet::from([at(&root, "a.md")]));
    let bare = search(&reader, "北京天安门", &opts(Mode::Precise)).unwrap();
    assert_eq!(paths(&bare), paths(&hits));

    // …but a *spaced* phrase is a different literal, and only the line that
    // spells it with a space satisfies it. Guards the "quotes keep spaces
    // verbatim" half of the contract.
    let spaced = search(&reader, "\"北京 天安门\"", &opts(Mode::Precise)).unwrap();
    assert!(spaced.is_empty(), "no fixture spells 北京␣天安门: {spaced:?}");

    fs::remove_dir_all(&root).unwrap();
}

/// A NOT-only query returns hits but **no** terms — the preview must not mark
/// `旧版` merely because the query is syntactically non-empty. #72: `ext:md`
/// is an ordinary word now — it exports its jieba tokens, it just matches
/// nothing in these fixtures.
#[test]
fn highlight_terms_operator_only_query_returns_hits_without_terms() {
    let (reader, root) = fixture("oponly");

    let hits = search(&reader, "!旧版", &opts(Mode::Precise)).unwrap();
    assert_eq!(hits.len(), 2, "everything except a.md");
    assert!(
        export_terms("!旧版", Mode::Precise).is_empty(),
        "a NOT-only query highlights nothing"
    );

    let hits = search(&reader, "ext:md", &opts(Mode::Precise)).unwrap();
    assert_eq!(hits.len(), 0, "ext:md matches no fixture content or name");
    assert_eq!(
        export_terms("ext:md", Mode::Precise),
        vec!["ext:md"],
        "ext:md is a word now: it exports as one literal atom"
    );

    fs::remove_dir_all(&root).unwrap();
}

/// The contract tying the two highlight chains together: whatever the popup
/// marks must be a term the preview is allowed to mark too. (Per GLOSSARY.md the
/// two chains cannot feed each other — `snippet_for_path` ranges are byte
/// ranges inside one ~150-char fragment, `export_terms` are the semantic units — but
/// they must agree on *which* words count as a match.)
#[test]
fn highlight_terms_agree_with_snippet_highlight_ranges() {
    let (reader, root) = fixture("agree");
    let query = "北京天安门";

    let terms: HashSet<String> = export_terms(query, Mode::Precise).into_iter().collect();
    let hits = search(&reader, query, &opts(Mode::Precise)).unwrap();
    assert_eq!(hits.len(), 1, "only a.md holds the literal contiguously");
    for hit in &hits {
        let marked = marked(&reader, query, Mode::Precise, hit);
        let snip = snippet_for_path(&reader, &hit.path, query, &opts(Mode::Precise))
            .expect("reader is fine")
            .expect("precise hit must have a fragment");
        assert!(
            !marked.is_empty(),
            "precise summary must mark its match: {:?}",
            snip.text
        );
        assert!(
            marked.contains(&"北京天安门".to_string()),
            "summary must mark the literal atom: {marked:?}"
        );
        for slice in &marked {
            assert!(
                terms.contains(slice),
                "summary marked {slice:?}, which is not an exported term: {terms:?}"
            );
        }
    }

    // Fuzzy: terms are always exported; the summary is allowed to be empty
    // (known limitation, GLOSSARY.md #29 — the fuzzy snippet has no candidates),
    // but any range it does produce must still be inside the fuzzy term set.
    let fuzzy_terms: HashSet<String> = export_terms(query, Mode::Fuzzy).into_iter().collect();
    let fuzzy_hits = search(&reader, query, &opts(Mode::Fuzzy)).unwrap();
    assert_eq!(fuzzy_hits.len(), 1, "only a.md has every gram of 北京天安门");
    for hit in &fuzzy_hits {
        for slice in marked(&reader, query, Mode::Fuzzy, hit) {
            assert!(
                fuzzy_terms.contains(&slice),
                "fuzzy summary marked {slice:?}, outside {fuzzy_terms:?}"
            );
        }
    }

    fs::remove_dir_all(&root).unwrap();
}

/// The summary of a syntax query must not mark the negated word — the manual
/// item only ever asked about the preview, but the summary shares the query
/// and is what a user reads first. #72: `ext:` is gone, so there is no field
/// word to skip anymore.
#[test]
fn highlight_terms_syntax_query_snippet_skips_negated_words() {
    let (reader, root) = fixture("syntax-snippet");

    let hits = search(&reader, "北京 & !旧版", &opts(Mode::Precise)).unwrap();
    assert_eq!(hits.len(), 1, "only c.md survives !旧版");
    for hit in &hits {
        for slice in marked(&reader, "北京 & !旧版", Mode::Precise, hit) {
            assert!(
                !slice.contains("旧版"),
                "negated word must not be marked: {slice:?}"
            );
        }
    }

    fs::remove_dir_all(&root).unwrap();
}

/// An unparseable query exports nothing — the search errors out and the preview
/// must not mark a half-parsed query.
#[test]
fn highlight_terms_unparseable_query_exports_nothing() {
    for q in ["\"未闭合", "北京 &", "a)"] {
        assert!(
            export_terms(q, Mode::Precise).is_empty(),
            "unparseable {q:?} must not export terms"
        );
        assert!(
            export_terms(q, Mode::Fuzzy).is_empty(),
            "unparseable {q:?} must not export terms (fuzzy)"
        );
    }
}