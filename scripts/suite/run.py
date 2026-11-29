#!/usr/bin/env python3
"""Suite scenario runner — one command, one observation scenario (#236).

    python3 scripts/suite/run.py <scenario> [--data-dir PATH] [--real-home PATH]

The command does three things in one shot: create a scenario-private temporary
DataDir (`RSTXT_HOME`), run one real backend scenario against it, and print one
structured evidence record on stdout. The real DataDir is snapshotted before
and after and must be byte-for-byte untouched.

Evidence envelope — ``rstxt-suite/evidence/v1``, the baseline every later seam
slice extends (do not rename these fields; add new ones):

    schema          evidence format version
    scenario        scenario id from SCENARIOS
    command         argv of the executed scenario
    cwd             repository root the command ran in
    data_dir        scenario-private temporary DataDir (RSTXT_HOME)
    real_data_dir   {path, watched, before, after, unchanged}
    artifacts       scenario-specific summary (dotted keys from the subprocess)
    status          "pass" | "fail"
    reason          null on pass, short cause on fail
    kept_at         null on pass, DataDir path retained on fail
    timestamp       UTC ISO-8601

Exit codes: 0 pass, 1 scenario/guard failure, 2 usage error.

Extending the suite (tickets #237+): append an entry to SCENARIOS. A scenario
subprocess must (a) take its DataDir from RSTXT_HOME, (b) print zero or more
``SUITE_ARTIFACT<TAB><dotted.key><TAB><value>`` lines summarizing observable
artifacts, and (c) exit non-zero when any assertion fails. The envelope and the
real-DataDir guard are shared by every scenario and stay defined here only.

The two optional path flags are not part of the normal one-command flow; they
exist so the real-DataDir guard itself can be shown red against a synthetic
"real" home without ever touching the user's ``~/.rstxt``.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

SCHEMA = "rstxt-suite/evidence/v1"
ROOT = Path(__file__).resolve().parents[2]
ARTIFACT_PREFIX = "SUITE_ARTIFACT"
SCENARIO_TIMEOUT_S = 180


@dataclass(frozen=True)
class Scenario:
    id: str
    command: tuple[str, ...]
    description: str


# The single source of truth for runnable scenarios. Later slices append here;
# they must not redefine the envelope or the DataDir guard below.
SCENARIOS: dict[str, Scenario] = {
    "datadir_isolation": Scenario(
        id="datadir_isolation",
        command=(
            "cargo",
            "run",
            "--offline",
            "-p",
            "rstxt-service",
            "--example",
            "suite_datadir_isolation",
        ),
        description="临时 DataDir + schema 预检重建 + 扫描入库的 Registry/Index 落盘事实",
    ),
}


def snapshot_tree(path: Path) -> str:
    """Digest of a tree's observable metadata (path, kind, size, mtime_ns).

    Metadata (not file bytes) keeps the guard bounded even for a large real
    index; any create/write/delete/rename flips size or mtime_ns. A missing
    path is itself a stable digest, so "absent -> present" is detected too.
    """
    h = hashlib.sha256()
    if not path.exists() and not path.is_symlink():
        return "absent:" + h.hexdigest()
    entries: list[tuple[str, str, int, int]] = []
    if path.is_file() or path.is_symlink():
        st = path.lstat()
        entries.append((".", "l" if path.is_symlink() else "f", st.st_size, st.st_mtime_ns))
    else:
        for child in sorted(path.rglob("*"), key=lambda p: p.as_posix()):
            rel = child.relative_to(path).as_posix()
            st = child.lstat()
            kind = "l" if child.is_symlink() else "d" if child.is_dir() else "f"
            entries.append((rel, kind, st.st_size, st.st_mtime_ns))
    for rel, kind, size, mtime_ns in entries:
        h.update(rel.encode("utf-8", "surrogateescape"))
        h.update(b"\0")
        h.update(kind.encode("ascii"))
        h.update(b"\0")
        h.update(str(size).encode("ascii"))
        h.update(b"\0")
        h.update(str(mtime_ns).encode("ascii"))
        h.update(b"\0")
    return h.hexdigest()


def resolve_real_home(override: str | None) -> tuple[Path, list[Path]]:
    """Resolve the real DataDir with the same precedence as core::paths.

    Returns (data_dir, watched_paths). The pointer file is watched as well:
    a relocation must not be mistaken for "real DataDir unchanged".
    """
    home = Path(os.environ.get("USERPROFILE") or os.environ.get("HOME") or ".")
    pointer = home / ".rstxt-location"
    default = home / ".rstxt"
    if override:
        resolved = Path(override)
    else:
        resolved = default
        try:
            lines = pointer.read_text(encoding="utf-8").splitlines()
            values: dict[str, str] = {}
            for line in lines:
                key, sep, value = line.partition("=")
                if sep and key in ("current", "previous") and key not in values:
                    values[key] = value
            current = Path(values["current"]) if values.get("current") else None
            previous = Path(values["previous"]) if values.get("previous") else None
            if current is not None and current.is_dir():
                resolved = current
            elif previous is not None and previous.is_dir():
                resolved = previous
        except (OSError, UnicodeError, ValueError):
            pass  # corrupt pointer -> default, matching core::paths
    return resolved, [resolved, pointer]


def digest_watched(paths: list[Path]) -> str:
    h = hashlib.sha256()
    for path in paths:
        h.update(path.as_posix().encode("utf-8", "surrogateescape"))
        h.update(b"\0")
        h.update(snapshot_tree(path).encode("ascii"))
        h.update(b"\0")
    return h.hexdigest()


def coerce(value: str) -> Any:
    if value == "true":
        return True
    if value == "false":
        return False
    try:
        return int(value)
    except ValueError:
        return value


def parse_artifacts(stdout: str) -> dict[str, Any]:
    artifacts: dict[str, Any] = {}
    for line in stdout.splitlines():
        fields = line.split("\t")
        if len(fields) != 3 or fields[0] != ARTIFACT_PREFIX:
            continue
        target: dict[str, Any] = artifacts
        parts = fields[1].split(".")
        for part in parts[:-1]:
            node = target.setdefault(part, {})
            if not isinstance(node, dict):
                node = {}
                target[part] = node
            target = node
        target[parts[-1]] = coerce(fields[2])
    return artifacts


def main() -> int:
    parser = argparse.ArgumentParser(description="Run one suite observation scenario")
    parser.add_argument("scenario", choices=sorted(SCENARIOS), help="scenario id")
    parser.add_argument("--data-dir", help="use this dir as RSTXT_HOME instead of a fresh temp dir")
    parser.add_argument("--real-home", help="treat this path as the real DataDir (forensics only)")
    parser.add_argument("--keep", action="store_true", help="keep the DataDir even on pass")
    args = parser.parse_args()

    scenario = SCENARIOS[args.scenario]
    owns_dir = args.data_dir is None
    data_dir = Path(args.data_dir) if args.data_dir else Path(
        tempfile.mkdtemp(prefix="rstxt-suite-")
    )
    data_dir.mkdir(parents=True, exist_ok=True)

    real_home, watched = resolve_real_home(args.real_home)
    before = digest_watched(watched)

    env = os.environ.copy()
    env["RSTXT_HOME"] = str(data_dir)
    command = list(scenario.command)
    reason: str | None = None
    try:
        proc = subprocess.run(
            command,
            cwd=ROOT,
            env=env,
            capture_output=True,
            text=True,
            timeout=SCENARIO_TIMEOUT_S,
        )
    except subprocess.TimeoutExpired:
        proc = None
        reason = f"scenario exceeded {SCENARIO_TIMEOUT_S}s"

    after = digest_watched(watched)
    unchanged = before == after
    artifacts = parse_artifacts(proc.stdout) if proc is not None else {}

    if reason is None and proc is not None and proc.returncode != 0:
        tail = "\n".join((proc.stderr or proc.stdout).splitlines()[-12:])
        reason = f"scenario command exited {proc.returncode}: {tail}"
    if reason is None and not artifacts:
        reason = "scenario emitted no SUITE_ARTIFACT lines"
    if reason is None and not unchanged:
        reason = "real DataDir changed during the scenario"

    passed = reason is None
    kept_at: str | None = None
    if not passed or args.keep:
        kept_at = str(data_dir)
    elif owns_dir:
        shutil.rmtree(data_dir, ignore_errors=True)

    record = {
        "schema": SCHEMA,
        "scenario": scenario.id,
        "command": " ".join(command),
        "cwd": str(ROOT),
        "data_dir": str(data_dir),
        "real_data_dir": {
            "path": str(real_home),
            "watched": [str(p) for p in watched],
            "before": before,
            "after": after,
            "unchanged": unchanged,
        },
        "artifacts": artifacts,
        "status": "pass" if passed else "fail",
        "reason": reason,
        "kept_at": kept_at,
        "timestamp": datetime.now(timezone.utc).isoformat(timespec="seconds"),
    }
    # Written after the after-snapshot so the forensic file itself can never
    # be mistaken for a real-DataDir modification.
    if kept_at is not None:
        try:
            (data_dir / "evidence.json").write_text(
                json.dumps(record, ensure_ascii=False, indent=2), encoding="utf-8"
            )
        except OSError:
            pass

    print(json.dumps(record, ensure_ascii=False))
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
