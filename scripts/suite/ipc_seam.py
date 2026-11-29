#!/usr/bin/env python3
"""Suite scenario 03 — command seam + read-only dual track (#238).

Invoked by ``scripts/suite/run.py`` with ``RSTXT_HOME`` pointing at a
scenario-private temporary DataDir. The script:

  1. seeds that DataDir with the existing #236 example (real Tantivy index
     plus meta.db, never a hand-built fake),
  2. runs the ``rstxt-agent`` CLI ``search`` / ``preview`` / bad-query
     commands against it,
  3. runs the MCP ``tools/call`` twin of those three commands,
  4. asserts only what came back on the command-response boundary (JSON on
     stdout/stderr) plus the DataDir snapshot — no Rust internals are touched.

The #236 example also seeds the corpus *inside* the DataDir, so a successful
runner pass deletes the input along with the index and a failed run keeps it
next to the rest of the evidence.

The evidence envelope and the real-DataDir guard stay in ``run.py``; this file
only emits ``SUITE_ARTIFACT<TAB><dotted.key><TAB><value>`` lines and exits
non-zero on the first failed assertion.
"""

from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RUN_PY = Path(__file__).with_name("run.py")
_spec = importlib.util.spec_from_file_location("suite_run", RUN_PY)
run = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
sys.modules["suite_run"] = run  # mirror test_run.py: dataclass annotation lookup
_spec.loader.exec_module(run)

QUERY = "suite隔离甲"
BAD_QUERY = "a &"
PARSE_CODE = "parse:unexpected_token:&"
CLI_TIMEOUT_S = 90
MCP_TIMEOUT_S = 90


def artifact(key: str, value: object) -> None:
    """One runner artifact line; run.py::coerce infers the JSON type.

    Python spells booleans ``True``/``False`` while ``coerce`` expects the
    lowercase JSON spelling, so normalize them here.
    """
    if isinstance(value, bool):
        value = "true" if value else "false"
    print(f"SUITE_ARTIFACT\t{key}\t{value}")


def tail(text: str, lines: int = 12) -> str:
    return "\n".join(text.splitlines()[-lines:])


def bin_path(name: str) -> Path:
    suffix = ".exe" if os.name == "nt" else ""
    return ROOT / "target" / "debug" / f"{name}{suffix}"


def example_path(name: str) -> Path:
    suffix = ".exe" if os.name == "nt" else ""
    return ROOT / "target" / "debug" / "examples" / f"{name}{suffix}"


def run_process(
    argv: list[object], *, env: dict[str, str], stdin: str | None = None, timeout: int = CLI_TIMEOUT_S
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(a) for a in argv],
        cwd=ROOT,
        env=env,
        input=stdin,
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def build_bins() -> None:
    """Build only what the scenario runs; both commands are offline by config."""
    for argv in (
        ["cargo", "build", "--offline", "-q", "-p", "rstxt-agent"],
        [
            "cargo",
            "build",
            "--offline",
            "-q",
            "-p",
            "rstxt-service",
            "--example",
            "suite_datadir_isolation",
        ],
    ):
        proc = run_process(argv, env=os.environ.copy())
        if proc.returncode != 0:
            raise AssertionError(f"build failed ({' '.join(argv)}): {tail(proc.stderr)}")


def seed(data_dir: Path, env: dict[str, str]) -> None:
    """Reuse the #236 example so the index/registry are the real ones."""
    proc = run_process([example_path("suite_datadir_isolation")], env=env)
    if proc.returncode != 0:
        raise AssertionError(f"seed example failed: {tail(proc.stderr or proc.stdout)}")


# ---- response-boundary assertions (pure; test_ipc_seam.py feeds RED fixtures) ----


def assert_search_contract(payload: dict, *, expected_path: str, label: str) -> None:
    """The CLI/MCP SearchOut is field-for-field the UI SearchOut wire shape."""
    assert payload.get("query") == QUERY, f"{label}: query {payload.get('query')!r}"
    assert payload.get("mode") == "precise", f"{label}: mode {payload.get('mode')!r}"
    assert payload.get("total") == 1, f"{label}: total {payload.get('total')!r}"
    assert payload.get("filtered_total") == 1, f"{label}: filtered_total {payload.get('filtered_total')!r}"
    hits = payload.get("hits")
    assert isinstance(hits, list) and len(hits) == 1, f"{label}: hits {hits!r}"
    hit = hits[0]
    assert hit.get("path") == expected_path, f"{label}: hit path {hit.get('path')!r}"
    assert hit.get("name") == "alpha.txt", f"{label}: hit name {hit.get('name')!r}"
    assert hit.get("ext") == "txt", f"{label}: hit ext {hit.get('ext')!r}"
    assert hit.get("category") == "text", f"{label}: hit category {hit.get('category')!r}"
    assert hit.get("ext_group") == "document", f"{label}: ext_group {hit.get('ext_group')!r}"
    assert hit.get("verified") is True, f"{label}: verified {hit.get('verified')!r}"
    assert payload.get("truncated") is False, f"{label}: truncated {payload.get('truncated')!r}"
    assert payload.get("total_is_lower_bound") is False, f"{label}: lower bound {payload.get('total_is_lower_bound')!r}"
    assert payload.get("offset") == 0, f"{label}: offset {payload.get('offset')!r}"
    assert payload.get("limit") == 20, f"{label}: limit {payload.get('limit')!r}"


def assert_preview_contract(payload: dict, *, expected_path: str, label: str) -> None:
    """ADR-0004: a UTF-8 text file previews from disk, one chunk, eof."""
    assert payload.get("path") == expected_path, f"{label}: path {payload.get('path')!r}"
    assert payload.get("source") == "disk", f"{label}: source {payload.get('source')!r}"
    assert payload.get("eof") is True, f"{label}: eof {payload.get('eof')!r}"
    assert payload.get("next_offset") is None, f"{label}: next_offset {payload.get('next_offset')!r}"
    assert payload.get("reason") is None, f"{label}: reason {payload.get('reason')!r}"
    text = payload.get("text")
    assert isinstance(text, str) and QUERY in text, f"{label}: text {text!r}"


def assert_cli_parse_error(proc: subprocess.CompletedProcess[str], *, label: str) -> dict:
    """CLI failures are a JSON error document on stderr + exit 1 (#106)."""
    assert proc.returncode == 1, f"{label}: exit {proc.returncode}, stdout={proc.stdout!r}"
    payload = json.loads(proc.stderr.strip())
    code = payload.get("error", {}).get("code")
    assert code == PARSE_CODE, f"{label}: error code {code!r}"
    return payload


def assert_mcp_reply(reply: dict, *, expected_id: int, label: str) -> dict:
    """Unwrap a JSON-RPC 2.0 tool result; text content is itself JSON."""
    assert reply.get("jsonrpc") == "2.0", f"{label}: jsonrpc {reply.get('jsonrpc')!r}"
    assert reply.get("id") == expected_id, f"{label}: id {reply.get('id')!r}"
    assert "result" in reply and "error" not in reply, f"{label}: reply {reply!r}"
    content = reply["result"].get("content")
    assert isinstance(content, list) and content, f"{label}: content {content!r}"
    assert content[0].get("type") == "text", f"{label}: content type {content[0]!r}"
    return json.loads(content[0]["text"])


def assert_mcp_parse_error(reply: dict, *, label: str) -> None:
    assert reply.get("id") == 3, f"{label}: id {reply.get('id')!r}"
    error = reply.get("error")
    assert isinstance(error, dict), f"{label}: reply has no error: {reply!r}"
    assert error.get("code") == -32603, f"{label}: JSON-RPC code {error.get('code')!r}"
    assert PARSE_CODE in str(error.get("message")), f"{label}: message {error.get('message')!r}"


def assert_dual_track_agreement(
    cli_search: dict, mcp_search: dict, cli_preview: dict, mcp_preview: dict
) -> None:
    """Same query, same index, same observable answer on both tracks."""
    for key in ("query", "mode", "total", "filtered_total", "truncated", "total_is_lower_bound", "terms"):
        assert cli_search.get(key) == mcp_search.get(key), f"dual track disagrees on search.{key}"
    for key in ("path", "text", "source", "eof"):
        assert cli_preview.get(key) == mcp_preview.get(key), f"dual track disagrees on preview.{key}"


def assert_zero_write(before: str, after: str, *, label: str) -> None:
    assert before == after, f"{label}: DataDir changed {before} -> {after}"


# ---- the scenario ----


def main() -> int:
    raw_home = os.environ.get("RSTXT_HOME")
    if not raw_home:
        raise AssertionError("RSTXT_HOME must be set by scripts/suite/run.py")
    data_dir = Path(raw_home)
    if not data_dir.is_dir():
        raise AssertionError(f"RSTXT_HOME is not a directory: {data_dir}")

    env = dict(os.environ)
    env["RSTXT_HOME"] = str(data_dir)
    alpha = data_dir / "corpus" / "alpha.txt"

    build_bins()
    seed(data_dir, env)
    assert alpha.is_file(), f"seed corpus missing: {alpha}"

    # ---- CLI track ----
    cli_before = run.snapshot_tree(data_dir)
    agent = bin_path("rstxt-agent")
    search_proc = run_process([agent, "search", QUERY, "--mode", "precise"], env=env)
    assert search_proc.returncode == 0, f"cli search failed: {tail(search_proc.stderr)}"
    cli_search = json.loads(search_proc.stdout.strip())
    assert_search_contract(cli_search, expected_path=str(alpha), label="cli search")

    preview_proc = run_process([agent, "preview", str(alpha)], env=env)
    assert preview_proc.returncode == 0, f"cli preview failed: {tail(preview_proc.stderr)}"
    cli_preview = json.loads(preview_proc.stdout.strip())
    assert_preview_contract(cli_preview, expected_path=str(alpha), label="cli preview")

    bad_proc = run_process([agent, "search", BAD_QUERY], env=env)
    cli_error = assert_cli_parse_error(bad_proc, label="cli parse error")

    cli_after = run.snapshot_tree(data_dir)
    assert_zero_write(cli_before, cli_after, label="cli zero-write")

    # ---- MCP track ----
    mcp_before = run.snapshot_tree(data_dir)
    requests = [
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "search", "arguments": {"query": QUERY}},
        },
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "preview", "arguments": {"path": str(alpha)}},
        },
        {
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "search", "arguments": {"query": BAD_QUERY}},
        },
    ]
    mcp_proc = run_process(
        [agent, "mcp"],
        env=env,
        stdin="".join(json.dumps(req) + "\n" for req in requests),
        timeout=MCP_TIMEOUT_S,
    )
    assert mcp_proc.returncode == 0, f"mcp server failed: {tail(mcp_proc.stderr)}"
    replies = [json.loads(line) for line in mcp_proc.stdout.splitlines() if line.strip()]
    assert len(replies) == 3, f"mcp replied {len(replies)} lines: {replies!r}"
    mcp_search = assert_mcp_reply(replies[0], expected_id=1, label="mcp search")
    assert_search_contract(mcp_search, expected_path=str(alpha), label="mcp search")
    mcp_preview = assert_mcp_reply(replies[1], expected_id=2, label="mcp preview")
    assert_preview_contract(mcp_preview, expected_path=str(alpha), label="mcp preview")
    assert_mcp_parse_error(replies[2], label="mcp parse error")
    mcp_after = run.snapshot_tree(data_dir)
    assert_zero_write(mcp_before, mcp_after, label="mcp zero-write")

    # ---- cross-track honesty ----
    assert_dual_track_agreement(cli_search, mcp_search, cli_preview, mcp_preview)
    assert cli_before == mcp_before == cli_after == mcp_after, "track boundaries must share one DataDir"

    # ---- observable artifacts only ----
    artifact("cli_search.total", cli_search["total"])
    artifact("cli_search.hits", len(cli_search["hits"]))
    artifact("cli_search.truncated", cli_search["truncated"])
    artifact("cli_preview.source", cli_preview["source"])
    artifact("cli_preview.eof", cli_preview["eof"])
    artifact("cli_parse_error.code", cli_error["error"]["code"])
    artifact("cli_zero_write.before", cli_before)
    artifact("cli_zero_write.after", cli_after)
    artifact("cli_zero_write.unchanged", cli_before == cli_after)
    artifact("mcp_search.total", mcp_search["total"])
    artifact("mcp_preview.source", mcp_preview["source"])
    artifact("mcp_parse_error.code", PARSE_CODE)
    artifact("mcp_zero_write.before", mcp_before)
    artifact("mcp_zero_write.after", mcp_after)
    artifact("mcp_zero_write.unchanged", mcp_before == mcp_after)
    artifact("dual_track.response_agreement", True)
    artifact("dual_track.snapshot_identical", cli_before == mcp_after)
    return 0


if __name__ == "__main__":
    sys.exit(main())
