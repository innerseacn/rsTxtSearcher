//! Category → extractor dispatch, in one place.
//!
//! Every supported format is registered once, in [`default_registry`]. Adding a
//! format means adding one line there — not editing three `match` statements over
//! the same `Category` enum, which is how #43/#44 collided in review.
//!
//! Dispatch is two steps, because a category is coarser than a format:
//! `category_for_path` picks the *category*, then the first extractor registered
//! for that category whose [`Extractor::handles`] accepts the path owns it
//! (`csv` before `xlsx` inside `Category::Sheet`; OOXML vs OLE splits
//! `docx`/`doc` and `pptx`/`ppt` inside `Word`/`Slides`).
//! Nothing touches the filesystem while dispatching, so an unroutable path is
//! [`ExtractError::Unsupported`] without ever being opened — the contract the
//! scanner relies on.

use std::path::Path;
use std::sync::Arc;

use rstxt_core::category::{
    category_for_path, is_delimited_sheet, is_doc, is_docx, is_ppt, is_pptx, Category,
};

use crate::{office, ole, pdf, sheet, xmind, ExtractError, Extracted};

/// One extraction path for one family of files.
pub trait Extractor: Send + Sync {
    /// Finer than the category: does this extractor own *this* path? Only
    /// consulted for paths whose category already matched the registration.
    fn handles(&self, path: &Path) -> bool {
        let _ = path;
        true
    }

    /// Extract from a file on disk.
    fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError>;

    /// Extract from in-memory bytes; `path` only steers dispatch.
    fn extract_bytes(&self, bytes: &[u8], path: &Path) -> Result<Extracted, ExtractError>;

    /// [`Self::extract_file`] with an unlock password (#130). The default
    /// ignores the password — only the container extractors (workbook, word,
    /// slides) override it.
    fn extract_file_with_password(
        &self,
        path: &Path,
        password: Option<&str>,
    ) -> Result<Extracted, ExtractError> {
        let _ = password;
        self.extract_file(path)
    }

    /// [`Self::extract_bytes`] with an unlock password; see above.
    fn extract_bytes_with_password(
        &self,
        bytes: &[u8],
        path: &Path,
        password: Option<&str>,
    ) -> Result<Extracted, ExtractError> {
        let _ = password;
        self.extract_bytes(bytes, path)
    }
}

/// A pure-path admission claim from a first-party plugin (#319/#324).
/// Claims are NOT Extractors: they only answer "should the scanner bother",
/// never supply a built-in body. Derived text comes from the plugin host.
pub trait PathClaim: Send + Sync {
    fn handles(&self, path: &Path) -> bool;
}

/// Format table: category to the extractors registered for it, in priority
/// order, plus path-only plugin claims kept strictly out of extraction.
pub struct ExtractorRegistry {
    entries: Vec<(Category, Box<dyn Extractor>)>,
    claims: Vec<Arc<dyn PathClaim>>,
}

impl ExtractorRegistry {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            claims: Vec::new(),
        }
    }

    /// Add an extractor for `cat`. Later registrations for the same category are
    /// tried only when the earlier ones decline the path.
    pub fn register(&mut self, cat: Category, ext: Box<dyn Extractor>) -> &mut Self {
        self.entries.push((cat, ext));
        self
    }

    /// Add a path-level admission claim without adding an extraction path.
    pub fn register_claim(&mut self, claim: Arc<dyn PathClaim>) -> &mut Self {
        self.claims.push(claim);
        self
    }

    /// Is there a built-in extractor for this path? Plugin claims do not count.
    pub fn has_builtin(&self, path: &Path) -> bool {
        self.find(path).is_some()
    }

    /// The extractor that owns `path`, if any. Pure path inspection.
    fn find(&self, path: &Path) -> Option<&dyn Extractor> {
        let cat = category_for_path(path);
        self.entries
            .iter()
            .find(|(c, ext)| *c == cat && ext.handles(path))
            .map(|(_, ext)| ext.as_ref())
    }

    pub fn extract(&self, path: &Path) -> Result<Extracted, ExtractError> {
        match self.find(path) {
            Some(ext) => ext.extract_file(path),
            None => Err(ExtractError::Unsupported),
        }
    }

    pub fn extract_bytes(&self, bytes: &[u8], path: &Path) -> Result<Extracted, ExtractError> {
        match self.find(path) {
            Some(ext) => ext.extract_bytes(bytes, path),
            None => Err(ExtractError::Unsupported),
        }
    }

    /// [`Self::extract`] with an unlock password (#130).
    pub fn extract_with_password(
        &self,
        path: &Path,
        password: Option<&str>,
    ) -> Result<Extracted, ExtractError> {
        match self.find(path) {
            Some(ext) => ext.extract_file_with_password(path, password),
            None => Err(ExtractError::Unsupported),
        }
    }

    /// [`Self::extract_bytes`] with an unlock password (#130).
    pub fn extract_bytes_with_password(
        &self,
        bytes: &[u8],
        path: &Path,
        password: Option<&str>,
    ) -> Result<Extracted, ExtractError> {
        match self.find(path) {
            Some(ext) => ext.extract_bytes_with_password(bytes, path, password),
            None => Err(ExtractError::Unsupported),
        }
    }

    /// Does this file have an extraction path? The single source of truth for
    /// "should the scanner bother".
    pub fn is_extractable(&self, path: &Path) -> bool {
        self.has_builtin(path) || self.claims.iter().any(|claim| claim.handles(path))
    }
}

#[cfg(feature = "ocr")]
impl ExtractorRegistry {
    /// Add the OCR branch (`Category::Other`, image paths only). Call this
    /// only when an engine is configured: without it the registry is untouched
    /// and images stay [`ExtractError::Unsupported`], so the feature can be
    /// compiled while an engine is still being chosen.
    ///
    /// This is the pipeline-visibility seam: a registry is OCR-capable exactly
    /// when this was called, and [`ExtractorRegistry::is_extractable`] then
    /// answers for image paths accordingly.
    pub fn register_ocr(
        &mut self,
        engine: std::sync::Arc<dyn crate::ocr::OcrEngine>,
        languages: &[crate::ocr::OcrLanguage],
    ) -> &mut Self {
        self.register(
            Category::Other,
            Box::new(crate::ocr::OcrExtractor::new(engine, languages)),
        )
    }
}

impl Default for ExtractorRegistry {
    fn default() -> Self {
        Self::new()
    }
}

// ---- the built-in extractors ---------------------------------------------

/// Text and code: chardetng detection + encoding_rs decode, capped read.
struct DecodeExtractor;

impl Extractor for DecodeExtractor {
    fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError> {
        crate::extract_text_file(path)
    }

    fn extract_bytes(&self, bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
        crate::decode(bytes)
    }
}

/// Delimited tables (csv/tsv): same decode path, registered ahead of the
/// workbook extractor because both live in `Category::Sheet`.
struct DelimitedSheetExtractor;

impl Extractor for DelimitedSheetExtractor {
    fn handles(&self, path: &Path) -> bool {
        is_delimited_sheet(path)
    }

    fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError> {
        crate::extract_text_file(path)
    }

    fn extract_bytes(&self, bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
        crate::decode(bytes)
    }
}

/// Binary workbooks (xlsx/xls) via calamine.
struct WorkbookExtractor;

impl Extractor for WorkbookExtractor {
    fn handles(&self, path: &Path) -> bool {
        sheet::is_workbook(path)
    }

    fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError> {
        sheet::extract_sheet_file(path)
    }

    fn extract_bytes(&self, bytes: &[u8], path: &Path) -> Result<Extracted, ExtractError> {
        sheet::extract_sheet_bytes(bytes, path)
    }

    fn extract_file_with_password(
        &self,
        path: &Path,
        password: Option<&str>,
    ) -> Result<Extracted, ExtractError> {
        sheet::extract_sheet_file_with_password(path, password)
    }

    fn extract_bytes_with_password(
        &self,
        bytes: &[u8],
        path: &Path,
        password: Option<&str>,
    ) -> Result<Extracted, ExtractError> {
        sheet::extract_sheet_bytes_with_password(bytes, path, password)
    }
}

/// PDF text layer via `unpdf`. Bytes arrive size-checked from `extract_file`;
/// in-memory callers get the same gate here.
struct PdfExtractor;

impl Extractor for PdfExtractor {
    fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError> {
        pdf::extract_pdf_file(path)
    }

    fn extract_bytes(&self, bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
        if bytes.len() as u64 > pdf::PDF_MAX_FILE_BYTES {
            return Err(ExtractError::TooLarge);
        }
        pdf::extract_pdf_bytes(bytes)
    }
}

/// OOXML word documents.
struct WordExtractor;

impl Extractor for WordExtractor {
    fn handles(&self, path: &Path) -> bool {
        is_docx(path)
    }

    fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError> {
        office::extract_word_file(path)
    }

    fn extract_bytes(&self, bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
        office::extract_word_bytes(bytes)
    }

    fn extract_file_with_password(
        &self,
        path: &Path,
        password: Option<&str>,
    ) -> Result<Extracted, ExtractError> {
        office::extract_word_file_with_password(path, password)
    }

    fn extract_bytes_with_password(
        &self,
        bytes: &[u8],
        _path: &Path,
        password: Option<&str>,
    ) -> Result<Extracted, ExtractError> {
        office::extract_word_bytes_with_password(bytes, password)
    }
}

/// OOXML presentations.
struct SlidesExtractor;

impl Extractor for SlidesExtractor {
    fn handles(&self, path: &Path) -> bool {
        is_pptx(path)
    }

    fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError> {
        office::extract_slides_file(path)
    }

    fn extract_bytes(&self, bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
        office::extract_slides_bytes(bytes)
    }

    fn extract_file_with_password(
        &self,
        path: &Path,
        password: Option<&str>,
    ) -> Result<Extracted, ExtractError> {
        office::extract_slides_file_with_password(path, password)
    }

    fn extract_bytes_with_password(
        &self,
        bytes: &[u8],
        _path: &Path,
        password: Option<&str>,
    ) -> Result<Extracted, ExtractError> {
        office::extract_slides_bytes_with_password(bytes, password)
    }
}

/// Legacy binary Word documents (Word 97–2003 `.doc`, OLE/CFB).
struct LegacyWordExtractor;

impl Extractor for LegacyWordExtractor {
    fn handles(&self, path: &Path) -> bool {
        is_doc(path)
    }

    fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError> {
        ole::extract_doc_file(path)
    }

    fn extract_bytes(&self, bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
        ole::extract_doc_bytes(bytes)
    }
}

/// Legacy binary presentations (PowerPoint 97–2003 `.ppt`, OLE/CFB).
struct LegacySlidesExtractor;

impl Extractor for LegacySlidesExtractor {
    fn handles(&self, path: &Path) -> bool {
        is_ppt(path)
    }

    fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError> {
        ole::extract_ppt_file(path)
    }

    fn extract_bytes(&self, bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
        ole::extract_ppt_bytes(bytes)
    }
}

/// XMind mind maps (Zen/2020+ `content.json`, XMind 8 `content.xml`).
struct XmindExtractor;

impl Extractor for XmindExtractor {
    fn handles(&self, path: &Path) -> bool {
        xmind::is_xmind(path)
    }

    fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError> {
        xmind::extract_xmind_file(path)
    }

    fn extract_bytes(&self, bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
        xmind::extract_xmind_bytes(bytes)
    }
}

/// The production format table — the one place a new format is registered.
/// `ods`/`numbers`/email/archives stay out until they can produce full text,
/// so no file is ever indexed as an empty shell.
pub fn default_registry() -> ExtractorRegistry {
    let mut r = ExtractorRegistry::new();
    r.register(Category::Text, Box::new(DecodeExtractor))
        .register(Category::Code, Box::new(DecodeExtractor))
        .register(Category::Sheet, Box::new(DelimitedSheetExtractor))
        .register(Category::Sheet, Box::new(WorkbookExtractor))
        .register(Category::Pdf, Box::new(PdfExtractor))
        .register(Category::Word, Box::new(WordExtractor))
        .register(Category::Word, Box::new(LegacyWordExtractor))
        .register(Category::Word, Box::new(XmindExtractor))
        .register(Category::Slides, Box::new(SlidesExtractor))
        .register(Category::Slides, Box::new(LegacySlidesExtractor));
    r
}

#[cfg(test)]
mod tests;
