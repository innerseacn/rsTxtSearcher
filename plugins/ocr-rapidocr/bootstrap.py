#!/usr/bin/env python3
"""Online component bootstrap for ocr-rapidocr (#323).

Never downloads unless --install --confirm is passed. Components are pinned in
components.json with SHA-256; each verified component leaves a marker under
runtime/.installed/<filename>.sha256. Used by tests/Unix; Windows uses
bootstrap.ps1 with the same manifest and marker layout. Hashing, download and
extraction are shared with scripts/package-ocr-offline.py via
ocr_bootstrap_common.py.
"""
import argparse
import json
import os
import sys
import tempfile

from ocr_bootstrap_common import (
    components_filename,
    component_installed,
    extract,
    fetch,
    progress_percent,
    sha256_file,
    write_marker,
)

# Progress lines and the final report embed Chinese text with ensure_ascii=False;
# lock stdout to UTF-8 so a non-UTF-8 locale cannot turn a network/hash error
# into a UnicodeEncodeError that hides the real failure.
if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")

HERE = os.path.dirname(os.path.abspath(__file__))
RUNTIME = os.path.join(HERE, "runtime")
PROGRESS_PREFIX = "RSTXT_PROGRESS "


def load_manifest():
    with open(os.path.join(HERE, components_filename()), encoding="utf-8") as fh:
        return json.load(fh)


def is_installed(comp):
    return component_installed(RUNTIME, comp)


def missing_components():
    return [c for c in load_manifest()["components"] if not is_installed(c)]


def emit_progress(phase, index, total, comp, bytes_, total_bytes, message):
    """One machine-readable progress line, before the final JSON report."""
    payload = {
        "phase": phase,
        "index": index,
        "total": total,
        "component": comp["filename"] if comp else "",
        "bytes": int(bytes_),
        "total_bytes": int(total_bytes),
        "percent": progress_percent(index, total, phase, bytes_, total_bytes),
        "message": message,
    }
    print(PROGRESS_PREFIX + json.dumps(payload, ensure_ascii=False), flush=True)


def install(confirm):
    if not confirm:
        raise RuntimeError("download requires explicit confirmation (--confirm)")
    components = load_manifest()["components"]
    total = len(components)
    todo = [c for c in components if not is_installed(c)]
    completed = total - len(todo)
    index = completed
    comp = None
    try:
        for step, comp in enumerate(todo, 1):
            index = completed + step
            size = int(comp.get("size") or 0)
            filename = comp["filename"]
            emit_progress("download", index, total, comp, 0, size, "下载 " + filename)
            fd, tmp = tempfile.mkstemp(prefix="ocr-rapidocr-")
            os.close(fd)
            try:
                def on_download(done, remote_size, i=index, c=comp, s=size, name=filename):
                    tb = remote_size or s
                    emit_progress("download", i, total, c, min(done, tb) if tb else done, tb,
                                  "下载 " + name)

                fetch(comp["url"], tmp, on_progress=on_download)
                emit_progress("verify", index, total, comp, 0, size, "SHA-256 校验 " + filename)

                def on_verify(done, file_size, i=index, c=comp, s=size, name=filename):
                    tb = file_size or s
                    emit_progress("verify", i, total, c, done, tb, "SHA-256 校验 " + name)

                got = sha256_file(tmp, on_progress=on_verify)
                if got.lower() != comp["sha256"].lower():
                    raise RuntimeError("sha256 mismatch for %s: got %s" % (filename, got))
                emit_progress("verify", index, total, comp, size, size,
                              "SHA-256 校验 " + filename)
                emit_progress("extract", index, total, comp, 0, size, "解压 " + filename)

                def on_extract(done, _uncompressed, i=index, c=comp, s=size, name=filename):
                    emit_progress("extract", i, total, c, min(done, s) if s else done, s,
                                  "解压 " + name)

                extract(comp, tmp, RUNTIME, on_progress=on_extract)
                emit_progress("extract", index, total, comp, size, size, "解压 " + filename)
                emit_progress("mark", index, total, comp, size, size, "写安装标记 " + filename)
                write_marker(RUNTIME, comp)
            finally:
                if os.path.exists(tmp):
                    os.remove(tmp)
        emit_progress("done", total, total, None, 0, 0,
                      "已完成 %d/%d 项" % (total, total))
    except Exception as exc:  # noqa: BLE001
        emit_progress("error", index, total, comp, 0,
                      int(comp.get("size") or 0) if comp else 0,
                      "失败：" + str(exc))
        raise
    still = missing_components()
    return {"ok": not still, "installed": len(todo), "missing": [c["filename"] for c in still]}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--install", action="store_true")
    ap.add_argument("--confirm", action="store_true")
    args = ap.parse_args()
    if args.check:
        missing = [c["filename"] for c in missing_components()]
        print(json.dumps({"installed": not missing, "missing": missing}, ensure_ascii=False))
        return 0
    if args.install:
        try:
            print(json.dumps(install(args.confirm), ensure_ascii=False))
            return 0
        except Exception as exc:  # noqa: BLE001
            print(json.dumps({"ok": False, "error": str(exc)}, ensure_ascii=False))
            return 1
    ap.print_help()
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
