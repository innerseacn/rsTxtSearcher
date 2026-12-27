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

What this slice may and may not claim
-------------------------------------
The command seam under test is the **Tauri IPC boundary** (``#[tauri::command]
search`` at crates/app/src/ipc/search.rs, ``preview`` at crates/app/src/ipc/preview.rs). Those commands need
a running window and cannot be driven headlessly under WSL, so this slice uses
the ``rstxt-agent`` CLI/MCP command boundary as a **headless proxy** for that
seam — a second view of the same search/preview contract, not the IPC command
itself. It therefore asserts only the fields the agent DTO and the app IPC DTO
share:

  search   hits / total / truncated / total_is_lower_bound / elapsed_ms / terms
           (app ``SearchOut`` / ``HitOut``, crates/app/src/ipc/search.rs)
  preview  text / next_offset / eof / source / reason
           (app ``PreviewOut``, crates/app/src/ipc/preview.rs)

Fields that exist only on the agent side are recorded in the evidence and
labelled agent-only — never asserted as IPC contract:

  search   query / mode / filtered_total / offset / limit
  hit      score / matched_shards / verified
  preview  path

Because the app DTOs are the contract, ``assert_shared_fields_match_app_dto``
re-parses both Rust structs on every run and fails if the declared shared set
and the app fields diverge, so this docstring cannot drift away from the code.

The real Tauri ``search``/``preview`` commands are **not executed** in this
headless environment. Proving the wire shape the window actually receives stays
a Windows manual-test item (``docs/manual-test-checklist-archive.md``). This scenario
needs ``python3``, which the Windows-native host does not ship — it is a
WSL/dev-side gate only.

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
import re
import subprocess
import sys

# Windows defaults to cp1252 for stdio; scenario evidence carries Chinese text.
sys.stdout.reconfigure(encoding="utf-8", errors="replace")
sys.stderr.reconfigure(encoding="utf-8", errors="replace")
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

# ---- the seam this slice is allowed to claim -----------------------------------
#
# crates/app/src/ipc/{search,preview}.rs are the contract; crates/agent/src/model.rs is the only
# headless view of it. These tuples name exactly what the two DTOs share, in app
# source order, with the app struct each one comes from. They must stay equal to
# the parsed app struct fields: assert_shared_fields_match_app_dto() re-reads
# both Rust files on every run and fails on any divergence, in either direction.
APP_IPC_SOURCES = (
    ROOT / "crates" / "app" / "src" / "ipc" / "search.rs",
    ROOT / "crates" / "app" / "src" / "ipc" / "preview.rs",
)
AGENT_MODEL_RS = ROOT / "crates" / "agent" / "src" / "model.rs"

# crates/app/src/ipc/search.rs `SearchOut`
SHARED_SEARCH_FIELDS = ("hits", "total", "truncated", "total_is_lower_bound", "elapsed_ms", "terms")
# Agent diagnostics the app SearchOut does not carry.
AGENT_ONLY_SEARCH_FIELDS = ("query", "mode", "filtered_total", "offset", "limit")

# crates/app/src/ipc/search.rs `HitOut`
SHARED_HIT_FIELDS = ("path", "name", "ext", "category", "mtime", "size", "ext_group")
# Precise-verify diagnostics the app HitOut drops.
AGENT_ONLY_HIT_FIELDS = ("score", "matched_shards", "verified")

# crates/app/src/ipc/preview.rs `PreviewOut`
SHARED_PREVIEW_FIELDS = ("text", "next_offset", "eof", "source", "reason")
# The app preview already knows the path it asked for; only the agent echoes it.
AGENT_ONLY_PREVIEW_FIELDS = ("path",)
# UI-only hints added by #331 / #349; the read-only agent DTO does not carry them.
APP_ONLY_PREVIEW_FIELDS = ("total_bytes", "disk_text")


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
        text=True, encoding="utf-8", errors="replace",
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


# ---- shared-field guard: the declaration above must match the Rust DTOs ----


def struct_fields(sources: tuple[Path, ...], name: str) -> list[str]:
    """`pub` field names of `pub struct <name>`, in source order."""
    header = f"pub struct {name} {{"
    lines: list[str] = []
    for path in sources:
        lines.extend(path.read_text(encoding="utf-8").splitlines())
    start = next((i for i, line in enumerate(lines) if line.strip() == header), None)
    if start is None:
        raise AssertionError(f"pub struct {name} not found (renamed or moved?)")
    fields: list[str] = []
    for line in lines[start + 1 :]:
        if line.startswith("}"):
            break
        match = re.match(r"\s+pub (\w+):", line)
        if match:
            fields.append(match.group(1))
    return fields


def assert_shared_fields_match_app_dto() -> None:
    """The declared shared set *is* the app DTO, and agent = shared + agent-only.

    Guards both directions, so neither the docstring nor the assertions can drift
    from the sources of truth: an app field added/removed breaks the first
    check, an agent field added/removed breaks the second. Legit changes update
    the declarations (and their line-number comments) in the same commit.
    """
    agent_source = AGENT_MODEL_RS.read_text(encoding="utf-8")
    for name, shared, agent_only, app_only in (
        ("SearchOut", SHARED_SEARCH_FIELDS, AGENT_ONLY_SEARCH_FIELDS, ()),
        ("HitOut", SHARED_HIT_FIELDS, AGENT_ONLY_HIT_FIELDS, ()),
        ("PreviewOut", SHARED_PREVIEW_FIELDS, AGENT_ONLY_PREVIEW_FIELDS, APP_ONLY_PREVIEW_FIELDS),
    ):
        app_fields = struct_fields(APP_IPC_SOURCES, name)
        assert app_fields, f"app {name}: no fields parsed from {APP_IPC_SOURCES}"
        assert tuple(app_fields) == (*shared, *app_only), (
            f"app {name} fields {app_fields} != declared shared + app-only "
            f"{[*shared, *app_only]} — update the declaration and the contract assertions together"
        )
        agent_fields = struct_fields((AGENT_MODEL_RS,), name)
        assert sorted(agent_fields) == sorted([*shared, *agent_only]), (
            f"agent {name} fields {agent_fields} != shared + agent-only "
            f"{sorted([*shared, *agent_only])} — update the agent-only record"
        )


# ---- response-boundary assertions (pure; test_ipc_seam.py feeds RED fixtures) ----


def assert_search_contract(payload: dict, *, expected_path: str, label: str) -> None:
    """Assert only the fields the agent SearchOut shares with the app IPC DTO.

    Contract fields: app `SearchOut` and `HitOut` (crates/app/src/ipc/search.rs).
    `query`/`mode`/`filtered_total`/`offset`/`limit` and the hit
    `score`/`matched_shards`/`verified` are agent-only diagnostics — recorded
    as evidence by agent_only_evidence(), never asserted as IPC contract.
    """
    assert payload.get("total") == 1, f"{label}: total {payload.get('total')!r}"
    assert payload.get("truncated") is False, f"{label}: truncated {payload.get('truncated')!r}"
    assert payload.get("total_is_lower_bound") is False, f"{label}: lower bound {payload.get('total_is_lower_bound')!r}"
    terms = payload.get("terms")
    assert isinstance(terms, list) and terms, f"{label}: terms {terms!r}"
    elapsed = payload.get("elapsed_ms")
    assert isinstance(elapsed, int) and elapsed >= 0, f"{label}: elapsed_ms {elapsed!r}"
    hits = payload.get("hits")
    assert isinstance(hits, list) and len(hits) == 1, f"{label}: hits {hits!r}"
    hit = hits[0]
    assert hit.get("path") == expected_path, f"{label}: hit path {hit.get('path')!r}"
    assert hit.get("name") == "alpha.txt", f"{label}: hit name {hit.get('name')!r}"
    assert hit.get("ext") == "txt", f"{label}: hit ext {hit.get('ext')!r}"
    assert hit.get("category") == "text", f"{label}: hit category {hit.get('category')!r}"
    assert hit.get("ext_group") == "document", f"{label}: ext_group {hit.get('ext_group')!r}"


def assert_preview_contract(payload: dict, *, label: str) -> None:
    """ADR-0004 preview, restricted to the fields the app `PreviewOut` carries.

    `path` is agent-only (crates/agent/src/model.rs:70 has it, the app DTO at
    crates/app/src/ipc/preview.rs does not), so it is checked as track evidence in
    main() instead of being asserted here as contract.
    """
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


# Both tracks are rstxt-agent, so comparing every field each one emits (shared
# ``+`` agent-only) is legitimate here: a difference is a track bug, not IPC
# evidence. The verdict is computed from the comparison, never assumed.
# ``elapsed_ms`` is a measurement, not an answer — two runs over the same index
# never agree on it, so it is excluded instead of compared.
SEARCH_AGREEMENT_FIELDS = (
    *(f for f in SHARED_SEARCH_FIELDS if f != "elapsed_ms"),
    *AGENT_ONLY_SEARCH_FIELDS,
)
PREVIEW_AGREEMENT_FIELDS = (*SHARED_PREVIEW_FIELDS, *AGENT_ONLY_PREVIEW_FIELDS)


def dual_track_disagreements(
    cli_search: dict, mcp_search: dict, cli_preview: dict, mcp_preview: dict
) -> list[str]:
    """Every field on which the CLI and MCP answers differ (empty == agree)."""
    diffs = [
        f"search.{key}"
        for key in SEARCH_AGREEMENT_FIELDS
        if cli_search.get(key) != mcp_search.get(key)
    ]
    diffs += [
        f"preview.{key}"
        for key in PREVIEW_AGREEMENT_FIELDS
        if cli_preview.get(key) != mcp_preview.get(key)
    ]
    return diffs


def assert_dual_track_agreement(
    cli_search: dict, mcp_search: dict, cli_preview: dict, mcp_preview: dict
) -> bool:
    """Same query, same index, same observable answer on both tracks.

    Returns the computed verdict (``not diffs``) so the evidence artifact is
    the real comparison result. Raises with the field list on disagreement.
    """
    diffs = dual_track_disagreements(cli_search, mcp_search, cli_preview, mcp_preview)
    assert not diffs, f"dual track disagrees on: {', '.join(diffs)}"
    return not diffs


def picked(payload: dict, fields: tuple[str, ...]) -> dict:
    return {name: payload.get(name) for name in fields}


def agent_only_evidence(search: dict, preview: dict) -> dict:
    """The agent-side fields this slice records but never claims as IPC contract."""
    hits = search.get("hits") or [{}]
    return {
        "search": picked(search, AGENT_ONLY_SEARCH_FIELDS),
        "hit": picked(hits[0], AGENT_ONLY_HIT_FIELDS),
        "preview": picked(preview, AGENT_ONLY_PREVIEW_FIELDS),
    }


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

    # Cheap, no build needed: fail before spending a minute on cargo if the
    # declared shared set has drifted from the app/agent DTOs.
    assert_shared_fields_match_app_dto()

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
    assert_preview_contract(cli_preview, label="cli preview")
    # Agent-only, not IPC contract: the app PreviewOut has no `path`, so this
    # only proves the CLI answered for the file it was asked about.
    assert cli_preview.get("path") == str(alpha), f"cli preview agent path {cli_preview.get('path')!r}"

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
    assert_preview_contract(mcp_preview, label="mcp preview")
    assert mcp_preview.get("path") == str(alpha), f"mcp preview agent path {mcp_preview.get('path')!r}"
    assert_mcp_parse_error(replies[2], label="mcp parse error")
    mcp_after = run.snapshot_tree(data_dir)
    assert_zero_write(mcp_before, mcp_after, label="mcp zero-write")

    # ---- cross-track honesty ----
    agreement = assert_dual_track_agreement(cli_search, mcp_search, cli_preview, mcp_preview)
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
    artifact("dual_track.response_agreement", agreement)
    artifact(
        "dual_track.compared_fields", len(SEARCH_AGREEMENT_FIELDS) + len(PREVIEW_AGREEMENT_FIELDS)
    )
    artifact("dual_track.snapshot_identical", cli_before == mcp_after)

    # ---- what this seam is, and is not ----
    artifact("seam.track", "rstxt-agent CLI + MCP (headless proxy)")
    artifact("seam.tauri_command_executed", False)
    artifact("seam.manual_test_item", "docs/manual-test-checklist-archive.md (Tauri search/preview in a window)")
    artifact("seam.shared_search_fields", " ".join(SHARED_SEARCH_FIELDS))
    artifact("seam.shared_preview_fields", " ".join(SHARED_PREVIEW_FIELDS))
    artifact("seam.shared_field_guard", "declared shared == app DTO fields (parsed)")
    artifact(
        "agent_only.note",
        "agent-only, NOT IPC contract: "
        + " ".join(
            [
                *AGENT_ONLY_SEARCH_FIELDS,
                *(f"hit.{name}" for name in AGENT_ONLY_HIT_FIELDS),
                *(f"preview.{name}" for name in AGENT_ONLY_PREVIEW_FIELDS),
            ]
        ),
    )
    artifact("cli_agent_only", json.dumps(agent_only_evidence(cli_search, cli_preview), ensure_ascii=False))
    artifact("mcp_agent_only", json.dumps(agent_only_evidence(mcp_search, mcp_preview), ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
