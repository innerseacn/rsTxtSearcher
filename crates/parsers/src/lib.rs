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
mod xmind;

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
mod tests;
