//! #63: csv/tsv extraction + GBK decode, at the extraction layer.
//!
//! Companion to `crates/service/tests/csv_tsv_indexing.rs`, which proves the
//! same behaviour end to end (scan -> index -> search). This file pins the
//! layer that can regress on its own: that csv/tsv ride the *text* decode path
//! (so a GBK workbook decodes exactly like a GBK `.txt`), that binary workbooks
//! still take calamine, and that an extension-less plain file has no
//! extraction path at all (`other`).
//!
//! Bytes are embedded rather than generated so the decode expectation cannot
//! drift with a fixture regenerator; `GBK_CSV_BYTES` is a GBK (GB18030) table
//! whose UTF-8 form is `GBK_CSV_TEXT`.

use std::path::{Path, PathBuf};

use rstxt_core::category::{category_for_path, Category};
use rstxt_parsers::{extract, extract_bytes, is_extractable, ExtractError};

/// The same table as `GBK_CSV_TEXT`, encoded in GBK.
const GBK_CSV_BYTES: &[u8] = &[
    0xB1, 0xE0, 0xBA, 0xC5, 0x2C, 0xC6, 0xB7, 0xC3, 0xFB, 0x2C, 0xC5, 0xFA, 0xB4, 0xCE, 0x2C, 0xD6,
    0xCA, 0xBC, 0xEC, 0xBD, 0xE1, 0xC2, 0xDB, 0x0A, 0x47, 0x57, 0x2D, 0x39, 0x30, 0x30, 0x31, 0x2C,
    0xC7, 0xE0, 0xBB, 0xA8, 0xB4, 0xC9, 0xC6, 0xBF, 0x2C, 0xB5, 0xDA, 0xC6, 0xDF, 0xC5, 0xFA, 0x2C,
    0xBA, 0xCF, 0xB8, 0xF1, 0xCE, 0xDE, 0xC1, 0xD1, 0x0A, 0x47, 0x57, 0x2D, 0x39, 0x30, 0x30, 0x32,
    0x2C, 0xD7, 0xCF, 0xC9, 0xB0, 0xB2, 0xE8, 0xBA, 0xF8, 0x2C, 0xB5, 0xDA, 0xC8, 0xFD, 0xC5, 0xFA,
    0x2C, 0xD3, 0xD4, 0xC3, 0xE6, 0xC7, 0xE1, 0xCE, 0xA2, 0xBF, 0xC4, 0xC5, 0xF6, 0x0A, 0x47, 0x57,
    0x2D, 0x39, 0x30, 0x30, 0x33, 0x2C, 0xD6, 0xF1, 0xB1, 0xE0, 0xB5, 0xC6, 0xC1, 0xFD, 0x2C, 0xB5,
    0xDA, 0xCA, 0xAE, 0xD2, 0xBB, 0xC5, 0xFA, 0x2C, 0xBA, 0xCF, 0xB8, 0xF1, 0x0A,
];

const GBK_CSV_TEXT: &str = "编号,品名,批次,质检结论\n\
GW-9001,青花瓷瓶,第七批,合格无裂\n\
GW-9002,紫砂茶壶,第三批,釉面轻微磕碰\n\
GW-9003,竹编灯笼,第十一批,合格\n";

/// Scratch directory for one test, removed on drop of the guard.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "rstxt-parsers-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn office_fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/corpus/office")
        .join(rel)
}

/// A `.csv` is line-oriented text: the body must survive verbatim, exactly as a
/// `.txt` with the same bytes would, and no truncation flag may appear.
#[test]
fn csv_utf8_body_survives_extraction_verbatim() {
    let text = "编号,负责人,状态\nPR-4401,周敏,已归档\nPR-4402,钱雷,待复核\n";
    let out = extract_bytes(text.as_bytes(), Path::new("/t/a.csv")).unwrap();
    assert_eq!(out.text, text, "csv body must survive verbatim");
    assert!(!out.truncated);

    // Case-insensitive extension match, as with every other format.
    let out = extract_bytes(text.as_bytes(), Path::new("/t/a.CSV")).unwrap();
    assert_eq!(out.text, text);
}

/// The GBK case from the manual checklist: a legacy-encoded csv must decode to
/// real Chinese through the same pipeline `.txt` uses — no U+FFFD, no
/// re-encoded garbage. If a wrong legacy codec were guessed the expected
/// product names simply would not appear, so this asserts both halves.
#[test]
fn gbk_csv_decodes_to_chinese_without_mojibake() {
    let out = extract_bytes(GBK_CSV_BYTES, Path::new("/t/b.csv")).unwrap();

    assert_eq!(out.text, GBK_CSV_TEXT, "GBK csv must decode exactly");
    assert!(!out.truncated);
    assert!(
        !out.text.contains('\u{FFFD}'),
        "GBK decode must not leave replacement chars: {:?}",
        out.text
    );
    for expected in ["青花瓷瓶", "紫砂茶壶", "竹编灯笼", "釉面轻微磕碰", "GW-9001"] {
        assert!(
            out.text.contains(expected),
            "missing {expected:?} — wrong codec guessed? got {:?}",
            out.text
        );
    }
}

/// "Same decode pipeline as `.txt`" is an explicit claim of the checklist, so
/// it is asserted rather than assumed: identical bytes under both extensions
/// must produce identical text. This is what keeps a future csv-specific
/// "smarter" parser from silently diverging from `.txt`.
#[test]
fn csv_and_txt_share_one_decode_pipeline() {
    let csv = extract_bytes(GBK_CSV_BYTES, Path::new("/t/b.csv")).unwrap();
    let txt = extract_bytes(GBK_CSV_BYTES, Path::new("/t/b.txt")).unwrap();
    assert_eq!(
        csv.text, txt.text,
        "csv must decode through the same pipeline as txt"
    );

    let tsv = extract_bytes(GBK_CSV_BYTES, Path::new("/t/b.tsv")).unwrap();
    assert_eq!(tsv.text, txt.text, "tsv shares it too");
}

/// Reading from disk must agree with the in-memory path — the scanner only ever
/// sees files, so this is the shape that actually runs in production.
#[test]
fn csv_and_tsv_bodies_are_read_from_disk() {
    let scratch = Scratch::new("disk");
    let csv = scratch.write("a.csv", GBK_CSV_TEXT.as_bytes());
    let tsv = scratch.write("c.tsv", "工单号\t描述\t状态\nTK-77\tauditledger 抽查\t完成\n".as_bytes());
    let gbk = scratch.write("b.csv", GBK_CSV_BYTES);

    assert_eq!(extract(&csv).unwrap().text, GBK_CSV_TEXT);
    assert_eq!(extract(&gbk).unwrap().text, GBK_CSV_TEXT);
    let out = extract(&tsv).unwrap();
    assert!(out.text.contains("auditledger"), "tsv: {}", out.text);
    assert!(out.text.contains('工'), "tsv CJK: {}", out.text);
}

/// `Category::Sheet` holds two very different formats, and dispatch must keep
/// them apart: csv/tsv -> decode, xlsx/xls -> calamine. Feeding csv text to a
/// `.xlsx` name proves the workbook extractor really owns the binary branch.
#[test]
fn xlsx_keeps_its_workbook_extraction_path() {
    let csv_bytes = GBK_CSV_TEXT.as_bytes();

    // Same bytes, two names: the csv name decodes as text, the xlsx name is
    // handed to the workbook reader and rejected as a parse failure.
    assert_eq!(
        extract_bytes(csv_bytes, Path::new("/t/a.csv")).unwrap().text,
        GBK_CSV_TEXT
    );
    let err = extract_bytes(csv_bytes, Path::new("/t/a.xlsx")).unwrap_err();
    assert!(
        matches!(err, ExtractError::Parse(_)),
        "csv bytes must not be accepted as a workbook, got {err:?}"
    );

    // The real workbook still extracts through calamine.
    let workbook = office_fixture("xlsx/cjk_rows10.xlsx");
    let out = extract(&workbook).unwrap();
    assert!(out.text.contains("员工"), "xlsx: {}", out.text);
    assert!(out.text.contains("张伟"), "xlsx: {}", out.text);
    assert!(!out.truncated);
}

/// Checklist item ④: an extension-less plain file is `other`, which has no
/// extractor, so the scanner never bothers. The file exists on disk here on
/// purpose — that makes `Unsupported` a statement about the *category*, not
/// about a missing file.
#[test]
fn extensionless_file_has_no_extraction_path() {
    let scratch = Scratch::new("noext");
    let plain = scratch.write("foo", "这是一份没有扩展名的纯文本文件\n".as_bytes());

    assert_eq!(category_for_path(&plain), Category::Other);
    assert!(
        !is_extractable(&plain),
        "extension-less file must have no extraction path"
    );
    assert_eq!(extract(&plain), Err(ExtractError::Unsupported));

    // It is *not* rejected because the name is unknown-but-listed: a real
    // special name in the same category does extract, which pins the boundary
    // to the category table rather than to some blanket extension rule.
    let makefile = scratch.write("Makefile", b"all:\n\techo hi\n");
    assert_eq!(category_for_path(&makefile), Category::Text);
    assert!(is_extractable(&makefile));
    assert!(extract(&makefile).is_ok());
}