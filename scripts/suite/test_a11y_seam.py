#!/usr/bin/env python3
"""Cheap, bounded proof for the #239 running-window a11y evidence slice.

No Orca, no window, no screenshot on disk: every adapter answer is built in
memory and injected. The GREEN fixtures must produce a verified evidence
record; each RED fixture (missing adapter, unreadable value, broken contract)
must produce `not_run`/`error` or `orca: N/A（原因）` — never a pass and
never a fabricated tree, rect, measurement or screenshot.

Run: python3 -m unittest discover -s scripts/suite -p 'test_*.py' -v
"""

from __future__ import annotations

import hashlib
import importlib.util
import json
import subprocess
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

SUITE = Path(__file__).resolve().parent

SEAM_PY = SUITE / "a11y_seam.py"
_spec = importlib.util.spec_from_file_location("suite_a11y_seam", SEAM_PY)
seam = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
sys.modules["suite_a11y_seam"] = seam
_spec.loader.exec_module(seam)

RUN_PY = SUITE / "run.py"
_run_spec = importlib.util.spec_from_file_location("suite_run", RUN_PY)
run_mod = importlib.util.module_from_spec(_run_spec)
assert _run_spec.loader is not None
sys.modules["suite_run"] = run_mod
_run_spec.loader.exec_module(run_mod)

TREE = "\n".join(
    [
        "application rstxt-app",
        "  11 搜索框 textbox Value: 报告",
        "  47 分隔条 separator aria-label " + seam.SPLITTER_LABEL,
        "    Value: 76",
        "  48 结果表 table",
    ]
)
RECT = {"x": 1530, "y": 10, "width": 1543, "height": 1871}
SHOT = b"\x89PNG\r\n\x1a\nfake-screenshot-bytes"
SHOT_PATH = r"C:\Users\tester\AppData\Local\Temp\orca\shot.png"
FIXED_NOW = "2026-11-29T00:00:00+00:00"


def snapshot(tree: str = TREE, rect=RECT, shot=SHOT_PATH) -> seam.RawSnapshot:
    return seam.RawSnapshot(tree_text=tree, window=rect, screenshot_path=shot)


def read_shot(_path: str):
    return "/resolved/shot.png", SHOT


class FakeAdapter:
    """In-memory adapter; the last answer repeats if read more often."""

    def __init__(self, answers, *, label: str = "fake-orca") -> None:
        self.answers = list(answers)
        self.label = label
        self.calls = 0

    def describe(self) -> dict:
        return {"orca_cli": self.label}

    def read_state(self, app: str):
        index = min(self.calls, len(self.answers) - 1)
        self.calls += 1
        answer = self.answers[index]
        if isinstance(answer, Exception):
            raise answer
        return answer


def collect(answers, batches=None, **kwargs):
    options = {"read_screenshot": read_shot, "now": lambda: FIXED_NOW}
    options.update(kwargs)
    adapter = FakeAdapter(answers)
    return seam.collect_evidence(adapter, **(batches or {}), **options), adapter


class VerifiedEvidenceTests(unittest.TestCase):
    def test_readings_become_evidence(self):
        record, adapter = collect([snapshot(), snapshot()])
        self.assertEqual(record["status"], "verified")
        self.assertTrue(record["verified"])
        self.assertIsNone(record["reason"])
        self.assertEqual(record["schema"], "rstxt-suite/a11y-evidence/v1")
        self.assertEqual(record["window"], RECT)
        self.assertEqual(record["host"]["orca_cli"], "fake-orca")
        self.assertEqual(record["host"]["host_os"], seam.os.name)
        self.assertEqual(adapter.calls, 2)

        first = record["batches"][0]
        self.assertEqual(first["generation"], 1)
        self.assertEqual(first["captured_at"], FIXED_NOW)
        self.assertEqual(
            first["measurements"]["splitter.aria_valuenow"], {"status": "read", "value": 76}
        )
        self.assertEqual(first["measurements"]["window.width"]["value"], 1543)
        self.assertEqual(
            first["tree"]["sha256"], hashlib.sha256(TREE.encode("utf-8")).hexdigest()
        )
        self.assertEqual(first["screenshot"]["sha256"], hashlib.sha256(SHOT).hexdigest())
        self.assertEqual(first["screenshot"]["bytes"], len(SHOT))
        self.assertEqual(first["screenshot"]["path"], SHOT_PATH)

        self.assertEqual(record["summary"]["batches"], 2)
        self.assertEqual(record["summary"]["fresh_reads"], 2)
        self.assertEqual(record["summary"]["screenshots"], 2)
        self.assertEqual(record["summary"]["measurements_na"], 0)
        self.assertEqual(record["summary"]["a11y_values_read"], 2)
        self.assertEqual(record["summary"]["geometry_read"], 6)
        self.assertTrue(record["summary"]["geometry_stable"])
        self.assertEqual(record["items"][0], {"id": "window.width", "status": "read", "value": 1543})

    def test_single_batch_cannot_claim_geometry_stable(self):
        one = (seam.Batch("single", "单批"),)
        record, _ = collect([snapshot()], batches={"batches": one})
        self.assertEqual(record["status"], "verified")
        self.assertIsNone(
            record["summary"]["geometry_stable"], "one batch is unknown, never stable"
        )
        self.assertEqual(record["summary"]["a11y_values_read"], 1)
        self.assertEqual(record["summary"]["geometry_read"], 3)

    def test_every_batch_rereads_the_tree(self):
        second_tree = TREE.replace("Value: 76", "Value: 61")
        second = seam.RawSnapshot(second_tree, dict(RECT, width=1500), SHOT_PATH)
        record, adapter = collect([snapshot(), second])
        self.assertEqual(adapter.calls, 2, "one fresh get-app-state per batch")
        self.assertEqual([b["generation"] for b in record["batches"]], [1, 2])
        self.assertNotEqual(
            record["batches"][0]["tree"]["sha256"],
            record["batches"][1]["tree"]["sha256"],
            "each batch keeps its own tree digest, never a cached text",
        )
        self.assertEqual(
            record["batches"][1]["measurements"]["splitter.aria_valuenow"]["value"], 61
        )
        self.assertFalse(record["summary"]["geometry_stable"])
        self.assertEqual(record["status"], "verified", "a moved window is evidence, not a failure")

    def test_read_aria_valuenow_stays_inside_the_labelled_block(self):
        self.assertEqual(seam.read_aria_valuenow(TREE, seam.SPLITTER_LABEL), 76)
        self.assertIsNone(seam.read_aria_valuenow(TREE, "不存在的标签"))
        self.assertIsNone(seam.read_aria_valuenow("", seam.SPLITTER_LABEL))
        sibling = "  47 " + seam.SPLITTER_LABEL + "\n  48 其它 Value: 99"
        self.assertIsNone(
            seam.read_aria_valuenow(sibling, seam.SPLITTER_LABEL),
            "a later sibling's value must not be claimed as the splitter ratio",
        )


class HonestGapTests(unittest.TestCase):
    def test_missing_adapter_is_not_run_and_invents_nothing(self):
        record, _ = collect([seam.AdapterUnavailable("orca app not running: rstxt-app")])
        self.assertEqual(record["status"], "not_run")
        self.assertFalse(record["verified"])
        self.assertIn("not running", record["reason"])
        self.assertIsNone(record["window"])
        self.assertEqual(record["batches"], [])
        self.assertEqual(record["items"], [])
        self.assertEqual(record["summary"]["screenshots"], 0)
        self.assertEqual(record["summary"]["fresh_reads"], 0)
        self.assertIsNone(record["summary"]["geometry_stable"], "unknown, not a vacuous true")
        self.assertNotIn("PASS", json.dumps(record, ensure_ascii=False))

    def test_unreadable_measurement_is_na_never_pass(self):
        tree = TREE.replace(seam.SPLITTER_LABEL, "其它节点")
        one = (seam.Batch("single", "单批"),)
        record, _ = collect([snapshot(tree=tree)], batches={"batches": one})
        measurement = record["batches"][0]["measurements"]["splitter.aria_valuenow"]
        self.assertTrue(measurement["status"].startswith(seam.NA_PREFIX + "（"))
        self.assertNotIn("value", measurement)
        item = next(i for i in record["items"] if i["id"] == "splitter.aria_valuenow")
        self.assertTrue(item["status"].startswith("orca: N/A（"))
        self.assertNotIn(item["status"].lower(), {"pass", "passed", "ok"})
        # The rect + screenshot still verify the batch; only the value is N/A.
        self.assertEqual(record["status"], "verified")
        self.assertEqual(record["summary"]["measurements_na"], 1)
        self.assertEqual(record["summary"]["geometry_read"], 3)
        self.assertEqual(
            record["summary"]["a11y_values_read"],
            0,
            "a window rect is geometry, not an accessibility control value",
        )
        self.assertIsNone(
            record["summary"]["geometry_stable"], "one batch is unknown, never stable"
        )

    def test_contract_violations_are_error_not_pass(self):
        cases = {
            "missing rect": snapshot(rect=None),
            "non-int rect": snapshot(rect=dict(RECT, width="1543")),
            "zero width": snapshot(rect=dict(RECT, width=0)),
            "empty tree": snapshot(tree="  \n\t\n"),
            "no screenshot path": seam.RawSnapshot(TREE, RECT, None),
            "not a snapshot": {"tree": TREE},
        }
        for label, answer in cases.items():
            with self.subTest(case=label):
                record, _ = collect([answer])
                self.assertEqual(record["status"], "error", label)
                self.assertFalse(record["verified"])
                self.assertEqual(seam.exit_code(record, host_os="posix"), 1)
                self.assertIsNone(record["window"])

    def test_unreadable_screenshot_is_error(self):
        def missing(_path: str):
            raise FileNotFoundError("no such screenshot")

        record, _ = collect([snapshot()], read_screenshot=missing)
        self.assertEqual(record["status"], "error")
        self.assertIn("screenshot unreadable", record["reason"])
        self.assertEqual(record["batches"], [])

    def test_empty_screenshot_is_error(self):
        record, _ = collect([snapshot()], read_screenshot=lambda _p: ("/x.png", b""))
        self.assertEqual(record["status"], "error")
        self.assertIn("screenshot is empty", record["reason"])

    def test_exit_code_policy(self):
        verified, _ = collect([snapshot()])
        not_run, _ = collect([seam.AdapterUnavailable("no window")])
        self.assertEqual(seam.exit_code(verified), 0)
        self.assertEqual(seam.exit_code(not_run), 0, "no GUI host here: honest not-run")
        self.assertEqual(seam.exit_code(not_run, host_os="nt"), 1, "Windows expects the window")
        self.assertEqual(seam.exit_code({"status": "error", "host": {}}), 1)


class ArtifactTests(unittest.TestCase):
    def parse(self, record):
        lines = seam.artifact_lines(record)
        for line in lines:
            self.assertTrue(line.startswith("SUITE_ARTIFACT\t"))
            self.assertEqual(len(line.split("\t")), 3, line)
        return run_mod.parse_artifacts("\n".join(lines))

    def test_verified_artifacts_carry_verdict_rect_and_screenshot(self):
        record, _ = collect([snapshot(), snapshot()])
        parsed = self.parse(record)
        self.assertEqual(parsed["a11y"]["status"], "verified")
        self.assertIs(parsed["a11y"]["verified"], True)
        self.assertEqual(parsed["a11y"]["window"]["rect"], "1530,10,1543,1871")
        self.assertEqual(parsed["a11y"]["window"]["source"], "snapshot.window")
        batch = parsed["a11y"]["batch"]["geometry"]
        self.assertEqual(batch["measurement"]["splitter"]["aria_valuenow"], 76)
        self.assertEqual(batch["screenshot"]["sha256"], hashlib.sha256(SHOT).hexdigest())
        self.assertEqual(batch["screenshot"]["bytes"], len(SHOT))
        self.assertEqual(json.loads(parsed["a11y"]["evidence_json"]), record)
        self.assertEqual(parsed["a11y"]["summary"]["fresh_reads"], 2)
        self.assertEqual(parsed["a11y"]["summary"]["a11y_values_read"], 2)
        self.assertEqual(parsed["a11y"]["summary"]["geometry_read"], 6)
        self.assertNotIn(
            "measurements_read",
            parsed["a11y"]["summary"],
            "geometry and control values are counted separately now",
        )
        self.assertEqual(parsed["a11y"]["adapter"]["read_only"], True)
        self.assertEqual(parsed["a11y"]["adapter"]["launched_window"], False)
        self.assertIn("snapshot.window", parsed["a11y"]["observation_surface"])

    def test_not_run_artifacts_invent_no_window(self):
        record, _ = collect([seam.AdapterUnavailable("orca CLI not found")])
        parsed = self.parse(record)
        self.assertEqual(parsed["a11y"]["status"], "not_run")
        self.assertIs(parsed["a11y"]["verified"], False)
        self.assertNotIn("window", parsed["a11y"])
        self.assertNotIn("batch", parsed["a11y"])
        self.assertEqual(parsed["a11y"]["summary"]["batches"], 0)
        self.assertEqual(parsed["a11y"]["summary"]["a11y_values_read"], 0)
        self.assertEqual(parsed["a11y"]["summary"]["geometry_read"], 0)
        self.assertEqual(parsed["a11y"]["summary"]["geometry_stable"], "unknown")


class ManualTestItemTests(unittest.TestCase):
    """The evidence must point at a checkbox a human can actually tick (#239)."""

    def test_manual_test_item_resolves_to_a_real_checklist_checkbox(self):
        checklist = SUITE.parents[1] / "docs" / "manual-test-checklist-archive.md"
        text = checklist.read_text(encoding="utf-8")
        self.assertIn("manual-test-checklist-archive.md", seam.MANUAL_TEST_ITEM)
        self.assertIn("M 节", seam.MANUAL_TEST_ITEM)
        # The pointer must resolve to one real checkbox line; its tick state is
        # not part of the contract — a human may tick it after a PASS handback.
        entry = [
            line
            for line in text.splitlines()
            if line[:6] in ("- [ ] ", "- [x] ")
            and line.startswith("**运行窗口 a11y 读数与截图证据（#239", 6)
        ]
        self.assertEqual(
            len(entry), 1, "exactly one #239 a11y checkbox must exist in the checklist"
        )
        self.assertIn("触发词：a11y / 无障碍 / 证据切片 / a11y_seam / 截图", entry[0])
        self.assertIn("python3 scripts/suite/run.py a11y_seam", entry[0])
        lines = text.splitlines()
        block = "\n".join(lines[lines.index(entry[0]) : lines.index(entry[0]) + 2])
        self.assertIn("a11y_values_read", block)
        self.assertLess(
            text.index("## M. "),
            text.index(entry[0]),
            "the checkbox stays inside the M section it documents",
        )


class CliResolutionTests(unittest.TestCase):
    def test_posix_never_accepts_gnome_orca(self):
        found = seam.resolve_cli(
            env={}, which=lambda name: "/usr/bin/orca" if name == "orca" else None, os_name="posix"
        )
        self.assertIsNone(found, "bare orca on POSIX is the GNOME screen reader")

    def test_orca_ide_and_env_override(self):
        found = seam.resolve_cli(
            env={},
            which=lambda name: "/x/orca-ide" if name == "orca-ide" else None,
            os_name="posix",
        )
        self.assertEqual(found, "/x/orca-ide")
        self.assertEqual(
            seam.resolve_cli(env={seam.CLI_ENV: "/opt/orca"}, which=lambda n: None, os_name="posix"),
            "/opt/orca",
        )
        self.assertEqual(
            seam.resolve_cli(
                env={},
                which=lambda name: r"C:\orca.exe" if name == "orca" else None,
                os_name="nt",
            ),
            r"C:\orca.exe",
        )

    def test_windows_screenshot_path_maps_to_mnt(self):
        path = seam.resolve_screenshot_path(
            r"C:\Users\tester\Temp\orca\shot.png", os_name="posix"
        )
        self.assertEqual(path.as_posix(), "/mnt/c/Users/tester/Temp/orca/shot.png")
        self.assertEqual(
            seam.resolve_screenshot_path("/tmp/a.png", os_name="posix"), Path("/tmp/a.png")
        )


def proc(stdout: str = "", returncode: int = 0, stderr: str = "") -> SimpleNamespace:
    return SimpleNamespace(returncode=returncode, stdout=stdout, stderr=stderr)


def state_json(*, tree=TREE, rect=RECT, shot=SHOT_PATH) -> str:
    return json.dumps(
        {
            "ok": True,
            "result": {
                "snapshot": {"treeText": tree, "window": rect},
                "screenshot": {"path": shot},
            },
        }
    )


class OrcaAdapterTests(unittest.TestCase):
    def test_reads_get_app_state_and_never_launches(self):
        calls = []

        def runner(argv, **kwargs):
            calls.append(argv)
            return proc(state_json())

        adapter = seam.OrcaCliAdapter("orca-ide", runner=runner)
        snap = adapter.read_state("rstxt-app")
        self.assertEqual(snap.tree_text, TREE)
        self.assertEqual(snap.window, RECT)
        self.assertEqual(snap.screenshot_path, SHOT_PATH)
        self.assertEqual(adapter.reads, 1)
        self.assertEqual(adapter.describe(), {"orca_cli": "orca-ide"})
        self.assertEqual(
            calls[0], ["orca-ide", "computer", "get-app-state", "--app", "rstxt-app", "--json"]
        )
        self.assertNotIn("open", calls[0])

    def test_nonzero_exit_keeps_the_json_reason(self):
        body = json.dumps(
            {"ok": False, "error": {"code": "app_not_found", "message": 'appNotFound("rstxt-app")'}}
        )
        adapter = seam.OrcaCliAdapter("orca-ide", runner=lambda argv, **k: proc(body, 1))
        with self.assertRaises(seam.AdapterUnavailable) as caught:
            adapter.read_state("rstxt-app")
        self.assertIn("appNotFound", str(caught.exception))
        self.assertNotIn('"nextSteps"', str(caught.exception))

    def test_nonzero_exit_falls_back_to_stderr_tail(self):
        adapter = seam.OrcaCliAdapter(
            "orca-ide", runner=lambda argv, **k: proc("", 5, "window_not_found: rstxt-app")
        )
        with self.assertRaises(seam.AdapterUnavailable) as caught:
            adapter.read_state("rstxt-app")
        self.assertIn("window_not_found", str(caught.exception))

    def test_ok_false_is_unavailable(self):
        body = json.dumps(
            {
                "ok": False,
                "error": {
                    "code": "app_not_found",
                    "message": 'appNotFound("rstxt-app")',
                },
            }
        )
        adapter = seam.OrcaCliAdapter("orca-ide", runner=lambda argv, **k: proc(body))
        with self.assertRaises(seam.AdapterUnavailable) as caught:
            adapter.read_state("rstxt-app")
        self.assertIn("appNotFound", str(caught.exception))
        self.assertNotIn("{", str(caught.exception), "error objects are reduced to their message")

    def test_missing_snapshot_is_unavailable(self):
        adapter = seam.OrcaCliAdapter(
            "orca-ide", runner=lambda argv, **k: proc(json.dumps({"ok": True, "result": {}}))
        )
        with self.assertRaises(seam.AdapterUnavailable):
            adapter.read_state("rstxt-app")

    def test_bad_json_is_contract_error(self):
        adapter = seam.OrcaCliAdapter("orca-ide", runner=lambda argv, **k: proc("not json"))
        with self.assertRaises(seam.AdapterContractError):
            adapter.read_state("rstxt-app")

    def test_timeout_is_unavailable(self):
        def runner(argv, **kwargs):
            raise subprocess.TimeoutExpired(argv, 60)

        adapter = seam.OrcaCliAdapter("orca-ide", runner=runner)
        with self.assertRaises(seam.AdapterUnavailable) as caught:
            adapter.read_state("rstxt-app")
        self.assertIn("timed out", str(caught.exception))

    def test_adapter_answer_flows_into_verified_evidence(self):
        adapter = seam.OrcaCliAdapter("orca-ide", runner=lambda argv, **k: proc(state_json()))
        record = seam.collect_evidence(adapter, read_screenshot=read_shot, now=lambda: FIXED_NOW)
        self.assertEqual(record["status"], "verified")
        self.assertEqual(record["host"]["orca_cli"], "orca-ide")
        self.assertEqual(adapter.reads, len(seam.DEFAULT_BATCHES))


class NoPassTests(unittest.TestCase):
    def test_no_pass_token_in_any_status(self):
        verified, _ = collect([snapshot(), snapshot()])
        not_run, _ = collect([seam.AdapterUnavailable("no window")])
        for record in (verified, not_run):
            self.assertNotIn("PASS", json.dumps(record, ensure_ascii=False))
            for item in record["items"]:
                self.assertNotIn(str(item["status"]).lower(), {"pass", "passed"})
            for batch in record["batches"]:
                for measurement in batch["measurements"].values():
                    self.assertNotIn(str(measurement["status"]).lower(), {"pass", "passed"})


if __name__ == "__main__":
    unittest.main()
