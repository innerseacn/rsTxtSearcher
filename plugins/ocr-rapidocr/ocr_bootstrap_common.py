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


def _safe_tar_member(member: tarfile.TarInfo, dest: Path) -> None:
    """Reject traversal/absolute/drive/backslash paths and unsafe member types.
    Explicit validation works on Python 3.9+ (no `filter=` dependency)."""
    name = member.name
    if not name or name.startswith(("/", "\\")) or "\\" in name:
        raise ValueError("unsafe tar member path: %r" % name)
    parts = Path(name).parts
    if any(part in ("..", "") for part in parts) or ":" in parts[0]:
        raise ValueError("unsafe tar member path: %r" % name)
    if member.isfile() or member.isdir():
        return
    # python-build-standalone ships relative symlinks (e.g. bin/python3).
    # Allow only in-tree relative symlinks; reject links, devices and FIFOs.
    if member.issym():
        target = member.linkname
        if not target or target.startswith(("/", "\\")) or "\\" in target:
            raise ValueError("unsafe tar symlink target: %r -> %r" % (name, target))
        tparts = Path(target).parts
        if any(part in ("..", "") for part in tparts) or ":" in tparts[0]:
            raise ValueError("unsafe tar symlink target: %r -> %r" % (name, target))
        resolved = (dest / Path(name).parent / target).resolve()
        if not resolved.is_relative_to(dest.resolve()):
            raise ValueError("unsafe tar symlink target: %r -> %r" % (name, target))
        return
    raise ValueError("unsupported tar member type: %r" % name)


def _extract_tar(archive, dest: Path, strip_python_prefix: bool, on_progress=None) -> None:
    with tarfile.open(archive, "r:gz") as tf:
        selected = []
        for member in tf.getmembers():
            _safe_tar_member(member, dest)
            parts = Path(member.name).parts
            if strip_python_prefix:
                # python-build-standalone tarball: strip "python/" (some
                # releases nest the install tree under "python/install/").
                if not parts or parts[0] != "python":
                    continue
                rest = parts[1:]
                if rest and rest[0] == "install":
                    rest = rest[1:]
                if not rest:
                    continue
                member.name = str(Path(*rest))
            selected.append(member)
        total = sum(m.size for m in selected if m.isfile())
        done = 0
        for member in selected:
            if member.issym():
                out = dest / Path(member.name)
                out.parent.mkdir(parents=True, exist_ok=True)
                if out.is_symlink() or out.exists():
                    out.unlink()
                os.symlink(member.linkname, out)
            else:
                tf.extract(member, dest)
            if member.isfile():
                done += member.size
                if on_progress is not None:
                    on_progress(done, total)


def _extract_zip(archive, dest: Path, on_progress=None) -> None:
    with zipfile.ZipFile(archive) as zf:
        infos = zf.infolist()
        total = sum(info.file_size for info in infos)
        done = 0
        for info in infos:
            zf.extract(info, dest)
            done += info.file_size
            if on_progress is not None:
                on_progress(done, total)


def extract(comp: dict, archive, runtime_dir, on_progress=None) -> None:
    """Extract one pinned archive into <runtime_dir>/python*."""
    runtime = Path(runtime_dir)
    _, site_packages = runtime_paths()
    if comp["kind"] == "python_embed":
        dest = runtime / "python"
        dest.mkdir(parents=True, exist_ok=True)
        if sys.platform == "win32":
            _extract_zip(archive, dest, on_progress)
            pth = dest / "python312._pth"
            if pth.is_file():
                text = pth.read_text(encoding="utf-8")
                if "Lib\\site-packages" not in text:
                    pth.write_text(text + "\nLib\\site-packages\nimport site\n", encoding="utf-8")
            return
        lower = str(archive).lower()
        if lower.endswith((".tar.gz", ".tgz")):
            _extract_tar(archive, dest, strip_python_prefix=True, on_progress=on_progress)
        elif lower.endswith((".zip", ".whl")):
            _extract_zip(archive, dest, on_progress)
        else:
            raise ValueError("unsupported python_embed archive: %s" % archive)
    else:
        dest = runtime / "python" / site_packages
        dest.mkdir(parents=True, exist_ok=True)
        lower = str(archive).lower()
        if sys.platform != "win32" and lower.endswith((".tar.gz", ".tgz")):
            _extract_tar(archive, dest, strip_python_prefix=False, on_progress=on_progress)
        else:
            _extract_zip(archive, dest, on_progress)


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
