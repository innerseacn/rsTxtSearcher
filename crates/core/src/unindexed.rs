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
//! | 图片 `image` | coverage ∪ `files.no_text_layer` | `ExtGroup::Image` ∪ 扫描件 PDF（读时派生，#299） |
//! | 其它不支持 `other` | coverage | everything else |
//!
//! Nothing here writes: no new table, no column, no migration, and the two
//! ledgers stay disjoint exactly as `#98` left them. `#129`'s criterion is the
//! one the user applies — *can I fix this myself?* — encrypted files yes (drop
//! the password), archives maybe later (expand indexing), images depending on
//! the OCR switch, everything else no (the software's problem).
//!
//! #299 (定案 A′) adds one read-only source to the image group: a scanned
//! PDF is **indexed** (its file name stays searchable, body empty), so it has
//! no coverage row. Instead `files.no_text_layer = 1` marks it at extract time
//! and both `summary()` and `files()` union those rows in. The two ledgers stay
//! disjoint — a scanned PDF is only in `files`, never in `unsupported_file`.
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
    /// #299: which source produced this row. The image group can hold both a
    /// no-extractor image (coverage) and an indexed scanned PDF (files), and
    /// the UI must not present them as the same kind of file.
    pub source: UnindexedSource,
}

/// #299: the source of one 未索引文件 row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnindexedSource {
    /// `files.status = 'failed'` — content we tried to read.
    Failed,
    /// `unsupported_file` — a format with no extractor.
    Coverage,
    /// `files.no_text_layer = 1` — an indexed scanned PDF (not a second ledger).
    NoTextLayer,
}

impl UnindexedSource {
    /// The single derivation of the source marker that crosses IPC to the UI
    /// (#306/#312, building on #299). Both the IPC DTO and the UI's "scanned
    /// PDF" check read this one enum — no caller re-guesses the ledger from a
    /// group or extension.
    pub fn as_str(self) -> &'static str {
        match self {
            UnindexedSource::Failed => "failed",
            UnindexedSource::Coverage => "coverage",
            UnindexedSource::NoTextLayer => "no_text_layer",
        }
    }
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
    // #299: scanned PDFs are indexed, not coverage rows. Their signal lives
    // on files, so the image group unions them in read-time. Count and
    // drilldown both come from the same two queries (see files()).
    let image = UNINDEXED_GROUPS.iter().position(|g| *g == UnindexedGroup::Image).unwrap();
    counts[image].1 += registry.count_no_text_layer()?;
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
                    source: UnindexedSource::Failed,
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
    if group == UnindexedGroup::Image {
        // #299: union coverage images with indexed scanned PDFs, sort by
        // path, then page — so the summary count always equals the number of
        // rows behind this group, including a scan that is only in files.
        let mut rows: Vec<UnindexedFile> = registry
            .list_unsupported_files()?
            .into_iter()
            .filter(|f| UnindexedGroup::for_ext(&f.ext) == group)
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
                source: UnindexedSource::Coverage,
            })
            .collect();
        rows.extend(registry.list_no_text_layer_files()?.into_iter().map(|f| UnindexedFile {
            path: f.path,
            ext: f.ext,
            size: f.size,
            mtime: f.mtime_i64,
            group,
            reason: None,
            detail: None,
            failed_at: None,
            seen_at: None,
            source: UnindexedSource::NoTextLayer,
        }));
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        return Ok(rows.into_iter().skip(offset).take(limit).collect());
    }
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
            source: UnindexedSource::Coverage,
        })
        .collect())
}

/// #306/#312: the single coverage-report Module. One Interface — the unified
/// deep read model ([`UnindexedFile`] across both ledgers and all libraries) —
/// produces the three views the report needs: the group summary, a paged
/// drilldown window, and the unpaged export rows. All three share the same
/// [`UnindexedGroup`] key and [`UnindexedFile`] row contract, so a chip count,
/// the rows behind it and the CSV exported from it can never drift apart.
///
/// The rows are the only thing held; every view is derived from them. That is
/// the point of the consolidation: the panel's IPC commands become thin
/// projections of this one type instead of each re-assembling its own DTO from
/// a different query. Group order stays [`UNINDEXED_GROUPS`] and the source
/// marker stays [`UnindexedSource`] — neither is re-derived by a caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageReport {
    rows: Vec<UnindexedFile>,
}

impl CoverageReport {
    /// The one constructor: take the unified rows, fix their canonical path
    /// order once, and derive every view from them.
    pub fn new(mut rows: Vec<UnindexedFile>) -> Self {
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        Self { rows }
    }

    /// Build the Module from a single injectable [`ReadView`] — the internal
    /// seam (#147/#306) that lets a writable [`crate::registry::Registry`] and
    /// a read-only half run the same grouping code without either owning a
    /// second copy of the queries. The five groups partition the read model,
    /// so collecting all of them yields the exact unified row set.
    pub fn from_view<R: ReadView + ?Sized>(registry: &R) -> crate::registry::Result<Self> {
        let mut rows = Vec::new();
        for group in UNINDEXED_GROUPS {
            rows.extend(files(registry, group, 0, usize::MAX)?);
        }
        Ok(Self::new(rows))
    }

    /// View 1 — the five headline counts, in display order. Derived from the
    /// same rows the drilldown and export page over, so each count is exactly
    /// the size of what is behind its chip.
    pub fn summary(&self) -> Vec<(UnindexedGroup, usize)> {
        let mut counts: [(UnindexedGroup, usize); 5] = UNINDEXED_GROUPS.map(|g| (g, 0));
        for row in &self.rows {
            let idx = UNINDEXED_GROUPS
                .iter()
                .position(|g| *g == row.group)
                .expect("every row carries one of the five groups");
            counts[idx].1 += 1;
        }
        counts.into_iter().collect()
    }

    /// View 2 — one path-ordered window of a group's rows (the drilldown under
    /// a clicked chip).
    pub fn page(&self, group: UnindexedGroup, offset: usize, limit: usize) -> Vec<UnindexedFile> {
        self.rows
            .iter()
            .filter(|r| r.group == group)
            .skip(offset)
            .take(limit)
            .cloned()
            .collect()
    }

    /// View 3 — every row of a group, for CSV export (no paging). The export
    /// is exactly the set the drilldown pages through, from the same Module
    /// and the same row contract — never a second query with a looser filter.
    pub fn export_rows(&self, group: UnindexedGroup) -> Vec<UnindexedFile> {
        self.page(group, 0, usize::MAX)
    }

    /// The unified rows (read-only), for callers that aggregate across groups
    /// rather than paging one of them.
    pub fn rows(&self) -> &[UnindexedFile] {
        &self.rows
    }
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
            no_text_layer: false,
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

    /// #299: a scanned PDF is indexed, so it has no coverage row; the image
    /// group must still show it, with a count that equals the drilldown and a
    /// source marker that tells it apart from a no-extractor image.
    #[test]
    fn scanned_pdfs_join_the_image_group_without_a_coverage_row() {
        let p = temp_db("scanned-pdf");
        let reg = Registry::open(&p).unwrap();
        let mut scan = record("/a/scanned.pdf", FileStatus::Indexed);
        scan.ext = "pdf".into();
        scan.no_text_layer = true;
        reg.upsert(&scan).unwrap();
        let mut second = record("/b/another.pdf", FileStatus::Indexed);
        second.ext = "pdf".into();
        second.no_text_layer = true;
        reg.upsert(&second).unwrap();
        // A blank PDF has an empty body too but no image resource: flag 0.
        let mut blank = record("/c/blank.pdf", FileStatus::Indexed);
        blank.ext = "pdf".into();
        reg.upsert(&blank).unwrap();
        reg.record_unsupported(&coverage("/d/pic.png", "png")).unwrap();

        let image_count = summary(&reg)
            .unwrap()
            .into_iter()
            .find(|(group, _)| *group == UnindexedGroup::Image)
            .unwrap()
            .1;
        assert_eq!(image_count, 3, "two scans + one coverage image");

        let rows = files(&reg, UnindexedGroup::Image, 0, 100).unwrap();
        assert_eq!(rows.len(), image_count, "count equals drilldown");
        assert!(rows.iter().any(|r| {
            r.path == "/a/scanned.pdf"
                && r.source == UnindexedSource::NoTextLayer
                && r.seen_at.is_none()
                && r.reason.is_none()
        }));
        assert!(rows.iter().any(|r| r.path == "/d/pic.png"
            && r.source == UnindexedSource::Coverage
            && r.seen_at.is_some()));
        assert!(rows.iter().all(|r| r.path != "/c/blank.pdf"));

        let covered: Vec<String> = reg
            .list_unsupported_files()
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert!(!covered.iter().any(|x| x.ends_with(".pdf")));
        assert_eq!(covered, vec!["/d/pic.png"]);

        let mut paged = Vec::new();
        for page in 0..image_count {
            paged.extend(
                files(&reg, UnindexedGroup::Image, page, 1)
                    .unwrap()
                    .into_iter()
                    .map(|f| f.path),
            );
        }
        assert_eq!(paged, vec!["/a/scanned.pdf", "/b/another.pdf", "/d/pic.png"]);
        let _ = std::fs::remove_file(&p);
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

    // ---- #306/#312: the single coverage-report Module ----

    fn row(path: &str, group: UnindexedGroup, source: UnindexedSource) -> UnindexedFile {
        UnindexedFile {
            path: path.into(),
            ext: "pdf".into(),
            size: 1,
            mtime: 2,
            group,
            reason: None,
            detail: None,
            failed_at: None,
            seen_at: None,
            source,
        }
    }

    /// The three views are one contract: the summary count of a group equals
    /// both its paged drilldown and its unpaged export, and paging merely
    /// partitions the export set. The source marker is derived from the one
    /// enum so no view re-guesses it.
    #[test]
    fn report_three_views_share_one_contract() {
        let report = CoverageReport::new(vec![
            row("/z/scan.pdf", UnindexedGroup::Image, UnindexedSource::NoTextLayer),
            row("/a/pic.png", UnindexedGroup::Image, UnindexedSource::Coverage),
            row("/b/broken.pdf", UnindexedGroup::Parse, UnindexedSource::Failed),
        ]);

        let summary = report.summary();
        let want: Vec<(UnindexedGroup, usize)> = UNINDEXED_GROUPS
            .iter()
            .zip([1usize, 0, 0, 2, 0])
            .map(|(g, n)| (*g, n))
            .collect();
        assert_eq!(summary, want, "display order, one row per path");

        for (group, count) in summary {
            let page = report.page(group, 0, 100);
            let exported = report.export_rows(group);
            assert_eq!(page.len(), count, "drilldown size equals its chip count");
            assert_eq!(exported, page, "export is the whole drilldown, same contract");

            let paged: Vec<String> = (0..count)
                .flat_map(|i| report.page(group, i, 1).into_iter().map(|r| r.path))
                .collect();
            assert_eq!(
                paged,
                exported.iter().map(|r| r.path.clone()).collect::<Vec<_>>(),
                "paging partitions the export set, path-ordered"
            );
        }

        assert_eq!(
            report
                .export_rows(UnindexedGroup::Image)
                .iter()
                .map(|r| (r.path.as_str(), r.source.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("/a/pic.png", "coverage"),
                ("/z/scan.pdf", "no_text_layer"),
            ],
            "the two image sources stay distinct through the one Module"
        );
    }

    /// ReadView stays an internal seam: the Module can be built from a
    /// writable registry exactly as the live queries are, and the derived
    /// views agree with them.
    #[test]
    fn report_from_view_matches_live_queries() {
        let p = temp_db("report-view");
        let reg = Registry::open(&p).unwrap();
        reg.upsert(&record(
            "/a/locked.doc",
            FileStatus::Failed(FailReason::Encrypted),
        ))
        .unwrap();
        reg.record_unsupported(&coverage("/b/one.zip", "zip")).unwrap();

        let report = CoverageReport::from_view(&reg).unwrap();
        assert_eq!(report.summary(), summary(&reg).unwrap());
        for group in UNINDEXED_GROUPS {
            assert_eq!(report.page(group, 0, 100), files(&reg, group, 0, 100).unwrap());
            assert_eq!(report.export_rows(group), files(&reg, group, 0, usize::MAX).unwrap());
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn source_marker_strings_are_stable() {
        assert_eq!(UnindexedSource::Failed.as_str(), "failed");
        assert_eq!(UnindexedSource::Coverage.as_str(), "coverage");
        assert_eq!(UnindexedSource::NoTextLayer.as_str(), "no_text_layer");
    }
}
