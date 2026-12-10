use rayon::prelude::*;
use tantivy::collector::{
    Count, DocSetCollector, FruitHandle, MultiCollector, MultiFruit, TopDocs,
};
use tantivy::query::{
    AllQuery, BooleanQuery, EmptyQuery, Occur, Query, QueryClone, TermQuery,
};
use tantivy::schema::{Field, IndexRecordOption, TantivyDocument, Value};
use tantivy::snippet::SnippetGenerator;
use tantivy::{DocAddress, DocId, IndexReader, Score, SegmentReader, Term};

use crate::indexer::fields;
use crate::preview::SEARCH_GUARD;
use crate::query::{self, Node, ParseError};
use crate::schema::{FIELD_MTIME, FIELD_PATH};
use std::collections::{HashMap, HashSet};
use crate::tokenizer;
use std::time::{Duration, Instant};

/// #290: optional per-stage timings for one query. All fields stay zero unless
/// the caller opted in through [`search_with_total_multi_profiled`]; the normal
/// search path allocates nothing and calls no `Instant::now()`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhaseTimings {
    /// Query parse + top-level query assembly.
    pub parse: Duration,
    /// Recall (n-gram / literal shards) plus relevance ranking.
    pub recall_rank: Duration,
    /// Grouping into files, precise-mode verification and doc read-back.
    pub collect: Duration,
}

/// Timing of one library inside a fan-out query.
#[derive(Debug, Clone, Default)]
pub struct LibraryTiming {
    /// Wall time of the whole library query.
    pub total: Duration,
    pub phases: PhaseTimings,
}

/// Timings of one fan-out query: one row per library plus the merge/window step.
#[derive(Debug, Clone, Default)]
pub struct SearchTimings {
    pub libraries: Vec<LibraryTiming>,
    /// Debug-dedup assertion + global sort + windowing.
    pub merge: Duration,
}


/// Verification budget (#92): the number of candidate shards a precise-mode
/// query may read back and `contains`-verify before it stops. Precise recall
/// is deliberately over-broad (n-gram candidates ≫ literal hits — searching
/// 「搜索」 recalls every file containing 「搜」 or 「索」), so an unbounded
/// verification is close to a full-library body scan. Exhausting the budget
/// returns what was verified and flips `total` to a **lower bound** — never a
/// silent cut (ADR-0003, GLOSSARY.md「精准模式」). Same order of magnitude as the
/// IPC result guard.
pub const VERIFY_BUDGET: usize = 20_000;

/// Upper bound on the fragment the precise snippet path hands back, in chars.
/// The hover popup renders one short line, not a whole minified source line.
const SNIPPET_LINE_CHARS: usize = 200;

/// Search mode: precise (literal substring, #92) or fuzzy (n-gram, any position).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Precise,
    Fuzzy,
}

#[derive(Debug, Clone)]
pub struct SearchOptions {
    pub mode: Mode,
    pub limit: usize,
    /// Offset into the ordered result set. The IPC layer always fetches one
    /// full window from offset 0 since #70 (server-side sort/paging retired);
    /// kept for the rank budget and tests.
    pub offset: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            mode: Mode::Precise,
            limit: 20,
            offset: 0,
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
    /// Matching shards of this file — exact when the path fast field is available
    /// (fresh indexes, #42); lower-bounded otherwise (legacy indexes with no
    /// shard fast column — every doc is a single shard so the count is usually 1).
    pub matched_shards: usize,
    /// True when this hit was proven by reading back stored text — precise
    /// mode always is (literal `contains` verification, #92); fuzzy hits are
    /// pure recall and come back `false`.
    pub verified: bool,
}

/// Outcome of a precise-mode run (#92): the windowed hits, the **total** and
/// whether that total is exact. `total_is_lower_bound` is the machine-readable
/// 「下界口径」 flag the IPC response carries (#92 item 6): when the
/// [`VERIFY_BUDGET`] ran out, `total` counts only the verified candidates and
/// the real number is somewhere above it.
pub struct LiteralSearch {
    pub hits: Vec<Hit>,
    pub total: usize,
    pub total_is_lower_bound: bool,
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

/// jieba-scoped query over the stored `content` / `name` fields.
///
/// Since #92 this is **not** a search path any more: precise matching is a
/// literal `contains` check (#92 item 2/8), so the jieba fields only survive as
/// the snippet ranking signal — GLOSSARY.md「高亮与预览」: 「片段择优仍用 jieba
/// term 评分」. It picks which window of a shard the hover popup shows; it never
/// decides whether a file matches. A quoted phrase is just its literal text
/// here too: PhraseQuery is retired (#92 item 3).
fn snippet_scoring_query(node: &Node) -> Box<dyn Query> {
    match node {
        Node::Term(text) | Node::Phrase(text) => text_atom(text, Mode::Precise),
        Node::And(children) => Box::new(BooleanQuery::new(
            children
                .iter()
                .map(|c| (Occur::Must, snippet_scoring_query(c)))
                .collect(),
        )),
        Node::Or(children) => Box::new(BooleanQuery::new(
            children
                .iter()
                .map(|c| (Occur::Should, snippet_scoring_query(c)))
                .collect(),
        )),
        Node::Not(inner) => Box::new(BooleanQuery::new(vec![
            (Occur::Should, Box::new(AllQuery)),
            (Occur::MustNot, snippet_scoring_query(inner)),
        ])),
    }
}

fn build_top(node: Option<&Node>, mode: Mode) -> Box<dyn Query> {
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    if let Some(node) = node {
        clauses.push((Occur::Must, build_node(node, mode)));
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

fn build_node(node: &Node, mode: Mode) -> Box<dyn Query> {
    match node {
        // PhraseQuery retired (#92 item 3): a quoted run is one continuous
        // literal in precise mode and an unordered AND in fuzzy mode — both
        // handled by the literal/fuzzy paths, neither builds a PhraseQuery.
        Node::Term(text) | Node::Phrase(text) => text_atom(text, mode),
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
            (Occur::Should, Box::new(AllQuery)),
            (Occur::MustNot, build_node(inner, mode)),
        ])),
    }
}

// ---- #92: precise mode = literal substring, verified per candidate ----
//
// Tantivy has no substring retrieval over a body field, so precise mode is two
// stages (ADR-0003):
//
//   1. **recall** — n-gram terms on `content_fuzzy` / `name_fuzzy`. A literal
//      that occurs implies all of its 1/2-grams occur, so a conjunction over
//      the grams is a *complete* (over-broad) candidate filter.
//   2. **verify** — read the stored `content` / `name` back and `contains` the
//      literal, case-folded on both sides.
//
// The boolean structure survives stage 2: recall keeps the tree shape so an AND
// narrows the candidates early, and the same tree is then evaluated over each
// file's verified literals — which is what makes AND per-file (an atom may sit
// on any line of the file) and NOT operate on verified facts rather than on
// n-gram guesses.

/// Every literal a precise query needs to verify, folded to lowercase and
/// deduplicated. Negated atoms are included: `!旧版` is only decidable if we
/// read the body back and look for 「旧版」 there.
fn collect_literals(node: &Node, out: &mut Vec<String>) {
    match node {
        Node::Term(text) | Node::Phrase(text) => {
            let folded = text.to_lowercase();
            if !folded.is_empty() && !out.contains(&folded) {
                out.push(folded);
            }
        }
        Node::And(children) | Node::Or(children) => {
            for child in children {
                collect_literals(child, out);
            }
        }
        Node::Not(inner) => collect_literals(inner, out),
    }
}

/// n-gram recall for one literal atom: every 1/2-gram of `text` must appear in
/// `content_fuzzy` **or** `name_fuzzy`. Over-broad by construction (that is
/// what makes it complete) — stage 2 is what decides.
fn literal_recall(text: &str) -> Box<dyn Query> {
    let grams = cut_fuzzy(text);
    if grams.is_empty() {
        return Box::new(EmptyQuery);
    }
    let clauses: Vec<(Occur, Box<dyn Query>)> = grams
        .iter()
        .map(|g| {
            let either = BooleanQuery::new(vec![
                (
                    Occur::Should,
                    Box::new(term_q(fields().content_fuzzy, g)) as Box<dyn Query>,
                ),
                (
                    Occur::Should,
                    Box::new(term_q(fields().name_fuzzy, g)) as Box<dyn Query>,
                ),
            ]);
            (Occur::Must, Box::new(either) as Box<dyn Query>)
        })
        .collect();
    Box::new(BooleanQuery::new(clauses))
}

/// Stage-1 query for a whole tree. Always a **superset** of the true match set:
/// leaves are complete n-gram recallers and `Not` collapses to `AllQuery`, which
/// only ever widens (`Must`/`Should` against the universe return the other
/// side). A NOT-only tree therefore recalls everything, bounded by the
/// verification budget.
fn recall_query(node: &Node) -> Box<dyn Query> {
    match node {
        Node::Term(text) | Node::Phrase(text) => literal_recall(text),
        Node::And(children) => Box::new(BooleanQuery::new(
            children
                .iter()
                .map(|c| (Occur::Must, recall_query(c)))
                .collect(),
        )),
        Node::Or(children) => Box::new(BooleanQuery::new(
            children
                .iter()
                .map(|c| (Occur::Should, recall_query(c)))
                .collect(),
        )),
        Node::Not(_) => Box::new(AllQuery),
    }
}

/// Stage-2 verdict for one file: evaluate the tree over the literals this file
/// was proven to contain. `And` is per-file (each atom anywhere in the file),
/// `Or` and `Not` work on these verified facts.
fn node_satisfied(node: &Node, satisfied: &HashSet<String>) -> bool {
    match node {
        Node::Term(text) | Node::Phrase(text) => satisfied.contains(&text.to_lowercase()),
        Node::And(children) => children.iter().all(|c| node_satisfied(c, satisfied)),
        Node::Or(children) => children.iter().any(|c| node_satisfied(c, satisfied)),
        Node::Not(inner) => !node_satisfied(inner, satisfied),
    }
}

/// The precise-mode engine: recall, verify within `budget`, evaluate the tree
/// per file. `budget` is the number of candidate *shards* whose stored body may
/// be read back; running past it yields a lower-bound total rather than a
/// silent cut (ADR-0003).
///
/// Verification is parallel (#95): candidates are verified on the rayon pool
/// and the ordered collect keeps hits in rank order, so the output is
/// byte-for-byte identical to the serial loop (`hits` order = rank order,
/// same `total` / `total_is_lower_bound` semantics, same first-error
/// precedence). The pool is the caller's rayon context — a 1-thread pool
/// reproduces the pre-#95 serial behaviour exactly, which is what the
/// consistency test rides on.
fn literal_search(
    searcher: &tantivy::Searcher,
    node: &Node,
    opts: &SearchOptions,
    budget: usize,
) -> Result<LiteralSearch, SearchError> {
    literal_search_timed(searcher, node, opts, budget, None)
}

/// #290: same as literal_search with optional per-phase timing.
fn literal_search_timed(
    searcher: &tantivy::Searcher,
    node: &Node,
    opts: &SearchOptions,
    budget: usize,
    mut timing: Option<&mut PhaseTimings>,
) -> Result<LiteralSearch, SearchError> {
    let t = Instant::now();
    let recall = recall_query(node);
    // Over-fetch by exactly one: that is what makes 「预算耗尽」 decidable rather
    // than a guess at the boundary.
    let mut ranked = rank(searcher, recall.as_ref(), budget.saturating_add(1))?;
    let total_is_lower_bound = ranked.len() > budget;
    ranked.truncate(budget);
    if let Some(tm) = timing.as_mut() {
        tm.recall_rank += t.elapsed();
    }

    let t = Instant::now();
    let atoms = {
        let mut v = Vec::new();
        collect_literals(node, &mut v);
        v
    };
    let groups = aggregate_groups(searcher, &ranked)?;
    // #95: verify candidates in parallel. `par_iter().map().collect()` over an
    // indexed iterator reassembles in input order, so `verified` lines up with
    // `groups` — the serial loop below it is a pure ordered filter, identical
    // to the pre-#95 code by construction (including which error surfaces
    // first: collection finishes, then the `?` walks in rank order).
    let verified: Vec<Result<Option<Hit>, SearchError>> = groups
        .par_iter()
        .map(|g| {
            let doc: TantivyDocument = searcher.doc(g.best_addr)?;
            let satisfied = verify_file(searcher, g, &doc, &atoms)?;
            if !node_satisfied(node, &satisfied) {
                return Ok(None);
            }
            Ok(Some(Hit {
                path: g.path.clone(),
                name: doc_str(&doc, fields().name),
                ext: doc_str(&doc, fields().ext),
                category: doc_str(&doc, fields().category),
                mtime_i64: doc_i64(&doc, fields().mtime),
                size: doc_i64(&doc, fields().size),
                score: g.best_score.unwrap_or(0.0),
                matched_shards: g.matched_shards,
                verified: true,
            }))
        })
        .collect();
    let mut hits = Vec::new();
    let mut total = 0usize;
    for item in verified {
        if let Some(hit) = item? {
            total += 1;
            hits.push(hit);
        }
    }
    let window = hits
        .into_iter()
        .skip(opts.offset)
        .take(opts.limit.max(1))
        .collect();
    if let Some(tm) = timing.as_mut() {
        tm.collect += t.elapsed();
    }
    Ok(LiteralSearch {
        hits: window,
        total,
        total_is_lower_bound,
    })
}

/// Which of `atoms` this file provably contains, reading back the stored body of
/// its candidate shards. The file **name** is checked once against every atom
/// (it lives on every shard of the file); shard bodies are read until every
/// atom is accounted for — that early stop is what keeps multi-shard files off
/// the full-read path.
fn verify_file(
    searcher: &tantivy::Searcher,
    g: &FileGroup,
    best_doc: &TantivyDocument,
    atoms: &[String],
) -> Result<HashSet<String>, SearchError> {
    let mut satisfied: HashSet<String> = HashSet::new();
    if atoms.is_empty() {
        return Ok(satisfied);
    }
    let folded_name = doc_str(best_doc, fields().name).to_lowercase();
    for atom in atoms {
        if folded_name.contains(atom.as_str()) {
            satisfied.insert(atom.clone());
        }
    }
    for &addr in &g.addrs {
        if satisfied.len() == atoms.len() {
            break;
        }
        if addr == g.best_addr {
            verify_shard(best_doc, atoms, &mut satisfied);
            continue;
        }
        let doc: TantivyDocument = searcher.doc(addr)?;
        verify_shard(&doc, atoms, &mut satisfied);
    }
    Ok(satisfied)
}

/// Fold one shard body once and credit every atom it contains.
fn verify_shard(doc: &TantivyDocument, atoms: &[String], satisfied: &mut HashSet<String>) {
    let folded = doc_str(doc, fields().content).to_lowercase();
    for atom in atoms {
        if !satisfied.contains(atom) && folded.contains(atom.as_str()) {
            satisfied.insert(atom.clone());
        }
    }
}

/// Precise-mode entry point shared by `search` / `count` / `search_with_total`.
fn literal_path(
    reader: &IndexReader,
    query_str: &str,
    opts: &SearchOptions,
    budget: usize,
) -> Result<LiteralSearch, SearchError> {
    let trimmed = query_str.trim();
    if trimmed.is_empty() {
        return Err(SearchError::EmptyQuery);
    }
    let node = query::parse(trimmed)?;
    let searcher = reader.searcher();
    literal_search(&searcher, &node, opts, budget)
}

/// Build a tantivy query from a parsed node.
pub fn build_query(node: &Node, mode: Mode) -> Box<dyn Query> {
    build_top(Some(node), mode)
}

/// Parse `query_str` under `opts` and assemble the top-level tantivy query.
/// Shared by `search`, `count` and `search_with_total`.
///
/// An empty query is always an error (票 #73 retired the structured filters):
/// field conditions are client-side result predicates (#68 §5), so there is no
/// "filter-only" request shape left that could legitimately carry no text.
/// This is what keeps the UI's "no browse mode" contract (#59) enforced in the
/// backend too — see GLOSSARY.md「过滤（Filter）」.
fn compose_query(query_str: &str, opts: &SearchOptions) -> Result<Box<dyn Query>, SearchError> {
    let trimmed = query_str.trim();
    if trimmed.is_empty() {
        return Err(SearchError::EmptyQuery);
    }
    let node = query::parse(trimmed)?;
    Ok(build_top(Some(&node), opts.mode))
}

/// Export the semantic highlight terms of `query_str` for `mode`.
///
/// Shares the parse with the search path so the preview highlight tracks search
/// semantics exactly. One entry per highlightable unit, in query order:
///
/// - precise → the **literal atom text, verbatim** (#92 item 7): matching is a
///   case-folded `contains`, so the preview's substring scanner and the search
///   agree by construction; a quoted phrase is the same thing with the quotes
///   peeled off, because it *is* one continuous literal now;
/// - fuzzy → the n-grams of the atom (unchanged since #30);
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
        Node::Term(text) | Node::Phrase(text) => match mode {
            // #92: the atom is matched as one literal substring, so it is
            // exported as one literal substring — no jieba split, no grams.
            Mode::Precise => push_term(out, text.clone()),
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

/// Total matching **files** (ignores `limit`). Drives the UI hit counter.
///
/// Precise mode (#92) has no cheap counting path any more — a hit is a proven
/// literal `contains`, so the count *is* the verification run. It is the same
/// run `search_with_total` performs, which is what keeps the two from drifting.
///
/// Fuzzy mode counts matching documents directly. When the `path` fast column
/// is available (fresh indexes, #42) that is exact: it walks every matching
/// shard's fast-path value and counts distinct paths. Legacy indexes have no
/// such column, and every doc in them is a single-shard file, so the raw match
/// count equals the file count there too.
pub fn count(
    reader: &IndexReader,
    query_str: &str,
    opts: &SearchOptions,
) -> Result<usize, SearchError> {
    if opts.mode == Mode::Precise {
        return Ok(literal_path(reader, query_str, opts, VERIFY_BUDGET)?.total);
    }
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
// ---- ranking / grouping helpers ----

/// The rank budget shared by [`search`] and [`search_with_total`] (#69): how
/// many shards the collector may rank before grouping into files.
fn rank_limit(searcher: &tantivy::Searcher, opts: &SearchOptions) -> usize {
    let needed = opts.offset.saturating_add(opts.limit.max(1));
    // Pre-#42 indexes have no `path` fast column, so aggregating every match
    // would mean a stored fetch per doc; they cap the candidate set instead.
    let legacy_cap = if path_fast_available(searcher) {
        usize::MAX
    } else {
        512usize
    };
    legacy_cap.min(searcher.num_docs() as usize).max(needed)
}

/// Run a search: parse `query_str`, execute against `reader`, return ranked hits
/// with one row per file (#42); snippets are fetched on demand (#74).
/// Aggregates matching shards back to one row per source file (#42): the window
/// (`offset`/`limit`) is applied **after** grouping, not before, so paging sees
/// one entry per file regardless of how many shards it owns.
///
/// Precise mode (#92) is not a tantivy query at all — it is literal recall plus
/// per-candidate verification, bounded by [`VERIFY_BUDGET`]. Fuzzy mode is the
/// plain n-gram query path, unchanged since #30.
pub fn search(
    reader: &IndexReader,
    query_str: &str,
    opts: &SearchOptions,
) -> Result<Vec<Hit>, SearchError> {
    if opts.mode == Mode::Precise {
        return Ok(literal_path(reader, query_str, opts, VERIFY_BUDGET)?.hits);
    }
    let query = compose_query(query_str, opts)?;
    let searcher = reader.searcher();
    let ranked = rank(&searcher, query.as_ref(), rank_limit(&searcher, opts))?;
    hits_from_ranked(&searcher, opts, ranked)
}

/// Run a search and count its distinct files (#69). `hits` are exactly what
/// [`search`] returns and `total` is exactly what [`count`] returns (same
/// path-dedup rule, #42/#46 `FileGroup` semantics), so the UI counter and the
/// result table can never disagree.
///
/// The third element is the **下界口径 flag** (#92 item 6): `true` means the
/// precise verification budget ran out and `total` is a lower bound (「≥ N」),
/// `false` means it is exact. Fuzzy mode always reports `false`.
pub fn search_with_total(
    reader: &IndexReader,
    query_str: &str,
    opts: &SearchOptions,
) -> Result<(Vec<Hit>, usize, bool), SearchError> {
    search_with_total_timed(reader, query_str, opts, None)
}

/// #290: same as search_with_total with optional per-library timing.
fn search_with_total_timed(
    reader: &IndexReader,
    query_str: &str,
    opts: &SearchOptions,
    mut timing: Option<&mut LibraryTiming>,
) -> Result<(Vec<Hit>, usize, bool), SearchError> {
    let started = Instant::now();
    let trimmed = query_str.trim();
    if trimmed.is_empty() {
        return Err(SearchError::EmptyQuery);
    }

    if opts.mode == Mode::Precise {
        let t = Instant::now();
        let node = query::parse(trimmed)?;
        if let Some(lib) = timing.as_mut() {
            lib.phases.parse += t.elapsed();
        }
        let searcher = reader.searcher();
        let out = literal_search_timed(
            &searcher,
            &node,
            opts,
            VERIFY_BUDGET,
            timing.as_mut().map(|lib| &mut lib.phases),
        )?;
        if let Some(lib) = timing {
            lib.total = started.elapsed();
        }
        return Ok((out.hits, out.total, out.total_is_lower_bound));
    }

    let t = Instant::now();
    let node = query::parse(trimmed)?;
    let query = build_top(Some(&node), opts.mode);
    if let Some(lib) = timing.as_mut() {
        lib.phases.parse += t.elapsed();
    }
    let searcher = reader.searcher();
    let t = Instant::now();
    let (ranked, total) =
        rank_pass(&searcher, query.as_ref(), rank_limit(&searcher, opts), true)?;
    if let Some(lib) = timing.as_mut() {
        lib.phases.recall_rank += t.elapsed();
    }
    let total = total.expect("rank_pass(with_total=true) always yields a total");
    let t = Instant::now();
    let hits = hits_from_ranked(&searcher, opts, ranked)?;
    if let Some(lib) = timing.as_mut() {
        lib.phases.collect += t.elapsed();
    }
    if let Some(lib) = timing {
        lib.total = started.elapsed();
    }
    Ok((hits, total, false))
}

/// Search across several libraries (the main library + N in-place libraries,
/// #201 stage 2) and merge their results with the exact same semantics
/// [`search_with_total`] uses inside one library. Each library runs the
/// unchanged `search_with_total` — scoring, verification budget and the
/// within-library shard grouping are untouched — so this is a fan-out, not a
/// re-implementation of the aggregation rule.
///
/// Global order is `(score, mtime)` descending — the same tuple
/// `TopDocs::tweak_score` ranks by inside a single library (#69) — so a
/// one-reader call is byte-for-byte identical to [`search_with_total`].
/// `total` is the saturating sum of the per-library distinct file counts and
/// `total_is_lower_bound` is the bitwise OR of the per-library flags (#92 item
/// 6). The window (`opts.offset`/`opts.limit`) is applied *after* the merge.
///
/// #222 fast path: with exactly one reader there is nothing to merge, so the
/// call delegates straight to [`search_with_total`] with the caller's own
/// `opts`. The default setup (no in-place library configured) therefore costs
/// exactly the same as a single-library query.
///
/// #223 fast path: for multiple readers, every library is read with a bounded
/// `limit = SEARCH_GUARD`, `offset = 0` window. Because the libraries are
/// pairwise disjoint (see precondition below), a path can never appear in two
/// libraries, so there is no cross-library `per_path` count, no dedup
/// `HashSet`, and no overlap subtraction: `total` is the direct sum. Each
/// library contributes at most `SEARCH_GUARD` rows to the global top
/// `SEARCH_GUARD`, and its own top-`SEARCH_GUARD` already contains them, so the
/// merged-and-windowed result is byte-for-byte identical to reading every
/// match and merging in full — while the fan-out stays bounded at
/// `(N + 1) * SEARCH_GUARD` rows regardless of library size. This is why the
/// `docs = 25000 > SEARCH_GUARD` guard-pressure case improves. Never use
/// `usize::MAX` as the per-library limit: on the fuzzy path it overflows
/// Tantivy `TopNComputer`'s `vec_cap = top_n * 2` (#211).
///
/// # Precondition / caller contract (spec #219, enforced by #221)
///
/// Every reader must describe a library whose index root is pairwise
/// disjoint from all the others (no root is a strict ancestor of another).
/// The app enforces this at config time on both `save` and `start_in`; the
/// read-only agent reuses the same validated config. A debug-only assertion
/// catches a violated invariant in test/debug builds. There is **no runtime
/// fallback / slow path for illegal (intersecting) configurations** — callers
/// must reject such configurations before reaching this function.
pub fn search_with_total_multi(
    readers: &[&IndexReader],
    query_str: &str,
    opts: &SearchOptions,
) -> Result<(Vec<Hit>, usize, bool), SearchError> {
    search_multi_impl(readers, query_str, opts, None)
}

/// #290: fan-out query with per-library / per-stage timings.
pub fn search_with_total_multi_profiled(
    readers: &[&IndexReader],
    query_str: &str,
    opts: &SearchOptions,
) -> Result<(Vec<Hit>, usize, bool, SearchTimings), SearchError> {
    let mut timings = SearchTimings::default();
    let (hits, total, lower_bound) = search_multi_impl(readers, query_str, opts, Some(&mut timings))?;
    Ok((hits, total, lower_bound, timings))
}

fn search_multi_impl(
    readers: &[&IndexReader],
    query_str: &str,
    opts: &SearchOptions,
    mut timing: Option<&mut SearchTimings>,
) -> Result<(Vec<Hit>, usize, bool), SearchError> {
    if readers.is_empty() {
        return Ok((Vec::new(), 0, false));
    }
    if readers.len() == 1 {
        return match timing {
            Some(tm) => {
                let mut lib = LibraryTiming::default();
                let out = search_with_total_timed(readers[0], query_str, opts, Some(&mut lib))?;
                tm.libraries.push(lib);
                Ok(out)
            }
            None => search_with_total_timed(readers[0], query_str, opts, None),
        };
    }
    // Each library only needs its own guarded top-SEARCH_GUARD: any library's
    // contribution to the global top-SEARCH_GUARD is at most SEARCH_GUARD rows,
    // all already present in that top-SEARCH_GUARD. The caller's (small) window
    // is applied after the global sort, so forwarding `opts.limit` here would
    // be wrong; the per-library read deliberately uses SEARCH_GUARD/offset=0.
    let per_opts = SearchOptions {
        mode: opts.mode,
        offset: 0,
        limit: SEARCH_GUARD,
    };
    let mut merged: Vec<Hit> = Vec::new();
    let mut total = 0usize;
    let mut total_is_lower_bound = false;
    for reader in readers {
        let (hits, lib_total, lower_bound) = match timing.as_mut() {
            Some(tm) => {
                let mut lib = LibraryTiming::default();
                let out = search_with_total_timed(reader, query_str, &per_opts, Some(&mut lib))?;
                tm.libraries.push(lib);
                out
            }
            None => search_with_total_timed(reader, query_str, &per_opts, None)?,
        };
        total = total.saturating_add(lib_total);
        total_is_lower_bound |= lower_bound;
        merged.extend(hits);
    }
    let merge_started = Instant::now();
    // Debug-only guard for the disjointness precondition: in debug builds a
    // caller that violates the invariant fails loudly instead of silently
    // returning a double-counted `total`. Release builds skip the check, so
    // the hot path stays free of per-path bookkeeping.
    #[cfg(debug_assertions)]
    {
        let mut seen: HashSet<&str> = HashSet::new();
        for hit in &merged {
            debug_assert!(
                seen.insert(hit.path.as_str()),
                "search_with_total_multi requires pairwise-disjoint libraries \
                 (#219/#221); duplicate path: {}",
                hit.path
            );
        }
    }
    // Same rank tuple as the single-library TopDocs collector (#69): relevance
    // first, mtime as tie-break. `sort_by` is stable, so equal tuples keep the
    // library/row order they arrived in.
    merged.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.mtime_i64.cmp(&a.mtime_i64))
    });
    let hits = merged
        .into_iter()
        .skip(opts.offset)
        .take(opts.limit.max(1))
        .collect();
    if let Some(tm) = timing {
        tm.merge = merge_started.elapsed();
    }
    Ok((hits, total, total_is_lower_bound))
}

/// Turn a ranked shard list into windowed [`Hit`] rows, one per source file.
/// Shared by [`search`] and [`search_with_total`] so both emit identical hits.
fn hits_from_ranked(
    searcher: &tantivy::Searcher,
    opts: &SearchOptions,
    ranked: Vec<(Option<Score>, DocAddress)>,
) -> Result<Vec<Hit>, SearchError> {
    let all_groups = aggregate_groups(searcher, &ranked)?;
    let mut hits = Vec::new();
    for g in all_groups
        .into_iter()
        .skip(opts.offset)
        .take(opts.limit.max(1))
    {
        let doc: TantivyDocument = searcher.doc(g.best_addr)?;
        hits.push(Hit {
            path: g.path,
            name: doc_str(&doc, fields().name),
            ext: doc_str(&doc, fields().ext),
            category: doc_str(&doc, fields().category),
            mtime_i64: doc_i64(&doc, fields().mtime),
            size: doc_i64(&doc, fields().size),
            score: g.best_score.unwrap_or(0.0),
            matched_shards: g.matched_shards,
            verified: false,
        });
    }
    Ok(hits)
}

/// A file's snippet, cut on demand for the hover popup (#74): `text` is a
/// `SnippetGenerator` fragment of the stored content; `highlights` are UTF-8
/// byte ranges inside it marked with the query's [`export_terms`] vocabulary —
/// the same terms the preview highlight uses (GLOSSARY.md「高亮与预览」).
pub struct PathSnippet {
    pub text: String,
    pub highlights: Vec<std::ops::Range<usize>>,
}

/// Compute the snippet of exactly one file (#74): rank only this path's
/// matching shards (exact `path` term filter), take the highest-ranked one —
/// the same representative [`FileGroup::best_addr`] picks after aggregation —
/// and cut it. Precise mode prefers the line carrying a literal atom (#92);
/// fuzzy mode keeps the `SnippetGenerator` window, whose empty-fragment
/// limitation is the documented #29 behaviour. `Ok(None)` when the path is not
/// in the index or no shard matches `query_str` — the popup then stays closed.
pub fn snippet_for_path(
    reader: &IndexReader,
    path: &str,
    query_str: &str,
    opts: &SearchOptions,
) -> Result<Option<PathSnippet>, SearchError> {
    let searcher = reader.searcher();
    let trimmed = query_str.trim();
    if trimmed.is_empty() {
        return Err(SearchError::EmptyQuery);
    }
    let node = query::parse(trimmed)?;
    if opts.mode == Mode::Precise {
        return snippet_precise(&searcher, &node, path, trimmed, opts);
    }
    let query = compose_query(query_str, opts)?;
    // Candidates = this file's matching shards only. Every candidate carries
    // the same path term, so the filter cannot reorder them: ranked[0] is
    // exactly the shard `search` would have picked as `best_addr`.
    let path_term: Box<dyn Query> = Box::new(TermQuery::new(
        crate::indexer::path_term(path),
        IndexRecordOption::Basic,
    ));
    let scoped = BooleanQuery::new(vec![
        (Occur::Must, query.box_clone()),
        (Occur::Must, path_term),
    ]);
    let ranked = rank(&searcher, &scoped, searcher.num_docs() as usize)?;
    let Some((_, best_addr)) = ranked.into_iter().next() else {
        return Ok(None);
    };

    let snippet_gen = SnippetGenerator::create(&searcher, query.as_ref(), fields().content)?;
    let doc: TantivyDocument = searcher.doc(best_addr)?;
    let text = snippet_gen.snippet_from_doc(&doc).fragment().to_string();
    let highlights = highlight_ranges(&text, &export_terms(query_str, opts.mode));
    Ok(Some(PathSnippet { text, highlights }))
}

/// Precise-mode snippet (#92 item 7): the **first line that contains one of the
/// query's literal atoms**, capped to a readable window; when no line carries a
/// literal (the file matched on its *name*, or every atom sits across a line
/// break the cap cut away) it degrades to the best whole-shard window ranked by
/// [`snippet_scoring_query`].
///
/// The line is returned verbatim rather than through `SnippetGenerator`: a
/// literal that no jieba word covers (`aaa` inside `bbbaaaccc`) has no jieba
/// term to highlight with, and the generator would hand back an empty fragment.
fn snippet_precise(
    searcher: &tantivy::Searcher,
    node: &Node,
    path: &str,
    query_str: &str,
    _opts: &SearchOptions,
) -> Result<Option<PathSnippet>, SearchError> {
    let scoped = BooleanQuery::new(vec![
        (Occur::Must, recall_query(node)),
        (
            Occur::Must,
            Box::new(TermQuery::new(
                crate::indexer::path_term(path),
                IndexRecordOption::Basic,
            )) as Box<dyn Query>,
        ),
    ]);
    let ranked = rank(searcher, &scoped, searcher.num_docs() as usize)?;
    let Some((_, best_addr)) = ranked.into_iter().next() else {
        return Ok(None);
    };
    let doc: TantivyDocument = searcher.doc(best_addr)?;
    let atoms: Vec<String> = {
        let mut v = Vec::new();
        collect_literals(node, &mut v);
        v
    };
    let body = doc_str(&doc, fields().content);
    let text = match line_with_literal(&body, &atoms) {
        Some(line) => window_around(line, &atoms),
        None => best_window(searcher, &doc, node)?,
    };
    let highlights = highlight_ranges(&text, &export_terms(query_str, Mode::Precise));
    Ok(Some(PathSnippet { text, highlights }))
}

/// The first line of `body` holding at least one literal atom (case-folded).
fn line_with_literal<'a>(body: &'a str, atoms: &[String]) -> Option<&'a str> {
    body.lines()
        .find(|line| {
            let folded = line.to_lowercase();
            atoms.iter().any(|a| folded.contains(a.as_str()))
        })
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

/// Cap `line` to [`SNIPPET_LINE_CHARS`] around its first literal hit, so a
/// minified 40k-char line cannot become the popup's body. Character-bounded and
/// char-aligned: byte slicing could otherwise split a CJK character in half.
fn window_around(line: &str, atoms: &[String]) -> String {
    if line.chars().count() <= SNIPPET_LINE_CHARS {
        return line.to_string();
    }
    let folded = line.to_lowercase();
    let hit = atoms
        .iter()
        .filter_map(|a| folded.find(a.as_str()))
        .min()
        .unwrap_or(0);
    let start = line
        .char_indices()
        .take_while(|(i, _)| *i < hit)
        .count()
        .saturating_sub(SNIPPET_LINE_CHARS / 2);
    let chars: Vec<char> = line.chars().collect();
    let end = (start + SNIPPET_LINE_CHARS).min(chars.len());
    chars[start.min(chars.len())..end].iter().collect()
}

/// Best whole-shard window, ranked by jieba terms (#92 item 8: the jieba fields
/// left the query path but stay the snippet scoring signal). Falls back to the
/// head of the body when the generator finds no candidate — an empty popup
/// would hide a file the user did match.
fn best_window(
    searcher: &tantivy::Searcher,
    doc: &TantivyDocument,
    node: &Node,
) -> Result<String, SearchError> {
    let gen = SnippetGenerator::create(searcher, &snippet_scoring_query(node), fields().content)?;
    let text = gen.snippet_from_doc(doc).fragment().to_string();
    if text.is_empty() {
        return Ok(doc_str(doc, fields().content).chars().take(SNIPPET_LINE_CHARS).collect());
    }
    Ok(text)
}

/// UTF-8 byte ranges of every `terms` occurrence in `text` (#74): the popup
/// highlight vocabulary, identical to the preview's (`export_terms` matched
/// case-insensitively, mirroring the frontend's `gi` regex). Ranges sort by
/// start and merge on overlap — ngram terms nest (京 ⊂ 北京) and callers hand
/// the result straight to `<mark>` rendering, which cannot nest.
pub fn highlight_ranges(text: &str, terms: &[String]) -> Vec<std::ops::Range<usize>> {
    if text.is_empty() || terms.is_empty() {
        return Vec::new();
    }
    // Lowercasing can change byte lengths ('İ' → "i̇"), so keep a byte map from
    // the folded text back to char starts in the original.
    let mut folded = String::with_capacity(text.len());
    let mut to_orig: Vec<usize> = Vec::with_capacity(text.len());
    for (i, ch) in text.char_indices() {
        for l in ch.to_lowercase() {
            let before = folded.len();
            folded.push(l);
            // One map entry per **byte** of the folded output — lookups below
            // index by byte offset, and a folded char may span several bytes
            // (CJK is 3) or expand ('İ' → "i̇").
            to_orig.extend(std::iter::repeat_n(i, folded.len() - before));
        }
    }
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for term in terms {
        let needle = term.to_lowercase();
        if needle.is_empty() {
            continue;
        }
        let mut from = 0;
        while let Some(pos) = folded[from..].find(&needle) {
            let s = from + pos;
            let e = s + needle.len();
            let start = to_orig[s];
            let last = to_orig[e - 1];
            let end = last
                + text[last..]
                    .chars()
                    .next()
                    .map(char::len_utf8)
                    .unwrap_or(0);
            ranges.push(start..end);
            from = e;
        }
    }
    ranges.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.start < last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}


fn doc_str(doc: &TantivyDocument, field: Field) -> String {
    doc.get_first(field)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_default()
}

fn doc_i64(doc: &TantivyDocument, field: Field) -> i64 {
    doc.get_first(field).and_then(|v| v.as_i64()).unwrap_or(0)
}

/// Rank matching shards for `query`, no offset (offset is applied after
/// aggregation). Returns at most `limit` `(score, address)` pairs.
fn rank(
    searcher: &tantivy::Searcher,
    query: &dyn Query,
    limit: usize,
) -> Result<Vec<(Option<Score>, DocAddress)>, SearchError> {
    Ok(rank_pass(searcher, query, limit, false)?.0)
}

/// Handle to the rank child of a [`rank_pass`] run: the relevance collector's
/// score-tuple fruit.
enum RankHandle {
    Score(FruitHandle<Vec<((Score, i64), DocAddress)>>),
}

impl RankHandle {
    fn extract(self, fruit: &mut MultiFruit) -> Vec<(Option<Score>, DocAddress)> {
        match self {
            RankHandle::Score(h) => h
                .extract(fruit)
                .into_iter()
                .map(|((score, _mtime), addr)| (Some(score), addr))
                .collect(),
        }
    }
}

/// Register the rank child — the same collector `rank` registered directly
/// before #69 (relevance = tweaked score with mtime tie-break), so ordering
/// semantics stay identical for both entry points.
fn add_rank_collector(multi: &mut MultiCollector<'_>, limit: usize) -> RankHandle {
    RankHandle::Score(multi.add_collector(
        TopDocs::with_limit(limit.max(1)).tweak_score(|segment_reader: &SegmentReader| {
            let mtime = segment_reader
                .fast_fields()
                .i64(FIELD_MTIME)
                .expect("mtime_i64 is FAST");
            let mtime = mtime.first_or_default_col(0);
            move |doc: DocId, score: Score| (score, mtime.get_val(doc))
        }),
    ))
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
    limit: usize,
    with_total: bool,
) -> Result<RankPassOut, SearchError> {
    let mut multi = MultiCollector::new();
    let rank_handle = add_rank_collector(&mut multi, limit);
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
    /// Every candidate shard address of this file, in rank order. Precise
    /// verification reads them back until each atom is accounted for, so an
    /// atom living only in shard 2 still counts.
    addrs: Vec<DocAddress>,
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
            Some(idx) => {
                groups[*idx].matched_shards += 1;
                groups[*idx].addrs.push(*addr);
            }
            None => {
                let idx = groups.len();
                seen.insert(path.clone(), idx);
                groups.push(FileGroup {
                    path,
                    best_addr: *addr,
                    best_score: *score,
                    matched_shards: 1,
                    addrs: vec![*addr],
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
    fn snippet_for_path_marks_the_match() {
        // #74: snippets moved off the search response onto the on-demand
        // snippet(path, query) chain — hit case.
        let (_index, reader) = fixtures();
        let snip = snippet_for_path(&reader, "/lib/a.md", "北京", &SearchOptions::default())
            .expect("reader is fine")
            .expect("/lib/a.md matches 北京");
        assert!(snip.text.contains("北京"), "snippet: {:?}", snip.text);
        assert!(!snip.highlights.is_empty(), "expected highlight ranges");
        let highlighted: Vec<&str> = snip
            .highlights
            .iter()
            .filter_map(|r| snip.text.get(r.clone()).map(|s| s as &str))
            .collect();
        assert!(
            highlighted.contains(&"北京"),
            "highlighted slices: {highlighted:?}"
        );
    }

    #[test]
    fn snippet_for_path_miss_returns_none() {
        // Two miss shapes: path unknown to the index, and a path whose
        // content doesn't match the query. Both degrade to "no popup" (#74).
        let (_index, reader) = fixtures();
        let opts = SearchOptions::default();
        assert!(
            snippet_for_path(&reader, "/nope/gone.md", "北京", &opts)
                .expect("reader is fine")
                .is_none(),
            "unknown path must return None"
        );
        assert!(
            snippet_for_path(&reader, "/lib/b.txt", "北京", &opts)
                .expect("reader is fine")
                .is_none(),
            "path exists but query misses it must return None"
        );
    }

    #[test]
    fn snippet_for_path_follows_mode() {
        // Same path + query under both modes: precise hits, fuzzy hits the
        // name/content through ngram tokens — and fuzzy keeps its known
        // empty-fragment limitation (#29 Q7), so the popup stays closed.
        let (_index, reader) = fixtures();
        let precise = snippet_for_path(
            &reader,
            "/lib/a.md",
            "北京",
            &SearchOptions {
                mode: Mode::Precise,
                ..Default::default()
            },
        )
        .expect("reader is fine")
        .expect("precise match");
        assert!(!precise.text.is_empty(), "precise fragment must be non-empty");
        assert!(!precise.highlights.is_empty(), "precise marks the term");

        let fuzzy = snippet_for_path(
            &reader,
            "/lib/a.md",
            "北京",
            &SearchOptions {
                mode: Mode::Fuzzy,
                ..Default::default()
            },
        )
        .expect("reader is fine")
        .expect("fuzzy match");
        // fuzzy: text/highlights are whatever SnippetGenerator produces for
        // ngram terms; the highlight vocabulary constraint still holds below.
        for snip in [&precise, &fuzzy] {
            let terms = export_terms("北京", SearchOptions::default().mode);
            for r in &snip.highlights {
                let slice = snip.text.get(r.clone()).expect("range inside text");
                assert!(
                    terms.iter().any(|t| slice.contains(t.as_str()) || t.contains(slice)),
                    "highlight {slice:?} not in export_terms {terms:?}"
                );
            }
        }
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

    #[test]
    fn precise_snippet_prefers_the_line_holding_a_literal() {
        // Item 7: the popup line is chosen by the literal atom, not by jieba
        // term scoring — the two lines below score differently, and only the
        // second one carries 「北京」.
        let (_index, reader) = fixture_docs(&[
            ("/d/s.md", 1_000, 10, "开头提到了天安门和长城的雪景\n正文里终于写到北京这座城市"),
        ]);
        let snip = snippet_for_path(&reader, "/d/s.md", "北京", &SearchOptions::default())
            .expect("reader is fine")
            .expect("matched");
        assert!(
            snip.text.contains("正文里终于写到北京"),
            "must show the line carrying the literal: {:?}",
            snip.text
        );
        assert_eq!(
            snip.text.lines().count(),
            1,
            "the fragment is one line, not the whole body"
        );
        let marked: Vec<&str> = snip
            .highlights
            .iter()
            .filter_map(|r| snip.text.get(r.clone()))
            .collect();
        assert_eq!(marked, vec!["北京"]);
    }

    #[test]
    fn precise_snippet_falls_back_to_a_window_when_no_line_holds_the_atom() {
        // Matched on the file *name* only: no body line carries the atom, so
        // the popup degrades to the best whole-shard window — never empty, or a
        // real hit would look like a miss.
        let (_index, reader) = fixture_docs(&[("/d/report-2024.md", 1_000, 40, "季度营收同比增长十二个百分点\n现金流保持稳健")]);
        let opts = SearchOptions::default();
        let hits = search(&reader, "report-2024", &opts).unwrap();
        assert_eq!(hits.len(), 1);
        let snip = snippet_for_path(&reader, "/d/report-2024.md", "report-2024", &opts)
            .expect("reader is fine")
            .expect("matched");
        assert!(
            !snip.text.is_empty(),
            "a name-only hit must still open a popup"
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
    fn snippet_comes_from_best_shard() {
        // #74: the on-demand snippet must pick the representative shard of the
        // file (FileGroup.best_addr semantics) — not an arbitrary shard.
        let (_index, reader) = shard_fixtures();
        let snip = snippet_for_path(&reader, "/data/a.xlsx", "关键词", &SearchOptions::default())
            .expect("reader is fine")
            .expect("/data/a.xlsx matches 关键词");
        assert!(
            snip.text.contains("关键词"),
            "snippet must come from the matching shard: {:?}",
            snip.text
        );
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
}
