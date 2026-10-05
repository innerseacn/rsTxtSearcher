//! #67 — backend half of the 4-step time filter (全部 / 今天 / 昨天 / 近 60 天).
//!
//! The UI computes the preset bounds and ships them down as
//! `time_from`/`time_to` (unix seconds); the backend's whole job is to treat
//! them as an **inclusive** mtime range over raw unix seconds — with **no**
//! timezone math of its own. If the backend ever re-anchored the window to UTC
//! (or made the bounds exclusive) the "按本地时区切日界" behaviour the user sees
//! would silently drift, and only a hand test would notice.
//!
//! So the day boundary in these tests is computed the way the UI computes it —
//! local-timezone midnight via `jiff` — and the assertions pin (a) the boundary
//! really is *local* midnight (proved with a fixed non-UTC zone, so the test is
//! meaningful on a UTC CI box too) and (b) the backend honours both ends of the
//! resulting window exactly.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use jiff::{civil::Date, civil::Time, tz::TimeZone, Span, Timestamp, Zoned};
use rstxt_core::category::category_for_path;
use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileRecord, FileStatus};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search, SearchOptions};
use tantivy::Index;

/// Query word shared by every fixture doc — only the mtime differs between them.
const WORD: &str = "timefilterprobe";
/// Far-future stamp for the "全部" preset (no upper bound) case.
const FUTURE: i64 = 4_000_000_000;

fn temp_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("rstxt-timefilter-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

/// Unix seconds of local-timezone midnight of the calendar day `offset_days`
/// from today (0 = today, -1 = yesterday) — the anchor the UI uses for the
/// 今天/昨天 presets. Mirrors `startOfLocalDay` in frontend/src/state.ts.
fn local_midnight_in(tz: TimeZone, offset_days: i64) -> i64 {
    let now = Zoned::now();
    let day: Date = now
        .date()
        .checked_add(Span::new().days(offset_days))
        .expect("date arithmetic");
    day.to_datetime(Time::midnight())
        .to_zoned(tz)
        .expect("local midnight resolves")
        .timestamp()
        .as_second()
}

fn local_midnight(offset_days: i64) -> i64 {
    local_midnight_in(TimeZone::system(), offset_days)
}

fn now_unix() -> i64 {
    Timestamp::now().as_second()
}

/// One in-ram index over docs with pinned mtimes; returns paths of the hits for
/// `query` under `opts`.
fn hits_for(tag: &str, docs: &[(&str, i64)], opts: &SearchOptions) -> BTreeSet<String> {
    let root = temp_root(tag);
    fs::create_dir_all(root.join("index")).unwrap();
    let index = Index::create_in_dir(root.join("index"), build_schema()).unwrap();
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    for (name, mtime) in docs {
        let path = root.join(name);
        fs::write(&path, format!("{WORD} {name}")).unwrap();
        let rec = FileRecord {
            path: path.to_string_lossy().to_string(),
            ext: "txt".into(),
            category: category_for_path(&path).as_str().to_string(),
            mtime_i64: *mtime,
            size: WORD.len() as i64 + name.len() as i64,
            indexed_at: Some(*mtime),
            status: FileStatus::Indexed,
            fail_detail: None,
        };
        indexer.upsert(&rec, &format!("{WORD} {name}")).unwrap();
    }
    indexer.commit().unwrap();
    reader.reload().unwrap();
    search(&reader, WORD, opts)
        .unwrap()
        .into_iter()
        .map(|h| h.name)
        .collect()
}

fn names(hits: &BTreeSet<String>) -> Vec<&str> {
    hits.iter().map(|s| s.as_str()).collect()
}

fn opts_in_range(from: i64, to: Option<i64>) -> SearchOptions {
    // Same mapping the IPC layer performs: a missing `time_to` becomes an open
    // upper end (today / 近60天 presets), a missing `time_from` an open lower one.
    SearchOptions {
        mtime: Some(from..=to.unwrap_or(i64::MAX)),
        limit: 50,
        ..Default::default()
    }
}

#[test]
fn time_filter_day_boundary_is_local_midnight_not_utc() {
    let tz = TimeZone::get("Asia/Shanghai").expect("bundled tzdb has Asia/Shanghai");
    let shanghai_midnight = local_midnight_in(tz, 0);

    // Proved with a fixed UTC+8 zone so the assertion holds on a UTC CI box:
    // local midnight in UTC+8 is 8h *before* UTC midnight, so the stamp is not a
    // whole day multiple. A UTC-anchored boundary could never produce this.
    assert_eq!(
        shanghai_midnight.rem_euclid(86_400),
        (86_400 - 8 * 3_600) as i64,
        "Asia/Shanghai midnight must be UTC midnight − 8h, i.e. genuinely local"
    );

    // And the same boundary, read back in the zone it was computed for, is
    // exactly 00:00:00 local — whatever zone the machine happens to run in.
    let system_tz = TimeZone::system();
    let boundary = Timestamp::from_second(local_midnight(0))
        .unwrap()
        .to_zoned(system_tz);
    assert_eq!(boundary.hour(), 0, "day boundary = 00:00 local");
    assert_eq!(boundary.minute(), 0);
    assert_eq!(boundary.second(), 0);

    // Yesterday's anchor is strictly before today's, and today's is not in the
    // future — the ordering every preset relies on.
    assert!(local_midnight(-1) < local_midnight(0));
    assert!(local_midnight(0) <= now_unix());
}

#[test]
fn time_filter_today_preset_keeps_exactly_the_local_day() {
    let midnight = local_midnight(0);
    let hits = hits_for(
        "today",
        &[
            ("at_midnight.txt", midnight),        // 00:00:00 local — in
            ("one_second_earlier.txt", midnight - 1), // previous day 23:59:59 — out
            ("midday.txt", midnight + 43_200),     // — in
            ("now.txt", now_unix()),               // — in
        ],
        &opts_in_range(midnight, None),
    );
    assert_eq!(
        names(&hits),
        vec!["at_midnight.txt", "midday.txt", "now.txt"],
        "今天 = [local midnight, ∞): the local-midnight second itself is in, \
         one second before it is out"
    );
}

#[test]
fn time_filter_yesterday_preset_is_a_closed_local_day() {
    let today = local_midnight(0);
    let yesterday = local_midnight(-1);
    let hits = hits_for(
        "yesterday",
        &[
            ("day_before_last_second.txt", yesterday - 1), // 前天 23:59:59 — out
            ("yesterday_midnight.txt", yesterday),          // 昨日 00:00:00 — in (lower end)
            ("yesterday_last_second.txt", today - 1),      // 昨日 23:59:59 — in (upper end)
            ("today_midnight.txt", today),                  // 今日 00:00:00 — out
        ],
        &opts_in_range(yesterday, Some(today - 1)),
    );
    assert_eq!(
        names(&hits),
        vec!["yesterday_last_second.txt", "yesterday_midnight.txt"],
        "昨天 = [昨日 00:00, 今日 00:00 − 1s], both ends inclusive — \
         exactly one local day, no more (DST-safe: the span is measured between \
         two local midnights, not a fixed 86400s)"
    );
    // The window is bounded by two local midnights whatever the zone/DST says.
    assert!(
        today > yesterday,
        "local midnights are strictly ordered (a DST day is 23h or 25h, never 0)"
    );
}

#[test]
fn time_filter_60d_preset_is_a_rolling_window_with_open_upper_end() {
    let now = now_unix();
    let day = 86_400;
    let from = now - 60 * day;
    let hits = hits_for(
        "60d",
        &[
            ("one_second_too_old.txt", from - 1), // out
            ("exactly_60d.txt", from),            // in (lower end)
            ("yesterday.txt", now - day),         // in
            ("last_year.txt", now - 365 * day),   // out
            ("future_dated.txt", now + 400 * day), // in — the preset has no upper bound
        ],
        &opts_in_range(from, None),
    );
    assert_eq!(
        names(&hits),
        vec!["exactly_60d.txt", "future_dated.txt", "yesterday.txt"],
        "近 60 天 = (now−60d, ∞): rolling anchor (timezone-free) with an open top"
    );
}

#[test]
fn time_filter_all_preset_applies_no_mtime_bound_at_all() {
    let hits = hits_for(
        "all",
        &[
            ("epoch.txt", 0),
            ("ancient.txt", 946_684_800), // 2000-01-01
            ("now.txt", now_unix()),
            ("far_future.txt", FUTURE),
        ],
        &SearchOptions {
            limit: 50,
            ..Default::default()
        },
    );
    assert_eq!(
        names(&hits),
        vec!["ancient.txt", "epoch.txt", "far_future.txt", "now.txt"],
        "全部 = no mtime filter: epoch-0 and far-future stamps both survive"
    );
}

#[test]
fn time_filter_bounds_are_inclusive_at_both_ends() {
    let from = 1_700_000_000;
    let to = 1_700_086_399;
    let hits = hits_for(
        "inclusive",
        &[
            ("before_start.txt", from - 1),
            ("exactly_start.txt", from),
            ("exactly_end.txt", to),
            ("after_end.txt", to + 1),
        ],
        &opts_in_range(from, Some(to)),
    );
    assert_eq!(
        names(&hits),
        vec!["exactly_end.txt", "exactly_start.txt"],
        "both ends of the shipped window are inclusive (the yesterday preset's \
         00:00:00 and 23:59:59 must not be off by one)"
    );
}