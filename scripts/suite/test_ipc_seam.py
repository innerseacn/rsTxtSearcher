#!/usr/bin/env python3
"""Cheap, bounded RED→GREEN proof for the #238 command-boundary assertions.

No cargo, no index, no network: every helper is fed a fabricated JSON response
built in memory. The GREEN fixture must pass; each RED fixture changes exactly
one observed field and must raise ``AssertionError``. This is what proves the
new assertions can actually fail — the end-to-end `run.py ipc_seam` run then
supplies the GREEN evidence against the real binaries.

The fixtures below are `rstxt-agent` responses, which is what this slice can
observe headlessly: shared fields are asserted, agent-only fields are asserted
to be *outside* the contract, and `test_shared_fields_match_app_dto` re-reads
the Rust DTOs so the shared set cannot drift from crates/app/src/ipc/{search,preview}.rs.

Run: python3 -m unittest discover -s scripts/suite -p 'test_*.py' -v
"""

from __future__ import annotations

import copy
import importlib.util
import json
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

IPC_PY = Path(__file__).with_name("ipc_seam.py")
_spec = importlib.util.spec_from_file_location("suite_ipc_seam", IPC_PY)
ipc = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
sys.modules["suite_ipc_seam"] = ipc
_spec.loader.exec_module(ipc)

PATH = "/tmp/rstxt-suite-ipc/corpus/alpha.txt"


def search_payload() -> dict:
    return {
        "query": ipc.QUERY,
        "mode": "precise",
        "hits": [
            {
                "path": PATH,
                "name": "alpha.txt",
                "ext": "txt",
                "category": "text",
                "ext_group": "document",
                "mtime": 1_700_000_000,
                "size": 31,
                "score": 3.9,
                "matched_shards": 1,
                "verified": True,
            }
        ],
        "total": 1,
        "filtered_total": 1,
        "truncated": False,
        "total_is_lower_bound": False,
        "elapsed_ms": 1,
        "terms": [ipc.QUERY],
        "offset": 0,
        "limit": 20,
    }


def preview_payload() -> dict:
    return {
        "path": PATH,
        "text": "suite隔离甲 命中词 内容",
        "eof": True,
        "source": "disk",
    }


def mcp_reply(payload: dict, ident: int) -> dict:
    return {
        "jsonrpc": "2.0",
        "id": ident,
        "result": {
            "content": [{"type": "text", "text": json.dumps(payload, ensure_ascii=False)}]
        },
    }


class CommandBoundaryProof(unittest.TestCase):
    def assert_red(self, fn, *args, **kwargs) -> None:
        with self.assertRaises(AssertionError):
            fn(*args, **kwargs)

    def test_search_contract_red_green(self):
        ipc.assert_search_contract(search_payload(), expected_path=PATH, label="green")
        for key, bad in (("total", 2), ("truncated", True), ("total_is_lower_bound", True)):
            with self.subTest(field=key):
                payload = search_payload()
                payload[key] = bad
                self.assert_red(ipc.assert_search_contract, payload, expected_path=PATH, label=key)
        for key, bad in (("terms", []), ("terms", "x"), ("elapsed_ms", "1")):
            with self.subTest(field=key, value=bad):
                payload = search_payload()
                payload[key] = bad
                self.assert_red(ipc.assert_search_contract, payload, expected_path=PATH, label=key)
        payload = search_payload()
        payload["hits"][0]["ext_group"] = "text"  # category vs group conflation
        self.assert_red(ipc.assert_search_contract, payload, expected_path=PATH, label="ext_group")
        payload = search_payload()
        payload["hits"][0]["path"] = "/tmp/other.txt"
        self.assert_red(ipc.assert_search_contract, payload, expected_path=PATH, label="path")

    def test_agent_only_fields_are_not_contract(self):
        """Agent diagnostics must never be asserted as IPC contract fields."""
        payload = search_payload()
        payload.update({"query": "other", "mode": "fuzzy", "filtered_total": 99, "offset": 7, "limit": 1})
        payload["hits"][0].update({"verified": False, "score": 0.0, "matched_shards": 9})
        ipc.assert_search_contract(payload, expected_path=PATH, label="agent-only")
        preview = preview_payload()
        preview["path"] = "/tmp/somewhere-else.txt"  # agent-only, app PreviewOut has no path
        ipc.assert_preview_contract(preview, label="agent-only")

    def test_preview_contract_red_green(self):
        ipc.assert_preview_contract(preview_payload(), label="green")
        for key, bad in (("source", "snapshot"), ("eof", False), ("text", None)):
            with self.subTest(field=key):
                payload = preview_payload()
                payload[key] = bad
                self.assert_red(ipc.assert_preview_contract, payload, label=key)
        payload = preview_payload()
        payload["reason"] = "unreadable"
        self.assert_red(ipc.assert_preview_contract, payload, label="reason")
        payload = preview_payload()
        payload["next_offset"] = 5
        self.assert_red(ipc.assert_preview_contract, payload, label="next_offset")

    def test_shared_fields_match_app_dto(self):
        ipc.assert_shared_fields_match_app_dto()
        with mock.patch.object(ipc, "SHARED_PREVIEW_FIELDS", ipc.SHARED_PREVIEW_FIELDS[:-1]):
            self.assert_red(ipc.assert_shared_fields_match_app_dto)
        with mock.patch.object(ipc, "AGENT_ONLY_SEARCH_FIELDS", ()):
            self.assert_red(ipc.assert_shared_fields_match_app_dto)

    def test_cli_parse_error_red_green(self):
        good = SimpleNamespace(
            returncode=1,
            stdout="",
            stderr=json.dumps({"error": {"code": ipc.PARSE_CODE, "message": "x"}}),
        )
        self.assertEqual(ipc.assert_cli_parse_error(good, label="green")["error"]["code"], ipc.PARSE_CODE)
        bad_code = SimpleNamespace(
            returncode=1,
            stdout="",
            stderr=json.dumps({"error": {"code": "empty_query", "message": "x"}}),
        )
        self.assert_red(ipc.assert_cli_parse_error, bad_code, label="bad-code")
        bad_exit = SimpleNamespace(returncode=0, stdout="{}", stderr="")
        self.assert_red(ipc.assert_cli_parse_error, bad_exit, label="bad-exit")

    def test_mcp_reply_unwrap_red_green(self):
        self.assertEqual(
            ipc.assert_mcp_reply(mcp_reply(search_payload(), 1), expected_id=1, label="green")["total"], 1
        )
        self.assert_red(ipc.assert_mcp_reply, {"jsonrpc": "2.0", "id": 1, "error": {}}, expected_id=1, label="err")
        self.assert_red(ipc.assert_mcp_reply, mcp_reply(search_payload(), 9), expected_id=1, label="wrong-id")
        bad_type = mcp_reply(search_payload(), 1)
        bad_type["result"]["content"][0]["type"] = "image"
        self.assert_red(ipc.assert_mcp_reply, bad_type, expected_id=1, label="wrong-type")

    def test_mcp_parse_error_red_green(self):
        good = {
            "jsonrpc": "2.0",
            "id": 3,
            "error": {"code": -32603, "message": f"{ipc.PARSE_CODE}: parse: unexpected token: &"},
        }
        ipc.assert_mcp_parse_error(good, label="green")
        bad_code = copy.deepcopy(good)
        bad_code["error"]["code"] = -32602
        self.assert_red(ipc.assert_mcp_parse_error, bad_code, label="bad-code")
        bad_message = copy.deepcopy(good)
        bad_message["error"]["message"] = "data_unavailable: missing"
        self.assert_red(ipc.assert_mcp_parse_error, bad_message, label="bad-message")

    def test_dual_track_agreement_red_green(self):
        s, p = search_payload(), preview_payload()
        self.assertTrue(ipc.assert_dual_track_agreement(s, copy.deepcopy(s), p, copy.deepcopy(p)))
        self.assertEqual(ipc.dual_track_disagreements(s, copy.deepcopy(s), p, copy.deepcopy(p)), [])
        # A timing measurement is not an answer: elapsed_ms never repeats.
        slower = copy.deepcopy(s)
        slower["elapsed_ms"] = 999
        self.assertTrue(ipc.assert_dual_track_agreement(s, slower, p, copy.deepcopy(p)))
        self.assertEqual(ipc.dual_track_disagreements(s, slower, p, copy.deepcopy(p)), [])
        other = copy.deepcopy(s)
        other["total"] = 2
        self.assertEqual(ipc.dual_track_disagreements(s, other, p, copy.deepcopy(p)), ["search.total"])
        self.assert_red(ipc.assert_dual_track_agreement, s, other, p, copy.deepcopy(p))
        other_p = copy.deepcopy(p)
        other_p["source"] = "extract"
        self.assertEqual(ipc.dual_track_disagreements(s, copy.deepcopy(s), p, other_p), ["preview.source"])
        self.assert_red(ipc.assert_dual_track_agreement, s, copy.deepcopy(s), p, other_p)

    def test_zero_write_red_green(self):
        digest = "a" * 64
        ipc.assert_zero_write(digest, digest, label="green")
        self.assert_red(ipc.assert_zero_write, digest, "b" * 64, label="changed")


if __name__ == "__main__":
    unittest.main()
