#!/usr/bin/env python3
"""Human-in-the-loop checklist page — suite slice 05 (#240).

    python3 scripts/suite/checklist_web.py --section S --ticket 184 \
        [--checklist docs/manual-test-checklist.md] \
        [--evidence evidence.json ...] [--port 0]

Starts one single-file loopback service: it parses the checklist once at
startup, renders the section that belongs to one still-OPEN ticket together
with whatever evidence records it was handed, and lets a real human click PASS
or FAIL per item.

Boundaries (these are the acceptance criteria, not aspirations)
---------------------------------------------------------------
* The socket binds 127.0.0.1 only. Any other host is refused before the server
  is constructed, and the bound address is re-checked after binding.
* The checklist is parsed exactly once, at startup. Requests render from that
  snapshot. The only later read is the stale-text guard right before a write.
* Item identity is "<section letter>.<intra-section ordinal>" (S.3). It depends
  on the section letter and the item's position inside that section, never on
  the prose, so a wording edit cannot make a verdict attach to a different
  checkbox.
* Before a PASS is written the target line is re-read and must still be
  byte-identical to the line the page was rendered from; otherwise the write is
  refused (HTTP 409) and the file is not touched. A refused write is a third
  state (stale), rendered with its own amber note: it is never counted or shown
  as a human FAIL, and the checkbox stays unchecked.
* A PASS replaces exactly one checkbox character on exactly that line, then
  writes the file atomically (same-directory temp file + os.replace).
* A FAIL only marks the card red in the page. It never writes, and nothing is
  left behind: the suite produces no audit file. The only write this service can
  ever perform is the checkbox flip a human clicked.
* The suite never checks a box on its own: there is no batch or auto-verdict
  route, and FAIL does not mutate the checklist either.

The markdown checklist stays the single source of truth and is read-only here
except for that one-line flip. OPEN-ticket resolution, per-item ticket marks and
the coverage report belong to #241; they enter this page as plain arguments
(--ticket) so this slice does not grow a second tracker reader.
"""

from __future__ import annotations

import argparse
import hmac
import html
import json
import os
import re
import secrets
import stat
import sys
import tempfile
import threading
from dataclasses import dataclass, replace
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Iterable, Mapping, Sequence

SCHEMA = "rstxt-suite/checklist-web/v1"
ROOT = Path(__file__).resolve().parents[2]
DEFAULT_CHECKLIST = ROOT / "docs" / "manual-test-checklist.md"
LOOPBACK = "127.0.0.1"
MAX_REQUEST_BYTES = 64 * 1024
MAX_EVIDENCE_VALUE = 400

SECTION_RE = re.compile(r"^##[ \t]+([A-Z]{1,2})\.[ \t]+(.+?)[ \t]*$")
ITEM_RE = re.compile(r"^- \[([ xX])\][ \t]")
INLINE_BOLD_RE = re.compile(r"\*\*(.+?)\*\*")
INLINE_CODE_RE = re.compile(r"\x60([^\x60]+)\x60")
INLINE_STRIKE_RE = re.compile(r"~~(.+?)~~")


class ChecklistWebError(RuntimeError):
    """Base class for this slice: parse, guard, writeback and serving errors."""


class StaleChecklistError(ChecklistWebError):
    """The target line is no longer the line the page was rendered from."""


class UnknownItemError(ChecklistWebError):
    """No checklist item carries the requested identity."""


class AlreadyCheckedError(ChecklistWebError):
    """The target item is already checked; there is nothing to flip."""


class EvidenceError(ChecklistWebError):
    """An evidence file is missing, unreadable or not the expected JSON."""


# ---------------------------------------------------------------------------
# Checklist parsing — one pass, stable identities
# ---------------------------------------------------------------------------


def split_lines(text: str) -> list[str]:
    """Split on newline only, keeping line ends so a rewrite stays byte-exact."""
    parts = text.split("\n")
    lines = [part + "\n" for part in parts[:-1]]
    if parts[-1]:
        lines.append(parts[-1])
    return lines


def read_text(path: Path) -> str:
    with open(path, "r", encoding="utf-8", newline="") as handle:
        return handle.read()


@dataclass(frozen=True)
class ChecklistItem:
    identity: str
    section: str
    ordinal: int
    line_index: int
    raw_line: str
    checked: bool
    body: tuple[str, ...] = ()

    @property
    def text(self) -> str:
        return self.raw_line.rstrip("\r\n")

    @property
    def headline(self) -> str:
        match = ITEM_RE.match(self.text)
        return self.text[match.end() :] if match else self.text


@dataclass(frozen=True)
class ChecklistSection:
    letter: str
    title: str


@dataclass(frozen=True)
class Checklist:
    path: Path
    sections: tuple[ChecklistSection, ...]
    items: tuple[ChecklistItem, ...]

    def section(self, letter: str) -> ChecklistSection | None:
        wanted = letter.strip().upper()
        for section in self.sections:
            if section.letter == wanted:
                return section
        return None

    def section_items(self, letter: str) -> tuple[ChecklistItem, ...]:
        wanted = letter.strip().upper()
        return tuple(item for item in self.items if item.section == wanted)

    def item(self, identity: str) -> ChecklistItem | None:
        for item in self.items:
            if item.identity == identity:
                return item
        return None


def _body_lines(lines: Sequence[str], index: int) -> tuple[str, ...]:
    body: list[str] = []
    for line in lines[index + 1 :]:
        if not line.strip():
            break
        if line.startswith(("  ", "\t")):
            body.append(line)
            continue
        break
    return tuple(body)


def parse_checklist(lines: Sequence[str], path: Path) -> Checklist:
    """Parse a checklist once into sections and items with stable identities.

    Section headings must start with a letter (## S. title); any other level-2
    heading closes the current section, so a checkbox outside a lettered section
    gets no identity and is never writable.
    """
    sections: list[ChecklistSection] = []
    items: list[ChecklistItem] = []
    current: ChecklistSection | None = None
    ordinals: dict[str, int] = {}

    for index, line in enumerate(lines):
        heading = SECTION_RE.match(line)
        if heading is not None:
            letter = heading.group(1)
            current = ChecklistSection(letter=letter, title=heading.group(2))
            sections.append(current)
            ordinals.setdefault(letter, 0)
            continue
        if line.startswith("## "):
            current = None
            continue
        if current is None:
            continue
        match = ITEM_RE.match(line)
        if match is None:
            continue
        ordinal = ordinals.get(current.letter, 0) + 1
        ordinals[current.letter] = ordinal
        items.append(
            ChecklistItem(
                identity=f"{current.letter}.{ordinal}",
                section=current.letter,
                ordinal=ordinal,
                line_index=index,
                raw_line=line,
                checked=match.group(1) in "xX",
                body=_body_lines(lines, index),
            )
        )
    return Checklist(path=Path(path), sections=tuple(sections), items=tuple(items))


def load_checklist(path: Path) -> Checklist:
    try:
        text = read_text(Path(path))
    except OSError as exc:
        raise ChecklistWebError(f"读不到清单 {path}: {exc}") from exc
    return parse_checklist(split_lines(text), Path(path))


# ---------------------------------------------------------------------------
# Writeback — stale guard, exact one-line replacement, atomic write
# ---------------------------------------------------------------------------


def flip_checkbox_line(raw_line: str) -> str:
    """Turn "- [ ] ..." into "- [x] ..." by changing exactly one character."""
    if not raw_line.startswith("- [ ]"):
        raise ChecklistWebError(f"不是未勾选的条目行：{raw_line[:60]!r}")
    return raw_line[:3] + "x" + raw_line[4:]


def atomic_write_text(path: Path, text: str) -> None:
    """Write text next to path, then swap it in with os.replace.

    The temp file lives in the same directory so the swap stays on one
    filesystem; on any failure the temp file is removed and the original file
    stays untouched.
    """
    path = Path(path)
    handle, temp_name = tempfile.mkstemp(
        dir=str(path.parent), prefix=f".{path.name}.", suffix=".tmp"
    )
    try:
        with os.fdopen(handle, "w", encoding="utf-8", newline="") as stream:
            stream.write(text)
            stream.flush()
            os.fsync(stream.fileno())
        os.chmod(temp_name, stat.S_IMODE(path.stat().st_mode))
        os.replace(temp_name, path)
    except BaseException:
        try:
            os.unlink(temp_name)
        except OSError:
            pass
        raise


def apply_pass(path: Path, identity: str, expected_line: str) -> ChecklistItem:
    """Apply a human PASS: stale guard, flip one character, atomic write.

    expected_line is the raw line captured when the page was rendered; a
    checklist edited in the meantime (by a person or another tool) makes the
    write fail instead of overwriting someone else's edit.
    """
    path = Path(path)
    text = read_text(path)
    document = parse_checklist(split_lines(text), path)
    item = document.item(identity)
    if item is None:
        raise UnknownItemError(f"清单里没有 {identity}（当前解析到 {len(document.items)} 项）")
    if item.raw_line != expected_line:
        raise StaleChecklistError(
            f"{identity} 的文本已在页面打开后改变，拒绝写入："
            f"期望 {expected_line.strip()[:70]!r}，实际 {item.raw_line.strip()[:70]!r}"
        )
    if item.checked:
        raise AlreadyCheckedError(f"{identity} 已经是勾选状态")
    new_line = flip_checkbox_line(item.raw_line)
    lines = list(split_lines(text))
    lines[item.line_index] = new_line
    atomic_write_text(path, "".join(lines))
    return replace(item, raw_line=new_line, checked=True)


# ---------------------------------------------------------------------------
# Evidence — read-only input, flattened for display
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class EvidenceRecord:
    source: str
    label: str
    status: str
    item: str | None
    values: tuple[tuple[str, str], ...]


def flatten(value: Any, prefix: str = "") -> list[tuple[str, str]]:
    rows: list[tuple[str, str]] = []
    if isinstance(value, Mapping):
        for key, nested in value.items():
            rows.extend(flatten(nested, f"{prefix}{key}."))
    elif isinstance(value, (list, tuple)):
        rows.append(
            (prefix.rstrip("."), json.dumps(list(value), ensure_ascii=False, separators=(",", ":")))
        )
    elif isinstance(value, bool):
        rows.append((prefix.rstrip("."), "true" if value else "false"))
    elif value is None:
        rows.append((prefix.rstrip("."), "null"))
    else:
        rows.append((prefix.rstrip("."), str(value)))
    return rows


def _record_status(entry: Mapping[str, Any]) -> str:
    status = entry.get("status")
    if isinstance(status, str) and status.strip():
        return status.strip()
    a11y = entry.get("a11y")
    if isinstance(a11y, Mapping):
        nested = a11y.get("status")
        if isinstance(nested, str) and nested.strip():
            return nested.strip()
    return "unknown"


def _record_item(entry: Mapping[str, Any]) -> str | None:
    for key in ("item", "identity", "checklist_item"):
        value = entry.get(key)
        if isinstance(value, str) and value.strip():
            return value.strip()
    return None


def load_evidence(paths: Iterable[Any]) -> list[EvidenceRecord]:
    """Load evidence JSON files: one runner envelope, or a list of records."""
    records: list[EvidenceRecord] = []
    for raw in paths:
        path = Path(raw)
        try:
            payload = json.loads(read_text(path))
        except OSError as exc:
            raise EvidenceError(f"读不到证据文件 {path}: {exc}") from exc
        except json.JSONDecodeError as exc:
            raise EvidenceError(f"证据文件不是 JSON {path}: {exc}") from exc
        entries = payload if isinstance(payload, list) else [payload]
        for entry in entries:
            if not isinstance(entry, Mapping):
                raise EvidenceError(f"证据条目必须是 JSON 对象：{path}")
            label = None
            for key in ("scenario", "label"):
                candidate = entry.get(key)
                if isinstance(candidate, str) and candidate.strip():
                    label = candidate.strip()
                    break
            records.append(
                EvidenceRecord(
                    source=str(path),
                    label=label or path.stem,
                    status=_record_status(entry),
                    item=_record_item(entry),
                    values=tuple(flatten(entry)),
                )
            )
    return records


# ---------------------------------------------------------------------------
# Rendering — one self-contained page, no external asset, nothing auto-ticks
# ---------------------------------------------------------------------------


def _esc(value: Any) -> str:
    return html.escape(str(value), quote=True)


def render_inline(text: str) -> str:
    """Escape first, then apply the three inline marks the checklist uses."""
    out = _esc(text)
    out = INLINE_CODE_RE.sub(lambda match: "<code>" + match.group(1) + "</code>", out)
    out = INLINE_BOLD_RE.sub(lambda match: "<strong>" + match.group(1) + "</strong>", out)
    out = INLINE_STRIKE_RE.sub(lambda match: "<del>" + match.group(1) + "</del>", out)
    return out


def render_body(body: Sequence[str]) -> str:
    if not body:
        return ""
    chunks: list[str] = []
    bullets: list[str] = []
    for raw in body:
        stripped = raw.strip()
        if stripped.startswith("- "):
            bullets.append("<li>" + render_inline(stripped[2:]) + "</li>")
            continue
        if bullets:
            chunks.append("<ul>" + "".join(bullets) + "</ul>")
            bullets = []
        if stripped:
            chunks.append('<p class="ln">' + render_inline(stripped) + "</p>")
    if bullets:
        chunks.append("<ul>" + "".join(bullets) + "</ul>")
    return "".join(chunks)


def _status_class(status: str) -> str:
    if status in ("pass", "verified"):
        return "st-pass"
    if status in ("fail", "error"):
        return "st-fail"
    return "st-other"


def render_evidence(records: Sequence[EvidenceRecord]) -> str:
    if not records:
        return '<p class="muted">无本项级证据（没有自动证据时，结论只能由人给出）</p>'
    chunks = ['<div class="ev-list">']
    for record in records:
        rows = []
        for key, value in record.values:
            shown = value if len(value) <= MAX_EVIDENCE_VALUE else value[:MAX_EVIDENCE_VALUE] + "…"
            rows.append("<tr><th>" + _esc(key) + "</th><td>" + _esc(shown) + "</td></tr>")
        chunks.append(
            '<div class="ev"><div class="ev-hd"><span class="ev-label">'
            + _esc(record.label)
            + '</span><span class="ev-status '
            + _status_class(record.status)
            + '">'
            + _esc(record.status)
            + "</span></div><div class=\"ev-src\">"
            + _esc(record.source)
            + "</div><table>"
            + "".join(rows)
            + "</table></div>"
        )
    chunks.append("</div>")
    return "".join(chunks)


def _render_item(
    item: ChecklistItem,
    *,
    passed_line: str | None,
    failed: bool,
    stale: bool = False,
    own_evidence: Sequence[EvidenceRecord],
    section_evidence: Sequence[EvidenceRecord],
) -> str:
    checked = passed_line is not None or item.checked
    classes = "item"
    if checked:
        classes += " passed"
    if failed:
        classes += " failed"
    if stale:
        classes += " stale"
    hint = ""
    if passed_line is not None:
        note = "PASS 已由你点击写入清单：" + item.identity
        note_class = "good"
    elif failed:
        note = "FAIL：清单保持未勾，仅本页标红"
        note_class = "bad"
    elif stale:
        note = "写入被拒绝（stale）：清单在页面打开后被改动，本页保持未勾"
        note_class = "warn"
    elif checked:
        note = "页面打开时该条目已是勾选状态"
        note_class = ""
    else:
        note = ""
        note_class = ""
    evidence_html = render_evidence(own_evidence)
    if not own_evidence and section_evidence:
        hint = '<p class="muted">本节级证据见页首（' + str(len(section_evidence)) + " 条）</p>"
    locked = " disabled" if checked else ""
    return (
        '<li class="' + classes + '" data-item="' + _esc(item.identity) + '" data-checked="'
        + ("1" if checked else "0") + '">'
        + '<div class="hd"><span class="ident">' + _esc(item.identity) + "</span>"
        + '<span class="box" aria-hidden="true">' + ("[x]" if checked else "[ ]") + "</span>"
        + '<span class="headline">' + render_inline(item.headline) + "</span></div>"
        + '<div class="body">' + render_body(item.body) + "</div>"
        + '<div class="ev-wrap">' + evidence_html + hint + "</div>"
        + '<div class="actions">'
        + '<button type="button" data-verdict="pass"' + locked + ">PASS（写入清单）</button>"
        + '<button type="button" data-verdict="fail" class="fail"' + locked + ">FAIL（仅标红）</button>"
        + '<p class="note ' + note_class + '" role="status">' + _esc(note) + "</p>"
        + "</div></li>"
    )


PAGE_TEMPLATE = """<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>__TITLE__</title>
<style>
:root{--bg:#f6f7f9;--card:#fff;--fg:#1c1d21;--muted:#666b75;--line:#e2e4ea;--accent:#2f6fed;--ok:#1a7f43;--bad:#c0392b;--warn:#a2620a;--chip:#eef1f7}
@media (prefers-color-scheme:dark){:root{--bg:#15161a;--card:#1e2026;--fg:#e9ecf2;--muted:#9aa1ad;--line:#2c3038;--accent:#7aa2ff;--ok:#4ec27a;--bad:#ff6b5e;--warn:#e0a33e;--chip:#262a33}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.65 -apple-system,BlinkMacSystemFont,"Segoe UI","Noto Sans CJK SC","Microsoft YaHei",sans-serif}
.wrap{max-width:1040px;margin:0 auto;padding:28px 20px 72px}
header h1{margin:0 0 4px;font-size:22px;letter-spacing:.01em}
header .sub{margin:0;color:var(--muted)}
header .meta{margin:8px 0 0;font-size:12.5px;color:var(--muted)}
.tag{display:inline-block;padding:1px 7px;border-radius:6px;background:var(--chip);font-size:12px;color:var(--muted)}
h2{font-size:13px;text-transform:uppercase;letter-spacing:.08em;color:var(--muted);margin:28px 0 10px}
.section-ev{margin-top:22px}
.items{list-style:none;margin:18px 0 0;padding:0;display:flex;flex-direction:column;gap:14px}
.item{background:var(--card);border:1px solid var(--line);border-left:3px solid var(--line);border-radius:10px;padding:14px 16px 12px}
.item.passed{border-left-color:var(--ok)}
.item.stale{border-left-color:var(--warn)}
.item.failed{border-left-color:var(--bad)}
.hd{display:flex;gap:10px;align-items:baseline;flex-wrap:wrap}
.ident{font:600 12px/1.6 ui-monospace,SFMono-Regular,Consolas,monospace;color:var(--muted);background:var(--chip);border-radius:6px;padding:0 6px}
.box{font:600 13px/1.6 ui-monospace,SFMono-Regular,Consolas,monospace;color:var(--muted)}
.item.passed .box{color:var(--ok)}
.headline{font-weight:600}
.body{margin:8px 0 0;color:var(--fg)}
.body .ln{margin:4px 0;color:var(--muted)}
.body ul{margin:6px 0;padding-left:20px;color:var(--muted)}
code{font:12.5px/1.5 ui-monospace,SFMono-Regular,Consolas,monospace;background:var(--chip);padding:0 4px;border-radius:4px}
del{color:var(--muted)}
.ev-wrap{margin-top:10px}
.ev{border:1px solid var(--line);border-radius:8px;padding:8px 10px;margin:6px 0;background:transparent}
.ev-hd{display:flex;justify-content:space-between;gap:10px;font-size:12.5px}
.ev-label{font-family:ui-monospace,SFMono-Regular,Consolas,monospace}
.ev-status{padding:0 6px;border-radius:5px;background:var(--chip)}
.ev-status.st-pass{color:var(--ok)}
.ev-status.st-fail{color:var(--bad)}
.ev-status.st-other{color:var(--muted)}
.ev-src{font:11.5px/1.5 ui-monospace,SFMono-Regular,Consolas,monospace;color:var(--muted);word-break:break-all}
.ev table{border-collapse:collapse;margin-top:6px;width:100%}
.ev th{text-align:left;font-weight:400;color:var(--muted);vertical-align:top;width:34%;font:12px/1.6 ui-monospace,SFMono-Regular,Consolas,monospace;padding:2px 8px 2px 0}
.ev td{font:12px/1.6 ui-monospace,SFMono-Regular,Consolas,monospace;word-break:break-word;padding:2px 0}
.muted{color:var(--muted);font-size:12.5px;margin:4px 0}
.actions{display:flex;gap:8px;align-items:center;margin-top:10px;flex-wrap:wrap}
button{font:inherit;padding:4px 12px;border-radius:7px;border:1px solid var(--line);background:var(--card);color:var(--fg);cursor:pointer}
button[data-verdict="pass"]{border-color:var(--ok);color:var(--ok)}
button[data-verdict="fail"]{border-color:var(--bad);color:var(--bad)}
button:disabled{opacity:.45;cursor:default}
.note{margin:0;font-size:12.5px;color:var(--muted)}
.note.good{color:var(--ok)}
.note.bad{color:var(--bad)}
.note.warn{color:var(--warn)}
footer{margin-top:34px;padding-top:14px;border-top:1px solid var(--line);color:var(--muted);font-size:12.5px}
</style>
</head>
<body>
<div class="wrap">
__HEADER__
__SECTION_EVIDENCE__
<ol class="items">
__ITEMS__
</ol>
<footer>
<p>PASS 只有在你点击时才写入：只替换该行的 <code>- [ ]</code> 为 <code>- [x]</code>，写前重读并校验该行文本（stale 守卫），然后原子写。</p>
<p>FAIL 只在页面标红，清单保持未勾；套件不会替你勾选任何 checkbox，也不产生审计文件。</p>
<p>本页是启动时的一次解析快照；清单在此期间被改动时，写入会被拒绝（HTTP 409）。票据的 OPEN 状态与覆盖率报告由 #241 提供。</p>
</footer>
</div>
<script>
(function () {
  "use strict";
  var TOKEN = "__TOKEN__";
  var cards = Array.prototype.slice.call(document.querySelectorAll(".item"));
  function note(card, text, cls) {
    var el = card.querySelector(".note");
    el.textContent = text;
    el.className = "note " + (cls || "");
  }
  function buttons(card) {
    return Array.prototype.slice.call(card.querySelectorAll("button[data-verdict]"));
  }
  function freeze(card) {
    buttons(card).forEach(function (btn) { btn.disabled = true; });
  }
  function markPass(card, id, line) {
    card.classList.remove("failed");
    card.classList.add("passed");
    card.setAttribute("data-checked", "1");
    card.querySelector(".box").textContent = "[x]";
    freeze(card);
    note(card, "PASS 已由你点击写入清单：" + id + " → " + (line || "- [x]"), "good");
  }
  function markFail(card) {
    card.classList.add("failed");
    buttons(card).forEach(function (btn) {
      if (btn.getAttribute("data-verdict") === "fail") { btn.disabled = true; }
    });
    note(card, "FAIL：清单保持未勾，仅本页标红", "bad");
  }
  function send(card, verdict, btn) {
    var id = card.getAttribute("data-item");
    btn.disabled = true;
    fetch("/verdict", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ token: TOKEN, id: id, verdict: verdict })
    }).then(function (response) {
      return response.json().then(function (body) {
        return { ok: response.ok, status: response.status, body: body || {} };
      });
    }).then(function (result) {
      if (result.ok && result.body.checked) { markPass(card, id, result.body.line); return; }
      if (result.ok && result.body.marked === "fail") { markFail(card); return; }
      btn.disabled = false;
      if (result.body && result.body.stale) {
        card.classList.add("stale");
        note(card, "写入被拒绝（stale）：清单在页面打开后被改动，本页保持未勾", "warn");
        return;
      }
      note(card, "写入被拒绝：" + (result.body.error || ("HTTP " + result.status)), "bad");
    }).catch(function (error) {
      btn.disabled = false;
      note(card, "请求失败：" + error, "bad");
    });
  }
  cards.forEach(function (card) {
    buttons(card).forEach(function (btn) {
      btn.addEventListener("click", function () {
        send(card, btn.getAttribute("data-verdict"), btn);
      });
    });
  });
})();
</script>
</body>
</html>
"""


def render_page(
    checklist: Checklist,
    letter: str,
    *,
    ticket: str | None = None,
    evidence: Sequence[EvidenceRecord] = (),
    token: str = "",
    passed: Mapping[str, str] | None = None,
    failed: Iterable[str] = (),
    stale: Iterable[str] = (),
) -> str:
    section = checklist.section(letter)
    if section is None:
        raise ChecklistWebError(f"清单里没有 {letter} 节")
    items = checklist.section_items(section.letter)
    if not items:
        raise ChecklistWebError(f"{section.letter} 节没有 checklist 条目")
    passed_map = dict(passed or {})
    failed_set = set(failed)
    stale_set = set(stale)

    by_item: dict[str, list[EvidenceRecord]] = {}
    section_wide: list[EvidenceRecord] = []
    for record in evidence:
        owner = checklist.item(record.item) if record.item else None
        if owner is not None and owner.section == section.letter:
            by_item.setdefault(owner.identity, []).append(record)
        else:
            section_wide.append(record)

    checked_count = sum(1 for item in items if item.checked or item.identity in passed_map)
    title = ("手测清单 " + section.letter + " 节" + (" · #" + ticket if ticket else "")).strip()
    header = (
        '<header><h1>手测清单 · <span class="tag">'
        + _esc(section.letter)
        + " 节</span></h1>"
        + '<p class="sub">'
        + render_inline(section.title)
        + "</p>"
        + '<p class="meta">票 '
        + (_esc("#" + ticket) if ticket else "—")
        + " · 清单 <code>"
        + _esc(str(checklist.path))
        + "</code> · "
        + str(len(items))
        + " 项（已勾 "
        + str(checked_count)
        + "）· 启动时解析一次</p></header>"
    )
    section_evidence_html = ""
    if section_wide:
        section_evidence_html = (
            '<section class="section-ev"><h2>本节级证据</h2>'
            + render_evidence(section_wide)
            + "</section>"
        )
    cards = [
        _render_item(
            item,
            passed_line=passed_map.get(item.identity),
            failed=item.identity in failed_set,
            stale=item.identity in stale_set,
            own_evidence=by_item.get(item.identity, []),
            section_evidence=section_wide,
        )
        for item in items
    ]
    page = PAGE_TEMPLATE
    page = page.replace("__TITLE__", _esc(title))
    page = page.replace("__HEADER__", header)
    page = page.replace("__SECTION_EVIDENCE__", section_evidence_html)
    page = page.replace("__ITEMS__", "\n".join(cards))
    page = page.replace("__TOKEN__", token)
    return page


# ---------------------------------------------------------------------------
# Service — loopback only, one parsed snapshot, one write route
# ---------------------------------------------------------------------------


class ChecklistApp:
    """The page model: one parsed checklist plus in-memory human verdicts."""

    def __init__(
        self,
        *,
        checklist_path: Path,
        section: str,
        ticket: str | None = None,
        evidence: Sequence[EvidenceRecord] = (),
        token: str | None = None,
    ) -> None:
        self.path = Path(checklist_path)
        self.checklist = load_checklist(self.path)  # parsed exactly once
        self.letter = section.strip().upper()
        if self.checklist.section(self.letter) is None:
            raise ChecklistWebError(f"清单里没有 {self.letter} 节")
        if not self.checklist.section_items(self.letter):
            raise ChecklistWebError(f"{self.letter} 节没有 checklist 条目")
        self.ticket = ticket
        self.evidence = tuple(evidence)
        self.token = token or secrets.token_hex(16)
        self.passed: dict[str, str] = {}
        self.failed: set[str] = set()
        self.stale: set[str] = set()
        self._lock = threading.Lock()

    @property
    def items(self) -> tuple[ChecklistItem, ...]:
        return self.checklist.section_items(self.letter)

    def health(self) -> dict[str, Any]:
        with self._lock:
            passed = len(self.passed)
            failed = len(self.failed)
            stale = len(self.stale)
        return {
            "ok": True,
            "schema": SCHEMA,
            "bind": LOOPBACK,
            "section": self.letter,
            "ticket": self.ticket,
            "items": len(self.items),
            "passed": passed,
            "failed": failed,
            "stale": stale,
            "checklist": str(self.path),
        }

    def page(self) -> str:
        with self._lock:
            passed = dict(self.passed)
            failed = set(self.failed)
            stale = set(self.stale)
        return render_page(
            self.checklist,
            self.letter,
            ticket=self.ticket,
            evidence=self.evidence,
            token=self.token,
            passed=passed,
            failed=failed,
            stale=stale,
        )

    def verdict(self, payload: Any) -> tuple[int, dict[str, Any]]:
        if not isinstance(payload, Mapping):
            return 400, {"ok": False, "error": "请求体必须是 JSON 对象"}
        token = payload.get("token")
        if not isinstance(token, str) or not hmac.compare_digest(token, self.token):
            return 403, {"ok": False, "error": "token 不匹配（页面可能已过期）"}
        identity = payload.get("id")
        verdict = payload.get("verdict")
        if not isinstance(identity, str) or verdict not in ("pass", "fail"):
            return 400, {"ok": False, "error": "需要 id 与 verdict=pass|fail"}
        item = self.checklist.item(identity)
        if item is None or item.section != self.letter:
            return 404, {"ok": False, "error": f"页面没有条目 {identity}"}
        with self._lock:
            if verdict == "fail":
                self.failed.add(identity)
                self.stale.discard(identity)
                return 200, {"ok": True, "checked": False, "marked": "fail", "id": identity}
            try:
                written = apply_pass(self.path, identity, item.raw_line)
            except StaleChecklistError as exc:
                self.stale.add(identity)
                return 409, {
                    "ok": False,
                    "checked": False,
                    "stale": True,
                    "id": identity,
                    "error": str(exc),
                }
            except (UnknownItemError, AlreadyCheckedError) as exc:
                return 409, {"ok": False, "checked": False, "id": identity, "error": str(exc)}
            except OSError as exc:
                return 500, {"ok": False, "checked": False, "id": identity, "error": f"写清单失败：{exc}"}
            self.passed[identity] = written.text
            self.failed.discard(identity)
            self.stale.discard(identity)
            return 200, {"ok": True, "checked": True, "id": identity, "line": written.text}


class ChecklistRequestHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "rstxt-checklist/1"

    @property
    def app(self) -> ChecklistApp:
        return self.server.app  # type: ignore[attr-defined]

    def do_GET(self) -> None:  # noqa: N802 - stdlib naming
        if self.path in ("/", "/index.html"):
            body = self.app.page().encode("utf-8")
            self._send(200, body, "text/html; charset=utf-8")
            return
        if self.path == "/health":
            self._json(200, self.app.health())
            return
        self._json(404, {"ok": False, "error": "not found"})

    def do_POST(self) -> None:  # noqa: N802 - stdlib naming
        if self.path != "/verdict":
            self._json(404, {"ok": False, "error": "not found"})
            return
        try:
            length = int(self.headers.get("Content-Length") or "0")
        except ValueError:
            length = -1
        if length <= 0 or length > MAX_REQUEST_BYTES:
            self._json(400, {"ok": False, "error": "空请求或请求过大"})
            return
        raw = self.rfile.read(length)
        try:
            payload = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError):
            self._json(400, {"ok": False, "error": "请求体必须是 JSON"})
            return
        status, body = self.app.verdict(payload)
        self._json(status, body)

    def _send(self, status: int, body: bytes, content_type: str) -> None:
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def _json(self, status: int, payload: Mapping[str, Any]) -> None:
        self._send(
            status,
            json.dumps(payload, ensure_ascii=False).encode("utf-8"),
            "application/json; charset=utf-8",
        )

    def log_message(self, fmt: str, *args: Any) -> None:
        """Stay silent: no access log, no audit file, no stdout noise."""
        return


class _ChecklistHTTPServer(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def make_server(app: ChecklistApp, host: str = LOOPBACK, port: int = 0) -> ThreadingHTTPServer:
    """Bind the loopback address only; refuse anything else before/after bind."""
    if host != LOOPBACK:
        raise ValueError(f"拒绝绑定 {host!r}：清单服务只允许回环地址 {LOOPBACK}")
    httpd = _ChecklistHTTPServer((host, port), ChecklistRequestHandler)
    httpd.app = app  # type: ignore[attr-defined]
    bound = str(httpd.server_address[0])
    if bound != LOOPBACK:
        httpd.server_close()
        raise RuntimeError(f"实际绑定 {bound!r} 而不是 {LOOPBACK}，拒绝提供服务")
    return httpd


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="手测清单网页回写切片（#240）：只在回环地址起单文件服务。"
    )
    parser.add_argument("--section", required=True, help="节字母，如 S / AB")
    parser.add_argument(
        "--ticket",
        default=None,
        help="该节对应的票号（仅展示；OPEN 状态由 #241 从 tracker 读取）",
    )
    parser.add_argument(
        "--checklist", default=str(DEFAULT_CHECKLIST), help="清单路径（默认仓库内清单）"
    )
    parser.add_argument(
        "--evidence",
        action="append",
        default=[],
        metavar="JSON",
        help="证据 JSON 文件（run.py 信封或记录列表），可重复",
    )
    parser.add_argument("--host", default=LOOPBACK, help=f"监听地址，只接受 {LOOPBACK}")
    parser.add_argument("--port", type=int, default=0, help="端口，0 = 由系统分配")
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        evidence = load_evidence(args.evidence)
        app = ChecklistApp(
            checklist_path=Path(args.checklist),
            section=args.section,
            ticket=args.ticket,
            evidence=evidence,
        )
        httpd = make_server(app, host=args.host, port=args.port)
    except (ChecklistWebError, EvidenceError, ValueError, OSError) as exc:
        print(f"checklist_web: {exc}", file=sys.stderr)
        return 2
    host, port = httpd.server_address[0], httpd.server_address[1]
    print(
        f"checklist_web: http://{host}:{port}/ bind={host} section={app.letter} "
        f"items={len(app.items)} ticket={app.ticket or '-'} evidence={len(app.evidence)}",
        flush=True,
    )
    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        httpd.server_close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
