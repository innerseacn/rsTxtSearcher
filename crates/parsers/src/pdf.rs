//! PDF text extraction.
//!
//! Scope decisions live in `GLOSSARY.md` under "PDF 文本层"; the short version:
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

/// The budget production extraction actually runs under: [`PDF_TIMEOUT`], or
/// `RSTXT_PDF_TIMEOUT_SECS` when that env is set. The override exists for the
/// scanner-level stress test (#141): a debug build on a slow CI runner cannot
/// prove the no-truncation contract inside the production 5s, so CI widens the
/// clock instead of shrinking the sample (the tail must stay past the old 2M
/// cut for the regression to mean anything). Unset everywhere else — prod
/// behavior is unchanged.
pub fn effective_pdf_timeout() -> Duration {
    match std::env::var("RSTXT_PDF_TIMEOUT_SECS").ok().and_then(|s| s.parse::<u64>().ok()) {
        Some(secs) if secs > 0 => Duration::from_secs(secs),
        _ => PDF_TIMEOUT,
    }
}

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
    extract_pdf_within(bytes, PDF_MAX_EXTRACTED_CHARS, effective_pdf_timeout())
}

pub(crate) fn extract_pdf_file(path: &Path) -> Result<Extracted, ExtractError> {
    extract_pdf_file_within(
        path,
        PDF_MAX_FILE_BYTES,
        PDF_MAX_EXTRACTED_CHARS,
        effective_pdf_timeout(),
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
        // #299: unpdf's default options leave Document.resources empty
        // (extract_resources is off since 0.4.0), so the scanned-page signal
        // has to be requested on this one parse. No second parse, no change
        // to plain_text() or the CJK mapping — we only keep the resource
        // inventory that the same pass already builds.
        let parsed = unpdf::parse_bytes_with_options(
            &input,
            unpdf::ParseOptions::new().with_resources(true),
        )
        .map(|doc| {
            let text = doc.plain_text();
            // Three signals: a scanned PDF has pages, no text layer, and at
            // least one image resource. A blank PDF has no image, so it is
            // NOT mistaken for a scan (#299 three-signal rule).
            let no_text_layer = doc.page_count() > 0
                && text.trim().is_empty()
                && doc.resources.values().any(|r| r.is_image());
            (text, no_text_layer)
        })
        .map_err(|e| ExtractError::Parse(e.to_string()));
        let _ = tx.send(parsed);
    });

    match rx.recv_timeout(timeout) {
        Ok(result) => {
            let (text, no_text_layer) = result?;
            // All or nothing: a PDF past the ceiling is declined, never
            // shortened. Truncating here would only discard a tail the parse
            // has already paid for, and would do it invisibly (#51).
            if text.chars().count() > max_chars {
                return Err(ExtractError::TooLarge);
            }
            Ok(Extracted {
                text,
                truncated: false,
                no_text_layer,
            })
        }
        Err(_) => Err(ExtractError::Timeout),
    }
}

#[cfg(test)]
mod tests;
