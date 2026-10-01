use std::fmt;
use std::path::Path;

/// A file known to the index registry (meta.db).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    /// Absolute path (string form, used as primary key)
    pub path: String,
    /// Lowercase extension without the dot (`""` for none)
    pub ext: String,
    /// Category key: text|code|word|sheet|slides|pdf|email|archive|other
    pub category: String,
    /// Last modification time, unix seconds
    pub mtime_i64: i64,
    /// File size in bytes
    pub size: i64,
    /// When the content was last indexed, unix seconds; `None` = registered but not indexed yet
    pub indexed_at: Option<i64>,
}

#[derive(Debug)]
pub enum Error {
    Sql(rusqlite::Error),
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Sql(e) => write!(f, "sql: {e}"),
            Error::Io(e) => write!(f, "io: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Sql(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Registry {
    conn: rusqlite::Connection,
}

impl Registry {
    /// Open (creating if needed) the registry database at `path`, running migrations.
    pub fn open(path: &Path) -> Result<Registry> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = rusqlite::Connection::open(path)?;
        Self::migrate(&conn)?;
        Ok(Registry { conn })
    }

    fn migrate(conn: &rusqlite::Connection) -> Result<()> {
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version < 1 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS files (
                    path TEXT PRIMARY KEY NOT NULL,
                    ext TEXT NOT NULL,
                    category TEXT NOT NULL,
                    mtime_i64 INTEGER NOT NULL,
                    size INTEGER NOT NULL,
                    indexed_at INTEGER
                );
                PRAGMA user_version = 1;",
            )?;
        }
        Ok(())
    }

    /// Insert or replace the record keyed by `path`.
    pub fn upsert(&self, record: &FileRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO files(path, ext, category, mtime_i64, size, indexed_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path) DO UPDATE SET
               ext = excluded.ext,
               category = excluded.category,
               mtime_i64 = excluded.mtime_i64,
               size = excluded.size,
               indexed_at = excluded.indexed_at",
            rusqlite::params![
                record.path,
                record.ext,
                record.category,
                record.mtime_i64,
                record.size,
                record.indexed_at
            ],
        )?;
        Ok(())
    }

    fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileRecord> {
        Ok(FileRecord {
            path: row.get(0)?,
            ext: row.get(1)?,
            category: row.get(2)?,
            mtime_i64: row.get(3)?,
            size: row.get(4)?,
            indexed_at: row.get(5)?,
        })
    }

    /// Look up a single record by path.
    pub fn get(&self, path: &str) -> Result<Option<FileRecord>> {
        match self.conn.query_row(
            "SELECT path, ext, category, mtime_i64, size, indexed_at FROM files WHERE path = ?1",
            [path],
            Self::row_to_record,
        ) {
            Ok(record) => Ok(Some(record)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// All records, ordered by path.
    pub fn list(&self) -> Result<Vec<FileRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT path, ext, category, mtime_i64, size, indexed_at FROM files ORDER BY path ASC",
        )?;
        let rows = stmt.query_map([], Self::row_to_record)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Delete one record; returns whether a row was removed.
    pub fn remove(&self, path: &str) -> Result<bool> {
        let n = self.conn.execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(n > 0)
    }

    /// Applied schema version (`PRAGMA user_version`).
    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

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
        }
    }

    #[test]
    fn open_creates_parent_dirs_and_is_idempotent() {
        let p = std::env::temp_dir()
            .join(format!("rstxt-nested-{}", std::process::id()))
            .join("sub")
            .join("meta.db");
        let _ = std::fs::remove_dir_all(p.parent().unwrap().parent().unwrap());

        let r1 = Registry::open(&p).unwrap();
        assert_eq!(r1.schema_version().unwrap(), 1);
        drop(r1);

        let r2 = Registry::open(&p).unwrap();
        assert_eq!(r2.schema_version().unwrap(), 1);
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
}
