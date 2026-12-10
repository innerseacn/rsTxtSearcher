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
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::Duration;
    use zip::write::{SimpleFileOptions, ZipWriter};

    fn fixtures() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/corpus/office")
    }

    #[test]
    fn docx_fixture_matches_textutil_baseline() {
        let root = fixtures();
        let out = extract_word_file(&root.join("docx/cjk_doc.docx")).expect("docx must extract");
        let expected =
            std::fs::read_to_string(root.join("docx/cjk_doc.txt")).expect("ground truth missing");

        // The python reader joins paragraphs with one '\n'; our extractor does the same.
        // The verify gate also character-counts without newlines, so a straight
        // char count is the most stable assertion.
        let got_chars: usize = out.text.replace('\n', "").chars().count();
        let exp_chars: usize = expected.replace('\n', "").chars().count();
        assert_eq!(got_chars, exp_chars, "docx character count must match");

        // After squeeze, the full content should agree.
        let squeeze = |s: &str| -> String { s.split_whitespace().collect::<Vec<_>>().join(" ") };
        assert_eq!(
            squeeze(&out.text),
            squeeze(&expected),
            "docx must match textutil baseline"
        );

        assert!(!out.truncated, "docx path never truncates on success");
    }

    #[test]
    fn pptx_fixture_contains_slides_in_order() {
        let root = fixtures();
        let out =
            extract_slides_file(&root.join("pptx/cjk_slides.pptx")).expect("pptx must extract");

        let wants = [
            "会议纪要",
            "讨论办公室文档抽取方案",
            "风险登记",
            "百万行表格可能占用较多内存",
            "下一步",
            "实现行级布尔验证引擎",
        ];
        let mut pos = 0usize;
        for want in &wants {
            let haystack = &out.text[pos..];
            pos = haystack
                .find(want)
                .unwrap_or_else(|| panic!("missing {want} in {:?}", out.text))
                + pos
                + want.len();
        }
        assert!(!out.truncated, "pptx path never truncates on success");
    }

    #[test]
    fn docx_over_size_is_declined_without_reading() {
        let oversize = vec![0u8; OFFICE_MAX_FILE_BYTES as usize + 1];
        let err = extract_word_bytes(&oversize).unwrap_err();
        assert_eq!(err, ExtractError::TooLarge);
    }

    #[test]
    fn pptx_over_size_is_declined_without_reading() {
        let oversize = vec![0u8; OFFICE_MAX_FILE_BYTES as usize + 1];
        let err = extract_slides_bytes(&oversize).unwrap_err();
        assert_eq!(err, ExtractError::TooLarge);
    }

    #[test]
    fn docx_that_never_finishes_hits_timeout() {
        let bytes = make_slow_docx_bytes(200_000);
        let err = extract_with_timeout(
            &bytes,
            OFFICE_MAX_FILE_BYTES,
            Duration::ZERO,
            docx_bytes_to_text,
        )
        .unwrap_err();
        assert_eq!(err, ExtractError::Timeout);
    }

    #[test]
    fn pptx_that_never_finishes_hits_timeout() {
        let bytes = make_slow_pptx_bytes(200_000);
        let err = extract_with_timeout(
            &bytes,
            OFFICE_MAX_FILE_BYTES,
            Duration::ZERO,
            pptx_bytes_to_text,
        )
        .unwrap_err();
        assert_eq!(err, ExtractError::Timeout);
    }

    #[test]
    fn docx_truncated_zip_reports_parse() {
        let root = fixtures();
        let err = extract_word_file(&root.join("docx/truncated.docx")).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }

    // -- encrypted OOXML packages unlock with a password (#130) --

    /// #149: the `.docx` budget covers admission as well — a slow KDF is
    /// abandoned with the parse instead of running on the caller's thread.
    /// 500 000 is under the cap but 5× Word's default, so the derivation
    /// outlasts a 100 ms budget in a release build too.
    #[test]
    fn docx_decryption_runs_inside_the_budget() {
        use crate::crypto::sample_builders;

        let zip = std::fs::read(fixtures().join("docx/cjk_doc.docx")).unwrap();
        let encrypted =
            sample_builders::build_encrypted_ooxml_agile(&zip, "pw123", 500_000, 500_000);
        let err = extract_word_bytes_within(&encrypted, Some("pw123"), Duration::from_millis(100))
            .unwrap_err();
        assert_eq!(
            err,
            ExtractError::Timeout,
            "decryption must be abandoned together with the parse (#149)"
        );
    }

    /// "Encrypt with password" on a .docx produces a CFB with
    /// EncryptionInfo/EncryptedPackage — previously a Parse failure (#129 left
    /// the detection to the .doc extractor); now it is Encrypted, and with the
    /// password the decrypted zip rides the normal docx parser.
    #[test]
    fn encrypted_ooxml_docx_unlocks_with_the_right_password() {
        use crate::crypto::sample_builders;

        let zip = std::fs::read(fixtures().join("docx/cjk_doc.docx")).unwrap();
        let expected = extract_word_file(&fixtures().join("docx/cjk_doc.docx")).unwrap();
        let encrypted = sample_builders::build_encrypted_ooxml_agile(&zip, "pw123", 20, 20);

        assert_eq!(
            extract_word_bytes(&encrypted),
            Err(ExtractError::Encrypted),
            "no password must stay encrypted, never a parse failure"
        );
        assert_eq!(
            extract_word_bytes_with_password(&encrypted, Some("nope")),
            Err(ExtractError::WrongPassword)
        );
        let out = extract_word_bytes_with_password(&encrypted, Some("pw123"))
            .expect("agile unlock");
        assert_eq!(out.text, expected.text, "same text as the plain docx");
    }

    #[test]
    fn docx_garbage_reports_parse() {
        let root = fixtures();
        let err = extract_word_file(&root.join("docx/garbage.docx")).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }

    /// Read a reverse-liar fixture through the public registry with a path that
    /// lies about its container (#150): dispatch is by extension, recovery by
    /// container magic.
    fn reverse_liar(rel: &str, as_path: &str) -> Result<Extracted, ExtractError> {
        let bytes = std::fs::read(fixtures().join(rel)).unwrap();
        crate::extract_bytes(&bytes, Path::new(as_path))
    }

    fn honest(rel: &str, as_path: &str) -> Extracted {
        let bytes = std::fs::read(fixtures().join(rel)).unwrap();
        crate::extract_bytes(&bytes, Path::new(as_path)).unwrap()
    }

    #[test]
    fn reverse_sibling_liars_extract_through_the_declared_entry() {
        // #150: a CFB behind .docx, a CFB behind .pptx, and a ZIP behind .ppt
        // used to be Parse failures (FailReason::Parse → UpdateOutcome::Failed,
        // 解析失败 group). They now extract through the declared family's
        // reverse substitution and reach UpdateOutcome::Indexed.
        let docx = reverse_liar("docx/liar_doc.docx", "/t/liar.docx").expect("docx liar extracts");
        assert!(!docx.truncated);
        assert!(docx.text.contains("办公室文档"), "CJK body: {:?}", docx.text);
        assert_eq!(
            docx.text,
            honest("doc/cjk_doc.doc", "/t/honest.doc").text,
            "same Word-binary body as its honest .doc twin"
        );

        let pptx =
            reverse_liar("pptx/liar_ppt.pptx", "/t/liar.pptx").expect("pptx liar extracts");
        assert!(!pptx.truncated);
        assert!(pptx.text.contains("会议纪要"), "CJK body: {:?}", pptx.text);
        assert_eq!(
            pptx.text,
            honest("ppt/cjk_slides.ppt", "/t/honest.ppt").text,
            "same legacy record-scan body as its honest .ppt twin"
        );

        let ppt = reverse_liar("ppt/liar_pptx.ppt", "/t/liar.ppt").expect("ppt liar extracts");
        assert!(!ppt.truncated);
        assert!(
            ppt.text.contains("讨论办公室文档抽取方案"),
            "CJK body: {:?}",
            ppt.text
        );
        assert_eq!(
            ppt.text,
            honest("pptx/cjk_slides.pptx", "/t/honest.pptx").text,
            "same OOXML slide body as its honest .pptx twin"
        );
    }

    #[test]
    fn encrypted_ppt_behind_a_pptx_name_is_encrypted_not_parse() {
        use rstxt_core::registry::FailReason;

        // #150: an encrypted legacy .ppt (an EncryptedSummary CFB) renamed to
        // .pptx must keep the 加密 verdict — `.pptx` now consults that marker —
        // rather than falling into the reverse ppt parser and reporting a Parse
        // about a missing PowerPoint Document stream (the pre-#150 behaviour).
        let bytes = std::fs::read(fixtures().join("ppt/encrypted.ppt")).unwrap();
        let err = crate::extract_bytes(&bytes, Path::new("/t/x.pptx")).unwrap_err();
        assert_eq!(err, ExtractError::Encrypted);
        assert_eq!(err.fail_reason(), Some(FailReason::Encrypted));
        assert_eq!(
            err.fail_detail().as_deref(),
            Some("encrypted: password required")
        );
    }

    #[test]
    fn unsupported_extensions_are_not_extractable() {
        let mut names: Vec<&'static str> = vec![
            "/t/a.odt",
            "/t/a.rtf",
            "/t/a.pages",
            "/t/a.odp",
            "/t/a.key",
        ];
        if cfg!(windows) {
            names.retain(|&n| n != "/t/a.rtf");
        }
        for name in names {
            assert!(
                !crate::is_extractable(Path::new(name)),
                "{name} must not be extractable"
            );
        }
        assert!(crate::is_extractable(Path::new("/t/a.docx")));
        assert!(crate::is_extractable(Path::new("/t/a.pptx")));
    }

    #[test]
    fn docx_and_pptx_never_set_truncated() {
        let root = fixtures();
        let out = extract_word_file(&root.join("docx/cjk_doc.docx")).unwrap();
        assert!(!out.truncated);
        let out = extract_slides_file(&root.join("pptx/cjk_slides.pptx")).unwrap();
        assert!(!out.truncated);
    }

    /// Run the timeout-gated path directly (mirrors pdf::extract_pdf_within).
    ///
    /// `parse` is per-format: the pptx test must not be handed the docx parse
    /// (it would fail on `word/document.xml` before the budget expires — #117).
    fn extract_with_timeout(
        bytes: &[u8],
        max_bytes: u64,
        timeout: Duration,
        parse: fn(&[u8]) -> Result<Extracted, ExtractError>,
    ) -> Result<Extracted, ExtractError> {
        if bytes.len() as u64 > max_bytes {
            return Err(ExtractError::TooLarge);
        }
        // Re-use the normal byte path but swap in a zero wall-clock budget.
        // The production extract_word_bytes already wraps its parse in a worker
        // thread; we exercise the same path by giving it a tiny timeout.
        let bytes = bytes.to_vec();
        run_with_timeout(move || parse(&bytes), timeout)
    }
    // ---- slow-docx / slow-pptx builders for Timeout tests ---------------------

    fn make_slow_docx_bytes(nrows: usize) -> Vec<u8> {
        let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default();

        w.start_file("[Content_Types].xml", opts).unwrap();
        w.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n\
          <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n\
          <Default Extension=\"xml\" ContentType=\"application/xml\"/>\n\
          <Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\n\
          </Types>\n",
    )
    .unwrap();

        w.start_file("_rels/.rels", opts).unwrap();
        w.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n\
          <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>\n\
          </Relationships>\n",
    )
    .unwrap();

        w.start_file("word/_rels/document.xml.rels", opts).unwrap();
        w.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>\n").unwrap();

        let mut doc = String::new();
        doc.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        doc.push_str("<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>");
        for _ in 0..nrows {
            doc.push_str(
                "<w:p><w:r><w:t>本段落用于构造一个解析耗时较长的合法文档样本。</w:t></w:r></w:p>",
            );
        }
        doc.push_str("<w:sectPr/></w:body></w:document>\n");

        w.start_file("word/document.xml", opts).unwrap();
        w.write_all(doc.as_bytes()).unwrap();

        w.finish().unwrap().into_inner()
    }

    fn make_slow_pptx_bytes(nrows: usize) -> Vec<u8> {
        let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default();

        w.start_file("[Content_Types].xml", opts).unwrap();
        w.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n\
          <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n\
          <Default Extension=\"xml\" ContentType=\"application/xml\"/>\n\
          <Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/>\n\
          <Override PartName=\"/ppt/slides/slide1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>\n\
          </Types>\n",
    )
    .unwrap();

        w.start_file("_rels/.rels", opts).unwrap();
        w.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n\
          <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"ppt/presentation.xml\"/>\n\
          </Relationships>\n",
    )
    .unwrap();

        w.start_file("ppt/_rels/presentation.xml.rels", opts)
            .unwrap();
        w.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n\
          <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/presentationml/2006/relationships/slide\" Target=\"slides/slide1.xml\"/>\n\
          </Relationships>\n",
    )
    .unwrap();

        w.start_file("ppt/presentation.xml", opts).unwrap();
        w.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <p:presentation xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\">\n\
          <p:sldIdLst><p:sldId id=\"256\" r:id=\"rId1\"/></p:sldIdLst>\n\
          </p:presentation>\n",
    )
    .unwrap();

        let mut slide = String::new();
        slide.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        slide.push_str("<p:sld xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:spTree>");
        for _ in 0..nrows {
            slide.push_str("<p:sp><p:txBody><a:bodyProperties/><a:lstStyle/><a:p><a:r><a:rPr lang=\"zh-CN\" altLang=\"en-US\" sz=\"1800\"/><a:t>文本</a:t></a:r></a:p></p:txBody></p:sp>");
        }
        slide.push_str("</p:spTree></p:cSld></p:sld>\n");

        w.start_file("ppt/slides/slide1.xml", opts).unwrap();
        w.write_all(slide.as_bytes()).unwrap();

        w.finish().unwrap().into_inner()
    }
}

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
