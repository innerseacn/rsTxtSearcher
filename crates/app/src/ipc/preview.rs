#[cfg(test)]
use rstxt_core::library_set::LibrarySet;
use rstxt_core::preview::{
    Preview as CorePreview, PreviewReason as CorePreviewReason,
    PreviewSource as CorePreviewSource, TablePreview as CoreTablePreview, TableRows,
    TableWindowParser,
};
#[cfg(test)]
use rstxt_core::preview;
use rstxt_parsers::table::{
    delimited_rows_window, delimiter_for_ext, workbook_rows_window, RowsWindow,
};
use serde::Serialize;
use tauri::State;

use super::AppState;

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
}
