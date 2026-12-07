#!/usr/bin/env python3
"""Deterministic profiling corpus generator for #277 (scan-stage telemetry).

Lives in `scripts/` (tooling), never beside its output: the generated tree is
a scan root, so a generator placed inside it would index its own source text.

Produces 500 files, mixed by the same `Category` vocabulary the scanner uses
(text/code/sheet/word/slides/pdf), plus a handful of multi-megabyte text/csv
files to expose long-tail stages. Binary samples are byte-for-byte copies of
the git-tracked deterministic fixtures under `fixtures/corpus/` — that keeps
the corpus extractable without reimplementing OOXML/CFB/PDF writers here.

    python3 scripts/generate-profile-corpus.py                 # 500 files
    python3 scripts/generate-profile-corpus.py --count 500 --out D:\\tmp\\rstxt-profile

Names and mtimes are fixed, so regenerating over the same directory yields
the same file set (existing files with other names are left untouched).
Set the scan root to the output path and run with `RSTXT_PROFILE=1`.
"""

import argparse
import os
import pathlib
import shutil

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "fixtures" / "corpus"
DEFAULT_OUT = (
    pathlib.Path(r"D:\tmp\rstxt-profile")
    if os.name == "nt"
    else pathlib.Path("/tmp/rstxt-profile")
)
FIXED_MTIME = 1577836800  # 2020-01-01T00:00:00Z — no timestamps in the corpus

# source file for each binary category; each is a known-extractable fixture
BINARY_SOURCES = {
    "xlsx": FIXTURES / "office" / "xlsx" / "cjk_rows10.xlsx",
    "xls": FIXTURES / "office" / "xls" / "cjk_small.xls",
    "docx": FIXTURES / "office" / "docx" / "cjk_doc.docx",
    "doc": FIXTURES / "office" / "doc" / "cjk_doc.doc",
    "pptx": FIXTURES / "office" / "pptx" / "cjk_slides.pptx",
    "ppt": FIXTURES / "office" / "ppt" / "cjk_slides.ppt",
    "pdf": FIXTURES / "pdf" / "cjk_predefined.pdf",
}

# 100-slot cycle → 500 files with the counts documented above.
SLOTS = [
    ("txt", 30), ("rs", 20), ("csv", 10), ("xlsx", 5), ("xls", 5),
    ("docx", 5), ("doc", 4), ("pptx", 4), ("ppt", 3), ("pdf", 14),
]


def category_for(i: int) -> str:
    slot = i % 100
    for ext, width in SLOTS:
        if slot < width:
            return ext
        slot -= width
    raise AssertionError("slot table must cover 100")


def text_body(i: int, large: bool) -> str:
    lines = []
    n = 40000 if large else 40
    for j in range(n):
        lines.append(
            f"第{i:04d}行{j:05d} 扫描 关键词 profiling 多线程 索引 line-{i}-{j}\n"
        )
    return "".join(lines)


def code_body(i: int, large: bool) -> str:
    n = 20000 if large else 30
    out = [f"// profiling fixture {i}\n"]
    for j in range(n):
        out.append(
            f"pub fn item_{i}_{j}(input: &str) -> String {{ format!(\"{{}}-{{}}\", input, {j}) }}\n"
        )
    return "".join(out)


def csv_body(i: int, large: bool) -> str:
    n = 30000 if large else 25
    out = ["name,group,value,备注\n"]
    for j in range(n):
        out.append(f"item-{i}-{j},group-{j % 7},{j * 13 % 997},中文行-{j}\n")
    return "".join(out)


def write_text(path: pathlib.Path, body: str) -> None:
    path.write_text(body, encoding="utf-8", newline="\n")
    os.utime(path, (FIXED_MTIME, FIXED_MTIME))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--count", type=int, default=500, help="number of files (default 500)")
    parser.add_argument("--out", type=pathlib.Path, default=DEFAULT_OUT, help="output scan root")
    args = parser.parse_args()
    if args.count < 1:
        parser.error("--count must be positive")

    out = args.out.expanduser()
    out.mkdir(parents=True, exist_ok=True)
    for i in range(args.count):
        ext = category_for(i)
        path = out / f"prof_{i:04d}.{ext}"
        large = (ext == "txt" and i % 30 == 0) or (ext == "csv" and i % 50 == 0)
        if ext in BINARY_SOURCES:
            source = BINARY_SOURCES[ext]
            if not source.is_file():
                parser.error(f"missing deterministic fixture: {source}")
            shutil.copyfile(source, path)
            os.utime(path, (FIXED_MTIME, FIXED_MTIME))
        elif ext == "rs":
            write_text(path, code_body(i, large))
        elif ext == "csv":
            write_text(path, csv_body(i, large))
        else:
            write_text(path, text_body(i, large))

    print(f"wrote {args.count} files to {out}")
    print("scan with: RSTXT_PROFILE=1 <app>  (roots = that path)")


if __name__ == "__main__":
    main()
