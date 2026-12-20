#!/usr/bin/env python3
"""Build the optional offline bundle for the ocr-rapidocr plugin (#323).

The output directory is a complete <plugin root> (manifest, sidecar, pinned
components, extracted CPython 3.12 embeddable runtime + Windows wheels, model
files and SHA-256 markers) that can be copied idempotently to
`<RSTXT_HOME>/plugins/ocr-rapidocr/` without any network access.

Inputs are pinned by plugins/ocr-rapidocr/components.json. With --cache-dir,
already-downloaded archives are reused after SHA-256 verification; only
missing archives are fetched from the manifest URLs.
"""
import argparse
import hashlib
import json
import os
import shutil
import sys
import urllib.request
import zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
PLUGIN = REPO / "plugins" / "ocr-rapidocr"
SOURCE_FILES = [
    "README.md",
    "manifest.toml",
    "ocr-rapidocr.py",
    "bootstrap.py",
    "bootstrap.ps1",
    "bootstrap.sh",
    "components.json",
]
SOURCE_DIRS = ["LICENSES", "resources"]


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def fetch(url: str, dest: Path) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + ".part")
    with urllib.request.urlopen(url, timeout=120) as resp, open(tmp, "wb") as out:
        while True:
            chunk = resp.read(1 << 20)
            if not chunk:
                break
            out.write(chunk)
    os.replace(tmp, dest)


def get_component(comp: dict, cache_dir: Path) -> Path:
    path = cache_dir / comp["filename"]
    if not path.is_file():
        print(f"download {comp['filename']} <- {comp['url']}", file=sys.stderr)
        fetch(comp["url"], path)
    got = sha256_file(path)
    if got.lower() != comp["sha256"].lower():
        raise RuntimeError(
            f"sha256 mismatch for {comp['filename']}: expected {comp['sha256']}, got {got}"
        )
    return path


def extract_component(out: Path, comp: dict, archive: Path) -> None:
    runtime = out / "runtime"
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
    markers = runtime / ".installed"
    markers.mkdir(parents=True, exist_ok=True)
    (markers / (comp["filename"] + ".sha256")).write_text(comp["sha256"] + "\n", encoding="utf-8")


def copy_sources(out: Path) -> None:
    for name in SOURCE_FILES:
        src = PLUGIN / name
        if src.is_file():
            shutil.copy2(src, out / name)
    for name in SOURCE_DIRS:
        src = PLUGIN / name
        if src.is_dir():
            dest = out / name
            if dest.exists():
                shutil.rmtree(dest)
            shutil.copytree(src, dest)
    sidecar = out / "ocr-rapidocr.py"
    if sidecar.is_file():
        try:
            sidecar.chmod(0o755)
        except OSError:
            pass


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True, help="output plugin directory")
    ap.add_argument(
        "--cache-dir",
        default=str(Path.home() / ".cache" / "rstxt-ocr-components"),
        help="verified archive cache (reused without network)",
    )
    ap.add_argument("--force", action="store_true", help="replace an existing output dir")
    args = ap.parse_args()

    out = Path(args.out).resolve()
    cache = Path(args.cache_dir).resolve()
    if out.exists():
        if not args.force:
            print(f"output exists: {out} (pass --force to rebuild)", file=sys.stderr)
            return 2
        shutil.rmtree(out)
    out.mkdir(parents=True)
    cache.mkdir(parents=True, exist_ok=True)

    manifest = json.loads((PLUGIN / "components.json").read_text(encoding="utf-8"))
    copy_sources(out)
    total = 0
    for comp in manifest["components"]:
        archive = get_component(comp, cache)
        extract_component(out, comp, archive)
        total += comp["size"]
    print(
        json.dumps(
            {
                "ok": True,
                "out": str(out),
                "components": len(manifest["components"]),
                "archive_bytes": total,
            },
            ensure_ascii=False,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
