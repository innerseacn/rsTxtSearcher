use super::*;
use crate::excel_verdict::{Gate, MeasurementRecord, SheetKind};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/corpus/office")
        .join(name)
}

#[test]
fn is_workbook_accepts_the_wps_et_alias_only() {
    for ok in ["xls/a.et", "xls/A.ET", "xls/a.xls", "xls/a.XLS", "xls/a.xlsx"] {
        assert!(is_workbook(Path::new(ok)), "{ok} must be a workbook");
    }
    // `ett` (a different WPS extension) and look-alikes stay out (#128).
    for no in ["xls/a.ett", "xls/a.etx", "xls/a.et.", "xls/a"] {
        assert!(!is_workbook(Path::new(no)), "{no} must not be a workbook");
    }
}

#[test]
fn et_alias_extracts_through_the_xls_path() {
    let path = fixture("xls/cjk.et");
    let from_file = extract_sheet_file(&path).expect("cjk.et must extract as an xls");
    assert!(!from_file.truncated);
    assert!(
        from_file.text.contains("行首锚点") && from_file.text.contains("次行锚点"),
        "CJK cells must survive the alias path, got {:?}",
        from_file.text
    );

    let bytes = std::fs::read(&path).unwrap();
    let from_bytes = extract_sheet_bytes(&bytes, &path).expect("in-memory et must extract");
    assert_eq!(from_bytes.text, from_file.text, "file and byte paths agree");
}

// -- xlsx --

#[test]
fn xlsx_cjk_rows_contain_expected_substrings() {
    let out =
        extract_xlsx_file(&fixture("xlsx/cjk_rows10.xlsx")).expect("fixture must extract");
    for expected in [
        "员工",
        "编号",
        "姓名",
        "部门",
        "备注",
        "张伟",
        "李娜",
        "王芳",
        "刘洋",
        "陈静",
        "工程部",
        "检索组",
        "法务部",
        "财务部",
        "人事部",
        "负责索引分片",
        "负责行级布尔",
        "合同归档",
        "季度报表",
        "员工名册",
    ] {
        assert!(
            out.text.contains(expected),
            "missing {expected:?} in {:?}",
            out.text
        );
    }
    assert!(!out.truncated);
}

#[test]
fn xlsx_timeout_returns_error() {
    let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
    let err = extract_xlsx_within(&bytes, SHEET_MAX_EXTRACTED_CHARS, Duration::ZERO)
        .expect_err("zero timeout must fire");
    assert_eq!(err, ExtractError::Timeout);
}

#[test]
fn xlsx_over_file_ceiling_is_declined_without_reading() {
    let err = extract_xlsx_file_within(
        &fixture("xlsx/cjk_rows10.xlsx"),
        16,
        SHEET_MAX_EXTRACTED_CHARS,
        SHEET_TIMEOUT,
    )
    .unwrap_err();
    assert_eq!(err, ExtractError::TooLarge);
}

#[test]
fn xlsx_past_char_ceiling_fails() {
    let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
    let err = extract_xlsx_within(&bytes, 1, SHEET_TIMEOUT)
        .expect_err("one char ceiling must decline");
    assert_eq!(err, ExtractError::TooLarge);
}

#[test]
fn corrupt_xlsx_reports_parse_failure() {
    let err = extract_xlsx_within(
        b"not an xlsx at all",
        SHEET_MAX_EXTRACTED_CHARS,
        SHEET_TIMEOUT,
    )
    .unwrap_err();
    assert!(
        matches!(err, ExtractError::Parse(_)),
        "expected Parse, got {err:?}"
    );
}

// -- encrypted workbooks (#129) --

#[test]
fn biff8_filepass_workbook_is_encrypted_not_a_parse_failure() {
    // The container verdict must fire before calamine runs: a real
    // FILEPASS is a sound workbook, so 解析失败 would be a lie.
    let path = fixture("xls/encrypted.xls");
    let bytes = std::fs::read(&path).unwrap();
    let err = extract_sheet_bytes(&bytes, &path).unwrap_err();
    assert_eq!(err, ExtractError::Encrypted);
    // the file path agrees, and the parser-level backstop never gets to
    // override it (XlsError::Password would surface as the same variant)
    assert_eq!(extract_sheet_file(&path).unwrap_err(), ExtractError::Encrypted);
}

#[test]
fn encrypted_ooxml_workbook_is_encrypted_even_though_the_sniff_calls_it_biff() {
    // An encrypted .xlsx is a CFB with EncryptionInfo/EncryptedPackage and
    // no Workbook stream, so the #127 sniff routes it to the BIFF reader.
    // The container gate must catch it before routing — otherwise this
    // comes back as Parse("not a workbook").
    let path = fixture("xlsx/encrypted.xlsx");
    let bytes = std::fs::read(&path).unwrap();
    let err = extract_sheet_bytes(&bytes, &path).unwrap_err();
    assert_eq!(err, ExtractError::Encrypted);
    assert_eq!(extract_sheet_file(&path).unwrap_err(), ExtractError::Encrypted);
}

// -- encrypted workbooks unlocked with a password (#130) --

/// Encrypt the `Workbook` stream of the plain fixture in-test, wrap it in
/// a CFB, and run the whole sheet path on it — the same journey a real
/// Office-encrypted .xls takes through the scanner's extract call.
#[test]
fn encrypted_biff_xls_unlocks_with_the_right_password() {
    use crate::crypto::sample_builders;

    let plain = std::fs::read(fixture("xls/cjk_small.xls")).unwrap();
    let expected = extract_sheet_file(&fixture("xls/cjk_small.xls")).unwrap();

    for cryptoapi in [None, Some(40u32), Some(128)] {
        let salt: [u8; 16] =
            core::array::from_fn(|i| (i as u8).wrapping_mul(31).wrapping_add(9));
        let plain_stream = {
            let mut comp =
                cfb::CompoundFile::open(std::io::Cursor::new(&plain[..])).unwrap();
            let mut stream = Vec::new();
            comp.open_stream("Workbook").unwrap().read_to_end(&mut stream).unwrap();
            stream
        };
        let (encrypted, _fp, _adjusted) =
            sample_builders::build_encrypted_xls(&plain_stream, "pw123", &salt, cryptoapi);
        // without a password: the #129 Encrypted verdict
        let path = std::path::Path::new("/t/locked.xls");
        assert_eq!(
            extract_sheet_bytes(&encrypted, path),
            Err(ExtractError::Encrypted),
            "no password must stay encrypted"
        );
        // wrong password: the #130 dedicated variant
        assert_eq!(
            extract_sheet_bytes_with_password(&encrypted, path, Some("bad pw")),
            Err(ExtractError::WrongPassword),
        );
        // right password: identical text to the plain fixture
        let out = extract_sheet_bytes_with_password(&encrypted, path, Some("pw123"))
            .unwrap_or_else(|e| panic!("unlock failed for {cryptoapi:?}: {e}"));
        assert_eq!(out.text, expected.text, "{cryptoapi:?}: same text as plain");
        assert!(!out.truncated);
    }
}

/// An OOXML-encrypted .xlsx (Agile) unlocks through the same entry point;
/// the decrypted zip carries the fixture's rows.
#[test]
fn encrypted_ooxml_xlsx_unlocks_with_the_right_password() {
    use crate::crypto::sample_builders;

    let zip = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
    let expected = extract_sheet_file(&fixture("xlsx/cjk_rows10.xlsx")).unwrap();
    let encrypted = sample_builders::build_encrypted_ooxml_agile(&zip, "pw123", 20, 20);

    let path = std::path::Path::new("/t/locked.xlsx");
    assert_eq!(extract_sheet_bytes(&encrypted, path), Err(ExtractError::Encrypted));
    assert_eq!(
        extract_sheet_bytes_with_password(&encrypted, path, Some("nope")),
        Err(ExtractError::WrongPassword)
    );
    let out = extract_sheet_bytes_with_password(&encrypted, path, Some("pw123"))
        .expect("agile unlock");
    assert_eq!(out.text, expected.text, "same text as the plain workbook");
}

/// #149: the KDF runs at a cost the file chooses, so admission must sit
/// inside the budget. 500 000 is under the cap but 5× Word's default, so
/// the derivation outlasts a 100 ms budget in a release build too.
/// Before the fix the caller paid that cost before the worker (and the
/// budget) ever started.
#[test]
fn encrypted_workbook_decryption_runs_inside_the_budget() {
    use crate::crypto::sample_builders;

    let zip = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
    let encrypted =
        sample_builders::build_encrypted_ooxml_agile(&zip, "pw123", 500_000, 500_000);
    let err = extract_workbook(
        &encrypted,
        SheetFormat::Xlsx,
        SHEET_MAX_EXTRACTED_CHARS,
        Duration::from_millis(100),
        Some("pw123"),
    )
    .unwrap_err();
    assert_eq!(
        err,
        ExtractError::Timeout,
        "decryption must be abandoned together with the parse (#149)"
    );
}

#[test]
fn zero_budget_returns_timeout() {
    // #117's degenerate case, now that the worker also decrypts: an
    // already-expired budget must not start a thread it can never report.
    let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
    let err = extract_workbook(
        &bytes,
        SheetFormat::Xlsx,
        SHEET_MAX_EXTRACTED_CHARS,
        Duration::ZERO,
        None,
    )
    .unwrap_err();
    assert_eq!(err, ExtractError::Timeout);
}

#[test]
fn a_length_zero_filepass_record_does_not_count_as_encryption() {
    // MS-XLS says FILEPASS length 0 means "no password"; a workbook that
    // merely carries the record shape must still extract.
    let path = fixture("xls/cjk_small.xls");
    assert!(
        extract_sheet_file(&path).is_ok(),
        "an honest workbook stays extractable"
    );
}

// -- xls --

#[test]
fn xls_65536_rows_contain_anchor_substrings() {
    let out = extract_xls_file(&fixture("xls/rows_65536.xls")).expect("fixture must extract");
    for (row, expected) in [
        (1, "行首锚点"),
        (2, "次行锚点"),
        (32768, "中段锚点"),
        (65536, "行尾锚点"),
    ] {
        assert!(
            out.text.contains(expected),
            "missing row {row} anchor {expected:?} in {:?}",
            out.text
        );
    }
    assert!(!out.truncated);
    // The #87 refactor dropped the xls row newline (the xlsx twin kept
    // it), merging the whole sheet into one indexed line. This pins the
    // fix: anchors two rows apart must land on two lines — the table
    // preview's snapshot fallback splits exactly these lines into a grid.
    let lines: Vec<&str> = out.text.lines().collect();
    let first = lines
        .iter()
        .position(|l| l.contains("行首锚点"))
        .expect("row 1 anchor must be findable");
    let second = lines
        .iter()
        .position(|l| l.contains("次行锚点"))
        .expect("row 2 anchor must be findable");
    assert_eq!(second, first + 1, "xls rows must stay newline-separated");
}

#[test]
fn xls_timeout_returns_error() {
    let bytes = std::fs::read(fixture("xls/rows_65536.xls")).unwrap();
    let err = extract_xls_within(&bytes, SHEET_MAX_EXTRACTED_CHARS, Duration::ZERO)
        .expect_err("zero timeout must fire");
    assert_eq!(err, ExtractError::Timeout);
}

#[test]
fn xls_over_file_ceiling_is_declined_without_reading() {
    let err = extract_xls_file_within(
        &fixture("xls/rows_65536.xls"),
        16,
        SHEET_MAX_EXTRACTED_CHARS,
        SHEET_TIMEOUT,
    )
    .unwrap_err();
    assert_eq!(err, ExtractError::TooLarge);
}

#[test]
fn xls_past_char_ceiling_fails() {
    let bytes = std::fs::read(fixture("xls/rows_65536.xls")).unwrap();
    let err = extract_xls_within(&bytes, 1, SHEET_TIMEOUT)
        .expect_err("one char ceiling must decline");
    assert_eq!(err, ExtractError::TooLarge);
}

#[test]
fn corrupt_xls_reports_parse_failure() {
    let err = extract_xls_within(
        b"not an xls at all",
        SHEET_MAX_EXTRACTED_CHARS,
        SHEET_TIMEOUT,
    )
    .unwrap_err();
    assert!(
        matches!(err, ExtractError::Parse(_)),
        "expected Parse, got {err:?}"
    );
}

// ---- container sniff fallback (#127) ---------------------------------

#[test]
fn liar_xlsx_extension_is_read_as_biff8() {
    // A CFB/BIFF8 workbook saved as `.xlsx`: dispatch routes by extension,
    // the container magic then swaps in the xls parser.
    let out = extract_sheet_file(&fixture("xls/liar_xls.xlsx")).expect("fallback must extract");
    for expected in ["行首锚点", "次行锚点"] {
        assert!(
            out.text.contains(expected),
            "missing {expected:?} in {:?}",
            out.text
        );
    }
    assert!(!out.truncated);
}

#[test]
fn xls_channel_reads_a_zip_workbook() {
    // The mirror direction, no fixture needed: xlsx bytes handed to the
    // declared-xls entry point take the OOXML parser.
    let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
    let out = extract_xls_within(&bytes, SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT)
        .expect("zip → xlsx fallback must extract");
    assert!(out.text.contains("张伟"), "{:?}", out.text);
}

#[test]
fn sheet_magic_mismatch_names_declared_and_actual_container() {
    let err = extract_xlsx_within(
        b"not an xlsx at all",
        SHEET_MAX_EXTRACTED_CHARS,
        SHEET_TIMEOUT,
    )
    .unwrap_err();
    let ExtractError::Parse(msg) = err else {
        panic!("expected Parse, got {err:?}")
    };
    assert!(msg.contains("declared an xlsx workbook"), "{msg}");
    assert!(msg.contains("actual magic 6E 6F 74"), "{msg}");
}

// -- row windows for the table preview (#90) --

#[test]
fn xlsx_window_skips_the_head_and_probes_the_tail() {
    let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();

    let head = xlsx_rows_window(&bytes, 0, 1, SHEET_TIMEOUT).expect("window");
    assert_eq!(head.rows.len(), 1);
    assert_eq!(
        head.rows[0].iter().map(String::as_str).collect::<Vec<_>>(),
        ["编号", "姓名", "部门", "备注"]
    );
    assert_eq!(head.next_row, Some(1), "one probe row past the window");

    let w = xlsx_rows_window(&bytes, 1, 2, SHEET_TIMEOUT).expect("window");
    assert_eq!(w.rows.len(), 2);
    assert_eq!(w.rows[0][0], "1");
    assert_eq!(w.rows[0][1], "张伟", "0-based row 1 is the first data row");
    assert_eq!(w.next_row, Some(3));

    let whole = xlsx_rows_window(&bytes, 0, 1_000, SHEET_TIMEOUT).expect("window");
    assert_eq!(whole.rows.len(), 11, "header + 10 data rows");
    assert_eq!(whole.next_row, None);

    let past = xlsx_rows_window(&bytes, 99, 4, SHEET_TIMEOUT).expect("window");
    assert!(past.rows.is_empty() && past.next_row.is_none());
}

#[test]
fn xlsx_window_times_out_instead_of_stalling_the_caller() {
    let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
    let err = xlsx_rows_window(&bytes, 0, 2, Duration::ZERO).expect_err("zero timeout fires");
    assert_eq!(err, ExtractError::Timeout);
}

#[test]
fn xls_window_reads_a_middle_slice_without_materializing_the_head() {
    let bytes = std::fs::read(fixture("xls/rows_65536.xls")).unwrap();

    let w = xls_rows_window(&bytes, 32_767, 2, SHEET_TIMEOUT).expect("window");
    assert_eq!(w.rows.len(), 2);
    assert_eq!(
        w.rows[0].iter().map(String::as_str).collect::<Vec<_>>(),
        ["32768", "中段锚点"],
        "1-based row 32768 is the middle anchor"
    );
    assert_eq!(w.next_row, Some(32_769));

    let tail = xls_rows_window(&bytes, 65_535, 2, SHEET_TIMEOUT).expect("window");
    assert_eq!(
        tail.rows[0].iter().map(String::as_str).collect::<Vec<_>>(),
        ["65536", "行尾锚点"]
    );
    assert_eq!(tail.next_row, None);
}


#[test]
fn workbook_rows_all_matches_window_and_enforces_budget() {
    let bytes = std::fs::read(fixture("xlsx/cjk_rows10.xlsx")).unwrap();
    let all = workbook_rows_all(&bytes, "xlsx", SHEET_TIMEOUT, 100, 1024 * 1024)
        .expect("full grid");
    assert_eq!(all.len(), 11);
    assert_eq!(all[0], ["编号", "姓名", "部门", "备注"]);
    assert_eq!(all[1][1], "张伟");
    let win = xlsx_rows_window(&bytes, 3, 2, SHEET_TIMEOUT).expect("window");
    assert_eq!(&all[3..5], &win.rows[..]);

    assert_eq!(
        workbook_rows_all(&bytes, "xlsx", SHEET_TIMEOUT, 5, 1024 * 1024),
        Err(ExtractError::TooLarge),
        "row budget"
    );
    assert_eq!(
        workbook_rows_all(&bytes, "xlsx", SHEET_TIMEOUT, 100, 10),
        Err(ExtractError::TooLarge),
        "byte budget"
    );
}

#[test]
fn workbook_rows_all_xls_and_timeout_cancel() {
    let bytes = std::fs::read(fixture("xls/rows_65536.xls")).unwrap();
    let all = workbook_rows_all(&bytes, "xls", SHEET_TIMEOUT, 70_000, 256 * 1024 * 1024)
        .expect("full xls grid");
    assert_eq!(all.len(), 65_536);
    assert_eq!(all[32_767][0], "32768");
    assert_eq!(all[65_535][0], "65536");
    assert_eq!(
        workbook_rows_all(&bytes, "xls", Duration::ZERO, 70_000, 256 * 1024 * 1024),
        Err(ExtractError::Timeout)
    );
    // A tiny real deadline that actually cancels the worker, followed by a
    // normal request: the per-call cancel flag must not poison later parses.
    assert_eq!(
        workbook_rows_all(&bytes, "xls", Duration::from_millis(1), 70_000, 256 * 1024 * 1024),
        Err(ExtractError::Timeout)
    );
    let after = workbook_rows_all(&bytes, "xls", SHEET_TIMEOUT, 70_000, 256 * 1024 * 1024)
        .expect("a subsequent request succeeds after a timeout");
    assert_eq!(after.len(), 65_536);
    assert_eq!(after[65_535][0], "65536");
}

#[test]
fn workbook_rows_all_dispatches_via_declared_sheet() {
    let bytes = std::fs::read(fixture("xls/cjk.et")).unwrap();
    let xls = workbook_rows_all(&bytes, "xls", SHEET_TIMEOUT, 70_000, 256 * 1024 * 1024)
        .expect("xls bytes parse as xls");
    let et = workbook_rows_all(&bytes, "et", SHEET_TIMEOUT, 70_000, 256 * 1024 * 1024)
        .expect(".et follows the single declared-sheet mapping");
    assert_eq!(et, xls);
    assert!(!et.is_empty());
    assert_eq!(
        workbook_rows_all(&bytes, "ods", SHEET_TIMEOUT, 70_000, 256 * 1024 * 1024),
        Err(ExtractError::Unsupported),
        "ods is a sheet category with no binary workbook parser"
    );
}

// -- million-row stress (ignored: needs generator) --
// -- empty-cell column alignment (#87) --

#[test]
fn xls_empty_cells_keep_their_columns() {
    // The exact map+join the xls extraction loop runs: `Data::Empty`
    // renders as "", so the empty cell becomes a placeholder column
    // instead of shifting the rest of the row left.
    let row = [
        calamine::Data::Int(1),
        calamine::Data::Empty,
        calamine::Data::String("李四".into()),
    ];
    let line = xls_row_line(&row);
    assert_eq!(line, "1\t\t李四");
    assert_eq!(
        line.split('\t').count(),
        3,
        "column count must equal the row width"
    );
}

#[test]
fn xlsx_row_line_keeps_trailing_empty_columns() {
    let row = [
        calamine::DataRef::Int(3),
        calamine::DataRef::Empty,
        calamine::DataRef::Empty,
    ];
    assert_eq!(xlsx_row_line(&row), "3\t\t", "trailing placeholders stay");
}

/// Minimal xlsx assembled in memory (same part layout the fixture
/// generator emits): row 2 misses column C (trailing gap), row 3 misses
/// column B (interior gap), row 4 stops after column A. No bytes under
/// `fixtures/corpus/office/` are touched (#87).
fn make_gappy_xlsx() -> Vec<u8> {
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};

    let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default();

    w.start_file("[Content_Types].xml", opts).unwrap();
    w.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n\
          <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n\
          <Default Extension=\"xml\" ContentType=\"application/xml\"/>\n\
          <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\n\
          <Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet+xml\"/>\n\
          </Types>\n",
    )
    .unwrap();

    w.start_file("_rels/.rels", opts).unwrap();
    w.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n\
          <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\n\
          </Relationships>\n",
    )
    .unwrap();

    w.start_file("xl/workbook.xml", opts).unwrap();
    w.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\n\
          <sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>\n",
    )
    .unwrap();

    w.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
    w.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n\
          <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/>\n\
          </Relationships>\n",
    )
    .unwrap();

    let sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<dimension ref="A1:C4"/><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>编号</t></is></c><c r="B1" t="inlineStr"><is><t>姓名</t></is></c><c r="C1" t="inlineStr"><is><t>备注</t></is></c></row>
<row r="2"><c r="A2"><v>1</v></c><c r="B2" t="inlineStr"><is><t>张三</t></is></c></row>
<row r="3"><c r="A3"><v>2</v></c><c r="C3" t="inlineStr"><is><t>李四</t></is></c></row>
<row r="4"><c r="A4"><v>3</v></c></row>
</sheetData></worksheet>
"#;
    w.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
    w.write_all(sheet.as_bytes()).unwrap();
    w.finish().unwrap().into_inner()
}

#[test]
fn xlsx_empty_cells_keep_their_columns_end_to_end() {
    let out = extract_xlsx_within(&make_gappy_xlsx(), SHEET_MAX_EXTRACTED_CHARS, SHEET_TIMEOUT)
        .expect("gappy xlsx must extract");
    let lines: Vec<&str> = out.text.lines().collect();
    assert_eq!(
        lines,
        vec![
            "编号\t姓名\t备注",
            "1\t张三\t",
            "2\t\t李四",
            "3\t\t",
        ],
        "every line must keep the sheet's three columns (#87)"
    );
    assert!(out.text.contains("李四"), "CJK must stay readable");
    assert!(!out.truncated);
}


/// Report one stress round as a single machine-readable line. A gate hit
/// is a measurement (#271/#300), not a test failure: the runner reads the
/// `gate=` token to learn which gate bit first. The harness pre-clears the
/// file gate, so `TooLarge` here means the char gate.
fn report_stress_round(
    kind: SheetKind,
    path: &str,
    bytes: u64,
    started: std::time::Instant,
    result: Result<Extracted, ExtractError>,
) -> Result<Extracted, ExtractError> {
    let elapsed_ms = started.elapsed().as_millis();
    let (chars, gate) = match &result {
        Ok(out) => (out.text.chars().count(), Gate::None),
        Err(ExtractError::TooLarge) => (0, Gate::Chars),
        Err(ExtractError::Timeout) => (0, Gate::Timeout),
        Err(_) => (0, Gate::Parse),
    };
    // #309: one JSON line in the SHARED record shape. The PowerShell
    // adapter adds round + peak_mib (both serde-defaulted) and never
    // scrapes key=value tokens out of stdout.
    let rec = MeasurementRecord {
        kind,
        bytes,
        chars: chars as u64,
        elapsed_ms: elapsed_ms as u64,
        gate,
        round: 0,
        peak_mib: 0.0,
        path: path.to_string(),
    };
    println!(
        "[sheet-stress] {}",
        serde_json::to_string(&rec).expect("serialize shared measurement record")
    );
    result
}

#[test]
#[ignore = "needs a generated large xlsx; see docs/benchmarks/excel-limit-271.md"]
fn stress_xlsx_completes_within_timeout() {
    let path = std::env::var("RSTXT_STRESS_XLSX")
        .expect("RSTXT_STRESS_XLSX must point at a generated large xlsx");
    let bytes = std::fs::metadata(&path).expect("stat stress xlsx").len();
    let started = std::time::Instant::now();
    let result = extract_xlsx_file(std::path::Path::new(&path));
    match report_stress_round(SheetKind::Xlsx, &path, bytes, started, result) {
        Ok(out) => {
            assert!(out.text.lines().count() > 0, "expected extracted content");
            assert!(!out.truncated);
        }
        Err(err) => assert!(
            matches!(err, ExtractError::TooLarge | ExtractError::Timeout),
            "stress xlsx must only fail at a gate, got {err:?}"
        ),
    }
}

#[test]
#[ignore = "needs a generated large xls; see docs/benchmarks/excel-limit-271.md"]
fn stress_xls_completes_within_timeout() {
    let path = std::env::var("RSTXT_STRESS_XLS")
        .expect("RSTXT_STRESS_XLS must point at a generated large xls");
    let bytes = std::fs::metadata(&path).expect("stat stress xls").len();
    let started = std::time::Instant::now();
    let result = extract_xls_file(std::path::Path::new(&path));
    match report_stress_round(SheetKind::Xls, &path, bytes, started, result) {
        Ok(out) => {
            assert!(out.text.lines().count() > 0, "expected extracted content");
            assert!(!out.truncated);
        }
        Err(err) => assert!(
            matches!(err, ExtractError::TooLarge | ExtractError::Timeout),
            "stress xls must only fail at a gate, got {err:?}"
        ),
    }
}

// ---- gate defaults + sparse boundary (xlsx / xls / et share one gate) --

#[test]
fn sheet_default_gates_follow_windows_release_measurements() {
    // #271/#300 Windows 11 release measurements: xlsx stays at 50 MiB;
    // xls/et admit up to 100 MiB (50.07M chars / 0.73s / 690 MiB peak);
    // chars 60M because even a 50 MiB xlsx produces 43.86M chars.
    assert_eq!(SHEET_MAX_FILE_BYTES, 50 * 1024 * 1024);
    assert_eq!(SHEET_MAX_XLS_FILE_BYTES, 100 * 1024 * 1024);
    assert_eq!(SHEET_MAX_EXTRACTED_CHARS, 60_000_000);
    assert_eq!(SHEET_TIMEOUT, Duration::from_secs(120));
    let limits = SheetLimits::resolve(None, None, None);
    assert_eq!(limits.max_file_bytes_for(SheetFormat::Xlsx), 52_428_800);
    assert_eq!(limits.max_file_bytes_for(SheetFormat::Xls), 104_857_600);
}

#[test]
fn sheet_limits_env_overrides_and_invalid_values() {
    let limits = SheetLimits::resolve(Some(200 * 1024 * 1024), Some(60_000_000), Some(300));
    assert_eq!(limits.max_file_bytes, 209_715_200);
    assert_eq!(limits.max_xls_file_bytes, 209_715_200);
    assert_eq!(limits.max_extracted_chars, 60_000_000);
    assert_eq!(limits.timeout, Duration::from_secs(300));
    // Non-positive values fall back; a gate can never be disabled by env.
    let fallback = SheetLimits::resolve(Some(0), None, None);
    assert_eq!(fallback.max_file_bytes, SHEET_MAX_FILE_BYTES);
    assert_eq!(fallback.max_xls_file_bytes, SHEET_MAX_XLS_FILE_BYTES);
    assert_eq!(
        SheetLimits::resolve(None, Some(0), None).max_extracted_chars,
        SHEET_MAX_EXTRACTED_CHARS
    );
    assert_eq!(
        SheetLimits::resolve(None, None, Some(0)).timeout,
        SHEET_TIMEOUT
    );
}

/// `.et` is dispatched as `SheetFormat::Xls`, so it shares the xls byte
/// gate while `.xlsx` keeps its own. Sparse files pin each format's exact
/// boundary without
/// materializing hundreds of MiB of fixture bytes. The at-limit files are
/// deliberately all zeros — this proves the *size gate* admits exactly the
/// resolved limit and rejects limit + 1; indexing a real padded workbook is
/// a Windows release stress item, not something a zero file can show.
#[test]
fn sheet_file_size_gate_boundary_is_per_format() {
    let limits = SheetLimits::from_env();
    let dir = std::env::temp_dir().join(format!("rstxt-sheet-limit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create the temp size-gate dir");

    for name in ["boundary.xlsx", "boundary.xls", "boundary.et"] {
        let path = dir.join(name);
        let expected = if name.ends_with(".xlsx") {
            SheetFormat::Xlsx
        } else {
            SheetFormat::Xls
        };
        let limit = limits.max_file_bytes_for(expected);

        let f = std::fs::File::create(&path).expect("create sparse file");
        f.set_len(limit + 1).expect("set sparse length");
        drop(f);
        assert_eq!(
            extract_sheet_file(&path).unwrap_err(),
            ExtractError::TooLarge,
            "{name} at byte limit + 1 must be declined"
        );

        let f = std::fs::File::create(&path).expect("truncate sparse file");
        f.set_len(limit).expect("set sparse length");
        drop(f);
        let result = extract_sheet_file(&path);
        assert!(
            !matches!(result, Err(ExtractError::TooLarge)),
            "{name} at exactly the byte limit must pass the size gate, got {result:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
