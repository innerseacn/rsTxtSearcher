//! Read-only operations shared by the CLI and the MCP tools (票 #106).
//!
//! Both entry points call these functions with the same [`crate::params`]
//! structs and serialise the same [`crate::model`] structs. Nothing here writes
//! to the index, the registry, `config.toml`, or the filesystem — preview only
//! reads disk bytes, open/reveal only spawns a viewer.

use std::path::Path;
use std::time::Instant;

use chrono::Local;
use rstxt_core::agent_api::{DataPaths, ReadOnlyRegistry};
use rstxt_core::ext_group::ext_group_for_path;
use rstxt_core::library_set::LibrarySet;
use rstxt_core::preview::{
    Preview as CorePreview, PreviewReason as CorePreviewReason,
    PreviewSource as CorePreviewSource, SEARCH_GUARD,
};
#[cfg(test)]
use rstxt_core::preview as core_preview;
use rstxt_core::search::{
    export_terms, search_with_total_multi, Mode as CoreMode, SearchOptions,
};
use rstxt_core::unindexed::{self, UnindexedFile, UnindexedGroup};

use crate::error::Error;
use crate::model::{
    CountRow, FailuresOut, HitOut, OpenOut, PreviewOut, PreviewReason, PreviewSource, SearchOut,
    StatsOut, UnindexedDrilldownOut, UnindexedFileOut, UnindexedGroupOut,
};
use crate::params::{FailuresParams, Mode, PreviewParams, SearchParams, SortKey};

pub fn search(paths: &DataPaths, params: &SearchParams) -> Result<SearchOut, Error> {
    let mode = params.mode().map_err(Error::usage)?;
    let sort = params.sort_key().map_err(Error::usage)?;
    let filters = params.filters.clone().unwrap_or_default();
    filters.validate().map_err(Error::usage)?;
    let limit = params.limit();
    let offset = params.offset();

    let options = SearchOptions {
        mode: to_core_mode(mode),
        limit: SEARCH_GUARD,
        offset: 0,
    };
    let started = Instant::now();
    // #232: one assembly for every read surface. With no locals `all()` is
    // exactly one reader and `search_with_total_multi` delegates to
    // `search_with_total`, so the CLI/MCP output stays byte-identical to the
    // pre-stage-3 single-library path. The disjoint-root merge and its `total`
    // sum are unchanged; only the reader set knows its roots now.
    let set = LibrarySet::from_data_paths(paths, false).map_err(Error::from_core)?;
    let refs = set.all();
    let (hits, total, total_is_lower_bound) =
        search_with_total_multi(&refs, &params.query, &options).map_err(search_error)?;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let terms = export_terms(&params.query, to_core_mode(mode));
    let truncated =
        hits.len() < total || (hits.len() >= SEARCH_GUARD && total_is_lower_bound);

    let mut rows: Vec<HitOut> = hits
        .into_iter()
        .map(|hit| HitOut {
            ext_group: ext_group_for_path(Path::new(&hit.path))
                .as_str()
                .to_string(),
            path: hit.path,
            name: hit.name,
            ext: hit.ext,
            category: hit.category,
            mtime: hit.mtime_i64,
            size: hit.size,
            score: hit.score,
            matched_shards: hit.matched_shards,
            verified: hit.verified,
        })
        .collect();

    if !filters.is_empty() {
        let window = filters.time_range_at(Local::now().fixed_offset());
        rows.retain(|hit| filters.keep(hit, window));
    }
    if let Some((key, asc)) = sort {
        sort_hits(&mut rows, key, asc);
    }
    let filtered_total = rows.len();
    let page = rows.into_iter().skip(offset).take(limit).collect();

    Ok(SearchOut {
        query: params.query.clone(),
        mode: mode.as_str().to_string(),
        hits: page,
        total,
        filtered_total,
        truncated,
        total_is_lower_bound,
        elapsed_ms,
        terms,
        offset,
        limit,
    })
}

pub fn preview(paths: &DataPaths, params: &PreviewParams) -> Result<PreviewOut, Error> {
    // #232: route by path, never probe readers for a body. The old loop had to
    // guess ownership from `text` because container formats report
    // `source=Extract` even with `text=None` — the same path could fall through
    // to the main library and leak its body. `LibrarySet::preview_of` consults
    // exactly the owning reader; strict=false skips an unbuilt local while
    // still refusing schema drift.
    let set = LibrarySet::from_data_paths(paths, false).map_err(Error::from_core)?;
    Ok(preview_out(
        &params.path,
        set.preview_of(&params.path, params.offset),
    ))
}

pub fn stats(paths: &DataPaths) -> Result<StatsOut, Error> {
    let registry =
        ReadOnlyRegistry::open(&paths.registry_path()).map_err(Error::from_core)?;
    let stats = registry.stats().map_err(Error::from_core)?;
    Ok(StatsOut {
        data_dir: paths.data_dir.to_string_lossy().into_owned(),
        index_dir: paths.index_dir().to_string_lossy().into_owned(),
        registry_path: paths.registry_path().to_string_lossy().into_owned(),
        schema_version: stats.schema_version,
        files_total: stats.files_total,
        files_indexed: stats.files_indexed,
        files_failed: stats.files_failed,
        unsupported_total: stats.unsupported_files,
        unsupported_exts: stats.unsupported_exts,
        by_category: stats
            .by_category
            .into_iter()
            .map(|(key, count)| CountRow { key, count })
            .collect(),
        failed_by_reason: stats
            .failed_by_reason
            .into_iter()
            .map(|(key, count)| CountRow { key, count })
            .collect(),
    })
}

/// The five 未索引 groups of 票 #129, the same reading of the two ledgers the UI
/// panel shows (票 #147). The old two-ledger dump is gone: an agent asks the
/// user's question (*why is this file not searchable?*) and gets the user's
/// five answers, with an optional path-ordered drilldown into one of them.
pub fn failures(paths: &DataPaths, params: &FailuresParams) -> Result<FailuresOut, Error> {
    let registry =
        ReadOnlyRegistry::open(&paths.registry_path()).map_err(Error::from_core)?;
    let reader = registry.reader();
    let summary = unindexed::summary(&reader).map_err(Error::from_core)?;
    let total = summary.iter().map(|(_, count)| count).sum();
    let groups: Vec<UnindexedGroupOut> = summary
        .iter()
        .map(|(group, count)| UnindexedGroupOut {
            key: group.as_str().to_string(),
            count: *count,
        })
        .collect();

    let files = match params.group.as_deref() {
        None => None,
        Some(raw) => {
            let key = raw.trim().to_ascii_lowercase();
            let group = UnindexedGroup::from_key(&key).ok_or_else(|| {
                Error::usage(format!(
                    "unknown group '{raw}' (expected parse|encrypted|archive|image|other)"
                ))
            })?;
            let rows = unindexed::files(&reader, group, params.offset(), params.limit())
                .map_err(Error::from_core)?;
            // The summary count is the exact total behind the group; the rows
            // are one window of it.
            let count = summary
                .iter()
                .find(|(g, _)| *g == group)
                .map(|(_, n)| *n)
                .unwrap_or(0);
            Some(UnindexedDrilldownOut {
                group: key,
                rows: rows.iter().map(unindexed_file_out).collect(),
                total: count,
                offset: params.offset(),
            })
        }
    };

    Ok(FailuresOut {
        groups,
        total,
        files,
    })
}

/// Launch the platform opener (`open` / `open -R` / `xdg-open` / `explorer`).
pub fn open(path: &str, reveal: bool) -> Result<OpenOut, Error> {
    if !Path::new(path).exists() {
        return Err(Error::runtime("path_not_found", format!("path not found: {path}")));
    }
    let (program, args) = opener_command(path, reveal);
    std::process::Command::new(program)
        .args(&args)
        .spawn()
        .map_err(|e| Error::runtime("open_failed", format!("{program}: {e}")))?;
    Ok(OpenOut {
        action: if reveal { "reveal" } else { "open" }.to_string(),
        path: path.to_string(),
        launched: true,
    })
}

/// Pure command construction, split out so the platform branch is testable
/// without launching Finder/Explorer in CI.
pub fn opener_command(path: &str, reveal: bool) -> (&'static str, Vec<String>) {
    #[cfg(target_os = "macos")]
    {
        let mut args = Vec::new();
        if reveal {
            args.push("-R".to_string());
        }
        args.push(path.to_string());
        ("open", args)
    }
    #[cfg(target_os = "windows")]
    {
        if reveal {
            ("explorer", vec![format!("/select,{path}")])
        } else {
            ("explorer", vec![path.to_string()])
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // Linux has no portable "reveal" — xdg-open opens the file/parent.
        let _ = reveal;
        ("xdg-open", vec![path.to_string()])
    }
}

fn unindexed_file_out(row: &UnindexedFile) -> UnindexedFileOut {
    UnindexedFileOut {
        name: file_name(&row.path),
        path: row.path.clone(),
        ext: row.ext.clone(),
        group: row.group.as_str().to_string(),
        size: row.size,
        mtime: row.mtime,
        reason: row.reason.map(str::to_string),
        detail: row.detail.clone(),
        failed_at: row.failed_at,
        seen_at: row.seen_at,
    }
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn to_core_mode(mode: Mode) -> CoreMode {
    match mode {
        Mode::Precise => CoreMode::Precise,
        Mode::Fuzzy => CoreMode::Fuzzy,
    }
}

fn search_error(error: rstxt_core::search::SearchError) -> Error {
    let code = error.code().unwrap_or_else(|| "search_failed".to_string());
    Error::Runtime {
        code,
        message: error.to_string(),
    }
}

fn sort_hits(hits: &mut [HitOut], key: SortKey, asc: bool) {
    // `sort_by` is stable: ties keep the backend relevance order, matching the
    // UI's client sort (#71).
    hits.sort_by(|a, b| {
        let order = match key {
            SortKey::Name => a.name.cmp(&b.name),
            SortKey::Path => a.path.cmp(&b.path),
            SortKey::Category => a.category.cmp(&b.category),
            SortKey::Mtime => a.mtime.cmp(&b.mtime),
            SortKey::Size => a.size.cmp(&b.size),
        };
        if asc {
            order
        } else {
            order.reverse()
        }
    });
}

#[cfg(test)]
fn preview_of(
    reader: &tantivy::IndexReader,
    path: &str,
    offset: Option<u64>,
) -> PreviewOut {
    preview_out(path, core_preview::preview_of(reader, path, offset))
}

/// Core preview → CLI/MCP DTO: the `path` field is the only difference from the
/// UI wire shape (票 #151). Used by both the routed command and the single-
/// reader unit tests, so the two serialize identically.
fn preview_out(path: &str, core: CorePreview) -> PreviewOut {
    PreviewOut {
        path: path.to_string(),
        text: core.text,
        next_offset: core.next_offset,
        eof: core.eof,
        source: core.source.into(),
        reason: core.reason.map(Into::into),
    }
}

impl From<CorePreviewSource> for PreviewSource {
    fn from(source: CorePreviewSource) -> Self {
        match source {
            CorePreviewSource::Disk => PreviewSource::Disk,
            CorePreviewSource::Extract => PreviewSource::Extract,
            CorePreviewSource::Snapshot => PreviewSource::Snapshot,
        }
    }
}

impl From<CorePreviewReason> for PreviewReason {
    fn from(reason: CorePreviewReason) -> Self {
        match reason {
            CorePreviewReason::Unreadable => PreviewReason::Unreadable,
            CorePreviewReason::NonUtf8 => PreviewReason::NonUtf8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filters::hit;
    use rstxt_core::preview::PREVIEW_CHUNK;
    use std::path::PathBuf;

    /// Process-unique scratch dir for tests (#140): `pid` + a monotonic
    /// counter (nanos alone can still be read as "may collide" under parallel
    /// load). Pre-cleans a stale leftover so a crashed earlier run cannot
    /// poison the next one.
    fn unique_test_dir(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rstxt-agent-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `remove_dir_all` with short retries (#140): under parallel test load
    /// (WSL and CI) the OS can transiently refuse the removal — the observed
    /// panic was `DirectoryNotEmpty` while the directory's entries were still
    /// being drained. Retrying absorbs it; a real failure still panics.
    fn remove_dir_all_retry(dir: &std::path::Path) {
        use std::time::Duration;
        for attempt in 0..5u32 {
            match std::fs::remove_dir_all(dir) {
                Ok(()) => return,
                Err(_) if attempt < 4 => {
                    std::thread::sleep(Duration::from_millis(50 * u64::from(attempt + 1)));
                }
                Err(e) => panic!(
                    "remove_dir_all({}) failed after retries: {e}",
                    dir.display()
                ),
            }
        }
    }

    #[test]
    fn sort_is_stable_and_direction_aware() {
        let mut rows = vec![
            hit("b.txt", "/z/b.txt", "text", "document", 20, 2),
            hit("a.txt", "/y/a.txt", "text", "document", 20, 1),
            hit("c.txt", "/x/c.txt", "text", "document", 10, 3),
        ];
        sort_hits(&mut rows, SortKey::Name, true);
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            vec!["a.txt", "b.txt", "c.txt"]
        );
        sort_hits(&mut rows, SortKey::Mtime, false);
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            vec!["a.txt", "b.txt", "c.txt"],
            "equal mtimes keep the input (stable) order"
        );
    }

    #[test]
    fn preview_serves_disk_chunks_and_container_extracts() {
        let dir = unique_test_dir("preview");
        let text = dir.join("a.txt");
        std::fs::write(&text, "hello").unwrap();
        let index_dir = dir.join("index");
        std::fs::create_dir_all(&index_dir).unwrap();
        let index = tantivy::Index::create_in_dir(&index_dir, rstxt_core::schema::build_schema())
            .unwrap();
        rstxt_core::schema::register_tokenizers(&index);
        let reader = index.reader().unwrap();

        let out = preview_of(&reader, text.to_str().unwrap(), None);
        assert_eq!(out.source, PreviewSource::Disk);
        assert_eq!(out.text.as_deref(), Some("hello"));
        assert!(out.eof);
        assert!(out.next_offset.is_none());

        // 票 #151: the CLI/MCP adapter is the core pipeline plus the `path`
        // field — one implementation, not a second copy.
        let core = core_preview::preview_of(&reader, text.to_str().unwrap(), None);
        assert_eq!(out.path, text.to_str().unwrap());
        assert_eq!(out.text, core.text);
        assert_eq!(out.source, PreviewSource::from(core.source));
        assert_eq!(out.reason, core.reason.map(PreviewReason::from));

        let missing = dir.join("gone.txt");
        let out = preview_of(&reader, missing.to_str().unwrap(), None);
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::Unreadable));
        assert!(out.text.is_none());

        let binary = dir.join("b.bin");
        std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
        let out = preview_of(&reader, binary.to_str().unwrap(), None);
        assert_eq!(out.reason, Some(PreviewReason::NonUtf8));

        let container = dir.join("c.pdf");
        std::fs::write(&container, b"%PDF-1.4").unwrap();
        let out = preview_of(&reader, container.to_str().unwrap(), None);
        assert_eq!(out.source, PreviewSource::Extract);
        assert!(out.text.is_none());
        remove_dir_all_retry(&dir);
    }

    #[test]
    fn disk_chunks_resume_at_the_utf8_cut() {
        let dir = unique_test_dir("chunk");
        let path = dir.join("cn.txt");
        let text = "中".repeat((PREVIEW_CHUNK / 3) + 10);
        std::fs::write(&path, &text).unwrap();
        let index_dir = dir.join("index");
        std::fs::create_dir_all(&index_dir).unwrap();
        let index = tantivy::Index::create_in_dir(&index_dir, rstxt_core::schema::build_schema())
            .unwrap();
        rstxt_core::schema::register_tokenizers(&index);
        let reader = index.reader().unwrap();

        let first = preview_of(&reader, path.to_str().unwrap(), None);
        assert_eq!(first.source, PreviewSource::Disk);
        assert!(!first.eof);
        let head = first.text.expect("disk text");
        assert_eq!(head.len(), PREVIEW_CHUNK - (PREVIEW_CHUNK % 3));
        let second = preview_of(&reader, path.to_str().unwrap(), first.next_offset);
        assert!(second.eof);
        let tail = second.text.expect("disk text");
        assert_eq!(
            head.chars().count() + tail.chars().count(),
            text.chars().count()
        );
        remove_dir_all_retry(&dir);
    }

    // ---- #201 stage 3: CLI/MCP search fan-out over in-place libraries ----

    fn index_dir_with(data_dir: &std::path::Path, docs: &[(&str, &str)]) {
        let index_dir = data_dir.join("index");
        std::fs::create_dir_all(&index_dir).unwrap();
        let index =
            tantivy::Index::create_in_dir(&index_dir, rstxt_core::schema::build_schema()).unwrap();
        rstxt_core::schema::register_tokenizers(&index);
        let mut writer = rstxt_core::indexer::Indexer::new(index, 1, 15_000_000).unwrap();
        for (i, (path, body)) in docs.iter().enumerate() {
            let record = rstxt_core::registry::FileRecord {
                path: (*path).into(),
                ext: "txt".into(),
                category: "text".into(),
                mtime_i64: 1_700_000_000 + i as i64,
                size: body.len() as i64,
                indexed_at: Some(1_700_000_100),
                status: rstxt_core::registry::FileStatus::Indexed,
                fail_detail: None,
                failed_at: None,
                no_text_layer: false,
            };
            writer.upsert(&record, body).unwrap();
        }
        writer.commit().unwrap();
    }

    #[test]
    fn search_without_local_libraries_keeps_the_single_library_path() {
        let dir = unique_test_dir("single");
        let main_dir = dir.join("main");
        index_dir_with(&main_dir, &[("/only/main.txt", "singlelibtoken")]);
        let paths = DataPaths::at(&main_dir);
        assert!(paths.local_index_dirs.is_empty());
        let params = SearchParams {
            query: "singlelibtoken".into(),
            mode: None,
            limit: None,
            offset: None,
            sort: None,
            filters: None,
        };
        let out = search(&paths, &params).unwrap();
        assert_eq!(out.total, 1);
        assert_eq!(out.hits.len(), 1);
        assert_eq!(out.hits[0].path, "/only/main.txt");
        remove_dir_all_retry(&dir);
    }

    #[test]
    fn search_fans_out_to_in_place_libraries_and_sums_totals() {
        // #219/#221 make disjoint index roots a config-time invariant, so the
        // fast merge in `search_with_total_multi` no longer de-duplicates by
        // path across libraries — the libraries cannot share a path. The old
        // "mirrored path counted once" fixture used an illegal (overlapping)
        // configuration; use isolated paths and assert the direct sum instead.
        let dir = unique_test_dir("fanout");
        let main_dir = dir.join("main");
        let local = dir.join("local").join(".rstxt-index");
        index_dir_with(&main_dir, &[("/m/main.txt", "agentfanouttoken")]);
        index_dir_with(
            &local,
            &[
                ("/l/main-copy.txt", "agentfanouttoken"),
                ("/l/only.txt", "agentfanouttoken"),
            ],
        );
        let paths = DataPaths::at_with_local_pairs(&main_dir, [(PathBuf::from("/l"), local)]);
        let params = SearchParams {
            query: "agentfanouttoken".into(),
            mode: None,
            limit: None,
            offset: None,
            sort: None,
            filters: None,
        };

        let out = search(&paths, &params).unwrap();
        assert_eq!(out.total, 3, "disjoint libraries: main(1) + local(2) = 3");
        let mut got: Vec<&str> = out.hits.iter().map(|hit| hit.path.as_str()).collect();
        got.sort();
        assert_eq!(got, vec!["/l/main-copy.txt", "/l/only.txt", "/m/main.txt"]);
        assert_eq!(out.filtered_total, 3);

        // The fan-out path must work in both query modes; a precise-only
        // regression test would leave the TopDocs collector unproven.
        let fuzzy = SearchParams {
            mode: Some("fuzzy".into()),
            query: "agentfanouttoken".into(),
            limit: None,
            offset: None,
            sort: None,
            filters: None,
        };
        let out = search(&paths, &fuzzy).unwrap();
        assert_eq!(out.total, 3, "fuzzy fan-out keeps the same sum total");
        assert!(!out.hits.is_empty(), "fuzzy fan-out must actually match via TopDocs");
        remove_dir_all_retry(&dir);
    }

    // ---- #212 review / #232: preview path ownership across libraries ----

    #[test]
    fn preview_locates_a_container_body_only_indexed_in_an_in_place_library() {
        // The path sits under the configured local root, so the in-place
        // library owns it. No probing: the local body is served directly.
        let dir = unique_test_dir("preview-local-hit");
        let main_dir = dir.join("main");
        let local = dir.join("local").join(".rstxt-index");
        let pdf = "/docs/only-in-local.pdf";
        let local_body = "LOCAL 就地库抽取正文\n";
        // The main library indexes an unrelated doc; it has no row for `pdf`.
        index_dir_with(&main_dir, &[("/docs/unrelated.txt", "not the pdf")]);
        index_dir_with(&local, &[(pdf, local_body)]);
        let paths = DataPaths::at_with_local_pairs(
            &main_dir,
            [(PathBuf::from("/docs"), local)],
        );
        let params = PreviewParams {
            path: pdf.into(),
            offset: None,
        };

        let out = preview(&paths, &params).unwrap();
        assert_eq!(out.source, PreviewSource::Extract);
        assert_eq!(
            out.text.as_deref(),
            Some(local_body),
            "the owning in-place library serves its own body"
        );
        assert!(out.eof);
        remove_dir_all_retry(&dir);
    }

    #[test]
    fn preview_routes_a_shared_path_to_the_owning_in_place_library() {
        // #232 decision 2: explicit ownership, no fallback. The old probe-all
        // loop returned the main body; routing by root now returns the local
        // body for any path below the configured root.
        let dir = unique_test_dir("preview-routed-hit");
        let main_dir = dir.join("main");
        let local = dir.join("local").join(".rstxt-index");
        let pdf = "/docs/shared.pdf";
        let local_body = "LOCAL 另一份正文\n";
        index_dir_with(&main_dir, &[(pdf, "MAIN 主库抽取正文\n")]);
        index_dir_with(&local, &[(pdf, local_body)]);
        let paths = DataPaths::at_with_local_pairs(
            &main_dir,
            [(PathBuf::from("/docs"), local)],
        );
        let params = PreviewParams {
            path: pdf.into(),
            offset: None,
        };

        let out = preview(&paths, &params).unwrap();
        assert_eq!(out.source, PreviewSource::Extract);
        assert_eq!(
            out.text.as_deref(),
            Some(local_body),
            "the local root owns the path — the main body must not win"
        );
        remove_dir_all_retry(&dir);
    }

    #[test]
    fn preview_returns_empty_when_the_owning_library_has_no_body() {
        // The shared contract on the agent side: main holds a body, the
        // in-place library owns the path but has no row for it. Container
        // formats report `source=Extract` even with `text=None`; the old
        // probe-all loop could still leak the main body. Now it must not.
        let dir = unique_test_dir("preview-empty-owner");
        let main_dir = dir.join("main");
        let local = dir.join("local").join(".rstxt-index");
        let pdf = "/docs/secret.pdf";
        index_dir_with(&main_dir, &[(pdf, "MAIN 不应泄露\n")]);
        index_dir_with(&local, &[("/docs/unrelated.txt", "not the pdf")]);
        let paths = DataPaths::at_with_local_pairs(
            &main_dir,
            [(PathBuf::from("/docs"), local)],
        );
        let params = PreviewParams {
            path: pdf.into(),
            offset: None,
        };

        let out = preview(&paths, &params).unwrap();
        assert_eq!(out.source, PreviewSource::Extract);
        assert!(out.text.is_none(), "owning library has no body — never fall back");
        assert!(out.eof && out.next_offset.is_none());
        remove_dir_all_retry(&dir);
    }

    #[test]
    fn preview_without_local_libraries_keeps_the_single_library_contract() {
        // Fast-path degradation: no locals → one reader, same body/source as
        // the pre-stage-3 single-library agent.
        let dir = unique_test_dir("preview-single");
        let main_dir = dir.join("main");
        let pdf = "/docs/main-only.pdf";
        index_dir_with(&main_dir, &[(pdf, "MAIN 唯一正文\n")]);
        let paths = DataPaths::at(&main_dir);
        let params = PreviewParams {
            path: pdf.into(),
            offset: None,
        };

        let out = preview(&paths, &params).unwrap();
        assert_eq!(out.source, PreviewSource::Extract);
        assert_eq!(out.text.as_deref(), Some("MAIN 唯一正文\n"));
        assert!(out.eof && out.next_offset.is_none());
        remove_dir_all_retry(&dir);
    }
}
