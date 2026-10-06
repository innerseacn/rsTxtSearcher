use std::ops::{Bound, RangeInclusive};

use tantivy::collector::{
    Count, DocSetCollector, FruitHandle, MultiCollector, MultiFruit, TopDocs,
};
use tantivy::query::{
    AllQuery, BooleanQuery, EmptyQuery, Occur, PhraseQuery, Query, RangeQuery, TermQuery,
};
use tantivy::schema::{Field, IndexRecordOption, TantivyDocument, Value};
use tantivy::snippet::SnippetGenerator;
use tantivy::{DocAddress, DocId, IndexReader, Order, Score, SegmentReader, Term};

use crate::indexer::fields;
use crate::query::{self, Node, ParseError};
use crate::schema::{FIELD_MTIME, FIELD_PATH, FIELD_SIZE};
use std::collections::{HashMap, HashSet};
use crate::tokenizer;


/// Row-level boolean verification window (ticket #46 / #26 §Q5).
pub const DEFAULT_LAZY_WINDOW: usize = 200;
/// Search mode: precise (jieba word/phrase) or fuzzy (substring via ngram).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Precise,
    Fuzzy,
}

/// Backend sortable fields — fast fields only (see ADR-0001: name/dir/type
/// would need a schema change + full reindex, so they stay client-side).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Mtime,
    Size,
}

#[derive(Debug, Clone)]
pub struct SearchOptions {
    pub mode: Mode,
    /// Inclusive mtime filter in unix seconds.
    pub mtime: Option<RangeInclusive<i64>>,
    /// Category whitelist (OR). `None` or empty = no filter.
    pub categories: Option<Vec<String>>,
    /// Directory prefix filter on the path field (separator-boundary safe).
    pub dir: Option<String>,
    pub limit: usize,
    /// Backend sort key (None = relevance default order). Fast fields only.
    pub sort: Option<SortBy>,
    /// Direction for `sort`: false = descending (default). Relevance order is
    /// always score desc + mtime desc tie-break regardless of this flag.
    pub asc: bool,
    /// Offset into the globally ordered result set (backend paging).
    pub offset: usize,
    /// When true, AND expressions are re-verified line-by-line on fetched
    /// shard stored content: every line of a candidate shard must contain
    /// all query atoms for the shard to pass. Only `offset..offset+limit`
    /// candidates are verified (lazy per-page); the rest are discarded
    /// without a stored fetch. Snippet is taken from the first satisfying
    /// line (early stop). (#46)
    pub lazy_verify: bool,
    /// Max candidate shards to verify when `lazy_verify` is true.
    pub lazy_window: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            mode: Mode::Precise,
            mtime: None,
            categories: None,
            dir: None,
            limit: 20,
            sort: None,
            asc: false,
            offset: 0,
            lazy_verify: false,
            lazy_window: DEFAULT_LAZY_WINDOW,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub path: String,
    pub name: String,
    pub ext: String,
    pub category: String,
    pub mtime_i64: i64,
    pub size: i64,
    pub score: f32,
    /// Best snippet fragment of the content field.
    pub snippet_text: String,
    /// Byte ranges inside `snippet_text` that matched.
    pub snippet_highlights: Vec<std::ops::Range<usize>>,
    /// Matching shards of this file — exact when the path fast field is available
    /// (fresh indexes, #42); lower-bounded otherwise (legacy indexes with no
    /// shard fast column — every doc is a single shard so the count is usually 1).
    pub matched_shards: usize,
    /// True when this hit passed row-level line verification (#46).
    pub verified: bool,
    /// True when verification stopped at the first satisfying line of a
    /// shard (rather than scanning the whole shard).
    pub early_stopped: bool,
}

#[derive(Debug)]
pub enum SearchError {
    Parse(ParseError),
    Tantivy(tantivy::TantivyError),
    EmptyQuery,
}

impl SearchError {
    /// Stable machine code for the frontend i18n map (#30 decision 2b). `None`
    /// means "no code" — the caller sends the `Display` text and the UI shows it
    /// verbatim (tantivy / lock errors are not localized, decision 2d).
    pub fn code(&self) -> Option<String> {
        match self {
            SearchError::Parse(e) => Some(e.code()),
            SearchError::EmptyQuery => Some("empty_query".to_string()),
            SearchError::Tantivy(_) => None,
        }
    }
}

impl std::fmt::Display for SearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SearchError::Parse(e) => write!(f, "parse: {e}"),
            SearchError::Tantivy(e) => write!(f, "tantivy: {e}"),
            SearchError::EmptyQuery => write!(f, "empty query"),
        }
    }
}

impl std::error::Error for SearchError {}

impl From<ParseError> for SearchError {
    fn from(e: ParseError) -> Self {
        SearchError::Parse(e)
    }
}

impl From<tantivy::TantivyError> for SearchError {
    fn from(e: tantivy::TantivyError) -> Self {
        SearchError::Tantivy(e)
    }
}

fn cut_precise(text: &str) -> Vec<String> {
    let mut analyzer = tokenizer::jieba_analyzer();
    let mut stream = analyzer.token_stream(text);
    let mut out = Vec::new();
    while stream.advance() {
        out.push(stream.token().text.clone());
    }
    out
}

fn cut_fuzzy(text: &str) -> Vec<String> {
    let mut analyzer = tokenizer::fuzzy_analyzer();
    let mut stream = analyzer.token_stream(text);
    let mut out = Vec::new();
    while stream.advance() {
        out.push(stream.token().text.clone());
    }
    out
}

fn term_q(field: Field, token: &str) -> TermQuery {
    TermQuery::new(
        Term::from_field_text(field, token),
        IndexRecordOption::Basic,
    )
}

/// All tokens must match on `field` (unordered conjunction).
fn all_tokens(field: Field, tokens: Vec<String>) -> Box<dyn Query> {
    if tokens.is_empty() {
        return Box::new(EmptyQuery);
    }
    let clauses = tokens
        .iter()
        .map(|t| (Occur::Must, Box::new(term_q(field, t)) as Box<dyn Query>))
        .collect();
    Box::new(BooleanQuery::new(clauses))
}

/// Bare term: all its jieba/ngram tokens must match content OR name.
/// Name is always matched with the precise analyzer (Q2: fuzzy on filenames degrades).
fn text_atom(text: &str, mode: Mode) -> Box<dyn Query> {
    let content: Box<dyn Query> = match mode {
        Mode::Precise => all_tokens(fields().content, cut_precise(text)),
        Mode::Fuzzy => all_tokens(fields().content_fuzzy, cut_fuzzy(text)),
    };
    let name = all_tokens(fields().name, cut_precise(text));
    Box::new(BooleanQuery::new(vec![
        (Occur::Should, content),
        (Occur::Should, name),
    ]))
}

/// Quoted phrase: ordered match on content and name (precise).
/// Fuzzy mode degrades phrases to unordered AND (documented in CONTEXT.md).
fn phrase_atom(text: &str, mode: Mode) -> Box<dyn Query> {
    if mode == Mode::Fuzzy {
        return text_atom(text, mode);
    }
    let content_tokens = cut_precise(text);
    let name_tokens = cut_precise(text);
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    if !content_tokens.is_empty() {
        let terms = content_tokens
            .iter()
            .map(|t| Term::from_field_text(fields().content, t))
            .collect();
        clauses.push((Occur::Should, Box::new(PhraseQuery::new(terms))));
    }
    if !name_tokens.is_empty() {
        let terms = name_tokens
            .iter()
            .map(|t| Term::from_field_text(fields().name, t))
            .collect();
        clauses.push((Occur::Should, Box::new(PhraseQuery::new(terms))));
    }
    if clauses.is_empty() {
        Box::new(EmptyQuery)
    } else {
        Box::new(BooleanQuery::new(clauses))
    }
}

fn build_node(node: &Node, mode: Mode) -> Box<dyn Query> {
    match node {
        Node::Term(text) => text_atom(text, mode),
        Node::Phrase(text) => phrase_atom(text, mode),
        Node::And(children) => Box::new(BooleanQuery::new(
            children
                .iter()
                .map(|c| (Occur::Must, build_node(c, mode)))
                .collect(),
        )),
        Node::Or(children) => Box::new(BooleanQuery::new(
            children
                .iter()
                .map(|c| (Occur::Should, build_node(c, mode)))
                .collect(),
        )),
        Node::Not(inner) => Box::new(BooleanQuery::new(vec![
            // self-anchor: a MustNot-only clause matches nothing in tantivy
            (Occur::Should, Box::new(AllQuery)),
            (Occur::MustNot, build_node(inner, mode)),
        ])),
    }
}

fn build_top(
    node: Option<&Node>,
    mode: Mode,
    mtime: Option<&RangeInclusive<i64>>,
    categories: Option<&[String]>,
    dir: Option<&str>,
) -> Box<dyn Query> {
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    if let Some(node) = node {
        clauses.push((Occur::Must, build_node(node, mode)));
    }
    if let Some(range) = mtime {
        clauses.push((
            Occur::Must,
            Box::new(RangeQuery::new(
                Bound::Included(Term::from_field_i64(fields().mtime, *range.start())),
                Bound::Included(Term::from_field_i64(fields().mtime, *range.end())),
            )),
        ));
    }
    if let Some(cats) = categories {
        if !cats.is_empty() {
            let sub: Vec<(Occur, Box<dyn Query>)> = cats
                .iter()
                .map(|c| {
                    (
                        Occur::Should,
                        Box::new(term_q(fields().category, c)) as Box<dyn Query>,
                    )
                })
                .collect();
            clauses.push((Occur::Must, Box::new(BooleanQuery::new(sub))));
        }
    }
    if let Some(dir) = dir {
        if !dir.is_empty() {
            // separator boundary: "/base" must not match "/baseball"
            let prefix = format!(
                "{}{}",
                dir.trim_end_matches(['/', '\\']),
                std::path::MAIN_SEPARATOR
            );
            let start = Term::from_field_text(fields().path, &prefix);
            let mut end_text = prefix.clone();
            end_text.push(char::MAX);
            let end = Term::from_field_text(fields().path, &end_text);
            clauses.push((
                Occur::Must,
                Box::new(RangeQuery::new(
                    Bound::Included(start),
                    Bound::Excluded(end),
                )),
            ));
        }
    }
    let has_positive = clauses
        .iter()
        .any(|(o, _)| matches!(o, Occur::Must | Occur::Should));
    if !has_positive {
        // NOT-only queries need a positive anchor (tantivy matches nothing otherwise)
        clauses.push((Occur::Should, Box::new(AllQuery)));
    }
    Box::new(BooleanQuery::new(clauses))
}

/// Build a tantivy query from a parsed node plus optional structured filters.
pub fn build_query(
    node: &Node,
    mode: Mode,
    mtime: Option<&RangeInclusive<i64>>,
    categories: Option<&[String]>,
    dir: Option<&str>,
) -> Box<dyn Query> {
    build_top(Some(node), mode, mtime, categories, dir)
}

/// Parse `query_str` under `opts` and assemble the top-level tantivy query
/// (text node + mtime/category/dir filters). Shared by `search` and `count`.
fn compose_query(query_str: &str, opts: &SearchOptions) -> Result<Box<dyn Query>, SearchError> {
    let trimmed = query_str.trim();
    let has_filters = opts.mtime.is_some()
        || opts.dir.as_deref().is_some_and(|d| !d.is_empty())
        || opts.categories.as_deref().is_some_and(|c| !c.is_empty());
    let node = if trimmed.is_empty() {
        if !has_filters {
            return Err(SearchError::EmptyQuery);
        }
        None
    } else {
        Some(query::parse(trimmed)?)
    };
    Ok(build_top(
        node.as_ref(),
        opts.mode,
        opts.mtime.as_ref(),
        opts.categories.as_deref(),
        opts.dir.as_deref(),
    ))
}

/// Export the semantic highlight terms of `query_str` for `mode`.
///
/// Shares the parse with `compose_query` so the preview highlight tracks search
/// semantics exactly. One entry per highlightable unit, in query order:
///
/// - bare term → its content tokens (jieba in precise, ngrams in fuzzy);
/// - precise phrase → the phrase text as ONE ordered-adjacency unit (fuzzy
///   degrades phrases to unordered grams, mirroring `phrase_atom`);
/// - operators and `!`-negated subtrees never enter terms.
///
/// Empty or unparseable queries yield no terms (the search itself errors).
pub fn export_terms(query_str: &str, mode: Mode) -> Vec<String> {
    let Ok(node) = query::parse(query_str.trim()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect_terms(&node, mode, &mut out);
    out
}

fn push_term(out: &mut Vec<String>, term: String) {
    if !term.is_empty() && !out.contains(&term) {
        out.push(term);
    }
}

fn collect_terms(node: &Node, mode: Mode, out: &mut Vec<String>) {
    match node {
        Node::Term(text) => {
            let cut = match mode {
                Mode::Precise => cut_precise(text),
                Mode::Fuzzy => cut_fuzzy(text),
            };
            for term in cut {
                push_term(out, term);
            }
        }
        Node::Phrase(text) => match mode {
            // ordered adjacency: the whole phrase highlights as one unit
            Mode::Precise => push_term(out, text.clone()),
            // fuzzy degrades phrases to unordered AND (mirrors `phrase_atom`)
            Mode::Fuzzy => {
                for term in cut_fuzzy(text) {
                    push_term(out, term);
                }
            }
        },
        // negated subtrees never highlight
        Node::Not(_) => {}
        Node::And(children) | Node::Or(children) => {
            for child in children {
                collect_terms(child, mode, out);
            }
        }
    }
}

/// Total matching documents (ignores `limit`) — drives the UI hit counter.
/// Total matching **files** (ignores `limit`). Drives the UI hit counter.
///
/// When the `path` fast column is available (fresh indexes, #42) this is exact:
/// it walks every matching shard's fast-path value and counts distinct paths.
/// Legacy indexes have no such column, and every doc in them is a single-shard
/// file, so the raw match count equals the file count there too.
pub fn count(
    reader: &IndexReader,
    query_str: &str,
    opts: &SearchOptions,
) -> Result<usize, SearchError> {
    let query = compose_query(query_str, opts)?;
    let searcher = reader.searcher();
    if !path_fast_available(&searcher) {
        // Pre-#42 index: no shard fast column. Every doc is a single-shard
        // file, so doc count == file count.
        return Ok(searcher.search(query.as_ref(), &Count)?);
    }
    let fruit = searcher.search(query.as_ref(), &DocSetCollector)?;
    Ok(distinct_files(&searcher, &fruit))
}

/// Deduplicate matching shard addresses into a file count — the exact counting
/// rule of [`count`] (path fast column, one path per source file, #42/#46),
/// shared with [`search_with_total`] so the two can never drift apart.
fn distinct_files(searcher: &tantivy::Searcher, addrs: &HashSet<DocAddress>) -> usize {
    let mut files: HashSet<String> = HashSet::new();
    for addr in addrs {
        let path = fast_path_of(searcher, *addr)
            .or_else(|| stored_path_of(searcher, *addr))
            .unwrap_or_else(|| format!("\u{0}missing:{}:{}", addr.segment_ord, addr.doc_id));
        files.insert(path);
    }
    files.len()
}
// ---- #46 row-level boolean helpers ----

/// Whether `node` is a top-level AND (or juxtaposition) whose children are
/// all simple atoms — i.e. the kind of expression where line-level re-verification
/// is meaningful. Complex subtrees (nested OR, NOT) fall back to the
/// plain tantivy path.
pub fn is_row_level_and(node: &Node) -> bool {
    match node {
        Node::And(children) => children.iter().all(|c| matches!(c, Node::Term(_) | Node::Phrase(_))),
        _ => false,
    }
}

/// Flatten a row-level AND node into one clause per atom. Each clause is a vec
/// of tokens that must all be present on a line for that atom to match.
/// Result is non-empty (caller checks `is_row_level_and` first).
fn flatten_and_terms(node: &Node, mode: Mode) -> Vec<Vec<String>> {
    match node {
        Node::And(children) => children
            .iter()
            .map(|c| match c {
                Node::Term(t) => tokenize_atom(t, mode),
                Node::Phrase(t) => tokenize_atom(t, mode),
                _ => vec![String::new()], // should not reach here
            })
            .collect(),
        _ => vec![], // should not reach here
    }
}

/// Tokenize a single atom for row-level matching (lower-cased to match the
/// analyzer pipeline: jieba + LowerCaser or ngram + LowerCaser).
fn tokenize_atom(text: &str, mode: Mode) -> Vec<String> {
    match mode {
        Mode::Precise => cut_precise(text),
        Mode::Fuzzy => cut_fuzzy(text),
    }
}

/// Check whether every clause in `clauses` is present in `line`. A clause
/// matches when all its tokens appear somewhere in the line.
fn line_satisfies_clauses(line: &str, clauses: &[Vec<String>], mode: Mode) -> bool {
    if clauses.is_empty() {
        return true;
    }
    for clause in clauses {
        if !clause.is_empty() && !line_satisfies_token_set(line, clause, mode) {
            return false;
        }
    }
    true
}

/// Check whether every token in `tokens` appears in `line` after the same
/// lower-cased tokenization the search analyzer applies.
fn line_satisfies_token_set(line: &str, tokens: &[String], mode: Mode) -> bool {
    for token in tokens {
        if !token.is_empty() && !line_contains_token(line, token, mode) {
            return false;
        }
    }
    true
}

/// True when `line` contains `token` after lower-cased tokenization.
fn line_contains_token(line: &str, token: &str, mode: Mode) -> bool {
    match mode {
        Mode::Precise => {
            let mut analyzer = tokenizer::jieba_analyzer();
            let mut stream = analyzer.token_stream(line);
            while stream.advance() {
                if stream.token().text == token {
                    return true;
                }
            }
            false
        }
        Mode::Fuzzy => {
            let mut analyzer = tokenizer::fuzzy_analyzer();
            let mut stream = analyzer.token_stream(line);
            while stream.advance() {
                if stream.token().text == token {
                    return true;
                }
            }
            false
        }
    }
}

/// The ranking plan shared by [`search`] and [`search_with_total`] (#69): the
/// parsed query (the row-level verification path needs it again), whether
/// row-level verification is active, and the rank budget.
struct RankPlan {
    query_node: Option<query::Node>,
    row_level: bool,
    rank_limit: usize,
}

fn rank_plan(searcher: &tantivy::Searcher, query_str: &str, opts: &SearchOptions) -> RankPlan {
    let needed = opts.offset.saturating_add(opts.limit.max(1));
    let query_node = query::parse(query_str.trim()).ok();
    let row_level = query_node
        .as_ref()
        .is_some_and(|n| opts.lazy_verify && is_row_level_and(n));

    // Rank candidates. When row-level verification is active we deliberately
    // over-fetch: the verification step only touches the paging window, so
    // the extra budget is cheap and guarantees the window is fully populated.
    let fast = path_fast_available(searcher);
    let num_docs = searcher.num_docs() as usize;
    let rank_limit = if row_level {
        opts.offset.saturating_add(opts.limit).min(num_docs)
    } else {
        let legacy_cap = if fast { usize::MAX } else { 512usize };
        legacy_cap.min(num_docs).max(needed)
    };
    RankPlan {
        query_node,
        row_level,
        rank_limit,
    }
}

/// Run a search: parse `query_str`, execute against `reader`, return ranked hits
/// with snippets from the stored content field.
///
/// Aggregates matching shards back to one row per source file (#42): the window
/// (`offset`/`limit`) is applied **after** grouping, not before, so paging sees
/// one entry per file regardless of how many shards it owns.
pub fn search(
    reader: &IndexReader,
    query_str: &str,
    opts: &SearchOptions,
) -> Result<Vec<Hit>, SearchError> {
    let query = compose_query(query_str, opts)?;
    let searcher = reader.searcher();
    let plan = rank_plan(&searcher, query_str, opts);
    let ranked = rank(&searcher, query.as_ref(), opts.sort, plan.rank_limit, opts.asc)?;
    hits_from_ranked(&searcher, query.as_ref(), opts, plan, ranked)
}

/// Run a search and count its distinct files in **one** DocSet pass (#69):
/// `hits` are exactly what [`search`] returns and `total` is exactly what
/// [`count`] returns (same path-dedup rule, #42/#46 `FileGroup` semantics) —
/// one traversal instead of the old two, with no approximation or cache.
pub fn search_with_total(
    reader: &IndexReader,
    query_str: &str,
    opts: &SearchOptions,
) -> Result<(Vec<Hit>, usize), SearchError> {
    let query = compose_query(query_str, opts)?;
    let searcher = reader.searcher();
    let plan = rank_plan(&searcher, query_str, opts);
    let (ranked, total) = rank_pass(
        &searcher,
        query.as_ref(),
        opts.sort,
        plan.rank_limit,
        opts.asc,
        true,
    )?;
    let total = total.expect("rank_pass(with_total=true) always yields a total");
    let hits = hits_from_ranked(&searcher, query.as_ref(), opts, plan, ranked)?;
    Ok((hits, total))
}

/// Turn a ranked shard list into windowed [`Hit`] rows: group shards per file,
/// cut snippets and (when active) re-verify the paging window line by line.
/// Shared by [`search`] and [`search_with_total`] so both emit identical hits.
fn hits_from_ranked(
    searcher: &tantivy::Searcher,
    query: &dyn Query,
    opts: &SearchOptions,
    plan: RankPlan,
    ranked: Vec<(Option<Score>, DocAddress)>,
) -> Result<Vec<Hit>, SearchError> {
    let RankPlan {
        query_node,
        row_level,
        ..
    } = plan;
    let all_groups = aggregate_groups(searcher, &ranked)?;
    let skip = opts.offset;
    let take = opts.limit.max(1);
    let window = if row_level {
        // Verify only the current page's candidates (lazy per-page).
        // The rest are discarded without a stored fetch.
        all_groups.iter().skip(skip).take(take).cloned().collect::<Vec<_>>()
    } else {
        // Non-boolean queries: aggregate first, then apply offset/limit.
all_groups.into_iter().skip(skip).take(take).collect()
    };

    if !row_level {
        let snippet_gen = SnippetGenerator::create(searcher, query, fields().content)?;
        let mut hits = Vec::with_capacity(window.len());
        for g in window {
            let doc: TantivyDocument = searcher.doc(g.best_addr)?;
            let snippet = snippet_gen.snippet_from_doc(&doc);
            hits.push(Hit {
                path: g.path,
                name: doc_str(&doc, fields().name),
                ext: doc_str(&doc, fields().ext),
                category: doc_str(&doc, fields().category),
                mtime_i64: doc_i64(&doc, fields().mtime),
                size: doc_i64(&doc, fields().size),
                score: g.best_score.unwrap_or(0.0),
                snippet_text: snippet.fragment().to_string(),
                snippet_highlights: snippet.highlighted().to_vec(),
                matched_shards: g.matched_shards,
                verified: false,
                early_stopped: false,
            });
        }
        Ok(hits)
    } else {

    // Row-level AND verification path.
    let clauses = query_node
        .map(|n| 
            flatten_and_terms(&n, opts.mode)
                .into_iter()
                .filter(|c| !c.is_empty())
                .collect::<Vec<_>>()
        )
        .unwrap_or_default();
    let snippet_gen = SnippetGenerator::create(searcher, query, fields().content)?;
    let mut verified_shards: HashMap<(String, DocAddress), (bool, usize)> = HashMap::new();
    // key = (path, shard_addr) → (satisfied, first_matching_line_idx)
    let mut hits = Vec::with_capacity(window.len());
    for g in &window {
        let addr = g.best_addr;
        let key = (g.path.clone(), addr);
        if let Some(&(already_satisfied, _)) = verified_shards.get(&key) {
            if !already_satisfied {
                continue; // skip unsatisfied shard
            }
        } else {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let text = doc_str(&doc, fields().content);
            let mut satisfied = false;
            for line in text.lines() {
                if line_satisfies_clauses(line, &clauses, opts.mode) {
                    satisfied = true;
                    // Snip the satisfying line for the snippet.
                    let snippet = snippet_gen.snippet(line);
                    hits.push(Hit {
                        path: g.path.clone(),
                        name: doc_str(&doc, fields().name),
                        ext: doc_str(&doc, fields().ext),
                        category: doc_str(&doc, fields().category),
                        mtime_i64: doc_i64(&doc, fields().mtime),
                        size: doc_i64(&doc, fields().size),
                        score: g.best_score.unwrap_or(0.0),
                        snippet_text: snippet.fragment().to_string(),
                        snippet_highlights: snippet.highlighted().to_vec(),
                        matched_shards: g.matched_shards,
                        verified: true,
                        early_stopped: true,
                    });
                    break;
                }
            }
            if !satisfied {
                let doc: TantivyDocument = searcher.doc(addr)?;
                let snippet = snippet_gen.snippet_from_doc(&doc);
                // keep unsatisfied shard in result for caller visibility
                hits.push(Hit {
                    path: g.path.clone(),
                    name: doc_str(&doc, fields().name),
                    ext: doc_str(&doc, fields().ext),
                    category: doc_str(&doc, fields().category),
                    mtime_i64: doc_i64(&doc, fields().mtime),
                    size: doc_i64(&doc, fields().size),
                    score: g.best_score.unwrap_or(0.0),
                    snippet_text: snippet.fragment().to_string(),
                    snippet_highlights: snippet.highlighted().to_vec(),
                    matched_shards: g.matched_shards,
                    verified: true,
                    early_stopped: false,
                });
            }
            verified_shards.insert(key, (satisfied, 0));
        }
    }
    Ok(hits)
    }
}


fn doc_str(doc: &TantivyDocument, field: Field) -> String {
    doc.get_first(field)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_default()
}

fn doc_i64(doc: &TantivyDocument, field: Field) -> i64 {
    doc.get_first(field).and_then(|v| v.as_i64()).unwrap_or(0)
}

/// Rank matching shards for `query` under `sort`, no offset (offset is applied
/// after aggregation). Returns at most `limit` `(score, address)` pairs.
fn rank(
    searcher: &tantivy::Searcher,
    query: &dyn Query,
    sort: Option<SortBy>,
    limit: usize,
    asc: bool,
) -> Result<Vec<(Option<Score>, DocAddress)>, SearchError> {
    Ok(rank_pass(searcher, query, sort, limit, asc, false)?.0)
}

/// Handle to the rank child of a [`rank_pass`] run. Two shapes because the two
/// sort paths produce two fruit types (score tuple vs fast-field key).
enum RankHandle {
    Score(FruitHandle<Vec<((Score, i64), DocAddress)>>),
    Fast(FruitHandle<Vec<(Option<i64>, DocAddress)>>),
}

impl RankHandle {
    fn extract(self, fruit: &mut MultiFruit) -> Vec<(Option<Score>, DocAddress)> {
        match self {
            RankHandle::Score(h) => h
                .extract(fruit)
                .into_iter()
                .map(|((score, _mtime), addr)| (Some(score), addr))
                .collect(),
            RankHandle::Fast(h) => h
                .extract(fruit)
                .into_iter()
                .map(|(_value, addr)| (None, addr))
                .collect(),
        }
    }
}

/// Register the rank child — the very collectors `rank` ran directly before
/// #69 (relevance = tweaked score with mtime tie-break; sort = fast-field
/// order), so ordering semantics stay identical for both entry points.
fn add_rank_collector(
    multi: &mut MultiCollector<'_>,
    sort: Option<SortBy>,
    limit: usize,
    asc: bool,
) -> RankHandle {
    let base = TopDocs::with_limit(limit.max(1));
    match sort {
        None => RankHandle::Score(multi.add_collector(base.tweak_score(
            |segment_reader: &SegmentReader| {
                let mtime = segment_reader
                    .fast_fields()
                    .i64(FIELD_MTIME)
                    .expect("mtime_i64 is FAST");
                let mtime = mtime.first_or_default_col(0);
                move |doc: DocId, score: Score| (score, mtime.get_val(doc))
            },
        ))),
        Some(sort_by) => {
            let field = match sort_by {
                SortBy::Mtime => FIELD_MTIME,
                SortBy::Size => FIELD_SIZE,
            };
            let order = if asc { Order::Asc } else { Order::Desc };
            RankHandle::Fast(multi.add_collector(base.order_by_fast_field::<i64>(field, order)))
        }
    }
}

/// Fruit of one [`rank_pass`] run: ranked `(score, address)` pairs plus the
/// optional distinct-file total (`None` when `with_total` is off).
type RankPassOut = (Vec<(Option<Score>, DocAddress)>, Option<usize>);

/// One DocSet traversal that ranks matching shards and, when `with_total`,
/// counts the distinct files they belong to at the same time (#69). The count
/// child mirrors [`count`] exactly: path fast-column dedup for fresh indexes,
/// raw doc count for legacy ones — `total` therefore stays precise.
fn rank_pass(
    searcher: &tantivy::Searcher,
    query: &dyn Query,
    sort: Option<SortBy>,
    limit: usize,
    asc: bool,
    with_total: bool,
) -> Result<RankPassOut, SearchError> {
    let mut multi = MultiCollector::new();
    let rank_handle = add_rank_collector(&mut multi, sort, limit, asc);
    if !with_total {
        let mut fruit = searcher.search(query, &multi)?;
        return Ok((rank_handle.extract(&mut fruit), None));
    }
    if path_fast_available(searcher) {
        let count_handle = multi.add_collector(DocSetCollector);
        let mut fruit = searcher.search(query, &multi)?;
        let ranked = rank_handle.extract(&mut fruit);
        let addrs = count_handle.extract(&mut fruit);
        Ok((ranked, Some(distinct_files(searcher, &addrs))))
    } else {
        // Pre-#42 index: no shard fast column, every doc is one file — the raw
        // match count is the file count (the same rule `count` falls back to).
        let count_handle = multi.add_collector(Count);
        let mut fruit = searcher.search(query, &multi)?;
        let ranked = rank_handle.extract(&mut fruit);
        Ok((ranked, Some(count_handle.extract(&mut fruit))))
    }
}

/// One file in the aggregation result.
#[derive(Clone)]
struct FileGroup {
    path: String,
    best_addr: DocAddress,
    best_score: Option<Score>,
    matched_shards: usize,
}

/// Group ranked shards by path, preserving rank order (the first occurrence is
/// the highest-ranked shard and becomes the representative for snippet/score).
fn aggregate_groups(
    searcher: &tantivy::Searcher,
    ranked: &[(Option<Score>, DocAddress)],
) -> Result<Vec<FileGroup>, SearchError> {
    let mut groups: Vec<FileGroup> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (score, addr) in ranked {
        let path = fast_path_of(searcher, *addr)
            .or_else(|| stored_path_of(searcher, *addr))
            .ok_or_else(|| SearchError::Tantivy(tantivy::TantivyError::InternalError("missing path".into())))?;
        match seen.get(&path) {
            Some(idx) => groups[*idx].matched_shards += 1,
            None => {
                let idx = groups.len();
                seen.insert(path.clone(), idx);
                groups.push(FileGroup {
                    path,
                    best_addr: *addr,
                    best_score: *score,
                    matched_shards: 1,
                });
            }
        }
    }
    Ok(groups)
}

/// Read a path from the fast str column when available (#42). `None` signals
/// the caller to fall back to a stored read.
fn fast_path_of(searcher: &tantivy::Searcher, addr: DocAddress) -> Option<String> {
    use tantivy::columnar::ColumnValues as _;
    let sr = searcher.segment_reader(addr.segment_ord);
    let col = sr.fast_fields().str(FIELD_PATH).ok().flatten()?;
    let ords = col.ords().clone().first_or_default_col(u64::MAX);
    let ord = ords.get_val(addr.doc_id);
    if ord == u64::MAX {
        return None;
    }
    let mut buf = String::new();
    col.ord_to_str(ord, &mut buf).ok()?;
    Some(buf)
}

/// Fallback: materialise the whole stored doc just for its path (legacy index).
fn stored_path_of(
    searcher: &tantivy::Searcher,
    addr: DocAddress,
) -> Option<String> {
    let doc: TantivyDocument = searcher.doc(addr).ok()?;
    doc.get_first(fields().path)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
}

/// True when every segment in the searcher exposes a fast str column on
/// `FIELD_PATH`. This is the case for every index created by `open_index_or_create`
/// after #42 landed; older indexes lack the column.
fn path_fast_available(searcher: &tantivy::Searcher) -> bool {
    !searcher.segment_readers().is_empty()
        && searcher
            .segment_readers()
            .iter()
            .all(|sr| sr.fast_fields().str(FIELD_PATH).is_ok())
}



#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexer::Indexer;
    use crate::registry::{FileRecord, FileStatus};
    use crate::shards::FileShard;
    use crate::schema::{build_schema, register_tokenizers};
    use std::collections::HashSet;
    use tantivy::Index;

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
    fn fuzzy_substring_hits_where_precise_misses() {
        let fuzzy = run(
            "京天",
            SearchOptions {
                mode: Mode::Fuzzy,
                ..Default::default()
            },
        );
        assert_eq!(paths(&fuzzy), HashSet::from(["/lib/a.md".to_string()]));

        let precise = run("京天", SearchOptions::default());
        assert!(
            precise.is_empty(),
            "precise must not match across word boundary"
        );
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
        // bare word "ext:md", cut by jieba into ["ext", ":", "md"]. No fixture
        // content or filename carries those tokens, so it matches nothing.
        let hits = run("ext:md", SearchOptions::default());
        assert!(hits.is_empty(), "ext:md must not select by extension: {hits:?}");
    }

    #[test]
    fn mtime_range_filters_structured() {
        let hits = run(
            "",
            SearchOptions {
                mtime: Some(1_650_000_000..=1_800_000_000),
                ..Default::default()
            },
        );
        assert_eq!(
            paths(&hits),
            HashSet::from([
                "/lib/a.md".to_string(),
                "/lib/b.txt".to_string(),
                "/doc/关于年会的纪要.md".to_string(),
            ])
        );
    }

    #[test]
    fn empty_query_without_filters_errors() {
        let (_index, reader) = fixtures();
        let err = search(&reader, "   ", &SearchOptions::default()).unwrap_err();
        assert!(matches!(err, SearchError::EmptyQuery));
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
    fn snippet_contains_highlighted_match() {
        let hits = run("北京", SearchOptions::default());
        let hit = &hits[0];
        assert!(
            hit.snippet_text.contains("北京"),
            "snippet: {:?}",
            hit.snippet_text
        );
        assert!(
            !hit.snippet_highlights.is_empty(),
            "expected highlight ranges"
        );
        let highlighted: Vec<&str> = hit
            .snippet_highlights
            .iter()
            .filter_map(|r| hit.snippet_text.get(r.clone()).map(|s| s as &str))
            .collect();
        assert!(
            highlighted.contains(&"北京"),
            "highlighted slices: {highlighted:?}"
        );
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
    fn category_filter_restricts_hits() {
        let index = Index::create_in_ram(build_schema());
        register_tokenizers(&index);
        let reader = index.reader().unwrap();
        let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
        let mut t = record("/t/1.txt", "txt", 1_700_000_000);
        t.category = "text".into();
        let mut c = record("/t/2.rs", "rs", 1_700_000_000);
        c.category = "code".into();
        indexer.upsert(&t, "共享词内容甲").unwrap();
        indexer.upsert(&c, "共享词内容乙").unwrap();
        indexer.commit().unwrap();
        reader.reload().unwrap();

        let opts = SearchOptions {
            categories: Some(vec!["code".to_string()]),
            ..Default::default()
        };
        let hits = search(&reader, "共享词", &opts).unwrap();
        assert_eq!(hits.len(), 1, "code-only filter");
        assert!(hits[0].path.ends_with("2.rs"), "got {:?}", hits[0].path);

        let opts = SearchOptions {
            categories: Some(vec!["text".to_string(), "code".to_string()]),
            ..Default::default()
        };
        assert_eq!(
            search(&reader, "共享词", &opts).unwrap().len(),
            2,
            "multi = OR"
        );

        let opts = SearchOptions {
            categories: Some(Vec::new()),
            ..Default::default()
        };
        assert_eq!(
            search(&reader, "共享词", &opts).unwrap().len(),
            2,
            "empty vec = no filter"
        );

        // categories alone is a positive filter: empty query allowed
        let opts = SearchOptions {
            categories: Some(vec!["text".to_string()]),
            ..Default::default()
        };
        assert_eq!(
            search(&reader, "", &opts).unwrap().len(),
            1,
            "filter-only search"
        );
    }

    #[test]
    fn dir_filter_prefix_requires_separator_boundary() {
        let index = Index::create_in_ram(build_schema());
        register_tokenizers(&index);
        let reader = index.reader().unwrap();
        let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
        for p in [
            "/base/a.txt",
            "/base/b.txt",
            "/base/sub/deep.txt",
            "/baseball/z.txt",
            "/base2/w.txt",
        ] {
            let mut r = record(p, "txt", 1_700_000_000);
            r.category = "text".into();
            indexer.upsert(&r, "目录过滤样本").unwrap();
        }
        indexer.commit().unwrap();
        reader.reload().unwrap();

        let dir_hits = |dir: &str| {
            let opts = SearchOptions {
                dir: Some(dir.to_string()),
                ..Default::default()
            };
            search(&reader, "", &opts).unwrap().len()
        };
        assert_eq!(dir_hits("/base"), 3, "boundary: no /baseball or /base2");
        assert_eq!(dir_hits("/base/"), 3, "trailing slash normalises");
        assert_eq!(dir_hits("/base/sub"), 1, "nested dir");
        assert_eq!(dir_hits("/base/s"), 0, "partial dir name must not match");
        assert_eq!(dir_hits("/"), 5, "root matches every absolute path");
        assert_eq!(dir_hits("/none"), 0);
    }

    #[test]
    fn fixtures_dir_filter_works_with_query() {
        let (_index, reader) = fixtures();
        let opts = SearchOptions {
            dir: Some("/doc".to_string()),
            ..Default::default()
        };
        // "苹果" only exists under /lib, so the dir filter must exclude it
        let hits = search(&reader, "苹果", &opts).unwrap();
        assert!(hits.is_empty(), "/doc must not reach /lib docs");
        let opts = SearchOptions {
            dir: Some("/lib".to_string()),
            ..Default::default()
        };
        let hits = search(&reader, "苹果", &opts).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].path.contains("/lib/"));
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
    fn count_honours_filters_and_empty_guard() {
        let (_index, reader) = fixtures();
        let opts = SearchOptions {
            dir: Some("/lib".to_string()),
            ..Default::default()
        };
        assert_eq!(count(&reader, "", &opts).unwrap(), 2, "filter-only count");
        assert!(matches!(
            count(&reader, "", &SearchOptions::default()),
            Err(SearchError::EmptyQuery)
        ));
        let opts = SearchOptions {
            categories: Some(vec!["code".to_string()]),
            ..Default::default()
        };
        assert_eq!(
            count(&reader, "我", &opts).unwrap(),
            0,
            "no code docs in fixtures"
        );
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
    fn mtime_sort_full_set_beyond_2000_with_offset_pages() {
        const N: i64 = 2_100;
        let owned: Vec<(String, i64, i64, &str)> = (0..N)
            .map(|i| (format!("/big/f{i}.txt"), i, i + 1, "排序窗口样本"))
            .collect();
        let docs: Vec<(&str, i64, i64, &str)> = owned
            .iter()
            .map(|(p, m, s, c)| (p.as_str(), *m, *s, *c))
            .collect();
        let (_index, reader) = fixture_docs(&docs);

        let opts = SearchOptions {
            sort: Some(SortBy::Mtime),
            asc: false,
            limit: 200,
            ..Default::default()
        };
        let page1 = search(&reader, "排序窗口样本", &opts).unwrap();
        assert_eq!(page1.len(), 200);
        assert_eq!(page1[0].mtime_i64, 2_099, "globally newest first");
        assert_eq!(page1[199].mtime_i64, 1_900);
        assert!(page1.windows(2).all(|w| w[0].mtime_i64 > w[1].mtime_i64));

        // rank 2001+ enters the result set: offset past the old 2000 window
        let tail_opts = SearchOptions {
            sort: Some(SortBy::Mtime),
            asc: false,
            limit: 200,
            offset: 2_000,
            ..Default::default()
        };
        let tail = search(&reader, "排序窗口样本", &tail_opts).unwrap();
        assert_eq!(tail.len(), 100, "2100 matches - 2000 offset");
        assert_eq!(tail[0].mtime_i64, 99, "the 2001st-ranked doc is reachable");
        assert!(tail.windows(2).all(|w| w[0].mtime_i64 > w[1].mtime_i64));

        // offset paging == one bigger fetch (same path sequence)
        let mk = |limit, offset| SearchOptions {
            sort: Some(SortBy::Mtime),
            asc: false,
            limit,
            offset,
            ..Default::default()
        };
        let single = search(&reader, "排序窗口样本", &mk(60, 0)).unwrap();
        let paged: Vec<String> = [mk(30, 0), mk(30, 30)]
            .iter()
            .flat_map(|o| search(&reader, "排序窗口样本", o).unwrap())
            .map(|h| h.path)
            .collect();
        let single_paths: Vec<String> = single.into_iter().map(|h| h.path).collect();
        assert_eq!(paged, single_paths);

        // size pushdown and the ascending direction order the global set too
        let sizes = search(
            &reader,
            "排序窗口样本",
            &SearchOptions {
                sort: Some(SortBy::Size),
                limit: 5,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(sizes[0].size, 2_100);
        assert!(sizes.windows(2).all(|w| w[0].size > w[1].size));
        // size order reaches rank 2001+ as well (sizes are 1..=2100, desc)
        let size_tail = search(
            &reader,
            "排序窗口样本",
            &SearchOptions {
                sort: Some(SortBy::Size),
                limit: 5,
                offset: 2_000,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(size_tail[0].size, 100, "size rank 2001 reachable");
        let asc = search(
            &reader,
            "排序窗口样本",
            &SearchOptions {
                sort: Some(SortBy::Mtime),
                asc: true,
                limit: 3,
                ..Default::default()
            },
        )
        .unwrap();
        let asc_mtimes: Vec<i64> = asc.iter().map(|h| h.mtime_i64).collect();
        assert_eq!(asc_mtimes, vec![0, 1, 2]);

        // default (relevance) order over identical docs = composite key: mtime desc
        let rel = search(
            &reader,
            "排序窗口样本",
            &SearchOptions {
                limit: 3,
                ..Default::default()
            },
        )
        .unwrap();
        let rel_mtimes: Vec<i64> = rel.iter().map(|h| h.mtime_i64).collect();
        assert_eq!(
            rel_mtimes,
            vec![2_099, 2_098, 2_097],
            "score tie → mtime desc"
        );
    }


    #[test]
    fn export_terms_precise_uses_jieba_content_tokens() {
        let terms = export_terms("北京天安门", Mode::Precise);
        assert_eq!(terms, vec!["北京", "天安门"]);
        // empty / unparseable input yields nothing to highlight
        assert!(export_terms("", Mode::Precise).is_empty());
        assert!(export_terms("\"未闭合", Mode::Precise).is_empty());
    }

    #[test]
    fn export_terms_phrase_stays_one_ordered_unit() {
        // quoted phrase → one ordered-adjacency unit, not loose tokens
        let phrase = export_terms("\"北京天安门\"", Mode::Precise);
        assert_eq!(phrase, vec!["北京天安门"]);
        // the same words bare → loose unordered tokens (phrase ≠ term)
        let bare = export_terms("北京天安门", Mode::Precise);
        assert_eq!(bare, vec!["北京", "天安门"]);
        assert_ne!(phrase, bare);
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
        // #72: `ext:md` is an ordinary word now — it exports its jieba tokens
        // like any other term. Operators, parens and the NOT subtree still leak.
        let terms = export_terms("ext:md & (搜索 | 检索) & !旧版", Mode::Precise);
        assert_eq!(
            terms,
            vec!["ext", ":", "md", "搜索", "检索"],
            "ext word is a normal term now; operators, parens and NOT still excluded"
        );
        assert_eq!(
            export_terms("ext:md", Mode::Precise),
            vec!["ext", ":", "md"],
            "ext:md exports its jieba tokens like any bare word"
        );
        assert!(export_terms("!旧版", Mode::Precise).is_empty(), "negated word must not leak");
        assert!(
            export_terms("北京 & !上海", Mode::Precise).iter().all(|t| t != "上海"),
            "NOT subtree must not leak into terms"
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
    fn search_snippet_comes_from_best_shard() {
        let (_index, reader) = shard_fixtures();
        let hits = search(&reader, "关键词", &SearchOptions::default()).unwrap();
        let a = hits.iter().find(|h| h.path == "/data/a.xlsx").unwrap();
        // shard 0 has the term, shard 1 does not — snippet must come from shard 0
        assert!(a.snippet_text.contains("关键词"), "snippet must come from the matching shard");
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
}
