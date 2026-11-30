#!/usr/bin/env python3
"""Cheap, bounded RED->GREEN proof for the #242 backend coverage ledger.

No cargo, no index, no network: the guards are pure functions over the real
checklist plus fabricated bench/agent fixtures. The GREEN case must pass; each
RED mutation changes exactly one observable thing and must raise AssertionError
or produce the declared guard error. The full 'python3 scripts/suite/
backend_coverage.py' run then supplies the GREEN evidence against real binaries.

Run: python3 -m unittest discover -s scripts/suite -p 'test_*.py' -v
"""

from __future__ import annotations

import dataclasses
import importlib.util
import json
import sys
import unittest
from pathlib import Path
from unittest import mock

BC_PY = Path(__file__).with_name("backend_coverage.py")
_spec = importlib.util.spec_from_file_location("suite_backend_coverage", BC_PY)
bc = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
sys.modules["suite_backend_coverage"] = bc
_spec.loader.exec_module(bc)


def bench_line(
    locals_: int,
    query: str,
    *,
    docs: int = bc.BENCH_DOCS,
    runs: int = bc.BENCH_RUNS,
    readers: int | None = None,
    total: int | None = None,
    hits: int | None = None,
    lower: bool = False,
    min_ms: int = 1,
    median_ms: int = 2,
    per_run: str | None = None,
) -> str:
    readers = locals_ + 1 if readers is None else readers
    if total is None:
        total = docs * readers if query == "wide" else readers
    if hits is None:
        hits = min(bc.BENCH_HIT_WINDOW, total)
    per_run = per_run if per_run is not None else ", ".join(["1"] * runs)
    return (
        "#220 multilib_bench | platform=linux/x86_64 | mode=precise | docs_per_lib="
        + str(docs)
        + " | locals="
        + str(locals_)
        + " readers="
        + str(readers)
        + " | query="
        + query
        + " | runs="
        + str(runs)
        + " warmup=1 | per_run_ms=["
        + per_run
        + "] | min_ms="
        + str(min_ms)
        + " median_ms="
        + str(median_ms)
        + " | hits="
        + str(hits)
        + " total="
        + str(total)
        + " lower_bound="
        + ("true" if lower else "false")
    )


def bench_stdout(**overrides) -> str:
    lines = []
    for locals_ in (0, 1, 4):
        for query in ("wide", "narrow"):
            lines.append(bench_line(locals_, query, **overrides.get(query + str(locals_), {})))
    return "\n".join(lines)


def degraded_artifacts(**overrides) -> dict:
    artifacts = {
        "exit_code": 0,
        "search_total": 1,
        "search_hits": 1,
        "hit_is_seeded_alpha": True,
        "malformed_config_preserved": True,
        "data_dir_unchanged": True,
        "data_dir_log_absent": True,
        "data_dir_before": "a" * 64,
        "data_dir_after": "a" * 64,
        "config_before_bytes": 38,
    }
    artifacts.update(overrides)
    return artifacts


class MappingGuards(unittest.TestCase):
    def setUp(self) -> None:
        self.checklist = bc.checklist_web.load_checklist(bc.CHECKLIST_PATH)

    def test_real_ledger_is_complete_and_evidence_resolves(self) -> None:
        self.assertEqual(bc.guard_mapping(self.checklist), [])
        self.assertEqual(bc.guard_evidence(), [])
        self.assertFalse(set(bc.IN_SCOPE) & set(bc.OWNED_ELSEWHERE))

    def test_missing_claim_is_red(self) -> None:
        with mock.patch.dict(bc.MAPPING):
            del bc.MAPPING["A.3"]
            errors = bc.guard_mapping(self.checklist)
        self.assertTrue(any("A.3" in e and "no claim" in e for e in errors), errors)

    def test_out_of_scope_claim_is_red(self) -> None:
        with mock.patch.dict(bc.MAPPING, {"E.1": bc.opn(bc.WINDOW, "x")}):
            errors = bc.guard_mapping(self.checklist)
        self.assertTrue(any("E.1" in e and "#244" in e for e in errors), errors)

    def test_unknown_identity_claim_is_red(self) -> None:
        with mock.patch.dict(bc.MAPPING, {"A.99": bc.opn(bc.WINDOW, "x")}):
            errors = bc.guard_mapping(self.checklist)
        self.assertTrue(any("A.99" in e for e in errors), errors)

    def test_retired_direction_is_guarded_both_ways(self) -> None:
        with mock.patch.dict(bc.MAPPING, {"A.2": bc.opn(bc.WINDOW, "x")}):
            errors = bc.guard_mapping(self.checklist)
        self.assertTrue(any("A.2" in e and "not claimed as retired" in e for e in errors), errors)
        with mock.patch.dict(bc.MAPPING, {"A.3": bc.RETIRED_CLAIM}):
            errors = bc.guard_mapping(self.checklist)
        self.assertTrue(any("A.3" in e and "line is live" in e for e in errors), errors)

    def test_claim_shape_rules(self) -> None:
        cases = (
            (bc.Claim(bc.AUTOMATED), "automated without evidence"),
            (bc.Claim(bc.AUTOMATED, (bc.N("preview-tools", "x"),), bc.WINDOW), "must not carry an OPEN reason"),
            (bc.Claim(bc.PARTIAL), "partial without evidence"),
            (bc.Claim(bc.OPEN, (), None, "x"), "open needs a typed reason"),
            (bc.Claim(bc.OPEN, (), bc.WINDOW), "open must say why"),
            (bc.Claim(bc.OPEN, (bc.N("preview-tools", "y"),), bc.WINDOW, "x"), "open must not carry evidence"),
            (bc.Claim(bc.POINTER, (), None, ""), "pointer needs a note"),
            (bc.Claim(bc.PARTIAL, (bc.BENCH,), bc.WINDOW, ""), "what remains manual"),
        )
        for claim, needle in cases:
            with self.subTest(needle=needle):
                errors = bc._claim_errors("X.1", claim)
                self.assertTrue(any(needle in e for e in errors), errors)


class EvidenceGuards(unittest.TestCase):
    def test_bogus_cargo_test_is_red(self) -> None:
        claim = bc.part(
            bc.WINDOW, bc.T("rstxt-core", "sort_pushdown", "no_such_test"), note="x"
        )
        with mock.patch.dict(bc.MAPPING, {"A.1": claim}):
            errors = bc.guard_evidence()
        self.assertTrue(any("no_such_test" in e for e in errors), errors)

    def test_bogus_frontend_case_is_red(self) -> None:
        claim = bc.part(bc.VISUAL, bc.N("preview-tools", "no such case"), note="x")
        with mock.patch.dict(bc.MAPPING, {"AM.1": claim}):
            errors = bc.guard_evidence()
        self.assertTrue(any("no such case" in e for e in errors), errors)

    def test_platform_tag_is_honest(self) -> None:
        windows_only = bc.T(
            "rstxt-core", "lib", "windows_drive_letter_case_and_dot_component_fold"
        )
        self.assertTrue(bc._check_cargo_ref(windows_only), "an untagged windows test must fail")
        tagged = dataclasses.replace(windows_only, platform="windows")
        self.assertEqual(bc._check_cargo_ref(tagged), [])
        file_gated = bc.T(
            "rstxt-service", "symlink_roots", "rescan_of_a_symlinked_root_stays_idempotent"
        )
        self.assertTrue(bc._check_cargo_ref(file_gated), "file-level #![cfg(unix)] must be seen")
        self.assertEqual(bc._check_cargo_ref(dataclasses.replace(file_gated, platform="unix")), [])

    def test_executed_test_must_be_claimed(self) -> None:
        groups = list(bc.CARGO_GROUPS)
        groups[0] = dataclasses.replace(
            groups[0], required=groups[0].required + ("precise_term_matches_content",)
        )
        with mock.patch.object(bc, "CARGO_GROUPS", tuple(groups)):
            errors = bc.guard_evidence()
        self.assertTrue(any("no checklist item claims" in e for e in errors), errors)

    def test_platform_gated_test_cannot_be_required(self) -> None:
        groups = list(bc.CARGO_GROUPS)
        groups[0] = dataclasses.replace(
            groups[0], required=groups[0].required + ("windows_root_matching_is_case_insensitive",)
        )
        with mock.patch.object(bc, "CARGO_GROUPS", tuple(groups)):
            errors = bc.guard_evidence()
        self.assertTrue(any("platform-gated" in e for e in errors), errors)

    def test_every_automated_test_ref_is_executed(self) -> None:
        """automated/executed_here must never be claimed for a TestRef this
        command does not actually run (the V.2/Y.7 self-exclusion regression)."""
        executed = bc._executed_keys()
        offenders = [
            identity + "::" + ref.name
            for identity, claim in bc.MAPPING.items()
            if claim.status == bc.AUTOMATED
            for ref in claim.evidence
            if isinstance(ref, bc.TestRef)
            and (ref.package, ref.target, ref.name) not in executed
        ]
        self.assertEqual(offenders, [], "automated claim on a test not executed here")


class WrapperLedger(unittest.TestCase):
    """The four existence-only items must never read as executed this run."""

    FLAGGED = {
        "A.8": "pdf_stress",
        "A.10": "csv_tsv_indexing",
        "B.37": "cli_mcp",
        "F.3": "doc_ppt_indexing",
    }

    def setUp(self) -> None:
        self.checklist = bc.checklist_web.load_checklist(bc.CHECKLIST_PATH)
        self.report = bc.build_report(
            checklist=self.checklist,
            data_dir=Path("/tmp/rstxt-suite-test"),
            real_home=Path("/tmp/rstxt-suite-test-real"),
            watched=[Path("/tmp/rstxt-suite-test-real")],
            before="a" * 64,
            after="a" * 64,
            errors=[],
            probes={"skipped": "unit"},
            kept_at=None,
        )
        self.items = {
            item["identity"]: item
            for section in self.report["sections"]
            for item in section["items"]
        }

    def test_flagged_items_are_wrappers_not_automated(self) -> None:
        for identity, wrapped in self.FLAGGED.items():
            with self.subTest(identity=identity):
                item = self.items[identity]
                self.assertEqual(item["status"], bc.WRAPPER)
                self.assertNotEqual(item["status"], bc.AUTOMATED)
                self.assertEqual(item["evidence_kind"], bc.EXISTING_WRAPPER)
                self.assertEqual(item["wrapped_test"], wrapped)
                self.assertEqual(item["reason"], bc.WRAPPED_REASON)
                self.assertIn("不重跑", item["note"])
                self.assertTrue(item["evidence"])

    def test_cargo_group_items_stay_automated(self) -> None:
        executed = bc._executed_keys()
        for identity in ("V.2", "Y.7"):
            with self.subTest(identity=identity):
                claim = bc.MAPPING[identity]
                self.assertEqual(claim.status, bc.AUTOMATED)
                self.assertIsNone(claim.wrapped_test)
                self.assertEqual(self.items[identity]["status"], bc.AUTOMATED)
                self.assertEqual(self.items[identity]["evidence_kind"], bc.EXECUTED_HERE)
                refs = [r for r in claim.evidence if isinstance(r, bc.TestRef)]
                self.assertTrue(refs, identity)
                for ref in refs:
                    self.assertIn(
                        (ref.package, ref.target, ref.name),
                        executed,
                        identity + "::" + ref.name + " is not executed here",
                    )
        self.assertEqual(bc.guard_evidence(), [])
        for identity in self.FLAGGED:
            refs = [r for r in bc.MAPPING[identity].evidence if isinstance(r, bc.TestRef)]
            self.assertTrue(refs, identity)
            self.assertFalse(
                all((r.package, r.target, r.name) in executed for r in refs),
                identity + " must keep at least one non-executed wrapper ref",
            )

    def test_wrapper_claim_shape_is_red(self) -> None:
        ref = bc.T("rstxt-service", "pdf_stress", "stress_pdf_tails_are_searchable_and_a_broken_pdf_is_visible")
        cases = (
            (bc.Claim(bc.WRAPPER), "wrapper without evidence"),
            (bc.Claim(bc.WRAPPER, (ref,), bc.PARTIAL, "x", "pdf_stress"), "existing-test-wrapper reason"),
            (bc.Claim(bc.WRAPPER, (ref,), bc.WRAPPED_REASON, "", "pdf_stress"), "not re-run here"),
            (bc.Claim(bc.WRAPPER, (ref,), bc.WRAPPED_REASON, "x", None), "needs wrapped_test"),
        )
        for claim, needle in cases:
            with self.subTest(needle=needle):
                errors = bc._claim_errors("X.1", claim)
                self.assertTrue(any(needle in e for e in errors), errors)

    def test_all_executed_evidence_cannot_be_a_wrapper(self) -> None:
        claim = bc.wrap("incremental_scan", *bc.SCAN_INCR, note="x")
        with mock.patch.dict(bc.MAPPING, {"A.1": claim}):
            errors = bc.guard_evidence()
        self.assertTrue(any("mark it automated" in e for e in errors), errors)

    def test_wrapped_test_must_resolve_to_a_reference(self) -> None:
        claim = bc.wrap("not_a_target", bc.SCAN_INCR[0], note="x")
        with mock.patch.dict(bc.MAPPING, {"A.1": claim}):
            errors = bc.guard_evidence()
        self.assertTrue(any("wrapped_test matches no referenced test" in e for e in errors), errors)

    def test_wrapped_test_only_on_wrapper_claims(self) -> None:
        claim = dataclasses.replace(bc.auto(bc.BENCH), wrapped_test="bench")
        with mock.patch.dict(bc.MAPPING, {"AI.5": claim}):
            errors = bc.guard_evidence()
        self.assertTrue(any("only allowed on a wrapper claim" in e for e in errors), errors)

    def test_wrappers_section_present_in_json_and_text(self) -> None:
        wrappers = self.report["wrappers"]
        self.assertEqual({w["identity"] for w in wrappers}, set(self.FLAGGED))
        for wrapper in wrappers:
            with self.subTest(identity=wrapper["identity"]):
                self.assertEqual(wrapper["evidence_kind"], bc.EXISTING_WRAPPER)
                self.assertEqual(wrapper["wrapped_test"], self.FLAGGED[wrapper["identity"]])
                self.assertTrue(wrapper["wrapped_tests"])
                self.assertTrue(wrapper["executor_gate"])
                self.assertIn("不重跑", wrapper["why_not_run_here"])
        text = bc.render_text(self.report)
        self.assertIn("## 现有测试包装（wrappers）", text)
        for name in self.FLAGGED.values():
            self.assertIn("wrapped_test=" + name, text)
        self.assertIn(bc.EXISTING_WRAPPER, text)
        # executed_here is computed per reference, never a constant echo.
        f3 = next(w for w in wrappers if w["identity"] == "F.3")
        self.assertEqual({t["executed_here"] for t in f3["wrapped_tests"]}, {True, False})


class BenchAssertions(unittest.TestCase):
    def test_green_rows_pass(self) -> None:
        rows = bc.parse_bench_rows(bench_stdout())
        verdict = bc.assert_bench_rows(rows)
        self.assertTrue(verdict["wide_ok"])
        self.assertTrue(verdict["narrow_ok"])

    def test_row_mutations_are_red(self) -> None:
        mutations = (
            ({"wide0": {"total": 1}}, "wide total"),
            ({"wide0": {"readers": 5}}, "readers"),
            ({"wide0": {"lower": True}}, "lower bound"),
            ({"wide0": {"hits": 5}}, "hit window"),
            ({"wide0": {"min_ms": 9, "median_ms": 2}}, "min_ms"),
            ({"narrow1": {"total": 99}}, "narrow total"),
            ({"wide0": {"per_run": "1"}}, "per_run_ms"),
        )
        for override, needle in mutations:
            with self.subTest(needle=needle):
                text = bench_stdout(**override)
                rows = bc.parse_bench_rows(text)
                with self.assertRaises(AssertionError) as caught:
                    bc.assert_bench_rows(rows)
                self.assertIn(needle, str(caught.exception))

    def test_missing_row_is_red(self) -> None:
        text = "\n".join(bench_stdout().splitlines()[:-1])
        with self.assertRaises(AssertionError) as caught:
            bc.assert_bench_rows(bc.parse_bench_rows(text))
        self.assertIn("rows", str(caught.exception))

    def test_line_without_docs_field_is_red(self) -> None:
        line = bench_line(0, "wide").replace("docs_per_lib=120", "docs=120")
        with self.assertRaises(AssertionError):
            bc.parse_bench_rows(line)


class DegradedAssertions(unittest.TestCase):
    def test_green_artifacts_pass(self) -> None:
        bc.assert_degraded_artifacts(degraded_artifacts())

    def test_mutations_are_red(self) -> None:
        mutations = (
            ({"exit_code": 1}, "exited"),
            ({"search_total": 2}, "total"),
            ({"hit_is_seeded_alpha": False}, "seeded file"),
            ({"malformed_config_preserved": False}, "rewrote"),
            ({"data_dir_unchanged": False}, "wrote into the DataDir"),
            ({"data_dir_log_absent": False}, "data-dir.log"),
        )
        for override, needle in mutations:
            with self.subTest(needle=needle):
                with self.assertRaises(AssertionError) as caught:
                    bc.assert_degraded_artifacts(degraded_artifacts(**override))
                self.assertIn(needle, str(caught.exception))


class ReportShape(unittest.TestCase):
    def setUp(self) -> None:
        self.checklist = bc.checklist_web.load_checklist(bc.CHECKLIST_PATH)

    def test_every_item_is_accounted_exactly_once(self) -> None:
        report = bc.build_report(
            checklist=self.checklist,
            data_dir=Path("/tmp/rstxt-suite-test"),
            real_home=Path("/tmp/rstxt-suite-test-real"),
            watched=[Path("/tmp/rstxt-suite-test-real")],
            before="a" * 64,
            after="a" * 64,
            errors=[],
            probes={"skipped": "unit"},
            kept_at=None,
        )
        summary = report["summary"]
        scoped = sum(
            len(self.checklist.section_items(letter)) for letter in bc.IN_SCOPE
        )
        self.assertEqual(summary["items"], scoped)
        counted = sum(summary[status] for status in bc.STATUSES)
        self.assertEqual(counted, scoped, "every item must have exactly one status")
        self.assertEqual(summary["sections_open_only"], ["G"])
        self.assertEqual(summary["sections_without_items"], ["D"])
        self.assertEqual(report["status"], "pass")
        for section in report["sections"]:
            for item in section["items"]:
                if item["status"] in (bc.PARTIAL, bc.OPEN):
                    self.assertIsNotNone(item["reason"], item["identity"])
                    self.assertIsNotNone(item["reason_label"], item["identity"])
                if item["status"] in (bc.AUTOMATED, bc.PARTIAL):
                    self.assertTrue(item["evidence"], item["identity"])

    def test_real_data_dir_change_is_red(self) -> None:
        report = bc.build_report(
            checklist=self.checklist,
            data_dir=Path("/tmp/rstxt-suite-test"),
            real_home=Path("/tmp/rstxt-suite-test-real"),
            watched=[Path("/tmp/rstxt-suite-test-real")],
            before="a" * 64,
            after="b" * 64,
            errors=[],
            probes={"skipped": "unit"},
            kept_at=None,
        )
        self.assertEqual(report["status"], "fail")
        self.assertIn("real DataDir changed", report["reason"])

    def test_probe_failure_is_red(self) -> None:
        report = bc.build_report(
            checklist=self.checklist,
            data_dir=Path("/tmp/rstxt-suite-test"),
            real_home=Path("/tmp/rstxt-suite-test-real"),
            watched=[Path("/tmp/rstxt-suite-test-real")],
            before="a" * 64,
            after="a" * 64,
            errors=[],
            probes={
                "cargo_groups": [
                    {"key": "incremental_scan", "ok": False, "detail": "not ok: deleted_file_is_swept"}
                ],
                "bench": {"name": "bench", "ok": True, "detail": "ok"},
            },
            kept_at=None,
        )
        self.assertEqual(report["status"], "fail")
        self.assertIn("incremental_scan", report["reason"])


if __name__ == "__main__":
    unittest.main()
