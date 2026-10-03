use std::sync::OnceLock;

use tantivy::schema::{Field, TantivyDocument};
use tantivy::Term;

use crate::registry::FileRecord;
use crate::schema::{
    build_schema, FIELD_CATEGORY, FIELD_CONTENT, FIELD_CONTENT_FUZZY, FIELD_EXT, FIELD_MTIME,
    FIELD_NAME, FIELD_PATH, FIELD_SIZE,
};

/// Cached `Field` handles resolved once against the deterministic schema.
pub struct FieldSet {
    pub path: Field,
    pub name: Field,
    pub ext: Field,
    pub category: Field,
    pub mtime: Field,
    pub size: Field,
    pub content: Field,
    pub content_fuzzy: Field,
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
            content: get(FIELD_CONTENT),
            content_fuzzy: get(FIELD_CONTENT_FUZZY),
        }
    })
}

/// Extract the file name (last path component) for the indexed `name` field.
pub fn name_from_path(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or("").to_string()
}

/// Build the tantivy document for a record plus its extracted text content.
pub fn build_document(record: &FileRecord, content: &str) -> TantivyDocument {
    let f = fields();
    tantivy::doc!(
        f.path => record.path.clone(),
        f.name => name_from_path(&record.path),
        f.ext => record.ext.clone(),
        f.category => record.category.clone(),
        f.mtime => record.mtime_i64,
        f.size => record.size,
        f.content => content.to_string(),
        f.content_fuzzy => content.to_string()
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
    pub fn upsert(&mut self, record: &FileRecord, content: &str) -> tantivy::Result<u64> {
        self.writer.delete_term(path_term(&record.path));
        self.writer.add_document(build_document(record, content))
    }

    /// Drop the document for `path`, if any.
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

/// Read the stored full body for `path` (preview source: index snapshot,
/// never the file on disk). `None` when the path is not in the index.
pub fn get_stored_content(reader: &tantivy::IndexReader, path: &str) -> Option<String> {
    use tantivy::collector::TopDocs;
    use tantivy::query::TermQuery;
    use tantivy::schema::{IndexRecordOption, Value};

    let searcher = reader.searcher();
    let query = TermQuery::new(path_term(path), IndexRecordOption::Basic);
    let top = searcher.search(&query, &TopDocs::with_limit(1).order_by_score()).ok()?;
    let (_score, addr) = *top.first()?;
    let doc: TantivyDocument = searcher.doc(addr).ok()?;
    doc.get_first(fields().content)?
        .as_str()
        .map(str::to_string)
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
}
