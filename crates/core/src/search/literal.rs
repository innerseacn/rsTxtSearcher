//! Precise-mode literal search: n-gram recall + stored-body verification.
//!
//! Tantivy has no substring retrieval over a body field, so precise mode is two
//! stages (ADR-0003):
//!
//! 1. **recall** — n-gram terms on `content_fuzzy` / `name_fuzzy`. A literal
//!    that occurs implies all of its 1/2-grams occur, so a conjunction over
//!    the grams is a *complete* (over-broad) candidate filter.
//! 2. **verify** — read the stored `content` / `name` back and `contains` the
//!    literal, case-folded on both sides.
//!
//! The boolean structure survives stage 2: recall keeps the tree shape so an AND
//! narrows the candidates early, and the same tree is then evaluated over each
//! file's verified literals — which is what makes AND per-file (an atom may sit
//! on any line of the file) and NOT operate on verified facts rather than on
//! n-gram guesses.

use std::collections::HashSet;
use std::time::Instant;

use rayon::prelude::*;
use tantivy::query::{AllQuery, BooleanQuery, EmptyQuery, Occur, Query};
use tantivy::schema::TantivyDocument;
use tantivy::IndexReader;

use crate::indexer::fields;
use crate::query::{self, Node};

use super::query_build::*;
use super::ranking::{aggregate_groups, doc_i64, doc_str, rank, FileGroup};
use super::{Hit, LiteralSearch, PhaseTimings, SearchError, SearchOptions};

/// Every literal a precise query needs to verify, folded to lowercase and
/// deduplicated. Negated atoms are included: `!旧版` is only decidable if we
/// read the body back and look for 「旧版」 there.
pub(super) fn collect_literals(node: &Node, out: &mut Vec<String>) {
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
pub(super) fn literal_recall(text: &str) -> Box<dyn Query> {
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
pub(super) fn recall_query(node: &Node) -> Box<dyn Query> {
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
pub(super) fn node_satisfied(node: &Node, satisfied: &HashSet<String>) -> bool {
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
pub(super) fn literal_search(
    searcher: &tantivy::Searcher,
    node: &Node,
    opts: &SearchOptions,
    budget: usize,
) -> Result<LiteralSearch, SearchError> {
    literal_search_timed(searcher, node, opts, budget, None)
}

/// #290: same as literal_search with optional per-phase timing.
pub(super) fn literal_search_timed(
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
pub(super) fn verify_file(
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
pub(super) fn verify_shard(doc: &TantivyDocument, atoms: &[String], satisfied: &mut HashSet<String>) {
    let folded = doc_str(doc, fields().content).to_lowercase();
    for atom in atoms {
        if !satisfied.contains(atom) && folded.contains(atom.as_str()) {
            satisfied.insert(atom.clone());
        }
    }
}

/// Precise-mode entry point shared by `search` / `count` / `search_with_total`.
pub(super) fn literal_path(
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
