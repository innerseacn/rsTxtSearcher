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
//! - file size > 128 MiB → declined unread ([`ExtractError::TooLarge`])
//! - wall-clock > 120 s  → abandoned ([`ExtractError::Timeout`])
//! - extracted text > 20 M chars → declined ([`ExtractError::TooLarge`])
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
//! still only xlsx ↔ xls and still inside one timeout budget.
//!
//! Password-protected workbooks are [`ExtractError::Encrypted`] (#129), and
//! that decision is made **before** routing: an encrypted `.xlsx` is a CFB with
//! `EncryptionInfo` / `EncryptedPackage` and no `Workbook` stream, so the #127
//! sniff would otherwise hand it to the BIFF reader, which can only say "this
//! is not a workbook". Two independent judgements agree there:
//!
//! - container layer — CFB carrying an MS-OFFCRYPTO stream pair → OOXML
//!   encryption; a BIFF `FILEPASS` (0x002F) record with a non-empty payload →
//!   BIFF encryption;
//! - parser layer — calamine's own `XlsError::Password` as the backstop.

use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use calamine::{Reader, ReaderRef, Xls, Xlsx};

use crate::crypto;
use crate::sniff::{self, Container};
use crate::table::{RowSink, RowsWindow};
use crate::{ExtractError, Extracted};

/// Wall-clock ceiling for extracting one workbook.
const SHEET_TIMEOUT: Duration = Duration::from_secs(120);

/// Largest workbook read from disk at all. Oversized workbooks are declined
/// rather than cut — a half-read xlsx/xls is corrupt.
const SHEET_MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;

/// Character ceiling on the *extracted* text of one workbook. Past it the file
/// is declined, never shortened.
const SHEET_MAX_EXTRACTED_CHARS: usize = 20_000_000;

/// BIFF8 `BOF` — a workbook stream always opens with it, everything else is
/// the parser's diagnostic to make.
const REC_BOF: u16 = 0x0809;
/// BIFF8 `EOF` — ends the globals substream.
const REC_EOF: u16 = 0x000A;
/// BIFF8 `FILEPASS` (MS-XLS 2.4.126): a workbook XOR/RC4-encrypted. A zero
/// length means "no password", which is why only a non-empty payload counts.
const REC_FILEPASS: u16 = 0x002F;
/// CFB stream carrying the BIFF records of an `.xls`.
const WORKBOOK_STREAM: &str = "Workbook";

// ---- public entry points (called from dispatch.rs) ----

/// Does this path name a binary workbook (xlsx/xls/et)? The registry asks this
/// before routing a `Category::Sheet` path here — `ods`/`numbers` are the same
/// category and have no extractor.
pub(crate) fn is_workbook(path: &Path) -> bool {
    matches!(ext_lower(path).as_deref(), Some("xlsx" | "xls" | "et"))
}

/// Walk the `Workbook` stream's globals substream looking for `FILEPASS`.
///
/// Reads the CFB itself (rather than the whole file through calamine) so the
/// verdict is available before the parser runs and stays independent of it.
/// The scan stops at the first `EOF`/nested `BOF`: `FILEPASS` belongs to the
/// globals substream, and walking past it would risk reading a cell payload as
/// a record header on a damaged stream.
fn biff_has_filepass(bytes: &[u8]) -> bool {
    let Ok(mut comp) = cfb::CompoundFile::open(Cursor::new(bytes)) else {
        return false;
    };
    if !comp.exists(WORKBOOK_STREAM) {
        return false;
    }
    let mut stream = Vec::new();
    let Ok(mut handle) = comp.open_stream(WORKBOOK_STREAM) else {
        return false;
    };
    if handle.read_to_end(&mut stream).is_err() {
        return false;
    }
    scan_for_filepass(&stream)
}

fn scan_for_filepass(stream: &[u8]) -> bool {
    let rec_id = |at: usize| u16::from_le_bytes([stream[at], stream[at + 1]]);
    if stream.len() < 4 || rec_id(0) != REC_BOF {
        return false;
    }
    let mut pos = 0usize;
    while pos + 4 <= stream.len() {
        let id = rec_id(pos);
        let len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
        if id == REC_FILEPASS {
            // length 0 = "unencrypted" per MS-XLS; only a real key set counts
            return len != 0;
        }
        if id == REC_EOF || (id == REC_BOF && pos > 0) {
            return false; // left the globals substream without meeting FILEPASS
        }
        pos += 4 + len;
    }
    false
}

pub(crate) fn extract_sheet_file(path: &Path) -> Result<Extracted, ExtractError> {
    extract_sheet_file_with_password(path, None)
}

/// #130: file entry point with an unlock password.
pub(crate) fn extract_sheet_file_with_password(
    path: &Path,
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    if std::fs::metadata(path)?.len() > SHEET_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    let kind = declared_kind(path)?;
    extract_workbook(&bytes, kind, SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT, password)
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
    let kind = declared_kind(path)?;
    extract_workbook(bytes, kind, SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT, password)
}

/// Which parser the extension claims. The whitelist is still the extension
/// (#127 keeps dispatch and `category_for_path` unchanged); only the parser
/// actually run can be swapped by the container magic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SheetKind {
    Xlsx,
    Xls,
}

impl SheetKind {
    fn name(self) -> &'static str {
        match self {
            SheetKind::Xlsx => "xlsx",
            SheetKind::Xls => "xls",
        }
    }
}

fn declared_kind(path: &Path) -> Result<SheetKind, ExtractError> {
    match ext_lower(path).as_deref() {
        Some("xlsx") => Ok(SheetKind::Xlsx),
        // `.et` is WPS Spreadsheets' save-as name for the very same BIFF8
        // container (#128), so it declares the xls parser.
        Some("xls" | "et") => Ok(SheetKind::Xls),
        _ => Err(ExtractError::Unsupported),
    }
}

/// The parser to actually run: the declared one unless the container magic
/// contradicts it (#127).
///
/// Only the sibling workbook format is ever substituted — xlsx ↔ xls — and only
/// on a positive magic match. Any other magic is left to the declared parser's
/// own diagnostic (its message names the structural problem), except an
/// unrecognisable one, which is reported here as declared-vs-actual so a lying
/// extension never surfaces as an unexplained calamine error.
fn route(bytes: &[u8], declared: SheetKind) -> Result<SheetKind, ExtractError> {
    match (declared, sniff::container(bytes)) {
        (SheetKind::Xlsx, Container::Cfb) => Ok(SheetKind::Xls),
        (SheetKind::Xls, Container::Zip) => Ok(SheetKind::Xlsx),
        (_, Container::Other) => Err(ExtractError::Parse(format!(
            "declared an {} workbook, actual magic {}",
            declared.name(),
            sniff::magic_label(bytes)
        ))),
        _ => Ok(declared),
    }
}

/// Run the routed parse on a worker thread under one wall-clock budget.
///
/// The routing decision needs the bytes but no thread; the parse itself owns
/// the single worker so a fallback never nests a second one (the same reason
/// the `.doc` fallback calls the pure OOXML parser, ole.rs).
///
/// #130: an encrypted container with a password unlocks first and the *plain*
/// bytes go to the parser; without one the #129 `Encrypted` verdict stands.
/// The decrypted BIFF stream is parsed as `xls`, the decrypted OOXML package
/// as `xlsx` (its zip is a workbook by construction — the same swap `route`
/// makes for a `Xls`-declared zip).
fn extract_workbook(
    bytes: &[u8],
    declared: SheetKind,
    max_chars: usize,
    timeout: Duration,
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    if sniff::container(bytes) == Container::Cfb {
        // #129: before routing, so an encrypted OOXML workbook is never
        // mistaken for a BIFF workbook by the #127 sniff.
        if sniff::is_encrypted_package(bytes) {
            let Some(pw) = password else {
                return Err(ExtractError::Encrypted);
            };
            let zip = crypto::decrypt_ooxml_package(bytes, pw).map_err(crypto::to_extract_error)?;
            return spawn_parse(SheetKind::Xlsx, zip, max_chars, timeout);
        }
        if biff_has_filepass(bytes) {
            let Some(pw) = password else {
                return Err(ExtractError::Encrypted);
            };
            let cfb = crypto::decrypt_biff_workbook(bytes, pw).map_err(crypto::to_extract_error)?;
            return spawn_parse(SheetKind::Xls, cfb, max_chars, timeout);
        }
    }
    let kind = route(bytes, declared)?;
    let input = bytes.to_vec();
    spawn_parse(kind, input, max_chars, timeout)
}

/// One parse on the worker thread (the thread spawn + wall-clock wait that
/// `extract_workbook` used to inline).
fn spawn_parse(
    kind: SheetKind,
    input: Vec<u8>,
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = match kind {
            SheetKind::Xlsx => xlsx_bytes_to_text(input, max_chars),
            SheetKind::Xls => xls_bytes_to_text(input, max_chars),
        };
        let _ = tx.send(result);
    });

    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_) => Err(ExtractError::Timeout),
    }
}

// ---- xlsx (OOXML, lazy sheet access) ----

#[cfg(test)]
fn extract_xlsx_file(path: &Path) -> Result<Extracted, ExtractError> {
    let bytes = std::fs::read(path)?;
    extract_xlsx_within(&bytes, SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT)
}

fn extract_xlsx_within(
    bytes: &[u8],
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    extract_workbook(bytes, SheetKind::Xlsx, max_chars, timeout, None)
}

/// Parse one OOXML workbook. No thread, no gates: the caller owns both.
fn xlsx_bytes_to_text(input: Vec<u8>, max_chars: usize) -> Result<Extracted, ExtractError> {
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
    })
}

// ---- xls (BIFF8 / CFB, full-load — already in memory) ----

#[cfg(test)]
fn extract_xls_file(path: &Path) -> Result<Extracted, ExtractError> {
    let bytes = std::fs::read(path)?;
    extract_xls_within(&bytes, SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT)
}

fn extract_xls_within(
    bytes: &[u8],
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    extract_workbook(bytes, SheetKind::Xls, max_chars, timeout, None)
}

/// Parse one BIFF8 workbook. No thread, no gates: the caller owns both.
fn xls_bytes_to_text(input: Vec<u8>, max_chars: usize) -> Result<Extracted, ExtractError> {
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
    windowed(timeout, bytes, move |input| {
        let mut workbook = Xlsx::new(Cursor::new(input))
            .map_err(|e: calamine::XlsxError| ExtractError::Parse(e.to_string()))?;
        let mut sink = RowSink::new(start, max_rows);
        'sheets: for sheet_name in workbook.sheet_names() {
            let range = workbook
                .worksheet_range_ref(&sheet_name)
                .map_err(|e| ExtractError::Parse(e.to_string()))?;
            for row in range.rows() {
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
    windowed(timeout, bytes, move |input| {
        let mut workbook = Xls::new(Cursor::new(input)).map_err(xls_error)?;
        let mut sink = RowSink::new(start, max_rows);
        'sheets: for sheet_name in workbook.sheet_names() {
            let range = workbook.worksheet_range(&sheet_name).map_err(xls_error)?;
            for row in range.rows() {
                if !sink.row(xls_row_cells(row)) {
                    break 'sheets;
                }
            }
        }
        Ok(sink.finish())
    })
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
fn windowed(
    timeout: Duration,
    bytes: &[u8],
    work: impl FnOnce(Vec<u8>) -> Result<RowsWindow, ExtractError> + Send + 'static,
) -> Result<RowsWindow, ExtractError> {
    let input = bytes.to_vec();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work(input));
    });
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_) => Err(ExtractError::Timeout),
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

fn ext_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
}

// ---- file-size gate helpers (testable with explicit ceilings) ----

/// Read `path` under explicit ceilings. Parameters exist so the gates can be
/// tested without regenerating fixtures; production callers use the constants
/// above via `extract_sheet_file`.
#[allow(dead_code)]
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

#[allow(dead_code)]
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
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/corpus/office")
            .join(name)
    }

    #[test]
    fn is_workbook_accepts_the_wps_et_alias_only() {
        for ok in ["xls/a.et", "xls/A.ET", "xls/a.xls", "xls/a.XLS", "xls/a.xlsx"] {
            assert!(is_workbook(Path::new(ok)), "{ok} must be a workbook");
        }
        // `ett` (a different WPS extension) and look-alikes stay out (#128).
        for no in ["xls/a.ett", "xls/a.etx", "xls/a.et.", "xls/a"] {
            assert!(!is_workbook(Path::new(no)), "{no} must not be a workbook");
        }
    }

    #[test]
    fn et_alias_extracts_through_the_xls_path() {
        let path = fixture("xls/cjk.et");
        let from_file = extract_sheet_file(&path).expect("cjk.et must extract as an xls");
        assert!(!from_file.truncated);
        assert!(
            from_file.text.contains("行首锚点") && from_file.text.contains("次行锚点"),
            "CJK cells must survive the alias path, got {:?}",
            from_file.text
        );

        let bytes = std::fs::read(&path).unwrap();
        let from_bytes = extract_sheet_bytes(&bytes, &path).expect("in-memory et must extract");
        assert_eq!(from_bytes.text, from_file.text, "file and byte paths agree");
    }

    // -- xlsx --

    #[test]
    fn xlsx_cjk_rows_contain_expected_substrings() {
        let out =
            extract_xlsx_file(&fixture("xlsx/cjk_rows10.xlsx")).expect("fixture must extract");
        for expected in [
            "员工",
            "编号",
            "姓名",
            "部门",
            "备注",
            "张伟",
            "李娜",
            "王芳",
            "刘洋",
            "陈静",
            "工程部",
            "检索组",
            "法务部",
            "财务部",
            "人事部",
            "负责索引分片",
            "负责行级布尔",
            "合同归档",
            "季度报表",
            "员工名册",
        ] {
            assert!(
                out.text.contains(expected),
                "missing {expected:?} in {:?}",
                out.text
            );
        }
        assert!(!out.truncated);
    }

    #[test]
    fn xlsx_timeout_returns_error() {
        let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
        let err = extract_xlsx_within(&bytes, SHEET_MAX_EXTRACTED_CHARS, Duration::ZERO)
            .expect_err("zero timeout must fire");
        assert_eq!(err, ExtractError::Timeout);
    }

    #[test]
    fn xlsx_over_file_ceiling_is_declined_without_reading() {
        let err = extract_xlsx_file_within(
            &fixture("xlsx/cjk_rows10.xlsx"),
            16,
            SHEET_MAX_EXTRACTED_CHARS,
            SHEET_TIMEOUT,
        )
        .unwrap_err();
        assert_eq!(err, ExtractError::TooLarge);
    }

    #[test]
    fn xlsx_past_char_ceiling_fails() {
        let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
        let err = extract_xlsx_within(&bytes, 1, SHEET_TIMEOUT)
            .expect_err("one char ceiling must decline");
        assert_eq!(err, ExtractError::TooLarge);
    }

    #[test]
    fn corrupt_xlsx_reports_parse_failure() {
        let err = extract_xlsx_within(
            b"not an xlsx at all",
            SHEET_MAX_EXTRACTED_CHARS,
            SHEET_TIMEOUT,
        )
        .unwrap_err();
        assert!(
            matches!(err, ExtractError::Parse(_)),
            "expected Parse, got {err:?}"
        );
    }

    // -- encrypted workbooks (#129) --

    #[test]
    fn biff8_filepass_workbook_is_encrypted_not_a_parse_failure() {
        // The container verdict must fire before calamine runs: a real
        // FILEPASS is a sound workbook, so 解析失败 would be a lie.
        let path = fixture("xls/encrypted.xls");
        let bytes = std::fs::read(&path).unwrap();
        let err = extract_sheet_bytes(&bytes, &path).unwrap_err();
        assert_eq!(err, ExtractError::Encrypted);
        // the file path agrees, and the parser-level backstop never gets to
        // override it (XlsError::Password would surface as the same variant)
        assert_eq!(extract_sheet_file(&path).unwrap_err(), ExtractError::Encrypted);
    }

    #[test]
    fn encrypted_ooxml_workbook_is_encrypted_even_though_the_sniff_calls_it_biff() {
        // An encrypted .xlsx is a CFB with EncryptionInfo/EncryptedPackage and
        // no Workbook stream, so the #127 sniff routes it to the BIFF reader.
        // The container gate must catch it before routing — otherwise this
        // comes back as Parse("not a workbook").
        let path = fixture("xlsx/encrypted.xlsx");
        let bytes = std::fs::read(&path).unwrap();
        let err = extract_sheet_bytes(&bytes, &path).unwrap_err();
        assert_eq!(err, ExtractError::Encrypted);
        assert_eq!(extract_sheet_file(&path).unwrap_err(), ExtractError::Encrypted);
    }

    // -- encrypted workbooks unlocked with a password (#130) --

    /// Encrypt the `Workbook` stream of the plain fixture in-test, wrap it in
    /// a CFB, and run the whole sheet path on it — the same journey a real
    /// Office-encrypted .xls takes through the scanner's extract call.
    #[test]
    fn encrypted_biff_xls_unlocks_with_the_right_password() {
        use crate::crypto::sample_builders;

        let plain = std::fs::read(fixture("xls/cjk_small.xls")).unwrap();
        let expected = extract_sheet_file(&fixture("xls/cjk_small.xls")).unwrap();

        for cryptoapi in [None, Some(40u32), Some(128)] {
            let salt: [u8; 16] =
                core::array::from_fn(|i| (i as u8).wrapping_mul(31).wrapping_add(9));
            let plain_stream = {
                let mut comp =
                    cfb::CompoundFile::open(std::io::Cursor::new(&plain[..])).unwrap();
                let mut stream = Vec::new();
                comp.open_stream("Workbook").unwrap().read_to_end(&mut stream).unwrap();
                stream
            };
            let (encrypted, _fp, _adjusted) =
                sample_builders::build_encrypted_xls(&plain_stream, "pw123", &salt, cryptoapi);
            // without a password: the #129 Encrypted verdict
            let path = std::path::Path::new("/t/locked.xls");
            assert_eq!(
                extract_sheet_bytes(&encrypted, path),
                Err(ExtractError::Encrypted),
                "no password must stay encrypted"
            );
            // wrong password: the #130 dedicated variant
            assert_eq!(
                extract_sheet_bytes_with_password(&encrypted, path, Some("bad pw")),
                Err(ExtractError::WrongPassword),
            );
            // right password: identical text to the plain fixture
            let out = extract_sheet_bytes_with_password(&encrypted, path, Some("pw123"))
                .unwrap_or_else(|e| panic!("unlock failed for {cryptoapi:?}: {e}"));
            assert_eq!(out.text, expected.text, "{cryptoapi:?}: same text as plain");
            assert!(!out.truncated);
        }
    }

    /// An OOXML-encrypted .xlsx (Agile) unlocks through the same entry point;
    /// the decrypted zip carries the fixture's rows.
    #[test]
    fn encrypted_ooxml_xlsx_unlocks_with_the_right_password() {
        use crate::crypto::sample_builders;

        let zip = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
        let expected = extract_sheet_file(&fixture("xlsx/cjk_rows10.xlsx")).unwrap();
        let encrypted = sample_builders::build_encrypted_ooxml_agile(&zip, "pw123", 20);

        let path = std::path::Path::new("/t/locked.xlsx");
        assert_eq!(extract_sheet_bytes(&encrypted, path), Err(ExtractError::Encrypted));
        assert_eq!(
            extract_sheet_bytes_with_password(&encrypted, path, Some("nope")),
            Err(ExtractError::WrongPassword)
        );
        let out = extract_sheet_bytes_with_password(&encrypted, path, Some("pw123"))
            .expect("agile unlock");
        assert_eq!(out.text, expected.text, "same text as the plain workbook");
    }

    #[test]
    fn a_length_zero_filepass_record_does_not_count_as_encryption() {
        // MS-XLS says FILEPASS length 0 means "no password"; a workbook that
        // merely carries the record shape must still extract.
        let path = fixture("xls/cjk_small.xls");
        assert!(
            extract_sheet_file(&path).is_ok(),
            "an honest workbook stays extractable"
        );
    }

    // -- xls --

    #[test]
    fn xls_65536_rows_contain_anchor_substrings() {
        let out = extract_xls_file(&fixture("xls/rows_65536.xls")).expect("fixture must extract");
        for (row, expected) in [
            (1, "行首锚点"),
            (2, "次行锚点"),
            (32768, "中段锚点"),
            (65536, "行尾锚点"),
        ] {
            assert!(
                out.text.contains(expected),
                "missing row {row} anchor {expected:?} in {:?}",
                out.text
            );
        }
        assert!(!out.truncated);
        // The #87 refactor dropped the xls row newline (the xlsx twin kept
        // it), merging the whole sheet into one indexed line. This pins the
        // fix: anchors two rows apart must land on two lines — the table
        // preview's snapshot fallback splits exactly these lines into a grid.
        let lines: Vec<&str> = out.text.lines().collect();
        let first = lines
            .iter()
            .position(|l| l.contains("行首锚点"))
            .expect("row 1 anchor must be findable");
        let second = lines
            .iter()
            .position(|l| l.contains("次行锚点"))
            .expect("row 2 anchor must be findable");
        assert_eq!(second, first + 1, "xls rows must stay newline-separated");
    }

    #[test]
    fn xls_timeout_returns_error() {
        let bytes = std::fs::read(fixture("xls/rows_65536.xls")).unwrap();
        let err = extract_xls_within(&bytes, SHEET_MAX_EXTRACTED_CHARS, Duration::ZERO)
            .expect_err("zero timeout must fire");
        assert_eq!(err, ExtractError::Timeout);
    }

    #[test]
    fn xls_over_file_ceiling_is_declined_without_reading() {
        let err = extract_xls_file_within(
            &fixture("xls/rows_65536.xls"),
            16,
            SHEET_MAX_EXTRACTED_CHARS,
            SHEET_TIMEOUT,
        )
        .unwrap_err();
        assert_eq!(err, ExtractError::TooLarge);
    }

    #[test]
    fn xls_past_char_ceiling_fails() {
        let bytes = std::fs::read(fixture("xls/rows_65536.xls")).unwrap();
        let err = extract_xls_within(&bytes, 1, SHEET_TIMEOUT)
            .expect_err("one char ceiling must decline");
        assert_eq!(err, ExtractError::TooLarge);
    }

    #[test]
    fn corrupt_xls_reports_parse_failure() {
        let err = extract_xls_within(
            b"not an xls at all",
            SHEET_MAX_EXTRACTED_CHARS,
            SHEET_TIMEOUT,
        )
        .unwrap_err();
        assert!(
            matches!(err, ExtractError::Parse(_)),
            "expected Parse, got {err:?}"
        );
    }

    // ---- container sniff fallback (#127) ---------------------------------

    #[test]
    fn liar_xlsx_extension_is_read_as_biff8() {
        // A CFB/BIFF8 workbook saved as `.xlsx`: dispatch routes by extension,
        // the container magic then swaps in the xls parser.
        let out = extract_sheet_file(&fixture("xls/liar_xls.xlsx")).expect("fallback must extract");
        for expected in ["行首锚点", "次行锚点"] {
            assert!(
                out.text.contains(expected),
                "missing {expected:?} in {:?}",
                out.text
            );
        }
        assert!(!out.truncated);
    }

    #[test]
    fn xls_channel_reads_a_zip_workbook() {
        // The mirror direction, no fixture needed: xlsx bytes handed to the
        // declared-xls entry point take the OOXML parser.
        let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
        let out = extract_xls_within(&bytes, SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT)
            .expect("zip → xlsx fallback must extract");
        assert!(out.text.contains("张伟"), "{:?}", out.text);
    }

    #[test]
    fn sheet_magic_mismatch_names_declared_and_actual_container() {
        let err = extract_xlsx_within(
            b"not an xlsx at all",
            SHEET_MAX_EXTRACTED_CHARS,
            SHEET_TIMEOUT,
        )
        .unwrap_err();
        let ExtractError::Parse(msg) = err else {
            panic!("expected Parse, got {err:?}")
        };
        assert!(msg.contains("declared an xlsx workbook"), "{msg}");
        assert!(msg.contains("actual magic 6E 6F 74"), "{msg}");
    }

    // -- row windows for the table preview (#90) --

    #[test]
    fn xlsx_window_skips_the_head_and_probes_the_tail() {
        let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();

        let head = xlsx_rows_window(&bytes, 0, 1, SHEET_TIMEOUT).expect("window");
        assert_eq!(head.rows.len(), 1);
        assert_eq!(
            head.rows[0].iter().map(String::as_str).collect::<Vec<_>>(),
            ["编号", "姓名", "部门", "备注"]
        );
        assert_eq!(head.next_row, Some(1), "one probe row past the window");

        let w = xlsx_rows_window(&bytes, 1, 2, SHEET_TIMEOUT).expect("window");
        assert_eq!(w.rows.len(), 2);
        assert_eq!(w.rows[0][0], "1");
        assert_eq!(w.rows[0][1], "张伟", "0-based row 1 is the first data row");
        assert_eq!(w.next_row, Some(3));

        let whole = xlsx_rows_window(&bytes, 0, 1_000, SHEET_TIMEOUT).expect("window");
        assert_eq!(whole.rows.len(), 11, "header + 10 data rows");
        assert_eq!(whole.next_row, None);

        let past = xlsx_rows_window(&bytes, 99, 4, SHEET_TIMEOUT).expect("window");
        assert!(past.rows.is_empty() && past.next_row.is_none());
    }

    #[test]
    fn xlsx_window_times_out_instead_of_stalling_the_caller() {
        let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
        let err = xlsx_rows_window(&bytes, 0, 2, Duration::ZERO).expect_err("zero timeout fires");
        assert_eq!(err, ExtractError::Timeout);
    }

    #[test]
    fn xls_window_reads_a_middle_slice_without_materializing_the_head() {
        let bytes = std::fs::read(fixture("xls/rows_65536.xls")).unwrap();

        let w = xls_rows_window(&bytes, 32_767, 2, SHEET_TIMEOUT).expect("window");
        assert_eq!(w.rows.len(), 2);
        assert_eq!(
            w.rows[0].iter().map(String::as_str).collect::<Vec<_>>(),
            ["32768", "中段锚点"],
            "1-based row 32768 is the middle anchor"
        );
        assert_eq!(w.next_row, Some(32_769));

        let tail = xls_rows_window(&bytes, 65_535, 2, SHEET_TIMEOUT).expect("window");
        assert_eq!(
            tail.rows[0].iter().map(String::as_str).collect::<Vec<_>>(),
            ["65536", "行尾锚点"]
        );
        assert_eq!(tail.next_row, None);
    }

    // -- million-row stress (ignored: needs generator) --
    // -- empty-cell column alignment (#87) --

    #[test]
    fn xls_empty_cells_keep_their_columns() {
        // The exact map+join the xls extraction loop runs: `Data::Empty`
        // renders as "", so the empty cell becomes a placeholder column
        // instead of shifting the rest of the row left.
        let row = [
            calamine::Data::Int(1),
            calamine::Data::Empty,
            calamine::Data::String("李四".into()),
        ];
        let line = xls_row_line(&row);
        assert_eq!(line, "1\t\t李四");
        assert_eq!(
            line.split('\t').count(),
            3,
            "column count must equal the row width"
        );
    }

    #[test]
    fn xlsx_row_line_keeps_trailing_empty_columns() {
        let row = [
            calamine::DataRef::Int(3),
            calamine::DataRef::Empty,
            calamine::DataRef::Empty,
        ];
        assert_eq!(xlsx_row_line(&row), "3\t\t", "trailing placeholders stay");
    }

    /// Minimal xlsx assembled in memory (same part layout the fixture
    /// generator emits): row 2 misses column C (trailing gap), row 3 misses
    /// column B (interior gap), row 4 stops after column A. No bytes under
    /// `fixtures/corpus/office/` are touched (#87).
    fn make_gappy_xlsx() -> Vec<u8> {
        use std::io::Write;
        use zip::write::{SimpleFileOptions, ZipWriter};

        let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default();

        w.start_file("[Content_Types].xml", opts).unwrap();
        w.write_all(
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
              <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n\
              <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n\
              <Default Extension=\"xml\" ContentType=\"application/xml\"/>\n\
              <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\n\
              <Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet+xml\"/>\n\
              </Types>\n",
        )
        .unwrap();

        w.start_file("_rels/.rels", opts).unwrap();
        w.write_all(
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
              <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n\
              <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\n\
              </Relationships>\n",
        )
        .unwrap();

        w.start_file("xl/workbook.xml", opts).unwrap();
        w.write_all(
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
              <workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\n\
              <sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>\n",
        )
        .unwrap();

        w.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
        w.write_all(
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
              <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n\
              <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/>\n\
              </Relationships>\n",
        )
        .unwrap();

        let sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<dimension ref="A1:C4"/><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>编号</t></is></c><c r="B1" t="inlineStr"><is><t>姓名</t></is></c><c r="C1" t="inlineStr"><is><t>备注</t></is></c></row>
<row r="2"><c r="A2"><v>1</v></c><c r="B2" t="inlineStr"><is><t>张三</t></is></c></row>
<row r="3"><c r="A3"><v>2</v></c><c r="C3" t="inlineStr"><is><t>李四</t></is></c></row>
<row r="4"><c r="A4"><v>3</v></c></row>
</sheetData></worksheet>
"#;
        w.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
        w.write_all(sheet.as_bytes()).unwrap();
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn xlsx_empty_cells_keep_their_columns_end_to_end() {
        let out = extract_xlsx_within(&make_gappy_xlsx(), SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT)
            .expect("gappy xlsx must extract");
        let lines: Vec<&str> = out.text.lines().collect();
        assert_eq!(
            lines,
            vec![
                "编号\t姓名\t备注",
                "1\t张三\t",
                "2\t\t李四",
                "3\t\t",
            ],
            "every line must keep the sheet's three columns (#87)"
        );
        assert!(out.text.contains("李四"), "CJK must stay readable");
        assert!(!out.truncated);
    }


    #[test]
    #[ignore = "needs a generated 1M-row xlsx; see docs/manual-test-checklist.md"]
    fn million_row_xlsx_completes_within_timeout() {
        let path = std::env::var("RSTXT_STRESS_XLSX")
            .expect("RSTXT_STRESS_XLSX must point at a generated 1M-row xlsx");
        let out = extract_xlsx_file(std::path::Path::new(&path)).expect("1M-row xlsx must extract");
        assert!(out.text.lines().count() >= 1_000_000, "expected >= 1M rows");
        assert!(!out.truncated);
    }

    #[test]
    #[ignore = "needs a generated 1M-row xls; see docs/manual-test-checklist.md"]
    fn million_row_xls_completes_within_timeout() {
        let path = std::env::var("RSTXT_STRESS_XLS")
            .expect("RSTXT_STRESS_XLS must point at a generated 1M-row xls");
        let out = extract_xls_file(std::path::Path::new(&path)).expect("1M-row xls must extract");
        assert!(out.text.lines().count() >= 1_000_000, "expected >= 1M rows");
        assert!(!out.truncated);
    }
}

