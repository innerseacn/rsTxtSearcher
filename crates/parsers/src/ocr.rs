//! OCR engine seam (Phase B §2, ticket #105).
//!
//! This module is an early *interface-only* OCR seam: no OCR engine ships in
//! this crate and no third-party OCR dependency is linked. [`OcrEngine`] plus
//! the in-memory [`FakeOcrEngine`] let the extraction pipeline be exercised
//! without a real engine. The shipped engine is the separate `ocr-rapidocr`
//! sidecar plugin (`plugins/ocr-rapidocr/`); its measured quality and latency
//! live in `docs/benchmarks/`.
//!
//! The extractor glue ([`OcrExtractor`] / `ExtractorRegistry::register_ocr`)
//! is gated behind the `ocr` cargo feature, **off by default**. With the
//! feature off the crate behaves exactly as before: image extensions stay in
//! `Category::Other` with no extractor, so `is_extractable` is false and
//! `Unsupported` wins over any read attempt.
//!
//! Language tags are neutral (`zh-Hans` / `zh-Hant` / `en`) on purpose; each
//! engine adapter maps them to its own codes (Vision: `zh-Hans`, Tesseract:
//! `chi_sim`, …).

use std::path::Path;
use std::sync::{Arc, Mutex};

/// Image extensions the OCR branch would claim once an engine is installed.
/// Lowercase; the predicate below lowercases the path extension first.
pub const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "tif", "tiff", "bmp", "webp"];

/// Is this a still image an OCR engine could read? Pure path inspection —
/// nothing is opened, mirroring [`crate::dispatch::Extractor::handles`].
pub fn is_image_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    IMAGE_EXTENSIONS.contains(&ext.as_str())
}

/// Language requested from an engine. Neutral tags keep the trait free of
/// engine-specific spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OcrLanguage {
    SimplifiedChinese,
    TraditionalChinese,
    English,
}

impl OcrLanguage {
    /// BCP-47-ish tag used at the trait boundary.
    pub fn tag(self) -> &'static str {
        match self {
            OcrLanguage::SimplifiedChinese => "zh-Hans",
            OcrLanguage::TraditionalChinese => "zh-Hant",
            OcrLanguage::English => "en",
        }
    }
}

impl std::fmt::Display for OcrLanguage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.tag())
    }
}

/// What the caller hands an engine. A path lets native engines stream from
/// disk; bytes cover in-memory callers and tests.
#[derive(Debug)]
pub enum OcrInput<'a> {
    Path(&'a Path),
    Bytes(&'a [u8]),
}

impl OcrInput<'_> {
    pub fn path(&self) -> Option<&Path> {
        match self {
            OcrInput::Path(path) => Some(path),
            OcrInput::Bytes(_) => None,
        }
    }

    pub fn bytes(&self) -> Option<&[u8]> {
        match self {
            OcrInput::Path(_) => None,
            OcrInput::Bytes(bytes) => Some(bytes),
        }
    }
}

/// Bounding box in input-image pixels, top-left origin. Engines that only
/// return text leave it `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OcrBBox {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl OcrBBox {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// One recognition result. `confidence` is normalized to `0.0..=1.0`;
/// `bbox` is the box around the recognized text when the engine reports one.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrOutput {
    pub text: String,
    pub confidence: f32,
    pub bbox: Option<OcrBBox>,
}

impl OcrOutput {
    pub fn new(text: impl Into<String>, confidence: f32) -> Self {
        Self {
            text: text.into(),
            confidence: confidence.clamp(0.0, 1.0),
            bbox: None,
        }
    }

    pub fn with_bbox(mut self, bbox: OcrBBox) -> Self {
        self.bbox = Some(bbox);
        self
    }
}

/// Failure classes an engine adapter can report. The extractor maps these onto
/// [`crate::ExtractError`]; keeping them engine-neutral means no adapter has
/// to know about the scanner's failure report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcrError {
    /// The engine has no model for a requested language.
    UnsupportedLanguage(OcrLanguage),
    /// The bytes are not a decodable image.
    InvalidImage(String),
    /// The input is past the engine's own ceiling (the extractor normally
    /// rejects earlier with [`crate::ExtractError::TooLarge`]).
    TooLarge,
    /// Wall-clock budget exhausted.
    Timeout,
    /// Engine-specific failure (model load, platform call, …).
    Engine(String),
}

impl std::fmt::Display for OcrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OcrError::UnsupportedLanguage(lang) => write!(f, "unsupported language: {lang}"),
            OcrError::InvalidImage(m) => write!(f, "invalid image: {m}"),
            OcrError::TooLarge => f.write_str("too large"),
            OcrError::Timeout => f.write_str("ocr timed out"),
            OcrError::Engine(m) => write!(f, "engine: {m}"),
        }
    }
}

impl std::error::Error for OcrError {}

/// The seam every OCR engine implements. `Send + Sync` because the extractor
/// registry is shared across scanner threads.
pub trait OcrEngine: Send + Sync {
    /// Recognize text in `input`, restricted to `languages`. An empty language
    /// list means "engine default".
    fn recognize(
        &self,
        input: OcrInput<'_>,
        languages: &[OcrLanguage],
    ) -> Result<OcrOutput, OcrError>;
}

/// How the fake engine was called; useful for asserting the pipeline passed
/// the right input and language set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeInput {
    Path(std::path::PathBuf),
    Bytes(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeCall {
    pub input: FakeInput,
    pub languages: Vec<OcrLanguage>,
}

/// Pure in-memory engine: returns a configured result and records calls (and
/// can inject a failure). It reads nothing, so tests stay hermetic and no real
/// OCR dependency is needed to prove the pipeline works end to end.
#[derive(Debug, Clone)]
pub struct FakeOcrEngine {
    output: OcrOutput,
    failure: Option<OcrError>,
    calls: Arc<Mutex<Vec<FakeCall>>>,
}

impl FakeOcrEngine {
    /// Always return `output` (cloned per call).
    pub fn returning(output: OcrOutput) -> Self {
        Self {
            output,
            failure: None,
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Convenience for the common case: fixed text + confidence, no bbox.
    pub fn with_text(text: impl Into<String>, confidence: f32) -> Self {
        Self::returning(OcrOutput::new(text, confidence))
    }

    /// Record every call, then fail with `error`.
    pub fn failing(error: OcrError) -> Self {
        Self {
            output: OcrOutput::new("", 0.0),
            failure: Some(error),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Calls observed so far, oldest first.
    pub fn calls(&self) -> Vec<FakeCall> {
        self.lock_calls().clone()
    }

    pub fn call_count(&self) -> usize {
        self.lock_calls().len()
    }

    pub fn clear_calls(&self) {
        self.lock_calls().clear();
    }

    fn lock_calls(&self) -> std::sync::MutexGuard<'_, Vec<FakeCall>> {
        self.calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl OcrEngine for FakeOcrEngine {
    fn recognize(
        &self,
        input: OcrInput<'_>,
        languages: &[OcrLanguage],
    ) -> Result<OcrOutput, OcrError> {
        let source = match input {
            OcrInput::Path(path) => FakeInput::Path(path.to_path_buf()),
            OcrInput::Bytes(bytes) => FakeInput::Bytes(bytes.len()),
        };
        self.lock_calls().push(FakeCall {
            input: source,
            languages: languages.to_vec(),
        });
        match &self.failure {
            Some(error) => Err(error.clone()),
            None => Ok(self.output.clone()),
        }
    }
}

#[cfg(feature = "ocr")]
mod extractor {
    use std::path::Path;
    use std::sync::Arc;

    use crate::dispatch::Extractor;
    use crate::{ExtractError, Extracted};

    use super::{is_image_path, OcrEngine, OcrError, OcrInput, OcrLanguage, OcrOutput};

    /// Adapter from [`OcrEngine`] to the format registry. It owns the engine
    /// and the language set; each call is one engine invocation. Text is the
    /// only thing the index consumes today — confidence/bbox stay at the
    /// engine boundary until the index schema grows fields for them.
    pub struct OcrExtractor {
        engine: Arc<dyn OcrEngine>,
        languages: Vec<OcrLanguage>,
        max_bytes: u64,
    }

    impl OcrExtractor {
        pub fn new(engine: Arc<dyn OcrEngine>, languages: &[OcrLanguage]) -> Self {
            Self {
                engine,
                languages: languages.to_vec(),
                max_bytes: crate::MAX_BYTES,
            }
        }

        /// Override the input ceiling. A value of 0 disables the check.
        pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
            self.max_bytes = max_bytes;
            self
        }

        fn check_size(&self, bytes: u64) -> Result<(), ExtractError> {
            if self.max_bytes != 0 && bytes > self.max_bytes {
                Err(ExtractError::TooLarge)
            } else {
                Ok(())
            }
        }
    }

    impl Extractor for OcrExtractor {
        fn handles(&self, path: &Path) -> bool {
            is_image_path(path)
        }

        fn extract_file(&self, path: &Path) -> Result<Extracted, ExtractError> {
            let len = std::fs::metadata(path)?.len();
            self.check_size(len)?;
            self.engine
                .recognize(OcrInput::Path(path), &self.languages)
                .map(output_to_extracted)
                .map_err(map_error)
        }

        fn extract_bytes(&self, bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
            self.check_size(bytes.len() as u64)?;
            self.engine
                .recognize(OcrInput::Bytes(bytes), &self.languages)
                .map(output_to_extracted)
                .map_err(map_error)
        }
    }

    fn output_to_extracted(output: OcrOutput) -> Extracted {
        Extracted {
            text: output.text,
            truncated: false,
            no_text_layer: false,
        }
    }

    fn map_error(error: OcrError) -> ExtractError {
        match error {
            OcrError::TooLarge => ExtractError::TooLarge,
            OcrError::Timeout => ExtractError::Timeout,
            OcrError::UnsupportedLanguage(lang) => {
                ExtractError::Parse(format!("ocr: unsupported language {lang}"))
            }
            OcrError::InvalidImage(message) => ExtractError::Parse(format!("ocr: {message}")),
            OcrError::Engine(message) => ExtractError::Parse(format!("ocr: {message}")),
        }
    }
}

#[cfg(feature = "ocr")]
pub use extractor::OcrExtractor;

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_output() -> OcrOutput {
        OcrOutput::new("中文截图正文 ABC", 0.93).with_bbox(OcrBBox::new(10, 20, 200, 40))
    }

    #[test]
    fn fake_engine_returns_configured_output() {
        let engine = FakeOcrEngine::returning(sample_output());
        let out = engine
            .recognize(
                OcrInput::Bytes(b"not really a png"),
                &[OcrLanguage::SimplifiedChinese],
            )
            .unwrap();
        assert_eq!(out.text, "中文截图正文 ABC");
        assert!((out.confidence - 0.93).abs() < f32::EPSILON);
        assert_eq!(out.bbox, Some(OcrBBox::new(10, 20, 200, 40)));
    }

    #[test]
    fn fake_engine_records_bytes_and_languages() {
        let engine = FakeOcrEngine::with_text("hello", 0.5);
        let langs = [OcrLanguage::English, OcrLanguage::TraditionalChinese];
        engine.recognize(OcrInput::Bytes(b"12345"), &langs).unwrap();

        assert_eq!(engine.call_count(), 1);
        assert_eq!(
            engine.calls(),
            vec![FakeCall {
                input: FakeInput::Bytes(5),
                languages: langs.to_vec(),
            }]
        );
    }

    #[test]
    fn fake_engine_records_paths() {
        let engine = FakeOcrEngine::with_text("path result", 0.8);
        let path = Path::new("/tmp/shot.png");
        engine
            .recognize(OcrInput::Path(path), &[OcrLanguage::English])
            .unwrap();
        assert_eq!(engine.calls()[0].input, FakeInput::Path(path.to_path_buf()));
    }

    #[test]
    fn fake_engine_can_inject_failure_without_reading_anything() {
        let engine = FakeOcrEngine::failing(OcrError::Engine("model missing".into()));
        let err = engine
            .recognize(OcrInput::Bytes(b"x"), &[OcrLanguage::English])
            .unwrap_err();
        assert_eq!(err, OcrError::Engine("model missing".into()));
        assert_eq!(engine.call_count(), 1, "a failed call is still recorded");
    }

    #[test]
    fn confidence_is_normalized() {
        assert_eq!(OcrOutput::new("a", 1.4).confidence, 1.0);
        assert_eq!(OcrOutput::new("a", -0.2).confidence, 0.0);
    }

    #[test]
    fn image_extensions_are_case_insensitive() {
        for name in [
            "/t/shot.png",
            "/t/shot.PNG",
            "/t/photo.JpEg",
            "/t/scan.tif",
            "/t/scan.TIFF",
            "/t/old.bmp",
            "/t/new.webp",
        ] {
            assert!(is_image_path(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn non_images_are_not_ocr_inputs() {
        for name in [
            "/t/notes.txt",
            "/t/photo.heic",
            "/t/archive.zip",
            "/t/README",
            "/t/photo", // no extension
        ] {
            assert!(!is_image_path(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn language_tags_are_stable() {
        assert_eq!(OcrLanguage::SimplifiedChinese.tag(), "zh-Hans");
        assert_eq!(OcrLanguage::TraditionalChinese.tag(), "zh-Hant");
        assert_eq!(OcrLanguage::English.tag(), "en");
    }

    #[cfg(not(feature = "ocr"))]
    #[test]
    fn feature_off_keeps_images_unsupported() {
        // The path need not exist: dispatch happens before any read, so this
        // also proves Unsupported wins over IO when no OCR branch is compiled.
        let p = Path::new("/tmp/rstxt-not-an-image.png");
        assert!(!crate::is_extractable(p));
        assert_eq!(crate::extract(p), Err(crate::ExtractError::Unsupported));
    }
}

#[cfg(all(test, feature = "ocr"))]
mod pipeline_tests {
    use super::*;
    use crate::dispatch::ExtractorRegistry;
    use crate::ExtractError;

    #[test]
    fn registering_the_branch_makes_images_extractable() {
        let engine = Arc::new(FakeOcrEngine::with_text("截图里的字", 0.91));
        let mut registry = ExtractorRegistry::new();

        // no OCR branch yet: images are unsupported, exactly as with the gate off
        assert!(!registry.is_extractable(Path::new("/t/shot.png")));

        registry.register_ocr(engine.clone(), &[OcrLanguage::SimplifiedChinese]);

        for name in ["/t/shot.png", "/t/shot.JPG", "/t/scan.tiff", "/t/x.webp"] {
            assert!(registry.is_extractable(Path::new(name)), "{name}");
        }
        // the branch is narrow: only image paths, everything else still declines
        assert!(!registry.is_extractable(Path::new("/t/report.eml")));
        assert!(!registry.is_extractable(Path::new("/t/photo.heic")));

        let out = registry
            .extract_bytes(b"pretend png", Path::new("/t/shot.png"))
            .unwrap();
        assert_eq!(out.text, "截图里的字");
        assert!(!out.truncated);
        assert_eq!(engine.call_count(), 1);
        assert_eq!(
            engine.calls()[0].languages,
            vec![OcrLanguage::SimplifiedChinese]
        );
        assert_eq!(engine.calls()[0].input, FakeInput::Bytes(11));
    }

    #[test]
    fn file_extraction_goes_through_the_engine_with_a_path() {
        let dir = std::env::temp_dir().join(format!("rstxt-ocr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("扫描.png");
        std::fs::write(&file, b"fake image bytes").unwrap();

        let engine = Arc::new(FakeOcrEngine::with_text("来自磁盘", 0.8));
        let mut registry = ExtractorRegistry::new();
        registry.register_ocr(engine.clone(), &[OcrLanguage::TraditionalChinese]);

        let out = registry.extract(&file).unwrap();
        assert_eq!(out.text, "来自磁盘");
        assert_eq!(
            engine.calls()[0].input,
            FakeInput::Path(file.clone()),
            "engines that can read from disk get the path, not a copy"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_ceiling_is_enforced_before_the_engine_runs() {
        use crate::dispatch::Extractor;

        let engine = Arc::new(FakeOcrEngine::with_text("too big", 0.8));
        let extractor =
            OcrExtractor::new(engine.clone(), &[OcrLanguage::English]).with_max_bytes(4);

        assert_eq!(
            extractor.extract_bytes(b"12345", Path::new("/t/a.png")),
            Err(ExtractError::TooLarge)
        );
        assert_eq!(
            engine.call_count(),
            0,
            "the engine must not see oversized input"
        );
    }

    #[test]
    fn engine_failures_map_onto_extract_errors() {
        let cases = [
            (OcrError::TooLarge, ExtractError::TooLarge),
            (OcrError::Timeout, ExtractError::Timeout),
            (
                OcrError::UnsupportedLanguage(OcrLanguage::English),
                ExtractError::Parse(String::new()),
            ),
            (
                OcrError::InvalidImage("bad".into()),
                ExtractError::Parse(String::new()),
            ),
            (
                OcrError::Engine("boom".into()),
                ExtractError::Parse(String::new()),
            ),
        ];
        for (ocr_error, expected) in cases {
            let engine = Arc::new(FakeOcrEngine::failing(ocr_error));
            let mut registry = ExtractorRegistry::new();
            registry.register_ocr(engine, &[]);
            let got = registry
                .extract_bytes(b"x", Path::new("/t/a.png"))
                .unwrap_err();
            assert_eq!(got, expected);
        }
    }

    #[test]
    fn default_registry_without_an_engine_keeps_images_unsupported() {
        // Feature compiled, but nothing installed an engine: the branch is
        // absent and images are skipped exactly like before the feature existed.
        assert!(!crate::is_extractable(Path::new("/t/shot.png")));
        assert_eq!(
            crate::extract(Path::new("/nonexistent/shot.png")),
            Err(ExtractError::Unsupported)
        );
    }
}
