//! Suite scenario 01 — DataDir isolation / Registry + Index on-disk facts (#236).
//!
//! This is a *real backend scenario*, not a unit test of helpers: it starts the
//! service against a fresh temporary `RSTXT_HOME` (created by
//! `scripts/suite/run.py`), lets schema pre-flight rebuild a deliberately stale
//! index, scans a deterministic corpus, and asserts only observable artifacts:
//! `logs/startup.log`, `index/meta.json`, `meta.db` and an independent index
//! handle. It never checks which internal function was called.
//!
//! Invoked by the runner, which adds the scenario id / command / pass status to
//! the evidence envelope. This example owns only the `artifacts` block and
//! emits it as `SUITE_ARTIFACT<TAB><dotted.key><TAB><value>` lines on stdout.
//! A failed assertion exits non-zero; the runner then keeps the DataDir for
//! attribution.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rstxt_core::registry::{FileStatus, Registry};
use rstxt_core::schema::{
    register_tokenizers, FIELD_CATEGORY, FIELD_CONTENT, FIELD_CONTENT_FUZZY, FIELD_EXT,
    FIELD_LABEL, FIELD_MTIME, FIELD_NAME, FIELD_NAME_FUZZY, FIELD_PATH, FIELD_SHARD, FIELD_SIZE,
};
use rstxt_core::search::{search, SearchOptions};
use rstxt_service::config::{self, Config};
use rstxt_service::service::Service;
use tantivy::schema::{Schema, STORED, STRING};
use tantivy::Index;

/// One artifact line. Values are plain Display types (numbers / booleans);
/// the runner infers JSON types, so no JSON encoder dependency is needed here.
fn artifact(key: &str, value: impl std::fmt::Display) {
    println!("SUITE_ARTIFACT\t{key}\t{value}");
}

/// Independent index handle: proves the indexed bytes are on disk, not a
/// leftover in the service's own writer handle.
fn external_hits(data_dir: &Path, query: &str) -> Vec<String> {
    let index = Index::open_in_dir(data_dir.join("index")).expect("open persisted index dir");
    // Tokenizers are per-handle: re-register on this independent handle.
    register_tokenizers(&index);
    let reader = index.reader().expect("open index reader");
    reader.reload().expect("reload persisted index");
    let hits = search(&reader, query, &SearchOptions::default()).expect("query persisted index");
    hits.iter().map(|h| h.path.clone()).collect()
}

fn main() {
    // The runner always sets RSTXT_HOME to a scenario-private temporary dir.
    let data_dir = PathBuf::from(
        env::var_os("RSTXT_HOME").expect("RSTXT_HOME must be set by scripts/suite/run.py"),
    );
    // The scan corpus lives *inside* this scenario's private DataDir: a
    // successful run's `rmtree(data_dir)` then removes it, and a failed run's
    // `kept_at` preserves the scanned input next to the rest of the evidence.
    // A shared `<parent>/corpus` would leak (mkdtemp gives every run the same
    // parent) and let a later run overwrite this one's input. The stale index
    // stays separate in `data_dir/index`.
    let shared_corpus = data_dir
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("corpus");
    let shared_corpus_before = shared_corpus.exists();
    let root = data_dir.join("corpus");
    assert!(
        root.starts_with(&data_dir),
        "the scan corpus must be scenario-private"
    );

    // Deterministic corpus; still the scan root.
    fs::create_dir_all(&root).expect("create scan root");
    fs::write(root.join("alpha.txt"), "suite隔离甲 命中词 内容").expect("seed alpha.txt");
    fs::write(root.join("beta.txt"), "suite隔离乙 另一词 内容").expect("seed beta.txt");

    // A stale index left by an older build: one field, so the current schema
    // cannot match. Pre-flight must wipe index/ + meta.db and log the rebuild
    // before anything opens them (ADR-0002: derived data is disposable).
    let index_dir = data_dir.join("index");
    fs::create_dir_all(&index_dir).expect("create stale index dir");
    let mut stale = Schema::builder();
    stale.add_text_field("path", STRING | STORED);
    Index::create_in_dir(&index_dir, stale.build()).expect("create stale index");

    let cfg = Config {
        include_roots: vec![root.clone()],
        ..Default::default()
    };
    config::save(&cfg, &data_dir.join("config.toml")).expect("save config.toml");

    let service = Service::start_in(cfg.clone(), cfg.include_roots.clone(), &data_dir, |_| {})
        .expect("service starts with a stale index");
    assert!(
        service.wait_idle(Duration::from_secs(15)),
        "initial scan finishes (bounded)"
    );
    service.stop();

    // ---- observable artifacts only, from here on ----

    let startup = fs::read_to_string(data_dir.join("logs").join("startup.log")).unwrap_or_default();
    let rebuilt = startup.contains("index schema mismatch");
    assert!(
        rebuilt,
        "schema pre-flight must rebuild the stale index; startup.log: {startup:?}"
    );

    let index = Index::open_in_dir(&index_dir).expect("rebuilt index opens");
    let schema = index.schema();
    for field in [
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
        assert!(
            schema.get_field(field).is_ok(),
            "rebuilt index is missing field {field}"
        );
    }
    let field_count = schema.fields().count();
    drop(index);

    let registry = Registry::open(&data_dir.join("meta.db")).expect("rebuilt registry opens");
    let user_version = registry.schema_version().expect("read PRAGMA user_version");
    let rows = registry.list().expect("read registry rows");
    assert_eq!(user_version, 4, "registry migrated to schema version 4");
    assert_eq!(rows.len(), 2, "both seeded files ingested: {rows:?}");
    for row in &rows {
        assert_eq!(
            row.status,
            FileStatus::Indexed,
            "scanned file must be indexed, got {row:?}"
        );
    }
    drop(registry);

    let hits = external_hits(&data_dir, "suite隔离甲");
    assert_eq!(hits.len(), 1, "seeded CJK content is searchable: {hits:?}");
    assert!(
        hits[0].ends_with("alpha.txt"),
        "hit points at the seeded file, got {:?}",
        hits[0]
    );

    assert_eq!(
        shared_corpus.exists(),
        shared_corpus_before,
        "scenario must not create or leave a shared <tmp>/corpus: {}",
        shared_corpus.display()
    );

    artifact("schema_preflight.rebuilt", rebuilt);
    artifact("schema_preflight.index_meta_fields", field_count);
    artifact("scan_ingestion.seeded_files", 2);
    artifact("scan_ingestion.registry_rows", rows.len());
    artifact("scan_ingestion.user_version", user_version);
    artifact("scan_ingestion.search_hits", hits.len());
}
