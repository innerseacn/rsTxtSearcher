//! Step 3 e2e: fixture corpus -> rstxt-parsers extraction -> Step 2 index
//! -> precise/fuzzy search hits. The whole flow end to end before Step 4.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileRecord, FileStatus};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, Mode, SearchOptions};
use rstxt_parsers::extract;
use tantivy::Index;

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/corpus")
}

fn record_for(path: &Path) -> FileRecord {
    let meta = std::fs::metadata(path).unwrap();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();
    let category = rstxt_core::category::category_for_path(path)
        .as_str()
        .to_string();
    FileRecord {
        path: path.to_string_lossy().to_string(),
        ext,
        category,
        mtime_i64: 1_700_000_000,
        size: meta.len() as i64,
        indexed_at: None,
        status: FileStatus::Indexed,
        fail_detail: None,
        failed_at: None,
        no_text_layer: false,
    }
}

fn paths(hits: &[rstxt_core::search::Hit]) -> HashSet<String> {
    hits.iter().map(|h| h.path.clone()).collect()
}

#[test]
fn step3_corpus_end_to_end() {
    let corpus = corpus_dir();
    let utf8 = corpus.join("utf8.txt");
    let gbk = corpus.join("gbk.txt");
    let utf16 = corpus.join("utf16_bom.txt");
    let rs = corpus.join("sample.rs");

    // --- extraction: every corpus file decodes to readable text ----------
    let out = extract(&utf8).unwrap();
    assert!(out.text.contains("全文搜索引擎原理"), "utf8: {}", out.text);
    assert!(!out.truncated);

    let out = extract(&gbk).unwrap();
    assert!(out.text.contains("QW-2024-001"), "gbk ascii: {}", out.text);
    assert!(
        out.text.contains("这是一份GBK编码的旧文档"),
        "gbk cjk: {}",
        out.text
    );

    let out = extract(&utf16).unwrap();
    assert!(
        out.text.contains("UTF16LE") || out.text.contains("UTF16"),
        "utf16: {}",
        out.text
    );
    assert!(out.text.contains("样本文件"), "utf16 cjk: {}", out.text);
    assert!(!out.text.starts_with('\u{FEFF}'), "BOM stripped");

    let out = extract(&rs).unwrap();
    assert!(out.text.contains("compute_checksum"), "rs: {}", out.text);

    // --- index: extracted text feeds the Step 2 pipeline ------------------
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();

    for path in [&utf8, &gbk, &utf16, &rs] {
        let rec = record_for(path);
        let extracted = extract(path).unwrap();
        indexer.upsert(&rec, &extracted.text).unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();

    // --- precise word search hits the right file --------------------------
    let hits = search(&reader, "搜索引擎", &SearchOptions::default()).unwrap();
    assert_eq!(
        paths(&hits),
        HashSet::from([utf8.to_string_lossy().to_string()]),
        "precise 搜索引擎 -> utf8"
    );

    let hits = search(&reader, "旧文档", &SearchOptions::default()).unwrap();
    assert_eq!(
        paths(&hits),
        HashSet::from([gbk.to_string_lossy().to_string()]),
        "precise 旧文档 -> gbk (decoded legacy encoding)"
    );

    // --- fuzzy substring hits the legacy file too -------------------------
    let hits = search(
        &reader,
        "旧文",
        &SearchOptions {
            mode: Mode::Fuzzy,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        paths(&hits),
        HashSet::from([gbk.to_string_lossy().to_string()]),
        "fuzzy 旧文 -> gbk"
    );

    // --- UTF-16 content is searchable -------------------------------------
    let hits = search(&reader, "样本文件", &SearchOptions::default()).unwrap();
    assert_eq!(
        paths(&hits),
        HashSet::from([utf16.to_string_lossy().to_string()]),
        "precise 样本文件 -> utf16"
    );

    // --- code file: token AND matches regardless of jieba split style ------
    let hits = search(&reader, "compute_checksum", &SearchOptions::default()).unwrap();
    assert_eq!(
        paths(&hits),
        HashSet::from([rs.to_string_lossy().to_string()]),
        "compute_checksum -> sample.rs"
    );

    // --- `ext:` is gone from the query language (#72) ----------------------
    // `ext:rs` parses as the bare word "ext:rs", cut into ["ext", ":", "rs"] —
    // no corpus content or filename carries those tokens, so it matches nothing.
    // Extension filtering lives in the result-layer filter (T6 #73).
    let hits = search(&reader, "ext:rs", &SearchOptions::default()).unwrap();
    assert_eq!(hits.len(), 0, "ext:rs must not select by extension");
}
