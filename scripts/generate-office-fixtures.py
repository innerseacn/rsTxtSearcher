#!/usr/bin/env python3
"""Deterministic Office fixture generator for rsTxtSearcher (issue #45, #26 E5, #97).

Lives in `scripts/` (tooling) rather than beside its output, for the same reason
as `scripts/generate-pdf-fixtures.py`: `fixtures/corpus/` is scan-root *data*, so
a generator sitting there would be indexed along with its own fixtures and would
pollute a search of them.

Everything emitted is byte-stable: zip members carry a fixed 1980-01-01 timestamp,
fixed order and fixed attributes; BIFF8 records are fixed-width and position-only;
nothing is derived from the clock, the host locale, `PYTHONHASHSEED` or iteration
order.  Re-running with the same arguments reproduces identical bytes, so a `git
diff` on the corpus only ever shows a deliberate content change.

Usage:

    python3 scripts/generate-office-fixtures.py                      # committed corpus
    python3 scripts/generate-office-fixtures.py --out /tmp/regen      # for diffing
    python3 scripts/generate-office-fixtures.py --rows 1000000 \
            --out /tmp/big.xlsx                                       # runtime, not in git
    python3 scripts/generate-office-fixtures.py --oversize docx --out /tmp/huge.docx
    python3 scripts/generate-office-fixtures.py --verify              # ground-truth gate

Standard library only: the generator must run on a CI box that has nothing but
python3.  (`openpyxl` / `xlrd` were used once, offline, to cross-check the
writers — they are deliberately *not* dependencies of this file.)

Corpus layout (committed, small):

    fixtures/corpus/office/docx/cjk_doc.docx        + cjk_doc.txt (textutil ground truth)
    fixtures/corpus/office/docx/truncated.docx       Parse-failure sample
    fixtures/corpus/office/docx/garbage.docx         wrong-magic sample
    fixtures/corpus/office/docx/liar_doc.docx       CFB .doc bytes behind a .docx name (#150)
    fixtures/corpus/office/doc/cjk_doc.doc          + cjk_doc.txt (textutil ground truth)
    fixtures/corpus/office/doc/liar_docx.doc         OOXML bytes behind a .doc name (#127)
    fixtures/corpus/office/doc/cjk.wps              byte twin of cjk_doc.doc (#128 alias)
    fixtures/corpus/office/doc/encrypted.doc         Encrypted sample (fEncrypted, #129)
    fixtures/corpus/office/doc/legacy.doc            Unsupported sample (Word 6/95)
    fixtures/corpus/office/doc/garbage.doc           wrong-magic sample (Parse)
    fixtures/corpus/office/pptx/cjk_slides.pptx      + cjk_slides.contains.txt
    fixtures/corpus/office/pptx/liar_ppt.pptx        CFB .ppt bytes behind a .pptx name (#150)
    fixtures/corpus/office/ppt/cjk_slides.ppt        + cjk_slides.contains.txt
    fixtures/corpus/office/ppt/liar_pptx.ppt         OOXML .pptx bytes behind a .ppt name (#150)
    fixtures/corpus/office/ppt/encrypted.ppt         Encrypted sample (EncryptedSummary, #129)
    fixtures/corpus/office/ppt/garbage.ppt           wrong-magic sample (Parse)
    fixtures/corpus/office/xlsx/cjk_rows10.xlsx      + cjk_rows10.contains.txt
    fixtures/corpus/office/xlsx/encrypted.xlsx       CFB MS-OFFCRYPTO pair, no Workbook (#129)
    fixtures/corpus/office/xls/rows_65536.xls        + rows_65536.anchors.txt
    fixtures/corpus/office/xls/liar_xls.xlsx         CFB/BIFF8 bytes behind a .xlsx name (#127)
    fixtures/corpus/office/xls/encrypted.xls         BIFF8 globals opening with FILEPASS (#129)
    fixtures/corpus/office/xls/cjk_small.xls         small BIFF8 sample
    fixtures/corpus/office/xls/cjk.et                byte twin of cjk_small.xls (#128 alias)
    fixtures/corpus/office/manifest.json             sizes + sha256 of all of the above

Ground truth follows #26 Q6: docx and doc are compared character-by-character against
macOS `textutil -convert txt` output (committed next to the fixture); xlsx/xls
and pptx/ppt carry hand-written `contains` annotations (one expected substring per
row / per slide / per text atom, in order).
"""

import argparse
import hashlib
import json
import pathlib
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile
import xml.etree.ElementTree as ET

REPO = pathlib.Path(__file__).resolve().parent.parent
CORPUS = REPO / "fixtures" / "corpus" / "office"

# Fixed zip member timestamp: the DOS epoch. Anything clock-derived would make
# the corpus churn on every regeneration.
ZIP_EPOCH = (1980, 1, 1, 0, 0, 0)

# Documented ceilings from #26 Q3 (three-gate, fail-don't-truncate). Used only to
# size the adversarial samples; the product gates live in rstxt-parsers.
DOCX_PPTX_MAX_BYTES = 64 * 1024 * 1024
XLSX_XLS_MAX_BYTES = 128 * 1024 * 1024
SLOW_PARAGRAPH = "本段落用于构造一个解析耗时较长的合法文档样本。"

# ---------------------------------------------------------------- docx content

DOCX_TITLE = "rsTxtSearcher 办公室文档对拍样本"
DOCX_PARAS = [
    "第一段：本文件用于验证 docx 抽取的字符级正确性。",
    "第二段：中文分词由 jieba-rs 承担，模糊检索使用 Tantivy 的 cjk 分词器。",
    "第三段：若抽取结果与 textutil 基准不一致，测试必须失败。",
]

# ---------------------------------------------------------------- pptx content

PPT_SLIDES = [
    ("会议纪要", "讨论办公室文档抽取方案"),
    ("风险登记", "百万行表格可能占用较多内存"),
    ("下一步", "实现行级布尔验证引擎"),
]

# --------------------------------------------------------------- xlsx content

XLSX_SHEET = "员工"
XLSX_HEADER = ["编号", "姓名", "部门", "备注"]
XLSX_ROWS = [
    ["张伟", "工程部", "负责索引分片"],
    ["李娜", "检索组", "负责行级布尔"],
    ["王芳", "法务部", "合同归档"],
    ["刘洋", "财务部", "季度报表"],
    ["陈静", "人事部", "员工名册"],
    ["杨帆", "运维部", "监控看板"],
    ["赵磊", "市场部", "渠道数据"],
    ["周敏", "设计部", "图标规范"],
    ["吴涛", "测试部", "回归用例"],
    ["郑洁", "行政部", "会议室预约"],
]

# --------------------------------------------------------------- xls  content

# BIFF8's physical ceiling. Covering it needs a real sample; 65536 rows of a
# synthetic workbook is the only way to get one without shipping a third-party
# file (licence + provenance problems).
XLS_ROWS = 65_536
XLS_ANCHORS = {
    1: "行首锚点",
    2: "次行锚点",
    32_768: "中段锚点",
    XLS_ROWS: "行尾锚点",
}

# Small BIFF8 workbook shared by the two alias/lying samples below: 200 rows
# clears `write_cfb`'s whole-sector assertion with margin, carries the early CJK
# anchors, and stays a few KiB in git. `xls/liar_xls.xlsx` is these bytes behind
# a `.xlsx` name (#127); `xls/cjk.et` mirrors them behind a `.et` name (#128).
SMALL_XLS_ROWS = 200

# ---------------------------------------------------------------- doc content

# Word 97-2003 binary sample. Two pieces on purpose: the fCompressed/CP1252
# branch and the UTF-16LE branch must both appear inside the same document.
DOC_TEXT = (
    "rsTxtSearcher 的 .doc 抽取对拍样本\r"
    "第一段：本文件用于验证 Word 97 二进制格式的字符级正确性。\r"
    "第二段：办公室文档的 piece table 两个 fCompressed 分支都要覆盖。"
)
DOC_COMPRESSED = "compressed piece: café — “quoted” · 42%"

# ---------------------------------------------------------------- ppt content

# The three record types that carry text in a PowerPoint 97-2003 stream.
REC_PPT_TEXT_CHARS = 0x0FA0  # TextCharsAtom, UTF-16LE
REC_PPT_TEXT_BYTES = 0x0FA8  # TextBytesAtom, ANSI (read as CP1252)
REC_PPT_CSTRING = 0x0FBA  # CString, counted UTF-16LE
PPT_TITLE = "会议纪要"
PPT_BODY = "budget: café — “slide” · 42%"
PPT_SECOND = "第二页：季度目标与预算复核"
PPT_NOTE = "备注 CString 文本"

# ------------------------------------------------------------------- xml help


def esc(text):
    """XML-escape for text content / attribute values."""
    return (
        text.replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
        .replace('"', "&quot;")
    )


def col_letter(index):
    """0 -> A, 25 -> Z, 26 -> AA."""
    name = ""
    index += 1
    while index:
        index, rem = divmod(index - 1, 26)
        name = chr(ord("A") + rem) + name
    return name


XML_DECL = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'


def content_types(overrides):
    parts = [
        XML_DECL,
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">',
        '<Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/>',
        '<Default Extension="xml" ContentType="application/xml"/>',
    ]
    for part, ctype in overrides:
        parts.append(f'<Override PartName="{part}" ContentType="{ctype}"/>')
    parts.append("</Types>\n")
    return "".join(parts)


RELS_ROOT = (
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
)
R_NS = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"


def rels(entries):
    """entries: list of (id, type_suffix, target)."""
    parts = [XML_DECL, RELS_ROOT]
    for rid, kind, target in entries:
        parts.append(
            f'<Relationship Id="{rid}" Type="{R_NS}/{kind}" Target="{target}"/>'
        )
    parts.append("</Relationships>\n")
    return "".join(parts)


# ------------------------------------------------------------------ zip writer


def zip_info(name):
    zi = zipfile.ZipInfo(name, date_time=ZIP_EPOCH)
    zi.compress_type = zipfile.ZIP_DEFLATED
    zi.create_system = 0  # always report "MS-DOS", never the host OS
    zi.external_attr = 0o600 << 16
    return zi


def write_zip(path, parts):
    """parts: list of (name, text_or_bytes) — written in exactly this order."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w") as zf:
        for name, body in parts:
            zf.writestr(zip_info(name), body)


# ----------------------------------------------------------------- docx writer

DOCX_CT = (
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"
)
W_NS = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"


def docx_paragraph(text):
    return (
        "<w:p><w:pPr/>"
        '<w:r><w:rPr><w:rFonts w:eastAsia="宋体"/></w:rPr>'
        f"<w:t xml:space=\"preserve\">{esc(text)}</w:t></w:r>"
        "</w:p>"
    )


def docx_document_xml(paragraphs):
    return (
        XML_DECL
        + f'<w:document xmlns:w="{W_NS}"><w:body>'
        + "".join(docx_paragraph(p) for p in paragraphs)
        + '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>'
        + "</w:body></w:document>\n"
    )


def docx_parts(paragraphs):
    """The four parts a word processor needs to read this file."""
    return [
        ("[Content_Types].xml", content_types([("/word/document.xml", DOCX_CT)])),
        ("_rels/.rels", rels([("rId1", "officeDocument", "word/document.xml")])),
        ("word/document.xml", docx_document_xml(paragraphs)),
        ("word/_rels/document.xml.rels", XML_DECL + RELS_ROOT + "</Relationships>\n"),
    ]


def build_docx(path):
    write_zip(path, docx_parts([DOCX_TITLE] + DOCX_PARAS))


# ----------------------------------------------------------------- pptx writer

P_NS = "http://schemas.openxmlformats.org/presentationml/2006/main"
A_NS = "http://schemas.openxmlformats.org/drawingml/2006/main"
PPT_CT = "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"
SLIDE_CT = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml"


def slide_xml(texts):
    shapes = []
    for i, text in enumerate(texts, start=1):
        shapes.append(
            "<p:sp>"
            f'<p:nvSpPr><p:cNvPr id="{i + 1}" name="Text {i}"/>'
            "<p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr>"
            '<p:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr>'
            f'<p:txBody><a:bodyPr/><a:p><a:r><a:rPr lang="zh-CN"/>'
            f"<a:t>{esc(text)}</a:t></a:r></a:p></p:txBody>"
            "</p:sp>"
        )
    return (
        XML_DECL
        + f'<p:sld xmlns:a="{A_NS}" xmlns:p="{P_NS}">'
        + "<p:cSld><p:spTree>"
        + '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
        + '<p:grpSpPr/>'
        + "".join(shapes)
        + "</p:spTree></p:cSld><p:clrMapOvr><a:overrideClrMapping/></p:clrMapOvr></p:sld>\n"
    )


def build_pptx(path, slides=PPT_SLIDES):
    overrides = [("/ppt/presentation.xml", PPT_CT)]
    overrides += [
        (f"/ppt/slides/slide{i + 1}.xml", SLIDE_CT) for i in range(len(slides))
    ]
    parts = [("[Content_Types].xml", content_types(overrides))]
    parts.append(("_rels/.rels", rels([("rId1", "officeDocument", "ppt/presentation.xml")])))

    sld_ids = "".join(
        f'<p:sldId id="{256 + i}" r:id="rId{i + 1}"/>' for i in range(len(slides))
    )
    parts.append(
        (
            "ppt/presentation.xml",
            XML_DECL
            + f'<p:presentation xmlns:a="{A_NS}" xmlns:p="{P_NS}" '
            + f'xmlns:r="{R_NS}">'
            + f"<p:sldIdLst>{sld_ids}</p:sldIdLst>"
            + "<p:sldSz cx=\"9144000\" cy=\"6858000\"/>"
            + "<p:notesSz cx=\"6858000\" cy=\"9144000\"/>"
            + "</p:presentation>\n",
        )
    )
    slide_rels = [
        (f"rId{i + 1}", "slide", f"slides/slide{i + 1}.xml") for i in range(len(slides))
    ]
    parts.append(("ppt/_rels/presentation.xml.rels", rels(slide_rels)))
    for i, texts in enumerate(slides):
        parts.append((f"ppt/slides/slide{i + 1}.xml", slide_xml(texts)))
        parts.append(
            (
                f"ppt/slides/_rels/slide{i + 1}.xml.rels",
                XML_DECL + RELS_ROOT + "</Relationships>\n",
            )
        )
    write_zip(path, parts)


# ----------------------------------------------------------------- xlsx writer

XLSX_CT = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"
SHARED_STRINGS_CT = (
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"
)
S_NS = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"

# Small workbooks use a shared-string table (what real writers emit, and what the
# extractor's SST branch has to handle); generated megabyte-scale ones switch to
# inline strings so the fixture generator stays streaming-friendly.
SST_LIMIT_ROWS = 10_000


def shared_strings_xml(strings):
    items = "".join(f"<si><t xml:space=\"preserve\">{esc(s)}</t></si>" for s in strings)
    return (
        XML_DECL
        + f'<sst xmlns="{S_NS}" count="{len(strings)}" uniqueCount="{len(strings)}">'
        + items
        + "</sst>\n"
    )


def sheet_xml(rows, sst_index=None):
    """rows: list of list of cell values (str -> string cell, int -> number cell)."""
    out = [
        XML_DECL,
        f'<worksheet xmlns="{S_NS}"><sheetData>',
    ]
    for r, row in enumerate(rows, start=1):
        out.append(f'<row r="{r}">')
        for c, value in enumerate(row):
            ref = f"{col_letter(c)}{r}"
            if isinstance(value, int):
                out.append(f'<c r="{ref}"><v>{value}</v></c>')
            elif sst_index is not None:
                out.append(f'<c r="{ref}" t="s"><v>{sst_index[value]}</v></c>')
            else:
                out.append(
                    f'<c r="{ref}" t="inlineStr"><is><t xml:space="preserve">'
                    f"{esc(value)}</t></is></c>"
                )
        out.append("</row>")
    out.append("</sheetData></worksheet>\n")
    return "".join(out)


def build_xlsx(path, rows, sheet_name=XLSX_SHEET, use_sst=None):
    if use_sst is None:
        use_sst = len(rows) <= SST_LIMIT_ROWS
    overrides = [
        ("/xl/workbook.xml", XLSX_CT),
        ("/xl/worksheets/sheet1.xml", XLSX_CT),
    ]
    sst_index = None
    parts = [("[Content_Types].xml", content_types(overrides))]
    parts.append(
        ("_rels/.rels", rels([("rId1", "officeDocument", "xl/workbook.xml")]))
    )
    parts.append(
        (
            "xl/workbook.xml",
            XML_DECL
            + f'<workbook xmlns="{S_NS}" '
            + f'xmlns:r="{R_NS}">'
            + f'<sheets><sheet name="{esc(sheet_name)}" sheetId="1" r:id="rId1"/></sheets>'
            + "</workbook>\n",
        )
    )
    wb_rels = [("rId1", "worksheet", "worksheets/sheet1.xml")]
    if use_sst:
        wb_rels.append(("rId2", "sharedStrings", "sharedStrings.xml"))
    parts.append(("xl/_rels/workbook.xml.rels", rels(wb_rels)))
    if use_sst:
        pool = []
        seen = {}
        for row in rows:
            for value in row:
                if isinstance(value, str) and value not in seen:
                    seen[value] = len(pool)
                    pool.append(value)
        sst_index = seen
        overrides.append(("/xl/sharedStrings.xml", SHARED_STRINGS_CT))
        parts[0] = ("[Content_Types].xml", content_types(overrides))
        parts.append(("xl/sharedStrings.xml", shared_strings_xml(pool)))
    parts.append(("xl/worksheets/sheet1.xml", sheet_xml(rows, sst_index)))
    write_zip(path, parts)


def xlsx_corpus_rows():
    header = XLSX_HEADER
    body = [[i + 1] + row for i, row in enumerate(XLSX_ROWS)]
    return [header] + body


def synth_rows(count):
    """`count` data rows for the generated (non-committed) fixtures.

    Content is derived from the row index only, so row N is always the same
    line — which is what lets the acceptance tests search for a *tail* row.
    """
    return [[i + 1, f"员工{i + 1:07d}", "测试部", f"生成样本第{i + 1}行"] for i in range(count)]


# ------------------------------------------------------------------ xls writer
#
# Hand-rolled BIFF8. Writing the real thing (rather than shipping a third-party
# .xls) keeps provenance/licence clean and keeps the generator stdlib-only.
# Records used: BOF, CODEPAGE, FONT, XF, BOUNDSHEET, EOF in the globals stream;
# BOF, DIMENSIONS, ROW, RK, LABEL, EOF in the sheet stream.  Strings are written
# as LABEL (UTF-16, BIFF8 flavour) instead of LABELSST so no SST/CONTINUE
# juggling is needed for CJK.

REC_BOF = 0x0809
REC_EOF = 0x000A
REC_CODEPAGE = 0x0042
REC_FONT = 0x0031
REC_XF = 0x00E0
REC_BOUNDSHEET = 0x0085
REC_DIMENSIONS = 0x0200
REC_ROW = 0x0208
REC_RK = 0x027E
REC_LABEL = 0x0204
# FILEPASS (MS-XLS 2.4.126): first record of an encrypted workbook's globals
# substream. Length 0 would mean "unencrypted", so the fixture always carries a
# 16-byte payload (the FilePassBlock shape: type word + key material).
REC_FILEPASS = 0x002F

BOF_WORKBOOK = 0x0005
BOF_WORKSHEET = 0x0010
CODEPAGE_UTF16 = 1200


def rec(rec_id, data):
    assert len(data) <= 8224, "BIFF8 records max out at 8224 bytes"
    return struct.pack("<HH", rec_id, len(data)) + data


def bof(dt):
    return rec(REC_BOF, struct.pack("<HHHHII", 0x0600, dt, 0x0DBB, 0x07CC, 0x000080C1, 0x00000606))


def xl_unicode_string(text, len_size=1):
    """XLUnicodeString with cch as `len_size` byte(s) and 16-bit characters."""
    chars = "".join(text)
    n = len(chars)
    if len_size == 1:
        head = struct.pack("<BB", n, 0x01)
    else:
        head = struct.pack("<HB", n, 0x01)
    return head + text.encode("utf-16-le")


def font_record(name="宋体"):
    data = struct.pack(
        "<HHHHHBBBB",
        200,  # dyHeight
        0,  # grbit
        0x7FFF,  # icv (font colour index, "follows" marker unused here)
        400,  # bls (bold weight)
        0,  # sss (superscript)
        0,  # uls (underline)
        0,  # bFamily
        134,  # bCharSet: GB2312
        0,  # reserved
    ) + xl_unicode_string(name, len_size=1)
    return rec(REC_FONT, data)


def xf_record(ifnt=0, ifmt=0, style=False):
    """A BIFF8 XF: 12-byte header + the 8-byte BIFF8 alignment block (20 bytes)."""
    grbit = 0x0005 if style else 0x0000  # fLocked | fStyle on the style XF
    header = struct.pack(
        "<HHHBBBBH",
        ifnt,  # ifnt: font index
        ifmt,  # ifmt: number-format index
        grbit,
        0,  # alc: 0 = general
        0,  # fLocked
        0,  # fStyle
        0,  # f123Prefix
        0xFFF if style else 0,  # ixfParent
    )
    alignment = bytes(8)  # horAlign, vertAlign, wrap, rotation, indent, shrink, merged, flags
    return rec(REC_XF, header + alignment)


def rk_value(number):
    """RK encoding of a small integer: (value << 2) | 0b010 (integer flag)."""
    return struct.pack("<I", ((int(number) << 2) & 0xFFFFFFFF) | 0x02)


def row_record(index):
    return rec(
        REC_ROW,
        struct.pack("<HHHHHHH", index, 0, 2, 0, 0, 0x0100, 0),
    )


def label_record(row, col, text, ixfe=0):
    return rec(
        REC_LABEL,
        struct.pack("<HHH", row, col, ixfe) + xl_unicode_string(text, len_size=2),
    )


def boundsheet_record(position, name):
    data = struct.pack("<IH", position, 0x0000) + xl_unicode_string(name, len_size=1)
    return rec(REC_BOUNDSHEET, data)


def sheet_stream(nrows):
    """Worksheet substream: one ROW + one RK cell per row, LABEL on anchor rows."""
    out = [
        bof(BOF_WORKSHEET),
        rec(REC_DIMENSIONS, struct.pack("<IIHHH", 0, nrows + 1, 0, 2, 0)),
    ]
    for i in range(1, nrows + 1):
        out.append(row_record(i - 1))
        out.append(rec(REC_RK, struct.pack("<HHH", i - 1, 0, 0) + rk_value(i)))
        label = XLS_ANCHORS.get(i)
        if label:
            out.append(label_record(i - 1, 1, label))
    out.append(rec(REC_EOF, b""))
    return b"".join(out)


def workbook_stream(sheet_name):
    body = [
        bof(BOF_WORKBOOK),
        rec(REC_CODEPAGE, struct.pack("<H", CODEPAGE_UTF16)),
        font_record(),
        xf_record(style=False),  # cell XF 0: every cell in this fixture points at it
    ]
    body += [xf_record(style=True) for _ in range(15)]
    body.append(boundsheet_record(0, sheet_name))
    body.append(rec(REC_EOF, b""))
    head = b"".join(body)
    # BOUNDSHEET's lbPlyPos must point at the sheet substream, i.e. just past the
    # globals substream. The record's length does not depend on the value, so one
    # dry run gives the offset and a second pass writes the real one.
    sheet_at = len(head)
    body[-2] = boundsheet_record(sheet_at, sheet_name)
    return b"".join(body), sheet_at






# ------------------------------------------------------------------- cfb layout
CFB_SECTOR = 512
CFB_ENTRIES_PER_FAT_SECTOR = CFB_SECTOR // 4
CFB_FATSECT = 0xFFFFFFFD
CFB_FREESECT = 0xFFFFFFFF
CFB_ENDOFCHAIN = 0xFFFFFFFE
CFB_NOSTREAM = 0xFFFFFFFF
CFB_DIFAT_SLOTS = 109  # FAT-sector locations the 512-byte header can hold inline
CFB_SIG = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"
def _cfb_dir_entry(name, obj_type, start, size, left=CFB_NOSTREAM, right=CFB_NOSTREAM, child=CFB_NOSTREAM):
    raw_name = name.encode("utf-16-le") + b"\x00\x00"
    assert len(raw_name) <= 64, "directory entry name too long"
    entry = bytearray(128)
    entry[0 : len(raw_name)] = raw_name
    struct.pack_into("<H", entry, 64, len(raw_name))
    entry[66] = obj_type
    entry[67] = 1  # black
    struct.pack_into("<III", entry, 68, left, right, child)
    struct.pack_into("<I", entry, 116, start)
    struct.pack_into("<Q", entry, 120, size)
    return bytes(entry)


def write_cfb(path, streams):
    """Write a minimal CFB (OLE2) container holding `streams`.

    A real .xls is a BIFF8 record stream *inside* this container — every reader,
    calamine included, parses the container first, so the container is part of the
    fixture rather than decoration. Hand-rolled for the same reason the BIFF8
    records are: stdlib only, byte-stable, no third-party workbook in git.

    Only whole-sector streams are supported (every stream here clears the 4096-byte
    mini-stream cutoff), so there is no MiniFAT and no mini stream to get wrong.
    """
    data = bytearray()
    starts = {}
    for name, payload in streams:
        assert len(payload) >= 4096, f"{name}: expected a whole-sector stream"
        starts[name] = (len(data) // CFB_SECTOR, len(payload))
        data += payload
        data += b"\x00" * (-len(data) % CFB_SECTOR)
    data_sectors = len(data) // CFB_SECTOR

    # The FAT must describe the FAT itself, so its own width is a fixed point.
    fat_sectors = 1
    while True:
        need = -(-(fat_sectors + 1 + data_sectors) // CFB_ENTRIES_PER_FAT_SECTOR)
        if need == fat_sectors:
            break
        fat_sectors = need
    assert fat_sectors <= CFB_DIFAT_SLOTS, "container would need DIFAT sectors"

    dir_sector = fat_sectors
    data_start = fat_sectors + 1

    fat = [CFB_FREESECT] * (fat_sectors * CFB_ENTRIES_PER_FAT_SECTOR)
    for i in range(fat_sectors):
        fat[i] = CFB_FATSECT
    fat[dir_sector] = CFB_ENDOFCHAIN
    offset = 0
    for _name, payload in streams:
        _first, size = starts[_name]
        count = -(-size // CFB_SECTOR)
        for i in range(count):
            sector = data_start + offset + i
            fat[sector] = CFB_ENDOFCHAIN if i == count - 1 else sector + 1
        offset += count

    # MS-CFB 2.6.4 orders directory entries by name length, then upper-cased
    # name. Readers validate that sibling chains ascend, so emit that order
    # even though this writer builds a degenerate (chain) tree.
    names = sorted((n for n, _ in streams), key=lambda n: (len(n), n.upper()))
    directory = _cfb_dir_entry(
        "Root Entry",
        5,
        CFB_ENDOFCHAIN,
        0,
        child=1 if names else CFB_NOSTREAM,
    )
    for i, name in enumerate(names, start=1):
        first, size = starts[name]
        directory += _cfb_dir_entry(
            name,
            2,
            data_start + first,
            size,
            right=(i + 1) if i < len(names) else CFB_NOSTREAM,
        )
    directory += b"\x00" * (CFB_SECTOR - len(directory))

    header = bytearray(CFB_SECTOR)
    header[0:8] = CFB_SIG
    # minor, major, byte order, sector shift (9 = 512 B), mini sector shift (6 = 64 B)
    struct.pack_into("<HHHHH", header, 24, 0x003E, 0x0003, 0xFFFE, 9, 6)
    struct.pack_into("<I", header, 40, 0)  # directory sector count: always 0 in v3
    struct.pack_into("<I", header, 44, fat_sectors)
    struct.pack_into("<I", header, 48, dir_sector)
    struct.pack_into("<I", header, 52, 0)  # transaction signature
    struct.pack_into("<I", header, 56, 4096)  # mini stream cutoff
    struct.pack_into("<I", header, 60, CFB_ENDOFCHAIN)  # first mini FAT sector
    struct.pack_into("<I", header, 64, 0)  # mini FAT sector count
    struct.pack_into("<I", header, 68, CFB_ENDOFCHAIN)  # first DIFAT sector
    struct.pack_into("<I", header, 72, 0)  # DIFAT sector count
    for i in range(CFB_DIFAT_SLOTS):
        struct.pack_into("<I", header, 76 + i * 4, i if i < fat_sectors else CFB_FREESECT)

    fat_bytes = b"".join(struct.pack("<I", entry) for entry in fat)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(bytes(header) + fat_bytes + directory + bytes(data))


def build_xls(path, nrows=XLS_ROWS, sheet_name="Sheet1"):
    globals_stream, _sheet_at = workbook_stream(sheet_name)
    write_cfb(path, [("Workbook", globals_stream + sheet_stream(nrows))])


def inject_after_first_record(stream, record):
    """Splice `record` right after the stream's leading record.

    `workbook_stream` emits BOF first at a fixed width, and FILEPASS must be
    the globals substream's *second* record (MS-XLS 2.1.7.5 record order), so
    the injection walks the first header instead of hard-coding its length.
    """
    rec_id, rec_len = struct.unpack_from("<HH", stream, 0)
    assert rec_id == REC_BOF, "expected a BOF first"
    head = 4 + rec_len
    return stream[:head] + record + stream[head:]


def build_encrypted_xls(path, sheet_name="Sheet1"):
    """A real BIFF8 workbook whose globals substream opens with FILEPASS (#129).

    Everything else is an honest workbook — the extractor's verdict must be
    「加密」, not Parse, and calamine's own FILEPASS check (XlsError::Password)
    agrees with the record the fixture carries.
    """
    filepass = rec(REC_FILEPASS, struct.pack("<HH", 0x0001, 0x0001) + b"\x00" * 12)
    globals_stream, _sheet_at = workbook_stream(sheet_name)
    # The sheet substream still rides after the globals (the BOUNDSHEET pointer
    # is now one record off, which is fine: nothing reads past FILEPASS — the
    # extractor stops at the record, calamine refuses the workbook outright).
    stream = inject_after_first_record(globals_stream, filepass) + sheet_stream(0)
    # write_cfb only carries whole-sector streams; NUL padding past EOF is the
    # same convention the doc/ppt fixtures use.
    stream = stream.ljust(4096, b"\x00")
    write_cfb(path, [("Workbook", stream)])


def build_encrypted_xlsx(path):
    """A CFB holding the MS-OFFCRYPTO pair and nothing else (#129).

    This is what a password-protected .xlsx actually is: NOT a zip, no
    `Workbook` stream, so the #127 sniff would call it BIFF and calamine could
    only say "not a workbook" — which is why the container verdict runs before
    routing. Both streams clear `write_cfb`'s whole-sector cutoff.
    """
    # EncryptionInfo: a minimal EncryptionHeader (version 4.4 shapes) padded to
    # a full sector; EncryptedPackage: 8-byte block-size header + padding. The
    # extractor only reads stream *names*, but the bytes stay plausible.
    info = struct.pack("<HHI", 0x0004, 0x0004, 0) + b"\x00" * (4096 - 8)
    package = struct.pack("<Q", 0x1000) + b"\x00" * (4096 - 8)
    write_cfb(path, [("EncryptionInfo", info), ("EncryptedPackage", package)])


# --------------------------------------------------- lying extensions (#127)

# Two samples whose extension contradicts their container: the extractors must
# route by magic inside the same family (doc ↔ docx, xlsx ↔ xls) instead of
# reporting the file as unreadable.


def build_liar_docx(path, source):
    """A `.doc` whose bytes are an OOXML Word package — byte copy, no writer."""
    path.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, path)


def build_liar_xls(path):
    """A `.xlsx` whose bytes are a CFB/BIFF8 workbook — the reverse lie."""
    build_xls(path, nrows=SMALL_XLS_ROWS)


# ---------------------------------------------- reverse sibling liars (#150)

# #127 shipped the "forward" lies (OOXML bytes behind a legacy name). #150
# completes the three families with the reverse arms: an OOXML extension holding
# a legacy CFB, and a .ppt holding an OOXML package. All are plain byte copies
# of a sample built above — no second writer, so their bytes stay byte-stable.


def build_reverse_liar(path, source):
    """Byte copy whose extension contradicts its container in the #150 direction."""
    path.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, path)


# ------------------------------------------------------------------ doc writer

# FIB base (32 B) + csw (2) + FibRgW97 (28) + cslw (2) + FibRgLw97 (88) +
# cbRgFcLcb (2) + FibRgFcLcb97[0..33] (264): the first byte piece text may
# occupy. Even, as UTF-16 pieces must be 2-aligned.
DOC_TEXT_OFFSET = 898
DOC_FIB_W_IDENT = 0xA5EC
DOC_FIB_N_FIB_WORD_97 = 0x00C1
DOC_FLAG_F_ENCRYPTED = 0x0100
DOC_FLAG_F_WHICH_TBL_STM = 0x0200
DOC_CLX_INDEX = 33


def doc_streams(
    text, compressed, *, n_fib=DOC_FIB_N_FIB_WORD_97, flags=DOC_FLAG_F_WHICH_TBL_STM
):
    """`(WordDocument, 1Table)` streams of a Word 97 document with two pieces.

    The FIB is the minimal shape Word 97 writers emit: FibRgW97/FibRgLw97 at
    their fixed Word-97 widths, `ccpText` set, and `fcClx`/`lcbClx` pointing at
    a single-Pcdt CLX. Piece 1 is UTF-16LE, piece 2 is compressed CP1252 —
    both fCompressed branches in one file. `n_fib`/`flags` drive the Word 6/95
    and encryption boundary samples.
    """
    p1 = text.encode("utf-16-le")
    p2 = compressed.encode("cp1252")
    cp1 = len(p1) // 2
    fc2 = DOC_TEXT_OFFSET + len(p1)

    plcpcd = struct.pack("<III", 0, cp1, cp1 + len(p2))
    plcpcd += struct.pack("<HIH", 0, DOC_TEXT_OFFSET, 0)  # UTF-16LE piece
    plcpcd += struct.pack("<HIH", 0, fc2 * 2 | (1 << 30), 0)  # CP1252 piece
    clx = struct.pack("<BI", 0x02, len(plcpcd)) + plcpcd

    fib = bytearray(DOC_TEXT_OFFSET)
    struct.pack_into("<HHHHH", fib, 0, DOC_FIB_W_IDENT, n_fib, 0, 0x0804, 0)
    struct.pack_into("<H", fib, 10, flags)
    struct.pack_into("<H", fib, 12, 0x00BF)  # nFibBack
    struct.pack_into("<H", fib, 32, 14)  # csw
    struct.pack_into("<H", fib, 34, 0x0804)  # FibRgW97.lidFE
    struct.pack_into("<H", fib, 62, 22)  # cslw
    struct.pack_into("<I", fib, 76, cp1 + len(p2))  # FibRgLw97.ccpText
    struct.pack_into("<H", fib, 152, 93)  # cbRgFcLcb
    struct.pack_into("<II", fib, 154 + DOC_CLX_INDEX * 8, 0, len(clx))
    word = (bytes(fib) + p1 + p2).ljust(4096, b"\x00")
    return word, clx.ljust(4096, b"\x00")


def build_doc(path, *, n_fib=DOC_FIB_N_FIB_WORD_97, encrypted=False):
    """The committed `.doc` entries: the text sample and the boundary samples."""
    flags = DOC_FLAG_F_WHICH_TBL_STM | (DOC_FLAG_F_ENCRYPTED if encrypted else 0)
    word, table = doc_streams(DOC_TEXT, DOC_COMPRESSED, n_fib=n_fib, flags=flags)
    write_cfb(path, [("WordDocument", word), ("1Table", table)])


# ------------------------------------------------------------------ ppt writer

PPT_RECORD_HEADER = 8
PPT_CONTAINER_VER = 0x0F  # recVer of a container record
REC_PPT_DOCUMENT = 1000
REC_PPT_SLIDE = 1006
REC_PPT_TEXT_HEADER = 0x0F9F


def ppt_record(rec_type, payload, ver=0):
    """One record: recVer/recInstance word, recType, recLen, payload."""
    return struct.pack("<HHI", ver, rec_type, len(payload)) + payload


def ppt_text_chars(text):
    return ppt_record(REC_PPT_TEXT_CHARS, text.encode("utf-16-le"))


def ppt_text_bytes(text):
    return ppt_record(REC_PPT_TEXT_BYTES, text.encode("cp1252"))


def ppt_cstring(text):
    # cch counts the terminating NUL, per [MS-PPT] 2.2.1.
    payload = struct.pack("<I", len(text) + 1)
    return ppt_record(REC_PPT_CSTRING, payload + text.encode("utf-16-le") + b"\x00\x00")


def ppt_slide(*records):
    return ppt_record(REC_PPT_SLIDE, b"".join(records), ver=PPT_CONTAINER_VER)


def build_ppt(path, *, encrypted=False):
    """The committed `.ppt`: three text atom kinds across two slides in one Document.

    `encrypted=True` additionally carries an `EncryptedSummary` stream — the
    marker real password-protected presentations have, and the one the
    extractor declines as Unsupported.
    """
    slides = [
        ppt_slide(
            ppt_record(REC_PPT_TEXT_HEADER, struct.pack("<I", 0)),
            ppt_text_chars(PPT_TITLE),
            ppt_record(REC_PPT_TEXT_HEADER, struct.pack("<I", 1)),
            ppt_text_bytes(PPT_BODY),
        ),
        ppt_slide(
            ppt_record(REC_PPT_TEXT_HEADER, struct.pack("<I", 0)),
            ppt_text_chars(PPT_SECOND),
            ppt_record(REC_PPT_TEXT_HEADER, struct.pack("<I", 1)),
            ppt_cstring(PPT_NOTE),
        ),
    ]
    document = ppt_record(REC_PPT_DOCUMENT, b"".join(slides), ver=PPT_CONTAINER_VER)
    stream = document.ljust(4096, b"\x00")
    streams = [("PowerPoint Document", stream)]
    if encrypted:
        streams.insert(0, ("EncryptedSummary", b"\x00" * 4096))
    write_cfb(path, streams)


# ------------------------------------------------------------- failure samples


def build_truncated_zip(path, source, keep=180):
    """A real package cut mid-stream: `zipfile` refuses it, which is the point."""
    raw = source.read_bytes()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(raw[:keep])


def build_garbage(path, kind="docx"):
    """Right extension, wrong container entirely (no magic at all)."""
    if kind == "docx":
        body = (
            "This file is named .docx but is not a zip container.\n"
            "It exists so the extractor reports Parse instead of silently indexing "
            "the filename.\n"
        )
    else:
        body = (
            f"This file is named .{kind} but is not an OLE container.\n"
            "It exists so the extractor reports Parse instead of silently indexing "
            "the filename.\n"
        )
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(body.encode("utf-8"))


def build_oversize(path, kind="docx", root=None):
    """Grow a valid package past its format's size gate (#26 Q3).

    Generated, never committed: 64MiB+/128MiB+ of fixtures in git would be
    absurd, and the point is only the size, not the content.
    """
    root = root or CORPUS
    if kind == "docx":
        source = root / "docx" / "cjk_doc.docx"
        limit = DOCX_PPTX_MAX_BYTES
    elif kind == "pptx":
        source = root / "pptx" / "cjk_slides.pptx"
        limit = DOCX_PPTX_MAX_BYTES
    else:
        source = root / "xlsx" / "cjk_rows10.xlsx"
        limit = XLSX_XLS_MAX_BYTES

    raw = source.read_bytes()
    # Pad with an incompressible-ish but very cheap payload: NULs deflate hard,
    # so the *file* grows while the CPU cost stays near zero.
    path.parent.mkdir(parents=True, exist_ok=True)
    need = limit + 1 - len(raw)
    with open(path, "wb") as fh:
        fh.write(raw)
        chunk = b"\x00" * (1024 * 1024)
        while need > 0:
            take = min(need, len(chunk))
            fh.write(chunk[:take])
            need -= take
    return path.stat().st_size


def build_slow_docx(path, nrows=400_000):
    """A *legitimate* package that takes real CPU to parse — the Timeout sample.

    #26 Q3's third gate is a wall-clock limit, so it cannot be exercised by a
    corrupt file (those hit Parse first). This one is a valid docx whose
    document.xml carries `nrows` paragraphs: small on disk, slow to walk. It is
    generated, never committed — the duration is machine-dependent, and a
    committed fixture would make the test suite timing-sensitive on CI.
    """
    body = "".join(
        f"<w:p><w:r><w:t>{SLOW_PARAGRAPH}</w:t></w:r></w:p>" for _ in range(nrows)
    )
    doc = (
        XML_DECL
        + f'<w:document xmlns:w="{W_NS}"><w:body>{body}'
        f'<w:sectPr/></w:body></w:document>\n'
    )
    write_zip(
        path,
        [
            ("[Content_Types].xml", content_types([("/word/document.xml", DOCX_CT)])),
            ("_rels/.rels", rels([("rId1", "officeDocument", "word/document.xml")])),
            ("word/document.xml", doc),
            ("word/_rels/document.xml.rels", XML_DECL + RELS_ROOT + "</Relationships>\n"),
        ],
    )
    return path.stat().st_size


# --------------------------------------------------------------- annotations


def xlsx_contains_lines():
    lines = [XLSX_SHEET, *XLSX_HEADER]
    for i, row in enumerate(XLSX_ROWS, start=1):
        lines.append(str(i))
        lines.extend(row)
    return lines


def pptx_contains_lines():
    return [text for slide in PPT_SLIDES for text in slide]


def xls_anchor_lines():
    return [f"{row}\t{label}" for row, label in sorted(XLS_ANCHORS.items())]


# ------------------------------------------------------------------ generation

FIXTURES = [
    ("docx/cjk_doc.docx", "docx 正文抽取对拍（基准 = macOS textutil）"),
    ("docx/truncated.docx", "失败样本：截断 zip（期望 Parse）"),
    ("docx/garbage.docx", "失败样本：错误魔数（期望 Parse）"),
    ("doc/cjk_doc.doc", "doc 正文抽取对拍（基准 = macOS textutil）"),
    ("doc/liar_docx.doc", "撒谎扩展名样本：.doc 实为 OOXML docx（期望嗅探回退）"),
    ("doc/cjk.wps", "WPS 文字别名（与 doc/cjk_doc.doc 同字节，#128）"),
    ("doc/encrypted.doc", "失败样本：fEncrypted 标记（期望 Encrypted，#129）"),
    ("doc/legacy.doc", "失败样本：Word 6/95 nFib（期望 Unsupported/跳过）"),
    ("doc/garbage.doc", "失败样本：错误魔数（期望 Parse）"),
    ("pptx/cjk_slides.pptx", "pptx 按 slide 顺序 contains 断言"),
    ("ppt/cjk_slides.ppt", "ppt 三种文本 atom（contains 断言）"),
    ("ppt/encrypted.ppt", "失败样本：EncryptedSummary（期望 Encrypted，#129）"),
    ("ppt/garbage.ppt", "失败样本：错误魔数（期望 Parse）"),
    ("xlsx/cjk_rows10.xlsx", "10 行 CJK 工作表（共享字符串表）"),
    ("xlsx/encrypted.xlsx", "失败样本：CFB 加密包，无 Workbook 流（期望 Encrypted，#129）"),
    ("xls/rows_65536.xls", "BIFF8 65536 行上限样本"),
    ("xls/liar_xls.xlsx", "撒谎扩展名样本：.xlsx 实为 CFB/BIFF8 xls（期望嗅探回退）"),
    ("xls/encrypted.xls", "失败样本：BIFF8 FILEPASS（期望 Encrypted，#129）"),
    ("xls/cjk_small.xls", "小 BIFF8 样本（xls/cjk.et 的字节孪生）"),
    ("xls/cjk.et", "WPS 表格别名（与 xls/cjk_small.xls 同字节，#128）"),
    ("docx/liar_doc.docx", "反击样本：.docx 实为 CFB .doc（反向同族回退，#150）"),
    ("pptx/liar_ppt.pptx", "反击样本：.pptx 实为 CFB .ppt（反向同族回退，#150）"),
    ("ppt/liar_pptx.ppt", "反击样本：.ppt 实为 ZIP .pptx（反向同族回退，#150）"),
]

ANNOTATIONS = [
    ("docx/cjk_doc.txt", "textutil 字符级基准（人/工具生成，改内容须同步）"),
    ("doc/cjk_doc.txt", "textutil 字符级基准（人/工具生成，改内容须同步）"),
    ("pptx/cjk_slides.contains.txt", "每行 = 一条期望子串，按 slide 顺序"),
    ("ppt/cjk_slides.contains.txt", "每行 = 一条期望子串，按记录顺序"),
    ("xlsx/cjk_rows10.contains.txt", "每行 = 一条期望子串，按行列顺序"),
    ("xls/rows_65536.anchors.txt", "行号<TAB>锚点文本"),
]


def ppt_contains_lines():
    return [PPT_TITLE, PPT_BODY, PPT_SECOND, PPT_NOTE]


def write_annotations(out):
    (out / "pptx" / "cjk_slides.contains.txt").write_text(
        "\n".join(pptx_contains_lines()) + "\n", encoding="utf-8"
    )
    (out / "ppt" / "cjk_slides.contains.txt").write_text(
        "\n".join(ppt_contains_lines()) + "\n", encoding="utf-8"
    )
    (out / "xlsx" / "cjk_rows10.contains.txt").write_text(
        "\n".join(xlsx_contains_lines()) + "\n", encoding="utf-8"
    )
    (out / "xls" / "rows_65536.anchors.txt").write_text(
        "\n".join(xls_anchor_lines()) + "\n", encoding="utf-8"
    )


def sha256_of(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write_manifest(out):
    entries = []
    for name, role in FIXTURES:
        path = out / name
        entries.append(
            {
                "path": name,
                "role": role,
                "bytes": path.stat().st_size,
                "sha256": sha256_of(path),
            }
        )
    for name, role in ANNOTATIONS:
        path = out / name
        entries.append(
            {
                "path": name,
                "role": role,
                "bytes": path.stat().st_size,
                "sha256": sha256_of(path),
            }
        )
    manifest = {
        "generator": "scripts/generate-office-fixtures.py",
        "docx_paragraphs": 1 + len(DOCX_PARAS),
        "pptx_slides": len(PPT_SLIDES),
        "xlsx_data_rows": len(XLSX_ROWS),
        "xls_rows": XLS_ROWS,
        "files": entries,
    }
    (out / "manifest.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )
    return manifest


def generate(out):
    out = pathlib.Path(out)
    out.mkdir(parents=True, exist_ok=True)
    build_docx(out / "docx" / "cjk_doc.docx")
    build_pptx(out / "pptx" / "cjk_slides.pptx")
    build_xlsx(out / "xlsx" / "cjk_rows10.xlsx", xlsx_corpus_rows())
    build_xls(out / "xls" / "rows_65536.xls")
    build_xls(out / "xls" / "cjk_small.xls", nrows=SMALL_XLS_ROWS)
    # Encrypted workbooks (#129): the BIFF8 FILEPASS twin of cjk_small.xls and
    # the MS-OFFCRYPTO pair an encrypted .xlsx really is.
    build_encrypted_xls(out / "xls" / "encrypted.xls")
    build_encrypted_xlsx(out / "xlsx" / "encrypted.xlsx")
    build_doc(out / "doc" / "cjk_doc.doc")
    # WPS aliases are byte twins, never a second writer (#128): `.wps` is the
    # same CFB + WordDocument container as `.doc`, `.et` the same CFB + Workbook
    # as `.xls`. That identity is the whole point of the sample, so copy bytes.
    shutil.copyfile(out / "doc" / "cjk_doc.doc", out / "doc" / "cjk.wps")
    shutil.copyfile(out / "xls" / "cjk_small.xls", out / "xls" / "cjk.et")
    build_ppt(out / "ppt" / "cjk_slides.ppt")
    # Lying extensions (#127) derive from samples built above, so they come after.
    build_liar_docx(out / "doc" / "liar_docx.doc", out / "docx" / "cjk_doc.docx")
    build_liar_xls(out / "xls" / "liar_xls.xlsx")
    # #150 reverse siblings: byte copies of the doc/ppt/pptx samples built above,
    # placed under the extension that contradicts their container.
    build_reverse_liar(out / "docx" / "liar_doc.docx", out / "doc" / "cjk_doc.doc")
    build_reverse_liar(out / "pptx" / "liar_ppt.pptx", out / "ppt" / "cjk_slides.ppt")
    build_reverse_liar(out / "ppt" / "liar_pptx.ppt", out / "pptx" / "cjk_slides.pptx")
    # Failure samples derive from cjk_doc.docx, so they must be cut last.
    build_truncated_zip(out / "docx" / "truncated.docx", out / "docx" / "cjk_doc.docx")
    build_garbage(out / "docx" / "garbage.docx")
    build_doc(out / "doc" / "encrypted.doc", encrypted=True)
    build_doc(out / "doc" / "legacy.doc", n_fib=0x0065)
    build_garbage(out / "doc" / "garbage.doc", kind="doc")
    build_ppt(out / "ppt" / "encrypted.ppt", encrypted=True)
    build_garbage(out / "ppt" / "garbage.ppt", kind="ppt")
    write_annotations(out)
    # The textutil baselines belong to textutil, not to this script (#26 Q6):
    # regenerating them here keeps `generate` a single command and keeps the
    # determinism check honest.
    ensure_textutil_baseline(out, "docx/cjk_doc.docx", "docx/cjk_doc.txt")
    ensure_textutil_baseline(out, "doc/cjk_doc.doc", "doc/cjk_doc.txt")
    return write_manifest(out)


# --------------------------------------------------------- reference readers
#
# Deliberately small and deliberately *not* product code: this is the corpus's own
# reader, used by `--verify` to prove the fixtures and the annotations agree. The
# real cross-check (Rust extractor vs. these fixtures) belongs to E3/E4.

W = f"{{{W_NS}}}"  # Clark-notation tag prefixes for the ET-based readers
A = f"{{{A_NS}}}"
S = f"{{{S_NS}}}"


def read_docx_text(path):
    """Paragraphs of word/document.xml, joined by '\\n'."""
    with zipfile.ZipFile(path) as zf:
        xml = zf.read("word/document.xml")
    root = ET.fromstring(xml)
    paragraphs = []
    for para in root.iter(W + "p"):
        text = "".join(t.text or "" for t in para.iter(W + "t"))
        paragraphs.append(text)
    return "\n".join(paragraphs)


def read_xlsx_cells(path):
    """Rows of cell strings (numbers rendered as text), sheet order preserved."""
    with zipfile.ZipFile(path) as zf:
        shared = []
        if "xl/sharedStrings.xml" in zf.namelist():
            sst = ET.fromstring(zf.read("xl/sharedStrings.xml"))
            for si in sst.iter(S + "si"):
                shared.append("".join(t.text or "" for t in si.iter(S + "t")))
        sheet = ET.fromstring(zf.read("xl/worksheets/sheet1.xml"))
    rows = []
    for row in sheet.iter(S + "row"):
        cells = []
        for cell in row.iter(S + "c"):
            ctype = cell.get("t")
            if ctype == "s":
                cells.append(shared[int(cell.find(S + "v").text)])
            elif ctype == "inlineStr":
                inline = cell.find(S + "is")
                cells.append("".join(t.text or "" for t in inline.iter(S + "t")))
            else:
                cells.append(cell.find(S + "v").text)
        rows.append(cells)
    return rows


def read_pptx_slides(path):
    """One list of <a:t> strings per slide, in slide order."""
    with zipfile.ZipFile(path) as zf:
        # Numeric sort, not lexical: this generator numbers slides sequentially, so
        # slide10.xml must come after slide2.xml (a plain sorted() would invert it).
        names = sorted(
            (
                n
                for n in zf.namelist()
                if n.startswith("ppt/slides/slide") and n.endswith(".xml")
            ),
            key=lambda n: int(n.rsplit("slide", 1)[1][: -len(".xml")]),
        )
        slides = []
        for name in names:
            root = ET.fromstring(zf.read(name))
            slides.append([t.text or "" for t in root.iter(A + "t")])
    return slides



def read_cfb_stream(path, name):
    """Unwrap the named stream from a CFB container written by `write_cfb`."""
    raw = path.read_bytes()
    assert raw[:8] == CFB_SIG, "not a CFB container"
    sector_size = 2 ** struct.unpack_from("<H", raw, 30)[0]
    fat_sectors = struct.unpack_from("<I", raw, 44)[0]
    dir_sector = struct.unpack_from("<I", raw, 48)[0]

    def sector_bytes(n):
        start = CFB_SECTOR + n * sector_size
        return raw[start : start + sector_size]

    fat = []
    for i in range(fat_sectors):
        loc = struct.unpack_from("<I", raw, 76 + i * 4)[0]
        block = sector_bytes(loc)
        fat += [struct.unpack_from("<I", block, off)[0] for off in range(0, len(block), 4)]

    def chain(first):
        out = bytearray()
        node = first
        while node not in (CFB_ENDOFCHAIN, CFB_FREESECT):
            out += sector_bytes(node)
            node = fat[node]
        return bytes(out)

    directory = chain(dir_sector)
    for i in range(len(directory) // 128):
        entry = directory[i * 128 : (i + 1) * 128]
        if entry[66] != 2:
            continue
        name_len = struct.unpack_from("<H", entry, 64)[0]
        if entry[: name_len - 2].decode("utf-16-le") != name:
            continue
        start = struct.unpack_from("<I", entry, 116)[0]
        size = struct.unpack_from("<Q", entry, 120)[0]
        return chain(start)[:size]
    raise KeyError(f"stream {name!r} not found")
def read_xls(path):
    """Minimal BIFF8 reader: {1-based row: {0-based col: value}}."""
    raw = read_cfb_stream(path, "Workbook")
    sheets = []
    pos = 0

    def next_record(p):
        rec_id, length = struct.unpack_from("<HH", raw, p)
        return rec_id, raw[p + 4 : p + 4 + length], p + 4 + length

    _, data, pos = next_record(0)
    assert struct.unpack_from("<H", data, 2)[0] == BOF_WORKBOOK, "workbook BOF first"
    while True:
        rec_id, data, pos = next_record(pos)
        if rec_id == REC_BOUNDSHEET:
            name_len = data[6]
            wide = data[7] == 1
            raw_name = data[8:]
            text = (
                raw_name.decode("utf-16-le")
                if wide
                else raw_name[:name_len].decode("latin-1")
            )
            sheets.append((struct.unpack_from("<I", data, 0)[0], text))
        elif rec_id == REC_EOF:
            break

    grid = {}
    for sheet_at, _name in sheets:
        pos = sheet_at
        _, data, pos = next_record(pos)
        while True:
            rec_id, data, pos = next_record(pos)
            if rec_id == REC_EOF:
                break
            if rec_id == REC_RK:
                row, col = struct.unpack_from("<HH", data, 0)
                rk = struct.unpack_from("<I", data, 6)[0]
                value = rk >> 2
                if rk & 0x02:  # integer
                    value = value if value < 0x80000000 else value - 0x100000000
                else:
                    value = struct.unpack("<d", struct.pack("<Q", rk << 34))[0]
                grid.setdefault(row + 1, {})[col] = value
            elif rec_id == REC_LABEL:
                row, col = struct.unpack_from("<HH", data, 0)
                cch = struct.unpack_from("<H", data, 6)[0]
                flags = data[8]
                start = 9
                if flags == 0:
                    text = data[start : start + cch].decode("latin-1")
                elif flags == 1:
                    text = data[start : start + cch * 2].decode("utf-16-le")
                else:
                    rich_runs = struct.unpack_from("<H", data, start)[0]
                    start += 2 + rich_runs * 4
                    ext = struct.unpack_from("<i", data, start)[0]
                    start += 4
                    if flags & 0x04:  # fFarEast
                        text = data[start : start + cch * 2].decode("utf-16-le")
                    elif flags & 0x08:  # fRichSt
                        start += ext * 4
                        text = data[start : start + cch * 2].decode("utf-16-le")
                    else:
                        text = data[start : start + cch].decode("latin-1")
                grid.setdefault(row + 1, {})[col] = text
    return grid


def read_doc_text(path):
    """Text of a fixture .doc through its own piece table + CLX."""
    word = read_cfb_stream(path, "WordDocument")
    table = read_cfb_stream(path, "1Table")
    csw = struct.unpack_from("<H", word, 32)[0]
    cslw = struct.unpack_from("<H", word, 34 + 2 * csw)[0]
    clx_at = 34 + 2 * csw + 2 + 4 * cslw + 2 + DOC_CLX_INDEX * 8
    fc_clx, lcb_clx = struct.unpack_from("<II", word, clx_at)
    clx = table[fc_clx : fc_clx + lcb_clx]
    assert clx[0] == 0x02, "expected a Pcdt (no Prc in these fixtures)"
    plc = clx[5 : 5 + struct.unpack_from("<I", clx, 1)[0]]
    n = (len(plc) - 4) // 12
    cps = [struct.unpack_from("<I", plc, 4 * i)[0] for i in range(n + 1)]
    out = []
    for i in range(n):
        fc_word = struct.unpack_from("<I", plc, 4 * (n + 1) + 8 * i + 2)[0]
        fc, chars = fc_word & 0x3FFFFFFF, cps[i + 1] - cps[i]
        if fc_word & (1 << 30):
            out.append(word[fc // 2 : fc // 2 + chars].decode("cp1252"))
        else:
            out.append(word[fc : fc + 2 * chars].decode("utf-16-le"))
    return "".join(out).replace("\r", "\n")


def read_ppt_text(path):
    """Text atoms of a fixture .ppt in record order (containers descend)."""
    data = read_cfb_stream(path, "PowerPoint Document")
    out, pos, limits = [], 0, [len(data)]
    while limits:
        limit = limits[-1]
        if pos + PPT_RECORD_HEADER > limit:
            limits.pop()
            continue
        ver_inst, rec_type, rec_len = struct.unpack_from("<HHI", data, pos)
        pos += PPT_RECORD_HEADER
        if ver_inst & 0x0F == PPT_CONTAINER_VER:
            if rec_len:
                limits.append(pos + rec_len)
            continue
        payload = data[pos : pos + rec_len]
        if rec_type == REC_PPT_TEXT_CHARS:
            out.append(payload.decode("utf-16-le"))
        elif rec_type == REC_PPT_TEXT_BYTES:
            out.append(payload.decode("cp1252"))
        elif rec_type == REC_PPT_CSTRING:
            cch = struct.unpack_from("<I", payload, 0)[0]
            out.append(payload[4:].decode("utf-16-le").rstrip("\x00")[:cch])
        pos += rec_len
    return "\n".join(out)


# --------------------------------------------------------------------- verify


class Checker:
    def __init__(self):
        self.failures = []
        self.checks = 0

    def check(self, ok, label, detail=""):
        self.checks += 1
        if not ok:
            self.failures.append(f"{label}{(': ' + detail) if detail else ''}")
        print(("  ok   " if ok else "  FAIL ") + label)

    def eq(self, got, want, label):
        self.check(got == want, label, f"got {got!r}, want {want!r}")


def squeeze(text):
    """Drop every whitespace: the paragraph-separator whitelist (#26 Q6).

    Ground truth from `textutil` joins paragraphs with a blank line while the
    corpus reader joins them with one newline. That difference is a convention,
    not a content defect, so comparison normalises all whitespace away. Every
    other character still has to match.
    """
    return "".join(text.split())


def ensure_textutil_baseline(out, fixture_rel, baseline_rel):
    """Produce the baseline for `baseline_rel`, or carry the committed one over.

    `refresh_textutil_baseline` only exists on macOS. On any other host (WSL
    dev shell, Linux CI) the committed baseline *is* the textutil output, so it
    is copied into the regeneration directory instead of being re-derived —
    otherwise `--verify`'s determinism pass could never run outside macOS. The
    baseline is external ground truth either way; the explicit
    `--refresh-textutil` path still refuses to run without textutil.
    """
    baseline = out / baseline_rel
    if shutil.which("textutil"):
        refresh_textutil_baseline(out / fixture_rel, baseline)
        return
    committed = CORPUS / baseline_rel
    if baseline.resolve() != committed.resolve():
        baseline.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(committed, baseline)
        print(f"copied {baseline} from the committed baseline (no textutil on this host)")
    else:
        print(f"kept {baseline} (committed baseline; no textutil on this host)")


def refresh_textutil_baseline(fixture, out_path):
    """Re-derive a docx/doc ground truth from macOS textutil (#26 Q6).

    Deliberately not derivable from the content constants: the baseline exists so
    the corpus reader is checked against an *independent* implementation. Run this
    after changing the fixture text, then commit the refreshed baseline.
    """
    if shutil.which("textutil") is None:
        raise SystemExit("textutil 不可用：无法刷新 textutil 基准（仅 macOS）")
    out_path.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            "textutil",
            "-convert",
            "txt",
            "-encoding",
            "UTF-8",
            "-output",
            str(out_path),
            str(fixture),
        ],
        check=True,
    )
    print(f"refreshed {out_path} ({out_path.stat().st_size} bytes) from textutil")


def verify_docx(chk, root):
    fixture = root / "docx" / "cjk_doc.docx"
    truth = root / "docx" / "cjk_doc.txt"
    if not truth.exists():
        print("  skip  docx 对拍：缺少 textutil 基准 fixtures/corpus/office/docx/cjk_doc.txt")
        return
    text = read_docx_text(fixture)
    expected = truth.read_text(encoding="utf-8")
    chk.eq(squeeze(text), squeeze(expected), "docx 抽取文本 == textutil 基准（空白归一后）")
    chk.eq(len(text.replace("\n", "")), len(expected.replace("\n", "")), "docx 字符数一致")

    # 变异测试式抽样：故意改一个字，对拍必须变红。
    with zipfile.ZipFile(fixture) as zf:
        members = [(n, zf.read(n)) for n in zf.namelist()]
    mutated = None
    for name, body in members:
        if name == "word/document.xml":
            mutated = body.decode("utf-8").replace("对拍", "对拷", 1)
    chk.check(mutated is not None, "docx 变异样本可构造")
    if mutated:
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "mutated.docx"
            write_zip(
                path,
                [
                    (n, mutated.encode("utf-8") if n == "word/document.xml" else b)
                    for n, b in members
                ],
            )
            after = read_docx_text(path)
        chk.check(
            squeeze(after) != squeeze(expected),
            "单字篡改后对拍判红（改「对拍」→「对拷」）",
        )
        chk.check(
            "对拷" not in squeeze(expected) and "对拍" not in squeeze(after),
            "变异文本确实落进了包体",
        )

    # 截断样本必须真的坏掉。
    truncated = root / "docx" / "truncated.docx"
    try:
        with zipfile.ZipFile(truncated) as zf:
            bad = zf.testzip() is not None
    except Exception:
        bad = True
    chk.check(bad, "truncated.docx 不是合法 zip（期望 Parse）")
    chk.check(
        (root / "docx" / "garbage.docx").read_bytes()[:2] != b"PK",
        "garbage.docx 无 zip 魔数（期望 Parse）",
    )


def verify_xlsx(chk, root):
    rows = read_xlsx_cells(root / "xlsx" / "cjk_rows10.xlsx")
    flat = "\n".join("\t".join(r) for r in rows)
    wants = (root / "xlsx" / "cjk_rows10.contains.txt").read_text(encoding="utf-8").splitlines()
    missing = [w for w in wants if w not in flat]
    chk.check(not missing, "xlsx 10 行 CJK 全部命中 contains 断言", f"missing {missing[:5]}")
    chk.eq(len(rows), 1 + len(XLSX_ROWS), "xlsx 行数 = 表头 + 10 数据行")
    chk.eq(rows[0], XLSX_HEADER, "xlsx 表头")
    chk.check(
        rows[10][1:] == XLSX_ROWS[-1], "xlsx 尾行与语料一致（分片/尾部命中验收的前置）"
    )

    # 同参数两次生成必须同字节。
    with tempfile.TemporaryDirectory() as tmp:
        a, b = pathlib.Path(tmp) / "a.xlsx", pathlib.Path(tmp) / "b.xlsx"
        build_xlsx(a, synth_rows(2000))
        build_xlsx(b, synth_rows(2000))
        chk.check(a.read_bytes() == b.read_bytes(), "--rows 同参数两次生成字节一致")


def verify_pptx(chk, root):
    slides = read_pptx_slides(root / "pptx" / "cjk_slides.pptx")
    chk.eq(len(slides), len(PPT_SLIDES), "pptx slide 数")
    for i, texts in enumerate(slides, start=1):
        chk.eq("".join(texts), "".join(PPT_SLIDES[i - 1]), f"pptx slide {i} 文本（按顺序）")


def verify_doc(chk, root):
    fixture = root / "doc" / "cjk_doc.doc"
    truth = root / "doc" / "cjk_doc.txt"
    if not truth.exists():
        print("  skip  doc 对拍：缺少 textutil 基准 fixtures/corpus/office/doc/cjk_doc.txt")
        return
    text = read_doc_text(fixture)
    expected = truth.read_text(encoding="utf-8")
    chk.eq(squeeze(text), squeeze(expected), "doc 抽取文本 == textutil 基准（空白归一后）")
    chk.eq(len(text.replace("\n", "")), len(expected.replace("\n", "")), "doc 字符数一致")

    # 变异测试式抽样：改一个 CJK 字（落在 UTF-16 piece 上），对拍必须变红。
    with tempfile.TemporaryDirectory() as tmp:
        path = pathlib.Path(tmp) / "mutated.doc"
        word, table = doc_streams(DOC_TEXT.replace("对拍", "对拷", 1), DOC_COMPRESSED)
        write_cfb(path, [("WordDocument", word), ("1Table", table)])
        after = read_doc_text(path)
    chk.check(squeeze(after) != squeeze(expected), "单字篡改后对拍判红（改「对拍」→「对拷」）")
    chk.check(
        "对拷" in squeeze(after) and "对拷" not in squeeze(expected),
        "变异文本确实落进了样本",
    )

    # 边界样本标记：Rust 侧据此期望 Unsupported（加密 / Word 6-95），
    # 以及错误魔数的 Parse 样本。
    enc = read_cfb_stream(root / "doc" / "encrypted.doc", "WordDocument")
    chk.check(
        struct.unpack_from("<H", enc, 10)[0] & DOC_FLAG_F_ENCRYPTED,
        "encrypted.doc 置位 fEncrypted",
    )
    legacy = read_cfb_stream(root / "doc" / "legacy.doc", "WordDocument")
    chk.check(
        struct.unpack_from("<H", legacy, 2)[0] < DOC_FIB_N_FIB_WORD_97,
        "legacy.doc nFib < 0xC1（Word 6/95）",
    )
    chk.check(
        (root / "doc" / "garbage.doc").read_bytes()[:8] != CFB_SIG,
        "garbage.doc 无 CFB 魔数（期望 Parse）",
    )


def verify_ppt(chk, root):
    text = read_ppt_text(root / "ppt" / "cjk_slides.ppt")
    wants = (root / "ppt" / "cjk_slides.contains.txt").read_text(encoding="utf-8").splitlines()
    missing = [w for w in wants if w not in text]
    chk.check(not missing, "ppt 三种文本 atom 全部命中 contains 断言", f"missing {missing[:3]}")
    positions = [text.find(w) for w in wants]
    chk.check(positions == sorted(positions), "ppt 文本按记录顺序出现")

    raw = (root / "ppt" / "encrypted.ppt").read_bytes()
    chk.check("EncryptedSummary".encode("utf-16-le") in raw, "encrypted.ppt 含 EncryptedSummary 流")
    chk.check(
        (root / "ppt" / "garbage.ppt").read_bytes()[:8] != CFB_SIG,
        "garbage.ppt 无 CFB 魔数（期望 Parse）",
    )


def verify_xls(chk, root):
    grid = read_xls(root / "xls" / "rows_65536.xls")
    chk.eq(len(grid), XLS_ROWS, "xls 行数 = BIFF8 上限 65536")
    chk.eq(grid.get(1, {}).get(0), 1, "xls 第 1 行数值列")
    chk.eq(grid.get(XLS_ROWS, {}).get(0), XLS_ROWS, "xls 尾行数值列（尾部命中验收的前置）")
    for line in (root / "xls" / "rows_65536.anchors.txt").read_text(encoding="utf-8").splitlines():
        row, label = line.split("\t")
        chk.eq(grid.get(int(row), {}).get(1), label, f"xls 行 {row} 锚点")


def verify_liars(chk, root):
    """#127: samples whose extension contradicts the container magic.

    The extension is what dispatch reads, so these are exactly the files the
    extractors must rescue by looking at the bytes: `.doc` holding an OOXML
    package, `.xlsx` holding a CFB/BIFF8 workbook. The CJK ground truth is the
    same baseline the honest-extension samples use.
    """
    liar_doc = root / "doc" / "liar_docx.doc"
    chk.check(
        liar_doc.read_bytes()[:4] == b"PK\x03\x04",
        "liar_docx.doc 扩展名 .doc、魔数 ZIP（撒谎样本）",
    )
    chk.eq(
        squeeze(read_docx_text(liar_doc)),
        squeeze(read_docx_text(root / "docx" / "cjk_doc.docx")),
        "liar_docx.doc 按 OOXML 读出正文，与 docx 基准一致",
    )

    liar_xls = root / "xls" / "liar_xls.xlsx"
    chk.check(
        liar_xls.read_bytes()[:8] == CFB_SIG,
        "liar_xls.xlsx 扩展名 .xlsx、魔数 CFB（撒谎样本）",
    )
    grid = read_xls(liar_xls)
    chk.eq(len(grid), SMALL_XLS_ROWS, "liar_xls.xlsx BIFF8 行数")
    for row in (1, 2):
        chk.eq(
            grid.get(row, {}).get(1),
            XLS_ANCHORS[row],
            f"liar_xls.xlsx 行 {row} CJK 锚点",
        )


def verify_reverse_liars(chk, root):
    """#150: reverse sibling samples are byte copies whose extension lies in
    the direction #127 did not cover, and whose *true* format's reader still
    recovers the committed CJK ground truth."""
    cases = [
        ("docx/liar_doc.docx", "doc/cjk_doc.doc", CFB_SIG, "CFB"),
        ("pptx/liar_ppt.pptx", "ppt/cjk_slides.ppt", CFB_SIG, "CFB"),
        ("ppt/liar_pptx.ppt", "pptx/cjk_slides.pptx", b"PK\x03\x04", "ZIP"),
    ]
    for rel, src_rel, magic, label in cases:
        chk.eq(
            (root / rel).read_bytes(),
            (root / src_rel).read_bytes(),
            f"{rel} 与 {src_rel} 同字节（#150 反击样本）",
        )
        chk.check(
            (root / rel).read_bytes()[: len(magic)] == magic,
            f"{rel} 实为 {label} 容器（扩展名说谎）",
        )

    # A CFB behind .docx reads through the Word piece table: same body as the
    # committed textutil baseline.
    chk.eq(
        squeeze(read_doc_text(root / "docx" / "liar_doc.docx")),
        squeeze((root / "doc" / "cjk_doc.txt").read_text(encoding="utf-8")),
        "liar_doc.docx 按 doc 读出正文 == textutil 基准",
    )
    # A CFB behind .pptx reads through the legacy record scan: the committed
    # ppt anchors, in record order.
    ppt_text = read_ppt_text(root / "pptx" / "liar_ppt.pptx")
    ppt_wants = (
        (root / "ppt" / "cjk_slides.contains.txt").read_text(encoding="utf-8").splitlines()
    )
    chk.check(
        all(w in ppt_text for w in ppt_wants),
        "liar_ppt.pptx 按 ppt 读出正文，contains 锚点全命中",
    )
    chk.eq(
        [ppt_text.find(w) for w in ppt_wants],
        sorted(ppt_text.find(w) for w in ppt_wants),
        "liar_ppt.pptx 文本按记录顺序出现",
    )
    # A ZIP behind .ppt reads through the OOXML slide order: the committed
    # pptx slide texts.
    slides = read_pptx_slides(root / "ppt" / "liar_pptx.ppt")
    chk.eq(
        ["".join(s) for s in slides],
        ["".join(s) for s in PPT_SLIDES],
        "liar_pptx.ppt 按 pptx 读出各 slide 文本，与正向样本一致",
    )


def verify_encrypted(chk, root):
    """#129: the encrypted workbook samples really are encrypted, in the two
    shapes the extractor must tell apart before any format reader runs."""
    # BIFF8: the Workbook stream's globals substream opens BOF, FILEPASS.
    raw = read_cfb_stream(root / "xls" / "encrypted.xls", "Workbook")
    rec_id, rec_len = struct.unpack_from("<HH", raw, 0)
    chk.eq(rec_id, REC_BOF, "encrypted.xls Workbook 流以 BOF 开头")
    fp_id, fp_len = struct.unpack_from("<HH", raw, 4 + rec_len)
    chk.eq(fp_id, REC_FILEPASS, "encrypted.xls BOF 后紧接 FILEPASS")
    chk.check(fp_len != 0, "encrypted.xls FILEPASS 负载非空（长度 0 = 未加密）")

    # OOXML: a CFB — not a zip — carrying the MS-OFFCRYPTO pair and NO Workbook.
    raw = (root / "xlsx" / "encrypted.xlsx").read_bytes()
    chk.check(raw[:8] == CFB_SIG, "encrypted.xlsx 扩展名 .xlsx、魔数 CFB（不是 zip）")
    for stream in ("EncryptionInfo", "EncryptedPackage"):
        try:
            body = read_cfb_stream(root / "xlsx" / "encrypted.xlsx", stream)
        except KeyError:
            chk.check(False, f"encrypted.xlsx 缺少 {stream} 流")
            continue
        chk.check(len(body) > 0, f"encrypted.xlsx 含 {stream} 流")
    try:
        read_cfb_stream(root / "xlsx" / "encrypted.xlsx", "Workbook")
        chk.check(False, "encrypted.xlsx 没有 Workbook 流（否则 #127 会误路由到 BIFF）")
    except KeyError:
        chk.check(True, "encrypted.xlsx 没有 Workbook 流（否则 #127 会误路由到 BIFF）")


def verify_wps_aliases(chk, root):
    """#128: `.wps`/`.et` must be byte twins of the doc/xls samples, and the
    corpus's own readers must still recover their CJK body."""
    doc, xls = root / "doc", root / "xls"
    wps = doc / "cjk.wps"
    doc_bytes = (doc / "cjk_doc.doc").read_bytes()
    chk.eq(wps.read_bytes(), doc_bytes, "doc/cjk.wps 与 doc/cjk_doc.doc 同字节")
    text = read_doc_text(wps)
    chk.check(
        "rsTxtSearcher" in text and "对拍" in text, "cjk.wps 可读出 CJK 正文（doc 容器）"
    )
    chk.eq(squeeze(text), squeeze(read_doc_text(doc / "cjk_doc.doc")), ".wps 与 .doc 抽取一致")

    et = xls / "cjk.et"
    chk.eq(et.read_bytes(), (xls / "cjk_small.xls").read_bytes(), "xls/cjk.et 与 xls/cjk_small.xls 同字节")
    grid = read_xls(et)
    chk.eq(grid.get(1, {}).get(1), "行首锚点", "cjk.et 可读出 CJK（第 1 行锚点）")
    chk.eq(grid.get(2, {}).get(0), 2, "cjk.et 第 2 行数值列")


def verify_oversize(chk):
    with tempfile.TemporaryDirectory() as tmp:
        tmp = pathlib.Path(tmp)
        for kind, limit in (("docx", DOCX_PPTX_MAX_BYTES), ("pptx", DOCX_PPTX_MAX_BYTES),
                            ("xlsx", XLSX_XLS_MAX_BYTES)):
            size = build_oversize(tmp / f"huge.{kind}", kind)
            chk.check(size > limit, f"--oversize {kind} 超过闸值 {limit // (1024 * 1024)}MiB")


def verify_determinism(chk, root):
    with tempfile.TemporaryDirectory() as tmp:
        regen = pathlib.Path(tmp)
        generate(regen)
        names = sorted(p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file())
        for name in names:
            if not (root / name).exists() or not (regen / name).exists():
                chk.check(False, f"再生成缺少 {name}")
                continue
            chk.check(
                (root / name).read_bytes() == (regen / name).read_bytes(),
                f"确定性：{name} 同参数同字节",
            )


def verify():
    chk = Checker()
    print("== 确定性（重新生成，逐字节比对） ==")
    verify_determinism(chk, CORPUS)
    print("== docx 对拍（textutil 基准 + 变异抽样） ==")
    verify_docx(chk, CORPUS)
    print("== xlsx 对拍（contains 断言） ==")
    verify_xlsx(chk, CORPUS)
    print("== pptx 对拍（按 slide 顺序） ==")
    verify_pptx(chk, CORPUS)
    print("== doc 对拍（textutil 基准 + 变异抽样） ==")
    verify_doc(chk, CORPUS)
    print("== ppt 对拍（三种文本 atom，按记录顺序） ==")
    verify_ppt(chk, CORPUS)
    print("== xls 65536 行上限样本 ==")
    verify_xls(chk, CORPUS)
    print("== 撒谎扩展名样本（容器嗅探，#127） ==")
    verify_liars(chk, CORPUS)
    print("== 反向同族回退样本（反击样本，#150） ==")
    verify_reverse_liars(chk, CORPUS)
    print("== WPS 别名样本（.wps / .et，#128） ==")
    verify_wps_aliases(chk, CORPUS)
    print("== 加密样本（FILEPASS / MS-OFFCRYPTO，#129） ==")
    verify_encrypted(chk, CORPUS)
    print("== 超闸值样本 ==")
    verify_oversize(chk)
    print(f"\n{chk.checks - len(chk.failures)}/{chk.checks} checks passed")
    if chk.failures:
        for line in chk.failures:
            print("  FAILED: " + line)
        return 1
    return 0


# ----------------------------------------------------------------------- main


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", help="output directory (default: fixtures/corpus/office)")
    ap.add_argument("--rows", type=int, help="generate an xlsx with N data rows")
    ap.add_argument("--oversize", choices=["docx", "pptx", "xlsx"], help="grow a package past its gate")
    ap.add_argument(
        "--slow", action="store_true", help="write a valid but slow-to-parse docx (Timeout sample)"
    )
    ap.add_argument(
        "--refresh-textutil",
        action="store_true",
        help="re-derive the textutil baselines (docx + doc) from macOS textutil",
    )
    ap.add_argument("--verify", action="store_true", help="run the ground-truth gate and exit")
    args = ap.parse_args(argv)

    if args.refresh_textutil:
        root = pathlib.Path(args.out) if args.out else CORPUS
        refresh_textutil_baseline(
            root / "docx" / "cjk_doc.docx", root / "docx" / "cjk_doc.txt"
        )
        refresh_textutil_baseline(root / "doc" / "cjk_doc.doc", root / "doc" / "cjk_doc.txt")
        return 0

    if args.verify:
        return verify()

    if args.oversize:
        if not args.out:
            ap.error("--oversize requires --out")
        size = build_oversize(pathlib.Path(args.out), args.oversize)
        print(f"wrote {args.out} ({size} bytes)")
        return 0

    if args.slow:
        if not args.out:
            ap.error("--slow requires --out")
        size = build_slow_docx(pathlib.Path(args.out))
        print(f"wrote {args.out} ({size} bytes, slow-to-parse Timeout sample)")
        return 0

    if args.rows is not None:
        if not args.out:
            ap.error("--rows requires --out")
        path = pathlib.Path(args.out)
        build_xlsx(path, synth_rows(args.rows))
        print(f"wrote {path} ({path.stat().st_size} bytes, {args.rows} rows)")
        return 0

    out = pathlib.Path(args.out) if args.out else CORPUS
    manifest = generate(out)
    total = sum(f["bytes"] for f in manifest["files"])
    print(f"wrote {len(manifest['files'])} corpus files to {out} ({total} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())