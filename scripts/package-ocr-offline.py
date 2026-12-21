#!/usr/bin/env python3
"""Build the optional offline bundle for the ocr-rapidocr plugin (#323).

The output directory is a complete <plugin root> (manifest, sidecar, pinned
components, extracted CPython 3.12 embeddable runtime + Windows wheels, model
files and SHA-256 markers) that can be copied idempotently to
`<RSTXT_HOME>/plugins/ocr-rapidocr/` without any network access.

Inputs are pinned by plugins/ocr-rapidocr/components.json. With --cache-dir,
already-downloaded archives are reused after SHA-256 verification; only
missing archives are fetched from the manifest URLs. Hashing, download and
extraction are shared with the plugin's bootstrap.py via ocr_bootstrap_common.
"""
import argparse
import json
import shutil
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
PLUGIN = REPO / "plugins" / "ocr-rapidocr"
sys.path.insert(0, str(PLUGIN))
from ocr_bootstrap_common import extract, fetch, sha256_file, write_marker

SOURCE_FILES = [
    "README.md",
    "manifest.toml",
    "ocr-rapidocr.py",
    "ocr_bootstrap_common.py",
    "bootstrap.py",
    "bootstrap.ps1",
    "bootstrap.sh",
    "components.json",
]
SOURCE_DIRS = ["LICENSES", "resources"]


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
    extract(comp, archive, runtime)
    write_marker(runtime, comp)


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
