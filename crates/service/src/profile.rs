//! #264 / #277 scan-stage telemetry.
//!
//! Zero new dependencies: a plain `Instant` accumulator per pipeline stage,
//! with a bounded slowest-10 list per stage and a per-category breakdown of
//! `extract`. Sampling is opt-in through the `RSTXT_PROFILE` environment
//! variable (present and not `"0"`), read once per process; when it is off,
//! **no** `Instant::now()` call and no allocation happens in the scan path.
//!
//! One line is appended to `<data dir>/logs/scan-profile.log` per completed
//! (or cancelled) scan. This is a diagnostic artifact, not a UI progress
//! channel — see GLOSSARY.md 「阶段耗时」.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TOP_N: usize = 10;

static ENABLED: AtomicBool = AtomicBool::new(false);
static INIT: OnceLock<()> = OnceLock::new();
/// Monotonic millisecond clock for run ids: two passes finishing within the
/// same millisecond of the same process must still get distinct ids.
static LAST_RUN_MS: AtomicU64 = AtomicU64::new(0);

/// Pure gate: `RSTXT_PROFILE` present and not exactly `"0"` enables profiling.
/// An empty value still enables (shell templates commonly emit `KEY=`).
fn env_enabled(value: Option<&str>) -> bool {
    value.is_some_and(|v| v != "0")
}

/// Read once per process. The scan path calls this via [`ScanProfile::new`],
/// never per file — a mid-scan env change cannot split one run into two口径.
pub(crate) fn enabled() -> bool {
    INIT.get_or_init(|| {
        let raw = std::env::var("RSTXT_PROFILE").ok();
        ENABLED.store(env_enabled(raw.as_deref()), Ordering::Relaxed);
    });
    ENABLED.load(Ordering::Relaxed)
}

/// The seven core stages of one scan pass plus the two #282 commit sub-stages (真实顺序见 scanner.rs:676-688).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Stage {
    Walk,
    Admit,
    Extract,
    Index,
    Registry,
    Commit,
    /// #282: time inside `commit_timed` around `indexer.commit()`.
    CommitTantivy,
    /// #282: time inside `commit_timed` around `registry.commit_batch()`.
    CommitSqlite,
    Emit,
}

impl Stage {
    fn as_str(self) -> &'static str {
        match self {
            Stage::Walk => "walk",
            Stage::Admit => "admit",
            Stage::Extract => "extract",
            Stage::Index => "index",
            Stage::Registry => "registry",
            Stage::Commit => "commit",
            Stage::CommitTantivy => "commit_tantivy",
            Stage::CommitSqlite => "commit_sqlite",
            Stage::Emit => "emit",
        }
    }
}

#[derive(Debug, Default)]
struct StageStat {
    total: Duration,
    count: u64,
    /// Sorted by duration descending, capped at [`TOP_N`].
    slowest: Vec<(Duration, PathBuf)>,
}

impl StageStat {
    fn record(&mut self, d: Duration, path: &Path) {
        self.total += d;
        self.count += 1;
        let at = match self.slowest.iter().position(|(prev, _)| d > *prev) {
            Some(at) => at,
            None if self.slowest.len() < TOP_N => self.slowest.len(),
            None => return,
        };
        self.slowest.insert(at, (d, path.to_path_buf()));
        if self.slowest.len() > TOP_N {
            self.slowest.pop();
        }
    }

    fn render(&self, label: &str, out: &mut String) {
        let top = self
            .slowest
            .iter()
            .map(|(d, p)| format!("{:?}={}us", p, d.as_micros()))
            .collect::<Vec<_>>()
            .join(",");
        let _ = write!(
            out,
            "{label}:n={},us={},top=[{top}] ",
            self.count,
            self.total.as_micros()
        );
    }
}

/// Per-scanner accumulator. Reset at the start of each `scan_cancellable`
/// pass so one log line always describes exactly one pass.
pub(crate) struct ScanProfile {
    enabled: bool,
    log_path: PathBuf,
    stages: BTreeMap<Stage, StageStat>,
    categories: BTreeMap<&'static str, StageStat>,
}

impl ScanProfile {
    pub(crate) fn new(log_path: PathBuf) -> Self {
        Self::new_at(log_path, enabled())
    }

    pub(crate) fn new_at(log_path: PathBuf, enabled: bool) -> Self {
        ScanProfile {
            enabled,
            log_path,
            stages: BTreeMap::new(),
            categories: BTreeMap::new(),
        }
    }

    /// `None` when disabled — the caller then skips both the `Instant` and the
    /// record call. Kept as `Option<Instant>` so every stage site has one shape.
    pub(crate) fn start(&self, _stage: Stage) -> Option<Instant> {
        if self.enabled {
            Some(Instant::now())
        } else {
            None
        }
    }

    pub(crate) fn record(&mut self, stage: Stage, d: Duration, path: &Path) {
        if !self.enabled {
            return;
        }
        self.stages.entry(stage).or_default().record(d, path);
        if stage == Stage::Extract {
            // `Category` is the single source of truth for parsing and the
            // registry — no second format vocabulary in the telemetry.
            let category = rstxt_core::category::category_for_path(path).as_str();
            self.categories.entry(category).or_default().record(d, path);
        }
    }

    pub(crate) fn reset(&mut self) {
        if self.enabled {
            self.stages.clear();
            self.categories.clear();
        }
    }

    /// Append one line and clear the accumulator. Best-effort: a log failure
    /// never turns into a scan error (same contract as `log_failure`).
    pub(crate) fn finish(&mut self, roots: &[PathBuf], elapsed: Duration, status: &str) {
        if !self.enabled {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let now_ms = now.as_millis() as u64;
        let run_ms = loop {
            let prev = LAST_RUN_MS.load(Ordering::Relaxed);
            let next = now_ms.max(prev.saturating_add(1));
            if LAST_RUN_MS
                .compare_exchange_weak(prev, next, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                break next;
            }
        };
        let run_id = format!("{run_ms}-{}", std::process::id());
        let mut line = format!(
            "run={run_id} version={} platform={}-{:?} roots={:?} status={status} elapsed_us={} ",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            roots,
            elapsed.as_micros()
        );
        for (stage, stat) in &self.stages {
            stat.render(stage.as_str(), &mut line);
        }
        for (category, stat) in &self.categories {
            stat.render(&format!("extract[{category}]"), &mut line);
        }
        if let Some(parent) = self.log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
        {
            let _ = writeln!(file, "{}", line.trim_end());
        }
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_gate_is_present_and_not_zero() {
        assert!(!env_enabled(None));
        assert!(!env_enabled(Some("0")));
        assert!(env_enabled(Some("")), "empty value still enables");
        assert!(env_enabled(Some("1")));
        assert!(env_enabled(Some("false")), "only the literal 0 disables");
    }

    #[test]
    fn disabled_profile_never_starts_a_clock_or_writes_a_log() {
        let dir = std::env::temp_dir().join(format!("rstxt-profile-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log = dir.join("logs").join("scan-profile.log");
        let mut profile = ScanProfile::new_at(log.clone(), false);

        assert!(profile.start(Stage::Extract).is_none());
        profile.record(Stage::Extract, Duration::from_secs(30), Path::new("a.txt"));
        profile.finish(&[], Duration::from_secs(1), "complete");

        assert!(!log.exists(), "no log file when the gate is off");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn slowest_list_is_sorted_and_capped_at_ten() {
        let mut stat = StageStat::default();
        for i in 0..15 {
            stat.record(Duration::from_micros(i), Path::new(&format!("f{i}.txt")));
        }
        assert_eq!(stat.count, 15);
        assert_eq!(stat.total, Duration::from_micros(105));
        assert_eq!(stat.slowest.len(), TOP_N);
        assert_eq!(stat.slowest[0].0, Duration::from_micros(14));
        assert_eq!(stat.slowest[TOP_N - 1].0, Duration::from_micros(5));
        assert!(stat.slowest.windows(2).all(|w| w[0].0 >= w[1].0));
    }

    #[test]
    fn finish_appends_metadata_stages_and_category_breakdown() {
        let dir = std::env::temp_dir().join(format!("rstxt-profile-on-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log = dir.join("logs").join("scan-profile.log");
        let roots = vec![PathBuf::from("/corpus/文档")];
        let mut profile = ScanProfile::new_at(log.clone(), true);

        profile.record(Stage::Walk, Duration::from_micros(100), Path::new("/corpus/文档"));
        profile.record(Stage::Extract, Duration::from_micros(9), Path::new("/corpus/文档/a.txt"));
        profile.record(Stage::Extract, Duration::from_micros(7), Path::new("/corpus/文档/b.rs"));
        profile.record(Stage::Commit, Duration::from_micros(3), Path::new("<commit>"));
        profile.record(Stage::CommitTantivy, Duration::from_micros(2), Path::new("<commit-tantivy>"));
        profile.record(Stage::CommitSqlite, Duration::from_micros(1), Path::new("<commit-sqlite>"));
        profile.finish(&roots, Duration::from_millis(1), "complete");
        // A new pass starts with an empty accumulator; the second line must
        // carry only the samples recorded after the first finish.
        profile.record(Stage::Walk, Duration::from_micros(50), Path::new("/corpus/文档"));
        profile.record(Stage::Extract, Duration::from_micros(4), Path::new("/corpus/文档/a.txt"));
        profile.record(Stage::Commit, Duration::from_micros(2), Path::new("<commit>"));
        profile.finish(&roots, Duration::from_millis(2), "cancelled");

        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "one line per pass, accumulator reset");
        let first = lines[0];
        assert!(first.contains("run="), "{first}");
        assert!(first.contains("version="), "{first}");
        assert!(first.contains("platform="), "{first}");
        assert!(first.contains("/corpus/文档"), "roots kept verbatim: {first}");
        assert!(first.contains("walk:n=1,"), "{first}");
        assert!(first.contains("extract:n=2,"), "{first}");
        assert!(first.contains("extract[text]:n=1,"), "{first}");
        assert!(first.contains("extract[code]:n=1,"), "{first}");
        assert!(first.contains("commit:n=1,"), "{first}");
        assert!(first.contains("commit_tantivy:n=1,us=2,"), "{first}");
        assert!(first.contains("commit_sqlite:n=1,us=1,"), "{first}");
        let us_of = |line: &str, key: &str| -> u64 {
            let part = line.split_whitespace().find(|t| t.starts_with(key)).unwrap();
            part.split(",us=").nth(1).unwrap().split(',').next().unwrap().parse().unwrap()
        };
        assert!(
            us_of(first, "commit_tantivy:n=") + us_of(first, "commit_sqlite:n=")
                <= us_of(first, "commit:n="),
            "sub-stages must not exceed the commit total"
        );
        assert!(first.contains("status=complete"));
        for line in &lines {
            assert!(line.contains("run="), "{line}");
            assert!(line.contains("platform="), "{line}");
            assert!(line.contains("/corpus/文档"), "roots kept verbatim: {line}");
            assert!(line.contains("walk:n=1,"), "{line}");
            assert!(line.contains("commit:n=1,"), "{line}");
        }
        assert!(lines[1].contains("status=cancelled"));
        assert_ne!(
            lines[0].split_whitespace().next(),
            lines[1].split_whitespace().next(),
            "each pass gets its own run id"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
