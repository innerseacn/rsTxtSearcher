use super::*;
use crate::is_extractable;
use std::io::Cursor;
use rstxt_core::category::{category_for_path, Category};

// ---- fixture builders (in-memory, zero disk) --------------------------

fn cfb_with(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
    use std::io::Write;
    let mut comp = cfb::OpenOptions::default()
        .create_with(Cursor::new(Vec::new()))
        .unwrap();
    for (name, data) in streams {
        comp.create_stream(name).unwrap().write_all(data).unwrap();
    }
    comp.flush().unwrap();
    comp.into_inner().into_inner()
}

fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default();
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

const CT: &[u8] = b"<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>";

/// 用内存样本走与入口相同的判定核心（sniff magic → detect_from）。
fn detect_in_memory(bytes: &[u8]) -> Option<DetectedFormat> {
    detect_from(Cursor::new(bytes), sniff::container(bytes))
}

// ---- positive: legacy CFB stream mapping ------------------------------

#[test]
fn cfb_streams_map_to_legacy_office_formats() {
    assert_eq!(
        detect_in_memory(&cfb_with(&[("Workbook", vec![0u8; 512])])),
        Some(DetectedFormat::Xls),
        "Workbook → xls"
    );
    assert_eq!(
        detect_in_memory(&cfb_with(&[("Book", vec![0u8; 512])])),
        Some(DetectedFormat::Xls),
        "Book → xls"
    );
    assert_eq!(
        detect_in_memory(&cfb_with(&[("WordDocument", vec![0u8; 512])])),
        Some(DetectedFormat::Doc),
        "WordDocument → doc"
    );
    assert_eq!(
        detect_in_memory(&cfb_with(&[("PowerPoint Document", vec![0u8; 512])])),
        Some(DetectedFormat::Ppt),
        "PowerPoint Document → ppt"
    );
    // 真实 doc 常带 0Table/1Table，ppt 常带 Current User —— 辅助 stream
    // 不应干扰命中。
    assert_eq!(
        detect_in_memory(&cfb_with(&[
            ("WordDocument", vec![0u8; 64]),
            ("0Table", vec![0u8; 64]),
        ])),
        Some(DetectedFormat::Doc)
    );
    assert_eq!(
        detect_in_memory(&cfb_with(&[
            ("PowerPoint Document", vec![0u8; 64]),
            ("Current User", vec![0u8; 64]),
        ])),
        Some(DetectedFormat::Ppt)
    );
}

// ---- positive: OOXML main parts ---------------------------------------

#[test]
fn ooxml_main_parts_map_to_modern_office_formats() {
    assert_eq!(
        detect_in_memory(&zip_with(&[(OPC_CONTENT_TYPES, CT), ("xl/workbook.xml", b"x")])),
        Some(DetectedFormat::Xlsx)
    );
    assert_eq!(
        detect_in_memory(&zip_with(&[(OPC_CONTENT_TYPES, CT), ("word/document.xml", b"x")])),
        Some(DetectedFormat::Docx)
    );
    assert_eq!(
        detect_in_memory(&zip_with(&[(OPC_CONTENT_TYPES, CT), ("ppt/presentation.xml", b"x")])),
        Some(DetectedFormat::Pptx)
    );
}

// ---- negative: guards never guess ------------------------------------

#[test]
fn non_office_broken_and_ambiguous_inputs_are_never_guessed() {
    // 非 Office CFB（模拟 MSI：有 CFB magic + 一个无关 stream）
    assert_eq!(
        detect_in_memory(&cfb_with(&[("\u{5fcd}\u{53bb} MSI stream", vec![0u8; 512])])),
        None,
        "non-Office CFB must stay unrecognised"
    );
    // 加密 OOXML：CFB 但只有加密对，没有主格式 stream
    assert_eq!(
        detect_in_memory(&cfb_with(&[
            ("EncryptionInfo", vec![0u8; 128]),
            ("EncryptedPackage", vec![0u8; 128]),
        ])),
        None,
        "encrypted OOXML has no plain main-part stream: do not guess"
    );
    // 普通 ZIP（非 OOXML）
    assert_eq!(
        detect_in_memory(&zip_with(&[("readme.txt", b"hi"), ("data.bin", b"\0")])),
        None,
        "plain ZIP must stay unrecognised"
    );
    // 有 content-types 但无具体 main part —— 无法判定具体格式，拒绝猜
    assert_eq!(
        detect_in_memory(&zip_with(&[(OPC_CONTENT_TYPES, CT), ("customXml/item1.xml", b"x")])),
        None,
        "OPC without a known main part cannot be pinned to a format"
    );
    // 截断 magic / 任意二进制 / 空文件
    assert_eq!(detect_in_memory(&[0xD0, 0xCF, 0x11]), None, "truncated CFB magic");
    assert_eq!(
        detect_in_memory(&[0x7F, 0x45, 0x4C, 0x46, 0x02, 0x01]),
        None,
        "ELF binary"
    );
    assert_eq!(detect_in_memory(b""), None, "empty file");
    // 跨族冲突：同时带 xls 与 doc stream 的畸形 CFB —— 不靠优先级选
    assert_eq!(
        detect_in_memory(&cfb_with(&[
            ("Workbook", vec![0u8; 64]),
            ("WordDocument", vec![0u8; 64]),
        ])),
        None,
        "conflicting families must not be guessed"
    );
}

// ---- path-level entry: extensionless only + pure paths untouched ------

#[test]
fn detect_only_accepts_extensionless_paths() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstxt-probe-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let bytes = cfb_with(&[("Workbook", vec![0u8; 512])]);
    let noext = dir.join("bank_statement");
    let withext = dir.join("bank_statement.xls");
    std::fs::write(&noext, &bytes).unwrap();
    std::fs::write(&withext, &bytes).unwrap();

    assert_eq!(detect(&noext), Some(DetectedFormat::Xls), "no-extension hit");
    assert_eq!(detect(&withext), None, "extension'd path skips this entry");
    assert_eq!(detect(&dir.join("does_not_exist")), None, "missing file");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pure_path_functions_are_untouched_by_probing() {
    // 无扩展名路径仍是 Other、不可提取；探测能力不影响纯路径契约。
    for p in ["/t/bank_statement", "/tmp/report_no_ext"] {
        assert_eq!(category_for_path(Path::new(p)), Category::Other);
        assert!(!is_extractable(Path::new(p)));
    }
    // 有扩展名的表格/doc 仍按原契约走。
    assert_eq!(category_for_path(Path::new("/t/book.xls")), Category::Sheet);
    assert!(is_extractable(Path::new("/t/book.xls")));
    assert_eq!(category_for_path(Path::new("/t/doc.docx")), Category::Word);
    assert!(is_extractable(Path::new("/t/doc.docx")));
}
