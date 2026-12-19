//! Query construction and highlight-term export (no Tantivy I/O).

use tantivy::query::{AllQuery, BooleanQuery, EmptyQuery, Occur, Query, TermQuery};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::Term;

use crate::indexer::fields;
use crate::query::{self, Node};
use crate::tokenizer;

use super::{Mode, SearchError, SearchOptions};

pub(super) fn cut_precise(text: &str) -> Vec<String> {
    let mut analyzer = tokenizer::jieba_analyzer();
    let mut stream = analyzer.token_stream(text);
    let mut out = Vec::new();
    while stream.advance() {
        out.push(stream.token().text.clone());
    }
    out
}

pub(super) fn cut_fuzzy(text: &str) -> Vec<String> {
    let mut analyzer = tokenizer::fuzzy_analyzer();
    let mut stream = analyzer.token_stream(text);
    let mut out = Vec::new();
    while stream.advance() {
        out.push(stream.token().text.clone());
    }
    out
}

pub(super) fn term_q(field: Field, token: &str) -> TermQuery {
    TermQuery::new(
        Term::from_field_text(field, token),
        IndexRecordOption::Basic,
    )
}

/// All tokens must match on `field` (unordered conjunction).
pub(super) fn all_tokens(field: Field, tokens: Vec<String>) -> Box<dyn Query> {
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
pub(super) fn text_atom(text: &str, mode: Mode) -> Box<dyn Query> {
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

pub(super) fn build_top(node: Option<&Node>, mode: Mode) -> Box<dyn Query> {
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

pub(super) fn build_node(node: &Node, mode: Mode) -> Box<dyn Query> {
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
pub(super) fn compose_query(query_str: &str, opts: &SearchOptions) -> Result<Box<dyn Query>, SearchError> {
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

pub(super) fn push_term(out: &mut Vec<String>, term: String) {
    if !term.is_empty() && !out.contains(&term) {
        out.push(term);
    }
}

pub(super) fn collect_terms(node: &Node, mode: Mode, out: &mut Vec<String>) {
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
