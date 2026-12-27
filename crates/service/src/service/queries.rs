//! Failure/coverage report queries and per-file unlock/reparse operations.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use rstxt_core::category::{category_for_path, Category};
use rstxt_core::rootset;
use rstxt_core::registry::{FileRecord, FileStatus, Registry, UnsupportedExt, UnsupportedFile};
use rstxt_plugins::manifest::PluginManifest;
use rstxt_plugins::{PluginClaim, PluginStats};
use rstxt_core::unindexed::UnindexedSource;
use rstxt_core::unindexed::{self, UnindexedFile, UnindexedGroup, UNINDEXED_GROUPS};

use crate::scanner::{ReparseCounts, ScanProgress, Scanner, UpdateOutcome};

use super::{Service, ServiceError, UnlockError, ReparseError};

impl Service {
    /// Keep the first row per path. `rows` arrives main-first, so the global
    /// library wins a path held in both places. Stable: input order survives.
    pub(super) fn dedup_by_path<T>(rows: Vec<T>, path: impl Fn(&T) -> &str) -> Vec<T> {
        let mut seen = HashSet::new();
        rows.into_iter()
            .filter(|row| seen.insert(path(row).to_string()))
            .collect()
    }

    /// All failed rows: main (live, or its last snapshot while a scan owns the
    /// scanner) + every in-place registry, path-ordered and de-duplicated.
    pub(super) fn failed_rows_all(&self) -> Result<Vec<FileRecord>, ServiceError> {
        let mut rows = if let Some(scanner) = self.scanner_try() {
            let live = scanner.registry().list_failed()?;
            self.failed_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .rows = live.clone();
            live
        } else {
            self.failed_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .rows
                .clone()
        };
        for local in &self.local_indexes {
            let reg = local.report_registry.lock().unwrap_or_else(PoisonError::into_inner);
            rows.extend(reg.list_failed()?);
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self::dedup_by_path(rows, |r| &r.path))
    }

    /// All unsupported (no-extractor) rows, same merge rule as failed rows.
    pub(super) fn unsupported_rows_all(&self) -> Result<Vec<UnsupportedFile>, ServiceError> {
        let mut rows = if let Some(scanner) = self.scanner_try() {
            let live = scanner.registry().list_unsupported_files()?;
            self.failed_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .unsupported_rows = live.clone();
            live
        } else {
            self.failed_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .unsupported_rows
                .clone()
        };
        for local in &self.local_indexes {
            let reg = local.report_registry.lock().unwrap_or_else(PoisonError::into_inner);
            rows.extend(reg.list_unsupported_files()?);
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self::dedup_by_path(rows, |f| &f.path))
    }

    /// #299: indexed scanned PDFs across all libraries. Not a third ledger:
    /// the signal lives on files.no_text_layer, and these paths are never in
    /// unsupported_file because a scanned PDF has an extractor.
    pub(super) fn no_text_layer_rows_all(&self) -> Result<Vec<FileRecord>, ServiceError> {
        let mut rows = if let Some(scanner) = self.scanner_try() {
            scanner.registry().list_no_text_layer_files()?
        } else {
            Vec::new()
        };
        for local in &self.local_indexes {
            let reg = local.report_registry.lock().unwrap_or_else(PoisonError::into_inner);
            rows.extend(reg.list_no_text_layer_files()?);
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self::dedup_by_path(rows, |r| &r.path))
    }

    /// The coverage rollup rebuilt from the merged file rows (not a sum of the
    /// per-library rollups, which would double-count a mirrored path).
    pub(super) fn unsupported_rollup_all(&self) -> Result<Vec<UnsupportedExt>, ServiceError> {
        let mut by_ext: BTreeMap<String, UnsupportedExt> = BTreeMap::new();
        for f in self.unsupported_rows_all()? {
            let entry = by_ext
                .entry(f.ext.clone())
                .or_insert_with(|| UnsupportedExt {
                    ext: f.ext.clone(),
                    count: 0,
                    last_seen: 0,
                });
            entry.count += 1;
            entry.last_seen = entry.last_seen.max(f.seen_at);
        }
        let mut rollup: Vec<UnsupportedExt> = by_ext.into_values().collect();
        // Same order as `Registry::list_unsupported_exts`: biggest first.
        rollup.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.ext.cmp(&b.ext)));
        Ok(rollup)
    }

    /// Every 未索引 file across both ledgers and all libraries, path-ordered,
    /// mapped with the exact group rules of `rstxt_core::unindexed` (so the
    /// summary and the drilldown cannot drift), one row per path.
    pub fn unindexed_rows_all(&self) -> Result<Vec<UnindexedFile>, ServiceError> {
        // #312: a scan in flight must answer with no rows rather than a mixed
        // half-written snapshot (failed/unsupported fall back to cache but
        // no_text_layer_rows_all returns empty while the scanner is held).
        if self.scanner_try().is_none() {
            return Ok(Vec::new());
        }
        let mut rows = Vec::new();
        for r in self.failed_rows_all()? {
            if let FileStatus::Failed(reason) = r.status {
                rows.push(UnindexedFile {
                    path: r.path,
                    ext: r.ext,
                    size: r.size,
                    mtime: r.mtime_i64,
                    group: UnindexedGroup::for_fail_reason(reason),
                    reason: Some(reason.as_str()),
                    detail: r.fail_detail,
                failed_at: r.failed_at,
                seen_at: None,
                source: UnindexedSource::Failed,
            });
            }
        }
        for f in self.unsupported_rows_all()? {
            let group = UnindexedGroup::for_ext(&f.ext);
            rows.push(UnindexedFile {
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
            });
        }
        // #299: the image group also holds indexed scanned PDFs. They live
        // only in files, so they never enter the coverage-ledger rows above
        // and the two sources cannot double-count one path.
        for r in self.no_text_layer_rows_all()? {
            rows.push(UnindexedFile {
                path: r.path,
                ext: r.ext,
                size: r.size,
                mtime: r.mtime_i64,
                group: UnindexedGroup::Image,
                reason: None,
                detail: None,
                failed_at: None,
                seen_at: None,
                source: UnindexedSource::NoTextLayer,
            });
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self::dedup_by_path(rows, |r| &r.path))
    }

    /// Number of files whose extraction failed and is recorded in any meta.db
    /// (票 #41: the failure count belongs on the status bar; #201 stage 2:
    /// main + N in-place ledgers, distinct by path).
    ///
    /// Never blocks (票 #55): a running scan holds the scanner mutex for its
    /// entire duration and `service_status` runs on the UI thread. The main
    /// library then answers from the last cached rows; in-place ledgers are
    /// always short-lived locks.
    pub fn failed_count(&self) -> Result<usize, ServiceError> {
        let count = self.failed_rows_all()?.len();
        self.failed_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .count = count;
        Ok(count)
    }

    /// Rows whose extraction failed, ordered by path, capped at `limit`.
    /// Feeds the failure panel (path + reason + detail).
    ///
    /// Non-blocking for the same reason as [`Service::failed_count`]: while a
    /// scan owns the scanner mutex the panel shows the cached rows.
    pub fn failed_files(&self, limit: usize) -> Result<Vec<FileRecord>, ServiceError> {
        let mut rows = self.failed_rows_all()?;
        rows.truncate(limit);
        Ok(rows)
    }

    /// How many files the scanner met that no extractor can read, and how many
    /// extensions that covers (票 #98; #201 stage 2: main + N in-place ledgers,
    /// distinct by path). Both exact, both non-blocking for the same reason as
    /// [`Service::failed_count`].
    pub fn unsupported_totals(&self) -> Result<(usize, usize), ServiceError> {
        let files = self.unsupported_rows_all()?;
        let exts = files
            .iter()
            .map(|f| f.ext.as_str())
            .collect::<HashSet<_>>()
            .len();
        let totals = (files.len(), exts);
        let mut cache = self
            .failed_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache.unsupported_files = totals.0;
        cache.unsupported_exts = totals.1;
        Ok(totals)
    }

    /// The per-extension coverage rollup across all libraries, biggest first.
    /// Non-blocking; the cached rows answer while a scan owns the scanner.
    pub fn unsupported_rollup(&self) -> Result<Vec<UnsupportedExt>, ServiceError> {
        let rollup = self.unsupported_rollup_all()?;
        self.failed_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unsupported_rollup = rollup.clone();
        Ok(rollup)
    }

    /// One window of the files behind `ext` — the drilldown under a clicked
    /// rollup row. `Ok((rows, total))`: the window can be short near the end
    /// of the list, so the caller needs the total to render page controls.
    ///
    /// Non-blocking like its siblings: a scan in flight answers from the last
    /// known file rows, which is the same "here is what we knew" contract the
    /// failure panel already accepted (票 #55).
    pub fn unsupported_files(
        &self,
        ext: &str,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<UnsupportedFile>, usize), ServiceError> {
        let all = self.unsupported_rows_all()?;
        let matching: Vec<UnsupportedFile> = all
            .into_iter()
            .filter(|f| f.ext == ext)
            .collect();
        let total = matching.len();
        let rows = matching
            .into_iter()
            .skip(offset)
            .take(limit)
            .collect();
        Ok((rows, total))
    }

    /// The 未索引文件 panel's five headline counts (#129), derived read-time
    /// from the two ledgers across all libraries — see `rstxt_core::unindexed`.
    /// Non-blocking: the cached main rows answer while a scan owns the scanner;
    /// in-place ledgers stay live.
    pub fn unindexed_summary(&self) -> Result<Vec<(UnindexedGroup, usize)>, ServiceError> {
        // Keep the established non-blocking contract: a scan in flight answers
        // with no groups rather than a half-written snapshot (the panel shows
        // its own Busy line). With no in-place roots this is the old behavior
        // byte-for-byte.
        if self.scanner_try().is_none() {
            return Ok(Vec::new());
        }
        let mut counts: [(UnindexedGroup, usize); 5] = UNINDEXED_GROUPS.map(|g| (g, 0));
        for row in self.unindexed_rows_all()? {
            let idx = UNINDEXED_GROUPS
                .iter()
                .position(|g| *g == row.group)
                .expect("group always one of the five");
            counts[idx].1 += 1;
        }
        Ok(counts.into_iter().collect())
    }

    /// One window of the files behind a panel group (#129) — the drilldown
    /// under a clicked group header — with the same cross-library merge as
    /// [`Service::unindexed_summary`] so a count always equals its drilldown.
    pub fn unindexed_files(
        &self,
        group: UnindexedGroup,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<UnindexedFile>, ServiceError> {
        if self.scanner_try().is_none() {
            return Ok(Vec::new());
        }
        let rows = self.unindexed_rows_all()?;
        Ok(rows
            .into_iter()
            .filter(|r| r.group == group)
            .skip(offset)
            .take(limit)
            .collect())
    }

    /// In-memory per-plugin counters since this process started (#329).
    pub fn plugin_stats(&self) -> BTreeMap<String, PluginStats> {
        self.plugin_host.stats()
    }

    /// #329: precise old-file recognition for one built-in plugin. Only files
    /// the manifest declares (unsupported images, scanned PDFs with
    /// no_text_layer, and previously failed paths still matching the claim)
    /// are force-extracted; no full rebuild and no other plugin's index is
    /// touched. Runs through the scanner's single-commit re-extract loop with
    /// progress events, across the global library and every in-place library.
    /// Answers ReparseError::Busy while a scan owns any scanner.
    pub fn reextract_plugin(
        &self,
        manifest: &PluginManifest,
        emit: impl Fn(&ScanProgress),
    ) -> Result<ReparseCounts, ReparseError> {
        let claim = PluginClaim::new(manifest);
        let Some(scanner) = self.scanner_try() else {
            return Err(ReparseError::Busy);
        };
        let global_paths = claimed_old_files(scanner.registry(), &claim).map_err(ReparseError::Service)?;
        let mut locals: Vec<(std::sync::Arc<std::sync::Mutex<Scanner>>, Vec<PathBuf>)> = Vec::new();
        for local in &self.local_indexes {
            let reg = local.report_registry.lock().unwrap_or_else(PoisonError::into_inner);
            let paths = claimed_old_files(&reg, &claim).map_err(ReparseError::Service)?;
            drop(reg);
            if !paths.is_empty() {
                locals.push((std::sync::Arc::clone(&local.scanner), paths));
            }
        }
        let mut total = ReparseCounts::default();
        let mut run = |mut guard: std::sync::MutexGuard<'_, Scanner>, paths: Vec<PathBuf>| -> Result<(), ReparseError> {
            guard.begin_plugin_batch();
            let res = guard.reextract_many_with_progress(&paths, &emit);
            guard.end_plugin_batch();
            let c = res?;
            total.indexed += c.indexed;
            total.still_failed += c.still_failed;
            total.gone += c.gone;
            Ok(())
        };
        run(scanner, global_paths)?;
        for (arc, paths) in locals {
            let guard = match arc.try_lock() {
                Ok(g) => g,
                Err(std::sync::TryLockError::Poisoned(g)) => PoisonError::into_inner(g),
                Err(std::sync::TryLockError::WouldBlock) => return Err(ReparseError::Busy),
            };
            run(guard, paths)?;
        }
        Ok(total)
    }

    /// #130: unlock one encrypted file with a password and re-index it, a
    /// forced single-file re-extract (the scanner's mtime+size skip would
    /// otherwise never retry it). The password lives in process memory for
    /// this call only — never written to config, meta.db or the index.
    ///
    /// Returns the scanner's update outcome; `UpdateOutcome::Indexed` means
    /// the file is searchable and needs no password until its mtime changes.
    /// Non-blocking: while a scan owns the scanner this answers
    /// [`UnlockError::Busy`] instead of freezing the UI thread (票 #55).
    pub fn unlock_file(&self, path: &Path, password: &str) -> Result<UpdateOutcome, UnlockError> {
        let Some(mut scanner) = self.scanner_try() else {
            return Err(UnlockError::Busy);
        };
        scanner
            .reextract_with_password(path, Some(password))
            .map_err(UnlockError::from)
    }

    /// #173: force-re-extract every file in one 未索引文件 group (across all
    /// pages), with a single index commit at the end. Only the `parse` group
    /// is offered in the UI; the IPC layer explicitly rejects the others.
    ///
    /// Non-blocking like [`Self::unlock_file`]: while a scan owns the scanner
    /// this answers [`ReparseError::Busy`] instead of freezing the UI thread
    /// (票 #55). Holding the scanner via [`Self::scanner_try`] is deliberate —
    /// the cached `unindexed_files` path returns an empty vec during a scan and
    /// would make the button look like a silent no-op, so here the full path
    /// list is read straight from a consistent registry.
    pub fn reparse_group(
        &self,
        group: UnindexedGroup,
    ) -> Result<ReparseCounts, ReparseError> {
        let Some(mut scanner) = self.scanner_try() else {
            return Err(ReparseError::Busy);
        };
        // SQLite binds LIMIT as i64: `usize::MAX` wraps to -1, so ask for the
        // whole group with `i64::MAX as usize` instead (offset 0, no paging).
        let rows = unindexed::files(scanner.registry(), group, 0, i64::MAX as usize)
            .map_err(|e| ReparseError::Service(ServiceError::Registry(e)))?;
        let paths: Vec<PathBuf> = rows
            .into_iter()
            .map(|f| PathBuf::from(f.path))
            .collect();
        Ok(scanner.reextract_many(&paths)?)
    }
}

/// Paths in one registry that the manifest declares and that still need
/// derived-text recognition (#329).
pub(crate) fn claimed_old_files(
    reg: &Registry,
    claim: &PluginClaim,
) -> Result<Vec<PathBuf>, ServiceError> {
    let mut paths = Vec::new();
    for f in reg.list_unsupported_files()? {
        let path = PathBuf::from(&f.path);
        // PDFs live in `files`, never in the unsupported ledger; a category
        // claim must not pull a PDF row from here.
        if category_for_path(&path) != Category::Pdf && claim.claims(&path) {
            paths.push(path);
        }
    }
    for f in reg.list_no_text_layer_files()? {
        let path = PathBuf::from(&f.path);
        if f.no_text_layer && claim.claims(&path) {
            paths.push(path);
        }
    }
    for f in reg.list_failed()? {
        let path = PathBuf::from(&f.path);
        let pdf = category_for_path(&path) == Category::Pdf;
        // Only row-level scanned PDFs are plugin-claimed; encrypted, corrupt
        // and text-layer PDF failures stay untouched in the failure ledger.
        if claim.claims(&path) && (!pdf || f.no_text_layer) {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(dedup_by_identity(paths, rootset::same))
}

/// #347: deduplicate sorted paths by path identity rather than byte equality,
/// so Windows spellings of one file (case, `\\?\` verbatim prefix, UNC form)
/// are recognised as one entry while non-Windows behaviour stays unchanged.
/// `same` is authoritative (`rootset::same` in production); the bucket key is
/// only a coarse grouping hint so a large corpus stays linear.
fn dedup_by_identity(paths: Vec<PathBuf>, same: impl Fn(&Path, &Path) -> bool) -> Vec<PathBuf> {
    let mut buckets: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut out = Vec::new();
    for path in paths {
        let key = identity_bucket(&path);
        let kept = buckets.entry(key).or_default();
        if !kept.iter().any(|existing| same(existing, &path)) {
            kept.push(path.clone());
            out.push(path);
        }
    }
    out
}

/// Coarse bucket that groups equivalent spellings without deciding identity:
/// folds case and verbatim prefixes so `rootset::same` only compares within
/// small groups. Over-grouping is harmless — `same` makes the final call.
fn identity_bucket(path: &Path) -> String {
    let mut raw = path.to_string_lossy().into_owned();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        raw = format!(r"\\{rest}");
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        raw = rest.to_string();
    }
    raw = raw.replace('/', r"\");
    raw.to_lowercase()
}


#[cfg(test)]
mod tests {
    use super::*;
    use rstxt_core::registry::{FailReason, FileStatus, UnsupportedFile};
    use rstxt_plugins::manifest::PluginManifest;

    fn png_claim() -> PluginClaim {
        let manifest: PluginManifest = toml::from_str(
            r#"
id = "ocr"
version = "0.1.0"
protocol_version = 1
executable = "ocr.py"
[claims]
extensions = ["png"]
"#,
        )
        .unwrap();
        PluginClaim::new(&manifest)
    }

    fn failed_png(path: &str) -> FileRecord {
        FileRecord {
            path: path.into(),
            ext: "png".into(),
            category: "other".into(),
            mtime_i64: 1,
            size: 10,
            indexed_at: None,
            status: FileStatus::Failed(FailReason::Parse),
            fail_detail: Some("decode failed".into()),
            failed_at: Some(1),
            no_text_layer: false,
        }
    }

    fn unsupported_png(path: &str) -> UnsupportedFile {
        UnsupportedFile {
            ext: "png".into(),
            path: path.into(),
            size: 10,
            mtime: 1,
            seen_at: 1,
        }
    }

    /// #347: ledger union yields one path per identity in stable sorted order,
    /// on Linux byte-exact and on Windows with rootset's component fold.
    #[test]
    fn claimed_old_files_dedups_across_ledgers() {
        let dir = std::env::temp_dir().join(format!("rstxt-claimed-{}-posix", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reg = Registry::open(&dir.join("meta.db")).unwrap();
        reg.record_unsupported(&unsupported_png("/data/a.png")).unwrap();
        reg.upsert(&failed_png("/data/a.png")).unwrap();
        reg.upsert(&failed_png("/data/b.png")).unwrap();
        reg.upsert(&failed_png("/data/readme.txt")).unwrap();

        let got = claimed_old_files(&reg, &png_claim()).unwrap();
        assert_eq!(got, vec![PathBuf::from("/data/a.png"), PathBuf::from("/data/b.png")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #347: inject the Windows identity fold so the dedup algorithm is
    /// exercised on every host (case, verbatim prefix and UNC spellings).
    #[test]
    fn dedup_by_identity_folds_windows_spellings() {
        let windows_same = |a: &Path, b: &Path| {
            let norm = |p: &Path| -> String {
                let mut raw = p.to_string_lossy().into_owned();
                if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
                    raw = format!(r"\\{rest}");
                } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
                    raw = rest.to_string();
                }
                raw.replace('/', r"\").to_lowercase()
            };
            norm(a) == norm(b)
        };
        let input = vec![
            PathBuf::from(r"C:\Docs\a.png"),
            PathBuf::from(r"C:\Docs\b.png"),
            PathBuf::from(r"\\?\C:\Docs\a.png"),
            PathBuf::from(r"\\srv\share\a.png"),
            PathBuf::from(r"\\?\UNC\srv\share\a.png"),
            PathBuf::from(r"c:\docs\a.png"),
        ];
        let mut sorted = input.clone();
        sorted.sort();
        let got = dedup_by_identity(sorted, windows_same);
        assert_eq!(got.len(), 3, "three distinct files across case / verbatim / UNC spellings: {got:?}");
        assert!(got.iter().any(|p| windows_same(p, Path::new(r"C:\Docs\a.png"))));
        assert!(got.iter().any(|p| windows_same(p, Path::new(r"C:\Docs\b.png"))));
        assert!(got.iter().any(|p| windows_same(p, Path::new(r"\\srv\share\a.png"))));
    }

    #[cfg(windows)]
    #[test]
    fn claimed_old_files_dedups_windows_case_and_verbatim_spellings() {
        let dir = std::env::temp_dir().join(format!("rstxt-claimed-{}-win", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reg = Registry::open(&dir.join("meta.db")).unwrap();
        reg.record_unsupported(&unsupported_png(r"D:\Docs\a.png")).unwrap();
        reg.upsert(&failed_png(r"d:\docs\a.png")).unwrap();
        reg.upsert(&failed_png(r"\\?\D:\Docs\a.png")).unwrap();
        reg.upsert(&failed_png(r"\\srv\share\a.png")).unwrap();
        reg.upsert(&failed_png(r"\\?\UNC\srv\share\a.png")).unwrap();

        let got = claimed_old_files(&reg, &png_claim()).unwrap();
        assert_eq!(got.len(), 2, "case / verbatim / UNC variants collapse to one entry each: {got:?}");
        assert!(got.iter().any(|p| rootset::same(p, Path::new(r"D:\Docs\a.png"))));
        assert!(got.iter().any(|p| rootset::same(p, Path::new(r"\\srv\share\a.png"))));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
