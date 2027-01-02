#!/usr/bin/env python3
"""Suite scenario 09 — Windows 系统节验收（E/L）只读断言切片（#244）.

    python3 scripts/suite/windows_coverage.py [--checklist PATH] [--out JSON]

清单 E 节（Windows 原生首跑）与 L 节（Windows 安装包）里的 deep link、资源管理器
右键菜单、NSIS 安装/升级/卸载都要在宿主上做**人执行**的变更：装 release 包、
Win+R 执行 URL、种注册表键、卸载。套件不代替人做任何一步，也不替人勾 checkbox；
它只做**只读断言**：读注册表键值、读安装目录/开始菜单/用户数据目录的元数据、
读仓库里已经落地的注册表写入与卸载钩子声明，再把「人做了什么、观察到什么」与
「套件读到了什么」分开记录。

两条证据层
----------
* static —— 仓库内只读断言，任何宿主都能跑：卸载钩子只删 5 个已登记 HKCU 键/值
  （不碰 HKLM、不删用户数据）、NSIS 为 per-user + 固定语言、协议键与右键键的
  注册表字面量与清单一致、launch:* 机器码前后端双语齐全、single-instance 插件
  已装、协议注册只走 release 构建。
* items —— 宿主只读断言，逐项对应清单 E.9/E.10/E.11/E.12/E.5 与 L.1/L.3/L.4：
  reg query 读键值 + Path.lstat 读元数据。WSL 是开发壳、不是产品宿主，非 Windows
  宿主上一律 not_run，不伪造任何读数。

状态（故意没有 PASS）
---------------------
    verified   套件在合法状态下读到了与契约一致的证据（静态检查 + 该项探针全绿）
    not_run    宿主不是 Windows / reg 不可用 / 该项的人步骤还没执行（未安装、
               仍安装态、默认数据目录不存在）。原因逐项写清，不当作通过
    failed     读到的事实与契约矛盾（例：卸载后协议键仍在、命令值不指向 exe）
    error      套件自身不满足契约（清单条目找不到、探针计划含写操作、reg 输出
               不可解析）。这是证据链故障，不是产品故障

runner 信封（rstxt-suite/evidence/v1）只有 pass/fail：信封 status: pass 只表示
「本场景产出了诚实的记录」，真正的裁决永远看 windows.items[*].status 与
windows.static.status。退出码 0 = 无矛盾（verified 或 not_run），1 = static 或
任一项 failed/error，2 = 参数错误。

只读保证（可复核）
------------------
探针计划只允许三种类型：RegistryRead（只生成 reg query argv）、PathStat（只 lstat
元数据，绝不打开文件内容）、SourceRead（只读仓库文本）。assert_read_only_plan 在
收集前拒绝任何其它探针、任何非 HKCU 的键、任何 reg query 以外的命令；记录里
windows.read_only 给出计数，均由实际计划/命令/读取记录现算（绿夹具下 write_commands 与
user_data_content_reads 都是 0，源码文本读取另计 source_reads）。卸载项的待验证键集与卸载钩子
解析出的删除集合来自同一份 #120 定案常量，所以「套件期望消失的键」与「卸载实际
删除的键」不会各自漂移。
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Mapping, Sequence

SCHEMA = "rstxt-suite/windows-evidence/v1"
ARTIFACT_PREFIX = "SUITE_ARTIFACT"
CHECKLIST_REL = Path("docs") / "manual-test-checklist-archive.md"
REPO_DEFAULT = Path(__file__).resolve().parents[2]
HIVE = "HKCU"
REGISTRY_CLI = "reg"
REGISTRY_TIMEOUT_S = 15
VERIFIED = "verified"
NOT_RUN = "not_run"
FAILED = "failed"
ERROR = "error"
ABSENT = "absent"
HUMAN = "human"
READ_ONLY_SCOPE = "read_only_assertion"

# 注册表写入的两处来源（应用侧 shell_integration.rs + 卸载钩子 nsis-hooks.nsh）。
# 这里只抄「键路径」用于读，不抄任何写操作；写入本身仍由产品代码拥有。
PROTOCOL_KEY = r"Software\Classes\rstxt"
PROTOCOL_ICON_KEY = r"Software\Classes\rstxt\DefaultIcon"
PROTOCOL_COMMAND_KEY = r"Software\Classes\rstxt\shell\open\command"
CTX_DIR_KEY = r"Software\Classes\Directory\shell\rsTxtSearcher"
CTX_BG_KEY = r"Software\Classes\Directory\Background\shell\rsTxtSearcher"
AUTOSTART_RUN_KEY = r"Software\Microsoft\Windows\CurrentVersion\Run"
AUTOSTART_APPROVED_KEY = (
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
)
UNINSTALL_KEY = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\rsTxtSearcher"
AUTOSTART_VALUE = "rsTxtSearcher"

# 卸载钩子必须删除、且只删除的 5 个目标（清单 L.4 / #120 定案）。钩子文件里出现
# 任何别的目标、或这里少/多一条，nsis.uninstall_scope 就失败。
UNINSTALL_TARGETS: tuple[tuple[str, str, str | None], ...] = (
    ("RegKey", PROTOCOL_KEY, None),
    ("RegKey", CTX_DIR_KEY, None),
    ("RegKey", CTX_BG_KEY, None),
    ("RegValue", AUTOSTART_RUN_KEY, AUTOSTART_VALUE),
    ("RegValue", AUTOSTART_APPROVED_KEY, AUTOSTART_VALUE),
)

# 应用侧写在 HKCU 的键必须在源码里以这些字面量出现（逻辑形式，单个反斜杠）。
DECLARED_KEY_LITERALS: tuple[tuple[str, str], ...] = (
    ("rstxt 协议键", PROTOCOL_KEY),
    ("右键·目录键", CTX_DIR_KEY),
    ("右键·空白处键", CTX_BG_KEY),
    ("自启 Run 键", AUTOSTART_RUN_KEY),
    ("自启 StartupApproved 键", AUTOSTART_APPROVED_KEY),
)

LAUNCH_CODES = ("launch:unknown_action", "launch:missing_action")


class WindowsCoverageError(RuntimeError):
    """Base class for contract/host evidence failures."""


class ContractError(WindowsCoverageError):
    """The probe plan or the checklist anchors violate the read-only contract."""


class HostUnavailable(WindowsCoverageError):
    """No read-only host inspection on this host (not Windows, no reg CLI)."""


class HostContractError(WindowsCoverageError):
    """The host answered, but not with the registry/path contract."""


# ---------------------------------------------------------------------------
# Probe plan — three read-only kinds, nothing else
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class RegistryRead:
    """One read-only reg query: a whole key or named values of one key."""

    key: str
    values: tuple[str, ...] = ("",)
    whole: bool = False
    expect: str = "present"  # "present" | "absent"
    optional: bool = False
    checks: tuple[str, ...] = ()


@dataclass(frozen=True)
class PathStat:
    """Metadata-only existence check; content is never opened."""

    path: str  # template: {install_dir} {executable} {user_data_dir} {start_menu_shortcut}
    kind: str  # "file" | "dir"
    expect: str = "present"  # "present" | "absent"


@dataclass(frozen=True)
class SourceRead:
    """One repository-static read-only assertion."""

    check: str


Probe = RegistryRead | PathStat | SourceRead


@dataclass(frozen=True)
class Item:
    """One independent acceptance item in checklist section E or L."""

    id: str
    title: str
    section: str
    checklist_identity: str
    trigger: tuple[str, ...]
    ticket: int | None
    gate: str
    host_precondition: str
    host_mutation: str
    human_observed: str
    probes: tuple[Probe, ...]


# ---- registry value validators (pure, fed the parsed value map) ------------


def _value(values: Mapping[str, tuple[str, str]], name: str) -> str | None:
    got = values.get(name)
    return None if got is None else got[1]


def _check_protocol_default(values: Mapping[str, tuple[str, str]]) -> str | None:
    data = _value(values, "")
    if data is None:
        return "缺少 (Default) 值"
    if data.strip() != "URL:rsTxtSearcher":
        return f"(Default) 应为 URL:rsTxtSearcher，实际 {data!r}"
    return None


def _check_url_protocol(values: Mapping[str, tuple[str, str]]) -> str | None:
    if _value(values, "URL Protocol") is None:
        return "缺少 URL Protocol 值"
    return None


def _check_nonempty_default(values: Mapping[str, tuple[str, str]]) -> str | None:
    data = _value(values, "")
    if data is None:
        return "缺少 (Default) 值"
    if not data.strip():
        return "(Default) 值为空"
    return None


def _check_open_command(values: Mapping[str, tuple[str, str]]) -> str | None:
    data = _value(values, "")
    if data is None:
        return "缺少 (Default) 命令值"
    compact = data.strip().lower().replace(" ", "")
    if "rstxtsearcher.exe" not in compact:
        return f"命令未指向 rsTxtSearcher.exe：{data!r}"
    if '"%1"' not in compact:
        return f"命令未把整条 URL 作为 %1 传入：{data!r}"
    return None


def _check_command_path_token(values: Mapping[str, tuple[str, str]]) -> str | None:
    data = _value(values, "")
    if data is None:
        return "缺少 (Default) 命令值"
    if "--path" not in data:
        return f"命令未带 --path：{data!r}"
    if not re.search(r"%[1V]", data):
        return f"命令未把目标路径作为 %1/%V 传入：{data!r}"
    return None


def _check_context_verb(values: Mapping[str, tuple[str, str]]) -> str | None:
    verb = _value(values, "MUIVerb")
    if verb is None:
        return "缺少 MUIVerb 值"
    if verb.strip() not in ("在此搜索", "Search here"):
        return f"MUIVerb 不是 zh/en 已登记文案：{verb!r}"
    icon = _value(values, "Icon")
    if icon is None or not icon.strip():
        return "缺少 Icon 值"
    model = _value(values, "MultiSelectModel")
    if model is None or model.strip() != "Single":
        return f"MultiSelectModel 应为 Single，实际 {model!r}"
    return None


def _check_autostart_value(values: Mapping[str, tuple[str, str]]) -> str | None:
    data = _value(values, AUTOSTART_VALUE)
    if data is None:
        return None  # 未勾选自启：合法状态，不是失败
    text = data.strip()
    if not text.startswith('"'):
        return f"Run 值未给 exe 加引号：{text!r}"
    if not text.endswith("--autostart"):
        return f"Run 值未带 --autostart：{text!r}"
    if "rstxtsearcher.exe" not in text.lower():
        return f"Run 值未指向 rsTxtSearcher.exe：{text!r}"
    return None


def _check_display_name(values: Mapping[str, tuple[str, str]]) -> str | None:
    name = _value(values, "DisplayName")
    if name is None or not name.strip():
        return "卸载登记项缺少 DisplayName"
    return None


REGISTRY_CHECKS: dict[str, Callable[[Mapping[str, tuple[str, str]]], str | None]] = {
    "protocol_default": _check_protocol_default,
    "url_protocol": _check_url_protocol,
    "nonempty_default": _check_nonempty_default,
    "open_command": _check_open_command,
    "context_verb": _check_context_verb,
    "context_command": _check_command_path_token,
    "autostart_value": _check_autostart_value,
    "display_name": _check_display_name,
}


def protocol_probes() -> tuple[RegistryRead, ...]:
    return (
        RegistryRead(
            PROTOCOL_KEY,
            values=("", "URL Protocol"),
            checks=("protocol_default", "url_protocol"),
        ),
        RegistryRead(PROTOCOL_ICON_KEY, values=("",), checks=("nonempty_default",)),
        RegistryRead(PROTOCOL_COMMAND_KEY, values=("",), checks=("open_command",)),
    )


def context_menu_probes() -> tuple[RegistryRead, ...]:
    probes: list[RegistryRead] = []
    for key in (CTX_DIR_KEY, CTX_BG_KEY):
        probes.append(
            RegistryRead(
                key,
                values=("MUIVerb", "Icon", "MultiSelectModel"),
                checks=("context_verb",),
            )
        )
        probes.append(
            RegistryRead(f"{key}\\command", values=("",), checks=("context_command",))
        )
    return tuple(probes)


def uninstall_probes() -> tuple[RegistryRead, ...]:
    """Absence probes derived from the same target set the hook must delete."""
    probes: list[RegistryRead] = []
    for kind, key, value in UNINSTALL_TARGETS:
        if kind == "RegKey":
            probes.append(RegistryRead(key, whole=True, expect="absent"))
        else:
            probes.append(RegistryRead(key, values=(value or "",), expect="absent"))
    return tuple(probes)


def default_items() -> tuple[Item, ...]:
    return (
        Item(
            id="e.deep_link.cold_start",
            title="Windows rstxt:// deep link · 冷启动",
            section="E",
            checklist_identity="E.9",
            trigger=("deep link", "冷启动"),
            ticket=121,
            gate="installed",
            host_precondition=(
                "Windows 11 原生检出；release 安装包已装到 %LOCALAPPDATA%\\rsTxtSearcher"
                " 且应用完全退出；协议键由首次启动写入 HKCU"
            ),
            host_mutation=(
                "装 release 包并完全退出应用，然后 Win+R 执行 "
                "rstxt://search?q=%E6%8A%A5%E5%91%8A"
            ),
            human_observed=(
                "进程 0→1、窗口前置、#q 预填「报告」、计数行有数字、零控制台报错"
            ),
            probes=protocol_probes(),
        ),
        Item(
            id="e.deep_link.running",
            title="Windows rstxt:// deep link · 已运行",
            section="E",
            checklist_identity="E.10",
            trigger=("deep link", "已运行"),
            ticket=121,
            gate="installed",
            host_precondition=(
                "同一安装；应用已在运行（可先关窗缩到托盘）；single-instance 插件已启用"
            ),
            host_mutation=("应用运行中再执行同一条 rstxt://search?q=… ，不重启进程"),
            human_observed=(
                "进程数不增加、不新开窗口、已有窗口前置并按 URL 重新预填执行"
            ),
            probes=(
                SourceRead("app.single_instance"),
                RegistryRead(
                    PROTOCOL_COMMAND_KEY, values=("",), checks=("open_command",)
                ),
            ),
        ),
        Item(
            id="e.deep_link.invalid_url",
            title="Windows rstxt:// deep link · 非法 URL",
            section="E",
            checklist_identity="E.11",
            trigger=("非法 URL", "未知动作"),
            ticket=121,
            gate="installed",
            host_precondition=(
                "Windows 原生宿主 + 同一 release 安装；应用运行中；"
                "前端 i18n 双语已带 launch:* 机器码映射"
            ),
            host_mutation=("依次执行 rstxt://open?q=x 与 rstxt://（缺动作）"),
            human_observed=(
                "#query-feedback 出现 launch:unknown_action / launch:missing_action "
                "红色文案，不崩溃、不清空既有结果"
            ),
            probes=(SourceRead("launch.machine_codes"),),
        ),
        Item(
            id="e.context_menu",
            title="Windows 资源管理器右键「在此搜索」",
            section="E",
            checklist_identity="E.12",
            trigger=("右键", "在此搜索"),
            ticket=123,
            gate="installed",
            host_precondition=(
                "同一安装；应用至少启动过一次；设置页「服务 → 右键菜单」保持默认开启"
            ),
            host_mutation=(
                "右键目录本体与目录空白处；再关闭开关保存、切 English 保存各看一次"
            ),
            human_observed=(
                "两处菜单出现「在此搜索」/ Search here；关闭后两棵键被删、再开恢复"
            ),
            probes=context_menu_probes(),
        ),
        Item(
            id="e.autostart",
            title="Windows 开机自启（HKCU Run）",
            section="E",
            checklist_identity="E.5",
            trigger=("autostart", "开机自启"),
            ticket=122,
            gate="installed",
            host_precondition=(
                "同一安装；设置页「服务 → 开机自启」按需勾选/取消（Run 值由应用写 HKCU）"
            ),
            host_mutation=("勾选自启 → 查 Run 值；取消勾选 → 再查一次"),
            human_observed=(
                'Run 值形如 "<exe 绝对路径>" --autostart，取消后消失；永不写 HKLM'
            ),
            probes=(
                RegistryRead(
                    AUTOSTART_RUN_KEY,
                    values=(AUTOSTART_VALUE,),
                    optional=True,
                    checks=("autostart_value",),
                ),
                RegistryRead(
                    AUTOSTART_APPROVED_KEY, values=(AUTOSTART_VALUE,), optional=True
                ),
                SourceRead("autostart.value_shape"),
            ),
        ),
        Item(
            id="l.install",
            title="NSIS 安装（per-user，不弹 UAC）",
            section="L",
            checklist_identity="L.1",
            trigger=("安装包", "安装"),
            ticket=126,
            gate="installed",
            host_precondition=(
                "Windows 原生检出 D:\\dev\\rsTxtSearcher；NSIS 工具链已离线预置；非提权账户"
            ),
            host_mutation=(
                "npm run tauri build 打出 *_x64-setup.exe 后双击安装（非提权）"
            ),
            human_observed=(
                "不弹 UAC；落在 %LOCALAPPDATA%\\rsTxtSearcher；开始菜单与应用和功能都有条目"
            ),
            probes=(
                PathStat("{install_dir}", "dir"),
                PathStat("{executable}", "file"),
                PathStat("{start_menu_shortcut}", "file"),
                RegistryRead(
                    UNINSTALL_KEY, values=("DisplayName",), checks=("display_name",)
                ),
                SourceRead("nsis.install_mode"),
            ),
        ),
        Item(
            id="l.upgrade",
            title="NSIS 升级（覆盖安装，保留用户数据）",
            section="L",
            checklist_identity="L.3",
            trigger=("升级", "覆盖安装"),
            ticket=126,
            gate="installed_with_data",
            host_precondition=(
                "已有旧版安装且默认数据目录 %USERPROFILE%\\.rstxt 建过索引；安装前先从托盘退出"
            ),
            host_mutation=("改版本号另打一包，覆盖安装（不卸载），记录升级前后版本"),
            human_observed=(
                "config.toml / index/ / meta.db 原样保留；设置与历史结果可用；版本号更新"
            ),
            probes=(
                PathStat("{user_data_dir}\\config.toml", "file"),
                PathStat("{user_data_dir}\\meta.db", "file"),
                RegistryRead(UNINSTALL_KEY, values=("DisplayVersion",)),
                SourceRead("nsis.install_mode"),
            ),
        ),
        Item(
            id="l.uninstall",
            title="NSIS 卸载（删 5 键，保留用户数据）",
            section="L",
            checklist_identity="L.4",
            trigger=("卸载", "数据保留"),
            ticket=126,
            gate="uninstalled_with_data",
            host_precondition=(
                "已装好的 release 包；5 个注册表键由人手工种好；默认数据目录存在且含 config.toml"
            ),
            host_mutation=("手工种好 #120 定案的 5 个键/值后，从「应用和功能」卸载"),
            human_observed=(
                "程序目录与开始菜单项消失；5 个键/值全被删且不多删；%USERPROFILE%\\.rstxt 保留"
            ),
            probes=uninstall_probes()
            + (
                PathStat("{install_dir}", "dir", expect="absent"),
                PathStat("{start_menu_shortcut}", "file", expect="absent"),
                PathStat("{user_data_dir}", "dir"),
                SourceRead("nsis.uninstall_scope"),
            ),
        ),
    )


ITEMS: tuple[Item, ...] = default_items()


# ---------------------------------------------------------------------------
# Repository-static read-only assertions
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class SourceCheck:
    id: str
    title: str
    paths: tuple[str, ...]


def _read(repo: Path, rel: str) -> str:
    path = repo / rel
    try:
        return path.read_text(encoding="utf-8", errors="replace")
    except OSError as exc:
        raise ContractError(f"读不到 {rel}: {exc}") from exc


def _logical(text: str) -> str:
    """Collapse Rust/NSIS double backslashes so logical key paths can match."""
    return text.replace("\\\\", "\\")


_DELETE_RE = re.compile(
    r"^\s*Delete(RegKey|RegValue)\s+(HKCU|HKLM|HKU|HKCR)\s+\"([^\"]+)\""
    r"(?:\s+\"([^\"]+)\")?\s*$",
    re.IGNORECASE,
)


def parse_nsis_delete_set(text: str) -> tuple[tuple[str, str, str, str | None], ...]:
    """Parse the uninstall hook into (Kind, Hive, Key, Value|None) delete ops."""
    ops: list[tuple[str, str, str, str | None]] = []
    for line in text.splitlines():
        stripped = line.strip()
        if not stripped or stripped.startswith(";"):
            continue
        match = _DELETE_RE.match(line)
        if match is None:
            if re.search(r"\bDeleteReg(Key|Value)\b", line, re.IGNORECASE):
                raise ContractError(f"卸载钩子有无法解析的删除行：{line.strip()!r}")
            continue
        kind = "RegKey" if match.group(1).lower() == "regkey" else "RegValue"
        hive = match.group(2).upper()
        key = match.group(3)
        value = match.group(4)
        if kind == "RegKey" and value is not None:
            raise ContractError(f"DeleteRegKey 带了值名：{line.strip()!r}")
        if kind == "RegValue" and value is None:
            raise ContractError(f"DeleteRegValue 缺值名：{line.strip()!r}")
        ops.append((kind, hive, key, value))
    return tuple(ops)


def check_nsis_uninstall_scope(repo: Path) -> str | None:
    text = _read(repo, "crates/app/nsis-hooks.nsh")
    ops = parse_nsis_delete_set(text)
    expected = tuple(
        (kind, "HKCU", key, value) for kind, key, value in UNINSTALL_TARGETS
    )
    if ops != expected:
        return f"卸载删除集合与 #120 定案不一致：{ops!r}"
    if any(hive != "HKCU" for _, hive, _, _ in ops):
        return "卸载钩子出现了非 HKCU 的删除目标"
    if re.search(r"\b(HKLM|HKEY_LOCAL_MACHINE)\b", _logical(text)):
        return "卸载钩子引用了 HKLM"
    if ".rstxt" in text:
        return "卸载钩子出现了用户数据目录 .rstxt"
    if "NSIS_HOOK_PREUNINSTALL" not in text:
        return "缺少 NSIS_HOOK_PREUNINSTALL 宏"
    return None


def check_nsis_install_mode(repo: Path) -> str | None:
    raw = _read(repo, "crates/app/tauri.windows.conf.json")
    try:
        conf = json.loads(raw)
    except json.JSONDecodeError as exc:
        return f"tauri.windows.conf.json 不是合法 JSON: {exc}"
    bundle = conf.get("bundle") if isinstance(conf, Mapping) else None
    if not isinstance(bundle, Mapping):
        return "缺少 bundle 配置"
    if bundle.get("targets") != ["nsis"]:
        return f'bundle.targets 应为 ["nsis"]，实际 {bundle.get("targets")!r}'
    nsis = ((bundle.get("windows") or {}).get("nsis")) or {}
    if not isinstance(nsis, Mapping):
        return "缺少 bundle.windows.nsis 配置"
    if nsis.get("installMode") != "currentUser":
        return f"installMode 应为 currentUser，实际 {nsis.get('installMode')!r}"
    if nsis.get("languages") != ["English", "SimpChinese"]:
        return f"安装向导语言集合变了：{nsis.get('languages')!r}"
    if nsis.get("displayLanguageSelector") is not False:
        return "displayLanguageSelector 必须为 false（跟随系统语言）"
    if nsis.get("installerHooks") != "nsis-hooks.nsh":
        return f"installerHooks 未指向 nsis-hooks.nsh：{nsis.get('installerHooks')!r}"
    return None


def check_declared_registry_keys(repo: Path) -> str | None:
    text = _logical(_read(repo, "crates/app/src/shell_integration.rs"))
    missing = [label for label, key in DECLARED_KEY_LITERALS if key not in text]
    if missing:
        return "shell_integration.rs 缺少已登记键字面量：" + "、".join(missing)
    return None


def check_no_hklm(repo: Path) -> str | None:
    base = repo / "crates/app/src"
    if not base.is_dir():
        return "crates/app/src 不存在"
    offenders: list[str] = []
    for path in sorted(base.glob("*.rs")):
        if "HKEY_LOCAL_MACHINE" in _read(repo, path.relative_to(repo).as_posix()):
            offenders.append(path.name)
    if offenders:
        return "应用侧出现 HKLM 句柄：" + "、".join(offenders)
    return None


def check_launch_machine_codes(repo: Path) -> str | None:
    rust = _read(repo, "crates/app/src/launch.rs")
    for code in LAUNCH_CODES:
        if code not in rust:
            return f"launch.rs 缺少机器码 {code}"
    i18n = _read(repo, "frontend/src/i18n.ts")
    for code in LAUNCH_CODES:
        if f'"{code}":' not in i18n:
            return f"i18n.ts 缺少 {code} 的文案映射"
    # 同一份 i18n 同时承载 zh/en 两套字典；四类外部唤起失败都必须有文案。
    for code in ("launch:wrong_scheme", "launch:malformed_url"):
        if f'"{code}":' not in i18n:
            return f"i18n.ts 缺少 {code} 的文案映射"
    return None


def check_single_instance(repo: Path) -> str | None:
    cargo = _read(repo, "crates/app/Cargo.toml")
    if "tauri-plugin-single-instance" not in cargo:
        return "Cargo.toml 未依赖 tauri-plugin-single-instance"
    lib = _read(repo, "crates/app/src/lib.rs")
    if "tauri_plugin_single_instance::init" not in lib:
        return "lib.rs 未注册 single-instance 插件"
    return None


def check_protocol_release_only(repo: Path) -> str | None:
    lib = _read(repo, "crates/app/src/lib.rs")
    index = lib.find("register_protocol()")
    if index < 0:
        return "lib.rs 未调用 shell_integration::register_protocol()"
    window = lib[max(0, index - 1200) : index]
    if "debug_assertions" not in window:
        return "register_protocol() 前没有 debug_assertions 门（协议键会在 dev 版注册）"
    return None


def check_autostart_value_shape(repo: Path) -> str | None:
    text = _read(repo, "crates/app/src/shell_integration.rs")
    for token in ("--autostart", AUTOSTART_VALUE):
        if token not in text:
            return f"自启写入缺少 {token}"
    if "HKEY_CURRENT_USER" not in text:
        return "自启写入未锚定 HKEY_CURRENT_USER"
    return None


SOURCE_CHECKS: tuple[SourceCheck, ...] = (
    SourceCheck(
        "nsis.uninstall_scope",
        "卸载钩子只删 #120 定案的 5 个 HKCU 键/值，不碰 HKLM、不删 .rstxt",
        ("crates/app/nsis-hooks.nsh",),
    ),
    SourceCheck(
        "nsis.install_mode",
        "NSIS per-user 安装 + 固定双语向导（不弹语言选择框）+ 挂载卸载钩子",
        ("crates/app/tauri.windows.conf.json",),
    ),
    SourceCheck(
        "registry.declared_keys",
        "协议键 / 右键两棵键 / 自启两处键在应用源码里以清单登记的字面量出现",
        ("crates/app/src/shell_integration.rs",),
    ),
    SourceCheck(
        "registry.no_hklm",
        "应用侧不出现 HKEY_LOCAL_MACHINE 句柄（永不写系统级注册表）",
        ("crates/app/src",),
    ),
    SourceCheck(
        "launch.machine_codes",
        "launch:unknown_action / launch:missing_action 在 Rust 与双语 i18n 中都存在",
        ("crates/app/src/launch.rs", "frontend/src/i18n.ts"),
    ),
    SourceCheck(
        "app.single_instance",
        "single-instance 插件已依赖并在 lib.rs 注册（deep link 已运行分支）",
        ("crates/app/Cargo.toml", "crates/app/src/lib.rs"),
    ),
    SourceCheck(
        "protocol.release_only",
        "协议键只在 release 构建注册（register_protocol 前有 debug_assertions 门）",
        ("crates/app/src/lib.rs",),
    ),
    SourceCheck(
        "autostart.value_shape",
        "自启 Run 值带引号 + --autostart，且只写 HKCU",
        ("crates/app/src/shell_integration.rs",),
    ),
)

SOURCE_EVALUATORS: dict[str, Callable[[Path], str | None]] = {
    "nsis.uninstall_scope": check_nsis_uninstall_scope,
    "nsis.install_mode": check_nsis_install_mode,
    "registry.declared_keys": check_declared_registry_keys,
    "registry.no_hklm": check_no_hklm,
    "launch.machine_codes": check_launch_machine_codes,
    "app.single_instance": check_single_instance,
    "protocol.release_only": check_protocol_release_only,
    "autostart.value_shape": check_autostart_value_shape,
}


# ---------------------------------------------------------------------------
# Read-only plans and the checklist contract
# ---------------------------------------------------------------------------


def registry_argv(probe: RegistryRead, value: str | None) -> list[str]:
    """Build the one and only host command this suite may run: reg query.

    A None value (or a whole-key probe) asks for the key itself, which is how a
    missing key is told apart from a missing value.
    """
    key = f"{HIVE}\\{probe.key}"
    if probe.whole or value is None:
        return [REGISTRY_CLI, "query", key]
    if value == "":
        return [REGISTRY_CLI, "query", key, "/ve"]
    return [REGISTRY_CLI, "query", key, "/v", value]


def assert_read_only_plan(items: Sequence[Item]) -> dict[str, int]:
    """Reject anything that is not registry-read / path-stat / source-read."""
    counts = {"registry_read": 0, "path_stat": 0, "source_read": 0}
    for item in items:
        if not item.probes:
            raise ContractError(f"{item.id} 没有只读断言探针")
        if item.gate not in GATES:
            raise ContractError(f"{item.id} 的 phase gate 未登记：{item.gate}")
        for probe in item.probes:
            if isinstance(probe, RegistryRead):
                if not probe.key or probe.key.startswith("\\"):
                    raise ContractError(f"{item.id}: 非法注册表键 {probe.key!r}")
                if probe.key.upper().startswith(
                    ("HKLM", "HKU", "HKCR", "HKEY_")
                ):
                    raise ContractError(f"{item.id}: 只允许 HKCU 相对键 {probe.key!r}")
                if probe.expect not in ("present", "absent"):
                    raise ContractError(f"{item.id}: 非法期望 {probe.expect!r}")
                for check in probe.checks:
                    if check not in REGISTRY_CHECKS:
                        raise ContractError(f"{item.id}: 未登记的校验器 {check!r}")
                counts["registry_read"] += 1
            elif isinstance(probe, PathStat):
                if probe.kind not in ("file", "dir"):
                    raise ContractError(f"{item.id}: 非法路径类型 {probe.kind!r}")
                if probe.expect not in ("present", "absent"):
                    raise ContractError(f"{item.id}: 非法期望 {probe.expect!r}")
                counts["path_stat"] += 1
            elif isinstance(probe, SourceRead):
                if probe.check not in SOURCE_EVALUATORS:
                    raise ContractError(f"{item.id}: 未登记的静态检查 {probe.check!r}")
                counts["source_read"] += 1
            else:  # pragma: no cover - defensive
                raise ContractError(f"{item.id}: 不允许的探针类型 {type(probe).__name__}")
    return counts


def read_only_commands(items: Sequence[Item]) -> tuple[tuple[str, ...], ...]:
    """Every host command the plan can produce, for the evidence record."""
    argv: list[tuple[str, ...]] = []
    for item in items:
        for probe in item.probes:
            if isinstance(probe, RegistryRead):
                # 先确认键存在，再逐个值查询：键缺失（该项未执行）与值缺失
                # （注册不完整 = 失败）在证据里是两种不同事实。
                argv.append(tuple(registry_argv(probe, None)))
                if probe.whole:
                    continue
                for value in probe.values:
                    argv.append(tuple(registry_argv(probe, value)))
    return tuple(argv)


_WRITE_VERBS = frozenset(
    {"add", "delete", "copy", "save", "restore", "load", "unload", "import", "export"}
)
_READ_VERBS = frozenset({"query"})


def assert_read_only_commands(argv: Sequence[Sequence[str]]) -> None:
    for command in argv:
        if not is_read_only_command(command):
            if len(command) < 3 or command[0] != REGISTRY_CLI:
                raise ContractError(f"非 reg 命令：{command!r}")
            if command[1] not in _READ_VERBS:
                raise ContractError(f"reg 子命令不是只读查询：{command!r}")
            raise ContractError(f"命令含写动词：{command!r}")


# 宿主上其它可能的写动词（del / rm 等）：证据字段按命令字面量现算。
_HOST_WRITE_VERBS = frozenset(
    {"del", "rm", "erase", "copy", "move", "md", "mkdir", "rd", "rmdir", "setx"}
)


def is_write_command(command: Sequence[str]) -> bool:
    """A command carries a write verb - counted from the command, never assumed."""
    tokens = [str(token).lower() for token in command]
    if not tokens:
        return False
    if tokens[0] == REGISTRY_CLI:
        return bool(set(tokens[1:]) & (_WRITE_VERBS | _HOST_WRITE_VERBS))
    return bool(set(tokens) & (_WRITE_VERBS | _HOST_WRITE_VERBS))


def is_read_only_command(command: Sequence[str]) -> bool:
    return (
        len(command) >= 3
        and command[0] == REGISTRY_CLI
        and command[1] in _READ_VERBS
        and not is_write_command(command)
    )


@dataclass(frozen=True)
class ReadEvent:
    """One read the suite actually performed while evaluating the plan."""

    kind: str  # "source_text" | "user_data_content" | "path_metadata" | "registry_metadata"
    target: str


@dataclass
class ReadLog:
    """Observed reads; evidence counts are derived from this log, not constants."""

    events: list[ReadEvent] = field(default_factory=list)

    def record(self, kind: str, target: str) -> None:
        self.events.append(ReadEvent(kind, target))


def compute_read_only_evidence(
    items: Sequence[Item],
    counts: Mapping[str, int],
    commands: Sequence[Sequence[str]],
    read_log: ReadLog,
) -> dict[str, Any]:
    """Derive every read_only evidence field from the observed plan/commands/reads.

    Nothing here is a literal: a write verb inserted into the command list, or a
    user-data content read inserted into the log, changes the emitted count.
    """
    planned = sum(len(item.probes) for item in items)
    observed = sum(counts.get(name, 0) for name in ("registry_read", "path_stat", "source_read"))
    plan_verified = (
        bool(counts)
        and observed == planned
        and all(is_read_only_command(command) for command in commands)
    )
    return {
        "plan_verified": plan_verified,
        "probe_kinds": {
            name: counts.get(name, 0) for name in ("registry_read", "path_stat", "source_read")
        },
        "host_commands": [list(command) for command in commands],
        "write_commands": sum(1 for command in commands if is_write_command(command)),
        "source_reads": sum(1 for event in read_log.events if event.kind == "source_text"),
        "user_data_content_reads": sum(
            1 for event in read_log.events if event.kind == "user_data_content"
        ),
        "note": (
            "注册表只 query、路径只 lstat 元数据、仓库源码只读文本；"
            "用户数据目录内容从不打开（user_data_content_reads 由实际读取记录现算）"
        ),
    }


def load_checklist_module() -> Any:
    """Reuse the checklist parser; never re-implement the markdown grammar."""
    import importlib.util

    path = Path(__file__).resolve().parent / "checklist_web.py"
    spec = importlib.util.spec_from_file_location("suite_checklist_web", path)
    if spec is None or spec.loader is None:  # pragma: no cover - defensive
        raise ContractError("加载 checklist_web.py 失败")
    module = importlib.util.module_from_spec(spec)
    sys.modules.setdefault("suite_checklist_web", module)
    spec.loader.exec_module(module)
    return module


@dataclass(frozen=True)
class Anchor:
    identity: str
    section: str
    headline: str


def resolve_anchors(checklist: Any, items: Sequence[Item]) -> dict[str, Anchor]:
    """Every item must resolve to one real E/L checklist entry (trigger words)."""
    anchors: dict[str, Anchor] = {}
    for item in items:
        section = checklist.section(item.section)
        if section is None:
            raise ContractError(f"{item.id}: 清单缺 {item.section} 节")
        candidates = checklist.section_items(item.section)
        matches = [
            entry
            for entry in candidates
            if all(token in entry.headline for token in item.trigger)
        ]
        if not matches:
            raise ContractError(
                f"{item.id}: {item.section} 节里找不到含 {item.trigger!r} 的条目"
            )
        entry = next(
            (cand for cand in matches if cand.identity == item.checklist_identity), None
        )
        if entry is None:
            ids = ", ".join(cand.identity for cand in matches)
            raise ContractError(
                f"{item.id}: 登记的 {item.checklist_identity} 不是含"
                f" {item.trigger!r} 的条目（匹配到 {ids}）"
            )
        anchors[item.id] = Anchor(entry.identity, entry.section, entry.headline)
    return anchors


def manual_pointer(anchor: Anchor) -> str:
    return (
        f"{CHECKLIST_REL.as_posix()} · {anchor.identity}"
        f"（{anchor.section} 节「{anchor.headline[:48]}」）"
    )


# ---------------------------------------------------------------------------
# Host reader — read-only by construction
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class RegistryAnswer:
    status: str  # "found" | "absent"
    values: Mapping[str, tuple[str, str]] = field(default_factory=dict)
    detail: str = ""
    missing: tuple[str, ...] = ()


@dataclass(frozen=True)
class PathAnswer:
    exists: bool
    is_dir: bool
    is_file: bool
    size: int | None

    def as_dict(self) -> dict[str, Any]:
        return {
            "exists": self.exists,
            "is_dir": self.is_dir,
            "is_file": self.is_file,
            "size": self.size,
        }


_REG_VALUE_LINE = re.compile(
    r"^ {4}(?P<name>.+?) {2,}(?P<type>REG_[A-Z_]+)(?: {2,}(?P<data>.*))?$"
)


def parse_reg_output(text: str) -> dict[str, tuple[str, str]]:
    """Parse reg query value lines into name -> (type, data)."""
    values: dict[str, tuple[str, str]] = {}
    for line in text.splitlines():
        if not line.startswith("    "):
            continue  # subkey header / blank line
        match = _REG_VALUE_LINE.match(line)
        if match is None:
            if line.strip():
                raise HostContractError(f"无法解析 reg 输出行：{line!r}")
            continue
        name = match.group("name").strip()
        if name == "(Default)":
            name = ""
        values[name] = (match.group("type"), (match.group("data") or "").rstrip())
    return values


class HostReader:
    """Protocol: availability, registry query, metadata stat."""

    def available(self) -> bool:  # pragma: no cover - interface
        raise NotImplementedError

    def describe(self) -> dict[str, Any]:  # pragma: no cover - interface
        raise NotImplementedError

    def query_registry(self, probe: RegistryRead) -> RegistryAnswer:
        raise NotImplementedError  # pragma: no cover - interface

    def stat(self, path: Path) -> PathAnswer:
        raise NotImplementedError  # pragma: no cover - interface


class UnavailableHostReader(HostReader):
    """Off-Windows host: no registry, no Windows path metadata is invented."""

    def __init__(self, reason: str) -> None:
        self.reason = reason

    def available(self) -> bool:
        return False

    def describe(self) -> dict[str, Any]:
        return {"host_os": os.name, "available": False, "reason": self.reason}

    def query_registry(self, probe: RegistryRead) -> RegistryAnswer:
        raise HostUnavailable(self.reason)

    def stat(self, path: Path) -> PathAnswer:
        raise HostUnavailable(self.reason)


class WindowsHostReader(HostReader):
    """Windows-native read-only reader: reg query + lstat only."""

    def __init__(self, cli: str | None = None) -> None:
        self.cli = cli or REGISTRY_CLI
        self.reason = "非 Windows 宿主或找不到 reg：WSL 是开发壳，不做宿主注册表断言"

    def available(self) -> bool:
        return os.name == "nt" and shutil.which(self.cli) is not None

    def describe(self) -> dict[str, Any]:
        available = self.available()
        return {
            "host_os": os.name,
            "available": available,
            "registry_cli": shutil.which(self.cli) or "",
            "reason": "" if available else self.reason,
        }

    def _query(self, argv: Sequence[str]) -> tuple[int, str]:
        assert_read_only_commands((argv,))
        try:
            done = subprocess.run(
                argv,
                capture_output=True,
                text=True,
                encoding="oem",
                errors="replace",
                timeout=REGISTRY_TIMEOUT_S,
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            raise HostUnavailable(f"reg query 失败：{exc}") from exc
        if done.returncode not in (0, 1):
            raise HostContractError(
                f"reg query 退出码 {done.returncode}: {done.stderr.strip()[:200]}"
            )
        return done.returncode, done.stdout

    def query_registry(self, probe: RegistryRead) -> RegistryAnswer:
        if not self.available():
            raise HostUnavailable(
                "非 Windows 宿主或找不到 reg：WSL 是开发壳，不做宿主注册表断言"
            )
        key_argv = [REGISTRY_CLI, "query", f"{HIVE}\\{probe.key}"]
        code, output = self._query(key_argv)
        if code == 1:
            return RegistryAnswer(ABSENT, {}, "reg query: 键不存在")
        parsed = parse_reg_output(output)
        if probe.whole:
            return RegistryAnswer("found", parsed, "reg query: 键存在")
        # 键存在但某个值缺失是「注册不完整」，与整个键缺失区分开：前者是失败，
        # 后者只是该项还没执行。值查询各自失败时收集到 missing。
        merged: dict[str, tuple[str, str]] = {}
        missing: list[str] = []
        for value in probe.values:
            value_code, value_output = self._query(registry_argv(probe, value))
            if value_code == 1:
                missing.append(value)
                continue
            found = parse_reg_output(value_output)
            if value not in found:
                missing.append(value)
                continue
            merged.update(found)
        return RegistryAnswer("found", merged, "", tuple(missing))

    def stat(self, path: Path) -> PathAnswer:
        if not self.available():
            raise HostUnavailable("非 Windows 宿主：不读 Windows 路径元数据")
        import stat as stat_module

        try:
            info = path.lstat()
        except OSError:
            return PathAnswer(False, False, False, None)
        mode = info.st_mode
        return PathAnswer(
            True,
            stat_module.S_ISDIR(mode),
            stat_module.S_ISREG(mode),
            info.st_size,
        )


# ---------------------------------------------------------------------------
# Gates and item evaluation
# ---------------------------------------------------------------------------


def _gate_any(view: "HostView") -> str | None:
    return None


def _gate_installed(view: "HostView") -> str | None:
    if not view.available:
        return view.reason or "宿主不可用"
    if not view.facts["installed"]:
        shown = view.install_dir if view.install_dir is not None else "安装目录未定义"
        return f"未检出 release 安装（{shown} 不存在），该项人步骤尚未执行"
    return None


def _gate_installed_with_data(view: "HostView") -> str | None:
    reason = _gate_installed(view)
    if reason:
        return reason
    if not view.facts["user_data"]:
        shown = view.user_data_dir if view.user_data_dir is not None else "未定义"
        return f"用户数据目录不存在（{shown}），保留语义无法验证"
    return None


def _gate_uninstalled_with_data(view: "HostView") -> str | None:
    if not view.available:
        return view.reason or "宿主不可用"
    if view.facts["installed"]:
        return "仍处于安装态，卸载阶段尚未执行"
    # installed=false alone cannot distinguish "never installed" from
    # "installed then uninstalled" — both have no program dir / Uninstall key
    # and both keep the user data dir. Reading the 5 keys in that state would
    # turn leftover dev-time registrations into a false "uninstall failed".
    # The human must declare the L.4 step was performed (--uninstall-observed).
    if not view.uninstall_observed:
        return (
            "未声明已执行卸载（--uninstall-observed）；"
            "未安装态无法区分「从未安装」与「已卸载」，L.4 不判定"
        )
    if not view.facts["user_data"]:
        shown = view.user_data_dir if view.user_data_dir is not None else "未定义"
        return f"用户数据目录不存在（{shown}），卸载保留语义无法验证"
    return None


GATES: dict[str, Callable[["HostView"], str | None]] = {
    "any": _gate_any,
    "installed": _gate_installed,
    "installed_with_data": _gate_installed_with_data,
    "uninstalled_with_data": _gate_uninstalled_with_data,
}


@dataclass(frozen=True)
class HostView:
    available: bool
    reason: str | None
    install_dir: Path | None
    user_data_dir: Path | None
    start_menu_shortcut: Path | None
    executable: Path | None
    facts: Mapping[str, bool]
    uninstall_observed: bool = False


def resolve_paths(
    env: Mapping[str, str],
    install_dir: str | None = None,
    user_data_dir: str | None = None,
    start_menu_dir: str | None = None,
) -> dict[str, Path | None]:
    local = env.get("LOCALAPPDATA")
    profile = env.get("USERPROFILE")
    appdata = env.get("APPDATA")
    install = (
        Path(install_dir)
        if install_dir
        else (Path(local) / "rsTxtSearcher" if local else None)
    )
    data = (
        Path(user_data_dir)
        if user_data_dir
        else (Path(profile) / ".rstxt" if profile else None)
    )
    menu = (
        Path(start_menu_dir)
        if start_menu_dir
        else (
            Path(appdata) / "Microsoft" / "Windows" / "Start Menu" / "Programs"
            if appdata
            else None
        )
    )
    return {
        "install_dir": install,
        "user_data_dir": data,
        "start_menu_shortcut": (menu / "rsTxtSearcher.lnk") if menu else None,
        "executable": (install / "rsTxtSearcher.exe") if install else None,
    }


def build_view(
    reader: HostReader,
    paths: Mapping[str, Path | None],
    uninstall_observed: bool = False,
) -> HostView:
    if not reader.available():
        reason = getattr(reader, "reason", None) or "宿主不支持只读注册表检查"
        return HostView(
            available=False,
            reason=reason,
            install_dir=paths["install_dir"],
            user_data_dir=paths["user_data_dir"],
            start_menu_shortcut=paths["start_menu_shortcut"],
            executable=paths["executable"],
            facts={
                "installed": False,
                "user_data": False,
                "executable": False,
                "start_menu_shortcut": False,
            },
            uninstall_observed=uninstall_observed,
        )

    def exists(path: Path | None) -> bool:
        return bool(path is not None and reader.stat(path).exists)

    return HostView(
        available=True,
        reason=None,
        install_dir=paths["install_dir"],
        user_data_dir=paths["user_data_dir"],
        start_menu_shortcut=paths["start_menu_shortcut"],
        executable=paths["executable"],
        facts={
            "installed": exists(paths["install_dir"]),
            "executable": exists(paths["executable"]),
            "start_menu_shortcut": exists(paths["start_menu_shortcut"]),
            "user_data": exists(paths["user_data_dir"]),
        },
        uninstall_observed=uninstall_observed,
    )


def _render_path(template: str, paths: Mapping[str, Path | None]) -> Path | None:
    rendered = template
    for name in ("install_dir", "user_data_dir", "executable", "start_menu_shortcut"):
        if "{" + name + "}" in rendered:
            path = paths.get(name)
            if path is None:
                return None
            rendered = rendered.replace("{" + name + "}", str(path))
    return Path(rendered)


def evaluate_registry_probe(
    probe: RegistryRead, reader: HostReader, read_log: ReadLog | None = None
) -> dict[str, Any]:
    record: dict[str, Any] = {
        "kind": "registry_read",
        "target": f"{HIVE}\\{probe.key}"
        + (
            ""
            if probe.whole
            else f" ({', '.join(name or '(Default)' for name in probe.values)})"
        ),
        "expect": probe.expect,
        "observed": {},
    }
    if read_log is not None:
        read_log.record("registry_metadata", f"{HIVE}\\{probe.key}")
    try:
        answer = reader.query_registry(probe)
    except HostUnavailable as exc:
        record.update(status=NOT_RUN, detail=str(exc))
        return record
    except HostContractError as exc:
        record.update(status=ERROR, detail=str(exc))
        return record
    record["observed"] = {name: data for name, (_, data) in answer.values.items()}
    if answer.status == ABSENT:
        if probe.expect == "absent":
            record.update(status=VERIFIED, detail="键/值不存在（与卸载后预期一致）")
        elif probe.optional:
            record.update(status=VERIFIED, detail="未写入（可选键，合法状态）")
        else:
            record.update(status=ABSENT, detail="键/值不存在")
        return record
    if probe.expect == "absent":
        record.update(status=FAILED, detail="卸载后键/值仍然存在")
        return record
    if answer.missing:
        shown = ", ".join(name or "(Default)" for name in answer.missing)
        record.update(status=FAILED, detail=f"键存在但缺少值：{shown}")
        return record
    for check in probe.checks:
        problem = REGISTRY_CHECKS[check](answer.values)
        if problem:
            record.update(status=FAILED, detail=f"{check}: {problem}")
            return record
    record.update(status=VERIFIED, detail="键值形状与契约一致")
    return record


def evaluate_path_probe(
    probe: PathStat,
    reader: HostReader,
    paths: Mapping[str, Path | None],
    read_log: ReadLog | None = None,
) -> dict[str, Any]:
    record: dict[str, Any] = {
        "kind": "path_stat",
        "target": probe.path,
        "expect": probe.expect,
        "observed": {},
    }
    resolved = _render_path(probe.path, paths)
    if resolved is None:
        record.update(
            status=NOT_RUN,
            detail="宿主未定义该路径（缺 LOCALAPPDATA/USERPROFILE/APPDATA）",
        )
        return record
    record["target"] = str(resolved)
    if read_log is not None:
        read_log.record("path_metadata", str(resolved))
    try:
        answer = reader.stat(resolved)
    except HostUnavailable as exc:
        record.update(status=NOT_RUN, detail=str(exc))
        return record
    record["observed"] = answer.as_dict()
    match = answer.is_dir if probe.kind == "dir" else answer.is_file
    if probe.expect == "present":
        record.update(
            status=VERIFIED if match else FAILED,
            detail="存在" if match else f"{probe.kind} 不存在",
        )
    else:
        record.update(
            status=VERIFIED if not answer.exists else FAILED,
            detail="已不存在" if not answer.exists else "卸载后仍然存在",
        )
    return record


def evaluate_source_probe(
    probe: SourceRead, repo: Path, read_log: ReadLog | None = None
) -> dict[str, Any]:
    record: dict[str, Any] = {
        "kind": "source_read",
        "target": f"source:{probe.check}",
        "expect": "present",
        "observed": {"repo": str(repo)},
    }
    if read_log is not None:
        read_log.record("source_text", f"source:{probe.check}")
    try:
        problem = SOURCE_EVALUATORS[probe.check](repo)
    except ContractError as exc:
        record.update(status=ERROR, detail=str(exc))
        return record
    if problem:
        record.update(status=FAILED, detail=problem)
    else:
        record.update(status=VERIFIED, detail="仓库内只读断言成立")
    return record


def _probe_target(probe: Probe, paths: Mapping[str, Path | None]) -> str:
    if isinstance(probe, RegistryRead):
        suffix = (
            ""
            if probe.whole
            else f" ({', '.join(name or '(Default)' for name in probe.values)})"
        )
        return f"{HIVE}\\{probe.key}{suffix}"
    if isinstance(probe, PathStat):
        resolved = _render_path(probe.path, paths)
        return str(resolved) if resolved is not None else probe.path
    return f"source:{probe.check}"


def _gated_probe(probe: Probe, paths: Mapping[str, Path | None], reason: str) -> dict:
    return {
        "kind": (
            "registry_read"
            if isinstance(probe, RegistryRead)
            else "path_stat"
            if isinstance(probe, PathStat)
            else "source_read"
        ),
        "target": _probe_target(probe, paths),
        "expect": getattr(probe, "expect", "present"),
        "observed": {},
        "status": NOT_RUN,
        "detail": reason,
    }


def evaluate_item(
    item: Item,
    view: HostView,
    reader: HostReader,
    repo: Path,
    paths: Mapping[str, Path | None],
    anchors: Mapping[str, Anchor],
    read_log: ReadLog | None = None,
) -> dict[str, Any]:
    gate_reason = GATES[item.gate](view)
    probes: list[dict[str, Any]] = []
    for probe in item.probes:
        if gate_reason and not isinstance(probe, SourceRead):
            # 阶段未到：不读宿主，也不把「没装所以不存在」记成失败。
            probes.append(_gated_probe(probe, paths, gate_reason))
            continue
        if isinstance(probe, RegistryRead):
            probes.append(evaluate_registry_probe(probe, reader, read_log))
        elif isinstance(probe, PathStat):
            probes.append(evaluate_path_probe(probe, reader, paths, read_log))
        else:
            probes.append(evaluate_source_probe(probe, repo, read_log))

    statuses = [probe["status"] for probe in probes]
    reasons = [
        probe["detail"]
        for probe in probes
        if probe["status"] not in (VERIFIED, ABSENT)
    ]
    if gate_reason:
        # A gated stage is never judged. SourceRead probes still run (repo
        # assertions are host-independent) and keep their own failed status,
        # and a static failure already fails the record's static section —
        # but neither may turn this item back into a false "uninstall failed".
        status, reason = NOT_RUN, gate_reason
    elif FAILED in statuses:
        status = FAILED
        reason = "; ".join(
            probe["detail"] for probe in probes if probe["status"] == FAILED
        )
    elif ERROR in statuses:
        status = ERROR
        reason = "; ".join(
            probe["detail"] for probe in probes if probe["status"] == ERROR
        )
    elif all(value == VERIFIED for value in statuses):
        status, reason = VERIFIED, None
    else:
        status, reason = NOT_RUN, "; ".join(dict.fromkeys(reasons)) or "宿主未读到信号"

    anchor = anchors[item.id]
    return {
        "id": item.id,
        "title": item.title,
        "section": item.section,
        "checklist_identity": item.checklist_identity,
        "ticket": item.ticket,
        "executor": HUMAN,
        "suite_scope": READ_ONLY_SCOPE,
        "host_precondition": item.host_precondition,
        "host_mutation": item.host_mutation,
        "human_observed": item.human_observed,
        "phase_gate": item.gate,
        "status": status,
        "reason": reason,
        "probes_total": len(probes),
        "probes_verified": sum(1 for value in statuses if value == VERIFIED),
        "probes": probes,
        "manual_test_item": manual_pointer(anchor),
    }


# ---------------------------------------------------------------------------
# Evidence record
# ---------------------------------------------------------------------------


def utc_now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds")


def collect_evidence(
    repo: Path = REPO_DEFAULT,
    checklist_path: Path | None = None,
    reader: HostReader | None = None,
    *,
    env: Mapping[str, str] | None = None,
    install_dir: str | None = None,
    user_data_dir: str | None = None,
    start_menu_dir: str | None = None,
    items: Sequence[Item] | None = None,
    uninstall_observed: bool = False,
    now: Callable[[], str] = utc_now,
) -> dict[str, Any]:
    """Build the read-only E/L evidence record; never raises on host trouble."""
    repo = Path(repo)
    env = os.environ if env is None else env
    items = tuple(ITEMS if items is None else items)
    checklist_file = Path(checklist_path or repo / CHECKLIST_REL)
    reader = reader if reader is not None else WindowsHostReader()
    host: dict[str, Any] = dict(reader.describe())
    host["platform"] = (
        "windows-native"
        if os.name == "nt"
        else ("wsl" if env.get("WSL_DISTRO_NAME") or env.get("WSL_INTEROP") else "posix")
    )
    paths = resolve_paths(env, install_dir, user_data_dir, start_menu_dir)
    host["install_dir"] = _display(paths["install_dir"])
    host["user_data_dir"] = _display(paths["user_data_dir"])
    host["user_data_dir_source"] = "--user-data-dir" if user_data_dir else "default"
    host["uninstall_observed"] = uninstall_observed
    host["timestamp"] = now()

    counts: dict[str, int] = {}
    commands: tuple[tuple[str, ...], ...] = ()
    plan_error: str | None = None
    try:
        counts = assert_read_only_plan(items)
        commands = read_only_commands(items)
        assert_read_only_commands(commands)
    except ContractError as exc:
        plan_error = f"只读计划不成立：{exc}"

    read_log = ReadLog()
    read_only = compute_read_only_evidence(items, counts, commands, read_log)
    if plan_error:
        return _error_record(host, plan_error, items, read_only)

    try:
        checklist = load_checklist_module().load_checklist(checklist_file)
        anchors = resolve_anchors(checklist, items)
    except (ContractError, OSError) as exc:
        return _error_record(host, f"清单锚点不成立：{exc}", items, read_only)

    static_records = []
    for check in SOURCE_CHECKS:
        try:
            problem = SOURCE_EVALUATORS[check.id](repo)
        except ContractError as exc:
            problem = str(exc)
        static_records.append(
            {
                "id": check.id,
                "title": check.title,
                "status": FAILED if problem else VERIFIED,
                "detail": problem or "成立",
            }
        )
    static_failed = [record for record in static_records if record["status"] != VERIFIED]

    view = build_view(reader, paths, uninstall_observed=uninstall_observed)
    host["facts"] = dict(view.facts)
    item_records = [
        evaluate_item(item, view, reader, repo, paths, anchors, read_log) for item in items
    ]
    # 读取日志现在是完整的（source_text / path_metadata / registry_metadata 都已记录），
    # 用同一份观测重新现算 read_only，避免把收集前的空日志快照当成证据。
    read_only = compute_read_only_evidence(items, counts, commands, read_log)

    statuses = [record["status"] for record in item_records]
    host_verified = sum(
        1
        for record in item_records
        for probe in record["probes"]
        if probe["kind"] in ("registry_read", "path_stat")
        and probe["status"] == VERIFIED
    )
    if static_failed or FAILED in statuses:
        status = FAILED
    elif ERROR in statuses:
        status = ERROR
    elif host_verified:
        status = VERIFIED
    else:
        status = NOT_RUN

    uncovered = (
        {
            "checklist_identity": "L.2",
            "reason": "首启的扫描/搜索由 L.1 安装后的手测覆盖；向导语言是静态配置断言（nsis.install_mode），不单列宿主项",
        },
        {
            "checklist_identity": "L.5",
            "reason": "离线重打包是构建机上的两次构建对照；套件不代跑 tauri build，只断言 NSIS per-user 配置",
        },
    )
    return {
        "schema": SCHEMA,
        "status": status,
        "timestamp": host["timestamp"],
        "host": host,
        "checklist": str(checklist_file),
        "read_only": read_only,
        "static": {
            "status": FAILED if static_failed else VERIFIED,
            "checks": static_records,
            "failed": len(static_failed),
        },
        "items": item_records,
        "summary": {
            "items_total": len(item_records),
            "human_executed": sum(
                1 for record in item_records if record["executor"] == HUMAN
            ),
            "verified": statuses.count(VERIFIED),
            "not_run": statuses.count(NOT_RUN),
            "failed": statuses.count(FAILED),
            "error": statuses.count(ERROR),
            "static_checks": len(static_records),
            "read_only_probes": sum(counts.values()),
            "host_probes_verified": host_verified,
        },
        "uncovered": list(uncovered),
    }


def _display(path: Path | None) -> str | None:
    return None if path is None else str(path)


def _error_record(
    host: Mapping[str, Any],
    reason: str,
    items: Sequence[Item],
    read_only: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    if read_only is None:  # pragma: no cover - all call sites pass observed evidence
        read_only = compute_read_only_evidence(items, {}, (), ReadLog())
    return {
        "schema": SCHEMA,
        "status": ERROR,
        "timestamp": host.get("timestamp", utc_now()),
        "host": dict(host),
        "checklist": "",
        "read_only": dict(read_only),
        "static": {"status": ERROR, "checks": [], "failed": 0},
        "items": [],
        "summary": {
            "items_total": len(items),
            "human_executed": len(items),
            "verified": 0,
            "not_run": 0,
            "failed": 0,
            "error": len(items),
            "static_checks": 0,
            "read_only_probes": 0,
        },
        "uncovered": [],
        "reason": reason,
    }


def exit_code(record: Mapping[str, Any]) -> int:
    """0 = no contradiction (verified/not_run), 1 = failure or harness error."""
    return 0 if record.get("status") in (VERIFIED, NOT_RUN) else 1


def _clean(value: Any) -> str:
    return str(value).replace("\t", " ").replace("\r", " ").replace("\n", " ")


def artifact_lines(record: Mapping[str, Any]) -> list[str]:
    """Render the record as dotted SUITE_ARTIFACT lines for run.py."""
    lines: list[str] = []

    def add(key: str, value: Any) -> None:
        lines.append(f"{ARTIFACT_PREFIX}\t{key}\t{_clean(value)}")

    add("windows.schema", record.get("schema", ""))
    add("windows.status", record.get("status", ""))
    add("windows.reason", record.get("reason") or "")
    add("windows.timestamp", record.get("timestamp", ""))
    add(
        "windows.note",
        "信封 status 只描述记录是否诚实产出；裁决看 windows.static.status 与 windows.item.*.status",
    )
    host = record.get("host") or {}
    add("windows.host.os", host.get("host_os", ""))
    add("windows.host.platform", host.get("platform", ""))
    add("windows.host.available", "true" if host.get("available") else "false")
    add("windows.host.registry_cli", host.get("registry_cli", ""))
    add("windows.host.reason", host.get("reason", ""))
    add("windows.host.install_dir", host.get("install_dir") or "")
    add("windows.host.user_data_dir", host.get("user_data_dir") or "")
    add("windows.host.user_data_dir_source", host.get("user_data_dir_source", ""))
    # Only emit when the record actually carries the fact — never fabricate a
    # false for an older record that predates the L.4 declaration flag.
    if "uninstall_observed" in host:
        add(
            "windows.host.uninstall_observed",
            "true" if host["uninstall_observed"] else "false",
        )
    facts = host.get("facts") or {}
    for name in ("installed", "executable", "start_menu_shortcut", "user_data"):
        add(f"windows.host.fact.{name}", "true" if facts.get(name) else "false")

    # Read-only evidence values come straight from the record: no .get(..., 0)
    # fallback that would turn a missing observation into a constant zero.
    read_only = record["read_only"]
    add(
        "windows.read_only.plan_verified",
        "true" if read_only["plan_verified"] else "false",
    )
    for name in ("registry_read", "path_stat", "source_read"):
        add(f"windows.read_only.probe.{name}", read_only["probe_kinds"][name])
    add("windows.read_only.write_commands", read_only["write_commands"])
    add("windows.read_only.source_reads", read_only["source_reads"])
    add(
        "windows.read_only.user_data_content_reads",
        read_only["user_data_content_reads"],
    )
    add("windows.read_only.note", read_only["note"])
    for index, command in enumerate(read_only["host_commands"], 1):
        add(f"windows.read_only.command.{index}", " ".join(command))

    static = record.get("static") or {}
    add("windows.static.status", static.get("status", ""))
    add("windows.static.checks", len(static.get("checks") or []))
    add("windows.static.failed", static.get("failed", 0))
    for check in static.get("checks") or []:
        add(f"windows.static.check.{check['id']}.status", check.get("status", ""))
        add(f"windows.static.check.{check['id']}.detail", check.get("detail", ""))

    summary = record.get("summary") or {}
    for name in (
        "items_total",
        "human_executed",
        "verified",
        "not_run",
        "failed",
        "error",
        "static_checks",
        "read_only_probes",
        "host_probes_verified",
    ):
        add(f"windows.summary.{name}", summary.get(name, 0))

    for item in record.get("items") or []:
        prefix = f"windows.item.{item['id']}"
        add(f"{prefix}.status", item.get("status", ""))
        add(f"{prefix}.executor", item.get("executor", ""))
        add(f"{prefix}.suite_scope", item.get("suite_scope", ""))
        add(f"{prefix}.checklist", item.get("checklist_identity", ""))
        add(f"{prefix}.ticket", item.get("ticket") or "")
        add(f"{prefix}.gate", item.get("phase_gate", ""))
        add(f"{prefix}.host_precondition", item.get("host_precondition", ""))
        add(f"{prefix}.host_mutation", item.get("host_mutation", ""))
        add(f"{prefix}.human_observed", item.get("human_observed", ""))
        add(f"{prefix}.probes_total", item.get("probes_total", 0))
        add(f"{prefix}.probes_verified", item.get("probes_verified", 0))
        add(f"{prefix}.reason", item.get("reason") or "")
        add(f"{prefix}.manual_test_item", item.get("manual_test_item", ""))
        for index, probe in enumerate(item.get("probes") or [], 1):
            add(f"{prefix}.probe.{index}.kind", probe.get("kind", ""))
            add(f"{prefix}.probe.{index}.target", probe.get("target", ""))
            add(f"{prefix}.probe.{index}.status", probe.get("status", ""))
            add(f"{prefix}.probe.{index}.detail", probe.get("detail", ""))

    for entry in record.get("uncovered") or []:
        add(f"windows.uncovered.{entry['checklist_identity']}", entry["reason"])

    add(
        "windows.evidence_json",
        json.dumps(record, ensure_ascii=False, separators=(",", ":")),
    )
    return lines


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Windows 系统节（E/L）只读验收断言（#244）"
    )
    parser.add_argument("--repo", default=str(REPO_DEFAULT), help="仓库根（默认自动定位）")
    parser.add_argument(
        "--checklist", default=None, help="清单路径（默认 <repo>/docs/manual-test-checklist-archive.md）"
    )
    parser.add_argument(
        "--install-dir",
        default=None,
        help="覆盖安装目录（默认 %%LOCALAPPDATA%%\\rsTxtSearcher）",
    )
    parser.add_argument(
        "--user-data-dir",
        default=None,
        help="覆盖用户数据目录（默认 %%USERPROFILE%%\\.rstxt）",
    )
    parser.add_argument(
        "--start-menu-dir", default=None, help="覆盖开始菜单 Programs 目录"
    )
    parser.add_argument("--out", default=None, help="同时把证据 JSON 写到该路径")
    parser.add_argument(
        "--uninstall-observed",
        action="store_true",
        help=(
            "声明人工已按清单 L.4 种键并完成卸载；"
            "未声明时 L.4 一律 not_run，不把「从未安装」误判为「卸载失败」"
        ),
    )
    args = parser.parse_args(argv)

    record = collect_evidence(
        repo=Path(args.repo),
        checklist_path=Path(args.checklist) if args.checklist else None,
        install_dir=args.install_dir,
        user_data_dir=args.user_data_dir,
        start_menu_dir=args.start_menu_dir,
        uninstall_observed=args.uninstall_observed,
    )
    for line in artifact_lines(record):
        print(line)
    if args.out:
        Path(args.out).write_text(
            json.dumps(record, ensure_ascii=False, indent=2), encoding="utf-8"
        )
    return exit_code(record)


if __name__ == "__main__":
    sys.exit(main())
