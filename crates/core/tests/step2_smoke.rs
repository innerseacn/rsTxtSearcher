//! Step 2 smoke: registry + indexer + dual-mode search wired end to end
//! over a real temp directory. Content is read from disk (parsers arrive
//! in Step 3).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileRecord, FileStatus, Registry};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, Mode, SearchOptions};
use tantivy::Index;

fn temp_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("rstxt-smoke-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default()
}

fn record_for(path: &Path, mtime_override: Option<i64>) -> FileRecord {
    let meta = fs::metadata(path).unwrap();
    let mtime = mtime_override.unwrap_or_else(|| {
        meta.modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    });
    FileRecord {
        path: path.to_string_lossy().to_string(),
        ext: ext_of(path),
        category: "text".into(),
        mtime_i64: mtime,
        size: meta.len() as i64,
        indexed_at: Some(mtime),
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
fn step2_end_to_end_smoke() {
    let root = temp_root("e2e");

    // --- arrange: four real files on disk -------------------------------
    let a = root.join("a.md");
    let b = root.join("b.txt");
    let c = root.join("c.md");
    let d = root.join("关于年会的纪要.md");
    fs::write(&a, "全文搜索引擎的实现原理").unwrap();
    fs::write(&b, "苹果香蕉汁配方").unwrap();
    fs::write(&c, "北极熊爱吃鱼").unwrap();
    fs::write(&d, "我们讨论了北京的秋天").unwrap();

    // --- registry: records derived from fs metadata ---------------------
    let registry = Registry::open(&root.join("meta.db")).unwrap();
    registry.upsert(&record_for(&a, None)).unwrap();
    registry.upsert(&record_for(&b, None)).unwrap();
    // pin an old mtime for c so the range filter has something to exclude
    registry.upsert(&record_for(&c, Some(1_600_000_000))).unwrap();
    registry.upsert(&record_for(&d, None)).unwrap();
    assert_eq!(registry.list().unwrap().len(), 4);

    // --- index: on-disk index, content read from the files --------------
    fs::create_dir_all(root.join("index")).unwrap();
    let index = Index::create_in_dir(root.join("index"), build_schema()).unwrap();
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();

    for rec in registry.list().unwrap() {
        let content = fs::read_to_string(&rec.path).unwrap();
        indexer.upsert(&rec, &content).unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();

    let precise = SearchOptions::default();

    // precise word match on content
    let hits = search(&reader, "北京", &precise).unwrap();
    assert_eq!(
        paths(&hits),
        HashSet::from([d.to_string_lossy().to_string()]),
        "precise 北京 -> d"
    );

    // #92: precise is a literal substring too, so a query crossing a word
    // boundary now hits in *both* modes — the old jieba precise missed it.
    // What precise still refuses is a literal the text does not spell out.
    let hits = search(&reader, "京的", &SearchOptions { mode: Mode::Fuzzy, ..Default::default() }).unwrap();
    assert_eq!(
        paths(&hits),
        HashSet::from([d.to_string_lossy().to_string()]),
        "fuzzy 京的 -> d"
    );
    let hits = search(&reader, "京的", &precise).unwrap();
    assert_eq!(
        paths(&hits),
        HashSet::from([d.to_string_lossy().to_string()]),
        "precise 京的 -> d (literal substring, #92)"
    );
    assert!(
        search(&reader, "京的北", &precise).unwrap().is_empty(),
        "precise still refuses a literal the body does not contain"
    );

    // name match: the literal is a substring of the file name (name_fuzzy recall
    // + name verification, #92)
    let hits = search(&reader, "纪要", &precise).unwrap();
    assert_eq!(
        paths(&hits),
        HashSet::from([d.to_string_lossy().to_string()]),
        "name 纪要 -> d"
    );

    // #72: `ext:` is gone from the query language — `ext:md` is an ordinary
    // word now, and #92 matches it as one literal, which no content or filename
    // here spells out. Extension filtering lives in the result-layer filter
    // (T6 #73).
    let hits = search(&reader, "ext:md", &precise).unwrap();
    assert_eq!(hits.len(), 0, "ext:md must not select by extension");

    // #73 retired the structured mtime/dir/category filters: an empty query is
    // now always an error rather than a filter-only request.
    assert!(matches!(
        search(&reader, "", &SearchOptions::default()),
        Err(rstxt_core::search::SearchError::EmptyQuery)
    ));

    // --- removal stays consistent across registry and index -------------
    let d_str = d.to_string_lossy().to_string();
    registry.remove(&d_str).unwrap();
    indexer.remove(&d_str).unwrap();
    indexer.commit().unwrap();
    reader.reload().unwrap();

    assert_eq!(registry.list().unwrap().len(), 3);
    let hits = search(&reader, "北京", &precise).unwrap();
    assert!(hits.is_empty(), "removed file must not be found");
    let hits = search(&reader, "ext:md", &precise).unwrap();
    assert_eq!(hits.len(), 0, "ext:md still matches nothing after removal");

    let _ = fs::remove_dir_all(&root);
}
