#!/usr/bin/env python3
"""Cheap, bounded guard proof for the CI wiring of the suite (#245).

No cargo, no network, no real `~/.rstxt`: this reads ci.yml / run.py /
check-test-count.sh as text and exercises the runner's argv normalization with
a mocked subprocess. It proves four things:

  * the three new scenarios are appended once, at the tail of SCENARIOS;
  * both CI jobs run the SAME explicit non-GUI id list, and no GUI seam can be
    dragged in by a glob / "all";
  * count drift stays WARN-ONLY while cargo test / suite failures propagate;
  * a `python3` child is rewritten to the interpreter that owns run.py, and
    the envelope's `command` field is the argv that actually ran.

RED case: change a CI scenario id (e.g. backend_coverage -> gui_coverage) and
this fails immediately. GREEN case: the committed wiring passes. Both are
millisecond-scale text/mock checks — no CI-length wait.

Run: python3 -m unittest discover -s scripts/suite -p 'test_ci_wiring.py' -v
"""

from __future__ import annotations

import importlib.util
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SUITE_DIR = Path(__file__).resolve().parent
ROOT = SUITE_DIR.parents[1]
RUN_PY = SUITE_DIR / "run.py"
CI_YML = ROOT / ".github" / "workflows" / "ci.yml"
COUNT_SH = ROOT / "scripts" / "check-test-count.sh"

_spec = importlib.util.spec_from_file_location("suite_run_ci", RUN_PY)
run = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
sys.modules["suite_run_ci"] = run  # dataclass resolves annotations via sys.modules
_spec.loader.exec_module(run)

GUI_SCENARIOS = frozenset({"a11y_seam", "gui_coverage", "windows_coverage"})
EXPECTED_CI = ("datadir_isolation", "pure_functions", "ipc_seam", "backend_coverage")
NEW_SCENARIOS = ("backend_coverage", "gui_coverage", "windows_coverage")


def job_blocks(text: str) -> dict[str, str]:
    """Split ci.yml into its two-space-indented job bodies (no YAML dep)."""
    blocks: dict[str, str] = {}
    current: str | None = None
    buf: list[str] = []
    in_jobs = False
    for line in text.splitlines():
        if line.startswith("jobs:"):
            in_jobs = True
            continue
        if not in_jobs:
            continue
        match = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line)
        if match:
            if current is not None:
                blocks[current] = "\n".join(buf)
            current = match.group(1)
            buf = []
        elif current is not None:
            buf.append(line)
    if current is not None:
        blocks[current] = "\n".join(buf)
    return blocks


def steps_of(block: str) -> list[tuple[str, str]]:
    """Return (name, body) for each `- name:` step in one job body."""
    steps: list[tuple[str, str]] = []
    name: str | None = None
    body: list[str] = []
    for line in block.splitlines():
        stripped = line.strip()
        if stripped.startswith("- name:"):
            if name is not None:
                steps.append((name, "\n".join(body)))
            name = stripped[len("- name:") :].strip()
            body = []
        elif name is not None:
            body.append(line)
    if name is not None:
        steps.append((name, "\n".join(body)))
    return steps


def suite_step(block: str) -> str:
    found = [body for name, body in steps_of(block) if name.startswith("Suite -")]
    if len(found) != 1:
        raise AssertionError(f"expected exactly one suite step, saw {len(found)}")
    return found[0]


class ScenarioContract(unittest.TestCase):
    def test_three_new_scenarios_appended_once_at_tail(self):
        ids = list(run.SCENARIOS)
        self.assertEqual(ids[-3:], list(NEW_SCENARIOS), "new entries appended at the tail")
        self.assertEqual(len(ids), len(set(ids)), "no duplicate scenario id")
        for name in NEW_SCENARIOS:
            scenario = run.SCENARIOS[name]
            self.assertEqual(scenario.id, name)
            self.assertEqual(scenario.command, ("python3", f"scripts/suite/{name}.py"))
            self.assertTrue((ROOT / scenario.command[1]).is_file(), "scenario script exists")

    def test_ci_list_is_every_non_gui_scenario_and_nothing_else(self):
        self.assertEqual(set(run.SCENARIOS) - GUI_SCENARIOS, set(run.CI_SCENARIOS))
        self.assertEqual(tuple(run.CI_SCENARIOS), EXPECTED_CI)
        self.assertFalse(GUI_SCENARIOS & set(run.CI_SCENARIOS), "GUI seams never in CI")
        self.assertEqual(run.CI_DIRECT_SCENARIOS, ("backend_coverage",))
        self.assertEqual(
            set(run.CI_RUNNER_SCENARIOS) | set(run.CI_DIRECT_SCENARIOS),
            set(run.CI_SCENARIOS),
        )

    def test_docstring_states_the_extension_contract(self):
        doc = run.__doc__ or ""
        self.assertIn("consumes a DataDir", doc)
        self.assertIn("not_run", doc)
        self.assertIn("artifacts", doc)


class CiWiring(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.text = CI_YML.read_text(encoding="utf-8")
        cls.jobs = job_blocks(cls.text)

    def test_both_jobs_run_the_same_explicit_non_gui_ids(self):
        self.assertEqual(set(self.jobs), {"build", "windows"})
        for job in ("build", "windows"):
            body = suite_step(self.jobs[job])
            match = re.search(r"for scenario in ([^;]+); do", body)
            self.assertIsNotNone(match, f"{job}: explicit scenario loop present")
            ids = match.group(1).split()  # type: ignore[union-attr]
            self.assertEqual(ids, list(run.CI_RUNNER_SCENARIOS), f"{job}: literal ids match run.py")
            direct = [
                name
                for name in re.findall(r'"\$SUITE_PY" scripts/suite/(\w+)\.py', body)
                if name != "run"  # the runner itself is invoked by the loop above
            ]
            self.assertEqual(tuple(direct), run.CI_DIRECT_SCENARIOS, f"{job}: direct invocations")
            self.assertEqual(set(ids) | set(direct), set(run.CI_SCENARIOS))
            self.assertFalse(GUI_SCENARIOS.intersection(ids), f"{job}: no GUI seam in loop")
            self.assertFalse(GUI_SCENARIOS.intersection(direct), f"{job}: no GUI seam direct")
            self.assertIn("set -e", body, f"{job}: a scenario failure stops the step")
            self.assertIn('"$SUITE_PY" scripts/suite/run.py "$scenario"', body)
            self.assertNotIn("continue-on-error", self.jobs[job])

    def test_setup_python_and_count_gate_in_both_jobs(self):
        for job in ("build", "windows"):
            self.assertIn("actions/setup-python@v5", self.jobs[job])
            self.assertIn("bash scripts/check-test-count.sh", self.jobs[job])
        self.assertIn("SUITE_PY: python3", suite_step(self.jobs["build"]))
        self.assertIn("SUITE_PY: python", suite_step(self.jobs["windows"]))

    def test_gui_seams_never_appear_in_any_ci_invocation(self):
        for name in sorted(GUI_SCENARIOS):
            self.assertNotIn(f"run.py {name}", self.text)
            self.assertNotIn(f"for scenario in {name}", self.text)
            self.assertNotIn(f"scripts/suite/{name}.py", self.text)

    def test_red_is_attributed_not_rerun_away(self):
        self.assertIn("按失败 job", self.text)
        self.assertIn("不靠重跑", self.text)
        self.assertNotIn("continue-on-error", self.text)
        self.assertNotIn("re-run", self.text.lower())


class CountGate(unittest.TestCase):
    def test_drift_warns_but_cargo_failure_propagates(self):
        script = COUNT_SH.read_text(encoding="utf-8")
        self.assertIn('if [ "$status" -ne 0 ]', script)
        self.assertIn('exit "$status"', script, "cargo test failure is not swallowed")
        self.assertIn("::warning::", script)
        self.assertIn("exit 0", script, "drift is warn-only")


class PythonChild(unittest.TestCase):
    def test_leading_python_is_the_running_interpreter(self):
        self.assertEqual(
            run.python_command(("python3", "scripts/suite/pure_functions.py")),
            [sys.executable, "scripts/suite/pure_functions.py"],
        )
        self.assertEqual(run.python_command(("cargo", "test")), ["cargo", "test"])

    def test_envelope_command_is_the_argv_actually_executed(self):
        """The evidence field is computed from the real subprocess call."""
        with tempfile.TemporaryDirectory(prefix="rstxt-ci-wiring-") as tmp:
            fake = subprocess.CompletedProcess(
                args=[], returncode=0, stdout="SUITE_ARTIFACT\tobserved.ok\ttrue\n", stderr=""
            )
            out = io.StringIO()
            with (
                mock.patch.object(run.subprocess, "run", return_value=fake) as call,
                mock.patch.object(sys, "argv", ["run.py", "pure_functions", "--data-dir", tmp]),
                mock.patch.dict(os.environ, {"HOME": tmp}),
                mock.patch("sys.stdout", out),
            ):
                os.environ.pop("RSTXT_HOME", None)
                rc = run.main()
            executed = call.call_args.args[0]
            record = json.loads(out.getvalue().strip().splitlines()[-1])
            self.assertEqual(rc, 0)
            self.assertEqual(record["command"], " ".join(executed))
            self.assertEqual(executed[0], sys.executable)
            self.assertEqual(record["status"], "pass")


if __name__ == "__main__":
    unittest.main()
