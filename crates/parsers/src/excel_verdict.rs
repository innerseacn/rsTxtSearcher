//! Shared measurement record and pre-declared verdict rules for the Excel-limit
//! stress harness (#271 / #300 / #303 / #309).
//!
//! This module is the `single source of truth` for the record shape and for
//! the verdict rules. The Python generator and the Windows PowerShell runner
//! are thin adapters: they exchange JSON vectors built from these types, so a
//! field rename is a compile-time error here instead of a silent all-empty
//! verdict. In particular `size_mib` is `derived` from `bytes` by
//! [`tier_from_bytes`]; no adapter hardcodes the 50/100/200 mapping.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

/// MiB tiers the harness generates and the verdict rules are declared against.
pub const TIERS: [u32; 3] = [50, 100, 200];
/// Per-group first round is a cold start and never feeds an aggregate.
pub const COLD_START_ROUND: u32 = 1;
/// Every group (including the 50 MiB baseline) must keep this many rounds.
pub const MIN_ROUNDS: usize = 3;
pub const CHARS_LIMIT: u64 = 20_000_000;
pub const TIME_LIMIT_MS: u64 = 120_000;
pub const CHARS_CAP: u64 = 60_000_000;
pub const TIMEOUT_CAP_SECS: u64 = 300;

/// Workbook family. Serde spelling is the one shared with the generator and
/// the stress tests (`xlsx` / `xls`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SheetKind {
    Xlsx,
    Xls,
}

impl SheetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Xlsx => "xlsx",
            Self::Xls => "xls",
        }
    }
}

/// Which gate first fired during a measurement. `None` is the expected
/// observation while the gates are pre-opened for the stress run; it is `not`
/// evidence that the production gates were not hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gate {
    None,
    Chars,
    Timeout,
    Parse,
    /// The test process failed; the row stays in results.tsv but is excluded
    /// from every aggregate and verdict.
    Failed,
}

/// One stress round. The Rust stress test emits `kind`/`bytes`/`chars`/
/// `elapsed_ms`/`gate`/`path`; the PowerShell adapter adds `round` and
/// `peak_mib` (polled from the test process), both defaulted here so the raw
/// stress line deserializes unchanged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeasurementRecord {
    pub kind: SheetKind,
    pub bytes: u64,
    pub chars: u64,
    pub elapsed_ms: u64,
    pub gate: Gate,
    #[serde(default)]
    pub round: u32,
    #[serde(default)]
    pub peak_mib: f64,
    #[serde(default)]
    pub path: String,
}

impl MeasurementRecord {
    /// The 50/100/200 MiB tier, derived from the one authoritative byte count.
    pub fn size_mib(&self) -> Option<u32> {
        tier_from_bytes(self.bytes)
    }
}

/// A generated sample descriptor, emitted by `generate-excel-stress.py`.
/// Extra diagnostic fields (`rows`, `cells`, `chars_est`) are ignored by serde;
/// only these three names form the shared contract.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SampleRecord {
    pub path: String,
    pub kind: SheetKind,
    pub bytes: u64,
}

impl SampleRecord {
    pub fn size_mib(&self) -> Option<u32> {
        tier_from_bytes(self.bytes)
    }
}

/// JSON vector exchanged with the verdict CLI. Both vectors default empty so
/// synthetic unit tests can pass records only.
#[derive(Debug, Clone, Deserialize)]
pub struct VerdictInput {
    #[serde(default)]
    pub samples: Vec<SampleRecord>,
    #[serde(default)]
    pub records: Vec<MeasurementRecord>,
    #[serde(default = "default_rounds")]
    pub rounds: u32,
}

fn default_rounds() -> u32 {
    4
}

/// Map a byte count to the nearest declared tier within a 5 MiB / 5% tolerance.
/// This is the only place the mapping lives; adapters never repeat the table.
pub fn tier_from_bytes(bytes: u64) -> Option<u32> {
    let mib = bytes as f64 / (1024.0 * 1024.0);
    let tier = TIERS
        .iter()
        .copied()
        .min_by(|a, b| {
            let da = (*a as f64 - mib).abs();
            let db = (*b as f64 - mib).abs();
            da.partial_cmp(&db).expect("tier distances are finite")
        })
        .expect("TIERS is non-empty");
    let tolerance = 5.0_f64.max(tier as f64 * 0.05);
    if (mib - tier as f64).abs() > tolerance {
        None
    } else {
        Some(tier)
    }
}

/// Aggregate for one (kind, tier) group after dropping its cold start and
/// excluding failed / gated / zero-time rows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroupAggregate {
    pub kind: SheetKind,
    pub size_mib: u32,
    pub n: usize,
    pub elapsed_max_ms: u64,
    pub peak_max_mib: f64,
    pub chars_max: u64,
    /// Observational only: a gate hit never disqualifies a measurement, since
    /// the three gates are pre-opened during the stress run.
    pub gate_hit: bool,
}

impl GroupAggregate {
    fn qualifies(&self, peak_multiplier: f64, baseline_peak: f64) -> bool {
        self.n >= MIN_ROUNDS
            && self.chars_max <= CHARS_LIMIT
            && self.elapsed_max_ms <= TIME_LIMIT_MS
            && baseline_peak > 0.0
            && self.peak_max_mib <= peak_multiplier * baseline_peak
    }
}

/// Mechanical result of applying the pre-declared rules to a JSON vector.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Verdict {
    pub file: String,
    pub chars: String,
    pub timeout: String,
    pub data_complete: bool,
    pub base_peak_mib: f64,
    pub max_chars: u64,
    pub max_ms: u64,
    pub aggregates: Vec<GroupAggregate>,
    /// Records whose byte count could not be mapped to a tier; never judged.
    pub skipped_records: usize,
    /// Complete summary.txt body (UTF-8, no BOM is the CLI's job).
    pub summary: String,
    /// Complete results.tsv body, including the header row.
    pub tsv: String,
}

type GroupKey = (SheetKind, u32);

fn group_key(rec: &MeasurementRecord) -> Option<GroupKey> {
    Some((rec.kind, rec.size_mib()?))
}

/// Apply the #271/#300 pre-declared rules. Pure: no I/O, no clock, no env —
/// so every branch is unit-testable with synthetic records.
pub fn compute_verdict(records: &[MeasurementRecord], rounds: u32) -> Verdict {
    let mut buckets: BTreeMap<GroupKey, Vec<&MeasurementRecord>> = BTreeMap::new();
    let mut skipped = 0usize;
    for rec in records {
        match group_key(rec) {
            Some(key) => buckets.entry(key).or_default().push(rec),
            None => skipped += 1,
        }
    }

    // Cold start is per GROUP: `round == 1` of every group is dropped. Failed
    // / gated / zero-time rows stay observable but never feed an aggregate.
    let mut aggs: Vec<GroupAggregate> = Vec::new();
    for ((kind, size), rows) in &buckets {
        let measured: Vec<&MeasurementRecord> = rows
            .iter()
            .copied()
            .filter(|r| {
                r.round != COLD_START_ROUND
                    && r.elapsed_ms > 0
                    && r.gate == Gate::None
            })
            .collect();
        if measured.is_empty() {
            continue;
        }
        let gate_hit = rows.iter().any(|r| r.gate != Gate::None);
        aggs.push(GroupAggregate {
            kind: *kind,
            size_mib: *size,
            n: measured.len(),
            elapsed_max_ms: measured.iter().map(|r| r.elapsed_ms).max().unwrap_or(0),
            peak_max_mib: measured
                .iter()
                .map(|r| r.peak_mib)
                .fold(0.0_f64, f64::max),
            chars_max: measured.iter().map(|r| r.chars).max().unwrap_or(0),
            gate_hit,
        });
    }

    let get = |kind: SheetKind, size: u32| -> Option<&GroupAggregate> {
        aggs.iter().find(|a| a.kind == kind && a.size_mib == size)
    };

    let base_peak = aggs
        .iter()
        .filter(|a| a.size_mib == 50)
        .map(|a| a.peak_max_mib)
        .fold(0.0_f64, f64::max);
    let max_chars = aggs.iter().map(|a| a.chars_max).max().unwrap_or(0);
    let max_ms = aggs.iter().map(|a| a.elapsed_max_ms).max().unwrap_or(0);

    let mut missing_base: Vec<String> = Vec::new();
    let mut missing_tier: Vec<String> = Vec::new();
    let mut insufficient: Vec<String> = Vec::new();
    for kind in [SheetKind::Xlsx, SheetKind::Xls] {
        match get(kind, 50) {
            None => missing_base.push(format!("{}/50MiB", kind.as_str())),
            Some(a) if a.n < MIN_ROUNDS => insufficient.push(format!(
                "{}/50MiB 保留 {} 轮",
                kind.as_str(),
                a.n
            )),
            Some(_) => {}
        }
        for size in [100, 200] {
            match get(kind, size) {
                None => missing_tier.push(format!("{}/{}MiB", kind.as_str(), size)),
                Some(a) if a.n < MIN_ROUNDS => insufficient.push(format!(
                    "{}/{}MiB 保留 {} 轮",
                    kind.as_str(),
                    size,
                    a.n
                )),
                Some(_) => {}
            }
        }
    }

    let mut fail100 = false;
    let mut fail200 = false;
    for kind in [SheetKind::Xlsx, SheetKind::Xls] {
        let (a100, a200) = match (get(kind, 100), get(kind, 200)) {
            (Some(a), Some(b)) => (a, b),
            _ => continue,
        };
        if a100.n < MIN_ROUNDS || a200.n < MIN_ROUNDS {
            continue;
        }
        if !a100.qualifies(2.0, base_peak) {
            fail100 = true;
        }
        if !a200.qualifies(3.0, base_peak) {
            fail200 = true;
        }
    }

    let file = if base_peak <= 0.0 || !missing_base.is_empty() {
        if missing_base.is_empty() {
            "未出（缺基线）".to_string()
        } else {
            format!("未出（缺基线：{}）", missing_base.join("；"))
        }
    } else if !missing_tier.is_empty() {
        format!(
            "未出（缺 100/200 MiB 档位数据：{}）",
            missing_tier.join("；")
        )
    } else if !insufficient.is_empty() {
        format!("未出（轮数不足：{}）", insufficient.join("；"))
    } else if fail100 {
        "50 MiB（负结果：100 MiB 档达标条件未满足）".to_string()
    } else if fail200 {
        "100 MiB（200 MiB 档达标条件未满足）".to_string()
    } else {
        "200 MiB".to_string()
    };

    let data_complete = base_peak > 0.0
        && missing_base.is_empty()
        && missing_tier.is_empty()
        && insufficient.is_empty();
    let chars = if !data_complete {
        "未出（缺数据 / 轮数不足）".to_string()
    } else if max_chars > CHARS_LIMIT {
        let proposed = (max_chars as f64 * 1.5).round() as u64;
        proposed.min(CHARS_CAP).to_string()
    } else {
        CHARS_LIMIT.to_string()
    };
    let timeout = if !data_complete {
        "未出（缺数据 / 轮数不足）".to_string()
    } else if max_ms / 1000 > TIME_LIMIT_MS / 1000 {
        let proposed = ((max_ms as f64 / 1000.0) * 1.5).round() as u64;
        proposed.min(TIMEOUT_CAP_SECS).to_string()
    } else {
        (TIME_LIMIT_MS / 1000).to_string()
    };

    let summary = build_summary(
        rounds,
        &aggs,
        &file,
        &chars,
        &timeout,
        data_complete,
        base_peak,
        max_chars,
        max_ms,
        skipped,
    );
    let tsv = build_tsv(records);

    Verdict {
        file,
        chars,
        timeout,
        data_complete,
        base_peak_mib: base_peak,
        max_chars,
        max_ms,
        aggregates: aggs,
        skipped_records: skipped,
        summary,
        tsv,
    }
}

fn push_line(out: &mut String, line: impl AsRef<str>) {
    out.push_str(line.as_ref());
    out.push('\n');
}

#[allow(clippy::too_many_arguments)]
fn build_summary(
    rounds: u32,
    aggs: &[GroupAggregate],
    file: &str,
    chars: &str,
    timeout: &str,
    data_complete: bool,
    base_peak: f64,
    max_chars: u64,
    max_ms: u64,
    skipped: usize,
) -> String {
    let mut s = String::new();
    push_line(
        &mut s,
        "# Excel 上限压测汇总 (#271/#300) — PROPOSED，待 agent 读本文件确认",
    );
    push_line(&mut s, "");
    push_line(
        &mut s,
        "平台: Windows 11 原生 release (MSVC, target\\release\\deps\\rstxt_parsers-*.exe)",
    );
    push_line(
        &mut s,
        format!("采集: 每组 {rounds} 轮；round 为组内轮次（各组从 1 重新计数），丢弃各组第 1 轮（冷启动）"),
    );
    push_line(&mut s, "gate 预放开 (file=250MiB, chars=2e9, timeout=1800s) 仅为让压测跑完并产出指标，不参与达标判定");
    push_line(
        &mut s,
        "生成: python3 scripts/generate-excel-stress.py --all --dir <OutDir>\\samples",
    );
    push_line(&mut s, "");
    push_line(
        &mut s,
        "kind  size  n  elapsed_max_ms  peak_max_mib  chars_max  gate_hit  note",
    );
    for a in aggs {
        let note = if a.n < MIN_ROUNDS {
            format!("未出（轮数不足，保留 {} 轮）", a.n)
        } else {
            String::new()
        };
        push_line(
            &mut s,
            format!(
                "{}  {}  {}  {}  {:.1}  {}  {}  {}",
                a.kind.as_str(),
                a.size_mib,
                a.n,
                a.elapsed_max_ms,
                a.peak_max_mib,
                a.chars_max,
                a.gate_hit,
                note
            ),
        );
    }
    if skipped > 0 {
        push_line(
            &mut s,
            format!("跳过 {skipped} 条无法归档的记录（bytes 超出 50/100/200 MiB 容差），不参与判决"),
        );
    }
    push_line(&mut s, "");
    push_line(&mut s, format!("PROPOSED file bytes : {file}"));
    push_line(&mut s, format!("PROPOSED chars      : {chars}"));
    push_line(&mut s, format!("PROPOSED timeout(s) : {timeout}"));
    push_line(&mut s, "");
    if data_complete {
        push_line(
            &mut s,
            format!(
                "基线峰值 {base_peak:.1} MiB；chars 实测最大 {max_chars}；耗时实测最大 {max_ms} ms。"
            ),
        );
    } else {
        push_line(&mut s, "数据未齐备（缺档 / 轮数不足 / 缺基线）：不输出基线峰值 / chars / 耗时数值，PROPOSED 三项均为未出。");
    }
    push_line(&mut s, "达标判定（仅按实测值）：100 MiB 需 chars ≤ 20,000,000 且 elapsed ≤ 120,000ms 且 peak ≤ 基线×2；200 MiB 另需 peak ≤ 基线×3。");
    push_line(&mut s, "gate_hit 只是测量期观测列（三闸已预放开，gate=none 是预期），不参与达标判定；轮数不足 / 缺基线 / 缺档位标「未出」，不脑补正/负结果。");
    push_line(&mut s, "");
    push_line(
        &mut s,
        "达标判定明细（chars ≤ 20M / elapsed ≤ 120000ms / peak ≤ 基线×N）：",
    );
    push_line(
        &mut s,
        "50 MiB 基线（2×/3× 阈值来源，同样要求每组 ≥3 轮）：",
    );
    for kind in [SheetKind::Xlsx, SheetKind::Xls] {
        match aggs
            .iter()
            .find(|a| a.kind == kind && a.size_mib == 50)
        {
            None => push_line(
                &mut s,
                format!("{} 50 MiB : 无数据 → 未出（缺基线）", kind.as_str()),
            ),
            Some(a) if a.n < MIN_ROUNDS => push_line(
                &mut s,
                format!(
                    "{} 50 MiB : 保留 {} 轮 (<3) → 未出（轮数不足，基线不可用）",
                    kind.as_str(),
                    a.n
                ),
            ),
            Some(a) => push_line(
                &mut s,
                format!(
                    "{} 50 MiB : 保留 {} 轮，peak_max={:.1} MiB（基线候选）",
                    kind.as_str(),
                    a.n,
                    a.peak_max_mib
                ),
            ),
        }
    }
    for kind in [SheetKind::Xlsx, SheetKind::Xls] {
        for size in [100, 200] {
            let label = format!("{} {} MiB", kind.as_str(), size);
            match aggs.iter().find(|a| a.kind == kind && a.size_mib == size) {
                None => push_line(&mut s, format!("{label} : 无数据 → 未出")),
                Some(a) if a.n < MIN_ROUNDS => push_line(
                    &mut s,
                    format!("{label} : 保留 {} 轮 (<3) → 未出（轮数不足）", a.n),
                ),
                Some(a) => {
                    let mult = if size == 100 { 2.0 } else { 3.0 };
                    let mut reasons: Vec<String> = Vec::new();
                    if a.chars_max > CHARS_LIMIT {
                        reasons.push(format!("chars={}>20M", a.chars_max));
                    }
                    if a.elapsed_max_ms > TIME_LIMIT_MS {
                        reasons.push(format!(
                            "elapsed={}ms>120000ms",
                            a.elapsed_max_ms
                        ));
                    }
                    if base_peak <= 0.0 {
                        reasons.push("peak 未判（缺基线）".to_string());
                    } else if a.peak_max_mib > mult * base_peak {
                        reasons.push(format!(
                            "peak={:.1}>{:.1}MiB",
                            a.peak_max_mib,
                            mult * base_peak
                        ));
                    }
                    if reasons.is_empty() {
                        push_line(
                            &mut s,
                            format!("{label} : 达标（peak ≤ 基线×{}）", size / 50),
                        );
                    } else {
                        push_line(
                            &mut s,
                            format!("{label} : 未达标 - {}", reasons.join("; ")),
                        );
                    }
                }
            }
        }
    }
    push_line(&mut s, "");
    push_line(
        &mut s,
        "本脚本只做机械计算；agent 核对 results.tsv 与本文件后写 docs/benchmarks/excel-limit-271.md。",
    );
    s
}

fn build_tsv(records: &[MeasurementRecord]) -> String {
    let mut s = String::from("round\tkind\tsize_mib\tbytes\telapsed_ms\tpeak_mib\tchars\tgate\n");
    for r in records {
        let size = r
            .size_mib()
            .map(|v| v.to_string())
            .unwrap_or_default();
        let gate = match r.gate {
            Gate::None => "none",
            Gate::Chars => "chars",
            Gate::Timeout => "timeout",
            Gate::Parse => "parse",
            Gate::Failed => "failed",
        };
        let _ = writeln!(
            s,
            "{}\t{}\t{}\t{}\t{}\t{:.1}\t{}\t{}",
            r.round,
            r.kind.as_str(),
            size,
            r.bytes,
            r.elapsed_ms,
            r.peak_mib,
            r.chars,
            gate
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: SheetKind, tier: u32, round: u32, peak: f64, chars: u64, ms: u64, gate: Gate) -> MeasurementRecord {
        let mib = 1024.0 * 1024.0;
        MeasurementRecord {
            kind,
            bytes: (tier as f64 * mib) as u64,
            chars,
            elapsed_ms: ms,
            gate,
            round,
            peak_mib: peak,
            path: String::new(),
        }
    }

    /// 4 rounds per group; the first is a cold start with an absurd 900_000 ms
    /// and 1 TiB peak. If it ever leaks into an aggregate the assertions fail.
    fn full_matrix() -> Vec<MeasurementRecord> {
        let mut v = Vec::new();
        for kind in [SheetKind::Xlsx, SheetKind::Xls] {
            for tier in TIERS {
                for round in 1..=4 {
                    let (peak, chars, ms) = if round == 1 {
                        (1_000_000.0, 1_000_000_000, 900_000)
                    } else {
                        (100.0 * tier as f64, 10_000_000, 1000)
                    };
                    v.push(record(kind, tier, round, peak, chars, ms, Gate::None));
                }
            }
        }
        v
    }

    #[test]
    fn tier_derives_from_bytes_with_tolerance() {
        let mib = 1024.0 * 1024.0;
        assert_eq!(tier_from_bytes((50.0 * mib) as u64), Some(50));
        assert_eq!(tier_from_bytes((201.0 * mib) as u64), Some(200));
        assert_eq!(tier_from_bytes((100.4 * mib) as u64), Some(100));
        assert_eq!(tier_from_bytes((70.0 * mib) as u64), None);
        let rec = record(SheetKind::Xlsx, 100, 2, 1.0, 1, 1, Gate::None);
        assert_eq!(rec.size_mib(), Some(100));
    }

    #[test]
    fn sample_contract_ignores_extra_generator_fields() {
        let json = r#"{"samples":[{"path":"C:\\tmp\\x.xlsx","kind":"xlsx","bytes":52428800,"rows":7,"cells":28,"chars_est":999}],"records":[],"rounds":4}"#;
        let input: VerdictInput = serde_json::from_str(json).expect("shared record shape");
        assert_eq!(input.samples.len(), 1);
        assert_eq!(input.samples[0].kind, SheetKind::Xlsx);
        assert_eq!(SampleRecord::size_mib(&input.samples[0]), Some(50));
        assert_eq!(input.records.len(), 0);
        assert_eq!(input.rounds, 4);
    }

    #[test]
    fn cold_start_is_dropped_per_group() {
        let v = compute_verdict(&full_matrix(), 4);
        assert_eq!(v.aggregates.len(), 6);
        assert!(v.aggregates.iter().all(|a| a.n == MIN_ROUNDS));
        assert!(v.aggregates.iter().all(|a| a.elapsed_max_ms == 1000));
        assert!(!v.summary.contains("900000"));
    }

    #[test]
    fn missing_baseline_is_未出_and_suppresses_numbers() {
        // Only 100/200 MiB groups: no 50 MiB baseline at all.
        let rows: Vec<MeasurementRecord> = [SheetKind::Xlsx, SheetKind::Xls]
            .into_iter()
            .flat_map(|k| {
                [100, 200].into_iter().flat_map(move |t| {
                    (2..=4).map(move |r| record(k, t, r, 100.0, 10, 1000, Gate::None))
                })
            })
            .collect();
        let v = compute_verdict(&rows, 4);
        assert!(v.file.starts_with("未出（缺基线"), "{}", v.file);
        assert!(v.chars.starts_with("未出"), "{}", v.chars);
        assert!(v.timeout.starts_with("未出"), "{}", v.timeout);
        assert!(!v.data_complete);
    }

    #[test]
    fn missing_tier_is_未出() {
        let mut rows: Vec<MeasurementRecord> = Vec::new();
        for kind in [SheetKind::Xlsx, SheetKind::Xls] {
            for tier in [50, 100] {
                for r in 2..=4 {
                    rows.push(record(kind, tier, r, 100.0, 10, 1000, Gate::None));
                }
            }
        }
        let v = compute_verdict(&rows, 4);
        assert!(v.file.contains("缺 100/200 MiB 档位数据"), "{}", v.file);
        assert!(v.chars.starts_with("未出"));
    }

    #[test]
    fn insufficient_rounds_is_未出_even_for_the_baseline() {
        let rows: Vec<MeasurementRecord> = [SheetKind::Xlsx, SheetKind::Xls]
            .into_iter()
            .flat_map(|k| {
                TIERS.into_iter().flat_map(move |t| {
                    (2..=3).map(move |r| record(k, t, r, 100.0, 10, 1000, Gate::None))
                })
            })
            .collect();
        let v = compute_verdict(&rows, 4);
        assert!(v.file.contains("轮数不足"), "{}", v.file);
        assert!(v.chars.starts_with("未出"));
        assert!(v.timeout.starts_with("未出"));
        assert!(!v.data_complete);
    }

    #[test]
    fn failed_and_gated_rows_are_excluded_but_observed() {
        let mut rows = full_matrix();
        for kind in [SheetKind::Xlsx, SheetKind::Xls] {
            for tier in TIERS {
                rows.push(record(kind, tier, 4, 999_999.0, 999_999_999, 999_999, Gate::Failed));
            }
        }
        let v = compute_verdict(&rows, 4);
        assert!(v.aggregates.iter().all(|a| a.n == MIN_ROUNDS));
        assert!(v.aggregates.iter().all(|a| a.gate_hit));
        assert!(v.aggregates.iter().all(|a| a.chars_max <= CHARS_LIMIT));
        assert!(v.tsv.contains("\tfailed\n"));
    }

    #[test]
    fn gate_hit_alone_never_blocks_a_qualifying_verdict() {
        let mut rows = full_matrix();
        // One gated cold-start row keeps gate_hit=true but is dropped anyway.
        rows.push(record(SheetKind::Xlsx, 50, 1, 1.0, 0, 500, Gate::Chars));
        let v = compute_verdict(&rows, 4);
        // The gated row must not turn a measurable matrix into 未出: the verdict
        // stays the numeric-rule result (200 MiB fails the 3x peak rule here).
        assert_eq!(v.file, "100 MiB（200 MiB 档达标条件未满足）");
        assert_eq!(v.chars, CHARS_LIMIT.to_string());
        assert_eq!(v.timeout, "120");
        assert!(v.aggregates.iter().any(|a| a.gate_hit));
    }

    #[test]
    fn known_matrix_yields_predeclared_negative_result() {
        // full_matrix has chars=10M <= 20M and peak linear in tier: 50->500,
        // 100->1000 (=2x), 200->2000 (>3x). 200 must fail the 3x peak rule.
        let v = compute_verdict(&full_matrix(), 4);
        assert!(v.data_complete);
        assert_eq!(v.file, "100 MiB（200 MiB 档达标条件未满足）");
        assert_eq!(v.chars, CHARS_LIMIT.to_string());
        assert_eq!(v.timeout, "120");
    }

    #[test]
    fn unmapable_bytes_are_skipped_not_guessed() {
        let mib = 1024.0 * 1024.0;
        let mut v = MeasurementRecord {
            kind: SheetKind::Xlsx,
            bytes: (80.0 * mib) as u64,
            chars: 1,
            elapsed_ms: 1,
            gate: Gate::None,
            round: 2,
            peak_mib: 1.0,
            path: String::new(),
        };
        assert_eq!(v.size_mib(), None);
        v.bytes = (50.0 * mib) as u64;
        assert_eq!(v.size_mib(), Some(50));
    }

    #[test]
    fn summary_and_tsv_are_utf8_without_bom() {
        let v = compute_verdict(&full_matrix(), 4);
        assert!(v.summary.starts_with("# Excel 上限压测汇总 (#271/#300)"));
        assert!(v.summary.contains("PROPOSED file bytes"));
        assert!(!v.summary.as_bytes().starts_with(&[0xEF, 0xBB, 0xBF]));
        assert!(v.tsv.starts_with("round\tkind\tsize_mib\tbytes"));
        assert!(!v.tsv.as_bytes().starts_with(&[0xEF, 0xBB, 0xBF]));
    }

    #[test]
    fn json_vector_field_contract_is_deserialized() {
        // Extra generator fields are tolerated; a renamed shared field is not.
        let json = r#"{"samples":[{"path":"C:\\tmp\\x.xlsx","kind":"xlsx","bytes":52428800,"rows":2,"cells":8,"chars_est":960}],"records":[{"kind":"xlsx","bytes":52428800,"chars":960,"elapsed_ms":5,"gate":"none","round":2,"peak_mib":1.5}],"rounds":4}"#;
        let input: VerdictInput = serde_json::from_str(json).expect("shared JSON vector");
        assert_eq!(input.samples.len(), 1);
        assert_eq!(input.samples[0].size_mib(), Some(50));
        assert_eq!(input.records.len(), 1);
        assert_eq!(input.records[0].gate, Gate::None);
        assert!(serde_json::from_str::<VerdictInput>(
            r#"{"records":[{"kind":"xlsx","size_mib":50,"chars":1,"elapsed_ms":1,"gate":"none"}]}"#
        )
        .is_err());
    }
}
