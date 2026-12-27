//! Disk-first preview extraction shared by the UI IPC and the read-only agent
//! (票 #151, decision #143 branch A; contract of #89, ADR-0004).
//!
//! Both adapters used to carry a line-for-line copy of this pipeline; the
//! single copy lives here. Core stays serde-free — `Preview` and friends are
//! plain enums/structs, and each adapter maps them onto its own wire DTO
//! (`ipc/preview.rs::PreviewOut`, `agent::model::PreviewOut`).
//!
//! This module is the one interface for "preview a path" (`#305` / `#311`):
//! the text seam ([`preview_of`]) and the table-window seam
//! ([`preview_table_of`]) share [`PreviewSource`] / [`PreviewReason`] and the
//! same ownership routing ([`crate::library_set::LibrarySet`]). The table seam
//! owns the whole source/budget/fallback decision; cell splitting is injected
//! via [`TableWindowParser`] because core cannot depend on `rstxt-parsers`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use crate::category::{category_for_path, is_delimited_sheet, Category};
use crate::indexer::get_stored_content;
use crate::rootset;

/// Disk preview reads come back in chunks of this many bytes; the caller asks
/// for the next one with the previous `next_offset` (票 #89, ADR-0004). 256KB
/// streams a long file to the bottom in seconds without one huge payload.
pub const PREVIEW_CHUNK: usize = 256 * 1024;

/// Absolute row cap for one search response (#70): the server always fetches
/// one full window (no backend paging, no client `limit`), and this is the only
/// ceiling. Over the cap → exactly `SEARCH_GUARD` rows + `truncated: true` +
/// the honest `total`; never a silent cut. Shared by the UI and the agent —
/// both fetch one full window and page client-side.
pub const SEARCH_GUARD: usize = 20_000;

/// Where a preview's text came from (票 #89, ADR-0004).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewReason {
    /// Open/read failed: deleted, moved, no permission.
    Unreadable,
    /// The bytes on disk are not valid UTF-8 (e.g. a GBK file's raw bytes).
    NonUtf8,
}

/// One preview response, adapter-agnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// Chunk text for `source: disk`; the complete body one-shot for
    /// `extract`/`snapshot`. `None` when the index holds no body for the path
    /// (the UI renders 「无法读取文件内容」, never 「无结果」 — 票 #39).
    pub text: Option<String>,
    /// Byte offset of the next disk chunk; `None` at eof and for one-shots.
    pub next_offset: Option<u64>,
    pub eof: bool,
    pub source: PreviewSource,
    /// Only when `source: snapshot`.
    pub reason: Option<PreviewReason>,
    /// Total bytes of the file on disk, only for `source: disk`. `None` for
    /// `extract`/`snapshot` whose text is not a byte-chunked disk stream (#331).
    pub total_bytes: Option<u64>,
    /// #349 additive hint: whether the path's bytes are the preview text
    /// (`serves_disk_text`), independent of `source` (which may still be
    /// `snapshot` for a disk-text path). Set by `preview_of`.
    pub disk_text: bool,
}

/// Disk-first preview of `path`.
///
/// Plain-text formats are read in [`PREVIEW_CHUNK`] byte chunks from `offset`,
/// each cut back to a UTF-8 char boundary (the partial char's bytes are
/// re-read by the next request — `next_offset` points *at* the cut). Container
/// formats are not byte-readable: they serve their indexed body as `extract`,
/// one shot. Any disk failure serves the index-time body as a `snapshot` and
/// says why — `unreadable` (open/read error) or `non_utf8` (the bytes are not
/// valid UTF-8; the index holds the *decoded* text).
pub fn preview_of(reader: &tantivy::IndexReader, path: &str, offset: Option<u64>) -> Preview {
    if !serves_disk_text(path) {
        return one_shot(reader, path, PreviewSource::Extract, None);
    }
    match read_disk_chunk(path, offset.unwrap_or(0)) {
        Ok(chunk) => Preview {
            text: Some(chunk.text),
            next_offset: chunk.next_offset,
            eof: chunk.eof,
            source: PreviewSource::Disk,
            reason: None,
            total_bytes: Some(chunk.total_bytes),
            disk_text: serves_disk_text(path),
        },
        Err(ChunkError::NonUtf8) => {
            one_shot(reader, path, PreviewSource::Snapshot, Some(PreviewReason::NonUtf8))
        }
        Err(ChunkError::Io) => {
            one_shot(reader, path, PreviewSource::Snapshot, Some(PreviewReason::Unreadable))
        }
    }
}

/// Formats whose disk bytes *are* the preview text. Container formats carry no
/// readable byte stream (pdf/docx/pptx and binary workbooks, including `.et`);
/// csv/tsv are delimited text despite the `sheet` category, so they stay on the
/// disk path. Single source of truth for both `preview_of` and the IPC hint
/// (#349): the frontend never guesses `disk` vs `extract` from a category.
pub fn serves_disk_text(path: &str) -> bool {
    let path = std::path::Path::new(path);
    match category_for_path(path) {
        Category::Word | Category::Slides | Category::Pdf => false,
        Category::Sheet => is_delimited_sheet(path),
        _ => true,
    }
}

/// Preview capability hint for one path, derived solely from core's
/// `category_for_path` and `serves_disk_text` (#349). Exposed via the additive
/// `preview_hint` IPC command so the UI knows the initial `source` (`disk` vs
/// `extract`), the table capability and the PDF text-layer note before the
/// first preview response arrives — without any frontend extension table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewHint {
    /// `category_for_path` registry key (`Category::as_str()`).
    pub category: &'static str,
    /// Whether the sheet/table view applies (`Category::Sheet`).
    pub can_table: bool,
    /// Whether the text preview reads disk bytes (`true`) or serves the
    /// indexed extraction one shot (`false`, `source: extract`).
    pub disk_text: bool,
    /// Whether the PDF "行号取自文本层" note applies (`Category::Pdf`).
    pub is_pdf: bool,
}

/// Pure-path preview hint; touches no files or index readers.
pub fn preview_hint(path: &str) -> PreviewHint {
    let p = std::path::Path::new(path);
    let category = category_for_path(p);
    PreviewHint {
        category: category.as_str(),
        can_table: category == Category::Sheet,
        disk_text: serves_disk_text(path),
        is_pdf: category == Category::Pdf,
    }
}

fn one_shot(
    reader: &tantivy::IndexReader,
    path: &str,
    source: PreviewSource,
    reason: Option<PreviewReason>,
) -> Preview {
    Preview {
        text: get_stored_content(reader, path),
        next_offset: None,
        eof: true,
        source,
        reason,
        total_bytes: None,
        disk_text: serves_disk_text(path),
    }
}

enum ChunkError {
    Io,
    NonUtf8,
}

struct DiskChunk {
    text: String,
    next_offset: Option<u64>,
    eof: bool,
    total_bytes: u64,
}

/// One chunk at `offset`: fill up to [`PREVIEW_CHUNK`] bytes, then cut the
/// tail back to a UTF-8 char boundary. Invalid UTF-8 anywhere but a full-chunk
/// tail is [`ChunkError::NonUtf8`] — the caller falls back to the snapshot
/// rather than rendering replacement chars. `eof` is exact: a file that ends
/// on the chunk boundary reports `eof` with no trailing empty request.
fn read_disk_chunk(path: &str, offset: u64) -> Result<DiskChunk, ChunkError> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(path).map_err(|_| ChunkError::Io)?;
    if offset > 0 {
        file.seek(SeekFrom::Start(offset)).map_err(|_| ChunkError::Io)?;
    }
    let file_len = file.metadata().map_err(|_| ChunkError::Io)?.len();
    let mut buf = vec![0u8; PREVIEW_CHUNK];
    let mut filled = 0usize;
    while filled < PREVIEW_CHUNK {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ChunkError::Io),
        }
    }
    let buf = &buf[..filled];
    let full = filled == PREVIEW_CHUNK;
    let end = match std::str::from_utf8(buf) {
        Ok(_) => filled,
        // A full read cut mid-char is the normal chunk boundary: serve the
        // valid prefix; the next request re-reads from the cut.
        Err(e) if full && e.valid_up_to() > 0 => e.valid_up_to(),
        Err(_) => return Err(ChunkError::NonUtf8),
    };
    let eof = end == filled && offset + filled as u64 >= file_len;
    Ok(DiskChunk {
        text: String::from_utf8(buf[..end].to_vec()).expect("prefix validated above"),
        next_offset: if eof { None } else { Some(offset + end as u64) },
        eof,
        total_bytes: file_len,
    })
}

// ---- table preview windows (票 #90; seam unified in #305/#311) ----
//
// The table view used to re-implement source classification, the file budget
// and the snapshot fallback in the IPC adapter. The whole decision now lives
// in this seam — on the same `PreviewSource` / `PreviewReason` taxonomy the
// text preview uses — so "preview a path" has one core interface and one test
// surface. Cell splitting is the one part that cannot live in core: workbook
// parsing needs `calamine` (rstxt-parsers depends on core, not the reverse),
// so the caller injects a [`TableWindowParser`] and core owns everything else.

/// Rows shipped per table-preview window (票 #90): enough to overscan a tall
/// viewport so scrolling stays ahead of the fetch, small enough that one
/// window stays tens of KB even for wide sheets.
pub const TABLE_WINDOW_ROWS: usize = 500;
/// Workbook reparse budget for one table window. Extraction may take 120s
/// once; an on-demand preview must not pin the request that long.
pub const TABLE_WINDOW_TIMEOUT: Duration = Duration::from_secs(20);
/// Delimited files larger than this fall back to the snapshot — the same
/// ceiling the workbook extractor uses. A bigger csv is not going to render
/// as a table anyway.
pub const TABLE_MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;

/// A `[start_row, start_row + max_rows)` slice of a sheet grid, independent of
/// the parser that produced it (core cannot depend on `rstxt-parsers`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRows {
    /// Cell strings per row; rows may differ in width — ragged rows stay
    /// index-aligned (the frontend pads, nothing collapses).
    pub rows: Vec<Vec<String>>,
    /// Row index for the next window; `None` = the sheet ends inside this one.
    pub next_row: Option<usize>,
}

/// The cell-splitting capability injected by the caller (the app wires this to
/// `rstxt-parsers::table`). Everything around it — source choice, file budget,
/// UTF-8 / snapshot fallback and the reason — stays in this seam, so the text
/// and table previews cannot drift apart.
pub trait TableWindowParser {
    /// Separator of a delimited sheet extension (csv → `,`, tsv → `\t`).
    fn delimiter_for_ext(&self, ext: &str) -> Option<char>;
    /// Quote-aware window of a delimited sheet.
    fn delimited_rows_window(
        &self,
        text: &str,
        delim: char,
        start: usize,
        max_rows: usize,
    ) -> TableRows;
    /// Window of a binary workbook reparsed from `bytes`; `None` when the
    /// reparse failed (corrupt, past the char ceiling, timed out) — the seam
    /// then serves the index-time snapshot as `Unreadable`.
    fn workbook_rows_window(
        &self,
        bytes: &[u8],
        ext: &str,
        start: usize,
        max_rows: usize,
        timeout: Duration,
    ) -> Option<TableRows>;
    /// Quote-aware byte ranges `[row_start, row_end)` of every row in a
    /// delimited sheet (offsets into `text`); `None` when the row count or
    /// estimated index size exceeds the given budget.
    fn delimited_row_offsets(
        &self,
        text: &str,
        delim: char,
        max_rows: usize,
        max_bytes: usize,
    ) -> Option<Vec<(usize, usize)>>;
    /// Parse a whole workbook into a row grid once. `Budget` means the grid
    /// would exceed the given ceilings (the caller falls back to per-window
    /// parsing); `Failed` means corrupt / encrypted / timed out.
    fn workbook_rows_all(
        &self,
        bytes: &[u8],
        ext: &str,
        timeout: Duration,
        max_rows: usize,
        max_bytes: usize,
    ) -> WorkbookGrid;
}

/// Outcome of a whole-workbook parse for the session cache.
#[derive(Debug)]
pub enum WorkbookGrid {
    /// The full grid, materialized once.
    Ready(Vec<Vec<String>>),
    /// Grid exceeded the explicit cache budget; use the window fallback.
    Budget,
    /// Parse failed, encrypted or timed out; fall back to the index snapshot.
    Failed,
}

/// One window of the preview table view, adapter-agnostic. Same source
/// taxonomy as [`Preview`]; each wire adapter maps it field-for-field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TablePreview {
    /// Cell strings per row; rows may differ in width — the frontend pads,
    /// nothing collapses.
    pub rows: Vec<Vec<String>>,
    /// Row index for the next window; absent at eof.
    pub next_offset: Option<u64>,
    pub eof: bool,
    pub source: PreviewSource,
    /// Only when `source: snapshot`.
    pub reason: Option<PreviewReason>,
    /// Total row count when known (cached session / row index); `None` on
    /// budget fallback or when the source row count is unknown (#331).
    pub total_rows: Option<usize>,
    /// #349 additive hint: whether the path's bytes are the preview text
    /// (`serves_disk_text`), independent of `source` (a workbook snapshot is
    /// still `false`, a delimited-text snapshot is `true`). Set by the public
    /// `preview_table_of` / `preview_table_cached` entry points.
    pub disk_text: bool,
}

/// Table-window preview of `path` on one reader (the caller routes ownership).
///
/// csv/tsv are byte text — read from disk, split quote-aware (`Disk`);
/// workbooks are containers — reparsed from the disk bytes as `Extract`
/// (ADR-0004's own table reparse). Anything unreadable / undecodable /
/// unreparsable serves the index-time body as `Snapshot` with the *shared*
/// [`PreviewReason`]. Every source windows — no one-shot — so scrolling past
/// a fallback keeps working.
pub fn preview_table_of<P: TableWindowParser>(
    parser: &P,
    reader: &tantivy::IndexReader,
    path: &str,
    offset: Option<u64>,
) -> TablePreview {
    let mut out = preview_table_of_inner(parser, reader, path, offset);
    out.disk_text = serves_disk_text(path);
    out
}

fn preview_table_of_inner<P: TableWindowParser>(
    parser: &P,
    reader: &tantivy::IndexReader,
    path: &str,
    offset: Option<u64>,
) -> TablePreview {
    let start = offset.unwrap_or(0) as usize;
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if let Some(delim) = parser.delimiter_for_ext(&ext) {
        match read_table_text(path) {
            Ok(text) => from_window(
                parser.delimited_rows_window(&text, delim, start, TABLE_WINDOW_ROWS),
                PreviewSource::Disk,
                None,
                None,
            ),
            Err(reason) => snapshot_window(parser, reader, path, delim, start, reason),
        }
    } else {
        match read_table_bytes(path) {
            Ok(bytes) => match parser.workbook_rows_window(
                &bytes,
                &ext,
                start,
                TABLE_WINDOW_ROWS,
                TABLE_WINDOW_TIMEOUT,
            ) {
                Some(window) => from_window(window, PreviewSource::Extract, None, None),
                // A workbook that indexed once can still fail to reparse
                // (corrupted since, past the char ceiling): the index-time
                // copy is the readable one.
                None => snapshot_window(
                    parser,
                    reader,
                    path,
                    '\t',
                    start,
                    PreviewReason::Unreadable,
                ),
            },
            Err(reason) => snapshot_window(parser, reader, path, '\t', start, reason),
        }
    }
}

/// Byte text for the delimited table path; `Err` is the snapshot reason.
fn read_table_text(path: &str) -> Result<String, PreviewReason> {
    let bytes = read_table_bytes(path)?;
    String::from_utf8(bytes).map_err(|_| PreviewReason::NonUtf8)
}

/// Bytes for the table path under [`TABLE_MAX_FILE_BYTES`]; `Err` is the
/// snapshot reason.
fn read_table_bytes(path: &str) -> Result<Vec<u8>, PreviewReason> {
    let meta = std::fs::metadata(path).map_err(|_| PreviewReason::Unreadable)?;
    if meta.len() > TABLE_MAX_FILE_BYTES {
        return Err(PreviewReason::Unreadable);
    }
    std::fs::read(path).map_err(|_| PreviewReason::Unreadable)
}

/// Window of the index-time body parsed as a delimited sheet: csv/tsv keep
/// their delimiter, a workbook's stored lines are tab-joined. No body stored
/// → an empty grid, but still the honest source + reason.
fn snapshot_window<P: TableWindowParser>(
    parser: &P,
    reader: &tantivy::IndexReader,
    path: &str,
    delim: char,
    start: usize,
    reason: PreviewReason,
) -> TablePreview {
    match get_stored_content(reader, path) {
        Some(text) => from_window(
            parser.delimited_rows_window(&text, delim, start, TABLE_WINDOW_ROWS),
            PreviewSource::Snapshot,
            Some(reason),
            None,
        ),
        None => TablePreview {
            rows: Vec::new(),
            next_offset: None,
            eof: true,
            source: PreviewSource::Snapshot,
            reason: Some(reason),
            total_rows: None,
            disk_text: false,
        },
    }
}

fn from_window(
    window: TableRows,
    source: PreviewSource,
    reason: Option<PreviewReason>,
    total_rows: Option<usize>,
) -> TablePreview {
    TablePreview {
        next_offset: window.next_row.map(|row| row as u64),
        eof: window.next_row.is_none(),
        rows: window.rows,
        source,
        reason,
        total_rows,
        disk_text: false,
    }
}


/// Estimated heap footprint of one row's cells, used by the explicit cache
/// budgets (24B Vec header + 48B per String header/slack + content bytes).
pub fn estimated_row_bytes(row: &[String]) -> usize {
    24 + row.len() * 48 + row.iter().map(|c| c.len()).sum::<usize>()
}

/// Identity of one on-disk version of a previewed table. Path, mtime and size
/// together invalidate the cached parse when the file changes or is replaced.
/// Path identity goes through `rootset::same` so two spellings of the same
/// file (Windows drive case / verbatim prefix) share one cached version.
#[derive(Debug, Clone)]
pub struct TableFileVersion {
    pub path: PathBuf,
    pub mtime_nanos: u128,
    pub size: u64,
}

impl PartialEq for TableFileVersion {
    fn eq(&self, other: &Self) -> bool {
        rootset::same(&self.path, &other.path)
            && self.mtime_nanos == other.mtime_nanos
            && self.size == other.size
    }
}

impl Eq for TableFileVersion {}

impl TableFileVersion {
    /// Snapshot the current disk version, or `None` if metadata is gone.
    pub fn of(path: &str) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Some(Self {
            path: PathBuf::from(path),
            mtime_nanos,
            size: meta.len(),
        })
    }
}

/// Explicit ceilings on the table preview session cache. No cache path can
/// grow past these bounds; exceeding them switches to the bounded fallback.
#[derive(Debug, Clone, Copy)]
pub struct TableCacheLimits {
    /// Maximum active versioned sessions kept in LRU order. Setting this to 0
    /// keeps no session resident (reads fall back to disk).
    pub max_sessions: usize,
    /// Rows in a fully materialized workbook grid.
    pub max_grid_rows: usize,
    /// Estimated bytes of one cached session / whole-session total. A session
    /// whose own estimate exceeds this is never inserted.
    pub max_session_bytes: usize,
    /// Rows in a delimited row-offset index.
    pub max_index_rows: usize,
    /// Estimated bytes of one delimited row-offset index.
    pub max_index_bytes: usize,
    /// Cached fallback windows across all versions.
    pub max_fallback_windows: usize,
}

impl Default for TableCacheLimits {
    fn default() -> Self {
        Self {
            max_sessions: 2,
            max_grid_rows: 120_000,
            max_session_bytes: 128 * 1024 * 1024,
            max_index_rows: 2_000_000,
            max_index_bytes: 64 * 1024 * 1024,
            max_fallback_windows: 8,
        }
    }
}

/// Observed cache activity, used by tests to pin "no reparse on window hit".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TableCacheStats {
    pub sessions: usize,
    pub fallback_windows: usize,
    /// Disk reads / full parses on a session miss.
    pub full_loads: usize,
    /// Windows served from an active session without re-reading disk.
    pub session_hits: usize,
    /// Windows served from the bounded fallback window LRU.
    pub fallback_hits: usize,
}

/// Data kept for one active table version.
#[derive(Debug, Clone)]
enum CachedTable {
    /// Whole sheet parsed once; every window is a slice.
    Grid(Arc<Vec<Vec<String>>>),
    /// Delimited text read once plus quote-aware byte ranges of every row.
    DelimitedIndex {
        text: Arc<String>,
        offsets: Arc<Vec<(usize, usize)>>,
    },
    /// Delimited text read once, row index over budget (window fallback).
    DelimitedText(Arc<String>),
    /// Workbook bytes read once, grid over budget (window fallback).
    WorkbookBytes(Arc<Vec<u8>>),
}

impl CachedTable {
    fn estimated_bytes(&self) -> usize {
        match self {
            CachedTable::Grid(rows) => rows.iter().map(|r| estimated_row_bytes(r)).sum(),
            CachedTable::DelimitedIndex { text, offsets } => {
                text.len() + offsets.len().saturating_mul(16)
            }
            CachedTable::DelimitedText(text) => text.len(),
            CachedTable::WorkbookBytes(bytes) => bytes.len(),
        }
    }
}

#[derive(Debug, Clone)]
struct SessionView {
    delim: Option<char>,
    data: CachedTable,
    total_rows: Option<usize>,
}

#[derive(Debug)]
struct Session {
    version: TableFileVersion,
    view: SessionView,
    estimated_bytes: usize,
    /// Load ticket taken when this parse began; prevents a stale parse that
    /// finishes late from evicting a newer session for the same path.
    ticket: u64,
}

impl Session {
    fn new(
        version: TableFileVersion,
        delim: Option<char>,
        data: CachedTable,
        total_rows: Option<usize>,
        ticket: u64,
    ) -> Self {
        let estimated_bytes = data.estimated_bytes();
        Self {
            version,
            view: SessionView { delim, data, total_rows },
            estimated_bytes,
            ticket,
        }
    }
}

#[derive(Debug)]
struct FallbackWindow {
    version: TableFileVersion,
    start: usize,
    rows: Arc<TableRows>,
    estimated_bytes: usize,
}

#[derive(Debug, Default)]
struct CacheInner {
    /// Front = most recently used.
    sessions: VecDeque<Session>,
    /// Front = most recently used; bounded by limits.max_fallback_windows.
    fallback_windows: VecDeque<FallbackWindow>,
    stats: TableCacheStats,
    next_ticket: u64,
}

/// Versioned LRU session cache for the table preview seam (#338). Shared by
/// the async Tauri preview command; version = (path, mtime, size). No session
/// whose estimated bytes exceed max_session_bytes is ever resident;
/// over-budget sources go to the bounded window LRU.
#[derive(Debug)]
pub struct TablePreviewCache {
    limits: TableCacheLimits,
    inner: Mutex<CacheInner>,
}

impl Default for TablePreviewCache {
    fn default() -> Self {
        Self::new(TableCacheLimits::default())
    }
}

impl TablePreviewCache {
    pub fn new(limits: TableCacheLimits) -> Self {
        Self { limits, inner: Mutex::new(CacheInner::default()) }
    }

    pub fn limits(&self) -> TableCacheLimits {
        self.limits
    }

    pub fn stats(&self) -> TableCacheStats {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.stats
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CacheInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Take a monotonically increasing ticket at the start of a cache-miss
    /// load so late-arriving stale parses cannot displace newer sessions.
    fn begin_load(&self) -> u64 {
        let mut inner = self.lock();
        inner.next_ticket += 1;
        inner.next_ticket
    }

    fn get_session(
        &self,
        version: &TableFileVersion,
        delim: Option<char>,
    ) -> Option<SessionView> {
        let mut inner = self.lock();
        let pos = inner
            .sessions
            .iter()
            .position(|s| &s.version == version && s.view.delim == delim)?;
        let session = inner.sessions.remove(pos).unwrap();
        let view = session.view.clone();
        inner.sessions.push_front(session);
        inner.stats.session_hits += 1;
        Some(view)
    }

    /// Whether one session of this estimated size may reside at all. Callers
    /// use it to decide between session indexing and the bounded window
    /// fallback; insert_session enforces the same ceiling.
    fn session_fits(&self, estimated_bytes: usize) -> bool {
        estimated_bytes <= self.limits.max_session_bytes
    }

    /// Insert one versioned session under the single-session and total byte
    /// ceilings, so no oversized session can pin the cache past its budget.
    fn insert_session(&self, session: Session) {
        if !self.session_fits(session.estimated_bytes) {
            return;
        }
        let mut inner = self.lock();
        // A parse that started before a newer load for the same path must not
        // overwrite the current session when it finishes late.
        if inner.sessions.iter().any(|s| {
            rootset::same(&s.version.path, &session.version.path) && s.ticket > session.ticket
        }) {
            return;
        }
        // Old versions of the same path never stay resident after a change.
        inner.sessions.retain(|s| !rootset::same(&s.version.path, &session.version.path));
        let version = session.version.clone();
        inner.sessions.push_front(session);
        while inner.sessions.len() > self.limits.max_sessions
            || (inner.sessions.iter().map(|s| s.estimated_bytes).sum::<usize>()
                > self.limits.max_session_bytes
                && inner.sessions.len() > 1)
        {
            if let Some(old) = inner.sessions.pop_back() {
                let evicted = old.version;
                inner.fallback_windows.retain(|w| w.version != evicted);
            } else {
                break;
            }
        }
        inner
            .fallback_windows
            .retain(|w| w.version != version);
        inner.stats.sessions = inner.sessions.len();
        inner.stats.fallback_windows = inner.fallback_windows.len();
    }

    fn record_load(&self) {
        self.lock().stats.full_loads += 1;
    }

    fn get_window(&self, version: &TableFileVersion, start: usize) -> Option<Arc<TableRows>> {
        let mut inner = self.lock();
        let pos = inner
            .fallback_windows
            .iter()
            .position(|w| &w.version == version && w.start == start)?;
        let entry = inner.fallback_windows.remove(pos).unwrap();
        let rows = entry.rows.clone();
        inner.fallback_windows.push_front(entry);
        inner.stats.fallback_hits += 1;
        Some(rows)
    }

    fn insert_window(&self, entry: FallbackWindow) {
        let mut inner = self.lock();
        inner
            .fallback_windows
            .retain(|w| !(w.version == entry.version && w.start == entry.start));
        inner.fallback_windows.push_front(entry);
        let byte_budget = self.limits.max_session_bytes / 4;
        while inner.fallback_windows.len() > self.limits.max_fallback_windows
            || inner.fallback_windows.iter().map(|w| w.estimated_bytes).sum::<usize>() > byte_budget
        {
            if inner.fallback_windows.pop_back().is_none() {
                break;
            }
        }
        inner.stats.fallback_windows = inner.fallback_windows.len();
    }
}

fn grid_window(
    rows: &[Vec<String>],
    start: usize,
    total_rows: Option<usize>,
    source: PreviewSource,
) -> TablePreview {
    let end = start.saturating_add(TABLE_WINDOW_ROWS).min(rows.len());
    let slice = if start < end { rows[start..end].to_vec() } else { Vec::new() };
    let next_row = if rows.len() > start.saturating_add(TABLE_WINDOW_ROWS) {
        Some(start + TABLE_WINDOW_ROWS)
    } else {
        None
    };
    from_window(TableRows { rows: slice, next_row }, source, None, total_rows)
}

fn index_window<P: TableWindowParser>(
    parser: &P,
    text: &str,
    offsets: &[(usize, usize)],
    delim: char,
    start: usize,
    total_rows: Option<usize>,
) -> TablePreview {
    let end = start.saturating_add(TABLE_WINDOW_ROWS).min(offsets.len());
    let rows = if start < end {
        let slice = &text[offsets[start].0..offsets[end - 1].1];
        parser.delimited_rows_window(slice, delim, 0, TABLE_WINDOW_ROWS).rows
    } else {
        Vec::new()
    };
    let next_row = if offsets.len() > start.saturating_add(TABLE_WINDOW_ROWS) {
        Some(start + TABLE_WINDOW_ROWS)
    } else {
        None
    };
    from_window(TableRows { rows, next_row }, PreviewSource::Disk, None, total_rows)
}

fn delimited_fallback<P: TableWindowParser>(
    parser: &P,
    version: &TableFileVersion,
    text: &str,
    delim: char,
    start: usize,
    cache: &TablePreviewCache,
) -> TablePreview {
    if let Some(window) = cache.get_window(version, start) {
        return from_window((*window).clone(), PreviewSource::Disk, None, None);
    }
    let window = Arc::new(parser.delimited_rows_window(text, delim, start, TABLE_WINDOW_ROWS));
    cache.insert_window(FallbackWindow {
        version: version.clone(),
        start,
        estimated_bytes: window.rows.iter().map(|r| estimated_row_bytes(r)).sum(),
        rows: window.clone(),
    });
    from_window((*window).clone(), PreviewSource::Disk, None, None)
}

fn ext_of(path: &str) -> String {
    std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn workbook_fallback<P: TableWindowParser>(
    parser: &P,
    reader: &tantivy::IndexReader,
    path: &str,
    version: Option<&TableFileVersion>,
    bytes: &[u8],
    start: usize,
    cache: &TablePreviewCache,
) -> TablePreview {
    let ext = ext_of(path);
    let from_bytes = |cache: &TablePreviewCache| -> Option<TablePreview> {
        if let Some(v) = version {
            if let Some(window) = cache.get_window(v, start) {
                return Some(from_window((*window).clone(), PreviewSource::Extract, None, None));
            }
        }
        let window = parser.workbook_rows_window(
            bytes,
            &ext,
            start,
            TABLE_WINDOW_ROWS,
            TABLE_WINDOW_TIMEOUT,
        )?;
        let window = Arc::new(window);
        if let Some(v) = version {
            cache.insert_window(FallbackWindow {
                version: v.clone(),
                start,
                estimated_bytes: window.rows.iter().map(|r| estimated_row_bytes(r)).sum(),
                rows: window.clone(),
            });
        }
        Some(from_window((*window).clone(), PreviewSource::Extract, None, None))
    };
    from_bytes(cache).unwrap_or_else(|| {
        snapshot_window(parser, reader, path, '\t', start, PreviewReason::Unreadable)
    })
}

/// Cached table-window preview of `path` on one reader (#338). The caller
/// routes ownership (`LibrarySet::reader_for`) and keeps this cache in
/// `AppState`. A cache hit serves a window purely from memory — no disk read,
/// no whole-file UTF-8 check and no workbook reparse. Cache misses load the
/// source once and keep it under `TableCacheLimits`; over-budget sources use
/// the bounded window LRU with `total_rows: None`.
pub fn preview_table_cached<P: TableWindowParser>(
    parser: &P,
    reader: &tantivy::IndexReader,
    path: &str,
    offset: Option<u64>,
    cache: &TablePreviewCache,
) -> TablePreview {
    let mut out = preview_table_cached_inner(parser, reader, path, offset, cache);
    out.disk_text = serves_disk_text(path);
    out
}

fn preview_table_cached_inner<P: TableWindowParser>(
    parser: &P,
    reader: &tantivy::IndexReader,
    path: &str,
    offset: Option<u64>,
    cache: &TablePreviewCache,
) -> TablePreview {
    let start = offset.unwrap_or(0) as usize;
    let ext = ext_of(path);
    let delim = parser.delimiter_for_ext(&ext);
    let version = TableFileVersion::of(path);

    if let Some(v) = &version {
        if let Some(view) = cache.get_session(v, delim) {
            return match &view.data {
                CachedTable::Grid(rows) => grid_window(
                    rows,
                    start,
                    view.total_rows,
                    if delim.is_some() { PreviewSource::Disk } else { PreviewSource::Extract },
                ),
                CachedTable::DelimitedIndex { text, offsets } => index_window(
                    parser,
                    text,
                    offsets,
                    delim.expect("delimited session"),
                    start,
                    view.total_rows,
                ),
                CachedTable::DelimitedText(text) => delimited_fallback(
                    parser,
                    v,
                    text,
                    delim.expect("delimited session"),
                    start,
                    cache,
                ),
                CachedTable::WorkbookBytes(bytes) => workbook_fallback(
                    parser,
                    reader,
                    path,
                    Some(v),
                    bytes,
                    start,
                    cache,
                ),
            };
        }
    }

    cache.record_load();
    let ticket = cache.begin_load();
    let limits = cache.limits();
    if let Some(delim) = delim {
        match read_table_text(path) {
            Ok(text) => {
                if let Some(v) = version.clone() {
                    match parser.delimited_row_offsets(
                        &text,
                        delim,
                        limits.max_index_rows,
                        limits.max_index_bytes,
                    ) {
                        Some(offsets) => {
                            let total_rows = Some(offsets.len());
                            let text = Arc::new(text);
                            let offsets = Arc::new(offsets);
                            let data = CachedTable::DelimitedIndex {
                                text: text.clone(),
                                offsets: offsets.clone(),
                            };
                            let fits = cache.session_fits(data.estimated_bytes());
                            cache.insert_session(Session::new(
                                v.clone(),
                                Some(delim),
                                data,
                                total_rows,
                                ticket,
                            ));
                            if fits {
                                index_window(parser, &text, &offsets, delim, start, total_rows)
                            } else {
                                // text + offsets * 16 exceeded max_session_bytes:
                                // serve windows from the bounded LRU instead.
                                delimited_fallback(parser, &v, &text, delim, start, cache)
                            }
                        }
                        None => {
                            // Index over budget: keep the single disk read if it
                            // fits, then serve windows through the bounded LRU.
                            let text = Arc::new(text);
                            cache.insert_session(Session::new(
                                v.clone(),
                                Some(delim),
                                CachedTable::DelimitedText(text.clone()),
                                None,
                                ticket,
                            ));
                            delimited_fallback(parser, &v, &text, delim, start, cache)
                        }
                    }
                } else {
                    let window =
                        parser.delimited_rows_window(&text, delim, start, TABLE_WINDOW_ROWS);
                    from_window(window, PreviewSource::Disk, None, None)
                }
            }
            Err(reason) => snapshot_window(parser, reader, path, delim, start, reason),
        }
    } else {
        match read_table_bytes(path) {
            Ok(bytes) => match parser.workbook_rows_all(
                &bytes,
                &ext,
                TABLE_WINDOW_TIMEOUT,
                limits.max_grid_rows,
                limits.max_session_bytes,
            ) {
                WorkbookGrid::Ready(rows) => {
                    let total_rows = Some(rows.len());
                    let rows = Arc::new(rows);
                    let data = CachedTable::Grid(rows.clone());
                    let fits = cache.session_fits(data.estimated_bytes());
                    if fits {
                        if let Some(v) = &version {
                            cache.insert_session(Session::new(
                                v.clone(),
                                None,
                                data,
                                total_rows,
                                ticket,
                            ));
                        }
                        grid_window(&rows, start, total_rows, PreviewSource::Extract)
                    } else {
                        workbook_fallback(
                            parser,
                            reader,
                            path,
                            version.as_ref(),
                            &bytes,
                            start,
                            cache,
                        )
                    }
                }
                WorkbookGrid::Budget => {
                    let bytes = Arc::new(bytes);
                    if let Some(v) = &version {
                        cache.insert_session(Session::new(
                            v.clone(),
                            None,
                            CachedTable::WorkbookBytes(bytes.clone()),
                            None,
                            ticket,
                        ));
                    }
                    workbook_fallback(
                        parser,
                        reader,
                        path,
                        version.as_ref(),
                        &bytes,
                        start,
                        cache,
                    )
                }
                WorkbookGrid::Failed => snapshot_window(
                    parser,
                    reader,
                    path,
                    '\t',
                    start,
                    PreviewReason::Unreadable,
                ),
            },
            Err(reason) => snapshot_window(parser, reader, path, '\t', start, reason),
        }
    }
}

/// Test-only parser: cell splitting is not the seam under test here (the real
/// parsers own it), so this reproduces just enough of the `RowsWindow`
/// contract to assert the source / budget / fallback decisions. `pub(crate)`
/// so `library_set` ownership tests can drive the same seam.
#[cfg(test)]
pub(crate) struct TestTableParser;

#[cfg(test)]
impl TableWindowParser for TestTableParser {
    fn delimiter_for_ext(&self, ext: &str) -> Option<char> {
        match ext {
            "csv" => Some(','),
            "tsv" => Some('\t'),
            _ => None,
        }
    }

    fn delimited_rows_window(
        &self,
        text: &str,
        delim: char,
        start: usize,
        max_rows: usize,
    ) -> TableRows {
        split_delimited(text, delim, start, max_rows)
    }

    fn workbook_rows_window(
        &self,
        bytes: &[u8],
        _ext: &str,
        start: usize,
        max_rows: usize,
        _timeout: Duration,
    ) -> Option<TableRows> {
        // A stub container: magic header followed by a delimited body. A real
        // workbook that fails to reparse (the Unreadable snapshot branch) is
        // any file that does not carry this header.
        let body = bytes.strip_prefix(b"TESTXLSX\n")?;
        Some(split_delimited(
            &String::from_utf8_lossy(body),
            '\t',
            start,
            max_rows,
        ))
    }

    fn delimited_row_offsets(
        &self,
        text: &str,
        delim: char,
        max_rows: usize,
        max_bytes: usize,
    ) -> Option<Vec<(usize, usize)>> {
        let body = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        let shift = text.len() - body.len();
        let mut offsets = Vec::new();
        let mut row_start = 0usize;
        let mut cell_non_empty = false;
        let mut delimiter_seen = false;
        let mut in_quotes = false;
        let mut chars = body.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if in_quotes {
                match c {
                    '"' if chars.peek().map(|(_, x)| *x) == Some('"') => {
                        chars.next();
                        cell_non_empty = true;
                    }
                    '"' => in_quotes = false,
                    _ => cell_non_empty = true,
                }
                continue;
            }
            match c {
                '"' if !cell_non_empty => in_quotes = true,
                '"' => cell_non_empty = true,
                c if c == delim => {
                    delimiter_seen = true;
                    cell_non_empty = false;
                }
                '\n' | '\r' => {
                    let end = if c == '\r' && chars.peek().map(|(_, x)| *x) == Some('\n') {
                        chars.next().unwrap().0 + 1
                    } else {
                        i + c.len_utf8()
                    };
                    if offsets.len() >= max_rows || offsets.len().saturating_mul(16) >= max_bytes {
                        return None;
                    }
                    offsets.push((row_start + shift, end + shift));
                    row_start = end;
                    cell_non_empty = false;
                    delimiter_seen = false;
                }
                _ => cell_non_empty = true,
            }
        }
        if cell_non_empty || delimiter_seen {
            if offsets.len() >= max_rows || offsets.len().saturating_mul(16) >= max_bytes {
                return None;
            }
            offsets.push((row_start + shift, body.len() + shift));
        }
        Some(offsets)
    }

    fn workbook_rows_all(
        &self,
        bytes: &[u8],
        _ext: &str,
        _timeout: Duration,
        max_rows: usize,
        max_bytes: usize,
    ) -> WorkbookGrid {
        let Some(body) = bytes.strip_prefix(b"TESTXLSX\n") else {
            return WorkbookGrid::Failed;
        };
        let Ok(text) = std::str::from_utf8(body) else {
            return WorkbookGrid::Failed;
        };
        let Some(offsets) = self.delimited_row_offsets(text, '\t', max_rows, max_bytes) else {
            return WorkbookGrid::Budget;
        };
        let mut rows = Vec::with_capacity(offsets.len());
        for &(s, e) in &offsets {
            let slice = &text[s..e];
            let mut line = split_delimited(slice, '\t', 0, 1).rows;
            if let Some(r) = line.pop() {
                rows.push(r);
            }
        }
        if rows.iter().map(|r| estimated_row_bytes(r)).sum::<usize>() > max_bytes {
            return WorkbookGrid::Budget;
        }
        WorkbookGrid::Ready(rows)
    }
}

#[cfg(test)]
fn split_delimited(text: &str, delim: char, start: usize, max_rows: usize) -> TableRows {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut all: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    cell.push('"');
                }
                '"' => in_quotes = false,
                _ => cell.push(c),
            }
            continue;
        }
        match c {
            '"' if cell.is_empty() => in_quotes = true,
            c if c == delim => row.push(std::mem::take(&mut cell)),
            '\n' | '\r' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut cell));
                all.push(std::mem::take(&mut row));
            }
            _ => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        all.push(row);
    }
    let next_row = if all.len() > start + max_rows {
        Some(start + max_rows)
    } else {
        None
    };
    TableRows {
        rows: all.into_iter().skip(start).take(max_rows).collect(),
        next_row,
    }
}

// ---- preview source & chunks (票 #89 = A/C/D backend half; ADR-0004) ----
//
// These assert the *backend* contract only: disk-first byte chunks with a
// UTF-8 boundary cut and an honest `eof`, container formats served from the
// extracted body (`extract`), and the index-time snapshot as the fallback for
// unreadable / non-UTF-8 files (`snapshot` + reason). The chunk continuation,
// source note and hit navigation are frontend concerns (UI changes are not
// manually tested per the 2026-12-09 standing order).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexer::Indexer;
    use crate::registry::{FileRecord, FileStatus};
    use crate::schema::{build_schema, register_tokenizers};
    use tantivy::Index;

    /// A unique scratch directory for real files on disk (never `~/.rstxt/`).
    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rstxt-core-preview-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A real temp index holding `files` (path → body); together with
    /// [`scratch`] the tests run the same disk + `get_stored_content` chain the
    /// adapters run. Never touches the real `~/.rstxt/`.
    fn preview_reader(tag: &str, files: &[(&str, &str)]) -> tantivy::IndexReader {
        let root = std::env::temp_dir().join(format!("rstxt-core-preview-index-{}-{tag}", std::process::id()));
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

    #[test]
    fn disk_preview_streams_chunks_cut_on_utf8_boundaries() {
        let dir = scratch("chunks");
        let path = dir.join("big.txt");
        // The 3-byte 「中」 straddles the chunk seam: 262 143 ASCII bytes put
        // its first byte exactly at index PREVIEW_CHUNK - 1.
        let head = "a".repeat(PREVIEW_CHUNK - 1);
        let body = format!("{head}中文x tail\n");
        std::fs::write(&path, &body).unwrap();
        let reader = preview_reader("chunks-index", &[]);
        let p = path.to_string_lossy().to_string();

        let first = preview_of(&reader, &p, None);
        assert_eq!(first.source, PreviewSource::Disk);
        assert!(!first.eof, "more than one chunk to come");
        assert_eq!(first.reason, None);
        let text = first.text.expect("disk text");
        assert_eq!(
            text.len(),
            PREVIEW_CHUNK - 1,
            "the cut walks back off the seam so no char is split"
        );
        let next = first.next_offset.expect("a non-eof chunk names the next offset");
        assert_eq!(next, (PREVIEW_CHUNK - 1) as u64, "resume *at* the cut, not past it");

        let second = preview_of(&reader, &p, Some(next));
        assert_eq!(second.source, PreviewSource::Disk);
        assert!(second.eof);
        assert_eq!(second.next_offset, None);
        let rest = second.text.expect("disk text");
        assert!(rest.starts_with("中文x"), "{rest:?}");
        assert_eq!(format!("{text}{rest}"), body, "no byte lost or doubled at the seam");
    }

    #[test]
    fn disk_preview_reports_eof_when_the_file_ends_on_the_chunk_boundary() {
        let dir = scratch("exact");
        let path = dir.join("exact.txt");
        std::fs::write(&path, "x".repeat(PREVIEW_CHUNK * 2)).unwrap();
        let reader = preview_reader("exact-index", &[]);
        let p = path.to_string_lossy().to_string();

        let first = preview_of(&reader, &p, None);
        assert_eq!(first.next_offset, Some(PREVIEW_CHUNK as u64));
        assert!(!first.eof);

        let second = preview_of(&reader, &p, first.next_offset);
        assert!(second.eof, "the last byte of the file is in this chunk");
        assert_eq!(second.next_offset, None, "no third, empty request needed");
        let total = first.text.unwrap().len() + second.text.unwrap().len();
        assert_eq!(total, PREVIEW_CHUNK * 2);
    }

    #[test]
    fn unreadable_disk_file_falls_back_to_the_snapshot_one_shot() {
        // Nothing on disk at this path: the index body is all we have.
        let dir = scratch("ghost");
        let p = dir.join("ghost.txt").to_string_lossy().to_string();

        let empty = preview_reader("ghost-empty", &[]);
        let out = preview_of(&empty, &p, None);
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::Unreadable));
        assert!(out.eof);
        assert_eq!(out.next_offset, None);
        assert_eq!(out.text, None, "no index row → the UI shows 「无法读取文件内容」");

        let body = "indexed body 中文\n".to_string();
        let reader = preview_reader("ghost-indexed", &[(&p, &body)]);
        let out = preview_of(&reader, &p, Some(42));
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::Unreadable));
        assert_eq!(out.next_offset, None);
        assert_eq!(out.text.as_deref(), Some(body.as_str()), "whole body, one shot");
    }

    #[test]
    fn non_utf8_bytes_fall_back_to_the_decoded_snapshot() {
        let dir = scratch("gbk");
        let path = dir.join("gbk.txt");
        // GBK for 「中文」 — invalid UTF-8; the decode pipeline turns it into
        // the indexed body, which is exactly what the preview must show.
        std::fs::write(&path, [0xD6u8, 0xD0, 0xCE, 0xC4]).unwrap();
        let p = path.to_string_lossy().to_string();
        let body = "中文".to_string();
        let reader = preview_reader("gbk-index", &[(&p, &body)]);

        let out = preview_of(&reader, &p, None);
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::NonUtf8));
        assert!(out.eof);
        assert_eq!(out.next_offset, None);
        assert_eq!(out.text.as_deref(), Some("中文"), "the decoded text, not mojibake");
    }

    #[test]
    fn invalid_utf8_on_a_later_chunk_replaces_everything_with_the_snapshot() {
        let dir = scratch("late");
        let path = dir.join("late.txt");
        let mut bytes = vec![b'a'; PREVIEW_CHUNK + 1];
        bytes.push(0xFF);
        bytes.extend_from_slice(b"tail");
        std::fs::write(&path, &bytes).unwrap();
        let p = path.to_string_lossy().to_string();
        let body = "snapshot replacement 中文".to_string();
        let reader = preview_reader("late-index", &[(&p, &body)]);

        let first = preview_of(&reader, &p, None);
        assert_eq!(first.source, PreviewSource::Disk);
        let next = first.next_offset.unwrap();

        let second = preview_of(&reader, &p, Some(next));
        assert_eq!(second.source, PreviewSource::Snapshot);
        assert_eq!(second.reason, Some(PreviewReason::NonUtf8));
        assert!(second.eof);
        assert_eq!(second.next_offset, None);
        assert_eq!(second.text.as_deref(), Some(body.as_str()));
    }

    #[test]
    fn container_formats_serve_the_indexed_extract_and_ignore_disk_bytes() {
        let dir = scratch("extract");
        for name in [
            "report.pdf",
            "report.docx",
            "deck.pptx",
            "report.doc",
            "deck.ppt",
            "book.xlsx",
            "old.xls",
        ] {
            let path = dir.join(name);
            // Real container bytes on disk are binary; the preview must not
            // read them — for these formats the extract *is* the readable text.
            std::fs::write(&path, b"%PDF-1.7 binary \xFF\xFE").unwrap();
            let p = path.to_string_lossy().to_string();
            let body = format!("{name} 的抽取正文\n");
            let reader = preview_reader("extract-index", &[(&p, &body)]);

            let out = preview_of(&reader, &p, None);
            assert_eq!(out.source, PreviewSource::Extract, "{name}");
            assert_eq!(out.reason, None, "{name}");
            assert!(out.eof, "{name}");
            assert_eq!(out.next_offset, None, "{name}");
            assert_eq!(out.text.as_deref(), Some(body.as_str()), "{name}");
        }
    }

    #[test]
    fn delimited_sheets_stay_on_the_disk_path_even_when_the_index_is_stale() {
        let dir = scratch("csv");
        let path = dir.join("data.csv");
        std::fs::write(&path, "fresh,磁盘,内容\n").unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("csv-index", &[(&p, "stale,索引,旧文\n")]);

        let out = preview_of(&reader, &p, None);
        assert_eq!(out.source, PreviewSource::Disk, "csv is line-oriented text");
        assert_eq!(out.text.as_deref(), Some("fresh,磁盘,内容\n"), "disk wins over the index");
    }

    #[test]
    fn preview_hint_is_the_single_source_of_truth_for_disk_text_and_extract() {
        // #349: hint consumed by the UI before the first preview response must
        // agree with the actual preview_of source for every supported format.
        let cases: &[(&str, &str, bool, bool, bool)] = &[
            // (name, category, can_table, disk_text, is_pdf)
            ("a.et", "sheet", true, false, false),
            ("a.xls", "sheet", true, false, false),
            ("a.xlsx", "sheet", true, false, false),
            ("a.csv", "sheet", true, true, false),
            ("a.tsv", "sheet", true, true, false),
            ("a.pdf", "pdf", false, false, true),
            ("a.docx", "word", false, false, false),
            ("a.txt", "text", false, true, false),
            ("a.md", "text", false, true, false),
            ("a.rs", "code", false, true, false),
        ];
        let dir = scratch("preview-hint");
        for (name, category, can_table, disk_text, is_pdf) in cases {
            let path = dir.join(name);
            std::fs::write(&path, "磁盘原文\n").unwrap();
            let p = path.to_string_lossy().to_string();
            let body = format!("{name} 的抽取正文\n");
            let reader = preview_reader("hint-index", &[(&p, &body)]);

            assert_eq!(
                preview_hint(&p),
                PreviewHint {
                    category,
                    can_table: *can_table,
                    disk_text: *disk_text,
                    is_pdf: *is_pdf,
                },
                "{name}"
            );
            let out = preview_of(&reader, &p, None);
            assert_eq!(
                out.source,
                if *disk_text { PreviewSource::Disk } else { PreviewSource::Extract },
                "{name}: preview_of must follow serves_disk_text"
            );
            assert_eq!(out.disk_text, *disk_text, "{name}: core Preview carries the hint");
        }
        // Snapshots keep the path's disk_text classification: delimited text
        // stays disk-backed, a binary workbook snapshot does not (#349).
        let table_reader = preview_reader("hint-table-index", &[]);
        let csv = preview_table_of(
            &TestTableParser,
            &table_reader,
            &dir.join("a.csv").to_string_lossy(),
            None,
        );
        assert_eq!(csv.source, PreviewSource::Disk);
        assert!(csv.disk_text);
        let et = preview_table_of(
            &TestTableParser,
            &table_reader,
            &dir.join("a.et").to_string_lossy(),
            None,
        );
        assert_eq!(et.source, PreviewSource::Snapshot);
        assert!(!et.disk_text);
    }

    // ---- table preview seam (票 #305/#311): same taxonomy, one pipeline ----

    fn table_grid(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter()
            .map(|row| row.iter().map(|s| s.to_string()).collect())
            .collect()
    }

    #[test]
    fn table_preview_serves_delimited_text_from_disk() {
        let dir = scratch("table-csv");
        let path = dir.join("名单.csv");
        std::fs::write(&path, "姓名,备注\n张三,\"负责,索引\"\n").unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("table-csv-index", &[]);

        let out = preview_table_of(&TestTableParser, &reader, &p, None);
        assert_eq!(out.source, PreviewSource::Disk, "shared taxonomy with text preview");
        assert_eq!(out.reason, None);
        assert!(out.eof && out.next_offset.is_none());
        assert_eq!(
            out.rows,
            table_grid(&[&["姓名", "备注"], &["张三", "负责,索引"]])
        );
    }

    #[test]
    fn cached_delimited_total_rows_matches_parsed_rows_on_quoted_empty_tail() {
        let dir = scratch("table-empty-quoted-tail");
        let reader = preview_reader("table-empty-quoted-tail-index", &[]);
        let cache = TablePreviewCache::default();

        for (name, body, expected_rows) in [
            ("only-quoted.csv", "\"\"", 0),
            ("quoted-tail.csv", "a,b\n\"\"", 1),
            ("unterminated.csv", "a,b\nc,d", 2),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, body).unwrap();
            let p = path.to_string_lossy().to_string();
            let out = preview_table_cached(&TestTableParser, &reader, &p, None, &cache);
            assert_eq!(out.rows.len(), expected_rows, "{name}: parsed rows");
            assert_eq!(out.total_rows, Some(expected_rows), "{name}: total_rows agrees");
        }
    }

    #[test]
    fn table_preview_windows_advance_by_offset_and_end_exactly_at_eof() {
        let dir = scratch("table-window");
        let path = dir.join("big.csv");
        let body: String = (0..TABLE_WINDOW_ROWS + 2)
            .map(|i| format!("r{i},v{i}\n"))
            .collect();
        std::fs::write(&path, &body).unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("table-window-index", &[]);

        let first = preview_table_of(&TestTableParser, &reader, &p, None);
        assert_eq!(first.source, PreviewSource::Disk);
        assert_eq!(first.rows.len(), TABLE_WINDOW_ROWS);
        assert!(!first.eof);
        assert_eq!(first.next_offset, Some(TABLE_WINDOW_ROWS as u64));

        let second = preview_table_of(&TestTableParser, &reader, &p, first.next_offset);
        assert_eq!(second.rows.len(), 2);
        assert!(second.eof && second.next_offset.is_none());
        assert_eq!(second.rows[0], ["r500".to_string(), "v500".to_string()]);

        let past = preview_table_of(&TestTableParser, &reader, &p, Some(10_000));
        assert!(past.rows.is_empty() && past.eof && past.next_offset.is_none());
    }

    #[test]
    fn table_preview_reparses_a_workbook_from_disk_as_extract() {
        // ADR-0004: the table view reparses the container from disk rather
        // than reusing the stored body; the seam reports that as `extract`.
        let dir = scratch("table-xlsx");
        let path = dir.join("book.xlsx");
        std::fs::write(&path, "TESTXLSX\n编号\t姓名\n1\t张伟\n").unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("table-xlsx-index", &[(&p, "stored,body\n")]);

        let out = preview_table_of(&TestTableParser, &reader, &p, None);
        assert_eq!(out.source, PreviewSource::Extract);
        assert_eq!(out.reason, None);
        assert!(out.eof && out.next_offset.is_none());
        assert_eq!(out.rows, table_grid(&[&["编号", "姓名"], &["1", "张伟"]]));
    }

    #[test]
    fn table_preview_windows_the_snapshot_with_the_shared_reason() {
        let dir = scratch("table-ghost");
        let p = dir.join("gone.xlsx").to_string_lossy().to_string();
        let body = "编号\t姓名\n1\t张三\n";
        let reader = preview_reader("table-ghost-index", &[(&p, body)]);

        let out = preview_table_of(&TestTableParser, &reader, &p, None);
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::Unreadable));
        assert!(out.eof && out.next_offset.is_none());
        assert_eq!(out.rows, table_grid(&[&["编号", "姓名"], &["1", "张三"]]));

        // Snapshots window too — a body past one window keeps advancing.
        let big: String = (0..TABLE_WINDOW_ROWS + 1)
            .map(|i| format!("r{i}\t索引\n"))
            .collect();
        let p2 = dir.join("gone-big.xlsx").to_string_lossy().to_string();
        let reader2 = preview_reader("table-ghost-big-index", &[(&p2, &big)]);
        let first = preview_table_of(&TestTableParser, &reader2, &p2, None);
        assert_eq!(first.source, PreviewSource::Snapshot);
        assert_eq!(first.rows.len(), TABLE_WINDOW_ROWS);
        assert_eq!(first.next_offset, Some(TABLE_WINDOW_ROWS as u64));

        // Nothing on disk and nothing in the index: empty grid, same honesty.
        let missing = dir.join("never.xlsx").to_string_lossy().to_string();
        let out = preview_table_of(&TestTableParser, &reader, &missing, None);
        assert!(out.rows.is_empty() && out.eof);
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::Unreadable));
    }

    #[test]
    fn table_preview_non_utf8_csv_windows_the_decoded_snapshot() {
        let dir = scratch("table-gbk");
        let path = dir.join("gbk.csv");
        std::fs::write(&path, [0xD6u8, 0xD0, 0xCE, 0xC4, b',', b'x']).unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("table-gbk-index", &[(&p, "中文,x\n")]);

        let out = preview_table_of(&TestTableParser, &reader, &p, None);
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::NonUtf8));
        assert_eq!(out.rows, table_grid(&[&["中文", "x"]]));
    }

    #[test]
    fn table_preview_oversize_delimited_file_falls_back_to_the_snapshot() {
        let dir = scratch("table-oversize");
        let path = dir.join("huge.csv");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(TABLE_MAX_FILE_BYTES + 1).unwrap(); // sparse: no bytes written
        drop(file);
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("table-oversize-index", &[(&p, "a,b\n")]);

        let out = preview_table_of(&TestTableParser, &reader, &p, None);
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::Unreadable));
        assert!(out.disk_text, "a delimited snapshot stays disk-text classified");
        assert_eq!(out.rows, table_grid(&[&["a", "b"]]));
    }

    // ---- #338/#331: optional total fields + versioned session cache ----

    #[test]
    fn disk_preview_reports_total_bytes_consistent_with_next_offset() {
        let dir = scratch("total-bytes");
        let path = dir.join("stream.txt");
        let body = format!("{}中文\n", "a".repeat(PREVIEW_CHUNK - 1));
        std::fs::write(&path, &body).unwrap();
        let reader = preview_reader("total-bytes-index", &[]);
        let p = path.to_string_lossy().to_string();

        let first = preview_of(&reader, &p, None);
        assert_eq!(first.total_bytes, Some(body.len() as u64));
        assert_eq!(first.next_offset, Some((PREVIEW_CHUNK - 1) as u64));
        let second = preview_of(&reader, &p, first.next_offset);
        assert_eq!(second.total_bytes, Some(body.len() as u64));
        assert!(second.eof && second.next_offset.is_none());
        assert_eq!(first.text.unwrap().len() as u64 + second.text.unwrap().len() as u64, body.len() as u64);

        // Container formats (extract) and snapshot fallbacks omit total_bytes.
        let pdf = dir.join("doc.pdf");
        std::fs::write(&pdf, b"%PDF").unwrap();
        let pdf_p = pdf.to_string_lossy().to_string();
        let reader2 = preview_reader("total-bytes-extract", &[(&pdf_p, "body")]);
        assert_eq!(preview_of(&reader2, &pdf_p, None).total_bytes, None);
        let missing = dir.join("gone.txt").to_string_lossy().to_string();
        let snap = preview_of(&reader2, &missing, None);
        assert_eq!(snap.source, PreviewSource::Snapshot);
        assert_eq!(snap.total_bytes, None);
    }

    #[test]
    fn table_cache_serves_fifty_windows_from_one_read() {
        let dir = scratch("cache-windows");
        let path = dir.join("big.csv");
        let n = TABLE_WINDOW_ROWS * 50 + 5;
        let body: String = (0..n).map(|i| format!("r{i},v{i}\n")).collect();
        std::fs::write(&path, &body).unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("cache-windows-index", &[]);
        let cache = TablePreviewCache::default();

        for w in 0..50 {
            let start = w * TABLE_WINDOW_ROWS;
            let out = preview_table_cached(&TestTableParser, &reader, &p, Some(start as u64), &cache);
            assert_eq!(out.source, PreviewSource::Disk);
            assert_eq!(out.total_rows, Some(n));
            assert_eq!(out.rows.len(), TABLE_WINDOW_ROWS);
            assert_eq!(out.rows[0], [format!("r{start}"), format!("v{start}")]);
            assert_eq!(out.next_offset, Some((start + TABLE_WINDOW_ROWS) as u64));
            assert!(!out.eof);
        }
        let stats = cache.stats();
        assert_eq!(stats.full_loads, 1, "one disk read for 50 windows");
        assert_eq!(stats.session_hits, 49, "the initial load built the index; 49 later windows were cache hits");
        assert_eq!(stats.sessions, 1);
    }

    #[test]
    fn table_cache_parses_workbook_grid_once_and_slices_later_windows() {
        let dir = scratch("cache-xlsx");
        let path = dir.join("book.xlsx");
        let n = TABLE_WINDOW_ROWS * 3 + 7;
        let body = "TESTXLSX\n".to_string()
            + &(0..n).map(|i| format!("r{i}\tv{i}\n")).collect::<String>();
        std::fs::write(&path, &body).unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("cache-xlsx-index", &[]);
        let cache = TablePreviewCache::default();

        for w in 0..4 {
            let start = w * TABLE_WINDOW_ROWS;
            let out = preview_table_cached(&TestTableParser, &reader, &p, Some(start as u64), &cache);
            assert_eq!(out.source, PreviewSource::Extract);
            assert_eq!(out.total_rows, Some(n));
            assert_eq!(out.next_offset, out.rows.len().checked_add(start).filter(|&next| next < n).map(|next| next as u64));
            if start < n {
                assert_eq!(out.rows[0], [format!("r{start}"), format!("v{start}")]);
            } else {
                assert!(out.rows.is_empty() && out.eof);
            }
        }
        let stats = cache.stats();
        assert_eq!(stats.full_loads, 1, "workbook parsed once");
        assert_eq!(stats.session_hits, 3, "first window built the grid; 3 later windows hit it");
    }

    #[test]
    fn table_cache_invalidates_on_mtime_size_change_and_file_switch() {
        let dir = scratch("cache-invalidation");
        let a = dir.join("a.csv");
        let b = dir.join("b.csv");
        let c = dir.join("c.csv");
        std::fs::write(&a, "a1,x\na2,y\n").unwrap();
        std::fs::write(&b, "b1,z\n").unwrap();
        std::fs::write(&c, "c1,w\n").unwrap();
        let (pa, pb, pc) = (
            a.to_string_lossy().to_string(),
            b.to_string_lossy().to_string(),
            c.to_string_lossy().to_string(),
        );
        let reader = preview_reader("cache-invalidation-index", &[]);
        let cache = TablePreviewCache::new(TableCacheLimits {
            max_sessions: 2,
            ..Default::default()
        });

        let first = preview_table_cached(&TestTableParser, &reader, &pa, None, &cache);
        assert_eq!(first.rows[0][0], "a1");
        assert_eq!(first.total_rows, Some(2));
        assert_eq!(cache.stats().full_loads, 1);

        // Same byte length, newer mtime → (path, mtime, size) version changes.
        let old_mtime = std::fs::metadata(&a).unwrap().modified().unwrap();
        std::fs::write(&a, "A1,x\nA2,y\n").unwrap();
        let newer = old_mtime + Duration::from_secs(5);
        std::fs::File::options().write(true).open(&a).unwrap().set_modified(newer).unwrap();
        let changed = preview_table_cached(&TestTableParser, &reader, &pa, None, &cache);
        assert_eq!(changed.rows[0][0], "A1", "mtime change invalidates the session");
        assert_eq!(cache.stats().full_loads, 2);
        assert_eq!(cache.stats().sessions, 1, "old version of the same path is dropped");

        // Size change → new content and new total_rows.
        std::fs::write(&a, "A1,x\nA2,y\nA3,z\n").unwrap();
        let grown = preview_table_cached(&TestTableParser, &reader, &pa, None, &cache);
        assert_eq!(grown.total_rows, Some(3));
        assert_eq!(cache.stats().full_loads, 3);

        // Switching files stays within the session LRU and never leaks old content.
        let out_b = preview_table_cached(&TestTableParser, &reader, &pb, None, &cache);
        assert_eq!(out_b.rows[0][0], "b1");
        assert_eq!(cache.stats().sessions, 2);
        let out_c = preview_table_cached(&TestTableParser, &reader, &pc, None, &cache);
        assert_eq!(out_c.rows[0][0], "c1");
        assert!(cache.stats().sessions <= 2, "LRU never exceeds max_sessions");
        let out_a = preview_table_cached(&TestTableParser, &reader, &pa, None, &cache);
        assert_eq!(out_a.rows[0][0], "A1");
        assert_eq!(out_a.total_rows, Some(3));
    }

    #[test]
    fn table_cache_budget_fallback_is_bounded_and_reports_unknown_total() {
        let limits = TableCacheLimits {
            max_sessions: 2,
            max_grid_rows: 4,
            max_session_bytes: 1024 * 1024,
            max_index_rows: 4,
            max_index_bytes: 1024,
            max_fallback_windows: 2,
        };
        let dir = scratch("cache-budget");
        let xlsx = dir.join("book.xlsx");
        let body = "TESTXLSX\n".to_string()
            + &(0..20).map(|i| format!("r{i}\tv{i}\n")).collect::<String>();
        std::fs::write(&xlsx, &body).unwrap();
        let px = xlsx.to_string_lossy().to_string();
        let reader = preview_reader("cache-budget-index", &[]);
        let cache = TablePreviewCache::new(limits);

        let first = preview_table_cached(&TestTableParser, &reader, &px, None, &cache);
        assert_eq!(first.source, PreviewSource::Extract);
        assert_eq!(first.total_rows, None, "over grid budget → total_rows unknown");
        assert_eq!(first.rows.len(), 20);
        let again = preview_table_cached(&TestTableParser, &reader, &px, Some(0), &cache);
        assert_eq!(again.rows, first.rows);
        assert_eq!(cache.stats().fallback_hits, 1, "window LRU hit on repeated window");
        for start in 0..10 {
            let out = preview_table_cached(&TestTableParser, &reader, &px, Some(start), &cache);
            assert_eq!(out.rows[0][0], format!("r{start}"));
        }
        assert!(cache.stats().fallback_windows <= 2, "fallback windows stay bounded");
        assert!(cache.stats().sessions <= 2);

        let csv = dir.join("many.csv");
        std::fs::write(&csv, (0..20).map(|i| format!("r{i},v{i}\n")).collect::<String>()).unwrap();
        let pc = csv.to_string_lossy().to_string();
        let out = preview_table_cached(&TestTableParser, &reader, &pc, None, &cache);
        assert_eq!(out.source, PreviewSource::Disk);
        assert_eq!(out.total_rows, None, "over row-index budget → total_rows unknown");
        assert_eq!(out.rows.len(), 20);
        assert_eq!(out.rows[0], ["r0", "v0"]);
    }

    #[test]
    fn table_cache_handles_concurrent_window_requests() {
        use std::sync::Arc;
        let dir = scratch("cache-concurrent");
        let path = dir.join("many.csv");
        let n = TABLE_WINDOW_ROWS * 4;
        std::fs::write(&path, (0..n).map(|i| format!("r{i},v{i}\n")).collect::<String>()).unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("cache-concurrent-index", &[]);
        let cache = Arc::new(TablePreviewCache::default());

        let handles: Vec<_> = (0..16)
            .map(|k| {
                let reader = reader.clone();
                let p = p.clone();
                let cache = cache.clone();
                std::thread::spawn(move || {
                    let start = k * 37;
                    let out = preview_table_cached(&TestTableParser, &reader, &p, Some(start), &cache);
                    assert_eq!(out.rows[0][0], format!("r{start}"));
                    assert_eq!(out.total_rows, Some(n));
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert!(cache.stats().sessions <= 2);

        // Session expiry: once the file is replaced, subsequent window
        // requests must see the new version. A version change that genuinely
        // overlaps an in-flight old-version parse is covered deterministically
        // by table_cache_stale_parse_does_not_evict_current_session below.
        let old_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, (0..n).map(|i| format!("N{i},v{i}\n")).collect::<String>()).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old_mtime + Duration::from_secs(5))
            .unwrap();
        let handles: Vec<_> = (0..16)
            .map(|k| {
                let reader = reader.clone();
                let p = p.clone();
                let cache = cache.clone();
                std::thread::spawn(move || {
                    let start = k * 37;
                    let out = preview_table_cached(&TestTableParser, &reader, &p, Some(start), &cache);
                    assert_eq!(out.rows[0][0], format!("N{start}"), "expired session must not leak");
                    assert_eq!(out.total_rows, Some(n));
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert!(cache.stats().sessions <= 2);
    }

    #[test]
    fn table_version_uses_rootset_identity() {
        let a = TableFileVersion {
            path: std::path::PathBuf::from("data/./a.csv/"),
            mtime_nanos: 42,
            size: 7,
        };
        let b = TableFileVersion {
            path: std::path::PathBuf::from("data/a.csv"),
            mtime_nanos: 42,
            size: 7,
        };
        assert_eq!(a, b, "rootset::same-equivalent spellings share one version");
        let changed = TableFileVersion { mtime_nanos: 43, ..b.clone() };
        assert_ne!(a, changed, "mtime still invalidates the version");

        #[cfg(windows)]
        {
            let verbatim = TableFileVersion {
                path: std::path::PathBuf::from(r"\\?\D:\Docs\a.csv"),
                mtime_nanos: 42,
                size: 7,
            };
            let ordinary = TableFileVersion {
                path: std::path::PathBuf::from(r"D:\docs\A.csv"),
                mtime_nanos: 42,
                size: 7,
            };
            assert_eq!(verbatim, ordinary, "verbatim and case variants share one version");
        }
    }

    #[test]
    fn table_cache_stale_parse_does_not_evict_current_session() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{mpsc, Arc};

        /// Stalls the first row-index parse between reading the old disk text
        /// and installing its session, so the version change deterministically
        /// overlaps an in-flight load.
        struct BlockingOffsetsParser {
            started: mpsc::Sender<()>,
            release: mpsc::Receiver<()>,
            first: AtomicBool,
        }

        impl TableWindowParser for BlockingOffsetsParser {
            fn delimiter_for_ext(&self, ext: &str) -> Option<char> {
                TestTableParser.delimiter_for_ext(ext)
            }
            fn delimited_rows_window(
                &self,
                text: &str,
                delim: char,
                start: usize,
                max_rows: usize,
            ) -> TableRows {
                TestTableParser.delimited_rows_window(text, delim, start, max_rows)
            }
            fn workbook_rows_window(
                &self,
                bytes: &[u8],
                ext: &str,
                start: usize,
                max_rows: usize,
                timeout: Duration,
            ) -> Option<TableRows> {
                TestTableParser.workbook_rows_window(bytes, ext, start, max_rows, timeout)
            }
            fn delimited_row_offsets(
                &self,
                text: &str,
                delim: char,
                max_rows: usize,
                max_bytes: usize,
            ) -> Option<Vec<(usize, usize)>> {
                if self.first.swap(false, Ordering::SeqCst) {
                    let _ = self.started.send(());
                    let _ = self.release.recv_timeout(Duration::from_secs(10));
                }
                TestTableParser.delimited_row_offsets(text, delim, max_rows, max_bytes)
            }
            fn workbook_rows_all(
                &self,
                bytes: &[u8],
                ext: &str,
                timeout: Duration,
                max_rows: usize,
                max_bytes: usize,
            ) -> WorkbookGrid {
                TestTableParser.workbook_rows_all(bytes, ext, timeout, max_rows, max_bytes)
            }
        }

        let dir = scratch("cache-stale-session");
        let path = dir.join("many.csv");
        let n = 4;
        std::fs::write(&path, (0..n).map(|i| format!("O{i},v{i}\n")).collect::<String>()).unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("cache-stale-session-index", &[]);
        let cache = Arc::new(TablePreviewCache::default());
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let parser = BlockingOffsetsParser {
            started: started_tx,
            release: release_rx,
            first: AtomicBool::new(true),
        };

        let s = cache.clone();
        let reader_old = reader.clone();
        let p_old = p.clone();
        let old = std::thread::spawn(move || {
            preview_table_cached(&parser, &reader_old, &p_old, Some(0), &s)
        });

        // The old load has read O0..O3 and is blocked before installing its
        // session. Replace the file underneath it now.
        started_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("old parse is blocked on the old version");
        let old_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, (0..n).map(|i| format!("N{i},v{i}\n")).collect::<String>()).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old_mtime + Duration::from_secs(5))
            .unwrap();

        // A newer load installs the N0..N3 session while the old parse is
        // still in flight.
        let fresh = preview_table_cached(&TestTableParser, &reader, &p, Some(0), &cache);
        assert_eq!(fresh.rows[0][0], "N0");
        assert_eq!(cache.stats().sessions, 1);
        let loads_before = cache.stats().full_loads;

        // Let the stale parse finish; it must not evict the current session.
        release_tx.send(()).expect("release the old parse");
        let stale = old.join().unwrap();
        assert_eq!(stale.rows[0][0], "O0", "in-flight request keeps its own version");
        assert_eq!(cache.stats().sessions, 1, "stale parse must not displace the current session");
        let after = preview_table_cached(&TestTableParser, &reader, &p, Some(1), &cache);
        assert_eq!(after.rows[0][0], "N1");
        assert_eq!(
            cache.stats().full_loads, loads_before,
            "current session survives the late stale parse"
        );
    }

    #[test]
    fn table_cache_delimited_index_over_session_budget_uses_bounded_fallback() {
        // Offsets fit max_index_bytes, but text + offsets * 16 exceeds the
        // session budget: the DelimitedIndex path must refuse residency and
        // serve windows from the bounded fallback with unknown total_rows.
        let limits = TableCacheLimits {
            max_session_bytes: 256,
            max_index_rows: 1000,
            max_index_bytes: 4096,
            max_fallback_windows: 2,
            ..Default::default()
        };
        let dir = scratch("cache-index-budget");
        let path = dir.join("many.csv");
        let body: String = (0..40).map(|i| format!("r{i:02},v{i:02}\n")).collect();
        std::fs::write(&path, &body).unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("cache-index-budget-index", &[]);
        let cache = TablePreviewCache::new(limits);

        let first = preview_table_cached(&TestTableParser, &reader, &p, None, &cache);
        assert_eq!(first.source, PreviewSource::Disk);
        assert_eq!(first.rows.len(), 40);
        assert_eq!(first.rows[0], ["r00", "v00"]);
        assert_eq!(first.total_rows, None, "over-budget index → total_rows unknown");
        assert_eq!(cache.stats().sessions, 0, "oversized DelimitedIndex must not reside");
        assert!(cache.stats().fallback_windows <= limits.max_fallback_windows);

        let again = preview_table_cached(&TestTableParser, &reader, &p, Some(0), &cache);
        assert_eq!(again.rows, first.rows);
        assert_eq!(again.total_rows, None);
        assert_eq!(cache.stats().sessions, 0);
        let later = preview_table_cached(&TestTableParser, &reader, &p, Some(10), &cache);
        assert_eq!(later.rows[0], ["r10", "v10"]);
        assert_eq!(later.total_rows, None);
    }

    #[test]
    fn table_cache_insert_session_rejects_any_over_budget_variant() {
        let cache = TablePreviewCache::new(TableCacheLimits {
            max_session_bytes: 64,
            ..Default::default()
        });
        let version = TableFileVersion {
            path: PathBuf::from("over.csv"),
            mtime_nanos: 1,
            size: 1,
        };
        let big = "x".repeat(65);
        let over = [
            (CachedTable::Grid(Arc::new(vec![vec![big.clone()]])), "Grid"),
            (
                CachedTable::DelimitedIndex {
                    text: Arc::new("x".repeat(16)),
                    offsets: Arc::new(vec![(0, 4), (4, 8), (8, 12), (12, 16)]),
                },
                "DelimitedIndex",
            ),
            (CachedTable::DelimitedText(Arc::new(big)), "DelimitedText"),
            (CachedTable::WorkbookBytes(Arc::new(vec![b'x'; 65])), "WorkbookBytes"),
        ];
        for (data, label) in over {
            assert!(data.estimated_bytes() > cache.limits().max_session_bytes, "{label} fixture");
            cache.insert_session(Session::new(version.clone(), None, data, None, 1));
            assert_eq!(cache.stats().sessions, 0, "{label} must not reside");
        }

        let fits = CachedTable::DelimitedText(Arc::new("a,b\n".to_string()));
        cache.insert_session(Session::new(version, Some(','), fits, None, 2));
        assert_eq!(cache.stats().sessions, 1, "within-budget session still resides");
    }

    #[test]
    fn table_cache_over_budget_delimited_text_and_workbook_bytes_fall_back() {
        let limits = TableCacheLimits {
            max_session_bytes: 128,
            max_index_bytes: 16, // forces the DelimitedText path
            max_fallback_windows: 2,
            ..Default::default()
        };
        let dir = scratch("cache-text-budget");
        let csv = dir.join("many.csv");
        let body: String = (0..20).map(|i| format!("r{i},v{i}\n")).collect();
        std::fs::write(&csv, &body).unwrap();
        let pc = csv.to_string_lossy().to_string();
        let reader = preview_reader("cache-text-budget-index", &[]);
        let cache = TablePreviewCache::new(limits);

        let out = preview_table_cached(&TestTableParser, &reader, &pc, None, &cache);
        assert_eq!(out.source, PreviewSource::Disk);
        assert_eq!(out.rows.len(), 20);
        assert_eq!(out.total_rows, None);
        assert_eq!(cache.stats().sessions, 0, "oversized DelimitedText must not reside");

        let xlsx = dir.join("book.xlsx");
        let bytes = "TESTXLSX\n".to_string()
            + &(0..20).map(|i| format!("r{i}\tv{i}\n")).collect::<String>();
        std::fs::write(&xlsx, &bytes).unwrap();
        let px = xlsx.to_string_lossy().to_string();
        let out = preview_table_cached(&TestTableParser, &reader, &px, None, &cache);
        assert_eq!(out.source, PreviewSource::Extract);
        assert_eq!(out.rows.len(), 20);
        assert_eq!(out.total_rows, None);
        assert_eq!(cache.stats().sessions, 0, "oversized WorkbookBytes must not reside");
    }

    #[test]
    fn table_cache_within_budget_delimited_index_hits_session_without_reread() {
        let limits = TableCacheLimits {
            max_session_bytes: 4096,
            max_fallback_windows: 2,
            ..Default::default()
        };
        let dir = scratch("cache-index-within");
        let path = dir.join("small.csv");
        let body: String = (0..20).map(|i| format!("r{i},v{i}\n")).collect();
        std::fs::write(&path, &body).unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("cache-index-within-index", &[]);
        let cache = TablePreviewCache::new(limits);

        let first = preview_table_cached(&TestTableParser, &reader, &p, None, &cache);
        assert_eq!(first.total_rows, Some(20));
        assert_eq!(cache.stats().sessions, 1);
        assert_eq!(cache.stats().full_loads, 1);

        let second = preview_table_cached(&TestTableParser, &reader, &p, Some(5), &cache);
        assert_eq!(second.rows[0], ["r5", "v5"]);
        assert_eq!(second.total_rows, Some(20));
        assert_eq!(cache.stats().full_loads, 1, "cached window needs no disk re-read");
        assert_eq!(cache.stats().session_hits, 1);
    }

    #[test]
    fn table_cache_evicts_lru_to_keep_total_session_bytes_within_budget() {
        let limits = TableCacheLimits {
            max_sessions: 3,
            max_session_bytes: 600,
            max_fallback_windows: 2,
            ..Default::default()
        };
        let dir = scratch("cache-total-budget");
        let reader = preview_reader("cache-total-budget-index", &[]);
        let cache = TablePreviewCache::new(limits);
        for k in 0..3 {
            let path = dir.join(format!("f{k}.csv"));
            let body: String = (0..20).map(|i| format!("r{i},v{i},pad{k}\n")).collect();
            std::fs::write(&path, &body).unwrap();
            let p = path.to_string_lossy().to_string();
            let out = preview_table_cached(&TestTableParser, &reader, &p, None, &cache);
            assert_eq!(out.total_rows, Some(20));
        }
        let inner = cache.lock();
        let total: usize = inner.sessions.iter().map(|s| s.estimated_bytes).sum();
        assert!(total <= limits.max_session_bytes, "total {total} exceeds budget");
        assert!(!inner.sessions.is_empty(), "current session stays resident");
        assert!(inner.sessions.len() <= limits.max_sessions);
    }

    /// Forces the `WorkbookGrid::Ready` branch with a grid whose estimated
    /// bytes exceed `max_session_bytes`, which the real parser's own budget
    /// check normally prevents. Used to pin the cache's own guard.
    struct OverBudgetGridParser;

    impl TableWindowParser for OverBudgetGridParser {
        fn delimiter_for_ext(&self, ext: &str) -> Option<char> {
            TestTableParser.delimiter_for_ext(ext)
        }

        fn delimited_rows_window(
            &self,
            text: &str,
            delim: char,
            start: usize,
            max_rows: usize,
        ) -> TableRows {
            TestTableParser.delimited_rows_window(text, delim, start, max_rows)
        }

        fn workbook_rows_window(
            &self,
            bytes: &[u8],
            ext: &str,
            start: usize,
            max_rows: usize,
            timeout: Duration,
        ) -> Option<TableRows> {
            // Small windows so a single fallback window fits max_session_bytes / 4.
            TestTableParser.workbook_rows_window(bytes, ext, start, max_rows.min(4), timeout)
        }

        fn delimited_row_offsets(
            &self,
            text: &str,
            delim: char,
            max_rows: usize,
            max_bytes: usize,
        ) -> Option<Vec<(usize, usize)>> {
            TestTableParser.delimited_row_offsets(text, delim, max_rows, max_bytes)
        }

        fn workbook_rows_all(
            &self,
            bytes: &[u8],
            ext: &str,
            timeout: Duration,
            max_rows: usize,
            _max_bytes: usize,
        ) -> WorkbookGrid {
            TestTableParser.workbook_rows_all(bytes, ext, timeout, max_rows, usize::MAX)
        }
    }

    #[test]
    fn table_cache_over_budget_ready_grid_falls_back_without_residency() {
        let limits = TableCacheLimits {
            max_session_bytes: 2048,
            max_fallback_windows: 2,
            ..Default::default()
        };
        let dir = scratch("cache-ready-grid-budget");
        let xlsx = dir.join("book.xlsx");
        let bytes = "TESTXLSX\n".to_string()
            + &(0..20).map(|i| format!("r{i}\tv{i}\n")).collect::<String>();
        std::fs::write(&xlsx, &bytes).unwrap();
        let px = xlsx.to_string_lossy().to_string();
        let reader = preview_reader("cache-ready-grid-budget-index", &[]);
        let cache = TablePreviewCache::new(limits);

        let WorkbookGrid::Ready(rows) =
            OverBudgetGridParser.workbook_rows_all(
                bytes.as_bytes(),
                "xlsx",
                Duration::from_secs(1),
                100,
                limits.max_session_bytes,
            )
        else {
            panic!("expected WorkbookGrid::Ready fixture");
        };
        let grid_bytes: usize = rows.iter().map(|r| estimated_row_bytes(r)).sum();
        assert!(grid_bytes > limits.max_session_bytes, "{grid_bytes} must exceed session budget");

        let first = preview_table_cached(&OverBudgetGridParser, &reader, &px, None, &cache);
        assert_eq!(first.source, PreviewSource::Extract);
        assert_eq!(first.rows.len(), 4);
        assert_eq!(first.rows[0], ["r0", "v0"]);
        assert_eq!(first.next_offset, Some(4));
        assert_eq!(first.total_rows, None, "workbook_fallback does not know total_rows");
        assert_eq!(cache.stats().sessions, 0, "over-budget Ready grid must not reside");
        assert_eq!(cache.stats().fallback_windows, 1);

        let again = preview_table_cached(&OverBudgetGridParser, &reader, &px, None, &cache);
        assert_eq!(again.rows, first.rows);
        assert_eq!(again.source, PreviewSource::Extract);
        assert_eq!(again.total_rows, None);
        assert_eq!(cache.stats().fallback_hits, 1, "bounded fallback window hit");
        assert_eq!(cache.stats().sessions, 0);

        let later = preview_table_cached(&OverBudgetGridParser, &reader, &px, Some(4), &cache);
        assert_eq!(later.rows[0], ["r4", "v4"]);
        assert_eq!(later.total_rows, None);
        assert_eq!(cache.stats().sessions, 0);
    }

    #[test]
    fn table_cache_zero_max_sessions_keeps_no_session_resident() {
        let limits = TableCacheLimits {
            max_sessions: 0,
            max_session_bytes: 4096,
            max_fallback_windows: 2,
            ..Default::default()
        };
        let dir = scratch("cache-zero-sessions");
        let path = dir.join("small.csv");
        std::fs::write(&path, (0..20).map(|i| format!("r{i},v{i}\n")).collect::<String>()).unwrap();
        let p = path.to_string_lossy().to_string();
        let reader = preview_reader("cache-zero-sessions-index", &[]);
        let cache = TablePreviewCache::new(limits);

        let out = preview_table_cached(&TestTableParser, &reader, &p, None, &cache);
        assert_eq!(out.source, PreviewSource::Disk);
        assert_eq!(out.rows.len(), 20);
        assert_eq!(cache.stats().sessions, 0, "max_sessions=0 evicts every session");
    }
}
