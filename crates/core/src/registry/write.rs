//! Writable registry operations: file rows, coverage ledger and rollups.

use super::{FileRecord, FileStatus, Registry, Result, UnsupportedFile};

impl Registry {
    /// Insert or replace the record keyed by `path`.
    pub fn upsert(&self, record: &FileRecord) -> Result<()> {
        // #299 write-point invariant: only a PDF row may carry the signal.
        assert!(
            !record.no_text_layer || record.ext.eq_ignore_ascii_case("pdf"),
            "no_text_layer is only valid on a pdf row (got ext={})",
            record.ext
        );
        let (status_key, reason_key) = match record.status {
            FileStatus::Indexed => ("indexed", None),
            FileStatus::Failed(reason) => ("failed", Some(reason.as_str())),
        };
        self.conn.execute(
            "INSERT INTO files(path, ext, category, mtime_i64, size, indexed_at, status, fail_reason, fail_detail, failed_at, no_text_layer)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(path) DO UPDATE SET
               ext = excluded.ext,
               category = excluded.category,
               mtime_i64 = excluded.mtime_i64,
               size = excluded.size,
               indexed_at = excluded.indexed_at,
               status = excluded.status,
               fail_reason = excluded.fail_reason,
               fail_detail = excluded.fail_detail,
               failed_at = excluded.failed_at,
               no_text_layer = excluded.no_text_layer",
            rusqlite::params![
                record.path,
                record.ext,
                record.category,
                record.mtime_i64,
                record.size,
                record.indexed_at,
                status_key,
                reason_key,
                record.fail_detail,
                record.failed_at,
                record.no_text_layer as i64
            ],
        )?;
        Ok(())
    }

    /// Delete one record; returns whether a row was removed.
    pub fn remove(&self, path: &str) -> Result<bool> {
        let n = self.conn.execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(n > 0)
    }

    /// Record that the scanner met a file it has no extractor for (票 #98).
    ///
    /// Idempotent per path: a second sighting of the same file only moves
    /// `seen_at` and `size`, it must not inflate the rollup — otherwise the
    /// aggregate and the drilldown would disagree on a rescan that changed
    /// nothing, and the panel's headline number would be a lie. A file whose
    /// extension changed (only reachable when an old build wrote it) moves its
    /// vote from the old extension to the new one.
    pub fn record_unsupported(&self, file: &UnsupportedFile) -> Result<()> {
        let previous: Option<String> = self
            .conn
            .query_row(
                "SELECT ext FROM unsupported_file WHERE path = ?1",
                [&file.path],
                |r| r.get(0),
            )
            .ok();
        self.conn.execute(
            "INSERT INTO unsupported_file(ext, path, size, mtime, seen_at)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET
               ext = excluded.ext,
               size = excluded.size,
               mtime = excluded.mtime,
               seen_at = excluded.seen_at",
            rusqlite::params![file.ext, file.path, file.size, file.mtime, file.seen_at],
        )?;
        if previous.as_deref() != Some(file.ext.as_str()) {
            // only a path we have not seen (or one that changed extension)
            // changes the rollup
            if let Some(old) = previous.as_deref() {
                self.adjust_ext(old, -1)?;
            }
            self.adjust_ext(&file.ext, 1)?;
        }
        self.conn.execute(
            "UPDATE unsupported_ext SET last_seen = MAX(last_seen, ?2) WHERE ext = ?1",
            rusqlite::params![file.ext, file.seen_at],
        )?;
        Ok(())
    }

    /// One vote for `ext` in the rollup (creating the row on first sight).
    fn adjust_ext(&self, ext: &str, delta: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO unsupported_ext(ext, count, last_seen) VALUES(?1, 0, 0)
             ON CONFLICT(ext) DO NOTHING",
            [ext],
        )?;
        self.conn.execute(
            "UPDATE unsupported_ext SET count = MAX(0, count + ?2) WHERE ext = ?1",
            rusqlite::params![ext, delta],
        )?;
        self.conn.execute("DELETE FROM unsupported_ext WHERE ext = ?1 AND count = 0", [ext])?;
        Ok(())
    }

    /// Forget a file from the coverage report; returns the extension it was
    /// filed under, or `None` when it was not recorded.
    ///
    /// The rollup is *recomputed* from the file table rather than decremented,
    /// so repeated removals, a sweep that already deleted the row, and a
    /// file that was counted under another extension all leave the aggregate
    /// equal to the drilldown.
    pub fn remove_unsupported(&self, path: &str) -> Result<Option<String>> {
        let ext: Option<String> = self
            .conn
            .query_row(
                "SELECT ext FROM unsupported_file WHERE path = ?1",
                [path],
                |r| r.get(0),
            )
            .ok();
        self.conn
            .execute("DELETE FROM unsupported_file WHERE path = ?1", [path])?;
        if let Some(ext) = &ext {
            self.recompute_ext_count(ext)?;
        }
        Ok(ext)
    }

    fn recompute_ext_count(&self, ext: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE unsupported_ext
             SET count = (SELECT COUNT(*) FROM unsupported_file WHERE ext = unsupported_ext.ext)
             WHERE ext = ?1",
            [ext],
        )?;
        self.conn
            .execute("DELETE FROM unsupported_ext WHERE ext = ?1 AND count = 0", [ext])?;
        Ok(())
    }

    /// Rebuild every rollup count from the file table — the belt to
    /// [`Registry::record_unsupported`]'s braces: one statement per extension,
    /// called after a deletion sweep so a long-lived database cannot drift
    /// away from the drilldown it is supposed to summarize.
    pub fn recompute_unsupported_counts(&self) -> Result<()> {
        self.conn.execute(
            "UPDATE unsupported_ext
             SET count = (SELECT COUNT(*) FROM unsupported_file WHERE ext = unsupported_ext.ext)",
            [],
        )?;
        self.conn
            .execute("DELETE FROM unsupported_ext WHERE count = 0", [])?;
        Ok(())
    }
}
