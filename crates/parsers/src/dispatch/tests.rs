use super::*;

/// Yields a fixed body for the listed extensions, declines everything else.
struct Mock(&'static str, &'static [&'static str]);

impl Extractor for Mock {
    fn handles(&self, path: &Path) -> bool {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        self.1.contains(&ext)
    }

    fn extract_file(&self, _path: &Path) -> Result<Extracted, ExtractError> {
        Ok(Extracted {
            text: self.0.to_string(),
            truncated: false,
            no_text_layer: false,
        })
    }

    fn extract_bytes(&self, _bytes: &[u8], _path: &Path) -> Result<Extracted, ExtractError> {
        Ok(Extracted {
            text: self.0.to_string(),
            truncated: false,
            no_text_layer: false,
        })
    }
}

#[test]
fn registration_drives_dispatch_without_touching_the_format_table() {
    let mut r = ExtractorRegistry::new();
    // `.mock` is `Category::Other`; a new format is one registration line
    r.register(Category::Other, Box::new(Mock("mocked", &["mock"])));

    let p = Path::new("/t/anything.mock");
    assert!(r.is_extractable(p));
    assert_eq!(r.extract(p).unwrap().text, "mocked");
    assert_eq!(r.extract_bytes(b"", p).unwrap().text, "mocked");
}

#[test]
fn category_mismatch_and_declined_paths_stay_unsupported() {
    let mut r = ExtractorRegistry::new();
    r.register(Category::Other, Box::new(Mock("mocked", &["mock"])));
    let other_cat = Path::new("/t/anything.xlsx");
    assert!(!r.is_extractable(other_cat));
    assert_eq!(r.extract(other_cat), Err(ExtractError::Unsupported));

    // right category (`Other`), but the extension the extractor declines
    let declined = Path::new("/t/photo.png");
    assert_eq!(category_for_path(declined), Category::Other);
    assert!(!r.is_extractable(declined));
    assert_eq!(r.extract(declined), Err(ExtractError::Unsupported));
    // and an empty registry routes nothing at all
    let empty = ExtractorRegistry::new();
    assert!(!empty.is_extractable(Path::new("/t/notes.txt")));
    assert_eq!(
        empty.extract(Path::new("/t/a.pdf")),
        Err(ExtractError::Unsupported)
    );
}

#[test]
fn first_matching_registration_wins() {
    struct Fallback;
    impl Extractor for Fallback {
        fn extract_file(&self, _p: &Path) -> Result<Extracted, ExtractError> {
            Ok(Extracted {
                text: "fallback".into(),
                truncated: false,
                no_text_layer: false,
            })
        }
        fn extract_bytes(&self, _b: &[u8], _p: &Path) -> Result<Extracted, ExtractError> {
            Ok(Extracted {
                text: "fallback".into(),
                truncated: false,
                no_text_layer: false,
            })
        }
    }

    let mut r = ExtractorRegistry::new();
    r.register(Category::Sheet, Box::new(Mock("mocked", &["csv"])))
        .register(Category::Sheet, Box::new(Fallback));

    // `csv` is claimed by the first registration…
    assert_eq!(r.extract(Path::new("/t/x.csv")).unwrap().text, "mocked");
    assert_eq!(
        r.extract_bytes(b"", Path::new("/t/x.csv")).unwrap().text,
        "mocked"
    );
    // …and everything else in the category falls through to the next, which
    // is how the real Sheet category routes csv → decode, xlsx → calamine.
    assert_eq!(r.extract(Path::new("/t/x.xlsx")).unwrap().text, "fallback");
}

#[test]
fn unsupported_paths_are_never_opened() {
    // The file does not exist: Unsupported must win over Io, because
    // dispatch happens before any filesystem access.
    let r = default_registry();
    for p in [
        "/nonexistent/photo.png",
        "/nonexistent/report.eml",
        "/nonexistent/book.ods",
        "/nonexistent/legacy.odt",
        "/nonexistent/archive.zip",
    ] {
        let path = Path::new(p);
        assert!(!r.is_extractable(path), "{p} must not be extractable");
        assert_eq!(r.extract(path), Err(ExtractError::Unsupported), "{p}");
    }
}

fn office_fixture(rel: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/corpus/office")
        .join(rel)
}

/// #128: `.wps`/`.et` are container aliases — same extractors, no new code
/// path. `.wps` rides `LegacyWordExtractor` (`is_doc`), `.et` rides
/// `WorkbookExtractor` (`sheet::is_workbook`).
#[test]
fn wps_and_et_aliases_extract_through_the_default_registry() {
    let r = default_registry();
    for p in ["/t/report.wps", "/t/REPORT.WPS", "/t/book.et", "/t/BOOK.ET"] {
        assert!(r.is_extractable(Path::new(p)), "{p} must be extractable");
    }

    let word = r
        .extract(&office_fixture("doc/cjk.wps"))
        .expect(".wps must extract as a Word 97 document");
    assert!(
        word.text.contains("对拍") && word.text.contains("rsTxtSearcher"),
        "expected the doc body, got {:?}",
        word.text
    );

    let sheet = r
        .extract(&office_fixture("xls/cjk.et"))
        .expect(".et must extract as a BIFF8 workbook");
    assert!(
        sheet.text.contains("行首锚点"),
        "expected the sheet body, got {:?}",
        sheet.text
    );
}

/// Neither CFB nor ZIP (old Kingsoft-private layout) must stay a visible
/// Parse failure, never Unsupported — the scanner reports it, nothing is
/// silently skipped. Container sniffing itself belongs to #127.
#[test]
fn non_cfb_wps_and_et_stay_parse_failures() {
    let r = default_registry();
    let garbage = std::fs::read(office_fixture("doc/garbage.doc")).unwrap();
    let err = r
        .extract_bytes(&garbage, Path::new("/t/legacy.wps"))
        .unwrap_err();
    assert!(
        matches!(err, ExtractError::Parse(_)),
        "expected Parse for a non-CFB .wps, got {err:?}"
    );

    let err = r
        .extract_bytes(b"not a workbook at all", Path::new("/t/legacy.et"))
        .unwrap_err();
    assert!(
        matches!(err, ExtractError::Parse(_)),
        "expected Parse for a non-CFB .et, got {err:?}"
    );
}
