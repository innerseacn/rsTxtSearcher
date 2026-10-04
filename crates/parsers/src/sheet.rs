//! Spreadsheet extraction (xlsx / xls).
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

use std::io::Cursor;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use calamine::{DataType, Reader, ReaderRef, Xls, Xlsx};

use crate::{ExtractError, Extracted};

/// Wall-clock ceiling for extracting one workbook.
const SHEET_TIMEOUT: Duration = Duration::from_secs(120);

/// Largest workbook read from disk at all. Oversized workbooks are declined
/// rather than cut — a half-read xlsx/xls is corrupt.
const SHEET_MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;

/// Character ceiling on the *extracted* text of one workbook. Past it the file
/// is declined, never shortened.
const SHEET_MAX_EXTRACTED_CHARS: usize = 20_000_000;

// ---- public entry points (called from dispatch.rs) ----

/// Does this path name a binary workbook (xlsx/xls)? The registry asks this
/// before routing a `Category::Sheet` path here — `ods`/`numbers` are the same
/// category and have no extractor.
pub(crate) fn is_workbook(path: &Path) -> bool {
    matches!(ext_lower(path).as_deref(), Some("xlsx" | "xls"))
}

pub(crate) fn extract_sheet_file(path: &Path) -> Result<Extracted, ExtractError> {
    if std::fs::metadata(path)?.len() > SHEET_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    match ext_lower(path).as_deref() {
        Some("xlsx") => extract_xlsx_file(path),
        Some("xls") => extract_xls_file(path),
        _ => Err(ExtractError::Unsupported),
    }
}

pub(crate) fn extract_sheet_bytes(bytes: &[u8], path: &Path) -> Result<Extracted, ExtractError> {
    match ext_lower(path).as_deref() {
        Some("xlsx") => extract_xlsx_within(bytes, SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT),
        Some("xls") => extract_xls_within(bytes, SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT),
        _ => Err(ExtractError::Unsupported),
    }
}

// ---- xlsx (OOXML, lazy sheet access) ----

fn extract_xlsx_file(path: &Path) -> Result<Extracted, ExtractError> {
    let bytes = std::fs::read(path)?;
    extract_xlsx_within(&bytes, SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT)
}

fn extract_xlsx_within(
    bytes: &[u8],
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    // calamine has no cancellation point, so the parse runs on its own thread
    // and we walk away from it if it exceeds the wall-clock budget.
    let input = bytes.to_vec();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> Result<Extracted, ExtractError> {
            let mut workbook = Xlsx::new(Cursor::new(input))
                .map_err(|e: calamine::XlsxError| ExtractError::Parse(e.to_string()))?;
            let mut text = String::new();
            for sheet_name in workbook.sheet_names() {
                let range = workbook
                    .worksheet_range_ref(&sheet_name)
                    .map_err(|e| ExtractError::Parse(e.to_string()))?;
                for row in range.rows() {
                    let mut cols: Vec<String> = Vec::new();
                    for cell in row {
                        if !cell.is_empty() {
                            cols.push(cell_ref_to_str(cell));
                        }
                    }
                    text.push_str(&cols.join("\t"));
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
        })();
        let _ = tx.send(result);
    });

    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_) => Err(ExtractError::Timeout),
    }
}

// ---- xls (BIFF8 / CFB, full-load — already in memory) ----

fn extract_xls_file(path: &Path) -> Result<Extracted, ExtractError> {
    let bytes = std::fs::read(path)?;
    extract_xls_within(&bytes, SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT)
}

fn extract_xls_within(
    bytes: &[u8],
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    let input = bytes.to_vec();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> Result<Extracted, ExtractError> {
            let mut workbook = Xls::new(Cursor::new(input))
                .map_err(|e: calamine::XlsError| ExtractError::Parse(e.to_string()))?;
            let mut text = String::new();
            for sheet_name in workbook.sheet_names() {
                let range = workbook
                    .worksheet_range(&sheet_name)
                    .map_err(|e| ExtractError::Parse(e.to_string()))?;
                for row in range.rows() {
                    let mut cols: Vec<String> = Vec::new();
                    for cell in row {
                        if !cell.is_empty() {
                            cols.push(cell.to_string());
                        }
                    }
                    text.push_str(&cols.join("\t"));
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
        })();
        let _ = tx.send(result);
    });

    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_) => Err(ExtractError::Timeout),
    }
}

// ---- cell-to-string helpers ----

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

    // -- million-row stress (ignored: needs generator) --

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
