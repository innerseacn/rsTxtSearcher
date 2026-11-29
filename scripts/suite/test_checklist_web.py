#!/usr/bin/env python3
"""Self-checks for the checklist writeback slice (#240).

No browser, no real checklist, no network beyond loopback:

* parsing + identity (section letter + intra-section ordinal, stable under
  prose edits, unwritable outside a lettered section);
* the stale-text guard (edited line, shifted item, unknown id, already checked);
* exact one-line checkbox replacement and byte-exact preservation of the rest
  of the file (including CRLF line ends);
* atomic write (same-directory temp file, no leftover, mode preserved, original
  intact when the swap fails);
* evidence loading/flattening;
* rendering (escaping, one section only, PASS/FAIL controls, token);
* the live service: loopback-only bind, parse-once snapshot, PASS writes exactly
  one line, FAIL writes nothing, wrong token / unknown id / stale edit refused,
  no audit file, nothing written without a human click. A stale refusal is a
  third state, never a FAIL verdict.

Run: python3 -m unittest discover -s scripts/suite -p 'test_*.py' -v
     python3 scripts/suite/test_checklist_web.py -v
"""

from __future__ import annotations

import importlib.util
import json
import stat
import sys
import tempfile
import threading
import unittest
from http.client import HTTPConnection
from pathlib import Path
from unittest import mock

SUITE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("suite_checklist_web", SUITE / "checklist_web.py")
web = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
sys.modules["suite_checklist_web"] = web
_spec.loader.exec_module(web)

FIXTURE = """# 手测清单（fixture，仅套件单测用）

> 引子段落，不属于任何节。

## P. 第一个节（#100）

- [ ] **P 节第一条（触发词：alpha）** — 怎么测：看一眼。
  期望：亮起来。
  - 细节：子项也属于该条。
- [x] **P 节第二条** — 已勾条目。
- [ ] **P 节第三条转义 <script>alert(1)</script>** — 正文。

## Q. 第二个节（#101）

- [ ] **Q 节第一条** — 正文 q1。

## 依赖与代价（#142 未覆盖的部分）

- [ ] **不属于任何节** — 无节字母，不能写。

## C. 空节（#999）

本节没有条目。

## AB. 两字母节（#217）

- [ ] **AB 节第一条** — 正文 ab1。
"""

CHECKBOX_PREFIX = web.ITEM_RE


def checkbox_lines(text: str) -> list[str]:
    return [line for line in text.split("\n") if CHECKBOX_PREFIX.match(line)]


def lettered_checkbox_lines(lines: list[str]) -> list[str]:
    """Checkbox lines that sit under a lettered section heading, in file order."""
    found: list[str] = []
    in_lettered = False
    for line in lines:
        if web.SECTION_RE.match(line) is not None:
            in_lettered = True
            continue
        if line.startswith("## "):
            in_lettered = False
            continue
        if in_lettered and CHECKBOX_PREFIX.match(line):
            found.append(line)
    return found


class ChecklistCase(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory(prefix="rstxt-checklist-web-")
        self.addCleanup(self._tmp.cleanup)
        self.dir = Path(self._tmp.name)
        self.path = self.dir / "manual-test-checklist.md"
        self.path.write_text(FIXTURE, encoding="utf-8")

    def document(self, path: Path | None = None):
        return web.load_checklist(Path(path or self.path))

    def bytes_of(self, path: Path | None = None) -> bytes:
        return Path(path or self.path).read_bytes()

    def names(self) -> list[str]:
        return sorted(entry.name for entry in self.dir.iterdir())


class ParseTests(ChecklistCase):
    def test_identity_is_section_letter_plus_ordinal(self) -> None:
        document = self.document()
        self.assertEqual(
            [item.identity for item in document.items],
            ["P.1", "P.2", "P.3", "Q.1", "AB.1"],
            "identities are the section letter plus the 1-based ordinal",
        )
        self.assertEqual([item.ordinal for item in document.section_items("AB")], [1])

    def test_checkbox_outside_a_lettered_section_gets_no_identity(self) -> None:
        document = self.document()
        self.assertFalse(
            any("不属于任何节" in item.text for item in document.items),
            "an unlettered section cannot produce a writable identity",
        )
        self.assertEqual(len(document.items), len(checkbox_lines(FIXTURE)) - 1)

    def test_checked_state_and_body_are_parsed(self) -> None:
        document = self.document()
        self.assertTrue(document.item("P.2").checked)
        self.assertFalse(document.item("P.1").checked)
        self.assertIn("期望：亮起来。", "\n".join(document.item("P.1").body))
        self.assertIn("细节：子项也属于该条。", "\n".join(document.item("P.1").body))
        self.assertEqual(document.item("P.3").body, ())

    def test_identity_survives_a_prose_edit(self) -> None:
        edited = FIXTURE.replace("P 节第一条（触发词：alpha）", "P 节第一条（触发词：alpha，改了措辞）")
        original = self.document()
        changed = web.parse_checklist(web.split_lines(edited), self.path)
        self.assertEqual(
            [item.identity for item in changed.items],
            [item.identity for item in original.items],
        )
        self.assertNotEqual(original.item("P.1").text, changed.item("P.1").text)

    def test_real_checklist_parses_every_lettered_checkbox(self) -> None:
        """Structural properties only: this must survive checklist rewording."""
        checklist = web.DEFAULT_CHECKLIST
        text = web.read_text(checklist)
        lines = web.split_lines(text)
        document = web.parse_checklist(lines, checklist)

        expected = lettered_checkbox_lines(lines)
        self.assertTrue(expected, "the real checklist still has lettered checkbox items")
        self.assertEqual(
            [item.raw_line for item in document.items],
            expected,
            "every checkbox under a lettered section gets an identity, in file order",
        )

        identities = [item.identity for item in document.items]
        self.assertEqual(len(identities), len(set(identities)), "identities must be unique")
        sections = {section.letter for section in document.sections}
        for item in document.items:
            self.assertIn(item.section, sections)
            self.assertEqual(
                item.identity,
                f"{item.section}.{item.ordinal}",
                "identity is the section letter plus the 1-based intra-section ordinal",
            )
            self.assertEqual(
                lines[item.line_index],
                item.raw_line,
                "an item's raw line is exactly the line at its recorded index",
            )
        for section in document.sections:
            items = document.section_items(section.letter)
            self.assertEqual(
                [item.ordinal for item in items],
                list(range(1, len(items) + 1)),
                f"section {section.letter} ordinals must be contiguous from 1",
            )

        again = web.parse_checklist(web.split_lines(text), checklist)
        self.assertEqual(
            [
                (item.identity, item.line_index, item.raw_line, item.checked)
                for item in document.items
            ],
            [
                (item.identity, item.line_index, item.raw_line, item.checked)
                for item in again.items
            ],
            "parsing the same snapshot twice is stable",
        )


class StaleGuardTests(ChecklistCase):
    def test_edited_line_refuses_and_leaves_the_file_alone(self) -> None:
        item = self.document().item("P.1")
        edited = FIXTURE.replace("P 节第一条（触发词：alpha）", "P 节第一条（触发词：alpha，人改了）")
        self.path.write_text(edited, encoding="utf-8")
        before = self.bytes_of()
        with self.assertRaises(web.StaleChecklistError):
            web.apply_pass(self.path, "P.1", item.raw_line)
        self.assertEqual(self.bytes_of(), before, "a refused write must not touch the file")

    def test_inserted_item_shifts_the_identity_and_is_refused(self) -> None:
        item = self.document().item("P.1")
        edited = FIXTURE.replace(
            "## P. 第一个节（#100）\n\n",
            "## P. 第一个节（#100）\n\n- [ ] **新插入的一条** — 正文。\n",
        )
        self.path.write_text(edited, encoding="utf-8")
        with self.assertRaises(web.StaleChecklistError):
            web.apply_pass(self.path, "P.1", item.raw_line)
        self.assertIn("- [ ] **新插入的一条**", self.path.read_text(encoding="utf-8"))

    def test_unknown_identity_is_refused(self) -> None:
        with self.assertRaises(web.UnknownItemError):
            web.apply_pass(self.path, "Z.9", "- [ ] 随便")

    def test_already_checked_is_refused(self) -> None:
        item = self.document().item("P.2")
        with self.assertRaises(web.AlreadyCheckedError):
            web.apply_pass(self.path, "P.2", item.raw_line)


class WritebackTests(ChecklistCase):
    def test_pass_flips_exactly_one_checkbox_character(self) -> None:
        document = self.document()
        item = document.item("P.1")
        before = web.split_lines(self.bytes_of().decode("utf-8"))
        written = web.apply_pass(self.path, "P.1", item.raw_line)
        after = web.split_lines(self.bytes_of().decode("utf-8"))
        self.assertEqual(len(before), len(after), "no line is added or removed")
        for index, (old, new) in enumerate(zip(before, after)):
            if index == item.line_index:
                self.assertEqual(new, old[:3] + "x" + old[4:], "exactly the checkbox char changed")
            else:
                self.assertEqual(new, old, f"line {index} must stay byte-identical")
        self.assertTrue(written.checked)
        self.assertEqual(written.identity, "P.1")

    def test_other_items_stay_unchecked(self) -> None:
        document = self.document()
        web.apply_pass(self.path, "P.1", document.item("P.1").raw_line)
        remaining = checkbox_lines(self.path.read_text(encoding="utf-8"))
        self.assertEqual(remaining[0][:5], "- [x]")
        self.assertEqual(remaining[1][:5], "- [x]", "the fixture's P.2 was already checked")
        self.assertEqual(remaining[2][:5], "- [ ]", "P.3 must stay unchecked")
        self.assertEqual(remaining[3][:5], "- [ ]", "Q.1 must stay unchecked")

    def test_crlf_line_endings_are_preserved(self) -> None:
        crlf = self.dir / "crlf.md"
        crlf.write_bytes(FIXTURE.replace("\n", "\r\n").encode("utf-8"))
        document = self.document(crlf)
        item = document.item("P.1")
        web.apply_pass(crlf, "P.1", item.raw_line)
        text = crlf.read_bytes().decode("utf-8")
        expected = FIXTURE.replace("\n", "\r\n").replace(
            "- [ ] **P 节第一条", "- [x] **P 节第一条", 1
        )
        self.assertEqual(text, expected)
        self.assertNotIn("\n", text.replace("\r\n", ""), "no bare LF may creep in")

    def test_no_extra_file_is_left_behind(self) -> None:
        names = self.names()
        document = self.document()
        web.apply_pass(self.path, "P.1", document.item("P.1").raw_line)
        self.assertEqual(self.names(), names, "the writeback creates no audit/temp file")

    def test_file_mode_is_preserved(self) -> None:
        self.path.chmod(0o640)
        document = self.document()
        web.apply_pass(self.path, "P.1", document.item("P.1").raw_line)
        self.assertEqual(stat.S_IMODE(self.path.stat().st_mode), 0o640)


class AtomicWriteTests(ChecklistCase):
    def test_failed_swap_keeps_the_original_and_no_temp(self) -> None:
        before = self.bytes_of()
        names = self.names()
        with mock.patch.object(web.os, "replace", side_effect=OSError("boom")):
            with self.assertRaises(OSError):
                web.atomic_write_text(self.path, "replacement text\n")
        self.assertEqual(self.bytes_of(), before)
        self.assertEqual(self.names(), names, "a failed swap must remove its temp file")


class EvidenceTests(ChecklistCase):
    def test_runner_envelope_is_flattened(self) -> None:
        evidence = self.dir / "evidence.json"
        evidence.write_text(
            json.dumps(
                {
                    "schema": "rstxt-suite/evidence/v1",
                    "scenario": "ipc_seam",
                    "status": "pass",
                    "artifacts": {"search.total": 3, "preview.source": "disk"},
                }
            ),
            encoding="utf-8",
        )
        records = web.load_evidence([evidence])
        self.assertEqual(len(records), 1)
        self.assertEqual(records[0].label, "ipc_seam")
        self.assertEqual(records[0].status, "pass")
        self.assertIsNone(records[0].item)
        values = dict(records[0].values)
        self.assertEqual(values["artifacts.search.total"], "3")
        self.assertEqual(values["artifacts.preview.source"], "disk")

    def test_item_bound_record_and_nested_a11y_status(self) -> None:
        evidence = self.dir / "a11y.json"
        evidence.write_text(
            json.dumps(
                [
                    {
                        "item": "S.1",
                        "a11y": {"status": "not_run", "summary": {"batches": 0}},
                    }
                ]
            ),
            encoding="utf-8",
        )
        record = web.load_evidence([evidence])[0]
        self.assertEqual(record.item, "S.1")
        self.assertEqual(record.status, "not_run")
        self.assertEqual(record.label, "a11y")

    def test_non_json_evidence_is_reported_with_its_path(self) -> None:
        evidence = self.dir / "broken.json"
        evidence.write_text("not json", encoding="utf-8")
        with self.assertRaises(web.EvidenceError) as caught:
            web.load_evidence([evidence])
        self.assertIn("broken.json", str(caught.exception))


class RenderTests(ChecklistCase):
    def page(self, section: str = "P", **kwargs) -> str:
        return web.render_page(self.document(), section, token="tok", **kwargs)

    def test_prose_is_escaped(self) -> None:
        page = self.page()
        self.assertIn("&lt;script&gt;alert(1)&lt;/script&gt;", page)
        self.assertNotIn("<script>alert(1)</script>", page)

    def test_only_the_requested_section_is_rendered(self) -> None:
        page = self.page("P")
        self.assertIn("P 节第一条", page)
        self.assertNotIn("Q 节第一条", page)
        self.assertNotIn("AB 节第一条", page)

    def test_pass_and_fail_controls_carry_the_identity_and_token(self) -> None:
        page = self.page()
        self.assertIn('data-verdict="pass"', page)
        self.assertIn('data-verdict="fail"', page)
        self.assertIn('data-item="P.1"', page)
        self.assertIn("tok", page)
        self.assertIn("不产生审计文件", page)

    def test_item_level_evidence_is_rendered_on_its_card(self) -> None:
        record = web.EvidenceRecord(
            source="x.json",
            label="a11y_seam",
            status="verified",
            item="P.1",
            values=(("a11y.summary.a11y_values_read", "2"),),
        )
        page = self.page(evidence=[record])
        self.assertIn("a11y.summary.a11y_values_read", page)
        self.assertIn("a11y_seam", page)
        self.assertIn("x.json", page, "the evidence source path is visible on the card")
        self.assertIn("st-pass", page)

    def test_section_wide_evidence_is_rendered_once(self) -> None:
        record = web.EvidenceRecord(
            source="x.json",
            label="ipc_seam",
            status="pass",
            item=None,
            values=(("artifacts.total", "7"),),
        )
        page = self.page(evidence=[record])
        self.assertIn("本节级证据", page)
        self.assertEqual(page.count("本节级证据</h2>"), 1)

    def test_section_without_items_is_refused(self) -> None:
        with self.assertRaises(web.ChecklistWebError):
            web.render_page(self.document(), "C", token="tok")

    def test_already_checked_item_cannot_be_clicked_again(self) -> None:
        page = self.page()
        card = page.split('data-item="P.2"')[1].split("</li>")[0]
        self.assertIn('data-checked="1"', page.split('data-item="P.2"')[0] + card)
        self.assertEqual(card.count(" disabled"), 2, "a checked item offers no verdict button")
        unchecked = page.split('data-item="P.1"')[1].split("</li>")[0]
        self.assertNotIn(" disabled", unchecked, "an unchecked item stays clickable")

    def test_stale_item_renders_its_own_note_not_a_fail(self) -> None:
        page = self.page(stale=["P.1"])
        self.assertIn('class="item stale" data-item="P.1"', page)
        card = page.split('data-item="P.1"')[1].split("data-item=")[0]
        self.assertNotIn(" failed", card.split(">")[0])
        self.assertNotIn("FAIL：清单保持未勾", card)
        self.assertIn("写入被拒绝（stale）", card)
        self.assertIn('data-checked="0"', card)


class ServerCase(ChecklistCase):
    def start(self, section: str = "P", ticket: str = "100", evidence=()):
        app = web.ChecklistApp(
            checklist_path=self.path, section=section, ticket=ticket, evidence=evidence
        )
        httpd = web.make_server(app, port=0)
        thread = threading.Thread(
            target=httpd.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True
        )
        thread.start()

        def stop() -> None:
            httpd.shutdown()
            httpd.server_close()
            thread.join(5)

        self.addCleanup(stop)
        return app, httpd

    def request(self, httpd, method: str, path: str, payload=None) -> tuple[int, str]:
        address = httpd.server_address
        conn = HTTPConnection(str(address[0]), int(address[1]), timeout=5)
        try:
            body = None
            headers = {}
            if payload is not None:
                body = json.dumps(payload).encode("utf-8")
                headers["Content-Type"] = "application/json"
            conn.request(method, path, body=body, headers=headers)
            response = conn.getresponse()
            return response.status, response.read().decode("utf-8")
        finally:
            conn.close()


class ServerTests(ServerCase):
    def test_binds_loopback_only(self) -> None:
        _, httpd = self.start()
        self.assertEqual(httpd.server_address[0], "127.0.0.1")
        app = web.ChecklistApp(checklist_path=self.path, section="P")
        for host in ("0.0.0.0", "::", "localhost", "192.168.1.10"):
            with self.assertRaises(ValueError):
                web.make_server(app, host=host)

    def test_health_and_page(self) -> None:
        _, httpd = self.start(evidence=())
        status, body = self.request(httpd, "GET", "/")
        self.assertEqual(status, 200)
        self.assertIn("P 节第一条", body)
        status, body = self.request(httpd, "GET", "/health")
        self.assertEqual(status, 200)
        health = json.loads(body)
        self.assertEqual(health["bind"], "127.0.0.1")
        self.assertEqual(health["section"], "P")
        self.assertEqual(health["items"], 3)
        self.assertEqual(health["ticket"], "100")
        self.assertEqual(self.request(httpd, "GET", "/nope")[0], 404)

    def test_startup_alone_checks_nothing(self) -> None:
        before = self.bytes_of()
        _, httpd = self.start()
        self.request(httpd, "GET", "/")
        self.request(httpd, "GET", "/health")
        self.assertEqual(self.bytes_of(), before, "the suite never checks a box by itself")

    def test_fail_marks_the_page_only(self) -> None:
        before = self.bytes_of()
        _, httpd = self.start()
        status, body = self.request(
            httpd, "POST", "/verdict", {"token": web_token(httpd), "id": "P.1", "verdict": "fail"}
        )
        self.assertEqual(status, 200)
        answer = json.loads(body)
        self.assertTrue(answer["ok"])
        self.assertFalse(answer["checked"])
        self.assertEqual(answer["marked"], "fail")
        self.assertEqual(self.bytes_of(), before, "FAIL must leave the checklist untouched")
        page = self.request(httpd, "GET", "/")[1]
        self.assertIn('class="item failed" data-item="P.1"', page)

    def test_pass_flips_exactly_one_line(self) -> None:
        before = web.split_lines(self.bytes_of().decode("utf-8"))
        _, httpd = self.start()
        status, body = self.request(
            httpd, "POST", "/verdict", {"token": web_token(httpd), "id": "P.1", "verdict": "pass"}
        )
        self.assertEqual(status, 200)
        answer = json.loads(body)
        self.assertTrue(answer["checked"])
        self.assertEqual(answer["line"][:5], "- [x]")
        after = web.split_lines(self.bytes_of().decode("utf-8"))
        changed = [index for index, (old, new) in enumerate(zip(before, after)) if old != new]
        self.assertEqual(len(changed), 1, "exactly one line changed")
        self.assertEqual(after[changed[0]], before[changed[0]][:3] + "x" + before[changed[0]][4:])
        page = self.request(httpd, "GET", "/")[1]
        self.assertIn('data-item="P.1" data-checked="1"', page)

    def test_wrong_token_is_refused(self) -> None:
        before = self.bytes_of()
        _, httpd = self.start()
        status, _ = self.request(
            httpd, "POST", "/verdict", {"token": "nope", "id": "P.1", "verdict": "pass"}
        )
        self.assertEqual(status, 403)
        self.assertEqual(self.bytes_of(), before)

    def test_unknown_or_foreign_item_is_refused(self) -> None:
        before = self.bytes_of()
        _, httpd = self.start()
        for identity in ("Z.9", "Q.1"):
            status, _ = self.request(
                httpd, "POST", "/verdict", {"token": web_token(httpd), "id": identity, "verdict": "pass"}
            )
            self.assertEqual(status, 404, identity)
        self.assertEqual(self.bytes_of(), before)

    def test_bad_payload_is_refused(self) -> None:
        before = self.bytes_of()
        _, httpd = self.start()
        token = web_token(httpd)
        for payload in (
            {"token": token, "id": ["P.1"], "verdict": "pass"},
            {"token": token, "id": "P.1", "verdict": "maybe"},
            {"token": token},
            [],
        ):
            status, _ = self.request(httpd, "POST", "/verdict", payload)
            self.assertEqual(status, 400, payload)
        self.assertEqual(self.bytes_of(), before)

    def test_stale_edit_is_refused_without_overwriting(self) -> None:
        _, httpd = self.start()
        edited = FIXTURE.replace("P 节第一条（触发词：alpha）", "P 节第一条（触发词：alpha，人改了）")
        self.path.write_text(edited, encoding="utf-8")
        before = self.bytes_of()
        status, body = self.request(
            httpd, "POST", "/verdict", {"token": web_token(httpd), "id": "P.1", "verdict": "pass"}
        )
        self.assertEqual(status, 409)
        answer = json.loads(body)
        self.assertTrue(answer["stale"])
        self.assertFalse(answer["checked"])
        self.assertEqual(self.bytes_of(), before, "the concurrent edit must win")

    def test_refused_stale_pass_is_not_a_fail_verdict(self) -> None:
        """A stale refusal is its own state: never a human FAIL, never a tick."""
        app, httpd = self.start()
        edited = FIXTURE.replace("P 节第一条（触发词：alpha）", "P 节第一条（触发词：alpha，人改了）")
        self.path.write_text(edited, encoding="utf-8")
        before = self.bytes_of()
        status, body = self.request(
            httpd, "POST", "/verdict", {"token": web_token(httpd), "id": "P.1", "verdict": "pass"}
        )
        self.assertEqual(status, 409)
        self.assertTrue(json.loads(body)["stale"])
        self.assertNotIn("P.1", app.failed, "a refused write must not be recorded as FAIL")
        self.assertEqual(app.health()["failed"], 0)
        self.assertEqual(app.health()["stale"], 1)
        self.assertEqual(self.bytes_of(), before, "the checklist stays unchecked")
        page = self.request(httpd, "GET", "/")[1]
        self.assertNotIn('class="item failed" data-item="P.1"', page)
        card = page.split('data-item="P.1"')[1].split("data-item=")[0]
        self.assertNotIn("FAIL：清单保持未勾", card, "the card must not carry the FAIL note")
        self.assertIn('data-checked="0"', card)
        self.assertIn("[ ]", card)
        self.assertIn("写入被拒绝（stale）", card, "stale is shown as its own refusal")

    def test_page_is_a_startup_snapshot(self) -> None:
        _, httpd = self.start()
        self.path.write_text(
            FIXTURE.replace("P 节第一条（触发词：alpha）", "P 节第一条（启动后改的）"),
            encoding="utf-8",
        )
        page = self.request(httpd, "GET", "/")[1]
        self.assertIn("P 节第一条（触发词：alpha）", page)
        self.assertNotIn("P 节第一条（启动后改的）", page)

    def test_service_creates_no_audit_file(self) -> None:
        names = self.names()
        _, httpd = self.start()
        self.request(httpd, "GET", "/")
        self.request(
            httpd, "POST", "/verdict", {"token": web_token(httpd), "id": "P.1", "verdict": "fail"}
        )
        self.request(
            httpd, "POST", "/verdict", {"token": web_token(httpd), "id": "P.3", "verdict": "pass"}
        )
        self.assertEqual(self.names(), names, "only the checklist may exist in the directory")


def web_token(httpd) -> str:
    return httpd.app.token


class CliTests(ChecklistCase):
    def test_unknown_section_is_refused(self) -> None:
        with self.assertRaises(web.ChecklistWebError):
            web.ChecklistApp(checklist_path=self.path, section="Z")

    def test_section_without_items_is_refused(self) -> None:
        with self.assertRaises(web.ChecklistWebError):
            web.ChecklistApp(checklist_path=self.path, section="C")

    def test_default_checklist_exists(self) -> None:
        self.assertTrue(web.DEFAULT_CHECKLIST.is_file(), web.DEFAULT_CHECKLIST)


if __name__ == "__main__":
    unittest.main()
