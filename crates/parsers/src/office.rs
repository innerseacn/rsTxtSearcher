//! OOXML office extractors (docx + pptx).
//!
//! Supported formats:
//! - `.docx` — full text from `word/document.xml`, paragraphs preserved.
//! - `.pptx` — full text from `ppt/slides/slideN.xml`, slides in numeric order.
//!
//! Three failure gates (the failure-first policy from #26 §Q3):
//! 1. File / in-memory bytes > 64 MiB → [`ExtractError::TooLarge`] before any
//!    work (nothing touched, nothing indexed).
//! 2. Wall-clock > 15 s → [`ExtractError::Timeout`]. The parse is abandoned
//!    in a worker thread; the caller never observes partial output.
//! 3. The extracted text has no character ceiling — the downstream shard layer
//!    (E2) cuts it into ≤1 MiB shards if needed.
//!
//! No truncation: an office file either yields its full text or contributes
//! no shard at all. `Extracted::truncated` is always `false` on success.
//!
//! Before any of that, the bytes pass [`crate::container`]: an encrypted
//! package unlocks there (#129/#130), and the parser below only ever sees a
//! plain ZIP.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use quick_xml::escape;
use quick_xml::events::Event;
use quick_xml::Reader;
use zip::ZipArchive;

use rstxt_core::category::{SlidesFormat, WordFormat};

use crate::{container, ole, run_with_timeout, ExtractError, Extracted};

const OFFICE_TIMEOUT: Duration = Duration::from_secs(15);
const OFFICE_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

// ---- docx ----------------------------------------------------------------

/// Public entry point used by `crate::extract`.
pub(crate) fn extract_word_file(path: &Path) -> Result<Extracted, ExtractError> {
    extract_word_file_with_password(path, None)
}

/// #130: file entry point with an unlock password.
pub(crate) fn extract_word_file_with_password(
    path: &Path,
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    if std::fs::metadata(path)?.len() > OFFICE_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    extract_word_bytes_with_password(&bytes, password)
}

/// Public entry point used by `crate::extract_bytes`.
pub(crate) fn extract_word_bytes(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    extract_word_bytes_with_password(bytes, None)
}

/// #130: in-memory entry point with an unlock password.
pub(crate) fn extract_word_bytes_with_password(
    bytes: &[u8],
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    extract_word_bytes_within(bytes, password, OFFICE_TIMEOUT)
}

/// Admission + docx parse under `timeout`: the one worker every `.docx` parse
/// runs on, and the seam tests use to give it a short budget (#149).
fn extract_word_bytes_within(
    bytes: &[u8],
    password: Option<&str>,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    if bytes.len() as u64 > OFFICE_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let owned = bytes.to_vec();
    let password = password.map(str::to_string);
    run_with_timeout(
        move || {
            // `.docx` declares the OOXML parser, but admission may route a CFB
            // to the legacy `.doc` sibling (#150's reverse fallback). Dispatch
            // on the admitted kind and call the sibling as a pure byte parser —
            // never an entry that admits again — so the marker and budget口径
            // stay with the one declared container (#142, third ruling).
            let admitted = container::admit(&owned, WordFormat::Docx, password.as_deref())?;
            let parsed = match admitted.kind {
                WordFormat::Docx => docx_bytes_to_text(admitted.bytes()),
                WordFormat::Doc => ole::doc_cfb_bytes_to_text(admitted.bytes()),
            };
            parsed.map_err(|e| admitted.explain(e))
        },
        timeout,
    )
}

/// The docx parse itself, with no timeout and no size gate.
///
/// `pub(crate)` for the `.doc` container fallback (#127): the legacy Word
/// extractor already runs inside its own 120 s worker budget and has already
/// applied its 128 MiB gate, so it calls this directly instead of
/// [`extract_word_bytes`] — nesting a second worker thread and a second budget
/// would double both. Same output semantics as the file path.
pub(crate) fn docx_bytes_to_text(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    let cursor = std::io::Cursor::new(bytes);
    let mut zip = ZipArchive::new(cursor).map_err(|e| ExtractError::Parse(e.to_string()))?;
    let mut xml = Vec::new();
    zip.by_name("word/document.xml")
        .map_err(|e| ExtractError::Parse(e.to_string()))?
        .read_to_end(&mut xml)?;
    walk_docx_xml(&xml)
}

fn walk_docx_xml(xml: &[u8]) -> Result<Extracted, ExtractError> {
    let mut reader = Reader::from_reader(std::io::Cursor::new(xml));
    let mut buf = Vec::new();
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_t = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) if e.local_name().as_ref() == b"t" => {
                in_t = true;
            }
            Ok(Event::End(e)) if e.local_name().as_ref() == b"t" => {
                in_t = false;
            }
            Ok(Event::Text(e)) if in_t => {
                let raw = e
                    .decode()
                    .map_err(|e| ExtractError::Parse(format!("xml: {e}")))?;
                let unescaped =
                    escape::unescape(&raw).map_err(|e| ExtractError::Parse(format!("xml: {e}")))?;
                current.push_str(&unescaped);
            }
            Ok(Event::End(e)) if e.local_name().as_ref() == b"p" => {
                paragraphs.push(std::mem::take(&mut current));
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(ExtractError::Parse(format!("xml: {e}"))),
            _ => {}
        }
        buf.clear();
    }

    if !current.is_empty() || paragraphs.is_empty() {
        paragraphs.push(current);
    }

    Ok(Extracted {
        text: paragraphs.join("\n"),
        truncated: false,
        no_text_layer: false,
    })
}

// ---- pptx ----------------------------------------------------------------

/// Public entry point used by `crate::extract`.
pub(crate) fn extract_slides_file(path: &Path) -> Result<Extracted, ExtractError> {
    extract_slides_file_with_password(path, None)
}

/// #130: file entry point with an unlock password.
pub(crate) fn extract_slides_file_with_password(
    path: &Path,
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    if std::fs::metadata(path)?.len() > OFFICE_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    extract_slides_bytes_with_password(&bytes, password)
}

/// Public entry point used by `crate::extract_bytes`.
pub(crate) fn extract_slides_bytes(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    extract_slides_bytes_with_password(bytes, None)
}

/// #130: in-memory entry point with an unlock password.
pub(crate) fn extract_slides_bytes_with_password(
    bytes: &[u8],
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    if bytes.len() as u64 > OFFICE_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let owned = bytes.to_vec();
    let password = password.map(str::to_string);
    run_with_timeout(
        move || {
            // `.pptx` declares the OOXML parser; admission owns the unlock and
            // the encrypted-package verdict (#129/#130), and may route a CFB to
            // the legacy `.ppt` sibling (#150). Dispatch on the admitted kind
            // and call a pure byte parser so admission never runs twice.
            let admitted = container::admit(&owned, SlidesFormat::Pptx, password.as_deref())?;
            let parsed = match admitted.kind {
                SlidesFormat::Pptx => pptx_bytes_to_text(admitted.bytes()),
                SlidesFormat::Ppt => ole::ppt_cfb_bytes_to_text(admitted.bytes()),
            };
            parsed.map_err(|e| admitted.explain(e))
        },
        OFFICE_TIMEOUT,
    )
}

/// The pptx parse itself, with no timeout, size gate or admission. `pub(crate)`
/// for the `.ppt` reverse fallback (#150): the legacy entry point already ran
/// admission and its own budget, so it calls this pure parser directly.
pub(crate) fn pptx_bytes_to_text(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    let cursor = std::io::Cursor::new(bytes);
    let mut zip = ZipArchive::new(cursor).map_err(|e| ExtractError::Parse(e.to_string()))?;
    let names: Vec<String> = zip
        .file_names()
        .filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
        .map(|n| n.to_string())
        .collect();

    if names.is_empty() {
        return Err(ExtractError::Parse("no ppt/slides/slideN.xml found".into()));
    }

    let mut names = names.into_iter().collect::<Vec<_>>();
    names.sort_by(|a, b| {
        slide_sort_key(a)
            .cmp(&slide_sort_key(b))
            .then_with(|| a.cmp(b))
    });

    let mut out = String::new();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let mut content = Vec::new();
        zip.by_name(name)
            .map_err(|e| ExtractError::Parse(e.to_string()))?
            .read_to_end(&mut content)?;
        out.push_str(&walk_pptx_slide(&content)?);
    }

    Ok(Extracted {
        text: out,
        truncated: false,
        no_text_layer: false,
    })
}

fn slide_sort_key(name: &str) -> usize {
    name.trim_start_matches("ppt/slides/slide")
        .trim_end_matches(".xml")
        .parse::<usize>()
        .unwrap_or(0)
}

fn walk_pptx_slide(xml: &[u8]) -> Result<String, ExtractError> {
    let mut reader = Reader::from_reader(std::io::Cursor::new(xml));
    let mut buf = Vec::new();
    let mut current = String::new();
    let mut in_a_t = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) if e.local_name().as_ref() == b"t" => {
                in_a_t = true;
            }
            Ok(Event::End(e)) if e.local_name().as_ref() == b"t" => {
                in_a_t = false;
            }
            Ok(Event::Text(e)) if in_a_t => {
                let raw = e
                    .decode()
                    .map_err(|e| ExtractError::Parse(format!("xml: {e}")))?;
                let unescaped =
                    escape::unescape(&raw).map_err(|e| ExtractError::Parse(format!("xml: {e}")))?;
                current.push_str(&unescaped);
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(ExtractError::Parse(format!("xml: {e}"))),
            _ => {}
        }
        buf.clear();
    }

    Ok(current)
}

// ---- tests ---------------------------------------------------------------


#[cfg(test)]
mod pptx_debug {
    use super::*;
    #[test]
    fn debug_pptx_fixture() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/corpus/office");
        let path = root.join("pptx/cjk_slides.pptx");
        let bytes = std::fs::read(&path).unwrap();
        let cursor = std::io::Cursor::new(bytes);
        let mut zip = zip::ZipArchive::new(cursor).unwrap();
        println!("names: {:?}", zip.file_names().collect::<Vec<_>>());
        let slide_names: Vec<_> = zip
            .file_names()
            .filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
            .map(|n| n.to_string())
            .collect();
        for name in &slide_names {
            let mut content = Vec::new();
            zip.by_name(name)
                .unwrap()
                .read_to_end(&mut content)
                .unwrap();
            println!("slide {} raw: {}", name, String::from_utf8_lossy(&content));
            let text = walk_pptx_slide(&content).unwrap();
            println!("slide {} text: {:?}", name, text);
        }
    }
}

#[cfg(test)]
mod tests;
