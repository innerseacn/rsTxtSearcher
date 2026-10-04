//! PDF text extraction.
//!
//! Scope decisions live in `CONTEXT.md` under "PDF 文本层"; the short version:
//! only the *text layer* is indexed (no OCR), pages are concatenated into one
//! continuous text with no page markers, and three guards keep a hostile or
//! merely enormous PDF from taking the scan down with it. None of them
//! shortens the text: past a guard the file is declined outright, because a
//! silently shortened PDF is indistinguishable from a complete one — its tail
//! is simply not searchable (#47/#51).
//! Character mapping goes through `unpdf`, chosen because it is the only
//! pure-Rust option that ships the Adobe CID registry tables — without them a
//! Type0/CID font without `/ToUnicode` yields nothing but gaps.

use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use crate::{ExtractError, Extracted};

/// Wall-clock ceiling for extracting one PDF.
pub const PDF_TIMEOUT: Duration = Duration::from_secs(5);

/// Character ceiling on the *extracted* text of one PDF. Unlike
/// [`crate::MAX_BYTES`] this measures the extracted text, because a PDF's byte
/// length says nothing about how much text it holds.
///
/// Past it extraction fails with [`ExtractError::TooLarge`] and nothing is
/// indexed; there is deliberately no truncation (that was the 2M cap #51
/// removed, and it was pure data loss: `unpdf` had already parsed the whole
/// document, so the cap only dropped the tail — silently, with the truncated
/// registry row looking identical to a complete one).
///
/// This is the one guard that actually bounds peak memory. It is set an order of
/// magnitude above reality — a 64 MiB PDF measures ~16M characters — so it only
/// bites pathological files, which is exactly where bounding matters.
pub const PDF_MAX_EXTRACTED_CHARS: usize = 20_000_000;

/// Largest PDF read into memory at all. PDFs cannot be truncated like text
/// files (a half-read PDF is a broken PDF), so oversized ones are declined
/// rather than cut.
pub const PDF_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) fn extract_pdf_bytes(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    extract_pdf_within(bytes, PDF_MAX_EXTRACTED_CHARS, PDF_TIMEOUT)
}

pub(crate) fn extract_pdf_file(path: &Path) -> Result<Extracted, ExtractError> {
    extract_pdf_file_within(
        path,
        PDF_MAX_FILE_BYTES,
        PDF_MAX_EXTRACTED_CHARS,
        PDF_TIMEOUT,
    )
}

/// Read `path` under explicit ceilings. Parameters exist so the guards can be
/// tested without a 64 MiB fixture; production callers use the constants.
fn extract_pdf_file_within(
    path: &Path,
    max_file_bytes: u64,
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    if std::fs::metadata(path)?.len() > max_file_bytes {
        return Err(ExtractError::TooLarge);
    }
    extract_pdf_within(&std::fs::read(path)?, max_chars, timeout)
}

/// Parse `bytes` as a PDF under an explicit character ceiling and wall-clock
/// budget. Both are parameters so the guards can be tested without a
/// multi-megabyte fixture; production callers use the constants above.
fn extract_pdf_within(
    bytes: &[u8],
    max_chars: usize,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    // A PDF parser has no cancellation point we can reach from here, so the
    // budget is enforced by parking the parse on its own thread and walking
    // away from it. The abandoned thread keeps running until it finishes and
    // then dies on its failed send; it holds that PDF's memory meanwhile.
    let input = bytes.to_vec();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let parsed = unpdf::parse_bytes(&input)
            .map(|doc| doc.plain_text())
            .map_err(|e| ExtractError::Parse(e.to_string()));
        let _ = tx.send(parsed);
    });

    match rx.recv_timeout(timeout) {
        Ok(result) => {
            let text = result?;
            // All or nothing: a PDF past the ceiling is declined, never
            // shortened. Truncating here would only discard a tail the parse
            // has already paid for, and would do it invisibly (#51).
            if text.chars().count() > max_chars {
                return Err(ExtractError::TooLarge);
            }
            Ok(Extracted {
                text,
                truncated: false,
            })
        }
        Err(_) => Err(ExtractError::Timeout),
    }
}

/// PDF extraction tests.
///
/// The fixtures under `fixtures/corpus/pdf/` are byte-stable outputs of
/// `scripts/generate-pdf-fixtures.py`; poppler's `pdftotext` is the
/// independent oracle they were validated against. Assertions use `contains`
/// rather than exact equality: unpdf owns its block/whitespace layout, but the
/// characters recovered are the contract.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{extract, extract_bytes, is_extractable, ExtractError};
    use std::path::{Path as StdPath, PathBuf};

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/corpus/pdf")
            .join(name)
    }

    fn extract_fixture(name: &str) -> Extracted {
        extract(&fixture(name)).expect("fixture must extract")
    }

    #[test]
    fn latin_pdf_yields_its_text() {
        let out = extract_fixture("latin_plain.pdf");
        assert!(
            out.text.contains("Hello rsTxtSearcher"),
            "got {:?}",
            out.text
        );
        assert!(
            out.text.contains("PDF indexing corpus"),
            "got {:?}",
            out.text
        );
        assert!(!out.truncated);
    }

    #[test]
    fn cjk_pdf_with_tounicode_yields_chinese() {
        let out = extract_fixture("cjk_tounicode.pdf");
        assert!(out.text.contains("全文搜索引擎原理"), "got {:?}", out.text);
        assert!(
            out.text.contains("北京地铁四号线贯通"),
            "got {:?}",
            out.text
        );
    }

    /// The gate for this whole increment: a Type0/CID font whose only
    /// character map is the predefined /UniGB-UCS2-H encoding. Recovering the
    /// text here needs Adobe CID registry tables, which is exactly what
    /// pdf-extract cannot do.
    #[test]
    fn cjk_pdf_without_tounicode_yields_chinese() {
        let out = extract_fixture("cjk_predefined.pdf");
        assert!(out.text.contains("全文搜索引擎原理"), "got {:?}", out.text);
        assert!(
            out.text.contains("北京地铁四号线贯通"),
            "got {:?}",
            out.text
        );
    }

    #[test]
    fn pages_are_concatenated_in_document_order() {
        let out = extract_fixture("twopage.pdf");
        let first = out.text.find("First page marker").expect("page one text");
        let second = out.text.find("Second page marker").expect("page two text");
        assert!(first < second, "pages out of order: {:?}", out.text);
        assert!(out.text.contains("tail line on page two"));
    }

    /// A scanned document is indexed with empty content, not rejected:
    /// silently dropping it would read to the user as "file does not exist".
    #[test]
    fn image_only_pdf_is_empty_text_not_an_error() {
        let out = extract_fixture("image_only.pdf");
        assert_eq!(out.text.trim(), "", "got {:?}", out.text);
        assert!(!out.truncated);
    }

    #[test]
    fn many_pages_extracts_every_page() {
        let out = extract_fixture("many_pages.pdf");
        let head = &out.text[..out.text.len().min(80)];
        assert!(out.text.contains("page 0 marker"), "got head {head:?}");
        assert!(out.text.contains("page 39 marker"));
    }

    #[test]
    fn text_past_the_character_ceiling_fails_instead_of_being_truncated() {
        let bytes = std::fs::read(fixture("latin_plain.pdf")).unwrap();
        let err = extract_pdf_within(&bytes, 10, PDF_TIMEOUT)
            .expect_err("past the ceiling the file is declined, not shortened");
        assert_eq!(err, ExtractError::TooLarge);
    }

    /// The complement of the guard above: a file *under* the ceiling comes out
    /// whole, and `truncated` is never set on the PDF path.
    #[test]
    fn a_pdf_under_the_ceiling_comes_out_whole_and_untruncated() {
        let bytes = std::fs::read(fixture("many_pages.pdf")).unwrap();
        let out = extract_pdf_within(&bytes, PDF_MAX_EXTRACTED_CHARS, PDF_TIMEOUT).expect("parses");
        assert!(!out.truncated, "the PDF path never truncates");
        for i in (0..40).step_by(7) {
            let marker = format!("page {i} marker");
            assert!(
                out.text.contains(&marker),
                "missing {marker}: {:?}",
                out.text
            );
        }
        assert!(
            out.text.contains("page 39 marker"),
            "tail page must survive"
        );
    }

    /// The regression this increment exists for (#47): a PDF past the *old* 2M
    /// cap must come out whole, tail included. The sample is generated rather
    /// than committed — millions of characters do not belong in git:
    ///
    /// ```text
    /// python3 scripts/generate-pdf-fixtures.py --stress /tmp/rstxt-stress --pages 1000
    /// RSTXT_STRESS_PDF=/tmp/rstxt-stress/stress_latin.pdf \
    ///   cargo test --offline -p rstxt-parsers -- --ignored big_pdf_is_not_truncated
    /// ```
    #[test]
    #[ignore = "needs a generated >2M character PDF; see the doc comment"]
    fn big_pdf_is_not_truncated() {
        let path = std::env::var("RSTXT_STRESS_PDF")
            .expect("RSTXT_STRESS_PDF must point at a generated stress PDF");
        let out = extract(std::path::Path::new(&path)).expect("stress PDF must extract");
        let chars = out.text.chars().count();
        assert!(
            chars > 2_000_000,
            "sample is not past the old cap ({chars} chars), nothing is proven"
        );
        assert!(!out.truncated, "a PDF is never truncated any more");
        assert!(
            out.text.contains("tail marker on the final page"),
            "the tail must survive: the old cap dropped everything from ~page 250 on"
        );
    }

    #[test]
    fn pdf_over_the_file_ceiling_is_declined_without_reading_it() {
        let err = extract_pdf_file_within(
            &fixture("latin_plain.pdf"),
            16,
            PDF_MAX_EXTRACTED_CHARS,
            PDF_TIMEOUT,
        )
        .unwrap_err();
        assert_eq!(err, ExtractError::TooLarge);
    }

    #[test]
    fn a_pdf_that_never_finishes_hits_the_timeout() {
        let bytes = std::fs::read(fixture("many_pages.pdf")).unwrap();
        let err = extract_pdf_within(&bytes, PDF_MAX_EXTRACTED_CHARS, Duration::ZERO).unwrap_err();
        assert_eq!(err, ExtractError::Timeout);
    }

    /// Dispatch is by category, not by content sniffing: these bytes under a
    /// `.txt` path take the decode pipeline (and come out as raw source,
    /// since a small PDF carries no NUL to sniff), while a `.pdf` path takes
    /// the text-layer path.
    #[test]
    fn pdf_dispatch_follows_the_category_not_the_bytes() {
        let bytes = std::fs::read(fixture("latin_plain.pdf")).unwrap();

        let pdf = extract_bytes(&bytes, StdPath::new("/t/paper.pdf")).unwrap();
        assert!(pdf.text.contains("Hello rsTxtSearcher"));

        let txt = extract_bytes(&bytes, StdPath::new("/t/notes.txt")).unwrap();
        assert!(
            txt.text.contains("%PDF-1.7") && txt.text.contains("/Type /Catalog"),
            "the pdf parser must be unreachable from a .txt path"
        );
        assert!(
            !pdf.text.contains("%PDF-1.7") && !pdf.text.contains("/Type /Catalog"),
            "the pdf path returns extracted text, not the file source: {:?}",
            pdf.text
        );

        let unsupported = extract_bytes(&bytes, StdPath::new("/t/a.xlsx")).unwrap_err();
        // #44 added xlsx extractor: PDF bytes are not a valid zip → Parse, not Unsupported
        assert!(
            matches!(unsupported, ExtractError::Parse(_)),
            "xlsx path must try the sheet extractor, got {unsupported:?}"
        );
    }

    #[test]
    fn is_extractable_covers_text_code_pdf_and_sheet() {
        for p in ["/t/a.txt", "/t/a.rs", "/t/a.pdf", "/t/a.xlsx", "/t/a.xls"] {
            assert!(is_extractable(StdPath::new(p)), "{p} must be extractable");
        }
        for p in ["/t/a.png", "/t/a.zip"] {
            assert!(!is_extractable(StdPath::new(p)), "{p} must not be");
        }
        assert!(is_extractable(StdPath::new("/t/a.docx")));
        assert!(is_extractable(StdPath::new("/t/a.pptx")));
    }

    #[test]
    fn corrupt_pdf_reports_a_parse_failure() {
        let err = extract_bytes(b"not a pdf at all", StdPath::new("/t/broken.pdf")).unwrap_err();
        assert!(
            matches!(err, ExtractError::Parse(_)),
            "expected Parse, got {err:?}"
        );
    }
}
