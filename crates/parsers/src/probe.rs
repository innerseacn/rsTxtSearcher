//! 无扩展名文件的受限 Office 容器探查（#203 阶段 1/4，定案 A）。
//!
//! 本模块只回答一个问题：一个**无扩展名**文件的字节里，是否藏着一个我们
//! 认识的 Office 容器？它只读、不写盘、不解密、不展开 ZIP，也不改
//! rstxt-core 的 `category_for_path` / 本 crate 的 [`crate::is_extractable`] /
//! 私有 `container::admit` 的任何语义——只给出判定（`DetectedFormat`），
//! 供阶段 2 在 scanner 早退处决定是否按实际格式路由入库。
//!
//! 反 #127「无扩展名不猜」仅限 Office 家族，且绝不靠文件名或优先级猜：
//!
//! - **CFB**：directory stream 名命中 `STREAM_TO_FORMAT` 才算识别。MSI 等
//!   非 Office CFB、加密 OOXML（只有 `EncryptionInfo`/`EncryptedPackage`、
//!   没有主格式 stream）都没有这些 stream，一律 `None`。
//! - **ZIP**：必须是 OPC 包（带 `[Content_Types].xml`）**且**带某个具体 main
//!   part（`OOXML_PART_TO_FORMAT`）才返回对应格式。普通 ZIP、只有 content
//!   types 而无 main part 的 ZIP 一律 `None`。
//! - 其它 magic、截断、损坏的容器一律 `None`。
//! - 同一容器命中两个不同族（畸形/敌意样本）也返回 `None`，不靠优先级选一个。
//!
//! magic 判定复用本 crate 的私有 `sniff` 模块，不重造识别逻辑。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::sniff::{self, Container};

/// 探查命中的具体 Office 格式。阶段 2 负责把它映射到 category 与 extractor；
/// 本阶段只产出判定，不接触入库路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedFormat {
    Doc,
    Docx,
    Xls,
    Xlsx,
    Ppt,
    Pptx,
}

/// 裸 CFB directory stream → 旧版 Office 格式（集中映射表，取代散落在各
/// 解析器错误文案里的字面量）。`Workbook`/`Book` 是 BIFF 工作簿的两个
/// 历史 stream 名，都归 xls。
const STREAM_TO_FORMAT: [(&str, DetectedFormat); 4] = [
    ("Workbook", DetectedFormat::Xls),
    ("Book", DetectedFormat::Xls),
    ("WordDocument", DetectedFormat::Doc),
    ("PowerPoint Document", DetectedFormat::Ppt),
];

/// OPC/ZIP main part → OOXML 格式。只由具体 main part 决定格式；
/// `[Content_Types].xml` 仅是 OPC 门槛，本身不指向任何 Office 应用。
const OOXML_PART_TO_FORMAT: [(&str, DetectedFormat); 3] = [
    ("xl/workbook.xml", DetectedFormat::Xlsx),
    ("word/document.xml", DetectedFormat::Docx),
    ("ppt/presentation.xml", DetectedFormat::Pptx),
];

/// OPC content-types part：每个合法 OOXML 包都有，普通 ZIP 没有。
const OPC_CONTENT_TYPES: &str = "[Content_Types].xml";

/// 读前 N 字节判 magic（原型确认的 `SNIFF_BYTES = 16`）。
const SNIFF_BYTES: usize = 16;

/// 无扩展名文件的探查入口：命中返回 [`DetectedFormat`]，任何不确定返回 `None`。
///
/// 有扩展名的路径直接返回 `None`——本入口只对无扩展名文件生效。只读前
/// 16 字节判 magic，随后用 `cfb`/`zip` 以 seek 方式读 directory / central
/// directory（只触及所需扇区，不把全文读进内存）；不解密、不展开正文。
pub fn detect(path: &Path) -> Option<DetectedFormat> {
    if path.extension().is_some() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut head = [0u8; SNIFF_BYTES];
    let n = file.read(&mut head).ok()?;
    let kind = sniff::container(&head[..n]);
    file.seek(SeekFrom::Start(0)).ok()?;
    detect_from(file, kind)
}

/// 容器判定核心：入口读完 magic + seek 回起点后复用它，单测也用内存 reader
/// 直接构造 CFB / ZIP 样本而不必落盘。不检查扩展名（那是入口的职责）。
fn detect_from<R: Read + Seek>(reader: R, kind: Container) -> Option<DetectedFormat> {
    match kind {
        Container::Cfb => detect_cfb(reader),
        Container::Zip => detect_zip(reader),
        Container::Other => None,
    }
}

fn detect_cfb<R: Read + Seek>(reader: R) -> Option<DetectedFormat> {
    let comp = cfb::CompoundFile::open(reader).ok()?;
    let mut hits = Vec::new();
    for (name, fmt) in STREAM_TO_FORMAT {
        if comp.exists(name) {
            hits.push(fmt);
        }
    }
    single_format(&hits)
}

fn detect_zip<R: Read + Seek>(reader: R) -> Option<DetectedFormat> {
    let mut zip = zip::ZipArchive::new(reader).ok()?;
    if zip.by_name(OPC_CONTENT_TYPES).is_err() {
        return None;
    }
    let mut hits = Vec::new();
    for (part, fmt) in OOXML_PART_TO_FORMAT {
        if zip.by_name(part).is_ok() {
            hits.push(fmt);
        }
    }
    single_format(&hits)
}

/// 必须有且仅有一个格式的命中才判定；空命中或跨族冲突都拒绝猜测。
fn single_format(hits: &[DetectedFormat]) -> Option<DetectedFormat> {
    let first = *hits.first()?;
    hits.iter().all(|fmt| *fmt == first).then_some(first)
}

#[cfg(test)]
mod tests {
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
}
