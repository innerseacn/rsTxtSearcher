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
