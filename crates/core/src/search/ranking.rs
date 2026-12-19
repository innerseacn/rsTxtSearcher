//! Ranked/fuzzy search, file grouping, multi-library fan-out and profiling.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use tantivy::collector::{
    Count, DocSetCollector, FruitHandle, MultiCollector, MultiFruit, TopDocs,
};
use tantivy::query::Query;
use tantivy::schema::{Field, TantivyDocument, Value};
use tantivy::{DocAddress, DocId, IndexReader, Score, SegmentReader};

use crate::indexer::fields;
use crate::preview::SEARCH_GUARD;
use crate::query;
use crate::schema::{FIELD_MTIME, FIELD_PATH};

use super::literal::*;
use super::query_build::*;
use super::{Hit, LibraryTiming, Mode, SearchError, SearchOptions, SearchTimings, VERIFY_BUDGET};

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
pub(super) fn distinct_files(searcher: &tantivy::Searcher, addrs: &HashSet<DocAddress>) -> usize {
    let mut files: HashSet<String> = HashSet::new();
    for addr in addrs {
        let path = fast_path_of(searcher, *addr)
            .or_else(|| stored_path_of(searcher, *addr))
            .unwrap_or_else(|| format!("\u{0}missing:{}:{}", addr.segment_ord, addr.doc_id));
        files.insert(path);
    }
    files.len()
}

/// The rank budget shared by [`search`] and [`search_with_total`] (#69): how
/// many shards the collector may rank before grouping into files.
pub(super) fn rank_limit(searcher: &tantivy::Searcher, opts: &SearchOptions) -> usize {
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
pub(super) fn search_with_total_timed(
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

pub(super) fn search_multi_impl(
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
pub(super) fn hits_from_ranked(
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

pub(super) fn doc_str(doc: &TantivyDocument, field: Field) -> String {
    doc.get_first(field)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_default()
}

pub(super) fn doc_i64(doc: &TantivyDocument, field: Field) -> i64 {
    doc.get_first(field).and_then(|v| v.as_i64()).unwrap_or(0)
}

/// Rank matching shards for `query`, no offset (offset is applied after
/// aggregation). Returns at most `limit` `(score, address)` pairs.
pub(super) fn rank(
    searcher: &tantivy::Searcher,
    query: &dyn Query,
    limit: usize,
) -> Result<Vec<(Option<Score>, DocAddress)>, SearchError> {
    Ok(rank_pass(searcher, query, limit, false)?.0)
}

/// Handle to the rank child of a [`rank_pass`] run: the relevance collector's
/// score-tuple fruit.
pub(super) enum RankHandle {
    Score(FruitHandle<Vec<((Score, i64), DocAddress)>>),
}

impl RankHandle {
    pub(super) fn extract(self, fruit: &mut MultiFruit) -> Vec<(Option<Score>, DocAddress)> {
        match self {
            RankHandle::Score(h) => h
                .extract(fruit)
                .into_iter()
                .map(|((score, _mtime), addr)| (Some(score), addr))
                .collect(),
        }
    }
}

/// Fruit of one `rank_pass` run: ranked `(score, address)` pairs plus the
/// optional distinct-file total (`None` when `with_total` is off).
type RankPassOut = (Vec<(Option<Score>, DocAddress)>, Option<usize>);

/// Register the rank child — the same collector `rank` registered directly
/// before #69 (relevance = tweaked score with mtime tie-break), so ordering
/// semantics stay identical for both entry points.
pub(super) fn add_rank_collector(multi: &mut MultiCollector<'_>, limit: usize) -> RankHandle {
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

/// One DocSet traversal that ranks matching shards and, when `with_total`,
/// counts the distinct files they belong to at the same time (#69). The count
/// child mirrors [`count`] exactly: path fast-column dedup for fresh indexes,
/// raw doc count for legacy ones — `total` therefore stays precise.
pub(super) fn rank_pass(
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
pub(super) struct FileGroup {
    pub(super) path: String,
    pub(super) best_addr: DocAddress,
    pub(super) best_score: Option<Score>,
    pub(super) matched_shards: usize,
    /// Every candidate shard address of this file, in rank order. Precise
    /// verification reads them back until each atom is accounted for, so an
    /// atom living only in shard 2 still counts.
    pub(super) addrs: Vec<DocAddress>,
}

/// Group ranked shards by path, preserving rank order (the first occurrence is
/// the highest-ranked shard and becomes the representative for snippet/score).
pub(super) fn aggregate_groups(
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
pub(super) fn fast_path_of(searcher: &tantivy::Searcher, addr: DocAddress) -> Option<String> {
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
pub(super) fn stored_path_of(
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
pub(super) fn path_fast_available(searcher: &tantivy::Searcher) -> bool {
    !searcher.segment_readers().is_empty()
        && searcher
            .segment_readers()
            .iter()
            .all(|sr| sr.fast_fields().str(FIELD_PATH).is_ok())
}
