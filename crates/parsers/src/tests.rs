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
