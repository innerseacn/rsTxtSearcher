//! Shared IPC test fixtures (temp dirs, in-ram/temp indexes, LibrarySet).
use std::path::PathBuf;

use rstxt_core::library_set::{LibrarySet, LocalOpenError};

/// A unique scratch directory for real files on disk (never `~/.rstxt/`).
pub(crate)     fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rstxt-preview89-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

/// A real temp index holding `files` (path → body); together with
    /// [`scratch`] the tests run the same disk + `get_stored_content` chain
    /// the IPC command runs. Never touches the real `~/.rstxt/`.
pub(crate)     fn preview_reader(tag: &str, files: &[(&str, &str)]) -> tantivy::IndexReader {
        use rstxt_core::indexer::Indexer;
        use rstxt_core::registry::{FileRecord, FileStatus};
        use rstxt_core::schema::{build_schema, register_tokenizers};
        use tantivy::Index;

        let root = std::env::temp_dir().join(format!("rstxt-preview-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let index_dir = root.join("index");
        std::fs::create_dir_all(&index_dir).unwrap();

        let index = Index::create_in_dir(index_dir, build_schema()).unwrap();
        register_tokenizers(&index);
        let reader = index.reader().unwrap();
        let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
        for (path, body) in files {
            indexer
                .upsert(
                    &FileRecord {
                        path: (*path).to_string(),
                        ext: "txt".into(),
                        category: "text".into(),
                        mtime_i64: 1_700_000_000,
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
        indexer.commit().unwrap();
        reader.reload().unwrap();
        reader
    }

pub(crate)     fn table_grid(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter()
            .map(|row| row.iter().map(|s| s.to_string()).collect())
            .collect()
    }

pub(crate)     fn reader_set(
        main: tantivy::IndexReader,
        locals: Vec<(&str, tantivy::IndexReader)>,
    ) -> LibrarySet {
        let parts = locals.into_iter().map(|(root, reader)| {
            (PathBuf::from(root), Ok::<_, LocalOpenError<String>>(reader))
        });
        LibrarySet::from_parts(main, parts, false).unwrap()
    }
