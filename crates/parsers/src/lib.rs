//! Text extraction for text/code files and PDFs.
//!
//! Dispatch is driven by `rstxt_core::category_for_path`: `Category::Text |
//! Category::Code` go through the decode pipeline, `Category::Pdf` through the
//! PDF text-layer path, every other category returns [`ExtractError::Unsupported`]
//! without touching the filesystem. Future extractors (docx/eml/archives) plug
//! in as new dispatch arms behind [`is_extractable`].

use std::fmt;
use std::io::Read;
use std::path::Path;

use rstxt_core::category::{category_for_path, Category};

mod pdf;

/// Hard cap on bytes read from a file (10 MiB); longer files are truncated.
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;

/// NUL-sniff window: binaries usually carry `0x00` early on.
const SNIFF_WINDOW: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extracted {
    pub text: String,
    /// True when the source file exceeded [`MAX_BYTES`] and was cut. Only the
    /// text/code path ever sets it: the PDF path declines a file past its
    /// ceiling rather than shortening it (#51), because a truncated PDF is
    /// indistinguishable from a complete one once it sits in the index.
    pub truncated: bool,
}

#[derive(Debug)]
pub enum ExtractError {
    /// Category has no extraction path yet (docx, images, archives, …) — not read.
    Unsupported,
    /// Looks binary (NUL byte in the sniff window, no text BOM).
    Binary,
    /// The file's bytes are not a well-formed instance of its container
    /// (broken PDF, wrong magic, encrypted without a password).
    Parse(String),
    /// Declined before reading: past the size ceiling for its format.
    TooLarge,
    /// Extraction exceeded its wall-clock budget and was abandoned.
    Timeout,
    Io(std::io::Error),
}

/// Kind-level comparison (io payloads compared by variant, not content).
impl PartialEq for ExtractError {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (ExtractError::Unsupported, ExtractError::Unsupported)
                | (ExtractError::Binary, ExtractError::Binary)
                | (ExtractError::Parse(_), ExtractError::Parse(_))
                | (ExtractError::TooLarge, ExtractError::TooLarge)
                | (ExtractError::Timeout, ExtractError::Timeout)
                | (ExtractError::Io(_), ExtractError::Io(_))
        )
    }
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExtractError::Unsupported => write!(f, "unsupported file type"),
            ExtractError::Binary => write!(f, "binary file"),
            ExtractError::Parse(m) => write!(f, "parse: {m}"),
            ExtractError::TooLarge => write!(f, "too large"),
            ExtractError::Timeout => write!(f, "extraction timed out"),
            ExtractError::Io(e) => write!(f, "io: {e}"),
        }
    }
}

impl std::error::Error for ExtractError {}

impl From<std::io::Error> for ExtractError {
    fn from(e: std::io::Error) -> Self {
        ExtractError::Io(e)
    }
}

/// Extract text from a file on disk (category-checked, capped read).
pub fn extract(path: &Path) -> Result<Extracted, ExtractError> {
    // category check first: Unsupported must win over Io (no file touched)
    match category_for_path(path) {
        Category::Pdf => pdf::extract_pdf_file(path),
        Category::Text | Category::Code => extract_text_file(path),
        _ => Err(ExtractError::Unsupported),
    }
}

/// Extract text from in-memory bytes; `path` is only used for category dispatch.
pub fn extract_bytes(bytes: &[u8], path: &Path) -> Result<Extracted, ExtractError> {
    match category_for_path(path) {
        Category::Pdf => {
            if bytes.len() as u64 > pdf::PDF_MAX_FILE_BYTES {
                return Err(ExtractError::TooLarge);
            }
            pdf::extract_pdf_bytes(bytes)
        }
        Category::Text | Category::Code => decode(bytes),
        _ => Err(ExtractError::Unsupported),
    }
}

/// Does this file have an extraction path? The single source of truth for
/// "should the scanner bother" — dispatch lives here, not in each caller.
pub fn is_extractable(path: &Path) -> bool {
    matches!(
        category_for_path(path),
        Category::Text | Category::Code | Category::Pdf
    )
}

fn extract_text_file(path: &Path) -> Result<Extracted, ExtractError> {
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut buf)?;
    let truncated = buf.len() as u64 > MAX_BYTES;
    if truncated {
        buf.truncate(MAX_BYTES as usize);
    }
    let mut out = decode(&buf)?;
    out.truncated |= truncated;
    Ok(out)
}

fn decode(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    if bytes.is_empty() {
        return Ok(Extracted {
            text: String::new(),
            truncated: false,
        });
    }
    // BOM first — UTF-16 BOMs contain NUL bytes and must not be sniffed out
    if let Some((encoding, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let text = encoding.decode(&bytes[bom_len..]).0.into_owned();
        return Ok(Extracted {
            text,
            truncated: false,
        });
    }
    // v1 policy: BOM-less UTF-16 (NUL in the window) is rejected as binary
    let window = &bytes[..bytes.len().min(SNIFF_WINDOW)];
    if window.contains(&0) {
        return Err(ExtractError::Binary);
    }
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Allow);
    detector.feed(bytes, true);
    let encoding = detector.guess(None, chardetng::Utf8Detection::Allow);
    let (text, _enc_used, _had_errors) = encoding.decode(bytes);
    Ok(Extracted {
        text: text.into_owned(),
        truncated: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_utf8_decodes() {
        let text = "你好世界 — hello Rust 索引测试";
        let out = extract_bytes(text.as_bytes(), Path::new("/t/notes.txt")).unwrap();
        assert_eq!(out.text, text);
        assert!(!out.truncated);
    }

    #[test]
    fn utf8_bom_is_stripped() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("带 BOM 的文本".as_bytes());
        let out = extract_bytes(&bytes, Path::new("/t/notes.txt")).unwrap();
        assert_eq!(out.text, "带 BOM 的文本");
        assert!(!out.text.starts_with('\u{FEFF}'));
    }

    #[test]
    fn utf16le_bom_decodes_despite_nul_bytes() {
        let text = "UTF16 内容 abc";
        let mut bytes = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let out = extract_bytes(&bytes, Path::new("/t/notes.txt")).unwrap();
        assert_eq!(out.text, text);
    }

    #[test]
    fn gbk_content_decodes_to_chinese() {
        // "这是一段用于测试编码检测的中文文本，覆盖常用汉字与标点符号。" encoded as GBK (iconv-generated)
        let text =
            "这是一段用于测试编码检测的中文文本，覆盖常用汉字与标点符号。";
        let gbk: &[u8] = &[
            0xD5, 0xE2, 0xCA, 0xC7, 0xD2, 0xBB, 0xB6, 0xCE, 0xD3, 0xC3, 0xD3, 0xDA, 0xB2, 0xE2,
            0xCA, 0xD4, 0xB1, 0xE0, 0xC2, 0xEB, 0xBC, 0xEC, 0xB2, 0xE2, 0xB5, 0xC4, 0xD6, 0xD0,
            0xCE, 0xC4, 0xCE, 0xC4, 0xB1, 0xBE, 0xA3, 0xAC, 0xB8, 0xB2, 0xB8, 0xC7, 0xB3, 0xA3,
            0xD3, 0xC3, 0xBA, 0xBA, 0xD7, 0xD6, 0xD3, 0xEB, 0xB1, 0xEA, 0xB5, 0xE3, 0xB7, 0xFB,
            0xBA, 0xC5, 0xA1, 0xA3,
        ];
        let out = extract_bytes(gbk, Path::new("/t/legacy.txt")).unwrap();
        assert_eq!(out.text, text);
    }

    #[test]
    fn binary_with_nul_is_rejected() {
        let bytes = b"PK\x03\x04\x00\x00\x08\x00binary junk";
        let err = extract_bytes(bytes, Path::new("/t/maybe.txt")).unwrap_err();
        assert_eq!(err, ExtractError::Binary);
    }

    #[test]
    fn utf16_without_bom_is_treated_as_binary() {
        // UTF-16LE "a" => 61 00 — NUL present, no BOM
        let err = extract_bytes(&[0x61, 0x00, 0x62, 0x00], Path::new("/t/x.txt")).unwrap_err();
        assert_eq!(err, ExtractError::Binary, "v1: UTF-16 requires a BOM");
    }

    #[test]
    fn unsupported_categories_are_rejected_without_reading() {
        // file does not exist — Unsupported must win over Io
        let err = extract(Path::new("/nonexistent/report.docx")).unwrap_err();
        assert_eq!(err, ExtractError::Unsupported);
        let err = extract(Path::new("/nonexistent/photo.png")).unwrap_err();
        assert_eq!(err, ExtractError::Unsupported);
        let err = extract_bytes(b"anything", Path::new("/t/sheet.xlsx")).unwrap_err();
        assert_eq!(err, ExtractError::Unsupported);
    }

    #[test]
    fn code_and_markdown_are_extracted() {
        for p in ["/t/main.rs", "/t/app.py", "/t/README.md", "/t/Makefile", "/t/.env"] {
            let out = extract_bytes("fn main() {}".as_bytes(), Path::new(p)).unwrap();
            assert_eq!(out.text, "fn main() {}", "{p} must extract");
        }
    }

    #[test]
    fn missing_text_file_reports_io_error() {
        let err = extract(Path::new("/nonexistent/notes.txt")).unwrap_err();
        assert!(matches!(err, ExtractError::Io(_)), "got {err:?}");
    }

    #[test]
    fn empty_input_yields_empty_text() {
        let out = extract_bytes(b"", Path::new("/t/empty.txt")).unwrap();
        assert_eq!(out.text, "");
        assert!(!out.truncated);
    }

    #[test]
    fn files_longer_than_cap_are_truncated() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("rstxt-cap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("huge.txt");
        let mut f = std::fs::File::create(&file).unwrap();
        let chunk = vec![b'a'; 1024 * 1024];
        for _ in 0..11 {
            f.write_all(&chunk).unwrap();
        }
        drop(f);

        let out = extract(&file).unwrap();
        assert!(out.truncated);
        assert_eq!(out.text.len() as u64, MAX_BYTES, "cut exactly at the cap");
        assert!(out.text.chars().all(|c| c == 'a'));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn category_dispatch_matches_core_source_of_truth() {
        assert_eq!(category_for_path(Path::new("/t/a.md")), Category::Text);
        assert_eq!(category_for_path(Path::new("/t/a.rs")), Category::Code);
        assert_eq!(category_for_path(Path::new("/t/a.docx")), Category::Word);
        let bytes = b"stub";
        assert!(extract_bytes(bytes, Path::new("/t/a.md")).is_ok());
        assert!(extract_bytes(bytes, Path::new("/t/a.docx")).is_err());
    }
}
