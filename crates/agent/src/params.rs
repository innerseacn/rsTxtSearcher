//! Shared parameter layer for both entry points (票 #106).
//!
//! The CLI parses argv into these structs; the MCP server deserialises JSON
//! `arguments` into the same structs. One shape, one set of defaults — the two
//! surfaces cannot drift.

use serde::Deserialize;

/// Search modes the index understands. `precise` is literal substring
/// verification, `fuzzy` is n-gram recall (GLOSSARY.md「精准模式」/「模糊模式」).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Precise,
    Fuzzy,
}

impl Mode {
    pub fn parse(value: &str) -> Option<Mode> {
        match value {
            "precise" => Some(Mode::Precise),
            "fuzzy" => Some(Mode::Fuzzy),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Precise => "precise",
            Mode::Fuzzy => "fuzzy",
        }
    }
}

/// Sort keys mirror the UI's clickable columns (`rank` = backend relevance
/// order, i.e. no client sort). `path` is the UI's 「目录」 column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Path,
    Category,
    Mtime,
    Size,
}

impl SortKey {
    pub fn parse(value: &str) -> Option<SortKey> {
        match value {
            "name" => Some(SortKey::Name),
            "path" => Some(SortKey::Path),
            "category" => Some(SortKey::Category),
            "mtime" => Some(SortKey::Mtime),
            "size" => Some(SortKey::Size),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Path => "path",
            SortKey::Category => "category",
            SortKey::Mtime => "mtime",
            SortKey::Size => "size",
        }
    }
}

/// Client-side sort request, applied after the full result set is fetched —
/// exactly the UI's model since #70/#71 (no backend paging/sorting).
#[derive(Debug, Clone, Deserialize)]
pub struct SortSpec {
    pub key: String,
    /// `false` (default) = descending, matching the UI's first click.
    #[serde(default)]
    pub asc: bool,
}

/// The six result-filter dimensions (票 #68 §5 / #73), reduced to their
/// include polars. The UI also offers glob/case/exclude switches; the agent
/// surface deliberately exposes the common subset and documents it.
///
/// `groups` is the **extension group** vocabulary (`document` / `sheet` /
/// `image` / `other`), not the index `category` field — the two must not be
/// mixed (GLOSSARY.md「扩展名分组」).
/// Unknown keys are rejected on purpose (票 #145 / #156): the UI-only knobs —
/// glob, case-sensitivity, exclusion polarity, size presets — must not be
/// silently accepted and dropped, or a caller believes a filter was applied.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filters {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub exts: Vec<String>,
    /// UI time preset: `today` / `yesterday` / `60d`.
    #[serde(default)]
    pub time: Option<String>,
    /// `YYYY-MM-DD`, local midnight, inclusive.
    #[serde(default)]
    pub after: Option<String>,
    /// `YYYY-MM-DD`, local day, inclusive.
    #[serde(default)]
    pub before: Option<String>,
    /// Bytes, inclusive.
    #[serde(default, alias = "minSize")]
    pub min_size: Option<i64>,
    /// Bytes, inclusive.
    #[serde(default, alias = "maxSize")]
    pub max_size: Option<i64>,
}

impl Filters {
    pub fn is_empty(&self) -> bool {
        self.name.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.path.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.groups.is_empty()
            && self.exts.is_empty()
            && self.time.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.after.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.before.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.min_size.is_none()
            && self.max_size.is_none()
    }
}

/// Arguments of the `search` tool / subcommand.
#[derive(Debug, Clone, Deserialize)]
pub struct SearchParams {
    pub query: String,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub sort: Option<SortSpec>,
    #[serde(default)]
    pub filters: Option<Filters>,
}

impl SearchParams {
    pub fn mode(&self) -> Result<Mode, String> {
        match self.mode.as_deref() {
            None | Some("precise") => Ok(Mode::Precise),
            Some("fuzzy") => Ok(Mode::Fuzzy),
            Some(other) => Err(format!(
                "unknown mode '{other}' (expected 'precise' or 'fuzzy')"
            )),
        }
    }

    pub fn limit(&self) -> usize {
        self.limit.unwrap_or(20).clamp(1, 20_000)
    }

    pub fn offset(&self) -> usize {
        self.offset.unwrap_or(0)
    }

    pub fn sort_key(&self) -> Result<Option<(SortKey, bool)>, String> {
        match &self.sort {
            None => Ok(None),
            Some(spec) => SortKey::parse(&spec.key)
                .map(|key| Some((key, spec.asc)))
                .ok_or_else(|| {
                    format!(
                        "unknown sort key '{}' (expected name|path|category|mtime|size)",
                        spec.key
                    )
                }),
        }
    }
}

/// Arguments of the `preview` tool / subcommand.
#[derive(Debug, Clone, Deserialize)]
pub struct PreviewParams {
    pub path: String,
    #[serde(default)]
    pub offset: Option<u64>,
}

/// Arguments of the `failures` tool / subcommand.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FailuresParams {
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    /// When set, include the path drilldown for this 未索引 group
    /// (`parse` | `encrypted` | `archive` | `image` | `other`). The five-group
    /// summary is always included.
    #[serde(default)]
    pub group: Option<String>,
}

impl FailuresParams {
    /// Drilldown window: the UI pages 50 rows at a time (票 #98), and this is
    /// the only row list the command ships.
    pub fn limit(&self) -> usize {
        self.limit.unwrap_or(50).clamp(1, 20_000)
    }

    pub fn offset(&self) -> usize {
        self.offset.unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_and_sort_keys_round_trip() {
        assert_eq!(Mode::parse("precise"), Some(Mode::Precise));
        assert_eq!(Mode::parse("fuzzy"), Some(Mode::Fuzzy));
        assert_eq!(Mode::parse("regex"), None);
        for key in ["name", "path", "category", "mtime", "size"] {
            assert_eq!(SortKey::parse(key).unwrap().as_str(), key);
        }
        assert_eq!(SortKey::parse("rank"), None);
    }

    #[test]
    fn defaults_match_the_ui_fetch_window_and_precise_mode() {
        let params: SearchParams = serde_json::from_str(r#"{"query":"x"}"#).unwrap();
        assert_eq!(params.mode().unwrap(), Mode::Precise);
        assert_eq!(params.limit(), 20);
        assert_eq!(params.offset(), 0);
        assert!(params.sort_key().unwrap().is_none());
    }

    #[test]
    fn sort_and_filters_deserialize_from_mcp_arguments() {
        let params: SearchParams = serde_json::from_str(
            r#"{
                "query": "报告",
                "mode": "fuzzy",
                "limit": 5,
                "offset": 10,
                "sort": {"key": "mtime", "asc": true},
                "filters": {
                    "name": "note",
                    "groups": ["document"],
                    "exts": ["md"],
                    "time": "today",
                    "minSize": 10,
                    "maxSize": 99
                }
            }"#,
        )
        .unwrap();
        assert_eq!(params.mode().unwrap(), Mode::Fuzzy);
        assert_eq!(params.limit(), 5);
        assert_eq!(params.offset(), 10);
        let (key, asc) = params.sort_key().unwrap().unwrap();
        assert_eq!(key, SortKey::Mtime);
        assert!(asc);
        let filters = params.filters.unwrap();
        assert_eq!(filters.groups, vec!["document"]);
        assert_eq!(filters.exts, vec!["md"]);
        assert_eq!(filters.min_size, Some(10));
        assert_eq!(filters.max_size, Some(99));
        assert!(!filters.is_empty());
    }

    #[test]
    fn unknown_mode_is_an_error_not_a_silent_fallback() {
        let params = SearchParams {
            query: "x".into(),
            mode: Some("regex".into()),
            limit: None,
            offset: None,
            sort: None,
            filters: None,
        };
        assert!(params.mode().is_err());

        let params = SearchParams {
            query: "x".into(),
            mode: None,
            limit: None,
            offset: None,
            sort: Some(SortSpec {
                key: "rank".into(),
                asc: false,
            }),
            filters: None,
        };
        assert!(params.sort_key().is_err());
    }

    #[test]
    fn empty_filters_are_detected() {
        assert!(Filters::default().is_empty());
        let f = Filters {
            exts: vec!["md".into()],
            ..Filters::default()
        };
        assert!(!f.is_empty());
    }

    #[test]
    fn filters_reject_ui_only_knobs() {
        for raw in [
            r#"{"name":"x","nameGlob":true}"#,
            r#"{"name":"x","nameCase":true}"#,
            r#"{"name":"x","exclude":["name"]}"#,
            r#"{"sizePreset":"lt1m"}"#,
        ] {
            assert!(
                serde_json::from_str::<Filters>(raw).is_err(),
                "UI-only knob slipped through: {raw}"
            );
        }
        let ok: Filters = serde_json::from_str(
            r#"{"name":"x","time":"today","minSize":1,"after":"2026-01-01"}"#,
        )
        .unwrap();
        assert_eq!(ok.min_size, Some(1));
    }
}
