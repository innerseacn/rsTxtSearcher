use std::time::Instant;

use rstxt_core::query::{explain as explain_query, Clause, ClauseKind};
use rstxt_core::search::{
    export_terms, search_with_total_multi as core_search_with_total_multi,
    search_with_total_multi_profiled as core_search_with_total_multi_profiled,
    Hit, Mode, SearchError, SearchOptions,
};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::search_profile;
use super::AppState;

/// Absolute row cap for one search response (#70): the server always fetches one
/// full window (no backend paging, no client `limit`), and this is the only
/// ceiling. Over the cap → exactly `SEARCH_GUARD` rows + `truncated: true` +
/// the honest `total`; never a silent cut. The value itself is shared with
/// the agent — single source in `rstxt_core::preview` (票 #151).
pub(crate) use rstxt_core::preview::SEARCH_GUARD;

#[derive(Debug, Deserialize)]
pub struct SearchReq {
    pub query: String,
    /// "fuzzy" | "precise" — the mode only picks the matching strategy; the
    /// boolean/phrase parser is always active (see GLOSSARY.md「查询语法」)
    pub mode: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HitOut {
    pub path: String,
    pub name: String,
    pub ext: String,
    pub category: String,
    pub mtime: i64,
    pub size: i64,
    /// Result-filter group key (`document`/`sheet`/`image`/`other`, #68 §6).
    /// NOT the index `category` field — the two vocabularies are independent
    /// and must not be mixed (see GLOSSARY.md「扩展名分组」).
    pub ext_group: String,
}

impl From<&Hit> for HitOut {
    fn from(h: &Hit) -> Self {
        HitOut {
            path: h.path.clone(),
            name: h.name.clone(),
            ext: h.ext.clone(),
            category: h.category.clone(),
            mtime: h.mtime_i64,
            size: h.size,
            ext_group: rstxt_core::ext_group_for_path(std::path::Path::new(&h.path))
                .as_str()
                .to_string(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SearchOut {
    pub hits: Vec<HitOut>,
    pub total: usize,
    /// True when the result set was cut at [`SEARCH_GUARD`] — `hits.len()` is
    /// then the cap, not the match count. Never silently truncated (#70).
    pub truncated: bool,
    /// True when `total` is a **lower bound** rather than an exact count: the
    /// precise-mode verification budget ran out before every candidate could be
    /// proven (#92, ADR-0003), so more matches may exist beyond `total`. The
    /// count row renders 「≥ N · 结果过多，请细化查询」 in this state; `false`
    /// everywhere else, so the UI can branch on one boolean.
    pub total_is_lower_bound: bool,
    pub elapsed_ms: u64,
    /// Semantic highlight terms of the query under the active mode (preview
    /// highlight tracks search semantics; operators/ext/NOT excluded).
    pub terms: Vec<String>,
}

fn map_mode(m: &str) -> Mode {
    match m {
        "fuzzy" => Mode::Fuzzy,
        // no third mode: 「正则」 is a reserved button until #33 lands, so unknown
        // strings fall back to precise
        _ => Mode::Precise,
    }
}

/// What the IPC layer sends for a failed search: the stable machine code when the
/// error has one (the UI maps it to zh/en), else the raw `Display` text.
fn err_payload(e: &SearchError) -> String {
    e.code().unwrap_or_else(|| e.to_string())
}

fn build_opts(req: &SearchReq) -> SearchOptions {
    SearchOptions {
        mode: map_mode(&req.mode),
        // #70: one full fetch — the client `limit` is ignored (deprecated on the
        // wire) and the guard is the only ceiling. No backend paging: offset 0.
        limit: SEARCH_GUARD,
        offset: 0,
    }
}

#[tauri::command]
pub fn search(state: State<'_, AppState>, req: SearchReq) -> Result<SearchOut, String> {
    let readers = state.readers.lock().map_err(|_| "reader lock poisoned")?;
    // #295: opt-in only — gate off runs no extra Instant::now().
    let reload_started = search_profile::enabled().then(Instant::now);
    readers.reload_all();
    let reload_us = reload_started
        .map(|s| s.elapsed().as_micros() as u64)
        .unwrap_or(0);
    search_payload_multi(&readers.all(), &req, reload_us)
}

/// Body of [`search`] split out so the guard/truncation contract is testable
/// without a Tauri `State` (#70). One DocSet pass produces hits + exact total
/// (#69); `truncated` is honest — `hits.len() < total` means the guard cut.
#[cfg(test)]
fn search_payload(reader: &tantivy::IndexReader, req: &SearchReq) -> Result<SearchOut, String> {
    search_payload_multi(&[reader], req, 0)
}

/// #201 stage 2: fan the query out to the main + N in-place readers, merge by
/// path with the exact `search.rs` semantics, and wrap in the same wire DTO.
/// With a single reader (`readers.len() == 1`) this is identical to
/// [`search_payload`] on that reader — the degenerate ReaderSet case.
fn search_payload_multi(
    readers: &[&tantivy::IndexReader],
    req: &SearchReq,
    reload_us: u64,
) -> Result<SearchOut, String> {
    let profiled = search_profile::enabled();
    let opts_started = profiled.then(Instant::now);
    let opts = build_opts(req);
    let terms = export_terms(&req.query, opts.mode);
    let opts_us = opts_started
        .map(|s| s.elapsed().as_micros() as u64)
        .unwrap_or(0);
    // started / elapsed_ms keep the #290 meaning: core query ONLY.
    let started = Instant::now();
    let (hits, total, total_is_lower_bound, timings) = if profiled {
        let (hits, total, lower_bound, timings) =
            core_search_with_total_multi_profiled(readers, &req.query, &opts)
                .map_err(|e| err_payload(&e))?;
        (hits, total, lower_bound, Some(timings))
    } else {
        let (hits, total, lower_bound) =
            core_search_with_total_multi(readers, &req.query, &opts)
                .map_err(|e| err_payload(&e))?;
        (hits, total, lower_bound, None)
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;

    // #295: these segments sit outside the #290 core-query window.
    let hits_started = profiled.then(Instant::now);
    let hit_rows: Vec<HitOut> = hits.iter().map(HitOut::from).collect();
    let hits_us = hits_started
        .map(|s| s.elapsed().as_micros() as u64)
        .unwrap_or(0);
    // Two independent ceilings, one honest flag each:
    // - `hits.len() < total` — the guard cut rows below the match count;
    // - at the cap with a lower-bound total — matches beyond the budget may
    //   still exist, so the cap may be hiding rows (never a silent cut).
    let truncated = hits.len() < total || (hits.len() >= SEARCH_GUARD && total_is_lower_bound);
    let out = SearchOut {
        hits: hit_rows,
        total,
        truncated,
        total_is_lower_bound,
        elapsed_ms,
        terms,
    };
    // Upper bound on wire cost of this exact response: serialize once and drop
    // the bytes. Gate off skips the branch entirely — no allocation.
    let serde_us = if profiled {
        let s = Instant::now();
        let _ = serde_json::to_vec(&out);
        s.elapsed().as_micros() as u64
    } else {
        0
    };
    if let Some(timings) = timings.as_ref() {
        search_profile::write(search_profile::ProfileRow {
            query_len: req.query.len(),
            mode: match opts.mode {
                Mode::Precise => "precise",
                Mode::Fuzzy => "fuzzy",
            },
            library_count: readers.len(),
            hits: hits.len(),
            total,
            wall_ms: elapsed_ms,
            timings,
            reload_us,
            opts_us,
            hits_us,
            serde_us,
        });
    }
    Ok(out)
}

/// One row of the flattened query explanation. `depth` is 0 at the root and
/// grows by one per group / negation step (pre-order: a group row comes before
/// its children).
#[derive(Debug, Clone, Serialize)]
pub struct ClauseOut {
    pub depth: u8,
    /// `term` | `phrase` | `and` | `or` | `not`
    pub kind: ClauseKindOut,
    /// Atom text for `term`/`phrase`; absent for operators.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClauseKindOut {
    Term,
    Phrase,
    And,
    Or,
    Not,
}

impl From<&Clause> for ClauseOut {
    fn from(c: &Clause) -> Self {
        ClauseOut {
            depth: c.depth,
            kind: match c.kind {
                ClauseKind::Term => ClauseKindOut::Term,
                ClauseKind::Phrase => ClauseKindOut::Phrase,
                ClauseKind::And => ClauseKindOut::And,
                ClauseKind::Or => ClauseKindOut::Or,
                ClauseKind::Not => ClauseKindOut::Not,
            },
            text: c.text.clone(),
        }
    }
}

/// Plain-language explanation of `query` (人话解释): pre-order clauses the UI
/// renders without parsing anything itself. A parse failure returns the same
/// `parse:*` code search does, so the UI keeps one error map (#30 / #146).
#[tauri::command]
pub fn explain(query: String) -> Result<Vec<ClauseOut>, String> {
    explain_query(&query)
        .map(|clauses| clauses.iter().map(ClauseOut::from).collect())
        .map_err(|e| e.code())
}

#[cfg(test)]
mod explain_tests {
    use super::*;

    /// The seam this ticket exists for: the frontend switches on these strings
    /// verbatim (frontend/src/explain.ts `ClauseKind`), and only terms carry
    /// text. Renaming a variant here without the TS side is a silent break.
    #[test]
    fn clause_rows_serialize_as_the_ui_expects() {
        let rows: Vec<serde_json::Value> = explain("a & !“b c”".to_string())
            .unwrap()
            .iter()
            .map(|c| serde_json::to_value(c).unwrap())
            .collect();
        assert_eq!(rows[0]["kind"], "and");
        assert_eq!(rows[0]["depth"], 0);
        assert!(rows[0].get("text").is_none());
        assert_eq!(rows[1]["kind"], "term");
        assert_eq!(rows[1]["text"], "a");
        assert_eq!(rows[2]["kind"], "not");
        assert_eq!(rows[3]["kind"], "phrase");
        assert_eq!(rows[3]["text"], "b c");
        assert_eq!(rows[3]["depth"], 2);
    }

    #[test]
    fn a_bad_query_returns_the_search_error_code() {
        assert_eq!(explain("a &".to_string()).unwrap_err(), "parse:unexpected_token:&");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
use crate::ipc::test_support::preview_reader;

    #[test]
    fn mode_mapping_and_the_retired_filter_wire_shape() {
        assert_eq!(map_mode("fuzzy"), Mode::Fuzzy);
        assert_eq!(map_mode("precise"), Mode::Precise);
        // no "syntax" mode any more (#48): unknown strings still land on precise
        assert_eq!(map_mode("anything-else"), Mode::Precise);

        let req = SearchReq {
            query: "x".into(),
            mode: "fuzzy".into(),
        };
        let opts = build_opts(&req);
        assert_eq!(opts.mode, Mode::Fuzzy);
        // #70: the client limit is ignored — the guard is the only ceiling, and
        // there is no backend paging (offset always 0).
        assert_eq!(opts.limit, SEARCH_GUARD, "guard is the only ceiling");
        assert_eq!(opts.offset, 0, "no backend paging");
    }

    /// #73: an empty query never reaches a result set. The field conditions the
    /// old `FiltersReq` carried are client-side predicates now (#68 §5), so the
    /// backend keeps exactly one reason to refuse a request: no search term.
    #[test]
    fn empty_query_is_refused_even_when_the_json_carries_stale_filter_fields() {
        let mut value = serde_json::json!({ "query": "  ", "mode": "precise" });
        value["filters"] = serde_json::json!({
            "categories": ["text"],
            "dir": "/Users",
            "time_from": 0,
            "time_to": null
        });
        let req: SearchReq = serde_json::from_value(value).expect("unknown fields are ignored");
        assert_eq!(req.query.trim(), "");
        let reader = guard_reader(1);
        let err = search_payload(&reader, &req).unwrap_err();
        assert_eq!(err, "empty_query", "the stable machine code still ships");
    }

    #[test]
    fn ext_group_is_attached_per_hit_and_is_not_the_category_field() {
        // `/guard/f*.txt` — category `text`, group `document`. The two keys come
        // from different tables on purpose; conflating them is what GLOSSARY.md
        // 「扩展名分组」 warns against.
        let reader = guard_reader(3);
        let out = search_payload(&reader, &guard_req()).unwrap();
        assert_eq!(out.hits.len(), 3);
        for h in &out.hits {
            assert_eq!(h.category, "text");
            assert_eq!(h.ext_group, "document");
        }
    }

    #[test]
    fn terms_export_covers_three_ui_modes() {
        // #92: precise exports the literal atom verbatim — the preview marks it
        // with a substring scan, which is exactly how matching decides.
        let precise = export_terms("北京天安门", map_mode("precise"));
        assert_eq!(precise, vec!["北京天安门".to_string()], "{precise:?}");

        let syntax = export_terms("ext:txt & 北京 | !上海", map_mode("syntax"));
        assert!(syntax.contains(&"北京".to_string()), "{syntax:?}");
        // #72: `ext:txt` is an ordinary word now; #92 makes it one literal atom
        // like any other. The NOT subtree still must not leak.
        assert!(
            syntax.iter().all(|t| t != "上海"),
            "NOT must not leak: {syntax:?}"
        );

        let fuzzy = export_terms("京天", map_mode("fuzzy"));
        assert!(fuzzy.contains(&"京天".to_string()), "{fuzzy:?}");
    }

    #[test]
    fn error_payload_sends_codes_and_raw_text() {
        use rstxt_core::query::ParseError;
        assert_eq!(
            err_payload(&SearchError::Parse(ParseError::UnterminatedQuote)),
            "parse:unterminated_quote"
        );
        assert_eq!(
            err_payload(&SearchError::Parse(ParseError::UnexpectedToken("&".into()))),
            "parse:unexpected_token:&"
        );
        assert_eq!(err_payload(&SearchError::EmptyQuery), "empty_query");
        // no code → the UI prints the Display text as-is
        assert_eq!(
            err_payload(&SearchError::Tantivy(
                tantivy::TantivyError::InvalidArgument("boom".into())
            )),
            "tantivy: An invalid argument was passed: 'boom'"
        );
    }

/// An in-ram index with `n` matching docs, so the tests run the same
/// `search_payload` chain the IPC command runs. Never touches the real
/// `~/.rstxt/`.
fn guard_reader(n: usize) -> tantivy::IndexReader {
    use rstxt_core::indexer::Indexer;
    use rstxt_core::registry::{FileRecord, FileStatus};
    use rstxt_core::schema::{build_schema, register_tokenizers};
    use tantivy::Index;

    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    for i in 0..n {
        indexer
            .upsert(
                &FileRecord {
                    path: format!("/guard/f{i:05}.txt"),
                    ext: "txt".into(),
                    category: "text".into(),
                    mtime_i64: 1_700_000_000 + i as i64,
                    size: 10,
                    indexed_at: Some(1_700_000_000),
                    status: FileStatus::Indexed,
                    fail_detail: None,
                    failed_at: None,
                    no_text_layer: false,
                },
                "护栏样本",
            )
            .unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();
    reader
}

/// A plain request — the guard is the only ceiling (#71 removed the client `limit`).
fn guard_req() -> SearchReq {
    SearchReq {
        query: "护栏样本".into(),
        mode: "precise".into(),
    }
}

#[test]
fn search_guard_returns_everything_at_the_cap() {
    let reader = guard_reader(SEARCH_GUARD);
    let out = search_payload(&reader, &guard_req()).unwrap();
    assert_eq!(out.total, SEARCH_GUARD);
    assert_eq!(out.hits.len(), SEARCH_GUARD, "exactly at the cap: no cut");
    assert!(!out.truncated, "at the cap is not truncated");
}

#[test]
fn search_guard_cuts_one_over_the_cap_and_flags_truncated() {
    // #92: precise verification has its own ceiling (VERIFY_BUDGET), and it is
    // the same magnitude as the result guard. With cap+1 candidates the budget
    // runs out before the last one is proven, so `total` degrades to a lower
    // bound and says so — the two flags are what keeps that honest instead of
    // a quiet off-by-one in the counter.
    let reader = guard_reader(SEARCH_GUARD + 1);
    let out = search_payload(&reader, &guard_req()).unwrap();
    assert_eq!(out.hits.len(), SEARCH_GUARD, "only the cap comes back");
    assert!(
        out.total_is_lower_bound,
        "the verification budget ran out: total is a lower bound"
    );
    assert_eq!(out.total, SEARCH_GUARD, "the bound is what was verified");
    assert!(out.truncated, "at the cap with a lower bound the guard may hide rows");
}

#[test]
fn search_reports_an_exact_total_when_the_budget_is_not_hit() {
    // The other half of the contract: under the ceiling the counter is exact and
    // the flag is `false`, so the count row can render a plain number.
    let reader = guard_reader(10);
    let out = search_payload(&reader, &guard_req()).unwrap();
    assert_eq!(out.total, 10);
    assert_eq!(out.hits.len(), 10);
    assert!(!out.total_is_lower_bound);
    assert!(!out.truncated);
}

    #[test]
    fn search_payload_multi_sums_totals_across_disjoint_libraries() {
        // #219/#221 disjoint roots are a config-time invariant: the merge no
        // longer de-duplicates a path mirrored across libraries. The old
        // "shared path" fixture modelled an illegal configuration; use
        // isolated paths and assert the direct sum instead.
        let main = preview_reader(
            "fan-main",
            &[("/public/a.txt", "跨库命中"), ("/public/c.txt", "跨库命中")],
        );
        let local = preview_reader(
            "fan-local",
            &[("/private/b.txt", "跨库命中"), ("/private/d.txt", "跨库命中")],
        );
        let req = SearchReq {
            query: "跨库命中".into(),
            mode: "precise".into(),
        };

        let single = search_payload(&main, &req).unwrap();
        assert_eq!(single.total, 2);

        let merged = search_payload_multi(&[&main, &local], &req, 0).unwrap();
        assert_eq!(merged.total, 4, "disjoint libraries: main(2) + local(2) = 4");
        assert_eq!(merged.hits.len(), 4);
        let mut paths: Vec<String> = merged.hits.iter().map(|h| h.path.clone()).collect();
        let before = paths.len();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), before, "the same path must not appear twice");

        // A single-reader ReaderSet is identical to the pre-fan-out payload.
        let degenerate = search_payload_multi(&[&main], &req, 0).unwrap();
        assert_eq!(degenerate.total, single.total);
        assert_eq!(degenerate.hits.len(), single.hits.len());
        assert!(!degenerate.truncated);
    }
}
