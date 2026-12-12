#!/usr/bin/env python3
r"""Generate LARGE real xlsx/xls workbooks for the Excel-limit stress harness (#271/#300).

Standard library only. Reuses the byte-stable OOXML / BIFF8 helpers in
scripts/generate-office-fixtures.py instead of duplicating them; the one thing
this script adds is a DIFAT-aware CFB writer, because the fixture writer's
single-FAT container tops out around 7 MiB and the stress samples are 100/200 MiB.

Unlike the sparse zero-filled files used by sheet.rs's boundary test, these
workbooks carry real (deterministic, non-repeating) cell text, so their
extracted character count and peak memory reflect an actual parse. Output is
meant for D:\tmp and is NEVER committed to fixtures/.

Usage:
  python3 scripts/generate-excel-stress.py --kind xlsx --size-mib 100 --out D:\tmp\stress\xlsx100.xlsx
  python3 scripts/generate-excel-stress.py --kind xls  --size-mib 200 --out D:\tmp\stress\xls200.xls
  python3 scripts/generate-excel-stress.py --all --dir D:\tmp\stress

Exit status 0 on success; prints one JSON line per sample.

Shared record contract (#303/#309): the fields path/kind/bytes are owned by
crates/parsers/src/excel_verdict.rs::SampleRecord and are built by _sample_record
below -- do not add a size_mib field here. Rust derives the 50/100/200 MiB tier
from bytes; rows/cells/chars_est are diagnostics and ignored by the runner.
"""

import argparse
import importlib.util
import json
import pathlib
import random
import struct
import sys
import zipfile

HERE = pathlib.Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("office_fixtures", HERE / "generate-office-fixtures.py")
of = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(of)

# Mixed ASCII + CJK: non-repeating text deflates poorly, so file bytes track
# real extracted characters instead of collapsing into a tiny zip.
ALPHABET = (
    "0123456789abcdefABCDEF"
    "测试工作表中文字段数据员工项目部门报告样本查询索引搜索文件记录汇总分析"
    "北京上海广州深圳杭州南京成都武汉西安大连青岛长沙苏州宁波无锡郑州"
)


def cell_text(rng, length):
    return "".join(rng.choices(ALPHABET, k=length))


# ------------------------------------------------------------ shared record
def _sample_record(path, kind, **extra):
    """Build the shared sample record from one place (see SampleRecord in Rust).

    Only path/kind/bytes form the cross-language contract. Rust derives
    size_mib from bytes, so adding a size_mib field here would reintroduce
    exactly the field drift #303 removes.
    """
    kind = str(kind).lower()
    if kind not in ("xlsx", "xls"):
        raise ValueError("kind must be xlsx or xls, got " + repr(kind))
    nbytes = path.stat().st_size
    if nbytes <= 0:
        raise ValueError("empty sample: " + str(path))
    rec = {"path": str(path), "kind": kind, "bytes": nbytes}
    rec.update(extra)
    return rec


# ------------------------------------------------------------------- xlsx
def gen_xlsx(path, target_bytes, cols, cell_chars, seed):
    """Stream a valid .xlsx with inline-string cells until the file hits target.

    Streaming (rather than building a rows list) keeps peak generator memory
    flat; ZIP_DEFLATED makes the on-disk size meaningful for the file gate.
    """
    rng = random.Random(seed)
    overrides = [
        ("/xl/workbook.xml", of.XLSX_CT),
        ("/xl/worksheets/sheet1.xml", of.XLSX_CT),
    ]
    rows = 0
    max_rows = 2_000_000
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=1) as zf:
        zf.writestr("[Content_Types].xml", of.content_types(overrides))
        zf.writestr("_rels/.rels", of.rels([("rId1", "officeDocument", "xl/workbook.xml")]))
        zf.writestr(
            "xl/workbook.xml",
            of.XML_DECL
            + '<workbook xmlns="' + of.S_NS + '" xmlns:r="' + of.R_NS + '">'
            + '<sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>\n',
        )
        zf.writestr(
            "xl/_rels/workbook.xml.rels",
            of.rels([("rId1", "worksheet", "worksheets/sheet1.xml")]),
        )
        info = zipfile.ZipInfo("xl/worksheets/sheet1.xml", date_time=of.ZIP_EPOCH)
        info.compress_type = zipfile.ZIP_DEFLATED
        with zf.open(info, "w") as sheet:
            sheet.write(of.XML_DECL.encode("utf-8"))
            sheet.write(('<worksheet xmlns="' + of.S_NS + '"><sheetData>').encode("utf-8"))
            batch = []
            while True:
                batch.clear()
                for _ in range(512):
                    rows += 1
                    cells = []
                    for c in range(cols):
                        ref = of.col_letter(c) + str(rows)
                        text = of.esc(cell_text(rng, cell_chars))
                        cells.append(
                            '<c r="' + ref + '" t="inlineStr"><is><t xml:space="preserve">'
                            + text + '</t></is></c>'
                        )
                    batch.append('<row r="' + str(rows) + '">' + "".join(cells) + "</row>")
                sheet.write("".join(batch).encode("utf-8"))
                zf.fp.flush()
                if zf.fp.tell() >= target_bytes:
                    break
                if rows >= max_rows:
                    raise RuntimeError("xlsx row cap reached before target size")
            sheet.write("</sheetData></worksheet>\n".encode("utf-8"))
    return _sample_record(
        path, "xlsx",
        rows=rows, cells=rows * cols, chars_est=rows * cols * cell_chars,
    )


# -------------------------------------------------------------------- xls
# CFB v3 with DIFAT sectors: the fixture writer's write_cfb asserts
# fat_sectors <= 109, which caps a single-FAT container near 7 MiB. A 100/200 MiB
# xls needs a DIFAT chain, so this is a superset of that writer.
FATSECT = 0xFFFFFFFD
DIFSECT = 0xFFFFFFFC
ENDOFCHAIN = 0xFFFFFFFE
FREESECT = 0xFFFFFFFF
ENTRIES_PER_FAT = of.CFB_ENTRIES_PER_FAT_SECTOR       # 128
DIFAT_PER_SECTOR = (of.CFB_SECTOR - 4) // 4          # 127
HEADER_DIFAT = 109


def write_cfb_large(path, streams):
    sector = of.CFB_SECTOR
    payloads = []
    for name, data in streams:
        if len(data) < 4096:
            raise ValueError(name + ": stream below mini-stream cutoff")
        payloads.append((name, bytes(data)))

    data_sectors = sum(-(-len(p) // sector) for _n, p in payloads)
    dir_sectors = max(1, -(-(1 + len(payloads)) // 4))
    fat_sectors, difat_sectors = 1, 0
    while True:
        total = fat_sectors + difat_sectors + dir_sectors + data_sectors
        need_fat = -(-total // ENTRIES_PER_FAT)
        need_difat = max(0, -(-(need_fat - HEADER_DIFAT) // DIFAT_PER_SECTOR))
        if (need_fat, need_difat) == (fat_sectors, difat_sectors):
            break
        fat_sectors, difat_sectors = need_fat, need_difat

    difat_start = fat_sectors
    dir_start = fat_sectors + difat_sectors
    data_start = dir_start + dir_sectors

    fat = [FREESECT] * (fat_sectors * ENTRIES_PER_FAT)
    for i in range(fat_sectors):
        fat[i] = FATSECT
    for i in range(difat_sectors):
        fat[difat_start + i] = DIFSECT
    for i in range(dir_sectors):
        fat[dir_start + i] = ENDOFCHAIN if i == dir_sectors - 1 else dir_start + i + 1

    starts, size_of = {}, {}
    offset = 0
    for name, payload in payloads:
        count = -(-len(payload) // sector)
        starts[name] = data_start + offset
        size_of[name] = len(payload)
        for i in range(count):
            sec = data_start + offset + i
            fat[sec] = ENDOFCHAIN if i == count - 1 else sec + 1
        offset += count

    head = list(range(fat_sectors))[:HEADER_DIFAT]
    rest = list(range(fat_sectors))[HEADER_DIFAT:]
    difat_sectors_bytes = []
    for i in range(difat_sectors):
        chunk = rest[i * DIFAT_PER_SECTOR:(i + 1) * DIFAT_PER_SECTOR]
        nxt = difat_start + i + 1 if i + 1 < difat_sectors else ENDOFCHAIN
        difat_sectors_bytes.append(
            chunk + [FREESECT] * (DIFAT_PER_SECTOR - len(chunk)) + [nxt]
        )

    names = sorted((n for n, _p in payloads), key=lambda n: (len(n), n.upper()))
    directory = of._cfb_dir_entry(
        "Root Entry", 5, ENDOFCHAIN, 0, child=1 if names else of.CFB_NOSTREAM
    )
    for i, name in enumerate(names, start=1):
        directory += of._cfb_dir_entry(
            name, 2, starts[name], size_of[name],
            right=(i + 1) if i < len(names) else of.CFB_NOSTREAM,
        )
    directory += b"\x00" * (dir_sectors * sector - len(directory))

    header = bytearray(sector)
    header[0:8] = of.CFB_SIG
    struct.pack_into("<HHHHH", header, 24, 0x003E, 0x0003, 0xFFFE, 9, 6)
    struct.pack_into("<I", header, 40, 0)
    struct.pack_into("<I", header, 44, fat_sectors)
    struct.pack_into("<I", header, 48, dir_start)
    struct.pack_into("<I", header, 52, 0)
    struct.pack_into("<I", header, 56, 4096)
    struct.pack_into("<I", header, 60, ENDOFCHAIN)
    struct.pack_into("<I", header, 64, 0)
    struct.pack_into("<I", header, 68, difat_start if difat_sectors else ENDOFCHAIN)
    struct.pack_into("<I", header, 72, difat_sectors)
    for i, value in enumerate(head + [FREESECT] * (HEADER_DIFAT - len(head))):
        struct.pack_into("<I", header, 76 + i * 4, value)

    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("wb") as fh:
        fh.write(header)
        fh.write(b"".join(struct.pack("<I", e) for e in fat))
        for chunk in difat_sectors_bytes:
            fh.write(b"".join(struct.pack("<I", e) for e in chunk))
        fh.write(directory)
        for _name, payload in payloads:
            fh.write(payload + b"\x00" * (-len(payload) % sector))


def gen_xls(path, target_bytes, cols, seed):
    """BIFF8 workbook: 65536 rows x cols LABEL cells, sized near target.

    One 256-row calibration pass measures per-row overhead, then cell_chars is
    solved so the stream lands close to target bytes (CFB/FAT overhead is a few
    percent). LABEL payload is UTF-16LE, hence the factor of 2 below.
    """
    nrows = 65536  # BIFF8 physical row ceiling

    def stream(n, cell_chars):
        rng = random.Random(seed)
        out = bytearray()
        out += of.bof(of.BOF_WORKSHEET)
        out += of.rec(of.REC_DIMENSIONS, struct.pack("<IIHHH", 0, n + 1, 0, cols, 0))
        for i in range(n):
            out += of.row_record(i)
            for c in range(cols):
                out += of.label_record(i, c, cell_text(rng, cell_chars))
        out += of.rec(of.REC_EOF, b"")
        return bytes(out)

    overhead = len(stream(256, 1)) / 256
    cell_chars = int((target_bytes / nrows - overhead) / (cols * 2))
    cell_chars = max(1, min(cell_chars, 4000))  # BIFF8 record cap is 8224 bytes
    sheet = stream(nrows, cell_chars)
    globals_stream, _sheet_at = of.workbook_stream("Sheet1")
    write_cfb_large(path, [("Workbook", globals_stream + sheet)])
    return _sample_record(
        path, "xls",
        rows=nrows, cells=nrows * cols, chars_est=nrows * cols * cell_chars,
    )


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--kind", choices=["xlsx", "xls"])
    ap.add_argument("--size-mib", type=int, choices=[50, 100, 200])
    ap.add_argument("--out", help="output file (required with --kind)")
    ap.add_argument("--all", action="store_true", help="generate 100/200 MiB for both kinds")
    ap.add_argument("--dir", help="output dir for --all")
    ap.add_argument("--cols", type=int, default=4, help="columns per row (default 4)")
    ap.add_argument("--seed", type=int, default=271, help="deterministic content seed")
    args = ap.parse_args(argv)

    jobs = []
    if args.all:
        if not args.dir:
            ap.error("--all requires --dir")
        root = pathlib.Path(args.dir)
        for kind in ("xlsx", "xls"):
            for mib in (50, 100, 200):
                jobs.append((kind, mib, root / (kind + str(mib) + "." + kind)))
    else:
        if not args.kind or not args.size_mib or not args.out:
            ap.error("--kind, --size-mib and --out are required without --all")
        jobs.append((args.kind, args.size_mib, pathlib.Path(args.out)))

    for kind, mib, out in jobs:
        target = mib * 1024 * 1024
        summary = gen_xlsx(out, target, args.cols, 120, args.seed) if kind == "xlsx" \
            else gen_xls(out, target, args.cols, args.seed)
        print(json.dumps(summary, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
