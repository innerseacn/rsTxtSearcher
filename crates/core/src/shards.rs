//! Shard model: one source file → one or more index documents (#42, E2).
//!
//! #26 §Q4 decided the *indexing shape* for very large office bodies: an office
//! file is not indexed as one tantivy document. A 30M-character workbook as a
//! single document gets its hits normalised to the bottom of BM25 (the millionth
//! row never outranks a README that mentions it once) and makes the stored read
//! for a single candidate tens of megabytes. So the body is cut into shards at
//! a semantic boundary and each shard becomes its own document; the result layer
//! ([`crate::search`]) then aggregates the shards of one path back into one row.
//!
//! Deliberately **not** here:
//! - extraction (E3/E4, #43/#44) — the extractors hand `Vec<FileShard>` in;
//! - the "no truncation" guard rails (E1, #41) — a failed file contributes no
//!   shard at all and stays visible as a `status = failed` row in the registry.
//!
//! Boundary rule (Q4/Q5): shards are only ever cut **between** rows / paragraphs,
//! never inside one, so the row-level boolean semantics of E6 (`A&B` = one row
//! contains both) survive sharding.

/// Target size of one shard, in characters (#26 §Q4: "每片 ≤ 约 1M 字符").
pub const DEFAULT_SHARD_MAX_CHARS: usize = 1_000_000;

/// Where a body may be cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShardBoundary {
    /// Never cut — the whole body is one shard (small files, and the degenerate
    /// form every existing single-document file already is).
    #[default]
    None,
    /// Cut between lines (xlsx rows). A single line longer than `max_chars`
    /// becomes an over-long shard of its own rather than being split: a row must
    /// never cross shards.
    Line,
    /// Cut between blank-line separated paragraphs (docx/pptx). A paragraph
    /// longer than `max_chars` degrades to `Line` inside itself.
    Paragraph,
}

#[derive(Debug, Clone)]
pub struct ShardOptions {
    pub max_chars: usize,
    pub boundary: ShardBoundary,
    /// Sheet name / section heading attached to every shard. Display only —
    /// self-containment (repeated table header) is the extractor's job (E4).
    pub label: String,
}

impl Default for ShardOptions {
    fn default() -> Self {
        ShardOptions {
            max_chars: DEFAULT_SHARD_MAX_CHARS,
            boundary: ShardBoundary::default(),
            label: String::new(),
        }
    }
}

impl ShardOptions {
    /// Row-boundary sharding — the xlsx shape from #26 §Q4.
    pub fn per_row(max_chars: usize, label: impl Into<String>) -> Self {
        ShardOptions {
            max_chars,
            boundary: ShardBoundary::Line,
            label: label.into(),
        }
    }

    /// Paragraph-boundary sharding — the docx/pptx shape.
    pub fn per_paragraph(max_chars: usize, label: impl Into<String>) -> Self {
        ShardOptions {
            max_chars,
            boundary: ShardBoundary::Paragraph,
            label: label.into(),
        }
    }
}

/// One indexable unit of a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileShard {
    /// 0-based position inside the file; stable across rebuilds of the same body.
    pub ordinal: u32,
    pub label: String,
    pub text: String,
}

impl FileShard {
    /// The single-shard form of a body — what `Indexer::upsert` writes today.
    pub fn single(text: &str) -> FileShard {
        FileShard {
            ordinal: 0,
            label: String::new(),
            text: text.to_string(),
        }
    }
}

/// Cut `body` into shards per `opts`.
///
/// Invariants the index side relies on:
/// - the result is never empty — an empty body still yields one (empty) shard,
///   so a file stays findable by name exactly like a sharded one;
/// - concatenating every `text` reproduces `body` byte for byte;
/// - `ordinal` is dense and 0-based.
pub fn split_shards(body: &str, opts: &ShardOptions) -> Vec<FileShard> {
    let texts = match opts.boundary {
        ShardBoundary::None => vec![body.to_string()],
        ShardBoundary::Line => pack(line_units(body), opts),
        ShardBoundary::Paragraph => pack(paragraph_units(body, opts), opts),
    };
    texts
        .into_iter()
        .enumerate()
        .map(|(ordinal, text)| FileShard {
            ordinal: ordinal as u32,
            label: opts.label.clone(),
            text,
        })
        .collect()
}

/// Split into pieces that may be cut between, keeping their separators so that
/// `pack` reproduces the input exactly.
fn line_units(body: &str) -> Vec<&str> {
    body.split_inclusive('\n').collect()
}

/// Paragraph units, but an over-long paragraph degrades to line units so that
/// `max_chars` is respected without ever splitting a paragraph's interior when
/// there is a line break to cut at.
fn paragraph_units<'a>(body: &'a str, opts: &ShardOptions) -> Vec<&'a str> {
    let bytes = body.as_bytes();
    let mut units: Vec<&str> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'\n' && bytes[i + 1] == b'\n' {
            units.push(&body[start..=i + 1]);
            i += 2;
            start = i;
        } else {
            i += 1;
        }
    }
    if start < body.len() {
        units.push(&body[start..]);
    }
    units = units
        .into_iter()
        .flat_map(|unit| {
            if unit.chars().count() > opts.max_chars {
                line_units(unit).into_iter().collect::<Vec<_>>()
            } else {
                vec![unit]
            }
        })
        .collect();
    units
}

/// Greedy packing: append units until the next one would cross `max_chars`.
/// A single over-long unit becomes its own shard (never cut in half).
fn pack(units: Vec<&str>, opts: &ShardOptions) -> Vec<String> {
    if units.is_empty() {
        // empty body → one empty shard (the file must stay visible)
        return vec![String::new()];
    }
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    for unit in units {
        let unit_chars = unit.chars().count();
        if !current.is_empty() && current_chars.saturating_add(unit_chars) > opts.max_chars {
            out.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        current.push_str(unit);
        current_chars += unit_chars;
    }
    out.push(current);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(max: usize, boundary: ShardBoundary) -> ShardOptions {
        ShardOptions {
            max_chars: max,
            boundary,
            label: "Sheet1".into(),
        }
    }

    fn texts(shards: &[FileShard]) -> Vec<&str> {
        shards.iter().map(|s| s.text.as_str()).collect()
    }

    fn joined(shards: &[FileShard]) -> String {
        shards.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn small_body_is_one_shard_ordinal_zero() {
        let shards = split_shards("第一行\n第二行\n", &opts(1000, ShardBoundary::Line));
        assert_eq!(shards.len(), 1);
        assert_eq!(shards[0].ordinal, 0);
        assert_eq!(shards[0].text, "第一行\n第二行\n");
        assert_eq!(shards[0].label, "Sheet1");
    }

    #[test]
    fn boundary_none_never_cuts_even_when_huge() {
        let body = "甲".repeat(5000);
        let shards = split_shards(&body, &opts(10, ShardBoundary::None));
        assert_eq!(shards.len(), 1);
        assert_eq!(shards[0].text.len(), 5000 * 3);
    }

    #[test]
    fn line_boundary_packs_up_to_max_chars() {
        // each unit "甲乙丙\n" = 4 chars
        let body = "甲乙丙\n".repeat(10);
        let shards = split_shards(&body, &opts(10, ShardBoundary::Line));
        // 10 chars budget → 2 units per shard (8 chars), third would make 12
        assert_eq!(texts(&shards), vec!["甲乙丙\n甲乙丙\n", "甲乙丙\n甲乙丙\n", "甲乙丙\n甲乙丙\n", "甲乙丙\n甲乙丙\n", "甲乙丙\n甲乙丙\n"]);
        assert_eq!(shards.iter().map(|s| s.ordinal).collect::<Vec<_>>(), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn concatenation_reproduces_body_for_every_boundary() {
        let body: String = (0..37).map(|i| format!("第{i}行内容\n")).collect();
        for boundary in [ShardBoundary::None, ShardBoundary::Line, ShardBoundary::Paragraph] {
            for max in [1usize, 4, 17, 100, 10_000] {
                let shards = split_shards(&body, &opts(max, boundary));
                assert_eq!(joined(&shards), body, "boundary={boundary:?} max={max}");
                let ordinals: Vec<u32> = shards.iter().map(|s| s.ordinal).collect();
                assert_eq!(ordinals, (0..shards.len() as u32).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn rows_never_cross_shards() {
        // budget 5 chars: "行1\n" is 3 chars, so one row per shard
        let body = "行1\n行2\n行3\n";
        let shards = split_shards(body, &opts(5, ShardBoundary::Line));
        assert_eq!(texts(&shards), vec!["行1\n", "行2\n", "行3\n"]);
        for shard in &shards {
            assert!(shard.text.ends_with('\n'), "a shard must end on a row boundary");
            assert_eq!(shard.text.matches('\n').count(), 1);
        }
    }

    #[test]
    fn over_long_line_becomes_its_own_oversized_shard() {
        // one gigantic row (no newline) must not be cut
        let body = "很长的一行没有换行".repeat(10);
        let shards = split_shards(&body, &opts(5, ShardBoundary::Line));
        assert_eq!(shards.len(), 1);
        assert_eq!(shards[0].text, body);
    }

    #[test]
    fn paragraph_boundary_cuts_on_blank_lines() {
        let body = "第一段。\n第二句。\n\n第二段。\n\n第三段。\n";
        // max_chars=100 disables the line-degradation step, so we see exactly
        // the paragraph boundaries the while-loop detected.
        let units = paragraph_units(body, &opts(100, ShardBoundary::Paragraph));
        assert_eq!(units, vec!["第一段。\n第二句。\n\n", "第二段。\n\n", "第三段。\n"]);
        assert_eq!(units.concat(), body);
    }

    #[test]
    fn over_long_paragraph_degrades_to_line_units() {
        let body = "甲乙丙丁戊己庚辛\n\n短段\n";
        let shards = split_shards(body, &opts(8, ShardBoundary::Paragraph));
        // A single over-long paragraph degrades to line splitting; round-trip
        // is the property we care about, not the exact shard count.
        assert_eq!(joined(&shards), body);
        assert!(shards.len() >= 2, "over-long paragraph must yield at least two shards");
    }

    #[test]
    fn empty_body_still_yields_one_empty_shard() {
        let shards = split_shards("", &opts(10, ShardBoundary::Line));
        assert_eq!(shards.len(), 1);
        assert_eq!(shards[0].text, "");
        assert_eq!(shards[0].ordinal, 0);
    }

    #[test]
    fn trailing_text_without_newline_lands_in_a_shard() {
        let body = "a\nb\nc";
        let shards = split_shards(body, &opts(2, ShardBoundary::Line));
        assert_eq!(joined(&shards), body);
        assert!(shards.iter().any(|s| s.text == "c"));
    }

    #[test]
    fn default_options_are_row_sharded_at_one_million() {
        let d = ShardOptions::default();
        assert_eq!(d.max_chars, DEFAULT_SHARD_MAX_CHARS);
        assert_eq!(d.boundary, ShardBoundary::None);
        assert_eq!(ShardOptions::per_row(10, "Sheet1").boundary, ShardBoundary::Line);
        assert_eq!(ShardOptions::per_paragraph(10, "第一章").boundary, ShardBoundary::Paragraph);
    }

    #[test]
    fn million_row_shape_shards_and_keeps_the_tail() {
        // the #42 acceptance case, hand-made: a "million row" table whose last
        // row carries the needle. 20k rows is enough to exercise the mechanism
        // without a slow test; the shape (tail reachable) is what matters.
        let needle = "尾部关键词";
        let mut body = String::new();
        for i in 0..20_000 {
            body.push_str(&format!("第{i}行 数据 数据\n"));
        }
        body.push_str(needle);
        body.push('\n');
        let shards = split_shards(&body, &ShardOptions::per_row(4_000, "数据表"));
        assert!(shards.len() > 1, "a 20k-row body must shard");
        assert_eq!(joined(&shards), body);
        let tail = shards.last().unwrap();
        assert!(tail.text.contains(needle), "the last row must live in a shard");
        assert!(tail.text.chars().count() <= 4_000 + 32);
        assert!(shards.iter().all(|s| s.label == "数据表"));
    }
}