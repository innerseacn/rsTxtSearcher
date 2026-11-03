//! 「未索引原因」的五组（#129）。
//!
//! The panel asks one question — *why is this file not in the index* — and the
//! answer comes from two ledgers that must never be merged: `files.status =
//! 'failed'` (content we tried to read) and `unsupported_file` (formats we never
//! open). This module is the read-time derivation that splits both into the five
//! groups the user sees, in one place so the counts cannot drift between the
//! IPC layer and the UI:
//!
//! | group | ledger | derivation |
//! |---|---|---|
//! | 解析失败 `parse` | failure | `FailReason` other than `Encrypted` |
//! | 加密 `encrypted` | failure | `FailReason::Encrypted` |
//! | 压缩包 `archive` | coverage | `category_for_path` → `Category::Archive` |
//! | 图片 `image` | coverage | `ExtGroup::Image` |
//! | 其它不支持 `other` | coverage | everything else |
//!
//! Nothing here writes: no new table, no column, no migration, and the two
//! ledgers stay disjoint exactly as `#98` left them. `#129`'s criterion is the
//! one the user applies — *can I fix this myself?* — encrypted files yes (drop
//! the password), archives maybe later (expand indexing), images depending on
//! the OCR switch, everything else no (the software's problem).
//!
//! `Archive` comes from [`crate::category::category_for_path`] as the ticket
//! specifies. `Category` has no image variant — images have always been
//! `Category::Other`, deliberately, because the nine categories describe how a
//! file is *stored and extracted* — so the image group reads the result-filter
//! vocabulary [`ExtGroup::Image`] instead of inventing a tenth category (that
//! would have re-defined `category_for_path`, which #128 owns).

use std::path::Path;

use crate::category::{category_for_path, Category};
use crate::ext_group::{ext_group_for_ext, ExtGroup};
use crate::registry::{FailReason, FileStatus, ReadView};

/// One file behind a panel group, unified across the two ledgers: a failure
/// row carries `reason`/`detail`/`failed_at`, a coverage row carries
/// `seen_at`; `size`/`mtime` are the file's own facts either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnindexedFile {
    pub path: String,
    /// Lowercase extension without the dot (`""` for none).
    pub ext: String,
    pub size: i64,
    pub mtime: i64,
    pub group: UnindexedGroup,
    /// Failure ledger only: the stable `fail_reason` key.
    pub reason: Option<&'static str>,
    /// Failure ledger only: the parser's human-readable excerpt.
    pub detail: Option<String>,
    /// Failure ledger only: when the failure was recorded.
    pub failed_at: Option<i64>,
    /// Coverage ledger only: when the scanner last saw the file.
    pub seen_at: Option<i64>,
}

/// One group of the 「未索引文件」 panel, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnindexedGroup {
    /// Failure ledger, any reason that is not encryption (parse / too_large /
    /// timeout). The per-file badge still names the exact reason.
    Parse,
    /// Failure ledger, password-protected container.
    Encrypted,
    /// Coverage ledger, `Category::Archive`.
    Archive,
    /// Coverage ledger, `ExtGroup::Image`.
    Image,
    /// Coverage ledger, everything else with no extractor.
    OtherUnsupported,
}

/// Display order — the order the panel renders, and the order the group
/// summary arrives in, so the UI never has to sort.
pub const UNINDEXED_GROUPS: [UnindexedGroup; 5] = [
    UnindexedGroup::Parse,
    UnindexedGroup::Encrypted,
    UnindexedGroup::Archive,
    UnindexedGroup::Image,
    UnindexedGroup::OtherUnsupported,
];

impl UnindexedGroup {
    /// Stable machine key shared by the IPC DTOs and the i18n table.
    pub fn as_str(&self) -> &'static str {
        match self {
            UnindexedGroup::Parse => "parse",
            UnindexedGroup::Encrypted => "encrypted",
            UnindexedGroup::Archive => "archive",
            UnindexedGroup::Image => "image",
            UnindexedGroup::OtherUnsupported => "other",
        }
    }

    /// Inverse of [`UnindexedGroup::as_str`] — the IPC layer turns a clicked
    /// group key back into the group to drill into. Unknown keys are `None`
    /// (the caller reports them, it does not guess).
    pub fn from_key(key: &str) -> Option<Self> {
        UNINDEXED_GROUPS
            .iter()
            .copied()
            .find(|g| g.as_str() == key)
    }

    /// Which group a recorded failure belongs to. `too_large` / `timeout` stay
    /// in 解析失败 on purpose: the user's fix is the same (make the file
    /// readable), and the row badge distinguishes them.
    pub fn for_fail_reason(reason: FailReason) -> Self {
        match reason {
            FailReason::Encrypted => UnindexedGroup::Encrypted,
            FailReason::TooLarge | FailReason::Timeout | FailReason::Parse => UnindexedGroup::Parse,
        }
    }

    /// Which group an extension with no extractor belongs to. The registry's
    /// coverage rows carry an extension, not a path, so this is the entry the
    /// rollup groups through.
    pub fn for_ext(ext: &str) -> Self {
        if ext_group_for_ext(ext) == ExtGroup::Image {
            return UnindexedGroup::Image;
        }
        // `category_for_path` is path-shaped; the coverage row's `ext` is the
        // same key the scanner derived from the path, so a one-component
        // synthetic path resolves to the identical category. An extensionless
        // file ("" here) has no extension to classify and stays 「其它」.
        if !ext.is_empty() && category_for_path(Path::new(&format!("x.{ext}"))) == Category::Archive
        {
            return UnindexedGroup::Archive;
        }
        UnindexedGroup::OtherUnsupported
    }

    /// Path form of [`UnindexedGroup::for_ext`] — for callers that hold the
    /// file rather than the rollup key.
    pub fn for_path(path: &Path) -> Self {
        Self::for_ext(
            &path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase(),
        )
    }

    /// The `files.fail_reason` keys that belong to this group (`None` for the
    /// coverage-ledger groups, which are keyed by extension instead).
    fn reason_keys(self) -> Option<&'static [&'static str]> {
        match self {
            UnindexedGroup::Parse => Some(&["parse", "too_large", "timeout"]),
            UnindexedGroup::Encrypted => Some(&["encrypted"]),
            UnindexedGroup::Archive | UnindexedGroup::Image | UnindexedGroup::OtherUnsupported => {
                None
            }
        }
    }
}

/// The panel's five headline counts, in [`UNINDEXED_GROUPS`] display order,
/// derived read-time from the two ledgers (#129). Both sources are exact: the
/// failure side groups `files.fail_reason`, the coverage side re-groups the
/// per-extension rollup — so a count always equals the size of the drilldown
/// behind it, and no two groups ever hold the same path (the ledgers are
/// disjoint by construction, see the module header).
pub fn summary<R: ReadView + ?Sized>(
    registry: &R,
) -> crate::registry::Result<Vec<(UnindexedGroup, usize)>> {
    let registry = registry.reader();
    let mut counts: [(UnindexedGroup, usize); 5] =
        UNINDEXED_GROUPS.map(|g| (g, 0));
    // failure ledger: exact per-reason keys, folded into their group
    for (key, n) in registry.count_failed_by_reason()? {
        let group = UnindexedGroup::for_fail_reason(FailReason::from_db(&key));
        counts[UNINDEXED_GROUPS.iter().position(|g| *g == group).unwrap()].1 += n;
    }
    // coverage ledger: the rollup counts are kept equal to their drilldown
    for ext in registry.list_unsupported_exts()? {
        let group = UnindexedGroup::for_ext(&ext.ext);
        counts[UNINDEXED_GROUPS.iter().position(|g| *g == group).unwrap()].1 += ext.count;
    }
    Ok(counts.into_iter().collect())
}

/// One path-ordered window of the files behind `group` — the drilldown under a
/// clicked group header. The window size is the caller's paging choice; the
/// group's `summary` count is the exact total behind it.
pub fn files<R: ReadView + ?Sized>(
    registry: &R,
    group: UnindexedGroup,
    offset: usize,
    limit: usize,
) -> crate::registry::Result<Vec<UnindexedFile>> {
    let registry = registry.reader();
    if let Some(keys) = group.reason_keys() {
        return Ok(registry
            .failed_files_in_reasons(keys, offset, limit)?
            .into_iter()
            .map(|r| {
                let reason = match r.status {
                    FileStatus::Failed(reason) => Some(reason.as_str()),
                    FileStatus::Indexed => None,
                };
                UnindexedFile {
                    ext: r.ext,
                    path: r.path,
                    size: r.size,
                    mtime: r.mtime_i64,
                    group,
                    reason,
                    detail: r.fail_detail,
                    failed_at: r.failed_at,
                    seen_at: None,
                }
            })
            .collect());
    }
    // coverage-ledger group: collect the rollup's extensions that classify
    // into it, then page over them in one query
    let exts: Vec<String> = registry
        .list_unsupported_exts()?
        .into_iter()
        .filter(|e| UnindexedGroup::for_ext(&e.ext) == group)
        .map(|e| e.ext)
        .collect();
    let keys: Vec<&str> = exts.iter().map(String::as_str).collect();
    Ok(registry
        .unsupported_files_in_exts(&keys, offset, limit)?
        .into_iter()
        .map(|f| UnindexedFile {
            path: f.path,
            ext: f.ext,
            size: f.size,
            mtime: f.mtime,
            group,
            reason: None,
            detail: None,
            failed_at: None,
            seen_at: Some(f.seen_at),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{FileRecord, Registry, UnsupportedFile};

    fn temp_db(tag: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!(
            "rstxt-unindexed-{tag}-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&p);
        p
    }

    fn record(path: &str, status: FileStatus) -> FileRecord {
        FileRecord {
            path: path.into(),
            ext: "txt".into(),
            category: "text".into(),
            mtime_i64: 1_700_000_000,
            size: 64,
            indexed_at: None,
            status,
            fail_detail: match status {
                FileStatus::Failed(_) => Some("parser said no".into()),
                FileStatus::Indexed => None,
            },
            failed_at: match status {
                FileStatus::Failed(_) => Some(1_700_000_100),
                FileStatus::Indexed => None,
            },
        }
    }

    fn coverage(path: &str, ext: &str) -> UnsupportedFile {
        UnsupportedFile {
            ext: ext.into(),
            path: path.into(),
            size: 128,
            mtime: 1_700_000_000,
            seen_at: 1_700_000_300,
        }
    }

    #[test]
    fn summary_and_drilldown_cover_both_ledgers_without_cross_billing() {
        let p = temp_db("panel");
        let reg = Registry::open(&p).unwrap();
        reg.upsert(&record(
            "/a/locked.doc",
            FileStatus::Failed(FailReason::Encrypted),
        ))
        .unwrap();
        reg.upsert(&record(
            "/b/locked.xls",
            FileStatus::Failed(FailReason::Encrypted),
        ))
        .unwrap();
        reg.upsert(&record("/c/broken.pdf", FileStatus::Failed(FailReason::Parse)))
            .unwrap();
        reg.record_unsupported(&coverage("/d/one.zip", "zip")).unwrap();
        reg.record_unsupported(&coverage("/e/pic.png", "png")).unwrap();
        reg.record_unsupported(&coverage("/f/old.rtf", "rtf")).unwrap();
        reg.record_unsupported(&coverage("/g/new.rtf", "rtf")).unwrap();

        let sum = summary(&reg).unwrap();
        let want: Vec<(UnindexedGroup, usize)> = UNINDEXED_GROUPS
            .iter()
            .zip([1usize, 2, 1, 1, 2])
            .map(|(g, n)| (*g, n))
            .collect();
        assert_eq!(sum, want, "all five groups, display order, exact counts");

        // every group's count equals its drilldown size, and the rows carry
        // the fields their ledger owns
        for (group, count) in &sum {
            let rows = files(&reg, *group, 0, 100).unwrap();
            assert_eq!(rows.len(), *count, "{group:?} drilldown matches its count");
            for row in &rows {
                assert_eq!(row.group, *group, "the row knows its group");
            }
        }

        let encrypted = files(&reg, UnindexedGroup::Encrypted, 0, 100).unwrap();
        assert!(encrypted.iter().all(|r| r.reason == Some("encrypted")));
        assert!(encrypted
            .iter()
            .all(|r| r.detail.is_some() && r.failed_at.is_some() && r.seen_at.is_none()));
        assert_eq!(
            encrypted.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
            vec!["/a/locked.doc", "/b/locked.xls"],
            "path-ordered"
        );

        let parse = files(&reg, UnindexedGroup::Parse, 0, 100).unwrap();
        assert_eq!(parse.len(), 1);
        assert_eq!(parse[0].reason, Some("parse"));

        let archives = files(&reg, UnindexedGroup::Archive, 0, 100).unwrap();
        assert_eq!(archives.len(), 1);
        assert!(archives[0].reason.is_none() && archives[0].seen_at.is_some());

        // paging partitions the group instead of repeating it
        let paged: Vec<String> = (0..2)
            .flat_map(|page| {
                files(&reg, UnindexedGroup::Encrypted, page, 1)
                    .unwrap()
                    .into_iter()
                    .map(|f| f.path)
            })
            .collect();
        assert_eq!(paged, vec!["/a/locked.doc", "/b/locked.xls"]);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn an_empty_registry_reports_five_zero_groups() {
        let p = temp_db("empty");
        let reg = Registry::open(&p).unwrap();
        assert_eq!(
            summary(&reg).unwrap(),
            UNINDEXED_GROUPS
                .iter()
                .map(|g| (*g, 0usize))
                .collect::<Vec<_>>(),
            "the panel renders every group even when nothing is wrong"
        );
        for group in UNINDEXED_GROUPS {
            assert!(files(&reg, group, 0, 50).unwrap().is_empty());
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn group_keys_are_stable_and_ordered() {
        let keys: Vec<&str> = UNINDEXED_GROUPS.iter().map(UnindexedGroup::as_str).collect();
        assert_eq!(
            keys,
            vec!["parse", "encrypted", "archive", "image", "other"],
            "the panel renders in this order"
        );
        // the round trip the IPC layer relies on
        for g in UNINDEXED_GROUPS {
            assert_eq!(UnindexedGroup::from_key(g.as_str()), Some(g));
        }
        assert_eq!(UnindexedGroup::from_key("nope"), None);
    }

    #[test]
    fn failure_reasons_split_encrypted_from_everything_else() {
        assert_eq!(
            UnindexedGroup::for_fail_reason(FailReason::Encrypted),
            UnindexedGroup::Encrypted
        );
        for reason in [FailReason::Parse, FailReason::TooLarge, FailReason::Timeout] {
            assert_eq!(
                UnindexedGroup::for_fail_reason(reason),
                UnindexedGroup::Parse,
                "{reason:?} is a parse-group failure, not encryption"
            );
        }
    }

    #[test]
    fn archives_come_from_the_category_table() {
        for ext in ["zip", "7z", "tar", "gz", "bz2", "xz", "rar", "tgz", "zst"] {
            assert_eq!(
                UnindexedGroup::for_ext(ext),
                UnindexedGroup::Archive,
                "{ext} must group as 压缩包"
            );
        }
        assert_eq!(
            UnindexedGroup::for_ext("ZIP"),
            UnindexedGroup::Archive,
            "extension keys are case-folded before grouping"
        );
    }

    #[test]
    fn images_come_from_the_result_filter_inventory() {
        for ext in ["png", "jpg", "jpeg", "gif", "bmp", "webp", "svg", "tiff", "heic"] {
            assert_eq!(
                UnindexedGroup::for_ext(ext),
                UnindexedGroup::Image,
                "{ext} must group as 图片"
            );
        }
    }

    #[test]
    fn everything_else_is_other_unsupported() {
        // eml/dwg/rtf: no extractor today and none of the two named groups.
        for ext in ["eml", "dwg", "rtf", "odt", "xyzzy", ""] {
            assert_eq!(
                UnindexedGroup::for_ext(ext),
                UnindexedGroup::OtherUnsupported,
                "{ext:?} must group as 其它不支持"
            );
        }
    }

    #[test]
    fn path_form_matches_extension_form() {
        for (name, want) in [
            ("/a/b.zip", UnindexedGroup::Archive),
            ("/a/B.ZIP", UnindexedGroup::Archive),
            ("/a/b.png", UnindexedGroup::Image),
            ("/a/b.eml", UnindexedGroup::OtherUnsupported),
            ("/a/Makefile", UnindexedGroup::OtherUnsupported),
        ] {
            assert_eq!(UnindexedGroup::for_path(Path::new(name)), want, "{name}");
        }
    }
}
