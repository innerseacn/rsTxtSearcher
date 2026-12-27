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

Exit codes: 0 pass, 1 scenario/guard failure, 2 usage error. For a DataDir
scenario, ``status: pass`` means its assertions held. For a GUI / tool-seam
scenario it means only that an honest record was produced: the real verdict
lives in ``artifacts`` (e.g. ``gui.observation.status``, ``windows.status``),
and ``not_run`` on a host that cannot read the window (WSL, no Orca CLI,
non-Windows) is honest — never a pass claim.

Extending the suite (tickets #237+): append an entry to SCENARIOS. For a
scenario that consumes a DataDir, the subprocess must (a) take its DataDir from
RSTXT_HOME, (b) print zero or more
``SUITE_ARTIFACT<TAB><dotted.key><TAB><value>`` lines summarizing observable
artifacts, (c) exit non-zero when any assertion fails, and (d) leave the
caller's real DataDir untouched. GUI / tool seams (a11y_seam, gui_coverage,
windows_coverage) consume no DataDir: on a host where the window cannot be read
they may honestly emit a ``not_run`` artifact verdict and still exit 0.
backend_coverage emits its own complete ``rstxt-suite/evidence/v1`` JSON record
instead of SUITE_ARTIFACT lines, so CI invokes it directly (see CI_SCENARIOS /
CI_DIRECT_SCENARIOS below). The envelope and the real-DataDir guard are shared
by every runner-driven scenario and stay defined here only.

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

# Windows defaults to cp1252 for stdio; scenario evidence carries Chinese text.
sys.stdout.reconfigure(encoding="utf-8", errors="replace")
sys.stderr.reconfigure(encoding="utf-8", errors="replace")
import tempfile
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

SCHEMA = "rstxt-suite/evidence/v1"
ROOT = Path(__file__).resolve().parents[2]
ARTIFACT_PREFIX = "SUITE_ARTIFACT"
SCENARIO_TIMEOUT_S = 180
# Mirrors core::paths::POINTER_FILE_NAME — keep in sync with the Rust source.
POINTER_FILE_NAME = ".rstxt-location"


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
    "pure_functions": Scenario(
        id="pure_functions",
        command=(
            "python3",
            "scripts/suite/pure_functions.py",
        ),
        description="纯函数族：筛选向量多时区重入一致 + previewHits 纯投影，零 DOM/渲染",
    ),
    "ipc_seam": Scenario(
        id="ipc_seam",
        command=(
            "python3",
            "scripts/suite/ipc_seam.py",
        ),
        description="临时 DataDir 的 search/preview 响应契约 + CLI/MCP 只读双轨零写快照",
    ),
    "a11y_seam": Scenario(
        id="a11y_seam",
        command=(
            "python3",
            "scripts/suite/a11y_seam.py",
        ),
        description="运行窗口 a11y 证据切片：Orca a11y 树/测量值/截图 + 读不到项 N/A",
    ),
    "backend_coverage": Scenario(
        id="backend_coverage",
        command=(
            "python3",
            "scripts/suite/backend_coverage.py",
        ),
        description="后端清单 A–H/V–Y/AH–AN 覆盖账本：可执行断言 + 类型化 OPEN，不勾选/不报 GUI 通过",
    ),
    "gui_coverage": Scenario(
        id="gui_coverage",
        command=(
            "python3",
            "scripts/suite/gui_coverage.py",
        ),
        description="GUI A–AN 接缝：a11y 可读项判据 + 读不到项交接；WSL 可诚实 not_run",
    ),
    "windows_coverage": Scenario(
        id="windows_coverage",
        command=(
            "python3",
            "scripts/suite/windows_coverage.py",
        ),
        description="Windows E/L 只读验收：注册表/安装元数据静态断言，非 Windows 宿主 not_run",
    ),
}

# Non-GUI scenarios that CI runs on BOTH the ubuntu and the windows job, in
# this order. GUI seams (a11y_seam, gui_coverage, windows_coverage) are absent
# by design: they need a native host window / Orca and must never enter CI.
# ci.yml lists these same ids literally; scripts/suite/test_ci_wiring.py keeps
# the two lists in sync so a new scenario cannot silently join CI.
CI_SCENARIOS: tuple[str, ...] = (
    "datadir_isolation",
    "pure_functions",
    "ipc_seam",
    "backend_coverage",
)
# backend_coverage owns its own v1 evidence JSON (no SUITE_ARTIFACT lines), so
# CI calls it directly and only the remaining ids go through this runner.
CI_DIRECT_SCENARIOS: tuple[str, ...] = ("backend_coverage",)
CI_RUNNER_SCENARIOS: tuple[str, ...] = tuple(
    sid for sid in CI_SCENARIOS if sid not in CI_DIRECT_SCENARIOS
)


def python_command(command: tuple[str, ...] | list[str]) -> list[str]:
    """Run python scenario children through the interpreter owning this runner.

    Windows CI installs Python via ``actions/setup-python``, where a ``python3``
    alias is not guaranteed. ``sys.executable`` is always the interpreter that
    runs the runner, so the child inherits the same (stdlib-only) environment.
    The argv shape is otherwise untouched and the recorded ``command`` field
    stays the literal argv that was executed.
    """
    argv = list(command)
    if argv and Path(argv[0]).name in ("python3", "python"):
        argv[0] = sys.executable
    return argv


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


def home_dir() -> Path:
    """Mirror core::paths::home_dir: HOME first on Unix, USERPROFILE on Windows.

    A Windows shell can inherit a Unix-style HOME from MSYS/Git Bash that the
    native APIs cannot open, so USERPROFILE is authoritative there.
    """
    names = ("USERPROFILE", "HOME") if os.name == "nt" else ("HOME", "USERPROFILE")
    for name in names:
        value = os.environ.get(name)
        if value:
            return Path(value)
    return Path(".")


def read_pointer(path: Path) -> tuple[Path, Path | None] | None:
    """Mirror core::paths::read_pointer: (current, previous) or None.

    ``None`` stands in for both ``Missing`` and ``Corrupt`` — every surprise
    (bad UTF-8, a line without ``=``, empty/unknown/duplicate key, no
    ``current``) collapses to the default, exactly like the Rust resolver.
    """
    try:
        raw = path.read_bytes()
    except OSError:
        return None  # missing or unreadable -> default
    try:
        text = raw.decode("utf-8")
    except UnicodeError:
        return None
    current: Path | None = None
    previous: Path | None = None
    for line in text.split("\n"):
        line = line.strip()
        if not line:
            continue
        if "=" not in line:
            return None
        key, value = (part.strip() for part in line.split("=", 1))
        if not value:
            return None
        if key == "current":
            if current is not None:
                return None  # duplicate -> corrupt
            current = Path(value)
        elif key == "previous":
            if previous is not None:
                return None  # duplicate -> corrupt
            previous = Path(value)
        else:
            return None  # unknown key -> corrupt
    if current is None:
        return None  # no current -> corrupt
    return current, previous


def resolve_real_home(
    override: str | None, caller_rstxt_home: str | None
) -> tuple[Path, list[Path]]:
    """Resolve the real DataDir with the same precedence as core::paths.

    Precedence: explicit ``--real-home`` (forensics) > the caller's non-empty
    ``RSTXT_HOME`` (the real DataDir when the caller keeps one there) > the
    pointer file (``current``, then ``previous``, each only when it is a dir)
    > ``~/.rstxt``. Capturing the caller value *before* the child env override
    is what stops the guard from silently watching only ``~/.rstxt`` while the
    actual index at a custom path goes unwatched.

    Returns (data_dir, watched_paths). The pointer file is watched as well:
    a relocation must not be mistaken for "real DataDir unchanged".
    """
    home = home_dir()
    pointer = home / POINTER_FILE_NAME
    default = home / ".rstxt"
    if override:
        resolved = Path(override)
    elif caller_rstxt_home:
        resolved = Path(caller_rstxt_home)
    else:
        resolved = default
        relocation = read_pointer(pointer)
        if relocation is not None:
            current, previous = relocation
            if current.is_dir():
                resolved = current
            elif previous is not None and previous.is_dir():
                resolved = previous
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

    # Capture the caller's value before the child env override below; it is the
    # real DataDir when the caller keeps one at a custom path.
    caller_rstxt_home = os.environ.get("RSTXT_HOME")
    real_home, watched = resolve_real_home(args.real_home, caller_rstxt_home)
    before = digest_watched(watched)

    env = os.environ.copy()
    env["RSTXT_HOME"] = str(data_dir)
    command = python_command(scenario.command)
    reason: str | None = None
    try:
        proc = subprocess.run(
            command,
            cwd=ROOT,
            env=env,
            capture_output=True,
            text=True, encoding="utf-8", errors="replace",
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
