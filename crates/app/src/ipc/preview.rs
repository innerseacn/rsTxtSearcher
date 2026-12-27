#[cfg(test)]
use rstxt_core::library_set::LibrarySet;
use rstxt_core::preview::{
    preview_table_cached, serves_disk_text, Preview as CorePreview,
    PreviewHint as CorePreviewHint, PreviewReason as CorePreviewReason,
    PreviewSource as CorePreviewSource, TablePreview as CoreTablePreview,
    TableRows, TableWindowParser, WorkbookGrid,
};
use rstxt_core::preview::TablePreviewCache;
use rstxt_core::rootset;
use rstxt_parsers::table::{
    delimited_row_offsets, delimited_rows_window, delimiter_for_ext, workbook_rows_all,
    workbook_rows_window, RowsWindow,
};
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;
use tauri::State;

use super::AppState;

/// #338: text previews and table windows are distinct sessions for the same
/// path, so neither may supersede the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PreviewKind {
    Text,
    Table,
}

/// Bound on retained (path, kind) generation entries so a long session
/// cannot grow the map without limit.
const MAX_PREVIEW_GENERATIONS: usize = 64;

/// #338: per-session generation counters keyed by (path, command kind).
/// A late result is discarded only when a newer request arrived for the same
/// path and mode; unrelated previews keep their own sequence. Path identity
/// uses `rstxt_core::rootset::same`, so spelling variants of the same file
/// share one sequence.
pub(crate) type PreviewGenerations = Mutex<PreviewGenerationMap>;

#[derive(Debug)]
struct PreviewGeneration {
    path: String,
    kind: PreviewKind,
    generation: u64,
}

#[derive(Debug, Default)]
pub(crate) struct PreviewGenerationMap {
    /// Front = oldest insertion; paths compared with rootset::same.
    entries: Vec<PreviewGeneration>,
}

impl PreviewGenerationMap {
    fn next(&mut self, path: &str, kind: PreviewKind) -> u64 {
        let entry = self.entries.iter_mut().find(|e| {
            e.kind == kind && rootset::same(Path::new(&e.path), Path::new(path))
        });
        if let Some(entry) = entry {
            entry.path = path.to_string();
            entry.generation += 1;
            return entry.generation;
        }
        if self.entries.len() >= MAX_PREVIEW_GENERATIONS {
            self.entries.remove(0);
        }
        self.entries.push(PreviewGeneration {
            path: path.to_string(),
            kind,
            generation: 1,
        });
        1
    }

    fn current(&self, path: &str, kind: PreviewKind, generation: u64) -> bool {
        self.entries.iter().any(|e| {
            e.kind == kind
                && e.generation == generation
                && rootset::same(Path::new(&e.path), Path::new(path))
        })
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

/// Additive preview capability hint (#349), computed by core
/// `preview_hint` from `category_for_path` + `serves_disk_text`. The UI asks
/// for this before the first `preview`/`preview_table` response so its initial
/// `source` (`disk` vs `extract`), table capability and PDF note come from the
/// backend, never from a frontend extension/category guess.
#[derive(Debug, Clone, Serialize)]
pub struct PreviewHintOut {
    /// `Category::as_str()` registry key.
    pub category: String,
    pub can_table: bool,
    /// Whether the text preview reads disk bytes (`true`) or serves the
    /// indexed extraction one shot (`false`).
    pub disk_text: bool,
    pub is_pdf: bool,
}

impl From<CorePreviewHint> for PreviewHintOut {
    fn from(hint: CorePreviewHint) -> Self {
        PreviewHintOut {
            category: hint.category.to_string(),
            can_table: hint.can_table,
            disk_text: hint.disk_text,
            is_pdf: hint.is_pdf,
        }
    }
}

/// Pure-path preview classification hint (#349); no state, no file I/O.
#[tauri::command]
pub fn preview_hint(path: String) -> PreviewHintOut {
    rstxt_core::preview::preview_hint(&path).into()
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
    /// Total bytes of the file on disk; only `source: disk` (#331).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    /// #349 additive hint: whether this path's bytes are the preview text
    /// (core `serves_disk_text`). `false` for container formats including
    /// binary workbooks (`.et`/`.xls`/`.xlsx`); independent of `source`,
    /// which may still be `snapshot` for a disk-text path.
    pub disk_text: bool,
}

#[tauri::command]
pub async fn preview(
    state: State<'_, AppState>,
    path: String,
    offset: Option<u64>,
) -> Result<PreviewOut, String> {
    preview_with_state(&state, path, offset, |reader, path, offset| {
        rstxt_core::preview::preview_of(reader, path, offset)
    })
    .await
}

/// Body of [`preview`], split out so generation gating and the blocking-pool
/// handoff are testable with genuinely concurrent calls (no Tauri `State`).
async fn preview_with_state<F>(
    state: &AppState,
    path: String,
    offset: Option<u64>,
    work: F,
) -> Result<PreviewOut, String>
where
    F: FnOnce(&tantivy::IndexReader, &str, Option<u64>) -> CorePreview + Send + 'static,
{
    let generation = next_preview_generation(state, &path, PreviewKind::Text)?;
    let reader = acquire_preview_reader(state, &path)?;
    let session = path.clone();
    let disk_text = serves_disk_text(&path);
    let core = gated_preview(state, &session, PreviewKind::Text, generation, move || {
        work(&reader, &path, offset)
    })
    .await?;
    Ok(PreviewOut::from_core(core, disk_text))
}

/// #232/#338: path→library ownership is decided in core; the owning library is
/// the *only* one consulted. The readers lock is held only long enough to pick
/// and reload that reader — parsing runs afterwards on the blocking threadpool.
fn acquire_preview_reader(state: &AppState, path: &str) -> Result<tantivy::IndexReader, String> {
    let readers = state.readers.lock().map_err(|_| "reader lock poisoned")?;
    let reader = readers.reader_for(path).clone();
    let _ = reader.reload();
    Ok(reader)
}

fn next_preview_generation(
    state: &AppState,
    path: &str,
    kind: PreviewKind,
) -> Result<u64, String> {
    let mut generations = state
        .preview_generations
        .lock()
        .map_err(|_| "preview generation lock poisoned")?;
    Ok(generations.next(path, kind))
}

fn is_current_generation(
    state: &AppState,
    path: &str,
    kind: PreviewKind,
    generation: u64,
) -> bool {
    state
        .preview_generations
        .lock()
        .map(|generations| generations.current(path, kind, generation))
        .unwrap_or(false)
}

/// Discard a superseded result with an honest error instead of a fabricated
/// `source: disk, text: none, eof: true` preview (which would mislead the UI
/// into rendering 「无法读取文件内容」). Frontend callers ignore this error
/// when their session has been superseded.
const PREVIEW_SUPERSEDED: &str = "preview superseded";

async fn gated_preview<T, F>(
    state: &AppState,
    path: &str,
    kind: PreviewKind,
    generation: u64,
    work: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let core = tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?;
    if !is_current_generation(state, path, kind, generation) {
        return Err(PREVIEW_SUPERSEDED.to_string());
    }
    Ok(core)
}

impl PreviewOut {
    fn from_core(core: CorePreview, disk_text: bool) -> Self {
        PreviewOut {
            text: core.text,
            next_offset: core.next_offset,
            eof: core.eof,
            source: core.source.into(),
            reason: core.reason.map(Into::into),
            total_bytes: core.total_bytes,
            disk_text,
        }
    }
}

/// Body of [`preview`] for one reader, split out so the chunk/fallback contract
/// is testable without a Tauri `State` (票 #65/#70 pattern; ADR-0004).
/// The pipeline + routing live in `rstxt_core`; this is the wire-shape adapter
/// only: the UI DTO has no `path` field.
#[cfg(test)]
fn preview_of(reader: &tantivy::IndexReader, path: &str, offset: Option<u64>) -> PreviewOut {
    PreviewOut::from_core(rstxt_core::preview::preview_of(reader, path, offset), serves_disk_text(path))
}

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
    /// Total row count when known (cached session / row index); absent on
    /// budget fallback (#331).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_rows: Option<usize>,
    /// #349 additive hint from core `serves_disk_text` (see `PreviewOut`).
    pub disk_text: bool,
}

impl TablePreviewOut {
    fn from_core(core: CoreTablePreview, disk_text: bool) -> Self {
        TablePreviewOut {
            rows: core.rows,
            next_offset: core.next_offset,
            eof: core.eof,
            source: core.source.into(),
            reason: core.reason.map(Into::into),
            total_rows: core.total_rows,
            disk_text,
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

    fn delimited_row_offsets(
        &self,
        text: &str,
        delim: char,
        max_rows: usize,
        max_bytes: usize,
    ) -> Option<Vec<(usize, usize)>> {
        delimited_row_offsets(text, delim, max_rows, max_bytes).ok()
    }

    fn workbook_rows_all(
        &self,
        bytes: &[u8],
        ext: &str,
        timeout: std::time::Duration,
        max_rows: usize,
        max_bytes: usize,
    ) -> WorkbookGrid {
        match workbook_rows_all(bytes, ext, timeout, max_rows, max_bytes) {
            Ok(rows) => WorkbookGrid::Ready(rows),
            Err(rstxt_parsers::ExtractError::TooLarge) => WorkbookGrid::Budget,
            Err(_) => WorkbookGrid::Failed,
        }
    }
}

#[tauri::command]
pub async fn preview_table(
    state: State<'_, AppState>,
    path: String,
    offset: Option<u64>,
) -> Result<TablePreviewOut, String> {
    preview_table_with_state(&state, path, offset, |parser, reader, path, offset, cache| {
        preview_table_cached(parser, reader, path, offset, cache)
    })
    .await
}

/// Body of [`preview_table`], split out like [`preview_with_state`] so the
/// generation gate is exercised by concurrent in-flight calls in tests.
async fn preview_table_with_state<F>(
    state: &AppState,
    path: String,
    offset: Option<u64>,
    work: F,
) -> Result<TablePreviewOut, String>
where
    F: FnOnce(
            &ParserTableWindow,
            &tantivy::IndexReader,
            &str,
            Option<u64>,
            &TablePreviewCache,
        ) -> CoreTablePreview
        + Send
        + 'static,
{
    let generation = next_preview_generation(state, &path, PreviewKind::Table)?;
    let reader = acquire_preview_reader(state, &path)?;
    let cache = state.preview_cache.clone();
    let session = path.clone();
    let disk_text = serves_disk_text(&path);
    let core = gated_preview(state, &session, PreviewKind::Table, generation, move || {
        work(&ParserTableWindow, &reader, &path, offset, &cache)
    })
    .await?;
    Ok(TablePreviewOut::from_core(core, disk_text))
}

/// Body of [`preview_table`] for one library set, split out like
/// [`preview_of`] so the DTO mapping and the real-parser wiring are testable
/// without a Tauri `State`.
#[cfg(test)]
fn table_preview_of(
    readers: &LibrarySet,
    cache: &TablePreviewCache,
    path: &str,
    offset: Option<u64>,
) -> TablePreviewOut {
    let reader = readers.reader_for(path);
    let _ = reader.reload();
    TablePreviewOut::from_core(
        preview_table_cached(&ParserTableWindow, reader, path, offset, cache),
        serves_disk_text(path),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
use crate::ipc::test_support::{preview_reader, reader_set, scratch, table_grid};

    #[test]
    fn csv_table_window_splits_quoted_delimiters_from_disk() {
        let dir = scratch("table-csv");
        let path = dir.join("名单.csv");
        std::fs::write(&path, "姓名,备注\n张三,\"负责,索引\"\n李四,\"两\n行\"\n").unwrap();
        let p = path.to_string_lossy().to_string();
        let set = reader_set(preview_reader("table-csv-index", &[]), vec![]);

        let out = table_preview_of(&set, &TablePreviewCache::default(), &p, None);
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

        let out = table_preview_of(&set, &TablePreviewCache::default(), &p, None);
        assert_eq!(out.source, PreviewSource::Extract, "container reparsed from disk");
        assert_eq!(out.reason, None);
        assert!(out.eof, "11 rows fit in one window");
        assert_eq!(out.rows.len(), 11);
        assert_eq!(out.rows[0], ["编号", "姓名", "部门", "备注"]);
        assert_eq!(out.rows[1][1], "张伟");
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
        let out = PreviewOut::from_core(set.preview_of(shared, None), serves_disk_text(shared));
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

        let out = TablePreviewOut::from_core(
            set.preview_table_of(&ParserTableWindow, shared, None),
            serves_disk_text(shared),
        );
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
    fn app_state(readers: LibrarySet) -> AppState {
        use std::sync::{Arc, Mutex};
        AppState {
            service: Mutex::new(None),
            restart: Mutex::new(()),
            readers: Mutex::new(readers),
            preview_cache: Arc::new(TablePreviewCache::default()),
            preview_generations: PreviewGenerations::default(),
            config_path: std::env::temp_dir().join("rstxt-preview-state/config.toml"),
        }
    }

    #[test]
    fn optional_total_fields_serialize_only_when_known() {
        use rstxt_core::preview::{TableCacheLimits, TableWindowParser};

        let dir = scratch("total-fields");
        let path = dir.join("note.txt");
        let body = "hello 中文\n";
        std::fs::write(&path, body).unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("total-fields-index", &[]);
        let out = preview_of(&reader, &p, None);
        assert_eq!(out.total_bytes, Some(body.len() as u64));
        assert_eq!(serde_json::to_value(&out).unwrap()["total_bytes"], body.len());

        // extract (container) and snapshot fallbacks omit total_bytes
        let pdf = dir.join("doc.pdf");
        std::fs::write(&pdf, b"%PDF").unwrap();
        let pp = pdf.to_string_lossy().to_string();
        let reader2 = preview_reader("total-fields-extract", &[(&pp, "extracted")]);
        let extract = preview_of(&reader2, &pp, None);
        assert_eq!(extract.source, PreviewSource::Extract);
        assert!(serde_json::to_value(&extract).unwrap().get("total_bytes").is_none());
        let snap = preview_of(&reader2, &dir.join("gone.txt").to_string_lossy(), None);
        assert_eq!(snap.source, PreviewSource::Snapshot);
        assert!(serde_json::to_value(&snap).unwrap().get("total_bytes").is_none());

        // cached delimited window knows total_rows; budget fallback and snapshot do not
        let csv = dir.join("rows.csv");
        std::fs::write(&csv, "a,1\nb,2\n").unwrap();
        let cp = csv.to_string_lossy().to_string();
        let set = reader_set(preview_reader("total-fields-table", &[]), vec![]);
        let cache = TablePreviewCache::default();
        let table = table_preview_of(&set, &cache, &cp, None);
        assert_eq!(table.total_rows, Some(2));
        assert_eq!(serde_json::to_value(&table).unwrap()["total_rows"], 2);

        let tight = TablePreviewCache::new(TableCacheLimits {
            max_index_rows: 1,
            ..Default::default()
        });
        let fallback = table_preview_of(&set, &tight, &cp, None);
        assert_eq!(fallback.total_rows, None);
        assert!(serde_json::to_value(&fallback).unwrap().get("total_rows").is_none());
        let _ = ParserTableWindow.delimiter_for_ext("csv");
    }

    #[test]
    fn preview_hint_and_response_disk_text_follow_core_serves_disk_text() {
        // #349: the UI asks preview_hint before the first response, and the
        // response echoes the same core disk_text classification as an additive
        // field. .et/.xls/.xlsx are sheet containers -> extract, csv/tsv -> disk.
        let cases = [
            ("a.et", "sheet", true, false),
            ("a.xls", "sheet", true, false),
            ("a.xlsx", "sheet", true, false),
            ("a.csv", "sheet", true, true),
            ("a.tsv", "sheet", true, true),
            ("a.pdf", "pdf", false, false),
            ("a.docx", "word", false, false),
            ("a.txt", "text", false, true),
        ];
        let dir = scratch("hint-wire");
        for (name, category, can_table, disk_text) in cases {
            let path = dir.join(name);
            std::fs::write(&path, "磁盘正文\n").unwrap();
            let p = path.to_string_lossy().to_string();
            let hint = preview_hint(p.clone());
            assert_eq!(hint.category, category, "{name}");
            assert_eq!(hint.can_table, can_table, "{name}");
            assert_eq!(hint.disk_text, disk_text, "{name}");
            assert_eq!(hint.is_pdf, name == "a.pdf", "{name}");
            assert_eq!(serde_json::to_value(&hint).unwrap()["disk_text"], disk_text, "{name}");

            let reader = preview_reader("hint-wire-index", &[(&p, "抽取正文\n")]);
            let out = preview_of(&reader, &p, None);
            assert_eq!(out.disk_text, disk_text, "{name}");
            assert_eq!(serde_json::to_value(&out).unwrap()["disk_text"], disk_text, "{name}");
        }
        // The additive field also agrees on the table-preview wire DTO.
        let csv = dir.join("a.csv");
        let cp = csv.to_string_lossy().to_string();
        let set = reader_set(preview_reader("hint-wire-table", &[]), vec![]);
        let table = table_preview_of(&set, &TablePreviewCache::default(), &cp, None);
        assert!(table.disk_text);
        assert_eq!(serde_json::to_value(&table).unwrap()["disk_text"], true);
        let et = dir.join("a.et");
        let ep = et.to_string_lossy().to_string();
        let et_table = table_preview_of(&set, &TablePreviewCache::default(), &ep, None);
        assert!(!et_table.disk_text);
    }

    #[test]
    fn cached_table_windows_hit_real_parsers_once() {
        let dir = scratch("app-cache");
        let csv = dir.join("many.csv");
        let n = 1200usize;
        std::fs::write(&csv, (0..n).map(|i| format!("r{i},v{i}\n")).collect::<String>()).unwrap();
        let p = csv.to_string_lossy().to_string();
        let set = reader_set(preview_reader("app-cache-index", &[]), vec![]);
        let cache = TablePreviewCache::default();

        let first = table_preview_of(&set, &cache, &p, None);
        assert_eq!(first.total_rows, Some(n));
        assert_eq!(first.rows.len(), 500);
        for w in 1..3 {
            let out = table_preview_of(&set, &cache, &p, Some((w * 500) as u64));
            assert_eq!(out.rows[0][0], format!("r{}", w * 500));
            assert_eq!(out.total_rows, Some(n));
        }
        let stats = cache.stats();
        assert_eq!(stats.full_loads, 1, "csv read and indexed once");
        assert_eq!(stats.session_hits, 2, "first window built the index; 2 later windows hit it");

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/corpus/office/xlsx/cjk_rows10.xlsx");
        let xp = fixture.to_string_lossy().to_string();
        let xcache = TablePreviewCache::default();
        let out1 = table_preview_of(&set, &xcache, &xp, None);
        let out2 = table_preview_of(&set, &xcache, &xp, None);
        assert_eq!(out1.rows, out2.rows);
        assert_eq!(out1.total_rows, Some(11));
        assert_eq!(xcache.stats().full_loads, 1, "xlsx parsed once");
        assert_eq!(xcache.stats().session_hits, 1);
    }

    #[test]
    fn preview_generation_discards_superseded_results_and_reader_lock_is_released() {
        use std::sync::mpsc;
        use std::time::Duration;

        use std::sync::Arc;

        let set = reader_set(preview_reader("gen-index", &[]), vec![]);
        let state = Arc::new(app_state(set));
        let g1 = next_preview_generation(&state, "/any.txt", PreviewKind::Text).unwrap();
        assert!(is_current_generation(&state, "/any.txt", PreviewKind::Text, g1));
        let g2 = next_preview_generation(&state, "/any.txt", PreviewKind::Text).unwrap();
        assert!(
            !is_current_generation(&state, "/any.txt", PreviewKind::Text, g1),
            "older request in the same session is superseded"
        );
        assert!(is_current_generation(&state, "/any.txt", PreviewKind::Text, g2));
        assert!(
            !is_current_generation(&state, "/any.txt", PreviewKind::Table, g2),
            "table windows have their own generation sequence"
        );

        let reader = acquire_preview_reader(&state, "/any.txt").unwrap();
        assert!(state.readers.try_lock().is_ok(), "readers lock is released before parsing");
        let _ = reader;

        // Two real preview command bodies in flight on the blocking pool: the
        // old one is held until the new generation finishes, so its result is
        // genuinely late and must be discarded with an honest error (never a
        // fabricated disk EOF).
        let (old_started_tx, old_started_rx) = mpsc::channel();
        let (release_old_tx, release_old_rx) = mpsc::channel();
        let s = state.clone();
        let old = tauri::async_runtime::spawn(async move {
            preview_with_state(&s, "/any.txt".to_string(), None, move |_, _, _| {
                let _ = old_started_tx.send(());
                let _ = release_old_rx.recv();
                CorePreview {
                    text: Some("stale body".into()),
                    next_offset: None,
                    eof: true,
                    source: CorePreviewSource::Disk,
                    reason: None,
                    total_bytes: Some(10),
                }
            })
            .await
        });
        old_started_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("old preview is genuinely in flight");

        let s = state.clone();
        let fresh = tauri::async_runtime::spawn(async move {
            preview_with_state(&s, "/any.txt".to_string(), None, |_, _, _| CorePreview {
                text: Some("current body".into()),
                next_offset: None,
                eof: true,
                source: CorePreviewSource::Disk,
                reason: None,
                total_bytes: Some(12),
            })
            .await
        });
        let current = tauri::async_runtime::block_on(fresh)
            .expect("join current future")
            .expect("current generation succeeds");
        assert_eq!(current.text.as_deref(), Some("current body"));
        let _ = release_old_tx.send(());
        let discarded = tauri::async_runtime::block_on(old).expect("join superseded future");
        assert_eq!(
            discarded.err().as_deref(),
            Some(PREVIEW_SUPERSEDED),
            "superseded preview is discarded"
        );
        assert!(state.readers.try_lock().is_ok(), "readers lock stays released");
    }

    #[test]
    fn concurrent_table_generations_discard_superseded_windows() {
        use std::sync::mpsc;
        use std::time::Duration;

        use std::sync::Arc;

        let set = reader_set(preview_reader("gen-table-index", &[]), vec![]);
        let state = Arc::new(app_state(set));
        let (old_started_tx, old_started_rx) = mpsc::channel();
        let (release_old_tx, release_old_rx) = mpsc::channel();
        let s = state.clone();
        let old = tauri::async_runtime::spawn(async move {
            preview_table_with_state(&s, "/any.csv".to_string(), None, move |_, _, _, _, _| {
                let _ = old_started_tx.send(());
                let _ = release_old_rx.recv();
                CoreTablePreview {
                    rows: table_grid(&[&["stale"]]),
                    next_offset: None,
                    eof: true,
                    source: CorePreviewSource::Disk,
                    reason: None,
                    total_rows: Some(1),
                }
            })
            .await
        });
        old_started_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("old preview_table is genuinely in flight");

        let s = state.clone();
        let fresh = tauri::async_runtime::spawn(async move {
            preview_table_with_state(&s, "/any.csv".to_string(), None, |_, _, _, _, _| {
                CoreTablePreview {
                    rows: table_grid(&[&["current"]]),
                    next_offset: None,
                    eof: true,
                    source: CorePreviewSource::Disk,
                    reason: None,
                    total_rows: Some(1),
                }
            })
            .await
        });
        let current = tauri::async_runtime::block_on(fresh)
            .expect("join current future")
            .expect("current generation succeeds");
        assert_eq!(current.rows, table_grid(&[&["current"]]));
        let _ = release_old_tx.send(());
        let discarded = tauri::async_runtime::block_on(old).expect("join superseded future");
        assert_eq!(
            discarded.err().as_deref(),
            Some(PREVIEW_SUPERSEDED),
            "superseded table window is discarded"
        );
    }

    #[test]
    fn concurrent_previews_for_distinct_sessions_do_not_supersede() {
        use std::sync::{mpsc, Arc, Barrier};
        use std::time::Duration;

        let set = reader_set(preview_reader("gen-sessions-index", &[]), vec![]);
        let state = Arc::new(app_state(set));
        // Three genuinely overlapping requests: text on two paths and text +
        // table on the same path. None of them may discard another's result.
        let (a_started_tx, a_started_rx) = mpsc::channel();
        let (b_started_tx, b_started_rx) = mpsc::channel();
        let (t_started_tx, t_started_rx) = mpsc::channel();
        let release = Arc::new(Barrier::new(4));

        let s = state.clone();
        let gate = release.clone();
        let text_a = tauri::async_runtime::spawn(async move {
            preview_with_state(&s, "/a.txt".to_string(), None, move |_, _, _| {
                let _ = a_started_tx.send(());
                gate.wait();
                CorePreview {
                    text: Some("body A".into()),
                    next_offset: None,
                    eof: true,
                    source: CorePreviewSource::Disk,
                    reason: None,
                    total_bytes: Some(6),
                }
            })
            .await
        });

        let s = state.clone();
        let gate = release.clone();
        let text_b = tauri::async_runtime::spawn(async move {
            preview_with_state(&s, "/b.txt".to_string(), None, move |_, _, _| {
                let _ = b_started_tx.send(());
                gate.wait();
                CorePreview {
                    text: Some("body B".into()),
                    next_offset: None,
                    eof: true,
                    source: CorePreviewSource::Disk,
                    reason: None,
                    total_bytes: Some(6),
                }
            })
            .await
        });

        let s = state.clone();
        let gate = release.clone();
        let table_a = tauri::async_runtime::spawn(async move {
            preview_table_with_state(&s, "/a.txt".to_string(), None, move |_, _, _, _, _| {
                let _ = t_started_tx.send(());
                gate.wait();
                CoreTablePreview {
                    rows: table_grid(&[&["table A"]]),
                    next_offset: None,
                    eof: true,
                    source: CorePreviewSource::Disk,
                    reason: None,
                    total_rows: Some(1),
                }
            })
            .await
        });

        for rx in [&a_started_rx, &b_started_rx, &t_started_rx] {
            rx.recv_timeout(Duration::from_secs(10))
                .expect("all three previews are in flight together");
        }
        assert!(is_current_generation(&state, "/a.txt", PreviewKind::Text, 1));
        assert!(is_current_generation(&state, "/b.txt", PreviewKind::Text, 1));
        assert!(is_current_generation(&state, "/a.txt", PreviewKind::Table, 1));
        release.wait();

        let a = tauri::async_runtime::block_on(text_a)
            .expect("join text /a.txt")
            .expect("text /a.txt is not falsely superseded");
        assert_eq!(a.text.as_deref(), Some("body A"));
        let b = tauri::async_runtime::block_on(text_b)
            .expect("join text /b.txt")
            .expect("text /b.txt is not falsely superseded");
        assert_eq!(b.text.as_deref(), Some("body B"));
        let t = tauri::async_runtime::block_on(table_a)
            .expect("join table /a.txt")
            .expect("table /a.txt is not falsely superseded by text /a.txt");
        assert_eq!(t.rows, table_grid(&[&["table A"]]));
    }

    #[test]
    fn preview_generations_share_rootset_equivalent_spellings_and_stay_bounded() {
        let set = reader_set(preview_reader("gen-identity-index", &[]), vec![]);
        let state = app_state(set);

        let g1 = next_preview_generation(&state, "data/./a.csv/", PreviewKind::Table).unwrap();
        let g2 = next_preview_generation(&state, "data/a.csv", PreviewKind::Table).unwrap();
        assert_eq!(g2, g1 + 1, "rootset::same-equivalent spellings share one sequence");
        assert!(!is_current_generation(&state, "data/./a.csv/", PreviewKind::Table, g1));
        assert!(is_current_generation(&state, "data/a.csv", PreviewKind::Table, g2));
        assert!(is_current_generation(&state, "data/./a.csv/", PreviewKind::Table, g2));
        assert!(!is_current_generation(&state, "data/a.csv", PreviewKind::Text, g2));

        #[cfg(windows)]
        {
            let g3 = next_preview_generation(&state, r"\\?\D:\Docs\a.csv", PreviewKind::Text).unwrap();
            let g4 = next_preview_generation(&state, r"D:\docs\A.csv", PreviewKind::Text).unwrap();
            assert_eq!(g4, g3 + 1, "verbatim and case variants share one sequence");
            assert!(is_current_generation(&state, r"D:\docs\A.csv", PreviewKind::Text, g4));
        }

        for i in 0..MAX_PREVIEW_GENERATIONS + 10 {
            next_preview_generation(&state, &format!("/distinct-{i}.txt"), PreviewKind::Text)
                .unwrap();
        }
        assert!(
            state.preview_generations.lock().unwrap().entries.len() <= MAX_PREVIEW_GENERATIONS,
            "generation entries stay bounded"
        );
    }
}
