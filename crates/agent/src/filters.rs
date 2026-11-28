//! Result-filter predicates of the read-only agent (票 #228 定案 B).
//!
//! This is the single Rust home of the six-dimension filter semantics shared
//! by the CLI and MCP `search`. The TypeScript side keeps its own predicate in
//! `frontend/src/filters.ts` on purpose: it also implements glob / case /
//! exclusion switches that the agent surface deliberately refuses (see the
//! `deny_unknown_fields` on [`crate::params::Filters`], 票 #145 / #156). The two
//! are two interfaces with a common subset, not two copies of one semantics,
//! so neither is merged into the other nor pushed down into `rstxt-core`.
//!
//! What keeps them aligned is `fixtures/filter/vectors.json`: the golden test
//! below replays it through this exact surface while the frontend suite
//! replays it through the TS predicate. CI runs both sides (`cargo test` and
//! `npm run test:csv`), so a semantics change must go red→green in both.

use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone};

use crate::error::Error;
use crate::model::HitOut;
use crate::params::Filters;

impl Filters {
    /// Reject values the UI could never produce: unknown extension groups,
    /// unknown time presets, malformed custom dates. Checked once per request
    /// so [`Filters::keep`] stays a cheap predicate.
    pub(crate) fn validate(&self) -> Result<(), String> {
        for group in &self.groups {
            let key = normalize_ext(group);
            if !matches!(key.as_str(), "document" | "sheet" | "image" | "other") {
                return Err(format!(
                    "unknown group '{group}' (expected document|sheet|image|other)"
                ));
            }
        }
        match self.time.as_deref() {
            None | Some("") | Some("today") | Some("yesterday") | Some("60d") => {}
            Some(other) => {
                return Err(format!(
                    "unknown time preset '{other}' (expected today|yesterday|60d)"
                ));
            }
        }
        if let Some(value) = self.after.as_deref().filter(|s| !s.trim().is_empty()) {
            parse_day(value).map_err(|e| e.message().to_string())?;
        }
        if let Some(value) = self.before.as_deref().filter(|s| !s.trim().is_empty()) {
            parse_day(value).map_err(|e| e.message().to_string())?;
        }
        Ok(())
    }

    /// Include-only predicate. Dimensions are ANDed; values inside one
    /// dimension are ORed — the same algebra as the UI's result filters.
    pub(crate) fn keep(&self, hit: &HitOut, window: Option<(i64, i64)>) -> bool {
        if let Some(needle) = non_empty(&self.name) {
            if !contains_ci(&hit.name, &needle) {
                return false;
            }
        }
        if let Some(needle) = non_empty(&self.path) {
            if !contains_ci(&hit.path, &needle) {
                return false;
            }
        }
        if !self.groups.is_empty() {
            let matches = self
                .groups
                .iter()
                .any(|group| normalize_ext(group) == hit.ext_group);
            if !matches {
                return false;
            }
        }
        if !self.exts.is_empty() {
            let matches = self
                .exts
                .iter()
                .any(|ext| normalize_ext(ext) == hit.ext);
            if !matches {
                return false;
            }
        }
        if let Some((lo, hi)) = window {
            if hit.mtime < lo || hit.mtime > hi {
                return false;
            }
        }
        if let Some(lo) = self.min_size {
            if hit.size < lo {
                return false;
            }
        }
        if let Some(hi) = self.max_size {
            if hit.size > hi {
                return false;
            }
        }
        true
    }

    /// Validated time window in epoch seconds, evaluated at the injected now.
    /// Production passes Local::now().fixed_offset(); the golden vector test
    /// passes the table's fixed offset, so the same file is reproducible on any
    /// machine and in any timezone.
    ///
    /// The offset stays fixed across the whole computation, which is what makes
    /// the vectors replayable: a DST fold cannot make a midnight ambiguous here.
    /// The table only carries dates inside the offset regime of its now (UTC-4
    /// group = summer, UTC+8 group = no DST); JS resolves an ambiguous local
    /// midnight to the earlier instant (ECMA-262), and a fixed offset maps every
    /// local time exactly once, so both sides land on the same epoch.
    pub(crate) fn time_range_at(&self, now: DateTime<FixedOffset>) -> Option<(i64, i64)> {
        let offset = *now.offset();
        let today = now.date_naive();
        let start_today = local_midnight_at(today, offset);
        let preset = match self.time.as_deref() {
            None | Some("") => None,
            Some("today") => Some((start_today, i64::MAX)),
            Some("yesterday") => {
                let start = today
                    .pred_opt()
                    .map(|day| local_midnight_at(day, offset))
                    .unwrap_or(start_today);
                Some((start, start_today.saturating_sub(1)))
            }
            Some("60d") => Some((now.timestamp().saturating_sub(60 * 86_400), i64::MAX)),
            Some(_) => None,
        };
        let after = self
            .after
            .as_deref()
            .and_then(|s| parse_day(s).ok())
            .map(|day| local_midnight_at(day, offset));
        let before = self.before.as_deref().and_then(|s| parse_day(s).ok());
        let custom = match (after, before) {
            (None, None) => None,
            (Some(start), None) => Some((start, i64::MAX)),
            (None, Some(day)) => {
                let start = local_midnight_at(day, offset);
                Some((start, start.saturating_add(86_399)))
            }
            (Some(start), Some(day)) => {
                let end = local_midnight_at(day, offset);
                Some((start, end.saturating_add(86_399)))
            }
        };
        intersect(preset, custom)
    }
}

fn normalize_ext(raw: &str) -> String {
    raw.trim().trim_start_matches('.').to_ascii_lowercase()
}

fn intersect(a: Option<(i64, i64)>, b: Option<(i64, i64)>) -> Option<(i64, i64)> {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some((al, ah)), Some((bl, bh))) => {
            let lo = al.max(bl);
            let hi = ah.min(bh);
            (lo <= hi).then_some((lo, hi))
        }
    }
}

fn parse_day(value: &str) -> Result<NaiveDate, Error> {
    NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d")
        .map_err(|_| Error::usage(format!("invalid date '{value}' (expected YYYY-MM-DD)")))
}

/// Local midnight of date at offset, in epoch seconds. A fixed offset maps
/// every local time exactly once, so there is no fold to disambiguate; the
/// earlier-instant rule of an ambiguous local midnight is a JS-side property
/// the vector table pins (see time_range_at).
fn local_midnight_at(date: NaiveDate, offset: FixedOffset) -> i64 {
    let naive = date.and_hms_opt(0, 0, 0).expect("midnight is valid");
    offset
        .from_local_datetime(&naive)
        .single()
        .expect("fixed offset maps every local time")
        .timestamp()
}

fn non_empty(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// Shared test fixture: a `HitOut` with the six filter dimensions filled in.
#[cfg(test)]
pub(crate) fn hit(name: &str, path: &str, category: &str, group: &str, mtime: i64, size: i64) -> HitOut {
    HitOut {
        path: path.into(),
        name: name.into(),
        ext: name.rsplit('.').next().unwrap_or("").into(),
        category: category.into(),
        ext_group: group.into(),
        mtime,
        size,
        score: 1.0,
        matched_shards: 1,
        verified: true,
    }
}

/// One fixed instant for every unit test that needs a local clock:
/// 2026-03-05 02:30:00 at UTC+8 (the vector table's Asia/Shanghai now).
#[cfg(test)]
fn fixed_now() -> DateTime<FixedOffset> {
    FixedOffset::east_opt(8 * 3600)
        .expect("valid offset")
        .timestamp_opt(1_772_649_000, 0)
        .single()
        .expect("valid instant")
}

/// Whether two `(lo, hi)` windows overlap at all — used by tests.
#[cfg(test)]
fn overlaps(a: (i64, i64), b: (i64, i64)) -> bool {
    a.0.max(b.0) <= a.1.min(b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_dimension_values_inside_one_dimension() {
        let filters = Filters {
            name: Some("NOTE".into()),
            groups: vec!["document".into(), "sheet".into()],
            ..Filters::default()
        };
        assert!(filters.keep(&hit("notes.md", "/a/notes.md", "text", "document", 1, 10), filters.time_range_at(fixed_now())));
        assert!(filters.keep(&hit("Notes.xlsx", "/a/Notes.xlsx", "sheet", "sheet", 1, 10), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("notes.png", "/a/notes.png", "image", "image", 1, 10), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("other.md", "/a/other.md", "text", "document", 1, 10), filters.time_range_at(fixed_now())));
    }

    #[test]
    fn ext_filter_accepts_dotted_and_uppercase_forms() {
        let filters = Filters {
            exts: vec![".MD".into()],
            ..Filters::default()
        };
        assert!(filters.keep(&hit("a.md", "/a/a.md", "text", "document", 1, 10), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 10), filters.time_range_at(fixed_now())));
    }

    #[test]
    fn size_bounds_are_inclusive_and_anded() {
        let filters = Filters {
            min_size: Some(10),
            max_size: Some(20),
            ..Filters::default()
        };
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 10), filters.time_range_at(fixed_now())));
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 20), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 9), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", 1, 21), filters.time_range_at(fixed_now())));
    }

    #[test]
    fn custom_dates_form_an_inclusive_local_day_window() {
        let filters = Filters {
            after: Some("2026-10-01".into()),
            before: Some("2026-10-01".into()),
            ..Filters::default()
        };
        let (lo, hi) = filters.time_range_at(fixed_now()).unwrap();
        assert_eq!(hi - lo, 86_399);
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", lo, 1), filters.time_range_at(fixed_now())));
        assert!(filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", hi, 1), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", lo - 1, 1), filters.time_range_at(fixed_now())));
        assert!(!filters.keep(&hit("a.txt", "/a/a.txt", "text", "document", hi + 1, 1), filters.time_range_at(fixed_now())));
    }

    #[test]
    fn preset_and_custom_window_intersect() {
        let today = local_midnight_at(fixed_now().date_naive(), *fixed_now().offset());
        let filters = Filters {
            time: Some("today".into()),
            after: Some("2020-01-01".into()),
            ..Filters::default()
        };
        let (lo, hi) = filters.time_range_at(fixed_now()).unwrap();
        assert_eq!(lo, today);
        assert_eq!(hi, i64::MAX);

        let filters = Filters {
            time: Some("yesterday".into()),
            after: Some("2020-01-01".into()),
            before: Some("2020-01-02".into()),
            ..Filters::default()
        };
        assert!(filters.time_range_at(fixed_now()).is_none(), "empty intersection disables the dimension");
    }

    #[test]
    fn filter_validation_rejects_unknown_vocabulary() {
        let filters = Filters {
            groups: vec!["code".into()],
            ..Filters::default()
        };
        assert!(filters.validate().is_err());
        let filters = Filters {
            time: Some("last-week".into()),
            ..Filters::default()
        };
        assert!(filters.validate().is_err());
        let filters = Filters {
            after: Some("10/01/2026".into()),
            ..Filters::default()
        };
        assert!(filters.validate().is_err());
        assert!(Filters::default().validate().is_ok());
    }

    #[test]
    fn window_intersection_helper_is_inclusive() {
        assert!(overlaps((1, 5), (5, 9)));
        assert!(!overlaps((1, 4), (5, 9)));
    }

    // ---- golden filter vectors (票 #156 / 决策 #145 分支 A) ----

    #[derive(serde::Deserialize)]
    struct VectorTable {
        groups: Vec<VectorGroup>,
    }

    #[derive(serde::Deserialize)]
    struct VectorGroup {
        tz: String,
        #[serde(rename = "utcOffsetSeconds")]
        utc_offset_seconds: i32,
        now: i64,
        cases: Vec<VectorCase>,
    }

    #[derive(serde::Deserialize)]
    struct VectorCase {
        id: String,
        filter: serde_json::Value,
        #[serde(default)]
        unsupported_by: Vec<String>,
        expect: VectorExpect,
        rows: Vec<VectorRow>,
    }

    #[derive(serde::Deserialize)]
    struct VectorExpect {
        time: Option<[Option<i64>; 2]>,
        size: Option<[Option<i64>; 2]>,
    }

    #[derive(serde::Deserialize)]
    struct VectorRow {
        mtime: i64,
        size: i64,
        name: String,
        path: String,
        ext: String,
        #[serde(rename = "extGroup")]
        ext_group: String,
        keep: bool,
    }

    fn vector_table() -> VectorTable {
        let raw = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/filter/vectors.json"
        ))
        .expect("fixtures/filter/vectors.json must exist");
        serde_json::from_str(&raw).expect("vector table must parse")
    }

    /// i64::MAX is this side's open end; the table spells it null.
    fn open_end(hi: i64) -> Option<i64> {
        (hi < i64::MAX).then_some(hi)
    }

    /// The same fixtures/filter/vectors.json the frontend suite replays, fed
    /// through the agent's own Filters surface: identical windows, identical
    /// per-row verdicts. Cases the UI alone can express are registered with
    /// unsupported_by=["agent"] and must be *rejected* by this surface — the
    /// divergence is explicit instead of silent (决策 #145 口径 4).
    #[test]
    fn golden_filter_vectors_match_the_agent_surface() {
        let table = vector_table();
        let zones: Vec<&str> = table.groups.iter().map(|g| g.tz.as_str()).collect();
        assert!(zones.contains(&"Asia/Shanghai"), "vectors: {zones:?}");
        assert!(zones.contains(&"America/New_York"), "vectors: {zones:?}");

        let mut checked = 0usize;
        for group in &table.groups {
            let offset = FixedOffset::east_opt(group.utc_offset_seconds)
                .unwrap_or_else(|| panic!("{}: bad utcOffsetSeconds", group.tz));
            let now = DateTime::from_timestamp(group.now, 0)
                .unwrap_or_else(|| panic!("{}: bad now", group.tz))
                .with_timezone(&offset);
            for case in &group.cases {
                let label = format!("{}/{}", group.tz, case.id);
                let parsed: Result<Filters, _> = serde_json::from_value(case.filter.clone());
                if case.unsupported_by.iter().any(|engine| engine == "agent") {
                    assert!(
                        parsed.is_err(),
                        "{label}: UI-only knobs must be rejected, not silently dropped"
                    );
                    assert!(
                        case.filter.as_object().is_some_and(|object| {
                            ["nameGlob", "nameCase", "exclude", "sizePreset"]
                                .iter()
                                .any(|key| object.contains_key(*key))
                        }),
                        "{label}: unsupported_by agent needs a UI-only knob"
                    );
                    continue;
                }
                let filters = parsed.unwrap_or_else(|e| panic!("{label}: {e}"));
                filters.validate().unwrap_or_else(|e| panic!("{label}: {e}"));
                let window = filters.time_range_at(now);
                assert_eq!(
                    window.map(|(lo, hi)| [Some(lo), open_end(hi)]),
                    case.expect.time,
                    "{label}: time window"
                );
                let size = match (filters.min_size, filters.max_size) {
                    (None, None) => None,
                    (lo, hi) => Some([Some(lo.unwrap_or(0)), hi]),
                };
                assert_eq!(size, case.expect.size, "{label}: size window");
                for row in &case.rows {
                    let row_hit = HitOut {
                        path: row.path.clone(),
                        name: row.name.clone(),
                        ext: row.ext.clone(),
                        category: String::new(),
                        ext_group: row.ext_group.clone(),
                        mtime: row.mtime,
                        size: row.size,
                        score: 1.0,
                        matched_shards: 1,
                        verified: true,
                    };
                    assert_eq!(
                        filters.keep(&row_hit, window),
                        row.keep,
                        "{label}: row {}",
                        row.path
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 0, "no agent-runnable vector case");
    }
}
