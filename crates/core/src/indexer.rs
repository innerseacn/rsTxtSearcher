use std::sync::OnceLock;

use tantivy::schema::{Field, TantivyDocument};
use tantivy::Term;

use crate::registry::FileRecord;
use crate::shards::FileShard;
use crate::schema::{
    build_schema, FIELD_CATEGORY, FIELD_CONTENT, FIELD_CONTENT_FUZZY, FIELD_EXT, FIELD_MTIME,
    FIELD_LABEL, FIELD_NAME, FIELD_NAME_FUZZY, FIELD_PATH, FIELD_SHARD, FIELD_SIZE,
};

/// Cached `Field` handles resolved once against the deterministic schema.
pub struct FieldSet {
    pub path: Field,
    pub name: Field,
    pub ext: Field,
    pub category: Field,
    pub mtime: Field,
    pub size: Field,
    pub shard: Field,
    pub label: Field,
    pub content: Field,
    pub content_fuzzy: Field,
    pub name_fuzzy: Field,
}

pub fn fields() -> &'static FieldSet {
    static F: OnceLock<FieldSet> = OnceLock::new();
    F.get_or_init(|| {
        let schema = build_schema();
        let get = |name: &str| schema.get_field(name).expect(name);
        FieldSet {
            path: get(FIELD_PATH),
            name: get(FIELD_NAME),
            ext: get(FIELD_EXT),
            category: get(FIELD_CATEGORY),
            mtime: get(FIELD_MTIME),
            size: get(FIELD_SIZE),
            shard: get(FIELD_SHARD),
            label: get(FIELD_LABEL),
            content: get(FIELD_CONTENT),
            content_fuzzy: get(FIELD_CONTENT_FUZZY),
            name_fuzzy: get(FIELD_NAME_FUZZY),
        }
    })
}

/// Extract the file name (last path component) for the indexed `name` field.
pub fn name_from_path(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or("").to_string()
}

/// Build the tantivy document for a record plus its extracted text content.
/// Single-shard form — every pre-#42 file is exactly this.
pub fn build_document(record: &FileRecord, content: &str) -> TantivyDocument {
    build_shard_document(record, &FileShard::single(content))
}

/// Build the document for one shard of a source file (#42).
///
/// Every shard repeats the file's identity fields (path/name/ext/category/
/// mtime/size) on purpose:
/// - the path term is what makes delete-by-path rebuild an *entire* sharded
///   file in one call, and what lets the result layer group shards back into
///   one row without a second lookup;
/// - repeating the sort keys keeps a file's shards from ever sorting as
///   separate files (E4/排序下推, #28).
pub fn build_shard_document(record: &FileRecord, shard: &FileShard) -> TantivyDocument {
    let f = fields();
    tantivy::doc!(
        f.path => record.path.clone(),
        f.name => name_from_path(&record.path),
        f.ext => record.ext.clone(),
        f.category => record.category.clone(),
        f.mtime => record.mtime_i64,
        f.size => record.size,
        f.shard => shard.ordinal as i64,
        f.label => shard.label.clone(),
        f.content => shard.text.clone(),
        f.content_fuzzy => shard.text.clone(),
        // #92: name-side recall surface for precise mode (ngram 1–2, index-only).
        f.name_fuzzy => name_from_path(&record.path)
    )
}

pub struct Indexer {
    writer: tantivy::IndexWriter<TantivyDocument>,
}

impl Indexer {
    pub fn new(
        index: tantivy::Index,
        num_threads: usize,
        memory_budget: usize,
    ) -> tantivy::Result<Indexer> {
        let writer = index.writer_with_num_threads(num_threads, memory_budget)?;
        Ok(Indexer { writer })
    }

/// Replace whatever is indexed for `record.path` with `record` + `content`.
    /// Single-shard form of [`Indexer::upsert_shards`] — unchanged since #42.
    pub fn upsert(&mut self, record: &FileRecord, content: &str) -> tantivy::Result<u64> {
        self.writer.delete_term(path_term(&record.path));
        self.writer.add_document(build_document(record, content))
    }

    /// Rebuild one source file as `shards.length()` index documents (#42).
    ///
    /// The delete-by-path term is what makes rebuild incremental: it drops
    /// *every* previous shard of that file in one call and touches nothing else,
    /// so a rescanned/re-extracted file can never leave stale shards behind, and
    /// a sharded file shrinking from 30 shards to 3 leaves nothing orphaned.
    /// Returns the opstamp of the last added document.
    pub fn upsert_shards(
        &mut self,
        record: &FileRecord,
        shards: &[FileShard],
    ) -> tantivy::Result<u64> {
        self.writer.delete_term(path_term(&record.path));
        let mut opstamp = 0;
        for shard in shards {
            opstamp = self.writer.add_document(build_shard_document(record, shard))?;
        }
        if shards.is_empty() {
            // a body with no shards still has to stay findable by name
            opstamp = self.writer.add_document(build_document(record, ""))?;
        }
        Ok(opstamp)
    }

    /// Drop every shard indexed for `path`, if any (#42: one path term delete
    /// covers a sharded file completely — no per-shard bookkeeping needed).
    pub fn remove(&mut self, path: &str) -> tantivy::Result<u64> {
        Ok(self.writer.delete_term(path_term(path)))
    }

    /// Commit all pending operations; returns the opstamp.
    pub fn commit(&mut self) -> tantivy::Result<u64> {
        self.writer.commit()
    }
}

/// Term used to delete/replace documents by their path.
pub fn path_term(path: &str) -> Term {
    Term::from_field_text(fields().path, path)
}

/// One shard as it sits in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredShard {
    pub ordinal: i64,
    pub label: String,
    pub text: String,
}

/// Read the stored shards of `path` in ordinal order, at most `max_shards` of them
/// (#42). The preview source is the index snapshot, never the file on disk.
///
/// E6 needs exactly this to verify row-level booleans per shard; today only
/// [`get_stored_content`] consumes it. `None` when the path is not indexed.
pub fn get_stored_shards(
    reader: &tantivy::IndexReader,
    path: &str,
    max_shards: usize,
) -> Option<Vec<StoredShard>> {
    use tantivy::collector::TopDocs;
    use tantivy::query::TermQuery;
    use tantivy::schema::{IndexRecordOption, Value};
    use tantivy::{DocAddress, Order};

    let searcher = reader.searcher();
    let query = TermQuery::new(path_term(path), IndexRecordOption::Basic);
    // Ordinal ordering comes from the `shard` fast column where it exists (fresh
    // indexes). A pre-#42 index has no such column; then the (at most
    // `max_shards`) hits are sorted in memory — every doc of such an index is
    // ordinal 0, i.e. a single-shard file, so the order is the only thing lost.
    let addresses: Vec<DocAddress> = if shard_ordinal_ordered(&searcher) {
        searcher
            .search(
                &query,
                &TopDocs::with_limit(max_shards.max(1))
                    .order_by_fast_field::<i64>(crate::schema::FIELD_SHARD, Order::Asc),
            )
            .ok()?
            .into_iter()
            .map(|(_ord, addr)| addr)
            .collect()
    } else {
        searcher
            .search(
                &query,
                &TopDocs::with_limit(max_shards.max(1)).order_by_score(),
            )
            .ok()?
            .into_iter()
            .map(|(_score, addr)| addr)
            .collect()
    };
    let mut out: Vec<StoredShard> = Vec::with_capacity(addresses.len());
    for addr in addresses {
        let doc: TantivyDocument = searcher.doc(addr).ok()?;
        let text = match doc.get_first(fields().content).and_then(|v| v.as_str()) {
            Some(t) => t.to_string(),
            None => continue,
        };
        out.push(StoredShard {
            ordinal: doc.get_first(fields().shard).and_then(|v| v.as_i64()).unwrap_or(0),
            label: doc
                .get_first(fields().label)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            text,
        });
    }
    out.sort_by_key(|s| s.ordinal);
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// True when every segment exposes the `shard` fast column, i.e. fast-ordering
/// by ordinal is safe (tantivy panics on `order_by_fast_field` otherwise).
fn shard_ordinal_ordered(searcher: &tantivy::Searcher) -> bool {
    !searcher.segment_readers().is_empty()
        && searcher
            .segment_readers()
            .iter()
            .all(|sr| sr.fast_fields().i64(crate::schema::FIELD_SHARD).is_ok())
}

/// Read the stored body for `path` (preview source: index snapshot, never the
/// file on disk). `None` when the path is not in the index.
///
/// For a sharded file (#42) this is the *leading* shard: the preview shows the
/// head of the file, and a whole-file preview of a 30M-character office file is
/// out of scope for v1.
pub fn get_stored_content(reader: &tantivy::IndexReader, path: &str) -> Option<String> {
    get_stored_shards(reader, path, 1)?
        .first()
        .map(|s| s.text.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{FileRecord, FileStatus};
    use crate::schema::{build_schema, register_tokenizers, FIELD_CONTENT, FIELD_NAME};
    use tantivy::collector::TopDocs;
    use tantivy::query::AllQuery;
    use tantivy::schema::Value;
    use tantivy::Index;

    fn sample(path: &str) -> FileRecord {
        FileRecord {
            path: path.to_string(),
            ext: "md".into(),
            category: "text".into(),
            mtime_i64: 1_700_000_000,
            size: 4096,
            indexed_at: Some(1_700_000_100),
            status: FileStatus::Indexed,
            fail_detail: None,
            failed_at: None,
            no_text_layer: false,
        }
    }

    #[test]
    fn name_from_path_takes_last_component() {
        assert_eq!(name_from_path("/Users/demo/notes/readme.md"), "readme.md");
        assert_eq!(name_from_path("plain.txt"), "plain.txt");
        assert_eq!(name_from_path("C:\\tmp\\report.docx"), "report.docx");
        assert_eq!(name_from_path(""), "");
    }

    #[test]
    fn build_document_fills_all_fields() {
        let record = sample("/Users/demo/notes/readme.md");
        let doc = build_document(&record, "全文搜索引擎实现笔记");

        let schema = build_schema();
        let get_str = |name: &str| -> String {
            let field = schema.get_field(name).unwrap();
            doc.get_first(field)
                .and_then(|v| v.as_str().map(|s| s.to_string()))
                .unwrap_or_else(|| panic!("missing str field {name}"))
        };
        let get_i64 = |name: &str| -> i64 {
            let field = schema.get_field(name).unwrap();
            doc.get_first(field)
                .and_then(|v| v.as_i64())
                .unwrap_or_else(|| panic!("missing i64 field {name}"))
        };

        assert_eq!(get_str(FIELD_PATH), record.path);
        assert_eq!(get_str(FIELD_NAME), "readme.md");
        assert_eq!(get_str(FIELD_EXT), "md");
        assert_eq!(get_str(FIELD_CATEGORY), "text");
        assert_eq!(get_i64(FIELD_MTIME), record.mtime_i64);
        assert_eq!(get_i64(FIELD_SIZE), record.size);
        assert_eq!(get_str(FIELD_CONTENT), "全文搜索引擎实现笔记");
        assert_eq!(get_str(FIELD_CONTENT_FUZZY), "全文搜索引擎实现笔记");
        // #92: name_fuzzy carries the file name (recall surface, index-only).
        assert_eq!(get_str(FIELD_NAME_FUZZY), "readme.md");
    }

    fn in_ram() -> Index {
        let schema = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        index
    }

    fn stored_content(index: &Index, reader: &tantivy::IndexReader) -> Option<String> {
        reader.reload().ok()?;
        let searcher = reader.searcher();
        let hits = searcher.search(&AllQuery, &TopDocs::with_limit(4).order_by_score()).ok()?;
        hits.into_iter().next().and_then(|(_, addr)| {
            let doc = searcher.doc::<TantivyDocument>(addr).ok()?;
            let field = index.schema().get_field(FIELD_CONTENT).ok()?;
            doc.get_first(field).and_then(|v| v.as_str().map(|s| s.to_string()))
        })
    }

    #[test]
    fn upsert_commit_is_visible_with_stored_content() {
        let index = in_ram();
        let reader = index.reader().unwrap();
        let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();

        let record = sample("/notes/readme.md");
        indexer.upsert(&record, "全文搜索测试内容").unwrap();
        indexer.commit().unwrap();
        reader.reload().unwrap();

        assert_eq!(reader.searcher().num_docs(), 1);
        assert_eq!(stored_content(&index, &reader).as_deref(), Some("全文搜索测试内容"));
    }

    #[test]
    fn upsert_same_path_replaces_in_place() {
        let index = in_ram();
        let reader = index.reader().unwrap();
        let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();

        let record = sample("/notes/readme.md");
        indexer.upsert(&record, "第一版内容").unwrap();
        indexer.commit().unwrap();
        indexer.upsert(&record, "第二版内容").unwrap();
        indexer.commit().unwrap();
        reader.reload().unwrap();

        assert_eq!(reader.searcher().num_docs(), 1, "replace must not duplicate");
        assert_eq!(stored_content(&index, &reader).as_deref(), Some("第二版内容"));
    }

    #[test]
    fn remove_drops_document() {
        let index = in_ram();
        let reader = index.reader().unwrap();
        let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();

        let record = sample("/notes/readme.md");
        indexer.upsert(&record, "将被删除").unwrap();
        indexer.commit().unwrap();
        reader.reload().unwrap();
        assert_eq!(reader.searcher().num_docs(), 1);

        indexer.remove("/notes/readme.md").unwrap();
        indexer.commit().unwrap();
        reader.reload().unwrap();
        assert_eq!(reader.searcher().num_docs(), 0);
    }

    #[test]
    fn get_stored_content_returns_body_or_none() {
        let index = tantivy::Index::create_in_ram(build_schema());
        crate::schema::register_tokenizers(&index);
        let reader = index.reader().unwrap();
        let mut indexer = Indexer::new(index, 1, 15_000_000).unwrap();
        let rec = FileRecord {
            path: "/x/a.txt".into(),
            ext: "txt".into(),
            category: "text".into(),
            mtime_i64: 1,
            size: 3,
            indexed_at: None,
            status: FileStatus::Indexed,
            fail_detail: None,
            failed_at: None,
            no_text_layer: false,
        };
        indexer.upsert(&rec, "正文 ABC").unwrap();
        indexer.commit().unwrap();
        reader.reload().unwrap();
        assert_eq!(
            get_stored_content(&reader, "/x/a.txt").as_deref(),
            Some("正文 ABC")
        );
        assert_eq!(get_stored_content(&reader, "/x/none.txt"), None);
    }
    #[test]
    fn upsert_shards_writes_multiple_docs_and_remove_cleans_all() {
        let index = in_ram();
        let reader = index.reader().unwrap();
        let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
        let rec = sample("/data/report.xlsx");

        let shards = vec![
            FileShard { ordinal: 0, label: "Sheet1".into(), text: "表头\na1\n".into() },
            FileShard { ordinal: 1, label: "Sheet1".into(), text: "a2\na3\n".into() },
            FileShard { ordinal: 2, label: "Sheet2".into(), text: "表头2\nb1\n".into() },
        ];
        indexer.upsert_shards(&rec, &shards).unwrap();
        indexer.commit().unwrap();
        reader.reload().unwrap();
        assert_eq!(reader.searcher().num_docs(), 3, "three shards = three docs");

        let out = get_stored_shards(&reader, &rec.path, 10).unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].ordinal, 0);
        assert_eq!(out[0].label, "Sheet1");
        assert_eq!(out[1].ordinal, 1);
        assert_eq!(out[2].label, "Sheet2");

        // rebuild with fewer shards: old shards must not remain
        let fewer = vec![FileShard { ordinal: 0, label: "Sheet1".into(), text: "only\n".into() }];
        indexer.upsert_shards(&rec, &fewer).unwrap();
        indexer.commit().unwrap();
        reader.reload().unwrap();
        assert_eq!(reader.searcher().num_docs(), 1, "residue shards must be gone");
        let again = get_stored_shards(&reader, &rec.path, 10).unwrap();
        assert_eq!(again[0].text, "only\n");

        // remove drops everything
        indexer.remove(&rec.path).unwrap();
        indexer.commit().unwrap();
        reader.reload().unwrap();
        assert_eq!(reader.searcher().num_docs(), 0);
    }

    #[test]
    fn get_stored_content_returns_leading_shard_for_sharded_file() {
        let index = in_ram();
        let reader = index.reader().unwrap();
        let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
        let rec = sample("/data/report.xlsx");
        let shards = vec![
            FileShard { ordinal: 0, label: "S1".into(), text: "HEAD\n".into() },
            FileShard { ordinal: 1, label: "S1".into(), text: "TAIL\n".into() },
        ];
        indexer.upsert_shards(&rec, &shards).unwrap();
        indexer.commit().unwrap();
        reader.reload().unwrap();
        assert_eq!(get_stored_content(&reader, &rec.path).as_deref(), Some("HEAD\n"));
    }
}
