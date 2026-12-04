use std::path::{Path, PathBuf};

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
/// rebuilt by [`DerivedPair::repair_all`] (schema drift, no migration code).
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

/// Stable machine code for one derived-pair repair (decision #253). Codes
/// appear in `startup.log` and test assertions only — never on an IPC DTO.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepairCode {
    /// `index/` is gone while `meta.db` still claims indexed rows.
    NoIndexStaleBaseline,
    /// `index/meta.json` was written by a different schema than this build.
    SchemaDrift,
    /// `index/` exists but holds 0 documents while `meta.db` claims indexed rows.
    EmptyIndexStaleBaseline,
}

impl RepairCode {
    /// The log/assertion spelling. Stable — do not rename without updating
    /// `docs/manual-test-checklist.md` (AP section) and the log assertions.
    pub fn as_str(self) -> &'static str {
        match self {
            RepairCode::NoIndexStaleBaseline => "no-index-stale-baseline",
            RepairCode::SchemaDrift => "schema-drift",
            RepairCode::EmptyIndexStaleBaseline => "empty-index-stale-baseline",
        }
    }
}

impl std::fmt::Display for RepairCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One wiped derived pair. `dir` is the data dir that owned it: the main
/// library's data dir, or an in-place library's `<root>/.rstxt-index`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repair {
    pub code: RepairCode,
    pub dir: PathBuf,
    pub message: String,
}

/// The derived pair under one data dir: `index/` (Tantivy) + `meta.db`
/// (incremental baseline). The two files are disposable together (ADR-0002):
/// `config.toml` is never touched, and no old directory is migrated or deleted
/// beyond the pair itself.
pub struct DerivedPair;

impl DerivedPair {
    /// Schema-compatibility pre-flight over every data dir that may hold a
    /// derived pair — the main library plus each in-place library. MUST run
    /// before anything opens either file; the three production entry points
    /// are `setup_state` (app crate), `Service::start_in` and
    /// `build_local_index` (service crate).
    ///
    /// Returns one [`Repair`] per wiped pair, in input order. A missing or
    /// unreadable-by-absence dir is a strict no-op (it contributes nothing),
    /// so callers pass every configured local data dir, including ones whose
    /// root is gone or occupied by a plain file, without special-casing them —
    /// and never fall back to repairing the global library in their place.
    pub fn repair_all(dirs: &[PathBuf]) -> tantivy::Result<Vec<Repair>> {
        let mut repairs = Vec::new();
        for dir in dirs {
            if let Some(repair) = Self::repair_one(dir)? {
                repairs.push(repair);
            }
        }
        Ok(repairs)
    }

    /// Why this exists: field handles are positional ordinals resolved against
    /// `build_schema()` (the schema this binary was compiled with), while an
    /// existing `index/meta.json` carries the schema it was written with. When
    /// the two drift — #42 inserted `shard`/`label`, moving `content` from
    /// ordinal 6 to 8 — every search resolves `content`/`content_fuzzy` one
    /// slot too far and tantivy panics in `Schema::get_field_entry` (index out
    /// of bounds). Sync Tauri commands run on the main thread, so the panic
    /// aborts the whole app (crash reports of 2026-10-05:
    /// `SnippetGenerator::create` → `tokenizer_for_field` → bounds panic).
    ///
    /// On mismatch both derived files are wiped and the startup scan rebuilds
    /// them. The registry must go together with the index: its `files` table
    /// is the incremental-scan baseline, and a fresh index kept against a stale
    /// baseline would never reindex unchanged files.
    ///
    /// The same pairing is enforced for a *matching* schema that has lost its
    /// segments (empty index + non-empty `status=indexed` baseline), for the
    /// same reason: the incremental scan sees every file as unchanged and
    /// never rebuilds, so search stays silently empty forever.
    ///
    /// A genuinely fresh/consistent pair stays a strict no-op — `meta.json`
    /// round-trips through tantivy's serialization, and any false positive
    /// here would rescan on every launch.
    fn repair_one(data_dir: &Path) -> tantivy::Result<Option<Repair>> {
        let index_dir = data_dir.join("index");
        if !index_dir.join("meta.json").exists() {
            // No index at all. A fresh data dir has no registry and is a strict
            // no-op. But a surviving meta.db with indexed rows means the index
            // was lost — its baseline would keep every unchanged file from
            // being reindexed, so wipe it and let the startup scan rebuild.
            if registry_claims_indexed(data_dir) {
                let registry = data_dir.join("meta.db");
                if registry.exists() {
                    std::fs::remove_file(registry)?;
                }
                // Log AFTER the wipe so the line never claims a rebuild that
                // did not happen.
                return Ok(Some(record(
                    data_dir,
                    RepairCode::NoIndexStaleBaseline,
                    "no index/ but meta.db has indexed rows: wiped stale baseline, the startup scan rebuilds",
                )));
            }
            return Ok(None);
        }
        let expected = build_schema();
        // Keep the Tantivy handles inside a scope: on Windows an open reader
        // holds file locks that would keep the wipe below from removing the
        // directory.
        let (drift, on_disk_fields, num_docs) = {
            let index = Index::open_in_dir(&index_dir)?;
            let schema = index.schema();
            let drift = schema != expected;
            let num_docs = if drift {
                0
            } else {
                index.reader()?.searcher().num_docs()
            };
            (drift, schema.fields().count(), num_docs)
        };
        if drift {
            wipe_derived(data_dir)?;
            return Ok(Some(record(
                data_dir,
                RepairCode::SchemaDrift,
                format!(
                    "index schema mismatch: {on_disk_fields} fields on disk, {} expected (index written by an older build): wiped index/ + meta.db, the startup scan rebuilds",
                    expected.fields().count(),
                ),
            )));
        }
        if num_docs == 0 && registry_claims_indexed(data_dir) {
            wipe_derived(data_dir)?;
            return Ok(Some(record(
                data_dir,
                RepairCode::EmptyIndexStaleBaseline,
                "empty index with a stale files baseline: index/ has 0 documents but meta.db has indexed rows; wiped index/ + meta.db, the startup scan rebuilds",
            )));
        }
        Ok(None)
    }
}

/// Build the returned [`Repair`] and append its one log line. Every caller of
/// this helper has already wiped the pair, so the log never precedes the act.
fn record(data_dir: &Path, code: RepairCode, message: impl Into<String>) -> Repair {
    let message = message.into();
    log_repair(data_dir, code, &message);
    Repair {
        code,
        dir: data_dir.to_path_buf(),
        message,
    }
}

/// True when meta.db still claims at least one file was indexed while the
/// index itself holds no documents — the incremental scan would never rebuild
/// it. Read-only: a missing, unreadable or older-schema database is never a
/// reason to wipe (only the desktop app migrates; the agent reads read-only).
fn registry_claims_indexed(data_dir: &Path) -> bool {
    let path = data_dir.join("meta.db");
    if !path.exists() {
        return false;
    }
    let Ok(conn) =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return false;
    };
    conn.query_row("SELECT 1 FROM files WHERE status = 'indexed' LIMIT 1", [], |_| Ok(()))
        .is_ok()
}

/// Remove both derived files as one unit. The index must never outlive its
/// incremental baseline or the other way around.
fn wipe_derived(data_dir: &Path) -> tantivy::Result<()> {
    std::fs::remove_dir_all(data_dir.join("index"))?;
    let registry = data_dir.join("meta.db");
    if registry.exists() {
        std::fs::remove_file(registry)?;
    }
    Ok(())
}

/// Append one `<data dir>/logs/startup.log` line: `[unix] <code>: <message>`.
/// Best-effort: a logging failure must never block startup (mirrors
/// `paths::log_fallback`). Deliberately not `scan-failures.log` — a repair is
/// not a declined file (#253).
fn log_repair(data_dir: &Path, code: RepairCode, message: &str) {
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
        let _ = file.write_all(format!("[{now}] {code}: {message}\n").as_bytes());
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
    /// [`DerivedPair::repair_all`] exists for — this is what `~/.rstxt/index`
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

    /// The two data-dir shapes `repair_all` sees in production: the main
    /// library (`<data dir>`) and an in-place library (`<root>/.rstxt-index`).
    /// Both hold the same `index/` + `meta.db` pair, so every repair class is
    /// asserted through both shapes in one call.
    fn data_dir_shapes(tag: &str) -> (PathBuf, Vec<(&'static str, PathBuf)>) {
        let base = ensure_dir(tag);
        let dirs = vec![
            ("main", base.join("data")),
            ("local", base.join("root").join(".rstxt-index")),
        ];
        (base, dirs)
    }

    fn dir_list(dirs: &[(&'static str, PathBuf)]) -> Vec<PathBuf> {
        dirs.iter().map(|(_, dir)| dir.clone()).collect()
    }

    fn seed_indexed_baseline(data_dir: &Path) {
        let conn = rusqlite::Connection::open(data_dir.join("meta.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE files (path TEXT PRIMARY KEY, status TEXT NOT NULL);
             INSERT INTO files(path, status) VALUES ('/ghost.txt', 'indexed');",
        )
        .unwrap();
    }

    fn assert_repairs(
        repairs: &[Repair],
        dirs: &[(&'static str, PathBuf)],
        code: RepairCode,
    ) {
        assert_eq!(repairs.len(), dirs.len(), "one repair per stale dir");
        for (repair, (tag, dir)) in repairs.iter().zip(dirs) {
            assert_eq!(repair.code, code, "{tag}");
            assert_eq!(&repair.dir, dir, "{tag}: repair points at the wiped data dir");
            let log = std::fs::read_to_string(dir.join("logs").join("startup.log"))
                .unwrap_or_else(|e| panic!("{tag}: startup.log missing: {e}"));
            assert!(
                log.contains(&format!("{}: {}", code.as_str(), repair.message)),
                "{tag}: log must carry the stable code + human message: {log}"
            );
        }
    }

    /// Class 1 — `index/` is gone while `meta.db` still claims indexed rows.
    /// Previously only the service covered this class; the core layer must
    /// report it as a repair like the other two (decision #253).
    #[test]
    fn repair_wipes_missing_index_with_stale_baseline_for_main_and_local() {
        let (base, dirs) = data_dir_shapes("missing-index");
        for (_, dir) in &dirs {
            std::fs::create_dir_all(dir).unwrap();
            // `config.toml` must never be touched by a repair (ADR-0002).
            std::fs::write(dir.join("config.toml"), "scan_interval = \"30s\"\n").unwrap();
            seed_indexed_baseline(dir);
        }

        let repairs = DerivedPair::repair_all(&dir_list(&dirs)).unwrap();
        assert_repairs(&repairs, &dirs, RepairCode::NoIndexStaleBaseline);
        for (tag, dir) in &dirs {
            assert!(!dir.join("meta.db").exists(), "{tag}: stale baseline wiped");
            assert_eq!(
                std::fs::read_to_string(dir.join("config.toml")).unwrap(),
                "scan_interval = \"30s\"\n",
                "{tag}: config.toml is never rewritten"
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Class 2 — the pre-#42 layout (8 fields, no `shard`/`label`) is the exact
    /// drift `repair_all` exists for: what `~/.rstxt/index` written before
    /// 2026-10-03 still carries.
    #[test]
    fn repair_wipes_index_written_by_older_schema_for_main_and_local() {
        let (base, dirs) = data_dir_shapes("drift");
        for (_, dir) in &dirs {
            std::fs::create_dir_all(dir.join("index")).unwrap();
            Index::create_in_dir(dir.join("index"), legacy_schema()).unwrap();
            std::fs::write(dir.join("meta.db"), b"registry baseline").unwrap();
        }

        let repairs = DerivedPair::repair_all(&dir_list(&dirs)).unwrap();
        assert_repairs(&repairs, &dirs, RepairCode::SchemaDrift);
        for (tag, dir) in &dirs {
            assert!(!dir.join("index").exists(), "{tag}: stale index wiped");
            assert!(!dir.join("meta.db").exists(), "{tag}: registry baseline wiped with it");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The #92 change in one test: the previous 10-field schema (no
    /// `name_fuzzy`) must trip the same pre-flight, so upgrading the app
    /// wipes and rebuilds old indexes instead of migrating them.
    #[test]
    fn repair_wipes_pre_92_schema_without_name_fuzzy_for_main_and_local() {
        let (base, dirs) = data_dir_shapes("drift92");
        for (_, dir) in &dirs {
            std::fs::create_dir_all(dir.join("index")).unwrap();
            Index::create_in_dir(dir.join("index"), pre_92_schema()).unwrap();
            std::fs::write(dir.join("meta.db"), b"registry baseline").unwrap();
        }

        let repairs = DerivedPair::repair_all(&dir_list(&dirs)).unwrap();
        assert_repairs(&repairs, &dirs, RepairCode::SchemaDrift);
        for (tag, dir) in &dirs {
            assert!(!dir.join("index").exists(), "{tag}: stale index wiped");
            assert!(!dir.join("meta.db").exists(), "{tag}: registry baseline wiped with it");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Drift is repaired even when no registry survives — the index alone is
    /// enough of a reason to wipe the pair.
    #[test]
    fn repair_wipes_drifted_index_without_registry() {
        let (base, dirs) = data_dir_shapes("drift-no-db");
        for (_, dir) in &dirs {
            std::fs::create_dir_all(dir.join("index")).unwrap();
            Index::create_in_dir(dir.join("index"), legacy_schema()).unwrap();
        }

        let repairs = DerivedPair::repair_all(&dir_list(&dirs)).unwrap();
        assert_repairs(&repairs, &dirs, RepairCode::SchemaDrift);
        for (tag, dir) in &dirs {
            assert!(!dir.join("index").exists(), "{tag}: stale index wiped");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Class 3 — a matching-schema index that has lost its segments while
    /// meta.db still claims a file was indexed. The incremental scan trusts
    /// that baseline and never reindexes the unchanged file, so search stays
    /// empty across every restart unless both files are wiped.
    #[test]
    fn repair_wipes_empty_index_with_stale_baseline_for_main_and_local() {
        let (base, dirs) = data_dir_shapes("empty-stale");
        for (_, dir) in &dirs {
            drop(open_index_or_create(&dir.join("index")).unwrap());
            seed_indexed_baseline(dir);
        }

        let repairs = DerivedPair::repair_all(&dir_list(&dirs)).unwrap();
        assert_repairs(&repairs, &dirs, RepairCode::EmptyIndexStaleBaseline);
        for (tag, dir) in &dirs {
            assert!(!dir.join("index").exists(), "{tag}: empty index wiped");
            assert!(!dir.join("meta.db").exists(), "{tag}: stale baseline wiped with it");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The strict no-op guard: a consistent pair must not be repaired, or
    /// every launch would rescan the whole corpus. Round-trips `meta.json`
    /// through tantivy's serialization as well.
    #[test]
    fn repair_keeps_matching_pair_for_main_and_local() {
        let (base, dirs) = data_dir_shapes("noop");
        for (_, dir) in &dirs {
            drop(open_index_or_create(&dir.join("index")).unwrap());
            std::fs::write(dir.join("meta.db"), b"registry baseline").unwrap();
        }

        let repairs = DerivedPair::repair_all(&dir_list(&dirs)).unwrap();
        assert!(repairs.is_empty(), "current schema must not rebuild: {repairs:?}");
        for (tag, dir) in &dirs {
            assert!(dir.join("index").join("meta.json").exists(), "{tag}: index kept");
            assert!(dir.join("meta.db").exists(), "{tag}: registry kept");
            assert!(!dir.join("logs").exists(), "{tag}: a no-op must not write a log");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A missing data dir contributes nothing — the check itself creates
    /// neither the dir nor a log. This is what lets the service pass an
    /// absent in-place root through without special-casing it.
    #[test]
    fn repair_is_noop_for_missing_dirs() {
        let (base, dirs) = data_dir_shapes("absent");
        let repairs = DerivedPair::repair_all(&dir_list(&dirs)).unwrap();
        assert!(repairs.is_empty(), "missing dirs are not repairs: {repairs:?}");
        for (tag, dir) in &dirs {
            assert!(!dir.exists(), "{tag}: the check itself creates nothing");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Mixed input: a missing dir is skipped while a stale neighbour is
    /// repaired — no early return, no error, one repair in the result.
    #[test]
    fn repair_all_tolerates_missing_dirs_between_stale_ones() {
        let (base, dirs) = data_dir_shapes("mixed");
        let (tag, stale) = &dirs[1];
        std::fs::create_dir_all(stale).unwrap();
        seed_indexed_baseline(stale);

        let repairs = DerivedPair::repair_all(&dir_list(&dirs)).unwrap();
        assert_eq!(repairs.len(), 1, "{tag} only: {repairs:?}");
        assert_eq!(repairs[0].code, RepairCode::NoIndexStaleBaseline);
        assert_eq!(&repairs[0].dir, stale);
        assert!(!stale.join("meta.db").exists(), "{tag}: stale baseline wiped");
        assert!(!dirs[0].1.exists(), "the missing dir was not created");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The inverse guard: a legitimately empty pair (fresh install, or a
    /// corpus where every file failed extraction) must stay a strict no-op —
    /// otherwise every launch would rescan the whole corpus.
    #[test]
    fn repair_keeps_legitimate_empty_pair() {
        let (base, dirs) = data_dir_shapes("empty-clean");
        for (_, dir) in &dirs {
            drop(open_index_or_create(&dir.join("index")).unwrap());
            let conn = rusqlite::Connection::open(dir.join("meta.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE files (path TEXT PRIMARY KEY, status TEXT NOT NULL);
                 INSERT INTO files(path, status) VALUES ('/broken.pdf', 'failed');",
            )
            .unwrap();
        }

        let repairs = DerivedPair::repair_all(&dir_list(&dirs)).unwrap();
        assert!(repairs.is_empty(), "no indexed rows means nothing was lost: {repairs:?}");
        for (tag, dir) in &dirs {
            assert!(dir.join("index").join("meta.json").exists(), "{tag}: index kept");
            assert!(dir.join("meta.db").exists(), "{tag}: registry kept");
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
