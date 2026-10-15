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
/// Ngram 1–2, index-only (#92): name-side recall for precise mode. Content
/// matching became literal substring, but the name stays jieba-tokenized for
/// indexing — precise-mode queries recall name candidates through this field
/// and verify them by reading the stored `name`. Old indexes are wiped and
/// rebuilt by `ensure_index_schema` (schema drift, no migration code).
pub const FIELD_NAME_FUZZY: &str = "name_fuzzy";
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
        TextOptions::default().set_indexing_options(fuzzy_indexing.clone()),
    );
    // #92: name-side recall for precise mode (ngram 1–2, index-only). Content
    // precise matching is verified against the stored text, so only recall
    // happens here — the field itself is never stored or returned.
    builder.add_text_field(
        FIELD_NAME_FUZZY,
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

/// Schema-compatibility pre-flight for the derived data under `data_dir`
/// (`index/` + `meta.db`). MUST run before anything opens either file — the
/// two production gates are `setup_state` (app crate) and `Service::start_in`.
///
/// Why this exists: field handles are positional ordinals resolved against
/// `build_schema()` (the schema this binary was compiled with), while an
/// existing `index/meta.json` carries the schema it was written with. When
/// the two drift — #42 inserted `shard`/`label`, moving `content` from
/// ordinal 6 to 8 — every search resolves `content`/`content_fuzzy` one slot
/// too far and tantivy panics in `Schema::get_field_entry` (index out of
/// bounds). Sync Tauri commands run on the main thread, so the panic aborts
/// the whole app (crash reports of 2026-10-05: `SnippetGenerator::create` →
/// `tokenizer_for_field` → bounds panic).
///
/// On mismatch both derived files are wiped and the startup scan rebuilds
/// them (ADR-0002: derived data is disposable; `config.toml` is never
/// touched). The registry must go together with the index: its `files` table
/// is the incremental-scan baseline, and a fresh index kept against a stale
/// baseline would never reindex unchanged files.
///
/// Returns `true` when a rebuild was triggered. A matching schema must stay a
/// strict no-op — `meta.json` round-trips through tantivy's serialization,
/// and any false positive here would rescan the whole corpus on every launch.
pub fn ensure_index_schema(data_dir: &std::path::Path) -> tantivy::Result<bool> {
    let index_dir = data_dir.join("index");
    if !index_dir.join("meta.json").exists() {
        // Fresh data dir: `open_index_or_create` builds a matching one.
        return Ok(false);
    }
    let on_disk = Index::open_in_dir(&index_dir)?.schema();
    let expected = build_schema();
    if on_disk == expected {
        return Ok(false);
    }
    std::fs::remove_dir_all(&index_dir)?;
    let registry = data_dir.join("meta.db");
    if registry.exists() {
        std::fs::remove_file(registry)?;
    }
    // Log AFTER the wipe so the line never claims a rebuild that did not happen.
    log_rebuild(
        data_dir,
        &format!(
            "index schema mismatch: {} fields on disk, {} expected (index written by an older build): wiped index/ + meta.db, the startup scan rebuilds",
            on_disk.fields().count(),
            expected.fields().count(),
        ),
    );
    Ok(true)
}

/// Append one line to `<data dir>/logs/startup.log`. Best-effort: a logging
/// failure must never block startup (mirrors `paths::log_fallback`).
fn log_rebuild(data_dir: &std::path::Path, message: &str) {
    use std::io::Write as _;
    let logs = data_dir.join("logs");
    if std::fs::create_dir_all(&logs).is_err() {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join("startup.log"))
    {
        let _ = file.write_all(format!("[{now}] {message}\n").as_bytes());
    }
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
            FIELD_NAME_FUZZY,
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

    /// #92: `name_fuzzy` mirrors `content_fuzzy` — ngram recall surface for the
    /// file name, index-only (never stored, never returned).
    #[test]
    fn name_fuzzy_is_index_only_ngram() {
        let schema = build_schema();
        let name_fuzzy = schema.get_field(FIELD_NAME_FUZZY).unwrap();
        let entry = schema.get_field_entry(name_fuzzy);
        assert!(!entry.is_stored(), "name_fuzzy is index-only");
        assert_eq!(text_tokenizer(&schema, FIELD_NAME_FUZZY), TOKENIZER_FUZZY);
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
    /// Pre-#42 on-disk layout (8 fields, no `shard`/`label`): the exact drift
    /// `ensure_index_schema` exists for — this is what `~/.rstxt/index`
    /// written before 2026-10-03 still carries.
    fn legacy_schema() -> Schema {
        let mut builder = Schema::builder();
        let jieba = TextFieldIndexing::default()
            .set_tokenizer(TOKENIZER_JIEBA)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions);
        let fuzzy = TextFieldIndexing::default()
            .set_tokenizer(TOKENIZER_FUZZY)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions);
        builder.add_text_field(FIELD_PATH, STRING | STORED);
        builder.add_text_field(
            FIELD_NAME,
            TextOptions::default().set_stored().set_indexing_options(jieba.clone()),
        );
        builder.add_text_field(FIELD_EXT, STRING | STORED);
        builder.add_text_field(FIELD_CATEGORY, STRING | STORED);
        builder.add_i64_field(FIELD_MTIME, INDEXED | STORED | FAST);
        builder.add_i64_field(FIELD_SIZE, INDEXED | STORED | FAST);
        builder.add_text_field(
            FIELD_CONTENT,
            TextOptions::default().set_stored().set_indexing_options(jieba),
        );
        builder.add_text_field(
            FIELD_CONTENT_FUZZY,
            TextOptions::default().set_indexing_options(fuzzy),
        );
        builder.build()
    }

    /// Pre-#92 on-disk layout (10 fields: the #42 schema plus everything up to
    /// 2026-10-06, but no `name_fuzzy`). What `~/.rstxt/index` written by a
    /// pre-#92 build still carries.
    fn pre_92_schema() -> Schema {
        let mut builder = Schema::builder();
        let jieba = TextFieldIndexing::default()
            .set_tokenizer(TOKENIZER_JIEBA)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions);
        let fuzzy = TextFieldIndexing::default()
            .set_tokenizer(TOKENIZER_FUZZY)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions);
        builder.add_text_field(FIELD_PATH, STRING | STORED | FAST);
        builder.add_text_field(
            FIELD_NAME,
            TextOptions::default().set_stored().set_indexing_options(jieba.clone()),
        );
        builder.add_text_field(FIELD_EXT, STRING | STORED);
        builder.add_text_field(FIELD_CATEGORY, STRING | STORED);
        builder.add_i64_field(FIELD_MTIME, INDEXED | STORED | FAST);
        builder.add_i64_field(FIELD_SIZE, INDEXED | STORED | FAST);
        builder.add_i64_field(FIELD_SHARD, INDEXED | STORED | FAST);
        builder.add_text_field(FIELD_LABEL, STRING | STORED);
        builder.add_text_field(
            FIELD_CONTENT,
            TextOptions::default().set_stored().set_indexing_options(jieba),
        );
        builder.add_text_field(
            FIELD_CONTENT_FUZZY,
            TextOptions::default().set_indexing_options(fuzzy),
        );
        builder.build()
    }

    fn ensure_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rstxt-eis-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn ensure_wipes_index_written_by_older_schema() {
        let dir = ensure_dir("a");
        std::fs::create_dir_all(dir.join("index")).unwrap();
        Index::create_in_dir(dir.join("index"), legacy_schema()).unwrap();
        std::fs::write(dir.join("meta.db"), b"registry baseline").unwrap();

        assert!(ensure_index_schema(&dir).unwrap(), "legacy schema must trigger rebuild");
        assert!(!dir.join("index").exists(), "stale index wiped");
        assert!(!dir.join("meta.db").exists(), "registry baseline wiped with it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The #92 change in one test: the previous 10-field schema (no
    /// `name_fuzzy`) must trip the same pre-flight, so upgrading the app
    /// wipes and rebuilds old indexes instead of migrating them.
    #[test]
    fn ensure_wipes_pre_92_schema_without_name_fuzzy() {
        let dir = ensure_dir("a92");
        std::fs::create_dir_all(dir.join("index")).unwrap();
        Index::create_in_dir(dir.join("index"), pre_92_schema()).unwrap();
        std::fs::write(dir.join("meta.db"), b"registry baseline").unwrap();

        assert!(ensure_index_schema(&dir).unwrap(), "pre-#92 schema must trigger rebuild");
        assert!(!dir.join("index").exists(), "stale index wiped");
        assert!(!dir.join("meta.db").exists(), "registry baseline wiped with it");
    }

    #[test]
    fn ensure_wipes_stale_index_even_without_registry() {
        let dir = ensure_dir("b");
        std::fs::create_dir_all(dir.join("index")).unwrap();
        Index::create_in_dir(dir.join("index"), legacy_schema()).unwrap();

        assert!(ensure_index_schema(&dir).unwrap());
        assert!(!dir.join("index").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_keeps_matching_index_and_registry() {
        // Roundtrip guard as well: a schema written by open_index_or_create
        // must read back equal, or every launch would rebuild the index.
        let dir = ensure_dir("c");
        drop(open_index_or_create(&dir.join("index")).unwrap());
        std::fs::write(dir.join("meta.db"), b"registry baseline").unwrap();

        assert!(!ensure_index_schema(&dir).unwrap(), "current schema must not rebuild");
        assert!(dir.join("index").join("meta.json").exists(), "index kept");
        assert!(dir.join("meta.db").exists(), "registry kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_is_noop_without_index() {
        let dir = ensure_dir("d");
        assert!(!ensure_index_schema(&dir).unwrap());
        assert!(!dir.join("index").exists(), "the check itself creates nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

}
