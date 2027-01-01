//! Unified library ownership — one `(root, reader)` set, one path→library
//! decision (decision #227 A, exec #232).
//!
//! Before this module the two read surfaces answered "which library owns this
//! path" differently: IPC carried its own `ReaderSet` with a `root`/`reader`
//! pair per in-place library, while the agent opened a bare `Vec<IndexReader>`
//! (roots already lost) and probed every reader for a body. The probe was not
//! just slower — for container formats `source=Extract` is reported even when
//! `text=None`, so "no body here" was indistinguishable from "not indexed
//! here" and a private library's path could be served from the main library.
//!
//! One set now owns both decisions:
//!
//! - [`owner`] is the single path→library decision (decision #251 A, exec
//!   #257). Every surface that asks "whose library holds this path" — the IPC
//!   reader, the watcher router and the scanner's backstop guard — calls it
//!   with the same two inputs: the configured roots and their **cached**
//!   spellings. It reuses [`crate::rootset`] for the prefix test (no second
//!   spelling logic) and picks the longest matching configured root.
//! - [`LibrarySet::reader_for`] is the read-surface wrapper: a path under no
//!   in-place root belongs to the main library.
//! - Ownership is **explicit, never a fallback**. A container whose owning
//!   library has no body returns that library's empty result, even when the
//!   main library happens to hold a body for the same path. This is the
//!   privacy constraint, enforced in one place.
//! - [`LibrarySet::all`] feeds `search_with_total_multi` as `&[&IndexReader]`;
//!   ownership data never crosses that seam, so the disjoint-root merge,
//!   `total` sum and debug-only duplicate assertion stay untouched.
//!
//! Strictness is an explicit input, not a second implementation: the app
//! assembles a just-built set with `strict=true` (an unreadable local is a
//! real startup error), the read-only agent with `strict=false` (a local whose
//! index was never built is skipped). Schema drift / I/O failures are refused
//! in both modes — reading a drifted index is the crash GLOSSARY.md warns
//! about.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::agent_api::{open_index_reader, AgentError, DataPaths};
use crate::preview::{
    preview_of as core_preview_of, preview_table_of as core_preview_table_of, Preview,
    TablePreview, TableWindowParser,
};
use crate::rootset;

/// Why one local library could not be opened. Only `Missing` is severity-by-
/// `strict`; every `Failed` is fatal in both modes. The error value is carried
/// so each caller keeps its own error type (`String` for IPC, `AgentError` for
/// the agent) without a conversion layer here.
#[derive(Debug)]
pub enum LocalOpenError<E> {
    /// No index has been built for a configured root yet.
    Missing(E),
    /// Schema drift, I/O, or a Tantivy error — always refused.
    Failed(E),
}

/// Which configured root owns `path` — the one ownership primitive every
/// library surface derives from (decision #251 A, exec #257).
///
/// `locals` yields `(configured_root, every accepted spelling of that root)`
/// pairs. A root matches when **any** of its spellings contains `path`
/// ([`rootset::under`]), so a symlink / junction-resolved event still lands in
/// the library that owns the configured root. Among the matching roots the
/// longest **configured** spelling wins — the length of the configured root,
/// not of the spelling that happened to match, so an alias never changes the
/// ranking. `None` means no configured root owns the path.
///
/// The spellings are cached inputs, never computed here: this is the preview /
/// snippet path, and [`rootset::under`] is I/O-free by contract
/// ([`crate::rootset`] module docs). A caller builds the table once, at
/// construction time, with [`rootset::spellings`].
pub fn owner<'a, I>(path: &Path, locals: I) -> Option<usize>
where
    I: IntoIterator<Item = (&'a Path, &'a [PathBuf])>,
{
    let mut best: Option<usize> = None;
    let mut best_len = 0usize;
    for (i, (root, spellings)) in locals.into_iter().enumerate() {
        if !spellings.iter().any(|s| rootset::under(path, s)) {
            continue;
        }
        let len = root.as_os_str().as_encoded_bytes().len();
        if len > best_len {
            best = Some(i);
            best_len = len;
        }
    }
    best
}

/// All libraries a read surface sees: the mandatory main library plus zero or
/// more in-place libraries, each paired with the root that owns its paths.
pub struct LibrarySet {
    main: tantivy::IndexReader,
    locals: Vec<(PathBuf, tantivy::IndexReader)>,
    /// Accepted spellings per local root, paired by index with `locals`.
    /// Computed once in [`LibrarySet::from_parts`] — ownership must not
    /// `canonicalize` per preview / snippet request.
    spellings: Vec<Vec<PathBuf>>,
}

impl fmt::Debug for LibrarySet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Tantivy's `IndexReader` is not `Debug`; the roots are the only
        // interesting part of the shape when a test needs `unwrap_err()`.
        f.debug_struct("LibrarySet")
            .field("locals", &self.locals.iter().map(|(root, _)| root).collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl LibrarySet {
    /// Shared assembly fold for both read surfaces. `strict` decides what a
    /// *missing* local library does; every other failure propagates unchanged.
    /// The main reader is supplied by the caller (always mandatory).
    pub fn from_parts<E>(
        main: tantivy::IndexReader,
        locals: impl IntoIterator<Item = (PathBuf, Result<tantivy::IndexReader, LocalOpenError<E>>)>,
        strict: bool,
    ) -> Result<Self, E> {
        let mut out = Vec::new();
        let mut spellings = Vec::new();
        for (root, opened) in locals {
            match opened {
                Ok(reader) => {
                    // Cached once, here: every later `reader_for` is pure path
                    // algebra (`owner`), never a `canonicalize`.
                    spellings.push(rootset::spellings(&root));
                    out.push((root, reader));
                }
                Err(LocalOpenError::Missing(_)) if !strict => {}
                Err(LocalOpenError::Missing(err)) => return Err(err),
                Err(LocalOpenError::Failed(err)) => return Err(err),
            }
        }
        Ok(Self {
            main,
            locals: out,
            spellings,
        })
    }

    /// Agent entry point: open every reader from `DataPaths`, read-only.
    ///
    /// `local_roots` and `local_index_dirs` are paired by index. The roots are
    /// taken from config at `DataPaths` construction time — there is no config
    /// re-read and no reverse derivation from an index directory here.
    pub fn from_data_paths(paths: &DataPaths, strict: bool) -> Result<Self, AgentError> {
        let main = open_index_reader(&paths.index_dir())?;
        debug_assert_eq!(
            paths.local_roots.len(),
            paths.local_index_dirs.len(),
            "DataPaths keeps local roots and index dirs paired by index"
        );
        let locals = paths
            .local_roots
            .iter()
            .zip(&paths.local_index_dirs)
            .map(|(root, index_dir)| {
                let opened = match open_index_reader(&index_dir.join("index")) {
                    Ok(reader) => Ok(reader),
                    Err(err @ AgentError::MissingIndex(_)) => Err(LocalOpenError::Missing(err)),
                    Err(err) => Err(LocalOpenError::Failed(err)),
                };
                (root.clone(), opened)
            });
        Self::from_parts(main, locals, strict)
    }

    /// Resolve which library owns `path` — the thin read-surface wrapper over
    /// [`owner`] with the cached spellings. A path under no in-place root
    /// belongs to the main library. Ownership is explicit — there is
    /// deliberately no "try another reader for a body" step, so a private
    /// library's path cannot leak to the main library.
    pub fn reader_for(&self, path: &str) -> &tantivy::IndexReader {
        let owned = owner(
            Path::new(path),
            self.locals
                .iter()
                .map(|(root, _)| root.as_path())
                .zip(self.spellings.iter().map(Vec::as_slice)),
        );
        owned.map_or(&self.main, |i| &self.locals[i].1)
    }

    /// All readers, main first — the fan-out input for `search_with_total_multi`.
    /// With no in-place libraries this is exactly one reader, the old fast path.
    pub fn all(&self) -> Vec<&tantivy::IndexReader> {
        let mut readers = Vec::with_capacity(self.locals.len() + 1);
        readers.push(&self.main);
        readers.extend(self.locals.iter().map(|(_, reader)| reader));
        readers
    }

    /// Refresh every reader so a commit made since the last command is visible.
    pub fn reload_all(&self) {
        let _ = self.main.reload();
        for (_, reader) in &self.locals {
            let _ = reader.reload();
        }
    }

    /// The whole preview ownership decision in one place: route by path, then
    /// run the shared core pipeline on the owning reader *only*. A container
    /// format whose owning library holds no body returns `text: None` from
    /// that library — never another library's body. `Disk / Extract /
    /// Snapshot`, `next_offset` and empty-text-on-miss are unchanged because
    /// this delegates to [`crate::preview::preview_of`].
    pub fn preview_of(&self, path: &str, offset: Option<u64>) -> Preview {
        core_preview_of(self.reader_for(path), path, offset)
    }

    /// The table twin of [`LibrarySet::preview_of`]: the *same* path→library
    /// decision, then the shared core table seam on the owning reader only.
    /// `#305` / `#311` require ownership to cover table preview too — a table
    /// window must never fall back to another library's body. The parser is
    /// injected by the caller (core cannot depend on `rstxt-parsers`); source,
    /// budget and reason semantics stay in [`crate::preview`].
    pub fn preview_table_of<P: TableWindowParser>(
        &self,
        parser: &P,
        path: &str,
        offset: Option<u64>,
    ) -> TablePreview {
        core_preview_table_of(parser, self.reader_for(path), path, offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexer::Indexer;
    use crate::preview::{PreviewReason, PreviewSource};
    use crate::registry::{FileRecord, FileStatus};
    use crate::schema::{build_schema, register_tokenizers};
    use tantivy::Index;

    /// In-ram reader with the given container docs (`.pdf` so preview serves
    /// the indexed body as `Extract` without touching disk).
    fn reader_with(docs: &[(&str, &str)]) -> tantivy::IndexReader {
        let index = Index::create_in_ram(build_schema());
        register_tokenizers(&index);
        let reader = index.reader().unwrap();
        let mut writer = Indexer::new(index, 1, 15_000_000).unwrap();
        for (i, (path, body)) in docs.iter().enumerate() {
            writer
                .upsert(
                    &FileRecord {
                        path: (*path).into(),
                        ext: "pdf".into(),
                        category: "pdf".into(),
                        mtime_i64: 1_700_000_000 + i as i64,
                        size: body.len() as i64,
                        indexed_at: Some(1_700_000_000),
                        status: FileStatus::Indexed,
                        fail_detail: None,
                        failed_at: None,
                        no_text_layer: false,
                    },
                    body,
                )
                .unwrap();
        }
        writer.commit().unwrap();
        reader.reload().unwrap();
        reader
    }

    fn set(
        main: tantivy::IndexReader,
        locals: Vec<(&str, tantivy::IndexReader)>,
    ) -> LibrarySet {
        let parts = locals.into_iter().map(|(root, reader)| {
            (PathBuf::from(root), Ok::<_, LocalOpenError<String>>(reader))
        });
        LibrarySet::from_parts(main, parts, false).unwrap()
    }

    #[test]
    fn reader_for_routes_by_root_and_the_longest_root_wins() {
        let main = reader_with(&[("/public/a.pdf", "MAIN")]);
        let local = reader_with(&[("/private/b.pdf", "LOCAL")]);
        let deep = reader_with(&[("/private/deep/c.pdf", "DEEP")]);
        let set = set(
            main,
            vec![("/private", local), ("/private/deep", deep)],
        );

        assert_eq!(
            set.preview_of("/private/b.pdf", None).text.as_deref(),
            Some("LOCAL"),
            "the longest matching root owns the path"
        );
        assert_eq!(
            set.preview_of("/private/deep/c.pdf", None).text.as_deref(),
            Some("DEEP"),
            "a nested root wins over its parent"
        );
        assert_eq!(
            set.preview_of("/public/a.pdf", None).text.as_deref(),
            Some("MAIN"),
            "a path under no local root belongs to the main library"
        );
        let all = set.all();
        assert_eq!(all.len(), 3, "main first, then locals — fan-out unchanged");
    }

    /// The shared contract of #232: explicit ownership, no fallback. The
    /// owning in-place library has no body for the path; the main library has
    /// one; preview must still return the owning library's empty result.
    #[test]
    fn missing_body_in_the_owning_library_never_falls_back_to_main() {
        let shared = "/private/secret.pdf";
        let main = reader_with(&[(shared, "MAIN 不能泄露")]);
        let local = reader_with(&[]);
        let set = set(main, vec![("/private", local)]);

        let out = set.preview_of(shared, None);
        assert_eq!(out.source, PreviewSource::Extract);
        assert!(out.text.is_none(), "the owning library has no body — stay empty");
        assert!(out.eof && out.next_offset.is_none(), "one-shot contract unchanged");
    }

    /// #305/#311: table preview routes by the *same* owner as text preview.
    /// The file is absent on disk so the seam serves the owning library's
    /// stored body as a snapshot; the main library's body must not leak in.
    #[test]
    fn table_preview_uses_the_same_owner_as_text_preview() {
        let shared = "/private/secret.csv";
        let main = reader_with(&[(shared, "MAIN 不能泄露,xx\n")]);
        let local = reader_with(&[(shared, "本地,正文\n")]);
        let owned = set(main, vec![("/private", local)]);

        let out = owned.preview_table_of(&crate::preview::TestTableParser, shared, None);
        assert_eq!(out.source, PreviewSource::Snapshot);
        assert_eq!(out.reason, Some(PreviewReason::Unreadable));
        assert_eq!(
            out.rows,
            vec![vec!["本地".to_string(), "正文".to_string()]],
            "table preview must read the owning library, not main"
        );

        // No body in the owner → empty grid, never main's body (privacy).
        let main = reader_with(&[(shared, "MAIN 不能泄露,xx\n")]);
        let local = reader_with(&[]);
        let no_body = set(main, vec![("/private", local)]);
        let out = no_body.preview_table_of(&crate::preview::TestTableParser, shared, None);
        assert!(out.rows.is_empty(), "no body in the owner stays empty for table too");
    }

    #[test]
    fn no_local_libraries_degrades_to_one_reader_and_the_single_body() {
        let main = reader_with(&[("/a.pdf", "ONLY")]);
        let set = set(main, vec![]);
        assert_eq!(set.all().len(), 1);
        let out = set.preview_of("/a.pdf", None);
        assert_eq!(out.text.as_deref(), Some("ONLY"));
        assert_eq!(out.source, PreviewSource::Extract);
        assert!(out.eof && out.next_offset.is_none());
    }

    #[test]
    fn strict_controls_only_missing_and_drift_is_always_refused() {
        let main = reader_with(&[]);
        let missing = || LocalOpenError::Missing(AgentError::MissingIndex(PathBuf::from("/gone")));
        let drift = || {
            LocalOpenError::Failed(AgentError::SchemaMismatch {
                on_disk: 1,
                expected: build_schema().fields().count(),
            })
        };

        let strict = LibrarySet::from_parts(
            reader_with(&[]),
            vec![(PathBuf::from("/private"), Err(missing()))],
            true,
        );
        assert!(strict.is_err(), "strict=true: a just-built local must open or fail");

        let lenient = LibrarySet::from_parts(
            main.clone(),
            vec![(PathBuf::from("/private"), Err(missing()))],
            false,
        )
        .unwrap();
        assert_eq!(lenient.all().len(), 1, "strict=false: missing local is skipped");

        for strict in [true, false] {
            let err = LibrarySet::from_parts(
                main.clone(),
                vec![(PathBuf::from("/private"), Err(drift()))],
                strict,
            )
            .unwrap_err();
            assert!(
                matches!(err, AgentError::SchemaMismatch { .. }),
                "schema drift is refused in both modes (strict={strict})"
            );
        }
    }

    /// #257 parity: the in-place root is configured under one spelling and the
    /// path arrives under the other. Both spellings must route to the local
    /// library — that is the whole point of caching `rootset::spellings` — and
    /// the cross case (configured spelling owned locally, body only in main)
    /// must still not fall back.
    #[cfg(unix)]
    #[test]
    fn cached_spellings_route_both_sides_of_a_symlink_to_the_local_library() {
        let base = temp_dir("spellings");
        let real = base.join("real");
        let link = base.join("link");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let resolved_doc = real.join("private.pdf");
        let configured_secret = link.join("secret.pdf");
        let main = reader_with(&[
            (resolved_doc.to_str().unwrap(), "MAIN 不能泄露"),
            (configured_secret.to_str().unwrap(), "MAIN 不能泄露"),
        ]);
        let local = reader_with(&[(resolved_doc.to_str().unwrap(), "LOCAL")]);
        let set = set(main, vec![(link.to_str().unwrap(), local)]);

        assert_eq!(
            set.preview_of(resolved_doc.to_str().unwrap(), None).text.as_deref(),
            Some("LOCAL"),
            "a path in the resolved spelling belongs to the configured local root"
        );
        let cross = set.preview_of(configured_secret.to_str().unwrap(), None);
        assert!(
            cross.text.is_none(),
            "the configured spelling is owned by the local library too — never the main body"
        );

        drop(set);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// #257: ownership reads the spellings cached at construction. Once the
    /// alias is gone a fresh `rootset::spellings` would collapse to the
    /// configured path only, so the second set below demonstrates what the
    /// cache buys: the live set keeps routing the resolved path home, while a
    /// set built after the unlink no longer does.
    #[cfg(unix)]
    #[test]
    fn reader_for_never_recanonicalizes_after_construction() {
        let base = temp_dir("cached");
        let real = base.join("real");
        let link = base.join("link");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let doc = real.join("a.pdf");
        let doc_str = doc.to_str().unwrap();

        let main = reader_with(&[(doc_str, "MAIN")]);
        let local = reader_with(&[(doc_str, "LOCAL")]);
        let set = set(main, vec![(link.to_str().unwrap(), local)]);
        assert_eq!(
            set.preview_of(doc_str, None).text.as_deref(),
            Some("LOCAL"),
            "the cached resolved spelling owns the path"
        );

        std::fs::remove_file(&link).unwrap();
        assert_eq!(
            set.preview_of(doc_str, None).text.as_deref(),
            Some("LOCAL"),
            "routing reads the construction-time cache, not a per-request canonicalize"
        );

        // The discriminating half: with the alias gone, a *new* spelling table
        // has no resolved entry, so the resolved path falls back to main. A
        // per-request canonicalize would have made the live set behave like
        // this — it must not.
        let fresh_main = reader_with(&[(doc_str, "MAIN")]);
        let fresh_local = reader_with(&[(doc_str, "LOCAL")]);
        let fresh = LibrarySet::from_parts(
            fresh_main,
            vec![(
                link.clone(),
                Ok::<_, LocalOpenError<String>>(fresh_local),
            )],
            false,
        )
        .unwrap();
        assert_eq!(
            fresh.preview_of(doc_str, None).text.as_deref(),
            Some("MAIN"),
            "control: without the cached alias the resolved path is not owned"
        );

        drop(fresh);
        drop(set);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// #257: the primitive's own contract — match on any spelling, rank by the
    /// configured root's byte length (an alias that resolves deeper must not
    /// steal ownership from a longer configured root).
    #[cfg(unix)]
    #[test]
    fn owner_ranks_by_configured_length_not_by_the_matching_spelling() {
        let base = temp_dir("owner-rank");
        let private = base.join("private");
        let deep = private.join("deep");
        let link = base.join("link");
        std::fs::create_dir_all(&deep).unwrap();
        std::os::unix::fs::symlink(&deep, &link).unwrap();

        let private_spellings = rootset::spellings(&private);
        let link_spellings = rootset::spellings(&link);
        let locals = [
            (private.as_path(), private_spellings.as_slice()),
            (link.as_path(), link_spellings.as_slice()),
        ];
        let doc = deep.join("c.pdf");
        assert_eq!(
            owner(&doc, locals),
            Some(0),
            "the longer configured root wins even though the alias resolves deeper"
        );
        assert_eq!(owner(&base.join("elsewhere/c.pdf"), locals), None);

        std::fs::remove_dir_all(&base).unwrap();
    }

    /// #275: on Windows a cached verbatim spelling must match an ordinary
    /// watcher / preview event path, and ownership must still be ranked by the
    /// *configured* root length — never by the spelling that happened to match.
    #[cfg(windows)]
    #[test]
    fn windows_owner_matches_verbatim_spelling_and_ranks_by_configured_length() {
        let shallow = PathBuf::from(r"D:\junction");
        let deep = PathBuf::from(r"D:\junction\deep");
        // The verbatim entries are what `rootset::spellings` caches from
        // `canonicalize`; the ordinary entries are the configured roots.
        let shallow_sp = vec![shallow.clone(), PathBuf::from(r"\\?\D:\real")];
        let deep_sp = vec![deep.clone(), PathBuf::from(r"\\?\D:\real\deep")];
        let locals = [
            (shallow.as_path(), shallow_sp.as_slice()),
            (deep.as_path(), deep_sp.as_slice()),
        ];

        // Ordinary spelling of the resolved deep directory: only the verbatim
        // spellings can match, and the deeper configured root must win.
        assert_eq!(
            owner(Path::new(r"D:\real\deep\c.pdf"), locals),
            Some(1),
            "verbatim cached spelling matches an ordinary path; longer configured root wins"
        );
        assert_eq!(
            owner(Path::new(r"D:\real\c.pdf"), locals),
            Some(0),
            "the shallow root still owns its own paths"
        );
        assert_eq!(owner(Path::new(r"D:\elsewhere\c.pdf"), locals), None);
    }

    fn built_index_dir(index_dir: &Path) {
        std::fs::create_dir_all(index_dir).unwrap();
        let index = Index::create_in_dir(index_dir, build_schema()).unwrap();
        register_tokenizers(&index);
        let mut writer: tantivy::IndexWriter = index.writer(20_000_000).unwrap();
        writer.commit().unwrap();
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rstxt-library-set-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Tantivy's mmap-backed readers can leave a transient `DirectoryNotEmpty`
    /// / `PermissionDenied` on the directory right after the last reader drops.
    /// Retry the transient cleanup error instead of making the test flaky; a
    /// persistent failure still panics, so cleanup is never silently skipped.
    fn remove_temp_dir(dir: &Path) {
        for attempt in 0..20 {
            match std::fs::remove_dir_all(dir) {
                Ok(()) => return,
                Err(err)
                    if attempt < 19
                        && matches!(
                            err.kind(),
                            std::io::ErrorKind::DirectoryNotEmpty
                                | std::io::ErrorKind::PermissionDenied
                        ) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(err) => panic!("failed to remove temp dir {}: {err}", dir.display()),
            }
        }
    }

    #[test]
    fn from_data_paths_uses_paired_roots_and_never_creates_a_missing_local() {
        let dir = temp_dir("paths");
        let main_data = dir.join("data");
        let built_root = dir.join("built");
        let missing_root = dir.join("gone");
        built_index_dir(&main_data.join("index"));
        built_index_dir(&built_root.join(".rstxt-index").join("index"));

        let paths = DataPaths::at_with_local_roots(
            &main_data,
            [built_root.clone(), missing_root.clone()],
        );
        assert_eq!(paths.local_roots.len(), paths.local_index_dirs.len());
        assert_eq!(
            paths.local_index_dirs[0],
            built_root.join(".rstxt-index"),
            "the index dir is derived forward from the configured root"
        );

        let before: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        let lenient = LibrarySet::from_data_paths(&paths, false).unwrap();
        assert_eq!(lenient.all().len(), 2, "main + the one built local");
        assert!(!missing_root.exists(), "a configured local must never be created");
        let after: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(before, after, "opening readers must not write");

        let strict = LibrarySet::from_data_paths(&paths, true).unwrap_err();
        assert!(matches!(strict, AgentError::MissingIndex(_)));
        drop(lenient);
        remove_temp_dir(&dir);
    }

    #[test]
    fn from_data_paths_refuses_a_drifted_local_index_in_both_modes() {
        let dir = temp_dir("drift");
        let main_data = dir.join("data");
        let local_root = dir.join("local");
        built_index_dir(&main_data.join("index"));
        let drifted = local_root.join(".rstxt-index").join("index");
        std::fs::create_dir_all(&drifted).unwrap();
        let mut builder = tantivy::schema::Schema::builder();
        builder.add_text_field("only", tantivy::schema::STRING);
        let index = Index::create_in_dir(&drifted, builder.build()).unwrap();
        let mut writer: tantivy::IndexWriter = index.writer(20_000_000).unwrap();
        writer.commit().unwrap();

        let paths = DataPaths::at_with_local_roots(&main_data, [local_root]);
        for strict in [true, false] {
            let err = LibrarySet::from_data_paths(&paths, strict).unwrap_err();
            assert!(
                matches!(err, AgentError::SchemaMismatch { .. }),
                "drift is refused, never skipped (strict={strict})"
            );
        }
        remove_temp_dir(&dir);
    }
}
