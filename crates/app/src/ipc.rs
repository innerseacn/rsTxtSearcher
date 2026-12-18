use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use rstxt_core::library_set::{LibrarySet, LocalOpenError};
use rstxt_core::preview::{
    Preview as CorePreview, PreviewReason as CorePreviewReason,
    PreviewSource as CorePreviewSource, TablePreview as CoreTablePreview, TableRows,
    TableWindowParser,
};
#[cfg(test)]
use rstxt_core::preview;
use rstxt_core::query::{explain as explain_query, Clause, ClauseKind};
use rstxt_core::search::{
    export_terms, search_with_total_multi as core_search_with_total_multi,
    search_with_total_multi_profiled as core_search_with_total_multi_profiled,
    Hit, Mode, SearchError, SearchOptions,
};
use rstxt_core::unindexed::CoverageReport;
#[cfg(test)]
use rstxt_core::unindexed::UnindexedSource;
use rstxt_parsers::table::{
    delimited_rows_window, delimiter_for_ext, workbook_rows_window, RowsWindow,
};
use rstxt_service::config::{
    self, Config, ConfigTransition, Consequences, Effect, SaveCommand,
};
use rstxt_service::scanner::{ScanProgress, UpdateOutcome};
use rstxt_service::service::{ReparseError, Service, ServiceStatus, UnlockError};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::launch::{self, LaunchMessage};

// ---- #290: search-stage telemetry ----
//
// Opt-in through RSTXT_SEARCH_PROFILE (read once per process), mirroring the
// scan profiler. Off means no new Instant::now(), no allocation and no file
// I/O beyond the wall clock that already produces elapsed_ms.
mod search_profile {
    use std::fs::OpenOptions;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rstxt_core::search::SearchTimings;

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static INIT: OnceLock<()> = OnceLock::new();

    fn env_enabled(value: Option<&str>) -> bool {
        value.is_some_and(|v| v != "0")
    }

    pub(crate) fn enabled() -> bool {
        INIT.get_or_init(|| {
            let raw = std::env::var("RSTXT_SEARCH_PROFILE").ok();
            ENABLED.store(env_enabled(raw.as_deref()), Ordering::Relaxed);
        });
        ENABLED.load(Ordering::Relaxed)
    }

    fn log_path_at(data_dir: &Path) -> PathBuf {
        data_dir.join("logs").join("search-profile.log")
    }

    fn default_log_path() -> PathBuf {
        log_path_at(&rstxt_core::paths::data_dir())
    }

    fn run_id() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    }

    pub(crate) struct ProfileRow<'a> {
        pub(crate) query_len: usize,
        pub(crate) mode: &'a str,
        pub(crate) library_count: usize,
        pub(crate) hits: usize,
        pub(crate) total: usize,
        pub(crate) wall_ms: u64,
        pub(crate) timings: &'a SearchTimings,
        // #295: four extra segments appended at the end of the existing line.
        // #290 tokens above keep their names, order and meaning unchanged.
        pub(crate) reload_us: u64,
        pub(crate) opts_us: u64,
        pub(crate) hits_us: u64,
        pub(crate) serde_us: u64,
    }

    pub(crate) fn write(row: ProfileRow<'_>) {
        write_to(&default_log_path(), &row);
    }

    /// Same format with an injected log path so tests never touch the real data dir.
    fn write_to(log: &Path, row: &ProfileRow) {
        let Some(parent) = log.parent() else { return; };
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log) else {
            return;
        };
        let mut line = format!(
            "run={} ver={} os={} q_len={} mode={} libs={} hits={} total={} wall_ms={} merge_us={}",
            run_id(),
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            row.query_len,
            row.mode,
            row.library_count,
            row.hits,
            row.total,
            row.wall_ms,
            row.timings.merge.as_micros(),
        );
        for (i, lib) in row.timings.libraries.iter().enumerate() {
            line.push_str(&format!(
                " | lib{}={}us:parse={}us,recall_rank={}us,collect={}us",
                i,
                lib.total.as_micros(),
                lib.phases.parse.as_micros(),
                lib.phases.recall_rank.as_micros(),
                lib.phases.collect.as_micros(),
            ));
        }
        // #295: append-only — existing tokens (and the per-library segments)
        // stay byte-identical; any old parser keeps working.
        line.push_str(&format!(
            " | reload_us={} opts_us={} hits_us={} serde_us={}",
            row.reload_us, row.opts_us, row.hits_us, row.serde_us,
        ));
        let _ = writeln!(file, "{}", line);
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rstxt_core::search::{LibraryTiming, PhaseTimings};
        use std::time::Duration;

        #[test]
        fn log_path_lands_under_data_dir_logs() {
            let dir = std::env::temp_dir().join("rstxt-search-profile-path-test");
            assert_eq!(
                log_path_at(&dir),
                dir.join("logs").join("search-profile.log")
            );
        }

        #[test]
        fn env_gate_only_none_and_zero_are_off() {
            assert!(!env_enabled(None));
            assert!(!env_enabled(Some("0")));
            assert!(env_enabled(Some("")));
            assert!(env_enabled(Some("1")));
        }

        #[test]
        fn sample_times_write_every_stage_token() {
            let dir = std::env::temp_dir().join(format!("rstxt-search-profile-test-{}", run_id()));
            let log = dir.join("logs").join("search-profile.log");
            let timings = SearchTimings {
                libraries: vec![LibraryTiming {
                    total: Duration::from_millis(12),
                    phases: PhaseTimings {
                        parse: Duration::from_micros(100),
                        recall_rank: Duration::from_millis(8),
                        collect: Duration::from_millis(3),
                    },
                }],
                merge: Duration::from_micros(250),
            };
            write_to(
                &log,
                &ProfileRow {
                    query_len: 4,
                    mode: "precise",
                    library_count: 2,
                    hits: 20,
                    total: 30,
                    wall_ms: 15,
                    timings: &timings,
                    reload_us: 120,
                    opts_us: 30,
                    hits_us: 45,
                    serde_us: 80,
                },
            );
            let text = std::fs::read_to_string(&log).unwrap();
            for token in [
                "run=", "ver=", "os=", "q_len=4", "mode=precise", "libs=2",
                "hits=20", "total=30", "wall_ms=15", "merge_us=250",
                "lib0=", "parse=100us", "recall_rank=8000us", "collect=3000us",
                "reload_us=120", "opts_us=30", "hits_us=45", "serde_us=80",
            ] {
                assert!(text.contains(token), "missing token: {}", token);
            }
            // #295: append-only — the four new tokens are the line tail, and
            // the #290 prefix (run= … libN=…) keeps its exact order.
            let tail = " | reload_us=120 opts_us=30 hits_us=45 serde_us=80";
            assert!(
                text.trim_end().ends_with(tail),
                "new tokens must be the line tail: {}",
                text
            );
            let prefix = &text[..text.find(" | reload_us=").unwrap()];
            assert!(
                prefix.starts_with("run=") && prefix.contains("lib0="),
                "#290 prefix changed: {}",
                prefix
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
pub(crate) struct AppState {
    pub service: Mutex<Option<Service>>,
    /// Serializes service restarts (票 #55): two saves in flight must not both
    /// build a replacement service — the loser would leak a live watcher and
    /// scheduler. `service_status` never touches this lock, so a restart in
    /// progress cannot stall the status poll on the UI thread.
    pub restart: Mutex<()>,
    /// #201 stage 2: the main reader plus one reader per in-place library.
    /// Replaces the old single `reader` so every query/report command can
    /// fan out; with no in-place roots this degrades to exactly one reader.
    /// #232: the set and its path→library rule now live in `rstxt_core`.
    pub readers: Mutex<LibrarySet>,
    pub config_path: PathBuf,
}

/// Absolute row cap for one search response (#70): the server always fetches one
/// full window (no backend paging, no client `limit`), and this is the only
/// ceiling. Over the cap → exactly `SEARCH_GUARD` rows + `truncated: true` +
/// the honest `total`; never a silent cut. The value itself is shared with
/// the agent — single source in `rstxt_core::preview` (票 #151).
pub(crate) use rstxt_core::preview::SEARCH_GUARD;
/// Failure rows shipped to the UI per request (the count is exact regardless).
const FAILED_FILES_LIMIT: usize = 500;
/// Drilldown window per page (票 #98); the CSV export is not paged.
const UNSUPPORTED_PAGE_LIMIT: usize = 50;

// ---- IPC DTOs (service/core types stay serde-free) ----

#[derive(Debug, Clone, Serialize)]
pub struct ProgressOut {
    pub files_seen: u64,
    /// 候选文件总数（票 #209）：`None` 序列化为 `null`，前端据此保持
    /// indeterminate 跑马灯；`Some(n)` 切确定式填充。空目录是 `Some(0)`。
    pub files_total: Option<u64>,
    pub files_indexed: u64,
    pub files_skipped: u64,
    pub files_removed: u64,
    pub files_failed: u64,
    /// Files met this pass with no extractor (票 #98) — never folded into
    /// `files_failed`.
    pub files_unsupported: u64,
    pub unsupported_exts: u64,
    pub files_unsupported_removed: u64,
    pub elapsed_secs: f64,
    pub eta_secs: Option<f64>,
    pub done: bool,
}

impl From<&ScanProgress> for ProgressOut {
    fn from(p: &ScanProgress) -> Self {
        ProgressOut {
            files_seen: p.files_seen,
            files_total: p.files_total,
            files_indexed: p.files_indexed,
            files_skipped: p.files_skipped,
            files_removed: p.files_removed,
            files_failed: p.files_failed,
            files_unsupported: p.files_unsupported,
            unsupported_exts: p.unsupported_exts,
            files_unsupported_removed: p.files_unsupported_removed,
            elapsed_secs: p.elapsed.as_secs_f64(),
            eta_secs: p.eta.map(|d| d.as_secs_f64()),
            done: p.done,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct StatusOut {
    pub state: String,
    pub progress: Option<ProgressOut>,
    /// Rows in meta.db with `status = failed` — the failure pipeline's
    /// headline number (票 #41); the detail list comes from `failed_files`.
    pub failed_total: usize,
    /// Files with no extractor, and how many extensions that covers (票 #98).
    /// They are a separate ledger: the sum is never the failure count.
    pub unsupported_total: usize,
    pub unsupported_exts: usize,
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
    /// When the failure was recorded (票 #98). `None` for a row written before
    /// the column existed — the UI shows unknown rather than inventing a date.
    pub failed_at: Option<i64>,
}
/// One row of the coverage rollup (票 #98).
#[derive(Debug, Clone, Serialize)]
pub struct UnsupportedExtOut {
    /// Lowercase extension without the dot; `""` for extensionless files.
    pub ext: String,
    pub count: usize,
    /// Unix seconds of the most recent sighting.
    pub last_seen: i64,
}

/// One file the scanner has no extractor for (票 #98).
#[derive(Debug, Clone, Serialize)]
pub struct UnsupportedFileOut {
    pub name: String,
    pub path: String,
    pub ext: String,
    pub size: i64,
    /// The file's own modification time, unix seconds.
    pub mtime: i64,
    /// When the scanner last saw it, unix seconds.
    pub seen_at: i64,
}

impl From<rstxt_core::registry::UnsupportedFile> for UnsupportedFileOut {
    fn from(f: rstxt_core::registry::UnsupportedFile) -> Self {
        let name = std::path::Path::new(&f.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| f.path.clone());
        UnsupportedFileOut {
            name,
            path: f.path,
            ext: f.ext,
            size: f.size,
            mtime: f.mtime,
            seen_at: f.seen_at,
        }
    }
}

/// One page of a drilldown.
#[derive(Debug, Clone, Serialize)]
pub struct UnsupportedPageOut {
    pub rows: Vec<UnsupportedFileOut>,
    /// Files behind the extension in total, not the window size.
    pub total: usize,
    /// Offset the window starts at.
    pub offset: usize,
}

/// One group of the 未索引文件 panel (#129): the stable machine key (also the
/// i18n key suffix and the `unindexed_files` argument) plus its exact count.
#[derive(Debug, Clone, Serialize)]
pub struct UnindexedGroupOut {
    /// `parse` | `encrypted` | `archive` | `image` | `other`.
    pub key: String,
    pub count: usize,
}

/// One file behind a panel group, unified across the two ledgers: a failure
/// row fills `reason`/`detail`/`failed_at`, a coverage row fills `seen_at`.
#[derive(Debug, Clone, Serialize)]
pub struct UnindexedFileOut {
    pub name: String,
    pub path: String,
    pub ext: String,
    /// The group the row was asked for, echoed so the UI can badge rows.
    pub group: String,
    pub size: i64,
    pub mtime: i64,
    /// Failure ledger only: the stable `fail_reason` key.
    pub reason: Option<String>,
    /// Failure ledger only: the parser's human-readable excerpt.
    pub detail: Option<String>,
    /// Failure ledger only: when the failure was recorded.
    pub failed_at: Option<i64>,
    /// Coverage ledger only: when the scanner last saw the file.
    pub seen_at: Option<i64>,
    /// #299: which source produced this row — `failed` | `coverage` |
    /// `no_text_layer`. The UI uses it to tell an indexed scanned PDF apart
    /// from an image that simply has no extractor.
    pub source: String,
}

impl StatusOut {
    /// Snapshot needs the failure and coverage counts, which live in the
    /// registry, not in `ServiceStatus` — so they are injected here instead of
    /// faked.
    pub fn new(
        status: &ServiceStatus,
        failed_total: usize,
        unsupported: (usize, usize),
    ) -> Self {
        let (unsupported_total, unsupported_exts) = unsupported;
        match status {
            ServiceStatus::Idle => StatusOut {
                state: "idle".into(),
                progress: None,
                failed_total,
                unsupported_total,
                unsupported_exts,
            },
            ServiceStatus::Watching => StatusOut {
                state: "watching".into(),
                progress: None,
                failed_total,
                unsupported_total,
                unsupported_exts,
            },
            ServiceStatus::WatchingOff => StatusOut {
                state: "watchingOff".into(),
                progress: None,
                failed_total,
                unsupported_total,
                unsupported_exts,
            },
            ServiceStatus::Scanning(p) => StatusOut {
                state: "scanning".into(),
                progress: Some(ProgressOut::from(p)),
                failed_total,
                unsupported_total,
                unsupported_exts,
            },
        }
    }
}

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

/// #319/#324: registry assembly lives in `Service::start_in` (called here on
/// every service start/restart) so service-restart tests and direct callers
/// exercise the exact same injection; this wrapper only adapts progress+error.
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
///
/// #319/#324: the format-table injection (built-ins + enabled plugin path
/// claims) is assembled inside `Service::start_in`, reached from here on the
/// initial start and every `Effect::ServiceRestart`; keeping it there also
/// covers direct `start_in` callers and tests with the same code path.
pub fn setup_state(app: &AppHandle) -> Result<(), String> {
    let data_dir = rstxt_core::paths::data_dir();
    let config_path = data_dir.join("config.toml");
    let cfg = config::load(&config_path).unwrap_or_default();
    // Derived-pair pre-flight: an index written by an older build must be
    // wiped before anything opens it (see `schema::DerivedPair::repair_all`).
    // The service repeats the main-library pass in `start_in`; both are no-ops
    // once the pair is consistent (#253 kept that double pre-flight).
    rstxt_core::schema::DerivedPair::repair_all(std::slice::from_ref(&data_dir))
        .map_err(|e| e.to_string())?;
    let index = rstxt_core::schema::open_index_or_create(&data_dir.join("index"))
        .map_err(|e| e.to_string())?;
    let reader = index.reader().map_err(|e| e.to_string())?;
    drop(index);
    let service = start_service(app, &cfg, &data_dir)?;
    // #201 stage 2: open one reader per in-place library before the service
    // moves into AppState. #232: strict=true — the library was just built in
    // stage 1, so an unreadable one is a real startup error, never a "skip the
    // private corpus" fallback (the agent passes strict=false for its read-only
    // surface; the assembly fold is shared in `rstxt_core::library_set`).
    let locals = service.local_indexes().iter().map(|local| {
        let opened = local
            .index
            .reader()
            .map_err(|e| LocalOpenError::Failed(e.to_string()));
        (local.root.clone(), opened)
    });
    let readers = LibrarySet::from_parts(reader, locals, true)?;
    app.manage(AppState {
        service: Mutex::new(Some(service)),
        restart: Mutex::new(()),
        readers: Mutex::new(readers),
        config_path,
    });
    Ok(())
}

// ---- commands ----

/// 前端 boot 时取走冷启动的唤起请求（`--search` / `--ext` / `--path` 或一条
/// `rstxt://` URL，票 #116）。取走即标记前端就绪：此后的唤起走 `launch_request`
/// 事件，不再存起来 —— 冷启动那一刻前端还没监听者，emit 出去的事件会被丢掉。
#[tauri::command]
pub fn pending_launch(app: AppHandle) -> Option<LaunchMessage> {
    launch::take_pending(&app)
}

#[tauri::command]
pub fn ping() -> String {
    "pong".to_string()
}

/// 后端编译目标平台（票 #122）。设置页据此决定「开机自启」开关显隐，替代不可靠的
/// `navigator.userAgent` 嗅探。返回 `std::env::consts::OS`（"windows" / "macos" /
/// "linux" …）—— 是编译期常量（二进制的编译目标），不是运行时探测。
#[tauri::command]
pub fn platform() -> &'static str {
    std::env::consts::OS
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

// ---- 查询解释（票 #75 / #146 分支 A）----
//
// 解析只活在 `rstxt_core::query`：这里把解析好的先序 clause 列表原样交给前端，
// 前端只负责渲染。失败走与搜索同一套 `parse:*` 机器码，前端复用既有文案。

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

/// Where a preview's text came from (票 #89, ADR-0004).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewSource {
    /// Byte-chunked read of the file on disk (UTF-8 text formats).
    Disk,
    /// Container format (pdf/docx/pptx/doc/ppt/xlsx/xls): the disk bytes are
    /// not text, so the indexed extraction is the only readable preview —
    /// served one shot, by design, with no staleness warning (ADR-0004).
    Extract,
    /// Disk read impossible: unreadable file or non-UTF-8 bytes. The text is
    /// the body stored at index time — its decode pipeline turns GBK et al.
    /// into readable text.
    Snapshot,
}

/// Why a preview fell back to the snapshot (`source: snapshot` only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewReason {
    /// Open/read failed: deleted, moved, no permission.
    Unreadable,
    /// The bytes on disk are not valid UTF-8 (e.g. a GBK file's raw bytes).
    NonUtf8,
}

impl From<CorePreviewSource> for PreviewSource {
    fn from(source: CorePreviewSource) -> Self {
        match source {
            CorePreviewSource::Disk => PreviewSource::Disk,
            CorePreviewSource::Extract => PreviewSource::Extract,
            CorePreviewSource::Snapshot => PreviewSource::Snapshot,
        }
    }
}

impl From<CorePreviewReason> for PreviewReason {
    fn from(reason: CorePreviewReason) -> Self {
        match reason {
            CorePreviewReason::Unreadable => PreviewReason::Unreadable,
            CorePreviewReason::NonUtf8 => PreviewReason::NonUtf8,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewOut {
    /// Chunk text for `source: disk`; the complete body one-shot for
    /// `extract`/`snapshot`. `None` when the index holds no body for the path
    /// (the UI renders 「无法读取文件内容」, never 「无结果」 — 票 #39).
    pub text: Option<String>,
    /// Byte offset of the next disk chunk; `None` at eof and for one-shots.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u64>,
    pub eof: bool,
    pub source: PreviewSource,
    /// Only when `source: snapshot`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<PreviewReason>,
}

#[tauri::command]
pub fn preview(
    state: State<'_, AppState>,
    path: String,
    offset: Option<u64>,
) -> Result<PreviewOut, String> {
    let readers = state.readers.lock().map_err(|_| "reader lock poisoned")?;
    // #232: path→library ownership is decided in core. The owning library is
    // the *only* one consulted — a container with no body there stays empty
    // instead of falling back to the main library's body.
    readers.reload_all();
    Ok(readers.preview_of(&path, offset).into())
}

impl From<CorePreview> for PreviewOut {
    fn from(core: CorePreview) -> Self {
        PreviewOut {
            text: core.text,
            next_offset: core.next_offset,
            eof: core.eof,
            source: core.source.into(),
            reason: core.reason.map(Into::into),
        }
    }
}

/// Body of [`preview`] for one reader, split out so the chunk/fallback contract
/// is testable without a Tauri `State` (票 #65/#70 pattern; ADR-0004).
/// The pipeline + routing live in `rstxt_core`; this is the wire-shape adapter
/// only: the UI DTO has no `path` field.
#[cfg(test)]
fn preview_of(reader: &tantivy::IndexReader, path: &str, offset: Option<u64>) -> PreviewOut {
    preview::preview_of(reader, path, offset).into()
}

// ---- table preview windows (票 #90) ----

/// One window of the preview table view: `rows` is the grid
/// `[offset, offset + rows.len())` of the sheet.
#[derive(Debug, Clone, Serialize)]
pub struct TablePreviewOut {
    /// Cell strings per row; rows may differ in width — the frontend pads,
    /// nothing collapses.
    pub rows: Vec<Vec<String>>,
    /// Row index for the next window; absent at eof.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u64>,
    pub eof: bool,
    pub source: PreviewSource,
    /// Only when `source: snapshot`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<PreviewReason>,
}

impl From<CoreTablePreview> for TablePreviewOut {
    fn from(core: CoreTablePreview) -> Self {
        TablePreviewOut {
            rows: core.rows,
            next_offset: core.next_offset,
            eof: core.eof,
            source: core.source.into(),
            reason: core.reason.map(Into::into),
        }
    }
}

/// Cell splitting for the core table seam, wired to `rstxt-parsers`. The
/// source choice, file budget and snapshot fallback live in
/// `rstxt_core::preview`; this adapter only supplies the one capability core
/// cannot depend on (`rstxt-parsers` depends on core) and maps the window onto
/// the core type.
struct ParserTableWindow;

impl TableWindowParser for ParserTableWindow {
    fn delimiter_for_ext(&self, ext: &str) -> Option<char> {
        delimiter_for_ext(ext)
    }

    fn delimited_rows_window(
        &self,
        text: &str,
        delim: char,
        start: usize,
        max_rows: usize,
    ) -> TableRows {
        let RowsWindow { rows, next_row } = delimited_rows_window(text, delim, start, max_rows);
        TableRows { rows, next_row }
    }

    fn workbook_rows_window(
        &self,
        bytes: &[u8],
        ext: &str,
        start: usize,
        max_rows: usize,
        timeout: std::time::Duration,
    ) -> Option<TableRows> {
        // A workbook that indexed once can still fail to reparse (corrupted
        // since, past the char ceiling): the core seam turns `None` into the
        // index-time snapshot with `Unreadable`.
        workbook_rows_window(bytes, ext, start, max_rows, timeout)
            .ok()
            .map(|RowsWindow { rows, next_row }| TableRows { rows, next_row })
    }
}

#[tauri::command]
pub fn preview_table(
    state: State<'_, AppState>,
    path: String,
    offset: Option<u64>,
) -> Result<TablePreviewOut, String> {
    let readers = state.readers.lock().map_err(|_| "reader lock poisoned")?;
    // #305/#311: the same path→library ownership routing as text preview,
    // then the shared core seam. This command only maps the result to the DTO.
    let _ = readers.reader_for(&path).reload();
    Ok(readers
        .preview_table_of(&ParserTableWindow, &path, offset)
        .into())
}

/// Body of [`preview_table`] for one library set, split out like
/// [`preview_of`] so the DTO mapping and the real-parser wiring are testable
/// without a Tauri `State`.
#[cfg(test)]
fn table_preview_of(
    readers: &LibrarySet,
    path: &str,
    offset: Option<u64>,
) -> TablePreviewOut {
    readers
        .preview_table_of(&ParserTableWindow, path, offset)
        .into()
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
    let readers = state.readers.lock().map_err(|_| "reader lock poisoned")?;
    let reader = readers.reader_for(&path);
    let _ = reader.reload();
    snippet_payload(reader, &path, &query, &mode)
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

/// One discovered first-party plugin for the settings page (#319). The
/// manifest supplies option declarations; config.toml supplies the enabled
/// flag and the current values, both round-tripped through Config.
#[derive(Debug, Clone, Serialize)]
pub struct PluginOut {
    pub id: String,
    pub version: String,
    pub protocol_version: u32,
    pub extensions: Vec<String>,
    pub no_text_layer: bool,
    pub options: Vec<rstxt_plugins::manifest::OptionDecl>,
    pub enabled: bool,
    pub values: BTreeMap<String, String>,
}

#[tauri::command]
pub fn plugin_list(state: State<'_, AppState>) -> Result<Vec<PluginOut>, String> {
    let cfg = config::load(&state.config_path).unwrap_or_default();
    let data_dir = state
        .config_path
        .parent()
        .ok_or("config has no parent")?
        .to_path_buf();
    let discovered = rstxt_plugins::discover(
        &data_dir.join("plugins"),
        &data_dir.join("logs").join("plugins.log"),
    );
    Ok(discovered
        .into_iter()
        .map(|d| {
            let saved = cfg.plugins.get(&d.manifest.id);
            PluginOut {
                id: d.manifest.id.clone(),
                version: d.manifest.version.clone(),
                protocol_version: d.manifest.protocol_version,
                extensions: d.manifest.claims.extensions.clone(),
                no_text_layer: d.manifest.claims.no_text_layer,
                options: d.manifest.options.clone(),
                enabled: saved.map(|s| s.enabled).unwrap_or(false),
                values: saved.map(|s| s.options.clone()).unwrap_or_default(),
            }
        })
        .collect())
}

/// One step the backend actually executed for a save (#304). `effect` is the
/// `Effect::as_str` wire name and `source` the `EffectSource::label` — ADR-0005
/// and ADR-0002 stay encoded as sources, never re-inferred by the UI.
#[derive(Debug, Clone, Serialize)]
pub struct ConsequenceStepOut {
    pub effect: String,
    pub source: String,
}

/// The ordered consequence plan `config_set` executed (#304). This is the one
/// plan the settings page reads its notice from; there is no second classifier
/// on the front-end.
#[derive(Debug, Clone, Serialize)]
pub struct ConsequencePlanOut {
    pub effects: Vec<ConsequenceStepOut>,
}

impl ConsequencePlanOut {
    fn from_plan(plan: &Consequences) -> Self {
        ConsequencePlanOut {
            effects: plan
                .steps()
                .iter()
                .map(|step| ConsequenceStepOut {
                    effect: step.effect.as_str().to_string(),
                    source: step.source.label().to_string(),
                })
                .collect(),
        }
    }
}

/// #250: turn the raw `config_set` payload into the config to persist.
///
/// `Config` has a container-level `#[serde(default)]`, so deserializing a
/// missing `local_index_roots` gives the same empty Vec as an explicit `[]`.
/// The in-place library list is the one field where those two states mean
/// opposite things (keep old vs. really clear), so presence is decided here —
/// on the raw JSON — before the typed `Config` exists. Every other field keeps
/// its existing serde semantics.
fn config_from_payload(payload: &serde_json::Value, old: &Config) -> Result<Config, String> {
    let mut cfg: Config = serde_json::from_value(payload.clone()).map_err(|e| e.to_string())?;
    match payload.get("local_index_roots") {
        // Explicit list — including `[]` from unchecking every toggle — wins.
        Some(value) => {
            cfg.local_index_roots =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        }
        // Field absent (older front-end, or a direct invoke): keep what is on
        // disk. Never `if is_empty() { old }` — that would also undo a real
        // clear.
        None => cfg.local_index_roots = old.local_index_roots.clone(),
    }
    // #319: same keep-vs-clear contract for plugin settings. An older front
    // end that omits plugins must not silently disable installed plugins.
    match payload.get("plugins") {
        Some(value) => {
            cfg.plugins = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        }
        None => cfg.plugins = old.plugins.clone(),
    }
    Ok(cfg)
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
pub async fn config_set(
    app: AppHandle,
    state: State<'_, AppState>,
    cfg: serde_json::Value,
) -> Result<ConsequencePlanOut, String> {
    let old = config::load(&state.config_path).unwrap_or_default();
    let payload = cfg; // the wire name is `cfg`; keep it distinct from the typed value
    let cfg = config_from_payload(&payload, &old)?;
    // #255/#261: the consequence table — not this function — decides what a
    // save implies and in which order. `SaveConfig` is the boundary step: the
    // apply-then-save rows before it must fail *before* the new file is
    // written, everything after it runs on the durable config. `AppRestart`
    // belongs to `relocate_storage` and never appears on this command.
    let plan = ConfigTransition::classify(&old, &cfg, SaveCommand::ConfigSet);
    for step in plan.steps() {
        match step.effect {
            // 票 #115 / ADR-0005 §6: 热键改动立即重绑定（不重启）。先 apply 再
            // 落盘：非法 / 被占用的组合在这里就报错，由 hotkey::apply 回滚旧绑定。
            Effect::HotkeyRebind => crate::hotkey::apply(&app, &cfg.hotkey)?,
            // 票 #123: 右键菜单同 apply-then-save（Windows 写 / 删 HKCU 两棵键），
            // 失败直接返回、不落盘；切语言传的是新语言，MUIVerb 随之重写。
            Effect::ContextMenuSync => {
                crate::context_menu::apply(cfg.context_menu, cfg.language)?
            }
            Effect::SaveConfig => {
                config::save(&cfg, &state.config_path).map_err(|e| e.to_string())?
            }
            // 票 #159: language 是纯 UI 字段；落盘后就地重标托盘标题与菜单
            // （不重建托盘、不动刷新线程）。
            Effect::TrayRelabel => crate::tray::apply_language(&app, cfg.language),
            Effect::ServiceRestart => {
                let data_dir = state
                    .config_path
                    .parent()
                    .ok_or("config has no parent")?
                    .to_path_buf();
                let _restart = state.restart.lock().map_err(|_| "restart lock poisoned")?;
                // Take the old service out of the slot and drop it *outside*
                // that lock: shutdown joins the scan thread, and
                // `service_status` polls the same slot every 3s from the UI
                // thread. While the slot is empty the status command reports
                // idle rather than blocking.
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
            // 票 #99: the watcher toggle is not scan-relevant — flip it in
            // place so the change lands without paying a full service restart
            // (and without disturbing a running scan). Held under the restart
            // lock so a concurrent restart cannot interleave with the flip.
            Effect::WatcherFlip => {
                let _restart = state.restart.lock().map_err(|_| "restart lock poisoned")?;
                let mut slot = state.service.lock().map_err(|_| "service lock poisoned")?;
                if let Some(service) = slot.as_mut() {
                    service.set_watching(cfg.watch_enabled).map_err(|e| e.to_string())?;
                }
            }
            // #250: an in-place library switch is surfaced by the settings page
            // as "restart the app"; the IPC layer has nothing to execute.
            Effect::LocalIndexRestartPrompt => {}
            // Produced only by `SaveCommand::RelocateStorage` (ADR-0002).
            Effect::AppRestart => {}
        }
    }
    // #304: hand the exact plan we just executed back to the caller. The
    // settings page reads its saved notice from this, not from a local
    // re-classification of the form values.
    Ok(ConsequencePlanOut::from_plan(&plan))
}

// ---- hotkey pre-check (#170) ----

/// #170 全局热键前置冲突检测（advisory，**不阻断保存**；最终裁决仍是
/// `hotkey::apply`）。纯判定（解析 / 静态表 / 当前绑定短路）在
/// `hotkey::classify`，这里把 `hotkey::check` 的结果原样透传给前端。
///
/// `async`（与 [`config_set`] 同理，票 #55）：探针要经插件的 `run_main_thread`
/// 派发，留在 worker 线程才不会占住 UI 线程，也不会与持有同一把子系统锁的
/// `apply` 抢主线程而死锁。
#[tauri::command]
pub async fn hotkey_check(app: AppHandle, accelerator: String) -> crate::hotkey::CheckOutcome {
    crate::hotkey::check(&app, &accelerator)
}

/// Read back the live OS autostart state (票 #115): reflects a login item the
/// user added or removed by hand, not a remembered flag.
#[tauri::command]
pub fn autostart_get(app: AppHandle) -> Result<bool, String> {
    crate::autostart::is_enabled(&app)
}

/// Turn OS autostart on/off immediately (票 #115); idempotent.
#[tauri::command]
pub fn autostart_set(app: AppHandle, enabled: bool) -> Result<(), String> {
    crate::autostart::set_enabled(&app, enabled)
}

#[tauri::command]
pub fn service_status(state: State<'_, AppState>) -> Result<StatusOut, String> {
let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let (status, failed_total, unsupported) = match slot.as_ref() {
        Some(s) => (
            s.status(),
            s.failed_count().unwrap_or(0),
            s.unsupported_totals().unwrap_or((0, 0)),
        ),
        None => (ServiceStatus::Idle, 0, (0, 0)),
    };
    Ok(StatusOut::new(&status, failed_total, unsupported))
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
                failed_at: r.failed_at,
            }
        })
        .collect())
}

/// Coverage report (票 #98): the per-extension rollup, biggest first. `count`
/// is the number of files behind the extension — the same rows the drilldown
/// pages through, so the aggregate can never disagree with it.
#[tauri::command]
pub fn unsupported_exts(state: State<'_, AppState>) -> Result<Vec<UnsupportedExtOut>, String> {
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Ok(Vec::new());
    };
    Ok(s
        .unsupported_rollup()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|e| UnsupportedExtOut {
            ext: e.ext,
            count: e.count,
            last_seen: e.last_seen,
        })
        .collect())
}

/// One page of the files behind a clicked extension. `total` is the extension's
/// full count (not the window size) so the caller can render page controls.
#[tauri::command]
pub fn unsupported_files(
    state: State<'_, AppState>,
    ext: String,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<UnsupportedPageOut, String> {
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Ok(UnsupportedPageOut {
            rows: Vec::new(),
            total: 0,
            offset: 0,
        });
    };
    let offset = offset.unwrap_or(0);
    let (rows, total) = s
        .unsupported_files(&ext, offset, limit.unwrap_or(UNSUPPORTED_PAGE_LIMIT))
        .map_err(|e| e.to_string())?;
    Ok(UnsupportedPageOut {
        rows: rows
            .into_iter()
            .map(|f| UnsupportedFileOut {
                name: std::path::Path::new(&f.path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| f.path.clone()),
                path: f.path,
                ext: f.ext,
                size: f.size,
                mtime: f.mtime,
                seen_at: f.seen_at,
            })
            .collect(),
        total,
        offset,
    })
}

/// The 未索引文件 panel's five headline counts (#129), always all five groups
/// in display order (解析失败 / 加密 / 压缩包 / 图片 / 其它不支持) — zero
/// counts are real facts, not omissions. A projection of the coverage-report
/// Module's summary view, read-time from the two ledgers; no count borrows
/// from another.
#[tauri::command]
pub fn unindexed_summary(state: State<'_, AppState>) -> Result<Vec<UnindexedGroupOut>, String> {
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Ok(Vec::new());
    };
    Ok(coverage_report(s)?
        .summary()
        .into_iter()
        .map(|(group, count)| UnindexedGroupOut {
            key: group.as_str().to_string(),
            count,
        })
        .collect())
}

/// Build the one coverage-report Module from the Service's unified deep read
/// model (#306/#312). The five groups partition the same row set; collecting
/// them here means the summary, the paged drilldown and the CSV export all
/// derive from this single Module instead of each re-assembling its own DTO.
/// When a scan owns the scanner the Service returns no rows (the panel shows
/// its Busy line); otherwise one read feeds all three views from the same row
/// set.
fn coverage_report(s: &Service) -> Result<CoverageReport, String> {
    let rows = s.unindexed_rows_all().map_err(|e| e.to_string())?;
    Ok(CoverageReport::new(rows))
}

/// A limit at or above this asks for every row of a group (the export path in
/// failures.ts uses Number.MAX_SAFE_INTEGER); a smaller one is a drilldown
/// page. Both go through the same Module: export uses its unpaged view, the
/// drilldown its paged one, so the two sets can never drift.
const UNINDEXED_EXPORT_ALL: usize = 1_000_000_000;

/// Project one row of the coverage-report Module to its IPC DTO. The source
/// marker is read from the single UnindexedSource enum, never re-guessed from
/// the group or extension (#299/#306).
fn unindexed_file_out(f: rstxt_core::UnindexedFile) -> UnindexedFileOut {
    let name = std::path::Path::new(&f.path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| f.path.clone());
    UnindexedFileOut {
        name,
        path: f.path,
        ext: f.ext,
        group: f.group.as_str().to_string(),
        size: f.size,
        mtime: f.mtime,
        reason: f.reason.map(str::to_string),
        detail: f.detail,
        failed_at: f.failed_at,
        seen_at: f.seen_at,
        source: f.source.as_str().to_string(),
    }
}

/// One window of the files behind a clicked panel group (#129), or every row
/// when the caller asks for the export set. Both are views of the same Module:
/// the caller pages without a second source of truth, and the CSV written by
/// the UI is exactly the export view of this same row set.
#[tauri::command]
pub fn unindexed_files(
    state: State<'_, AppState>,
    group: String,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<Vec<UnindexedFileOut>, String> {
    let parsed = rstxt_core::UnindexedGroup::from_key(&group)
        .ok_or_else(|| format!("unknown unindexed group: {group}"))?;
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Ok(Vec::new());
    };
    let report = coverage_report(s)?;
    let limit = limit.unwrap_or(UNSUPPORTED_PAGE_LIMIT);
    let rows = if limit >= UNINDEXED_EXPORT_ALL {
        report.export_rows(parsed)
    } else {
        report.page(parsed, offset.unwrap_or(0), limit)
    };
    Ok(rows.into_iter().map(unindexed_file_out).collect())
}

#[tauri::command]
pub fn data_dir(state: State<'_, AppState>) -> Result<String, String> {
    // the session's active dir (set at setup), not a fresh chain resolution:
    // after a relocation the running app still works against the old dir
    // until the restart, and the UI must show what is actually in use.
    let dir = state.config_path.parent().ok_or("config has no parent")?;
    Ok(dir.display().to_string())
}

/// #272: ceiling for what one export may write. The string has already crossed
/// IPC when this runs — the guard bounds the file on disk, not the transfer.
const EXPORT_MAX_BYTES: usize = 64 * 1024 * 1024;

/// Fail a CSV export before anything is written. Split from the write so the
/// guards are testable without allocating a 64 MiB payload.
fn validate_export(data_dir: &std::path::Path, target: &std::path::Path, bytes: usize) -> Result<(), String> {
    // meta.db is never an export target, whatever extension the caller typed.
    if is_within(target, &data_dir.join("meta.db")) {
        return Err("export_reserved_path".into());
    }
    if !target
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
    {
        return Err("export_not_csv".into());
    }
    if bytes > EXPORT_MAX_BYTES {
        return Err("export_too_large".into());
    }
    if target
        .parent()
        .is_none_or(|p| p.as_os_str().is_empty() || !p.is_dir())
    {
        return Err("export_parent_missing".into());
    }
    // The app's own index directory must never grow stray files.
    if is_within(target, &data_dir.join("index")) {
        return Err("export_reserved_path".into());
    }
    Ok(())
}

/// Resolve a path for identity comparison by canonicalizing its PARENT only —
/// never the target itself (#291). An existing target can be a symlink pointing
/// out of the reserved dir; canonicalizing it would hide the real write location,
/// which stays at the original spelling. Parent-only still folds symlink /
/// junction aliases the reserved dir itself may have.
fn canonical_for_compare(path: &std::path::Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => parent
            .canonicalize()
            .map(|p| p.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

/// Reserved-dir test reusing the #275 path-identity layer (rootset folds
/// Windows case and strips the verbatim prefix) instead of a second prefix
/// implementation.
fn is_within(path: &std::path::Path, base: &std::path::Path) -> bool {
    let target = canonical_for_compare(path);
    rstxt_core::rootset::spellings(base)
        .iter()
        .any(|spelling| rstxt_core::rootset::under(&target, spelling))
}

/// Write beside the target, then atomically replace it — the Windows
/// MoveFileExW path in rstxt_core::paths::replace_file. A failed write or
/// replace leaves no temp file behind.
fn write_export_atomic(target: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp = target.with_file_name(format!("{name}.{}.{nonce}.tmp", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = rstxt_core::paths::replace_file(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn export_csv_to(data_dir: &std::path::Path, path: &str, content: &str) -> Result<(), String> {
    let target = std::path::Path::new(path);
    validate_export(data_dir, target, content.len())?;
    write_export_atomic(target, content.as_bytes()).map_err(|e| format!("export_write: {e}"))
}

/// #272: write a user-chosen CSV export. It touches only the caller-supplied
/// path — the backend cannot verify that the UI got it from the save dialog,
/// so the guards above (not that assumption) are the boundary.
#[tauri::command]
pub fn export_csv(
    state: State<'_, AppState>,
    path: String,
    content: String,
) -> Result<(), String> {
    let data_dir = state.config_path.parent().ok_or("config has no parent")?;
    export_csv_to(data_dir, &path, &content)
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

// ---- unlock (#130) ----

/// One unlock attempt's result. `indexed` is what the UI keys on (refresh the
/// panel, the file is searchable now); `outcome` carries the scanner's raw
/// verdict for the other cases.
#[derive(Debug, Clone, Serialize)]
pub struct UnlockOut {
    pub indexed: bool,
    /// `indexed` | `failed` | `ignored` | `removed` | `unsupported` |
    /// `unchanged` | `unchanged_failed`.
    pub outcome: String,
}

/// Unlock one encrypted file with a password and re-index it (#130). The
/// password lives in process memory for the duration of this call — it is
/// never written to config, meta.db or the index.
///
/// Error strings the frontend maps to zh/en: `wrong_password` (dedicated
/// semantic — keep the file's 加密 state), `scan_in_progress`, plus the raw
/// service error text for internal failures.
#[tauri::command]
pub fn unlock_file(
    state: State<'_, AppState>,
    path: String,
    password: String,
) -> Result<UnlockOut, String> {
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Err("service_unavailable".into());
    };
    match s.unlock_file(std::path::Path::new(&path), &password) {
        Ok(outcome) => {
            let name = match outcome {
                UpdateOutcome::Indexed => "indexed",
                UpdateOutcome::Unchanged => "unchanged",
                UpdateOutcome::UnchangedFailed => "unchanged_failed",
                UpdateOutcome::Removed => "removed",
                UpdateOutcome::Ignored => "ignored",
                UpdateOutcome::Unsupported => "unsupported",
                UpdateOutcome::Failed => "failed",
            };
            Ok(UnlockOut {
                indexed: matches!(outcome, UpdateOutcome::Indexed),
                outcome: name.into(),
            })
        }
        Err(e) => Err(match e {
            UnlockError::Busy => "scan_in_progress".into(),
            UnlockError::WrongPassword => "wrong_password".into(),
            UnlockError::Service(se) => se.to_string(),
        }),
    }
}

// ---- reparse group (#173) ----

/// #173: the one-line result of re-parsing a whole 未索引文件 group. Counts
/// come straight from the service's `UpdateOutcome` buckets.
#[derive(Debug, Clone, Serialize)]
pub struct ReparseGroupOut {
    pub indexed: usize,
    pub still_failed: usize,
    pub gone: usize,
}

/// #173: force-re-extract every file in the `parse` group (across all pages)
/// with one index commit, then let the panel refresh itself. Only `parse` is
/// actionable — `encrypted` has its own unlock button, and the coverage-ledger
/// groups (archive/image/other) are rejected at `admit` time as `Unsupported`,
/// so a forced re-extract there would be a guaranteed no-op.
///
/// `async` (票 #55): a sync command body runs on the UI thread, and a whole
/// group of files is far too much work to freeze the window for. Errors the
/// frontend maps to zh/en: `scan_in_progress` (explicit Busy, never a silent
/// empty list), `service_unavailable`, `reparse_group_not_parse`, plus the raw
/// service error text for internal failures.
#[tauri::command]
pub async fn reparse_group(
    state: State<'_, AppState>,
    group: String,
) -> Result<ReparseGroupOut, String> {
    let parsed = rstxt_core::UnindexedGroup::from_key(&group)
        .ok_or_else(|| format!("unknown unindexed group: {group}"))?;
    if parsed != rstxt_core::UnindexedGroup::Parse {
        return Err("reparse_group_not_parse".into());
    }
    let slot = state.service.lock().map_err(|_| "service lock poisoned")?;
    let Some(s) = slot.as_ref() else {
        return Err("service_unavailable".into());
    };
    match s.reparse_group(parsed) {
        Ok(c) => Ok(ReparseGroupOut {
            indexed: c.indexed,
            still_failed: c.still_failed,
            gone: c.gone,
        }),
        Err(e) => Err(match e {
            ReparseError::Busy => "scan_in_progress".into(),
            ReparseError::Service(se) => se.to_string(),
        }),
    }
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
    fn unindexed_projection_reads_the_single_source_enum() {
        fn row(source: UnindexedSource) -> rstxt_core::UnindexedFile {
            rstxt_core::UnindexedFile {
                path: "/dir/x.pdf".into(),
                ext: "pdf".into(),
                size: 1,
                mtime: 2,
                group: rstxt_core::UnindexedGroup::Image,
                reason: None,
                detail: None,
                failed_at: None,
                seen_at: None,
                source,
            }
        }
        for (source, want) in [
            (UnindexedSource::Failed, "failed"),
            (UnindexedSource::Coverage, "coverage"),
            (UnindexedSource::NoTextLayer, "no_text_layer"),
        ] {
            let out = unindexed_file_out(row(source));
            assert_eq!(out.source, want, "one enum drives the IPC marker");
            assert_eq!(out.group, "image");
            assert_eq!(out.name, "x.pdf");
        }
    }

    #[test]
    fn dto_maps_the_executed_consequence_plan() {
        // #304: the IPC result carries the ordered effects and their ADR
        // sources from the one rule table — the front-end must not re-derive
        // either from the form values.
        let old = Config::default();
        let new = Config {
            hotkey: "CommandOrControl+K".into(),
            language: config::Language::En,
            local_index_roots: vec![PathBuf::from("/data")],
            ..Default::default()
        };
        let plan = ConfigTransition::classify(&old, &new, SaveCommand::ConfigSet);
        let out = ConsequencePlanOut::from_plan(&plan);
        assert_eq!(
            out.effects.iter().map(|s| s.effect.as_str()).collect::<Vec<_>>(),
            vec![
                "hotkey_rebind",
                "context_menu",
                "save",
                "tray_relabel",
                "local_index_restart_prompt",
            ],
            "wire names and order come from the executed plan"
        );
        assert_eq!(out.effects[0].source, "ADR-0005 §6");
        assert_eq!(out.effects[1].source, "config diff");

        let relocate = ConfigTransition::classify(&old, &new, SaveCommand::RelocateStorage);
        let out = ConsequencePlanOut::from_plan(&relocate);
        assert_eq!(out.effects.len(), 1);
        assert_eq!(out.effects[0].effect, "app_restart");
        assert_eq!(out.effects[0].source, "ADR-0002");
    }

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
        let st = StatusOut::new(&ServiceStatus::Scanning(p), 3, (5, 2));
        assert_eq!(st.state, "scanning");
        assert!(st.progress.is_some());
        assert_eq!(
            StatusOut::new(&ServiceStatus::Watching, 0, (0, 0)).state,
            "watching"
        );
        // 票 #99: watcher switched off — a distinct state instead of claiming
        // 监控中 / "Watching" while events go unheeded.
        assert_eq!(
            StatusOut::new(&ServiceStatus::WatchingOff, 0, (0, 0)).state,
            "watchingOff"
        );
        assert_eq!(StatusOut::new(&ServiceStatus::Idle, 0, (0, 0)).state, "idle");
        // The failure count rides along with the status snapshot (票 #41), and it
        // must not depend on whether a scan is running.
        assert_eq!(st.failed_total, 3);
        assert_eq!(
            StatusOut::new(&ServiceStatus::Idle, 7, (0, 0)).failed_total,
            7,
            "idle state still reports failures"
        );
        // 票 #98: coverage rides along on its own fields — never folded into
        // `failed_total`, and reported even when nothing failed.
        assert_eq!(st.unsupported_total, 5);
        assert_eq!(st.unsupported_exts, 2);
        let covered = StatusOut::new(&ServiceStatus::Idle, 0, (9, 4));
        assert_eq!(covered.failed_total, 0);
        assert_eq!(covered.unsupported_total, 9);
        assert_eq!(covered.unsupported_exts, 4);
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
    fn scan_relevant_ignores_ui_only_fields() {
        let a = Config::default();
        let b = Config {
            theme: rstxt_service::config::Theme::Dark,
            language: rstxt_service::config::Language::En,
            hotkey: "Cmd+K".into(),
            ..Default::default()
        };
        assert!(
            a.scan_relevant_eq(&b),
            "UI fields must not restart service"
        );

        let b = Config {
            include_roots: vec![PathBuf::from("/x")],
            ..b
        };
        assert!(
            !a.scan_relevant_eq(&b),
            "roots change must restart"
        );

        let b = Config {
            scan_interval: rstxt_service::config::ScanInterval::TwoHours,
            ..Default::default()
        };
        assert!(
            !a.scan_relevant_eq(&b),
            "interval change restarts scheduler"
        );
    }

    /// 票 #99: the watcher toggle must **not** ride the scan-relevant restart —
    /// `config_set` flips it in place via `Service::set_watching`; only then is
    /// the change near-instant and independent of a running scan.
    #[test]
    fn watch_toggle_is_not_scan_relevant() {
        let a = Config::default();
        let b = Config {
            watch_enabled: false,
            ..Default::default()
        };
        assert!(
            a.scan_relevant_eq(&b),
            "the watcher toggle flips in place, not through a restart"
        );
    }

    /// 票 #123: 右键开关是纯 UI 偏好，切换不得触发服务重启（与 watch_enabled
    /// 一样被 scan_relevant 显式排除）。
    #[test]
    fn context_menu_toggle_is_not_scan_relevant() {
        let a = Config::default();
        let b = Config {
            context_menu: !a.context_menu,
            ..Default::default()
        };
        assert!(
            a.scan_relevant_eq(&b),
            "context_menu must not restart the service"
        );
    }

    // ---- #250: local_index_roots save semantics on the IPC wire ----
    //
    // `Config` carries a container-level `#[serde(default)]`, so deserializing a
    // payload that omits `local_index_roots` yields the same empty Vec as an
    // explicit `[]`. Only the raw JSON keeps the two states distinct. Both
    // frontend save paths (plain 保存设置 and 改存储路径前保存) call the same
    // `configSet(next)`, so both must survive this seam with the field intact.

    fn local_roots_config(tag: &str) -> (std::path::PathBuf, Config) {
        let path = scratch(tag).join("config.toml");
        let cfg = Config {
            include_roots: vec![
                PathBuf::from("/data/docs"),
                PathBuf::from("/data/private"),
            ],
            local_index_roots: vec![PathBuf::from("/data/private")],
            ..Default::default()
        };
        config::save(&cfg, &path).unwrap();
        (path, cfg)
    }

    #[test]
    fn normal_save_without_local_index_roots_keeps_the_old_list() {
        let (path, _old) = local_roots_config("cfg250-normal");
        let old = config::load(&path).unwrap();
        let mut payload = serde_json::to_value(&old).unwrap();
        payload
            .as_object_mut()
            .unwrap()
            .remove("local_index_roots");
        assert!(payload.get("local_index_roots").is_none());

        let next = config_from_payload(&payload, &old).unwrap();
        config::save(&next, &path).unwrap();
        assert_eq!(
            config::load(&path).unwrap().local_index_roots,
            vec![PathBuf::from("/data/private")],
            "a missing field must not clear the in-place library"
        );
    }

    #[test]
    fn save_before_relocate_with_explicit_empty_clears_the_old_list() {
        let (path, _old) = local_roots_config("cfg250-relocate");
        let old = config::load(&path).unwrap();
        let mut payload = serde_json::to_value(&old).unwrap();
        payload["local_index_roots"] = serde_json::json!([]);

        let next = config_from_payload(&payload, &old).unwrap();
        config::save(&next, &path).unwrap();
        assert!(
            config::load(&path).unwrap().local_index_roots.is_empty(),
            "an explicit [] must really clear the list"
        );
    }

    #[test]
    fn explicit_local_index_roots_round_trip_the_same_list() {
        let (path, _old) = local_roots_config("cfg250-explicit");
        let old = config::load(&path).unwrap();
        let mut payload = serde_json::to_value(&old).unwrap();
        payload["local_index_roots"] = serde_json::json!(["/data/docs", "/data/private"]);

        let next = config_from_payload(&payload, &old).unwrap();
        config::save(&next, &path).unwrap();
        assert_eq!(
            config::load(&path).unwrap().local_index_roots,
            vec![PathBuf::from("/data/docs"), PathBuf::from("/data/private")]
        );
    }

    #[test]
    fn plugin_settings_keep_when_absent_and_clear_when_explicit_empty() {
        let path = scratch("cfg319-plugins").join("config.toml");
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "plugins": {"ocr": {"enabled": true, "lang": "chi_sim"}}
        }))
        .unwrap();
        config::save(&cfg, &path).unwrap();
        let old = config::load(&path).unwrap();
        assert!(old.plugins["ocr"].enabled);
        assert_eq!(old.plugins["ocr"].options["lang"], "chi_sim");

        // Older front-end omits plugins → keep what is on disk.
        let mut payload = serde_json::to_value(&old).unwrap();
        payload.as_object_mut().unwrap().remove("plugins");
        let kept = config_from_payload(&payload, &old).unwrap();
        assert_eq!(kept.plugins, old.plugins);

        // Explicit empty object → a real clear.
        let mut payload = serde_json::to_value(&old).unwrap();
        payload["plugins"] = serde_json::json!({});
        let cleared = config_from_payload(&payload, &old).unwrap();
        assert!(cleared.plugins.is_empty());

        // Flat option keys round-trip through the wire payload.
        let mut payload = serde_json::to_value(&old).unwrap();
        payload["plugins"] = serde_json::json!({
            "ocr": {"enabled": false, "lang": "eng"}
        });
        let edited = config_from_payload(&payload, &old).unwrap();
        assert!(!edited.plugins["ocr"].enabled);
        assert_eq!(edited.plugins["ocr"].options["lang"], "eng");
    }

    #[test]
    fn local_index_roots_stays_out_of_scan_relevant() {
        let a = Config::default();
        let b = Config {
            local_index_roots: vec![PathBuf::from("/private")],
            ..Default::default()
        };
        assert!(
            a.scan_relevant_eq(&b),
            "#250: switching libraries needs an explicit restart, not a silent service swap"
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
    /// A unique scratch directory for real files on disk (never `~/.rstxt/`).
    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rstxt-preview89-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A real temp index holding `files` (path → body); together with
    /// [`scratch`] the tests run the same disk + `get_stored_content` chain
    /// the IPC command runs. Never touches the real `~/.rstxt/`.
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
                        failed_at: None,
                        no_text_layer: false,
                    },
                    body,
                )
                .unwrap();
        }
        indexer.commit().unwrap();
        reader.reload().unwrap();
        reader
    }

    // ---- table preview wiring (票 #90; seam + contract tests in core) ----
    //
    // The source / budget / window / fallback contract is now owned and
    // tested in `rstxt_core::preview`. These two keep the real
    // `rstxt-parsers` wiring honest: the wire adapter must still hand the
    // seam a quote-aware CSV splitter and a real workbook reparse.

    fn table_grid(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter()
            .map(|row| row.iter().map(|s| s.to_string()).collect())
            .collect()
    }

    #[test]
    fn csv_table_window_splits_quoted_delimiters_from_disk() {
        let dir = scratch("table-csv");
        let path = dir.join("名单.csv");
        std::fs::write(&path, "姓名,备注\n张三,\"负责,索引\"\n李四,\"两\n行\"\n").unwrap();
        let p = path.to_string_lossy().to_string();
        let set = reader_set(preview_reader("table-csv-index", &[]), vec![]);

        let out = table_preview_of(&set, &p, None);
        assert_eq!(out.source, PreviewSource::Disk);
        assert_eq!(out.reason, None);
        assert!(out.eof, "three rows fit in one window");
        assert_eq!(out.next_offset, None);
        assert_eq!(
            out.rows,
            table_grid(&[
                &["姓名", "备注"],
                &["张三", "负责,索引"],
                &["李四", "两\n行"],
            ])
        );
    }

    #[test]
    fn xlsx_table_window_reparses_the_container_from_disk() {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/corpus/office/xlsx/cjk_rows10.xlsx");
        let p = fixture.to_string_lossy().to_string();
        let set = reader_set(preview_reader("table-xlsx-index", &[]), vec![]);

        let out = table_preview_of(&set, &p, None);
        assert_eq!(out.source, PreviewSource::Extract, "container reparsed from disk");
        assert_eq!(out.reason, None);
        assert!(out.eof, "11 rows fit in one window");
        assert_eq!(out.rows.len(), 11);
        assert_eq!(out.rows[0], ["编号", "姓名", "部门", "备注"]);
        assert_eq!(out.rows[1][1], "张伟");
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

    // 模糊模式没有片段候选（GLOSSARY.md「摘要」+ #29 Q7）: empty = popup stays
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
    // cannot feed each other (GLOSSARY.md), but they must agree on *which*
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

    // ---- #201 stage 2 / #232: LibrarySet routing + cross-library search DTO ----

    fn reader_set(
        main: tantivy::IndexReader,
        locals: Vec<(&str, tantivy::IndexReader)>,
    ) -> LibrarySet {
        let parts = locals.into_iter().map(|(root, reader)| {
            (PathBuf::from(root), Ok::<_, LocalOpenError<String>>(reader))
        });
        LibrarySet::from_parts(main, parts, false).unwrap()
    }

    #[test]
    fn reader_set_routes_preview_by_path_and_degrades_to_main() {
        // The same path is in both libraries with a different body: whichever
        // library `reader_for` picks is the one preview returns text from.
        let shared = "/private/shared.txt";
        let main = preview_reader("route-main", &[(shared, "正文来自主库"), ("/public/a.txt", "公共文本")]);
        let local = preview_reader("route-local", &[(shared, "正文来自就地库")]);
        let set = reader_set(main.clone(), vec![("/private", local.clone())]);

        let chosen = set.reader_for(shared);
        let out = preview_of(chosen, shared, None);
        assert!(
            out.text.as_deref().unwrap_or("").contains("正文来自就地库"),
            "a path under the in-place root must resolve to the local reader"
        );
        let public = preview_of(set.reader_for("/public/a.txt"), "/public/a.txt", None);
        assert_eq!(public.text.as_deref(), Some("公共文本"));

        // No in-place libraries: every path falls back to the main reader and
        // the fan-out set is exactly one reader (byte-identical behavior).
        let single = reader_set(main.clone(), vec![]);
        assert_eq!(single.all().len(), 1);
        let out = preview_of(single.reader_for(shared), shared, None);
        assert_eq!(out.text.as_deref(), Some("正文来自主库"));
        assert_eq!(set.all().len(), 2, "search fans out to main + local");
    }

    #[test]
    fn library_set_preview_does_not_fall_back_when_the_owner_has_no_body() {
        // #232 shared contract: the owning in-place library is consulted only.
        // Main holds a body for the same path; it must not leak into preview.
        let shared = "/private/secret.pdf";
        let main = preview_reader("owner-main", &[(shared, "MAIN 不应出现")]);
        let local = preview_reader("owner-local", &[]);
        let set = reader_set(main, vec![("/private", local)]);
        let out: PreviewOut = set.preview_of(shared, None).into();
        assert_eq!(out.source, PreviewSource::Extract);
        assert!(out.text.is_none(), "no body in the owning library stays empty");
        assert!(out.eof && out.next_offset.is_none());
    }

    #[test]
    fn table_preview_uses_the_same_owner_routing_as_text() {
        // #305/#311: ownership must cover table preview too. The path is a
        // missing workbook, so the shared seam serves the owning library's
        // stored body as a snapshot; main's body must not leak through.
        let shared = "/private/secret.xlsx";
        // A workbook's stored body is tab-joined, so the snapshot window
        // splits on tabs (ADR-0004's table format for containers).
        let main = preview_reader("table-owner-main", &[(shared, "MAIN\t不应出现\n")]);
        let local = preview_reader("table-owner-local", &[(shared, "本地\t正文\n")]);
        let set = reader_set(main, vec![("/private", local)]);

        let out: TablePreviewOut = set.preview_table_of(&ParserTableWindow, shared, None).into();
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::Unreadable));
        assert_eq!(out.rows, table_grid(&[&["本地", "正文"]]));
    }

    #[cfg(windows)]
    #[test]
    fn reader_set_routes_windows_paths_case_insensitively() {
        // The in-place root and the indexed Hit.path are configured apart; a
        // case drift must not send the preview to the main library. Index the
        // doc under the exact `shared` spelling so preview can find it, and
        // route on that same case-drifted path.
        let shared = r"d:\private\a.txt";
        let main = preview_reader("ci-main", &[(shared, "正文来自主库")]);
        let local = preview_reader("ci-local", &[(shared, "正文来自就地库")]);
        let set = reader_set(main, vec![(r"D:\Private", local)]);

        let out = preview_of(set.reader_for(shared), shared, None);
        assert!(
            out.text.as_deref().unwrap_or("").contains("正文来自就地库"),
            "a case-drifted path must still resolve to the in-place reader"
        );

        // A path spelled exactly like the root keeps the same behaviour.
        let exact = r"D:\Private\a.txt";
        let out = preview_of(set.reader_for(exact), shared, None);
        assert!(
            out.text.as_deref().unwrap_or("").contains("正文来自就地库"),
            "an exact-case path must resolve to the in-place reader"
        );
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

    // ---- failure CSV export (#272) ----

    fn export_scratch(tag: &str) -> (PathBuf, PathBuf) {
        let root = scratch(tag);
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        (root, data)
    }

    #[test]
    fn export_writes_exact_bytes_and_replaces_an_existing_file() {
        let (root, data) = export_scratch("export-write");
        let target = root.join("清单.csv");
        std::fs::write(&target, "old").unwrap();
        let body = "﻿路径
甲";
        export_csv_to(&data, target.to_str().unwrap(), body).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), body.as_bytes());
    }

    #[test]
    fn export_rejects_non_csv_case_insensitively_but_allows_uppercase() {
        let (root, data) = export_scratch("export-ext");
        let txt = root.join("清单.txt");
        assert_eq!(
            export_csv_to(&data, txt.to_str().unwrap(), "x"),
            Err("export_not_csv".to_string())
        );
        let upper = root.join("清单.CSV");
        export_csv_to(&data, upper.to_str().unwrap(), "x").unwrap();
        assert!(upper.is_file(), "extension check is case-insensitive");
    }

    #[test]
    fn export_refuses_oversized_payloads_without_touching_disk() {
        let (root, data) = export_scratch("export-size");
        let target = root.join("大.csv");
        assert_eq!(
            validate_export(&data, &target, EXPORT_MAX_BYTES + 1),
            Err("export_too_large".to_string())
        );
        assert!(validate_export(&data, &target, EXPORT_MAX_BYTES).is_ok());
        assert!(!target.exists(), "a rejected export writes nothing");
    }

    #[test]
    fn export_refuses_the_index_directory_and_missing_parents() {
        let (root, data) = export_scratch("export-guard");
        let index = data.join("index");
        std::fs::create_dir_all(&index).unwrap();
        let inside = index.join("x.csv");
        assert_eq!(
            export_csv_to(&data, inside.to_str().unwrap(), "x"),
            Err("export_reserved_path".to_string())
        );
        let ghost = root.join("ghost").join("x.csv");
        assert_eq!(
            export_csv_to(&data, ghost.to_str().unwrap(), "x"),
            Err("export_parent_missing".to_string())
        );
    }

    #[test]
    fn export_never_targets_meta_db() {
        let (_root, data) = export_scratch("export-db");
        let db = data.join("meta.db");
        assert_eq!(
            export_csv_to(&data, db.to_str().unwrap(), "x"),
            Err("export_reserved_path".to_string())
        );
    }

    /// A user-chosen path can reach the index dir through an alias (symlink
    /// here, junction / verbatim spelling on Windows). The guard compares the
    /// resolved parent, not just the literal string.
    #[cfg(unix)]
    #[test]
    fn export_reserved_guard_survives_a_symlinked_parent_alias() {
        let (root, data) = export_scratch("export-alias");
        std::fs::create_dir_all(data.join("index")).unwrap();
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&data, &alias).unwrap();
        let target = alias.join("index").join("x.csv");
        assert_eq!(
            export_csv_to(&data, target.to_str().unwrap(), "x"),
            Err("export_reserved_path".to_string())
        );
    }

    /// #291: an existing symlink inside index/ pointing outside must not make the
    /// guard think the write lands outside — the temp file and the final replace
    /// both happen at the original (reserved) path.
    #[cfg(unix)]
    #[test]
    fn export_rejects_a_symlink_inside_index_pointing_outside() {
        let (root, data) = export_scratch("export-link-out");
        std::fs::create_dir_all(data.join("index")).unwrap();
        let outside = root.join("outside.csv");
        std::fs::write(&outside, "keep").unwrap();
        let link = data.join("index").join("x.csv");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert_eq!(
            export_csv_to(&data, link.to_str().unwrap(), "pwned"),
            Err("export_reserved_path".to_string())
        );
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep", "outside file untouched");
    }
}
