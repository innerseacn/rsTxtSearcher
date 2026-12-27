#!/usr/bin/env python3
"""Pure-function seam scenario for suite #237.

One command, no wrapper shell: the runner invokes this file, which calls the
existing node test executor (``node --test`` — the one behind
``npm run test:csv``) on the pure-function family and translates the result
into run.py's ``SUITE_ARTIFACT`` contract. The tests themselves only call
pure functions (filter-vectors replay + previewHits projection); no DOM, no
rendering, no new dependency.

Evidence emitted (all from the test run, nothing hardcoded here):

    pure_functions.families        comma-separated pure families that ran
    pure_functions.timezones       comma-separated TZ groups re-entered
    pure_functions.zone_digests    tz:sha256-prefix per zone (byte identity)
    pure_functions.reentries       total child re-entries across zones
    pure_functions.cases           golden vector cases replayed
    pure_functions.preview_hits    pure previewHits records asserted
    pure_functions.output          compact JSON of the test evidence lines
    pure_functions.tap_*           test / pass / fail counts from the executor

Exit code mirrors the executor (non-zero on any failed assertion); 2 when the
executor is unavailable or the tests emitted no usable evidence.
"""

from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys

# Windows defaults to cp1252 for stdio; scenario evidence carries Chinese text.
sys.stdout.reconfigure(encoding="utf-8", errors="replace")
sys.stderr.reconfigure(encoding="utf-8", errors="replace")
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TEST_FILE = "frontend/test/pure-fn-seam.test.ts"
EVIDENCE_PREFIX = "SUITE_PURE_EVIDENCE\t"
ARTIFACT_PREFIX = "SUITE_ARTIFACT"


def artifact(key: str, value: object) -> None:
    print(f"{ARTIFACT_PREFIX}\t{key}\t{value}")


def tap_count(output: str, label: str) -> int | None:
    """Parse ``ℹ tests N`` / ``# pass N`` (Node's two TAP summary spellings)."""
    match = re.search(r"(?:^|\n)[ \t]*(?:ℹ|#)?[ \t]*" + label + r"[ \t]+(\d+)", output)
    return int(match.group(1)) if match else None


def main() -> int:
    node = shutil.which("node")
    if node is None:
        print("node not found on PATH", file=sys.stderr)
        return 2

    proc = subprocess.run(
        [node, "--test", TEST_FILE],
        cwd=ROOT,
        capture_output=True,
        text=True, encoding="utf-8", errors="replace",
    )
    output = proc.stdout + "\n" + proc.stderr

    evidence: list[dict[str, object]] = []
    for line in output.splitlines():
        if line.startswith(EVIDENCE_PREFIX):
            try:
                parsed = json.loads(line[len(EVIDENCE_PREFIX) :])
            except json.JSONDecodeError:
                continue
            if isinstance(parsed, dict):
                evidence.append(parsed)

    families: list[str] = []
    zones: list[str] = []
    zone_digests: list[str] = []
    reentries = 0
    cases = 0
    preview_hits = 0
    for item in evidence:
        family = item.get("family")
        if isinstance(family, str):
            families.append(family)
        for zone in item.get("zones", []) or []:
            if isinstance(zone, str) and zone not in zones:
                zones.append(zone)
        for detail in item.get("zoneDetails", []) or []:
            if isinstance(detail, dict) and isinstance(detail.get("tz"), str):
                zone_digests.append(f"{detail['tz']}:{detail.get('digest', '?')}")
        if isinstance(item.get("reentries"), int):
            reentries += item["reentries"]
        if isinstance(item.get("cases"), int):
            cases += item["cases"]
        hits = item.get("hits", 0)
        if item.get("family") == "previewHits" and isinstance(hits, int):
            preview_hits += hits

    tap_tests = tap_count(output, "tests")
    tap_pass = tap_count(output, "pass")
    tap_fail = tap_count(output, "fail")
    for key, value in (
        ("families", ",".join(families) if families else "?"),
        ("timezones", ",".join(zones) if zones else "?"),
        ("zone_digests", ",".join(zone_digests) if zone_digests else "?"),
        ("reentries", reentries),
        ("cases", cases),
        ("preview_hits", preview_hits),
        ("output", json.dumps(evidence, ensure_ascii=False, separators=(",", ":"))),
        ("tap_tests", tap_tests if tap_tests is not None else -1),
        ("tap_pass", tap_pass if tap_pass is not None else -1),
        ("tap_fail", tap_fail if tap_fail is not None else -1),
    ):
        artifact(f"pure_functions.{key}", value)

    if proc.returncode == 0 and (not families or not zones):
        print("tests passed but emitted no family/timezone evidence", file=sys.stderr)
        return 1
    return proc.returncode


if __name__ == "__main__":
    sys.exit(main())
