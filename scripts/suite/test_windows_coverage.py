#!/usr/bin/env python3
"""Cheap, bounded proof for the #244 Windows E/L read-only slice.

No Windows host, no registry, no installed app: every host answer is built in
memory and injected, and every repository-static check runs against a temporary
repo tree written by the test. The GREEN fixtures must produce verified items
and a clean static section; each RED fixture (wrong command shape, key still
present after uninstall, HKLM in the uninstall hook, per-machine installer,
missing launch code, unverified anchor) must produce failed/error - never a
pass, and never a fabricated registry key, path or human step.

Run: python3 -m unittest discover -s scripts/suite -p 'test_*.py' -v
"""

from __future__ import annotations

import importlib.util
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

SUITE = Path(__file__).resolve().parent
WC_PY = SUITE / "windows_coverage.py"
_spec = importlib.util.spec_from_file_location("suite_windows_coverage", WC_PY)
wc = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
sys.modules["suite_windows_coverage"] = wc
_spec.loader.exec_module(wc)

REAL_REPO = SUITE.parents[1]
ENV = {
    "LOCALAPPDATA": r"C:\Users\tester\AppData\Local",
    "USERPROFILE": r"C:\Users\tester",
    "APPDATA": r"C:\Users\tester\AppData\Roaming",
}
PATHS = wc.resolve_paths(ENV)
INSTALL = str(PATHS["install_dir"])
EXE = str(PATHS["executable"])
LNK = str(PATHS["start_menu_shortcut"])
DATA = str(PATHS["user_data_dir"])

GOOD_PROTOCOL = {
    wc.PROTOCOL_KEY: {
        "": "URL:rsTxtSearcher",
        "URL Protocol": "",
    },
    wc.PROTOCOL_ICON_KEY: {"": r'"C:\Users\tester\AppData\Local\rsTxtSearcher\rsTxtSearcher.exe"'},
    wc.PROTOCOL_COMMAND_KEY: {"": r'"C:\Users\tester\AppData\Local\rsTxtSearcher\rsTxtSearcher.exe" "%1"'},
}
GOOD_CONTEXT = {
    wc.CTX_DIR_KEY: {"MUIVerb": "在此搜索", "Icon": EXE, "MultiSelectModel": "Single"},
    wc.CTX_DIR_KEY + r"\command": {"": '"' + EXE + r'" --path "%1"'},
    wc.CTX_BG_KEY: {"MUIVerb": "Search here", "Icon": EXE, "MultiSelectModel": "Single"},
    wc.CTX_BG_KEY + r"\command": {"": '"' + EXE + r'" --path "%V"'},
}
GOOD_UNINSTALL_ENTRY = {
    wc.UNINSTALL_KEY: {"DisplayName": "rsTxtSearcher", "DisplayVersion": "0.1.0"},
}
GOOD_AUTOSTART = {wc.AUTOSTART_RUN_KEY: {"rsTxtSearcher": '"' + EXE + '" --autostart'}}


class FakeReader(wc.HostReader):
    def __init__(
        self,
        registry=None,
        *,
        dirs=(),
        files=(),
        available=True,
        reason=None,
        unparsable=False,
    ) -> None:
        self.registry = registry or {}
        self.dirs = set(dirs)
        self.files = set(files)
        self.flag = available
        self.reason = reason or "fake host unavailable"
        self.unparsable = unparsable
        self.calls = 0

    def available(self) -> bool:
        return self.flag

    def describe(self):
        return {
            "host_os": os.name,
            "available": self.flag,
            "registry_cli": "fake-reg" if self.flag else "",
        }

    def query_registry(self, probe):
        self.calls += 1
        if not self.flag:
            raise wc.HostUnavailable(self.reason)
        if self.unparsable:
            raise wc.HostContractError("unparsable reg output")
        if probe.key not in self.registry:
            return wc.RegistryAnswer(wc.ABSENT)
        entries = self.registry[probe.key]
        if probe.whole:
            return wc.RegistryAnswer("found", {k: ("REG_SZ", v) for k, v in entries.items()})
        selected = {}
        missing = []
        for name in probe.values:
            if name not in entries:
                missing.append(name)
                continue
            selected[name] = ("REG_SZ", entries[name])
        return wc.RegistryAnswer("found", selected, "", tuple(missing))

    def stat(self, path):
        if not self.flag:
            raise wc.HostUnavailable(self.reason)
        shown = str(path)
        if shown in self.dirs:
            return wc.PathAnswer(True, True, False, None)
        if shown in self.files:
            return wc.PathAnswer(True, False, True, 32)
        return wc.PathAnswer(False, False, False, None)


def collect(
    reader,
    *,
    repo=REAL_REPO,
    env=ENV,
    items=None,
    uninstall_observed=False,
    checklist_path=None,
):
    return wc.collect_evidence(
        repo=repo,
        checklist_path=checklist_path,
        reader=reader,
        env=env,
        items=items,
        uninstall_observed=uninstall_observed,
        now=lambda: "2026-11-29T00:00:00+00:00",
    )


def item(record, item_id):
    return next(entry for entry in record["items"] if entry["id"] == item_id)


# ---- minimal repo tree used to drive the static checks green/red -----------


def write_repo(root: Path, *, hook=None, conf=None) -> Path:
    files = {
        "crates/app/nsis-hooks.nsh": hook
        if hook is not None
        else "\n".join(
            [
                "; Uninstall cleanup only.",
                "!macro NSIS_HOOK_PREUNINSTALL",
                r'  DeleteRegKey HKCU "Software\Classes\rstxt"',
                r'  DeleteRegKey HKCU "Software\Classes\Directory\shell\rsTxtSearcher"',
                r'  DeleteRegKey HKCU "Software\Classes\Directory\Background\shell\rsTxtSearcher"',
                r'  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "rsTxtSearcher"',
                r'  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "rsTxtSearcher"',
                "!macroend",
                "",
            ]
        ),
        "crates/app/tauri.windows.conf.json": conf
        if conf is not None
        else json.dumps(
            {
                "bundle": {
                    "targets": ["nsis"],
                    "windows": {
                        "nsis": {
                            "installMode": "currentUser",
                            "languages": ["English", "SimpChinese"],
                            "displayLanguageSelector": False,
                            "installerHooks": "nsis-hooks.nsh",
                        }
                    },
                }
            }
        ),
        "crates/app/src/shell_integration.rs": "\n".join(
            [
                "const ROOT: &str = " + '"' + wc.PROTOCOL_KEY.replace("\\", "\\\\") + '";',
                "const CTX_DIR: &str = " + '"' + wc.CTX_DIR_KEY.replace("\\", "\\\\") + '";',
                "const CTX_BG: &str = " + '"' + wc.CTX_BG_KEY.replace("\\", "\\\\") + '";',
                "const RUN: &str = " + '"' + wc.AUTOSTART_RUN_KEY.replace("\\", "\\\\") + '";',
                "const APPROVED: &str = "
                + '"'
                + wc.AUTOSTART_APPROVED_KEY.replace("\\", "\\\\")
                + '";',
                "const VALUE: &str = " + '"' + wc.AUTOSTART_VALUE + '";',
                'const ARG: &str = "--autostart";',
                "fn open() { unsafe { RegOpenKeyExW(HKEY_CURRENT_USER) } }",
                "",
            ]
        ),
        "crates/app/src/lib.rs": "\n".join(
            [
                ".plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {}))",
                "setup: {",
                "  if !cfg!(debug_assertions) {",
                "    let _ = shell_integration::register_protocol();",
                "  }",
                "}",
                "",
            ]
        ),
        "crates/app/src/launch.rs": "\n".join(
            [
                'code: "launch:unknown_action",',
                'code: "launch:missing_action",',
                'code: "launch:wrong_scheme",',
                'code: "launch:malformed_url",',
                "",
            ]
        ),
        "crates/app/Cargo.toml": "tauri-plugin-single-instance = \"2\"\n",
        "frontend/src/i18n.ts": "\n".join(
            [
                '"launch:wrong_scheme": "launchErrWrongScheme",',
                '"launch:missing_action": "launchErrMissingAction",',
                '"launch:unknown_action": "launchErrUnknownAction",',
                '"launch:malformed_url": "launchErrMalformedUrl",',
                "",
            ]
        ),
    }
    for rel, body in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(body, encoding="utf-8")
    return root


class ReadOnlyPlanTests(unittest.TestCase):
    def test_every_probe_is_one_of_three_read_only_kinds(self):
        counts = wc.assert_read_only_plan(wc.ITEMS)
        self.assertEqual(counts["registry_read"], 17)
        self.assertEqual(counts["path_stat"], 8)
        self.assertEqual(counts["source_read"], 6)
        for entry in wc.ITEMS:
            for probe in entry.probes:
                self.assertIsInstance(probe, (wc.RegistryRead, wc.PathStat, wc.SourceRead))

    def test_every_host_command_is_a_reg_query_on_hkcu(self):
        commands = wc.read_only_commands(wc.ITEMS)
        self.assertTrue(commands)
        for command in commands:
            self.assertEqual(command[:2], ("reg", "query"))
            self.assertTrue(command[2].startswith("HKCU\\"))
            self.assertNotIn("/f", command)
        wc.assert_read_only_commands(commands)

    def test_write_verb_is_rejected(self):
        with self.assertRaises(wc.ContractError):
            wc.assert_read_only_commands([("reg", "add", "HKCU\\X", "/v", "y")])
        with self.assertRaises(wc.ContractError):
            wc.assert_read_only_commands([("powershell", "query", "HKCU\\X")])

    def test_unknown_probe_type_is_rejected(self):
        bad = wc.Item(
            id="x.bad",
            title="bad",
            section="E",
            checklist_identity="E.9",
            trigger=("deep link",),
            ticket=None,
            gate="any",
            host_precondition="p",
            host_mutation="m",
            human_observed="o",
            probes=("reg add HKCU\\X",),  # type: ignore[arg-type]
        )
        with self.assertRaises(wc.ContractError):
            wc.assert_read_only_plan((bad,))

    def test_absolute_hive_key_is_rejected(self):
        bad = wc.Item(
            id="x.hive",
            title="hive",
            section="E",
            checklist_identity="E.9",
            trigger=("deep link",),
            ticket=None,
            gate="any",
            host_precondition="p",
            host_mutation="m",
            human_observed="o",
            probes=(wc.RegistryRead(r"HKLM\Software\Classes\rstxt", whole=True),),
        )
        with self.assertRaises(wc.ContractError):
            wc.assert_read_only_plan((bad,))

    def test_item_without_probes_is_rejected(self):
        bad = wc.Item(
            id="x.empty",
            title="empty",
            section="E",
            checklist_identity="E.9",
            trigger=("deep link",),
            ticket=None,
            gate="any",
            host_precondition="p",
            host_mutation="m",
            human_observed="o",
            probes=(),
        )
        with self.assertRaises(wc.ContractError):
            wc.assert_read_only_plan((bad,))


class ContractTests(unittest.TestCase):
    def test_sections_and_independent_items(self):
        ids = [entry.id for entry in wc.ITEMS]
        self.assertEqual(len(ids), len(set(ids)))
        self.assertEqual(
            [entry.section for entry in wc.ITEMS].count("E"), 5
        )
        self.assertEqual(
            [entry.section for entry in wc.ITEMS].count("L"), 3
        )
        deep_link = [entry for entry in wc.ITEMS if entry.id.startswith("e.deep_link.")]
        self.assertEqual(len(deep_link), 3)
        self.assertEqual(
            {entry.id for entry in wc.ITEMS if entry.id.startswith("l.")},
            {"l.install", "l.upgrade", "l.uninstall"},
        )

    def test_every_item_is_human_executed_with_precondition(self):
        record = collect(FakeReader(available=False, reason="off-host"))
        for entry in record["items"]:
            self.assertEqual(entry["executor"], "human")
            self.assertEqual(entry["suite_scope"], "read_only_assertion")
            self.assertTrue(entry["host_precondition"])
            self.assertTrue(entry["host_mutation"])
            self.assertTrue(entry["human_observed"])

    def test_anchors_resolve_to_real_checklist_entries(self):
        module = wc.load_checklist_module()
        checklist = module.load_checklist(REAL_REPO / wc.CHECKLIST_REL)
        anchors = wc.resolve_anchors(checklist, wc.ITEMS)
        self.assertEqual(anchors["e.deep_link.cold_start"].identity, "E.9")
        self.assertEqual(anchors["e.deep_link.running"].identity, "E.10")
        self.assertEqual(anchors["e.deep_link.invalid_url"].identity, "E.11")
        self.assertEqual(anchors["e.context_menu"].identity, "E.12")
        self.assertEqual(anchors["l.install"].identity, "L.1")
        self.assertEqual(anchors["l.upgrade"].identity, "L.3")
        self.assertEqual(anchors["l.uninstall"].identity, "L.4")
        record = collect(FakeReader(available=False, reason="off-host"))
        for entry in record["items"]:
            self.assertIn("docs/manual-test-checklist-archive.md", entry["manual_test_item"])
            self.assertIn(entry["checklist_identity"], entry["manual_test_item"])

    def test_unresolvable_anchor_is_an_error_record(self):
        with tempfile.TemporaryDirectory() as tmp:
            checklist = Path(tmp) / "checklist.md"
            checklist.write_text("## E. Windows 首跑\n\n- [ ] **工具链**\n", encoding="utf-8")
            record = wc.collect_evidence(
                repo=write_repo(Path(tmp) / "repo"),
                checklist_path=checklist,
                reader=FakeReader(available=False, reason="off-host"),
                env=ENV,
            )
        self.assertEqual(record["status"], "error")
        self.assertEqual(record["items"], [])
        self.assertEqual(wc.exit_code(record), 1)
        # 只读计划本身在这一路径上已通过校验；失败的是清单锚点，不能倒写成计划未验证。
        self.assertTrue(record["read_only"]["plan_verified"])


class RegistryParsingTests(unittest.TestCase):
    def test_default_and_named_values(self):
        text = "\n".join(
            [
                "",
                r"HKEY_CURRENT_USER\Software\Classes\rstxt",
                "    (Default)    REG_SZ    URL:rsTxtSearcher",
                "    URL Protocol    REG_SZ    ",
                "",
                r"HKEY_CURRENT_USER\Software\Classes\rstxt\shell",
                "",
            ]
        )
        values = wc.parse_reg_output(text)
        self.assertEqual(values[""], ("REG_SZ", "URL:rsTxtSearcher"))
        self.assertEqual(values["URL Protocol"], ("REG_SZ", ""))

    def test_value_name_with_spaces(self):
        text = "    Some Value Name    REG_SZ    payload\n"
        self.assertEqual(wc.parse_reg_output(text)["Some Value Name"][1], "payload")

    def test_garbled_line_breaks_the_contract(self):
        with self.assertRaises(wc.HostContractError):
            wc.parse_reg_output("    this is not a reg value line\n")

    def test_render_path_uses_resolved_dirs(self):
        rendered = wc._render_path("{user_data_dir}\\config.toml", PATHS)
        self.assertEqual(str(rendered), DATA + "\\config.toml")
        self.assertIsNone(wc._render_path("{install_dir}", {}))


class ItemEvidenceTests(unittest.TestCase):
    def test_install_item_verified_when_paths_and_entry_exist(self):
        reader = FakeReader(
            {**GOOD_UNINSTALL_ENTRY},
            dirs={INSTALL},
            files={EXE, LNK},
        )
        record = collect(reader)
        entry = item(record, "l.install")
        self.assertEqual(entry["status"], "verified", entry["reason"])
        self.assertEqual(entry["probes_verified"], entry["probes_total"])
        self.assertEqual(record["status"], "verified")
        self.assertEqual(wc.exit_code(record), 0)

    def test_install_item_fails_on_empty_display_name(self):
        reader = FakeReader(
            {wc.UNINSTALL_KEY: {"DisplayName": ""}},
            dirs={INSTALL},
            files={EXE, LNK},
        )
        entry = item(collect(reader), "l.install")
        self.assertEqual(entry["status"], "failed")
        self.assertIn("display_name", entry["reason"])

    def test_deep_link_cold_start_fails_when_command_has_no_url_token(self):
        broken = dict(GOOD_PROTOCOL)
        broken[wc.PROTOCOL_COMMAND_KEY] = {"": '"' + EXE + '"'}
        reader = FakeReader(broken, dirs={INSTALL}, files={EXE})
        entry = item(collect(reader), "e.deep_link.cold_start")
        self.assertEqual(entry["status"], "failed")
        self.assertIn("open_command", entry["reason"])

    def test_partial_protocol_registration_fails(self):
        broken = {
            wc.PROTOCOL_KEY: {"": "URL:rsTxtSearcher"},  # 缺 URL Protocol
            wc.PROTOCOL_ICON_KEY: {"": EXE},
            wc.PROTOCOL_COMMAND_KEY: {"": '"' + EXE + '" "%1"'},
        }
        entry = item(collect(FakeReader(broken, dirs={INSTALL}, files={EXE})), "e.deep_link.cold_start")
        self.assertEqual(entry["status"], "failed")
        self.assertIn("缺少值", entry["reason"])

    def test_context_menu_fails_when_verb_is_unknown(self):
        broken = dict(GOOD_CONTEXT)
        broken[wc.CTX_DIR_KEY] = {"MUIVerb": "Search", "Icon": EXE, "MultiSelectModel": "Single"}
        reader = FakeReader(broken, dirs={INSTALL}, files={EXE})
        entry = item(collect(reader), "e.context_menu")
        self.assertEqual(entry["status"], "failed")
        self.assertIn("context_verb", entry["reason"])

    def test_autostart_absent_is_verified_optional(self):
        reader = FakeReader({}, dirs={INSTALL}, files={EXE})
        entry = item(collect(reader), "e.autostart")
        self.assertEqual(entry["status"], "verified", entry["reason"])
        self.assertEqual(entry["probes"][0]["status"], "verified")

    def test_autostart_wrong_shape_fails(self):
        reader = FakeReader(
            {wc.AUTOSTART_RUN_KEY: {"rsTxtSearcher": EXE + " --autostart"}},
            dirs={INSTALL},
            files={EXE},
        )
        entry = item(collect(reader), "e.autostart")
        self.assertEqual(entry["status"], "failed")
        self.assertIn("引号", entry["reason"])

    def test_uninstall_verified_when_keys_gone_and_data_kept(self):
        reader = FakeReader({}, dirs={DATA})
        entry = item(collect(reader, uninstall_observed=True), "l.uninstall")
        self.assertEqual(entry["status"], "verified", entry["reason"])
        self.assertEqual(entry["probes_total"], 9)
        self.assertEqual(
            [probe["status"] for probe in entry["probes"]], ["verified"] * 9
        )

    def test_uninstall_fails_when_protocol_key_survives(self):
        reader = FakeReader({wc.PROTOCOL_KEY: {"": "URL:rsTxtSearcher"}}, dirs={DATA})
        entry = item(collect(reader, uninstall_observed=True), "l.uninstall")
        self.assertEqual(entry["status"], "failed")
        self.assertIn("仍然存在", entry["reason"])

    def test_uninstall_probes_mirror_the_hook_target_set(self):
        probes = wc.uninstall_probes()
        self.assertEqual(len(probes), len(wc.UNINSTALL_TARGETS))
        for probe, (kind, key, value) in zip(probes, wc.UNINSTALL_TARGETS):
            self.assertEqual(probe.key, key)
            self.assertEqual(probe.expect, "absent")
            if kind == "RegKey":
                self.assertTrue(probe.whole)
            else:
                self.assertEqual(probe.values, (value,))


class GateTests(unittest.TestCase):
    def test_install_item_not_run_when_not_installed(self):
        record = collect(FakeReader({}, dirs=set()))
        entry = item(record, "l.install")
        self.assertEqual(entry["status"], "not_run")
        self.assertIn("未检出 release 安装", entry["reason"])

    def test_uninstall_not_run_while_still_installed(self):
        record = collect(FakeReader({}, dirs={INSTALL, DATA}, files={EXE}))
        entry = item(record, "l.uninstall")
        self.assertEqual(entry["status"], "not_run")
        self.assertIn("仍处于安装态", entry["reason"])

    def test_uninstall_not_run_without_declaration_even_with_stale_keys(self):
        # installed=false cannot tell "never installed" from "uninstalled":
        # leftover dev-time keys must not be judged as a failed uninstall.
        reader = FakeReader({wc.PROTOCOL_KEY: {"": "URL:rsTxtSearcher"}}, dirs={DATA})
        entry = item(collect(reader), "l.uninstall")
        self.assertEqual(entry["status"], "not_run", entry["reason"])
        self.assertIn("卸载", entry["reason"])
        # Host probes are gated off; the repo-only source assertion still runs.
        self.assertTrue(
            all(p["status"] == "not_run" for p in entry["probes"][:-1])
        )
        self.assertEqual(entry["probes"][-1]["status"], "verified")

    def test_uninstall_not_run_when_declared_but_user_data_missing(self):
        record = collect(FakeReader({}, dirs=set()), uninstall_observed=True)
        entry = item(record, "l.uninstall")
        self.assertEqual(entry["status"], "not_run")
        self.assertIn("用户数据目录不存在", entry["reason"])

    def test_gated_uninstall_stays_not_run_even_if_source_probe_fails(self):
        # A drifted repo contract must not resurrect the false "uninstall
        # failed" on a machine that never had a release install. The source
        # probe still records its own failure for audit; the gated item's
        # verdict stays not_run.
        hook = "\n".join(
            [
                "!macro NSIS_HOOK_PREUNINSTALL",
                r'  DeleteRegKey HKCU "Software\Classes\rstxt"',
                r'  DeleteRegKey HKLM "Software\Classes\rstxt"',
                "!macroend",
            ]
        )
        with tempfile.TemporaryDirectory() as tmp:
            record = collect(
                FakeReader({}, dirs={DATA}),
                repo=write_repo(Path(tmp), hook=hook),
                checklist_path=REAL_REPO / "docs/manual-test-checklist-archive.md",
            )
        entry = item(record, "l.uninstall")
        self.assertEqual(entry["status"], "not_run", entry["reason"])
        self.assertIn("未声明已执行卸载", entry["reason"])
        self.assertEqual(entry["probes"][-1]["status"], "failed")

    def test_uninstall_declaration_is_recorded_in_host_fact(self):
        record = collect(FakeReader({}, dirs={DATA}), uninstall_observed=True)
        self.assertTrue(record["host"]["uninstall_observed"])

    def test_upgrade_not_run_without_user_data(self):
        record = collect(FakeReader({}, dirs={INSTALL}, files={EXE}))
        entry = item(record, "l.upgrade")
        self.assertEqual(entry["status"], "not_run")
        self.assertIn("用户数据目录不存在", entry["reason"])

    def test_off_host_never_reports_a_pass(self):
        record = collect(FakeReader(available=False, reason="非 Windows 宿主"))
        for entry in record["items"]:
            self.assertEqual(entry["status"], "not_run", entry["id"])
            self.assertIn("非 Windows 宿主", entry["reason"])
        self.assertEqual(record["status"], "not_run")
        self.assertEqual(wc.exit_code(record), 0)

    def test_invalid_url_item_not_run_off_host_despite_source_probe(self):
        record = collect(FakeReader(available=False, reason="非 Windows 宿主"))
        entry = item(record, "e.deep_link.invalid_url")
        self.assertEqual(entry["status"], "not_run")
        self.assertTrue(entry["reason"])
        self.assertIn("非 Windows 宿主", entry["reason"])
        # 机器码源码检查仍作为静态证据留下，但宿主反馈从未被观察到，不判 verified。
        self.assertTrue(
            any(
                probe["kind"] == "source_read" and probe["status"] == "verified"
                for probe in entry["probes"]
            )
        )
        self.assertIn("launch", entry["human_observed"])

    def test_invalid_url_item_verified_on_windows_host(self):
        record = collect(FakeReader({}, dirs={INSTALL}, files={EXE}))
        entry = item(record, "e.deep_link.invalid_url")
        self.assertEqual(entry["status"], "verified", entry["reason"])

    def test_unavailable_host_reports_no_host_commands(self):
        record = collect(FakeReader(available=False, reason="非 Windows 宿主"))
        self.assertFalse(record["host"]["available"])
        self.assertEqual(record["summary"]["host_probes_verified"], 0)
        self.assertEqual(record["read_only"]["write_commands"], 0)


class StaticCheckTests(unittest.TestCase):
    def run_check(self, name, root):
        return wc.SOURCE_EVALUATORS[name](Path(root))

    def test_green_tree_passes_all_static_checks(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = write_repo(Path(tmp))
            for check in wc.SOURCE_CHECKS:
                self.assertIsNone(self.run_check(check.id, repo), check.id)

    def test_hook_with_hklm_fails(self):
        hook = "\n".join(
            [
                "!macro NSIS_HOOK_PREUNINSTALL",
                r'  DeleteRegKey HKCU "Software\Classes\rstxt"',
                r'  DeleteRegKey HKLM "Software\Classes\rstxt"',
                "!macroend",
            ]
        )
        with tempfile.TemporaryDirectory() as tmp:
            repo = write_repo(Path(tmp), hook=hook)
            detail = self.run_check("nsis.uninstall_scope", repo)
        self.assertIn("卸载删除集合", detail)

    def test_hook_that_deletes_user_data_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = write_repo(Path(tmp))
            hook = repo / "crates/app/nsis-hooks.nsh"
            hook.write_text(
                hook.read_text(encoding="utf-8").replace(
                    "!macroend", r'  DeleteRegKey HKCU "Software\rstxt\.rstxt"' + "\n!macroend"
                ),
                encoding="utf-8",
            )
            detail = self.run_check("nsis.uninstall_scope", repo)
        self.assertIsNotNone(detail)

    def test_unparsable_delete_line_is_a_contract_error(self):
        hook = "\n".join(
            [
                "!macro NSIS_HOOK_PREUNINSTALL",
                r'  DeleteRegKey HKCU "Software\Classes\rstxt" extra "oops"',
                "!macroend",
            ]
        )
        with tempfile.TemporaryDirectory() as tmp:
            repo = write_repo(Path(tmp), hook=hook)
            with self.assertRaises(wc.ContractError):
                self.run_check("nsis.uninstall_scope", repo)

    def test_per_machine_installer_fails(self):
        conf = json.dumps(
            {
                "bundle": {
                    "targets": ["nsis"],
                    "windows": {
                        "nsis": {
                            "installMode": "perMachine",
                            "languages": ["English", "SimpChinese"],
                            "displayLanguageSelector": False,
                            "installerHooks": "nsis-hooks.nsh",
                        }
                    },
                }
            }
        )
        with tempfile.TemporaryDirectory() as tmp:
            repo = write_repo(Path(tmp), conf=conf)
            detail = self.run_check("nsis.install_mode", repo)
        self.assertIn("installMode", detail)

    def test_missing_launch_code_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = write_repo(Path(tmp))
            i18n = repo / "frontend/src/i18n.ts"
            i18n.write_text(
                i18n.read_text(encoding="utf-8").replace(
                    '"launch:unknown_action":', '"launch:gone":'
                ),
                encoding="utf-8",
            )
            detail = self.run_check("launch.machine_codes", repo)
        self.assertIn("launch:unknown_action", detail)

    def test_missing_key_literal_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = write_repo(Path(tmp))
            src = repo / "crates/app/src/shell_integration.rs"
            src.write_text(
                src.read_text(encoding="utf-8").replace("Directory", "Folder"),
                encoding="utf-8",
            )
            detail = self.run_check("registry.declared_keys", repo)
        self.assertIn("右键", detail)

    def test_unregistered_register_protocol_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = write_repo(Path(tmp))
            lib = repo / "crates/app/src/lib.rs"
            lib.write_text(
                lib.read_text(encoding="utf-8").replace("debug_assertions", "true"),
                encoding="utf-8",
            )
            detail = self.run_check("protocol.release_only", repo)
        self.assertIn("debug_assertions", detail)

    def test_static_failure_turns_the_record_failed(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = write_repo(Path(tmp))
            hook = repo / "crates/app/nsis-hooks.nsh"
            hook.write_text(
                hook.read_text(encoding="utf-8").replace(
                    'DeleteRegKey HKCU "Software\\Classes\\rstxt"',
                    'DeleteRegKey HKLM "Software\\Classes\\rstxt"',
                ),
                encoding="utf-8",
            )
            record = wc.collect_evidence(
                repo=repo,
                checklist_path=REAL_REPO / wc.CHECKLIST_REL,
                reader=FakeReader(available=False, reason="off-host"),
                env=ENV,
                now=lambda: "2026-11-29T00:00:00+00:00",
            )
        self.assertEqual(record["status"], "failed")
        self.assertEqual(record["static"]["status"], "failed")
        self.assertEqual(wc.exit_code(record), 1)

    def test_current_repo_static_contract_is_green(self):
        record = collect(FakeReader(available=False, reason="off-host"))
        self.assertEqual(record["static"]["status"], "verified", record["static"])
        self.assertEqual(record["summary"]["static_checks"], 8)


class EvidenceShapeTests(unittest.TestCase):
    def setUp(self):
        self.record = collect(
            FakeReader(
                {**GOOD_PROTOCOL, **GOOD_CONTEXT, **GOOD_UNINSTALL_ENTRY},
                dirs={INSTALL, DATA},
                files={EXE, LNK},
            )
        )

    def test_read_only_claims(self):
        read_only = self.record["read_only"]
        self.assertTrue(read_only["plan_verified"])
        self.assertEqual(read_only["write_commands"], 0)
        self.assertEqual(read_only["user_data_content_reads"], 0)
        self.assertEqual(read_only["source_reads"], 6)
        self.assertTrue(read_only["host_commands"])

    def test_item_fields_are_recorded(self):
        for entry in self.record["items"]:
            for field in (
                "id",
                "checklist_identity",
                "executor",
                "suite_scope",
                "host_precondition",
                "host_mutation",
                "human_observed",
                "manual_test_item",
                "status",
            ):
                self.assertIn(field, entry)
            self.assertIn("probes", entry)
            for probe in entry["probes"]:
                self.assertIn(probe["status"], (wc.VERIFIED, wc.NOT_RUN, wc.FAILED, wc.ERROR, wc.ABSENT))
                self.assertNotIn("content", probe["observed"])

    def test_summary_counts_match_items(self):
        summary = self.record["summary"]
        self.assertEqual(summary["items_total"], len(self.record["items"]))
        self.assertEqual(summary["human_executed"], summary["items_total"])
        self.assertEqual(
            summary["verified"] + summary["not_run"] + summary["failed"] + summary["error"],
            summary["items_total"],
        )

    def test_artifact_lines_are_tab_separated_and_json_is_parseable(self):
        lines = wc.artifact_lines(self.record)
        self.assertTrue(all(line.startswith("SUITE_ARTIFACT\t") for line in lines))
        json_line = next(line for line in lines if "\twindows.evidence_json\t" in line)
        _, key, payload = json_line.split("\t", 2)
        self.assertEqual(key, "windows.evidence_json")
        self.assertEqual(json.loads(payload)["schema"], wc.SCHEMA)
        joined = "\n".join(lines)
        self.assertIn("\twindows.static.status\tverified", joined)
        self.assertIn("\twindows.item.l.install.status\tverified", joined)
        self.assertIn("\twindows.item.e.context_menu.status\tverified", joined)
        self.assertIn("\twindows.item.e.context_menu.executor\thuman", joined)

    def test_uninstall_declaration_artifact_is_computed_not_fabricated(self):
        declared = collect(FakeReader({}, dirs={DATA}), uninstall_observed=True)
        self.assertIn(
            "\twindows.host.uninstall_observed\ttrue",
            "\n".join(wc.artifact_lines(declared)),
        )
        undeclared = collect(FakeReader({}, dirs={DATA}))
        self.assertIn(
            "\twindows.host.uninstall_observed\tfalse",
            "\n".join(wc.artifact_lines(undeclared)),
        )
        # An older record without the fact must not get a made-up value.
        undeclared["host"].pop("uninstall_observed", None)
        self.assertNotIn(
            "windows.host.uninstall_observed",
            "\n".join(wc.artifact_lines(undeclared)),
        )

    def test_errors_and_failures_are_counted_distinctly(self):
        record = collect(FakeReader(available=True, unparsable=True, dirs={INSTALL}, files={EXE, LNK}))
        statuses = {entry["status"] for entry in record["items"]}
        self.assertIn("error", statuses)
        self.assertEqual(record["status"], "error")
        self.assertEqual(wc.exit_code(record), 1)


class ReadOnlyEvidenceComputationTests(unittest.TestCase):
    """Mutation proof: evidence fields follow the observed inputs, not constants."""

    @staticmethod
    def evidence(*, commands=None, log=None):
        counts = wc.assert_read_only_plan(wc.ITEMS)
        observed = wc.read_only_commands(wc.ITEMS) if commands is None else commands
        return wc.compute_read_only_evidence(
            wc.ITEMS, counts, observed, wc.ReadLog() if log is None else log
        )

    @staticmethod
    def artifact_values(record):
        values = {}
        for line in wc.artifact_lines(record):
            if not line.startswith("SUITE_ARTIFACT\t"):
                continue
            _, key, value = line.split("\t", 2)
            if key.startswith("windows.read_only."):
                values[key.split(".", 2)[2]] = value
        return values

    def test_green_fixture_fields_are_observed(self):
        observed = collect(FakeReader({}, dirs={INSTALL}, files={EXE}))["read_only"]
        self.assertTrue(observed["plan_verified"])
        self.assertEqual(observed["write_commands"], 0)
        self.assertEqual(observed["user_data_content_reads"], 0)
        self.assertEqual(observed["source_reads"], 6)
        self.assertEqual(sum(observed["probe_kinds"].values()), 31)

    def test_write_verb_in_command_list_flips_write_commands_and_plan(self):
        green = self.evidence()
        commands = wc.read_only_commands(wc.ITEMS) + (
            ("reg", "add", r"HKCU\Software\Classes\rstxt", "/v", "x"),
        )
        mutated = self.evidence(commands=commands)
        self.assertEqual(mutated["write_commands"], green["write_commands"] + 1)
        self.assertFalse(mutated["plan_verified"])

    def test_bare_shell_write_verb_is_counted(self):
        commands = wc.read_only_commands(wc.ITEMS) + (("del", DATA + r"\meta.db"),)
        self.assertEqual(self.evidence(commands=commands)["write_commands"], 1)

    def test_user_data_content_read_is_counted_from_log(self):
        green = self.evidence()
        log = wc.ReadLog()
        log.record("user_data_content", DATA + r"\meta.db")
        mutated = self.evidence(log=log)
        self.assertEqual(green["user_data_content_reads"], 0)
        self.assertEqual(mutated["user_data_content_reads"], 1)
        self.assertEqual(mutated["source_reads"], green["source_reads"])

    def test_artifact_values_come_from_record_not_defaults(self):
        record = collect(FakeReader({}, dirs={INSTALL}, files={EXE}))
        before = self.artifact_values(record)
        self.assertEqual(before["write_commands"], "0")
        self.assertEqual(before["user_data_content_reads"], "0")
        self.assertEqual(before["source_reads"], "6")
        record["read_only"].update(
            write_commands=3, user_data_content_reads=2, plan_verified=False
        )
        after = self.artifact_values(record)
        self.assertEqual(after["write_commands"], "3")
        self.assertEqual(after["user_data_content_reads"], "2")
        self.assertEqual(after["plan_verified"], "false")


class ExitCodeTests(unittest.TestCase):
    def test_exit_codes(self):
        self.assertEqual(wc.exit_code({"status": "verified"}), 0)
        self.assertEqual(wc.exit_code({"status": "not_run"}), 0)
        self.assertEqual(wc.exit_code({"status": "failed"}), 1)
        self.assertEqual(wc.exit_code({"status": "error"}), 1)

    def test_main_reports_usage_error(self):
        import contextlib
        import io

        with contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit) as caught:
                wc.main(["--nope"])
        self.assertEqual(caught.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
