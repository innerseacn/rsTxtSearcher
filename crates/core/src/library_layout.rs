//! In-place (local) library layout — the single read-only derivation seam
//! (decision #226 A, exec #231).
//!
//! This module owns the two things that used to be spelled out twice: the
//! in-place index directory name ([`LOCAL_INDEX_DIR_NAME`]) and the derivation
//! `<root>/.rstxt-index` ([`local_index_dir`]). The service re-exports both so
//! scanner / service call sites keep using `config::LOCAL_INDEX_DIR_NAME`;
//! the agent reads the same derivation here without depending on the service.
//!
//! [`parse`] is pure (zero I/O): it projects only `local_index_roots` out of a
//! `config.toml` text slice and deliberately ignores every other key, so the
//! full service `Config` and this minimal projection can read the same file.
//! Callers own the I/O and the error policy: the service keeps its full
//! `Config` and bubbles malformed input up as `Err`; the agent's `DataPaths`
//! adapter reads the file and degrades to "no local indexes". No validation
//! lives here — `Config::validate` remains the only configuration gate.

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

impl Layout {
    /// The in-place index data dirs, in configured order.
    pub fn local_index_dirs(&self) -> Vec<PathBuf> {
        self.local_index_roots.iter().map(|r| local_index_dir(r)).collect()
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
/// A missing key yields an empty layout (the single-library default). A
/// malformed document or a wrong-typed field is returned as `Err` — each
/// caller records its own policy for that case; there is no silent fallback
/// and no second validation gate here.
pub fn parse(text: &str) -> Result<Layout, ParseError> {
    let minimal: MinimalConfig = toml::from_str(text)?;
    Ok(Layout {
        local_index_roots: minimal.local_index_roots,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
