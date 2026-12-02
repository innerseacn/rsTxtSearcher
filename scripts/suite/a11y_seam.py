#!/usr/bin/env python3
"""Suite scenario 04 — running-window a11y evidence slice (#239).

Invoked by `scripts/suite/run.py a11y_seam`. The scenario attaches to the
**already-running Windows-native** `rstxt-app` window through Orca's
computer-use CLI, re-reads the accessibility tree before every batch, records
measured values (`aria-valuenow`, window rectangle), hashes one screenshot per
batch, and labels everything Orca cannot read `orca: N/A（原因）`.

What this seam observes
-----------------------
Only the accessibility tree text, the window rectangle reported by
`computer get-app-state` and the screenshot path it returns. It never reads
DOM internals, never calls Orca `open`/launch (so it can never start a WSLg
window), and never synthesises clicks, typing or hover. Measurements are read
from the a11y text exactly as Orca renders them; a value that cannot be found
is recorded as `orca: N/A（原因）` and is **never** turned into a pass.

Evidence statuses (there is deliberately no "PASS" status)
----------------------------------------------------------
    verified   the adapter attached, at least one batch was captured with a
               real window rect, a readable screenshot and the rect/tree
               readings; an unreadable control value (splitter ratio) stays
               `orca: N/A（原因）` and does not block `verified`
    not_run    the adapter is absent or cannot attach on this host (no Orca
               CLI, no running window, permission denied). No tree, rect,
               measurement or screenshot is invented; the record stays empty.
    error      the adapter answered but broke the read contract (empty tree,
               missing/invalid window rect, missing/unreadable screenshot).
               That is a harness/evidence failure, not a product failure.

The runner envelope (`rstxt-suite/evidence/v1`) only knows `pass`/`fail`.
For this GUI seam an envelope `status: pass` means "the scenario produced an
honest a11y record for this host"; the a11y verdict is always
`artifacts.a11y.status` (`verified` / `not_run`). On a non-Windows host
`not_run` exits 0 because the GUI target simply is not here; on Windows it
exits 1 because the product window is expected to be running. Real-window
acceptance (tree readings, rect, screenshot) stays the Windows manual-test item
named in `manual_test_item`; under WSL this scenario honestly reports
`not_run`.

Each batch re-reads the tree in a fresh `get-app-state` call. The batch
record carries its own `captured_at` and tree SHA-256, so a stale tree from
before a dev hot-reload cannot be silently reused; `summary.geometry_stable`
reports whether the rectangle moved between reads (a moved window is evidence,
not a failure) and is `unknown` below two captured batches.
`summary.a11y_values_read` counts only real control values (`aria-valuenow`),
never the window rectangle; `summary.geometry_read` counts the rect/tree-size
readings, so a batch with an unreadable splitter still shows
`a11y_values_read: 0`.

The evidence envelope and the real-DataDir guard stay in `run.py`; this file
prints `SUITE_ARTIFACT<TAB><dotted.key><TAB><value>` lines and one exit code.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Mapping

SCHEMA = "rstxt-suite/a11y-evidence/v1"
ARTIFACT_PREFIX = "SUITE_ARTIFACT"
APP = "rstxt-app"
NA_PREFIX = "orca: N/A"
VERIFIED = "verified"
NOT_RUN = "not_run"
ERROR = "error"
MANUAL_TEST_ITEM = (
    "docs/manual-test-checklist-archive.md · M 节「运行窗口 a11y 读数与截图证据」"
    "（#239，触发词：a11y / 无障碍 / 证据切片 / a11y_seam / 截图）"
)
SPLITTER_LABEL = "调整搜索结果区与预览区宽度"
# Shape readings, not accessibility values: a batch that survives the read
# contract always carries these, so counting them as "a11y values" would let a
# window rect stand in for a control reading.
GEOMETRY_KEYS = frozenset({"window.width", "window.height", "tree.lines"})
MAX_VALUE_BLOCK_LINES = 40
ORCA_TIMEOUT_S = 60
CLI_ENV = "ORCA_CLI_COMMAND"


class A11yError(RuntimeError):
    """Base class for a11y adapter/evidence failures."""


class AdapterUnavailable(A11yError):
    """No adapter can attach: missing CLI, no running window, denied, timeout."""


class AdapterContractError(A11yError):
    """The adapter answered, but not with the tree/rect/screenshot contract."""


@dataclass(frozen=True)
class RawSnapshot:
    """One raw `computer get-app-state` answer, before any interpretation."""

    tree_text: str
    window: Mapping[str, Any] | None
    screenshot_path: str | None


@dataclass(frozen=True)
class Batch:
    id: str
    description: str


# Two batches by design: the second one re-reads the tree immediately before
# its own capture, which is the observable proof of "fresh read per batch".
DEFAULT_BATCHES: tuple[Batch, ...] = (
    Batch("geometry", "首批：窗口矩形 + 分隔条 aria-valuenow + 截图"),
    Batch("recheck", "第二批前重读 a11y 树，核对几何与测量值是否漂移"),
)


@dataclass(frozen=True)
class WindowRect:
    x: int
    y: int
    width: int
    height: int

    @classmethod
    def from_mapping(cls, raw: Mapping[str, Any] | None) -> "WindowRect":
        if not isinstance(raw, Mapping):
            raise AdapterContractError("window snapshot missing")
        values: dict[str, int] = {}
        for key in ("x", "y", "width", "height"):
            value = raw.get(key)
            if isinstance(value, bool) or not isinstance(value, int):
                raise AdapterContractError(f"window.{key} is not an integer: {value!r}")
            values[key] = value
        if values["width"] <= 0 or values["height"] <= 0:
            raise AdapterContractError(f"window rect is not positive: {values!r}")
        return cls(**values)

    def as_dict(self) -> dict[str, int]:
        return {"x": self.x, "y": self.y, "width": self.width, "height": self.height}


def utc_now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds")


def platform_label() -> str:
    """Where this process runs; WSLg is a dev shell, never the GUI target."""
    if os.name == "nt":
        return "windows-native"
    if os.environ.get("WSL_DISTRO_NAME") or os.environ.get("WSL_INTEROP"):
        return "wsl"
    return "posix"


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def read_aria_valuenow(tree_text: str, label: str) -> int | None:
    """Read the `aria-valuenow` Orca renders as `Value: <n>` for `label`.

    A labelled node's value sits in that node's block. Only the matched line
    and its more-indented followers are searched, and an unreadable value
    returns `None` so the caller records `orca: N/A（原因）` instead of a
    guessed measurement.
    """
    if not isinstance(tree_text, str):
        return None
    lines = tree_text.splitlines()
    for index, line in enumerate(lines):
        if label not in line:
            continue
        match = re.search(r"Value:\s*(-?\d+)", line)
        if match:
            return int(match.group(1))
        indent = len(line) - len(line.lstrip())
        for follow in lines[index + 1 : index + 1 + MAX_VALUE_BLOCK_LINES]:
            if follow.strip() and (len(follow) - len(follow.lstrip())) <= indent:
                break
            match = re.search(r"Value:\s*(-?\d+)", follow)
            if match:
                return int(match.group(1))
    return None


_WINDOWS_ABS = re.compile(r"^([A-Za-z]):[\\/](.*)$")


def resolve_screenshot_path(
    raw: str, *, os_name: str | None = None, mounts: Path | None = None
) -> Path:
    """Map an Orca Windows screenshot path to something this host can open.

    Orca returns a Windows temp path even to a WSL caller; `C:\\...` becomes
    `/mnt/c/...`. Anything else is used verbatim — never guessed.
    """
    os_name = os.name if os_name is None else os_name
    mounts = Path("/mnt") if mounts is None else mounts
    if os_name != "nt":
        match = _WINDOWS_ABS.match(raw)
        if match:
            return mounts / match.group(1).lower() / match.group(2).replace("\\", "/")
    return Path(raw)


def read_screenshot(raw_path: str) -> tuple[str, bytes]:
    """Default screenshot reader: resolve the host path and read the bytes."""
    resolved = resolve_screenshot_path(raw_path)
    return str(resolved), resolved.read_bytes()


def _clean(value: Any) -> str:
    return str(value).replace("\t", " ").replace("\r", " ").replace("\n", " ")


def _measurement(value: int | None, *, why: str) -> dict[str, Any]:
    if value is None:
        return {"status": f"{NA_PREFIX}（{why}）"}
    return {"status": "read", "value": value}


def build_capture(
    raw: Any,
    batch: Batch,
    generation: int,
    *,
    read_screenshot: Callable[[str], tuple[str, bytes]] = read_screenshot,
    now: Callable[[], str] = utc_now,
) -> dict[str, Any]:
    """Turn one adapter answer into one batch record, or raise a contract error."""
    if not isinstance(raw, RawSnapshot):
        raise AdapterContractError(f"{batch.id}: adapter returned {type(raw).__name__}")
    tree_text = raw.tree_text
    if not isinstance(tree_text, str) or not tree_text.strip():
        raise AdapterContractError(f"{batch.id}: a11y tree is empty")
    rect = WindowRect.from_mapping(raw.window)
    if not raw.screenshot_path:
        raise AdapterContractError(f"{batch.id}: adapter returned no screenshot path")
    try:
        resolved, data = read_screenshot(raw.screenshot_path)
    except OSError as exc:
        raise AdapterContractError(
            f"{batch.id}: screenshot unreadable ({raw.screenshot_path}): {exc}"
        ) from exc
    if not data:
        raise AdapterContractError(f"{batch.id}: screenshot is empty")

    lines = [line for line in tree_text.splitlines() if line.strip()]
    splitter = read_aria_valuenow(tree_text, SPLITTER_LABEL)
    measurements = {
        # The rect is itself a real measurement; the screenshot dimensions are
        # never used as a proxy (they can span the whole virtual desktop).
        "window.width": {"status": "read", "value": rect.width},
        "window.height": {"status": "read", "value": rect.height},
        "tree.lines": {"status": "read", "value": len(lines)},
        "splitter.aria_valuenow": _measurement(
            splitter, why="未在 a11y 树中读到分隔条 aria-valuenow"
        ),
    }
    return {
        "id": batch.id,
        "description": batch.description,
        "generation": generation,
        "captured_at": now(),
        "window": rect.as_dict(),
        "tree": {
            "lines": len(lines),
            "chars": len(tree_text),
            "sha256": sha256_hex(tree_text.encode("utf-8")),
        },
        "measurements": measurements,
        "screenshot": {
            "path": raw.screenshot_path,
            "resolved_path": resolved,
            "bytes": len(data),
            "sha256": sha256_hex(data),
        },
    }


def adapter_info(adapter: Any) -> dict[str, Any]:
    info: dict[str, Any] = {"host_os": os.name, "platform": platform_label()}
    describe = getattr(adapter, "describe", None)
    if callable(describe):
        try:
            extra = describe()
        except Exception as exc:  # optional diagnostics must not mask the run
            info["describe_error"] = str(exc)
        else:
            if isinstance(extra, Mapping):
                info.update(extra)
    return info


def _record(
    status: str,
    reason: str | None,
    app: str,
    host: Mapping[str, Any],
    captures: list[dict[str, Any]],
) -> dict[str, Any]:
    first = captures[0] if captures else None
    rects = [capture["window"] for capture in captures]
    # One batch cannot show whether the rectangle is stable; two identical
    # readings can. Below two batches the honest value is "unknown", never a
    # vacuous true.
    geometry_stable = None if len(rects) < 2 else all(rect == rects[0] for rect in rects)
    items = [
        {"id": key, **measurement}
        for key, measurement in (first or {}).get("measurements", {}).items()
    ]
    measurements = [
        (key, measurement)
        for capture in captures
        for key, measurement in capture["measurements"].items()
    ]
    geometry = [m for key, m in measurements if key in GEOMETRY_KEYS]
    a11y_values = [m for key, m in measurements if key not in GEOMETRY_KEYS]
    summary = {
        "batches": len(captures),
        "fresh_reads": len(captures),
        "a11y_values_read": sum(1 for m in a11y_values if m["status"] == "read"),
        "geometry_read": sum(1 for m in geometry if m["status"] == "read"),
        "measurements_na": sum(
            1 for _, m in measurements if str(m["status"]).startswith(NA_PREFIX)
        ),
        "screenshots": len(captures),
        "geometry_stable": geometry_stable,
    }
    return {
        "schema": SCHEMA,
        "status": status,
        "verified": status == VERIFIED,
        "app": app,
        "reason": reason,
        "host": dict(host),
        "window": dict(first["window"]) if first else None,
        "batches": captures,
        "items": items,
        "summary": summary,
        "manual_test_item": MANUAL_TEST_ITEM,
    }


def collect_evidence(
    adapter: Any,
    app: str = APP,
    batches: tuple[Batch, ...] = DEFAULT_BATCHES,
    *,
    read_screenshot: Callable[[str], tuple[str, bytes]] = read_screenshot,
    now: Callable[[], str] = utc_now,
) -> dict[str, Any]:
    """Read one fresh snapshot per batch and return the a11y evidence record.

    `adapter.read_state` is called once at the start of every batch — never
    cached across batches — so a hot reload between batches cannot leave a
    stale tree in the evidence. The function never raises for adapter trouble:
    unavailability becomes `not_run` and a broken read contract becomes
    `error`, both with the observed reason and no invented values.
    """
    host = adapter_info(adapter)
    captures: list[dict[str, Any]] = []
    for generation, batch in enumerate(batches, 1):
        try:
            raw = adapter.read_state(app)
        except AdapterUnavailable as exc:
            return _record(NOT_RUN, str(exc), app, host, captures)
        except AdapterContractError as exc:
            return _record(ERROR, str(exc), app, host, captures)
        except subprocess.TimeoutExpired:
            return _record(
                NOT_RUN, f"adapter timed out during batch {batch.id}", app, host, captures
            )
        except Exception as exc:
            return _record(
                ERROR, f"adapter failed during batch {batch.id}: {exc}", app, host, captures
            )
        try:
            captures.append(
                build_capture(
                    raw, batch, generation, read_screenshot=read_screenshot, now=now
                )
            )
        except AdapterContractError as exc:
            return _record(ERROR, str(exc), app, host, captures)
    return _record(VERIFIED, None, app, host, captures)


def exit_code(record: Mapping[str, Any], *, host_os: str | None = None) -> int:
    """0 for verified, and for not_run where no GUI host is expected.

    On Windows the product window is expected to be running, so `not_run`
    there is a real failure; `error` always fails.
    """
    status = record.get("status")
    if host_os is None:
        host_os = (record.get("host") or {}).get("host_os")
    if status == VERIFIED:
        return 0
    if status == NOT_RUN and host_os != "nt":
        return 0
    return 1


def artifact_lines(record: Mapping[str, Any]) -> list[str]:
    """Render the record as the runner's dotted `SUITE_ARTIFACT` lines."""
    lines: list[str] = []

    def add(key: str, value: Any) -> None:
        lines.append(f"{ARTIFACT_PREFIX}\t{key}\t{_clean(value)}")

    add("a11y.schema", record.get("schema", ""))
    add("a11y.status", record.get("status", ""))
    add("a11y.verified", "true" if record.get("verified") else "false")
    add("a11y.app", record.get("app", ""))
    add("a11y.reason", record.get("reason") or "")
    host = record.get("host") or {}
    add("a11y.host.os", host.get("host_os", ""))
    add("a11y.host.platform", host.get("platform", ""))
    add("a11y.host.orca_cli", host.get("orca_cli", ""))
    add("a11y.manual_test_item", record.get("manual_test_item", ""))
    add("a11y.note", "envelope status describes record emission; verdict is a11y.status")
    add("a11y.observation_surface", "a11y tree text + snapshot.window + screenshot path")
    add("a11y.adapter.read_only", "true")
    add("a11y.adapter.launched_window", "false")
    summary = record.get("summary") or {}
    for key in (
        "batches",
        "fresh_reads",
        "a11y_values_read",
        "geometry_read",
        "measurements_na",
        "screenshots",
    ):
        add(f"a11y.summary.{key}", summary.get(key, 0))
    stable = summary.get("geometry_stable")
    add(
        "a11y.summary.geometry_stable",
        "unknown" if stable is None else ("true" if stable else "false"),
    )
    window = record.get("window")
    if isinstance(window, Mapping):
        add(
            "a11y.window.rect",
            f"{window['x']},{window['y']},{window['width']},{window['height']}",
        )
        add("a11y.window.source", "snapshot.window")
    for batch in record.get("batches") or []:
        prefix = f"a11y.batch.{batch['id']}"
        add(f"{prefix}.generation", batch.get("generation", 0))
        add(f"{prefix}.captured_at", batch.get("captured_at", ""))
        add(f"{prefix}.tree.sha256", (batch.get("tree") or {}).get("sha256", ""))
        add(f"{prefix}.tree.lines", (batch.get("tree") or {}).get("lines", 0))
        for key, measurement in (batch.get("measurements") or {}).items():
            add(
                f"{prefix}.measurement.{key}",
                measurement.get("value", measurement.get("status", "")),
            )
        shot = batch.get("screenshot") or {}
        add(f"{prefix}.screenshot.sha256", shot.get("sha256", ""))
        add(f"{prefix}.screenshot.bytes", shot.get("bytes", 0))
        add(f"{prefix}.screenshot.path", shot.get("path", ""))
    for item in record.get("items") or []:
        add(f"a11y.item.{item['id']}", item.get("value", item.get("status", "")))
    add(
        "a11y.evidence_json",
        json.dumps(record, ensure_ascii=False, separators=(",", ":")),
    )
    return lines


# ---- real Orca adapter (read-only; never launches or drives anything) --------


def _error_detail(payload: Any) -> str | None:
    """Extract Orca's human-readable refusal reason from a JSON payload."""
    if not isinstance(payload, Mapping):
        return None
    error = payload.get("error")
    if isinstance(error, Mapping):
        message = error.get("message") or error.get("code")
        if message:
            return str(message)
    if isinstance(error, str) and error:
        return error
    if payload.get("ok") is False:
        return "ok=false"
    return None


def resolve_cli(
    *,
    env: Mapping[str, str] | None = None,
    which: Callable[[str], str | None] | None = None,
    os_name: str | None = None,
) -> str | None:
    """Resolve the Orca computer-use CLI, or None when this host has none.

    `ORCA_CLI_COMMAND` wins (Orca exports it for managed sessions). On POSIX
    a bare `orca` is deliberately **not** accepted: there it is normally the
    GNOME screen reader, not Orca's computer-use CLI.
    """
    env = os.environ if env is None else env
    which = shutil.which if which is None else which
    os_name = os.name if os_name is None else os_name
    override = env.get(CLI_ENV)
    if override:
        return override
    candidates = ("orca", "orca-ide") if os_name == "nt" else ("orca-ide", "orca-dev")
    for name in candidates:
        found = which(name)
        if found:
            return found
    return None


class OrcaCliAdapter:
    """Read-only adapter over `<cli> computer get-app-state --json`."""

    def __init__(
        self,
        cli: str,
        *,
        timeout: int = ORCA_TIMEOUT_S,
        runner: Callable[..., Any] | None = None,
    ) -> None:
        self.cli = cli
        self.timeout = timeout
        self._run = subprocess.run if runner is None else runner
        self.reads = 0

    def describe(self) -> dict[str, str]:
        return {"orca_cli": self.cli}

    def read_state(self, app: str) -> RawSnapshot:
        self.reads += 1
        argv = [self.cli, "computer", "get-app-state", "--app", app, "--json"]
        try:
            proc = self._run(
                argv,
                capture_output=True,
                text=True,
                timeout=self.timeout,
                encoding="utf-8",
                errors="replace",
            )
        except FileNotFoundError as exc:
            raise AdapterUnavailable(f"orca CLI not executable: {self.cli}: {exc}") from exc
        except subprocess.TimeoutExpired as exc:
            raise AdapterUnavailable(
                f"orca get-app-state timed out after {self.timeout}s"
            ) from exc
        except OSError as exc:
            raise AdapterUnavailable(f"orca get-app-state could not start: {exc}") from exc
        try:
            payload = json.loads(proc.stdout) if proc.stdout.strip() else None
        except json.JSONDecodeError as exc:
            payload = None
            parse_error = exc
        else:
            parse_error = None
        if proc.returncode != 0:
            # Orca reports some refusals as machine-readable JSON on stdout with
            # exit 1 (e.g. app_not_found). Keep the real reason, not a "}".
            detail = _error_detail(payload)
            if detail is None:
                tail = (proc.stderr or proc.stdout or "").strip().splitlines()
                detail = tail[-1] if tail else ""
            raise AdapterUnavailable(
                f"orca get-app-state exited {proc.returncode}: {detail}".rstrip(": ")
            )
        if payload is None:
            raise AdapterContractError(
                f"orca get-app-state returned non-JSON: {parse_error}"
            )
        if not isinstance(payload, Mapping):
            raise AdapterContractError("orca get-app-state JSON is not an object")
        if payload.get("ok") is False:
            raise AdapterUnavailable(
                "orca refused get-app-state: " + (_error_detail(payload) or "ok=false")
            )
        result = payload.get("result", payload)
        if not isinstance(result, Mapping):
            raise AdapterContractError("orca get-app-state result is not an object")
        snapshot = result.get("snapshot")
        if not isinstance(snapshot, Mapping):
            raise AdapterUnavailable(
                "orca returned no snapshot (is the rstxt-app window running?)"
            )
        tree = snapshot.get("treeText")
        window = snapshot.get("window")
        screenshot = result.get("screenshot")
        screenshot_path = (
            screenshot.get("path") if isinstance(screenshot, Mapping) else None
        )
        return RawSnapshot(
            tree_text=tree if isinstance(tree, str) else "",
            window=window if isinstance(window, Mapping) else None,
            screenshot_path=screenshot_path if isinstance(screenshot_path, str) else None,
        )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Running-window a11y evidence slice (#239)")
    parser.add_argument("--app", default=APP, help="Orca app selector (default: rstxt-app)")
    parser.add_argument("--orca-cli", default=None, help="Orca CLI path (default: resolve)")
    parser.add_argument("--out", default=None, help="also write the evidence JSON here")
    args = parser.parse_args(argv)

    host = {"host_os": os.name, "platform": platform_label()}
    try:
        cli = args.orca_cli or resolve_cli()
        if not cli:
            record = _record(
                NOT_RUN,
                "orca CLI not found (set ORCA_CLI_COMMAND or install orca-ide/orca)",
                args.app,
                host,
                [],
            )
        else:
            adapter = OrcaCliAdapter(cli)
            record = collect_evidence(adapter, app=args.app)
    except Exception as exc:  # never end without an honest record
        record = _record(ERROR, f"a11y seam failed: {exc}", args.app, host, [])

    for line in artifact_lines(record):
        print(line)
    if args.out:
        Path(args.out).write_text(
            json.dumps(record, ensure_ascii=False, indent=2), encoding="utf-8"
        )
    return exit_code(record)


if __name__ == "__main__":
    sys.exit(main())
