use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use rstxt_core::indexer::get_stored_content;
use rstxt_core::search::{
    export_terms, search_with_total as core_search_with_total, Hit, Mode, SearchError,
    SearchOptions,
};
use rstxt_service::config::{self, Config};
use rstxt_service::scanner::ScanProgress;
use rstxt_service::service::{Service, ServiceStatus};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

pub struct AppState {
    pub service: Mutex<Option<Service>>,
    /// Serializes service restarts (票 #55): two saves in flight must not both
    /// build a replacement service — the loser would leak a live watcher and
    /// scheduler. `service_status` never touches this lock, so a restart in
    /// progress cannot stall the status poll on the UI thread.
    pub restart: Mutex<()>,
    pub reader: Mutex<tantivy::IndexReader>,
    pub config_path: PathBuf,
}

const PREVIEW_CAP: usize = 50 * 1024;
/// Absolute row cap for one search response (#70): the server always fetches one
/// full window (no backend paging, no client `limit`), and this is the only
/// ceiling. Over the cap → exactly `SEARCH_GUARD` rows + `truncated: true` +
/// the honest `total`; never a silent cut.
pub(crate) const SEARCH_GUARD: usize = 20_000;
/// Failure rows shipped to the UI per request (the count is exact regardless).
const FAILED_FILES_LIMIT: usize = 500;

// ---- IPC DTOs (service/core types stay serde-free) ----

#[derive(Debug, Clone, Serialize)]
pub struct ProgressOut {
    pub files_seen: u64,
    pub files_indexed: u64,
    pub files_skipped: u64,
    pub files_removed: u64,
    pub files_failed: u64,
    pub elapsed_secs: f64,
    pub eta_secs: Option<f64>,
    pub done: bool,
}

impl From<&ScanProgress> for ProgressOut {
    fn from(p: &ScanProgress) -> Self {
        ProgressOut {
            files_seen: p.files_seen,
            files_indexed: p.files_indexed,
            files_skipped: p.files_skipped,
            files_removed: p.files_removed,
            files_failed: p.files_failed,
            elapsed_secs: p.elapsed.as_secs_f64(),
            eta_secs: p.eta.map(|d| d.as_secs_f64()),
            done: p.done,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusOut {
    pub state: String,
    pub progress: Option<ProgressOut>,
    /// Rows in meta.db with `status = failed` — the failure pipeline's
    /// headline number (票 #41); the detail list comes from `failed_files`.
    pub failed_total: usize,
}

/// One recorded extraction failure (meta.db `status = failed`). `reason` is a
/// stable machine token (`too_large` / `timeout` / `parse`) so the UI can map it
/// to a localized label; `detail` is the human-readable excerpt.
#[derive(Debug, Clone, Serialize)]
pub struct FailedFileOut {
    pub name: String,
    pub path: String,
    pub ext: String,
    pub category: String,
    pub reason: String,
    pub detail: Option<String>,
    pub mtime: i64,
    pub size: i64,
}
impl StatusOut {
    /// Snapshot needs the failure count, which lives in the registry, not in
    /// `ServiceStatus` — so the count is injected here instead of faked.
    pub fn new(status: &ServiceStatus, failed_total: usize) -> Self {
        match status {
            ServiceStatus::Idle => StatusOut {
                state: "idle".into(),
                progress: None,
                failed_total,
            },
            ServiceStatus::Watching => StatusOut {
                state: "watching".into(),
                progress: None,
                failed_total,
            },
            ServiceStatus::Scanning(p) => StatusOut {
                state: "scanning".into(),
                progress: Some(ProgressOut::from(p)),
                failed_total,
            },
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct SearchReq {
    pub query: String,
    /// "fuzzy" | "precise" — the mode only picks the matching strategy; the
    /// boolean/phrase parser is always active (see CONTEXT.md「查询语法」)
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
    /// and must not be mixed (see CONTEXT.md「扩展名分组」).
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

/// Fields whose change forces a service restart (everything except UI-only
/// theme/language/hotkey).
fn scan_relevant(c: &Config) -> impl PartialEq {
    (
        c.include_roots.clone(),
        c.exclude_dirs.clone(),
        c.exclude_patterns.clone(),
        c.skip_hidden,
        c.scan_interval,
    )
}

pub fn start_service(
    app: &AppHandle,
    cfg: &Config,
    data_dir: &std::path::Path,
) -> Result<Service, String> {
    let handle = app.clone();
    let cb = move |p: &ScanProgress| {
        let _ = handle.emit("scan_progress", ProgressOut::from(p));
    };
    Service::start_in(cfg.clone(), cfg.include_roots.clone(), data_dir, cb)
        .map_err(|e| e.to_string())
}

/// Build index reader + start the service + manage app state (setup path).
pub fn setup_state(app: &AppHandle) -> Result<(), String> {
    let data_dir = rstxt_core::paths::data_dir();
    let config_path = data_dir.join("config.toml");
    let cfg = config::load(&config_path).unwrap_or_default();
    // Schema pre-flight: an index written by an older build must be wiped
    // before anything opens it (see `schema::ensure_index_schema`).
    rstxt_core::schema::ensure_index_schema(&data_dir).map_err(|e| e.to_string())?;
    let index = rstxt_core::schema::open_index_or_create(&data_dir.join("index"))
        .map_err(|e| e.to_string())?;
    let reader = index.reader().map_err(|e| e.to_string())?;
    drop(index);
    let service = start_service(app, &cfg, &data_dir)?;
    app.manage(AppState {
        service: Mutex::new(Some(service)),
        restart: Mutex::new(()),
        reader: Mutex::new(reader),
        config_path,
    });
    Ok(())
}

// ---- commands ----

#[tauri::command]
pub fn ping() -> String {
    "pong".to_string()
}

#[tauri::command]
pub fn search(state: State<'_, AppState>, req: SearchReq) -> Result<SearchOut, String> {
    let reader = state.reader.lock().map_err(|_| "reader lock poisoned")?;
    let _ = reader.reload();
    search_payload(&reader, &req)
}

/// Body of [`search`] split out so the guard/truncation contract is testable
/// without a Tauri `State` (#70). One DocSet pass produces hits + exact total
/// (#69); `truncated` is honest — `hits.len() < total` means the guard cut.
fn search_payload(reader: &tantivy::IndexReader, req: &SearchReq) -> Result<SearchOut, String> {
    let opts = build_opts(req);
    let terms = export_terms(&req.query, opts.mode);
    let started = Instant::now();
    let (hits, total, total_is_lower_bound) =
        core_search_with_total(reader, &req.query, &opts).map_err(|e| err_payload(&e))?;
    // Two independent ceilings, one honest flag each:
    // - `hits.len() < total` — the guard cut rows below the match count;
    // - at the cap with a lower-bound total — matches beyond the budget may
    //   still exist, so the cap may be hiding rows (never a silent cut).
    let truncated = hits.len() < total || (hits.len() >= SEARCH_GUARD && total_is_lower_bound);
    Ok(SearchOut {
        hits: hits.iter().map(HitOut::from).collect(),
        total,
        truncated,
        total_is_lower_bound,
        elapsed_ms: started.elapsed().as_millis() as u64,
        terms,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewOut {
    pub text: Option<String>,
    pub truncated: bool,
}

#[tauri::command]
pub fn preview(state: State<'_, AppState>, path: String) -> Result<PreviewOut, String> {
    let reader = state.reader.lock().map_err(|_| "reader lock poisoned")?;
    let _ = reader.reload();
    Ok(preview_of(get_stored_content(&reader, &path)))
}

/// Body-only half of [`preview`], split out so the cap/truncation contract is
/// testable without a Tauri `State` (票 #65). Same rule as the command: no
/// stored content → `text: None` (the UI renders 「无法读取文件内容」, never
/// 「无结果」 — 票 #39); a body over [`PREVIEW_CAP`] bytes → the first cap
/// bytes cut on a char boundary, plus `truncated: true`.
fn preview_of(text: Option<String>) -> PreviewOut {
    let Some(text) = text else {
        return PreviewOut {
            text: None,
            truncated: false,
        };
    };
    if text.len() <= PREVIEW_CAP {
        return PreviewOut {
            text: Some(text),
            truncated: false,
        };
    }
    let mut end = PREVIEW_CAP;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    PreviewOut {
        text: Some(text[..end].to_string()),
        truncated: true,
    }
}


/// On-demand snippet for the hover popup (#74): `HitOut` no longer ships one
/// per row — the frontend asks for a single file's fragment after 2s of hover.
#[derive(Debug, Clone, Serialize)]
pub struct SnippetOut {
    /// UTF-8 fragment of the file's stored content. Empty when the path is
    /// gone from the index or no shard matches the query (and for fuzzy mode's
    /// empty fragment — the popup then stays closed, #29 Q7).
    pub text: String,
    /// UTF-8 byte ranges inside `text`, in the query's `export_terms`
    /// vocabulary — the same words the preview highlight uses (#74).
    pub highlights: Vec<[usize; 2]>,
}

#[tauri::command]
pub fn snippet(
    state: State<'_, AppState>,
    path: String,
    query: String,
    mode: String,
) -> Result<SnippetOut, String> {
    let reader = state.reader.lock().map_err(|_| "reader lock poisoned")?;
    let _ = reader.reload();
    snippet_payload(&reader, &path, &query, &mode)
}

/// Body of [`snippet`] split out so the hit/miss/mode contract is testable
/// without a Tauri `State` (#74). Miss = `Ok` with empty `text`, never an
/// error: a file deleted while the popup is open degrades to "popup stays
/// closed" exactly like an unreadable preview. Parse errors keep `search`'s
/// stable codes — the same query string must fail the same way everywhere.
fn snippet_payload(
    reader: &tantivy::IndexReader,
    path: &str,
    query: &str,
    mode: &str,
) -> Result<SnippetOut, String> {
    let opts = SearchOptions {
        mode: map_mode(mode),
        limit: 1,
        offset: 0,
    };
    let snip = rstxt_core::search::snippet_for_path(reader, path, query, &opts).map_err(|e| err_payload(&e))?;
    Ok(match snip {
        Some(s) => SnippetOut {
            text: s.text,
            highlights: s.highlights.iter().map(|r| [r.start, r.end]).collect(),
        },
        None => SnippetOut {
            text: String::new(),
            highlights: Vec::new(),
        },
    })
}

#[tauri::command]
pub fn config_get(state: State<'_, AppState>) -> Result<Config, String> {
    config::load(&state.config_path).map_err(|e| e.to_string())
}

/// Save the config, and rebuild the service when a scan-relevant field
/// changed.
///
/// `async` on purpose (票 #55): the restart drops the old service and builds
/// a new one, and a `sync` command body runs on the UI thread (Tauri's
/// default `ExecutionContext::Blocking`), which is how saving a large root
/// used to freeze the window. Off the UI thread the same work is invisible to
/// the user; the invoke still resolves only after the restart completed, so a
/// failed start surfaces as the save error instead of a silently dead service.
#[tauri::command]
pub async fn config_set(app: AppHandle, state: State<'_, AppState>, cfg: Config) -> Result<(), String> {
    let old = config::load(&state.config_path).unwrap_or_default();
    config::save(&cfg, &state.config_path).map_err(|e| e.to_string())?;
    if scan_relevant(&old) != scan_relevant(&cfg) {
        let data_dir = state
            .config_path
            .parent()
            .ok_or("config has no parent")?
            .to_path_buf();
        let _restart = state.restart.lock().map_err(|_| "restart lock poisoned")?;
        // Take the old service out of the slot and drop it *outside* that
        // lock: shutdown joins the scan thread, and `service_status` polls
        // the same slot every 3s from the UI thread. While the slot is empty
        // the status command reports idle rather than blocking.
        let old_service = state
            .service
            .lock()
            .map_err(|_| "service lock poisoned")?
            .take();
        drop(old_service);
        let replacement = start_service(&app, &cfg, &data_dir)?;
        let mut slot = state.service.lock().map_err(|_| "service lock poisoned")?;
        *slot = Some(replacement);
    }
    Ok(())
}

#[tauri::command]
pub fn service_status(state: State<'_, AppState>) -> Result<StatusOut, String> {
let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let (status, failed_total) = match slot.as_ref() {
        Some(s) => (s.status(), s.failed_count().unwrap_or(0)),
        None => (ServiceStatus::Idle, 0),
    };
    Ok(StatusOut::new(&status, failed_total))
}

/// Failure report: every file whose extraction failed, path-ordered, capped at
/// `limit` (default 500 — the panel is a report, not a data dump; the full
/// count still arrives via `StatusOut::failed_total`).
#[tauri::command]
pub fn failed_files(state: State<'_, AppState>, limit: Option<usize>) -> Result<Vec<FailedFileOut>, String> {
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Ok(Vec::new());
    };
    let rows = s
        .failed_files(limit.unwrap_or(FAILED_FILES_LIMIT))
        .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let name = std::path::Path::new(&r.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| r.path.clone());
            FailedFileOut {
                name,
                path: r.path,
                ext: r.ext,
                category: r.category,
                reason: match &r.status {
                    rstxt_core::registry::FileStatus::Failed(reason) => reason.as_str().to_string(),
                    rstxt_core::registry::FileStatus::Indexed => "indexed".to_string(),
                },
                detail: r.fail_detail,
                mtime: r.mtime_i64,
                size: r.size,
            }
        })
        .collect())
}

#[tauri::command]
pub fn data_dir(state: State<'_, AppState>) -> Result<String, String> {
    // the session's active dir (set at setup), not a fresh chain resolution:
    // after a relocation the running app still works against the old dir
    // until the restart, and the UI must show what is actually in use.
    let dir = state.config_path.parent().ok_or("config has no parent")?;
    Ok(dir.display().to_string())
}

/// Pointer state for the settings page (票 #52, #50 decision a). Serialized in
/// the same snake_case style as the other DTOs; both paths are `null` when
/// there is no usable pointer, and the UI then shows neither row.
#[derive(Debug, Clone, Serialize)]
pub struct PointerStatusOut {
    pub current: Option<String>,
    pub previous: Option<String>,
    pub previous_reachable: bool,
}

impl From<rstxt_core::paths::PointerStatus> for PointerStatusOut {
    fn from(s: rstxt_core::paths::PointerStatus) -> Self {
        Self {
            current: s.current.map(|p| p.display().to_string()),
            previous: s.previous.map(|p| p.display().to_string()),
            previous_reachable: s.previous_reachable,
        }
    }
}

/// Read-only pointer state. Never deletes anything — the app has no code path
/// that removes a user directory or the pointer file (#50 red line).
#[tauri::command]
pub fn pointer_status() -> Result<PointerStatusOut, String> {
    let status = rstxt_core::paths::pointer_status(&rstxt_core::paths::pointer_path());
    Ok(status.into())
}

/// Forget the stale `previous=` slot: rewrites the pointer with `current=`
/// alone. Returns "cleared" or "nothing" (no stale slot — not an error, so a
/// second press is harmless). No restart needed: pointers are read once per
/// process, so the next start simply reads the shorter chain.
#[tauri::command]
pub fn clear_pointer_previous() -> Result<String, String> {
    let cleared = rstxt_core::paths::clear_previous(&rstxt_core::paths::pointer_path())
        .map_err(|e| e.to_string())?;
    Ok(if cleared { "cleared" } else { "nothing" }.to_string())
}

#[tauri::command]
pub fn scan_now(state: State<'_, AppState>) -> Result<bool, String> {
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    Ok(slot.as_ref().map(|s| s.scan_now()).unwrap_or(false))
}

/// ADR-0002 relocation: preflight → copy config → flip pointer. Returns
/// "relocated" or "already"; a restart is required for it to take effect.
#[tauri::command]
pub fn relocate_storage(path: String) -> Result<String, String> {
    let outcome = crate::relocate::relocate(std::path::Path::new(&path))?;
    Ok(match outcome {
        crate::relocate::RelocateOutcome::Relocated => "relocated",
        crate::relocate::RelocateOutcome::AlreadyCurrent => "already",
    }
    .to_string())
}

/// Restart the process so `setup_state` re-resolves the data dir chain
/// (ADR-0002 step 5). Never returns, so the invoke promise stays pending
/// by design — the frontend must not treat that as an error.
#[tauri::command]
pub fn restart_app(app: AppHandle) {
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dto_maps_progress_and_status() {
        let p = ScanProgress {
            elapsed: std::time::Duration::from_secs(3),
            eta: Some(std::time::Duration::from_secs(9)),
            done: true,
            ..Default::default()
        };
        let out = ProgressOut::from(&p);
        assert_eq!(out.elapsed_secs, 3.0);
        assert_eq!(out.eta_secs, Some(9.0));
        assert!(out.done);
        let st = StatusOut::new(&ServiceStatus::Scanning(p), 3);
        assert_eq!(st.state, "scanning");
        assert!(st.progress.is_some());
        assert_eq!(StatusOut::new(&ServiceStatus::Watching, 0).state, "watching");
        assert_eq!(StatusOut::new(&ServiceStatus::Idle, 0).state, "idle");
        // The failure count rides along with the status snapshot (票 #41), and it
        // must not depend on whether a scan is running.
        assert_eq!(st.failed_total, 3);
        assert_eq!(
            StatusOut::new(&ServiceStatus::Idle, 7).failed_total,
            7,
            "idle state still reports failures"
        );
    }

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
        // from different tables on purpose; conflating them is what CONTEXT.md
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
    fn scan_relevant_ignores_ui_only_fields() {
        let a = Config::default();
        let b = Config {
            theme: rstxt_service::config::Theme::Dark,
            language: rstxt_service::config::Language::En,
            hotkey: "Cmd+K".into(),
            ..Default::default()
        };
        assert!(
            scan_relevant(&a) == scan_relevant(&b),
            "UI fields must not restart service"
        );

        let b = Config {
            include_roots: vec![PathBuf::from("/x")],
            ..b
        };
        assert!(
            scan_relevant(&a) != scan_relevant(&b),
            "roots change must restart"
        );

        let b = Config {
            scan_interval: rstxt_service::config::ScanInterval::TwoHours,
            ..Default::default()
        };
        assert!(
            scan_relevant(&a) != scan_relevant(&b),
            "interval change restarts scheduler"
        );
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
// ---- preview cap / truncation (票 #65 = backend half of #39) ----
    //
    // These assert the *backend* contract only: the `truncated` flag and the
    // `text: None` that makes the UI show 「无法读取文件内容」 (i18n key
    // `previewEmpty`) instead of 「无结果」. Rendering the note itself stays a
    // manual item — see docs/manual-test-checklist.md.

    /// A real temp index holding `files` (path → body), so the tests run the
    /// same `get_stored_content` → `preview_of` chain the IPC command runs.
    /// Never touches the real `~/.rstxt/`.
    fn preview_reader(tag: &str, files: &[(&str, &str)]) -> tantivy::IndexReader {
        use rstxt_core::indexer::Indexer;
        use rstxt_core::registry::{FileRecord, FileStatus};
        use rstxt_core::schema::{build_schema, register_tokenizers};
        use tantivy::Index;

        let root = std::env::temp_dir().join(format!("rstxt-preview-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let index_dir = root.join("index");
        std::fs::create_dir_all(&index_dir).unwrap();

        let index = Index::create_in_dir(index_dir, build_schema()).unwrap();
        register_tokenizers(&index);
        let reader = index.reader().unwrap();
        let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
        for (path, body) in files {
            indexer
                .upsert(
                    &FileRecord {
                        path: (*path).to_string(),
                        ext: "txt".into(),
                        category: "text".into(),
                        mtime_i64: 1_700_000_000,
                        size: body.len() as i64,
                        indexed_at: Some(1_700_000_000),
                        status: FileStatus::Indexed,
                        fail_detail: None,
                    },
                    body,
                )
                .unwrap();
        }
        indexer.commit().unwrap();
        reader.reload().unwrap();
        reader
    }

    #[test]
    fn preview_truncates_body_over_cap_and_sets_truncated_flag() {
        let body = "a".repeat(PREVIEW_CAP + 4096);
        let out = preview_of(Some(body.clone()));
        assert!(out.truncated, "over-cap body must flag truncation");
        let text = out.text.unwrap();
        assert_eq!(
            text.len(),
            PREVIEW_CAP,
            "exactly the cap is kept (an ASCII body has no boundary to walk back)"
        );
        assert_eq!(text, body[..PREVIEW_CAP], "the head of the file is what's shown");
    }

    #[test]
    fn preview_leaves_body_at_or_below_cap_untruncated() {
        for len in [0usize, 1, PREVIEW_CAP - 1, PREVIEW_CAP] {
            let out = preview_of(Some("b".repeat(len)));
            assert!(!out.truncated, "{len} bytes is within the cap");
            assert_eq!(out.text.unwrap().len(), len);
        }
    }

    #[test]
    fn preview_truncates_cjk_body_on_a_char_boundary() {
        // 3-byte chars: PREVIEW_CAP isn't a multiple of 3, so a naive cut
        // slices a char in half and the UI renders U+FFFD.
        let body = "中".repeat(PREVIEW_CAP); // 3 × cap bytes
        let out = preview_of(Some(body.clone()));
        assert!(out.truncated);
        let text = out.text.unwrap();
        assert!(text.len() < PREVIEW_CAP, "walked back off the cap");
        assert!(PREVIEW_CAP - text.len() < 3, "by at most one char");
        assert!(body.starts_with(&text), "text stays a prefix of the body");
        assert!(!text.contains('\u{fffd}'), "no replacement char");
    }

    #[test]
    fn preview_missing_content_returns_none_so_ui_shows_read_failed_text() {
        // `text: None` is the only signal the UI has for 「无法读取文件内容」
        // (票 #39); `truncated` must not piggyback on the empty state.
        let out = preview_of(None);
        assert_eq!(out.text, None);
        assert!(!out.truncated, "no content is not a truncation");
    }

    #[test]
    fn preview_over_index_truncates_large_file_and_flags_unreadable_path() {
        let big = "word ".repeat(PREVIEW_CAP); // far over the cap
        let small = "hello 世界\n".to_string();
        let reader = preview_reader(
            "truncate",
            &[("/tmp/big.txt", &big), ("/tmp/small.txt", &small), ("/tmp/empty.txt", "")],
        );

        let big_out = preview_of(get_stored_content(&reader, "/tmp/big.txt"));
        assert!(big_out.truncated, ">50KB file must come back truncated");
        assert_eq!(big_out.text.unwrap().len(), PREVIEW_CAP);

        let small_out = preview_of(get_stored_content(&reader, "/tmp/small.txt"));
        assert!(!small_out.truncated, "a small file is not truncated");
        assert_eq!(small_out.text.as_deref(), Some(small.as_str()));

        // A path the index doesn't know (deleted since the scan, or never
        // extractable) is the 「无法读取文件内容」 case, end to end.
        let missing = preview_of(get_stored_content(&reader, "/tmp/never-scanned.txt"));
        assert_eq!(missing.text, None);
        assert!(!missing.truncated);

        // An indexed but *empty* body is content, not a read failure: the
        // backend hands back Some("") and the pane stays blank rather than
        // claiming it couldn't read the file.
        let empty = preview_of(get_stored_content(&reader, "/tmp/empty.txt"));
        assert_eq!(empty.text.as_deref(), Some(""));
        assert!(!empty.truncated);
    }

// ---- search guard / truncation (#70) ----
//
// The server always fetches one full window (client `limit` ignored, no
// backend paging); [`SEARCH_GUARD`] is the only ceiling. These assert the
// *backend* contract: at the cap everything comes back untruncated, one over
// the cap the guard cuts and `truncated: true` + honest `total` say so — never
// a silent cut. Rendering 「已取 N / 命中 M」 stays a frontend item (T4/#71).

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

// ---- on-demand snippet (#74 = T7) ----
//
// `HitOut` no longer ships a fragment per row; the hover popup asks for one
// file after 2s of hover. These pin `snippet_payload`'s contract: hit = text +
// marks, miss = `Ok` with empty fields (never an error — a file deleted while
// the popup is open degrades to a closed popup), mode rides along with the
// search mode, and the marks stay inside the preview's term vocabulary.

#[test]
fn snippet_payload_hit_returns_fragment_with_marks() {
    let reader = preview_reader(
        "snippet-hit",
        &[("/tmp/snip.txt", "我爱北京天安门，长城的雪景很壮观。")],
    );
    let out = snippet_payload(&reader, "/tmp/snip.txt", "北京天安门", "precise").unwrap();
    assert!(!out.text.is_empty(), "a hit must carry a fragment");
    assert!(!out.highlights.is_empty(), "a hit must mark the match");
    let marked: Vec<&str> = out
        .highlights
        .iter()
        .filter_map(|r| out.text.get(r[0]..r[1]))
        .collect();
    // #92: one literal atom, one mark — the fragment is no longer split into
    // the jieba words the old generator would have highlighted.
    assert!(marked.contains(&"北京天安门"), "marked: {marked:?}");
}

#[test]
fn snippet_payload_miss_is_ok_empty_and_parse_errors_keep_search_codes() {
    let reader = preview_reader("snippet-miss", &[("/tmp/snip.txt", "我爱北京天安门。")]);

    // A path the index has never seen (deleted since the scan): Ok, empty —
    // the popup simply stays closed, exactly like an unreadable preview.
    let gone = snippet_payload(&reader, "/tmp/gone.txt", "北京", "precise").unwrap();
    assert!(gone.text.is_empty() && gone.highlights.is_empty(), "gone path");

    // Indexed path whose content does not match this query: same shape.
    let nomatch = snippet_payload(&reader, "/tmp/snip.txt", "上海", "precise").unwrap();
    assert!(nomatch.text.is_empty() && nomatch.highlights.is_empty(), "no shard matches");

    // An unparseable query fails the way `search` fails — same string, same
    // stable code, so the UI's error mapping works on both paths.
    let err = snippet_payload(&reader, "/tmp/snip.txt", "\"未闭合", "precise").unwrap_err();
    assert_eq!(err, "parse:unterminated_quote");
}

#[test]
fn snippet_payload_follows_the_active_search_mode() {
    let reader = preview_reader("snippet-modes", &[("/tmp/m.txt", "我爱北京天安门。")]);

    let precise = snippet_payload(&reader, "/tmp/m.txt", "北京天安门", "precise").unwrap();
    assert!(!precise.highlights.is_empty(), "precise marks jieba words");

    // 模糊模式没有片段候选（CONTEXT.md「摘要」+ #29 Q7）: empty = popup stays
    // closed. The frontend keys off `text` being empty for exactly this.
    let fuzzy = snippet_payload(&reader, "/tmp/m.txt", "北京天安门", "fuzzy").unwrap();
    assert!(
        fuzzy.text.is_empty() && fuzzy.highlights.is_empty(),
        "fuzzy has no fragment"
    );

    // Unknown mode strings fall back to precise (map_mode), so a stale wire
    // value never silently disables highlighting.
    let fallback = snippet_payload(&reader, "/tmp/m.txt", "北京天安门", "stale-mode").unwrap();
    assert_eq!(
        fallback.highlights, precise.highlights,
        "unknown mode must behave like precise"
    );
}

#[test]
fn snippet_payload_marks_stay_inside_the_preview_term_vocabulary() {
    // The two highlight chains (popup fragment ranges vs preview `export_terms`)
    // cannot feed each other (CONTEXT.md), but they must agree on *which*
    // words count as a match — otherwise the popup marks something the preview
    // never would (#74).
    let reader = preview_reader(
        "snippet-vocab",
        &[("/tmp/v.txt", "我爱北京天安门，长城的雪景很壮观。")],
    );
    let query = "北京天安门";
    let terms: std::collections::HashSet<String> =
        export_terms(query, Mode::Precise).into_iter().collect();
    let out = snippet_payload(&reader, "/tmp/v.txt", query, "precise").unwrap();
    assert!(!out.highlights.is_empty());
    for r in &out.highlights {
        let slice = out.text.get(r[0]..r[1]).expect("range inside text");
        assert!(
            terms.contains(slice),
            "popup marked {slice:?}, outside the preview terms {terms:?}"
        );
    }
}
}
