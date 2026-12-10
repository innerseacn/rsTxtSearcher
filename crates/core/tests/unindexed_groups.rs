//! #299 guard: the source marker behind the 未索引文件 panel must say which
//! ledger a row came from. A scanned PDF is *indexed* — it has no coverage row
//! — so the image group's only proof is `files.no_text_layer`. The row must be
//! marked `NoTextLayer`, never `Coverage` (a jpg/png with no extractor) or
//! `Failed`. This is the value the IPC layer turns into a stable UI string.

use rstxt_core::registry::{FileRecord, FileStatus, Registry, UnsupportedFile};
use rstxt_core::unindexed::{self, UnindexedGroup, UnindexedSource};

fn scanned(path: &str, no_text_layer: bool) -> FileRecord {
    FileRecord {
        path: path.into(),
        ext: "pdf".into(),
        category: "pdf".into(),
        mtime_i64: 1_700_000_000,
        size: 64,
        indexed_at: Some(1_700_000_000),
        status: FileStatus::Indexed,
        fail_detail: None,
        failed_at: None,
        no_text_layer,
    }
}

#[test]
fn no_text_layer_rows_carry_the_no_text_layer_source() {
    let db = std::env::temp_dir().join(format!(
        "rstxt-unindexed-source-{}.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&db);
    let reg = Registry::open(&db).unwrap();

    reg.upsert(&scanned("/a/scan.pdf", true)).unwrap();
    reg.record_unsupported(&UnsupportedFile {
        ext: "png".into(),
        path: "/b/pic.png".into(),
        size: 128,
        mtime: 1_700_000_000,
        seen_at: 1_700_000_300,
    })
    .unwrap();

    let rows = unindexed::files(&reg, UnindexedGroup::Image, 0, 100).unwrap();

    let scan = rows
        .iter()
        .find(|r| r.path == "/a/scan.pdf")
        .expect("a scanned PDF is in the image group");
    assert_eq!(scan.source, UnindexedSource::NoTextLayer);
    assert_eq!(scan.seen_at, None, "an indexed file has no coverage timestamp");
    assert_eq!(scan.reason, None, "and no failure reason");

    let pic = rows
        .iter()
        .find(|r| r.path == "/b/pic.png")
        .expect("a no-extractor image is in the same group");
    assert_eq!(pic.source, UnindexedSource::Coverage);
    assert!(pic.seen_at.is_some());

    let _ = std::fs::remove_file(&db);
}
