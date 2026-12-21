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
    component_installed,
    extract,
    fetch,
    sha256_file,
    write_marker,
)

HERE = os.path.dirname(os.path.abspath(__file__))
RUNTIME = os.path.join(HERE, "runtime")


def load_manifest():
    with open(os.path.join(HERE, "components.json"), encoding="utf-8") as fh:
        return json.load(fh)


def is_installed(comp):
    return component_installed(RUNTIME, comp)


def missing_components():
    return [c for c in load_manifest()["components"] if not is_installed(c)]


def install(confirm):
    if not confirm:
        raise RuntimeError("download requires explicit confirmation (--confirm)")
    todo = missing_components()
    for comp in todo:
        fd, tmp = tempfile.mkstemp(prefix="ocr-rapidocr-")
        os.close(fd)
        try:
            fetch(comp["url"], tmp)
            got = sha256_file(tmp)
            if got.lower() != comp["sha256"].lower():
                raise RuntimeError("sha256 mismatch for %s: got %s" % (comp["filename"], got))
            extract(comp, tmp, RUNTIME)
            write_marker(RUNTIME, comp)
        finally:
            if os.path.exists(tmp):
                os.remove(tmp)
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
