#!/usr/bin/env python3
"""Shared pinned-component helpers for the ocr-rapidocr plugin (#323).

The online bootstrap (bootstrap.py, Unix) and the offline bundle builder
(scripts/package-ocr-offline.py) both consume plugins/ocr-rapidocr/components.json.
Hashing, downloading, extraction and marker bookkeeping live here once so the
two delivery paths cannot drift apart. bootstrap.ps1 keeps its own PowerShell
implementation (it runs under the embedded Windows runtime without Python).
"""
import hashlib
import os
import platform
import sys
import tarfile
import urllib.request
import zipfile
from pathlib import Path


def progress_percent(index, total, phase, bytes_, total_bytes) -> int:
    """Overall 0..100 estimate; mirrors Rust estimate_percent and bootstrap.ps1."""
    if total <= 0:
        return 100 if phase == "done" else 0
    if phase == "done":
        return 100
    base, span = {
        "download": (0.0, 0.60),
        "verify": (0.60, 0.15),
        "extract": (0.75, 0.20),
        "mark": (0.95, 0.05),
    }.get(phase, (0.0, 0.0))
    ratio = min(max(bytes_, 0) / total_bytes, 1.0) if total_bytes > 0 else 0.0
    done = min(max(index - 1, 0), total)
    return max(0, min(100, int((done + base + span * ratio) / total * 100)))


def macos_arm64() -> bool:
    return sys.platform == "darwin" and platform.machine().lower() in ("arm64", "aarch64")


def components_filename() -> str:
    """Platform-pinned component list; Windows keeps components.json."""
    return "components-macos-arm64.json" if macos_arm64() else "components.json"


def runtime_paths() -> tuple[str, str]:
    """(python executable, site-packages dir) relative to runtime/python."""
    if sys.platform == "win32":
        return "python.exe", "Lib/site-packages"
    return "bin/python3.12", "lib/python3.12/site-packages"


def sha256_file(path, on_progress=None) -> str:
    h = hashlib.sha256()
    total = os.path.getsize(path)
    done = 0
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
            done += len(chunk)
            if on_progress is not None:
                on_progress(done, total)
    return h.hexdigest()


def fetch(url: str, dest, on_progress=None) -> None:
    """Download to a sibling .part file, then atomically replace dest."""
    dest = Path(dest)
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + ".part")
    with urllib.request.urlopen(url, timeout=300) as resp, open(tmp, "wb") as out:
        try:
            total = int(resp.headers.get("Content-Length") or 0)
        except (TypeError, ValueError):
            total = 0
        done = 0
        while True:
            chunk = resp.read(1 << 20)
            if not chunk:
                break
            out.write(chunk)
            done += len(chunk)
            if on_progress is not None:
                on_progress(done, total)
    os.replace(tmp, dest)


def extract(comp: dict, archive, runtime_dir, on_progress=None) -> None:
    """Extract one pinned archive into <runtime_dir>/python*."""
    runtime = Path(runtime_dir)
    _, site_packages = runtime_paths()
    if comp["kind"] == "python_embed":
        dest = runtime / "python"
        dest.mkdir(parents=True, exist_ok=True)
        if sys.platform == "win32":
            with zipfile.ZipFile(archive) as zf:
                infos = zf.infolist()
                total = sum(info.file_size for info in infos)
                done = 0
                for info in infos:
                    zf.extract(info, dest)
                    done += info.file_size
                    if on_progress is not None:
                        on_progress(done, total)
            pth = dest / "python312._pth"
            if pth.is_file():
                text = pth.read_text(encoding="utf-8")
                if "Lib\\site-packages" not in text:
                    pth.write_text(text + "\nLib\\site-packages\nimport site\n", encoding="utf-8")
            return
        # python-build-standalone tarball: strip leading "python/" (some
        # releases nest the install tree under "python/install/").
        with tarfile.open(archive, "r:gz") as tf:
            members = tf.getmembers()
            total = sum(m.size for m in members if m.isfile())
            done = 0
            for member in members:
                parts = Path(member.name).parts
                if not parts or parts[0] != "python":
                    continue
                rest = parts[1:]
                if rest and rest[0] == "install":
                    rest = rest[1:]
                if not rest:
                    continue
                member.name = str(Path(*rest))
                try:
                    tf.extract(member, dest, filter="data")
                except TypeError:  # Python < 3.12 without extraction filters
                    tf.extract(member, dest)
                if member.isfile():
                    done += member.size
                    if on_progress is not None:
                        on_progress(done, total)
    else:
        dest = runtime / "python" / site_packages
        dest.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(archive) as zf:
            infos = zf.infolist()
            total = sum(info.file_size for info in infos)
            done = 0
            for info in infos:
                zf.extract(info, dest)
                done += info.file_size
                if on_progress is not None:
                    on_progress(done, total)


def marker_path(runtime_dir, filename: str) -> Path:
    return Path(runtime_dir) / ".installed" / (filename + ".sha256")


def marker_matches(runtime_dir, comp: dict) -> bool:
    """Compare marker hash case-insensitively, matching Rust's
    ComponentDecl marker check and PowerShell's default string comparison."""
    mp = marker_path(runtime_dir, comp["filename"])
    if not mp.is_file():
        return False
    try:
        return mp.read_text(encoding="utf-8").strip().lower() == comp["sha256"].lower()
    except OSError:
        return False


def component_installed(runtime_dir, comp: dict) -> bool:
    if not marker_matches(runtime_dir, comp):
        return False
    runtime = Path(runtime_dir) / "python"
    python_exe, site_packages = runtime_paths()
    if comp["kind"] == "python_embed":
        return (runtime / python_exe).is_file()
    return (runtime / site_packages).is_dir()


def write_marker(runtime_dir, comp: dict) -> None:
    mp = marker_path(runtime_dir, comp["filename"])
    mp.parent.mkdir(parents=True, exist_ok=True)
    mp.write_text(comp["sha256"] + "\n", encoding="utf-8")
