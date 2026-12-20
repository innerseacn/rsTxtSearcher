#!/usr/bin/env python3
"""Online component bootstrap for ocr-rapidocr (#323).

Never downloads unless --install --confirm is passed. Components are pinned in
components.json with SHA-256; each verified component leaves a marker under
runtime/.installed/<filename>.sha256. Used by tests/Unix; Windows uses
bootstrap.ps1 with the same manifest and marker layout.
"""
import argparse
import hashlib
import json
import os
import sys
import tempfile
import urllib.request
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))


def load_manifest():
    with open(os.path.join(HERE, "components.json"), encoding="utf-8") as fh:
        return json.load(fh)


def marker_path(comp):
    return os.path.join(HERE, "runtime", ".installed", comp["filename"] + ".sha256")


def marker_matches(comp):
    mp = marker_path(comp)
    if not os.path.isfile(mp):
        return False
    try:
        return open(mp, encoding="utf-8").read().strip() == comp["sha256"]
    except OSError:
        return False


def is_installed(comp):
    if not marker_matches(comp):
        return False
    runtime = os.path.join(HERE, "runtime")
    if comp.get("kind") == "python_embed":
        return os.path.isfile(os.path.join(runtime, "python", "python.exe"))
    return os.path.isdir(os.path.join(runtime, "python", "Lib", "site-packages"))


def missing_components():
    return [c for c in load_manifest()["components"] if not is_installed(c)]


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def extract(comp, archive):
    runtime = os.path.join(HERE, "runtime")
    if comp["kind"] == "python_embed":
        dest = os.path.join(runtime, "python")
        os.makedirs(dest, exist_ok=True)
        with zipfile.ZipFile(archive) as zf:
            zf.extractall(dest)
        pth = os.path.join(dest, "python312._pth")
        if os.path.isfile(pth):
            text = open(pth, encoding="utf-8").read()
            if "Lib\\site-packages" not in text:
                text += "\nLib\\site-packages\nimport site\n"
                open(pth, "w", encoding="utf-8").write(text)
    else:
        dest = os.path.join(runtime, "python", "Lib", "site-packages")
        os.makedirs(dest, exist_ok=True)
        with zipfile.ZipFile(archive) as zf:
            zf.extractall(dest)


def fetch(url, dest):
    with urllib.request.urlopen(url, timeout=120) as resp, open(dest, "wb") as out:
        while True:
            chunk = resp.read(1 << 20)
            if not chunk:
                break
            out.write(chunk)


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
            if got != comp["sha256"]:
                raise RuntimeError("sha256 mismatch for %s: got %s" % (comp["filename"], got))
            extract(comp, tmp)
            mp = marker_path(comp)
            os.makedirs(os.path.dirname(mp), exist_ok=True)
            open(mp, "w", encoding="utf-8").write(comp["sha256"] + "\n")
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
