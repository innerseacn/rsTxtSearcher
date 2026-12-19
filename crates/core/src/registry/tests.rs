use super::*;
use std::path::{Path, PathBuf};
use rusqlite::Connection;

fn temp_db(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("rstxt-registry-{}-{tag}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn sample(path: &str) -> FileRecord {
    FileRecord {
        path: path.to_string(),
        ext: "md".into(),
        category: "text".into(),
        mtime_i64: 1_700_000_000,
        size: 4096,
        indexed_at: None,
        status: FileStatus::Indexed,
        fail_detail: None,
        failed_at: None,
        no_text_layer: false,
    }
}

/// #299: the flag round-trips through upsert, the read half, and the two
/// derived queries, and an upsert back to false clears it.
#[test]
fn no_text_layer_roundtrips_and_can_be_cleared() {
    let p = temp_db("no-text-layer");
    let reg = Registry::open(&p).unwrap();
    let mut scan = sample("/a/scanned.pdf");
    scan.ext = "pdf".into();
    scan.category = "pdf".into();
    scan.no_text_layer = true;
    reg.upsert(&scan).unwrap();

    assert_eq!(reg.get(&scan.path).unwrap(), Some(scan.clone()));
    assert_eq!(reg.count_no_text_layer().unwrap(), 1);
    assert_eq!(reg.list_no_text_layer_files().unwrap(), vec![scan.clone()]);
    assert_eq!(reg.schema_version().unwrap(), 4);

    scan.no_text_layer = false;
    reg.upsert(&scan).unwrap();
    assert_eq!(reg.count_no_text_layer().unwrap(), 0);
    assert!(reg.list_no_text_layer_files().unwrap().is_empty());
    let _ = std::fs::remove_file(&p);
}

/// #299 write-point invariant: only a PDF row may carry the signal.
#[test]
#[should_panic(expected = "no_text_layer is only valid on a pdf row")]
fn no_text_layer_on_a_non_pdf_is_rejected() {
    let p = temp_db("bad-flag");
    let reg = Registry::open(&p).unwrap();
    let mut bad = sample("/a/notes.md");
    bad.no_text_layer = true;
    reg.upsert(&bad).unwrap();
}

/// Old pre-refactor schemas are not migrated: opening one resets it to the
/// current empty shape so the scanner can rebuild from disk.
#[test]
fn open_resets_an_old_schema_to_the_current_shape() {
    let p = temp_db("old-schema-reset");
    {
        let conn = rusqlite::Connection::open(&p).unwrap();
        conn.execute_batch(
            "CREATE TABLE files (
                path TEXT PRIMARY KEY NOT NULL,
                ext TEXT NOT NULL,
                category TEXT NOT NULL,
                mtime_i64 INTEGER NOT NULL,
                size INTEGER NOT NULL,
                indexed_at INTEGER
            );
            INSERT INTO files VALUES('/old/notes.md','md','text',100,20,50);
            PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    let reg = Registry::open(&p).unwrap();
    assert_eq!(reg.schema_version().unwrap(), 4);
    assert!(reg.get("/old/notes.md").unwrap().is_none(), "old rows are dropped");
    assert!(reg.list_unsupported_exts().unwrap().is_empty());
    reg.upsert(&sample("/new/notes.md")).unwrap();
    assert!(reg.get("/new/notes.md").unwrap().is_some());
    let _ = std::fs::remove_file(&p);
}

#[test]
fn open_creates_parent_dirs_and_is_idempotent() {
    let p = std::env::temp_dir()
        .join(format!("rstxt-nested-{}", std::process::id()))
        .join("sub")
        .join("meta.db");
    let _ = std::fs::remove_dir_all(p.parent().unwrap().parent().unwrap());

    let r1 = Registry::open(&p).unwrap();
    assert_eq!(r1.schema_version().unwrap(), 4);
    drop(r1);

    let r2 = Registry::open(&p).unwrap();
    assert_eq!(r2.schema_version().unwrap(), 4);
    assert_eq!(r2.list().unwrap().len(), 0);

    let _ = std::fs::remove_dir_all(p.parent().unwrap().parent().unwrap());
}

#[test]
fn upsert_and_get_roundtrip() {
    let p = temp_db("roundtrip");
    let reg = Registry::open(&p).unwrap();
    let rec = sample("/Users/demo/notes/readme.md");
    reg.upsert(&rec).unwrap();
    assert_eq!(reg.get(&rec.path).unwrap(), Some(rec));
    let _ = std::fs::remove_file(&p);
}

#[test]
fn upsert_updates_in_place() {
    let p = temp_db("update");
    let reg = Registry::open(&p).unwrap();
    let rec = sample("/a/b.txt");
    reg.upsert(&rec).unwrap();
    let mut newer = rec.clone();
    newer.mtime_i64 += 60;
    newer.size = 5000;
    newer.indexed_at = Some(1_700_000_100);
    reg.upsert(&newer).unwrap();
    assert_eq!(reg.get("/a/b.txt").unwrap(), Some(newer));
    assert_eq!(reg.list().unwrap().len(), 1, "upsert must not duplicate");
    let _ = std::fs::remove_file(&p);
}

#[test]
fn list_is_sorted_by_path() {
    let p = temp_db("list");
    let reg = Registry::open(&p).unwrap();
    for path in ["/z/last.txt", "/a/first.txt", "/m/mid.txt"] {
        reg.upsert(&sample(path)).unwrap();
    }
    let paths: Vec<String> = reg.list().unwrap().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, vec!["/a/first.txt", "/m/mid.txt", "/z/last.txt"]);
    let _ = std::fs::remove_file(&p);
}

#[test]
fn remove_deletes_and_reports() {
    let p = temp_db("remove");
    let reg = Registry::open(&p).unwrap();
    let rec = sample("/gone.txt");
    reg.upsert(&rec).unwrap();
    assert!(reg.remove("/gone.txt").unwrap());
    assert_eq!(reg.get("/gone.txt").unwrap(), None);
    assert!(!reg.remove("/gone.txt").unwrap(), "second remove reports false");
    let _ = std::fs::remove_file(&p);
}

#[test]
fn empty_ext_and_category_are_preserved() {
    let p = temp_db("empty-ext");
    let reg = Registry::open(&p).unwrap();
    let mut rec = sample("/Makefile");
    rec.ext = String::new();
    rec.category = "other".into();
    reg.upsert(&rec).unwrap();
    assert_eq!(reg.get("/Makefile").unwrap(), Some(rec));
    let _ = std::fs::remove_file(&p);

}
#[test]
fn fail_reason_keys_roundtrip() {
    for r in [FailReason::TooLarge, FailReason::Timeout, FailReason::Parse] {
        assert_eq!(FailReason::from_db(r.as_str()), r);
    }
    assert_eq!(FailReason::from_db("too_large"), FailReason::TooLarge);
    assert_eq!(FailReason::from_db("timeout"), FailReason::Timeout);
    assert_eq!(FailReason::from_db("parse"), FailReason::Parse);
    // #129: encryption is its own key, and it survives the round trip —
    // a fallback to `Parse` here would silently re-merge the two groups.
    assert_eq!(FailReason::Encrypted.as_str(), "encrypted");
    assert_eq!(FailReason::from_db("encrypted"), FailReason::Encrypted);
    // unknown / missing keys must not invent a success
    assert_eq!(FailReason::from_db("nonsense"), FailReason::Parse);
    assert!(FileStatus::Failed(FailReason::Timeout).is_failed());
    assert!(!FileStatus::Indexed.is_failed());
}

#[test]
fn failed_files_in_reasons_pages_a_group_and_reads_legacy_nulls_as_parse() {
    let p = temp_db("failed-by-group");
    let reg = Registry::open(&p).unwrap();
    let mut legacy = sample("/a/legacy.pdf");
    legacy.status = FileStatus::Failed(FailReason::Parse);
    for (path, status) in [
        ("/a/locked.doc", FileStatus::Failed(FailReason::Encrypted)),
        ("/a/broken.pdf", FileStatus::Failed(FailReason::Parse)),
        ("/a/huge.pdf", FileStatus::Failed(FailReason::TooLarge)),
    ] {
        let mut rec = sample(path);
        rec.status = status;
        reg.upsert(&rec).unwrap();
    }
    // a row written before `fail_reason` existed: NULL in the column, the
    // shape every pre-#41 failure row has
    reg.conn
        .execute(
            "INSERT INTO files(path, ext, category, mtime_i64, size, indexed_at, status, fail_reason, fail_detail, failed_at)
             VALUES('/a/legacy.pdf','pdf','pdf',1700000000,4096,NULL,'failed',NULL,NULL,1700000001)",
            [],
        )
        .unwrap();
    drop(legacy);

    let parse_group: Vec<String> = reg
        .failed_files_in_reasons(&["parse", "too_large", "timeout"], 0, 100)
        .unwrap()
        .into_iter()
        .map(|r| r.path)
        .collect();
    assert_eq!(
        parse_group,
        vec!["/a/broken.pdf", "/a/huge.pdf", "/a/legacy.pdf"],
        "path-ordered; a NULL reason rides with the parse group"
    );
    let encrypted: Vec<String> = reg
        .failed_files_in_reasons(&["encrypted"], 0, 100)
        .unwrap()
        .into_iter()
        .map(|r| r.path)
        .collect();
    assert_eq!(encrypted, vec!["/a/locked.doc"]);
    // paging partitions the same set
    let paged: Vec<String> = (0..2)
        .flat_map(|page| {
            reg.failed_files_in_reasons(&["parse", "too_large", "timeout"], page * 2, 2)
                .unwrap()
                .into_iter()
                .map(|r| r.path)
        })
        .collect();
    assert_eq!(paged.len(), 3, "two pages of two hold three rows");
    let _ = std::fs::remove_file(&p);
}

#[test]
fn unsupported_files_in_exts_unions_rolls_up_and_pages() {
    let p = temp_db("unsupported-in-exts");
    let reg = Registry::open(&p).unwrap();
    for (i, (path, ext)) in [
        ("/a/one.rtf", "rtf"),
        ("/a/two.rtf", "rtf"),
        ("/b/pic.png", "png"),
    ]
    .into_iter()
    .enumerate()
    {
        reg.record_unsupported(&unsupported(path, ext, 1_700_000_000 + i as i64))
            .unwrap();
    }
    let both: Vec<String> = reg
        .unsupported_files_in_exts(&["rtf", "png"], 0, 100)
        .unwrap()
        .into_iter()
        .map(|f| f.path)
        .collect();
    assert_eq!(both, vec!["/a/one.rtf", "/a/two.rtf", "/b/pic.png"]);
    assert_eq!(
        reg.unsupported_files_in_exts(&[], 0, 100).unwrap(),
        Vec::new(),
        "an empty extension list is an empty window, not a full table"
    );
    let _ = std::fs::remove_file(&p);
}

#[test]
fn failed_rows_are_counted_per_reason_key() {
    let p = temp_db("failed-by-reason");
    let reg = Registry::open(&p).unwrap();
    for (path, status) in [
        ("/a/one.doc", FileStatus::Failed(FailReason::Encrypted)),
        ("/a/two.xls", FileStatus::Failed(FailReason::Encrypted)),
        ("/a/broken.pdf", FileStatus::Failed(FailReason::Parse)),
        ("/a/fine.txt", FileStatus::Indexed),
    ] {
        let mut rec = sample(path);
        rec.status = status;
        reg.upsert(&rec).unwrap();
    }
    assert_eq!(
        reg.count_failed_by_reason().unwrap(),
        vec![
            ("encrypted".to_string(), 2),
            ("parse".to_string(), 1),
        ],
        "grouped by the stored key, key-ordered, indexed rows excluded"
    );
    assert_eq!(reg.count_failed().unwrap(), 3);
    let _ = std::fs::remove_file(&p);
}

#[test]
fn failed_rows_are_recorded_with_reason_and_detail() {
    let p = temp_db("failed-rows");
    let reg = Registry::open(&p).unwrap();

    let mut broken = sample("/a/broken.pdf");
    broken.status = FileStatus::Failed(FailReason::Parse);
    broken.fail_detail = Some("bad xref".into());
    let mut huge = sample("/a/huge.pdf");
    huge.status = FileStatus::Failed(FailReason::TooLarge);
    let mut slow = sample("/a/slow.pdf");
    slow.status = FileStatus::Failed(FailReason::Timeout);
    let ok = sample("/a/fine.pdf");

    for rec in [&broken, &huge, &slow, &ok] {
        reg.upsert(rec).unwrap();
    }

    let back = reg.get(&broken.path).unwrap().unwrap();
    assert_eq!(back.status, FileStatus::Failed(FailReason::Parse));
    assert_eq!(back.fail_detail.as_deref(), Some("bad xref"));
    assert_eq!(
        reg.get(&huge.path).unwrap().unwrap().status,
        FileStatus::Failed(FailReason::TooLarge)
    );
    assert_eq!(
        reg.get(&slow.path).unwrap().unwrap().status,
        FileStatus::Failed(FailReason::Timeout)
    );

    let indexed = reg.get(&ok.path).unwrap().unwrap();
    assert_eq!(indexed.status, FileStatus::Indexed);
    assert_eq!(indexed.fail_detail, None);

    let failed = reg.list_failed().unwrap();
    assert_eq!(
        failed.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
        vec!["/a/broken.pdf", "/a/huge.pdf", "/a/slow.pdf"],
        "only failures are reported, sorted by path"
    );
    assert_eq!(reg.list().unwrap().len(), 4, "indexed rows stay listed");
    let _ = std::fs::remove_file(&p);
}

#[test]
fn upsert_clears_a_previous_failure_when_the_file_starts_extracting() {
    let p = temp_db("failure-cleared");
    let reg = Registry::open(&p).unwrap();
    let mut rec = sample("/a/flip.pdf");
    rec.status = FileStatus::Failed(FailReason::Timeout);
    rec.fail_detail = None;
    reg.upsert(&rec).unwrap();

    let mut healed = rec.clone();
    healed.status = FileStatus::Indexed;
    healed.indexed_at = Some(1_700_000_500);
    reg.upsert(&healed).unwrap();

    let back = reg.get(&rec.path).unwrap().unwrap();
    assert_eq!(back.status, FileStatus::Indexed, "stale failure must be overwritten");
    assert!(reg.list_failed().unwrap().is_empty());
    let _ = std::fs::remove_file(&p);
}


fn unsupported(path: &str, ext: &str, seen_at: i64) -> UnsupportedFile {
    UnsupportedFile {
        ext: ext.to_string(),
        path: path.to_string(),
        size: 128,
        mtime: 1_700_000_000,
        seen_at,
    }
}

#[test]
fn unsupported_files_roll_up_per_extension_with_the_file_count() {
    let p = temp_db("unsupported-rollup");
    let reg = Registry::open(&p).unwrap();
    for (i, (path, ext)) in [
        ("/a/one.rtf", "rtf"),
        ("/a/two.rtf", "rtf"),
        ("/a/three.rtf", "rtf"),
        ("/b/mail.eml", "eml"),
    ]
    .into_iter()
    .enumerate()
    {
        reg.record_unsupported(&unsupported(path, ext, 1_700_000_000 + i as i64))
            .unwrap();
    }

    let rollup = reg.list_unsupported_exts().unwrap();
    assert_eq!(rollup.len(), 2, "two extensions, not four files");
    assert_eq!(rollup[0].ext, "rtf");
    assert_eq!(rollup[0].count, 3, "rollup count equals the drilldown size");
    assert_eq!(rollup[0].last_seen, 1_700_000_002);
    assert_eq!(rollup[1].ext, "eml");
    assert_eq!(rollup[1].count, 1);
    assert_eq!(reg.count_unsupported_files().unwrap(), 4);

    let drill = reg.unsupported_files("rtf", 0, 10).unwrap();
    assert_eq!(
        drill.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        vec!["/a/one.rtf", "/a/three.rtf", "/a/two.rtf"],
        "drilldown is path-ordered and matches the aggregate"
    );
    assert_eq!(drill.len(), rollup[0].count);
    assert_eq!(drill[0].mtime, 1_700_000_000, "the file keeps its own stamp");
    assert_eq!(drill[0].seen_at, 1_700_000_000, "and when we saw it");

    // paging must partition the same set, never duplicate or drop
    let paged: Vec<String> = (0..3)
        .flat_map(|page| {
            reg.unsupported_files("rtf", page * 2, 2)
                .unwrap()
                .into_iter()
                .map(|f| f.path)
        })
        .collect();
    assert_eq!(paged, vec!["/a/one.rtf", "/a/three.rtf", "/a/two.rtf"]);
    assert_eq!(reg.list_unsupported_files().unwrap().len(), 4);
    let _ = std::fs::remove_file(&p);
}

#[test]
fn a_resighting_does_not_inflate_the_rollup_but_moves_last_seen() {
    let p = temp_db("unsupported-idempotent");
    let reg = Registry::open(&p).unwrap();
    reg.record_unsupported(&unsupported("/a/one.rtf", "rtf", 1_700_000_000))
        .unwrap();
    reg.record_unsupported(&unsupported("/a/one.rtf", "rtf", 1_700_000_900))
        .unwrap();
    reg.record_unsupported(&unsupported("/a/one.rtf", "rtf", 1_700_000_100))
        .unwrap();

    let rollup = reg.list_unsupported_exts().unwrap();
    assert_eq!(rollup.len(), 1);
    assert_eq!(
        rollup[0].count, 1,
        "an unchanged file seen three times is still one file"
    );
    assert_eq!(
        rollup[0].last_seen, 1_700_000_900,
        "last_seen only moves forward"
    );
    assert_eq!(
        reg.unsupported_files("rtf", 0, 10).unwrap()[0].seen_at,
        1_700_000_100,
        "the file row is rewritten with the newest sighting"
    );
    let _ = std::fs::remove_file(&p);
}

#[test]
fn removing_an_unsupported_file_recomputes_the_rollup() {
    let p = temp_db("unsupported-remove");
    let reg = Registry::open(&p).unwrap();
    for path in ["/a/one.rtf", "/a/two.rtf"] {
        reg.record_unsupported(&unsupported(path, "rtf", 1_700_000_000))
            .unwrap();
    }
    reg.record_unsupported(&unsupported("/b/mail.eml", "eml", 1_700_000_000))
        .unwrap();

    assert_eq!(reg.remove_unsupported("/a/one.rtf").unwrap().as_deref(), Some("rtf"));
    let rollup = reg.list_unsupported_exts().unwrap();
    assert_eq!(rollup.len(), 2);
    assert_eq!(rollup[0].count, 1, "rtf shrinks to the row that is left");
    assert_eq!(rollup[0].count, reg.unsupported_files("rtf", 0, 99).unwrap().len());

    // the last one drops the extension out of the rollup entirely
    assert_eq!(reg.remove_unsupported("/a/two.rtf").unwrap().as_deref(), Some("rtf"));
    assert_eq!(
        reg.list_unsupported_exts().unwrap().len(),
        1,
        "an extension with no files left is not reported"
    );
    assert_eq!(reg.count_unsupported_files().unwrap(), 1);
    // removing twice is not a second decrement
    assert_eq!(reg.remove_unsupported("/a/two.rtf").unwrap(), None);
    assert_eq!(reg.unsupported_files("rtf", 0, 99).unwrap().len(), 0);

    assert_eq!(
        reg.list_unsupported_exts()
            .unwrap()
            .iter()
            .map(|e| e.count)
            .sum::<usize>(),
        reg.count_unsupported_files().unwrap(),
        "aggregate and file table agree after removals"
    );
    let _ = std::fs::remove_file(&p);
}

#[test]
fn recompute_repairs_a_drifted_rollup() {
    let p = temp_db("unsupported-recompute");
    let reg = Registry::open(&p).unwrap();
    for path in ["/a/one.rtf", "/a/two.rtf", "/b/mail.eml"] {
        let ext = if path.ends_with("rtf") { "rtf" } else { "eml" };
        reg.record_unsupported(&unsupported(path, ext, 1_700_000_000))
            .unwrap();
    }
    // simulate a database whose rollup disagrees with its file table
    reg.conn
        .execute("UPDATE unsupported_ext SET count = 99", [])
        .unwrap();
    reg.recompute_unsupported_counts().unwrap();
    let rollup = reg.list_unsupported_exts().unwrap();
    assert_eq!(rollup.len(), 2);
    assert_eq!(rollup[0].ext, "rtf");
    assert_eq!(rollup[0].count, 2);
    assert_eq!(rollup[1].count, 1);
    let _ = std::fs::remove_file(&p);
}

#[test]
fn a_failed_row_carries_its_timestamp_and_a_legacy_one_stays_empty() {
    let p = temp_db("failed-at");
    let reg = Registry::open(&p).unwrap();
    let mut rec = sample("/a/broken.pdf");
    rec.status = FileStatus::Failed(FailReason::Parse);
    rec.failed_at = Some(1_700_000_500);
    reg.upsert(&rec).unwrap();
    assert_eq!(
        reg.get(&rec.path).unwrap().unwrap().failed_at,
        Some(1_700_000_500)
    );

    // indexed rows carry no failure time
    let ok = sample("/a/fine.pdf");
    reg.upsert(&ok).unwrap();
    assert_eq!(reg.get(&ok.path).unwrap().unwrap().failed_at, None);

    // a row written before the column reads as unknown, not as epoch
    let legacy = reg.get(&rec.path).unwrap().unwrap();
    let mut older = legacy.clone();
    older.failed_at = None;
    reg.upsert(&older).unwrap();
    assert_eq!(reg.get(&rec.path).unwrap().unwrap().failed_at, None);
    let _ = std::fs::remove_file(&p);
}

#[test]
fn read_half_reads_an_existing_database_without_touching_it() {
    let p = temp_db("read-half");
    {
        let reg = Registry::open(&p).unwrap();
        reg.upsert(&sample("/a/one.txt")).unwrap();
        reg.upsert(&sample("/a/two.txt")).unwrap();
    }
    let bytes = std::fs::read(&p).unwrap();
    let mtime = std::fs::metadata(&p).unwrap().modified().unwrap();

    let half = ReadHalf::open_read_only(&p).unwrap();
    assert_eq!(half.schema_version().unwrap(), SUPPORTED_SCHEMA_VERSION);
    assert_eq!(half.count_files().unwrap(), 2);
    assert_eq!(half.list().unwrap().len(), 2);
    assert!(half.get("/a/one.txt").unwrap().is_some());
    drop(half);

    assert_eq!(std::fs::read(&p).unwrap(), bytes, "read half wrote to meta.db");
    assert_eq!(
        std::fs::metadata(&p).unwrap().modified().unwrap(),
        mtime,
        "read half changed meta.db mtime"
    );
    let _ = std::fs::remove_file(&p);
}

#[test]
fn read_half_refuses_a_missing_database_and_creates_nothing() {
    let dir = std::env::temp_dir().join(format!("rstxt-no-db-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let p = dir.join("meta.db");

    let err = match ReadHalf::open_read_only(&p) {
        Err(err) => err,
        Ok(_) => panic!("read-only open of a missing database succeeded"),
    };
    assert!(matches!(err, Error::Sql(_)), "unexpected error: {err}");
    assert!(!dir.exists(), "read-only open must not create the directory");
    assert!(!p.exists(), "read-only open must not create meta.db");
}

#[test]
fn read_half_refuses_an_old_schema_without_migrating_it() {
    let p = temp_db("read-half-old");
    {
        let conn = Connection::open(&p).unwrap();
        conn.execute_batch(
            "CREATE TABLE files (
                path TEXT PRIMARY KEY NOT NULL,
                ext TEXT NOT NULL,
                category TEXT NOT NULL,
                mtime_i64 INTEGER NOT NULL,
                size INTEGER NOT NULL,
                indexed_at INTEGER
            );
            PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    let before = std::fs::read(&p).unwrap();
    let err = match ReadHalf::open_read_only(&p) {
        Err(err) => err,
        Ok(_) => panic!("old schema unexpectedly opened"),
    };
    match err {
        Error::SchemaTooOld { found, expected } => {
            assert_eq!(found, 1);
            assert_eq!(expected, SUPPORTED_SCHEMA_VERSION);
        }
        other => panic!("unexpected error: {other}"),
    }
    assert_eq!(std::fs::read(&p).unwrap(), before, "schema was migrated");
    let _ = std::fs::remove_file(&p);
}

/// #280: PERSIST keeps the rollback journal file across commits; a
/// read-only agent open must not rewrite it (#106 zero-write contract).
#[test]
fn open_uses_persist_journal_and_normal_sync() {
    let p = temp_db("journal");
    let reg = Registry::open(&p).unwrap();
    assert_eq!(reg.journal_mode().unwrap(), "persist");
    let sync: i64 = reg
        .conn
        .query_row("PRAGMA synchronous", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sync, 1, "NORMAL");

    let journal = PathBuf::from(format!("{}-journal", p.display()));
    assert!(journal.exists(), "PERSIST keeps the journal file");
    let bytes = std::fs::read(&journal).unwrap();
    let mtime = std::fs::metadata(&journal).unwrap().modified().unwrap();
    let half = ReadHalf::open_read_only(&p).unwrap();
    drop(half);
    assert_eq!(std::fs::read(&journal).unwrap(), bytes, "#106: journal unchanged");
    assert_eq!(
        std::fs::metadata(&journal).unwrap().modified().unwrap(),
        mtime,
        "#106: journal mtime unchanged"
    );
    for suffix in ["wal", "shm"] {
        assert!(
            !Path::new(&format!("{}.{suffix}", p.display())).exists(),
            "no WAL sidecars"
        );
    }
    drop(reg);
    let _ = std::fs::remove_file(&p);
    let _ = std::fs::remove_file(&journal);
}

/// #278: one explicit transaction groups writes; rollback discards the
/// whole batch, commit keeps it and leaves no open transaction behind.
#[test]
fn explicit_batch_rolls_back_and_commits() {
    let p = temp_db("batch");
    let reg = Registry::open(&p).unwrap();
    let a = sample("/a.txt");
    let b = sample("/b.txt");

    reg.begin_batch().unwrap();
    assert!(reg.in_batch());
    reg.upsert(&a).unwrap();
    reg.upsert(&b).unwrap();
    reg.rollback_batch().unwrap();
    assert!(!reg.in_batch());
    assert!(reg.get(&a.path).unwrap().is_none());
    assert!(reg.get(&b.path).unwrap().is_none());

    reg.begin_batch().unwrap();
    reg.begin_batch().unwrap(); // idempotent
    reg.upsert(&a).unwrap();
    reg.commit_batch().unwrap();
    reg.commit_batch().unwrap(); // idempotent
    assert!(!reg.in_batch());
    assert_eq!(reg.get(&a.path).unwrap(), Some(a.clone()));
    let fresh = Registry::open(&p).unwrap();
    assert!(fresh.get(&a.path).unwrap().is_some());
    assert!(fresh.get(&b.path).unwrap().is_none(), "rolled back row stays absent");
    let _ = std::fs::remove_file(&p);
}
