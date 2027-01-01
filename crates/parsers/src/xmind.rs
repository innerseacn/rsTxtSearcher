//! XMind mind-map extractor (XMind Zen/2020+ `content.json`, XMind 8
//! `content.xml` fallback).
//!
//! XMind Zen/2020+ packages carry a `content.xml` that is only a compatibility
//! warning placeholder for XMind 8; the real topics live in `content.json`.
//! Reading `content.json` first and only falling back to `content.xml` when it
//! is absent avoids indexing that warning boilerplate.
//!
//! The same failure gates as the OOXML extractors apply: 64 MiB file/entry
//! ceiling ([`ExtractError::TooLarge`]) and a 15 s wall-clock budget on a
//! worker thread ([`ExtractError::Timeout`]).

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use quick_xml::escape;
use quick_xml::events::Event;
use quick_xml::Reader;
use serde_json::Value;
use zip::ZipArchive;

use crate::{run_with_timeout, ExtractError, Extracted};

const XMIND_TIMEOUT: Duration = Duration::from_secs(15);
const XMIND_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const XMIND_MAX_ENTRY_BYTES: u64 = 64 * 1024 * 1024;

/// Is this a `.xmind` path (case-insensitive)?
pub(crate) fn is_xmind(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("xmind"))
}

pub(crate) fn extract_xmind_file(path: &Path) -> Result<Extracted, ExtractError> {
    if std::fs::metadata(path)?.len() > XMIND_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    extract_xmind_bytes(&bytes)
}

pub(crate) fn extract_xmind_bytes(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    extract_xmind_bytes_within(bytes, XMIND_MAX_ENTRY_BYTES, XMIND_TIMEOUT)
}

/// Admission + parse under `timeout`: the one worker every `.xmind` parse runs
/// on, with the entry ceiling injectable for tests.
fn extract_xmind_bytes_within(
    bytes: &[u8],
    max_entry_bytes: u64,
    timeout: Duration,
) -> Result<Extracted, ExtractError> {
    if bytes.len() as u64 > XMIND_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let owned = bytes.to_vec();
    run_with_timeout(move || xmind_bytes_to_text(&owned, max_entry_bytes), timeout)
}

fn xmind_bytes_to_text(bytes: &[u8], max_entry_bytes: u64) -> Result<Extracted, ExtractError> {
    let mut zip =
        ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| ExtractError::Parse(e.to_string()))?;
    let part = if zip.index_for_name("content.json").is_some() {
        "content.json"
    } else {
        "content.xml"
    };
    let entry = zip
        .by_name(part)
        .map_err(|e| ExtractError::Parse(format!("xmind content: {e}")))?;
    let body = read_entry(entry, max_entry_bytes)?;
    let mut lines = Vec::new();
    if part == "content.json" {
        let value: Value = serde_json::from_slice(&body)
            .map_err(|e| ExtractError::Parse(format!("xmind content.json: {e}")))?;
        collect_sheets(&value, &mut lines);
    } else {
        lines = extract_xml_titles(&body)?;
    }
    Ok(Extracted {
        text: lines.join("\n"),
        truncated: false,
        no_text_layer: false,
    })
}

fn read_entry<R: Read + std::io::Seek>(
    entry: zip::read::ZipFile<'_, R>,
    max_entry_bytes: u64,
) -> Result<Vec<u8>, ExtractError> {
    if entry.size() > max_entry_bytes {
        return Err(ExtractError::TooLarge);
    }
    let mut buf = Vec::new();
    entry.take(max_entry_bytes + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max_entry_bytes {
        return Err(ExtractError::TooLarge);
    }
    Ok(buf)
}

fn push_text(out: &mut Vec<String>, text: Option<&str>) {
    if let Some(s) = text {
        let s = s.trim();
        if !s.is_empty() {
            out.push(s.to_string());
        }
    }
}

/// Walk `sheet` objects (both the top-level array and an optional `sheets`
/// key) and their `rootTopic` trees. Only topic/sheet content fields are
/// read, so `theme`/`properties` style data never enters the index.
fn collect_sheets(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_sheets(item, out);
            }
        }
        Value::Object(map) => {
            if let Some(sheets) = map.get("sheets") {
                collect_sheets(sheets, out);
            }
            if map.get("class").and_then(Value::as_str) == Some("sheet")
                || map.contains_key("rootTopic")
            {
                push_text(out, map.get("title").and_then(Value::as_str));
                if let Some(root) = map.get("rootTopic") {
                    collect_topic(root, out);
                }
            }
        }
        _ => {}
    }
}

fn collect_topic(value: &Value, out: &mut Vec<String>) {
    let Some(map) = value.as_object() else {
        return;
    };
    push_text(out, map.get("title").and_then(Value::as_str));
    push_text(
        out,
        map.get("notes")
            .and_then(|notes| notes.get("plain"))
            .and_then(|plain| plain.get("content"))
            .and_then(Value::as_str),
    );
    if let Some(labels) = map.get("labels").and_then(Value::as_array) {
        for label in labels {
            push_text(out, label.as_str());
        }
    }
    if let Some(markers) = map.get("markers").and_then(Value::as_array) {
        for marker in markers {
            push_text(out, marker.get("title").and_then(Value::as_str));
        }
    }
    if let Some(children) = map.get("children").and_then(Value::as_object) {
        for key in ["attached", "detached", "summary", "callout"] {
            if let Some(list) = children.get(key).and_then(Value::as_array) {
                for child in list {
                    collect_topic(child, out);
                }
            }
        }
    }
}

/// XMind 8 fallback: collect every `<title>` text. Zen/2020+ files that lack
/// `content.json` carry only XMind 8's warning placeholder, whose root title
/// starts with "Warning\n警告…"; skip the entire placeholder tree.
fn extract_xml_titles(xml: &[u8]) -> Result<Vec<String>, ExtractError> {
    let mut reader = Reader::from_reader(std::io::Cursor::new(xml));
    let mut buf = Vec::new();
    let mut titles = Vec::new();
    let mut current = String::new();
    let mut in_title = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) if e.local_name().as_ref() == b"title" => {
                in_title = true;
                current.clear();
            }
            Ok(Event::End(e)) if e.local_name().as_ref() == b"title" => {
                in_title = false;
                let title = current.trim().to_string();
                if !title.is_empty() {
                    titles.push(title);
                }
                current.clear();
            }
            Ok(Event::Text(e)) if in_title => {
                let raw = e
                    .decode()
                    .map_err(|e| ExtractError::Parse(format!("xmind xml: {e}")))?;
                current.push_str(&raw);
            }
            // quick-xml 0.41 emits entity references as their own events.
            Ok(Event::GeneralRef(e)) if in_title => {
                let raw = e
                    .decode()
                    .map_err(|e| ExtractError::Parse(format!("xmind xml: {e}")))?;
                let entity = format!("&{raw};");
                let unescaped = escape::unescape(&entity)
                    .map_err(|e| ExtractError::Parse(format!("xmind xml: {e}")))?;
                current.push_str(&unescaped);
            }
            Ok(Event::CData(e)) if in_title => {
                let raw = e
                    .decode()
                    .map_err(|e| ExtractError::Parse(format!("xmind xml: {e}")))?;
                current.push_str(&raw);
            }
            Ok(Event::Eof) => {
                if in_title {
                    return Err(ExtractError::Parse("xmind xml: unclosed <title>".into()));
                }
                break;
            }
            Err(e) => return Err(ExtractError::Parse(format!("xmind xml: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    if titles
        .first()
        .is_some_and(|t| t.contains("Warning") && t.contains("警告"))
    {
        return Ok(Vec::new());
    }
    Ok(titles)
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use zip::write::{SimpleFileOptions, ZipWriter};

    use crate::{extract, extract_bytes, is_extractable, run_with_timeout, ExtractError};

    fn make_zip(parts: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default();
        for (name, body) in parts {
            w.start_file(*name, opts).unwrap();
            w.write_all(body).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn user_sample() -> Option<PathBuf> {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test.xmind");
        p.exists().then_some(p)
    }

    /// Equivalent minimal XMind Zen package with the same topic titles as the
    /// user's untracked `test.xmind`, plus its XMind 8 warning placeholder in
    /// `content.xml`. Keeps the test suite portable outside this checkout.
    fn equivalent_sample_bytes() -> Vec<u8> {
        let content_json = r##"[{"class":"sheet","title":"思维导图","rootTopic":{"class":"topic","title":"这是一个用于rstxtsearcher测试的xmind文件","children":{"attached":[{"title":"第一分支"},{"title":"第二分支"},{"title":"第四分支"},{"title":"第三分支"}]}},"theme":{"properties":{"fo:font-family":"NeverMind","svg:fill":"#ffffff"}}}]"##;
        let warning_xml = r#"<?xml version="1.0" encoding="UTF-8"?><xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0"><sheet><topic><title>Warning
警告
Attention
Warnung</title><children><topics type="attached"><topic><title>该文件无法正常打开，请勿修改并保存，否则文件内容将会永久性丢失！</title></topic></topics></children></topic></sheet></xmap-content>"#;
        make_zip(&[("content.json", content_json.as_bytes()), ("content.xml", warning_xml.as_bytes())])
    }

    fn assert_sample_text(text: &str) {
        for want in [
            "这是一个用于rstxtsearcher测试的xmind文件",
            "第一分支",
            "第二分支",
            "第三分支",
            "第四分支",
        ] {
            assert!(text.contains(want), "missing {want} in {text:?}");
        }
        for unwanted in ["Warning", "警告", "该文件无法正常打开", "NeverMind", "#ffffff"] {
            assert!(!text.contains(unwanted), "unexpected {unwanted} in {text:?}");
        }
    }

    #[test]
    fn xmind_is_extractable() {
        for p in ["/t/a.xmind", "/t/A.XMIND"] {
            assert!(is_extractable(Path::new(p)), "{p} must be extractable");
        }
        assert!(crate::has_builtin_extractor(Path::new("/t/a.xmind")));
    }

    #[test]
    fn user_sample_xmind_extracts_topic_titles_without_warning() {
        if let Some(sample) = user_sample() {
            let bytes = std::fs::read(&sample).unwrap();
            assert_sample_text(&extract(&sample).unwrap().text);
            assert_sample_text(&extract_bytes(&bytes, &sample).unwrap().text);
        }
        let equivalent = equivalent_sample_bytes();
        let path = Path::new("/t/sample.xmind");
        assert_sample_text(&extract_bytes(&equivalent, path).unwrap().text);
    }

    #[test]
    fn xmind_json_walks_notes_labels_markers_and_all_child_kinds() {
        let json = r##"[{"class":"sheet","title":"总览","rootTopic":{"title":"根主题","notes":{"plain":{"content":"备注正文"}},"labels":["标签一","标签二"],"markers":[{"title":"优先级 1"}],"children":{"attached":[{"title":"附属子主题"}],"detached":[{"title":"游离主题"}],"summary":[{"title":"摘要主题"}],"callout":[{"title":"标注主题"}]}},"theme":{"properties":{"fo:color":"#000000"}}}]"##;
        let bytes = make_zip(&[("content.json", json.as_bytes())]);
        let out = extract_bytes(&bytes, Path::new("/t/full.xmind")).unwrap();
        for want in [
            "总览",
            "根主题",
            "备注正文",
            "标签一",
            "标签二",
            "优先级 1",
            "附属子主题",
            "游离主题",
            "摘要主题",
            "标注主题",
        ] {
            assert!(out.text.contains(want), "missing {want} in {:?}", out.text);
        }
        assert!(!out.text.contains("#000000"));
        assert!(!out.truncated);
    }

    #[test]
    fn xmind_8_xml_fallback_extracts_titles() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0"><sheet><topic><title>根主题 &amp; 副标题</title><children><topics type="attached"><topic><title>分支甲</title></topic><topic><title>分支乙</title></topic></topics></children></topic></sheet></xmap-content>"#;
        let bytes = make_zip(&[("content.xml", xml.as_bytes())]);
        let out = extract_bytes(&bytes, Path::new("/t/legacy.xmind")).unwrap();
        assert!(out.text.contains("根主题 & 副标题"), "got {:?}", out.text);
        assert!(out.text.contains("分支甲"), "got {:?}", out.text);
        assert!(out.text.contains("分支乙"), "got {:?}", out.text);
    }

    #[test]
    fn xmind_8_warning_placeholder_is_skipped() {
        let warning_xml = r#"<?xml version="1.0" encoding="UTF-8"?><xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0"><sheet><topic><title>Warning
警告
Attention
Warnung
경고</title><children><topics type="attached"><topic><title>该文件无法正常打开，请勿修改并保存，否则文件内容将会永久性丢失！</title></topic></topics></children></topic></sheet></xmap-content>"#;
        let bytes = make_zip(&[("content.xml", warning_xml.as_bytes())]);
        let out = extract_bytes(&bytes, Path::new("/t/warning.xmind")).unwrap();
        assert!(
            !out.text.contains("Warning") && !out.text.contains("警告"),
            "got {:?}",
            out.text
        );
    }

    #[test]
    fn broken_zip_reports_parse() {
        let err = extract_bytes(b"not a zip", Path::new("/t/broken.xmind")).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }

    #[test]
    fn zip_without_content_part_reports_parse() {
        let bytes = make_zip(&[("metadata.json", b"{}")]);
        let err = extract_bytes(&bytes, Path::new("/t/empty.xmind")).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }

    #[test]
    fn oversized_xmind_reports_too_large() {
        let oversize = vec![0u8; 64 * 1024 * 1024 + 1];
        assert_eq!(
            extract_bytes(&oversize, Path::new("/t/huge.xmind")),
            Err(ExtractError::TooLarge)
        );
    }

    #[test]
    fn xmind_timeout_is_enforced() {
        let bytes = equivalent_sample_bytes();
        let err = run_with_timeout(
            move || extract_bytes(&equivalent_sample_bytes(), Path::new("/t/slow.xmind")),
            Duration::ZERO,
        )
        .unwrap_err();
        assert_eq!(err, ExtractError::Timeout);
        assert_eq!(
            super::extract_xmind_bytes_within(&bytes, super::XMIND_MAX_ENTRY_BYTES, Duration::ZERO),
            Err(ExtractError::Timeout)
        );
    }

    #[test]
    fn entry_over_the_decompressed_cap_is_declined() {
        let bytes = equivalent_sample_bytes();
        let err = super::extract_xmind_bytes_within(&bytes, 16, super::XMIND_TIMEOUT).unwrap_err();
        assert_eq!(err, ExtractError::TooLarge);
    }

    #[test]
    fn malformed_content_json_reports_parse() {
        let bytes = make_zip(&[("content.json", b"{not json")]);
        let err = extract_bytes(&bytes, Path::new("/t/bad.xmind")).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }

    #[test]
    fn malformed_content_xml_reports_parse() {
        let bytes = make_zip(&[("content.xml", b"<xmap-content><title>oops")]);
        let err = extract_bytes(&bytes, Path::new("/t/bad.xmind")).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }
}
