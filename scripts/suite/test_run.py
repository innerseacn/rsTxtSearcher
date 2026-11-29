#!/usr/bin/env python3
"""Cheap, bounded guard proof for scripts/suite/run.py (#236).

No cargo, no network, no real `~/.rstxt`: exercises the runner's own
resolution + digest logic against synthetic dirs under mkdtemp. The RED case
writes into the caller's real DataDir (guard must flip to unchanged=false);
the GREEN case writes only into the scenario dir (guard must stay unchanged).

Run: python3 -m unittest discover -s scripts/suite -p 'test_*.py' -v
"""

from __future__ import annotations

import importlib.util
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

RUN_PY = Path(__file__).with_name("run.py")
_spec = importlib.util.spec_from_file_location("suite_run", RUN_PY)
run = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
sys.modules["suite_run"] = run  # dataclass resolves annotations via sys.modules
_spec.loader.exec_module(run)


class GuardProof(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory(prefix="rstxt-guard-proof-")
        self.addCleanup(self._tmp.cleanup)
        self.base = Path(self._tmp.name)

    def test_caller_rstxt_home_is_the_watched_real_data_dir(self):
        caller = self.base / "caller"
        caller.mkdir()
        resolved, watched = run.resolve_real_home(None, str(caller))
        self.assertEqual(resolved, caller, "caller RSTXT_HOME is the real DataDir")
        self.assertIn(caller, watched, "the real DataDir must be watched")

    def test_forensics_override_beats_caller_env(self):
        override = self.base / "forensics"
        override.mkdir()
        caller = self.base / "caller"
        caller.mkdir()
        resolved, _ = run.resolve_real_home(str(override), str(caller))
        self.assertEqual(resolved, override, "--real-home is an explicit override")

    def test_corrupt_pointer_classes_fall_back_to_default(self):
        home = self.base / "home"
        home.mkdir()
        pointer = home / run.POINTER_FILE_NAME
        for body in (
            b"not a pointer line",
            b"current=/a\nbogus=/b\n",
            b"current=/a\ncurrent=/b\n",
            b"previous=/a\n",
            b"\xff\xfe",
        ):
            pointer.write_bytes(body)
            self.assertIsNone(run.read_pointer(pointer), f"corrupt: {body!r}")
        self.assertIsNone(run.read_pointer(home / "absent"), "missing pointer")

    def test_pointer_current_then_previous_only_when_dir(self):
        home = self.base / "home2"
        home.mkdir()
        pointer = home / run.POINTER_FILE_NAME
        current = self.base / "current"
        previous = self.base / "previous"
        current.mkdir()
        previous.mkdir()
        pointer.write_text(f"current={current}\nprevious={previous}\n", encoding="utf-8")
        with mock.patch.dict(os.environ, {"HOME": str(home)}):
            os.environ.pop("RSTXT_HOME", None)
            self.assertEqual(run.resolve_real_home(None, None)[0], current)
        current.rmdir()
        with mock.patch.dict(os.environ, {"HOME": str(home)}):
            self.assertEqual(run.resolve_real_home(None, None)[0], previous)

    def test_red_green_guard_digest(self):
        """RED fails when the real dir is written; GREEN passes when it is not."""
        red = self.base / "red"
        red.mkdir()
        green = self.base / "green"
        green.mkdir()
        scenario = self.base / "scenario"
        scenario.mkdir()

        resolved, watched = run.resolve_real_home(None, str(red))
        before = run.digest_watched(watched)
        (resolved / "index").mkdir()
        (resolved / "index" / "meta.json").write_text("{}", encoding="utf-8")
        after = run.digest_watched(watched)
        self.assertNotEqual(before, after, "RED: write into the real DataDir must be detected")

        resolved, watched = run.resolve_real_home(None, str(green))
        before = run.digest_watched(watched)
        (scenario / "corpus").mkdir()
        (scenario / "corpus" / "alpha.txt").write_text("x", encoding="utf-8")
        after = run.digest_watched(watched)
        self.assertEqual(before, after, "GREEN: a clean real DataDir stays unchanged")


if __name__ == "__main__":
    unittest.main()
