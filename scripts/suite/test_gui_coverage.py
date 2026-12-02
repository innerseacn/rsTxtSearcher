#!/usr/bin/env python3
"""Cheap, bounded proof for the #243 GUI A–AN coverage expansion.

No Orca, no window, no screenshot: every a11y tree is built in memory and
injected. The fixtures cover the four acceptance criteria directly — a per-
section assertion / explicit N/A binding, non-OPEN items auto-judged only from
a real tree (unreadable stays OPEN), handoff records carrying evidence + steps
+ tickets, and manual gestures never reported as auto-verified — plus the
scope boundary (L/E and V–Y are refused) and the #240-consumable per-item
evidence shape.

Run: python3 -m unittest discover -s scripts/suite -p 'test_*.py' -v
"""

from __future__ import annotations

import dataclasses
import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path

SUITE = Path(__file__).resolve().parent
ROOT = SUITE.parents[1]


def _load(name: str, filename: str):
    existing = sys.modules.get(name)
    if existing is not None:
        return existing
    spec = importlib.util.spec_from_file_location(name, SUITE / filename)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


gui = _load("suite_gui_coverage", "gui_coverage.py")
checklist_web = _load("suite_checklist_web", "checklist_web.py")
run_mod = _load("suite_run", "run.py")

FIXTURE = """# 手测清单

## I. 统一滚动条样式（#138，2026-11-01）

- [ ] **7 容器竖向条观感（触发词：滚动条 / scrollbar）** — 逐个让容器出现滚动条。
  期望：全部为 8px 细条。
- [ ] **hover 提亮与按下变色（触发词：滚动条 hover）** — 光标移到 thumb 上。
  期望：悬停时提亮。

## K. 筛选三胶囊工具条（#137，2026-11-01）

- [ ] **三胶囊与摘要（触发词：筛选 / 胶囊 / 摘要）** — 看结果区上方的筛选工具条。
  期望：三个胶囊与「清除筛选」按钮。
- [ ] **桌面浮层一次只开一个（触发词：浮层 / Esc）** — 依次点三个胶囊。
  期望：最多一个浮层。

## M. 搜索结果区 / 预览区可拖动分隔条（#162）

- [ ] **拖动手感（触发词：拖动 / 分隔条 / 跟手）** — 慢拖 / 快拖。
  期望：全程实时跟手。
- [ ] **启动默认 50/50（#176，触发词：启动 / 默认比例）** — 冷启动 App。
  期望：结果区与预览区严格等宽。

## P. 扫描间隔并入服务分区（#171）

- [ ] **扫描间隔并入服务分区 / TOC 6→5（#171，触发词：设置 / TOC 5 项）** — 打开设置。
  期望：TOC 恰 5 项。

## S. 三胶囊 hover 展开（#184）

- [ ] **hover 打开 / 移入延迟 / 移出宽限（触发词：hover / 悬停 / 宽限）** — 指针停住。
  期望：约 120ms 内展开。

## U. 未索引面板 Busy 反馈（#197）

- [ ] **扫描中打开未索引面板看 Busy（触发词：立即扫描 / 扫描中 / Busy）** — 扫描中打开面板。
  期望：只显示「正在扫描，请稍后再试」。

## J. 预览自动换行（#139）

- [ ] **默认开启与折行正确性（触发词：预览 / 自动换行 / 折行）** — 打开长行文件。
  期望：默认即换行。

## N. 全局热键设置改为按键录制（#169）

- [ ] **录制 → 保存 → 切窗口唤起（触发词：热键 / 录制）** — 按组合键保存。
  期望：切窗口后唤起。

## O. 全局热键前置冲突检测（#170）

- [ ] **录制/手动输入后立即提示（触发词：热键 / 前置检测 / 被占用）** — 录制被占用组合。
  期望：立即红字提示。

## Q. 设置页点击外部自动收起（#172）

- [ ] **点抽屉外部收起（触发词：点击外部 / 自动收起）** — 点主内容区。
  期望：抽屉收起。

## R. 未索引文件页「重新解析本组」（#173）

- [ ] **修好源文件后重解析（触发词：重新解析 / parse 组）** — 修好后点按钮。
  期望：面板刷新并汇总。

## T. 深色主题 --fg 令牌根治（#196）

- [ ] **两套深色下原因摘要可读（触发词：深色 / 对比度 / 可读）** — 切深色看文字。
  期望：清晰可读。

## AB. Excel 大小上限 50 MiB（#217）

- [ ] **① 50 MiB 边界：xlsx / xls / et 三格式一致（触发词：50M / 边界）** — 造三份表格扫描。
  期望：边界一致。

## AC. 行内原因详情放宽两行裁切（#214）

- [ ] **① 解析失败组长 fail_detail 完整显示（触发词：fail-detail / 两行裁切）** — 造长文案。
  期望：整段显示。

## AD. 表格预览表头固定（#216）

- [ ] **① 竖向滚动表头持续可见（触发词：sticky / 表头固定）** — 竖向滚动。
  期望：表头贴顶。

## AE. 入库确定进度条（#209）

- [ ] **① 首扫：预扫描未定保持跑马灯（触发词：首扫 / 跑马灯）** — 首扫看进度条。
  期望：先跑马灯后确定式。

## AA. 探查判定层（#215）

- [ ] **本阶段无手测项：判定能力以单测为准（触发词：无扩展名 / 探查）** — 跑 cargo test。
  期望：判定与原型样本表一致。
- [ ] **边界手测留待阶段 4（触发词：阶段4 / 待补）** — 真实语料边界。
  期望：由后续阶段票勾验。

## AG. 抽屉对称退场动画（#218）

- [x] **① 设置抽屉三类关闭都退场（触发词：设置抽屉 / 退场）** — 点齿轮打开再收起。
  期望：右移淡出。

## E. Windows 原生首跑（#121）

- [ ] **deep link 冷启动（#121）** — Win+R 执行 rstxt://search。
  期望：窗口前置。

## L. Windows 安装包（#126）

- [ ] **安装（触发词：安装包 / per-user）** — 双击安装。
  期望：不弹 UAC。

## V. 隐私就地索引 阶段1（#210）

- [ ] **就地库在标记 root 内生成（触发词：local_index_roots）** — 配好重启。
  期望：目录内生成就地库。
"""

NO_TICKET = """# 手测清单

## I. 无票节

- [ ] **竖向条观感** — 看滚动条。
  期望：8px。
"""

NO_MANUAL = """# 手测清单

## I. 自述无手测项（#138）

- [ ] **本阶段无手测项：判定能力以单测为准（触发词：探查）** — 跑 cargo test。
  期望：判定与样本一致。
"""

OPEN_ISSUES = [
    {"number": 184, "title": "执行：#183 三胶囊 hover 展开", "labels": []},
    {"number": 215, "title": "执行：#203 阶段 1/4 — 探查判定层", "labels": []},
    {"number": 218, "title": "执行：#194 抽屉对称退场动画", "labels": []},
    {"number": 235, "title": "Spec: 全自动化测试套件", "labels": []},
]
OPEN_NUMBERS = {184, 215, 218}

TREE_ALL = "\n".join(
    [
        "application rstxt-app",
        "  12 搜索框 textbox",
        "  20 筛选 caps 名称 类型 时间 清除筛选",
        "  47 分隔条 separator aria-label 调整搜索结果区与预览区宽度",
        "    Value: 50",
        "  60 设置 settings",
        "    扫描根目录",
        "    排除规则",
        "    存储位置",
        "    界面",
        "    服务",
        '  70 未索引面板 text "正在扫描，请稍后再试"',
    ]
)
TREE_NO_CAPSULE = "\n".join(
    [
        "application rstxt-app",
        "  47 分隔条 separator aria-label 调整搜索结果区与预览区宽度",
        "    Value: 50",
    ]
)
TREE_SPLITTER_76 = TREE_ALL.replace("Value: 50", "Value: 76")
TREE_BUSY_BAD = TREE_ALL + "\n  71 汇总「所有文件都已进入索引」"
TREE_SHUFFLED = "\n".join(
    [
        "application rstxt-app",
        "  90 别的窗口文本",
        "  47 分隔条 separator aria-label 调整搜索结果区与预览区宽度",
        "    Value: 50",
    ]
)
TREE_FORBID_ONLY = 'application rstxt-app\n  71 汇总「所有文件都已进入索引」'


def observation(tree=None, status=gui.VERIFIED, reason=None):
    return gui.Observation(
        status=status,
        reason=reason,
        tree_text=tree,
        window={"x": 10, "y": 20, "width": 1100, "height": 800} if tree else None,
        host_os="posix",
        platform="posix",
        app="rstxt-app",
        orca_cli="fake-orca",
        captured_at="2026-11-29T00:00:00+00:00" if tree else None,
    )


class Harness(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = Path(self._tmp.name)
        self.path = self.dir / "checklist.md"
        self.path.write_text(FIXTURE, encoding="utf-8")
        self.checklist = gui.load_checklist(self.path)
        self.known = {item.identity: item.section for item in self.checklist.items}

    def build(
        self,
        tree=None,
        issues=OPEN_NUMBERS,
        status=gui.VERIFIED,
        reason=None,
        scope=gui.SCOPE_SECTIONS,
        checklist=None,
    ):
        checklist = checklist or self.checklist
        obs = observation(tree, status=status, reason=reason)
        record = gui.build_record(
            checklist,
            set(issues),
            scope,
            obs,
            {"source": "fixture", "open_exec_tickets": len(set(issues))},
        )
        known = {item.identity: item.section for item in checklist.items}
        record["checks"] = gui.acceptance_checks(record, known)
        return record

    def item(self, record, identity):
        return next(item for item in record["items"] if item["identity"] == identity)

    def check(self, record, check_id):
        return next(check for check in record["checks"] if check["id"] == check_id)


class ScopeTests(Harness):
    def test_default_scope_covers_i_to_u_and_ab_to_ag(self):
        self.assertEqual(
            gui.SCOPE_SECTIONS,
            ("I", "J", "K", "M", "N", "O", "P", "Q", "R", "S", "T", "U",
             "AB", "AC", "AD", "AE", "AG"),
        )
        self.assertNotIn("L", gui.SCOPE_SECTIONS)
        self.assertNotIn("E", gui.SCOPE_SECTIONS)
        self.assertNotIn("AA", gui.SCOPE_SECTIONS)
        self.assertNotIn("AA", gui.SECTION_SPECS)
        for letter in ("V", "W", "X", "Y", "AH", "AN"):
            self.assertNotIn(letter, gui.SCOPE_SECTIONS)

    def test_range_parsing_skips_l_and_keeps_ab_to_ag(self):
        self.assertEqual(gui.parse_scope(["I-U"]), gui.SCOPE_SECTIONS[:12])
        self.assertEqual(gui.parse_scope(["AB-AG"]), ("AB", "AC", "AD", "AE", "AG"))
        self.assertEqual(gui.parse_scope(["I", "K"]), ("I", "K"))

    def test_out_of_scope_section_is_a_usage_error(self):
        for letter in ("L", "E", "V", "AH", "AA"):
            with self.assertRaises(gui.UsageError):
                gui.parse_scope([letter])

    def test_record_never_contains_foreign_sections(self):
        record = Harness.build(self, tree=TREE_ALL)
        self.assertEqual([s["letter"] for s in record["sections"]], list(gui.SCOPE_SECTIONS))
        self.assertEqual({i["section"] for i in record["items"]} - set(gui.SCOPE_SECTIONS), set())
        # AA is present in the fixture but must be skipped entirely.
        self.assertNotIn("AA", {i["section"] for i in record["items"]})
        self.assertFalse(any(i["identity"].startswith("AA.") for i in record["items"]))
        self.assertTrue(self.check(record, "scope_respected")["pass"])


class SectionCoverageTests(Harness):
    def test_every_section_has_assertion_or_explicit_handoff(self):
        record = self.build(tree=TREE_ALL)
        allowed = {"assertion", "handoff", "checked", "empty"}
        self.assertEqual(
            [s["letter"] for s in record["sections"] if s["coverage"] not in allowed], []
        )
        self.assertTrue(self.check(record, "sections_covered")["pass"])

    def test_missing_section_turns_the_coverage_check_red(self):
        path = self.dir / "only-i.md"
        path.write_text(
            "# 手测清单\n\n## I. 只有 I 节（#138）\n\n- [ ] **普通条目** — 看。\n  期望：可见。\n",
            encoding="utf-8",
        )
        checklist = gui.load_checklist(path)
        record = self.build(tree=TREE_ALL, scope=("I", "K"), checklist=checklist)
        check = self.check(record, "sections_covered")
        self.assertFalse(check["pass"])
        self.assertIn("K", check["detail"])
        self.assertEqual(self.item_section(record, "K"), "missing")

    def item_section(self, record, letter):
        return next(s["coverage"] for s in record["sections"] if s["letter"] == letter)

    def test_unmarked_section_without_assertion_or_reason_is_a_gap(self):
        path = self.dir / "plain.md"
        path.write_text(
            "# 手测清单\n\n## I. 无断言节（#138）\n\n- [ ] **普通条目** — 看。\n  期望：可见。\n",
            encoding="utf-8",
        )
        checklist = gui.load_checklist(path)
        original = gui.SECTION_SPECS["I"]
        gui.SECTION_SPECS["I"] = dataclasses.replace(original, manual_reason="", tokens=())
        self.addCleanup(gui.SECTION_SPECS.__setitem__, "I", original)
        record = self.build(tree=TREE_ALL, scope=("I",), checklist=checklist)
        section = record["sections"][0]
        self.assertEqual(section["coverage"], "gap")
        self.assertIn("I.1", section["unmarked_items"])
        self.assertFalse(self.check(record, "sections_covered")["pass"])


class NonOpenAutoJudgeTests(Harness):
    def test_bound_non_open_item_passes_from_a_real_tree(self):
        record = self.build(tree=TREE_ALL)
        item = self.item(record, "K.1")
        self.assertEqual(item["tickets"]["open"], [])
        self.assertEqual(item["verdict"], gui.VERDICT_AUTO_PASS)
        self.assertEqual(item["a11y"]["status"], "pass")
        self.assertEqual(item["a11y"]["scope"], "auto")
        self.assertIsNone(item["handoff"])
        self.assertTrue(self.check(record, "non_open_auto_judged")["pass"])

    def test_bound_item_kept_open_when_the_signal_is_missing(self):
        record = self.build(tree=TREE_NO_CAPSULE)
        item = self.item(record, "K.1")
        self.assertEqual(item["verdict"], gui.VERDICT_OPEN)
        self.assertTrue(item["a11y"]["status"].startswith(gui.NA_PREFIX))
        self.assertIn("名称", item["a11y"]["status"])
        self.assertIsNotNone(item["handoff"])
        self.assertTrue(self.check(record, "non_open_auto_judged")["pass"])

    def test_splitter_out_of_default_range_stays_open_not_failed(self):
        record = self.build(tree=TREE_SPLITTER_76)
        item = self.item(record, "M.2")
        self.assertEqual(item["verdict"], gui.VERDICT_OPEN)
        self.assertIn("48–52", item["a11y"]["status"])

    def test_forbidden_state_with_anchor_is_an_auto_failure(self):
        record = self.build(tree=TREE_BUSY_BAD)
        item = self.item(record, "U.1")
        self.assertEqual(item["verdict"], gui.VERDICT_AUTO_FAIL)
        self.assertEqual(item["a11y"]["status"], "fail")
        self.assertIsNotNone(item["handoff"])

    def test_forbidden_text_without_the_anchor_is_not_a_failure(self):
        record = self.build(tree=TREE_FORBID_ONLY)
        item = self.item(record, "U.1")
        self.assertEqual(item["verdict"], gui.VERDICT_OPEN)

    def test_non_open_manual_item_is_handed_off(self):
        record = self.build(tree=TREE_ALL)
        item = self.item(record, "M.1")
        self.assertEqual(item["verdict"], gui.VERDICT_HANDOFF)
        self.assertIn("drag", item["manual_categories"])

    def test_open_ticket_is_never_auto_passed_even_with_a_readable_tree(self):
        record = self.build(tree=TREE_ALL)
        item = self.item(record, "S.1")
        self.assertEqual(item["tickets"]["open"], [184])
        self.assertEqual(item["verdict"], gui.VERDICT_HANDOFF)
        self.assertNotIn(item["verdict"], gui.AUTO_VERDICTS)

    def test_self_declared_no_manual_item_is_not_applicable(self):
        path = self.dir / "no-manual.md"
        path.write_text(NO_MANUAL, encoding="utf-8")
        checklist = gui.load_checklist(path)
        record = self.build(tree=TREE_ALL, checklist=checklist, scope=("I",))
        item = self.item(record, "I.1")
        self.assertEqual(item["verdict"], gui.VERDICT_NA)
        self.assertIsNone(item["handoff"])

    def test_checked_item_needs_no_handoff(self):
        record = self.build(tree=TREE_ALL)
        item = self.item(record, "AG.1")
        self.assertEqual(item["verdict"], gui.VERDICT_CHECKED)
        self.assertIsNone(item["handoff"])


class HandoffTests(Harness):
    def handoff_item(self, record, identity="S.1"):
        return self.item(record, identity)["handoff"]

    def test_handoff_carries_evidence_steps_and_tickets(self):
        record = self.build(tree=TREE_ALL)
        handoff = self.handoff_item(record)
        self.assertGreaterEqual(len(handoff["steps"]), 2)
        self.assertIn(184, handoff["tickets"]["open"])
        self.assertIn("S 节 S.1", handoff["manual_test_item"])
        self.assertTrue(handoff["evidence"]["checklist_line"].startswith("- [ ]"))
        self.assertEqual(handoff["evidence"]["tree_sha256"], record["observation"]["tree"]["sha256"])
        self.assertTrue(self.check(record, "handoff_complete")["pass"])

    def test_unreadable_handoff_evidence_keeps_the_na_reason(self):
        record = self.build(status=gui.NOT_RUN, reason="no window")
        handoff = self.handoff_item(record)
        self.assertIsNone(handoff["evidence"]["tree_sha256"])
        self.assertTrue(handoff["evidence"]["a11y_status"].startswith(gui.NA_PREFIX))
        self.assertTrue(self.check(record, "handoff_complete")["pass"])

    def test_pointer_naming_the_wrong_section_is_red(self):
        record = self.build(tree=TREE_ALL)
        handoff = self.handoff_item(record)
        handoff["manual_test_item"] = "docs/manual-test-checklist.md · A 节 S.1「hover」"
        checks = gui.acceptance_checks(record, self.known)
        broken = next(c for c in checks if c["id"] == "handoff_complete")
        self.assertFalse(broken["pass"])
        self.assertIn("manual_test_item.name", broken["detail"])

    def test_handoff_without_a_ticket_number_is_red(self):
        path = self.dir / "no-ticket.md"
        path.write_text(NO_TICKET, encoding="utf-8")
        checklist = gui.load_checklist(path)
        record = self.build(tree=TREE_ALL, checklist=checklist, scope=("I",), issues=())
        handoff = self.item(record, "I.1")["handoff"]
        self.assertEqual(handoff["tickets"]["referenced"], [])
        check = self.check(record, "handoff_complete")
        self.assertFalse(check["pass"])
        self.assertIn("tickets", check["detail"])


class ManualNeverAutoTests(Harness):
    def test_all_manual_categories_are_detected(self):
        cases = {
            "hover": "hover 打开 / 移入延迟",
            "drag": "拖动手感 / 双击复位",
            "pointer": "点抽屉外部收起",
            "hotkey": "全局热键录制",
            "keyboard": "键盘与 ARIA / Tab 聚焦",
            "selection": "选中文本后复制",
            "colour": "浅色 / 深色主题可读",
            "animation": "抽屉退场动画时长",
            "visual": "表头 sticky 不遮挡",
        }
        for category, title in cases.items():
            found = [rule.category for rule in gui.classify_manual(title)]
            self.assertIn(category, found, title)

    def test_no_manual_item_is_ever_auto_verified(self):
        record = self.build(tree=TREE_ALL)
        manual = [item for item in record["items"] if item["manual_categories"]]
        self.assertGreater(len(manual), 10)
        self.assertEqual([i["identity"] for i in manual if i["verdict"] in gui.AUTO_VERDICTS], [])
        self.assertTrue(self.check(record, "manual_never_auto")["pass"])

    def test_flipping_a_manual_item_red_breaks_the_check(self):
        record = self.build(tree=TREE_ALL)
        item = self.item(record, "M.1")
        item["verdict"] = gui.VERDICT_AUTO_PASS
        item["a11y"]["status"] = "pass"
        item["a11y"]["scope"] = "auto"
        checks = gui.acceptance_checks(record, self.known)
        broken = next(c for c in checks if c["id"] == "manual_never_auto")
        self.assertFalse(broken["pass"])
        self.assertIn("M.1", broken["detail"])


class ObservationTests(Harness):
    def test_not_run_on_posix_is_honest_and_exits_zero(self):
        record = self.build(status=gui.NOT_RUN, reason="orca CLI not found")
        self.assertIsNone(record["observation"]["tree"])
        self.assertEqual(record["observation"]["captured_at"], None)
        self.assertEqual(record["summary"]["a11y_read"], 0)
        self.assertEqual(record["summary"]["a11y_na"], record["summary"]["items_total"])
        self.assertTrue(self.check(record, "observation_honest")["pass"])
        self.assertEqual(gui.exit_code(record), 0)

    def test_not_run_on_windows_exits_one(self):
        record = self.build(status=gui.NOT_RUN, reason="no window")
        record["observation"]["host_os"] = "nt"
        self.assertEqual(gui.exit_code(record), 1)

    def test_verified_without_a_tree_is_red(self):
        record = self.build(status=gui.VERIFIED, reason=None)
        self.assertFalse(self.check(record, "observation_honest")["pass"])
        self.assertEqual(gui.exit_code(record), 1)

    def test_auto_reads_and_evidence_reads_are_counted_separately(self):
        record = self.build(tree=TREE_ALL)
        summary = record["summary"]
        self.assertEqual(
            summary["a11y_read"], summary["auto_pass"] + summary["auto_fail"]
        )
        self.assertGreater(summary["a11y_evidence"], 0)
        self.assertEqual(
            summary["a11y_read"] + summary["a11y_evidence"] + summary["a11y_na"],
            summary["items_total"],
        )

    def test_tree_hash_is_computed_from_the_observed_text(self):
        first = self.build(tree=TREE_ALL)
        second = self.build(tree=TREE_SHUFFLED)
        self.assertNotEqual(
            first["observation"]["tree"]["sha256"], second["observation"]["tree"]["sha256"]
        )
        self.assertEqual(
            first["observation"]["tree"]["sha256"], gui.sha256_text(TREE_ALL)
        )

    def test_failed_check_makes_exit_nonzero(self):
        record = self.build(tree=TREE_ALL)
        record["checks"].append({"id": "forced", "pass": False, "detail": "red"})
        self.assertEqual(gui.exit_code(record), 1)


class AdapterObservationTests(unittest.TestCase):
    def live(self):
        return gui.a11y_module()

    def adapter(self, answer):
        class Fake:
            def read_state(self, app):
                if isinstance(answer, BaseException):
                    raise answer
                return answer
        return Fake()

    def test_unavailable_adapter_becomes_not_run(self):
        obs = gui.observe(self.adapter(self.live().AdapterUnavailable("no window")))
        self.assertEqual(obs.status, gui.NOT_RUN)
        self.assertIsNone(obs.tree_text)
        self.assertEqual(gui.observation_record(obs)["tree"], None)

    def test_contract_error_becomes_error(self):
        obs = gui.observe(self.adapter(self.live().AdapterContractError("bad rect")))
        self.assertEqual(obs.status, gui.ERROR)
        self.assertEqual(gui.observation_record(obs)["tree"], None)

    def test_empty_tree_is_a_contract_failure(self):
        raw = self.live().RawSnapshot(tree_text="   ", window=None, screenshot_path=None)
        obs = gui.observe(self.adapter(raw))
        self.assertEqual(obs.status, gui.ERROR)

    def test_verified_read_keeps_tree_and_window(self):
        raw = self.live().RawSnapshot(
            tree_text="application rstxt-app\n  分隔条 调整搜索结果区与预览区宽度",
            window={"x": 1, "y": 2, "width": 3, "height": 4},
            screenshot_path="/tmp/shot.png",
        )
        obs = gui.observe(self.adapter(raw))
        record = gui.observation_record(obs)
        self.assertEqual(obs.status, gui.VERIFIED)
        self.assertEqual(record["tree"]["sha256"], gui.sha256_text(raw.tree_text))
        self.assertEqual(record["window"], {"x": 1, "y": 2, "width": 3, "height": 4})
        self.assertIsNotNone(record["captured_at"])


class ArtifactTests(Harness):
    def test_artifact_lines_parse_and_report_computed_numbers(self):
        record = self.build(tree=TREE_ALL)
        parsed = run_mod.parse_artifacts("\n".join(gui.artifact_lines(record)))
        self.assertEqual(parsed["gui"]["summary"]["items_total"], len(record["items"]))
        self.assertEqual(parsed["gui"]["summary"]["auto_pass"], record["summary"]["auto_pass"])
        self.assertEqual(parsed["gui"]["check"]["sections_covered"]["result"], "pass")
        self.assertEqual(
            parsed["gui"]["observation"]["tree_sha256"], gui.sha256_text(TREE_ALL)
        )
        self.assertIn("S", parsed["gui"]["handoff"])

    def test_evidence_records_feed_the_checklist_page(self):
        record = self.build(tree=TREE_ALL)
        evidence = self.dir / "evidence.json"
        evidence.write_text(
            json.dumps(gui.evidence_records(record), ensure_ascii=False), encoding="utf-8"
        )
        loaded = checklist_web.load_evidence([evidence])
        self.assertEqual(len(loaded), len(record["items"]))
        first = loaded[0]
        self.assertEqual(first.item, record["items"][0]["identity"])
        self.assertEqual(first.status, record["items"][0]["verdict"])

    def test_handoff_steps_are_real_text_in_artifact_and_evidence(self):
        """A hand-off must tell a human what to do, not just how many steps."""
        record = self.build(tree=TREE_ALL)
        handoff = self.item(record, "S.1")["handoff"]
        steps = handoff["steps"]
        self.assertIsInstance(steps, list)
        self.assertGreaterEqual(len(steps), 2)
        self.assertTrue(all(isinstance(step, str) for step in steps))
        action = next(step for step in steps if "指针停住" in step)
        expectation = next(step for step in steps if "120ms" in step)

        parsed = run_mod.parse_artifacts("\n".join(gui.artifact_lines(record)))
        # parse_artifacts splits keys on ".", so the identity S.1 nests as
        # gui -> handoff -> S -> 1.
        node = parsed["gui"]["handoff"]
        for part in "S.1".split("."):
            node = node[part]
        artifact = json.loads(node)
        self.assertIsInstance(artifact["steps"], list)
        self.assertNotIsInstance(artifact["steps"], int)
        self.assertEqual(artifact["steps"], steps)
        self.assertIn(action, artifact["steps"])
        self.assertIn(expectation, artifact["steps"])
        self.assertEqual(artifact["steps_count"], len(steps))

        evidence_records = gui.evidence_records(record)
        evidence = self.dir / "evidence-steps.json"
        evidence.write_text(
            json.dumps(evidence_records, ensure_ascii=False), encoding="utf-8"
        )
        record_for_s1 = next(rec for rec in evidence_records if rec["item"] == "S.1")
        self.assertEqual(record_for_s1["steps"], steps)
        loaded = checklist_web.load_evidence([evidence])
        rendered = next(rec for rec in loaded if rec.item == "S.1")
        step_rows = [value for key, value in rendered.values if key == "steps"]
        self.assertEqual(len(step_rows), 1)
        self.assertEqual(json.loads(step_rows[0]), steps)
        self.assertTrue(self.check(record, "manual_never_auto")["pass"])

    def test_the_slice_never_writes_the_checklist(self):
        before = self.path.read_bytes()
        self.build(tree=TREE_ALL)
        self.build(status=gui.NOT_RUN, reason="no window")
        self.assertEqual(self.path.read_bytes(), before)

    def test_main_with_issue_fixture_produces_artifacts_and_exit_zero(self):
        issues = self.dir / "issues.json"
        issues.write_text(json.dumps(OPEN_ISSUES), encoding="utf-8")
        out = self.dir / "record.json"
        evidence_out = self.dir / "evidence.json"
        original = sys.stdout
        import io

        buffer = io.StringIO()
        sys.stdout = buffer
        try:
            code = gui.main(
                [
                    "--checklist",
                    str(self.path),
                    "--issues",
                    str(issues),
                    "--orca-cli",
                    str(self.dir / "missing-orca"),
                    "--out",
                    str(out),
                    "--evidence-out",
                    str(evidence_out),
                ]
            )
        finally:
            sys.stdout = original
        self.assertEqual(code, 0)
        self.assertTrue(buffer.getvalue().startswith(gui.ARTIFACT_PREFIX))
        self.assertTrue(out.exists())
        record = json.loads(out.read_text(encoding="utf-8"))
        self.assertEqual(
            len(checklist_web.load_evidence([evidence_out])), len(record["items"])
        )

    def test_malformed_issue_fixture_exits_two(self):
        bad = self.dir / "bad.json"
        bad.write_text("not json", encoding="utf-8")
        original = sys.stderr
        import io

        buffer = io.StringIO()
        sys.stderr = buffer
        try:
            code = gui.main(["--checklist", str(self.path), "--issues", str(bad)])
        finally:
            sys.stderr = original
        self.assertEqual(code, 2)
        self.assertIn("tracker", buffer.getvalue())

    def test_scope_flag_rejects_l_with_exit_two(self):
        original = sys.stderr
        import io

        buffer = io.StringIO()
        sys.stderr = buffer
        try:
            code = gui.main(["--checklist", str(self.path), "--issues", "/dev/null", "--section", "L"])
        finally:
            sys.stderr = original
        self.assertEqual(code, 2)
        self.assertIn("L", buffer.getvalue())

    def test_scope_flag_rejects_aa_with_exit_two(self):
        original = sys.stderr
        import io

        buffer = io.StringIO()
        sys.stderr = buffer
        try:
            code = gui.main(["--checklist", str(self.path), "--issues", "/dev/null", "--section", "AA"])
        finally:
            sys.stderr = original
        self.assertEqual(code, 2)
        self.assertIn("AA", buffer.getvalue())


class RealChecklistTests(unittest.TestCase):
    """Drift guard: the real checklist must still cover all 17 scoped sections."""

    def setUp(self) -> None:
        self.checklist = gui.load_checklist(ROOT / "docs" / "manual-test-checklist-archive.md")
        self.known = {item.identity: item.section for item in self.checklist.items}

    def test_all_scope_sections_exist_and_are_not_gaps(self):
        record = gui.build_record(
            self.checklist,
            set(),
            gui.SCOPE_SECTIONS,
            observation(status=gui.NOT_RUN, reason="test fixture: no window"),
            {"source": "fixture", "open_exec_tickets": 0},
        )
        record["checks"] = gui.acceptance_checks(record, self.known)
        coverage = {s["letter"]: s["coverage"] for s in record["sections"]}
        self.assertEqual(
            [letter for letter, value in coverage.items() if value in ("missing", "gap", "empty")],
            [],
        )
        self.assertGreaterEqual(record["summary"]["items_total"], 70)
        self.assertTrue(next(c for c in record["checks"] if c["id"] == "sections_covered")["pass"])
        self.assertTrue(next(c for c in record["checks"] if c["id"] == "handoff_complete")["pass"])

    def test_every_scope_section_has_an_assertion_or_a_manual_reason(self):
        for letter in gui.SCOPE_SECTIONS:
            spec = gui.SECTION_SPECS[letter]
            self.assertTrue(
                spec.readable or spec.manual_reason,
                f"{letter} 既无 a11y 断言也无显式 N/A 原因",
            )


if __name__ == "__main__":
    unittest.main()
