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
    let (body, _) = strip_bom(text);
    let mut scanner = DelimitedScanner::new(body, delim);
    let mut sink = RowSink::new(start, max_rows);
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();

    for event in &mut scanner {
        match event {
            DelimitedEvent::Cell(c) => cell.push(c),
            DelimitedEvent::CellEnd => row.push(std::mem::take(&mut cell)),
            DelimitedEvent::RowEnd(_) => {
                row.push(std::mem::take(&mut cell));
                if !sink.row(std::mem::take(&mut row)) {
                    return sink.finish();
                }
            }
        }
    }
    if scanner.has_pending_row() {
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
    let (body, shift) = strip_bom(text);
    let mut scanner = DelimitedScanner::new(body, delim);
    let mut offsets = Vec::new();
    let mut row_start = 0usize;
    let mut push_row = |start: usize, end: usize| -> Result<(), ExtractError> {
        if offsets.len() >= max_rows || offsets.len().saturating_mul(16) >= max_bytes {
            return Err(ExtractError::TooLarge);
        }
        offsets.push((start + shift, end + shift));
        Ok(())
    };

    for event in &mut scanner {
        if let DelimitedEvent::RowEnd(end) = event {
            push_row(row_start, end)?;
            row_start = end;
        }
    }
    if scanner.has_pending_row() {
        push_row(row_start, body.len())?;
    }
    Ok(offsets)
}

/// Drop a leading BOM and report its byte length so offsets can be expressed
/// in the original text's coordinates.
fn strip_bom(text: &str) -> (&str, usize) {
    let body = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    (body, text.len() - body.len())
}

/// One step of the shared delimited-text scan.
enum DelimitedEvent {
    /// A character of the current cell (quote escapes already resolved).
    Cell(char),
    /// A delimiter outside quotes ended the current cell.
    CellEnd,
    /// A row terminator ended the row; carries the byte offset just past it.
    RowEnd(usize),
}

/// The single quote/line state machine for delimited sheets, driving both
/// [`delimited_rows_window`] (cell strings) and [`delimited_row_offsets`]
/// (byte ranges). Quote escaping, CRLF collapsing and the final-row rule
/// live here so the two callers cannot drift apart.
struct DelimitedScanner<'a> {
    delim: char,
    chars: std::iter::Peekable<std::str::CharIndices<'a>>,
    in_quotes: bool,
    cell_non_empty: bool,
    delimiter_seen: bool,
}

impl<'a> DelimitedScanner<'a> {
    fn new(body: &'a str, delim: char) -> Self {
        Self {
            delim,
            chars: body.char_indices().peekable(),
            in_quotes: false,
            cell_non_empty: false,
            delimiter_seen: false,
        }
    }

    /// Whether content after the last terminator forms a final row: a lone
    /// empty quoted cell or a trailing newline does not.
    fn has_pending_row(&self) -> bool {
        self.cell_non_empty || self.delimiter_seen
    }
}

impl Iterator for DelimitedScanner<'_> {
    type Item = DelimitedEvent;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (i, c) = self.chars.next()?;
            if self.in_quotes {
                match c {
                    '"' if self.chars.peek().map(|(_, next)| *next) == Some('"') => {
                        self.chars.next();
                        self.cell_non_empty = true;
                        return Some(DelimitedEvent::Cell('"'));
                    }
                    '"' => self.in_quotes = false,
                    _ => {
                        self.cell_non_empty = true;
                        return Some(DelimitedEvent::Cell(c));
                    }
                }
                continue;
            }
            match c {
                '"' if !self.cell_non_empty => {
                    self.in_quotes = true;
                    continue;
                }
                '"' => {
                    self.cell_non_empty = true;
                    return Some(DelimitedEvent::Cell('"'));
                }
                c if c == self.delim => {
                    self.cell_non_empty = false;
                    self.delimiter_seen = true;
                    return Some(DelimitedEvent::CellEnd);
                }
                '\n' | '\r' => {
                    let end = if c == '\r'
                        && self.chars.peek().map(|(_, next)| *next) == Some('\n')
                    {
                        self.chars.next().unwrap().0 + 1
                    } else {
                        i + c.len_utf8()
                    };
                    self.cell_non_empty = false;
                    self.delimiter_seen = false;
                    return Some(DelimitedEvent::RowEnd(end));
                }
                _ => {
                    self.cell_non_empty = true;
                    return Some(DelimitedEvent::Cell(c));
                }
            }
        }
    }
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

    #[test]
    fn row_offsets_exact_ranges_match_window_on_bom_crlf_quotes_and_tails() {
        let csv = "\u{FEFF}a,\"x\r\ny\"\r\n\"say \"\"hi\"\"\",\r\n\r\n";
        let parts = ["a,\"x\r\ny\"\r\n", "\"say \"\"hi\"\"\",\r\n", "\r\n"];
        let mut expected = Vec::new();
        let mut pos = csv.len() - csv.trim_start_matches('\u{FEFF}').len();
        for part in parts {
            assert!(csv[pos..].starts_with(part), "offset {pos} must start at {part:?}");
            expected.push((pos, pos + part.len()));
            pos += part.len();
        }
        assert_eq!(pos, csv.len(), "the trailing terminator adds no phantom row");
        assert_eq!(
            delimited_row_offsets(csv, ',', 100, 10_000).expect("offsets"),
            expected
        );
        let all = delimited_rows_window(csv, ',', 0, 100);
        assert_eq!(
            all.rows,
            vec![
                vec!["a", "x\r\ny"],
                vec!["say \"hi\"", ""],
                vec![""],
            ]
        );
        for (i, &(s, e)) in expected.iter().enumerate() {
            assert_eq!(
                delimited_rows_window(&csv[s..e], ',', 0, 100).rows,
                vec![all.rows[i].clone()],
                "each offset slice parses as one window row"
            );
        }
    }

    #[test]
    fn row_offsets_and_window_agree_on_stray_quotes_and_empty_crlf_tails() {
        for (text, expected_rows) in [
            (
                "尺寸,备注\r\n3,5\" x 7,qty\r\n",
                vec![vec!["尺寸", "备注"], vec!["3", "5\" x 7", "qty"]],
            ),
            ("\"\"\r\n", vec![vec![""]]),
            ("\"\"", vec![]),
            ("a,\r\n", vec![vec!["a", ""]]),
            ("a,\r\n\"\"", vec![vec!["a", ""]]),
            ("a,\r\n\"\"\r", vec![vec!["a", ""], vec![""]]),
        ] {
            let offsets = delimited_row_offsets(text, ',', 100, 10_000).expect("offsets");
            let window = delimited_rows_window(text, ',', 0, 100);
            assert_eq!(window.rows, expected_rows, "parsed rows for {text:?}");
            let mut assembled = Vec::new();
            for &(s, e) in &offsets {
                assembled.extend(delimited_rows_window(&text[s..e], ',', 0, 100).rows);
            }
            assert_eq!(
                offsets.len(),
                window.rows.len(),
                "offset count must match parsed rows for {text:?}"
            );
            assert_eq!(assembled, window.rows, "offset slices reproduce window for {text:?}");
        }
    }
}
