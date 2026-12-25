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

/// Quote-aware byte ranges `[row_start, row_end)` of every row in a
/// delimited sheet, offsets into the original `text` (BOM included in the
/// first range). The row ranges include their trailing line terminator so a
/// window can be parsed from `text[offsets[start].0..offsets[end-1].1]`
/// without touching a single byte before `start`. Returns
/// `ExtractError::TooLarge` when the row count or 16B/row index estimate
/// exceeds the budget.
pub fn delimited_row_offsets(
    text: &str,
    delim: char,
    max_rows: usize,
    max_bytes: usize,
) -> Result<Vec<(usize, usize)>, ExtractError> {
    let body = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let shift = text.len() - body.len();
    let mut offsets = Vec::new();
    let mut row_start = 0usize;
    // The quote rule mirrors delimited_rows_window: a quote opens quoted
    // mode only at the start of a cell; "" inside quotes is one literal quote.
    let mut cell_non_empty = false;
    let mut delimiter_seen = false;
    let mut in_quotes = false;
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if in_quotes {
            match c {
                '"' if chars.peek().map(|(_, next)| *next) == Some('"') => {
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
                let end = if c == '\r' && chars.peek().map(|(_, next)| *next) == Some('\n') {
                    chars.next().unwrap().0 + 1
                } else {
                    i + c.len_utf8()
                };
                if offsets.len() >= max_rows || offsets.len().saturating_mul(16) >= max_bytes {
                    return Err(ExtractError::TooLarge);
                }
                offsets.push((row_start + shift, end + shift));
                row_start = end;
                cell_non_empty = false;
                delimiter_seen = false;
            }
            _ => cell_non_empty = true,
        }
    }
    // Mirror delimited_rows_window's final-row rule: an empty tail with no
    // cell content and no delimiter since the last line break is not a row.
    if cell_non_empty || delimiter_seen {
        if offsets.len() >= max_rows || offsets.len().saturating_mul(16) >= max_bytes {
            return Err(ExtractError::TooLarge);
        }
        offsets.push((row_start + shift, body.len() + shift));
    }
    Ok(offsets)
}

/// Parse a whole binary workbook (xlsx/xls) into a row grid once. The preview
/// session cache uses this so subsequent windows only slice the grid.
/// `ExtractError::TooLarge` means the grid exceeded `max_rows` /
/// `max_bytes` (window fallback); other errors mean parse failure.
pub fn workbook_rows_all(
    bytes: &[u8],
    ext: &str,
    timeout: Duration,
    max_rows: usize,
    max_bytes: usize,
) -> Result<Vec<Vec<String>>, ExtractError> {
    sheet::workbook_rows_all(bytes, ext, timeout, max_rows, max_bytes)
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

    #[test]
    fn row_offsets_cover_quoted_cells_and_match_window_slices() {
        let csv = "\u{FEFF}姓名,备注\r\n张三,\"负责,索引\"\r\n李四,\"say \"\"hi\"\"\"\n王五,\"两\n行\"\n尾,行";
        let offsets = delimited_row_offsets(csv, ',', 100, 10_000).expect("offsets");
        assert_eq!(offsets.len(), 5, "one range per logical row (quoted newline stays inside)");
        let all = delimited_rows_window(csv, ',', 0, 100);
        assert_eq!(all.rows.len(), 5);
        let mut assembled = Vec::new();
        let mut start = 0;
        while start < offsets.len() {
            let end = (start + 2).min(offsets.len());
            let slice = &csv[offsets[start].0..offsets[end - 1].1];
            let win = delimited_rows_window(slice, ',', 0, 2);
            assembled.extend(win.rows);
            start = end;
        }
        assert_eq!(assembled, all.rows, "slice-by-offset windows reproduce full parse exactly");
    }

    #[test]
    fn row_offsets_enforce_explicit_row_and_byte_budgets() {
        let csv = "a,1\nb,2\nc,3\n";
        assert_eq!(
            delimited_row_offsets(csv, ',', 2, 10_000),
            Err(ExtractError::TooLarge),
            "row budget"
        );
        assert_eq!(
            delimited_row_offsets(csv, ',', 100, 16),
            Err(ExtractError::TooLarge),
            "index byte budget (3 rows * 16B = 48B)"
        );
        assert_eq!(delimited_row_offsets(csv, ',', 3, 100).unwrap().len(), 3);
    }

    #[test]
    fn row_offsets_agree_with_window_on_empty_quoted_tails_and_unterminated_rows() {
        // The final-row rule must be shared, not just "row_start < body.len()":
        // '""' parses to zero rows, while a lone delimiter or text is one row.
        for (text, expected_rows) in [
            ("\"\"", vec![]),
            ("", vec![]),
            ("a,b\n\"\"", vec![vec!["a", "b"]]),
            ("\"\",", vec![vec!["", ""]]),
            ("a,", vec![vec!["a", ""]]),
            ("a,b\nc,d", vec![vec!["a", "b"], vec!["c", "d"]]),
            ("a,b\r\n", vec![vec!["a", "b"]]),
            ("\"\"\n", vec![vec![""]]),
        ] {
            let offsets = delimited_row_offsets(text, ',', 100, 10_000).expect("offsets");
            let window = delimited_rows_window(text, ',', 0, 100);
            assert_eq!(
                offsets.len(),
                window.rows.len(),
                "offset count must match parsed rows for {text:?}"
            );
            assert_eq!(window.rows, expected_rows, "parsed rows for {text:?}");
            let mut assembled = Vec::new();
            for &(s, e) in &offsets {
                assembled.extend(delimited_rows_window(&text[s..e], ',', 0, 100).rows);
            }
            assert_eq!(assembled, window.rows, "offset slices reproduce window for {text:?}");
        }
    }
}
