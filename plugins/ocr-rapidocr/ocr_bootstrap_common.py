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
import urllib.request
import zipfile
from pathlib import Path


def sha256_file(path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def fetch(url: str, dest) -> None:
    """Download to a sibling .part file, then atomically replace dest."""
    dest = Path(dest)
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + ".part")
    with urllib.request.urlopen(url, timeout=120) as resp, open(tmp, "wb") as out:
        while True:
            chunk = resp.read(1 << 20)
            if not chunk:
                break
            out.write(chunk)
    os.replace(tmp, dest)


def extract(comp: dict, archive, runtime_dir) -> None:
    """Extract one pinned archive into <runtime_dir>/python*."""
    runtime = Path(runtime_dir)
    if comp["kind"] == "python_embed":
        dest = runtime / "python"
        dest.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(archive) as zf:
            zf.extractall(dest)
        pth = dest / "python312._pth"
        if pth.is_file():
            text = pth.read_text(encoding="utf-8")
            if "Lib\\site-packages" not in text:
                pth.write_text(text + "\nLib\\site-packages\nimport site\n", encoding="utf-8")
    else:
        dest = runtime / "python" / "Lib" / "site-packages"
        dest.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(archive) as zf:
            zf.extractall(dest)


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
    if comp["kind"] == "python_embed":
        return (runtime / "python.exe").is_file()
    return (runtime / "Lib" / "site-packages").is_dir()


def write_marker(runtime_dir, comp: dict) -> None:
    mp = marker_path(runtime_dir, comp["filename"])
    mp.parent.mkdir(parents=True, exist_ok=True)
    mp.write_text(comp["sha256"] + "\n", encoding="utf-8")
