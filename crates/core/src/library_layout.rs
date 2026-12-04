//! In-place (local) library layout — the single read-only derivation seam
//! (decision #226 A, exec #231, deepened by #252 A / exec #258).
//!
//! This module owns the two things that used to be spelled out twice: the
//! in-place index directory name ([`LOCAL_INDEX_DIR_NAME`]) and the derivation
//! `<root>/.rstxt-index` ([`local_index_dir`]). The service re-exports both so
//! scanner / service call sites keep using `config::LOCAL_INDEX_DIR_NAME`;
//! the agent reads the same derivation here without depending on the service.
//!
//! [`Layout::read`] owns the I/O and applies an explicit [`ReadPolicy`]: the
//! agent calls it with [`ReadPolicy::Lenient`] (missing / unreadable / malformed
//! config degrades to the empty layout), while [`ReadPolicy::Strict`] surfaces
//! the [`ReadError`] instead. [`parse`] stays the module-internal pure seam
//! (zero I/O) that both policies share.
//!
//! [`Layout::from_roots`] is the service-facing entry point: the service has
//! already parsed the full `Config` through `toml::from_str` and validated it,
//! so it hands the roots over without reading the same file twice and without
//! losing the other config keys to a minimal projection. No validation lives
//! here — `Config::validate` remains the only configuration gate.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Name of the in-place index directory under a local root (#201 stage 1).
///
/// Single source of truth: the service re-exports this for its default
/// `exclude_dirs`, `local_index_dir`, and the scanner's pruning rules.
pub const LOCAL_INDEX_DIR_NAME: &str = ".rstxt-index";

/// Derive the in-place index data dir for `root`: `<root>/.rstxt-index`.
///
/// No pointer file, no global `data_dir()` resolution, no writes — copying a
/// root carries its index along; deleting the root drops the index.
pub fn local_index_dir(root: &Path) -> PathBuf {
    root.join(LOCAL_INDEX_DIR_NAME)
}

/// Minimal `config.toml` projection. Unknown keys are ignored by serde, so a
/// full service config can be fed to [`parse`] unchanged.
#[derive(Debug, Deserialize)]
struct MinimalConfig {
    #[serde(default)]
    local_index_roots: Vec<PathBuf>,
}

/// The local-library layout derived from a config.toml.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    /// Configured in-place roots, in file order.
    pub local_index_roots: Vec<PathBuf>,
}

/// How [`Layout::read`] treats a missing, unreadable or malformed config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadPolicy {
    /// Degrade any read or parse failure to the empty (single-library) layout.
    /// This is the agent's recorded policy (#226 A).
    Lenient,
    /// Surface the failure as [`ReadError`] instead of degrading.
    Strict,
}

impl Layout {
    /// Read `local_index_roots` from `path` under `policy`.
    ///
    /// [`ReadPolicy::Lenient`] never fails: a missing file, an I/O error and a
    /// malformed document all yield [`Layout::default`]. [`ReadPolicy::Strict`]
    /// returns the originating [`ReadError`] in those cases.
    pub fn read(path: &Path, policy: ReadPolicy) -> Result<Layout, ReadError> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => {
                return match policy {
                    ReadPolicy::Lenient => Ok(Layout::default()),
                    ReadPolicy::Strict => Err(ReadError::Io(e)),
                }
            }
        };
        match parse(&text) {
            Ok(layout) => Ok(layout),
            Err(e) => match policy {
                ReadPolicy::Lenient => Ok(Layout::default()),
                ReadPolicy::Strict => Err(ReadError::Parse(e)),
            },
        }
    }

    /// Build a layout from roots that were already parsed and validated by the
    /// caller (the service's `Config`). Zero I/O: no second read of the same
    /// file, no projection that could drop other config keys.
    pub fn from_roots(roots: &[PathBuf]) -> Layout {
        Layout {
            local_index_roots: roots.to_vec(),
        }
    }

    /// The in-place index data dirs, in configured order.
    pub fn local_index_dirs(&self) -> Vec<PathBuf> {
        self.local_index_roots.iter().map(|r| local_index_dir(r)).collect()
    }
}

/// Error from [`Layout::read`] under [`ReadPolicy::Strict`].
#[derive(Debug)]
pub enum ReadError {
    /// The config file could not be read (including "does not exist").
    Io(std::io::Error),
    /// The config file was read but is not valid TOML for this projection.
    Parse(ParseError),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Io(e) => write!(f, "library layout read: {e}"),
            ReadError::Parse(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReadError::Io(e) => Some(e),
            ReadError::Parse(e) => Some(e),
        }
    }
}

/// Error from [`parse`]. A dedicated type keeps the seam independent of the
/// TOML implementation; callers decide whether to surface or swallow it.
#[derive(Debug)]
pub enum ParseError {
    Toml(toml::de::Error),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Toml(e) => write!(f, "library layout parse: {e}"),
        }
    }
}

impl std::error::Error for ParseError {}

impl From<toml::de::Error> for ParseError {
    fn from(e: toml::de::Error) -> Self {
        ParseError::Toml(e)
    }
}

/// Project `local_index_roots` from a config.toml text slice (zero I/O).
///
/// Module-internal seam shared by both [`ReadPolicy`] arms of [`Layout::read`]
/// and by the syntax-level tests below. A missing key yields an empty layout
/// (the single-library default); a malformed document or a wrong-typed field is
/// returned as `Err`. There is no silent fallback and no second validation gate
/// here — the policy is chosen by the caller.
fn parse(text: &str) -> Result<Layout, ParseError> {
    let minimal: MinimalConfig = toml::from_str(text)?;
    Ok(Layout {
        local_index_roots: minimal.local_index_roots,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rstxt-layout-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Directory names plus their mtimes, to prove a read never creates or
    /// rewrites anything.
    fn snapshot(dir: &Path) -> Vec<(String, SystemTime)> {
        let mut entries: Vec<(String, SystemTime)> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let meta = entry.metadata().unwrap();
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    meta.modified().unwrap(),
                )
            })
            .collect();
        entries.sort();
        entries
    }

    // ---- pure seam: TOML syntax coverage (kept from #231) ----

    #[test]
    fn parse_derives_local_index_dirs_from_a_realistic_config() {
        let text = concat!(
            "include_roots = [\"/data/docs\"]\n",
            "# local_index_roots = [\"/trap\"] is only a comment\n",
            "local_index_roots = [\n",
            "    \"/data/private\",\n",
            "    '/data/single-quoted',\n",
            "    \"C:\\\\Users\\\\me\\\\docs\",\n",
            "]\n",
            "scan_interval = \"30s\"\n",
        );
        let layout = parse(text).unwrap();
        assert_eq!(
            layout.local_index_dirs(),
            vec![
                PathBuf::from("/data/private").join(LOCAL_INDEX_DIR_NAME),
                PathBuf::from("/data/single-quoted").join(LOCAL_INDEX_DIR_NAME),
                PathBuf::from("C:\\Users\\me\\docs").join(LOCAL_INDEX_DIR_NAME),
            ]
        );
    }

    #[test]
    fn parse_accepts_compact_and_inline_comment_forms() {
        let compact = parse("local_index_roots = [\"/a\", '/b']\n").unwrap();
        assert_eq!(
            compact.local_index_dirs(),
            vec![
                PathBuf::from("/a").join(LOCAL_INDEX_DIR_NAME),
                PathBuf::from("/b").join(LOCAL_INDEX_DIR_NAME),
            ]
        );
        // A line break and a comment right after `[` are native TOML; the
        // old hand-rolled reader needed a hang-prone loop to skip them.
        let commented = parse(
            "local_index_roots = [ # the first root follows\n  \"/one\",\n  \"/two\",\n]\n",
        )
        .unwrap();
        assert_eq!(commented.local_index_roots.len(), 2);
    }

    #[test]
    fn missing_key_is_the_empty_single_library_default() {
        assert_eq!(parse("scan_interval = \"30s\"\n").unwrap(), Layout::default());
        assert_eq!(parse("").unwrap().local_index_dirs(), Vec::<PathBuf>::new());
    }

    #[test]
    fn malformed_or_wrong_typed_config_is_an_error() {
        assert!(parse("local_index_roots = [\"/a\"\n").is_err());
        assert!(parse("local_index_roots = 7\n").is_err());
        assert!(parse("local_index_roots = [\"/a\", 7]\n").is_err());
    }

    #[test]
    fn local_index_dir_keeps_the_configured_root_spelling() {
        let root = Path::new("/data/private");
        assert_eq!(local_index_dir(root), root.join(".rstxt-index"));
        assert_eq!(LOCAL_INDEX_DIR_NAME, ".rstxt-index");
    }

    // ---- boundary: 3 inputs x 2 policies, pairing, zero writes ----

    #[test]
    fn read_success_pairs_roots_and_dirs_under_both_policies() {
        let dir = temp_dir("read-success");
        let path = dir.join("config.toml");
        std::fs::write(&path, "local_index_roots = [\"/data/a\", \"/data/b\"]\n").unwrap();

        for policy in [ReadPolicy::Lenient, ReadPolicy::Strict] {
            let layout = Layout::read(&path, policy).unwrap();
            let dirs = layout.local_index_dirs();
            assert_eq!(layout.local_index_roots.len(), 2, "policy {policy:?}");
            assert_eq!(dirs.len(), layout.local_index_roots.len());
            for (root, index_dir) in layout.local_index_roots.iter().zip(&dirs) {
                assert_eq!(index_dir, &local_index_dir(root), "pairing under {policy:?}");
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_parse_failure_degrades_lenient_and_errors_strict() {
        let dir = temp_dir("read-parse-failure");
        let path = dir.join("config.toml");
        std::fs::write(&path, "local_index_roots = [\"/unterminated\"\n").unwrap();
        let before = snapshot(&dir);

        assert_eq!(
            Layout::read(&path, ReadPolicy::Lenient).unwrap(),
            Layout::default(),
            "lenient swallows a malformed document"
        );
        assert!(matches!(
            Layout::read(&path, ReadPolicy::Strict),
            Err(ReadError::Parse(_))
        ));
        assert_eq!(snapshot(&dir), before, "reading must not create or rewrite files");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_failure_degrades_lenient_and_errors_strict() {
        let dir = temp_dir("read-io-failure");
        let path = dir.join("config.toml"); // never created
        let before = snapshot(&dir);

        assert_eq!(
            Layout::read(&path, ReadPolicy::Lenient).unwrap(),
            Layout::default(),
            "lenient swallows a missing/unreadable file"
        );
        assert!(matches!(
            Layout::read(&path, ReadPolicy::Strict),
            Err(ReadError::Io(_))
        ));
        assert!(!path.exists(), "a failed read must never create the config");
        assert_eq!(snapshot(&dir), before);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn from_roots_pairs_roots_and_dirs_without_io() {
        let roots = vec![PathBuf::from("/r/one"), PathBuf::from("C:\\r\\two")];
        let layout = Layout::from_roots(&roots);

        assert_eq!(layout.local_index_roots, roots);
        let dirs = layout.local_index_dirs();
        assert_eq!(dirs.len(), layout.local_index_roots.len());
        for (root, index_dir) in layout.local_index_roots.iter().zip(&dirs) {
            assert_eq!(index_dir, &local_index_dir(root));
        }
    }
}
