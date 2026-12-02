#!/usr/bin/env python3
"""Suite scenario 08 — GUI A–AN coverage expansion (#243).

    python3 scripts/suite/gui_coverage.py [--section I] [--sections I-U,AB-AG]
        [--checklist PATH] [--issues FILE] [--app rstxt-app] [--orca-cli PATH]
        [--out record.json] [--evidence-out evidence.json] [--json]

The command answers one question per checklist section: for every GUI item in
scope, is there a real accessibility-tree signal that can decide it, or must a
human take it over? It reads the checklist through the one parser the checklist
page uses (`checklist_web.load_checklist`), resolves still-OPEN execution
tickets through the same tracker reader as `coverage.py`, and reads the running
window through the same read-only Orca adapter as `a11y_seam.py`.

Scope (owned by #243)
---------------------
    I J K M N O P Q R S T U          ("I–U" minus L)
    AB AC AD AE AG                   ("AB–AG")

AA belongs to no slice and is explicitly refused (it was an out-of-scope
addition). L and E belong to #244; V–Y and AH–AN belong to #242. They are
never touched, and the record carries a scope check that proves it.

Item verdicts (there is deliberately no checkbox write)
-------------------------------------------------------
    already_checked  the human already ticked this line; evidence is attached
                     but nothing is handed off
    auto_pass        non-OPEN ticket, item bound to an a11y assertion, tree read
                     and satisfied
    auto_fail        non-OPEN ticket, item bound to an a11y assertion, an
                     observed forbidden state was found (e.g. the busy panel
                     also shows 「所有文件都已进入索引」)
    open             the a11y signal could not be read (no adapter, no window,
                     panel closed, English UI, value not shown); the item stays
                     OPEN and is handed to a human — never guessed as passed
    handoff          a still-OPEN execution ticket, or a gesture/visual/timing
                     claim (hover, drag, double-click, global hotkey, keyboard
                     focus, text selection, colour contrast, animation,
                     wrapping/sticky/cropping), or an item with no a11y
                     assertion. Always carries evidence, steps and tickets.
    not_applicable   the item declares itself a non-manual item (e.g. 「本阶段
                     无手测项」); the ticket's closure stays with the
                     coordinator, the suite only records the declaration.

Acceptance checks are computed from the observation, never asserted as
constants: section coverage, non-OPEN handling, handoff completeness and the
"manual gestures are never reported as auto-verified" rule are re-derived from
the item records on every run and printed as `gui.check.<id>`.

Honesty boundaries
------------------
* Only the current a11y tree is observed. A control inside a closed drawer is
  unreadable, not failed: the item stays OPEN.
* Token matching is literal and Chinese-UI based (the checklist language).
  An English UI yields `orca: N/A（未在 a11y 树中找到 …）` and keeps the item
  OPEN — fail closed, never a false pass.
* `auto_pass` / `auto_fail` judge the bound a11y assertion only — never the whole
  checkbox. The suite flips nothing, and each section's `residual` names the
  steps a human still has to judge.
* No clicks, typing, hover, drag or key synthesis; no window launch; no
  screenshot is required (the seam in #239 owns screenshots).
* No checklist write, no checkbox flip, no ticket closure, no DataDir access.

Exit codes: 0 record produced (and no acceptance check failed) — `not_run` on a
non-Windows host is honest, not a failure; 1 acceptance check failed, adapter
contract error, or `not_run` on Windows where the window is expected; 2 usage,
checklist or tracker error.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import re
import sys
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Iterable, Mapping, Sequence

SCHEMA = "rstxt-suite/gui-coverage/v1"
ROOT = Path(__file__).resolve().parents[2]
DEFAULT_CHECKLIST = ROOT / "docs" / "manual-test-checklist-archive.md"
ARTIFACT_PREFIX = "SUITE_ARTIFACT"
APP = "rstxt-app"
NA_PREFIX = "orca: N/A"
VERIFIED = "verified"
NOT_RUN = "not_run"
ERROR = "error"

# Scope order is deliberate: "I-U" expands to I..U (L excluded), and
# "AB-AG" expands to AB..AG. AA is out of scope and absent from this tuple,
# so both an explicit --section AA and any range touching it are refused.
SCOPE_SECTIONS: tuple[str, ...] = (
    "I", "J", "K", "M", "N", "O", "P", "Q", "R", "S", "T", "U",
    "AB", "AC", "AD", "AE", "AG",
)
EXCLUDED_SECTIONS: tuple[str, ...] = ("E", "L")

VERDICT_CHECKED = "already_checked"
VERDICT_AUTO_PASS = "auto_pass"
VERDICT_AUTO_FAIL = "auto_fail"
VERDICT_OPEN = "open"
VERDICT_HANDOFF = "handoff"
VERDICT_NA = "not_applicable"
AUTO_VERDICTS = frozenset({VERDICT_AUTO_PASS, VERDICT_AUTO_FAIL})

BLIND_SPOTS: tuple[str, ...] = (
    "只读当前 a11y 树：抽屉/浮层/面板没打开时控件读不到，条目保持 OPEN，不按期望值补。",
    "token 按中文界面词表做字面子串匹配；English 界面读不到即 N/A 并保持 OPEN（fail-closed，不猜 PASS）。",
    "hover、拖动、双击、全局热键、键盘焦点、文本选区、配色对比、动画时长、折行/sticky/裁切永不自动判；这些条目只带人工交接。",
    "条目票号只取节标题与条目首行（与 coverage.py 同口径）；正文深处的票号不计。",
    "「非 OPEN」只表示不在 OPEN 执行票列表里；已关票与不存在的票号无法区分。",
    "勾选状态是运行时快照；网页回写（#240）翻勾后需要重跑本切片才能反映。",
    "缺节/空节/无标记条目会在 gui.check.sections_covered 里显式列出，不按「覆盖」处理。",
    "套件不写清单、不翻 checkbox、不关票；本切片只产出证据与交接单。",
)


class GuiCoverageError(RuntimeError):
    """Base class for this slice."""


class UsageError(GuiCoverageError):
    """Bad scope argument, unreadable checklist or tracker."""


# ---------------------------------------------------------------------------
# Read-only imports of the sibling slices — one parser, one tracker, one adapter
# ---------------------------------------------------------------------------

def _load_module(name: str, filename: str) -> Any:
    existing = sys.modules.get(name)
    if existing is not None:
        return existing
    path = Path(__file__).with_name(filename)
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise GuiCoverageError(f"读不到套件模块 {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def checklist_module() -> Any:
    return _load_module("suite_checklist_web", "checklist_web.py")


def tracker_module() -> Any:
    return _load_module("suite_coverage", "coverage.py")


def a11y_module() -> Any:
    return _load_module("suite_a11y_seam", "a11y_seam.py")


def load_checklist(path: Path) -> Any:
    module = checklist_module()
    try:
        return module.load_checklist(Path(path))
    except module.ChecklistWebError as exc:
        raise UsageError(str(exc)) from exc


def load_open_numbers(issues_path: str | None) -> tuple[set[int], dict[str, Any]]:
    """Still-OPEN execution-ticket numbers plus tracker metadata."""
    module = tracker_module()
    if issues_path:
        issues = module.load_issues_file(Path(issues_path))
        source = str(issues_path)
        limit = None
    else:
        issues = module.gh_issues()
        source = "gh issue list --state open"
        try:
            limit = int(module.GH_ISSUE_LIMIT)
        except (AttributeError, TypeError, ValueError):
            limit = None
    exec_issues, excluded = module.split_issues(issues)
    numbers = {issue.number for issue in exec_issues}
    tracker = {
        "source": source,
        "returned": len(issues),
        "limit": limit,
        "truncated": limit is not None and len(issues) >= limit,
        "open_exec_tickets": len(numbers),
        "excluded_issues": len(excluded),
    }
    return numbers, tracker


# ---------------------------------------------------------------------------
# Manual-only classification — gestures and visual claims never auto-judge
# ---------------------------------------------------------------------------

@dataclass(frozen=True)
class ManualRule:
    category: str
    pattern: re.Pattern[str]
    reason: str


MANUAL_RULES: tuple[ManualRule, ...] = (
    ManualRule(
        "hover",
        re.compile(r"hover|悬停|掠过|指针|光标|移入|移出"),
        "hover / 指针停留与移出宽限只能人眼判断",
    ),
    ManualRule(
        "drag",
        re.compile(r"拖动|拖拽|拖到|拖至|跟手|双击|磁吸|pointer\s*capture"),
        "拖动 / 双击 / 磁吸属指针手感",
    ),
    ManualRule(
        "pointer",
        re.compile(r"点击|单击|点一下|点外部|点遮罩|鼠标|触屏|手势|点.{0,6}(外部|遮罩|抽屉)"),
        "点击 / 遮罩 / 触屏手势属指针交互",
    ),
    ManualRule(
        "hotkey",
        re.compile(r"热键|快捷键|组合键|录制|按键|按下"),
        "全局热键与按键录制属系统级输入",
    ),
    ManualRule(
        "keyboard",
        re.compile(r"键盘|Tab\s*聚焦|方向键|箭头|Home/End|Enter|Space|Esc|F3"),
        "键盘焦点与按键路径属输入时序",
    ),
    ManualRule(
        "selection",
        re.compile(r"选区|选中|选择文字|复制"),
        "文本选区状态读不到",
    ),
    ManualRule(
        "colour",
        re.compile(r"配色|对比度|颜色|可读|深色|浅色|主题|徽标|隐形|醒目|--fg"),
        "配色 / 对比度属视觉判断",
    ),
    ManualRule(
        "animation",
        re.compile(r"动画|退场|入场|缓动|时长|过渡|闪烁|对称"),
        "动画方向 / 时长 / 缓动属时序手感",
    ),
    ManualRule(
        "visual",
        re.compile(
            r"观感|折行|换行|截图|抖动|遮挡|贴顶|sticky|裁切|两行|圆角|"
            r"溢出|错位|清晰|字体|行高|跑马灯|进度条|ETA"
        ),
        "折行 / sticky / 裁切 / 观感属渲染几何",
    ),
)


def item_title(headline: str) -> str:
    """The item's bold title, before the em-dash prose (steps live after it)."""
    head, sep, _ = headline.strip().partition(" — ")
    text = head if sep else headline.strip()
    return text.replace("**", "").strip()


def classify_manual(text: str) -> list[ManualRule]:
    """All manual categories whose pattern fires on the item headline."""
    found: list[ManualRule] = []
    for rule in MANUAL_RULES:
        if rule.pattern.search(text):
            found.append(rule)
    return found


# ---------------------------------------------------------------------------
# Static a11y assertion bindings (per section, plus per-item auto claims)
# ---------------------------------------------------------------------------

@dataclass(frozen=True)
class ValueRule:
    """A control value read from the a11y tree by its label."""

    label: str
    lo: int
    hi: int
    why: str = ""


@dataclass(frozen=True)
class Binding:
    """An item-level claim that a11y can decide on its own."""

    key: str
    pattern: re.Pattern[str]
    text: str
    tokens: tuple[tuple[str, ...], ...] = ()
    forbid: tuple[str, ...] = ()
    value: ValueRule | None = None


@dataclass(frozen=True)
class SectionSpec:
    letter: str
    key: str
    assertion: str = ""
    tokens: tuple[tuple[str, ...], ...] = ()
    forbid: tuple[str, ...] = ()
    value: ValueRule | None = None
    bindings: tuple[Binding, ...] = ()
    manual_reason: str = ""
    residual: str = ""

    @property
    def readable(self) -> bool:
        """True when this section exposes a signal a11y can actually read."""
        return bool(self.tokens or self.value)


SPLITTER_LABEL = "调整搜索结果区与预览区宽度"
TOC_LABELS: tuple[tuple[str, ...], ...] = (
    ("扫描根目录",),
    ("排除规则",),
    ("存储位置",),
    ("界面",),
    ("服务",),
)
CAPSULE_LABELS: tuple[tuple[str, ...], ...] = (
    ("名称",),
    ("类型",),
    ("时间",),
    ("清除筛选",),
)

SECTION_SPECS: dict[str, SectionSpec] = {
    "I": SectionSpec(
        letter="I",
        key="i.scrollbar_style",
        manual_reason="滚动条宽度 / 圆角 / 悬停提亮属视觉与指针手感，a11y 树读不到滚动条状态",
    ),
    "J": SectionSpec(
        letter="J",
        key="j.preview_wrap",
        manual_reason="折行 / 滚动锚定 / 跨重启偏好属渲染与状态机，a11y 树读不出折行结果",
    ),
    "K": SectionSpec(
        letter="K",
        key="k.filter_capsules",
        assertion="筛选三胶囊与「清除筛选」按钮在 a11y 树中可见",
        tokens=CAPSULE_LABELS,
        bindings=(
            Binding(
                key="k.capsules_present",
                pattern=re.compile(r"三胶囊与摘要"),
                text="「名称 / 类型 / 时间」三胶囊与「清除筛选」按钮在 a11y 树中可见",
                tokens=CAPSULE_LABELS,
            ),
        ),
        residual="摘要计数、浮层开合、窄屏抽屉仍需人工。",
    ),
    "M": SectionSpec(
        letter="M",
        key="m.splitter_value",
        assertion="分隔条在 a11y 树中可见且 aria-valuenow 在 0–100",
        tokens=((SPLITTER_LABEL,),),
        value=ValueRule(SPLITTER_LABEL, 0, 100, "分隔条比例读数"),
        bindings=(
            Binding(
                key="m.splitter_5050",
                pattern=re.compile(r"启动默认\s*50/50"),
                text="冷启动分隔条 aria-valuenow 在 48–52（约 50/50）",
                tokens=((SPLITTER_LABEL,),),
                value=ValueRule(SPLITTER_LABEL, 48, 52, "冷启动默认比例"),
            ),
        ),
        residual="拖动手感、双击复位、键盘步进、主题三态仍需人工。",
    ),
    "N": SectionSpec(
        letter="N",
        key="n.hotkey_record",
        manual_reason="全局热键录制 / 系统级组合键 / 切窗口唤起不可由 a11y 自动验证",
    ),
    "O": SectionSpec(
        letter="O",
        key="o.hotkey_conflict",
        manual_reason="热键占用探针 / TOCTOU 回滚 / 真实键位不可由 a11y 自动验证",
    ),
    "P": SectionSpec(
        letter="P",
        key="p.toc5",
        assertion="设置 TOC 五个分区标签（扫描根目录 / 排除规则 / 存储位置 / 界面 / 服务）齐全",
        tokens=TOC_LABELS,
        bindings=(
            Binding(
                key="p.toc5",
                pattern=re.compile(r"扫描间隔并入服务分区"),
                text="设置 TOC 五个分区标签齐全",
                tokens=TOC_LABELS,
            ),
        ),
        residual="TOC 顺序 / 折叠重算 / 折叠态保存 / 双语仍需人工。",
    ),
    "Q": SectionSpec(
        letter="Q",
        key="q.drawer_outside",
        manual_reason="点击外部 / 两抽屉同开 / composedPath 判定属指针交互",
    ),
    "R": SectionSpec(
        letter="R",
        key="r.reparse_entry",
        assertion="「重新解析本组」按钮与「解析失败」组在 a11y 树中可见",
        tokens=(("重新解析本组",), ("解析失败",)),
        residual="批量提交次数 / Busy 文案 / 分组入口缺失 / 行动条醒目度仍需人工。",
    ),
    "S": SectionSpec(
        letter="S",
        key="s.capsule_hover",
        manual_reason="hover / 移入延迟 / 移出宽限 / 6px 缝隙 / pin 软环属指针手感",
    ),
    "T": SectionSpec(
        letter="T",
        key="t.theme_fg",
        manual_reason="配色 / 对比度 / 深浅主题可读性属视觉对比度判断",
    ),
    "U": SectionSpec(
        letter="U",
        key="u.busy_text",
        assertion="扫描中的「正在扫描，请稍后再试」可见，且不出现「所有文件都已进入索引」假象",
        tokens=(("正在扫描，请稍后再试",),),
        forbid=("所有文件都已进入索引",),
        bindings=(
            Binding(
                key="u.busy_panel",
                pattern=re.compile(r"扫描中打开未索引面板"),
                text="Busy 面板只显示「正在扫描，请稍后再试」，不同时出现「所有文件都已进入索引」",
                tokens=(("正在扫描，请稍后再试",),),
                forbid=("所有文件都已进入索引",),
            ),
        ),
        residual="扫描结束后恢复真实计数 / 五个分组 chip 仍需人工。",
    ),
    "AB": SectionSpec(
        letter="AB",
        key="ab.excel_limit",
        manual_reason="50 MiB 边界入库属 DataDir 接缝；超限提示的可见性与 WPS 建议属面板渲染",
    ),
    "AC": SectionSpec(
        letter="AC",
        key="ac.fail_detail",
        manual_reason="两行裁切 / 换行 / 窄窗按钮遮挡属渲染几何",
    ),
    "AD": SectionSpec(
        letter="AD",
        key="ad.sticky_header",
        manual_reason="sticky 表头 / 交叉单元格遮挡 / 滚动位置属渲染几何",
    ),
    "AE": SectionSpec(
        letter="AE",
        key="ae.progress",
        manual_reason="进度条形态 / 比例 / ETA / 取消手感属时序与视觉，a11y 读不到填充比例",
    ),
    "AG": SectionSpec(
        letter="AG",
        key="ag.drawer_exit",
        manual_reason="退场动画方向 / 时长 / 缓动 / 竞态手感属动画",
    ),
}


# ---------------------------------------------------------------------------
# Observation: one read-only snapshot, computed never invented
# ---------------------------------------------------------------------------

@dataclass(frozen=True)
class Observation:
    status: str
    reason: str | None = None
    tree_text: str | None = None
    window: Mapping[str, Any] | None = None
    host_os: str | None = None
    platform: str | None = None
    app: str = APP
    orca_cli: str = ""
    captured_at: str | None = None


def utc_now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds")


def sha256_text(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def observation_record(obs: Observation) -> dict[str, Any]:
    """Public observation block; a tree hash exists only for a real read."""
    tree = None
    if isinstance(obs.tree_text, str) and obs.tree_text.strip():
        tree = {
            "lines": len([line for line in obs.tree_text.splitlines() if line.strip()]),
            "chars": len(obs.tree_text),
            "sha256": sha256_text(obs.tree_text),
        }
    return {
        "status": obs.status,
        "reason": obs.reason,
        "app": obs.app,
        "host_os": obs.host_os if obs.host_os is not None else os.name,
        "platform": obs.platform or a11y_module().platform_label(),
        "orca_cli": obs.orca_cli,
        "captured_at": obs.captured_at if tree else None,
        "tree": tree,
        "window": dict(obs.window) if isinstance(obs.window, Mapping) else None,
    }


def observe(adapter: Any, *, app: str = APP, cli_label: str = "") -> Observation:
    """One fresh read through the #239 adapter; never guesses a tree."""
    a11y = a11y_module()
    base = {
        "host_os": os.name,
        "platform": a11y.platform_label(),
        "app": app,
        "orca_cli": cli_label,
    }
    if adapter is None:
        return Observation(
            status=NOT_RUN,
            reason="orca CLI not found (set ORCA_CLI_COMMAND or install orca-ide/orca)",
            **base,
        )
    try:
        raw = adapter.read_state(app)
    except a11y.AdapterUnavailable as exc:
        return Observation(status=NOT_RUN, reason=str(exc), **base)
    except a11y.AdapterContractError as exc:
        return Observation(status=ERROR, reason=str(exc), **base)
    except Exception as exc:  # adapter trouble must end in an honest record
        return Observation(status=ERROR, reason=f"adapter failed: {exc}", **base)
    tree = getattr(raw, "tree_text", None)
    if not isinstance(tree, str) or not tree.strip():
        return Observation(status=ERROR, reason="a11y tree is empty", **base)
    window = getattr(raw, "window", None)
    return Observation(
        status=VERIFIED,
        tree_text=tree,
        window=window if isinstance(window, Mapping) else None,
        captured_at=utc_now(),
        **base,
    )


# ---------------------------------------------------------------------------
# Assertion evaluation
# ---------------------------------------------------------------------------

def _evaluate(
    tree: str,
    tokens: Sequence[Sequence[str]],
    forbid: Sequence[str],
    value: ValueRule | None,
) -> dict[str, Any]:
    """Read one assertion from a real tree.

    Missing signals are *unreadable* (the panel is probably closed), never a
    failure; only an observed forbidden state is a violation. An out-of-range
    value is also unreadable — a moved splitter must not masquerade as a
    failing cold start.
    """
    observed: dict[str, Any] = {
        "tree_sha256": sha256_text(tree),
        "tree_lines": len([line for line in tree.splitlines() if line.strip()]),
    }
    found: list[str] = []
    missing: list[str] = []
    for group in tokens:
        hit = next((token for token in group if token in tree), None)
        if hit is None:
            missing.append(group[0])
        else:
            found.append(hit)
    observed["tokens_found"] = found
    observed["tokens_missing"] = missing

    forbidden_found = [token for token in forbid if token in tree]
    observed["forbidden_found"] = forbidden_found

    reading: int | None = None
    out_of_range = False
    if value is not None:
        reading = a11y_module().read_aria_valuenow(tree, value.label)
        observed["value_label"] = value.label
        observed["value"] = reading
        observed["value_range"] = [value.lo, value.hi]
        out_of_range = reading is not None and not (value.lo <= reading <= value.hi)

    reasons: list[str] = []
    if missing:
        reasons.append("未在 a11y 树中找到 " + " / ".join(missing) + "（面板或控件可能未打开）")
    if value is not None and reading is None:
        reasons.append(f"未读到「{value.label}」的 aria-valuenow")
    if out_of_range:
        reasons.append(
            f"「{value.label}」当前读数为 {reading}，不在 {value.lo}–{value.hi}"
            + (f"（{value.why}）" if value.why else "")
        )
    # A forbidden token only counts when the asserting anchor is actually
    # present; otherwise it is just unrelated text on a different screen and
    # the honest verdict is "unreadable", not a failure.
    if reasons:
        return {"status": None, "reason": "；".join(reasons), "observed": observed, "violations": []}
    if forbidden_found:
        return {
            "status": "fail",
            "reason": "观察到禁止状态：" + " / ".join(forbidden_found),
            "observed": observed,
            "violations": forbidden_found,
        }
    return {"status": "pass", "reason": None, "observed": observed, "violations": []}


def _na(reason: str) -> str:
    return f"{NA_PREFIX}（{reason}）"


def _clean(text: Any) -> str:
    return str(text).replace("\t", " ").replace("\r", " ").replace("\n", " ")


def _clip(text: str, limit: int = 40) -> str:
    text = text.strip()
    return text if len(text) <= limit else text[: limit - 1] + "…"


def _pointer(item: Any) -> str:
    return (
        f"docs/manual-test-checklist-archive.md · {item.section} 节 {item.identity}"
        f"「{_clip(item.headline)}」"
    )


# ---------------------------------------------------------------------------
# Record building
# ---------------------------------------------------------------------------

def _section_items(checklist: Any, letter: str) -> tuple[Any, ...]:
    return checklist.section_items(letter)


def _item_refs(section_title: str, headline: str) -> tuple[int, ...]:
    tracker = tracker_module()
    return tracker.merge_refs(
        tracker.ticket_refs(section_title), tracker.ticket_refs(headline)
    )


def _self_declared_skip(item: Any) -> str | None:
    """Reason when the item says it has no hands-on verification at all."""
    text = item.headline + "\n" + "\n".join(item.body)
    if "无手测项" in text:
        return "条目自述本阶段无手测项（判定能力以单测为准）"
    return None


def build_item(
    item: Any,
    section: Any,
    spec: SectionSpec,
    open_numbers: set[int],
    obs: Observation,
) -> dict[str, Any]:
    refs = _item_refs(section.title, item.headline)
    open_refs = [number for number in refs if number in open_numbers]
    title = item_title(item.headline)
    manual = classify_manual(title)
    binding = next(
        (candidate for candidate in spec.bindings if candidate.pattern.search(title)),
        None,
    )
    target = binding if binding is not None else spec

    tree = obs.tree_text
    if target is spec and not spec.readable:
        # No section assertion: the a11y slot can only be an explicit N/A.
        if spec.manual_reason:
            reason = spec.manual_reason
        elif manual:
            reason = "；".join(rule.reason for rule in manual)
        else:
            reason = None
        status = _na(reason) if reason else None
        result = {"status": None, "reason": reason, "observed": {}, "violations": []}
    elif tree is None:
        reason = obs.reason or "未读取 a11y 树"
        status = _na(reason)
        result = {"status": None, "reason": reason, "observed": {}, "violations": []}
    else:
        result = _evaluate(tree, target.tokens, target.forbid, target.value)
        if result["status"] is None:
            reason = result["reason"] or "读不到断言"
            status = _na(reason)
        else:
            status = result["status"]
            reason = result["reason"]

    a11y = {
        "key": target.key,
        "text": getattr(target, "text", "") or spec.assertion,
        "status": status,
        "reason": reason,
        "observed": result["observed"],
        "auto_binding": binding is not None,
        "residual": spec.residual,
    }

    skip = _self_declared_skip(item)
    verdict: str
    handoff_reason: str | None = None
    if skip is not None:
        verdict = VERDICT_NA
        handoff_reason = None
    elif item.checked:
        verdict = VERDICT_CHECKED
    elif open_refs:
        verdict = VERDICT_HANDOFF
        handoff_reason = "关联仍 OPEN 的执行票 #" + "/#".join(str(n) for n in open_refs)
        if manual:
            handoff_reason += "；且属人工项：" + "、".join(rule.reason for rule in manual)
    elif manual:
        verdict = VERDICT_HANDOFF
        handoff_reason = "人工项：" + "、".join(rule.reason for rule in manual)
    elif binding is None:
        verdict = VERDICT_HANDOFF
        handoff_reason = "无可自动判定的 a11y 断言" + (
            f"（本节断言：{spec.assertion}）" if spec.assertion else ""
        )
    elif result["status"] == "pass":
        verdict = VERDICT_AUTO_PASS
    elif result["status"] == "fail":
        verdict = VERDICT_AUTO_FAIL
        handoff_reason = "a11y 自动判定失败：" + (reason or "观察到禁止状态")
    else:
        verdict = VERDICT_OPEN
        handoff_reason = "读不到 a11y 信号，保持 OPEN：" + (reason or "未读取")

    # A readable section signal on a non-auto item is evidence for the human,
    # never an automatic verdict; the prefix keeps that distinction visible in
    # the record and in the checklist page.
    if verdict not in AUTO_VERDICTS and status in ("pass", "fail"):
        status = f"evidence_{status}"
        a11y["status"] = status
    a11y["scope"] = "auto" if verdict in AUTO_VERDICTS else (
        "evidence_only" if status in ("pass", "fail", "evidence_pass", "evidence_fail") else "none"
    )

    handoff = None
    if verdict in (VERDICT_HANDOFF, VERDICT_OPEN, VERDICT_AUTO_FAIL):
        steps = [_clean(item.headline)] + [
            line.strip() for line in item.body if line.strip()
        ]
        handoff = {
            "reason": handoff_reason,
            "tickets": {"referenced": list(refs), "open": list(open_refs)},
            "steps": steps,
            "evidence": {
                "a11y_status": status,
                "a11y_key": target.key,
                "tree_sha256": (observation_record(obs).get("tree") or {}).get("sha256"),
                "window": dict(obs.window) if isinstance(obs.window, Mapping) else None,
                "captured_at": obs.captured_at if obs.tree_text else None,
                "checklist_line": item.raw_line.rstrip("\r\n"),
                "command": f"python3 scripts/suite/gui_coverage.py --section {item.section}",
            },
            "manual_test_item": _pointer(item),
        }

    return {
        "identity": item.identity,
        "section": item.section,
        "ordinal": item.ordinal,
        "checked": bool(item.checked),
        "headline": item.headline.strip(),
        "tickets": {"referenced": list(refs), "open": list(open_refs)},
        "manual_categories": [rule.category for rule in manual],
        "manual_reasons": [rule.reason for rule in manual],
        "verdict": verdict,
        "reason": handoff_reason,
        "handoff": handoff,
        "a11y": a11y,
    }


def _section_record(
    checklist: Any,
    letter: str,
    spec: SectionSpec,
    items: list[dict[str, Any]],
) -> dict[str, Any]:
    section = checklist.section(letter)
    if section is None:
        return {
            "letter": letter,
            "title": None,
            "present": False,
            "coverage": "missing",
            "items_total": 0,
            "items_checked": 0,
            "auto_pass": 0,
            "auto_fail": 0,
            "open": 0,
            "handoff": 0,
            "not_applicable": 0,
            "assertion_key": spec.key,
            "assertion": spec.assertion,
            "manual_reason": spec.manual_reason,
            "residual": spec.residual,
            "unmarked_items": [],
        }
    unmarked = [
        item["identity"]
        for item in items
        if item["verdict"] not in (VERDICT_CHECKED, VERDICT_NA)
        and not item["a11y"]["status"]
    ]
    if not items:
        coverage = "empty"
    elif all(item["checked"] for item in items):
        coverage = "checked"
    elif spec.readable:
        coverage = "assertion"
    elif unmarked:
        coverage = "gap"
    else:
        coverage = "handoff"
    return {
        "letter": letter,
        "title": section.title,
        "present": True,
        "coverage": coverage,
        "items_total": len(items),
        "items_checked": sum(1 for item in items if item["checked"]),
        "auto_pass": sum(1 for item in items if item["verdict"] == VERDICT_AUTO_PASS),
        "auto_fail": sum(1 for item in items if item["verdict"] == VERDICT_AUTO_FAIL),
        "open": sum(1 for item in items if item["verdict"] == VERDICT_OPEN),
        "handoff": sum(1 for item in items if item["verdict"] == VERDICT_HANDOFF),
        "not_applicable": sum(1 for item in items if item["verdict"] == VERDICT_NA),
        "assertion_key": spec.key,
        "assertion": spec.assertion,
        "manual_reason": spec.manual_reason,
        "residual": spec.residual,
        "unmarked_items": unmarked,
    }


def build_record(
    checklist: Any,
    open_numbers: Iterable[int],
    scope: Sequence[str],
    obs: Observation,
    tracker: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    open_numbers = set(open_numbers)
    sections: list[dict[str, Any]] = []
    items: list[dict[str, Any]] = []
    for letter in scope:
        spec = SECTION_SPECS[letter]
        section = checklist.section(letter)
        built: list[dict[str, Any]] = []
        if section is not None:
            for item in _section_items(checklist, letter):
                built.append(build_item(item, section, spec, open_numbers, obs))
        items.extend(built)
        sections.append(_section_record(checklist, letter, spec, built))

    summary = {
        "scope_sections": len(scope),
        "items_total": len(items),
        "items_checked": sum(1 for item in items if item["checked"]),
        "items_open_ticket": sum(1 for item in items if item["tickets"]["open"]),
        "items_manual": sum(1 for item in items if item["manual_categories"]),
        "items_a11y_bound": sum(1 for item in items if item["a11y"]["auto_binding"]),
        "auto_pass": sum(1 for item in items if item["verdict"] == VERDICT_AUTO_PASS),
        "auto_fail": sum(1 for item in items if item["verdict"] == VERDICT_AUTO_FAIL),
        "open": sum(1 for item in items if item["verdict"] == VERDICT_OPEN),
        "handoff": sum(1 for item in items if item["verdict"] == VERDICT_HANDOFF),
        "already_checked": sum(1 for item in items if item["verdict"] == VERDICT_CHECKED),
        "not_applicable": sum(1 for item in items if item["verdict"] == VERDICT_NA),
        "sections_assertion": sum(1 for s in sections if s["coverage"] == "assertion"),
        "sections_handoff": sum(1 for s in sections if s["coverage"] == "handoff"),
        "sections_checked": sum(1 for s in sections if s["coverage"] == "checked"),
        "sections_empty": sum(1 for s in sections if s["coverage"] == "empty"),
        "sections_missing": sum(1 for s in sections if s["coverage"] == "missing"),
        "sections_gap": sum(1 for s in sections if s["coverage"] == "gap"),
        # Automatic readings and evidence-only readings are counted apart so a
        # manual item's section evidence can never inflate the auto count.
        "a11y_read": sum(
            1 for item in items if item["a11y"]["status"] in ("pass", "fail")
        ),
        "a11y_evidence": sum(
            1
            for item in items
            if item["a11y"]["status"] in ("evidence_pass", "evidence_fail")
        ),
        "a11y_na": sum(
            1
            for item in items
            if isinstance(item["a11y"]["status"], str)
            and item["a11y"]["status"].startswith(NA_PREFIX)
        ),
        "a11y_unmarked": sum(1 for item in items if not item["a11y"]["status"]),
    }

    return {
        "schema": SCHEMA,
        "generated_at": utc_now(),
        "checklist": str(getattr(checklist, "path", DEFAULT_CHECKLIST)),
        "scope": {
            "letters": list(scope),
            "excluded": list(EXCLUDED_SECTIONS),
            "note": "L/E 归 #244；V–Y 与 AH–AN 归 #242；本切片只读不写。",
        },
        "tracker": dict(tracker or {}),
        "observation": observation_record(obs),
        "sections": sections,
        "items": items,
        "summary": summary,
        "blind_spots": list(BLIND_SPOTS),
    }


# ---------------------------------------------------------------------------
# Acceptance checks — computed from the record, never asserted as constants
# ---------------------------------------------------------------------------

def acceptance_checks(
    record: Mapping[str, Any], known_items: Mapping[str, str] | None = None
) -> list[dict[str, Any]]:
    items = list(record.get("items") or [])
    sections = list(record.get("sections") or [])
    checks: list[dict[str, Any]] = []

    missing = [s["letter"] for s in sections if s["coverage"] == "missing"]
    gaps = [s["letter"] for s in sections if s["coverage"] == "gap"]
    checks.append(
        {
            "id": "sections_covered",
            "pass": not missing and not gaps,
            "detail": (
                f"scope={len(sections)} 节；缺口={gaps or '无'}；缺节={missing or '无'}；"
                f"assertion={sum(1 for s in sections if s['coverage'] == 'assertion')} "
                f"handoff={sum(1 for s in sections if s['coverage'] == 'handoff')} "
                f"checked={sum(1 for s in sections if s['coverage'] == 'checked')}"
            ),
        }
    )

    non_open = [item for item in items if not item["tickets"]["open"]]
    failures: list[str] = []
    for item in non_open:
        if item["checked"] or item["verdict"] == VERDICT_NA:
            continue
        if item["a11y"]["auto_binding"] and not item["manual_categories"]:
            if item["verdict"] not in (VERDICT_AUTO_PASS, VERDICT_AUTO_FAIL, VERDICT_OPEN):
                failures.append(f"{item['identity']}: 非 OPEN 绑定项判成了 {item['verdict']}")
            if item["verdict"] == VERDICT_OPEN and not str(item["a11y"]["status"]).startswith(
                NA_PREFIX
            ):
                failures.append(f"{item['identity']}: 读不到却没有 N/A 标记")
            if item["verdict"] in AUTO_VERDICTS and item["a11y"]["status"] not in ("pass", "fail"):
                failures.append(f"{item['identity']}: 自动判定没有真实读数")
        elif item["verdict"] != VERDICT_HANDOFF:
            failures.append(f"{item['identity']}: 非 OPEN 人工项判成了 {item['verdict']}")
    if not non_open:
        failures.append("没有非 OPEN 条目可判（fixture 或清单异常）")
    counts = {
        "non_open": len(non_open),
        "auto": sum(1 for item in non_open if item["verdict"] in AUTO_VERDICTS),
        "kept_open": sum(1 for item in non_open if item["verdict"] == VERDICT_OPEN),
        "handoff": sum(1 for item in non_open if item["verdict"] == VERDICT_HANDOFF),
        "checked": sum(1 for item in non_open if item["verdict"] == VERDICT_CHECKED),
        "not_applicable": sum(1 for item in non_open if item["verdict"] == VERDICT_NA),
    }
    checks.append(
        {
            "id": "non_open_auto_judged",
            "pass": not failures,
            "detail": "; ".join(failures)
            or (
                f"非 OPEN {counts['non_open']} 条：自动判 {counts['auto']}、读不到保持 OPEN "
                f"{counts['kept_open']}、人工交接 {counts['handoff']}、已勾 {counts['checked']}、"
                f"无手测 {counts['not_applicable']}"
            ),
        }
    )

    incomplete: list[str] = []
    for item in items:
        if item["verdict"] != VERDICT_HANDOFF:
            continue
        handoff = item["handoff"] or {}
        evidence = handoff.get("evidence") or {}
        tickets = handoff.get("tickets") or {}
        missing_fields: list[str] = []
        if not handoff.get("steps"):
            missing_fields.append("steps")
        if not tickets.get("referenced"):
            missing_fields.append("tickets")
        if not evidence.get("checklist_line"):
            missing_fields.append("evidence.checklist_line")
        if not (evidence.get("tree_sha256") or evidence.get("a11y_status")):
            missing_fields.append("evidence.observation")
        if not handoff.get("manual_test_item"):
            missing_fields.append("manual_test_item")
        if known_items is not None:
            pointer = handoff.get("manual_test_item") or ""
            if item["identity"] not in known_items:
                missing_fields.append("manual_test_item.resolve")
            elif known_items[item["identity"]] != item["section"]:
                missing_fields.append("manual_test_item.section")
            elif f"{item['section']} 节 {item['identity']}" not in pointer:
                missing_fields.append("manual_test_item.name")
        if missing_fields:
            incomplete.append(f"{item['identity']}: 缺 {'/'.join(missing_fields)}")
    checks.append(
        {
            "id": "handoff_complete",
            "pass": not incomplete,
            "detail": "; ".join(incomplete)
            or f"{sum(1 for item in items if item['verdict'] == VERDICT_HANDOFF)} 条交接均含证据/步骤/票号/可解析指针",
        }
    )

    violations: list[str] = []
    for item in items:
        if item["manual_categories"] and item["verdict"] in AUTO_VERDICTS:
            violations.append(f"{item['identity']}: 人工项被判为 {item['verdict']}")
        if item["a11y"].get("scope") == "auto" and item["verdict"] not in AUTO_VERDICTS:
            violations.append(f"{item['identity']}: a11y 自动范围与结论不一致")
        if item["verdict"] in AUTO_VERDICTS and item["a11y"]["status"] not in ("pass", "fail"):
            violations.append(f"{item['identity']}: 自动结论缺真实读数")
    checks.append(
        {
            "id": "manual_never_auto",
            "pass": not violations,
            "detail": "; ".join(violations)
            or "hover/拖动/双击/热键/键盘/选区/配色/动画/渲染条目 0 条被报为自动验证",
        }
    )

    scope_letters = set(record.get("scope", {}).get("letters") or ())
    foreign = [item["identity"] for item in items if item["section"] not in scope_letters]
    excluded = [s["letter"] for s in sections if s["letter"] in EXCLUDED_SECTIONS]
    checks.append(
        {
            "id": "scope_respected",
            "pass": not foreign and not excluded,
            "detail": f"越界条目={foreign or '无'}；越界节={excluded or '无'}",
        }
    )

    obs = record.get("observation") or {}
    status = obs.get("status")
    tree = obs.get("tree")
    if status == VERIFIED:
        observation_ok = bool(tree and tree.get("sha256"))
        observation_detail = f"verified，树 {tree['lines'] if tree else 0} 行"
    else:
        observation_ok = tree is None and bool(obs.get("reason"))
        observation_detail = f"{status}：{obs.get('reason') or '无原因'}"
    checks.append(
        {"id": "observation_honest", "pass": observation_ok, "detail": observation_detail}
    )
    return checks


def exit_code(record: Mapping[str, Any]) -> int:
    """0 for an honest record with green checks; 1 for failures a host expects."""
    if any(not check.get("pass") for check in record.get("checks") or []):
        return 1
    observation = record.get("observation") or {}
    status = observation.get("status")
    if status == VERIFIED:
        return 0
    if status == NOT_RUN and observation.get("host_os") != "nt":
        return 0
    return 1


# ---------------------------------------------------------------------------
# Artifact rendering
# ---------------------------------------------------------------------------

def artifact_lines(record: Mapping[str, Any]) -> list[str]:
    lines: list[str] = []

    def add(key: str, value: Any) -> None:
        lines.append(f"{ARTIFACT_PREFIX}\t{key}\t{_clean(value)}")

    add("gui.schema", record.get("schema", ""))
    obs = record.get("observation") or {}
    add("gui.observation.status", obs.get("status", ""))
    add("gui.observation.reason", obs.get("reason") or "")
    add("gui.observation.app", obs.get("app", ""))
    add("gui.observation.platform", obs.get("platform", ""))
    add("gui.observation.host_os", obs.get("host_os", ""))
    add("gui.observation.orca_cli", obs.get("orca_cli", ""))
    add("gui.observation.tree_sha256", (obs.get("tree") or {}).get("sha256", ""))
    add("gui.observation.tree_lines", (obs.get("tree") or {}).get("lines", 0))
    window = obs.get("window")
    if isinstance(window, Mapping):
        add(
            "gui.observation.window",
            f"{window.get('x')},{window.get('y')},{window.get('width')},{window.get('height')}",
        )
    tracker = record.get("tracker") or {}
    add("gui.tracker.source", tracker.get("source", ""))
    add("gui.tracker.open_exec_tickets", tracker.get("open_exec_tickets", 0))
    add("gui.tracker.truncated", "true" if tracker.get("truncated") else "false")

    summary = record.get("summary") or {}
    for key in (
        "scope_sections",
        "items_total",
        "items_checked",
        "items_open_ticket",
        "items_manual",
        "items_a11y_bound",
        "auto_pass",
        "auto_fail",
        "open",
        "handoff",
        "already_checked",
        "not_applicable",
        "sections_assertion",
        "sections_handoff",
        "sections_checked",
        "sections_empty",
        "sections_missing",
        "sections_gap",
        "a11y_read",
        "a11y_evidence",
        "a11y_na",
        "a11y_unmarked",
    ):
        add(f"gui.summary.{key}", summary.get(key, 0))

    for section in record.get("sections") or []:
        prefix = f"gui.section.{section['letter']}"
        add(f"{prefix}.coverage", section.get("coverage", ""))
        add(f"{prefix}.items", section.get("items_total", 0))
        add(f"{prefix}.auto_pass", section.get("auto_pass", 0))
        add(f"{prefix}.handoff", section.get("handoff", 0))
        add(f"{prefix}.assertion_key", section.get("assertion_key", ""))

    for check in record.get("checks") or []:
        add(f"gui.check.{check['id']}.result", "pass" if check.get("pass") else "fail")
        add(f"gui.check.{check['id']}.detail", check.get("detail", ""))

    # One compact line per item so #245 can render a verdict table without the
    # multi-megabyte full record (that stays behind --out / --json).
    for item in record.get("items") or []:
        add(
            f"gui.item.{item['identity']}",
            json.dumps(
                {
                    "verdict": item["verdict"],
                    "a11y": item["a11y"]["status"],
                    "scope": item["a11y"]["scope"],
                    "open_tickets": item["tickets"]["open"],
                    "manual": item["manual_categories"],
                },
                ensure_ascii=False,
                separators=(",", ":"),
            ),
        )

    for item in record.get("items") or []:
        if item["verdict"] != VERDICT_HANDOFF:
            continue
        handoff = item.get("handoff") or {}
        evidence = handoff.get("evidence") or {}
        # Downstream (#240 / checklist_web) renders what a human must do, so
        # publish the steps themselves — a count is not a hand-off. The count
        # stays as a separate field for runners that only need the size.
        steps = list(handoff.get("steps") or [])
        add(
            f"gui.handoff.{item['identity']}",
            json.dumps(
                {
                    "reason": handoff.get("reason"),
                    "tickets": handoff.get("tickets"),
                    "a11y_status": evidence.get("a11y_status"),
                    "tree_sha256": evidence.get("tree_sha256"),
                    "steps": steps,
                    "steps_count": len(steps),
                    "manual_test_item": handoff.get("manual_test_item"),
                },
                ensure_ascii=False,
                separators=(",", ":"),
            ),
        )
    return lines


def evidence_records(record: Mapping[str, Any]) -> list[dict[str, Any]]:
    """Per-item records consumable by checklist_web.load_evidence (#240)."""
    records: list[dict[str, Any]] = []
    tree_sha = ((record.get("observation") or {}).get("tree") or {}).get("sha256")
    for item in record.get("items") or []:
        handoff = item.get("handoff") or {}
        records.append(
            {
                "item": item["identity"],
                "label": "gui_coverage",
                "status": item["verdict"],
                "section": item["section"],
                "a11y": {
                    "key": item["a11y"].get("key"),
                    "status": item["a11y"].get("status"),
                    "reason": item["a11y"].get("reason"),
                    "scope": item["a11y"].get("scope"),
                },
                "manual_categories": item.get("manual_categories") or [],
                "tickets": item.get("tickets") or {},
                "handoff_reason": handoff.get("reason"),
                "manual_test_item": handoff.get("manual_test_item"),
                "tree_sha256": tree_sha,
                # Same array as the artifact handoff. checklist_web.flatten
                # turns a list into a single JSON row, so the steps reach the
                # page verbatim instead of a bare length.
                "steps": list(handoff.get("steps") or []),
            }
        )
    return records


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

def parse_scope(values: Sequence[str] | None) -> tuple[str, ...]:
    if not values:
        return SCOPE_SECTIONS
    chosen: set[str] = set()
    for raw in values:
        for part in str(raw).split(","):
            part = part.strip().upper()
            if not part:
                continue
            if "-" in part:
                start, _, end = part.partition("-")
                start, end = start.strip(), end.strip()
                if start not in SCOPE_SECTIONS or end not in SCOPE_SECTIONS:
                    raise UsageError(
                        f"范围 {part} 的端点必须在本切片范围内：{', '.join(SCOPE_SECTIONS)}"
                    )
                first = SCOPE_SECTIONS.index(start)
                last = SCOPE_SECTIONS.index(end)
                if first > last:
                    first, last = last, first
                chosen.update(SCOPE_SECTIONS[first : last + 1])
            else:
                if part not in SCOPE_SECTIONS:
                    raise UsageError(
                        f"节 {part} 不在本切片范围（{', '.join(SCOPE_SECTIONS)}）；"
                        f"L/E 归 #244，V–Y 与 AH–AN 归 #242"
                    )
                chosen.add(part)
    return tuple(letter for letter in SCOPE_SECTIONS if letter in chosen)


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="GUI A–AN coverage expansion (#243)")
    parser.add_argument("--checklist", default=str(DEFAULT_CHECKLIST), help="checklist markdown")
    parser.add_argument("--issues", default=None, help="OPEN issue JSON fixture (offline)")
    parser.add_argument("--section", action="append", default=None, help="one section letter")
    parser.add_argument(
        "--sections", action="append", default=None, help="comma list / ranges, e.g. I-U,AB-AG"
    )
    parser.add_argument("--app", default=APP, help="Orca app selector (default: rstxt-app)")
    parser.add_argument("--orca-cli", default=None, help="Orca CLI path (default: resolve)")
    parser.add_argument("--out", default=None, help="write the full record JSON here")
    parser.add_argument(
        "--evidence-out", default=None, help="write per-item evidence records for #240 here"
    )
    parser.add_argument("--json", action="store_true", help="print the record JSON instead of artifacts")
    return parser.parse_args(argv)


def observation_from_missing_cli(app: str) -> Observation:
    a11y = a11y_module()
    return Observation(
        status=NOT_RUN,
        reason="orca CLI not found (set ORCA_CLI_COMMAND or install orca-ide/orca)",
        app=app,
        host_os=os.name,
        platform=a11y.platform_label(),
    )


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        scope = parse_scope((args.section or []) + (args.sections or []))
    except UsageError as exc:
        print(f"gui_coverage: {exc}", file=sys.stderr)
        return 2

    try:
        checklist = load_checklist(Path(args.checklist))
    except UsageError as exc:
        print(f"gui_coverage: {exc}", file=sys.stderr)
        return 2

    try:
        open_numbers, tracker = load_open_numbers(args.issues)
    except Exception as exc:  # TrackerError and friends
        print(f"gui_coverage: tracker 不可用：{exc}", file=sys.stderr)
        return 2

    a11y = a11y_module()
    cli = args.orca_cli or a11y.resolve_cli()
    if not cli:
        obs = observation_from_missing_cli(args.app)
    else:
        obs = observe(a11y.OrcaCliAdapter(cli), app=args.app, cli_label=cli)

    record = build_record(checklist, open_numbers, scope, obs, tracker)
    known = {item.identity: item.section for item in checklist.items}
    record["checks"] = acceptance_checks(record, known)
    record["summary"]["checks_passed"] = sum(1 for c in record["checks"] if c["pass"])
    record["summary"]["checks_failed"] = sum(1 for c in record["checks"] if not c["pass"])

    if args.out:
        Path(args.out).write_text(
            json.dumps(record, ensure_ascii=False, indent=2), encoding="utf-8"
        )
    if args.evidence_out:
        Path(args.evidence_out).write_text(
            json.dumps(evidence_records(record), ensure_ascii=False, indent=2),
            encoding="utf-8",
        )
    if args.json:
        print(json.dumps(record, ensure_ascii=False, indent=2))
    else:
        for line in artifact_lines(record):
            print(line)
    return exit_code(record)


if __name__ == "__main__":
    sys.exit(main())
