//! Spreadsheet extraction (xlsx / xls / et).
//!
//! `.et` is WPS Spreadsheets' save-as name for the BIFF8 `.xls` container
//! (CFB + `Workbook` stream), so it is an alias of the xls path, not a fourth
//! parser (#128).
//!
//! xlsx uses calamine's `worksheet_range_ref` for lazy sheet access: shared
//! strings stay in the workbook and cells are borrowed references, not copies.
//! xls uses `worksheet_range`, which returns owned `Data` — BIFF8 is already
//! fully loaded into memory by calamine's CFB parser, so there is no lazy path
//! to take.
//!
//! Three gates keep a hostile or enormous workbook from taking the scan down:
//! - file size > 50 MiB → declined unread ([`ExtractError::TooLarge`])
//! - wall-clock > 120 s  → abandoned ([`ExtractError::Timeout`])
//! - extracted text > 60 M chars → declined ([`ExtractError::TooLarge`])
//!
//! Those defaults are the production values. [`SheetLimits`] resolves all
//! three once per entry point and lets stress runs / advanced users override
//! them via `RSTXT_SHEET_MAX_FILE_BYTES`, `RSTXT_SHEET_MAX_EXTRACTED_CHARS`
//! and `RSTXT_SHEET_TIMEOUT_SECS` (#271/#300). An override never truncates:
//! an over-limit workbook still fails with `TooLarge` / `Timeout`.
//!
//! None of them truncates: a declined spreadsheet produces no index entry,
//! matching the PDF path's all-or-nothing contract.
//!
//! Rows are tab-joined with every cell keeping its column (#87): an empty
//! cell contributes an empty placeholder, so a line's tab-separated column
//! count always equals the row width calamine reports — never collapsed left.
//!
//! An `.xlsx` holding a CFB/BIFF8 workbook (or the reverse) is a lying
//! extension, not a broken file: the container magic picks the parser (#127),
//! still only xlsx ↔ xls and still inside one timeout budget. That routing, and
//! the encrypted-container verdicts (#129/#130), live in [`crate::container`]:
//! this file only says which parser it declares and runs the parse it is handed.
//! The parser-layer backstop is calamine's own `XlsError::Password`.

use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use calamine::{Reader, ReaderRef, Xls, Xlsx};
use rstxt_core::category::{declared_sheet, SheetFormat};
use rstxt_core::preview::estimated_row_bytes;

use crate::container;
use crate::table::{RowSink, RowsWindow};
use crate::{run_with_timeout, ExtractError, Extracted};

/// Wall-clock ceiling for extracting one workbook.
const SHEET_TIMEOUT: Duration = Duration::from_secs(120);

/// Largest .xlsx workbook read from disk. Oversized workbooks are declined
/// rather than cut — a half-read xlsx/xls is corrupt.
const SHEET_MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;

/// Largest .xls (and `.et`, which dispatches as `SheetFormat::Xls`) workbook.
/// Windows release stress data: 100 MiB xls extracted 50.07M chars in 0.73s
/// with a 690 MiB peak vs the 50 MiB baseline's 380.5 MiB — inside the 2×
/// memory ceiling. 200 MiB xls hit 102.5M chars and a 1612 MiB peak, so it is
/// NOT admitted by default. Per-extension split ruled after #271/#300.
const SHEET_MAX_XLS_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// Character ceiling on the *extracted* text of one workbook. Past it the file
/// is declined, never shortened. Raised from 20M to 60M from measured data:
/// even a 50 MiB xlsx produces 43.86M chars.
const SHEET_MAX_EXTRACTED_CHARS: usize = 60_000_000;

/// The three extraction gates, resolved once per entry point. Defaults are the
/// hard constants above; the env overrides exist for stress runs and advanced
/// users (the same pattern as `crate::pdf::effective_pdf_timeout`), not for
/// the UI — config.toml / settings page are a separate ticket. (#271/#300)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SheetLimits {
    pub(crate) max_file_bytes: u64,
    pub(crate) max_xls_file_bytes: u64,
    pub(crate) max_extracted_chars: usize,
    pub(crate) timeout: Duration,
}

impl SheetLimits {
    /// Resolve from explicit values, falling back to the production constants
    /// when a value is absent or non-positive. Pure so it can be unit-tested
    /// without mutating process-wide env.
    pub(crate) fn resolve(
        max_file_bytes: Option<u64>,
        max_extracted_chars: Option<usize>,
        timeout_secs: Option<u64>,
    ) -> Self {
        let bytes = max_file_bytes.filter(|&v| v > 0);
        Self {
            max_file_bytes: bytes.unwrap_or(SHEET_MAX_FILE_BYTES),
            max_xls_file_bytes: bytes.unwrap_or(SHEET_MAX_XLS_FILE_BYTES),
            max_extracted_chars: max_extracted_chars
                .filter(|&v| v > 0)
                .unwrap_or(SHEET_MAX_EXTRACTED_CHARS),
            timeout: timeout_secs
                .filter(|&v| v > 0)
                .map(Duration::from_secs)
                .unwrap_or(SHEET_TIMEOUT),
        }
    }

    /// The byte ceiling for one declared workbook format. An explicit env
    /// override applies to every format; otherwise xls/et get their own limit.
    pub(crate) fn max_file_bytes_for(&self, declared: SheetFormat) -> u64 {
        match declared {
            SheetFormat::Xlsx => self.max_file_bytes,
            SheetFormat::Xls => self.max_xls_file_bytes,
        }
    }

    /// The values a real extraction runs under: defaults + env overrides.
    pub(crate) fn from_env() -> Self {
        Self::resolve(
            env_value("RSTXT_SHEET_MAX_FILE_BYTES"),
            env_value("RSTXT_SHEET_MAX_EXTRACTED_CHARS"),
            env_value("RSTXT_SHEET_TIMEOUT_SECS"),
        )
    }
}

fn env_value<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok().and_then(|s| s.parse().ok())
}

// ---- public entry points (called from dispatch.rs) ----

/// Does this path name a binary workbook (xlsx/xls/et)? The registry asks this
/// before routing a `Category::Sheet` path here — `ods`/`numbers` are the same
/// category and have no extractor.
pub(crate) fn is_workbook(path: &Path) -> bool {
    declared_sheet(path).is_some()
}

pub(crate) fn extract_sheet_file(path: &Path) -> Result<Extracted, ExtractError> {
    extract_sheet_file_with_password(path, None)
}

/// #130: file entry point with an unlock password.
pub(crate) fn extract_sheet_file_with_password(
    path: &Path,
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    let limits = SheetLimits::from_env();
    let kind = declared_kind(path)?;
    if std::fs::metadata(path)?.len() > limits.max_file_bytes_for(kind) {
        return Err(ExtractError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    extract_workbook(
        &bytes,
        kind,
        limits.max_extracted_chars,
        limits.timeout,
        password,
    )
}

pub(crate) fn extract_sheet_bytes(bytes: &[u8], path: &Path) -> Result<Extracted, ExtractError> {
    extract_sheet_bytes_with_password(bytes, path, None)
}

/// #130: in-memory entry point with an unlock password.
pub(crate) fn extract_sheet_bytes_with_password(
    bytes: &[u8],
    path: &Path,
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    let limits = SheetLimits::from_env();
    let kind = declared_kind(path)?;
    extract_workbook(
        bytes,
        kind,
        limits.max_extracted_chars,
        limits.timeout,
        password,
    )
}

/// The declared kind, or `Unsupported` when no workbook extractor owns the
/// path (`ods`/`numbers` — same category, no parser).
fn declared_kind(path: &Path) -> Result<SheetFormat, ExtractError> {
    declared_sheet(path).ok_or(ExtractError::Unsupported)
}

/// Admit the container and parse it on one worker thread under one wall-clock
/// budget.
///
/// [`container::admit`] owns everything before the parse: the encrypted
/// verdicts and the xlsx ↔ xls swap (#127/#129/#130). It runs **on the
/// worker**, not on the caller: admission can decrypt, and decryption is
/// file-controlled work (the KDF iteration count comes from the file), so it
/// belongs under the same budget as the parser it feeds (#149). One file costs
/// one worker and one budget, and a routed parse never nests a second worker.
fn extract_workbook(
    bytes: &[u8],
    declared: SheetFormat,
    max_chars: usize,
    timeout: Duration,
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    spawn_parse(
        bytes.to_vec(),
        declared,
        max_chars,
        timeout,
        password.map(str::to_string),
    )
}

/// Admit + parse on the worker thread, abandoned after `timeout`.
///
/// The closure owns everything the parse needs, so this is exactly one call to
/// [`run_with_timeout`] — the shared gate already returns `Timeout` for an
/// already-expired budget without starting the worker, which is what keeps a
/// caller-abandoned decryption from running to completion (#117).
fn spawn_parse(
    input: Vec<u8>,
    declared: SheetFormat,
    max_chars: usize,
    timeout: Duration,
    password: Option<String>,
) -> Result<Extracted, ExtractError> {
    run_with_timeout(
        move || {
            let admitted = container::admit(&input, declared, password.as_deref())?;
            match admitted.kind {
                SheetFormat::Xlsx => xlsx_bytes_to_text(admitted.bytes(), max_chars),
                SheetFormat::Xls => xls_bytes_to_text(admitted.bytes(), max_chars),
            }
        },
        timeout,
    )
}

// ---- xlsx (OOXML, lazy sheet access) ----

#[cfg(test)]
fn extract_xlsx_file(path: &Path) -> Result<Extracted, ExtractError> {
    let bytes = std::fs::read(path)?;
    let limits = SheetLimits::from_env();
    extract_xlsx_within(&bytes, limits.max_extracted_chars, limits.timeout)
}

#[cfg(test)]
fn extract_xlsx_within(
    bytes: &[u8],
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    extract_workbook(bytes, SheetFormat::Xlsx, max_chars, timeout, None)
}

/// Parse one OOXML workbook. No thread, no gates: the caller owns both.
fn xlsx_bytes_to_text(input: &[u8], max_chars: usize) -> Result<Extracted, ExtractError> {
    // calamine has no cancellation point, so this parse always runs on the
    // worker thread `extract_workbook` starts.
    let mut workbook = Xlsx::new(Cursor::new(input))
        .map_err(|e: calamine::XlsxError| ExtractError::Parse(e.to_string()))?;
    let mut text = String::new();
    for sheet_name in workbook.sheet_names() {
        let range = workbook
            .worksheet_range_ref(&sheet_name)
            .map_err(|e| ExtractError::Parse(e.to_string()))?;
        for row in range.rows() {
            text.push_str(&xlsx_row_line(row));
            text.push('\n');
        }
    }
    if text.chars().count() > max_chars {
        return Err(ExtractError::TooLarge);
    }
    Ok(Extracted {
        text,
        truncated: false,
        no_text_layer: false,
    })
}

// ---- xls (BIFF8 / CFB, full-load — already in memory) ----

#[cfg(test)]
fn extract_xls_file(path: &Path) -> Result<Extracted, ExtractError> {
    let bytes = std::fs::read(path)?;
    let limits = SheetLimits::from_env();
    extract_xls_within(&bytes, limits.max_extracted_chars, limits.timeout)
}

#[cfg(test)]
fn extract_xls_within(
    bytes: &[u8],
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    extract_workbook(bytes, SheetFormat::Xls, max_chars, timeout, None)
}

/// Parse one BIFF8 workbook. No thread, no gates: the caller owns both.
fn xls_bytes_to_text(input: &[u8], max_chars: usize) -> Result<Extracted, ExtractError> {
    let mut workbook = Xls::new(Cursor::new(input)).map_err(xls_error)?;
    let mut text = String::new();
    for sheet_name in workbook.sheet_names() {
        let range = workbook
            .worksheet_range(&sheet_name)
            .map_err(xls_error)?;
        for row in range.rows() {
            text.push_str(&xls_row_line(row));
            text.push('\n');
        }
    }
    if text.chars().count() > max_chars {
        return Err(ExtractError::TooLarge);
    }
    Ok(Extracted {
        text,
        truncated: false,
        no_text_layer: false,
    })
}

// ---- row windows for the table preview (#90) ----

/// A `[start, start + max_rows)` slice of an xlsx workbook, cell by cell.
///
/// One extra row past the window is probed to tell "more rows" from eof; it
/// is dropped, only [`RowsWindow::next_row`] remembers it exists. Rows before
/// `start` are skipped without materializing their cells, so a 65k-row sheet
/// never builds 65k row vecs just to show its middle.
pub(crate) fn xlsx_rows_window(
    bytes: &[u8],
    start: usize,
    max_rows: usize,
    timeout: Duration,
) -> Result<RowsWindow, ExtractError> {
    windowed(timeout, bytes, move |input, cancel| {
        let mut workbook = Xlsx::new(Cursor::new(input))
            .map_err(|e: calamine::XlsxError| ExtractError::Parse(e.to_string()))?;
        let mut sink = RowSink::new(start, max_rows);
        'sheets: for sheet_name in workbook.sheet_names() {
            let range = workbook
                .worksheet_range_ref(&sheet_name)
                .map_err(|e| ExtractError::Parse(e.to_string()))?;
            for row in range.rows() {
                if cancel.load(Ordering::Relaxed) {
                    return Err(ExtractError::Timeout);
                }
                if !sink.row(xlsx_row_cells(row)) {
                    break 'sheets;
                }
            }
        }
        Ok(sink.finish())
    })
}

/// The xls twin of [`xlsx_rows_window`].
pub(crate) fn xls_rows_window(
    bytes: &[u8],
    start: usize,
    max_rows: usize,
    timeout: Duration,
) -> Result<RowsWindow, ExtractError> {
    windowed(timeout, bytes, move |input, cancel| {
        let mut workbook = Xls::new(Cursor::new(input)).map_err(xls_error)?;
        let mut sink = RowSink::new(start, max_rows);
        'sheets: for sheet_name in workbook.sheet_names() {
            let range = workbook.worksheet_range(&sheet_name).map_err(xls_error)?;
            for row in range.rows() {
                if cancel.load(Ordering::Relaxed) {
                    return Err(ExtractError::Timeout);
                }
                if !sink.row(xls_row_cells(row)) {
                    break 'sheets;
                }
            }
        }
        Ok(sink.finish())
    })
}

/// Whole-workbook grid parse for the table preview session cache (#338): one
/// parse per file version, then every window is a slice of the returned grid.
/// `ExtractError::TooLarge` signals a budget overrun (caller falls back
/// to per-window parsing); parse/encrypt/timeout errors stay as-is.
pub(crate) fn workbook_rows_all(
    bytes: &[u8],
    ext: &str,
    timeout: Duration,
    max_rows: usize,
    max_bytes: usize,
) -> Result<Vec<Vec<String>>, ExtractError> {
    // Extension→format mapping has one source of truth (`declared_sheet`);
    // deriving from a synthetic path keeps `.xlsx`, `.xls` and `.et` in step
    // with the extractor registry.
    let declared = declared_sheet(Path::new(&format!(
        "preview.{}",
        ext.trim_start_matches('.')
    )))
    .ok_or(ExtractError::Unsupported)?;
    match declared {
        SheetFormat::Xlsx => windowed(timeout, bytes, move |input, cancel| {
            let mut workbook = Xlsx::new(Cursor::new(input))
                .map_err(|e: calamine::XlsxError| ExtractError::Parse(e.to_string()))?;
            let mut all = AllRows::new(max_rows, max_bytes);
            for sheet_name in workbook.sheet_names() {
                let range = workbook
                    .worksheet_range_ref(&sheet_name)
                    .map_err(|e: calamine::XlsxError| ExtractError::Parse(e.to_string()))?;
                all.extend(&range, &cancel, xlsx_row_cells)?;
            }
            Ok(all.finish())
        }),
        SheetFormat::Xls => windowed(timeout, bytes, move |input, cancel| {
            let mut workbook = Xls::new(Cursor::new(input)).map_err(xls_error)?;
            let mut all = AllRows::new(max_rows, max_bytes);
            for sheet_name in workbook.sheet_names() {
                let range = workbook.worksheet_range(&sheet_name).map_err(xls_error)?;
                all.extend(&range, &cancel, xls_row_cells)?;
            }
            Ok(all.finish())
        }),
    }
}

/// The shared row-collection loop of `workbook_rows_all`. Both calamine
/// flavors hand one borrowed sheet range at a time to [`AllRows::extend`],
/// which owns the cancel/timeout, TooLarge budgets and row width rule; the
/// arms only supply their reader, error mapping and cell-to-string helper.
struct AllRows {
    rows: Vec<Vec<String>>,
    estimated: usize,
    max_rows: usize,
    max_bytes: usize,
}

impl AllRows {
    fn new(max_rows: usize, max_bytes: usize) -> Self {
        Self {
            rows: Vec::new(),
            estimated: 0,
            max_rows,
            max_bytes,
        }
    }

    fn extend<T: calamine::CellType>(
        &mut self,
        range: &calamine::Range<T>,
        cancel: &AtomicBool,
        cells_of: fn(&[T]) -> Vec<String>,
    ) -> Result<(), ExtractError> {
        for row in range.rows() {
            if cancel.load(Ordering::Relaxed) {
                return Err(ExtractError::Timeout);
            }
            let cells = cells_of(row);
            self.estimated += estimated_row_bytes(&cells);
            if self.rows.len() >= self.max_rows || self.estimated > self.max_bytes {
                return Err(ExtractError::TooLarge);
            }
            self.rows.push(cells);
        }
        Ok(())
    }

    fn finish(self) -> Vec<Vec<String>> {
        self.rows
    }
}

/// calamine's failure → our class. `Password` is the parser-level backstop for
/// #129: the container gate above is what the panel relies on, but a workbook
/// whose `FILEPASS` only becomes visible while calamine parses must still land
/// in 加密 instead of 解析失败.
fn xls_error(e: calamine::XlsError) -> ExtractError {
    match e {
        calamine::XlsError::Password => ExtractError::Encrypted,
        other => ExtractError::Parse(other.to_string()),
    }
}

/// Run a window build on its own thread under a wall-clock `timeout`,
/// mirroring the `extract_*_within` guard: a workbook that takes the
/// extraction down must not pin a preview request either.
fn windowed<T: Send + 'static>(
    timeout: Duration,
    bytes: &[u8],
    work: impl FnOnce(Vec<u8>, Arc<AtomicBool>) -> Result<T, ExtractError> + Send + 'static,
) -> Result<T, ExtractError> {
    let input = bytes.to_vec();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    // Rendezvous-capacity(1): a late send never blocks even after the receiver
    // gave up on timeout. The cancel flag stops the worker at the next row so
    // timed-out parses cannot pile up or delay following requests.
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(work(input, flag));
    });
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_) => {
            cancel.store(true, Ordering::Relaxed);
            Err(ExtractError::Timeout)
        }
    }
}

// ---- cell-to-string helpers ----

/// One worksheet row → one indexed line (#87).
///
/// Every cell keeps its column: an empty cell contributes an empty
/// placeholder between tabs, so tab positions line up with the sheet's real
/// columns instead of collapsing left. Both workbook paths join through here,
/// so the placeholder rule lives in exactly one place.
fn join_row(cells: impl IntoIterator<Item = String>) -> String {
    cells.into_iter().collect::<Vec<_>>().join("\t")
}

/// The cells of one xlsx row as strings (`DataRef` cells are borrowed from
/// the sheet; the table preview keeps the columns, not the joined line, #90).
pub(crate) fn xlsx_row_cells(row: &[calamine::DataRef<'_>]) -> Vec<String> {
    row.iter().map(cell_ref_to_str).collect()
}

/// The row line for the xlsx path.
fn xlsx_row_line(row: &[calamine::DataRef<'_>]) -> String {
    join_row(xlsx_row_cells(row))
}

/// The cells of one xls row as strings (`Data::Empty` displays as an empty
/// string, i.e. the placeholder column).
pub(crate) fn xls_row_cells(row: &[calamine::Data]) -> Vec<String> {
    row.iter().map(ToString::to_string).collect()
}

/// The row line for the xls path.
fn xls_row_line(row: &[calamine::Data]) -> String {
    join_row(xls_row_cells(row))
}

/// Convert a borrowed xlsx cell (`DataRef`) to a `String`.
///
/// `DataRef` does not implement `Display`; we match on each variant so the
/// shared-string case borrows directly from the workbook's string table.
fn cell_ref_to_str(cell: &calamine::DataRef) -> String {
    match cell {
        calamine::DataRef::Empty => String::new(),
        calamine::DataRef::Int(v) => v.to_string(),
        calamine::DataRef::Float(v) => v.to_string(),
        calamine::DataRef::String(v) => v.clone(),
        calamine::DataRef::SharedString(v) => v.to_string(),
        calamine::DataRef::Bool(v) => v.to_string(),
        calamine::DataRef::DateTime(v) => v.to_string(),
        calamine::DataRef::DateTimeIso(v) => v.clone(),
        calamine::DataRef::DurationIso(v) => v.clone(),
        calamine::DataRef::Error(e) => format!("{:?}", e),
    }
}

// ---- file-size gate helpers (testable with explicit ceilings) ----

/// Read `path` under explicit ceilings. Parameters exist so the gates can be
/// tested without regenerating fixtures; production callers use the constants
/// above via `extract_sheet_file`.
#[cfg(test)]
fn extract_xlsx_file_within(
    path: &Path,
    max_file_bytes: u64,
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    if std::fs::metadata(path)?.len() > max_file_bytes {
        return Err(ExtractError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    extract_xlsx_within(&bytes, max_chars, timeout)
}

#[cfg(test)]
fn extract_xls_file_within(
    path: &Path,
    max_file_bytes: u64,
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    if std::fs::metadata(path)?.len() > max_file_bytes {
        return Err(ExtractError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    extract_xls_within(&bytes, max_chars, timeout)
}

// ---- tests ----

#[cfg(test)]
mod tests;
