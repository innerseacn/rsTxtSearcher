//! Row windows for the preview table view (票 #90).
//!
//! Two shapes of input feed one contract, `rows[start .. start + max_rows)`:
//! delimited text (csv/tsv — the bytes on disk *are* the table; quotes keep
//! separators and newlines inside a cell) and binary workbooks (xlsx/xls —
//! calamine turns the container into rows, see `sheet.rs`). Both answer with
//! [`RowsWindow`], a plain grid the IPC layer serializes as-is.
//!
//! The window never scans further than it must: rows before `start` are
//! skipped without keeping their cells, and one probe row past the window
//! decides whether a `next_row` exists.

use std::time::Duration;

use crate::sheet;
use crate::ExtractError;

/// A `[start_row, start_row + max_rows)` slice of a sheet grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowsWindow {
    /// Cell strings per row; rows may differ in width — ragged rows are
    /// still index-aligned (the frontend pads, nothing collapses).
    pub rows: Vec<Vec<String>>,
    /// Row index for the next window; `None` = the sheet ends inside this
    /// one. The probing row itself is never shipped.
    pub next_row: Option<usize>,
}

/// The separator of a delimited sheet extension (csv → `,`, tsv → `\t`).
pub fn delimiter_for_ext(ext: &str) -> Option<char> {
    match ext.to_ascii_lowercase().as_str() {
        "csv" => Some(','),
        "tsv" => Some('\t'),
        _ => None,
    }
}

/// Window of a delimited sheet (csv/tsv), quote-aware:
///
/// - a `"` at the *start* of a cell opens quoted mode: separators and
///   newlines stay inside the cell and `""` reads as one literal quote
///   (`"负责,索引"` → `负责,索引`, `"say ""hi"""` → `say "hi"`);
/// - a quote once the cell has text (an inch mark, a mangled file) is literal,
///   so a stray `"` cannot swallow the rest of the file;
/// - rows end on `\n`, `\r\n` or a lone `\r` outside quotes;
/// - a leading BOM is dropped and a trailing newline adds no phantom row.
pub fn delimited_rows_window(
    text: &str,
    delim: char,
    start: usize,
    max_rows: usize,
) -> RowsWindow {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut sink = RowSink::new(start, max_rows);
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
        if c == '"' {
            if cell.is_empty() {
                in_quotes = true;
            } else {
                cell.push('"');
            }
        } else if c == delim {
            row.push(std::mem::take(&mut cell));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut cell));
            if !sink.row(std::mem::take(&mut row)) {
                return sink.finish();
            }
        } else {
            cell.push(c);
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        // Final row without a trailing newline; an empty tail is not a row.
        row.push(cell);
        sink.row(row);
    }
    sink.finish()
}

/// Window of a binary workbook (xlsx/xls) reparsed from `bytes`.
pub fn workbook_rows_window(
    bytes: &[u8],
    ext: &str,
    start: usize,
    max_rows: usize,
    timeout: Duration,
) -> Result<RowsWindow, ExtractError> {
    match ext.to_ascii_lowercase().as_str() {
        "xlsx" => sheet::xlsx_rows_window(bytes, start, max_rows, timeout),
        "xls" => sheet::xls_rows_window(bytes, start, max_rows, timeout),
        _ => Err(ExtractError::Unsupported),
    }
}

/// Collects only the rows inside `[start, start + max_rows)` — plus enough
/// bookkeeping to report whether one more row exists past the window.
/// Shared by the delimited splitter and both workbook paths so the probe
/// rule lives in exactly one place.
pub(crate) struct RowSink {
    rows: Vec<Vec<String>>,
    start: usize,
    max_rows: usize,
    seen: usize,
    full: bool,
}

impl RowSink {
    pub(crate) fn new(start: usize, max_rows: usize) -> Self {
        Self {
            rows: Vec::new(),
            start,
            max_rows,
            seen: 0,
            full: false,
        }
    }

    /// Feed one row. Returns `false` once the window is full and the
    /// existence of one more row is known — callers stop iterating there.
    pub(crate) fn row(&mut self, cells: Vec<String>) -> bool {
        if self.seen >= self.start {
            if self.rows.len() == self.max_rows {
                self.full = true;
                return false;
            }
            self.rows.push(cells);
        }
        self.seen += 1;
        true
    }

    pub(crate) fn finish(self) -> RowsWindow {
        RowsWindow {
            next_row: if self.full {
                Some(self.start + self.rows.len())
            } else {
                None
            },
            rows: self.rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows_of(text: &str, delim: char) -> Vec<Vec<String>> {
        delimited_rows_window(text, delim, 0, 10_000).rows
    }

    #[test]
    fn quoted_delimiters_and_newlines_stay_inside_the_cell() {
        let csv = "姓名,备注\n张三,\"负责,索引\"\n李四,\"say \"\"hi\"\"\"\n王五,\"两\n行\"\n";
        assert_eq!(
            rows_of(csv, ','),
            vec![
                vec!["姓名", "备注"],
                vec!["张三", "负责,索引"],
                vec!["李四", "say \"hi\""],
                vec!["王五", "两\n行"],
            ]
        );
    }

    #[test]
    fn empty_cells_keep_their_columns_and_short_rows_stay_short() {
        assert_eq!(
            rows_of("a,,c\n1,,3\nx\n", ','),
            vec![vec!["a", "", "c"], vec!["1", "", "3"], vec!["x"]]
        );
    }

    #[test]
    fn crlf_and_bom_do_not_leak_into_cells() {
        assert_eq!(
            rows_of("\u{FEFF}ha\tb\r\n1\t2\r\n", '\t'),
            vec![vec!["ha", "b"], vec!["1", "2"]]
        );
    }

    #[test]
    fn trailing_newlines_add_no_phantom_rows() {
        assert_eq!(rows_of("a,b\n", ','), vec![vec!["a", "b"]]);
        assert_eq!(rows_of("a,b", ','), vec![vec!["a", "b"]]);
        assert_eq!(rows_of("", ','), Vec::<Vec<String>>::new());
        assert_eq!(
            rows_of("a\n\nb\n", ','),
            vec![vec!["a"], vec![""], vec!["b"]]
        );
    }

    #[test]
    fn windows_carry_next_row_and_probe_one_past_the_edge() {
        let csv: String = (1..=6).map(|i| format!("r{i},v{i}\n")).collect();

        let w = delimited_rows_window(&csv, ',', 2, 2);
        assert_eq!(w.rows, vec![vec!["r3", "v3"], vec!["r4", "v4"]]);
        assert_eq!(w.next_row, Some(4));

        let tail = delimited_rows_window(&csv, ',', 4, 2);
        assert_eq!(tail.rows, vec![vec!["r5", "v5"], vec!["r6", "v6"]]);
        assert_eq!(tail.next_row, None, "the probe found no seventh row");

        let past = delimited_rows_window(&csv, ',', 9, 2);
        assert!(past.rows.is_empty() && past.next_row.is_none());
    }

    #[test]
    fn unclosed_quote_swallows_the_rest_into_one_final_cell() {
        let w = delimited_rows_window("a,\"unclosed\nb", ',', 0, 10);
        assert_eq!(w.rows, vec![vec!["a", "unclosed\nb"]]);
        assert_eq!(w.next_row, None);
    }

    #[test]
    fn stray_quote_mid_cell_is_literal_not_a_quote_open() {
        // an inch mark must not swallow the rest of the file
        let w = delimited_rows_window("尺寸,备注\n3,5\" x 7,qty\n", ',', 0, 10);
        assert_eq!(w.rows[1], ["3", "5\" x 7", "qty"]);
        assert_eq!(w.rows.len(), 2, "the trailing newline adds no row");
    }
}
