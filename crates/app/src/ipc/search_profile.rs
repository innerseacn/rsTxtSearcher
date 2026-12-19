use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use rstxt_core::search::SearchTimings;

static ENABLED: AtomicBool = AtomicBool::new(false);
static INIT: OnceLock<()> = OnceLock::new();

fn env_enabled(value: Option<&str>) -> bool {
    value.is_some_and(|v| v != "0")
}

pub(crate) fn enabled() -> bool {
    INIT.get_or_init(|| {
        let raw = std::env::var("RSTXT_SEARCH_PROFILE").ok();
        ENABLED.store(env_enabled(raw.as_deref()), Ordering::Relaxed);
    });
    ENABLED.load(Ordering::Relaxed)
}

fn log_path_at(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join("search-profile.log")
}

fn default_log_path() -> PathBuf {
    log_path_at(&rstxt_core::paths::data_dir())
}

fn run_id() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

pub(crate) struct ProfileRow<'a> {
    pub(crate) query_len: usize,
    pub(crate) mode: &'a str,
    pub(crate) library_count: usize,
    pub(crate) hits: usize,
    pub(crate) total: usize,
    pub(crate) wall_ms: u64,
    pub(crate) timings: &'a SearchTimings,
    // #295: four extra segments appended at the end of the existing line.
    // #290 tokens above keep their names, order and meaning unchanged.
    pub(crate) reload_us: u64,
    pub(crate) opts_us: u64,
    pub(crate) hits_us: u64,
    pub(crate) serde_us: u64,
}

pub(crate) fn write(row: ProfileRow<'_>) {
    write_to(&default_log_path(), &row);
}

/// Same format with an injected log path so tests never touch the real data dir.
fn write_to(log: &Path, row: &ProfileRow) {
    let Some(parent) = log.parent() else { return; };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log) else {
        return;
    };
    let mut line = format!(
        "run={} ver={} os={} q_len={} mode={} libs={} hits={} total={} wall_ms={} merge_us={}",
        run_id(),
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        row.query_len,
        row.mode,
        row.library_count,
        row.hits,
        row.total,
        row.wall_ms,
        row.timings.merge.as_micros(),
    );
    for (i, lib) in row.timings.libraries.iter().enumerate() {
        line.push_str(&format!(
            " | lib{}={}us:parse={}us,recall_rank={}us,collect={}us",
            i,
            lib.total.as_micros(),
            lib.phases.parse.as_micros(),
            lib.phases.recall_rank.as_micros(),
            lib.phases.collect.as_micros(),
        ));
    }
    // #295: append-only — existing tokens (and the per-library segments)
    // stay byte-identical; any old parser keeps working.
    line.push_str(&format!(
        " | reload_us={} opts_us={} hits_us={} serde_us={}",
        row.reload_us, row.opts_us, row.hits_us, row.serde_us,
    ));
    let _ = writeln!(file, "{}", line);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstxt_core::search::{LibraryTiming, PhaseTimings};
    use std::time::Duration;

    #[test]
    fn log_path_lands_under_data_dir_logs() {
        let dir = std::env::temp_dir().join("rstxt-search-profile-path-test");
        assert_eq!(
            log_path_at(&dir),
            dir.join("logs").join("search-profile.log")
        );
    }

    #[test]
    fn env_gate_only_none_and_zero_are_off() {
        assert!(!env_enabled(None));
        assert!(!env_enabled(Some("0")));
        assert!(env_enabled(Some("")));
        assert!(env_enabled(Some("1")));
    }

    #[test]
    fn sample_times_write_every_stage_token() {
        let dir = std::env::temp_dir().join(format!("rstxt-search-profile-test-{}", run_id()));
        let log = dir.join("logs").join("search-profile.log");
        let timings = SearchTimings {
            libraries: vec![LibraryTiming {
                total: Duration::from_millis(12),
                phases: PhaseTimings {
                    parse: Duration::from_micros(100),
                    recall_rank: Duration::from_millis(8),
                    collect: Duration::from_millis(3),
                },
            }],
            merge: Duration::from_micros(250),
        };
        write_to(
            &log,
            &ProfileRow {
                query_len: 4,
                mode: "precise",
                library_count: 2,
                hits: 20,
                total: 30,
                wall_ms: 15,
                timings: &timings,
                reload_us: 120,
                opts_us: 30,
                hits_us: 45,
                serde_us: 80,
            },
        );
        let text = std::fs::read_to_string(&log).unwrap();
        for token in [
            "run=", "ver=", "os=", "q_len=4", "mode=precise", "libs=2",
            "hits=20", "total=30", "wall_ms=15", "merge_us=250",
            "lib0=", "parse=100us", "recall_rank=8000us", "collect=3000us",
            "reload_us=120", "opts_us=30", "hits_us=45", "serde_us=80",
        ] {
            assert!(text.contains(token), "missing token: {}", token);
        }
        // #295: append-only — the four new tokens are the line tail, and
        // the #290 prefix (run= … libN=…) keeps its exact order.
        let tail = " | reload_us=120 opts_us=30 hits_us=45 serde_us=80";
        assert!(
            text.trim_end().ends_with(tail),
            "new tokens must be the line tail: {}",
            text
        );
        let prefix = &text[..text.find(" | reload_us=").unwrap()];
        assert!(
            prefix.starts_with("run=") && prefix.contains("lib0="),
            "#290 prefix changed: {}",
            prefix
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
