#!/usr/bin/env python3
"""Cheap, bounded proof for the #241 OPEN-ticket coverage slice.

No network, no gh, no real tracker: issues and the landed probe are injected.
The fixtures cover the four acceptance criteria directly — execution-prefix
filtering, per-item ticket marks, landed-vs-not-landed classification, and the
coverage / remaining-OPEN output — plus one consistency check of the built-in
matrix against the real checklist, so spec drift cannot go unnoticed.

Run: python3 -m unittest discover -s scripts/suite -p 'test_*.py' -v
"""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timezone
from pathlib import Path
from types import SimpleNamespace

SUITE = Path(__file__).resolve().parent
ROOT = SUITE.parents[1]
COVERAGE_PY = SUITE / "coverage.py"
_spec = importlib.util.spec_from_file_location("suite_coverage", COVERAGE_PY)
coverage = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
sys.modules["suite_coverage"] = coverage
_spec.loader.exec_module(coverage)

CHECKLIST = """# 手测清单

## S. 三胶囊 hover 展开（#184）

- [ ] **hover 打开（#184，触发词：hover）** — 把指针移到胶囊上停住。
  期望：浮层展开。
- [x] **点击锁定（#184）** — 点一下胶囊。
  期望：出现软环。

## E. Windows 原生首跑（2026-11，ADR-0006）

- [ ] **工具链与基线** — 确认 cargo / node 可用。
  期望：三条全绿。
- [ ] **deep link 冷启动（#121）** — Win+R 执行 rstxt://search。
  期望：窗口前置。
- [ ] **deep link 已运行（#121）** — 再执行同一条 URL。

## Z. 无票节

- [ ] **无关项** — 没有票号。
- [x] **另一项** — 也没有票号。
"""

ISSUES = [
    {"number": 184, "title": "执行：#183 三胶囊 hover 展开（定案 A）", "labels": [{"name": "ready-for-agent"}]},
    {"number": 121, "title": "执行：Windows rstxt:// deep link 注册与两条唤起路径", "labels": []},
    {"number": 209, "title": "执行：#200 入库确定进度条", "labels": [{"name": "wayfinder:task"}]},
    {"number": 240, "title": "测试套件 05：checklist 网页回写切片", "labels": [{"name": "ready-for-agent"}]},
    {"number": 500, "title": "执行：无测试项的票", "labels": []},
    {"number": 235, "title": "Spec: 全自动化测试套件", "labels": []},
    {"number": 219, "title": "Spec：多库合并查询性能优化", "labels": []},
    {"number": 131, "title": "Wayfinder Map: Bugs & Features 决策队列", "labels": [{"name": "wayfinder:map"}]},
    {"number": 191, "title": "手测 #123 右键「在此搜索」FAIL", "labels": []},
    {"number": 192, "title": "手测 #123 另一个 FAIL", "labels": [{"name": "wayfinder:grilling"}]},
    {"number": 300, "title": "执行：伪装成执行票", "labels": [{"name": "wayfinder:map"}]},
]

MATRIX = (
    coverage.MatrixEntry(184, ("S",)),
    coverage.MatrixEntry(121, ("E",)),
    coverage.MatrixEntry(209, ("S",)),  # deliberately wrong section
    coverage.MatrixEntry(220, suite_items=("multi_library_benchmark",)),
)

NOW = datetime(2026, 11, 29, 12, 0, 0, tzinfo=timezone.utc)


def fake_probe(number: int):
    if number == 184:
        return coverage.LandedEvidence("d117762c", "feat(frontend): 三胶囊 hover 展开 (#184)")
    if number == 209:
        raise coverage.ProbeUnavailable("git log main 不可用：模拟")
    return None


class Harness(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory(prefix="rstxt-coverage-test-")
        self.addCleanup(self._tmp.cleanup)
        self.base = Path(self._tmp.name)
        self.checklist_path = self.base / "checklist.md"
        self.checklist_path.write_text(CHECKLIST, encoding="utf-8")
        self.checklist = coverage.load_checklist(self.checklist_path)

    def report(self, issues=ISSUES, matrix=MATRIX, probe=fake_probe):
        return coverage.build_report(
            self.checklist,
            coverage.parse_issues(json.dumps(issues)),
            matrix=matrix,
            probe=probe,
            rev="main",
            now=NOW,
            checklist_path=self.checklist_path,
        )


class IssueFiltering(unittest.TestCase):
    def test_execution_prefix_keeps_only_exec_tickets(self):
        exec_issues, _ = coverage.split_issues(coverage.parse_issues(json.dumps(ISSUES)))
        self.assertEqual([issue.number for issue in exec_issues], [184, 121, 209, 240, 500])

    def test_spec_map_and_grilling_are_excluded_with_a_reason(self):
        _, excluded = coverage.split_issues(coverage.parse_issues(json.dumps(ISSUES)))
        reasons = {issue.number: reason for issue, reason in excluded}
        self.assertEqual(set(reasons), {235, 219, 131, 191, 192, 300})
        self.assertIn("Spec:", reasons[235])
        self.assertIn("wayfinder:map", reasons[131])
        self.assertIn("手测 ", reasons[191])
        self.assertIn("wayfinder:grilling", reasons[192])
        self.assertIn("wayfinder:map", reasons[300], "标签排除优先于标题前缀")

    def test_label_match_is_case_insensitive(self):
        issue = coverage.Issue(77, "执行：带大小写标签", ("Wayfinder:Map",))
        self.assertIsNotNone(coverage.classify_issue(issue))

    def test_trailing_garbage_title_is_not_an_exec_ticket(self):
        self.assertEqual(coverage.exec_prefix("执行"), None)
        self.assertEqual(coverage.exec_prefix("测试套件"), None)
        self.assertIsNotNone(
            coverage.classify_issue(coverage.Issue(1, "执行 未带冒号")),
            "只认带全角冒号的「执行：」前缀",
        )


class TrackerParsing(unittest.TestCase):
    def test_gh_shape_labels_become_names(self):
        issues = coverage.parse_issues(json.dumps(ISSUES))
        by_number = {issue.number: issue for issue in issues}
        self.assertEqual(by_number[184].labels, ("ready-for-agent",))

    def test_plain_string_labels_are_accepted(self):
        issues = coverage.parse_issues('[{"number": 1, "title": "t", "labels": ["a", "b"]}]')
        self.assertEqual(issues[0].labels, ("a", "b"))

    def test_duplicate_numbers_are_kept_once(self):
        issues = coverage.parse_issues(
            '[{"number": 7, "title": "a", "labels": []}, {"number": 7, "title": "b", "labels": []}]'
        )
        self.assertEqual(len(issues), 1)

    def test_broken_payloads_raise_tracker_error(self):
        for payload in ("{", "{}", '[{"title": "no number"}]', '["not an object"]'):
            with self.assertRaises(coverage.TrackerError, msg=payload):
                coverage.parse_issues(payload)

    def test_missing_gh_reports_a_reason_not_a_crash(self):
        def runner(command, **kwargs):
            raise FileNotFoundError("gh")

        with self.assertRaises(coverage.TrackerError) as ctx:
            coverage.gh_issues(runner=runner)
        self.assertIn("--issues", str(ctx.exception))

    def test_nonzero_gh_exit_carries_the_stderr_tail(self):
        def runner(command, **kwargs):
            return SimpleNamespace(returncode=1, stdout="", stderr="HTTP 403: proxy")

        with self.assertRaises(coverage.TrackerError) as ctx:
            coverage.gh_issues(runner=runner)
        self.assertIn("403", str(ctx.exception))


class ItemMarks(Harness):
    def test_section_and_headline_refs_mark_items(self):
        report = self.report()
        marks = {row["identity"]: row["tickets"] for row in report["remaining_open_items"]}
        self.assertEqual(marks.get("S.1"), [184], "节标题 + 条目首行都指向 #184")
        self.assertEqual(marks.get("E.1"), [], "工具链条目不该被节级矩阵误标")
        self.assertEqual(marks.get("E.2"), [121])
        self.assertEqual(marks.get("Z.1"), [])

    def test_checked_items_leave_the_remaining_list(self):
        report = self.report()
        identities = [row["identity"] for row in report["remaining_open_items"]]
        self.assertNotIn("S.2", identities, "已勾条目不再算剩余 OPEN")
        self.assertEqual(identities, ["S.1", "E.1", "E.2", "E.3", "Z.1"])

    def test_closed_or_non_exec_refs_never_become_marks(self):
        report = self.report()
        all_marks = {row["number"] for row in report["tickets"]}
        self.assertNotIn(235, all_marks, "Spec 票不进矩阵")
        self.assertNotIn(131, all_marks, "map 票不进矩阵")

    def test_summary_counts_match_the_fixture(self):
        summary = self.report()["summary"]
        self.assertEqual(summary["checklist_items"], 7)
        self.assertEqual(summary["checklist_checked"], 2)
        self.assertEqual(summary["checklist_open"], 5)
        self.assertEqual(summary["checked_ratio"], round(2 / 7, 4))
        self.assertEqual(summary["items_with_open_ticket"], 4)
        self.assertEqual(summary["items_without_open_ticket"], 3)


class TicketClassification(Harness):
    def test_landed_and_not_landed_are_distinguished(self):
        report = self.report()
        states = report["ticket_states"]
        self.assertEqual(states["184"], coverage.STATE_LANDED)
        self.assertEqual(states["121"], coverage.STATE_NOT_LANDED)
        self.assertEqual(states["209"], coverage.STATE_UNKNOWN, "probe 失败不许猜")
        self.assertEqual(report["summary"]["landed_but_open"], 1)
        self.assertEqual(report["summary"]["not_landed"], 3)
        self.assertEqual(report["summary"]["unknown"], 1)

    def test_landed_row_carries_the_commit_and_subject(self):
        ticket = next(row for row in self.report()["tickets"] if row["number"] == 184)
        self.assertEqual(ticket["landed"]["commit"], "d117762c")
        self.assertIn("#184", ticket["landed"]["subject"])

    def test_unknown_row_carries_the_reason(self):
        ticket = next(row for row in self.report()["tickets"] if row["number"] == 209)
        self.assertIn("模拟", ticket["landed"]["reason"])
        self.assertIsNone(ticket["landed"]["commit"])

    def test_no_git_probe_marks_everything_unknown(self):
        report = coverage.build_report(
            self.checklist,
            coverage.parse_issues(json.dumps(ISSUES)),
            matrix=MATRIX,
            probe=coverage.unavailable_probe("--no-git"),
            rev="main",
            now=NOW,
        )
        self.assertEqual(report["summary"]["unknown"], 5)
        self.assertEqual(report["summary"]["landed_but_open"], 0)


class MatrixChecks(Harness):
    def test_matrix_section_mismatch_is_reported(self):
        report = self.report()
        ticket = next(row for row in report["tickets"] if row["number"] == 209)
        self.assertEqual(ticket["matrix_sections"], ["S"])
        self.assertEqual(ticket["matrix_mismatches"], ["S"])

    def test_matching_section_leaves_no_mismatch(self):
        report = self.report()
        ticket = next(row for row in report["tickets"] if row["number"] == 184)
        self.assertEqual(ticket["matrix_mismatches"], [])

    def test_ticket_without_items_is_listed(self):
        report = self.report()
        self.assertIn(500, report["tickets_without_items"])
        self.assertIn(209, report["tickets_without_items"])

    def test_suite_item_row_carries_its_ticket(self):
        report = self.report()
        row = next(row for row in report["suite_items"] if row["id"] == "multi_library_benchmark")
        self.assertEqual(row["tickets"], [220])
        self.assertIn(220, report["matrix_not_open"], "非 OPEN 的矩阵票要被点名")

    def test_ticket_with_every_item_checked_is_close_ready(self):
        report = self.report(issues=[{"number": 184, "title": "执行：#183 hover", "labels": []}])
        self.assertEqual(report["tickets_complete_but_open"], [])
        unchecked = self.report()
        # S.2 is the only checked #184 item; S.1 keeps the ticket incomplete.
        self.assertNotIn(184, unchecked["tickets_complete_but_open"])

    def test_checklist_web_command_targets_the_used_section(self):
        ticket = next(row for row in self.report()["tickets"] if row["number"] == 121)
        self.assertEqual(ticket["sections"], ["E"])
        self.assertEqual(
            ticket["checklist_web"],
            ["python3 scripts/suite/checklist_web.py --section E --ticket 121"],
        )


class LandedProbe(unittest.TestCase):
    def test_prefers_a_subject_that_names_the_ticket(self):
        calls = []

        def runner(command, **kwargs):
            calls.append(command)
            return SimpleNamespace(
                returncode=0,
                stdout=(
                    "\x1eaaaa111\ttest: bump baselines (#121 and #122)\n"
                    "\x1ebbbb222\tfeat: real landing (#209)\n\nbody of the landing\n"
                ),
                stderr="",
            )

        probe = coverage.git_landed_probe("main", runner=runner)
        evidence = probe(209)
        self.assertEqual(evidence.commit, "bbbb222")
        self.assertEqual(evidence.subject, "feat: real landing (#209)")
        self.assertIn("#209", calls[0][3])
        self.assertTrue(
            any(arg.startswith("--format=") and arg.endswith("%h%x09%B") for arg in calls[0]),
            "the probe must ask for the full message so a body reference counts",
        )

    def test_longer_ticket_number_is_not_a_landing(self):
        """#grep is a substring probe; #2410 must not answer for #241."""

        def runner(command, **kwargs):
            return SimpleNamespace(
                returncode=0,
                stdout="\x1efff2410\tchore: bump baselines (#2410)\n",
                stderr="",
            )

        self.assertIsNone(coverage.git_landed_probe("main", runner=runner)(241))

    def test_body_reference_on_a_boundary_still_counts_as_landed(self):
        def runner(command, **kwargs):
            return SimpleNamespace(
                returncode=0,
                stdout="\x1eccc333\trefactor: split the suite runner\n\nRefs #241, nothing else.\n",
                stderr="",
            )

        evidence = coverage.git_landed_probe("main", runner=runner)(241)
        self.assertEqual(evidence.commit, "ccc333")
        self.assertEqual(evidence.subject, "refactor: split the suite runner")

    def test_no_match_is_none(self):
        def runner(command, **kwargs):
            return SimpleNamespace(returncode=0, stdout="", stderr="")

        self.assertIsNone(coverage.git_landed_probe("main", runner=runner)(77))

    def test_failure_is_sticky_and_not_retried(self):
        calls = []

        def runner(command, **kwargs):
            calls.append(command)
            return SimpleNamespace(returncode=128, stdout="", stderr="unknown revision main")

        probe = coverage.git_landed_probe("main", runner=runner)
        for _ in range(2):
            with self.assertRaises(coverage.ProbeUnavailable):
                probe(1)
            with self.assertRaises(coverage.ProbeUnavailable):
                probe(2)
        self.assertEqual(len(calls), 1, "缺 rev 只该打一次 git")


class MatrixConsistency(unittest.TestCase):
    def test_builtin_matrix_matches_the_real_checklist(self):
        checklist = coverage.load_checklist(ROOT / "docs" / "manual-test-checklist-archive.md")
        self.assertGreater(len(checklist.items), 150)
        issues = [
            coverage.Issue(entry.number, f"执行：矩阵票 #{entry.number}", ())
            for entry in coverage.MATRIX
        ]
        report = coverage.build_report(
            checklist, issues, matrix=coverage.MATRIX, probe=lambda n: None, rev="main", now=NOW
        )
        mismatches = [
            (ticket["number"], ticket["matrix_mismatches"])
            for ticket in report["tickets"]
            if ticket["matrix_mismatches"]
        ]
        self.assertEqual(mismatches, [], "矩阵期望的节必须在清单里真的标了该票")
        suite = {row["id"]: row["tickets"] for row in report["suite_items"]}
        self.assertIn(220, suite["multi_library_benchmark"])
        self.assertIn(233, suite["golden_filter_vectors"])

    def test_real_sections_s_and_ae_exist(self):
        checklist = coverage.load_checklist(ROOT / "docs" / "manual-test-checklist-archive.md")
        self.assertIsNotNone(checklist.section("S"))
        self.assertIsNotNone(checklist.section("AE"))


RETIRED_CHECKLIST = """# 手测清单

## S. 作废与正常项（#184）

- [ ] ~~**排序下推（#36）· 仅剩 UI 手测**~~ — **作废（#70/#71）**：服务端排序层已撤掉。
- [ ] **正常项（#184，触发词：正常）** — 还测。
  期望：可见。
"""


class RetiredItems(Harness):
    def setUp(self) -> None:
        super().setUp()
        self.checklist_path = self.base / "retired.md"
        self.checklist_path.write_text(RETIRED_CHECKLIST, encoding="utf-8")
        self.checklist = coverage.load_checklist(self.checklist_path)

    def retired_report(self):
        return self.report(
            issues=[{"number": 184, "title": "执行：#183 hover", "labels": []}]
        )

    def test_retired_items_are_excluded_from_coverage(self):
        report = self.retired_report()
        summary = report["summary"]
        self.assertEqual(summary["checklist_items"], 1, "作废项不进入覆盖率分母")
        self.assertEqual(summary["checklist_checked"], 0)
        self.assertEqual(summary["checklist_open"], 1)
        self.assertEqual(summary["checked_ratio"], 0.0)
        self.assertEqual(summary["retired_items"], 1)
        self.assertEqual(summary["retired_checked"], 0)
        section = report["sections"][0]
        self.assertEqual(section["items_total"], 1)
        self.assertEqual(section["retired_total"], 1)

    def test_retired_items_never_show_up_as_remaining(self):
        report = self.retired_report()
        identities = [row["identity"] for row in report["remaining_open_items"]]
        self.assertEqual(identities, ["S.2"], "作废项不出现，正常未勾项保留")
        self.assertIn("作废条目 1 条", coverage.render_text(report))


class TrackerTruncation(Harness):
    def report(self, issues, tracker_limit):
        return coverage.build_report(
            self.checklist,
            coverage.parse_issues(json.dumps(issues)),
            matrix=(),
            probe=lambda number: None,
            rev="main",
            now=NOW,
            checklist_path=self.checklist_path,
            tracker_limit=tracker_limit,
        )

    def test_hitting_the_page_size_warns_about_truncation(self):
        issues = [
            {"number": 900 + index, "title": f"执行：占位 #{900 + index}", "labels": []}
            for index in range(4)
        ]
        report = self.report(issues, tracker_limit=4)
        self.assertTrue(report["tracker"]["truncated"])
        self.assertEqual(report["tracker"]["returned"], 4)
        text = coverage.render_text(report)
        self.assertIn("tracker 截断", text)
        self.assertIn("已达上限 4 条", text)
        self.assertTrue(
            any("截断" in spot for spot in report["blind_spots"]),
            "tracker 截断 must be a declared blind spot",
        )

    def test_a_short_page_is_not_reported_as_truncated(self):
        issues = [{"number": 901, "title": "执行：占位 #901", "labels": []}]
        report = self.report(issues, tracker_limit=200)
        self.assertFalse(report["tracker"]["truncated"])
        self.assertNotIn("⚠ tracker 截断", coverage.render_text(report))

    def test_prefix_drop_is_a_declared_blind_spot(self):
        report = self.report([{"number": 198, "title": "菜单栏托盘不显示状态文字", "labels": []}], None)
        self.assertEqual([row["number"] for row in report["excluded_issues"]], [198])
        self.assertTrue(
            any("执行前缀" in spot for spot in report["blind_spots"]),
            "dropping a real ticket on title prefix must be declared",
        )


class Cli(Harness):
    def run_cli(self, *args):
        return subprocess.run(
            [sys.executable, str(COVERAGE_PY), *args],
            cwd=str(ROOT),
            capture_output=True,
            text=True,
            timeout=120,
        )

    def write_issues(self):
        path = self.base / "issues.json"
        path.write_text(json.dumps(ISSUES), encoding="utf-8")
        return path

    def test_offline_json_report_exits_zero(self):
        proc = self.run_cli(
            "--checklist",
            str(self.checklist_path),
            "--issues",
            str(self.write_issues()),
            "--no-git",
            "--json",
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertEqual(report["schema"], coverage.SCHEMA)
        self.assertEqual(report["summary"]["checklist_items"], 7)
        self.assertEqual(report["rev"], "main")
        self.assertEqual(report["excluded_issues"][0]["number"], 235)

    def test_text_report_lists_remaining_items(self):
        proc = self.run_cli(
            "--checklist",
            str(self.checklist_path),
            "--issues",
            str(self.write_issues()),
            "--no-git",
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("剩余未勾条目：5", proc.stdout)
        self.assertIn("盲区：", proc.stdout)
        self.assertIn("#184", proc.stdout)

    def test_matrix_override_replaces_the_default(self):
        matrix_path = self.base / "matrix.json"
        matrix_path.write_text(
            json.dumps({"tickets": [{"number": 184, "sections": ["S"]}]}), encoding="utf-8"
        )
        proc = self.run_cli(
            "--checklist",
            str(self.checklist_path),
            "--issues",
            str(self.write_issues()),
            "--matrix",
            str(matrix_path),
            "--no-git",
            "--json",
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        report = json.loads(proc.stdout)
        ticket = next(row for row in report["tickets"] if row["number"] == 121)
        self.assertEqual(ticket["matrix_sections"], [])

    def test_missing_checklist_exits_two_without_a_traceback(self):
        proc = self.run_cli(
            "--checklist",
            str(self.base / "missing.md"),
            "--issues",
            str(self.write_issues()),
            "--no-git",
        )
        self.assertEqual(proc.returncode, 2)
        self.assertIn("coverage:", proc.stderr)
        self.assertNotIn("Traceback", proc.stderr)

    def test_broken_issue_json_exits_two(self):
        path = self.base / "broken.json"
        path.write_text("{not json", encoding="utf-8")
        proc = self.run_cli("--checklist", str(self.checklist_path), "--issues", str(path), "--no-git")
        self.assertEqual(proc.returncode, 2)
        self.assertIn("issue JSON", proc.stderr)
        self.assertNotIn("Traceback", proc.stderr)


if __name__ == "__main__":
    unittest.main()
