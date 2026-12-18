//! Text extraction for text/code files, delimited tables (csv/tsv), spreadsheets
//! (xlsx/xls), OOXML documents (docx/pptx), legacy binary documents (doc/ppt)
//! and PDFs.
//!
//! The three public functions here are thin wrappers over the format table in
//! [`dispatch`]: `extract` / `extract_bytes` / `is_extractable` all ask the
//! registry which extractor owns the path. Adding a format is one registration
//! in [`dispatch::default_registry`] — see that module for how category and
//! extension dispatch combine.
//!
//! The category is a *label*; the dispatch decision lives in [`dispatch`].

use std::fmt;
use std::io::Read;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use rstxt_core::registry::FailReason;

/// Longest failure detail kept for the registry + failure panel (chars).
const DETAIL_CAP: usize = 200;

mod container;
mod crypto;
mod dispatch;
/// #309: shared Excel stress measurement record + pre-declared verdict rules.
pub mod excel_verdict;
pub mod ocr;
mod office;
mod ole;
mod pdf;
/// #203 阶段 1：无扩展名文件的受限 Office 容器探查（裸 CFB stream→format +
/// OOXML main part），只做判定、不入库、不改纯路径契约。
pub mod probe;
mod sheet;
mod sniff;
pub mod table;

/// Whether this build has the OCR extractor glue (the `ocr` cargo feature).
/// The trait and fake engine in [`ocr`] are always available; only the
/// registry adapter is gated so a default build links no OCR engine at all.
pub const OCR_FEATURE_ENABLED: bool = cfg!(feature = "ocr");

/// The format table and the Extractor trait are the injection seam: the
/// service assembles a registry at startup (built-ins + plugin path claims)
/// and installs it via [`install_registry`]. Unconditional since #319/#324.
/// Plugins are path claims, NOT extractors: they only answer
/// [`is_extractable`]; derived text arrives through `rstxt_plugins::PluginHost`.
pub use dispatch::{default_registry, Extractor, ExtractorRegistry, PathClaim};

/// #130: real encrypted-sample builders for other crates' tests (the #129
/// fixtures only prove detection — their payloads are random and cannot
/// decrypt). Hidden test support: nothing in the extraction paths reads it.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use crypto::sample_builders;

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
    /// #299: a PDF with pages, an empty text layer and image resources — a
    /// scanned document. The signal comes from the same parse that produced
    /// `text` (no second parse) and lets the registry keep the file indexed by
    /// name while the 未索引文件 panel shows it in the image group. Every
    /// other extractor leaves this false.
    pub no_text_layer: bool,
}

#[derive(Debug)]
pub enum ExtractError {
    /// No extraction path for this file: the category has no extractor
    /// (images, archives, …) or the format predates the supported one (Word
    /// 6/95) — never a per-file content failure, so the scanner skips it
    /// silently.
    Unsupported,
    /// Looks binary (NUL byte in the sniff window, no text BOM).
    Binary,
    /// The file's bytes are not a well-formed instance of its container
    /// (broken PDF, wrong magic).
    Parse(String),
    /// A declared plugin error mapped onto one of the four ledger buckets
    /// (#316/#319). `detail` is already formatted `[plugin-id] code: detail`;
    /// like every other reportable error it is capped by [`DETAIL_CAP`] in
    /// [`ExtractError::fail_detail`]. Unknown plugin codes use `Parse`.
    Plugin { reason: FailReason, detail: String },
    /// The container is intact but password-protected (#129): the format is
    /// supported and the bytes are sound, so the only missing piece is a key
    /// the user holds. Recorded as a failure (加密 group), never as
    /// `Unsupported` — a supported format must not vanish from both reports.
    Encrypted,
    /// #130: an unlock attempt supplied a password that does not verify. Only
    /// the explicit-password path ever returns it; the scanner must not
    /// downgrade the file's recorded 加密 state because of it.
    WrongPassword,
    /// Declined before reading: past the size ceiling for its format.
    TooLarge,
    /// Extraction exceeded its wall-clock budget and was abandoned.
    Timeout,
    Io(std::io::Error),
}

/// Kind-level comparison (io payloads compared by variant, not content).
impl PartialEq for ExtractError {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ExtractError::Unsupported, ExtractError::Unsupported)
            | (ExtractError::Binary, ExtractError::Binary)
            | (ExtractError::Parse(_), ExtractError::Parse(_))
            | (ExtractError::Encrypted, ExtractError::Encrypted)
            | (ExtractError::WrongPassword, ExtractError::WrongPassword)
            | (ExtractError::TooLarge, ExtractError::TooLarge)
            | (ExtractError::Timeout, ExtractError::Timeout)
            | (ExtractError::Io(_), ExtractError::Io(_)) => true,
            (
                ExtractError::Plugin { reason: a, .. },
                ExtractError::Plugin { reason: b, .. },
            ) => a == b,
            _ => false,
        }
    }
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExtractError::Unsupported => write!(f, "unsupported file type"),
            ExtractError::Binary => write!(f, "binary file"),
            ExtractError::Parse(m) => write!(f, "parse: {m}"),
            ExtractError::Plugin { detail, .. } => write!(f, "{detail}"),
            ExtractError::Encrypted => write!(f, "encrypted: password required"),
            ExtractError::WrongPassword => write!(f, "wrong password"),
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

impl ExtractError {
    /// Failure class for the meta.db `status` column / failure report, or
    /// `None` when the error is not a per-file content failure worth recording
    /// (`Unsupported` = no extraction path, `Io` = the file vanished or cannot
    /// be read right now — the scanner retries those on the next pass).
    pub fn fail_reason(&self) -> Option<FailReason> {
        match self {
            ExtractError::TooLarge => Some(FailReason::TooLarge),
            ExtractError::Timeout => Some(FailReason::Timeout),
            // bytes that do not decode as text are a content mismatch, i.e. parse
            ExtractError::Parse(_) | ExtractError::Binary => Some(FailReason::Parse),
            // #316/#319: declared plugin codes map to the bucket the manifest
            // names; unknown codes fall back to Parse in the plugin host.
            ExtractError::Plugin { reason, .. } => Some(*reason),
            // #129: a supported format we cannot open without a key. It is a
            // `files` row (visible, countable) but its own reason, so the panel
            // can put it beside 解析失败 instead of inside it. #130: a wrong
            // unlock password is the same class — the file stays 加密 until a
            // correct one lands, never a parse failure.
            ExtractError::Encrypted | ExtractError::WrongPassword => Some(FailReason::Encrypted),
            ExtractError::Unsupported | ExtractError::Io(_) => None,
        }
    }

    /// Whether this is the coverage-report case: the format has no extractor,
    /// so there is nothing to retry and nothing to fix in the file.
    ///
    /// Kept beside [`ExtractError::fail_reason`] so the scanner's fork reads
    /// from one place: `None` from `fail_reason()` splits "cannot read the
    /// file" (`Io`, retried next pass) from "no extractor for this format"
    /// (recorded in the coverage report, #98). Before this predicate the two
    /// shared one `else` branch and every `Unsupported` was silently dropped.
    pub fn is_unsupported(&self) -> bool {
        matches!(self, ExtractError::Unsupported)
    }

    /// Short human-readable detail stored next to the reason; `None` for the
    /// non-reportable kinds above.
    pub fn fail_detail(&self) -> Option<String> {
        self.fail_reason()?;
        let msg = self.to_string();
        let mut detail: String = msg.chars().take(DETAIL_CAP).collect();
        if msg.chars().count() > DETAIL_CAP {
            detail.push('…');
        }
        Some(detail)
    }
}

/// The process-wide format table. Built from default_registry() on first
/// use, then replaceable at each service start (#319/#324); the built-ins are
/// a handful of boxed zero-sized extractors, so the cost is irrelevant next
/// to the work each call does.
fn table() -> &'static std::sync::RwLock<dispatch::ExtractorRegistry> {
    static REGISTRY: std::sync::OnceLock<std::sync::RwLock<dispatch::ExtractorRegistry>> =
        std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| std::sync::RwLock::new(dispatch::default_registry()))
}

/// Replace the process-wide format table. A replaceable RwLock (not a one-shot
/// OnceLock::set) is required because a settings save rebuilds the service
/// in-process and the enabled-plugin set may have changed (#319/#324).
pub fn install_registry(registry: dispatch::ExtractorRegistry) {
    *table().write().unwrap_or_else(|p| p.into_inner()) = registry;
}

/// Run f against the current table; the read guard lives for the whole call.
fn with_registry<R>(f: impl FnOnce(&dispatch::ExtractorRegistry) -> R) -> R {
    let guard = table().read().unwrap_or_else(|p| p.into_inner());
    f(&guard)
}

/// Run one parse on a worker thread; `Err(Timeout)` once `timeout` passes.
/// Shared by the container extractors (OOXML, OLE) so every wall-clock gate is
/// abandoned the same way — the caller never observes partial output.
///
/// A budget that has already expired (`Duration::ZERO`) returns `Timeout`
/// without starting the parse: otherwise a parse that fails fast can win the
/// race against `recv_timeout` and hand the caller its error instead (#117).
/// Production callers always pass a real budget, so this only pins the
/// degenerate case.
pub(crate) fn run_with_timeout<F, T>(op: F, timeout: Duration) -> Result<T, ExtractError>
where
    F: FnOnce() -> Result<T, ExtractError> + Send + 'static,
    T: Send + 'static,
{
    if timeout.is_zero() {
        return Err(ExtractError::Timeout);
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(op());
    });
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_) => Err(ExtractError::Timeout),
    }
}

/// Extract text from a file on disk (category-checked, capped read).
pub fn extract(path: &Path) -> Result<Extracted, ExtractError> {
    with_registry(|r| r.extract(path))
}

/// Extract text from in-memory bytes; `path` only steers dispatch.
pub fn extract_bytes(bytes: &[u8], path: &Path) -> Result<Extracted, ExtractError> {
    with_registry(|r| r.extract_bytes(bytes, path))
}

/// [`extract`] with an unlock password (#130). `None` behaves exactly like
/// [`extract`]; `Some(pw)` lets the container extractors decrypt password-
/// protected workbooks/documents before parsing. A wrong password comes back
/// as [`ExtractError::WrongPassword`].
pub fn extract_with_password(
    path: &Path,
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    with_registry(|r| r.extract_with_password(path, password))
}

/// [`extract_bytes`] with an unlock password; see [`extract_with_password`].
pub fn extract_bytes_with_password(
    bytes: &[u8],
    path: &Path,
    password: Option<&str>,
) -> Result<Extracted, ExtractError> {
    with_registry(|r| r.extract_bytes_with_password(bytes, path, password))
}

/// Does this file have an extraction path? The single source of truth for
/// "should the scanner bother" — dispatch lives in [`dispatch`], not in each
/// caller. csv/tsv, xls/xlsx, docx/pptx, doc/ppt and pdf count;
/// ods/eml/archives do not.
pub fn is_extractable(path: &Path) -> bool {
    with_registry(|r| r.is_extractable(path))
}

/// Does a built-in extractor own this path? Plugin claims are deliberately
/// excluded (#324 A1.1): a claimed path with no built-in body is not an
/// Unsupported file, it is an empty body waiting for derived text.
pub fn has_builtin_extractor(path: &Path) -> bool {
    with_registry(|r| r.has_builtin(path))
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
            no_text_layer: false,
        });
    }
    // BOM first — UTF-16 BOMs contain NUL bytes and must not be sniffed out
    if let Some((encoding, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let text = encoding.decode(&bytes[bom_len..]).0.into_owned();
        return Ok(Extracted {
            text,
            truncated: false,
            no_text_layer: false,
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
        no_text_layer: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstxt_core::category::{category_for_path, Category};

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
        let text = "这是一段用于测试编码检测的中文文本，覆盖常用汉字与标点符号。";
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
        let err = extract(Path::new("/nonexistent/report.eml")).unwrap_err();
        assert_eq!(err, ExtractError::Unsupported);
        let err = extract(Path::new("/nonexistent/photo.png")).unwrap_err();
        assert_eq!(err, ExtractError::Unsupported);
        // xlsx/xls (#44) and doc/ppt (#97) are supported: garbage bytes must
        // hit Parse, not Unsupported
        let err = extract_bytes(b"anything", Path::new("/t/sheet.xlsx")).unwrap_err();
        assert!(
            matches!(err, ExtractError::Parse(_)),
            "expected Parse for garbage xlsx, got {err:?}"
        );
        let err = extract_bytes(b"anything", Path::new("/t/sheet.xls")).unwrap_err();
        assert!(
            matches!(err, ExtractError::Parse(_)),
            "expected Parse for garbage xls, got {err:?}"
        );
        let err = extract_bytes(b"anything", Path::new("/t/old.doc")).unwrap_err();
        assert!(
            matches!(err, ExtractError::Parse(_)),
            "expected Parse for garbage doc, got {err:?}"
        );
        let err = extract_bytes(b"anything", Path::new("/t/old.ppt")).unwrap_err();
        assert!(
            matches!(err, ExtractError::Parse(_)),
            "expected Parse for garbage ppt, got {err:?}"
        );
    }

    #[test]
    fn code_and_markdown_are_extracted() {
        for p in [
            "/t/main.rs",
            "/t/app.py",
            "/t/README.md",
            "/t/Makefile",
            "/t/.env",
        ] {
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
        assert!(matches!(
            extract_bytes(bytes, Path::new("/t/a.docx")),
            Err(ExtractError::Parse(_))
        ));
    }
    #[test]
    fn delimited_sheets_ride_the_decode_pipeline() {
        let csv = "姓名,职务\n张三,科长\n李四,主任\n";
        let out = extract_bytes(csv.as_bytes(), Path::new("/t/名单.csv")).unwrap();
        assert_eq!(out.text, csv, "csv text survives verbatim");
        assert!(!out.truncated);

        let tsv = "name\tduty\n";
        let out = extract_bytes(tsv.as_bytes(), Path::new("/t/staff.TSV")).unwrap();
        assert_eq!(out.text, tsv, "extension match is case-insensitive");

        // binary workbooks: xlsx/xls now have an extractor, ods/numbers do not
        for name in ["/t/book.xlsx", "/t/book.xls"] {
            let p = Path::new(name);
            assert_eq!(category_for_path(p), Category::Sheet);
            assert!(is_extractable(p), "{name} must be extractable now");
            let err = extract_bytes(b"stub", p).unwrap_err();
            assert!(
                matches!(err, ExtractError::Parse(_)),
                "stub bytes for {name} should be a parse failure, got {err:?}"
            );
        }
        for name in ["/t/book.ods", "/t/book.numbers"] {
            let p = Path::new(name);
            assert_eq!(category_for_path(p), Category::Sheet);
            assert!(!is_extractable(p), "{name} must not be extractable yet");
            assert_eq!(extract_bytes(b"stub", p), Err(ExtractError::Unsupported));
        }
        // …and so do the other formats without an extractor
        for name in ["/t/a.odt", "/t/a.eml", "/t/a.zip"] {
            assert!(!is_extractable(Path::new(name)));
        }
        assert!(is_extractable(Path::new("/t/a.docx")));
        assert!(is_extractable(Path::new("/t/a.doc")));
        assert!(is_extractable(Path::new("/t/a.pptx")));
        assert!(is_extractable(Path::new("/t/a.ppt")));
        assert!(is_extractable(Path::new("/t/a.csv")));
        assert!(is_extractable(Path::new("/t/a.txt")));
        assert!(is_extractable(Path::new("/t/a.pdf")));
    }

    #[test]
    fn csv_tsv_quoted_delimiters_never_split_columns() {
        // #87: delimited sheets ride the decode path verbatim — the parsers
        // seam never splits columns at all, so a separator inside quotes can
        // never become a column break. Pinned so any future column-aware
        // reader must stay quote-aware instead of naive-splitting.
        let csv = "姓名,备注\n张三,\"负责,索引\"\n李四,\"say \"\"hi\"\"\"\n";
        let out = extract_bytes(csv.as_bytes(), Path::new("/t/名单.csv")).unwrap();
        assert_eq!(out.text, csv, "quoted commas must survive verbatim");

        let tsv = "姓名\t备注\n张三\t\"读\t写\"\n";
        let out = extract_bytes(tsv.as_bytes(), Path::new("/t/名单.tsv")).unwrap();
        assert_eq!(out.text, tsv, "quoted tabs must survive verbatim");
    }

    #[test]
    fn csv_files_are_read_from_disk_and_bom_stripped() {
        let dir = std::env::temp_dir().join(format!("rstxt-csv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("表.csv");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("列一,列二\n值一,值二\n".as_bytes());
        std::fs::write(&file, &bytes).unwrap();

        let out = extract(&file).unwrap();
        assert!(!out.text.starts_with('\u{FEFF}'));
        assert!(out.text.contains("列一"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failure_reasons_map_to_registry_classes() {
        assert_eq!(
            ExtractError::TooLarge.fail_reason(),
            Some(FailReason::TooLarge)
        );
        assert_eq!(
            ExtractError::Timeout.fail_reason(),
            Some(FailReason::Timeout)
        );
        assert_eq!(
            ExtractError::Parse("bad xref".into()).fail_reason(),
            Some(FailReason::Parse)
        );
        assert_eq!(
            ExtractError::Binary.fail_reason(),
            Some(FailReason::Parse),
            "binary bytes inside the whitelist are a parse mismatch"
        );
        // #129: encryption is recorded, and under its own key — the scanner
        // then puts it in the 加密 group rather than the 解析失败 one.
        assert_eq!(
            ExtractError::Encrypted.fail_reason(),
            Some(FailReason::Encrypted)
        );
        assert_eq!(
            ExtractError::Encrypted.fail_detail().as_deref(),
            Some("encrypted: password required"),
            "the panel has something human to show"
        );
        assert!(
            !ExtractError::Encrypted.is_unsupported(),
            "a supported, password-protected format must not land in the coverage ledger"
        );
        // not per-file content failures → nothing to record
        assert_eq!(ExtractError::Unsupported.fail_reason(), None);
        assert_eq!(ExtractError::Unsupported.fail_detail(), None);
        assert_eq!(
            ExtractError::Io(std::io::Error::other("gone")).fail_reason(),
            None
        );

        // ... but only one of those two is the coverage report (票 #98): the
        // scanner must be able to tell them apart without a second match.
        assert!(ExtractError::Unsupported.is_unsupported());
        assert!(
            !ExtractError::Io(std::io::Error::other("gone")).is_unsupported(),
            "an unreadable file is retried, never reported as unsupported"
        );
        for reportable in [
            ExtractError::TooLarge,
            ExtractError::Timeout,
            ExtractError::Binary,
        ] {
            assert!(
                !reportable.is_unsupported(),
                "a real failure must not land in the coverage ledger"
            );
        }
        assert!(
            !ExtractError::Parse("bad xref".into()).is_unsupported(),
            "a broken container must not land in the coverage ledger"
        );

        let detail = ExtractError::Parse("x".repeat(500)).fail_detail().unwrap();
        assert!(
            detail.ends_with('…'),
            "long details are capped, got {} chars",
            detail.chars().count()
        );
        assert!(detail.chars().count() <= DETAIL_CAP + 1);
        assert_eq!(ExtractError::TooLarge.fail_detail().unwrap(), "too large");
    }

    // ---- timeout gate (#117) ---------------------------------------------

    #[test]
    fn expired_budget_returns_timeout_without_running_the_parse() {
        // A zero budget must be deterministic: no worker thread, so a parse
        // that fails instantly can never beat `recv_timeout` to the caller.
        let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = ran.clone();
        let err: Result<Extracted, ExtractError> = run_with_timeout(
            move || {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(Extracted {
                    text: "never observed".into(),
                    truncated: false,
                    no_text_layer: false,
                })
            },
            Duration::ZERO,
        );
        assert_eq!(err.unwrap_err(), ExtractError::Timeout);
        assert!(
            !ran.load(std::sync::atomic::Ordering::SeqCst),
            "an expired budget must not start the parse"
        );
    }

    #[test]
    fn plugin_error_maps_to_declared_bucket_and_keeps_detail() {
        let err = ExtractError::Plugin {
            reason: FailReason::Timeout,
            detail: "[ocr] engine_timeout: took too long".to_string(),
        };
        assert_eq!(err.fail_reason(), Some(FailReason::Timeout));
        assert_eq!(
            err.fail_detail().as_deref(),
            Some("[ocr] engine_timeout: took too long")
        );
        assert!(!err.is_unsupported());
        assert_eq!(
            err,
            ExtractError::Plugin {
                reason: FailReason::Timeout,
                detail: "different detail".to_string()
            },
            "kind-level equality compares the ledger bucket"
        );
        let long = ExtractError::Plugin {
            reason: FailReason::Parse,
            detail: format!("[ocr] code: {}", "x".repeat(DETAIL_CAP + 50)),
        };
        let detail = long.fail_detail().unwrap();
        assert_eq!(detail.chars().count(), DETAIL_CAP + 1);
        assert!(detail.ends_with('…'));
    }

    /// Tests that replace the process-wide table serialize on this lock and
    /// always restore `default_registry()` through the guard.
    static REGISTRY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct ProbeClaim;
    impl dispatch::PathClaim for ProbeClaim {
        fn handles(&self, path: &Path) -> bool {
            path.extension().and_then(|e| e.to_str()) == Some("rstxtprobe")
        }
    }

    struct ProbeExtractor;
    impl dispatch::Extractor for ProbeExtractor {
        fn handles(&self, path: &Path) -> bool {
            path.extension().and_then(|e| e.to_str()) == Some("rstxtprobe")
        }
        fn extract_file(&self, _path: &Path) -> Result<Extracted, ExtractError> {
            Ok(Extracted {
                text: "from injected registry".into(),
                truncated: false,
                no_text_layer: false,
            })
        }
        fn extract_bytes(&self, _bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
            Ok(Extracted {
                text: "from injected bytes".into(),
                truncated: false,
                no_text_layer: false,
            })
        }
    }

    struct RestoreDefaultRegistry;
    impl Drop for RestoreDefaultRegistry {
        fn drop(&mut self) {
            install_registry(default_registry());
        }
    }

    /// #319/#324: the injected table is replaceable (service restart rebuilds
    /// it) and is_extractable / extract / extract_bytes / has_builtin_extractor
    /// all read the same installed instance.
    #[test]
    fn injected_registry_is_replaceable_and_shared_by_every_entry() {
        let _serial = REGISTRY_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _restore = RestoreDefaultRegistry;
        let probe = Path::new("/virtual/scan.rstxtprobe");
        assert!(!is_extractable(probe));

        let mut with_claim = default_registry();
        with_claim.register_claim(std::sync::Arc::new(ProbeClaim));
        install_registry(with_claim);
        assert!(is_extractable(probe), "claim admits the path");
        assert!(!has_builtin_extractor(probe), "a claim is not an extractor");
        assert_eq!(
            extract(probe).unwrap_err(),
            ExtractError::Unsupported,
            "claims never supply a built-in body"
        );

        // Second install replaces the first: no OnceLock::set one-shot limit.
        let mut with_extractor = default_registry();
        with_extractor.register(Category::Other, Box::new(ProbeExtractor));
        install_registry(with_extractor);
        assert!(is_extractable(probe));
        assert!(has_builtin_extractor(probe));
        assert_eq!(extract(probe).unwrap().text, "from injected registry");
        assert_eq!(
            extract_bytes(b"ignored", probe).unwrap().text,
            "from injected bytes"
        );

        install_registry(default_registry());
        assert!(!is_extractable(probe));
        assert!(!has_builtin_extractor(probe));
    }

    #[test]
    fn slow_parse_is_abandoned_at_the_deadline() {
        // The closure cannot finish inside the budget (it blocks on a channel
        // nobody fills), so `Timeout` is deterministic here too.
        let (tx, rx) = mpsc::channel::<()>();
        let err: Result<Extracted, ExtractError> = run_with_timeout(
            move || {
                let _ = rx.recv_timeout(Duration::from_secs(30));
                Ok(Extracted {
                    text: "never observed".into(),
                    truncated: false,
                    no_text_layer: false,
                })
            },
            Duration::from_millis(50),
        );
        drop(tx);
        assert_eq!(err.unwrap_err(), ExtractError::Timeout);
    }
}
