#!/usr/bin/env python3
"""OPEN-ticket marks + coverage report — suite slice 06 (#241).

    python3 scripts/suite/coverage.py [--checklist PATH] [--issues FILE]
        [--matrix FILE] [--rev REV] [--no-git] [--json]

The command answers one question for a release owner: of everything the manual
checklist and the suite claim to verify, what is already checked, what is still
OPEN, and which still-OPEN execution tickets does each item belong to?

It reads the checklist once through the same parser the checklist page uses
(`checklist_web.load_checklist` — one parser, no second dialect), reads the
still-OPEN issues from the tracker (`gh issue list --state open --json
number,title,labels`, or a JSON fixture via `--issues` for offline runs), and
keeps only execution tickets by title prefix.

Ticket classes
--------------
exec        title starts with one of EXEC_PREFIXES («执行：» or «测试套件 ») and
            the issue carries none of EXCLUDED_LABELS.
non-exec    everything else: «Spec:» / «Wayfinder Map:» / grilling titles
            («手测 …») and any issue labelled wayfinder:map / :grilling / :spec.
            These never enter the association matrix.

Landed vs not landed
--------------------
`landed_but_open` when at least one commit on `<rev>` carries `#<n>` on a
ticket boundary — the digits may not touch it, so `#2410` never answers for
`#241`; `not_landed` when no commit does; `unknown` when git cannot answer
(`--no-git`, missing rev, git unavailable) — never guessed. The rev defaults
to `main`. The git query (`--grep=#<n> -F`) is a deliberate superset: every
hit is re-checked against `(?<!\\d)#<n>(?!\\d)` over its full message, and only
a boundary hit counts as landed.

Retired entries
---------------
A checklist line that is both struck through (`~~…~~`) and marked 「作废」 is
history, not verification debt: the feature it described was removed. Those
lines are counted as `retired_items` / `retired_checked` and excluded from
`checklist_items`, the per-section totals and the remaining-OPEN list, so a
retired unchecked entry can never hold the coverage ratio below 100%.

Blind spots — printed with every report, not hidden in a docstring
------------------------------------------------------------------
* the landed probe only reads commit messages: a squash/merge whose message
  omits the ticket number looks unimplemented;
* a ticket whose work is only on an unmerged branch is also `not_landed`;
  the class means «no matching commit on REV», not «no work anywhere»;
* item association reads only the section heading and the item's first line —
  a ticket number buried in an item's body prose is not counted;
* only still-OPEN execution tickets get marks; a closed ticket referenced by
  an item simply disappears from the matrix (the item is then unmarked);
* the default matrix mirrors the #235 spec table. `--matrix` replaces it;
  drift shows up as `matrix_mismatches` / `matrix_not_open` in the report.

Exit codes: 0 report produced, 2 usage / checklist / tracker error.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import re
import subprocess
import sys
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Iterable, Sequence

SCHEMA = "rstxt-suite/coverage/v1"
ROOT = Path(__file__).resolve().parents[2]
DEFAULT_CHECKLIST = ROOT / "docs" / "manual-test-checklist-archive.md"
DEFAULT_REV = "main"
# 「执行：」 is the repo's execution-ticket prefix. The suite slices (#236+)
# use 「测试套件 NN：」 instead of it, so both count as execution tickets.
EXEC_PREFIXES = ("执行：", "测试套件 ")
NON_EXEC_PREFIXES = ("Spec:", "Spec：", "Wayfinder Map:", "手测 ")
# Spec / map / grilling tickets never enter the association matrix; the label
# net also catches a mislabelled title that happens to start with an exec prefix.
EXCLUDED_LABELS = frozenset({"wayfinder:map", "wayfinder:grilling", "wayfinder:spec"})
TICKET_REF_RE = re.compile(r"#(\d{1,6})")
# A retired checklist line is struck through AND marked 作废 on the same line.
STRIKE_RE = re.compile(r"~~.+?~~")
RETIRED_MARK = "作废"
HEADLINE_LIMIT = 96
GH_ISSUE_LIMIT = "200"
# git log records are separated by an ASCII record separator (%x1e) so a
# multi-line commit message stays one record.
GIT_RECORD = "\x1e"

STATE_LANDED = "landed_but_open"
STATE_NOT_LANDED = "not_landed"
STATE_UNKNOWN = "unknown"

RUNNER = Callable[..., Any]
Probe = Callable[[int], Any]


class ReportError(RuntimeError):
    """Base class: usage, checklist, tracker and probe errors."""


class TrackerError(ReportError):
    """The tracker could not be read (missing gh, non-zero exit, bad JSON)."""


class ProbeUnavailable(ReportError):
    """The landed-probe could not answer for this ticket."""


@dataclass(frozen=True)
class Issue:
    number: int
    title: str
    labels: tuple[str, ...] = ()


@dataclass(frozen=True)
class MatrixEntry:
    """Spec-level expectation: this ticket belongs to these sections / suite items."""

    number: int
    sections: tuple[str, ...] = ()
    suite_items: tuple[str, ...] = ()


@dataclass(frozen=True)
class LandedEvidence:
    commit: str
    subject: str


# Mirrors the «Open-ticket association matrix» in the #235 spec. It is an
# expectation table, not an item marker: item marks come from the checklist
# prose itself, so a section-wide matrix row can never claim that every item in
# the section belongs to the ticket. Suite items cover the two tickets that own
# no checklist section.
MATRIX: tuple[MatrixEntry, ...] = (
    MatrixEntry(121, ("E",)),
    MatrixEntry(123, ("E",)),
    MatrixEntry(126, ("L",)),
    MatrixEntry(184, ("S",)),
    MatrixEntry(209, ("AE",)),
    MatrixEntry(210, ("V",)),
    MatrixEntry(211, ("W",)),
    MatrixEntry(212, ("X",)),
    MatrixEntry(213, ("Y",)),
    MatrixEntry(214, ("AC",)),
    MatrixEntry(215, ("AA",)),
    MatrixEntry(216, ("AD",)),
    MatrixEntry(217, ("AB",)),
    MatrixEntry(218, ("AG",)),
    MatrixEntry(220, suite_items=("multi_library_benchmark",)),
    MatrixEntry(221, ("AH",)),
    MatrixEntry(222, ("AI",)),
    MatrixEntry(223, ("AJ",)),
    MatrixEntry(230, ("AK",)),
    MatrixEntry(231, ("AL",)),
    MatrixEntry(232, ("AN",)),
    MatrixEntry(233, suite_items=("golden_filter_vectors",)),
    MatrixEntry(234, ("AM",)),
)

SUITE_ITEMS: dict[str, str] = {
    "multi_library_benchmark": "多库合成查询基准工具与优化前基线",
    "golden_filter_vectors": "结果筛选向量跨语言 CI gate",
}

BLIND_SPOTS: tuple[str, ...] = (
    "落地判定只读提交信息（git log --grep=#n）；提交信息不含票号的 squash/merge 会被判成未落地。",
    "只在未合入分支上做过的票同样记为未落地——该类含义是「REV 上无匹配提交」，不是「哪里都没做」。",
    "条目关联只看节标题与条目首行；正文深处的票号不计入。",
    "只有仍 OPEN 的执行票会被标注；已关票即使被条目引用也不再出现在矩阵里。",
    "套件切片这类只有自动测试、没有清单条目的票，会出现在「无任何已登记测试项」列表——那是登记面不同，不是覆盖缺口。",
    "tracker 截断：gh issue list 只读前 200 条（--limit）；返回条数打满上限时 OPEN 票会少算——报告会给出截断警告，但不会自动翻页。",
    "标题缺执行前缀的真实执行票会被整体丢弃——既不进关联矩阵，也不计入 OPEN 执行票。",
    "浅克隆的 CI 检出若没有本地 main，所有票都会记为无法判定；改用 --rev origin/main 或先 fetch main。",
    "默认矩阵抄自 #235 规格表，仅作期望对照；item 标注以清单文字为准，漂移会以 matrix_mismatches / matrix_not_open 暴露。",
)

_CHECKLIST_WEB: Any = None


# ---------------------------------------------------------------------------
# Checklist parser — reuse, never re-implement
# ---------------------------------------------------------------------------


def checklist_module() -> Any:
    """Load checklist_web.py by path so this file works from any cwd."""
    global _CHECKLIST_WEB
    if _CHECKLIST_WEB is not None:
        return _CHECKLIST_WEB
    path = Path(__file__).with_name("checklist_web.py")
    existing = sys.modules.get("suite_checklist_web")
    if existing is not None:
        _CHECKLIST_WEB = existing
        return existing
    spec = importlib.util.spec_from_file_location("suite_checklist_web", path)
    if spec is None or spec.loader is None:
        raise ReportError(f"读不到清单解析器 {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    _CHECKLIST_WEB = module
    return module


def load_checklist(path: Path) -> Any:
    module = checklist_module()
    try:
        return module.load_checklist(Path(path))
    except module.ChecklistWebError as exc:
        raise ReportError(str(exc)) from exc


# ---------------------------------------------------------------------------
# Tracker — open issues in, execution tickets out
# ---------------------------------------------------------------------------


def parse_issues(text: str) -> tuple[Issue, ...]:
    """Parse `gh issue list --json number,title,labels` (or a fixture)."""
    try:
        payload = json.loads(text)
    except json.JSONDecodeError as exc:
        raise TrackerError(f"issue JSON 解析失败：{exc}") from exc
    if not isinstance(payload, list):
        raise TrackerError("issue JSON 顶层必须是数组")
    issues: list[Issue] = []
    seen: set[int] = set()
    for entry in payload:
        if not isinstance(entry, dict):
            raise TrackerError("issue JSON 元素必须是对象")
        number = entry.get("number")
        title = entry.get("title")
        if not isinstance(number, int) or not isinstance(title, str):
            raise TrackerError("issue JSON 缺少数值 number 或字符串 title")
        if number in seen:
            continue
        seen.add(number)
        labels: list[str] = []
        for label in entry.get("labels") or ():
            if isinstance(label, dict):
                name = label.get("name")
                if isinstance(name, str):
                    labels.append(name)
            elif isinstance(label, str):
                labels.append(label)
        issues.append(Issue(number=number, title=title, labels=tuple(labels)))
    return tuple(issues)


def gh_issues(runner: RUNNER | None = None, timeout: int = 60) -> tuple[Issue, ...]:
    """Read still-OPEN issues through the gh CLI (network; proxy may be needed)."""
    runner = runner or subprocess.run
    command = [
        "gh",
        "issue",
        "list",
        "--state",
        "open",
        "--limit",
        GH_ISSUE_LIMIT,
        "--json",
        "number,title,labels",
    ]
    try:
        proc = runner(command, capture_output=True, text=True, timeout=timeout, cwd=str(ROOT))
    except FileNotFoundError as exc:
        raise TrackerError("找不到 gh CLI；离线时用 --issues <file.json>") from exc
    except (OSError, subprocess.SubprocessError) as exc:
        raise TrackerError(f"gh issue list 无法执行：{exc}") from exc
    if proc.returncode != 0:
        tail = "\n".join((proc.stderr or proc.stdout).splitlines()[-5:])
        raise TrackerError(f"gh issue list 退出 {proc.returncode}：{tail}")
    return parse_issues(proc.stdout)


def load_issues_file(path: Path) -> tuple[Issue, ...]:
    try:
        text = Path(path).read_text(encoding="utf-8")
    except OSError as exc:
        raise TrackerError(f"读不到 issue 文件 {path}：{exc}") from exc
    return parse_issues(text)


def exec_prefix(title: str) -> str | None:
    stripped = title.lstrip()
    for prefix in EXEC_PREFIXES:
        if stripped.startswith(prefix):
            return prefix
    return None


def classify_issue(issue: Issue) -> str | None:
    """None for an execution ticket, else the human-readable exclusion reason."""
    labels = {label.lower() for label in issue.labels}
    blocked = labels & EXCLUDED_LABELS
    if blocked:
        return "标签 " + "/".join(sorted(blocked))
    title = issue.title.lstrip()
    if exec_prefix(title) is not None:
        return None
    for prefix in NON_EXEC_PREFIXES:
        if title.startswith(prefix):
            return f"标题前缀「{prefix}」"
    return "标题不以执行前缀开头（" + " / ".join(EXEC_PREFIXES) + "）"


def split_issues(issues: Iterable[Issue]) -> tuple[list[Issue], list[tuple[Issue, str]]]:
    exec_issues: list[Issue] = []
    excluded: list[tuple[Issue, str]] = []
    for issue in issues:
        reason = classify_issue(issue)
        if reason is None:
            exec_issues.append(issue)
        else:
            excluded.append((issue, reason))
    return exec_issues, excluded


# ---------------------------------------------------------------------------
# Matrix input
# ---------------------------------------------------------------------------


def parse_matrix(text: str) -> tuple[MatrixEntry, ...]:
    """Parse a matrix JSON payload.

    Shape: `{"tickets": [{"number": n, "sections": [...], "suite_items": [...]}]}`
    (a bare array of the same entries is accepted too).
    """
    try:
        payload = json.loads(text)
    except json.JSONDecodeError as exc:
        raise ReportError(f"矩阵 JSON 解析失败：{exc}") from exc
    entries = payload.get("tickets") if isinstance(payload, dict) else payload
    if not isinstance(entries, list):
        raise ReportError("矩阵 JSON 需要 tickets 数组（或直接是数组）")
    matrix: list[MatrixEntry] = []
    for entry in entries:
        if not isinstance(entry, dict) or not isinstance(entry.get("number"), int):
            raise ReportError("矩阵条目需要数值 number")
        sections = entry.get("sections") or []
        suite_items = entry.get("suite_items") or []
        if not isinstance(sections, list) or not all(isinstance(s, str) for s in sections):
            raise ReportError("矩阵条目 sections 必须是字符串数组")
        if not isinstance(suite_items, list) or not all(
            isinstance(s, str) for s in suite_items
        ):
            raise ReportError("矩阵条目 suite_items 必须是字符串数组")
        matrix.append(
            MatrixEntry(
                number=entry["number"],
                sections=tuple(s.strip().upper() for s in sections),
                suite_items=tuple(suite_items),
            )
        )
    return tuple(matrix)


def load_matrix_file(path: Path) -> tuple[MatrixEntry, ...]:
    try:
        text = Path(path).read_text(encoding="utf-8")
    except OSError as exc:
        raise ReportError(f"读不到矩阵文件 {path}：{exc}") from exc
    return parse_matrix(text)


# ---------------------------------------------------------------------------
# Landed probe
# ---------------------------------------------------------------------------


def ticket_boundary(number: int) -> re.Pattern[str]:
    """`#<n>` standing on its own — `#2410` must never answer for #241."""
    return re.compile(rf"(?<!\d)#{number}(?!\d)")


def git_landed_probe(
    rev: str = DEFAULT_REV, runner: RUNNER | None = None, timeout: int = 30
) -> Probe:
    """Return probe(n) -> LandedEvidence | None, raising ProbeUnavailable.

    One subprocess per distinct ticket, memoized together with a sticky failure
    so a missing rev costs one git call, not one per ticket.
    """
    runner = runner or subprocess.run
    memo: dict[int, LandedEvidence | None] = {}
    failure: ProbeUnavailable | None = None

    def probe(number: int) -> LandedEvidence | None:
        nonlocal failure
        if failure is not None:
            raise failure
        if number in memo:
            return memo[number]
        command = [
            "git",
            "log",
            rev,
            f"--grep=#{number}",
            "-F",
            "--max-count=20",
            f"--format={GIT_RECORD}%h%x09%B",
        ]
        try:
            proc = runner(
                command, cwd=str(ROOT), capture_output=True, text=True, timeout=timeout
            )
        except (OSError, subprocess.SubprocessError) as exc:
            failure = ProbeUnavailable(f"git log 不可用：{exc}")
            raise failure from exc
        if proc.returncode != 0:
            tail = "\n".join((proc.stderr or proc.stdout).splitlines()[-3:])
            failure = ProbeUnavailable(f"git log {rev} 退出 {proc.returncode}：{tail}")
            raise failure
        # --grep -F is a substring probe: it also matches #2410 for #241, so
        # every hit is re-checked on a ticket boundary before it can mean
        # landed. The probe reads the full message (%B) so a body-only
        # reference still counts as a landing.
        boundary = ticket_boundary(number)
        evidence: LandedEvidence | None = None
        for record in proc.stdout.split(GIT_RECORD):
            if not record.strip() or not boundary.search(record):
                continue
            head, _, _ = record.partition("\n")
            commit, _, subject = head.partition("\t")
            # --grep matches the whole message, so a baseline-bump commit that
            # merely lists a dozen ticket numbers can come first. Prefer a
            # commit whose subject itself names the ticket; fall back to the
            # first boundary hit when none does.
            if boundary.search(subject):
                evidence = LandedEvidence(commit=commit.strip(), subject=subject.strip())
                break
            if evidence is None:
                evidence = LandedEvidence(commit=commit.strip(), subject=subject.strip())
        memo[number] = evidence
        return evidence

    return probe


def unavailable_probe(reason: str) -> Probe:
    def probe(number: int) -> LandedEvidence | None:
        raise ProbeUnavailable(reason)

    return probe


def probe_landed(probe: Probe | None, number: int, rev: str) -> tuple[str, Any, str | None]:
    if probe is None:
        return STATE_UNKNOWN, None, "未提供落地探测"
    try:
        evidence = probe(number)
    except ProbeUnavailable as exc:
        return STATE_UNKNOWN, None, str(exc)
    if evidence is None:
        return STATE_NOT_LANDED, None, f"git log {rev} 无匹配提交"
    return STATE_LANDED, evidence, None


# ---------------------------------------------------------------------------
# Report
# ---------------------------------------------------------------------------


def ticket_refs(text: str) -> tuple[int, ...]:
    refs: list[int] = []
    for match in TICKET_REF_RE.finditer(text):
        number = int(match.group(1))
        if number not in refs:
            refs.append(number)
    return tuple(refs)


def merge_refs(*groups: Iterable[int]) -> tuple[int, ...]:
    merged: list[int] = []
    for group in groups:
        for number in group:
            if number not in merged:
                merged.append(number)
    return tuple(merged)


def is_retired_item(item: Any) -> bool:
    """True when the line is struck through and marked 作废 (retired history)."""
    line = item.raw_line
    return RETIRED_MARK in line and STRIKE_RE.search(line) is not None


def collect_items(
    checklist: Any, open_numbers: set[int]
) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    """One row per active checklist item, plus one per retired item.

    Marks come from the section heading plus the item's first line — the two
    places this repo's checklist convention puts the ticket number. Body prose
    is deliberately excluded (see BLIND_SPOTS). Retired entries are returned
    separately so they can be counted, but never scored or marked.
    """
    section_refs = {section.letter: ticket_refs(section.title) for section in checklist.sections}
    rows: list[dict[str, Any]] = []
    retired: list[dict[str, Any]] = []
    for item in checklist.items:
        refs = merge_refs(section_refs.get(item.section, ()), ticket_refs(item.headline))
        row = {
            "identity": item.identity,
            "section": item.section,
            "ordinal": item.ordinal,
            "checked": bool(item.checked),
            "tickets": [number for number in refs if number in open_numbers],
            "headline": item.headline.strip(),
        }
        (retired if is_retired_item(item) else rows).append(row)
    return rows, retired


def build_report(
    checklist: Any,
    issues: Iterable[Issue],
    matrix: Sequence[MatrixEntry] = MATRIX,
    probe: Probe | None = None,
    rev: str = DEFAULT_REV,
    now: datetime | None = None,
    checklist_path: Path | None = None,
    tracker_limit: int | None = None,
) -> dict[str, Any]:
    """Build the coverage report from already-loaded inputs (no I/O).

    `tracker_limit` is the gh page size; pass it only when the issues came from
    the tracker, so hitting the page size can be flagged as a truncation
    instead of silently under-counting OPEN tickets.
    """
    issues = tuple(issues)
    exec_issues, excluded = split_issues(issues)
    by_number: dict[int, Issue] = {}
    for issue in exec_issues:
        by_number.setdefault(issue.number, issue)
    open_numbers = set(by_number)

    items, retired_items = collect_items(checklist, open_numbers)
    items_by_identity = {row["identity"]: row for row in items}
    marks: dict[int, list[str]] = {number: [] for number in by_number}
    for row in items:
        for number in row["tickets"]:
            marks[number].append(row["identity"])

    section_items: dict[str, list[dict[str, Any]]] = {}
    section_declared: dict[str, tuple[int, ...]] = {}
    for section in checklist.sections:
        section_items[section.letter] = [row for row in items if row["section"] == section.letter]
        section_declared[section.letter] = tuple(
            number for number in ticket_refs(section.title) if number in open_numbers
        )

    entries = {entry.number: entry for entry in matrix}
    tickets: list[dict[str, Any]] = []
    for number in sorted(by_number):
        issue = by_number[number]
        entry = entries.get(number)
        item_ids = marks[number]
        item_rows = [items_by_identity[identity] for identity in item_ids]
        open_item_ids = [row["identity"] for row in item_rows if not row["checked"]]
        state, evidence, reason = probe_landed(probe, number, rev)
        sections = tuple(entry.sections) if entry else ()
        mismatches = []
        for letter in sections:
            declared = set(section_declared.get(letter, ()))
            declared.update(
                ref for row in section_items.get(letter, ()) for ref in row["tickets"]
            )
            if number not in declared:
                mismatches.append(letter)
        used_sections = sorted({row["section"] for row in item_rows})
        ticket: dict[str, Any] = {
            "number": number,
            "title": issue.title,
            "state": state,
            "landed": {
                "commit": evidence.commit if isinstance(evidence, LandedEvidence) else None,
                "subject": evidence.subject if isinstance(evidence, LandedEvidence) else None,
                "reason": reason,
            },
            "matrix_sections": list(sections),
            "matrix_suite_items": list(entry.suite_items) if entry else [],
            "matrix_mismatches": mismatches,
            "sections": used_sections,
            "items": item_ids,
            "items_total": len(item_rows),
            "items_open": len(open_item_ids),
            "items_open_ids": open_item_ids,
            "checklist_web": [
                f"python3 scripts/suite/checklist_web.py --section {letter} --ticket {number}"
                for letter in used_sections
            ],
        }
        tickets.append(ticket)

    ticket_states = {ticket["number"]: ticket["state"] for ticket in tickets}
    all_open_items = [row for row in items if not row["checked"]]
    tickets_without_items = [
        ticket["number"]
        for ticket in tickets
        if ticket["items_total"] == 0 and not ticket["matrix_suite_items"]
    ]
    complete_but_open = [
        ticket["number"]
        for ticket in tickets
        if ticket["items_total"] > 0 and ticket["items_open"] == 0
    ]
    matrix_not_open = sorted(entry.number for entry in matrix if entry.number not in by_number)

    suite_rows = []
    for suite_id in sorted({sid for entry in matrix for sid in entry.suite_items}):
        suite_rows.append(
            {
                "id": suite_id,
                "title": SUITE_ITEMS.get(suite_id, suite_id),
                "tickets": sorted(
                    entry.number for entry in matrix if suite_id in entry.suite_items
                ),
            }
        )

    total = len(items)
    checked = sum(1 for row in items if row["checked"])
    sections_out = []
    for section in checklist.sections:
        rows = section_items[section.letter]
        retired_rows = [row for row in retired_items if row["section"] == section.letter]
        sections_out.append(
            {
                "letter": section.letter,
                "title": section.title,
                "items_total": len(rows),
                "items_open": sum(1 for row in rows if not row["checked"]),
                "retired_total": len(retired_rows),
                "retired_checked": sum(1 for row in retired_rows if row["checked"]),
                "tickets": sorted({number for row in rows for number in row["tickets"]}),
                "declared_tickets": list(section_declared[section.letter]),
            }
        )

    summary = {
        "checklist_items": total,
        "checklist_checked": checked,
        "checklist_open": total - checked,
        "checked_ratio": round(checked / total, 4) if total else 0.0,
        "retired_items": len(retired_items),
        "retired_checked": sum(1 for row in retired_items if row["checked"]),
        "items_with_open_ticket": sum(1 for row in items if row["tickets"]),
        "items_without_open_ticket": sum(1 for row in items if not row["tickets"]),
        "open_exec_tickets": len(by_number),
        "landed_but_open": sum(1 for state in ticket_states.values() if state == STATE_LANDED),
        "not_landed": sum(1 for state in ticket_states.values() if state == STATE_NOT_LANDED),
        "unknown": sum(1 for state in ticket_states.values() if state == STATE_UNKNOWN),
        "tickets_without_items": len(tickets_without_items),
        "tickets_complete_but_open": len(complete_but_open),
        "excluded_issues": len(excluded),
    }

    tracker = {
        "limit": tracker_limit,
        "returned": len(issues),
        "truncated": tracker_limit is not None and len(issues) >= tracker_limit,
    }

    return {
        "schema": SCHEMA,
        "generated_at": (now or datetime.now(timezone.utc)).isoformat(timespec="seconds"),
        "checklist": str(checklist_path or getattr(checklist, "path", DEFAULT_CHECKLIST)),
        "rev": rev,
        "tracker": tracker,
        "summary": summary,
        "sections": sections_out,
        "tickets": tickets,
        "ticket_states": {
            str(number): state for number, state in sorted(ticket_states.items())
        },
        "suite_items": suite_rows,
        "remaining_open_items": [
            {
                "identity": row["identity"],
                "section": row["section"],
                "tickets": row["tickets"],
                "headline": row["headline"],
            }
            for row in all_open_items
        ],
        "items_without_open_ticket_ids": [
            row["identity"] for row in items if not row["tickets"]
        ],
        "tickets_without_items": tickets_without_items,
        "tickets_complete_but_open": complete_but_open,
        "matrix_not_open": matrix_not_open,
        "excluded_issues": [
            {"number": issue.number, "title": issue.title, "reason": reason}
            for issue, reason in excluded
        ],
        "blind_spots": list(BLIND_SPOTS),
    }


# ---------------------------------------------------------------------------
# Text rendering
# ---------------------------------------------------------------------------

STATE_LABELS = {
    STATE_LANDED: "已落地未关",
    STATE_NOT_LANDED: "未落地",
    STATE_UNKNOWN: "无法判定",
}


def _clip(text: str, limit: int = HEADLINE_LIMIT) -> str:
    text = " ".join(text.split())
    return text if len(text) <= limit else text[: limit - 1] + "…"


def _ticket_marks(numbers: Sequence[int]) -> str:
    return " ".join(f"#{number}" for number in numbers) if numbers else "—"


def render_text(report: dict[str, Any]) -> str:
    summary = report["summary"]
    lines: list[str] = []
    lines.append(f"覆盖率报告（{report['schema']}）")
    lines.append(f"清单：{report['checklist']}")
    lines.append(f"落地探测 rev：{report['rev']} · 生成：{report['generated_at']}")
    lines.append("")
    lines.append(
        f"清单条目：{summary['checklist_items']} 总 / {summary['checklist_checked']} 已勾 / "
        f"{summary['checklist_open']} 未勾（已勾 {summary['checked_ratio'] * 100:.1f}%）"
    )
    if summary["retired_items"]:
        lines.append(
            f"作废条目 {summary['retired_items']} 条"
            f"（已勾 {summary['retired_checked']}，不计入覆盖率）"
        )
    lines.append(
        f"OPEN 执行票：{summary['open_exec_tickets']} 张"
        f"（已落地未关 {summary['landed_but_open']} · "
        f"未落地 {summary['not_landed']} · 无法判定 {summary['unknown']}）；"
        f"过滤掉非执行票 {summary['excluded_issues']} 张"
    )
    lines.append(
        f"关联到 OPEN 票的条目：{summary['items_with_open_ticket']} 条"
        f"（未关联 {summary['items_without_open_ticket']} 条，属历史项或已关票项，"
        f"或标题不含执行前缀）"
    )
    tracker = report["tracker"]
    if tracker["truncated"]:
        lines.append(
            f"⚠ tracker 截断：gh issue list 返回 {tracker['returned']} 条，已达上限 "
            f"{tracker['limit']} 条——OPEN 票可能少算，请分页读取或调大上限。"
        )
    lines.append("")

    lines.append("按节：")
    lines.append("  节   条目  未勾  作废  关联 OPEN 票")
    for section in report["sections"]:
        lines.append(
            f"  {section['letter']:<3}  {section['items_total']:<4}  "
            f"{section['items_open']:<4}  {section['retired_total']:<4}  "
            f"{_ticket_marks(section['tickets'])}"
        )
    lines.append("")

    lines.append("OPEN 执行票：")
    if not report["tickets"]:
        lines.append("  （无）")
    for ticket in report["tickets"]:
        landed = ticket["landed"]
        detail = ""
        if landed["commit"]:
            detail = f"  提交 {landed['commit']} {_clip(landed['subject'] or '', 60)}"
        elif ticket["state"] == STATE_UNKNOWN:
            detail = f"  原因：{_clip(landed['reason'] or '', 80)}"
        scope = "、".join(ticket["sections"]) if ticket["sections"] else "—"
        suite = (
            " · suite:" + ",".join(ticket["matrix_suite_items"])
            if ticket["matrix_suite_items"]
            else ""
        )
        lines.append(
            f"  #{ticket['number']:<5} {STATE_LABELS[ticket['state']]:<6} "
            f"节 {scope} · 条目 {ticket['items_total']}（未勾 {ticket['items_open']}）"
            f"{suite}{detail}"
        )
    commands = sorted(
        {command for ticket in report["tickets"] for command in ticket["checklist_web"]}
    )
    if commands:
        lines.append("")
        lines.append("手测页命令（每票一节）：")
        lines.extend(f"  {command}" for command in commands)
    lines.append("")

    lines.append(f"清单已全勾但仍 OPEN：{_ticket_marks(report['tickets_complete_but_open'])}")
    lines.append(
        f"无任何已登记测试项的 OPEN 票：{_ticket_marks(report['tickets_without_items'])}"
    )
    if report["matrix_not_open"]:
        lines.append(
            f"矩阵中不再 OPEN 的票（规格表过期）：{_ticket_marks(report['matrix_not_open'])}"
        )
    mismatches = [
        (ticket["number"], letter)
        for ticket in report["tickets"]
        for letter in ticket["matrix_mismatches"]
    ]
    if mismatches:
        listed = "、".join(f"#{number}→{letter}" for number, letter in mismatches)
        lines.append(f"矩阵期望的节未标注该票（item 标注仍以清单为准）：{listed}")
    lines.append("")

    lines.append(f"剩余未勾条目：{len(report['remaining_open_items'])}")
    for row in report["remaining_open_items"]:
        lines.append(
            f"  {row['identity']:<5} {_clip(row['headline'])}  [{_ticket_marks(row['tickets'])}]"
        )
    lines.append("")

    if report["suite_items"]:
        lines.append("套件级测试项（无清单条目）：")
        for row in report["suite_items"]:
            lines.append(f"  {row['id']} — {row['title']}  [{_ticket_marks(row['tickets'])}]")
        lines.append("")

    if report["excluded_issues"]:
        lines.append("已排除的非执行票：")
        for row in report["excluded_issues"]:
            lines.append(f"  #{row['number']} {row['reason']} — {_clip(row['title'], 70)}")
        lines.append("")

    lines.append("盲区：")
    lines.extend(f"  - {spot}" for spot in report["blind_spots"])
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="OPEN 票标注 + 覆盖率报告（套件切片 06）")
    parser.add_argument("--checklist", default=str(DEFAULT_CHECKLIST), help="手测清单路径")
    parser.add_argument("--issues", help="离线 issue JSON（gh issue list 同形状）；缺省走 gh")
    parser.add_argument("--matrix", help="覆盖矩阵 JSON（缺省用 #235 规格表）")
    parser.add_argument("--rev", default=DEFAULT_REV, help=f"落地探测的 git rev（默认 {DEFAULT_REV}）")
    parser.add_argument("--no-git", action="store_true", help="不做 git 落地探测，全部记为无法判定")
    parser.add_argument("--json", action="store_true", help="输出完整 JSON 报告")
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        checklist = load_checklist(Path(args.checklist))
        tracker_limit: int | None = None
        if args.issues:
            issues = load_issues_file(Path(args.issues))
        else:
            issues = gh_issues()
            tracker_limit = int(GH_ISSUE_LIMIT)
        matrix = load_matrix_file(Path(args.matrix)) if args.matrix else MATRIX
        if args.no_git:
            probe: Probe | None = unavailable_probe("--no-git：未启用 git 落地探测")
        else:
            probe = git_landed_probe(args.rev)
        report = build_report(
            checklist,
            issues,
            matrix=matrix,
            probe=probe,
            rev=args.rev,
            checklist_path=Path(args.checklist),
            tracker_limit=tracker_limit,
        )
    except ReportError as exc:
        print(f"coverage: {exc}", file=sys.stderr)
        return 2
    if args.json:
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        print(render_text(report))
    return 0


if __name__ == "__main__":
    sys.exit(main())
