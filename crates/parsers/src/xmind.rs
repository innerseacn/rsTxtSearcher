//! XMind mind-map extractor (XMind Zen/2020+ `content.json`, XMind 8 and
//! earlier `content.xml` fallback).
//!
//! XMind Zen/2020+ packages carry a `content.xml` that is only a compatibility
//! warning placeholder for XMind 8; the real topics live in `content.json`.
//! `content.json` is tried first and only when it is absent or has no valid
//! sheet/rootTopic tree do we fall back to `content.xml`, whose root must be
//! `xmap-content` with a `sheet`/`topic` structure (and not the warning
//! placeholder).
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
    // Zen/2020+ first: `content.json` carries the real sheet/rootTopic tree.
    if zip.index_for_name("content.json").is_some() {
        let entry = zip
            .by_name("content.json")
            .map_err(|e| ExtractError::Parse(format!("xmind content.json: {e}")))?;
        let body = read_entry(entry, max_entry_bytes)?;
        if let Some(lines) = parse_json_topics(&body) {
            return Ok(Extracted {
                text: lines.join("\n"),
                truncated: false,
                no_text_layer: false,
            });
        }
    }
    // XMind 8 and earlier: `content.xml` (some old packages omit
    // `META-INF/manifest.xml`), only when it is a real xmap-content tree.
    let entry = zip
        .by_name("content.xml")
        .map_err(|e| ExtractError::Parse(format!("xmind content: {e}")))?;
    let body = read_entry(entry, max_entry_bytes)?;
    let lines = extract_xml_topics(&body)?;
    Ok(Extracted {
        text: lines.join("\n"),
        truncated: false,
        no_text_layer: false,
    })
}

/// Parse `content.json` into topic lines, or `None` when no valid
/// sheet/rootTopic tree is present (so the caller can fall back to XML).
fn parse_json_topics(body: &[u8]) -> Option<Vec<String>> {
    let body = body.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(body);
    let value: Value = serde_json::from_slice(body).ok()?;
    let mut lines = Vec::new();
    let mut has_root_topic = false;
    collect_sheets(&value, &mut lines, &mut has_root_topic);
    (has_root_topic && !lines.is_empty()).then_some(lines)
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
fn collect_sheets(value: &Value, out: &mut Vec<String>, has_root_topic: &mut bool) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_sheets(item, out, has_root_topic);
            }
        }
        Value::Object(map) => {
            if let Some(sheets) = map.get("sheets") {
                collect_sheets(sheets, out, has_root_topic);
            }
            if map.get("class").and_then(Value::as_str) == Some("sheet")
                || map.contains_key("rootTopic")
            {
                push_text(out, map.get("title").and_then(Value::as_str));
                if let Some(root) = map.get("rootTopic") {
                    if root.is_object() {
                        *has_root_topic = true;
                    }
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

/// Which content-bearing XMind 8 elements to collect. Everything else —
/// including `<marker-refs><marker-ref marker-id="…">` and theme/style nodes —
/// is ignored.
fn should_capture(stack: &[String], name: &str) -> bool {
    let parent = stack.last().map(String::as_str);
    match name {
        "title" => matches!(parent, Some("topic" | "sheet")),
        "plain" => {
            parent == Some("notes")
                && stack.len() >= 2
                && stack[stack.len() - 2] == "topic"
        }
        "label" => {
            parent == Some("labels")
                && stack.len() >= 2
                && stack[stack.len() - 2] == "topic"
        }
        _ => false,
    }
}

/// XMind 8 and earlier parser: validate the `xmap-content > sheet > topic`
/// structure, then collect `<title>`, `<notes><plain>` and `<labels><label>`
/// text in document order. Zen's compatibility warning placeholder also uses
/// `xmap-content`; its root topic title carries the warning signature and the
/// whole placeholder tree is skipped.
fn extract_xml_topics(xml: &[u8]) -> Result<Vec<String>, ExtractError> {
    let xml = xml.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(xml);
    let mut reader = Reader::from_reader(std::io::Cursor::new(xml));
    let mut buf = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut capturing = false;
    let mut has_sheet = false;
    let mut has_topic = false;
    let mut root_title: Option<String> = None;
    let mut root_title_pending = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = e.local_name();
                let name = std::str::from_utf8(local.as_ref())
                    .map_err(|e| ExtractError::Parse(format!("xmind xml: {e}")))?;
                if stack.is_empty() && name != "xmap-content" {
                    return Err(ExtractError::Parse(format!(
                        "xmind xml: unexpected root <{name}>"
                    )));
                }
                if name == "sheet" {
                    has_sheet = true;
                }
                if name == "topic" {
                    has_topic = true;
                }
                if should_capture(&stack, name) {
                    capturing = true;
                    current.clear();
                    root_title_pending = name == "title"
                        && stack.last().map(String::as_str) == Some("topic")
                        && stack.len() >= 2
                        && stack[stack.len() - 2] == "sheet";
                }
                stack.push(name.to_string());
            }
            Ok(Event::Empty(e)) => {
                let local = e.local_name();
                let name = std::str::from_utf8(local.as_ref())
                    .map_err(|e| ExtractError::Parse(format!("xmind xml: {e}")))?;
                if stack.is_empty() && name != "xmap-content" {
                    return Err(ExtractError::Parse(format!(
                        "xmind xml: unexpected root <{name}>"
                    )));
                }
                if name == "sheet" {
                    has_sheet = true;
                }
                if name == "topic" {
                    has_topic = true;
                }
            }
            Ok(Event::End(e)) => {
                let name = e.local_name();
                if capturing && stack.last().is_some_and(|open| open.as_bytes() == name.as_ref()) {
                    let text = current.trim().to_string();
                    if !text.is_empty() {
                        if root_title_pending {
                            root_title = Some(text.clone());
                        }
                        lines.push(text);
                    }
                    current.clear();
                    capturing = false;
                    root_title_pending = false;
                }
                stack.pop();
            }
            Ok(Event::Text(e)) if capturing => {
                let raw = e
                    .decode()
                    .map_err(|e| ExtractError::Parse(format!("xmind xml: {e}")))?;
                current.push_str(&raw);
            }
            // quick-xml 0.41 emits entity references as their own events.
            Ok(Event::GeneralRef(e)) if capturing => {
                let raw = e
                    .decode()
                    .map_err(|e| ExtractError::Parse(format!("xmind xml: {e}")))?;
                let entity = format!("&{raw};");
                let unescaped = escape::unescape(&entity)
                    .map_err(|e| ExtractError::Parse(format!("xmind xml: {e}")))?;
                current.push_str(&unescaped);
            }
            Ok(Event::CData(e)) if capturing => {
                let raw = e
                    .decode()
                    .map_err(|e| ExtractError::Parse(format!("xmind xml: {e}")))?;
                current.push_str(&raw);
            }
            Ok(Event::Eof) => {
                if !stack.is_empty() || capturing {
                    return Err(ExtractError::Parse("xmind xml: unclosed element".into()));
                }
                break;
            }
            Err(e) => return Err(ExtractError::Parse(format!("xmind xml: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    if !has_sheet || !has_topic {
        return Err(ExtractError::Parse(
            "xmind xml: missing sheet/topic structure".into(),
        ));
    }
    if root_title.is_some_and(|t| {
        t.contains("Warning")
            && (t.contains("警告") || t.contains("Attention") || t.contains("该文件无法正常打开"))
    }) {
        return Ok(Vec::new());
    }
    Ok(lines)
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

    fn make_zip_with_options(
        parts: &[(&str, &[u8], zip::CompressionMethod)],
        with_dir: bool,
    ) -> Vec<u8> {
        let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        if with_dir {
            w.add_directory("META-INF/", SimpleFileOptions::default())
                .unwrap();
        }
        for (name, body, method) in parts {
            let opts = SimpleFileOptions::default().compression_method(*method);
            w.start_file(*name, opts).unwrap();
            w.write_all(body).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn xmind_8_full_xml() -> Vec<u8> {
        let mut xml = b"\xef\xbb\xbf".to_vec();
        xml.extend_from_slice(
            r#"<?xml version="1.0" encoding="UTF-8"?><xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0" version="2.0"><sheet id="s1"><title>总览</title><topic id="t1"><title>中心主题 &amp; 说明</title><notes><plain>备注正文 &lt;保留&gt;</plain></notes><labels><label>标签一</label><label>标签二</label></labels><marker-refs><marker-ref marker-id="flag-red"/><marker-ref marker-id="priority-1"/></marker-refs><children><topics type="attached"><topic><title>附属分支</title></topic></topics><topics type="detached"><topic><title>游离分支</title></topic></topics><topics type="summary"><topic><title>摘要分支</title></topic></topics><topics type="callout"><topic><title>标注分支<![CDATA[ <原文> ]]></title></topic></topics></children></topic></sheet></xmap-content>"#.as_bytes(),
        );
        xml
    }

    #[test]
    fn xmind_8_full_structure_extracts_notes_labels_and_all_branch_types() {
        // Stored (uncompressed) entry + directory entry + optional manifest,
        // and a deflate variant with no manifest at all (old packages).
        let manifest = b"<?xml version=\"1.0\"?><manifest xmlns=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\"><file-entry full-path=\"content.xml\" media-type=\"text/xml\"/></manifest>";
        for (method, with_manifest) in [
            (zip::CompressionMethod::Stored, true),
            (zip::CompressionMethod::Deflated, false),
        ] {
            let full_xml = xmind_8_full_xml();
            let mut parts = vec![("content.xml", full_xml.as_slice(), method)];
            if with_manifest {
                parts.push(("META-INF/manifest.xml", manifest.as_slice(), method));
            }
            let bytes = make_zip_with_options(&parts, with_manifest);
            let out = extract_bytes(&bytes, Path::new("/t/xmind8.xmind")).unwrap();
            for want in [
                "总览",
                "中心主题 & 说明",
                "备注正文 <保留>",
                "标签一",
                "标签二",
                "附属分支",
                "游离分支",
                "摘要分支",
                "标注分支 <原文>",
            ] {
                assert!(out.text.contains(want), "missing {want} in {:?}", out.text);
            }
            for unwanted in ["marker-id", "flag-red", "priority-1", "&amp;", "<![CDATA["] {
                assert!(
                    !out.text.contains(unwanted),
                    "unexpected {unwanted} in {:?}",
                    out.text
                );
            }
        }
    }

    #[test]
    fn zen_content_json_with_warning_content_xml_does_not_index_warning() {
        let equivalent = equivalent_sample_bytes();
        let out = extract_bytes(&equivalent, Path::new("/t/zen.xmind")).unwrap();
        assert_sample_text(&out.text);
    }

    #[test]
    fn content_json_without_topic_tree_falls_back_to_content_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0"><sheet><topic><title>回退根主题</title><children><topics type="attached"><topic><title>回退子主题</title></topic></topics></children></topic></sheet></xmap-content>"#;
        let theme_only = br##"{"theme":{"properties":{"color":"#fff"}}}"##;
        for empty_json in [b"[]".as_slice(), theme_only.as_slice()] {
            let bytes = make_zip(&[("content.json", empty_json), ("content.xml", xml.as_bytes())]);
            let out = extract_bytes(&bytes, Path::new("/t/fallback.xmind")).unwrap();
            assert!(out.text.contains("回退根主题"), "got {:?}", out.text);
            assert!(out.text.contains("回退子主题"), "got {:?}", out.text);
            assert!(!out.text.contains("#fff"), "got {:?}", out.text);
        }
    }

    #[test]
    fn content_json_with_empty_root_topic_falls_back_to_content_xml() {
        let empty_root = br#"{"class":"sheet","title":"","rootTopic":{"class":"topic","title":"","children":{}}}"#;
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0"><sheet><topic><title>老版中心主题</title><children><topics type="attached"><topic><title>老版子主题</title></topic></topics></children></topic></sheet></xmap-content>"#;
        let bytes = make_zip(&[("content.json", empty_root), ("content.xml", xml.as_bytes())]);
        let out = extract_bytes(&bytes, Path::new("/t/empty-root.xmind")).unwrap();
        assert!(out.text.contains("老版中心主题"), "got {:?}", out.text);
        assert!(out.text.contains("老版子主题"), "got {:?}", out.text);
    }

    #[test]
    fn content_xml_without_xmap_content_root_reports_parse() {
        let bytes = make_zip(&[("content.xml", b"<not-xmind><title>foo</title></not-xmind>")]);
        let err = extract_bytes(&bytes, Path::new("/t/bad-root.xmind")).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }
}
