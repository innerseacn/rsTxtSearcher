use tantivy::schema::{
    IndexRecordOption, Schema, TextFieldIndexing, TextOptions, FAST, INDEXED, STORED, STRING,
};
use tantivy::Index;

pub const FIELD_PATH: &str = "path";
pub const FIELD_NAME: &str = "name";
pub const FIELD_EXT: &str = "ext";
pub const FIELD_CATEGORY: &str = "category";
pub const FIELD_MTIME: &str = "mtime_i64";
pub const FIELD_SIZE: &str = "size";
/// Shard ordinal inside its source file (0-based; 0 for single-shard files).
/// Present since #42 — an index written before it reports every doc as 0.
pub const FIELD_SHARD: &str = "shard";
/// Sheet name / section heading of the shard (display only, see `shards::FileShard`).
pub const FIELD_LABEL: &str = "label";
pub const FIELD_CONTENT: &str = "content";
pub const FIELD_CONTENT_FUZZY: &str = "content_fuzzy";

pub const TOKENIZER_JIEBA: &str = "jieba";
pub const TOKENIZER_FUZZY: &str = "cjk_ngram";

pub fn build_schema() -> Schema {
    let mut builder = Schema::builder();

    let jieba_indexing = TextFieldIndexing::default()
        .set_tokenizer(TOKENIZER_JIEBA)
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let fuzzy_indexing = TextFieldIndexing::default()
        .set_tokenizer(TOKENIZER_FUZZY)
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);

// FAST (new indexes only, #42): the result layer groups shards by path while
    // ranking candidates, and a stored read per candidate would drag a whole
    // ~1M-char shard into memory just to learn its file. Indexes created before
    // this field had no fast column — callers must fall back (see search.rs).
    builder.add_text_field(FIELD_PATH, STRING | STORED | FAST);
    builder.add_text_field(
        FIELD_NAME,
        TextOptions::default()
            .set_stored()
            .set_indexing_options(jieba_indexing.clone()),
    );
    builder.add_text_field(FIELD_EXT, STRING | STORED);
    builder.add_text_field(FIELD_CATEGORY, STRING | STORED);
    builder.add_i64_field(FIELD_MTIME, INDEXED | STORED | FAST);
    builder.add_i64_field(FIELD_SIZE, INDEXED | STORED | FAST);
    // Shard bookkeeping (#42): ordinal within the file + sheet/section label.
    builder.add_i64_field(FIELD_SHARD, INDEXED | STORED | FAST);
    builder.add_text_field(FIELD_LABEL, STRING | STORED);
    builder.add_text_field(
        FIELD_CONTENT,
        TextOptions::default()
            .set_stored()
            .set_indexing_options(jieba_indexing),
    );
    builder.add_text_field(
        FIELD_CONTENT_FUZZY,
        TextOptions::default().set_indexing_options(fuzzy_indexing),
    );

    builder.build()
}

pub fn register_tokenizers(index: &Index) {
    let manager = index.tokenizers();
    manager.register(TOKENIZER_JIEBA, crate::tokenizer::jieba_analyzer());
    manager.register(TOKENIZER_FUZZY, crate::tokenizer::fuzzy_analyzer());
}

/// Open an existing index dir (re-registering tokenizers on the new handle)
/// or create a fresh one with the canonical schema. Tokenizer registration is
/// per-handle, so every code path that opens an index must go through here.
pub fn open_index_or_create(index_dir: &std::path::Path) -> tantivy::Result<Index> {
    std::fs::create_dir_all(index_dir)?;
    let index = if index_dir.join("meta.json").exists() {
        Index::open_in_dir(index_dir)?
    } else {
        Index::create_in_dir(index_dir, build_schema())?
    };
    register_tokenizers(&index);
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::schema::{FieldType, TextFieldIndexing};

    fn text_tokenizer(schema: &Schema, name: &str) -> String {
        let field = schema.get_field(name).expect(name);
        let entry = schema.get_field_entry(field);
        match entry.field_type() {
            FieldType::Str(opts) => opts
                .get_indexing_options()
                .map(|o: &TextFieldIndexing| o.tokenizer().to_string())
                .unwrap_or_default(),
            _ => panic!("field {name} is not Str"),
        }
    }

    #[test]
    fn all_fields_exist() {
        let schema = build_schema();
        for name in [
            FIELD_PATH,
            FIELD_NAME,
            FIELD_EXT,
            FIELD_CATEGORY,
            FIELD_MTIME,
            FIELD_SIZE,
            FIELD_SHARD,
            FIELD_LABEL,
            FIELD_CONTENT,
            FIELD_CONTENT_FUZZY,
        ] {
            schema.get_field(name).unwrap_or_else(|_| panic!("missing field {name}"));
        }
    }

    #[test]
    fn content_stored_fuzzy_not_stored() {
        let schema = build_schema();
        let content = schema.get_field(FIELD_CONTENT).unwrap();
        let fuzzy = schema.get_field(FIELD_CONTENT_FUZZY).unwrap();
        assert!(schema.get_field_entry(content).is_stored(), "content must be stored (Q1a)");
        assert!(!schema.get_field_entry(fuzzy).is_stored(), "fuzzy field is index-only");
    }

    #[test]
    fn precise_fields_use_jieba_tokenizer() {
        let schema = build_schema();
        assert_eq!(text_tokenizer(&schema, FIELD_NAME), TOKENIZER_JIEBA);
        assert_eq!(text_tokenizer(&schema, FIELD_CONTENT), TOKENIZER_JIEBA);
    }

    #[test]
    fn fuzzy_field_uses_ngram_tokenizer() {
        let schema = build_schema();
        assert_eq!(text_tokenizer(&schema, FIELD_CONTENT_FUZZY), TOKENIZER_FUZZY);
    }

    #[test]
    fn raw_fields_are_untokenized() {
        let schema = build_schema();
        for name in [FIELD_PATH, FIELD_EXT, FIELD_CATEGORY] {
            assert_eq!(text_tokenizer(&schema, name), "raw", "{name} must be raw");
        }
    }

    #[test]
    fn path_is_indexed_for_delete_by_term() {
        let schema = build_schema();
        let path = schema.get_field(FIELD_PATH).unwrap();
        let entry = schema.get_field_entry(path);
        assert!(entry.is_indexed(), "path must be indexed so we can delete/update by path");
        assert!(entry.is_stored());
        assert!(entry.is_fast(), "path fast (shard grouping without stored reads, #42)");
    }

    #[test]
    fn mtime_and_size_are_indexed_stored_fast() {
        let schema = build_schema();
        for name in [FIELD_MTIME, FIELD_SIZE, FIELD_SHARD] {
            let field = schema.get_field(name).unwrap();
            let entry = schema.get_field_entry(field);
            assert!(entry.is_indexed(), "{name} indexed (range filter)");
            assert!(entry.is_stored(), "{name} stored");
            assert!(entry.is_fast(), "{name} fast (sort)");
        }
    }

    #[test]
    fn register_tokenizers_registers_both_analyzers() {
        let schema = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let manager = index.tokenizers();
        assert!(manager.get(TOKENIZER_JIEBA).is_some(), "jieba analyzer registered");
        assert!(manager.get(TOKENIZER_FUZZY).is_some(), "fuzzy analyzer registered");
    }

    #[test]
    fn open_index_or_create_creates_with_tokenizers() {
        let dir = std::env::temp_dir().join(format!("rstxt-oid-{}-a", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let index = open_index_or_create(&dir).unwrap();
        assert!(index.tokenizers().get(TOKENIZER_JIEBA).is_some(), "fresh create registers jieba");
        assert!(index.tokenizers().get(TOKENIZER_FUZZY).is_some());
        assert!(dir.join("meta.json").exists(), "index dir materialised");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_index_or_create_reopen_reregisters_tokenizers() {
        let dir = std::env::temp_dir().join(format!("rstxt-oid-{}-b", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = open_index_or_create(&dir).unwrap();
        drop(first);
        let second = open_index_or_create(&dir).unwrap();
        assert!(second.tokenizers().get(TOKENIZER_JIEBA).is_some(), "reopen keeps jieba");
        drop(second);
        let third = open_index_or_create(&dir).unwrap();
        assert!(third.tokenizers().get(TOKENIZER_FUZZY).is_some(), "idempotent third open");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
